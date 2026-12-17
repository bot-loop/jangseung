//! 게이트 호스트의 샌드박스 효과(`gate_effects::EngineGateEffects`의 `stray_processes`·`sync`·`restart`·`stats`·`logs`·`exec`·`exec_with_input`·`endpoint`·`request_service`·`fetch_page`, H6e-2b, ADR-331, #1789)를 본다.
//! 어디에도 잇지 않았다: 시험이 효과를 직접 부른다.
//!
//! 진짜 세션 + 가짜 docker(`vectors/boot-fake-docker.sh`)로 세션을 만들고 켠 뒤 그 세션의 켜기 값으로 효과를 만든다(`EngineApp::live_gate_effects`). HTTP는 시험이 연 127.0.0.1의 임시 포트 서버로 받는다.
//! 모든 폴더는 임시 폴더다. 진짜 docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다. 기대값에 기계에 달린 값을 쓰지 않는다.
//! 열린 쪽(읽지 못한 것이 통과로 이어지는 쪽)·출처·버려짐과 취소·상한을 하나씩 시험으로 묶는다.
#![allow(dead_code, unused_imports)]
mod common;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{screen_project, BootOptions, BootRequest, ReadinessOverride};
use jangseung_server::engine::session_effects::{emit_notice, schedule_persist};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_gateway::{GatewayHandlers, ToolOutcome};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{raw_request, RawResponse};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const INSPECT: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";
const INSPECT_PRIVILEGED: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0,\"Privileged\":true},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";

fn rows() -> String {
    "{\"Service\":\"app\",\"State\":\"running\"}\n{\"Service\":\"b-studio-edge\",\"State\":\"running\"}\n".to_owned()
}

fn success_answers() -> Vec<(String, String)> {
    let pairs: [(&str, String); 9] = [
        ("config.out", "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}".to_owned()),
        ("list.out", "c1\nc2\n".to_owned()),
        ("inspect.out", INSPECT.to_owned()),
        ("statslist.out", "c1\nc2\n".to_owned()),
        ("stats.out", "{\"Name\":\"c1\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"1kB / 2kB\"}\n{\"Name\":\"c2\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"2.5kB / 3kB\"}\n".to_owned()),
        ("state.app.out", "{\"Service\":\"app\",\"State\":\"running\"}\n".to_owned()),
        ("state.b-studio-edge.out", rows()),
        ("port.20000.out", "0.0.0.0:@HTTP@\n".to_owned()),
        ("exec.app.out", "20 500 sleep 100\n3 40 sh\n".to_owned()),
    ];
    pairs.into_iter().map(|(name, text)| (name.to_owned(), text)).collect()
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
    async fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docker = bin.join("docker");
        common::write_executable(&docker, FAKE_DOCKER);
        for _ in 0..500 {
            match std::process::Command::new(&docker).arg("__probe__").env_clear().output() {
                Err(error) if error.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                Err(error) => panic!("가짜 docker를 실행하지 못했습니다: {error}"),
                Ok(_) => break,
            }
        }
        common::write_executable(&bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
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
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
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
            ("JANGSEUNG_USAGE_DIR".to_owned(), self.root.join("usage").to_string_lossy().into_owned()),
        ]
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
        let _ = std::fs::remove_file(self.bin.join("hang.pid"));
        for entry in std::fs::read_dir(&self.bin).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("n.") {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(self.bin.join("http.port"), self.http_port.to_string()).unwrap();
    }

    fn answers(&self, answers: &[(String, String)]) {
        let dir = self.bin.join("ans");
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, text) in answers {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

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

    fn count(&self, word: &str) -> usize {
        self.calls().iter().filter(|args| args.iter().any(|arg| arg == word)).count()
    }

    fn stored(&self, id: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))).unwrap()).unwrap()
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

/// 사용량 감시는 켠 직후 한 번만 돈다(주기를 길게 둔다): 시험 도중에 다음 주기의 docker 호출이 끼어 `mark` 뒤의 호출 수가 바뀌지 않게 한다(#1878)
fn fast_options() -> BootOptions {
    BootOptions { dependency_poll_ms: 20, usage_interval: Duration::from_secs(3600), readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() }, ..BootOptions::default() }
}

async fn start(world: &World, boot_panic: bool) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env();
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let mut app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options());
    if boot_panic {
        app = app.with_boot_panic();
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

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..800 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

struct Session {
    id: String,
    sandbox: String,
}

async fn make_session(world: &World, engine: &Engine, answers: Vec<(String, String)>) -> Session {
    make_session_with_config(world, engine, "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}", answers).await
}

async fn make_session_with_config(world: &World, engine: &Engine, config: &str, answers: Vec<(String, String)>) -> Session {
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

async fn stop(engine: &Engine, id: &str) {
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
}



/// 이벤트 통로를 열어 두고 받은 글을 모은다
struct EventTap {
    got: Arc<std::sync::Mutex<Vec<u8>>>,
    task: tokio::task::JoinHandle<()>,
}

impl EventTap {
    async fn open(engine: &Engine, id: &str) -> EventTap {
        let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
        stream.write_all(format!("GET /api/sessions/{id}/events HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n\r\n", engine.token).as_bytes()).await.unwrap();
        let got = Arc::new(std::sync::Mutex::new(Vec::new()));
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

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.got.lock().unwrap()).into_owned()
    }

    fn frames(&self) -> Vec<Value> {
        self.text().lines().filter_map(|line| line.strip_prefix("data: ")).filter_map(|data| serde_json::from_str(data).ok()).collect()
    }

    /// `snapshot_sync` 뒤에 온 `notice`의 글
    fn notices(&self) -> Vec<String> {
        let frames = self.frames();
        let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].iter().filter(|frame| frame["type"] == "notice").map(|frame| frame["text"].as_str().unwrap_or("").to_owned()).collect()
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

const RELOADED_YAML: &str = "version: 1\nname: renamed\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";

async fn fresh() -> (World, Engine, Session) {
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    (world, engine, session)
}

use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Mutex;

use jangseung_io::gate_host::{ExecOutput, GateEffects, SandboxFailure, ServiceLogs, ServiceRequest, ServiceUsage, PAGE_BODY_CAP, SERVICE_BODY_CAP};
use jangseung_server::engine::gate_effects::EngineGateEffects;
use jangseung_server::engine::gate_sandbox::SandboxLimits;

/// 동기화 확인(`docker run --rm … busybox sh -c <스크립트> sh <파일…>`)을 흉내 내는 조각: 호스트의 실제 파일 해시를 "해시 경로"로 돌려준다(없으면 `MISSING`)
const SYNC_ANSWER: &str = "r=${6%:/project:ro}\nshift 11\nfor f in \"$@\"; do\n  if [ -e \"$r/$f\" ]; then h=$(shasum -a 256 \"$r/$f\" | cut -d ' ' -f 1); else h=MISSING; fi\n  echo \"$h $f\"\ndone\n";
const LOGS: &str = "app-1  | 2026-09-10T11:48:35.123456789Z listening on 3000\napp-1  | 2026-09-10T11:48:36.000000000Z crashed: boom\n";
const BASELINE_SCAN: &str = "20 500 sleep 100\n3 40 sh\n";

async fn booted() -> (World, Engine, Session, EngineGateEffects) {
    let world = World::new().await;
    let engine = start(&world, false).await;
    let answers = with(success_answers(), &[("exec.app.1.out", BASELINE_SCAN), ("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)]);
    let session = make_session(&world, &engine, answers).await;
    engine.app.ensure_booted(&session.id).await.expect("켜기");
    // 켜기가 끝나면 감시 둘이 따로 docker를 부른다: 로그 따라가기(`compose … logs --follow`)와 사용량 감시의 첫 회차(`compose … ps --all --quiet` → `inspect` → `stats`).
    // 이 호출은 켜기가 돌아온 뒤에 도착할 수 있어, 기다리지 않으면 시험의 `mark` 뒤에 세어져 "docker를 부르지 않았다"가 흔들린다(#1878).
    // 두 감시의 첫 호출이 모두 끝날 때까지 기다린 뒤에 돌려준다: 그 뒤의 호출은 하나도 빼지 않고 센다
    watchers_settled(&world, &engine, &session.id).await;
    let fx = engine.app.live_gate_effects(&session.id, "run-1").expect("효과");
    (world, engine, session, fx)
}

/// 켠 뒤의 두 감시가 첫 docker 호출을 모두 했다: `logs --follow`가 적혔고, 사용량 감시의 첫 회차가 끝나 스냅샷에 `usage`가 있다.
/// `stats` 호출이 적혔는지로는 보지 않는다: 켜기의 부팅 네트워크 보고도 같은 `ps --all --quiet` → `inspect` → `stats`를 부른다
async fn watchers_settled(world: &World, engine: &Engine, id: &str) {
    for _ in 0..800 {
        let follow = world.calls().iter().any(|call| call.iter().any(|arg| arg == "logs") && call.iter().any(|arg| arg == "--follow"));
        if follow {
            let response = send(engine, "GET", &format!("/api/sessions/{id}"), None).await;
            assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
            if json_of(&response)["usage"].is_object() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: 감시의 첫 docker 호출(logs --follow, 사용량 첫 회차): {:?}", world.calls());
}

/// 같은 세션·같은 설정에 답만 바꾼다(번호표는 이어진다)
fn answer(world: &World, extra: &[(&str, &str)]) {
    world.answers(&with(with(success_answers(), &[("exec.app.1.out", BASELINE_SCAN), ("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)]), extra));
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("kill").args(["-0", &pid.to_string()]).stderr(std::process::Stdio::null()).status().map(|status| status.success()).unwrap_or(false)
}

fn write_file(root: &std::path::Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// 이 시점까지의 docker 호출 수
fn mark(world: &World) -> usize {
    world.calls().len()
}

fn after(world: &World, before: usize) -> Vec<Vec<String>> {
    world.calls().into_iter().skip(before).collect()
}

/// 이 세션의 compose 호출은 모두 이 세션의 프로젝트 이름(샌드박스 id)으로만 불렀다
fn assert_scoped(world: &World, before: usize, sandbox: &str) {
    for call in after(world, before) {
        if call.first().map(String::as_str) == Some("compose") {
            let at = call.iter().position(|arg| arg == "--project-name").unwrap_or_else(|| panic!("프로젝트 이름이 없다: {call:?}"));
            assert_eq!(call[at + 1], sandbox, "다른 프로젝트를 불렀다: {call:?}");
        }
    }
}

fn failure_of<T: std::fmt::Debug>(result: Result<T, SandboxFailure>) -> SandboxFailure {
    result.expect_err("오류여야 한다")
}

fn limits() -> SandboxLimits {
    SandboxLimits::default()
}

async fn hang_pid(world: &World) -> u32 {
    // 셸의 `echo $$ > 파일`은 빈 파일을 먼저 만들고 쓴다: 줄 끝까지 쓰인 pid를 기다린다(있기만 한 빈 파일을 읽으면 ParseIntError)
    wait_until("docker 자식이 멈춰 있음", || std::fs::read_to_string(world.bin.join("hang.pid")).is_ok_and(|text| text.ends_with('\n') && text.trim().parse::<u32>().is_ok())).await;
    let pid: u32 = std::fs::read_to_string(world.bin.join("hang.pid")).unwrap().trim().parse().unwrap();
    assert!(alive(pid));
    pid
}

// ═════════════════════════ 잇지 않았을 때 ═════════════════════════

#[tokio::test]
async fn 샌드박스를_잇지_않은_효과는_모두_missing이다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, _fx) = booted().await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let fx = EngineGateEffects::new(boot, shared, &session.id, "run-1");
    let before = mark(&world);
    assert!(failure_of(fx.stray_processes(vec!["app".into()]).await).missing);
    assert!(failure_of(fx.sync(vec!["a".into()]).await).missing);
    assert!(failure_of(fx.restart("app".into()).await).missing);
    assert!(failure_of(fx.stats().await).missing);
    assert!(fx.logs("app".into()).await.failure.expect("실패").missing);
    assert!(failure_of(fx.exec("app".into(), vec!["true".into()]).await).missing);
    assert!(failure_of(fx.exec_with_input("app".into(), vec!["true".into()], String::new()).await).missing);
    assert!(failure_of(fx.endpoint("app".into()).await).missing);
    assert!(failure_of(fx.request_service(ServiceRequest { href: "http://127.0.0.1:1/".into(), method: "GET".into(), headers: vec![], body: None }).await).missing);
    assert!(failure_of(fx.fetch_page("http://127.0.0.1:1/".into()).await).missing);
    assert_eq!(mark(&world), before, "잇지 않았는데 docker를 불렀다");
}

// ═════════════════════════ stray_processes ═════════════════════════

#[tokio::test]
async fn 모르는_프로세스만_보고하고_기준선에_있던_것은_보고하지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let before = mark(&world);
    // 기준선(켜기 때 읽은 것)과 같으면 보고가 없다
    assert_eq!(fx.stray_processes(vec!["app".into()]).await.unwrap(), vec![]);
    // 새 프로세스가 생기면 그것만 보고한다
    answer(&world, &[("exec.app.out", "20 500 sleep 100\n3 40 sh\n99 700 node evil.js\n")]);
    let reports = fx.stray_processes(vec!["app".into()]).await.unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].service, "app");
    assert_eq!(reports[0].error, None);
    assert_eq!(reports[0].processes, vec![(99.0, "node evil.js".to_owned())]);
    assert_scoped(&world, before, &session.sandbox);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 같은_pid라도_시작_시각이_다르면_모르는_프로세스다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    answer(&world, &[("exec.app.out", "20 999 sleep 100\n3 40 sh\n")]);
    let reports = fx.stray_processes(vec!["app".into()]).await.unwrap();
    assert_eq!(reports[0].processes, vec![(20.0, "sleep 100".to_owned())]);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 컨테이너_상태를_읽지_못하면_빈_목록이_아니라_오류이고_멈춘_서비스만_건너뛴다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    answer(&world, &[("state.app.out", "이건 JSON이 아니다\n")]);
    let failure = failure_of(fx.stray_processes(vec!["app".into()]).await);
    assert!(!failure.missing);
    answer(&world, &[("state.app.out", "{\"Service\":\"app\",\"State\":\"exited\"}\n"), ("exec.app.out", "99 700 node evil.js\n")]);
    assert_eq!(fx.stray_processes(vec!["app".into()]).await.unwrap(), vec![], "멈춘 서비스는 건너뛴다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 프로세스_확인은_managed_서비스만_부르고_아니면_docker를_부르지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let before = mark(&world);
    for names in [vec!["db"], vec!["-x"], vec!["app", "db"], vec![""], vec!["b-studio-edge"]] {
        let failure = failure_of(fx.stray_processes(names.iter().map(|n| (*n).to_owned()).collect()).await);
        assert!(!failure.missing, "{names:?}");
    }
    assert_eq!(mark(&world), before, "거절하는데 docker를 불렀다: {:?}", after(&world, before));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 프로세스_확인_도중_버려지면_docker_자식이_죽는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    answer(&world, &[("exec.app.hang", "")]);
    let task = tokio::spawn(async move { fx.stray_processes(vec!["app".into()]).await });
    let pid = hang_pid(&world).await;
    task.abort();
    let _ = task.await;
    wait_until("자식 종료", || !alive(pid)).await;
    stop(&engine, &session.id).await;
}

// ═════════════════════════ sync ═════════════════════════

#[tokio::test]
async fn 반영이_확인되면_걸린_시간을_돌려주고_안_됐으면_통과가_아니라_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    write_file(&world.work_dir(&session.id), "app/new.ts", "export {};\n");
    let before = mark(&world);
    let elapsed = fx.sync(vec!["app/new.ts".into()]).await.unwrap();
    assert!(elapsed >= 0.0 && elapsed.is_finite());
    let runs: Vec<Vec<String>> = after(&world, before).into_iter().filter(|call| call.first().map(String::as_str) == Some("run")).collect();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].contains(&"app/new.ts".to_owned()));
    // 컨테이너가 다른 해시를 계속 보이면 시간 상한에서 오류다
    let fx = fx.with_sandbox_limits(SandboxLimits { sync_timeout: Duration::from_millis(300), ..limits() });
    answer(&world, &[("other.sh", ""), ("other.out", "deadbeef app/new.ts\n")]);
    let failure = failure_of(fx.sync(vec!["app/new.ts".into()]).await);
    assert!(!failure.missing);
    // 컨테이너 출력에 줄이 없어도 통과가 아니다
    answer(&world, &[("other.sh", ""), ("other.out", "")]);
    failure_of(fx.sync(vec!["app/new.ts".into()]).await);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 프로젝트_밖으로_나가는_경로는_docker도_부르지_않고_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let before = mark(&world);
    for file in ["../x", "a/../../x", "/etc/passwd", "", "a\0b", "a/.."] {
        failure_of(fx.sync(vec![file.to_owned()]).await);
    }
    assert_eq!(mark(&world), before, "{:?}", after(&world, before));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 반영_확인_도중_버려지면_docker_자식이_죽는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    write_file(&world.work_dir(&session.id), "app/new.ts", "export {};\n");
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    // 다음 `docker run`(반영 확인)만 멈춘다: 세션을 멈출 때 부르는 다른 docker 호출은 멈추지 않게 호출 번호로 짚는다
    let used: usize = std::fs::read_to_string(world.bin.join("n.other")).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0);
    answer(&world, &[(&format!("other.{}.hang", used + 1), "")]);
    let task = tokio::spawn(async move { fx.sync(vec!["app/new.ts".into()]).await });
    let pid = hang_pid(&world).await;
    task.abort();
    let _ = task.await;
    wait_until("자식 종료", || !alive(pid)).await;
    stop(&engine, &session.id).await;
}

// ═════════════════════════ restart ═════════════════════════

fn recreate_calls(world: &World) -> Vec<Vec<String>> {
    world.calls().into_iter().filter(|args| args.iter().any(|arg| arg == "--force-recreate")).collect()
}

#[tokio::test]
async fn 다시_띄우면_준비를_확인하고_기준선을_새로_남긴다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    assert_eq!(engine.app.boot_baselines(&session.id), Some(vec![("app".to_owned(), 2)]));
    answer(&world, &[("exec.app.out", "7 90 node\n")]);
    let before = mark(&world);
    fx.restart("app".into()).await.unwrap();
    let recreated = recreate_calls(&world);
    assert_eq!(recreated.len(), 1, "{recreated:?}");
    assert!(recreated[0].ends_with(&["app".to_owned()]), "{:?}", recreated[0]);
    assert_eq!(engine.app.boot_baselines(&session.id), Some(vec![("app".to_owned(), 1)]), "새 컨테이너의 프로세스가 기준선이어야 한다");
    assert_scoped(&world, before, &session.sandbox);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 다시_만들기가_실패하면_오류이고_기준선은_그대로다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    answer(&world, &[("up.code", "1"), ("up.err", "no space left on device\n")]);
    let failure = failure_of(fx.restart("app".into()).await);
    assert!(failure.message.contains("no space left on device"), "{}", failure.message);
    assert!(!failure.missing);
    assert_eq!(engine.app.boot_baselines(&session.id), Some(vec![("app".to_owned(), 2)]));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn managed가_아니거나_옵션처럼_읽히는_이름은_docker를_부르지_않고_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let before = mark(&world);
    for name in ["db", "-x", "", "b-studio-edge"] {
        failure_of(fx.restart(name.to_owned()).await);
    }
    assert_eq!(mark(&world), before, "{:?}", after(&world, before));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 다시_만드는_도중_버려지면_자식이_죽고_표시를_지워_다음_재시작이_된다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    answer(&world, &[("up.hang", "")]);
    let again = fx.clone();
    let task = tokio::spawn(async move { fx.restart("app".into()).await });
    let pid = hang_pid(&world).await;
    task.abort();
    let _ = task.await;
    wait_until("자식 종료", || !alive(pid)).await;
    // 버려져도 켜기 상태(포트·마스크 표시)를 돌려받아 다음 재시작이 거절되지 않는다
    answer(&world, &[]);
    tokio::time::timeout(Duration::from_secs(60), again.restart("app".into())).await.expect("다음 재시작이 끝나지 않았다").expect("다음 재시작");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 다시_만드는_도중_세션을_멈추면_자식이_죽고_오류로_돌아온다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    answer(&world, &[("up.hang", "")]);
    let task = tokio::spawn(async move { fx.restart("app".into()).await });
    let pid = hang_pid(&world).await;
    stop(&engine, &session.id).await;
    let result = tokio::time::timeout(Duration::from_secs(30), task).await.expect("세션을 멈춰도 끝나지 않았다").unwrap();
    failure_of(result);
    wait_until("자식 종료", || !alive(pid)).await;
}

// ═════════════════════════ stats ═════════════════════════

#[tokio::test]
async fn 자원_사용은_서비스마다_oom과_메모리_상한을_읽는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let inspect = INSPECT.replacen("\"Memory\":0", "\"Memory\":268435456", 1).replacen("\"OOMKilled\":false", "\"OOMKilled\":true", 1);
    answer(&world, &[("inspect.out", &inspect)]);
    let before = mark(&world);
    let usage = fx.stats().await.unwrap();
    let app = usage.iter().find(|row| row.service == "app").expect("app 행");
    assert_eq!(app, &ServiceUsage { service: "app".to_owned(), oom_killed: true, memory_limit_bytes: Some(268_435_456.0) });
    assert_scoped(&world, before, &session.sandbox);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 자원_사용을_읽지_못하면_빈_목록이_아니라_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    answer(&world, &[("statslist.code", "1"), ("statslist.err", "daemon down\n")]);
    failure_of(fx.stats().await);
    answer(&world, &[("inspect.code", "1"), ("inspect.err", "No such object\n")]);
    failure_of(fx.stats().await);
    answer(&world, &[("inspect.out", "이건 JSON이 아니다")]);
    failure_of(fx.stats().await);
    // 컨테이너가 하나도 없으면(managed 서비스가 비어 있음) "OOM 없음"이 아니라 오류다
    answer(&world, &[("statslist.out", "")]);
    let failure = failure_of(fx.stats().await);
    assert!(failure.message.contains("app"), "{}", failure.message);
    stop(&engine, &session.id).await;
}

// ═════════════════════════ logs ═════════════════════════

#[tokio::test]
async fn 로그는_마지막_60줄을_따라가지_않고_읽는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let before = mark(&world);
    let logs: ServiceLogs = fx.logs("app".into()).await;
    assert_eq!(logs, ServiceLogs { lines: vec!["listening on 3000".to_owned(), "crashed: boom".to_owned()], failure: None });
    let calls: Vec<Vec<String>> = after(&world, before).into_iter().filter(|call| call.iter().any(|arg| arg == "logs") && !call.iter().any(|arg| arg == "--follow")).collect();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].windows(2).any(|pair| pair[0] == "--tail" && pair[1] == "60"), "{:?}", calls[0]);
    assert!(!calls[0].iter().any(|arg| arg == "--follow" || arg == "-f"));
    assert_scoped(&world, before, &session.sandbox);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 로그를_읽지_못하거나_넘치면_빈_줄로_성공하지_않고_실패를_함께_돌려준다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    answer(&world, &[("logs.app.code", "1"), ("logs.app.err", "boom\n"), ("logs.app.out", "")]);
    let logs = fx.logs("app".into()).await;
    assert!(logs.failure.is_some(), "{logs:?}");
    // 상한을 넘으면 잘린 줄과 함께 실패다
    answer(&world, &[]);
    let small = fx.clone().with_sandbox_limits(SandboxLimits { stream_limit: 40, ..limits() });
    let logs = small.logs("app".into()).await;
    assert!(logs.failure.is_some(), "{logs:?}");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 로그는_managed_서비스만_읽고_아니면_docker를_부르지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let before = mark(&world);
    for name in ["db", "-x", "", "b-studio-edge"] {
        let logs = fx.logs(name.to_owned()).await;
        assert!(logs.failure.is_some() && logs.lines.is_empty(), "{name}: {logs:?}");
    }
    assert_eq!(mark(&world), before, "{:?}", after(&world, before));
    stop(&engine, &session.id).await;
}

// ═════════════════════════ exec ═════════════════════════

#[tokio::test]
async fn 컨테이너_안_명령은_인자_배열_그대로_이_세션의_프로젝트로만_돌고_종료_코드와_출력을_돌려준다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    answer(&world, &[("exec.app.out", "hello\n"), ("exec.app.err", "warn\n"), ("exec.app.code", "3")]);
    let before = mark(&world);
    let done = fx.exec("app".into(), vec!["sh".into(), "-c".into(), "echo $HOME; rm -rf /".into()]).await.unwrap();
    assert_eq!(done, ExecOutput { exit_code: Some(3), stdout: "hello\n".to_owned(), stderr: "warn\n".to_owned() });
    let calls: Vec<Vec<String>> = after(&world, before).into_iter().filter(|call| call.iter().any(|arg| arg == "exec")).collect();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let at = calls[0].iter().position(|arg| arg == "exec").expect("exec");
    assert_eq!(&calls[0][at..], ["exec", "-T", "app", "sh", "-c", "echo $HOME; rm -rf /"], "셸 문자열로 잇지 않고 인자로 넘겨야 한다");
    assert_scoped(&world, before, &session.sandbox);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 명령은_managed_서비스만_돌고_아니면_docker를_부르지_않고_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let before = mark(&world);
    for name in ["db", "-x", "", "b-studio-edge", "app extra"] {
        failure_of(fx.exec(name.to_owned(), vec!["true".into()]).await);
        failure_of(fx.exec_with_input(name.to_owned(), vec!["true".into()], "x".into()).await);
    }
    failure_of(fx.exec("app".into(), vec![]).await);
    assert_eq!(mark(&world), before, "{:?}", after(&world, before));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 출력이_상한을_넘으면_잘라서_성공하지_않고_오류이고_자식을_끊는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let small = fx.with_sandbox_limits(SandboxLimits { stream_limit: 8, ..limits() });
    answer(&world, &[("exec.app.out", "0123456789ABCDEF\n")]);
    let failure = failure_of(small.exec("app".into(), vec!["true".into()]).await);
    assert!(failure.message.contains('8'), "{}", failure.message);
    // stderr도 같다
    answer(&world, &[("exec.app.err", "0123456789ABCDEF\n")]);
    failure_of(small.exec("app".into(), vec!["true".into()]).await);
    answer(&world, &[("exec.app.out", "작음")]);
    let bigger = small.with_sandbox_limits(SandboxLimits { stream_limit: 100, ..limits() });
    assert!(bigger.exec("app".into(), vec!["true".into()]).await.is_ok());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 명령_도중_버려지면_docker_자식이_죽는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    answer(&world, &[("exec.app.hang", "")]);
    let other = fx.clone();
    let task = tokio::spawn(async move { fx.exec("app".into(), vec!["sleep".into(), "999".into()]).await });
    let pid = hang_pid(&world).await;
    task.abort();
    let _ = task.await;
    wait_until("자식 종료", || !alive(pid)).await;
    // 입력을 넣는 쪽도 같다
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    let task = tokio::spawn(async move { other.exec_with_input("app".into(), vec!["cat".into()], "x".into()).await });
    let pid = hang_pid(&world).await;
    task.abort();
    let _ = task.await;
    wait_until("자식 종료", || !alive(pid)).await;
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 명령_도중_세션을_멈추면_자식이_죽고_성공_출력이_아니라_오류로_돌아온다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    answer(&world, &[("exec.app.hang", "")]);
    let task = tokio::spawn(async move { fx.exec("app".into(), vec!["sleep".into(), "999".into()]).await });
    let pid = hang_pid(&world).await;
    stop(&engine, &session.id).await;
    let result = tokio::time::timeout(Duration::from_secs(30), task).await.expect("세션을 멈춰도 끝나지 않았다").unwrap();
    failure_of(result);
    wait_until("자식 종료", || !alive(pid)).await;
}

#[tokio::test]
async fn 표준_입력은_그대로_들어가고_상한을_넘으면_docker를_부르지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    answer(&world, &[("exec.app.sh", "cat > \"$D/stdin.txt\"\n"), ("exec.app.out", "ok\n")]);
    let text = "첫 줄\n두 번째 줄 'quote' \"dq\" $HOME\n";
    let done = fx.exec_with_input("app".into(), vec!["sh".into(), "-c".into(), "cat".into()], text.to_owned()).await.unwrap();
    assert_eq!(done.exit_code, Some(0));
    assert_eq!(std::fs::read_to_string(world.bin.join("stdin.txt")).unwrap(), text);
    let small = fx.with_sandbox_limits(SandboxLimits { input_limit: 4, ..limits() });
    let before = mark(&world);
    failure_of(small.exec_with_input("app".into(), vec!["cat".into()], "12345".into()).await);
    assert_eq!(mark(&world), before);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 멈춘_세션에서는_모든_샌드박스_효과가_docker를_부르지_않고_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    stop(&engine, &session.id).await;
    let before = mark(&world);
    failure_of(fx.stray_processes(vec!["app".into()]).await);
    failure_of(fx.sync(vec!["a".into()]).await);
    failure_of(fx.restart("app".into()).await);
    failure_of(fx.stats().await);
    assert!(fx.logs("app".into()).await.failure.is_some());
    failure_of(fx.exec("app".into(), vec!["true".into()]).await);
    failure_of(fx.exec_with_input("app".into(), vec!["true".into()], String::new()).await);
    failure_of(fx.endpoint("app".into()).await);
    assert_eq!(mark(&world), before, "{:?}", after(&world, before));
}

// ═════════════════════════ endpoint · HTTP ═════════════════════════

/// 127.0.0.1의 임시 포트에서 받는 시험용 서버. 요청 머리를 모으고, 답은 `reply`가 정한다(`None`이면 답하지 않고 붙들고 있는다)
struct Server {
    port: u16,
    hits: Arc<AtomicUsize>,
    heads: Arc<Mutex<Vec<String>>>,
    closed: Arc<AtomicUsize>,
    writer_ended: Arc<AtomicBool>,
}

enum Reply {
    Raw(Vec<u8>),
    Hang,
    /// 머리글에 큰 `Content-Length`를 적고 끝없이 쓴다(클라이언트가 끊으면 쓰기가 실패해 끝난다)
    Endless,
}

async fn serve_with(reply: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = Server { port, hits: Arc::new(AtomicUsize::new(0)), heads: Arc::new(Mutex::new(Vec::new())), closed: Arc::new(AtomicUsize::new(0)), writer_ended: Arc::new(AtomicBool::new(false)) };
    let (hits, heads, closed, ended) = (server.hits.clone(), server.heads.clone(), server.closed.clone(), server.writer_ended.clone());
    let reply = Arc::new(reply);
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            hits.fetch_add(1, Ordering::SeqCst);
            let (heads, closed, ended, reply) = (heads.clone(), closed.clone(), ended.clone(), reply.clone());
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                // 머리 끝까지, 그리고 Content-Length만큼의 본문까지 읽는다
                loop {
                    let Ok(n) = stream.read(&mut chunk).await else { return };
                    if n == 0 {
                        closed.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                    buffer.extend_from_slice(&chunk[..n]);
                    if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buffer[..at]).into_owned();
                        let want: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                        if buffer.len() >= at + 4 + want {
                            let body = String::from_utf8_lossy(&buffer[at + 4..at + 4 + want]).into_owned();
                            heads.lock().unwrap().push(format!("{head}\r\n\r\n{body}"));
                            break;
                        }
                    }
                }
                let head = heads.lock().unwrap().last().cloned().unwrap_or_default();
                match reply(&head) {
                    Reply::Raw(bytes) => {
                        let _ = stream.write_all(&bytes).await;
                    }
                    Reply::Hang => {
                        // 클라이언트가 끊으면 읽기가 0으로 끝난다
                        loop {
                            match stream.read(&mut chunk).await {
                                Ok(0) | Err(_) => {
                                    closed.fetch_add(1, Ordering::SeqCst);
                                    return;
                                }
                                Ok(_) => {}
                            }
                        }
                    }
                    Reply::Endless => {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 999999999\r\nConnection: close\r\n\r\n").await;
                        let block = vec![b'x'; 65536];
                        for _ in 0..4000 {
                            if stream.write_all(&block).await.is_err() {
                                break;
                            }
                        }
                        ended.store(true, Ordering::SeqCst);
                    }
                }
            });
        }
    });
    server
}

fn raw(status: &str, headers: &str, body: &str) -> Reply {
    Reply::Raw(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len()).into_bytes())
}

fn get(href: &str) -> ServiceRequest {
    ServiceRequest { href: href.to_owned(), method: "GET".to_owned(), headers: vec![], body: None }
}

/// 서버 포트를 edge가 공개한 포트로 알려 주고 주소를 발급받는다
async fn issue(world: &World, fx: &EngineGateEffects, server: &Server) -> String {
    std::fs::write(world.bin.join("http.port"), server.port.to_string()).unwrap();
    let url = fx.endpoint("app".into()).await.unwrap();
    assert_eq!(url, format!("http://127.0.0.1:{}", server.port));
    url
}

#[tokio::test]
async fn 주소는_edge가_공개한_포트이고_managed_서비스만_푼다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let before = mark(&world);
    let url = fx.endpoint("app".into()).await.unwrap();
    assert_eq!(url, format!("http://127.0.0.1:{}", world.http_port));
    let ports: Vec<Vec<String>> = after(&world, before).into_iter().filter(|call| call.iter().any(|arg| arg == "port")).collect();
    assert_eq!(ports.len(), 1);
    assert!(ports[0].ends_with(&["port".to_owned(), "b-studio-edge".to_owned(), "20000".to_owned()]), "{:?}", ports[0]);
    assert_scoped(&world, before, &session.sandbox);
    let before = mark(&world);
    for name in ["db", "-x", "", "b-studio-edge"] {
        failure_of(fx.endpoint(name.to_owned()).await);
    }
    assert_eq!(mark(&world), before);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 주소를_읽지_못하면_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    answer(&world, &[("port.20000.code", "1"), ("port.20000.err", "no such service\n"), ("port.20000.out", "")]);
    failure_of(fx.endpoint("app".into()).await);
    for text in ["이상한 글\n", "0.0.0.0:0\n", "0.0.0.0:70000\n", ""] {
        answer(&world, &[("port.20000.out", text)]);
        failure_of(fx.endpoint("app".into()).await);
    }
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 발급한_주소로만_요청하고_머리와_본문과_요청_줄이_확인한_값에서_나온다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let server = serve_with(|_| raw("201 Created", "Content-Type: text/plain\r\n", "만들었다")).await;
    let url = issue(&world, &fx, &server).await;
    let response = fx
        .request_service(ServiceRequest { href: format!("{url}/a//b?x=1#조각"), method: "POST".into(), headers: vec![("X-Test".into(), "값".into())], body: Some("{\"a\":1}".into()) })
        .await
        .unwrap();
    assert_eq!((response.status, response.text.as_str()), (201, "만들었다"));
    let heads = server.heads.lock().unwrap().clone();
    assert_eq!(heads.len(), 1);
    let lower = heads[0].to_ascii_lowercase();
    assert!(heads[0].starts_with("POST /a//b?x=1 HTTP/1.1\r\n"), "{}", heads[0]);
    assert!(lower.contains(&format!("host: 127.0.0.1:{}\r\n", server.port)), "{}", heads[0]);
    assert!(lower.contains("x-test:"), "{}", heads[0]);
    assert!(heads[0].ends_with("{\"a\":1}"), "{}", heads[0]);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 발급하지_않은_주소와_서비스_밖으로_읽힐_수_있는_주소는_연결하지_않고_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let server = serve_with(|_| raw("200 OK", "", "ok")).await;
    let other = serve_with(|_| raw("200 OK", "", "다른 서버")).await;
    issue(&world, &fx, &server).await;
    let p = server.port;
    let hrefs = [
        format!("http://127.0.0.1:{}/", other.port),
        format!("http://localhost:{p}/"),
        format!("http://127.0.0.1.nip.io:{p}/"),
        format!("http://user@127.0.0.1:{p}/"),
        format!("http://user:pw@127.0.0.1:{p}/"),
        format!("https://127.0.0.1:{p}/"),
        format!("http://[::1]:{p}/"),
        format!("http://0.0.0.0:{p}/"),
        format!("ftp://127.0.0.1:{p}/"),
        "http://127.0.0.1/".to_owned(),
        "http://example.com/".to_owned(),
        "//127.0.0.1/".to_owned(),
        "not a url".to_owned(),
        String::new(),
    ];
    for href in &hrefs {
        failure_of(fx.request_service(get(href)).await);
        failure_of(fx.fetch_page(href.clone()).await);
    }
    assert_eq!(server.hits.load(Ordering::SeqCst), 0, "서비스 밖 주소로 연결했다");
    assert_eq!(other.hits.load(Ordering::SeqCst), 0, "서비스 밖 주소로 연결했다");
    // 발급한 주소는 된다(위 거절이 아무 주소나 막는 것이 아님을 본다)
    assert_eq!(fx.request_service(get(&format!("http://127.0.0.1:{p}/"))).await.unwrap().status, 200);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 리다이렉트는_따라가지_않고_그대로_돌려준다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let outside = serve_with(|_| raw("200 OK", "", "바깥")).await;
    let location = format!("http://127.0.0.1:{}/", outside.port);
    let server = serve_with(move |_| raw("302 Found", &format!("Location: {location}\r\n"), "")).await;
    let url = issue(&world, &fx, &server).await;
    let response = fx.request_service(get(&format!("{url}/go"))).await.unwrap();
    assert_eq!(response.status, 302);
    let page = fx.fetch_page(format!("{url}/go")).await.unwrap();
    assert_eq!(page.status, 302);
    assert_eq!(outside.hits.load(Ordering::SeqCst), 0, "리다이렉트를 따라갔다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 허용하지_않는_요청_머리와_메서드는_연결하지_않고_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let server = serve_with(|_| raw("200 OK", "", "ok")).await;
    let url = issue(&world, &fx, &server).await;
    for (name, value) in [("Host", "evil.example"), ("host", "x"), ("Connection", "upgrade"), ("Content-Length", "0"), ("Transfer-Encoding", "chunked"), ("Upgrade", "websocket"), ("X Bad", "v"), ("X-Ok", "a\r\nInjected: 1")] {
        let request = ServiceRequest { href: format!("{url}/"), method: "GET".into(), headers: vec![(name.to_owned(), value.to_owned())], body: None };
        failure_of(fx.request_service(request).await);
    }
    for method in ["TRACE", "CONNECT", "GET\r\nX: y", "get", ""] {
        failure_of(fx.request_service(ServiceRequest { href: format!("{url}/"), method: method.to_owned(), headers: vec![], body: None }).await);
    }
    assert_eq!(server.hits.load(Ordering::SeqCst), 0);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 본문이_상한을_넘으면_잘라서_성공하지_않고_오류이며_읽는_도중_연결을_끊는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let server = serve_with(|_| raw("200 OK", "", &"가".repeat(2000))).await;
    let url = issue(&world, &fx, &server).await;
    let small = fx.clone().with_sandbox_limits(SandboxLimits { service_body_cap: 1000, page_body_cap: 3000, ..limits() });
    failure_of(small.request_service(get(&format!("{url}/"))).await);
    // 페이지는 자기 상한을 쓴다: 6000바이트 본문이 3000을 넘는다
    failure_of(small.fetch_page(format!("{url}/")).await);
    let page_ok = fx.clone().with_sandbox_limits(SandboxLimits { service_body_cap: 1000, page_body_cap: 7000, ..limits() });
    assert_eq!(page_ok.fetch_page(format!("{url}/")).await.unwrap().text, "가".repeat(2000));
    assert!(page_ok.request_service(get(&format!("{url}/"))).await.is_err(), "서비스 요청은 서비스 상한을 쓴다");
    // 끝나지 않는 본문: 상한에서 읽기를 멈추고 연결을 닫는다
    let endless = serve_with(|_| Reply::Endless).await;
    let url = issue(&world, &fx, &endless).await;
    let small = fx.with_sandbox_limits(SandboxLimits { service_body_cap: 1000, ..limits() });
    failure_of(small.request_service(get(&format!("{url}/"))).await);
    wait_until("서버의 쓰기가 끊김", || endless.writer_ended.load(Ordering::SeqCst)).await;
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 응답을_기다리다_버려지면_연결을_닫는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let server = serve_with(|_| Reply::Hang).await;
    let url = issue(&world, &fx, &server).await;
    let again = fx.clone();
    let href = format!("{url}/");
    let task = { let href = href.clone(); tokio::spawn(async move { fx.request_service(get(&href)).await }) };
    wait_until("서버가 요청을 받음", || server.hits.load(Ordering::SeqCst) == 1 && !server.heads.lock().unwrap().is_empty()).await;
    task.abort();
    let _ = task.await;
    wait_until("연결이 닫힘", || server.closed.load(Ordering::SeqCst) == 1).await;
    let task = tokio::spawn(async move { again.fetch_page(href).await });
    wait_until("두 번째 요청", || server.heads.lock().unwrap().len() == 2).await;
    task.abort();
    let _ = task.await;
    wait_until("두 번째 연결이 닫힘", || server.closed.load(Ordering::SeqCst) == 2).await;
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 다시_띄운_서비스의_옛_주소는_다시_발급받기_전까지_연결하지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let server = serve_with(|_| raw("200 OK", "", "ok")).await;
    let url = issue(&world, &fx, &server).await;
    assert!(fx.request_service(get(&format!("{url}/"))).await.is_ok());
    fx.restart("app".into()).await.unwrap();
    let hits = server.hits.load(Ordering::SeqCst);
    failure_of(fx.request_service(get(&format!("{url}/"))).await);
    assert_eq!(server.hits.load(Ordering::SeqCst), hits, "다시 띄운 뒤 옛 포트로 연결했다");
    issue(&world, &fx, &server).await;
    assert!(fx.request_service(get(&format!("{url}/"))).await.is_ok());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 다시_띄우다_버려져도_옛_주소는_다시_발급받기_전까지_연결하지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let server = serve_with(|_| raw("200 OK", "", "ok")).await;
    let url = issue(&world, &fx, &server).await;
    assert!(fx.request_service(get(&format!("{url}/"))).await.is_ok());
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    answer(&world, &[("up.hang", "")]);
    let again = fx.clone();
    let task = tokio::spawn(async move { fx.restart("app".into()).await });
    let pid = hang_pid(&world).await;
    task.abort();
    let _ = task.await;
    wait_until("자식 종료", || !alive(pid)).await;
    // 끝까지 가지 못한 재시작도 옛 포트의 발급을 지운다
    let hits = server.hits.load(Ordering::SeqCst);
    failure_of(again.request_service(get(&format!("{url}/"))).await);
    assert_eq!(server.hits.load(Ordering::SeqCst), hits);
    stop(&engine, &session.id).await;
}
