//! `--engine rust`의 에이전트 목록(`GET /api/agents`)과 통로(`GET /api/agents/stream`, ADR-341)를 실제 소켓으로 본다.
//! 세션 저장 폴더·홈·프로젝트 폴더는 모두 임시 폴더다(`HOME`도 임시 폴더라 사용자의 `~/.claude.json`을 읽지도 쓰지도 않는다). 진짜 docker·모델·Node는 쓰지 않는다(가짜 docker 스크립트만).
//! 사진(Node와 같은 답)은 `session-rust-baseline.test.ts`가 맡고, 여기는 열람 권한(막는 쪽)·501 범위·통로의 조각을 본다.
mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::serve::{Access, EngineApp};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{raw_request, RawResponse};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECRET: &str = "0123456789abcdef0123456789abcdef-secret";
const SAVED_AT: &str = "2026-11-01T00:00:00.000Z";

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    docker: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, bin) = (root.join("sessions"), root.join("home"), root.join("bin"));
        for dir in [&sessions, &home, &bin, &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docker = bin.join("docker");
        // 부를 때마다 아무것도 하지 않고 성공한다. `slow` 파일이 있으면 `down`이 1초 걸린다
        let script = format!("#!/bin/sh\ncase \"$*\" in\n  *' down '*) [ -f '{root}/slow' ] && sleep 1;;\nesac\nexit 0\n", root = root.display());
        common::write_executable(&docker, &script);
        World { _temp: temp, root, sessions, home, docker }
    }

    fn env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
        ];
        pairs.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        pairs
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.sessions.join(name)
    }

    /// 세션 하나를 쓴다. `name`은 폴더 이름(`<프로젝트>-<id>`), `snapshot_extra`는 스냅샷에 더할 필드(JSON 조각, 앞에 쉼표 없이)
    fn session(&self, name: &str, status: &str, pid: u32, snapshot_extra: &str) -> PathBuf {
        let id = name.rsplit('-').next().unwrap();
        let home = self.dir(name);
        let extra = if snapshot_extra.is_empty() { String::new() } else { format!(",{snapshot_extra}") };
        let text = format!(
            r#"{{"version":1,"savedAt":"{SAVED_AT}","owner":{{"pid":{pid}}},"snapshot":{{"id":"{id}","projectId":"p1","projectName":"p1","status":"{status}","mode":"claude-code","running":false,"services":[],"checkpoints":[]{work}{extra}}},"history":[],"sandbox":{{"id":"studio-p1-abc123","provider":"local-docker"}}}}"#,
            work = if extra.contains("\"workDir\"") { String::new() } else { format!(r#","workDir":{}"#, serde_json::to_string(&home.to_string_lossy()).unwrap()) },
        );
        let file = home.join(".git/b-studio/session.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        home
    }
}

fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

struct Engine {
    port: u16,
    /// 로컬 토큰(인증을 끈 모드는 상태 확인 말고는 모든 요청에 쿠키로 요구한다)
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

async fn start_with(world: &World, extra_env: &[(&str, &str)], gate: Option<AuthGate>) -> Engine {
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    // 엔진이 시작할 때 만드는 것과 같은 코드로 토큰 파일을 만든다
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = Arc::new(EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.docker.to_str().unwrap()));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel::<()>();
    let router = engine_router(app.clone(), gate.unwrap_or_else(|| AuthGate::with_env(Env::from_pairs(pairs))));
    tokio::spawn(async move {
        serve(listener, router, async {
            let _ = stopped.await;
        })
        .await;
    });
    Engine { port, token, app, _stop: stop }
}

async fn start(world: &World) -> Engine {
    start_with(world, &[], None).await
}

/// 인증을 프록시 방식으로 켠 엔진. 관리자는 `root`
async fn start_proxy(world: &World) -> Engine {
    start_with(world, &[("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET), ("JANGSEUNG_AUTH_ADMINS", "root, boss")], None).await
}

async fn send(engine: &Engine, method: &str, target: &str, headers: &[(&str, &str)], body: Option<&str>) -> RawResponse {
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(body) = body {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    if let Some(body) = body {
        head.push_str(body);
    }
    raw_request(engine.port, &head).await
}

async fn get(engine: &Engine, target: &str) -> RawResponse {
    send(engine, "GET", target, &[], None).await
}

fn as_user<'a>(user: &'a str) -> Vec<(&'static str, &'a str)> {
    vec![("x-b-studio-proxy-secret", SECRET), ("x-forwarded-user", user)]
}

fn json(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}



fn items(response: &RawResponse) -> Vec<Value> {
    json(response)["items"].as_array().unwrap_or_else(|| panic!("items가 없다: {}", String::from_utf8_lossy(&response.body))).clone()
}

fn ids(values: &[Value], key: &str) -> Vec<String> {
    let mut out: Vec<String> = values.iter().map(|value| value[key].as_str().unwrap().to_owned()).collect();
    out.sort();
    out
}

async fn open_stream(engine: &Engine, headers: &[(&str, &str)]) -> (TcpStream, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    let mut head = format!("GET /api/agents/stream HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n", engine.token);
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.unwrap();
    (stream, Vec::new())
}

/// 지금까지 온 글 중 `data: ` 줄 JSON. 마지막 줄은 끝이 `\n\n`으로 닫힌 것만 센다(쓰다 만 조각은 세지 않는다)
async fn read_until(stream: &mut TcpStream, buf: &mut Vec<u8>, want: impl Fn(&[Value]) -> bool) -> (String, Vec<Value>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let text = String::from_utf8_lossy(buf).into_owned();
        let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
        let closed = body.rfind("\n\n").map_or("", |end| &body[..end + 2]);
        let frames: Vec<Value> = closed.lines().filter_map(|line| line.strip_prefix("data: ")).filter_map(|data| serde_json::from_str(data).ok()).collect();
        if want(&frames) {
            return (text, frames);
        }
        assert!(tokio::time::Instant::now() < deadline, "조각이 오지 않았다: {text}");
        let mut chunk = [0u8; 65536];
        if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(300), stream.read(&mut chunk)).await {
            if n == 0 {
                return (text, frames);
            }
            buf.extend_from_slice(&chunk[..n]);
        }
    }
}

const ITEM_KEYS: [&str; 10] = ["kind", "id", "title", "projectName", "href", "state", "lastActivityAt", "tokens", "gate", "pendingFiles"];

#[tokio::test]
async fn 목록은_node와_같은_칸_순서와_정렬이고_세션_목록과_같은_세션만_보인다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    world.session("p1-bbbb", "stopped", dead_pid(), r#""label":"  이름 있는 세션  ""#);
    let engine = start(&world).await;
    let r = get(&engine, "/api/agents").await;
    assert_eq!(r.status(), 200, "{}", String::from_utf8_lossy(&r.body));
    let body = json(&r);
    let list = items(&r);
    let sessions = json(&get(&engine, "/api/sessions").await);
    let session_ids = ids(sessions.as_array().unwrap(), "id");
    assert_eq!(ids(&list, "id"), session_ids, "에이전트 목록의 세션 집합이 /api/sessions와 같아야 한다");
    assert_eq!(list.len(), 2);
    let keys: Vec<&str> = list[0].as_object().unwrap().keys().map(String::as_str).collect();
    for expected in ["kind", "id", "title", "projectName", "href", "state", "lastActivityAt", "gate"] {
        assert!(keys.contains(&expected), "{expected}가 없다: {keys:?}");
    }
    let position = |name: &str| keys.iter().position(|key| *key == name).unwrap();
    assert!(ITEM_KEYS.iter().filter(|key| keys.contains(key)).map(|key| position(key)).is_sorted(), "칸 순서가 다르다: {keys:?}");
    let titled = list.iter().find(|item| item["id"] == "bbbb").unwrap();
    assert_eq!(titled["title"], "이름 있는 세션", "label을 다듬어 제목으로 쓴다");
    assert_eq!(titled["state"], "stopped");
    assert_eq!(titled["href"], "/sessions/bbbb");
    assert_eq!(body["totals"], serde_json::json!({"total": 2, "attention": 0, "working": 0, "tokens": {"inputTokens": 0, "outputTokens": 0, "cacheReadTokens": 0, "cacheWriteTokens": 0}}));
    // 같은 순위면 마지막 활동이 늦은 것이 앞이다
    let times: Vec<&str> = list.iter().map(|item| item["lastActivityAt"].as_str().unwrap()).collect();
    assert!(times.windows(2).all(|pair| pair[0] >= pair[1]), "{times:?}");
}

#[tokio::test]
async fn 로그인하지_않은_요청은_목록도_통로도_열지_못하고_세션을_드러내지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    for path in ["/api/agents", "/api/agents/stream"] {
        // 쿠키 없이
        let r = raw_request(engine.port, &format!("GET {path} HTTP/1.1\r\nHost: localhost:3000\r\nConnection: close\r\n\r\n")).await;
        assert_ne!(r.status(), 200, "{path}");
        assert!(!String::from_utf8_lossy(&r.body).contains("aaaa"), "{path}: 세션이 드러났다");
        // 틀린 쿠키로
        let r = raw_request(engine.port, &format!("GET {path} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local=nope\r\nConnection: close\r\n\r\n")).await;
        assert_ne!(r.status(), 200, "{path}");
        assert!(!String::from_utf8_lossy(&r.body).contains("aaaa"), "{path}: 세션이 드러났다");
    }
    // 본문이 붙은 요청은 다른 라우트로 취급한다(501)
    let r = send(&engine, "GET", "/api/agents", &[], Some("{}")).await;
    assert_ne!(r.status(), 200);
}

#[tokio::test]
async fn 프록시_로그인은_세션_목록과_같은_세션을_보고_헤더가_틀리면_아무것도_받지_못한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), r#""owner":"alice""#);
    world.session("p1-bbbb", "stopped", dead_pid(), r#""owner":"bob""#);
    let engine = start_proxy(&world).await;
    for user in ["alice", "bob", "root"] {
        let headers = as_user(user);
        let agents = send(&engine, "GET", "/api/agents", &headers, None).await;
        let sessions = send(&engine, "GET", "/api/sessions", &headers, None).await;
        assert_eq!(agents.status(), 200, "{user}");
        let seen = ids(&items(&agents), "id");
        let expected = ids(json(&sessions).as_array().unwrap(), "id");
        assert_eq!(seen, expected, "{user}: 세션 목록과 같은 집합이어야 한다");
    }
    // 비밀이 틀리거나 사용자가 없으면 목록도 통로도 열리지 않는다
    for headers in [vec![("x-b-studio-proxy-secret", "x"), ("x-forwarded-user", "alice")], vec![("x-forwarded-user", "alice")], vec![("x-b-studio-proxy-secret", SECRET)]] {
        for path in ["/api/agents", "/api/agents/stream"] {
            let r = send(&engine, "GET", path, &headers, None).await;
            assert_ne!(r.status(), 200, "{path} {headers:?}");
            assert!(!String::from_utf8_lossy(&r.body).contains("aaaa"));
        }
    }
}

#[tokio::test]
async fn 통로는_전체를_먼저_보내고_바뀐_것이_없으면_조각을_보내지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    world.session("p1-bbbb", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    let (mut stream, mut buf) = open_stream(&engine, &[]).await;
    let (head, frames) = read_until(&mut stream, &mut buf, |frames| !frames.is_empty()).await;
    assert!(head.to_ascii_lowercase().contains("content-type: text/event-stream"), "{head}");
    assert_eq!(frames[0]["type"], "full");
    assert_eq!(ids(frames[0]["items"].as_array().unwrap(), "id"), ["aaaa", "bbbb"]);
    assert_eq!(frames[0]["totals"]["total"], 2);
    // 보관 세션은 바뀌지 않으므로 5초 새로고침에도 조각이 오지 않는다(바뀐 것이 없으면 보내지 않는다)
    tokio::time::sleep(Duration::from_millis(5600)).await;
    let (_, frames) = read_until(&mut stream, &mut buf, |_| true).await;
    assert_eq!(frames.len(), 1, "바뀐 것이 없는데 조각이 왔다: {frames:?}");
}

#[tokio::test]
async fn 통로는_여덟_개까지만_열고_아홉째는_429이며_끊으면_자리가_돌아온다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    let mut open = Vec::new();
    for _ in 0..8 {
        let (mut stream, mut buf) = open_stream(&engine, &[]).await;
        let (_, frames) = read_until(&mut stream, &mut buf, |frames| !frames.is_empty()).await;
        assert_eq!(frames[0]["type"], "full");
        open.push(stream);
    }
    let r = send(&engine, "GET", "/api/agents/stream", &[], None).await;
    assert_eq!(r.status(), 429, "{}", String::from_utf8_lossy(&r.body));
    drop(open.pop());
    // 끊김은 서버가 알아챌 때 돌려준다(최대 몇 초)
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let r = tokio::time::timeout(Duration::from_secs(3), async { send(&engine, "GET", "/api/agents/stream", &[], None).await }).await;
        if let Ok(r) = r {
            if r.status() != 429 {
                assert_eq!(r.status(), 200);
                break;
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "자리가 돌아오지 않았다");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test]
async fn 모르는_것이_있으면_목록_전체가_501이다() {
    let _serial = SERIAL.lock().await;
    // 작업 분해 계획 기록이 있다
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let plans = world.root.join("plans");
    std::fs::create_dir_all(&plans).unwrap();
    std::fs::write(plans.join("x.json"), "{}").unwrap();
    let engine = start_with(&world, &[("JANGSEUNG_TASK_PLANS_DIR", plans.to_str().unwrap())], None).await;
    for path in ["/api/agents", "/api/agents/stream"] {
        let r = send(&engine, "GET", path, &[], None).await;
        assert_eq!(r.status(), 501, "{path}: {}", String::from_utf8_lossy(&r.body));
    }
    // 플릿 기록 폴더가 상대 경로다
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let engine = start_with(&world, &[("JANGSEUNG_FLEETS_DIR", "relative/fleets")], None).await;
    assert_eq!(send(&engine, "GET", "/api/agents", &[], None).await.status(), 501);
    // 토큰 한도가 걸린 세션
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), r#""tokenLimit":1000"#);
    let engine = start(&world).await;
    assert_eq!(send(&engine, "GET", "/api/agents", &[], None).await.status(), 501);
    // 저장 파일에서 되살린 에이전트 장부가 있는 보관 세션
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let file = world.dir("p1-aaaa").join(".git/b-studio/session.json");
    let mut saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    saved["agentLedger"] = serde_json::json!({"main": {}});
    std::fs::write(&file, saved.to_string()).unwrap();
    let engine = start(&world).await;
    assert_eq!(send(&engine, "GET", "/api/agents", &[], None).await.status(), 501);
    // 기록이 없고 세션이 없으면 빈 목록이다(모르는 것이 없다)
    let world = World::new();
    let engine = start(&world).await;
    let r = send(&engine, "GET", "/api/agents", &[], None).await;
    assert_eq!(r.status(), 200);
    assert_eq!(json(&r), serde_json::json!({"items": [], "totals": {"total": 0, "attention": 0, "working": 0, "tokens": {"inputTokens": 0, "outputTokens": 0, "cacheReadTokens": 0, "cacheWriteTokens": 0}}}));
}

#[tokio::test]
async fn 단가가_없으면_cli가_보고한_비용의_합을_게이트_다음_칸에_싣고_단가가_있으면_닫는다() {
    let _serial = SERIAL.lock().await;
    let history = serde_json::json!([
        {"type": "run_started", "runId": "r1", "request": "첫 요청", "by": "local", "via": "terminal", "at": "2026-11-01T00:00:00.000Z", "backend": "claude-code"},
        {"type": "run_usage", "runId": "r1", "model": "m", "usage": {"inputTokens": 1, "outputTokens": 1, "cacheReadTokens": 0, "cacheWriteTokens": 0}, "costUsd": 0.1},
        {"type": "run_started", "runId": "r2", "request": "둘째 요청", "by": "local", "via": "terminal", "at": "2026-11-01T00:01:00.000Z", "backend": "claude-code"},
        {"type": "run_usage", "runId": "r2", "model": "m", "usage": {"inputTokens": 1, "outputTokens": 1, "cacheReadTokens": 0, "cacheWriteTokens": 0}, "costUsd": 0.2},
        {"type": "run_started", "runId": "r3", "request": "셋째 요청", "by": "local", "via": "terminal", "at": "2026-11-01T00:02:00.000Z", "backend": "claude-code"},
        {"type": "run_usage", "runId": "r3", "model": "m", "usage": {"inputTokens": 1, "outputTokens": 1, "cacheReadTokens": 0, "cacheWriteTokens": 0}, "costUsd": 0.3}
    ]);
    let write = |world: &World| {
        world.session("p1-aaaa", "stopped", dead_pid(), "");
        let file = world.dir("p1-aaaa").join(".git/b-studio/session.json");
        let mut saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        saved["history"] = history.clone();
        std::fs::write(&file, saved.to_string()).unwrap();
    };
    let world = World::new();
    write(&world);
    let engine = start(&world).await;
    let r = get(&engine, "/api/agents").await;
    assert_eq!(r.status(), 200, "{}", String::from_utf8_lossy(&r.body));
    let body = String::from_utf8_lossy(&r.body).into_owned();
    // 최신 실행부터 더한 값(Node의 sessionCostUsd): (0.3 + 0.2) + 0.1 = 0.6. 오래된 것부터면 0.6000000000000001이다
    assert!(body.contains(r#""costUsd":0.6,"#) || body.contains(r#""costUsd":0.6}"#), "{body}");
    assert!(body.find(r#""gate":"#).unwrap() < body.find(r#""costUsd":"#).unwrap(), "비용은 게이트 다음 칸이다: {body}");
    assert_eq!(items(&r)[0]["costUsd"], 0.6);
    // 단가를 정한 환경은 계산을 옮기지 않아 닫는다
    let world = World::new();
    write(&world);
    let engine = start_with(&world, &[("JANGSEUNG_PRICE_INPUT_PER_M", "1")], None).await;
    let r = send(&engine, "GET", "/api/agents", &[], None).await;
    assert_eq!(r.status(), 501, "{}", String::from_utf8_lossy(&r.body));
    // 비용이 숫자가 아니면 닫는다
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let file = world.dir("p1-aaaa").join(".git/b-studio/session.json");
    let mut saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    saved["history"] = serde_json::json!([
        {"type": "run_started", "runId": "r1", "request": "요청"},
        {"type": "run_usage", "runId": "r1", "model": "m", "usage": {"inputTokens": 1, "outputTokens": 1, "cacheReadTokens": 0, "cacheWriteTokens": 0}, "costUsd": "0.1"}
    ]);
    std::fs::write(&file, saved.to_string()).unwrap();
    let engine = start(&world).await;
    assert_eq!(send(&engine, "GET", "/api/agents", &[], None).await.status(), 501);
}

#[tokio::test]
async fn 엔진은_사용자를_확인하지_못한_요청에는_세션을_답하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    let headers = axum::http::HeaderMap::new();
    for path in ["/api/agents", "/api/agents/stream"] {
        let uri: axum::http::Uri = path.parse().unwrap();
        for access in [Access::Public, Access::NotJudged, Access::Deferred] {
            let response = engine.app.handle(access.clone(), &axum::http::Method::GET, &uri, &headers, axum::body::Body::empty()).await;
            assert_eq!(response.status(), 501, "{path} {access:?}");
            let body = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            assert!(!String::from_utf8_lossy(&body).contains("aaaa"), "{path} {access:?}: 세션이 드러났다");
        }
        let allowed = engine.app.handle(Access::Allowed { user: "local".to_owned() }, &axum::http::Method::GET, &uri, &headers, axum::body::Body::empty()).await;
        let status = allowed.status();
        let text = if status == 200 && path.ends_with("stream") { String::new() } else { String::from_utf8_lossy(&axum::body::to_bytes(allowed.into_body(), 1 << 20).await.unwrap()).into_owned() };
        assert_eq!(status, 200, "{path}: {text}");
    }
}

#[tokio::test]
async fn 개입이_필요한_세션이_앞에_서고_합계가_센다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    world.session("p1-bbbb", "failed", dead_pid(), r#""error":"\u001b[31m컨테이너가 죽었습니다\u001b[0m\n둘째 줄""#);
    world.session("p1-cccc", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    let r = get(&engine, "/api/agents").await;
    assert_eq!(r.status(), 200, "{}", String::from_utf8_lossy(&r.body));
    let list = items(&r);
    assert_eq!(list[0]["id"], "bbbb", "개입 필요가 가장 앞이다");
    assert_eq!(list[0]["state"], "stopped", "보관 세션은 멈춘 것으로 되살아나고 오류 글은 남는다");
    assert_eq!(list[0]["attention"], "error");
    assert!(list[0]["reason"].as_str().is_some_and(|reason| !reason.is_empty() && !reason.contains('\n')), "{}", list[0]);
    assert_eq!(json(&r)["totals"]["attention"], 1);
    assert_eq!(json(&r)["totals"]["total"], 3);
}
