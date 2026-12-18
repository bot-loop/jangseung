mod common;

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

const BASE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
/// 기준 사진(`desk-boot`)의 이벤트 열에는 로그 줄도 사용량도 없다(Node의 기준 사진 도구가 사용량을 소음으로 뺀다)
const BASELINE: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/desk-boot.json");

/// 따라가는 로그(`logs --follow`)를 흉내 내는 앞머리. 호출을 `follow.log`에, 프로세스 번호를 `follow.pids`에 남기고 `follow.lines`를 내보낸 뒤 끝나지 않고 멈춰 있는다(실제 `--follow`처럼).
/// 따라가지 않는 호출(`logs --no-color …`)과 그 밖의 호출은 아래 기본 가짜 docker가 그대로 받는다
const FOLLOW_PRELUDE: &str = "#!/bin/sh
D=$(dirname \"$0\")
case \" $* \" in
  *\" logs --follow \"*)
    printf '%s\\n' \"$*\" >> \"$D/follow.log\"
    echo $$ >> \"$D/follow.pids\"
    if [ -f \"$D/follow.fail\" ]; then exit 1; fi
    if [ -f \"$D/follow.lines\" ]; then cat \"$D/follow.lines\"; fi
    exec sleep 600
    ;;
esac
";

fn fake_docker() -> String {
    let rest = BASE_DOCKER.split_once('\n').map(|(_, rest)| rest).unwrap_or(BASE_DOCKER);
    format!("{FOLLOW_PRELUDE}{rest}")
}

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const INSPECT: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";

fn config_answer(with_db: bool) -> String {
    if with_db { "{\"name\":\"x\",\"services\":{\"app\":{},\"db\":{},\"b-studio-edge\":{}}}".to_owned() } else { "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}".to_owned() }
}

/// 성공하는 가짜 docker의 답(서비스 하나 `app`, 부팅 네트워크는 수신 1000·송신 2000)
fn success_answers() -> Vec<(String, String)> {
    let pairs: [(&str, &str); 8] = [
        ("config.out", "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}"),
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
        common::write_executable(&docker, &fake_docker());
        let claude = bin.join("claude");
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

    /// 따라가는 로그 호출(`logs --follow`)의 인자 글(호출마다 한 줄)
    fn follow_calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.bin.join("follow.log")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    /// 따라가는 로그 호출의 프로세스 번호(`exec sleep`으로 바뀌어도 같은 번호다)
    fn follow_pids(&self) -> Vec<u32> {
        std::fs::read_to_string(self.bin.join("follow.pids")).unwrap_or_default().lines().filter_map(|line| line.trim().parse().ok()).collect()
    }

    /// 따라가는 로그 호출 중 지금 살아 있는 것
    fn alive_followers(&self) -> Vec<u32> {
        self.follow_pids().into_iter().filter(|pid| pid_alive(*pid)).collect()
    }

    /// 따라가는 로그가 내보낼 줄을 정한다(호출 전에 놓는다)
    fn follow_lines(&self, text: &str) {
        std::fs::write(self.bin.join("follow.lines"), text).unwrap();
    }
}

/// 이 번호의 프로세스가 있는가(`kill -0`: 신호를 보내지 않고 존재만 본다)
fn pid_alive(pid: u32) -> bool {
    std::process::Command::new("kill").arg("-0").arg(pid.to_string()).stderr(std::process::Stdio::null()).status().map(|status| status.success()).unwrap_or(false)
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

/// 켜기의 간격을 줄인 시험용 옵션
fn fast_options(usage_interval: Duration, file_poll: Duration, file_debounce: Duration) -> BootOptions {
    BootOptions { dependency_poll_ms: 20, usage_interval, file_poll, file_debounce, readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() }, ..BootOptions::default() }
}

/// 엔진을 띄우는 조절 값
#[derive(Default)]
struct Opts<'a> {
    extra_env: Vec<(&'a str, &'a str)>,
    /// 사용량 읽기 주기(비면 시험용 200밀리초)
    usage_interval: Option<Duration>,
    /// 파일 감시가 훑는 주기(비면 시험용 50밀리초)
    file_poll: Option<Duration>,
    /// 파일 감시가 변경을 묶는 시간(비면 시험용 150밀리초)
    file_debounce: Option<Duration>,
    watch_panic: bool,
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
    let mut app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options(
        opts.usage_interval.unwrap_or(Duration::from_millis(200)),
        opts.file_poll.unwrap_or(Duration::from_millis(50)),
        opts.file_debounce.unwrap_or(Duration::from_millis(150)),
    ));
    if opts.watch_panic {
        app = app.with_watch_panic();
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

fn of_type(tap: &EventTap, kind: &str) -> Vec<Value> {
    tap.after_sync().into_iter().filter(|frame| frame["type"] == kind).collect()
}

async fn stop(engine: &Engine, id: &str) -> RawResponse {
    send(engine, "DELETE", &format!("/api/sessions/{id}"), None).await
}

async fn wait_gone(what: &str, mut alive: impl FnMut() -> bool) {
    for _ in 0..400 {
        if !alive() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("끝나야 할 것이 남아 있습니다: {what}");
}

/// 컴포즈 로그의 한 줄(`서비스-번호  | 시각 글`)
const LINE_APP: &str = "app-1  | 2026-12-01T00:00:01.123456789Z hello from app";
const LINE_EDGE: &str = "b-studio-edge-1  | 2026-12-01T00:00:02.500000000Z edge says hi";

fn log_event(service: &str, text: &str, at: &str) -> Value {
    json!({"type": "log", "service": service, "text": text, "at": at})
}

/// 켜고 202를 확인한다
async fn boot_ok(engine: &Engine, id: &str) {
    let response = boot(engine, id).await;
    assert_eq!(response.status(), 202, "{}", String::from_utf8_lossy(&response.body));
}

// ───────────────────────── 로그 따라가기 ─────────────────────────

#[tokio::test]
async fn 켜면_로그를_따라가고_줄마다_log_이벤트를_낸다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    world.follow_lines(&format!("{LINE_APP}\n{LINE_EDGE}\napp-1  Started\n"));
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;

    wait_until("로그 이벤트 셋", || of_type(&tap, "log").len() >= 3).await;
    let logs = of_type(&tap, "log");
    // 서비스·글·시각(밀리초까지)이 Node의 `{type:'log', service, text, at}`와 같다. 나노초는 밀리초로 줄어든다
    assert_eq!(logs[0], log_event("app", "hello from app", "2026-12-01T00:00:01.123Z"));
    assert_eq!(logs[1], log_event("b-studio-edge", "edge says hi", "2026-12-01T00:00:02.500Z"));
    // 시각이 없는 상태 줄은 지금 시각이다
    assert_eq!((logs[2]["service"].as_str(), logs[2]["text"].as_str()), (Some("app"), Some("Started")));
    assert!(logs[2]["at"].as_str().is_some_and(|at| at.len() == 24 && at.ends_with('Z')), "{}", logs[2]);
    // 로그는 ready 뒤에 온다(Node의 `applyStatus` ready 갈래)
    let types = tap.types();
    let ready_at = tap.after_sync().iter().position(|frame| frame["type"] == "status" && frame["status"] == "ready").unwrap();
    assert!(types[..ready_at].iter().all(|kind| kind != "log" && kind != "usage"), "{types:?}");
    // 호출은 하나이고 Node의 `composeLogsArgs([], true, '100')`와 같은 인자다(서비스를 좁히지 않는다)
    let calls = world.follow_calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with(&format!("compose --project-name {} ", session.sandbox)), "{}", calls[0]);
    assert!(calls[0].ends_with(" logs --follow --no-color --timestamps --tail 100"), "{}", calls[0]);
}

#[tokio::test]
async fn 실패한_켜기가_남긴_로그_줄은_다시_켠_뒤_따라가기에서_건너뛴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let first = with(success_answers(), &[("build.code", "1"), ("build.err", "boom\n"), ("logs.100.out", LINE_APP)]);
    let session = make_session(&world, &engine, &config_answer(false), first).await;
    let tap = EventTap::open(&engine, &session.id).await;
    assert_eq!(boot(&engine, &session.id).await.status(), 502);
    wait_until("실패 때 읽은 로그 줄", || of_type(&tap, "log").len() == 1).await;
    assert!(world.follow_calls().is_empty(), "실패한 켜기가 로그를 따라가기 시작했습니다");

    // 고친 뒤 다시: 따라가기는 이미 기록에 있는 줄(서비스·시각·글이 같은 줄)을 건너뛰고 새 줄만 낸다
    world.reset_docker();
    world.answers(&success_answers());
    world.follow_lines(&format!("{LINE_APP}\n{LINE_EDGE}\n"));
    boot_ok(&engine, &session.id).await;
    wait_until("새 줄", || of_type(&tap, "log").len() == 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let logs = of_type(&tap, "log");
    assert_eq!(logs, vec![log_event("app", "hello from app", "2026-12-01T00:00:01.123Z"), log_event("b-studio-edge", "edge says hi", "2026-12-01T00:00:02.500Z")]);
}

#[tokio::test]
async fn 로그를_따라가는_docker가_실패해도_세션은_ready_그대로이고_사용량은_계속_돈다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    std::fs::write(world.bin.join("follow.fail"), "").unwrap();
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    wait_until("사용량 이벤트", || !of_type(&tap, "usage").is_empty()).await;
    assert_eq!(world.follow_calls().len(), 1);
    assert!(of_type(&tap, "log").is_empty());
    assert_eq!(snapshot(&engine, &session.id).await["status"], "ready");
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "ready");
    assert_eq!(engine.app.watchers_running(&session.id).map(|(logs, _)| logs), Some(false), "끝난 구독은 살아 있지 않다");
}

// ───────────────────────── 사용량 ─────────────────────────

#[tokio::test]
async fn 사용량은_시작하자마자_한_번_읽고_주기마다_이벤트와_스냅샷으로_낸다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;

    wait_until("사용량 이벤트 셋", || of_type(&tap, "usage").len() >= 3).await;
    let usage = of_type(&tap, "usage");
    for event in &usage {
        let keys: Vec<&str> = event.as_object().unwrap().keys().map(String::as_str).collect();
        // Node는 `{ type: 'usage', ...usage }`라 키 순서가 type, at, services다
        assert_eq!(keys, ["type", "at", "services"], "{event}");
        assert!(event["services"].as_array().is_some_and(|services| !services.is_empty()), "{event}");
        assert_eq!(event["services"], usage[0]["services"]);
    }
    let ats: Vec<&str> = usage.iter().map(|event| event["at"].as_str().unwrap()).collect();
    assert!(ats.windows(2).all(|pair| pair[0] < pair[1]), "{ats:?}");
    // 스냅샷 `usage`는 이벤트와 같은 `{at, services}`다
    let snap = snapshot(&engine, &session.id).await;
    let held = &snap["usage"];
    assert!(usage.iter().chain(of_type(&tap, "usage").iter()).any(|event| event["at"] == held["at"] && event["services"] == held["services"]), "스냅샷 usage {held}가 이벤트에 없습니다");
    assert_eq!(held.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(), ["at", "services"]);
    // 읽기마다 ps → inspect → stats --no-stream(켜는 중 부팅 네트워크 읽기 한 번 포함)
    let stats_calls = world.count("stats");
    assert!(stats_calls >= 4, "stats 호출 {stats_calls}번");
    assert!(world.calls().iter().any(|args| args.windows(3).any(|w| w == ["stats", "--no-stream", "--format"])), "{:?}", world.calls());
    // 연결 상태는 문제없음이라 sandbox_link 이벤트도 값도 없다
    assert!(of_type(&tap, "sandbox_link").is_empty());
    assert!(snap.get("sandboxLink").is_none(), "{snap}");
}

#[tokio::test]
async fn 기본_주기는_5초라_처음_한_번만_읽고_한참_뒤에야_다시_읽는다() {
    let _serial = SERIAL.lock().await;
    assert_eq!(BootOptions::default().usage_interval, Duration::from_secs(5));
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { usage_interval: Some(Duration::from_secs(5)), ..Opts::default() }).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    wait_until("처음 사용량", || of_type(&tap, "usage").len() == 1).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(of_type(&tap, "usage").len(), 1, "5초 주기인데 1.5초 안에 다시 읽었습니다");
    // 켜는 중 부팅 네트워크 한 번 + 시작하자마자 한 번
    assert_eq!(world.count("stats"), 2);
}

#[tokio::test]
async fn 읽지_못하면_연속_두_번째에_닿지_않음을_알리고_다시_읽으면_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    wait_until("처음 사용량", || !of_type(&tap, "usage").is_empty()).await;

    // 도커가 끊겼다: `compose ps`가 실패한다
    let ans = world.bin.join("ans");
    std::fs::write(ans.join("statslist.code"), "1").unwrap();
    std::fs::write(ans.join("statslist.err"), "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?\nsecond line\n").unwrap();
    wait_until("닿지 않음 알림", || of_type(&tap, "sandbox_link").iter().any(|event| event.get("link").is_some())).await;
    let events = of_type(&tap, "sandbox_link");
    let link = events.last().unwrap()["link"].clone();
    assert_eq!(link["state"], "unreachable");
    assert_eq!(link["reason"], "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?");
    assert!(link["since"].as_str().is_some_and(|since| since.ends_with('Z')), "{link}");
    assert_eq!(link.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(), ["state", "since", "reason"]);
    // 세션 상태는 그대로이고 스냅샷에 연결 상태가 실린다
    let snap = snapshot(&engine, &session.id).await;
    assert_eq!((snap["status"].as_str(), &snap["sandboxLink"]), (Some("ready"), &link));
    // 같은 연결 상태는 다시 알리지 않는다
    let usage_before = of_type(&tap, "usage").len();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(of_type(&tap, "sandbox_link").len(), events.len(), "같은 상태를 다시 알렸습니다");
    assert_eq!(of_type(&tap, "usage").len(), usage_before, "못 읽었는데 사용량 이벤트가 나왔습니다");

    // 도커가 돌아왔다
    std::fs::remove_file(ans.join("statslist.code")).unwrap();
    std::fs::remove_file(ans.join("statslist.err")).unwrap();
    wait_until("연결 회복 알림", || of_type(&tap, "sandbox_link").last().is_some_and(|event| event.get("link").is_none())).await;
    assert!(snapshot(&engine, &session.id).await.get("sandboxLink").is_none());
    wait_until("사용량 재개", || of_type(&tap, "usage").len() > usage_before).await;
    assert_eq!(snapshot(&engine, &session.id).await["status"], "ready");
}

#[tokio::test]
async fn 한_번만_못_읽으면_상태를_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    // `compose ps --all --quiet`(키 statslist)의 세 번째 호출만 실패하게 한다: 첫 호출은 켜는 중 부팅 네트워크, 둘째는 처음 읽기, 셋째가 두 번째 읽기다
    let answers = with(success_answers(), &[("statslist.3.code", "1"), ("statslist.3.err", "Cannot connect to the Docker daemon\n")]);
    let session = make_session(&world, &engine, &config_answer(false), answers).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    // 실패한 읽기는 이벤트를 내지 않는다. 그 앞뒤의 읽기 둘 + 한 번 더가 나올 때까지 기다린다
    wait_until("사용량 셋", || of_type(&tap, "usage").len() >= 3).await;
    assert!(world.count("--quiet") >= 4, "세 번째 읽기가 일어나지 않았습니다");
    // 한 번의 실패로는 연결 상태를 바꾸지 않는다(재시작 중이면 컨테이너가 잠깐 없을 수 있다)
    assert!(of_type(&tap, "sandbox_link").is_empty(), "{:?}", of_type(&tap, "sandbox_link"));
    assert!(snapshot(&engine, &session.id).await.get("sandboxLink").is_none());
}

#[tokio::test]
async fn 시각을_읽지_못한_줄에서_구독이_끝나면_docker_logs_자식도_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    // 정규식은 통과하지만 13월이라 날짜로 읽지 못한다(Node는 `new Date(at).toISOString()`이 던져 구독이 끝난다)
    world.follow_lines(&format!("{LINE_APP}\napp-1  | 2026-13-01T00:00:01Z bad month\n{LINE_EDGE}\n"));
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    wait_until("로그 따라가기가 끝남", || engine.app.watchers_running(&session.id).map(|(logs, _)| logs) == Some(false)).await;
    // 끝난 구독은 `logs --follow` 자식을 붙잡고 있지 않는다(가짜 docker는 끝나지 않고 멈춰 있다)
    wait_gone("docker logs 자식", || !world.alive_followers().is_empty()).await;
    // 엔진은 첫 줄을 기록에 쌓은 뒤에 구독을 끝내지만, 그 이벤트가 이 시험의 소켓(`EventTap`)에 닿는 것은 따로 비동기다. 닿기를 기다린 뒤 단언한다(#1913)
    wait_until("첫 줄의 log 이벤트가 닿음", || !of_type(&tap, "log").is_empty()).await;
    assert_eq!(of_type(&tap, "log"), vec![log_event("app", "hello from app", "2026-12-01T00:00:01.123Z")]);
    // 사용량은 계속 돌고 세션은 ready 그대로다
    let before = of_type(&tap, "usage").len();
    wait_until("사용량이 계속 돎", || of_type(&tap, "usage").len() > before).await;
    assert_eq!(snapshot(&engine, &session.id).await["status"], "ready");
}

// ───────────────────────── 끊기 ─────────────────────────

#[tokio::test]
async fn 멈추면_로그_따라가기와_사용량_읽기가_끝나고_docker_자식이_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    world.follow_lines(&format!("{LINE_APP}\n"));
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    wait_until("로그와 사용량", || !of_type(&tap, "log").is_empty() && of_type(&tap, "usage").len() >= 2).await;
    assert_eq!(world.alive_followers().len(), 1);
    assert_eq!(engine.app.watchers_running(&session.id), Some((true, true)));

    let stopped = stop(&engine, &session.id).await;
    assert_eq!(stopped.status(), 200, "{}", String::from_utf8_lossy(&stopped.body));
    // 멈추기가 돌아왔을 때 감시는 이미 끝났다(단계가 끝나기를 기다린다)
    assert_eq!(engine.app.watchers_running(&session.id), Some((false, false)));
    wait_gone("docker logs 자식", || !world.alive_followers().is_empty()).await;
    let (usage_count, stats_calls, log_count) = (of_type(&tap, "usage").len(), world.count("stats"), of_type(&tap, "log").len());
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!((of_type(&tap, "usage").len(), world.count("stats"), of_type(&tap, "log").len()), (usage_count, stats_calls, log_count), "멈춘 뒤에도 감시가 돕니다");
    assert_eq!(snapshot(&engine, &session.id).await["status"], "stopped");
    // 멈춘 세션의 스냅샷에는 연결 상태가 남지 않는다
    assert!(snapshot(&engine, &session.id).await.get("sandboxLink").is_none());
}

#[tokio::test]
async fn 켜기가_실패하면_감시를_시작하지_않고_고친_뒤_켜면_감시는_하나뿐이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", "boom\n")])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    assert_eq!(boot(&engine, &session.id).await.status(), 502);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(world.follow_calls().is_empty());
    assert!(of_type(&tap, "usage").is_empty());
    assert_eq!(engine.app.watchers_running(&session.id), Some((false, false)));

    world.reset_docker();
    world.answers(&success_answers());
    boot_ok(&engine, &session.id).await;
    wait_until("사용량", || !of_type(&tap, "usage").is_empty()).await;
    // 이미 켜진 세션에 다시 켜기를 불러도 감시는 늘지 않는다
    boot_ok(&engine, &session.id).await;
    assert_eq!(world.follow_calls().len(), 1);
    assert_eq!(world.alive_followers().len(), 1);
    // 주기 200밀리초에서 1초 동안 읽기는 한 줄기의 몫(대략 5번)이다. 두 줄기면 대략 10번이다
    let from = of_type(&tap, "usage").len();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let reads = of_type(&tap, "usage").len() - from;
    assert!((3..=7).contains(&reads), "1초 동안 사용량 {reads}번(한 줄기면 5번 안팎)");
}

#[tokio::test]
async fn 서버가_종료_신호를_받으면_감시가_끝나고_docker_자식이_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    world.follow_lines(&format!("{LINE_APP}\n"));
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    wait_until("로그와 사용량", || !of_type(&tap, "log").is_empty() && of_type(&tap, "usage").len() >= 2).await;
    assert_eq!(world.alive_followers().len(), 1);

    engine.app.shutdown();
    wait_gone("docker logs 자식", || !world.alive_followers().is_empty()).await;
    assert_eq!(engine.app.watchers_running(&session.id), Some((false, false)));
    // 종료 정리가 띄운 명령(compose down)이 읽기 호출을 늘릴 수 있으므로 stats 호출과 사용량 이벤트만 센다
    let (usage_count, stats_calls) = (of_type(&tap, "usage").len(), world.count("stats"));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!((of_type(&tap, "usage").len(), world.count("stats")), (usage_count, stats_calls), "종료 뒤에도 사용량을 읽습니다");
}

// ───────────────────────── 실패가 번지지 않음 ─────────────────────────

#[tokio::test]
async fn 감시가_패닉해도_세션_상태는_ready_그대로이고_멈추기도_된다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start_with(&world, Opts { watch_panic: true, ..Opts::default() }).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    wait_gone("패닉한 감시", || engine.app.watchers_running(&session.id) != Some((false, false))).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let snap = snapshot(&engine, &session.id).await;
    assert_eq!((snap["status"].as_str(), snap.get("error")), (Some("ready"), None));
    assert_eq!(world.stored(&session.id)["snapshot"]["status"], "ready");
    assert_eq!(engine.app.boot_core_status(&session.id), Some("ready"));
    assert!(of_type(&tap, "log").is_empty() && of_type(&tap, "usage").is_empty());
    assert!(world.follow_calls().is_empty());
    assert_eq!(world.count("stats"), 1, "켤 때의 부팅 네트워크 읽기뿐이어야 합니다");
    // 파일 감시도 패닉으로 끝났다: 파일을 바꿔도 알림이 없다
    wait_gone("패닉한 파일 감시", || engine.app.file_watch_running(&session.id) != Some(false)).await;
    std::fs::write(work_dir(&engine, &session.id).await.join("app/after-panic.txt"), "x").unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(of_type(&tap, "files_changed").is_empty());
    // 이어서 멈추기도 된다
    let stopped = stop(&engine, &session.id).await;
    assert_eq!(stopped.status(), 200, "{}", String::from_utf8_lossy(&stopped.body));
    assert_eq!(snapshot(&engine, &session.id).await["status"], "stopped");
}

#[tokio::test]
async fn 켜기_기준_사진에는_로그도_사용량도_없어_그_이벤트를_뺀_열이_같다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    wait_until("사용량", || !of_type(&tap, "usage").is_empty()).await;
    // 기준 사진의 열(`notice → status → service ×3 → boot_network → status`)은 감시 이벤트가 없다: Node의 사진 도구가 사용량을 소음으로 빼고, 가짜 docker의 로그는 비어 있다
    let base: Value = serde_json::from_str(BASELINE).unwrap();
    let base_types: Vec<&str> = base["events"]["platform"].as_array().unwrap().iter().map(|frame| frame["type"].as_str().unwrap()).skip_while(|kind| *kind != "snapshot_sync").skip(1).collect();
    assert_eq!(base_types, ["notice", "status", "service", "service", "service", "boot_network", "status"]);
    let ours: Vec<String> = tap.types().into_iter().filter(|kind| kind != "usage").collect();
    assert_eq!(ours, base_types);
}

// ───────────────────────── 파일 감시(ADR-346) ─────────────────────────

/// 세션의 작업 폴더(감시하는 프로젝트 루트)
async fn work_dir(engine: &Engine, id: &str) -> PathBuf {
    PathBuf::from(snapshot(engine, id).await["workDir"].as_str().expect("workDir"))
}

fn files_changed(revision: u64) -> Value {
    json!({"type": "files_changed", "revision": revision})
}

#[tokio::test]
async fn 켜자마자_바꾼_파일들을_한_번으로_묶어_알리고_수정_번호를_올리며_멈출_때_저장한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    // 묶는 시간을 길게(3초) 둔다: 아래 세 변경은 0.25초씩 떨어져 있어(훑기 50밀리초의 몇 배) 서로 다른 훑기에 보이지만, 기계가 느려도 한 창에 든다
    let engine = start_with(&world, Opts { file_debounce: Some(Duration::from_secs(3)), ..Opts::default() }).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    // 켜기 응답이 오자마자 바꾼다: 감시는 켜기가 끝나기 전에 지금 모습을 잡아 두었으므로 이 변경을 본다
    let dir = work_dir(&engine, &session.id).await;
    std::fs::write(dir.join("app/readme.txt"), "바뀐 데모\n").unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    std::fs::write(dir.join("app/new.txt"), "새 파일\n").unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    std::fs::create_dir(dir.join("app/empty")).unwrap();
    wait_until("첫 파일 변경 알림", || !of_type(&tap, "files_changed").is_empty()).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let events = of_type(&tap, "files_changed");
    assert_eq!(events, vec![files_changed(1)], "세 변경이 한 알림으로 묶여야 합니다");
    // Node의 `{ type: 'files_changed', revision }`과 키 순서가 같다
    assert_eq!(events[0].as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(), ["type", "revision"]);
    assert_eq!(snapshot(&engine, &session.id).await["fileRevision"], 1);

    // 알림이 나간 뒤의 변경은 다음 알림이다
    std::fs::remove_file(dir.join("app/new.txt")).unwrap();
    wait_until("둘째 파일 변경 알림", || of_type(&tap, "files_changed").len() >= 2).await;
    assert_eq!(of_type(&tap, "files_changed"), vec![files_changed(1), files_changed(2)]);
    assert_eq!(snapshot(&engine, &session.id).await["fileRevision"], 2);
    // `files_changed`는 기록에 쌓지 않는 이벤트다(되감기 열에 남지 않는다). 올린 값은 저장 파일의 스냅샷에 실린다
    let stopped = stop(&engine, &session.id).await;
    assert_eq!(stopped.status(), 200, "{}", String::from_utf8_lossy(&stopped.body));
    assert_eq!(world.stored(&session.id)["snapshot"]["fileRevision"], 2);
    let replay = EventTap::open(&engine, &session.id).await;
    assert!(replay.frames().iter().all(|frame| frame["type"] != "files_changed"), "기록에 파일 변경 알림이 쌓였습니다");
}

#[tokio::test]
async fn 숨기는_경로의_변경과_처음부터_있던_파일은_알리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    let dir = work_dir(&engine, &session.id).await;
    // 생성물 폴더·`.git`·`.env` 계열·릴레이 임시 이름(`isDeniedPath`)
    for path in ["node_modules/pkg", "app/build", "app/.next"] {
        std::fs::create_dir_all(dir.join(path)).unwrap();
    }
    for file in [".git/jangseung-test", "node_modules/pkg/index.js", ".env", "app/.env.local", "app/.env.example", "app/build/out.js", "app/.next/x", "app/x.b-studio-relay-1-y"] {
        std::fs::write(dir.join(file), "x").unwrap();
    }
    // 훑기 50밀리초·묶기 150밀리초의 몇 배를 기다린다
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(of_type(&tap, "files_changed").is_empty(), "{:?}", of_type(&tap, "files_changed"));
    assert!(snapshot(&engine, &session.id).await.get("fileRevision").is_none());
    // 감시는 살아 있다: 숨기지 않는 경로를 바꾸면 첫 알림(1)이다
    std::fs::write(dir.join("app/ok.txt"), "x").unwrap();
    wait_until("파일 변경 알림", || !of_type(&tap, "files_changed").is_empty()).await;
    assert_eq!(of_type(&tap, "files_changed"), vec![files_changed(1)]);
}

#[tokio::test]
async fn 멈추면_파일_감시가_끝나고_묶던_알림도_그_뒤의_변경도_알리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    // 묶는 시간을 길게(2초) 두어 멈추기가 묶는 창 안에 든다
    let engine = start_with(&world, Opts { file_debounce: Some(Duration::from_secs(2)), ..Opts::default() }).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    assert_eq!(engine.app.file_watch_running(&session.id), Some(true));
    let dir = work_dir(&engine, &session.id).await;
    std::fs::write(dir.join("app/pending.txt"), "x").unwrap();
    // 훑기(50밀리초)가 몇 번 돌아 변경을 본 뒤에 멈춘다
    tokio::time::sleep(Duration::from_millis(300)).await;
    let stopped = stop(&engine, &session.id).await;
    assert_eq!(stopped.status(), 200, "{}", String::from_utf8_lossy(&stopped.body));
    // 멈추기가 돌아왔을 때 감시는 이미 끝났다(단계가 끝나기를 기다린다)
    assert_eq!(engine.app.file_watch_running(&session.id), Some(false));
    std::fs::write(dir.join("app/after-stop.txt"), "x").unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(of_type(&tap, "files_changed").is_empty(), "{:?}", of_type(&tap, "files_changed"));
    assert!(snapshot(&engine, &session.id).await.get("fileRevision").is_none());
    assert!(world.stored(&session.id)["snapshot"].get("fileRevision").is_none());
}

#[tokio::test]
async fn 켜기가_실패하면_파일_감시를_시작하지_않고_고친_뒤_켜면_감시는_하나뿐이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), with(success_answers(), &[("build.code", "1"), ("build.err", "boom\n")])).await;
    let tap = EventTap::open(&engine, &session.id).await;
    assert_eq!(boot(&engine, &session.id).await.status(), 502);
    assert_eq!(engine.app.file_watch_running(&session.id), Some(false));
    let dir = work_dir(&engine, &session.id).await;
    std::fs::write(dir.join("app/while-failed.txt"), "x").unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(of_type(&tap, "files_changed").is_empty());

    world.reset_docker();
    world.answers(&success_answers());
    boot_ok(&engine, &session.id).await;
    // 이미 켜진 세션에 다시 켜기를 불러도 감시는 늘지 않는다
    boot_ok(&engine, &session.id).await;
    assert_eq!(engine.app.file_watch_running(&session.id), Some(true));
    // 감시가 둘이면 한 변경에 알림이 둘(1, 2)이다. 실패한 켜기 동안의 변경은 켜기 전 모습에 들어 있어 알리지 않는다
    std::fs::write(dir.join("app/once.txt"), "x").unwrap();
    wait_until("파일 변경 알림", || !of_type(&tap, "files_changed").is_empty()).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(of_type(&tap, "files_changed"), vec![files_changed(1)]);
}

#[tokio::test]
async fn 서버가_종료_신호를_받으면_파일_감시가_끝나고_그_뒤의_변경은_알리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new(STUDIO_YAML, COMPOSE_YAML).await;
    let engine = start(&world).await;
    let session = make_session(&world, &engine, &config_answer(false), success_answers()).await;
    let tap = EventTap::open(&engine, &session.id).await;
    boot_ok(&engine, &session.id).await;
    assert_eq!(engine.app.file_watch_running(&session.id), Some(true));
    let dir = work_dir(&engine, &session.id).await;

    engine.app.shutdown();
    wait_gone("파일 감시", || engine.app.file_watch_running(&session.id) == Some(true)).await;
    std::fs::write(dir.join("app/after-shutdown.txt"), "x").unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(of_type(&tap, "files_changed").is_empty(), "{:?}", of_type(&tap, "files_changed"));
}
