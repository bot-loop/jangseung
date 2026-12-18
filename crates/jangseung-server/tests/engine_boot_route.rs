//! 이 프로세스가 만든 세션의 `POST /api/sessions/:id/boot`(⑤e-3b, ADR-271, #1580)를 실제 소켓과 가짜 docker로 본다. 세션은 `POST /api/sessions`로 만든다(ADR-263).
//! 진짜 docker·모델·CLI·Node를 쓰지 않는다: `docker`는 `vectors/boot-fake-docker.sh`(ADR-264와 같은 가짜), `claude`는 가짜 스크립트다. 모든 폴더는 임시 폴더다.
//! 프로세스 환경(`TMPDIR`)을 바꾸므로 시험은 한 번에 하나씩 돈다(`SERIAL`).
//!
//! Node와의 견줌: 기준 사진 `desk-boot.json`을 **읽어서** 견준다(응답 상태 202, 켠 뒤 `status`·`services`·`bootNetwork`, 이벤트 열, 이미 켜진 세션의 두 번째 요청). 기준 사진은 감시(로그·사용량)를
//! 켠 Node가 적은 것이다. ADR-272가 감시를 이어 이 엔진도 같은 감시를 돌리지만, 사진 도구는 사용량을 소음으로 빼고 로그 줄은 가짜 docker가 내지 않아 사진에 감시 이벤트가 없다. 다른 곳은 시험이 "다른 곳"으로 따로 적는다. 나머지 상태 코드(403·404·409·501·502)는 `sessions.ts`·`boot/route.ts`를 읽고 기대값을 적었다.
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
/// 켜기 전 거름에 걸리는 프로젝트(databases 선언)
const STUDIO_YAML_DATABASES: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\ndatabases:\n  db: { engine: postgres, database: app, user: app }\n";
const COMPOSE_DATABASES: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n  db:\n    image: postgres:17-alpine\n";
/// Node가 같은 시나리오(`desk-boot`: 만들기 → 지금 켜기 → 이미 켜진 세션 켜기)를 돌려 적어 둔 기준 사진
const BASELINE: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/desk-boot.json");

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
    app: Arc<EngineApp>,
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
    Engine { port, token, app, _stop: stop }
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

    /// `snapshot_sync` 뒤에 온 이벤트(이 시험이 일으킨 것)
    fn after_sync(&self) -> Vec<Value> {
        let frames = self.frames();
        let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].to_vec()
    }

    fn types(&self) -> Vec<String> {
        self.after_sync().iter().map(|frame| frame["type"].as_str().unwrap_or("?").to_owned()).collect()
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

fn normalize(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if key == "at" {
                    *item = json!("<at>");
                } else {
                    normalize(item);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(normalize),
        Value::String(text) => {
            if let Some(rest) = text.strip_prefix("http://127.0.0.1:") {
                if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                    *text = "http://127.0.0.1:<port>".to_owned();
                }
            }
        }
        _ => {}
    }
}

fn normalized(mut value: Value) -> Value {
    normalize(&mut value);
    value
}

/// 스냅샷에서 5초 타이머가 쓰는 `usage`를 뺀다(ADR-272)
fn without_timer_usage(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.remove("usage");
    }
    value
}

fn baseline() -> Value {
    serde_json::from_str(BASELINE).unwrap()
}

fn error_of(response: &RawResponse) -> String {
    json_of(response)["error"].as_str().unwrap_or_default().to_owned()
}

/// 사람이 읽는 모양으로 두 값의 최상위 키 차이를 적는다(기준 사진과의 차이를 ADR에 적기 위한 출력)
fn key_diff(a: &Value, b: &Value) -> (Vec<String>, Vec<String>) {
    let keys = |v: &Value| v.as_object().map(|m| m.keys().cloned().collect::<std::collections::BTreeSet<_>>()).unwrap_or_default();
    let (ka, kb) = (keys(a), keys(b));
    (ka.difference(&kb).cloned().collect(), kb.difference(&ka).cloned().collect())
}

// ───────────────────────── 성공 ─────────────────────────

#[tokio::test]
async fn 켜면_202와_스냅샷을_돌려주고_이벤트_열과_저장_파일이_기준_사진과_같다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    assert_eq!(snapshot(&engine, &session.id).await["status"], "idle");

    let response = boot(&engine, &session.id).await;
    assert_eq!(response.status(), 202, "{}", String::from_utf8_lossy(&response.body));
    assert!(response.head.to_ascii_lowercase().contains("application/json"), "{}", response.head);
    // 5초 타이머가 읽은 사용량(`usage`)은 응답에 있고 없다(켠 직후 한 번 읽는 때에 달렸다). 기준 사진 도구도 본문에서 뺀다(`withoutTimerUsage`, #1316)
    let body = without_timer_usage(json_of(&response));
    // 응답은 켠 뒤의 스냅샷이다(같은 요청 뒤의 읽기와 같다)
    assert_eq!(body, without_timer_usage(snapshot(&engine, &session.id).await));

    let base = baseline();
    assert_eq!(base["http"][1]["step"], "지금 켜기");
    assert_eq!((base["http"][1]["method"].as_str(), base["http"][1]["status"].as_u64()), (Some("POST"), Some(202)));
    let base_body = &base["http"][1]["body"];
    for key in ["status", "services", "bootNetwork", "backend", "mode", "projectId", "owner", "workspace"] {
        assert_eq!(normalized(body[key].clone()), normalized(base_body[key].clone()), "응답의 {key}");
    }
    assert!(body.get("error").is_none(), "{body}");
    // 기준 사진과 최상위 키가 다른 곳: 시험이 눈에 띄게 적는다
    let (only_here, only_node) = key_diff(&body, base_body);
    eprintln!("응답 키 차이: 이 엔진에만={only_here:?} Node에만={only_node:?}");
    assert_eq!(only_here, Vec::<String>::new(), "이 엔진에만 있는 키");
    // `repository`는 기준 사진의 원본 프로젝트가 git 저장소라서만 있다. 이 시험의 원본은 git 저장소가 아니다(엔진 차이가 아니라 시험 재료의 차이)
    assert_eq!(only_node, ["repository"], "Node 기준 사진에만 있는 키");

    // 이벤트 열: 기준 사진의 `events.platform`에서 `snapshot_sync` 뒤. 켜기 코어가 낸 열이 그대로 `/boot`로 일어난다
    wait_until("ready 이벤트", || tap.after_sync().iter().any(|frame| frame["type"] == "status" && frame["status"] == "ready")).await;
    let base_frames = base["events"]["platform"].as_array().unwrap();
    let sync_at = base_frames.iter().position(|frame| frame["type"] == "snapshot_sync").unwrap();
    let expected: Vec<Value> = base_frames[sync_at + 1..].iter().cloned().map(normalized).collect();
    // 기준 사진 도구는 5초 타이머의 `usage`를 소음으로 빼고 적는다(harness `NOISE_EVENTS`). 같게 뺀다. 이 시나리오의 가짜 docker는 로그 줄을 내지 않는다
    let got: Vec<Value> = tap.after_sync().into_iter().filter(|frame| frame["type"] != "usage").map(normalized).collect();
    assert_eq!(got, expected, "기준 사진(desk-boot)의 이벤트 열과 다릅니다");

    // 저장 파일의 상태는 ready
    let stored = world.stored(&session.id);
    assert_eq!(stored["snapshot"]["status"], "ready");
    assert_eq!(normalized(stored["history"].clone()), normalized(base["disk"]["sessionJson"]["history"].clone()));
    assert_eq!(world.count("build"), 1);
    assert_eq!(world.count("down"), 0, "{:?}", world.calls());
}

#[tokio::test]
async fn 이미_켜진_세션을_다시_켜도_202이고_docker도_이벤트도_더하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let first = boot(&engine, &session.id).await;
    assert_eq!(first.status(), 202);
    let tap = EventTap::open(&engine, &session.id).await;
    // ready 뒤 감시(로그·사용량 읽기, ADR-272)의 호출은 빼고 켜는 호출(build·up·down)만 본다
    let boot_calls = || world.count("build") + world.count("up") + world.count("down") + world.count("start");
    let calls_before = boot_calls();
    let stored_before = std::fs::read(world.stored_path(&session.id)).unwrap();

    let second = boot(&engine, &session.id).await;
    assert_eq!(second.status(), 202);
    // 두 응답 사이에 5초 타이머가 처음 읽은 사용량(`usage`)이 끼어들 수 있다(켠 직후 한 번 읽는 때에 달렸다)
    assert_eq!(without_timer_usage(json_of(&second)), without_timer_usage(json_of(&first)));
    // 기준 사진의 같은 단계도 202이고 본문이 앞과 같다
    let base = baseline();
    assert_eq!((base["http"][2]["step"].as_str(), base["http"][2]["status"].as_u64()), (Some("이미 켜진 세션 켜기"), Some(202)));
    assert_eq!(base["http"][2]["body"], base["http"][1]["body"]);
    assert_eq!(boot_calls(), calls_before, "이미 켜진 세션인데 켜는 docker 호출을 더했습니다");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let platform: Vec<Value> = tap.after_sync().into_iter().filter(|frame| !matches!(frame["type"].as_str(), Some("usage" | "log" | "sandbox_link"))).collect();
    assert!(platform.is_empty(), "{platform:?}");
    assert_eq!(std::fs::read(world.stored_path(&session.id)).unwrap(), stored_before);
}

// ───────────────────────── 거절 ─────────────────────────

#[tokio::test]
async fn 켜기_전_거름에_걸리면_501이고_표_이벤트_저장_파일_docker가_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML_DATABASES, COMPOSE_DATABASES).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(true), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let snapshot_before = snapshot(&engine, &session.id).await;
    let stored_before = std::fs::read(world.stored_path(&session.id)).unwrap();

    for _ in 0..2 {
        let response = boot(&engine, &session.id).await;
        assert_eq!(response.status(), 501, "{}", String::from_utf8_lossy(&response.body));
        assert!(error_of(&response).contains("databases"), "{}", error_of(&response));
    }
    assert_eq!(engine.app.boot_core_status(&session.id), Some("idle"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    assert!(tap.after_sync().is_empty(), "{:?}", tap.after_sync());
    assert_eq!(snapshot(&engine, &session.id).await, snapshot_before);
    assert_eq!(std::fs::read(world.stored_path(&session.id)).unwrap(), stored_before);
}

#[tokio::test]
async fn 켜기가_실패하면_502와_이유를_답하고_failed로_남으며_고친_뒤_다시_켜진다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let stderr = "failed to solve: process \"/bin/sh -c npm ci\" did not complete successfully: exit code: 1\n";
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", stderr)])).await;
    let tap = EventTap::open(&engine, &session.id).await;

    let response = boot(&engine, &session.id).await;
    let reason = format!("docker compose build 실패 ({})\n{}", session.sandbox, stderr.trim_end());
    assert_eq!((response.status(), error_of(&response)), (502, format!("샌드박스를 켜지 못했습니다: {reason}")));
    let after = snapshot(&engine, &session.id).await;
    assert_eq!((after["status"].as_str(), after["error"].as_str()), (Some("failed"), Some(reason.as_str())));
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "failed");
    wait_until("failed 이벤트", || tap.after_sync().last().is_some_and(|frame| frame["status"] == "failed")).await;
    assert_eq!(tap.types(), ["notice", "status", "service", "status"]);
    assert_eq!(world.count("down"), 0, "실패했는데 샌드박스를 내렸습니다");
    assert_eq!(world.count("up"), 0);

    // 고친 뒤 다시: 새 켜기로 build부터 다시 하고 앞의 오류를 지운다(Node는 실패를 캐시하지 않는다)
    world.reset_docker();
    world.answers(&success_answers());
    let again = boot(&engine, &session.id).await;
    assert_eq!(again.status(), 202, "{}", String::from_utf8_lossy(&again.body));
    let ready = json_of(&again);
    assert_eq!(ready["status"], "ready");
    assert!(ready.get("error").is_none(), "{ready}");
    assert_eq!(world.count("build"), 1);
}

#[tokio::test]
async fn 멈춘_세션은_409이고_이미_지운_세션은_404이며_docker를_부르지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    assert_eq!(boot(&engine, &session.id).await.status(), 202);
    let stopped = send(&engine, "DELETE", &format!("/api/sessions/{}", session.id), None).await;
    assert_eq!(stopped.status(), 200, "{}", String::from_utf8_lossy(&stopped.body));
    world.reset_docker();

    let response = boot(&engine, &session.id).await;
    assert_eq!((response.status(), error_of(&response).as_str()), (409, "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다"));
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    assert_eq!(snapshot(&engine, &session.id).await["status"], "stopped");

    let removed = send(&engine, "POST", &format!("/api/sessions/{}/delete", session.id), Some("{}")).await;
    assert_eq!(removed.status(), 200);
    let gone = boot(&engine, &session.id).await;
    assert_eq!((gone.status(), error_of(&gone).as_str()), (404, "세션을 찾을 수 없습니다"));
}

#[tokio::test]
async fn 없는_세션은_404이고_보관_세션은_409이며_모르는_경로와_메서드는_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    // 이 프로세스가 만들지 않은(복구로 올린) 보관 세션: 죽은 pid가 주인이고 멈춘 상태
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    let home = world.sessions.join("old-aaaaaaaa");
    std::fs::create_dir_all(home.join(".git/b-studio")).unwrap();
    let text = format!(
        r#"{{"version":1,"savedAt":"2026-11-01T00:00:00.000Z","owner":{{"pid":{dead}}},"snapshot":{{"id":"aaaaaaaa","projectId":"old","projectName":"old","status":"stopped","mode":"claude-code","running":false,"services":[],"checkpoints":[],"workDir":{}}},"history":[],"sandbox":{{"id":"studio-old-abc123","provider":"local-docker"}}}}"#,
        serde_json::to_string(&home.to_string_lossy()).unwrap()
    );
    std::fs::write(home.join(".git/b-studio/session.json"), text).unwrap();
    let engine = start(&world).await;
    assert_eq!(snapshot(&engine, "aaaaaaaa").await["status"], "stopped");

    let archived = boot(&engine, "aaaaaaaa").await;
    assert_eq!((archived.status(), error_of(&archived).as_str()), (409, "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다"));
    let missing = boot(&engine, "nosuch01").await;
    assert_eq!((missing.status(), error_of(&missing).as_str()), (404, "세션을 찾을 수 없습니다"));
    // 쓰는 법이 다른 요청은 이 라우트가 아니다
    assert_eq!(send(&engine, "GET", "/api/sessions/aaaaaaaa/boot", None).await.status(), 501);
    assert_eq!(send(&engine, "POST", "/api/sessions/aaaaaaaa/boot/", None).await.status(), 501);
    assert_eq!(send(&engine, "POST", "/api/sessions/a%61/boot", None).await.status(), 501);
    assert!(world.calls().is_empty(), "{:?}", world.calls());
}

#[tokio::test]
async fn 남의_세션은_403이고_만든_사람과_관리자는_켠다() {
    let _serial = SERIAL.lock().await;
    const SECRET: &str = "0123456789abcdef0123456789abcdef-secret";
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { extra_env: vec![("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET), ("JANGSEUNG_AUTH_ADMINS", "root")] }).await;
    let as_user = |user: &'static str| -> Vec<(&'static str, &'static str)> { vec![("x-b-studio-proxy-secret", SECRET), ("x-forwarded-user", user)] };
    world.answers(&[("config.out".to_owned(), config_answer(false))]);
    let made = send_as(&engine, "POST", "/api/sessions", &as_user("dev"), Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", String::from_utf8_lossy(&made.body));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    let sandbox = world.stored(&id)["sandbox"]["id"].as_str().unwrap().to_owned();
    std::fs::write(world.bin.join("sandbox.id"), &sandbox).unwrap();
    world.reset_docker();
    world.answers(&success_answers());
    let path = format!("/api/sessions/{id}/boot");

    let other = send_as(&engine, "POST", &path, &as_user("eve"), None).await;
    assert_eq!((other.status(), error_of(&other).as_str()), (403, "이 세션은 dev님이 만들었습니다. 만든 사람이나 관리자만 바꿀 수 있습니다"));
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    assert_eq!(json_of(&send_as(&engine, "GET", &format!("/api/sessions/{id}"), &as_user("eve"), None).await)["status"], "idle");

    assert_eq!(send_as(&engine, "POST", &path, &as_user("dev"), None).await.status(), 202);
    // 관리자도 켠 세션을 다시 켤 수 있다(이미 ready)
    assert_eq!(send_as(&engine, "POST", &path, &as_user("root"), None).await.status(), 202);
    assert_eq!(world.count("build"), 1);
}

// ───────────────────────── 겹침·끊김 ─────────────────────────

#[tokio::test]
async fn 켜는_중에_같은_요청이_또_오면_같은_켜기의_끝을_기다려_둘_다_202이고_build는_한_번이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.sleep", "0.5")])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let first = boot(&engine, &session.id);
    let second = async {
        wait_until("build 호출", || world.count("build") == 1).await;
        boot(&engine, &session.id).await
    };
    let (a, b) = tokio::join!(first, second);
    assert_eq!((a.status(), b.status()), (202, 202), "{} / {}", String::from_utf8_lossy(&a.body), String::from_utf8_lossy(&b.body));
    assert_eq!(json_of(&a)["status"], "ready");
    assert_eq!(without_timer_usage(json_of(&b)), without_timer_usage(json_of(&a)));
    assert_eq!(world.count("build"), 1, "{:?}", world.calls());
    // ready 뒤에는 감시 이벤트(usage·log·sandbox_link)가 이어질 수 있어 마지막 틀이 아니라 ready 상태 이벤트가 있는지 본다
    wait_until("ready 이벤트", || tap.after_sync().iter().any(|frame| frame["type"] == "status" && frame["status"] == "ready")).await;
    assert_eq!(tap.after_sync().iter().filter(|frame| frame["type"] == "notice").count(), 1);
}

#[tokio::test]
async fn 켜는_중에_같이_실패하면_둘_다_같은_502를_받는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", "함께 실패\n"), ("build.sleep", "0.4")])).await;
    let first = boot(&engine, &session.id);
    let second = async {
        wait_until("build 호출", || world.count("build") == 1).await;
        boot(&engine, &session.id).await
    };
    let (a, b) = tokio::join!(first, second);
    assert_eq!((a.status(), b.status()), (502, 502));
    assert_eq!(error_of(&a), error_of(&b));
    assert!(error_of(&a).contains("함께 실패"), "{}", error_of(&a));
    assert_eq!(world.count("build"), 1);
}

#[tokio::test]
async fn 요청이_끊겨도_켜기는_끝까지_돌아_ready와_저장이_남는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.sleep", "1")])).await;
    {
        let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
        let request = format!("POST /api/sessions/{}/boot HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nContent-Length: 0\r\n\r\n", session.id, engine.token);
        stream.write_all(request.as_bytes()).await.unwrap();
        wait_until("build 호출", || world.count("build") == 1).await;
        // 답을 받기 전에 연결을 끊는다
    }
    wait_until("저장 파일 ready", || world.stored(&session.id)["snapshot"]["status"] == "ready").await;
    assert_eq!(snapshot(&engine, &session.id).await["status"], "ready");
    assert_eq!(world.count("build"), 1);
    // 끊긴 뒤 다시 부르면 이미 ready라 켜는 docker 호출을 더하지 않는다(ready 뒤 감시의 읽기 호출은 빼고 센다, ADR-272)
    let boot_calls = || world.count("build") + world.count("up") + world.count("down") + world.count("start");
    let calls = boot_calls();
    assert_eq!(boot(&engine, &session.id).await.status(), 202);
    assert_eq!(boot_calls(), calls);
}

#[tokio::test]
async fn 켠_뒤_로그_따라가기와_사용량_감시가_시작된다() {
    // ADR-271은 감시가 없는 지금 상태를 못 박아 두었다. ADR-272가 감시를 이었으므로 거꾸로다(자세한 대조는 `engine_boot_watchers`)
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    assert_eq!(boot(&engine, &session.id).await.status(), 202);
    // Node는 ready 뒤 로그를 따라가고(`logs --follow --tail 100`) 시작하자마자 사용량을 읽는다
    wait_until("사용량 이벤트", || tap.after_sync().iter().any(|frame| frame["type"] == "usage")).await;
    let follows: Vec<Vec<String>> = world.calls().into_iter().filter(|args| args.iter().any(|arg| arg == "--follow")).collect();
    assert_eq!(follows.len(), 1, "{follows:?}");
    assert!(follows[0].ends_with(&["logs", "--follow", "--no-color", "--timestamps", "--tail", "100"].map(String::from)), "{:?}", follows[0]);
    assert_eq!(world.count("stats"), 2, "부팅 네트워크 한 번과 시작하자마자 읽은 한 번");
}
