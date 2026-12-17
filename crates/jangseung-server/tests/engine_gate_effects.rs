//! 게이트 호스트의 읽기 효과(`gate_effects::EngineGateEffects`, H6e-2a, ADR-328, #1784)를 진짜 세션·진짜 git·진짜 파일 시스템으로 본다. 어디에도 잇지 않았다: 시험이 효과를 직접 부른다.
//!
//! 진짜 세션 + 가짜 docker(`vectors/boot-fake-docker.sh`)로 세션만 만들고(켜지 않는다) 그 세션의 켜기 값(`EngineApp::live_session`)으로 효과를 만든다.
//! 모든 폴더는 임시 폴더다. 진짜 docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다. 기대값에 기계에 달린 값(대소문자 무시 볼륨·정규화·inode)을 쓰지 않는다.
//! 열린 쪽(빈 답이 통과로 이어지는 쪽)으로 틀리는 자리를 하나씩 시험으로 묶는다: 시험 변경·자동 읽기·시크릿 찾기가 읽지 못함·상한 초과·링크·숨긴 이름·어긋난 루트에서 빈 답을 내지 않는다.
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

fn project_name(project: &jangseung_guard::js_json::JsValue) -> String {
    project.prop("spec").and_then(|spec| spec.prop("name")).and_then(|name| name.as_str()).unwrap_or("?").to_owned()
}


fn git(world: &World, dir: &std::path::Path, args: &[&str]) -> String {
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

fn write(path: &std::path::Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn head_sha(world: &World, id: &str) -> String {
    git(world, &world.work_dir(id), &["rev-parse", "HEAD"]).trim().to_owned()
}

/// 세션 스냅샷의 마지막 체크포인트 sha
fn snapshot_first_sha(engine: &Engine, id: &str) -> String {
    let (_, shared) = engine.app.live_session(id).expect("세션");
    let table = shared.lock().unwrap();
    let snapshot = table.get(id).unwrap().snapshot().clone();
    match snapshot.prop("checkpoints") {
        Some(jangseung_guard::js_json::JsValue::Arr(list)) => list[0].prop("sha").and_then(|sha| sha.as_str()).unwrap().to_owned(),
        other => panic!("checkpoints가 없습니다: {other:?}"),
    }
}


use jangseung_guard::js_json::{object, JsValue};
use jangseung_io::checkpoint_changes::BaselineSnapshot;
use jangseung_io::gate_host::{AutoFileRead, AutoNode, GateEffects};
use jangseung_server::engine::close_revert::SECRETS_UNREDACTED_NOTICE;
use jangseung_server::engine::gate_effects::{EngineGateEffects, GATE_SECRETS_UNKNOWN, REDACT_REFUSED};

fn effects(engine: &Engine, session: &Session) -> EngineGateEffects {
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    EngineGateEffects::new(boot, shared, &session.id, "run-1")
}

fn other_dir() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("gate-other-").tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
}

fn event(kind: &str, text: &str) -> JsValue {
    object(vec![("type", Some(JsValue::str(kind))), ("text", Some(JsValue::str(text)))])
}

const TEST_FILE: &str = "app/foo.test.ts";
const TEST_BODY: &str = "import { it, expect } from 'vitest';\nit('더한다', () => {\n  expect(1 + 1).toBe(2);\n});\n";

// ═════════════════════════ emit ═════════════════════════

#[tokio::test]
async fn emit은_세션_이벤트에_agent_꼴로_쌓고_토큰은_옮기지_않는다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let tap = EventTap::open(&engine, &session.id).await;
    let fx = effects(&engine, &session);

    fx.emit(&event("text", "안녕하세요")).unwrap();
    fx.emit(&event("tokens", "센 값")).unwrap();

    wait_until("agent 이벤트", || tap.frames().iter().any(|frame| frame["type"] == "agent")).await;
    let agents: Vec<Value> = tap.frames().into_iter().filter(|frame| frame["type"] == "agent").collect();
    assert_eq!(agents.len(), 1, "토큰 이벤트는 옮기지 않는다: {agents:?}");
    assert_eq!(agents[0]["runId"], "run-1");
    assert_eq!(agents[0]["event"], serde_json::json!({ "type": "text", "text": "안녕하세요" }));
}

#[tokio::test]
async fn emit은_표에_세션이_없으면_오류다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let fx = EngineGateEffects::new(boot, shared, "no-such-session", "run-1");
    let error = fx.emit(&event("text", "늦은 이벤트")).unwrap_err();
    assert!(error.contains("표에 없어"), "{error}");
}

// ═════════════════════════ redact·find_secrets ═════════════════════════

#[tokio::test]
async fn 시크릿을_쥐지_않는_세션은_원문_그대로_가리고_빈_목록을_돌려준다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let fx = effects(&engine, &session);
    assert_eq!(fx.redact("sk_test_abcdef 그대로"), "sk_test_abcdef 그대로");
    assert_eq!(fx.find_secrets("아무 내용").await.unwrap(), Vec::<String>::new());
}

#[tokio::test]
async fn 시크릿을_쥔_세션은_없다고_답하지_않고_원문도_내보내지_않는다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let fx = effects(&engine, &session).with_secrets_held();
    let error = fx.find_secrets("sk_test_abcdef").await.unwrap_err();
    assert!(!error.missing, "이은 적 없는 효과가 아니라 찾지 못한 것이다");
    assert!(!error.message.contains("sk_test_abcdef"));
    let redacted = fx.redact("토큰 sk_test_abcdef 입니다");
    assert_eq!(redacted, REDACT_REFUSED);
    assert!(!redacted.contains("sk_test_abcdef"));
}

// ═════════════════════════ 세션 중에 선언한 시크릿(#1879, ADR-356) ═════════════════════════

/// 가짜 시크릿 값(진짜 값이 아니다)
const FAKE_SECRET: &str = "pk_test_fake_1879_gate_zxcvbn";

fn declaring_yaml() -> String {
    format!("{STUDIO_YAML}secrets:\n  PAYMENT_KEY:\n    services: [app]\n")
}

/// 마지막 체크포인트(기억한 Git)의 생성 파일 스냅샷 자리에 studio.yaml을 둔다(ADR-141: git 추적 밖의 studio.yaml)
fn write_snapshot_spec(world: &World, engine: &Engine, session: &Session, text: &str) {
    let (boot, _) = engine.app.live_session(&session.id).expect("세션");
    let sha = boot.git_memory().expect("기억한 Git").last_checkpoint;
    write(&world.work_dir(&session.id).join(".git/b-studio/excluded").join(sha).join("files/studio.yaml"), text);
}

fn unredacted_notices(tap: &EventTap) -> usize {
    tap.notices().iter().filter(|text| text.as_str() == SECRETS_UNREDACTED_NOTICE).count()
}

#[tokio::test]
async fn 세션_중에_작업_복사본에_선언한_시크릿이_있으면_누출_검사는_없음이_아니라_모르고_알림은_한_번이다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let tap = EventTap::open(&engine, &session.id).await;
    let fx = effects(&engine, &session);
    let dir = world.work_dir(&session.id);
    write(&dir.join("studio.yaml"), &declaring_yaml());
    write(&dir.join("app/key.txt"), &format!("KEY={FAKE_SECRET}\n"));
    let content = format!("KEY={FAKE_SECRET}\n");
    // 값을 쥐지 않아 찾을 수 없다: 빈 목록(없음)이 아니라 모름이다
    let error = fx.find_secrets(&content).await.expect_err("선언이 있는데 없음으로 답했다");
    assert_eq!(error.message, GATE_SECRETS_UNKNOWN);
    assert!(!error.missing);
    for leaked in [FAKE_SECRET, "PAYMENT_KEY", dir.to_str().unwrap()] {
        assert!(!error.message.contains(leaked), "까닭 글에 {leaked}가 실렸다");
    }
    // 파일마다 부르므로 두 번 불러도 알림은 한 번이다
    assert!(fx.find_secrets("다른 파일").await.is_err());
    wait_until("가림 알림", || unredacted_notices(&tap) >= 1).await;
    // 가림은 값을 몰라 가릴 수 없다(원문 그대로다). 그 사실은 위 알림 한 번으로 알린다
    assert_eq!(fx.redact(&content), content);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(unredacted_notices(&tap), 1, "{:?}", tap.notices());
    for text in tap.notices() {
        for leaked in [FAKE_SECRET, "PAYMENT_KEY", dir.to_str().unwrap()] {
            assert!(!text.contains(leaked), "알림에 {leaked}가 실렸다: {text}");
        }
    }
    // 선언을 지우면 다시 없음이고, 다시 선언하면 알림을 한 번 더 낸다
    write(&dir.join("studio.yaml"), STUDIO_YAML);
    assert_eq!(fx.find_secrets(&content).await.unwrap(), Vec::<String>::new());
    write(&dir.join("studio.yaml"), &declaring_yaml());
    assert!(fx.find_secrets(&content).await.is_err());
    wait_until("두 번째 가림 알림", || unredacted_notices(&tap) == 2).await;
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 마지막_체크포인트의_생성_파일_스냅샷이_시크릿을_선언하면_누출_검사는_모른다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let fx = effects(&engine, &session);
    assert_eq!(fx.find_secrets("x").await.unwrap(), Vec::<String>::new(), "시험의 전제: 처음에는 선언이 없다");
    // 작업 복사본의 studio.yaml은 그대로이고 마지막 체크포인트 쪽만 선언한다
    write_snapshot_spec(&world, &engine, &session, &declaring_yaml());
    assert_eq!(fx.find_secrets(&format!("KEY={FAKE_SECRET}")).await.unwrap_err().message, GATE_SECRETS_UNKNOWN);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 작업_복사본_studio_yaml의_형식_오류_하나뿐이면_누출_검사는_빈_목록이고_다른_까닭이_겹치면_모른다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let tap = EventTap::open(&engine, &session.id).await;
    let fx = effects(&engine, &session);
    let dir = world.work_dir(&session.id);
    // 형식 오류 하나뿐: 게이트가 같은 파일을 다시 읽다 선언 오류로 돌려보낸다(에이전트가 고칠 수 있다). 누출 검사가 실행을 실패로 닫지 않는다
    write(&dir.join("studio.yaml"), "version: [\n");
    assert_eq!(fx.find_secrets("아무 내용").await.unwrap(), Vec::<String>::new());
    // 확인하지 못한 것은 맞으니 가림 알림은 낸다(Node와 같다)
    wait_until("가림 알림", || unredacted_notices(&tap) == 1).await;
    // 마지막 체크포인트도 선언하면 형식 오류 하나뿐이 아니다
    write_snapshot_spec(&world, &engine, &session, &declaring_yaml());
    assert_eq!(fx.find_secrets("아무 내용").await.unwrap_err().message, GATE_SECRETS_UNKNOWN);
    // 형식 오류가 아니라 읽지 못한 것(밖을 가리키는 링크)은 예외가 아니다
    std::fs::remove_dir_all(dir.join(".git/b-studio/excluded")).unwrap();
    let outside = other_dir();
    write(&outside.path().join("studio.yaml"), STUDIO_YAML);
    std::fs::remove_file(dir.join("studio.yaml")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("studio.yaml"), dir.join("studio.yaml")).unwrap();
    assert_eq!(fx.find_secrets("아무 내용").await.unwrap_err().message, GATE_SECRETS_UNKNOWN);
    stop(&engine, &session.id).await;
}

// ═════════════════════════ test_changes ═════════════════════════

#[tokio::test]
async fn 시험_변경은_체크포인트가_커밋할_대상과_같은_저장소에서_읽는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let fx = effects(&engine, &session);
    assert_eq!(fx.test_changes().await.unwrap(), Vec::new(), "바뀐 것이 없으면 빈 목록이다");

    write(&world.work_dir(&session.id).join(TEST_FILE), TEST_BODY);
    let changes = fx.test_changes().await.unwrap();
    let change = changes.iter().find(|change| change.path == TEST_FILE).unwrap_or_else(|| panic!("새 시험 파일이 없다: {changes:?}"));
    assert_eq!(change.status, 'A');
    assert!(change.added.as_ref().is_some_and(|lines| lines.iter().any(|line| line.contains("expect(1 + 1)"))), "{change:?}");
}

#[tokio::test]
async fn 시험_변경을_끝까지_읽지_못하면_빈_목록이_아니라_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join(TEST_FILE), TEST_BODY);
    // 중첩 저장소는 체크포인트가 끝까지 읽지 못하는 모양이다
    git(&world, &work, &["init", "-q", "app/nested"]);
    let error = effects(&engine, &session).test_changes().await.expect_err("빈 목록이면 약해진 시험이 통과한다");
    assert!(!error.is_empty());
}

#[tokio::test]
async fn 프로젝트_루트가_작업_복사본과_다른_폴더면_읽는_효과가_모두_닫힌다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let other = other_dir();
    std::fs::write(other.path().join("a.txt"), "x").unwrap();
    let fx = effects(&engine, &session).with_project_root(other.path().to_str().unwrap());
    let reason = |error: String| assert!(error.contains("다른 폴더"), "{error}");
    reason(fx.test_changes().await.unwrap_err());
    reason(fx.baseline_snapshot().await.map(|_| ()).unwrap_err().message);
    reason(fx.auto_lstat("a.txt".to_owned()).await.map(|_| ()).unwrap_err().message);
    reason(fx.auto_read_dir(".".to_owned(), 10).await.map(|_| ()).unwrap_err().message);
    reason(fx.auto_read_file("a.txt".to_owned(), 10).await.map(|_| ()).unwrap_err().message);
}

// ═════════════════════════ baseline_snapshot ═════════════════════════

#[tokio::test]
async fn 변경_전_재료는_서버가_아는_마지막_체크포인트에서_읽는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let fx = effects(&engine, &session);
    write(&work.join("app/readme.txt"), "바뀐 데모\n");
    match fx.baseline_snapshot().await.unwrap() {
        BaselineSnapshot::Ok(files) => {
            let file = files.iter().find(|file| file.path == "app/readme.txt").unwrap_or_else(|| panic!("{files:?}"));
            assert_eq!(file.content.as_deref(), Some("데모\n".as_bytes()), "체크포인트의 내용이다");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn 저장소의_head가_스냅샷의_체크포인트보다_앞서도_기준은_스냅샷의_체크포인트다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let known = snapshot_first_sha(&engine, &session.id);
    // 서버가 모르는 커밋으로 HEAD만 앞서고, 그 위에서 같은 파일을 또 고친다(바뀐 파일의 목록은 HEAD와의 차이로 읽고 내용은 체크포인트에서 읽는다)
    write(&work.join("app/readme.txt"), "몰래 커밋한 데모\n");
    git(&world, &work, &["add", "-A"]);
    git(&world, &work, &["commit", "-q", "-m", "몰래"]);
    write(&work.join("app/readme.txt"), "또 고친 데모\n");
    assert_ne!(head_sha(&world, &session.id), known, "시험의 전제");
    match effects(&engine, &session).baseline_snapshot().await.unwrap() {
        BaselineSnapshot::Ok(files) => {
            let file = files.iter().find(|file| file.path == "app/readme.txt").unwrap_or_else(|| panic!("HEAD를 기준으로 읽었다: {files:?}"));
            assert_eq!(file.content.as_deref(), Some("데모\n".as_bytes()));
        }
        other => panic!("{other:?}"),
    }
}

// ═════════════════════════ 자동 읽기 ═════════════════════════

struct Tree {
    work: PathBuf,
    _outside: tempfile::TempDir,
}

fn build_tree(world: &World, id: &str) -> Tree {
    let work = world.work_dir(id);
    let outside = other_dir();
    std::fs::write(outside.path().join("secret.txt"), "루트 밖의 비밀").unwrap();
    std::os::unix::fs::symlink(outside.path(), work.join("out")).unwrap();
    std::os::unix::fs::symlink("app/readme.txt", work.join("flink")).unwrap();
    write(&work.join(".env"), "KEY=value\n");
    write(&work.join("app/src/a.ts"), "export const a = 1;\n");
    for index in 0..6 {
        write(&work.join(format!("many/f{index}.txt")), "x");
    }
    Tree { work, _outside: outside }
}

#[tokio::test]
async fn 자동_읽기는_종류를_링크를_따라가지_않고_알린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let _tree = build_tree(&world, &session.id);
    let fx = effects(&engine, &session);
    let kind = |path: &str| fx.auto_lstat(path.to_owned());
    assert_eq!(kind("app/readme.txt").await.unwrap(), AutoNode::File);
    assert_eq!(kind("app").await.unwrap(), AutoNode::Dir);
    assert_eq!(kind(".").await.unwrap(), AutoNode::Dir);
    assert_eq!(kind("flink").await.unwrap(), AutoNode::Link, "마지막 조각의 링크도 따라가지 않는다");
    assert_eq!(kind("out").await.unwrap(), AutoNode::Link);
    assert_eq!(kind("nope").await.unwrap(), AutoNode::Missing);
    assert_eq!(kind("nope/deeper").await.unwrap(), AutoNode::Missing);
    assert_eq!(kind("app/readme.txt/deeper").await.unwrap(), AutoNode::Missing, "파일 아래는 없다");
}

#[tokio::test]
async fn 자동_읽기는_중간_조각의_링크와_루트_밖과_숨긴_이름을_없음이_아니라_오류로_닫는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let _tree = build_tree(&world, &session.id);
    let fx = effects(&engine, &session);
    for path in ["out/secret.txt", "out/nope", "../x", "app/../../x", "/etc/hosts", ".env", ".ENV", "app/.env.local", ".git/config", "node_modules/x", "a\\.env"] {
        assert!(fx.auto_lstat(path.to_owned()).await.is_err(), "lstat {path}");
        assert!(fx.auto_read_file(path.to_owned(), 1000).await.map(|read| matches!(read, AutoFileRead::Bytes(_) | AutoFileRead::Missing)) != Ok(true), "read {path}");
        assert!(fx.auto_read_dir(path.to_owned(), 1000).await.is_err(), "read_dir {path}");
    }
}

#[tokio::test]
async fn 자동_폴더_읽기는_항목을_읽는_도중에_세고_상한을_넘으면_자르지_않고_오류다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let _tree = build_tree(&world, &session.id);
    let fx = effects(&engine, &session);
    let mut names: Vec<String> = fx.auto_read_dir("many".to_owned(), 6).await.unwrap().into_iter().map(|entry| entry.name).collect();
    names.sort();
    assert_eq!(names, ["f0.txt", "f1.txt", "f2.txt", "f3.txt", "f4.txt", "f5.txt"]);
    assert!(fx.auto_read_dir("many".to_owned(), 5).await.is_err(), "상한 + 1개째에서 멈춘다");
    // 루트 목록: 숨긴 이름(.env·.git)은 돌려주지 않고 링크는 링크로 알린다
    let root = fx.auto_read_dir(".".to_owned(), 1000).await.unwrap();
    assert!(root.iter().all(|entry| entry.name != ".env" && entry.name != ".git"), "{root:?}");
    assert_eq!(root.iter().find(|entry| entry.name == "out").map(|entry| entry.kind), Some(AutoNode::Link));
    assert_eq!(root.iter().find(|entry| entry.name == "app").map(|entry| entry.kind), Some(AutoNode::Dir));
    // 링크 너머·파일은 폴더로 읽지 않는다
    assert!(fx.auto_read_dir("out".to_owned(), 1000).await.is_err());
    assert!(fx.auto_read_dir("app/readme.txt".to_owned(), 1000).await.is_err());
}

#[tokio::test]
async fn 자동_파일_읽기는_크기를_읽기_전에_보고_링크와_폴더는_읽지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let _tree = build_tree(&world, &session.id);
    let fx = effects(&engine, &session);
    let size = "데모\n".len();
    assert_eq!(fx.auto_read_file("app/readme.txt".to_owned(), size).await.unwrap(), AutoFileRead::Bytes("데모\n".as_bytes().to_vec()), "정확히 상한이면 읽는다");
    assert!(matches!(fx.auto_read_file("app/readme.txt".to_owned(), size - 1).await.unwrap(), AutoFileRead::Irregular(_)), "상한보다 크면 읽지 않는다");
    assert!(matches!(fx.auto_read_file("flink".to_owned(), 1000).await.unwrap(), AutoFileRead::Irregular(_)), "링크");
    assert!(matches!(fx.auto_read_file("app".to_owned(), 1000).await.unwrap(), AutoFileRead::Irregular(_)), "폴더");
    for path in ["out/secret.txt", "../x", "/etc/hosts"] {
        match fx.auto_read_file(path.to_owned(), 1000).await {
            Ok(AutoFileRead::Bytes(bytes)) => panic!("{path}: 루트 밖 내용을 읽었다({} 바이트)", bytes.len()),
            Ok(AutoFileRead::Missing) => panic!("{path}: 막힌 경로를 없음으로 읽었다"),
            Ok(AutoFileRead::Irregular(reason)) => assert!(!reason.contains("비밀"), "{reason}"),
            Err(_) => {}
        }
    }
    assert_eq!(fx.auto_read_file("nope.txt".to_owned(), 1000).await.unwrap(), AutoFileRead::Missing);
}

// ═════════════════════════ EngineApp 헬퍼 ═════════════════════════

use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_run::{begin_terminal_run, ActiveRun, BeginOptions, Begun, RunEffects};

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

async fn open_run(engine: &Engine, id: &str) -> Arc<ActiveRun> {
    let host = engine.app.terminal_run_host(id).await.unwrap();
    match tokio::time::timeout(Duration::from_secs(20), begin_terminal_run(&host, &Passing, "고쳐 주세요", BeginOptions { from_prompt: true, read_only: None })).await.unwrap().unwrap() {
        Begun::Opened(run) => run,
        _ => panic!("열려야 한다"),
    }
}

#[tokio::test]
async fn 효과는_이_세션에_걸린_실행에만_만들고_그_실행의_run_id로_이벤트를_낸다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let run = open_run(&engine, &session.id).await;
    let tap = EventTap::open(&engine, &session.id).await;

    let fx = engine.app.terminal_gate_effects(&session.id, &run).await.unwrap();
    fx.emit(&event("text", "헬퍼로 만든 효과")).unwrap();
    wait_until("agent 이벤트", || tap.frames().iter().any(|frame| frame["type"] == "agent")).await;
    let agent = tap.frames().into_iter().find(|frame| frame["type"] == "agent").unwrap();
    assert_eq!(agent["runId"], run.id.as_str());

    assert!(engine.app.terminal_gate_effects("no-such-session", &run).await.is_err(), "없는 세션");
    // 걸린 실행이 아닌 실행(다른 `Arc`)으로는 만들지 않는다
    let (other_world, other_engine, other_session) = fresh().await;
    let other_run = open_run(&other_engine, &other_session.id).await;
    let error = engine.app.terminal_gate_effects(&session.id, &other_run).await.map(|_| ()).unwrap_err();
    assert!(error.contains("걸린 실행이 아니라"), "{error}");
    drop((other_world, other_engine));
}
