//! 엔진의 가변 Git 기억·studio.yaml 갈아 끼우기·공용 notice·저장 예약 도우미(`LiveBoot::remember_git`·`reload_project`, `session_effects`, H6a-1, ADR-297, #1657)를 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다.
//!
//! 진짜 세션 + 가짜 docker(`vectors/boot-fake-docker.sh`)로 세션만 만들고(켜지 않는다) 그 세션의 켜기 값(`EngineApp::live_session`)에 새 함수를 부른다.
//! 모든 폴더는 임시 폴더다. 진짜 docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다.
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

// ═════════════════════════ remember_git ═════════════════════════

#[tokio::test]
async fn remember_git은_기억을_바꾸고_저장을_예약하고_원격_주소는_그대로_둔다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let first = boot.git_memory().expect("만들 때 기억한 Git");
    assert_eq!(world.stored(&session.id)["git"]["lastCheckpoint"], first.last_checkpoint);

    let done = boot.remember_git(&shared, &session.id, Some("abc123"), Some("main"), None);
    assert!(done.remembered);
    done.persist.expect("저장 예약").await.unwrap();
    let after = boot.git_memory().unwrap();
    assert_eq!((after.branch.as_str(), after.last_checkpoint.as_str()), ("main", "abc123"));
    assert_eq!(after.origin_url, first.origin_url, "원격 주소는 그대로");
    let stored = world.stored(&session.id);
    assert_eq!(stored["git"]["branch"], "main");
    assert_eq!(stored["git"]["lastCheckpoint"], "abc123", "갱신은 저장 파일에 실려야 한다");
    // 받아 둔 복제본은 기억이 바뀌어도 그대로다
    assert_ne!(first.last_checkpoint, "abc123");

    // b-studio가 방금 만든 커밋·복원 대상을 알면 지금 HEAD를 다시 읽은 값이 아니라 그것을 기억한다
    let done = boot.remember_git(&shared, &session.id, Some("head-now"), Some("main"), Some("created-sha"));
    done.persist.unwrap().await.unwrap();
    assert_eq!(boot.git_memory().unwrap().last_checkpoint, "created-sha");
    assert_eq!(world.stored(&session.id)["git"]["lastCheckpoint"], "created-sha");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn remember_git은_읽지_못했거나_분리된_head면_기억도_저장도_하지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let before = boot.git_memory();
    let file = world.work_dir(&session.id).join(".git/b-studio/session.json");
    let bytes = std::fs::read(&file).unwrap();
    for (label, head, branch, created) in [("HEAD를 읽지 못함", None, Some("main"), Some("c")), ("분리된 HEAD", Some("abc"), None, Some("c")), ("빈 HEAD", Some(""), Some("main"), None)] {
        let done = boot.remember_git(&shared, &session.id, head, branch, created);
        assert!(!done.remembered, "{label}");
        assert!(done.persist.is_none(), "{label}: 기억하지 않았는데 저장을 예약했다");
        assert_eq!(boot.git_memory(), before, "{label}: 기억이 바뀌었다");
    }
    assert_eq!(std::fs::read(&file).unwrap(), bytes, "기억하지 않았는데 저장 파일이 바뀌었다");
    stop(&engine, &session.id).await;
}

/// 원격 주소를 기억한 세션(git 폴더에서 연 세션)은 기억을 바꿔도 그 주소를 지킨다
#[tokio::test]
async fn remember_git은_기억한_원격_주소를_지킨다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let project = world.projects.join("demo");
    for args in [&["init", "-q", "-b", "main"][..], &["add", "-A"], &["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "x"], &["remote", "add", "origin", "https://example.invalid/demo.git"]] {
        let out = std::process::Command::new("git").arg("-C").arg(&project).args(args).env("HOME", &world.home).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let first = boot.git_memory().expect("기억");
    assert!(first.origin_url.is_some(), "시험의 전제: 원격 주소를 기억한 세션이어야 한다: {first:?}");
    boot.remember_git(&shared, &session.id, Some("zzz"), Some("main"), None).persist.unwrap().await.unwrap();
    assert_eq!(boot.git_memory().unwrap().origin_url, first.origin_url);
    assert_eq!(world.stored(&session.id)["git"]["originUrl"], first.origin_url.clone().unwrap());
    stop(&engine, &session.id).await;
}

// ═════════════════════════ reload_project ═════════════════════════

#[tokio::test]
async fn reload_project는_다시_읽은_값으로_갈아_끼우고_받아_둔_값은_그대로다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let old = boot.project();
    assert_eq!(project_name(&old), "demo");
    std::fs::write(world.work_dir(&session.id).join("studio.yaml"), RELOADED_YAML).unwrap();
    let tap = EventTap::open(&engine, &session.id).await;
    assert!(boot.reload_project(&shared, &session.id).await);
    assert_eq!(project_name(&boot.project()), "renamed");
    assert_eq!(project_name(&old), "demo", "받아 둔 값은 바뀌지 않는다");
    assert_eq!(tap.notices(), Vec::<String>::new(), "읽었으면 알리지 않는다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn reload_project는_못_읽으면_옛_값을_두고_알린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let old = boot.project();
    let tap = EventTap::open(&engine, &session.id).await;
    let yaml = world.work_dir(&session.id).join("studio.yaml");

    // 형식 오류: 항목이 줄마다 `  - `로 이어진다(SpecError.message)
    std::fs::write(&yaml, "version: 1\nname: 5\n").unwrap();
    assert!(!boot.reload_project(&shared, &session.id).await);
    assert!(Arc::ptr_eq(&old, &boot.project()), "옛 값을 그대로 둔다");
    // 파일이 없다
    std::fs::remove_file(&yaml).unwrap();
    assert!(!boot.reload_project(&shared, &session.id).await);
    assert!(Arc::ptr_eq(&old, &boot.project()));
    wait_until("알림 둘", || tap.notices().len() == 2).await;
    let notices = tap.notices();
    for text in &notices {
        assert!(text.starts_with("studio.yaml을 다시 읽지 못해 이전 설정으로 계속합니다: "), "{text}");
    }
    assert!(notices[0].contains("\n  - "), "형식 오류의 항목: {}", notices[0]);
    // 알림은 이벤트 기록에 쌓여 새로 구독한 쪽도 본다
    let late = EventTap::open(&engine, &session.id).await;
    assert!(late.text().contains("studio.yaml을 다시 읽지 못해"), "기록에 쌓이지 않았다");
    stop(&engine, &session.id).await;
}

/// 다시 읽은 값이 켜기 거름에 걸려도 값은 갈아 끼운다(거름은 다음 실행 열기가 본다). 켜기 거름은 시크릿 선언을 거절한다. 세션 중에 들어온 선언은 거름이 보지 않으므로
/// 체크포인트와 게이트의 누출 검사가 그 시점의 선언을 따로 다시 읽어 막는다(ADR-356)
#[tokio::test]
async fn reload_project는_거름에_걸리는_값도_갈아_끼우고_거름은_시크릿_선언을_거절한다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    assert!(screen_project(&boot.project(), &BootRequest { services: None }).is_ok(), "시험의 전제: 처음 값은 거름을 지난다");
    let dir = world.work_dir(&session.id);
    std::fs::write(dir.join("studio.yaml"), format!("{STUDIO_YAML}secrets:\n  API_KEY:\n    services: [app]\n")).unwrap();
    std::fs::write(dir.join("compose.yaml"), "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n    environment:\n      API_KEY: \"${API_KEY}\"\n").unwrap();
    assert!(boot.reload_project(&shared, &session.id).await, "값은 갈아 끼운다");
    let reasons = screen_project(&boot.project(), &BootRequest { services: None }).expect_err("거름은 시크릿 선언을 거절해야 한다");
    assert!(reasons.iter().any(|reason| reason.contains("시크릿 선언")), "{reasons:?}");
    stop(&engine, &session.id).await;
}

// ═════════════════════════ 공용 도우미 ═════════════════════════

#[tokio::test]
async fn emit_notice는_notice를_같은_키_순서로_기록하고_없는_세션이면_하지_않는다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let (_boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let tap = EventTap::open(&engine, &session.id).await;
    assert_eq!(emit_notice(&shared, &session.id, "안녕 알림"), Ok(true));
    wait_until("알림", || tap.text().contains("안녕 알림")).await;
    assert!(tap.text().contains("data: {\"type\":\"notice\",\"text\":\"안녕 알림\",\"at\":\""), "키 순서가 Node와 다르다: {}", tap.text());
    assert_eq!(emit_notice(&shared, "no-such-session", "x"), Ok(false));
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn schedule_persist는_실행_환경_안에서는_작업을_돌려주고_밖에서는_바로_쓴다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    let file = world.work_dir(&session.id).join(".git/b-studio/session.json");
    std::fs::remove_file(&file).unwrap();
    schedule_persist(&boot, &shared, &session.id).expect("실행 환경 안이면 작업을 돌려준다").await.unwrap();
    assert!(file.exists(), "저장 파일이 다시 쓰여야 한다");
    std::fs::remove_file(&file).unwrap();
    let (boot2, shared2, id) = (boot.clone(), shared.clone(), session.id.clone());
    let outside = std::thread::spawn(move || schedule_persist(&boot2, &shared2, &id).is_none()).join().unwrap();
    assert!(outside, "실행 환경 밖에서는 작업을 돌려주지 않고 바로 쓴다");
    assert!(file.exists());
    stop(&engine, &session.id).await;
}
