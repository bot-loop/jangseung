//! 보관 세션(이전 서버가 남긴 세션)의 다시 켜기(ADR-371, #1944): 서버를 한 번 띄워 세션을 만들고 멈춘 뒤 서버를 끝내고 다시 띄우면 그 세션은 보관 세션이다.
//! `POST /api/sessions/:id/resume`이 저장 파일에서 옛 켜기 값을 만들어 같은 길(`resume_run`)로 이어 가는지 실제 소켓·가짜 docker·가짜 CLI로 본다.
//! 진짜 docker·모델·CLI·Node·GitHub·3000번 포트를 쓰지 않는다: `docker`는 켜기 시험과 같은 가짜(`vectors/boot-fake-docker.sh`), `claude`는 띄운 인자를 적고 화면에 한 줄을 찍는 가짜 스크립트다.
//! 모든 폴더는 임시 폴더다. 기계에 달린 값(임시 경로·포트·시각·샌드박스 id)은 기대값에 넣지 않는다. 프로세스 환경(`TMPDIR`)을 바꾸므로 시험은 한 번에 하나씩 돈다(`SERIAL`).
#![allow(dead_code, unused_imports)]
mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use common::{raw_request, RawResponse};
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::TerminalMessage;
use jangseung_server::engine::terminal_scrollback::{scrollback_file, settle_stops, SCROLLBACK_MARK};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const INSPECT: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";
const SCREEN_LINE: &str = "화면 한 줄";
const OPEN: &str = r#"{"action":"open","cols":80,"rows":24}"#;
/// 기억한 CLI 대화(이어 붙일 수 있는 꼴)
const CONVERSATION: &str = "0f9c3a52-1111-4222-8333-444455556666";
/// 이 엔진이 쓰는 꼴의 사용량 장부
const LEDGER: &str = r#"{"version":1,"main":{"usageByModel":{"m":{"inputTokens":7,"outputTokens":1,"cacheReadTokens":0,"cacheWriteTokens":0}},"calls":1,"lastUsageAt":5,"cliCostUsd":0.5},"claude":[],"conversations":[],"children":[],"pendingNames":[]}"#;
const ORIGIN: &str = "https://example.invalid/demo.git";

const NOT_STOPPED: &str = "샌드박스를 중지한 세션만 이어서 작업할 수 있습니다";
const RESUMING: &str = "이미 이어서 작업할 준비를 하는 중입니다";
const HOME_MISMATCH: &str = "저장 파일이 가리키는 폴더가 이 세션의 폴더와 달라 이어서 작업하지 않았습니다. 저장 파일이 바뀌었거나 손상됐을 수 있습니다";
const NO_WORK_COPY: &str = "작업 복사본이 없어 이어서 작업할 수 없습니다";
const CLEANING: &str = "이전 샌드박스를 정리하는 중이라 아직 이어서 작업할 수 없습니다. 정리가 끝난 뒤 다시 시도하세요";

fn success_answers() -> Vec<(String, String)> {
    let inspect = INSPECT;
    let pairs: [(&str, &str); 8] = [
        ("config.out", "{\"name\":\"x\",\"services\":{\"app\":{}}}"),
        ("list.out", "c1\nc2\n"),
        ("inspect.out", inspect),
        ("statslist.out", "c1\nc2\n"),
        ("stats.out", "{\"Name\":\"c1\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"1kB / 2kB\"}\n{\"Name\":\"c2\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"2.5kB / 3kB\"}\n"),
        ("state.app.out", "{\"Service\":\"app\",\"State\":\"running\"}\n"),
        ("port.20000.out", "0.0.0.0:@HTTP@\n"),
        ("exec.app.out", "20 500 sleep 100\n3 40 sh\n"),
    ];
    pairs.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())).collect()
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
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway"), &root.join("state")] {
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
        // 가짜 claude: `auth status`에는 로그인된 척하고, 그 밖에는 받은 인자를 적고 화면에 한 줄을 찍은 뒤 오래 잠든다(PTY가 닫히면 SIGHUP으로 끝난다)
        let log = root.join("claude.log");
        common::write_executable(&bin.join("claude"), &format!("#!/bin/sh\nif [ \"$1\" = auth ]; then echo '{{\"loggedIn\":true}}'; exit 0; fi\necho \"$*\" >> '{}'\nprintf '{SCREEN_LINE}\\n'\nexec sleep 300\n", log.display()));
        // 훅 스크립트를 돌릴 node 자리: 기계의 실행 파일 `true`(ping은 통과한다)
        let node = bin.join("node");
        std::fs::copy("/usr/bin/true", &node).unwrap();
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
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
        world.project(&world.projects.join("demo"), STUDIO_YAML);
        world.reset_docker();
        world
    }

    fn project(&self, dir: &Path, studio_yaml: &str) {
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), studio_yaml).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
    }

    fn env(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_DIR".to_owned(), self.projects.to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_STATE_DIR".to_owned(), self.root.join("state").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECT_REGISTRY".to_owned(), self.root.join("registry.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODEL_DEFAULTS_FILE".to_owned(), self.root.join("model-defaults.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODE".to_owned(), "claude-code".to_owned()),
            ("JANGSEUNG_AUTH".to_owned(), "none".to_owned()),
        ]
    }

    /// 자식 프로세스의 환경. **안전장치**: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다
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
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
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

    fn stored_path(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))
    }

    fn stored(&self, id: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.stored_path(id)).unwrap()).unwrap()
    }

    /// 저장 파일을 고쳐 쓴다(서버가 꺼져 있는 동안 파일이 이렇게 남았다고 하는 시험 값)
    fn edit_stored(&self, id: &str, edit: impl FnOnce(&mut Value)) {
        let mut value = self.stored(id);
        edit(&mut value);
        std::fs::write(self.stored_path(id), serde_json::to_vec(&value).unwrap()).unwrap();
    }

    fn work_dir(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}"))
    }

    /// 가짜 claude가 받은 인자(띄울 때마다 한 줄)
    fn launched(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("claude.log")).map(|text| text.lines().map(str::to_owned).collect()).unwrap_or_default()
    }

    /// 멈춰 있는 가짜 docker 호출(`hang`)을 끝낸다. 그 프로세스 번호만 보낸다
    fn release_hung_docker(&self) {
        if let Ok(pid) = std::fs::read_to_string(self.bin.join("hang.pid")) {
            let _ = std::process::Command::new("kill").arg(pid.trim()).status();
        }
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

async fn start(world: &World) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env();
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = Arc::new(EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options()));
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

fn text_of(response: &RawResponse) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

fn error_of(response: &RawResponse) -> String {
    json_of(response)["error"].as_str().unwrap_or_default().to_owned()
}

async fn snapshot(engine: &Engine, id: &str) -> Value {
    let response = send(engine, "GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(response.status(), 200, "{}", text_of(&response));
    json_of(&response)
}

async fn resume(engine: &Engine, id: &str) -> RawResponse {
    send(engine, "POST", &format!("/api/sessions/{id}/resume"), None).await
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

/// 세션을 만들고 켠 뒤(`ready`) 멈춘다. 만들 때의 docker 호출은 지운다. `terminal`이 참이면 멈추기 전에 터미널을 한 번 열었다 닫아 화면 꼬리를 남긴다
async fn stopped_session(world: &World, engine: &Engine, terminal: bool) -> Session {
    world.answers(&[("config.out".to_owned(), "{\"name\":\"x\",\"services\":{\"app\":{}}}".to_owned())]);
    let response = send(engine, "POST", "/api/sessions", Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    let id = json_of(&response)["id"].as_str().unwrap().to_owned();
    let sandbox = world.stored(&id)["sandbox"]["id"].as_str().unwrap().to_owned();
    std::fs::write(world.bin.join("sandbox.id"), &sandbox).unwrap();
    world.reset_docker();
    world.answers(&success_answers());
    assert_eq!(send(engine, "POST", &format!("/api/sessions/{id}/boot"), None).await.status(), 202);
    wait_until("ready", || world.stored(&id)["snapshot"]["status"] == "ready").await;
    if terminal {
        let mut screen = Screen::watch(engine, &id);
        let response = open_terminal(engine, &id).await;
        assert_eq!(response.status(), 200, "{}", text_of(&response));
        screen.until(SCREEN_LINE, 1).await;
        engine.app.terminals().close(&id);
        settle_stops().await;
    }
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", text_of(&response));
    assert_eq!(world.stored(&id)["snapshot"]["status"], "stopped");
    world.reset_docker();
    world.answers(&success_answers());
    Session { id, sandbox }
}

async fn open_terminal(engine: &Engine, id: &str) -> RawResponse {
    send(engine, "POST", &format!("/api/sessions/{id}/terminal"), Some(OPEN)).await
}

struct Screen {
    rx: tokio::sync::mpsc::UnboundedReceiver<TerminalMessage>,
    _sub: jangseung_server::engine::terminal_core::Subscription,
    bytes: Vec<u8>,
}

impl Screen {
    fn watch(engine: &Engine, id: &str) -> Screen {
        let (sub, rx) = engine.app.terminals().subscribe_channel(id);
        Screen { rx, _sub: sub, bytes: Vec::new() }
    }

    async fn until(&mut self, needle: &str, times: usize) -> String {
        for _ in 0..800 {
            while let Ok(message) = self.rx.try_recv() {
                if let TerminalMessage::Data(data) = message {
                    self.bytes.extend_from_slice(&data);
                }
            }
            let text = String::from_utf8_lossy(&self.bytes).into_owned();
            if text.matches(needle).count() >= times {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("기다리던 출력이 오지 않았습니다: {needle:?} x{times}, 받은 것: {:?}", String::from_utf8_lossy(&self.bytes));
    }
}

/// 다시 켜기가 만든 새 샌드박스의 id를 저장 파일에서 읽어 가짜 docker에 알린다
async fn follow_new_sandbox(world: &World, id: &str, old: &str) -> String {
    wait_until("새 샌드박스 id", || world.stored(id)["sandbox"]["id"].as_str().is_some_and(|now| now != old)).await;
    let now = world.stored(id)["sandbox"]["id"].as_str().unwrap().to_owned();
    std::fs::write(world.bin.join("sandbox.id"), &now).unwrap();
    now
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=test", "-c", "user.email=test@example.com"]).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn names_in(world: &World) -> std::collections::BTreeSet<String> {
    world.calls().iter().filter_map(|args| args.iter().position(|arg| arg == "--project-name").and_then(|at| args.get(at + 1)).cloned()).collect()
}

// ═════════════════════════ 성공 ═════════════════════════

#[tokio::test]
async fn 서버를_다시_띄운_뒤_보관_세션을_이어서_작업하면_새_샌드박스가_켜지고_저장_값이_이어지며_터미널은_대화와_화면을_잇는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let first = start(&world).await;
    let session = stopped_session(&world, &first, true).await;
    let id = session.id.clone();
    let work_dir = world.work_dir(&id);
    let head = git(&work_dir, &["rev-parse", "HEAD"]);
    let screen_file = scrollback_file(&work_dir);
    assert_eq!(std::fs::read_to_string(&screen_file).unwrap(), format!("{SCREEN_LINE}\n"), "전제: 첫 서버가 화면 꼬리를 남겼다");
    // 서버가 꺼져 있는 동안 파일에 이렇게 남았다: 기억한 대화·장부·게이트를 거친 체크포인트·원격 주소가 든 Git 기억
    world.edit_stored(&id, |value| {
        value["terminalConversation"] = json!({ "cli": "claude", "id": CONVERSATION });
        value["agentLedger"] = serde_json::from_str(LEDGER).unwrap();
        value["gatedCheckpoints"] = json!([head]);
        value["git"]["originUrl"] = json!(ORIGIN);
    });
    let before_history = world.stored(&id)["history"].clone();
    let token_before = world.stored(&id)["previewToken"].clone();
    drop(first);

    let engine = start(&world).await;
    // 이 서버가 만들지 않은 보관 세션이다
    assert_eq!(snapshot(&engine, &id).await["status"], "stopped");
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    let response = resume(&engine, &id).await;
    assert_eq!(response.status(), 202, "{}", text_of(&response));
    let body = json_of(&response);
    assert_eq!((body["id"].as_str(), body["status"].as_str()), (Some(id.as_str()), Some("starting")));
    let sandbox = follow_new_sandbox(&world, &id, &session.sandbox).await;
    wait_until("ready", || world.stored(&id)["snapshot"]["status"] == "ready").await;
    assert_eq!(snapshot(&engine, &id).await["status"], "ready");
    assert_eq!(world.count("build"), 1, "{:?}", world.calls());
    assert_eq!(names_in(&world), std::collections::BTreeSet::from([sandbox.clone()]), "새 샌드박스 하나만 쓴다");
    // 저장 값이 이어진다
    let stored = world.stored(&id);
    assert_eq!(stored["terminalConversation"], json!({ "cli": "claude", "id": CONVERSATION }));
    assert_eq!(stored["agentLedger"], serde_json::from_str::<Value>(LEDGER).unwrap());
    assert_eq!(stored["gatedCheckpoints"], json!([head]));
    assert_eq!(stored["git"]["originUrl"], json!(ORIGIN), "기억한 Git이 이어진다(다시 읽으면 원격 주소가 없다)");
    assert_eq!(stored["git"]["lastCheckpoint"], json!(head));
    assert_eq!(stored["previewToken"], token_before, "미리보기 토큰이 이어진다");
    assert_ne!(stored["sandbox"]["id"], json!(session.sandbox));
    assert!(stored["history"].as_array().unwrap().len() >= before_history.as_array().unwrap().len(), "기록이 이어진다");
    // 이 프로세스가 만든 세션처럼 다룬다: 멈추면 보관 세션이 아니라 만든 세션의 멈추기가 동작한다(아래 끝)

    // 터미널: 이 샌드박스의 터미널을 처음 연다. 기억한 대화를 `--resume`으로 이어 붙이고 재생 맨 앞에 지난 화면이 온다
    let response = open_terminal(&engine, &id).await;
    assert_eq!(response.status(), 200, "{}", text_of(&response));
    let mut screen = Screen::watch(&engine, &id);
    let replayed = screen.until(SCREEN_LINE, 2).await;
    let expected_head = format!("{SCREEN_LINE}\r\n{SCROLLBACK_MARK}\r\n");
    assert!(replayed.starts_with(&expected_head), "재생 맨 앞이 지난 화면과 구분 줄이어야 한다: {replayed:?}");
    let launched = world.launched();
    assert_eq!(launched.len(), 2, "첫 서버에서 한 번, 이어받은 뒤 한 번: {launched:?}");
    assert!(!launched[0].contains("--resume"), "처음 만든 세션의 첫 터미널은 이어 붙일 대화가 없다: {}", launched[0]);
    assert!(launched[1].contains(&format!("--resume {CONVERSATION}")), "{}", launched[1]);
    engine.app.terminals().close(&id);
    settle_stops().await;

    // 멈추기는 만든 세션의 길이다
    let stop = send(&engine, "DELETE", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(stop.status(), 200, "{}", text_of(&stop));
    assert_eq!(world.stored(&id)["snapshot"]["status"], "stopped");
}

#[tokio::test]
async fn 이어받은_세션은_다시_서버를_띄워도_이어받을_수_있고_이어받는_사이_두_번째_요청과_지우기는_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let first = start(&world).await;
    let session = stopped_session(&world, &first, false).await;
    let id = session.id.clone();
    let token = world.stored(&id)["previewToken"].clone();
    drop(first);

    let engine = start(&world).await;
    // 새 샌드박스를 만드는 compose config가 1초 걸린다: 둘째 요청·지우기는 첫째가 이어받는 중에 온다
    world.answers(&[success_answers(), vec![("config.1.sleep".to_owned(), "1".to_owned()), ("build.sleep".to_owned(), "1".to_owned())]].concat());
    let first_resume = resume(&engine, &id);
    let others = async {
        wait_until("compose config", || world.calls().iter().any(|args| args.iter().any(|arg| arg == "config"))).await;
        let second = resume(&engine, &id).await;
        let delete = send(&engine, "POST", &format!("/api/sessions/{id}/delete"), Some("{}")).await;
        (second, delete)
    };
    let (a, (b, delete)) = tokio::join!(first_resume, others);
    assert_eq!(a.status(), 202, "{}", text_of(&a));
    assert_eq!((b.status(), error_of(&b).as_str()), (409, RESUMING));
    assert_eq!(delete.status(), 409, "{}", text_of(&delete));
    follow_new_sandbox(&world, &id, &session.sandbox).await;
    wait_until("ready", || world.stored(&id)["snapshot"]["status"] == "ready").await;
    // 다 끝난 뒤의 요청도 409(멈추지 않았다)
    let after = resume(&engine, &id).await;
    assert_eq!((after.status(), error_of(&after).as_str()), (409, NOT_STOPPED));
    assert_eq!(world.count("build"), 1, "{:?}", world.calls());
    assert_eq!(world.stored(&id)["previewToken"], token, "미리보기 토큰이 이어진다");
    let stop = send(&engine, "DELETE", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(stop.status(), 200, "{}", text_of(&stop));
    let new_sandbox = world.stored(&id)["sandbox"]["id"].as_str().unwrap().to_owned();
    drop(engine);

    // 한 번 이어받은 세션도 서버를 다시 띄우면 다시 보관 세션이고 다시 이어받는다
    world.reset_docker();
    world.answers(&success_answers());
    let again = start(&world).await;
    let response = resume(&again, &id).await;
    assert_eq!(response.status(), 202, "{}", text_of(&response));
    follow_new_sandbox(&world, &id, &new_sandbox).await;
    wait_until("ready", || world.stored(&id)["snapshot"]["status"] == "ready").await;
    let stop = send(&again, "DELETE", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(stop.status(), 200, "{}", text_of(&stop));
}

#[tokio::test]
async fn 저장_파일의_폴더가_다르거나_작업_복사본이_없거나_정리_중이면_409이고_아무것도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let first = start(&world).await;
    let session = stopped_session(&world, &first, false).await;
    let id = session.id.clone();
    let work_dir = world.work_dir(&id);
    let work_dir_text = work_dir.to_string_lossy().into_owned();
    // 저장 파일의 폴더가 이 세션의 폴더가 아니다
    world.edit_stored(&id, |value| value["snapshot"]["workDir"] = json!("/tmp/bs-elsewhere"));
    drop(first);
    let engine = start(&world).await;
    let before = std::fs::read(world.stored_path(&id)).unwrap();
    let response = resume(&engine, &id).await;
    assert_eq!((response.status(), error_of(&response).as_str()), (409, HOME_MISMATCH));
    assert!(!text_of(&response).contains(&work_dir_text), "거절 글에 서버 경로가 실렸다: {}", text_of(&response));
    assert_eq!(std::fs::read(world.stored_path(&id)).unwrap(), before);
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    drop(engine);

    // 정리 중: 서버가 멈춰 끝나지 못한 세션(상태 `ready`)이면 복구가 이전 샌드박스를 정리한다. 그 `compose down`이 끝나지 않는 동안 이어받기는 거절한다
    world.edit_stored(&id, |value| {
        value["snapshot"]["workDir"] = json!(work_dir_text);
        value["snapshot"]["status"] = json!("ready");
    });
    world.answers(&[success_answers(), vec![("down.hang".to_owned(), String::new())]].concat());
    let engine = start(&world).await;
    // 복구는 첫 요청이 올 때 돈다
    assert_eq!(snapshot(&engine, &id).await["status"], "stopped");
    wait_until("정리가 시작됨", || world.calls().iter().any(|args| args.iter().any(|arg| arg == "down"))).await;
    let response = resume(&engine, &id).await;
    assert_eq!((response.status(), error_of(&response).as_str()), (409, CLEANING));
    assert_eq!(snapshot(&engine, &id).await["status"], "stopped");
    assert_eq!(world.count("build"), 0, "{:?}", world.calls());
    // 정리가 끝나면(여기서는 멈춘 호출을 죽여 실패로 끝낸다. 실패해도 Node는 기다림을 풀고 이어받는다) 이어받을 수 있다
    world.answers(&success_answers());
    world.release_hung_docker();
    for _ in 0..800 {
        if !snapshot(&engine, &id).await["error"].as_str().is_some_and(|text| text.contains("정리하는 중입니다")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let response = resume(&engine, &id).await;
    assert_eq!(response.status(), 202, "{}", text_of(&response));
    follow_new_sandbox(&world, &id, &session.sandbox).await;
    wait_until("ready", || world.stored(&id)["snapshot"]["status"] == "ready").await;
    let stop = send(&engine, "DELETE", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(stop.status(), 200, "{}", text_of(&stop));
}

// ═════════════════════════ 모르면 501 ═════════════════════════

/// 한 갈래: 이름, 서버가 꺼진 사이 만드는 상태(저장 파일·작업 복사본·저장소 설정), 기대하는 글의 한 토막
struct Case {
    name: &'static str,
    prepare: fn(&World, &str),
    expect: &'static str,
}

fn edit_snapshot(world: &World, id: &str, edit: impl FnOnce(&mut Value)) {
    world.edit_stored(id, |value| edit(&mut value["snapshot"]));
}

fn cases() -> Vec<Case> {
    vec![
        Case { name: "모르는 맨 위 키가 든 저장 파일", prepare: |w, id| w.edit_stored(id, |v| v["terminalAutoTier"] = json!("high")), expect: "이 엔진이 쓰는 꼴이 아니어서" },
        Case { name: "지금 제공자가 아닌 샌드박스 제공자", prepare: |w, id| w.edit_stored(id, |v| v["sandbox"]["provider"] = json!("kubernetes")), expect: "샌드박스 제공자가 지금 제공자가 아니어서" },
        Case { name: "미리보기 토큰이 없음", prepare: |w, id| w.edit_stored(id, |v| { v.as_object_mut().unwrap().remove("previewToken"); }), expect: "이 엔진이 쓰는 꼴이 아니어서" },
        Case { name: "원본의 바뀐 파일 수가 음수", prepare: |w, id| w.edit_stored(id, |v| v["sourceDirtyFiles"] = json!(-1)), expect: "이 엔진이 쓰는 꼴이 아니어서" },
        Case { name: "꼴이 틀린 Git 기억", prepare: |w, id| w.edit_stored(id, |v| v["git"]["lastCheckpoint"] = json!("abc")), expect: "Git 기억이 이 엔진이 쓰는 꼴이 아니어서" },
        Case {
            name: "Node가 쓴 꼴의 사용량 장부(Codex 자식)",
            prepare: |w, id| w.edit_stored(id, |v| {
                let mut ledger: Value = serde_json::from_str(LEDGER).unwrap();
                ledger["children"] = json!([{ "spawnedAt": 1, "parent": "p" }]);
                v["agentLedger"] = ledger;
            }),
            expect: "사용량 장부가 이 엔진이 쓰는 꼴이 아니어서",
        },
        Case { name: "내 폴더 방식의 변경 기억", prepare: |w, id| w.edit_stored(id, |v| v["keptAgentChanges"] = json!(["a.txt"])), expect: "내 폴더 방식의 변경 기억이 있어" },
        Case { name: "내 폴더 방식 세션", prepare: |w, id| edit_snapshot(w, id, |s| s["workspace"] = json!("local")), expect: "내 폴더 방식 세션" },
        Case { name: "claude-code가 아닌 백엔드", prepare: |w, id| edit_snapshot(w, id, |s| { s["backend"] = json!("codex"); s["mode"] = json!("codex"); }), expect: "claude-code로 만든 세션만" },
        Case {
            name: "저장된 서비스 선택",
            prepare: |w, id| {
                let _ = id;
                std::fs::create_dir_all(w.root.join("state/demo")).unwrap();
                std::fs::write(w.root.join("state/demo/services.json"), r#"{"selected":["app"],"known":["app"]}"#).unwrap();
            },
            expect: "저장된 서비스 선택",
        },
        Case {
            name: "databases 선언",
            prepare: |w, id| {
                std::fs::write(w.work_dir(id).join("studio.yaml"), format!("{STUDIO_YAML}databases:\n  db: {{ engine: postgres, database: app, user: app }}\n")).unwrap();
                std::fs::write(w.work_dir(id).join("compose.yaml"), format!("{COMPOSE_YAML}  db:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n")).unwrap();
            },
            expect: "이 프로젝트는 Rust 엔진이 아직 켜지 못합니다",
        },
        Case {
            name: "평가 자산 선언",
            prepare: |w, id| std::fs::write(w.work_dir(id).join("studio.yaml"), STUDIO_YAML.replace("workflow:\n", "workflow:\n  evaluationAssets: [app/readme.txt]\n")).unwrap(),
            expect: "평가 자산을 선언",
        },
        Case {
            name: "계약 선언",
            prepare: |w, id| std::fs::write(w.work_dir(id).join("studio.yaml"), STUDIO_YAML.replace("    port: 3000\n", "    port: 3000\n    contract: { extract: /openapi.json }\n")).unwrap(),
            expect: "계약(contract)을 선언",
        },
        Case {
            name: "작업 복사본의 시크릿 선언(#1859)",
            prepare: |w, id| std::fs::write(w.work_dir(id).join("studio.yaml"), format!("{STUDIO_YAML}secrets:\n  PAYMENT_KEY: {{ services: [app] }}\n")).unwrap(),
            expect: "시크릿을 선언",
        },
        Case {
            name: "하위 폴더 프로젝트(모노레포)",
            prepare: |w, id| {
                git(&w.work_dir(id), &["remote", "add", "origin", ORIGIN]);
                git(&w.work_dir(id), &["config", "b-studio.subdir", "app"]);
                git(&w.work_dir(id), &["config", "b-studio.base", "main"]);
                git(&w.work_dir(id), &["config", "b-studio.branch", "b-studio/x"]);
            },
            expect: "하위 폴더 프로젝트",
        },
    ]
}

#[tokio::test]
async fn 모르는_입력은_보관_세션도_아무것도_바꾸지_않고_501이다() {
    let _serial = SERIAL.lock().await;
    for case in cases() {
        let world = World::new().await;
        let first = start(&world).await;
        let session = stopped_session(&world, &first, false).await;
        let id = session.id.clone();
        (case.prepare)(&world, &id);
        drop(first);
        let engine = start(&world).await;
        let stored_before = std::fs::read(world.stored_path(&id)).unwrap();
        let spec_before = std::fs::read(world.work_dir(&id).join("studio.yaml")).unwrap();
        for attempt in 0..2 {
            let response = resume(&engine, &id).await;
            assert_eq!(response.status(), 501, "{} (시도 {attempt}): {}", case.name, text_of(&response));
            assert!(error_of(&response).contains(case.expect), "{} (시도 {attempt}): {}", case.name, text_of(&response));
            assert!(!text_of(&response).contains(world.root.to_str().unwrap()), "{}: 거절 글에 서버 경로가 실렸다: {}", case.name, text_of(&response));
        }
        // 아무것도 바꾸지 않았다: 저장 파일·작업 복사본·docker 호출, 세션은 멈춘 채 "이어받는 중"도 남지 않는다
        assert_eq!(std::fs::read(world.stored_path(&id)).unwrap(), stored_before, "{}: 저장 파일이 바뀌었다", case.name);
        assert_eq!(std::fs::read(world.work_dir(&id).join("studio.yaml")).unwrap(), spec_before, "{}: 작업 복사본이 바뀌었다", case.name);
        assert!(world.calls().is_empty(), "{}: {:?}", case.name, world.calls());
        assert_eq!(snapshot(&engine, &id).await["status"], "stopped", "{}", case.name);
    }
}

#[tokio::test]
async fn 체크포인트가_선언한_시크릿은_작업_복사본에서만_지워도_보관_세션도_문서를_남기지_않고_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    // 폴더 열기(ADR-067)처럼 studio.yaml을 git 추적 밖에 둔 원본 저장소: 체크포인트의 studio.yaml은 생성 파일 스냅샷에만 있다
    let source = world.projects.join("demo");
    git(&source, &["init", "-q", "-b", "main"]);
    std::fs::write(source.join(".git/info/exclude"), "/studio.yaml\n").unwrap();
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-q", "-m", "init"]);
    let first = start(&world).await;
    let session = stopped_session(&world, &first, false).await;
    let id = session.id.clone();
    let work_dir = world.work_dir(&id);
    let head = git(&work_dir, &["rev-parse", "HEAD"]);
    let spec = work_dir.join(".git/b-studio/excluded").join(&head).join("files/studio.yaml");
    assert_eq!(std::fs::read_to_string(&spec).unwrap(), STUDIO_YAML, "전제: 생성 파일 스냅샷이 있다");
    std::fs::write(&spec, format!("{STUDIO_YAML}secrets:\n  PAYMENT_KEY: {{ services: [app] }}\n")).unwrap();
    std::fs::create_dir_all(work_dir.join("docs")).unwrap();
    std::fs::write(work_dir.join("docs/notes.md"), "결제 키: pk_test_fake_1944_abcdef\n").unwrap();
    drop(first);

    let engine = start(&world).await;
    let response = resume(&engine, &id).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert!(error_of(&response).contains("시크릿을 선언했거나"), "{}", text_of(&response));
    assert!(!git(&work_dir, &["log", "--all", "--reflog", "-p"]).contains("pk_test_fake_1944_abcdef"), "시크릿 값이 체크포인트에 들어갔다");
    assert_eq!(git(&work_dir, &["rev-parse", "HEAD"]), head);
    assert!(std::fs::read_to_string(work_dir.join("docs/notes.md")).unwrap().contains("pk_test_fake_1944_abcdef"));
    assert!(world.calls().is_empty(), "{:?}", world.calls());
}

/// 작업 복사본에 HEAD를 움직이지 않고 커밋 객체 하나를 만든다(studio.yaml 하나). 만든 sha를 돌려준다
fn detached_commit(dir: &Path, spec: &str) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let run = |args: &[&str], input: Option<&str>| -> String {
        let mut child = Command::new("git").arg("-C").arg(dir).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        if let Some(input) = input {
            child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        } else {
            drop(child.stdin.take());
        }
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let blob = run(&["hash-object", "-w", "--stdin"], Some(spec));
    let tree = run(&["mktree"], Some(&format!("100644 blob {blob}\tstudio.yaml\n")));
    run(&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit-tree", &tree, "-m", "start"], None)
}

/// 보관 세션은 저장 파일에 "만들 때 시크릿 값을 받았다"는 표시가 없다. 세션 시작 체크포인트가 시크릿을 선언했으면(만들 때 값을 받았을 수 있다)
/// 작업 복사본과 마지막 체크포인트에서 선언을 지웠어도 이어받지 않는다. 기록에 세션 시작이 없어도 모르는 것이라 닫는다(커밋 보안 검토, #1944)
#[tokio::test]
async fn 세션_시작_체크포인트가_시크릿을_선언했거나_기록에_없으면_보관_세션은_아무것도_바꾸지_않고_501이다() {
    let _serial = SERIAL.lock().await;
    for name in ["세션 시작이 시크릿을 선언", "기록에 세션 시작이 없음"] {
        let world = World::new().await;
        let first = start(&world).await;
        let session = stopped_session(&world, &first, false).await;
        let id = session.id.clone();
        let work_dir = world.work_dir(&id);
        let head = git(&work_dir, &["rev-parse", "HEAD"]);
        // 남은 변경: 시크릿 값처럼 보이는 글. 빈 시크릿 찾기로 보관본에 커밋되면 안 된다
        std::fs::write(work_dir.join("app/leftover.txt"), "결제 키: pk_test_fake_start_1944\n").unwrap();
        if name == "세션 시작이 시크릿을 선언" {
            let declared = detached_commit(&work_dir, &format!("{STUDIO_YAML}secrets:\n  PAYMENT_KEY: {{ services: [app] }}\n"));
            edit_snapshot(&world, &id, |s| {
                let items = s["checkpoints"].as_array_mut().unwrap();
                let last = items.last_mut().unwrap();
                assert!(last["message"].as_str().unwrap().starts_with("세션 시작"), "전제: 기록의 맨 끝이 세션 시작이다: {last}");
                last["sha"] = json!(declared);
            });
        } else {
            edit_snapshot(&world, &id, |s| {
                let items = s["checkpoints"].as_array_mut().unwrap();
                items.last_mut().unwrap()["message"] = json!("다른 체크포인트");
            });
        }
        drop(first);
        let engine = start(&world).await;
        let stored_before = std::fs::read(world.stored_path(&id)).unwrap();
        for attempt in 0..2 {
            let response = resume(&engine, &id).await;
            assert_eq!(response.status(), 501, "{name} (시도 {attempt}): {}", text_of(&response));
            assert!(error_of(&response).contains("세션 시작 체크포인트로 확인하지 못해"), "{name}: {}", text_of(&response));
            assert!(!text_of(&response).contains(world.root.to_str().unwrap()), "{name}: 거절 글에 서버 경로가 실렸다");
        }
        assert_eq!(std::fs::read(world.stored_path(&id)).unwrap(), stored_before, "{name}: 저장 파일이 바뀌었다");
        assert_eq!(git(&work_dir, &["rev-parse", "HEAD"]), head, "{name}");
        assert!(!git(&work_dir, &["log", "--all", "--reflog", "-p"]).contains("pk_test_fake_start_1944"), "{name}: 남은 변경이 커밋됐다");
        assert!(std::fs::read_to_string(work_dir.join("app/leftover.txt")).unwrap().contains("pk_test_fake_start_1944"), "{name}: 남은 변경이 버려졌다");
        assert!(world.calls().is_empty(), "{name}: {:?}", world.calls());
        assert_eq!(snapshot(&engine, &id).await["status"], "stopped", "{name}");
    }
}
