//! 시험 보고 수거(`test_reports_run`, H6d-4, ADR-326)를 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다. 수거 명령은 가짜 효과다(진짜 docker는 쓰지 않는다).
//!
//! - 파일 시험(세션 없음): 사이드카 쓰기·읽기가 링크를 따라가지 않는다, 상한은 읽기 전에 본다, 서비스 폴더 읽기가 루트 밖으로 나가지 않는다.
//! - 진짜 세션 + 가짜 docker(`vectors/boot-fake-docker.sh`): 켠 뒤 수거가 표·사이드카·이벤트·알림에 어떻게 나타나는지, 더 새 체크포인트·종료 신호·패닉에서 무엇이 남는지.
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
        ("config.out", "{\"name\":\"x\",\"services\":{\"app\":{}}}".to_owned()),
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
    make_session_with_config(world, engine, "{\"name\":\"x\",\"services\":{\"app\":{}}}", answers).await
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

use jangseung_guard::js_json::{self, JsObject, JsValue};
use jangseung_io::container_verify::Cancel;
use jangseung_io::gate_host::{ExecOutput, SandboxFailure};
use jangseung_io::test_report_plan::{sidecar_text, BoxFut, ReportEffects, ServiceFiles, MAX_PACKAGE_JSON_BYTES, MAX_SIDECAR_BYTES};
use jangseung_server::engine::checkpoint_state::record_checkpoint;
use jangseung_server::engine::test_reports_run::{read_sidecar, sidecar_path, spawn_with_timeout, write_sidecar, FsServiceFiles, TestReportsState};
use serde_json::json;

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NOW: &str = "2026-01-01T00:00:00.000Z";
const JEST: &str = r#"{"testResults":[{"name":"a.test.ts","assertionResults":[{"title":"works","ancestorTitles":[],"status":"passed","duration":1}]}]}"#;

fn js(value: Value) -> JsValue {
    js_json::parse(&value.to_string()).unwrap()
}

fn temp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn sample_results() -> JsObject {
    let mut results = JsObject::new();
    results.set("app", js(json!({"at": NOW, "source": "gate", "runner": "vitest", "run": {"cases": [{"name": "t"}]}, "sha": SHA})));
    results
}

// ── 사이드카 파일 ──

#[cfg(unix)]
#[test]
fn 사이드카_쓰기는_링크_자리에_쓰지_않고_링크_너머의_파일을_건드리지_않는다() {
    use std::os::unix::fs::symlink;
    let dir = temp();
    let state = dir.path().join("state");
    std::fs::create_dir_all(state.join(".git/b-studio")).unwrap();
    let victim = dir.path().join("victim.txt");
    std::fs::write(&victim, "원래 글").unwrap();
    symlink(&victim, sidecar_path(&state)).unwrap();
    let error = write_sidecar(&state, "새 글").unwrap_err();
    assert!(error.contains("링크"), "{error}");
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "원래 글");
    assert!(std::fs::symlink_metadata(sidecar_path(&state)).unwrap().file_type().is_symlink(), "링크는 그대로");
    // 임시 파일이 남지 않았다
    let left: Vec<_> = std::fs::read_dir(state.join(".git/b-studio")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[cfg(unix)]
#[test]
fn 사이드카_쓰기는_폴더_칸이_링크여도_거절한다() {
    use std::os::unix::fs::symlink;
    let dir = temp();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    // `.git/b-studio`가 링크
    let state = dir.path().join("a");
    std::fs::create_dir_all(state.join(".git")).unwrap();
    symlink(&elsewhere, state.join(".git/b-studio")).unwrap();
    assert!(write_sidecar(&state, "x").unwrap_err().contains("링크"));
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none(), "링크 너머에 아무것도 만들지 않았다");
    // `.git`이 링크
    let state = dir.path().join("b");
    std::fs::create_dir_all(&state).unwrap();
    symlink(&elsewhere, state.join(".git")).unwrap();
    assert!(write_sidecar(&state, "x").unwrap_err().contains("링크"));
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
    // 파일 자리가 폴더
    let state = dir.path().join("c");
    std::fs::create_dir_all(sidecar_path(&state)).unwrap();
    assert!(write_sidecar(&state, "x").is_err());
}

#[test]
fn 사이드카_쓰기는_폴더를_만들고_같은_폴더_안_임시_파일로_바꿔_쓰며_상한을_넘는_글은_쓰지_않는다() {
    let dir = temp();
    let state = dir.path().join("state");
    write_sidecar(&state, "첫 글").unwrap();
    write_sidecar(&state, "둘째 글").unwrap();
    assert_eq!(std::fs::read_to_string(sidecar_path(&state)).unwrap(), "둘째 글");
    let names: Vec<_> = std::fs::read_dir(state.join(".git/b-studio")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["test-results.json".to_owned()], "임시 파일이 남았다");
    let big = "x".repeat(MAX_SIDECAR_BYTES as usize + 1);
    assert!(write_sidecar(&state, &big).unwrap_err().contains("넘어"));
    assert_eq!(std::fs::read_to_string(sidecar_path(&state)).unwrap(), "둘째 글", "상한을 넘는 글이 기존 파일을 바꾸지 않았다");
}

#[cfg(unix)]
#[test]
fn 사이드카_읽기는_링크와_큰_파일과_깨진_파일을_읽지_않는다() {
    use std::os::unix::fs::symlink;
    let dir = temp();
    let state = dir.path().join("state");
    assert!(read_sidecar(&state).unwrap().is_none(), "없으면 None");
    std::fs::create_dir_all(state.join(".git/b-studio")).unwrap();
    let real = dir.path().join("real.json");
    std::fs::write(&real, sidecar_text(&sample_results(), NOW)).unwrap();
    symlink(&real, sidecar_path(&state)).unwrap();
    assert!(read_sidecar(&state).unwrap_err().contains("일반 파일"), "링크를 따라가 읽지 않는다");
    std::fs::remove_file(sidecar_path(&state)).unwrap();
    // 읽기 전에 크기를 본다: 성긴 파일로 상한보다 큰 길이만 만든다
    let file = std::fs::File::create(sidecar_path(&state)).unwrap();
    file.set_len(MAX_SIDECAR_BYTES + 1).unwrap();
    assert!(read_sidecar(&state).unwrap_err().contains("넘어"));
    std::fs::write(sidecar_path(&state), "{깨짐").unwrap();
    assert!(read_sidecar(&state).is_err());
    std::fs::write(sidecar_path(&state), sidecar_text(&sample_results(), NOW)).unwrap();
    assert_eq!(read_sidecar(&state).unwrap().unwrap().entries().len(), 1);
}

#[test]
fn 기록_상태는_처음_한_번만_복원하고_읽지_못하면_빈_기록으로_시작하며_쓰면_복원할_수_있다() {
    let dir = temp();
    let state = dir.path().join("state");
    std::fs::create_dir_all(state.join(".git/b-studio")).unwrap();
    std::fs::write(sidecar_path(&state), "{깨짐").unwrap();
    let memory = TestReportsState::default();
    assert!(memory.ensure_loaded(&state).is_some());
    assert!(memory.results().entries().is_empty());
    assert!(memory.ensure_loaded(&state).is_none(), "두 번째는 다시 읽지 않는다");
    // 깨진 파일은 다음 쓰기가 바로잡는다
    let outcomes = vec![("app".to_owned(), jangseung_io::test_report_plan::ServiceOutcome::Report { runner: "vitest".to_owned(), run: js(json!({"cases": [{"name": "t"}]})) })];
    assert!(memory.apply(&outcomes, SHA, NOW));
    memory.persist(&state, NOW).unwrap();
    let again = TestReportsState::default();
    assert!(again.ensure_loaded(&state).is_none());
    assert_eq!(again.results().get("app").unwrap().prop("sha").and_then(JsValue::as_str), Some(SHA));
}

// ── 서비스 폴더 읽기 ──

#[cfg(unix)]
#[test]
fn 서비스_폴더_읽기는_루트_밖으로_나가지_않고_링크와_큰_파일을_읽지_않는다() {
    use std::os::unix::fs::symlink;
    let dir = temp();
    let root = dir.path().join("root");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("package.json"), r#"{"devDependencies":{"vitest":"1"}}"#).unwrap();
    std::fs::write(root.join("app/package.json"), r#"{"devDependencies":{"vitest":"1"}}"#).unwrap();
    let files = FsServiceFiles::new(&root);
    assert!(files.package_json("app").is_some());
    assert!(files.package_json("./app").is_some());
    assert!(files.package_json("../outside").is_none(), "..로 나가지 않는다");
    assert!(files.package_json(outside.to_str().unwrap()).is_none(), "절대 경로는 읽지 않는다");
    symlink(&outside, root.join("linked")).unwrap();
    assert!(files.package_json("linked").is_none(), "루트 밖을 가리키는 폴더 링크");
    symlink(outside.join("package.json"), root.join("app/other.json")).unwrap();
    std::fs::remove_file(root.join("app/package.json")).unwrap();
    symlink(outside.join("package.json"), root.join("app/package.json")).unwrap();
    assert!(files.package_json("app").is_none(), "루트 밖 파일을 가리키는 파일 링크");
    std::fs::remove_file(root.join("app/package.json")).unwrap();
    let big = std::fs::File::create(root.join("app/package.json")).unwrap();
    big.set_len(MAX_PACKAGE_JSON_BYTES + 1).unwrap();
    assert!(files.package_json("app").is_none(), "상한을 넘는 파일은 읽지 않는다");
    std::fs::write(root.join("app/package.json"), "{깨짐").unwrap();
    assert!(files.package_json("app").is_none());
    std::fs::write(root.join("app/pom.xml"), "<project/>").unwrap();
    std::fs::write(root.join("app/gradlew"), "#!/bin/sh").unwrap();
    assert!(files.has_pom_xml("app") && files.has_file("app", "gradlew") && !files.has_file("app", "mvnw"));
    assert!(!files.has_file("app", "../gradlew") && !files.has_pom_xml("../root/app"));
}

// ── 진짜 세션 ──

enum Mode {
    Answer(String),
    Fail(String),
    /// 풀어 줄 때까지 기다린다
    Gate(Mutex<Option<tokio::sync::oneshot::Receiver<()>>>, String),
    Hang,
    Panic,
}

struct Script {
    files: FsServiceFiles,
    mode: Mode,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl ReportEffects for Script {
    fn files(&self) -> &dyn ServiceFiles {
        &self.files
    }
    fn exec(&self, service: String, command: Vec<String>) -> BoxFut<'_, Result<ExecOutput, SandboxFailure>> {
        self.calls.lock().unwrap().push((service, command));
        Box::pin(async move {
            let ok = |stdout: &str| Ok(ExecOutput { exit_code: Some(0), stdout: stdout.to_owned(), stderr: String::new() });
            match &self.mode {
                Mode::Answer(text) => ok(text),
                Mode::Fail(reason) => Err(SandboxFailure::new(reason.clone())),
                Mode::Gate(receiver, text) => {
                    let receiver = receiver.lock().unwrap().take().unwrap();
                    let _ = receiver.await;
                    ok(text)
                }
                Mode::Hang => {
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    unreachable!()
                }
                Mode::Panic => panic!("시험이 시킨 패닉"),
            }
        })
    }
}

struct Booted {
    world: World,
    engine: Engine,
    id: String,
    sha: String,
    work: PathBuf,
}

async fn booted() -> Booted {
    let (world, engine, session) = fresh().await;
    tokio::time::timeout(Duration::from_secs(60), engine.app.ensure_booted(&session.id)).await.expect("켜기").expect("켜졌다");
    let sha = first_checkpoint_sha(&engine, &session.id);
    let work = world.work_dir(&session.id);
    std::fs::create_dir_all(work.join("app")).unwrap();
    std::fs::write(work.join("app/package.json"), r#"{"devDependencies":{"vitest":"^2"}}"#).unwrap();
    Booted { id: session.id.clone(), world, engine, sha, work }
}

fn first_checkpoint_sha(engine: &Engine, id: &str) -> String {
    let (_, shared) = engine.app.live_session(id).expect("세션");
    let table = shared.lock().unwrap();
    match table.get(id).unwrap().snapshot().prop("checkpoints") {
        Some(JsValue::Arr(list)) => list.first().and_then(|item| item.prop("sha")).and_then(JsValue::as_str).unwrap().to_owned(),
        other => panic!("{other:?}"),
    }
}

fn script(b: &Booted, mode: Mode) -> Arc<Script> {
    let (boot, _) = b.engine.app.live_session(&b.id).unwrap();
    let root = boot.project().prop("root").and_then(JsValue::as_str).expect("project.root").to_owned();
    Arc::new(Script { files: FsServiceFiles::new(root), mode, calls: Mutex::new(Vec::new()) })
}

fn gate_tests() -> JsValue {
    js(json!([{"name": "web-unit", "service": "app"}]))
}

fn passed() -> Vec<JsValue> {
    vec![js(json!({"stage": "test", "name": "web-unit", "ok": true}))]
}

async fn run(b: &Booted, effects: Arc<Script>, sha: &str, checks: Vec<JsValue>, tests: JsValue, timeout_ms: u64) {
    let (boot, shared) = b.engine.app.live_session(&b.id).unwrap();
    let handle = spawn_with_timeout(shared, boot, &b.id, effects, sha, checks, tests, timeout_ms);
    tokio::time::timeout(Duration::from_secs(60), handle).await.expect("끝나야 한다").unwrap();
}

fn memory_of(b: &Booted) -> JsObject {
    b.engine.app.live_session(&b.id).unwrap().0.test_reports().results()
}

fn revision_of(b: &Booted) -> Option<f64> {
    let (_, shared) = b.engine.app.live_session(&b.id).unwrap();
    let table = shared.lock().unwrap();
    match table.get(&b.id).unwrap().snapshot().prop("testsRevision") {
        Some(JsValue::Num(number)) => Some(*number),
        _ => None,
    }
}

#[tokio::test]
async fn 통과한_서비스의_보고서를_저장한_체크포인트의_sha로_기록하고_사이드카와_이벤트를_남긴다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    let tap = EventTap::open(&b.engine, &b.id).await;
    let effects = script(&b, Mode::Answer(JEST.to_owned()));
    run(&b, effects.clone(), &b.sha, passed(), gate_tests(), 5_000).await;
    let entry = memory_of(&b).get("app").cloned().expect("app의 기록");
    assert_eq!(entry.prop("sha").and_then(JsValue::as_str), Some(b.sha.as_str()));
    assert_eq!(entry.prop("runner").and_then(JsValue::as_str), Some("vitest"));
    assert_eq!(effects.calls.lock().unwrap().len(), 1);
    // 파일은 같은 기록이다
    let from_file = read_sidecar(&b.work).unwrap().expect("사이드카");
    assert_eq!(js_json::stringify(from_file.get("app").unwrap()), js_json::stringify(&entry));
    assert_eq!(revision_of(&b), Some(1.0));
    wait_until("tests_changed 이벤트", || tap.frames().iter().any(|frame| frame["type"] == "tests_changed" && frame["revision"] == 1 && frame["running"] == json!([]))).await;
    assert!(tap.notices().is_empty(), "{:?}", tap.notices());
}

#[tokio::test]
async fn 선언한_시험_일부만_통과했거나_선언에_없는_서비스는_수거_명령도_보내지_않는다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    let two = js(json!([{"name": "web-unit", "service": "app"}, {"name": "web-smoke", "service": "app"}]));
    let effects = script(&b, Mode::Answer(JEST.to_owned()));
    run(&b, effects.clone(), &b.sha, passed(), two, 5_000).await;
    // 게이트가 쓴 선언에 app이 없다(프로젝트에는 있어도): 모으지 않는다
    let other = js(json!([{"name": "x", "service": "ghost"}]));
    run(&b, effects.clone(), &b.sha, vec![js(json!({"stage": "test", "name": "x", "ok": true}))], other, 5_000).await;
    assert!(effects.calls.lock().unwrap().is_empty());
    assert!(memory_of(&b).entries().is_empty());
    assert!(read_sidecar(&b.work).unwrap().is_none());
    assert_eq!(revision_of(&b), None);
}

#[tokio::test]
async fn 수거가_끝나기_전에_더_새_근거_체크포인트가_생기면_읽은_보고서를_새_sha에도_옛_sha에도_남기지_않는다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    let (release, wait) = tokio::sync::oneshot::channel();
    let effects = script(&b, Mode::Gate(Mutex::new(Some(wait)), JEST.to_owned()));
    let (boot, shared) = b.engine.app.live_session(&b.id).unwrap();
    let handle = spawn_with_timeout(shared.clone(), boot.clone(), &b.id, effects.clone(), &b.sha, passed(), gate_tests(), 5_000);
    wait_until("수거 명령 시작", || !effects.calls.lock().unwrap().is_empty()).await;
    let newer = "b".repeat(40);
    record_checkpoint(&boot, &shared, &b.id, "run-2", &json!({"sha": newer, "shortSha": "bbbbbbbb", "message": "요청", "at": "2026-12-10T00:00:00.000Z", "files": ["app/a.ts"]}), &[]).unwrap();
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(60), handle).await.unwrap().unwrap();
    assert!(memory_of(&b).entries().is_empty(), "새 코드의 것일 수 있는 보고서가 남았다");
    assert!(read_sidecar(&b.work).unwrap().is_none());
    assert_eq!(revision_of(&b), None);
}

#[tokio::test]
async fn 문서만_바꾼_체크포인트가_더해져도_근거_기준이_같아_수거_결과는_남는다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    let (release, wait) = tokio::sync::oneshot::channel();
    let effects = script(&b, Mode::Gate(Mutex::new(Some(wait)), JEST.to_owned()));
    let (boot, shared) = b.engine.app.live_session(&b.id).unwrap();
    let handle = spawn_with_timeout(shared.clone(), boot.clone(), &b.id, effects.clone(), &b.sha, passed(), gate_tests(), 5_000);
    wait_until("수거 명령 시작", || !effects.calls.lock().unwrap().is_empty()).await;
    let docs = "c".repeat(40);
    record_checkpoint(&boot, &shared, &b.id, "run-2", &json!({"sha": docs, "shortSha": "cccccccc", "message": "문서", "at": "2026-12-10T00:00:00.000Z", "files": ["docs/requirements.md"], "verify": "docs"}), &[]).unwrap();
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(60), handle).await.unwrap().unwrap();
    assert_eq!(memory_of(&b).get("app").and_then(|entry| entry.prop("sha")).and_then(JsValue::as_str), Some(b.sha.as_str()), "새 문서 체크포인트의 sha에 묶이지 않는다");
}

#[tokio::test]
async fn 지금_근거_기준이_아닌_sha가_넘어오면_모으지_않는다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    let effects = script(&b, Mode::Answer(JEST.to_owned()));
    run(&b, effects.clone(), &"d".repeat(40), passed(), gate_tests(), 5_000).await;
    assert!(effects.calls.lock().unwrap().is_empty() && memory_of(&b).entries().is_empty());
}

#[tokio::test]
async fn 수거_실패는_근거도_통과도_아니고_알림이며_기록과_사이드카를_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    let tap = EventTap::open(&b.engine, &b.id).await;
    for (mode, timeout_ms, word) in [(Mode::Fail("컨테이너가 없습니다".to_owned()), 5_000, "컨테이너가 없습니다"), (Mode::Hang, 60, "끝나지 않았습니다")] {
        let effects = script(&b, mode);
        run(&b, effects, &b.sha, passed(), gate_tests(), timeout_ms).await;
        wait_until("알림", || tap.notices().iter().any(|text| text.contains(word))).await;
    }
    assert!(tap.notices().iter().all(|text| text.starts_with("[jangseung] 게이트가 남긴 시험 보고를 모으지 못해")));
    assert!(memory_of(&b).entries().is_empty());
    assert!(read_sidecar(&b.work).unwrap().is_none());
    assert_eq!(revision_of(&b), None);
}

#[tokio::test]
async fn 수거_작업이_패닉하면_알리고_세션과_기록은_그대로다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    let tap = EventTap::open(&b.engine, &b.id).await;
    run(&b, script(&b, Mode::Panic), &b.sha, passed(), gate_tests(), 5_000).await;
    wait_until("패닉 알림", || tap.notices().iter().any(|text| text.contains("중단"))).await;
    assert!(memory_of(&b).entries().is_empty());
}

#[tokio::test]
async fn 사이드카_자리가_링크면_쓰지_않고_알리며_메모리_기록은_남는다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let victim = b.work.join("victim.txt");
        std::fs::write(&victim, "원래 글").unwrap();
        std::fs::create_dir_all(b.work.join(".git/b-studio")).unwrap();
        let _ = std::fs::remove_file(sidecar_path(&b.work));
        symlink(&victim, sidecar_path(&b.work)).unwrap();
        let tap = EventTap::open(&b.engine, &b.id).await;
        run(&b, script(&b, Mode::Answer(JEST.to_owned())), &b.sha, passed(), gate_tests(), 5_000).await;
        wait_until("알림", || tap.notices().iter().any(|text| text.contains("링크"))).await;
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "원래 글");
    }
}

#[tokio::test]
async fn 종료_신호가_오면_수거를_버리고_아무것도_적거나_알리지_않는다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    let tap = EventTap::open(&b.engine, &b.id).await;
    let effects = script(&b, Mode::Hang);
    let (boot, shared) = b.engine.app.live_session(&b.id).unwrap();
    let handle = spawn_with_timeout(shared, boot, &b.id, effects.clone(), &b.sha, passed(), gate_tests(), 60_000);
    wait_until("수거 명령 시작", || !effects.calls.lock().unwrap().is_empty()).await;
    stop(&b.engine, &b.id).await;
    tokio::time::timeout(Duration::from_secs(60), handle).await.expect("취소로 끝나야 한다").unwrap();
    assert!(memory_of(&b).entries().is_empty());
    assert!(!tap.notices().iter().any(|text| text.contains("시험 보고")), "{:?}", tap.notices());
}

#[tokio::test]
async fn sha_모양이_아니면_모으지_않고_알린다() {
    let _serial = SERIAL.lock().await;
    let b = booted().await;
    let tap = EventTap::open(&b.engine, &b.id).await;
    let effects = script(&b, Mode::Answer(JEST.to_owned()));
    run(&b, effects.clone(), "HEAD", passed(), gate_tests(), 5_000).await;
    wait_until("알림", || tap.notices().iter().any(|text| text.contains("sha"))).await;
    assert!(effects.calls.lock().unwrap().is_empty());
}
