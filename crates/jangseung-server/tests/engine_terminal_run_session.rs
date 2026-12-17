//! `EngineRunHost`(`engine/terminal_run.rs`, H2, ADR-281)를 진짜 세션 표(가짜 docker)에서 본다: 스냅샷 거울(`running`), 이벤트 통로, 이벤트 한 건을 Node가 낸 기준 사진과 견준다.
//! 가짜 호스트로 보는 단계 순서·동시성·되돌림은 `engine_terminal_run.rs`가 본다. 진짜 docker·모델·CLI·Node를 쓰지 않는다. 모든 폴더는 임시 폴더다.
//!
//! 기준 사진 대조(Node가 낸 `run_started`): `terminal-pass-checkpoint`(일반 요청)·`terminal-read-only-denies-writes`(`[읽기만]` 요청)의 이벤트 열에서 `run_started`를 꺼내
//! `runId`→`<run:1>`, `at`→`<at>`로 바꾼 값과 이 엔진이 낸 이벤트를 같은 모양으로 바꿔 견준다. 키 순서는 사진이 정렬해 담아 견줄 수 없어 `sessions.ts` 7007~7016에서 읽은 순서를 적었다.
mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_guard::js_json::JsValue;
use jangseung_server::engine::terminal_run::{begin_terminal_run, release_ticket, ActiveRun, BeginOptions, Begun, EligibilityFacts, EngineRunHost, RunEffects, RunHost, RunSlot};
use jangseung_session::status::SessionState;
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

const PASS_PHOTO: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/terminal-pass-checkpoint.json");
const READ_ONLY_PHOTO: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/terminal-read-only-denies-writes.json");


struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    bin: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        common::write_executable(&bin.join("docker"), FAKE_DOCKER);
        common::write_executable(&bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
        let world = World { _temp: temp, root, sessions, home, projects, bin };
        let dir = world.projects.join("demo");
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        world.reset_docker();
        world
    }

    fn env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_DIR".to_owned(), self.projects.to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECT_REGISTRY".to_owned(), self.root.join("registry.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODEL_DEFAULTS_FILE".to_owned(), self.root.join("model-defaults.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODE".to_owned(), "claude-code".to_owned()),
        ];
        for (key, value) in extra {
            pairs.retain(|(existing, _)| existing != key);
            pairs.push(((*key).to_owned(), (*value).to_owned()));
        }
        pairs
    }

    /// 자식 프로세스가 보는 프로세스 환경. 안전장치: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다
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
        for entry in std::fs::read_dir(&self.bin).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("n.") {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(self.bin.join("http.port"), "1").unwrap();
    }

    fn answers(&self, answers: &[(&str, &str)]) {
        let dir = self.bin.join("ans");
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, text) in answers {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    fn stored_path(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))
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

async fn start(world: &World, extra_env: &[(&str, &str)]) -> Engine {
    // 샌드박스 작업 폴더는 `os.tmpdir()`처럼 이 프로세스의 `TMPDIR` 아래에 만든다(시험은 한 번에 하나씩 돈다)
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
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
    for _ in 0..400 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

/// 세션 하나를 만든다(작업 복사본 방식, 터미널은 열지 않는다)
async fn make_session(world: &World, engine: &Engine) -> String {
    world.answers(&[("config.out", "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}")]);
    let made = send(engine, "POST", "/api/sessions", Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", String::from_utf8_lossy(&made.body));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(&id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    world.reset_docker();
    id
}

async fn stop(engine: &Engine, id: &str) {
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
}


// ───────────────────────── 효과(기다리는 것은 모두 통과) ─────────────────────────

struct Passing;

impl RunEffects for Passing {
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

// ───────────────────────── 이벤트 통로 ─────────────────────────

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

    fn after_sync(&self) -> Vec<Value> {
        let frames = self.frames();
        let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].to_vec()
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// 기준 사진의 이벤트 열에서 Node가 낸 `run_started` 하나(이미 `<run:1>`·`<at>`로 정규화돼 있다)
fn photo_run_started(photo: &str) -> Value {
    let photo: Value = serde_json::from_str(photo).unwrap();
    let events = &photo["events"]["run"];
    events.as_array().unwrap().iter().find(|event| event["type"] == "run_started").unwrap_or_else(|| panic!("사진에 run_started가 없다")).clone()
}

fn normalized(mut event: Value) -> Value {
    event["runId"] = json!("<run:1>");
    event["at"] = json!("<at>");
    event
}

async fn running_of(engine: &Engine, id: &str) -> Value {
    let response = send(engine, "GET", &format!("/api/sessions/{id}"), None).await;
    json_of(&response)["running"].clone()
}

#[tokio::test]
async fn 실행을_열면_스냅샷_거울과_이벤트가_node의_run_started와_같고_풀면_거울이_돌아온다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let tap = EventTap::open(&engine, &id).await;
    let host = engine.app.terminal_run_host(&id).await.unwrap();
    assert_eq!(running_of(&engine, &id).await, json!(false));
    // 두 사진의 요청 글 그대로
    let requests: Vec<(&str, &str)> = vec![(PASS_PHOTO, "hello.txt를 고쳐 주세요"), (READ_ONLY_PHOTO, "[읽기만] hello.txt를 설명해 주세요")];
    for (photo, request) in requests {
        let expected = photo_run_started(photo);
        assert_eq!(expected["request"], request, "사진의 요청 글이 달라졌다");
        let before = tap.after_sync().len();
        let begun = tokio::time::timeout(Duration::from_secs(20), begin_terminal_run(&host, &Passing, request, BeginOptions { from_prompt: true, read_only: None })).await.unwrap().unwrap();
        let Begun::Opened(run) = begun else { panic!("열려야 한다") };
        wait_until("run_started", || tap.after_sync().len() > before).await;
        let event = tap.after_sync()[before].clone();
        assert_eq!(normalized(event.clone()), expected, "Node가 낸 run_started와 다르다");
        // 키 순서(`sessions.ts` 7007~7016에서 읽은 순서)
        let keys: Vec<&str> = event.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["type", "runId", "request", "by", "via", "at", "backend", "taskKind"]);
        assert_eq!(event["runId"], run.id);
        assert_eq!(running_of(&engine, &id).await, json!(true), "열린 실행은 snapshot.running을 켠다");
        // 열린 동안 같은 세션의 다른 열기는 바쁨이다
        let other = begin_terminal_run(&host, &Passing, "또", BeginOptions { from_prompt: true, read_only: None }).await.unwrap();
        assert!(matches!(other, Begun::Busy(text) if text.contains("앞선 요청을 처리하는 중")));
        // 풀면 거울이 돌아온다
        assert!(release_ticket(&host, run.ticket));
        assert_eq!(running_of(&engine, &id).await, json!(false));
        assert!(host.runs().open_run(host.state()).is_none());
    }
    // 이 세션의 열기는 둘뿐이었다
    let started: Vec<Value> = tap.after_sync().into_iter().filter(|event| event["type"] == "run_started").collect();
    assert_eq!(started.len(), 2);
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 멈춘_세션에서는_열지_않고_거울도_바뀌지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let host = engine.app.terminal_run_host(&id).await.unwrap();
    stop(&engine, &id).await;
    let begun = begin_terminal_run(&host, &Passing, "고쳐 주세요", BeginOptions { from_prompt: true, read_only: None }).await.unwrap();
    assert!(matches!(begun, Begun::Busy(text) if text.contains("중지")));
    assert_eq!(running_of(&engine, &id).await, json!(false));
    assert!(!host.state().busy());
    assert!(engine.app.terminal_run_host("nope").await.is_err());
}

// ───────────────────────── 잠금 순서(#1849) ─────────────────────────

/// 열린 실행을 붙이기 직전(실행 칸 `RunSlot`의 잠금을 쥔 채, `before_install`)에 `pause`를 부르는 호스트. 나머지는 진짜 호스트(`EngineRunHost`)에 맡긴다
struct Pausing {
    inner: EngineRunHost,
    pause: Box<dyn Fn() + Send + Sync>,
}

impl RunHost for Pausing {
    fn state(&self) -> &SessionState {
        self.inner.state()
    }
    fn runs(&self) -> &RunSlot {
        self.inner.runs()
    }
    fn eligibility(&self) -> EligibilityFacts {
        self.inner.eligibility()
    }
    fn still_current(&self) -> bool {
        self.inner.still_current()
    }
    fn new_run_id(&self) -> Result<String, String> {
        self.inner.new_run_id()
    }
    fn env_var(&self, name: &str) -> Option<String> {
        self.inner.env_var(name)
    }
    fn now_ms(&self) -> u64 {
        self.inner.now_ms()
    }
    fn iso_now(&self) -> String {
        self.inner.iso_now()
    }
    fn owner(&self) -> Option<String> {
        self.inner.owner()
    }
    fn tokens(&self) -> Option<JsValue> {
        self.inner.tokens()
    }
    fn run_backend(&self) -> String {
        self.inner.run_backend()
    }
    fn allow_check_changes_next(&self) -> bool {
        self.inner.allow_check_changes_next()
    }
    fn clear_allow_check_changes_next(&self) {
        self.inner.clear_allow_check_changes_next();
    }
    fn take_allow_check_changes_next(&self) -> bool {
        self.inner.take_allow_check_changes_next()
    }
    fn emit(&self, event: &JsValue) {
        self.inner.emit(event);
    }
    fn mirror_busy(&self) {
        self.inner.mirror_busy();
    }
    fn start_stall_watch(&self, stall_ms: u64) {
        self.inner.start_stall_watch(stall_ms);
    }
    fn watch_cancel(&self, run: &Arc<ActiveRun>) {
        self.inner.watch_cancel(run);
    }
    fn before_install(&self) {
        (self.pause)();
    }
}

/// #1849: 목록(`GET /api/agents`의 계산)과 실행 열기가 겹쳐도 서로 기다려 멈추지 않는다.
/// 옛 코드는 목록이 세션 표 잠금을 쥔 채 실행 칸 잠금을 잡고, 열기는 실행 칸 잠금을 쥔 채(붙이기·재확인·이벤트·거울) 세션 표 잠금을 잡았다.
/// 두 틈으로 순서를 고정한다(기계 속도에 기대지 않는다): 열기가 실행 칸을 쥐고 멈춤 → 목록이 표 잠금을 쥐고 알림 → 열기가 표를, 목록이 실행 칸을 찾는다.
/// 옛 순서면 이 다음이 늘 교착이라 시간 상한을 넘긴다. 두 쪽은 따로 띄운 스레드에서 돌아 시험의 런타임을 막지 않는다
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 목록과_실행_열기가_겹쳐도_두_잠금을_엇갈려_잡아_멈추지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let (_, shared) = engine.app.live_session(&id).expect("살아 있는 세션");
    let inner = engine.app.terminal_run_host(&id).await.unwrap();
    let handle = tokio::runtime::Handle::current();

    let (slot_held_tx, slot_held_rx) = std::sync::mpsc::channel::<()>();
    let (table_held_tx, table_held_rx) = std::sync::mpsc::channel::<()>();
    let (slot_held_tx, table_held_rx) = (Mutex::new(slot_held_tx), Mutex::new(table_held_rx));
    let host = Pausing {
        inner,
        pause: Box::new(move || {
            // 실행 칸 잠금을 쥔 채: 목록이 표 잠금을 쥘 때까지 기다린다(오지 않으면 10초 뒤 그대로 간다)
            let _ = slot_held_tx.lock().unwrap().send(());
            let _ = table_held_rx.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }),
    };

    // 열기: 따로 띄운 스레드에서 끝까지 돈다
    let (opened_tx, opened_rx) = oneshot::channel();
    let opener_handle = handle.clone();
    std::thread::spawn(move || {
        let begun = opener_handle.block_on(begin_terminal_run(&host, &Passing, "고쳐 주세요", BeginOptions { from_prompt: true, read_only: None }));
        let _ = opened_tx.send((begun, host));
    });

    // 목록: 열기가 실행 칸을 쥔 뒤에 표 잠금을 잡고, 쥔 동안 한 번 알린다
    let (listed_tx, listed_rx) = oneshot::channel();
    let (app, list_shared) = (engine.app.clone(), shared.clone());
    let lister_handle = handle.clone();
    std::thread::spawn(move || {
        let _runtime = lister_handle.enter();
        slot_held_rx.recv_timeout(Duration::from_secs(20)).expect("열기가 실행 칸을 쥐는 자리에 오지 않았습니다");
        let fired = std::sync::atomic::AtomicBool::new(false);
        let table_held_tx = Mutex::new(table_held_tx);
        let gap = || {
            if !fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let _ = table_held_tx.lock().unwrap().send(());
            }
        };
        let listed = jangseung_server::engine::agents_route::overview_gap(&app, &list_shared, &gap).map(|overview| overview.items.len());
        let _ = listed_tx.send((listed, fired.load(std::sync::atomic::Ordering::SeqCst)));
    });

    let both = async { (listed_rx.await, opened_rx.await) };
    let (listed, opened) = match tokio::time::timeout(Duration::from_secs(20), both).await {
        Ok(both) => both,
        Err(_) => panic!("목록과 실행 열기가 20초 안에 끝나지 않았습니다: 세션 표 잠금과 실행 칸 잠금을 서로 반대 순서로 쥐고 기다린다(교착)"),
    };
    let (listed, fired) = listed.expect("목록 스레드가 끝나지 못했습니다");
    assert!(fired, "목록이 표 잠금을 쥔 틈을 지나지 않았다(겹치지 않은 시험)");
    assert_eq!(listed, Ok(1), "목록은 세션 하나를 낸다");
    let (begun, host) = opened.expect("열기 스레드가 끝나지 못했습니다");
    let Ok(Begun::Opened(run)) = begun else { panic!("열려야 한다: {begun:?}") };
    assert_eq!(running_of(&engine, &id).await, json!(true), "열린 실행은 snapshot.running을 켠다");
    assert!(release_ticket(&host, run.ticket));
    stop(&engine, &id).await;
}
