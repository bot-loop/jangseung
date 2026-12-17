//! 터미널 쓰기 직전(PreToolUse) 처리기의 판정과 사실 읽기(H5, ADR-288, #1625). `apps/studio/lib/server/sessions.ts`의 `terminalGatewayHandlers`의 `preTool` 갈래(`noteTerminalBusy` → `terminalToolStarting`)와
//! `terminalToolDecision`·`terminalRunForWork`·`terminalPreToolFacts`·`terminalRunLimitDeny`·`terminalUsageSilent`·`terminalRelativePath`, 도구 입력에서 바꿀 파일을 꺼내는 `terminalToolFilePaths`(claude 갈래)를 옮겼다.
//! 판정은 새로 짜지 않았다: 읽기 도구(`is_read_tool`)·결정(`decide_pre_tool`)·거절 글(`pretool_deny_text`)·사용량 끊김(`decide_silence`·`usage_unverifiable`)·한도(`start_limit_message`)·
//! 실행 열기(`begin_terminal_run`)·변경 전 기준(`terminal_verification`)·보호 경로 고정(`Workspace::pin_before_write`)은 이미 있는 것을 부른다. 이 모듈이 하는 일은 **사실을 읽고 Node와 같은 순서로 부르는 것**이다.
//!
//! **어디에도 잇지 않았다**: 처리기(`TerminalHooks::pre_tool`)는 만들었지만 열기(`terminal_route`의 501)는 그대로다. 시험만 이 처리기를 부른다.
//!
//! # 막는 쪽/여는 쪽
//! 이 모듈의 판정은 **막는 쪽**이다. 여는 칸은 둘뿐이다: (1) 읽기 도구는 아무것도 기다리지 않고 허용한다(`is_read_tool`, 이름 정확 일치. 모르는 이름은 바꾸는 도구다). (2) 모든 칸을 지난 뒤의 **마지막 한 번의 판정**이 허용이다.
//! 모르는 입력은 허용이 아니라 거절이다(`Err`는 관문이 막는 답으로 바꾼다).
//!
//! # 최종 허용은 마지막 `await` 바로 뒤의 한 번이다
//! Node는 기다림 사이에 아무것도 끼지 않아 안전했다. 이 엔진은 같은 세션의 훅이 진짜 동시에 돈다. 그래서 `final_decision`은 **기다림이 없는 함수 하나**이고, 마지막 `await`(보호 경로 고정) 바로 뒤에서 불리며,
//! 그 값(닫힘·취소·세션 중지·읽기만·턴 상한·사용량 끊김·한도)을 한 번에 읽고 곧바로 반환한다. 반환 사이에 `await`가 없다.
//! 한계: 이 읽기와 CLI가 도구를 실제로 돌리는 때 사이는 훅이 닫을 수 없다(Node도 같다). 그 사이에 닫기가 시작되면 턴 끝이 도구 밖 변경으로 다시 본다.
//!
//! # Node와 다르게 한 점
//! 1. **처리 전체를 `tokio::spawn`으로 돌린다**(H3와 같은 이유): 훅 연결이 끊겨 이 Future가 버려져도 변경 전 기준 만들기·보호 경로 고정이 끝까지 돈다(Node의 Promise가 끝까지 도는 것과 같다).
//!    그래서 `deps`·`run`을 `'static`으로 바꿀 필요가 없다(spawn한 작업이 소유한다). 반쯤 고정된 채 남지 않는다: 고정은 파일마다 한 잠금 안에서 끝난다(`Workspace`).
//! 2. **`claude` 말고는 거절한다**(`Err`): 실험 CLI(Command Code·OpenCode·Gemini)의 설정 쓰기·cwd 거절 다섯 개는 TS에만 있고, 이 엔진은 `claude-code`만 연다(E3·E5). Node는 다른 CLI에서도 읽기 도구를 허용하지만 여기는 읽기 도구도 거절한다.
//! 3. **쓰기 범위(카드 맥락)는 옮기지 않았다**: `out_of_scope`는 늘 거짓이다. 이 엔진에는 맥락을 거는 길이 없고 `check_eligibility`가 범위가 걸린 세션의 실행을 열지 않는다(`scope_bound`). 그 길이 생기는 조각이 `terminalScopeDeny`와 `terminalPathConfined`를 같이 옮긴다.
//! 4. **닫힘에 세 신호를 더 본다**: 시간 상한(`run.deadline`)과 세션이 표에서 바뀌거나 사라졌는지(`still_current`)도 닫힘이다. Node는 코어의 닫기 표시·세션 중지·실행 취소만 본다(더 막는 쪽).
//! 5. **사실을 읽다 실패하면 `Err`다**(한도 설정 오류·사용량 읽기 실패): Node는 `try` 안에서 "샌드박스를 준비하지 못해" 글로 막고 여기는 관문의 일반 거절 글로 막는다. 둘 다 거절이다.
//! 6. **`run_budget` 글은 한도 종류(`limit_kind`)가 있을 때만 만든다**: 종류는 텔레메트리 처리기(`terminal_telemetry.rs`, H7a, ADR-290)가 한도로 멈출 때 세운다. 종류가 없는 `budget`은 글을 지어 내지 않고 `pretool_deny_text`의 "판정하지 못해 막았습니다"로 막는다(Node는 종류가 없으면 세션 한도 글을 쓴다).
//! 7. 화면용 "지금 하는 일"(`noteToolUse`·`noteToolDenied`)과 사람을 기다림 표시 지우기는 옮기지 않았다(E6).
//!
//! 사용량 끊김(`terminalUsageSilent`): Node와 같은 함수(`decide_silence`)에 같은 재료(쓰기 훅 수·연 지 흐른 시간·세션의 끊김 표시)를 넣으므로,
//! 쓰기 훅이 10개를 넘고 30초가 지나도록 사용량 소식이 없으면 쓰기를 막는다(`unknown`). 막는 쪽이다. 텔레메트리 처리기(`terminal_telemetry.rs`, H7a)가 요청이 하나라도 오면 세션의 끊김 표시를 풀고,
//! 요청이 실제로 붙은 열린 실행에만 `telemetry_seen`을 세운다.

use std::sync::Arc;

use jangseung_guard::js;
use jangseung_guard::js_json::{object, JsObject, JsValue};
use jangseung_session::terminal::classify::{is_read_tool, READ_ONLY_MARK};
use jangseung_session::terminal::watch::CliKind;
use jangseung_session::terminal::limit::usage_unverifiable;
use jangseung_session::terminal::prompt::{decide_pre_tool, DenyKind, Limit, PreToolDecision, PreToolFacts, RunAccess};
use jangseung_session::terminal::usage::{decide_silence, Silence, SilenceFacts};
use jangseung_session::terminal_text::{pretool_deny_text, TERMINAL_RUN_CLOSED_DENY, TERMINAL_USAGE_SILENT_DENY, TERMINAL_USAGE_UNREADABLE_DENY};

use super::boot_run::LiveBoot;
use super::terminal_core::BoxFut;
use super::terminal_gateway::PreToolOutcome;
use super::terminal_prompt::{budget_message, run_error, user_limit_setting, EnginePromptEffects, PromptEffects, PromptHost, UsageSource};
use super::terminal_telemetry::limit_reason_text;
use super::terminal_run::{agent_warning, begin_terminal_run, note_terminal_activity, note_terminal_busy, open_terminal_run, terminal_busy, ActiveRun, BeginOptions, Begun, EngineRunHost, RunEffects, RunHost, TERMINAL_FALLBACK_REQUEST};
use super::terminal_verification::{Verification, VerificationError};

/// `clipToolInput`가 글 값을 줄이는 길이
const TOOL_INPUT_CLIP: usize = 2000;
/// 도구 서버가 따로 남기는 도구의 이름 앞머리(`tool_call` 이벤트를 만들지 않는다)
const OWN_TOOL_PREFIX: &str = "mcp__b-studio__";

// ───────────────────────── 도구 입력 읽기 ─────────────────────────

/// 훅 입력에서 쓰기 직전 판정이 읽는 두 값. `tool_name`이 글이 아니면 빈 글이다(바꾸는 도구로 본다, 막는 쪽)
#[derive(Debug, Clone, PartialEq)]
pub struct PreToolInput {
    pub tool: String,
    pub tool_input: Option<JsValue>,
}

impl PreToolInput {
    pub fn from_hook(input: &JsValue) -> Self {
        let tool = input.prop("tool_name").and_then(JsValue::as_str).unwrap_or("").to_owned();
        PreToolInput { tool, tool_input: input.prop("tool_input").cloned() }
    }
}

/// 패치 본문을 받는 도구(`PATCH_TOOLS`)
fn is_patch_tool(tool: &str) -> bool {
    matches!(tool, "apply_patch" | "patch")
}

/// `PATCH_FILE_HEADER`: `*** (Add File|Update File|Delete File|Move to): (.*)`. `.`은 줄 끝 글자(`\n`·`\r`·U+2028·U+2029)에 맞지 않는다
fn patch_header(line: &str) -> Option<&str> {
    for prefix in ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "] {
        if let Some(rest) = line.strip_prefix(prefix) {
            return if rest.contains(['\n', '\r', '\u{2028}', '\u{2029}']) { None } else { Some(rest) };
        }
    }
    None
}

/// `strictPatchPaths`: 패치 본문에서 바꾸는 파일을 모두 꺼낸다. 알아보지 못하면 `None`이다(경로가 하나도 없음, 빈 머리글, `***`로 시작하는 모르는 줄)
fn strict_patch_paths(patch: Option<&JsValue>) -> Option<Vec<String>> {
    let Some(JsValue::Str(patch)) = patch else { return None };
    let mut paths = Vec::new();
    for raw in patch.split('\n') {
        let line = js::trim(raw);
        if let Some(rest) = patch_header(line) {
            let file = js::trim(rest);
            if file.is_empty() {
                return None;
            }
            paths.push(file.to_owned());
        } else if line.starts_with("***") && !matches!(line, "*** Begin Patch" | "*** End Patch" | "*** End of File") {
            return None;
        }
    }
    if paths.is_empty() { None } else { Some(paths) }
}

/// `terminalToolFilePaths('claude', tool, input)`: 도구 입력에서 바꿀 파일을 꺼낸다. 경로가 없는 도구면 빈 목록, **알 수 없으면 `None`**이다.
/// 패치 도구는 `command` 본문을 엄격하게 읽고, 그 밖에는 `file_path`·`notebook_path`의 첫 (공백이 아닌) 글이다
pub fn tool_file_paths(tool: &str, input: Option<&JsValue>) -> Option<Vec<String>> {
    if is_patch_tool(tool) {
        let body = match input {
            Some(value @ JsValue::Obj(_)) => value.prop("command"),
            _ => None,
        };
        return strict_patch_paths(body);
    }
    // `typeof input !== 'object' || input === null`이면 빈 목록이다(배열은 객체지만 열쇠가 없어 빈 목록이다)
    let Some(record @ JsValue::Obj(_)) = input else { return Some(Vec::new()) };
    for key in ["file_path", "notebook_path"] {
        if let Some(JsValue::Str(value)) = record.prop(key) {
            if !js::trim(value).is_empty() {
                return Some(vec![value.clone()]);
            }
        }
    }
    Some(Vec::new())
}

/// `terminalRelativePath`(이 컴퓨터 방식): 도구가 준 경로를 작업 복사본 기준 상대 경로로 바꾼다. 작업 복사본 밖이면 `None`이다.
/// 글자 연산이고 링크를 풀지 않는다(Node와 같다. 링크 확인 `terminalPathConfined`는 쓰기 범위 검사의 몫이라 옮기지 않았다). 여기서는 **고정할 파일을 고르는 데만** 쓴다(거부 목록 쪽: 놓치면 그 파일은 고정되지 않고 바뀐 것으로 남는다)
pub fn terminal_relative_path(file: &str, work_dir: &str) -> Option<String> {
    let value = js::trim(file);
    if jangseung_guard::node_path::is_absolute(value) {
        let relative = jangseung_guard::node_path::relative("/", work_dir, value);
        let inside = relative.is_empty() || (relative != ".." && !relative.starts_with("../") && !jangseung_guard::node_path::is_absolute(&relative));
        return inside.then_some(relative);
    }
    Some(value.to_owned())
}

/// `clipToolInput`: 세션 기록에는 무엇을 했는지만 남긴다. 글 값은 2000자(UTF-16 코드 단위)까지, 객체가 아니면 빈 객체
fn clip_tool_input(input: Option<&JsValue>) -> JsValue {
    let Some(JsValue::Obj(record)) = input else { return JsValue::Obj(JsObject::new()) };
    let mut clipped = JsObject::new();
    for (key, value) in record.entries_js_order() {
        let next = match value {
            JsValue::Str(text) => JsValue::Str(super::terminal_prompt::clip_text(text, TOOL_INPUT_CLIP)),
            other => other.clone(),
        };
        clipped.set(key, next);
    }
    JsValue::Obj(clipped)
}

// ───────────────────────── 호스트·효과 ─────────────────────────

/// 쓰기 직전이 세션에서 읽는 것(`PromptHost`에 더해). 모두 기다리지 않는다
pub trait PreToolHost: PromptHost {
    /// `session.terminalLabel`
    fn label(&self) -> Option<String>;
    /// `terminalCliKind(session)`
    fn cli_kind(&self) -> String;
    /// `session.snapshot.workDir`
    fn work_dir(&self) -> Result<String, String>;
    /// `${maxTurnsFor(session.project) ?? 0}`: 턴 상한 글에 들어가는 수
    fn max_turns_text(&self) -> String;
    /// `session.terminalUsageSilent === true`
    fn usage_silent(&self) -> bool;
    /// `session.terminalUsageSilent = true`
    fn set_usage_silent(&self);
    /// 세션 중지 신호가 섰는가(`session.stop.signal.aborted`)
    fn session_stopped(&self) -> bool;
    /// 세션 중지 신호가 서면 끝나는 Future
    fn stopped(&self) -> BoxFut<'_, ()>;
}

/// 쓰기 직전이 기다리는 것(`PromptEffects`에 더해: 실행 열기가 쓰는 Git 맞추기·지문·감시 읽기, 변경 목록)
pub trait PreToolEffects: PromptEffects {
    /// `terminalVerification(session, run)`: 이 실행의 변경 전 기준(실행마다 한 번, 실패하면 버려 다음에 다시)
    fn verification<'a>(&'a self, run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<Verification>, VerificationError>>;
    /// `workspace.pinBeforeWrite(relative)`. 던지지 않는다(고정하지 못해도 도구를 막지 않는다, Node와 같다)
    fn pin<'a>(&'a self, verification: &'a Verification, file: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async move { verification.workspace.pin_before_write(file).await })
    }
}

// ───────────────────────── 사실 ─────────────────────────

/// `terminalRunForWork`의 결과: 실행을 얻었거나 바쁘다
pub(super) enum Access {
    Got(Arc<ActiveRun>),
    Busy(String),
}

/// 읽은 사실과 거절할 때 쓸 글
pub(super) struct Read {
    pub(super) facts: PreToolFacts,
    pub(super) texts: Vec<(&'static str, String)>,
}

fn texts_json(texts: &[(&'static str, String)]) -> String {
    let pairs: Vec<(&str, Option<JsValue>)> = texts.iter().map(|(kind, text)| (*kind, Some(JsValue::str(text.clone())))).collect();
    jangseung_guard::js_json::to_native(&object(pairs))
}

pub(super) fn deny_text(kind: DenyKind, texts: &[(&'static str, String)]) -> Result<String, String> {
    pretool_deny_text(kind.as_str(), &texts_json(texts), READ_ONLY_MARK)
}

/// `terminalPreToolFacts`: **한 줄로** 읽는다(기다림이 없다). 토큰 한도 글은 파일을 읽는다(읽지 못하면 `Err`)
pub(super) fn read_facts(host: &dyn PreToolHost, usage: &dyn UsageSource, access: &Access, read_tool: bool) -> Result<Read, String> {
    let budget = budget_message(host, usage)?;
    let mut texts: Vec<(&'static str, String)> = Vec::new();
    if let Some(text) = &budget {
        texts.push(("budget", format!("[jangseung] {text}")));
    }
    let run_host: &dyn RunHost = host;
    let run = match access {
        Access::Busy(text) => {
            texts.push(("busy", text.clone()));
            return Ok(Read {
                facts: PreToolFacts { read_tool, budget: budget.is_some(), access: RunAccess::Busy, read_only: false, limit: Limit::None, out_of_scope: false, closed: false },
                texts,
            });
        }
        Access::Got(run) => run,
    };
    // 한도에 닿은 실행의 쓰기 도구를 거절하는 글(`terminalRunLimitDeny`)
    let (read_only, limit_reason, limit_kind, usage_incomplete, by) = {
        let state = run.terminal();
        (state.read_only, state.limit_reason, state.limit_kind, state.usage_incomplete, run.by.clone())
    };
    if limit_reason == Some("max_turns") {
        texts.push(("max_turns", format!("[jangseung] 턴 상한({})에 닿았습니다. 지금까지 한 것을 정리하고 턴을 끝내세요", host.max_turns_text())));
    }
    // 토큰 한도로 멈춘 실행의 쓰기 도구를 거절하는 글(`terminalRunLimitDeny`의 budget 갈래). 한도 종류(`limit_kind`)는 텔레메트리 처리기가 세운다(H7, ADR-290).
    // 종류가 없으면 글을 지어 내지 않는다: 코어가 `pretool_deny_text`의 "판정하지 못해 막았습니다"로 막는다
    if limit_reason == Some("budget") {
        if let Some(kind) = limit_kind {
            let session_limit = host.session_token_limit()?;
            let get = |name: &str| run_host.env_var(name);
            let why = limit_reason_text(kind, &get, by.as_deref(), session_limit)?;
            texts.push(("run_budget", format!("[jangseung] {why} 파일을 바꾸거나 명령을 돌리는 도구를 쓰지 않았습니다. 턴을 끝내세요")));
        }
    }
    let mut limit = limit_reason.map_or(Limit::None, Limit::parse);
    if limit == Limit::None {
        let silent = usage_silent_now(host, run);
        // 읽지 못한 호출이 있었고 토큰 한도가 있으면 토큰 한도를 확인할 수 없다(ADR-216). 턴만 있는 세션은 센 턴으로 계속 본다
        let get = |name: &str| run_host.env_var(name);
        let token_limited = host.session_token_limit()?.is_some() || user_limit_setting(&get, by.as_deref())?.is_some();
        if usage_unverifiable(silent, usage_incomplete, token_limited) {
            limit = Limit::Unknown;
            texts.push(("unknown", (if silent { TERMINAL_USAGE_SILENT_DENY } else { TERMINAL_USAGE_UNREADABLE_DENY }).to_owned()));
        }
    }
    // 닫기를 시작했거나 중단 신호가 올랐다(기다리는 사이 위반·취소·CLI 종료·세션 멈춤). 닫힘을 놓치는 쪽이 여는 쪽이라 신호를 모두 본다(위 4)
    let closed = run_host.state().terminal_run_closed(run.ticket) || host.session_stopped() || run.cancel.is_cancelled() || run.deadline.is_cancelled() || !run_host.still_current();
    Ok(Read {
        facts: PreToolFacts { read_tool, budget: budget.is_some(), access: RunAccess::Got, read_only, limit, out_of_scope: false, closed },
        texts,
    })
}

/// `terminalUsageSilent(session, run)`: 이 실행의 사용량 소식이 끊겼는가. 한 번 끊김을 본 세션은 소식이 올 때까지 다음 실행에도 이어 막는다
fn usage_silent_now(host: &dyn PreToolHost, run: &ActiveRun) -> bool {
    let (telemetry_seen, write_hooks, opened_ms) = {
        let state = run.terminal();
        (state.telemetry_seen, state.write_hooks, state.opened_ms)
    };
    let elapsed = i64::try_from((host as &dyn RunHost).now_ms()).unwrap_or(i64::MAX).saturating_sub(i64::try_from(opened_ms).unwrap_or(0));
    let silent = decide_silence(&SilenceFacts { cli_sends_usage: host.cli_kind() == "claude", telemetry_seen, write_hooks, elapsed_ms: elapsed, silent_before: host.usage_silent() }) == Silence::Silent;
    if silent {
        host.set_usage_silent();
    }
    silent
}

/// 거절하는 판정이면 그 글. 허용이면 `None`
pub(super) fn denial(read: &Read) -> Result<Option<String>, String> {
    match decide_pre_tool(&read.facts) {
        PreToolDecision::Allow => Ok(None),
        PreToolDecision::Deny(kind) => deny_text(kind, &read.texts).map(Some),
    }
}

/// **최종 판정**: 기다림이 없다. 마지막 `await` 바로 뒤에서 불러 그 값을 곧바로 돌려준다(위 "최종 허용")
pub(super) fn final_decision(host: &dyn PreToolHost, usage: &dyn UsageSource, run: &Arc<ActiveRun>, read_tool: bool) -> Result<Option<String>, String> {
    denial(&read_facts(host, usage, &Access::Got(run.clone()), read_tool)?)
}

/// `terminalRunForWork`: 열린 실행이 있으면 그것, 바쁘면 바쁨 글, 아니면 요청 없이 실행을 연다(`fromPrompt:false`).
/// 열기는 점유를 잡은 뒤 Git 맞추기(`realign_git`)를 거친다: 에이전트가 이미 `git commit`으로 HEAD를 옮겼다면 열지 않고 바쁨 글로 거절한다(#1300 댓글 5)
pub(super) async fn run_for_work(host: &dyn PreToolHost, effects: &dyn PreToolEffects) -> Result<Access, String> {
    let run_host: &dyn RunHost = host;
    if let Some(run) = open_terminal_run(run_host) {
        return Ok(Access::Got(run));
    }
    if let Some(busy) = terminal_busy(run_host) {
        return Ok(Access::Busy(busy));
    }
    let label = host.label().unwrap_or_else(|| TERMINAL_FALLBACK_REQUEST.to_owned());
    match begin_terminal_run(run_host, effects, &label, BeginOptions { from_prompt: false, read_only: None }).await.map_err(run_error)? {
        Begun::Opened(run) => Ok(Access::Got(run)),
        Begun::Busy(text) => Ok(Access::Busy(text)),
    }
}

fn denied(text: String) -> Result<PreToolOutcome, String> {
    Ok(PreToolOutcome { deny: Some(text), message: None })
}

/// `terminalToolDecision`. 호출자가 세션을 읽을 수 있는지(`terminalSession`)를 먼저 확인했다. 허용은 `PreToolOutcome::default()`다.
/// 세션·한도·기준을 읽지 못하면 `Err`다(관문이 막는 답을 낸다)
pub async fn pre_tool_decision(host: Arc<dyn PreToolHost>, effects: Arc<dyn PreToolEffects>, usage: Arc<dyn UsageSource>, input: PreToolInput) -> Result<PreToolOutcome, String> {
    let run_host: &dyn RunHost = &*host;
    // 이 엔진은 `claude`만 연다(위 2). 다른 CLI는 읽기 도구도 허용하지 않는다
    let kind = host.cli_kind();
    if kind != "claude" {
        return Err(format!("{kind} CLI의 쓰기 직전 판정은 이 엔진이 옮기지 않았습니다"));
    }
    // 훅이 왔다는 것은 CLI가 움직인다는 뜻이다(입력창 신호를 거두고 정체 감시의 활동을 갱신한다)
    note_terminal_busy(run_host);
    if let Some(running) = open_terminal_run(run_host) {
        note_terminal_activity(run_host, &running);
    }
    let tool = input.tool.as_str();
    // 파일을 바꾸지 않는 도구는 기다릴 것이 없다. 열린 것은 이 칸뿐이다. 이름 대조는 코어가 한다(정확 일치, 모르는 이름은 바꾸는 도구)
    let read_tool = is_read_tool(CliKind::Claude, tool);
    if read_tool {
        return Ok(PreToolOutcome::default());
    }
    // 토큰 한도를 이미 넘었으면 새 실행을 열지 않고 막는다. 이 판정은 실행을 열기 전이라 한도 말고는 모르는 사실이 없다(나머지는 허용 쪽 값). 거절만 최종이다
    let budget = budget_message(&*host, &*usage)?;
    let mut early_texts: Vec<(&'static str, String)> = Vec::new();
    if let Some(text) = &budget {
        early_texts.push(("budget", format!("[jangseung] {text}")));
    }
    let early = PreToolFacts { read_tool, budget: budget.is_some(), access: RunAccess::Got, read_only: false, limit: Limit::None, out_of_scope: false, closed: false };
    if let PreToolDecision::Deny(kind) = decide_pre_tool(&early) {
        return denied(deny_text(kind, &early_texts)?);
    }
    let access = run_for_work(&*host, &*effects).await?;
    // 쓰기 훅을 센다(ADR-213, U2)
    if let Access::Got(run) = &access {
        let mut state = run.terminal();
        state.write_hooks = state.write_hooks.saturating_add(1);
    }
    // 앞의 판정(샌드박스를 켤지 말지): 이 판정의 허용은 최종이 아니다
    let before = read_facts(&*host, &*usage, &access, read_tool)?;
    if let Some(text) = denial(&before)? {
        return denied(text);
    }
    let run = match access {
        Access::Got(run) => run,
        Access::Busy(text) => return denied(text),
    };
    // b-studio 도구는 도구 서버 쪽에서 호출과 결과를 함께 남긴다
    if !tool.is_empty() && !tool.starts_with(OWN_TOOL_PREFIX) {
        let call = object(vec![("type", Some(JsValue::str("tool_call"))), ("name", Some(JsValue::str(tool))), ("input", Some(clip_tool_input(input.tool_input.as_ref())))]);
        run_host.emit(&object(vec![("type", Some(JsValue::str("agent"))), ("runId", Some(JsValue::str(run.id.clone()))), ("event", Some(call))]));
    }
    let signal_aborted = || host.session_stopped() || run.cancel.is_cancelled();
    // 변경 전 기준. 신호가 서면 기다리던 일을 놓는다(일 자체는 실행의 자리에서 계속되거나 멈춘다)
    let built = tokio::select! {
        biased;
        () = host.stopped() => Err(VerificationError::failed(TERMINAL_RUN_CLOSED_DENY)),
        () = run.cancel.cancelled() => Err(VerificationError::failed(TERMINAL_RUN_CLOSED_DENY)),
        built = effects.verification(&run) => built,
    };
    let verification = match built {
        Ok(verification) => verification,
        Err(error) => {
            if signal_aborted() || error.aborted {
                return denied(TERMINAL_RUN_CLOSED_DENY.to_owned());
            }
            // 변경 전 기준을 잡지 못했으면 바꾸게 두지 않는다. 두면 그 변경은 기준 없이 바뀐 것이 되어, 나중에 잡는 기준에 섞여 들어간다(계약을 깨는 변경이 "원래 그랬던 것"이 된다).
            // 켜지지 않는 원인이 프로젝트의 파일이면 사람이 터미널의 셸에서 직접 고친다
            let deny = format!("[jangseung] 샌드박스를 준비하지 못해 파일을 바꿀 수 있는 도구를 막았습니다: {}\n원인을 고친 뒤 다시 시도하세요. 터미널의 셸에서 사람이 직접 고칠 수 있습니다.", error.message);
            run_host.emit(&agent_warning(&run.id, &deny));
            return denied(deny);
        }
    };
    // 켜기가 끝난 직후에 한 번 본다: 이미 거절할 것이면 보호 경로를 고정하지 않는다
    if let Some(text) = final_decision(&*host, &*usage, &run, read_tool)? {
        return denied(text);
    }
    // 이 도구가 바꿀 파일 중 보호 경로의 내용을 이 실행에서 처음 쓰기 직전에 고정한다(이슈 #992). 경로가 없는 도구(Bash 등)로 바뀐 파일은 고정값이 없어 바뀐 것으로 남는다.
    // 고정하지 못해도 도구를 막지 않는다(`pin`은 던지지 않는다). 파일 이름을 알 수 없으면(`None`) 아무것도 고정하지 않는다
    let work_dir = host.work_dir()?;
    for file in tool_file_paths(tool, input.tool_input.as_ref()).unwrap_or_default() {
        if let Some(relative) = terminal_relative_path(&file, &work_dir) {
            if !relative.is_empty() {
                effects.pin(&verification, &relative).await;
            }
        }
    }
    // 고정하는 사이에도 바뀔 수 있다. 허용은 **마지막 기다림 바로 뒤의 이 판정**이고, 이 아래에는 `await`가 없다
    match final_decision(&*host, &*usage, &run, read_tool)? {
        Some(text) => denied(text),
        None => Ok(PreToolOutcome::default()),
    }
}

// ───────────────────────── 엔진 연결 ─────────────────────────

impl PreToolHost for EngineRunHost {
    fn label(&self) -> Option<String> {
        self.boot().terminal_label()
    }

    fn cli_kind(&self) -> String {
        EngineRunHost::cli_kind(self).to_owned()
    }

    fn work_dir(&self) -> Result<String, String> {
        match self.with_snapshot(|snapshot| snapshot.prop("workDir").and_then(JsValue::as_str).map(str::to_owned)) {
            Some(Some(dir)) if !dir.is_empty() => Ok(dir),
            _ => Err("세션의 작업 복사본 위치를 읽지 못했습니다".to_owned()),
        }
    }

    fn max_turns_text(&self) -> String {
        let project = self.boot().project();
        let turns = project.prop("spec").and_then(|spec| spec.prop("workflow")).and_then(|workflow| workflow.prop("maxTurns"));
        match turns {
            None | Some(JsValue::Null) => "0".to_owned(),
            Some(value) => value.to_js_string(),
        }
    }

    fn usage_silent(&self) -> bool {
        self.boot().usage_silent()
    }

    fn set_usage_silent(&self) {
        self.boot().set_usage_silent(true);
    }

    fn session_stopped(&self) -> bool {
        self.boot().is_cancelled()
    }

    fn stopped(&self) -> BoxFut<'_, ()> {
        Box::pin(async move { self.boot().stop_signal().cancelled().await })
    }
}

/// 진짜 세션의 기다리는 효과: 요청 시작과 같은 저장소·Git 맞추기·지문(`EnginePromptEffects`)에 변경 전 기준과 보호 경로 고정을 더한다
pub struct EnginePreToolEffects {
    inner: EnginePromptEffects,
    app: Arc<super::serve::EngineApp>,
    id: String,
}

impl EnginePreToolEffects {
    pub fn new(app: Arc<super::serve::EngineApp>, boot: Arc<LiveBoot>, shared: super::serve::Shared, id: &str, watches: Option<Arc<super::terminal_watch::WatchRegistry>>) -> Self {
        EnginePreToolEffects { inner: EnginePromptEffects::new(boot, shared, id, watches), app, id: id.to_owned() }
    }
}

impl RunEffects for EnginePreToolEffects {
    fn relaying(&self) -> BoxFut<'_, Result<(), String>> {
        self.inner.relaying()
    }

    fn realign_git(&self) -> BoxFut<'_, Result<(), String>> {
        self.inner.realign_git()
    }

    fn save_local_edits(&self) -> BoxFut<'_, Result<Option<JsValue>, String>> {
        self.inner.save_local_edits()
    }

    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        self.inner.pending_fingerprint()
    }

    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>> {
        self.inner.live_watch_violation()
    }
}

impl PromptEffects for EnginePreToolEffects {
    fn changes_outside_tools(&self) -> BoxFut<'_, Result<bool, String>> {
        self.inner.changes_outside_tools()
    }
}

impl PreToolEffects for EnginePreToolEffects {
    fn verification<'a>(&'a self, run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<Verification>, VerificationError>> {
        Box::pin(async move { self.app.terminal_verification(&self.id, run).await })
    }
}
