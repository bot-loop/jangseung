//! 확인 선언 변경 허용(#1844, ADR-345): `POST /api/sessions/:id/check-changes`와 만들기의 `allowCheckChanges: true`가 세운 표시(`allowCheckChangesNext`)를
//! 사람의 요청이 연 만들기 실행 **하나**만 가져가는지를 진짜 세션 표·소켓·가짜 docker로 본다(Node `setTerminalCheckChanges`·`beginTerminalRun`·`startRoutedSession`).
//! 게이트를 **여는** 표시라서 시험마다 "남아서 나중의 무관한 실행에 쓰이지 않는가", "세운 요청과 가져가는 실행이 같은가", "권한 확인을 빠뜨리지 않았는가"를 본다.
//! 진짜 docker·모델·CLI를 쓰지 않는다. CLI는 인자를 적고 잠드는 가짜 `claude`(스크립트)이고 docker는 가짜 docker다. 모든 폴더는 임시 폴더다. 기대값에 기계에 달린 값을 넣지 않는다.
mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::RawResponse;
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_run::{begin_terminal_run, release_ticket, ActiveRun, BeginOptions, Begun, RunEffects, RunError};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Notify};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const ID: &str = "abc12345";
const SECRET: &str = "0123456789abcdef0123456789abcdef-secret";
const FLAG: &str = "allowCheckChangesNext";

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
        // 가짜 claude: `auth status`에는 로그인된 척(`claude-logged-out`이 있으면 아닌 척)하고, 그 밖에는 받은 인자를 NUL로 이어 한 줄(끝에 RS 0x1e)로 적고 오래 잠든다
        let log = root.join("claude.log");
        common::write_executable(
            &bin.join("claude"),
            &format!(
                "#!/bin/sh\nif [ \"$1\" = auth ]; then if [ -f '{0}/claude-logged-out' ]; then echo '{{\"loggedIn\":false}}'; else echo '{{\"loggedIn\":true}}'; fi; exit 0; fi\n{{ for a in \"$@\"; do printf '%s\\000' \"$a\"; done; printf '\\036'; }} >> '{1}'\nexec sleep 300\n",
                root.display(),
                log.display()
            ),
        );
        let world = World { _temp: temp, root, sessions, home, projects, bin };
        let dir = world.projects.join("demo");
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        std::fs::write(world.bin.join("http.port"), "1").unwrap();
        std::fs::write(world.bin.join("ans/config.out"), "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}").unwrap();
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

    /// 자식 프로세스가 보는 프로세스 환경. 안전장치: 설정 위치가 이 시험의 임시 폴더 밖이면 멈춘다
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

    /// 기계의 실행 파일을 node 자리에 둔다. `true`는 ping을 통과시키고 `false`는 통과시키지 못한다
    fn put_node(&self, from: &str) {
        let node = self.bin.join("node");
        std::fs::copy(from, &node).unwrap();
        std::fs::set_permissions(&node, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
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

async fn start(world: &World, extra_env: &[(&str, &str)], ids: &[&str], wait: (u64, u64)) -> Engine {
    // 샌드박스 작업 폴더는 `os.tmpdir()`처럼 이 프로세스의 `TMPDIR` 아래에 만든다(시험은 한 번에 하나씩 돈다)
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let boot = BootOptions { dependency_poll_ms: 20, readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() }, ..BootOptions::default() };
    let app = EngineApp::new(world.sessions.clone(), env)
        .with_docker_bin(world.bin.join("docker").to_str().unwrap())
        .with_process_env(world.process_env())
        .with_boot_options(boot)
        .with_session_ids(ids)
        .with_first_request_wait(Duration::from_millis(wait.0), Duration::from_millis(wait.1));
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

/// 요청 하나. `cookie`가 거짓이면 로컬 토큰 쿠키를 싣지 않는다. `headers`는 덧붙일 머리(같은 이름이면 `Host`도 바꾼다)
async fn send_with(engine: &Engine, method: &str, path: &str, headers: &[(&str, &str)], cookie: bool, body: Option<&str>) -> RawResponse {
    let host = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("host")).map_or("localhost:3000", |(_, value)| value);
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if cookie {
        head.push_str(&format!("Cookie: b_studio_local={}\r\n", engine.token));
    }
    for (name, value) in headers.iter().filter(|(name, _)| !name.eq_ignore_ascii_case("host")) {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(body) = body {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    if let Some(body) = body {
        head.push_str(body);
    }
    request(engine.port, &head).await
}

/// 요청을 보내고 연결이 닫힐 때까지 읽는다(`Connection: close`). `common::raw_request`는 머리를 5초만 기다리는데, 첫 요청과 함께 만들기는 세션을 만들고 실행이 시작되기까지 기다려
/// 기계가 바쁘면 5초를 넘는다(2026-12-11 부하 평균 15에서 한 번 걸렸다). 그래서 상한을 넉넉히 둔다
async fn request(port: u16, raw: &str) -> RawResponse {
    let read = async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await.unwrap();
        bytes
    };
    let bytes = tokio::time::timeout(Duration::from_secs(90), read).await.expect("90초 안에 응답이 끝나지 않았다");
    let end = bytes.windows(4).position(|window| window == b"\r\n\r\n").expect("응답 머리가 끝나지 않았다") + 4;
    let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
    let length = head.split("\r\n").find_map(|line| {
        let lower = line.to_ascii_lowercase();
        lower.strip_prefix("content-length:").map(|value| value.trim().parse::<usize>().unwrap())
    });
    let length = length.unwrap_or(0);
    assert_eq!(bytes.len() - end, length, "본문 길이가 content-length와 다르다");
    RawResponse { head, body: bytes[end..].to_vec() }
}

async fn send(engine: &Engine, method: &str, path: &str, body: Option<&str>) -> RawResponse {
    send_with(engine, method, path, &[], true, body).await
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

/// 직접 고르기 요청 본문. `extra`는 `{...}` 안에 덧붙일 JSON 조각(앞에 쉼표를 붙여 준다)
fn routed(request: &str, extra: &str) -> String {
    let extra = if extra.is_empty() { String::new() } else { format!(",{extra}") };
    format!(r#"{{"projectId":"demo","route":"direct","backend":"claude-code","terminal":true,"request":{}{extra}}}"#, json!(request))
}

/// 일반 세션 하나를 만든다(첫 요청 없이)
async fn make_plain(engine: &Engine, headers: &[(&str, &str)]) -> String {
    let made = send_with(engine, "POST", "/api/sessions", headers, true, Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", text_of(&made));
    json_of(&made)["id"].as_str().unwrap().to_owned()
}

async fn snapshot(engine: &Engine, id: &str) -> Value {
    let response = send(engine, "GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(response.status(), 200, "{}", text_of(&response));
    json_of(&response)
}

/// 표의 스냅샷에 켜 둔 허용이 있는가(`allowCheckChangesNext: true`). 다른 값이면 시험이 멈춘다
async fn armed(engine: &Engine, id: &str) -> bool {
    match snapshot(engine, id).await.get(FLAG) {
        None => false,
        Some(Value::Bool(true)) => true,
        Some(other) => panic!("{FLAG}가 true나 없음이 아닙니다: {other}"),
    }
}

fn check_changes(id: &str) -> String {
    format!("/api/sessions/{id}/check-changes")
}

async fn arm(engine: &Engine, id: &str, allow: bool) {
    let response = send(engine, "POST", &check_changes(id), Some(&json!({ "allow": allow }).to_string())).await;
    assert_eq!(response.status(), 200, "{}", text_of(&response));
    assert_eq!(json_of(&response), json!({ "armed": allow }));
}

/// 만든 세션을 멈춘다(가짜 docker가 샌드박스 id를 알도록 저장 파일에서 읽어 둔다)
async fn stop(world: &World, engine: &Engine, id: &str) {
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", text_of(&response));
}

fn stored_flag(world: &World, id: &str) -> Option<Value> {
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(id)).unwrap()).unwrap();
    stored["snapshot"].get(FLAG).cloned()
}

// ───────────────────────── 실행을 여는 효과 ─────────────────────────

/// 기다리는 것은 모두 통과한다. `gate`가 있으면 감시의 위반을 읽는 자리(점유를 잡은 뒤, 붙이기 전)에서 그것이 열릴 때까지 기다린다
#[derive(Default)]
struct Effects {
    gate: Option<(Arc<Notify>, Arc<Notify>)>,
    fail_relaying: bool,
}

impl RunEffects for Effects {
    fn save_local_edits(&self) -> jangseung_server::engine::terminal_core::BoxFut<'_, Result<Option<jangseung_guard::js_json::JsValue>, String>> {
        Box::pin(async { Ok(None) })
    }

    fn relaying(&self) -> BoxFut<'_, Result<(), String>> {
        let fail = self.fail_relaying;
        Box::pin(async move { if fail { Err("준비 실패".to_owned()) } else { Ok(()) } })
    }
    fn realign_git(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async { Ok("fp".to_owned()) })
    }
    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>> {
        let gate = self.gate.clone();
        Box::pin(async move {
            if let Some((reached, release)) = gate {
                reached.notify_one();
                release.notified().await;
            }
            None
        })
    }
}

/// 사람의 요청(`from_prompt`)이나 도구 호출이 여는 실행. `read_only`가 `None`이면 요청 글로 가린다
async fn open(engine: &Engine, id: &str, effects: &Effects, request: &str, from_prompt: bool, read_only: Option<bool>) -> Result<Begun, RunError> {
    let host = engine.app.terminal_run_host(id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), begin_terminal_run(&host, effects, request, BeginOptions { from_prompt, read_only })).await.expect("실행 열기가 20초 안에 끝나지 않았습니다")
}

async fn opened(engine: &Engine, id: &str, request: &str, from_prompt: bool, read_only: Option<bool>) -> Arc<ActiveRun> {
    match open(engine, id, &Effects::default(), request, from_prompt, read_only).await.unwrap() {
        Begun::Opened(run) => run,
        Begun::Busy(text) => panic!("열려야 한다: {text}"),
    }
}

fn took(run: &ActiveRun) -> bool {
    run.terminal().allow_check_changes
}

/// 실행을 닫는다(턴 끝의 통과·실패·취소·패닉이 실행을 닫는 마지막 걸음은 모두 점유를 그 표로 푸는 것이다)
async fn close(engine: &Engine, id: &str, run: &ActiveRun) {
    let host = engine.app.terminal_run_host(id).await.unwrap();
    assert!(release_ticket(&host, run.ticket));
}

// ───────────────────────── 라우트 ─────────────────────────

#[tokio::test]
async fn 라우트는_켜고_끄며_스냅샷과_저장_파일에_남기고_node와_같은_글로_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20)).await;
    let id = make_plain(&engine, &[]).await;
    assert!(!armed(&engine, &id).await);
    // 켜기: 200 {"armed":true}, 스냅샷에 보이고 저장 파일에도 쓴다(Node `schedulePersist`)
    arm(&engine, &id, true).await;
    assert!(armed(&engine, &id).await);
    assert_eq!(stored_flag(&world, &id), Some(json!(true)));
    // 두 번 켜도 같다
    arm(&engine, &id, true).await;
    // 끄기: 키를 지운다(`undefined`)
    arm(&engine, &id, false).await;
    assert!(!armed(&engine, &id).await);
    assert_eq!(stored_flag(&world, &id), None);
    // 본문 검사(400): `request.json().catch(() => ({}))` 뒤 `typeof body.allow !== 'boolean'`
    for body in [r#"{"allow":"yes"}"#, r#"{"allow":1}"#, r#"{"allow":null}"#, r#"{}"#, "", "not json", "[true]", "5", r#""allow""#, r#"{"Allow":true}"#] {
        let response = send(&engine, "POST", &check_changes(&id), Some(body)).await;
        assert_eq!((response.status(), error_of(&response).as_str()), (400, "allow는 true나 false여야 합니다"), "본문 {body:?}");
        assert!(!armed(&engine, &id).await, "본문 {body:?}이 허용을 켰다");
    }
    // 본문이 없는 요청도 400이다
    let none = send(&engine, "POST", &check_changes(&id), None).await;
    assert_eq!(none.status(), 400, "{}", text_of(&none));
    // BOM은 떼고 읽는다(`request.json()`)
    let bom = send(&engine, "POST", &check_changes(&id), Some("\u{feff}{\"allow\":true}")).await;
    assert_eq!((bom.status(), json_of(&bom)), (200, json!({ "armed": true })));
    arm(&engine, &id, false).await;
    // 같은 키가 두 번이면 뒤의 값이다(JSON.parse)
    let twice = send(&engine, "POST", &check_changes(&id), Some(r#"{"allow":true,"allow":false}"#)).await;
    assert_eq!((twice.status(), json_of(&twice)), (200, json!({ "armed": false })));
    // Node가 던지는 본문(`null.allow`은 TypeError, 500)과 상한을 넘는 본문은 모른다(501)이고 아무것도 바꾸지 않는다
    for body in ["null".to_owned(), format!(r#"{{"allow":true,"pad":"{}"}}"#, "x".repeat(70 * 1024))] {
        let response = send(&engine, "POST", &check_changes(&id), Some(&body)).await;
        assert_eq!(response.status(), 501, "{}", text_of(&response));
        assert!(!armed(&engine, &id).await);
    }
    // 없는 세션은 본문 검사 뒤 404
    let missing = send(&engine, "POST", &check_changes("no-such-session"), Some(r#"{"allow":true}"#)).await;
    assert_eq!((missing.status(), error_of(&missing).as_str()), (404, "세션을 찾을 수 없습니다"));
    let missing_bad = send(&engine, "POST", &check_changes("no-such-session"), Some(r#"{"allow":"yes"}"#)).await;
    assert_eq!(missing_bad.status(), 400, "본문 검사가 세션 찾기보다 앞이다");
    // GET·다른 꼴의 경로는 이 라우트가 아니다
    assert_eq!(send(&engine, "GET", &check_changes(&id), None).await.status(), 501);
    assert_eq!(send(&engine, "POST", &format!("/api/sessions/{id}/check-changes/"), Some(r#"{"allow":true}"#)).await.status(), 501);
    assert!(!armed(&engine, &id).await);
    // 멈추면 켜 둔 허용을 지운다(N2, ADR-215)
    arm(&engine, &id, true).await;
    stop(&world, &engine, &id).await;
    assert!(!armed(&engine, &id).await, "멈춘 세션에 허용이 남았다");
}

#[tokio::test]
async fn 라우트는_로컬_토큰과_같은_출처와_이_컴퓨터_주소를_요구한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20)).await;
    let id = make_plain(&engine, &[]).await;
    let body = Some(r#"{"allow":true}"#);
    // 로컬 토큰 쿠키가 없다
    let no_token = send_with(&engine, "POST", &check_changes(&id), &[], false, body).await;
    assert_eq!(no_token.status(), 403, "{}", text_of(&no_token));
    // 다른 출처(Origin)
    let cross = send_with(&engine, "POST", &check_changes(&id), &[("Origin", "http://evil.example")], true, body).await;
    assert_eq!((cross.status(), error_of(&cross).as_str()), (403, "다른 출처에서 보낸 요청은 받지 않습니다"));
    // 이 컴퓨터가 아닌 주소
    let remote = send_with(&engine, "POST", &check_changes(&id), &[("Host", "evil.example")], true, body).await;
    assert_eq!(remote.status(), 403, "{}", text_of(&remote));
    assert!(!armed(&engine, &id).await, "거절한 요청이 허용을 켰다");
    stop(&world, &engine, &id).await;
}

#[tokio::test]
async fn 인증을_켠_서버에서는_만든_사람만_켜고_관리자도_남의_세션에는_못_켠다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET), ("JANGSEUNG_AUTH_ADMINS", "root")], &[ID], (150, 20)).await;
    let as_user = |user: &'static str| -> Vec<(&'static str, &'static str)> { vec![("x-b-studio-proxy-secret", SECRET), ("x-forwarded-user", user)] };
    let id = make_plain(&engine, &as_user("dev")).await;
    let read = |user: &'static str| {
        let headers = as_user(user);
        let engine = &engine;
        let id = id.clone();
        async move { json_of(&send_with(engine, "GET", &format!("/api/sessions/{id}"), &headers, false, None).await).get(FLAG).cloned() }
    };
    let body = Some(r#"{"allow":true}"#);
    // 바꿀 권한이 없는 사람: 세션을 바꾸는 권한(`authorizeSession`)이 먼저다
    let other = send_with(&engine, "POST", &check_changes(&id), &as_user("eve"), false, body).await;
    assert_eq!((other.status(), error_of(&other).as_str()), (403, "이 세션은 dev님이 만들었습니다. 만든 사람이나 관리자만 바꿀 수 있습니다"));
    // 관리자: 터미널을 움직이는 요청은 만든 사람만(`authorizeSessionOwner`, #1353)
    let admin = send_with(&engine, "POST", &check_changes(&id), &as_user("root"), false, body).await;
    assert_eq!((admin.status(), error_of(&admin).as_str()), (403, "이 세션의 터미널은 dev님만 움직일 수 있습니다. 관리자는 보고 닫을 수만 있습니다"));
    assert_eq!(read("dev").await, None, "거절한 요청이 허용을 켰다");
    // 이 컴퓨터가 아닌 주소: 인증을 켠 서버도 서버 방식 터미널을 켜지 않았으면 이 컴퓨터의 주소만 받는다(`assertLocalRequest`)
    let mut remote = as_user("dev");
    remote.push(("Host", "studio.example"));
    let remote = send_with(&engine, "POST", &check_changes(&id), &remote, false, body).await;
    assert_eq!(remote.status(), 403, "{}", text_of(&remote));
    assert_eq!(read("dev").await, None, "다른 주소의 요청이 허용을 켰다");
    // 없는 세션은 만든 사람 검사가 404로 답한다
    let missing = send_with(&engine, "POST", &check_changes("no-such-session"), &as_user("dev"), false, body).await;
    assert_eq!(missing.status(), 404, "{}", text_of(&missing));
    // 만든 사람
    let owner = send_with(&engine, "POST", &check_changes(&id), &as_user("dev"), false, body).await;
    assert_eq!((owner.status(), json_of(&owner)), (200, json!({ "armed": true })));
    assert_eq!(read("dev").await, Some(json!(true)));
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(&id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    let stopped = send_with(&engine, "DELETE", &format!("/api/sessions/{id}"), &as_user("dev"), false, None).await;
    assert_eq!(stopped.status(), 200, "{}", text_of(&stopped));
}

// ───────────────────────── 가져가기 ─────────────────────────

#[tokio::test]
async fn 켜_둔_허용은_사람의_요청이_연_만들기_실행_하나만_가져가고_닫힌_뒤의_실행은_가져가지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20)).await;
    let id = make_plain(&engine, &[]).await;
    arm(&engine, &id, true).await;
    // 읽기만 요청은 게이트를 돌리지 않아 가져가지 않고 남긴다(ADR-164)
    let read_only = opened(&engine, &id, "[읽기만] hello.txt를 설명해 주세요", true, None).await;
    assert!(!took(&read_only));
    assert!(armed(&engine, &id).await);
    close(&engine, &id, &read_only).await;
    // 도구 호출이 연 실행(요청 훅 없이)은 가져가지 않는다(P3)
    let by_tool = opened(&engine, &id, "", false, Some(false)).await;
    assert!(!took(&by_tool));
    assert!(armed(&engine, &id).await);
    close(&engine, &id, &by_tool).await;
    // 사람의 만들기 요청이 가져가고, 표시는 그 자리에서 지운다
    let first = opened(&engine, &id, "hello.txt를 고쳐 주세요", true, None).await;
    assert!(took(&first));
    assert!(!armed(&engine, &id).await, "가져간 뒤에도 표시가 남았다");
    // 그 실행이 어떻게 닫히든(통과·실패·취소·패닉 모두 마지막에 점유를 푼다) 다음 요청은 가져가지 않는다
    close(&engine, &id, &first).await;
    let second = opened(&engine, &id, "hello.txt를 또 고쳐 주세요", true, None).await;
    assert!(!took(&second), "앞 요청의 허용이 다음 요청에 쓰였다");
    close(&engine, &id, &second).await;
    stop(&world, &engine, &id).await;
}

#[tokio::test]
async fn 동시에_들어온_두_요청은_하나만_열고_그_실행만_가져간다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20)).await;
    let id = make_plain(&engine, &[]).await;
    for _ in 0..5 {
        arm(&engine, &id, true).await;
        let (left_effects, right_effects) = (Effects::default(), Effects::default());
        let (left, right) = tokio::join!(open(&engine, &id, &left_effects, "왼쪽 요청", true, None), open(&engine, &id, &right_effects, "오른쪽 요청", true, None));
        let runs: Vec<Arc<ActiveRun>> = [left.unwrap(), right.unwrap()].into_iter().filter_map(|begun| if let Begun::Opened(run) = begun { Some(run) } else { None }).collect();
        assert_eq!(runs.len(), 1, "둘 다 열렸거나 둘 다 열리지 않았다");
        assert!(took(&runs[0]));
        assert!(!armed(&engine, &id).await);
        close(&engine, &id, &runs[0]).await;
    }
    stop(&world, &engine, &id).await;
}

#[tokio::test]
async fn 여는_사이에_사람이_끈_허용은_가져가지_않고_여는_사이에_켠_허용은_다음_요청에_남긴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20)).await;
    let id = make_plain(&engine, &[]).await;
    // 켜 둔 채 열기 시작 → 점유를 잡고 기다리는 사이에 끈다 → 붙일 때 다시 보면 꺼져 있다: 가져가지 않는다(Node는 열기 전에 읽은 값을 쓴다, ADR-345)
    arm(&engine, &id, true).await;
    let (reached, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let effects = Effects { gate: Some((reached.clone(), release.clone())), ..Effects::default() };
    let begin = open(&engine, &id, &effects, "hello.txt를 고쳐 주세요", true, None);
    let flip = async {
        reached.notified().await;
        arm(&engine, &id, false).await;
        release.notify_one();
    };
    let (begun, ()) = tokio::join!(begin, flip);
    let Begun::Opened(run) = begun.unwrap() else { panic!("열려야 한다") };
    assert!(!took(&run), "사람이 끈 허용을 가져갔다");
    assert!(!armed(&engine, &id).await);
    close(&engine, &id, &run).await;
    // 꺼진 채 열기 시작 → 기다리는 사이에 켠다 → 이 실행은 가져가지 않고 다음 요청에 남긴다(Node와 같다)
    let (reached, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let effects = Effects { gate: Some((reached.clone(), release.clone())), ..Effects::default() };
    let begin = open(&engine, &id, &effects, "hello.txt를 고쳐 주세요", true, None);
    let flip = async {
        reached.notified().await;
        arm(&engine, &id, true).await;
        release.notify_one();
    };
    let (begun, ()) = tokio::join!(begin, flip);
    let Begun::Opened(run) = begun.unwrap() else { panic!("열려야 한다") };
    assert!(!took(&run));
    assert!(armed(&engine, &id).await);
    close(&engine, &id, &run).await;
    let next = opened(&engine, &id, "다음 요청", true, None).await;
    assert!(took(&next));
    close(&engine, &id, &next).await;
    stop(&world, &engine, &id).await;
}

#[tokio::test]
async fn 열지_못한_요청은_가져가지_않고_다음_요청에_남기며_멈추면_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20)).await;
    let id = make_plain(&engine, &[]).await;
    arm(&engine, &id, true).await;
    // 준비가 실패한 요청: 열리지 않았으니 가져가지 않는다(N2: 열기 전에 지우면 허용이 쓰이지 않은 채 사라진다)
    let refused = open(&engine, &id, &Effects { fail_relaying: true, ..Effects::default() }, "hello.txt를 고쳐 주세요", true, None).await.unwrap();
    assert!(matches!(refused, Begun::Busy(_)));
    assert!(armed(&engine, &id).await);
    // 멈추면 지운다
    stop(&world, &engine, &id).await;
    assert!(!armed(&engine, &id).await);
}

// ───────────────────────── 만들기의 allowCheckChanges ─────────────────────────

/// 진짜 CLI가 뜬 뒤 요청 훅을 부르는 흉내: 가짜 claude가 뜨면 실행을 연다. 연 실행이 허용을 가져갔는지를 돌려준다
fn hook_after_launch(world: &World, engine: &Engine, read_only: Option<bool>) -> tokio::task::JoinHandle<bool> {
    let (log, app) = (world.root.join("claude.log"), engine.app.clone());
    tokio::spawn(async move {
        loop {
            if std::fs::metadata(&log).map(|meta| meta.len() > 0).unwrap_or(false) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let host = app.terminal_run_host(ID).await.unwrap();
        let begun = begin_terminal_run(&host, &Effects::default(), "테스트 명령을 바꿔 주세요", BeginOptions { from_prompt: true, read_only }).await.unwrap();
        let Begun::Opened(run) = begun else { panic!("열려야 한다") };
        let took = run.terminal().allow_check_changes;
        assert!(release_ticket(&host, run.ticket));
        took
    })
}

#[tokio::test]
async fn 만들기의_allow_check_changes는_첫_요청의_실행이_가져가고_다음_요청은_가져가지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, &[], &[ID], (20_000, 20)).await;
    let hook = hook_after_launch(&world, &engine, None);
    let response = send(&engine, "POST", "/api/sessions", Some(&routed("테스트 명령을 바꿔 주세요", r#""intent":"build","allowCheckChanges":true"#))).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    assert!(hook.await.unwrap(), "첫 요청의 실행이 허용을 가져가지 않았다");
    let body = json_of(&response);
    assert_eq!(body["terminal"], json!({ "opened": true, "pasted": true }));
    assert!(body["session"].get(FLAG).is_none(), "응답의 세션에 허용이 남았다: {}", body["session"]);
    assert!(!armed(&engine, ID).await);
    let next = opened(&engine, ID, "테스트 명령을 또 바꿔 주세요", true, None).await;
    assert!(!took(&next), "첫 요청의 허용이 다음 요청에 쓰였다");
    close(&engine, ID, &next).await;
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 만들기의_첫_요청이_읽기만으로_시작되면_쓰이지_않은_허용을_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, &[], &[ID], (20_000, 20)).await;
    let hook = hook_after_launch(&world, &engine, Some(true));
    let response = send(&engine, "POST", "/api/sessions", Some(&routed("테스트 명령을 바꿔 주세요", r#""allowCheckChanges":true"#))).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    assert!(!hook.await.unwrap());
    // 사람이 이 요청에 켠 허용이다. 이 요청이 쓰지 않았으면 나중의 다른 요청이 가져가지 않게 지운다(Node는 남긴다, ADR-345)
    assert!(!armed(&engine, ID).await, "첫 요청이 쓰지 않은 허용이 남았다");
    let next = opened(&engine, ID, "테스트 명령을 또 바꿔 주세요", true, None).await;
    assert!(!took(&next));
    close(&engine, ID, &next).await;
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 만들기의_첫_요청을_넘기지_못하면_허용을_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // ping이 통과하지 못하는 node: 열기가 실패한다
    world.put_node("/usr/bin/false");
    let engine = start(&world, &[], &[ID], (20_000, 20)).await;
    let response = send(&engine, "POST", "/api/sessions", Some(&routed("테스트 명령을 바꿔 주세요", r#""allowCheckChanges":true"#))).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    assert!(json_of(&response)["sendError"].is_string(), "{}", text_of(&response));
    assert!(json_of(&response)["session"].get(FLAG).is_none());
    // 첫 요청은 CLI에 가지 않았다. 사람이 그 터미널에 직접 넣는 다음 요청이 허용을 가져가지 않게 지운다(Node는 남긴다, ADR-345)
    assert!(!armed(&engine, ID).await, "넘기지 못한 첫 요청의 허용이 남았다");
    assert_eq!(stored_flag(&world, ID), None, "저장 파일에 허용이 남았다");
    let next = opened(&engine, ID, "직접 넣은 요청", true, None).await;
    assert!(!took(&next));
    close(&engine, ID, &next).await;
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 만들기의_첫_요청이_상한_안에_시작되지_않으면_허용을_남겨_늦게_시작된_그_요청이_가져간다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, &[], &[ID], (300, 20)).await;
    let response = send(&engine, "POST", "/api/sessions", Some(&routed("테스트 명령을 바꿔 주세요", r#""allowCheckChanges":true"#))).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    assert!(json_of(&response)["terminal"]["pasteError"].is_string(), "{}", text_of(&response));
    // 첫 요청은 CLI 인자로 넘어갔다(폴더 신뢰 창 등에 사람이 답하면 이어진다). 그 요청이 가져가게 남긴다(Node와 같다)
    assert!(armed(&engine, ID).await);
    let late = opened(&engine, ID, "테스트 명령을 바꿔 주세요", true, None).await;
    assert!(took(&late));
    close(&engine, ID, &late).await;
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 읽기만_의도와_false는_허용을_켜지_않는다() {
    let _serial = SERIAL.lock().await;
    for (index, extra) in [r#""intent":"ask","allowCheckChanges":true"#, r#""allowCheckChanges":false"#].into_iter().enumerate() {
        let world = World::new();
        world.put_node("/usr/bin/true");
        let engine = start(&world, &[], &[ID], (300, 20)).await;
        let response = send(&engine, "POST", "/api/sessions", Some(&routed("설명해 주세요", extra))).await;
        assert_eq!(response.status(), 201, "{index}: {}", text_of(&response));
        assert!(!armed(&engine, ID).await, "{index}: 허용이 켜졌다");
        stop(&world, &engine, ID).await;
    }
}
