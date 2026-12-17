//! 실행 닫기의 되돌리기 순서(`close_revert::revert_run`·`EngineRevertEffects`, H6a-2, ADR-298, #1659)를 진짜 git으로 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다.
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


use jangseung_server::engine::close_revert::{revert_run, EngineRevertEffects, Reverted, RevertOptions, REQUIREMENTS_KEPT_NOTICE};
use jangseung_session::git_realign::RevertTail;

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

fn effects(engine: &Engine, session: &Session) -> EngineRevertEffects {
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    EngineRevertEffects::new(boot, shared, &session.id)
}

async fn revert(engine: &Engine, session: &Session, options: RevertOptions) -> Result<Reverted, String> {
    revert_run(&effects(engine, session), &options).await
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

fn backup_dirs(world: &World, id: &str) -> Vec<PathBuf> {
    let dir = world.work_dir(id).join(".git/b-studio/discarded");
    match std::fs::read_dir(&dir) {
        Ok(entries) => entries.map(|entry| entry.unwrap().path()).collect(),
        Err(_) => Vec::new(),
    }
}

// ═════════════════════════ 진짜 git ═════════════════════════

#[tokio::test]
async fn 바뀐_문서는_체크포인트로_지키고_나머지는_보관본을_남기고_버린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    let first_memory = engine.app.live_session(&session.id).unwrap().0.git_memory().unwrap();
    assert_eq!(first_memory.last_checkpoint, first, "시험의 전제: 기억은 첫 체크포인트다");
    write(&work.join("docs/a.md"), "문서\n");
    write(&work.join("app/readme.txt"), "바뀐 데모\n");
    write(&work.join("app/new.txt"), "새 파일\n");
    let tap = EventTap::open(&engine, &session.id).await;

    let done = revert(&engine, &session, RevertOptions::default()).await.expect("되돌리기");

    // 문서는 체크포인트로 남고 나머지는 버려졌다
    assert_eq!(done.kept_docs, ["docs/a.md"]);
    assert_eq!(done.files, ["app/new.txt", "app/readme.txt"], "버려진 파일(문서는 지켜졌으므로 들지 않는다)");
    assert!(done.patch.contains("바뀐 데모"));
    assert!(done.backup.is_some(), "버린 변경의 보관본");
    assert_eq!(done.next, RevertTail::RestartServices);
    assert!(!done.database_touched);
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n");
    assert!(!work.join("app/new.txt").exists());
    assert_eq!(std::fs::read_to_string(work.join("docs/a.md")).unwrap(), "문서\n");
    // HEAD는 문서 체크포인트(첫 체크포인트 위의 커밋 하나)다
    let docs_sha = head_sha(&world, &session.id);
    assert_ne!(docs_sha, first);
    assert_eq!(git(&world, &work, &["rev-parse", "HEAD~1"]).trim(), first);
    assert_eq!(git(&world, &work, &["show", "--name-only", "--format=%B", "HEAD"]).lines().filter(|line| line.contains("docs/")).collect::<Vec<_>>(), ["docs/a.md"]);
    assert!(git(&world, &work, &["show", "--format=%B", "-s", "HEAD"]).contains("지키기"), "메시지");
    // 기억·스냅샷·저장 파일·이벤트가 모두 문서 체크포인트를 가리킨다
    let (boot, _) = engine.app.live_session(&session.id).unwrap();
    assert_eq!(boot.git_memory().unwrap().last_checkpoint, docs_sha);
    assert_eq!(snapshot_first_sha(&engine, &session.id), docs_sha);
    assert_eq!(world.stored(&session.id)["git"]["lastCheckpoint"], docs_sha, "기억은 저장 파일에도 실려야 한다");
    wait_until("docs_checkpoint 이벤트", || tap.frames().iter().any(|frame| frame["type"] == "docs_checkpoint")).await;
    let frame = tap.frames().into_iter().find(|frame| frame["type"] == "docs_checkpoint").unwrap();
    assert_eq!(frame["checkpoint"]["sha"], docs_sha);
    assert_eq!(frame["checkpoint"]["files"], serde_json::json!(["docs/a.md"]));
    // 보관본에는 버린 파일이 든다
    assert_eq!(backup_dirs(&world, &session.id).len(), 1);
    stop(&engine, &session.id).await;
}

// ── 세션 중에 선언한 시크릿(#1862): 이 엔진은 시크릿 값을 쥐지 않아 찾을 수 없다. 그 시점에 선언이 있거나 읽지 못하면 문서를 체크포인트로 남기지 않는다 ──

/// 지어낸 시크릿 값(8자 이상)
const FAKE_SECRET: &str = "pk_test_fake_1862_qwerty";

fn studio_yaml_with_secret() -> String {
    format!("{STUDIO_YAML}secrets:\n  PAYMENT_KEY:\n    services: [app]\n")
}

/// 작업 복사본 저장소의 모든 커밋(모든 ref와 reflog)의 내용
fn every_committed_text(world: &World, work: &std::path::Path) -> String {
    git(world, work, &["log", "--all", "--reflog", "-p", "--no-color"])
}

/// 문서를 체크포인트로 남기지 않고 보관본으로만 남겼는지 본다: 문서 체크포인트 없음·값이 어느 커밋에도 없음·HEAD 그대로·문서는 보관본에 있음·알림
async fn assert_docs_kept_out(world: &World, engine: &Engine, session: &Session, tap: &EventTap, done: &Reverted, first: &str) {
    let work = world.work_dir(&session.id);
    assert!(done.kept_docs.is_empty(), "문서 체크포인트를 남기면 안 됩니다: {:?}", done.kept_docs);
    assert!(done.files.contains(&"docs/a.md".to_owned()), "문서는 보관본을 남기고 버렸다: {:?}", done.files);
    assert_eq!(head_sha(world, &session.id), first, "HEAD는 그대로다");
    assert!(!every_committed_text(world, &work).contains(FAKE_SECRET), "시크릿 값이 커밋에 들어갔다");
    assert_eq!(backup_dirs(world, &session.id).len(), 1, "보관본");
    assert!(!work.join("docs/a.md").exists());
    wait_until("시크릿 알림", || tap.notices().iter().any(|text| text.contains("시크릿") && text.contains("보관본"))).await;
    assert!(tap.notices().iter().all(|text| !text.contains(FAKE_SECRET)));
    assert!(!tap.frames().iter().any(|frame| frame["type"] == "docs_checkpoint"));
    let _ = engine;
}

#[tokio::test]
async fn 세션_중에_작업_복사본이_시크릿을_선언하면_바뀐_문서를_체크포인트로_남기지_않고_보관본으로만_남긴다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    write(&work.join("studio.yaml"), &studio_yaml_with_secret());
    write(&work.join("docs/a.md"), &format!("결제 키: {FAKE_SECRET}\n"));
    let tap = EventTap::open(&engine, &session.id).await;

    let done = revert(&engine, &session, RevertOptions::default()).await.expect("되돌리기");

    assert_docs_kept_out(&world, &engine, &session, &tap, &done, &first).await;
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 마지막_체크포인트가_시크릿을_선언하면_작업_복사본에서_지워도_바뀐_문서를_체크포인트로_남기지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    // 게이트를 지난 저장이 시크릿 선언을 체크포인트에 남긴 것처럼: 선언을 커밋하고 기억을 그 커밋으로 옮긴다
    write(&work.join("studio.yaml"), &studio_yaml_with_secret());
    let declared = commit_all(&world, &work, "시크릿 선언");
    let (boot, shared) = engine.app.live_session(&session.id).unwrap();
    boot.remember_git(&shared, &session.id, Some(&declared), Some("main"), Some(&declared));
    // 작업 복사본에서만 선언을 지운다
    write(&work.join("studio.yaml"), STUDIO_YAML);
    write(&work.join("docs/a.md"), &format!("결제 키: {FAKE_SECRET}\n"));
    let tap = EventTap::open(&engine, &session.id).await;

    let done = revert(&engine, &session, RevertOptions::default()).await.expect("되돌리기");

    assert_docs_kept_out(&world, &engine, &session, &tap, &done, &declared).await;
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 작업_복사본의_studio_yaml이_밖을_가리키는_링크면_모르는_것으로_보고_바뀐_문서를_체크포인트로_남기지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    let outside = world.root.join("outside-studio.yaml");
    std::fs::write(&outside, STUDIO_YAML).unwrap();
    std::fs::remove_file(work.join("studio.yaml")).unwrap();
    std::os::unix::fs::symlink(&outside, work.join("studio.yaml")).unwrap();
    write(&work.join("docs/a.md"), &format!("결제 키: {FAKE_SECRET}\n"));
    let tap = EventTap::open(&engine, &session.id).await;

    let done = revert(&engine, &session, RevertOptions::default()).await.expect("되돌리기");

    assert_docs_kept_out(&world, &engine, &session, &tap, &done, &first).await;
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), STUDIO_YAML, "링크 너머는 그대로다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 읽기만_요청의_위반은_문서도_보관본으로만_남기고_체크포인트를_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    write(&work.join("docs/a.md"), "문서\n");
    write(&work.join("app/new.txt"), "새 파일\n");
    let done = revert(&engine, &session, RevertOptions { read_only: true, ..RevertOptions::default() }).await.unwrap();
    assert!(done.kept_docs.is_empty());
    assert_eq!(done.files, ["app/new.txt", "docs/a.md"]);
    assert_eq!(head_sha(&world, &session.id), first, "문서 체크포인트를 만들지 않았다");
    assert!(!work.join("docs/a.md").exists());
    assert_eq!(engine.app.live_session(&session.id).unwrap().0.git_memory().unwrap().last_checkpoint, first);
    assert_eq!(backup_dirs(&world, &session.id).len(), 1);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 요구사항_문서는_체크포인트로_남기지_않고_보관본으로만_남기고_알린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join("docs/requirements.md"), "# 요구사항\n\n- 위조한 검증 기록\n");
    write(&work.join("docs/a.md"), "문서\n");
    let tap = EventTap::open(&engine, &session.id).await;
    let done = revert(&engine, &session, RevertOptions::default()).await.unwrap();
    assert_eq!(done.kept_docs, ["docs/a.md"], "요구사항 문서만 빠진다");
    assert!(done.files.contains(&"docs/requirements.md".to_owned()), "버려진 파일에 든다: {:?}", done.files);
    assert!(!work.join("docs/requirements.md").exists(), "discard가 버렸다");
    assert!(work.join("docs/a.md").exists());
    let tree = git(&world, &work, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(!tree.lines().any(|line| line == "docs/requirements.md"), "체크포인트에 들어가지 않았다");
    // 보관본에는 남는다
    let kept = backup_dirs(&world, &session.id);
    assert_eq!(kept.len(), 1);
    let listing = std::process::Command::new("grep").arg("-rl").arg("위조한 검증 기록").arg(&kept[0]).output().unwrap();
    assert!(!listing.stdout.is_empty(), "보관본에 요구사항 문서가 없다");
    wait_until("알림", || tap.notices().iter().any(|text| text == REQUIREMENTS_KEPT_NOTICE)).await;
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 요구사항_문서의_대소문자_다른_이름도_체크포인트로_남기지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join("docs/Requirements.md"), "대문자\n");
    write(&work.join("docs/a.md"), "문서\n");
    let done = revert(&engine, &session, RevertOptions::default()).await.unwrap();
    assert_eq!(done.kept_docs, ["docs/a.md"]);
    let tree = git(&world, &work, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(!tree.to_lowercase().contains("requirements.md"), "{tree}");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 터미널이_끼워_넣은_커밋은_보관본을_남기고_기억한_체크포인트로_되돌린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    write(&work.join("app/injected.txt"), "끼워 넣음\n");
    git(&world, &work, &["add", "-A"]);
    git(&world, &work, &["commit", "-q", "-m", "터미널이 만든 커밋"]);
    write(&work.join("app/readme.txt"), "또 바뀜\n");
    assert_ne!(head_sha(&world, &session.id), first);
    let done = revert(&engine, &session, RevertOptions::default()).await.unwrap();
    assert_eq!(head_sha(&world, &session.id), first, "기억한 체크포인트로 돌아갔다");
    assert_eq!(git(&world, &work, &["symbolic-ref", "--short", "HEAD"]).trim(), "main");
    assert!(!work.join("app/injected.txt").exists());
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n");
    assert!(done.files.contains(&"app/injected.txt".to_owned()) && done.files.contains(&"app/readme.txt".to_owned()), "{:?}", done.files);
    assert!(done.kept_docs.is_empty(), "맞추면서 이미 되돌렸다: 문서 지키기는 하지 않는다");
    assert!(done.backup.is_some());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 다른_브랜치로_옮겨_간_작업_복사본도_기억한_브랜치로_되돌린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    let branch = git(&world, &work, &["symbolic-ref", "--short", "HEAD"]).trim().to_owned();
    git(&world, &work, &["checkout", "-q", "-b", "other"]);
    write(&work.join("app/other.txt"), "다른 브랜치\n");
    git(&world, &work, &["add", "-A"]);
    git(&world, &work, &["commit", "-q", "-m", "다른 브랜치"]);
    revert(&engine, &session, RevertOptions::default()).await.unwrap();
    assert_eq!(git(&world, &work, &["symbolic-ref", "--short", "HEAD"]).trim(), branch);
    assert_eq!(head_sha(&world, &session.id), first);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 바뀐_것이_없으면_아무것도_하지_않고_끝난다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let first = head_sha(&world, &session.id);
    let done = revert(&engine, &session, RevertOptions::default()).await.unwrap();
    assert_eq!(done.next, RevertTail::Nothing);
    assert!(done.files.is_empty() && done.kept_docs.is_empty());
    assert_eq!(head_sha(&world, &session.id), first);
    assert!(backup_dirs(&world, &session.id).is_empty());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 되돌린_파일에_studio_yaml이_있으면_project를_다시_읽는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let (boot, _) = engine.app.live_session(&session.id).unwrap();
    let before = boot.project();
    write(&work.join("studio.yaml"), RELOADED_YAML);
    let done = revert(&engine, &session, RevertOptions::default()).await.unwrap();
    assert!(done.files.contains(&"studio.yaml".to_owned()), "{:?}", done.files);
    assert_eq!(std::fs::read_to_string(work.join("studio.yaml")).unwrap(), STUDIO_YAML, "생성 파일도 되돌렸다");
    assert!(!Arc::ptr_eq(&before, &boot.project()), "project를 다시 읽어 갈아 끼웠다");
    assert_eq!(project_name(&boot.project()), "demo");
    stop(&engine, &session.id).await;
}

// ═════════════════════════ 지우는 코드: 링크 너머 ═════════════════════════

/// 작업 복사본 밖의 폴더(링크가 가리킬 곳). 파일 이름과 내용을 적어 두고 끝에 그대로인지 본다
struct Outside {
    dir: PathBuf,
}

impl Outside {
    fn new(world: &World) -> Outside {
        let dir = world.root.join("outside");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("victim.txt"), "지우면 안 되는 파일\n").unwrap();
        std::fs::write(dir.join("sub/deep.txt"), "깊은 파일\n").unwrap();
        std::fs::write(dir.join("secret.md"), "비밀 문서\n").unwrap();
        Outside { dir }
    }

    fn assert_intact(&self) {
        assert_eq!(std::fs::read_to_string(self.dir.join("victim.txt")).unwrap(), "지우면 안 되는 파일\n");
        assert_eq!(std::fs::read_to_string(self.dir.join("sub/deep.txt")).unwrap(), "깊은 파일\n");
        assert_eq!(std::fs::read_to_string(self.dir.join("secret.md")).unwrap(), "비밀 문서\n");
    }
}

#[tokio::test]
async fn 작업_복사본_안의_폴더_링크_너머는_지워지지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let outside = Outside::new(&world);
    std::os::unix::fs::symlink(&outside.dir, work.join("app/linkdir")).unwrap();
    std::os::unix::fs::symlink(outside.dir.join("sub"), work.join("linksub")).unwrap();
    write(&work.join("app/new.txt"), "새 파일\n");
    let done = revert(&engine, &session, RevertOptions::default()).await.unwrap();
    outside.assert_intact();
    assert!(!work.join("app/linkdir").exists() && std::fs::symlink_metadata(work.join("app/linkdir")).is_err(), "링크 자신은 치워졌다");
    assert!(std::fs::symlink_metadata(work.join("linksub")).is_err());
    assert!(!work.join("app/new.txt").exists());
    assert!(done.files.contains(&"app/linkdir".to_owned()) || done.files.iter().any(|file| file.starts_with("app/linkdir")), "{:?}", done.files);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 파일이_링크로_바뀌어도_링크_너머는_바뀌지_않고_원래_파일로_돌아온다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let outside = Outside::new(&world);
    std::fs::remove_file(work.join("app/readme.txt")).unwrap();
    std::os::unix::fs::symlink(outside.dir.join("victim.txt"), work.join("app/readme.txt")).unwrap();
    revert(&engine, &session, RevertOptions::default()).await.unwrap();
    outside.assert_intact();
    let meta = std::fs::symlink_metadata(work.join("app/readme.txt")).unwrap();
    assert!(meta.is_file(), "일반 파일로 돌아왔다");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 폴더가_링크로_바뀌어도_링크_너머는_지워지지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let outside = Outside::new(&world);
    // 추적하던 폴더(app)를 지우고 바깥을 가리키는 링크로 바꾼다
    std::fs::remove_dir_all(work.join("app")).unwrap();
    std::os::unix::fs::symlink(&outside.dir, work.join("app")).unwrap();
    revert(&engine, &session, RevertOptions::default()).await.unwrap();
    outside.assert_intact();
    assert!(std::fs::symlink_metadata(work.join("app")).unwrap().is_dir(), "일반 폴더로 돌아왔다");
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "데모\n");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 문서_자리의_링크는_링크_너머의_내용을_체크포인트에_담지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let outside = Outside::new(&world);
    std::fs::create_dir_all(work.join("docs")).unwrap();
    std::os::unix::fs::symlink(outside.dir.join("secret.md"), work.join("docs/evil.md")).unwrap();
    revert(&engine, &session, RevertOptions::default()).await.unwrap();
    outside.assert_intact();
    let leaked = std::process::Command::new("git").arg("-C").arg(&work).args(["grep", "-q", "비밀 문서", "HEAD"]).env("HOME", &world.home).status().unwrap();
    assert!(!leaked.success(), "링크 너머의 내용이 체크포인트에 들어갔다");
    stop(&engine, &session.id).await;
}

// ═════════════════════════ 실패 ═════════════════════════

#[tokio::test]
async fn 보관본을_쓰지_못하면_버리지_않고_오류로_끝난다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    // 보관본 폴더 자리에 파일을 놓아 만들 수 없게 한다
    std::fs::create_dir_all(work.join(".git/b-studio")).unwrap();
    std::fs::write(work.join(".git/b-studio/discarded"), "막는 파일").unwrap();
    write(&work.join("app/readme.txt"), "바뀐 데모\n");
    write(&work.join("app/new.txt"), "새 파일\n");
    let error = revert(&engine, &session, RevertOptions::default()).await.unwrap_err();
    assert!(!error.is_empty());
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "바뀐 데모\n", "보관본을 못 썼으면 되돌리지 않는다");
    assert!(work.join("app/new.txt").exists());
    assert_eq!(head_sha(&world, &session.id), first);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 맞추면서_보관본을_쓰지_못해도_되돌리지_않고_오류로_끝난다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join("app/injected.txt"), "끼워 넣음\n");
    git(&world, &work, &["add", "-A"]);
    git(&world, &work, &["commit", "-q", "-m", "터미널이 만든 커밋"]);
    let moved = head_sha(&world, &session.id);
    std::fs::create_dir_all(work.join(".git/b-studio")).unwrap();
    std::fs::write(work.join(".git/b-studio/discarded"), "막는 파일").unwrap();
    let error = revert(&engine, &session, RevertOptions::default()).await.unwrap_err();
    assert!(!error.is_empty());
    assert_eq!(head_sha(&world, &session.id), moved, "되돌리지 않았다");
    assert!(work.join("app/injected.txt").exists());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 문서_커밋은_기억한_체크포인트가_아닌_head_위에는_만들지_않는다() {
    use jangseung_server::engine::close_revert::RevertEffects;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    write(&work.join("docs/a.md"), "문서\n");
    let fx = effects(&engine, &session);
    let error = fx.commit_docs(&["docs/a.md".to_owned()], "0000000000000000000000000000000000000000").await.unwrap_err();
    assert!(error.contains("움직였습니다"), "{error}");
    assert_eq!(head_sha(&world, &session.id), first, "커밋하지 않았다");
    let made = fx.commit_docs(&["docs/a.md".to_owned()], &first).await.unwrap().expect("체크포인트");
    assert_eq!(made["files"], serde_json::json!(["docs/a.md"]));
    stop(&engine, &session.id).await;
}

/// #1879: 문서 지키기의 커밋도 선언을 읽기 전에 잡은 studio.yaml의 지문이 커밋 직전에 달라졌으면 커밋하지 않는다
#[tokio::test]
async fn 문서_커밋은_선언을_읽기_전에_잡은_지문이_달라졌으면_커밋하지_않는다() {
    use jangseung_io::checkpoint_local::BASIS_CHANGED_REFUSED;
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    write(&work.join("docs/a.md"), "문서\n");
    let fx = effects(&engine, &session);
    let (print, stamp) = fx.spec_basis().await.expect("지문");
    // 내용은 그대로 다시 쓴다: 선언을 바꿨다 되돌려도 변경 시각은 남는다
    std::fs::write(work.join("studio.yaml"), std::fs::read(work.join("studio.yaml")).unwrap()).unwrap();
    let error = fx.commit_docs_with_basis(&["docs/a.md".to_owned()], &first, print, stamp).await.unwrap_err();
    assert_eq!(error, BASIS_CHANGED_REFUSED);
    assert_eq!(head_sha(&world, &session.id), first, "커밋하지 않았다");
    let (print, stamp) = fx.spec_basis().await.expect("지문");
    let made = fx.commit_docs_with_basis(&["docs/a.md".to_owned()], &first, print, stamp).await.unwrap().expect("체크포인트");
    assert_eq!(made["files"], serde_json::json!(["docs/a.md"]));
    stop(&engine, &session.id).await;
}

// ═════════════════════════ 진짜 TS와 견줌 ═════════════════════════

const VECTORS: &str = include_str!("vectors/close-revert-vectors.json");

/// 폴더 안의 모든 항목(상대 경로 → { content: base64 | `link:<대상>`, exec }). `skip`은 건너뛸 최상위 이름
fn walk(root: &std::path::Path, skip: &[&str]) -> Value {
    use base64::Engine as _;
    use std::os::unix::fs::PermissionsExt;
    let mut out = serde_json::Map::new();
    fn visit(root: &std::path::Path, relative: &str, skip: &[&str], out: &mut serde_json::Map<String, Value>) {
        let mut names: Vec<String> = std::fs::read_dir(root.join(relative)).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for name in names {
            let child = if relative.is_empty() { name.clone() } else { format!("{relative}/{name}") };
            if relative.is_empty() && skip.contains(&name.as_str()) {
                continue;
            }
            let full = root.join(&child);
            let meta = std::fs::symlink_metadata(&full).unwrap();
            if meta.file_type().is_symlink() {
                out.insert(child, serde_json::json!({ "content": format!("link:{}", std::fs::read_link(&full).unwrap().to_string_lossy()), "exec": false }));
            } else if meta.is_dir() {
                visit(root, &child, skip, out);
            } else {
                let content = base64::engine::general_purpose::STANDARD.encode(std::fs::read(&full).unwrap());
                out.insert(child, serde_json::json!({ "content": content, "exec": meta.permissions().mode() & 0o111 != 0 }));
            }
        }
    }
    visit(root, "", skip, &mut out);
    Value::Object(out)
}

fn apply_step(world: &World, work: &std::path::Path, step: &Value, branch: &str) {
    use base64::Engine as _;
    use std::os::unix::fs::PermissionsExt;
    let at = |key: &str| work.join(step[key].as_str().unwrap());
    match step["op"].as_str().unwrap() {
        "write" => {
            let path = at("path");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let _ = std::fs::remove_file(&path);
            match step.get("base64").and_then(Value::as_str) {
                Some(encoded) => std::fs::write(&path, base64::engine::general_purpose::STANDARD.decode(encoded).unwrap()).unwrap(),
                None => std::fs::write(&path, step["content"].as_str().unwrap_or("")).unwrap(),
            }
            if let Some(mode) = step.get("mode").and_then(Value::as_str) {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(u32::from_str_radix(mode, 8).unwrap())).unwrap();
            }
        }
        "link" => {
            let path = at("path");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(step["target"].as_str().unwrap(), path).unwrap();
        }
        "rm" => {
            let path = at("path");
            if std::fs::symlink_metadata(&path).map(|meta| meta.is_dir()).unwrap_or(false) {
                std::fs::remove_dir_all(path).unwrap();
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
        "chmod" => std::fs::set_permissions(at("path"), std::fs::Permissions::from_mode(u32::from_str_radix(step["mode"].as_str().unwrap(), 8).unwrap())).unwrap(),
        "future" => {
            let later = std::time::SystemTime::now() + Duration::from_secs(3600);
            let file = std::fs::File::options().write(true).open(at("path")).unwrap();
            file.set_modified(later).unwrap();
        }
        "git" => {
            let args: Vec<String> = step["args"].as_array().unwrap().iter().map(|arg| arg.as_str().unwrap().replace("@BRANCH@", branch)).collect();
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            git(world, work, &refs);
        }
        other => panic!("모르는 단계: {other}"),
    }
}

#[tokio::test]
async fn 진짜_ts가_같은_저장소_상태에서_낸_값과_같다() {
    let _serial = SERIAL.lock().await;
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    assert!(cases.len() >= 20, "벡터 사례 수: {}", cases.len());
    let mut mismatches: Vec<String> = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let (world, engine, session) = fresh().await;
        let work = world.work_dir(&session.id);
        git(&world, &work, &["config", "core.ignorecase", "false"]);
        git(&world, &work, &["config", "core.precomposeunicode", "false"]);
        let first = head_sha(&world, &session.id);
        let branch = git(&world, &work, &["symbolic-ref", "--short", "HEAD"]).trim().to_owned();
        for step in case["steps"].as_array().unwrap() {
            apply_step(&world, &work, step, &branch);
        }
        let expected = &case["expected"];
        let tap = EventTap::open(&engine, &session.id).await;
        let (boot, _) = engine.app.live_session(&session.id).unwrap();
        let project_before = boot.project();
        let options = RevertOptions { read_only: case["readOnly"].as_bool().unwrap(), ..RevertOptions::default() };
        let done = revert(&engine, &session, options).await.unwrap_or_else(|error| panic!("{name}: {error}"));

        let want_events: Vec<String> = expected["events"].as_array().unwrap().iter().map(|event| event.as_str().unwrap().to_owned()).collect();
        wait_until(&format!("{name}: 이벤트"), || event_lines(&tap).len() >= want_events.len()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let head = head_sha(&world, &session.id);
        let (backup_meta, backup_tree) = match &done.backup {
            Some(backup) => {
                let dir = work.join(".git/b-studio/discarded").join(backup["id"].as_str().unwrap());
                let mut meta: Value = serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
                meta.as_object_mut().unwrap().remove("id");
                meta.as_object_mut().unwrap().remove("createdAt");
                (meta, walk(&dir, &["meta.json"]))
            }
            None => (Value::Null, Value::Null),
        };
        let docs_message = if done.kept_docs.is_empty() { Value::Null } else { Value::String(git(&world, &work, &["log", "-1", "--format=%B", &head])) };
        let docs_files = if done.kept_docs.is_empty() {
            Value::Null
        } else {
            let mut files: Vec<String> = git(&world, &work, &["show", "--name-only", "--format=", &head]).lines().filter(|line| !line.is_empty()).map(str::to_owned).collect();
            files.sort();
            serde_json::json!(files)
        };
        let next = match done.next {
            RevertTail::Nothing => "nothing",
            RevertTail::HostOnlyReport => "host_only_report",
            RevertTail::RestartServices => "restart_services",
        };
        let reloaded = !Arc::ptr_eq(&project_before, &boot.project());
        let memory = boot.git_memory().unwrap().last_checkpoint;
        let on_branch = std::process::Command::new("git").arg("-C").arg(&work).args(["symbolic-ref", "--short", "HEAD"]).env("HOME", &world.home).output().unwrap();
        let actual = serde_json::json!({
            "files": done.files,
            "patch": done.patch,
            "keptDocs": done.kept_docs,
            "hasBackup": done.backup.is_some(),
            "backupMeta": backup_meta,
            "backupTree": backup_tree,
            "next": next,
            "reload": reloaded,
            "events": event_lines(&tap),
            "commitsAboveFirst": git(&world, &work, &["rev-list", "--count", &format!("{first}..HEAD")]).trim().parse::<u64>().unwrap(),
            "docsCommitMessage": docs_message,
            "docsCommitFiles": docs_files,
            "memoryIsHead": memory == head,
            "memoryIsFirst": memory == first,
            "headBranchIsSession": on_branch.status.success() && String::from_utf8_lossy(&on_branch.stdout).trim() == branch,
            "worktree": walk(&work, &[".git"]),
            "status": git(&world, &work, &["status", "--porcelain=v1", "-uall"]),
        });
        for (key, want) in expected.as_object().unwrap() {
            if &actual[key] != want {
                mismatches.push(format!("{name}.{key}\n  TS:   {}\n  Rust: {}", short(want), short(&actual[key])));
            }
        }
        stop(&engine, &session.id).await;
    }
    assert!(mismatches.is_empty(), "진짜 TS와 다른 값 {}개:\n{}", mismatches.len(), mismatches.join("\n"));
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    if text.chars().count() > 700 {
        format!("{}…", text.chars().take(700).collect::<String>())
    } else {
        text
    }
}

/// `snapshot_sync` 뒤의 `notice`·`docs_checkpoint`를 글 한 줄씩으로(생성기의 `events`와 같은 꼴)
fn event_lines(tap: &EventTap) -> Vec<String> {
    let frames = tap.frames();
    let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
    frames[at + 1..]
        .iter()
        .filter_map(|frame| match frame["type"].as_str() {
            Some("notice") => Some(format!("notice:{}", frame["text"].as_str().unwrap_or(""))),
            Some("docs_checkpoint") => Some(format!("docs_checkpoint:{}", frame["checkpoint"]["files"].as_array().unwrap().iter().map(|file| file.as_str().unwrap()).collect::<Vec<_>>().join(","))),
            _ => None,
        })
        .collect()
}

// ═════════════════════════ 풀기(H6e-4, ADR-329): 진짜 git ═════════════════════════

use jangseung_server::engine::close_revert::{realign_before_run, realign_git, Realignment, RevertEffects};
use jangseung_server::engine::terminal_prompt::PromptHost;

fn staged(world: &World, work: &std::path::Path) -> Vec<String> {
    git(world, work, &["diff", "--cached", "--name-only"]).lines().map(str::to_owned).collect()
}

fn commit_all(world: &World, work: &std::path::Path, message: &str) -> String {
    git(world, work, &["add", "-A"]);
    git(world, work, &["commit", "-q", "-m", message]);
    git(world, work, &["rev-parse", "HEAD"]).trim().to_owned()
}

async fn memory_of(engine: &Engine, session: &Session) -> jangseung_server::engine::create_reads::GitMemory {
    engine.app.live_session(&session.id).unwrap().0.git_memory().expect("기억")
}

#[tokio::test]
async fn 열기_앞_맞추기는_에이전트가_만든_커밋을_풀어_내용을_변경으로_남긴다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    write(&work.join("app/agent.txt"), "에이전트가 만든 파일\n");
    write(&work.join("app/readme.txt"), "에이전트가 고친 데모\n");
    commit_all(&world, &work, "에이전트의 커밋");
    write(&work.join("app/second.txt"), "둘째 커밋의 파일\n");
    commit_all(&world, &work, "에이전트의 둘째 커밋");
    // 커밋 뒤에 더 고친 파일(스테이징 안 됨)과 새 파일
    write(&work.join("app/agent.txt"), "커밋 뒤에 또 고침\n");
    write(&work.join("app/untracked.txt"), "추적 안 함\n");
    let tap = EventTap::open(&engine, &session.id).await;

    realign_before_run(&effects(&engine, &session)).await.expect("풀기");

    assert_eq!(head_sha(&world, &session.id), first, "HEAD는 기억한 체크포인트로 돌아왔다");
    assert_eq!(git(&world, &work, &["symbolic-ref", "--short", "HEAD"]).trim(), "main");
    // 내용은 하나도 잃지 않았다(soft reset): 작업 트리와 스테이징 모두
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "에이전트가 고친 데모\n");
    assert_eq!(std::fs::read_to_string(work.join("app/agent.txt")).unwrap(), "커밋 뒤에 또 고침\n");
    assert_eq!(std::fs::read_to_string(work.join("app/untracked.txt")).unwrap(), "추적 안 함\n");
    let staged = staged(&world, &work);
    assert!(staged.contains(&"app/agent.txt".to_owned()) && staged.contains(&"app/readme.txt".to_owned()), "푼 커밋의 내용은 스테이징에 남는다: {staged:?}");
    assert!(backup_dirs(&world, &session.id).is_empty(), "풀기는 보관본을 만들지 않는다(버리는 것이 없다)");
    wait_until("알림", || tap.notices().iter().any(|text| text.contains("커밋 2개가 있어 풀었습니다"))).await;
    let host = engine.app.terminal_run_host(&session.id).await.unwrap();
    let notes = PromptHost::take_notes(&host);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("커밋 2개가 있어 풀었습니다") && notes[0].contains("터미널에서 git commit 하지 마세요"), "{notes:?}");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 병합_커밋을_만들었어도_조상이면_풀고_내용을_잃지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    git(&world, &work, &["checkout", "-q", "-b", "side"]);
    write(&work.join("app/side.txt"), "옆 가지\n");
    commit_all(&world, &work, "옆 가지의 커밋");
    git(&world, &work, &["checkout", "-q", "main"]);
    write(&work.join("app/main.txt"), "본 가지\n");
    commit_all(&world, &work, "본 가지의 커밋");
    git(&world, &work, &["merge", "-q", "--no-ff", "-m", "병합", "side"]);

    let done = realign_git(&effects(&engine, &session), &memory_of(&engine, &session).await, true).await.unwrap();

    assert!(matches!(done, Realignment::Unwound(count) if count >= 3), "{done:?}");
    assert_eq!(head_sha(&world, &session.id), first);
    assert_eq!(std::fs::read_to_string(work.join("app/side.txt")).unwrap(), "옆 가지\n");
    assert_eq!(std::fs::read_to_string(work.join("app/main.txt")).unwrap(), "본 가지\n");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 체크포인트를_고쳐_쓴_커밋은_조상이_아니라서_풀지_않고_보관본을_남기고_되돌린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    write(&work.join("app/amend.txt"), "고쳐 쓴 커밋의 파일\n");
    git(&world, &work, &["add", "-A"]);
    git(&world, &work, &["commit", "-q", "--amend", "-m", "체크포인트를 고쳐 씀"]);
    assert_ne!(head_sha(&world, &session.id), first);

    let done = realign_git(&effects(&engine, &session), &memory_of(&engine, &session).await, true).await.unwrap();

    let Realignment::Restored { which, outcome } = done else { panic!("{done:?}") };
    assert_eq!(which, "기록이 jangseung의 체크포인트보다 뒤로 되감기거나 고쳐짐");
    assert!(outcome.backup.is_some() && outcome.files.contains(&"app/amend.txt".to_owned()), "{outcome:?}");
    assert_eq!(head_sha(&world, &session.id), first);
    assert!(!work.join("app/amend.txt").exists());
    assert!(!backup_dirs(&world, &session.id).is_empty(), "보관본이 남았다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 분리된_head와_다른_브랜치는_조상이어도_풀지_않고_되돌린다() {
    let _serial = SERIAL.lock().await;
    for detached in [true, false] {
        let (world, engine, session) = fresh().await;
        let work = world.work_dir(&session.id);
        let first = head_sha(&world, &session.id);
        if detached {
            git(&world, &work, &["checkout", "-q", "--detach"]);
        } else {
            git(&world, &work, &["checkout", "-q", "-b", "other"]);
        }
        write(&work.join("app/x.txt"), "x\n");
        commit_all(&world, &work, "다른 곳의 커밋");

        let done = realign_git(&effects(&engine, &session), &memory_of(&engine, &session).await, true).await.unwrap();

        let Realignment::Restored { which, .. } = done else { panic!("detached={detached}: {done:?}") };
        assert_eq!(which.contains("커밋을 가리킴"), detached, "{which}");
        assert_eq!(head_sha(&world, &session.id), first);
        assert_eq!(git(&world, &work, &["symbolic-ref", "--short", "HEAD"]).trim(), "main");
        assert!(!work.join("app/x.txt").exists());
        stop(&engine, &session.id).await;
    }
}

#[tokio::test]
async fn 풀기를_허용하지_않으면_조상이어도_되돌린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    write(&work.join("app/agent.txt"), "에이전트가 만든 파일\n");
    commit_all(&world, &work, "에이전트의 커밋");

    let done = realign_git(&effects(&engine, &session), &memory_of(&engine, &session).await, false).await.unwrap();

    let Realignment::Restored { which, outcome } = done else { panic!("{done:?}") };
    assert_eq!(which, "기록에 jangseung이 만들지 않은 커밋이 있음");
    assert!(outcome.backup.is_some());
    assert_eq!(head_sha(&world, &session.id), first);
    assert!(!work.join("app/agent.txt").exists());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 기억한_체크포인트가_저장소에_없으면_풀지_못하고_되돌리지도_못해_아무것도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join("app/agent.txt"), "에이전트가 만든 파일\n");
    let head = commit_all(&world, &work, "에이전트의 커밋");
    let fx = effects(&engine, &session);
    // 기억을 저장소에 없는 sha로 어긋나게 한다(옛 기억·손상된 기록)
    fx.remember_git(Some(&head), Some("main"), Some(&"a".repeat(40))).await;
    let memory = memory_of(&engine, &session).await;
    assert_eq!(memory.last_checkpoint, "a".repeat(40));

    let done = realign_git(&fx, &memory, true).await.unwrap();

    assert!(matches!(done, Realignment::Unrestorable { .. }), "{done:?}");
    assert_eq!(head_sha(&world, &session.id), head, "HEAD를 옮기지 않았다");
    assert_eq!(std::fs::read_to_string(work.join("app/agent.txt")).unwrap(), "에이전트가 만든 파일\n", "내용을 잃지 않았다");
    assert!(realign_before_run(&fx).await.unwrap_err().contains("되돌리지 못했습니다"), "열기 앞 맞추기도 닫힌다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 링크를_커밋했어도_풀면_링크는_링크로_남고_링크_너머는_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let outside = Outside::new(&world);
    let first = head_sha(&world, &session.id);
    std::os::unix::fs::symlink(&outside.dir, work.join("app/linkdir")).unwrap();
    std::os::unix::fs::symlink(outside.dir.join("victim.txt"), work.join("app/linkfile")).unwrap();
    commit_all(&world, &work, "링크를 커밋");

    let done = realign_git(&effects(&engine, &session), &memory_of(&engine, &session).await, true).await.unwrap();

    assert!(matches!(done, Realignment::Unwound(1)), "{done:?}");
    assert_eq!(head_sha(&world, &session.id), first);
    outside.assert_intact();
    assert!(std::fs::symlink_metadata(work.join("app/linkdir")).unwrap().file_type().is_symlink());
    assert!(std::fs::symlink_metadata(work.join("app/linkfile")).unwrap().file_type().is_symlink());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 서브모듈_항목을_커밋했어도_풀면_항목이_스테이징에_남는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    let first = head_sha(&world, &session.id);
    git(&world, &work, &["update-index", "--add", "--cacheinfo", &format!("160000,{first},app/sub")]);
    write(&work.join(".gitmodules"), "[submodule \"app/sub\"]\n\tpath = app/sub\n\turl = ./nowhere\n");
    // `add -A`는 작업 트리에 없는 서브모듈 항목을 인덱스에서 지우므로 쓰지 않는다
    git(&world, &work, &["add", ".gitmodules"]);
    git(&world, &work, &["commit", "-q", "-m", "서브모듈 항목을 커밋"]);
    assert!(git(&world, &work, &["ls-tree", "HEAD", "app/sub"]).starts_with("160000 "), "시험의 전제: 커밋에 서브모듈 항목이 있다");

    let done = realign_git(&effects(&engine, &session), &memory_of(&engine, &session).await, true).await.unwrap();

    assert!(matches!(done, Realignment::Unwound(1)), "{done:?}");
    assert_eq!(head_sha(&world, &session.id), first);
    assert!(git(&world, &work, &["ls-files", "-s", "app/sub"]).starts_with("160000 "), "서브모듈 항목은 스테이징에 남는다");
    assert!(work.join(".gitmodules").exists());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 같은_상태면_아무것도_하지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join("app/readme.txt"), "고친 데모\n");
    let first = head_sha(&world, &session.id);
    assert!(matches!(realign_git(&effects(&engine, &session), &memory_of(&engine, &session).await, true).await.unwrap(), Realignment::Same));
    realign_before_run(&effects(&engine, &session)).await.unwrap();
    assert_eq!(head_sha(&world, &session.id), first);
    assert_eq!(std::fs::read_to_string(work.join("app/readme.txt")).unwrap(), "고친 데모\n");
    stop(&engine, &session.id).await;
}

// ═════════════════════════ desk 목록의 바뀐 파일 수(#1895) ═════════════════════════
// 되돌리기·맞추기가 작업 복사본을 바꾸면 목록이 5초 기억한 바뀐 파일 수는 틀린 값이다(Node `pendingFilesCache.invalidate`·`refresh`, 트러블슈팅 589).
// 바꾸기 직전에 기억시킨 값은 5초 안에는 다시 읽히지 않으므로, 고치기 전 코드는 바꾼 직후에 늘 그 값을 낸다.

mod pending_count {
    use super::*;
    use jangseung_server::engine::agents_pending;

    pub fn read(engine: &Engine, id: &str) -> Option<u64> {
        let (_, shared) = engine.app.live_session(id).expect("세션");
        agents_pending::of(&shared).get(id, &shared)
    }

    /// 기다림 상한을 넉넉히 둔다(상한 2초는 단위 시험이 본다): 기계가 바빠도 흔들리지 않게
    pub fn patient(engine: &Engine, id: &str) {
        let (_, shared) = engine.app.live_session(id).expect("세션");
        agents_pending::of(&shared).set_refresh_timeout(Duration::from_secs(60));
    }

    /// 목록이 이 값을 기억할 때까지 읽는다(첫 읽기는 모름이고 뒤에서 읽기를 띄운다)
    pub async fn remember(engine: &Engine, id: &str, want: u64) {
        for _ in 0..400 {
            if read(engine, id) == Some(want) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("목록이 바뀐 파일 수 {want}을 기억하지 못했습니다: {:?}", read(engine, id));
    }
}

#[tokio::test]
async fn 변경을_버린_되돌리기_뒤_목록은_버리기_전에_기억한_바뀐_파일_수를_내지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join("app/readme.txt"), "바뀜\n");
    write(&work.join("app/new.txt"), "새 파일\n");
    pending_count::remember(&engine, &session.id, 2).await;
    let done = revert(&engine, &session, RevertOptions::default()).await.unwrap();
    assert!(done.kept_docs.is_empty() && done.backup.is_some(), "문서 없이 버렸다");
    // 버린 직후: 옛 값(2)은 틀린 값이라 쓰지 않는다. 문서 체크포인트가 없어 기다리지 않으므로 모름일 수 있고, 다시 읽으면 0이다
    assert_ne!(pending_count::read(&engine, &session.id), Some(2), "변경을 버린 뒤에도 버리기 전에 기억한 바뀐 파일 수가 남았다");
    pending_count::remember(&engine, &session.id, 0).await;
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 문서를_체크포인트로_지킨_되돌리기_뒤_목록은_새로_읽은_바뀐_파일_수다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join("docs/guide.md"), "# 안내\n");
    write(&work.join("app/readme.txt"), "바뀜\n");
    pending_count::patient(&engine, &session.id);
    pending_count::remember(&engine, &session.id, 2).await;
    let done = revert(&engine, &session, RevertOptions::default()).await.unwrap();
    assert_eq!(done.kept_docs, ["docs/guide.md"], "문서는 체크포인트로 지켰다");
    // 문서 체크포인트를 기억하면서(Node `rememberGit`) 새 값을 기다렸다: 끝난 직후의 목록이 0이다
    assert_eq!(pending_count::read(&engine, &session.id), Some(0), "문서 체크포인트를 남긴 뒤에도 옛 바뀐 파일 수가 남았다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 열기_앞_맞추기가_커밋을_풀면_목록은_풀기_전에_기억한_바뀐_파일_수를_내지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join("app/agent.txt"), "에이전트가 만든 파일\n");
    commit_all(&world, &work, "에이전트의 커밋");
    // 커밋해 두었으므로 바뀐 파일이 없다고 기억했다
    pending_count::remember(&engine, &session.id, 0).await;
    realign_before_run(&effects(&engine, &session)).await.expect("풀기");
    assert_ne!(pending_count::read(&engine, &session.id), Some(0), "커밋을 푼 뒤에도 풀기 전에 기억한 바뀐 파일 수가 남았다");
    pending_count::remember(&engine, &session.id, 1).await;
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 되돌리기_맞추기가_끼워_넣은_커밋을_되돌리면_목록은_되돌리기_전에_기억한_값을_내지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let work = world.work_dir(&session.id);
    write(&work.join("app/injected.txt"), "끼워 넣음\n");
    commit_all(&world, &work, "터미널이 만든 커밋");
    write(&work.join("app/readme.txt"), "커밋 뒤에 또 바뀜\n");
    pending_count::remember(&engine, &session.id, 1).await;
    let (boot, _) = engine.app.live_session(&session.id).unwrap();
    let memory = boot.git_memory().expect("기억");
    // 되돌리기 쪽 맞추기(풀지 않는다): 끼워 넣은 커밋을 보관본으로 남기고 기억한 체크포인트로 되돌린다
    let realigned = realign_git(&effects(&engine, &session), &memory, false).await.unwrap();
    assert!(matches!(realigned, Realignment::Restored { .. }), "{realigned:?}");
    // 되돌린 작업 복사본은 깨끗하다(바뀐 것은 보관본에 있다)
    assert_ne!(pending_count::read(&engine, &session.id), Some(1), "되돌린 뒤에도 되돌리기 전에 기억한 바뀐 파일 수가 남았다");
    pending_count::remember(&engine, &session.id, 0).await;
    stop(&engine, &session.id).await;
}
