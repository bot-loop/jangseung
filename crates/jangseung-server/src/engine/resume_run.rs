//! 다시 켜기 라우트(#1855, ADR-347): `POST /api/sessions/:id/resume`. Node(`app/api/sessions/[id]/resume/route.ts`, `lib/server/sessions.ts`의 `resumeSession`·`startBoot`·`boot(resumed)`)를 옮겼다.
//! 멈춘 세션을 같은 작업 복사본으로 **새 샌드박스**에서 다시 띄운다. 판정은 새로 만들지 않았다: 받을지(없음 404·멈추지 않음 409·이미 이어받는 중 409)는 레지스트리 코어의 `begin_resume`이,
//! 저장 파일이 가리키는 폴더가 이 세션의 폴더(보관 세션은 복구가 읽어 온 폴더)인지는 수명 코어의 `resume_check`가, 끝나지 못한 요청을 닫는 이벤트는 기록 코어의 `close_unfinished`가 정한다.
//! 이 모듈은 권한 → 코어 판정 → 읽기 → 효과를 **잇는다**. 켜기는 `boot_run`의 켜기 작업을 그대로 쓴다(notice 없이, ready 앞에 `resumed`). 켜기 시작은 새 켜기 값을 표에 넣기 전에 상태 코어에서 받는다(`claim_resumed_boot`): 표에 보인 뒤 지금 켜기가 먼저 받아 `resumed` 없이 켜는 틈을 두지 않는다.
//!
//! # 순서 (Node와 같다)
//! 1. 권한(`authorizeSessionTerminalDriver`, 취소 라우트와 같은 `driver_refusal`): 세션을 바꿀 권한 → 인증을 켠 서버에서 세션 터미널을 쓸 수 있으면 만든 사람만(관리자도 안 된다·없는 세션 404).
//!    로그인(401)·다른 출처(403)·로컬 토큰은 앞단(`auth::decide`)이 먼저 본다.
//! 2. 코어 판정(`registry.begin_resume`): 없으면 404, 멈추지 않았으면(켜는 중·켜짐·멈추는 중·idle) 409, 이미 이어받는 중이면 409. 통과하면 "이어받는 중"이 되고 끝나면(성공·실패·패닉) 푼다(`Resuming`).
//! 3. 확인(아무것도 바꾸지 않는다): (보관 세션은 정리 중이면 409) 백엔드 허용(409) → 저장 파일의 폴더(409) → 작업 복사본이 있는가(409) → 프로젝트 읽기와 시크릿·평가 자산·계약·서비스 선택·켜기 거름(이른 거절만) → 마지막 체크포인트의 시크릿 선언(#1859, 501) → 토큰 한도·제공자 설정.
//! 4. 효과: 문서를 지키고 남은 변경을 보관본을 남기고 버림(`discardWorkingCopy`) → **버린 뒤의 프로젝트를 다시 읽고 같은 확인을 다시 돎**(새 샌드박스·스냅샷·켜기는 이 값만 쓴다) → 체크포인트 목록·저장소 설명·Git 기억 → 기록(`trimmedHistory` + `closeUnfinished`) →
//!    새 샌드박스(`provider.create`) → 표의 세션을 새 세션으로 바꿔 끼움(스냅샷 `starting`·기록·샌드박스 id·켜기 값) → 레지스트리 등록 → 알림 → 듣는 쪽에 되감기 열 → 켜기 시작 → 202와 스냅샷.
//!
//! # 막는 쪽/여는 쪽
//! - `driver_refusal`: **여는 쪽(허용 목록)**. 이름이 저장된 값과 정확히 같을 때만 연다.
//! - `begin_resume`·`resume_check`·작업 복사본 확인: **막는 쪽**. 모르면 거절한다. 멈추는 중이면 상태가 아직 `stopped`가 아니라 409다.
//! - 다시 켜기는 멈춘 상태를 **푸는** 쪽이다. 그래서 멈출 때 지운 상태는 되살리지 않는다: 확인 선언 변경 허용(`allowCheckChangesNext`)·병합 미리 재생·취소 표시·오류·사용량은 스냅샷에서 지우고,
//!   담아 둔 위반·사람 기다림 표시·사용량 끊김·알림 글·실행 자리는 새 켜기 값(`LiveBoot::resumed`)이 새로 시작한다. 이어지는 것은 저장 파일에 실린 값뿐이다(CLI 대화·사용량 장부·게이트를 거친 체크포인트).
//! - 동시에 온 두 요청: 코어의 "이어받는 중"이 둘째를 409로 막는다. 첫째가 끝나면 새 세션이 `starting`이라 다음 요청도 409다. 샌드박스·켜기·터미널은 하나다.
//! - 보관 세션의 옛 켜기 값(`archived_boot`)은 읽기뿐이다: 폴더 확인(`resume_check`) **뒤에** 만들고, 만들며 git을 읽는 것 말고는 바꾸지 않는다. 저장 꼴 확인은 **여는 쪽을 좁히는 허용 목록**이라 모르는 키·꼴은 받지 않고 501이다.
//! - 지우기와 겹침: 이 작업은 세션별 잠금(`session_lock`)을 쥔 채 돈다. 지우기는 같은 잠금을 기다린 뒤 `starting`을 보고 409로 거절한다(Node는 이어받는 중에도 지운다: 아래 다른 점 4).
//! - 늦은 저장: 바꿔 끼운 뒤에는 옛 켜기 값의 저장(`persist_now`)이 쓰지 않는다(표의 세션이 쥔 켜기 값이 아니면 쓰지 않는다). 이미 시작한 옛 쓰기는 켜기를 시작하기 전에 끝나기를 기다린다.
//!
//! # Node와 다른 점
//! 1. **보관 세션(이전 서버가 남긴 세션)도 이어서 작업한다**(ADR-371). Node처럼 저장 파일에서 옛 켜기 값을 만들어(`archived_boot`: 기억한 Git·CLI 대화·사용량 장부·게이트를 거친 체크포인트·미리보기 토큰·원본의 바뀐 파일 수) 같은 길로 잇고,
//!    바꿔 끼울 때 이 프로세스가 만든 세션이 된다(`Entry::resume_swap`). 다른 점: 이전 샌드박스 정리가 도는 중이면 기다리지 않고 409(`CLEANING_SANDBOX`, Node는 `await entry.cleanup`), 저장 파일이 이 엔진이 쓰는 꼴이 아니면 501
//!    (이 엔진이 쓰지 않는 맨 위 키·다른 제공자·꼴이 틀린 Git 기억·Node가 쓴 장부·하위 폴더 프로젝트), 체크포인트 작성자는 지금 서버 환경으로 정한다. 권한·404·이어받는 중 409는 Node와 같다.
//! 2. 프로젝트는 **버린 뒤에 다시 읽어** 그 값으로 만든다. Node는 버리기 전에 읽은 프로젝트로 샌드박스를 만들어 버린(게이트를 거치지 않은) 변경의 설정이 새 샌드박스에 쓰인다(트러블슈팅 943).
//!    버리기 전의 읽기는 이른 거절용이다. 버린 뒤의 확인에 걸리면 세션은 멈춘 채, 버린 변경은 보관본에 있고 새 샌드박스는 만들지 않는다. 제공자 설정 오류(500)는 버리기 전에 본다.
//! 3. 이 엔진이 같게 읽는다고 확신할 수 없는 입력은 501이다: studio.yaml을 읽지 못함(Node는 400과 고칠 길), 저장된 서비스 선택이 있음, 시크릿·평가 자산·계약·databases 선언, 내 폴더 방식, claude-code가 아닌 백엔드.
//!    마지막 체크포인트(커밋 판과 생성 파일 스냅샷)의 studio.yaml이 시크릿을 선언했거나 읽지 못해도 501이다(#1859): 이 엔진은 시크릿 값을 쥐지 않아 문서 지키기가 값을 찾을 수 없다. Node는 그 값을 찾아 막는다(값이 없거나 읽지 못하면 지킬 문서가 있을 때 409).
//! 4. 저장 파일의 폴더가 다를 때(409)와 작업 복사본이 없을 때(409)의 글에 서버 경로를 싣지 않는다(서버 로그에만 남긴다, ADR-342와 같은 방향).
//! 5. 문서 지키기는 닫기의 되돌리기와 같은 규칙이다(`close_revert`의 다른 점 1·2): 기억한 Git이 없으면 문서를 체크포인트로 남기지 않고, 요구사항 문서는 보관본으로만 남긴다.
//! 6. 백업 id 순번은 옛 켜기 값의 것을 잇는다(Node는 새 저장소라 다시 1부터): 같은 초에 앞 백업과 id가 겹치지 않는다. 앞서 백업이 없던 세션은 Node와 같은 id다.
//!
//! # 끊기면 무엇이 남나
//! - **Future가 버려지면**: 권한·코어 판정 뒤에는 따로 띄운 작업이 끝까지 돈다(요청이 끊겨도 Node처럼 이어 간다). 판정 앞에서 버려지면 아무것도 바뀌지 않는다.
//! - **패닉하면**: 작업이 끝나며(풀리며) "이어받는 중"을 푼다(`Resuming`의 `Drop`). 버리기 뒤·바꿔 끼우기 앞이면 세션은 멈춘 채이고(다시 켤 수 있다) 버린 변경은 보관본에 있다.
//!   새 샌드박스를 만든 뒤·바꿔 끼우기 앞이면 그 샌드박스의 작업 폴더가 임시 폴더에 남는다(컨테이너는 아직 없다). 바꿔 끼운 뒤·켜기 앞이면 세션이 `starting`으로 남는다: 멈추기·지금 켜기로 빠져나온다.
//! - **종료 신호가 오면**: 바꿔 끼운 뒤라면 세션이 `starting`이라 종료 정리가 새 샌드박스를 내린다. 바꿔 끼우기 앞이면 새 샌드박스는 표에 없어 정리되지 않는다(작업 폴더만 있고 컨테이너는 없다).
use std::sync::Arc;

use axum::response::Response;
use jangseung_guard::js_json::{object, JsValue};
use jangseung_io::lifecycle_io::DestroyOutcome;
use base64::Engine as _;
use jangseung_io::spec_load::{load_project, spec_secret_names};
use jangseung_session::json_text::parse_encoded;
use jangseung_session::lifecycle::resume_check;
use jangseung_session::registry::Registry;
use jangseung_session::status::{SessionState, SessionStatus};
use jangseung_session::SessionRecord;
use serde_json::{json, Value};

use super::boot_run::{ArchivedRestore, LiveBoot, PersistBase, ResumeInfo};
use super::cancel_run::driver_refusal;
use super::cleanup::iso_now;
use super::close_revert::{discard_working_copy, EngineRevertEffects, RevertEffects};
use super::create;
use super::create_reads::{describe_repository, initial_git_memory, repository_subdir, resolve_service_selection, starting_project_views, token_limit, GitMemory, ReadFailure, RepoPlace};
use super::checkpoint_state::read_gated_checkpoints;
use super::terminal_agents::AgentLedger;
use super::workdir::git_author;
use jangseung_io::checkpoint_clone::Author;
use super::create_run::{declares_evaluation_assets, non_empty_list, CatchPanic};
use super::json_out;
use super::recover::INTERRUPTED_BY_STOP;
use super::sandbox_boot::{contract_declaring_services, screen_project, BootRequest};
use super::sandbox_create::{create_sandbox, destroy_created, CreatedSandbox, SandboxConfig, PROVIDER_NAME};
use super::serve::{error_json, json_body, locked, not_implemented, EngineApp, Shared, NOT_FOUND};
use super::workdir_files::SPEC_FILE;
use super::session_effects::notice_event;
use crate::auth::ManagePolicy;

/// 보관 세션의 이전 샌드박스 정리가 아직 끝나지 않았다(Node는 `await entry.cleanup`으로 기다린다. 이 엔진은 기다리지 않고 거절한다, 위 다른 점 1)
pub const CLEANING_SANDBOX: &str = "이전 샌드박스를 정리하는 중이라 아직 이어서 작업할 수 없습니다. 정리가 끝난 뒤 다시 시도하세요";
/// 저장 파일이 이 엔진이 쓰는 꼴이 아니다(Node가 쓴 파일·손상). 아무것도 바꾸지 않았다
const ARCHIVED_UNKNOWN_SHAPE: &str = "저장 파일이 이 엔진이 쓰는 꼴이 아니어서 이어서 작업하지 않았습니다(아무것도 바꾸지 않았습니다)";
/// 레지스트리 코어의 글(`begin_resume`)과 같다
pub const NOT_STOPPED: &str = "샌드박스를 중지한 세션만 이어서 작업할 수 있습니다";
/// 저장 파일의 폴더가 이 세션의 폴더와 다르다(`resume_check`의 글에서 서버 경로를 뺐다)
pub const HOME_MISMATCH: &str = "저장 파일이 가리키는 폴더가 이 세션의 폴더와 달라 이어서 작업하지 않았습니다. 저장 파일이 바뀌었거나 손상됐을 수 있습니다";
/// 작업 복사본이 없다(Node의 글에서 서버 경로를 뺐다)
pub const NO_WORK_COPY: &str = "작업 복사본이 없어 이어서 작업할 수 없습니다";
const LIVE_NOT_READY: &str = "이 프로세스가 만드는 중인 세션은 이어서 작업하지 않았습니다(아무것도 바꾸지 않았습니다)";

/// "이어받는 중"을 쥔 손잡이. 어떤 끝이든(정상·오류·패닉·작업이 버려짐) 놓는다(`finally { registry.endResume(id) }`)
struct Resuming {
    registry: Arc<Registry>,
    id: String,
}

impl Drop for Resuming {
    fn drop(&mut self) {
        self.registry.end_resume(&self.id);
    }
}

fn from_read(failure: ReadFailure) -> Response {
    match failure {
        ReadFailure::Unknown(reason) => not_implemented(&format!("Node와 같게 이어서 작업한다고 확신할 수 없어 멈췄습니다: {reason}")),
        ReadFailure::Failed { status, message } => error_json(status, &message),
    }
}

fn text_of<'a>(snapshot: &'a JsValue, key: &str) -> Option<&'a str> {
    snapshot.prop(key).and_then(JsValue::as_str)
}

/// `string | null | undefined`만 받는다(Node의 napi 호출이 던지는 입력은 모른다)
fn optional_text(snapshot: &JsValue, key: &str) -> Result<Option<String>, ()> {
    match snapshot.prop(key) {
        None | Some(JsValue::Null) => Ok(None),
        Some(JsValue::Str(text)) => Ok(Some(text.clone())),
        Some(_) => Err(()),
    }
}

/// 엔진이 만든 `serde_json` 값을 엔진의 JS 값으로 바꾼다
fn js(value: &Value) -> Result<JsValue, String> {
    parse_encoded(&value.to_string()).map_err(|_| "값을 JS 값으로 읽지 못했습니다".to_owned())
}

/// `POST /api/sessions/:id/resume`. 권한과 코어 판정은 요청 안에서, 나머지는 따로 띄운 작업에서 한다(요청이 끊겨도 끝까지 돈다)
pub(super) async fn resume(app: &Arc<EngineApp>, shared: &Shared, id: &str, user: &str, policy: &ManagePolicy) -> Response {
    // 1·2) 권한과 코어 판정. 이 사이에 기다림이 없다
    let guard = {
        let engine = locked(shared);
        if let Err(refusal) = driver_refusal(app, &engine, id, user, policy) {
            return refusal.into_response();
        }
        let archived = engine.get(id).is_some_and(|entry| !entry.is_created_here());
        if let Err(fail) = app.registry().begin_resume(id, archived) {
            return error_json(fail.status, &fail.message);
        }
        Resuming { registry: app.registry().clone(), id: id.to_owned() }
    };
    let (app, shared, id) = (app.clone(), shared.clone(), id.to_owned());
    let task = tokio::spawn(async move {
        let _guard = guard;
        match CatchPanic::new(run(&app, &shared, &id)).await {
            Ok(response) => response,
            Err(()) => {
                eprintln!("[b-studio] 세션 {id}를 다시 켜는 작업이 비정상으로 끝났습니다(패닉)");
                error_json(500, "이어서 작업하는 중 서버 내부 오류가 났습니다(서버 로그)")
            }
        }
    });
    match task.await {
        Ok(response) => response,
        Err(error) => {
            eprintln!("[b-studio] 세션을 다시 켜는 작업이 중단됐습니다: {error}");
            error_json(500, "이어서 작업하는 중 서버 내부 오류가 났습니다(서버 로그)")
        }
    }
}

/// 확인을 지난 값(아무것도 바꾸기 전에 모은다)
struct Checked {
    /// 옛 켜기 값. 보관 세션이면 저장 파일에서 만든 값이다(`archived_boot`)
    old: Arc<LiveBoot>,
    /// 이전 서버가 남긴 세션인가(기록을 저장 상태에서 잇고, 바꿔 끼울 때 이 프로세스가 만든 세션이 된다)
    archived: bool,
    snapshot: JsValue,
    work_dir: String,
    config: SandboxConfig,
    project_id: String,
    token_limit: Option<f64>,
}

async fn run(app: &Arc<EngineApp>, shared: &Shared, id: &str) -> Response {
    // 세션별 잠금: 지우기(같은 잠금)와 겹치지 않는다. 표 전체의 잠금이 아니다
    let session_lock = match locked(shared).get(id) {
        Some(entry) => entry.session_lock(),
        None => return error_json(404, NOT_FOUND),
    };
    let _session = session_lock.lock_owned().await;
    let checked = match check(app, shared, id).await {
        Ok(checked) => checked,
        Err(response) => return response,
    };
    apply(app, shared, id, checked).await
}

/// 이어받을 세션의 출처
enum Source {
    /// 이 프로세스가 만들고 멈춘 세션
    Live(Arc<LiveBoot>),
    /// 이전 서버가 남긴 세션: 읽어 온 폴더와 저장 상태(`history`를 뺀 것)
    Archived { home: String, data: JsValue },
}

/// 이 엔진이 쓰는 저장 파일의 맨 위 키(`persisted_session_bytes_with`). 그 밖의 키가 있으면 다른 곳(Node)이 쓴 파일이라 이 엔진이 같게 이어 간다고 확신할 수 없다
const OWN_STORED_KEYS: [&str; 13] = [
    "version",
    "savedAt",
    "owner",
    "snapshot",
    "demoIndex",
    "sourceDirtyFiles",
    "agentLedger",
    "terminalConversation",
    "sandbox",
    "previewToken",
    "git",
    "keptAgentChanges",
    "gatedCheckpoints",
];

/// 저장 파일의 `terminalConversation`(`restoreTerminalConversation`): CLI가 claude·codex이고 대화 id가 이어 붙일 수 있는 꼴일 때만 받는다. 아니면 없다(Node처럼 조용히 버린다: 대화를 이어 붙이지 않는 쪽이 안전하다)
fn restore_conversation(value: Option<&JsValue>) -> Option<(String, String)> {
    let value = value?;
    let cli = value.prop("cli").and_then(JsValue::as_str).filter(|cli| matches!(*cli, "claude" | "codex"))?;
    let conversation = value.prop("id").and_then(JsValue::as_str).filter(|id| jangseung_session::terminal::gateway::is_resumable_conversation(id))?;
    Some((cli.to_owned(), conversation.to_owned()))
}

/// 보관 세션의 옛 켜기 값을 저장 파일에서 만든다(`resumeSession`의 `data = entry.data` 갈래, ADR-371). **여는 쪽**이다(이 값으로 작업 복사본을 되돌리고 새 샌드박스를 만든다): 모르면 501이다.
/// 읽는 것: 맨 위 키가 이 엔진이 쓰는 키뿐인가·샌드박스 제공자·미리보기 토큰·원본의 바뀐 파일 수·기억한 Git(`git`)·사용량 장부(`agentLedger`)·CLI 대화(`terminalConversation`)·게이트를 거친 체크포인트(`gatedCheckpoints`).
/// 프로젝트 폴더는 작업 복사본 그대로여야 한다(하위 폴더 프로젝트는 모른다). 아무것도 만들거나 바꾸지 않는다(git 읽기뿐)
async fn archived_boot(app: &Arc<EngineApp>, data: &JsValue, home: &str) -> Result<Arc<LiveBoot>, Response> {
    let unknown = |reason: &str| not_implemented(&format!("{reason}(아무것도 바꾸지 않았습니다)"));
    let JsValue::Obj(fields) = data else { return Err(not_implemented(ARCHIVED_UNKNOWN_SHAPE)) };
    if let Some((key, _)) = fields.entries().iter().find(|(key, _)| !OWN_STORED_KEYS.contains(&key.as_str())) {
        eprintln!("[b-studio] 보관 세션의 저장 파일에 이 엔진이 쓰지 않는 값이 있어 이어서 작업하지 않았습니다: {key}");
        return Err(not_implemented(ARCHIVED_UNKNOWN_SHAPE));
    }
    let sandbox = data.prop("sandbox");
    let (Some(sandbox_id), Some(provider)) = (sandbox.and_then(|sandbox| sandbox.prop("id")).and_then(JsValue::as_str), sandbox.and_then(|sandbox| sandbox.prop("provider")).and_then(JsValue::as_str)) else {
        return Err(not_implemented(ARCHIVED_UNKNOWN_SHAPE));
    };
    if provider != PROVIDER_NAME {
        return Err(unknown("저장 파일의 샌드박스 제공자가 지금 제공자가 아니어서 이어서 작업하지 않았습니다"));
    }
    let Some(preview_token) = data.prop("previewToken").and_then(JsValue::as_str).map(str::to_owned) else { return Err(not_implemented(ARCHIVED_UNKNOWN_SHAPE)) };
    let source_dirty_files = match data.prop("sourceDirtyFiles") {
        Some(JsValue::Num(count)) if count.is_finite() && *count >= 0.0 && count.fract() == 0.0 && *count < 1e9 => *count as usize,
        _ => return Err(not_implemented(ARCHIVED_UNKNOWN_SHAPE)),
    };
    // 검증 안 된 에이전트 변경 기억은 내 폴더 방식에만 있다(그 방식은 위에서 501이다). 있으면 우리가 쓰는 꼴이 아니다
    if data.prop("keptAgentChanges").is_some() {
        return Err(unknown("저장 파일에 내 폴더 방식의 변경 기억이 있어 이어서 작업하지 않았습니다"));
    }
    let git = match data.prop("git") {
        None => None,
        Some(value) => match GitMemory::from_value(value) {
            Some(memory) => Some(memory),
            None => return Err(unknown("저장 파일의 Git 기억이 이 엔진이 쓰는 꼴이 아니어서 이어서 작업하지 않았습니다")),
        },
    };
    let agent_ledger = match data.prop("agentLedger") {
        None => None,
        Some(value) => match AgentLedger::restore(value) {
            Some(ledger) => Some(ledger),
            None => return Err(unknown("저장 파일의 사용량 장부가 이 엔진이 쓰는 꼴이 아니어서 이어서 작업하지 않았습니다")),
        },
    };
    let restored = ArchivedRestore { terminal_conversation: restore_conversation(data.prop("terminalConversation")), agent_ledger, gated_checkpoints: read_gated_checkpoints(data.prop("gatedCheckpoints")) };
    // 프로젝트 폴더: 작업 폴더 그대로여야 한다. 하위 폴더 프로젝트(모노레포)는 모른다
    let place = RepoPlace { root: home.to_owned(), git_bin: app.git_bin().to_owned(), git_dir: None };
    match repository_subdir(&place).await.map_err(from_read)?.as_str() {
        "" => {}
        _ => return Err(unknown("하위 폴더 프로젝트(모노레포)의 보관 세션은 이 엔진이 이어서 작업하지 않습니다")),
    }
    // 체크포인트 작성자: Node처럼 지금 서버 환경으로 정한다(`gitAuthor()`). 만들 때와 다르면 우리 커밋을 알아보지 못해 통과 기록을 믿지 않는 쪽(막는 쪽)으로 틀린다
    let process_env = app.process_env();
    let value = |key: &str| jangseung_guard::env_name::lookup_env_pairs(&process_env, key).map(str::to_owned);
    let author = git_author(value("JANGSEUNG_GIT_AUTHOR_NAME").as_deref(), value("JANGSEUNG_GIT_AUTHOR_EMAIL").as_deref()).unwrap_or_else(Author::default_author);
    let Some(state) = SessionState::new(SessionStatus::Idle).map(Arc::new) else { return Err(not_implemented("옛 세션의 상태를 만들지 못했습니다")) };
    let project = object(vec![("root", Some(JsValue::str(home)))]);
    let created = CreatedSandbox::archived_placeholder(sandbox_id, home);
    let persist = PersistBase { preview_token, git, source_dirty_files, state_dir: home.to_owned(), local_work_dir: None, author };
    Ok(Arc::new(LiveBoot::archived(created, project, state, persist, restored)))
}

/// 3) 아무것도 바꾸지 않는 확인
async fn check(app: &Arc<EngineApp>, shared: &Shared, id: &str) -> Result<Checked, Response> {
    let env = app.env().clone();
    let (source, snapshot) = {
        let engine = locked(shared);
        let Some(entry) = engine.get(id) else { return Err(error_json(404, NOT_FOUND)) };
        let source = if entry.is_created_here() {
            let Some(old) = entry.live_boot() else { return Err(not_implemented(LIVE_NOT_READY)) };
            Source::Live(old)
        } else {
            // 이전 서버가 남긴 세션(ADR-371). 이전 샌드박스를 정리하는 중이면 정리의 늦은 저장이 새 저장 파일을 덮을 수 있어 거절한다
            if text_of(entry.snapshot(), "error") == Some(super::recover::CLEANING_UP) {
                return Err(error_json(409, CLEANING_SANDBOX));
            }
            let (Some(home), Some(data)) = (entry.home().and_then(|home| home.to_str()).map(str::to_owned), entry.data().cloned()) else {
                return Err(not_implemented(ARCHIVED_UNKNOWN_SHAPE));
            };
            Source::Archived { home, data }
        };
        (source, entry.snapshot().clone())
    };
    // 코어 판정을 지났으므로 멈춘 세션이다. 잠금을 기다리는 사이 바뀌었으면(그럴 길은 없다) 같은 글로 닫는다. 보관 세션의 스냅샷은 늘 `stopped`다(`archived_snapshot`)
    match &source {
        Source::Live(old) if old.state().status() != SessionStatus::Stopped || old.state().stopping() => return Err(error_json(409, NOT_STOPPED)),
        Source::Archived { .. } if text_of(&snapshot, "status") != Some("stopped") => return Err(error_json(409, NOT_STOPPED)),
        _ => {}
    }
    // `assertResumableBackend`: 이 엔진은 claude-code 세션만 만든다. 그 밖은 모른다
    let backend = text_of(&snapshot, "backend").or_else(|| text_of(&snapshot, "mode"));
    if backend != Some("claude-code") {
        return Err(not_implemented("이 엔진은 claude-code로 만든 세션만 이어서 작업합니다(아무것도 바꾸지 않았습니다)"));
    }
    create::resumable_backend(&env, "claude-code")?;
    // `assertResumableHome`: 저장 파일의 폴더(workDir·stateDir)가 이 세션의 폴더여야 한다
    let (Some(work_dir), Ok(workspace), Ok(state_dir)) = (text_of(&snapshot, "workDir").map(str::to_owned), optional_text(&snapshot, "workspace"), optional_text(&snapshot, "stateDir")) else {
        return Err(not_implemented("저장된 세션의 폴더 값이 글자가 아니어서 Node와 같은 답을 확신할 수 없어 이어서 작업하지 않았습니다"));
    };
    if workspace.as_deref() == Some("local") {
        return Err(not_implemented("내 폴더 방식 세션의 이어서 작업하기는 이 엔진이 옮기지 않았습니다(아무것도 바꾸지 않았습니다)"));
    }
    let home = match &source {
        Source::Live(old) => old.state_dir().to_owned(),
        Source::Archived { home, .. } => home.clone(),
    };
    if let Err(fail) = resume_check(&home, workspace.as_deref(), &work_dir, state_dir.as_deref()) {
        eprintln!("[b-studio] 세션 {id}를 이어서 작업하지 않았습니다: {}", fail.message);
        return Err(error_json(fail.status, HOME_MISMATCH));
    }
    let is_dir = {
        let work_dir = work_dir.clone();
        tokio::task::spawn_blocking(move || std::path::Path::new(&work_dir).is_dir()).await.unwrap_or(false)
    };
    if !is_dir {
        eprintln!("[b-studio] 세션 {id}의 작업 복사본이 없어 이어서 작업하지 않았습니다: {work_dir}");
        return Err(error_json(409, NO_WORK_COPY));
    }
    // 보관 세션의 옛 켜기 값: 폴더가 이 세션의 폴더임을 확인한 **뒤에** 저장 파일에서 만든다(확인 전에는 저장 파일이 가리키는 폴더에서 git을 읽지 않는다)
    let (old, archived) = match source {
        Source::Live(old) => (old, false),
        Source::Archived { home, data } => (archived_boot(app, &data, &home).await?, true),
    };
    // 이른 거절: 작업 복사본의 프로젝트를 읽어 본다(아무것도 바꾸기 전에 상태 코드를 정한다). 이 값으로 샌드박스를 만들지는 않는다:
    // 남은 변경을 버린 뒤 다시 읽어 그 값으로 만든다(`apply`). 여기서 읽은 것은 게이트를 거치지 않은 변경이 든 값일 수 있다(트러블슈팅 943)
    let Some(project_id) = text_of(&snapshot, "projectId").map(str::to_owned) else {
        return Err(not_implemented("저장된 세션의 프로젝트 id를 읽지 못해 이어서 작업하지 않았습니다"));
    };
    read_project(&env, &old, &project_id, id, "아무것도 바꾸지 않았습니다").await?;
    // 문서 지키기가 놓일 체크포인트(기억한 마지막 체크포인트)의 시크릿 선언(#1859). 작업 복사본에서만 선언을 지우면 위 읽기는 지나지만,
    // 문서 체크포인트는 시크릿 검사 없이 커밋된다(이 엔진은 시크릿 값을 쥐지 않는다). 선언이 있거나 읽지 못하면 아무것도 바꾸기 전에 닫는다.
    // 기억한 Git이 없으면 문서를 체크포인트로 남기지 않는다(`close_revert`의 다른 점 2)
    if let Some(memory) = old.git_memory() {
        let fx = EngineRevertEffects::new(old.clone(), shared.clone(), id);
        if let Err(reason) = checkpoint_declares_no_secrets(&fx, &memory.last_checkpoint).await {
            eprintln!("[b-studio] 세션 {id}를 이어서 작업하지 않았습니다: {reason}");
            return Err(not_implemented(CHECKPOINT_SECRETS));
        }
    }
    // 보관 세션: 저장 파일에는 만들 때 시크릿 값을 받았는지의 표시가 없다(옛 켜기 값의 자리는 `has_secrets: false`, `archived_placeholder`).
    // 만들 때 받는 값은 그때 studio.yaml의 선언에서 오므로, 세션 기록 맨 끝의 "세션 시작" 체크포인트가 선언하지 않았음을 확인해야 그 자리 값이 맞다.
    // 확인하지 않으면 시크릿을 쥐고 만든 뒤 선언을 지운 세션(Node가 만든 세션)의 남은 변경이 빈 시크릿 찾기로 보관본에 커밋된다(커밋 보안 검토, #1944).
    // **막는 쪽**: 기록에 세션 시작이 없거나 읽지 못하거나 선언이 있으면 아무것도 바꾸기 전에 닫는다
    if archived {
        let fx = EngineRevertEffects::new(old.clone(), shared.clone(), id);
        let proven = match session_start_sha(&snapshot) {
            Some(sha) => checkpoint_declares_no_secrets(&fx, &sha).await,
            None => Err("세션 기록에 세션 시작 체크포인트가 없습니다".to_owned()),
        };
        if let Err(reason) = proven {
            eprintln!("[b-studio] 세션 {id}를 이어서 작업하지 않았습니다: {reason}");
            return Err(not_implemented(ARCHIVED_START_SECRETS));
        }
    }
    let token_limit = token_limit(&env).map_err(from_read)?;
    let config = app.sandbox_config().map_err(|reason| not_implemented(&format!("샌드박스 설정을 Node와 같게 읽지 못해 이어서 작업하지 않았습니다: {reason}")))?;
    // `providerFromEnv()`가 던지는 설정(500). Node는 버린 뒤에 만나지만 이 엔진은 버리기 전에 본다
    if let Some(message) = config.provider_error() {
        return Err(error_json(500, message));
    }
    Ok(Checked { old, archived, snapshot, work_dir, config, project_id, token_limit })
}

/// 보관 세션의 세션 시작 체크포인트가 시크릿을 선언했거나 그것을 확인하지 못했다(만들 때 시크릿 값을 받았는지 모른다). 서버 경로를 싣지 않는다
pub const ARCHIVED_START_SECRETS: &str = "이전 서버가 남긴 세션이 만들 때 시크릿 값을 받지 않았음을 세션 시작 체크포인트로 확인하지 못해, 이 엔진은 이어서 작업하지 않았습니다(아무것도 바꾸지 않았습니다)";

/// 세션 기록(`snapshot.checkpoints`, 새것이 앞)의 맨 끝이 "세션 시작" 체크포인트이고 sha가 40자리 소문자 16진수일 때 그 sha. 아니면 없다(모른다)
fn session_start_sha(snapshot: &JsValue) -> Option<String> {
    let Some(JsValue::Arr(items)) = snapshot.prop("checkpoints") else { return None };
    let start = items.last()?;
    let message = start.prop("message").and_then(JsValue::as_str)?;
    let sha = start.prop("sha").and_then(JsValue::as_str)?;
    (message.starts_with("세션 시작") && super::checkpoint_state::is_sha(sha)).then(|| sha.to_owned())
}

/// 마지막 체크포인트가 시크릿을 선언했거나 그 선언을 읽지 못했다(#1859). 서버 경로를 싣지 않는다
pub const CHECKPOINT_SECRETS: &str = "마지막 체크포인트의 studio.yaml이 시크릿을 선언했거나 그 선언을 확인하지 못해, 이 엔진은 문서를 시크릿 검사 없이 체크포인트로 남기지 않고 이어서 작업하지 않았습니다(아무것도 바꾸지 않았습니다)";

/// 생성 파일 스냅샷 안의 studio.yaml 상한(`load_project`와 같다). 읽기 전에 본다
const MAX_SNAPSHOT_SPEC_BYTES: u64 = 4 * 1024 * 1024;

/// 체크포인트(sha)의 studio.yaml이 시크릿을 선언하지 않았음을 확인한다(#1859). 커밋에 든 판과 생성 파일 스냅샷(ADR-141, git 추적 밖의 studio.yaml) **둘 다** 본다.
/// **막는 쪽**(이 엔진은 시크릿 값을 쥐지 않아 찾을 수 없으니, 선언이 하나라도 있으면 막는다). 그래서 모르는 입력은 걸린 것이다:
/// 있는데 일반 파일이 아니거나(링크·서브모듈) 너무 크거나 읽지 못하거나 형식이 틀리면 `Err`. 두 곳 모두 없으면 그 체크포인트는 시크릿을 선언하지 않았다(`Ok`)
pub(super) async fn checkpoint_declares_no_secrets(fx: &EngineRevertEffects, sha: &str) -> Result<(), String> {
    let mut names: Vec<String> = Vec::new();
    let committed = fx.call("blobAt", json!({ "file": SPEC_FILE, "ref": sha })).await.map_err(|reason| format!("체크포인트의 {SPEC_FILE}을 꺼내지 못했습니다: {reason}"))?;
    match committed.get("kind").and_then(Value::as_str) {
        Some("missing") => {}
        Some("file") => {
            let encoded = committed.get("content").and_then(Value::as_str).ok_or_else(|| format!("체크포인트의 {SPEC_FILE} 내용을 읽지 못했습니다"))?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| format!("체크포인트의 {SPEC_FILE} 내용을 풀지 못했습니다"))?;
            names.extend(spec_secret_names(&String::from_utf8_lossy(&bytes)).map_err(|failure| format!("체크포인트의 {SPEC_FILE}: {}", failure.message))?);
        }
        Some("unsupported") => return Err(format!("체크포인트의 {SPEC_FILE}이 일반 파일이 아닙니다")),
        _ => return Err(format!("체크포인트의 {SPEC_FILE} 읽기의 답을 알아보지 못했습니다")),
    }
    let snapshot = jangseung_guard::node_path::join(&[&fx.repo().git_dir_path(), "b-studio/excluded", sha, "files", SPEC_FILE]);
    let read = {
        let snapshot = snapshot.clone();
        tokio::task::spawn_blocking(move || read_snapshot_spec(&snapshot)).await.map_err(|_| "생성 파일 스냅샷 읽기가 끝나지 않았습니다".to_owned())?
    };
    if let Some(text) = read.map_err(|reason| format!("{reason}: {snapshot}"))? {
        names.extend(spec_secret_names(&text).map_err(|failure| format!("생성 파일 스냅샷의 {SPEC_FILE}: {}", failure.message))?);
    }
    if names.is_empty() {
        Ok(())
    } else {
        Err(format!("체크포인트 {sha}의 {SPEC_FILE}이 시크릿을 선언합니다: {}", names.join(", ")))
    }
}

/// 생성 파일 스냅샷의 studio.yaml. 없으면 `Ok(None)`. 링크를 따라가지 않고(O_NOFOLLOW) 연 파일이 일반 파일인지·상한 안인지 읽기 전에 본다
fn read_snapshot_spec(path: &str) -> Result<Option<String>, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path) {
        Ok(file) => file,
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT) | Some(libc::ENOTDIR)) => return Ok(None),
        Err(error) => return Err(format!("생성 파일 스냅샷의 {SPEC_FILE}을 열지 못했습니다({error})")),
    };
    let meta = file.metadata().map_err(|error| format!("생성 파일 스냅샷의 {SPEC_FILE}을 확인하지 못했습니다({error})"))?;
    if !meta.is_file() {
        return Err(format!("생성 파일 스냅샷의 {SPEC_FILE}이 일반 파일이 아닙니다"));
    }
    if meta.len() > MAX_SNAPSHOT_SPEC_BYTES {
        return Err(format!("생성 파일 스냅샷의 {SPEC_FILE}이 너무 큽니다"));
    }
    let mut bytes = Vec::new();
    file.by_ref().take(MAX_SNAPSHOT_SPEC_BYTES + 1).read_to_end(&mut bytes).map_err(|error| format!("생성 파일 스냅샷의 {SPEC_FILE}을 읽지 못했습니다({error})"))?;
    if bytes.len() as u64 > MAX_SNAPSHOT_SPEC_BYTES {
        return Err(format!("생성 파일 스냅샷의 {SPEC_FILE}이 너무 큽니다"));
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// 작업 복사본에서 프로젝트를 읽고 이 엔진이 켤 수 있는지 본다(`loadProject` → 시크릿·평가 자산·계약 → 서비스 선택 → 켜기 거름).
/// 버리기 전(이른 거절)과 버린 뒤(만들 값) 두 번 부른다. 거절 글에는 서버 경로를 싣지 않고, `done`은 그때까지 한 일(글 끝의 괄호)이다
async fn read_project(env: &crate::auth::Env, old: &LiveBoot, project_id: &str, id: &str, done: &str) -> Result<(JsValue, super::create_reads::ServiceSelection), Response> {
    let Some(root) = old.project().prop("root").and_then(JsValue::as_str).map(str::to_owned) else {
        return Err(not_implemented(&format!("세션의 프로젝트 폴더를 읽지 못해 이어서 작업하지 않았습니다({done})")));
    };
    let project = match load_project(&root).await {
        Ok(project) => project,
        Err(failure) => {
            eprintln!("[b-studio] 세션 {id}의 프로젝트를 다시 읽지 못했습니다: {}", failure.message);
            return Err(not_implemented(&format!("작업 복사본의 studio.yaml을 Node와 같게 읽는다고 확신할 수 없어 이어서 작업하지 않았습니다(서버 로그에 까닭, {done})")));
        }
    };
    if !matches!(non_empty_list(&project, "secrets"), Ok(false)) {
        return Err(not_implemented(&format!("작업 복사본의 프로젝트가 시크릿을 선언해 이 엔진이 읽지 않는 값이 필요합니다({done})")));
    }
    if !matches!(declares_evaluation_assets(&project), Ok(false)) {
        return Err(not_implemented(&format!("작업 복사본의 프로젝트가 평가 자산을 선언해 이 엔진이 읽지 않는 값이 필요합니다({done})")));
    }
    if !matches!(contract_declaring_services(&project), Ok(names) if names.is_empty()) {
        return Err(not_implemented(&format!("작업 복사본의 프로젝트가 계약(contract)을 선언해 이 엔진이 읽지 않는 계약 기준이 필요합니다({done})")));
    }
    let selection = resolve_service_selection(env, &project, project_id).await.map_err(from_read)?;
    if let Err(reasons) = screen_project(&project, &BootRequest { services: Some(selection.selected.clone()) }) {
        return Err(not_implemented(&format!("이 프로젝트는 Rust 엔진이 아직 켜지 못합니다({done}): {}", reasons.join("; "))));
    }
    Ok((project, selection))
}

/// 만든 새 샌드박스를 지운다(바꿔 끼우기 전에 멈출 때). 지우지 못한 것은 서버 로그에 남긴다
async fn destroy_new(config: &SandboxConfig, created: &CreatedSandbox, id: &str) {
    match destroy_created(config, created).await {
        DestroyOutcome::InvalidId => eprintln!("[b-studio] 세션 {id}를 다시 켜다 멈춰 만든 샌드박스를 지우려 했으나 id의 꼴이 아니라 지우지 않았습니다: {}", created.id),
        DestroyOutcome::Done { down, images, work_dir, assets } => {
            if down.is_some() || images.is_some() || work_dir.is_some() || assets.is_some() {
                eprintln!("[b-studio] 세션 {id}를 다시 켜다 멈춰 만든 샌드박스를 다 지우지 못했습니다: {}", created.id);
            }
        }
    }
}

/// 4) 효과
async fn apply(app: &Arc<EngineApp>, shared: &Shared, id: &str, checked: Checked) -> Response {
    let Checked { old, archived, snapshot, work_dir, config, project_id, token_limit } = checked;
    let env = app.env().clone();
    let git_bin = app.git_bin().to_owned();
    let fx = EngineRevertEffects::new(old.clone(), shared.clone(), id);

    // 끝내지 못한 요청이 남긴 변경은 게이트를 지나지 않았으므로 버린다. 문서는 먼저 지키고 남은 변경은 보관본을 남긴 뒤 버린다(`discardWorkingCopy`)
    let discarded = discard_working_copy(&fx, old.git_memory().as_ref(), true).await;
    // 버린 작업 복사본의 바뀐 파일 수는 멈추기 전에 기억한 값과 다르다(#1895. Node는 여기서 버리지 않는다: 화면용 값이라 더 버리는 쪽이다)
    fx.invalidate_pending();
    let (docs, discarded, notices) = match discarded {
        Ok(done) => done,
        Err(reason) => return error_json(500, &format!("작업 복사본을 마지막 체크포인트로 돌리지 못해 이어서 작업하지 않았습니다: {reason}")),
    };
    // 버린 뒤의 작업 복사본(마지막 체크포인트)에서 프로젝트를 **다시** 읽고 같은 확인을 다시 돈다. 새 샌드박스·스냅샷·켜기는 이 값만 쓴다.
    // 버리기 전에 읽은 값에는 게이트를 거치지 않은 변경이 들어 있을 수 있다(Node는 버리기 전에 읽은 값으로 만든다, 트러블슈팅 943).
    // 여기서 걸리면 세션은 멈춘 채이고 버린 변경은 보관본에 있으며 새 샌드박스는 만들지 않는다
    let (project, selection) = match read_project(&env, &old, &project_id, id, "남은 변경은 보관본을 남기고 버렸고 세션은 멈춘 채입니다").await {
        Ok(read) => read,
        Err(response) => {
            eprintln!("[b-studio] 세션 {id}는 남은 변경을 버린 뒤의 프로젝트가 확인에 걸려 이어서 작업하지 않았습니다");
            return response;
        }
    };
    // `checkpoints.list()`(기본 50개)
    let list = match fx.call("list", json!({ "limit": 50 })).await.and_then(|value| match value {
        Value::Array(items) => items.iter().map(js).collect::<Result<Vec<_>, _>>(),
        _ => Err("체크포인트 목록의 꼴이 올바르지 않습니다".to_owned()),
    }) {
        Ok(list) => list,
        Err(reason) => return error_json(500, &format!("체크포인트 목록을 읽지 못해 이어서 작업하지 않았습니다: {reason}")),
    };
    // 이어서 시작할 체크포인트(`list[0]!`). 없으면 Node는 `head.sha`에서 던진다(500): 새 샌드박스를 만들기 전에 멈춘다
    let Some(head) = list.first().filter(|head| matches!(head, JsValue::Obj(_))).cloned() else {
        return error_json(500, "마지막 체크포인트가 없어 이어서 작업하지 않았습니다");
    };
    let docs = match docs.as_ref().map(js).transpose() {
        Ok(docs) => docs,
        Err(reason) => return not_implemented(&format!("문서 체크포인트를 읽지 못했습니다: {reason}")),
    };
    let backup = match discarded.backup.as_ref().map(js).transpose() {
        Ok(backup) => backup,
        Err(reason) => return not_implemented(&format!("보관본을 읽지 못했습니다: {reason}")),
    };
    let place = RepoPlace { root: work_dir.clone(), git_bin, git_dir: None };
    // 기억한 Git(이슈 #699): 기억이 없거나 이어서 시작하며 HEAD를 움직였으면(문서 체크포인트) 지금 값을 다시 읽는다
    let git = match old.git_memory() {
        Some(memory) if docs.is_none() => Some(memory),
        _ => match initial_git_memory(&place).await {
            Ok(memory) => memory,
            Err(failure) => return from_read(failure),
        },
    };
    let mut persist = old.persist_base();
    let repository = match describe_repository(&env, &place, persist.source_dirty_files).await {
        Ok(repository) => repository,
        Err(failure) => return from_read(failure),
    };

    // 새 스냅샷: `{...data.snapshot, ...projectViews(project, 'starting', offServices), status: 'starting', ...}`
    let views = match starting_project_views(&env, &project, &selection.off_services) {
        Ok(views) => views,
        Err(failure) => return from_read(failure),
    };
    let mut next = snapshot;
    let JsValue::Obj(fields) = &mut next else { return not_implemented("세션 스냅샷이 객체가 아닙니다") };
    for (key, value) in views {
        if let Some(value) = value {
            fields.set(key, value);
        }
    }
    fields.set("status", JsValue::str("starting"));
    fields.remove("error");
    fields.set("running", JsValue::Bool(false));
    fields.remove("cancelling");
    // 이어받은 세션은 허용 없이 시작한다(N2, ADR-215). 병합 미리 재생은 살아 있는 세션끼리 본 결과라 비운다(ADR-267)
    fields.remove("allowCheckChangesNext");
    fields.remove("mergePreview");
    match token_limit {
        Some(limit) => fields.set("tokenLimit", JsValue::Num(limit)),
        None => fields.remove("tokenLimit"),
    }
    fields.remove("usage");
    // `runtime: provider.isolation`: 이 제공자는 격리 런타임이 없다(설정하면 위에서 500)
    fields.remove("runtime");
    fields.set("checkpoints", JsValue::Arr(list));
    match repository {
        Some(repository) => fields.set("repository", repository),
        None => fields.remove("repository"),
    }

    // 기록: 저장할 만큼(`trimmedHistory`)만 이어 받고 끝나지 못한 요청을 "중지해 끝내지 못했다"로 닫는다. 문서 체크포인트를 남겼으면 덧붙인다
    let mut record = SessionRecord::new(true);
    // 보관 세션은 복구가 올린 기록 전체를 잇는다(Node `entry.record.history()`: 복구가 이미 끝나지 못한 요청을 닫았고 저장 때 이미 잘렸다)
    let history: Vec<String> = match locked(shared).get(id) {
        Some(entry) if archived => entry.record().history().into_iter().map(str::to_owned).collect(),
        Some(entry) => entry.record().trimmed_history().into_iter().map(str::to_owned).collect(),
        None => return error_json(404, NOT_FOUND),
    };
    let built = record.replace_history(history).and_then(|()| record.close_unfinished(INTERRUPTED_BY_STOP).map(|_| ())).and_then(|()| match &docs {
        Some(checkpoint) => record.append(json_out::stringify(&object(vec![("type", Some(JsValue::str("docs_checkpoint"))), ("checkpoint", Some(checkpoint.clone()))]))),
        None => Ok(()),
    });
    if let Err(reason) = built {
        return not_implemented(&format!("세션 기록을 이어 받지 못해 이어서 작업하지 않았습니다: {reason}"));
    }

    // 새 샌드박스(작업 폴더·override 파일. 컨테이너는 켜기가 띄운다)
    let created = match create_sandbox(&config, &project, &[], &[]).await {
        Ok(created) => created,
        Err(error) => {
            if !error.rollback_failures.is_empty() {
                eprintln!("[b-studio] 샌드박스를 만들다 실패해 치우는 중에도 실패한 것이 있습니다: {:?}", error.rollback_failures);
            }
            return error_json(500, &error.message);
        }
    };
    let Some(state) = SessionState::new(SessionStatus::Starting).map(Arc::new) else {
        destroy_new(&config, &created, id).await;
        return not_implemented("새 세션의 상태를 만들지 못했습니다");
    };
    persist.git = git;
    let boot = Arc::new(LiveBoot::resumed(created.clone(), project, selection, state.clone(), persist, &old));
    if let Err(error) = boot.screen() {
        destroy_new(&config, &created, id).await;
        return match error {
            super::boot_run::BootRunError::Unsupported(reason) => not_implemented(&reason),
            super::boot_run::BootRunError::Failed { status, message, .. } => error_json(status, &message),
        };
    }
    // 켜기 시작을 표에 넣기 전에 받는다: 표에 보인 뒤 지금 켜기가 먼저 받으면 `resumed` 없이 켜진다
    let Some(start) = boot.claim_resumed_boot() else {
        destroy_new(&config, &created, id).await;
        return not_implemented("새 세션의 켜기를 시작하지 못했습니다");
    };

    // 바꿔 끼우기: 확인한 옛 켜기 값을 표가 아직 쥐고 있을 때만. 표 잠금 안에서 등록·알림·되감기까지 한다(사이에 다른 이벤트가 끼지 않는다)
    let swapped = (|| {
        let mut engine = locked(shared);
        // 확인한 그 세션이 그대로인가: 만든 세션은 옛 켜기 값을 아직 쥐고 있어야 하고, 보관 세션은 아직 보관 세션이어야 한다
        let still = match engine.get(id) {
            Some(entry) if archived => !entry.is_created_here(),
            Some(entry) => entry.live_boot().is_some_and(|boot| Arc::ptr_eq(&boot, &old)),
            None => false,
        };
        if !(still && engine.entry_mut(id).is_some_and(|entry| entry.resume_swap(next, record, created.id.clone(), boot.clone(), iso_now()))) {
            return None;
        }
        app.registry().register(id, state, false, &work_dir);
        if let Some(entry) = engine.entry_mut(id) {
            for text in &notices {
                let at = iso_now();
                if let Err(reason) = entry.emit_event(&notice_event(text, &at), at) {
                    eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {id}: {reason}");
                }
            }
        }
        // 열려 있는 화면의 구독은 새 세션의 되감기 열을 받는다
        match engine.replay(id) {
            Ok(events) => {
                if let Some(entry) = engine.entry_mut(id) {
                    entry.send_replay(&events);
                }
            }
            Err(_) => eprintln!("[b-studio] 다시 켠 세션 {id}의 되감기 열을 만들지 못해 듣는 쪽에 보내지 못했습니다"),
        }
        Some(match engine.get(id) {
            Some(entry) => json_body(202, json_out::stringify(entry.snapshot())),
            None => error_json(404, NOT_FOUND),
        })
    })();
    let Some(response) = swapped else {
        destroy_new(&config, &created, id).await;
        return error_json(409, "이어서 작업하는 사이 세션이 바뀌어 이어서 작업하지 않았습니다");
    };
    // 이미 시작한 옛 저장 쓰기가 새 저장보다 늦게 끝나 덮지 않게 기다린다(바꿔 끼운 뒤의 새 옛 쓰기는 `persist_now`가 쓰지 않는다)
    let quiet = old.clone();
    let _ = tokio::task::spawn_blocking(move || quiet.quiesce_persist()).await;
    app.spawn_resumed_boot(shared, id, &boot, config, start, ResumeInfo { head, discarded: discarded.files, backup });
    response
}
