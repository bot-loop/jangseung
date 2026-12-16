//! 감시 위반 접수와 CLI 종료·턴 실패의 터미널 실행 닫기(H6e-3, ADR-330, #1788). `apps/studio/lib/server/sessions.ts`의 `terminalViolation`·`terminalCliEnded`·`terminalTurnFailed`를 옮겼다.
//! **어디에도 잇지 않았다**: 감시의 `report` 콜백과 `TerminalHooks`의 `session_end`·`stop_failure` 덮어쓰기는 H6e-6이 한다. 시험이 이 모듈의 함수를 직접 부른다.
//! 세션 멈추기의 두 단계(`clear_violation`·`settle_terminal_run`)는 `stop_run.rs`가 이 조각에서 채웠다.
//!
//! # 위반 접수의 세 갈래와 잠금 규칙(R1′)
//! Node는 한 스레드라 "위반을 읽는 일"과 "닫기를 시작하는 일" 사이에 다른 일이 끼어들 수 없다. 이 엔진은 훅이 진짜 동시에 돈다.
//! 위반이 `Settle` 판정 뒤·닫기 시작 앞에 들어오면, 위반을 쓴 쪽은 "저장 중"으로 읽어 실행에 적고 끝낸 쪽은 이미 `done`으로 닫아 **통과한 실행에 위반이 붙지 않고 사라진다**.
//! 그래서 두 쪽이 **같은 잠금(`run.terminal()`) 아래서** 서로를 본다.
//! - 접수(`intake`): 잠금을 쥔 채 실행이 열려 있는지(또는 저장 중인지)를 수명 코어에 묻고, 열려 있으면 그 자리에서 `violation`을 적는다. 닫는 중이면 적지 않고 다음 실행의 몫으로 담는다.
//! - 통과로 닫기(`close_run::settle_terminal_run_unless_violation`): 같은 잠금을 쥔 채 `violation`을 읽고, 없을 때만 닫기를 시작한다.
//! - 위반으로 닫기(`close_run::abandon_for_violation`): 같은 잠금을 쥔 채 닫기를 시작하고 성공하면 `violation`을 가져간다. 가져가는 쪽이 닫은 쪽이라 위반을 두 번 처리하거나 아무도 처리하지 않는 틈이 없다.
//! 잠금 순서: `run.terminal()` → 수명 코어 잠금. 코어는 `run.terminal()`을 잡지 않는다. 잠금을 쥔 채 `await`하지 않는다.
//!
//! | 접수 때 실행의 상태 | 접수가 하는 일 | 끝에 |
//! |---|---|---|
//! | 세션이 멈추는 중·멈춤 | 아무것도 남기지 않는다 | - |
//! | 열림(`진행`) | 실행에 적고 경고 이벤트, `serial`을 기다려 실패로 닫는다 | 실패로 닫힘. 다른 쪽이 먼저 닫았으면 다음 실행의 몫으로 담는다 |
//! | 저장 중 | 실행에 적고 경고 이벤트 | 저장 뒤 판정(턴 끝 본체)이 읽고 통과로 닫지 않는다 |
//! | 닫는 중·닫힘·실행 없음·취소 중 | 알림 이벤트, 다음 실행의 몫으로 담는다 | 다음 실행이 한 번 가져간다 |
//!
//! 담는 쪽(`LiveBoot::put_pending_violation`)은 담은 뒤 세션이 멈췄는지 다시 본다: 멈추기가 `clear_violation`을 이미 돈 뒤에 담았으면 스스로 지운다(멈춘 세션에 위반이 남지 않는다).
//!
//! # Node와 다른 점
//! 1. 접수가 열린 실행에 적은 위반을 다른 쪽(취소·CLI 종료)이 먼저 닫아 처리하지 못했으면 다음 실행의 몫으로 담는다(Node는 실행과 함께 사라진다). CLI 종료·턴 실패가 닫은 실행에 남은 위반도 같다(`carry_run_violation`). 담는 쪽으로 틀리는 것이라 더 막는 쪽이다.
//! 2. 접수는 `async fn`이고 닫기가 끝나야 돌아온다(Node는 `void`로 띄운다). 감시 콜백이 띄울지는 이음 조각(H6e-6)이 정한다.
//! 3. 활동 기록(`noteCliEnded`·`noteTurnEnded`)은 이 엔진에 대상이 없어 하지 않는다(활동 기록을 만드는 훅이 없다).
//!
//! 이 모듈의 판정마다 막는 쪽/여는 쪽: 접수의 `Ignore`(세션이 죽었다)는 아무것도 남기지 않는 쪽이고, 그 밖의 모든 갈래는 위반을 어딘가에 남긴다(막는 쪽). 위반을 지우는 일은 세션이 멈추는 때뿐이다.
//! 다른 CLI(codex·opencode·commandcode)의 끝 갈래는 실험이라 옮기지 않는다. `TerminalHooks::session_end`의 `Err`가 그대로 막는다(이 조각은 그 처리기를 덮어쓰지 않는다).

use std::sync::Arc;

use jangseung_session::status::{SessionState, SessionStatus};
use jangseung_session::terminal::{CliEnded, EndStatus, ViolationRoute};
use jangseung_session::terminal_text::{api_error_kind, cli_ended_reason};

use super::close_run::{abandon_for_violation, abandon_terminal_run, Abandon, CloseHost, EngineCloseHost};
use super::serve::EngineApp;
use super::terminal_core::BoxFut;
use super::terminal_prompt::clip_text;
use super::terminal_run::{agent_warning, ActiveRun, RunHost};

/// 마지막 검증 결과를 사유에 실을 때 자르는 길이(`clipText(feedback, 4000)`)
const FEEDBACK_CLIP: usize = 4000;

/// 시험이 비동기 틈에 끼어드는 지점
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// 열린 실행에 위반을 적은 뒤, `serial`을 기다리기 전
    AfterOpenAccepted,
    /// 다음 실행의 몫으로 담기 직전
    BeforeDefer,
}

/// 접수가 세션에서 읽고 쓰는 것
pub trait ViolationHost: Send + Sync {
    fn close(&self) -> &dyn CloseHost;
    /// 세션이 살아 있는가(`terminalSessionAlive`: 멈추는 신호가 없고 상태가 `stopped`가 아니다)
    fn alive(&self) -> bool;
    /// 다음 실행의 몫으로 담는다. 앞에 담긴 것이 있으면 돌려준다(덮였다)
    fn put_pending(&self, reason: &str) -> Option<String>;
    fn clear_pending(&self);
    /// 시험용 끼우기 지점. 아무것도 하지 않는다
    fn at(&self, _point: Point) -> BoxFut<'_, ()> {
        Box::pin(async {})
    }
}

/// 접수의 결정(`terminalViolation`의 갈래)
#[derive(Debug, Clone)]
pub enum Intake {
    /// 세션이 멈추는 중이거나 멈췄다. 아무것도 남기지 않는다
    Ignored,
    /// 열린 실행이 있다. 위반을 그 실행에 적었다(닫는 것은 부른 쪽)
    Open(Arc<ActiveRun>),
    /// 체크포인트를 남기는 중인 실행이 있다. 위반을 그 실행에 적었다(저장 뒤 판정이 읽는다)
    Saving(Arc<ActiveRun>),
    /// 열린 실행이 없거나 닫는 중이다. 부른 쪽이 다음 실행의 몫으로 담는다
    Deferred,
}

/// 접수의 결정을 한 잠금에서 내리고 적는다(R1′). 위 모듈 설명의 표가 이 함수의 갈래다
pub fn intake(host: &dyn ViolationHost, reason: &str) -> Intake {
    intake_gap(host, reason, || {})
}

/// `intake`의 시험용 틈: 실행의 잠금을 쥔 뒤 갈래를 가르기 전에 `gap`을 부른다. 시험이 이 틈에 통과로 닫기를 끼워 넣어 그것이 잠금에서 기다리는지 본다
#[doc(hidden)]
pub fn intake_gap(host: &dyn ViolationHost, reason: &str, gap: impl FnOnce()) -> Intake {
    let rh = host.close().run_host();
    let alive = host.alive();
    let Some(run) = rh.runs().current() else {
        // 실행이 없다(표 0은 열린 실행이 아니다)
        return match rh.state().terminal_violation_route(0, alive) {
            ViolationRoute::Ignore => Intake::Ignored,
            ViolationRoute::CloseOpenRun | ViolationRoute::Defer => Intake::Deferred,
        };
    };
    let mut state = run.terminal();
    gap();
    match rh.state().terminal_violation_route(run.ticket, alive) {
        ViolationRoute::Ignore => Intake::Ignored,
        ViolationRoute::CloseOpenRun => {
            state.violation = Some(reason.to_owned());
            drop(state);
            Intake::Open(run)
        }
        ViolationRoute::Defer => {
            // 저장 중이면 그 실행의 위반으로 적는다. 닫는 중이거나 취소 중이면 다음 실행의 몫이다
            if rh.state().terminal_run_saving(run.ticket) {
                state.violation = Some(reason.to_owned());
                drop(state);
                Intake::Saving(run)
            } else {
                Intake::Deferred
            }
        }
    }
}

/// 위반으로 실행을 닫을 때의 사유 글(`failTerminalRunForViolation`). 턴 끝(`turn_front`)이 같은 글을 쓴다
pub fn violation_close_reason(reason: &str) -> String {
    format!("[jangseung] 검증을 우회할 수 있는 일이 감지되어 이 요청을 실패로 닫습니다: {reason}")
}

/// `terminalViolation(id, reason)`. 활동 기록에 남기는 일은 이 엔진에 없다(활동 기록을 만드는 훅이 없다)
pub async fn terminal_violation(host: &dyn ViolationHost, reason: &str) {
    let message = format!("[jangseung] 검증을 우회할 수 있는 일이 감지되었습니다: {reason}");
    match intake(host, reason) {
        Intake::Ignored => {}
        Intake::Saving(run) => host.close().run_host().emit(&agent_warning(&run.id, &message)),
        Intake::Open(run) => {
            host.close().run_host().emit(&agent_warning(&run.id, &message));
            host.at(Point::AfterOpenAccepted).await;
            // 되돌리는 동안에도 실행은 세션에 걸려 있어 다른 요청이 끼어들지 못한다. 이미 닫혔으면 아무것도 하지 않는다
            let closed = {
                let _serial = run.serial.lock().await;
                let close_reason = violation_close_reason(reason);
                abandon_for_violation(host.close(), &run, &Abandon { status: EndStatus::Failed, reason: Some(&close_reason), platform_failure: None, outcome_known: false }).await
            };
            if closed.is_none() {
                // 다른 쪽(취소·CLI 종료)이 먼저 닫았다. 위반을 가져간 쪽이 없으면 그 위반은 다음 실행의 몫이다
                carry_run_violation(host, &run).await;
            }
        }
        Intake::Deferred => defer(host, &message, reason).await,
    }
}

/// 다음 실행의 몫으로 담는다. 알림 이벤트를 먼저 낸다(Node와 같은 순서). 담은 뒤 세션이 멈췄으면 지운다
async fn defer(host: &dyn ViolationHost, message: &str, reason: &str) {
    host.close().notice(message);
    host.at(Point::BeforeDefer).await;
    if let Some(overwritten) = host.put_pending(reason) {
        eprintln!("[b-studio] 담아 둔 위반이 새 위반에 덮였습니다: {overwritten}");
    }
    // 멈추기가 `clear_violation`을 이미 돈 뒤에 담았을 수 있다: 멈춘 세션에는 위반을 남기지 않는다
    if !host.alive() {
        host.clear_pending();
    }
}

/// 닫힌 실행에 적혀 있던 위반을 다음 실행의 몫으로 넘긴다. 위반으로 닫는 쪽은 닫기를 시작하는 잠금에서 위반을 가져가므로 그 경우에는 남은 것이 없다.
/// 취소·CLI 종료·턴 실패처럼 위반을 처리하지 않고 닫은 실행에서만 남는다(Node는 실행과 함께 사라진다)
pub async fn carry_run_violation(host: &dyn ViolationHost, run: &Arc<ActiveRun>) {
    let left = run.terminal().violation.take();
    if let Some(reason) = left {
        let message = format!("[jangseung] 검증을 우회할 수 있는 일이 감지되었습니다: {reason}");
        defer(host, &message, &reason).await;
    }
}

/// `terminalCliEnded`·`terminalTurnFailed`가 읽은 사실과 코어의 판정
struct Decided {
    /// 판정에 쓴 실행. 열려 있지 않으면 판정이 `Nothing`이라 쓰이지 않는다
    run: Option<Arc<ActiveRun>>,
    feedback: Option<String>,
    action: CliEnded,
}

/// 사실(걸린 실행의 표·검사 중인가·마지막 검증 결과)을 읽고 코어의 판정(`decide`)까지 **실행의 잠금 하나를 쥔 채** 한다(#1780 조건 3).
/// 옛 구현은 표·열린 실행·`checking`을 잠금 밖에서 따로 읽었다. 읽은 뒤 판정하기 전에 검사가 재시도 판정을 읽고 `checking`을 내리면, 낡은 `checking`(참)으로 "미룸"을 남기지만
/// 그 미룸을 읽을 검사는 이미 피드백을 돌려주고 끝나 실행이 열린 채 남는다(닫히지 않는 쪽). 검사가 `checking`을 내리는 쪽(`CheckingGuard`·`retry_route`)도 같은 잠금을 쥐므로
/// 두 쪽 가운데 하나가 먼저 서고 다른 쪽은 그 결과를 본다. 잠금 순서는 `run.terminal()` → 수명 코어 잠금이다(접수와 같다). 쥔 채 기다리지 않는다
fn decide_with_facts(rh: &dyn RunHost, gap: impl FnOnce(), decide: impl FnOnce(&SessionState, u64, bool, bool) -> CliEnded) -> Decided {
    // 표와 실행은 같은 `Arc`에서 읽는다(표를 읽은 뒤 슬롯이 다른 실행으로 바뀌어도 이 실행의 표로만 판정한다)
    let Some(run) = rh.runs().current() else {
        gap();
        return Decided { run: None, feedback: None, action: decide(rh.state(), 0, false, false) };
    };
    let state = run.terminal();
    let (checking, feedback) = (state.checking, state.last_feedback.clone());
    gap();
    let action = decide(rh.state(), run.ticket, checking, feedback.as_deref().is_some_and(|text| !text.is_empty()));
    drop(state);
    Decided { run: Some(run), feedback, action }
}

/// `terminalCliEnded(id)`: CLI가 끝났다(SessionEnd). 열려 있던 실행을 닫는다: 검사가 도는 중이면 미루고(그 검사가 닫는다), 아니면 피드백이 있었으면 실패로, 없었으면 취소로 닫고 되돌린다.
/// 사람을 기다린다는 표시는 먼저 지운다. 이 처리기를 부르는 쪽(`session_end`)이 CLI 표시를 내리는 일을 따로 한다
pub async fn terminal_cli_ended(host: &dyn ViolationHost) {
    terminal_cli_ended_gap(host, || {}).await;
}

/// `terminal_cli_ended`의 시험용 틈: 사실을 읽은 뒤 판정하기 전(실행의 잠금을 쥔 채)에 `gap`을 부른다
#[doc(hidden)]
pub async fn terminal_cli_ended_gap(host: &dyn ViolationHost, gap: impl FnOnce()) {
    host.close().clear_attention();
    let rh = host.close().run_host();
    let decided = decide_with_facts(rh, gap, |state, ticket, checking, has_feedback| state.terminal_cli_ended(ticket, checking, has_feedback));
    let (Some(run), CliEnded::Close(status)) = (decided.run, decided.action) else { return };
    let reason = match (status, decided.feedback.as_deref()) {
        (EndStatus::Failed, Some(feedback)) => cli_ended_reason(&clip_text(feedback, FEEDBACK_CLIP)),
        _ => "CLI가 끝나 요청을 닫았습니다.".to_owned(),
    };
    close_without_verdict(host, &run, status, Some(&reason)).await;
}

/// `terminalTurnFailed(id, input)`: API 오류(사용 한도·인증·과부하)로 턴이 끝났다(StopFailure). 늘 실패로 닫고 되돌린다(게이트를 돌리지 않는다).
/// `error`는 훅 입력의 `error`(문자열이 아니면 `None`). 사람을 기다린다는 표시는 만들지 않는다
pub async fn terminal_turn_failed(host: &dyn ViolationHost, error: Option<&str>) {
    terminal_turn_failed_gap(host, error, || {}).await;
}

/// `terminal_turn_failed`의 시험용 틈: 사실을 읽은 뒤 판정하기 전(실행의 잠금을 쥔 채)에 `gap`을 부른다
#[doc(hidden)]
pub async fn terminal_turn_failed_gap(host: &dyn ViolationHost, error: Option<&str>, gap: impl FnOnce()) {
    let rh = host.close().run_host();
    let decided = decide_with_facts(rh, gap, |state, ticket, checking, _| state.terminal_turn_failed(ticket, checking));
    let (Some(run), CliEnded::Close(EndStatus::Failed)) = (decided.run, decided.action) else { return };
    let tail = match decided.feedback.as_deref() {
        Some(feedback) if !feedback.is_empty() => format!("\n\n앞선 검증 결과:\n{}", clip_text(feedback, FEEDBACK_CLIP)),
        _ => String::new(),
    };
    let reason = format!("API 오류({})로 턴이 끝나 요청을 닫았습니다.{tail}", api_error_kind(error));
    close_without_verdict(host, &run, EndStatus::Failed, Some(&reason)).await;
}

/// 판정을 내지 않고 닫는다(CLI 종료·턴 실패·화면의 취소). `serial` 아래서 닫고, 위반을 처리하지 않은 채 닫았다면 남은 위반을 다음 실행의 몫으로 넘긴다.
/// 사유가 없으면(`None`, 화면의 취소) 끝 글은 닫기 조립이 정한 글이다("요청을 취소하고 …")
pub(super) async fn close_without_verdict(host: &dyn ViolationHost, run: &Arc<ActiveRun>, status: EndStatus, reason: Option<&str>) {
    {
        let _serial = run.serial.lock().await;
        abandon_terminal_run(host.close(), run, &Abandon { status, reason, platform_failure: None, outcome_known: false }).await;
    }
    // 이 길로 닫았든 이미 닫혀 있었든 남은 위반이 있으면 사라지지 않게 넘긴다
    carry_run_violation(host, run).await;
}

// ───────────────────────── 엔진 연결 ─────────────────────────

/// 진짜 세션의 접수 호스트
pub struct EngineViolationHost {
    close: EngineCloseHost,
}

impl ViolationHost for EngineViolationHost {
    fn close(&self) -> &dyn CloseHost {
        &self.close
    }

    fn alive(&self) -> bool {
        let boot = self.close.boot();
        !boot.is_cancelled() && !boot.state().stopping() && boot.state().status() != SessionStatus::Stopped
    }

    fn put_pending(&self, reason: &str) -> Option<String> {
        self.close.boot().put_pending_violation(reason)
    }

    fn clear_pending(&self) {
        self.close.boot().clear_pending_violation();
    }
}

impl EngineViolationHost {
    /// 닫기 호스트(턴 끝의 엔진 호스트가 같은 세션의 효과를 꺼낼 때 쓴다)
    pub(super) fn close_host(&self) -> &EngineCloseHost {
        &self.close
    }
}

impl EngineApp {
    /// 세션 하나의 위반 접수 호스트. 이 엔진이 만든 세션이 아니거나 만드는 중이면 없다(`Err`). 어디에도 잇지 않았다
    pub async fn terminal_violation_host(&self, id: &str) -> Result<EngineViolationHost, String> {
        Ok(EngineViolationHost { close: self.terminal_close_host(id).await? })
    }
}
