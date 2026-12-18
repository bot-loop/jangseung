//! 첫 요청과 함께 세션 만들기(T9, #1821): `POST /api/sessions`의 `route: direct` + `terminal: true`가 세션을 만들고, 터미널을 열며 첫 요청을 CLI 실행 인자로 넘기고,
//! 그 요청의 실행이 시작되기를 기다린 뒤 201 `{session, routing, terminal | sendError}`로 답한다(Node `startRoutedSession`).
//! 진짜 docker·모델·CLI를 쓰지 않는다. CLI는 인자를 적고 잠드는 가짜 `claude`(스크립트)이고 docker는 가짜 docker다. 모든 폴더는 임시 폴더다.
//! 기대값에 기계에 달린 값을 넣지 않는다.
mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use common::{raw_request, RawResponse};
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_run::{begin_terminal_run, BeginOptions, Begun, RunEffects};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const ID: &str = "abc12345";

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
        std::fs::write(world.bin.join("ans/config.out"), "{\"name\":\"x\",\"services\":{\"app\":{}}}").unwrap();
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

    /// 가짜 claude가 받은 인자들(떴을 때마다 한 줄)
    fn launches(&self) -> Vec<Vec<String>> {
        let bytes = std::fs::read(self.root.join("claude.log")).unwrap_or_default();
        // 가짜 claude는 인자를 하나씩 덧붙이고 끝에 0x1e를 쓴다. 끝 표시가 아직 없는 마지막 조각은 쓰는 중이라 세지 않는다(세면 잘린 인자를 읽는다)
        let complete = bytes.iter().rposition(|byte| *byte == 0x1e).map_or(&bytes[..0], |end| &bytes[..end]);
        complete
            .split(|byte| *byte == 0x1e)
            .filter(|record| !record.is_empty())
            .map(|record| record.split(|byte| *byte == 0).filter(|arg| !arg.is_empty()).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect())
            .collect()
    }

    fn session_dirs(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.sessions).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    fn gateway_dir_entries(&self) -> Vec<String> {
        std::fs::read_dir(self.root.join("gateway")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect()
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

/// 직접 고르기 요청 본문. `extra`는 `{...}` 안에 덧붙일 JSON 조각(앞에 쉼표를 붙여 준다)
fn routed(request: &Value, extra: &str) -> String {
    let extra = if extra.is_empty() { String::new() } else { format!(",{extra}") };
    format!(r#"{{"projectId":"demo","route":"direct","backend":"claude-code","terminal":true,"request":{request}{extra}}}"#)
}

/// 만든 세션을 멈춘다(가짜 docker가 샌드박스 id를 알도록 저장 파일에서 읽어 둔다)
async fn stop(world: &World, engine: &Engine, id: &str) {
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", text_of(&response));
}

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

/// 만들기도 열기도 하지 않았다: 세션 폴더·관문·CLI가 없다
fn assert_nothing_made(world: &World, engine: &Engine) {
    assert_eq!(world.session_dirs(), Vec::<String>::new(), "세션 폴더가 만들어졌다");
    assert!(world.launches().is_empty(), "CLI가 떴다");
    assert!(engine.app.gateways().is_empty(), "관문이 떴다");
    assert_eq!(world.gateway_dir_entries(), Vec::<String>::new(), "관문 폴더의 파일이 있다");
}

// ───────────────────────── 성공 ─────────────────────────

#[tokio::test]
async fn 직접_고르기는_세션을_만들고_첫_요청을_cli_인자로_넘기고_실행이_시작된_뒤에_201로_답한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, &[], &[ID], (20_000, 20)).await;
    // 진짜 CLI가 뜬 뒤 요청 훅을 부르는 흉내: 가짜 claude가 뜨면 그 마지막 인자로 실행을 연다. 응답은 이 일 뒤에야 나와야 한다
    let begun = Arc::new(AtomicBool::new(false));
    let hook = {
        let (log_world, app, begun) = (world.root.clone(), engine.app.clone(), begun.clone());
        tokio::spawn(async move {
            loop {
                if std::fs::metadata(log_world.join("claude.log")).map(|meta| meta.len() > 0).unwrap_or(false) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let host = app.terminal_run_host(ID).await.unwrap();
            begun.store(true, Ordering::SeqCst);
            let opened = begin_terminal_run(&host, &Passing, "hello.txt를 고쳐 주세요", BeginOptions { from_prompt: true, read_only: None }).await.unwrap();
            assert!(matches!(opened, Begun::Opened(_)));
        })
    };
    let response = send(&engine, "POST", "/api/sessions", Some(&routed(&json!("  hello.txt를 고쳐 주세요  "), ""))).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    assert!(begun.load(Ordering::SeqCst), "실행이 시작되기 전에 답했다");
    hook.await.unwrap();
    let body = json_of(&response);
    assert_eq!(body["session"]["id"], ID);
    assert_eq!(body["session"]["running"], true, "응답의 세션은 실행이 시작된 뒤의 것이다");
    assert_eq!(body["session"]["status"], "idle");
    assert_eq!(body["session"]["backend"], "claude-code");
    assert_eq!(body["session"]["terminal"], true);
    assert_eq!(body["terminal"], json!({ "opened": true, "pasted": true }));
    assert_eq!(body["routing"], json!({ "backend": "claude-code", "rule": "direct", "matched": "직접 고름", "kind": body["routing"]["kind"], "skipped": [] }));
    assert!(body["routing"]["kind"]["complexity"].is_string() && body["routing"]["kind"]["risk"].is_string());
    assert!(body.get("sendError").is_none());
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["session", "routing", "terminal"]);
    // CLI는 한 번 떴고, 첫 요청(앞뒤 공백을 걷은 글)이 마지막 인자다
    let launches = world.launches();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].last().map(String::as_str), Some("hello.txt를 고쳐 주세요"));
    assert!(launches[0].iter().any(|arg| arg == "--settings"));
    assert_eq!(engine.app.gateways().len(), 1);
    // 만든 세션은 표에 있고 저장돼 있다
    assert_eq!(send(&engine, "GET", &format!("/api/sessions/{ID}"), None).await.status(), 200);
    assert!(world.stored_path(ID).exists());
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 실행이_시작되지_않으면_상한_뒤_안내와_함께_201로_답하고_세션과_터미널은_남긴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    // 상한 1.5초: Node의 `Math.round(ms / 1000)`은 2초다(JS는 .5를 올린다)
    let engine = start(&world, &[], &[ID], (1_500, 20)).await;
    let began = std::time::Instant::now();
    let response = send(&engine, "POST", "/api/sessions", Some(&routed(&json!("대답이 없는 요청"), ""))).await;
    assert!(began.elapsed() >= Duration::from_millis(1_500), "상한 전에 답했다");
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    let body = json_of(&response);
    assert_eq!(body["terminal"]["opened"], true);
    assert_eq!(body["terminal"]["pasted"], true);
    assert_eq!(
        body["terminal"]["pasteError"],
        "요청을 CLI에 넘겼지만 2초 안에 실행이 시작되지 않았습니다. CLI가 시작할 때 묻는 창(폴더 신뢰 등)이 떠 있으면 그 터미널에서 답하세요. 답하면 요청이 이어집니다"
    );
    assert_eq!(body["session"]["running"], false);
    assert!(body.get("sendError").is_none());
    // 세션은 지우지 않고, 터미널(CLI)은 떠 있다. 가짜 claude가 인자를 적는 일은 응답과 따로 돈다(부하가 크면 1.5초 안에 못 적는다: 기다려 본다)
    for _ in 0..200 {
        if !world.launches().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(world.launches().len(), 1);
    assert_eq!(engine.app.gateways().len(), 1);
    assert_eq!(send(&engine, "GET", &format!("/api/sessions/{ID}"), None).await.status(), 200);
    // 사람이 답해 늦게 시작돼도 이미 간 응답은 바뀌지 않는다(그 터미널에서 이어 간다)
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 열기가_실패하면_세션은_남기고_send_error로_201을_돌려주며_만든_관문은_되돌린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // ping이 통과하지 못하는 node
    world.put_node("/usr/bin/false");
    let engine = start(&world, &[], &[ID], (20_000, 20)).await;
    let response = send(&engine, "POST", "/api/sessions", Some(&routed(&json!("고쳐 주세요"), ""))).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    let body = json_of(&response);
    assert!(body["sendError"].as_str().is_some_and(|message| message.starts_with("터미널을 열지 못했습니다")), "{body}");
    assert!(body.get("terminal").is_none(), "{body}");
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["session", "routing", "sendError"]);
    assert_eq!(body["session"]["status"], "idle");
    assert_eq!(body["session"]["running"], false);
    // 세션은 남아 있고 CLI는 뜬 적이 없고 열기가 만든 관문·파일은 되돌렸다
    assert_eq!(send(&engine, "GET", &format!("/api/sessions/{ID}"), None).await.status(), 200);
    assert!(world.launches().is_empty());
    assert!(engine.app.gateways().is_empty());
    assert_eq!(world.gateway_dir_entries(), Vec::<String>::new());
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 첫_요청은_다듬어서_cli_인자가_되고_다듬은_뒤_비면_세션만_만들고_send_error로_답한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let ids = ["a0000001", "a0000002", "a0000003", "a0000004", "a0000005", "a0000006", "a0000007", "a0000008", "a0000009", "a0000010", "a0000011"];
    let engine = start(&world, &[], &ids, (150, 20)).await;
    let long = format!("{}끝", "가 ".repeat(5_000));
    // (요청 JSON, 의도, 기대하는 마지막 인자)
    let cases: Vec<(Value, &str, String)> = vec![
        // '-'로 시작: 옵션으로 읽히지 않게 앞말을 붙인다
        (json!("-x 위험한 옵션"), "build", "요청: -x 위험한 옵션".to_owned()),
        // '/'·'!'로 시작: CLI의 다른 모드를 열지 않게 앞말을 붙인다
        (json!("/model 바꿔 줘"), "build", "요청: /model 바꿔 줘".to_owned()),
        (json!("!rm -rf x"), "build", "요청: !rm -rf x".to_owned()),
        // 빈칸 없는 한 낱말: 하위 명령으로 읽히지 않게
        (json!("update"), "build", "요청: update".to_owned()),
        // NUL·ESC·방향 제어 문자는 지운다. CRLF는 줄바꿈 하나, 탭은 빈칸 둘
        (json!("a\u{0}b\u{1b}[31m c\u{202e}evil\r\nd\te"), "build", "ab[31m cevil\nd  e".to_owned()),
        // 읽기만 요청은 표시를 앞에 붙인다
        (json!("설명해 주세요"), "ask", "[읽기만] 설명해 주세요".to_owned()),
        // 보이지 않는 형식 문자(폭 없는 빈칸·태그 문자·줄 바꿈 힌트·글 중간의 BOM)는 지우고, 이모지 결합 문자(ZWJ)는 남긴다(#1832)
        (json!("가\u{200b}나\u{e0041}\u{e0042}다\u{ad}라\u{feff}마 👨\u{200d}👩"), "build", "가나다라마 👨\u{200d}👩".to_owned()),
        // 길이 상한: UTF-16 8000 단위에서 자르고 표시를 붙인다
        (json!(long), "build", format!("{}…(잘림)", long.encode_utf16().take(8_000).collect::<Vec<u16>>().pipe(|units| String::from_utf16_lossy(&units)))),
    ];
    for (index, (request, intent, expected)) in cases.iter().enumerate() {
        let id = ids[index];
        let response = send(&engine, "POST", "/api/sessions", Some(&routed(request, &format!(r#""intent":"{intent}""#)))).await;
        assert_eq!(response.status(), 201, "{index}: {}", text_of(&response));
        // 가짜 claude가 인자를 적는 일은 응답과 따로 돈다
        for _ in 0..200 {
            if world.launches().len() > index {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let launches = world.launches();
        assert_eq!(launches.len(), index + 1, "{index}: CLI가 뜨지 않았다");
        assert_eq!(launches[index].last(), Some(expected), "{index}: 요청 {request}");
        stop(&world, &engine, id).await;
    }
    // 다듬은 뒤 비는 요청(제어 문자만, 보이지 않는 형식 문자만): 세션은 만들고 터미널은 열지 않고 sendError로 답한다(Node는 세션을 만든 뒤에 이 검사를 한다).
    // 보이지 않는 형식 문자만인 요청은 앞뒤 공백을 걷어도 비지 않아 400이 아니라 여기까지 온다(#1832)
    for (offset, request) in [json!("\u{1}\u{2}\u{7f}"), json!("\u{200b}\u{e0041}\u{ad}\u{2060}")].iter().enumerate() {
        let id = ids[cases.len() + offset];
        let response = send(&engine, "POST", "/api/sessions", Some(&routed(request, ""))).await;
        assert_eq!(response.status(), 201, "{request}: {}", text_of(&response));
        let body = json_of(&response);
        assert_eq!(body["sendError"], "요청 내용을 입력하세요", "{request}: {body}");
        assert!(body.get("terminal").is_none(), "{request}: {body}");
        assert_eq!(world.launches().len(), cases.len(), "빈 요청 {request}으로 CLI가 떴다");
        assert_eq!(send(&engine, "GET", &format!("/api/sessions/{id}"), None).await.status(), 200);
        stop(&world, &engine, id).await;
    }
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

#[tokio::test]
async fn 모델은_앞뒤_공백을_걷어_routing에_싣고_비면_싣지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, &[], &["b0000001", "b0000002"], (150, 20)).await;
    let with_model = json_of(&send(&engine, "POST", "/api/sessions", Some(&routed(&json!("고쳐 주세요"), r#""model":"  opus  ""#))).await);
    assert_eq!(with_model["routing"]["model"], "opus");
    let blank = json_of(&send(&engine, "POST", "/api/sessions", Some(&routed(&json!("고쳐 주세요"), r#""model":"   ""#))).await);
    assert!(blank["routing"].get("model").is_none(), "{blank}");
    for id in ["b0000001", "b0000002"] {
        stop(&world, &engine, id).await;
    }
}

// ───────────────────────── 거절: 아무것도 만들지 않는다 ─────────────────────────

#[tokio::test]
async fn 이_엔진이_판정하지_못하는_요청은_아무것도_만들기_전에_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, &[], &[ID], (150, 20)).await;
    // 규칙으로 고르기(ADR-349)의 501 갈래는 `engine_create_rules.rs`가 본다
    for (name, body) in [
        ("계정을 고름", routed(&json!("고쳐 주세요"), r#""accountId":"claude-code""#)),
        // 설계 승인이 걸릴 수 있는 요구사항 id: 설계 문서를 읽는 판정은 옮기지 않았다
        ("요구사항 id", routed(&json!("R4.1을 구현해 주세요"), "")),
        // 원문에는 id가 없지만 다듬은 글(CLI로 가는 글)에는 생긴다: 제어 문자·방향 제어 문자를 지우면 `R4.1`이 된다(독립 검토 지적)
        ("다듬으면 생기는 요구사항 id(제어 문자)", routed(&json!("R\u{1}4.1 구현해 줘"), "")),
        ("다듬으면 생기는 요구사항 id(방향 제어 문자)", routed(&json!("R\u{202e}4.1 구현해 줘"), "")),
        // 보이지 않는 형식 문자도 다듬으면 빠진다(#1832): 원문의 `R?4.1`은 id가 아니지만 CLI로 가는 글은 `R4.1`이다
        ("다듬으면 생기는 요구사항 id(폭 없는 빈칸)", routed(&json!("R\u{200b}4.1 구현해 줘"), "")),
        ("다듬으면 생기는 요구사항 id(태그 문자)", routed(&json!("R\u{e0034}4.1 구현해 줘"), "")),
        ("다듬으면 생기는 요구사항 id(글 중간의 BOM)", routed(&json!("R\u{feff}4.1 구현해 줘"), "")),
        ("다듬으면 생기는 요구사항 id(줄 바꿈 힌트)", routed(&json!("R\u{ad}4.1 구현해 줘"), "")),
        ("다듬으면 생기는 요구사항 id(읽기만)", routed(&json!("R\u{2060}4.1 설명해 줘"), r#""intent":"ask""#)),
    ] {
        let response = send(&engine, "POST", "/api/sessions", Some(&body)).await;
        assert_eq!(response.status(), 501, "{name}: {}", text_of(&response));
        assert_nothing_made(&world, &engine);
    }
    // 확인 선언 변경 허용은 옮겼다(ADR-345, 가져가는 실행은 `engine_check_changes.rs`가 본다): 읽기만 요청도 만들기 요청도 만든다
    let ask = send(&engine, "POST", "/api/sessions", Some(&routed(&json!("설명해 주세요"), r#""allowCheckChanges":true,"intent":"ask""#))).await;
    assert_eq!(ask.status(), 201, "{}", text_of(&ask));
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 터미널을_열_수_없는_서버는_세션을_만들기_전에_501이다() {
    let _serial = SERIAL.lock().await;
    // node가 없다
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20)).await;
    let response = send(&engine, "POST", "/api/sessions", Some(&routed(&json!("고쳐 주세요"), ""))).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert!(!text_of(&response).contains(world.root.to_str().unwrap()), "응답에 서버 경로가 있다");
    assert_nothing_made(&world, &engine);
    // 컨테이너 방식(실험)
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, &[("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")], &[ID], (150, 20)).await;
    let response = send(&engine, "POST", "/api/sessions", Some(&routed(&json!("고쳐 주세요"), ""))).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert_nothing_made(&world, &engine);
}

#[tokio::test]
async fn 고른_ai에_로그인하지_않았으면_409이고_아무것도_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    std::fs::write(world.root.join("claude-logged-out"), "").unwrap();
    let engine = start(&world, &[], &[ID], (150, 20)).await;
    let response = send(&engine, "POST", "/api/sessions", Some(&routed(&json!("고쳐 주세요"), ""))).await;
    assert_eq!(response.status(), 409, "{}", text_of(&response));
    let message = json_of(&response)["error"].as_str().unwrap().to_owned();
    assert!(message.starts_with("고른 AI를 쓸 수 없어 요청을 보내지 않았습니다. claude-code: 로컬 Claude Code를 쓸 수 없습니다"), "{message}");
    assert_nothing_made(&world, &engine);
}

// ───────────────────────── 첫 요청이 들어오는 길 ─────────────────────────

/// 일반 세션 하나를 만든다(첫 요청 없이)
async fn make_plain(world: &World, engine: &Engine) -> String {
    let made = send(engine, "POST", "/api/sessions", Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", text_of(&made));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    assert!(world.stored_path(&id).exists());
    id
}

fn size() -> jangseung_server::engine::terminal_core::SizeRequest {
    jangseung_server::engine::terminal_core::SizeRequest { cols: Some(80.0), rows: Some(24.0) }
}

#[tokio::test]
async fn 열기_라우트는_본문의_첫_요청을_읽지_않고_인자_조립의_마지막_검사는_nul을_거절하고_되돌린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, &[], &["c0000001", "c0000002"], (150, 20)).await;
    let first = make_plain(&world, &engine).await;
    // 화면이 보내는 열기 요청에 첫 요청 모양의 필드를 실어도 CLI 인자가 되지 않는다(첫 요청이 들어오는 길은 만들기뿐이다)
    let opened = send(&engine, "POST", &format!("/api/sessions/{first}/terminal"), Some(r#"{"action":"open","cols":80,"rows":24,"initialPrompt":"몰래 넣은 요청","firstPrompt":"몰래 넣은 요청"}"#)).await;
    assert_eq!(opened.status(), 200, "{}", text_of(&opened));
    for _ in 0..200 {
        if !world.launches().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let launches = world.launches();
    assert_eq!(launches.len(), 1);
    assert!(launches[0].iter().all(|arg| !arg.contains("몰래")), "열기 요청의 본문이 CLI 인자가 됐다: {:?}", launches[0]);
    stop(&world, &engine, &first).await;
    // NUL이 든 글은 환경 변수로 넘길 수 없다: 마지막 검사(`first_prompt_arg`)가 거절하고 열기가 만든 것을 모두 되돌린다
    let second = make_plain(&world, &engine).await;
    let failure = engine.app.open_terminal_with(&second, size(), Some("a\0b c".to_owned())).await.unwrap_err();
    assert!(failure.message.contains("NUL"), "{}", failure.message);
    assert_eq!(world.launches().len(), 1, "거절한 글로 CLI가 떴다");
    assert!(engine.app.gateways().is_empty(), "관문이 남았다");
    assert_eq!(world.gateway_dir_entries(), Vec::<String>::new());
    // 한 번 거절한 뒤에도 같은 세션을 다시 열 수 있다
    assert_eq!(engine.app.open_terminal_with(&second, size(), Some("고쳐 주세요".to_owned())).await.ok(), Some(true));
    stop(&world, &engine, &second).await;
}

// ───────────────────────── 내 폴더 방식(ADR-364, #1872) ─────────────────────────
// 내 폴더 방식은 사용자의 프로젝트 폴더(`projects/demo`)에서 바로 일한다. 만든 뒤 열기가 실패해도 그 폴더는 건드리지 않는다.

const NONE: &[(&str, &str)] = &[("JANGSEUNG_AUTH", "none")];

fn local_body(request: &Value) -> String {
    routed(request, r#""workspace":"local""#)
}

impl World {
    fn user_dir(&self) -> PathBuf {
        self.projects.join("demo")
    }

    /// 사용자 폴더의 지문(경로 → 내용): 링크는 링크 글자. 만들기·열기·멈추기가 이 폴더를 바꾸지 않았는지 견준다
    fn user_tree(&self) -> Vec<(String, Vec<u8>)> {
        fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
            let Ok(read) = std::fs::read_dir(dir) else { return };
            for entry in read {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
                if kind.is_symlink() {
                    out.push((relative, format!("link:{}", std::fs::read_link(&path).unwrap().display()).into_bytes()));
                } else if kind.is_dir() {
                    out.push((format!("{relative}/"), Vec::new()));
                    walk(root, &path, out);
                } else {
                    out.push((relative, std::fs::read(&path).unwrap_or_default()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.user_dir(), &self.user_dir(), &mut out);
        out.sort();
        out
    }
}

#[tokio::test]
async fn 내_폴더_방식도_세션을_만들고_첫_요청을_넘기며_사용자_폴더는_바뀌지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, NONE, &[ID], (1_500, 20)).await;
    let before = world.user_tree();
    let response = send(&engine, "POST", "/api/sessions", Some(&local_body(&json!("고쳐 주세요")))).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    let body = json_of(&response);
    assert_eq!(body["session"]["id"], ID);
    assert_eq!(body["session"]["workspace"], "local");
    assert_eq!(body["terminal"]["opened"], true);
    assert_eq!(body["terminal"]["pasted"], true);
    assert!(body.get("sendError").is_none(), "{body}");
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["session", "routing", "terminal"]);
    assert_eq!(body["routing"]["rule"], "direct");
    // 작업 폴더는 사용자 폴더다: 체크포인트 저장소와 저장 파일은 세션 폴더에만 있다
    assert_eq!(body["session"]["workDir"], world.user_dir().to_string_lossy().as_ref());
    assert!(world.stored_path(ID).exists());
    for _ in 0..200 {
        if !world.launches().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let launches = world.launches();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].last().map(String::as_str), Some("고쳐 주세요"));
    assert_eq!(engine.app.gateways().len(), 1);
    assert_eq!(world.user_tree(), before, "사용자 폴더가 바뀌었다");
    // 같은 폴더의 두 번째 요청은 살아 있는 세션 때문에 409이고 아무것도 더 만들지 않는다
    let again = send(&engine, "POST", "/api/sessions", Some(&local_body(&json!("또 고쳐 주세요")))).await;
    assert_eq!(again.status(), 409, "{}", text_of(&again));
    assert!(json_of(&again)["error"].as_str().unwrap().contains(ID));
    assert_eq!(world.session_dirs().len(), 1);
    assert_eq!(engine.app.gateways().len(), 1);
    stop(&world, &engine, ID).await;
    assert_eq!(world.user_tree(), before, "멈춘 뒤 사용자 폴더가 바뀌었다");
}

#[tokio::test]
async fn 인증을_켠_서버에서는_내_폴더_방식_첫_요청이_터미널_거절로_먼저_닫히고_아무것도_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let secret = "0123456789abcdef0123456789abcdef-secret";
    let engine = start(&world, &[("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", secret)], &[ID], (150, 20)).await;
    let before = world.user_tree();
    let body = local_body(&json!("고쳐 주세요"));
    let head = format!(
        "POST /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nx-b-studio-proxy-secret: {secret}\r\nx-forwarded-user: dev\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        engine.token,
        body.len()
    );
    let response = raw_request(engine.port, &head).await;
    // 이 컴퓨터 방식 터미널은 인증을 끈 서버에서만 열려서, 내 폴더 방식의 403(`check_local_allowed`)보다 터미널 거절(400)이 앞선다. 403은 단위 시험이 본다
    assert_eq!(response.status(), 400, "{}", text_of(&response));
    assert!(json_of(&response)["error"].as_str().unwrap().starts_with("터미널로 보낼 수 없는 서버입니다"), "{}", text_of(&response));
    assert_nothing_made(&world, &engine);
    assert_eq!(world.user_tree(), before);
}

#[tokio::test]
async fn 내_폴더_방식도_열기가_실패하면_세션은_남기고_send_error이며_사용자_폴더는_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/false");
    let engine = start(&world, NONE, &[ID], (20_000, 20)).await;
    let before = world.user_tree();
    let response = send(&engine, "POST", "/api/sessions", Some(&local_body(&json!("고쳐 주세요")))).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    let body = json_of(&response);
    assert!(body["sendError"].as_str().is_some_and(|message| message.starts_with("터미널을 열지 못했습니다")), "{body}");
    assert!(body.get("terminal").is_none(), "{body}");
    assert_eq!(body["session"]["workspace"], "local");
    // 열기가 만든 관문·파일은 되돌렸고, 사용자 폴더는 열기 전과 같다(세션 폴더만 남는다)
    assert!(engine.app.gateways().is_empty());
    assert_eq!(world.gateway_dir_entries(), Vec::<String>::new());
    assert_eq!(world.session_dirs().len(), 1);
    assert!(world.user_dir().is_dir());
    assert_eq!(world.user_tree(), before);
    stop(&world, &engine, ID).await;
    assert_eq!(world.user_tree(), before);
}

#[tokio::test]
async fn 내_폴더_방식도_로그인하지_않았으면_409이고_사용자_폴더와_점유는_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    std::fs::write(world.root.join("claude-logged-out"), "").unwrap();
    let engine = start(&world, NONE, &[ID, "abc12346"], (150, 20)).await;
    let before = world.user_tree();
    let response = send(&engine, "POST", "/api/sessions", Some(&local_body(&json!("고쳐 주세요")))).await;
    assert_eq!(response.status(), 409, "{}", text_of(&response));
    assert!(json_of(&response)["error"].as_str().unwrap().starts_with("고른 AI를 쓸 수 없어 요청을 보내지 않았습니다"));
    assert_nothing_made(&world, &engine);
    assert_eq!(world.user_tree(), before);
    // 점유는 남지 않았다: 로그인한 뒤 같은 폴더로 만든다
    std::fs::remove_file(world.root.join("claude-logged-out")).unwrap();
    let ok = send(&engine, "POST", "/api/sessions", Some(&local_body(&json!("고쳐 주세요")))).await;
    assert_eq!(ok.status(), 201, "{}", text_of(&ok));
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 내_폴더_방식의_계정_지정은_만들기_전에_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.put_node("/usr/bin/true");
    let engine = start(&world, NONE, &[ID], (150, 20)).await;
    let before = world.user_tree();
    let account = send(&engine, "POST", "/api/sessions", Some(&routed(&json!("고쳐 주세요"), r#""workspace":"local","accountId":"claude-code""#))).await;
    assert_eq!(account.status(), 501, "{}", text_of(&account));
    assert_nothing_made(&world, &engine);
    assert_eq!(world.user_tree(), before);
}
