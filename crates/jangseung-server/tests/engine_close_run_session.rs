//! 터미널 실행 닫기의 조립(`engine/close_run.rs`, H6a-4b, ADR-301, #1662)을 진짜 세션 위에서 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다.
//!
//! 진짜 세션(엔진판) + 가짜 docker(`vectors/boot-fake-docker.sh`)로 세션을 만들고(켜거나 켜지 않고) 실행을 열고(`begin_terminal_run`) 닫는다. 되돌리기는 진짜 git, 알림은 진짜 이벤트 통로·저장 파일이다.
//! 순서·갈래는 가짜 효과로 `engine_close_run.rs`가 본다. 모든 폴더는 임시 폴더다. 진짜 docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다.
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

/// 동기화 확인(`docker run --rm … busybox sh -c <스크립트> sh <파일…>`)을 흉내 내는 조각: 호스트의 실제 파일 해시를 "해시 경로"로 돌려준다(없으면 `MISSING`)
const SYNC_ANSWER: &str = "r=${6%:/project:ro}\nshift 11\nfor f in \"$@\"; do\n  if [ -e \"$r/$f\" ]; then h=$(shasum -a 256 \"$r/$f\" | cut -d ' ' -f 1); else h=MISSING; fi\n  echo \"$h $f\"\ndone\n";
const LOGS: &str = "app-1  | 2026-09-10T11:48:35.123456789Z listening on 3000\napp-1  | 2026-09-10T11:48:36.000000000Z crashed: boom\n";
const REFUSED_RUN_CLOSED: &str = jangseung_session::terminal_text::TERMINAL_RUN_CLOSED_DENY;

fn write_file(root: &std::path::Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// 이벤트 통로를 열어 두고 받은 조각을 모은다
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

    /// `snapshot_sync` 뒤에 온 이벤트(이 시험이 일으킨 것)
    fn after_sync(&self) -> Vec<Value> {
        let frames = self.frames();
        let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].to_vec()
    }

    fn of_type(&self, kind: &str) -> Vec<Value> {
        self.after_sync().into_iter().filter(|frame| frame["type"] == kind).collect()
    }

    /// 서비스 하나의 `service` 이벤트 상태 열
    fn states(&self, service: &str) -> Vec<String> {
        self.after_sync().iter().filter(|frame| frame["type"] == "service" && frame["service"] == service).map(|frame| frame["state"].as_str().unwrap_or("?").to_owned()).collect()
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run(handlers: &Arc<dyn GatewayHandlers>, name: &str, args: &str) -> ToolOutcome {
    tokio::time::timeout(Duration::from_secs(90), handlers.run_tool(name, args)).await.expect("90초 안에 끝나지 않았습니다").unwrap()
}

/// 켜기를 끝낸다(첫 도구 호출이 켠다). 켜기의 docker 호출은 기록에서 센다
async fn boot_by_tool(handlers: &Arc<dyn GatewayHandlers>) {
    let outcome = run(handlers, "service_stats", "{}").await;
    assert!(outcome.ok, "{}", outcome.content);
}

/// 다시 띄우기가 부르는 호출(동기화 확인 `run`, `build`, `up`). 켜기 뒤 감시(로그 따라가기·사용량)의 호출은 세지 않는다
fn restart_calls(world: &World) -> Vec<Vec<String>> {
    world.calls().into_iter().filter(|args| args.first().map(String::as_str) == Some("run") || args.iter().any(|arg| arg == "up" || arg == "build")).collect()
}

/// 실패 뒤 최근 로그 읽기(`logs --tail 60`, 따라가지 않음). 켜기 뒤 감시의 `logs --follow`는 세지 않는다
fn recent_log_calls(world: &World) -> Vec<Vec<String>> {
    world.calls().into_iter().filter(|args| args.iter().any(|arg| arg == "logs") && !args.iter().any(|arg| arg == "--follow")).collect()
}

fn recreate_calls(world: &World) -> Vec<Vec<String>> {
    world.calls().into_iter().filter(|args| args.iter().any(|arg| arg == "--force-recreate")).collect()
}

fn sync_calls(world: &World) -> Vec<Vec<String>> {
    world.calls().into_iter().filter(|args| args.first().map(String::as_str) == Some("run")).collect()
}

/// 동기화 호출이 넘긴 파일 목록(`… sh -c <스크립트> sh <파일…>`에서 두 번째 `sh` 뒤)
fn synced_files(call: &[String]) -> Vec<String> {
    call[11..].to_vec()
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("kill").args(["-0", &pid.to_string()]).stderr(std::process::Stdio::null()).status().map(|status| status.success()).unwrap_or(false)
}


// ═════════════════════════ 되돌린 뒤 서비스 다시 띄우기·reverted (H6a-3, ADR-299) ═════════════════════════

use jangseung_guard::js_json::{self, JsValue};
use jangseung_server::engine::boot_run::LiveBoot;
use jangseung_server::engine::json_out;
use jangseung_server::engine::revert_restart::{reverted_event, unsettled_of, AfterRevert, RevertRequest, RevertedFiles};
use jangseung_session::git_realign::{revert_tail, RevertTail};

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn text_of(value: &JsValue) -> String {
    json_out::stringify(value)
}

struct Live {
    session: Session,
    boot: Arc<LiveBoot>,
}

/// 세션을 만들고 켠다. 켠 뒤 가짜 docker의 호출 기록과 번호표를 비우고 `answers`를 다시 건다
async fn booted(world: &World, engine: &Engine, answers: Vec<(String, String)>) -> Live {
    booted_with(world, engine, answers.clone(), answers).await
}

/// 켜기에는 `boot_answers`를, 켠 뒤(번호표를 비운 다음)에는 `after_answers`를 건다
async fn booted_with(world: &World, engine: &Engine, boot_answers: Vec<(String, String)>, after_answers: Vec<(String, String)>) -> Live {
    let session = make_session(world, engine, boot_answers).await;
    let (boot, _) = engine.app.live_session(&session.id).expect("살아 있는 세션");
    engine.app.ensure_booted(&session.id).await.expect("켜기");
    world.reset_docker();
    world.answers(&after_answers);
    Live { session, boot }
}

fn report_text(report: &JsValue) -> String {
    text_of(report)
}

fn prop<'a>(value: &'a JsValue, key: &str) -> &'a JsValue {
    value.prop(key).unwrap_or_else(|| panic!("{key}가 없습니다: {}", text_of(value)))
}

fn elapsed_free(report: &JsValue) -> String {
    // `sync.elapsedMs`는 시계에 달린 값이라 글자 비교에서 뺀다
    let mut text = report_text(report);
    if let Some(start) = text.find("\"elapsedMs\":") {
        let end = start + text[start..].find(['}', ',']).unwrap();
        text.replace_range(start..end, "\"elapsedMs\":0");
    }
    text
}



// ═════════════════════════ 터미널 실행 닫기의 조립(H6a-4b, ADR-301) ═════════════════════════

use jangseung_server::engine::close_run::{abandon_terminal_run, settle_terminal_run, Abandon, EngineCloseHost, Settled};
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_prompt::PromptHost;
use jangseung_server::engine::terminal_run::{begin_terminal_run, ActiveRun, BeginOptions, Begun, EngineRunHost, RunEffects, RunHost};
use jangseung_session::outcome::FinishedStatus;
use jangseung_session::terminal::EndStatus;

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

struct Closing {
    run_host: EngineRunHost,
    close: EngineCloseHost,
    run: Arc<ActiveRun>,
}

/// 실행을 연다(`begin_terminal_run`). 닫기 호스트는 같은 세션에 묶인다
async fn open(engine: &Engine, id: &str, request: &str) -> Closing {
    let run_host = engine.app.terminal_run_host(id).await.unwrap();
    let begun = tokio::time::timeout(Duration::from_secs(20), begin_terminal_run(&run_host, &Passing, request, BeginOptions { from_prompt: true, read_only: Some(false) })).await.unwrap().unwrap();
    let Begun::Opened(run) = begun else { panic!("열려야 한다") };
    let close = engine.app.terminal_close_host(id).await.unwrap();
    Closing { run_host, close, run }
}

async fn abandon(closing: &Closing, status: EndStatus, reason: Option<&str>, platform_failure: Option<&str>) -> String {
    tokio::time::timeout(Duration::from_secs(90), abandon_terminal_run(&closing.close, &closing.run, &Abandon { status, reason, platform_failure, outcome_known: false })).await.expect("닫기가 90초 안에 끝나지 않았습니다")
}

fn snapshot_of(engine: &Engine, id: &str) -> jangseung_guard::js_json::JsValue {
    let (_, shared) = engine.app.live_session(id).expect("세션");
    let table = shared.lock().unwrap();
    table.get(id).unwrap().snapshot().clone()
}

fn types(tap: &EventTap) -> Vec<String> {
    tap.after_sync().iter().map(|frame| frame["type"].as_str().unwrap_or("?").to_owned()).collect()
}

fn answers_with_sync() -> Vec<(String, String)> {
    with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)])
}

/// 켠 세션에서 실패로 닫으면: 변경을 되돌리고(진짜 git) 서비스를 다시 띄우고 `reverted` → `run_finished` 순서로 알린다. 다음 요청에 알릴 글이 쌓이고 점유가 풀리고 저장 파일에 끝 알림이 남는다
#[tokio::test]
async fn 켠_세션의_실패한_실행을_닫으면_되돌리고_다시_띄우고_끝을_알리고_저장한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, answers_with_sync()).await;
    let id = live.session.id.clone();
    let work = world.work_dir(&id);
    let closing = open(&engine, &id, "화면을 고쳐 주세요").await;
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    write_file(&work, "app/new.ts", "export {};\n");
    let tap = EventTap::open(&engine, &id).await;
    assert!(snapshot_of(&engine, &id).prop("running").is_some_and(|running| matches!(running, JsValue::Bool(true))), "닫기 전에는 실행 중");

    let summary = abandon(&closing, EndStatus::Failed, Some("검증을 통과하지 못했습니다"), None).await;

    assert_eq!(summary, "검증을 통과하지 못했습니다\n\n바뀐 파일 2개를 되돌렸습니다(대화 탭에서 되살릴 수 있습니다).");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n");
    assert!(!work.join("app/new.ts").exists());
    wait_until("run_finished 이벤트", || !tap.of_type("run_finished").is_empty()).await;
    let order = types(&tap);
    let at = |kind: &str| order.iter().position(|item| item == kind).unwrap_or_else(|| panic!("{kind}가 없다: {order:?}"));
    assert!(at("reverted") < at("run_finished"), "{order:?}");
    let finished = &tap.of_type("run_finished")[0];
    assert_eq!(finished["status"], "failed");
    assert_eq!(finished["summary"], summary.as_str());
    assert_eq!(finished["runId"], closing.run.id.as_str());
    assert!(finished["durationMs"].is_number());
    assert_eq!(tap.of_type("reverted")[0]["files"], serde_json::json!(["app/new.ts", "app/readme.txt"]));
    // 다음 요청의 에이전트에게 알릴 글, 점유, 거울, 열린 실행 자리
    let notes = PromptHost::take_notes(&closing.run_host);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("(\"화면을 고쳐 주세요\")") && notes[0].contains("되돌린 파일 2개: app/new.ts, app/readme.txt."), "{}", notes[0]);
    assert!(!closing.run_host.state().busy());
    assert!(closing.close.current_run().is_none());
    assert!(matches!(snapshot_of(&engine, &id).prop("running"), Some(JsValue::Bool(false))), "{:?}", snapshot_of(&engine, &id).prop("running"));
    // 저장 파일에도 끝 알림이 쌓였다(emit이 저장을 예약하는 것과 같다)
    let saved = std::fs::read_to_string(world.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))).unwrap();
    assert!(saved.contains("\"type\":\"run_finished\""), "저장 파일에 run_finished가 없다");
    // 점유가 풀렸으니 다음 실행을 열 수 있다
    let again = begin_terminal_run(&closing.run_host, &Passing, "다음 요청", BeginOptions { from_prompt: true, read_only: Some(false) }).await.unwrap();
    assert!(matches!(again, Begun::Opened(_)), "{again:?}");
    stop(&engine, &id).await;
}

/// 켠 적 없는 세션: 컨테이너 없이 작업 복사본만 되돌리고 `reverted`는 `restarted: []`다(docker를 부르지 않는다)
#[tokio::test]
async fn 켠_적_없는_세션은_작업_복사본만_되돌리고_서비스를_다시_띄우지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let closing = open(&engine, &session.id, "요청").await;
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    let tap = EventTap::open(&engine, &session.id).await;
    let summary = abandon(&closing, EndStatus::Failed, Some("실패"), None).await;
    assert_eq!(summary, "실패\n\n바뀐 파일 1개를 되돌렸습니다(대화 탭에서 되살릴 수 있습니다).");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n");
    wait_until("run_finished 이벤트", || !tap.of_type("run_finished").is_empty()).await;
    assert_eq!(tap.of_type("reverted")[0]["restarted"], serde_json::json!([]));
    assert!(restart_calls(&world).is_empty(), "{:?}", restart_calls(&world));
    stop(&engine, &session.id).await;
}

/// 되돌리지 못하면(보관본을 쓰지 못한다) 파일은 그대로고, 이유가 끝 글에 적히고, 알림은 쌓이지 않으며, 그래도 끝까지 닫는다
#[tokio::test]
async fn 되돌리지_못하면_이유를_끝_글에_적고_알림을_쌓지_않고_끝까지_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, answers_with_sync()).await;
    let id = live.session.id.clone();
    let work = world.work_dir(&id);
    let closing = open(&engine, &id, "요청").await;
    std::fs::create_dir_all(work.join(".git/b-studio")).unwrap();
    std::fs::write(work.join(".git/b-studio/discarded"), "막는 파일").unwrap();
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    let tap = EventTap::open(&engine, &id).await;
    let summary = abandon(&closing, EndStatus::Failed, Some("실패"), None).await;
    let reason = summary.strip_prefix("실패\n\n변경을 되돌리지 못했습니다: ").and_then(|rest| rest.strip_suffix('.')).unwrap_or_else(|| panic!("{summary}"));
    assert!(!reason.trim().is_empty(), "되돌리지 못한 이유가 글에 적혀야 한다: {summary}");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "바뀐 데모\n", "되돌리지 못했으면 파일은 그대로다");
    wait_until("run_finished 이벤트", || !tap.of_type("run_finished").is_empty()).await;
    assert_eq!(tap.of_type("run_finished")[0]["summary"], summary.as_str());
    assert!(tap.of_type("reverted").is_empty());
    assert!(PromptHost::take_notes(&closing.run_host).is_empty());
    assert!(!closing.run_host.state().busy());
    stop(&engine, &id).await;
}

/// 샌드박스·도커 쪽 문제: 되돌리지 않고 알림 + 끝 알림에 platformFailure
#[tokio::test]
async fn 플랫폼_쪽_문제는_되돌리지_않고_알린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, answers_with_sync()).await;
    let id = live.session.id.clone();
    let work = world.work_dir(&id);
    let closing = open(&engine, &id, "요청").await;
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    let tap = EventTap::open(&engine, &id).await;
    let summary = abandon(&closing, EndStatus::Failed, Some("검증 못함"), Some("도커가 응답하지 않습니다")).await;
    assert_eq!(summary, "검증 못함\n\n변경은 되돌리지 않았습니다.");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "바뀐 데모\n");
    wait_until("run_finished 이벤트", || !tap.of_type("run_finished").is_empty()).await;
    let order = types(&tap);
    assert!(order.iter().position(|kind| kind == "notice") < order.iter().position(|kind| kind == "run_finished"), "{order:?}");
    assert!(tap.of_type("notice")[0]["text"].as_str().unwrap().ends_with("도커가 응답하지 않습니다"));
    assert_eq!(tap.of_type("run_finished")[0]["platformFailure"], "도커가 응답하지 않습니다");
    assert!(tap.of_type("reverted").is_empty());
    stop(&engine, &id).await;
}

/// 멈추는 중이면 되돌리지 않고 끝 알림을 내지 않는다. 돌려주는 값은 사유 그대로다
#[tokio::test]
async fn 멈추는_중이면_되돌리지_않고_끝_알림을_내지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, answers_with_sync()).await;
    let id = live.session.id.clone();
    let work = world.work_dir(&id);
    let closing = open(&engine, &id, "요청").await;
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    let tap = EventTap::open(&engine, &id).await;
    // 수명 코어가 멈추기를 시작했다(멈추기의 나머지 단계는 이 시험이 돌리지 않는다)
    assert!(matches!(closing.run_host.state().begin_stop(), jangseung_session::status::BeginStop::Started));
    let summary = abandon(&closing, EndStatus::Failed, Some("사유 글"), None).await;
    assert_eq!(summary, "사유 글");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "바뀐 데모\n", "멈추는 중에는 되돌리지 않는다");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(tap.of_type("run_finished").is_empty() && tap.of_type("reverted").is_empty(), "{:?}", types(&tap));
    assert!(closing.close.current_run().is_none());
}

/// 사람을 기다린다는 표시는 닫힌 실행에서 지워지고 알려진다
#[tokio::test]
async fn 닫으면_사람을_기다린다는_표시를_지우고_알린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let closing = open(&engine, &session.id, "요청").await;
    assert!(engine.app.set_terminal_attention_for_test(&session.id));
    assert!(snapshot_of(&engine, &session.id).prop("terminalAttention").is_some());
    let tap = EventTap::open(&engine, &session.id).await;
    settle_terminal_run(&closing.close, &closing.run, &Settled { status: FinishedStatus::Done, summary: "통과", incomplete: None, unguarded_writes: false }).await;
    assert!(snapshot_of(&engine, &session.id).prop("terminalAttention").is_none());
    wait_until("terminal_attention 이벤트", || !tap.of_type("terminal_attention").is_empty()).await;
    assert_eq!(tap.of_type("run_finished")[0]["status"], "done");
    stop(&engine, &session.id).await;
}

/// 모델 관측: 게이트까지 간 실행만, 통과(`done`)·실패(`failed`, 플랫폼 문제 없음)만, 세션에 정한 모델이 있을 때만 남는다
#[tokio::test]
async fn 관측은_게이트까지_간_실행의_통과와_실패만_남긴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    assert!(engine.app.set_model_id_for_test(&session.id, "claude-sonnet"));
    // 게이트까지 가지 않은 실행: 남기지 않는다
    let first = open(&engine, &session.id, "첫째").await;
    abandon(&first, EndStatus::Failed, Some("실패"), None).await;
    assert_eq!(world.observed(), None, "게이트까지 가지 않았다");
    // 게이트까지 간 실패: 실패로 남는다
    let second = open(&engine, &session.id, "둘째").await;
    second.run.terminal().gate_reached = true;
    abandon(&second, EndStatus::Failed, Some("실패"), None).await;
    let list = world.observed().expect("관측 파일");
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["modelId"], "claude-sonnet");
    assert_eq!(list[0]["passed"], false);
    // 게이트까지 간 취소·플랫폼 문제: 남기지 않는다
    let third = open(&engine, &session.id, "셋째").await;
    third.run.terminal().gate_reached = true;
    abandon(&third, EndStatus::Cancelled, None, None).await;
    let fourth = open(&engine, &session.id, "넷째").await;
    fourth.run.terminal().gate_reached = true;
    abandon(&fourth, EndStatus::Failed, Some("실패"), Some("도커 죽음")).await;
    assert_eq!(world.observed().unwrap().as_array().unwrap().len(), 1);
    // 게이트까지 간 통과: 통과로 남는다
    let fifth = open(&engine, &session.id, "다섯째").await;
    fifth.run.terminal().gate_reached = true;
    settle_terminal_run(&fifth.close, &fifth.run, &Settled { status: FinishedStatus::Done, summary: "통과", incomplete: None, unguarded_writes: false }).await;
    let list = world.observed().unwrap();
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[1]["passed"], true);
    stop(&engine, &session.id).await;
}

// ═════════════════════════ Git 맞추기(`reconcile_terminal_git`, H6e-4, ADR-329) ═════════════════════════

use jangseung_server::engine::checkpoint_save::Reconciled;
use jangseung_server::engine::close_revert::{EngineRevertEffects, HeadState, RestoreOutcome, RevertEffects};
use jangseung_server::engine::close_run::reconcile_terminal_git;
use jangseung_server::engine::create_reads::GitMemory;

fn git_in(world: &World, dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@e", "-c", "commit.gpgsign=false"])
        .args(args)
        .env("HOME", &world.home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn agent_commit(world: &World, work: &std::path::Path, file: &str) {
    write_file(work, file, "에이전트가 만든 파일\n");
    git_in(world, work, &["add", "-A"]);
    git_in(world, work, &["commit", "-q", "-m", "에이전트의 커밋"]);
}

fn head_of(world: &World, work: &std::path::Path) -> String {
    git_in(world, work, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn revert_fx(engine: &Engine, id: &str) -> EngineRevertEffects {
    let (boot, shared) = engine.app.live_session(id).expect("세션");
    EngineRevertEffects::new(boot, shared, id)
}

#[tokio::test]
async fn 턴_끝은_에이전트의_커밋을_풀고_실행을_닫지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let first = head_of(&world, &work);
    let closing = open(&engine, &session.id, "요청").await;
    agent_commit(&world, &work, "app/agent.txt");

    let done = tokio::time::timeout(Duration::from_secs(60), closing.close.reconcile_terminal_git(&closing.run, true)).await.unwrap();

    assert_eq!(done, Reconciled { failed: false, summary: String::new() });
    assert_eq!(head_of(&world, &work), first);
    assert_eq!(std::fs::read_to_string(work.join("app/agent.txt")).unwrap(), "에이전트가 만든 파일\n", "내용은 변경으로 남는다");
    assert!(closing.close.current_run().is_some(), "풀기는 실행을 닫지 않는다");
    assert!(closing.run_host.state().busy());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 풀기를_허용하지_않는_자리는_되돌리고_실패로_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let first = head_of(&world, &work);
    let closing = open(&engine, &session.id, "요청").await;
    agent_commit(&world, &work, "app/agent.txt");

    // 저장 중 HEAD가 움직였을 때 부르는 효과(`save_reconcile_fn`)도 같다
    let host = Arc::new(engine.app.terminal_close_host(&session.id).await.unwrap());
    let done = tokio::time::timeout(Duration::from_secs(60), (host.save_reconcile_fn(closing.run.clone()))()).await.unwrap();

    assert!(done.failed);
    assert!(done.summary.starts_with("[jangseung] 작업 복사본의 Git 기록이 jangseung이 남긴 체크포인트와 달라(기록에 jangseung이 만들지 않은 커밋이 있음) 마지막 체크포인트로 되돌렸습니다."), "{}", done.summary);
    assert!(done.summary.contains("보관본으로 남겼습니다"), "{}", done.summary);
    assert!(!done.summary.contains("\n\n"), "사유가 이미 되돌림을 말했으므로 결과 글을 또 덧붙이지 않는다: {}", done.summary);
    assert_eq!(head_of(&world, &work), first);
    assert!(!work.join("app/agent.txt").exists(), "되돌렸다(보관본에 남았다)");
    assert!(closing.close.current_run().is_none(), "실패로 닫았다");
    assert!(!closing.run_host.state().busy());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 풀_수_없는_모양은_풀기를_허용해도_되돌리고_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let first = head_of(&world, &work);
    let closing = open(&engine, &session.id, "요청").await;
    git_in(&world, &work, &["checkout", "-q", "-b", "other"]);
    agent_commit(&world, &work, "app/agent.txt");

    let done = tokio::time::timeout(Duration::from_secs(60), closing.close.reconcile_terminal_git(&closing.run, true)).await.unwrap();

    assert!(done.failed);
    assert!(done.summary.contains("브랜치가 other(으)로 바뀜"), "{}", done.summary);
    assert_eq!(head_of(&world, &work), first);
    assert_eq!(git_in(&world, &work, &["symbolic-ref", "--short", "HEAD"]).trim(), "main");
    assert!(closing.close.current_run().is_none());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 되돌리지_못하면_통과로_두지_않고_실패로_닫고_내용을_잃지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let closing = open(&engine, &session.id, "요청").await;
    agent_commit(&world, &work, "app/agent.txt");
    let head = head_of(&world, &work);
    // 기억이 저장소에 없는 sha를 가리킨다: 풀 수도 되돌릴 수도 없다
    revert_fx(&engine, &session.id).remember_git(Some(&head), Some("main"), Some(&"a".repeat(40))).await;

    let done = tokio::time::timeout(Duration::from_secs(60), closing.close.reconcile_terminal_git(&closing.run, true)).await.unwrap();

    assert!(done.failed);
    assert!(done.summary.contains("되돌리려 했지만 되돌리지 못했습니다"), "{}", done.summary);
    assert_eq!(head_of(&world, &work), head, "HEAD를 옮기지 않았다");
    assert_eq!(std::fs::read_to_string(work.join("app/agent.txt")).unwrap(), "에이전트가 만든 파일\n", "내용을 잃지 않았다");
    assert!(closing.close.current_run().is_none(), "통과로 두지 않고 닫았다");
    stop(&engine, &session.id).await;
}

/// 기억이 없는 효과(다른 것은 진짜 효과에 맡긴다)
struct NoMemory(EngineRevertEffects);

impl RevertEffects for NoMemory {
    fn git_memory(&self) -> Option<GitMemory> {
        None
    }
    fn last_checkpoint_sha(&self) -> Result<String, String> {
        self.0.last_checkpoint_sha()
    }
    fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>> {
        self.0.head_state()
    }
    fn is_ancestor<'a>(&'a self, a: &'a str, d: &'a str) -> BoxFut<'a, bool> {
        self.0.is_ancestor(a, d)
    }
    fn uncommit_to<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<u64, String>> {
        self.0.uncommit_to(sha)
    }
    fn push_note(&self, note: &str) {
        self.0.push_note(note)
    }
    fn restore_remembered_head(&self, remembered: &GitMemory) -> BoxFut<'_, Result<RestoreOutcome, String>> {
        self.0.restore_remembered_head(remembered)
    }
    fn pending_files(&self) -> BoxFut<'_, Result<Vec<String>, String>> {
        self.0.pending_files()
    }
    fn commit_docs(&self, paths: &[String], expected_head: &str) -> BoxFut<'_, Result<Option<Value>, String>> {
        self.0.commit_docs(paths, expected_head)
    }
    fn discard(&self) -> BoxFut<'_, Result<RestoreOutcome, String>> {
        self.0.discard()
    }
    fn ignored_changed_since(&self, sha: &str) -> BoxFut<'_, Result<Vec<String>, String>> {
        self.0.ignored_changed_since(sha)
    }
    fn notice(&self, text: &str) {
        self.0.notice(text)
    }
    fn record_docs_checkpoint(&self, checkpoint: &Value) -> Result<(), String> {
        self.0.record_docs_checkpoint(checkpoint)
    }
    fn remember_git<'a>(&'a self, head: Option<&'a str>, branch: Option<&'a str>, created: Option<&'a str>) -> BoxFut<'a, ()> {
        self.0.remember_git(head, branch, created)
    }
    fn reload_project(&self) -> BoxFut<'_, bool> {
        self.0.reload_project()
    }
}

#[tokio::test]
async fn 기억이_없으면_확인하지_못한_것이라_실패로_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let closing = open(&engine, &session.id, "요청").await;
    let fx = NoMemory(revert_fx(&engine, &session.id));

    let done = tokio::time::timeout(Duration::from_secs(60), reconcile_terminal_git(&fx, &closing.close, &closing.run, true)).await.unwrap();

    assert!(done.failed);
    assert!(done.summary.contains("기억"), "{}", done.summary);
    assert!(closing.close.current_run().is_none());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 같은_상태면_아무것도_하지_않고_실행을_그대로_둔다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let closing = open(&engine, &session.id, "요청").await;
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    for allow in [true, false] {
        let done = closing.close.reconcile_terminal_git(&closing.run, allow).await;
        assert_eq!(done, Reconciled { failed: false, summary: String::new() });
    }
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "바뀐 데모\n");
    assert!(closing.close.current_run().is_some());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn head를_읽지_못하면_통과로_두지_않고_실패로_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let closing = open(&engine, &session.id, "요청").await;
    // HEAD 파일을 알아볼 수 없는 글로 바꿔 읽기를 실패시킨다(끝에 되돌려 놓는다)
    let head_file = work.join(".git/HEAD");
    let original = std::fs::read(&head_file).unwrap();
    std::fs::write(&head_file, "not a ref\n").unwrap();

    let done = tokio::time::timeout(Duration::from_secs(60), closing.close.reconcile_terminal_git(&closing.run, true)).await.unwrap();

    std::fs::write(&head_file, original).unwrap();
    assert!(done.failed, "읽지 못했는데 통과로 두면 안 된다: {}", done.summary);
    assert!(done.summary.contains("Git 기록을 확인하지 못해"), "{}", done.summary);
    assert!(closing.close.current_run().is_none(), "닫았다");
    stop(&engine, &session.id).await;
}


// ═════════════════════════ 감시 위반 접수와 멈추기의 터미널 실행 닫기(H6e-3, ADR-330) ═════════════════════════

use jangseung_server::engine::violation_run::{terminal_cli_ended, terminal_violation};

/// 열린 실행이 있는 채 멈추면 그 실행을 취소로 닫는다(되돌리지 않고, 끝났다는 알림도 내지 않는다). 담아 둔 위반은 지운다. 세션에 걸린 실행과 점유가 남지 않는다
#[tokio::test]
async fn 멈추면_열린_터미널_실행을_취소로_닫고_담아_둔_위반을_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let closing = open(&engine, &session.id, "요청").await;
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    let (boot, _) = engine.app.live_session(&session.id).expect("살아 있는 세션");
    boot.put_pending_violation("담아 둔 위반");
    let tap = EventTap::open(&engine, &session.id).await;
    assert!(closing.run_host.state().busy());

    stop(&engine, &session.id).await;

    assert_eq!(boot.take_pending_violation(), None, "멈춘 세션에 담아 둔 위반이 남았다");
    assert!(closing.close.current_run().is_none(), "세션에 걸린 실행이 남았다");
    assert!(!closing.run_host.state().busy());
    assert_eq!(engine.app.terminal_run_flags_for_test(&session.id, closing.run.ticket).map(|(flags, _)| flags), Some((false, false, true)), "실행을 닫지 않았다");
    assert!(closing.run.cancel.is_cancelled(), "기다리던 훅과 도구가 풀려야 한다");
    // 멈추는 중에는 되돌리지 않는다(Node와 같다)
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "바뀐 데모\n");
    // 끝났다는 알림은 내지 않는다(멈춘 세션의 실행은 기록을 읽을 때 중단으로 본다)
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(tap.of_type("run_finished").is_empty(), "{:?}", tap.of_type("run_finished"));
    let stored = world.stored(&session.id);
    assert_eq!(stored["snapshot"]["status"], "stopped");
}

/// 열린 실행이 없으면 멈추기는 닫을 것이 없다. 저장 중인 실행은 열린 실행이 아니라 멈추기가 닫지 않는다(턴 끝 본체의 몫이다)
#[tokio::test]
async fn 저장_중인_실행은_멈추기가_닫지_않고_멈추기는_끝까지_간다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let closing = open(&engine, &session.id, "요청").await;
    assert!(engine.app.set_terminal_phase_for_test(&session.id, closing.run.ticket, jangseung_session::claim::Phase::Saving));
    stop(&engine, &session.id).await;
    assert!(!closing.run_host.state().busy(), "멈추기가 점유를 비웠다");
    let tap_flags = engine.app.terminal_run_flags_for_test(&session.id, closing.run.ticket).map(|(flags, _)| flags);
    // 열린 것도 저장 중인 것도 아니고(점유가 비었다) 닫기를 시작한 쪽도 없다: 멈추기가 닫은 것이 아니다. 저장을 하던 턴 끝 본체가 `stopped` 갈래로 취소로 닫는다(R7, H6e-5)
    assert_eq!(tap_flags, Some((false, false, false)));
    assert!(closing.close.current_run().is_some(), "저장 중인 실행의 자리는 턴 끝 본체가 뗀다");
}

/// 열린 실행이 없을 때 멈추기는 호스트를 만들지 않고 지나간다
#[tokio::test]
async fn 열린_실행이_없으면_멈추기는_그냥_지나간다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    stop(&engine, &session.id).await;
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
}

/// 진짜 세션: 열린 실행에 위반이 오면 실패로 닫고 진짜 git으로 되돌리고 `run_finished`를 알린다. 다음 실행의 몫은 남지 않는다
#[tokio::test]
async fn 열린_실행에_위반이_오면_실패로_닫고_되돌리고_알린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let closing = open(&engine, &session.id, "요청").await;
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    let (boot, _) = engine.app.live_session(&session.id).expect("살아 있는 세션");
    let tap = EventTap::open(&engine, &session.id).await;
    let host = engine.app.terminal_violation_host(&session.id).await.unwrap();

    tokio::time::timeout(Duration::from_secs(60), terminal_violation(&host, "관문 파일이 바뀌었습니다")).await.expect("접수가 끝나지 않았습니다");

    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n", "되돌려야 한다");
    wait_until("run_finished 이벤트", || !tap.of_type("run_finished").is_empty()).await;
    let finished = &tap.of_type("run_finished")[0];
    assert_eq!(finished["status"], "failed");
    assert!(finished["summary"].as_str().unwrap().starts_with("[jangseung] 검증을 우회할 수 있는 일이 감지되어 이 요청을 실패로 닫습니다: 관문 파일이 바뀌었습니다"), "{}", finished["summary"]);
    let warnings: Vec<String> = tap.of_type("agent").iter().filter(|frame| frame["event"]["type"] == "warning").map(|frame| frame["event"]["message"].as_str().unwrap().to_owned()).collect();
    assert_eq!(warnings, vec!["[jangseung] 검증을 우회할 수 있는 일이 감지되었습니다: 관문 파일이 바뀌었습니다".to_owned()]);
    assert!(closing.close.current_run().is_none());
    assert!(!closing.run_host.state().busy());
    assert_eq!(boot.take_pending_violation(), None);
    assert_eq!(closing.run.terminal().violation, None);
    stop(&engine, &session.id).await;
}

/// 실행이 없으면 알림을 내고 세션에 담는다. 다음 실행이 한 번만 가져간다. 멈춘 세션에는 담지 않는다
#[tokio::test]
async fn 실행이_없을_때_온_위반은_세션에_담기고_멈춘_세션에는_담기지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let (boot, _) = engine.app.live_session(&session.id).expect("살아 있는 세션");
    let tap = EventTap::open(&engine, &session.id).await;
    let host = engine.app.terminal_violation_host(&session.id).await.unwrap();

    terminal_violation(&host, "훅 없이 뜬 CLI").await;

    wait_until("notice 이벤트", || !tap.of_type("notice").is_empty()).await;
    assert_eq!(tap.of_type("notice")[0]["text"], "[jangseung] 검증을 우회할 수 있는 일이 감지되었습니다: 훅 없이 뜬 CLI");
    assert!(boot.has_pending_violation());
    assert_eq!(boot.take_pending_violation().as_deref(), Some("훅 없이 뜬 CLI"));
    assert_eq!(boot.take_pending_violation(), None, "같은 위반이 두 실행에 갔다");

    stop(&engine, &session.id).await;
    terminal_violation(&host, "멈춘 뒤의 위반").await;
    assert!(!boot.has_pending_violation(), "멈춘 세션에 위반이 남았다");
}

/// 진짜 세션: CLI가 끝나면 열린 실행을 취소로 닫고 되돌린다
#[tokio::test]
async fn cli가_끝나면_진짜_세션의_열린_실행을_취소로_닫고_되돌린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let closing = open(&engine, &session.id, "요청").await;
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    let tap = EventTap::open(&engine, &session.id).await;
    let host = engine.app.terminal_violation_host(&session.id).await.unwrap();

    tokio::time::timeout(Duration::from_secs(60), terminal_cli_ended(&host)).await.expect("닫기가 끝나지 않았습니다");

    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n");
    wait_until("run_finished 이벤트", || !tap.of_type("run_finished").is_empty()).await;
    assert_eq!(tap.of_type("run_finished")[0]["status"], "cancelled");
    assert!(closing.close.current_run().is_none());
    assert!(!closing.run_host.state().busy());
    stop(&engine, &session.id).await;
}

// ═════════════════════════ 턴 끝 본체의 앞쪽(H6e-5a, ADR-332) ═════════════════════════

use jangseung_server::engine::terminal_prompt::EnginePromptEffects;
use jangseung_server::engine::terminal_watch::{FileInspector, HostWatch, ProcessExpect, ProcessSource, WatchConfig, WatchRegistry, WatchSetup};
use jangseung_server::engine::turn_front::{turn_end_front, FrontOutcome, WATCH_MISSING};
use jangseung_session::terminal::gateway::CliKind;
use jangseung_session::terminal::watch::{FileCheck, Process};

struct CleanFiles;

impl FileInspector for CleanFiles {
    fn inspect(&self) -> FileCheck {
        FileCheck::Clean
    }
}

/// 루트(pid 100)의 자식으로 훅이 붙은 CLI 하나만 도는 목록
struct HookedCli;

const WATCH_CLI: &str = "/opt/bin/claude";
const WATCH_SETTINGS: &str = "/g/a/settings.json";
const WATCH_MCP: &str = "/g/a/mcp.json";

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

/// 믿을 수 있는 진짜 감시(가짜 파일·프로세스 검사)를 만들어 샌드박스 id로 등록한다(처리기가 찾는 열쇠다, ADR-339)
async fn healthy_watch(sandbox_id: &str) -> (Arc<WatchRegistry>, HostWatch, jangseung_server::engine::terminal_watch::WatchRegistration) {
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

async fn open_real(engine: &Engine, id: &str, request: &str, read_only: bool, registry: &Arc<WatchRegistry>) -> Closing {
    let run_host = engine.app.terminal_run_host(id).await.unwrap();
    let (boot, shared) = engine.app.live_session(id).expect("세션");
    let effects = EnginePromptEffects::new(boot, shared, id, Some(registry.clone()));
    let begun = tokio::time::timeout(Duration::from_secs(60), begin_terminal_run(&run_host, &effects, request, BeginOptions { from_prompt: true, read_only: Some(read_only) })).await.unwrap().unwrap();
    let Begun::Opened(run) = begun else { panic!("열려야 한다") };
    let close = engine.app.terminal_close_host(id).await.unwrap();
    Closing { run_host, close, run }
}

/// 진짜 세션·진짜 git·진짜 감시: 읽기만 실행이 바꾼 것이 없으면 게이트 없이 통과로 닫는다. 바꿨으면 실패로 닫고 되돌린다
#[tokio::test]
async fn 턴_끝_앞쪽은_읽기만_실행이_바뀌지_않았을_때만_통과로_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let (registry, _watch, _registration) = healthy_watch(world.stored(&session.id)["sandbox"]["id"].as_str().unwrap()).await;
    let host = engine.app.terminal_front_host(&session.id, Some(registry.clone())).await.unwrap();

    let same = open_real(&engine, &session.id, "읽기만", true, &registry).await;
    let outcome = tokio::time::timeout(Duration::from_secs(60), turn_end_front(&host, &same.run, "답입니다", tokio::time::Instant::now())).await.unwrap();
    assert!(matches!(outcome, FrontOutcome::Closed(ref reply) if reply.message.is_none()), "{outcome:?}");
    assert!(same.close.current_run().is_none(), "통과로 닫혀 슬롯이 비어야 한다");
    assert!(!same.run_host.state().busy());

    let changed = open_real(&engine, &session.id, "읽기만", true, &registry).await;
    write_file(&work, "app/readme.txt", "읽기만인데 바꾼 데모\n");
    let outcome = tokio::time::timeout(Duration::from_secs(60), turn_end_front(&host, &changed.run, "답", tokio::time::Instant::now())).await.unwrap();
    let FrontOutcome::Closed(reply) = outcome else { panic!("닫혀야 한다") };
    assert!(reply.message.as_deref().unwrap().contains("읽기만 요청인데 파일이 바뀌었습니다"), "{reply:?}");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n", "되돌려야 한다");
    assert!(changed.close.current_run().is_none());
    stop(&engine, &session.id).await;
}

/// 진짜 세션: 감시 등록이 없으면 바뀐 것이 없어도 통과하지 못하고, 바뀐 것은 되돌린다. 미룬 위반은 한 번만 가져간다
#[tokio::test]
async fn 턴_끝_앞쪽은_감시_등록이_없으면_통과시키지_않고_미룬_위반을_한_번만_가져간다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let (registry, _watch, _registration) = healthy_watch(world.stored(&session.id)["sandbox"]["id"].as_str().unwrap()).await;
    let (boot, _) = engine.app.live_session(&session.id).expect("세션");
    let missing = engine.app.terminal_front_host(&session.id, None).await.unwrap();
    let healthy = engine.app.terminal_front_host(&session.id, Some(registry.clone())).await.unwrap();

    let first = open_real(&engine, &session.id, "요청", false, &registry).await;
    write_file(&work, "app/readme.txt", "바뀐 데모\n");
    let outcome = tokio::time::timeout(Duration::from_secs(60), turn_end_front(&missing, &first.run, "답", tokio::time::Instant::now())).await.unwrap();
    let FrontOutcome::Closed(reply) = outcome else { panic!("닫혀야 한다") };
    assert!(reply.message.as_deref().unwrap().contains(WATCH_MISSING), "{reply:?}");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n");

    let second = open_real(&engine, &session.id, "요청", false, &registry).await;
    boot.put_pending_violation("훅 없이 뜬 CLI");
    let outcome = tokio::time::timeout(Duration::from_secs(60), turn_end_front(&healthy, &second.run, "", tokio::time::Instant::now())).await.unwrap();
    let FrontOutcome::Closed(reply) = outcome else { panic!("닫혀야 한다") };
    assert!(reply.message.as_deref().unwrap().contains("훅 없이 뜬 CLI"), "{reply:?}");
    assert!(!boot.has_pending_violation(), "가져간 위반이 남았다");

    let third = open_real(&engine, &session.id, "요청", false, &registry).await;
    write_file(&work, "app/readme.txt", "또 바뀐 데모\n");
    let outcome = tokio::time::timeout(Duration::from_secs(60), turn_end_front(&healthy, &third.run, "", tokio::time::Instant::now())).await.unwrap();
    assert!(matches!(outcome, FrontOutcome::ToGate(_)), "{outcome:?}");
    assert!(third.run.terminal().checking);
    drop(outcome);
    assert!(!third.run.terminal().checking);
    stop(&engine, &session.id).await;
}

// ═════════════════════════ 턴 끝 통과 뒤 저장(H6e-5b-2, ADR-335) ═════════════════════════
//
// 진짜 세션·진짜 git·진짜 저장 효과(`EngineSaveEffects`)·진짜 닫기. 통과(`PassEntry`)만 시험이 만든다(게이트를 돌리지 않는다):
// 변경 전 기준(`terminal_verification`)에서 꺼낸 진짜 추적기로 동기화한 표를 넘긴다. 갈래·순서는 가짜 효과로 `engine_turn_save.rs`가 본다.

use jangseung_io::gate_state::{GateSnapshot, Outcome};
use jangseung_server::engine::turn_front::{FrontHost, GateEntry, TurnDeadline};
use jangseung_server::engine::turn_gate::PassEntry;
use jangseung_server::engine::turn_save::turn_end_save;
use jangseung_server::engine::turn_signals::{gate_signals, CheckingGuard};

fn git_out(work: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(work).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// 변경 전 기준을 만들고 진짜 추적기로 동기화한 표를 담은 통과를 만든다. 게이트는 돌리지 않았으므로 스냅샷은 시험이 정한다
async fn real_pass(engine: &Engine, id: &str, closing: &Closing, stages: &[&str]) -> PassEntry {
    let verification = tokio::time::timeout(Duration::from_secs(60), engine.app.terminal_verification(id, &closing.run)).await.expect("기준 만들기가 끝나지 않았습니다").unwrap();
    verification.tracker.sync().await.unwrap();
    let front = engine.app.terminal_front_host(id, None).await.unwrap();
    let checking = CheckingGuard::enter(&closing.run).expect("checking을 세울 수 있어야 한다");
    let deadline = TurnDeadline::start(gate_signals(&front.session_stop(), &closing.run), tokio::time::Instant::now(), Duration::from_secs(3300));
    let gate = GateSnapshot {
        attempts: 1,
        platform_failure: None,
        report: None,
        checks: vec![],
        passed_stages: stages.iter().map(|stage| (*stage).to_owned()).collect(),
        skipped_stages: vec![],
        verified: false,
        last_outcome: Some(Outcome::Pass),
        passed_at_turn_limit: false,
    };
    PassEntry { entry: GateEntry { checking, deadline, text: "버튼을 고쳤습니다".to_owned() }, tracked: verification.tracker.tracked(), verification, gate, started: tokio::time::Instant::now(), unsettled_attempts: 0, max_turns_reached: false }
}

async fn save_real(engine: &Engine, id: &str, closing: &Closing, pass: PassEntry) -> jangseung_server::engine::terminal_gateway::StopOutcome {
    let host = engine.app.terminal_save_stage_host(id, None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(90), turn_end_save(&host, &closing.run, pass)).await.expect("저장이 90초 안에 끝나지 않았습니다")
}

/// 진짜 세션: 통과를 진짜 git에 체크포인트로 남기고 통과로 닫는다. 커밋에는 게이트가 통과한 단계가 트레일러로 붙는다
#[tokio::test]
async fn 턴_끝_저장은_통과를_진짜_git에_체크포인트로_남기고_통과로_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let before = git_out(&work, &["rev-list", "--count", "HEAD"]);
    let closing = open(&engine, &session.id, "버튼을 고쳐 줘").await;
    write_file(&work, "app/readme.txt", "고친 데모\n");
    let pass = real_pass(&engine, &session.id, &closing, &["implement", "run"]).await;
    assert_eq!(pass.tracked.keys().collect::<Vec<_>>(), ["app/readme.txt"], "시험의 전제: 검증한 파일 표");

    let answer = save_real(&engine, &session.id, &closing, pass).await;

    let message = answer.message.expect("통과 글");
    assert!(message.starts_with("[jangseung] 검증 통과 — 체크포인트 "), "{message}");
    assert_eq!(git_out(&work, &["rev-list", "--count", "HEAD"]).parse::<u32>().unwrap(), before.parse::<u32>().unwrap() + 1, "체크포인트 하나");
    let body = git_out(&work, &["log", "-1", "--format=%B"]);
    assert!(body.contains("Workflow-Passed: implement, run"), "{body}");
    assert!(closing.close.current_run().is_none(), "통과로 닫혀 슬롯이 비었다");
    assert!(!closing.run.terminal().checking);
    assert!(!closing.run_host.state().busy(), "점유가 풀렸다");
    assert_eq!(git_out(&work, &["show", "HEAD:app/readme.txt"]), "고친 데모");
    stop(&engine, &session.id).await;
}

/// 진짜 세션: 통과시킨 뒤 커밋하기 전에 파일이 바뀌면 커밋하지 않고(검증한 내용과 커밋될 내용이 다르다) 피드백으로 돌려보낸다. 실행은 열려 있다
#[tokio::test]
async fn 턴_끝_저장은_검증한_뒤_바뀐_파일을_커밋하지_않고_돌려보낸다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let closing = open(&engine, &session.id, "버튼을 고쳐 줘").await;
    write_file(&work, "app/readme.txt", "검증한 내용\n");
    let pass = real_pass(&engine, &session.id, &closing, &["implement"]).await;
    // 게이트가 통과시킨 뒤 에이전트가 파일을 더 바꾼다
    write_file(&work, "app/readme.txt", "검증하지 않은 내용\n");
    let head = git_out(&work, &["rev-parse", "HEAD"]);

    let answer = save_real(&engine, &session.id, &closing, pass).await;

    let feedback = answer.feedback.expect("돌려보내야 한다");
    assert!(feedback.contains("- app/readme.txt"), "{feedback}");
    assert_eq!(git_out(&work, &["rev-parse", "HEAD"]), head, "커밋하지 않았다");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "검증하지 않은 내용\n", "작업 복사본은 그대로다");
    assert_eq!(closing.run.terminal().unsettled_attempts, 1);
    assert!(closing.close.current_run().is_some(), "실행은 열려 있다");
    assert!(closing.run_host.state().open_run().is_some(), "단계가 진행으로 돌아왔다");
    assert!(!closing.run.terminal().checking);
    stop(&engine, &session.id).await;
}

/// 진짜 세션: 게이트가 도는 사이 에이전트가 직접 커밋해 HEAD가 움직였으면 그 위에 체크포인트를 쌓지 않고 되돌려 실패로 닫는다(풀지 않는다, R4)
#[tokio::test]
async fn 턴_끝_저장은_게이트가_도는_사이_head가_움직였으면_되돌리고_실패로_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let remembered = git_out(&work, &["rev-parse", "HEAD"]);
    let closing = open(&engine, &session.id, "버튼을 고쳐 줘").await;
    write_file(&work, "app/readme.txt", "검증한 내용\n");
    let pass = real_pass(&engine, &session.id, &closing, &["implement"]).await;
    // 뒤에서 끼워 넣은 커밋(이슈 #706). 검증한 파일은 아직 커밋되지 않았다(변경이 남아 있어야 커밋이 HEAD를 견준다)
    write_file(&work, "app/agent.txt", "에이전트가 직접 커밋한 파일\n");
    git_out(&work, &["add", "app/agent.txt"]);
    git_out(&work, &["-c", "user.name=a", "-c", "user.email=a@example.invalid", "commit", "-m", "에이전트가 직접 한 커밋"]);
    assert_ne!(git_out(&work, &["rev-parse", "HEAD"]), remembered);

    let answer = save_real(&engine, &session.id, &closing, pass).await;

    assert!(answer.message.is_some(), "{answer:?}");
    assert!(closing.close.current_run().is_none(), "실행이 닫혔다");
    assert!(!closing.run_host.state().busy(), "점유가 풀렸다");
    assert!(!closing.run.terminal().checking);
    assert_eq!(git_out(&work, &["rev-parse", "HEAD"]), remembered, "기억한 체크포인트로 되돌렸다(그 위에 쌓지 않았다)");
    stop(&engine, &session.id).await;
}
