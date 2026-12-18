//! 터미널 실행의 변경 전 기준 만들기(H4e, ADR-287, #1620). `apps/studio/lib/server/sessions.ts`의 `terminalVerification`(7248)을 옮겼다: 파일을 바꿀 수 있는 첫 도구 직전이나 턴 끝에서
//! 실행마다 **한 번** 샌드박스를 켜고, 인프라를 확인하고, 마지막 체크포인트의 요구사항 문서를 고정하고, 작업 복사본의 지금 변경을 게이트에 알리고, 검증 게이트를 만든다.
//! 부품은 H4a(`Workspace`)·H4b(`ChangeTracker`)·H4c(`ensure_ready_session_infra`)·H4d(`Gate::create`)·H1(`checkpoint_pending`)이고, 이 모듈은 **순서와 접착**만 한다.
//! **어디에도 잇지 않았다**: 쓰기 직전 처리기는 H5, 턴 끝은 H6이다. 시험이 `terminal_verification`·`EngineApp::terminal_verification`을 직접 부른다.
//!
//! # 막는 쪽/여는 쪽
//! 이 모듈의 판정은 모두 **막는 쪽**이다. 기준을 만들지 못하면 쓰기는 거절된다(기준 없이 바뀐 변경은 나중에 잡는 기준에 "원래 그랬던 것"으로 섞인다). 그래서
//! - 어느 단계가 `Err`·패닉·취소·Future 버림으로 끝나도 기준은 만들어지지 않고, 만들던 `Workspace`·`ChangeTracker`·`Gate`는 어디에도 남지 않는다(시도마다 새 객체. 실패한 시도의 것을 이어받지 않는다).
//! - 실패를 삼키는 자리가 없다. `.ok()`·`unwrap_or`·`let _ =`로 단계 결과를 접지 않는다. 첫 `sync`의 결과(`changed`·`rejected`)만 Node처럼 쓰지 않는데,
//!   `tolerate_existing=false`라 거절은 "원래 있던 것"이 되지 않고 턴 끝의 `sync`가 다시 거절로 돌려준다(시험이 본다).
//! - 모르는 모양의 프로젝트 값(`spec`·`workflow`·`tests`·`evaluationAssets`)은 비어 있다고 읽지 않고 `Err`다.
//! - 여는 쪽은 없다. 허용 목록으로 쓰이는 판정이 하나도 없다.
//!
//! # Node와 다르게 한 점
//! 1. **요구사항 문서를 읽지 못하면 `Err`다.** Node의 `fileAt`은 git 실패를 "없음"(`undefined`→`null`)으로 접는다. 여기서는 `blobAt`(없음과 실패를 가른다)을 쓰고, 실패·링크·서브모듈·폴더는 `Err`다.
//!    기준이 "없음"으로 접히면 디스크에 있는 문서가 처음부터 있던 것으로 읽힌다. 읽은 바이트는 `Workspace`가 같은 파일을 읽는 방식(`from_utf8_lossy`)으로 글자로 바꾼다.
//!    체크포인트의 sha는 16진수(4~64자)가 아니면 `Err`다(git 인자로 넘기기 전에 본다).
//! 2. **프로젝트 값은 한 번 읽어 끝까지 쓴다.** Node는 `session.project`를 평가 자산 단계와 작업 공간·게이트 단계에서 따로 읽는다. 여기서는 같은 값이다(H6이 갈아 끼울 자리는 `deps.project()`다, F3).
//! 3. **평가 자산 선언이 있으면 `syncEvaluationAssetsFromCheckpoint`의 자리에서 `Err`다**(F1과 같은 이유로 H4d의 `create`도 닫는다. 앞에서 닫으면 인프라 확인 뒤 불필요한 일을 하지 않는다).
//! 4. **프로젝트 루트와 작업 복사본(저장소)이 같은 폴더가 아니면 `Err`다.** Node는 `Workspace(project.root)`와 `CheckpointStore(workDir)`을 따로 만든다. 같은 폴더를 가리킨다는 가정이 깨지면
//!    바뀐 파일 이름이 서로 다른 기준으로 읽힌다. 이 엔진이 만드는 세션은 둘이 같다(`prepare_workdir`의 `project_root == work_dir`).
//! 5. **실행이 이 세션의 열린 실행이 아니면 만들지 않는다**(`EngineApp::terminal_verification`). Node는 실행 객체가 곧 세션의 것이라 이 확인이 없다.
//! 6. **오류가 구조를 갖는다**(`VerificationError`): 켜기 실패의 플랫폼 표시와 사유(`bootFailureErrors`), 취소로 끝났는가. 턴 끝이 글을 갈라 읽지 않는다.
//! 7. **Future가 버려지면 만들던 일이 멈춘다**(Node는 약속이 끝까지 돈다). 켜기는 세션 단위로 따로 띄운 작업이라 계속 돈다. 남는 것이 없다: 만들던 객체는 이 Future의 지역값이고, 읽기 자식 프로세스는 `kill_on_drop`이다.
//!    "만들기를 시작했다"(`verification_started`)는 남는다(아래).
//!
//! # `verification_started`와 Node의 `state.verification !== undefined`
//! 만드는 중 참(같음), 성공 뒤 참(같음), 실패·패닉·취소로 끝난 시도 거짓(Node는 `prepared.catch`가 비운다. 같음).
//! 다른 한 칸: **부른 쪽이 모두 버려진 시도**는 Rust에서 "시작했다"로 남고 만들던 일은 멈춘다. Node는 같은 약속이 끝까지 돌아 성공이면 참, 실패면 거짓이 된다.
//! 이 값은 읽기만 요청이 앞선 변경이 있는 실행에 이어 켜졌는지(`readOnlyAfterWork`)만 가른다. 참으로 남으면 지름길 대신 게이트로 가므로 닫는 쪽이다.
//!
//! # 취소
//! 세 신호(세션 중지·`run.cancel`·`run.deadline`)가 하나라도 서 있으면 시작하지 않고, 도는 중에 서면 만들던 일을 버린다. 한 번 선 신호는 꺼지지 않는다.
//! 이미 만든 기준은 신호가 서도 그대로 돌려준다(Node가 만든 약속을 돌려주는 것과 같다. 쓰는 쪽이 신호를 따로 본다).

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Weak};

use base64::Engine as _;
use jangseung_guard::js_json::JsValue;
use jangseung_guard::requirements::REQUIREMENTS_FILE;
use jangseung_io::change_tracker::{ChangeTracker, Fingerprinter, PendingFiles, TrackerOptions};
use jangseung_io::checkpoint_clone::Author;
use jangseung_io::checkpoint_pending::{pending_excluded_files, pending_files, staged_fingerprints};
use jangseung_io::checkpoint_remote::Repo;
use jangseung_io::container_verify::Cancel;
use jangseung_io::gate_state::{Gate, GateOptions};
use jangseung_io::workspace_state::{OutsideSyncSource, Workspace};
use serde_json::{json, Value};

use super::boot_run::{BootRunError, LiveBoot};
use super::serve::EngineApp;
use super::session_infra::InfraOutcome;
use super::terminal_core::BoxFut;
use super::terminal_prompt::fail_text;
use super::terminal_run::ActiveRun;
use super::workdir::excluded_hook;

/// `TERMINAL_MAX_VERIFY_ATTEMPTS`(`sessions.ts` 6115)
pub const TERMINAL_MAX_VERIFY_ATTEMPTS: u32 = 3;

/// 켜기 실패가 `ensureBooted`의 `failure`에 적는 앞머리(`샌드박스를 켜지 못했습니다: <사유>`)
const BOOT_FAILED_PREFIX: &str = "샌드박스를 켜지 못했습니다: ";

// ───────────────────────── 결과와 오류 ─────────────────────────

/// 변경 전 기준(`TerminalVerification`). `Arc<Verification>`이 사라지면 작업 공간·추적기·게이트도 사라진다: 추적기는 작업 공간을 쥐고, 작업 공간은 추적기를 **약한 참조**로만 쥔다.
/// 도구 서버가 쓰는 `context`(H7)는 두지 않았다
pub struct Verification {
    pub workspace: Arc<Workspace>,
    pub tracker: Arc<ChangeTracker>,
    pub gate: Arc<Gate>,
    /// 게이트가 돌릴 테스트 선언(`project.spec.workflow.tests ?? []`). 보고서를 수거할 때 체크를 서비스에 짝짓는다
    pub gate_tests: JsValue,
}

impl std::fmt::Debug for Verification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Verification").field("root", &self.workspace.root()).field("attempts", &self.gate.attempts()).finish()
    }
}

/// 켜기가 실패해서 난 오류의 표시(`bootFailureErrors`): 그 켜기 실패가 샌드박스·도커 쪽이었는가와 사유.
/// 턴 끝의 예외 경로가 "플랫폼 실패는 되돌리지 않는다"를 정하는 근거다(ADR-217). 코드가 원인일 수 있는 실패는 `platform=false`다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootFailure {
    pub platform: bool,
    pub reason: String,
}

/// 변경 전 기준을 만들지 못한 까닭. 글(`message`)은 쓰기 거절 글에 쓰이고, 판정은 구조 필드가 한다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationError {
    pub message: String,
    /// 켜기 실패에서 난 오류일 때만 있다(인프라·문서 읽기·게이트 만들기 등 다른 실패에는 없다)
    pub boot: Option<BootFailure>,
    /// 세션 중지·실행 취소·시간 상한으로 끝났다
    pub aborted: bool,
}

impl VerificationError {
    pub fn failed(message: impl Into<String>) -> Self {
        Self { message: message.into(), boot: None, aborted: false }
    }

    fn abort(message: impl Into<String>) -> Self {
        Self { message: message.into(), boot: None, aborted: true }
    }

    /// 샌드박스·도커 쪽 켜기 실패였는가(`bootFailureErrors.get(error)?.platform === true`)
    pub fn platform(&self) -> bool {
        self.boot.as_ref().is_some_and(|boot| boot.platform)
    }

    /// `ensure_booted`의 실패. 502는 켜기가 `failed`로 끝난 길에서만 나오고(`bootFailureErrors`에 적히는 자리), 404·409는 켜기 실패가 아니라 표시가 없다.
    /// 거름에 걸린 것(`Unsupported`)도 표시가 없다
    pub fn from_boot(error: BootRunError) -> Self {
        match error {
            BootRunError::Unsupported(message) => Self::failed(message),
            BootRunError::Failed { status, message, platform } => {
                let boot = (status == 502 || platform).then(|| BootFailure { platform, reason: message.strip_prefix(BOOT_FAILED_PREFIX).unwrap_or(&message).to_owned() });
                Self { message, boot, aborted: false }
            }
        }
    }
}

impl std::fmt::Display for VerificationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for VerificationError {}

// ───────────────────────── 의존 ─────────────────────────

/// 만들기의 단계 표지(`VerificationDeps::step`). 순서 시험이 읽는다. 아무 일도 하지 않는다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Boot,
    Infra,
    EvaluationAssets,
    Requirements,
    Workspace,
    TrackerSync,
    UseOutsideSync,
    GateCreate,
}

/// 만들기가 세션에서 읽는 것들. 진짜는 [`EngineVerificationDeps`], 시험은 가짜를 끼운다. 모두 읽기·확인이고 이 모듈 밖에 상태를 남기지 않는다
pub trait VerificationDeps: Send + Sync {
    /// 시험이 순서를 읽는 표지. 기본은 아무것도 하지 않는다
    fn step(&self, _step: Step) {}
    /// 세션 중지 신호가 섰는가(`session.stop.signal.aborted`)
    fn is_stopped(&self) -> bool;
    /// 세션 중지 신호가 서면 끝나는 Future
    fn stopped(&self) -> BoxFut<'_, ()>;
    /// `ensureBooted(session)`
    fn ensure_booted(&self) -> BoxFut<'_, Result<(), VerificationError>>;
    /// `ensureReadySessionInfra`: 실패하면 사람이 읽을 사유
    fn ensure_infra(&self) -> BoxFut<'_, Result<(), String>>;
    /// `session.project`. H6이 체크포인트 뒤에 갈아 끼울 때 이 읽기가 바뀐 값을 준다(F3)
    fn project(&self) -> BoxFut<'_, Result<JsValue, String>>;
    /// `session.snapshot.checkpoints[0]?.sha`. 체크포인트가 없으면 `Ok(None)`
    fn last_checkpoint(&self) -> BoxFut<'_, Result<Option<String>, String>>;
    /// 그 체크포인트에 커밋된 요구사항 문서. 그 시점에 없으면 `Ok(None)`, 읽지 못했으면 `Err`
    fn requirements_at(&self, sha: &str) -> BoxFut<'_, Result<Option<String>, String>>;
    /// 도구 밖 변경 목록(`changesOutsideTools`)과 스테이징 지문(`stagedFingerprints`)을 읽는 쪽. 같은 저장소를 읽는다
    fn outside_readers(&self, project: &JsValue) -> BoxFut<'_, Result<(PendingFiles, Fingerprinter), String>>;
}

// ───────────────────────── 만들기 ─────────────────────────

fn abort_message(cause: &str) -> String {
    format!("{cause}으로 변경 전 기준을 만들지 않았습니다")
}

/// 이미 서 있는 신호가 있으면 그 오류
fn standing_abort(deps: &dyn VerificationDeps, run: &ActiveRun) -> Option<VerificationError> {
    if deps.is_stopped() {
        return Some(VerificationError::abort(abort_message("세션 중지")));
    }
    if run.cancel.is_cancelled() {
        return Some(VerificationError::abort(abort_message("실행 취소")));
    }
    if run.deadline.is_cancelled() {
        return Some(VerificationError::abort(abort_message("턴 끝 검증의 시간 상한")));
    }
    None
}

/// `terminalVerification(session, run)`: 이 실행의 변경 전 기준. 실행마다 한 번 만들고 같이 부른 쪽은 한 시도를 기다려 같은 결과를 받는다.
/// 실패(오류·패닉·취소)한 시도는 버려지고 다음 호출이 처음부터 다시 만든다. 부른 쪽이 모두 버려지면 만들던 일이 멈추고 남는 것이 없다
pub async fn terminal_verification(deps: &dyn VerificationDeps, run: &ActiveRun) -> Result<Arc<Verification>, VerificationError> {
    run.ensure_verification(|| make(deps, run)).await
}

async fn make(deps: &dyn VerificationDeps, run: &ActiveRun) -> Result<Arc<Verification>, VerificationError> {
    // `signal.throwIfAborted()`
    if let Some(error) = standing_abort(deps, run) {
        return Err(error);
    }
    let building = build(deps, run);
    // 신호가 먼저 보이면 만들던 일을 버린다(`biased`: 같이 준비됐으면 취소를 고른다. 막는 쪽)
    tokio::select! {
        biased;
        () = deps.stopped() => Err(VerificationError::abort(abort_message("세션 중지"))),
        () = run.cancel.cancelled() => Err(VerificationError::abort(abort_message("실행 취소"))),
        () = run.deadline.cancelled() => Err(VerificationError::abort(abort_message("턴 끝 검증의 시간 상한"))),
        built = building => built,
    }
}

async fn build(deps: &dyn VerificationDeps, run: &ActiveRun) -> Result<Arc<Verification>, VerificationError> {
    // 1) 샌드박스 켜기
    deps.step(Step::Boot);
    deps.ensure_booted().await?;
    // 2) 인프라 확인. 빠졌으면 거절한다(F2: 다시 올리지 않는다)
    deps.step(Step::Infra);
    deps.ensure_infra().await.map_err(VerificationError::failed)?;
    // 3) 평가 자산: 선언이 있으면 이 엔진은 복사본을 맞추지 않으므로 닫는다. 프로젝트 값은 여기서 한 번 읽어 끝까지 쓴다
    deps.step(Step::EvaluationAssets);
    let project = deps.project().await.map_err(VerificationError::failed)?;
    reject_evaluation_assets(&project).map_err(VerificationError::failed)?;
    let root = project_root(&project).map_err(VerificationError::failed)?;
    let gate_tests = gate_tests_of(&project).map_err(VerificationError::failed)?;
    // 4) 기준은 서버가 아는 마지막 체크포인트의 문서다(디스크가 아니다). 체크포인트가 없거나 그 시점에 문서가 없을 때만 "없음"이다
    deps.step(Step::Requirements);
    let baseline = match deps.last_checkpoint().await.map_err(VerificationError::failed)? {
        None => None,
        Some(sha) => deps.requirements_at(&sha).await.map_err(VerificationError::failed)?,
    };
    // 5) 작업 공간과 실행 시작
    deps.step(Step::Workspace);
    let workspace = Arc::new(Workspace::new(Path::new(&root)));
    workspace.begin_run(Some(baseline)).map_err(|error| VerificationError::failed(error.to_string()))?;
    // 6) 추적기와 첫 동기화. 실행 전부터 있던 변경도 검증 대상이다(ADR-131): `tolerate_existing=false`.
    //    게이트가 다룰 수 없는 경로는 처음부터 있었어도 봐주지 않는다. 앞 실행이 남긴 비밀 파일이나 링크가 다음 실행에서 그대로 커밋되기 때문이다
    deps.step(Step::TrackerSync);
    let (pending, fingerprint) = deps.outside_readers(&project).await.map_err(VerificationError::failed)?;
    let tracker = Arc::new(ChangeTracker::new(workspace.clone(), pending, TrackerOptions { tolerate_existing: false, fingerprint }));
    // 첫 `sync`의 결과(`changed`·`rejected`)는 Node처럼 쓰지 않는다. 읽기 실패는 `?`로 올린다
    tracker.sync().await.map_err(VerificationError::failed)?;
    // 7) 보호 경로 파일을 처음 쓰기 직전에 고정하기 전에 이 추적기로 도구 밖 변경을 먼저 옮긴다(이슈 #992). **첫 sync 뒤**다. 작업 공간은 추적기를 약한 참조로만 쥔다
    deps.step(Step::UseOutsideSync);
    let weak_tracker: Weak<ChangeTracker> = Arc::downgrade(&tracker);
    let source: Weak<dyn OutsideSyncSource> = weak_tracker;
    workspace.use_outside_sync(source);
    // 8) 게이트. 확인 선언 변경 허용은 이 순간의 실행 상태 값이다(F4, ADR-164)
    deps.step(Step::GateCreate);
    let allow_check_changes = run.terminal().allow_check_changes;
    let gate = Gate::create(GateOptions {
        project,
        workspace: workspace.clone(),
        allow_breaking: false,
        max_verify_attempts: TERMINAL_MAX_VERIFY_ATTEMPTS,
        allow_check_changes,
        light: false,
        recheck: false,
    })
    .await
    .map_err(|error| VerificationError::failed(error.message))?;
    Ok(Arc::new(Verification { workspace, tracker, gate: Arc::new(gate), gate_tests }))
}

// ───────────────────────── 프로젝트 값 읽기(모르면 거절) ─────────────────────────

fn project_root(project: &JsValue) -> Result<String, String> {
    match project.prop("root").and_then(JsValue::as_str) {
        Some(root) if !root.is_empty() => Ok(root.to_owned()),
        _ => Err("프로젝트 root를 읽을 수 없습니다".to_owned()),
    }
}

fn workflow_of(project: &JsValue) -> Result<Option<&JsValue>, String> {
    match project.prop("spec") {
        Some(spec @ JsValue::Obj(_)) => match spec.prop("workflow") {
            None | Some(JsValue::Null) => Ok(None),
            Some(workflow @ JsValue::Obj(_)) => Ok(Some(workflow)),
            Some(_) => Err("workflow 선언의 모양을 알 수 없습니다".to_owned()),
        },
        _ => Err("studio.yaml 값의 모양을 알 수 없습니다".to_owned()),
    }
}

/// `syncEvaluationAssetsFromCheckpoint`의 자리. 선언이 없으면(없음·`null`·빈 목록) 통과, 있거나 모양을 알 수 없으면 거절이다
fn reject_evaluation_assets(project: &JsValue) -> Result<(), String> {
    let Some(workflow) = workflow_of(project)? else { return Ok(()) };
    match workflow.prop("evaluationAssets") {
        None | Some(JsValue::Null) => Ok(()),
        Some(JsValue::Arr(assets)) if assets.is_empty() => Ok(()),
        Some(JsValue::Arr(_)) => Err("평가 자산 선언이 있어 이 엔진은 기준을 만들지 않습니다(체크포인트 판으로 복사본을 맞추는 길을 옮기지 않았습니다)".to_owned()),
        Some(_) => Err("평가 자산 선언의 모양을 알 수 없습니다".to_owned()),
    }
}

/// `project.spec.workflow?.tests ?? []`
fn gate_tests_of(project: &JsValue) -> Result<JsValue, String> {
    let Some(workflow) = workflow_of(project)? else { return Ok(JsValue::Arr(Vec::new())) };
    match workflow.prop("tests") {
        None | Some(JsValue::Null) => Ok(JsValue::Arr(Vec::new())),
        Some(tests @ JsValue::Arr(_)) => Ok(tests.clone()),
        Some(_) => Err("tests 선언의 모양을 알 수 없습니다".to_owned()),
    }
}

// ───────────────────────── 접착: 세션의 저장소 ─────────────────────────

/// 저장소를 여는 쪽. 읽을 때마다 연다(`Repo`는 `&mut`로 캐시를 쥔다). 열지 못하면 `Err`다
pub type RepoOpener = Arc<dyn Fn() -> Result<Repo, String> + Send + Sync>;

/// 체크포인트 저장소(`session.checkpoints`): 작업 복사본의 Git. 생성 파일 제공자를 붙인다(`excludedFiles: generatedFilePaths`).
/// 요청 시작 처리기(H3 `EnginePromptEffects`)와 이 모듈이 **같은 함수**로 연다: 두 곳이 같은 저장소(작업 복사본·git·생성 파일 훅)를 읽는다
/// `author`는 만들 때 작업 복사본에 넣은 체크포인트 작성자다(`PersistBase::author`). 통과 기록(트레일러)은 이 이메일로 만든 커밋에서만 믿는다(#1815)
pub fn session_repo(state_dir: &str, author: &Author) -> Repo {
    Repo {
        root: state_dir.to_owned(),
        git_bin: "git".to_owned(),
        git_dir: None,
        start: None,
        subdir: None,
        hook: Some(excluded_hook()),
        author_email: Some(jangseung_guard::checkpoint_git::encode_reserved(&author.email)),
        author_name: Some(jangseung_guard::checkpoint_git::encode_reserved(&author.name)),
        has_excluded_files: true,
    }
}

/// 내 폴더 방식의 체크포인트 저장소(`new CheckpointStore(workDir, { author, gitDir: path.join(stateDir, '.git') })`): 작업 트리는 사용자 폴더, 저장소는 세션 폴더의 `.git`.
/// Node는 생성 파일 제공자(`excludedFiles`)를 넘기지 않는다(`hasExcludedFiles: false`). 사용자 폴더의 `.git`은 읽지도 쓰지도 않는다
pub fn local_session_repo(work_dir: &str, state_dir: &str, author: &Author) -> Repo {
    Repo {
        root: work_dir.to_owned(),
        git_bin: "git".to_owned(),
        git_dir: Some(jangseung_guard::node_path::join(&[state_dir, ".git"])),
        start: None,
        subdir: None,
        hook: None,
        author_email: Some(jangseung_guard::checkpoint_git::encode_reserved(&author.email)),
        author_name: Some(jangseung_guard::checkpoint_git::encode_reserved(&author.name)),
        has_excluded_files: false,
    }
}

/// 작업 복사본 폴더를 그대로 여는 `RepoOpener`
pub fn session_repo_opener(state_dir: &str, author: Author) -> RepoOpener {
    let dir = state_dir.to_owned();
    Arc::new(move || Ok(session_repo(&dir, &author)))
}

/// `changesOutsideTools(session)`: b-studio 도구를 거치지 않고 바뀐 파일(CLI가 직접 고친 것). git이 추적하는 변경과 추적하지 않는 생성 파일(studio.yaml 등, ADR-067)의 합집합이다.
/// 생성 파일이 빠지면 확인 선언을 고친 것이 검증 없이 지나간다. 순서는 `[...new Set([...추적, ...생성])]`과 같다. 읽지 못하면 `Err`다("변경 없음"으로 접지 않는다)
pub(super) async fn changes_outside_tools(repo: &mut Repo) -> Result<Vec<String>, String> {
    let tracked = pending_files(repo).await.map_err(|fail| fail_text(&fail))?;
    let generated = pending_excluded_files(repo).await.map_err(|fail| fail_text(&fail))?;
    let mut seen: HashSet<String> = HashSet::new();
    Ok(tracked.into_iter().chain(generated).filter(|file| seen.insert(file.clone())).collect())
}

/// `PendingFiles`로 싼 `changes_outside_tools`
pub fn changes_outside_tools_reader(open: RepoOpener) -> PendingFiles {
    Arc::new(move || {
        let open = open.clone();
        Box::pin(async move {
            let mut repo = open()?;
            changes_outside_tools(&mut repo).await
        })
    })
}

/// `Fingerprinter`로 싼 `staged_fingerprints`: 지문은 git이 스테이징할 때의 것을 쓴다. 통과한 뒤 커밋되는 내용이 검증한 내용과 같은지 그대로 견주는 근거라서 **같은 함수**여야 한다
pub fn staged_fingerprint_reader(open: RepoOpener) -> Fingerprinter {
    Arc::new(move |files: Vec<String>| {
        let open = open.clone();
        Box::pin(async move {
            let mut repo = open()?;
            staged_fingerprints(&mut repo, &files).await.map_err(|fail| fail_text(&fail)).map(|map| map.into_iter().collect::<BTreeMap<_, _>>())
        })
    })
}

// ───────────────────────── 진짜 세션 ─────────────────────────

/// 진짜 세션이 주는 값들(가짜 도커 위에서도 같다)
pub struct EngineVerificationDeps {
    app: Arc<EngineApp>,
    id: String,
    boot: Arc<LiveBoot>,
    host: super::terminal_run::EngineRunHost,
}

fn is_hex_sha(text: &str) -> bool {
    (4..=64).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// 마지막 체크포인트의 sha. `checkpoints`가 배열이 아니거나 첫 항목의 `sha`가 글이 아니면 읽지 못한 것이다
pub(super) fn last_checkpoint_sha(snapshot: &JsValue) -> Result<Option<String>, String> {
    match snapshot.prop("checkpoints") {
        Some(JsValue::Arr(list)) => match list.first() {
            None => Ok(None),
            Some(first) => match first.prop("sha").and_then(JsValue::as_str) {
                Some(sha) => Ok(Some(sha.to_owned())),
                None => Err("세션 스냅샷의 마지막 체크포인트에서 sha를 읽지 못했습니다".to_owned()),
            },
        },
        _ => Err("세션 스냅샷의 checkpoints를 읽지 못했습니다".to_owned()),
    }
}

/// `blobAt`의 답에서 요구사항 문서를 꺼낸다. 없음(`missing`)만 `Ok(None)`이고 읽지 못함·일반 파일이 아님은 `Err`다
fn requirements_from_answer(answer: &str) -> Result<Option<String>, String> {
    let parsed: Value = serde_json::from_str(answer).map_err(|_| "요구사항 문서 읽기의 답을 해석하지 못했습니다".to_owned())?;
    if parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        let reason = parsed.get("message").and_then(Value::as_str).unwrap_or("이유를 알 수 없습니다");
        return Err(format!("마지막 체크포인트의 요구사항 문서를 읽지 못했습니다: {reason}"));
    }
    let value = parsed.get("value").ok_or_else(|| "요구사항 문서 읽기의 답에 값이 없습니다".to_owned())?;
    match value.get("kind").and_then(Value::as_str) {
        Some("missing") => Ok(None),
        Some("file") => {
            let encoded = value.get("content").and_then(Value::as_str).ok_or_else(|| "요구사항 문서의 내용을 읽지 못했습니다".to_owned())?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| "요구사항 문서의 내용을 풀지 못했습니다".to_owned())?;
            Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
        }
        Some("unsupported") => Err("마지막 체크포인트의 요구사항 문서가 일반 파일이 아닙니다(링크·서브모듈·폴더)".to_owned()),
        _ => Err("요구사항 문서 읽기의 답을 알아보지 못했습니다".to_owned()),
    }
}

/// 작업 공간(프로젝트 루트)과 변경을 읽는 저장소(작업 복사본)가 같은 폴더여야 같은 이름으로 읽힌다. 실제 위치(링크를 푼 것)가 같지 않으면, 읽지 못해도 `Err`다
pub(super) async fn check_same_folder(project_root: &str, repo_root: &str) -> Result<(), String> {
    let (project_real, repo_real) = (tokio::fs::canonicalize(project_root).await, tokio::fs::canonicalize(repo_root).await);
    match (project_real, repo_real) {
        (Ok(a), Ok(b)) if a == b => Ok(()),
        (Ok(a), Ok(b)) => Err(format!("프로젝트 루트({})와 작업 복사본({})이 다른 폴더라 변경을 같은 이름으로 읽을 수 없습니다", a.display(), b.display())),
        _ => Err("프로젝트 루트나 작업 복사본의 실제 위치를 읽지 못했습니다".to_owned()),
    }
}

impl VerificationDeps for EngineVerificationDeps {
    fn is_stopped(&self) -> bool {
        self.boot.is_cancelled()
    }

    fn stopped(&self) -> BoxFut<'_, ()> {
        Box::pin(async move { self.boot.stop_signal().cancelled().await })
    }

    fn ensure_booted(&self) -> BoxFut<'_, Result<(), VerificationError>> {
        Box::pin(async move { self.app.ensure_booted(&self.id).await.map_err(VerificationError::from_boot) })
    }

    fn ensure_infra(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async move {
            // 취소는 만들기 전체가 이 Future를 버리는 것으로 한다(`ps` 자식은 `kill_on_drop`이다). 그래서 여기서는 서지 않는 신호를 준다
            match self.app.ensure_ready_session_infra(&self.id, &Cancel::default()).await {
                InfraOutcome::Ok => Ok(()),
                InfraOutcome::Failed(reason) => Err(reason),
            }
        })
    }

    fn project(&self) -> BoxFut<'_, Result<JsValue, String>> {
        Box::pin(async move { Ok((*self.boot.project()).clone()) })
    }

    fn last_checkpoint(&self) -> BoxFut<'_, Result<Option<String>, String>> {
        Box::pin(async move { self.host.with_snapshot(last_checkpoint_sha).unwrap_or_else(|| Err("세션 스냅샷을 읽지 못했습니다".to_owned())) })
    }

    fn requirements_at(&self, sha: &str) -> BoxFut<'_, Result<Option<String>, String>> {
        let sha = sha.to_owned();
        Box::pin(async move {
            if !is_hex_sha(&sha) {
                return Err("마지막 체크포인트의 sha 모양을 알 수 없습니다".to_owned());
            }
            let input = json!({ "root": self.boot.state_dir(), "gitBin": "git", "file": REQUIREMENTS_FILE, "ref": sha });
            let answer = jangseung_io::checkpoint_remote::run("blobAt", &input.to_string(), None).await;
            requirements_from_answer(&answer)
        })
    }

    fn outside_readers(&self, project: &JsValue) -> BoxFut<'_, Result<(PendingFiles, Fingerprinter), String>> {
        let root = project_root(project);
        Box::pin(async move {
            let root = root?;
            // 내 폴더 방식은 폴더 자리부터 본다(링크로 바뀌면 루트와 작업 트리가 같은 너머로 풀려 같은 폴더 확인을 지난다). 만든 읽기도 부를 때마다 `repo_opener`가 다시 본다
            self.boot.local_folder_unchanged()?;
            check_same_folder(&root, self.boot.work_tree()).await?;
            let open = self.boot.repo_opener();
            Ok((changes_outside_tools_reader(open.clone()), staged_fingerprint_reader(open)))
        })
    }
}

impl EngineApp {
    /// 이 엔진이 만든 살아 있는 세션이 주는 값들. 세션이 없거나 이 프로세스가 만든 것이 아니면 `Err`다
    pub async fn terminal_verification_deps(self: &Arc<Self>, session_id: &str) -> Result<EngineVerificationDeps, VerificationError> {
        let host = self.terminal_run_host(session_id).await.map_err(VerificationError::failed)?;
        let boot = host.boot().clone();
        Ok(EngineVerificationDeps { app: self.clone(), id: session_id.to_owned(), boot, host })
    }

    /// `terminalVerification(session, run)`: 이 엔진이 만든 살아 있는 세션의 열린 실행에 변경 전 기준을 만든다. 실행마다 한 번이다.
    /// 실행이 이 세션의 걸린 실행이 아니면(닫혔거나 다른 세션의 것) 만들지 않고 `Err`다
    pub async fn terminal_verification(self: &Arc<Self>, session_id: &str, run: &Arc<ActiveRun>) -> Result<Arc<Verification>, VerificationError> {
        let deps = self.terminal_verification_deps(session_id).await?;
        match deps.boot.run_slot().current() {
            Some(current) if Arc::ptr_eq(&current, run) => {}
            _ => return Err(VerificationError::failed("이 세션에 걸린 실행이 아니라 변경 전 기준을 만들지 않았습니다")),
        }
        terminal_verification(&deps, run).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jangseung_guard::js_json::parse_native;

    #[test]
    fn blob_at의_답은_없음만_none이고_읽지_못함은_오류다() {
        // 없음
        assert_eq!(requirements_from_answer(r#"{"ok":true,"value":{"kind":"missing"},"cache":{}}"#), Ok(None));
        // 일반 파일(base64): "한글\n"
        let encoded = base64::engine::general_purpose::STANDARD.encode("한글\n".as_bytes());
        assert_eq!(requirements_from_answer(&format!(r#"{{"ok":true,"value":{{"kind":"file","content":"{encoded}","executable":false}}}}"#)), Ok(Some("한글\n".to_owned())));
        // 읽지 못함·일반 파일이 아님·모르는 모양은 "없음"으로 접지 않는다
        for bad in [
            r#"{"ok":false,"kind":"checkpoint","message":"fatal: bad object"}"#,
            r#"{"ok":false,"kind":"io","message":"x"}"#,
            r#"{"ok":true,"value":{"kind":"unsupported","mode":"120000"}}"#,
            r#"{"ok":true,"value":{"kind":"file"}}"#,
            r#"{"ok":true,"value":{"kind":"file","content":"@@@"}}"#,
            r#"{"ok":true,"value":{"kind":"새것"}}"#,
            r#"{"ok":true}"#,
            r#"{"ok":"true","value":{"kind":"missing"}}"#,
            "이건 JSON이 아니다",
            "",
        ] {
            assert!(requirements_from_answer(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 체크포인트_sha는_16진수만_받는다() {
        for good in ["abcd", "0123456789abcdef0123456789abcdef01234567", "ABCDEF12"] {
            assert!(is_hex_sha(good), "{good}");
        }
        for bad in ["", "abc", "-abcd", "--output=x", "abcg", "ab cd", "HEAD", &"a".repeat(65), "abc\n"] {
            assert!(!is_hex_sha(bad), "{bad:?}");
        }
    }

    #[test]
    fn 마지막_체크포인트는_스냅샷의_첫_항목이고_모르는_모양은_오류다() {
        let ok = |text: &str| last_checkpoint_sha(&parse_native(text).unwrap());
        assert_eq!(ok(r#"{"checkpoints":[]}"#), Ok(None));
        assert_eq!(ok(r#"{"checkpoints":[{"sha":"abc123"},{"sha":"def456"}]}"#), Ok(Some("abc123".to_owned())));
        for bad in [r#"{}"#, r#"{"checkpoints":null}"#, r#"{"checkpoints":"ab"}"#, r#"{"checkpoints":[{}]}"#, r#"{"checkpoints":[{"sha":3}]}"#, r#"{"checkpoints":[1]}"#] {
            assert!(ok(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn 프로젝트_루트와_작업_복사본이_같은_폴더일_때만_통과한다() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let (a_text, b_text) = (a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned());
        assert_eq!(check_same_folder(&a_text, &a_text).await, Ok(()));
        // 링크로 같은 곳을 가리키면 같다(실제 위치로 견준다)
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&a, &alias).unwrap();
        assert_eq!(check_same_folder(&alias.to_string_lossy(), &a_text).await, Ok(()));
        // 다른 폴더, 없는 폴더는 거절
        assert!(check_same_folder(&a_text, &b_text).await.is_err());
        assert!(check_same_folder(&a_text, &dir.path().join("none").to_string_lossy()).await.is_err());
        assert!(check_same_folder("", &a_text).await.is_err());
    }

    #[test]
    fn 켜기_실패는_502일_때만_표시를_갖고_404_409는_갖지_않는다() {
        let failed = |status, message: &str, platform| VerificationError::from_boot(BootRunError::Failed { status, message: message.to_owned(), platform });
        let boot = failed(502, "샌드박스를 켜지 못했습니다: 도커", true);
        assert_eq!(boot.boot, Some(BootFailure { platform: true, reason: "도커".to_owned() }));
        assert!(boot.platform() && !boot.aborted);
        let code = failed(502, "샌드박스를 켜지 못했습니다: npm", false);
        assert_eq!(code.boot, Some(BootFailure { platform: false, reason: "npm".to_owned() }));
        assert!(!code.platform());
        for (status, text) in [(404, "세션을 찾을 수 없습니다"), (409, "중지된 세션입니다")] {
            assert_eq!(failed(status, text, false).boot, None, "{status}");
        }
        assert_eq!(VerificationError::from_boot(BootRunError::Unsupported("거름".to_owned())), VerificationError::failed("거름"));
    }
}
