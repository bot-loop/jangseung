//! `--engine rust`의 정리 실행(ADR-256, #1518): 복구가 돌려준 치울 것을 Node(`sessions.ts`의 `recoverOne`·`cleanupSandbox`·`cleanupTerminalLeftovers`)와 같은 순서·조건으로 실행하는지
//! 실제 소켓과 **가짜 docker**(임시 폴더의 셸 스크립트)로 본다. 진짜 docker·모델·Node는 쓰지 않는다. 세션 저장 폴더·관문 폴더·임시 폴더는 모두 임시 폴더다.
//!
//! 가짜 docker는 부를 때마다 `<작업 폴더>\t<인자>`를 기록 파일에 덧붙인다. `fail-down` 파일이 있으면 `compose ... down`이 실패하고, `slow` 파일이 있으면 `down`이 1초 걸린다.
//! 스크립트를 쓰고 바로 실행하는 시험이 같은 프로세스에서 겹치면 "text file busy"가 날 수 있어, 이 파일의 시험은 한 번에 하나씩 돈다(`SERIAL`).
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jangseung_guard::js_json::JsValue;
use jangseung_server::auth::Env;
use jangseung_server::engine::cleanup::CLEANED;
use jangseung_server::engine::recover::CLEANING_UP;
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use jangseung_session::json_text::parse_encoded;
use common::{raw_request, RawResponse};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const HISTORY: &str = r#"[{"type":"run_started","runId":"r1","request":"만들어 줘","at":"2026-11-01T00:00:00.000Z"},{"type":"run_finished","runId":"r1","status":"ok","summary":"끝"}]"#;
const OLD_SAVED_AT: &str = "2026-11-01T00:00:00.000Z";

/// 저장 파일의 글자. `sandbox`는 JSON 글자 그대로 받는다(저장된 제공자·id를 시험이 정한다)
fn stored(id: &str, status: &str, pid: u32, work_dir: &Path, sandbox: &str) -> String {
    format!(
        r#"{{"version":1,"savedAt":"{OLD_SAVED_AT}","owner":{{"pid":{pid}}},"snapshot":{{"id":"{id}","projectId":"p1","projectName":"p1","workDir":{work_dir},"status":"{status}","mode":"claude-code","running":false,"owner":"dev","services":[],"checkpoints":[{{"sha":"a"}}],"repository":{{"branch":"main"}}}},"history":{HISTORY},"demoIndex":0,"sourceDirtyFiles":0,"sandbox":{sandbox}}}"#,
        work_dir = serde_json::to_string(&work_dir.to_string_lossy()).unwrap()
    )
}

const SANDBOX: &str = r#"{"id":"studio-p1-abc123","provider":"local-docker"}"#;

fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn session_file(root: &Path, dir: &str) -> PathBuf {
    root.join(dir).join(".git/b-studio/session.json")
}

fn put(root: &Path, dir: &str, text: &str) {
    let file = session_file(root, dir);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// 시험 한 번의 세계: 세션 폴더·관문 폴더·임시 폴더·가짜 docker
struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    gateway: PathBuf,
    tmp: PathBuf,
    docker: PathBuf,
    log: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, gateway, tmp, bin) = (root.join("sessions"), root.join("gateway"), root.join("tmp"), root.join("bin"));
        for dir in [&sessions, &gateway, &tmp, &bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let (docker, log) = (bin.join("docker"), root.join("docker.log"));
        let script = format!(
            "#!/bin/sh\nprintf '%s\\t%s\\n' \"$PWD\" \"$*\" >> '{log}'\ncase \"$*\" in\n  *' down '*)\n    [ -f '{root}/slow' ] && sleep 1\n    if [ -f '{root}/fail-down' ]; then echo 'boom: 네트워크가 쓰는 중' >&2; exit 1; fi;;\nesac\nexit 0\n",
            log = log.display(),
            root = root.display()
        );
        common::write_executable(&docker, &script);
        World { _temp: temp, root, sessions, gateway, tmp, docker, log }
    }

    fn flag(&self, name: &str) {
        std::fs::write(self.root.join(name), "").unwrap();
    }

    /// 기록한 docker 호출(작업 폴더, 인자)
    fn calls(&self) -> Vec<(String, String)> {
        std::fs::read_to_string(&self.log).unwrap_or_default().lines().map(|line| line.split_once('\t').map(|(a, b)| (a.to_owned(), b.to_owned())).unwrap()).collect()
    }

    fn args(&self) -> Vec<String> {
        self.calls().into_iter().map(|(_, args)| args).collect()
    }

    fn env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("HOME".to_owned(), self.root.join("home").to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.gateway.to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.tmp.to_string_lossy().into_owned()),
            // 인증 없는 서버는 모든 요청에 로컬 토큰 쿠키를 요구한다(ADR-252). 토큰 파일은 임시 폴더에 둔다
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
        ];
        pairs.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        pairs
    }
}

struct Engine {
    port: u16,
    /// 엔진이 시작할 때 만든 로컬 토큰(쿠키로 싣는다)
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

async fn start(world: &World, extra_env: &[(&str, &str)]) -> Engine {
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    // 엔진이 시작할 때 만드는 것과 같은 코드로 토큰 파일을 만든다
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = Arc::new(EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.docker.to_str().unwrap()));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel::<()>();
    let router = engine_router(app.clone(), AuthGate::with_env(Env::from_pairs(pairs)));
    tokio::spawn(async move {
        serve(listener, router, async {
            let _ = stopped.await;
        })
        .await;
    });
    Engine { port, token, app, _stop: stop }
}

async fn get(engine: &Engine, target: &str) -> RawResponse {
    raw_request(engine.port, &format!("GET {target} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n\r\n", engine.token)).await
}

fn json(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}

async fn snapshot(engine: &Engine, id: &str) -> Value {
    json(&get(engine, &format!("/api/sessions/{id}")).await)
}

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

/// SSE를 열어 지정한 글이 본문에 나타날 때까지 읽는다(전체 10초)
async fn read_events(port: u16, token: &str, target: &str, until: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={token}\r\nAccept: text/event-stream\r\n\r\n").as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let n = tokio::time::timeout_at(deadline, stream.read(&mut chunk)).await.unwrap_or_else(|_| panic!("이벤트가 오지 않았다: {}", String::from_utf8_lossy(&raw))).unwrap();
        assert!(n > 0, "이벤트가 오기 전에 연결이 닫혔다");
        raw.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&raw).into_owned();
        if let Some((_, body)) = text.split_once("\r\n\r\n") {
            let decoded = dechunk(body);
            if decoded.contains(until) {
                return decoded;
            }
        }
    }
}

/// 저장 파일의 최상위 키 순서
fn top_keys(text: &str) -> Vec<String> {
    match parse_encoded(text).ok().unwrap() {
        JsValue::Obj(object) => object.entries().iter().map(|(key, _)| key.clone()).collect(),
        _ => panic!("객체가 아닙니다"),
    }
}

/// 게이트웨이 폴더에 이 샌드박스의 관문 설정을 둔다(두 방식의 파일이 섞여 있다)
fn plant_gateway(world: &World, sandbox: &str) -> PathBuf {
    let dir = world.gateway.join(sandbox);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("codex-etc")).unwrap();
    for name in ["b-studio-gateway.json", "b-studio-hook.mjs", "settings.json", "bin/claude", "codex.env", "codex-etc/requirements.toml"] {
        std::fs::write(dir.join(name), "토큰").unwrap();
    }
    dir
}

#[tokio::test]
async fn 끼어든_세션은_뒤에서_정리하고_성공했을_때만_저장_파일을_다시_쓴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.flag("slow");
    let decoy = world.root.join("decoy");
    std::fs::create_dir_all(&decoy).unwrap();
    // 저장된 workDir은 다른 폴더를 가리킨다: 쓰는 곳은 이 글자가 아니라 세션을 읽어 온 폴더다
    let original = stored("a", "ready", dead_pid(), &decoy, SANDBOX);
    put(&world.sessions, "p1-a", &original);
    let gateway = plant_gateway(&world, "studio-p1-abc123");
    let engine = start(&world, &[]).await;

    // 첫 응답은 정리를 기다리지 않는다: 아직 "정리하는 중"이다(가짜 docker의 down이 1초 걸린다)
    let first = std::time::Instant::now();
    let early = snapshot(&engine, "a").await;
    assert!(first.elapsed() < Duration::from_millis(800), "응답이 정리를 기다렸다: {:?}", first.elapsed());
    assert_eq!(early["error"], CLEANING_UP);
    assert_eq!(early["status"], "stopped");
    assert_eq!(std::fs::read_to_string(session_file(&world.sessions, "p1-a")).unwrap(), original, "정리가 끝나기 전에는 파일을 쓰지 않는다");
    let listed_before = json(&get(&engine, "/api/sessions").await);
    assert_eq!(listed_before[0]["updatedAt"], OLD_SAVED_AT);

    // 듣고 있으면 정리가 끝났을 때 status 이벤트가 온다
    let body = read_events(engine.port, &engine.token, "/api/sessions/a/events", "\"type\":\"status\"").await;
    let status_line = body.lines().find(|line| line.contains("\"type\":\"status\"")).unwrap();
    assert_eq!(status_line, format!(r#"data: {{"type":"status","status":"stopped","error":"{CLEANED}"}}"#));
    engine.app.wait_cleanups().await;

    // 끝난 뒤의 스냅샷·목록
    let done = snapshot(&engine, "a").await;
    assert_eq!(done["error"], CLEANED);
    let listed = json(&get(&engine, "/api/sessions").await);
    assert_ne!(listed[0]["updatedAt"], OLD_SAVED_AT, "목록의 updatedAt은 새 savedAt이다");

    // 저장 파일: 같은 키 순서, savedAt·owner·snapshot만 바뀌고 history(전체)와 나머지는 그대로
    let file = session_file(&world.sessions, "p1-a");
    let written = std::fs::read_to_string(&file).unwrap();
    assert_eq!(top_keys(&written), ["version", "savedAt", "owner", "snapshot", "history", "demoIndex", "sourceDirtyFiles", "sandbox"]);
    let (before, after) = (serde_json::from_str::<Value>(&original).unwrap(), serde_json::from_str::<Value>(&written).unwrap());
    assert_ne!(after["savedAt"], before["savedAt"]);
    let saved_at = after["savedAt"].as_str().unwrap();
    assert!(saved_at.len() == 24 && saved_at.ends_with('Z') && saved_at.as_bytes()[10] == b'T', "{saved_at}");
    assert_eq!(listed[0]["updatedAt"], after["savedAt"]);
    assert_eq!(after["owner"], serde_json::json!({ "pid": std::process::id() }));
    assert_eq!(after["snapshot"], done);
    for key in ["version", "history", "demoIndex", "sourceDirtyFiles", "sandbox"] {
        assert_eq!(after[key], before[key], "{key}");
    }
    assert!(!decoy.join(".git").exists(), "저장된 경로 글자의 폴더에는 쓰지 않는다");
    let names: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(names, ["session.json"], "임시 파일이 남지 않는다");

    // docker: 내리기 → 이미지 → 터미널 찌꺼기 순서. 이 컴퓨터 방식이라 컨테이너 지우기는 한 번이다. 모두 임시 폴더에서 부른다
    let args = world.args();
    assert_eq!(
        args,
        [
            "compose --project-name studio-p1-abc123 down --volumes --remove-orphans --rmi local",
            "image ls --filter reference=studio-p1-abc123-* --filter label=com.docker.compose.project=studio-p1-abc123 --format {{.Repository}}:{{.Tag}}",
            "rm --force studio-p1-abc123-agent",
        ]
    );
    assert!(world.calls().iter().all(|(cwd, _)| Path::new(cwd) == world.tmp));
    // 관문 설정은 두 방식 모두 치워진다(이 컴퓨터 방식의 목록과 컨테이너 방식의 목록)
    assert!(!gateway.exists(), "{:?}", std::fs::read_dir(&gateway).map(|d| d.map(|e| e.unwrap().path()).collect::<Vec<_>>()));
}

#[tokio::test]
async fn 내리기가_실패하면_저장_파일을_그대로_두고_실패_글을_남기고_터미널은_치운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.flag("fail-down");
    let original = stored("a", "ready", dead_pid(), Path::new("/w/a"), SANDBOX);
    put(&world.sessions, "p1-a", &original);
    plant_gateway(&world, "studio-p1-abc123");
    let engine = start(&world, &[]).await;
    assert_eq!(get(&engine, "/api/sessions/a").await.status(), 200);
    engine.app.wait_cleanups().await;

    let done = snapshot(&engine, "a").await;
    let error = done["error"].as_str().unwrap();
    let expected_head = "이전 샌드박스 studio-p1-abc123를 정리하지 못했습니다: 샌드박스 studio-p1-abc123를 정리하지 못했습니다\nCommand failed: ";
    assert!(error.starts_with(expected_head), "{error}");
    assert!(error.contains("down --volumes --remove-orphans --rmi local\nboom: 네트워크가 쓰는 중"), "{error}");
    assert_ne!(error, CLEANED);
    // 파일을 쓰지 않는다. 목록의 updatedAt도 그대로다
    assert_eq!(std::fs::read_to_string(session_file(&world.sessions, "p1-a")).unwrap(), original);
    assert_eq!(json(&get(&engine, "/api/sessions").await)[0]["updatedAt"], OLD_SAVED_AT);
    // 실패해도 터미널 찌꺼기는 치운다(Node는 앞 단계가 던지지 않아 이어 간다). 내리기가 실패하면 이미지 지우기는 하지 않는다
    assert_eq!(world.args().last().unwrap(), "rm --force studio-p1-abc123-agent");
    assert!(!world.args().iter().any(|args| args.starts_with("image ")));
    assert!(!world.gateway.join("studio-p1-abc123").exists());
}

#[tokio::test]
async fn idle_세션은_터미널_찌꺼기만_치우고_파일도_스냅샷도_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let original = stored("a", "idle", dead_pid(), Path::new("/w/a"), SANDBOX);
    put(&world.sessions, "p1-a", &original);
    plant_gateway(&world, "studio-p1-abc123");
    let engine = start(&world, &[]).await;
    let before = snapshot(&engine, "a").await;
    assert!(before.get("error").is_none());
    engine.app.wait_cleanups().await;
    assert_eq!(world.args(), ["rm --force studio-p1-abc123-agent"]);
    assert_eq!(snapshot(&engine, "a").await, before);
    assert_eq!(std::fs::read_to_string(session_file(&world.sessions, "p1-a")).unwrap(), original);
    assert!(!world.gateway.join("studio-p1-abc123").exists());
    // 멈춘 세션은 아무것도 부르지 않는다
    let world = World::new();
    put(&world.sessions, "p1-a", &stored("a", "stopped", dead_pid(), Path::new("/w/a"), SANDBOX));
    let engine = start(&world, &[]).await;
    assert_eq!(get(&engine, "/api/sessions/a").await.status(), 200);
    engine.app.wait_cleanups().await;
    assert!(world.calls().is_empty());
}

#[tokio::test]
async fn 샌드박스_id가_b_studio_꼴이_아니면_docker를_하나도_부르지_않는다() {
    let _serial = SERIAL.lock().await;
    for (status, id) in [("ready", "evil-agent"), ("ready", "studio-p1-ABCDEF"), ("idle", "../../etc"), ("idle", "studio-p1-abc123-extra"), ("ready", "studio-p1-abc123\n")] {
        let world = World::new();
        let sandbox = format!(r#"{{"id":{},"provider":"local-docker"}}"#, serde_json::to_string(id).unwrap());
        let original = stored("a", status, dead_pid(), Path::new("/w/a"), &sandbox);
        put(&world.sessions, "p1-a", &original);
        // 남의 관문 폴더(이 id를 안전한 글자로 바꾼 이름)가 있어도 건드리지 않는다
        let victim = world.gateway.join(id.replace(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')), "-"));
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("b-studio-gateway.json"), "남의 설정").unwrap();
        let engine = start(&world, &[]).await;
        let early = snapshot(&engine, "a").await;
        engine.app.wait_cleanups().await;
        assert!(world.calls().is_empty(), "{id}: docker를 불렀다 {:?}", world.args());
        assert!(victim.join("b-studio-gateway.json").exists(), "{id}: 관문 설정을 지웠다");
        assert_eq!(std::fs::read_to_string(session_file(&world.sessions, "p1-a")).unwrap(), original, "{id}");
        let done = snapshot(&engine, "a").await;
        if status == "ready" {
            assert_eq!(early["error"], CLEANING_UP);
            let error = done["error"].as_str().unwrap();
            assert!(error.contains("jangseung이 만든 샌드박스 id가 아닙니다"), "{id}: {error}");
        } else {
            assert!(done.get("error").is_none());
        }
    }
}

#[tokio::test]
async fn 저장한_제공자가_지금_제공자와_다르면_내리지_않는다() {
    let _serial = SERIAL.lock().await;
    // (저장한 sandbox 글자, 실패 글에 들어갈 제공자 글자)
    for (sandbox, shown) in [
        (r#"{"id":"studio-p1-abc123","provider":"kubernetes"}"#, "kubernetes"),
        (r#"{"id":"studio-p1-abc123"}"#, "undefined"),
        (r#"{"id":"studio-p1-abc123","provider":null}"#, "null"),
        (r#"{"id":"studio-p1-abc123","provider":7}"#, "7"),
        (r#"{"id":"studio-p1-abc123","provider":{"a":1}}"#, "[object Object]"),
        (r#"{"id":"studio-p1-abc123","provider":["local-docker"]}"#, "local-docker"),
        (r#"{"id":"studio-p1-abc123","provider":"Local-Docker"}"#, "Local-Docker"),
    ] {
        let world = World::new();
        let original = stored("a", "ready", dead_pid(), Path::new("/w/a"), sandbox);
        put(&world.sessions, "p1-a", &original);
        let engine = start(&world, &[]).await;
        assert_eq!(get(&engine, "/api/sessions/a").await.status(), 200);
        engine.app.wait_cleanups().await;
        let error = snapshot(&engine, "a").await["error"].as_str().unwrap().to_owned();
        assert_eq!(error, format!("이전 샌드박스 studio-p1-abc123를 정리하지 못했습니다: 지금 설정한 샌드박스 제공자(local-docker)가 이 세션을 만든 제공자({shown})와 다릅니다"), "{sandbox}");
        // 컨테이너를 내리지 않고 compose를 부르지 않는다. 터미널 찌꺼기(컨테이너 지우기)는 id 꼴이 맞으니 Node와 같게 치운다
        assert!(!world.args().iter().any(|args| args.starts_with("compose") || args.starts_with("image")), "{sandbox}: {:?}", world.args());
        assert_eq!(std::fs::read_to_string(session_file(&world.sessions, "p1-a")).unwrap(), original);
    }
}

#[tokio::test]
async fn 지금_제공자_설정이_틀리면_node가_던지는_글로_실패하고_내리지_않는다() {
    let _serial = SERIAL.lock().await;
    for (env, expected) in [
        (("JANGSEUNG_SANDBOX_PROVIDER", "podman"), "JANGSEUNG_SANDBOX_PROVIDER는 docker여야 합니다 (지금 값: podman)"),
        (("JANGSEUNG_SANDBOX_PROVIDER", "Kubernetes"), "더는 지원하지 않습니다: Kubernetes 제공자(JANGSEUNG_SANDBOX_PROVIDER=kubernetes)는 지웠습니다. 이 값을 지우면 로컬 Docker로 시작합니다"),
        (("JANGSEUNG_CONTAINER_RUNTIME", "runsc"), "`JANGSEUNG_CONTAINER_RUNTIME`은 더는 지원하지 않습니다. 이 환경 변수를 지우세요"),
    ] {
        let world = World::new();
        let original = stored("a", "ready", dead_pid(), Path::new("/w/a"), SANDBOX);
        put(&world.sessions, "p1-a", &original);
        let engine = start(&world, &[env]).await;
        assert_eq!(get(&engine, "/api/sessions/a").await.status(), 200);
        engine.app.wait_cleanups().await;
        assert_eq!(snapshot(&engine, "a").await["error"], format!("이전 샌드박스 studio-p1-abc123를 정리하지 못했습니다: {expected}"));
        assert!(!world.args().iter().any(|args| args.starts_with("compose")));
        assert_eq!(std::fs::read_to_string(session_file(&world.sessions, "p1-a")).unwrap(), original);
    }
}

#[tokio::test]
async fn 컨테이너_방식이면_지우기가_두_번_불리고_링크_너머는_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put(&world.sessions, "p1-a", &stored("a", "idle", dead_pid(), Path::new("/w/a"), SANDBOX));
    // 관문 폴더가 링크다: 링크 자리만 지우고 너머의 파일은 그대로다(두 방식 모두)
    let outside = world.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    for name in ["b-studio-gateway.json", "settings.json", "b-studio-hook.mjs"] {
        std::fs::write(outside.join(name), "남의 파일").unwrap();
    }
    std::os::unix::fs::symlink(&outside, world.gateway.join("studio-p1-abc123")).unwrap();
    let engine = start(&world, &[("JANGSEUNG_TERMINAL", "container")]).await;
    assert_eq!(get(&engine, "/api/sessions/a").await.status(), 200);
    engine.app.wait_cleanups().await;
    // `disposeSessionTerminal`(지금 방식 = 컨테이너)과 `removeTerminalLeftovers`(둘 다)가 컨테이너를 지운다
    assert_eq!(world.args(), ["rm --force studio-p1-abc123-agent", "rm --force studio-p1-abc123-agent"]);
    assert!(std::fs::symlink_metadata(world.gateway.join("studio-p1-abc123")).is_err(), "링크 자리는 지워진다");
    for name in ["b-studio-gateway.json", "settings.json", "b-studio-hook.mjs"] {
        assert_eq!(std::fs::read_to_string(outside.join(name)).unwrap(), "남의 파일", "{name}");
    }
}

#[tokio::test]
async fn 터미널_방식을_읽지_못하면_지금_방식_지우기만_건너뛰고_두_방식_지우기는_한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put(&world.sessions, "p1-a", &stored("a", "idle", dead_pid(), Path::new("/w/a"), SANDBOX));
    plant_gateway(&world, "studio-p1-abc123");
    // JANGSEUNG_TERMINAL 오타: Node의 `disposeSessionTerminal`은 방식을 읽다 던져 첫 단계를 건너뛰고, `removeTerminalLeftovers`는 두 방식을 모두 치운다(컨테이너는 한 번만 지운다)
    let engine = start(&world, &[("JANGSEUNG_TERMINAL", "kontainer")]).await;
    assert_eq!(get(&engine, "/api/sessions/a").await.status(), 200);
    engine.app.wait_cleanups().await;
    assert_eq!(world.args(), ["rm --force studio-p1-abc123-agent"]);
    assert!(!world.gateway.join("studio-p1-abc123").exists());
}

#[tokio::test]
async fn 이_컴퓨터_방식_관문_설정은_링크_안의_링크도_따라가지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put(&world.sessions, "p1-a", &stored("a", "idle", dead_pid(), Path::new("/w/a"), SANDBOX));
    let dir = world.gateway.join("studio-p1-abc123");
    let outside = world.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("claude"), "남의 파일").unwrap();
    std::fs::write(outside.join("b-studio-gateway.json"), "남의 파일").unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    // 하위 폴더 bin이 링크, 목록의 파일 이름이 링크
    std::os::unix::fs::symlink(&outside, dir.join("bin")).unwrap();
    std::os::unix::fs::symlink(outside.join("b-studio-gateway.json"), dir.join("b-studio-hook.mjs")).unwrap();
    // 이 코드가 쓰지 않는 이름의 파일(사용자가 둔 것)은 지우지 않는다: 폴더째 지우면 이것까지 지워진다
    std::fs::write(dir.join("내가_둔_파일.txt"), "사용자의 파일").unwrap();
    let engine = start(&world, &[]).await;
    assert_eq!(get(&engine, "/api/sessions/a").await.status(), 200);
    engine.app.wait_cleanups().await;
    assert_eq!(std::fs::read_to_string(dir.join("내가_둔_파일.txt")).unwrap(), "사용자의 파일");
    assert_eq!(std::fs::read_to_string(outside.join("claude")).unwrap(), "남의 파일");
    assert_eq!(std::fs::read_to_string(outside.join("b-studio-gateway.json")).unwrap(), "남의 파일");
    assert!(std::fs::symlink_metadata(dir.join("b-studio-hook.mjs")).is_err());
}

#[tokio::test]
async fn 정리는_세션마다_따로_돌고_다른_세션의_실패가_번지지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let alive_owner = unsafe { libc::getppid() } as u32;
    let a = stored("a", "ready", dead_pid(), Path::new("/w/a"), SANDBOX);
    let b = stored("b", "running", dead_pid(), Path::new("/w/b"), r#"{"id":"studio-p2-def456","provider":"local-docker"}"#);
    // 주인이 살아 있는 세션은 건드리지 않는다
    // 살아 있는 주인은 시작한 뒤에 저장한다: 저장 시각이 부모의 시작보다 뒤다(옛 시각이면 다시 쓰인 pid로 본다, #1921)
    let c = stored("c", "ready", alive_owner, Path::new("/w/c"), r#"{"id":"studio-p3-fff000","provider":"local-docker"}"#).replace(OLD_SAVED_AT, "2999-01-01T00:00:00.000Z");
    for (dir, text) in [("p1-a", &a), ("p2-b", &b), ("p3-c", &c)] {
        put(&world.sessions, dir, text);
    }
    let engine = start(&world, &[]).await;
    assert_eq!(get(&engine, "/api/sessions").await.status(), 200);
    engine.app.wait_cleanups().await;
    let args = world.args();
    for id in ["studio-p1-abc123", "studio-p2-def456"] {
        assert!(args.iter().any(|a| a == &format!("compose --project-name {id} down --volumes --remove-orphans --rmi local")), "{id}");
        assert!(args.iter().any(|a| a == &format!("rm --force {id}-agent")), "{id}");
    }
    assert!(!args.iter().any(|a| a.contains("studio-p3-fff000")));
    assert_eq!(std::fs::read_to_string(session_file(&world.sessions, "p3-c")).unwrap(), c);
    assert_eq!(snapshot(&engine, "a").await["error"], CLEANED);
    assert_eq!(snapshot(&engine, "b").await["error"], CLEANED);
    assert_eq!(get(&engine, "/api/sessions/c").await.status(), 404);
    // 복구는 한 번이다: 정리를 다시 걸지 않는다
    let calls = world.calls().len();
    assert_eq!(get(&engine, "/api/sessions").await.status(), 200);
    engine.app.wait_cleanups().await;
    assert_eq!(world.calls().len(), calls);
    assert_eq!(engine.app.recover_runs(), 1);
}

#[tokio::test]
async fn 정리를_읽는_설정이_상대_경로면_아무것도_실행하지_않고_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let original = stored("a", "ready", dead_pid(), Path::new("/w/a"), SANDBOX);
    put(&world.sessions, "p1-a", &original);
    let engine = start(&world, &[("TMPDIR", "relative-tmp")]).await;
    let response = get(&engine, "/api/sessions/a").await;
    assert_eq!(response.status(), 501);
    assert!(json(&response)["error"].as_str().unwrap().contains("임시 폴더가 상대 경로입니다"));
    engine.app.wait_cleanups().await;
    assert!(world.calls().is_empty());
    assert_eq!(std::fs::read_to_string(session_file(&world.sessions, "p1-a")).unwrap(), original);
}
