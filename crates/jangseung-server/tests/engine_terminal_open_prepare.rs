//! 열기 앞 준비(H8a+b, ADR-337, #1807): 엔진이 이 컴퓨터 방식 터미널 백엔드를 쥐고, 훅 스크립트를 돌릴 node 경로를 정하고, 처리기에 감시 등록부를 꽂고, 열기 범위를 claude-code + 이 컴퓨터 방식으로 좁힌다.
//! 열기 성공 길(H8c, ADR-339)은 `engine_terminal_open.rs`가 시험한다. 이 파일은 준비만 본다. 진짜 docker·모델·CLI·진짜 PTY를 쓰지 않는다. 모든 폴더는 임시 폴더다. 세션은 `POST /api/sessions`로 만든다(가짜 docker).
//! 기계에 달린 값(임시 경로·포트)은 기대값에 넣지 않는다.
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{raw_request, RawResponse};
use jangseung_guard::js_json::{self, JsValue};
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_gateway::GatewayHandlers;
use jangseung_server::engine::terminal_core::{PtyHandle, TerminalBackend, TerminalTarget};
use std::io::Write as _;
use jangseung_server::engine::terminal_open::{host_mode_of, open_scope, resolve_hook_node, OpenScope};
use jangseung_server::engine::terminal_run::{open_terminal_run, release_ticket, RunHost};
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

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect()
}

fn scope(host_mode: Option<bool>, backend: Option<&str>, workspace_local: Option<bool>, scope_bound: Option<bool>) -> OpenScope {
    OpenScope { host_mode, backend: backend.map(str::to_owned), workspace_local, scope_bound }
}

/// 이 시험의 세계에 실행 파일 `node`를 둔다(훅 스크립트를 돌리지 않으므로 아무것도 하지 않는다). 스크립트는 node로 받지 않으므로 기계의 실제 실행 파일(`true`)을 복사한다
fn put_node(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let node = dir.join("node");
    native_copy(&node, "/usr/bin/true");
    node
}

/// 실제 실행 파일(Mach-O·ELF)을 `path`에 복사하고 실행 권한을 준다
fn native_copy(path: &Path, from: &str) {
    std::fs::copy(from, path).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

fn canonical(path: &Path) -> String {
    std::fs::canonicalize(path).unwrap().to_string_lossy().into_owned()
}

fn sandbox_id_of(world: &World, id: &str) -> String {
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(id)).unwrap()).unwrap();
    stored["sandbox"]["id"].as_str().unwrap().to_owned()
}

struct FakePty;

impl PtyHandle for FakePty {
    fn write(&self, _data: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
    fn resize(&self, _cols: u16, _rows: u16) -> std::io::Result<()> {
        Ok(())
    }
    fn close(&self) {}
}

fn hook_input(value: &Value) -> JsValue {
    js_json::parse(&value.to_string()).unwrap()
}

// ───────────────────────── 범위 함수 ─────────────────────────

#[test]
fn 범위_함수는_claude_code와_이_컴퓨터_방식만_통과시키고_모르는_값은_모두_막는다() {
    // (사실, 통과해야 하는가, 이름)
    let table = [
        (scope(Some(true), Some("claude-code"), Some(false), Some(false)), true, "claude-code + 이 컴퓨터 방식"),
        (scope(Some(true), Some("codex"), Some(false), Some(false)), false, "codex"),
        (scope(Some(true), Some("api"), Some(false), Some(false)), false, "api(자체 CLI)"),
        (scope(Some(true), Some("commandcode"), Some(false), Some(false)), false, "commandcode"),
        (scope(Some(true), Some("opencode"), Some(false), Some(false)), false, "opencode"),
        (scope(Some(true), Some("gemini"), Some(false), Some(false)), false, "gemini"),
        (scope(Some(true), Some(""), Some(false), Some(false)), false, "빈 백엔드 이름"),
        (scope(Some(true), Some("Claude-Code"), Some(false), Some(false)), false, "대소문자가 다른 이름"),
        (scope(Some(true), Some(" claude-code"), Some(false), Some(false)), false, "앞 공백"),
        (scope(Some(true), Some("claude-code\n"), Some(false), Some(false)), false, "끝 줄바꿈"),
        (scope(Some(true), Some("claude-code\u{200b}"), Some(false), Some(false)), false, "보이지 않는 글자"),
        (scope(Some(false), Some("claude-code"), Some(false), Some(false)), false, "컨테이너 방식"),
        (scope(Some(true), Some("claude-code"), Some(true), Some(false)), true, "내 폴더 방식(ADR-360부터 연다. 폴더 자리 확인은 준비의 다음 단계)"),
        (scope(Some(true), Some("claude-code"), Some(false), Some(true)), false, "카드 맥락(쓰기 범위)"),
        (scope(None, Some("claude-code"), Some(false), Some(false)), false, "방식을 모름"),
        (scope(Some(true), None, Some(false), Some(false)), false, "백엔드를 읽지 못함"),
        (scope(Some(true), Some("claude-code"), None, Some(false)), false, "작업 방식을 읽지 못함"),
        (scope(Some(true), Some("claude-code"), Some(false), None), false, "카드 맥락을 읽지 못함"),
        (scope(None, None, None, None), false, "아무것도 모름"),
    ];
    for (facts, pass, name) in table {
        let result = open_scope(&facts);
        assert_eq!(result.is_ok(), pass, "{name}: {result:?}");
        if let Err(message) = result {
            assert!(!message.is_empty(), "{name}: 거절에는 까닭이 있어야 한다");
        }
    }
}

// ───────────────────────── node 경로 ─────────────────────────

#[test]
fn node_경로는_환경_변수를_먼저_보고_링크를_푼_실제_경로로_정한다() {
    let temp = common::short_dir();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let real = put_node(&root.join("real"));
    let link_dir = root.join("links");
    std::fs::create_dir_all(&link_dir).unwrap();
    std::os::unix::fs::symlink(&real, link_dir.join("node-link")).unwrap();
    let other = put_node(&root.join("onpath"));
    let process_env = pairs(&[("PATH", other.parent().unwrap().to_str().unwrap())]);
    // 환경 변수가 PATH보다 먼저다. 링크는 실제 파일로 푼다
    let env = Env::from_pairs([("JANGSEUNG_HOOK_NODE", link_dir.join("node-link").to_str().unwrap())]);
    assert_eq!(resolve_hook_node(&env, &process_env), Ok(canonical(&real)));
    // 앞뒤 공백은 걷는다(다른 설정 값과 같다)
    let env = Env::from_pairs([("JANGSEUNG_HOOK_NODE", format!("  {}  ", real.display()))]);
    assert_eq!(resolve_hook_node(&env, &process_env), Ok(canonical(&real)));
    // 옛 이름도 읽는다(`Env::get`이 새 이름을 먼저 보고 없으면 옛 이름을 본다)
    let env = Env::from_pairs([("B_STUDIO_HOOK_NODE", real.to_str().unwrap())]);
    assert_eq!(resolve_hook_node(&env, &process_env), Ok(canonical(&real)));
}

#[test]
fn 환경_변수가_틀리면_path로_돌아가지_않고_거절한다() {
    let temp = common::short_dir();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let on_path = put_node(&root.join("onpath"));
    let process_env = pairs(&[("PATH", on_path.parent().unwrap().to_str().unwrap())]);
    let dir = root.join("a-dir");
    std::fs::create_dir_all(&dir).unwrap();
    let plain = root.join("plain");
    std::fs::write(&plain, "x").unwrap();
    std::fs::set_permissions(&plain, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    let dangling = root.join("dangling");
    std::os::unix::fs::symlink(root.join("nowhere"), &dangling).unwrap();
    // 이름에 제어 문자가 든 실제 실행 파일(파일은 있고 실행도 된다: 제어 문자 검사만이 막는다)
    let bell = root.join("node\u{7}");
    native_copy(&bell, "/usr/bin/true");
    let bad_values: Vec<(String, &str)> = vec![
        (bell.to_string_lossy().into_owned(), "이름에 제어 문자가 든 실제 파일"),
        ("node".to_owned(), "상대 경로"),
        ("./node".to_owned(), "점 상대 경로"),
        (root.join("missing").to_string_lossy().into_owned(), "없는 파일"),
        (dir.to_string_lossy().into_owned(), "폴더"),
        (plain.to_string_lossy().into_owned(), "실행 권한이 없는 파일"),
        (dangling.to_string_lossy().into_owned(), "끊어진 링크"),
        (format!("{}\n/bin/sh", on_path.display()), "줄바꿈이 낀 값"),
        (format!("{}\u{7}", on_path.display()), "제어 문자가 낀 값"),
    ];
    for (value, name) in bad_values {
        let env = Env::from_pairs([("JANGSEUNG_HOOK_NODE", value.as_str())]);
        let result = resolve_hook_node(&env, &process_env);
        let error = result.expect_err(name);
        assert!(error.contains("JANGSEUNG_HOOK_NODE"), "{name}: {error}");
    }
}

#[test]
fn 환경_변수가_없으면_path에서_첫_실행_파일을_찾고_상대_항목은_건너뛴다() {
    let temp = common::short_dir();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let first = root.join("first");
    std::fs::create_dir_all(&first).unwrap();
    // first에는 실행 권한이 없는 `node`가 있다: 건너뛴다
    std::fs::write(first.join("node"), "x").unwrap();
    std::fs::set_permissions(first.join("node"), std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    let second = put_node(&root.join("second"));
    // 현재 작업 폴더에서 실제로 닿는 상대 경로로 `node`를 가리키는 항목을 만든다: 건너뛰지 않으면 이것이 먼저 뽑힌다
    let relative_dir = root.join("rel");
    put_node(&relative_dir);
    let cwd = std::env::current_dir().unwrap();
    let up = "../".repeat(cwd.components().count() - 1);
    let relative_entry = format!("{up}{}", relative_dir.strip_prefix("/").unwrap().display());
    assert!(cwd.join(&relative_entry).join("node").is_file(), "상대 항목이 node에 닿아야 이 시험이 뜻이 있다");
    let env = Env::default();
    let path = format!(":{relative_entry}:./{relative_entry}:{}:{}", first.display(), second.parent().unwrap().display());
    assert_eq!(resolve_hook_node(&env, &pairs(&[("PATH", &path)])), Ok(canonical(&second)));
}

#[test]
fn node를_찾지_못하면_거절한다() {
    let temp = common::short_dir();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let env = Env::default();
    for process_env in [pairs(&[]), pairs(&[("PATH", "")]), pairs(&[("PATH", empty.to_str().unwrap())]), pairs(&[("PATH", "rel:./x")])] {
        let error = resolve_hook_node(&env, &process_env).expect_err("node가 없다");
        assert!(error.contains("JANGSEUNG_HOOK_NODE"), "{error}");
    }
    // 빈 환경 변수는 없는 것과 같다(다른 설정 값과 같다): PATH에서 찾는다
    let on_path = put_node(&root.join("onpath"));
    let env = Env::from_pairs([("JANGSEUNG_HOOK_NODE", "  ")]);
    assert_eq!(resolve_hook_node(&env, &pairs(&[("PATH", on_path.parent().unwrap().to_str().unwrap())])), Ok(canonical(&on_path)));
}

// ───────────────────────── 엔진이 쥐는 것 ─────────────────────────

#[tokio::test]
async fn 준비는_백엔드와_감시를_꽂은_처리기를_주고_백엔드는_하나만_쥔다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let first = engine.app.prepare_terminal_open(&id).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    let second = engine.app.prepare_terminal_open(&id).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    // 백엔드는 서버마다 하나다: 감시 등록부도 하나다(처리기가 읽는 등록부와 백엔드가 쓰는 등록부가 같다)
    assert!(Arc::ptr_eq(&first.backend, &second.backend));
    assert!(Arc::ptr_eq(&first.backend, &engine.app.host_backend().unwrap()));
    assert_eq!(first.backend.node_path(), canonical(&world.bin.join("node")));
    // 준비는 아무것도 만들지 않는다: 관문도, 터미널도, 관문 폴더의 파일도
    assert!(engine.app.gateways().is_empty());
    assert!(first.backend.gateways().is_empty() && first.backend.watches().is_empty());
    assert_eq!(std::fs::read_dir(world.root.join("gateway")).unwrap().count(), 0);
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 감시_등록_키와_처리기_조회_키는_같은_샌드박스_id다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let sandbox = sandbox_id_of(&world, &id);
    assert_ne!(sandbox, id, "세션 id와 샌드박스 id는 다른 값이다(이 시험이 키를 가려내려면 달라야 한다)");
    let prepared = engine.app.prepare_terminal_open(&id).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    let host = engine.app.terminal_run_host(&id).await.unwrap();
    let violation_after_prompt = |hooks: Arc<jangseung_server::engine::terminal_hooks::TerminalHooks>| {
        let host = &host;
        async move {
            hooks.prompt(&hook_input(&json!({ "prompt": "고쳐 주세요", "session_id": "x" }))).await.unwrap();
            let run = open_terminal_run(host).expect("실행이 열렸다");
            let violation = run.terminal().violation.clone();
            assert!(release_ticket(host, run.ticket));
            host.runs().clear_if(run.ticket);
            violation
        }
    };
    // 등록 전: 처리기는 감시를 찾지 못해 "등록 없음"을 위반으로 적는다(열린 쪽으로 틀리지 않는다)
    assert_eq!(violation_after_prompt(prepared.handlers.clone()).await.as_deref(), Some(jangseung_server::engine::turn_front::WATCH_MISSING));
    // 백엔드가 `target.sandbox_id`(= 세션의 샌드박스 id)로 등록한다: 처리기가 그것을 찾는다
    let target = TerminalTarget { sandbox_id: sandbox.clone(), ..TerminalTarget::default() };
    let stop_watch = prepared.backend.watch("자리", Arc::new(FakePty), &target, Arc::new(|_| {})).expect("감시 등록");
    assert!(prepared.backend.watches().has(&sandbox) && !prepared.backend.watches().has(&id));
    let violation = violation_after_prompt(prepared.handlers.clone()).await;
    assert_ne!(violation.as_deref(), Some(jangseung_server::engine::turn_front::WATCH_MISSING), "등록한 감시를 처리기가 찾지 못했다: {violation:?}");
    // 등록을 거두면 다시 "등록 없음"이다(짝)
    stop_watch();
    assert!(!prepared.backend.watches().has(&sandbox));
    assert_eq!(violation_after_prompt(prepared.handlers.clone()).await.as_deref(), Some(jangseung_server::engine::turn_front::WATCH_MISSING));
    // 세션 id로 등록한 감시는 이 세션의 감시가 아니다(둘째 열쇠는 지웠다, ADR-339): `engine_terminal_open.rs`가 고정한다
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 갈라진_엔진이_쥔_백엔드의_등록부는_다른_엔진의_처리기에_꽂히지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let one = start(&world, &[], world.process_env()).await;
    let two = start(&world, &[], world.process_env()).await;
    assert!(!Arc::ptr_eq(&one.app.host_backend().unwrap(), &two.app.host_backend().unwrap()));
    assert!(!Arc::ptr_eq(&one.app.host_backend().unwrap().watches(), &two.app.host_backend().unwrap().watches()));
}

#[tokio::test]
async fn node를_찾지_못하면_백엔드를_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let empty = world.root.join("emptybin");
    std::fs::create_dir_all(&empty).unwrap();
    let process_env = pairs(&[("PATH", empty.to_str().unwrap()), ("HOME", world.home.to_str().unwrap())]);
    let engine = start(&world, &[], process_env).await;
    let error = engine.app.host_backend().map(|_| ()).expect_err("PATH에 node가 없다");
    assert!(error.contains("JANGSEUNG_HOOK_NODE"), "{error}");
    // 실패는 기억하지 않는다: 두 번째도 같은 까닭으로 거절한다(지금 환경으로 다시 정한다)
    assert_eq!(engine.app.host_backend().map(|_| ()).expect_err("두 번째"), error);
}

#[tokio::test]
async fn 설정한_node가_틀리면_준비를_거절하고_아무것도_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    // PATH에는 node가 있지만 환경 변수가 먼저고, 틀린 환경 변수는 PATH로 돌아가지 않는다
    let missing = world.root.join("no-such-node");
    let engine = start(&world, &[("JANGSEUNG_HOOK_NODE", missing.to_str().unwrap())], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let refusal = engine.app.prepare_terminal_open(&id).await.map(|_| ()).expect_err("node가 틀렸다");
    assert_eq!(refusal.status, 501, "{refusal:?}");
    assert!(refusal.message.contains("JANGSEUNG_HOOK_NODE"), "{refusal:?}");
    assert!(!refusal.message.contains(world.root.to_str().unwrap()), "거절 글에 서버 경로가 있다: {}", refusal.message);
    assert!(engine.app.gateways().is_empty());
    assert_eq!(std::fs::read_dir(world.root.join("gateway")).unwrap().count(), 0);
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 없는_세션과_멈춘_세션은_준비를_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let none = engine.app.prepare_terminal_open("nope").await.map(|_| ()).expect_err("없는 세션");
    assert_eq!(none.status, 409, "{none:?}");
    let id = make_session(&world, &engine).await;
    stop(&engine, &id).await;
    let stopped = engine.app.prepare_terminal_open(&id).await.map(|_| ()).expect_err("멈춘 세션");
    assert_eq!(stopped.status, 409, "{stopped:?}");
}

#[tokio::test]
async fn 컨테이너_방식이면_준비를_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let refusal = engine.app.prepare_terminal_open(&id).await.map(|_| ()).expect_err("컨테이너 방식");
    assert_eq!(refusal.status, 501, "{refusal:?}");
    assert!(refusal.message.contains("컨테이너"), "{refusal:?}");
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 준비만_부르면_관문도_터미널도_파일도_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    engine.app.prepare_terminal_open(&id).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    assert!(engine.app.gateways().is_empty());
    assert!(engine.app.terminals().presence(&id).is_none());
    assert_eq!(std::fs::read_dir(world.root.join("gateway")).unwrap().count(), 0);
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 정한_뒤에_node가_지워지거나_바뀌면_다음_준비는_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let node = put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    let first = engine.app.prepare_terminal_open(&id).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    // 실행 권한을 거두면 거절한다
    std::fs::set_permissions(&node, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    let refusal = engine.app.prepare_terminal_open(&id).await.map(|_| ()).expect_err("실행 권한이 없다");
    assert_eq!(refusal.status, 501, "{refusal:?}");
    // 지우면 거절한다
    std::fs::remove_file(&node).unwrap();
    assert!(engine.app.prepare_terminal_open(&id).await.is_err());
    // 다른 파일(링크)로 바뀌면 거절한다: 정해 둔 실제 경로와 다르다
    let other = put_node(&world.root.join("other"));
    std::os::unix::fs::symlink(&other, &node).unwrap();
    assert!(engine.app.prepare_terminal_open(&id).await.is_err());
    // 같은 자리에 다시 만들어도 정해 둔 파일이 아니다(신원이 다르다): 서버를 다시 띄울 때까지 거절한다. 백엔드를 바꾸지 않는다(열린 터미널의 감시 등록부를 잃지 않는다)
    std::fs::remove_file(&node).unwrap();
    put_node(&world.bin);
    assert!(engine.app.prepare_terminal_open(&id).await.is_err(), "다시 만든 node를 정해 둔 것으로 읽었다");
    drop(first);
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 정한_node의_내용이_같은_자리에서_바뀌면_다음_준비는_거절한다() {
    // 같은 사용자로 도는 에이전트는 사용자 소유의 node(nvm 등)를 같은 경로·같은 권한으로 덮어쓸 수 있다. 경로만 보면 같은 파일로 읽는다
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let node = put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    engine.app.prepare_terminal_open(&id).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    let before = std::fs::metadata(&node).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    // 같은 자리에서 내용만 바꾼다(파일을 지우지 않으므로 inode와 권한은 그대로다)
    let other = std::fs::read("/usr/bin/false").unwrap();
    std::fs::OpenOptions::new().write(true).truncate(true).open(&node).unwrap().write_all(&other).unwrap();
    let after = std::fs::metadata(&node).unwrap();
    assert_eq!(std::os::unix::fs::MetadataExt::ino(&before), std::os::unix::fs::MetadataExt::ino(&after), "같은 파일이어야 이 시험이 뜻이 있다");
    let refusal = engine.app.prepare_terminal_open(&id).await.map(|_| ()).expect_err("내용이 바뀐 node를 같은 것으로 읽었다");
    assert_eq!(refusal.status, 501, "{refusal:?}");
    assert!(!refusal.message.contains(world.bin.to_str().unwrap()), "거절 글에 경로를 싣지 않는다: {refusal:?}");
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 크기가_같고_수정_시각을_되돌린_덮어쓰기도_거절한다() {
    // 같은 사용자는 내용을 같은 크기로 바꾸고 mtime을 되돌릴 수 있다(utimes). ctime은 되돌리지 못한다
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let node = put_node(&world.bin);
    let engine = start(&world, &[], world.process_env()).await;
    let id = make_session(&world, &engine).await;
    engine.app.prepare_terminal_open(&id).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    let before = std::fs::metadata(&node).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut bytes = std::fs::read(&node).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    let mut file = std::fs::OpenOptions::new().write(true).open(&node).unwrap();
    file.write_all(&bytes).unwrap();
    file.set_modified(before.modified().unwrap()).unwrap();
    drop(file);
    let after = std::fs::metadata(&node).unwrap();
    use std::os::unix::fs::MetadataExt as _;
    assert_eq!((before.ino(), before.size(), before.mtime(), before.mtime_nsec()), (after.ino(), after.size(), after.mtime(), after.mtime_nsec()), "ctime만 다르게 해야 이 시험이 뜻이 있다");
    assert_ne!((before.ctime(), before.ctime_nsec()), (after.ctime(), after.ctime_nsec()));
    assert!(engine.app.prepare_terminal_open(&id).await.is_err(), "ctime만 바뀐 node를 같은 것으로 읽었다");
    stop(&engine, &id).await;
}

#[test]
fn 스크립트_파일은_node로_받지_않는다() {
    // 버전 관리자의 셸 스크립트 shim은 훅이 도는 작업 폴더의 파일(.tool-versions 등)을 읽어 실제로 돌 node를 고를 수 있다
    let temp = common::short_dir();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let shim_dir = root.join("shims");
    std::fs::create_dir_all(&shim_dir).unwrap();
    common::write_executable(&shim_dir.join("node"), "#!/bin/sh\nexec /usr/bin/true \"$@\"\n");
    let real = put_node(&root.join("real"));
    let env = Env::from_pairs([("JANGSEUNG_HOOK_NODE", shim_dir.join("node").to_str().unwrap())]);
    let error = resolve_hook_node(&env, &pairs(&[])).expect_err("스크립트");
    assert!(error.contains("JANGSEUNG_HOOK_NODE"), "{error}");
    // PATH에서는 스크립트를 건너뛰고 다음 실제 실행 파일을 쓴다
    let path = format!("{}:{}", shim_dir.display(), real.parent().unwrap().display());
    assert_eq!(resolve_hook_node(&Env::default(), &pairs(&[("PATH", &path)])), Ok(canonical(&real)));
}

#[test]
fn 터미널_방식은_이_컴퓨터_컨테이너_모르는_값_셋으로_갈린다() {
    let of = |terminal: Option<&str>, extra: &[(&str, &str)]| {
        let mut items: Vec<(&str, &str)> = extra.to_vec();
        if let Some(value) = terminal {
            items.push(("JANGSEUNG_TERMINAL", value));
        }
        host_mode_of(&Env::from_pairs(items))
    };
    assert_eq!(of(None, &[]), Some(true));
    assert_eq!(of(Some("host"), &[]), Some(true));
    assert_eq!(of(Some("container"), &[("JANGSEUNG_EXPERIMENTAL", "1")]), Some(false));
    assert_eq!(of(Some("오타"), &[]), None, "모르는 값은 방식을 정하지 못한다");
    // 터미널을 쓸 수 없는 서버(인증을 켠 서버 방식, 인증 설정을 읽지 못함)는 방식이 적혀 있어도 정하지 못한 것이다
    let secret = "s".repeat(32);
    let tokens = format!("alice:{}", "a".repeat(24));
    let token_server = [("JANGSEUNG_AUTH", "token"), ("JANGSEUNG_AUTH_SECRET", secret.as_str()), ("JANGSEUNG_AUTH_TOKENS", tokens.as_str())];
    assert_eq!(of(None, &token_server), None, "인증을 켠 서버는 이 컴퓨터 방식 터미널을 쓰지 않는다");
    assert_eq!(of(Some("host"), &token_server), None);
    assert_eq!(of(None, &[("JANGSEUNG_AUTH", "오타")]), None, "인증 설정을 읽지 못한 서버");
}

#[test]
fn 상대_경로가_실제_실행_파일에_닿아도_node로_받지_않는다() {
    let temp = common::short_dir();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let real = put_node(&root.join("rel"));
    let cwd = std::env::current_dir().unwrap();
    let relative = format!("{}{}", "../".repeat(cwd.components().count() - 1), real.strip_prefix("/").unwrap().display());
    assert!(cwd.join(&relative).is_file(), "상대 경로가 실제 파일에 닿아야 이 시험이 뜻이 있다");
    let env = Env::from_pairs([("JANGSEUNG_HOOK_NODE", relative.as_str())]);
    let error = resolve_hook_node(&env, &pairs(&[])).expect_err("상대 경로");
    assert!(error.contains("JANGSEUNG_HOOK_NODE"), "{error}");
}
