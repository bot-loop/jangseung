//! 로컬 토큰 파일을 가리키는 도구 호출을 관문이 막는가(#1850). 사례표(`vectors/local-token-guard-cases.json`)는 Node 시험(`terminal-gateway-local-token.test.ts`)과 같은 파일이고,
//! 두 엔진은 같은 판정 함수(`jangseung_guard::local_token_guard`)를 부른다. 여기서는 Rust 관문의 `dispatch`에 같은 사례를 보낸다.
//!
//! 임시 HOME만 쓴다(진짜 `~/.cache/jangseung`을 읽거나 쓰지 않는다). 진짜 docker·claude·모델·GitHub·3000번 포트를 쓰지 않는다.
#![allow(non_snake_case)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use jangseung_guard::local_token_guard::{LocalTokenTargets, GATEWAY_DIR_DENY, LOCAL_TOKEN_DENY};
use jangseung_server::auth::Env;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_gateway::{dispatch, local_token_targets_for, GatewayHandlers, HookInput, PreToolOutcome, HOOK_ROUTES, UNREADABLE_READ_DENY};
use serde_json::{Map, Value};

const CASES: &str = include_str!("vectors/local-token-guard-cases.json");

struct Handlers {
    targets: LocalTokenTargets,
    seen: Mutex<Vec<String>>,
}

impl GatewayHandlers for Handlers {
    fn pre_tool<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<PreToolOutcome, String>> {
        let tool = input.prop("tool_name").and_then(|value| value.as_str()).unwrap_or("").to_owned();
        self.seen.lock().unwrap().push(tool);
        Box::pin(async { Ok(PreToolOutcome::default()) })
    }
    fn local_token_targets(&self) -> LocalTokenTargets {
        self.targets.clone()
    }
}

struct World {
    _dir: tempfile::TempDir,
    root: String,
    home: String,
    work: String,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let home = format!("{root}/home");
    let work = format!("{root}/work");
    for name in ["jangseung", "b-studio"] {
        std::fs::create_dir_all(format!("{home}/.cache/{name}/launch")).unwrap();
        std::fs::write(format!("{home}/.cache/{name}/launch/local-token"), "secret\n").unwrap();
    }
    std::fs::create_dir_all(format!("{root}/elsewhere")).unwrap();
    std::fs::write(format!("{root}/elsewhere/custom-secret"), "secret\n").unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(format!("{work}/a.txt"), "a\n").unwrap();
    std::fs::write(format!("{work}/local-token.ts"), "export {};\n").unwrap();
    std::os::unix::fs::symlink(format!("{home}/.cache/jangseung/launch/local-token"), format!("{work}/tok-link")).unwrap();
    std::os::unix::fs::symlink(format!("{home}/.cache/jangseung/launch"), format!("{work}/launch-link")).unwrap();
    std::os::unix::fs::symlink(format!("{home}/.cache"), format!("{work}/cache-link")).unwrap();
    assert!(Path::new(&format!("{work}/tok-link")).exists());
    // 관문 폴더(#1887): 가짜 토큰만 쓴다
    let gateway = format!("{home}/.cache/jangseung/agent-gateway/sb-1");
    std::fs::create_dir_all(format!("{gateway}/bin")).unwrap();
    for name in ["b-studio-gateway.json", "settings.json", "b-studio-hook.mjs"] {
        std::fs::write(format!("{gateway}/{name}"), "{\"token\":\"fake\"}\n").unwrap();
    }
    for dir in [format!("{home}/.cache/b-studio/agent-gateway/sb-2"), format!("{root}/gw-custom/sb-3")] {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(format!("{dir}/b-studio-gateway.json"), "{\"token\":\"fake\"}\n").unwrap();
    }
    std::os::unix::fs::symlink(&gateway, format!("{work}/gw-link")).unwrap();
    std::os::unix::fs::symlink(format!("{gateway}/b-studio-gateway.json"), format!("{work}/addr-link")).unwrap();
    World { _dir: dir, root, home, work }
}

fn fill(value: &Value, world: &World) -> Value {
    match value {
        Value::String(text) => Value::String(text.replace("{ROOT}", &world.root).replace("{HOME}", &world.home).replace("{WORK}", &world.work)),
        Value::Array(items) => Value::Array(items.iter().map(|item| fill(item, world)).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(key, item)| (key.clone(), fill(item, world))).collect()),
        other => other.clone(),
    }
}

fn route(name: &str) -> usize {
    HOOK_ROUTES.iter().position(|route| *route == name).unwrap_or_else(|| panic!("{name} 라우트가 없다"))
}

fn denied(body: &[u8]) -> Option<String> {
    // 훅 스크립트가 아무것도 내지 않으면(허용) 막지 않은 것이다
    let Ok(answer) = serde_json::from_slice::<Value>(body) else { return None };
    let output = answer.get("hookSpecificOutput")?;
    (output["permissionDecision"] == "deny").then(|| output["permissionDecisionReason"].as_str().unwrap().to_owned())
}

fn handlers_for(world: &World, env: &Value) -> Arc<Handlers> {
    let mut pairs = vec![("HOME".to_owned(), world.home.clone())];
    if let Some(map) = env.as_object() {
        for (key, value) in map {
            pairs.push((key.clone(), fill(value, world).as_str().unwrap().to_owned()));
        }
    }
    Arc::new(Handlers { targets: local_token_targets_for(&Env::from_pairs(pairs)), seen: Mutex::default() })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 사례표의_도구_호출을_Node와_같게_막고_연다() {
    let world = world();
    let table: Value = serde_json::from_str(CASES).unwrap();
    let cases = table["cases"].as_array().unwrap();
    assert!(cases.len() > 40);
    let mut failures = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let path = case["route"].as_str().unwrap();
        let handlers = handlers_for(&world, &case["env"]);
        let dyn_handlers: Arc<dyn GatewayHandlers> = handlers.clone();
        let mut input = Map::new();
        input.insert("session_id".into(), "s1".into());
        input.insert("hook_event_name".into(), "PreToolUse".into());
        input.insert("tool_name".into(), case["tool"].clone());
        input.insert("tool_input".into(), fill(&case["input"], &world));
        match case.get("cwd") {
            Some(Value::Null) => {}
            Some(cwd) => {
                input.insert("cwd".into(), fill(cwd, &world));
            }
            None => {
                input.insert("cwd".into(), Value::String(world.work.clone()));
            }
        }
        let response = dispatch(&dyn_handlers, route(path), Value::Object(input).to_string().as_bytes()).await;
        assert_eq!(response.status, 200, "{name}");
        let reason = denied(&response.body);
        let seen = handlers.seen.lock().unwrap().clone();
        let want = if case["reason"] == "gateway" { GATEWAY_DIR_DENY } else { LOCAL_TOKEN_DENY };
        let ok = match case["expect"].as_str().unwrap() {
            "deny" => reason.as_deref() == Some(want) && seen.is_empty(),
            _ => reason.is_none() && (path != "/pre-tool" || seen == vec![case["tool"].as_str().unwrap().to_owned()]),
        };
        if !ok {
            failures.push(format!("{path} {name}: 기대 {} / 답 {:?} / 처리기 {seen:?}", case["expect"], reason));
        }
    }
    assert!(failures.is_empty(), "{}개 사례가 어긋났다:\n{}", failures.len(), failures.join("\n"));
}

#[tokio::test]
async fn 읽지_못한_본문의_읽기_도구는_막는다() {
    let world = world();
    let handlers: Arc<dyn GatewayHandlers> = handlers_for(&world, &Value::Null);
    for body in ["", "[1]", "{bad", "null"] {
        let response = dispatch(&handlers, route("/read-guard"), body.as_bytes()).await;
        assert_eq!(response.status, 200, "{body:?}");
        assert_eq!(denied(&response.body).as_deref(), Some(UNREADABLE_READ_DENY), "{body:?}");
    }
    // 막는 글에 내부 문서 번호를 싣지 않는다
    assert!(!LOCAL_TOKEN_DENY.contains("ADR-") && !UNREADABLE_READ_DENY.contains("ADR-"));
}

// ───────────────────────── 끝단: 진짜 훅 스크립트 ─────────────────────────

/// 관문 폴더에 쓰는 훅 스크립트 본문(Rust 쪽 원본. TS 템플릿과 바이트가 같은지는 TS 시험이 본다)
const HOOK_SCRIPT: &str = include_str!("../../jangseung-session/src/terminal/b-studio-hook.mjs");

async fn run_hook(dir: &Path, event: &str, input: &str) -> (Option<i32>, String) {
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new("node")
        .arg(dir.join("b-studio-hook.mjs"))
        .arg(event)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("node를 띄우지 못했습니다(PATH에 node가 있어야 합니다)");
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).await.unwrap();
    drop(stdin);
    let output = tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output()).await.expect("훅 스크립트가 끝나지 않았다").unwrap();
    (output.status.code(), String::from_utf8_lossy(&output.stdout).into_owned())
}

/// CLI가 하는 것처럼 진짜 훅 스크립트(`node b-studio-hook.mjs read-guard`)에 입력을 넣어 관문까지 왕복한다. 관문을 닫으면 닿지 못한 것이라 막는다
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 진짜_훅_스크립트로_읽기_도구를_막고_관문에_닿지_못하면_막는다() {
    use jangseung_server::engine::terminal_gateway::{start_terminal_gateway, HOST_GATEWAY_HOST};
    let world = world();
    let handlers: Arc<dyn GatewayHandlers> = handlers_for(&world, &Value::Null);
    let gateway = start_terminal_gateway(handlers, HOST_GATEWAY_HOST).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("b-studio-hook.mjs"), HOOK_SCRIPT).unwrap();
    std::fs::write(dir.path().join("b-studio-gateway.json"), format!("{}\n", serde_json::json!({"url": gateway.address.hook_url, "token": gateway.address.hook_token}))).unwrap();
    let read = |file: &str| serde_json::json!({"tool_name": "Read", "tool_input": {"file_path": file}, "cwd": world.work}).to_string();

    let (code, out) = run_hook(dir.path(), "read-guard", &read("~/.cache/jangseung/launch/local-token")).await;
    assert_eq!(code, Some(0));
    assert_eq!(denied(out.as_bytes()).as_deref(), Some(LOCAL_TOKEN_DENY), "{out}");
    let (_, out) = run_hook(dir.path(), "read-guard", &read(&format!("{}/tok-link", world.work))).await;
    assert_eq!(denied(out.as_bytes()).as_deref(), Some(LOCAL_TOKEN_DENY), "{out}");
    let started = std::time::Instant::now();
    let (code, out) = run_hook(dir.path(), "read-guard", &read(&format!("{}/a.txt", world.work))).await;
    eprintln!("[측정] 허용되는 Read 한 번의 read-guard 훅 왕복(node 띄우기 포함): {} ms", started.elapsed().as_millis());
    assert_eq!((code, out.as_str()), (Some(0), "{}"));

    // 관문을 닫으면 닿지 못한다: 확인하지 못한 읽기는 막는다
    gateway.close().await;
    let (code, out) = run_hook(dir.path(), "read-guard", &read(&format!("{}/a.txt", world.work))).await;
    assert_eq!(code, Some(0));
    let reason = denied(out.as_bytes()).unwrap_or_else(|| panic!("닿지 못했는데 막지 않았다: {out}"));
    assert!(reason.contains("관문에 닿지 못해") && reason.contains("읽기 도구를 막았습니다"), "{reason}");
}
