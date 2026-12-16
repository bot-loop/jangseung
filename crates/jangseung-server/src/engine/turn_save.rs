//! 터미널 턴 끝의 통과 뒤 저장과 잡기(H6e-5b-2, ADR-335, #1800). `apps/studio/lib/server/sessions.ts`의 `finishTerminalTurn` 가운데 통과 갈래(`detachRun`·`terminalSaving`부터 `expectStaged`·`expectExcluded`·
//! `terminalResult`·`saveCheckpoint(..., onCommitted)`·저장 뒤 판정·`done` 이벤트·`settleTerminalRun`)와 저장 결과의 `Moved`(재시도·소진), `catch`의 `landed`(남은 체크포인트)를 옮겼다.
//! **어디에도 잇지 않았다**: 부르는 자리는 `TerminalHooks::stop`(H6e-6)이고 시험이 [`turn_end_save`]를 직접 부른다. 앞 조각(`turn_front`·`turn_gate`)이 [`PassEntry`]를 돌려줘야만 여기에 온다.
//!
//! **이 조각은 실행을 통과로 닫는 유일한 자리다.** 닫기는 `settle_terminal_run_unless_violation`(위반이 적혀 있으면 닫기를 시작하지 않는다) 하나뿐이고, 그 앞에 아래를 모두 지난다.
//!
//! # 순서
//! 저장 효과 만들기(기다림) → **한 동기 구간**(`await` 없음): 세션의 미룬 위반·세션 멈춤·실행 취소(한도로 인한 취소 포함)·턴 상한·실행의 위반·닫힘을 다시 보고 `set_phase(Saving)`(R3)
//! → `CommitFacts`를 게이트 스냅샷에서 한 번 조립(R14) → `save_checkpoint` → 결과 처리(`Passed`·`Moved`·`Closed`·`Failed`) → `Failed`와 패닉은 `catch`(`landed`를 읽어 분류) → `finally`(`checking`·`Saving`).
//!
//! # 막는 쪽/여는 쪽 (함수를 부르는 자리마다)
//! - **여는 쪽은 `SaveResult::Passed`가 `FailViolation`이 아니고 `settle_terminal_run_unless_violation`이 `Closed`를 낼 때뿐이다.** 그 앞에서 막힌 것은 모두 닫는 쪽으로 간다:
//!   저장 앞(통과 판정에서 `Saving`까지 같은 구간)의 재확인, 저장이 끝난 뒤 위반 판정(저장 효과가 **마지막으로** 읽는다), 닫기 직전의 미룬 위반·취소, 닫기를 시작하는 잠금 안의 위반 읽기.
//! - 커밋될 내용과 검증한 내용: `CommitFacts`는 [`PassEntry::gate`]에서, 파일 표(`tracked`)는 [`PassEntry::tracked`]에서 **한 번만** 읽는다. 저장 앞에서 `sync`를 다시 돌리지 않는다(돌리면 게이트가 본 것과 다른 표로 견준다).
//!   저장 앞의 쓰기는 `Saving`이 막는다(쓰기 훅은 `terminal_busy`). 뚫려도 커밋 안의 양방향 대조가 `StagedMismatch`로 막는다.
//! - `Moved`: 게이트 밖 사유 한 번을 세고(`unsettled_attempts`) 상한은 게이트 쪽 횟수와 합쳐 코어(`decide_gate_outcome`)가 정한다. 재시도를 비켜 가는 길은 없다.
//! - `catch`의 `landed`: 저장이 던진 오류의 체크포인트는 `on_committed`로 받은 sha로만 읽는다(`landed_checkpoint`). 없으면 "없음", 읽지 못하면 "모름"이고 둘 다 남았다고 보지 않는다(닫는 쪽).
//!   남았다고 읽는 것은 **그 sha가 지금 HEAD일 때뿐**이다.
//! - 모르는 결과·상한 초과·읽지 못한 칸은 통과가 아니라 닫는 쪽이다.
//!
//! # 위반이 사라지지 않는 규칙 (e-3 독립 검토의 조건 1·2, #1780)
//! 위반으로 닫는 갈래는 `abandon_for_violation`이고, 위반이 아닌 이유로 닫는 모든 길 뒤에 `carry_run_violation`을 부른다. 저장 중에 `Intake::Saving`으로 실행에 적힌 위반은 저장 효과가 읽어 통과 판정에서 `FailViolation`이 된다.
//!
//! # Node와 다른 점
//! 1. 저장 앞의 재확인에 **한도로 멈추는 중**(`limit_reason == budget`)을 더했다. 한도 판정은 단계를 `취소 중`으로 바꾼 뒤에야 취소 신호를 세우는데(`terminal_telemetry`), 그 사이에 `취소 중 → 저장 중` 전이가 허용되므로 신호만 보면 놓친다.
//! 2. 통과로 닫기 직전에 세션의 미룬 위반과 실행 취소를 다시 본다(`settle_done`과 같은 규칙, 닫는 쪽). Node는 한 스레드라 그 사이에 끼어들 수 없다.
//! 3. 이미 다른 쪽이 닫은 실행은 "검증 통과" 글을 돌려주지 않는다(빈 답). Node는 닫기가 아무것도 하지 않아도 통과 글을 돌려준다.
//! 4. 저장 뒤 `Moved`도 돌려주기 전에 미룬 위반·멈춤·취소·상한·위반·닫힘을 다시 본다(`recheck_before_pass`). Node는 `violation:false`로 고정한다. 더 막는 쪽이다.
//! 5. `done` 이벤트는 위반이 이미 적혀 있으면 내지 않는다(Node는 낸다). 이벤트와 닫기 사이에 오는 위반은 닫기가 막지만 `done`이 먼저 나갈 수 있다(알림만 어긋난다).
//! 6. 저장 효과를 만들지 못하면(세션이 없음 등) 저장하지 않고 `catch`(오류로 닫기)로 간다.
//! 7. 패닉은 잡아 `catch`로 보낸다(Node는 예외가 곧 `catch`다). 패닉 뒤 남은 체크포인트도 `on_committed`로 받은 sha로 읽는다.
//! 8. 이 함수가 끝나기 전에 실행이 열린 채 단계만 `저장 중`으로 남았으면(버려짐·알아보지 못한 길) `Running`으로 돌린다(`SavingGuard`). 닫힌 실행에는 아무 일도 하지 않는다.
//! 9. `gateRepeat`(#1568) 알림은 옮기지 않았다(게이트 단계와 같다). 컨테이너 방식(`pause`)은 옮기지 않았다: 이 컴퓨터 방식의 `unguardedWrites`만 쓴다.

use std::collections::BTreeMap;
use std::sync::Arc;

use jangseung_guard::js_json::{self, object, JsValue};
use jangseung_io::gate_state::GateSnapshot;
use jangseung_session::claim::Phase;
use jangseung_session::terminal::turn_end::{decide_gate_outcome, GateFacts, GateKind, GatePath, GateStep, SavedStep};
use jangseung_session::terminal::turn_end_rest::Landed;
use jangseung_session::outcome::FinishedStatus;
use serde_json::Value;
use tokio::time::Instant;

use super::checkpoint_hooks::OnCommitted;
use super::checkpoint_commit::CommitFacts;
use super::checkpoint_save::{landed_checkpoint, save_checkpoint, EngineSaveEffects, SaveEffects, SaveRequest, SaveResult};
use super::close_run::{abandon_terminal_run, settle_terminal_run_unless_violation, Abandon, SettleOutcome, Settled};
use super::serve::EngineApp;
use super::terminal_core::BoxFut;
use super::terminal_gateway::StopOutcome;
use super::terminal_run::{ActiveRun, RunHost};
use super::terminal_verification::{Verification, TERMINAL_MAX_VERIFY_ATTEMPTS};
use super::terminal_watch::WatchRegistry;
use super::turn_front::{close_for_violation, close_for_violation_kept, fail_pending, live_violation, reply, FrontHost, GateEntry, CANCELLED_REASON};
use super::turn_gate::{catch, close_cancelled, close_on_deadline, close_unknown_verdict, exhaust, moved_unsettled, recheck_before_pass, retry_or_close, terminal_result_of, truthy, CatchPanic, EngineGateStageHost, GateStageHost, Inner, Landing, PassEntry, Thrown};
use super::violation_run::carry_run_violation;
use jangseung_session::terminal::EndStatus;

// ───────────────────────── 효과 ─────────────────────────

/// 저장 단계가 세션에서 만들고 읽는 것. 진짜는 [`EngineSaveStageHost`], 시험은 가짜를 끼운다
pub trait SaveStageHost: Send + Sync {
    /// 게이트 단계와 같은 호스트(앞쪽 호스트·닫기·최대 턴 글)
    fn gate_host(&self) -> &dyn GateStageHost;
    /// 저장 효과. 만들지 못하면 `Err`(통과가 아니라 `catch`로 간다). `HeadMoved` 때의 Git 맞추기(`ReconcileFn`, R4)는 이 효과가 쥔다
    fn save_effects<'a>(&'a self, run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<dyn SaveEffects>, String>>;
}

// ───────────────────────── 순수 조각 ─────────────────────────

/// 저장 앞의 재확인에서 막힌 까닭. 모두 닫는 쪽이다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    /// 세션에 미뤄 둔 위반이 있다
    Pending,
    /// 세션을 멈추는 신호가 서 있다
    Stop,
    /// 실행이 취소됐거나 한도로 멈추는 중이다
    Cancelled,
    /// 턴 상한이 지났다
    Deadline,
    /// 실행에 위반이 적혀 있다
    Violation,
    /// 이미 닫혔다
    Closed,
    /// 닫히지 않았는데 저장 단계로 넘길 수 없다(점유가 다르거나 이미 저장 중: 알아보지 못한 상태)
    Refused,
}

/// 통과 판정에서 `set_phase(Saving)`까지 **한 동기 구간**(R3, `await` 없음). 판정에 쓴 사실과 단계 바꾸기 사이에 다른 쪽이 끼어들 틈이 없게 `run.terminal()` 잠금을 쥔 채
/// 위반 읽기·닫힘 읽기·단계 바꾸기를 한다(위반 접수·닫기 시작이 같은 잠금에서 일한다). 하나라도 서 있으면 단계를 바꾸지 않는다
fn enter_saving(front: &dyn FrontHost, run: &Arc<ActiveRun>, entry: &GateEntry) -> Result<(), Block> {
    if front.pending_violation_set() {
        return Err(Block::Pending);
    }
    if front.session_stop().is_cancelled() {
        return Err(Block::Stop);
    }
    if run.cancel.is_cancelled() {
        return Err(Block::Cancelled);
    }
    if run.deadline.is_cancelled() || entry.deadline.signals().turn_deadline.is_cancelled() {
        return Err(Block::Deadline);
    }
    let state = run.terminal();
    if state.violation.is_some() {
        return Err(Block::Violation);
    }
    // 한도로 멈추는 중이다: 단계는 `취소 중`으로 바뀌었고 취소 신호는 곧 선다(`취소 중 → 저장 중`이 허용되므로 신호만 보면 놓친다)
    if state.limit_reason == Some("budget") {
        return Err(Block::Cancelled);
    }
    let session = front.close().run_host().state();
    if session.terminal_run_closed(run.ticket) {
        return Err(Block::Closed);
    }
    // `진행 → 저장 중`만 넘긴다(#1801 독립 검토). `취소 중`은 취소가 이미 시작됐다는 뜻이다(신호가 아직 서지 않았어도)
    if !session.begin_saving(run.ticket) {
        let cancelling = session.claim_view().phase == Some(Phase::Cancelling);
        return Err(if cancelling { Block::Cancelled } else { Block::Refused });
    }
    drop(state);
    Ok(())
}

/// `checksOf(result)`: 옛 `formatCheckedCoverage`와 같은 모양(`stage`·`name`·`ok`·`detail`)만 JSON 글로 만든다. 값이 없는 키는 쓰지 않는다(`JSON.stringify`와 같다)
fn checks_of(checks: &[JsValue]) -> String {
    let list: Vec<JsValue> = checks
        .iter()
        .map(|check| object(vec![("stage", check.prop("stage").cloned()), ("name", check.prop("name").cloned()), ("ok", check.prop("ok").cloned()), ("detail", check.prop("detail").cloned())]))
        .collect();
    js_json::to_native(&JsValue::Arr(list))
}

/// 커밋 입력(`checkpointBody(passed, false, { unguardedWrites: pause === undefined })`·`checkpointTrailers(passed)`의 입력). **게이트 스냅샷 한 장에서만** 만든다(R5·R14).
/// 이 컴퓨터 방식은 검사 동안 멈출 컨테이너가 없어 `unguarded_writes`가 늘 참이다(#850)
pub fn commit_facts_of(gate: &GateSnapshot, text: &str, max_turns: bool) -> CommitFacts {
    let report = gate.report.as_ref().filter(|report| truthy(Some(report)));
    CommitFacts {
        report_json: report.map(js_json::to_native),
        report_unserializable: false,
        checks_json: checks_of(&gate.checks),
        verify_attempts: f64::from(gate.attempts),
        summary: text.to_owned(),
        passed_stages: gate.passed_stages.clone(),
        verify: None,
        incomplete: max_turns.then(|| "max_turns".to_owned()),
        unguarded_writes: true,
    }
}

fn short_of(checkpoint: &Value) -> Option<String> {
    let short = checkpoint.get("shortSha").and_then(Value::as_str).filter(|short| !short.is_empty());
    short.map(str::to_owned).or_else(|| checkpoint.get("sha").and_then(Value::as_str).map(|sha| sha.chars().take(7).collect()))
}

fn agent_event(run_id: &str, event: JsValue) -> JsValue {
    object(vec![("type", Some(JsValue::str("agent"))), ("runId", Some(JsValue::str(run_id))), ("event", Some(event))])
}

/// `onEvent({ type: 'stage', stage: 'checkpoint', source: 'platform' })`
fn stage_event(run_id: &str) -> JsValue {
    agent_event(run_id, object(vec![("type", Some(JsValue::str("stage"))), ("stage", Some(JsValue::str("checkpoint"))), ("source", Some(JsValue::str("platform")))]))
}

/// 통과로 닫을 때의 사유 글(`text || …`)
fn done_summary(text: &str, checkpointed: bool) -> String {
    if !text.is_empty() {
        text.to_owned()
    } else if checkpointed {
        "검증을 통과해 체크포인트를 남겼습니다.".to_owned()
    } else {
        "바꾼 파일 없이 끝났습니다.".to_owned()
    }
}

fn pass_message(short: Option<&str>) -> String {
    match short {
        Some(short) => format!("[jangseung] 검증 통과 — 체크포인트 {short}"),
        None => "[jangseung] 검증 통과 — 남길 변경이 없어 체크포인트는 만들지 않았습니다".to_owned(),
    }
}

fn kept_text(short: &str) -> String {
    format!("검증을 통과한 내용은 체크포인트 {short}로 남겼고, 저장하는 동안 감지된 일이라 그 체크포인트는 그대로 둡니다.")
}

// ───────────────────────── 본체 ─────────────────────────

/// 안쪽 흐름의 끝. `Threw`는 바깥이 `catch`로 보낸다(`Option<Landing>`은 저장이 이미 읽어 준 남은 체크포인트이고 없으면 `on_committed`의 sha로 읽는다)
enum Flow {
    Done(StopOutcome),
    Threw(Thrown, Option<Landing>),
}

fn from_inner(inner: Inner) -> Flow {
    match inner {
        Inner::Closed(answer) | Inner::Feedback(answer) => Flow::Done(answer),
        Inner::Threw(thrown) => Flow::Threw(thrown, None),
        // 통과는 이 조각이 만들지 않는다(재확인·재시도·소진·닫기만 돌려준다). 만들어졌다면 알아보지 못한 길이다: 닫는 쪽
        Inner::Pass(_) => Flow::Threw(Thrown::plain("저장 단계가 알아보지 못한 결과를 받았습니다"), None),
    }
}

/// 저장 앞에서 막혔다. 재확인이 막은 것과 같은 글로 닫는다(`recheck_before_pass`와 같다)
async fn close_blocked(front: &dyn FrontHost, run: &Arc<ActiveRun>, entry: &GateEntry, block: Block) -> Flow {
    match block {
        Block::Pending => Flow::Done(fail_pending(front, run).await),
        Block::Stop => Flow::Threw(Thrown::cancelled(), None),
        Block::Cancelled => Flow::Done(close_cancelled(front, run).await),
        Block::Deadline => Flow::Done(close_on_deadline(front, run, entry).await),
        Block::Violation => Flow::Done(close_for_violation(front, run, &live_violation(run), false).await),
        Block::Closed => {
            // 다른 길로 이미 닫힌 실행이다. 닫은 쪽이 가져가지 않은 위반은 다음 실행으로 넘긴다
            carry_run_violation(front.violation(), run).await;
            Flow::Done(StopOutcome::default())
        }
        // 열린 채 두지 않고 실패로 닫는다(#1801 독립 검토)
        Block::Refused => Flow::Done(close_unknown_verdict(front, run).await),
    }
}

/// 저장이 끝난 뒤의 통과 처리: 위반이면 체크포인트를 둔 채 위반으로 닫고, 아니면 `done` 이벤트와 통과로 닫기
#[allow(clippy::too_many_arguments)]
async fn after_passed(
    front: &dyn FrontHost,
    run: &Arc<ActiveRun>,
    after: SavedStep,
    violation: Option<String>,
    checkpoint: Option<Value>,
    passed: &JsValue,
    text: &str,
    max_turns: bool,
    verified: bool,
) -> StopOutcome {
    let checkpointed = checkpoint.is_some();
    let short = checkpoint.as_ref().and_then(short_of);
    let kept = short.as_deref().map(kept_text);
    // 저장하는 동안 위반이 왔으면(`terminal_violation`이 이 실행의 위반으로 적었다) 통과로 닫지 않는다(S1). 체크포인트는 그대로 두고 그 뒤 변경만 되돌린다
    if after == SavedStep::FailViolation {
        let reason = violation.unwrap_or_else(|| live_violation(run));
        return close_for_violation_kept(front, run, &reason, false, kept.as_deref()).await;
    }
    // 닫기 직전에 세션의 미룬 위반과 실행 취소를 한 번 더 본다(`settle_done`과 같은 규칙)
    if front.pending_violation_set() {
        return fail_pending(front, run).await;
    }
    // 한도 판정은 표시를 먼저 적고 취소 신호를 나중에 세운다: 표시만 서도 취소로 닫는다(#1801 독립 검토)
    if run.cancel.is_cancelled() || run.terminal().limit_reason == Some("budget") {
        let summary = abandon_terminal_run(front.close(), run, &Abandon { status: EndStatus::Cancelled, reason: Some(CANCELLED_REASON), platform_failure: None, outcome_known: false }).await;
        carry_run_violation(front.violation(), run).await;
        return reply(&summary);
    }
    // 위반이 이미 적혀 있으면 `done`을 내지 않는다(닫기가 막을 것이다)
    if run.terminal().violation.is_none() {
        front.close().run_host().emit(&agent_event(&run.id, object(vec![("type", Some(JsValue::str("done"))), ("result", Some(passed.clone()))])));
    }
    let summary = done_summary(text, checkpointed);
    let finished = Settled { status: FinishedStatus::Done, summary: &summary, incomplete: max_turns.then_some("max_turns"), unguarded_writes: verified };
    match settle_terminal_run_unless_violation(front.close(), run, &finished).await {
        SettleOutcome::Closed => StopOutcome { feedback: None, message: Some(pass_message(short.as_deref().filter(|_| checkpointed))) },
        SettleOutcome::AlreadyClosed => {
            // 다른 쪽이 먼저 닫았다. 통과했다고 말하지 않고, 그쪽이 가져가지 않은 위반이 남았으면 사라지지 않게 넘긴다
            carry_run_violation(front.violation(), run).await;
            StopOutcome::default()
        }
        SettleOutcome::Violation(reason) => close_for_violation_kept(front, run, &reason, false, kept.as_deref()).await,
        // 저장 중에는 취소를 받지 않아(`begin_saving`·`cancel_run`) 닿지 않는 갈래다. 닿으면 통과로 닫지 않고 취소로 닫는다(체크포인트는 그대로 두고 그 뒤 변경만 되돌린다)
        SettleOutcome::Cancelling => close_cancelled(front, run).await,
    }
}

/// 저장 뒤 `Moved`: 통과시킨 뒤 커밋하기 전에 내용이 바뀌었다. 게이트 밖 사유 한 번을 세고 재시도나 소진으로 보낸다(R8)
#[allow(clippy::too_many_arguments)]
async fn after_moved(host: &dyn SaveStageHost, run: &Arc<ActiveRun>, entry: &GateEntry, verification: &Arc<Verification>, files: &[String], started: Instant) -> Flow {
    let gate_host = host.gate_host();
    let front = gate_host.front();
    run.terminal().committed_sha = None;
    let (outcome, unsettled_summary) = moved_unsettled(run, files);
    // 되붙인 실행에 그 사이 위반·취소·상한이 왔으면 피드백으로 열어 두지 않고 닫는다(Node는 고정하지만 더 막는 쪽이다)
    if let Some(blocked) = recheck_before_pass(front, run, entry).await {
        return from_inner(blocked);
    }
    let facts = {
        let state = run.terminal();
        GateFacts {
            path: GatePath::Gate,
            outcome: GateKind::Retry,
            // 저장 중이라 취소를 받지 않았고 턴 상한은 게이트 앞에서 이미 정했다(위의 재확인이 지금 것을 봤다)
            cancelled: false,
            max_turns_limit: false,
            violation: false,
            unsettled_attempts: state.unsettled_attempts,
            gate_attempts: verification.gate.attempts(),
            max_attempts: TERMINAL_MAX_VERIFY_ATTEMPTS,
        }
    };
    match decide_gate_outcome(&facts) {
        GateStep::Retry => {
            let feedback = match &outcome {
                jangseung_io::gate_host::GateOutcome::Retry { feedback } => feedback.clone(),
                _ => super::turn_gate::GATE_FAILED_FEEDBACK.to_owned(),
            };
            from_inner(retry_or_close(front, run, feedback).await)
        }
        GateStep::Exhaust { max_turns, attempts } => Flow::Done(exhaust(gate_host, run, verification, &outcome, unsettled_summary, max_turns, attempts, started).await),
        // 알아보지 못한 결과다. 열린 채 두지 않고 실패로 닫는다
        _ => Flow::Done(close_unknown_verdict(front, run).await),
    }
}

/// 통과 뒤 저장의 안쪽 흐름
#[allow(clippy::too_many_arguments)]
async fn save_flow(host: &dyn SaveStageHost, run: &Arc<ActiveRun>, entry: &GateEntry, verification: &Arc<Verification>, gate: &GateSnapshot, tracked: BTreeMap<String, String>, started: Instant, max_turns_reached: bool) -> Flow {
    let gate_host = host.gate_host();
    let front = gate_host.front();
    // 앞 시도의 sha가 남아 있으면 `landed`가 엉뚱한 커밋을 읽는다(`state.committedSha = undefined`)
    run.terminal().committed_sha = None;

    // 기다리는 일은 모두 여기서 끝낸다: 아래 재확인부터 단계 바꾸기까지는 `await`가 없다
    let effects = match host.save_effects(run).await {
        Ok(effects) => effects,
        Err(error) => return Flow::Threw(Thrown::plain(error), Some(Landing::none())),
    };
    let text = entry.text.as_str();
    let max_turns = max_turns_reached || run.terminal().limit_reason == Some("max_turns");
    // 결과 요약(`terminalResult`)과 커밋 입력은 게이트 스냅샷 한 장에서 만든다(R5·R14). 턴 상한에 닿아 게이트만 통과한 실행은 하다 만 것으로 표시한다(#B5)
    let mut passed = match terminal_result_of(run, verification, gate, "done", text, "pass", started) {
        Ok(result) => result,
        Err(error) => return Flow::Threw(Thrown::plain(error), Some(Landing::none())),
    };
    if max_turns {
        if let JsValue::Obj(fields) = &mut passed {
            fields.set("incomplete", JsValue::str("max_turns"));
        }
    }
    let facts = commit_facts_of(gate, text, max_turns);
    let request_text = run.terminal().request.clone();
    let on_committed: OnCommitted = {
        let sink = run.clone();
        Arc::new(move |sha: &str| {
            sink.terminal().committed_sha = Some(sha.to_owned());
            Ok(())
        })
    };

    // 통과 판정 → 저장 단계. 여기서 막히면 저장하지 않는다
    if let Err(block) = enter_saving(front, run, entry) {
        return close_blocked(front, run, entry, block).await;
    }

    if gate.verified {
        front.close().run_host().emit(&stage_event(&run.id));
    }
    // 커밋이 견주는 표는 게이트 뒤 마지막 동기화의 표 한 장이다(R14). 클로저는 같은 값을 돌려준다
    let table = tracked;
    let tracked_fn = move || table.clone();
    let request = SaveRequest { run_id: &run.id, request: &request_text, request_is_answer: false, facts: &facts, tracked: &tracked_fn, on_committed: Some(on_committed), gate_checks: Some(gate.checks.clone()) };
    match save_checkpoint(&*effects, &request).await {
        SaveResult::Passed(saved) => Flow::Done(after_passed(front, run, saved.after, saved.violation, saved.checkpoint, &passed, text, max_turns, gate.verified).await),
        SaveResult::Moved { files } => after_moved(host, run, entry, verification, &files, started).await,
        SaveResult::Closed { summary } => {
            // 게이트가 도는 사이 HEAD가 움직여 되돌리고 실패로 닫았다
            carry_run_violation(front.violation(), run).await;
            Flow::Done(reply(&summary))
        }
        SaveResult::Failed(failed) => {
            let landing = Landing { state: failed.landed, short_sha: failed.landed_checkpoint.as_ref().and_then(short_of) };
            Flow::Threw(Thrown::plain(failed.message), Some(landing))
        }
    }
}

/// 저장이 던진(또는 패닉한) 오류의 남은 체크포인트를 읽는다(R9). `on_committed`로 받은 sha가 없으면 커밋하지 않았다. 세션이 멈췄으면 읽지 않는다(`catch`의 `stopped`가 먼저다).
/// 읽다가 패닉하거나 효과를 만들지 못하면 "모름"이다(남았다고 보지 않는다)
async fn read_landing(host: &dyn SaveStageHost, run: &Arc<ActiveRun>) -> Landing {
    let Some(sha) = run.terminal().committed_sha.clone() else { return Landing::none() };
    if host.gate_host().front().session_stop().is_cancelled() {
        return Landing::none();
    }
    let unknown = || Landing { state: Landed::Unknown, short_sha: None };
    let read = CatchPanic(Box::pin(async {
        let Ok(effects) = host.save_effects(run).await else { return unknown() };
        let landed = landed_checkpoint(&*effects, &run.id, Some(&sha)).await;
        Landing { state: landed.state, short_sha: landed.checkpoint.as_ref().and_then(short_of) }
    }))
    .await;
    read.unwrap_or_else(|_| unknown())
}

/// 단계가 `저장 중`인 채 열린 실행이 남지 않게 한다. 닫힌 실행·`저장 중`이 아닌 실행에는 아무 일도 하지 않는다(`reattach_terminal_run`이 한 자물쇠에서 판정한다).
/// 정상 끝(닫기가 점유를 풀었다)·재시도(저장이 이미 되붙였다)에서는 할 일이 없고, 버려졌거나 알아보지 못한 길에서만 일한다
struct SavingGuard<'a> {
    host: &'a dyn RunHost,
    run: Arc<ActiveRun>,
}

impl Drop for SavingGuard<'_> {
    fn drop(&mut self) {
        self.host.state().reattach_terminal_run(self.run.ticket);
    }
}

/// 터미널 턴 끝의 통과 뒤 저장. 게이트 단계가 돌려준 [`PassEntry`]를 받아 끝까지 쥔다: 어떤 끝에서도 `checking`이 내려간다(`PassEntry`가 떨어질 때).
/// `run.serial`을 쥔 채 부른다. 던지지 않는다: 오류·패닉·중단은 안에서 `catch`로 보낸다
pub async fn turn_end_save(host: &dyn SaveStageHost, run: &Arc<ActiveRun>, pass: PassEntry) -> StopOutcome {
    let PassEntry { entry, verification, gate, tracked, started, unsettled_attempts: _, max_turns_reached } = pass;
    let gate_host = host.gate_host();
    let _saving = SavingGuard { host: gate_host.front().close().run_host(), run: run.clone() };
    let flow = match CatchPanic(Box::pin(save_flow(host, run, &entry, &verification, &gate, tracked, started, max_turns_reached))).await {
        Ok(flow) => flow,
        Err(message) => Flow::Threw(Thrown::plain(format!("저장 중 비정상 종료: {message}")), None),
    };
    match flow {
        Flow::Done(answer) => answer,
        Flow::Threw(thrown, landing) => {
            let landing = match landing {
                Some(landing) => landing,
                None => read_landing(host, run).await,
            };
            catch(gate_host, run, &entry, thrown, &landing).await
        }
    }
}

// ───────────────────────── 엔진 연결 ─────────────────────────

/// 진짜 세션의 저장 단계 효과. 게이트 단계 호스트에 저장 효과 만들기를 더한다
pub struct EngineSaveStageHost {
    gate: EngineGateStageHost,
    app: Arc<EngineApp>,
    id: String,
}

impl SaveStageHost for EngineSaveStageHost {
    fn gate_host(&self) -> &dyn GateStageHost {
        &self.gate
    }

    fn save_effects<'a>(&'a self, run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<dyn SaveEffects>, String>> {
        Box::pin(async move {
            let close = Arc::new(self.app.terminal_close_host(&self.id).await?);
            // `HeadMoved` 때의 Git 맞추기: 저장 중이라 풀지 않는다(`allow_unwind: false`, R4)
            let reconcile = close.save_reconcile_fn(run.clone());
            let effects = EngineSaveEffects::new(close.boot().clone(), close.shared().clone(), &self.id, run.clone(), reconcile, self.app.merge_preview_wire());
            Ok(Arc::new(effects) as Arc<dyn SaveEffects>)
        })
    }
}

impl EngineApp {
    /// 세션 하나의 턴 끝 저장 단계 호스트. 이 엔진이 만든 세션이 아니거나 만드는 중이면 없다(`Err`). 어디에도 잇지 않았다
    pub async fn terminal_save_stage_host(self: &Arc<Self>, id: &str, watches: Option<Arc<WatchRegistry>>) -> Result<EngineSaveStageHost, String> {
        let gate = self.terminal_gate_stage_host(id, watches).await?;
        Ok(EngineSaveStageHost { gate, app: self.clone(), id: id.to_owned() })
    }
}
