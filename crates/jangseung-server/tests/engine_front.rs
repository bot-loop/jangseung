//! `--engine rust`(ADR-255, #1515): 앞단이 Node 없이 읽기 라우트를 직접 답하고 나머지는 501로 답하는지, 인증·정리 효과·복구 횟수·경로 규칙을 실제 소켓으로 본다.
//! 세션 저장 폴더는 임시 폴더다. 진짜 docker·모델·Node는 쓰지 않는다
mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{parse_header_lines, raw_request, RawResponse};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

/// 저장 파일의 글자(`session.json`). 키 순서는 TS의 `JSON.stringify(toPersisted(session))`와 같다
fn stored(id: &str, project: &str, status: &str, pid: u32, saved_at: &str, history: &str) -> String {
    format!(
        r#"{{"version":1,"savedAt":"{saved_at}","owner":{{"pid":{pid}}},"snapshot":{{"id":"{id}","projectId":"{project}","projectName":"{project}","workDir":"/w/{id}","status":"{status}","mode":"claude-code","running":false,"owner":"dev","services":[],"checkpoints":[{{"sha":"a"}}],"repository":{{"branch":"main"}}}},"history":{history},"demoIndex":0,"sourceDirtyFiles":0,"sandbox":{{"id":"studio-{project}-abc123","provider":"local-docker"}}}}"#
    )
}

const HISTORY: &str = r#"[{"type":"run_started","runId":"r1","request":"만들어 줘","at":"2026-11-01T00:00:00.000Z"},{"type":"run_finished","runId":"r1","status":"ok","summary":"끝"}]"#;

fn put(root: &Path, dir: &str, text: &str) {
    let file = root.join(dir).join(".git/b-studio/session.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// 끝난 프로세스의 pid(주인이 죽은 세션을 만든다)
fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

struct Engine {
    port: u16,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

async fn start(dir: &Path, env: &[(&str, &str)], gate: AuthGate) -> Engine {
    let env = Env::from_pairs(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    // 정리가 진짜 docker를 부르지 않게 한다(`true`는 아무것도 하지 않고 성공한다). 정리를 보는 시험은 engine_cleanup.rs다
    let app = Arc::new(EngineApp::new(dir.to_path_buf(), env).with_docker_bin("/usr/bin/true"));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel::<()>();
    let router = engine_router(app.clone(), gate);
    tokio::spawn(async move {
        serve(listener, router, async {
            let _ = stopped.await;
        })
        .await;
    });
    Engine { port, app, _stop: stop }
}

/// 인증을 끈 개인 PC처럼 판단하는 엔진(사용자는 로컬 사용자)
async fn start_open(dir: &Path) -> Engine {
    let file = local_token().1.to_string_lossy().into_owned();
    start(dir, &[("HOME", "/nonexistent-home"), ("JANGSEUNG_LOCAL_TOKEN_FILE", file.as_str())], AuthGate::with_env(token_env())).await
}

/// 이 시험 파일이 쓰는 로컬 토큰. 엔진이 시작할 때 만드는 코드(`local_token::create`)로 한 번 만들어 모든 시험이 같은 파일을 가리킨다
fn local_token() -> &'static (tempfile::TempDir, std::path::PathBuf, String) {
    static TOKEN: std::sync::OnceLock<(tempfile::TempDir, std::path::PathBuf, String)> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("launch/local-token");
        let env = Env::from_pairs([("JANGSEUNG_LOCAL_TOKEN_FILE".to_string(), file.to_string_lossy().into_owned())]);
        assert_eq!(jangseung_server::engine::local_token::create(&env).unwrap(), file);
        let token = std::fs::read_to_string(&file).unwrap().trim_end().to_string();
        (dir, file, token)
    })
}

fn cookie_line() -> String {
    format!("Cookie: b_studio_local={}\r\n", local_token().2)
}

/// 로컬 토큰 쿠키를 싣는 요청(인증 없는 서버는 상태 확인 말고는 모든 요청에 요구한다)
fn request(method: &str, target: &str) -> String {
    format!("{method} {target} HTTP/1.1\r\nHost: localhost:3000\r\n{}Connection: close\r\n\r\n", cookie_line())
}

fn request_with_cookie(target: &str, cookie: Option<&str>) -> String {
    let cookie = cookie.map_or(String::new(), |value| format!("Cookie: {value}\r\n"));
    format!("GET {target} HTTP/1.1\r\nHost: localhost:3000\r\n{cookie}Connection: close\r\n\r\n")
}

fn token_env() -> Env {
    Env::from_pairs([("HOME".to_string(), "/nonexistent-home".to_string()), ("JANGSEUNG_LOCAL_TOKEN_FILE".to_string(), local_token().1.to_string_lossy().into_owned())])
}

async fn get(engine: &Engine, target: &str) -> RawResponse {
    raw_request(engine.port, &request("GET", target)).await
}

fn json(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}

fn header(response: &RawResponse, name: &str) -> Option<String> {
    response.header_lines().into_iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

fn ids(list: &Value) -> Vec<&str> {
    list.as_array().unwrap().iter().map(|row| row["id"].as_str().unwrap()).collect()
}

fn three_sessions(root: &Path) {
    let dead = dead_pid();
    put(root, "a", &stored("a", "p1", "stopped", dead, "2026-11-01T00:00:00.000Z", HISTORY));
    put(root, "b", &stored("b", "p1", "stopped", dead, "2026-11-03T00:00:00.000Z", "[]"));
    put(root, "c", &stored("c", "p2", "stopped", dead, "2026-11-02T00:00:00.000Z", "[]"));
}

#[tokio::test]
async fn 목록은_최근_것부터_project_id와_limit으로_거른다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let engine = start_open(dir.path()).await;

    let all = get(&engine, "/api/sessions").await;
    assert_eq!(all.status(), 200);
    assert_eq!(header(&all, "content-type").as_deref(), Some("application/json"));
    let list = json(&all);
    assert_eq!(ids(&list), ["b", "c", "a"]);
    assert_eq!(list[2]["lastRequest"], "만들어 줘");
    assert_eq!(list[0]["workspace"], "copy");
    assert_eq!(list[0]["checkpoints"], 1);

    assert_eq!(ids(&json(&get(&engine, "/api/sessions?projectId=p1").await)), ["b", "a"]);
    assert_eq!(ids(&json(&get(&engine, "/api/sessions?projectId=p1&limit=1").await)), ["b"]);
    // limit은 유한하고 0보다 클 때만 쓴다(아니면 20). projectId가 없으면 limit은 쓰지 않는다
    assert_eq!(ids(&json(&get(&engine, "/api/sessions?projectId=p1&limit=0").await)), ["b", "a"]);
    assert_eq!(ids(&json(&get(&engine, "/api/sessions?limit=1").await)), ["b", "c", "a"]);
    assert_eq!(ids(&json(&get(&engine, "/api/sessions?projectId=none").await)), Vec::<&str>::new());
    // 쿼리는 `URLSearchParams`처럼 읽는다: 퍼센트 디코드, 같은 이름은 첫 값
    assert_eq!(ids(&json(&get(&engine, "/api/sessions?projectId=p%31&limit=%31").await)), ["b"]);
    assert_eq!(ids(&json(&get(&engine, "/api/sessions?limit=5&projectId=p2&projectId=p1&limit=1").await)), ["c"]);
}

#[tokio::test]
async fn 스냅샷은_있으면_200이고_없으면_404이다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let engine = start_open(dir.path()).await;

    let found = get(&engine, "/api/sessions/a").await;
    assert_eq!(found.status(), 200);
    let snapshot = json(&found);
    assert_eq!((snapshot["id"].as_str(), snapshot["status"].as_str(), snapshot["running"].as_bool()), (Some("a"), Some("stopped"), Some(false)));

    for target in ["/api/sessions/nope", "/api/sessions/nope/events"] {
        let missing = get(&engine, target).await;
        assert_eq!(missing.status(), 404, "{target}");
        assert_eq!(String::from_utf8_lossy(&missing.body), r#"{"error":"세션을 찾을 수 없습니다"}"#);
        assert_eq!(header(&missing, "content-type").as_deref(), Some("application/json"));
    }
}

/// chunked 본문을 푼다(끝까지 안 온 조각은 버린다)
fn dechunk(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some((size_line, after)) = rest.split_once("\r\n") {
        let Ok(size) = usize::from_str_radix(size_line.trim(), 16) else { break };
        if size == 0 || after.len() < size + 2 {
            break;
        }
        out.push_str(&after[..size]);
        rest = &after[size + 2..];
    }
    out
}

/// SSE 응답을 읽는다: 머리와, 지정한 글이 (chunked를 푼) 본문에 나타날 때까지 받은 본문. 전체 5초 안에 오지 않으면 실패한다
async fn read_events(port: u16, target: &str, until: &str) -> (String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost:3000\r\n{}Accept: text/event-stream\r\n\r\n", cookie_line()).as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let n = tokio::time::timeout_at(deadline, stream.read(&mut chunk)).await.unwrap_or_else(|_| panic!("이벤트가 오지 않았다: {}", String::from_utf8_lossy(&raw))).unwrap();
        assert!(n > 0, "이벤트가 오기 전에 연결이 닫혔다: {}", String::from_utf8_lossy(&raw));
        raw.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&raw).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let decoded = dechunk(body);
            if decoded.contains(until) {
                return (head.to_string(), decoded);
            }
        }
    }
}

#[tokio::test]
async fn 이벤트는_스냅샷과_기록과_맞춤을_순서대로_보내고_연결을_열어_둔다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let engine = start_open(dir.path()).await;

    let (head, body) = read_events(engine.port, "/api/sessions/a/events", "snapshot_sync").await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let headers = parse_header_lines(&head);
    let value = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    assert_eq!(value("content-type"), Some("text/event-stream; charset=utf-8"));
    assert_eq!(value("cache-control"), Some("no-cache, no-transform"));
    assert_eq!(value("connection"), Some("keep-alive"));
    assert_eq!(value("x-accel-buffering"), Some("no"));

    let frames: Vec<Value> = body.split("\n\n").filter(|frame| !frame.is_empty()).map(|frame| serde_json::from_str(frame.strip_prefix("data: ").unwrap_or_else(|| panic!("data:로 시작하지 않는 조각: {frame}"))).unwrap()).collect();
    let types: Vec<&str> = frames.iter().map(|frame| frame["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["snapshot", "run_started", "run_finished", "snapshot_sync"]);
    assert_eq!(frames[0]["snapshot"]["id"], "a");
    assert_eq!(frames[3]["checkpoints"], serde_json::json!([{"sha": "a"}]));
    assert_eq!(frames[3]["repository"], serde_json::json!({"branch": "main"}));
}

#[tokio::test]
async fn 인증을_켜면_사용자를_확인한_요청에만_세션을_답한다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let secret = "s".repeat(40);
    let env = [("HOME", "/nonexistent-home"), ("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", secret.as_str())];
    let engine = start(dir.path(), &env, AuthGate::with_env(Env::from_pairs(env.iter().map(|(k, v)| (k.to_string(), v.to_string()))))).await;

    // 사용자를 확인하지 못한 요청은 앞단이 지금처럼 거절한다(엔진까지 오지 않는다)
    for target in ["/api/sessions", "/api/sessions/a", "/api/sessions/a/events"] {
        let rejected = get(&engine, target).await;
        assert_eq!(rejected.status(), 401, "{target}");
        assert_eq!(String::from_utf8_lossy(&rejected.body), r#"{"error":"로그인이 필요합니다"}"#);
    }
    assert_eq!(engine.app.recover_runs(), 0, "거절한 요청은 복구도 시작하지 않는다");

    // 프록시가 확인한 사용자(Allow)는 답을 받는다
    let signed = format!("GET /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nx-b-studio-proxy-secret: {secret}\r\nx-forwarded-user: alice\r\nConnection: close\r\n\r\n");
    let allowed = raw_request(engine.port, &signed).await;
    assert_eq!(allowed.status(), 200);
    assert_eq!(ids(&json(&allowed)), ["b", "c", "a"]);

    // 틀린 비밀은 거절이다
    let wrong = format!("GET /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nx-b-studio-proxy-secret: {}\r\nx-forwarded-user: alice\r\nConnection: close\r\n\r\n", "x".repeat(40));
    assert_eq!(raw_request(engine.port, &wrong).await.status(), 401);
}

#[tokio::test]
async fn 사용자를_확인하지_못한_요청과_판단을_끈_게이트는_세션_데이터를_주지_않는다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());

    // 판단을 끈 게이트(시험용): 누가 보냈는지 모르므로 세션 데이터를 주지 않는다
    let disabled = start(dir.path(), &[("HOME", "/nonexistent-home")], AuthGate::disabled()).await;
    for target in ["/api/sessions", "/api/sessions/a", "/api/sessions/a/events"] {
        let response = get(&disabled, target).await;
        assert_eq!(response.status(), 501, "{target}");
        assert!(!String::from_utf8_lossy(&response.body).contains("projectId"), "데이터가 새면 안 된다");
    }
    assert_eq!(disabled.app.recover_runs(), 0);

    // Node가 판단하던 요청(Defer): Host가 없는 HTTP/1.0 요청은 앞단이 판단하지 않는다
    let open = start_open(dir.path()).await;
    let no_host = raw_request(open.port, "GET /api/sessions HTTP/1.0\r\n\r\n").await;
    assert_eq!(no_host.status(), 501);
    assert!(!String::from_utf8_lossy(&no_host.body).contains("projectId"));
    assert_eq!(open.app.recover_runs(), 0);

    // 인증을 끈 서버가 모르는 Host로 받은 요청은 앞단이 거절한다
    let foreign = raw_request(open.port, "GET /api/sessions HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n").await;
    assert_eq!(foreign.status(), 403);
}

#[tokio::test]
async fn health는_로그인_없이_열리고_세션_폴더를_읽지_않는다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let secret = "s".repeat(40);
    let env = [("HOME", "/nonexistent-home"), ("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", secret.as_str())];
    let engine = start(dir.path(), &env, AuthGate::with_env(Env::from_pairs(env.iter().map(|(k, v)| (k.to_string(), v.to_string()))))).await;
    let health = get(&engine, "/api/health").await;
    assert_eq!(health.status(), 200);
    assert_eq!(header(&health, "content-type").as_deref(), Some("application/json"));
    // 키 순서까지 Node(`Response.json({ status, app, terminal, experimental, apiVersion })`)와 같다
    assert_eq!(String::from_utf8_lossy(&health.body), r#"{"status":"ok","app":"b-studio","terminal":false,"experimental":false,"apiVersion":1}"#);
    assert_eq!(engine.app.recover_runs(), 0);
    // 다른 메서드는 501
    assert_eq!(raw_request(engine.port, &request("POST", "/api/health")).await.status(), 501);
}

#[tokio::test]
async fn health의_terminal과_experimental은_node와_같은_규칙으로_읽는다() {
    let dir = tempfile::tempdir().unwrap();
    let body = |env: Vec<(&'static str, &'static str)>| {
        let dir = dir.path().to_path_buf();
        async move {
            let mut pairs = vec![("HOME", "/nonexistent-home")];
            pairs.extend(env);
            let engine = start(&dir, &pairs, AuthGate::disabled()).await;
            let response = get(&engine, "/api/health").await;
            (json(&response)["terminal"].as_bool().unwrap(), json(&response)["experimental"].as_bool().unwrap())
        }
    };
    // 인증을 끈 개인 PC: 비었거나 host면 열고, container는 실험 기능이 필요하다. 오타는 닫는다
    assert_eq!(body(vec![]).await, (true, false));
    assert_eq!(body(vec![("JANGSEUNG_TERMINAL", " host ")]).await, (true, false));
    assert_eq!(body(vec![("JANGSEUNG_TERMINAL", "container")]).await, (false, false));
    assert_eq!(body(vec![("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "ON")]).await, (true, true));
    assert_eq!(body(vec![("JANGSEUNG_TERMINAL", "hots"), ("JANGSEUNG_EXPERIMENTAL", "1")]).await, (false, true));
    assert_eq!(body(vec![("JANGSEUNG_EXPERIMENTAL", "yes")]).await, (true, false));
    // 인증을 켠 서버 방식: 셋이 모두 맞을 때만 연다
    let secret = "p".repeat(40);
    let secret: &'static str = Box::leak(secret.into_boxed_str());
    let proxy = |extra: Vec<(&'static str, &'static str)>| {
        let mut env = vec![("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", secret)];
        env.extend(extra);
        env
    };
    assert_eq!(body(proxy(vec![])).await.0, false);
    assert_eq!(body(proxy(vec![("JANGSEUNG_SERVER_TERMINAL", "1"), ("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")])).await.0, true);
    assert_eq!(body(proxy(vec![("JANGSEUNG_SERVER_TERMINAL", "1"), ("JANGSEUNG_EXPERIMENTAL", "1")])).await.0, false, "container를 적지 않으면 닫는다");
    assert_eq!(body(proxy(vec![("JANGSEUNG_SERVER_TERMINAL", "true"), ("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")])).await.0, false);
    assert_eq!(body(proxy(vec![("JANGSEUNG_SERVER_TERMINAL", "1"), ("JANGSEUNG_TERMINAL", "container")])).await.0, false);
    // 인증 설정이 틀리면(프록시 비밀이 짧다) 닫는다
    assert_eq!(body(vec![("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", "short"), ("JANGSEUNG_SERVER_TERMINAL", "1"), ("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")]).await.0, false);
}

#[tokio::test]
async fn 치울_것이_있는_폴더도_세션_라우트를_답한다_정리는_뒤에서_돈다() {
    for status in ["ready", "running", "idle"] {
        let dir = tempfile::tempdir().unwrap();
        three_sessions(dir.path());
        // 주인이 죽은 끼어든 세션(샌드박스 정리가 필요하다)·샌드박스를 켜지 않은 세션(터미널 찌꺼기 정리가 필요하다)
        put(dir.path(), "z", &stored("z", "p1", status, dead_pid(), "2026-11-04T00:00:00.000Z", "[]"));
        let engine = start_open(dir.path()).await;
        for target in ["/api/sessions", "/api/sessions?projectId=p1", "/api/sessions/a", "/api/sessions/z", "/api/sessions/a/events"] {
            let response = get(&engine, target).await;
            assert_eq!(response.status(), 200, "{status}: {target}");
        }
        assert_eq!(get(&engine, "/api/sessions/nope").await.status(), 404);
        assert_eq!(get(&engine, "/api/health").await.status(), 200);
        assert_eq!(engine.app.recover_runs(), 1);
        engine.app.wait_cleanups().await;
    }
    // 정리가 읽는 설정이 Node와 같은 폴더를 가리킨다고 확신할 수 없으면(상대 경로) 아무것도 실행하지 않고 세션 라우트 전부를 501로 답한다
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    put(dir.path(), "z", &stored("z", "p1", "ready", dead_pid(), "2026-11-04T00:00:00.000Z", "[]"));
    let token_file = local_token().1.to_string_lossy().into_owned();
    let pairs = [("HOME", "/nonexistent-home"), ("JANGSEUNG_AGENT_GATEWAY_DIR", "relative/gateway"), ("JANGSEUNG_LOCAL_TOKEN_FILE", token_file.as_str())];
    let engine = start(dir.path(), &pairs, AuthGate::with_env(Env::from_pairs(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string()))))).await;
    for target in ["/api/sessions", "/api/sessions?projectId=p1", "/api/sessions/a", "/api/sessions/z", "/api/sessions/nope", "/api/sessions/a/events"] {
        let response = get(&engine, target).await;
        assert_eq!(response.status(), 501, "{target}");
        let body = json(&response);
        let message = body["error"].as_str().unwrap();
        assert!(message.contains("치울 수 없어") && message.contains("상대 경로"), "까닭이 본문에 있어야 한다: {message}");
        assert!(body.get("projectId").is_none() && !body.is_array());
    }
    assert_eq!(get(&engine, "/api/health").await.status(), 200);
    // 멈춘 세션만 있으면 치울 것이 없다(설정이 틀려도 상관없다)
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let engine = start(dir.path(), &pairs, AuthGate::with_env(Env::from_pairs(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string()))))).await;
    assert_eq!(get(&engine, "/api/sessions/a").await.status(), 200);
}

#[tokio::test]
async fn 모양이_틀린_세션과_주인이_살아_있는_세션은_건너뛰고_나머지를_답한다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    // snapshot.services가 배열이 아니다
    put(dir.path(), "bad", &stored("bad", "p1", "stopped", dead_pid(), "2026-11-09T00:00:00.000Z", "[]").replace(r#""services":[]"#, r#""services":7"#));
    // 주인이 이 프로세스가 아닌 살아 있는 프로세스(부모)다. 주인은 시작한 뒤에 저장하므로 저장 시각이 부모의 시작보다 뒤다(옛 시각이면 다시 쓰인 pid로 본다, #1921)
    put(dir.path(), "owned", &stored("owned", "p1", "ready", unsafe { libc::getppid() } as u32, "2999-01-01T00:00:00.000Z", "[]"));
    let engine = start_open(dir.path()).await;
    let response = get(&engine, "/api/sessions").await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    assert_eq!(ids(&json(&response)), ["b", "c", "a"]);
    assert_eq!(get(&engine, "/api/sessions/bad").await.status(), 404);
    assert_eq!(get(&engine, "/api/sessions/owned").await.status(), 404);
}

#[tokio::test]
async fn 아직_없는_경로와_메서드는_501이고_경로는_원문이_정확히_맞을_때만_받는다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let engine = start_open(dir.path()).await;

    // 다른 메서드(보관 세션을 바꾸는 PATCH·DELETE `/api/sessions/:id`와 POST `/api/sessions/:id/delete`는 ADR-257이, POST `/api/sessions`는 ADR-258이 답한다: tests/engine_mutate.rs·engine_create.rs)
    for (method, target) in [("DELETE", "/api/sessions"), ("PATCH", "/api/sessions"), ("PUT", "/api/sessions/a"), ("OPTIONS", "/api/sessions"), ("POST", "/api/sessions/a")] {
        let response = raw_request(engine.port, &request(method, target)).await;
        assert_eq!(response.status(), 501, "{method} {target}");
    }
    // HEAD는 본문 없이 머리만 온다
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    stream.write_all(request("HEAD", "/api/sessions").as_bytes()).await.unwrap();
    let mut head = Vec::new();
    stream.read_to_end(&mut head).await.unwrap();
    assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 501"), "{}", String::from_utf8_lossy(&head));
    // 아직 옮기지 않은 경로(세션 터미널의 세 라우트는 ADR-278이, 에이전트 목록과 통로는 ADR-341이 답한다: tests/engine_terminal_route.rs·engine_agents.rs)
    for target in ["/", "/api/ai-accounts", "/api/sessions/a/terminal/x", "/api/agents/x", "/api/agents/", "/api/sessions/a/status", "/api/projects", "/api/sessions/a/events/x", "/api/fleets"] {
        let response = get(&engine, target).await;
        assert_eq!(response.status(), 501, "{target}");
        assert_eq!(header(&response, "content-type").as_deref(), Some("application/json"));
        assert!(json(&response)["error"].as_str().is_some_and(|text| !text.is_empty() && !text.contains("ADR")));
    }
    // 같은 세션이라도 원문이 정확히 맞지 않으면 받지 않는다(Node는 정규화·디코드해 맞춘다)
    for target in [
        "/api/sessions/",
        "//api/sessions",
        "/api/sessions//a",
        "/api/sessions/a/",
        "/api/sessions/./a",
        "/api/sessions/../sessions/a",
        "/api/sessions/%2e/a",
        "/api/sessions/%61",
        "/api/sessions/a%2Fb",
        "/api/sessions/a%00",
        "/API/sessions",
        "/api/Sessions/a",
        "/api/sessions/a/events/",
        "/api/sessions/%2e%2e",
        "/api/sessions/.",
        "/api/sessions/..",
    ] {
        let response = get(&engine, target).await;
        assert_eq!(response.status(), 501, "{target}");
    }
    // 정확히 맞는 것은 받는다. 쿼리는 경로에 영향을 주지 않는다
    assert_eq!(get(&engine, "/api/sessions/a?x=1").await.status(), 200);
    // 본문이 있는 GET은 Node가 연결을 다르게 다루므로 받지 않는다
    let with_body = raw_request(engine.port, &format!("GET /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\n{}Content-Length: 2\r\nConnection: close\r\n\r\n{{}}", cookie_line())).await;
    assert_eq!(with_body.status(), 501);
}

#[tokio::test]
async fn 복구는_첫_세션_요청_때_한_번만_하고_동시_요청에도_한_번이다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let engine = start_open(dir.path()).await;
    // 세션이 아닌 요청은 복구하지 않는다
    assert_eq!(get(&engine, "/api/health").await.status(), 200);
    assert_eq!(get(&engine, "/api/ai-accounts").await.status(), 501);
    assert_eq!(engine.app.recover_runs(), 0);

    let port = engine.port;
    let tasks: Vec<_> = (0..16).map(|_| tokio::spawn(async move { raw_request(port, &request("GET", "/api/sessions")).await })).collect();
    for task in tasks {
        let response = task.await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(ids(&json(&response)), ["b", "c", "a"]);
    }
    assert_eq!(engine.app.recover_runs(), 1);

    // 복구한 뒤에 생긴 세션은 보이지 않는다(Node는 프로세스마다 한 번 읽는다)
    put(dir.path(), "late", &stored("late", "p1", "stopped", dead_pid(), "2026-11-20T00:00:00.000Z", "[]"));
    assert_eq!(ids(&json(&get(&engine, "/api/sessions").await)), ["b", "c", "a"]);
    assert_eq!(get(&engine, "/api/sessions/late").await.status(), 404);
    assert_eq!(engine.app.recover_runs(), 1);
}

#[tokio::test]
async fn 세션이_하나도_없는_폴더도_빈_목록으로_답한다() {
    let dir = tempfile::tempdir().unwrap();
    let engine = start_open(dir.path()).await;
    let response = get(&engine, "/api/sessions").await;
    assert_eq!((response.status(), String::from_utf8_lossy(&response.body).into_owned()), (200, "[]".to_string()));
    // 폴더 자체가 없어도 같다
    let engine = start_open(&dir.path().join("없는 폴더")).await;
    assert_eq!(String::from_utf8_lossy(&get(&engine, "/api/sessions").await.body), "[]");
}

#[tokio::test]
async fn 연결을_열어_두고_간격마다_주석_줄을_보낸다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let env = token_env();
    let app = Arc::new(EngineApp::new(dir.path().to_path_buf(), env.clone()).with_ping_every(Duration::from_millis(80)));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (_stop, stopped) = oneshot::channel::<()>();
    let router = engine_router(app, AuthGate::with_env(env));
    tokio::spawn(async move {
        serve(listener, router, async {
            let _ = stopped.await;
        })
        .await;
    });
    // 되감기가 끝난 뒤에도 연결이 닫히지 않고 ping이 두 번 이상 온다
    let (_, body) = read_events(port, "/api/sessions/b/events", ": ping\n\n: ping\n\n").await;
    assert!(body.contains("snapshot_sync"), "{body}");
    assert!(body.matches(": ping\n\n").count() >= 1, "{body}");
    assert!(body.find("snapshot_sync").unwrap() < body.find(": ping").unwrap(), "되감기가 먼저다");
}

#[tokio::test]
async fn 인증을_끈_서버는_로컬_토큰_쿠키가_없거나_틀리면_세션_데이터를_주지_않고_맞으면_준다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let engine = start_open(dir.path()).await;
    let token = local_token().2.clone();
    let wrong_cookies = [
        None,
        Some("b_studio_local=".to_string()),
        Some("b_studio_local=wrong".to_string()),
        Some(format!("b_studio_local={token}0")),
        Some(format!("b_studio_local={}", &token[..63])),
        Some(format!("other={token}")),
        // 같은 이름이 둘이면 앞 것만 본다
        Some(format!("b_studio_local=wrong; b_studio_local={token}")),
    ];
    for cookie in &wrong_cookies {
        for target in ["/api/sessions", "/api/sessions/a", "/api/sessions/a/events", "/api/sessions/nope", "/api/projects"] {
            let response = raw_request(engine.port, &request_with_cookie(target, cookie.as_deref())).await;
            // 인증 없는 서버의 Node와 같은 거절(auth_front.rs의 기대): 403과 같은 글
            assert_eq!(response.status(), 403, "{cookie:?} {target}");
            assert_eq!(String::from_utf8_lossy(&response.body), r#"{"error":"인증 없이 띄운 스튜디오는 로컬 토큰이 있는 요청만 받습니다. `studio` 명령이나 터미널 작업대(desk)로 부르세요"}"#);
        }
    }
    assert_eq!(engine.app.recover_runs(), 0, "거절한 요청은 복구도 시작하지 않는다");
    // 맞는 쿠키는 받는다(맨 앞의 것이 맞을 때는 뒤에 다른 값이 와도 받는다)
    for cookie in [format!("b_studio_local={token}"), format!("a=1; b_studio_local={token}; b_studio_local=wrong")] {
        let response = raw_request(engine.port, &request_with_cookie("/api/sessions", Some(&cookie))).await;
        assert_eq!(response.status(), 200, "{cookie}");
        assert_eq!(ids(&json(&response)), ["b", "c", "a"]);
    }
    // 상태 확인은 쿠키 없이 열린다
    assert_eq!(raw_request(engine.port, &request_with_cookie("/api/health", None)).await.status(), 200);
}

#[tokio::test]
async fn 토큰_파일이_없으면_앞단은_판단하지_않고_세션_데이터를_주지_않는다() {
    let dir = tempfile::tempdir().unwrap();
    three_sessions(dir.path());
    let missing = dir.path().join("없는/local-token").to_string_lossy().into_owned();
    let env = [("HOME", "/nonexistent-home"), ("JANGSEUNG_LOCAL_TOKEN_FILE", missing.as_str())];
    let engine = start(dir.path(), &env, AuthGate::with_env(Env::from_pairs(env.iter().map(|(k, v)| (k.to_string(), v.to_string()))))).await;
    // 쿠키가 있어도 파일을 읽지 못하면 Defer이고 이 엔진에는 Node가 없으므로 데이터를 주지 않는다(501)
    for target in ["/api/sessions", "/api/sessions/a", "/api/sessions/a/events"] {
        let response = get(&engine, target).await;
        assert_eq!(response.status(), 501, "{target}");
        assert!(!String::from_utf8_lossy(&response.body).contains("projectId"));
    }
    assert_eq!(engine.app.recover_runs(), 0);
}
