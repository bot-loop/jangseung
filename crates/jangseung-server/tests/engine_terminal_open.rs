//! 터미널 열기 성공 길(H8c, ADR-339, #1811): `POST /api/sessions/:id/terminal`의 `open`이 이 컴퓨터 방식 + 지원 백엔드 세션에서 관문을 띄우고(처리기에 감시 등록부를 꽂은 채)
//! ping이 통과한 뒤에만 PTY를 열고, 감시를 등록하고, 실패·패닉·버려짐·종료 신호에서는 관문·터미널·감시 등록·관문 폴더 파일을 모두 되돌린다.
//! 진짜 docker·모델·CLI를 쓰지 않는다. CLI는 가짜 `claude`(스크립트)이고 docker는 가짜 docker다. 모든 폴더는 임시 폴더다. 기계에 달린 값은 기대값에 넣지 않는다.
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{raw_request, RawResponse};
use jangseung_guard::js_json::{self, JsValue};
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::TerminalMessage;
use jangseung_server::engine::terminal_gateway::{start_with_handlers, GatewayHandlers};
use jangseung_server::engine::terminal_run::{open_terminal_run, release_ticket, RunHost};
use jangseung_server::engine::terminal_watch::HostWatch;
use jangseung_server::engine::turn_front::FrontHost;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use serde_json::{json, Value};
use tokio::net::TcpListener;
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
        // 가짜 claude: `auth status`에는 로그인된 척하고, 그 밖에는 인자를 적고 오래 잠든다(PTY가 닫히면 SIGHUP으로 끝난다)
        let mark = root.join("claude.log");
        common::write_executable(&bin.join("claude"), &format!("#!/bin/sh\nif [ \"$1\" = auth ]; then echo '{{\"loggedIn\":true}}'; exit 0; fi\necho \"$$ $*\" >> '{}'\nexec sleep 300\n", mark.display()));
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

async fn start(world: &World, extra_env: &[(&str, &str)], process_env: Vec<(String, String)>) -> Engine {
    // 샌드박스 작업 폴더는 `os.tmpdir()`처럼 이 프로세스의 `TMPDIR` 아래에 만든다(시험은 한 번에 하나씩 돈다)
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(process_env).with_boot_options(fast_options());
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

// ───────────────────────── 도구 ─────────────────────────

/// 실제 실행 파일(Mach-O·ELF)을 `path`에 복사하고 실행 권한을 준다
fn native_copy(path: &Path, from: &str) {
    std::fs::copy(from, path).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

/// `dir/node`에 기계의 실행 파일 `true`를 둔다(훅 스크립트를 돌리지 않고 ping은 통과한다). 스크립트는 node로 받지 않으므로 실제 실행 파일을 복사한다
fn put_node(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let node = dir.join("node");
    native_copy(&node, "/usr/bin/true");
    node
}

/// ping이 실패하는 node(`false`: 어떤 인자에도 1로 끝난다)
fn put_failing_node(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let node = dir.join("node");
    native_copy(&node, "/usr/bin/false");
    node
}

/// 이 기계의 실제 node의 절대 경로(PATH에서 첫 기계 실행 파일). 훅 스크립트를 실제로 돌릴 때만 쓴다
fn real_node() -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    for dir in path.split(':').filter(|dir| Path::new(dir).is_absolute()) {
        let candidate = Path::new(dir).join("node");
        let Ok(real) = std::fs::canonicalize(&candidate) else { continue };
        let Ok(head) = std::fs::read(&real).map(|bytes| bytes.into_iter().take(4).collect::<Vec<u8>>()) else { continue };
        let native = head.starts_with(&[0x7f, b'E', b'L', b'F']) || head.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) || head.starts_with(&[0xca, 0xfe, 0xba, 0xbe]);
        if native {
            return real.to_string_lossy().into_owned();
        }
    }
    panic!("이 기계에서 기계 실행 파일인 node를 PATH에서 찾지 못했습니다");
}

fn sandbox_id_of(world: &World, id: &str) -> String {
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(id)).unwrap()).unwrap();
    stored["sandbox"]["id"].as_str().unwrap().to_owned()
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..600 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

async fn open(engine: &Engine, id: &str, body: &str) -> RawResponse {
    send(engine, "POST", &format!("/api/sessions/{id}/terminal"), Some(body)).await
}

const OPEN: &str = r#"{"action":"open","cols":80,"rows":24}"#;

fn answer(response: &RawResponse) -> (u16, String) {
    let value = json_of(response);
    (response.status(), value["error"].as_str().map(str::to_owned).unwrap_or_else(|| value.to_string()))
}

/// 가짜 claude가 적은 줄(떴을 때마다 한 줄)
fn launched(world: &World) -> Vec<String> {
    std::fs::read_to_string(world.root.join("claude.log")).map(|text| text.lines().map(str::to_owned).collect()).unwrap_or_default()
}

/// 관문 폴더(`JANGSEUNG_AGENT_GATEWAY_DIR`) 안의 항목 이름
fn gateway_dir_entries(world: &World) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(world.root.join("gateway")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn hook_input(value: &Value) -> JsValue {
    js_json::parse(&value.to_string()).unwrap()
}

/// 열기가 만들 수 있는 모든 것이 없다: 관문 서버, 관문 폴더, 감시 등록, 기억한 관문, PTY(가짜 claude가 뜬 적 없음)
fn assert_nothing_left(world: &World, engine: &Engine, id: &str) {
    assert!(engine.app.gateways().is_empty(), "관문 서버가 남았다");
    assert_eq!(gateway_dir_entries(world), Vec::<String>::new(), "관문 폴더의 파일이 남았다");
    let backend = engine.app.host_backend().unwrap();
    assert!(backend.watches().is_empty(), "감시 등록이 남았다");
    assert!(backend.gateways().is_empty(), "기억한 관문이 남았다");
    assert!(engine.app.terminals().presence(id).is_none_or(|presence| !presence.cli_alive), "CLI가 떠 있다");
}

// ───────────────────────── 성공 ─────────────────────────

#[tokio::test]
async fn 열기가_성공하면_관문_파일과_감시_등록이_생기고_터미널을_닫으면_감시가_지워지고_멈추면_파일이_지워진다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_HOOK_NODE", &real_node())], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let sandbox = sandbox_id_of(&world, &id);
    let response = open(&engine, &id, OPEN).await;
    assert_eq!((response.status(), json_of(&response)), (200, json!({ "ok": true })), "{}", String::from_utf8_lossy(&response.body));
    // 진짜 훅 스크립트가 ping을 통과했고(진짜 node), 그 뒤에만 가짜 claude가 떴다
    wait_until("가짜 claude가 뜸", || !launched(&world).is_empty()).await;
    assert_eq!(launched(&world).len(), 1);
    assert!(launched(&world)[0].contains("--settings"), "{:?}", launched(&world));
    assert_eq!(engine.app.gateways().len(), 1);
    assert_eq!(gateway_dir_entries(&world), vec![sandbox.clone()]);
    let backend = engine.app.host_backend().unwrap();
    // 감시는 샌드박스 id로 등록된다(세션 id가 아니다)
    assert!(backend.watches().has(&sandbox) && !backend.watches().has(&id));
    assert!(backend.gateways().len() == 1);
    // 이미 열린 터미널에 다시 여는 요청은 크기만 맞추고 하나만 둔다(크기 값은 1..1000을 받는다)
    let again = open(&engine, &id, r#"{"action":"open","cols":50,"rows":20}"#).await;
    assert_eq!((again.status(), json_of(&again)), (200, json!({ "ok": true })));
    assert_eq!(launched(&world).len(), 1);
    // 크기 값이 틀리면 Node처럼 400이고 아무것도 바꾸지 않는다
    assert_eq!(open(&engine, &id, r#"{"action":"open","cols":0,"rows":20}"#).await.status(), 400);
    assert_eq!(launched(&world).len(), 1);
    // 터미널을 닫으면 감시 등록이 지워진다(관문 서버와 파일은 세션 것이라 남는다: Node와 같다)
    let closed = send(&engine, "POST", &format!("/api/sessions/{id}/terminal"), Some(r#"{"action":"close"}"#)).await;
    assert_eq!(closed.status(), 200);
    assert!(!backend.watches().has(&sandbox));
    assert_eq!(engine.app.gateways().len(), 1);
    assert_eq!(gateway_dir_entries(&world), vec![sandbox.clone()]);
    // 닫은 뒤 다시 열면 같은 관문을 쓰고 새로 뜬다
    assert_eq!(open(&engine, &id, OPEN).await.status(), 200);
    wait_until("두 번째로 뜸", || launched(&world).len() == 2).await;
    assert!(backend.watches().has(&sandbox));
    // 세션을 멈추면 모두 사라진다
    stop(&engine, &id).await;
    assert!(engine.app.gateways().is_empty());
    assert_eq!(gateway_dir_entries(&world), Vec::<String>::new());
    assert!(backend.watches().is_empty());
}

#[tokio::test]
async fn 동시에_여러_번_열어도_터미널은_하나만_뜬다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], world.process_env()).await;
    put_node(&world.bin);
    let id = make_session(&world, &engine).await;
    let (a, b, c) = tokio::join!(open(&engine, &id, OPEN), open(&engine, &id, OPEN), open(&engine, &id, OPEN));
    for response in [&a, &b, &c] {
        assert_eq!((response.status(), json_of(response)), (200, json!({ "ok": true })));
    }
    wait_until("가짜 claude가 뜸", || !launched(&world).is_empty()).await;
    assert_eq!(launched(&world).len(), 1);
    assert_eq!(engine.app.gateways().len(), 1);
    stop(&engine, &id).await;
}

// ───────────────────────── 거절 ─────────────────────────

#[tokio::test]
async fn 범위_밖과_node_없음과_멈춘_세션은_아무것도_만들지_않고_거절한다() {
    let _serial = SERIAL.lock().await;
    // node가 없다: 501
    let world = World::new();
    let missing = world.root.join("no-such-node");
    let engine = start(&world, &[("JANGSEUNG_HOOK_NODE", missing.to_str().unwrap())], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let (status, message) = answer(&open(&engine, &id, OPEN).await);
    assert_eq!(status, 501, "{message}");
    assert!(!message.contains(world.root.to_str().unwrap()), "응답에 서버 경로가 있다: {message}");
    assert!(engine.app.gateways().is_empty() && launched(&world).is_empty());
    assert_eq!(gateway_dir_entries(&world), Vec::<String>::new());
    stop(&engine, &id).await;
    // 컨테이너 방식(실험)은 거절을 유지한다
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let (status, message) = answer(&open(&engine, &id, OPEN).await);
    assert_eq!(status, 501, "{message}");
    assert!(engine.app.gateways().is_empty() && launched(&world).is_empty());
    assert_eq!(gateway_dir_entries(&world), Vec::<String>::new());
    stop(&engine, &id).await;
    // 멈춘 세션: 409
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    stop(&engine, &id).await;
    assert_eq!(open(&engine, &id, OPEN).await.status(), 409);
    assert!(engine.app.gateways().is_empty() && launched(&world).is_empty());
}

/// 관문 폴더 자리를 링크로 막아 열기가 실패하면, 응답 글에는 서버 경로(임시 폴더)가 없다(#1813). 자세한 글은 서버 로그로 간다. 링크 너머는 건드리지 않는다
#[tokio::test]
async fn 관문_폴더_자리가_막혀_열지_못하면_응답에_서버_경로가_없다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let sandbox = sandbox_id_of(&world, &id);
    let elsewhere = world.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, world.root.join("gateway").join(&sandbox)).unwrap();
    let (status, message) = answer(&open(&engine, &id, OPEN).await);
    assert_eq!(status, 502, "{message}");
    assert!(message.starts_with("터미널을 열지 못했습니다"), "{message}");
    assert!(message.contains("관문 폴더가 심볼릭 링크입니다"), "{message}");
    assert!(!message.contains(world.root.to_str().unwrap()) && !message.contains("/tmp") && !message.contains(&sandbox), "응답에 서버 경로가 있다: {message}");
    assert!(launched(&world).is_empty(), "CLI가 떴다");
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "링크 너머에 쓰지 않는다");
    assert!(engine.app.gateways().is_empty(), "관문 서버가 남았다");
    stop(&engine, &id).await;
}

// ───────────────────────── ping ─────────────────────────

#[tokio::test]
async fn ping이_통과하지_못하면_터미널을_열지_않고_관문과_파일을_되돌린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_failing_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let (status, message) = answer(&open(&engine, &id, OPEN).await);
    assert_eq!(status, 502, "{message}");
    assert!(message.starts_with("터미널을 열지 못했습니다"), "{message}");
    // CLI는 뜬 적이 없다(훅이 돌지 못하면 CLI는 막지 않고 지나간다: ping 앞에서 멈춘다)
    assert!(launched(&world).is_empty());
    assert_nothing_left(&world, &engine, &id);
    // 한 번 실패한 뒤에도 다시 시도할 수 있다(남은 것이 없어서)
    assert_eq!(open(&engine, &id, OPEN).await.status(), 502);
    assert_nothing_left(&world, &engine, &id);
    stop(&engine, &id).await;
}

#[tokio::test]
async fn ping_사이에_node가_바뀌면_터미널을_열지_않는다() {
    // 신원은 열기 맨 앞에서 본다. 그 뒤 관문·파일·ping이 지나는 사이에 바뀐 node로 ping이 통과해도 PTY를 열지 않는다(독립 검토 L2)
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let node = put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let backend = engine.app.host_backend().unwrap();
    let bytes = std::fs::read(&node).unwrap();
    backend.__set_probe_hook(Arc::new(move |_place: &str| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        // 같은 내용으로 다시 쓴다: ping은 그대로 통과하지만 같은 파일이 아니다(ctime)
        std::fs::write(&node, &bytes).unwrap();
    }));
    let (status, message) = answer(&open(&engine, &id, OPEN).await);
    assert_eq!(status, 502, "{message}");
    assert!(launched(&world).is_empty(), "바뀐 node로 CLI를 띄웠다");
    // 바뀐 뒤에는 서버가 백엔드를 다시 내주지 않으므로(`host_backend` 거절) 미리 쥔 백엔드로 남은 것을 본다
    assert!(engine.app.gateways().is_empty(), "관문 서버가 남았다");
    assert_eq!(gateway_dir_entries(&world), Vec::<String>::new(), "관문 폴더의 파일이 남았다");
    assert!(backend.watches().is_empty() && backend.gateways().is_empty(), "감시나 기억한 관문이 남았다");
    assert!(engine.app.host_backend().is_err(), "바뀐 node로 다음 열기를 받는다");
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 백엔드는_ping_뒤와_pty_직전에_각각_node를_다시_본다() {
    // 두 확인은 서로를 받친다. 하나씩 따로 잡히도록 백엔드의 닿음 확인과 열기를 직접 부른다
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let node = put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    assert_eq!(open(&engine, &id, OPEN).await.status(), 200);
    let backend = engine.app.host_backend().unwrap();
    assert_eq!(open(&engine, &id, r#"{"action":"close"}"#).await.status(), 200);
    // 닫아도 기억한 관문(자리)은 멈출 때까지 남는다
    let names = gateway_dir_entries(&world);
    assert_eq!(names.len(), 1, "{names:?}");
    let dir = world.root.join("gateway").join(&names[0]);
    let place = [dir.clone(), dir.canonicalize().unwrap()]
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .find(|place| backend.gateways().get(place).is_some())
        .expect("기억한 관문의 자리");
    use jangseung_server::engine::terminal_core::{OpenOptions, TerminalBackend, TerminalSize};
    assert!(TerminalBackend::reachable(backend.as_ref(), &place).await, "바뀌기 전에는 닿는다");
    // 같은 내용으로 다시 쓴다: ping은 통과하지만 같은 파일이 아니다
    std::fs::write(&node, std::fs::read(&node).unwrap()).unwrap();
    assert!(!TerminalBackend::reachable(backend.as_ref(), &place).await, "바뀐 node로 돌린 ping을 닿았다고 봤다");
    let options = OpenOptions {
        id: id.clone(),
        size: TerminalSize { cols: 80, rows: 24 },
        initial_prompt: None,
        resume_conversation: None,
        on_data: Arc::new(|_| {}),
        on_exit: Arc::new(|_| {}),
    };
    let opened = TerminalBackend::open(backend.as_ref(), &place, options).await;
    assert!(opened.as_ref().is_err_and(|message| message.contains("node")), "바뀐 node로 PTY를 띄웠다: {:?}", opened.as_ref().err());
    stop(&engine, &id).await;
}

// ───────────────────────── 열린 뒤 node가 바뀌면 ─────────────────────────

#[tokio::test]
async fn 열린_뒤_node가_덮어써지면_감시가_위반으로_잡고_다음_요청_시작이_위반을_받는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let node = put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let sandbox = sandbox_id_of(&world, &id);
    assert_eq!(open(&engine, &id, OPEN).await.status(), 200);
    let (_subscription, mut messages) = engine.app.terminals().subscribe_channel(&id);
    let backend = engine.app.host_backend().unwrap();
    let control = backend.watches().get(&sandbox).expect("감시 등록");
    control.recheck().await;
    assert!(control.view().problems.is_empty() && control.view().live.is_empty(), "{:?}", control.view());
    // 같은 사용자의 에이전트가 같은 자리에서 node를 덮어쓴다(경로·권한은 그대로다)
    let overwrite = std::fs::read("/usr/bin/false").unwrap();
    let mut file = std::fs::OpenOptions::new().write(true).truncate(true).open(&node).unwrap();
    std::io::Write::write_all(&mut file, &overwrite).unwrap();
    drop(file);
    control.recheck().await;
    let view = control.view();
    assert!(view.live.iter().chain(view.problems.iter()).any(|text| text.contains("node")), "{view:?}");
    // 화면에 경고가 가고, 세션에 위반이 담긴다(관문 파일이 바뀌었을 때와 같은 길)
    let mut warned = false;
    while let Ok(message) = messages.try_recv() {
        warned |= matches!(&message, TerminalMessage::Warning { message } if message.contains("node"));
    }
    assert!(warned, "화면에 경고가 가지 않았다");
    let (boot, _) = engine.app.live_session(&id).unwrap();
    wait_until("위반이 담김", || boot.has_pending_violation()).await;
    // 바뀐 node가 도는 훅은 관문에 닿지 않을 수 있다(위반을 받을 길이 그 훅뿐이다): 터미널을 닫아 CLI를 멈춘다(독립 검토 M1)
    wait_until("터미널이 닫힘", || !engine.app.terminals().is_active(&id)).await;
    // 열린 터미널의 다음 요청 시작도 위반을 받는다(처리기가 살아 있는 위반을 읽는다)
    let address = engine.app.gateways().ensure(&id, start_with_handlers(|| unreachable!("관문은 이미 떠 있다"), "127.0.0.1".to_owned())).await.unwrap();
    let port: u16 = address.hook_url.rsplit(':').next().unwrap().split('/').next().unwrap().parse().unwrap();
    let body = json!({ "prompt": "고쳐 주세요", "session_id": "x" }).to_string();
    let head = format!("POST /prompt HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", address.hook_token, body.len());
    assert_eq!(raw_request(port, &head).await.status(), 200);
    let host = engine.app.terminal_run_host(&id).await.unwrap();
    let run = open_terminal_run(&host).expect("실행이 열렸다");
    // 터미널을 닫으며 감시도 내려갔으므로 살아 있는 위반은 "감시 없음"이다. 어느 글이든 위반이 실린다(통과로 접히지 않는다)
    assert!(run.terminal().violation.as_deref().is_some_and(|text| text.contains("node") || text.contains("감시")), "{:?}", run.terminal().violation);
    assert!(release_ticket(&host, run.ticket));
    host.runs().clear_if(run.ticket);
    // 서버는 같은 node로 새 터미널을 열어 주지 않는다(바뀐 뒤에는 서버를 다시 띄울 때까지 거절)
    assert_eq!(open(&engine, &id, r#"{"action":"close"}"#).await.status(), 200);
    assert_eq!(open(&engine, &id, OPEN).await.status(), 501);
    stop(&engine, &id).await;
}

// ───────────────────────── 보조 키 ─────────────────────────

#[tokio::test]
async fn 처리기는_세션_id로_등록된_감시를_이_세션의_감시로_읽지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let sandbox = sandbox_id_of(&world, &id);
    assert_ne!(sandbox, id);
    let prepared = engine.app.prepare_terminal_open(&id).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    let host = engine.app.terminal_run_host(&id).await.unwrap();
    // 세션 id로 등록한 건강한 감시 하나(샌드박스 id로는 아무것도 등록하지 않았다)
    let watch = HostWatch::missing(Arc::new(|_| {}), "시험용");
    let _registration = prepared.backend.watches().register(&id, watch.control());
    prepared.handlers.prompt(&hook_input(&json!({ "prompt": "고쳐 주세요", "session_id": "x" }))).await.unwrap();
    let run = open_terminal_run(&host).expect("실행이 열렸다");
    assert_eq!(run.terminal().violation.as_deref(), Some(jangseung_server::engine::turn_front::WATCH_MISSING), "세션 id로 등록한 감시를 이 세션의 감시로 읽었다");
    assert!(release_ticket(&host, run.ticket));
    host.runs().clear_if(run.ticket);
    // 턴 끝 앞쪽의 감시 조회도 같다: 세션 id로 등록한 감시는 이 세션의 감시가 아니다
    let front = engine.app.terminal_front_host(&id, Some(prepared.backend.watches())).await.unwrap();
    assert!(FrontHost::watch(&front).is_none(), "턴 끝 앞쪽이 세션 id로 등록한 감시를 이 세션의 감시로 읽었다");
    stop(&engine, &id).await;
}

// ───────────────────────── 패닉 · 버려짐 · 종료 신호 ─────────────────────────

#[tokio::test]
async fn ping_도중_패닉해도_관문과_파일과_감시와_터미널이_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    engine.app.host_backend().unwrap().__set_probe_hook(Arc::new(|_| panic!("시험이 시킨 패닉: ping")));
    let (status, message) = answer(&open(&engine, &id, OPEN).await);
    assert_eq!(status, 502, "{message}");
    assert!(launched(&world).is_empty());
    assert_nothing_left(&world, &engine, &id);
    // 고친 뒤에는 다시 열린다(되돌림이 다음 열기를 막지 않는다)
    engine.app.host_backend().unwrap().__set_probe_hook(Arc::new(|_| {}));
    assert_eq!(open(&engine, &id, OPEN).await.status(), 200);
    stop(&engine, &id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 요청이_끊겨_future가_버려져도_여는_일은_끝까지_가고_실패하면_되돌린다() {
    let _serial = SERIAL.lock().await;
    // 실패하는 열기: 요청을 보낸 쪽이 곧바로 끊어도 되돌림이 돈다
    let world = World::new();
    put_failing_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let (reached_tx, reached_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = std::sync::Mutex::new(go_rx);
    let reached_tx = std::sync::Mutex::new(reached_tx);
    engine.app.host_backend().unwrap().__set_probe_hook(Arc::new(move |_| {
        let _ = reached_tx.lock().unwrap().send(());
        let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(20));
    }));
    let app = engine.app.clone();
    let id2 = id.clone();
    let doomed = tokio::spawn(async move { app.open_terminal(&id2, jangseung_server::engine::terminal_core::SizeRequest { cols: Some(80.0), rows: Some(24.0) }).await });
    tokio::task::spawn_blocking(move || reached_rx.recv_timeout(Duration::from_secs(20)).expect("ping에 닿지 않았다")).await.unwrap();
    // 여는 일이 ping에서 멈춰 있는 동안 부른 쪽의 Future를 버린다
    doomed.abort();
    let _ = doomed.await;
    go_tx.send(()).unwrap();
    wait_until("되돌림", || engine.app.gateways().is_empty() && gateway_dir_entries(&world).is_empty()).await;
    assert!(launched(&world).is_empty());
    assert_nothing_left(&world, &engine, &id);
    stop(&engine, &id).await;

    // 성공하는 열기: 버려져도 끝까지 가서 일관되게 열려 있다(관문·파일·감시·PTY가 모두 있거나 모두 없다)
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let sandbox = sandbox_id_of(&world, &id);
    let (reached_tx, reached_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = std::sync::Mutex::new(go_rx);
    let reached_tx = std::sync::Mutex::new(reached_tx);
    engine.app.host_backend().unwrap().__set_probe_hook(Arc::new(move |_| {
        let _ = reached_tx.lock().unwrap().send(());
        let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(20));
    }));
    let app = engine.app.clone();
    let id2 = id.clone();
    let abandoned = tokio::spawn(async move { app.open_terminal(&id2, jangseung_server::engine::terminal_core::SizeRequest { cols: Some(80.0), rows: Some(24.0) }).await });
    tokio::task::spawn_blocking(move || reached_rx.recv_timeout(Duration::from_secs(20)).expect("ping에 닿지 않았다")).await.unwrap();
    abandoned.abort();
    let _ = abandoned.await;
    go_tx.send(()).unwrap();
    wait_until("열림", || engine.app.terminals().presence(&id).is_some() && launched(&world).len() == 1).await;
    let backend = engine.app.host_backend().unwrap();
    assert!(backend.watches().has(&sandbox));
    assert_eq!(engine.app.gateways().len(), 1);
    assert_eq!(gateway_dir_entries(&world), vec![sandbox]);
    stop(&engine, &id).await;
    assert_nothing_left(&world, &engine, &id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 여는_도중_종료_신호가_오면_터미널은_뜨지_않고_관문과_파일이_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let (reached_tx, reached_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = std::sync::Mutex::new(go_rx);
    let reached_tx = std::sync::Mutex::new(reached_tx);
    engine.app.host_backend().unwrap().__set_probe_hook(Arc::new(move |_| {
        let _ = reached_tx.lock().unwrap().send(());
        let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(20));
    }));
    let pending = {
        let (app, id) = (engine.app.clone(), id.clone());
        tokio::spawn(async move { app.open_terminal(&id, jangseung_server::engine::terminal_core::SizeRequest { cols: Some(80.0), rows: Some(24.0) }).await })
    };
    tokio::task::spawn_blocking(move || reached_rx.recv_timeout(Duration::from_secs(20)).expect("ping에 닿지 않았다")).await.unwrap();
    // ping 직전: 관문은 떠 있고 파일은 써졌다. 이때 종료 신호가 온다
    assert_eq!(engine.app.gateways().len(), 1);
    assert_eq!(gateway_dir_entries(&world).len(), 1);
    engine.app.shutdown();
    engine.app.close_gateways().await;
    go_tx.send(()).unwrap();
    let outcome = pending.await.unwrap();
    assert!(outcome.is_err(), "종료 신호 뒤에 열렸다: {outcome:?}");
    wait_until("되돌림", || gateway_dir_entries(&world).is_empty()).await;
    assert!(launched(&world).is_empty(), "종료 신호 뒤에 CLI가 떴다");
    assert_nothing_left(&world, &engine, &id);
    // 종료 신호 뒤의 열기는 거절한다
    assert!(engine.app.open_terminal(&id, jangseung_server::engine::terminal_core::SizeRequest { cols: Some(80.0), rows: Some(24.0) }).await.is_err());
    assert_nothing_left(&world, &engine, &id);
}
