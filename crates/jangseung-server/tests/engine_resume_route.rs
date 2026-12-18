//! 다시 켜기 라우트(#1855, ADR-347): 이 프로세스가 만들고 멈춘 세션의 `POST /api/sessions/:id/resume`을 실제 소켓과 가짜 docker로 본다. 세션은 `POST /api/sessions`로 만들고 `DELETE`로 멈춘다.
//! 진짜 docker·모델·CLI·Node를 쓰지 않는다: `docker`는 `vectors/boot-fake-docker.sh`(켜기 시험과 같은 가짜), `claude`는 가짜 스크립트다. 모든 폴더는 임시 폴더다.
//! 프로세스 환경(`TMPDIR`)을 바꾸므로 시험은 한 번에 하나씩 돈다(`SERIAL`).
//! 기대 글과 상태 코드는 Node(`app/api/sessions/[id]/resume/route.ts`·`resumeSession`·`authorizeSessionTerminalDriver`·레지스트리 코어의 `begin_resume`)를 읽고 적었다. 응답·이벤트의 사진 대조는 기준 사진 시험(`desk-stop-resume-turn`·`desk-stop-while-running`)이 한다.
//! 기계에 달린 값(임시 경로·포트·시각·샌드박스 id)은 기대값에 넣지 않는다.
mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{raw_request, RawResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";

/// 켜기 전 거름에 걸리는 프로젝트(databases 선언). 체크포인트에 이것이 있고 작업 복사본에서만 지운 경우를 만든다
const STUDIO_YAML_DATABASES: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\ndatabases:\n  db: { engine: postgres, database: app, user: app }\n";
const COMPOSE_DATABASES: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n  db:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
/// 체크포인트에 없는 관리형 서비스 `api`를 더한 프로젝트(작업 복사본에만 커밋되지 않은 채 남긴다)
const STUDIO_YAML_EXTRA: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n  api:\n    source: managed\n    template: nextjs\n    path: app\n    port: 4000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_EXTRA: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n  api:\n    image: busybox:1.37\n    command: [\"sleep\", \"3601\"]\n";

const INSPECT: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";

fn config_answer(with_db: bool) -> String {
    if with_db { "{\"name\":\"x\",\"services\":{\"app\":{},\"db\":{}}}".to_owned() } else { "{\"name\":\"x\",\"services\":{\"app\":{}}}".to_owned() }
}

/// 성공하는 가짜 docker의 답(서비스 하나 `app`, 부팅 네트워크는 수신 1000·송신 2000)
fn success_answers() -> Vec<(String, String)> {
    let pairs: [(&str, &str); 8] = [
        ("config.out", "{\"name\":\"x\",\"services\":{\"app\":{}}}"),
        ("list.out", "c1\nc2\n"),
        ("inspect.out", INSPECT),
        ("statslist.out", "c1\nc2\n"),
        ("stats.out", "{\"Name\":\"c1\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"1kB / 2kB\"}\n{\"Name\":\"c2\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"2.5kB / 3kB\"}\n"),
        ("state.app.out", "{\"Service\":\"app\",\"State\":\"running\"}\n"),
        ("port.20000.out", "0.0.0.0:@HTTP@\n"),
        ("exec.app.out", "20 500 sleep 100\n3 40 sh\n"),
    ];
    pairs.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())).collect()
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
    async fn new(studio_yaml: &str, compose_yaml: &str) -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docker = bin.join("docker");
        std::fs::write(&docker, FAKE_DOCKER).unwrap();
        std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
        // 방금 쓴 스크립트를 실행하면 다른 스레드가 띄운 자식이 쓰기 fd를 쥔 채일 때 ETXTBSY가 날 수 있다. 실행될 때까지 기다린 뒤 흔적을 지운다
        for _ in 0..500 {
            match std::process::Command::new(&docker).arg("__probe__").env_clear().output() {
                Err(error) if error.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                Err(error) => panic!("가짜 docker를 실행하지 못했습니다: {error}"),
                Ok(_) => break,
            }
        }
        let claude = bin.join("claude");
        // 가짜 docker와 달리 아래에서 기다리지 않던 자리다(#1590)
        common::write_executable(&claude, "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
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
        std::fs::write(dir.join("studio.yaml"), studio_yaml).unwrap();
        std::fs::write(dir.join("compose.yaml"), compose_yaml).unwrap();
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
        ]
    }

    /// 자식 프로세스가 보는 프로세스 환경. **안전장치**: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다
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

    /// 호출 기록·번호표·멈춘 호출의 흔적을 지운다(답은 그대로)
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

    /// 답 파일을 모두 새로 쓴다
    fn answers(&self, answers: &[(String, String)]) {
        let dir = self.bin.join("ans");
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, text) in answers {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    /// 지금까지의 docker 호출(인자 배열)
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

    /// 인자에 `word`가 낱말로 든 호출의 수(`build`·`up`·`down` 같은 하위 명령)
    fn count(&self, word: &str) -> usize {
        self.calls().iter().filter(|args| args.iter().any(|arg| arg == word)).count()
    }

    fn stored_path(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))
    }

    fn stored(&self, id: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.stored_path(id)).unwrap()).unwrap()
    }
}

struct Engine {
    port: u16,
    token: String,
    _app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

/// 켜기의 간격을 줄인 시험용 옵션
fn fast_options() -> BootOptions {
    BootOptions { dependency_poll_ms: 20, readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() }, ..BootOptions::default() }
}

/// 엔진을 띄우는 조절 값
#[derive(Default)]
struct Opts<'a> {
    extra_env: Vec<(&'a str, &'a str)>,
}

async fn start(world: &World) -> Engine {
    start_with(world, Opts::default()).await
}

async fn start_with(world: &World, opts: Opts<'_>) -> Engine {
    // 샌드박스 작업 폴더는 `os.tmpdir()`처럼 이 프로세스의 `TMPDIR` 아래에 만든다(시험은 한 번에 하나씩 돈다)
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let mut pairs = world.env();
    pairs.extend(opts.extra_env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options());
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
    Engine { port, token, _app: app, _stop: stop }
}

async fn send(engine: &Engine, method: &str, path: &str, body: Option<&str>) -> RawResponse {
    send_as(engine, method, path, &[], body).await
}

async fn send_as(engine: &Engine, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> RawResponse {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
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

async fn snapshot(engine: &Engine, id: &str) -> Value {
    let response = send(engine, "GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
    json_of(&response)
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

/// 만든 세션 하나
struct Session {
    id: String,
    sandbox: String,
}

/// 세션을 만들고(만들 때의 docker 호출은 지운다) 켜기용 답을 놓는다. `answers`가 켜기 때의 답이다
async fn make_session(world: &World, engine: &Engine, config: &str, answers: Vec<(String, String)>) -> Session {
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

/// 이벤트 통로를 열어 두고 받은 조각을 모은다
struct EventTap {
    got: Arc<Mutex<Vec<u8>>>,
    task: tokio::task::JoinHandle<()>,
}

impl EventTap {
    async fn open(engine: &Engine, id: &str) -> EventTap {
        let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
        stream.write_all(format!("GET /api/sessions/{id}/events HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n\r\n", engine.token).as_bytes()).await.unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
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
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ───────────────────────── 도우미 ─────────────────────────

async fn boot(engine: &Engine, id: &str) -> RawResponse {
    send(engine, "POST", &format!("/api/sessions/{id}/boot"), None).await
}

async fn resume(engine: &Engine, id: &str) -> RawResponse {
    send(engine, "POST", &format!("/api/sessions/{id}/resume"), None).await
}

fn error_of(response: &RawResponse) -> String {
    json_of(response)["error"].as_str().unwrap_or_default().to_owned()
}

fn text_of(response: &RawResponse) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

const NOT_STOPPED: &str = "샌드박스를 중지한 세션만 이어서 작업할 수 있습니다";
const RESUMING: &str = "이미 이어서 작업할 준비를 하는 중입니다";
const FLAG: &str = "allowCheckChangesNext";
const SECRET: &str = "0123456789abcdef0123456789abcdef-secret";

/// 켠 세션을 멈춘다(가짜 docker는 저장 파일의 샌드박스 id를 안다)
async fn stop_session(engine: &Engine, id: &str) {
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", text_of(&response));
}

/// 세션을 만들고 켠 뒤 멈춘다. 다시 켜기 때 쓸 답(`answers`)을 놓고 docker 기록을 지운다
async fn stopped_session(world: &World, engine: &Engine, answers: Vec<(String, String)>) -> Session {
    let session = make_session(world, engine, &config_answer(false), success_answers()).await;
    assert_eq!(boot(engine, &session.id).await.status(), 202);
    wait_until("ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    stop_session(engine, &session.id).await;
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
    world.reset_docker();
    world.answers(&answers);
    session
}

/// 다시 켜기가 만든 새 샌드박스의 id를 저장 파일에서 읽어 가짜 docker에 알린다(켜기의 첫 저장이 docker보다 앞이다). 그 id를 돌려준다
async fn follow_new_sandbox(world: &World, id: &str, old: &str) -> String {
    wait_until("새 샌드박스 id", || world.stored(id)["sandbox"]["id"].as_str().is_some_and(|now| now != old)).await;
    let now = world.stored(id)["sandbox"]["id"].as_str().unwrap().to_owned();
    std::fs::write(world.bin.join("sandbox.id"), &now).unwrap();
    now
}

/// 이 기록에서 쓴 compose 프로젝트 이름(샌드박스 id)들
fn project_names(world: &World) -> std::collections::BTreeSet<String> {
    world.calls().iter().filter_map(|args| args.iter().position(|arg| arg == "--project-name").and_then(|at| args.get(at + 1)).cloned()).collect()
}

impl EventTap {
    /// 마지막 `snapshot_sync` 뒤의 이벤트(다시 켜기가 보낸 되감기 열 뒤에 온 것)
    fn after_last_sync(&self) -> Vec<Value> {
        let frames = self.frames();
        let at = frames.iter().rposition(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].to_vec()
    }

    fn syncs(&self) -> usize {
        self.frames().iter().filter(|frame| frame["type"] == "snapshot_sync").count()
    }
}

// ───────────────────────── 성공 ─────────────────────────

#[tokio::test]
async fn 멈춘_세션을_다시_켜면_202_starting이고_새_샌드박스로_켜져_resumed_뒤_ready가_된다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = stopped_session(&world, &engine, with(success_answers(), &[("build.sleep", "1")])).await;
    // 멈춘 세션에도 허용을 켤 수 있다(Node `setTerminalCheckChanges`는 `requireSession`만 본다). 다시 켜기는 이것을 되살리지 않는다(N2, ADR-215)
    let armed = send(&engine, "POST", &format!("/api/sessions/{}/check-changes", session.id), Some(r#"{"allow":true}"#)).await;
    assert_eq!(armed.status(), 200, "{}", text_of(&armed));
    assert_eq!(world.stored(&session.id)["snapshot"][FLAG], json!(true));
    let tap = EventTap::open(&engine, &session.id).await;

    let response = resume(&engine, &session.id).await;
    assert_eq!(response.status(), 202, "{}", text_of(&response));
    let body = json_of(&response);
    assert_eq!(body["status"], "starting");
    assert_eq!(body["running"], false);
    assert_eq!(body["services"].as_array().unwrap().iter().map(|service| (service["name"].clone(), service["state"].clone())).collect::<Vec<_>>(), vec![(json!("app"), json!("starting"))]);
    for key in [FLAG, "error", "cancelling", "mergePreview", "usage"] {
        assert!(body.get(key).is_none(), "다시 켠 세션에 {key}가 남았다: {body}");
    }
    assert!(body["checkpoints"].as_array().is_some_and(|list| !list.is_empty()));

    // 열려 있던 구독은 새 세션의 되감기 열을 받는다
    wait_until("되감기 열", || tap.syncs() == 2).await;
    let replayed = tap.frames();
    let second = replayed.iter().filter(|frame| frame["type"] == "snapshot").nth(1).expect("다시 켠 세션의 snapshot");
    assert_eq!(second["snapshot"]["status"], "starting");
    assert!(second["snapshot"].get(FLAG).is_none());

    let new_sandbox = follow_new_sandbox(&world, &session.id, &session.sandbox).await;
    wait_until("ready 이벤트", || tap.after_last_sync().iter().any(|frame| frame["type"] == "status" && frame["status"] == "ready")).await;
    let after: Vec<Value> = tap.after_last_sync();
    let types: Vec<&str> = after.iter().map(|frame| frame["type"].as_str().unwrap_or("?")).collect();
    // 다시 켜기의 켜기는 켜기 시작 알림을 내지 않는다(Node의 `boot`). resumed는 ready 바로 앞이다
    assert!(!types.contains(&"notice"), "{types:?}");
    let resumed_at = types.iter().position(|kind| *kind == "resumed").expect("resumed 이벤트");
    let ready_at = after.iter().position(|frame| frame["type"] == "status" && frame["status"] == "ready").unwrap();
    assert!(resumed_at < ready_at, "{types:?}");
    let resumed = &after[resumed_at];
    assert_eq!(resumed["checkpoint"], body["checkpoints"][0]);
    assert_eq!((resumed["discarded"].clone(), resumed["databases"].clone(), resumed["restarted"].clone()), (json!([]), json!([]), json!([])));
    assert!(resumed.get("backup").is_none(), "버린 것이 없는데 보관본이 있다: {resumed}");

    // 새 샌드박스 하나만 만들고 켰다. 저장 파일도 새 샌드박스·ready이고 허용이 없다
    assert_eq!(world.count("build"), 1, "{:?}", world.calls());
    assert_eq!(project_names(&world), [new_sandbox.clone()].into_iter().collect());
    wait_until("저장 파일 ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    let stored = world.stored(&session.id);
    assert_eq!(stored["sandbox"]["id"], json!(new_sandbox));
    assert!(stored["snapshot"].get(FLAG).is_none(), "저장 파일에 허용이 되살아났다");
    assert!(snapshot(&engine, &session.id).await.get(FLAG).is_none());

    // 켜진 세션을 또 다시 켜면 409(멈추지 않았다)이고 docker를 더 부르지 않는다
    let calls = world.calls().len();
    let again = resume(&engine, &session.id).await;
    assert_eq!((again.status(), error_of(&again).as_str()), (409, NOT_STOPPED));
    assert_eq!(world.count("build"), 1);
    assert!(world.calls().len() >= calls);
    // 다시 켠 세션도 멈추면 새 샌드박스를 내린다(표의 샌드박스 id가 바뀌었다)
    stop_session(&engine, &session.id).await;
    let downs: Vec<String> = world.calls().iter().filter(|args| args.iter().any(|arg| arg == "down")).filter_map(|args| args.iter().position(|arg| arg == "--project-name").and_then(|at| args.get(at + 1)).cloned()).collect();
    assert_eq!(downs, vec![new_sandbox]);
}

#[tokio::test]
async fn 작업_복사본의_남은_변경은_보관본을_남기고_버린_뒤_resumed에_알린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = stopped_session(&world, &engine, with(success_answers(), &[("build.sleep", "1")])).await;
    let work_dir = PathBuf::from(snapshot(&engine, &session.id).await["workDir"].as_str().unwrap());
    std::fs::write(work_dir.join("app/readme.txt"), "바뀐 내용\n").unwrap();
    std::fs::write(work_dir.join("app/extra.txt"), "새 파일\n").unwrap();
    let tap = EventTap::open(&engine, &session.id).await;

    let response = resume(&engine, &session.id).await;
    assert_eq!(response.status(), 202, "{}", text_of(&response));
    follow_new_sandbox(&world, &session.id, &session.sandbox).await;
    wait_until("resumed 이벤트", || tap.after_last_sync().iter().any(|frame| frame["type"] == "resumed")).await;
    let resumed = tap.after_last_sync().into_iter().find(|frame| frame["type"] == "resumed").unwrap();
    assert_eq!(resumed["discarded"], json!(["app/extra.txt", "app/readme.txt"]));
    let backup = &resumed["backup"];
    assert_eq!(backup["files"], json!(["app/extra.txt", "app/readme.txt"]));
    assert!(backup["id"].as_str().is_some_and(|id| id.ends_with("-0001")), "{backup}");
    assert!(backup["createdAt"].is_string());
    // 작업 복사본은 마지막 체크포인트로 돌아갔다
    assert_eq!(std::fs::read_to_string(work_dir.join("app/readme.txt")).unwrap(), "데모\n");
    assert!(!work_dir.join("app/extra.txt").exists());
    wait_until("ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    stop_session(&engine, &session.id).await;
}

// ───────────────────────── 거절 ─────────────────────────

#[tokio::test]
async fn 멈추지_않은_세션과_멈추는_중인_세션은_409이고_아무것도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    // 만들기만 한 세션(idle)
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("down.sleep", "1.5")])).await;
    let idle = resume(&engine, &session.id).await;
    assert_eq!((idle.status(), error_of(&idle).as_str()), (409, NOT_STOPPED));
    assert_eq!(snapshot(&engine, &session.id).await["status"], "idle");
    // 켠 세션(ready)
    assert_eq!(boot(&engine, &session.id).await.status(), 202);
    let ready = resume(&engine, &session.id).await;
    assert_eq!((ready.status(), error_of(&ready).as_str()), (409, NOT_STOPPED));
    assert_eq!(world.count("build"), 1);
    // 멈추는 중(compose down이 1.5초 걸린다): 상태가 아직 stopped가 아니라 409다
    let stop_path = format!("/api/sessions/{}", session.id);
    let stopping = send(&engine, "DELETE", &stop_path, None);
    let during = async {
        wait_until("compose down", || world.count("down") == 1).await;
        resume(&engine, &session.id).await
    };
    let (stopped, during) = tokio::join!(stopping, during);
    assert_eq!(stopped.status(), 200, "{}", text_of(&stopped));
    assert_eq!((during.status(), error_of(&during).as_str()), (409, NOT_STOPPED));
    let names = project_names(&world);
    assert_eq!(names.len(), 1, "다시 켜기가 새 샌드박스를 만들었다: {names:?}");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
    assert_eq!(world.stored(&session.id)["sandbox"]["id"], json!(session.sandbox));
}

#[tokio::test]
async fn 없는_세션은_404이고_이_엔진이_쓰는_꼴이_아닌_보관_세션은_501이며_모르는_경로와_메서드는_이_라우트가_아니다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    // 이 프로세스가 만들지 않은(복구로 올린) 보관 세션: 죽은 pid가 주인이고 멈춘 상태. 손으로 쓴 파일이라 이 엔진이 쓰는 꼴(미리보기 토큰·원본의 바뀐 파일 수)이 아니다.
    // 이 엔진이 쓴 보관 세션을 이어받는 길은 `engine_resume_archived`가 본다(ADR-371)
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    let home = world.sessions.join("old-aaaaaaaa");
    std::fs::create_dir_all(home.join(".git/b-studio")).unwrap();
    let text = format!(
        r#"{{"version":1,"savedAt":"2026-11-01T00:00:00.000Z","owner":{{"pid":{dead}}},"snapshot":{{"id":"aaaaaaaa","projectId":"old","projectName":"old","status":"stopped","mode":"claude-code","running":false,"services":[],"checkpoints":[],"workDir":{}}},"history":[],"sandbox":{{"id":"studio-old-abc123","provider":"local-docker"}}}}"#,
        serde_json::to_string(&home.to_string_lossy()).unwrap()
    );
    let stored = home.join(".git/b-studio/session.json");
    std::fs::write(&stored, &text).unwrap();
    let engine = start(&world).await;
    assert_eq!(snapshot(&engine, "aaaaaaaa").await["status"], "stopped");
    let before = std::fs::read(&stored).unwrap();

    let archived = resume(&engine, "aaaaaaaa").await;
    assert_eq!(archived.status(), 501, "{}", text_of(&archived));
    assert!(error_of(&archived).contains("이 엔진이 쓰는 꼴이 아니어서"), "{}", error_of(&archived));
    assert_eq!(std::fs::read(&stored).unwrap(), before, "보관 세션의 저장 파일이 바뀌었다");
    assert_eq!(snapshot(&engine, "aaaaaaaa").await["status"], "stopped");
    // 501 뒤에도 "이어받는 중"이 남지 않는다(같은 답을 또 받는다)
    assert_eq!(resume(&engine, "aaaaaaaa").await.status(), 501);
    let missing = resume(&engine, "nosuch01").await;
    assert_eq!((missing.status(), error_of(&missing).as_str()), (404, "세션을 찾을 수 없습니다"));
    // 쓰는 법이 다른 요청은 이 라우트가 아니다
    assert_eq!(send(&engine, "GET", "/api/sessions/aaaaaaaa/resume", None).await.status(), 501);
    assert_eq!(send(&engine, "POST", "/api/sessions/aaaaaaaa/resume/", None).await.status(), 501);
    assert_eq!(send(&engine, "POST", "/api/sessions/a%61/resume", None).await.status(), 501);
    assert!(world.calls().is_empty(), "{:?}", world.calls());
}

#[tokio::test]
async fn 로컬_토큰과_같은_출처가_없으면_403이고_아무것도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = stopped_session(&world, &engine, success_answers()).await;
    let path = format!("/api/sessions/{}/resume", session.id);
    // 로컬 토큰 쿠키가 없다
    let no_token = raw_request(engine.port, &format!("POST {path} HTTP/1.1\r\nHost: localhost:3000\r\nConnection: close\r\n\r\n")).await;
    assert_eq!(no_token.status(), 403, "{}", text_of(&no_token));
    // 다른 출처
    let cross = send_as(&engine, "POST", &path, &[("Origin", "http://evil.example")], None).await;
    assert_eq!((cross.status(), error_of(&cross).as_str()), (403, "다른 출처에서 보낸 요청은 받지 않습니다"));
    assert_eq!(snapshot(&engine, &session.id).await["status"], "stopped");
    assert!(world.calls().is_empty(), "{:?}", world.calls());
}

#[tokio::test]
async fn 터미널을_켠_인증_서버에서는_만든_사람만_다시_켜고_관리자와_남은_403_로그인_없으면_401이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    // 서버 방식 세션 터미널을 켠 서버: 다시 켜기는 터미널을 움직이는 요청이라 만든 사람만 한다(`authorizeSessionTerminalDriver`). 터미널을 켜지 않은 서버에서는 관리자도 다시 켠다(Node와 같다)
    let engine = start_with(
        &world,
        Opts {
            extra_env: vec![
                ("JANGSEUNG_AUTH", "proxy"),
                ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET),
                ("JANGSEUNG_AUTH_ADMINS", "root"),
                ("JANGSEUNG_SERVER_TERMINAL", "1"),
                ("JANGSEUNG_TERMINAL", "container"),
                ("JANGSEUNG_EXPERIMENTAL", "1"),
            ],
        },
    )
    .await;
    let as_user = |user: &'static str| -> Vec<(&'static str, &'static str)> { vec![("x-b-studio-proxy-secret", SECRET), ("x-forwarded-user", user)] };
    world.answers(&[("config.out".to_owned(), config_answer(false))]);
    let made = send_as(&engine, "POST", "/api/sessions", &as_user("dev"), Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", text_of(&made));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    let sandbox = world.stored(&id)["sandbox"]["id"].as_str().unwrap().to_owned();
    std::fs::write(world.bin.join("sandbox.id"), &sandbox).unwrap();
    world.answers(&success_answers());
    let stopped = send_as(&engine, "DELETE", &format!("/api/sessions/{id}"), &as_user("dev"), None).await;
    assert_eq!(stopped.status(), 200, "{}", text_of(&stopped));
    world.reset_docker();
    world.answers(&with(success_answers(), &[("build.sleep", "1")]));
    let path = format!("/api/sessions/{id}/resume");
    let status_as = |user: &'static str| {
        let headers = as_user(user);
        let (engine, id) = (&engine, id.clone());
        async move { json_of(&send_as(engine, "GET", &format!("/api/sessions/{id}"), &headers, None).await)["status"].clone() }
    };

    // 로그인하지 않았다
    let anonymous = send_as(&engine, "POST", &path, &[("x-b-studio-proxy-secret", SECRET)], None).await;
    assert_eq!(anonymous.status(), 401, "{}", text_of(&anonymous));
    // 바꿀 권한이 없는 사람
    let other = send_as(&engine, "POST", &path, &as_user("eve"), None).await;
    assert_eq!((other.status(), error_of(&other).as_str()), (403, "이 세션은 dev님이 만들었습니다. 만든 사람이나 관리자만 바꿀 수 있습니다"));
    // 관리자: 터미널을 움직이는 요청이라 만든 사람만(`authorizeSessionTerminalDriver`)
    let admin = send_as(&engine, "POST", &path, &as_user("root"), None).await;
    assert_eq!((admin.status(), error_of(&admin).as_str()), (403, "이 세션의 터미널은 dev님만 움직일 수 있습니다. 관리자는 보고 닫을 수만 있습니다"));
    // 없는 세션은 만든 사람 검사가 404로 답한다
    let missing = send_as(&engine, "POST", "/api/sessions/nosuch01/resume", &as_user("dev"), None).await;
    assert_eq!(missing.status(), 404, "{}", text_of(&missing));
    assert_eq!(status_as("dev").await, "stopped");
    assert!(world.calls().is_empty(), "거절한 요청이 docker를 불렀다: {:?}", world.calls());
    // 만든 사람
    let owner = send_as(&engine, "POST", &path, &as_user("dev"), None).await;
    assert_eq!((owner.status(), json_of(&owner)["status"].clone()), (202, json!("starting")), "{}", text_of(&owner));
    follow_new_sandbox(&world, &id, &sandbox).await;
    wait_until("ready", || world.stored(&id)["snapshot"]["status"] == "ready").await;
    let stopped = send_as(&engine, "DELETE", &format!("/api/sessions/{id}"), &as_user("dev"), None).await;
    assert_eq!(stopped.status(), 200, "{}", text_of(&stopped));
}

// ───────────────────────── 겹침 ─────────────────────────

#[tokio::test]
async fn 동시에_온_두_요청은_하나만_다시_켜고_다른_하나는_이어받는_중이라_409다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    // 새 샌드박스를 만드는 compose config가 1초 걸린다: 둘째 요청은 첫째가 이어받는 중에 온다
    let session = stopped_session(&world, &engine, with(success_answers(), &[("config.1.sleep", "1"), ("build.sleep", "1")])).await;
    let first = resume(&engine, &session.id);
    let second = async {
        wait_until("compose config", || world.calls().iter().any(|args| args.iter().any(|arg| arg == "config"))).await;
        resume(&engine, &session.id).await
    };
    let (a, b) = tokio::join!(first, second);
    assert_eq!(a.status(), 202, "{}", text_of(&a));
    assert_eq!((b.status(), error_of(&b).as_str()), (409, RESUMING));
    follow_new_sandbox(&world, &session.id, &session.sandbox).await;
    wait_until("ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    // 다 끝난 뒤의 요청도 409(멈추지 않았다)
    let after = resume(&engine, &session.id).await;
    assert_eq!((after.status(), error_of(&after).as_str()), (409, NOT_STOPPED));
    // 새 샌드박스·켜기는 하나다
    assert_eq!(world.count("build"), 1, "{:?}", world.calls());
    assert_eq!(project_names(&world).len(), 1, "{:?}", project_names(&world));
    stop_session(&engine, &session.id).await;
}

#[tokio::test]
async fn 다시_켜는_중에_지우기가_오면_다시_켜기가_끝난_뒤_409로_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = stopped_session(&world, &engine, with(success_answers(), &[("config.1.sleep", "1"), ("build.sleep", "1")])).await;
    let resumed = resume(&engine, &session.id);
    let delete = async {
        wait_until("compose config", || world.calls().iter().any(|args| args.iter().any(|arg| arg == "config"))).await;
        send(&engine, "POST", &format!("/api/sessions/{}/delete", session.id), Some("{}")).await
    };
    let (resumed, delete) = tokio::join!(resumed, delete);
    assert_eq!(resumed.status(), 202, "{}", text_of(&resumed));
    // 지우기는 세션별 잠금을 기다린 뒤 켜는 중인 세션을 본다
    assert_eq!(delete.status(), 409, "{}", text_of(&delete));
    follow_new_sandbox(&world, &session.id, &session.sandbox).await;
    wait_until("ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    assert!(world.stored_path(&session.id).exists());
    stop_session(&engine, &session.id).await;
}

// ───────────────────────── 버린 뒤의 프로젝트 ─────────────────────────

#[tokio::test]
async fn 다시_켠_샌드박스는_버린_변경이_아니라_체크포인트의_프로젝트를_쓴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = stopped_session(&world, &engine, with(success_answers(), &[("build.sleep", "1")])).await;
    // 게이트를 거치지 않은 변경: 작업 복사본의 studio.yaml·compose.yaml에 서비스 `api`를 더한다(커밋하지 않았다)
    let work_dir = PathBuf::from(snapshot(&engine, &session.id).await["workDir"].as_str().unwrap());
    std::fs::write(work_dir.join("studio.yaml"), STUDIO_YAML_EXTRA).unwrap();
    std::fs::write(work_dir.join("compose.yaml"), COMPOSE_EXTRA).unwrap();

    let response = resume(&engine, &session.id).await;
    assert_eq!(response.status(), 202, "{}", text_of(&response));
    // 스냅샷의 서비스와 새 샌드박스는 체크포인트(버린 뒤)의 프로젝트에서 나온다
    let names: Vec<Value> = json_of(&response)["services"].as_array().unwrap().iter().map(|service| service["name"].clone()).collect();
    assert_eq!(names, vec![json!("app")], "버린 변경의 서비스가 다시 켠 세션에 실렸다");
    follow_new_sandbox(&world, &session.id, &session.sandbox).await;
    wait_until("ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    assert!(world.calls().iter().all(|args| !args.iter().any(|arg| arg == "api" || arg.contains("3601"))), "버린 변경의 서비스를 docker에 넘겼다: {:?}", world.calls());
    assert_eq!(std::fs::read_to_string(work_dir.join("studio.yaml")).unwrap(), STUDIO_YAML);
    stop_session(&engine, &session.id).await;
}

#[tokio::test]
async fn 버린_뒤의_프로젝트가_거름에_걸리면_새_샌드박스를_만들지_않고_멈춘_채_거절한다() {
    let _serial = SERIAL.lock().await;
    // 체크포인트의 프로젝트는 databases를 선언한다(이 엔진의 켜기 거름이 닫는다)
    let world = World::new(STUDIO_YAML_DATABASES, COMPOSE_DATABASES).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(true), success_answers()).await;
    stop_session(&engine, &session.id).await;
    world.reset_docker();
    world.answers(&with(success_answers(), &[("config.out", &config_answer(true))]));
    // 작업 복사본에서만 databases를 지운다(커밋하지 않았다): 버리기 전에 읽으면 거름을 지난다
    let work_dir = PathBuf::from(snapshot(&engine, &session.id).await["workDir"].as_str().unwrap());
    std::fs::write(work_dir.join("studio.yaml"), STUDIO_YAML).unwrap();

    let response = resume(&engine, &session.id).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert!(!text_of(&response).contains(work_dir.to_str().unwrap()), "거절 글에 서버 경로가 실렸다: {}", text_of(&response));
    // 새 샌드박스를 만들지 않았고(compose config도 부르지 않음) 세션은 멈춘 채다. 버린 변경은 되돌려졌다
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    assert_eq!(snapshot(&engine, &session.id).await["status"], "stopped");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
    assert_eq!(world.stored(&session.id)["sandbox"]["id"], json!(session.sandbox));
    assert_eq!(std::fs::read_to_string(work_dir.join("studio.yaml")).unwrap(), STUDIO_YAML_DATABASES);
    // "이어받는 중"이 남지 않아 같은 답을 또 받는다
    assert_eq!(resume(&engine, &session.id).await.status(), 501);
}

// ───────────────────────── 체크포인트의 시크릿 선언(#1859) ─────────────────────────

/// 체크포인트 쪽 studio.yaml(생성 파일 스냅샷)에 넣는 시크릿 선언
const STUDIO_YAML_SECRET: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\nsecrets:\n  PAYMENT_KEY: { services: [app] }\n";
/// 지어낸 시크릿 값
const FAKE_SECRET_VALUE: &str = "pk_test_fake_1859_abcdef";
const CHECKPOINT_SECRETS: &str = "마지막 체크포인트의 studio.yaml이 시크릿을 선언했거나 그 선언을 확인하지 못해, 이 엔진은 문서를 시크릿 검사 없이 체크포인트로 남기지 않고 이어서 작업하지 않았습니다(아무것도 바꾸지 않았습니다)";

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=test", "-c", "user.email=test@example.com"]).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// 폴더 열기(ADR-067)처럼 studio.yaml을 git 추적 밖에 둔 원본 저장소로 세션을 만들고 켠 뒤 멈춘다. 체크포인트의 studio.yaml은 생성 파일 스냅샷(ADR-141)에만 있다
async fn stopped_session_with_excluded_spec(world: &World, engine: &Engine) -> (Session, PathBuf, String) {
    let source = world.projects.join("demo");
    git(&source, &["init", "-q", "-b", "main"]);
    std::fs::write(source.join(".git/info/exclude"), "/studio.yaml\n").unwrap();
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-q", "-m", "init"]);
    let session = stopped_session(world, engine, with(success_answers(), &[("build.sleep", "1")])).await;
    let work_dir = PathBuf::from(snapshot(engine, &session.id).await["workDir"].as_str().unwrap());
    let head = git(&work_dir, &["rev-parse", "HEAD"]);
    // 전제: 커밋에는 studio.yaml이 없고 스냅샷에만 있다
    assert!(!git(&work_dir, &["ls-tree", "--name-only", &head]).lines().any(|name| name == "studio.yaml"));
    let spec = work_dir.join(".git/b-studio/excluded").join(&head).join("files/studio.yaml");
    assert_eq!(std::fs::read_to_string(&spec).unwrap(), STUDIO_YAML, "생성 파일 스냅샷이 없습니다");
    (session, work_dir, head)
}

#[tokio::test]
async fn 체크포인트가_선언한_시크릿을_작업_복사본에서만_지워도_문서를_검사_없이_체크포인트로_남기지_않고_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let (session, work_dir, head) = stopped_session_with_excluded_spec(&world, &engine).await;
    // 마지막 체크포인트(의 생성 파일 스냅샷)는 시크릿을 선언한다. 작업 복사본의 studio.yaml은 선언하지 않는다(버리기 전 읽기는 지난다)
    std::fs::write(work_dir.join(".git/b-studio/excluded").join(&head).join("files/studio.yaml"), STUDIO_YAML_SECRET).unwrap();
    std::fs::create_dir_all(work_dir.join("docs")).unwrap();
    std::fs::write(work_dir.join("docs/notes.md"), format!("결제 키: {FAKE_SECRET_VALUE}\n")).unwrap();

    let response = resume(&engine, &session.id).await;
    // 값은 어떤 커밋에도 없다
    assert!(!git(&work_dir, &["log", "--all", "--reflog", "-p"]).contains(FAKE_SECRET_VALUE), "시크릿 값이 체크포인트에 들어갔다");
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert_eq!(error_of(&response), CHECKPOINT_SECRETS);
    // 아무것도 바꾸지 않았다: HEAD 그대로, 문서는 작업 복사본에 남았다, 새 샌드박스 없음, 멈춘 채
    assert_eq!(git(&work_dir, &["rev-parse", "HEAD"]), head);
    assert!(std::fs::read_to_string(work_dir.join("docs/notes.md")).unwrap().contains(FAKE_SECRET_VALUE));
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
}

#[tokio::test]
async fn 체크포인트의_studio_yaml을_읽지_못하면_모르는_입력이라_아무것도_바꾸지_않고_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let (session, work_dir, head) = stopped_session_with_excluded_spec(&world, &engine).await;
    let spec = work_dir.join(".git/b-studio/excluded").join(&head).join("files/studio.yaml");
    std::fs::create_dir_all(work_dir.join("docs")).unwrap();
    std::fs::write(work_dir.join("docs/notes.md"), "문서\n").unwrap();

    // 형식이 틀림(시크릿 이름 규칙 위반)
    std::fs::write(&spec, format!("{STUDIO_YAML}secrets:\n  lower_case: {{ services: [app] }}\n")).unwrap();
    let response = resume(&engine, &session.id).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert_eq!(error_of(&response), CHECKPOINT_SECRETS);
    assert!(!text_of(&response).contains(work_dir.to_str().unwrap()), "거절 글에 서버 경로가 실렸다: {}", text_of(&response));
    assert_eq!(git(&work_dir, &["rev-parse", "HEAD"]), head);

    // 링크(가리키는 곳이 선언이 없는 올바른 파일이어도 따라가지 않는다)
    let elsewhere = world.root.join("elsewhere.yaml");
    std::fs::write(&elsewhere, STUDIO_YAML).unwrap();
    std::fs::remove_file(&spec).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &spec).unwrap();
    let response = resume(&engine, &session.id).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert_eq!(error_of(&response), CHECKPOINT_SECRETS);
    assert_eq!(git(&work_dir, &["rev-parse", "HEAD"]), head);
    assert_eq!(std::fs::read_to_string(work_dir.join("docs/notes.md")).unwrap(), "문서\n");
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "stopped");
}

#[tokio::test]
async fn 체크포인트가_시크릿을_선언하지_않으면_생성_파일_스냅샷이_있어도_문서를_지키고_다시_켠다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let (session, work_dir, head) = stopped_session_with_excluded_spec(&world, &engine).await;
    std::fs::create_dir_all(work_dir.join("docs")).unwrap();
    std::fs::write(work_dir.join("docs/notes.md"), "문서\n").unwrap();

    let response = resume(&engine, &session.id).await;
    assert_eq!(response.status(), 202, "{}", text_of(&response));
    // 문서는 체크포인트로 남았다(HEAD가 문서 체크포인트로 옮겨 갔다)
    assert_ne!(git(&work_dir, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&work_dir, &["show", "HEAD:docs/notes.md"]), "문서");
    follow_new_sandbox(&world, &session.id, &session.sandbox).await;
    wait_until("ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    stop_session(&engine, &session.id).await;
}

// ───────────────────────── desk 목록의 바뀐 파일 수(#1895) ─────────────────────────

#[tokio::test]
async fn 남은_변경을_버리고_다시_켜면_목록은_멈추기_전에_기억한_바뀐_파일_수를_내지_않는다() {
    use jangseung_server::engine::agents_pending;
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    assert_eq!(boot(&engine, &session.id).await.status(), 202);
    wait_until("ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    let work_dir = PathBuf::from(snapshot(&engine, &session.id).await["workDir"].as_str().unwrap());
    std::fs::write(work_dir.join("app/readme.txt"), "바뀐 내용\n").unwrap();
    std::fs::write(work_dir.join("app/extra.txt"), "새 파일\n").unwrap();
    let (_, shared) = engine._app.live_session(&session.id).expect("세션");
    let cache = agents_pending::of(&shared);
    let mut seen = None;
    for _ in 0..400 {
        seen = cache.get(&session.id, &shared);
        if seen == Some(2) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(seen, Some(2), "목록이 바뀐 파일 수를 기억하지 못했다");
    stop_session(&engine, &session.id).await;
    world.reset_docker();
    world.answers(&success_answers());

    let response = resume(&engine, &session.id).await;
    assert_eq!(response.status(), 202, "{}", text_of(&response));
    // 다시 켜기는 202 앞에서 남은 변경을 버렸다: 멈추기 전에 센 2는 틀린 값이다
    assert_ne!(cache.get(&session.id, &shared), Some(2), "남은 변경을 버린 뒤에도 멈추기 전에 기억한 바뀐 파일 수가 남았다");
    follow_new_sandbox(&world, &session.id, &session.sandbox).await;
    wait_until("ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    stop_session(&engine, &session.id).await;
}
