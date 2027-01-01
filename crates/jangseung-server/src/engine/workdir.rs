//! 세션 폴더 만들기와 작업 복사본 준비, 그리고 그 되돌리기(⑤d-2, #1530, ADR-259). 옛 TS는 `sessions.ts`의 `createSession`(내 폴더 점유)과 `startSession`의
//! `validate_start`의 id 겹침 확인·`make_home`·`prepare_workdir` 콜백, 그리고 `runCreate`가 실패했을 때 세션 폴더를 지우는 일이다.
//!
//! `create_run`(ADR-263)이 `validate_start`·`prepare_workdir` 단계에서 부른다: 세션 폴더는 `run_create`가 만들므로 이미 만들어진 폴더 안의 준비만 `prepare_in_made_home`이 한다. 이 모듈은 부르는 쪽이 값을 주면 폴더를 만들고 결과를 돌려준다.
//!
//! 순서(Node와 같다)
//! 1. (내 폴더 방식만) `claim_local_folder`로 폴더를 점유한다(409). 점유는 세션이 등록될 때까지 부르는 쪽이 쥐고 있는다(`FolderClaim`을 놓으면 풀린다)
//! 2. `ensure_id_free`: 표에 같은 id가 있으면 500(만들지 않는다)
//! 3. `prepare_workdir`: 세션 폴더를 **배타적으로** 만들고(`jangseung_session::create::make_home`, 이미 있으면 만들지 않고 건드리지 않는다)
//!    복사본 방식은 git 저장소면 복제(`checkpoint_clone`)+생성 파일 덧씌우기, 아니면 복사(`workdir_files::copy_project`)+`init`,
//!    내 폴더 방식은 아무것도 복사하지 않고 세션 폴더 안의 `.git`에 체크포인트 저장소를 만든다
//! 4. 만드는 도중 실패하면 **이 호출이 만든 세션 폴더만** 지운다(`remove_workdir`). 원래 오류는 그대로 돌려주고 치우기 오류는 `undo_errors`에 모은다
//!
//! 지우는 코드다(AGENTS.md "지우는 코드"). 지우는 자리를 정하는 값은 프로젝트 id와 세션 id뿐이다(`session_dir`이 `<저장소>/<프로젝트>-<id>`를 만든다).
//! `remove_workdir`는 부르는 쪽이 준 경로를 믿지 않고 이 두 값으로 자리를 다시 정하며, 두 값의 꼴을 스스로 다시 확인한다. 지우기는 `remove_session_home`
//! (저장소 바로 아래 폴더인지, 이름이 이 세션 것인지, 링크가 아닌지, 내 폴더 세션이면 사용자 폴더가 그 안이 아닌지를 지우기 직전에 다시 본다)이 한다.
//! 그 자리가 링크로 바뀌었으면 링크 자리만 지운다(링크 너머는 열어 보지도 않는다). **내 폴더 방식은 사용자의 폴더를 지우지 않는다**: 지우는 것은 세션 폴더뿐이고
//! `remove_session_home`이 사용자 폴더가 세션 폴더 안이면 거부한다. 여러 번 불려도 같다(이미 없으면 성공).
//! 막는 쪽/여는 쪽: id·프로젝트 id의 꼴 확인과 `check_home`은 허용 목록(꼴에 맞는 것만 지운다)이다. 모르는 입력은 지우지 않는다.

use std::path::Path;
use std::sync::Arc;

use jangseung_io::checkpoint_clone::{self, Author, CloneOptions};
use jangseung_io::checkpoint_remote::{Fail, Hook};
use jangseung_session::create::{make_home, CreateInput};
use jangseung_session::lifecycle::remove_session_home;
use jangseung_session::registry::Registry;
use serde_json::{json, Value};

use super::table::Engine;
use super::workdir_files::{copy_project, generated_file_paths, overlay_generated_files, FileFailure};

/// 세션 id가 겹쳤을 때 Node가 던지는 글(500)
fn id_in_use_message(id: &str) -> String {
    format!("세션 id가 이미 쓰이고 있어 만들지 않았습니다: {id}")
}

#[derive(Debug, PartialEq, Eq)]
pub enum WorkdirFailure {
    /// Node와 같게 한다고 확신할 수 없다. 부르는 쪽이 501로 닫는다(이 경우에도 만든 것은 치웠다. `undo_errors`가 있으면 치우지 못한 것이다)
    Unknown { reason: String, undo_errors: Vec<(String, String)> },
    /// Node가 던지는 오류. `status`는 그 오류의 상태(Node의 `StudioError`; 그 밖의 오류는 500)
    Failed { status: u16, message: String, undo_errors: Vec<(String, String)> },
}

impl WorkdirFailure {
    fn failed(status: u16, message: impl Into<String>) -> Self {
        Self::Failed { status, message: message.into(), undo_errors: Vec::new() }
    }
    fn unknown(reason: impl Into<String>) -> Self {
        Self::Unknown { reason: reason.into(), undo_errors: Vec::new() }
    }
    fn with_undo(mut self, errors: Vec<(String, String)>) -> Self {
        match &mut self {
            Self::Unknown { undo_errors, .. } | Self::Failed { undo_errors, .. } => *undo_errors = errors,
        }
        self
    }
    pub fn undo_errors(&self) -> &[(String, String)] {
        match self {
            Self::Unknown { undo_errors, .. } | Self::Failed { undo_errors, .. } => undo_errors,
        }
    }
}

fn from_files(failure: FileFailure) -> WorkdirFailure {
    match failure {
        FileFailure::Unknown(reason) => WorkdirFailure::unknown(reason),
        FileFailure::Refused(message) => WorkdirFailure::failed(400, message),
        FileFailure::Failed(message) => WorkdirFailure::failed(500, message),
    }
}

/// 체크포인트 저장소의 실패. `CheckpointError`는 Node의 `errorResponse`가 400으로 답하고(`errors.ts`), 파일 입출력 오류(`Io`)는 일반 오류라 500이다.
/// 기준 사진(`create-success-failures`)이 처음 드러냈다: 위험한 저장소 설정으로 멈추면 Node는 400이다(ADR-263)
fn from_git(fail: Fail) -> WorkdirFailure {
    match fail {
        Fail::Checkpoint(message) => WorkdirFailure::failed(400, message),
        Fail::Io(message) => WorkdirFailure::failed(500, message),
        other => WorkdirFailure::failed(500, format!("작업 복사본을 준비하지 못했습니다: {other:?}")),
    }
}

/// 내 폴더 방식의 폴더 점유. 놓으면(`drop`) 풀린다. 세션이 등록될 때까지 쥐고 있는다(Node의 `createSession`이 `finally`에서 푼다)
pub struct FolderClaim<'a> {
    registry: &'a Registry,
    token: u64,
    root: String,
}

impl Drop for FolderClaim<'_> {
    fn drop(&mut self) {
        self.registry.release_claim(self.token);
    }
}

/// 내 폴더 세션이 쓸 폴더를 잡는다(`claimFolder`). 같은 폴더를 쓰는 실행 중 세션이나 점유가 있으면 409, 같은 폴더인지 알 수 없으면 409(막는 쪽)
pub fn claim_local_folder<'a>(registry: &'a Registry, source_root: &str) -> Result<FolderClaim<'a>, WorkdirFailure> {
    match registry.claim_folder(source_root, None) {
        Ok(token) => Ok(FolderClaim { registry, token, root: source_root.to_owned() }),
        Err(fail) => Err(WorkdirFailure::failed(fail.status, fail.message)),
    }
}

pub enum Workspace<'a> {
    /// 작업 복사본 방식
    Copy,
    /// 내 폴더 방식. 점유를 쥔 채로만 만들 수 있다(점유한 폴더와 `source_root`가 같아야 한다)
    Local(&'a FolderClaim<'a>),
}

pub struct WorkdirRequest<'a> {
    /// 세션 저장소(`sessionsRoot()`). 절대 경로
    pub sessions_root: &'a str,
    /// 프로젝트 id(`/^[a-z0-9][a-z0-9-]*$/`)
    pub project_id: &'a str,
    /// 세션 id(`new_session_id()`가 만든 8자리 16진수)
    pub session_id: &'a str,
    /// 프로젝트 원본 폴더(`findProject`가 찾은 `root`). 절대 경로
    pub source_root: &'a str,
    pub workspace: Workspace<'a>,
    /// 모노레포 하위 폴더 프로젝트(`studio.yaml`의 `repository.monorepo === true`)면 상위 저장소를 복제한다
    pub allow_subfolder: bool,
    /// git 실행 파일. 시험이 바꿔 끼운다(Node는 `PATH`의 `git`)
    pub git_bin: &'a str,
    /// 커밋 작성자(`gitAuthor()`). 없으면 기본 작성자
    pub author: Option<Author>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkdirKind {
    /// git 저장소를 복제했다
    Cloned,
    /// git 저장소가 아니라 복사했다
    Copied,
    /// 내 폴더 방식(복사하지 않았다)
    Local,
}

#[derive(Debug)]
pub struct Prepared {
    /// 세션 폴더(`<저장소>/<프로젝트>-<id>`)
    pub session_dir: String,
    /// 작업 폴더. 복사본 방식은 세션 폴더, 내 폴더 방식은 사용자 폴더(`source_root` 그대로)
    pub work_dir: String,
    /// 내 폴더 방식의 세션 상태 폴더(세션 폴더). 복사본 방식은 없다
    pub state_dir: Option<String>,
    pub kind: WorkdirKind,
    /// 세션 시작 체크포인트(`Checkpoint`의 JSON)
    pub first_checkpoint: Value,
    /// 원본 저장소의 커밋되지 않은 변경 수(복제했을 때만, 아니면 0)
    pub source_dirty_files: usize,
    /// 프로젝트 폴더(`CheckpointStore.projectRoot()`): 모노레포 하위 폴더 프로젝트면 저장소 루트 아래의 그 폴더
    pub project_root: String,
    /// 체크포인트 작성자: 만들 때 저장소 설정(`user.email`)에 넣은 값. 다시 열 때(`session_repo`) "우리 커밋"을 이 값으로 알아본다(#1815)
    pub author: Author,
}

/// 새 세션 id: `randomUUID().slice(0, 8)`(v4의 앞 8자리는 모두 무작위 16진수다)
pub fn new_session_id() -> Result<String, String> {
    use std::io::Read;
    let mut bytes = [0u8; 4];
    std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes)).map_err(|error| format!("무작위 값을 읽지 못했습니다: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// `gitAuthor()`: 이름과 이메일이 둘 다 JS `trim()`으로 비지 않을 때만
pub fn git_author(name: Option<&str>, email: Option<&str>) -> Option<Author> {
    let (name, email) = (jangseung_guard::js::trim(name?), jangseung_guard::js::trim(email?));
    (!name.is_empty() && !email.is_empty()).then(|| Author { name: name.to_owned(), email: email.to_owned() })
}

fn valid_project_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z' | b'0'..=b'9')) && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

fn valid_session_id(id: &str) -> bool {
    id.len() == 8 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 세션 폴더의 자리: `<저장소>/<프로젝트>-<id>`. 꼴이 맞지 않으면 없다(자리를 정하는 값은 이 둘뿐이다)
pub fn session_dir(sessions_root: &str, project_id: &str, session_id: &str) -> Option<String> {
    (valid_project_id(project_id) && valid_session_id(session_id) && Path::new(sessions_root).is_absolute() && !sessions_root.contains('\0'))
        .then(|| jangseung_guard::node_path::join(&[sessions_root, &format!("{project_id}-{session_id}")]))
}

/// 표에 같은 id의 세션(실행 중이든 보관이든)이 있으면 만들지 않는다(500). 아무것도 만들기 전에 본다
pub fn ensure_id_free(engine: &Engine, session_id: &str) -> Result<(), WorkdirFailure> {
    if engine.contains(session_id) {
        return Err(WorkdirFailure::failed(500, id_in_use_message(session_id)));
    }
    Ok(())
}

fn real_or_self(path: &str) -> std::path::PathBuf {
    // 아직 없는 자리는 있는 가장 가까운 조상의 실제 경로에 나머지를 붙인다
    let mut tail = Vec::new();
    let mut at = Path::new(path).to_path_buf();
    loop {
        if let Ok(real) = std::fs::canonicalize(&at) {
            return tail.iter().rev().fold(real, |acc, part: &std::ffi::OsString| acc.join(part));
        }
        match (at.file_name().map(|name| name.to_owned()), at.parent().map(Path::to_path_buf)) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                at = parent;
            }
            _ => return Path::new(path).to_path_buf(),
        }
    }
}

/// 아무것도 만들기 전에 Node와 같게 할 수 있는 입력인지 본다. 아니면 `Unknown`(만들지 않았다)
fn check_request(request: &WorkdirRequest) -> Result<(String, Option<String>), WorkdirFailure> {
    let Some(home) = session_dir(request.sessions_root, request.project_id, request.session_id) else {
        return Err(WorkdirFailure::unknown("세션 저장소·프로젝트 id·세션 id의 꼴을 확인하지 못했습니다"));
    };
    if !Path::new(request.source_root).is_absolute() || request.source_root.contains('\0') {
        return Err(WorkdirFailure::unknown("원본 폴더가 절대 경로가 아닙니다(Node는 작업 폴더 기준으로 읽는다)"));
    }
    match &request.workspace {
        Workspace::Local(claim) => {
            if claim.root != request.source_root {
                return Err(WorkdirFailure::unknown("점유한 폴더와 시작할 폴더가 다릅니다"));
            }
            Ok((home, Some(request.source_root.to_owned())))
        }
        Workspace::Copy => {
            // 복사 도중 세션 저장소가 원본 안이면 Node는 "자기 자신의 하위로 복사"로 멈춘다. 같은 글을 확신할 수 없다
            let (root, source) = (real_or_self(request.sessions_root), real_or_self(request.source_root));
            if root.starts_with(&source) {
                return Err(WorkdirFailure::unknown("세션 저장소가 원본 폴더 안에 있습니다"));
            }
            match std::fs::symlink_metadata(request.source_root) {
                Ok(meta) if meta.file_type().is_symlink() => return Err(WorkdirFailure::unknown("원본 폴더 자신이 링크입니다")),
                Ok(meta) if meta.is_dir() => {}
                _ => return Err(WorkdirFailure::unknown("원본 폴더를 폴더로 읽지 못했습니다")),
            }
            Ok((home, None))
        }
    }
}

/// 아무것도 만들기 전에 이 요청을 Node와 같게 할 수 있는지만 본다(디스크를 읽기만 한다). 세션 폴더 자리를 돌려준다. 아니면 `Unknown`(만들지 않았다)
pub fn precheck(request: &WorkdirRequest<'_>) -> Result<String, WorkdirFailure> {
    check_request(request).map(|(home, _)| home)
}

/// 세션 폴더가 **이미 만들어진 뒤**(`jangseung_session::create::run_create`의 `make_home`)의 작업 복사본 준비. 세션 폴더를 만들지도 지우지도 않는다:
/// 실패하면 부르는 쪽(`run_create`)이 이 호출이 만든 세션 폴더를 되돌린다. 입력 확인(`precheck`)은 여기서도 다시 한다
pub async fn prepare_in_made_home(request: &WorkdirRequest<'_>) -> Result<Prepared, WorkdirFailure> {
    let (home, _) = check_request(request)?;
    prepare_inside(request, &home).await
}

/// 세션 폴더를 만들고 작업 복사본을 준비한다. 실패하면 이 호출이 만든 세션 폴더를 지우고 원래 오류를 돌려준다.
/// 세션 폴더가 이미 있으면(다른 세션의 폴더일 수 있다) 만들지 않고 건드리지 않는다(500)
pub async fn prepare_workdir(request: WorkdirRequest<'_>) -> Result<Prepared, WorkdirFailure> {
    let (home, user_dir) = check_request(&request)?;
    {
        let (root, home, id, user) = (request.sessions_root.to_owned(), home.clone(), request.session_id.to_owned(), user_dir.clone());
        let made = tokio::task::spawn_blocking(move || make_home(&CreateInput { root: &root, home: &home, session_id: &id, user_dir: user.as_deref() }))
            .await
            .unwrap_or_else(|error| Err(format!("세션 폴더 만들기가 중단됐습니다: {error}")));
        // 만들지 못한 폴더(이미 있던 것 포함)는 이 호출의 것이 아니라 치우지 않는다
        made.map_err(|message| WorkdirFailure::failed(500, message))?;
    }
    match prepare_inside(&request, &home).await {
        Ok(prepared) => Ok(prepared),
        Err(failure) => {
            let undo = remove_workdir(request.sessions_root, request.project_id, request.session_id, user_dir.as_deref()).await;
            Err(failure.with_undo(undo))
        }
    }
}

pub(super) fn excluded_hook() -> Hook {
    Arc::new(|request: String| {
        Box::pin(async move {
            let parsed: Value = serde_json::from_str(&request).ok()?;
            if parsed.get("op").and_then(Value::as_str) != Some("excludedFiles") {
                return None;
            }
            let project_root = parsed.get("projectRoot").and_then(Value::as_str)?.to_owned();
            let files = tokio::task::spawn_blocking(move || generated_file_paths(&project_root)).await.ok()?.ok()?;
            Some(json!({ "ok": true, "files": files }).to_string())
        })
    })
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, FileFailure> + Send + 'static) -> Result<T, WorkdirFailure> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result.map_err(from_files),
        Err(error) => Err(WorkdirFailure::failed(500, format!("작업이 중단됐습니다: {error}"))),
    }
}

async fn prepare_inside(request: &WorkdirRequest<'_>, home: &str) -> Result<Prepared, WorkdirFailure> {
    let author = request.author.clone().unwrap_or_else(Author::default_author);
    let git_bin = request.git_bin;
    let source = request.source_root;
    if let Workspace::Local(_) = request.workspace {
        // 사용자의 폴더에서 바로 작업한다. 체크포인트 저장소는 사용자 폴더의 .git과 섞이지 않게 세션 폴더에 둔다
        let git_dir = jangseung_guard::node_path::join(&[home, ".git"]);
        let first = checkpoint_clone::init_checkpoint(git_bin, source, Some(&git_dir), &author, false, "세션 시작 (내 폴더)", None).await.map_err(from_git)?;
        return Ok(Prepared {
            session_dir: home.to_owned(),
            work_dir: source.to_owned(),
            state_dir: Some(home.to_owned()),
            kind: WorkdirKind::Local,
            first_checkpoint: first,
            source_dirty_files: 0,
            project_root: source.to_owned(),
            author,
        });
    }
    let branch = format!("b-studio/{}-{}", request.project_id, request.session_id);
    let info = checkpoint_clone::inspect_source(git_bin, source, request.allow_subfolder).await.map_err(from_git)?;
    if info.is_some() {
        let options = CloneOptions { git_bin, branch: &branch, author: &author, allow_subfolder: request.allow_subfolder, has_excluded_files: true };
        let cloned = checkpoint_clone::clone_source(source, home, &options, Some(excluded_hook())).await.map_err(from_git)?;
        // 폴더 열기로 등록한 프로젝트는 b-studio가 만든 설정 파일이 커밋돼 있지 않아 복제에 빠진다. 복사본에 넣고 추적에서 뺀다
        let (src, project, git_root) = (source.to_owned(), cloned.project_root.clone(), home.to_owned());
        blocking(move || overlay_generated_files(&src, &project, &git_root)).await?;
        let sha = cloned.start.get("sha").and_then(Value::as_str).unwrap_or("").to_owned();
        checkpoint_clone::refresh_excluded_snapshot(git_bin, home, &author, &sha, Some(excluded_hook())).await.map_err(from_git)?;
        return Ok(Prepared {
            session_dir: home.to_owned(),
            work_dir: home.to_owned(),
            state_dir: None,
            kind: WorkdirKind::Cloned,
            first_checkpoint: cloned.start,
            source_dirty_files: cloned.source.dirty_files,
            project_root: cloned.project_root,
            author,
        });
    }
    let (src, dest) = (source.to_owned(), home.to_owned());
    blocking(move || copy_project(&src, &dest)).await?;
    let first = checkpoint_clone::init_checkpoint(git_bin, home, None, &author, false, "세션 시작", None).await.map_err(from_git)?;
    Ok(Prepared { session_dir: home.to_owned(), work_dir: home.to_owned(), state_dir: None, kind: WorkdirKind::Copied, first_checkpoint: first, source_dirty_files: 0, project_root: home.to_owned(), author })
}

/// 이 세션의 세션 폴더를 지운다(되돌리기). 돌려주는 것은 치우지 못한 것(`remove_home`과 이유). 비어 있으면 깨끗하다.
/// 자리를 정하는 값은 프로젝트 id와 세션 id뿐이고, 둘의 꼴이 틀리면 아무것도 지우지 않고 그 사실을 돌려준다.
/// `user_dir`은 내 폴더 세션의 사용자 폴더다: 지우기 직전에 그것이 세션 폴더 안이면 거부한다. 여러 번·동시에 불려도 같다
pub async fn remove_workdir(sessions_root: &str, project_id: &str, session_id: &str, user_dir: Option<&str>) -> Vec<(String, String)> {
    let Some(home) = session_dir(sessions_root, project_id, session_id) else {
        return vec![("remove_home".to_owned(), "세션 저장소·프로젝트 id·세션 id의 꼴을 확인하지 못해 지우지 않았습니다".to_owned())];
    };
    let (root, id, user, path) = (sessions_root.to_owned(), session_id.to_owned(), user_dir.map(str::to_owned), home.clone());
    let removed = tokio::task::spawn_blocking(move || remove_home_checked(&root, &path, &id, user.as_deref())).await.unwrap_or_else(|error| Err(format!("세션 폴더 지우기가 중단됐습니다: {error}")));
    match removed {
        Ok(()) => Vec::new(),
        Err(reason) => vec![("remove_home".to_owned(), reason)],
    }
}

/// 세션 폴더 자리가 링크로 바뀌었으면 링크 자리만 지운다(`remove_file`은 링크를 따라가지 않는다). 폴더면 `remove_session_home`(확인 뒤 지우기)이다
fn remove_home_checked(root: &str, home: &str, session_id: &str, user_dir: Option<&str>) -> Result<(), String> {
    match std::fs::symlink_metadata(home) {
        Ok(meta) if meta.file_type().is_symlink() => return std::fs::remove_file(home).map_err(|error| format!("세션 폴더 자리의 링크를 지우지 못했습니다({home}): {error}")),
        _ => {}
    }
    remove_session_home(root, home, session_id, user_dir).map_err(|fail| fail.message)
}
