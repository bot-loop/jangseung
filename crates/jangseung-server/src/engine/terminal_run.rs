//! 터미널 실행 상태와 실행 열기(H2, ADR-281, #1609). `apps/studio/lib/server/sessions.ts`의 `ActiveRun`·`TerminalRunState`·`session.run`과 `beginTerminalRun`의 단계 순서를 옮겼다.
//! **어디에도 잇지 않았다**: `stop_run`의 "터미널 실행" 빈 단계도 채우지 않았다(닫기·되돌리기는 턴 끝 조각 H6). 시험만 이 모듈을 부른다.
//!
//! 효과는 trait으로 받는다. 세션에 묶인 동기 효과(점유 표, 스냅샷 거울, 이벤트, 환경 값)는 `RunHost`, 기다리는 효과(Git 맞추기, 읽기만 지문, 감시 위반 읽기)는 `RunEffects`다.
//! 지문은 H1(작업 복사본 변경 읽기), 변경 전 기준은 H4가 만든다. 이 모듈은 그 값을 만드는 쪽을 모르고, 실행마다 한 번·실패하면 버리는 자리(`ensure_verification`)만 준다.
//!
//! # 동시성
//! Node는 한 스레드라 "확인하고 잡기" 사이에 끼는 것이 없다. 이 엔진은 같은 세션의 훅이 진짜 동시에 온다.
//! - 점유는 수명 코어(`SessionState::begin_terminal_run`)가 **한 잠금 아래서** 확인하고 잡는다. 이 모듈은 확인과 잡기를 따로 하지 않는다(`terminal_busy`는 읽기만 하는 길이고 잡지 않는다).
//! - 열린 실행(`session.run`)은 준비가 끝난 **뒤에** 붙인다(준비 중에 온 다른 훅은 점유가 잡혀 있어 바쁨을 본다). 붙이는 순서는 "붙이기 → 점유 재확인 → 이벤트"다.
//!   Node는 "재확인 → 붙이기"였고 사이에 기다림이 없어 안전했다. 여기서는 그 사이에 멈추기가 점유를 비울 수 있어, 붙인 **뒤에** 다시 본다.
//!   점유를 잃었으면 붙인 것을 떼고 "중지되어" 거절한다. 이벤트는 재확인을 통과한 뒤에만 낸다.
//! - 붙이기·재확인·이벤트·거울은 `RunSlot`의 잠금 하나 아래서 `await` 없이 한다. 멈추기 쪽(H6)이 열린 실행을 가져갈 때 같은 잠금을 잡으면
//!   "붙기 전이라 못 봤는데 점유는 이미 비었다"와 "붙은 뒤라 닫는다" 둘 중 하나만 일어난다.
//! - 잠금 순서(엔진 전체, #1849): `RunSlot` 잠금 → (`run.terminal()` | 세션 표 잠금) → 잎 잠금(수명 코어, `LiveBoot`의 기억들, 터미널 칸). `run.terminal()`과 세션 표 잠금은 서로 겹쳐 잡지 않는다.
//!   표 잠금이나 `run.terminal()`을 쥔 채 `RunSlot`을 잡지 않는다. 열기가 `RunSlot`을 쥔 채 표를 잡으므로(재확인 `still_current`, `emit`, `mirror_busy`, `take_allow_check_changes_next`)
//!   반대로 잡는 쪽과 겹치면 서로 기다려 멈춘다(에이전트 목록 `agents_overview::collect`가 그랬다). 잎 잠금을 쥔 채로는 이 순서의 다른 잠금(`RunSlot`·`run.terminal()`·세션 표)을 잡지 않는다.
//!
//! # 실패·패닉·Future 버림
//! 점유를 잡은 뒤의 모든 길은 `Rollback` 보호자 하나가 맡는다. 오류 반환, 패닉, Future 버림에서 `Drop`이 (1) 붙인 실행을 떼고 (2) 그 표로 점유를 풀고 (3) 거울을 맞춘다.
//! 성공해서 열린 실행을 돌려줄 때만 보호자를 푼다. Node와 다른 점: Node는 Future(Promise)가 버려져도 끝까지 돈다. 여기서는 버리면 **되돌린다**(반쯤 열린 채 남지 않는다).
//! 끝까지 돌릴지(`tokio::spawn`)는 이 함수를 부르는 처리기(H3)가 정한다.
//!
//! 이 모듈의 판정마다 막는 쪽/여는 쪽: `check_eligibility`(실험 경로 거절)와 점유는 **막는 쪽**이다. 모르는 입력은 거절한다. 여는 쪽(허용 목록)은 없다.

use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use jangseung_guard::js_json::{self, object, JsValue};
use jangseung_guard::model_router::classify_task;
use jangseung_io::container_verify::Cancel;
use jangseung_session::claim::Ticket;
use jangseung_session::status::SessionState;
use jangseung_session::terminal::classify::is_read_only_prompt;
use jangseung_session::terminal::prompt::takes_check_changes;
use jangseung_session::terminal::usage::{decide_stall, stall_interval_ms, StallFacts, StallStep};
use jangseung_session::terminal_text::terminal_stall_message;
use tokio::sync::OnceCell;

use super::boot_run::LiveBoot;
use super::cleanup::iso_now;
use super::create::TerminalMode;
use super::create_run::CatchPanic;
use super::serve::{locked, EngineApp, Shared, State};
use super::terminal_core::{BoxFut, TerminalCore};
use super::terminal_hooks::terminal_cli_kind;
use super::terminal_telemetry::{RunLedger, RunUsage};
use super::terminal_verification::{Verification, VerificationError};
use super::workdir::new_session_id;
use crate::auth::Env;

/// `TERMINAL_FALLBACK_REQUEST`: 요청 글 없이 도구가 여는 실행의 이름(H5가 쓴다)
pub const TERMINAL_FALLBACK_REQUEST: &str = "터미널에서 이어진 작업";
/// 정체 감시 기본 시간(초)
pub const TERMINAL_STALL_DEFAULT_SECONDS: f64 = 120.0;
/// 정체 재촉 상한의 기본값과 최댓값
pub const TERMINAL_STALL_NUDGE_DEFAULT_MAX: u32 = 1;
pub const TERMINAL_STALL_NUDGE_LIMIT: u32 = 5;

/// 준비(Git 맞추기)가 실패했을 때 요청을 거절하는 글의 머리(뒤에 오류 글이 붙는다)
const PREPARE_FAILED: &str = "[jangseung] 스튜디오 밖에서 바꾼 파일을 체크포인트로 남기지 못해 요청을 시작하지 않았습니다: ";
/// 기다리는 사이 점유를 잃었다(멈추기가 비웠다)
pub const STOPPED_BEFORE_OPEN: &str = "[jangseung] 세션이 중지되어 요청을 시작하지 않았습니다.";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ───────────────────────── 실험 경로 거절(E3·E5) ─────────────────────────

/// 이 엔진이 만들지 않는 세션을 가려내는 사실. 모르거나 하나라도 어긋나면 거절한다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EligibilityFacts {
    /// 이 컴퓨터 방식 터미널(컨테이너 방식이 아니다)
    pub host_mode: bool,
    /// 세션의 백엔드(`claude-code`만 연다)
    pub backend: String,
    /// 내 폴더 방식(`snapshot.workspace === 'local'`)
    pub workspace_local: bool,
    /// 쓰기 범위가 걸린 세션(카드 맥락, 작업 분해 레인)
    pub scope_bound: bool,
}

/// 실험 경로는 열지 않고 `Err`로 닫는다(E5). 다른 러너는 설정 쓰기 거절 다섯 개를, 컨테이너 방식은 `/workspace` 경로 규칙을, 쓰기 범위가 걸린 세션(E3)은 범위 검사를 옮기지 않았다.
/// 내 폴더 방식은 연다(ADR-360): 직접 수정 저장·에이전트 변경 기억·되돌리기(ADR-353), 켜기·폴더 변경 알림(ADR-355), 작업 트리를 사용자 폴더로 읽는 자리(`LiveBoot::work_tree`·`checked_repo`)를 옮겼다.
/// 사용자 폴더 자리가 만들 때와 다르면 여는 쪽(`terminal_open`)이 409로 거절한다. 막는 쪽: 모르면 거절한다
pub fn check_eligibility(facts: &EligibilityFacts) -> Result<(), String> {
    if facts.backend != "claude-code" {
        return Err(format!("{} 백엔드의 터미널 실행은 이 엔진이 열지 않습니다(claude-code만 엽니다)", facts.backend));
    }
    if !facts.host_mode {
        return Err("컨테이너 방식의 터미널 실행은 이 엔진이 열지 않습니다".to_owned());
    }
    if facts.scope_bound {
        return Err("쓰기 범위가 걸린 세션의 터미널 실행은 이 엔진이 열지 않습니다(범위 검사를 옮기지 않았습니다)".to_owned());
    }
    Ok(())
}

// ───────────────────────── 환경 값(정체 감시) ─────────────────────────

fn digits_only(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn env_trimmed(get: &dyn Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    get(name).map(|value| jangseung_guard::js::trim(&value).to_owned()).filter(|value| !value.is_empty())
}

/// `terminalStallMs()`: 정체로 볼 시간(ms). 비었으면 120초, 양의 정수가 아니면 던진다(`Err`, Node는 `StudioError(500)`)
pub fn terminal_stall_ms(get: &dyn Fn(&str) -> Option<String>) -> Result<u64, String> {
    let Some(value) = env_trimmed(get, "JANGSEUNG_TERMINAL_STALL_SECONDS") else { return Ok((TERMINAL_STALL_DEFAULT_SECONDS * 1000.0) as u64) };
    let seconds = if digits_only(&value) { value.parse::<f64>().ok() } else { None };
    match seconds {
        Some(seconds) if seconds > 0.0 => Ok((seconds * 1000.0) as u64),
        _ => Err(format!("JANGSEUNG_TERMINAL_STALL_SECONDS는 양의 정수여야 합니다 (지금 값: {value})")),
    }
}

/// `terminalStallNudgeMax()`: 0이면 꺼짐. 모르는 값은 던진다
pub fn terminal_stall_nudge_max(get: &dyn Fn(&str) -> Option<String>) -> Result<u32, String> {
    let on = env_trimmed(get, "JANGSEUNG_TERMINAL_STALL_NUDGE");
    let Some(on) = on else { return Ok(0) };
    if on == "0" {
        return Ok(0);
    }
    if on != "1" {
        return Err(format!("JANGSEUNG_TERMINAL_STALL_NUDGE는 1(켬) 또는 0(끔)이어야 합니다 (지금 값: {on})"));
    }
    let Some(max) = env_trimmed(get, "JANGSEUNG_TERMINAL_STALL_NUDGE_MAX") else { return Ok(TERMINAL_STALL_NUDGE_DEFAULT_MAX) };
    let parsed = if digits_only(&max) { max.parse::<f64>().ok() } else { None };
    match parsed {
        Some(number) if number > 0.0 && number <= f64::from(TERMINAL_STALL_NUDGE_LIMIT) => Ok(number as u32),
        _ => Err(format!("JANGSEUNG_TERMINAL_STALL_NUDGE_MAX는 1 이상 {TERMINAL_STALL_NUDGE_LIMIT} 이하의 정수여야 합니다 (지금 값: {max})")),
    }
}

// ───────────────────────── 실행 상태 ─────────────────────────

/// `TerminalRunState` 가운데 실행을 열 때 정해지거나 훅이 바꾸는 값. 게이트(`gate`·`gateRepeat`)·`committedSha`·`lastFeedback`처럼 턴 끝이 채우는 것은 `Option`으로 둔다
#[derive(Debug, Clone, PartialEq)]
pub struct TerminalRunState {
    /// 체크포인트 제목의 바탕이 되는 첫 요청
    pub request: String,
    /// 사람이 켜 둔 확인 선언 변경 허용을 이 실행이 가져갔다
    pub allow_check_changes: bool,
    /// 읽기만 요청이다. 한 번 켜지면 실행이 닫힐 때까지 꺼지지 않는다
    pub read_only: bool,
    /// 읽기만이 앞선 변경이 있는 실행에 이어 켜졌다(H3가 켠다). 한번 켜지면 그대로다
    pub read_only_after_work: bool,
    /// 읽기만 실행이 열릴 때 잡은 작업 복사본의 지문
    pub read_only_fingerprint: Option<String>,
    pub started: Instant,
    pub committed_sha: Option<String>,
    /// 게이트 밖의 이유로 돌려보낸 횟수
    pub unsettled_attempts: u32,
    /// 같은 게이트 실패가 이어지는 중인지의 기억(`gateRepeat`, #1816). 알림에만 쓴다. 실행이 닫히면 실행과 함께 사라진다
    pub gate_repeat: Option<super::gate_repeat_note::GateRepeatState>,
    /// 턴 끝 검증이 도는 중이다
    pub checking: bool,
    /// 감시가 찾은 위반(턴 끝이 실패로 닫는다)
    pub violation: Option<String>,
    pub last_feedback: Option<String>,
    /// 턴 끝이 검증 게이트를 세웠다(`state.gate !== undefined`, `finishTerminalTurn`이 변경 전 기준에서 꺼낸 게이트를 걸 때). 변경 전 기준이 만들어졌다는 것(`verification_started`)과 다르다:
    /// 쓰기를 한 번 허용한 실행이 모두 "게이트까지 간" 것으로 관측에 남지 않게 한다. 쓰는 쪽은 H6이다(이 조각은 자리만 둔다)
    pub gate_reached: bool,
    /// 게이트가 센 실패 횟수를 읽는 자리(`state.gate.attempts`, `turnEndFacts`의 `gateAttempts`). 게이트는 `Clone`·`PartialEq`가 아니라 상태에 담지 못해 값으로 둔다. 쓰는 쪽은 H6이다
    pub gate_attempts: u32,
    /// 이 실행에 붙은 모델 호출 수
    pub model_calls: u32,
    /// 마지막으로 훅 호출이나 텔레메트리가 온 시각(ms)
    pub last_activity_ms: u64,
    pub stall_notified: bool,
    pub stall_nudge_max: u32,
    pub stall_nudges_sent: u32,
    pub stall_nudge_busy: bool,
    pub cli_at_input: bool,
    /// 사람의 답을 기다리는 창이 열린 시각(ms)
    pub human_prompt_at: Option<u64>,
    /// 이 실행을 요청 훅이 아니라 도구 호출이 열었다
    pub opened_by_tool: bool,
    pub opened_ms: u64,
    pub telemetry_seen: bool,
    pub usage_incomplete: bool,
    /// 이 실행이 열린 뒤 온 쓰기 도구 훅의 수
    pub write_hooks: u32,
    /// 한도에 닿아 쓰기 도구를 거절하는 중이다(`max_turns`·`budget`)
    pub limit_reason: Option<&'static str>,
    /// 토큰 한도로 멈출 때 어느 한도인지(`run.limitKind`: `session`·`user`·`usage_unreadable`). `limit_reason`이 `budget`일 때만 선다(H7, ADR-290)
    pub limit_kind: Option<&'static str>,
    /// 멈춘 까닭(`run.stopReason`). 토큰 한도로 멈추면 `budget`이다. 닫는 쪽(H6)이 읽는다
    pub stop_reason: Option<&'static str>,
    /// 중단 신호에 싣는 글(`limitAbortMessage`). 이 엔진의 취소 신호는 글을 싣지 못해 여기에 둔다. 닫는 쪽(H6)이 읽는다
    pub abort_message: Option<String>,
    /// 이 실행의 사람 몫 원장(`run.userLedger`, ADR-209): 더하려 한 양과 저장을 마친 양
    pub user_ledger: Option<RunLedger>,
    /// 이 실행에 붙은 사용량의 합(`run.terminalUsage`). 닫을 때 `run_finished`의 사용량·지표에 실린다(H6)
    pub terminal_usage: RunUsage,
}

/// 변경 전 기준(H4e의 `Verification`). 실행마다 한 번 만들고, 실패하면 버려 다음에 다시 만든다. 구체 형이라 `downcast`가 없다:
/// 형이 안 맞아 "기준이 있다"로 잘못 읽히는 길이 없다(ADR-287)
pub type Verified = Arc<Verification>;

struct Attempt {
    cell: OnceCell<Result<Verified, VerificationError>>,
}

#[derive(Default)]
struct VerificationSlot {
    attempt: Mutex<Option<Arc<Attempt>>>,
}

/// `ActiveRun`(`session.run`). 터미널 실행은 항상 `terminal` 상태를 가진다
pub struct ActiveRun {
    pub id: String,
    /// 수명 코어의 점유 표. 이 실행이 잡은 점유를 이 표로만 푼다
    pub ticket: Ticket,
    pub started_at: String,
    /// 사용자의 취소와 닫기가 올린다. `Arc`인 까닭: 게이트 호스트(`GateSignals`)가 **같은 신호**를 쥔다(H6e-1). 복사본을 만들어 전달하면 신호가 서고 복사본이 설 때까지 틈이 생긴다
    pub cancel: Arc<Cancel>,
    /// 턴 끝 검증의 시간 상한이 지났을 때 서는 신호(`cancel`과 같은 까닭으로 `Arc`)
    pub deadline: Arc<Cancel>,
    pub base_tokens: Option<JsValue>,
    pub by: Option<String>,
    terminal: Mutex<TerminalRunState>,
    /// 도구 호출과 턴 끝 검증을 한 줄로 세운다(`serialQueue`)
    pub serial: tokio::sync::Mutex<()>,
    verification: VerificationSlot,
    /// 도구 결과 캐시(`ToolContext.toolResults`). 실행마다 하나다: 새 실행은 빈 캐시로 시작하고 닫힌 실행의 것을 이어받지 않는다(H7b-2)
    tool_results: Mutex<jangseung_guard::tool_output::ToolResultCache>,
}

impl std::fmt::Debug for ActiveRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveRun").field("id", &self.id).field("ticket", &self.ticket).finish()
    }
}

impl ActiveRun {
    /// 이 실행의 터미널 상태(짧게 쥐고 놓는다. 쥔 채 기다리지 않는다)
    pub fn terminal(&self) -> MutexGuard<'_, TerminalRunState> {
        lock(&self.terminal)
    }

    /// 이 실행의 도구 결과 캐시(짧게 쥐고 놓는다. 쥔 채 기다리지 않는다)
    pub fn tool_results(&self) -> MutexGuard<'_, jangseung_guard::tool_output::ToolResultCache> {
        lock(&self.tool_results)
    }

    /// `terminalVerification`의 자리. 실행마다 한 번 만든다. 같이 부른 쪽은 한 시도를 기다려 같은 결과를 받는다.
    /// 실패(오류·패닉)하면 그 시도를 버리고 다음에 부를 때 다시 만든다. 부른 쪽이 모두 Future를 버리면 만들던 일은 멈추고 아무것도 남지 않는다(다음 호출이 처음부터 다시 한다).
    /// 실패한 시도의 결과를 기다리던 쪽은 모두 같은 오류를 받는다: 기준 없이 허용되는 길이 없다. 오류는 구조를 갖는다(`VerificationError`: 켜기 실패의 플랫폼 표시, 취소 여부)
    pub async fn ensure_verification<F, Fut>(&self, make: F) -> Result<Verified, VerificationError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Verified, VerificationError>> + Send,
    {
        let attempt = {
            let mut slot = lock(&self.verification.attempt);
            slot.get_or_insert_with(|| Arc::new(Attempt { cell: OnceCell::new() })).clone()
        };
        let result = attempt
            .cell
            .get_or_init(|| async {
                match CatchPanic::new(make()).await {
                    Ok(result) => result,
                    Err(()) => Err(VerificationError::failed("변경 전 기준을 만들다 비정상으로 끝났습니다")),
                }
            })
            .await
            .clone();
        if result.is_err() {
            let mut slot = lock(&self.verification.attempt);
            if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, &attempt)) {
                *slot = None;
            }
        }
        result
    }

    /// 변경 전 기준을 만들기 시작했는가(`state.verification !== undefined`): 만드는 중이거나 만들었다. 실패해 버린 시도는 없다.
    /// 읽기만이 앞선 변경이 있는 실행에 이어 켜졌는지 가를 때 쓴다(쓰기 훅을 지나 검증 상태가 세워졌다면 앞선 변경이 있다)
    pub fn verification_started(&self) -> bool {
        lock(&self.verification.attempt).is_some()
    }

    /// 지금 시도를 쥔 수(자리 하나 + 그 시도를 만들거나 기다리는 호출들). 시도가 없으면 0.
    /// 시험이 "둘째 호출이 첫 시도를 기다리기 시작했다"를 확인하는 데만 쓴다(#1622): 이 값으로 판정하지 않는다
    #[doc(hidden)]
    pub fn verification_holders(&self) -> usize {
        lock(&self.verification.attempt).as_ref().map_or(0, Arc::strong_count)
    }

    /// 지금 만들어 둔 기준이 있는가(시험·턴 끝이 읽는다). 만드는 중이거나 실패해 버린 것은 없다
    pub fn verification_ready(&self) -> bool {
        lock(&self.verification.attempt).as_ref().is_some_and(|attempt| matches!(attempt.cell.get(), Some(Ok(_))))
    }
}

/// 턴 끝(stop)이 실행을 닫았다는 표시(`session.terminalStopClosed`, #1804). 닫힌 실행이 읽기만이었으면 그 약속과 처음 지문을 그 뒤 실행 없이 온 stop이 이어받는다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopClosed {
    pub read_only: bool,
    pub read_only_after_work: bool,
    pub read_only_fingerprint: Option<String>,
}

/// `session.run`과 `session.runsStarted`. 세션마다 하나(`LiveBoot`가 쥔다)
#[derive(Default)]
pub struct RunSlot {
    run: Mutex<Option<Arc<ActiveRun>>>,
    started: AtomicU64,
    /// 턴 끝이 실행을 닫았다는 표시(#1804). 다음 실행이 열리면(`begin_terminal_run`이 붙일 때) 지운다. 남아 있어도 실행 없는 stop이 바뀐 파일을 한 번 볼 뿐이다
    stop_closed: Mutex<Option<StopClosed>>,
    /// 지금 판정 중인 stop의 수와 그 끝 알림(#1804). 실행 없는 stop은 이것만 기다린다: 판정 중인 stop이 실행을 닫으면 표시를 세우기 때문이다(다른 줄 서기는 기다리지 않는다)
    stop_judges: AtomicUsize,
    stop_judged: tokio::sync::Notify,
}

/// 판정 중인 stop 하나의 표. 떨어뜨리면(끝·패닉·Future 버림) 수를 내리고 기다리는 쪽을 깨운다
pub struct StopJudging<'a> {
    slot: &'a RunSlot,
}

impl Drop for StopJudging<'_> {
    fn drop(&mut self) {
        self.slot.stop_judges.fetch_sub(1, Ordering::SeqCst);
        self.slot.stop_judged.notify_waiters();
    }
}

impl RunSlot {
    /// 붙이기·재확인·이벤트를 한 번에 하려고 잠금을 직접 쥔다. 쥔 채 기다리지 않는다
    pub(super) fn lock(&self) -> MutexGuard<'_, Option<Arc<ActiveRun>>> {
        lock(&self.run)
    }

    /// 걸려 있는 실행(열렸는지는 묻지 않는다). 닫는 쪽(H6)이 쓴다
    pub fn current(&self) -> Option<Arc<ActiveRun>> {
        self.lock().clone()
    }

    /// 그 표의 실행이 걸려 있으면 뗀다
    pub fn clear_if(&self, ticket: Ticket) -> bool {
        let mut slot = self.lock();
        if slot.as_ref().is_some_and(|run| run.ticket == ticket) {
            *slot = None;
            return true;
        }
        false
    }

    /// `openTerminalRun`: 열려 있는 실행(점유가 이 실행의 표이고 단계가 진행이며 닫기를 시작하지 않았다). 수명 코어가 답한다
    pub fn open_run(&self, state: &SessionState) -> Option<Arc<ActiveRun>> {
        let run = self.current()?;
        state.terminal_run_open(run.ticket).then_some(run)
    }

    /// 체크포인트를 남기는 중인 실행(`savingTerminalRun`, H6d-1, 결정 D2): 슬롯의 실행이고 단계가 `저장 중`이며 닫기를 시작하지 않았다. 수명 코어가 한 자물쇠 아래서 답한다.
    /// 옛 코드는 저장 중 실행을 세션의 `run`에서 떼어 `terminalSaving`에 따로 쥐었다. 이 엔진은 실행을 슬롯에 둔 채 `set_phase(Saving)`만 한다. `open_run`은 `진행`만 열린 것으로 보므로 저장 중 실행은
    /// 열린 실행이 아니다. 닫기와 겹치면(`begin_terminal_close`가 먼저) 없다: 위반을 닫기가 시작된 실행의 것으로 적지 않는다. 표가 다르면(앞 실행) 없다
    pub fn saving_run(&self, state: &SessionState) -> Option<Arc<ActiveRun>> {
        let run = self.current()?;
        state.terminal_run_saving(run.ticket).then_some(run)
    }

    /// 지금까지 연 실행 수(`session.runsStarted`)
    pub fn started(&self) -> u64 {
        self.started.load(Ordering::SeqCst)
    }

    /// 턴 끝이 실행을 닫았다고 적는다(#1804). 실행의 줄(`serial`)을 쥔 채 부른다: 줄에 선 다른 stop이 이 표시를 본다
    pub fn note_stop_closed(&self, closed: StopClosed) {
        *lock(&self.stop_closed) = Some(closed);
    }

    /// 지금 표시(가져가지 않는다)
    pub fn stop_closed(&self) -> Option<StopClosed> {
        lock(&self.stop_closed).clone()
    }

    /// 표시를 지운다. 새 실행을 붙일 때와 실행 없는 stop이 바뀐 것이 없다고 본 때 부른다
    pub fn clear_stop_closed(&self) {
        *lock(&self.stop_closed) = None;
    }

    /// stop 하나가 판정을 시작한다(#1804). 돌려받은 표를 판정이 끝날 때까지 쥔다
    pub fn stop_judging(&self) -> StopJudging<'_> {
        self.stop_judges.fetch_add(1, Ordering::SeqCst);
        StopJudging { slot: self }
    }

    /// 판정 중인 stop이 모두 끝나기를 기다린다(#1804). 기다리는 사이 새로 시작한 판정도 기다린다
    pub async fn settled_stops(&self) {
        loop {
            let notified = self.stop_judged.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.stop_judges.load(Ordering::SeqCst) == 0 {
                return;
            }
            notified.await;
        }
    }

    /// 표시가 없을 때만 다시 세운다(검증할 실행을 열지 못한 stop이 되돌려 놓는다. 그 사이 새로 선 표시를 덮지 않는다)
    pub fn restore_stop_closed(&self, closed: StopClosed) {
        lock(&self.stop_closed).get_or_insert(closed);
    }
}

// ───────────────────────── 효과 ─────────────────────────

/// 세션에 묶인 동기 효과와 사실. 모두 기다리지 않는다(`RunSlot` 잠금 아래서 부르는 것이 있다)
pub trait RunHost: Send + Sync {
    fn state(&self) -> &SessionState;
    fn runs(&self) -> &RunSlot;
    fn eligibility(&self) -> EligibilityFacts;
    /// 이 호스트가 가리키는 세션이 지금도 표의 그 세션인가(지워졌거나 바뀌었으면 거짓). 점유 재확인과 함께 본다
    fn still_current(&self) -> bool;
    fn new_run_id(&self) -> Result<String, String>;
    fn env_var(&self, name: &str) -> Option<String>;
    fn now_ms(&self) -> u64;
    fn iso_now(&self) -> String;
    /// `session.snapshot.owner`와 `session.snapshot.tokens`
    fn owner(&self) -> Option<String>;
    fn tokens(&self) -> Option<JsValue>;
    /// `run_started`의 `backend`(`terminalRunBackend`)
    fn run_backend(&self) -> String;
    fn allow_check_changes_next(&self) -> bool;
    fn clear_allow_check_changes_next(&self);
    /// 켜 둔 확인 선언 변경 허용을 가져가고 지운다. 켜져 있었으면 참. 읽기와 지우기는 한 잠금 아래여야 한다(사이에 사람이 끄거나 켜는 요청이 끼지 않게, ADR-345).
    /// 기본 구현은 둘을 잇는다(시험용 호스트). 세션 표를 쓰는 호스트는 표 잠금 하나로 한다
    fn take_allow_check_changes_next(&self) -> bool {
        let armed = self.allow_check_changes_next();
        if armed {
            self.clear_allow_check_changes_next();
        }
        armed
    }
    /// `emit(session, event)`: 기록에 쌓고 듣는 쪽에 보낸다
    fn emit(&self, event: &JsValue);
    /// `mirrorBusy`: 점유를 `snapshot.running`에 거울로 옮긴다
    fn mirror_busy(&self);
    /// `startTerminalStallWatch(session, stallMs)`: 세션마다 감시 하나를 띄운다. 이미 돌면 그대로 둔다(T7a #1933). 한 회차는 [`stall_tick`]이다
    fn start_stall_watch(&self, stall_ms: u64);
    /// 취소 신호에 닫기를 붙인다(Node: `run.cancel.signal.addEventListener('abort', …)`). 닫기는 H6
    fn watch_cancel(&self, run: &Arc<ActiveRun>);
    /// 시험용: 열린 실행을 붙이기 직전. 아무것도 하지 않는다
    fn before_install(&self) {}
}

/// 기다리는 효과. 실패는 글로 돌려준다(Node가 던지는 자리)
pub trait RunEffects: Send + Sync {
    /// `session.relaying`: 원격 가져오기가 끝나기를 기다린다
    fn relaying(&self) -> BoxFut<'_, Result<(), String>>;
    /// `realignGitBeforeRun`
    fn realign_git(&self) -> BoxFut<'_, Result<(), String>>;
    /// `saveLocalEdits(session)`: 내 폴더 방식이면 스튜디오 밖의 수정을 체크포인트로 남긴다(ADR-353). 남겼으면 그 체크포인트, 작업 복사본 방식이거나 남길 것이 없으면 `None`
    fn save_local_edits(&self) -> BoxFut<'_, Result<Option<JsValue>, String>>;
    /// `session.checkpoints.pendingFingerprint()`(H1). 읽기만 실행이 열릴 때만 부른다
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>>;
    /// `liveWatchViolation(id)`: 지금 살아 있는 감시의 위반
    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>>;
}

// ───────────────────────── 열기 ─────────────────────────

/// `beginTerminalRun`의 두 번째 인자. `read_only`가 없으면 요청 글의 표시로 정한다(`isReadOnlyPrompt`)
#[derive(Debug, Clone, Copy, Default)]
pub struct BeginOptions {
    /// 사람의 요청(UserPromptSubmit)이 여는 실행인가
    pub from_prompt: bool,
    pub read_only: Option<bool>,
}

/// 열기의 결과(Node의 반환값: 실행 또는 `{ busy }`)
#[derive(Debug)]
pub enum Begun {
    Opened(Arc<ActiveRun>),
    /// 받을 수 없다: 요청을 거절하는 글
    Busy(String),
}

/// Node가 던지는 자리와 이 엔진이 열지 않는 자리
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// 이 엔진이 열지 않는 경로(E3·E5). 아무것도 잡기 전에 돌려준다
    Unsupported(String),
    /// Node가 던진다(설정 오타, 지문 읽기 실패 등). 잡은 점유는 풀었다
    Failed(String),
}

/// 점유를 잡은 뒤의 되돌림 보호자. 오류 반환·패닉·Future 버림 어디서든 `Drop`이 붙인 실행을 떼고 그 표로 점유를 풀고 거울을 맞춘다
struct Rollback<'a> {
    host: &'a dyn RunHost,
    ticket: Ticket,
    armed: bool,
}

impl Rollback<'_> {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Rollback<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // 패닉 중에 다시 패닉하면 프로세스가 멈춘다: 되돌리는 일은 패닉을 삼킨다(잠금은 오염돼도 쓴다)
        let (host, ticket) = (self.host, self.ticket);
        let _ = catch_unwind(AssertUnwindSafe(|| {
            host.runs().clear_if(ticket);
            release_ticket(host, ticket);
        }));
    }
}

/// `releaseTicket`: 그 표로 점유를 풀고 거울을 맞춘다. 표가 지금 점유의 표가 아니면 아무것도 풀지 않는다
pub fn release_ticket(host: &dyn RunHost, ticket: Ticket) -> bool {
    let released = host.state().release(ticket);
    host.mirror_busy();
    released
}

/// `terminalBusy`: 지금 터미널의 요청을 받을 수 없으면 그 이유. 읽기만 한다(잡지 않는다)
pub fn terminal_busy(host: &dyn RunHost) -> Option<String> {
    host.state().terminal_busy()
}

/// `openTerminalRun`
pub fn open_terminal_run(host: &dyn RunHost) -> Option<Arc<ActiveRun>> {
    host.runs().open_run(host.state())
}

/// `noteTerminalBusy`: 열린 실행의 입력창 신호를 거둔다. 실행이 없으면 아무 일도 하지 않는다
pub fn note_terminal_busy(host: &dyn RunHost) {
    if let Some(run) = open_terminal_run(host) {
        run.terminal().cli_at_input = false;
    }
}

/// `closeHumanPrompt`의 실행 쪽(사람의 답을 기다리는 창의 시각을 지운다). `settled`이면 연 지 `settle_ms`가 지난 것만 지운다
pub fn close_human_prompt(host: &dyn RunHost, settled: Option<u64>) {
    let Some(run) = open_terminal_run(host) else { return };
    let mut state = run.terminal();
    let Some(opened) = state.human_prompt_at else { return };
    if settled.is_some_and(|settle_ms| host.now_ms().saturating_sub(opened) < settle_ms) {
        return;
    }
    state.human_prompt_at = None;
}

/// `noteTerminalActivity`의 실행 쪽: 마지막 활동 시각을 지금으로 옮기고 다음 정체를 다시 알릴 수 있게 한다. 사람을 기다림 표시(스냅샷)를 지우는 일은 하지 않는다
pub fn note_terminal_activity(host: &dyn RunHost, run: &ActiveRun) {
    let mut state = run.terminal();
    state.last_activity_ms = host.now_ms();
    state.stall_notified = false;
    state.cli_at_input = false;
}

// ───────────────────────── 정체 감시(T7a, #1933) ─────────────────────────

/// `checkTerminalStall` 한 회차. 알릴지·재촉할지는 코어(`decide_stall`)가 정한다(ADR-213, ADR-239). 알리기만 하고 멈추거나 되돌리지 않는다.
/// `attention`: 스냅샷의 사람을 기다림 표시가 입력 대기(`idle_prompt`)가 아닌 것으로 걸려 있다(권한·질문). `warn`은 터미널 경고 줄을 낸다.
/// 감시를 이어 가면 참, 열린 실행이 없어 감시를 멈추면 거짓이다.
///
/// 재촉(`JANGSEUNG_TERMINAL_STALL_NUDGE=1`)은 화면에서 Claude 입력창이 보이고 비어 있다고 읽힌 때만 보낸다(`sendStallNudge`, T7c ADR-369가 켠다). **CLI에 글을 쓰는 여는 쪽**이라 모르면 보내지 않는다:
/// 입력창을 읽을 수 없거나(`StallTerminal::input_is_empty`가 거짓) 읽는 사이 상황이 바뀌었으면 보내지 않고 알리기만 한다. 시도는 쓰기가 실패해도 센다(같은 실패를 되풀이하지 않게)
pub fn stall_tick(host: &dyn RunHost, stall_ms: u64, attention: bool, warn: &dyn Fn(&str), terminal: &dyn StallTerminal) -> bool {
    let run = open_terminal_run(host);
    let facts = match &run {
        None => StallFacts { open_run: false, notified: false, idle_ms: 0, stall_ms, nudge_max: 0, nudges_sent: 0, human_turn: false, cli_at_input: false },
        Some(run) => {
            let state = run.terminal();
            let idle_ms = i128::from(host.now_ms()) - i128::from(state.last_activity_ms);
            StallFacts {
                open_run: true,
                notified: state.stall_notified,
                idle_ms: i64::try_from(idle_ms).unwrap_or(if idle_ms < 0 { i64::MIN } else { i64::MAX }),
                stall_ms,
                nudge_max: state.stall_nudge_max,
                nudges_sent: state.stall_nudges_sent,
                // 사람 차례(권한·질문)는 비춘 값으로도 한 번 더 막는다. 입력 대기는 재촉이 겨냥하는 상태라 막지 않는다
                human_turn: state.human_prompt_at.is_some() || attention,
                cli_at_input: state.cli_at_input,
            }
        }
    };
    let step = decide_stall(&facts);
    let Some(run) = run else { return step != StallStep::Stop };
    match step {
        StallStep::Stop => false,
        StallStep::Nothing => true,
        StallStep::Nudge => {
            run.terminal().stall_nudges_sent += 1;
            // 재촉을 보내지 못했으면(CLI가 없다·입력창을 확인하지 못했다·쓰기 실패) 알리기만 하는 길로 간다
            if !send_stall_nudge(host, &run, terminal, warn) {
                notify_stall(host, &run, stall_ms, warn);
            }
            true
        }
        StallStep::Notify => {
            notify_stall(host, &run, stall_ms, warn);
            true
        }
    }
}

/// 정체 재촉이 터미널에 닿는 자리(`sendStallNudge`가 부르는 `sessionTerminalCliAlive`·`sessionTerminalInputState`·`writeSessionTerminal`·스냅샷)
pub trait StallTerminal {
    /// CLI가 떠 있고 지금 화면에서 Claude 입력창이 보이고 비어 있으며 붙여 넣기를 받는 상태인가. **모르면 거짓이다**(입력창을 읽지 못하는 터미널·다른 CLI·권한 창·전체 화면 포함)
    fn input_is_empty(&self) -> bool;
    /// 사람의 요청이 아닌 사람 기다림 표시(권한·질문)가 지금 걸려 있는가(읽는 사이 바뀌었는지 보내기 직전에 다시 본다)
    fn attention_now(&self) -> bool;
    /// 터미널에 쓴다. 실패는 거짓이다
    fn write(&self, data: &str) -> bool;
}

/// 입력창을 읽지 못하는 쪽(화면을 유지하지 않는 터미널·시험). 늘 모른다 — 재촉을 보내지 않는다
pub struct NoStallTerminal;

impl StallTerminal for NoStallTerminal {
    fn input_is_empty(&self) -> bool {
        false
    }
    fn attention_now(&self) -> bool {
        true
    }
    fn write(&self, _data: &str) -> bool {
        false
    }
}

/// 재촉 글(`TERMINAL_STALL_NUDGE_TEXT`)
pub const TERMINAL_STALL_NUDGE_TEXT: &str = "멈춘 것 같습니다. 진행 상황을 확인하고 이어서 하거나, 막혔으면 이유를 알려 주세요.";

/// `sendStallNudge`: 정체한 실행의 CLI 입력창에 재촉 글을 한 번 보낸다. 사람이 desk에서 요청을 보내는 길과 같다(괄호 붙여 넣기 뒤 Enter). CLI가 이 글을 받으면 요청 훅을 거쳐 열린 실행에 이어 붙는다.
/// 입력창이 비어 있다고 읽혔고(`input_is_empty`) 읽는 사이 같은 열린 실행이 입력창 신호를 그대로 쥐고 사람의 창이 없을 때만 쓴다. 보냈으면 참이다
fn send_stall_nudge(host: &dyn RunHost, run: &Arc<ActiveRun>, terminal: &dyn StallTerminal, warn: &dyn Fn(&str)) -> bool {
    let text = super::first_request::terminal_paste_text(TERMINAL_STALL_NUDGE_TEXT, false);
    if text.is_empty() || !terminal.input_is_empty() {
        return false;
    }
    // 실행 상태의 잠금은 먼저 놓고 세션 표를 읽는다(표를 읽는 호스트 함수를 이 잠금을 쥔 채 부르지 않는다)
    let (cli_at_input, human_prompt) = {
        let state = run.terminal();
        (state.cli_at_input, state.human_prompt_at.is_some())
    };
    let same_open_run = open_terminal_run(host).is_some_and(|open| Arc::ptr_eq(&open, run));
    if !same_open_run || !cli_at_input || human_prompt || terminal.attention_now() {
        return false;
    }
    if !terminal.write(&format!("\x1b[200~{text}\x1b[201~")) || !terminal.write("\r") {
        return false;
    }
    // 재촉에 CLI가 답하지 않아도 정체 시간만큼은 더 기다린 뒤 알린다(바로 뒤 회차가 알림을 내지 않게)
    let sent = {
        let mut state = run.terminal();
        state.last_activity_ms = host.now_ms();
        (state.stall_nudges_sent, state.stall_nudge_max)
    };
    let message = format!("정체가 이어져 CLI에 재촉 글을 보냈습니다({}, {}/{}): {text}", host.iso_now(), sent.0, sent.1);
    host.emit(&agent_warning(&run.id, &message));
    warn(&message);
    true
}

/// 스냅샷의 사람을 기다림 표시가 입력 대기가 아닌 것으로 걸려 있는가(`terminalAttention !== undefined && kind !== 'idle_prompt'`). 종류를 모르는 표시도 사람 차례로 본다
pub fn stall_attention_of(snapshot: &JsValue) -> bool {
    snapshot.prop("terminalAttention").is_some_and(|attention| attention.prop("kind").and_then(JsValue::as_str) != Some("idle_prompt"))
}

/// `notifyStall`: 정체를 알리기만 한다(활동 기록과 터미널 경고 줄). 실행이 그 사이 닫혔거나 바뀌었으면 알리지 않는다
fn notify_stall(host: &dyn RunHost, run: &Arc<ActiveRun>, stall_ms: u64, warn: &dyn Fn(&str)) {
    if !open_terminal_run(host).is_some_and(|open| Arc::ptr_eq(&open, run)) {
        return;
    }
    run.terminal().stall_notified = true;
    let message = terminal_stall_message(stall_ms as f64);
    host.emit(&agent_warning(&run.id, &message));
    warn(&message);
}

/// `beginTerminalRun`. 단계 순서는 Node와 같다(`docs/decisions.md`의 ADR-281 표).
/// 점유를 먼저 잡고 그 표 아래에서 준비한다. 열린 실행은 준비가 끝난 뒤에 붙인다
pub async fn begin_terminal_run(host: &dyn RunHost, effects: &dyn RunEffects, request: &str, options: BeginOptions) -> Result<Begun, RunError> {
    let read_only = options.read_only.unwrap_or_else(|| is_read_only_prompt(request));
    // 실험 경로는 아무것도 잡기 전에 닫는다(E3·E5)
    check_eligibility(&host.eligibility()).map_err(RunError::Unsupported)?;
    // 1) 점유 먼저. 확인과 잡기는 수명 코어가 한 잠금 아래서 한다
    let id = host.new_run_id().map_err(RunError::Failed)?;
    let ticket = match host.state().begin_terminal_run(&id) {
        Ok(ticket) => ticket,
        Err(busy) => return Ok(Begun::Busy(busy)),
    };
    // 여기부터 어떤 길로 나가도(오류·패닉·Future 버림) 보호자가 되돌린다
    let mut rollback = Rollback { host, ticket, armed: true };
    // 2) 준비를 점유 아래에서: relaying → Git 맞추기 → 스튜디오 밖의 수정 저장(내 폴더 방식, ADR-353)
    let prepared = async {
        effects.relaying().await?;
        effects.realign_git().await?;
        effects.save_local_edits().await
    }
    .await;
    match prepared {
        Err(error) => return Ok(Begun::Busy(format!("{PREPARE_FAILED}{error}"))),
        Ok(Some(checkpoint)) => host.emit(&local_edits_saved(checkpoint)),
        Ok(None) => {}
    }
    // 3) 환경 읽기. 오타면 실행을 반쯤 열기 전에 던진다
    let get = |name: &str| host.env_var(name);
    let stall_ms = terminal_stall_ms(&get).map_err(RunError::Failed)?;
    let stall_nudge_max = terminal_stall_nudge_max(&get).map_err(RunError::Failed)?;
    // 4) 켜 둔 확인 선언 변경 허용을 가져갈 실행인지(사람의 요청이 연 만들기 실행). 실제로 가져가고 지우는 것은 붙인 뒤(N2, 9단계)
    let allow_check_changes = takes_check_changes(options.from_prompt, read_only, host.allow_check_changes_next());
    // 5) 실행 상태. 읽기만이면 지문을 한 번 기다린다
    let read_only_fingerprint = if read_only { Some(effects.pending_fingerprint().await.map_err(RunError::Failed)?) } else { None };
    let now = host.now_ms();
    let terminal = TerminalRunState {
        request: request.to_owned(),
        allow_check_changes,
        read_only,
        read_only_after_work: false,
        read_only_fingerprint,
        started: Instant::now(),
        committed_sha: None,
        unsettled_attempts: 0,
        gate_repeat: None,
        checking: false,
        violation: None,
        last_feedback: None,
        gate_reached: false,
        gate_attempts: 0,
        model_calls: 0,
        last_activity_ms: now,
        stall_notified: false,
        stall_nudge_max,
        stall_nudges_sent: 0,
        stall_nudge_busy: false,
        cli_at_input: false,
        human_prompt_at: None,
        opened_by_tool: !options.from_prompt,
        opened_ms: now,
        telemetry_seen: false,
        usage_incomplete: false,
        write_hooks: 0,
        limit_reason: None,
        limit_kind: None,
        stop_reason: None,
        abort_message: None,
        user_ledger: None,
        terminal_usage: RunUsage::default(),
    };
    // 6) 감시의 위반 읽기(기다림). 점유 재확인과 붙이기 앞에 둔다
    let live = effects.live_watch_violation().await;
    // 7) 붙이기. 여기부터 끝까지 `await`가 없다
    let run = Arc::new(ActiveRun {
        id: id.clone(),
        ticket,
        started_at: host.iso_now(),
        cancel: Arc::default(),
        deadline: Arc::default(),
        base_tokens: host.tokens(),
        by: host.owner(),
        terminal: Mutex::new(terminal),
        serial: tokio::sync::Mutex::new(()),
        verification: VerificationSlot::default(),
        tool_results: Mutex::new(jangseung_guard::tool_output::ToolResultCache::default()),
    });
    {
        let mut slot = host.runs().lock();
        host.before_install();
        *slot = Some(run.clone());
        // 붙인 뒤에 점유를 다시 본다: 기다리는 사이(또는 지금) 멈추기가 비웠으면 붙인 것을 떼고 거절한다. 이벤트는 통과한 뒤에만 낸다
        if !host.state().holds(ticket) || !host.still_current() {
            *slot = None;
            return Ok(Begun::Busy(STOPPED_BEFORE_OPEN.to_owned()));
        }
        // 새 실행이 열렸다: 이 실행의 턴 끝이 작업 복사본 전체를 본다. 앞선 stop의 닫힘 표시는 여기서 끝난다(#1804)
        host.runs().clear_stop_closed();
        // 8) 위반이 있으면 적고 경고 이벤트(닫는 것은 턴 끝이다)
        if let Some(message) = live {
            run.terminal().violation = Some(message.clone());
            host.emit(&agent_warning(&run.id, &format!("[jangseung] 검증을 우회할 수 있는 일이 계속되고 있습니다: {message}")));
        }
        // 9) 켜 둔 허용은 이 실행이 가져간다. 4단계에서 읽은 값은 "가져갈 실행인가"에만 쓰고, 가져가는 값은 여기서 한 잠금 아래 다시 읽은 값이다:
        //    기다리는 사이(5·6단계) 사람이 끈 허용은 가져가지 않는다(Node는 4단계의 값을 쓴다, ADR-345). 기다리는 사이 켠 허용은 다음 요청에 남긴다(Node와 같다)
        if allow_check_changes {
            let taken = host.take_allow_check_changes_next();
            run.terminal().allow_check_changes = taken;
        }
        // 열기 횟수, 점유 거울
        host.runs().started.fetch_add(1, Ordering::SeqCst);
        host.mirror_busy();
        // 10) run_started
        host.emit(&run_started(host, &run, request));
        // 11) 정체 감시, 취소 신호에 닫기 붙이기
        host.start_stall_watch(stall_ms);
        host.watch_cancel(&run);
    }
    rollback.disarm();
    Ok(Begun::Opened(run))
}

/// `{ type: 'local_edits_saved', checkpoint, reason: 'request' }`
fn local_edits_saved(checkpoint: JsValue) -> JsValue {
    object(vec![("type", Some(JsValue::str("local_edits_saved"))), ("checkpoint", Some(checkpoint)), ("reason", Some(JsValue::str("request")))])
}

pub(super) fn agent_warning(run_id: &str, message: &str) -> JsValue {
    object(vec![
        ("type", Some(JsValue::str("agent"))),
        ("runId", Some(JsValue::str(run_id))),
        ("event", Some(object(vec![("type", Some(JsValue::str("warning"))), ("message", Some(JsValue::str(message)))]))),
    ])
}

fn run_started(host: &dyn RunHost, run: &ActiveRun, request: &str) -> JsValue {
    // `classifyTask`는 JSON 글을 돌려준다(Node도 `JSON.parse`한다). 읽지 못하면 이벤트에 넣지 않는다(Node는 던지지 않는다: 같은 입력에서 늘 읽힌다)
    let task = js_json::parse(&classify_task(request)).ok();
    object(vec![
        ("type", Some(JsValue::str("run_started"))),
        ("runId", Some(JsValue::str(&run.id))),
        ("request", Some(JsValue::str(request))),
        ("by", run.by.clone().map(JsValue::Str)),
        ("via", Some(JsValue::str("terminal"))),
        ("at", Some(JsValue::str(&run.started_at))),
        ("backend", Some(JsValue::str(host.run_backend()))),
        ("taskKind", task),
    ])
}

// ───────────────────────── 엔진 연결(세션 표) ─────────────────────────

/// `terminalRunBackend`: 터미널 실행을 실행 기록에 남길 때의 백엔드 이름. `claude` CLI는 `claude-code`다
pub fn terminal_run_backend(cli_kind: &str) -> &'static str {
    match cli_kind {
        "codex" => "codex",
        "commandcode" => "commandcode",
        "opencode" => "opencode",
        "gemini" => "gemini",
        _ => "claude-code",
    }
}

/// 세션 표와 `LiveBoot`에 묶인 호스트. 효과 중 취소 닫기는 뒤 조각이 채운다(지금은 아무것도 하지 않는다)
#[derive(Clone)]
pub struct EngineRunHost {
    shared: Shared,
    id: String,
    boot: Arc<LiveBoot>,
    env: Env,
    mode: TerminalMode,
    /// 정체 알림을 터미널 경고 줄로 낸다(`warnSessionTerminal`)
    terminals: TerminalCore,
}

impl EngineRunHost {
    /// 세션 표와 켜기 값에 묶는다(처리기가 훅마다 만든다)
    pub(super) fn bind(shared: Shared, id: &str, boot: Arc<LiveBoot>, env: Env, mode: TerminalMode, terminals: TerminalCore) -> Self {
        EngineRunHost { shared, id: id.to_owned(), boot, env, mode, terminals }
    }

    fn stall_attention(&self) -> bool {
        self.with_snapshot(stall_attention_of).unwrap_or(false)
    }

    /// 정체 감시 작업. 세션이 멈추거나 다른 켜기로 바뀌면(`still_current`) 끝난다. 열린 실행이 없어 멈출 때는 표시를 내린 뒤 다시 본다:
    /// 판정과 표시 내리기 사이에 새 실행이 열려 `start_stall_watch`가 "이미 돈다"로 돌아갔으면, 이 작업이 표시를 다시 잡고 이어 간다
    async fn run_stall_watch(self, stall_ms: u64) {
        let period = std::time::Duration::from_millis(stall_interval_ms(stall_ms));
        let flag = self.boot.stall_watch();
        loop {
            tokio::time::sleep(period).await;
            if !self.still_current() {
                flag.store(false, Ordering::SeqCst);
                return;
            }
            let terminals = self.terminals.clone();
            let id = self.id.clone();
            let warn = move |message: &str| terminals.warn(&id, message);
            let reach = EngineStall { host: &self };
            if stall_tick(&self, stall_ms, self.stall_attention(), &warn, &reach) {
                continue;
            }
            flag.store(false, Ordering::SeqCst);
            if open_terminal_run(&self).is_none() || flag.swap(true, Ordering::SeqCst) {
                return;
            }
        }
    }

    pub(super) fn boot(&self) -> &Arc<LiveBoot> {
        &self.boot
    }

    pub(super) fn shared(&self) -> &Shared {
        &self.shared
    }

    pub(super) fn session_id(&self) -> &str {
        &self.id
    }

    pub(super) fn with_snapshot<T>(&self, read: impl FnOnce(&JsValue) -> T) -> Option<T> {
        let table = locked(&self.shared);
        let entry = table.get(&self.id)?;
        Some(read(entry.snapshot()))
    }

    /// `terminalCliKind(session)`
    pub(super) fn cli_kind(&self) -> &'static str {
        terminal_cli_kind(&self.env, self.mode, &self.backend_text())
    }

    fn backend_text(&self) -> String {
        self.with_snapshot(|snapshot| snapshot.prop("backend").or_else(|| snapshot.prop("mode")).and_then(JsValue::as_str).map(str::to_owned)).flatten().unwrap_or_default()
    }
}

/// 정체 재촉이 이 호스트의 터미널에 닿는 자리. CLI가 떠 있고 입력창이 비어 있다고 읽힐 때만 참이다(`TerminalCore::input_state`는 쓰다 만 글 지킴이가 있는 터미널만 읽는다)
struct EngineStall<'a> {
    host: &'a EngineRunHost,
}

impl StallTerminal for EngineStall<'_> {
    fn input_is_empty(&self) -> bool {
        let (terminals, id) = (&self.host.terminals, &self.host.id);
        terminals.cli_alive(id) && terminals.input_state(id) == super::terminal_draft::InputState::Empty
    }

    fn attention_now(&self) -> bool {
        self.host.stall_attention()
    }

    fn write(&self, data: &str) -> bool {
        self.host.terminals.write(&self.host.id, data).is_ok()
    }
}

impl RunHost for EngineRunHost {
    fn state(&self) -> &SessionState {
        self.boot.state()
    }

    fn runs(&self) -> &RunSlot {
        self.boot.run_slot()
    }

    fn eligibility(&self) -> EligibilityFacts {
        let workspace_local = self.with_snapshot(|snapshot| snapshot.prop("workspace").and_then(JsValue::as_str) == Some("local")).unwrap_or(true);
        // `scope_bound`가 거짓인 까닭: 쓰기 범위는 Node에서 카드 실행이 세션에 거는 `terminalTaskContext`에서 오는데, 이 엔진에는 그것을 거는 라우트가 없다(카드·작업 분해 라우트는 501).
        // 카드 실행을 옮기는 조각은 이 값을 그 맥락에서 채워야 한다. 채우지 않으면 범위 검사 없이 실행이 열린다(ADR-281 덧붙임)
        EligibilityFacts { host_mode: self.mode == TerminalMode::Host, backend: self.backend_text(), workspace_local, scope_bound: false }
    }

    fn still_current(&self) -> bool {
        let table = locked(&self.shared);
        table.get(&self.id).and_then(|entry| entry.live_boot()).is_some_and(|boot| Arc::ptr_eq(&boot, &self.boot)) && !self.boot.is_cancelled()
    }

    fn new_run_id(&self) -> Result<String, String> {
        new_session_id()
    }

    fn env_var(&self, name: &str) -> Option<String> {
        self.env.get(name).map(str::to_owned)
    }

    fn now_ms(&self) -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
    }

    fn iso_now(&self) -> String {
        iso_now()
    }

    fn owner(&self) -> Option<String> {
        self.with_snapshot(|snapshot| snapshot.prop("owner").and_then(JsValue::as_str).map(str::to_owned)).flatten()
    }

    fn tokens(&self) -> Option<JsValue> {
        self.with_snapshot(|snapshot| snapshot.prop("tokens").cloned()).flatten()
    }

    fn run_backend(&self) -> String {
        terminal_run_backend(terminal_cli_kind(&self.env, self.mode, &self.backend_text())).to_owned()
    }

    fn allow_check_changes_next(&self) -> bool {
        self.with_snapshot(|snapshot| matches!(snapshot.prop("allowCheckChangesNext"), Some(JsValue::Bool(true)))).unwrap_or(false)
    }

    fn clear_allow_check_changes_next(&self) {
        let mut table = locked(&self.shared);
        if let Some(JsValue::Obj(snapshot)) = table.entry_mut(&self.id).map(|entry| entry.snapshot_mut()) {
            snapshot.remove("allowCheckChangesNext");
        }
    }

    fn take_allow_check_changes_next(&self) -> bool {
        // 읽기와 지우기를 표 잠금 하나로 한다: 확인 선언 변경 허용 라우트(`check_changes::set_flag`)도 같은 잠금 아래서 바꾼다
        let mut table = locked(&self.shared);
        let Some(JsValue::Obj(snapshot)) = table.entry_mut(&self.id).map(|entry| entry.snapshot_mut()) else { return false };
        let armed = matches!(snapshot.get("allowCheckChangesNext"), Some(JsValue::Bool(true)));
        snapshot.remove("allowCheckChangesNext");
        armed
    }

    fn emit(&self, event: &JsValue) {
        let mut table = locked(&self.shared);
        let Some(entry) = table.entry_mut(&self.id) else { return };
        if let Err(reason) = entry.emit_event(event, iso_now()) {
            eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
        }
    }

    fn mirror_busy(&self) {
        let busy = self.boot.state().busy();
        let mut table = locked(&self.shared);
        let Some(entry) = table.entry_mut(&self.id) else { return };
        if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
            snapshot.set("running", JsValue::Bool(busy));
            if !busy {
                snapshot.remove("cancelling");
            }
        }
    }

    fn start_stall_watch(&self, stall_ms: u64) {
        if self.boot.stall_watch().swap(true, Ordering::SeqCst) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            self.boot.stall_watch().store(false, Ordering::SeqCst);
            eprintln!("[b-studio] 정체 감시를 띄울 런타임이 없어 이 세션의 정체를 알리지 않습니다 {}", self.id);
            return;
        };
        runtime.spawn(self.clone().run_stall_watch(stall_ms));
    }

    fn watch_cancel(&self, _run: &Arc<ActiveRun>) {}
}

impl EngineApp {
    /// 세션 하나의 실행 호스트. 이 엔진이 만든 세션이 아니거나 만드는 중이면 없다(`Err`). 어디에도 잇지 않았다
    pub async fn terminal_run_host(&self, id: &str) -> Result<EngineRunHost, String> {
        let shared = match &*self.state().await {
            State::Ready(shared) => shared.clone(),
            State::Refused(reason) => return Err(reason.clone()),
        };
        let boot = {
            let table = locked(&shared);
            let entry = table.get(id).ok_or_else(|| "세션을 찾을 수 없습니다".to_owned())?;
            entry.live_boot().ok_or_else(|| "이 프로세스가 만든 세션이 아닙니다".to_owned())?
        };
        let mode = super::create::resolve_terminal(self.env()).mode.unwrap_or(TerminalMode::Host);
        Ok(EngineRunHost { shared, id: id.to_owned(), boot, env: self.env().clone(), mode, terminals: self.terminals().clone() })
    }
}
