//! 체크포인트 저장의 커밋 뒤 순서와 실패 갈래(H6d-2b, ADR-324, #1771). `apps/studio/lib/server/sessions.ts`의 `saveCheckpoint`(2141) 뒤쪽과 턴 끝의 저장 호출부(8586~8660)·`landedCheckpoint`(8797)를 옮겼다.
//! 커밋은 d-2a(`checkpoint_commit`)가 한다. 이 모듈은 그 **결과를 세션에 적는 순서**와 **저장이 실패했을 때 어디로 가는가**를 정한다.
//!
//! 커밋 성공 뒤 순서(Node와 같다. 한 칸만 다르다, 아래 "Node와 다르게 한 점" 1):
//! 1. 목록 앞에 더하기 → 2. 게이트 기록(`gatedCheckpoints`) → 3. Git 기억(`remember_git`) → 4. `checkpoint` 이벤트(1~4는 한 표 잠금 안에서 `record_checkpoint_with_memory`) →
//! 5. 병합 미리보기 자리(빈 훅)와 변경 크기(`spawn_change_size`) → 6. 무시된 파일 알림 → 7. F3(`reload_project`) → 저장이 끝난 뒤: 마지막 게이트 검사 기억·시험 보고 수거 자리(빈 훅) → 저장 중 위반 판정(`decide_after_checkpoint`).
//! 실패 갈래: `decide_save_failure`(`HeadMoved` → 되붙이고 `reconcile_terminal_git` 효과, `StagedMismatch` → 되붙이고 돌려보내기, 그 밖 → 다시 던짐), `should_reattach`(`reattach_terminal_run`: 판정과 단계 바꾸기를 한 자물쇠로),
//! 다시 던진 오류의 `landed_checkpoint`(`list(2)` → 판정 `landed_state` → 목록 맞추기).
//! **어디에도 잇지 않았다.** 시험이 `save_checkpoint`를 직접 부른다. 저장 중 위반을 접수해 `run.terminal().violation`에 적는 쪽과 연결은 H6e다.
//!
//! # 함수를 부르는 자리마다 막는 쪽인가 여는 쪽인가
//! - `save_checkpoint`의 **통과**(`SaveResult::Passed`): **여는 쪽**. "체크포인트가 남았다"·"저장이 끝났다"를 알리는 길이다. 그래서 통과는 **커밋이 성공했고 세션에 적는 단계(목록·게이트 기록·Git 기억)가 모두 끝났을 때만**이다.
//!   뒤 단계가 실패하면(목록을 못 적음, Git 기억을 못 읽음) 통과로 접지 않고 `Failed`다. 커밋은 이미 HEAD에 올라갔으므로 되돌리지 않고 `committed_sha`와 `landed`를 함께 돌려 부르는 쪽이 "남은 체크포인트"로 닫게 한다.
//! - 알림류(무시된 파일 알림·변경 크기·F3 실패 알림): 알림일 뿐이다. 읽지 못하면 알림만 생략한다(통과를 막지도 열지도 않는다). 다만 **모르는 것을 "없다"로 적지는 않는다**(변경 크기는 모름이면 알리지 않는다).
//! - `HeadMoved`·`StagedMismatch` 갈래의 선택: **막는 쪽을 가르는 자리**. 이 둘은 "커밋이 HEAD에 오르지 않았다"는 사실 위에서만 되붙이기·돌려보내기로 간다. **`committed_sha`가 있는데 이 둘이 오면 그 갈래로 가지 않는다**
//!   (커밋이 올랐다면 되붙이고 다시 저장하면 그 위에 체크포인트가 하나 더 쌓인다). 그 밖으로 다룬다.
//! - 되붙이기(`reattach`): **여는 쪽**(닫힌 실행이 진행으로 돌아온다). 닫기를 시작했거나 점유가 다른 실행이면 되붙이지 않는다. 판정과 바꾸기가 한 자물쇠 아래라 그 사이에 닫기가 끼지 못한다.
//! - `landed_checkpoint`: **여는 쪽**(되돌리기를 건너뛴다). 확인한 것만 받아들인다: `list(2)`를 읽었고 첫 체크포인트의 sha가 `committed_sha`와 같을 때만 `Yes`. 읽지 못했거나 sha 모양이 아니면 `Unknown`이다.
//!   멈춘 세션은 읽지도 않는다(`No`, Node와 같다).
//!
//! # Node와 다르게 한 점
//! 1. **목록·게이트 기록·Git 기억·이벤트를 한 표 잠금 안에서 함께 바꾼다**(결정 D3). Node는 `snapshot.checkpoints =`와 `rememberGit`(그 안의 `headState` await) 사이에 두 기억이 다른 순간이 있다. 그래서 d-2a의 `MemoryDisagrees` 확인이 정상 경로에서 걸리지 않는다.
//!    HEAD·브랜치는 잠금 **앞에서** 읽는다(기억할 sha는 방금 만든 커밋이라 읽은 값은 브랜치 이름과 "읽었다"는 사실만 쓴다).
//! 2. **Git 기억을 정하지 못하면(HEAD·브랜치를 읽지 못함, 분리된 HEAD) 통과가 아니다.** Node는 `rememberGit`이 조용히 건너뛰어 목록은 새것·기억은 옛것인 채 통과한다. 여기서는 목록·게이트 기록·이벤트까지만 적고(커밋은 이미 있다)
//!    `Failed`(`landed`는 `Yes`)로 돌려준다. 기억이 옛것이라 다음 저장은 `MemoryDisagrees`로 거절하고 다음 턴 검사가 잡는다(닫는 쪽).
//! 3. `HeadMoved`·`StagedMismatch`는 `committed_sha`가 없을 때만 그 갈래로 간다(위).
//! 4. 되붙이기는 `reattach_terminal_run` 한 호출이다(Node는 `shouldReattach`와 `reattachRun`이 따로지만 사이에 기다림이 없어 한 번에 일어났다).
//! 5. 목록을 맞추는 `landed_checkpoint`의 채택은 목록·기억을 한 호출로 적고, **Git 기억을 정하지 못하면 `Unknown`이다**(Node는 기억을 건너뛴 채 `Yes`). 채택한 체크포인트는 게이트 기록에 적지 않는다(Node와 같다: 닫는 쪽).
//! 6. F3로 다시 읽은 프로젝트가 켜기 거름에 걸리면 알림을 한 줄 더 낸다(값은 갈아 끼우고 거름은 다음 실행 열기가 다시 본다, 2026-12-04 결정). Node에는 거름이 없다.
//!
//! # 끊기면 무엇이 남나
//! 커밋 호출 앞의 읽기는 상태를 바꾸지 않는다. 커밋이 HEAD에 오른 뒤 이 Future가 버려지면: 세션 상태는 `record_checkpoint_with_memory` 한 번이 전부 하거나 전혀 하지 않는다(잠금 안에서 검증을 끝낸 뒤에만 바꾼다).
//! 그 앞에서 버려지면 체크포인트는 HEAD에 있으나 목록·기억은 옛것이고, `SaveRequest::on_committed`가 알린 sha는 부르는 쪽의 상태에 남는다(그 sha로 `landed_checkpoint`를 부르면 맞춘다).
//! 그 뒤(알림·변경 크기·F3)에서 버려지면 체크포인트·목록·기억은 이미 맞고 알림만 빠진다. 변경 크기는 따로 띄운 일이라 영향이 없다.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use jangseung_guard::js_json::JsValue;
use jangseung_session::git_realign::{decide_remember, Memory};
use jangseung_session::terminal::turn_end::{decide_after_checkpoint, SavedStep};
use jangseung_session::terminal::turn_end_rest::{decide_save_failure, landed_state, HeadRead, Landed, SaveFailure, SaveStep};
use serde_json::{json, Value};

use super::boot_run::LiveBoot;
use super::change_size_run::{spawn_change_size, EngineChangeSizeHost, Outcome};
use super::checkpoint_commit::{commit_session_checkpoint, CommitError, CommitFacts, CommitFailure, CommitOutcome};
use super::checkpoint_hooks::OnCommitted;
use super::checkpoint_state::{is_sha, record_checkpoint_with_memory};
use super::close_revert::{EngineRevertEffects, HeadState, RevertEffects};
use super::issue_sync_skip::notify_if_published;
use super::merge_preview_run::{spawn_merge_preview, MergePreviewWire};
use super::serve::{locked, Shared};
use super::terminal_core::BoxFut;
use super::terminal_run::ActiveRun;
use super::terminal_verification::last_checkpoint_sha;

/// 무시된(.gitignore) 파일 알림의 글(`noticeIgnoredChanges`에 넘기는 글)
pub const IGNORED_NOTICE: &str = "이번 실행에서 체크포인트에 들어가지 않는 무시된(.gitignore) 파일이 생기거나 바뀌었습니다. 검사 결과에 영향을 줬을 수 있으니 확인하세요";

/// 한 번 저장하는 데 필요한 것. 세션이 쥔 값은 효과가 읽는다
pub struct SaveRequest<'a> {
    pub run_id: &'a str,
    /// 요청 글(`state.request`)
    pub request: &'a str,
    pub request_is_answer: bool,
    pub facts: &'a CommitFacts,
    /// 게이트가 본 지문(추적기의 `tracked()`)
    pub tracked: &'a (dyn Fn() -> BTreeMap<String, String> + Sync),
    /// 커밋이 HEAD에 오른 순간 부르는 바깥 콜백(`state.committedSha = sha`). 이 함수가 중간에 버려져도 부르는 쪽이 올라간 커밋을 안다
    pub on_committed: Option<OnCommitted>,
    /// 게이트가 낸 검사 목록(`passed.checks`). 체크포인트를 남겼을 때만 `lastGateChecks`로 기억한다
    pub gate_checks: Option<Vec<JsValue>>,
}

/// `reconcileTerminalGit`의 결과. 되돌려 실패로 닫았으면 `failed`와 그 요약이다
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reconciled {
    pub failed: bool,
    pub summary: String,
}

/// 저장이 세션과 만나는 자리. 진짜는 [`EngineSaveEffects`], 시험은 호출을 기록하거나 일부러 실패하는 효과를 끼운다
pub trait SaveEffects: Send + Sync {
    /// 커밋(d-2a)
    fn commit<'a>(&'a self, request: &'a SaveRequest<'a>) -> BoxFut<'a, Result<CommitOutcome, CommitError>>;
    /// `checkpoints.headState()`
    fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>>;
    /// `checkpoints.list(2)`의 첫 체크포인트. 체크포인트가 없으면 `Ok(None)`, 읽지 못하면 `Err`
    fn latest_checkpoint(&self) -> BoxFut<'_, Result<Option<Value>, String>>;
    /// `session.snapshot.checkpoints[0]?.sha`
    fn snapshot_head(&self) -> Result<Option<String>, String>;
    /// 목록 앞에 더하기 + 게이트 기록 + Git 기억 + `checkpoint` 이벤트를 **한 번에**(결정 D3). 오류면 아무것도 바꾸지 않았다
    fn record_checkpoint<'a>(&'a self, run_id: &'a str, checkpoint: &'a Value, trailers: &'a [String], memory: Option<Memory>) -> BoxFut<'a, Result<(), String>>;
    /// `checkpoints.ignoredChangedSince(sha)`
    fn ignored_changed_since<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<Vec<String>, String>>;
    /// `emit(session, { type: 'notice', text, at })`
    fn notice(&self, text: &str);
    /// `reloadSessionProject`(F3). 못 읽으면 옛 값을 두고 알림을 낸다(`false`)
    fn reload_project(&self) -> BoxFut<'_, bool>;
    /// 다시 읽은(지금) 프로젝트 값이 켜기 거름(`screen_project`)을 지나는가. 걸리면 까닭
    fn screen_project(&self) -> Result<(), Vec<String>>;
    /// 변경 크기 세기를 띄운다(`scheduleChangeSize`). 기다리지 않는다
    fn schedule_change_size(&self, sha: &str);
    /// 병합 미리보기를 예약한다(`scheduleMergePreview`). 기다리지 않는다. 기본은 빈 훅이고 진짜 효과는 [`spawn_merge_preview`]를 부른다(H6d-5)
    fn schedule_merge_preview(&self, _sha: &str) {}
    /// 요구사항 이슈 동기화 자리(`syncRequirementIssuesInBackground`). 기다리지 않는다. 기본은 빈 훅이다(H6d-5)
    fn schedule_issue_sync(&self) {}
    /// 시험 보고 수거를 띄운다(`collectGateTestReportsInBackground`). **빈 훅**
    fn collect_test_reports(&self, _checks: &[JsValue]) {}
    /// `session.lastGateChecks = passed.checks`
    fn note_gate_checks(&self, checks: Vec<JsValue>);
    /// 세션 중지 신호(`session.stop.signal.aborted`)
    fn stopped(&self) -> bool;
    /// 저장 중이던 실행을 다시 연다(`should_reattach` + `reattachRun`을 한 자물쇠로). 되붙였으면 `true`
    fn reattach(&self) -> bool;
    /// `reconcileTerminalGit(allowUnwind:false)`: 기억한 체크포인트로 되돌리고 실패로 닫는다
    fn reconcile_terminal_git(&self) -> BoxFut<'_, Reconciled>;
    /// 저장하는 동안 접수된 위반(`state.violation`). 접수하는 쪽은 H6e다
    fn violation(&self) -> Option<String>;
    /// `rememberGit` 앞의 `pendingFilesCache.refresh(id)`: 기준이 바뀌어 desk 목록이 기억한 바뀐 파일 수를 버리고 새로 읽은 값을 기다린다(상한 2초, 읽지 못해도 풀린다, #1895)
    fn refresh_pending(&self) -> BoxFut<'_, ()> {
        Box::pin(async {})
    }
}

/// 저장이 통과했다
#[derive(Clone, Debug, PartialEq)]
pub struct Passed {
    /// 남긴 체크포인트. 남길 변경이 없었으면 `None`(`checkpointed == false`)
    pub checkpoint: Option<Value>,
    /// 저장 중 위반 판정(`decide_after_checkpoint`). `FailViolation`이면 부르는 쪽이 체크포인트는 두고 실패로 닫는다
    pub after: SavedStep,
    /// 접수된 위반의 글(`after`가 `FailViolation`일 때)
    pub violation: Option<String>,
}

/// 저장이 던진(다시 던질) 오류. 부르는 쪽의 예외 경로가 `landed`로 분류한다
#[derive(Clone, Debug, PartialEq)]
pub struct Failed {
    /// 사람이 읽을 글
    pub message: String,
    /// 커밋 자체의 실패라면 그 오류
    pub commit_error: Option<CommitError>,
    /// 커밋이 HEAD에 올랐다면 그 sha(`state.committedSha`)
    pub committed_sha: Option<String>,
    /// 남은 체크포인트 판정(`landedCheckpoint`). 멈춘 세션이거나 커밋하지 않았으면 `No`
    pub landed: Landed,
    /// `landed`가 `Yes`일 때 그 체크포인트
    pub landed_checkpoint: Option<Value>,
}

/// 저장의 끝
#[derive(Clone, Debug, PartialEq)]
pub enum SaveResult {
    /// 통과(체크포인트를 남겼거나 남길 변경이 없었다)
    Passed(Passed),
    /// 통과시킨 뒤 커밋하기 전에 내용이 바뀌었다(`StagedMismatch`). 체크포인트는 없고 작업 복사본은 그대로다. 실행을 되붙였다. 부르는 쪽이 게이트 밖 사유로 돌려보낸다
    Moved { files: Vec<String> },
    /// 게이트가 도는 사이 HEAD가 움직여(`HeadMoved`) 되돌리고 실패로 닫았다(`reconcileTerminalGit`이 `failed`). 요약을 부르는 쪽이 닫기 글로 쓴다
    Closed { summary: String },
    /// 다시 던진다(`HeadMoved`인데 되돌리기가 실패로 닫지 않았거나, 그 밖의 오류). 부르는 쪽의 예외 경로가 분류한다
    Failed(Failed),
}

fn failed(message: String, commit_error: Option<CommitError>, committed_sha: Option<String>) -> Failed {
    Failed { message, commit_error, committed_sha, landed: Landed::No, landed_checkpoint: None }
}

/// 커밋 오류를 코어의 갈래로 옮긴다. **커밋이 HEAD에 올랐다면(`committed_sha`) `HeadMoved`·`StagedMismatch`라도 그 갈래가 아니다**
fn save_failure_kind(error: &CommitError) -> SaveFailure {
    if error.committed_sha.is_some() {
        return SaveFailure::Other;
    }
    match error.failure {
        CommitFailure::HeadMoved { .. } => SaveFailure::HeadMoved,
        CommitFailure::StagedMismatch { .. } => SaveFailure::StagedMismatch,
        CommitFailure::Other(_) => SaveFailure::Other,
    }
}

/// 방금 만든 체크포인트로 기억할 Git. 읽지 못했거나 분리된 HEAD면 없다
fn memory_for(state: Result<HeadState, String>, sha: &str) -> Option<Memory> {
    let state = state.ok()?;
    decide_remember(&state.head, state.branch.as_deref(), Some(sha))
}

/// 무시된 파일 알림(`noticeIgnoredChanges`). 알림일 뿐이다: 읽지 못하면 알리지 않는다
async fn notice_ignored(effects: &dyn SaveEffects, since: &str) {
    let Ok(files) = effects.ignored_changed_since(since).await else { return };
    if files.is_empty() {
        return;
    }
    let shown = files.iter().take(20).cloned().collect::<Vec<_>>().join(", ");
    let more = if files.len() > 20 { format!(" 외 {}개", files.len() - 20) } else { String::new() };
    effects.notice(&format!("{IGNORED_NOTICE}: {shown}{more}"));
}

/// F3. 다시 읽은 값이 켜기 거름에 걸리면 값은 갈아 끼운 채로 두고 알린다(거름은 다음 실행 열기가 다시 본다)
async fn reload_and_screen(effects: &dyn SaveEffects) {
    if !effects.reload_project().await {
        return;
    }
    if let Err(reasons) = effects.screen_project() {
        effects.notice(&format!("studio.yaml을 다시 읽었지만 이 엔진이 아직 켜지 못하는 선언이 있어 다음 요청부터 막힙니다: {}", reasons.join("; ")));
    }
}

/// 커밋이 성공한 뒤의 순서
async fn after_commit(effects: &dyn SaveEffects, request: &SaveRequest<'_>, outcome: CommitOutcome) -> Result<Option<Value>, Failed> {
    let CommitOutcome::Committed { checkpoint, sha, committed_sha, trailers, previous_head, reload_project, .. } = outcome else {
        // 남길 변경이 없다(d-2a가 생성 파일 스냅샷은 이미 갱신했다). F3만 한다
        if let CommitOutcome::NoChange { reload_project: true, .. } = outcome {
            reload_and_screen(effects).await;
        }
        return Ok(None);
    };
    // 0. 기준(HEAD)이 바뀌었다: desk 목록이 기억한 바뀐 파일 수는 옛 기준으로 센 값이라 버리고, 새로 읽은 값이 들어온 뒤에 이어 간다(Node `rememberGit`의 첫 줄, #1711·#1895).
    //    상한(2초)이 있고 읽지 못해도 풀린다. 이 함수는 턴 끝 태스크(`tokio::spawn`) 안에서 돈다
    effects.refresh_pending().await;
    // 1~4. 목록 앞에 더하기·게이트 기록·Git 기억·이벤트를 한 번에(D3). HEAD·브랜치는 잠금 앞에서 읽는다
    let memory = memory_for(effects.head_state().await, &sha);
    let remembered = memory.is_some();
    if let Err(reason) = effects.record_checkpoint(request.run_id, &checkpoint, &trailers, memory).await {
        return Err(failed(format!("체크포인트 {sha}를 남겼지만 세션에 적지 못했습니다: {reason}"), None, Some(committed_sha)));
    }
    if !remembered {
        return Err(failed(
            format!("체크포인트 {sha}를 남겼지만 작업 복사본의 HEAD·브랜치를 읽지 못해(또는 분리된 HEAD라) Git 상태를 기억하지 못했습니다"),
            None,
            Some(committed_sha),
        ));
    }
    // 5. 부수 효과 자리(알림만 한다. 막지도 열지도 않는다)
    effects.schedule_merge_preview(&sha);
    effects.schedule_change_size(&sha);
    // 6. 무시된 파일 알림(커밋 앞의 마지막 체크포인트 기준)
    notice_ignored(effects, &previous_head).await;
    // 7. F3
    if reload_project {
        reload_and_screen(effects).await;
    }
    Ok(Some(checkpoint))
}

/// 통과 뒤의 체크포인트 저장(`saveCheckpoint` + 호출부의 갈래). `committed` 이후의 실패는 [`landed_checkpoint`]로 남은 체크포인트를 확인해 `Failed`에 싣는다
pub async fn save_checkpoint(effects: &dyn SaveEffects, request: &SaveRequest<'_>) -> SaveResult {
    let result = match effects.commit(request).await {
        Ok(outcome) => after_commit(effects, request, outcome).await,
        Err(error) => return on_commit_error(effects, request.run_id, error).await,
    };
    match result {
        Ok(checkpoint) => {
            // 호출부: 체크포인트를 남겼으면 마지막 게이트 검사와 시험 보고 수거(빈 훅)
            if checkpoint.is_some() {
                if let Some(checks) = &request.gate_checks {
                    effects.note_gate_checks(checks.clone());
                    effects.collect_test_reports(checks);
                }
                effects.schedule_issue_sync();
            }
            // 이 판정은 저장이 끝난 뒤 **마지막으로** 읽는다(저장하는 동안 접수된 위반이 늦게 와도 통과로 닫지 않는다)
            let violation = effects.violation();
            let after = decide_after_checkpoint(violation.is_some());
            SaveResult::Passed(Passed { checkpoint, after, violation })
        }
        Err(mut failure) => {
            // 커밋은 올랐는데 뒤 단계가 실패했다: 그 체크포인트가 남았는지 Git으로 확인해 싣는다
            let landed = landed_checkpoint(effects, request.run_id, failure.committed_sha.as_deref()).await;
            failure.landed = landed.state;
            failure.landed_checkpoint = landed.checkpoint;
            SaveResult::Failed(failure)
        }
    }
}

/// 커밋 오류의 갈래(`decideSaveFailure`)
async fn on_commit_error(effects: &dyn SaveEffects, run_id: &str, error: CommitError) -> SaveResult {
    let message = error.to_string();
    match decide_save_failure(save_failure_kind(&error)) {
        SaveStep::Rethrow => {
            // 그 밖: 되붙이지 않고 그대로 다시 던진다. 커밋이 올랐다면 남은 체크포인트를 확인한다
            let committed_sha = error.committed_sha.clone();
            let mut failure = failed(message, Some(error), committed_sha);
            let landed = landed_checkpoint(effects, run_id, failure.committed_sha.as_deref()).await;
            failure.landed = landed.state;
            failure.landed_checkpoint = landed.checkpoint;
            SaveResult::Failed(failure)
        }
        SaveStep::RetryMoved => {
            // 체크포인트는 없고 작업 복사본은 그대로다. 실행을 되붙이고 돌려보낸다
            effects.reattach();
            let CommitFailure::StagedMismatch { files } = error.failure else { unreachable!("RetryMoved는 StagedMismatch에서만 온다") };
            SaveResult::Moved { files }
        }
        SaveStep::ReconcileThenRethrow => {
            effects.reattach();
            let reconciled = effects.reconcile_terminal_git().await;
            if reconciled.failed {
                return SaveResult::Closed { summary: reconciled.summary };
            }
            SaveResult::Failed(failed(message, Some(error), None))
        }
    }
}

/// `landedCheckpoint`의 결과
#[derive(Clone, Debug, PartialEq)]
pub struct LandedResult {
    pub state: Landed,
    pub checkpoint: Option<Value>,
}

/// 통과한 턴 끝의 저장이 남긴 체크포인트를 알아본다(S14). `committed`는 저장이 `onCommitted`로 알려 준 sha다(커밋하지 않았으면 없다).
/// 그 커밋이 지금 HEAD(`list(2)`의 첫 것)일 때만 남았다고 보고 세션의 목록·Git 기억을 맞춘다. 목록을 읽지 못했거나 맞추지 못했으면 `Unknown`이다(남았다고 보지 않는다).
/// 멈춘 세션은 읽지 않는다(`No`). `run_id`는 맞출 때 내는 `checkpoint` 이벤트의 실행이다
pub async fn landed_checkpoint(effects: &dyn SaveEffects, run_id: &str, committed: Option<&str>) -> LandedResult {
    let none = |state| LandedResult { state, checkpoint: None };
    let Some(committed) = committed else { return none(Landed::No) };
    if effects.stopped() {
        return none(Landed::No);
    }
    // 읽지 못했거나 sha 모양이 아니면 읽지 못한 것이다(`HeadRead::Failed`). 모양이 틀린 sha를 받아들이지 않는다
    let latest = match effects.latest_checkpoint().await {
        Ok(Some(checkpoint)) => match checkpoint.get("sha").and_then(Value::as_str).filter(|sha| is_sha(sha)).map(str::to_owned) {
            Some(sha) => Some((sha, checkpoint)),
            None => return none(Landed::Unknown),
        },
        Ok(None) => None,
        Err(_) => return none(Landed::Unknown),
    };
    let head = match &latest {
        Some((sha, _)) => HeadRead::Sha(sha),
        None => HeadRead::Empty,
    };
    let state = landed_state(Some(committed), head);
    let (Landed::Yes, Some((sha, checkpoint))) = (state, latest) else { return none(state) };
    // 세션의 목록이 아직 낡았으면 맞춘다(저장이 커밋한 뒤 목록을 고치기 전에 던졌을 수 있다)
    let listed = match effects.snapshot_head() {
        Ok(listed) => listed,
        Err(_) => return none(Landed::Unknown),
    };
    if listed.as_deref() != Some(sha.as_str()) {
        // `rememberGit`의 앞(Node `landedCheckpoint`): 바뀐 파일 수를 새로 읽은 값을 기다린다(상한 있음)
        effects.refresh_pending().await;
        let Some(memory) = memory_for(effects.head_state().await, &sha) else { return none(Landed::Unknown) };
        if effects.record_checkpoint(run_id, &checkpoint, &[], Some(memory)).await.is_err() {
            return none(Landed::Unknown);
        }
        effects.schedule_merge_preview(&sha);
        effects.schedule_change_size(&sha);
    }
    LandedResult { state: Landed::Yes, checkpoint: Some(checkpoint) }
}

// ───────────────────────── 진짜 세션 ─────────────────────────

/// 진짜 세션의 효과. `reconcile`은 `reconcileTerminalGit`을 하는 쪽이 주는 클로저다(이 조각은 잇지 않는다)
pub type ReconcileFn = Arc<dyn Fn() -> BoxFut<'static, Reconciled> + Send + Sync>;

/// 저장하는 동안 접수된 위반을 읽는 자리(`state.violation`). 진짜는 실행의 터미널 상태다
pub type ViolationFn = Arc<dyn Fn() -> Option<String> + Send + Sync>;

pub struct EngineSaveEffects {
    boot: Arc<LiveBoot>,
    shared: Shared,
    id: String,
    ticket: jangseung_session::claim::Ticket,
    violation: ViolationFn,
    reader: EngineRevertEffects,
    reconcile: ReconcileFn,
    background: Mutex<Vec<tokio::task::JoinHandle<Option<Outcome>>>>,
    /// 병합 미리보기의 기억·재생(H6d-5)
    merge: MergePreviewWire,
    /// 따로 띄운 병합 미리보기·이슈 동기화 판정(시험이 끝을 기다린다)
    preview_background: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    issue_background: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl EngineSaveEffects {
    pub fn new(boot: Arc<LiveBoot>, shared: Shared, id: &str, run: Arc<ActiveRun>, reconcile: ReconcileFn, merge: MergePreviewWire) -> Self {
        let ticket = run.ticket;
        Self::with_parts(boot, shared, id, ticket, Arc::new(move || run.terminal().violation.clone()), reconcile, merge)
    }

    /// 실행 대신 표와 위반을 읽는 자리를 받는다(시험은 `ActiveRun`을 만들 수 없다)
    pub fn with_parts(boot: Arc<LiveBoot>, shared: Shared, id: &str, ticket: jangseung_session::claim::Ticket, violation: ViolationFn, reconcile: ReconcileFn, merge: MergePreviewWire) -> Self {
        let reader = EngineRevertEffects::new(boot.clone(), shared.clone(), id);
        EngineSaveEffects { boot, shared, id: id.to_owned(), ticket, violation, reader, reconcile, background: Mutex::new(Vec::new()), merge, preview_background: Mutex::new(Vec::new()), issue_background: Mutex::new(Vec::new()) }
    }

    /// 따로 띄운 병합 미리보기가 모두 끝나기를 기다린다(시험이 쓴다)
    pub async fn join_merge_preview(&self) {
        let handles = std::mem::take(&mut *self.preview_background.lock().unwrap_or_else(PoisonError::into_inner));
        for handle in handles {
            let _ = handle.await;
        }
    }

    /// 따로 띄운 이슈 동기화 판정이 모두 끝나기를 기다린다(시험이 쓴다)
    pub async fn join_issue_sync(&self) {
        let handles = std::mem::take(&mut *self.issue_background.lock().unwrap_or_else(PoisonError::into_inner));
        for handle in handles {
            let _ = handle.await;
        }
    }

    /// 따로 띄운 변경 크기 일이 모두 끝나기를 기다린다(시험이 쓴다)
    pub async fn join_background(&self) -> Vec<Option<Outcome>> {
        let handles = std::mem::take(&mut *self.background.lock().unwrap_or_else(PoisonError::into_inner));
        let mut outcomes = Vec::new();
        for handle in handles {
            outcomes.push(handle.await.unwrap_or(None));
        }
        outcomes
    }
}

impl SaveEffects for EngineSaveEffects {
    fn commit<'a>(&'a self, request: &'a SaveRequest<'a>) -> BoxFut<'a, Result<CommitOutcome, CommitError>> {
        Box::pin(async move { commit_session_checkpoint(&self.boot, &self.shared, &self.id, request.request, request.request_is_answer, request.facts, request.tracked, request.on_committed.clone()).await })
    }

    fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>> {
        self.reader.head_state()
    }

    fn latest_checkpoint(&self) -> BoxFut<'_, Result<Option<Value>, String>> {
        Box::pin(async move {
            let value = self.reader.call("list", json!({ "limit": 2 })).await?;
            let list = value.as_array().ok_or_else(|| "체크포인트 목록의 꼴이 올바르지 않습니다".to_owned())?;
            Ok(list.first().cloned())
        })
    }

    fn snapshot_head(&self) -> Result<Option<String>, String> {
        locked(&self.shared).get(&self.id).map(|entry| last_checkpoint_sha(entry.snapshot())).ok_or_else(|| "세션이 표에 없습니다".to_owned())?
    }

    fn record_checkpoint<'a>(&'a self, run_id: &'a str, checkpoint: &'a Value, trailers: &'a [String], memory: Option<Memory>) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            let persist = record_checkpoint_with_memory(&self.boot, &self.shared, &self.id, run_id, checkpoint, trailers, memory)?;
            if let Some(persist) = persist {
                if let Err(reason) = persist.await {
                    eprintln!("[b-studio] 세션 {}의 저장 작업이 끝나지 못했습니다: {reason}", self.id);
                }
            }
            Ok(())
        })
    }

    fn ignored_changed_since<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<Vec<String>, String>> {
        self.reader.ignored_changed_since(sha)
    }

    fn notice(&self, text: &str) {
        self.reader.notice(text);
    }

    fn reload_project(&self) -> BoxFut<'_, bool> {
        Box::pin(async move { self.boot.reload_project(&self.shared, &self.id).await })
    }

    fn screen_project(&self) -> Result<(), Vec<String>> {
        match self.boot.screen() {
            Ok(()) => Ok(()),
            Err(super::boot_run::BootRunError::Unsupported(reason)) => Err(vec![reason]),
            Err(super::boot_run::BootRunError::Failed { message, .. }) => Err(vec![message]),
        }
    }

    fn schedule_merge_preview(&self, _sha: &str) {
        // 체크포인트가 목록 맨 앞에 오르고 Git 기억이 적힌 뒤에 불린다(`after_commit`·`landed_checkpoint`). 기다리지 않는다
        // (재생은 세션 표의 최신 체크포인트를 읽는다: 인자 sha는 쓰지 않는다)
        if let Some(handle) = spawn_merge_preview(self.merge.world.clone(), self.merge.replay.clone(), self.shared.clone(), self.boot.clone(), &self.id) {
            self.preview_background.lock().unwrap_or_else(PoisonError::into_inner).push(handle);
        }
    }

    fn refresh_pending(&self) -> BoxFut<'_, ()> {
        self.reader.refresh_pending()
    }

    fn schedule_issue_sync(&self) {
        let (boot, shared, id) = (self.boot.clone(), self.shared.clone(), self.id.clone());
        let handle = tokio::task::spawn_blocking(move || notify_if_published(&boot, &shared, &id));
        self.issue_background.lock().unwrap_or_else(PoisonError::into_inner).push(handle);
    }

    fn schedule_change_size(&self, sha: &str) {
        let host = Arc::new(EngineChangeSizeHost::new(self.boot.clone(), self.shared.clone(), &self.id));
        let handle = spawn_change_size(host, sha.to_owned());
        self.background.lock().unwrap_or_else(PoisonError::into_inner).push(handle);
    }

    fn note_gate_checks(&self, checks: Vec<JsValue>) {
        self.boot.note_last_gate_checks(checks);
    }

    fn stopped(&self) -> bool {
        self.boot.is_cancelled()
    }

    fn reattach(&self) -> bool {
        self.boot.state().reattach_terminal_run(self.ticket)
    }

    fn reconcile_terminal_git(&self) -> BoxFut<'_, Reconciled> {
        (self.reconcile)()
    }

    fn violation(&self) -> Option<String> {
        (self.violation)()
    }
}

#[cfg(test)]
#[path = "checkpoint_save_tests.rs"]
mod tests;
