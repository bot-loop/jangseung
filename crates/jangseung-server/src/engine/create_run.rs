//! 세션 만들기의 성공 길(`POST /api/sessions`, ⑤d-4c, ADR-263, #1541). `create.rs`가 거절 갈래를 모두 지난 **좁은 대상**만 여기로 온다:
//! 작업 복사본 방식 + 기본 계정(계정을 고르지 않음) + `claude-code` + 데모 아님, 라우트는 늘 지연 기동(`boot: 'on-demand'`)이라 상태는 `idle`로 시작하고 샌드박스는 켜지 않는다.
//!
//! 내 폴더 방식(`Kind::Local`, ADR-351)도 같은 단계로 만든다. Node(`createSession`·`startSession`)와 다른 자리는 다섯이다.
//! 1. 복구 뒤에 사용자 폴더를 점유하고(`claimFolder`, 409) 만들기가 끝날 때까지 쥔다(성공이면 등록한 세션이 폴더를 막고, 실패·패닉·끊김이면 놓아 풀린다).
//! 2. 작업 복사본을 만들지 않는다: 작업 폴더는 사용자 폴더(`project.root`), 체크포인트 저장소는 세션 폴더의 `.git`(`workdir::prepare_in_made_home`의 `Workspace::Local`).
//! 3. 스냅샷에 `workspace: "local"`과 `stateDir`(세션 폴더)를 싣고, 저장 파일은 세션 폴더의 `.git/b-studio/`에 쓴다.
//! 4. 폴더 신뢰를 적지 않는다(Node: `workspace !== 'local'`일 때만). 되돌릴 때 거둘 것도 없다.
//! 5. 세션 폴더를 되돌릴 때(`run_create`의 `remove_home`) 사용자 폴더를 함께 넘겨, 사용자 폴더가 세션 폴더이거나 그 안이면 지우지 않는다(`check_home`).
//! **사용자 폴더를 지우거나 되돌리는 단계는 없다**: 이 모듈이 지우는 것은 세션 폴더(이 호출이 배타적으로 만든 것)와 샌드박스 작업 폴더(`b-studio-<6자>`)뿐이다.
//!
//! 순서와 되돌리기는 `jangseung_session::create::run_create`가 정한다(Node의 `sessions.ts` `runCreate`도 같은 함수에 맡긴다). 이 모듈은 단계마다 부수 효과를 잇는 클로저다.
//! 단계 이름과 순서는 `CREATE_STEPS`다. 단계 표(Node가 하는 일 ↔ 이 모듈이 부르는 함수 ↔ 부작용 ↔ 되돌리기)는 ADR-263에 있다.
//!
//! **원칙: 부작용(폴더·컨테이너 값·설정 파일·저장 파일)을 낸 뒤 501로 답하지 않는다.** 그래서
//! 1. `plan`이 폴더를 만들기 전에 모든 "모름"을 거른다: 요청에서 정해지는 입력과, **원본 프로젝트로 미리 돌려 보는** 읽기 단계(서비스 선택·스냅샷 조립)다.
//!    작업 복사본에서 다시 읽은 값이 원본과 달라 뒤 단계에서 "모름"이 나오는 길은 남는다(드물다).
//! 2. 그래도 만든 뒤에 "모름"이 나오면 Node가 실패했을 때와 **같은 되돌리기**(`run_create`가 끝낸 단계를 거꾸로: 샌드박스 값 → 표·등록 → 폴신뢰 → 세션 폴더)를 다 한 뒤 501이다.
//!    되돌리지 못한 것이 있으면 서버 로그에 남기고 응답 글이 그 사실을 밝힌다.
//!
//! 요청이 끊겨 핸들러가 버려져도 만들기는 끝까지 돈다(`tokio::spawn`한 작업에서 돌리고 결과만 기다린다, Node도 요청이 끊겨도 끝까지 돈다).
//! 반쯤 만든 폴더·표 항목이 남지 않는다: 실패하면 되돌리고, 성공하면 완전한 세션이다.
//!
//! 막는 쪽/여는 쪽: 이 모듈은 대부분 **여는 쪽**(만들기를 허용한다)이다. 모르는 입력은 만들지 않는다(501). 지우는 코드(되돌리기)는 모두 부르는 모듈이 확인한다
//! (`remove_session_home`·`destroy_created`·`forget_folder_trust`: 이 호출이 만든 것만, 링크는 링크만).
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::response::Response;
use jangseung_guard::js_json::JsValue;
use jangseung_guard::node_path;
use jangseung_io::lifecycle_io::DestroyOutcome;
use jangseung_io::spec_load::load_project;
use jangseung_session::create::{run_create, CreateInput};
use jangseung_session::status::{SessionState, SessionStatus};
use jangseung_session::store::{session_file, write_file_atomic, TempName};
use jangseung_session::SessionRecord;

use super::boot_run::{LiveBoot, PersistBase};
use super::backend_ready::{assert_backend_ready, PreflightRequest, DEFAULT_PREFLIGHT_TIMEOUT};
use super::cleanup::iso_now;
use super::create::{bad, resolve_terminal, unknown, Check, TerminalMode};
use super::first_request::Routed;
use super::create_reads::{
    describe_repository, initial_git_memory, new_preview_token, new_session_model, new_session_snapshot, persisted_session_bytes_with, resolve_service_selection, token_limit, GitMemory, ModelDefaults,
    PersistedInput, ReadFailure, RepoPlace, ServiceSelection, SnapshotInput,
};
use super::json_out;
use super::projects::FoundProject;
use super::sandbox_boot::contract_declaring_services;
use super::sandbox_create::{create_sandbox, destroy_created, CreatedSandbox, SandboxConfig, PROVIDER_NAME};
use super::serve::{experimental_enabled, json_body, locked, not_implemented, error_json, EngineApp, Shared, State};
use super::table::Entry;
use super::trust_write::{forget_folder_trust, record_folder_trust, terminal_gate, Account, Options, RecordRequest, Undo};
use super::workdir::{self, claim_local_folder, git_author, prepare_in_made_home, session_dir, FolderClaim, Prepared, WorkdirFailure, WorkdirRequest, Workspace};
use crate::auth;

/// 세션의 작업 방식(`workspace`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// 작업 복사본 방식(`copy`)
    Copy,
    /// 내 폴더 방식(`local`): 사용자의 프로젝트 폴더에서 바로 일한다
    Local,
}

/// 만들 수 있다고 확인한 요청(`plan`의 결과). 이 값을 가진 요청만 `execute`로 간다
pub(super) struct Plan {
    project_id: String,
    /// 찾은 프로젝트(원본 폴더와 그 `load_project` 값)
    source: FoundProject,
    /// 서버 모드(`JANGSEUNG_MODE`)
    mode: &'static str,
    model: ModelDefaults,
    token_limit: Option<f64>,
    /// 첫 요청과 함께 만드는 요청이면 그 값(만든 뒤 터미널을 열며 첫 요청을 넘긴다, T9). 일반 만들기는 `None`
    routed: Option<Routed>,
    /// 내 폴더 방식이면 사용자 폴더(`source.root`, `load_project`의 `root` 글자 그대로). 점유·작업 폴더·스냅샷의 `workDir`가 모두 이 글자다
    local_root: Option<String>,
}

fn from_read(reason_for_log: &str, failure: ReadFailure) -> Response {
    match failure {
        ReadFailure::Unknown(reason) => {
            eprintln!("[b-studio 앞단] {reason_for_log}: {reason}");
            unknown("이 엔진이 Node와 같은 세션을 만들 수 있다고 확신하지 못해 아무것도 만들지 않았습니다(서버 로그에 까닭)")
        }
        ReadFailure::Failed { status, message } => bad(status, &message),
    }
}

fn refuse(reason: &str) -> Response {
    eprintln!("[b-studio 앞단] 세션 만들기를 501로 답합니다: {reason}");
    unknown("이 엔진이 Node와 같은 세션을 만들 수 있다고 확신하지 못해 아무것도 만들지 않았습니다(서버 로그에 까닭)")
}

pub(super) fn non_empty_list(project: &JsValue, key: &str) -> Result<bool, ()> {
    match project.prop(key) {
        None | Some(JsValue::Null) => Ok(false),
        Some(JsValue::Arr(items)) => Ok(!items.is_empty()),
        Some(_) => Err(()),
    }
}

pub(super) fn declares_evaluation_assets(project: &JsValue) -> Result<bool, ()> {
    match project.prop("spec").and_then(|spec| spec.prop("workflow")).and_then(|workflow| workflow.prop("evaluationAssets")) {
        None | Some(JsValue::Null) => Ok(false),
        Some(JsValue::Arr(items)) => Ok(!items.is_empty()),
        Some(_) => Err(()),
    }
}

/// 좁은 대상의 요청을 **아무것도 만들기 전에** 끝까지 확인한다(읽기만 한다). 모르는 것이 하나라도 있으면 501이다.
/// Node에서는 `newSessionModel`이 라우트에서(백엔드를 정한 뒤) 돌지만 오류를 삼켜 거절하는 일이 없어서, 이 엔진이 모르는 경우(501)는 다른 거절 갈래가 모두 지난 뒤에 둔다
pub(super) async fn plan(app: &EngineApp, project_id: &str, mode: &'static str, requested_model: Option<&str>, source: FoundProject, routed: Option<Routed>, kind: Kind) -> Check<Plan> {
    let env = app.env();
    // 내 폴더 방식의 사용자 폴더(Node의 `source.root`). 글자가 아니거나 절대 경로가 아니면(Node는 작업 폴더 기준으로 읽는다) 아무것도 만들기 전에 닫는다. 첫 요청과 함께 만들기는 오지 않는다
    let local_root = match kind {
        Kind::Copy => None,
        Kind::Local => {
            if routed.is_some() {
                return Err(refuse("첫 요청과 함께 만드는 내 폴더 방식은 옮기지 않았습니다"));
            }
            match source.project.prop("root") {
                Some(JsValue::Str(root)) if std::path::Path::new(root).is_absolute() && !root.contains('\0') => Some(root.clone()),
                _ => return Err(refuse("내 폴더 방식의 사용자 폴더(project.root)를 절대 경로로 읽지 못했습니다")),
            }
        }
    };
    let model = new_session_model(env, project_id, "claude-code", requested_model).await.map_err(|failure| from_read("모델 기본값을 읽지 못했습니다", failure))?;
    let limit = token_limit(env).map_err(|failure| from_read("토큰 한도를 읽지 못했습니다", failure))?;
    // 미리보기 관문(`ensurePreviewGateway`)은 포트를 여는 일이라 옮기지 않았다: 만들기 끝 단계(`start_gateway`)에서 켜므로, 그 전에 거른다
    if env.get("JANGSEUNG_PREVIEW_DOMAIN").map(auth::js_trim).is_some_and(|domain| !domain.is_empty()) {
        return Err(refuse("미리보기 관문(JANGSEUNG_PREVIEW_DOMAIN)을 켜는 일은 옮기지 않았습니다"));
    }
    if let Err(reason) = app.sandbox_config() {
        return Err(refuse(&format!("샌드박스 설정을 Node와 같게 읽지 못했습니다: {reason}")));
    }
    // 시크릿(`resolveSecrets`)과 평가 자산의 내용(`evaluationAssetContents`)을 읽는 TS는 옮기지 않았다(ADR-260)
    match (non_empty_list(&source.project, "secrets"), declares_evaluation_assets(&source.project)) {
        (Ok(false), Ok(false)) => {}
        (Ok(_), Ok(_)) => return Err(refuse("프로젝트가 시크릿이나 평가 자산을 선언해 이 엔진이 읽지 않는 값이 필요합니다")),
        _ => return Err(refuse("프로젝트의 시크릿·평가 자산 선언을 읽지 못했습니다")),
    }
    // 계약(contract)을 선언한 서비스: 계약 기준을 잡는 길(`captureBaselines`)이 이 엔진에 없다(사용자 결정 F1, #1300). 만들기 전에 거른다(모양을 모르면 닫는다)
    match contract_declaring_services(&source.project) {
        Ok(names) if names.is_empty() => {}
        Ok(names) => return Err(refuse(&format!("프로젝트가 계약(contract)을 선언한 서비스({})를 두어 이 엔진이 읽지 않는 계약 기준이 필요합니다", names.join(", ")))),
        Err(()) => return Err(refuse("프로젝트의 계약(contract) 선언을 읽지 못했습니다")),
    }
    if app.sessions_dir().to_str().is_none() {
        return Err(refuse("세션 저장 폴더가 UTF-8이 아닙니다"));
    }
    // 읽기 단계를 원본 프로젝트로 미리 돌려 "모름"을 만들기 전에 거른다. 어느 쪽이든(모름·거절) 만들기 전이라 501이다
    let selection = resolve_service_selection(env, &source.project, project_id).await.map_err(|failure| from_read("서비스 선택을 읽지 못했습니다", failure))?;
    let placeholder = serde_json::json!({});
    let sessions_root = app.sessions_dir().to_string_lossy().into_owned();
    let snapshot = SnapshotInput {
        id: "00000000",
        project_id,
        project: &source.project,
        work_dir: local_root.as_deref().unwrap_or(&source.dir),
        // 내 폴더 방식의 세션 폴더는 세션 저장소 아래다(글자 검사만 미리 한다)
        state_dir: local_root.as_ref().map(|_| sessions_root.as_str()),
        mode,
        backend: "claude-code",
        model: &model,
        token_limit: limit,
        owner: "local",
        off_services: &selection.off_services,
        first_checkpoint: &placeholder,
        repository: None,
    };
    new_session_snapshot(env, &snapshot).map_err(|failure| from_read("세션 스냅샷을 조립하지 못했습니다", failure))?;
    Ok(Plan { project_id: project_id.to_owned(), source, mode, model, token_limit: limit, routed, local_root })
}

/// 만들기를 돌린다. 복구(`recoverSessions`, 이전 프로세스가 남긴 샌드박스 치우기)를 하고, 끝까지 도는 작업을 따로 띄워 그 결과를 기다린다
pub(super) async fn execute(app: &Arc<EngineApp>, plan: Plan, user: &str) -> Response {
    // Node는 `findProject` 뒤에 `recoverSessions()`를 한다. 치울 것을 못 치우는 폴더면 표를 만들지 못해 만들지 않는다(501)
    let state = app.state().await;
    let shared = match &*state {
        State::Ready(shared) => shared.clone(),
        State::Refused(reason) => return not_implemented(reason),
    };
    let run = Arc::new(Run::new(app.clone(), shared, plan, user.to_owned()));
    // 핸들러가 버려져도(요청이 끊겨도) 만들기는 끝까지 돌아 되돌리거나 완성한다
    let task = tokio::spawn({
        let run = run.clone();
        async move { run.go().await }
    });
    match task.await {
        Ok(response) => response,
        Err(error) => {
            eprintln!("[b-studio] 세션 만들기 작업이 비정상으로 끝났습니다: {error}");
            not_implemented("세션을 만드는 중 내부 오류가 나 어디까지 만들었는지 확신할 수 없습니다(서버 로그). 이 엔진은 응답을 꾸미지 않습니다")
        }
    }
}

// ───────────────────────── 단계 ─────────────────────────

/// 안쪽 일이 패닉하면 `Err(())`로 끝나는 껍데기(패닉한 일은 다시 깨우지 않고 버린다). 켜기 작업(`boot_run`)도 같은 껍데기를 쓴다
pub(super) struct CatchPanic<F> {
    inner: std::pin::Pin<Box<F>>,
}

impl<F> CatchPanic<F> {
    pub(super) fn new(inner: F) -> Self {
        CatchPanic { inner: Box::pin(inner) }
    }
}

impl<F: std::future::Future> std::future::Future for CatchPanic<F> {
    type Output = Result<F::Output, ()>;

    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Self::Output> {
        let inner = self.inner.as_mut();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inner.poll(cx))) {
            Ok(std::task::Poll::Ready(value)) => std::task::Poll::Ready(Ok(value)),
            Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
            Err(_) => std::task::Poll::Ready(Err(())),
        }
    }
}

/// 단계가 실패한 까닭. `run_create`는 글만 돌려주므로 응답에 쓸 상태는 여기에 둔다
#[derive(Debug, Clone)]
enum Fail {
    /// Node와 같게 한다고 확신할 수 없다(501)
    Unknown(String),
    /// Node가 이 상태와 글로 거절한다
    Failed { status: u16, message: String },
}

#[derive(Default)]
struct Slots {
    failure: Option<Fail>,
    prepared: Option<Prepared>,
    /// 작업 복사본에서 읽은 프로젝트(`load_project`)
    project: Option<JsValue>,
    repository: Option<Option<JsValue>>,
    selection: Option<ServiceSelection>,
    sandbox: Option<CreatedSandbox>,
    /// 등록한 상태 핸들(켜기가 같은 핸들을 쥔다, ADR-265)
    state: Option<Arc<SessionState>>,
    snapshot: Option<JsValue>,
    preview_token: String,
    in_table: bool,
    in_registry: bool,
    trust_attempted: bool,
    /// 폴더 신뢰를 적는 일이 끝을 알리지 못하고 중단됐다: 무엇을 적었는지 몰라 거둘 목록이 없다
    trust_interrupted: bool,
    trust_undo: Vec<Undo>,
    git: Option<Option<GitMemory>>,
}

struct Run {
    app: Arc<EngineApp>,
    shared: Shared,
    plan: Plan,
    owner: String,
    slots: Mutex<Slots>,
    /// 세션 저장 폴더(`sessionsRoot()`)
    root: String,
    /// 만들기 전에 읽는 설정. `go`가 채운다(읽지 못하면 만들지 않는다)
    config: Mutex<Option<SandboxConfig>>,
    id: Mutex<String>,
}

fn set_failure(slots: &mut Slots, fail: Fail) -> String {
    let message = match &fail {
        Fail::Unknown(reason) => reason.clone(),
        Fail::Failed { message, .. } => message.clone(),
    };
    // 첫 실패가 응답이다(되돌리다 난 일이 원래 오류를 가리지 않는다)
    slots.failure.get_or_insert(fail);
    message
}

impl Run {
    fn new(app: Arc<EngineApp>, shared: Shared, plan: Plan, owner: String) -> Self {
        let root = app.sessions_dir().to_string_lossy().into_owned();
        Run { app, shared, plan, owner, slots: Mutex::new(Slots::default()), root, config: Mutex::new(None), id: Mutex::new(String::new()) }
    }

    fn slots(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn id(&self) -> String {
        self.id.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn fail(&self, fail: Fail) -> String {
        set_failure(&mut self.slots(), fail)
    }

    fn unknown_fail(&self, reason: impl Into<String>) -> String {
        self.fail(Fail::Unknown(reason.into()))
    }

    fn from_workdir(&self, failure: WorkdirFailure) -> String {
        match failure {
            WorkdirFailure::Unknown { reason, .. } => self.unknown_fail(reason),
            WorkdirFailure::Failed { status, message, .. } => self.fail(Fail::Failed { status, message }),
        }
    }

    fn from_read(&self, failure: ReadFailure) -> String {
        match failure {
            ReadFailure::Unknown(reason) => self.unknown_fail(reason),
            ReadFailure::Failed { status, message } => self.fail(Fail::Failed { status, message }),
        }
    }

    fn config(&self) -> SandboxConfig {
        self.config.lock().unwrap_or_else(PoisonError::into_inner).clone().expect("만들기 전에 설정을 읽었다")
    }

    /// 모든 단계를 돌고 응답을 만든다
    async fn go(&self) -> Response {
        // 설정을 읽는다: 읽지 못하면 아무것도 만들지 않는다(`plan`이 이미 한 번 확인했다)
        match self.app.sandbox_config() {
            Ok(config) => *self.config.lock().unwrap_or_else(PoisonError::into_inner) = Some(config),
            Err(reason) => return refuse(&reason),
        }
        let id = match self.app.next_session_id() {
            Ok(id) => id,
            Err(reason) => return refuse(&reason),
        };
        *self.id.lock().unwrap_or_else(PoisonError::into_inner) = id.clone();
        let Some(home) = session_dir(&self.root, &self.plan.project_id, &id) else { return refuse("세션 폴더의 자리를 정하지 못했습니다") };
        // 내 폴더 방식: 복구 뒤(`execute`), 만들기 전에 사용자 폴더를 점유한다(Node: `recoverSessions()` 뒤 `claimFolder(source.root)`). 같은 폴더를 쓰는 살아 있는 세션이나 다른 점유가 있으면 409.
        // 점유는 `run_create`가 끝날 때까지 쥐고 이 함수를 나가며 놓는다(Node의 `finally { release() }`): 성공했으면 그때는 등록한 세션(`local: true`)이 폴더를 막는다
        let claim: Option<FolderClaim<'_>> = match &self.plan.local_root {
            None => None,
            Some(root) => match claim_local_folder(self.app.registry(), root) {
                Ok(claim) => Some(claim),
                Err(WorkdirFailure::Failed { status, message, .. }) => return error_json(status, &message),
                Err(WorkdirFailure::Unknown { reason, .. }) => return refuse(&reason),
            },
        };
        let claim = claim.as_ref();
        let input = CreateInput { root: &self.root, home: &home, session_id: &id, user_dir: self.plan.local_root.as_deref() };
        let outcome = run_create(&input, |name| async move { self.step(name, claim).await }).await;
        match outcome {
            Ok(()) => {
                let snapshot = self.slots().snapshot.clone();
                match (snapshot, &self.plan.routed) {
                    // 첫 요청과 함께 만들었으면 터미널을 열며 첫 요청을 넘기고 시작을 기다려 답한다(만들기와 같은 작업 안: 요청이 끊겨도 끝까지 간다)
                    (Some(snapshot), Some(routed)) => super::first_request::finish(&self.app, &self.shared, &id, routed, snapshot).await,
                    (Some(snapshot), None) => json_body(201, json_out::stringify(&snapshot)),
                    (None, _) => not_implemented("세션을 만들었으나 스냅샷을 읽지 못했습니다"),
                }
            }
            Err(failure) => {
                let undone = failure.undo_errors.is_empty();
                if !undone {
                    eprintln!("[b-studio] 세션 {id}를 만들다 실패해 치우는 중에도 실패한 것이 있습니다: {:?}", failure.undo_errors);
                }
                let fail = self.slots().failure.clone();
                match fail {
                    Some(Fail::Failed { status, message }) => error_json(status, &message),
                    Some(Fail::Unknown(reason)) => {
                        eprintln!("[b-studio] 세션 {id}를 만들다 Node와 같게 할 수 있다고 확신하지 못해 만든 것을 되돌리고 501로 답합니다({}): {reason}", failure.step);
                        let tail = if undone { "만든 것은 모두 되돌렸습니다" } else { "만든 것을 모두 되돌리지는 못했습니다(서버 로그)" };
                        not_implemented(&format!("이 엔진이 Node와 같은 세션을 만들 수 있다고 확신하지 못해 만들다 멈췄습니다. {tail}(서버 로그에 까닭)"))
                    }
                    // 세션 폴더 만들기(코어가 직접 한다)는 Node도 500이다
                    None => error_json(500, &failure.message),
                }
            }
        }
    }

    /// 단계 하나. 단계가 패닉하면 실패(모름)로 바꾼다: 패닉이 `run_create`를 뚫고 나가면 거꾸로 되돌리기가 돌지 않아 만든 것(세션 폴더·샌드박스 작업 폴더·표·폴더 신뢰)이 모두 남는다.
    /// 되돌리는 단계의 패닉도 실패로 바꿔 나머지 되돌리기가 계속되게 한다. 잠금은 망가진 채로도 읽는다(`PoisonError::into_inner`)
    async fn step(&self, name: &'static str, claim: Option<&FolderClaim<'_>>) -> Result<(), String> {
        match (CatchPanic { inner: Box::pin(self.step_inner(name, claim)) }).await {
            Ok(result) => result,
            Err(()) => {
                eprintln!("[b-studio] 세션 만들기의 {name} 단계가 비정상으로 끝났습니다(패닉)");
                Err(self.unknown_fail(format!("{name} 단계가 비정상으로 끝났습니다")))
            }
        }
    }

    async fn step_inner(&self, name: &'static str, claim: Option<&FolderClaim<'_>>) -> Result<(), String> {
        if self.app.step_panic() == Some(name) {
            panic!("시험이 시킨 패닉: {name}");
        }
        match name {
            "validate_start" => self.validate_start(claim),
            "prepare_workdir" => self.prepare_workdir(claim).await,
            "load_project" => self.load_project().await,
            "check_backend_ready" => self.check_backend_ready().await,
            "describe_repository" => self.describe_repository().await,
            "select_services" => self.select_services().await,
            "prepare_evaluation_assets" => self.prepare_evaluation_assets(),
            "create_sandbox" => self.create_sandbox().await,
            "register_session" => self.register_session().await,
            "remember_git" => self.remember_git().await,
            "start_gateway" => Ok(()),
            "begin_boot" => self.begin_boot().await,
            "destroy_sandbox" => self.destroy_sandbox().await,
            "unregister_session" => self.unregister_session().await,
            other => Err(self.unknown_fail(format!("알 수 없는 만들기 단계입니다: {other}"))),
        }
    }

    /// 작업 폴더 준비의 입력. 내 폴더 방식은 점유를 쥔 채로만 만든다(점유가 없으면 `Workspace::Local`을 만들 수 없다: 그때는 모른다)
    fn workdir_request<'a>(&'a self, id: &'a str, git_bin: &'a str, claim: Option<&'a FolderClaim<'a>>) -> Result<WorkdirRequest<'a>, String> {
        let process_env = self.app.process_env();
        let value = |key: &str| jangseung_guard::env_name::lookup_env_pairs(&process_env, key).map(str::to_owned);
        let author = git_author(value("JANGSEUNG_GIT_AUTHOR_NAME").as_deref(), value("JANGSEUNG_GIT_AUTHOR_EMAIL").as_deref());
        let monorepo = self.plan.source.project.prop("spec").and_then(|spec| spec.prop("repository")).and_then(|repository| repository.prop("monorepo")).is_some_and(|value| matches!(value, JsValue::Bool(true)));
        let (source_root, workspace) = match (&self.plan.local_root, claim) {
            (None, _) => (self.plan.source.dir.as_str(), Workspace::Copy),
            (Some(root), Some(claim)) => (root.as_str(), Workspace::Local(claim)),
            (Some(_), None) => return Err(self.unknown_fail("내 폴더 방식인데 폴더 점유가 없습니다")),
        };
        Ok(WorkdirRequest { sessions_root: &self.root, project_id: &self.plan.project_id, session_id: id, source_root, workspace, allow_subfolder: monorepo, git_bin, author })
    }

    /// 내 폴더 방식의 체크포인트 저장소(`<세션 폴더>/.git`). 작업 복사본 방식은 없다(작업 폴더의 `.git`)
    fn checkpoint_git_dir(&self) -> Option<String> {
        self.slots().prepared.as_ref().and_then(|prepared| prepared.state_dir.as_ref()).map(|state_dir| jangseung_guard::node_path::join(&[state_dir, ".git"]))
    }

    // validate_start: 아무것도 만들기 전에 거절할 것을 본다(표의 같은 id, 작업 복사본 입력)
    fn validate_start(&self, claim: Option<&FolderClaim<'_>>) -> Result<(), String> {
        let id = self.id();
        workdir::ensure_id_free(&locked(&self.shared), &id).map_err(|failure| self.from_workdir(failure))?;
        let git_bin = self.app.git_bin().to_owned();
        workdir::precheck(&self.workdir_request(&id, &git_bin, claim)?).map_err(|failure| self.from_workdir(failure))?;
        Ok(())
    }

    // prepare_workdir: 작업 복사본(복제 또는 복사 + 체크포인트). 세션 폴더는 `run_create`가 이미 만들었다
    async fn prepare_workdir(&self, claim: Option<&FolderClaim<'_>>) -> Result<(), String> {
        let id = self.id();
        let git_bin = self.app.git_bin().to_owned();
        let request = self.workdir_request(&id, &git_bin, claim)?;
        let prepared = prepare_in_made_home(&request).await.map_err(|failure| self.from_workdir(failure))?;
        // 내 폴더 방식: 만들 때 잰 사용자 폴더의 실제 경로를 세션 폴더의 저장소 안에 남긴다(#1903). 이어서 작업할 때 다시 재지 않고 이 값을 쓴다.
        // 못 쟀으면 쓰지 않는다(Node와 같다: 읽는 쪽이 기준 없음으로 거절한다). 쓰지 못하면 만들기를 닫는다(세션 폴더는 만들기 되돌리기가 지운다)
        let local = prepared.state_dir.clone().map(|state_dir| (state_dir, prepared.work_dir.clone()));
        // 실패해도 되돌리기가 세션 폴더를 찾도록 먼저 쥔다
        self.slots().prepared = Some(prepared);
        if let Some((state_dir, work_dir)) = local {
            if let Some(real) = super::local_folder_pin::measure_real_folder(Path::new(&work_dir)) {
                let written = {
                    let state_dir = PathBuf::from(state_dir);
                    tokio::task::spawn_blocking(move || super::local_folder_pin::write_pinned_folder(&state_dir, &real)).await
                };
                match written {
                    Ok(Ok(())) => {}
                    Ok(Err(reason)) => {
                        eprintln!("[b-studio] 세션 {id}의 내 폴더 기억 파일을 쓰지 못했습니다: {reason}");
                        return Err(self.fail(Fail::Failed { status: 500, message: "내 폴더의 실제 경로를 세션 폴더에 남기지 못해 세션을 만들지 않았습니다".to_owned() }));
                    }
                    Err(error) => return Err(self.unknown_fail(format!("내 폴더 기억 파일을 쓰는 작업이 중단됐습니다: {error}"))),
                }
            }
        }
        Ok(())
    }

    // load_project: 작업 복사본의 프로젝트를 다시 읽는다
    async fn load_project(&self) -> Result<(), String> {
        let root = self.slots().prepared.as_ref().map(|prepared| prepared.project_root.clone()).unwrap_or_default();
        match load_project(&root).await {
            Ok(project) => {
                self.slots().project = Some(project);
                Ok(())
            }
            // 오류의 종류(SpecError 등)에 따라 Node의 상태가 달라진다: 모른다
            Err(failure) => Err(self.unknown_fail(format!("작업 복사본의 프로젝트를 읽지 못했습니다: {}", failure.message))),
        }
    }

    fn project(&self) -> JsValue {
        self.slots().project.clone().unwrap_or(JsValue::Null)
    }

    // check_backend_ready: `claude auth status`(빈 임시 폴더에서, 작업 복사본의 프로젝트 폴더는 실행 파일을 고르지 않는 곳으로만, #1845). 로그인이 안 됐으면 409
    async fn check_backend_ready(&self) -> Result<(), String> {
        let project_root = self.project().prop("root").and_then(JsValue::as_str).map(str::to_owned).unwrap_or_default();
        let request = PreflightRequest { command: "claude".to_owned(), command_args: Vec::new(), project_root, temp_root: std::env::temp_dir(), env: self.app.process_env(), timeout: DEFAULT_PREFLIGHT_TIMEOUT };
        assert_backend_ready("claude-code", &request).await.map_err(|failure| self.from_read(failure))
    }

    // describe_repository: 저장소 설명(원격 주소·기준 브랜치·PR 가능 여부)
    async fn describe_repository(&self) -> Result<(), String> {
        let (root, dirty) = {
            let slots = self.slots();
            let prepared = slots.prepared.as_ref();
            (prepared.map(|prepared| prepared.work_dir.clone()).unwrap_or_default(), prepared.map_or(0, |prepared| prepared.source_dirty_files))
        };
        let place = RepoPlace { root, git_bin: self.app.git_bin().to_owned(), git_dir: self.checkpoint_git_dir() };
        let repository = describe_repository(self.app.env(), &place, dirty).await.map_err(|failure| self.from_read(failure))?;
        self.slots().repository = Some(repository);
        Ok(())
    }

    // select_services: 띄울 서비스(기본 선택, 저장된 선택이 있어 Node가 파일을 다시 쓰는 갈래는 모른다)
    async fn select_services(&self) -> Result<(), String> {
        let selection = resolve_service_selection(self.app.env(), &self.project(), &self.plan.project_id).await.map_err(|failure| self.from_read(failure))?;
        self.slots().selection = Some(selection);
        Ok(())
    }

    // prepare_evaluation_assets: 제공자 확인(틀린 설정이면 Node가 던진다)과 평가 자산 내용. 평가 자산·계약을 선언한 프로젝트는 `plan`이 거른다(여기서 다시 본다)
    fn prepare_evaluation_assets(&self) -> Result<(), String> {
        if let Some(message) = self.config().provider_error() {
            return Err(self.fail(Fail::Failed { status: 500, message: message.to_owned() }));
        }
        match declares_evaluation_assets(&self.project()) {
            Ok(false) => {}
            _ => return Err(self.unknown_fail("작업 복사본의 프로젝트가 평가 자산을 선언해 이 엔진이 읽지 않는 값이 필요합니다")),
        }
        // 계약 선언도 작업 복사본에서 다시 읽은 값으로 한 번 더 본다(`plan`은 원본을 봤다)
        match contract_declaring_services(&self.project()) {
            Ok(names) if names.is_empty() => Ok(()),
            _ => Err(self.unknown_fail("작업 복사본의 프로젝트가 계약(contract)을 선언해 이 엔진이 읽지 않는 계약 기준이 필요합니다")),
        }
    }

    // create_sandbox: 작업 폴더·override 파일·평가 자산 복사본 자리(컨테이너는 켜지 않는다, ⑤e). 시크릿을 선언한 프로젝트는 `plan`이 거른다(여기서 다시 본다)
    async fn create_sandbox(&self) -> Result<(), String> {
        let project = self.project();
        if !matches!(non_empty_list(&project, "secrets"), Ok(false)) {
            return Err(self.unknown_fail("작업 복사본의 프로젝트가 시크릿을 선언해 이 엔진이 읽지 않는 값이 필요합니다"));
        }
        let config = self.config();
        match create_sandbox(&config, &project, &[], &[]).await {
            Ok(created) => {
                self.slots().sandbox = Some(created);
                Ok(())
            }
            // `SandboxError`는 Node의 `errorResponse`에서 일반 오류(500)다
            Err(error) => {
                if !error.rollback_failures.is_empty() {
                    eprintln!("[b-studio] 샌드박스를 만들다 실패해 치우는 중에도 실패한 것이 있습니다: {:?}", error.rollback_failures);
                }
                Err(self.fail(Fail::Failed { status: 500, message: error.message }))
            }
        }
    }

    /// 폴더 신뢰를 적을 (작업 폴더, 원본) 짝: `[workDir, 원본 저장소 루트]`, `[project.root, 원본 폴더]`(`sessions.ts` `register_session`)
    /// 프로젝트 루트가 작업 폴더 아래가 아니면(빈 값, 밖) 짝을 만들지 않는다: 위로 올라가는 계산이 원본의 엉뚱한 조상을 가리킨다(Node는 그대로 계산한다)
    fn trust_pairs(&self) -> Option<Vec<(String, String)>> {
        let work_dir = self.slots().prepared.as_ref().map(|prepared| prepared.work_dir.clone()).unwrap_or_default();
        let project_root = self.project().prop("root").and_then(JsValue::as_str).map(str::to_owned).unwrap_or_default();
        let source = self.plan.source.dir.clone();
        // `path.relative(workDir, project.root)`만큼 원본에서 위로 올라간 폴더가 원본 저장소 루트다(모노레포 하위 폴더 프로젝트)
        if work_dir.is_empty() || project_root.is_empty() {
            return None;
        }
        let up = node_path::relative("/", &work_dir, &project_root);
        if up == ".." || up.starts_with("../") || up.starts_with('/') {
            return None;
        }
        let source_top = if up.is_empty() {
            source.clone()
        } else {
            let ups: Vec<&str> = up.split('/').map(|_| "..").collect();
            let mut parts = vec![source.as_str()];
            parts.extend(ups);
            node_path::resolve("/", &parts)
        };
        Some(vec![(work_dir, source_top), (project_root, source)])
    }

    // register_session: 스냅샷을 만들어 표·등록에 올리고 폴더 신뢰를 적는다. 일부만 하고 실패할 수 있어 자신이 실패해도 치운다(`unregister_session`)
    async fn register_session(&self) -> Result<(), String> {
        let id = self.id();
        let env = self.app.env();
        let (snapshot, token, sandbox_id, updated_at) = {
            let slots = self.slots();
            let (Some(prepared), Some(project), Some(selection), Some(repository), Some(sandbox)) = (&slots.prepared, &slots.project, &slots.selection, &slots.repository, &slots.sandbox) else {
                drop(slots);
                return Err(self.unknown_fail("앞 단계의 값이 없습니다"));
            };
            let input = SnapshotInput {
                id: &id,
                project_id: &self.plan.project_id,
                project,
                work_dir: &prepared.work_dir,
                state_dir: prepared.state_dir.as_deref(),
                mode: self.plan.mode,
                backend: "claude-code",
                model: &self.plan.model,
                token_limit: self.plan.token_limit,
                owner: &self.owner,
                off_services: &selection.off_services,
                first_checkpoint: &prepared.first_checkpoint,
                repository: repository.as_ref(),
            };
            let snapshot = match new_session_snapshot(env, &input) {
                Ok(snapshot) => snapshot,
                Err(failure) => {
                    drop(slots);
                    return Err(self.from_read(failure));
                }
            };
            let token = match new_preview_token() {
                Ok(token) => token,
                Err(reason) => {
                    drop(slots);
                    return Err(self.unknown_fail(reason));
                }
            };
            (snapshot, token, sandbox.id.clone(), iso_now())
        };
        let Some(entry) = Entry::created(snapshot.clone(), SessionRecord::new(true), updated_at, sandbox_id) else { return Err(self.unknown_fail("스냅샷에서 세션 id를 읽지 못했습니다")) };
        {
            // 만들기가 도는 사이(복제·샌드박스 만들기는 오래 걸린다)에 같은 id가 생겼으면 덮어쓰지 않는다
            let mut engine = locked(&self.shared);
            if !engine.insert_live(entry) {
                drop(engine);
                return Err(self.fail(Fail::Failed { status: 500, message: format!("세션 id가 이미 쓰이고 있어 만들지 않았습니다: {id}") }));
            }
        }
        {
            let mut slots = self.slots();
            slots.snapshot = Some(snapshot);
            slots.preview_token = token;
            slots.in_table = true;
        }
        // `registerSession`: 지연 기동 세션은 idle로 시작한다. 내 폴더 방식은 `local: true`로 올려 같은 폴더의 다음 점유를 막는다(`registry.register(id, life, workspace === 'local', workDir)`)
        let work_dir = self.slots().prepared.as_ref().map(|prepared| prepared.work_dir.clone()).unwrap_or_default();
        let local = self.plan.local_root.is_some();
        if let Some(state) = SessionState::new(SessionStatus::Idle) {
            let state = Arc::new(state);
            self.app.registry().register(&id, state.clone(), local, &work_dir);
            let mut slots = self.slots();
            slots.state = Some(state);
            slots.in_registry = true;
        }
        // 복사 방식 세션 폴더를 claude의 폴더 신뢰에 적는다(ADR-222). 모르면 쓰지 않고 만들기를 닫는다. 적었으면 거둘 목록을 남긴다.
        // 내 폴더 방식은 적지 않는다(Node: `if (workspace !== 'local')`): 사용자 폴더는 사람이 이미 믿은 폴더이고 세션 폴더는 작업 폴더가 아니다
        if local {
            return Ok(());
        }
        let Some(pairs) = self.trust_pairs() else { return Err(self.unknown_fail("프로젝트 루트가 작업 폴더 아래가 아니라 폴더 신뢰를 적을 짝을 정하지 못했습니다")) };
        self.slots().trust_attempted = true;
        let (env, root) = (env.clone(), self.root.clone());
        let outcome = tokio::task::spawn_blocking(move || {
            let terminal = resolve_terminal(&env);
            let gate = terminal_gate(terminal.allowed, terminal.mode == Some(TerminalMode::Host), "claude-code", experimental_enabled(&env), false);
            record_folder_trust(&RecordRequest { env: &env, sessions_root: &root, gate, seeded: false, account: Account::Default, pairs: &pairs }, &Options::default())
        })
        .await
        .map_err(|error| {
            self.slots().trust_interrupted = true;
            self.unknown_fail(format!("폴더 신뢰를 적는 작업이 중단됐습니다: {error}"))
        })?;
        self.slots().trust_undo = outcome.undo.clone();
        if let Some(reason) = outcome.unknown {
            return Err(self.unknown_fail(format!("폴더 신뢰 기록을 Node와 같게 적는다고 확신하지 못했습니다: {reason}")));
        }
        if let Some(text) = outcome.notice {
            if let Err(reason) = super::session_effects::emit_notice(&self.shared, &id, &text) {
                return Err(self.unknown_fail(format!("알림을 기록하지 못했습니다: {reason}")));
            }
        }
        Ok(())
    }

    // remember_git: 세션 브랜치·시작 체크포인트·원격 주소를 작업 복사본 밖(저장 파일)에 기억한다(이슈 #699)
    async fn remember_git(&self) -> Result<(), String> {
        let root = self.slots().prepared.as_ref().map(|prepared| prepared.work_dir.clone()).unwrap_or_default();
        let memory = initial_git_memory(&RepoPlace { root, git_bin: self.app.git_bin().to_owned(), git_dir: self.checkpoint_git_dir() }).await.map_err(|failure| self.from_read(failure))?;
        self.slots().git = Some(memory);
        Ok(())
    }

    // begin_boot: 저장 파일을 쓴다(기동 도중에 서버가 멈춰도 다음 실행이 샌드박스를 찾아 치우도록 바로 남긴다). 지연 기동이라 켜지는 않는다
    async fn begin_boot(&self) -> Result<(), String> {
        let id = self.id();
        let (bytes, file) = {
            let (snapshot, sandbox, git, token, dirty, home) = {
                let slots = self.slots();
                let (Some(snapshot), Some(sandbox), Some(git), Some(prepared)) = (&slots.snapshot, &slots.sandbox, &slots.git, &slots.prepared) else {
                    drop(slots);
                    return Err(self.unknown_fail("저장할 값이 없습니다"));
                };
                // 저장 파일의 자리는 `stateDirOf(snapshot)`: 내 폴더 방식은 세션 폴더(사용자 폴더에 쓰지 않는다)
                (snapshot.clone(), sandbox.id.clone(), git.clone(), slots.preview_token.clone(), prepared.source_dirty_files, prepared.state_dir.clone().unwrap_or_else(|| prepared.work_dir.clone()))
            };
            let engine = locked(&self.shared);
            let Some(entry) = engine.get(&id) else { return Err(self.unknown_fail("표에 세션이 없습니다")) };
            let saved_at = match entry.updated_at() {
                Some(JsValue::Str(text)) => text.clone(),
                _ => {
                    drop(engine);
                    return Err(self.unknown_fail("저장 시각을 읽지 못했습니다"));
                }
            };
            let input = PersistedInput { agent_ledger: None, terminal_conversation: None, snapshot: &snapshot, saved_at: &saved_at, pid: std::process::id(), source_dirty_files: dirty, sandbox_id: &sandbox, provider: PROVIDER_NAME, preview_token: &token, git: git.as_ref(), kept_agent_changes: &[], gated_checkpoints: &[] };
            let bytes = match persisted_session_bytes_with(&input, entry.record()) {
                Ok(bytes) => bytes,
                Err(failure) => {
                    drop(engine);
                    return Err(self.from_read(failure));
                }
            };
            (bytes, session_file(Path::new(&home)))
        };
        // 저장하지 못해도 Node는 세션을 계속한다(저장은 뒤에서 한다). 이 엔진은 저장 파일 없이 세션이 있는 상태(다음 시작 때 복구되지 않는다)를 만들지 않고 만들기를 닫는다
        tokio::task::spawn_blocking(move || write_file_atomic(&file, &bytes, None, TempName::Random))
            .await
            .map_err(|error| self.unknown_fail(format!("저장 작업이 중단됐습니다: {error}")))?
            .map_err(|reason| self.unknown_fail(format!("세션 저장 파일을 쓰지 못했습니다: {reason}")))?;
        // 켜기에 쓸 값을 세션이 쥐게 한다(ADR-265): 만든 샌드박스·읽은 프로젝트·서비스 선택·상태 핸들. 저장까지 끝난 뒤 마지막에 붙인다(되돌릴 때는 `slots`의 값을 쓴다)
        let boot = {
            let slots = self.slots();
            let (Some(sandbox), Some(project), Some(selection), Some(state), Some(git), Some(prepared)) = (&slots.sandbox, &slots.project, &slots.selection, &slots.state, &slots.git, &slots.prepared) else {
                drop(slots);
                return Err(self.unknown_fail("켜기에 쓸 값이 없습니다"));
            };
            let persist = PersistBase {
                preview_token: slots.preview_token.clone(),
                git: git.clone(),
                source_dirty_files: prepared.source_dirty_files,
                state_dir: prepared.state_dir.clone().unwrap_or_else(|| prepared.work_dir.clone()),
                local_work_dir: prepared.state_dir.as_ref().map(|_| prepared.work_dir.clone()),
                author: prepared.author.clone(),
            };
            LiveBoot::new(sandbox.clone(), project.clone(), selection.clone(), state.clone(), persist)
        };
        let attached = locked(&self.shared).entry_mut(&id).map(|entry| entry.set_boot(Arc::new(boot)));
        if attached == Some(true) {
            Ok(())
        } else {
            Err(self.unknown_fail("켜기에 쓸 값을 세션에 붙이지 못했습니다"))
        }
    }

    // destroy_sandbox(되돌리기): 만든 샌드박스를 지운다(`compose down` → 이미지 → 작업 폴더 → 복사본 폴더). 이 호출이 만든 것만
    async fn destroy_sandbox(&self) -> Result<(), String> {
        let Some(sandbox) = self.slots().sandbox.clone() else { return Ok(()) };
        match destroy_created(&self.config(), &sandbox).await {
            DestroyOutcome::InvalidId => Err(format!("샌드박스 id의 꼴이 아니라 지우지 않았습니다: {}", sandbox.id)),
            DestroyOutcome::Done { down, images, work_dir, assets } => {
                let failures: Vec<String> = [down.map(|failure| format!("{failure:?}")), images.map(|failure| format!("{failure:?}")), work_dir, assets].into_iter().flatten().collect();
                if failures.is_empty() {
                    Ok(())
                } else {
                    Err(failures.join("; "))
                }
            }
        }
    }

    // unregister_session(되돌리기): 적은 폴더 신뢰를 거두고, 이 호출이 올린 표·등록 항목만 뺀다(같은 id의 다른 세션을 빼지 않는다)
    async fn unregister_session(&self) -> Result<(), String> {
        let id = self.id();
        let (attempted, interrupted, undo, in_table, in_registry) = {
            let slots = self.slots();
            (slots.trust_attempted, slots.trust_interrupted, slots.trust_undo.clone(), slots.in_table, slots.in_registry)
        };
        // 적는 일이 중단돼 무엇을 적었는지 모르면 거둘 수 없다: 되돌리지 못한 것으로 알린다(조용히 넘기지 않는다)
        let mut problem: Option<String> = interrupted.then(|| "폴더 신뢰를 적는 일이 중단돼 적은 것이 있는지 모릅니다(claude 설정 파일의 projects에서 이 세션 폴더를 확인하세요)".to_owned());
        if attempted && !undo.is_empty() {
            let env = self.app.env().clone();
            let outcome = tokio::task::spawn_blocking(move || forget_folder_trust(&env, &Account::Default, false, &undo, &Options::default())).await;
            match outcome {
                Ok(outcome) => {
                    for line in outcome.logs {
                        eprintln!("{line}");
                    }
                    if let Some(reason) = outcome.unknown {
                        problem = Some(format!("폴더 신뢰 기록을 거두지 못했습니다: {reason}"));
                    }
                }
                Err(error) => problem = Some(format!("폴더 신뢰 기록을 거두는 작업이 중단됐습니다: {error}")),
            }
        }
        if in_registry {
            self.app.registry().unregister(&id);
            self.slots().in_registry = false;
        }
        if in_table {
            let mut engine = locked(&self.shared);
            // 이 호출이 올린 항목만 뺀다
            if engine.get(&id).is_some_and(Entry::is_created_here) {
                engine.remove(&id);
            }
            drop(engine);
            self.slots().in_table = false;
        }
        match problem {
            Some(reason) => Err(reason),
            None => Ok(()),
        }
    }
}
