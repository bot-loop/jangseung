//! 체크포인트 뒤 변경 크기 세기(`change_size_run::EngineChangeSizeHost`, H6d-3a, ADR-321)를 진짜 세션·진짜 git으로 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다.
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

use jangseung_server::engine::change_size_run::{run_change_size, ChangeSizeHost, EngineChangeSizeHost, Outcome, Stored};
use jangseung_io::change_size::ChangeSizeView;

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

fn host(engine: &Engine, session: &Session) -> (EngineChangeSizeHost, std::sync::Arc<jangseung_server::engine::boot_run::LiveBoot>) {
    let (boot, shared) = engine.app.live_session(&session.id).expect("세션");
    (EngineChangeSizeHost::new(boot.clone(), shared, &session.id), boot)
}

fn view(sha: &str, files: u64) -> ChangeSizeView {
    ChangeSizeView { sha: sha.to_owned(), files, lines: 5, top: Some("a.ts".to_owned()) }
}

#[tokio::test]
async fn 첫_체크포인트는_앞이_없어_모름이고_기억을_바꾸지_않고_알리지_않는다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (host, boot) = host(&engine, &session);
    let init = snapshot_first_sha(&engine, &session.id);
    assert_eq!(host.numstat(&init).await, Ok(None));
    let tap = EventTap::open(&engine, &session.id).await;
    assert_eq!(run_change_size(&host, &init).await, Outcome::Stored { view: None, before: None, noticed: false });
    assert_eq!(boot.change_size(), None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(tap.notices().is_empty());
    let _ = world;
}

#[tokio::test]
async fn 진짜_git의_numstat을_읽고_더_새_체크포인트가_있으면_결과를_버린다() {
    let _serial = SERIAL.lock().await;
    let (world, engine, session) = fresh().await;
    let (host, boot) = host(&engine, &session);
    let dir = world.work_dir(&session.id);
    let before = head_sha(&world, &session.id);
    for i in 0..25 {
        write(&dir.join(format!("pkg/f{i}.ts")), "x\n");
    }
    git(&world, &dir, &["add", "-A"]);
    git(&world, &dir, &["commit", "-q", "-m", "큰 변경"]);
    let newer = head_sha(&world, &session.id);
    assert_ne!(before, newer);
    // 진짜 git이 낸 numstat: 파일 25개
    let numstat = host.numstat(&newer).await.unwrap().expect("앞 체크포인트가 있다");
    assert_eq!(numstat.matches('\0').count(), 25, "{numstat:?}");
    // 스냅샷의 최신 체크포인트는 아직 처음 것이다 → 센 체크포인트(newer)는 최신이 아니라 낡았다
    let tap = EventTap::open(&engine, &session.id).await;
    assert_eq!(run_change_size(&host, &newer).await, Outcome::Discarded);
    assert_eq!(boot.change_size(), None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(tap.notices().is_empty());
}

#[tokio::test]
async fn 최신_체크포인트일_때만_기억을_바꾸고_앞_기억을_돌려준다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let (host, boot) = host(&engine, &session);
    let init = snapshot_first_sha(&engine, &session.id);
    assert_eq!(host.store(&init, Some(view(&init, 30))), Stored::Kept { before: None });
    assert_eq!(boot.change_size(), Some(view(&init, 30)));
    // 같은 sha를 다시 기억하면 앞 기억이 돌아온다(알림을 되풀이할지는 부르는 쪽이 이 값으로 가른다)
    assert_eq!(host.store(&init, Some(view(&init, 31))), Stored::Kept { before: Some(view(&init, 30)) });
    // 최신이 아닌 sha는 낡았다: 기억을 바꾸지 않는다
    assert_eq!(host.store("0123456789abcdef0123456789abcdef01234567", None), Stored::Stale);
    assert_eq!(boot.change_size(), Some(view(&init, 31)));
    // 작은 변경(모름·작음)은 기억을 지운다
    assert_eq!(host.store(&init, None), Stored::Kept { before: Some(view(&init, 31)) });
    assert_eq!(boot.change_size(), None);
}

#[tokio::test]
async fn 알림은_세션_기록에_쌓여_듣는_쪽에_간다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let (host, _boot) = host(&engine, &session);
    let tap = EventTap::open(&engine, &session.id).await;
    host.notice("이번 체크포인트가 파일 30개를 바꿨습니다");
    wait_until("알림", || tap.notices().iter().any(|text| text.contains("파일 30개"))).await;
}

#[tokio::test]
async fn 멈춘_세션의_결과는_버린다() {
    let _serial = SERIAL.lock().await;
    let (_world, engine, session) = fresh().await;
    let (host, boot) = host(&engine, &session);
    let init = snapshot_first_sha(&engine, &session.id);
    stop(&engine, &session.id).await;
    assert_eq!(host.store(&init, Some(view(&init, 30))), Stored::Stale);
    assert_eq!(boot.change_size(), None);
}
