//! 이 프로세스가 만든 살아 있는 세션의 멈추기·이름 바꾸기·지우기(`mutate`·`stop_run`, ⑤e-3a, ADR-266, #1563)를 실제 소켓과 가짜 docker로 본다.
//! 세션은 `POST /api/sessions`로 만들고(ADR-263) 켜기는 `EngineApp::ensure_booted`를 직접 부른다(`/boot` 라우트는 아직 없다, ADR-265). 진짜 docker·모델·CLI·Node를 쓰지 않는다:
//! `docker`는 `vectors/boot-fake-docker.sh`(ADR-264와 같은 가짜), `claude`는 가짜 스크립트다. 모든 폴더는 임시 폴더다. 프로세스 환경(`TMPDIR`)을 바꾸므로 시험은 한 번에 하나씩 돈다(`SERIAL`).
//!
//! Node와의 견줌: 이름 바꾸기는 기준 사진 `desk-rename.json`을 **읽어서** 견준다(응답의 이름, 이벤트 열, 저장된 이름, 400·404). 멈추기·지우기의 기준 사진(`desk-stop-*`)은 터미널을 거치므로
//! 이 엔진이 아직 옮기지 않은 길이라 견줄 수 없다: Node의 `stopSession`의 단계 순서(수명 코어 `STOP_STEPS`)와 이벤트(`service`마다 → `status`)를 코드에서 읽어 기대값으로 적었다.
//! 기계에 달린 값(임시 경로·포트·시각·샌드박스 id)은 기대값에 넣지 않는다. "끝나지 않음"으로 실패할 수 있는 호출은 `timeout`으로 감싼다.
mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::boot_run::BootRunError;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::stop_run::StopLimits;
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::{BoxFut, OpenOptions, PtyHandle, SizeRequest, StatusState, TerminalBackend, TerminalMessage, TerminalTarget};
use jangseung_server::engine::terminal_gateway::{start_with_handlers, NoHandlers};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{raw_request, RawResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
/// Node가 이름 바꾸기 시나리오(`desk-rename`)를 돌려 적어 둔 기준 사진
const RENAME_BASELINE: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/desk-rename.json");

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";

const INSPECT: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";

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
        let status = Arc::new(AtomicU16::new(200));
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
        let world = World { _temp: temp, root, sessions, home, projects, bin, http_port };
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
            let _ = std::process::Command::new("kill").arg(pid.trim()).stderr(std::process::Stdio::null()).status();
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

/// 엔진을 띄우는 조절 값
#[derive(Default)]
struct Opts<'a> {
    extra_env: Vec<(&'a str, &'a str)>,
    limits: Option<StopLimits>,
    stop_panic: Option<&'static str>,
}

async fn start(world: &World) -> Engine {
    start_with(world, Opts::default()).await
}

async fn start_with(world: &World, opts: Opts<'_>) -> Engine {
    // 샌드박스 작업 폴더는 `os.tmpdir()`처럼 이 프로세스의 `TMPDIR` 아래에 만든다(시험은 한 번에 하나씩 돈다)
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let mut pairs = world.env();
    pairs.extend(opts.extra_env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let mut app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options());
    if let Some(limits) = opts.limits {
        app = app.with_stop_limits(limits);
    }
    if let Some(step) = opts.stop_panic {
        app = app.with_stop_panic(step);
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
    send_as(engine, method, path, &[], body).await
}

async fn send_as(engine: &Engine, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> RawResponse {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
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


// ───────────────────────── 도우미 ─────────────────────────

fn expect_failed(result: Result<(), BootRunError>) -> (u16, String, bool) {
    match result {
        Err(BootRunError::Failed { status, message, platform }) => (status, message, platform),
        other => panic!("실패(Failed)를 기대했습니다: {other:?}"),
    }
}

const DELETE_BUSY: &str = "실행 중인 세션은 지울 수 없습니다. 먼저 샌드박스를 중지한 뒤 지우세요";

fn short_limits() -> StopLimits {
    StopLimits { boot_grace: Duration::from_millis(300), destroy_limit: Duration::from_secs(30) }
}

async fn timed<T>(what: &str, future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(60), future).await.unwrap_or_else(|_| panic!("{what}이 60초 안에 끝나지 않았습니다"))
}

async fn stop(engine: &Engine, id: &str) -> RawResponse {
    timed("멈추기", send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await
}

async fn delete(engine: &Engine, id: &str) -> RawResponse {
    timed("지우기", send(engine, "POST", &format!("/api/sessions/{id}/delete"), Some("{}"))).await
}

/// 만들고 켠다. 켠 뒤의 docker 호출 기록·번호표는 지운다(멈추기가 부르는 것만 남게)
async fn ready_session(world: &World, engine: &Engine) -> Session {
    let session = make_session(world, engine, &config_answer(false), success_answers()).await;
    ensure(engine, &session.id).await.unwrap();
    // ready 뒤 감시(ADR-272)는 켠 직후 로그 따라가기를 붙이고 사용량을 한 번 읽는다(다음 읽기는 5초 뒤).
    // 그 첫 읽기가 끝나 스냅샷에 `usage`가 실린 뒤에 호출 기록을 비운다: 비운 뒤에 감시의 호출이 끼지 않게
    for _ in 0..800 {
        if world.count("--follow") >= 1 && snapshot(engine, &session.id).await.get("usage").is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(snapshot(engine, &session.id).await.get("usage").is_some(), "켠 뒤 첫 사용량 읽기가 끝나지 않았습니다");
    world.reset_docker();
    session
}

/// 샌드박스 작업 폴더(`<TMPDIR>/b-studio-<6자>`) 수
fn work_dirs(world: &World) -> usize {
    std::fs::read_dir(world.root.join("tmp")).unwrap().filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().starts_with("b-studio-")).count()
}

fn session_dir(world: &World, id: &str) -> PathBuf {
    world.sessions.join(format!("demo-{id}"))
}

/// 호출 한 줄이 `compose … down …`인가
fn is_down(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "down")
}

// ───────────────────────── 멈추기: 켠 뒤 ─────────────────────────

#[tokio::test]
async fn 켠_뒤_멈추면_서비스와_상태가_stopped이고_이벤트_스냅샷_저장_파일_docker_호출이_맞다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = ready_session(&world, &engine).await;
    assert_eq!(work_dirs(&world), 1);
    let tap = EventTap::open(&engine, &session.id).await;
    let history_before = world.stored(&session.id)["history"].clone();

    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    let body = json_of(&response);
    assert_eq!(body["status"], "stopped");
    assert_eq!(body["running"], false);
    assert!(body.get("error").is_none(), "{body}");
    let service = &body["services"][0];
    assert_eq!(service["state"], "stopped");
    for key in ["url", "previewUrl", "detail"] {
        assert!(service.get(key).is_none(), "{key}가 남았습니다: {service}");
    }
    // 응답이 곧 지금의 스냅샷이다
    assert_eq!(snapshot(&engine, &session.id).await, body);

    // 이벤트 열: 서비스마다 `service` → `status`(Node의 `mark_services_stopped` → `apply_status` 순서)
    wait_until("status stopped 이벤트", || tap.after_sync().iter().any(|frame| frame["type"] == "status")).await;
    // 멈추기 직전에 ready 뒤 감시(ADR-272)가 낸 이벤트는 멈추기 열이 아니다
    let stop_frames: Vec<Value> = tap.after_sync().into_iter().filter(|frame| !matches!(frame["type"].as_str(), Some("usage" | "log" | "sandbox_link"))).collect();
    assert_eq!(stop_frames, vec![json!({"type":"service","service":"app","state":"stopped"}), json!({"type":"status","status":"stopped"})]);
    // 멈춘 뒤에는 감시 이벤트도 더 오지 않는다(마지막 틀이 멈추기의 status다)
    assert_eq!(tap.after_sync().last(), Some(&json!({"type":"status","status":"stopped"})));

    // 저장 파일: 상태·서비스·기록
    let stored = world.stored(&session.id);
    assert_eq!(stored["snapshot"]["status"], "stopped");
    assert_eq!(stored["snapshot"]["services"][0]["state"], "stopped");
    assert!(stored["snapshot"].get("error").is_none());
    // `status`·`service` 이벤트는 기록(history)에 쌓지 않는다(기준 사진 desk-boot의 저장 파일과 같다): 기록은 멈추기 앞과 같다
    assert_eq!(stored["history"], history_before);
    assert_eq!(stored["owner"]["pid"], std::process::id());

    // docker: 내린 호출이 하나이고 그 뒤에 `up`·`start` 같은 켜는 호출이 없다. 터미널은 이 컴퓨터 방식이라 컨테이너를 지우지 않는다
    let calls = world.calls();
    let down_at = calls.iter().position(|args| is_down(args)).unwrap_or_else(|| panic!("down을 부르지 않았습니다: {calls:?}"));
    assert_eq!(calls.iter().filter(|args| is_down(args)).count(), 1, "{calls:?}");
    assert!(calls[down_at].join(" ").contains(&format!("--project-name {}", session.sandbox)), "{calls:?}");
    assert!(calls[down_at].join(" ").ends_with("down --volumes --remove-orphans --rmi local"), "{calls:?}");
    assert!(calls[down_at + 1..].iter().all(|args| !args.iter().any(|arg| arg == "up" || arg == "start" || arg == "build")), "{calls:?}");
    assert!(calls.iter().all(|args| args.first().map(String::as_str) != Some("rm")), "{calls:?}");
    // 작업 폴더는 지웠고 세션 폴더(기록)는 남았다
    assert_eq!(work_dirs(&world), 0);
    assert!(session_dir(&world, &session.id).exists());

    // 두 번째 멈추기는 이미 멈춘 세션: 같은 스냅샷, docker·이벤트·저장 파일이 그대로다
    let calls_before = world.calls().len();
    let file_before = std::fs::read(world.stored_path(&session.id)).unwrap();
    let again = stop(&engine, &session.id).await;
    assert_eq!((again.status(), json_of(&again)), (200, body));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(world.calls().len(), calls_before);
    // 두 번째 멈추기는 이벤트를 더하지 않는다(멈추기 직전의 감시 이벤트는 빼고 센다)
    assert_eq!(tap.after_sync().into_iter().filter(|frame| !matches!(frame["type"].as_str(), Some("usage" | "log" | "sandbox_link"))).count(), 2);
    assert_eq!(std::fs::read(world.stored_path(&session.id)).unwrap(), file_before);
    // 멈춘 세션은 다시 켜지 않는다
    expect_failed(ensure(&engine, &session.id).await);
}

#[tokio::test]
async fn 컨테이너_방식_터미널_서버는_샌드박스를_내리기_전에_터미널_컨테이너를_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { extra_env: vec![("JANGSEUNG_TERMINAL", "container")], ..Opts::default() }).await;
    let session = ready_session(&world, &engine).await;
    assert_eq!(stop(&engine, &session.id).await.status(), 200);
    let calls = world.calls();
    let rm_at = calls.iter().position(|args| args == &vec!["rm".to_owned(), "--force".to_owned(), format!("{}-agent", session.sandbox)]).unwrap_or_else(|| panic!("터미널 컨테이너를 지우지 않았습니다: {calls:?}"));
    let down_at = calls.iter().position(|args| is_down(args)).unwrap();
    assert!(rm_at < down_at, "터미널 정리가 샌드박스 내리기보다 앞이어야 한다(STOP_STEPS): {calls:?}");
}

#[tokio::test]
async fn 터미널_방식을_모르면_아무것도_바꾸기_전에_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    // 오타(`JANGSEUNG_TERMINAL`): 만들기는 되고(Node가 던지지 않는 자리) 멈추기는 어떻게 정리할지 모른다
    let engine = start_with(&world, Opts { extra_env: vec![("JANGSEUNG_TERMINAL", "hots")], ..Opts::default() }).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let before = world.calls().len();
    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 501, "{}", String::from_utf8_lossy(&response.body));
    assert_eq!(world.calls().len(), before);
    assert_eq!(snapshot(&engine, &session.id).await["status"], "idle");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "idle");
    // 멈추기를 시작하지 않았으므로 켜기는 막히지 않는다(코어가 그대로다)
    assert_eq!(engine.app.boot_core_status(&session.id), Some("idle"));
}

// ───────────────────────── 멈추기: 켜지 않은 세션과 겹친 호출 ─────────────────────────

#[tokio::test]
async fn 켜지_않은_idle_세션도_멈추면_node처럼_compose_down을_부르고_stopped로_저장한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    assert_eq!(snapshot(&engine, &session.id).await["status"], "idle");

    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    assert_eq!(json_of(&response)["status"], "stopped");
    assert_eq!(json_of(&response)["services"][0]["state"], "stopped");
    // Node의 `destroy_sandbox` 단계는 켠 적이 없어도 늘 `down`을 부른다
    let calls = world.calls();
    assert_eq!(calls.iter().filter(|args| is_down(args)).count(), 1, "{calls:?}");
    wait_until("status 이벤트", || tap.types().contains(&"status".to_owned())).await;
    assert_eq!(tap.types(), ["service", "status"]);
    let stored = world.stored(&session.id);
    assert_eq!(stored["snapshot"]["status"], "stopped");
    assert_eq!(work_dirs(&world), 0);
}

#[tokio::test]
async fn 동시에_두_번_멈추면_한_번만_내리고_둘째는_그_끝을_기다려_같은_스냅샷을_받는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("down.sleep", "1")])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let (first, second) = tokio::join!(stop(&engine, &session.id), async {
        // 첫 멈추기가 `down`을 부른 뒤에(멈추는 중일 때) 둘째가 온다
        wait_until("down 호출", || world.calls().iter().any(|args| is_down(args))).await;
        stop(&engine, &session.id).await
    });
    assert_eq!((first.status(), second.status()), (200, 200), "{} / {}", String::from_utf8_lossy(&first.body), String::from_utf8_lossy(&second.body));
    assert_eq!(json_of(&first), json_of(&second));
    assert_eq!(json_of(&second)["status"], "stopped", "둘째가 멈추기가 끝나기 전에 돌아왔습니다");
    assert_eq!(world.calls().iter().filter(|args| is_down(args)).count(), 1, "{:?}", world.calls());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(tap.types(), ["service", "status"], "단계를 두 번 밟았습니다");
}

#[tokio::test]
async fn 요청이_끊겨도_멈추기는_끝까지_돌아_stopped가_되고_멈추는_중으로_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("down.sleep", "0.6")])).await;
    // 요청을 보내고 `down`이 불리면 연결을 끊는다
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    stream.write_all(format!("DELETE /api/sessions/{} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n\r\n", session.id, engine.token).as_bytes()).await.unwrap();
    wait_until("down 호출", || world.calls().iter().any(|args| is_down(args))).await;
    drop(stream);
    wait_until("저장 파일 stopped", || world.stored(&session.id)["snapshot"]["status"] == "stopped").await;
    assert_eq!(snapshot(&engine, &session.id).await["status"], "stopped");
    // 다시 멈추기를 요청하면 이미 멈춘 세션이다(멈추는 중에 갇히지 않았다)
    assert_eq!(stop(&engine, &session.id).await.status(), 200);
    assert_eq!(world.calls().iter().filter(|args| is_down(args)).count(), 1);
}

// ───────────────────────── 멈추기: 켜는 중 ─────────────────────────

#[tokio::test]
async fn 켜는_중_멈추면_늦은_결과가_상태를_바꾸지_않고_stopped로_끝나며_up을_부르지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    // build가 끝나지 않는다(취소를 들으면 죽는 호출)
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.hang", "x")])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let app = engine.app.clone();
    let id = session.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("build 호출", || world.count("build") == 1).await;
    wait_until("starting 저장", || world.stored(&session.id)["snapshot"]["status"] == "starting").await;

    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    assert_eq!(json_of(&response)["status"], "stopped");
    // 켜기를 기다리던 쪽은 멈춘 세션이라는 409를 받는다
    let (status, message, _) = expect_failed(timed("켜기", caller).await.unwrap());
    assert_eq!((status, message.as_str()), (409, "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다"));
    // 코어(켜기 거절)·거울·저장 파일이 모두 stopped
    assert_eq!(engine.app.boot_core_status(&session.id), Some("stopped"));
    assert_eq!(snapshot(&engine, &session.id).await["status"], "stopped");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
    // 늦은 결과가 오지 않는다: 잠시 뒤에도 같다. ready·failed 이벤트가 없고 마지막 상태 이벤트가 stopped다
    tokio::time::sleep(Duration::from_millis(400)).await;
    let statuses: Vec<String> = tap.after_sync().iter().filter(|frame| frame["type"] == "status").map(|frame| frame["status"].as_str().unwrap().to_owned()).collect();
    assert_eq!(statuses, ["starting", "stopped"], "{:?}", tap.after_sync());
    let after = tap.after_sync();
    assert!(after.last().is_some_and(|frame| frame["type"] == "status" && frame["status"] == "stopped"), "{after:?}");
    assert_eq!(snapshot(&engine, &session.id).await["status"], "stopped");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
    // docker: 만들거나 시작하지 않았고 내렸다
    assert_eq!(world.count("up"), 0, "{:?}", world.calls());
    assert_eq!(world.count("down"), 1, "{:?}", world.calls());
    world.kill_hung();
}

#[tokio::test]
async fn 켜기가_취소를_듣지_않고_멈춰_있어도_멈추기는_상한_안에_끝나고_그_켜기가_끝난_뒤_한_번_더_내린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { limits: Some(short_limits()), ..Opts::default() }).await;
    // 준비 뒤 프로세스 기준선 읽기(`compose exec`)가 멈춰 있다. 엔진의 기준선 읽기는 취소를 넘기지 않는다(시간 상한 30초만 있다).
    // (준비 확인의 `compose ps`는 #1545부터 취소를 들어 이 시험의 멈춘 켜기로 쓸 수 없다)
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("exec.app.hang", "x")])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let app = engine.app.clone();
    let id = session.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("멈춘 호출", || world.bin.join("hang.pid").exists()).await;

    let started = std::time::Instant::now();
    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    assert!(started.elapsed() < Duration::from_secs(30), "상한 안에 끝나지 않았습니다: {:?}", started.elapsed());
    assert_eq!(json_of(&response)["status"], "stopped");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
    assert_eq!(world.calls().iter().filter(|args| is_down(args)).count(), 1, "켜기가 멈춰 있는 채 한 번 내렸다");
    // 멈춘 호출이 풀리면(여기서는 죽인다) 켜기가 끝나고, 그 뒤에 한 번 더 내린다
    world.kill_hung();
    let (status, _, _) = expect_failed(timed("켜기", caller).await.unwrap());
    assert_eq!(status, 409);
    wait_until("두 번째 down", || world.calls().iter().filter(|args| is_down(args)).count() == 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // 늦게 끝난 켜기가 거울·저장 파일·이벤트를 바꾸지 않았다
    assert_eq!(snapshot(&engine, &session.id).await["status"], "stopped");
    assert_eq!(snapshot(&engine, &session.id).await["services"][0]["state"], "stopped");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
    let last = tap.after_sync().last().cloned().unwrap();
    assert_eq!(last, json!({"type":"status","status":"stopped"}), "{:?}", tap.after_sync());
}

#[tokio::test]
async fn 멈춘_뒤_늦게_도착한_부팅_네트워크는_스냅샷과_이벤트에_쓰지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { limits: Some(short_limits()), ..Opts::default() }).await;
    // 서비스가 준비된 뒤 읽는 `docker stats`가 느리다: 멈추기가 끝난 뒤에 답이 온다
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("stats.sleep", "1.5")])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let app = engine.app.clone();
    let id = session.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("stats 호출", || world.bin.join("n.stats").exists()).await;
    assert_eq!(stop(&engine, &session.id).await.status(), 200);
    // 켜기가 끝나기를 기다린다(멈춘 세션이라는 409). 그 사이 도착한 알림이 있어도 거울·이벤트에 쓰지 않는다
    expect_failed(timed("켜기", caller).await.unwrap());
    wait_until("두 번째 down", || world.calls().iter().filter(|args| is_down(args)).count() == 2).await;
    let after = snapshot(&engine, &session.id).await;
    assert_eq!(after["status"], "stopped");
    assert!(after.get("bootNetwork").is_none(), "늦게 온 부팅 네트워크가 멈춘 세션의 스냅샷에 쓰였습니다: {after}");
    let events = tap.after_sync();
    assert!(events.iter().all(|frame| frame["type"] != "boot_network"), "{events:?}");
    assert_eq!(events.last().unwrap(), &json!({"type":"status","status":"stopped"}), "{events:?}");
    assert!(world.stored(&session.id)["snapshot"].get("bootNetwork").is_none());
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
}

#[tokio::test]
async fn 켜기가_끝나기_전에_서버가_종료되면_멈춘_세션의_샌드박스도_종료_정리가_내린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { limits: Some(short_limits()), ..Opts::default() }).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("exec.app.hang", "x")])).await;
    let app = engine.app.clone();
    let id = session.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("멈춘 호출", || world.bin.join("hang.pid").exists()).await;
    assert_eq!(stop(&engine, &session.id).await.status(), 200);
    assert_eq!(world.calls().iter().filter(|args| is_down(args)).count(), 1);
    // 켜기가 아직 끝나지 않았다(두 번째 내리기를 맡긴 작업이 기다린다). 세션은 이미 stopped다. 이때 서버가 종료된다
    engine.app.shutdown();
    wait_until("종료 정리의 down", || world.calls().iter().filter(|args| is_down(args)).count() == 2).await;
    let calls = world.calls();
    assert!(calls.iter().filter(|args| is_down(args)).all(|args| args.join(" ").contains(&session.sandbox)), "{calls:?}");
    world.kill_hung();
    let _ = timed("켜기", caller).await;
}

// ───────────────────────── 멈추기: 실패와 패닉 ─────────────────────────

#[tokio::test]
async fn 샌드박스를_내리지_못해도_node처럼_삼키고_멈춘다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("down.code", "1"), ("down.err", "Cannot connect to the Docker daemon\n")])).await;
    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    assert_eq!(json_of(&response)["status"], "stopped");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
    assert_eq!(world.calls().iter().filter(|args| is_down(args)).count(), 1);
    // 응답에 docker의 출력을 싣지 않는다
    assert!(!String::from_utf8_lossy(&response.body).contains("Docker daemon"));
}

#[tokio::test]
async fn 내리는_호출과_터미널_정리가_끝나지_않아도_상한에서_자식을_죽이고_멈춘다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let limits = StopLimits { boot_grace: Duration::from_millis(300), destroy_limit: Duration::from_secs(1) };
    let engine = start_with(&world, Opts { extra_env: vec![("JANGSEUNG_TERMINAL", "container")], limits: Some(limits), ..Opts::default() }).await;
    // 터미널 컨테이너 지우기(`rm`)와 샌드박스 내리기(`down`)가 모두 끝나지 않는다
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("rm.hang", "x"), ("down.hang", "x")])).await;
    let started = std::time::Instant::now();
    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    assert!(started.elapsed() < Duration::from_secs(30), "상한 안에 끝나지 않았습니다: {:?}", started.elapsed());
    assert_eq!(json_of(&response)["status"], "stopped");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
    let calls = world.calls();
    assert_eq!(calls.iter().filter(|args| args.first().map(String::as_str) == Some("rm")).count(), 1, "{calls:?}");
    assert_eq!(calls.iter().filter(|args| is_down(args)).count(), 1, "{calls:?}");
    // 상한을 넘은 호출의 자식은 죽는다(마지막으로 멈춘 호출인 `down`의 PID)
    let pid = std::fs::read_to_string(world.bin.join("hang.pid")).unwrap().trim().to_owned();
    wait_until("멈춘 자식이 죽음", || !std::process::Command::new("kill").args(["-0", &pid]).stderr(std::process::Stdio::null()).status().unwrap().success()).await;
}

#[tokio::test]
async fn 삼키는_단계가_패닉해도_멈추기는_이어_가고_던지는_단계가_패닉하면_500으로_끝나고_다시_멈출_수_있다() {
    let _serial = SERIAL.lock().await;
    // 삼키는 단계(destroy_sandbox)의 패닉: 이어 가서 stopped. docker는 부르지 않았다
    {
        let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
        let engine = start_with(&world, Opts { stop_panic: Some("destroy_sandbox"), ..Opts::default() }).await;
        let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
        let response = stop(&engine, &session.id).await;
        assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
        assert_eq!(json_of(&response)["status"], "stopped");
        assert_eq!(world.count("down"), 0);
    }
    // 던지는 단계(mark_services_stopped)의 패닉: 500, 상태는 그대로, "멈추는 중"을 풀어 다시 멈출 수 있다
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { stop_panic: Some("mark_services_stopped"), ..Opts::default() }).await;
    let session = ready_session(&world, &engine).await;
    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 500, "{}", String::from_utf8_lossy(&response.body));
    assert!(String::from_utf8_lossy(&response.body).contains("내부 오류"));
    assert_eq!(snapshot(&engine, &session.id).await["status"], "ready");
    let again = stop(&engine, &session.id).await;
    assert_eq!(again.status(), 200, "{}", String::from_utf8_lossy(&again.body));
    assert_eq!(json_of(&again)["status"], "stopped");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
}

// ───────────────────────── 멈추기·지우기의 터미널·관문 정리(ADR-279) ─────────────────────────

type Log = Arc<Mutex<Vec<String>>>;

struct FakeTerm {
    log: Log,
}

impl PtyHandle for FakeTerm {
    fn write(&self, data: &[u8]) -> std::io::Result<()> {
        self.log.lock().unwrap().push(format!("write:{}", String::from_utf8_lossy(data)));
        Ok(())
    }
    fn resize(&self, _cols: u16, _rows: u16) -> std::io::Result<()> {
        Ok(())
    }
    fn close(&self) {
        self.log.lock().unwrap().push("close".to_owned());
    }
}

/// 진짜 PTY 없이 열리는 터미널. `hold`가 있으면 `prepare`가 들어갔다고 알리고 풀어 줄 때까지 기다린다(여는 중인 터미널을 만든다)
struct Fake {
    log: Log,
    hold: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}

impl TerminalBackend for Fake {
    fn prepare<'a>(&'a self, target: &'a TerminalTarget, _gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async move {
            if let Some((entered, release)) = &self.hold {
                entered.notify_one();
                release.notified().await;
            }
            Ok(format!("{}-place", target.sandbox_id))
        })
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

fn terminal_target() -> Arc<TerminalTarget> {
    Arc::new(TerminalTarget { sandbox_id: "sb".to_owned(), root: "/work".to_owned(), ..Default::default() })
}

async fn open_fake(engine: &Engine, id: &str) -> Log {
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    engine.app.terminals().open(id, terminal_target(), SizeRequest { cols: Some(80.0), rows: Some(24.0) }, Arc::new(Fake { log: log.clone(), hold: None }), None).await.unwrap();
    log
}

/// 세션의 관문을 띄우고 그 훅 서버의 포트를 돌려준다
async fn open_gateway(engine: &Engine, id: &str) -> u16 {
    let address = engine.app.gateways().ensure(id, start_with_handlers(|| Arc::new(NoHandlers), "127.0.0.1".to_owned())).await.unwrap();
    assert!(connectable(address_port(&address.hook_url)));
    address_port(&address.hook_url)
}

fn address_port(url: &str) -> u16 {
    url.rsplit(':').next().unwrap().parse().unwrap()
}

fn connectable(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(200)).is_ok()
}

async fn assert_gone(engine: &Engine, id: &str, log: &Log, port: u16) {
    assert_eq!(*log.lock().unwrap(), ["close"], "열린 PTY를 한 번 닫아야 한다");
    assert!(engine.app.terminals().presence(id).is_none(), "터미널 칸이 표에 남았다");
    assert!(engine.app.gateways().is_empty(), "관문이 표에 남았다");
    wait_until("관문 포트가 닫힘", || !connectable(port)).await;
}

#[tokio::test]
async fn 멈추면_열린_터미널을_닫고_관문을_닫으며_터미널은_샌드박스를_내리기_전에_닫힌다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = ready_session(&world, &engine).await;
    let log = open_fake(&engine, &session.id).await;
    let port = open_gateway(&engine, &session.id).await;
    // 터미널이 닫힐 때(구독자가 닫힘을 받는 순간) 아직 샌드박스를 내리지 않았어야 한다(`STOP_STEPS`: dispose_terminal이 destroy_sandbox보다 앞이다)
    let downs_at_close = Arc::new(Mutex::new(None));
    let seen = downs_at_close.clone();
    let docker_log = world.bin.join("calls.log");
    let _subscription = engine.app.terminals().subscribe(&session.id, move |message| {
        if let TerminalMessage::Status { state: StatusState::Closed, .. } = message {
            let text = std::fs::read_to_string(&docker_log).unwrap_or_default();
            seen.lock().unwrap().get_or_insert(text.lines().filter(|line| line.contains("down")).count());
        }
        true
    });
    // 구독 직후의 첫 상태(열려 있다)는 닫힘이 아니라 기록하지 않았다
    assert_eq!(*downs_at_close.lock().unwrap(), None);
    assert_eq!(stop(&engine, &session.id).await.status(), 200);
    assert_gone(&engine, &session.id, &log, port).await;
    assert_eq!(*downs_at_close.lock().unwrap(), Some(0), "터미널을 닫기 전에 샌드박스를 내렸다");
    assert_eq!(world.count("down"), 1);
}

#[tokio::test]
async fn 터미널이_열린_세션을_동시에_여러_번_멈춰도_한_번만_닫고_터미널이_없는_세션과_같은_결과다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = ready_session(&world, &engine).await;
    let log = open_fake(&engine, &session.id).await;
    let port = open_gateway(&engine, &session.id).await;
    let (first, second) = tokio::join!(stop(&engine, &session.id), stop(&engine, &session.id));
    assert_eq!((first.status(), second.status()), (200, 200));
    assert_eq!(json_of(&first), json_of(&second));
    assert_gone(&engine, &session.id, &log, port).await;
    assert_eq!(world.count("down"), 1);
    // 터미널도 관문도 없던 세션과 같은 스냅샷 꼴이다
    assert_eq!(json_of(&first)["status"], "stopped");
    // 멈춘 뒤 또 멈춰도(정리할 것이 없다) 같다
    assert_eq!(stop(&engine, &session.id).await.status(), 200);
    assert_eq!(*log.lock().unwrap(), ["close"]);
}

#[tokio::test]
async fn 터미널을_여는_중인_세션을_멈추면_열기가_끝나기를_기다린_뒤_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { limits: Some(short_limits()), ..Opts::default() }).await;
    let session = ready_session(&world, &engine).await;
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let (entered, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    let backend = Arc::new(Fake { log: log.clone(), hold: Some((entered.clone(), release.clone())) });
    let opening = engine.app.terminals().open(&session.id, terminal_target(), SizeRequest { cols: Some(80.0), rows: Some(24.0) }, backend, None);
    let opened = tokio::spawn(opening);
    timed("열기가 prepare에 들어감", entered.notified()).await;
    let engine_ref = Arc::new(engine);
    let stopping = {
        let (engine, id) = (engine_ref.clone(), session.id.clone());
        tokio::spawn(async move { stop(&engine, &id).await.status() })
    };
    // 열고 있는 동안에는 멈추기가 끝나지 않는다(기다리지 않으면 멈춘 뒤에 터미널이 생긴다)
    assert!(tokio::time::timeout(Duration::from_millis(500), async { while !stopping.is_finished() { tokio::time::sleep(Duration::from_millis(10)).await } }).await.is_err(), "열기가 끝나기 전에 멈추기가 끝났다");
    assert!(log.lock().unwrap().is_empty());
    release.notify_one();
    assert_eq!(timed("멈추기", stopping).await.unwrap(), 200);
    assert!(opened.await.unwrap().is_ok());
    assert_eq!(*log.lock().unwrap(), ["close"], "열린 터미널을 닫지 않았다");
    assert!(engine_ref.app.terminals().presence(&session.id).is_none());
}

#[tokio::test]
async fn 터미널을_닫는_작업이_멈추면_멈추기는_500이고_샌드박스를_내리지_않으며_다시_멈출_수_있다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = ready_session(&world, &engine).await;
    let log = open_fake(&engine, &session.id).await;
    // 정리 작업이 여는 일을 기다린 직후 한 번 패닉한다(던지는 단계: Node의 `dispose_terminal`이 던진 것과 같다)
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = armed.clone();
    engine.app.terminals().__set_test_hook(Arc::new(move |point| {
        if point == "dispose_after_wait" && flag.swap(false, Ordering::SeqCst) {
            panic!("시험이 시킨 패닉");
        }
    }));
    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 500, "{}", String::from_utf8_lossy(&response.body));
    assert!(String::from_utf8_lossy(&response.body).contains("터미널"), "{}", String::from_utf8_lossy(&response.body));
    assert_eq!(world.count("down"), 0, "터미널을 못 닫았는데 샌드박스를 내렸다");
    assert_eq!(snapshot(&engine, &session.id).await["status"], "ready");
    assert!(log.lock().unwrap().is_empty());
    // "멈추는 중"으로 갇히지 않았다: 다시 멈추면 닫고 멈춘다
    let again = stop(&engine, &session.id).await;
    assert_eq!(again.status(), 200, "{}", String::from_utf8_lossy(&again.body));
    assert_eq!(*log.lock().unwrap(), ["close"]);
    assert_eq!(json_of(&again)["status"], "stopped");
    assert_eq!(world.count("down"), 1);
}

#[tokio::test]
async fn 관문_닫기_단계가_패닉하면_삼키고_멈추기를_이어_간다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { stop_panic: Some("close_gateway"), ..Opts::default() }).await;
    let session = ready_session(&world, &engine).await;
    let log = open_fake(&engine, &session.id).await;
    let response = stop(&engine, &session.id).await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    assert_eq!(json_of(&response)["status"], "stopped");
    assert_eq!(*log.lock().unwrap(), ["close"], "앞 단계(터미널 정리)는 했다");
    assert_eq!(world.count("down"), 1, "삼키는 단계 뒤의 샌드박스 내리기까지 이어 갔다");
}

#[tokio::test]
async fn 지우기도_터미널과_관문을_닫는다_켜지_못한_failed_세션과_켜지_않은_idle_세션() {
    let _serial = SERIAL.lock().await;
    // failed: 지우기 앞의 멈추기가 닫는다
    {
        let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
        let engine = start(&world).await;
        let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", "실패\n")])).await;
        expect_failed(ensure(&engine, &session.id).await);
        let log = open_fake(&engine, &session.id).await;
        let port = open_gateway(&engine, &session.id).await;
        assert_eq!(delete(&engine, &session.id).await.status(), 200);
        assert_gone(&engine, &session.id, &log, port).await;
        assert!(!session_dir(&world, &session.id).exists());
    }
    // idle: Node는 이 정리를 하지 않아 PTY와 관문이 남는다. 이 엔진은 남기지 않는다
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let log = open_fake(&engine, &session.id).await;
    let port = open_gateway(&engine, &session.id).await;
    assert_eq!(delete(&engine, &session.id).await.status(), 200);
    assert_gone(&engine, &session.id, &log, port).await;
    assert!(!session_dir(&world, &session.id).exists());
}

#[tokio::test]
async fn 터미널도_관문도_없는_세션을_지워도_같다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    assert_eq!(delete(&engine, &session.id).await.status(), 200);
    assert!(engine.app.terminals().presence(&session.id).is_none());
    assert!(engine.app.gateways().is_empty());
    assert!(!session_dir(&world, &session.id).exists());
}

// ───────────────────────── 이름 바꾸기 ─────────────────────────

#[tokio::test]
async fn 이름_바꾸기는_기준_사진_desk_rename과_같은_응답_이벤트_저장을_낸다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let base: Value = serde_json::from_str(RENAME_BASELINE).unwrap();
    let steps = base["http"].as_array().unwrap();
    let step = |name: &str| steps.iter().find(|item| item["step"] == name).unwrap_or_else(|| panic!("기준 사진에 {name}이 없습니다"));
    let patch = |label: &str| format!(r#"{{"label":{}}}"#, serde_json::to_string(label).unwrap());
    let path = format!("/api/sessions/{}", session.id);

    // 기준 사진의 순서: 이름 → 읽기 → 지우기 → 문자열이 아닌 이름(400) → 없는 세션(404) → 다시 정하기
    let r = send(&engine, "PATCH", &path, Some(&patch("주문 목록 작업"))).await;
    assert_eq!((r.status() as u64, json_of(&r)["label"].clone()), (step("이름 바꾸기")["status"].as_u64().unwrap(), step("이름 바꾸기")["body"]["label"].clone()));
    assert_eq!(json_of(&r)["status"], step("이름 바꾸기")["body"]["status"]);
    wait_until("저장된 이름", || world.stored(&session.id)["snapshot"]["label"] == step("저장된 이름")["body"]).await;
    assert_eq!(snapshot(&engine, &session.id).await["label"], step("바뀐 이름 읽기")["body"]["label"]);
    let r = send(&engine, "PATCH", &path, Some(&patch(""))).await;
    assert_eq!(r.status() as u64, step("이름 지우기")["status"].as_u64().unwrap());
    assert!(json_of(&r).get("label").is_none(), "빈 이름은 이름을 지운다: {}", json_of(&r));
    let r = send(&engine, "PATCH", &path, Some(r#"{"label":7}"#)).await;
    assert_eq!((r.status() as u64, json_of(&r)["error"].clone()), (step("문자열이 아닌 이름")["status"].as_u64().unwrap(), step("문자열이 아닌 이름")["body"]["error"].clone()));
    let r = send(&engine, "PATCH", "/api/sessions/no-such-session", Some(&patch("x"))).await;
    assert_eq!((r.status() as u64, json_of(&r)["error"].clone()), (step("없는 세션 이름 바꾸기")["status"].as_u64().unwrap(), step("없는 세션 이름 바꾸기")["body"]["error"].clone()));
    let r = send(&engine, "PATCH", &path, Some(&patch("마지막 이름"))).await;
    assert_eq!(json_of(&r)["label"], step("이름 다시 정하기")["body"]["label"]);

    // 이벤트 열(기준 사진의 `events.platform`에서 `snapshot_sync` 뒤): `label`, 이름 없는 `label`, `label`
    let frames = base["events"]["platform"].as_array().unwrap();
    let sync_at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").unwrap();
    let expected: Vec<Value> = frames[sync_at + 1..].to_vec();
    assert_eq!(expected.len(), 3, "기준 사진의 열이 이 시험이 기대한 모양이 아닙니다: {expected:?}");
    wait_until("label 이벤트 셋", || tap.after_sync().len() >= 3).await;
    assert_eq!(tap.after_sync(), expected);
    // 마지막 저장 파일의 이름도 같다. 상태·docker는 바뀌지 않았다
    wait_until("마지막 이름 저장", || world.stored(&session.id)["snapshot"]["label"] == base["disk"]["sessionJson"]["snapshot"]["label"]).await;
    assert_eq!(snapshot(&engine, &session.id).await["status"], "idle");
    assert!(world.calls().is_empty(), "{:?}", world.calls());
}

#[tokio::test]
async fn 이름은_제어_글자를_빼고_앞뒤_빈칸을_떼며_60자를_넘으면_400이고_멈춘_세션도_바꿀_수_있다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let path = format!("/api/sessions/{}", session.id);
    // JS의 `cleanSessionLabel`: 제어 글자(\u0000-\u001f, \u007f-\u009f)를 빼고 `trim()`(﻿·줄 구분자 포함)
    let r = send(&engine, "PATCH", &path, Some(r#"{"label":"﻿  결제\n화면\u001b[31m\u0085  "}"#)).await;
    assert_eq!(r.status(), 200, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(json_of(&r)["label"], "결제화면[31m");
    // 60자는 되고 61자는 400(이모지도 한 글자)
    let sixty = "가".repeat(60);
    assert_eq!(send(&engine, "PATCH", &path, Some(&format!(r#"{{"label":"{sixty}"}}"#))).await.status(), 200);
    let r = send(&engine, "PATCH", &path, Some(&format!(r#"{{"label":"{sixty}가"}}"#))).await;
    assert_eq!((r.status(), json_of(&r)["error"].clone()), (400, json!("세션 이름은 60자까지입니다")));
    assert_eq!(send(&engine, "PATCH", &path, Some(&format!(r#"{{"label":"{}"}}"#, "😀".repeat(60)))).await.status(), 200);
    assert_eq!(send(&engine, "PATCH", &path, Some(&format!(r#"{{"label":"{}"}}"#, "😀".repeat(61)))).await.status(), 400);
    // 다듬은 뒤에 센다: 제어 글자·빈칸이 길이에 들지 않는다
    assert_eq!(send(&engine, "PATCH", &path, Some(&format!(r#"{{"label":"  {sixty}\u0001  "}}"#))).await.status(), 200);
    // 400은 아무것도 바꾸지 않는다
    assert_eq!(snapshot(&engine, &session.id).await["label"], json!(sixty));
    // 멈춘 세션의 이름도 바꾼다(Node의 `requireSession`은 맵에 있으면 통과한다)
    assert_eq!(stop(&engine, &session.id).await.status(), 200);
    let r = send(&engine, "PATCH", &path, Some(r#"{"label":"멈춘 뒤 이름"}"#)).await;
    assert_eq!((r.status(), json_of(&r)["status"].clone(), json_of(&r)["label"].clone()), (200, json!("stopped"), json!("멈춘 뒤 이름")));
    assert_eq!(world.stored(&session.id)["snapshot"]["label"], "멈춘 뒤 이름");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
}

// ───────────────────────── 지우기 ─────────────────────────

#[tokio::test]
async fn 멈춘_뒤_지우면_표와_세션_폴더가_사라지고_docker를_더_부르지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = ready_session(&world, &engine).await;
    assert_eq!(stop(&engine, &session.id).await.status(), 200);
    let calls = world.calls().len();
    let response = delete(&engine, &session.id).await;
    assert_eq!((response.status(), json_of(&response)), (200, json!({"ok": true})), "{}", String::from_utf8_lossy(&response.body));
    assert_eq!(send(&engine, "GET", &format!("/api/sessions/{}", session.id), None).await.status(), 404);
    assert!(!session_dir(&world, &session.id).exists());
    assert_eq!(world.calls().len(), calls);
    let list = json_of(&send(&engine, "GET", "/api/sessions", None).await);
    assert_eq!(list.as_array().map(Vec::len), Some(0), "{list}");
    // 같은 세션을 다시 지우면 없는 세션이다
    assert_eq!(delete(&engine, &session.id).await.status(), 404);
}

#[tokio::test]
async fn 켠_채_또는_켜는_중에_지우면_409이고_아무것도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = ready_session(&world, &engine).await;
    let tree_before = std::fs::read(world.stored_path(&session.id)).unwrap();
    let response = delete(&engine, &session.id).await;
    assert_eq!((response.status(), json_of(&response)["error"].clone()), (409, json!(DELETE_BUSY)));
    assert!(session_dir(&world, &session.id).exists());
    assert_eq!(std::fs::read(world.stored_path(&session.id)).unwrap(), tree_before);
    assert_eq!(snapshot(&engine, &session.id).await["status"], "ready");
    assert_eq!(world.calls().len(), 0);

    // 켜는 중
    let starting = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.hang", "x")])).await;
    let app = engine.app.clone();
    let id = starting.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("build 호출", || world.count("build") == 1).await;
    let response = delete(&engine, &starting.id).await;
    assert_eq!((response.status(), json_of(&response)["error"].clone()), (409, json!(DELETE_BUSY)));
    assert!(session_dir(&world, &starting.id).exists());
    // 멈춘 뒤에는 지운다
    assert_eq!(stop(&engine, &starting.id).await.status(), 200);
    assert_eq!(delete(&engine, &starting.id).await.status(), 200);
    let _ = timed("켜기", caller).await;
    world.kill_hung();
    assert!(!session_dir(&world, &starting.id).exists());
}

#[tokio::test]
async fn 켜지_않은_idle_세션은_바로_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    assert!(session_dir(&world, &session.id).exists());
    let response = delete(&engine, &session.id).await;
    assert_eq!((response.status(), json_of(&response)), (200, json!({"ok": true})), "{}", String::from_utf8_lossy(&response.body));
    assert!(!session_dir(&world, &session.id).exists());
    assert_eq!(send(&engine, "GET", &format!("/api/sessions/{}", session.id), None).await.status(), 404);
    // Node의 지우기는 idle 세션의 샌드박스를 내리지 않는다
    assert!(world.calls().is_empty(), "{:?}", world.calls());
}

#[tokio::test]
async fn 켜지_못한_failed_세션은_먼저_멈추고_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", "실패\n")])).await;
    expect_failed(ensure(&engine, &session.id).await);
    assert_eq!(snapshot(&engine, &session.id).await["status"], "failed");
    assert_eq!(world.count("down"), 0);
    let response = delete(&engine, &session.id).await;
    assert_eq!((response.status(), json_of(&response)), (200, json!({"ok": true})), "{}", String::from_utf8_lossy(&response.body));
    // 지우기 앞에서 남은 컨테이너를 정리했다
    assert_eq!(world.count("down"), 1, "{:?}", world.calls());
    assert!(!session_dir(&world, &session.id).exists());
    assert_eq!(work_dirs(&world), 0);
}

#[tokio::test]
async fn 지운_뒤에는_늦은_저장이_세션_폴더를_되살리지_못한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { limits: Some(short_limits()), ..Opts::default() }).await;
    // 기준선 읽기가 멈춰 있는 켜기를 멈추고 지운다. 그 켜기가 나중에 끝나도 지운 폴더를 되살리지 않는다
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("exec.app.hang", "x")])).await;
    let app = engine.app.clone();
    let id = session.id.clone();
    let caller = tokio::spawn(async move { app.ensure_booted(&id).await });
    wait_until("멈춘 호출", || world.bin.join("hang.pid").exists()).await;
    assert_eq!(stop(&engine, &session.id).await.status(), 200);
    assert_eq!(delete(&engine, &session.id).await.status(), 200);
    world.kill_hung();
    let _ = timed("켜기", caller).await;
    wait_until("두 번째 down", || world.count("down") == 2).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!session_dir(&world, &session.id).exists(), "지운 세션 폴더가 되살아났습니다");
    assert_eq!(world.session_dir_count(), 0);
}

// ───────────────────────── 권한 ─────────────────────────

#[tokio::test]
async fn 남의_세션은_이름_바꾸기_멈추기_지우기가_403이고_만든_사람과_관리자는_된다() {
    let _serial = SERIAL.lock().await;
    const SECRET: &str = "0123456789abcdef0123456789abcdef-secret";
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { extra_env: vec![("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET), ("JANGSEUNG_AUTH_ADMINS", "root")], ..Opts::default() }).await;
    let as_user = |user: &'static str| -> Vec<(&'static str, &'static str)> { vec![("x-b-studio-proxy-secret", SECRET), ("x-forwarded-user", user)] };
    world.answers(&[("config.out".to_owned(), config_answer(false))]);
    let made = send_as(&engine, "POST", "/api/sessions", &as_user("dev"), Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", String::from_utf8_lossy(&made.body));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    world.reset_docker();
    let path = format!("/api/sessions/{id}");
    let message = "이 세션은 dev님이 만들었습니다. 만든 사람이나 관리자만 바꿀 수 있습니다";
    for (method, target, body) in [("PATCH", path.clone(), Some(r#"{"label":"x"}"#)), ("DELETE", path.clone(), None), ("POST", format!("{path}/delete"), Some("{}"))] {
        let r = send_as(&engine, method, &target, &as_user("eve"), body).await;
        assert_eq!((r.status(), json_of(&r)["error"].clone()), (403, json!(message)), "{method} {target}");
    }
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    assert_eq!(send_as(&engine, "GET", &path, &as_user("eve"), None).await.status(), 200);
    assert_eq!(snapshot_as(&engine, &path, &as_user("dev")).await["status"], "idle");
    // 만든 사람은 바꾼다. 관리자는 멈추고 지운다
    assert_eq!(send_as(&engine, "PATCH", &path, &as_user("dev"), Some(r#"{"label":"내 이름"}"#)).await.status(), 200);
    assert_eq!(send_as(&engine, "DELETE", &path, &as_user("root"), None).await.status(), 200);
    assert_eq!(send_as(&engine, "POST", &format!("{path}/delete"), &as_user("root"), Some("{}")).await.status(), 200);
}

async fn snapshot_as(engine: &Engine, path: &str, headers: &[(&str, &str)]) -> Value {
    json_of(&send_as(engine, "GET", path, headers, None).await)
}

// ───────────────────────── 만드는 중인 세션 ─────────────────────────

#[tokio::test]
async fn 켜기_값이_없는_보관_세션과_없는_세션은_전과_같다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    // 없는 세션: 404. 이름 바꾸기는 본문 검사가 먼저다
    assert_eq!(stop(&engine, "nosuch01").await.status(), 404);
    assert_eq!(delete(&engine, "nosuch01").await.status(), 404);
    assert_eq!(send(&engine, "PATCH", "/api/sessions/nosuch01", Some(r#"{"label":5}"#)).await.status(), 400);
    assert_eq!(send(&engine, "PATCH", "/api/sessions/nosuch01", Some(r#"{"label":"x"}"#)).await.status(), 404);
    assert!(world.calls().is_empty());
}
