//! 세션 터미널 관문 시험(ADR-275, #1594). 훅 서버·도구 서버를 세션마다 띄우고 닫는 모듈(`engine::terminal_gateway`)을 진짜 127.0.0.1 서버로 본다. **어디에도 잇지 않았다.**
//!
//! - 벡터 차등: 진짜 TS(`terminalHookRoutes`)가 처리기 묶음 × 라우트 × 본문 종류마다 낸 답(글자까지)·던진 오류의 글(`vectors/terminal-gateway-vectors.json`,
//!   생성기 `vectors/gen-terminal-gateway-vectors.ts`)과 Rust 훅 서버가 HTTP로 낸 답을 견준다.
//! - 막는 쪽(fail-closed): 처리기가 없거나 던지거나 패닉하거나 늦을 때 허용이 되지 않는지, 읽지 못한 본문, 라우트 이름 비교, Host·토큰, 닫은 뒤의 옛 주소·토큰.
//! - 수명: 세션마다 하나(동시 호출), 시작 실패 때 자리 비우기·되돌리기, 닫기, 서버 종료 때 모두 닫기.
//! - 통합: TS의 `AGENT_HOOK_SCRIPT` 본문(`vectors/terminal-gateway-hook.mjs`, 생성기가 같은 상수를 써 둔 것)을 임시 폴더에 `b-studio-hook.mjs`로 쓰고 `node`로 띄워 `ping` 왕복과 막는 답을 본다.
//!
//! 진짜 docker·claude·모델·GitHub·3000번 포트를 쓰지 않는다. 포트는 0번으로 받은 127.0.0.1의 임시 포트, 폴더는 임시 폴더다.
#![allow(non_snake_case)]
mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_gateway::{
    start_terminal_gateway, start_terminal_gateway_with, GatewayAddress, GatewayHandlers, HookInput, NoHandlers, PreToolOutcome, PromptOutcome, SessionGateways, StopOutcome, TerminalGateway, AGENT_GATEWAY_HOST, FAILED_PRE_TOOL_DENY,
    FAILED_PROMPT_BLOCK, HOOK_ROUTES, HOST_GATEWAY_HOST, NO_HANDLER, UNREADABLE_PRE_TOOL_DENY, UNREADABLE_PROMPT_BLOCK, UNREADABLE_READ_DENY,
};
use common::{raw_request, RawResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Notify;

const VECTORS: &str = include_str!("vectors/terminal-gateway-vectors.json");
const HOOK_SCRIPT: &str = include_str!("vectors/terminal-gateway-hook.mjs");

/// 시험이 멈추면(변이로 기다림이 끝나지 않을 때) 프로세스째 실패시킨다. 한 시험 파일은 보통 1초 안에 끝난다
fn watchdog() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(90));
            eprintln!("관문 시험이 90초 안에 끝나지 않았다(멈췄다)");
            std::process::exit(101);
        });
    });
}

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

// ───────────────────────── 요청 도우미 ─────────────────────────

fn port_of(url: &str) -> u16 {
    url.rsplit(':').next().unwrap().split('/').next().unwrap().parse().unwrap()
}

/// 라우트 하나에 요청을 보낸다. `token`이 `None`이면 Authorization 머리를 빼고, `host`는 Host 머리다
async fn post_with(port: u16, path: &str, token: Option<&str>, host: &str, body: &str) -> RawResponse {
    let auth = token.map(|token| format!("Authorization: Bearer {token}\r\n")).unwrap_or_default();
    let request = format!("POST {path} HTTP/1.1\r\nHost: {host}\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    raw_request(port, &request).await
}

async fn post(address: &GatewayAddress, path: &str, body: &str) -> RawResponse {
    post_with(port_of(&address.hook_url), path, Some(&address.hook_token), "127.0.0.1", body).await
}

fn text(response: &RawResponse) -> String {
    String::from_utf8(response.body.clone()).unwrap()
}

/// 연결이 거절되는가(서버가 닫혔다)
async fn refuses(port: u16) -> bool {
    matches!(tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(("127.0.0.1", port))).await, Ok(Err(_)))
}

fn handlers_of(handlers: impl GatewayHandlers + 'static) -> Arc<dyn GatewayHandlers> {
    Arc::new(handlers)
}

async fn started(handlers: Arc<dyn GatewayHandlers>) -> TerminalGateway {
    start_terminal_gateway(handlers, HOST_GATEWAY_HOST).await.unwrap()
}

// ───────────────────────── 벡터로 만든 처리기 ─────────────────────────

/// 벡터의 처리기 묶음을 그대로 따르는 처리기. `{ret}`이면 그 값, `{throw}`이면 오류
struct ConfigHandlers {
    config: Value,
    seen: Arc<Mutex<Vec<String>>>,
}

impl ConfigHandlers {
    fn pick(&self, key: &str) -> Result<Value, String> {
        let entry = &self.config[key];
        match entry.get("throw") {
            Some(message) => Err(message.as_str().unwrap().to_owned()),
            None => Ok(entry["ret"].clone()),
        }
    }
}

fn opt(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

impl GatewayHandlers for ConfigHandlers {
    fn note(&self) -> BoxFut<'_, Result<Option<String>, String>> {
        Box::pin(async move { self.pick("note").map(|value| opt(&value)) })
    }
    fn prompt<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PromptOutcome, String>> {
        Box::pin(async move { self.pick("prompt").map(|value| PromptOutcome { blocked: opt(&value["blocked"]), note: opt(&value["note"]) }) })
    }
    fn pre_tool<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PreToolOutcome, String>> {
        Box::pin(async move { self.pick("preTool").map(|value| PreToolOutcome { deny: opt(&value["deny"]), message: opt(&value["message"]) }) })
    }
    fn stop<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<StopOutcome, String>> {
        Box::pin(async move { self.pick("stop").map(|value| StopOutcome { feedback: opt(&value["feedback"]), message: opt(&value["message"]) }) })
    }
    fn session_end<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move { self.pick("sessionEnd").map(|_| ()) })
    }
    fn stop_failure<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move { self.pick("stopFailure").map(|_| ()) })
    }
    fn notification<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move { self.pick("notification").map(|_| ()) })
    }
    fn activity<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move { self.pick("activity").map(|_| ()) })
    }
    fn statusline<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move { self.pick("statusline").map(|_| ()) })
    }
    fn telemetry<'a>(&'a self, _body: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move { self.pick("telemetry").map(|_| ()) })
    }
    fn startup_check<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<Option<String>, String>> {
        Box::pin(async move { self.pick("startupCheck").map(|value| opt(&value)) })
    }
    fn conversation(&self, id: &str) {
        self.seen.lock().unwrap().push(id.to_owned());
    }
}

fn body_of(kind: &str) -> &'static str {
    match kind {
        "object" => "{}",
        "empty" => "",
        "not_object" => "[1]",
        "invalid" => "{bad",
        other => panic!("모르는 본문 종류 {other}"),
    }
}

/// TS가 낸 관찰(`{status:200,text}` / `{status:500,message}`)과 Rust 훅 서버의 응답이 같은가
fn assert_observed(context: &str, expect: &Value, response: &RawResponse) {
    match expect["status"].as_u64().unwrap() {
        200 => {
            assert_eq!(response.status(), 200, "{context}: 상태");
            assert_eq!(text(response), expect["text"].as_str().unwrap(), "{context}: 답의 글자");
        }
        500 => {
            assert_eq!(response.status(), 500, "{context}: 던진 처리는 5xx");
            let body: Value = serde_json::from_slice(&response.body).unwrap();
            assert_eq!(body["error"].as_str().unwrap(), expect["message"].as_str().unwrap(), "{context}: 오류 글");
        }
        other => panic!("모르는 상태 {other}"),
    }
}

// ───────────────────────── 벡터 차등 ─────────────────────────

#[test]
fn 상수와_라우트_이름이_TS와_같다() {
    let v = vectors();
    assert_eq!(FAILED_PROMPT_BLOCK, v["constants"]["FAILED_PROMPT_BLOCK"].as_str().unwrap());
    assert_eq!(FAILED_PRE_TOOL_DENY, v["constants"]["FAILED_PRE_TOOL_DENY"].as_str().unwrap());
    assert_eq!(UNREADABLE_PROMPT_BLOCK, v["constants"]["UNREADABLE_PROMPT_BLOCK"].as_str().unwrap());
    assert_eq!(UNREADABLE_PRE_TOOL_DENY, v["constants"]["UNREADABLE_PRE_TOOL_DENY"].as_str().unwrap());
    assert_eq!(UNREADABLE_READ_DENY, v["constants"]["UNREADABLE_READ_DENY"].as_str().unwrap());
    assert_eq!(NO_HANDLER, v["missingMessage"].as_str().unwrap(), "처리기가 없을 때의 글은 생성기가 흉내 낸 글과 같아야 한다");
    let names: Vec<&str> = v["routeNames"].as_array().unwrap().iter().map(|name| name.as_str().unwrap()).collect();
    assert_eq!(HOOK_ROUTES.to_vec(), names, "라우트 이름과 순서");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 처리기_묶음_x_라우트_x_본문_종류의_답이_TS와_글자까지_같다() {
    watchdog();
    let v = vectors();
    let mut compared = 0;
    for (name, config) in v["handlerSets"].as_object().unwrap() {
        let handlers: Arc<dyn GatewayHandlers> = if name == "missing" { handlers_of(NoHandlers) } else { handlers_of(ConfigHandlers { config: config.clone(), seen: Arc::default() }) };
        let gateway = started(handlers).await;
        for case in v["cases"].as_array().unwrap().iter().filter(|case| case["set"] == *name) {
            let route = case["route"].as_str().unwrap();
            let kind = case["kind"].as_str().unwrap();
            let response = post(&gateway.address, route, body_of(kind)).await;
            assert_observed(&format!("{name} {route} {kind}"), &case["expect"], &response);
            compared += 1;
        }
        gateway.close().await;
    }
    assert_eq!(compared, v["cases"].as_array().unwrap().len(), "벡터의 모든 사례를 견줬다");
    assert!(compared >= 300);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 대화_id는_TS와_같은_훅에서만_알리고_기록이_멈춰도_답은_그대로다() {
    watchdog();
    let v = vectors();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let gateway = started(handlers_of(ConfigHandlers { config: v["handlerSets"]["plain"].clone(), seen: seen.clone() })).await;
    for case in v["conversation"].as_array().unwrap() {
        let route = case["route"].as_str().unwrap();
        let before = seen.lock().unwrap().len();
        let response = post(&gateway.address, route, r#"{"session_id":"abc"}"#).await;
        assert_observed(route, &case["expect"], &response);
        assert_eq!(seen.lock().unwrap().len() - before, case["seenAfter"].as_u64().unwrap() as usize, "{route}: 대화 id를 알린 횟수");
    }
    assert!(seen.lock().unwrap().iter().all(|id| id == "abc"));
    gateway.close().await;

    // 기록이 패닉해도 답은 그대로다(TS는 기록이 던져도 답이 같다)
    struct PanickingConversation(ConfigHandlers);
    impl GatewayHandlers for PanickingConversation {
        fn stop<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<StopOutcome, String>> {
            self.0.stop(input)
        }
        fn conversation(&self, _id: &str) {
            panic!("저장 실패");
        }
    }
    let gateway = started(handlers_of(PanickingConversation(ConfigHandlers { config: v["handlerSets"]["blocking"].clone(), seen: Arc::default() }))).await;
    let response = post(&gateway.address, "/stop", r#"{"session_id":"a1"}"#).await;
    assert_observed("기록이 패닉", &v["conversationThrows"], &response);
    gateway.close().await;
}

// ───────────────────────── 막는 쪽: 처리기가 없거나 실패하면 허용이 되지 않는다 ─────────────────────────

const BLOCK_ANSWER: &str = r#"{"decision":"block","reason":"[jangseung] 요청을 시작하기 전의 확인(사용 한도 등)을 끝내지 못해 보내지 않았습니다. 스튜디오의 로그를 확인한 뒤 다시 보내 주세요."}"#;

fn deny_answer(reason: &str) -> String {
    json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason}}).to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 처리기가_없으면_요청_시작과_쓰기_직전은_막고_나머지는_5xx이고_핑만_답한다() {
    watchdog();
    let gateway = started(handlers_of(NoHandlers)).await;
    let prompt = post(&gateway.address, "/prompt", r#"{"prompt":"x"}"#).await;
    assert_eq!((prompt.status(), text(&prompt)), (200, BLOCK_ANSWER.to_owned()));
    let pre_tool = post(&gateway.address, "/pre-tool", r#"{"tool_name":"Write"}"#).await;
    assert_eq!((pre_tool.status(), text(&pre_tool)), (200, deny_answer(FAILED_PRE_TOOL_DENY)));
    for route in ["/session-start", "/stop", "/notification", "/session-end", "/stop-failure", "/v1/logs"] {
        let response = post(&gateway.address, route, "{}").await;
        assert_eq!(response.status(), 500, "{route}는 처리기가 없으면 5xx다");
        assert!(!text(&response).contains("decision") && !text(&response).contains("allow"), "{route}: 허용으로 읽힐 답이 없다");
    }
    // 시작 검사는 처리기가 없으면 거절이다(허용은 "확인했고 문제가 없다"뿐)
    let startup = post(&gateway.address, "/startup-check", "{}").await;
    assert_eq!((startup.status(), text(&startup)), (200, r#"{"refusal":"시작 파일을 검사할 수 없어 띄우지 않았습니다"}"#.to_owned()));
    // 핑은 처리기 없이 답한다(닿는지 확인하는 용도)
    let ping = post(&gateway.address, "/ping", "").await;
    assert_eq!((ping.status(), text(&ping)), (200, "{}".to_owned()));
    gateway.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 처리기가_패닉해도_요청_시작과_쓰기_직전은_막는_답이고_나머지는_5xx이다() {
    watchdog();
    struct Panics;
    impl GatewayHandlers for Panics {
        fn prompt<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PromptOutcome, String>> {
            panic!("요청 시작 처리가 패닉")
        }
        fn pre_tool<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PreToolOutcome, String>> {
            Box::pin(async { panic!("쓰기 직전 처리가 패닉") })
        }
        fn stop<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<StopOutcome, String>> {
            Box::pin(async { panic!("턴 끝 처리가 패닉") })
        }
    }
    let gateway = started(handlers_of(Panics)).await;
    let prompt = post(&gateway.address, "/prompt", r#"{"prompt":"x"}"#).await;
    assert_eq!((prompt.status(), text(&prompt)), (200, BLOCK_ANSWER.to_owned()), "future를 만들다 패닉해도 막는다");
    let pre_tool = post(&gateway.address, "/pre-tool", r#"{"tool_name":"Write"}"#).await;
    assert_eq!((pre_tool.status(), text(&pre_tool)), (200, deny_answer(FAILED_PRE_TOOL_DENY)), "future를 돌리다 패닉해도 막는다");
    let stop = post(&gateway.address, "/stop", "{}").await;
    assert_eq!(stop.status(), 500);
    assert!(!text(&stop).contains("패닉"), "패닉의 원문은 답에 싣지 않는다: {}", text(&stop));
    // 패닉한 뒤에도 같은 서버가 다음 요청에 답한다
    assert_eq!(post(&gateway.address, "/ping", "").await.status(), 200);
    gateway.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 처리기가_늦으면_답이_올_때까지_아무_답도_주지_않고_닫으면_허용_답_없이_끊긴다() {
    watchdog();
    struct Slow {
        entered: Arc<Notify>,
        release: Arc<Notify>,
    }
    impl GatewayHandlers for Slow {
        fn prompt<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PromptOutcome, String>> {
            Box::pin(async move {
                self.entered.notify_one();
                self.release.notified().await;
                Ok(PromptOutcome { blocked: Some("한도를 넘었습니다".to_owned()), note: None })
            })
        }
    }
    let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let gateway = started(handlers_of(Slow { entered: entered.clone(), release: release.clone() })).await;
    let port = port_of(&gateway.address.hook_url);
    let token = gateway.address.hook_token.clone();

    // 처리기가 아직 안 끝났으면 서버는 허용도 거절도 먼저 쓰지 않는다
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("POST /prompt HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}");
    stream.write_all(request.as_bytes()).await.unwrap();
    entered.notified().await;
    let mut chunk = [0u8; 256];
    assert!(tokio::time::timeout(Duration::from_millis(300), stream.read(&mut chunk)).await.is_err(), "처리기가 끝나기 전에는 아무것도 쓰지 않는다");
    release.notify_one();
    let response = common::read_response(&mut stream).await;
    assert_eq!(text(&response), json!({"decision": "block", "reason": "한도를 넘었습니다"}).to_string());

    // 늦는 요청이 걸린 채 닫으면 그 연결은 허용 답 없이 끊긴다
    let mut late = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    late.write_all(request.as_bytes()).await.unwrap();
    entered.notified().await;
    gateway.close().await;
    let mut bytes = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), late.read_to_end(&mut bytes)).await.expect("닫은 뒤 연결이 끊겨야 한다");
    assert!(bytes.is_empty(), "닫을 때 늦던 요청에 답이 쓰이지 않는다: {:?}", String::from_utf8_lossy(&bytes));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 읽지_못한_본문은_처리기를_부르기_전에_막는다() {
    watchdog();
    let calls = Arc::new(AtomicUsize::new(0));
    struct Counting(Arc<AtomicUsize>);
    impl GatewayHandlers for Counting {
        fn prompt<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PromptOutcome, String>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(PromptOutcome::default()) })
        }
        fn pre_tool<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PreToolOutcome, String>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(PreToolOutcome::default()) })
        }
        fn telemetry<'a>(&'a self, _body: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
    }
    let gateway = started(handlers_of(Counting(calls.clone()))).await;
    for body in ["", "[1]", "\"문자열\"", "null", "{bad", "{\"a\":"] {
        let prompt = post(&gateway.address, "/prompt", body).await;
        assert_eq!(text(&prompt), json!({"decision": "block", "reason": UNREADABLE_PROMPT_BLOCK}).to_string(), "본문 {body:?}");
        let pre_tool = post(&gateway.address, "/pre-tool", body).await;
        assert_eq!(text(&pre_tool), deny_answer(UNREADABLE_PRE_TOOL_DENY), "본문 {body:?}");
        let logs = post(&gateway.address, "/v1/logs", body).await;
        assert_eq!(logs.status(), 500, "읽지 못한 텔레메트리는 빈 내보내기로 세지 않는다 {body:?}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0, "읽지 못한 본문은 처리기에 닿지 않는다");

    // 읽힌 본문은 처리기에 간다
    assert_eq!(post(&gateway.address, "/prompt", r#"{"prompt":"x"}"#).await.status(), 200);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 상한(4MiB)을 넘는 본문은 읽기 전에 413이고 처리기에 닿지 않는다(허용 답이 아니다)
    let port = port_of(&gateway.address.hook_url);
    let big = format!("POST /prompt HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n", gateway.address.hook_token, 4 * 1024 * 1024 + 1);
    let response = raw_request(port, &big).await;
    assert_eq!(response.status(), 413);
    assert!(!text(&response).contains("decision"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    gateway.close().await;
}

// ───────────────────────── 막는 쪽: 라우트·Host·토큰 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 라우트_이름은_글자_그대로_견주고_모르는_꼴은_처리기에_닿지_않는다() {
    watchdog();
    let calls = Arc::new(AtomicUsize::new(0));
    struct Counting(Arc<AtomicUsize>);
    impl GatewayHandlers for Counting {
        fn prompt<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PromptOutcome, String>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(PromptOutcome::default()) })
        }
    }
    let gateway = started(handlers_of(Counting(calls.clone()))).await;
    let port = port_of(&gateway.address.hook_url);
    for path in ["/prompt/", "/Prompt", "/PROMPT", "/prompt?x=1", "/prompt#x", "//prompt", "/prompt%20", "/%70rompt", "/prompt/.", "/./prompt", "/unknown", "/", "/mcp"] {
        let response = post_with(port, path, Some(&gateway.address.hook_token), "127.0.0.1", "{}").await;
        assert_eq!(response.status(), 404, "{path}");
    }
    // 요청 대상이 경로 꼴이 아니면(`prompt`, `*`, 절대 주소) 응답 없이 끊긴다. 처리기에 닿지 않고 허용 답도 없다
    for target in ["prompt", "*", "http://127.0.0.1/prompt"] {
        let request = format!("POST {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}", gateway.address.hook_token);
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut bytes)).await.expect("끊겨야 한다");
        assert!(bytes.is_empty() || String::from_utf8_lossy(&bytes).contains("404"), "{target}: {:?}", String::from_utf8_lossy(&bytes));
    }
    // 메서드는 POST만이다
    let get = raw_request(port, &format!("GET /prompt HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n", gateway.address.hook_token)).await;
    assert_eq!(get.status(), 404);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // 정확한 이름은 닿는다
    assert_eq!(post_with(port, "/prompt", Some(&gateway.address.hook_token), "127.0.0.1", "{}").await.status(), 200);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    gateway.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 루프백_이름의_Host만_받고_컨테이너_이름은_컨테이너_방식에서만_받는다() {
    watchdog();
    let calls = Arc::new(AtomicUsize::new(0));
    struct Counting(Arc<AtomicUsize>);
    impl GatewayHandlers for Counting {
        fn session_end<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
    }
    let local = started(handlers_of(Counting(calls.clone()))).await;
    let port = port_of(&local.address.hook_url);
    let token = local.address.hook_token.clone();
    assert!(local.address.hook_url.starts_with("http://127.0.0.1:"), "{}", local.address.hook_url);
    assert!(local.address.mcp_url.starts_with("http://127.0.0.1:") && local.address.mcp_url.ends_with("/mcp"), "{}", local.address.mcp_url);
    for host in ["127.0.0.1", "localhost", "LOCALHOST:80", "[::1]:3000"] {
        assert_eq!(post_with(port, "/session-end", Some(&token), host, "{}").await.status(), 200, "{host}");
    }
    for host in [AGENT_GATEWAY_HOST, "evil.example", "localhost.evil.com", "127.0.0.1.evil.com", "evil.localhost", "", "0.0.0.0"] {
        let response = post_with(port, "/session-end", Some(&token), host, "{}").await;
        assert_eq!(response.status(), 403, "이 컴퓨터 방식은 {host:?}를 받지 않는다");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 4, "거절된 Host는 처리기에 닿지 않는다");
    local.close().await;

    // 컨테이너 방식은 host.docker.internal을 더 받는다(주소도 그 이름으로 낸다)
    let container = start_terminal_gateway(handlers_of(NoHandlers), AGENT_GATEWAY_HOST).await.unwrap();
    assert!(container.address.hook_url.starts_with(&format!("http://{AGENT_GATEWAY_HOST}:")));
    let port = port_of(&container.address.hook_url);
    assert_eq!(post_with(port, "/ping", Some(&container.address.hook_token), AGENT_GATEWAY_HOST, "").await.status(), 200);
    assert_eq!(post_with(port, "/ping", Some(&container.address.hook_token), "evil.example", "").await.status(), 403);
    container.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 관측_토큰은_관측_수신만_부르고_훅_라우트는_401이다() {
    // #1887: CLI 설정의 env(OTLP 머리글)에는 관측 토큰만 싣는다. 에이전트가 그 값을 읽어도 멈춤·요청 시작·쓰기 직전 훅을 부르지 못한다.
    // 라우트는 처리기에 넘기는 번호와 같은 함수로 고르므로 비슷한 꼴(끝 슬래시·대소문자·쿼리)로 비켜 가지 못한다
    watchdog();
    #[derive(Default)]
    struct Counts(Mutex<Vec<&'static str>>);
    impl GatewayHandlers for Counts {
        fn telemetry<'a>(&'a self, _body: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
            self.0.lock().unwrap().push("telemetry");
            Box::pin(async { Ok(()) })
        }
        fn stop<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<StopOutcome, String>> {
            self.0.lock().unwrap().push("stop");
            Box::pin(async { Ok(StopOutcome::default()) })
        }
        fn prompt<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PromptOutcome, String>> {
            self.0.lock().unwrap().push("prompt");
            Box::pin(async { Ok(PromptOutcome::default()) })
        }
        fn pre_tool<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PreToolOutcome, String>> {
            self.0.lock().unwrap().push("pre_tool");
            Box::pin(async { Ok(PreToolOutcome::default()) })
        }
    }
    let counts = Arc::new(Counts::default());
    let gateway = started(counts.clone()).await;
    let address = &gateway.address;
    assert_eq!(address.telemetry_token.len(), 48);
    assert!(address.telemetry_token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_ne!(address.telemetry_token, address.hook_token);
    assert_ne!(address.telemetry_token, address.mcp_token);
    let port = port_of(&address.hook_url);
    let logs = post_with(port, "/v1/logs", Some(&address.telemetry_token), "127.0.0.1", "{}").await;
    assert_eq!((logs.status(), text(&logs)), (200, "{}".to_owned()));
    for route in HOOK_ROUTES.iter().filter(|route| **route != "/v1/logs") {
        let response = post_with(port, route, Some(&address.telemetry_token), "127.0.0.1", r#"{"tool_name":"Write","prompt":"x"}"#).await;
        assert_eq!(response.status(), 401, "{route}");
    }
    for near in ["/v1/logs/", "/V1/logs", "/v1/logs?x=1", "/v1//logs", "/v1/logs#x", "/v1/./logs"] {
        assert_eq!(post_with(port, near, Some(&address.telemetry_token), "127.0.0.1", "{}").await.status(), 401, "{near}");
    }
    assert_eq!(counts.0.lock().unwrap().clone(), vec!["telemetry"], "관측 토큰으로는 관측 수신만 불렸다");
    // 훅 토큰은 그대로 모든 라우트를 부른다(훅 스크립트와 옛 경로)
    assert_eq!(post(address, "/v1/logs", "{}").await.status(), 200);
    assert_eq!(post(address, "/stop", "{}").await.status(), 200);
    // 다른 관문의 관측 토큰은 맞지 않는다
    let other = started(handlers_of(NoHandlers)).await;
    assert_eq!(post_with(port, "/v1/logs", Some(&other.address.telemetry_token), "127.0.0.1", "{}").await.status(), 401);
    other.close().await;
    gateway.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 토큰은_시작마다_새로_만들고_맞지_않으면_거절한다() {
    watchdog();
    let first = started(handlers_of(NoHandlers)).await;
    let second = started(handlers_of(NoHandlers)).await;
    for token in [&first.address.hook_token, &first.address.mcp_token, &second.address.hook_token, &second.address.mcp_token] {
        assert_eq!(token.len(), 48, "24바이트의 16진수");
        assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
    let mut all = vec![&first.address.hook_token, &first.address.mcp_token, &second.address.hook_token, &second.address.mcp_token];
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 4, "훅 서버와 도구 서버, 관문마다 토큰이 다르다");

    let port = port_of(&first.address.hook_url);
    for token in [None, Some(""), Some("x"), Some(second.address.hook_token.as_str()), Some(first.address.mcp_token.as_str()), Some(&first.address.hook_token[..47]), Some(&format!("{}0", first.address.hook_token) as &str)] {
        let response = post_with(port, "/ping", token, "127.0.0.1", "").await;
        assert_eq!(response.status(), 401, "{token:?}");
    }
    // 접두가 다르면 거절한다: Bearer의 대소문자, 토큰만 보낸 것
    for authorization in [format!("bearer {}", first.address.hook_token), first.address.hook_token.clone(), "Bearer ".to_owned()] {
        let request = format!("POST /ping HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: {authorization}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(raw_request(port, &request).await.status(), 401, "{authorization}");
    }
    assert_eq!(post_with(port, "/ping", Some(&first.address.hook_token), "127.0.0.1", "").await.status(), 200);
    first.close().await;
    second.close().await;
}

// ───────────────────────── 도구 서버 ─────────────────────────

/// 도구 서버에 JSON-RPC 한 건을 보내고 연결이 닫힐 때까지 읽는다(응답은 SSE 스트림이라 길이 머리가 없다). 상태 줄의 상태와 본문(청크 틀 포함)의 글을 돌려준다
async fn mcp(address: &GatewayAddress, token: &str, message: &Value) -> (u16, String) {
    let body = message.to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port_of(&address.mcp_url))).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut bytes)).await.expect("도구 서버가 응답을 끝내지 않았다").unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let status = text.split(' ').nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
    (status, text)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 도구_서버는_도구가_없고_모르는_도구는_거절한다() {
    watchdog();
    let gateway = started(handlers_of(NoHandlers)).await;
    let address = &gateway.address;
    // 토큰이 맞지 않으면 거절
    let denied = mcp(address, &address.hook_token, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    assert_eq!(denied.0, 401, "훅 서버의 토큰으로는 도구 서버에 들어가지 못한다");
    // 도구 목록은 비어 있다: 도구가 하나도 없으면 tools/list·tools/call 모두 없는 메서드다
    let list = mcp(address, &address.mcp_token, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    assert!(list.1.contains("Method not found"), "{}", list.1);
    let call = mcp(address, &address.mcp_token, &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "run_in_service", "arguments": {}}})).await;
    assert!(call.1.contains("Method not found") && !call.1.contains(r#""isError":false"#), "{}", call.1);
    let init = mcp(address, &address.mcp_token, &json!({"jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}})).await;
    assert!(init.1.contains(r#""name":"b-studio""#) && !init.1.contains(r#""tools""#), "{}", init.1);
    gateway.close().await;
}

// ───────────────────────── 수명 ─────────────────────────

fn counted_start(counter: Arc<AtomicUsize>, gate: Option<(Arc<Notify>, Arc<Notify>)>) -> impl FnOnce() -> BoxFut<'static, Result<TerminalGateway, String>> + Send + 'static {
    move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if let Some((started, release)) = gate {
                started.notify_one();
                release.notified().await;
            }
            start_terminal_gateway(handlers_of(NoHandlers), HOST_GATEWAY_HOST).await
        })
    }
}

fn never_started() -> impl FnOnce() -> BoxFut<'static, Result<TerminalGateway, String>> + Send + 'static {
    || Box::pin(async { Err("이 시작은 불리면 안 된다".to_owned()) })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 동시에_불러도_세션마다_하나만_띄우고_같은_주소를_받는다() {
    watchdog();
    let gateways = Arc::new(SessionGateways::new());
    let counter = Arc::new(AtomicUsize::new(0));
    let (started, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let first = tokio::spawn({
        let (gateways, counter, started, release) = (gateways.clone(), counter.clone(), started.clone(), release.clone());
        async move { gateways.ensure("s1", counted_start(counter, Some((started, release)))).await }
    });
    // 첫 시작이 도는 동안 나머지가 부른다: 시작은 다시 불리지 않는다
    started.notified().await;
    let others: Vec<_> = (0..6).map(|_| tokio::spawn({
        let gateways = gateways.clone();
        async move { gateways.ensure("s1", never_started()).await }
    })).collect();
    release.notify_one();
    let address = first.await.unwrap().unwrap();
    for other in others {
        assert_eq!(other.await.unwrap().unwrap(), address, "기다린 쪽도 같은 결과를 받는다");
    }
    assert_eq!(counter.load(Ordering::SeqCst), 1);
    // 이미 떠 있으면 다시 띄우지 않는다
    assert_eq!(gateways.ensure("s1", never_started()).await.unwrap(), address);
    // 다른 세션은 따로 띄운다(주소·토큰이 다르다)
    let other = gateways.ensure("s2", counted_start(counter.clone(), None)).await.unwrap();
    assert_ne!(other.hook_token, address.hook_token);
    assert_ne!(other.hook_url, address.hook_url);
    assert_eq!(counter.load(Ordering::SeqCst), 2);
    assert_eq!(gateways.close_all().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 시작이_실패하면_자리를_비워_다음에_다시_해_본다_기다리던_쪽은_같은_실패를_받는다() {
    watchdog();
    let gateways = Arc::new(SessionGateways::new());
    let (started, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let failing = tokio::spawn({
        let (gateways, started, release) = (gateways.clone(), started.clone(), release.clone());
        async move {
            gateways
                .ensure("s1", move || -> BoxFut<'static, Result<TerminalGateway, String>> {
                    Box::pin(async move {
                        started.notify_one();
                        release.notified().await;
                        Err("띄우지 못했습니다".to_owned())
                    })
                })
                .await
        }
    });
    started.notified().await;
    // 기다리는 쪽이 첫 시작에 붙은 뒤에만 풀어 준다. spawn하면 그 작업이 `ensure`에 닿기 전에 첫 시작이 실패해 자리가 비고,
    // 기다리는 쪽이 새로 시작해 버린다(#1603). `ensure`는 첫 poll에서 진행 중 항목을 잡으므로 여기서 한 번 poll한다
    let mut waiter = Box::pin({
        let gateways = gateways.clone();
        async move { gateways.ensure("s1", never_started()).await }
    });
    tokio::select! {
        biased;
        _ = &mut waiter => panic!("첫 시작이 끝나기 전에 기다리는 쪽이 끝났다"),
        _ = std::future::ready(()) => {}
    }
    release.notify_one();
    assert_eq!(failing.await.unwrap().unwrap_err(), "띄우지 못했습니다");
    assert_eq!(waiter.await.unwrap_err(), "띄우지 못했습니다");
    assert_eq!(gateways.len(), 0, "실패한 시작은 자리를 남기지 않는다");

    // 다음 부름은 새로 시작한다
    let counter = Arc::new(AtomicUsize::new(0));
    let address = gateways.ensure("s1", counted_start(counter.clone(), None)).await.unwrap();
    assert_eq!(counter.load(Ordering::SeqCst), 1);
    assert_eq!(post(&address, "/ping", "").await.status(), 200);
    gateways.close_all().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 시작이_패닉해도_자리를_비우고_기다리던_쪽에_실패를_알린다() {
    watchdog();
    let gateways = Arc::new(SessionGateways::new());
    let error = gateways.ensure("s1", || -> BoxFut<'static, Result<TerminalGateway, String>> { Box::pin(async { panic!("시작이 패닉") }) }).await.unwrap_err();
    assert!(!error.is_empty());
    assert_eq!(gateways.len(), 0);
    let error = gateways.ensure("s1", || -> BoxFut<'static, Result<TerminalGateway, String>> { panic!("시작 함수가 패닉") }).await.unwrap_err();
    assert!(!error.is_empty());
    assert_eq!(gateways.len(), 0);
    let counter = Arc::new(AtomicUsize::new(0));
    assert!(gateways.ensure("s1", counted_start(counter, None)).await.is_ok());
    gateways.close_all().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 부른_쪽이_future를_버려도_시작은_끝까지_가고_닫을_수_있다() {
    watchdog();
    let gateways = Arc::new(SessionGateways::new());
    let counter = Arc::new(AtomicUsize::new(0));
    let (started, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let caller = tokio::spawn({
        let (gateways, counter, started, release) = (gateways.clone(), counter.clone(), started.clone(), release.clone());
        async move { gateways.ensure("s1", counted_start(counter, Some((started, release)))).await }
    });
    started.notified().await;
    caller.abort();
    let _ = caller.await;
    release.notify_one();
    // 시작이 끝난 관문은 자리에 남고, 닫으면 서버가 멈춘다(떠 있는 채 잊히지 않는다)
    let address = gateways.ensure("s1", never_started()).await.unwrap();
    let port = port_of(&address.hook_url);
    assert_eq!(counter.load(Ordering::SeqCst), 1);
    gateways.close("s1").await;
    assert!(refuses(port).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 닫으면_서버가_멈추고_옛_주소와_토큰은_쓸_수_없다_다시_띄우면_새_토큰이다() {
    watchdog();
    let gateways = SessionGateways::new();
    let counter = Arc::new(AtomicUsize::new(0));
    let old = gateways.ensure("s1", counted_start(counter.clone(), None)).await.unwrap();
    let (hook_port, mcp_port) = (port_of(&old.hook_url), port_of(&old.mcp_url));
    assert_eq!(post(&old, "/ping", "").await.status(), 200);
    gateways.close("s1").await;
    assert_eq!(gateways.len(), 0);
    assert!(refuses(hook_port).await, "훅 서버가 닫혔다");
    assert!(refuses(mcp_port).await, "도구 서버가 닫혔다");
    // 없는 세션을 닫아도 아무 일도 없다. 두 번 닫아도 같다
    gateways.close("s1").await;
    gateways.close("없는 세션").await;

    let fresh = gateways.ensure("s1", counted_start(counter.clone(), None)).await.unwrap();
    assert_eq!(counter.load(Ordering::SeqCst), 2);
    assert_ne!(fresh.hook_token, old.hook_token, "한 번 쓴 토큰이 다음 관문에 남지 않는다");
    assert_ne!(fresh.mcp_token, old.mcp_token);
    // 옛 토큰은 새 관문에서도 거절이다(포트가 같아져도 마찬가지다)
    let on_new_port = post_with(port_of(&fresh.hook_url), "/ping", Some(&old.hook_token), "127.0.0.1", "").await;
    assert_eq!(on_new_port.status(), 401);
    assert_eq!(post(&fresh, "/ping", "").await.status(), 200);
    gateways.close_all().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 띄우는_중에_닫으면_끝나기를_기다렸다가_닫는다() {
    watchdog();
    let gateways = Arc::new(SessionGateways::new());
    let counter = Arc::new(AtomicUsize::new(0));
    let (started, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let starting = tokio::spawn({
        let (gateways, counter, started, release) = (gateways.clone(), counter.clone(), started.clone(), release.clone());
        async move { gateways.ensure("s1", counted_start(counter, Some((started, release)))).await }
    });
    started.notified().await;
    let closing = tokio::spawn({
        let gateways = gateways.clone();
        async move { gateways.close("s1").await }
    });
    release.notify_one();
    let address = starting.await.unwrap().unwrap();
    closing.await.unwrap();
    assert!(refuses(port_of(&address.hook_url)).await, "띄우는 중에 닫아도 떠 있는 채 남지 않는다");
    assert_eq!(gateways.len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 옛_시작이_뒤늦게_실패해도_그_사이_새로_들어선_관문의_자리를_지우지_않는다() {
    watchdog();
    let gateways = Arc::new(SessionGateways::new());
    let (started, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    // 첫 시작: 멈춰 있다가 나중에 실패한다
    let old = tokio::spawn({
        let (gateways, started, release) = (gateways.clone(), started.clone(), release.clone());
        async move {
            gateways
                .ensure("s1", move || -> BoxFut<'static, Result<TerminalGateway, String>> {
                    Box::pin(async move {
                        started.notify_one();
                        release.notified().await;
                        Err("옛 시작이 실패".to_owned())
                    })
                })
                .await
        }
    });
    started.notified().await;
    // 세션이 멈춰 자리가 비고(닫기는 옛 시작의 결과를 기다린다), 같은 세션에 새 관문이 들어선다
    let closing = tokio::spawn({
        let gateways = gateways.clone();
        async move { gateways.close("s1").await }
    });
    // 닫기가 자리를 비운 것을 본 뒤에 새로 시작한다
    tokio::time::timeout(Duration::from_secs(5), async {
        while gateways.len() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("닫기가 자리를 비워야 한다");
    let counter = Arc::new(AtomicUsize::new(0));
    let fresh = gateways.ensure("s1", counted_start(counter.clone(), None)).await.unwrap();
    assert_eq!(gateways.len(), 1);
    // 이제 옛 시작이 실패한다
    release.notify_one();
    assert!(old.await.unwrap().is_err());
    closing.await.unwrap();
    assert_eq!(gateways.len(), 1, "옛 시작의 실패가 새 관문의 자리를 지우지 않는다");
    assert_eq!(gateways.ensure("s1", never_started()).await.unwrap(), fresh);
    assert_eq!(post(&fresh, "/ping", "").await.status(), 200);
    gateways.close_all().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 도구_서버를_못_띄우면_이미_띄운_훅_서버를_닫고_실패한다() {
    watchdog();
    let hook_port = Arc::new(Mutex::new(0u16));
    let seen = hook_port.clone();
    let error = start_terminal_gateway_with(handlers_of(NoHandlers), HOST_GATEWAY_HOST, move |port, _config| {
        *seen.lock().unwrap() = port;
        Box::pin(async { Err(std::io::Error::other("도구 서버를 못 띄웠다")) })
    })
    .await
    .err()
    .expect("도구 서버가 실패하면 관문도 실패다");
    assert!(error.contains("도구 서버"), "{error}");
    let port = *hook_port.lock().unwrap();
    assert_ne!(port, 0);
    assert!(refuses(port).await, "되돌리지 않으면 훅 서버가 떠 있는 채 남는다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 서버가_끝날_때_모두_닫고_그_뒤의_시작은_거절한다() {
    watchdog();
    let gateways = SessionGateways::new();
    let counter = Arc::new(AtomicUsize::new(0));
    let mut addresses = Vec::new();
    for session in ["a", "b", "c"] {
        addresses.push(gateways.ensure(session, counted_start(counter.clone(), None)).await.unwrap());
    }
    assert_eq!(gateways.close_all().await, 3);
    assert_eq!(gateways.len(), 0);
    for address in &addresses {
        assert!(refuses(port_of(&address.hook_url)).await);
        assert!(refuses(port_of(&address.mcp_url)).await);
    }
    // 끝나는 중에 새 관문을 띄우면 아무도 닫지 않는다: 거절한다
    let error = gateways.ensure("d", counted_start(counter.clone(), None)).await.unwrap_err();
    assert!(error.contains("끝나는"), "{error}");
    assert_eq!(counter.load(Ordering::SeqCst), 3, "거절한 시작은 서버를 띄우지 않는다");
    assert_eq!(gateways.len(), 0);
}

// ───────────────────────── 통합: 진짜 훅 스크립트 ─────────────────────────

struct HookRun {
    code: Option<i32>,
    stdout: String,
}

/// TS의 `AGENT_HOOK_SCRIPT` 본문을 임시 폴더에 `b-studio-hook.mjs`로 쓰고 주소·토큰 파일을 옆에 둔 뒤 `node`로 띄운다
async fn run_hook(dir: &std::path::Path, event: &str, input: &str) -> HookRun {
    let mut child = tokio::process::Command::new("node")
        .arg(dir.join("b-studio-hook.mjs"))
        .arg(event)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("node를 띄우지 못했습니다(PATH에 node가 있어야 합니다)");
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).await.unwrap();
    drop(stdin);
    let output = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output()).await.expect("훅 스크립트가 끝나지 않았다").unwrap();
    HookRun { code: output.status.code(), stdout: String::from_utf8_lossy(&output.stdout).into_owned() }
}

fn write_gateway_files(dir: &std::path::Path, address: &GatewayAddress) {
    std::fs::write(dir.join("b-studio-hook.mjs"), HOOK_SCRIPT).unwrap();
    std::fs::write(dir.join("b-studio-gateway.json"), format!("{}\n", json!({"url": address.hook_url, "token": address.hook_token}))).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 진짜_훅_스크립트가_핑으로_닿고_요청_시작과_쓰기_직전은_막는_답을_받는다() {
    watchdog();
    let dir = tempfile::tempdir().unwrap();
    let gateways = SessionGateways::new();
    let counter = Arc::new(AtomicUsize::new(0));
    let address = gateways.ensure("s1", counted_start(counter, None)).await.unwrap();
    write_gateway_files(dir.path(), &address);

    // 닿는다: 처리기가 없어도 ping은 답한다
    let ping = run_hook(dir.path(), "ping", "").await;
    assert_eq!(ping.code, Some(0), "ping이 닿아야 한다");

    // 처리기가 없으면 요청 시작은 막는 답이다(훅 스크립트가 서버의 답을 그대로 CLI에 낸다)
    let prompt = run_hook(dir.path(), "prompt", r#"{"prompt":"고쳐 줘"}"#).await;
    assert_eq!(prompt.code, Some(0));
    assert_eq!(prompt.stdout, BLOCK_ANSWER);
    let pre_tool = run_hook(dir.path(), "pre-tool", r#"{"tool_name":"Write","tool_input":{"file_path":"a.ts"},"cwd":"/w"}"#).await;
    assert_eq!(pre_tool.stdout, deny_answer(FAILED_PRE_TOOL_DENY));
    // 읽지 못한 본문도 막는 답이다
    let unreadable = run_hook(dir.path(), "pre-tool", "{bad").await;
    assert_eq!(unreadable.stdout, deny_answer(UNREADABLE_PRE_TOOL_DENY));
    // 턴 끝은 5xx라 스크립트가 낼 답이 없다(CLI는 막히지 않고, 판정은 호스트의 게이트가 한다)
    let stop = run_hook(dir.path(), "stop", "{}").await;
    assert_eq!((stop.code, stop.stdout.as_str()), (Some(0), ""));

    // 토큰이 틀린 주소 파일로는 닿지 못한다(ping이 1로 끝난다)
    std::fs::write(dir.path().join("b-studio-gateway.json"), format!("{}\n", json!({"url": address.hook_url, "token": "틀린-토큰"}))).unwrap();
    assert_eq!(run_hook(dir.path(), "ping", "").await.code, Some(1));
    write_gateway_files(dir.path(), &address);
    assert_eq!(run_hook(dir.path(), "ping", "").await.code, Some(0));

    // 닫은 뒤에는 옛 주소·토큰으로 닿지 못한다
    gateways.close("s1").await;
    assert_eq!(run_hook(dir.path(), "ping", "").await.code, Some(1), "닫은 관문에는 닿지 않는다");
    let after_close = run_hook(dir.path(), "pre-tool", r#"{"tool_name":"Write"}"#).await;
    assert!(after_close.stdout.contains(r#""permissionDecision":"deny""#), "닿지 못한 쓰기 직전은 스크립트가 막는다: {}", after_close.stdout);
}
