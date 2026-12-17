//! 체크포인트 저장 상태 부품(H6d-1, ADR-320, #1764)을 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다.
//!
//! - 진짜 TS가 만든 벡터(`vectors/checkpoint-state-vectors.json`, 생성기 `gen-checkpoint-state-vectors.ts`): 증거 기준 체크포인트 고르기, 게이트 기록(`Workflow-Passed`) 조건, 저장 파일을 읽을 때의 `gatedCheckpoints` 거름.
//!   저장 파일 본문(`gatedCheckpoints` 키)은 `vectors/create-reads-vectors.json`의 스냅샷 사례가 진짜 TS의 `persistedBody`·`splitPersisted`와 견준다(`engine_create_reads.rs`).
//! - 진짜 세션 + 가짜 docker(`vectors/boot-fake-docker.sh`): `checkpoint` 이벤트 기록 도우미가 목록·이벤트·저장 파일을 함께 바꾸는지.
//! - 가짜 호스트 + 진짜 수명 코어: 저장 중 실행(`RunSlot::saving_run`)이 닫기와 겹칠 때.
//! 모든 폴더는 임시 폴더다. 진짜 docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다.
#![allow(dead_code, unused_imports)]
mod common;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::sync::Arc;
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{screen_project, BootOptions, BootRequest, ReadinessOverride};
use jangseung_server::engine::session_effects::{emit_notice, schedule_persist};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::checkpoint_save::{landed_checkpoint, Reconciled, SaveResult};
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

// ═════════════════════════ 시험 ═════════════════════════

use jangseung_guard::js_json::{self, JsValue};
use jangseung_server::engine::checkpoint_state::{evidence_base_checkpoint, gates_checkpoint, is_evidence_neutral_checkpoint, read_gated_checkpoints, record_checkpoint};
use serde_json::json;

const VECTORS: &str = include_str!("vectors/checkpoint-state-vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).expect("벡터")
}

fn js(value: &Value) -> JsValue {
    js_json::parse(&value.to_string()).expect("JS 값")
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(|item| item.as_str().unwrap().to_owned()).collect()
}

fn is_sha(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

// ── 벡터: 순수 함수 ──

#[test]
fn 증거_기준_체크포인트_고르기가_진짜_ts와_같다() {
    let vectors = vectors();
    let cases = vectors["evidenceBase"].as_array().unwrap();
    assert!(cases.len() >= 20, "사례 수 하한: {}", cases.len());
    for case in cases {
        let list: Vec<JsValue> = case["checkpoints"].as_array().unwrap().iter().map(js).collect();
        let picked = evidence_base_checkpoint(&list).and_then(|checkpoint| checkpoint.prop("sha")).and_then(JsValue::as_str).map(str::to_owned);
        assert_eq!(picked, case["expected"].as_str().map(str::to_owned), "{}", case["name"]);
    }
}

#[test]
fn 증거에_영향을_주지_않는_체크포인트_판정이_진짜_ts와_같다() {
    let vectors = vectors();
    let cases = vectors["evidenceNeutral"].as_array().unwrap();
    assert!(cases.len() >= 40, "사례 수 하한: {}", cases.len());
    let neutral = cases.iter().filter(|case| case["expected"] == true).count();
    assert!(neutral >= 5 && neutral < cases.len() - 5, "중립인 사례와 아닌 사례가 모두 있어야 한다: {neutral}/{}", cases.len());
    for case in cases {
        assert_eq!(is_evidence_neutral_checkpoint(&js(&case["checkpoint"])), case["expected"].as_bool().unwrap(), "{}", case["name"]);
    }
}

#[test]
fn 게이트_기록_조건이_진짜_ts와_같다() {
    let vectors = vectors();
    let cases = vectors["gatedTrailer"].as_array().unwrap();
    assert!(cases.len() >= 10, "사례 수 하한: {}", cases.len());
    assert!(cases.iter().any(|case| case["expected"] == true) && cases.iter().any(|case| case["expected"] == false));
    for case in cases {
        assert_eq!(gates_checkpoint(&strings(&case["trailers"])), case["expected"].as_bool().unwrap(), "{}", case["name"]);
    }
}

#[test]
fn 저장_파일의_게이트_목록은_배열이_아니거나_글자가_아니면_믿지_않는다() {
    let vectors = vectors();
    let cases = vectors["gatedRead"].as_array().unwrap();
    assert!(cases.len() >= 8, "사례 수 하한: {}", cases.len());
    for case in cases {
        let value = if case["hasKey"] == true { Some(js(&case["value"])) } else { None };
        let read = read_gated_checkpoints(value.as_ref());
        // Node는 글자면 무엇이든 남긴다. 이 엔진은 거기에 더해 40자리 16진수가 아닌 글자도 버린다(막는 쪽으로만 다르다)
        let expected: Vec<String> = case["expected"].as_array().map(|list| list.iter().map(|sha| sha.as_str().unwrap().to_owned()).filter(|sha| is_sha(sha)).collect()).unwrap_or_default();
        assert_eq!(read, expected, "{}", case["name"]);
    }
}

#[test]
fn 저장_파일의_게이트_목록은_모르는_값을_게이트를_거친_것으로_읽지_않는다() {
    let good = "a".repeat(40);
    let read = |value: Value| read_gated_checkpoints(Some(&js(&value)));
    // Node는 남기지만 sha가 아닌 글자는 어떤 체크포인트와도 맞지 않으니 이 엔진은 버린다
    assert_eq!(read(json!([good, "HEAD", "", "A".repeat(40), "a".repeat(39), "a".repeat(41), "g".repeat(40), format!("{good} ")])), [good.clone()]);
    for value in [json!(null), json!(1), json!(true), json!("a".repeat(40)), json!({"0": "a".repeat(40)}), json!([[good.clone()], {"sha": good.clone()}, 7, null])] {
        assert!(read(value.clone()).is_empty(), "{value}");
    }
    assert!(read_gated_checkpoints(None).is_empty());
}

#[test]
fn 증거_판정은_모르는_모양이면_건너뛰지_않는다() {
    let neutral = |value: Value| is_evidence_neutral_checkpoint(&js(&value));
    let req = "docs/requirements.md";
    assert!(neutral(json!({"verify": "docs", "files": [req]})));
    // 파일 목록이 배열이 아니거나 글자가 아닌 것이 섞였다(Node는 던지거나 거절한다): 중립이 아니다
    for value in [
        json!({"verify": "docs", "files": req}),
        json!({"verify": "docs", "files": null}),
        json!({"verify": "docs", "files": {"0": req, "length": 1}}),
        json!({"verify": "docs", "files": [req, 1]}),
        json!({"verify": "docs", "files": [[req]]}),
        json!({"verify": true, "files": [req]}),
        json!({"verify": ["docs"], "files": [req]}),
        json!({"verify": "docs", "files": [req], "outsideFiles": false}),
        json!({"verify": "docs", "files": [req], "outsideFiles": [0]}),
        json!({"verify": "docs", "files": [req], "outsideFiles": 0.5}),
        json!({"verify": "docs", "files": [req], "outsideFiles": -1}),
        json!(null),
        json!("docs"),
        json!([]),
    ] {
        assert!(!neutral(value.clone()), "{value}");
    }
    // 중립이 아닌 것이 하나도 없으면 가장 오래된 것, 모르는 모양의 항목은 중립이 아니라서 기준이 된다
    let list = [js(&json!({"sha": "n0", "verify": "docs", "files": [req]})), js(&json!("이상한 항목"))];
    assert_eq!(evidence_base_checkpoint(&list).map(|item| item.as_str().map(str::to_owned)), Some(Some("이상한 항목".to_owned())));
    assert!(evidence_base_checkpoint(&[]).is_none());
}

// ── 진짜 세션: 이벤트 기록 도우미 ──

fn first_checkpoint_sha(engine: &Engine, id: &str) -> String {
    snapshot_checkpoints(engine, id).first().and_then(|checkpoint| checkpoint.prop("sha")).and_then(JsValue::as_str).unwrap().to_owned()
}

fn snapshot_checkpoints(engine: &Engine, id: &str) -> Vec<JsValue> {
    let (_, shared) = engine.app.live_session(id).expect("세션");
    let table = shared.lock().unwrap();
    match table.get(id).unwrap().snapshot().prop("checkpoints") {
        Some(JsValue::Arr(list)) => list.clone(),
        other => panic!("checkpoints가 없습니다: {other:?}"),
    }
}

fn new_checkpoint(sha: &str, files: &[&str]) -> Value {
    json!({"sha": sha, "shortSha": &sha[..8], "message": "요청: 시험", "at": "2026-12-10T00:00:00.000Z", "files": files})
}

#[tokio::test]
async fn 체크포인트를_기록하면_목록_앞에_더하고_이벤트를_내고_게이트_기록은_저장_파일에_실린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).unwrap();
    let first = first_checkpoint_sha(&engine, &session.id);
    assert!(world.stored(&session.id).get("gatedCheckpoints").is_none(), "시험의 전제: 처음에는 키가 없다");
    let tap = EventTap::open(&engine, &session.id).await;

    let gated = "1".repeat(40);
    let plain = "2".repeat(40);
    let trailers = vec!["Workflow-Passed: implement, run".to_owned(), "Workflow-Verify: light".to_owned()];
    record_checkpoint(&boot, &shared, &session.id, "run-1", &new_checkpoint(&gated, &["app/a.ts"]), &trailers).unwrap().unwrap().await.unwrap();
    record_checkpoint(&boot, &shared, &session.id, "run-2", &new_checkpoint(&plain, &["app/b.ts"]), &["Workflow-Verify: docs".to_owned()]).unwrap().unwrap().await.unwrap();
    let gated_again = "3".repeat(40);
    record_checkpoint(&boot, &shared, &session.id, "run-3", &new_checkpoint(&gated_again, &["app/c.ts"]), &trailers).unwrap().unwrap().await.unwrap();

    // 목록: 최신이 앞이다
    let list = snapshot_checkpoints(&engine, &session.id);
    let shas: Vec<&str> = list.iter().map(|item| item.prop("sha").and_then(JsValue::as_str).unwrap()).collect();
    assert_eq!(shas, [gated_again.as_str(), plain.as_str(), gated.as_str(), first.as_str()]);
    // 게이트 기록: 트레일러가 있는 것만
    assert_eq!(boot.gated_checkpoints(), [gated.clone(), gated_again.clone()], "기록한 차례대로 쌓인다");
    // 저장 파일: 키는 게이트를 거친 것만 싣고 Node가 읽는 같은 모양(글자 배열)이다
    let stored = world.stored(&session.id);
    assert_eq!(stored["gatedCheckpoints"], json!([gated, gated_again]));
    assert_eq!(stored["snapshot"]["checkpoints"][0]["sha"], gated_again, "저장 파일의 스냅샷도 같은 목록이다");
    let keys: Vec<&str> = stored.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys.last().copied(), Some("gatedCheckpoints"), "Node의 persistedBody처럼 git 뒤에 온다: {keys:?}");
    assert!(keys.iter().position(|key| *key == "git") < keys.iter().position(|key| *key == "gatedCheckpoints"));
    // 이벤트: `{type, runId, checkpoint}`
    wait_until("checkpoint 이벤트 셋", || tap.frames().iter().filter(|frame| frame["type"] == "checkpoint").count() == 3).await;
    let frames: Vec<Value> = tap.frames().into_iter().filter(|frame| frame["type"] == "checkpoint").collect();
    assert_eq!(frames[0]["runId"], "run-1");
    assert_eq!(frames[0]["checkpoint"]["sha"], gated);
    assert_eq!(frames[1]["runId"], "run-2");
    let text = tap.text();
    let raw = text.lines().find(|line| line.contains("\"runId\":\"run-1\"")).unwrap();
    assert!(raw.contains(r#""type":"checkpoint","runId":"run-1","checkpoint":{"#), "키 순서는 Node의 emit과 같다: {raw}");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 게이트_트레일러가_없거나_모양이_다르면_게이트를_거친_것으로_적지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).unwrap();
    // 앞 사례의 sha는 모두 다르게
    let cases: [(&str, Vec<String>); 7] = [
        ("3", vec![]),
        ("4", vec!["Workflow-Verify: docs".to_owned()]),
        ("5", vec!["workflow-passed: run".to_owned()]),
        ("6", vec![" Workflow-Passed: run".to_owned()]),
        ("7", vec!["Workflow-Passed run".to_owned()]),
        ("8", vec!["Note: Workflow-Passed: run".to_owned()]),
        ("9", vec!["Workflow-Passed-Extra: run".to_owned()]),
    ];
    for (digit, trailers) in cases {
        let sha = digit.repeat(40);
        record_checkpoint(&boot, &shared, &session.id, "run-x", &new_checkpoint(&sha, &["app/a.ts"]), &trailers).unwrap().unwrap().await.unwrap();
        assert!(boot.gated_checkpoints().is_empty(), "{trailers:?}");
    }
    assert!(world.stored(&session.id).get("gatedCheckpoints").is_none(), "목록이 비면 키가 없다(옛 파일과 바이트가 같다)");
    assert_eq!(snapshot_checkpoints(&engine, &session.id).len(), 8, "체크포인트는 모두 기록됐다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn sha가_아닌_체크포인트는_기록하되_게이트를_거친_것으로_적지_않고_모양이_틀리면_아무것도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).unwrap();
    let before = snapshot_checkpoints(&engine, &session.id).len();
    let gated = vec!["Workflow-Passed: run".to_owned()];
    let tap = EventTap::open(&engine, &session.id).await;
    // sha가 없거나 글자가 아니거나 비었다: 오류, 아무것도 바뀌지 않는다
    for bad in [json!({"shortSha": "x"}), json!({"sha": 1}), json!({"sha": ""}), json!({"sha": null}), json!("sha"), json!(null), json!([])] {
        assert!(record_checkpoint(&boot, &shared, &session.id, "run-x", &bad, &gated).is_err(), "{bad}");
    }
    assert!(record_checkpoint(&boot, &shared, "없는-세션", "run-x", &new_checkpoint(&"a".repeat(40), &[]), &gated).is_err());
    assert_eq!(snapshot_checkpoints(&engine, &session.id).len(), before);
    assert!(boot.gated_checkpoints().is_empty());
    assert!(!tap.frames().iter().any(|frame| frame["type"] == "checkpoint"), "오류일 때 이벤트를 내지 않는다");
    // 40자리 16진수가 아닌 sha는 목록에 두되 게이트 기록에는 적지 않는다(저장 파일을 읽는 쪽이 어차피 버린다)
    record_checkpoint(&boot, &shared, &session.id, "run-x", &new_checkpoint("HEAD0000", &[]), &gated).unwrap().unwrap().await.unwrap();
    assert_eq!(snapshot_checkpoints(&engine, &session.id).len(), before + 1);
    assert!(boot.gated_checkpoints().is_empty());
    assert!(world.stored(&session.id).get("gatedCheckpoints").is_none());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 마지막_게이트_검사는_받은_것만_기억하고_이어_받으면_바꾼다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let (boot, _) = engine.app.live_session(&session.id).unwrap();
    assert!(boot.last_gate_checks().is_none());
    let first = vec![js(&json!({"name": "run", "ok": true}))];
    boot.note_last_gate_checks(first.clone());
    assert_eq!(boot.last_gate_checks(), Some(first));
    let second = vec![js(&json!({"name": "test", "ok": true})), js(&json!({"name": "review", "ok": true}))];
    boot.note_last_gate_checks(second.clone());
    assert_eq!(boot.last_gate_checks(), Some(second));
    stop(&engine, &session.id).await;
}

// ── 가짜 호스트: 저장 중 실행 ──

mod saving {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    use jangseung_guard::js_json::JsValue;
    use jangseung_server::engine::terminal_core::BoxFut;
    use jangseung_server::engine::terminal_run::{begin_terminal_run, ActiveRun, BeginOptions, Begun, EligibilityFacts, RunEffects, RunHost, RunSlot};
    use jangseung_session::claim::Phase;
    use jangseung_session::outcome::FinishedStatus;
    use jangseung_session::status::{SessionState, SessionStatus};
    use jangseung_session::terminal::CloseKind;

    pub struct Host {
        pub state: SessionState,
        pub runs: RunSlot,
        next: AtomicU64,
    }

    impl Host {
        pub fn new() -> Arc<Self> {
            Arc::new(Host { state: SessionState::new(SessionStatus::Idle).unwrap(), runs: RunSlot::default(), next: AtomicU64::new(1) })
        }
    }

    impl RunHost for Host {
        fn state(&self) -> &SessionState {
            &self.state
        }
        fn runs(&self) -> &RunSlot {
            &self.runs
        }
        fn eligibility(&self) -> EligibilityFacts {
            EligibilityFacts { host_mode: true, backend: "claude-code".to_owned(), workspace_local: false, scope_bound: false }
        }
        fn still_current(&self) -> bool {
            true
        }
        fn new_run_id(&self) -> Result<String, String> {
            Ok(format!("run{}", self.next.fetch_add(1, Ordering::SeqCst)))
        }
        fn env_var(&self, _name: &str) -> Option<String> {
            None
        }
        fn now_ms(&self) -> u64 {
            1_000
        }
        fn iso_now(&self) -> String {
            "2026-12-10T00:00:00.000Z".to_owned()
        }
        fn owner(&self) -> Option<String> {
            Some("local".to_owned())
        }
        fn tokens(&self) -> Option<JsValue> {
            None
        }
        fn run_backend(&self) -> String {
            "claude-code".to_owned()
        }
        fn allow_check_changes_next(&self) -> bool {
            false
        }
        fn clear_allow_check_changes_next(&self) {}
        fn emit(&self, _event: &JsValue) {}
        fn mirror_busy(&self) {}
        fn start_stall_watch(&self, _stall_ms: u64) {}
        fn watch_cancel(&self, _run: &Arc<ActiveRun>) {}
    }

    pub struct Effects;

    impl RunEffects for Effects {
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

    pub async fn open(host: &Arc<Host>) -> Arc<ActiveRun> {
        // 수명 코어가 `ready`가 아니면 열지 않는다: 열린 세션으로 만든다
        match begin_terminal_run(host.as_ref(), &Effects, "요청", BeginOptions { from_prompt: true, read_only: Some(false) }).await.expect("열기") {
            Begun::Opened(run) => run,
            Begun::Busy(why) => panic!("열리지 않았습니다: {why}"),
        }
    }

    pub fn save_phase(host: &Host, run: &ActiveRun, phase: Phase) -> bool {
        host.state.set_phase(run.ticket, phase)
    }

    pub fn close(host: &Host, run: &ActiveRun) -> bool {
        host.state.begin_terminal_close(run.ticket, CloseKind::Settle(FinishedStatus::Done)).is_some()
    }
}

fn ready_host() -> Arc<saving::Host> {
    let host = saving::Host::new();
    let jangseung_session::status::BootRequest::Start { generation, .. } = host.state.request_boot() else { panic!("켜기를 시작해야 합니다") };
    host.state.boot_finished(generation, jangseung_session::status::BootOutcome::Ready);
    host
}

#[tokio::test]
async fn 저장_중_실행은_단계가_저장_중이고_닫기를_시작하지_않았을_때만_돌려준다() {
    use jangseung_session::claim::Phase;
    let host = ready_host();
    assert!(host.runs.saving_run(&host.state).is_none(), "실행이 없다");
    let run = saving::open(&host).await;
    // 진행 중: 열린 실행이지 저장 중 실행이 아니다
    assert!(host.runs.open_run(&host.state).is_some());
    assert!(host.runs.saving_run(&host.state).is_none());
    // 저장 중: 슬롯에는 그대로 있으나(`current`) 열린 실행이 아니고 저장 중 실행이다
    assert!(saving::save_phase(&host, &run, Phase::Saving));
    assert!(host.runs.current().is_some(), "D2: 실행을 슬롯에서 떼지 않는다");
    assert!(host.runs.open_run(&host.state).is_none());
    let saving = host.runs.saving_run(&host.state).expect("저장 중 실행");
    assert!(Arc::ptr_eq(&saving, &run));
    // 저장이 실패해 다시 열면 저장 중 실행이 아니다
    assert!(saving::save_phase(&host, &run, Phase::Running));
    assert!(host.runs.saving_run(&host.state).is_none());
    assert!(host.runs.open_run(&host.state).is_some());
}

#[tokio::test]
async fn 저장_중에_닫기가_시작되면_저장_중_실행이_아니고_닫기_뒤에_저장_중으로_바꿔도_아니다() {
    use jangseung_session::claim::Phase;
    // 저장 중에 닫기가 시작됐다
    let host = ready_host();
    let run = saving::open(&host).await;
    assert!(saving::save_phase(&host, &run, Phase::Saving));
    assert!(host.runs.saving_run(&host.state).is_some());
    assert!(saving::close(&host, &run));
    assert!(host.runs.saving_run(&host.state).is_none(), "닫기를 시작한 실행의 위반은 받지 않는다");
    assert!(host.runs.current().is_some(), "닫기가 아직 점유를 풀지 않았다: 슬롯에는 남아 있다");
    // 닫기를 시작한 뒤 저장 중으로 넘어가도(단계 전이는 막지 않는다) 저장 중 실행이 아니다
    let host = ready_host();
    let run = saving::open(&host).await;
    assert!(saving::close(&host, &run));
    assert!(saving::save_phase(&host, &run, Phase::Saving));
    assert!(host.runs.saving_run(&host.state).is_none());
    // 취소 중에서 저장 중으로 넘어간 실행은 저장 중 실행이다(취소 판정은 부르는 쪽 몫이다: 닫기를 시작하지 않았다)
    let host = ready_host();
    let run = saving::open(&host).await;
    assert!(saving::save_phase(&host, &run, Phase::Cancelling));
    assert!(host.runs.saving_run(&host.state).is_none());
    assert!(saving::save_phase(&host, &run, Phase::Saving));
    assert!(host.runs.saving_run(&host.state).is_some());
}

#[tokio::test]
async fn 점유가_풀리거나_다른_실행으로_바뀌면_앞_실행은_저장_중_실행이_아니다() {
    use jangseung_session::claim::Phase;
    let host = ready_host();
    let first = saving::open(&host).await;
    assert!(saving::save_phase(&host, &first, Phase::Saving));
    assert!(saving::close(&host, &first));
    assert!(host.state.release(first.ticket));
    assert!(host.runs.clear_if(first.ticket));
    assert!(host.runs.saving_run(&host.state).is_none());
    // 새 실행이 저장 중이 되면 새 실행만 돌려준다
    let second = saving::open(&host).await;
    assert!(host.runs.saving_run(&host.state).is_none());
    assert!(saving::save_phase(&host, &second, Phase::Saving));
    let found = host.runs.saving_run(&host.state).expect("둘째");
    assert!(Arc::ptr_eq(&found, &second));
    assert!(!Arc::ptr_eq(&found, &first));
}

#[tokio::test]
async fn 닫기와_저장_중_확인이_진짜_동시에_겹쳐도_닫기가_시작된_뒤에는_저장_중_실행을_돌려주지_않는다() {
    use jangseung_session::claim::Phase;
    for _ in 0..200 {
        let host = ready_host();
        let run = saving::open(&host).await;
        assert!(saving::save_phase(&host, &run, Phase::Saving));
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = {
            let (host, closed) = (host.clone(), closed.clone());
            std::thread::spawn(move || {
                let mut seen_after_close = 0;
                for _ in 0..2_000 {
                    // 닫기가 끝났다고 알린 뒤에 읽기를 시작했는데 돌려주면 틀린 것이다
                    let started_after = closed.load(std::sync::atomic::Ordering::SeqCst);
                    if host.runs.saving_run(&host.state).is_some() && started_after {
                        seen_after_close += 1;
                    }
                }
                seen_after_close
            })
        };
        assert!(saving::close(&host, &run));
        closed.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(reader.join().unwrap(), 0);
        assert!(host.runs.saving_run(&host.state).is_none());
    }
}

// ── 진짜 세션: 커밋 입력 조립(H6d-2a, ADR-322). 세션이 쥔 값(Git 기억·스냅샷·작업 복사본)을 읽어 커밋을 부른다 ──

fn commit_facts() -> jangseung_server::engine::checkpoint_commit::CommitFacts {
    jangseung_server::engine::checkpoint_commit::CommitFacts { checks_json: "[]".to_owned(), summary: "고쳤습니다".to_owned(), passed_stages: vec!["implement".to_owned()], ..Default::default() }
}

async fn session_tracked(world: &World, id: &str, files: &[&str]) -> std::collections::BTreeMap<String, String> {
    let boot_repo = jangseung_server::engine::terminal_verification::session_repo(world.work_dir(id).to_str().unwrap(), &jangseung_io::checkpoint_clone::Author::default_author());
    let mut repo = boot_repo;
    let list: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
    jangseung_io::checkpoint_pending::staged_fingerprints(&mut repo, &list).await.unwrap()
}

#[tokio::test]
async fn 세션이_쥔_git_기억과_스냅샷으로_커밋하고_세션_상태는_바꾸지_않는다() {
    use jangseung_server::engine::checkpoint_commit::{commit_session_checkpoint, CommitOutcome};
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).unwrap();
    let first = first_checkpoint_sha(&engine, &session.id);
    let memory = boot.git_memory().expect("시험의 전제: 세션을 만들 때 Git을 기억한다");
    assert_eq!(memory.last_checkpoint, first, "시험의 전제: 두 기억이 같다");
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked = session_tracked(&world, &session.id, &["note.txt"]).await;
    let outcome = commit_session_checkpoint(&boot, &shared, &session.id, "메모를 남겨 줘", false, &commit_facts(), &|| tracked.clone(), None).await.unwrap();
    let CommitOutcome::Committed { sha, subject, .. } = outcome else { panic!("체크포인트가 남아야 합니다") };
    assert_ne!(sha, first);
    assert!(!subject.starts_with("요청:"), "세션의 프로젝트 값(conventionalCommits 기본 켬)을 읽어 제목을 만든다: {subject}");
    // 이 조각은 세션 상태(스냅샷·Git 기억·게이트 기록)를 바꾸지 않는다: 그것은 d-2b가 한 효과 호출로 한다
    assert_eq!(first_checkpoint_sha(&engine, &session.id), first);
    assert_eq!(boot.git_memory().unwrap().last_checkpoint, first);
    assert!(boot.gated_checkpoints().is_empty());
    stop(&engine, &session.id).await;
}

/// 서버 환경(`JANGSEUNG_GIT_AUTHOR_*`)의 작성자로 만든 세션의 체크포인트도 "우리 것"이라 통과 기록(트레일러)을 읽는다(#1815).
/// 전에는 다시 열 때 기본 작성자(`checkpoints@b-studio.local`)와 비교해, 이 세션의 체크포인트에서 `passedStages`가 사라졌다
#[tokio::test]
async fn 서버_환경의_작성자로_만든_체크포인트도_통과_기록을_읽는다() {
    use jangseung_server::engine::checkpoint_commit::{commit_session_checkpoint, CommitOutcome};
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).unwrap();
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked = session_tracked(&world, &session.id, &["note.txt"]).await;
    let outcome = commit_session_checkpoint(&boot, &shared, &session.id, "메모를 남겨 줘", false, &commit_facts(), &|| tracked.clone(), None).await.unwrap();
    let CommitOutcome::Committed { checkpoint, sha, .. } = outcome else { panic!("체크포인트가 남아야 합니다") };
    let email = std::process::Command::new("git").arg("-C").arg(world.work_dir(&session.id)).args(["log", "-1", "--format=%ae", &sha]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&email.stdout).trim(), "b-studio@example.invalid", "시험의 전제: 서버 환경의 작성자로 커밋한다");
    assert_eq!(checkpoint["passedStages"], serde_json::json!(["implement"]), "통과 기록이 남아야 합니다: {checkpoint}");
    // 다른 작성자의 커밋(에이전트가 직접 만든 커밋)의 트레일러는 여전히 믿지 않는다
    let dir = world.work_dir(&session.id);
    std::fs::write(dir.join("other.txt"), "x\n").unwrap();
    let git = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
    git(&["add", "other.txt"]);
    let made = git(&["-c", "user.name=agent", "-c", "user.email=agent@example.invalid", "commit", "-q", "-m", "직접 만든 커밋\n\nWorkflow-Passed: implement"]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let head = jangseung_io::checkpoint_remote::run("checkpoint", &serde_json::json!({ "root": dir.to_str().unwrap(), "gitBin": "git", "ref": "HEAD", "authorEmail": "b-studio@example.invalid" }).to_string(), None).await;
    assert!(head.contains("직접 만든 커밋") && !head.contains("passedStages"), "다른 작성자의 트레일러를 믿으면 안 됩니다: {head}");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 세션의_git_기억이_스냅샷과_다르면_커밋하지_않는다() {
    use jangseung_server::engine::checkpoint_commit::{commit_session_checkpoint, CommitFailure, OtherFailure};
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).unwrap();
    let first = first_checkpoint_sha(&engine, &session.id);
    let before = std::process::Command::new("git").arg("-C").arg(world.work_dir(&session.id)).args(["rev-parse", "HEAD"]).output().unwrap();
    // 기억만 다른 곳을 가리키게 한다(스냅샷은 그대로)
    let other = "2".repeat(40);
    boot.remember_git(&shared, &session.id, Some(&other), Some("main"), Some(&other));
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked = session_tracked(&world, &session.id, &["note.txt"]).await;
    let error = commit_session_checkpoint(&boot, &shared, &session.id, "메모를 남겨 줘", false, &commit_facts(), &|| tracked.clone(), None).await.unwrap_err();
    assert_eq!(error.failure, CommitFailure::Other(OtherFailure::MemoryDisagrees { memory: other, snapshot: first }));
    let after = std::process::Command::new("git").arg("-C").arg(world.work_dir(&session.id)).args(["rev-parse", "HEAD"]).output().unwrap();
    assert_eq!(before.stdout, after.stdout, "커밋하지 않았다");
    stop(&engine, &session.id).await;
}

// ── 진짜 세션 + 진짜 git: 저장 본체(H6d-2b, ADR-324). 커밋 뒤 순서와 실패 갈래 ──

mod save_body {
    use std::collections::BTreeMap;
    use jangseung_guard::js_json::JsValue;
    use jangseung_server::engine::boot_run::LiveBoot;
    use jangseung_server::engine::checkpoint_commit::{CommitError, CommitOutcome};
    use jangseung_server::engine::checkpoint_save::{save_checkpoint, EngineSaveEffects, SaveEffects, SaveRequest, SaveResult};
    use jangseung_server::engine::close_revert::HeadState;
    use jangseung_server::engine::serve::Shared;
    use jangseung_server::engine::terminal_core::BoxFut;
    use jangseung_session::git_realign::Memory;
    use serde_json::Value;

    use super::*;

    pub struct Ctx {
        pub boot: Arc<LiveBoot>,
        pub shared: Shared,
        pub id: String,
        pub ticket: u64,
        pub reconciles: Arc<AtomicUsize>,
        pub violation: Arc<Mutex<Option<String>>>,
    }

    pub fn ctx(engine: &Engine, id: &str) -> Ctx {
        let (boot, shared) = engine.app.live_session(id).unwrap();
        let ticket = engine.app.begin_terminal_run_for_test(id, "run-1").unwrap();
        // 게이트가 끝나 저장 단계로 넘어간 실행이다
        assert!(engine.app.set_terminal_phase_for_test(id, ticket, jangseung_session::claim::Phase::Saving));
        Ctx { boot, shared, id: id.to_owned(), ticket, reconciles: Arc::new(AtomicUsize::new(0)), violation: Arc::new(Mutex::new(None)) }
    }

    pub fn effects(ctx: &Ctx, engine: &Engine, reconciled: Reconciled) -> EngineSaveEffects {
        let counter = ctx.reconciles.clone();
        let violation = ctx.violation.clone();
        EngineSaveEffects::with_parts(
            ctx.boot.clone(),
            ctx.shared.clone(),
            &ctx.id,
            ctx.ticket,
            Arc::new(move || violation.lock().unwrap().clone()),
            Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                let reconciled = reconciled.clone();
                Box::pin(async move { reconciled })
            }),
            engine.app.merge_preview_wire(),
        )
    }

    pub fn ok_reconcile() -> Reconciled {
        Reconciled { failed: false, summary: String::new() }
    }

    pub async fn tracked(ctx: &Ctx, world: &World, files: &[&str]) -> BTreeMap<String, String> {
        let mut repo = jangseung_server::engine::terminal_verification::session_repo(world.work_dir(&ctx.id).to_str().unwrap(), &jangseung_io::checkpoint_clone::Author::default_author());
        repo.hook = Some(ctx.boot.checkpoint_hook(None));
        let list: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
        jangseung_io::checkpoint_pending::staged_fingerprints(&mut repo, &list).await.unwrap()
    }

    pub async fn save(effects: &dyn SaveEffects, tracked: &BTreeMap<String, String>) -> SaveResult {
        save_with(effects, &|| tracked.clone()).await
    }

    /// `save`와 같되 게이트가 본 지문을 주는 함수(`provide`)를 갈아 끼운다. 커밋 안에서 시크릿 찾기를 만들기 **전에** 불린다(#1879의 시험이 선언을 바꾸는 자리)
    pub async fn save_with(effects: &dyn SaveEffects, provide: &(dyn Fn() -> BTreeMap<String, String> + Sync)) -> SaveResult {
        let facts = commit_facts();
        let request = SaveRequest { run_id: "run-1", request: "메모를 남겨 줘", request_is_answer: false, facts: &facts, tracked: provide, on_committed: None, gate_checks: Some(vec![js_json::object(vec![("name", Some(JsValue::str("run")))])]) };
        save_checkpoint(effects, &request).await
    }

    pub fn head(world: &World, id: &str) -> String {
        let out = std::process::Command::new("git").arg("-C").arg(world.work_dir(id)).args(["rev-parse", "HEAD"]).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    pub fn commits(world: &World, id: &str) -> usize {
        let out = std::process::Command::new("git").arg("-C").arg(world.work_dir(id)).args(["rev-list", "--count", "HEAD"]).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().parse().unwrap()
    }

    pub fn git_in(world: &World, id: &str, args: &[&str]) {
        let status = std::process::Command::new("git").arg("-C").arg(world.work_dir(id)).args(args).status().unwrap();
        assert!(status.success(), "{args:?}");
    }

    pub fn list_shas(engine: &Engine, id: &str) -> Vec<String> {
        snapshot_checkpoints(engine, id).iter().map(|item| item.prop("sha").and_then(JsValue::as_str).unwrap().to_owned()).collect()
    }

    /// 두 기억이 같은 순간만 보이는가를 읽는다: 스냅샷의 마지막 체크포인트와 Git 기억을 **표 잠금 안에서 함께** 읽는다
    pub fn memories(ctx: &Ctx) -> (String, String) {
        let table = ctx.shared.lock().unwrap();
        let snapshot = table.get(&ctx.id).unwrap().snapshot();
        let listed = match snapshot.prop("checkpoints") {
            Some(JsValue::Arr(list)) => list.first().and_then(|item| item.prop("sha")).and_then(JsValue::as_str).unwrap_or("").to_owned(),
            _ => String::new(),
        };
        (listed, ctx.boot.git_memory().map(|memory| memory.last_checkpoint).unwrap_or_default())
    }

    /// 실패 주입: 진짜 효과를 감싸 일부 호출만 일부러 실패시킨다
    pub struct Faulty {
        pub inner: EngineSaveEffects,
        /// 처음 몇 번의 `record_checkpoint`를 실패시키는가
        pub fail_records: AtomicUsize,
        pub head_state_fails: bool,
        pub records_seen: AtomicUsize,
        /// 병합 미리보기를 부른 순간의 (부른 sha, 그때 스냅샷의 맨 앞 체크포인트)
        pub previews: Mutex<Vec<(String, Option<String>)>>,
        /// 이슈 동기화 자리를 부른 횟수
        pub syncs: AtomicUsize,
    }

    impl Faulty {
        pub fn new(inner: EngineSaveEffects, fail_records: usize, head_state_fails: bool) -> Self {
            Faulty { inner, fail_records: AtomicUsize::new(fail_records), head_state_fails, records_seen: AtomicUsize::new(0), previews: Mutex::new(Vec::new()), syncs: AtomicUsize::new(0) }
        }
    }

    impl SaveEffects for Faulty {
        fn commit<'a>(&'a self, request: &'a SaveRequest<'a>) -> BoxFut<'a, Result<CommitOutcome, CommitError>> {
            self.inner.commit(request)
        }
        fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>> {
            if self.head_state_fails {
                return Box::pin(async { Err("HEAD를 읽지 못함".to_owned()) });
            }
            self.inner.head_state()
        }
        fn latest_checkpoint(&self) -> BoxFut<'_, Result<Option<Value>, String>> {
            self.inner.latest_checkpoint()
        }
        fn snapshot_head(&self) -> Result<Option<String>, String> {
            self.inner.snapshot_head()
        }
        fn record_checkpoint<'a>(&'a self, run_id: &'a str, checkpoint: &'a Value, trailers: &'a [String], memory: Option<Memory>) -> BoxFut<'a, Result<(), String>> {
            self.records_seen.fetch_add(1, Ordering::SeqCst);
            let remaining = self.fail_records.load(Ordering::SeqCst);
            if remaining > 0 {
                self.fail_records.store(remaining - 1, Ordering::SeqCst);
                return Box::pin(async { Err("일부러 실패".to_owned()) });
            }
            self.inner.record_checkpoint(run_id, checkpoint, trailers, memory)
        }
        fn ignored_changed_since<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<Vec<String>, String>> {
            self.inner.ignored_changed_since(sha)
        }
        fn notice(&self, text: &str) {
            self.inner.notice(text)
        }
        fn reload_project(&self) -> BoxFut<'_, bool> {
            self.inner.reload_project()
        }
        fn screen_project(&self) -> Result<(), Vec<String>> {
            self.inner.screen_project()
        }
        fn schedule_change_size(&self, sha: &str) {
            self.inner.schedule_change_size(sha)
        }
        fn schedule_merge_preview(&self, sha: &str) {
            self.previews.lock().unwrap().push((sha.to_owned(), self.inner.snapshot_head().unwrap()));
            self.inner.schedule_merge_preview(sha)
        }
        fn schedule_issue_sync(&self) {
            self.syncs.fetch_add(1, Ordering::SeqCst);
            self.inner.schedule_issue_sync()
        }
        fn note_gate_checks(&self, checks: Vec<JsValue>) {
            self.inner.note_gate_checks(checks)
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

#[tokio::test]
async fn 저장을_두_번_연달아_해도_두_기억이_같아_두_번째가_기억_불일치로_거절되지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let first = first_checkpoint_sha(&engine, &session.id);
    let tap = EventTap::open(&engine, &session.id).await;

    std::fs::write(world.work_dir(&session.id).join("note.txt"), "첫째\n").unwrap();
    let tracked_a = tracked(&ctx, &world, &["note.txt"]).await;
    let SaveResult::Passed(passed) = save(&effects, &tracked_a).await else { panic!("첫 저장이 통과해야 합니다") };
    let sha_a = passed.checkpoint.as_ref().unwrap()["sha"].as_str().unwrap().to_owned();
    assert_eq!(sha_a, head(&world, &session.id));
    // 저장이 끝난 직후: 스냅샷·Git 기억·게이트 기록이 모두 새 체크포인트다
    assert_eq!(memories(&ctx), (sha_a.clone(), sha_a.clone()));
    assert_eq!(ctx.boot.gated_checkpoints(), [sha_a.clone()]);
    assert_eq!(list_shas(&engine, &session.id), [sha_a.clone(), first.clone()]);
    assert_eq!(ctx.boot.last_gate_checks().map(|checks| checks.len()), Some(1));
    // 저장 파일에도 같은 값이 실렸다(영속 본문도 두 기억이 같다)
    let stored = world.stored(&session.id);
    assert_eq!(stored["snapshot"]["checkpoints"][0]["sha"], sha_a);
    assert_eq!(stored["git"]["lastCheckpoint"], sha_a);
    assert_eq!(stored["gatedCheckpoints"], serde_json::json!([sha_a]));
    wait_until("checkpoint 이벤트", || tap.frames().iter().any(|frame| frame["type"] == "checkpoint" && frame["checkpoint"]["sha"] == sha_a)).await;

    // 두 번째 저장: 기억이 같아 거절되지 않는다
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "둘째\n").unwrap();
    let tracked_b = tracked(&ctx, &world, &["note.txt"]).await;
    let result = save(&effects, &tracked_b).await;
    let SaveResult::Passed(passed) = result else { panic!("두 번째 저장이 기억 불일치 등으로 실패했습니다: {result:?}") };
    let sha_b = passed.checkpoint.unwrap()["sha"].as_str().unwrap().to_owned();
    assert_ne!(sha_a, sha_b);
    assert_eq!(memories(&ctx), (sha_b.clone(), sha_b.clone()));
    assert_eq!(list_shas(&engine, &session.id), [sha_b.clone(), sha_a.clone(), first]);
    assert_eq!(ctx.boot.gated_checkpoints(), [sha_a, sha_b]);
    let outcomes = effects.join_background().await;
    assert_eq!(outcomes.len(), 2, "변경 크기를 체크포인트마다 띄웠다");
    assert!(outcomes.iter().all(|outcome| matches!(outcome, Some(jangseung_server::engine::change_size_run::Outcome::Stored { .. }))), "{outcomes:?}");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 다른_스레드가_잠금_안에서_읽으면_두_기억이_다른_순간은_한_번도_보이지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    // 읽는 쪽은 저장 입력을 읽는 함수(`read_heads`) 그대로다. 잠깐도 쉬지 않고 돌려 사이를 파고든다
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let (boot, shared, id) = (ctx.boot.clone(), ctx.shared.clone(), ctx.id.clone());
            let (flag, seen, reads) = (stop_flag.clone(), seen.clone(), reads.clone());
            std::thread::spawn(move || {
                while !flag.load(Ordering::SeqCst) {
                    let (listed, memory) = jangseung_server::engine::checkpoint_commit::read_heads(&boot, &shared, &id).ok().unwrap();
                    if Some(listed) != memory.map(|memory| memory.last_checkpoint) {
                        seen.fetch_add(1, Ordering::SeqCst);
                    }
                    reads.fetch_add(1, Ordering::SeqCst);
                    std::thread::yield_now();
                }
            })
        })
        .collect();
    let mut persists = Vec::new();
    for round in 1..=400u32 {
        let sha = format!("{round:040x}");
        let checkpoint = serde_json::json!({"sha": sha, "shortSha": &sha[..8], "message": "요청: 시험", "at": "2026-12-10T00:00:00.000Z", "files": ["a"]});
        let memory = jangseung_session::git_realign::Memory { branch: "main".to_owned(), last_checkpoint: sha.clone() };
        persists.extend(jangseung_server::engine::checkpoint_state::record_checkpoint_with_memory(&ctx.boot, &ctx.shared, &ctx.id, "run-1", &checkpoint, &[], Some(memory)).unwrap());
    }
    stop_flag.store(true, Ordering::SeqCst);
    for reader in readers {
        reader.join().unwrap();
    }
    for persist in persists {
        persist.await.unwrap();
    }
    assert!(reads.load(Ordering::SeqCst) > 100, "읽는 쪽이 충분히 돌았다: {}", reads.load(Ordering::SeqCst));
    assert_eq!(seen.load(Ordering::SeqCst), 0, "두 기억이 다른 순간이 밖에 보였다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 기억할_sha가_기록하는_체크포인트와_다르면_거절하고_아무것도_바꾸지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let before = (list_shas(&engine, &session.id), ctx.boot.git_memory());
    let sha = "a".repeat(40);
    let checkpoint = serde_json::json!({"sha": sha, "shortSha": "aaaaaaaa", "files": []});
    let memory = jangseung_session::git_realign::Memory { branch: "main".to_owned(), last_checkpoint: "b".repeat(40) };
    assert!(jangseung_server::engine::checkpoint_state::record_checkpoint_with_memory(&ctx.boot, &ctx.shared, &ctx.id, "run-1", &checkpoint, &["Workflow-Passed: run".to_owned()], Some(memory)).is_err());
    assert_eq!((list_shas(&engine, &session.id), ctx.boot.git_memory()), before);
    assert!(ctx.boot.gated_checkpoints().is_empty());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 커밋이_실패하면_목록_게이트_기록_git_기억_이벤트가_모두_그대로다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let before = (list_shas(&engine, &session.id), ctx.boot.git_memory(), head(&world, &session.id), commits(&world, &session.id));
    // 기억한 Git을 스냅샷과 어긋나게 해 d-2a의 확인이 커밋을 거절하게 한다
    let other = "2".repeat(40);
    ctx.boot.remember_git(&ctx.shared, &ctx.id, Some(&other), Some("main"), Some(&other));
    let tap = EventTap::open(&engine, &session.id).await;
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    let result = save(&effects, &tracked).await;
    let SaveResult::Failed(failed) = result else { panic!("{result:?}") };
    assert!(failed.committed_sha.is_none());
    assert_eq!(list_shas(&engine, &session.id), before.0);
    assert_eq!(ctx.boot.git_memory().unwrap().last_checkpoint, other, "기억은 시험이 바꾼 그대로다(저장이 건드리지 않았다)");
    assert!(ctx.boot.gated_checkpoints().is_empty());
    assert_eq!((head(&world, &session.id), commits(&world, &session.id)), (before.2, before.3));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!tap.frames().iter().any(|frame| frame["type"] == "checkpoint"), "체크포인트 이벤트가 나갔다");
    assert!(ctx.boot.last_gate_checks().is_none());
    assert!(effects.join_background().await.is_empty(), "변경 크기를 세지 않았다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 게이트가_도는_사이_head가_움직였으면_되붙이고_되돌리기_효과를_부르고_상태는_그대로다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, Reconciled { failed: true, summary: "되돌려 실패로 닫았습니다".to_owned() });
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    // 에이전트가 직접 커밋해 HEAD가 기억한 곳에서 움직였다
    git_in(&world, &session.id, &["-c", "user.name=a", "-c", "user.email=a@example.invalid", "commit", "-q", "--allow-empty", "-m", "끼어든 커밋"]);
    let moved = head(&world, &session.id);
    let before = (list_shas(&engine, &session.id), ctx.boot.git_memory());
    assert_eq!(engine.app.terminal_run_flags_for_test(&session.id, ctx.ticket), Some(((false, true, false), Some(jangseung_session::claim::Phase::Saving))), "시험의 전제: 저장 중이다");
    let result = save(&effects, &tracked).await;
    assert_eq!(result, SaveResult::Closed { summary: "되돌려 실패로 닫았습니다".to_owned() });
    assert_eq!(ctx.reconciles.load(Ordering::SeqCst), 1);
    assert_eq!(engine.app.terminal_run_flags_for_test(&session.id, ctx.ticket), Some(((true, false, false), Some(jangseung_session::claim::Phase::Running))), "되붙였다(진행)");
    assert_eq!((list_shas(&engine, &session.id), ctx.boot.git_memory()), before);
    assert_eq!(head(&world, &session.id), moved, "끼어든 커밋 위에 체크포인트를 쌓지 않았다");
    assert!(ctx.boot.gated_checkpoints().is_empty());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 되돌리기가_닫지_않았으면_오류를_다시_던지고_남은_체크포인트는_없다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    git_in(&world, &session.id, &["-c", "user.name=a", "-c", "user.email=a@example.invalid", "commit", "-q", "--allow-empty", "-m", "끼어든 커밋"]);
    let result = save(&effects, &tracked).await;
    let SaveResult::Failed(failed) = result else { panic!("{result:?}") };
    assert_eq!(failed.landed, jangseung_session::terminal::turn_end_rest::Landed::No);
    assert!(failed.committed_sha.is_none());
    assert_eq!(ctx.reconciles.load(Ordering::SeqCst), 1);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 통과시킨_뒤_내용이_바뀌었으면_되붙이고_돌려보낸다_체크포인트는_없고_되돌리기도_없다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "검증한 내용\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "검증 뒤에 바뀐 내용\n").unwrap();
    let before = (list_shas(&engine, &session.id), ctx.boot.git_memory(), head(&world, &session.id));
    let result = save(&effects, &tracked).await;
    assert_eq!(result, SaveResult::Moved { files: vec!["note.txt".to_owned()] });
    assert_eq!(ctx.reconciles.load(Ordering::SeqCst), 0, "내용이 바뀐 것은 되돌리지 않는다(작업 복사본 그대로)");
    assert_eq!(engine.app.terminal_run_flags_for_test(&session.id, ctx.ticket), Some(((true, false, false), Some(jangseung_session::claim::Phase::Running))));
    assert_eq!((list_shas(&engine, &session.id), ctx.boot.git_memory(), head(&world, &session.id)), before);
    assert_eq!(std::fs::read_to_string(world.work_dir(&session.id).join("note.txt")).unwrap(), "검증 뒤에 바뀐 내용\n");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 닫기를_시작한_실행은_되붙이지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    // 닫기가 먼저 시작됐다(예: 세션 중지가 닫았다)
    assert!(engine.app.close_terminal_run_for_test(&session.id, ctx.ticket));
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "검증한 내용\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "바뀐 내용\n").unwrap();
    let result = save(&effects, &tracked).await;
    assert!(matches!(result, SaveResult::Moved { .. }), "{result:?}");
    let flags = engine.app.terminal_run_flags_for_test(&session.id, ctx.ticket).unwrap();
    assert_eq!(flags, ((false, false, true), Some(jangseung_session::claim::Phase::Saving)), "닫은 실행은 진행으로 돌아오지 않는다: ((열림, 저장 중, 닫힘), 단계)");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 커밋은_올랐는데_목록_기록이_한_번_실패하면_git으로_확인해_목록과_기억을_맞추고_통과로_접지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let faulty = Faulty::new(effects(&ctx, &engine, ok_reconcile()), 1, false);
    let first = first_checkpoint_sha(&engine, &session.id);
    let tap = EventTap::open(&engine, &session.id).await;
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    let result = save(&faulty, &tracked).await;
    let SaveResult::Failed(failed) = result else { panic!("통과로 접혔습니다: {result:?}") };
    let landed_sha = head(&world, &session.id);
    assert_ne!(landed_sha, first, "커밋은 올랐다");
    assert_eq!(failed.committed_sha.as_deref(), Some(landed_sha.as_str()));
    assert_eq!(failed.landed, jangseung_session::terminal::turn_end_rest::Landed::Yes);
    assert_eq!(failed.landed_checkpoint.unwrap()["sha"], landed_sha);
    // 목록과 기억이 HEAD로 맞았다
    assert_eq!(memories(&ctx), (landed_sha.clone(), landed_sha.clone()));
    assert_eq!(list_shas(&engine, &session.id), [landed_sha.clone(), first]);
    wait_until("맞춘 체크포인트의 이벤트", || tap.frames().iter().filter(|frame| frame["type"] == "checkpoint" && frame["checkpoint"]["sha"] == landed_sha).count() == 1).await;
    assert!(ctx.boot.gated_checkpoints().is_empty(), "맞춘 체크포인트는 게이트 기록에 적지 않는다(Node와 같다: 닫는 쪽)");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 커밋은_올랐는데_목록을_끝내_못_맞추면_모르는_것이고_목록은_옛것으로_남는다() {
    use save_body::*;
    use jangseung_session::terminal::turn_end_rest::Landed;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let faulty = Faulty::new(effects(&ctx, &engine, ok_reconcile()), 10, false);
    let first = first_checkpoint_sha(&engine, &session.id);
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    let result = save(&faulty, &tracked).await;
    let SaveResult::Failed(failed) = result else { panic!("{result:?}") };
    assert_eq!(failed.landed, Landed::Unknown, "남았다고 보지 않는다");
    assert!(failed.committed_sha.is_some());
    assert_eq!(list_shas(&engine, &session.id), [first.clone()], "기록이 실패했으니 목록은 그대로다(반쯤 적지 않는다)");
    assert_eq!(ctx.boot.git_memory().unwrap().last_checkpoint, first);
    assert!(ctx.boot.gated_checkpoints().is_empty());
    assert!(ctx.boot.last_gate_checks().is_none(), "통과가 아니므로 게이트 검사를 기억하지 않는다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn git_기억을_정하지_못하면_목록은_적고_통과가_아니며_다음_저장은_기억_불일치로_거절된다() {
    use save_body::*;
    use jangseung_server::engine::checkpoint_commit::{CommitFailure, OtherFailure};
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let faulty = Faulty::new(effects(&ctx, &engine, ok_reconcile()), 0, true);
    let first = first_checkpoint_sha(&engine, &session.id);
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "첫째\n").unwrap();
    let tracked_a = tracked(&ctx, &world, &["note.txt"]).await;
    let result = save(&faulty, &tracked_a).await;
    let SaveResult::Failed(failed) = result else { panic!("통과로 접혔습니다: {result:?}") };
    let landed_sha = head(&world, &session.id);
    assert_eq!(failed.committed_sha.as_deref(), Some(landed_sha.as_str()));
    // 목록은 적었고 기억은 옛것이다. 이 어긋남이 다음 저장에서 닫힌다
    assert_eq!(memories(&ctx), (landed_sha.clone(), first.clone()));
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "둘째\n").unwrap();
    let tracked_b = tracked(&ctx, &world, &["note.txt"]).await;
    let real = effects(&ctx, &engine, ok_reconcile());
    let result = save(&real, &tracked_b).await;
    let SaveResult::Failed(failed) = result else { panic!("{result:?}") };
    assert_eq!(failed.commit_error.unwrap().failure, CommitFailure::Other(OtherFailure::MemoryDisagrees { memory: first, snapshot: landed_sha.clone() }));
    assert_eq!(head(&world, &session.id), landed_sha, "두 번째는 커밋하지 않았다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 올라간_커밋을_알려_주고_뒤_단계가_던진_경우를_진짜_git으로_맞춘다() {
    use save_body::*;
    use jangseung_server::engine::checkpoint_commit::{commit_session_checkpoint, CommitOutcome};
    use jangseung_session::terminal::turn_end_rest::Landed;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked_files = tracked(&ctx, &world, &["note.txt"]).await;
    // 커밋만 하고(목록·기억은 그대로) 알림으로 받은 sha를 쥔다: 뒤 단계가 던지기 전의 상태다
    let seen = Arc::new(Mutex::new(None::<String>));
    let sink = seen.clone();
    let on_committed: jangseung_server::engine::checkpoint_hooks::OnCommitted = Arc::new(move |sha: &str| {
        *sink.lock().unwrap() = Some(sha.to_owned());
        Ok(())
    });
    let facts = commit_facts();
    let outcome = commit_session_checkpoint(&ctx.boot, &ctx.shared, &ctx.id, "메모", false, &facts, &|| tracked_files.clone(), Some(on_committed)).await.unwrap();
    let CommitOutcome::Committed { sha, .. } = outcome else { panic!() };
    assert_eq!(seen.lock().unwrap().as_deref(), Some(sha.as_str()));
    // 다른 sha를 알려 주면 HEAD가 아니므로 없다(목록을 건드리지 않는다)
    let other = "3".repeat(40);
    assert_eq!(landed_checkpoint(&effects, "run-1", Some(&other)).await.state, Landed::No);
    assert_eq!(list_shas(&engine, &session.id).len(), 1, "남지 않은 것을 목록에 적지 않았다");
    // 알려 준 sha가 HEAD면 맞춘다
    let landed = landed_checkpoint(&effects, "run-1", Some(&sha)).await;
    assert_eq!(landed.state, Landed::Yes);
    assert_eq!(memories(&ctx), (sha.clone(), sha.clone()));
    // 다시 불러도 같다(이미 맞으면 또 적지 않는다)
    assert_eq!(landed_checkpoint(&effects, "run-1", Some(&sha)).await.state, Landed::Yes);
    assert_eq!(list_shas(&engine, &session.id).len(), 2);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn studio_yaml이_바뀐_저장은_체크포인트를_남기고_프로젝트를_다시_읽는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let old = ctx.boot.project();
    std::fs::write(world.work_dir(&session.id).join("studio.yaml"), RELOADED_YAML).unwrap();
    let tracked = tracked(&ctx, &world, &["studio.yaml"]).await;
    let SaveResult::Passed(passed) = save(&effects, &tracked).await else { panic!() };
    let checkpoint = passed.checkpoint.expect("세션의 studio.yaml은 추적하는 파일이라 체크포인트에 든다");
    assert_eq!(checkpoint["files"], serde_json::json!(["studio.yaml"]), "{checkpoint}");
    assert!(!Arc::ptr_eq(&old, &ctx.boot.project()), "다시 읽어 갈아 끼웠다(F3)");
    let name = ctx.boot.project().prop("spec").and_then(|spec| spec.prop("name")).and_then(JsValue::as_str).map(str::to_owned);
    assert_eq!(name.as_deref(), Some("renamed"));
    assert_eq!(memories(&ctx).0, memories(&ctx).1);
    stop(&engine, &session.id).await;
}

/// ADR-324 결정 8의 F3 거름 갈래(다시 읽은 값이 켜기 거름에 걸리면 값은 갈아 끼우고 알리고 다음 실행 열기가 막는다). 시크릿 선언은 이제 저장 자체가 거절하므로(ADR-356)
/// 거름에 걸리는 다른 선언(계약)으로 본다
#[tokio::test]
async fn 다시_읽은_값이_켜기_거름에_걸리면_값은_갈아_끼우고_알리고_다음_실행_열기가_막는다() {
    use save_body::*;
    use jangseung_server::engine::boot_run::BootRunError;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let dir = world.work_dir(&session.id);
    std::fs::write(dir.join("note.txt"), "메모\n").unwrap();
    std::fs::write(dir.join("studio.yaml"), STUDIO_YAML.replace("    port: 3000\n", "    port: 3000\n    contract: { extract: /openapi.json }\n")).unwrap();
    assert!(screen_project(&ctx.boot.project(), &BootRequest { services: None }).is_ok(), "시험의 전제: 처음 값은 거름을 지난다");
    let tracked = tracked(&ctx, &world, &["note.txt", "studio.yaml"]).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let SaveResult::Passed(passed) = save(&effects, &tracked).await else { panic!("저장 자체는 통과다") };
    assert!(passed.checkpoint.is_some());
    // 값은 갈아 끼웠고 거름에는 걸린다
    let reasons = screen_project(&ctx.boot.project(), &BootRequest { services: None }).expect_err("거름에 걸려야 한다");
    assert!(reasons.iter().any(|reason| reason.contains("계약")), "{reasons:?}");
    // 알렸다
    wait_until("거름 알림", || tap.notices().iter().any(|text| text.contains("다음 요청부터 막힙니다"))).await;
    // 다음 실행 열기가 거름을 다시 봐 막는다: 켜기 진입이 `Unsupported`로 거절한다
    let refused = engine.app.ensure_booted(&session.id).await;
    assert!(matches!(refused, Err(BootRunError::Unsupported(_))), "{refused:?}");
    stop(&engine, &session.id).await;
}

/// 가짜 시크릿 값(진짜 값이 아니다)
const FAKE_SECRET: &str = "pk_test_fake_1879_checkpoint_zxcvbn";

fn declaring_yaml() -> String {
    format!("{STUDIO_YAML}secrets:\n  API_KEY:\n    services: [app]\n")
}

/// 시크릿 선언으로 저장이 거절됐을 때 아무것도 남지 않았는지 본다: 목록·Git 기억·HEAD·커밋 수·게이트 기록·체크포인트 이벤트·프로젝트 값
async fn assert_refused_for_secrets(result: SaveResult, before: &(Vec<String>, Option<jangseung_server::engine::create_reads::GitMemory>, String, usize), world: &World, engine: &Engine, cx: &save_body::Ctx, tap: &EventTap) {
    use jangseung_server::engine::checkpoint_commit::{CommitFailure, OtherFailure, CHECKPOINT_SECRETS_REFUSED};
    use jangseung_server::engine::close_revert::SECRETS_UNREDACTED_NOTICE;
    use save_body::*;
    let SaveResult::Failed(failed) = result else { panic!("시크릿을 선언한 저장이 통과했습니다: {result:?}") };
    let error = failed.commit_error.expect("커밋 오류");
    assert_eq!(error.failure, CommitFailure::Other(OtherFailure::SecretsUnconfirmed));
    assert_eq!(error.committed_sha, None, "update-ref 앞에서 멈춰야 한다");
    assert!(!error.to_string().contains(FAKE_SECRET) && !error.to_string().contains("API_KEY"));
    assert_eq!(error.to_string(), CHECKPOINT_SECRETS_REFUSED);
    assert_eq!(list_shas(engine, &cx.id), before.0);
    assert_eq!(cx.boot.git_memory(), before.1);
    assert_eq!((head(world, &cx.id), commits(world, &cx.id)), (before.2.clone(), before.3));
    assert!(cx.boot.gated_checkpoints().is_empty());
    wait_until("가림 알림", || tap.notices().iter().any(|text| text == SECRETS_UNREDACTED_NOTICE)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!tap.frames().iter().any(|frame| frame["type"] == "checkpoint"), "체크포인트 이벤트가 나갔다");
    assert_eq!(tap.notices().iter().filter(|text| text.as_str() == SECRETS_UNREDACTED_NOTICE).count(), 1, "{:?}", tap.notices());
    assert!(!tap.text().contains(FAKE_SECRET), "이벤트에 값이 실렸다");
}

/// ADR-324 결정 8은 "시크릿 선언을 담은 studio.yaml을 저장하면 체크포인트는 남고 다음 실행 열기가 막는다"였다. ADR-356이 바꿨다: 이 엔진은 시크릿 값을 쥐지 않아
/// 값으로 찾을 수 없으므로 그 시점에 선언이 있으면 커밋하지 않는다(값이 든 파일이 체크포인트에 들어가지 않는다)
#[tokio::test]
async fn 작업_복사본_studio_yaml에_시크릿을_선언한_저장은_체크포인트를_남기지_않고_값도_커밋되지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let dir = world.work_dir(&session.id);
    let old = ctx.boot.project();
    let before = (list_shas(&engine, &session.id), ctx.boot.git_memory(), head(&world, &session.id), commits(&world, &session.id));
    std::fs::write(dir.join("note.txt"), format!("API_KEY={FAKE_SECRET}\n")).unwrap();
    std::fs::write(dir.join("studio.yaml"), declaring_yaml()).unwrap();
    std::fs::write(dir.join("compose.yaml"), "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n    environment:\n      API_KEY: \"${API_KEY}\"\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt", "studio.yaml", "compose.yaml"]).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let result = save(&effects, &tracked).await;
    assert_refused_for_secrets(result, &before, &world, &engine, &ctx, &tap).await;
    // 커밋하지 않았으니 프로젝트 값도 다시 읽지 않았다(F3는 커밋 뒤다). 작업 복사본은 그대로다
    assert!(Arc::ptr_eq(&old, &ctx.boot.project()));
    assert_eq!(std::fs::read_to_string(dir.join("note.txt")).unwrap(), format!("API_KEY={FAKE_SECRET}\n"));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 마지막_체크포인트의_생성_파일_스냅샷이_시크릿을_선언하면_바뀐_파일을_저장하지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let dir = world.work_dir(&session.id);
    let before = (list_shas(&engine, &session.id), ctx.boot.git_memory(), head(&world, &session.id), commits(&world, &session.id));
    // 작업 복사본의 studio.yaml은 그대로이고 기억한 마지막 체크포인트의 생성 파일 스냅샷(git 추적 밖의 studio.yaml)만 선언한다
    let snapshot = dir.join(".git/b-studio/excluded").join(&before.2).join("files/studio.yaml");
    std::fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
    std::fs::write(&snapshot, declaring_yaml()).unwrap();
    std::fs::write(dir.join("note.txt"), format!("API_KEY={FAKE_SECRET}\n")).unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let result = save(&effects, &tracked).await;
    assert_refused_for_secrets(result, &before, &world, &engine, &ctx, &tap).await;
    stop(&engine, &session.id).await;
}

/// #1879의 틈: 선언을 읽기 전에 잡은 studio.yaml의 지문이 커밋 직전에 달라졌으면 커밋하지 않는다. 내용이 같아도 다시 쓰였으면 막는다
/// (`tracked`는 시크릿 확인보다 먼저 불리므로 거기서 바꾸면 "확인한 뒤 바뀐" 것과 같은 지문 차이다)
#[tokio::test]
async fn 선언을_읽기_전에_잡은_지문이_커밋_직전에_달라지면_체크포인트를_남기지_않는다() {
    use jangseung_server::engine::checkpoint_commit::{CommitFailure, OtherFailure};
    use jangseung_io::checkpoint_local::BASIS_CHANGED_REFUSED;
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let dir = world.work_dir(&session.id);
    let before = (list_shas(&engine, &session.id), ctx.boot.git_memory(), head(&world, &session.id), commits(&world, &session.id));
    std::fs::write(dir.join("note.txt"), "메모\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    let spec = dir.join("studio.yaml");
    let result = save_with(&effects, &|| {
        // 내용은 그대로 두고 다시 쓴다: 선언을 바꿨다 되돌려도 변경 시각은 남는다(내용만 견주면 놓친다). 내용이 달랐다면 스테이징 대조가 먼저 걸린다
        std::fs::write(&spec, std::fs::read(&spec).unwrap()).unwrap();
        tracked.clone()
    })
    .await;
    let SaveResult::Failed(failed) = result else { panic!("지문이 달라졌는데 저장이 통과했습니다: {result:?}") };
    let error = failed.commit_error.expect("커밋 오류");
    assert_eq!(error.failure, CommitFailure::Other(OtherFailure::Checkpoint(BASIS_CHANGED_REFUSED.to_owned())));
    assert_eq!(error.committed_sha, None, "update-ref 앞에서 멈춰야 한다");
    assert_eq!(list_shas(&engine, &session.id), before.0);
    assert_eq!(ctx.boot.git_memory(), before.1);
    assert_eq!((head(&world, &session.id), commits(&world, &session.id)), (before.2.clone(), before.3));
    assert!(ctx.boot.gated_checkpoints().is_empty());
    stop(&engine, &session.id).await;
}

/// 같은 저장이라도 선언 파일이 그대로면 지금처럼 커밋된다(오탐 없음)
#[tokio::test]
async fn 선언_파일이_그대로면_같은_저장이_커밋된다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let dir = world.work_dir(&session.id);
    let before = commits(&world, &session.id);
    std::fs::write(dir.join("note.txt"), "메모\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    let result = save(&effects, &tracked).await;
    assert!(matches!(result, SaveResult::Passed(_)), "{result:?}");
    assert_eq!(commits(&world, &session.id), before + 1);
    stop(&engine, &session.id).await;
}

/// 게이트의 누출 검사는 형식 오류 하나뿐이면 판정을 선언 오류에 맡기지만 체크포인트는 예외 없이 거절한다(ADR-356)
#[tokio::test]
async fn 작업_복사본_studio_yaml이_형식_오류면_체크포인트는_예외_없이_거절한다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let dir = world.work_dir(&session.id);
    let before = (list_shas(&engine, &session.id), ctx.boot.git_memory(), head(&world, &session.id), commits(&world, &session.id));
    std::fs::write(dir.join("studio.yaml"), "version: [\n").unwrap();
    std::fs::write(dir.join("note.txt"), "메모\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt", "studio.yaml"]).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let result = save(&effects, &tracked).await;
    assert_refused_for_secrets(result, &before, &world, &engine, &ctx, &tap).await;
    stop(&engine, &session.id).await;
}

/// 커밋은 바뀐 파일이 있을 때만 시크릿을 찾는다: 바뀐 파일이 없으면 선언이 있어도 막지 않는다(Node와 같은 규칙)
#[tokio::test]
async fn 바뀐_파일이_없으면_시크릿_선언이_있어도_저장을_막지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    let dir = world.work_dir(&session.id);
    let sha = head(&world, &session.id);
    let snapshot = dir.join(".git/b-studio/excluded").join(&sha).join("files/studio.yaml");
    std::fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
    std::fs::write(&snapshot, declaring_yaml()).unwrap();
    let tracked = tracked(&ctx, &world, &[]).await;
    let result = save(&effects, &tracked).await;
    let SaveResult::Passed(passed) = result else { panic!("바뀐 파일이 없는데 막았습니다: {result:?}") };
    assert!(passed.checkpoint.is_none());
    assert_eq!(head(&world, &session.id), sha);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 저장하는_동안_위반이_접수되었으면_체크포인트는_남고_실패_판정이다() {
    use save_body::*;
    use jangseung_session::terminal::turn_end::SavedStep;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    *ctx.violation.lock().unwrap() = Some("금지 경로를 건드렸습니다".to_owned());
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    let SaveResult::Passed(passed) = save(&effects, &tracked).await else { panic!() };
    assert_eq!(passed.after, SavedStep::FailViolation);
    assert_eq!(list_shas(&engine, &session.id).len(), 2, "체크포인트는 그대로 둔다");
    stop(&engine, &session.id).await;
}

// ── H6d-5(ADR-325): 병합 미리보기를 저장 순서에 잇고, 요구사항 이슈 발행 기록 판정을 같은 자리에 둔다 ──

fn preview_peers(engine: &Engine, id: &str) -> Vec<String> {
    let (_, shared) = engine.app.live_session(id).unwrap();
    let table = shared.lock().unwrap();
    match table.get(id).unwrap().snapshot().prop("mergePreview") {
        Some(JsValue::Arr(list)) => list.iter().map(|entry| entry.prop("peer").and_then(JsValue::as_str).unwrap().to_owned()).collect(),
        _ => Vec::new(),
    }
}

#[tokio::test]
async fn 병합_미리보기는_체크포인트가_목록_맨_앞에_오른_뒤_불리고_상대_세션에_항목을_싣는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, a) = fresh().await;
    let b = make_session(&world, &engine, success_answers()).await;
    let ctx = ctx(&engine, &a.id);
    let faulty = Faulty::new(effects(&ctx, &engine, ok_reconcile()), 0, false);
    std::fs::write(world.work_dir(&a.id).join("note.txt"), "메모\n").unwrap();
    let tracked_files = tracked(&ctx, &world, &["note.txt"]).await;
    let SaveResult::Passed(passed) = save(&faulty, &tracked_files).await else { panic!("통과해야 합니다") };
    let sha = passed.checkpoint.unwrap()["sha"].as_str().unwrap().to_owned();
    assert_eq!(*faulty.previews.lock().unwrap(), [(sha.clone(), Some(sha.clone()))], "부른 순간 스냅샷의 맨 앞 체크포인트가 이 체크포인트였다");
    faulty.inner.join_merge_preview().await;
    assert_eq!(preview_peers(&engine, &a.id), vec![b.id.clone()], "진짜 재생이 돌아 항목이 실렸다");
    assert_eq!(preview_peers(&engine, &b.id), vec![a.id.clone()]);
    assert_eq!(ctx.boot.merge_preview_slot().flags(), (false, false), "끝나면 도는 중 표시가 풀린다");
    stop(&engine, &a.id).await;
    stop(&engine, &b.id).await;
}

#[tokio::test]
async fn 목록에_오르지_못했거나_git_기억을_못_정하면_병합_미리보기를_목록에_오르기_전에_부르지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, a) = fresh().await;
    let _b = make_session(&world, &engine, success_answers()).await;
    let ctx = ctx(&engine, &a.id);
    // 목록을 적지 못한 저장: 뒤에 남은 체크포인트를 맞출 때(`landed`) 목록에 오른 다음에만 부른다
    let failing = Faulty::new(effects(&ctx, &engine, ok_reconcile()), 1, false);
    std::fs::write(world.work_dir(&a.id).join("note.txt"), "첫째\n").unwrap();
    let tracked_a = tracked(&ctx, &world, &["note.txt"]).await;
    assert!(matches!(save(&failing, &tracked_a).await, SaveResult::Failed(_)));
    let landed_sha = head(&world, &a.id);
    assert_eq!(*failing.previews.lock().unwrap(), [(landed_sha.clone(), Some(landed_sha))], "저장이 목록에 적지 못한 동안에는 부르지 않고, 맞춘 뒤에 한 번");
    assert_eq!(failing.syncs.load(Ordering::SeqCst), 0, "저장이 실패했으면 이슈 동기화 자리도 부르지 않는다");
    failing.inner.join_merge_preview().await;
    stop(&engine, &a.id).await;

    // Git 기억을 정하지 못한 저장: 통과가 아니고 병합 미리보기도 부르지 않는다
    let (world, engine, a) = fresh().await;
    let _b = make_session(&world, &engine, success_answers()).await;
    let ctx2 = save_body::ctx(&engine, &a.id);
    let unreadable = Faulty::new(effects(&ctx2, &engine, ok_reconcile()), 0, true);
    std::fs::write(world.work_dir(&a.id).join("note.txt"), "첫째\n").unwrap();
    let tracked_a = tracked(&ctx2, &world, &["note.txt"]).await;
    assert!(matches!(save(&unreadable, &tracked_a).await, SaveResult::Failed(_)));
    assert!(unreadable.previews.lock().unwrap().is_empty());
    assert_eq!(unreadable.syncs.load(Ordering::SeqCst), 0);
    stop(&engine, &a.id).await;
}

#[tokio::test]
async fn 남길_변경이_없으면_병합_미리보기도_이슈_동기화_자리도_부르지_않는다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, a) = fresh().await;
    let ctx = ctx(&engine, &a.id);
    let faulty = Faulty::new(effects(&ctx, &engine, ok_reconcile()), 0, false);
    write_issue_file(&world, &a.id, r#"{"byId":{"REQ-1":{"issue":3}}}"#);
    let tracked_files = tracked(&ctx, &world, &[ISSUES]).await;
    let SaveResult::Passed(passed) = save(&faulty, &tracked_files).await else { panic!("통과해야 합니다") };
    assert!(passed.checkpoint.is_some());
    assert_eq!((faulty.previews.lock().unwrap().len(), faulty.syncs.load(Ordering::SeqCst)), (1, 1));
    // 바뀐 것이 없는 두 번째 저장
    let tracked_none = tracked(&ctx, &world, &[]).await;
    let SaveResult::Passed(passed) = save(&faulty, &tracked_none).await else { panic!("통과해야 합니다") };
    assert!(passed.checkpoint.is_none(), "남길 변경이 없었다");
    assert_eq!((faulty.previews.lock().unwrap().len(), faulty.syncs.load(Ordering::SeqCst)), (1, 1), "부르지 않았다");
    faulty.inner.join_issue_sync().await;
    faulty.inner.join_merge_preview().await;
    stop(&engine, &a.id).await;
}

const ISSUES: &str = "docs/requirements.issues.json";

fn write_issue_file(world: &World, id: &str, text: &str) {
    let docs = world.work_dir(id).join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let _ = std::fs::remove_file(docs.join("requirements.issues.json"));
    std::fs::write(docs.join("requirements.issues.json"), text).unwrap();
}

/// 같은 세션에서 체크포인트를 `rounds`번 남기고 이슈 동기화 알림이 몇 번 나갔는지 센다(저장은 매번 통과해야 한다).
/// `prepare`는 라운드마다 저장 앞에서 불린다. 이번 라운드에 체크포인트에 넣을 일반 파일로 발행 기록을 새로 썼으면 `true`를 돌려준다
async fn issue_notices_after(engine: &Engine, world: &World, id: &str, prepare: impl Fn(&World, &str, usize) -> bool, rounds: usize) -> usize {
    use save_body::*;
    let ctx = ctx(engine, id);
    let effects = effects(&ctx, engine, ok_reconcile());
    let tap = EventTap::open(engine, id).await;
    for round in 0..rounds {
        let wrote = prepare(world, id, round);
        std::fs::write(world.work_dir(id).join("note.txt"), format!("메모 {round}\n")).unwrap();
        let files: Vec<&str> = if wrote { vec!["note.txt", ISSUES] } else { vec!["note.txt"] };
        let tracked_files = tracked(&ctx, world, &files).await;
        let result = save(&effects, &tracked_files).await;
        let SaveResult::Passed(passed) = result else { panic!("이슈 동기화 판정이 저장 결과를 바꿨습니다: {result:?}") };
        assert!(passed.checkpoint.is_some(), "체크포인트가 남았다");
        effects.join_issue_sync().await;
    }
    effects.join_merge_preview().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    tap.notices().iter().filter(|text| text.contains(jangseung_server::engine::issue_sync_skip::NOTICE)).count()
}

fn issue_file_at(at: usize, text: &'static str) -> impl Fn(&World, &str, usize) -> bool {
    move |world, id, now| {
        if now == at {
            write_issue_file(world, id, text);
            return true;
        }
        false
    }
}

#[tokio::test]
async fn 발행_기록_파일이_없거나_by_id가_비면_알리지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, a) = fresh().await;
    assert_eq!(issue_notices_after(&engine, &world, &a.id, |_, _, _| false, 2).await, 0, "파일 없음");
    stop(&engine, &a.id).await;
    let (world, engine, a) = fresh().await;
    assert_eq!(issue_notices_after(&engine, &world, &a.id, issue_file_at(0, r#"{"byId":{}}"#), 2).await, 0, "byId 빈 객체");
    stop(&engine, &a.id).await;
}

#[tokio::test]
async fn 발행_기록에_항목이_있으면_세션당_한_번_알리고_저장은_그대로_통과한다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, a) = fresh().await;
    let count = issue_notices_after(&engine, &world, &a.id, issue_file_at(0, r#"{"byId":{"REQ-1":{"issue":3}}}"#), 3).await;
    assert_eq!(count, 1, "체크포인트를 세 번 남겨도 알림은 한 번");
    stop(&engine, &a.id).await;
}

#[tokio::test]
async fn 처음엔_없다가_나중에_생긴_발행_기록도_그때_알린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, a) = fresh().await;
    let count = issue_notices_after(&engine, &world, &a.id, issue_file_at(1, r#"{"byId":{"REQ-1":{"issue":3}}}"#), 3).await;
    assert_eq!(count, 1, "없던 동안 알림을 쓴 것으로 치지 않는다");
    stop(&engine, &a.id).await;
}

#[tokio::test]
async fn 읽지_못하는_발행_기록은_있는_것으로_보고_알린다() {
    let _serial = SERIAL.lock().await;
    for (label, prepare) in [
        ("모양이 틀림", Box::new(issue_file_at(0, "not json")) as Box<dyn Fn(&World, &str, usize) -> bool>),
        ("byId가 배열", Box::new(issue_file_at(0, r#"{"byId":[]}"#))),
        ("너무 큼", Box::new(|world: &World, id: &str, round: usize| {
            if round == 0 {
                write_issue_file(world, id, &format!("{{\"byId\":{{}},\"pad\":\"{}\"}}", "a".repeat(2 << 20)));
            }
            round == 0
        })),
        ("링크", Box::new(|world: &World, id: &str, round: usize| {
            if round == 0 {
                let docs = world.work_dir(id).join("docs");
                std::fs::create_dir_all(&docs).unwrap();
                let target = world.root.join("outside.json");
                std::fs::write(&target, r#"{"byId":{}}"#).unwrap();
                std::os::unix::fs::symlink(&target, docs.join("requirements.issues.json")).unwrap();
                // 링크는 체크포인트에 넣지 않는다(게이트가 본 지문과 같게 하려고 제외한다)
                let exclude = world.work_dir(id).join(".git/info/exclude");
                std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
                std::fs::write(exclude, "docs/requirements.issues.json\n").unwrap();
            }
            false
        })),
    ] {
        let (world, engine, a) = fresh().await;
        assert_eq!(issue_notices_after(&engine, &world, &a.id, |w, i, r| prepare(w, i, r), 2).await, 1, "{label}");
        stop(&engine, &a.id).await;
    }
}

// ═════════════════════════ desk 목록의 바뀐 파일 수(#1895) ═════════════════════════
// 목록은 값을 5초 기억한다. 체크포인트가 남으면 기준(HEAD)이 바뀌어 기억한 값이 틀리므로, 남긴 직후의 목록은 옛 값이 아니라 새로 읽은 값이어야 한다(Node `pendingFilesCache.refresh`, 트러블슈팅 589).
// 시간에 기대지 않는다: 남기기 직전에 기억시킨 값은 5초 안에는 다시 읽히지 않으므로, 고치기 전 코드는 남긴 직후에 늘 그 값을 낸다.

mod pending_count {
    use super::*;
    use jangseung_server::engine::agents_pending;
    use jangseung_server::engine::serve::Shared;

    /// desk 목록이 읽는 값(`get`): 기억한 값, 없거나 모르면 `None`. 낡았으면 뒤에서 다시 읽게 예약한다
    pub fn read(shared: &Shared, id: &str) -> Option<u64> {
        agents_pending::of(shared).get(id, shared)
    }

    /// 기다림 상한을 넉넉히 둔다: 이 시험은 "기다렸는가"를 보고, 상한(2초)은 단위 시험이 본다. 기계가 바빠 읽기가 2초를 넘겨도 흔들리지 않게 한다
    pub fn patient(shared: &Shared) {
        agents_pending::of(shared).set_refresh_timeout(Duration::from_secs(60));
    }

    /// 목록이 이 값을 기억할 때까지 읽는다(첫 읽기는 모름이고 뒤에서 읽기를 띄운다)
    pub async fn remember(shared: &Shared, id: &str, want: u64) {
        for _ in 0..400 {
            if read(shared, id) == Some(want) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("목록이 바뀐 파일 수 {want}을 기억하지 못했습니다: {:?}", read(shared, id));
    }
}

#[tokio::test]
async fn 체크포인트를_남긴_직후_목록의_바뀐_파일_수는_남기기_전에_기억한_값이_아니라_새로_읽은_0이다() {
    use save_body::*;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    // 요청 도중 목록이 읽어 1을 기억했다
    pending_count::patient(&ctx.shared);
    pending_count::remember(&ctx.shared, &ctx.id, 1).await;
    let tracked = tracked(&ctx, &world, &["note.txt"]).await;
    let result = save(&effects, &tracked).await;
    assert!(matches!(result, SaveResult::Passed(_)), "{result:?}");
    // 저장이 끝난 직후(훅이 답하기 전)의 목록: 남긴 뒤의 작업 복사본을 새로 읽은 값이다
    assert_eq!(pending_count::read(&ctx.shared, &ctx.id), Some(0), "체크포인트를 남긴 뒤에도 남기기 전에 기억한 바뀐 파일 수가 남았다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 저장이_던진_뒤_남은_체크포인트를_목록에_맞추면_바뀐_파일_수도_새로_읽은_값이다() {
    use save_body::*;
    use jangseung_server::engine::checkpoint_commit::{commit_session_checkpoint, CommitOutcome};
    use jangseung_session::terminal::turn_end_rest::Landed;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let ctx = ctx(&engine, &session.id);
    let effects = effects(&ctx, &engine, ok_reconcile());
    std::fs::write(world.work_dir(&session.id).join("note.txt"), "메모\n").unwrap();
    pending_count::patient(&ctx.shared);
    pending_count::remember(&ctx.shared, &ctx.id, 1).await;
    let tracked_files = tracked(&ctx, &world, &["note.txt"]).await;
    // 커밋만 하고(목록·기억은 그대로) 뒤 단계가 던진 상태를 만든다
    let facts = commit_facts();
    let outcome = commit_session_checkpoint(&ctx.boot, &ctx.shared, &ctx.id, "메모", false, &facts, &|| tracked_files.clone(), None).await.unwrap();
    let CommitOutcome::Committed { sha, .. } = outcome else { panic!() };
    let landed = landed_checkpoint(&effects, "run-1", Some(&sha)).await;
    assert_eq!(landed.state, Landed::Yes);
    assert_eq!(pending_count::read(&ctx.shared, &ctx.id), Some(0), "남은 체크포인트를 목록에 맞춘 뒤에도 옛 바뀐 파일 수가 남았다");
    stop(&engine, &session.id).await;
}
