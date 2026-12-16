//! 터미널 도구 `restart_service` 본체(`engine/terminal_restart_tool.rs`, H7b-6, ADR-296, #1647)를 본다. 어디에도 잇지 않았다(관문을 띄우는 길은 터미널 열기의 성공 길이고 아직 501이다).
//!
//! 진짜 세션 + 가짜 docker(`vectors/boot-fake-docker.sh`)로 처리기(`TerminalHooks::run_tool`)를 부른다. 가짜 docker는 호출 인자를 `calls.log`에 적는다.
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

/// 진짜 세션 + 가짜 docker(기존 API만): 작업 복사본에 이 서비스 몫(`app/`·compose 파일)과 아닌 몫(`other/`) 파일이 바뀌어 있을 때 `restart_service`가 하는 일과 돌려주는 것
#[tokio::test]
async fn 진짜_세션에서_restart_service는_이_서비스_몫만_동기화하고_다시_띄우고_준비를_확인하고_기준선을_남긴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let answers = with(success_answers(), &[("other.sh", SYNC_ANSWER), ("exec.app.1.out", "20 500 sleep 100\n3 40 sh\n"), ("exec.app.2.out", "7 90 node\n"), ("logs.app.out", LOGS)]);
    let session = make_session(&world, &engine, answers).await;
    // 켜기 전에 바뀐 파일(켜기가 변경 전 기준을 만들 때 읽는다): 이 서비스 몫 둘(`app/`, compose 파일)과 아닌 몫 하나
    let work = world.work_dir(&session.id);
    write_file(&work, "app/new.ts", "export {};\n");
    write_file(&work, "other/x.txt", "x\n");
    std::fs::write(work.join("compose.yaml"), format!("{COMPOSE_YAML}# 바꿈\n")).unwrap();
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    boot_by_tool(&handlers).await;
    assert_eq!(engine.app.boot_baselines(&session.id), Some(vec![("app".to_owned(), 2)]), "켜기가 남긴 기준선");
    let before = world.calls().len();
    let tap = EventTap::open(&engine, &session.id).await;
    let outcome = run(&handlers, "restart_service", r#"{"service":"app"}"#).await;
    assert_eq!(outcome, ToolOutcome { ok: true, content: format!("app is ready at http://127.0.0.1:{}", world.http_port) });
    let calls: Vec<Vec<String>> = world.calls().into_iter().skip(before).collect();
    // 동기화: 이 서비스 몫만(아닌 몫 `other/x.txt`는 없다), 다시 만들기보다 먼저
    let syncs = sync_calls(&world);
    assert_eq!(syncs.len(), 1, "{syncs:?}");
    let mut files = synced_files(&syncs[0]);
    files.sort();
    assert_eq!(files, vec!["app/new.ts".to_owned(), "compose.yaml".to_owned()]);
    let sync_at = calls.iter().position(|args| args.first().map(String::as_str) == Some("run")).expect("동기화 호출");
    let recreate_at = calls.iter().position(|args| args.iter().any(|arg| arg == "--force-recreate")).expect("다시 만들기 호출");
    assert!(sync_at < recreate_at, "동기화가 다시 만들기보다 먼저여야 한다: {calls:?}");
    // 다시 만들기: `up --detach --build --no-deps --force-recreate app`
    let recreates = recreate_calls(&world);
    assert_eq!(recreates.len(), 1, "{recreates:?}");
    // `up`은 만들기(`--no-start`)와 시작 두 번으로 나뉜다(`up_with_git_mask`). 다시 만들기 플래그는 만들기 쪽에 붙는다
    let tail: Vec<&str> = recreates[0].iter().rev().take(5).rev().map(String::as_str).collect();
    assert_eq!(tail, vec!["--no-start", "--build", "--no-deps", "--force-recreate", "app"]);
    // 프로세스 기준선: 다시 읽은 것으로 바뀐다
    assert_eq!(engine.app.boot_baselines(&session.id), Some(vec![("app".to_owned(), 1)]), "재시작이 기준선을 새로 남겨야 한다");
    // 서비스 상태 알림: starting → … → ready
    wait_until("ready 알림", || tap.states("app").last().map(String::as_str) == Some("ready")).await;
    let states = tap.states("app");
    assert_eq!(states.first().map(String::as_str), Some("starting"), "{states:?}");
    let snapshot = json_of(&send(&engine, "GET", &format!("/api/sessions/{}", session.id), None).await);
    let service = snapshot["services"].as_array().unwrap().iter().find(|service| service["name"] == "app").unwrap().clone();
    assert_eq!(service["state"], "ready");
    assert_eq!(service["url"], format!("http://127.0.0.1:{}", world.http_port));
    stop(&engine, &session.id).await;
}

/// 바뀐 파일이 없으면 동기화 호출은 없고 재시작은 한다
#[tokio::test]
async fn 바뀐_파일이_없으면_동기화는_건너뛰고_재시작은_한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, with(success_answers(), &[("other.sh", SYNC_ANSWER)])).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    boot_by_tool(&handlers).await;
    let outcome = run(&handlers, "restart_service", r#"{"service":"app"}"#).await;
    assert!(outcome.ok, "{}", outcome.content);
    assert!(sync_calls(&world).is_empty(), "{:?}", sync_calls(&world));
    assert_eq!(recreate_calls(&world).len(), 1);
    stop(&engine, &session.id).await;
}

/// 동기화 확인이 실패하면 재시작하지 않고 오류 글 + 최근 로그를 돌려준다
#[tokio::test]
async fn 동기화_확인이_실패하면_다시_띄우지_않고_오류_글과_최근_로그를_돌려준다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, with(success_answers(), &[("other.code", "1"), ("other.err", "docker 실패 boom\n"), ("logs.app.out", LOGS)])).await;
    write_file(&world.work_dir(&session.id), "app/new.ts", "export {};\n");
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    boot_by_tool(&handlers).await;
    let outcome = run(&handlers, "restart_service", r#"{"service":"app"}"#).await;
    assert_eq!(outcome, ToolOutcome { ok: false, content: "샌드박스 파일 반영 확인에 실패했습니다\ndocker 실패 boom\n--- recent logs\nlistening on 3000\ncrashed: boom".to_owned() });
    assert!(recreate_calls(&world).is_empty(), "동기화가 실패했는데 다시 띄웠다");
    stop(&engine, &session.id).await;
}

/// 다시 만들기(`up`)가 실패하면 오류 글 + 최근 로그 60줄, 기준선은 옛것 그대로
#[tokio::test]
async fn 다시_만들기가_실패하면_오류_글과_최근_로그_60줄을_돌려주고_기준선은_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, with(success_answers(), &[("logs.app.out", LOGS), ("exec.app.1.out", "20 500 sleep 100\n3 40 sh\n")])).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    boot_by_tool(&handlers).await;
    let before = world.calls().len();
    // 이제부터 `up`이 실패한다(켜기는 끝났다)
    world.answers(&with(success_answers(), &[("up.code", "1"), ("up.err", "no space left on device\n"), ("logs.app.out", LOGS)]));
    let outcome = run(&handlers, "restart_service", r#"{"service":"app"}"#).await;
    assert!(!outcome.ok, "{}", outcome.content);
    let (head, logs) = outcome.content.split_once("\n--- recent logs\n").unwrap_or_else(|| panic!("최근 로그 절이 없다: {}", outcome.content));
    assert!(head.contains("no space left on device"), "{head}");
    assert_eq!(logs, "listening on 3000\ncrashed: boom");
    let log_calls: Vec<Vec<String>> = world.calls().into_iter().skip(before).filter(|args| args.iter().any(|arg| arg == "logs")).collect();
    assert_eq!(log_calls.len(), 1, "{log_calls:?}");
    assert!(log_calls[0].windows(2).any(|pair| pair[0] == "--tail" && pair[1] == "60"), "최근 60줄을 읽어야 한다: {:?}", log_calls[0]);
    assert!(!log_calls[0].iter().any(|arg| arg == "--follow" || arg == "-f"), "따라가면 안 된다");
    assert_eq!(engine.app.boot_baselines(&session.id), Some(vec![("app".to_owned(), 2)]), "실패한 재시작은 기준선을 건드리지 않는다");
    stop(&engine, &session.id).await;
}

/// 준비 확인이 끝내 실패하면 `failed` 알림과 오류 글 + 최근 로그
#[tokio::test]
async fn 준비_확인이_실패하면_failed_알림과_오류_글_최근_로그를_돌려준다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    // 준비 확인 제한 시간을 1초로 줄인 서비스 선언
    std::fs::write(world.projects.join("demo/studio.yaml"), STUDIO_YAML.replace("timeoutSeconds: 20", "timeoutSeconds: 1")).unwrap();
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, with(success_answers(), &[("logs.app.out", LOGS)])).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    boot_by_tool(&handlers).await;
    // 이제부터 아무도 듣지 않는 포트를 알려 준다
    std::fs::write(world.bin.join("http.port"), "1").unwrap();
    let tap = EventTap::open(&engine, &session.id).await;
    let outcome = run(&handlers, "restart_service", r#"{"service":"app"}"#).await;
    assert!(!outcome.ok, "{}", outcome.content);
    assert!(outcome.content.contains("\n--- recent logs\nlistening on 3000\ncrashed: boom"), "{}", outcome.content);
    wait_until("failed 알림", || tap.states("app").last().map(String::as_str) == Some("failed")).await;
    let states = tap.states("app");
    assert_eq!(states.first().map(String::as_str), Some("starting"), "{states:?}");
    stop(&engine, &session.id).await;
}

/// 부가 서비스 거절(결정 ②)과 꺼 둔 서비스 거절(Node 원문): docker를 부르지 않는다
#[tokio::test]
async fn 부가_서비스와_꺼_둔_서비스는_다시_띄우지_않고_docker도_부르지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    // app이 db에 기댄다(선택에 든다). cache는 아무도 기대지 않는다(선택에서 빠진다)
    let compose = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n    depends_on: [db]\n  db:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n  cache:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
    std::fs::write(world.projects.join("demo/compose.yaml"), compose).unwrap();
    let engine = start(&world, false).await;
    // 컨테이너 목록에 db도 있어야 켜기가 끝난다
    let db = "{\"Id\":\"c3\",\"Name\":\"/c3\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"db\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}";
    let inspect = format!("{},{}]", INSPECT.trim_end_matches(']'), db);
    let rows_with_db = format!("{}{{\"Service\":\"db\",\"State\":\"running\"}}\n", rows());
    let answers = with(success_answers(), &[("list.out", "c1\nc2\nc3\n"), ("inspect.out", &inspect), ("state.b-studio-edge.out", &rows_with_db), ("state.db.out", &rows_with_db)]);
    let session = make_session_with_config(&world, &engine, "{\"name\":\"x\",\"services\":{\"app\":{},\"db\":{},\"cache\":{},\"b-studio-edge\":{}}}", answers).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    boot_by_tool(&handlers).await;
    let before = world.calls().len();
    let addon = run(&handlers, "restart_service", r#"{"service":"db"}"#).await;
    assert_eq!(addon, ToolOutcome { ok: false, content: "restart_service는 managed 서비스만 다시 띄웁니다 (부가 서비스는 다시 띄우지 않습니다): db".to_owned() });
    let off = run(&handlers, "restart_service", r#"{"service":"cache"}"#).await;
    assert_eq!(off, ToolOutcome { ok: false, content: "'cache' is turned off in this session's service selection, so it was not restarted. Ask the user to turn it on from the service menu first.".to_owned() });
    assert_eq!(world.calls().len(), before, "거절하는데 docker를 불렀다: {:?}", world.calls().into_iter().skip(before).collect::<Vec<_>>());
    stop(&engine, &session.id).await;
}

/// 동기화 확인이 멈춰 있을 때 세션을 멈추면 자식이 죽고 닫힘 글로 돌아오며 다시 띄우지 않는다
#[tokio::test]
async fn 동기화가_멈춰_있을_때_세션을_멈추면_자식이_죽고_다시_띄우지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    write_file(&world.work_dir(&session.id), "app/new.ts", "export {};\n");
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    boot_by_tool(&handlers).await;
    // 다음 `docker run`(동기화 확인)만 멈춘다: 세션을 멈출 때 부르는 다른 docker 호출은 멈추지 않게 호출 번호로 짚는다
    let used: usize = std::fs::read_to_string(world.bin.join("n.other")).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0);
    world.answers(&with(success_answers(), &[(&format!("other.{}.hang", used + 1), "")]));
    let call = { let handlers = handlers.clone(); tokio::spawn(async move { handlers.run_tool("restart_service", r#"{"service":"app"}"#).await }) };
    // 셸의 `echo $$ > 파일`은 빈 파일을 먼저 만들고 쓴다: 줄 끝까지 쓰인 pid를 기다린다(있기만 한 빈 파일을 읽으면 ParseIntError)
    wait_until("동기화가 멈춰 있음", || std::fs::read_to_string(world.bin.join("hang.pid")).is_ok_and(|text| text.ends_with('\n') && text.trim().parse::<u32>().is_ok())).await;
    let pid: u32 = std::fs::read_to_string(world.bin.join("hang.pid")).unwrap().trim().parse().unwrap();
    assert!(alive(pid));
    stop(&engine, &session.id).await;
    let outcome = tokio::time::timeout(Duration::from_secs(30), call).await.expect("세션을 멈춰도 호출이 끝나지 않았다").unwrap().unwrap();
    assert_eq!(outcome, ToolOutcome { ok: false, content: REFUSED_RUN_CLOSED.to_owned() });
    wait_until("자식 종료", || !alive(pid)).await;
    assert!(recreate_calls(&world).is_empty(), "취소됐는데 다시 띄웠다");
}

/// 다시 만들기가 멈춰 있을 때 세션을 멈추면 자식이 죽고 닫힘 글로 돌아온다
#[tokio::test]
async fn 다시_만들기가_멈춰_있을_때_세션을_멈추면_자식이_죽고_닫힘_글로_돌아온다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    boot_by_tool(&handlers).await;
    let _ = std::fs::remove_file(world.bin.join("hang.pid"));
    world.answers(&with(success_answers(), &[("up.hang", "")]));
    let call = { let handlers = handlers.clone(); tokio::spawn(async move { handlers.run_tool("restart_service", r#"{"service":"app"}"#).await }) };
    // 셸의 `echo $$ > 파일`은 빈 파일을 먼저 만들고 쓴다: 줄 끝까지 쓰인 pid를 기다린다(있기만 한 빈 파일을 읽으면 ParseIntError)
    wait_until("다시 만들기가 멈춰 있음", || std::fs::read_to_string(world.bin.join("hang.pid")).is_ok_and(|text| text.ends_with('\n') && text.trim().parse::<u32>().is_ok())).await;
    let pid: u32 = std::fs::read_to_string(world.bin.join("hang.pid")).unwrap().trim().parse().unwrap();
    assert!(alive(pid));
    stop(&engine, &session.id).await;
    let outcome = tokio::time::timeout(Duration::from_secs(30), call).await.expect("세션을 멈춰도 호출이 끝나지 않았다").unwrap().unwrap();
    assert_eq!(outcome, ToolOutcome { ok: false, content: REFUSED_RUN_CLOSED.to_owned() });
    wait_until("자식 종료", || !alive(pid)).await;
}
