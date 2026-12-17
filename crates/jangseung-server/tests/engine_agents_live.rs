//! `--engine rust`의 에이전트 목록·통로(ADR-341)를 진짜 세션(가짜 docker)으로 본다: 살아 있는 세션의 항목 칸, 요청을 열면 "작업 중"으로 바뀌는 것, 통로의 조각, 세션을 멈추면 상태가 바뀌는 것.
//! 보관 세션·열람 권한·501 범위는 `engine_agents.rs`가 본다. 모든 폴더는 임시 폴더이고 docker·모델·3000번 포트·실제 GitHub는 쓰지 않는다.
mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use jangseung_guard::js_json;
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::{BoxFut, Foreground, OpenOptions, PtyHandle, SizeRequest, TerminalBackend, TerminalTarget};
use jangseung_server::engine::terminal_gateway::GatewayHandlers;
use common::{raw_request, RawResponse};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    bin: PathBuf,
    usage: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin, usage) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"), root.join("usage"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway"), &usage] {
            std::fs::create_dir_all(dir).unwrap();
        }
        common::write_executable(&bin.join("docker"), FAKE_DOCKER);
        common::write_executable(&bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
        let world = World { _temp: temp, root, sessions, home, projects, bin, usage };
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
            ("JANGSEUNG_USAGE_DIR".to_owned(), self.usage.to_string_lossy().into_owned()),
        ];
        for (key, value) in extra {
            pairs.retain(|(existing, _)| existing != key);
            pairs.push(((*key).to_owned(), (*value).to_owned()));
        }
        pairs
    }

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

    fn work_dir(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}"))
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
    let router = jangseung_server::proxy::engine_router(app.clone(), jangseung_server::proxy::AuthGate::with_env(Env::from_pairs(pairs)));
    tokio::spawn(async move {
        jangseung_server::proxy::serve(listener, router, async {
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

async fn make_session(world: &World, engine: &Engine) -> String {
    world.answers(&[("config.out", "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}")]);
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

struct FakeTerm;

impl PtyHandle for FakeTerm {
    fn write(&self, _data: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
    fn resize(&self, _cols: u16, _rows: u16) -> std::io::Result<()> {
        Ok(())
    }
    fn close(&self) {}
}

struct FakeBackend;

impl TerminalBackend for FakeBackend {
    fn prepare<'a>(&'a self, target: &'a TerminalTarget, _gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async move { Ok(format!("{}-place", target.sandbox_id)) })
    }
    fn open<'a>(&'a self, _place: &'a str, _options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        Box::pin(async move {
            let term: Arc<dyn PtyHandle> = Arc::new(FakeTerm);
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
async fn open_fake(engine: &Engine, id: &str) {
    let target = Arc::new(TerminalTarget { sandbox_id: "sb".to_owned(), root: "/work".to_owned(), ..Default::default() });
    engine.app.terminals().open(id, target, SizeRequest { cols: Some(80.0), rows: Some(24.0) }, Arc::new(FakeBackend), None).await.unwrap();
}

/// 첫 요청을 받는 가짜 백엔드. 앞 프로세스를 정한 값으로 답한다(#1873)
struct StartBackend(Foreground);

impl TerminalBackend for StartBackend {
    fn prepare<'a>(&'a self, target: &'a TerminalTarget, gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        FakeBackend.prepare(target, gateway)
    }
    fn open<'a>(&'a self, place: &'a str, options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        FakeBackend.open(place, options)
    }
    fn remove<'a>(&'a self, sandbox_id: &'a str) -> BoxFut<'a, Result<(), String>> {
        FakeBackend.remove(sandbox_id)
    }
    fn reachable<'a>(&'a self, place: &'a str) -> BoxFut<'a, bool> {
        FakeBackend.reachable(place)
    }
    fn unreachable_message(&self) -> String {
        FakeBackend.unreachable_message()
    }
    fn accepts_initial_prompt(&self) -> bool {
        true
    }
    fn foreground(&self, _place: &str, _handle: &Arc<dyn PtyHandle>) -> Foreground {
        self.0
    }
}

fn agents_of(value: &Value) -> Vec<Value> {
    value["items"].as_array().unwrap().clone()
}

async fn open_stream(engine: &Engine) -> (TcpStream, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    let head = format!("GET /api/agents/stream HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n\r\n", engine.token);
    stream.write_all(head.as_bytes()).await.unwrap();
    (stream, Vec::new())
}

/// 끝이 `\n\n`으로 닫힌 조각만 센다(쓰다 만 마지막 조각은 세지 않는다)
async fn read_until(stream: &mut TcpStream, buf: &mut Vec<u8>, want: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let text = String::from_utf8_lossy(buf).into_owned();
        let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
        let closed = body.rfind("\n\n").map_or("", |end| &body[..end + 2]);
        let frames: Vec<Value> = closed.lines().filter_map(|line| line.strip_prefix("data: ")).filter_map(|data| serde_json::from_str(data).ok()).collect();
        if want(&frames) {
            return frames;
        }
        assert!(tokio::time::Instant::now() < deadline, "조각이 오지 않았다: {text}");
        let mut chunk = [0u8; 65536];
        if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(300), stream.read(&mut chunk)).await {
            assert!(n > 0, "통로가 닫혔다: {text}");
            buf.extend_from_slice(&chunk[..n]);
        }
    }
}

fn hook_body(text: &str) -> js_json::JsValue {
    js_json::parse(text).unwrap()
}

#[tokio::test]
async fn 살아_있는_세션은_칸을_채우고_요청을_열면_작업_중으로_바뀐다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    open_fake(&engine, &id).await;
    let list = send(&engine, "GET", "/api/agents", None).await;
    assert_eq!(list.status(), 200, "{}", String::from_utf8_lossy(&list.body));
    let items = agents_of(&json_of(&list));
    assert_eq!(items.len(), 1);
    let idle = &items[0];
    assert_eq!(idle["id"], id.as_str());
    assert_eq!(idle["state"], "dormant", "샌드박스를 아직 켜지 않은 세션은 대기(꺼짐)로 보인다");
    assert_eq!(idle["capabilities"]["backend"], "claude-code");
    assert_eq!(idle["gate"], serde_json::json!({"state": "none", "checkpoints": 0}));
    assert_eq!(idle["terminal"]["cli"], "down");
    assert!(idle.get("activity").is_none() && idle.get("runningForMs").is_none());
    // 통로를 먼저 열고, 요청을 열면 작업 중 조각이 온다
    let (mut stream, mut buf) = open_stream(&engine).await;
    let frames = read_until(&mut stream, &mut buf, |frames| !frames.is_empty()).await;
    assert_eq!(frames[0]["type"], "full");
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&id).await.unwrap();
    handlers.prompt(&hook_body(r#"{"prompt":"hello.txt를 고쳐 주세요","session_id":"x"}"#)).await.unwrap();
    // 도구를 쓰기 직전(훅)에 작업 중이 되고 지금 하는 일이 보인다. 대상은 작업 폴더 기준으로 줄인다
    let work = world.work_dir(&id);
    let write = serde_json::json!({"tool_name": "Write", "tool_input": {"file_path": work.join("app/hello.txt"), "content": "x"}, "session_id": "x", "cwd": work}).to_string();
    let sent = tokio::time::Instant::now();
    handlers.pre_tool(&hook_body(&write)).await.unwrap();
    // 이 시험의 가짜 docker에는 컨테이너가 없어 쓰기 직전 판정이 거절한다: 지금 하는 일에 거절이 남고, 오류로 개입 필요가 선다
    let frames = read_until(&mut stream, &mut buf, |frames| frames.iter().any(|frame| frame["type"] == "delta" && frame["items"].as_array().is_some_and(|items| items.iter().any(|item| item["now"]["error"].is_string())))).await;
    assert!(sent.elapsed() < Duration::from_secs(4), "훅 신호로 곧바로 와야 한다(5초 새로고침에 기대면 안 된다): {:?}", sent.elapsed());
    let delta = frames.iter().find(|frame| frame["type"] == "delta" && frame["items"].as_array().is_some_and(|items| items.iter().any(|item| item["now"]["error"].is_string()))).unwrap();
    let item = &delta["items"][0];
    assert_eq!(item["now"]["target"], "app/hello.txt", "대상은 작업 폴더 기준으로 줄인다");
    assert!(item["now"]["error"].as_str().unwrap().starts_with("거절됨: "), "{item}");
    assert_eq!(item["now"]["running"], false);
    assert_eq!(item["turnDenied"], 1);
    assert_eq!(item["state"], "error");
    assert_eq!(item["attention"], "error");
    assert_eq!(item["terminal"]["cli"], "up");
    assert_eq!(item["title"], "hello.txt를 고쳐 주세요");
    assert!(item["workingSince"].is_string(), "{item}");
    assert_eq!(delta["totals"]["attention"], 1);
    // 세션 이벤트 없이 훅만 바뀌는 사실(상태 줄의 모델)도 훅 처리가 끝나면 곧바로 조각이 된다
    let sent = tokio::time::Instant::now();
    handlers.statusline(&hook_body(r#"{"model":{"id":"claude-test-1"},"session_id":"x"}"#)).await.unwrap();
    let frames = read_until(&mut stream, &mut buf, |frames| frames.iter().any(|frame| frame["items"].as_array().is_some_and(|items| items.iter().any(|item| item["model"] == "claude-test-1")))).await;
    assert!(sent.elapsed() < Duration::from_secs(4), "{:?}", sent.elapsed());
    assert!(frames.len() >= 3);
    // 목록도 같은 값이다
    let list = agents_of(&json_of(&send(&engine, "GET", "/api/agents", None).await));
    assert_eq!(list[0]["state"], "error");
    assert_eq!(list[0]["now"], item["now"]);
    stop(&engine, &id).await;
    let frames = read_until(&mut stream, &mut buf, |frames| frames.iter().any(|frame| frame["items"].as_array().is_some_and(|items| items.iter().any(|item| item["state"] == "stopped")))).await;
    let stopped = frames.iter().filter_map(|frame| frame["items"].as_array()).flatten().find(|item| item["state"] == "stopped").unwrap();
    assert!(stopped.get("now").is_none() && stopped.get("activity").is_none());
}

#[tokio::test]
async fn 다른_사람이_만든_세션도_세션_목록과_같은_집합으로만_보인다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let sessions = json_of(&send(&engine, "GET", "/api/sessions", None).await);
    let session_ids: Vec<&str> = sessions.as_array().unwrap().iter().map(|item| item["id"].as_str().unwrap()).collect();
    let agents = agents_of(&json_of(&send(&engine, "GET", "/api/agents", None).await));
    let agent_ids: Vec<&str> = agents.iter().map(|item| item["id"].as_str().unwrap()).collect();
    assert_eq!(agent_ids, session_ids);
    assert_eq!(agent_ids, [id.as_str()]);
    stop(&engine, &id).await;
}

/// 목록의 터미널 상태가 코어의 앞 프로세스 판정을 쓴다(#1873, Node `terminalStatusOf`와 같다): 시작 창으로 보이는 세션에서 앞이 셸이면 CLI가 떠 있지 않다고만, 우리 CLI면 시작 창을 알린다
#[tokio::test]
async fn 시작_창에서_앞이_셸이면_목록은_시작_창이_아니라_cli가_떠_있지_않다고만_알린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let ended = make_session(&world, &engine).await;
    let waiting = make_session(&world, &engine).await;
    for (id, foreground) in [(&ended, Foreground::Shell), (&waiting, Foreground::Cli)] {
        let target = Arc::new(TerminalTarget { sandbox_id: format!("sb-{id}"), root: "/work".to_owned(), ..Default::default() });
        engine.app.terminals().open(id, target, SizeRequest { cols: Some(80.0), rows: Some(24.0) }, Arc::new(StartBackend(foreground)), Some("주문 화면 고쳐 줘".to_owned())).await.unwrap();
    }
    // 시작 창 판정은 첫 요청으로 연 뒤 8초(Node START_PENDING_MS)
    tokio::time::sleep(Duration::from_millis(8_300)).await;
    let items = agents_of(&json_of(&send(&engine, "GET", "/api/agents", None).await));
    let terminal_of = |id: &str| items.iter().find(|item| item["id"] == id).unwrap_or_else(|| panic!("{id} 없음: {items:?}"))["terminal"].clone();
    assert_eq!(terminal_of(&ended), serde_json::json!({"cli": "down"}));
    assert_eq!(terminal_of(&waiting), serde_json::json!({"cli": "down", "waiting": "input", "message": "그 칸에서 폴더 신뢰 등 CLI 시작 창에 답하세요"}));
    stop(&engine, &ended).await;
    stop(&engine, &waiting).await;
}
