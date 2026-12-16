//! 세션 터미널 라우트(T5, ADR-278, #1601)를 실제 소켓과 가짜 docker로 본다: `GET /api/sessions/:id/terminal`, `GET /api/terminals/stream`, `POST /api/sessions/:id/terminal`.
//! 세션은 `POST /api/sessions`로 만든다(ADR-263). 진짜 docker·모델·CLI·Node·진짜 PTY를 쓰지 않는다: `docker`는 `vectors/boot-fake-docker.sh`, 터미널 쪽은 가짜 PTY다. 모든 폴더는 임시 폴더다.
//!
//! Node와의 견줌: 거절 갈래의 상태·글자는 Node가 낸 기준 사진(`apps/studio/server/baseline/__baselines__/terminal-route-*.json`)을 `terminal-route-baseline.test.ts`가 두 대상에 견준다.
//! 여기는 그 사진이 못 보는 것(권한 순서의 짝, 직접 부른 접근 검사, 가짜 PTY로 입력·크기·닫기, 구독의 상한·정리, 종료 정리)을 본다. 기계에 달린 값은 기대값에 넣지 않는다.
//! 기다리는 곳에는 모두 상한이 있다. 순서는 sleep이 아니라 상태를 기다려 강제한다.
mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Uri};
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::{Access, EngineApp};
use jangseung_server::engine::terminal_core::{BoxFut, OpenOptions, PtyHandle, SizeRequest, TerminalBackend, TerminalTarget};
use jangseung_server::engine::terminal_gateway::{start_with_handlers, NoHandlers};
use base64::Engine as _;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{raw_request, RawResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECRET: &str = "0123456789abcdef0123456789abcdef-secret";
const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";

/// Node가 `desk-terminals-stream` 시나리오(열기·CLI 시작·CLI 끝)를 돌려 적어 둔 기준 사진. 앞의 세 조각(열린 적 없는 세션의 첫 조각 둘 + 모르는 id의 닫힘)이 이 조각의 몫이다
const DESK_STREAM_BASELINE: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/desk-terminals-stream.json");

const NOT_FOUND: &str = "세션을 찾을 수 없습니다";
const STOPPED_ARCHIVED: &str = "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다";
const STOPPED_LIVE: &str = "멈춘 세션에서는 터미널을 열 수 없습니다. 이어서 작업(Ctrl-b r)한 뒤 다시 여세요";
const NOT_OPEN: &str = "터미널이 열려 있지 않습니다";
const CLOSED_PERSONAL: &str = "세션 터미널은 개인 PC 모드에서만 씁니다(컨테이너 방식은 JANGSEUNG_EXPERIMENTAL=1도 필요합니다)";
const NOT_LOCAL: &str = "세션 터미널은 이 컴퓨터의 주소(127.0.0.1 · localhost)로 연 화면에서만 씁니다";
const NO_TOKEN: &str = "터미널은 `pnpm studio launch`가 연 창에서 씁니다. 다른 창이면 launch가 찍은 주소로 여세요";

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

    fn docker_calls(&self) -> usize {
        std::fs::read_to_string(self.bin.join("calls.log")).unwrap_or_default().lines().filter(|line| !line.is_empty()).count()
    }

    fn stored_path(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))
    }

    /// 세션 저장 폴더 전체의 파일 지문(터미널 요청이 디스크를 바꾸지 않았는지)
    fn sessions_tree(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
            let Ok(read) = std::fs::read_dir(dir) else { return };
            for entry in read {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                if relative.contains(".git/objects") || relative.contains(".git/index") || relative.ends_with(".lock") {
                    continue;
                }
                let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
                if kind.is_dir() {
                    walk(root, &path, out);
                } else if kind.is_file() {
                    out.push((relative, std::fs::read(&path).unwrap_or_default()));
                }
            }
        }
        walk(&self.sessions, &self.sessions, &mut out);
        out.sort();
        out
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
    start_with(world, extra_env, |app| app).await
}

async fn start_with(world: &World, extra_env: &[(&str, &str)], tweak: impl FnOnce(EngineApp) -> EngineApp) -> Engine {
    // 샌드박스 작업 폴더는 `os.tmpdir()`처럼 이 프로세스의 `TMPDIR` 아래에 만든다(시험은 한 번에 하나씩 돈다)
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options());
    let app = Arc::new(tweak(app));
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

/// 서버 방식(프록시 인증) 세계: 세션 터미널을 운영자가 켠 서버
const SERVER_TERMINAL: [(&str, &str); 6] = [
    ("JANGSEUNG_AUTH", "proxy"),
    ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET),
    ("JANGSEUNG_AUTH_ADMINS", "root"),
    ("JANGSEUNG_SERVER_TERMINAL", "1"),
    ("JANGSEUNG_TERMINAL", "container"),
    ("JANGSEUNG_EXPERIMENTAL", "1"),
];

fn as_user(user: &'static str) -> Vec<(&'static str, &'static str)> {
    vec![("x-b-studio-proxy-secret", SECRET), ("x-forwarded-user", user)]
}

async fn send(engine: &Engine, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> RawResponse {
    let host = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("host")).map_or("localhost:3000", |(_, value)| *value);
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
    for (name, value) in headers.iter().filter(|(name, _)| !name.eq_ignore_ascii_case("host")) {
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

fn json_of(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}

/// (상태, 글)
fn answer(response: &RawResponse) -> (u16, String) {
    (response.status(), json_of(response)["error"].as_str().unwrap_or_default().to_owned())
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
async fn make_session(world: &World, engine: &Engine, headers: &[(&str, &str)]) -> String {
    world.answers(&[("config.out", "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}")]);
    let made = send(engine, "POST", "/api/sessions", headers, Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", String::from_utf8_lossy(&made.body));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(&id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    world.reset_docker();
    id
}

async fn terminal(engine: &Engine, id: &str, headers: &[(&str, &str)], body: &str) -> RawResponse {
    send(engine, "POST", &format!("/api/sessions/{id}/terminal"), headers, Some(body)).await
}

// ───────────────────────── 구독(SSE) 손님 ─────────────────────────

/// SSE 통로를 열어 두고 받은 바이트를 모은다
struct Sse {
    got: Arc<Mutex<Vec<u8>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Sse {
    async fn open(engine: &Engine, path: &str, headers: &[(&str, &str)]) -> Sse {
        let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
        let mut head = format!("GET {path} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n", engine.token);
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).await.unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let sink = got.clone();
        let task = tokio::spawn(async move {
            let mut chunk = [0u8; 65536];
            loop {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => sink.lock().unwrap().extend_from_slice(&chunk[..n]),
                }
            }
        });
        Sse { got, task }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.got.lock().unwrap()).into_owned()
    }

    fn head(&self) -> String {
        self.text().split("\r\n\r\n").next().unwrap_or_default().to_owned()
    }

    /// 본문(머리 뒤)에서 `data: ` 줄을 JSON으로
    fn frames(&self) -> Vec<Value> {
        let text = self.text();
        let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
        body.lines().filter_map(|line| line.strip_prefix("data: ")).filter_map(|data| serde_json::from_str(data).ok()).collect()
    }

    fn pings(&self) -> usize {
        self.text().matches(": ping").count()
    }

}

impl Drop for Sse {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ───────────────────────── 거절 갈래 ─────────────────────────

#[tokio::test]
async fn 본문_검사는_zod와_같은_글로_400이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let before = world.sessions_tree();
    let bad = |message: &str| (400, format!("터미널 요청이 올바르지 않습니다: {message}"));
    let discriminator = "Invalid discriminator value. Expected 'open' | 'input' | 'resize' | 'close'";
    let table: Vec<(&str, (u16, String))> = vec![
        ("", bad("Invalid input: expected object, received undefined")),
        ("{", bad("Invalid input: expected object, received undefined")),
        ("null", bad("Invalid input: expected object, received null")),
        ("5", bad("Invalid input: expected object, received number")),
        ("\"x\"", bad("Invalid input: expected object, received string")),
        ("true", bad("Invalid input: expected object, received boolean")),
        ("[]", bad("Invalid input: expected object, received array")),
        ("{}", bad(discriminator)),
        (r#"{"action":1}"#, bad(discriminator)),
        (r#"{"action":"Open","cols":80,"rows":24}"#, bad(discriminator)),
        (r#"{"action":"open"}"#, bad("Invalid input: expected number, received undefined")),
        (r#"{"action":"open","cols":80}"#, bad("Invalid input: expected number, received undefined")),
        (r#"{"action":"open","cols":0,"rows":24}"#, bad("Too small: expected number to be >=1")),
        (r#"{"action":"open","cols":1001,"rows":24}"#, bad("Too big: expected number to be <=1000")),
        (r#"{"action":"open","cols":80.5,"rows":24}"#, bad("Invalid input: expected int, received number")),
        (r#"{"action":"open","cols":"80","rows":24}"#, bad("Invalid input: expected number, received string")),
        (r#"{"action":"open","cols":null,"rows":24}"#, bad("Invalid input: expected number, received null")),
        (r#"{"action":"open","cols":1e400,"rows":24}"#, bad("Invalid input: expected number, received number")),
        (r#"{"action":"open","cols":1e21,"rows":24}"#, bad("Too big: expected int to be <=9007199254740991")),
        (r#"{"action":"open","cols":-1e21,"rows":24}"#, bad("Too small: expected int to be >=-9007199254740991")),
        (r#"{"action":"resize","cols":80,"rows":"x"}"#, bad("Invalid input: expected number, received string")),
        (r#"{"action":"input"}"#, bad("Invalid input: expected string, received undefined")),
        (r#"{"action":"input","data":""}"#, bad("Too small: expected string to have >=1 characters")),
        (r#"{"action":"input","data":5}"#, bad("Invalid input: expected string, received number")),
    ];
    for (body, expected) in &table {
        assert_eq!(answer(&terminal(&engine, &id, &[], body).await), *expected, "{body}");
    }
    assert_eq!(world.sessions_tree(), before, "본문을 거절한 요청이 디스크를 바꿨다");
    assert_eq!(world.docker_calls(), 0);
}

#[tokio::test]
async fn 입력_상한은_글자_수는_400이고_utf8_바이트는_413이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    // 글자 수 262145: zod가 400
    let long = "a".repeat(262_145);
    let response = terminal(&engine, &id, &[], &json!({ "action": "input", "data": long }).to_string()).await;
    assert_eq!(answer(&response), (400, "터미널 요청이 올바르지 않습니다: Too big: expected string to have <=262144 characters".to_owned()));
    // 한글 100000자: 글자 수 100000(zod 통과), UTF-8 300000바이트(256KiB 초과): 413이고 터미널이 없어도 크기가 먼저다
    let wide = "가".repeat(100_000);
    let response = terminal(&engine, &id, &[], &json!({ "action": "input", "data": wide }).to_string()).await;
    assert_eq!(answer(&response), (413, "터미널 입력이 너무 깁니다".to_owned()));
    // 상한 안(256KiB 정확히)은 터미널이 없어서 409
    let exact = "a".repeat(262_144);
    let response = terminal(&engine, &id, &[], &json!({ "action": "input", "data": exact }).to_string()).await;
    assert_eq!(answer(&response), (409, NOT_OPEN.to_owned()));
}

#[tokio::test]
async fn 터미널이_없으면_입력은_409이고_크기와_닫기는_node처럼_조용히_200이다_열기는_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let before = world.sessions_tree();
    assert_eq!(answer(&terminal(&engine, &id, &[], r#"{"action":"input","data":"ls\n"}"#).await), (409, NOT_OPEN.to_owned()));
    for body in [r#"{"action":"resize","cols":120,"rows":40}"#, r#"{"action":"close"}"#, r#"{"action":"close","extra":1}"#] {
        let response = terminal(&engine, &id, &[], body).await;
        assert_eq!((response.status(), json_of(&response)), (200, json!({ "ok": true })), "{body}");
    }
    // 열기는 거절 갈래를 모두 지난 뒤 준비에서 501이다(이 세계에는 훅을 돌릴 node가 없다, H8c): 아무것도 만들지 않는다
    let response = terminal(&engine, &id, &[], r#"{"action":"open","cols":80,"rows":24}"#).await;
    let (status, message) = answer(&response);
    assert_eq!(status, 501, "{message}");
    assert!(message.contains("터미널"), "{message}");
    assert!(!message.contains(world.root.to_str().unwrap()), "응답에 서버 경로가 있다: {message}");
    assert_eq!(world.sessions_tree(), before);
    assert_eq!(world.docker_calls(), 0);
}

#[tokio::test]
async fn 거절은_접근_세션_본문_권한_순서다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let bad_body = "{";
    // 없는 세션은 본문이 틀려도 404(세션 확인이 본문 검사보다 앞이다)
    assert_eq!(answer(&terminal(&engine, "no-such", &[], bad_body).await), (404, NOT_FOUND.to_owned()));
    assert_eq!(answer(&send(&engine, "GET", "/api/sessions/no-such/terminal", &[], None).await), (404, NOT_FOUND.to_owned()));
    // 멈춘 세션은 409(본문이 틀려도)
    let stopped = send(&engine, "DELETE", &format!("/api/sessions/{id}"), &[], None).await;
    assert_eq!(stopped.status(), 200, "{}", String::from_utf8_lossy(&stopped.body));
    assert_eq!(answer(&terminal(&engine, &id, &[], bad_body).await), (409, STOPPED_LIVE.to_owned()));
    assert_eq!(answer(&send(&engine, "GET", &format!("/api/sessions/{id}/terminal"), &[], None).await), (409, STOPPED_LIVE.to_owned()));
    // close도 멈춘 세션은 거절한다(열 수 있는 세션인지가 먼저다)
    assert_eq!(answer(&terminal(&engine, &id, &[], r#"{"action":"close"}"#).await), (409, STOPPED_LIVE.to_owned()));
}

#[tokio::test]
async fn 보관_세션_이전_서버가_멈추고_남긴_세션은_409이고_구독은_닫힘_조각이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    assert_eq!(send(&engine, "DELETE", &format!("/api/sessions/{id}"), &[], None).await.status(), 200);
    // 주인이 이미 끝난 프로세스인 저장 파일로 새 서버를 띄운다(복구가 보관 세션으로 올린다)
    let mut stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(&id)).unwrap()).unwrap();
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    stored["owner"]["pid"] = json!(dead);
    std::fs::write(world.stored_path(&id), serde_json::to_vec(&stored).unwrap()).unwrap();
    let second = start(&world, &[]).await;
    assert_eq!(send(&second, "GET", &format!("/api/sessions/{id}"), &[], None).await.status(), 200, "복구된 세션이 보여야 한다");
    assert_eq!(answer(&terminal(&second, &id, &[], r#"{"action":"close"}"#).await), (409, STOPPED_ARCHIVED.to_owned()));
    assert_eq!(answer(&terminal(&second, &id, &[], "{").await), (409, STOPPED_ARCHIVED.to_owned()), "본문보다 세션 판정이 앞이다");
    assert_eq!(answer(&send(&second, "GET", &format!("/api/sessions/{id}/terminal"), &[], None).await), (409, STOPPED_ARCHIVED.to_owned()));
    let bundle = Sse::open(&second, &format!("/api/terminals/stream?ids={id}"), &[]).await;
    wait_until("닫힘 조각", || !bundle.frames().is_empty()).await;
    assert_eq!(bundle.frames(), vec![json!({ "id": id, "message": { "kind": "status", "state": "closed", "message": STOPPED_ARCHIVED } })]);
}

#[tokio::test]
async fn 터미널을_쓸_수_없는_서버는_세션이_없어도_403이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 방식 글자가 틀리면 닫는다(조용히 이 컴퓨터 방식으로 떨어지지 않는다)
    let engine = start(&world, &[("JANGSEUNG_TERMINAL", "kontainer"), ("JANGSEUNG_EXPERIMENTAL", "1")]).await;
    assert_eq!(answer(&terminal(&engine, "no-such", &[], r#"{"action":"close"}"#).await), (403, CLOSED_PERSONAL.to_owned()));
    assert_eq!(answer(&send(&engine, "GET", "/api/sessions/no-such/terminal", &[], None).await), (403, CLOSED_PERSONAL.to_owned()));
}

#[tokio::test]
async fn 이_컴퓨터의_주소가_아니면_403이고_본문도_세션도_보기_전이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 앞단이 받아 주는 다른 이름(JANGSEUNG_ALLOWED_HOSTS)이어도 터미널은 이 컴퓨터의 주소만
    let engine = start(&world, &[("JANGSEUNG_ALLOWED_HOSTS", "remote.test")]).await;
    let id = make_session(&world, &engine, &[]).await;
    let remote = [("host", "remote.test")];
    for body in [r#"{"action":"close"}"#, "{", r#"{"action":"open","cols":80,"rows":24}"#] {
        assert_eq!(answer(&terminal(&engine, &id, &remote, body).await), (403, NOT_LOCAL.to_owned()), "{body}");
        assert_eq!(answer(&terminal(&engine, "no-such", &remote, body).await), (403, NOT_LOCAL.to_owned()), "{body}");
    }
    assert_eq!(answer(&send(&engine, "GET", &format!("/api/sessions/{id}/terminal"), &remote, None).await), (403, NOT_LOCAL.to_owned()));
    assert_eq!(answer(&send(&engine, "GET", "/api/terminals/stream?ids=a", &remote, None).await), (403, NOT_LOCAL.to_owned()));
}

/// 앞단을 거치지 않고 엔진을 직접 부른다: 앞단의 로컬 토큰 판단이 이 엔진의 방어가 아니라는 것을 본다(Node도 터미널 통로에서 한 번 더 본다)
async fn call_directly(engine: &Engine, method: Method, path: &str, cookie: Option<&str>, body: &str) -> (u16, String) {
    let mut headers = HeaderMap::new();
    headers.insert(HeaderName::from_static("host"), HeaderValue::from_static("localhost:3000"));
    if let Some(cookie) = cookie {
        headers.insert(HeaderName::from_static("cookie"), HeaderValue::from_str(cookie).unwrap());
    }
    if !body.is_empty() {
        headers.insert(HeaderName::from_static("content-length"), HeaderValue::from_str(&body.len().to_string()).unwrap());
    }
    let uri: Uri = path.parse().unwrap();
    let response = engine.app.handle(Access::Allowed { user: "local".to_owned() }, &method, &uri, &headers, Body::from(body.to_owned())).await;
    let status = response.status().as_u16();
    // 흐르는 응답(구독)은 머리만 본다
    if status == 200 && response.headers().get("content-type").is_some_and(|value| value.to_str().unwrap_or_default().starts_with("text/event-stream")) {
        return (status, "<stream>".to_owned());
    }
    use http_body_util::BodyExt;
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json["error"].as_str().unwrap_or_default().to_owned())
}

#[tokio::test]
async fn 로컬_토큰_쿠키가_없거나_틀리면_엔진이_직접_403이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let path = format!("/api/sessions/{id}/terminal");
    let good = format!("b_studio_local={}", engine.token);
    for (name, cookie) in [("쿠키 없음", None), ("틀린 값", Some("b_studio_local=nope")), ("빈 값", Some("b_studio_local=")), ("이름이 다름", Some("other=x")), ("앞부분만", Some(&good[..good.len() - 1]))] {
        assert_eq!(call_directly(&engine, Method::POST, &path, cookie, r#"{"action":"close"}"#).await, (403, NO_TOKEN.to_owned()), "POST {name}");
        assert_eq!(call_directly(&engine, Method::GET, &path, cookie, "").await, (403, NO_TOKEN.to_owned()), "GET {name}");
        assert_eq!(call_directly(&engine, Method::GET, "/api/terminals/stream?ids=a", cookie, "").await, (403, NO_TOKEN.to_owned()), "stream {name}");
    }
    // 맞는 값은 지난다
    assert_eq!(call_directly(&engine, Method::POST, &path, Some(&good), r#"{"action":"close"}"#).await.0, 200);
    // 토큰 파일을 읽지 못하면(지우면) 통과가 아니라 거절이다
    std::fs::remove_file(world.root.join("local-token/token")).unwrap();
    assert_eq!(call_directly(&engine, Method::POST, &path, Some(&good), r#"{"action":"close"}"#).await, (403, NO_TOKEN.to_owned()), "토큰 파일이 없다");
}

// ───────────────────────── 소유자 ─────────────────────────

#[tokio::test]
async fn 서버_방식에서_열기_입력_크기는_만든_사람만이고_닫기만_관리자도_한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &SERVER_TERMINAL).await;
    let id = make_session(&world, &engine, &as_user("dev")).await;
    let open = r#"{"action":"open","cols":80,"rows":24}"#;
    let input = r#"{"action":"input","data":"ls\n"}"#;
    let resize = r#"{"action":"resize","cols":80,"rows":24}"#;
    let close = r#"{"action":"close"}"#;

    // 남(관리자 아님): 세션을 바꿀 권한이 없다(authorizeSession) — 본문을 보기 전이다
    let eve = as_user("eve");
    for body in [open, input, resize, close, "{"] {
        assert_eq!(answer(&terminal(&engine, &id, &eve, body).await), (403, "이 세션은 dev님이 만들었습니다. 만든 사람이나 관리자만 바꿀 수 있습니다".to_owned()), "eve {body}");
    }
    assert_eq!(answer(&send(&engine, "GET", &format!("/api/sessions/{id}/terminal"), &eve, None).await).0, 403);

    // 관리자: 닫기만 되고 나머지는 만든 사람 검사에 막힌다(본문이 틀리면 400이 먼저다)
    let root = as_user("root");
    let only_owner = (403, "이 세션의 터미널은 dev님만 움직일 수 있습니다. 관리자는 보고 닫을 수만 있습니다".to_owned());
    for body in [open, input, resize] {
        assert_eq!(answer(&terminal(&engine, &id, &root, body).await), only_owner, "root {body}");
    }
    assert_eq!(answer(&terminal(&engine, &id, &root, "{").await).0, 400);
    assert_eq!(answer(&terminal(&engine, &id, &root, r#"{"action":"nope"}"#).await).0, 400);
    assert_eq!(terminal(&engine, &id, &root, close).await.status(), 200);

    // 만든 사람: 입력은 터미널이 없어 409, 열기는 501
    let dev = as_user("dev");
    assert_eq!(answer(&terminal(&engine, &id, &dev, input).await), (409, NOT_OPEN.to_owned()));
    assert_eq!(terminal(&engine, &id, &dev, open).await.status(), 501);
    assert_eq!(terminal(&engine, &id, &dev, close).await.status(), 200);
}

// ───────────────────────── 구독 ─────────────────────────

#[tokio::test]
async fn 묶음_통로는_모르는_id를_닫힘으로_알리고_머리와_모양이_node와_같다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start_with(&world, &[], |app| app.with_ping_every(Duration::from_millis(40))).await;
    let id = make_session(&world, &engine, &[]).await;
    let stream = Sse::open(&engine, &format!("/api/terminals/stream?ids={id},no-such-session"), &[]).await;
    wait_until("두 id의 첫 조각", || stream.frames().len() >= 3).await;
    let head = stream.head().to_ascii_lowercase();
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert!(head.contains("content-type: text/event-stream; charset=utf-8"), "{head}");
    assert!(head.contains("cache-control: no-cache, no-transform"), "{head}");
    assert!(head.contains("x-accel-buffering: no"), "{head}");
    // 세션의 첫 조각은 재생(없음) → 상태 → CLI, 모르는 id는 닫힘과 까닭
    assert_eq!(
        stream.frames(),
        vec![
            json!({ "id": id, "message": { "kind": "status", "state": "closed" } }),
            json!({ "id": id, "message": { "kind": "cli", "alive": false } }),
            json!({ "id": "no-such-session", "message": { "kind": "status", "state": "closed", "message": NOT_FOUND } }),
        ]
    );
    // 키 순서까지 Node의 JSON.stringify와 같은 글자
    assert!(stream.text().contains(&format!("data: {{\"id\":\"{id}\",\"message\":{{\"kind\":\"status\",\"state\":\"closed\"}}}}\n\n")), "{}", stream.text());
    wait_until("15초 ping을 줄인 간격으로", || stream.pings() >= 2).await;
}

#[tokio::test]
async fn 묶음_통로의_첫_세_조각은_desk_terminals_stream_기준_사진과_같다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let photo: Value = serde_json::from_str(DESK_STREAM_BASELINE).unwrap();
    let observed = photo["http"].as_array().unwrap().iter().find(|exchange| exchange["path"] == "terminals-stream").expect("기준 사진의 상태 조각")["body"].as_array().unwrap().clone();
    // 기준 사진은 `ids=<세션>,no-such-session`으로 연 통로의 조각이다: 세션 id만 자리표시자다
    let expected: Vec<Value> = observed[..3].iter().map(|frame| serde_json::from_str(&frame.to_string().replace("<sid>", &id)).unwrap()).collect();
    let stream = Sse::open(&engine, &format!("/api/terminals/stream?ids={id},no-such-session"), &[]).await;
    wait_until("세 조각", || stream.frames().len() >= 3).await;
    assert_eq!(stream.frames(), expected);
}

#[tokio::test]
async fn 묶음_통로는_id를_넷까지_받고_빈_값과_중복을_거른다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let stream = Sse::open(&engine, "/api/terminals/stream?ids=a,,b,%20a%20,c,d,e", &[]).await;
    wait_until("네 id의 첫 조각", || stream.frames().len() >= 4).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let ids: Vec<String> = stream.frames().iter().map(|frame| frame["id"].as_str().unwrap().to_owned()).collect();
    assert_eq!(ids, ["a", "b", "c", "d"]);
    let none = Sse::open(&engine, "/api/terminals/stream", &[]).await;
    wait_until("머리", || none.head().starts_with("HTTP/1.1 200")).await;
    assert!(none.frames().is_empty());
}

#[tokio::test]
async fn 한_세션_통로는_메시지를_id_없이_싣고_멈춘_세션은_연결을_열지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let stream = Sse::open(&engine, &format!("/api/sessions/{id}/terminal"), &[]).await;
    wait_until("첫 조각", || stream.frames().len() >= 2).await;
    assert_eq!(stream.frames(), vec![json!({ "kind": "status", "state": "closed" }), json!({ "kind": "cli", "alive": false })]);
    assert!(stream.text().contains("data: {\"kind\":\"status\",\"state\":\"closed\"}\n\n"), "{}", stream.text());
    // 멈춘 세션: 묶음 통로는 그 id만 닫힘과 까닭으로 알린다
    assert_eq!(send(&engine, "DELETE", &format!("/api/sessions/{id}"), &[], None).await.status(), 200);
    let bundle = Sse::open(&engine, &format!("/api/terminals/stream?ids={id}"), &[]).await;
    wait_until("닫힘 조각", || !bundle.frames().is_empty()).await;
    assert_eq!(bundle.frames(), vec![json!({ "id": id, "message": { "kind": "status", "state": "closed", "message": STOPPED_LIVE } })]);
}

#[tokio::test]
async fn 쓸_수_없는_서버의_묶음_통로는_그_id만_닫힘으로_알린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_TERMINAL", "kontainer")]).await;
    // Node: 접근 검사(주소·토큰·사용자)는 통로 앞에서 하고, id마다의 "쓸 수 없는 서버"(`sessionTerminalTarget`이 던진다)는 그 id의 닫힘 조각이다
    let stream = Sse::open(&engine, "/api/terminals/stream?ids=a", &[]).await;
    wait_until("닫힘 조각", || !stream.frames().is_empty()).await;
    assert_eq!(stream.frames(), vec![json!({ "id": "a", "message": { "kind": "status", "state": "closed", "message": CLOSED_PERSONAL } })]);
}

// ───────────────────────── 가짜 PTY로 입력·크기·닫기·구독 ─────────────────────────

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

/// 진짜 PTY 없이 열리는 터미널. 시험이 `emit`으로 출력을 흘린다
struct Fake {
    log: Log,
    on_data: Mutex<Option<Arc<dyn Fn(Vec<u8>) + Send + Sync>>>,
}

impl Fake {
    fn new() -> Arc<Fake> {
        Arc::new(Fake { log: Arc::new(Mutex::new(Vec::new())), on_data: Mutex::new(None) })
    }
    fn emit(&self, bytes: &[u8]) {
        let on_data = self.on_data.lock().unwrap().clone().expect("터미널을 먼저 연다");
        on_data(bytes.to_vec());
    }
    fn calls(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl TerminalBackend for Fake {
    fn prepare<'a>(&'a self, target: &'a TerminalTarget, _gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async move { Ok(format!("{}-place", target.sandbox_id)) })
    }
    fn open<'a>(&'a self, _place: &'a str, options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        Box::pin(async move {
            *self.on_data.lock().unwrap() = Some(options.on_data.clone());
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

/// 코어에 가짜 터미널을 연다(이 라우트가 연 것이 아니다: 열기의 성공 길은 이 조각에 없다)
async fn open_fake(engine: &Engine, id: &str) -> Arc<Fake> {
    let fake = Fake::new();
    let target = Arc::new(TerminalTarget { sandbox_id: "sb".to_owned(), root: "/work".to_owned(), ..Default::default() });
    engine.app.terminals().open(id, target, SizeRequest { cols: Some(80.0), rows: Some(24.0) }, fake.clone(), None).await.unwrap();
    fake
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[tokio::test]
async fn 열린_터미널에_입력과_크기와_닫기가_가고_구독자가_이어_받는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let fake = open_fake(&engine, &id).await;
    fake.emit(b"hello\r\n");

    let single = Sse::open(&engine, &format!("/api/sessions/{id}/terminal"), &[]).await;
    let bundle = Sse::open(&engine, &format!("/api/terminals/stream?ids={id}"), &[]).await;
    wait_until("두 구독의 첫 조각", || single.frames().len() >= 3 && bundle.frames().len() >= 3).await;
    // 재생 → 상태(크기 포함) → CLI 순서
    let expected = vec![json!({ "kind": "data", "data": b64(b"hello\r\n") }), json!({ "kind": "status", "state": "open", "size": { "cols": 80, "rows": 24 } }), json!({ "kind": "cli", "alive": false })];
    assert_eq!(single.frames(), expected);
    assert_eq!(bundle.frames(), expected.iter().map(|message| json!({ "id": id, "message": message })).collect::<Vec<_>>());
    // 새 출력은 두 구독자에게 모두 간다
    fake.emit(&[0x1b, b'[', b'3', b'1', b'm', 0xff]);
    wait_until("새 출력", || single.frames().len() >= 4 && bundle.frames().len() >= 4).await;
    assert_eq!(single.frames()[3], json!({ "kind": "data", "data": b64(&[0x1b, b'[', b'3', b'1', b'm', 0xff]) }));

    // 입력: 글자 그대로(UTF-8) PTY에 간다
    let response = terminal(&engine, &id, &[], &json!({ "action": "input", "data": "한글 ls\n" }).to_string()).await;
    assert_eq!((response.status(), json_of(&response)), (200, json!({ "ok": true })));
    // 크기: 요청은 1..1000이고 PTY에는 20..400·5..200으로 자른 값이 간다
    for (body, size) in [
        (r#"{"action":"resize","cols":1000,"rows":1000}"#, "400x200"),
        (r#"{"action":"resize","cols":1,"rows":1}"#, "20x5"),
        (r#"{"action":"resize","cols":132,"rows":43}"#, "132x43"),
    ] {
        assert_eq!(terminal(&engine, &id, &[], body).await.status(), 200, "{body}");
        assert_eq!(fake.calls().last().unwrap(), &format!("resize:{size}"), "{body}");
    }
    assert_eq!(&fake.calls()[..1], ["write:한글 ls\n"]);
    // 상한을 넘는 입력은 413이고 PTY에 쓰지 않는다
    let before = fake.calls().len();
    let wide = "가".repeat(100_000);
    assert_eq!(answer(&terminal(&engine, &id, &[], &json!({ "action": "input", "data": wide }).to_string()).await), (413, "터미널 입력이 너무 깁니다".to_owned()));
    assert_eq!(fake.calls().len(), before);
    // 이 세계에는 훅을 돌릴 node가 없어 열기 요청은 이미 열려 있어도 준비에서 501이다(H8c): 크기도 바꾸지 않는다
    assert_eq!(terminal(&engine, &id, &[], r#"{"action":"open","cols":50,"rows":20}"#).await.status(), 501);
    assert_eq!(fake.calls().len(), before);

    // 닫기: PTY를 닫고 구독자는 닫힘을 받는다(터미널이 없어진 뒤 입력은 409)
    assert_eq!(terminal(&engine, &id, &[], r#"{"action":"close"}"#).await.status(), 200);
    wait_until("닫힘 조각", || single.frames().last().is_some_and(|frame| frame == &json!({ "kind": "status", "state": "closed" }))).await;
    assert_eq!(fake.calls().iter().filter(|call| *call == "close").count(), 1);
    assert_eq!(answer(&terminal(&engine, &id, &[], r#"{"action":"input","data":"x"}"#).await), (409, NOT_OPEN.to_owned()));
}

#[tokio::test]
async fn 소유자가_아닌_사람의_입력은_가짜_터미널에도_닿지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &SERVER_TERMINAL).await;
    let id = make_session(&world, &engine, &as_user("dev")).await;
    let fake = open_fake(&engine, &id).await;
    for (who, body) in [("root", r#"{"action":"input","data":"rm -rf\n"}"#), ("root", r#"{"action":"resize","cols":30,"rows":10}"#), ("eve", r#"{"action":"input","data":"x"}"#), ("eve", r#"{"action":"close"}"#)] {
        assert_eq!(terminal(&engine, &id, &as_user(who), body).await.status(), 403, "{who} {body}");
    }
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    // 관리자는 닫을 수 있다
    assert_eq!(terminal(&engine, &id, &as_user("root"), r#"{"action":"close"}"#).await.status(), 200);
    assert_eq!(fake.calls(), ["close"]);
}

/// 엔진을 거치지 않고 응답 본문을 직접 읽는다(소켓·커널 버퍼 없이 대기열이 차는 순서를 정한다)
async fn handle_direct(engine: &Engine, method: Method, path: &str, token: &str) -> axum::response::Response {
    let mut headers = HeaderMap::new();
    headers.insert(HeaderName::from_static("host"), HeaderValue::from_static("localhost:3000"));
    headers.insert(HeaderName::from_static("cookie"), HeaderValue::from_str(&format!("b_studio_local={token}")).unwrap());
    let uri: Uri = path.parse().unwrap();
    engine.app.handle(Access::Allowed { user: "local".to_owned() }, &method, &uri, &headers, Body::empty()).await
}

async fn next_text(body: &mut Body) -> Option<String> {
    use http_body_util::BodyExt;
    let frame = tokio::time::timeout(Duration::from_secs(5), body.frame()).await.expect("조각이 오지 않았다")?.unwrap();
    frame.into_data().ok().map(|data| String::from_utf8_lossy(&data).into_owned())
}

#[tokio::test]
async fn 느린_구독자는_상한에서_그_연결만_끊기고_다른_구독자와_터미널은_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start_with(&world, &[], |app| app.with_terminal_queue(5)).await;
    let id = make_session(&world, &engine, &[]).await;
    let fake = open_fake(&engine, &id).await;
    let path = format!("/api/sessions/{id}/terminal");
    // 느린 쪽: 본문을 읽지 않는다. 빠른 쪽: 읽는다
    let slow = handle_direct(&engine, Method::GET, &path, &engine.token).await;
    let fast = handle_direct(&engine, Method::GET, &path, &engine.token).await;
    assert_eq!((slow.status().as_u16(), fast.status().as_u16()), (200, 200));
    let (mut slow_body, mut fast_body) = (slow.into_body(), fast.into_body());
    // 첫 조각들(상태·CLI 둘, 재생은 비어 있어 둘)은 상한 안이다. 빠른 쪽은 계속 읽는다
    let mut seen_fast = Vec::new();
    for _ in 0..2 {
        seen_fast.push(next_text(&mut fast_body).await.unwrap());
    }
    // 느린 쪽이 읽지 않는 동안 출력이 쏟아진다: 대기열 5조각(첫 둘 + 셋)을 넘는다
    for n in 0..20u8 {
        fake.emit(&[b'a' + n]);
        if let Some(text) = next_text(&mut fast_body).await {
            seen_fast.push(text);
        }
    }
    assert_eq!(seen_fast.len(), 22, "빠른 구독자는 하나도 잃지 않는다");
    assert!(seen_fast[21].contains(&b64(b"t")), "{}", seen_fast[21]);
    // 느린 쪽: 쌓인 조각(상한 5)은 다 받고 그 뒤에 연결이 끝난다(없는 조각을 지어내지 않는다)
    let mut got = Vec::new();
    while let Some(text) = next_text(&mut slow_body).await {
        got.push(text);
    }
    assert_eq!(got.len(), 5, "{got:?}");
    assert!(got[0].contains("\"status\"") && got[1].contains("\"cli\""), "{got:?}");
    assert!(got[2].contains(&b64(b"a")) && got[4].contains(&b64(b"c")), "{got:?}");
    // 터미널은 그대로 살아 있고 입력이 간다. 끊긴 구독자의 콜백은 치워져 더 쌓이지 않는다
    assert!(engine.app.terminals().presence(&id).is_some());
    assert_eq!(terminal(&engine, &id, &[], r#"{"action":"input","data":"ok"}"#).await.status(), 200);
    assert_eq!(fake.calls(), ["write:ok"]);
    // 다시 붙으면 재생 버퍼(지금까지의 출력)를 받는다
    let again = handle_direct(&engine, Method::GET, &path, &engine.token).await;
    let mut again_body = again.into_body();
    let first = next_text(&mut again_body).await.unwrap();
    assert!(first.contains(&b64(b"abcdefghijklmnopqrst")), "{first}");
}

#[tokio::test]
async fn 연결이_끊기면_구독이_정리되고_빈_자리는_표에서_사라진다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    assert!(engine.app.terminals().presence(&id).is_none());
    {
        let stream = Sse::open(&engine, &format!("/api/sessions/{id}/terminal"), &[]).await;
        let bundle = Sse::open(&engine, &format!("/api/terminals/stream?ids={id}"), &[]).await;
        wait_until("구독", || stream.frames().len() >= 2 && bundle.frames().len() >= 2 && engine.app.terminals().presence(&id).is_some()).await;
    }
    // 손님이 끊으면(소켓이 닫힘) 서버가 본문을 버리고 구독을 푼다. 열린 터미널이 없으니 칸도 표에서 사라진다
    wait_until("구독 정리", || engine.app.terminals().presence(&id).is_none()).await;
    // 응답을 받기 전에 끊어도(본문이 한 번도 읽히지 않은 채 버려져도) 정리된다
    let response = handle_direct(&engine, Method::GET, &format!("/api/sessions/{id}/terminal"), &engine.token).await;
    assert!(engine.app.terminals().presence(&id).is_some());
    drop(response);
    assert!(engine.app.terminals().presence(&id).is_none(), "본문을 버리면 곧바로 풀린다");
}

#[tokio::test]
async fn 구독이_ping을_보내고_끊긴_뒤에는_ping도_멈춘다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start_with(&world, &[], |app| app.with_ping_every(Duration::from_millis(30))).await;
    let id = make_session(&world, &engine, &[]).await;
    let response = handle_direct(&engine, Method::GET, &format!("/api/sessions/{id}/terminal"), &engine.token).await;
    let mut body = response.into_body();
    let mut texts = Vec::new();
    while texts.len() < 4 {
        texts.push(next_text(&mut body).await.unwrap());
    }
    assert!(texts[0].starts_with("data: ") && texts[1].starts_with("data: "));
    assert!(texts[2..].iter().all(|text| text == ": ping\n\n"), "{texts:?}");
}

#[tokio::test]
async fn 서버가_끝나면_열린_터미널을_닫고_관문을_모두_닫고_이_뒤의_열기와_관문은_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    // 세션과 이어지지 않은 칸의 터미널: 세션을 멈추면 그 세션의 터미널은 멈추기가 닫는다(ADR-279). 종료 정리는 표에 세션이 없어도 남은 터미널을 닫아야 한다
    let fake = open_fake(&engine, "orphan").await;
    let started = engine.app.gateways().ensure("s1", start_with_handlers(|| Arc::new(NoHandlers), "127.0.0.1".to_owned())).await.unwrap();
    let port: u16 = started.hook_url.rsplit(':').next().unwrap().parse().unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_ok());
    assert!(fake.calls().is_empty());
    // 세션을 멈춘 뒤에도(표에 살아 있는 세션이 없어도) 종료 정리는 터미널을 닫는다
    assert_eq!(send(&engine, "DELETE", &format!("/api/sessions/{id}"), &[], None).await.status(), 200);
    engine.app.shutdown();
    assert_eq!(fake.calls(), ["close"], "열린 PTY를 닫지 않았다");
    assert_eq!(engine.app.close_gateways().await, 1);
    assert!(engine.app.gateways().is_empty());
    wait_until("관문 포트가 닫힘", || std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(200)).is_err()).await;
    // 이 뒤의 시작은 거절이다
    assert!(engine.app.gateways().ensure("s2", start_with_handlers(|| Arc::new(NoHandlers), "127.0.0.1".to_owned())).await.is_err());
    // 두 번 불러도 안전하다
    engine.app.shutdown();
    assert_eq!(fake.calls(), ["close"]);
    assert_eq!(engine.app.close_gateways().await, 0);
}

#[tokio::test]
async fn 서버가_끝나도_세션이_하나도_없으면_터미널_정리는_그래도_한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    // 표를 한 번도 읽지 않은 서버(복구 전)에서도 코어의 터미널은 닫는다
    let fake = open_fake(&engine, "orphan").await;
    engine.app.shutdown();
    assert_eq!(fake.calls(), ["close"]);
}

// ───────────────────────── 실행 취소 라우트의 권한(#1843, ADR-344) ─────────────────────────

const NO_RUN_TO_CANCEL: &str = "취소할 수 있는 요청이 없습니다. 이미 끝났거나 결과를 저장하는 중입니다";

async fn cancel_as(engine: &Engine, id: &str, headers: &[(&str, &str)]) -> RawResponse {
    send(engine, "POST", &format!("/api/sessions/{id}/runs/r1/cancel"), headers, None).await
}

/// `authorizeSessionTerminalDriver`: 서버 방식에서 세션 터미널을 쓸 수 있으면 만든 사람만(관리자도 안 된다). 남은 세션을 바꿀 권한부터 막힌다
#[tokio::test]
async fn 서버_방식의_취소는_만든_사람만이고_관리자도_막힌다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &SERVER_TERMINAL).await;
    let id = make_session(&world, &engine, &as_user("dev")).await;

    assert_eq!(answer(&cancel_as(&engine, &id, &as_user("eve")).await), (403, "이 세션은 dev님이 만들었습니다. 만든 사람이나 관리자만 바꿀 수 있습니다".to_owned()));
    assert_eq!(answer(&cancel_as(&engine, &id, &as_user("root")).await), (403, "이 세션의 터미널은 dev님만 움직일 수 있습니다. 관리자는 보고 닫을 수만 있습니다".to_owned()));
    // 만든 사람은 권한을 지나 코어의 판정(열린 실행 없음)까지 간다
    assert_eq!(answer(&cancel_as(&engine, &id, &as_user("dev")).await), (409, NO_RUN_TO_CANCEL.to_owned()));
    // 없는 세션: 만든 사람 검사가 404로 알린다
    assert_eq!(answer(&cancel_as(&engine, "no-such-session", &as_user("dev")).await), (404, NOT_FOUND.to_owned()));
    // 로그인하지 않은 요청은 앞단이 막는다
    assert_eq!(cancel_as(&engine, &id, &[]).await.status(), 401);
}

/// 세션 터미널을 쓸 수 없는 서버 방식에서는 `authorizeSession`과 같다: 관리자도 지난다
#[tokio::test]
async fn 터미널을_쓸_수_없는_서버의_취소는_관리자도_지난다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET), ("JANGSEUNG_AUTH_ADMINS", "root")]).await;
    let id = make_session(&world, &engine, &as_user("dev")).await;

    assert_eq!(answer(&cancel_as(&engine, &id, &as_user("eve")).await).0, 403);
    assert_eq!(answer(&cancel_as(&engine, &id, &as_user("root")).await), (409, NO_RUN_TO_CANCEL.to_owned()));
    assert_eq!(answer(&cancel_as(&engine, "no-such-session", &as_user("root")).await), (404, NOT_FOUND.to_owned()));
}
