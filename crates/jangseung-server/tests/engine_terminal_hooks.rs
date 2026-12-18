//! 세션 관문의 훅 처리기 중 판정과 무관한 것(`note`·`conversation`·`session_end`, T6, ADR-279, #1606)을 실제 소켓과 가짜 docker·가짜 PTY로 본다.
//! 세션은 `POST /api/sessions`로 만든다(ADR-263). 처리기는 `EngineApp::terminal_handlers(id)`로 만들고 훅 라우트(`dispatch`)나 관문 서버(`start_with_handlers`)로 부른다.
//! 진짜 docker·모델·CLI·Node·진짜 PTY를 쓰지 않는다. 모든 폴더는 임시 폴더다.
//!
//! Node와의 견줌
//! - 안내 글과 CLI 표시·끝 순서: 기준 사진 `desk-terminals-stream.json`(Node 서버가 만든 `/session-start`·`/session-end` 훅의 입력·출력과 터미널 상태 조각)을 읽어 견준다.
//! - 안내 글의 모든 갈래(서비스 수·외부 API·계약·방식·던지는 프로젝트 모양): 진짜 TS(`terminalGatewayNote`)가 낸 벡터(`vectors/terminal-hooks-vectors.json`, 생성기 `vectors/gen-terminal-hooks-vectors.ts`).
//! - 대화 id의 저장 모양(키 순서·값)은 Node의 `persistedBody`를 코드에서 읽어 기대값으로 적었다(Node를 돌려 견주지 않았다).
//! 기계에 달린 값(임시 경로·포트·시각)은 기대값에 넣지 않는다. 기다리는 곳에는 모두 상한이 있고, 순서는 sleep이 아니라 신호나 상태로 강제한다.
mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json;
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::{BoxFut, OpenOptions, PtyHandle, SizeRequest, TerminalBackend, TerminalMessage, TerminalTarget};
use jangseung_server::engine::terminal_gateway::{dispatch, start_with_handlers, GatewayHandlers, HOOK_ROUTES};
use jangseung_server::engine::terminal_hooks::{terminal_gateway_note, TerminalHooks, SESSION_END_BRANCHES};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{raw_request, RawResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";

/// Node가 `desk-terminals-stream` 시나리오(열기·CLI 시작·CLI 끝)를 돌려 적어 둔 기준 사진
const DESK_STREAM_BASELINE: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/desk-terminals-stream.json");
/// 진짜 TS의 `terminalGatewayNote`가 낸 안내 글(프로젝트 값마다)
const NOTE_VECTORS: &str = include_str!("vectors/terminal-hooks-vectors.json");

const NOT_FOUND: &str = "세션을 찾을 수 없습니다";
const STOPPED_SESSION: &str = "멈춘 세션입니다";
const CLOSED_PERSONAL: &str = "세션 터미널은 개인 PC 모드에서만 씁니다(컨테이너 방식은 JANGSEUNG_EXPERIMENTAL=1도 필요합니다)";

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    bin: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        common::write_executable(&bin.join("docker"), FAKE_DOCKER);
        common::write_executable(&bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
        let world = World { _temp: temp, root, sessions, home, projects, bin };
        let dir = world.projects.join("demo");
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        world.reset_docker();
        world
    }

    fn env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_DIR".to_owned(), self.projects.to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECT_REGISTRY".to_owned(), self.root.join("registry.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODEL_DEFAULTS_FILE".to_owned(), self.root.join("model-defaults.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODE".to_owned(), "claude-code".to_owned()),
        ];
        for (key, value) in extra {
            pairs.retain(|(existing, _)| existing != key);
            pairs.push(((*key).to_owned(), (*value).to_owned()));
        }
        pairs
    }

    /// 자식 프로세스가 보는 프로세스 환경. 안전장치: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다
    fn process_env(&self) -> Vec<(String, String)> {
        for place in [&self.home, &self.sessions, &self.projects, &self.root.join("tmp")] {
            assert!(place.starts_with(&self.root), "설정 위치가 시험의 임시 폴더 밖입니다: {}", place.display());
        }
        assert!(self.root.starts_with("/tmp") || self.root.starts_with("/private/tmp"), "시험의 임시 폴더가 /tmp 아래가 아닙니다: {}", self.root.display());
        vec![
            ("PATH".to_owned(), format!("{}:/usr/bin:/bin", self.bin.display())),
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_GIT_AUTHOR_NAME".to_owned(), "b-studio".to_owned()),
            ("JANGSEUNG_GIT_AUTHOR_EMAIL".to_owned(), "b-studio@example.invalid".to_owned()),
        ]
    }

    fn reset_docker(&self) {
        let _ = std::fs::remove_file(self.bin.join("calls.log"));
        for entry in std::fs::read_dir(&self.bin).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("n.") {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(self.bin.join("http.port"), "1").unwrap();
    }

    fn answers(&self, answers: &[(&str, &str)]) {
        let dir = self.bin.join("ans");
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, text) in answers {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    fn stored_path(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))
    }

    fn stored_text(&self, id: &str) -> String {
        String::from_utf8(std::fs::read(self.stored_path(id)).unwrap()).unwrap()
    }
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

fn fast_options() -> BootOptions {
    BootOptions { dependency_poll_ms: 20, readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() }, ..BootOptions::default() }
}

async fn start(world: &World, extra_env: &[(&str, &str)]) -> Engine {
    // 샌드박스 작업 폴더는 `os.tmpdir()`처럼 이 프로세스의 `TMPDIR` 아래에 만든다(시험은 한 번에 하나씩 돈다)
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options());
    let app = Arc::new(app);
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

async fn send(engine: &Engine, method: &str, path: &str, body: Option<&str>) -> RawResponse {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
    if let Some(body) = body {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    if let Some(body) = body {
        head.push_str(body);
    }
    raw_request(engine.port, &head).await
}

fn json_of(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..400 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

/// 세션 하나를 만든다(작업 복사본 방식, 터미널은 열지 않는다)
async fn make_session(world: &World, engine: &Engine) -> String {
    world.answers(&[("config.out", "{\"name\":\"x\",\"services\":{\"app\":{}}}")]);
    let made = send(engine, "POST", "/api/sessions", Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", String::from_utf8_lossy(&made.body));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(&id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    world.reset_docker();
    id
}

async fn stop(engine: &Engine, id: &str) {
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
}

async fn hooks(engine: &Engine, id: &str) -> Arc<TerminalHooks> {
    engine.app.terminal_handlers(id).await.unwrap()
}

fn dynamic(hooks: &Arc<TerminalHooks>) -> Arc<dyn GatewayHandlers> {
    hooks.clone()
}

fn route(name: &str) -> usize {
    HOOK_ROUTES.iter().position(|route| *route == name).unwrap()
}

// ───────────────────────── 가짜 PTY ─────────────────────────

type Log = Arc<Mutex<Vec<String>>>;

struct FakeTerm {
    log: Log,
}

impl PtyHandle for FakeTerm {
    fn write(&self, data: &[u8]) -> std::io::Result<()> {
        self.log.lock().unwrap().push(format!("write:{}", String::from_utf8_lossy(data)));
        Ok(())
    }
    fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        self.log.lock().unwrap().push(format!("resize:{cols}x{rows}"));
        Ok(())
    }
    fn close(&self) {
        self.log.lock().unwrap().push("close".to_owned());
    }
}

struct Fake {
    log: Log,
}

impl TerminalBackend for Fake {
    fn prepare<'a>(&'a self, target: &'a TerminalTarget, _gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async move { Ok(format!("{}-place", target.sandbox_id)) })
    }
    fn open<'a>(&'a self, _place: &'a str, _options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        Box::pin(async move {
            let term: Arc<dyn PtyHandle> = Arc::new(FakeTerm { log: self.log.clone() });
            Ok(term)
        })
    }
    fn remove<'a>(&'a self, _sandbox_id: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn reachable<'a>(&'a self, _place: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async { true })
    }
    fn unreachable_message(&self) -> String {
        "닿지 못합니다(시험용)".to_owned()
    }
}

/// 코어에 가짜 터미널을 연다(이 엔진의 열기는 아직 501이라 코어를 직접 부른다)
async fn open_fake(engine: &Engine, id: &str) -> Log {
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let target = Arc::new(TerminalTarget { sandbox_id: "sb".to_owned(), root: "/work".to_owned(), ..Default::default() });
    engine.app.terminals().open(id, target, SizeRequest { cols: Some(80.0), rows: Some(24.0) }, Arc::new(Fake { log: log.clone() }), None).await.unwrap();
    log
}

fn cli_alive(engine: &Engine, id: &str) -> bool {
    engine.app.terminals().cli_alive(id)
}

/// 구독에 쌓인 메시지를 JSON으로 꺼낸다
fn drain(rx: &mut tokio::sync::mpsc::UnboundedReceiver<TerminalMessage>) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(message) = rx.try_recv() {
        out.push(serde_json::from_str(&message.to_json()).unwrap());
    }
    out
}

fn baseline_exchange(path: &str) -> Value {
    let photo: Value = serde_json::from_str(DESK_STREAM_BASELINE).unwrap();
    photo["http"].as_array().unwrap().iter().find(|exchange| exchange["path"] == path).unwrap_or_else(|| panic!("기준 사진에 {path}가 없다"))["body"].clone()
}

async fn call(handlers: &Arc<dyn GatewayHandlers>, name: &str, body: &Value) -> (u16, Value) {
    let response = dispatch(handlers, route(name), body.to_string().as_bytes()).await;
    (response.status, serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body))))
}

// ───────────────────────── 안내 글·CLI 표시 ─────────────────────────

#[tokio::test]
async fn 세션_시작_끝_훅과_터미널_상태_조각은_node가_낸_기준_사진과_같다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let handlers = dynamic(&hooks(&engine, &id).await);
    let (start_photo, end_photo) = (baseline_exchange("/session-start"), baseline_exchange("/session-end"));
    // 기준 사진의 상태 조각 중 이 세션의 것(`<sid>`)만, 모르는 id의 조각은 빼고
    let expected: Vec<Value> = baseline_exchange("terminals-stream").as_array().unwrap().iter().filter(|frame| frame["id"] == "<sid>").map(|frame| frame["message"].clone()).collect();

    let (_subscription, mut rx) = engine.app.terminals().subscribe_channel(&id);
    let _log = open_fake(&engine, &id).await;
    // 훅의 입력과 출력은 Node가 낸 사진 그대로다
    let (status, started) = call(&handlers, "/session-start", &start_photo["input"]).await;
    assert_eq!((status, &started), (200, &start_photo["output"]));
    assert!(cli_alive(&engine, &id));
    let (status, ended) = call(&handlers, "/session-end", &end_photo["input"]).await;
    assert_eq!((status, &ended), (200, &end_photo["output"]));
    assert!(!cli_alive(&engine, &id));
    assert_eq!(drain(&mut rx), expected, "터미널 상태 조각의 순서·글자가 Node와 다르다");
}

#[tokio::test]
async fn 안내_글은_진짜_ts가_낸_벡터와_글자까지_같고_node가_던지는_모양은_거절한다() {
    let vectors: Vec<Value> = serde_json::from_str(NOTE_VECTORS).unwrap();
    assert!(vectors.len() >= 30);
    let (mut notes, mut throws, mut differs) = (0, 0, 0);
    for vector in &vectors {
        let project = js_json::parse(&vector["project"].to_string()).unwrap();
        let host = vector["mode"] == "host";
        let got = terminal_gateway_note(&project, host);
        match (vector.get("note"), vector.get("throws")) {
            (Some(note), _) => {
                // 다른 칸(ADR-291): 이 엔진은 `call_external_api`·`get_contract`를 내주지 않으므로(켜기가 외부 API·계약 선언을 거절한다) 안내 글도 그 두 이름을 적지 않는다.
                // TS의 글에서 그 두 이름만 뺀 것이 기대값이다. 다른 글자는 TS와 같아야 한다
                let ts_note = note.as_str().unwrap();
                let expected = ts_note.replace(", mcp__b-studio__call_external_api", "").replace(", mcp__b-studio__get_contract", "");
                if expected != ts_note {
                    differs += 1;
                }
                assert_eq!(got.as_deref(), Ok(expected.as_str()), "{} {}", vector["name"], vector["mode"]);
                notes += 1;
            }
            (None, Some(_)) => {
                assert!(got.is_err(), "Node가 던지는 모양을 글로 지어 냈다: {} {got:?}", vector["name"]);
                throws += 1;
            }
            _ => panic!("벡터 모양이 틀렸다"),
        }
    }
    assert!(notes >= 20 && throws >= 6, "{notes} {throws}");
    // 외부 API·계약이 있는 칸(둘×방식 둘 이상)만 TS와 다르다
    assert!(differs >= 6, "다른 칸이 {differs}개뿐입니다");
}

#[tokio::test]
async fn 세션이_없거나_멈췄거나_터미널을_쓸_수_없으면_안내는_거절이고_cli를_떴다고_표시하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    // 없는 세션(그 id로 열린 터미널은 있다)
    let ghost = hooks(&engine, "ghost").await;
    let _log = open_fake(&engine, "ghost").await;
    assert_eq!(ghost.note().await, Err(NOT_FOUND.to_owned()));
    assert!(!cli_alive(&engine, "ghost"));
    // 멈춘 세션(멈춘 뒤 새로 생긴 칸에 터미널이 있다고 하자)
    stop(&engine, &id).await;
    let stopped = hooks(&engine, &id).await;
    let _log = open_fake(&engine, &id).await;
    assert_eq!(stopped.note().await, Err(STOPPED_SESSION.to_owned()));
    assert!(!cli_alive(&engine, &id));
    // 터미널을 쓸 수 없는 서버
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_TERMINAL", "container")]).await;
    let id = make_session(&world, &engine).await;
    let closed = hooks(&engine, &id).await;
    let _log = open_fake(&engine, &id).await;
    assert_eq!(closed.note().await, Err(CLOSED_PERSONAL.to_owned()));
    assert!(!cli_alive(&engine, &id));
}

#[tokio::test]
async fn 터미널이_열려_있지_않으면_안내만_주고_cli를_떴다고_표시하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let handlers = hooks(&engine, &id).await;
    let note = handlers.note().await.unwrap().expect("안내 글");
    assert!(note.starts_with("# jangseung\n"), "{note}");
    // 닫힌 터미널에 "떠 있음"이 남으면 다음에 연 터미널(셸)에 글이 붙는다: 칸을 만들지도 않는다
    assert!(engine.app.terminals().presence(&id).is_none());
}

// ───────────────────────── 대화 id ─────────────────────────

fn tail_keys(text: &str) -> Vec<usize> {
    ["\"sourceDirtyFiles\"", "\"terminalConversation\"", "\"sandbox\""].iter().map(|key| text.find(key).unwrap_or(usize::MAX)).collect()
}

#[tokio::test]
async fn 대화_id는_꼴이_맞고_바뀔_때만_저장_파일에_적고_멈춰도_남는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let handlers = hooks(&engine, &id).await;
    let before = world.stored_text(&id);
    assert!(!before.contains("terminalConversation"));
    // 꼴이 틀린 값(옵션처럼 보이는 값·셸 글자·빈 값·긴 값)은 버린다
    for bad in ["", "--resume", "a b", "a;b", "$(x)", "-x", &"a".repeat(129), "한글"] {
        handlers.conversation(bad);
    }
    handlers.settle().await;
    assert_eq!(world.stored_text(&id), before, "꼴이 틀린 대화 id가 저장됐다");

    handlers.conversation("conv-1");
    handlers.settle().await;
    let saved = world.stored_text(&id);
    let value: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(value["terminalConversation"], json!({ "cli": "claude", "id": "conv-1" }));
    // 키 순서: `sourceDirtyFiles` → `terminalConversation` → `sandbox`(Node의 `persistedBody`)
    let at = tail_keys(&saved);
    assert!(at[0] < at[1] && at[1] < at[2], "{at:?}");

    // 같은 값은 다시 쓰지 않는다: 파일을 손으로 바꿔 두고 같은 id를 알려도 그대로다
    let tampered = format!("{saved} ");
    std::fs::write(world.stored_path(&id), &tampered).unwrap();
    handlers.conversation("conv-1");
    handlers.settle().await;
    assert_eq!(world.stored_text(&id), tampered, "같은 대화 id를 다시 저장했다");
    // 바뀐 값은 쓴다
    handlers.conversation("conv-2");
    handlers.settle().await;
    let changed: Value = serde_json::from_str(&world.stored_text(&id)).unwrap();
    assert_eq!(changed["terminalConversation"], json!({ "cli": "claude", "id": "conv-2" }));
    assert_eq!(changed["snapshot"]["status"], "idle");

    // 멈추면 마지막 저장(`flush_persist`)에도 남는다
    stop(&engine, &id).await;
    let stopped: Value = serde_json::from_str(&world.stored_text(&id)).unwrap();
    assert_eq!(stopped["snapshot"]["status"], "stopped");
    assert_eq!(stopped["terminalConversation"], json!({ "cli": "claude", "id": "conv-2" }), "멈춘 저장이 대화 id를 잃었다");
    // 멈춘 세션에는 더 적지 않는다
    let frozen = world.stored_text(&id);
    handlers.conversation("conv-3");
    handlers.settle().await;
    assert_eq!(world.stored_text(&id), frozen);
}

#[tokio::test]
async fn 훅_서버를_거친_대화_id도_같다_처리기가_패닉해도_훅의_답은_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let concrete = hooks(&engine, &id).await;
    let handlers = dynamic(&concrete);
    // 시작 훅만으로는 기억하지 않는다(#1953): 요청 없이 끝난 실행은 대화 기록 파일이 없어 이어 붙일 수 없다
    let (status, answer) = call(&handlers, "/session-start", &json!({ "hook_event_name": "SessionStart", "session_id": "conv-8" })).await;
    assert_eq!(status, 200);
    assert!(answer["hookSpecificOutput"]["additionalContext"].as_str().unwrap().starts_with("# jangseung\n"));
    concrete.settle().await;
    assert!(serde_json::from_str::<Value>(&world.stored_text(&id)).unwrap().get("terminalConversation").is_none(), "시작 훅만으로 대화 id를 기억했다");
    // 요청 뒤에 오는 훅(도구 사용 뒤의 활동)은 기억한다
    let (status, _) = call(&handlers, "/activity", &json!({ "hook_event_name": "PostToolUse", "session_id": "conv-9" })).await;
    assert_eq!(status, 200);
    concrete.settle().await;
    assert_eq!(serde_json::from_str::<Value>(&world.stored_text(&id)).unwrap()["terminalConversation"]["id"], "conv-9");
    // 그 뒤 요청 없이 끝난 실행의 시작·알림·종료가 와도 앞서 기억한 대화를 덮지 않는다
    for (route, event) in [("/session-start", "SessionStart"), ("/notification", "Notification"), ("/session-end", "SessionEnd")] {
        let (status, _) = call(&handlers, route, &json!({ "hook_event_name": event, "session_id": "conv-10" })).await;
        assert_eq!(status, 200, "{route}");
    }
    concrete.settle().await;
    assert_eq!(serde_json::from_str::<Value>(&world.stored_text(&id)).unwrap()["terminalConversation"]["id"], "conv-9", "요청 없는 실행이 기억한 대화를 덮었다");
    // 대화 id가 객체가 아닌 값이거나 틀린 꼴이면 기억하지 않는다
    let (status, _) = call(&handlers, "/activity", &json!({ "session_id": "--resume" })).await;
    assert_eq!(status, 200, "처리기가 있어도 꼴이 틀린 대화 id는 기억하지 않는다");
    concrete.settle().await;
    assert_eq!(serde_json::from_str::<Value>(&world.stored_text(&id)).unwrap()["terminalConversation"]["id"], "conv-9");
}

// ───────────────────────── CLI 끝 ─────────────────────────

#[tokio::test]
async fn 열린_실행이_없으면_cli_표시만_내리고_통과한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let handlers = hooks(&engine, &id).await;
    let _log = open_fake(&engine, &id).await;
    handlers.note().await.unwrap();
    assert!(cli_alive(&engine, &id));
    for reason in [json!({}), json!({ "reason": "other" }), json!({ "reason": "prompt_input_exit" }), json!({ "reason": "reload" }), json!({ "reason": "dispose" })] {
        handlers.note().await.unwrap();
        assert!(cli_alive(&engine, &id));
        let input = js_json::parse(&reason.to_string()).unwrap();
        assert_eq!(handlers.session_end(&input).await, Ok(()), "{reason}");
        assert!(!cli_alive(&engine, &id), "{reason}");
    }
    // 두 번 와도 같다
    let input = js_json::parse("{}").unwrap();
    assert_eq!(handlers.session_end(&input).await, Ok(()));
}

/// 점유만 있고 실행이 아직 붙지 않은 틈(요청 시작이 준비하는 중): 닫을 실행이 없다. Node의 `openTerminalRun`도 그 틈에는 실행을 못 찾는다(CLI 표시는 내리고 통과한다).
/// 열린 실행을 닫는 갈래(취소·실패로 닫고 되돌림, 검사 중이면 미룸)는 `engine_terminal_stop.rs`가 진짜 실행으로 본다
#[tokio::test]
async fn 점유만_있고_실행이_붙지_않았으면_닫을_것이_없어_표시만_내리고_통과한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let concrete = hooks(&engine, &id).await;
    let handlers = dynamic(&concrete);
    let _log = open_fake(&engine, &id).await;
    concrete.note().await.unwrap();
    let ticket = engine.app.begin_terminal_run_for_test(&id, "run-1").unwrap();
    let (status, answer) = call(&handlers, "/session-end", &json!({ "hook_event_name": "SessionEnd", "reason": "prompt_input_exit" })).await;
    assert_eq!((status, &answer), (200, &json!({})));
    assert!(!cli_alive(&engine, &id));
    // 점유는 그대로다(닫을 실행이 없으니 아무것도 건드리지 않았다)
    assert_eq!(engine.app.terminal_run_flags_for_test(&id, ticket).map(|(flags, _)| flags.2), Some(false));
}

#[tokio::test]
async fn 세션이_멈췄으면_표시는_내리고_실패한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    stop(&engine, &id).await;
    let handlers = hooks(&engine, &id).await;
    let _log = open_fake(&engine, &id).await;
    engine.app.terminals().note_cli(&id, true);
    assert!(cli_alive(&engine, &id));
    let input = js_json::parse(r#"{"reason":"other"}"#).unwrap();
    assert_eq!(handlers.session_end(&input).await, Err(STOPPED_SESSION.to_owned()));
    assert!(!cli_alive(&engine, &id));
}

#[tokio::test]
async fn cli_끝은_사람을_기다린다는_표시를_지우고_이벤트를_낸다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let handlers = hooks(&engine, &id).await;
    assert!(engine.app.set_terminal_attention_for_test(&id));
    let read = |path: String| {
        let engine = &engine;
        async move { json_of(&send(engine, "GET", &path, None).await) }
    };
    assert!(read(format!("/api/sessions/{id}")).await.get("terminalAttention").is_some());
    let tap = EventTap::open(&engine, &id).await;
    let input = js_json::parse(r#"{"reason":"other"}"#).unwrap();
    assert_eq!(handlers.session_end(&input).await, Ok(()));
    assert!(read(format!("/api/sessions/{id}")).await.get("terminalAttention").is_none(), "표시가 남았다");
    wait_until("terminal_attention 이벤트", || tap.after_sync().iter().any(|event| event["type"] == "terminal_attention")).await;
    let events: Vec<Value> = tap.after_sync().into_iter().filter(|event| event["type"] == "terminal_attention").collect();
    assert_eq!(events.len(), 1);
    assert!(events[0]["at"].as_str().is_some_and(|at| at.ends_with('Z')), "{events:?}");
    // 표시가 없을 때는 이벤트를 내지 않는다
    assert_eq!(handlers.session_end(&input).await, Ok(()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(tap.after_sync().iter().filter(|event| event["type"] == "terminal_attention").count(), 1);
}

#[test]
fn session_end_갈래_표는_다섯_갈래를_모두_적는다() {
    assert_eq!(SESSION_END_BRANCHES.len(), 5);
    for (branch, node) in SESSION_END_BRANCHES {
        assert!(!branch.is_empty() && node.contains("Node"), "{branch}");
    }
}

// ───────────────────────── 처리기를 꽂는 자리 ─────────────────────────

fn address_port(url: &str) -> u16 {
    url.rsplit(':').next().unwrap().split('/').next().unwrap().parse().unwrap()
}

#[tokio::test]
async fn 관문_서버에_꽂으면_훅_요청이_처리기에_닿고_멈추면_닫힌다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let concrete = hooks(&engine, &id).await;
    let _log = open_fake(&engine, &id).await;
    let handlers = dynamic(&concrete);
    let address = engine.app.gateways().ensure(&id, start_with_handlers(move || handlers, "127.0.0.1".to_owned())).await.unwrap();
    let port = address_port(&address.hook_url);
    let post = |path: &'static str, body: String| {
        let (token, port) = (address.hook_token.clone(), port);
        async move {
            let head = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            raw_request(port, &head).await
        }
    };
    let started = post("/session-start", json!({ "hook_event_name": "SessionStart", "session_id": "conv-7" }).to_string()).await;
    assert_eq!(started.status(), 200, "{}", String::from_utf8_lossy(&started.body));
    assert!(json_of(&started)["hookSpecificOutput"]["additionalContext"].as_str().unwrap().starts_with("# jangseung\n"));
    assert!(cli_alive(&engine, &id));
    concrete.settle().await;
    // 시작 훅만으로는 대화 id를 기억하지 않는다(#1953). 요청 훅이 오면 기억한다
    assert!(serde_json::from_str::<Value>(&world.stored_text(&id)).unwrap().get("terminalConversation").is_none(), "시작 훅만으로 대화 id를 기억했다");
    // 요청 시작은 H3(ADR-282)가 옮겼다: `/` 명령은 아무것도 하지 않고 `{}`다(실행을 열지 않는다). 쓰기 직전은 H5(ADR-288)가 옮겼다: 이 시험의 가짜 docker에는 켜기 답이 없어 변경 전 기준을 못 잡고 막는 답이다. 단 도구가 요청 없이 실행을 열었으므로 그 실행을 닫는 길(H6)이 없어 직접 푼다
    let prompt = post("/prompt", json!({ "prompt": "/model", "session_id": "conv-7" }).to_string()).await;
    assert_eq!((prompt.status(), json_of(&prompt)), (200, json!({})), "{}", String::from_utf8_lossy(&prompt.body));
    concrete.settle().await;
    assert_eq!(serde_json::from_str::<Value>(&world.stored_text(&id)).unwrap()["terminalConversation"]["id"], "conv-7");
    let pre_tool = post("/pre-tool", json!({ "tool_name": "Write", "tool_input": {} }).to_string()).await;
    assert!(json_of(&pre_tool).to_string().contains("deny"), "{}", String::from_utf8_lossy(&pre_tool.body));
    {
        let host = engine.app.terminal_run_host(&id).await.unwrap();
        let run = jangseung_server::engine::terminal_run::open_terminal_run(&host).expect("도구가 연 실행");
        assert!(jangseung_server::engine::terminal_run::release_ticket(&host, run.ticket));
        jangseung_server::engine::terminal_run::RunHost::runs(&host).clear_if(run.ticket);
    }
    let ended = post("/session-end", json!({ "reason": "other" }).to_string()).await;
    assert_eq!(ended.status(), 200, "{}", String::from_utf8_lossy(&ended.body));
    assert!(!cli_alive(&engine, &id));
    // 세션을 멈추면 관문도 닫힌다
    stop(&engine, &id).await;
    assert!(engine.app.gateways().is_empty());
    wait_until("관문 포트가 닫힘", || std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(200)).is_err()).await;
}

// ───────────────────────── 이벤트 통로 ─────────────────────────

struct EventTap {
    got: Arc<Mutex<Vec<u8>>>,
    task: tokio::task::JoinHandle<()>,
}

impl EventTap {
    async fn open(engine: &Engine, id: &str) -> EventTap {
        let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
        stream.write_all(format!("GET /api/sessions/{id}/events HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n\r\n", engine.token).as_bytes()).await.unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let sink = got.clone();
        let task = tokio::spawn(async move {
            let mut chunk = [0u8; 8192];
            loop {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => sink.lock().unwrap().extend_from_slice(&chunk[..n]),
                }
            }
        });
        let tap = EventTap { got, task };
        wait_until("되감기 열의 끝", || tap.frames().iter().any(|frame| frame["type"] == "snapshot_sync")).await;
        tap
    }

    fn frames(&self) -> Vec<Value> {
        let text = String::from_utf8_lossy(&self.got.lock().unwrap()).into_owned();
        text.lines().filter_map(|line| line.strip_prefix("data: ")).filter_map(|data| serde_json::from_str(data).ok()).collect()
    }

    /// `snapshot_sync` 뒤에 온 이벤트(이 시험이 일으킨 것)
    fn after_sync(&self) -> Vec<Value> {
        let frames = self.frames();
        let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].to_vec()
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ───────────────────────── 도구 서버(H7b-1: 목록과 연결만, 도구는 모두 거절) ─────────────────────────

/// 도구 서버에 JSON-RPC 한 건을 보내고 응답 본문(SSE 청크 틀 포함)의 글을 돌려준다
async fn mcp_text(address: &jangseung_server::engine::terminal_gateway::GatewayAddress, token: &str, message: &Value) -> String {
    let body = message.to_string();
    let head = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    common::request_until_close(address_port(&address.mcp_url), &head).await.1
}

/// SSE 본문에서 `data:` 줄의 JSON-RPC 메시지를 꺼낸다
fn rpc_message(text: &str) -> Value {
    let line = text.lines().find(|line| line.starts_with("data: ")).unwrap_or_else(|| panic!("data 줄이 없다: {text}"));
    serde_json::from_str(&line["data: ".len()..]).unwrap()
}

#[tokio::test]
async fn 진짜_세션의_도구_서버는_목록을_내주고_모든_호출을_거절하며_안내_글의_도구_이름과_목록이_같다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let concrete = hooks(&engine, &id).await;
    let _log = open_fake(&engine, &id).await;
    let handlers = dynamic(&concrete);
    let address = engine.app.gateways().ensure(&id, start_with_handlers(move || handlers, "127.0.0.1".to_owned())).await.unwrap();
    let listed = rpc_message(&mcp_text(&address, &address.mcp_token, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await);
    assert!(listed.get("error").is_none(), "도구 목록을 내주지 않았다: {listed}");
    let names: Vec<String> = listed["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap().to_owned()).collect();
    assert_eq!(names, ["run_in_service", "restart_service", "service_logs", "service_stats", "http_request"]);
    // 안내 글의 도구 이름과 같다
    let head = format!("POST /session-start HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}", address.hook_token);
    let started = raw_request(address_port(&address.hook_url), &head).await;
    let note = json_of(&started)["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_owned();
    let in_note: Vec<&str> = note.split("mcp__b-studio__").skip(1).map(|rest| rest.split(|c: char| !(c.is_ascii_lowercase() || c == '_')).next().unwrap()).collect();
    // 안내 글에는 run_in_service가 문장에 한 번 더 나온다
    let mut in_note_unique: Vec<&str> = Vec::new();
    for name in in_note {
        if !in_note_unique.contains(&name) {
            in_note_unique.push(name);
        }
    }
    assert_eq!(in_note_unique, names);
    // 목록에 있는 도구도, 없는 도구도 거절이다
    let refused = rpc_message(&mcp_text(&address, &address.mcp_token, &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "run_in_service", "arguments": {"service": "app", "command": ["true"]}}})).await);
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let unknown = rpc_message(&mcp_text(&address, &address.mcp_token, &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "call_external_api", "arguments": {}}})).await);
    assert_eq!(unknown["result"]["isError"], true, "{unknown}");
    stop(&engine, &id).await;
}
