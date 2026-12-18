//! 터미널 화면 꼬리의 저장·재생(T7b, ADR-368, #1940)을 진짜 세션·진짜 PTY(가짜 claude)로 본다. 터미널을 닫으면 화면 글이 세션 상태 폴더에 가려져 남고,
//! 다시 열면 재생 맨 앞에 구분 줄과 함께 온다. 시크릿을 선언한 세션은 쓰지 않고, 세션을 지울 때 파일이 먼저 지워진다(링크 너머는 건드리지 않는다).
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
use jangseung_server::engine::terminal_scrollback::{scrollback_file, settle_stops, SCROLLBACK_MARK};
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
        common::write_executable(&bin.join("claude"), &format!("#!/bin/sh\nif [ \"$1\" = auth ]; then echo '{{\"loggedIn\":true}}'; exit 0; fi\necho \"$(pwd -P)\" >> '{}'\nprintf '{SCREEN_LINE}\\n'\nexec sleep 300\n", mark.display()));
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
    scrollback_file(&world.session_dir(id))
}

// ═════════════════════════ 시험 ═════════════════════════

#[tokio::test]
async fn 터미널을_닫으면_화면이_남고_다시_열면_재생_맨_앞에_구분_줄과_함께_온다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let file = file_of(&world, &id);
    assert!(!file.exists(), "열기 전에는 파일이 없다");

    let mut screen = Screen::watch(&engine, &id);
    let response = open(&engine, &id).await;
    assert_eq!((response.status(), body_text(&response)), (200, r#"{"ok":true}"#.to_owned()), "첫 열기");
    let first = screen.until(SCREEN_LINE, 1).await;
    assert!(!first.contains(SCROLLBACK_MARK), "처음 열 때는 지난 화면이 없다: {first:?}");
    // 바뀐 것은 30초마다 쓰므로 닫을 때 한 번 더 쓴다
    engine.app.terminals().close(&id);
    settle_stops().await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{SCREEN_LINE}\n"), "닫을 때 화면의 글이 파일로 남는다");
    assert_eq!(mode_of(&file), 0o600, "파일은 0600");
    assert_eq!(mode_of(file.parent().unwrap()), 0o700, "폴더는 0700");
    let names: Vec<String> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["screen.txt".to_owned()], "임시 파일이 남지 않는다");

    // 다시 열기: 열고 난 뒤 새로 붙는 구독자가 받는 재생의 맨 앞이 지난 화면과 구분 줄이다(닫기 전의 옛 출력은 열 때 비워진다)
    let response = open(&engine, &id).await;
    assert_eq!(response.status(), 200, "{}", body_text(&response));
    let mut again = Screen::watch(&engine, &id);
    let replayed = again.until(SCREEN_LINE, 2).await;
    let expected_head = format!("{SCREEN_LINE}\r\n{SCROLLBACK_MARK}\r\n");
    assert!(replayed.starts_with(&expected_head), "재생 맨 앞이 지난 화면과 구분 줄이어야 한다: {replayed:?}");
    assert!(replayed[expected_head.len()..].contains(SCREEN_LINE), "구분 줄 뒤에 이번 화면이 이어진다: {replayed:?}");

    // 닫고 바로 다시 열어도(마지막 저장이 끝나기를 기다린다) 이어진 기록이 남는다
    engine.app.terminals().close(&id);
    settle_stops().await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{SCREEN_LINE}\n{SCROLLBACK_MARK}\n{SCREEN_LINE}\n"), "이어진 기록");
}

#[tokio::test]
async fn 세션이_시크릿을_선언하면_화면을_쓰지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let mut screen = Screen::watch(&engine, &id);
    assert_eq!(open(&engine, &id).await.status(), 200);
    screen.until(SCREEN_LINE, 1).await;
    // 세션 중에 작업 폴더의 studio.yaml이 시크릿을 선언한다(#1879): 이 엔진은 그 값을 쥐지 않아 화면에서 가릴 수 없다
    write(&world.project_dir().join("studio.yaml"), &format!("{STUDIO_YAML}secrets:\n  API_KEY:\n    services: [app]\n"));
    engine.app.terminals().close(&id);
    settle_stops().await;
    assert!(!file_of(&world, &id).exists(), "시크릿을 선언한 세션은 화면 꼬리를 쓰지 않는다");
    assert!(!file_of(&world, &id).parent().unwrap().exists() || std::fs::read_dir(file_of(&world, &id).parent().unwrap()).unwrap().next().is_none(), "빈 폴더까지는 남아도 파일은 없다");
}

#[tokio::test]
async fn 세션을_지우면_화면_파일이_지워지고_링크_너머는_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let mut screen = Screen::watch(&engine, &id);
    assert_eq!(open(&engine, &id).await.status(), 200);
    screen.until(SCREEN_LINE, 1).await;
    engine.app.terminals().close(&id);
    settle_stops().await;
    let file = file_of(&world, &id);
    assert!(file.is_file(), "지우기 전에 파일이 있다");

    // 에이전트가 파일 자리를 링크로 바꿨다: 지우기는 링크도 그 너머도 따라가지 않는다(세션 폴더만 지워진다)
    let outside = world.root.join("outside.txt");
    write(&outside, "밖의 파일\n");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&outside, &file).unwrap();
    let removed = send(&engine, "POST", &format!("/api/sessions/{id}/delete"), Some("{}")).await;
    assert_eq!((removed.status(), body_text(&removed)), (200, r#"{"ok":true}"#.to_owned()), "세션 지우기");
    assert!(!world.session_dir(&id).exists(), "세션 폴더가 지워졌다");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "밖의 파일\n", "링크 너머의 파일은 그대로다");
}

#[tokio::test]
async fn 세션을_지우면_일반_파일인_화면_파일이_폴더보다_먼저_지워진다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = session(&world).await;
    let mut screen = Screen::watch(&engine, &id);
    assert_eq!(open(&engine, &id).await.status(), 200);
    screen.until(SCREEN_LINE, 1).await;
    engine.app.terminals().close(&id);
    settle_stops().await;
    let file = file_of(&world, &id);
    assert!(file.is_file());
    // 세션 폴더 지우기가 실패해도 화면 글이 남지 않는지는 지우기 순서로 본다: 지울 수 없는 폴더(쓰기 권한 없음)를 세션 폴더 안에 두어 폴더 지우기를 실패시킨다.
    // 화면 파일은 그 전에 지워져 있어야 한다
    let locked = world.session_dir(&id).join("locked");
    write(&locked.join("keep.txt"), "지워지지 않는 파일\n");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    let removed = send(&engine, "POST", &format!("/api/sessions/{id}/delete"), Some("{}")).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_ne!(removed.status(), 200, "폴더 지우기가 실패해야 이 시험이 순서를 본다: {}", body_text(&removed));
    assert!(!file.exists(), "폴더 지우기가 실패해도 화면 파일은 먼저 지워져 있다");
    assert!(locked.join("keep.txt").exists(), "시험의 전제: 폴더 지우기는 실패했다");
}
