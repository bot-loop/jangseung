//! 실행 닫기의 되돌리기 순서 중 Git 쪽(H6a-2, ADR-298, #1659). `apps/studio/lib/server/sessions.ts`의 `revertRunDetailed`(2240)에서 DB 복원·서비스 다시 띄우기·`reverted` 이벤트를 뺀 나머지를 옮겼다:
//! 맞추기(`realignGit`, `allowUnwind:false`) → `plan_revert` → 문서 지키기 → 버리기 → 무시된 파일 알림 → `docs_checkpoint` → `remember_after_revert` → 둘째 맞추기 → 파일·패치·보관본 합치기 → 되돌린 파일에 studio.yaml이 있으면 갈아 끼우기.
//! 판정(`decide_realign`·`plan_revert`·`remember_after_revert`·`revert_tail`)은 `jangseung_session::git_realign`이 한다. 이 모듈은 **순서와 접착**이다. 효과는 `RevertEffects`(trait)이다:
//! 시험은 순서를 기록하는 효과를 끼우고, 엔진판(`EngineRevertEffects`)은 진짜 git(`checkpoint_remote::run`·`restore_remembered_head_with_sidecar`)과 a1의 훅 세트·가변 기억을 쓴다.
//! **어디에도 잇지 않았다.** 열기는 그대로 501이고 시험이 이 함수를 직접 부른다. 돌려주는 값(`Reverted`)은 a3(서비스 다시 띄우기·`reverted` 이벤트)와 a4(닫기 조립)가 이어 쓴다.
//!
//! # 함수를 부르는 자리마다 막는 쪽인가 여는 쪽인가
//! - 첫 `decide_realign`·`plan_revert`: **막는 쪽**. 맞추지 못했거나 알아보지 못하면 되돌리지 못한 것이다(`Err`). `NeedAncestor`(같은 브랜치에서 HEAD만 다름)는 조상을 읽어 다시 판정한다(읽지 못하면 거짓).
//!   되돌리기는 풀지 않으므로(`allow_unwind:false`) 조상이든 아니든 `Restore`다. 모르는 결정(`Unwind`)은 되돌리지 못한 것이다(`revert_realign`).
//! - 되돌린 뒤 `after_action`: **막는 쪽**. 끝 상태를 다시 읽지 못했거나 기억과 다르면 되돌리지 못한 것이다.
//! - 문서 지키기(`commit_docs`): **여는 쪽**(게이트 없이 커밋). 그래서 ① 읽기만 요청의 위반(`protect_docs=false`)에서는 열지 않고 ② 기억한 체크포인트(`expectedHead`)가 있고 HEAD가 그곳일 때만 연다
//!    (기억이 없으면 HEAD가 어디인지 모르니 열지 않는다) ③ 문서 경로는 `is_doc_checkpoint_path`(정확히 같은 모양만)로 고른다
//!    ④ 엔진판은 커밋 직전에 그 시점의 시크릿 선언(기억한 체크포인트의 커밋 판·생성 파일 스냅샷, 작업 복사본의 studio.yaml)이 **없음을 확인했을 때만** 연다(#1862). 선언 확인은 **막는 쪽**이다: 읽지 못함·링크·상한 초과·형식 오류는 선언이 있는 것으로 본다.
//! - 요구사항 문서 빼기: **막는 쪽**. 바뀐 `docs/requirements.md`는 게이트 없이 체크포인트로 남기지 않는다. 이름은 **넓게** 맞춘다(대소문자·유니코드 정규화·보이지 않는 문자·끝의 점·`..`·역슬래시, 알아볼 수 없는 이름 포함):
//!   넓게 맞출수록 문서 체크포인트로 가지 않고 보관본으로만 남는 파일이 늘 뿐이다. 보관본에는 모든 변경이 들어간다.
//! - `remember_after_revert`: **여는 쪽**. 이 컴퓨터 방식(엔진의 유일한 방식)에서는 만든 문서 체크포인트만 기억하고 지금 HEAD를 다시 읽어 기억하지 않는다(끼어든 커밋이 들어가지 않게).
//! - 둘째 맞추기: **막는 쪽**. `unrestorable`이면 되돌리기 실패다(끝까지 확인하지 못했으면 통과가 아니라 "모른다").
//! - 무시된 파일 알림(`ignored_changed_since`): 알림일 뿐이다. 읽지 못하면 알림만 생략한다(Node도 `.catch(() => [])`).
//!
//! # Node와 다르게 한 점
//! 1. **`docs/requirements.md`가 바뀐 채면 문서 지키기에서 그 파일만 뺀다**(사용자 결정 2026-12-05). Node는 `restoreForgedVerificationRecords`(ADR-157)로 위조된 검증 기록만 마지막 체크포인트 값으로 되돌려 쓰고 문서를 커밋한다.
//!    이 엔진에는 요구사항 id를 읽는 파서(zod 검증 포함)가 없어 위조를 가를 수 없으므로, 그 파일은 체크포인트로 남기지 않고 보관본으로만 남긴다(`discard`가 버린다). 알림 한 줄을 낸다.
//! 2. **기억한 Git이 없으면 문서를 지키지 않는다.** Node는 `expectedHead` 없이 문서를 커밋한다. HEAD가 어디인지 모르는 채로 게이트 없이 커밋하지 않는다. 보관본에는 남고 알림 한 줄을 낸다.
//! 3. **그 시점의 studio.yaml(작업 복사본·마지막 체크포인트)이 시크릿을 선언했거나 그 선언을 읽지 못하면 문서를 지키지 않는다**(#1862). 이 엔진은 시크릿 값을 쥐지 않아 문서에서 값을 찾을 수 없다.
//!    Node는 그 시점의 선언으로 값을 찾아 찾으면 되돌리기를 실패로 끝낸다. 이 엔진은 찾을 수 없으니 매번 실패로 끝내는 대신 다른 점 2와 같이 보관본으로만 남기고 알림 한 줄을 낸다(커밋하지 않는 쪽은 같다).
//! 4. 닫기에 쓰이지 않는 갈래를 옮기지 않았다: 풀기(`unwound`)는 되돌리기가 아니라 턴 끝·열기 앞 맞추기(`realign_git(allow_unwind:true)`, H6e-4)에서 쓴다, 컨테이너 방식의 다시 읽어 기억하기(`Reread`는 이 엔진에서 닿지 않으나 판정이 돌려주면 처리한다),
//!    DB 복원(켜기 거름이 `databases` 선언을 거절한다). 되돌리지 못했을 때의 `keepAgentChanges`는 닫기(`close_run`)가 한다(ADR-353).
//! 5. **내 폴더 방식에서 사용자 폴더 자리가 만들 때의 폴더가 아니면(링크·파일·없는 경로로 바뀜) git을 부르지 않고 실패로 돌려준다**(ADR-353). Node는 바뀐 자리를 그대로 작업 트리로 읽어
//!    링크 너머의 다른 폴더를 되돌리고 추적 안 된 파일을 지운다(보관본은 남긴다).
//!
//! # 내 폴더 방식(ADR-353)
//! 작업 트리는 사용자 폴더, 저장소는 세션 폴더의 `.git`이다(`LiveBoot::repo`). git을 부르는 모든 입력은 저장소 자리(`gitDir`)를 싣는다(`call`이 `checkpoint_commit::call_input`을 쓴다).
//! 버리기(`reset --hard`·`clean -fd`)가 지우는 범위는 Node와 같은 코드(`checkpoint_local`)다: 추적하는 파일은 마지막 체크포인트로, 체크포인트에 없는 추적 안 된 파일·폴더와 링크는 보관본을 남기고 지운다(링크는 링크 자체만).
//! 무시된(.gitignore) 파일, 사용자 폴더 맨 위의 `.git`(git이 늘 건너뛴다)은 지우지 않는다.
//!
//! # 끊기면 무엇이 남나
//! 단계마다 앞 단계의 결과를 되돌리지 않는다(Node와 같다). Future가 버려지거나 패닉하면 그 시점의 상태가 남는다: ① 문서 체크포인트를 만든 뒤·기억하기 전이면 HEAD가 기억과 달라 다음 실행 열기 앞의 맞추기가
//! 잡아 보관본을 남기고 기억한 체크포인트로 되돌린다(문서 체크포인트는 보관본에 남는다) ② 버리기가 끝난 뒤·기억하기 전이면 같은 이유로 맞추기가 잡는다. 어느 쪽도 파일을 조용히 잃지 않는다(보관본이 먼저다).

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use jangseung_guard::js::cmp_utf16;
use jangseung_guard::js_json::{object, JsValue};
use jangseung_session::json_text::parse_encoded;
use jangseung_guard::path_policy::canonical_project_path;
use jangseung_guard::requirements::REQUIREMENTS_FILE;
use jangseung_guard::workflow::{format_verify_trailer, is_doc_checkpoint_path};
use jangseung_io::checkpoint_local::restore_remembered_head_with_sidecar;
use jangseung_io::checkpoint_pending::pending_files;
use jangseung_io::checkpoint_remote::{run, Remembered, Repo};
use jangseung_io::spec_load::working_spec_secret_names;
use jangseung_session::git_realign::{
    after_action, db_restore_base, decide_realign, describe_restore_reason, plan_revert, remember_after_revert, revert_needs_realign, revert_tail, After, Aligned, Realign, RealignFacts, RealignStep, Reason, RememberAfter, RevertFacts,
    RevertPlan, RevertTail,
};
use jangseung_session::terminal_text::{git_realign_notice, git_realign_unrestorable_message};
use serde_json::{json, Value};

use super::boot_run::LiveBoot;
use super::checkpoint_hooks::{with_spec_guard, SpecStamp};
use super::cleanup::iso_now;
use super::create_reads::GitMemory;
use super::serve::{locked, Shared};
use super::session_effects::{emit_notice, schedule_persist};
use super::terminal_core::BoxFut;
use super::terminal_prompt::fail_text;
use super::terminal_verification::last_checkpoint_sha;
use super::workdir_files::SPEC_FILE;

/// 되돌릴 때 요구사항 문서를 체크포인트로 남기지 않고 보관본으로만 남겼다는 알림(사용자 결정 2026-12-05)
pub const REQUIREMENTS_KEPT_NOTICE: &str = "요구사항 문서는 검증 기록을 확인하지 못해 체크포인트로 남기지 않고 보관본으로만 남겼습니다.";
/// 기억한 Git이 없어 문서를 체크포인트로 지키지 못했다는 알림
pub const DOCS_KEPT_NO_MEMORY_NOTICE: &str = "기억한 Git 상태가 없어 바뀐 문서를 체크포인트로 남기지 않고 보관본으로만 남겼습니다.";
/// 그 시점의 studio.yaml이 시크릿을 선언했거나 그 선언을 확인하지 못해 문서를 체크포인트로 지키지 않았다는 알림(#1862). 서버 경로와 이름을 싣지 않는다(까닭은 서버 로그에)
pub const DOCS_KEPT_SECRETS_NOTICE: &str = "작업 복사본이나 마지막 체크포인트의 studio.yaml이 시크릿을 선언했거나 그 선언을 확인하지 못해, 바뀐 문서를 시크릿 검사 없이 체크포인트로 남기지 않고 보관본으로만 남겼습니다.";

/// 그 시점의 시크릿 선언이 있거나 확인하지 못해 출력에서 그 값을 가리지 못할 수 있다는 알림(#1879). 세션에 한 번 낸다. Node의 같은 알림과 같은 글이다. 서버 경로·이름·값을 싣지 않는다
pub const SECRETS_UNREDACTED_NOTICE: &str =
    "studio.yaml이 선언한 시크릿 중 확인하지 못한 것이 있어, 그 값은 화면·기록에서 가려지지 않을 수 있습니다. 확인할 때까지 바뀐 파일은 검증을 통과하지 못하고 체크포인트로 남지 않습니다(까닭은 서버 로그에 있습니다)";

/// 그 시점의 시크릿 선언이 있거나 확인하지 못했다(`secrets_undeclared_now`의 `Err`). 글(`Display`)은 까닭이고 서버 경로·이름이 들 수 있어 서버 로그에만 쓴다
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretsUnconfirmed {
    pub reason: String,
    /// 까닭이 작업 복사본 studio.yaml의 형식 오류 하나뿐이다(만들 때 쥔 시크릿이 없고 마지막 체크포인트는 선언이 없음을 확인했다)
    pub only_working_spec_invalid: bool,
}

impl SecretsUnconfirmed {
    fn plain(reason: String) -> Self {
        SecretsUnconfirmed { reason, only_working_spec_invalid: false }
    }
}

impl std::fmt::Display for SecretsUnconfirmed {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.reason)
    }
}

/// 작업 복사본 studio.yaml의 지문(#1879, Node `secretSpecStamp`). 링크 자신(lstat)과 가리키는 곳(stat)을 함께 본다. 읽지 못하면 그 까닭이 지문이다(던지지 않는다)
pub(super) async fn secret_spec_stamp(root: &str) -> String {
    use std::os::unix::fs::MetadataExt;
    let file = jangseung_guard::node_path::join(&[root, SPEC_FILE]);
    let describe = |read: std::io::Result<std::fs::Metadata>| match read {
        Ok(meta) => format!("{}:{}:{}:{}.{}:{}.{}", meta.dev(), meta.ino(), meta.size(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec()),
        Err(error) => format!("x:{:?}", error.kind()),
    };
    let link = describe(tokio::fs::symlink_metadata(&file).await);
    let target = describe(tokio::fs::metadata(&file).await);
    format!("{link}|{target}")
}

/// `root`의 studio.yaml 지문을 지금 읽는 함수(`SpecStamp`)
pub fn spec_stamp_reader(root: String) -> SpecStamp {
    Arc::new(move || {
        let root = root.clone();
        Box::pin(async move { secret_spec_stamp(&root).await })
    })
}

/// 무시된(.gitignore) 파일 알림의 글(`noticeIgnoredChanges`에 넘기는 글)
const IGNORED_NOTICE: &str = "되돌렸지만 무시된(.gitignore) 파일은 지우지 않아 남아 있습니다. 다음 검사에 영향을 줄 수 있으니 필요 없으면 지우세요";

/// `revertRunDetailed`의 옵션 중 이 조각이 쓰는 것. `cancelled`·`alsoRestart`의 내용은 서비스를 다시 띄우는 a3가 쓴다(여기서는 비었는지만 본다)
#[derive(Clone, Debug, Default)]
pub struct RevertOptions {
    /// 샌드박스를 한 번도 켜지 않은 세션
    pub host_only: bool,
    /// 읽기만 요청이 위반으로 닫히는 되돌리기(N13). 바뀐 문서도 위반이라 문서 체크포인트로 지키지 않는다
    pub read_only: bool,
    /// 미결 서비스처럼 파일이 없어도 다시 띄울 서비스(`alsoRestart`)
    pub also_restart: Vec<String>,
}

/// 되돌린 결과. a3·a4가 이어 쓴다
#[derive(Clone, Debug, PartialEq)]
pub struct Reverted {
    /// 되돌린 파일(첫 맞추기·버리기의 것에 둘째 맞추기의 것을 합쳐 UTF-16 순으로 정렬)
    pub files: Vec<String>,
    /// 되돌린 변경의 패치(첫 것에 둘째 맞추기의 것을 이은 글)
    pub patch: String,
    /// 보관본(`{id, createdAt, ...}`). 둘째 맞추기의 것이 있으면 그것이다
    pub backup: Option<Value>,
    /// 되돌리지 않고 문서 체크포인트로 남긴 파일(`keptDocs`)
    pub kept_docs: Vec<String>,
    /// DB를 건드렸는가. 이 엔진은 DB 복원을 하지 않으므로 늘 `false`다
    pub database_touched: bool,
    /// 다음에 할 일(`revertTail`). `Nothing`이면 이벤트도 서비스도 없다
    pub next: RevertTail,
}

/// HEAD와 브랜치(`headState`). 분리된 HEAD면 브랜치가 없다
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadState {
    pub head: String,
    pub branch: Option<String>,
}

/// 되돌리기·버리기가 낸 결과(`{files, patch, backup?}`)
#[derive(Clone, Debug, PartialEq)]
pub struct RestoreOutcome {
    pub files: Vec<String>,
    pub patch: String,
    pub backup: Option<Value>,
}

/// 되돌리기가 부르는 효과. 실패는 글로 돌려준다(Node가 던지는 자리)
pub trait RevertEffects: Send + Sync {
    /// 지금 기억한 Git(`session.git`). 호출마다 새로 읽는다(기억하기 뒤의 값을 둘째 맞추기가 본다)
    fn git_memory(&self) -> Option<GitMemory>;
    /// `session.snapshot.checkpoints[0].sha`. DB 복원 기준점이자 무시된 파일 알림의 기준이다
    fn last_checkpoint_sha(&self) -> Result<String, String>;
    /// `checkpoints.headState()`
    fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>>;
    /// `checkpoints.isAncestorOf(ancestor, descendant)`(같으면 참). 읽지 못하면 거짓이다: 거짓은 되돌리는 쪽이라 풀지 않는다
    fn is_ancestor<'a>(&'a self, ancestor: &'a str, descendant: &'a str) -> BoxFut<'a, bool>;
    /// `checkpoints.uncommitTo(sha)`: HEAD가 체크포인트의 자손일 때 그 뒤 커밋을 `reset --soft`로 풀어 변경으로 돌린다. 푼 커밋 수를 돌려준다
    fn uncommit_to<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<u64, String>>;
    /// `session.terminalNotes.push(note)`: 다음 요청의 에이전트에게 알리는 글
    fn push_note(&self, note: &str);
    /// `checkpoints.restoreRememberedHead(remembered)`: 보관본을 남기고 기억한 체크포인트로 되돌린다
    fn restore_remembered_head(&self, remembered: &GitMemory) -> BoxFut<'_, Result<RestoreOutcome, String>>;
    /// `checkpoints.pendingFiles()`
    fn pending_files(&self) -> BoxFut<'_, Result<Vec<String>, String>>;
    /// `checkpoints.commitPaths(paths, '지키기: …', undefined, { trailers: [docs], expectedHead })`. 바뀐 파일이 없으면 `None`
    fn commit_docs(&self, paths: &[String], expected_head: &str) -> BoxFut<'_, Result<Option<Value>, String>>;
    /// `checkpoints.discard()`
    fn discard(&self) -> BoxFut<'_, Result<RestoreOutcome, String>>;
    /// `checkpoints.ignoredChangedSince(sha)`
    fn ignored_changed_since(&self, sha: &str) -> BoxFut<'_, Result<Vec<String>, String>>;
    /// `emit(session, { type: 'notice', text, at })`
    fn notice(&self, text: &str);
    /// `session.snapshot.checkpoints = [docs, ...]` + `emit(session, { type: 'docs_checkpoint', checkpoint })`
    fn record_docs_checkpoint(&self, checkpoint: &Value) -> Result<(), String>;
    /// `rememberGit(session, created)`의 기억 갱신(저장 예약 포함). 인자는 `LiveBoot::remember_git`과 같다
    fn remember_git<'a>(&'a self, head: Option<&'a str>, branch: Option<&'a str>, created: Option<&'a str>) -> BoxFut<'a, ()>;
    /// `reloadSessionProject`. 못 읽으면 옛 값을 두고 알림을 낸다(`false`)
    fn reload_project(&self) -> BoxFut<'_, bool>;
    /// `pendingFilesCache.invalidate(id)`: 작업 복사본이 바뀌어 desk 목록이 기억한 바뀐 파일 수를 버린다(기다리지 않는다, #1895). 화면용 값이다
    fn invalidate_pending(&self) {}
    /// `pendingFilesCache.refresh(id)`(`rememberGit`의 앞): 기억을 버리고 새로 읽은 값이 들어올 때까지 기다린다. 상한(2초) 뒤에는 모름인 채로 풀리고 읽지 못해도 풀린다
    fn refresh_pending(&self) -> BoxFut<'_, ()> {
        Box::pin(async {})
    }
}

/// 맞춘 결과(`GitRealignment`)
#[derive(Debug)]
pub enum Realignment {
    Same,
    /// 에이전트가 만든 커밋 `count`개를 풀었다(`reset --soft`)
    Unwound(u64),
    /// 보관본을 남기고 기억한 체크포인트로 되돌렸다. `which`는 되돌린 까닭의 글
    Restored { which: String, outcome: RestoreOutcome },
    /// 되돌리지 못했다(끝 상태를 다시 읽어도 기억과 다르면 같다)
    Unrestorable { which: String, error: String },
}

impl Realignment {
    fn aligned(&self) -> Aligned {
        match self {
            Realignment::Same => Aligned::Same,
            Realignment::Unwound(_) => Aligned::Unwound,
            Realignment::Restored { .. } => Aligned::Restored,
            Realignment::Unrestorable { .. } => Aligned::Unrestorable,
        }
    }
}

/// 요구사항 문서의 이름을 넓게 맞춘다(**막는 쪽**). 알아볼 수 없는 이름·프로젝트 루트로 읽히는 이름도 맞는 것으로 본다(보관본으로만 남는 파일이 늘 뿐이다)
fn may_be_requirements_file(file: &str) -> bool {
    let Some(target) = canonical_project_path(REQUIREMENTS_FILE, true, true) else { return true };
    match canonical_project_path(file, true, true) {
        None => true,
        Some(key) => key.is_empty() || key == target,
    }
}

/// 풀고 나서 다시 읽은 끝 상태가 기억과 같은가. 읽지 못했으면 같지 않다(N14)
async fn aligned_after(fx: &dyn RevertEffects, remembered: &GitMemory) -> bool {
    let read = fx.head_state().await.ok();
    after_action(&remembered.last_checkpoint, &remembered.branch, read.as_ref().map(|state| (state.head.as_str(), state.branch.as_deref()))) == After::Aligned
}

/// `realignGit(session, remembered, { allowUnwind })`. `Err`는 HEAD·브랜치를 읽지 못했거나 풀지 못한 것이다(Node가 던지는 자리): 부르는 쪽이 닫는다.
///
/// **함수를 부르는 자리마다 막는 쪽인가 여는 쪽인가**
/// - 풀기(`allow_unwind`): 에이전트가 만든 커밋을 검증 대상으로 되돌린다. **여는 쪽이 될 수 있다**(그 커밋의 내용이 변경으로 남아 게이트를 지난다). 그래서 ① 같은 브랜치에서 ② 기억한 체크포인트가 HEAD의 조상일 때만 푼다
///   (`decide_realign`이 정한다. 조상 읽기가 실패하면 거짓이라 되돌린다). `uncommit_to`도 조상을 다시 본다. ③ 푼 뒤 끝 상태를 다시 읽어 기억과 같을 때만 받아들이고, 다르면 되돌리는 쪽으로 다시 맞춘다.
///   푸는 커밋의 작성자·트레일러는 버려진다. 내용은 `reset --soft`라 스테이징과 작업 트리에 그대로 남는다.
/// - 되돌리기: 막는 쪽. 되돌린 뒤에도 끝 상태가 기억과 다르면 `Unrestorable`이다.
pub async fn realign_git(fx: &dyn RevertEffects, remembered: &GitMemory, allow_unwind: bool) -> Result<Realignment, String> {
    let state = fx.head_state().await?;
    let facts = RealignFacts {
        remembered_head: &remembered.last_checkpoint,
        remembered_branch: &remembered.branch,
        head: &state.head,
        branch: state.branch.as_deref(),
        ancestor: None,
        allow_unwind,
    };
    let mut step = decide_realign(&facts);
    // 같은 브랜치에서 HEAD만 다를 때만 기억한 체크포인트가 HEAD의 조상인지 읽는다(풀지 않아도 되돌리는 까닭의 글이 달라 읽는다)
    if step == RealignStep::NeedAncestor {
        let ancestor = fx.is_ancestor(&remembered.last_checkpoint, &state.head).await;
        step = decide_realign(&RealignFacts { ancestor: Some(ancestor), ..facts });
    }
    let realign = match step {
        RealignStep::Done(realign) => realign,
        // 조상을 읽지 않았거나 읽어 주었는데도 또 읽으라고 하면 알아보지 못한 것이다. 되돌리는 쪽으로 닫는다
        RealignStep::NeedAncestor => Realign::Restore(Reason::Rewound),
    };
    let reason = match realign {
        Realign::Same => return Ok(Realignment::Same),
        Realign::Unwind => {
            // 풀었든 실패했든 작업 복사본이 바뀌었을 수 있다(Node `.finally(invalidate)`)
            let count = fx.uncommit_to(&remembered.last_checkpoint).await;
            fx.invalidate_pending();
            let count = count?;
            if aligned_after(fx, remembered).await {
                if count > 0 {
                    let text = format!("[jangseung] 작업 복사본에 jangseung이 만들지 않은 커밋 {count}개가 있어 풀었습니다. jangseung이 검증한 뒤 직접 커밋합니다.");
                    fx.notice(&text);
                    fx.push_note(&format!("{text} 터미널에서 git commit 하지 마세요 — jangseung이 커밋합니다."));
                }
                return Ok(Realignment::Unwound(count));
            }
            // 풀던 사이에 브랜치가 바뀌거나 커밋이 끼었다. 풀 수 없는 모양으로 보고 되돌린다
            Reason::MovedDuringAction
        }
        Realign::Restore(reason) => reason,
    };
    let which = describe_restore_reason(reason, state.branch.as_deref());
    let restored = fx.restore_remembered_head(remembered).await;
    // 되돌렸든 실패했든 작업 복사본이 바뀌었을 수 있다(Node `.finally(invalidate)`)
    fx.invalidate_pending();
    match restored {
        Ok(outcome) if aligned_after(fx, remembered).await => Ok(Realignment::Restored { which, outcome }),
        Ok(_) => Ok(Realignment::Unrestorable { which, error: "되돌린 뒤에도 HEAD·브랜치가 jangseung이 기억한 것과 다릅니다".to_owned() }),
        Err(error) => Ok(Realignment::Unrestorable { which, error }),
    }
}

/// `realignGitBeforeRun`: 요청을 시작하기 전에 작업 복사본의 Git을 기억한 곳에 맞춘다(풀기를 쓴다: 턴 사이에 끼운 커밋은 풀어 변경으로 돌린다).
/// 기억이 없으면 건너뛴다(Node와 같다). 되돌리지 못하면 `Err`(열지 않는다). 되돌렸으면 알림을 내고 다음 요청의 에이전트에게 알리는 글을 쌓는다. **막는 쪽**: 모르는 입력은 `Err`다
pub async fn realign_before_run(fx: &dyn RevertEffects) -> Result<(), String> {
    let Some(memory) = fx.git_memory() else { return Ok(()) };
    match realign_git(fx, &memory, true).await? {
        Realignment::Same | Realignment::Unwound(_) => Ok(()),
        Realignment::Unrestorable { which, error } => Err(git_realign_unrestorable_message(&which, &error)),
        Realignment::Restored { which, outcome } => {
            let backup_id = outcome.backup.as_ref().and_then(|backup| backup.get("id")).and_then(Value::as_str);
            let text = git_realign_notice(&which, outcome.files.len() as f64, backup_id);
            fx.notice(&text);
            fx.push_note(&text);
            Ok(())
        }
    }
}

/// `discardWorkingCopy`: 문서를 먼저 지키고(조건부) 남은 변경은 `discard`가 보관본을 남기고 버린다. 문서 체크포인트와 알림(버린 뒤에 낼 것)을 함께 돌려준다
pub(super) async fn discard_working_copy(fx: &dyn RevertEffects, memory: Option<&GitMemory>, protect_docs: bool) -> Result<(Option<Value>, RestoreOutcome, Vec<&'static str>), String> {
    let mut notices: Vec<&'static str> = Vec::new();
    let mut docs_checkpoint: Option<Value> = None;
    if protect_docs {
        let mut docs: Vec<String> = fx.pending_files().await?.into_iter().filter(|file| is_doc_checkpoint_path(file)).collect();
        let before = docs.len();
        docs.retain(|file| !may_be_requirements_file(file));
        if docs.len() != before {
            notices.push(REQUIREMENTS_KEPT_NOTICE);
        }
        if !docs.is_empty() {
            match memory {
                Some(memory) => docs_checkpoint = fx.commit_docs(&docs, &memory.last_checkpoint).await?,
                None => notices.push(DOCS_KEPT_NO_MEMORY_NOTICE),
            }
        }
    }
    let discarded = fx.discard().await?;
    Ok((docs_checkpoint, discarded, notices))
}

/// 되돌리기 안의 맞추기: 풀지 않는다(`allowUnwind:false`). 풀기가 나오면 알아보지 못한 결정이라 되돌리지 못한 것이다(**막는 쪽**)
async fn revert_realign(fx: &dyn RevertEffects, memory: &GitMemory) -> Result<Realignment, String> {
    Ok(match realign_git(fx, memory, false).await? {
        Realignment::Unwound(_) => Realignment::Unrestorable { which: String::new(), error: "맞추기의 결정을 알아보지 못해 되돌리지 못했습니다".to_owned() },
        other => other,
    })
}

/// `revertRunDetailed`의 Git 쪽(순서는 모듈 머리 주석)
pub async fn revert_run(fx: &dyn RevertEffects, options: &RevertOptions) -> Result<Reverted, String> {
    // 이 엔진은 이 컴퓨터 방식만 연다(`check_eligibility`가 컨테이너 방식을 거절한다): Git은 믿을 수 없는 쪽이다(`untrustedGit()`)
    const UNTRUSTED_GIT: bool = true;
    // 무시된 파일 알림의 기준이자 DB 복원 기준점: 문서를 지키기 전의 마지막 체크포인트(코어, ADR-018·ADR-131)
    let first_checkpoint = fx.last_checkpoint_sha()?;
    let restore_point = db_restore_base(&first_checkpoint, None).to_owned();

    let memory = fx.git_memory();
    let realigned = match (&memory, revert_needs_realign(UNTRUSTED_GIT, memory.is_some())) {
        (Some(memory), true) => revert_realign(fx, memory).await?,
        _ => Realignment::Same,
    };
    let plan = plan_revert(&RevertFacts { aligned: realigned.aligned(), read_only: options.read_only });
    let (docs_checkpoint, restored, notices) = match (plan, realigned) {
        (RevertPlan::Fail, Realignment::Unrestorable { error, .. }) => return Err(error),
        (RevertPlan::Fail, _) => return Err("되돌리기의 순서를 알아보지 못해 되돌리지 못했습니다".to_owned()),
        (RevertPlan::AlreadyRestored, Realignment::Restored { outcome: restored, .. }) => (None, restored, Vec::new()),
        (RevertPlan::AlreadyRestored, _) => return Err("되돌리기의 순서를 알아보지 못해 되돌리지 못했습니다".to_owned()),
        (RevertPlan::Discard { protect_docs }, _) => {
            let discarded = discard_working_copy(fx, memory.as_ref(), protect_docs).await;
            // 변경을 버렸으므로(버리다 실패했어도 일부 바뀌었을 수 있다) 기억한 바뀐 파일 수는 틀린 값이다(Node #1711)
            fx.invalidate_pending();
            discarded?
        }
    };
    let already_restored = matches!(plan, RevertPlan::AlreadyRestored);
    for text in notices {
        fx.notice(text);
    }
    // 알림일 뿐이다: 읽지 못하면 알리지 않는다
    if let Ok(files) = fx.ignored_changed_since(&restore_point).await {
        if !files.is_empty() {
            let shown = files.iter().take(20).cloned().collect::<Vec<_>>().join(", ");
            let more = if files.len() > 20 { format!(" 외 {}개", files.len() - 20) } else { String::new() };
            fx.notice(&format!("{IGNORED_NOTICE}: {shown}{more}"));
        }
    }
    let docs_sha = match &docs_checkpoint {
        Some(checkpoint) => {
            let sha = checkpoint.get("sha").and_then(Value::as_str).ok_or_else(|| "문서 체크포인트의 sha를 읽지 못했습니다".to_owned())?.to_owned();
            fx.record_docs_checkpoint(checkpoint)?;
            Some(sha)
        }
        None => None,
    };
    // 되돌리기가 남긴 HEAD를 다시 기억한다. 이 컴퓨터 방식에서는 만든 문서 체크포인트만 기억에 넣는다(끼어든 커밋이 들어가지 않게)
    match remember_after_revert(docs_sha.is_some(), UNTRUSTED_GIT) {
        RememberAfter::DocsCheckpoint => {
            // `rememberGit`의 앞: 기준이 바뀌었으니 바뀐 파일 수를 새로 읽은 값이 들어온 뒤에 이어 간다(상한 있음)
            fx.refresh_pending().await;
            let state = fx.head_state().await.ok();
            fx.remember_git(state.as_ref().map(|state| state.head.as_str()), state.as_ref().and_then(|state| state.branch.as_deref()), docs_sha.as_deref()).await;
        }
        RememberAfter::Reread => {
            fx.refresh_pending().await;
            let state = fx.head_state().await.ok();
            fx.remember_git(state.as_ref().map(|state| state.head.as_str()), state.as_ref().and_then(|state| state.branch.as_deref()), None).await;
        }
        RememberAfter::Keep => {}
    }
    // 버리는 사이에 커밋이 끼거나 브랜치가 바뀌었을 수 있다(N14). 끝 상태를 다시 읽어 기억과 다르면 기억한 체크포인트(문서 체크포인트를 남겼으면 그것)로 맞춘다
    let mut again: Option<RestoreOutcome> = None;
    if !already_restored {
        if let Some(memory) = fx.git_memory().filter(|_| UNTRUSTED_GIT) {
            match revert_realign(fx, &memory).await? {
                Realignment::Unrestorable { error, .. } => return Err(error),
                Realignment::Restored { outcome, .. } => again = Some(outcome),
                Realignment::Same | Realignment::Unwound(_) => {}
            }
        }
    }
    let (files, patch, backup) = match again {
        Some(again) => {
            let mut seen: HashSet<String> = HashSet::new();
            let mut merged: Vec<String> = restored.files.iter().chain(again.files.iter()).filter(|file| seen.insert((*file).clone())).cloned().collect();
            merged.sort_by(|a, b| cmp_utf16(a, b));
            (merged, format!("{}{}", restored.patch, again.patch), again.backup.or(restored.backup))
        }
        None => (restored.files, restored.patch, restored.backup),
    };
    let kept_docs: Vec<String> = docs_checkpoint
        .as_ref()
        .and_then(|checkpoint| checkpoint.get("files"))
        .and_then(Value::as_array)
        .map(|files| files.iter().filter_map(|file| file.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    // DB 복원은 하지 않는다(켜기 거름이 `databases` 선언을 거절한다): 건드린 DB는 없다
    let database_touched = false;
    let next = revert_tail(files.is_empty(), database_touched, options.also_restart.is_empty(), options.host_only);
    if next != RevertTail::Nothing && files.iter().any(|file| file == SPEC_FILE) {
        // 되돌린 파일에 studio.yaml(생성 파일 포함)이 있으면 서비스를 다시 띄우기 전에 project를 다시 읽는다. 못 읽으면 효과가 알린다
        fx.reload_project().await;
    }
    Ok(Reverted { files, patch, backup, kept_docs, database_touched, next })
}

// ───────────────────────── 엔진 연결 ─────────────────────────

/// 진짜 세션의 되돌리기 효과. 작업 복사본(`boot.state_dir()`)의 Git을 a1의 훅 세트·합성 되돌리기로 연다
pub struct EngineRevertEffects {
    boot: Arc<LiveBoot>,
    shared: Shared,
    id: String,
}

/// `commitPaths`의 `tempIndexId`: 같은 프로세스 안에서 겹치지 않는 이름이다(인덱스 파일 이름에 프로세스 번호가 따로 붙는다)
pub(super) fn temp_index_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("revert-{}", NEXT.fetch_add(1, Ordering::SeqCst))
}

/// `checkpoint_remote::run`의 답에서 값을 꺼낸다. 실패는 Node가 던지던 오류의 글로 바꾼다
fn answer_value(op: &str, answer: &str) -> Result<Value, String> {
    let parsed: Value = serde_json::from_str(answer).map_err(|_| format!("{op}의 답을 해석하지 못했습니다"))?;
    if parsed.get("ok").and_then(Value::as_bool) == Some(true) {
        return parsed.get("value").cloned().ok_or_else(|| format!("{op}의 답에 값이 없습니다"));
    }
    let message = parsed.get("message").and_then(Value::as_str);
    Err(match parsed.get("kind").and_then(Value::as_str) {
        Some("head_moved") => format!(
            "HEAD가 기억한 곳({})에서 움직였습니다({}). 체크포인트를 남기지 않았습니다",
            parsed.get("expected").and_then(Value::as_str).unwrap_or("?"),
            parsed.get("actual").and_then(Value::as_str).unwrap_or("?")
        ),
        Some("hook") => format!("{op}의 훅이 답하지 못했습니다"),
        Some("conflict") => format!("{op}에서 충돌이 났습니다"),
        Some("staged_mismatch") => format!("{op}에서 스테이징된 변경이 기대와 다릅니다"),
        _ => message.map_or_else(|| format!("{op}를 하지 못했습니다"), str::to_owned),
    })
}

fn outcome_of(value: &Value) -> Result<RestoreOutcome, String> {
    let files = value
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| "되돌린 파일 목록을 읽지 못했습니다".to_owned())?
        .iter()
        .map(|file| file.as_str().map(str::to_owned).ok_or_else(|| "되돌린 파일 이름을 읽지 못했습니다".to_owned()))
        .collect::<Result<Vec<_>, _>>()?;
    let patch = value.get("patch").and_then(Value::as_str).ok_or_else(|| "되돌린 변경의 패치를 읽지 못했습니다".to_owned())?.to_owned();
    let backup = value.get("backup").filter(|backup| !backup.is_null()).cloned();
    Ok(RestoreOutcome { files, patch, backup })
}

impl EngineRevertEffects {
    pub fn new(boot: Arc<LiveBoot>, shared: Shared, id: &str) -> Self {
        EngineRevertEffects { boot, shared, id: id.to_owned() }
    }

    /// 그 시점에 시크릿 선언이 없음을 확인한다(#1862·#1879): 만들 때 쥔 시크릿(`has_secrets`), 체크포인트(`sha`)의 커밋 판과 생성 파일 스냅샷(#1859의 `checkpoint_declares_no_secrets`), 작업 복사본의 지금 studio.yaml.
    /// **막는 쪽**이다: 하나라도 선언했거나 읽지 못하면 `Err`(까닭은 서버 경로가 들 수 있어 서버 로그에만 쓴다). 이 엔진은 시크릿 값을 쥐지 않아 값으로 찾을 수 없으므로 선언이 있으면 확인하지 못한 것이다.
    /// `only_working_spec_invalid`는 까닭이 작업 복사본 studio.yaml의 형식 오류 하나뿐일 때만 참이다(앞의 둘은 선언이 없음을 확인했다). 게이트의 누출 검사만 이 값을 읽는다(ADR-356)
    pub(super) async fn secrets_undeclared_now(&self, sha: &str) -> Result<(), SecretsUnconfirmed> {
        if self.boot.has_secrets() {
            return Err(SecretsUnconfirmed::plain("세션이 만들 때 시크릿 값을 받았습니다".to_owned()));
        }
        super::resume_run::checkpoint_declares_no_secrets(self, sha).await.map_err(SecretsUnconfirmed::plain)?;
        let root = self.boot.project().prop("root").and_then(JsValue::as_str).map(str::to_owned).ok_or_else(|| SecretsUnconfirmed::plain("세션의 프로젝트 폴더를 알 수 없습니다".to_owned()))?;
        let names = working_spec_secret_names(&root)
            .await
            .map_err(|error| SecretsUnconfirmed { reason: format!("작업 복사본의 {SPEC_FILE}: {}", error.failure().message), only_working_spec_invalid: error.is_invalid() })?;
        if names.is_empty() {
            Ok(())
        } else {
            Err(SecretsUnconfirmed::plain(format!("작업 복사본의 {SPEC_FILE}이 시크릿을 선언합니다: {}", names.join(", "))))
        }
    }

    /// 그 시점의 시크릿 선언을 다시 확인하고(`secrets_undeclared_now`), 확인하지 못했으면 까닭을 서버 로그에 쓰고 세션에 가림 알림을 **한 번** 낸다(#1879, Node `refreshSessionSecrets`).
    /// 이 엔진은 값을 쥐지 않아 출력에서 그 값을 가릴 수 없다. 다시 확인되면(선언이 사라지면) 알림 표시를 푼다. `sha`가 없으면(기억한 Git이 없음) 확인하지 못한 것이다
    pub(super) async fn check_secrets_now(&self, sha: Option<&str>) -> Result<(), SecretsUnconfirmed> {
        let checked = match sha.filter(|sha| !sha.is_empty()) {
            Some(sha) => self.secrets_undeclared_now(sha).await,
            None => Err(SecretsUnconfirmed::plain("기억한 Git이 없어 마지막 체크포인트를 알 수 없습니다".to_owned())),
        };
        match &checked {
            Ok(()) => {
                self.boot.set_secrets_unredacted_noticed(false);
            }
            Err(unconfirmed) => {
                eprintln!("[b-studio] 세션 {}의 시크릿 선언을 확인하지 못했습니다: {}", self.id, unconfirmed.reason);
                if !self.boot.set_secrets_unredacted_noticed(true) {
                    self.notice(SECRETS_UNREDACTED_NOTICE);
                }
            }
        }
        checked
    }

    /// 작업 복사본 studio.yaml의 지문이 마지막으로 다시 읽은 뒤 바뀌었으면 그 시점의 선언을 다시 확인한다(#1879, Node `refreshSessionSecretsIfSpecChanged`).
    /// 훅(쓰기 직전·도구 호출·턴 끝·턴 실패·지켜보기 훅)이 부른다. 바뀌지 않았으면 파일 상태 두 번만 본다. 지문은 읽기 전에 잡는다(읽는 동안 바뀌었으면 다음 훅이 다시 읽는다).
    /// 알림만 낸다(막지도 열지도 않는다): 막는 판정은 게이트의 누출 검사와 체크포인트가 그때 다시 확인한다
    pub(super) async fn refresh_secrets_if_spec_changed(&self) {
        let Some(root) = self.boot.project().prop("root").and_then(JsValue::as_str).map(str::to_owned) else { return };
        let stamp = secret_spec_stamp(&root).await;
        if self.boot.secret_spec_stamp().as_deref() == Some(stamp.as_str()) {
            return;
        }
        let sha = RevertEffects::last_checkpoint_sha(self).ok();
        // 결과는 버린다: 확인하지 못했으면 `check_secrets_now`가 서버 로그와 세션 알림을 남긴다
        let _ = self.check_secrets_now(sha.as_deref()).await;
        self.boot.set_secret_spec_stamp(stamp);
    }

    /// 시크릿 선언을 읽기 **전에** 작업 복사본 studio.yaml의 지문을 잡고, 커밋 직전에 같은 파일의 지문을 다시 읽는 함수를 함께 돌려준다(#1879).
    /// 찾기를 만든 쪽과 커밋 직전에 확인하는 쪽이 같은 경로(프로젝트 폴더의 `studio.yaml`, 링크 자신과 가리키는 곳)를 같은 규칙으로 읽는다.
    /// 프로젝트 폴더를 알 수 없으면 확인할 수 없으니 `Err`다(막는 쪽)
    pub async fn spec_basis(&self) -> Result<(String, SpecStamp), String> {
        let root = self.boot.project().prop("root").and_then(JsValue::as_str).map(str::to_owned).ok_or_else(|| "세션의 프로젝트 폴더를 알 수 없습니다".to_owned())?;
        let expected = secret_spec_stamp(&root).await;
        Ok((expected, spec_stamp_reader(root)))
    }

    /// `call`과 같되 커밋 직전에 `expected`(`spec_basis`가 읽기 전에 잡은 지문)가 그대로인지 묻게 한다(`hasBeforeCommit`, #1879). 다르면 `BASIS_CHANGED_REFUSED`로 실패한다
    pub(super) async fn call_guarded(&self, op: &str, mut extra: Value, expected: String, stamp: SpecStamp) -> Result<Value, String> {
        if let Some(object) = extra.as_object_mut() {
            object.insert("hasBeforeCommit".to_owned(), Value::Bool(true));
        }
        let mut repo = self.repo();
        repo.hook = repo.hook.take().map(|hook| with_spec_guard(hook, expected, stamp));
        let input = super::checkpoint_commit::call_input(&repo, extra);
        answer_value(op, &run(op, &input.to_string(), repo.hook.clone()).await)
    }

    /// 문서 지키기의 커밋(`commit_docs`의 본체). `expected`는 시크릿 선언을 읽기 전에 잡은 studio.yaml의 지문이다(`spec_basis`, #1879)
    pub async fn commit_docs_with_basis(&self, paths: &[String], expected_head: &str, expected: String, stamp: SpecStamp) -> Result<Option<Value>, String> {
        // 이 엔진은 시크릿 값을 쥐지 않아 문서에서 값을 찾을 수 없다. 켜기 거름은 만들 때·다시 켤 때만 보므로 세션 중에 선언이 들어올 수 있다(#1862):
        // 그 시점에 선언이 있거나 확인하지 못하면 커밋하지 않는다. 남길 문서가 없던 것처럼 돌려주면 버리기가 보관본을 남기고 버린다.
        // 그 앞에 HEAD가 기억한 곳인지 먼저 본다: 움직였으면 지금처럼 실패다(이 확인이 버리기로 가는 길을 열지 않는다). 커밋 안에서도 다시 본다
        self.guard()?;
        let state = self.head_state().await?;
        if state.head != expected_head {
            return Err(format!("HEAD가 기억한 곳({expected_head})에서 움직였습니다({}). 체크포인트를 남기지 않았습니다", state.head));
        }
        if let Err(reason) = self.secrets_undeclared_now(&expected_head).await {
            eprintln!("[b-studio] 세션 {}의 바뀐 문서를 체크포인트로 남기지 않았습니다: {reason}", self.id);
            self.notice(DOCS_KEPT_SECRETS_NOTICE);
            return Ok(None);
        }
        // 위에서 선언이 없음을 확인했다(가릴 값이 없다). 쥔 세션이면 훅 세트가 답하지 않아 커밋이 실패한다
        let value = self
            .call_guarded(
                "commitPaths",
                json!({
                    "paths": paths,
                    "message": "지키기: 되돌리기 전에 문서를 체크포인트로 남긴다",
                    "trailers": [format_verify_trailer("docs")],
                    "expectedHead": expected_head,
                    "hasFindSecrets": false,
                    "tempIndexId": temp_index_id(),
                }),
                expected,
                stamp,
            )
            .await?;
        Ok((!value.is_null()).then_some(value))
    }

    /// 체크포인트 저장소(`session.checkpoints`): 작업 복사본의 Git + a1의 훅 세트
    pub(super) fn repo(&self) -> Repo {
        let mut repo = self.boot.repo();
        repo.hook = Some(self.boot.checkpoint_hook(None));
        repo
    }

    /// `checkpoint_remote::run`의 입력 앞부분(저장소 정보)에 `extra`를 얹는다. 저장소 정보는 체크포인트 저장의 것과 같은 함수로 만든다(`checkpoint_commit::call_input`):
    /// 내 폴더 방식의 저장소 자리(`gitDir`, 세션 폴더의 `.git`)가 빠지면 git이 사용자 폴더의 `.git`을 저장소로 읽어 **사용자 저장소를 되돌리고 추적 안 된 파일을 지운다**(ADR-353, 트러블슈팅 1050)
    pub(super) async fn call(&self, op: &str, extra: Value) -> Result<Value, String> {
        let repo = self.repo();
        let input = super::checkpoint_commit::call_input(&repo, extra);
        answer_value(op, &run(op, &input.to_string(), repo.hook.clone()).await)
    }

    /// 사용자 폴더를 git으로 건드리기 전에 그 자리가 만들 때의 폴더인지 본다(내 폴더 방식만, 작업 복사본 방식은 늘 통과). **막는 쪽**이다(`LiveBoot::local_folder_unchanged`)
    fn guard(&self) -> Result<(), String> {
        self.boot.local_folder_unchanged()
    }
}

impl RevertEffects for EngineRevertEffects {
    fn git_memory(&self) -> Option<GitMemory> {
        self.boot.git_memory()
    }

    fn last_checkpoint_sha(&self) -> Result<String, String> {
        let read = locked(&self.shared).get(&self.id).map(|entry| last_checkpoint_sha(entry.snapshot())).ok_or_else(|| "세션 스냅샷을 읽지 못했습니다".to_owned())??;
        read.ok_or_else(|| "세션 스냅샷에 체크포인트가 없습니다".to_owned())
    }

    fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>> {
        Box::pin(async move {
            self.guard()?;
            let state = self.repo().head_state_value().await.map_err(|fail| format!("작업 복사본의 HEAD·브랜치를 읽지 못했습니다: {}", fail_text(&fail)))?;
            let head = state.get("head").and_then(Value::as_str).ok_or_else(|| "작업 복사본의 HEAD를 읽지 못했습니다".to_owned())?.to_owned();
            Ok(HeadState { head, branch: state.get("branch").and_then(Value::as_str).map(str::to_owned) })
        })
    }

    fn restore_remembered_head(&self, remembered: &GitMemory) -> BoxFut<'_, Result<RestoreOutcome, String>> {
        let remembered = Remembered { branch: remembered.branch.clone(), last_checkpoint: remembered.last_checkpoint.clone(), origin_url: remembered.origin_url.clone() };
        Box::pin(async move {
            self.guard()?;
            let mut repo = self.repo();
            let value = restore_remembered_head_with_sidecar(&mut repo, &remembered).await.map_err(|fail| fail_text(&fail))?;
            outcome_of(&value)
        })
    }

    fn is_ancestor<'a>(&'a self, ancestor: &'a str, descendant: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async move {
            // 읽지 못하거나 알아볼 수 없는 답은 거짓이다(거짓은 되돌리는 쪽)
            matches!(self.call("isAncestor", json!({ "ancestor": ancestor, "descendant": descendant })).await, Ok(Value::Bool(true)))
        })
    }

    fn uncommit_to<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<u64, String>> {
        Box::pin(async move {
            self.guard()?;
            let value = self.call("uncommitTo", json!({ "sha": sha })).await?;
            // 푼 커밋 수. 숫자가 아니거나 음수·소수면 알아보지 못한 답이다(풀었는지 모르니 Err로 닫는다)
            match value.as_f64() {
                Some(count) if count >= 0.0 && count.fract() == 0.0 && count < 1e15 => Ok(count as u64),
                _ => Err("푼 커밋 수를 읽지 못했습니다".to_owned()),
            }
        })
    }

    fn push_note(&self, note: &str) {
        self.boot.push_terminal_note(note);
    }

    fn pending_files(&self) -> BoxFut<'_, Result<Vec<String>, String>> {
        Box::pin(async move {
            self.guard()?;
            let mut repo = self.repo();
            pending_files(&mut repo).await.map_err(|fail| fail_text(&fail))
        })
    }

    fn commit_docs(&self, paths: &[String], expected_head: &str) -> BoxFut<'_, Result<Option<Value>, String>> {
        let (paths, expected_head) = (paths.to_vec(), expected_head.to_owned());
        Box::pin(async move {
            // 선언을 읽기 전에 지문을 잡고, 커밋 직전에 같은 지문인지 다시 본다(#1879). 지문을 잡지 못하면 커밋하지 않는다(막는 쪽)
            // 프로젝트 폴더를 알 수 없으면 선언을 확인할 수 없는 것과 같다(`secrets_undeclared_now`와 같은 닫는 쪽: 커밋하지 않고 보관본으로만 남긴다)
            let (expected, stamp) = match self.spec_basis().await {
                Ok(basis) => basis,
                Err(reason) => {
                    eprintln!("[b-studio] 세션 {}의 바뀐 문서를 체크포인트로 남기지 않았습니다: {reason}", self.id);
                    self.notice(DOCS_KEPT_SECRETS_NOTICE);
                    return Ok(None);
                }
            };
            self.commit_docs_with_basis(&paths, &expected_head, expected, stamp).await
        })
    }

    fn discard(&self) -> BoxFut<'_, Result<RestoreOutcome, String>> {
        Box::pin(async move {
            self.guard()?;
            outcome_of(&self.call("discard", json!({})).await?)
        })
    }

    fn ignored_changed_since(&self, sha: &str) -> BoxFut<'_, Result<Vec<String>, String>> {
        let sha = sha.to_owned();
        Box::pin(async move {
            let value = self.call("ignoredChangedSince", json!({ "sha": sha })).await?;
            let files = value.as_array().ok_or_else(|| "무시된 파일 목록의 꼴이 올바르지 않습니다".to_owned())?;
            files.iter().map(|file| file.as_str().map(str::to_owned).ok_or_else(|| "무시된 파일 이름을 읽지 못했습니다".to_owned())).collect()
        })
    }

    fn notice(&self, text: &str) {
        if let Err(reason) = emit_notice(&self.shared, &self.id, text) {
            eprintln!("[b-studio] 세션 {}의 알림을 기록하지 못했습니다: {reason}", self.id);
        }
    }

    fn record_docs_checkpoint(&self, checkpoint: &Value) -> Result<(), String> {
        let value = parse_encoded(&checkpoint.to_string()).map_err(|_| "문서 체크포인트를 읽지 못했습니다".to_owned())?;
        let at = iso_now();
        {
            let mut table = locked(&self.shared);
            let entry = table.entry_mut(&self.id).ok_or_else(|| "세션이 표에 없습니다".to_owned())?;
            let JsValue::Obj(snapshot) = entry.snapshot_mut() else { return Err("세션 스냅샷을 읽지 못했습니다".to_owned()) };
            let mut list = vec![value.clone()];
            match snapshot.get("checkpoints") {
                Some(JsValue::Arr(old)) => list.extend(old.iter().cloned()),
                _ => return Err("세션 스냅샷의 checkpoints를 읽지 못했습니다".to_owned()),
            }
            snapshot.set("checkpoints", JsValue::Arr(list));
            let event = object(vec![("type", Some(JsValue::str("docs_checkpoint"))), ("checkpoint", Some(value))]);
            entry.emit_event(&event, at)?;
        }
        // 스냅샷이 바뀌었다: 저장을 예약한다(`emit`이 하던 일)
        drop(schedule_persist(&self.boot, &self.shared, &self.id));
        Ok(())
    }

    fn remember_git<'a>(&'a self, head: Option<&'a str>, branch: Option<&'a str>, created: Option<&'a str>) -> BoxFut<'a, ()> {
        Box::pin(async move {
            let done = self.boot.remember_git(&self.shared, &self.id, head, branch, created);
            if let Some(persist) = done.persist {
                if let Err(reason) = persist.await {
                    eprintln!("[b-studio] 세션 {}의 저장 작업이 끝나지 못했습니다: {reason}", self.id);
                }
            }
        })
    }

    fn reload_project(&self) -> BoxFut<'_, bool> {
        Box::pin(async move { self.boot.reload_project(&self.shared, &self.id).await })
    }

    fn invalidate_pending(&self) {
        super::agents_pending::of(&self.shared).invalidate(&self.id, &self.shared);
    }

    fn refresh_pending(&self) -> BoxFut<'_, ()> {
        Box::pin(async move {
            let cache = super::agents_pending::of(&self.shared);
            cache.refresh(&self.id, &self.shared).await;
        })
    }
}

#[cfg(test)]
#[path = "close_revert_tests.rs"]
mod tests;
