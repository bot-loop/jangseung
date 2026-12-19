//! 세션 터미널의 관문(ADR-275, #1594). `apps/studio/lib/server/terminal-gateway.ts`(`startTerminalGateway`·`ensureSessionGateway`·`closeSessionGateway`)와
//! `packages/agent/src/hook-server.ts`를 옮긴 모듈이다. **어디에도 잇지 않았다**(터미널 열기·라우트·훅 처리기는 뒤 조각).
//!
//! 컨테이너 안이나 이 컴퓨터의 CLI가 부르는 서버 둘을 세션마다 127.0.0.1에 띄운다.
//! - 훅 서버: 대화의 시작, 요청의 시작, 쓰기 직전, 턴의 끝, CLI의 종료 같은 훅. 전송(포트·Host·토큰·라우트 비교·본문 상한)은 `jangseung_io::loopback_server`가 한다.
//! - 도구 서버(MCP): 도구 목록과 호출은 처리기(`tool_specs`·`run_tool`)가 정한다. 기본 구현은 빈 목록과 거절이다(처리기가 없으면 열리는 도구가 없다). 목록이 비어 있으면 `tools/list`·`tools/call`은 없는 메서드로 거절하고, 목록에 없는 이름은 처리기에 넘기지 않는다(ADR-291, H7b-1).
//!
//! 이 모듈은 **막는 쪽이다.** 훅의 답이 허용과 거절을 정한다(요청을 보낼지, 도구를 쓰게 둘지). 그래서
//! - 처리기(`GatewayHandlers`)의 기본 구현은 모두 실패다. 처리기가 없거나 일부만 있으면 없는 쪽이 "허용"이 되는 길이 없다(`NoHandlers`는 빈 구현이다).
//! - 요청 시작·쓰기 직전 훅은 처리기가 실패하거나 패닉하거나 본문을 읽지 못하면 **막는 답**을 낸다(`FAILED_*`·`UNREADABLE_*`, 글자는 Node와 같다).
//!   훅 스크립트는 5xx에 CLI를 막지 않으므로(판정은 호스트의 게이트가 한다) 5xx로 두면 한도 확인 없이 요청이 시작된다(#1498).
//! - 그 밖의 훅은 5xx다. `/ping`(닿는지 확인)만 처리기 없이 답한다. `/startup-check`는 처리기가 없으면 거절이다("확인했고 문제가 없다"만 열린 쪽이다).
//! - 이 모듈은 어떤 요청도 스스로 "허용"으로 답하지 않는다. 처리기가 늦으면 답을 쓰지 않고(훅 스크립트가 시간이 지나면 스스로 판단한다), 서버를 닫으면 걸린 요청은 답 없이 끊긴다.
//! - 관측 토큰(#1887): CLI 설정의 `env`(OTLP 머리글)에 싣는 토큰은 `/v1/logs`에만 맞는다(`ScopedToken`). 에이전트가 셸 환경에서 읽어도 훅을 부르지 못한다.
//! - 로컬 토큰 파일(#1850)과 관문 폴더(#1887): `/pre-tool`은 처리기를 부르기 전에, `/read-guard`(경로를 받는 읽기 도구)는 처리기 없이 도구 호출이 그 파일을 가리키는지 본다
//!   (`jangseung_guard::local_token_guard`, Node 관문과 같은 함수). 걸리면 막는다. `/read-guard`가 "허용"(`{}`)으로 답하는 것은 이 판정이 걸리지 않았을 때뿐이다.
//!   막을 자리의 기본값만은 실패가 아니라 이 서버 프로세스의 환경이다(`GatewayHandlers::local_token_targets`): 비워 두면 아무것도 막지 않게 되기 때문이다.
//!   이 판정은 쉬운 길만 막는 이중 방어다. 같은 사용자로 도는 CLI가 스크립트로 그 파일을 읽는 것은 막지 못한다(받아들인 한계).
//!
//! 라우트 이름은 요청 대상 원문과 글자 그대로 견준다(끝 슬래시·대소문자·쿼리·`#`가 붙으면 404). 같은 규칙을 Node의 훅 서버도 쓴다(전송은 같은 Rust 코드다).
//! Host는 루프백 이름만 받는다(Node의 `allowedHosts=[]`). 컨테이너 방식(`host.docker.internal`)만 그 이름을 더 받는다.
//!
//! 수명(Node `ensureSessionGateway`·`closeSessionGateway`)
//! - 세션마다 하나다. 동시에 불러도 시작은 한 번이고 나머지는 같은 결과를 기다린다. 시작은 별도 작업(`tokio::spawn`)이라 부른 쪽이 Future를 버려도 끝까지 가고,
//!   시작이 실패하거나 패닉하면 자리를 비운 뒤에 기다리던 쪽에 알린다(다음 부름은 새로 시작한다).
//! - 닫기는 띄우는 중이면 끝나기를 기다렸다가 서버를 멈추고 자리를 지운다. 닫은 뒤 옛 주소·토큰으로는 연결도 되지 않는다.
//! - `close_all`은 서버 종료 때 모든 관문을 닫고 그 뒤의 시작을 거절한다(닫을 이가 없는 관문이 남지 않게).
//! - 토큰은 시작마다 새로 만든다(OS 난수 24바이트의 16진수). 이전 관문의 값이 다음에 남지 않는다.
//!
//! 잠금: 세션 표(`map`)는 표준 `Mutex`이고 잠금을 쥔 채 `await`하지 않는다. 잠금은 오염돼도 그대로 쓴다.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use jangseung_guard::js_json::{self, JsObject, JsValue};
use jangseung_io::loopback_server::{HandlerRequest, HandlerResponse, LoopbackConfig, LoopbackServer, McpConfig, ScopedToken, MAX_BODY_BYTES, SSE_KEEP_ALIVE};
use jangseung_io::mcp_server::ToolReply;
use jangseung_session::terminal::gateway::hook_response;
use jangseung_session::terminal::watch::{hook_body_kind, HookBodyKind};
use tokio::sync::watch;

use crate::auth::{home_dir, Env};
use jangseung_guard::local_token_guard::{local_token_deny, local_token_targets, LocalTokenTargets, GATEWAY_DIR_ENV, LOCAL_TOKEN_DENY, LOCAL_TOKEN_ENV};

use super::create_run::CatchPanic;
use super::local_token::random_hex;

pub use super::terminal_core::BoxFut;

/// 이 컴퓨터 방식의 CLI가 관문을 부르는 이름(Node `HOST_GATEWAY_HOST`)
pub const HOST_GATEWAY_HOST: &str = "127.0.0.1";
/// 컨테이너 안의 CLI가 호스트를 부르는 이름(Node `AGENT_GATEWAY_HOST`). 컨테이너 방식은 이 이름의 Host를 더 받는다
pub const AGENT_GATEWAY_HOST: &str = "host.docker.internal";

/// 훅 라우트 이름과 순서(Node `terminalHookRoutes`의 키 순서). 이 밖의 이름은 404다
pub const HOOK_ROUTES: [&str; 13] =
    ["/v1/logs", "/ping", "/session-start", "/prompt", "/pre-tool", "/read-guard", "/stop", "/session-end", "/stop-failure", "/notification", "/activity", "/statusline", "/startup-check"];

/// 관측 토큰으로 부를 수 있는 유일한 라우트(#1887)
pub const TELEMETRY_ROUTE: &str = "/v1/logs";

/// 처리기가 없을 때(기본 구현) 내는 오류 글. 막는 판정 훅은 이 글 대신 막는 답을 내고, 나머지는 이 글을 `{"error": …}`로 5xx에 싣는다
pub const NO_HANDLER: &str = "관문의 처리기가 없습니다";
/// 처리기가 없을 때 `/startup-check`의 거절 글(Node와 같다). 감싸개는 이 답을 받으면 CLI를 띄우지 않는다
pub const NO_STARTUP_CHECK: &str = "시작 파일을 검사할 수 없어 띄우지 않았습니다";

/// 본문을 읽지 못한 쓰기 직전 훅에 주는 거절 글. 도구 이름 없이 판정하면 허용이 될 수 있어 막는다(Node `UNREADABLE_PRE_TOOL_DENY`)
pub const UNREADABLE_PRE_TOOL_DENY: &str = "[jangseung] 도구 호출의 본문을 읽지 못해 파일을 바꿀 수 있는 도구를 막았습니다. 다시 시도해 주세요.";
/// 본문을 읽지 못한 요청 시작 훅에 주는 거절 글(Node `UNREADABLE_PROMPT_BLOCK`)
pub const UNREADABLE_PROMPT_BLOCK: &str = "[jangseung] 요청의 본문을 읽지 못해 보내지 않았습니다. 다시 보내 주세요.";
/// 요청 시작 처리가 실패했을 때 주는 거절 글(Node `FAILED_PROMPT_BLOCK`). 까닭의 원문(경로가 들어 있을 수 있다)은 싣지 않고 서버 로그에만 남긴다
pub const FAILED_PROMPT_BLOCK: &str = "[jangseung] 요청을 시작하기 전의 확인(사용 한도 등)을 끝내지 못해 보내지 않았습니다. 스튜디오의 로그를 확인한 뒤 다시 보내 주세요.";
/// 쓰기 직전 처리가 실패했을 때 주는 거절 글(Node `FAILED_PRE_TOOL_DENY`)
pub const FAILED_PRE_TOOL_DENY: &str = "[jangseung] 쓰기 범위를 확인하지 못해 파일을 바꿀 수 있는 도구를 막았습니다. 스튜디오의 로그를 확인한 뒤 다시 시도해 주세요.";
/// 본문을 읽지 못한 읽기 도구 훅(`/read-guard`, #1850)에 주는 거절 글(Node `UNREADABLE_READ_DENY`). 무엇을 읽는지 모르면 로컬 토큰 파일이 아니라고 말할 수 없다
pub const UNREADABLE_READ_DENY: &str = "[jangseung] 도구 호출의 본문을 읽지 못해 읽기 도구를 막았습니다. 다시 시도해 주세요.";

/// 처리가 중간에 멈췄을 때(패닉) 5xx에 싣는 글. 패닉의 원문은 싣지 않는다
const HANDLER_STOPPED: &str = "처리기가 중간에 멈췄습니다";

// ───────────────────────── 처리기 ─────────────────────────

/// CLI가 훅에 준 입력(바깥에서 온 값이다). 본문이 객체로 읽히지 않았으면 빈 객체다(막는 판정 훅은 처리기를 부르기 전에 거절한다)
pub type HookInput = JsValue;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PromptOutcome {
    /// 이 글을 주면 요청을 막고 그 글을 사용자에게 보인다. 빈 글은 막지 않는 것으로 본다(Node의 참거짓과 같다)
    pub blocked: Option<String>,
    /// 이 요청의 맥락에 덧붙여 에이전트에게 알릴 글
    pub note: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PreToolOutcome {
    /// 이 글을 주면 도구를 막는다. 빈 글은 막지 않는 것으로 본다
    pub deny: Option<String>,
    /// 막지 않고 사용자에게만 알린다
    pub message: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StopOutcome {
    /// 이 글을 주면 멈추지 못하게 하고 에이전트에게 돌려준다
    pub feedback: Option<String>,
    /// 사용자에게만 보인다
    pub message: Option<String>,
}

fn missing<T: Send + 'static>() -> BoxFut<'static, Result<T, String>> {
    Box::pin(async { Err(NO_HANDLER.to_owned()) })
}

/// 훅 처리기(Node `TerminalGatewayHandlers`). **모든 메서드의 기본 구현은 실패다**: 처리기를 하나도 꽂지 않으면(`NoHandlers`) 요청 시작·쓰기 직전은 막히고 나머지는 5xx다.
/// 처리기를 꽂는 쪽은 필요한 메서드만 덮어쓴다. 이 trait의 메서드는 판정이 아니라 처리의 결과를 돌려주며, 훅의 답 꼴(CLI의 규약)은 이 모듈이 만든다.
pub trait GatewayHandlers: Send + Sync {
    /// 대화가 시작될 때 CLI의 맥락에 넣을 글. 없으면 넣지 않는다
    fn note(&self) -> BoxFut<'_, Result<Option<String>, String>> {
        missing()
    }
    /// 사용자가 요청을 보냈다. 실패하면 요청을 막는다
    fn prompt<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PromptOutcome, String>> {
        missing()
    }
    /// 파일을 바꿀 수 있는 도구를 쓰기 직전. 실패하면 도구를 막는다
    fn pre_tool<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<PreToolOutcome, String>> {
        missing()
    }
    /// 턴이 끝났다
    fn stop<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<StopOutcome, String>> {
        missing()
    }
    /// CLI가 끝났다
    fn session_end<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        missing()
    }
    /// API 오류(사용 한도 등)로 턴이 끝났다. CLI는 답을 읽지 않는다
    fn stop_failure<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        missing()
    }
    /// CLI가 사람을 기다린다. 알리기만 하고 판정을 바꾸지 않는다
    fn notification<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        missing()
    }
    /// 지켜보기만 하는 훅. 실패해도 빈 답(200)이다 — CLI는 이 답을 읽지 않고 판정과 상관없다(Node와 같다)
    fn activity<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        missing()
    }
    /// 상태 줄 입력. 실패해도 빈 답(200)이다(Node와 같다)
    fn statusline<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        missing()
    }
    /// CLI가 OTLP/HTTP JSON으로 보낸 텔레메트리 한 묶음. 실패하면 5xx다(통로라 CLI는 그대로 돈다)
    fn telemetry<'a>(&'a self, _body: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        missing()
    }
    /// 감싸개가 CLI를 exec하기 직전에 묻는다: 이 폴더에서 띄워도 되는가. 거절하는 글을 돌려주고, 열어도 되면 `Ok(None)`이다. 기본은 거절이다
    fn startup_check<'a>(&'a self, _input: &'a HookInput) -> BoxFut<'a, Result<Option<String>, String>> {
        Box::pin(async { Ok(Some(NO_STARTUP_CHECK.to_owned())) })
    }
    /// 도구 서버의 도구 목록(`[{name, description, input_schema}]`의 JSON 글). 요청마다 새로 불린다. **기본은 빈 목록**이다: 처리기가 없으면 열리는 도구가 없다(빈 목록이면 서버가 `tools/list`·`tools/call`을 없는 메서드로 거절한다).
    /// 실패하면 도구 서버가 그 요청을 5xx로 답한다
    fn tool_specs(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async { Ok("[]".to_owned()) })
    }
    /// 도구 호출. 이름은 목록에 있는 것으로 확인된 뒤에 온다. **기본은 거절**이다(처리기가 없으면 허용이 되는 길이 없다). `Err`·패닉은 관문이 거절(`ok: false`)로 바꾼다
    fn run_tool<'a>(&'a self, name: &'a str, _args: &'a str) -> BoxFut<'a, Result<ToolOutcome, String>> {
        Box::pin(async move { Ok(ToolOutcome { ok: false, content: format!("[jangseung] {name}: {TOOL_REFUSED}") }) })
    }
    /// 훅 입력에 실린 CLI 대화 id. 판정에 쓰지 않는다. 패닉해도 훅의 답은 그대로 간다
    fn conversation(&self, _id: &str) {}
    /// 막을 로컬 토큰 파일 자리(#1850). **기본은 이 서버 프로세스의 환경**이다(서버가 토큰을 쓰는 자리와 같은 규칙). 시험만 임시 HOME으로 덮어쓴다
    fn local_token_targets(&self) -> LocalTokenTargets {
        local_token_targets_for(&Env::from_process())
    }
}

/// 환경에서 막을 로컬 토큰 자리를 만든다: 서버의 홈(`auth::home_dir`, Node `env.HOME ?? homedir()`)과 `JANGSEUNG_LOCAL_TOKEN_FILE`(옛 이름 포함).
/// 관문 폴더(#1887)도 더한다: 두 기본 뿌리와 `JANGSEUNG_AGENT_GATEWAY_DIR`(옛 이름 포함, 정리 실행이 관문 뿌리를 정하는 값과 같다).
/// 판정은 Node 관문과 같은 함수(`jangseung_guard::local_token_guard`)다
pub fn local_token_targets_for(env: &Env) -> LocalTokenTargets {
    local_token_targets(home_dir(env).as_deref(), env.get(LOCAL_TOKEN_ENV)).with_gateway_dirs(env.get(GATEWAY_DIR_ENV))
}

/// 도구 호출이 로컬 토큰 파일을 가리키면 막는 글(#1850). 처리기의 자리 읽기나 판정이 패닉하면 모르는 것이라 막는다
fn local_token_refusal(handlers: &dyn GatewayHandlers, input: &HookInput) -> Option<&'static str> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| local_token_deny(input, &handlers.local_token_targets()))) {
        Ok(deny) => deny,
        Err(_) => Some(LOCAL_TOKEN_DENY),
    }
}

/// 도구 호출의 결과(이미지 없음). `ok: false`는 CLI에게 도구 오류로 간다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutcome {
    pub ok: bool,
    pub content: String,
}

/// 처리기가 도구를 실행하지 않을 때(기본 구현)의 거절 글 꼬리
pub const TOOL_REFUSED: &str = "이 관문은 도구를 실행하지 않습니다";
/// 관문이 도구 호출을 처리기에 넘기지 않고 거절할 때의 글 꼬리: 목록에 없는 이름
pub const TOOL_UNLISTED: &str = "목록에 없는 도구입니다";
/// 처리가 실패하거나 멈췄을 때의 거절 글 꼬리(까닭의 원문은 싣지 않고 서버 로그에만 남긴다)
pub const TOOL_FAILED: &str = "도구를 실행하지 못했습니다";

/// 처리기를 하나도 꽂지 않은 상태. 모든 메서드가 기본 구현(실패)이다
pub struct NoHandlers;

impl GatewayHandlers for NoHandlers {}

// ───────────────────────── 훅 요청 처리 ─────────────────────────

/// 처리 하나를 돌린다. 패닉(Future를 만드는 중이든 돌리는 중이든)은 오류로 바꾼다 — 연결 작업이 패닉으로 죽으면 훅 스크립트가 "닿지 못함"으로 읽어 요청 시작을 막지 못한다
async fn guarded<T>(work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    match CatchPanic::new(work).await {
        Ok(result) => result,
        Err(()) => Err(HANDLER_STOPPED.to_owned()),
    }
}

fn empty_input() -> JsValue {
    JsValue::Obj(JsObject::new())
}

/// 본문을 읽는다(Node `readHookBody`). 종류는 코어가 가르고(`hook_body_kind`), 값은 `JSON.parse`와 같게 읽는다.
/// 둘이 어긋나면(코어는 객체로 읽는데 값을 읽지 못한다) 읽지 못한 것으로 둔다 — 거절하는 쪽이다
fn read_hook_body(body: &[u8]) -> (HookInput, HookBodyKind) {
    let kind = hook_body_kind(body);
    if kind != HookBodyKind::Object {
        return (empty_input(), kind);
    }
    match js_json::parse(&String::from_utf8_lossy(body)) {
        Ok(value @ JsValue::Obj(_)) => (value, HookBodyKind::Object),
        _ => (empty_input(), HookBodyKind::Invalid),
    }
}

fn answer(kind: &str, text: Option<&str>) -> String {
    hook_response(kind, text)
}

/// 막는 판정을 하는 처리가 실패한 것을 서버 로그에 남긴다. 훅의 답에는 싣지 않는다
fn log_judge_failure(hook: &str, error: &str) {
    eprintln!("[b-studio] {hook} 훅의 처리가 실패해 막았습니다: {error}");
}

fn reply(status: u16, text: String) -> HandlerResponse {
    HandlerResponse { status, body: text.into_bytes() }
}

/// 5xx 답: 처리가 던진 글을 `{"error": …}`로 싣는다(Node의 훅 서버와 같다)
fn error_reply(message: &str) -> HandlerResponse {
    reply(500, js_json::stringify(&js_json::object(vec![("error", Some(JsValue::str(message)))])))
}

fn truthy(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|text| !text.is_empty())
}

/// 대화 id를 알리는 훅(Node: 텔레메트리·ping·상태 줄·시작 검사는 훅 입력이 아니다). 요청이 오간 뒤에만 오는 훅만이다(#1953):
/// 시작·알림·종료만 오고 끝난 실행(요청 없이 나감)은 대화 기록 파일이 없어 이어 붙일 수 없는데, 그 id가 앞서 기억한 대화를 덮었다
fn records_conversation(route: &str) -> bool {
    matches!(route, "/prompt" | "/pre-tool" | "/stop" | "/stop-failure" | "/activity")
}

/// 요청 하나의 처리. `route`는 `HOOK_ROUTES`의 번호다
pub async fn dispatch(handlers: &Arc<dyn GatewayHandlers>, route: usize, body: &[u8]) -> HandlerResponse {
    let Some(name) = HOOK_ROUTES.get(route).copied() else {
        return reply(404, r#"{"error":"not found"}"#.to_owned());
    };
    let (input, kind) = read_hook_body(body);
    let readable = kind == HookBodyKind::Object;
    // 대화 id는 이어 붙이려는 기록일 뿐이다. 패닉해도 판정과 훅의 답은 그대로 간다
    if records_conversation(name) {
        if let Some(JsValue::Str(id)) = input.prop("session_id").filter(|_| readable) {
            if !id.is_empty() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handlers.conversation(id)));
            }
        }
    }
    let input = &input;
    let h = handlers.as_ref();
    match name {
        // 터미널을 열기 전에 닿는지 묻는다. 처리기 없이 답한다
        "/ping" => reply(200, answer("none", None)),
        "/v1/logs" => {
            // 읽지 못한 본문을 빈 내보내기로 세지 않는다. 5xx로 답한다
            if !readable {
                return error_reply("텔레메트리 본문을 읽지 못했습니다");
            }
            match guarded(async { h.telemetry(input).await }).await {
                Ok(()) => reply(200, answer("none", None)),
                Err(error) => error_reply(&error),
            }
        }
        "/session-start" => match guarded(async { h.note().await }).await {
            Ok(note) => reply(200, answer("session_start", note.as_deref())),
            Err(error) => error_reply(&error),
        },
        "/prompt" => {
            // 요청 글을 읽지 못하면 읽기만 요청인지 알 수 없다: 보내지 않는다
            if !readable {
                return reply(200, answer("block", Some(UNREADABLE_PROMPT_BLOCK)));
            }
            // 처리가 실패하면 훅 서버는 5xx로 답하고 훅 스크립트는 5xx에 CLI를 막지 않는다. 판정을 못 했으면 막는다
            match guarded(async { h.prompt(input).await }).await {
                Ok(outcome) => match truthy(&outcome.blocked) {
                    Some(blocked) => reply(200, answer("block", Some(blocked))),
                    None => reply(200, answer("prompt_note", outcome.note.as_deref())),
                },
                Err(error) => {
                    log_judge_failure("요청 시작", &error);
                    reply(200, answer("block", Some(FAILED_PROMPT_BLOCK)))
                }
            }
        }
        "/pre-tool" => {
            // 본문을 읽지 못한 도구 호출은 `{}`(도구 이름 없음)로 판정하면 허용이 될 수 있다: 막는다
            if !readable {
                return reply(200, answer("pre_tool_deny", Some(UNREADABLE_PRE_TOOL_DENY)));
            }
            // 로컬 토큰 파일을 가리키는 셸·쓰기 도구는 세션의 처리(실행 열기·변경 전 기준)까지 가지 않고 막는다(#1850)
            if let Some(deny) = local_token_refusal(h, input) {
                return reply(200, answer("pre_tool_deny", Some(deny)));
            }
            match guarded(async { h.pre_tool(input).await }).await {
                Ok(outcome) => match truthy(&outcome.deny) {
                    Some(deny) => reply(200, answer("pre_tool_deny", Some(deny))),
                    None => reply(200, answer("message", outcome.message.as_deref())),
                },
                Err(error) => {
                    log_judge_failure("쓰기 직전", &error);
                    reply(200, answer("pre_tool_deny", Some(FAILED_PRE_TOOL_DENY)))
                }
            }
        }
        // 경로를 받는 읽기 도구(#1850): 로컬 토큰 파일을 가리키는지만 본다. 세션의 처리를 부르지 않는다
        "/read-guard" => {
            if !readable {
                return reply(200, answer("pre_tool_deny", Some(UNREADABLE_READ_DENY)));
            }
            match local_token_refusal(h, input) {
                Some(deny) => reply(200, answer("pre_tool_deny", Some(deny))),
                None => reply(200, answer("none", None)),
            }
        }
        "/stop" => match guarded(async { h.stop(input).await }).await {
            Ok(outcome) => match truthy(&outcome.feedback) {
                Some(feedback) => reply(200, answer("block", Some(feedback))),
                None => reply(200, answer("message", outcome.message.as_deref())),
            },
            Err(error) => error_reply(&error),
        },
        "/session-end" => unit_route(guarded(async { h.session_end(input).await }).await),
        "/stop-failure" => unit_route(guarded(async { h.stop_failure(input).await }).await),
        "/notification" => unit_route(guarded(async { h.notification(input).await }).await),
        // 지켜보기만 한다. 처리가 실패해도 빈 답이다
        "/activity" => {
            let _ = guarded(async { h.activity(input).await }).await;
            reply(200, answer("none", None))
        }
        "/statusline" => {
            let _ = guarded(async { h.statusline(input).await }).await;
            reply(200, answer("none", None))
        }
        "/startup-check" => match guarded(async { h.startup_check(input).await }).await {
            Ok(refusal) => match truthy(&refusal) {
                Some(refusal) => reply(200, js_json::stringify(&js_json::object(vec![("refusal", Some(JsValue::str(refusal)))]))),
                None => reply(200, r#"{"ok":true}"#.to_owned()),
            },
            Err(error) => error_reply(&error),
        },
        // `HOOK_ROUTES`에 있는데 위에 없는 이름은 만든 쪽의 실수다. 허용으로 답하지 않고 5xx다
        _ => error_reply("처리할 수 없는 훅입니다"),
    }
}

fn unit_route(result: Result<(), String>) -> HandlerResponse {
    match result {
        Ok(()) => reply(200, answer("none", None)),
        Err(error) => error_reply(&error),
    }
}

// ───────────────────────── 관문 시작·닫기 ─────────────────────────

/// 컨테이너 안의 CLI가 부를 주소와 토큰(Node `AgentGatewayAddress`). 컨테이너의 설정 파일에 적는다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayAddress {
    pub hook_url: String,
    pub hook_token: String,
    /// 관측 수신(`/v1/logs`)에만 쓰는 토큰(#1887). CLI 설정의 `env`(OTLP 머리글)에 싣는 값이라 에이전트의 셸 환경에 보일 수 있다. 훅 라우트는 이 토큰으로 부를 수 없다
    pub telemetry_token: String,
    pub mcp_url: String,
    pub mcp_token: String,
}

/// 떠 있는 관문(훅 서버 + 도구 서버)
pub struct TerminalGateway {
    pub address: GatewayAddress,
    hook: LoopbackServer,
    tools: LoopbackServer,
}

impl TerminalGateway {
    /// 두 서버를 멈추고 열린 연결을 끊는다. 두 번 불러도 된다
    pub async fn close(&self) {
        tokio::join!(self.hook.close(), self.tools.close());
    }
}

/// 도구 서버의 도구 목록: 처리기가 요청마다 새로 만든다. 패닉은 오류로 바꾼다(그 요청은 5xx다)
async fn tools_listing(handlers: &Arc<dyn GatewayHandlers>) -> Result<String, String> {
    guarded(async { handlers.tool_specs().await }).await
}

/// 목록 글(`[{name, ...}]`)에 이름이 있는가. 목록을 읽지 못하면 없는 것이다(모르면 거절)
fn listed(text: &str, name: &str) -> bool {
    match js_json::parse(text) {
        Ok(JsValue::Arr(items)) => items.iter().any(|item| matches!(item.prop("name"), Some(JsValue::Str(listed)) if listed == name)),
        _ => false,
    }
}

/// 도구 호출 하나: 이름이 **방금 만든 목록**에 있을 때만 처리기에 넘긴다(서버도 목록으로 걸러 주지만 이 관문이 한 번 더 본다).
/// 목록에 없거나, 목록을 못 만들거나, 처리가 실패·패닉하면 모두 `ok: false`다
async fn call_tool(handlers: &Arc<dyn GatewayHandlers>, name: String, args: String) -> ToolReply {
    let refuse = |tail: &str| ToolReply { ok: false, content: format!("[jangseung] {name}: {tail}"), images: Vec::new() };
    match tools_listing(handlers).await {
        Ok(text) if listed(&text, &name) => {}
        Ok(_) => return refuse(TOOL_UNLISTED),
        Err(error) => {
            eprintln!("[b-studio] 도구 목록을 만들지 못해 {name} 호출을 거절했습니다: {error}");
            return refuse(TOOL_FAILED);
        }
    }
    match guarded(async { handlers.run_tool(&name, &args).await }).await {
        Ok(outcome) => ToolReply { ok: outcome.ok, content: outcome.content, images: Vec::new() },
        Err(error) => {
            eprintln!("[b-studio] 도구 {name}의 처리가 실패해 거절했습니다: {error}");
            refuse(TOOL_FAILED)
        }
    }
}

pub async fn start_terminal_gateway(handlers: Arc<dyn GatewayHandlers>, host: &str) -> Result<TerminalGateway, String> {
    start_terminal_gateway_with(handlers, host, |_hook_port, config| Box::pin(LoopbackServer::start_mcp(config))).await
}

/// 도구 서버를 띄우는 자리를 받는 꼴. 훅 서버의 포트와 도구 서버의 설정을 받는다(시험이 도구 서버만 실패시켜 훅 서버가 되돌려지는지 본다)
pub async fn start_terminal_gateway_with<F>(handlers: Arc<dyn GatewayHandlers>, host: &str, start_tools: F) -> Result<TerminalGateway, String>
where
    F: FnOnce(u16, McpConfig) -> BoxFut<'static, std::io::Result<LoopbackServer>>,
{
    // 컨테이너 방식은 그 이름을 더 받고, 이 컴퓨터 방식은 루프백 이름만 받는다(다른 이름으로 온 요청은 거부)
    let allowed_hosts: Vec<String> = if host == AGENT_GATEWAY_HOST { vec![AGENT_GATEWAY_HOST.to_owned()] } else { Vec::new() };
    // 토큰은 시작마다 새로 만든다. 난수를 받지 못하면 다른 값으로 대신하지 않고 실패한다
    let hook_token = random_hex(24)?;
    let telemetry_token = random_hex(24)?;
    let mcp_token = random_hex(24)?;

    let tool_handlers = handlers.clone();
    let handler: jangseung_io::loopback_server::Handler = Arc::new(move |request: HandlerRequest| {
        let handlers = handlers.clone();
        Box::pin(async move { dispatch(&handlers, request.route, &request.body).await })
    });
    let hook = LoopbackServer::start(LoopbackConfig {
        token: hook_token.clone(),
        // 관측 토큰은 `/v1/logs`에만 쓴다(#1887). CLI의 환경에 실려 에이전트가 읽을 수 있어도 훅(멈춤·요청 시작·쓰기 직전)을 부를 수 없다
        scoped_tokens: vec![ScopedToken { token: telemetry_token.clone(), routes: vec![TELEMETRY_ROUTE.to_owned()] }],
        allowed_hosts: allowed_hosts.clone(),
        routes: HOOK_ROUTES.iter().map(|route| (*route).to_owned()).collect(),
        handler,
        max_body_bytes: MAX_BODY_BYTES,
    })
    .await
    .map_err(|error| format!("훅 서버를 띄우지 못했습니다: {error}"))?;

    let list_handlers = tool_handlers.clone();
    let list: jangseung_io::loopback_server::ListTools = Arc::new(move || {
        let handlers = list_handlers.clone();
        Box::pin(async move { tools_listing(&handlers).await })
    });
    // 호출은 목록에 있는 이름만 처리기에 넘긴다(`call_tool`). 처리기가 없으면 목록이 비어 서버가 먼저 거절한다
    let call: jangseung_io::loopback_server::CallTool = Arc::new(move |name, args| {
        let handlers = tool_handlers.clone();
        Box::pin(async move { call_tool(&handlers, name, args).await })
    });
    let tools_config = McpConfig { token: mcp_token.clone(), allowed_hosts, name: "b-studio".to_owned(), honor_required: false, list, call, max_body_bytes: MAX_BODY_BYTES, keep_alive: SSE_KEEP_ALIVE };
    let tools = match start_tools(hook.port, tools_config).await {
        Ok(tools) => tools,
        Err(error) => {
            // 훅 서버만 떠 있는 채 남지 않게 되돌린다
            hook.close().await;
            return Err(format!("도구 서버를 띄우지 못했습니다: {error}"));
        }
    };
    let address = GatewayAddress {
        hook_url: format!("http://{host}:{}", hook.port),
        hook_token,
        telemetry_token,
        mcp_url: format!("http://{host}:{}/mcp", tools.port),
        mcp_token,
    };
    Ok(TerminalGateway { address, hook, tools })
}

// ───────────────────────── 세션마다 하나 ─────────────────────────

type Outcome = Result<Arc<TerminalGateway>, String>;

struct Entry {
    /// 띄우는 중이면 `None`, 끝났으면 결과. 기다리는 쪽은 모두 같은 결과를 받는다
    result: watch::Receiver<Option<Outcome>>,
}

struct Inner {
    map: Mutex<HashMap<String, Arc<Entry>>>,
    /// 서버가 끝나는 중이다. 이 뒤의 시작은 거절한다
    shutdown: AtomicBool,
}

impl Inner {
    fn map(&self) -> MutexGuard<'_, HashMap<String, Arc<Entry>>> {
        self.map.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// 세션마다 관문 하나를 두는 표(Node `ensureSessionGateway`·`closeSessionGateway`)
pub struct SessionGateways {
    inner: Arc<Inner>,
}

impl Default for SessionGateways {
    fn default() -> Self {
        Self::new()
    }
}

async fn wait(mut result: watch::Receiver<Option<Outcome>>) -> Outcome {
    loop {
        if let Some(done) = result.borrow_and_update().clone() {
            return done;
        }
        if result.changed().await.is_err() {
            return Err("관문을 띄우던 작업이 결과 없이 끝났습니다".to_owned());
        }
    }
}

impl SessionGateways {
    pub fn new() -> Self {
        Self { inner: Arc::new(Inner { map: Mutex::new(HashMap::new()), shutdown: AtomicBool::new(false) }) }
    }

    /// 표에 있는 관문(띄우는 중인 것 포함)의 수
    pub fn len(&self) -> usize {
        self.inner.map().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 세션의 관문이 떠 있게 하고 그 주소를 돌려준다. 이미 있으면(띄우는 중이면 끝나기를 기다려) 같은 주소를 준다. `start`는 새로 띄울 때만 불린다.
    /// 시작은 별도 작업이라 이 Future를 버려도 끝까지 간다. 실패하면 자리를 비운 뒤에 모든 기다리던 쪽에 같은 실패를 알린다
    pub async fn ensure<F>(&self, session: &str, start: F) -> Result<GatewayAddress, String>
    where
        F: FnOnce() -> BoxFut<'static, Result<TerminalGateway, String>> + Send + 'static,
    {
        let result = {
            let mut map = self.inner.map();
            // 닫을 이가 없는 관문이 남지 않게, 끝나는 중에는 새로 띄우지 않는다. 표를 잠근 채 보므로 `close_all`과 어긋나지 않는다
            if self.inner.shutdown.load(Ordering::SeqCst) {
                return Err("서버가 끝나는 중이라 관문을 띄우지 않습니다".to_owned());
            }
            match map.get(session) {
                Some(entry) => entry.result.clone(),
                None => {
                    let (sender, receiver) = watch::channel(None);
                    let entry = Arc::new(Entry { result: receiver.clone() });
                    map.insert(session.to_owned(), entry.clone());
                    let inner = self.inner.clone();
                    let session = session.to_owned();
                    tokio::spawn(async move {
                        let outcome: Outcome = match CatchPanic::new(async move { start().await }).await {
                            Ok(Ok(gateway)) => Ok(Arc::new(gateway)),
                            Ok(Err(error)) => Err(error),
                            Err(()) => Err("관문을 띄우다 멈췄습니다".to_owned()),
                        };
                        if outcome.is_err() {
                            // 띄우지 못했으면 자리를 비워 다음에 다시 해 보게 한다. 그 사이 닫혀서 다른 항목이 들어섰으면 건드리지 않는다
                            let mut map = inner.map();
                            if map.get(&session).is_some_and(|current| Arc::ptr_eq(current, &entry)) {
                                map.remove(&session);
                            }
                        }
                        let _ = sender.send(Some(outcome));
                    });
                    receiver
                }
            }
        };
        wait(result).await.map(|gateway| gateway.address.clone())
    }

    /// 세션이 멈출 때 부른다. 띄우는 중이면 끝나기를 기다렸다가 닫는다
    pub async fn close(&self, session: &str) {
        let entry = self.inner.map().remove(session);
        if let Some(entry) = entry {
            if let Ok(gateway) = wait(entry.result.clone()).await {
                gateway.close().await;
            }
        }
    }

    /// 서버가 끝날 때 모든 관문을 닫는다. 닫은 개수를 돌려준다. 이 뒤의 `ensure`는 거절한다
    pub async fn close_all(&self) -> usize {
        let entries: Vec<Arc<Entry>> = {
            let mut map = self.inner.map();
            self.inner.shutdown.store(true, Ordering::SeqCst);
            map.drain().map(|(_, entry)| entry).collect()
        };
        let mut closed = 0;
        for entry in entries {
            if let Ok(gateway) = wait(entry.result.clone()).await {
                gateway.close().await;
                closed += 1;
            }
        }
        closed
    }
}

/// `ensure`에 넘기는 시작 함수: 처리기를 만들어 Node의 `startTerminalGateway`처럼 띄운다. `handlers`는 새로 띄울 때만 불린다
pub fn start_with_handlers<H>(handlers: H, host: String) -> impl FnOnce() -> BoxFut<'static, Result<TerminalGateway, String>> + Send + 'static
where
    H: FnOnce() -> Arc<dyn GatewayHandlers> + Send + 'static,
{
    move || Box::pin(async move { start_terminal_gateway(handlers(), &host).await })
}
