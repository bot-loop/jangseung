//! 세션이 만든 샌드박스를 켜는 흐름(`EngineApp::ensure_booted`, ⑤e-2, ADR-265, #1547)을 가짜 docker로 본다. **어떤 라우트에도 이어져 있지 않다**: 시험이 `ensure_booted`를 직접 부른다.
//! 세션은 `POST /api/sessions`로 만든다(ADR-263). 진짜 docker·모델·CLI·Node를 쓰지 않는다: `docker`는 `vectors/boot-fake-docker.sh`(ADR-264와 같은 가짜), `claude`는 가짜 스크립트다.
//! 모든 폴더(홈·세션 저장소·프로젝트·임시 폴더)는 임시 폴더다. 프로세스 환경(`TMPDIR`)을 바꾸므로 시험은 한 번에 하나씩 돈다(`SERIAL`).
//!
//! Node와 같은 모양인지는 기준 사진 `apps/studio/server/baseline/__baselines__/desk-boot.json`을 **읽어서** 견준다: 성공 길의 이벤트 열(notice → status starting → service starting·probing·ready
//! → boot_network → status ready), 켠 뒤 스냅샷의 `status`·`services`·`bootNetwork`, 저장 파일의 history·스냅샷 일부. 정규화한 값: 이벤트의 `at`(→ `<at>`), 미리보기 주소의 포트(→ `<port>`).
//! 기계에 달린 값(임시 경로·포트·시각·샌드박스 id)은 기대값에 넣지 않는다.
mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::boot_run::{BootRunError, FinishPause};
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{raw_request, RawResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
/// Node가 같은 시나리오(`desk-boot`)를 돌려 적어 둔 기준 사진
const BASELINE: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/desk-boot.json");

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
/// 준비 시간 초과를 보는 시험용(1초)
const STUDIO_YAML_FAST_TIMEOUT: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 1 }\n";
/// 켜기 전 거름에 걸리는 프로젝트(databases 선언)
const STUDIO_YAML_DATABASES: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\ndatabases:\n  db: { engine: postgres, database: app, user: app }\n";
const COMPOSE_DATABASES: &str = "services:\n  app:\n    image: busybox:1.37\n  db:\n    image: postgres:17-alpine\n";

const INSPECT: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";
const INSPECT_PRIVILEGED: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0,\"Privileged\":true},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";

fn config_answer(with_db: bool) -> String {
    if with_db { "{\"name\":\"x\",\"services\":{\"app\":{},\"db\":{}}}".to_owned() } else { "{\"name\":\"x\",\"services\":{\"app\":{}}}".to_owned() }
}

/// 성공하는 가짜 docker의 답(서비스 하나 `app`, 부팅 네트워크는 수신 1000·송신 2000)
fn success_answers() -> Vec<(String, String)> {
    let pairs: [(&str, &str); 8] = [
        ("config.out", "{\"name\":\"x\",\"services\":{\"app\":{}}}"),
        ("list.out", "c1\nc2\n"),
        ("inspect.out", INSPECT),
        ("statslist.out", "c1\nc2\n"),
        ("stats.out", "{\"Name\":\"c1\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"1kB / 2kB\"}\n{\"Name\":\"c2\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"2.5kB / 3kB\"}\n"),
        ("state.app.out", "{\"Service\":\"app\",\"State\":\"running\"}\n"),
        ("port.20000.out", "0.0.0.0:@HTTP@\n"),
        ("exec.app.out", "20 500 sleep 100\n3 40 sh\n"),
    ];
    pairs.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())).collect()
}

fn with(mut answers: Vec<(String, String)>, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    for (name, text) in extra {
        answers.retain(|(existing, _)| existing != name);
        answers.push(((*name).to_owned(), (*text).to_owned()));
    }
    answers
}

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    bin: PathBuf,
    http_port: u16,
    http_status: Arc<AtomicU16>,
}

impl World {
    async fn new(studio_yaml: &str, compose_yaml: &str) -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docker = bin.join("docker");
        common::write_executable(&docker, FAKE_DOCKER);
        // 방금 쓴 스크립트를 실행하면 다른 스레드가 띄운 자식이 쓰기 fd를 쥔 채일 때 ETXTBSY가 날 수 있다. 실행될 때까지 기다린 뒤 흔적을 지운다
        for _ in 0..500 {
            match std::process::Command::new(&docker).arg("__probe__").env_clear().output() {
                Err(error) if error.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                Err(error) => panic!("가짜 docker를 실행하지 못했습니다: {error}"),
                Ok(_) => break,
            }
        }
        let claude = bin.join("claude");
        common::write_executable(&claude, "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = listener.local_addr().unwrap().port();
        let http_status = Arc::new(AtomicU16::new(200));
        let status = http_status.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let status = status.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buffer = [0u8; 1024];
                    let _ = stream.read(&mut buffer).await;
                    let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").as_bytes()).await;
                });
            }
        });
        let world = World { _temp: temp, root, sessions, home, projects, bin, http_port, http_status };
        let dir = world.projects.join("demo");
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), studio_yaml).unwrap();
        std::fs::write(dir.join("compose.yaml"), compose_yaml).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        world.reset_docker();
        world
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
        ]
    }

    /// 자식 프로세스가 보는 프로세스 환경. **안전장치**: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다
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

    /// 호출 기록·번호표·멈춘 호출의 흔적을 지운다(답은 그대로)
    fn reset_docker(&self) {
        let _ = std::fs::remove_file(self.bin.join("calls.log"));
        let _ = std::fs::remove_file(self.bin.join("hang.pid"));
        for entry in std::fs::read_dir(&self.bin).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("n.") {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(self.bin.join("http.port"), self.http_port.to_string()).unwrap();
    }

    /// 답 파일을 모두 새로 쓴다
    fn answers(&self, answers: &[(String, String)]) {
        let dir = self.bin.join("ans");
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, text) in answers {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    /// 지금까지의 docker 호출(인자 배열)
    fn calls(&self) -> Vec<Vec<String>> {
        let text = std::fs::read_to_string(self.bin.join("calls.log")).unwrap_or_default();
        text.lines()
            .filter(|line| !line.is_empty())
            .map(|line| {
                let (args, _) = line.split_once('\x1d').unwrap_or((line, ""));
                let mut items: Vec<String> = args.split('\x1f').map(|item| item.replace('\x1e', "\n")).collect();
                items.pop();
                items
            })
            .collect()
    }

    /// 인자에 `word`가 낱말로 든 호출의 수(`build`·`up`·`down` 같은 하위 명령)
    fn count(&self, word: &str) -> usize {
        self.calls().iter().filter(|args| args.iter().any(|arg| arg == word)).count()
    }

    fn stored_path(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))
    }

    fn stored(&self, id: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.stored_path(id)).unwrap()).unwrap()
    }

    /// 멈춘 가짜 docker 호출(`hang`)의 자식을 정리한다(이 시험이 띄운 것만, PID로)
    fn kill_hung(&self) {
        if let Ok(pid) = std::fs::read_to_string(self.bin.join("hang.pid")) {
            let _ = std::process::Command::new("kill").arg(pid.trim()).status();
        }
    }

    fn session_dir_count(&self) -> usize {
        std::fs::read_dir(&self.sessions).unwrap().count()
    }
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

/// 켜기의 간격을 줄인 시험용 옵션
fn fast_options() -> BootOptions {
    BootOptions { dependency_poll_ms: 20, readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() }, ..BootOptions::default() }
}

async fn start(world: &World, boot_panic: bool) -> Engine {
    start_with(world, boot_panic, false, None).await
}

async fn start_with(world: &World, boot_panic: bool, probe_panic: bool, pause: Option<Arc<FinishPause>>) -> Engine {
    // 샌드박스 작업 폴더는 `os.tmpdir()`처럼 이 프로세스의 `TMPDIR` 아래에 만든다(시험은 한 번에 하나씩 돈다)
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env();
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let mut app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options());
    if boot_panic {
        app = app.with_boot_panic();
    }
    if probe_panic {
        app = app.with_boot_panic_in_probe();
    }
    if let Some(pause) = pause {
        app = app.with_finish_pause(pause);
    }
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

async fn snapshot(engine: &Engine, id: &str) -> Value {
    let response = send(engine, "GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    json_of(&response)
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..800 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

/// 만든 세션 하나
struct Session {
    id: String,
    sandbox: String,
}

/// 세션을 만들고(만들 때의 docker 호출은 지운다) 켜기용 답을 놓는다. `answers`가 켜기 때의 답이다
async fn make_session(world: &World, engine: &Engine, config: &str, answers: Vec<(String, String)>) -> Session {
    world.answers(&[("config.out".to_owned(), config.to_owned())]);
    let response = send(engine, "POST", "/api/sessions", Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(response.status(), 201, "{}", String::from_utf8_lossy(&response.body));
    let id = json_of(&response)["id"].as_str().unwrap().to_owned();
    let sandbox = world.stored(&id)["sandbox"]["id"].as_str().unwrap().to_owned();
    std::fs::write(world.bin.join("sandbox.id"), &sandbox).unwrap();
    world.reset_docker();
    world.answers(&answers);
    Session { id, sandbox }
}

/// 이벤트 통로를 열어 두고 받은 조각을 모은다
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

    fn types(&self) -> Vec<String> {
        self.after_sync().iter().map(|frame| frame["type"].as_str().unwrap_or("?").to_owned()).collect()
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn ensure(engine: &Engine, id: &str) -> Result<(), BootRunError> {
    tokio::time::timeout(Duration::from_secs(60), engine.app.ensure_booted(id)).await.expect("켜기가 60초 안에 끝나지 않았습니다")
}

/// 이벤트에서 시각을, 미리보기 주소에서 포트를 자리표시자로 바꾼다(기준 사진과 같은 규칙)
fn normalize(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if key == "at" {
                    *item = json!("<at>");
                } else {
                    normalize(item);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(normalize),
        Value::String(text) => {
            if let Some(rest) = text.strip_prefix("http://127.0.0.1:") {
                if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                    *text = "http://127.0.0.1:<port>".to_owned();
                }
            }
        }
        _ => {}
    }
}

fn normalized(mut value: Value) -> Value {
    normalize(&mut value);
    value
}

fn baseline() -> Value {
    serde_json::from_str(BASELINE).unwrap()
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn expect_failed(result: Result<(), BootRunError>) -> (u16, String, bool) {
    match result {
        Err(BootRunError::Failed { status, message, platform }) => (status, message, platform),
        other => panic!("실패(Failed)를 기대했습니다: {other:?}"),
    }
}

// ───────────────────────── 성공 ─────────────────────────

#[tokio::test]
async fn 성공하면_이벤트_열과_스냅샷과_저장_파일이_기준_사진과_같은_모양이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let before = snapshot(&engine, &session.id).await;
    assert_eq!(before["status"], "idle");

    ensure(&engine, &session.id).await.unwrap();

    // 이벤트 열: 기준 사진의 `events.platform`에서 `snapshot_sync` 뒤
    wait_until("ready 이벤트", || tap.after_sync().iter().any(|frame| frame["type"] == "status" && frame["status"] == "ready")).await;
    let base = baseline();
    let base_frames = base["events"]["platform"].as_array().unwrap();
    let sync_at = base_frames.iter().position(|frame| frame["type"] == "snapshot_sync").unwrap();
    let expected: Vec<Value> = base_frames[sync_at + 1..].iter().cloned().map(normalized).collect();
    // ready 뒤 감시(ADR-272)의 이벤트는 켜기 열이 아니다. 기준 사진 도구도 `usage`를 소음으로 뺀다(트러블슈팅 432)
    let got: Vec<Value> = tap.after_sync().into_iter().filter(|frame| !matches!(frame["type"].as_str(), Some("usage" | "log" | "sandbox_link"))).map(normalized).collect();
    assert_eq!(got, expected, "기준 사진(desk-boot)의 이벤트 열과 다릅니다");
    assert_eq!(expected.iter().map(|frame| frame["type"].as_str().unwrap()).collect::<Vec<_>>(), ["notice", "status", "service", "service", "service", "boot_network", "status"], "기준 사진의 열이 이 시험이 기대한 모양이 아닙니다");

    // 켠 뒤 스냅샷: 기준 사진 `지금 켜기` 응답의 상태·서비스·부팅 네트워크
    let after = snapshot(&engine, &session.id).await;
    let base_body = &base["http"][1]["body"];
    assert_eq!(base["http"][1]["step"], "지금 켜기");
    for key in ["status", "services", "bootNetwork"] {
        assert_eq!(normalized(after[key].clone()), normalized(base_body[key].clone()), "스냅샷의 {key}");
    }
    assert!(after.get("error").is_none(), "{after}");

    // 저장 파일: 기준 사진 `disk.sessionJson`의 history와 스냅샷의 같은 부분
    let stored = world.stored(&session.id);
    let base_stored = &base["disk"]["sessionJson"];
    assert_eq!(normalized(stored["history"].clone()), normalized(base_stored["history"].clone()), "저장 파일의 history");
    for key in ["status", "services", "bootNetwork"] {
        assert_eq!(normalized(stored["snapshot"][key].clone()), normalized(base_stored["snapshot"][key].clone()), "저장 파일 스냅샷의 {key}");
    }
    assert_eq!(stored["sandbox"], json!({"id": session.sandbox, "provider": "local-docker"}));
    assert!(is_hex(stored["previewToken"].as_str().unwrap(), 32));
    assert_eq!(stored["owner"]["pid"], std::process::id());

    // docker 호출: build → up(만들기·시작) 순서이고 내린 적이 없다
    assert_eq!(world.count("build"), 1);
    assert!(world.count("up") >= 1);
    assert_eq!(world.count("down"), 0, "{:?}", world.calls());
}

#[tokio::test]
async fn 이미_ready면_docker를_부르지_않고_이벤트도_더하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    ensure(&engine, &session.id).await.unwrap();
    let tap = EventTap::open(&engine, &session.id).await;
    // ready가 되면 감시(로그·사용량 읽기, ADR-272)가 돈다. 켜기 쪽의 호출(build·up·down)과 이벤트만 본다
    let boot_calls = || world.count("build") + world.count("up") + world.count("down") + world.count("start");
    let calls = boot_calls();
    let stored = std::fs::read(world.stored_path(&session.id)).unwrap();
    ensure(&engine, &session.id).await.unwrap();
    ensure(&engine, &session.id).await.unwrap();
    assert_eq!(boot_calls(), calls, "ready인데 켜는 docker 호출을 더했습니다");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let platform: Vec<Value> = tap.after_sync().into_iter().filter(|frame| !matches!(frame["type"].as_str(), Some("usage" | "log" | "sandbox_link"))).collect();
    assert!(platform.is_empty(), "{platform:?}");
    assert_eq!(std::fs::read(world.stored_path(&session.id)).unwrap(), stored);
}

#[tokio::test]
async fn 없는_세션은_404로_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let (status, message, platform) = expect_failed(ensure(&engine, "nosuch01").await);
    assert_eq!((status, message.as_str(), platform), (404, "세션을 찾을 수 없습니다", false));
    assert!(world.calls().is_empty());
}

// ───────────────────────── 실패 ─────────────────────────

/// 실패 뒤의 공통 확인: 상태 failed, 오류 글, 저장 파일, 샌드박스를 내리지 않았다
async fn assert_failed(world: &World, engine: &Engine, session: &Session, reason_contains: &str) -> String {
    let after = snapshot(engine, &session.id).await;
    assert_eq!(after["status"], "failed", "{after}");
    let error = after["error"].as_str().unwrap_or_default().to_owned();
    assert!(error.contains(reason_contains), "{error}");
    let stored = world.stored(&session.id);
    assert_eq!(stored["snapshot"]["status"], "failed");
    assert_eq!(stored["snapshot"]["error"], json!(error));
    assert_eq!(world.count("down"), 0, "실패했는데 샌드박스를 내렸습니다: {:?}", world.calls());
    error
}

#[tokio::test]
async fn build가_실패하면_failed와_오류_글을_남기고_샌드박스를_내리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let stderr = "failed to solve: process \"/bin/sh -c npm ci\" did not complete successfully: exit code: 1\n";
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", stderr)])).await;
    let tap = EventTap::open(&engine, &session.id).await;

    let (status, message, platform) = expect_failed(ensure(&engine, &session.id).await);
    let reason = format!("docker compose build 실패 ({})\n{}", session.sandbox, stderr.trim_end());
    assert_eq!((status, message.as_str(), platform), (502, format!("샌드박스를 켜지 못했습니다: {reason}").as_str(), false));
    assert_eq!(assert_failed(&world, &engine, &session, "docker compose build 실패").await, reason);
    // 이벤트: 알림 → 시작 → 서비스 시작 → (로그 읽기) → 실패
    wait_until("failed 이벤트", || tap.after_sync().last().is_some_and(|frame| frame["status"] == "failed")).await;
    assert_eq!(tap.types(), ["notice", "status", "service", "status"]);
    let last = tap.after_sync().pop().unwrap();
    assert_eq!(last, json!({"type": "status", "status": "failed", "error": reason}));
    assert_eq!(world.count("up"), 0);
}

#[tokio::test]
async fn 실패하면_컨테이너의_마지막_줄을_읽어_로그로_남기고_실패보다_먼저_알린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let line = "app-1  | 2026-09-10T11:48:35.123456789Z 서버가 죽었습니다\n";
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", "boom\n"), ("logs.100.out", line)])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    expect_failed(ensure(&engine, &session.id).await);
    // Node의 `captureFailureLogs`: `compose logs --no-color --timestamps --tail 100`(따라가지 않는다)
    let logs: Vec<Vec<String>> = world.calls().into_iter().filter(|args| args.iter().any(|arg| arg == "logs")).collect();
    assert_eq!(logs.len(), 1, "{logs:?}");
    let tail = &logs[0][logs[0].len() - 5..];
    assert_eq!(tail, ["logs", "--no-color", "--timestamps", "--tail", "100"], "{:?}", logs[0]);
    wait_until("failed 이벤트", || tap.after_sync().last().is_some_and(|frame| frame["status"] == "failed")).await;
    let events = tap.after_sync();
    let log = events.iter().find(|frame| frame["type"] == "log").expect("로그 이벤트가 없다");
    assert_eq!((log["service"].as_str(), log["text"].as_str(), log["at"].as_str()), (Some("app"), Some("서버가 죽었습니다"), Some("2026-09-10T11:48:35.123Z")));
    let log_at = events.iter().position(|frame| frame["type"] == "log").unwrap();
    assert!(log_at < events.len() - 1, "로그가 실패 알림보다 뒤에 왔습니다");
    // 로그는 history가 아니라 logs에만 쌓이므로 저장 파일의 history에는 없다
    assert!(world.stored(&session.id)["history"].as_array().unwrap().iter().all(|event| event["type"] != "log"));
}

#[tokio::test]
async fn 컨테이너가_격리를_벗어나는_설정이면_failed로_두고_시작하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("inspect.1.out", INSPECT_PRIVILEGED)])).await;
    let (status, message, platform) = expect_failed(ensure(&engine, &session.id).await);
    let reason = format!("컨테이너에 샌드박스 격리를 벗어나는 설정이 있어 시작하지 않았습니다 ({})\napp: privileged", session.sandbox);
    assert_eq!((status, message.as_str(), platform), (502, format!("샌드박스를 켜지 못했습니다: {reason}").as_str(), false));
    assert_eq!(assert_failed(&world, &engine, &session, "격리를 벗어나는").await, reason);
    assert_eq!(world.count("start"), 0, "정책 위반인데 컨테이너를 시작했습니다: {:?}", world.calls());
}

#[tokio::test]
async fn docker_데몬에_닿지_못하면_플랫폼_실패로_알리고_다음_실패에는_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let daemon = "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?\n";
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", daemon)])).await;
    let (status, message, platform) = expect_failed(ensure(&engine, &session.id).await);
    assert_eq!((status, platform), (502, true), "{message}");
    assert!(message.contains("Cannot connect to the Docker daemon"), "{message}");
    assert_failed(&world, &engine, &session, "Cannot connect to the Docker daemon").await;
    // 다음 시도는 플랫폼이 아닌 이유로 실패한다: 앞의 표시가 남아 새 실패에 붙으면 안 된다(게이트가 플랫폼 실패를 에이전트 탓으로 세지 않는 근거)
    world.reset_docker();
    world.answers(&with(success_answers(), &[("build.code", "1"), ("build.err", "npm ci 실패\n")]));
    let (_, message, platform) = expect_failed(ensure(&engine, &session.id).await);
    assert!(message.contains("npm ci 실패"), "{message}");
    assert!(!platform, "앞선 켜기의 플랫폼 실패 표시가 남았습니다");
    assert_eq!(world.count("build"), 1);
}

#[tokio::test]
async fn 준비_확인이_시간_안에_끝나지_않으면_서비스와_세션이_failed다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML_FAST_TIMEOUT, COMPOSE_YAML).await;
    world.http_status.store(500, Ordering::SeqCst);
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let (status, message, platform) = expect_failed(ensure(&engine, &session.id).await);
    let reason = "1초 안에 준비되지 않았습니다 (마지막 확인: HTTP 500, 컨테이너 running)";
    assert_eq!((status, message.as_str(), platform), (502, format!("샌드박스를 켜지 못했습니다: {reason}").as_str(), false));
    assert_eq!(assert_failed(&world, &engine, &session, "1초 안에").await, reason);
    let after = snapshot(&engine, &session.id).await;
    assert_eq!(after["services"][0]["state"], "failed");
    assert_eq!(after["services"][0]["detail"], reason);
    wait_until("failed 이벤트", || tap.after_sync().last().is_some_and(|frame| frame["status"] == "failed")).await;
    let service_events: Vec<Value> = tap.after_sync().into_iter().filter(|frame| frame["type"] == "service").collect();
    assert_eq!(service_events.last().unwrap(), &json!({"type": "service", "service": "app", "state": "failed", "detail": reason}));
}

// ───────────────────────── 켜기 전 거름 ─────────────────────────

#[tokio::test]
async fn 거름에_걸리면_표_이벤트_저장_파일_docker_모두_그대로이고_idle이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML_DATABASES, COMPOSE_DATABASES).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(true), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let list_before = send(&engine, "GET", "/api/sessions", None).await.body;
    let snapshot_before = snapshot(&engine, &session.id).await;
    let stored_before = std::fs::read(world.stored_path(&session.id)).unwrap();
    assert_eq!(snapshot_before["status"], "idle");

    match ensure(&engine, &session.id).await {
        Err(BootRunError::Unsupported(reason)) => assert!(reason.contains("databases"), "{reason}"),
        other => panic!("모름(Unsupported)을 기대했습니다: {other:?}"),
    }
    // 두 번째에도 같다(상태 코어가 켜기를 시작한 적이 없다: 첫 요청이 시작으로 읽힌다)
    assert!(matches!(ensure(&engine, &session.id).await, Err(BootRunError::Unsupported(_))));
    // 상태 코어도 그대로다(거울만 idle이고 코어가 starting이면 다음 요청이 "켜는 중"으로 읽어 영원히 기다린다)
    assert_eq!(engine.app.boot_core_status(&session.id), Some("idle"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(world.calls().is_empty(), "거름에 걸렸는데 docker를 불렀습니다: {:?}", world.calls());
    assert!(tap.after_sync().is_empty(), "{:?}", tap.after_sync());
    assert_eq!(snapshot(&engine, &session.id).await, snapshot_before);
    assert_eq!(send(&engine, "GET", "/api/sessions", None).await.body, list_before);
    assert_eq!(std::fs::read(world.stored_path(&session.id)).unwrap(), stored_before);
}

/// 외부 API(`source: external`)를 선언한 프로젝트는 켜기가 거른다(사용자 결정 ①, H7b-1). 진짜 세션(만들기→켜기)에서 표·이벤트·저장 파일·docker가 그대로여야 한다
#[tokio::test]
async fn 외부_api를_선언한_프로젝트는_켜기가_거르고_아무것도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let studio = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n  pay:\n    source: external\n    baseUrl: https://pay.example.com\n";
    let compose = "services:\n  app:\n    image: busybox:1.37\n";
    let world = World::new(studio, compose).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let snapshot_before = snapshot(&engine, &session.id).await;
    let stored_before = std::fs::read(world.stored_path(&session.id)).unwrap();
    match ensure(&engine, &session.id).await {
        Err(BootRunError::Unsupported(reason)) => assert!(reason.contains("외부 API") && reason.contains("pay"), "{reason}"),
        other => panic!("모름(Unsupported)을 기대했습니다: {other:?}"),
    }
    assert_eq!(engine.app.boot_core_status(&session.id), Some("idle"));
    assert!(world.calls().is_empty(), "거름에 걸렸는데 docker를 불렀습니다: {:?}", world.calls());
    assert_eq!(snapshot(&engine, &session.id).await, snapshot_before);
    assert_eq!(std::fs::read(world.stored_path(&session.id)).unwrap(), stored_before);
}

// ───────────────────────── 동시 호출·다시 켜기·버려짐·패닉 ─────────────────────────

#[tokio::test]
async fn 동시에_두_번_불러도_켜기는_한_번이고_둘_다_같은_결과다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.sleep", "0.3")])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let (a, b, c) = tokio::join!(ensure(&engine, &session.id), ensure(&engine, &session.id), ensure(&engine, &session.id));
    assert_eq!((a, b, c), (Ok(()), Ok(()), Ok(())));
    assert_eq!(world.count("build"), 1, "켜기가 한 번보다 많이 돌았습니다: {:?}", world.calls());
    wait_until("ready 이벤트", || tap.after_sync().iter().any(|frame| frame["type"] == "status" && frame["status"] == "ready")).await;
    assert_eq!(tap.after_sync().iter().filter(|frame| frame["type"] == "notice").count(), 1);
    assert_eq!(tap.after_sync().iter().filter(|frame| frame["type"] == "status" && frame["status"] == "starting").count(), 1);

    // 실패하는 켜기를 기다리던 쪽도 같은 실패를 받는다
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", "함께 실패\n"), ("build.sleep", "0.3")])).await;
    let (a, b) = tokio::join!(ensure(&engine, &session.id), ensure(&engine, &session.id));
    let (a, b) = (expect_failed(a), expect_failed(b));
    assert_eq!(a, b);
    assert!(a.1.contains("함께 실패"), "{a:?}");
    assert_eq!(world.count("build"), 1);
}

#[tokio::test]
async fn 실패한_뒤_다시_부르면_새_켜기로_build부터_다시_하고_앞의_오류를_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", "일시적인 실패\n")])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    expect_failed(ensure(&engine, &session.id).await);
    assert_eq!(snapshot(&engine, &session.id).await["status"], "failed");
    // 데몬이 돌아왔다
    world.answers(&success_answers());
    ensure(&engine, &session.id).await.unwrap();
    assert_eq!(world.count("build"), 2, "다시 켤 때 build를 다시 하지 않았습니다: {:?}", world.calls());
    let after = snapshot(&engine, &session.id).await;
    assert_eq!(after["status"], "ready");
    assert!(after.get("error").is_none(), "앞의 오류가 남았습니다: {after}");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "ready");
    assert!(world.stored(&session.id)["snapshot"].get("error").is_none());
    wait_until("두 번째 ready", || tap.after_sync().iter().filter(|frame| frame["type"] == "status" && frame["status"] == "ready").count() == 1).await;
    assert_eq!(tap.after_sync().iter().filter(|frame| frame["type"] == "notice").count(), 2);
}

#[tokio::test]
async fn 부른_쪽이_버려져도_켜기는_끝까지_돌아_ready와_저장이_남는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.sleep", "1")])).await;
    let app = engine.app.clone();
    let id = session.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("build 호출", || world.count("build") == 1).await;
    // 요청이 끊겼다: 부른 Future를 버린다
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    wait_until("ready", || world.count("up") >= 1).await;
    let mut ready = false;
    for _ in 0..400 {
        if snapshot(&engine, &session.id).await["status"] == "ready" {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ready, "버려진 뒤 켜기가 끝나지 않았습니다");
    wait_until("저장 파일 ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    assert_eq!(world.count("build"), 1);
}

#[tokio::test]
async fn 켜는_도중_패닉하면_failed로_끝나고_기다리던_쪽도_실패를_받는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, true).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[])).await;
    let (a, b) = tokio::join!(ensure(&engine, &session.id), ensure(&engine, &session.id));
    let (a, b) = (expect_failed(a), expect_failed(b));
    assert_eq!(a, b, "기다리던 쪽이 다른 결과를 받았습니다");
    assert_eq!(a.0, 502);
    assert!(a.1.contains("내부 오류"), "{a:?}");
    assert!(!a.2, "패닉을 플랫폼 실패로 알렸습니다(게이트가 에이전트 탓이 아니라고 읽는다): {a:?}");
    let after = snapshot(&engine, &session.id).await;
    assert_eq!(after["status"], "failed", "패닉했는데 상태가 starting에 남았습니다: {after}");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "failed");
    assert_eq!(world.count("down"), 0);
    // 어디까지 켰는지 모르는 샌드박스를 다시 켜지 않는다: 모름으로 닫고 아무것도 바꾸지 않는다
    let stored = std::fs::read(world.stored_path(&session.id)).unwrap();
    let calls = world.calls().len();
    assert!(matches!(ensure(&engine, &session.id).await, Err(BootRunError::Unsupported(_))));
    assert_eq!(world.calls().len(), calls);
    assert_eq!(std::fs::read(world.stored_path(&session.id)).unwrap(), stored);
    assert_eq!(snapshot(&engine, &session.id).await["status"], "failed");
}

#[tokio::test]
async fn 준비_확인_안에서_패닉하면_플랫폼_실패가_아니라고_알리고_failed로_끝난다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, false, true, None).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let (status, message, platform) = expect_failed(ensure(&engine, &session.id).await);
    assert_eq!(status, 502);
    assert!(message.contains("내부 오류"), "{message}");
    // Node에서 준비 확인이 던진 일반 예외는 `SandboxError`가 아니라 플랫폼 표시가 없다(ADR-217)
    assert!(!platform, "준비 확인 안의 패닉이 플랫폼 실패로 알려졌습니다: {message}");
    assert_eq!(snapshot(&engine, &session.id).await["status"], "failed");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "failed");
    assert_eq!(world.count("down"), 0);
}

#[tokio::test]
async fn 다음_켜기가_시작된_뒤에_도착한_이전_켜기의_failed는_거울에_쓰지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let pause = Arc::new(FinishPause::default());
    let engine = start_with(&world, false, false, Some(pause.clone())).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", "첫 실패\n")])).await;
    // 켜기 N: 실패해 코어를 failed로 만든 직후 거울에 옮기기 전에 붙잡힌다
    let (app, id) = (engine.app.clone(), session.id.clone());
    let first = tokio::spawn(async move { app.ensure_booted(&id).await });
    tokio::time::timeout(Duration::from_secs(20), pause.entered.notified()).await.expect("첫 실패가 붙잡히지 않았습니다");
    // 켜기 N+1이 시작된다(build가 멈춰 starting에 머문다)
    world.answers(&with(success_answers(), &[("build.hang", "")]));
    let (app, id) = (engine.app.clone(), session.id.clone());
    let second = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("두 번째 켜기의 starting 거울", || world.stored(&session.id)["snapshot"]["status"] == "starting" && world.count("build") == 2).await;
    assert_eq!(snapshot(&engine, &session.id).await["status"], "starting");
    // N의 거울 쓰기를 놓아 준다: 세대가 지났으니 아무것도 쓰지 않아야 한다
    pause.release.notify_one();
    let _ = tokio::time::timeout(Duration::from_secs(20), first).await.expect("첫 호출이 끝나지 않았습니다");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = snapshot(&engine, &session.id).await;
    assert_eq!(after["status"], "starting", "늦은 failed가 다음 켜기의 거울을 덮었습니다: {after}");
    assert!(after.get("error").is_none(), "{after}");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "starting");
    assert_eq!(engine.app.boot_core_status(&session.id), Some("starting"));
    second.abort();
    engine.app.shutdown();
    world.kill_hung();
}

// ───────────────────────── 저장: 켜기를 시작한 뒤에는 idle이 아니다 ─────────────────────────

#[tokio::test]
async fn 켜기를_시작한_뒤_어느_시점에_읽어도_저장_파일의_상태는_idle이_아니다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), vec![]).await;
    // build가 불리는 바로 그 순간의 저장 파일을 복사해 둔다(가짜 docker가 호출 안에서 복사한다)
    let probe = world.bin.join("at-build.json");
    let hook = format!("cp '{}' '{}'", world.stored_path(&session.id).display(), probe.display());
    world.answers(&with(success_answers(), &[("build.sh", &hook), ("build.hang", "")]));
    let app = engine.app.clone();
    let id = session.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("build 호출", || world.count("build") == 1).await;
    wait_until("복사", || probe.exists()).await;
    let at_build: Value = serde_json::from_slice(&std::fs::read(&probe).unwrap()).unwrap();
    assert_eq!(at_build["snapshot"]["status"], "starting", "docker를 부르는 순간 저장 파일이 idle이었습니다");
    assert_eq!(at_build["history"].as_array().unwrap().iter().map(|event| event["type"].as_str().unwrap()).collect::<Vec<_>>(), ["notice"]);
    // build가 멈춘 동안에도 같다
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "starting");
    assert_eq!(snapshot(&engine, &session.id).await["status"], "starting");
    caller.abort();
    engine.app.shutdown();
    world.kill_hung();
}

// ───────────────────────── 종료 신호 ─────────────────────────

/// `shutdown`을 따로 스레드에서 돌려 제한 시간 안에 끝나는지 본다(잠금을 쥔 채 멈추면 다른 시험까지 막는다)
fn shutdown_within(engine: &Engine, limit: Duration) {
    let app = engine.app.clone();
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        app.shutdown();
        let _ = done.send(());
    });
    finished.recv_timeout(limit).expect("종료 정리가 제한 시간 안에 끝나지 않았습니다");
}

async fn wait_cleanup_calls(world: &World, sandbox: &str) {
    let down = format!("compose --project-name {sandbox} down --volumes --remove-orphans --rmi local");
    wait_until("종료 때 띄운 compose down", || world.calls().iter().any(|args| args.join(" ") == down)).await;
    wait_until("종료 때 띄운 터미널 컨테이너 지우기", || world.calls().iter().any(|args| args.join(" ") == format!("rm --force {sandbox}-agent"))).await;
}

#[tokio::test]
async fn 켜는_중에_종료_신호가_오면_작업을_취소하고_정리한_뒤_지금_상태_starting을_저장한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), vec![]).await;
    world.answers(&with(success_answers(), &[("build.hang", "")]));
    let app = engine.app.clone();
    let id = session.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("build 호출", || world.count("build") == 1).await;
    let pid_file = world.bin.join("hang.pid");
    // 셸의 `echo $$ > 파일`은 빈 파일을 먼저 만들고 쓴다: 줄 끝까지 쓰인 pid를 기다린다(있기만 한 빈 파일을 읽으면 ParseIntError)
    wait_until("멈춘 build의 PID", || std::fs::read_to_string(&pid_file).is_ok_and(|text| text.ends_with('\n') && text.trim().parse::<u32>().is_ok())).await;
    let pid: u32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    // 저장 파일을 켜기 전 모양(idle)으로 되돌려 둔다: 종료가 지금 상태를 다시 쓰지 않으면 idle로 남는다
    let mut stale = world.stored(&session.id);
    stale["snapshot"]["status"] = json!("idle");
    std::fs::write(world.stored_path(&session.id), serde_json::to_vec(&stale).unwrap()).unwrap();

    shutdown_within(&engine, Duration::from_secs(5));
    wait_cleanup_calls(&world, &session.sandbox).await;
    // 상태는 stopped로 바꾸지 않고 지금 상태 그대로 저장한다
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "starting");
    assert_eq!(snapshot(&engine, &session.id).await["status"], "starting");
    // 취소를 들은 켜기는 조용히 끝난다: 상태를 바꾸지 않는다(failed로도 만들지 않는다). 부른 쪽은 "알 수 없는 이유"의 502를 받는다
    let result = tokio::time::timeout(Duration::from_secs(10), caller).await.expect("부른 쪽이 끝나지 않았습니다").unwrap();
    assert!(matches!(result, Err(BootRunError::Failed { status: 502, .. })), "{result:?}");
    assert_eq!(snapshot(&engine, &session.id).await["status"], "starting");
    assert_eq!(world.count("up"), 0);
    // 멈춘 build 자식이 남지 않았다(취소가 죽였다)
    let mut gone = false;
    for _ in 0..100 {
        if !std::process::Command::new("kill").args(["-0", &pid.to_string()]).stderr(std::process::Stdio::null()).status().unwrap().success() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    world.kill_hung();
    assert!(gone, "취소했는데 멈춘 build 자식({pid})이 남았습니다");
}

#[tokio::test]
async fn 준비_확인의_상태_조회가_멈춰_있어도_종료_정리는_기다리지_않고_부른_쪽도_취소로_끝난다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), vec![]).await;
    // 준비 확인의 상태 조회(`ps --format`)가 멈췄다. 이 조회는 취소와 시간 상한을 듣는다(#1545, 전에는 취소를 듣지 않아 부른 쪽이 끝나지 않았다)
    world.answers(&with(success_answers(), &[("state.app.hang", "")]));
    let app = engine.app.clone();
    let id = session.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    let pid_file = world.bin.join("hang.pid");
    wait_until("멈춘 상태 조회", || pid_file.exists()).await;
    shutdown_within(&engine, Duration::from_secs(5));
    wait_cleanup_calls(&world, &session.sandbox).await;
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "starting");
    // 종료 신호의 취소가 멈춘 조회를 끊어 부른 쪽도 끝난다. 끝난 결과는 켜짐(성공)이 아니다
    let finished = tokio::time::timeout(Duration::from_secs(5), caller).await;
    world.kill_hung();
    let result = finished.expect("종료 신호 뒤 5초 안에 부른 쪽이 끝나야 합니다(멈춘 조회가 취소를 들어야 한다)").expect("켜기 작업이 패닉했습니다");
    assert!(result.is_err(), "취소됐는데 켜기가 성공으로 끝났습니다: {result:?}");
}

#[tokio::test]
async fn 켠_뒤에_종료_신호가_오면_정리_호출은_같고_저장_파일의_상태는_ready다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    ensure(&engine, &session.id).await.unwrap();
    // 저장 파일을 지금 상태가 아닌 것으로 바꿔 둔다: 종료가 다시 쓰지 않으면 이 값이 남는다
    let mut stale = world.stored(&session.id);
    stale["snapshot"]["status"] = json!("starting");
    std::fs::write(world.stored_path(&session.id), serde_json::to_vec(&stale).unwrap()).unwrap();
    let before = world.calls().len();
    shutdown_within(&engine, Duration::from_secs(5));
    wait_cleanup_calls(&world, &session.sandbox).await;
    // ready 뒤 감시(ADR-272)가 켠 직후 읽는 호출(`ps`·`inspect`·`stats`·`logs`)이 `before` 뒤에 닿을 수 있어 뺀다
    let shutdown_calls: Vec<String> = world.calls()[before..].iter().filter(|args| !is_watch_read(args)).map(|args| args.join(" ")).collect();
    assert_eq!(shutdown_calls.len(), 2, "{shutdown_calls:?}");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "ready", "상태를 stopped로 바꾸거나 저장하지 않았습니다");
    assert_eq!(snapshot(&engine, &session.id).await["status"], "ready");
    // 두 번째 신호는 아무것도 하지 않는다
    shutdown_within(&engine, Duration::from_secs(5));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(world.calls()[before..].iter().filter(|args| !is_watch_read(args)).count(), 2);
}

/// ready 뒤 감시의 읽기 호출(사용량 `ps`·`inspect`·`stats`, 로그 따라가기 `logs`)인가
fn is_watch_read(args: &[String]) -> bool {
    args.iter().any(|arg| matches!(arg.as_str(), "ps" | "inspect" | "stats" | "logs"))
}

/// ready 뒤 로그 감시가 다시 붙는 `logs --follow`인가. 가짜 docker의 로그는 바로 끝나서 감시가 언제든 다시 부른다.
/// `is_watch_read`보다 좁다: 검증 만들기가 부를 수 있는 `ps`(인프라 확인)는 걸러지지 않게 한다
fn is_log_follow(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "logs") && args.iter().any(|arg| arg == "--follow")
}

/// ready 뒤 사용량 감시(5초마다, ADR-272)가 부르는 컨테이너 목록 `compose … ps --all --quiet`인가(`snapshot_io::read_stats`).
/// 검증 만들기가 부를 수 있는 인프라 확인은 `ps --all --format json`이라 걸러지지 않는다. CI가 느리면 감시의 다음 차례가 시험 창 안에 든다(#1759)
fn is_usage_list(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "ps") && args.iter().any(|arg| arg == "--quiet") && !args.iter().any(|arg| arg == "--format")
}

// ───────────────────────── 세션이 쥔 값 ─────────────────────────

#[tokio::test]
async fn 준비된_서비스의_프로세스_기준선을_세션이_쥔다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    assert_eq!(engine.app.boot_baselines(&session.id), Some(Vec::new()), "켜기 전에는 기준선이 없다");
    ensure(&engine, &session.id).await.unwrap();
    assert_eq!(engine.app.boot_baselines(&session.id), Some(vec![("app".to_owned(), 2)]));
    // 읽지 못한 서비스는 기준선이 없다(고르지 않은 것과 같은 "없음"이 아니라 지워진 것: 단위 시험이 옛 기준선을 지우는 것을 본다)
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("exec.app.code", "1"), ("exec.app.err", "sh: not found")])).await;
    ensure(&engine, &session.id).await.unwrap();
    assert_eq!(engine.app.boot_baselines(&session.id), Some(Vec::new()));
}

#[tokio::test]
async fn 만들_때마다_세션_폴더가_하나씩이고_켜기가_늘리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    assert_eq!(world.session_dir_count(), 1);
    ensure(&engine, &session.id).await.unwrap();
    assert_eq!(world.session_dir_count(), 1);
    let leftovers: Vec<String> = std::fs::read_dir(world.stored_path(&session.id).parent().unwrap()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(leftovers.iter().all(|name| !name.ends_with(".tmp")), "임시 파일이 남았습니다: {leftovers:?}");
}

// ───────────────────────── 준비된 세션의 인프라 확인(H4c, 사용자 결정 F2) ─────────────────────────
// 확인만 한다. 다시 올리지 않는다(Node의 `ensureInfra`는 `up --no-deps`로 올린다). 어디에도 잇지 않았다: 시험이 `ensure_ready_session_infra`를 직접 부른다.

use jangseung_io::container_verify::Cancel;
use jangseung_io::up_loop::ComposeRef;
use jangseung_server::engine::session_infra::{check_infra, expected_services, InfraOutcome};

/// 정렬한 기대 이름 `app`, `b-studio-edge`의 마지막이 `b-studio-edge`라 `ps --format`의 답 키는 `state.b-studio-edge`다
const INFRA_KEY: &str = "state.b-studio-edge";

fn row(service: &str, state: &str) -> String {
    format!("{{\"Service\":\"{service}\",\"State\":\"{state}\"}}\n")
}

/// 켠 세션(ready)을 만들고 `ps`의 답을 `answer`로 바꿔 둔다. 호출 기록은 비운다
async fn ready_session(world: &World, engine: &Engine, extra: &[(&str, &str)]) -> Session {
    let session = make_session(world, engine, &config_answer(false), success_answers()).await;
    ensure(engine, &session.id).await.unwrap();
    assert_eq!(snapshot(engine, &session.id).await["status"], "ready");
    world.reset_docker();
    world.answers(&with(success_answers(), extra));
    session
}

/// 이 확인이 부른 `ps --format json`(감시의 `ps --quiet`와 다르다)
fn infra_calls(world: &World) -> Vec<Vec<String>> {
    world.calls().into_iter().filter(|args| args.iter().any(|a| a == "--format") && args.iter().any(|a| a == "--all")).collect()
}

fn write_calls(world: &World) -> Vec<Vec<String>> {
    world.calls().into_iter().filter(|args| args.iter().any(|a| matches!(a.as_str(), "up" | "start" | "rm" | "down" | "build" | "create" | "restart" | "kill" | "stop"))).collect()
}

async fn check(engine: &Engine, id: &str) -> InfraOutcome {
    tokio::time::timeout(Duration::from_secs(30), engine.app.ensure_ready_session_infra(id, &Cancel::default())).await.expect("확인이 30초 안에 끝나지 않았습니다")
}

fn failed_text(outcome: InfraOutcome) -> String {
    match outcome {
        InfraOutcome::Failed(reason) => reason,
        InfraOutcome::Ok => panic!("실패를 기대했습니다"),
    }
}

#[tokio::test]
async fn 기대한_서비스가_모두_running이면_통과하고_ps_하나만_부른다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let both = format!("{}{}", row("app", "running"), row("b-studio-edge", "running"));
    let session = ready_session(&world, &engine, &[(&format!("{INFRA_KEY}.out"), &both)]).await;
    assert_eq!(check(&engine, &session.id).await, InfraOutcome::Ok);
    let calls = infra_calls(&world);
    assert_eq!(calls.len(), 1, "{:?}", world.calls());
    let args = &calls[0];
    // 켜기가 쓴 compose 프로젝트(샌드박스 id)·파일로 같은 서비스 이름 둘을 한 번에 묻는다(정렬한 순서)
    assert_eq!(&args[..3], ["compose", "--project-name", session.sandbox.as_str()]);
    assert_eq!(&args[args.len() - 6..], ["ps", "--all", "--format", "json", "app", "b-studio-edge"]);
    assert_eq!(args.iter().filter(|a| a.as_str() == "--file").count(), 2, "compose 파일과 override 파일");
    assert!(write_calls(&world).is_empty(), "쓰는 명령을 불렀습니다: {:?}", write_calls(&world));
}

#[tokio::test]
async fn 하나라도_빠졌거나_running이_아니면_실패이고_다시_올리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let cases: [(&str, String, &[&str]); 6] = [
        ("app이 없다", row("b-studio-edge", "running"), &["app"]),
        ("edge가 없다", row("app", "running"), &["b-studio-edge"]),
        ("app이 멈췄다", format!("{}{}", row("app", "exited"), row("b-studio-edge", "running")), &["app"]),
        ("edge가 다시 시작 중이다", format!("{}{}", row("app", "running"), row("b-studio-edge", "restarting")), &["b-studio-edge"]),
        ("둘 다 없다(exit 0, 빈 출력)", String::new(), &["app", "b-studio-edge"]),
        // 모르는 상태 글자는 running이 아니다
        ("상태를 모른다", format!("{}{}", row("app", "weird"), row("b-studio-edge", "running")), &["app"]),
    ];
    for (name, out, expect_missing) in cases {
        let session = ready_session(&world, &engine, &[(&format!("{INFRA_KEY}.out"), &out)]).await;
        let reason = failed_text(check(&engine, &session.id).await);
        assert!(reason.starts_with("샌드박스 인프라 문제라 코드로 고칠 수 없습니다 — "), "{name}: {reason}");
        assert!(reason.contains("running 상태가 아닙니다"), "{name}: {reason}");
        assert!(reason.contains("자동으로 다시 올리지 않으니"), "{name}: {reason}");
        let named = reason.split(" — ").nth(1).unwrap().split("가 running").next().unwrap().to_owned();
        assert_eq!(named, expect_missing.join(", "), "{name}: 없는 것만 이름을 댄다 ({reason})");
        assert!(write_calls(&world).is_empty(), "{name}: 쓰는 명령을 불렀습니다: {:?}", write_calls(&world));
    }
}

#[tokio::test]
async fn 읽지_못했으면_빠진_것이_아니라_확인하지_못했다는_실패다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let both = format!("{}{}", row("app", "running"), row("b-studio-edge", "running"));
    let cases: [(&str, Vec<(String, String)>, &str); 4] = [
        // 정상 출력이 함께 있어도 종료 코드가 비0이면 통과가 아니다
        ("docker가 비0으로 끝남", vec![(format!("{INFRA_KEY}.out"), both.clone()), (format!("{INFRA_KEY}.code"), "1".into()), (format!("{INFRA_KEY}.err"), "Cannot connect to the Docker daemon".into())], "종료 코드 1"),
        ("출력이 JSON이 아님", vec![(format!("{INFRA_KEY}.out"), "not json at all\n".into())], "해석하지 못했습니다"),
        ("출력이 JSON 줄이 아닌 배열의 조각", vec![(format!("{INFRA_KEY}.out"), "[{\"Service\":\"app\",\"State\":\"running\"},".into())], "해석하지 못했습니다"),
        ("docker 실행 파일이 없음", vec![], "docker"),
    ];
    for (name, extra, contains) in cases {
        let extra_refs: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let session = ready_session(&world, &engine, &extra_refs).await;
        if name == "docker 실행 파일이 없음" {
            std::fs::remove_file(world.bin.join("docker")).unwrap();
        }
        let reason = failed_text(check(&engine, &session.id).await);
        assert!(reason.starts_with("샌드박스 인프라 문제라 코드로 고칠 수 없습니다 — 컨테이너 상태를 확인하지 못했습니다: "), "{name}: {reason}");
        assert!(reason.contains(contains), "{name}: {reason}");
        assert!(!reason.contains("running 상태가 아닙니다"), "{name}: 읽지 못한 것을 없는 것으로 적었다: {reason}");
        if name == "docker 실행 파일이 없음" {
            common::write_executable(&world.bin.join("docker"), FAKE_DOCKER);
        }
    }
}

#[tokio::test]
async fn docker가_시간_안에_답하지_않으면_확인하지_못한_것으로_닫고_자식을_남기지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = ready_session(&world, &engine, &[(&format!("{INFRA_KEY}.hang"), "")]).await;
    let started = std::time::Instant::now();
    let outcome = engine.app.ensure_ready_session_infra_within(&session.id, &Cancel::default(), Duration::from_millis(300)).await;
    let reason = failed_text(outcome);
    assert!(reason.contains("확인하지 못했습니다") && reason.contains("안에 답하지 않았습니다"), "{reason}");
    assert!(started.elapsed() < Duration::from_secs(20), "시간 상한이 듣지 않았습니다");
    assert!(write_calls(&world).is_empty());
    world.kill_hung();
}

#[tokio::test]
async fn 취소됐으면_통과가_아니라_실패다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let both = format!("{}{}", row("app", "running"), row("b-studio-edge", "running"));
    let session = ready_session(&world, &engine, &[(&format!("{INFRA_KEY}.out"), &both)]).await;
    let cancel = Cancel::default();
    cancel.cancel();
    let reason = failed_text(engine.app.ensure_ready_session_infra(&session.id, &cancel).await);
    assert!(reason.contains("확인하지 못했습니다") && reason.contains("취소"), "{reason}");
    // 도는 중에 취소돼도 같다(멈춘 호출을 끊는다)
    world.reset_docker();
    world.answers(&with(success_answers(), &[(&format!("{INFRA_KEY}.hang"), "")]));
    let cancel = Arc::new(Cancel::default());
    let later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        later.cancel();
    });
    let reason = failed_text(tokio::time::timeout(Duration::from_secs(20), engine.app.ensure_ready_session_infra(&session.id, &cancel)).await.expect("취소가 멈춘 호출을 끊지 못했습니다"));
    assert!(reason.contains("확인하지 못했습니다"), "{reason}");
    world.kill_hung();
}

#[tokio::test]
async fn ready가_아닌_세션은_docker를_부르지_않고_통과하고_모르는_세션은_실패다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    // 아직 켜지 않은(idle) 세션: Node의 `status !== 'ready'`와 같이 확인할 것이 없다
    assert_eq!(check(&engine, &session.id).await, InfraOutcome::Ok);
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    // 표에 없는 세션은 통과가 아니다
    let reason = failed_text(check(&engine, "nosuch01").await);
    assert!(reason.contains("확인하지 못했습니다"), "{reason}");
    assert!(world.calls().is_empty());
}

#[tokio::test]
async fn 기대하는_서비스는_edge와_선택한_서비스의_합집합이고_일부만_running이어도_통과하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let bin = world.bin.join("docker");
    let compose = ComposeRef { docker_bin: bin.to_string_lossy().into_owned(), env: None, project_root: "/p".into(), compose_path: "/p/compose.yaml".into(), project_name: Some("sb-one".into()) };
    let selected: Vec<String> = ["web", "api", "b-studio-edge", "web"].iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(expected_services(&selected), ["api", "b-studio-edge", "web"], "중복 없이 정렬한다");
    // web·edge만 running이고 api가 빠졌다: 둘이 맞아도 통과하지 않는다
    world.answers(&[("state.web.out".to_owned(), format!("{}{}", row("web", "running"), row("b-studio-edge", "running")))]);
    let outcome = check_infra(&compose, "/p/o.yaml", &selected, &Cancel::default(), Duration::from_secs(20)).await;
    let reason = failed_text(outcome);
    assert!(reason.contains("— api가 running 상태가 아닙니다"), "{reason}");
    let calls = world.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(&calls[0][calls[0].len() - 7..], ["ps", "--all", "--format", "json", "api", "b-studio-edge", "web"]);
    assert_eq!(&calls[0][..3], ["compose", "--project-name", "sb-one"]);
    // 셋 다 running이면 통과
    world.answers(&[("state.web.out".to_owned(), format!("{}{}{}", row("api", "running"), row("web", "running"), row("b-studio-edge", "running")))]);
    assert_eq!(check_infra(&compose, "/p/o.yaml", &selected, &Cancel::default(), Duration::from_secs(20)).await, InfraOutcome::Ok);
}

#[test]
fn 기대하는_서비스의_정렬은_js의_기본_sort와_같은_utf16_순서다() {
    // 바이트 순서로는 U+1F600(F0…)이 U+FF5E(EF…)보다 뒤지만 UTF-16 코드 단위로는 서러게이트(D83D)가 FF5E보다 앞이다. 대문자는 소문자보다 앞이다
    let names: Vec<String> = ["\u{ff5e}x", "\u{1f600}x", "b", "B", "a-1", "a_1"].iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(expected_services(&names), ["B", "a-1", "a_1", "b", "b-studio-edge", "\u{1f600}x", "\u{ff5e}x"]);
    assert_eq!(expected_services(&[]), ["b-studio-edge"], "선택이 비어도 edge는 본다");
}

// ───────────────────────── 터미널의 변경 전 기준(H4e, ADR-287): 진짜 세션 ─────────────────────────
// `EngineApp::terminal_verification`이 진짜 세션 표·진짜 작업 복사본(git)·가짜 docker 위에서 순서대로 만들고, 실패하면 기준을 남기지 않는지 본다.
// 단계 순서·단계마다의 실패 주입·취소는 가짜 의존으로 `engine_terminal_verification.rs`가 본다. 어디에도 잇지 않았다.

use jangseung_guard::requirements::REQUIREMENTS_FILE;
use jangseung_io::workspace_state::SnapshotRead;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_run::{begin_terminal_run, ActiveRun, BeginOptions, Begun, RunEffects, RunHost};

struct Passing;

impl RunEffects for Passing {
    fn save_local_edits(&self) -> jangseung_server::engine::terminal_core::BoxFut<'_, Result<Option<jangseung_guard::js_json::JsValue>, String>> {
        Box::pin(async { Ok(None) })
    }

    fn relaying(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn realign_git(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async { Ok("fp".to_owned()) })
    }
    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>> {
        Box::pin(async { None })
    }
}

async fn open_run(engine: &Engine, id: &str) -> (jangseung_server::engine::terminal_run::EngineRunHost, Arc<ActiveRun>) {
    let host = engine.app.terminal_run_host(id).await.unwrap();
    let begun = tokio::time::timeout(Duration::from_secs(20), begin_terminal_run(&host, &Passing, "고쳐 주세요", BeginOptions { from_prompt: true, read_only: None })).await.unwrap().unwrap();
    let Begun::Opened(run) = begun else { panic!("열려야 한다") };
    (host, run)
}

async fn make_verification(engine: &Engine, id: &str, run: &Arc<ActiveRun>) -> Result<Arc<jangseung_server::engine::terminal_verification::Verification>, jangseung_server::engine::terminal_verification::VerificationError> {
    tokio::time::timeout(Duration::from_secs(60), engine.app.terminal_verification(id, run)).await.expect("기준 만들기가 60초 안에 끝나지 않았습니다")
}

#[tokio::test]
async fn 터미널_기준은_켠_세션의_작업_복사본에서_순서대로_한_번_만든다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    // 프로젝트에 요구사항 문서가 있다: 첫 체크포인트에 들어간다
    let project_docs = world.projects.join("demo/docs");
    std::fs::create_dir_all(&project_docs).unwrap();
    std::fs::write(project_docs.join("requirements.md"), "원래 요구사항\n").unwrap();
    let engine = start(&world, false).await;
    let both = format!("{}{}", row("app", "running"), row("b-studio-edge", "running"));
    let session = ready_session(&world, &engine, &[(&format!("{INFRA_KEY}.out"), &both)]).await;
    // 실행 전에 이미 있던 변경: 에이전트가 문서를 고쳤고(디스크), 앞 실행이 비밀 파일을 남겼다
    let work_dir = world.sessions.join(format!("demo-{}", session.id));
    std::fs::write(work_dir.join("docs/requirements.md"), "디스크에서 고친 글\n").unwrap();
    std::fs::write(work_dir.join(".env"), "TOKEN=secret\n").unwrap();
    let (_host, run) = open_run(&engine, &session.id).await;
    let made = make_verification(&engine, &session.id, &run).await.unwrap();
    // 작업 공간은 프로젝트 루트(=작업 복사본)를 본다
    assert_eq!(std::fs::canonicalize(made.workspace.root()).unwrap(), std::fs::canonicalize(&work_dir).unwrap());
    // 기준 문서는 디스크가 아니라 마지막 체크포인트에 커밋된 글이다
    assert_eq!(made.workspace.snapshot_read(REQUIREMENTS_FILE).unwrap(), SnapshotRead::Text("원래 요구사항\n".to_owned()), "기준 문서가 디스크의 글이다");
    // 첫 동기화가 진짜 git 변경을 알렸다. 비밀 파일은 원래 있던 것으로 봐주지 않고 거절로 남는다(`tolerate_existing=false`)
    assert!(made.workspace.changed_files().contains(&"docs/requirements.md".to_owned()), "{:?}", made.workspace.changed_files());
    assert!(!made.workspace.changed_files().contains(&".env".to_owned()));
    assert_eq!(made.tracker.sync().await.unwrap().rejected, vec![".env".to_owned()]);
    // 인프라는 `ps`로 읽기만 했다(쓰는 명령 없음)
    assert_eq!(infra_calls(&world).len(), 1, "{:?}", world.calls());
    assert!(write_calls(&world).is_empty(), "{:?}", write_calls(&world));
    // 같은 실행의 둘째 호출은 다시 만들지 않는다
    let calls_before = world.calls().len();
    let again = make_verification(&engine, &session.id, &run).await.unwrap();
    assert!(Arc::ptr_eq(&made, &again));
    assert_eq!(world.calls().len(), calls_before, "둘째 호출이 docker를 불렀다");
    assert_eq!((made.gate.attempts(), made.gate.max_attempts()), (0, 3));
}

#[tokio::test]
async fn 인프라가_빠졌으면_기준을_만들지_않고_고친_뒤에는_처음부터_다시_만든다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = ready_session(&world, &engine, &[(&format!("{INFRA_KEY}.out"), &row("b-studio-edge", "running"))]).await;
    let (_host, run) = open_run(&engine, &session.id).await;
    let error = make_verification(&engine, &session.id, &run).await.unwrap_err();
    assert!(error.message.starts_with("샌드박스 인프라 문제라 코드로 고칠 수 없습니다 — app가 running 상태가 아닙니다"), "{}", error.message);
    assert!(error.boot.is_none() && !error.platform() && !error.aborted, "{error:?}");
    assert!(!run.verification_ready() && !run.verification_started(), "실패한 시도가 남았다");
    assert!(write_calls(&world).is_empty(), "다시 올리지 않는다(F2): {:?}", write_calls(&world));
    // 사람이 고쳤다: 다음 호출이 처음부터 다시 만든다
    let both = format!("{}{}", row("app", "running"), row("b-studio-edge", "running"));
    world.answers(&with(success_answers(), &[(&format!("{INFRA_KEY}.out"), &both)]));
    let made = make_verification(&engine, &session.id, &run).await.unwrap();
    assert!(run.verification_ready());
    assert_eq!(made.gate.attempts(), 0);
    assert_eq!(infra_calls(&world).len(), 2, "인프라를 두 번 읽었다(실패한 시도 하나, 다시 만든 시도 하나)");
}

#[tokio::test]
async fn 켜기가_플랫폼_문제로_실패하면_표시와_사유가_오류에_실리고_다음_실패에는_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let daemon = "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?\n";
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", daemon)])).await;
    let (_host, run) = open_run(&engine, &session.id).await;
    let error = make_verification(&engine, &session.id, &run).await.unwrap_err();
    assert!(error.platform(), "플랫폼 표시를 잃었다: {error:?}");
    let boot = error.boot.clone().expect("켜기 실패의 표시");
    assert!(boot.reason.contains("Cannot connect to the Docker daemon"), "{boot:?}");
    assert_eq!(error.message, format!("샌드박스를 켜지 못했습니다: {}", boot.reason), "글과 사유가 어긋났다");
    assert!(!error.aborted && !run.verification_started());
    assert!(!world.calls().iter().any(|args| args.iter().any(|arg| arg == "--format")), "켜기가 실패했는데 인프라를 읽었다");
    // 다음 실패는 코드가 원인일 수 있는 것이다: 앞의 플랫폼 표시가 남아 붙으면 안 된다
    world.reset_docker();
    world.answers(&with(success_answers(), &[("build.code", "1"), ("build.err", "npm ci 실패\n")]));
    let error = make_verification(&engine, &session.id, &run).await.unwrap_err();
    assert!(!error.platform(), "앞선 켜기의 플랫폼 표시가 남았다: {error:?}");
    assert!(error.message.contains("npm ci 실패"), "{}", error.message);
    assert_eq!(error.boot.as_ref().map(|boot| boot.platform), Some(false));
}

#[tokio::test]
async fn 세션에_걸린_실행이_아니면_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let both = format!("{}{}", row("app", "running"), row("b-studio-edge", "running"));
    let session = ready_session(&world, &engine, &[(&format!("{INFRA_KEY}.out"), &both)]).await;
    let (host, run) = open_run(&engine, &session.id).await;
    // 닫힌 실행(세션의 자리에서 떨어졌다): 만들지 않고 docker도 부르지 않는다
    assert!(host.runs().clear_if(run.ticket));
    world.reset_docker();
    let error = make_verification(&engine, &session.id, &run).await.unwrap_err();
    assert!(error.message.contains("걸린 실행이 아니라"), "{}", error.message);
    // ready 세션이라 로그 감시가 `logs --follow`를, 사용량 감시가 `ps --all --quiet`를 뒤에서 다시 부를 수 있다(리눅스 CI에서 한 번씩 걸림, #1759). 그 밖의 호출은 없어야 한다
    let calls: Vec<Vec<String>> = world.calls().into_iter().filter(|args| !is_log_follow(args) && !is_usage_list(args)).collect();
    assert!(calls.is_empty(), "{calls:?}");
    assert!(!run.verification_started());
    // 모르는 세션도 거절한다
    assert!(make_verification(&engine, "nosuch01", &run).await.is_err());
}

#[tokio::test]
async fn 읽개는_프로젝트_루트가_작업_복사본과_다른_폴더면_만들지_않는다() {
    use jangseung_guard::js_json::parse_native;
    use jangseung_server::engine::terminal_verification::VerificationDeps;
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let work_dir = world.sessions.join(format!("demo-{}", session.id));
    let deps = engine.app.terminal_verification_deps(&session.id).await.unwrap();
    let project = |root: &str| parse_native(&format!(r#"{{"root":{root:?}}}"#)).unwrap();
    // 같은 폴더면 읽개를 준다
    assert!(deps.outside_readers(&project(&work_dir.to_string_lossy())).await.is_ok());
    // 다른 폴더·없는 폴더·root가 없는 값은 거절한다(작업 공간과 변경 읽기가 다른 이름 기준을 쓰게 하지 않는다)
    assert!(deps.outside_readers(&project(&world.projects.join("demo").to_string_lossy())).await.is_err());
    assert!(deps.outside_readers(&project(&world.root.join("nope").to_string_lossy())).await.is_err());
    assert!(deps.outside_readers(&parse_native("{}").unwrap()).await.is_err());
    // 모르는 세션은 거절한다
    assert!(engine.app.terminal_verification_deps("nosuch01").await.is_err());
}

#[test]
fn 사용량_감시의_목록만_거르고_인프라_확인은_거르지_않는다() {
    let args = |list: &[&str]| list.iter().map(|arg| (*arg).to_owned()).collect::<Vec<String>>();
    assert!(is_usage_list(&args(&["compose", "--project-name", "p", "ps", "--all", "--quiet"])));
    // 검증 만들기가 부를 수 있는 인프라 확인은 걸러지면 안 된다
    assert!(!is_usage_list(&args(&["compose", "--project-name", "p", "ps", "--all", "--format", "json"])));
    assert!(!is_usage_list(&args(&["compose", "up", "--quiet-pull"])));
}
