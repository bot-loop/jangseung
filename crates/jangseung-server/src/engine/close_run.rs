//! 터미널 실행 닫기의 조립(H6a-4b, ADR-301, #1662). `apps/studio/lib/server/sessions.ts`의 `abandonTerminalRun`·`settleTerminalRun`·`finishTerminalClose`·`detachTerminalRun`·`announceTerminalRun`을 옮겼다.
//! **어디에도 잇지 않았다**: 열기는 그대로 501이고 시험이 이 함수를 직접 부른다. 판정은 새로 만들지 않았다: 닫기를 시작하는 판정(`decide_close`)과 단계 순서(`CLOSE_STEPS`)는 코어
//! (`SessionState::begin_terminal_close`·`run_terminal_close`)가 하고, 글과 이벤트는 H6a-4a(`close_text`·`model_observation`), 되돌리기는 H6a-2·3(`close_revert`·`revert_restart`)이 이미 만들었다.
//! 이 모듈은 그것들을 **순서대로 잇는 접착**이다. 효과는 `CloseHost`(trait)로 받는다: 시험은 순서를 기록하는 가짜를, 엔진판(`EngineCloseHost`)은 진짜 세션을 쓴다.
//!
//! # 단계 (코어가 순서를 정한다)
//! 닫기 시작(`begin_terminal_close`가 `None`이면 아무것도 하지 않는다) → 중단 신호 올리기 → 되돌리기 또는 알림 → 끝 글 → 떼기 → (코어가 점유를 `await` 없이 푼다) → 끝 알림.
//! 단계마다 효과는 **던지지 않는다**(코어는 콜백이 끝나면 다음 단계로 간다). 실패는 삼키지 않고 글(되돌리지 못한 이유 `revertError`)이나 `eprintln!`로 남긴다.
//! - `revert_run`·`revert_host_only`: 파일을 되돌리고(`close_revert::revert_run`) 서비스를 다시 띄운다(`revert_restart::finish_revert`). 어느 쪽이 `Err`이든 되돌리지 못한 것이고 이유는 `revertError`에 글로 남아
//!   끝 글이 "변경을 되돌리지 못했습니다: …"로 말한다. 내 폴더 세션이면 남은 변경을 검증 안 된 에이전트 변경으로 기억한다(`keepAgentChanges`, ADR-353).
//!   파일을 이미 되돌린 뒤 서비스 다시 띄우기가 `Err`여도 같은 글이 나간다(Node의 `revert` `catch`와 같다). 되돌린 파일이 있으면 다음 요청의 에이전트에게 알리는 글(`reverted_terminal_note`)을 쌓는다.
//! - `notice_platform`: 샌드박스·도커 쪽 문제를 알리는 글(`platform_notice_text`)을 낸다. 되돌리지 않는다.
//! - `build_summary`: 되돌리기가 끝난 뒤 결과를 말하는 글을 붙인다(`closed_summary`). 사유 글에는 "되돌렸다"를 미리 쓰지 않는다. 글을 만들지 못하면(한도 설정 오류) 로그를 남기고 요약을 바꾸지 않는다(Node는 던지고 코어가 로그만 남긴다).
//! - `detach_run`: 닫는 실행을 세션에서 뗀다(`RunSlot::clear_if`).
//! - `announce_run`: 점유를 푼 뒤의 뒷정리와 끝 알림(아래).
//!
//! # 끝 알림 (`announce`)
//! 점유 거울 맞추기 → 사람을 기다린다는 표시 지우기 → 닫힌 실행 적기(`note_closed_run`, 늦게 온 사용량이 이 실행에 붙는 창) → (세션이 멈추는 중이면 여기서 끝) → 모델 관측 기록 → `run_finished` 이벤트 → 저장 예약(Node의 `emit`이 저장을 예약한다).
//! 정체 감시(T7a, #1933)는 여기서 멈추지 않는다: 감시가 다음 회차에 열린 실행이 없으면 스스로 끝난다(아래 "Node와 다른 점" 2). 취소 신호에 닫기를 붙이는 쪽(`watch_cancel`)도 빈 구현이라 중단 신호를 올려도 닫기가 다시 시작되지 않는다.
//! 화면의 취소(`cancel_run`, #1843)는 신호를 세운 뒤 닫기 태스크를 직접 띄운다(그 태스크도 `serial` 뒤에서 이 닫기를 부르고, 이미 닫혔으면 아무것도 하지 않는다).
//! `run_finished`의 `durationMs`는 닫는 순간에 새로 잰다. 실행 시작 시각은 `opened_ms`다(Node의 `Date.parse(run.startedAt)`보다 몇 ms 앞선다: 늦게 온 사용량이 붙는 창이 더 일찍 시작할 뿐이다, 텔레메트리와 같은 선택).
//!
//! # 부르는 자리마다 막는 쪽인가 여는 쪽인가
//! - 닫기 시작(`begin_terminal_close`): **막는 쪽**. 이미 닫기를 시작한 실행이나 모르는 표는 `None`이라 아무것도 하지 않는다(두 번 닫지 않는다).
//! - 되돌리기(`close_revert::revert_run`)·서비스 다시 띄우기(`finish_revert`): **지우는 쪽**(작업 복사본의 변경을 버린다). 그래서 멈추는 중(`stopping`)이면 하지 않는다(코어 판정). 되돌리지 못하면 "되돌렸다"로 쓰지 않는다.
//!   읽지 못한 사실(스냅샷의 서비스 목록 등)은 빼지 않고 `Err`로 닫는다(a3).
//! - 중단 신호 올리기(`Cancel::cancel`): **막는 쪽**(기다리던 훅과 도구가 닫힌 실행에서 허용을 받지 못한다). 한 번 올라가면 내려가지 않는다.
//! - 떼기(`clear_if`)·점유 풀기: **여는 쪽**(다음 요청을 받는다). 그래서 표가 같을 때만 푼다(다른 실행의 점유를 풀지 않는다). 코어의 `ReleaseOnDrop`이 앞 단계의 실패·Future 버림에도 푼다.
//! - 주의 표시 지우기·닫힌 실행 적기: **지우는 쪽**과 기록이다(판정에 쓰이지 않는다).
//! - 모델 관측 기록(`record_terminal_observation`): **여는 쪽**(통과 기록을 하나 더하면 그 모델이 더 뽑힌다). 조건(게이트까지 간 실행·`done`/platform 없는 `failed`·세션에 정한 모델)은 H6a-4a 함수가 보고,
//!   여기서는 `gate_reached`를 실행 상태에서 그대로 넘긴다(**우회하지 않는다**). 멈추는 중이면 기록하지 않는다. 파일 IO가 동기라 `spawn_blocking`으로 부른다(엔진판).
//! - `run_finished`·`notice` 이벤트: 말하는 쪽. 멈추는 중이면 `run_finished`를 내지 않는다(멈추기가 상태를 정리한다).
//!
//! # 끊기면 무엇이 남나
//! - **Future가 버려지면**(예: 부른 쪽이 `select!`에서 졌다): 코어의 `ReleaseOnDrop`과 이 모듈의 `Detach` 보호자가 `await` 없이 (1) 점유를 그 표로 풀고 (2) 세션의 열린 실행 자리를 비우고 (3) 거울을 맞춘다. 그래서 다음 요청이 막히지 않는다.
//!   그 앞 단계에서 이미 한 일은 되돌리지 않는다: 파일을 되돌리는 도중이면 그 시점의 작업 복사본이 남고(다음 실행 열기 앞의 Git 맞추기가 잡아 보관본을 남기고 기억한 체크포인트로 맞춘다), `run_finished`·관측 기록·닫힌 실행 기록은 남지 않는다
//!   (화면은 끝 알림을 받지 못한다). Node는 Promise가 버려져도 끝까지 돈다. 끝까지 돌릴지(`tokio::spawn`)는 이 함수를 부르는 쪽(이음 조각)이 정한다.
//! - **패닉하면**: 같은 보호자들이 풀림(unwind)에서 돌아 점유와 자리를 비운다. 패닉은 부른 쪽으로 올라간다(삼키지 않는다). 남는 것은 위와 같다.
//! - **종료 신호가 오면**(`stopping`): 닫는 중이던 단계는 계속 돈다. 이미 시작한 닫기는 `stopping`을 시작 때 한 번 읽어 정하므로, 시작 뒤에 신호가 와도 되돌리기는 이어 한다(되돌리는 동안 멈추기가 같은 파일을 보지 못하게 하는 것은 멈추기 쪽의 몫).
//!   끝 알림 단계는 신호를 다시 읽어 `run_finished`와 관측 기록을 건너뛴다.
//!
//! # Node와 다른 점
//! 1. (ADR-353으로 옮겼다) `keepAgentChanges`: 켜는 중이거나 켜지 못해 되돌리지 않는 닫기(`kept`)와 되돌리기 실패에서 부른다. 내 폴더 세션의 터미널 열기는 아직 501이라(`check_eligibility`) 바깥 요청으로는 닿지 않는다.
//! 2. 정체 감시를 여기서 멈추지 않는다(Node는 `stopTerminalStallWatch`). 감시는 다음 회차에 열린 실행이 없으면 끝나고, 그 사이 새 실행이 열리면 같은 정체 시간으로 그 실행을 이어 본다(회차의 박자만 다르다). 3. 실행 시작 시각은 `opened_ms`다. 4. 닫기 Future를 버려도 열린 실행 자리를 비운다(Node는 끝까지 돈다).
//!
//! # 이음 때 고칠 곳
//! `stop_run.rs`의 `NO_TARGET`(`settle_terminal_run` 등)은 "엔진이 터미널 실행을 만들지 않는다"는 전제인데 H3(실행 열기) 이후로는 틀렸다. 이 조각은 고치지 않는다(이음 조각의 몫).

use std::sync::{Arc, Mutex, PoisonError};

use jangseung_guard::js_json::JsValue;
use jangseung_session::claim::Ticket;
use jangseung_session::json_text::parse_encoded;
use jangseung_session::outcome::FinishedStatus;
use jangseung_session::status::SessionStatus;
use jangseung_session::terminal_text::{git_realign_failure_reason, git_realign_restored_reason, GIT_MEMORY_MISSING_REASON};
use jangseung_session::terminal::{CloseFacts, CloseKind, CloseText, EndStatus, PassBegin, ANNOUNCE_RUN, BUILD_SUMMARY, DETACH_RUN, NOTICE_PLATFORM, REVERT_HOST_ONLY, REVERT_RUN};

use super::boot_run::LiveBoot;
use super::checkpoint_save::{ReconcileFn, Reconciled};
use super::close_revert::{realign_git, revert_run, EngineRevertEffects, Realignment, RevertEffects, RevertOptions};
use super::close_text::{closed_summary, platform_notice_text, run_finished_event, run_usage_of, reverted_terminal_note, elapsed_ms, ClosedInput, RunFinished, StoppedRun};
use super::model_observation::record_terminal_observation;
use super::revert_restart::{finish_revert, unsettled_services, RestartContext, RevertRequest, RevertedFiles};
use super::sandbox_boot::BootOptions;
use super::sandbox_create::SandboxConfig;
use super::serve::{locked, EngineApp, Shared};
use super::session_effects::{emit_notice, schedule_persist};
use super::terminal_core::BoxFut;
use super::terminal_hooks::clear_terminal_attention;
use super::terminal_run::{release_ticket, ActiveRun, EngineRunHost, RunHost};
use crate::auth::Env;

// ───────────────────────── 입력과 결과 ─────────────────────────

/// `abandonTerminalRun`의 두 번째 인자
#[derive(Clone, Copy, Debug)]
pub struct Abandon<'a> {
    pub status: EndStatus,
    /// 왜 닫는가(사람이 읽을 글). 취소는 정해진 글을 쓴다. 빈 글은 없는 것이다
    pub reason: Option<&'a str>,
    /// 샌드박스·도커 쪽 문제로 검증하지 못했다는 글. 빈 글은 없는 것이다
    pub platform_failure: Option<&'a str>,
    /// 사유 글이 이미 되돌림 결과를 말한다(요청 사이 Git 맞추기가 되돌린 경우)
    pub outcome_known: bool,
}

/// `settleTerminalRun`의 `finished`
#[derive(Clone, Copy, Debug)]
pub struct Settled<'a> {
    pub status: FinishedStatus,
    pub summary: &'a str,
    /// 턴 상한에 닿았지만 통과해 남긴 실행(`max_turns`)
    pub incomplete: Option<&'a str>,
    /// 이 컴퓨터 방식 터미널 실행이 게이트를 통과했다(#850)
    pub unguarded_writes: bool,
}

/// 끝 알림에 싣는 값(Node의 `announceTerminalRun`의 `finished`)
#[derive(Clone, Copy, Debug)]
struct Finish<'a> {
    status: &'a str,
    summary: &'a str,
    incomplete: Option<&'a str>,
    unguarded_writes: bool,
    platform_failure: Option<&'a str>,
}

/// 되돌리기 한 번의 입력
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevertCall {
    pub run_id: String,
    /// 사용자가 취소한 실행이다(`status == cancelled`)
    pub cancelled: bool,
    /// 샌드박스를 한 번도 켜지 않은 세션이다
    pub host_only: bool,
    /// 읽기만 요청이 위반으로 닫힌다(N13): `readOnly && readOnlyAfterWork != true`
    pub read_only: bool,
}

/// 되돌리기가 돌려주는 것(글을 만드는 데 쓴다)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedRevert {
    /// 되돌린 파일
    pub files: Vec<String>,
    /// 되돌리지 않고 문서 체크포인트로 남긴 파일
    pub kept_docs: Vec<String>,
}

// ───────────────────────── 효과 ─────────────────────────

/// 닫기가 세션에서 읽고 쓰는 것. 모두 던지지 않는다: 실패는 글(`Err`)이나 `eprintln!`로 남긴다
pub trait CloseHost: Send + Sync {
    /// 점유 표·열린 실행 자리·이벤트·거울·시계(`RunHost`)
    fn run_host(&self) -> &dyn RunHost;
    /// `session.stop.signal.aborted`: 세션이 멈추는 중이다
    fn stopping(&self) -> bool;
    /// `session.snapshot.status === 'ready'`
    fn ready(&self) -> bool;
    /// `session.bootPromise !== undefined`: 샌드박스를 켠 적 있다
    fn booted(&self) -> bool;
    /// `session.snapshot.workspace === 'local'`: 내 폴더 세션이다(만들 때 정했다)
    fn local(&self) -> bool;
    /// `keepAgentChanges(session)`: 되돌리지 않고 닫는 실행이 남긴 바뀐 파일을 검증 안 된 에이전트 변경으로 기억한다(내 폴더 방식만, ADR-218·353). 던지지 않는다
    fn keep_agent_changes(&self) -> BoxFut<'_, ()>;
    /// 사람 한도 설정을 읽는 환경
    fn env(&self) -> &Env;
    /// `session.snapshot.tokenLimit`. 한도가 없으면 `Ok(None)`, 읽지 못하는 꼴이면 `Err`
    fn session_limit(&self) -> Result<Option<f64>, String>;
    /// `session.snapshot.modelId`
    fn model_id(&self) -> Option<String>;
    /// `session.snapshot.nextDemoRequest`·`nextDemoQuestion`
    fn next_demo(&self) -> (Option<String>, Option<String>);
    /// 되돌리기(`revertRunDetailed`): 파일 되돌리기 → 서비스 다시 띄우기 → `reverted` 이벤트. 어느 단계든 실패하면 되돌리지 못한 것이다(`Err`는 이유 글)
    fn revert(&self, call: RevertCall) -> BoxFut<'_, Result<ClosedRevert, String>>;
    /// `session.terminalNotes.push(note)`
    fn push_note(&self, note: &str);
    /// `emit(session, { type: 'notice', text, at })`
    fn notice(&self, text: &str);
    /// `clearTerminalAttention(session)`
    fn clear_attention(&self);
    /// `session.terminalRun = { runId, startedMs, endedMs }`
    fn note_closed_run(&self, run_id: &str, started_ms: i64, ended_ms: i64);
    /// `recordTerminalObservation`: 남겼으면 `true`. 조건은 `model_observation::observation_for`가 본다. 쓰지 못해도 던지지 않는다
    fn record_observation(&self, gate_reached: bool, status: &str, platform_failure: Option<&str>, model_id: Option<&str>, latency_ms: f64) -> BoxFut<'_, bool>;
    /// `schedulePersist(session)`를 부르고 쓰기가 끝나기를 기다린다
    fn persist(&self) -> BoxFut<'_, ()>;
}

// ───────────────────────── 떼기 보호자 ─────────────────────────

/// 떼기 단계에 닿기 전에 Future가 버려지거나 패닉해도 점유와 열린 실행 자리를 비운다(`await` 없이). 이미 풀렸으면 아무 일도 하지 않는다(표가 같을 때만 푼다)
struct Detach<'a> {
    host: &'a dyn RunHost,
    ticket: Ticket,
    armed: bool,
}

impl Drop for Detach<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // 패닉 중에 다시 패닉하면 프로세스가 멈춘다: 비우는 일은 패닉을 삼킨다
        let (host, ticket) = (self.host, self.ticket);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            host.runs().clear_if(ticket);
            release_ticket(host, ticket);
        }));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ───────────────────────── 닫기 ─────────────────────────

/// 통과하지 못한 채 끝나는 실행을 닫는다. 이미 닫기를 시작한 실행이면 아무것도 하지 않고 빈 글을 돌려준다.
/// 돌려주는 글은 부른 쪽에 알리는 글이다: 멈추는 중이면 끝 글은 정해진 글("세션을 멈췄습니다.")이지만 돌려주는 값은 사유 그대로다
pub async fn abandon_terminal_run(host: &dyn CloseHost, run: &Arc<ActiveRun>, input: &Abandon<'_>) -> String {
    abandon_inner(host, run, input, false).await.unwrap_or_default()
}

/// 감시가 찾은 위반으로 실행을 닫는다(H6e-3). `abandon_terminal_run`과 같되 **닫기를 시작하는 그 잠금에서 실행에 적힌 위반을 가져간다**(`run.terminal().violation = None`).
/// 닫기를 시작했으면 `Some(글)`, 다른 쪽이 먼저 닫았으면 `None`이다(아무것도 하지 않는다). 부른 쪽은 `None`일 때 `violation`이 아직 남아 있는지 보고
/// (남았으면 위반을 처리한 쪽이 없다) 다음 실행의 몫으로 담는다. 위반으로 닫는 쪽은 모두 이 함수를 쓴다: 가져가는 일과 닫기 시작이 한 잠금이라 위반이 둘 사이에서 사라지거나 두 번 처리되지 않는다
pub async fn abandon_for_violation(host: &dyn CloseHost, run: &Arc<ActiveRun>, input: &Abandon<'_>) -> Option<String> {
    abandon_inner(host, run, input, true).await
}

async fn abandon_inner(host: &dyn CloseHost, run: &Arc<ActiveRun>, input: &Abandon<'_>, take_violation: bool) -> Option<String> {
    let platform_failure = input.platform_failure.filter(|text| !text.is_empty());
    let reason = input.reason.filter(|text| !text.is_empty());
    // 판정은 수명 코어가 한다(ADR-210): 닫기를 시작하는 이 순간의 사실로 한 번만 정한다. 이미 닫았으면 아무것도 하지 않는다
    let facts = CloseFacts {
        status: input.status,
        stopping: host.stopping(),
        platform_failure: platform_failure.is_some(),
        // 내 폴더 세션은 플랫폼 실패에도 되돌린다(코어: 다음 요청이 직접 수정으로 커밋하므로 남겨 둘 수 없다)
        local: host.local(),
        ready: host.ready(),
        booted: host.booted(),
        has_reason: reason.is_some(),
    };
    let rh = host.run_host();
    let decision = if take_violation {
        // 닫기 시작과 위반 가져가기를 `run.terminal()` 한 잠금에서 한다: 접수(`terminal_violation`)가 같은 잠금에서 닫기를 시작했는지 보고 적는다(R1′)
        let mut state = run.terminal();
        let decision = rh.state().begin_terminal_close(run.ticket, CloseKind::Abandon(facts));
        if decision.is_some() {
            state.violation = None;
        }
        decision
    } else {
        rh.state().begin_terminal_close(run.ticket, CloseKind::Abandon(facts))
    };
    let decision = decision?;
    // 켜는 중이거나 켜지 못해 되돌리지 않고 닫는다. 그 파일은 이 실행이 바꾼 것이다: 다음 요청이 직접 수정으로 커밋하지 않게 기억한다(내 폴더 세션, ADR-218).
    // 점유를 푸는 단계 앞에서 한다 — 푼 뒤에 기억하면 그 사이 온 요청이 먼저 커밋한다
    if decision.text == CloseText::Kept {
        host.keep_agent_changes().await;
    }
    let stopped = decision.text == CloseText::Stopped;
    let cancelled = input.status == EndStatus::Cancelled;
    // 부른 쪽에 돌려주는 글. 멈추는 중이면 끝 글은 정해진 글이지만 돌려주는 것은 사유 그대로다
    let summary = Mutex::new(reason.unwrap_or("").to_owned());
    // 되돌리기의 결과: 되돌린 파일(`None`이면 되돌리지 못했다)·남긴 문서·되돌리지 못한 이유
    let reverted: Mutex<Option<Vec<String>>> = Mutex::new(None);
    let kept_docs: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let revert_error = Mutex::new(String::new());

    finish_terminal_close(host, run, |step, arg| {
        let (summary, reverted, kept_docs, revert_error) = (&summary, &reverted, &kept_docs, &revert_error);
        async move {
            match step {
                REVERT_RUN => revert_step(host, run, cancelled, false, reverted, kept_docs, revert_error).await,
                REVERT_HOST_ONLY => revert_step(host, run, cancelled, true, reverted, kept_docs, revert_error).await,
                NOTICE_PLATFORM => {
                    host.notice(&platform_notice_text(platform_failure.unwrap_or("")));
                    host.persist().await;
                }
                // 결과를 말하는 글은 되돌리기가 끝난 뒤에 붙인다. 사유 글에는 "되돌렸다"를 미리 쓰지 않는다
                BUILD_SUMMARY => {
                    let session_limit = match host.session_limit() {
                        Ok(limit) => limit,
                        Err(error) => {
                            eprintln!("[b-studio] 터미널 실행을 닫는 단계({step})가 실패했습니다: {error}");
                            return;
                        }
                    };
                    let (files, docs, error) = (lock(reverted).clone(), lock(kept_docs).clone(), lock(revert_error).clone());
                    let state = run.terminal();
                    let stop = StoppedRun { stop_reason: state.stop_reason, limit_kind: state.limit_kind, by: run.by.as_deref() };
                    let input = ClosedInput { outcome_known: input.outcome_known, reverted: files.as_deref(), kept_docs: &docs, revert_error: &error, run: stop, env: host.env(), session_limit };
                    let current = lock(summary).clone();
                    match closed_summary(decision.text, &current, &input) {
                        Ok(text) => *lock(summary) = text,
                        Err(error) => eprintln!("[b-studio] 터미널 실행을 닫는 단계({step})가 실패했습니다: {error}"),
                    }
                }
                DETACH_RUN => detach_terminal_run(host, run),
                ANNOUNCE_RUN => {
                    // 멈추는 중이면 끝 글은 정해진 글이다(멈추기가 상태를 정리한다)
                    let text = if stopped { "세션을 멈췄습니다.".to_owned() } else { lock(summary).clone() };
                    let finish = Finish { status: arg, summary: &text, incomplete: None, unguarded_writes: false, platform_failure: if stopped { None } else { platform_failure } };
                    announce_terminal_run(host, run, &finish).await;
                }
                _ => eprintln!("[b-studio] 알 수 없는 닫기 단계입니다: {step}"),
            }
        }
    })
    .await;
    let result = lock(&summary).clone();
    Some(result)
}

/// 되돌리고 그 결과를 모은다. 되돌리기가 `Err`이면 그 이유를 글로 남긴다(예외로 넘기지 않는다). 파일을 되돌렸으면 다음 요청의 에이전트에게 알리는 글을 쌓는다
async fn revert_step(host: &dyn CloseHost, run: &ActiveRun, cancelled: bool, host_only: bool, reverted: &Mutex<Option<Vec<String>>>, kept_docs: &Mutex<Vec<String>>, revert_error: &Mutex<String>) {
    let (read_only, read_only_after_work, request) = {
        let state = run.terminal();
        (state.read_only, state.read_only_after_work, state.request.clone())
    };
    // 아무것도 바꾸지 않겠다는 약속의 읽기만 요청이 위반으로 닫히면 문서도 되돌린다(N13, ADR-218). 앞선 변경이 있는 실행에 이어 켜진 읽기만은 그렇지 않다
    let call = RevertCall { run_id: run.id.clone(), cancelled, host_only, read_only: read_only && !read_only_after_work };
    match host.revert(call).await {
        Ok(done) => {
            if let Some(note) = reverted_terminal_note(&request, &done.files) {
                host.push_note(&note);
            }
            *lock(kept_docs) = done.kept_docs;
            *lock(reverted) = Some(done.files);
        }
        Err(error) => {
            eprintln!("[b-studio] 되돌리기 실패: {error}");
            *lock(reverted) = None;
            *lock(revert_error) = error;
            // 되돌리지 못한 변경은 이 실행이 바꾼 것이다. 다음 요청이 직접 수정으로 커밋하지 않게 기억한다(내 폴더 세션, ADR-218)
            host.keep_agent_changes().await;
        }
    }
}

/// 통과했거나 바꾼 것 없이 끝난 실행을 닫는다. 이미 닫기를 시작한 실행이면 아무것도 하지 않는다
pub async fn settle_terminal_run(host: &dyn CloseHost, run: &Arc<ActiveRun>, finished: &Settled<'_>) {
    if host.run_host().state().begin_terminal_close(run.ticket, CloseKind::Settle(finished.status)).is_none() {
        return;
    }
    finish_settled(host, run, finished).await;
}

/// `settle_terminal_run`의 결과(H6e-3)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettleOutcome {
    /// 닫기를 시작해 끝까지 닫았다
    Closed,
    /// 다른 쪽이 먼저 닫았거나 모르는 실행이다. 아무것도 하지 않았다
    AlreadyClosed,
    /// 실행에 위반이 적혀 있다. **닫기를 시작하지 않았다**(통과로 닫지 않는다). 부른 쪽이 `abandon_for_violation`으로 실패로 닫는다
    Violation(String),
    /// 사용자의 취소나 한도 멈춤이 점유의 단계를 `취소 중`으로 바꿨다(신호는 아직일 수 있다). **닫기를 시작하지 않았다**(통과로 닫지 않는다). 부른 쪽이 취소로 닫는다(#1843, ADR-344)
    Cancelling,
}

/// 통과로 닫기를 시작하되 **위반이 적혀 있으면 시작하지 않는다**(H6e-3, R1′). 위반 읽기와 닫기 시작이 `run.terminal()` 한 잠금 아래라서,
/// 접수(`terminal_violation`)가 어느 순서로 오든 (1) 접수가 먼저면 여기서 위반을 보고 닫지 않고, (2) 여기가 먼저면 접수가 닫는 중인 실행을 보고 다음 실행의 몫으로 담는다.
/// 위반이 통과한 실행에 붙지 않고 사라지는 순서가 없다. 막는 쪽이다: 위반을 읽을 수 있는 한 통과로 닫지 않는다.
/// 턴 끝 본체(H6e-5)가 `decide_after_checkpoint`가 `Settle`을 낸 뒤 `settle_terminal_run` 대신 이것을 부른다.
/// 닫기 시작은 코어의 `begin_terminal_pass`다: 점유의 단계가 `취소 중`이면 시작하지 않고 `Cancelling`이다(화면의 취소가 단계를 먼저 바꾸고 신호를 나중에 세우는 틈, #1843, ADR-344)
pub async fn settle_terminal_run_unless_violation(host: &dyn CloseHost, run: &Arc<ActiveRun>, finished: &Settled<'_>) -> SettleOutcome {
    settle_terminal_run_gap(host, run, finished, || {}).await
}

/// `settle_terminal_run_unless_violation`의 시험용 틈: 위반을 읽은 뒤 닫기를 시작하기 전에 `gap`을 부른다(잠금을 쥔 채다).
/// 시험이 이 틈에 접수를 끼워 넣어 접수가 잠금에서 기다리는지 본다
#[doc(hidden)]
pub async fn settle_terminal_run_gap(host: &dyn CloseHost, run: &Arc<ActiveRun>, finished: &Settled<'_>, gap: impl FnOnce()) -> SettleOutcome {
    let began = {
        let state = run.terminal();
        match state.violation.clone() {
            Some(reason) => Err(reason),
            None => {
                gap();
                Ok(host.run_host().state().begin_terminal_pass(run.ticket, finished.status))
            }
        }
    };
    match began {
        Err(reason) => SettleOutcome::Violation(reason),
        Ok(PassBegin::Closed) => SettleOutcome::AlreadyClosed,
        Ok(PassBegin::Cancelling) => SettleOutcome::Cancelling,
        Ok(PassBegin::Began(_)) => {
            finish_settled(host, run, finished).await;
            SettleOutcome::Closed
        }
    }
}

async fn finish_settled(host: &dyn CloseHost, run: &Arc<ActiveRun>, finished: &Settled<'_>) {
    finish_terminal_close(host, run, |step, _arg| async move {
        match step {
            DETACH_RUN => detach_terminal_run(host, run),
            ANNOUNCE_RUN => {
                let finish = Finish { status: finished.status.as_str(), summary: finished.summary, incomplete: finished.incomplete, unguarded_writes: finished.unguarded_writes, platform_failure: None };
                announce_terminal_run(host, run, &finish).await;
            }
            // 되돌릴 것도 알릴 것도 없다(코어는 `Settled`에 단계를 부르지 않지만, 불려도 아무것도 하지 않는다)
            _ => {}
        }
    })
    .await;
}

/// 닫기를 시작한 뒤의 공통 일: 그 실행의 중단 신호를 끊고(기다리던 훅과 도구가 닫힌 실행에서 허용을 돌려주지 않게) 코어가 정한 순서로 단계를 돈다.
/// 끊는다고 CLI에 Esc를 보내거나 점유 단계를 `취소 중`으로 바꾸지 않는다(그 둘은 화면의 취소와 한도 중단이 직접 한다). 이 엔진은 취소 신호에 닫기를 붙이지 않아(`watch_cancel`이 빈 구현) 다시 닫으려 하지 않는다
async fn finish_terminal_close<F, Fut>(host: &dyn CloseHost, run: &Arc<ActiveRun>, call: F)
where
    F: FnMut(&'static str, &'static str) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let rh = host.run_host();
    // 떼기 앞에서 버려지거나 패닉해도 점유가 풀린다(`await` 없이)
    let mut detach = Detach { host: rh, ticket: run.ticket, armed: true };
    if !run.cancel.is_cancelled() {
        run.cancel.cancel();
    }
    rh.state().run_terminal_close(run.ticket, call).await;
    // 끝까지 돌았다: 코어가 점유를 풀었고 떼기 단계가 자리를 비웠다
    detach.armed = false;
}

/// 닫는 실행을 세션에서 뗀다(점유는 코어가 이 단계 뒤에 풀고, 끝 알림은 그 뒤에 낸다)
fn detach_terminal_run(host: &dyn CloseHost, run: &ActiveRun) {
    host.run_host().runs().clear_if(run.ticket);
}

/// 닫힌 실행의 뒷정리를 하고 결과를 알린다. 점유는 코어가 앞 단계 뒤에 이미 풀었다
async fn announce_terminal_run(host: &dyn CloseHost, run: &Arc<ActiveRun>, finished: &Finish<'_>) {
    let rh = host.run_host();
    // 코어가 점유를 풀었다. 화면용 거울에 옮긴다
    rh.mirror_busy();
    // 실행이 닫혔으면 사람을 기다릴 일도 없다(B7). 실행이 닫힌 뒤의 대기는 사람이 볼 일이 아니다
    host.clear_attention();
    // 닫힌 실행의 시작·끝을 남긴다. 내보내기 주기 때문에 실행이 닫힌 뒤 몇 초 안에 도착한 사용량을 여기 붙인다(#726)
    let (started, opened_ms, gate_reached) = {
        let state = run.terminal();
        (state.started, state.opened_ms, state.gate_reached)
    };
    host.note_closed_run(&run.id, i64::try_from(opened_ms).unwrap_or(i64::MAX), i64::try_from(rh.now_ms()).unwrap_or(i64::MAX));
    // 세션이 멈추는 중이면 멈추기가 상태를 정리한다. 여기서는 끝났다는 알림만 건너뛴다
    if host.stopping() {
        return;
    }
    let model_id = host.model_id();
    host.record_observation(gate_reached, finished.status, finished.platform_failure, model_id.as_deref(), elapsed_ms(started)).await;
    let usage = run.terminal().terminal_usage.clone();
    let tokens = rh.tokens();
    let (next_request, next_question) = host.next_demo();
    let event = run_finished_event(&RunFinished {
        run_id: &run.id,
        status: finished.status,
        summary: finished.summary,
        incomplete: finished.incomplete,
        unguarded_writes: finished.unguarded_writes,
        platform_failure: finished.platform_failure,
        usage: run_usage_of(&usage),
        duration_ms: elapsed_ms(started),
        session_tokens: tokens.as_ref(),
        next_demo_request: next_request.as_deref(),
        next_demo_question: next_question.as_deref(),
    });
    rh.emit(&event);
    host.persist().await;
}

// ───────────────────────── Git 맞추기 ─────────────────────────

/// `reconcileTerminalGit(session, run, { allowUnwind })`(H6e-4, ADR-329): 터미널 실행이 작업 복사본의 Git 기록을 기억한 것과 다르게 만들었는지 본다.
/// `allow_unwind`가 참이고 같은 브랜치에서 기억한 체크포인트가 HEAD의 조상이면 에이전트가 만든 커밋을 풀어(`reset --soft`) 검증에 넣는다. 풀 수 없는 모양이면 보관본을 남기고 되돌린 뒤 실행을 실패로 닫는다.
/// 읽기만 실행과 저장 중 `HeadMoved`는 풀지 않는다(`allow_unwind:false`): 되돌리고 실패로 닫기만 한다. **막는 쪽**: 기억이 없거나 읽지 못했거나 되돌리지 못했으면 통과로 두지 않고 닫는다.
/// 되돌려 실패로 닫았으면 `failed`와 닫는 글, 그 밖에는 `{failed:false, summary:""}`.
///
/// Node와 다른 점: HEAD·브랜치를 읽지 못하거나 풀지 못해 `Err`가 나면 Node는 던져 호출한 쪽의 `catch`가 닫지만, 여기는 이 함수 안에서 같은 방식(`abandon`, 되돌림 포함)으로 닫고 `failed:true`를 돌려준다
pub async fn reconcile_terminal_git(fx: &dyn RevertEffects, host: &dyn CloseHost, run: &Arc<ActiveRun>, allow_unwind: bool) -> Reconciled {
    let close = |reason: String, outcome_known: bool| async move {
        let summary = abandon_terminal_run(host, run, &Abandon { status: EndStatus::Failed, reason: Some(&reason), platform_failure: None, outcome_known }).await;
        Reconciled { failed: true, summary }
    };
    // 기억이 없으면 확인하지 못한 것이다. 통과로 두지 않고 실패로 닫는다(이슈 #699)
    let Some(memory) = fx.git_memory() else { return close(GIT_MEMORY_MISSING_REASON.to_owned(), false).await };
    match realign_git(fx, &memory, allow_unwind).await {
        Ok(Realignment::Same | Realignment::Unwound(_)) => Reconciled { failed: false, summary: String::new() },
        Ok(Realignment::Unrestorable { which, error }) => close(git_realign_failure_reason(&which, &error), false).await,
        // 사유가 이미 되돌림과 보관본을 말했다. 이 실행을 닫으며 또 되돌릴 것이 없으면 결과 글을 덧붙이지 않는다(이슈 #1303)
        Ok(Realignment::Restored { which, outcome }) => {
            let backup_id = outcome.backup.as_ref().and_then(|backup| backup.get("id")).and_then(serde_json::Value::as_str);
            close(git_realign_restored_reason(&which, outcome.files.len() as f64, backup_id), true).await
        }
        Err(error) => close(format!("[jangseung] 작업 복사본의 Git 기록을 확인하지 못해 통과시키지 않고 실패로 닫습니다: {error}"), false).await,
    }
}

impl EngineCloseHost {
    /// 진짜 세션의 `reconcileTerminalGit`
    pub async fn reconcile_terminal_git(&self, run: &Arc<ActiveRun>, allow_unwind: bool) -> Reconciled {
        let fx = EngineRevertEffects::new(self.boot().clone(), self.shared().clone(), self.id());
        reconcile_terminal_git(&fx, self, run, allow_unwind).await
    }

    /// 저장(`save_checkpoint`)이 `HeadMoved`일 때 부르는 효과(`ReconcileFn`). 저장 중이라 풀지 않는다(`allow_unwind:false`). 부르는 쪽(턴 끝 조립)이 저장 효과에 넘긴다
    pub fn save_reconcile_fn(self: &Arc<Self>, run: Arc<ActiveRun>) -> ReconcileFn {
        let host = self.clone();
        Arc::new(move || {
            let (host, run) = (host.clone(), run.clone());
            Box::pin(async move { host.reconcile_terminal_git(&run, false).await })
        })
    }
}

// ───────────────────────── 엔진 연결 ─────────────────────────

/// 진짜 세션의 닫기 효과. 세션 표·`LiveBoot`·작업 복사본의 Git·가짜가 아닌 진짜 샌드박스 설정에 묶인다
pub struct EngineCloseHost {
    run: EngineRunHost,
    config: SandboxConfig,
    options: BootOptions,
    env: Env,
}

impl EngineCloseHost {
    pub(super) fn boot(&self) -> &Arc<LiveBoot> {
        self.run.boot()
    }

    pub(super) fn shared(&self) -> &Shared {
        self.run.shared()
    }

    pub(super) fn id(&self) -> &str {
        self.run.session_id()
    }
}

impl CloseHost for EngineCloseHost {
    fn run_host(&self) -> &dyn RunHost {
        &self.run
    }

    fn stopping(&self) -> bool {
        // 종료 신호(`session.stop`)나 멈추기(수명 코어)가 시작됐다. 어느 쪽이든 되돌리지 않는다(더 막는 쪽)
        self.boot().is_cancelled() || self.boot().state().stopping()
    }

    fn ready(&self) -> bool {
        self.boot().state().status() == SessionStatus::Ready
    }

    fn booted(&self) -> bool {
        self.boot().boot_done().is_some()
    }

    fn local(&self) -> bool {
        self.boot().is_local()
    }

    fn keep_agent_changes(&self) -> BoxFut<'_, ()> {
        Box::pin(async move { super::local_edits::keep_agent_changes(self.boot(), self.shared(), self.id(), None).await })
    }

    fn env(&self) -> &Env {
        &self.env
    }

    fn session_limit(&self) -> Result<Option<f64>, String> {
        match self.run.with_snapshot(|snapshot| snapshot.prop("tokenLimit").cloned()) {
            None => Err("세션 스냅샷을 읽지 못했습니다".to_owned()),
            Some(value) => super::terminal_prompt::session_limit_from(value.as_ref()),
        }
    }

    fn model_id(&self) -> Option<String> {
        self.run.with_snapshot(|snapshot| snapshot.prop("modelId").and_then(JsValue::as_str).map(str::to_owned)).flatten()
    }

    fn next_demo(&self) -> (Option<String>, Option<String>) {
        self.run
            .with_snapshot(|snapshot| {
                let read = |key: &str| snapshot.prop(key).and_then(JsValue::as_str).map(str::to_owned);
                (read("nextDemoRequest"), read("nextDemoQuestion"))
            })
            .unwrap_or((None, None))
    }

    fn revert(&self, call: RevertCall) -> BoxFut<'_, Result<ClosedRevert, String>> {
        Box::pin(async move {
            // 취소하면 게이트나 도구가 다시 띄우던 서비스가 중간에 멈춰 있을 수 있어 준비되지 않은 서비스도 함께 다시 띄운다
            let unsettled = unsettled_services(self.shared(), self.id(), call.cancelled, call.host_only)?;
            let effects = EngineRevertEffects::new(self.boot().clone(), self.shared().clone(), self.id());
            let options = RevertOptions { host_only: call.host_only, read_only: call.read_only, also_restart: unsettled.clone() };
            let reverted = revert_run(&effects, &options).await?;
            let backup = match &reverted.backup {
                Some(value) => Some(parse_encoded(&value.to_string()).map_err(|_| "보관본 정보를 읽지 못했습니다".to_owned())?),
                None => None,
            };
            let files = RevertedFiles { files: reverted.files.clone(), patch: reverted.patch.clone(), backup };
            let ctx = RestartContext::new(self.boot(), self.shared(), self.id(), &self.config, &self.options);
            let request = RevertRequest { run_id: &call.run_id, cancelled: call.cancelled, host_only: call.host_only, reverted: &files, also_restart: &unsettled, tail: reverted.next };
            finish_revert(&ctx, &request).await?;
            Ok(ClosedRevert { files: reverted.files, kept_docs: reverted.kept_docs })
        })
    }

    fn push_note(&self, note: &str) {
        self.boot().push_terminal_note(note);
    }

    fn notice(&self, text: &str) {
        if let Err(reason) = emit_notice(self.shared(), self.id(), text) {
            eprintln!("[b-studio] 세션 {}의 알림을 기록하지 못했습니다: {reason}", self.id());
        }
    }

    fn clear_attention(&self) {
        clear_terminal_attention(self.shared(), self.id());
    }

    fn note_closed_run(&self, run_id: &str, started_ms: i64, ended_ms: i64) {
        self.boot().telemetry_memory().note_closed_run(run_id, started_ms, ended_ms);
    }

    fn record_observation(&self, gate_reached: bool, status: &str, platform_failure: Option<&str>, model_id: Option<&str>, latency_ms: f64) -> BoxFut<'_, bool> {
        let (env, status, platform_failure, model_id) = (self.env.clone(), status.to_owned(), platform_failure.map(str::to_owned), model_id.map(str::to_owned));
        Box::pin(async move {
            // 파일 IO가 동기라 비동기 실행기를 막지 않게 블로킹 작업으로 부른다. 쓰지 못한 이유는 안에서 `eprintln!`로 남긴다
            match tokio::task::spawn_blocking(move || record_terminal_observation(&env, gate_reached, &status, platform_failure.as_deref(), model_id.as_deref(), latency_ms)).await {
                Ok(recorded) => recorded,
                Err(error) => {
                    eprintln!("[b-studio] 모델 실측 기록 작업이 끝나지 못했습니다: {error}");
                    false
                }
            }
        })
    }

    fn persist(&self) -> BoxFut<'_, ()> {
        Box::pin(async move {
            if let Some(handle) = schedule_persist(self.boot(), self.shared(), self.id()) {
                if let Err(reason) = handle.await {
                    eprintln!("[b-studio] 세션 {}의 저장 작업이 끝나지 못했습니다: {reason}", self.id());
                }
            }
        })
    }
}

impl EngineApp {
    /// 세션 하나의 닫기 호스트. 이 엔진이 만든 세션이 아니거나 만드는 중이면 없다(`Err`). 어디에도 잇지 않았다
    pub async fn terminal_close_host(&self, id: &str) -> Result<EngineCloseHost, String> {
        let run = self.terminal_run_host(id).await?;
        let config = self.sandbox_config()?;
        Ok(EngineCloseHost { run, config, options: self.boot_options().clone(), env: self.env().clone() })
    }
}

impl EngineApp {
    /// 시험용: 스냅샷에 세션에 정한 모델(`modelId`)을 건다(이 엔진에는 모델을 정하는 라우트가 없다). 세션이 없으면 `false`
    #[doc(hidden)]
    pub fn set_model_id_for_test(&self, session_id: &str, model_id: &str) -> bool {
        let Some((_, shared)) = self.live_session(session_id) else { return false };
        let mut table = locked(&shared);
        let Some(entry) = table.entry_mut(session_id) else { return false };
        match entry.snapshot_mut() {
            JsValue::Obj(snapshot) => {
                snapshot.set("modelId", JsValue::str(model_id));
                true
            }
            _ => false,
        }
    }
}

// 시험이 읽는 보조
impl EngineCloseHost {
    #[doc(hidden)]
    pub fn current_run(&self) -> Option<Arc<ActiveRun>> {
        self.boot().run_slot().current()
    }
}
