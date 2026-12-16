//! 되돌린 뒤 서비스 다시 띄우기와 `reverted` 이벤트(`engine/revert_restart.rs`, H6a-3, ADR-299, #1660)를 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다.
//!
//! 진짜 세션 + 가짜 docker(`vectors/boot-fake-docker.sh`)로 세션을 만들고 켠 뒤(`EngineApp::live_session`) 새 함수를 부른다. 가짜 docker는 호출 인자를 `calls.log`에 적는다.
//! `reverted` 이벤트의 글자는 진짜 TS가 낸 것(`vectors/reverted-event-vectors.json`, 생성: `sessions-reverted-event-vectors.test.ts`)과 견준다.
//! 모든 폴더는 임시 폴더다. 진짜 docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다.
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

// ───────────── 순수 부분 ─────────────

#[test]
fn unsettled는_취소이고_host_only가_아닐_때만_준비되지_않은_서비스를_고른다() {
    let services = js_json::parse(r#"[{"name":"api","state":"ready"},{"name":"db","state":"starting"},{"name":"web","state":"failed"},{"name":"off","state":"off"}]"#).unwrap();
    // 취소 + host_only 아님: ready가 아닌 것 전부(실패·꺼짐 포함, Node의 `state !== 'ready'`)
    assert_eq!(unsettled_of(Some(&services), true, false).unwrap(), strings(&["db", "web", "off"]));
    // 취소가 아니거나 host_only면 비어 있다
    assert_eq!(unsettled_of(Some(&services), false, false).unwrap(), Vec::<String>::new());
    assert_eq!(unsettled_of(Some(&services), true, true).unwrap(), Vec::<String>::new());
    assert_eq!(unsettled_of(Some(&services), false, true).unwrap(), Vec::<String>::new());
    // 모양을 모르면 빼지 않고 오류다
    assert!(unsettled_of(None, true, false).is_err());
    assert!(unsettled_of(Some(&JsValue::Null), true, false).is_err());
    assert!(unsettled_of(Some(&js_json::parse(r#"[{"state":"starting"}]"#).unwrap()), true, false).is_err());
    assert!(unsettled_of(Some(&js_json::parse(r#"[{"name":5,"state":"starting"}]"#).unwrap()), true, false).is_err());
    // 상태가 없거나 글이 아닌 서비스는 준비된 것이 아니다
    assert_eq!(unsettled_of(Some(&js_json::parse(r#"[{"name":"a"},{"name":"b","state":5}]"#).unwrap()), true, false).unwrap(), strings(&["a", "b"]));
    // 취소가 아니면 모양을 읽지 않는다(Node는 `cancelled && !hostOnly`일 때만 서비스를 읽는다)
    assert_eq!(unsettled_of(None, false, false).unwrap(), Vec::<String>::new());
}

/// 진짜 TS가 낸 `reverted` 이벤트(`vectors/reverted-event-vectors.json`)에서 입력을 되짚어 같은 글자를 만든다
#[test]
fn reverted_이벤트는_진짜_ts가_낸_글자와_키_순서까지_같다() {
    let table: Value = serde_json::from_str(include_str!("vectors/reverted-event-vectors.json")).unwrap();
    let cases = table["cases"].as_array().unwrap();
    assert_eq!(cases.iter().map(|case| case["name"].as_str().unwrap()).collect::<Vec<_>>(), ["restart", "restart_cancelled", "host_only", "restart_unsettled_no_backup"]);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let expected = case["event"].as_str().unwrap();
        let event = js_json::parse(expected).unwrap();
        let files: Vec<String> = match prop(&event, "files") {
            JsValue::Arr(items) => items.iter().map(|item| item.as_str().unwrap().to_owned()).collect(),
            other => panic!("{name}: {other:?}"),
        };
        let reverted = RevertedFiles { files, patch: prop(&event, "patch").as_str().unwrap().to_owned(), backup: event.prop("backup").cloned() };
        let request = RevertRequest {
            run_id: prop(&event, "runId").as_str().unwrap(),
            cancelled: matches!(event.prop("cancelled"), Some(JsValue::Bool(true))),
            host_only: name == "host_only",
            reverted: &reverted,
            also_restart: &[],
            tail: RevertTail::Nothing,
        };
        // host_only 모양은 `sync`가 없다. 나머지는 보고의 `restarted`·`sync`를 그대로 싣는다
        let restart = event.prop("sync").map(|sync| (prop(&event, "restarted"), sync));
        assert_eq!(restart.is_some(), name != "host_only", "{name}");
        let built = text_of(&reverted_event(&request, restart));
        assert_eq!(built, expected, "{name}");
    }
}

/// `cancelled: false`는 키가 사라지고(`cancelled || undefined`) 보관본이 없으면 `backup` 키도 없다. `databases`는 늘 `[]`다
#[test]
fn reverted_이벤트의_생략_규칙() {
    let reverted = RevertedFiles { files: strings(&["a.ts"]), patch: "p".to_owned(), backup: None };
    let request = RevertRequest { run_id: "r1", cancelled: false, host_only: false, reverted: &reverted, also_restart: &[], tail: RevertTail::RestartServices };
    let restarted = js_json::parse(r#"[{"service":"api","ready":true}]"#).unwrap();
    let sync = js_json::parse(r#"{"elapsedMs":3}"#).unwrap();
    assert_eq!(text_of(&reverted_event(&request, Some((&restarted, &sync)))), r#"{"type":"reverted","runId":"r1","files":["a.ts"],"patch":"p","restarted":[{"service":"api","ready":true}],"databases":[],"sync":{"elapsedMs":3}}"#);
    assert_eq!(text_of(&reverted_event(&request, None)), r#"{"type":"reverted","runId":"r1","files":["a.ts"],"patch":"p","restarted":[],"databases":[]}"#);
    let with_backup = RevertedFiles { backup: Some(js_json::parse(r#"{"id":"b"}"#).unwrap()), ..reverted.clone() };
    let cancelled = RevertRequest { cancelled: true, reverted: &with_backup, ..request };
    assert_eq!(text_of(&reverted_event(&cancelled, None)), r#"{"type":"reverted","runId":"r1","cancelled":true,"files":["a.ts"],"patch":"p","restarted":[],"databases":[],"backup":{"id":"b"}}"#);
}

// ───────────── restart_services_for ─────────────

/// 진짜 세션 + 가짜 docker: 바뀐 파일의 서비스를 동기화하고 다시 띄우고 준비를 확인하고 기준선을 남긴다. 보고의 모양은 Node의 `RestartReport`다
#[tokio::test]
async fn 바뀐_파일의_서비스를_동기화하고_다시_띄우고_기준선을_새로_남긴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    // 켜기가 읽는 프로세스는 둘, 다시 띄운 뒤 읽는 프로세스는 하나(번호표는 켠 뒤 비운다)
    let boot_answers = with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)]);
    let after_answers = with(success_answers(), &[("other.sh", SYNC_ANSWER), ("exec.app.out", "7 90 node\n"), ("logs.app.out", LOGS)]);
    let live = booted_with(&world, &engine, boot_answers, after_answers).await;
    write_file(&world.work_dir(&live.session.id), "app/new.ts", "export {};\n");
    assert_eq!(engine.app.boot_baselines(&live.session.id), Some(vec![("app".to_owned(), 2)]), "켜기가 남긴 기준선");
    let tap = EventTap::open(&engine, &live.session.id).await;
    let report = engine.app.restart_services_for_test(&live.session.id, &strings(&["app/new.ts"]), &[], 10.0).await.unwrap();
    assert_eq!(elapsed_free(&report), r#"{"sync":{"elapsedMs":0},"restarted":[{"service":"app","ready":true}],"unverifiedFiles":[],"skippedOff":[]}"#);
    // 동기화가 다시 만들기보다 먼저, 이 파일만
    let syncs = sync_calls(&world);
    assert_eq!(syncs.len(), 1, "{syncs:?}");
    assert_eq!(syncs[0][11..].to_vec(), strings(&["app/new.ts"]));
    let calls = world.calls();
    let sync_at = calls.iter().position(|args| args.first().map(String::as_str) == Some("run")).unwrap();
    let recreate_at = calls.iter().position(|args| args.iter().any(|arg| arg == "--force-recreate")).unwrap();
    assert!(sync_at < recreate_at);
    let recreates = recreate_calls(&world);
    assert_eq!(recreates.len(), 1);
    assert_eq!(recreates[0].iter().rev().take(5).rev().map(String::as_str).collect::<Vec<_>>(), vec!["--no-start", "--build", "--no-deps", "--force-recreate", "app"]);
    // 프로세스 기준선은 다시 읽은 것으로 바뀐다
    assert_eq!(engine.app.boot_baselines(&live.session.id), Some(vec![("app".to_owned(), 1)]));
    // 서비스 상태 알림: starting → … → ready, 스냅샷에도 옮겨진다
    wait_until("ready 알림", || tap.states("app").last().map(String::as_str) == Some("ready")).await;
    assert_eq!(tap.states("app").first().map(String::as_str), Some("starting"));
    // 최근 로그를 읽지 않았다(성공)
    assert!(recent_log_calls(&world).is_empty(), "성공했는데 로그를 읽었다");
    stop(&engine, &live.session.id).await;
}

/// 어느 서비스 몫도 아닌 파일은 unverifiedFiles에 남고 아무것도 다시 띄우지 않는다. `also_restart`는 파일과 무관하게 다시 띄운다(동기화할 파일이 없으면 확인 호출도 없다)
#[tokio::test]
async fn 몫이_없는_파일은_unverified로_남고_also_restart는_파일과_무관하게_다시_띄운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let answers = with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)]);
    let live = booted(&world, &engine, answers).await;
    write_file(&world.work_dir(&live.session.id), "other/x.txt", "x\n");
    let report = engine.app.restart_services_for_test(&live.session.id, &strings(&["other/x.txt"]), &[], 10.0).await.unwrap();
    assert_eq!(elapsed_free(&report), r#"{"sync":{"elapsedMs":0},"restarted":[],"unverifiedFiles":["other/x.txt"],"skippedOff":[]}"#);
    assert!(recreate_calls(&world).is_empty(), "몫이 없는데 다시 띄웠다");
    // also_restart: 파일이 없어도 다시 띄운다. 동기화할 파일이 없으니 확인 호출은 더 없다
    let before_syncs = sync_calls(&world).len();
    let report = engine.app.restart_services_for_test(&live.session.id, &[], &strings(&["app"]), 10.0).await.unwrap();
    assert_eq!(report_text(&report), r#"{"sync":{"elapsedMs":0},"restarted":[{"service":"app","ready":true}],"unverifiedFiles":[],"skippedOff":[]}"#);
    assert_eq!(recreate_calls(&world).len(), 1);
    assert_eq!(sync_calls(&world).len(), before_syncs);
    stop(&engine, &live.session.id).await;
}

/// 사용자가 꺼 둔 서비스는 다시 띄우지 않고 건너뛴 사실만 남긴다(실패가 아니다)
#[tokio::test]
async fn 꺼_둔_서비스는_다시_띄우지_않고_skipped_off에_남는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let compose = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n  cache:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
    std::fs::write(world.projects.join("demo/compose.yaml"), compose).unwrap();
    let engine = start(&world, false).await;
    let session = make_session_with_config(&world, &engine, "{\"name\":\"x\",\"services\":{\"app\":{},\"cache\":{},\"b-studio-edge\":{}}}", success_answers()).await;
    engine.app.ensure_booted(&session.id).await.expect("켜기");
    world.reset_docker();
    world.answers(&success_answers());
    let report = engine.app.restart_services_for_test(&session.id, &[], &strings(&["cache"]), 10.0).await.unwrap();
    assert_eq!(report_text(&report), r#"{"sync":{"elapsedMs":0},"restarted":[],"unverifiedFiles":[],"skippedOff":["cache"]}"#);
    assert!(recreate_calls(&world).is_empty(), "꺼 둔 서비스를 다시 띄웠다");
    stop(&engine, &session.id).await;
}

/// 반영 확인이 실패하면 다시 띄우지 않고 보고의 sync에 오류를 싣는다(Node와 같다: 던지지 않는다). 플랫폼 쪽 문제로 표시한다
#[tokio::test]
async fn 반영_확인이_실패하면_다시_띄우지_않고_보고에_오류를_싣는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, with(success_answers(), &[("other.code", "1"), ("other.err", "docker 실패 boom\n"), ("logs.app.out", LOGS)])).await;
    write_file(&world.work_dir(&live.session.id), "app/new.ts", "export {};\n");
    let report = engine.app.restart_services_for_test(&live.session.id, &strings(&["app/new.ts"]), &[], 10.0).await.unwrap();
    assert_eq!(report_text(&report), r#"{"sync":{"error":"샌드박스 파일 반영 확인에 실패했습니다\ndocker 실패 boom","platform":true},"restarted":[],"unverifiedFiles":[],"skippedOff":[]}"#);
    assert!(recreate_calls(&world).is_empty(), "반영 확인이 실패했는데 다시 띄웠다");
    stop(&engine, &live.session.id).await;
}

/// 다시 만들기가 실패해도 `Err`가 아니다: 그 서비스의 점검 항목에 오류·최근 로그를 싣는다. 기준선은 옛것 그대로, 표시(`boot_in_flight`)는 지워져 다음 재시작이 된다
#[tokio::test]
async fn 다시_만들기가_실패하면_점검_항목에_오류와_최근_로그를_싣고_다음_재시작은_된다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let ok_answers = with(success_answers(), &[("logs.app.out", LOGS)]);
    let live = booted(&world, &engine, ok_answers.clone()).await;
    assert_eq!(engine.app.boot_baselines(&live.session.id), Some(vec![("app".to_owned(), 2)]));
    world.answers(&with(ok_answers.clone(), &[("up.code", "1"), ("up.err", "no space left on device\n")]));
    let report = engine.app.restart_services_for_test(&live.session.id, &[], &strings(&["app"]), 10.0).await.unwrap();
    let check = match prop(&report, "restarted") {
        JsValue::Arr(items) => items[0].clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(prop(&check, "ready"), &JsValue::Bool(false));
    assert!(prop(&check, "error").as_str().unwrap().contains("no space left on device"), "{}", text_of(&check));
    assert_eq!(text_of(prop(&check, "logTail")), r#"["listening on 3000","crashed: boom"]"#);
    let log_calls = recent_log_calls(&world);
    assert_eq!(log_calls.len(), 1, "{log_calls:?}");
    assert!(log_calls[0].windows(2).any(|pair| pair[0] == "--tail" && pair[1] == "60"), "{:?}", log_calls[0]);
    assert_eq!(engine.app.boot_baselines(&live.session.id), Some(vec![("app".to_owned(), 2)]), "실패한 재시작은 기준선을 건드리지 않는다");
    // 실패는 돌려받고 표시를 지운다: 이어서 다시 띄울 수 있다
    world.answers(&ok_answers);
    let again = engine.app.restart_services_for_test(&live.session.id, &[], &strings(&["app"]), 10.0).await.unwrap();
    assert_eq!(report_text(prop(&again, "restarted")), r#"[{"service":"app","ready":true}]"#);
    stop(&engine, &live.session.id).await;
}

/// 호출이 중간에 버려지면(`up`이 멈춘 채 Future가 버려짐) 포트·마스크 상태를 알 수 없어 표시가 남고, 그 세션으로는 더 다시 띄우지 않는다(H7b-6과 같다, 모름으로 닫는다)
#[tokio::test]
async fn 호출이_버려지면_표시가_남아_더_다시_띄우지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let ok_answers = with(success_answers(), &[("logs.app.out", LOGS)]);
    let live = booted(&world, &engine, ok_answers.clone()).await;
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    world.answers(&with(ok_answers.clone(), &[("up.hang", "")]));
    let dropped = tokio::time::timeout(Duration::from_millis(1500), engine.app.restart_services_for_test(&live.session.id, &[], &strings(&["app"]), 10.0)).await;
    assert!(dropped.is_err(), "멈춘 다시 만들기가 끝나지 않아야 한다");
    // 버려지면 docker 자식도 죽는다
    let pid: u32 = std::fs::read_to_string(world.bin.join("hang.pid")).unwrap().trim().parse().unwrap();
    wait_until("자식 종료", || !alive(pid)).await;
    let ups_before = recreate_calls(&world).len();
    world.answers(&ok_answers);
    let report = engine.app.restart_services_for_test(&live.session.id, &[], &strings(&["app"]), 10.0).await.unwrap();
    let check = match prop(&report, "restarted") {
        JsValue::Arr(items) => items[0].clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(prop(&check, "ready"), &JsValue::Bool(false));
    assert!(prop(&check, "error").as_str().unwrap().contains("앞선 켜기나 재시작이 중간에 끊겨"), "{}", text_of(&check));
    assert_eq!(recreate_calls(&world).len(), ups_before, "표시가 남았는데 다시 만들었다");
    stop(&engine, &live.session.id).await;
}

/// 세션을 멈추면(종료 신호) 멈춘 `up`의 자식이 죽고 오류로 돌아온다. 이벤트는 내지 않는다
#[tokio::test]
async fn 세션을_멈추면_멈춘_다시_만들기의_자식이_죽고_오류로_돌아온다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let ok_answers = with(success_answers(), &[("logs.app.out", LOGS)]);
    let live = booted(&world, &engine, ok_answers.clone()).await;
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    world.answers(&with(ok_answers, &[("up.hang", "")]));
    let call = {
        let app = engine.app.clone();
        let id = live.session.id.clone();
        tokio::spawn(async move { app.restart_services_for_test(&id, &[], &strings(&["app"]), 10.0).await })
    };
    // 셸의 `echo $$ > 파일`은 빈 파일을 먼저 만들고 쓴다: 줄 끝까지 쓰인 pid를 기다린다(있기만 한 빈 파일을 읽으면 ParseIntError)
    wait_until("다시 만들기가 멈춰 있음", || std::fs::read_to_string(world.bin.join("hang.pid")).is_ok_and(|text| text.ends_with('\n') && text.trim().parse::<u32>().is_ok())).await;
    let pid: u32 = std::fs::read_to_string(world.bin.join("hang.pid")).unwrap().trim().parse().unwrap();
    assert!(alive(pid));
    stop(&engine, &live.session.id).await;
    let outcome = tokio::time::timeout(Duration::from_secs(30), call).await.expect("세션을 멈춰도 호출이 끝나지 않았다").unwrap();
    assert!(outcome.is_err(), "{outcome:?}");
    wait_until("자식 종료", || !alive(pid)).await;
}

/// 지운 파일 때문에 실패하면(로그가 "No such file"로 지운 파일을 말함) 잠시 뒤 한 번만 다시 띄운다. `sleep` 훅이 간격을 지킨다
#[tokio::test]
async fn 지운_파일_때문에_실패하면_한_번만_다시_띄운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let no_such = "app-1  | 2026-09-10T11:48:35.123456789Z Error: ENOENT: No such file or directory, open 'app/gone.ts'\n";
    let ok_answers = with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", no_such)]);
    let live = booted(&world, &engine, ok_answers.clone()).await;
    // 호스트에 없는 파일(지운 파일). 첫 `up`만 실패하고 둘째는 된다
    world.answers(&with(ok_answers, &[("up.1.code", "1"), ("up.1.err", "build failed\n")]));
    let report = engine.app.restart_services_for_test(&live.session.id, &strings(&["app/gone.ts"]), &[], 10.0).await.unwrap();
    assert_eq!(report_text(prop(&report, "restarted")), r#"[{"service":"app","ready":true,"retried":true}]"#, "{}", report_text(&report));
    assert_eq!(recreate_calls(&world).len(), 2, "두 번 만들어야 한다");
    stop(&engine, &live.session.id).await;
}

// ───────────── systemPackages 훅: 쓰지 않고 같을 때만 통과 ─────────────

/// `screen_project`는 `systemPackages`를 거르지 않는다. 그래서 훅이 생성 Dockerfile이 선언과 같을 때만 통과시키고, 다르면 쓰지 않고 오류로 닫는다. 파일이 없으면 건너뛴다
#[tokio::test]
async fn system_packages는_dockerfile이_선언과_같을_때만_통과하고_다르면_오류다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let ok_answers = with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)]);
    let live = booted(&world, &engine, ok_answers.clone()).await;
    let work = world.work_dir(&live.session.id);
    let with_packages = STUDIO_YAML.replace("    port: 3000\n", "    port: 3000\n    systemPackages: [curl]\n");
    // (1) 생성 Dockerfile이 없다: 건너뛰고 다시 띄운다(Node와 같다)
    write_file(&work, "studio.yaml", &with_packages);
    let report = engine.app.restart_services_for_test(&live.session.id, &strings(&["studio.yaml"]), &[], 10.0).await.unwrap();
    assert_eq!(report_text(prop(&report, "restarted")), r#"[{"service":"app","ready":true}]"#);
    // (2) 선언이 있는데 Dockerfile에 아직 없다: 쓰지 않고 오류. 다시 띄우지 않는다
    let base = "FROM node:22-alpine\nWORKDIR /app\n";
    write_file(&work, "app/Dockerfile.b-studio", base);
    let ups = recreate_calls(&world).len();
    let error = engine.app.restart_services_for_test(&live.session.id, &strings(&["studio.yaml"]), &[], 10.0).await.unwrap_err();
    assert!(error.contains("app/Dockerfile.b-studio") && error.contains("systemPackages") && error.contains("고쳐 쓰지 않아"), "{error}");
    assert_eq!(std::fs::read_to_string(work.join("app/Dockerfile.b-studio")).unwrap(), base, "Dockerfile을 고쳐 썼다");
    assert_eq!(recreate_calls(&world).len(), ups, "오류인데 다시 띄웠다");
    // (3) 이미 선언과 같다: 통과
    let applied = jangseung_guard::system_packages::apply_system_packages(base, &strings(&["curl"])).unwrap();
    assert_ne!(applied, base);
    write_file(&work, "app/Dockerfile.b-studio", &applied);
    let report = engine.app.restart_services_for_test(&live.session.id, &strings(&["studio.yaml"]), &[], 10.0).await.unwrap();
    assert_eq!(report_text(prop(&report, "restarted")), r#"[{"service":"app","ready":true}]"#);
    // (4) 선언을 지웠는데 옛 설치 블록이 남았다: 맞춰야 하므로 오류(Node는 블록을 지운다)
    write_file(&work, "studio.yaml", STUDIO_YAML);
    let error = engine.app.restart_services_for_test(&live.session.id, &strings(&["studio.yaml"]), &[], 10.0).await.unwrap_err();
    assert!(error.contains("app/Dockerfile.b-studio"), "{error}");
    stop(&engine, &live.session.id).await;
}

/// 되돌린 studio.yaml이 스키마에 맞지 않으면 옛 project로 계속하고 오류는 specError로 돌려준다(Node와 같다)
#[tokio::test]
async fn 스키마에_맞지_않는_studio_yaml은_spec_error로_돌려주고_옛_project로_계속한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)])).await;
    write_file(&world.work_dir(&live.session.id), "studio.yaml", "version: 1\nname: demo\nservices: 5\n");
    let report = engine.app.restart_services_for_test(&live.session.id, &strings(&["studio.yaml"]), &[], 10.0).await.unwrap();
    assert!(prop(&report, "specError").as_str().unwrap().contains("studio.yaml"), "{}", report_text(&report));
    assert_eq!(report_text(prop(&report, "restarted")), r#"[{"service":"app","ready":true}]"#);
    stop(&engine, &live.session.id).await;
}

// ───────────── finish_revert: reverted 이벤트와 뒷일 ─────────────

fn files_of(files: &[&str], backup: Option<&str>) -> RevertedFiles {
    RevertedFiles { files: strings(files), patch: "PATCH".to_owned(), backup: backup.map(|text| js_json::parse(text).unwrap()) }
}

/// 서비스를 다시 띄운 뒤 `reverted`를 낸다. 서비스 상태 알림 → reverted 순서이고 키 순서·내용은 Node와 같다. 저장 파일에도 쌓인다
#[tokio::test]
async fn 서비스를_다시_띄운_뒤_reverted를_내고_저장한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)])).await;
    write_file(&world.work_dir(&live.session.id), "app/new.ts", "export {};\n");
    let tap = EventTap::open(&engine, &live.session.id).await;
    let reverted = files_of(&["app/new.ts"], Some(r#"{"id":"b1","files":["app/new.ts"]}"#));
    let request = RevertRequest { run_id: "run-1", cancelled: true, host_only: false, reverted: &reverted, also_restart: &[], tail: RevertTail::RestartServices };
    let after = engine.app.finish_revert_for_test(&live.session.id, &request, 10.0).await.unwrap();
    assert!(matches!(after, AfterRevert::Restarted(_)), "{after:?}");
    wait_until("reverted 이벤트", || !tap.of_type("reverted").is_empty()).await;
    let frames = tap.after_sync();
    let position = |kind: &str| frames.iter().position(|frame| frame["type"] == kind).unwrap_or_else(|| panic!("{kind} 이벤트가 없다"));
    assert!(position("service") < position("reverted"), "서비스 알림이 reverted보다 먼저여야 한다");
    let event = &tap.of_type("reverted")[0];
    assert_eq!(event["runId"], "run-1");
    assert_eq!(event["cancelled"], true);
    assert_eq!(event["files"], serde_json::json!(["app/new.ts"]));
    assert_eq!(event["patch"], "PATCH");
    assert_eq!(event["restarted"], serde_json::json!([{ "service": "app", "ready": true }]));
    assert_eq!(event["databases"], serde_json::json!([]));
    assert!(event["sync"]["elapsedMs"].is_number());
    assert_eq!(event["backup"], serde_json::json!({"id": "b1", "files": ["app/new.ts"]}));
    // 저장 파일에 이 이벤트가 쌓였다(emit이 저장을 예약하는 것과 같다)
    let saved = std::fs::read_to_string(world.sessions.join(format!("demo-{}/.git/b-studio/session.json", live.session.id))).unwrap();
    assert!(saved.contains("\"type\":\"reverted\""), "저장 파일에 reverted가 없다");
    stop(&engine, &live.session.id).await;
}

/// 켜지 않은 세션(host_only): 다시 띄우지 않고 `restarted: []`인 reverted만 낸다(docker를 부르지 않는다). 아무것도 없으면(Nothing) 이벤트도 없다. 입력과 어긋난 tail은 오류다
#[tokio::test]
async fn host_only와_nothing과_어긋난_tail() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, success_answers()).await;
    let tap = EventTap::open(&engine, &live.session.id).await;
    let reverted = files_of(&["a.ts"], None);
    let host_only = RevertRequest { run_id: "r2", cancelled: false, host_only: true, reverted: &reverted, also_restart: &[], tail: RevertTail::HostOnlyReport };
    assert_eq!(engine.app.finish_revert_for_test(&live.session.id, &host_only, 10.0).await.unwrap(), AfterRevert::HostOnly);
    wait_until("reverted 이벤트", || !tap.of_type("reverted").is_empty()).await;
    let event = &tap.of_type("reverted")[0];
    assert_eq!(event["restarted"], serde_json::json!([]));
    assert!(event.get("sync").is_none() && event.get("cancelled").is_none() && event.get("backup").is_none(), "{event}");
    assert!(restart_calls(&world).is_empty(), "host_only인데 다시 띄우는 docker를 불렀다: {:?}", restart_calls(&world));
    // 아무것도 없다: 이벤트도 docker도 없다
    let empty = files_of(&[], None);
    let nothing = RevertRequest { run_id: "r3", cancelled: false, host_only: false, reverted: &empty, also_restart: &[], tail: RevertTail::Nothing };
    assert_eq!(engine.app.finish_revert_for_test(&live.session.id, &nothing, 10.0).await.unwrap(), AfterRevert::NoEvent);
    // tail이 입력과 맞지 않으면 아무것도 하지 않고 오류다(파일이 있는데 Nothing)
    let wrong = RevertRequest { run_id: "r4", cancelled: false, host_only: false, reverted: &reverted, also_restart: &[], tail: RevertTail::Nothing };
    assert!(engine.app.finish_revert_for_test(&live.session.id, &wrong, 10.0).await.is_err());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(tap.of_type("reverted").len(), 1, "이벤트가 더 나갔다");
    assert!(restart_calls(&world).is_empty());
    stop(&engine, &live.session.id).await;
}

/// 사용자 결정(2026-12-05): 되돌린 뒤 다시 읽은 studio.yaml이 켜기 거름에 걸리면 서비스를 다시 띄우지 않고 notice만 낸다(reverted는 `restarted: []`, docker 호출 없음).
/// 거름에 걸린 값으로도 값은 갈아 끼워진다(다음 실행은 이음이 거름으로 거절한다)
#[tokio::test]
async fn 되돌린_studio_yaml이_켜기_거름에_걸리면_다시_띄우지_않고_알리기만_한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)])).await;
    let (boot, shared) = engine.app.live_session(&live.session.id).unwrap();
    // 되돌린 studio.yaml이 계약(contract)을 선언한다: 이 엔진은 그런 프로젝트를 켜지 않는다
    let declared = STUDIO_YAML.replace("    port: 3000\n", "    port: 3000\n    contract: { extract: /v3/api-docs }\n");
    write_file(&world.work_dir(&live.session.id), "studio.yaml", &declared);
    assert!(boot.reload_project(&shared, &live.session.id).await, "다시 읽혀야 한다");
    let tap = EventTap::open(&engine, &live.session.id).await;
    let reverted = files_of(&["studio.yaml"], Some(r#"{"id":"b1"}"#));
    let request = RevertRequest { run_id: "r5", cancelled: false, host_only: false, reverted: &reverted, also_restart: &[], tail: RevertTail::RestartServices };
    let after = engine.app.finish_revert_for_test(&live.session.id, &request, 10.0).await.unwrap();
    let AfterRevert::Skipped(reasons) = after else { panic!("{after:?}") };
    assert!(reasons.iter().any(|reason| reason.contains("계약(contract)")), "{reasons:?}");
    wait_until("reverted 이벤트", || !tap.of_type("reverted").is_empty()).await;
    let frames = tap.after_sync();
    let notice = frames.iter().find(|frame| frame["type"] == "notice").expect("notice");
    assert_eq!(notice["text"], format!("되돌린 studio.yaml에 이 엔진이 다루지 않는 선언이 있어 서비스를 다시 띄우지 않았습니다: {}", reasons.join("; ")));
    let order: Vec<&str> = frames.iter().map(|frame| frame["type"].as_str().unwrap()).filter(|kind| *kind == "notice" || *kind == "reverted").collect();
    assert_eq!(order, ["notice", "reverted"]);
    let event = &tap.of_type("reverted")[0];
    assert_eq!(event["restarted"], serde_json::json!([]));
    assert!(event.get("sync").is_none(), "{event}");
    assert_eq!(event["backup"], serde_json::json!({"id": "b1"}));
    assert!(restart_calls(&world).is_empty(), "거름에 걸렸는데 다시 띄우는 docker를 불렀다: {:?}", restart_calls(&world));
    stop(&engine, &live.session.id).await;
}

/// 재시작이 오류(`Err`)로 끝나면 `reverted`를 내지 않고 오류를 돌려준다(되돌리기는 이미 끝났다: 닫기 조립이 "변경을 되돌리지 못했습니다"로 적는다). 삼키지 않는다
#[tokio::test]
async fn 재시작이_오류로_끝나면_reverted를_내지_않고_오류를_돌려준다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let live = booted(&world, &engine, with(success_answers(), &[("other.sh", SYNC_ANSWER), ("logs.app.out", LOGS)])).await;
    let work = world.work_dir(&live.session.id);
    // systemPackages 선언이 있는데 Dockerfile이 그대로다: 훅 오류
    write_file(&work, "studio.yaml", &STUDIO_YAML.replace("    port: 3000\n", "    port: 3000\n    systemPackages: [curl]\n"));
    write_file(&work, "app/Dockerfile.b-studio", "FROM node:22-alpine\n");
    let tap = EventTap::open(&engine, &live.session.id).await;
    let reverted = files_of(&["studio.yaml"], None);
    let request = RevertRequest { run_id: "r6", cancelled: false, host_only: false, reverted: &reverted, also_restart: &[], tail: RevertTail::RestartServices };
    let error = engine.app.finish_revert_for_test(&live.session.id, &request, 10.0).await.unwrap_err();
    assert!(error.contains("Dockerfile.b-studio"), "{error}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(tap.of_type("reverted").is_empty(), "오류인데 reverted를 냈다");
    assert!(recreate_calls(&world).is_empty());
    stop(&engine, &live.session.id).await;
}

/// 진짜 세션 스냅샷에서 `unsettled`를 읽는다: 켜기를 마친 세션의 서비스는 모두 ready라 취소해도 비어 있다. 켜기 전이면 준비되지 않은 서비스가 나온다
#[tokio::test]
async fn 스냅샷의_서비스_상태에서_unsettled를_읽는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    // 켜기 전: 서비스가 준비되지 않았다
    assert_eq!(engine.app.unsettled_services_for_test(&session.id, true, false).unwrap(), strings(&["app"]));
    assert_eq!(engine.app.unsettled_services_for_test(&session.id, true, true).unwrap(), Vec::<String>::new());
    assert_eq!(engine.app.unsettled_services_for_test(&session.id, false, false).unwrap(), Vec::<String>::new());
    engine.app.ensure_booted(&session.id).await.expect("켜기");
    assert_eq!(engine.app.unsettled_services_for_test(&session.id, true, false).unwrap(), Vec::<String>::new());
    assert!(engine.app.unsettled_services_for_test("없는-세션", true, false).is_err());
    stop(&engine, &session.id).await;
}
