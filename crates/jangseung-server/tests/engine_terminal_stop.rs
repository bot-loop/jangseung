//! 터미널 훅의 턴 끝(`stop`)·턴 실패(`stop_failure`)·CLI 종료(`session_end`)를 진짜 세션·진짜 git·실제 소켓의 관문 위에서 본다(H6e-6, ADR-336, #1802).
//! 가짜 CLI는 시험이 훅 요청을 순서대로 보내는 것이다(prompt → pre-tool(쓰기) → 파일 쓰기 → stop). 게이트의 샌드박스 효과는 가짜(`FakeGate`)로 끼우고(진짜 docker가 필요 없다)
//! 변경 전 기준·추적기·저장·닫기·되돌리기는 진짜 세션·진짜 git이다. 진짜 claude·docker·GitHub·모델·3000번 포트를 쓰지 않는다. 모든 폴더는 임시 폴더다.
#![allow(dead_code, unused_imports)]
mod common;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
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

const PLAIN_YAML: &str = "version: 1\nname: plain\nworkflow:\n  required: [implement, checkpoint]\n";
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

const SYNC_ANSWER: &str = "r=${6%:/project:ro}\nshift 11\nfor f in \"$@\"; do\n  if [ -e \"$r/$f\" ]; then h=$(shasum -a 256 \"$r/$f\" | cut -d ' ' -f 1); else h=MISSING; fi\n  echo \"$h $f\"\ndone\n";
const LOGS: &str = "app-1  | 2026-09-10T11:48:35.123456789Z listening on 3000\napp-1  | 2026-09-10T11:48:36.000000000Z crashed: boom\n";

fn answers_with_sync() -> Vec<(String, String)> {
    with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)])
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
        let plain = world.projects.join("plain");
        std::fs::create_dir_all(plain.join("app")).unwrap();
        std::fs::write(plain.join("studio.yaml"), PLAIN_YAML).unwrap();
        std::fs::write(plain.join("compose.yaml"), "services: {}\n").unwrap();
        std::fs::write(plain.join("app/readme.txt"), "데모\n").unwrap();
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
            ("JANGSEUNG_MODEL_OBSERVATIONS_FILE".to_owned(), self.observations().to_string_lossy().into_owned()),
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

    /// 관측 파일(`JANGSEUNG_MODEL_OBSERVATIONS_FILE`)의 자리. 임시 폴더 안이다
    fn observations(&self) -> PathBuf {
        self.root.join("obs/observations.json")
    }

    fn observed(&self) -> Option<Value> {
        std::fs::read(self.observations()).ok().map(|bytes| serde_json::from_slice(&bytes).unwrap())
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


// ═════════════════════════ restart_service 본체(H7b-6, ADR-296) ═════════════════════════


fn write_file(root: &std::path::Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn git_out(work: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(work).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

use jangseung_guard::js_json::{self, JsValue};
use jangseung_guard::test_weakening::Change;
use jangseung_io::gate_host::{EffectFuture, GateEffects, GateHostOptions, GateSignals};
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::close_run::{abandon_terminal_run, Abandon};
use jangseung_server::engine::terminal_gateway::{start_with_handlers, StopOutcome};
use jangseung_session::terminal::EndStatus;
use jangseung_server::engine::terminal_hooks::{finish_terminal_turn, TerminalHooks};
use jangseung_server::engine::terminal_run::{open_terminal_run, ActiveRun};
use jangseung_server::engine::terminal_verification::{Verification, VerificationError};
use jangseung_server::engine::terminal_watch::{FileInspector, HostWatch, ProcessExpect, ProcessSource, WatchConfig, WatchRegistry, WatchRegistration, WatchSetup};
use jangseung_server::engine::turn_front::FrontHost;
use jangseung_server::engine::turn_gate::{EngineGateStageHost, GateStageHost};
use jangseung_server::engine::turn_save::{EngineSaveStageHost, SaveStageHost};
use jangseung_session::terminal::gateway::CliKind;
use jangseung_session::terminal::watch::{FileCheck, Process};

// ───────────────────────── 가짜 감시 ─────────────────────────

struct CleanFiles;

impl FileInspector for CleanFiles {
    fn inspect(&self) -> FileCheck {
        FileCheck::Clean
    }
}

const WATCH_CLI: &str = "/opt/bin/claude";
const WATCH_SETTINGS: &str = "/g/a/settings.json";
const WATCH_MCP: &str = "/g/a/mcp.json";

struct HookedCli;

impl ProcessSource for HookedCli {
    fn list(&self) -> BoxFut<'_, Result<Vec<Process>, String>> {
        Box::pin(async {
            Ok(vec![
                Process { pid: 1, ppid: 0, args: "/sbin/init".to_owned() },
                Process { pid: 100, ppid: 1, args: "/bin/zsh -l".to_owned() },
                Process { pid: 101, ppid: 100, args: format!("{WATCH_CLI} --mcp-config {WATCH_MCP} --settings {WATCH_SETTINGS}") },
            ])
        })
    }
    fn argv(&self, pid: i64) -> Result<Option<Vec<String>>, String> {
        Ok((pid == 101).then(|| [WATCH_CLI, "--mcp-config", WATCH_MCP, "--settings", WATCH_SETTINGS].iter().map(|text| (*text).to_owned()).collect()))
    }
}

/// 믿을 수 있는 진짜 감시(가짜 파일·프로세스 검사)를 만들어 샌드박스 id로 등록한다(처리기가 찾는 열쇠다, ADR-339). 두 값을 시험이 끝까지 쥔다
async fn healthy_watch(sandbox_id: &str) -> (Arc<WatchRegistry>, HostWatch, WatchRegistration) {
    let expect = ProcessExpect { kind: CliKind::Claude, cli_path: WATCH_CLI.to_owned(), settings_path: WATCH_SETTINGS.to_owned(), mcp_path: WATCH_MCP.to_owned() };
    let config = WatchConfig { file_interval: Duration::from_secs(3600), ps_interval: Duration::from_secs(3600), ..WatchConfig::default() };
    let watch = HostWatch::spawn(WatchSetup { files: Arc::new(CleanFiles), expect, root_pid: Some(100), procs: Arc::new(HookedCli), report: Arc::new(|_| {}), config });
    let control = watch.control();
    tokio::time::timeout(Duration::from_secs(10), control.recheck()).await.expect("감시 검사가 끝나지 않았습니다");
    assert!(control.view().problems.is_empty() && control.view().live.is_empty(), "{:?}", control.view());
    let registry = Arc::new(WatchRegistry::default());
    let registration = registry.register(sandbox_id, control);
    (registry, watch, registration)
}

// ───────────────────────── 가짜 게이트 효과와 단계 호스트 ─────────────────────────

/// 샌드박스 효과가 없는 게이트 효과(진짜 docker를 쓰지 않는다). 시험 변경 목록은 비어 있다
#[derive(Default)]
struct FakeGate {
    events: std::sync::Mutex<Vec<JsValue>>,
}

impl GateEffects for FakeGate {
    fn emit(&self, event: &JsValue) -> Result<(), String> {
        self.events.lock().unwrap().push(event.clone());
        Ok(())
    }
    fn redact(&self, text: &str) -> String {
        text.to_owned()
    }
    fn test_changes(&self) -> EffectFuture<Vec<Change>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn stray_processes(&self, _services: Vec<String>) -> jangseung_io::gate_host::SandboxFuture<Vec<jangseung_io::readiness_io::StrayReport>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn sync(&self, _files: Vec<String>) -> jangseung_io::gate_host::SandboxFuture<f64> {
        Box::pin(async { Ok(1.0) })
    }
    fn restart(&self, _service: String) -> jangseung_io::gate_host::SandboxFuture<()> {
        Box::pin(async { Ok(()) })
    }
    fn stats(&self) -> jangseung_io::gate_host::SandboxFuture<Vec<jangseung_io::gate_host::ServiceUsage>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn find_secrets(&self, _content: &str) -> jangseung_io::gate_host::SandboxFuture<Vec<String>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn logs(&self, _service: String) -> std::pin::Pin<Box<dyn std::future::Future<Output = jangseung_io::gate_host::ServiceLogs> + Send>> {
        Box::pin(async { jangseung_io::gate_host::ServiceLogs { lines: Vec::new(), failure: None } })
    }
}

/// 진짜 게이트 단계 호스트에 게이트 효과만 가짜로 바꿔 끼운다(앞쪽·검증 준비·닫기는 진짜 세션)
struct StageWithFakeGate {
    inner: EngineGateStageHost,
    hold: Option<Arc<tokio::sync::Notify>>,
    entered: Arc<tokio::sync::Notify>,
    /// 게이트 효과를 만든 적이 있는가(게이트까지 갔다)
    reached: Arc<std::sync::atomic::AtomicBool>,
}

impl GateStageHost for StageWithFakeGate {
    fn front(&self) -> &dyn FrontHost {
        self.inner.front()
    }
    fn verification<'a>(&'a self, run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<Verification>, VerificationError>> {
        self.inner.verification(run)
    }
    fn gate_effects<'a>(&'a self, _run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<dyn GateEffects>, String>> {
        let hold = self.hold.clone();
        let entered = self.entered.clone();
        self.reached.store(true, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            entered.notify_waiters();
            entered.notify_one();
            if let Some(hold) = hold {
                hold.notified().await;
            }
            Ok(Arc::new(FakeGate::default()) as Arc<dyn GateEffects>)
        })
    }
    fn gate_options(&self, signals: GateSignals) -> Result<GateHostOptions, String> {
        self.inner.gate_options(signals)
    }
    fn max_turns_text(&self) -> String {
        self.inner.max_turns_text()
    }
}

struct StageHost {
    gate: StageWithFakeGate,
    save: EngineSaveStageHost,
    /// 참이면 `gate_host()`에서 패닉한다(턴 끝 태스크가 패닉하는 경우)
    panic_stage: bool,
    /// 있으면 저장 효과를 만드는 자리(체크포인트를 남기기 직전, 실행은 열린 실행이 아니다)에서 시험이 풀어 줄 때까지 기다린다(#1804)
    hold_save: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}

impl SaveStageHost for StageHost {
    fn gate_host(&self) -> &dyn GateStageHost {
        assert!(!self.panic_stage, "시험이 일부러 낸 패닉");
        &self.gate
    }
    fn save_effects<'a>(&'a self, run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<dyn jangseung_server::engine::checkpoint_save::SaveEffects>, String>> {
        let hold = self.hold_save.clone();
        Box::pin(async move {
            let inner = self.save.save_effects(run).await?;
            Ok(match hold {
                Some((entered, release)) => Arc::new(HeldCommit { inner, entered, release }) as Arc<dyn jangseung_server::engine::checkpoint_save::SaveEffects>,
                None => inner,
            })
        })
    }
}

/// 커밋 직전(실행은 `저장 중`이라 열린 실행이 아니다)에 시험이 풀어 줄 때까지 기다리는 저장 효과(#1804). 나머지는 진짜 효과에 넘긴다
struct HeldCommit {
    inner: Arc<dyn jangseung_server::engine::checkpoint_save::SaveEffects>,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

mod held_commit {
    use super::*;
    use jangseung_server::engine::checkpoint_save::{Reconciled, SaveEffects, SaveRequest};

    impl SaveEffects for HeldCommit {
        fn commit<'a>(&'a self, request: &'a SaveRequest<'a>) -> BoxFut<'a, Result<jangseung_server::engine::checkpoint_commit::CommitOutcome, jangseung_server::engine::checkpoint_commit::CommitError>> {
            Box::pin(async move {
                self.entered.notify_one();
                self.release.notified().await;
                self.inner.commit(request).await
            })
        }
        fn head_state(&self) -> BoxFut<'_, Result<jangseung_server::engine::close_revert::HeadState, String>> {
            self.inner.head_state()
        }
        fn latest_checkpoint(&self) -> BoxFut<'_, Result<Option<Value>, String>> {
            self.inner.latest_checkpoint()
        }
        fn snapshot_head(&self) -> Result<Option<String>, String> {
            self.inner.snapshot_head()
        }
        fn record_checkpoint<'a>(&'a self, run_id: &'a str, checkpoint: &'a Value, trailers: &'a [String], memory: Option<jangseung_session::git_realign::Memory>) -> BoxFut<'a, Result<(), String>> {
            self.inner.record_checkpoint(run_id, checkpoint, trailers, memory)
        }
        fn ignored_changed_since<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<Vec<String>, String>> {
            self.inner.ignored_changed_since(sha)
        }
        fn notice(&self, text: &str) {
            self.inner.notice(text);
        }
        fn reload_project(&self) -> BoxFut<'_, bool> {
            self.inner.reload_project()
        }
        fn screen_project(&self) -> Result<(), Vec<String>> {
            self.inner.screen_project()
        }
        fn schedule_change_size(&self, sha: &str) {
            self.inner.schedule_change_size(sha);
        }
        fn schedule_merge_preview(&self, sha: &str) {
            self.inner.schedule_merge_preview(sha);
        }
        fn schedule_issue_sync(&self) {
            self.inner.schedule_issue_sync();
        }
        fn collect_test_reports(&self, checks: &[JsValue]) {
            self.inner.collect_test_reports(checks);
        }
        fn note_gate_checks(&self, checks: Vec<JsValue>) {
            self.inner.note_gate_checks(checks);
        }
        fn stopped(&self) -> bool {
            self.inner.stopped()
        }
        fn reattach(&self) -> bool {
            self.inner.reattach()
        }
        fn reconcile_terminal_git(&self) -> BoxFut<'_, Reconciled> {
            self.inner.reconcile_terminal_git()
        }
        fn violation(&self) -> Option<String> {
            self.inner.violation()
        }
    }
}

// ───────────────────────── 시험 도구 ─────────────────────────

struct Rig {
    world: World,
    engine: Engine,
    id: String,
    work: PathBuf,
    hooks: Arc<TerminalHooks>,
    _watch: HostWatch,
    _registration: Option<WatchRegistration>,
    entered: Arc<tokio::sync::Notify>,
    hold: Arc<tokio::sync::Notify>,
    reached: Arc<std::sync::atomic::AtomicBool>,
    address: jangseung_server::engine::terminal_gateway::GatewayAddress,
    save_entered: Arc<tokio::sync::Notify>,
    save_release: Arc<tokio::sync::Notify>,
}

#[derive(Clone, Copy, Default)]
struct Opts {
    /// 게이트 효과를 만드는 자리에서 시험이 풀어 줄 때까지 기다린다
    hold_gate: bool,
    /// 단계 호스트가 패닉한다
    panic_stage: bool,
    /// 저장 효과를 만드는 자리에서 시험이 풀어 줄 때까지 기다린다(`Rig::save_entered`·`Rig::save_release`)
    hold_save: bool,
}

/// 세션을 만들고 진짜 감시·가짜 게이트 효과를 끼운 처리기를 관문 서버에 꽂는다
async fn rig(opts: Opts) -> Rig {
    let (hold_gate, panic_stage) = (opts.hold_gate, opts.panic_stage);
    let save_entered = Arc::new(tokio::sync::Notify::new());
    let save_release = Arc::new(tokio::sync::Notify::new());
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, answers_with_sync()).await;
    let id = session.id.clone();
    let work = world.work_dir(&id);
    let sandbox_id = world.stored(&id)["sandbox"]["id"].as_str().unwrap().to_owned();
    let (registry, watch, registration) = healthy_watch(&sandbox_id).await;
    let entered = Arc::new(tokio::sync::Notify::new());
    let hold = Arc::new(tokio::sync::Notify::new());
    let reached = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stage = StageHost {
        gate: StageWithFakeGate { inner: engine.app.terminal_gate_stage_host(&id, Some(registry.clone())).await.unwrap(), hold: hold_gate.then(|| hold.clone()), entered: entered.clone(), reached: reached.clone() },
        save: engine.app.terminal_save_stage_host(&id, Some(registry.clone())).await.unwrap(),
        panic_stage,
        hold_save: opts.hold_save.then(|| (save_entered.clone(), save_release.clone())),
    };
    let hooks = engine.app.terminal_handlers(&id).await.unwrap();
    let hooks = Arc::try_unwrap(hooks).ok().expect("처리기가 하나뿐이다");
    let hooks = hooks.with_watches(registry).with_stage_host(Arc::new(stage));
    let hooks = Arc::new(hooks);
    let handlers: Arc<dyn GatewayHandlers> = hooks.clone();
    let address = engine.app.gateways().ensure(&id, start_with_handlers(move || handlers, "127.0.0.1".to_owned())).await.unwrap();
    Rig { world, engine, id, work, hooks, _watch: watch, _registration: Some(registration), entered, hold, reached, address, save_entered, save_release }
}

fn address_port(url: &str) -> u16 {
    url.rsplit(':').next().unwrap().split('/').next().unwrap().parse().unwrap()
}

impl Rig {
    /// 훅 요청 하나(관문 서버의 소켓으로, 가짜 CLI가 하는 것과 같다)
    async fn post(&self, path: &str, body: serde_json::Value) -> (u16, Value) {
        let port = address_port(&self.address.hook_url);
        let body = body.to_string();
        let head = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", self.address.hook_token, body.len());
        let started = std::time::Instant::now();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(120), stream.read_to_end(&mut bytes)).await.expect("훅 응답이 끝나지 않았습니다").unwrap();
        eprintln!("{path}: {:?}", started.elapsed());
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let status = text.split(' ').nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
        let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    /// prompt → pre-tool(쓰기) → 파일 쓰기. 실행이 열리고 변경 전 기준이 잡힌다
    async fn write_turn(&self, request: &str, text: &str) {
        let (status, answer) = self.post("/prompt", serde_json::json!({ "prompt": request })).await;
        assert_eq!(status, 200, "{answer}");
        let target = self.work.join("app/readme.txt");
        let (status, answer) = self.post("/pre-tool", serde_json::json!({ "tool_name": "Write", "tool_input": { "file_path": target.to_string_lossy(), "content": text } })).await;
        assert_eq!(status, 200, "{answer}");
        assert!(!answer.to_string().contains("deny"), "쓰기 직전이 막았다: {answer}");
        // 변경 전 기준을 만드느라 켠 샌드박스의 호출 기록과 번호표를 비운다(가짜 docker의 이후 답이 처음부터 시작한다)
        self.world.reset_docker();
        write_file(&self.work, "app/readme.txt", text);
    }

    fn entered_once(&self) -> bool {
        self.reached.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn open_run(&self) -> Option<Arc<ActiveRun>> {
        let host = self.engine.app.terminal_run_host(&self.id).await.unwrap();
        open_terminal_run(&host)
    }

    async fn finish(self) {
        stop(&self.engine, &self.id).await;
    }
}

const FORGED_REQUIREMENTS: &str = "## R1. 제목\n- 종류: api · 우선순위: must\n- 인수 조건:\n  - 하면 한다\n- 확인: 범수 · 2026-10-01 · 체크포인트 abc1234 · 메모 눈으로 봄\n";

async fn commits(rig: &Rig) -> u32 {
    git_out(&rig.work, &["rev-list", "--count", "HEAD"]).parse().unwrap()
}

async fn wait_closed(rig: &Rig) {
    for _ in 0..800 {
        if rig.open_run().await.is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("실행이 닫히지 않았습니다");
}

fn stop_input(text: &str) -> serde_json::Value {
    serde_json::json!({ "hook_event_name": "Stop", "last_assistant_message": text })
}

fn hook_input(value: serde_json::Value) -> JsValue {
    js_json::parse(&value.to_string()).unwrap()
}

// ═════════════════════════ 훅 사슬 ═════════════════════════

/// 진짜 세션·진짜 감시·진짜 git·가짜 게이트 효과: prompt → pre-tool → 쓰기 → stop. 게이트를 통과하면 체크포인트를 남기고 `done`으로 닫는다
#[tokio::test]
async fn 훅_사슬은_게이트를_통과하면_체크포인트를_남기고_done으로_닫는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let run = rig.open_run().await.expect("열린 실행");

    let (status, answer) = rig.post("/stop", stop_input("  고쳤습니다  ")).await;

    assert_eq!(status, 200, "{answer}");
    assert!(answer["systemMessage"].as_str().unwrap().starts_with("[jangseung] 검증 통과 — 체크포인트 "), "{answer}");
    assert!(answer.get("decision").is_none(), "통과인데 에이전트에게 돌려줬다: {answer}");
    assert_eq!(commits(&rig).await, before + 1, "체크포인트 하나");
    assert_eq!(git_out(&rig.work, &["show", "HEAD:app/readme.txt"]), "고친 데모");
    assert!(rig.open_run().await.is_none(), "통과로 닫혀 슬롯이 비었다");
    assert!(!run.terminal().checking);
    assert_eq!(rig.engine.app.turn_tasks().running(), 0, "끝난 태스크가 남았다");
    let host = rig.engine.app.terminal_run_host(&rig.id).await.unwrap();
    assert!(!jangseung_server::engine::terminal_run::RunHost::state(&host).busy(), "점유가 풀렸다");
    // 같은 실행의 stop이 다시 오면(실행이 없다) 아무것도 하지 않는다
    let (status, answer) = rig.post("/stop", stop_input("또")).await;
    assert_eq!((status, &answer), (200, &serde_json::json!({})));
    assert_eq!(commits(&rig).await, before + 1);
    rig.finish().await;
}

/// 게이트가 돌려보내면(재시도) 피드백을 CLI에 돌려주고 실행은 열려 있다. 체크포인트는 없다
#[tokio::test]
async fn 훅_사슬은_게이트가_돌려보내면_피드백을_주고_실행을_열어_둔다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    // 사람 확인 기록을 위조한 요구사항 문서: 게이트가 재시도를 낸다
    write_file(&rig.work, "docs/requirements.md", FORGED_REQUIREMENTS);
    let run = rig.open_run().await.expect("열린 실행");
    // 턴 끝은 입력창 신호·사람 확인 창·사람을 기다린다는 표시를 거둔다(`noteTerminalBusy`·`closeHumanPrompt`·`noteTerminalActivity`)
    {
        let mut state = run.terminal();
        state.cli_at_input = true;
        state.human_prompt_at = Some(1);
    }
    assert!(rig.engine.app.set_terminal_attention_for_test(&rig.id));

    let (status, answer) = rig.post("/stop", stop_input("끝")).await;

    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["decision"], "block", "{answer}");
    assert!(answer["reason"].as_str().is_some_and(|text| text.contains("검증")), "{answer}");
    assert_eq!(commits(&rig).await, before, "돌려보낸 턴은 커밋하지 않는다");
    assert!(rig.open_run().await.is_some(), "실행은 열려 있다");
    assert!(!run.terminal().checking);
    assert!(run.terminal().last_feedback.is_some());
    assert!(!run.terminal().cli_at_input && run.terminal().human_prompt_at.is_none(), "입력창 신호·사람 확인 창이 남았다");
    let snapshot = json_of(&send(&rig.engine, "GET", &format!("/api/sessions/{}", rig.id), None).await);
    assert!(snapshot.get("terminalAttention").is_none(), "사람을 기다린다는 표시가 남았다");
    assert_eq!(rig.engine.app.turn_tasks().running(), 0);
    rig.finish().await;
}

// ═════════════════════════ 터미널 사용량 기록(에이전트 내역, #1816) ═════════════════════════

/// 모델 요청 레코드(OTLP). `agent`가 있으면 서브에이전트 요청이다. `conversation`은 Codex의 응답 기록만 읽으므로 이 시험은 쓰지 않는다
fn api_request(id: &str, model: &str, input: u64, cost: f64, at_ms: u64, agent: Option<&str>, conversation: Option<&str>) -> Value {
    let mut attributes = vec![
        serde_json::json!({"key": "event.name", "value": {"stringValue": "api_request"}}),
        serde_json::json!({"key": "model", "value": {"stringValue": model}}),
        serde_json::json!({"key": "input_tokens", "value": {"intValue": input.to_string()}}),
        serde_json::json!({"key": "output_tokens", "value": {"intValue": "10"}}),
        serde_json::json!({"key": "cache_read_tokens", "value": {"intValue": "5"}}),
        serde_json::json!({"key": "cache_creation_tokens", "value": {"intValue": "2"}}),
        serde_json::json!({"key": "cost_usd", "value": {"doubleValue": cost}}),
        serde_json::json!({"key": "request_id", "value": {"stringValue": id}}),
    ];
    if let Some(agent) = agent {
        attributes.push(serde_json::json!({"key": "agent.name", "value": {"stringValue": agent}}));
    }
    let _ = conversation;
    serde_json::json!({"attributes": attributes, "timeUnixNano": (at_ms * 1_000_000).to_string()})
}

fn otlp(records: Vec<Value>) -> Value {
    serde_json::json!({"resourceLogs": [{"scopeLogs": [{"logRecords": records}]}]})
}

fn now_ms() -> u64 {
    u64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()).unwrap()
}

/// 세션 합계에 더한 요청은 `session.json`의 `agentLedger`에도 같은 양이 들어간다(Node `noteAgentUsage`): 메인·서브에이전트 종류별 장부, 모델별 합, 호출 수, 마지막 시각, CLI가 알린 비용.
/// 같은 요청 번호를 다시 받으면 더하지 않는다. 장부 꼴(`version` 1, 키)은 Node `serializeAgentLedger`와 같다
#[tokio::test]
async fn 세션_합계에_더한_사용량은_저장_파일의_에이전트_장부에도_같은_양이_든다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    assert!(rig.world.stored(&rig.id).get("agentLedger").is_none(), "요청을 받기 전에는 장부가 없다(Node는 첫 요청에서 만든다)");
    let base = now_ms();
    let first = otlp(vec![
        api_request("r1", "claude-sonnet-4-5", 100, 0.001, base, None, None),
        api_request("r2", "claude-sonnet-4-5", 50, 0.002, base + 5, None, None),
        api_request("r3", "claude-haiku-4-5", 7, 0.0005, base + 9, Some("explorer"), None),
        api_request("r4", "claude-haiku-4-5", 3, 0.0, base + 2, None, None),
    ]);
    let (status, answer) = rig.post("/v1/logs", first.clone()).await;
    assert_eq!(status, 200, "{answer}");
    // 같은 요청 번호를 다시 받는다: 세션 합계도 장부도 늘지 않는다
    rig.post("/v1/logs", first).await;
    let (status, answer) = rig.post("/stop", stop_input("끝")).await;
    assert_eq!(status, 200, "{answer}");
    wait_closed(&rig).await;
    rig.hooks.settle().await;

    let stored = rig.world.stored(&rig.id);
    let ledger = &stored["agentLedger"];
    let keys: Vec<&str> = ledger.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["version", "main", "claude", "conversations", "children", "pendingNames"], "{ledger}");
    assert_eq!(ledger["version"], 1);
    let usage = |input: u64, cache_read: u64, cache_write: u64, output: u64| serde_json::json!({"inputTokens": input, "outputTokens": output, "cacheReadTokens": cache_read, "cacheWriteTokens": cache_write});
    let main = &ledger["main"];
    assert_eq!(main["calls"], 3);
    assert_eq!(main["usageByModel"], serde_json::json!({"claude-sonnet-4-5": usage(150, 10, 4, 20), "claude-haiku-4-5": usage(3, 5, 2, 10)}));
    let models: Vec<&str> = main["usageByModel"].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(models, ["claude-sonnet-4-5", "claude-haiku-4-5"], "모델은 처음 나온 순서다");
    assert!((main["cliCostUsd"].as_f64().unwrap() - 0.003).abs() < 1e-9, "{main}");
    assert_eq!(main["lastUsageAt"].as_u64(), Some(base + 5), "마지막 시각은 가장 늦은 요청의 시각이다");
    let main_keys: Vec<&str> = main.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(main_keys, ["usageByModel", "calls", "lastUsageAt", "cliCostUsd"]);
    let claude = ledger["claude"].as_array().unwrap();
    assert_eq!(claude.len(), 1, "{claude:?}");
    assert_eq!(claude[0][0], "explorer");
    assert_eq!(claude[0][1]["calls"], 1);
    assert_eq!(claude[0][1]["usageByModel"], serde_json::json!({"claude-haiku-4-5": usage(7, 5, 2, 10)}));
    assert_eq!(ledger["conversations"], serde_json::json!([]), "대화 장부는 Codex만 쓴다");
    assert_eq!(ledger["children"], serde_json::json!([]));
    assert_eq!(ledger["pendingNames"], serde_json::json!([]));
    assert!(ledger.get("other").is_none());
    // 세 장부의 합이 세션 합계와 맞는다
    assert_eq!(stored["snapshot"]["tokens"]["inputTokens"], 160);
    rig.finish().await;
}

// ═════════════════════════ 같은 게이트 실패의 반복 알림(#1816) ═════════════════════════

/// 같은 게이트 실패가 연속으로 두 번 돌려보내지면 세션 알림을 한 번 낸다(Node `noteGateRepeat`, 문턱 2). 세 번째는 같은 연속이라 다시 알리지 않는다.
/// 알리기만 한다: 돌려보내는 글(피드백)은 알림이 있든 없든 같고 실행은 열려 있다
#[tokio::test]
async fn 같은_게이트_실패가_두_번_이어지면_알림을_한_번만_내고_돌려보내기는_그대로다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    write_file(&rig.work, "docs/requirements.md", FORGED_REQUIREMENTS);
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    let notices = |tap: &EventTap| -> Vec<Value> { tap.frames().into_iter().filter(|frame| frame["type"] == "notice" && frame["text"].as_str().is_some_and(|text| text.starts_with("같은 게이트 실패"))).collect() };

    let (_, first) = rig.post("/stop", stop_input("첫 시도")).await;
    assert_eq!(first["decision"], "block", "{first}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(notices(&tap).is_empty(), "한 번 실패한 것은 반복이 아니다: {:?}", notices(&tap));

    let (_, second) = rig.post("/stop", stop_input("둘째 시도")).await;
    assert_eq!(second["decision"], "block", "{second}");
    wait_until("반복 알림", || !notices(&tap).is_empty()).await;
    let found = notices(&tap);
    assert_eq!(found.len(), 1, "{found:?}");
    let text = found[0]["text"].as_str().unwrap();
    assert!(text.starts_with("같은 게이트 실패가 2번 연속으로 되풀이되고 있습니다("), "{text}");
    assert!(text.ends_with("에이전트가 고칠 수 없는 환경·설정 문제일 수 있으니 확인해 보세요. 게이트와 돌려보내기는 그대로 계속되고, 시도 상한에 닿으면 멈춥니다"), "{text}");
    assert!(found[0]["at"].as_str().is_some_and(|at| at.ends_with('Z')), "{found:?}");
    assert!(rig.open_run().await.is_some(), "알림이 실행을 닫지 않는다");

    // 셋째 시도는 시도 상한에 닿아 닫힌다. 같은 연속이라 알림은 늘지 않는다
    let (_, third) = rig.post("/stop", stop_input("셋째 시도")).await;
    assert!(third["systemMessage"].as_str().is_some_and(|text| text.contains("통과하지 못했습니다")), "{third}");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(notices(&tap).len(), 1, "같은 연속에서는 다시 알리지 않는다");
    rig.finish().await;
}

// ═════════════════════════ Notification 훅(사람을 기다림 표시, #1816) ═════════════════════════

/// 세션 이벤트 통로(`/api/sessions/:id/events`)에서 `snapshot_sync` 뒤에 온 이벤트를 모은다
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

    fn frames(&self) -> Vec<Value> {
        let text = String::from_utf8_lossy(&self.got.lock().unwrap()).into_owned();
        text.lines().filter_map(|line| line.strip_prefix("data: ")).filter_map(|data| serde_json::from_str(data).ok()).collect()
    }

    /// `snapshot_sync` 뒤의 `terminal_attention` 이벤트
    fn attention(&self) -> Vec<Value> {
        let frames = self.frames();
        let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].iter().filter(|frame| frame["type"] == "terminal_attention").cloned().collect()
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn notification(kind: &str, message: Value) -> serde_json::Value {
    let mut body = serde_json::json!({ "hook_event_name": "Notification", "notification_type": kind });
    if !message.is_null() {
        body["message"] = message;
    }
    body
}

async fn attention_of(rig: &Rig) -> Option<Value> {
    json_of(&send(&rig.engine, "GET", &format!("/api/sessions/{}", rig.id), None).await).get("terminalAttention").cloned()
}

/// 권한 확인 창: 스냅샷에 `{kind, message, at}`를 이 순서로 남기고 같은 내용의 `terminal_attention` 이벤트를 낸다. 영어 알림 글은 우리말로 바꾼다. 사람의 답을 기다리는 창의 시각도 연다.
#[tokio::test]
async fn 권한_확인_알림은_표시를_세우고_이벤트를_내며_사람_확인_창을_연다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let run = rig.open_run().await.expect("열린 실행");
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    run.terminal().cli_at_input = true;

    let (status, answer) = rig.post("/notification", notification("permission_prompt", Value::String("Claude needs your permission to use Write".into()))).await;

    assert_eq!(status, 200, "{answer}");
    let shown = attention_of(&rig).await.expect("표시가 서야 한다");
    assert_eq!(shown["kind"], "permission_prompt");
    assert_eq!(shown["message"], "Write 허락 필요");
    assert!(shown["at"].as_str().is_some_and(|at| at.ends_with('Z')), "{shown}");
    let keys: Vec<&str> = shown.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["kind", "message", "at"], "키 순서가 Node와 다르다");
    wait_until("terminal_attention 이벤트", || !tap.attention().is_empty()).await;
    let events = tap.attention();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["kind"], "permission_prompt");
    assert_eq!(events[0]["message"], "Write 허락 필요");
    assert_eq!(events[0]["at"], shown["at"]);
    let event_keys: Vec<&str> = events[0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(event_keys, ["type", "kind", "message", "at"]);
    assert!(run.terminal().human_prompt_at.is_some(), "사람의 답을 기다리는 창을 열지 않았다");
    assert!(!run.terminal().cli_at_input, "훅이 왔으니 입력창 신호는 거둔다");
    rig.finish().await;
}

/// 알림 글의 갈래: 허락 필요 영어 글(끝의 마침표·앞뒤 공백 포함)·입력 대기 글·모르는 글·글이 없거나 문자열이 아닌 알림
#[tokio::test]
async fn 알림_글은_알려진_영어_문구만_우리말로_바꾸고_글이_없으면_빈_글이다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let cases: [(&str, Value, &str); 5] = [
        ("elicitation_dialog", Value::String("  Claude needs your permission to use Bash.  ".into()), "Bash 허락 필요"),
        ("elicitation_dialog", Value::String("Claude is waiting for your input".into()), "입력을 기다립니다"),
        ("agent_needs_input", Value::String("뭔가 묻는다".into()), "뭔가 묻는다"),
        ("agent_needs_input", Value::Null, ""),
        ("agent_needs_input", serde_json::json!(7), ""),
    ];
    for (kind, message, expect) in cases {
        let (status, answer) = rig.post("/notification", notification(kind, message.clone())).await;
        assert_eq!(status, 200, "{answer}");
        let shown = attention_of(&rig).await.unwrap_or_else(|| panic!("표시가 없다: {kind} {message}"));
        assert_eq!(shown["kind"], kind);
        assert_eq!(shown["message"], expect, "{message}");
    }
    rig.finish().await;
}

/// 모르는 종류와 열린 실행이 없는 입력 대기는 아무것도 세우지 않는다(이벤트도 없다)
#[tokio::test]
async fn 모르는_종류와_열린_실행_없는_입력_대기는_무시한다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    let (status, _) = rig.post("/notification", notification("idle_prompt", Value::String("Claude is waiting for your input".into()))).await;
    assert_eq!(status, 200);
    assert!(attention_of(&rig).await.is_none(), "열린 실행이 없는 입력 대기가 표시를 세웠다");
    rig.post("/prompt", serde_json::json!({ "prompt": "버튼을 고쳐 줘" })).await;
    let (status, _) = rig.post("/notification", notification("something_new", Value::String("모르는 알림".into()))).await;
    assert_eq!(status, 200);
    let (status, _) = rig.post("/notification", serde_json::json!({ "hook_event_name": "Notification", "message": "종류 없음" })).await;
    assert_eq!(status, 200);
    assert!(attention_of(&rig).await.is_none());
    let run = rig.open_run().await;
    assert!(run.is_none_or(|run| run.terminal().human_prompt_at.is_none()), "모르는 종류가 사람 확인 창을 열었다");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(tap.attention().is_empty(), "{:?}", tap.attention());
    rig.finish().await;
}

/// 입력 대기: 열린 실행이 있으면 입력창 신호를 세우고 표시를 건다. 사람 확인 창이 열려 있으면 둘 다 건드리지 않는다
#[tokio::test]
async fn 입력_대기는_입력창_신호를_세우되_사람_확인_창_중에는_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let run = rig.open_run().await.expect("열린 실행");
    let idle = || notification("idle_prompt", Value::String("Claude is waiting for your input".into()));

    rig.post("/notification", idle()).await;
    assert!(run.terminal().cli_at_input, "입력창 신호가 서야 한다");
    let shown = attention_of(&rig).await.expect("입력 대기 표시");
    assert_eq!((shown["kind"].as_str(), shown["message"].as_str()), (Some("idle_prompt"), Some("입력을 기다립니다")));
    assert!(run.terminal().human_prompt_at.is_none(), "입력 대기는 사람 확인 창이 아니다");

    // 권한 확인 창이 뜨면 훅이 왔으니 입력창 신호는 거두고, 표시는 권한 확인으로 바뀐다
    rig.post("/notification", notification("permission_prompt", Value::String("Claude needs your permission to use Write".into()))).await;
    assert!(!run.terminal().cli_at_input);
    assert_eq!(attention_of(&rig).await.unwrap()["kind"], "permission_prompt");
    assert!(run.terminal().human_prompt_at.is_some());

    // 사람 확인 창이 열려 있으면 입력 대기 알림은 입력창 신호도 표시도 건드리지 않는다
    let before = attention_of(&rig).await.unwrap();
    rig.post("/notification", idle()).await;
    assert!(!run.terminal().cli_at_input, "사람 확인 창 중의 입력 대기가 입력창 신호를 세웠다");
    assert_eq!(attention_of(&rig).await.unwrap(), before);
    rig.finish().await;
}

/// 사람 확인 창은 닫혔는데(표시만 남음) 권한 표시가 걸려 있으면 입력 대기가 그 표시를 덮지 않는다
#[tokio::test]
async fn 입력_대기는_이미_걸린_권한_표시를_덮지_않는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let run = rig.open_run().await.expect("열린 실행");
    rig.post("/notification", notification("permission_prompt", Value::String("Claude needs your permission to use Write".into()))).await;
    let before = attention_of(&rig).await.unwrap();
    run.terminal().human_prompt_at = None;

    rig.post("/notification", notification("idle_prompt", Value::String("Claude is waiting for your input".into()))).await;

    assert_eq!(attention_of(&rig).await.unwrap(), before, "입력 대기가 권한 표시를 덮었다");
    assert!(run.terminal().cli_at_input, "입력창 신호는 표시와 따로 선다");
    rig.finish().await;
}

/// 같은 권한 창을 되풀이해 알려도 처음 시각을 지키고, 이미 걸린 권한 문구(무엇을 묻는지)를 덮지 않는다. 문구가 비어 있던 표시는 채운다
#[tokio::test]
async fn 되풀이되는_권한_알림은_처음_창_시각과_이미_걸린_문구를_지킨다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let run = rig.open_run().await.expect("열린 실행");
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    rig.post("/notification", notification("permission_prompt", Value::String("Claude needs your permission to use Write".into()))).await;
    let opened = run.terminal().human_prompt_at.expect("창 시각");
    let first = attention_of(&rig).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;

    rig.post("/notification", notification("permission_prompt", Value::String("Claude needs your permission to use Bash".into()))).await;

    assert_eq!(run.terminal().human_prompt_at, Some(opened), "창 시각을 덮었다");
    assert_eq!(attention_of(&rig).await.unwrap(), first, "걸린 문구를 덮었다");
    rig.post("/notification", notification("elicitation_dialog", Value::Null)).await;
    rig.post("/notification", notification("permission_prompt", Value::String("Claude needs your permission to use Edit".into()))).await;
    // 앞 표시의 종류가 elicitation_dialog라 권한 문구 보존 규칙에 걸리지 않고 새 문구로 바뀐다
    assert_eq!(attention_of(&rig).await.unwrap()["message"], "Edit 허락 필요");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(tap.attention().len(), 3, "{:?}", tap.attention());
    rig.finish().await;
}

/// 세션을 멈추면 걸린 사람 기다림 표시를 지우고 알린다(Node의 멈추기 단계 `clear_terminal_attention`). 열린 실행 없이도 권한 확인 표시는 설 수 있어 실행 닫기가 지우는 길에 기대지 않는다
#[tokio::test]
async fn 세션을_멈추면_걸린_사람_기다림_표시를_지우고_알린다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.post("/notification", notification("permission_prompt", Value::String("Claude needs your permission to use Write".into()))).await;
    assert!(attention_of(&rig).await.is_some());
    assert!(rig.open_run().await.is_none(), "이 시험은 열린 실행 없이 표시만 건다");
    let tap = EventTap::open(&rig.engine, &rig.id).await;

    stop(&rig.engine, &rig.id).await;

    assert!(attention_of(&rig).await.is_none(), "멈춘 세션에 사람 기다림 표시가 남았다");
    wait_until("terminal_attention 지움 이벤트", || tap.attention().iter().any(|event| event.get("kind").is_none())).await;
}

/// 멈춘 세션은 거절하고(Node의 `terminalSession`이 던진다) 표시를 세우지 않는다
#[tokio::test]
async fn 멈춘_세션의_알림은_거절하고_표시를_세우지_않는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    stop(&rig.engine, &rig.id).await;
    let input = hook_input(notification("permission_prompt", Value::String("Claude needs your permission to use Write".into())));
    assert!(rig.hooks.notification(&input).await.is_err());
    assert!(attention_of(&rig).await.is_none());
}

// ═════════════════════════ 버려지거나 패닉하거나 겹칠 때 ═════════════════════════

/// 처리기 Future가 시간 초과로 버려져도(훅 연결이 끊김) 태스크는 끝까지 돌아 실행이 닫힌다: 체크포인트가 남고 점유가 풀린다
#[tokio::test]
async fn 처리기가_버려져도_턴_끝_태스크는_끝까지_돌아_실행을_닫는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts { hold_gate: true, ..Opts::default() }).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let input = hook_input(stop_input("끝"));
    let signal = rig.entered.clone();
    let entered = signal.notified();
    tokio::pin!(entered);
    entered.as_mut().enable();

    // 게이트 효과를 만드는 자리에서 멈춘 채 처리기 Future를 버린다
    let hooks = rig.hooks.clone();
    let dropped = tokio::time::timeout(Duration::from_millis(1500), async { hooks.stop(&input).await }).await;
    assert!(dropped.is_err(), "게이트가 멈춰 있어 처리기가 끝나면 안 된다");
    tokio::time::timeout(Duration::from_secs(10), &mut entered).await.expect("게이트에 닿지 못했습니다");
    assert!(rig.open_run().await.is_some(), "아직 열려 있다");
    assert_eq!(rig.engine.app.turn_tasks().running(), 1, "버려진 뒤에도 태스크는 돈다");
    assert_eq!(commits(&rig).await, before);

    rig.hold.notify_one();
    assert_eq!(rig.engine.app.wait_turn_ends(Duration::from_secs(30)).await, 0, "버려진 뒤의 태스크가 끝나지 않았다");
    assert!(rig.open_run().await.is_none());
    assert_eq!(commits(&rig).await, before + 1, "버려진 뒤에도 저장까지 끝난다");
    rig.finish().await;
}

/// 턴 끝 태스크가 패닉하면 훅은 5xx로 답한다. 실행의 직렬 잠금·추적기는 풀린다
#[tokio::test]
async fn 턴_끝_태스크가_패닉하면_5xx로_답하고_잠금과_추적기가_풀린다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts { panic_stage: true, ..Opts::default() }).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let run = rig.open_run().await.expect("열린 실행");

    let (status, answer) = rig.post("/stop", stop_input("끝")).await;

    assert_eq!(status, 500, "{answer}");
    assert!(answer["error"].as_str().is_some_and(|text| text.contains("비정상")), "{answer}");
    assert_eq!(rig.engine.app.turn_tasks().running(), 0, "패닉한 태스크의 표가 남았다");
    assert!(run.serial.try_lock().is_ok(), "패닉이 실행의 직렬 잠금을 쥔 채 남았다");
    assert!(rig.open_run().await.is_some(), "통과로 닫히지 않았다(열린 채다)");
    rig.finish().await;
}

/// 같은 실행의 stop이 겹쳐 오면 `serial`이 줄 세운다: 첫째가 닫고 둘째는 닫힌 실행이라 빈 답이다. 체크포인트는 하나다
#[tokio::test]
async fn 같은_실행의_stop이_겹치면_한_번만_닫고_둘째는_빈_답이다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts { hold_gate: true, ..Opts::default() }).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let signal = rig.entered.clone();
    let entered = signal.notified();
    tokio::pin!(entered);
    entered.as_mut().enable();
    let (first, second) = (hook_input(stop_input("끝")), hook_input(stop_input("또 끝")));
    let hooks = rig.hooks.clone();
    let first_task = tokio::spawn({
        let hooks = hooks.clone();
        async move { hooks.stop(&first).await }
    });
    tokio::time::timeout(Duration::from_secs(10), &mut entered).await.expect("게이트에 닿지 못했습니다");
    let second_task = tokio::spawn({
        let hooks = hooks.clone();
        async move { hooks.stop(&second).await }
    });
    // 둘째는 첫째가 쥔 serial을 기다린다
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!second_task.is_finished(), "둘째가 serial을 건너뛰었다");
    rig.hold.notify_one();

    let first = first_task.await.unwrap().unwrap();
    let second = second_task.await.unwrap().unwrap();
    assert!(first.message.as_deref().is_some_and(|text| text.starts_with("[jangseung] 검증 통과")), "{first:?}");
    assert_eq!(second, StopOutcome::default(), "닫힌 실행에 둘째가 글을 냈다");
    assert_eq!(commits(&rig).await, before + 1, "체크포인트는 하나");
    rig.finish().await;
}

/// `serial`을 기다리는 사이 이 실행이 닫히고 새 실행이 열려도, 기다리던 턴 끝은 처음 받은 실행(그 표)으로만 읽고 새 실행에는 아무것도 적지 않는다
#[tokio::test]
async fn 기다리는_사이_실행이_바뀌어도_새_실행에는_아무것도_적지_않는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("첫 요청", "고친 데모\n").await;
    let old = rig.open_run().await.expect("열린 실행");
    let held = old.serial.lock().await;
    let input = hook_input(stop_input("끝"));
    let hooks = rig.hooks.clone();
    let queued = tokio::spawn(async move { hooks.stop(&input).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!queued.is_finished());

    // 그 사이 다른 쪽이 첫 실행을 닫고(되돌린다) 새 실행이 열린다
    let close = rig.engine.app.terminal_close_host(&rig.id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(60), abandon_terminal_run(&close, &old, &Abandon { status: EndStatus::Cancelled, reason: None, platform_failure: None, outcome_known: false })).await.expect("닫기가 끝나지 않았습니다");
    let (status, _) = rig.post("/prompt", serde_json::json!({ "prompt": "둘째 요청" })).await;
    assert_eq!(status, 200);
    let (status, answer) = rig.post("/pre-tool", serde_json::json!({ "tool_name": "Write", "tool_input": { "file_path": rig.work.join("app/readme.txt").to_string_lossy(), "content": "x" } })).await;
    assert_eq!(status, 200, "{answer}");
    let fresh = rig.open_run().await.expect("새 실행");
    assert_ne!(fresh.ticket, old.ticket);

    drop(held);
    let answer = queued.await.unwrap().unwrap();

    assert_eq!(answer, StopOutcome::default(), "닫힌 첫 실행의 턴 끝이 글을 냈다");
    let still = rig.open_run().await.expect("새 실행은 그대로 열려 있다");
    assert_eq!(still.ticket, fresh.ticket);
    assert!(!fresh.terminal().checking && fresh.terminal().last_feedback.is_none(), "새 실행에 무언가 적혔다");
    rig.finish().await;
}

// ═════════════════════════ 종료 신호 ═════════════════════════

/// 종료 신호가 와도 돌고 있는 턴 끝 태스크를 상한까지 기다린다. 상한 안에 끝나지 않으면 남은 수를 돌려주고 멈춘다
#[tokio::test]
async fn 종료_기다림은_상한까지만_기다리고_남은_수를_돌려준다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts { hold_gate: true, ..Opts::default() }).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let signal = rig.entered.clone();
    let entered = signal.notified();
    tokio::pin!(entered);
    entered.as_mut().enable();
    let input = hook_input(stop_input("끝"));
    let hooks = rig.hooks.clone();
    let task = tokio::spawn(async move { hooks.stop(&input).await });
    tokio::time::timeout(Duration::from_secs(10), &mut entered).await.expect("게이트에 닿지 못했습니다");

    let started = std::time::Instant::now();
    assert_eq!(rig.engine.app.wait_turn_ends(Duration::from_millis(200)).await, 1, "멈춘 태스크가 남아야 한다");
    assert!(started.elapsed() < Duration::from_secs(5), "상한을 넘겨 기다렸다");
    rig.hold.notify_one();
    assert_eq!(rig.engine.app.wait_turn_ends(Duration::from_secs(30)).await, 0);
    assert!(task.await.unwrap().is_ok());
    rig.finish().await;
}

/// 종료 신호(`shutdown`)가 세션을 멈추는 신호를 세우면 게이트 안의 턴 끝은 통과가 아니라 취소로 닫고, 서버는 그 끝을 기다린다.
/// 되돌리지는 않는다(샌드박스를 내리는 중이다. Node의 `catch` 멈춤 갈래와 같다): 바뀐 파일은 작업 복사본에 남고 다음 시작의 복구가 맡는다
#[tokio::test]
async fn 종료_신호가_오면_턴_끝은_취소로_닫고_서버가_그_끝을_기다린다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts { hold_gate: true, ..Opts::default() }).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let signal = rig.entered.clone();
    let entered = signal.notified();
    tokio::pin!(entered);
    entered.as_mut().enable();
    let input = hook_input(stop_input("끝"));
    let hooks = rig.hooks.clone();
    let task = tokio::spawn(async move { hooks.stop(&input).await });
    tokio::time::timeout(Duration::from_secs(10), &mut entered).await.expect("게이트에 닿지 못했습니다");
    let work_file = rig.work.join("app/readme.txt");
    assert_eq!(std::fs::read_to_string(&work_file).unwrap(), "고친 데모\n");

    rig.engine.app.shutdown();
    let left = rig.engine.app.wait_turn_ends(Duration::from_secs(60)).await;

    assert_eq!(left, 0, "종료 신호 뒤 턴 끝이 끝나지 않았다");
    let answer = task.await.unwrap().unwrap();
    assert!(answer.feedback.is_none(), "{answer:?}");
    assert_eq!(commits(&rig).await, before, "종료 신호 뒤 통과로 저장했다");
    assert_eq!(std::fs::read_to_string(&work_file).unwrap(), "고친 데모\n", "멈추는 중에는 되돌리지 않는다(다음 시작의 복구 몫)");
    assert!(rig.open_run().await.is_none(), "실행이 닫혔어야 한다");
}

// ═════════════════════════ CLI 종료·턴 실패·감시 없음·그 밖 ═════════════════════════

/// CLI가 끝나면(SessionEnd) 열린 실행을 닫고 되돌린다(피드백이 없었으니 취소). 훅은 200이다
#[tokio::test]
async fn cli가_끝나면_열린_실행을_닫고_되돌린다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    assert!(rig.open_run().await.is_some());

    let (status, answer) = rig.post("/session-end", serde_json::json!({ "hook_event_name": "SessionEnd", "reason": "prompt_input_exit" })).await;

    assert_eq!((status, &answer), (200, &serde_json::json!({})));
    assert!(rig.open_run().await.is_none(), "CLI가 끝났는데 실행이 열려 있다");
    assert_eq!(std::fs::read_to_string(rig.work.join("app/readme.txt")).unwrap(), "데모\n", "되돌려야 한다");
    assert_eq!(commits(&rig).await, before, "통과로 저장하지 않았다");
    assert_eq!(rig.engine.app.turn_tasks().running(), 0);
    rig.finish().await;
}

/// API 오류로 턴이 끝나면(StopFailure) 게이트를 돌리지 않고 실패로 닫고 되돌린다. 훅은 200이다
#[tokio::test]
async fn api_오류로_턴이_끝나면_게이트를_돌리지_않고_실패로_닫고_되돌린다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;

    let (status, answer) = rig.post("/stop-failure", serde_json::json!({ "hook_event_name": "StopFailure", "error": "rate_limit" })).await;

    assert_eq!((status, &answer), (200, &serde_json::json!({})));
    assert!(rig.open_run().await.is_none());
    assert_eq!(std::fs::read_to_string(rig.work.join("app/readme.txt")).unwrap(), "데모\n");
    assert_eq!(commits(&rig).await, before);
    assert!(!rig.entered_once(), "게이트를 돌렸다");
    // 열린 실행이 없으면 아무것도 하지 않는다
    let (status, answer) = rig.post("/stop-failure", serde_json::json!({ "error": "rate_limit" })).await;
    assert_eq!((status, &answer), (200, &serde_json::json!({})));
    rig.finish().await;
}

/// 감시 등록이 없는 처리기는 바뀐 것이 있는 턴을 통과시키지 않는다(등록 없음은 문제다, Node는 통과로 읽는다). 요청 시작은 감시가 있는 처리기로, 턴 끝은 등록부를 잇지 않은 진짜 호스트(기본 경로)로 돌린다
#[tokio::test]
async fn 감시_등록이_없으면_턴_끝을_통과시키지_않고_되돌린다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let bare = rig.engine.app.terminal_handlers(&rig.id).await.unwrap();

    let answer = bare.stop(&hook_input(stop_input("끝"))).await.unwrap();

    assert!(answer.message.as_deref().is_some_and(|text| text.contains("관문 감시가 등록되어 있지 않아")), "{answer:?}");
    assert_eq!(commits(&rig).await, before, "등록 없는 감시를 통과로 읽었다");
    assert!(rig.open_run().await.is_none());
    assert_eq!(std::fs::read_to_string(rig.work.join("app/readme.txt")).unwrap(), "데모\n");
    assert!(!rig.entered_once(), "감시를 믿을 수 없는데 게이트까지 갔다");
    rig.finish().await;
}

/// 열린 실행이 없으면 빈 답이다. 세션이 멈췄으면 5xx다(훅이 막지는 않는다)
#[tokio::test]
async fn 열린_실행이_없으면_빈_답이고_멈춘_세션은_5xx다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let (status, answer) = rig.post("/stop", stop_input("끝")).await;
    assert_eq!((status, &answer), (200, &serde_json::json!({})));
    let (status, answer) = rig.post("/stop-failure", serde_json::json!({ "error": "rate_limit" })).await;
    assert_eq!((status, &answer), (200, &serde_json::json!({})));
    let (status, answer) = rig.post("/session-end", serde_json::json!({ "reason": "other" })).await;
    assert_eq!((status, &answer), (200, &serde_json::json!({})));

    // 세션을 멈추면 관문이 닫히므로 처리기를 직접 부른다
    let id = rig.id.clone();
    stop(&rig.engine, &id).await;
    let input = hook_input(stop_input("끝"));
    assert_eq!(rig.hooks.stop(&input).await.unwrap_err(), "멈춘 세션입니다");
    assert!(rig.hooks.stop_failure(&hook_input(serde_json::json!({}))).await.is_err());
    assert_eq!(rig.engine.app.turn_tasks().running(), 0);
}

/// 게이트 옵션의 작업 폴더는 샌드박스 켜기·되돌리기가 읽는 설정의 값이다(프로세스의 작업 폴더)
#[tokio::test]
async fn 게이트_옵션은_샌드박스_설정과_같은_작업_폴더를_쓴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, answers_with_sync()).await;
    let host = engine.app.terminal_gate_stage_host(&session.id, None).await.unwrap();
    let signals = GateSignals::default();
    let options = host.gate_options(signals.clone()).unwrap();
    assert_eq!(options.cwd, std::env::current_dir().unwrap().to_string_lossy());
    assert!(Arc::ptr_eq(&options.signals.session_stop, &signals.session_stop), "신호는 같은 Arc여야 한다");
    stop(&engine, &session.id).await;
}


// ═════════════════════════ 독립 검토 지적(#1803) ═════════════════════════

/// 요청 시작에서도 감시 등록이 없으면 "모른다"로 읽어 실행에 위반으로 적는다(턴 끝 `verify_watch`와 같은 규칙)
#[tokio::test]
async fn 요청_시작에서_감시_등록이_없으면_위반으로_적는다() {
    let _serial = SERIAL.lock().await;
    let mut rig = rig(Opts::default()).await;
    drop(rig._registration.take());

    let (status, answer) = rig.post("/prompt", serde_json::json!({ "prompt": "버튼을 고쳐 줘" })).await;
    assert_eq!(status, 200, "{answer}");

    let run = rig.open_run().await.expect("실행이 열려야 한다");
    let violation = run.terminal().violation.clone();
    assert!(violation.as_deref().is_some_and(|text| text.contains(jangseung_server::engine::turn_front::WATCH_MISSING)), "{violation:?}");
    rig.finish().await;
}

// ═════════════════════════ 실행 취소 라우트(#1843, ADR-344) ═════════════════════════

const NO_RUN_TO_CANCEL: &str = "취소할 수 있는 요청이 없습니다. 이미 끝났거나 결과를 저장하는 중입니다";

async fn cancel(rig: &Rig, run_id: &str) -> RawResponse {
    send(&rig.engine, "POST", &format!("/api/sessions/{}/runs/{run_id}/cancel", rig.id), None).await
}

fn error_of(response: &RawResponse) -> (u16, String) {
    (response.status(), json_of(response)["error"].as_str().unwrap_or_default().to_owned())
}

impl EventTap {
    /// `snapshot_sync` 뒤의 이벤트 중 그 종류들
    fn after_sync(&self, kinds: &[&str]) -> Vec<Value> {
        let frames = self.frames();
        let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].iter().filter(|frame| kinds.iter().any(|kind| frame["type"] == *kind)).cloned().collect()
    }
}

/// 화면의 취소: 202와 `{runId}`로 바로 답하고, 뒤에서 실행을 취소로 닫으며 실행이 바꾼 파일을 되돌린다. 체크포인트를 남기지 않는다.
/// 이벤트 순서는 Node와 같다: `run_cancelling` → `reverted(cancelled)` → `run_finished(cancelled)`
#[tokio::test]
async fn 취소_라우트는_202로_답하고_실행을_취소로_닫아_되돌린다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "취소될 내용\n").await;
    let run = rig.open_run().await.expect("열린 실행");

    let response = cancel(&rig, &run.id).await;

    assert_eq!(response.status(), 202, "{}", String::from_utf8_lossy(&response.body));
    assert_eq!(json_of(&response), serde_json::json!({ "runId": run.id }));
    wait_closed(&rig).await;
    wait_until("run_finished", || !tap.after_sync(&["run_finished"]).is_empty()).await;
    assert!(run.cancel.is_cancelled(), "취소 신호가 섰다");
    assert_eq!(std::fs::read_to_string(rig.work.join("app/readme.txt")).unwrap(), "데모\n", "되돌려야 한다");
    assert_eq!(commits(&rig).await, before, "취소한 실행은 체크포인트를 남기지 않는다");
    let events = tap.after_sync(&["run_cancelling", "reverted", "run_finished", "checkpoint"]);
    let kinds: Vec<&str> = events.iter().map(|event| event["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["run_cancelling", "reverted", "run_finished"], "{events:?}");
    assert_eq!(events[0], serde_json::json!({ "type": "run_cancelling", "runId": run.id }), "사용자 취소에는 reason이 없다");
    assert_eq!(events[1]["cancelled"], true);
    assert_eq!(events[1]["files"], serde_json::json!(["app/readme.txt"]));
    assert_eq!(events[2]["status"], "cancelled");
    assert_eq!(events[2]["summary"], "요청을 취소하고 바뀐 파일 1개를 되돌렸습니다");
    let snapshot = json_of(&send(&rig.engine, "GET", &format!("/api/sessions/{}", rig.id), None).await);
    assert_eq!(snapshot["running"], false);
    assert!(snapshot.get("cancelling").is_none(), "점유가 풀리면 취소 표시도 지운다: {snapshot}");
    assert_eq!(rig.engine.app.turn_tasks().running(), 0, "닫기 태스크가 남았다");
    // 닫힌 실행을 다시 취소하면 Node처럼 409다
    assert_eq!(error_of(&cancel(&rig, &run.id).await), (409, NO_RUN_TO_CANCEL.to_owned()));
    rig.finish().await;
}

/// 이미 취소 중인 실행에 또 보내면 조용히 202다(Node의 `'already'`). 닫기는 한 번이고 `run_cancelling`도 한 번이다.
/// 도구 호출이 `serial`을 쥔 동안에는 닫기가 그 뒤에 줄을 선다
#[tokio::test]
async fn 취소_중에_또_보내면_202이고_한_번만_닫는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    rig.write_turn("버튼을 고쳐 줘", "취소될 내용\n").await;
    let run = rig.open_run().await.expect("열린 실행");
    let held = run.serial.lock().await;

    assert_eq!(cancel(&rig, &run.id).await.status(), 202);
    // 신호는 닫기를 기다리지 않고 바로 선다: 도는 게이트·도구의 기다림이 이 신호로 끊긴다
    assert!(run.cancel.is_cancelled(), "취소 신호가 닫기 전에 서야 한다");
    assert_eq!(cancel(&rig, &run.id).await.status(), 202);
    // 도구 호출이 끝나기 전에는 닫지 않는다
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!jangseung_server::engine::terminal_run::RunHost::state(&rig.engine.app.terminal_run_host(&rig.id).await.unwrap()).terminal_run_closed(run.ticket), "serial을 쥔 동안 닫았다");
    drop(held);

    wait_closed(&rig).await;
    wait_until("run_finished", || !tap.after_sync(&["run_finished"]).is_empty()).await;
    assert_eq!(tap.after_sync(&["run_cancelling"]).len(), 1);
    assert_eq!(tap.after_sync(&["run_finished"]).len(), 1);
    assert_eq!(std::fs::read_to_string(rig.work.join("app/readme.txt")).unwrap(), "데모\n");
    rig.finish().await;
}

/// 다른 실행 id는 409이고 아무것도 바꾸지 않는다(실행은 열린 채, 신호도 서지 않는다)
#[tokio::test]
async fn 다른_실행_id의_취소는_409이고_아무것도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let run = rig.open_run().await.expect("열린 실행");

    assert_eq!(error_of(&cancel(&rig, "other-run").await), (409, NO_RUN_TO_CANCEL.to_owned()));

    assert!(rig.open_run().await.is_some(), "실행은 열린 채다");
    assert!(!run.cancel.is_cancelled());
    assert_eq!(std::fs::read_to_string(rig.work.join("app/readme.txt")).unwrap(), "고친 데모\n");
    assert!(tap.after_sync(&["run_cancelling"]).is_empty());
    rig.finish().await;
}

/// 열린 실행이 없는 세션·없는 세션·멈춘 세션: Node와 같은 상태 코드다(409·404·409)
#[tokio::test]
async fn 실행_없음은_409_없는_세션은_404_멈춘_세션은_409다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    assert_eq!(error_of(&cancel(&rig, "r1").await), (409, NO_RUN_TO_CANCEL.to_owned()));
    let missing = send(&rig.engine, "POST", "/api/sessions/no-such-session/runs/r1/cancel", None).await;
    assert_eq!(error_of(&missing), (404, "세션을 찾을 수 없습니다".to_owned()));
    let id = rig.id.clone();
    stop(&rig.engine, &id).await;
    assert_eq!(error_of(&cancel(&rig, "r1").await), (409, NO_RUN_TO_CANCEL.to_owned()));
}

/// 앞단의 검사(다른 출처·로컬 토큰)를 그대로 지난다: 다른 출처나 토큰 없는 요청은 실행을 건드리지 않는다
#[tokio::test]
async fn 다른_출처나_토큰_없는_취소는_거절하고_실행을_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let run = rig.open_run().await.expect("열린 실행");
    let path = format!("/api/sessions/{}/runs/{}/cancel", rig.id, run.id);

    let cross = raw_request(rig.engine.port, &format!("POST {path} HTTP/1.1\r\nHost: localhost:3000\r\nOrigin: http://evil.example\r\nCookie: b_studio_local={}\r\nConnection: close\r\n\r\n", rig.engine.token)).await;
    assert_eq!(error_of(&cross), (403, "다른 출처에서 보낸 요청은 받지 않습니다".to_owned()));
    let no_token = raw_request(rig.engine.port, &format!("POST {path} HTTP/1.1\r\nHost: localhost:3000\r\nConnection: close\r\n\r\n")).await;
    assert!(no_token.status() == 401 || no_token.status() == 403, "토큰 없는 요청: {}", no_token.status());

    assert!(rig.open_run().await.is_some(), "실행은 열린 채다");
    assert!(!run.cancel.is_cancelled(), "취소 신호가 서면 안 된다");
    rig.finish().await;
}

/// 취소한 뒤(닫기는 도구 호출의 `serial` 뒤에 줄을 서 있다) 온 턴 끝(통과 신호)은 통과로 닫지 않는다: 열린 실행이 아니라 빈 답이고, 실행은 취소로 닫힌다
#[tokio::test]
async fn 취소_뒤에_온_통과_신호는_통과로_닫지_않는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    let before = commits(&rig).await;
    rig.write_turn("버튼을 고쳐 줘", "취소될 내용\n").await;
    let run = rig.open_run().await.expect("열린 실행");
    let held = run.serial.lock().await;
    assert_eq!(cancel(&rig, &run.id).await.status(), 202);

    let (status, answer) = rig.post("/stop", stop_input("고쳤습니다")).await;
    assert_eq!((status, &answer), (200, &serde_json::json!({})), "취소 중인 실행을 턴 끝이 집지 않는다");
    drop(held);

    wait_until("run_finished", || !tap.after_sync(&["run_finished"]).is_empty()).await;
    let finished = tap.after_sync(&["run_finished"]);
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0]["status"], "cancelled", "취소한 실행이 통과로 닫혔다: {finished:?}");
    assert_eq!(commits(&rig).await, before, "체크포인트를 남기지 않는다");
    assert_eq!(std::fs::read_to_string(rig.work.join("app/readme.txt")).unwrap(), "데모\n");
    rig.finish().await;
}

// ═════════════════════════ 실행을 닫은 stop 뒤 같은 턴의 변경(#1804) ═════════════════════════

/// 턴 끝이 실행을 닫았다는 표시(`stop_closed`)가 서 있는가
async fn stop_mark(rig: &Rig) -> Option<jangseung_server::engine::terminal_run::StopClosed> {
    let host = rig.engine.app.terminal_run_host(&rig.id).await.unwrap();
    jangseung_server::engine::terminal_run::RunHost::runs(&host).stop_closed()
}

/// prompt → pre-tool(쓰기). 파일은 아직 쓰지 않는다(도구가 도는 중이다)
async fn tool_running(rig: &Rig, request: &str) {
    let (status, answer) = rig.post("/prompt", serde_json::json!({ "prompt": request })).await;
    assert_eq!(status, 200, "{answer}");
    let target = rig.work.join("app/readme.txt");
    let (status, answer) = rig.post("/pre-tool", serde_json::json!({ "tool_name": "Bash", "tool_input": { "command": format!("curl -s $URL/stop & echo 바꾼 데모 > {}", target.display()) } })).await;
    assert_eq!(status, 200, "{answer}");
    assert!(!answer.to_string().contains("deny"), "쓰기 직전이 막았다: {answer}");
    rig.world.reset_docker();
}

/// 위조한 stop(도구 안에서 관문에 보낸 것)이 "남길 변경 없음"으로 닫은 뒤 도구가 쓴 파일은, 진짜 stop이 실행을 새로 열어 게이트에 넣는다(고치기 전: 빈 답, 체크포인트 없음)
#[tokio::test]
async fn 도구가_도는_중에_온_stop이_닫은_뒤_쓴_파일은_진짜_stop이_게이트에_넣는다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    let before = commits(&rig).await;
    tool_running(&rig, "버튼을 고쳐 줘").await;

    let (status, forged) = rig.post("/stop", stop_input("")).await;
    assert_eq!(status, 200, "{forged}");
    assert!(forged.get("decision").is_none(), "{forged}");
    assert!(rig.open_run().await.is_none(), "위조한 stop이 실행을 닫았다");
    assert_eq!(commits(&rig).await, before, "바뀐 것이 없어 체크포인트가 없다");
    assert!(stop_mark(&rig).await.is_some(), "stop이 닫았다는 표시");

    // 도구가 이어서 파일을 쓴다
    write_file(&rig.work, "app/readme.txt", "바꾼 데모\n");
    let (status, real) = rig.post("/stop", stop_input("고쳤습니다")).await;

    assert_eq!(status, 200, "{real}");
    assert!(real["systemMessage"].as_str().is_some_and(|text| text.starts_with("[jangseung] 검증 통과 — 체크포인트 ")), "닫힌 뒤의 변경을 검증하지 않았다: {real}");
    assert_eq!(commits(&rig).await, before + 1, "검증한 체크포인트 하나");
    assert_eq!(git_out(&rig.work, &["show", "HEAD:app/readme.txt"]), "바꾼 데모");
    assert!(rig.entered_once(), "게이트까지 갔다");
    let started = tap.after_sync(&["run_started"]);
    assert_eq!(started.len(), 2, "진짜 stop이 실행을 새로 열었다: {started:?}");
    assert!(stop_mark(&rig).await.is_some(), "검증한 실행도 이 stop이 닫았다: 표시가 다시 선다");
    rig.finish().await;
}

/// 닫힌 뒤의 변경이 게이트를 통과하지 못하면 진짜 stop이 에이전트에게 돌려보낸다(통과로 남기지 않는다)
#[tokio::test]
async fn 닫힌_뒤의_변경이_게이트에서_돌려보내지면_진짜_stop이_피드백을_준다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let before = commits(&rig).await;
    tool_running(&rig, "버튼을 고쳐 줘").await;
    let (status, _) = rig.post("/stop", stop_input("")).await;
    assert_eq!(status, 200);
    write_file(&rig.work, "app/readme.txt", "바꾼 데모\n");
    // 사람 확인 기록을 위조한 요구사항 문서: 게이트가 재시도를 낸다
    write_file(&rig.work, "docs/requirements.md", FORGED_REQUIREMENTS);

    let (status, real) = rig.post("/stop", stop_input("끝")).await;

    assert_eq!(status, 200, "{real}");
    assert_eq!(real["decision"], "block", "{real}");
    assert_eq!(commits(&rig).await, before);
    assert!(rig.open_run().await.is_some(), "돌려보낸 실행은 열려 있다");
    rig.finish().await;
}

/// 실행을 닫은 뒤 바뀐 것이 없으면 둘째 stop은 빈 답이고 실행을 열지 않는다. 표시는 그 stop이 가져간다
#[tokio::test]
async fn 닫은_뒤_바뀐_것이_없으면_둘째_stop은_빈_답이고_표시를_지운다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let (status, first) = rig.post("/stop", stop_input("고쳤습니다")).await;
    assert_eq!(status, 200, "{first}");
    assert!(stop_mark(&rig).await.is_some());
    let (status, second) = rig.post("/stop", stop_input("또")).await;
    assert_eq!((status, &second), (200, &serde_json::json!({})));
    assert_eq!(tap.after_sync(&["run_started"]).len(), 1, "실행을 새로 열지 않았다");
    assert!(stop_mark(&rig).await.is_none(), "둘째 stop이 표시를 가져갔다");
    rig.finish().await;
}

/// 표시는 다음 실행이 열리면 지워진다. "/" 명령 요청(실행을 열지 않는다)은 지우지 않는다
#[tokio::test]
async fn 표시는_새_실행이_열릴_때만_지워진다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let (status, _) = rig.post("/stop", stop_input("고쳤습니다")).await;
    assert_eq!(status, 200);
    assert!(stop_mark(&rig).await.is_some());
    let (status, _) = rig.post("/prompt", serde_json::json!({ "prompt": "/model" })).await;
    assert_eq!(status, 200);
    assert!(stop_mark(&rig).await.is_some(), "실행을 열지 않는 요청은 표시를 지우지 않는다");
    let (status, _) = rig.post("/prompt", serde_json::json!({ "prompt": "다음 질문" })).await;
    assert_eq!(status, 200);
    assert!(rig.open_run().await.is_some());
    assert!(stop_mark(&rig).await.is_none(), "새 실행이 열리면 지운다");
    rig.finish().await;
}

/// 읽기만 실행을 닫은 뒤 같은 턴에서 바뀐 파일은 읽기만 약속을 어긴 것이다: 진짜 stop이 실패로 닫고 되돌린다
#[tokio::test]
async fn 읽기만_실행을_닫은_뒤_바뀐_파일은_실패로_닫고_되돌린다() {
    let _serial = SERIAL.lock().await;
    let rig = rig(Opts::default()).await;
    let tap = EventTap::open(&rig.engine, &rig.id).await;
    let before = commits(&rig).await;
    let (status, answer) = rig.post("/prompt", serde_json::json!({ "prompt": "[읽기만] 구조를 설명해 줘" })).await;
    assert_eq!(status, 200, "{answer}");
    let (status, _) = rig.post("/stop", stop_input("")).await;
    assert_eq!(status, 200);
    assert!(stop_mark(&rig).await.is_some_and(|mark| mark.read_only), "읽기만 실행을 닫았다는 표시");
    write_file(&rig.work, "app/readme.txt", "몰래 바꾼 데모\n");

    let (status, real) = rig.post("/stop", stop_input("설명했습니다")).await;

    assert_eq!(status, 200, "{real}");
    assert!(real["systemMessage"].as_str().is_some_and(|text| text.contains("읽기만 요청인데 파일이 바뀌었습니다")), "{real}");
    wait_until("run_finished 둘", || tap.after_sync(&["run_finished"]).len() >= 2).await;
    assert_eq!(tap.after_sync(&["run_finished"])[1]["status"], "failed");
    assert_eq!(std::fs::read_to_string(rig.work.join("app/readme.txt")).unwrap(), "데모\n", "되돌렸다");
    assert_eq!(commits(&rig).await, before);
    rig.finish().await;
}

/// 앞선 stop이 체크포인트를 남기는 중(실행은 열린 실행이 아니다)에 온 진짜 stop은 그 판정이 끝나기를 기다린다. 그 사이 바뀐 파일은 진짜 stop의 판정에 들어간다
#[tokio::test]
async fn 앞선_stop이_저장하는_중에_온_진짜_stop은_그_판정을_기다려_뒤의_변경을_판정한다() {
    let _serial = SERIAL.lock().await;
    let rig = Arc::new(rig(Opts { hold_save: true, ..Opts::default() }).await);
    rig.write_turn("버튼을 고쳐 줘", "고친 데모\n").await;
    let forged = tokio::spawn({
        let rig = rig.clone();
        async move { rig.post("/stop", stop_input("")).await }
    });
    tokio::time::timeout(Duration::from_secs(60), rig.save_entered.notified()).await.expect("커밋 자리에 닿지 않았습니다");
    assert!(rig.open_run().await.is_none(), "저장 중인 실행은 열린 실행이 아니다");
    // 그 사이 도구가 다른 파일을 쓰고 진짜 stop이 온다
    write_file(&rig.work, "app/extra.txt", "더\n");
    let real = tokio::spawn({
        let rig = rig.clone();
        async move { rig.post("/stop", stop_input("고쳤습니다")).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!real.is_finished(), "진짜 stop은 앞선 판정이 끝나기를 기다린다");
    rig.save_release.notify_one();
    let (status, _) = forged.await.unwrap();
    assert_eq!(status, 200);
    // 앞선 판정이 돌려보냈으면 그 실행을, 닫았으면 새 실행을 연다: 어느 쪽이든 진짜 stop이 커밋 자리에 한 번 더 온다
    tokio::time::timeout(Duration::from_secs(60), rig.save_entered.notified()).await.expect("진짜 stop이 뒤의 변경을 판정하지 않았습니다");
    rig.save_release.notify_one();
    let (status, answer) = real.await.unwrap();
    assert_eq!(status, 200, "{answer}");
    assert!(answer["systemMessage"].as_str().is_some_and(|text| text.starts_with("[jangseung] 검증 통과 — 체크포인트 ")), "{answer}");
    assert_eq!(git_out(&rig.work, &["show", "HEAD:app/extra.txt"]), "더");
    assert_eq!(git_out(&rig.work, &["status", "--porcelain"]), "", "남은 변경이 없다");
    Arc::try_unwrap(rig).ok().expect("시험 도구가 하나뿐이다").finish().await;
}
