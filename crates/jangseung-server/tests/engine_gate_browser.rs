//! 게이트 호스트의 화면 확인·산출물 저장·부하 효과(`gate_effects::EngineGateEffects`의 `run_browser`·`saves_artifacts`·`save_artifact`·`load_supported`·`run_load`, H6e-2c, ADR-333, #1794)를 본다.
//! 어디에도 잇지 않았다: 시험이 효과를 직접 부른다.
//!
//! 진짜 세션 + 가짜 docker(`vectors/boot-fake-docker.sh`)로 세션을 만들고 켠 뒤 그 세션의 켜기 값으로 효과를 만든다(`EngineApp::live_gate_effects`).
//! **진짜 Chromium을 띄우지 않는다**: 화면 확인 러너는 `with_browser`로 가짜를 꽂는다(러너에 넘어간 입력을 기록하고 정해 둔 결과를 돌려준다). 부하 러너는 가짜 docker가 `run`·`info`·`rm`에 답한다.
//! 모든 폴더는 임시 폴더다. 진짜 docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다. 기대값에 기계에 달린 값을 쓰지 않는다.
//! 열린 쪽(재지 못한 것이 통과로 이어지는 쪽)·주소·산출물 경로·버려짐과 취소·상한을 하나씩 시험으로 묶는다.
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

use jangseung_guard::js_json::{self, JsValue};
use jangseung_io::browser::{BrowserRunInput, BrowserRunOutput as IoOutput, BrowserStepAction, BrowserStepRecord, RunError};
use jangseung_io::container_verify::Cancel;
use jangseung_io::gate_host::{BrowserFailure, BrowserRunRequest, LoadRequest};
use jangseung_server::engine::gate_browser::BrowserRunner;

fn failure_of<T: std::fmt::Debug>(result: Result<T, SandboxFailure>) -> SandboxFailure {
    result.expect_err("오류여야 한다")
}

fn mark(world: &World) -> usize {
    world.calls().len()
}

async fn hang_pid(world: &World) -> u32 {
    // 셸의 `echo $$ > 파일`은 빈 파일을 먼저 만들고 쓴다: 줄 끝까지 쓰인 pid를 기다린다(있기만 한 빈 파일을 읽으면 ParseIntError)
    wait_until("docker 자식이 멈춰 있음", || std::fs::read_to_string(world.bin.join("hang.pid")).is_ok_and(|text| text.ends_with('\n') && text.trim().parse::<u32>().is_ok())).await;
    let pid: u32 = std::fs::read_to_string(world.bin.join("hang.pid")).unwrap().trim().parse().unwrap();
    assert!(alive(pid));
    pid
}

// ═════════════════════════ 가짜 러너 ═════════════════════════

/// 러너에 넘어간 입력 중 시험이 보는 것
#[derive(Debug, Clone)]
struct Seen {
    url: String,
    viewport: (u32, u32),
    allowed: Option<Vec<String>>,
    labels: Vec<String>,
    actions: Vec<String>,
    viewport_script: Option<String>,
    viewport_texts: Vec<String>,
    capture: bool,
    measure_load: bool,
    executables: Vec<String>,
    media_script: String,
    open_label: String,
}

type Log = Arc<Mutex<Vec<Seen>>>;

fn describe(action: &BrowserStepAction) -> String {
    match action {
        BrowserStepAction::Click(s) => format!("click:{s}"),
        BrowserStepAction::Fill { selector, text } => format!("fill:{selector}={text}"),
        BrowserStepAction::Press(k) => format!("press:{k}"),
        BrowserStepAction::WaitFor(s) => format!("waitFor:{s}"),
        BrowserStepAction::None => "none".to_owned(),
    }
}

fn record(input: &BrowserRunInput) -> Seen {
    Seen {
        url: input.url.clone(),
        viewport: input.viewport,
        allowed: input.allowed_origins.clone(),
        labels: input.steps.iter().map(|s| s.label.clone()).collect(),
        actions: input.steps.iter().map(|s| describe(&s.action)).collect(),
        viewport_script: input.viewport_script.clone(),
        viewport_texts: input.viewport_texts.clone(),
        capture: input.capture,
        measure_load: input.measure_load,
        executables: input.executables.clone(),
        media_script: input.media_error_script.clone(),
        open_label: input.open_label.clone(),
    }
}

fn step(label: &str, ok: bool) -> BrowserStepRecord {
    BrowserStepRecord { label: label.to_owned(), ok, detail: None, screenshot: None }
}

fn good_output() -> IoOutput {
    IoOutput {
        status: Some(200),
        text: "주문 목록".to_owned(),
        page_errors: vec![],
        console_errors: vec!["c".to_owned()],
        failed_requests: vec![],
        media_errors: vec![],
        blocked_requests: vec!["http://evil.test/x".to_owned()],
        horizontal_overflow_px: 3.0,
        viewport_texts_json: None,
        load_ms: None,
        steps: vec![step("open /", true)],
    }
}

fn runner_with(log: &Log, reply: impl Fn() -> Result<IoOutput, RunError> + Send + Sync + 'static) -> BrowserRunner {
    let log = log.clone();
    Arc::new(move |input, _cancel| {
        log.lock().unwrap().push(record(&input));
        let result = reply();
        Box::pin(async move { result })
    })
}

fn browser_fx(fx: EngineGateEffects, log: &Log, reply: impl Fn() -> Result<IoOutput, RunError> + Send + Sync + 'static) -> EngineGateEffects {
    fx.with_browser(Some(vec!["/fake/chromium".to_owned()]), runner_with(log, reply))
}

fn new_log() -> Log {
    Arc::new(Mutex::new(Vec::new()))
}

fn request(base: &str, path: &str) -> BrowserRunRequest {
    BrowserRunRequest { href: format!("{base}{path}"), viewport: None, viewport_texts: None, steps: None, measure_load: false, capture: false, allowed_origins: vec![base.to_owned()] }
}

fn json(text: &str) -> Option<JsValue> {
    Some(js_json::parse(text).unwrap())
}

fn browser_failure(result: Result<jangseung_io::gate_host::BrowserRunOutput, BrowserFailure>) -> BrowserFailure {
    result.expect_err("오류여야 한다")
}

fn message_of(failure: &BrowserFailure) -> String {
    match failure {
        BrowserFailure::Unavailable(m) => m.clone(),
        BrowserFailure::StepFailed { message, .. } => message.clone(),
        BrowserFailure::Failed(f) => f.message.clone(),
    }
}

// ═════════════════════════ 화면 확인 ═════════════════════════

#[tokio::test]
async fn 화면_확인은_발급한_주소만_열고_러너에_허용_출처를_목록으로_넘기고_결과를_판정이_읽는_모양으로_돌려준다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let base = fx.endpoint("app".into()).await.unwrap();
    let log = new_log();
    let fx = browser_fx(fx, &log, || Ok(good_output()));
    let mut req = request(&base, "/orders?x=1");
    req.capture = true;
    let out = fx.run_browser(req).await.expect("확인");
    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].url, format!("{base}/orders?x=1"));
    assert_eq!(seen[0].allowed, Some(vec![base.clone()]), "허용 출처는 늘 목록이다(None=제한 없음 이 아니다)");
    assert_eq!(seen[0].viewport, (1280, 800));
    assert_eq!(seen[0].executables, vec!["/fake/chromium".to_owned()]);
    assert!(seen[0].capture);
    assert_eq!(seen[0].open_label, "open /orders");
    assert!(seen[0].media_script.contains("__bStudioMediaError__"));
    let f = &out.fields;
    assert_eq!(f.prop("status"), Some(&JsValue::Num(200.0)));
    assert_eq!(f.prop("text").and_then(JsValue::as_str), Some("주문 목록"));
    assert_eq!(f.prop("consoleErrors"), Some(&JsValue::Arr(vec![JsValue::str("c")])));
    assert_eq!(f.prop("horizontalOverflowPx"), Some(&JsValue::Num(3.0)));
    assert!(f.prop("viewportTexts").is_none() && f.prop("loadMs").is_none());
    assert_eq!(out.blocked_requests, vec!["http://evil.test/x".to_owned()]);
    assert_eq!(out.steps.len(), 1);
    stop(&engine, &session.id).await;
    let _ = world;
}

#[tokio::test]
async fn 발급하지_않은_주소는_러너를_부르지_않고_닫는다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session, fx) = booted().await;
    let base = fx.endpoint("app".into()).await.unwrap();
    let port: u16 = base.rsplit(':').next().unwrap().parse().unwrap();
    let log = new_log();
    let fx = browser_fx(fx, &log, || Ok(good_output()));
    let other = port.wrapping_add(1).max(2);
    for href in [
        format!("http://127.0.0.1:{other}/"),
        format!("http://localhost:{port}/"),
        format!("http://127.0.0.2:{port}/"),
        format!("http://[::1]:{port}/"),
        format!("https://127.0.0.1:{port}/"),
        format!("http://user:pw@127.0.0.1:{port}/"),
        "http://127.0.0.1/".to_owned(),
        "http://example.com/".to_owned(),
        "file:///etc/passwd".to_owned(),
        "javascript:alert(1)".to_owned(),
        "not a url".to_owned(),
    ] {
        let mut req = request(&base, "/");
        req.href = href.clone();
        let failure = browser_failure(fx.run_browser(req).await);
        assert!(matches!(failure, BrowserFailure::Failed(_)), "{href}: {failure:?}");
    }
    assert!(log.lock().unwrap().is_empty(), "거절하는데 러너를 불렀다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 허용_출처는_발급한_출처_꼴만이고_여는_주소의_출처를_덮어야_한다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session, fx) = booted().await;
    let base = fx.endpoint("app".into()).await.unwrap();
    let port: u16 = base.rsplit(':').next().unwrap().parse().unwrap();
    let log = new_log();
    let fx = browser_fx(fx, &log, || Ok(good_output()));
    let other = port.wrapping_add(1).max(2);
    let cases: Vec<(&str, Vec<String>)> = vec![
        ("발급 밖 포트", vec![base.clone(), format!("http://127.0.0.1:{other}")]),
        ("다른 호스트", vec![base.clone(), "http://example.com".to_owned()]),
        ("https", vec![base.clone(), format!("https://127.0.0.1:{port}")]),
        ("경로가 붙음", vec![format!("{base}/x")]),
        ("쿼리가 붙음", vec![format!("{base}?x=1")]),
        ("조각이 붙음", vec![format!("{base}#x")]),
        ("사용자 정보", vec![format!("http://u@127.0.0.1:{port}")]),
        ("목록이 비었다", vec![]),
        ("여는 주소의 출처가 없다", vec![format!("http://127.0.0.1:{other}")]),
    ];
    for (what, origins) in cases {
        let mut req = request(&base, "/");
        req.allowed_origins = origins;
        let failure = browser_failure(fx.run_browser(req).await);
        assert!(matches!(failure, BrowserFailure::Failed(_)), "{what}: {failure:?}");
    }
    assert!(log.lock().unwrap().is_empty(), "거절하는데 러너를 불렀다");
    // 같은 출처를 두 번 적어도(끝의 `/` 포함) 하나로 묶어 연다
    let mut req = request(&base, "/");
    req.allowed_origins = vec![base.clone(), format!("{base}/")];
    fx.run_browser(req).await.expect("확인");
    assert_eq!(log.lock().unwrap()[0].allowed, Some(vec![base.clone()]));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 선언한_단계와_뷰포트와_첫_화면_글자를_러너_입력으로_옮긴다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session, fx) = booted().await;
    let base = fx.endpoint("app".into()).await.unwrap();
    let log = new_log();
    let fx = browser_fx(fx, &log, || {
        let mut out = good_output();
        out.viewport_texts_json = Some(r#"{"width":390,"height":844,"findings":[{"text":"주문","visible":true}]}"#.to_owned());
        out.load_ms = Some(123.0);
        out.steps = vec![step("open /", true), step("click #a", true), step("fill #b", true), step("press Enter", true), step("waitFor .c", true), step("click #d", true)];
        Ok(out)
    });
    let mut req = request(&base, "/");
    req.viewport = json(r#"{"width":390,"height":844}"#);
    req.viewport_texts = Some(vec!["주문".to_owned(), "a\"b".to_owned()]);
    req.measure_load = true;
    // click이 있으면 fill보다 먼저, 동작이 없는 칸도 그대로 넘긴다(러너가 단계 오류로 낸다)
    req.steps = json(r##"[{"click":"#a"},{"fill":{"selector":"#b","text":"x"}},{"press":"Enter"},{"waitFor":".c"},{"click":"#d","press":"Tab"}]"##);
    let out = fx.run_browser(req).await.expect("확인");
    let seen = log.lock().unwrap()[0].clone();
    assert_eq!(seen.viewport, (390, 844));
    assert_eq!(seen.labels, vec!["click #a", "fill #b", "press Enter", "waitFor .c", "click #d"]);
    assert_eq!(seen.actions, vec!["click:#a", "fill:#b=x", "press:Enter", "waitFor:.c", "click:#d"]);
    assert_eq!(seen.viewport_texts, vec!["주문".to_owned(), "a\"b".to_owned()]);
    let script = seen.viewport_script.expect("스크립트");
    assert!(script.ends_with(r#"(["주문","a\"b"])"#), "{}", &script[script.len().saturating_sub(60)..]);
    assert!(seen.measure_load);
    assert_eq!(out.fields.prop("loadMs"), Some(&JsValue::Num(123.0)));
    assert_eq!(out.fields.prop("viewportTexts").and_then(|r| r.prop("width")), Some(&JsValue::Num(390.0)));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 모양이_틀린_뷰포트와_단계는_러너를_부르지_않고_닫는다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session, fx) = booted().await;
    let base = fx.endpoint("app".into()).await.unwrap();
    let log = new_log();
    let fx = browser_fx(fx, &log, || Ok(good_output()));
    for viewport in [r#"{"width":100,"height":800}"#, r#"{"width":1280,"height":5000}"#, r#"{"width":1280.5,"height":800}"#, r#"{"width":"1280","height":800}"#, r#"{"height":800}"#, r#"[]"#] {
        let mut req = request(&base, "/");
        req.viewport = json(viewport);
        assert!(matches!(browser_failure(fx.run_browser(req).await), BrowserFailure::Failed(_)), "{viewport}");
    }
    for steps in [r#"{"click":"a"}"#, r#"["a"]"#, r#"[{"click":1}]"#, r#"[{"fill":"x"}]"#, r#"[{"fill":{"text":"x"}}]"#, r#"[{"fill":{"selector":"a","text":3}}]"#] {
        let mut req = request(&base, "/");
        req.steps = json(steps);
        assert!(matches!(browser_failure(fx.run_browser(req).await), BrowserFailure::Failed(_)), "{steps}");
    }
    let mut req = request(&base, "/");
    req.steps = Some(JsValue::Arr((0..201).map(|_| js_json::parse(r#"{"click":"a"}"#).unwrap()).collect()));
    assert!(matches!(browser_failure(fx.run_browser(req).await), BrowserFailure::Failed(_)), "단계 상한");
    assert!(log.lock().unwrap().is_empty());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 재지_못한_것은_빈_성공이_아니라_오류다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session, fx) = booted().await;
    let base = fx.endpoint("app".into()).await.unwrap();
    let log = new_log();
    let mut cases: Vec<(&str, Box<dyn Fn() -> IoOutput + Send + Sync>, Box<dyn Fn(&mut BrowserRunRequest) + Send + Sync>)> = Vec::new();
    cases.push(("첫 화면 글자를 달랬는데 보고서가 없음", Box::new(good_output), Box::new(|r| r.viewport_texts = Some(vec!["a".to_owned()]))));
    cases.push((
        "첫 화면 글자 보고서가 JSON이 아님",
        Box::new(|| IoOutput { viewport_texts_json: Some("not json".to_owned()), ..good_output() }),
        Box::new(|r| r.viewport_texts = Some(vec!["a".to_owned()])),
    ));
    cases.push((
        "첫 화면 글자 보고서가 객체가 아님",
        Box::new(|| IoOutput { viewport_texts_json: Some("[]".to_owned()), ..good_output() }),
        Box::new(|r| r.viewport_texts = Some(vec!["a".to_owned()])),
    ));
    cases.push(("로드 시간을 달랬는데 값이 없음", Box::new(good_output), Box::new(|r| r.measure_load = true)));
    cases.push(("로드 시간이 NaN", Box::new(|| IoOutput { load_ms: Some(f64::NAN), ..good_output() }), Box::new(|r| r.measure_load = true)));
    cases.push(("가로 넘침이 NaN", Box::new(|| IoOutput { horizontal_overflow_px: f64::NAN, ..good_output() }), Box::new(|_| {})));
    cases.push(("단계 기록이 모자람", Box::new(|| IoOutput { steps: vec![], ..good_output() }), Box::new(|_| {})));
    cases.push(("단계 기록이 선언보다 적음", Box::new(good_output), Box::new(|r| r.steps = json(r##"[{"click":"#a"}]"##))));
    cases.push(("단계 기록이 선언보다 많음", Box::new(|| IoOutput { steps: vec![step("open /", true), step("click #a", true)], ..good_output() }), Box::new(|_| {})));
    cases.push(("화면 글자가 상한을 넘음", Box::new(|| IoOutput { text: "가".repeat(3 * 1024 * 1024), ..good_output() }), Box::new(|_| {})));
    cases.push((
        "스크린샷 한 장이 상한을 넘음",
        Box::new(|| IoOutput { steps: vec![BrowserStepRecord { label: "open /".into(), ok: true, detail: None, screenshot: Some(vec![0; 16 * 1024 * 1024 + 1]) }], ..good_output() }),
        Box::new(|_| {}),
    ));
    for (what, make, tweak) in cases {
        let output = Arc::new(make);
        let reply = output.clone();
        let fx = browser_fx(fx.clone(), &log, move || Ok(reply()));
        let mut req = request(&base, "/");
        tweak(&mut req);
        let failure = browser_failure(fx.run_browser(req).await);
        assert!(matches!(failure, BrowserFailure::Failed(_)), "{what}: {failure:?}");
        assert!(!message_of(&failure).is_empty(), "{what}");
    }
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 러너의_실패_종류를_호스트가_읽는_종류로_옮긴다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session, fx) = booted().await;
    let base = fx.endpoint("app".into()).await.unwrap();
    // RunError는 Clone이 아니라 만들어 넘긴다
    let make = |kind: &'static str| {
        let fx = fx.clone().with_browser(Some(vec!["/fake".into()]), Arc::new(move |_input, _cancel| {
            Box::pin(async move {
                Err(match kind {
                    "unavailable" => RunError::Unavailable("브라우저 없음".to_owned()),
                    "failed" => RunError::Failed("이동 실패".to_owned()),
                    "none" => RunError::StepWithoutAction("1번째 단계에 동작이 없습니다".to_owned()),
                    "step" => RunError::StepFailed { message: "1번째 단계 실패".to_owned(), steps: vec![step("open /", true), step("click #a", false)] },
                    _ => RunError::Aborted,
                })
            })
        }));
        let req = request(&base, "/");
        async move { fx.run_browser(req).await }
    };
    assert_eq!(browser_failure(make("unavailable").await), BrowserFailure::Unavailable("브라우저 없음".to_owned()));
    let failed = browser_failure(make("failed").await);
    assert!(matches!(&failed, BrowserFailure::Failed(f) if f.message == "이동 실패" && !f.missing && !f.platform), "{failed:?}");
    let none = browser_failure(make("none").await);
    assert!(matches!(&none, BrowserFailure::Failed(f) if f.message.contains("동작이 없습니다")), "동작 없는 단계는 단계 실패로 감싸지 않는다: {none:?}");
    match browser_failure(make("step").await) {
        BrowserFailure::StepFailed { message, steps } => {
            assert_eq!(message, "1번째 단계 실패");
            assert_eq!(steps.len(), 2);
            assert!(!steps[1].ok);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(browser_failure(make("aborted").await), BrowserFailure::Failed(_)));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 러너가_패닉하면_성공이_아니라_플랫폼_오류다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session, fx) = booted().await;
    let base = fx.endpoint("app".into()).await.unwrap();
    let fx = fx.with_browser(Some(vec!["/fake".into()]), Arc::new(|_input, _cancel| Box::pin(async { panic!("러너가 죽었다") })));
    let failure = browser_failure(fx.run_browser(request(&base, "/")).await);
    assert!(matches!(&failure, BrowserFailure::Failed(f) if f.platform && !f.missing), "{failure:?}");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 효과가_버려지면_러너에_취소가_가고_세션이_멈추면_오류다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session, fx) = booted().await;
    let base = fx.endpoint("app".into()).await.unwrap();
    let cancelled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (c, s) = (cancelled.clone(), started.clone());
    let waiting: BrowserRunner = Arc::new(move |_input, cancel: Arc<Cancel>| {
        let (c, s) = (c.clone(), s.clone());
        Box::pin(async move {
            s.fetch_add(1, Ordering::SeqCst);
            cancel.cancelled().await;
            c.fetch_add(1, Ordering::SeqCst);
            Err(RunError::Aborted)
        })
    });
    let fx = fx.with_browser(Some(vec!["/fake".into()]), waiting);
    // 버려짐: 호스트가 시간 상한으로 Future를 버리는 것과 같다
    let dropped = tokio::time::timeout(Duration::from_millis(300), fx.run_browser(request(&base, "/"))).await;
    assert!(dropped.is_err(), "끝나지 않아야 한다");
    wait_until("러너가 취소를 받음", || cancelled.load(Ordering::SeqCst) == 1).await;
    // 세션 종료 신호: 효과가 직접 보고 오류로 끝난다
    let again = fx.clone();
    let base2 = base.clone();
    let task = tokio::spawn(async move { again.run_browser(request(&base2, "/")).await });
    wait_until("두 번째 러너 시작", || started.load(Ordering::SeqCst) == 2).await;
    stop(&engine, &session.id).await;
    let result = tokio::time::timeout(Duration::from_secs(20), task).await.expect("멈춘 뒤 끝나야 한다").unwrap();
    assert!(matches!(browser_failure(result), BrowserFailure::Failed(_)));
    wait_until("두 번째 러너도 취소를 받음", || cancelled.load(Ordering::SeqCst) == 2).await;
    // 멈춘 세션에서는 시작하지도 않는다
    let n = started.load(Ordering::SeqCst);
    assert!(matches!(browser_failure(fx.run_browser(request(&base, "/")).await), BrowserFailure::Failed(_)));
    assert_eq!(started.load(Ordering::SeqCst), n);
}

#[tokio::test]
async fn 샌드박스를_잇지_않은_효과는_화면_확인과_부하와_저장이_모두_missing이다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, _fx) = booted().await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let fx = EngineGateEffects::new(boot, shared, &session.id, "run-1");
    let before = mark(&world);
    let failure = browser_failure(fx.run_browser(request("http://127.0.0.1:1", "/")).await);
    assert!(matches!(&failure, BrowserFailure::Failed(f) if f.missing), "{failure:?}");
    assert!(!fx.saves_artifacts());
    assert!(failure_of(fx.save_artifact("a".into(), png(10)).await).missing);
    assert!(fx.load_supported().expect_err("오류").missing);
    assert!(failure_of(fx.run_load(load_request("app")).await).missing);
    assert_eq!(mark(&world), before);
    stop(&engine, &session.id).await;
}

// ═════════════════════════ 산출물 저장 ═════════════════════════

fn png(extra: usize) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend(std::iter::repeat(7u8).take(extra));
    bytes
}

fn artifact_root(world: &World, id: &str) -> PathBuf {
    world.work_dir(id).join(".git/b-studio/artifacts")
}

#[tokio::test]
async fn 산출물은_세션_폴더의_산출물_폴더_안에_순번과_걸러낸_이름으로만_저장된다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    assert!(fx.saves_artifacts());
    let first = fx.save_artifact("홈 화면 1. open /".into(), png(5)).await.unwrap();
    assert_eq!(first, "run-1/001-홈-화면-1.-open.png");
    let second = fx.save_artifact("../../etc/passwd".into(), png(5)).await.unwrap();
    assert_eq!(second, "run-1/002-etc-passwd.png");
    let root = artifact_root(&world, &session.id);
    let file = root.join("run-1/001-홈-화면-1.-open.png");
    assert_eq!(std::fs::read(&file).unwrap(), png(5));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(root.join("run-1")).unwrap().permissions().mode() & 0o777, 0o700);
    // 산출물 폴더 밖에는 아무것도 생기지 않았다
    let mut names: Vec<String> = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, vec!["run-1".to_owned()]);
    assert!(!world.work_dir(&session.id).join("etc").exists());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 산출물은_png가_아니거나_상한을_넘으면_쓰지_않고_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    assert!(!failure_of(fx.save_artifact("a".into(), b"<html>".to_vec()).await).missing);
    assert!(!failure_of(fx.save_artifact("a".into(), vec![]).await).missing);
    let too_big = png(50 * 1024 * 1024);
    assert!(too_big.len() > 50 * 1024 * 1024);
    assert!(!failure_of(fx.save_artifact("a".into(), too_big).await).missing);
    assert!(!artifact_root(&world, &session.id).exists(), "거절했는데 폴더를 만들었다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 실행_식별자가_점이면_폴더를_벗어나지_않고_run으로_저장한다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, _fx) = booted().await;
    for run_id in ["..", ".", "../..", ""] {
        let fx = engine.app.live_gate_effects(&session.id, run_id).expect("효과");
        let id = fx.save_artifact("x".into(), png(1)).await.unwrap();
        assert!(id.starts_with("run/"), "{run_id:?}: {id}");
    }
    assert!(artifact_root(&world, &session.id).join("run").is_dir());
    assert!(!world.work_dir(&session.id).join(".git/b-studio/001-x.png").exists());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 산출물_폴더나_실행_폴더가_링크이면_따라가지_않고_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let outside = tempfile::Builder::new().prefix("bs-out").tempdir_in("/tmp").unwrap();
    let work = world.work_dir(&session.id);
    // ① 실행 폴더가 링크
    let root = artifact_root(&world, &session.id);
    std::fs::create_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("run-1")).unwrap();
    assert!(!failure_of(fx.save_artifact("a".into(), png(1)).await).missing);
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0, "링크 너머에 썼다");
    std::fs::remove_file(root.join("run-1")).unwrap();
    // ② 산출물 폴더 자신이 링크
    std::fs::remove_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(outside.path(), &root).unwrap();
    assert!(!failure_of(fx.save_artifact("a".into(), png(1)).await).missing);
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0, "링크 너머에 썼다");
    std::fs::remove_file(&root).unwrap();
    // ③ `.git/b-studio`가 링크
    std::fs::remove_dir_all(work.join(".git/b-studio/artifacts")).ok();
    let bs = work.join(".git/b-studio");
    let moved = work.join(".git/b-studio-moved");
    std::fs::rename(&bs, &moved).unwrap();
    std::os::unix::fs::symlink(outside.path(), &bs).unwrap();
    assert!(!failure_of(fx.save_artifact("a".into(), png(1)).await).missing);
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0, "링크 너머에 썼다");
    std::fs::remove_file(&bs).unwrap();
    std::fs::rename(&moved, &bs).unwrap();
    // ④ 같은 이름의 파일이 링크(순번 파일을 미리 링크로 심어 둔다)
    let dir = root.join("run-1");
    std::fs::create_dir_all(&dir).unwrap();
    let target = outside.path().join("victim");
    std::fs::write(&target, "원본").unwrap();
    std::os::unix::fs::symlink(&target, dir.join("001-a.png")).unwrap();
    let id = fx.save_artifact("a".into(), png(1)).await.unwrap();
    assert_eq!(id, "run-1/002-a.png", "링크가 있는 순번은 건너뛴다");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "원본");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 한도를_넘으면_오래된_실행_폴더의_일반_파일만_지우고_링크와_하위_폴더는_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    let outside = tempfile::Builder::new().prefix("bs-out").tempdir_in("/tmp").unwrap();
    std::fs::write(outside.path().join("keep.txt"), "남아야 한다").unwrap();
    let root = artifact_root(&world, &session.id);
    let old = root.join("a-old");
    std::fs::create_dir_all(old.join("sub")).unwrap();
    std::fs::write(old.join("sub/inner.txt"), "안쪽").unwrap();
    for i in 0..201 {
        std::fs::write(old.join(format!("{:03}-x.png", i + 1)), "x").unwrap();
    }
    // 링크로 된 실행 폴더는 세지도 지우지도 않는다
    std::os::unix::fs::symlink(outside.path(), root.join("a-link")).unwrap();
    fx.save_artifact("new".into(), png(1)).await.unwrap();
    let remaining: Vec<String> = std::fs::read_dir(&old).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(remaining, vec!["sub".to_owned()], "일반 파일만 지워졌다");
    assert_eq!(std::fs::read_to_string(old.join("sub/inner.txt")).unwrap(), "안쪽");
    assert!(root.join("a-link").is_symlink());
    assert_eq!(std::fs::read_to_string(outside.path().join("keep.txt")).unwrap(), "남아야 한다", "링크 너머가 지워졌다");
    assert!(root.join("run-1/001-new.png").exists(), "방금 쓴 것은 남는다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 멈춘_세션에서는_저장하지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    stop(&engine, &session.id).await;
    assert!(!failure_of(fx.save_artifact("a".into(), png(1)).await).missing);
    assert!(!artifact_root(&world, &session.id).join("run-1").exists());
}

// ═════════════════════════ 부하 ═════════════════════════

const LOAD_OUTPUT: &str = "{\"requests\":10,\"concurrent\":2,\"threads\":1,\"completed\":10,\"elapsedMs\":5,\"statuses\":{\"200\":10},\"errors\":{},\"latency\":{\"count\":10,\"p50\":1,\"p95\":2,\"p99\":2,\"max\":3},\"connect\":{\"count\":10,\"p50\":1,\"p95\":1,\"p99\":1,\"max\":1,\"errors\":0},\"loopDelay\":{\"p99\":1,\"max\":1},\"warmup\":{\"requests\":0,\"errors\":0}}";

fn load_sh(run: &str) -> String {
    format!("case \"$1\" in\n  info) echo 4 ;;\n  run) {run} ;;\nesac\n")
}

fn load_ok_sh() -> String {
    load_sh(&format!("cat > \"$D/stdin.txt\"; echo '{LOAD_OUTPUT}'"))
}

fn load_request(service: &str) -> LoadRequest {
    LoadRequest { service: service.to_owned(), method: "GET".to_owned(), path: "/".to_owned(), headers: vec![], body: None, concurrent: 2, requests: 10, warmup: 0, latency_of: vec![] }
}

fn load_answer(world: &World, sh: &str, extra: &[(&str, &str)]) {
    let mut pairs: Vec<(&str, &str)> = vec![("other.sh", sh)];
    pairs.extend_from_slice(extra);
    answer(world, &pairs);
}

fn docker_calls(world: &World, first: &str) -> Vec<Vec<String>> {
    world.calls().into_iter().filter(|args| args.first().map(String::as_str) == Some(first)).collect()
}

fn no_prune(world: &World) {
    for args in world.calls() {
        assert!(!args.iter().any(|a| a == "prune"), "prune을 불렀다: {args:?}");
    }
}

#[tokio::test]
async fn 부하_지원_여부는_이은_효과만_참이고_러너는_서비스와_컨테이너_포트로만_대상을_정한다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    assert_eq!(fx.load_supported().unwrap(), true);
    load_answer(&world, &load_ok_sh(), &[]);
    let result = fx.run_load(load_request("app")).await.expect("부하");
    assert_eq!(result.prop("completed"), Some(&JsValue::Num(10.0)));
    assert_eq!(result.prop("requests"), Some(&JsValue::Num(10.0)));
    let runs = docker_calls(&world, "run");
    assert_eq!(runs.len(), 1);
    let args = &runs[0];
    let name = args.iter().position(|a| a == "--name").map(|i| args[i + 1].clone()).expect("--name");
    assert!(name.starts_with(&format!("{}-load-", session.sandbox)), "{name}");
    let network = args.iter().position(|a| a == "--network").map(|i| args[i + 1].clone()).unwrap();
    assert_eq!(network, format!("{}_b-studio-sandbox", session.sandbox));
    assert!(args.contains(&"--read-only".to_owned()) && args.contains(&"ALL".to_owned()));
    let script = std::fs::read_to_string(world.bin.join("stdin.txt")).unwrap();
    assert!(script.starts_with("globalThis.B_STUDIO_LOAD = {\"host\":\"app\",\"port\":3000,"), "{}", &script[..80.min(script.len())]);
    assert!(script.contains("\"requests\":10") && script.contains("\"concurrent\":2"));
    assert!(docker_calls(&world, "rm").is_empty(), "끝난 러너는 지우지 않는다(--rm)");
    no_prune(&world);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn managed가_아닌_서비스와_모양이_틀린_요청은_docker를_부르지_않고_닫는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    load_answer(&world, &load_ok_sh(), &[]);
    let before = mark(&world);
    for service in ["b-studio-edge", "-x", "", "db", "app ", "App"] {
        let failure = failure_of(fx.run_load(load_request(service)).await);
        assert!(!failure.missing, "{service:?}");
    }
    let tweaks: Vec<(&str, Box<dyn Fn(&mut LoadRequest)>)> = vec![
        ("메서드", Box::new(|r| r.method = "TRACE".to_owned())),
        ("소문자 메서드", Box::new(|r| r.method = "get".to_owned())),
        ("경로가 /로 시작하지 않음", Box::new(|r| r.path = "x".to_owned())),
        ("경로가 //로 시작", Box::new(|r| r.path = "//evil".to_owned())),
        ("경로에 줄바꿈", Box::new(|r| r.path = "/a\r\nHost: x".to_owned())),
        ("경로에 공백", Box::new(|r| r.path = "/a b".to_owned())),
        ("동시 연결 0", Box::new(|r| r.concurrent = 0)),
        ("동시 연결 상한 초과", Box::new(|r| r.concurrent = 1001)),
        ("요청이 동시 연결보다 적음", Box::new(|r| r.requests = 1)),
        ("요청 상한 초과", Box::new(|r| r.requests = 10_001)),
        ("준비 요청 상한 초과", Box::new(|r| r.warmup = 1001)),
        ("머리 이름", Box::new(|r| r.headers = vec![("a b".to_owned(), "x".to_owned())])),
        ("머리 값", Box::new(|r| r.headers = vec![("x-a".to_owned(), "a\nb".to_owned())])),
    ];
    for (what, tweak) in tweaks {
        let mut req = load_request("app");
        tweak(&mut req);
        let failure = failure_of(fx.run_load(req).await);
        assert!(!failure.missing, "{what}");
    }
    assert_eq!(mark(&world), before, "거절하는데 docker를 불렀다: {:?}", &world.calls()[before..]);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 재지_못한_부하는_통과가_아니라_오류이고_사유를_가리지_않은_채_내지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    // 러너가 비0으로 끝남
    load_answer(&world, &load_sh("cat >/dev/null; echo '러너 오류 한 줄' >&2; exit 3"), &[]);
    let failure = failure_of(fx.run_load(load_request("app")).await);
    assert!(failure.platform && failure.message.contains("종료 코드 3") && failure.message.contains("러너 오류 한 줄"), "{failure:?}");
    // 메모리 한도
    load_answer(&world, &load_sh("cat >/dev/null; exit 137"), &[]);
    let failure = failure_of(fx.run_load(load_request("app")).await);
    assert!(failure.platform && failure.message.contains("메모리 한도"), "{failure:?}");
    // 결과를 읽지 못함(JSON이 아님·요청 수가 어긋남·합이 맞지 않음)
    for out in ["준비 중", "{}", "{\"requests\":99}", &LOAD_OUTPUT.replace("\"completed\":10", "\"completed\":9")] {
        load_answer(&world, &load_sh(&format!("cat >/dev/null; echo '{out}'")), &[]);
        let failure = failure_of(fx.run_load(load_request("app")).await);
        assert!(failure.platform && !failure.missing, "{out}: {failure:?}");
    }
    // 서비스가 실행 중이 아님: 러너를 띄우지 않고 모델 쪽 실패(플랫폼 아님)
    load_answer(&world, &load_ok_sh(), &[("state.app.out", "{\"Service\":\"app\",\"State\":\"exited\"}\n")]);
    let runs_before = docker_calls(&world, "run").len();
    let failure = failure_of(fx.run_load(load_request("app")).await);
    assert!(!failure.platform && failure.message.contains("실행 중이 아니어서"), "{failure:?}");
    assert_eq!(docker_calls(&world, "run").len(), runs_before);
    // 상태를 읽지 못함
    load_answer(&world, &load_ok_sh(), &[("state.app.out", "JSON 아님\n")]);
    let failure = failure_of(fx.run_load(load_request("app")).await);
    assert!(failure.platform, "{failure:?}");
    assert_eq!(docker_calls(&world, "run").len(), runs_before);
    no_prune(&world);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 도커_cpu_수는_한_번만_읽고_읽지_못해도_러너는_돈다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    load_answer(&world, &load_sh(&format!("cat >/dev/null; echo '{LOAD_OUTPUT}'")), &[]);
    fx.run_load(load_request("app")).await.expect("첫 부하");
    fx.run_load(load_request("app")).await.expect("둘째 부하");
    assert_eq!(docker_calls(&world, "info").len(), 1, "CPU 수를 두 번 읽었다");
    assert_eq!(docker_calls(&world, "run").len(), 2);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 부하_효과가_버려지면_이_실행이_만든_이름으로만_러너_컨테이너를_지운다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    load_answer(&world, &load_sh("echo $$ > \"$D/hang.pid\"; exec sleep 600"), &[]);
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    let runner = fx.clone();
    let task = tokio::spawn(async move { runner.run_load(load_request("app")).await });
    let pid = hang_pid(&world).await;
    task.abort();
    let _ = task.await;
    wait_until("이 실행의 이름으로 컨테이너를 지움", || !docker_calls(&world, "rm").is_empty()).await;
    let runs = docker_calls(&world, "run");
    let args = &runs[0];
    let name = args.iter().position(|a| a == "--name").map(|i| args[i + 1].clone()).unwrap();
    assert!(name.starts_with(&format!("{}-load-", session.sandbox)));
    assert_eq!(docker_calls(&world, "rm"), vec![vec!["rm".to_owned(), "--force".to_owned(), name]], "만든 이름만");
    wait_until("docker 클라이언트가 끝남", || !alive(pid)).await;
    no_prune(&world);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 세션이_멈추면_부하는_오류로_끝나고_러너_컨테이너를_이름으로_지운다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    load_answer(&world, &load_sh("echo $$ > \"$D/hang.pid\"; exec sleep 600"), &[]);
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    let runner = fx.clone();
    let task = tokio::spawn(async move { runner.run_load(load_request("app")).await });
    let pid = hang_pid(&world).await;
    stop(&engine, &session.id).await;
    let result = tokio::time::timeout(Duration::from_secs(40), task).await.expect("멈춘 뒤 끝나야 한다").unwrap();
    assert!(!failure_of(result).missing);
    assert!(!alive(pid));
    let rms = docker_calls(&world, "rm");
    assert_eq!(rms.len(), 1, "{rms:?}");
    assert!(rms[0][2].starts_with(&format!("{}-load-", session.sandbox)));
    no_prune(&world);
}

#[tokio::test]
async fn 부하_러너가_상한_시간_안에_끝나지_않으면_통과가_아니라_플랫폼_오류이고_이름으로_지운다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session, fx) = booted().await;
    load_answer(&world, &load_sh("echo $$ > \"$D/hang.pid\"; exec sleep 600"), &[]);
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    let fx = fx.with_sandbox_limits(jangseung_server::engine::gate_sandbox::SandboxLimits { load_limit_ms: 400, ..Default::default() });
    let failure = failure_of(fx.run_load(load_request("app")).await);
    assert!(failure.platform && failure.message.contains("제한 시간"), "{failure:?}");
    let rms = docker_calls(&world, "rm");
    assert_eq!(rms.len(), 1, "{rms:?}");
    assert!(rms[0][2].starts_with(&format!("{}-load-", session.sandbox)));
    no_prune(&world);
    stop(&engine, &session.id).await;
}
