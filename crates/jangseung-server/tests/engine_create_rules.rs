//! 규칙으로 고르기(`POST /api/sessions`의 `route: rules` + `terminal: true`, ADR-349, #1806). Node `startRoutedSession` → `chooseBackend`와 같은 응답·같은 저장 상태를 내는지 본다.
//! 진짜 docker·모델·CLI를 쓰지 않는다. CLI는 가짜 `claude`(스크립트)이고 docker는 가짜 docker다. 규칙 파일·HOME·세션 폴더는 모두 임시 폴더다.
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
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const ID: &str = "abc12345";
const RULES: &str = r#"{"projectId":"demo","route":"rules","terminal":true,"request":"hello.txt를 고쳐 주세요"}"#;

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
        // 가짜 claude: `auth status`는 부를 때마다 pid를 적고, `claude-auth-sleep`이 있으면 답하지 않고 잠들며, `claude-logged-out`이 있으면 로그인 전인 척한다.
        // 그 밖에는 받은 인자를 NUL로 이어 한 줄(끝에 RS 0x1e)로 적고 오래 잠든다
        let log = root.join("claude.log");
        common::write_executable(
            &bin.join("claude"),
            &format!(
                "#!/bin/sh\nif [ \"$1\" = auth ]; then echo $$ >> '{0}/auth.pids'; if [ -f '{0}/claude-auth-sleep' ]; then exec sleep 30; fi; if [ -f '{0}/claude-logged-out' ]; then echo '{{\"loggedIn\":false}}'; else echo '{{\"loggedIn\":true}}'; fi; exit 0; fi\n{{ for a in \"$@\"; do printf '%s\\000' \"$a\"; done; printf '\\036'; }} >> '{1}'\necho $$ >> '{0}/term.pids'\nexec sleep 300\n",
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
        world.put_node("/usr/bin/true");
        world
    }

    /// 규칙 파일의 자리: 임시 HOME의 기본 자리(`~/.cache/jangseung/backend-rules.json`). 환경 변수로 바꾸지 않는다(기본 자리 찾기까지 본다)
    fn rules_file(&self) -> PathBuf {
        self.home.join(".cache/jangseung/backend-rules.json")
    }

    fn write_rules(&self, bytes: &[u8]) {
        std::fs::create_dir_all(self.rules_file().parent().unwrap()).unwrap();
        std::fs::write(self.rules_file(), bytes).unwrap();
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

    fn put_node(&self, from: &str) {
        let node = self.bin.join("node");
        std::fs::copy(from, &node).unwrap();
        std::fs::set_permissions(&node, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }

    fn stored_path(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))
    }

    /// 가짜 claude가 (터미널로) 받은 인자들(떴을 때마다 한 줄)
    fn launches(&self) -> Vec<Vec<String>> {
        let bytes = std::fs::read(self.root.join("claude.log")).unwrap_or_default();
        let complete = bytes.iter().rposition(|byte| *byte == 0x1e).map_or(&bytes[..0], |end| &bytes[..end]);
        complete
            .split(|byte| *byte == 0x1e)
            .filter(|record| !record.is_empty())
            .map(|record| record.split(|byte| *byte == 0).filter(|arg| !arg.is_empty()).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect())
            .collect()
    }

    /// 터미널로 뜬 CLI의 pid들
    fn term_pids(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("term.pids")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    /// `claude auth status`를 띄운 pid들
    fn auth_pids(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("auth.pids")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    fn session_dirs(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.sessions).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    fn tmp_entries(&self) -> Vec<String> {
        std::fs::read_dir(self.root.join("tmp")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect()
    }

    fn gateway_dir_entries(&self) -> Vec<String> {
        std::fs::read_dir(self.root.join("gateway")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect()
    }

    fn docker_calls(&self) -> String {
        std::fs::read_to_string(self.bin.join("calls.log")).unwrap_or_default().replace('\u{1f}', " ")
    }
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

async fn start(world: &World, extra_env: &[(&str, &str)], ids: &[&str], wait: (u64, u64), panic_at: Option<&'static str>) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let boot = BootOptions { dependency_poll_ms: 20, readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() }, ..BootOptions::default() };
    let mut app = EngineApp::new(world.sessions.clone(), env)
        .with_docker_bin(world.bin.join("docker").to_str().unwrap())
        .with_process_env(world.process_env())
        .with_boot_options(boot)
        .with_session_ids(ids)
        .with_first_request_wait(Duration::from_millis(wait.0), Duration::from_millis(wait.1));
    if let Some(step) = panic_at {
        app = app.with_step_panic(step);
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

fn text_of(response: &RawResponse) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

fn rules_body(request: &str, extra: &str) -> String {
    let extra = if extra.is_empty() { String::new() } else { format!(",{extra}") };
    format!(r#"{{"projectId":"demo","route":"rules","terminal":true,"request":{}{extra}}}"#, json!(request))
}

async fn stop(world: &World, engine: &Engine, id: &str) {
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", text_of(&response));
}

async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..300 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리다 시간이 지났습니다: {what}");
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

/// 만들기도 열기도 하지 않았다: 세션 폴더·관문·CLI·로그인 확인의 빈 폴더가 없다
fn assert_nothing_made(world: &World, engine: &Engine) {
    assert_eq!(world.session_dirs(), Vec::<String>::new(), "세션 폴더가 만들어졌다");
    assert!(world.launches().is_empty(), "CLI가 떴다");
    assert!(engine.app.gateways().is_empty(), "관문이 떴다");
    assert_eq!(world.gateway_dir_entries(), Vec::<String>::new(), "관문 폴더의 파일이 있다");
    assert!(world.tmp_entries().iter().all(|name| !name.starts_with("jangseung-auth-")), "로그인 확인의 빈 폴더가 남았다: {:?}", world.tmp_entries());
}

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill").args(["-0", pid]).stderr(std::process::Stdio::null()).status().map(|status| status.success()).unwrap_or(false)
}

// ───────────────────────── 고르기 ─────────────────────────

#[tokio::test]
async fn 규칙_파일이_없으면_서버_기본으로_만들고_첫_요청을_넘긴_뒤_201로_답한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (20_000, 20), None).await;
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
    let response = send(&engine, "POST", "/api/sessions", Some(RULES)).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    assert!(begun.load(Ordering::SeqCst), "실행이 시작되기 전에 답했다");
    hook.await.unwrap();
    let body = json_of(&response);
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["session", "routing", "terminal"]);
    assert_eq!(body["session"]["id"], ID);
    assert_eq!(body["session"]["backend"], "claude-code");
    assert_eq!(body["terminal"], json!({ "opened": true, "pasted": true }));
    // routing은 Node `chooseBackend`의 모양·키 순서 그대로다
    assert_eq!(
        serde_json::to_string(&body["routing"]).unwrap(),
        r#"{"backend":"claude-code","rule":"default","matched":"맞는 규칙 없음","kind":{"complexity":"simple","risk":"normal"},"skipped":[]}"#
    );
    assert_eq!(world.launches().len(), 1);
    assert_eq!(world.launches()[0].last().map(String::as_str), Some("hello.txt를 고쳐 주세요"));
    // 로그인 확인은 고르기에서 한 번 + 만들기 단계에서 한 번(직접 고르기와 같다)
    assert_eq!(world.auth_pids().len(), 2, "{:?}", world.auth_pids());
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 규칙이_고른_모델_조건_글_건너뛴_후보를_routing에_싣는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // gemini는 허용하지만 실험 기능이 꺼져 터미널로 띄울 수 없다: 확인하지 않고 건너뛴다
    world.write_rules(
        json!({ "rules": [
            { "when": { "keywords": ["db"] }, "backend": "claude-code", "model": "haiku" },
            { "when": { "intent": "build" }, "backend": "gemini" },
            { "when": { "keywords": ["HELLO"] }, "backend": "claude-code", "model": "  opus " }
        ] })
        .to_string()
        .as_bytes(),
    );
    let engine = start(&world, &[("JANGSEUNG_BACKENDS", "gemini")], &[ID], (150, 20), None).await;
    let response = send(&engine, "POST", "/api/sessions", Some(RULES)).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    let body = json_of(&response);
    assert_eq!(
        serde_json::to_string(&body["routing"]).unwrap(),
        r#"{"backend":"claude-code","model":"opus","rule":2,"matched":"\"HELLO\" 포함","kind":{"complexity":"simple","risk":"normal"},"skipped":[{"rule":1,"backend":"gemini","reason":"Gemini 세션 터미널은 실험 기능이라 JANGSEUNG_EXPERIMENTAL=1이 필요합니다"}]}"#
    );
    // 고른 규칙의 모델로 세션을 만든다(`newSessionModel(projectId, backend, routing.model)`)
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(ID)).unwrap()).unwrap();
    assert_eq!(stored["snapshot"]["modelId"], "opus", "{stored}");
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 모두_쓸_수_없으면_까닭을_모아_409이고_같은_cli는_한_번만_확인하며_아무것도_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    std::fs::write(world.root.join("claude-logged-out"), "").unwrap();
    world.write_rules(json!({ "rules": [{ "backend": "claude-code", "model": "opus" }], "fallback": { "backend": "claude-code" } }).to_string().as_bytes());
    let engine = start(&world, &[], &[ID], (150, 20), None).await;
    let response = send(&engine, "POST", "/api/sessions", Some(RULES)).await;
    assert_eq!(response.status(), 409, "{}", text_of(&response));
    let reason = "로컬 Claude Code를 쓸 수 없습니다: Claude Code에 로그인돼 있지 않습니다. 터미널에서 `claude`를 실행해 /login으로 로그인하세요.";
    assert_eq!(json_of(&response)["error"], format!("규칙에 맞는 AI를 쓸 수 없어 요청을 보내지 않았습니다. claude-code: {reason} / claude-code: {reason}"));
    assert_eq!(world.auth_pids().len(), 1, "같은 CLI·같은 계정을 두 번 확인했다");
    assert_nothing_made(&world, &engine);
}

/// 규칙 파일을 쓸 수 없을 때의 거절 글(Node `rulesRefusal`과 같다, #1866)
fn refusal(detail: &str) -> String {
    format!("저장한 규칙을 쓸 수 없어 요청을 보내지 않았습니다. {detail}. 규칙을 고쳐 저장한 뒤 다시 보내세요")
}

#[tokio::test]
async fn 규칙_파일을_쓸_수_없으면_아무것도_만들거나_띄우기_전에_409이고_직접_고르기는_그대로_만든다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.write_rules(b"{\"rules\":[");
    let engine = start(&world, &[], &["d0000001"], (150, 20), None).await;
    let refused = |response: &RawResponse, detail: &str, what: &str| {
        assert_eq!(response.status(), 409, "{what}: {}", text_of(response));
        assert_eq!(json_of(response), json!({ "error": refusal(detail) }), "{what}");
        assert!(!text_of(response).contains(world.root.to_str().unwrap()), "{what}: 응답에 서버 경로가 있다");
    };
    refused(&send(&engine, "POST", "/api/sessions", Some(RULES)).await, "규칙 파일이 JSON이 아닙니다", "깨진 JSON");
    // 이 엔진이 만들지 않는 내 폴더 방식(501)보다 앞이다: Node도 고르기에서 거절한다
    let local = send(&engine, "POST", "/api/sessions", Some(&rules_body("hello.txt를 고쳐 주세요", r#""workspace":"local""#))).await;
    refused(&local, "규칙 파일이 JSON이 아닙니다", "내 폴더 방식");
    world.write_rules(json!({ "rules": [{ "backend": "claude-code" }, { "when": { "risk": "low" }, "backend": "claude-code" }] }).to_string().as_bytes());
    refused(&send(&engine, "POST", "/api/sessions", Some(RULES)).await, "규칙 2: risk는 high나 normal이어야 합니다", "형식 틀림");
    world.write_rules(json!({ "rules": [{ "backend": "claude-code" }], "fallback": { "backend": "gemini" } }).to_string().as_bytes());
    refused(&send(&engine, "POST", "/api/sessions", Some(RULES)).await, "기본값: 이 스튜디오가 허용하지 않는 백엔드입니다: gemini", "허용 목록 밖");
    world.write_rules(json!({ "rules": [{ "backend": "<비밀 메모>" }] }).to_string().as_bytes());
    refused(&send(&engine, "POST", "/api/sessions", Some(RULES)).await, "규칙 1: 이 스튜디오가 허용하지 않는 백엔드입니다(알 수 없는 백엔드 이름)", "모르는 이름");
    std::fs::remove_file(world.rules_file()).unwrap();
    std::fs::create_dir(world.rules_file()).unwrap();
    refused(&send(&engine, "POST", "/api/sessions", Some(RULES)).await, "규칙 파일을 읽지 못했습니다", "읽지 못하는 자리(폴더)");
    assert!(world.auth_pids().is_empty(), "거절할 요청인데 로그인 확인을 띄웠다");
    assert_nothing_made(&world, &engine);
    // 규칙을 쓰지 않는 만들기(직접 고르기)는 규칙 파일과 상관없이 만든다
    let direct = send(&engine, "POST", "/api/sessions", Some(r#"{"projectId":"demo","route":"direct","backend":"claude-code","terminal":true,"request":"hello.txt를 고쳐 주세요"}"#)).await;
    assert_eq!(direct.status(), 201, "{}", text_of(&direct));
    assert_eq!(json_of(&direct)["routing"]["rule"], "direct");
    stop(&world, &engine, "d0000001").await;
}

#[tokio::test]
async fn 고친_규칙_파일은_서버를_다시_띄우지_않아도_다시_읽어_만든다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.write_rules(b"{");
    let engine = start(&world, &[], &[ID], (150, 20), None).await;
    assert_eq!(send(&engine, "POST", "/api/sessions", Some(RULES)).await.status(), 409);
    world.write_rules(json!({ "fallback": { "backend": "claude-code", "model": "opus" } }).to_string().as_bytes());
    let response = send(&engine, "POST", "/api/sessions", Some(RULES)).await;
    assert_eq!(response.status(), 201, "{}", text_of(&response));
    let made = json_of(&response);
    assert_eq!(made["routing"]["model"], "opus", "{made}");
    assert_eq!(made["routing"]["matched"], "기본값");
    stop(&world, &engine, ID).await;
}

#[tokio::test]
async fn 읽은_규칙은_파일이_바뀌면_다시_읽고_501로_닫은_요청도_규칙_파일을_읽는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.write_rules(json!({ "fallback": { "backend": "claude-code", "model": "opus" } }).to_string().as_bytes());
    let engine = start(&world, &[], &[ID], (150, 20), None).await;
    // 내 폴더 방식은 이 엔진이 만들지 않는다(501). 그래도 Node처럼 그 자리까지 와서 규칙 파일을 읽는다
    let local = send(&engine, "POST", "/api/sessions", Some(&rules_body("hello.txt를 고쳐 주세요", r#""workspace":"local""#))).await;
    assert_eq!(local.status(), 501, "{}", text_of(&local));
    assert_nothing_made(&world, &engine);
    assert!(world.auth_pids().is_empty(), "501로 닫을 요청인데 로그인 확인을 띄웠다");
    world.write_rules(json!({ "fallback": { "backend": "claude-code", "model": "sonnet" } }).to_string().as_bytes());
    let made = json_of(&send(&engine, "POST", "/api/sessions", Some(RULES)).await);
    assert_eq!(made["routing"]["model"], "sonnet", "{made}");
    assert_eq!(made["routing"]["matched"], "기본값");
    stop(&world, &engine, ID).await;
}

// ───────────────────────── 모르면 501 ─────────────────────────

#[tokio::test]
async fn 이_엔진이_로그인을_확인하지_못하는_후보에_닿으면_아무것도_만들거나_띄우기_전에_501이다() {
    let _serial = SERIAL.lock().await;
    for (name, rules, backends) in [
        ("다른 CLI(codex)", json!({ "rules": [{ "backend": "codex" }] }), "codex"),
        ("계정을 고른 claude-code", json!({ "rules": [{ "backend": "claude-code", "accountId": "work" }] }), ""),
        // API 모드는 Node가 로그인을 확인하지 않고 고른다: 이 엔진이 만들지 않는 AI라 501
        ("API 모드 기본값", json!({ "fallback": { "backend": "api" } }), "api"),
    ] {
        let world = World::new();
        world.write_rules(rules.to_string().as_bytes());
        let engine = start(&world, &[("JANGSEUNG_BACKENDS", backends)], &[ID], (150, 20), None).await;
        let response = send(&engine, "POST", "/api/sessions", Some(RULES)).await;
        assert_eq!(response.status(), 501, "{name}: {}", text_of(&response));
        assert!(world.auth_pids().is_empty(), "{name}: 로그인 확인을 띄웠다");
        assert_nothing_made(&world, &engine);
    }
}

#[tokio::test]
async fn 로그인_전인_claude_code를_건너뛴_뒤_확인하지_못하는_후보에_닿아도_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    std::fs::write(world.root.join("claude-logged-out"), "").unwrap();
    world.write_rules(json!({ "rules": [{ "backend": "claude-code" }], "fallback": { "backend": "codex" } }).to_string().as_bytes());
    let engine = start(&world, &[("JANGSEUNG_BACKENDS", "codex")], &[ID], (150, 20), None).await;
    let response = send(&engine, "POST", "/api/sessions", Some(RULES)).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert_eq!(world.auth_pids().len(), 1);
    assert_nothing_made(&world, &engine);
}

#[tokio::test]
async fn 규칙_파일을_같게_읽는다고_확신할_수_없으면_501이고_파일이_바뀌면_다시_읽으며_자리를_모르면_계속_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 잘못된 UTF-8: Node와 이 엔진이 바꾼 글자의 수가 갈릴 수 있다
    world.write_rules(b"{\"fallback\":{\"backend\":\"claude-code\",\"model\":\"op\xffus\"}}");
    let engine = start(&world, &[], &[ID], (150, 20), None).await;
    let response = send(&engine, "POST", "/api/sessions", Some(RULES)).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert!(!text_of(&response).contains(world.root.to_str().unwrap()), "응답에 서버 경로가 있다");
    assert_nothing_made(&world, &engine);
    // 그대로면 다시 읽지 않고 계속 501이다
    assert_eq!(send(&engine, "POST", "/api/sessions", Some(RULES)).await.status(), 501);
    // 고치면 Node도 다시 읽으므로 이 엔진도 다시 읽는다
    world.write_rules(json!({ "fallback": { "backend": "claude-code" } }).to_string().as_bytes());
    let fixed = send(&engine, "POST", "/api/sessions", Some(RULES)).await;
    assert_eq!(fixed.status(), 201, "{}", text_of(&fixed));
    stop(&world, &engine, ID).await;
    // 상대 경로의 규칙 파일 자리: 읽을 자리를 모르므로 서버가 살아 있는 동안 계속 501
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_BACKEND_RULES_FILE", "rules.json")], &[ID], (150, 20), None).await;
    assert_eq!(send(&engine, "POST", "/api/sessions", Some(RULES)).await.status(), 501);
    assert_eq!(send(&engine, "POST", "/api/sessions", Some(RULES)).await.status(), 501);
    assert_nothing_made(&world, &engine);
}

#[tokio::test]
async fn 키워드를_ascii_밖의_대소문자_글자와_견주면_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.write_rules(json!({ "rules": [{ "when": { "keywords": ["café"] }, "backend": "claude-code", "model": "opus" }] }).to_string().as_bytes());
    let engine = start(&world, &[], &[ID], (150, 20), None).await;
    let response = send(&engine, "POST", "/api/sessions", Some(&rules_body("CAFÉ 화면을 고쳐 주세요", ""))).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert_nothing_made(&world, &engine);
}

#[tokio::test]
async fn 요구사항_id나_열_수_없는_터미널은_로그인_확인_전에_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20), None).await;
    for body in [rules_body("R4.1을 구현해 주세요", ""), rules_body("R\u{200b}4.1 구현해 줘", "")] {
        let response = send(&engine, "POST", "/api/sessions", Some(&body)).await;
        assert_eq!(response.status(), 501, "{body}: {}", text_of(&response));
    }
    assert!(world.auth_pids().is_empty());
    assert_nothing_made(&world, &engine);
    // node가 없다
    let world = World::new();
    std::fs::remove_file(world.bin.join("node")).unwrap();
    let engine = start(&world, &[], &[ID], (150, 20), None).await;
    assert_eq!(send(&engine, "POST", "/api/sessions", Some(RULES)).await.status(), 501);
    assert!(world.auth_pids().is_empty());
    assert_nothing_made(&world, &engine);
}

// ───────────────────────── 버려짐·패닉·종료 신호 ─────────────────────────

#[tokio::test]
async fn 로그인_확인_중에_요청이_끊기면_확인_프로세스를_끝내고_빈_폴더를_지우며_아무것도_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    std::fs::write(world.root.join("claude-auth-sleep"), "").unwrap();
    let engine = start(&world, &[], &[ID], (150, 20), None).await;
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    let head = format!("POST /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{RULES}", engine.token, RULES.len());
    stream.write_all(head.as_bytes()).await.unwrap();
    wait_until("로그인 확인이 뜸", || world.auth_pids().len() == 1).await;
    let pid = world.auth_pids()[0].clone();
    assert!(alive(&pid));
    drop(stream);
    // 핸들러가 버려지면 확인 프로세스가 끝나고(kill_on_drop) 빈 폴더가 지워진다
    wait_until("로그인 확인 프로세스가 끝남", || !alive(&pid)).await;
    wait_until("빈 폴더가 지워짐", || world.tmp_entries().iter().all(|name| !name.starts_with("jangseung-auth-"))).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_nothing_made(&world, &engine);
    assert_eq!(world.auth_pids().len(), 1, "끊긴 뒤에 다시 확인했다");
}

#[tokio::test]
async fn 만들기_단계가_패닉하면_직접_고르기와_같게_만든_것을_모두_되돌린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20), Some("remember_git")).await;
    let response = send(&engine, "POST", "/api/sessions", Some(RULES)).await;
    assert_eq!(response.status(), 501, "{}", text_of(&response));
    assert!(json_of(&response)["error"].as_str().unwrap().contains("만든 것은 모두 되돌렸습니다"), "{}", text_of(&response));
    assert_nothing_made(&world, &engine);
    assert!(world.docker_calls().contains(" down "), "{}", world.docker_calls());
}

#[tokio::test]
async fn 종료_신호에는_규칙으로_만든_세션도_compose_down과_터미널을_닫는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[], &[ID], (150, 20), None).await;
    assert_eq!(send(&engine, "POST", "/api/sessions", Some(RULES)).await.status(), 201);
    wait_until("CLI가 뜸", || world.launches().len() == 1).await;
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(ID)).unwrap()).unwrap();
    let sandbox = stored["sandbox"]["id"].as_str().unwrap().to_owned();
    std::fs::write(world.bin.join("sandbox.id"), &sandbox).unwrap();
    wait_until("CLI pid", || world.term_pids().len() == 1).await;
    let cli = world.term_pids()[0].clone();
    assert!(alive(&cli));
    // 서버의 종료 순서(`main.rs`): 정리 명령을 띄우고(PTY를 닫는다) → 관문을 닫는다
    engine.app.shutdown();
    wait_until("종료 정리의 compose down", || world.docker_calls().lines().any(|line| line.starts_with(&format!("compose --project-name {sandbox} down")))).await;
    wait_until("터미널의 CLI가 끝남", || !alive(&cli)).await;
    engine.app.close_gateways().await;
    assert!(engine.app.gateways().is_empty(), "관문이 남았다");
}
