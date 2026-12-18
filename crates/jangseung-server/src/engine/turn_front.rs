//! 터미널 턴 끝 본체의 앞쪽(게이트 앞 1·2단계, H6e-5a, ADR-332, #1793). `apps/studio/lib/server/sessions.ts`의 `finishTerminalTurn` 시작부터 `terminalVerification` 호출 직전까지와
//! `turnEndFacts`, `session-terminal-watch.ts`의 `verifyWatch`를 옮겼다. **어디에도 잇지 않았다**: 부르는 자리는 `TerminalHooks::stop`(H6e-6)이고, 시험이 [`turn_end_front`]를 직접 부른다.
//! 게이트(`terminal_verification`·`GateHost`)·저장·`catch`는 하지 않는다(H6e-5b). 이 모듈은 "게이트로 넘어감"([`FrontOutcome::ToGate`])이나 "닫았음"([`FrontOutcome::Closed`])을 돌려준다.
//!
//! # 순서
//! 감시 확인([`verify_watch`]) → 1단계(판정 코어 `decide_turn_end`를 읽기→판정 반복: nothing·미룬 위반·위반·Git 맞추기·지문·읽기만) → 답 글 이벤트 → 턴 상한 시작 → `checking` 세우기
//! → 2단계(바뀐 것 없음) → 게이트로 넘김. 판정은 코어가 하고 이 모듈은 사실을 읽어 넘기고 돌려받은 할 일 하나를 한다. 읽은 뒤에는 모든 사실을 그 순간 값으로 다시 읽는다.
//!
//! 호출 규약: 부르는 쪽이 `run.serial`을 쥔 채 부른다(Node의 `run.terminal.serial(() => finishTerminalTurn(...))`). 이 모듈은 `serial`을 잡지 않는다(잡으면 자기 자신을 기다린다).
//! `text`는 부르는 쪽이 `trim`한 마지막 답이다.
//!
//! # 막는 쪽/여는 쪽 (함수를 부르는 자리마다)
//! 이 모듈의 판정은 모두 **막는 쪽**이다. 여는 갈래는 둘뿐이고 둘 다 조건을 모두 확인한 뒤에만 선다.
//! - `read_only_done`(읽기만이 바꾼 것이 없다): 지문이 열릴 때 것과 **같을 때만**. 열릴 때 지문이 없거나 지금 지문을 재지 못했으면 `Unknown`이라 실패로 닫는다(코어 판정).
//! - `settle_unchanged`(바뀐 것 없음): 바뀐 파일 목록과 생성 파일 목록을 **둘 다 읽어 둘 다 비었을 때만**. 읽지 못했으면 `Threw`(게이트가 아니라 `catch`)다.
//!   두 갈래 모두 `settle_terminal_run_unless_violation`으로 닫는다: 위반이 적혀 있으면 닫기를 시작하지 않고 `abandon_for_violation`으로 실패로 닫는다.
//! - 감시를 믿을 수 없는 경우(등록 없음 포함)는 위반으로 적는다. 감시 등록이 없는 터미널을 Node는 통과로 읽는다(`verifyWatch`가 `undefined`) — 여기서는 문제로 읽는다(닫는 쪽, #1780 결정 5).
//! 모르는 단계·반복 상한·`checking`이 이미 서 있는 경우는 모두 실패로 닫는다.
//!
//! # 위반이 사라지지 않는 규칙 (e-3 독립 검토의 조건 1·2, #1780)
//! - 위반으로 닫는 갈래는 `abandon_for_violation`(닫기를 시작하는 잠금에서 위반을 가져간다). 다른 쪽이 먼저 닫았으면(`None`) 가져간 미룬 위반을 되돌려 담고 실행에 남은 위반은 `carry_run_violation`으로 넘긴다.
//! - 위반이 아닌 이유로 닫는 갈래(`abandon_terminal_run`·Git 맞추기가 닫음·통과로 닫기가 이미 닫혀 있음) 뒤에는 `carry_run_violation`을 부른다.
//! - 미룬 위반은 사실을 읽을 때는 가져가지 않고(`pending_violation_set`) 할 일을 정한 뒤 한 번만 가져간다(`take_pending_violation`).
//!
//! # Node와 다른 점
//! 1. 감시 등록이 없으면 문제로 읽는다(위).
//! 2. 감시 위반은 실행이 이미 닫혔으면 적지 않는다(닫힌 실행에 적으면 사라진다. 닫는 중인 쪽이 처리하고, 감시의 `report`가 이미 접수에 알렸다). 적을 때는 `run.terminal()` 한 잠금에서 닫힘을 보고 쓴다.
//! 3. 읽기만 실행이 바뀐 것을 찾았는데 바뀐 파일 목록을 읽지 못하면 Node는 던져 훅 오류로 돌아간다(실행이 열린 채 남는다). 여기서는 목록 없이 같은 사유로 실패로 닫는다.
//! 4. 2단계의 바뀐 파일 읽기가 실패하면 `Threw`로 돌려주고 `checking`을 세운 채 `catch`(H6e-5b)에 맡긴다. Node는 같은 자리에서 던져 `catch`가 닫는다.
//! 5. 카드(작업 분해 레인) 갈래는 옮기지 않았다([실험]): 사실을 `has_card=false`·`done_tests=false`로 고정하고, 그 갈래의 단계가 나오면 모르는 단계로 닫는다.
//! 6. 닫기가 이미 끝나 있어(다른 쪽이 먼저 닫음) 이 호출이 닫은 것이 아니면 훅 답에 글을 싣지 않는다(Node는 빈 요약으로도 앞머리 글을 싣는다).
//! 7. `checking`이 이미 서 있으면(겹쳐 검사) 들어가지 않고 실행을 실패로 닫는다(`CheckingGuard::enter`의 `None`).
//! 8. 판정 반복에 상한(열여섯 번)을 둔다. 넘으면 모르는 단계로 닫는다.

use std::sync::Arc;
use std::time::Duration;

use jangseung_guard::js_json::{object, JsValue};
use jangseung_io::checkpoint_pending::{pending_excluded_files, pending_fingerprint};
use jangseung_io::container_verify::Cancel;
use jangseung_io::gate_host::{AbortKind, GateSignals};
use jangseung_session::outcome::FinishedStatus;
use jangseung_session::terminal::turn_end::{decide_turn_end, CardScope, Fingerprint, GitCheck, TurnEndFacts, TurnEndStep, Unchanged};
use jangseung_session::terminal::turn_end_rest::gate_deadline_ms;
use jangseung_session::terminal::EndStatus;
use jangseung_session::terminal_text::{deadline_reason, hook_message};
use tokio::time::Instant;

use super::boot_run::LiveBoot;
use super::close_revert::{EngineRevertEffects, RevertEffects};
use super::close_run::{abandon_for_violation, abandon_terminal_run, reconcile_terminal_git, settle_terminal_run_unless_violation, Abandon, CloseHost, SettleOutcome, Settled};
use super::serve::EngineApp;
use super::terminal_core::BoxFut;
use super::terminal_gateway::StopOutcome;
use super::terminal_prompt::{clip_text, fail_text, TERMINAL_REQUEST_LIMIT};
use super::terminal_run::ActiveRun;
use super::terminal_verification::TERMINAL_MAX_VERIFY_ATTEMPTS;
use super::terminal_watch::{WatchControl, WatchRegistry, WatchView};
use super::turn_signals::{gate_signals, within, CheckingGuard};
use super::violation_run::{carry_run_violation, violation_close_reason, EngineViolationHost, ViolationHost};

/// Stop 훅이 기다리는 시간(초). `agent-terminal.ts`의 `AGENT_HOOK_EVENTS.stop`과 `terminal/gateway.rs`의 `hook_timeout("stop")`과 같아야 한다
pub const STOP_HOOK_SECONDS: u32 = 3600;

/// 1단계·2단계 반복의 상한. 코어는 한 번 읽을 때마다 한 칸씩만 나아가므로 열네 칸을 넘기면 어딘가 틀린 것이다(닫는 쪽)
const MAX_STEPS: usize = 16;

/// 감시 등록이 없는 터미널의 사유. Node는 통과로 읽지만 엔진은 문제로 읽는다(닫는 쪽)
pub const WATCH_MISSING: &str = "관문 감시가 등록되어 있지 않아 위반이 없는지 확인하지 못했습니다. 터미널을 닫았다가 다시 여세요";

/// 모르는 단계로 닫는 사유(`finishTerminalTurn`의 `unknown`·`default`)
/// 턴 끝의 다시 검사를 기다리는 상한. 일꾼이 끝을 알리지 못하고 죽으면 `recheck`가 끝나지 않는다: 그동안 `run.serial`을 쥐고 멈추지 않게 이 시간 뒤에는 믿을 수 없는 감시로 읽는다(#1795 독립 검토)
pub const WATCH_RECHECK_LIMIT: Duration = Duration::from_secs(30);

/// 취소된 실행을 통과로 닫지 않을 때의 사유
pub const CANCELLED_REASON: &str = "[jangseung] 실행이 취소되어 통과로 닫지 않습니다";

pub const UNKNOWN_STEP_REASON: &str = "[jangseung] 턴 끝의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다";

/// 바뀐 것 없이 끝난 턴의 요약(답 글이 없을 때)
const UNCHANGED_SUMMARY: &str = "바꾼 파일 없이 끝났습니다.";

// ───────────────────────── 감시 확인 ─────────────────────────

/// 감시가 답하는 것(`WatchControl{view, recheck}`). 진짜 감시(`WatchControl`)와 시험의 가짜가 같은 꼴이다
pub trait WatchProbe: Send + Sync {
    fn view(&self) -> WatchView;
    /// 지금 검사를 한 번 더 한다. 던지지 않는다
    fn recheck(&self) -> BoxFut<'_, ()>;
}

impl WatchProbe for WatchControl {
    fn view(&self) -> WatchView {
        WatchControl::view(self)
    }

    fn recheck(&self) -> BoxFut<'_, ()> {
        Box::pin(WatchControl::recheck(self))
    }
}

/// `verifyWatch(sessionId)`: 턴 끝에서 통과로 닫기 전에, 감시가 실행을 막아야 할 사유(없으면 `None`).
/// 살아 있는 위반이 있거나, 감시를 믿을 수 없으면(마지막 검사가 실패했거나 한 번도 돌지 않았거나 루트 pid를 모른다) 그 자리에서 한 번 더 검사하고 그래도 그렇다면 그 사유다.
/// **감시 등록이 없으면 사유다**(Node는 `undefined`). 막는 쪽이다
pub async fn verify_watch(watch: Option<&dyn WatchProbe>) -> Option<String> {
    let Some(watch) = watch else { return Some(WATCH_MISSING.to_owned()) };
    let mut view = watch.view();
    if !view.problems.is_empty() {
        if tokio::time::timeout(WATCH_RECHECK_LIMIT, watch.recheck()).await.is_err() {
            return Some(format!("관문 감시가 제때 다시 검사하지 못했습니다: {}", view.problems.join(", ")));
        }
        view = watch.view();
    }
    if !view.live.is_empty() {
        return Some(view.live.join(" / "));
    }
    if !view.problems.is_empty() {
        return Some(format!("관문 감시가 확인하지 못했습니다: {}", view.problems.join(", ")));
    }
    None
}

/// `liveWatchViolation(sessionId)`(요청 시작이 새 실행을 열 때): 살아 있는 위반이 있으면 한 번 더 검사해 그 글, 없으면 `None`.
/// 다시 검사를 기다리는 데 상한([`WATCH_RECHECK_LIMIT`])을 둔다(H6e-6): 일꾼이 끝을 알리지 못하고 죽으면 `recheck`가 끝나지 않아 요청 시작 훅이 멈춘다.
/// 상한이 지나면 "위반 없음"이 아니라 믿을 수 없는 감시로 읽는다(`None`은 여는 쪽이다). 감시 등록이 없는 경우는 부르는 쪽이 정한다(Node처럼 감시하지 않는 터미널)
pub async fn live_watch_violation(watch: &dyn WatchProbe) -> Option<String> {
    if watch.view().live.is_empty() {
        return None;
    }
    if tokio::time::timeout(WATCH_RECHECK_LIMIT, watch.recheck()).await.is_err() {
        return Some(format!("관문 감시가 제때 다시 검사하지 못했습니다: {}", watch.view().live.join(" / ")));
    }
    let live = watch.view().live;
    (!live.is_empty()).then(|| live.join(" / "))
}

// ───────────────────────── 효과 ─────────────────────────

/// 턴 끝의 앞쪽이 세션에서 읽고 하는 것. 진짜는 [`EngineFrontHost`], 시험은 호출을 기록하거나 일부러 실패하는 효과를 끼운다
pub trait FrontHost: Send + Sync {
    /// 위반 접수 호스트(닫기 호스트를 품는다)
    fn violation(&self) -> &dyn ViolationHost;
    /// Git 맞추기가 부르는 효과
    fn revert(&self) -> &dyn RevertEffects;
    /// 이 세션의 감시. 등록이 없으면 `None`
    fn watch(&self) -> Option<Arc<dyn WatchProbe>>;
    /// 담아 둔 위반이 있는가(가져가지 않는다: `turnEndFacts`의 읽기)
    fn pending_violation_set(&self) -> bool;
    /// 담아 둔 위반을 가져가며 비운다. 두 곳이 동시에 불러도 하나만 받는다
    fn take_pending_violation(&self) -> Option<String>;
    /// `checkpoints.pendingFingerprint()`
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>>;
    /// `checkpoints.pendingFiles()`
    fn pending_files(&self) -> BoxFut<'_, Result<Vec<String>, String>>;
    /// `checkpoints.pendingExcludedFiles()`
    fn pending_excluded_files(&self) -> BoxFut<'_, Result<Vec<String>, String>>;
    /// 세션 멈춤 신호(`session.stop`)의 공유 쥠
    fn session_stop(&self) -> Arc<Cancel>;
    /// 게이트 시간 상한(`terminalGateDeadlineMs`). 시험이 줄여 쓴다
    fn gate_deadline(&self) -> Duration {
        Duration::from_millis(gate_deadline_ms(STOP_HOOK_SECONDS))
    }

    fn close(&self) -> &dyn CloseHost {
        self.violation().close()
    }
}

// ───────────────────────── 턴 상한 ─────────────────────────

/// 턴 시간 상한(`startTurnDeadline`). 시각은 훅이 도착한 때부터 센다. 신호 셋은 게이트 호스트가 쥘 것과 같은 `Arc`다
#[derive(Clone)]
pub struct TurnDeadline {
    signals: GateSignals,
    arrived: Instant,
    total: Duration,
}

impl TurnDeadline {
    pub fn start(signals: GateSignals, arrived: Instant, total: Duration) -> Self {
        TurnDeadline { signals, arrived, total }
    }

    pub fn signals(&self) -> &GateSignals {
        &self.signals
    }

    /// 상한까지 남은 시간(`Math.max(0, deadline - elapsed)`)
    pub fn remaining(&self) -> Duration {
        self.total.saturating_sub(self.arrived.elapsed())
    }

    /// `turnDeadline.within(work)`: 남은 시간 안에 끝나고 그동안 아무 신호도 서지 않았을 때만 `Ok(값)`(`turn_signals::within`)
    pub async fn within<T, F: std::future::Future<Output = T>>(&self, fut: F) -> Result<T, AbortKind> {
        within(&self.signals, self.remaining(), fut).await
    }

    /// 상한이 지났을 때 실행을 닫는 사유 글(`deadlineReason(arrivedMs)`). 초는 `Math.round`다
    pub fn reason(&self) -> String {
        let deadline = (self.total.as_secs_f64()).round();
        let elapsed = (self.arrived.elapsed().as_secs_f64()).round();
        deadline_reason(&format!("{deadline}"), &STOP_HOOK_SECONDS.to_string(), &format!("{elapsed}"))
    }
}

// ───────────────────────── 결과 ─────────────────────────

/// 게이트로 넘어가는 쪽이 이어 받는 것. **떨어뜨리면 `checking`이 내려간다**: 게이트·저장·`catch`가 끝날 때까지 쥐고 있어야 한다
pub struct GateEntry {
    /// `state.checking = true`의 보호자. `finally`의 `checking = false`
    pub checking: CheckingGuard,
    pub deadline: TurnDeadline,
    /// 부른 쪽이 넘긴 마지막 답(`trim`한 것). 완료 요약의 바탕이다
    pub text: String,
}

/// 앞쪽의 결과
pub enum FrontOutcome {
    /// 앞쪽에서 끝났다(닫았거나 닫을 것이 없었다). 훅 답은 `reply`다. `checking`은 세우지 않았거나 이미 내렸다
    Closed(StopOutcome),
    /// 게이트를 돌릴 차례다. e-5b가 `terminal_verification`부터 이어 받는다
    ToGate(GateEntry),
    /// 2단계의 읽기(바뀐 파일 목록)가 던졌다. `checking`을 세운 채 `catch`가 닫는다(Node는 같은 자리에서 던진다)
    Threw(GateEntry, String),
}

impl std::fmt::Debug for FrontOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrontOutcome::Closed(reply) => f.debug_tuple("Closed").field(reply).finish(),
            FrontOutcome::ToGate(_) => f.write_str("ToGate"),
            FrontOutcome::Threw(_, error) => f.debug_tuple("Threw").field(error).finish(),
        }
    }
}

// ───────────────────────── 사실 ─────────────────────────

/// 읽기가 부수 효과인 사실(`TurnEndReads`). 판정이 그 칸에 닿았을 때 읽어 채운다
struct Reads {
    git: GitCheck,
    git_summary: String,
    fingerprint: Fingerprint,
    unchanged: Unchanged,
}

impl Reads {
    fn new() -> Self {
        Reads { git: GitCheck::Unread, git_summary: String::new(), fingerprint: Fingerprint::Unread, unchanged: Unchanged::Unread }
    }
}

/// `turnEndFacts`: 부를 때마다 그 순간 값으로 읽는 것들. 닫힘·미룬 위반·위반은 기다림 사이에 바뀔 수 있어 판정을 다시 부를 때마다 다시 읽는다.
/// Git 맞추기가 실행을 실패로 닫았으면 그 닫힘은 우리 것이다: 닫힘·위반을 다시 보지 않고 그 결과(`git_failed`)를 돌려준다(그 자리에서 미룬 위반을 읽지도 않는다)
fn turn_end_facts(host: &dyn FrontHost, run: &ActiveRun, reads: &Reads) -> TurnEndFacts {
    let own_close = reads.git == GitCheck::Failed;
    let closed = !own_close && host.close().run_host().state().terminal_run_closed(run.ticket);
    let pending_violation = !own_close && host.pending_violation_set();
    let state = run.terminal();
    TurnEndFacts {
        closed,
        pending_violation,
        violation: !own_close && state.violation.is_some(),
        read_only: state.read_only,
        read_only_after_work: state.read_only_after_work,
        git: reads.git,
        fingerprint: reads.fingerprint,
        verification: run.verification_started(),
        unchanged: reads.unchanged,
        // 카드(작업 분해 레인)는 [실험]이라 사실을 고정한다. 열기가 `scope_bound`를 거절하므로 늘 없다
        done_tests: false,
        has_card: false,
        card: CardScope::Inside,
        unsettled_attempts: state.unsettled_attempts,
        gate_attempts: state.gate_attempts,
        max_attempts: TERMINAL_MAX_VERIFY_ATTEMPTS,
    }
}

// ───────────────────────── 닫는 길 ─────────────────────────

pub(super) fn reply(summary: &str) -> StopOutcome {
    StopOutcome { feedback: None, message: (!summary.is_empty()).then(|| hook_message(summary)) }
}

/// 위반이 아닌 이유로 실패로 닫는다. 닫은 뒤 실행에 남은 위반을 다음 실행의 몫으로 넘긴다(e-3 조건 2)
pub(super) async fn close_failed(host: &dyn FrontHost, run: &Arc<ActiveRun>, reason: &str) -> StopOutcome {
    let summary = abandon_terminal_run(host.close(), run, &Abandon { status: EndStatus::Failed, reason: Some(reason), platform_failure: None, outcome_known: false }).await;
    carry_run_violation(host.violation(), run).await;
    reply(&summary)
}

/// 위반으로 실패로 닫는다(`failTerminalRunForViolation`). `taken_pending`은 이 닫기가 가져온 미룬 위반이다:
/// 다른 쪽이 먼저 닫아 위반을 처리하지 못했으면(`None`) 되돌려 담는다(사라지지 않는다). 실행에 남은 위반도 넘긴다
pub(super) async fn close_for_violation(host: &dyn FrontHost, run: &Arc<ActiveRun>, reason: &str, taken_pending: bool) -> StopOutcome {
    close_for_violation_kept(host, run, reason, taken_pending, None).await
}

/// [`close_for_violation`]에 사유 뒤에 덧붙일 글(`failTerminalRunForViolation`의 `kept`)을 더한 것. 저장 중 위반이 와서 남긴 체크포인트를 그대로 둘 때 그 사실을 적는다
pub(super) async fn close_for_violation_kept(host: &dyn FrontHost, run: &Arc<ActiveRun>, reason: &str, taken_pending: bool, kept: Option<&str>) -> StopOutcome {
    let close_reason = match kept.filter(|text| !text.is_empty()) {
        Some(kept) => format!("{}\n\n{kept}", violation_close_reason(reason)),
        None => violation_close_reason(reason),
    };
    let closed = abandon_for_violation(host.close(), run, &Abandon { status: EndStatus::Failed, reason: Some(&close_reason), platform_failure: None, outcome_known: false }).await;
    match closed {
        Some(summary) => reply(&summary),
        None => {
            if taken_pending {
                restore_pending(host, reason);
            }
            carry_run_violation(host.violation(), run).await;
            StopOutcome::default()
        }
    }
}

/// 가져온 미룬 위반을 다시 담는다. 담은 뒤 세션이 멈췄으면 지운다(`violation_run::defer`와 같은 규칙, 알림은 다시 내지 않는다)
fn restore_pending(host: &dyn FrontHost, reason: &str) {
    if let Some(overwritten) = host.violation().put_pending(reason) {
        eprintln!("[b-studio] 담아 둔 위반이 새 위반에 덮였습니다: {overwritten}");
    }
    if !host.violation().alive() {
        host.violation().clear_pending();
    }
}

/// 미룬 위반을 한 번만 가져가 실패로 닫는다(`failForPendingViolation`). 다른 쪽이 먼저 가져갔으면(`None`) 되돌려 담을 것이 없다:
/// 대신 쓴 사유로 가짜 위반을 담으면 다음 실행이 근거 없이 실패한다(#1795 독립 검토)
pub(super) async fn fail_pending(host: &dyn FrontHost, run: &Arc<ActiveRun>) -> StopOutcome {
    match host.take_pending_violation() {
        Some(reason) => close_for_violation(host, run, &reason, true).await,
        None => close_for_violation(host, run, "감지된 위반", false).await,
    }
}

pub(super) fn live_violation(run: &ActiveRun) -> String {
    run.terminal().violation.clone().unwrap_or_else(|| "감지된 위반".to_owned())
}

/// 통과로 닫는다(`settleTerminalRun(done)`). 위반이 적혀 있으면 닫기를 시작하지 않고 위반으로 닫는다(e-3 조건 1)
/// 판정과 닫기 사이에 세션에 미뤄진 위반(취소 중에 와서 실행이 아니라 세션에 담긴 것)과 취소를 닫기 직전에 한 번 더 본다(#1795 독립 검토). Node보다 닫는 쪽이다
async fn settle_done(host: &dyn FrontHost, run: &Arc<ActiveRun>, text: &str) -> StopOutcome {
    if host.pending_violation_set() {
        return fail_pending(host, run).await;
    }
    if run.cancel.is_cancelled() {
        let summary = abandon_terminal_run(host.close(), run, &Abandon { status: EndStatus::Cancelled, reason: Some(CANCELLED_REASON), platform_failure: None, outcome_known: false }).await;
        carry_run_violation(host.violation(), run).await;
        return reply(&summary);
    }
    let summary = if text.is_empty() { UNCHANGED_SUMMARY } else { text };
    let finished = Settled { status: FinishedStatus::Done, summary, incomplete: None, unguarded_writes: false };
    match settle_terminal_run_unless_violation(host.close(), run, &finished).await {
        SettleOutcome::Closed => StopOutcome::default(),
        SettleOutcome::AlreadyClosed => {
            // 다른 쪽이 먼저 닫았다. 그쪽이 가져가지 않은 위반이 남았으면 사라지지 않게 넘긴다
            carry_run_violation(host.violation(), run).await;
            StopOutcome::default()
        }
        SettleOutcome::Violation(reason) => close_for_violation(host, run, &reason, false).await,
        // 취소 단계만 서고 신호는 아직이었다(화면의 취소가 단계를 먼저 바꾼다): 통과로 닫지 않고 취소로 닫는다(#1843, ADR-344)
        SettleOutcome::Cancelling => {
            let summary = abandon_terminal_run(host.close(), run, &Abandon { status: EndStatus::Cancelled, reason: Some(CANCELLED_REASON), platform_failure: None, outcome_known: false }).await;
            carry_run_violation(host.violation(), run).await;
            reply(&summary)
        }
    }
}

// ───────────────────────── 본체 ─────────────────────────

/// 감시를 읽어 믿을 수 없거나 위반이 있으면 실행에 적는다(`finishTerminalTurn`의 첫 단계). 이미 적힌 위반을 덮지 않는다.
/// 실행이 이미 닫혔으면 적지 않는다(Node와 다른 점 2). 닫힘 확인과 쓰기는 `run.terminal()` 한 잠금 아래다: 위반으로 닫기·통과로 닫기가 같은 잠금에서 닫기를 시작한다
async fn note_watch(host: &dyn FrontHost, run: &Arc<ActiveRun>) {
    let watch = host.watch();
    let problem = verify_watch(watch.as_deref()).await;
    let Some(problem) = problem else { return };
    let mut state = run.terminal();
    if host.close().run_host().state().terminal_run_closed(run.ticket) {
        return;
    }
    if state.violation.is_none() {
        state.violation = Some(problem);
    }
}

fn agent_text(run_id: &str, text: &str) -> JsValue {
    object(vec![
        ("type", Some(JsValue::str("agent"))),
        ("runId", Some(JsValue::str(run_id))),
        ("event", Some(object(vec![("type", Some(JsValue::str("text"))), ("text", Some(JsValue::str(text)))]))),
    ])
}

/// 읽기만 실행이 바뀐 것을 찾았을 때의 사유. 바뀐 파일 목록(추적 + 생성, 중복 없이 앞 다섯 개)을 읽지 못하면 목록 없이 쓴다(Node와 다른 점 3)
async fn read_only_changed_reason(host: &dyn FrontHost) -> String {
    let tracked = host.pending_files().await;
    let generated = host.pending_excluded_files().await;
    match (tracked, generated) {
        (Ok(tracked), Ok(generated)) => {
            let mut changed: Vec<String> = Vec::new();
            for file in tracked.into_iter().chain(generated) {
                if !changed.contains(&file) {
                    changed.push(file);
                }
            }
            let shown: Vec<&str> = changed.iter().take(5).map(String::as_str).collect();
            format!("[jangseung] 읽기만 요청인데 파일이 바뀌었습니다: {}", shown.join(", "))
        }
        _ => "[jangseung] 읽기만 요청인데 파일이 바뀌었습니다(바뀐 파일 목록은 읽지 못했습니다)".to_owned(),
    }
}

/// `pendingFiles().length === 0 && pendingExcludedFiles().length === 0`. 앞이 비어 있지 않으면 뒤는 읽지 않는다(Node의 단락). 읽지 못하면 `Err`다: 없다고 접지 않는다
async fn read_unchanged(host: &dyn FrontHost) -> Result<Unchanged, String> {
    if !host.pending_files().await?.is_empty() {
        return Ok(Unchanged::No);
    }
    if !host.pending_excluded_files().await?.is_empty() {
        return Ok(Unchanged::No);
    }
    Ok(Unchanged::Yes)
}

/// 터미널 턴 끝의 앞쪽. `run.serial`을 쥔 채 부른다. `arrived`는 훅이 도착한 시각(게이트 시간 상한을 여기서부터 센다)
pub async fn turn_end_front(host: &dyn FrontHost, run: &Arc<ActiveRun>, text: &str, arrived: Instant) -> FrontOutcome {
    // 감시를 믿을 수 있는지 먼저 묻는다(N17, ADR-219)
    note_watch(host, run).await;

    // 1단계: 실행을 닫을 수 있는 읽기와 읽기만 칸. `checking`을 세우기 앞이다
    let mut reads = Reads::new();
    let mut steps = 0;
    loop {
        steps += 1;
        if steps > MAX_STEPS {
            return FrontOutcome::Closed(close_failed(host, run, UNKNOWN_STEP_REASON).await);
        }
        match decide_turn_end(&turn_end_facts(host, run, &reads)) {
            TurnEndStep::Nothing => return FrontOutcome::Closed(StopOutcome::default()),
            TurnEndStep::FailPendingViolation => return FrontOutcome::Closed(fail_pending(host, run).await),
            TurnEndStep::FailViolation => return FrontOutcome::Closed(close_for_violation(host, run, &live_violation(run), false).await),
            TurnEndStep::NeedGit { allow_unwind } => {
                // 읽기만은 풀지 않는다(코어가 `allow_unwind`를 정한다). 만들기는 직접 만든 커밋을 풀어 검증에 넣고, 풀 수 없는 모양이면 되돌리고 실행을 실패로 닫는다
                let reconciled = reconcile_terminal_git(host.revert(), host.close(), run, allow_unwind).await;
                reads.git = if reconciled.failed { GitCheck::Failed } else { GitCheck::Aligned };
                reads.git_summary = reconciled.summary;
            }
            TurnEndStep::GitFailed => {
                // Git 맞추기가 이미 닫았다. 닫은 실행에 위반이 남았으면 사라지지 않게 넘긴다
                carry_run_violation(host.violation(), run).await;
                return FrontOutcome::Closed(reply(&reads.git_summary));
            }
            TurnEndStep::NeedFingerprint => {
                // 열릴 때 지문과 지금 지문을 견준다. 어느 한쪽이 없거나 읽지 못하면 `Unknown`(실패)이다
                let before = run.terminal().read_only_fingerprint.clone();
                let after = host.pending_fingerprint().await.ok();
                reads.fingerprint = match (before, after) {
                    (Some(before), Some(after)) if before == after => Fingerprint::Same,
                    (Some(_), Some(_)) => Fingerprint::Different,
                    _ => Fingerprint::Unknown,
                };
            }
            TurnEndStep::ReadOnlyFail { unverified } => {
                let reason = if unverified { "[jangseung] 읽기만 요청인데 파일이 바뀌었는지 확인하지 못했습니다".to_owned() } else { read_only_changed_reason(host).await };
                return FrontOutcome::Closed(close_failed(host, run, &reason).await);
            }
            TurnEndStep::ReadOnlyDone => return FrontOutcome::Closed(settle_done(host, run, text).await),
            // 읽기만 칸을 지났다. 아래는 `checking`을 세우고 던지면 catch가 닫는 구간이다
            TurnEndStep::NeedUnchanged | TurnEndStep::SettleUnchanged | TurnEndStep::RunDoneTests | TurnEndStep::NeedCardScope | TurnEndStep::CardRetry | TurnEndStep::CardExhausted | TurnEndStep::RunGate => break,
        }
    }

    // 답 글과 상한. 토큰은 러너만 낸다: 여기서 내는 것은 글뿐이다
    if !text.is_empty() {
        host.close().run_host().emit(&agent_text(&run.id, &clip_text(text, TERMINAL_REQUEST_LIMIT)));
    }
    // 샌드박스 켜기·게이트·완료 검사가 모두 이 상한 안에 끝나야 한다(ADR-217, N8)
    let deadline = TurnDeadline::start(gate_signals(&host.session_stop(), run), arrived, host.gate_deadline());
    let Some(checking) = CheckingGuard::enter(run) else {
        // 다른 검사가 돌고 있다(`serial`이 막아 와서는 안 된다). 통과시키지 않고 닫는다
        return FrontOutcome::Closed(close_failed(host, run, "[jangseung] 이 실행의 검사가 이미 돌고 있어 통과시키지 않고 실패로 닫습니다").await);
    };
    let entry = GateEntry { checking, deadline, text: text.to_owned() };

    // 2단계: 바뀐 것 없음 → 게이트. 카드 갈래는 옮기지 않았다(모르는 단계로 닫는다)
    let mut steps = 0;
    loop {
        steps += 1;
        if steps > MAX_STEPS {
            return FrontOutcome::Closed(close_failed(host, run, UNKNOWN_STEP_REASON).await);
        }
        match decide_turn_end(&turn_end_facts(host, run, &reads)) {
            TurnEndStep::RunGate => return FrontOutcome::ToGate(entry),
            TurnEndStep::Nothing => return FrontOutcome::Closed(StopOutcome::default()),
            TurnEndStep::FailPendingViolation => return FrontOutcome::Closed(fail_pending(host, run).await),
            TurnEndStep::FailViolation => return FrontOutcome::Closed(close_for_violation(host, run, &live_violation(run), false).await),
            TurnEndStep::NeedUnchanged => match read_unchanged(host).await {
                Ok(unchanged) => reads.unchanged = unchanged,
                Err(error) => return FrontOutcome::Threw(entry, error),
            },
            TurnEndStep::SettleUnchanged => return FrontOutcome::Closed(settle_done(host, run, text).await),
            // 1단계에서 끝났어야 하는 결정이거나 옮기지 않은 카드 갈래·알아보지 못한 결정이다. 통과시키지 않고 닫는다
            TurnEndStep::NeedGit { .. }
            | TurnEndStep::GitFailed
            | TurnEndStep::NeedFingerprint
            | TurnEndStep::ReadOnlyFail { .. }
            | TurnEndStep::ReadOnlyDone
            | TurnEndStep::RunDoneTests
            | TurnEndStep::NeedCardScope
            | TurnEndStep::CardRetry
            | TurnEndStep::CardExhausted => return FrontOutcome::Closed(close_failed(host, run, UNKNOWN_STEP_REASON).await),
        }
    }
}

// ───────────────────────── 엔진 연결 ─────────────────────────

/// 진짜 세션의 앞쪽 효과. 작업 복사본의 Git·세션의 담아 둔 위반·열린 터미널의 감시 등록부를 읽는다
pub struct EngineFrontHost {
    violation: EngineViolationHost,
    revert: EngineRevertEffects,
    boot: Arc<LiveBoot>,
    /// 열린 터미널의 감시 등록부. 이어지지 않았으면(`None`) 감시를 읽을 수 없는 것이고 [`verify_watch`]가 문제로 읽는다
    watches: Option<Arc<WatchRegistry>>,
}

impl EngineFrontHost {
    /// 이 세션의 켜기 상태(게이트 단계가 프로젝트 값을 읽는다)
    pub(super) fn boot(&self) -> &Arc<LiveBoot> {
        &self.boot
    }
}

impl FrontHost for EngineFrontHost {
    fn violation(&self) -> &dyn ViolationHost {
        &self.violation
    }

    fn revert(&self) -> &dyn RevertEffects {
        &self.revert
    }

    fn watch(&self) -> Option<Arc<dyn WatchProbe>> {
        let registry = self.watches.as_ref()?;
        // 감시는 샌드박스 id를 열쇠로 등록된다(`target.sandbox_id`). 세션 id로 한 번 더 찾지 않는다(틀린 열쇠의 감시는 "등록 없음"이다, ADR-339)
        let control = registry.get(self.boot.sandbox_id())?;
        Some(control)
    }

    fn pending_violation_set(&self) -> bool {
        self.boot.has_pending_violation()
    }

    fn take_pending_violation(&self) -> Option<String> {
        self.boot.take_pending_violation()
    }

    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async move {
            let mut repo = self.boot.checked_repo()?;
            pending_fingerprint(&mut repo).await.map_err(|fail| format!("작업 복사본의 지문을 읽지 못했습니다: {}", fail_text(&fail)))
        })
    }

    fn pending_files(&self) -> BoxFut<'_, Result<Vec<String>, String>> {
        self.revert.pending_files()
    }

    fn pending_excluded_files(&self) -> BoxFut<'_, Result<Vec<String>, String>> {
        Box::pin(async move {
            let mut repo = self.boot.checked_repo()?;
            pending_excluded_files(&mut repo).await.map_err(|fail| fail_text(&fail))
        })
    }

    fn session_stop(&self) -> Arc<Cancel> {
        self.boot.stop_arc()
    }
}

impl EngineApp {
    /// 세션 하나의 턴 끝 앞쪽 호스트. 이 엔진이 만든 세션이 아니거나 만드는 중이면 없다(`Err`). 어디에도 잇지 않았다.
    /// `watches`가 `None`이면 감시를 읽을 수 없는 것이라 턴 끝이 실행을 실패로 닫는다
    pub async fn terminal_front_host(&self, id: &str, watches: Option<Arc<WatchRegistry>>) -> Result<EngineFrontHost, String> {
        let violation = self.terminal_violation_host(id).await?;
        let (boot, shared) = (violation.close_host().boot().clone(), violation.close_host().shared().clone());
        let revert = EngineRevertEffects::new(boot.clone(), shared, id);
        Ok(EngineFrontHost { violation, revert, boot, watches })
    }
}
