//! 폴더를 프로젝트로 등록하고, 빼고, 다시 잇는 일(`apps/studio/lib/server/project-registry.ts`·`project-admin.ts`)을 Node와 같은 답과 같은 파일로 옮긴 것(#1300 ①).
//!
//! 디스크를 바꾸는 자리는 넷이다: 프로젝트 폴더의 제안 파일, 그 폴더의 `.git/info/exclude`, 등록 파일, 서비스 선택 파일. 이 모듈의 검사는 모두 **막는 쪽**이다.
//! - 등록 파일을 읽지 못하면 아무것도 쓰지 않는다. 빈 목록으로 보고 덮어쓰면 등록이 모두 사라진다. 모르는 항목과 필드는 그대로 남긴다.
//! - 사용자가 만든 studio.yaml은 덮어쓰지 않는다.
//! - 쓸 자리가 일반 파일이 아니면 하나도 쓰지 않고 400으로 답한다. 자리를 본 뒤에 바뀌어도 링크를 따라가지 않는다(`O_NOFOLLOW`). Node와 같은 규칙이다.
//! - 등록 파일의 읽기-고치기-쓰기는 이 프로세스 안에서 한 줄로 선다(`EngineApp::registry_queue`).
use std::collections::HashSet;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use jangseung_guard::js;
use jangseung_guard::js_json::{object, stringify_indent, JsObject, JsValue};
use jangseung_guard::node_path;
use jangseung_io::spec_load::load_project;
use jangseung_io::workspace_io;
use jangseung_session::json_text::{parse_encoded, ReadFail};
use sha2::{Digest, Sha256};

use jangseung_session::store::sync_content;
use super::cleanup::iso_now;
use super::create_reads::projects_state_dir;
use super::json_out::write_str;
use super::project_detect::{detect, text_of, with_workspace, Detection, GENERATED_DOCKERFILE, SPEC_FILE};
use super::project_files::{generate, GeneratedFile};
use super::project_fs::{ensure_plain, node_error, node_error_named, uv_error, Halt, Look};
use super::projects::{self, project_id, read_registry, registry_path, spec_error_text};
use super::serve::{locked, EngineApp, Shared, State};

/// 등록 파일의 상한. 정상 파일은 등록한 폴더 수 × 수백 바이트다
const MAX_REGISTRY_BYTES: u64 = 4 * 1024 * 1024;

const NO_PROJECT: &str = "프로젝트를 찾을 수 없습니다";

// ───────────────────────── 제안 ─────────────────────────

/// `FolderProposal`
pub(super) struct Proposal {
    detection: Detection,
    files: Vec<GeneratedFile>,
    registered_id: Option<String>,
}

impl Proposal {
    pub fn to_value(&self) -> JsValue {
        object(vec![
            ("detection", Some(self.detection.to_value())),
            ("files", Some(JsValue::Arr(self.files.iter().map(GeneratedFile::to_value).collect()))),
            ("registeredId", self.registered_id.as_ref().map(JsValue::str)),
        ])
    }
}

/// `proposeFolder(folder, file, { workspace })`: 무엇을 할지 보여 준다. 쓰지 않는다
pub(super) async fn propose(app: &EngineApp, folder: &str, workspace: Option<Vec<String>>) -> Result<Proposal, Halt> {
    let file = registry_path(app.env()).map_err(Halt::Unknown)?;
    let folder = folder.to_owned();
    let detection = blocking(move || {
        let found = detect(&folder)?;
        match workspace {
            Some(test) => with_workspace(found, &test),
            None => Ok(found),
        }
    })
    .await?;
    // 목록을 보여 주는 읽기: 깨진 등록 파일은 빈 목록이다
    let registry = read_registry(&file).await.map_err(Halt::Unknown)?;
    let registered_id = registry.into_iter().find(|entry| entry.path == detection.folder).map(|entry| entry.id);
    let proposal = Proposal { files: generate(&detection), detection, registered_id };
    // 쓰기 전에 거른다: 등록과 다시 잇기도 이 제안을 쓴다
    ensure_plain(&proposal.to_value())?;
    Ok(proposal)
}

/// 파일을 읽고 쓰는 일을 실행 스레드 밖에서 한다
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, Halt> + Send + 'static) -> Result<T, Halt> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| Err(Halt::Unknown("프로젝트 폴더를 다루는 중 오류가 났습니다".to_owned())))
}

// ───────────────────────── 등록 ─────────────────────────

/// `registerFolder(folder, takenIds, …)`. 폴더에 쓰기 전에 읽지 못하는 설정을 모두 거른다
pub(super) async fn register(app: &EngineApp, folder: &str, selected_infra: Option<Vec<String>>, workspace: Option<Vec<String>>) -> Result<JsValue, Halt> {
    let mut taken: HashSet<String> = projects::list(app.env()).await.map_err(Halt::Unknown)?.into_iter().filter(|project| project.folder.is_none()).map(|project| project.id).collect();
    let file = registry_path(app.env()).map_err(Halt::Unknown)?;
    let state_dir = projects_state_dir(app.env()).map_err(Halt::Unknown)?;
    let check = file.clone();
    blocking(move || read_for_write(&check).map(drop)).await?;
    let proposal = propose(app, folder, workspace).await?;
    let written = prepare_folder(&proposal).await?;

    let Proposal { detection, files, .. } = proposal;
    let queue = app.registry_queue().clone();
    let root = detection.folder.clone();
    let (id, created) = blocking(move || {
        let _turn = queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let encoded_root = js::encode_lone_surrogates(&root);
        let mut answer = None;
        update_registry(&file, |projects| {
            let existing = projects.iter().filter_map(entry_of).find(|(_, path)| *path == encoded_root).map(|(id, _)| id.to_owned());
            if let Some(id) = existing {
                answer = Some((id, false));
                return Ok(None);
            }
            taken.extend(projects.iter().filter_map(entry_of).map(|(id, _)| id.to_owned()));
            let id = project_id_for(&root, &taken);
            let mut next = projects.to_vec();
            next.push(object(vec![("id", Some(JsValue::str(&id))), ("path", Some(JsValue::str(&encoded_root))), ("addedAt", Some(JsValue::str(iso_now())))]));
            answer = Some((id, true));
            Ok(Some(next))
        })?;
        let Some((id, created)) = answer else { return Err(Halt::Unknown("등록한 id를 정하지 못했습니다".to_owned())) };
        // 이번에 쓴 파일의 해시: "생성 파일 다시 만들기"가 사람이 손으로 고친 파일을 가려내는 기준이다
        if !files.is_empty() {
            update_registry(&file, |projects| Ok(Some(projects.iter().map(|entry| if is_entry(entry, &id) { with_hashes(entry, &files) } else { entry.clone() }).collect())))?;
        }
        Ok((id, created))
    })
    .await?;

    if !detection.infra.is_empty() || detection.services.iter().any(|service| service.opted_out) {
        let chosen = selected_infra.unwrap_or_else(|| detection.default_infra.clone());
        let mut selected: Vec<String> = detection.services.iter().filter(|service| !service.opted_out).map(|service| service.name.clone()).collect();
        selected.extend(detection.infra.iter().map(|service| text_of(service, "name").to_owned()).filter(|name| chosen.contains(name)));
        let selection = format!("{state_dir}/{id}/services.json");
        blocking(move || write_selection(&selection, selected)).await?;
    }
    Ok(object(vec![("id", Some(JsValue::str(&id))), ("created", Some(JsValue::Bool(created))), ("written", Some(written.names())), ("excluded", Some(JsValue::Bool(written.excluded)))]))
}

struct Written {
    files: Vec<String>,
    excluded: bool,
}

impl Written {
    fn names(&self) -> JsValue {
        JsValue::Arr(self.files.iter().map(JsValue::str).collect())
    }
}

/// `prepareFolder(proposal)`: 제안 파일을 쓰고 git 추적에서 뺀 뒤, 읽을 수 있는 프로젝트인지 확인한다. 등록과 다시 잇기가 같이 쓴다
async fn prepare_folder(proposal: &Proposal) -> Result<Written, Halt> {
    let detection = &proposal.detection;
    if !detection.has_spec && proposal.files.is_empty() {
        return Err(Halt::Thrown(detection.warnings.first().cloned().unwrap_or_else(|| "이 폴더에서 돌릴 서비스를 찾지 못했습니다".to_owned())));
    }
    let (root, files) = (detection.folder.clone(), proposal.files.clone());
    let written = blocking(move || {
        write_generated(&root, &files)?;
        let names: Vec<String> = files.into_iter().map(|file| file.path).collect();
        let excluded = !names.is_empty() && exclude_from_git(&root, &names)?;
        Ok(Written { files: names, excluded })
    })
    .await?;
    // 실제로 읽을 수 있어야 등록한다(틀린 추측이면 여기서 까닭과 함께 멈춘다)
    load_project(&detection.folder).await.map_err(|failure| Halt::Thrown(spec_error_text(&failure)))?;
    Ok(written)
}

fn place_refusal(path: &str) -> Halt {
    Halt::Studio(400, format!("{path}이(가) 링크이거나 일반 파일이 아니라 쓰지 않았습니다. 지운 뒤 다시 여세요"))
}

/// 제안 파일을 쓴다. 모든 자리를 먼저 보고 하나라도 쓸 수 없으면 하나도 쓰지 않는다
fn write_generated(root: &str, files: &[GeneratedFile]) -> Result<(), Halt> {
    for file in files {
        let target = node_path::join(&[root, &file.path]);
        match std::fs::symlink_metadata(&target) {
            Ok(info) if !info.is_file() && !info.is_dir() => return Err(place_refusal(&file.path)),
            Ok(_) if file.path == SPEC_FILE => return Err(Halt::Thrown(format!("{SPEC_FILE}이 이미 있습니다. 새로 고침한 뒤 다시 여세요"))),
            Ok(info) if info.is_dir() => return Err(node_error(&std::io::Error::from_raw_os_error(libc::EISDIR), "open", &target)),
            _ => {}
        }
    }
    files.iter().try_for_each(|file| write_file(root, file))
}

/// 파일 하나를 쓴다. 자리를 본 뒤에 바뀌었을 수 있으므로 studio.yaml은 없을 때만 만들고(늘 폴더 맨 위다), 나머지는 상위 폴더부터 링크 없이 내려가 쓴다
fn write_file(root: &str, file: &GeneratedFile) -> Result<(), Halt> {
    let target = node_path::join(&[root, &file.path]);
    if file.path == SPEC_FILE {
        let mut handle = std::fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|error| match error.kind() {
            ErrorKind::AlreadyExists => Halt::Thrown(format!("{SPEC_FILE}이 이미 있습니다. 새로 고침한 뒤 다시 여세요")),
            _ => node_error(&error, "open", &target),
        })?;
        return handle.write_all(file.content.as_bytes()).map_err(|error| Halt::Unknown(format!("{}을(를) 쓰다 멈췄습니다: {error}", file.path)));
    }
    workspace_io::write_project_file(Path::new(root), &file.path, file.content.as_bytes(), false).map_err(|failure| match failure {
        workspace_io::Failure::Link | workspace_io::Failure::NotRegular | workspace_io::Failure::Os("ENXIO") => place_refusal(&file.path),
        workspace_io::Failure::Os(name) => node_error_named(name, "open", &target),
        other => Halt::Unknown(format!("{}을(를) 쓰지 못했습니다({})", file.path, other.code())),
    })
}

/// `excludeFromGit(root, files)`: 만든 파일을 `.git/info/exclude`에 넣는다. git 저장소가 아니거나 워크트리(.git이 파일)면 거짓.
/// 압축 파일로 받은 폴더에는 `.git`도 들어올 수 있으므로 쓸 때는 링크를 따라가지 않는다. 링크면 그 너머를 고치지 않고 거짓이다(등록은 막지 않는다).
/// 줄이 이미 있는지는 git이 읽는 내용으로 보므로 링크를 따라가 읽는다
pub(super) fn exclude_from_git(root: &str, files: &[String]) -> Result<bool, Halt> {
    let look = Look::default();
    let git_dir = node_path::join(&[root, ".git"]);
    if !look.is_dir(&git_dir) {
        return Ok(false);
    }
    let exclude = node_path::join(&[&git_dir, "info", "exclude"]);
    let current = look.read_text(&exclude).unwrap_or_default();
    if let Some(reason) = look.unknown() {
        return Err(Halt::Unknown(reason));
    }
    let known: HashSet<&str> = current.split('\n').map(js::trim).collect();
    let mut missing: Vec<String> = Vec::new();
    for file in files {
        let line = if file.ends_with(GENERATED_DOCKERFILE) { GENERATED_DOCKERFILE.to_owned() } else { format!("/{file}") };
        if !known.contains(line.as_str()) && !missing.contains(&line) {
            missing.push(line);
        }
    }
    if missing.is_empty() {
        return Ok(true);
    }
    let prefix = if current.is_empty() || current.ends_with('\n') { "" } else { "\n" };
    let text = format!("{prefix}# jangseung이 만든 파일\n{}\n", missing.join("\n"));
    match workspace_io::append_project_file(Path::new(root), ".git/info/exclude", text.as_bytes(), true) {
        Ok(()) => Ok(true),
        Err(workspace_io::Failure::Link) => Ok(false),
        Err(other) => Err(Halt::Thrown(format!(".git/info/exclude를 쓰지 못했습니다({})", other.code()))),
    }
}

/// `projectIdFor(folder, taken)`: 폴더 이름으로 id를 만든다. 겹치면 뒤에 번호를 붙인다
fn project_id_for(folder: &str, taken: &HashSet<String>) -> String {
    let mut base = String::new();
    for c in node_path::basename(folder).to_lowercase().chars() {
        match c {
            'a'..='z' | '0'..='9' | '-' => base.push(c),
            // 이어진 다른 글자는 `-` 하나가 된다
            _ if base.ends_with('\u{0}') => {}
            _ => base.push('\u{0}'),
        }
    }
    let base = base.replace('\u{0}', "-");
    let base = base.trim_matches('-');
    let base = if base.is_empty() { "project" } else { base };
    // 앞뒤 `-`를 뗐으므로 늘 PROJECT_ID 꼴이다(Node의 `p-` 갈래에는 닿지 않는다)
    let mut id = base.to_owned();
    let mut index = 2;
    while taken.contains(&id) {
        id = format!("{base}-{index}");
        index += 1;
    }
    id
}

/// `writeServiceSelection(id, selected)`
fn write_selection(file: &str, mut selected: Vec<String>) -> Result<(), Halt> {
    selected.sort_by(|a, b| js::cmp_utf16(a, b));
    selected.dedup();
    let value = object(vec![
        ("version", Some(JsValue::Num(1.0))),
        ("selected", Some(JsValue::Arr(selected.iter().map(|name| JsValue::str(js::encode_lone_surrogates(name))).collect()))),
        ("updatedAt", Some(JsValue::str(iso_now()))),
    ]);
    replace_json(file, &value)
}

// ───────────────────────── 등록 파일 ─────────────────────────

/// 등록 파일의 값. 글자는 짝 없는 서로게이트를 인코딩한 것이다(`json_out::write_str`이 되돌린다): 모르는 항목을 바꾸지 않고 다시 쓴다
struct RegistryData {
    data: JsObject,
    projects: Vec<JsValue>,
}

/// `isEntry(entry)`: id와 (인코딩한) 경로
fn entry_of(entry: &JsValue) -> Option<(&str, &str)> {
    match (entry.prop("id"), entry.prop("path")) {
        (Some(JsValue::Str(id)), Some(JsValue::Str(path))) if project_id(id) => Some((id, path)),
        _ => None,
    }
}

fn is_entry(entry: &JsValue, id: &str) -> bool {
    entry_of(entry).is_some_and(|(found, _)| found == id)
}

/// `readRegistryForWrite(file)`: 없거나 비었을 때만 빈 목록이다. 읽지 못하거나 꼴이 다르면 멈춘다
fn read_for_write(file: &str) -> Result<RegistryData, Halt> {
    let broken = |reason: &str| Halt::Thrown(format!("프로젝트 등록 파일을 읽지 못해 바꾸지 않았습니다({reason}): {file}"));
    let failed = |error: std::io::Error| match uv_error(&error) {
        Some((code, _)) => broken(code),
        None => Halt::Unknown(format!("프로젝트 등록 파일을 읽지 못했습니다: {error}")),
    };
    let handle = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(file) {
        Ok(handle) => handle,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(RegistryData { data: JsObject::new(), projects: Vec::new() }),
        Err(error) => return Err(failed(error)),
    };
    let info = handle.metadata().map_err(failed)?;
    if info.is_dir() {
        return Err(broken("EISDIR"));
    }
    if !info.is_file() || info.len() > MAX_REGISTRY_BYTES {
        return Err(Halt::Unknown(format!("프로젝트 등록 파일이 일반 파일이 아니거나 너무 커서 바꾸지 않았습니다: {file}")));
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(handle, MAX_REGISTRY_BYTES + 1), &mut bytes).map_err(failed)?;
    if bytes.len() as u64 > MAX_REGISTRY_BYTES {
        return Err(Halt::Unknown(format!("프로젝트 등록 파일이 너무 커서 바꾸지 않았습니다: {file}")));
    }
    if bytes.is_empty() {
        return Ok(RegistryData { data: JsObject::new(), projects: Vec::new() });
    }
    let data = match parse_encoded(&String::from_utf8_lossy(&bytes)) {
        Ok(data) => data,
        Err(ReadFail::TooDeep) => return Err(Halt::Unknown(format!("프로젝트 등록 파일의 중첩이 너무 깊어 바꾸지 않았습니다: {file}"))),
        Err(_) => return Err(broken("JSON이 아닙니다. 파일을 고친 뒤 다시 하세요")),
    };
    let not_list = || broken("projects 배열이 아닙니다. 파일을 고친 뒤 다시 하세요");
    let JsValue::Obj(data) = data else { return Err(not_list()) };
    let projects = match data.get("projects") {
        None | Some(JsValue::Null) => Vec::new(),
        Some(JsValue::Arr(items)) => items.clone(),
        Some(_) => return Err(not_list()),
    };
    Ok(RegistryData { data, projects })
}

/// `updateRegistry(file, change)`. `change`가 `None`을 주면 쓰지 않는다. **줄(`registry_queue`)을 쥐고 부른다**
fn update_registry(file: &str, change: impl FnOnce(&[JsValue]) -> Result<Option<Vec<JsValue>>, Halt>) -> Result<(), Halt> {
    let RegistryData { mut data, projects } = read_for_write(file)?;
    let Some(next) = change(&projects)? else { return Ok(()) };
    data.set("projects", JsValue::Arr(next));
    data.set("version", JsValue::Num(1.0));
    replace_json(file, &JsValue::Obj(data))
}

/// 임시 파일에 써서 디스크에 내리고 이름을 바꾼다. 실패하면 임시 파일을 지운다
fn replace_json(file: &str, value: &JsValue) -> Result<(), Halt> {
    let quote = |text: &str| {
        let mut out = String::new();
        write_str(text, &mut out);
        out
    };
    let text = format!("{}\n", stringify_indent(value, 2, &quote));
    let dir = node_path::dirname(file);
    std::fs::create_dir_all(&dir).map_err(|error| node_error(&error, "mkdir", &dir))?;
    let temporary = format!("{file}.{}.{}.tmp", std::process::id(), random_name()?);
    let result = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| node_error(&error, "open", &temporary))
        .and_then(|mut handle| handle.write_all(text.as_bytes()).and_then(|()| sync_content(&handle)).map_err(|error| Halt::Unknown(format!("{file}을(를) 쓰지 못했습니다: {error}"))))
        .and_then(|()| {
            std::fs::rename(&temporary, file).map_err(|error| match uv_error(&error) {
                Some((code, text)) => Halt::Thrown(format!("{code}: {text}, rename '{temporary}' -> '{file}'")),
                None => Halt::Unknown(format!("{file}을(를) 바꾸지 못했습니다: {error}")),
            })
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// 추측할 수 없는 임시 파일 이름 조각
fn random_name() -> Result<String, Halt> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom").and_then(|mut file| std::io::Read::read_exact(&mut file, &mut bytes)).map_err(|error| Halt::Unknown(format!("무작위 값을 읽지 못했습니다: {error}")))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// `{ ...entry, generatedHashes: { ...entry.generatedHashes, ...hashesOf(files) } }`
fn with_hashes(entry: &JsValue, files: &[GeneratedFile]) -> JsValue {
    let JsValue::Obj(fields) = entry else { return entry.clone() };
    let mut hashes = match fields.get("generatedHashes") {
        Some(JsValue::Obj(found)) => found.clone(),
        _ => JsObject::new(),
    };
    for file in files {
        let digest: String = Sha256::digest(file.content.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
        hashes.set(&js::encode_lone_surrogates(&file.path), JsValue::Str(digest));
    }
    let mut fields = fields.clone();
    fields.set("generatedHashes", JsValue::Obj(hashes));
    JsValue::Obj(fields)
}

// ───────────────────────── 빼기와 다시 잇기 ─────────────────────────

/// 세션 표. 복구가 끝난 것을 받는다
async fn table(app: &EngineApp) -> Result<Shared, Halt> {
    match &*app.state().await {
        State::Ready(shared) => Ok(shared.clone()),
        State::Refused(reason) => Err(Halt::Unknown(reason.clone())),
    }
}

/// `assertNoOpenSession(id, action)`: 중지하지 않은 세션은 모두 열린 것이다. 상태를 글자로 읽지 못하는 세션도 열린 것으로 센다(Node의 `!== 'stopped'`와 같다)
fn assert_no_open_session(shared: &Shared, id: &str, action: &str) -> Result<(), Halt> {
    let open = locked(shared)
        .entries()
        .filter(|entry| entry.snapshot().prop("projectId").and_then(JsValue::as_str) == Some(id) && entry.snapshot().prop("status").and_then(JsValue::as_str) != Some("stopped"))
        .count();
    if open > 0 {
        return Err(Halt::Studio(409, format!("이 프로젝트에 열린 세션이 {open}개 있어 {action} 수 없습니다. 세션을 멈춘 뒤 다시 하세요")));
    }
    Ok(())
}

/// `registeredProject(id)`: 등록한 폴더만 받는다. 등록에 적힌 경로(인코딩한 글자)를 돌려준다
async fn registered_project(app: &EngineApp, id: &str) -> Result<(String, Vec<projects::Summary>), Halt> {
    let listed = projects::list(app.env()).await.map_err(Halt::Unknown)?;
    if listed.iter().any(|project| project.id == id && project.folder.is_none()) {
        return Err(Halt::Studio(400, "예제 폴더의 프로젝트는 빼거나 다시 이을 수 없습니다".to_owned()));
    }
    let file = registry_path(app.env()).map_err(Halt::Unknown)?;
    let data = blocking(move || read_for_write(&file)).await?;
    let path = data.projects.iter().find(|entry| entry.prop("id").and_then(JsValue::as_str) == Some(id) && entry.prop("path").and_then(JsValue::as_str).is_some()).map(|entry| text_of(entry, "path").to_owned());
    path.map(|path| (path, listed)).ok_or_else(|| Halt::Studio(404, NO_PROJECT.to_owned()))
}

/// `removeProject(id)`: 등록 목록에서만 뺀다. 폴더와 만든 파일, 세션 기록은 그대로 둔다. 답의 글자는 인코딩한 것이다(`json_out::stringify`로 쓴다)
pub(super) async fn remove(app: &EngineApp, id: &str) -> Result<JsValue, Halt> {
    let (path, _) = registered_project(app, id).await?;
    let shared = table(app).await?;
    assert_no_open_session(&shared, id, "뺄")?;
    let file = registry_path(app.env()).map_err(Halt::Unknown)?;
    let queue = app.registry_queue().clone();
    let wanted = id.to_owned();
    let removed = blocking(move || {
        let _turn = queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut removed = false;
        update_registry(&file, |projects| {
            let next: Vec<JsValue> = projects.iter().filter(|entry| !is_entry(entry, &wanted)).cloned().collect();
            removed = next.len() != projects.len();
            Ok(removed.then_some(next))
        })?;
        Ok(removed)
    })
    .await?;
    if !removed {
        return Err(Halt::Studio(404, NO_PROJECT.to_owned()));
    }
    Ok(object(vec![("id", Some(JsValue::str(id))), ("path", Some(JsValue::str(path)))]))
}

/// 다시 이을 수 있는가: 열린 세션이 없고, 새 자리가 다른 프로젝트의 폴더가 아니다. 폴더에 쓰기 전과 등록 파일을 바꾸기 직전에 본다
struct RelinkGuard {
    id: String,
    root: String,
    shared: Shared,
    /// 예제 폴더의 프로젝트(id와 경로)
    examples: Vec<(String, String)>,
}

impl RelinkGuard {
    fn check(&self, projects: &[JsValue]) -> Result<(), Halt> {
        assert_no_open_session(&self.shared, &self.id, "다시 이을")?;
        let registered = projects.iter().filter_map(entry_of).filter(|(id, _)| *id != self.id).map(|(id, path)| (id.to_owned(), js::well_formed_from_encoded(path)));
        for (id, path) in registered.chain(self.examples.iter().cloned()) {
            if !path.starts_with('/') {
                return Err(Halt::Unknown(format!("등록한 폴더가 상대 경로입니다({path})")));
            }
            if same_folder(&self.root, &path) {
                return Err(Halt::Studio(409, format!("이미 다른 프로젝트({id})로 등록한 폴더입니다")));
            }
        }
        Ok(())
    }
}

/// 같은 폴더를 가리키는가. 글자가 아니라 파일 시스템의 것(장치·inode)으로 견준다(링크, 대소문자를 구분하지 않는 볼륨)
fn same_folder(a: &str, b: &str) -> bool {
    if crate::auth::path_resolve(a, "/") == crate::auth::path_resolve(b, "/") {
        return true;
    }
    matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(left), Ok(right)) if left.dev() == right.dev() && left.ino() == right.ino())
}

/// `relinkProject(id, folder, { workspace })`: 등록한 프로젝트를 새 폴더에 다시 잇는다(id 유지)
pub(super) async fn relink(app: &EngineApp, id: &str, folder: &str, workspace: Option<Vec<String>>) -> Result<JsValue, Halt> {
    let (_, listed) = registered_project(app, id).await?;
    let shared = table(app).await?;
    assert_no_open_session(&shared, id, "다시 이을")?;
    let examples_root = projects::projects_root(app.env()).map_err(Halt::Unknown)?;
    let examples = listed.into_iter().filter(|project| project.folder.is_none()).map(|project| (project.id.clone(), node_path::join(&[&examples_root, &project.id]))).collect();
    let file = registry_path(app.env()).map_err(Halt::Unknown)?;
    let read = file.clone();
    let before = blocking(move || read_for_write(&read)).await?.projects;
    if !before.iter().any(|entry| is_entry(entry, id)) {
        return Err(Halt::Studio(404, NO_PROJECT.to_owned()));
    }
    let proposal = propose(app, folder, workspace).await?;
    let root = proposal.detection.folder.clone();
    let guard = std::sync::Arc::new(RelinkGuard { id: id.to_owned(), root: root.clone(), shared, examples });
    let first = guard.clone();
    blocking(move || first.check(&before)).await?;
    let written = prepare_folder(&proposal).await?;

    let queue = app.registry_queue().clone();
    let files = proposal.files;
    let found = blocking(move || {
        let _turn = queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut found = false;
        update_registry(&file, |projects| {
            guard.check(projects)?;
            found = projects.iter().any(|entry| is_entry(entry, &guard.id));
            Ok(found.then(|| projects.iter().map(|entry| if is_entry(entry, &guard.id) { moved(entry, &guard.root, &files) } else { entry.clone() }).collect()))
        })?;
        Ok(found)
    })
    .await?;
    if !found {
        return Err(Halt::Studio(404, NO_PROJECT.to_owned()));
    }
    Ok(object(vec![("id", Some(JsValue::str(id))), ("path", Some(JsValue::str(js::encode_lone_surrogates(&root)))), ("written", Some(written.names())), ("excluded", Some(JsValue::Bool(written.excluded)))]))
}

fn moved(entry: &JsValue, root: &str, files: &[GeneratedFile]) -> JsValue {
    let JsValue::Obj(fields) = entry else { return entry.clone() };
    let mut fields = fields.clone();
    fields.set("path", JsValue::Str(js::encode_lone_surrogates(root)));
    let entry = JsValue::Obj(fields);
    if files.is_empty() { entry } else { with_hashes(&entry, files) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 본_뒤에_상위_폴더가_링크로_바뀌어도_그_너머에_쓰지_않는다() {
        let dir = tempfile::tempdir().unwrap();
        let (root, outside) = (dir.path().join("shop"), dir.path().join("outside"));
        for made in [root.join("apps"), outside.join("web")] {
            std::fs::create_dir_all(made).unwrap();
        }
        std::os::unix::fs::symlink(&outside, root.join("web")).unwrap();
        std::os::unix::fs::symlink(outside.join("web"), root.join("apps/web")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        for path in ["web/Dockerfile.b-studio", "apps/web/Dockerfile.b-studio", "linked/web/Dockerfile.b-studio"] {
            let file = GeneratedFile { path: path.to_owned(), content: "만든 글".to_owned() };
            let Err(Halt::Studio(400, message)) = write_file(root.to_str().unwrap(), &file) else { panic!("{path}: 거절해야 한다") };
            assert!(message.starts_with(&format!("{path}이(가) 링크이거나")), "{message}");
        }
        assert!(!outside.join("Dockerfile.b-studio").exists() && !outside.join("web/Dockerfile.b-studio").exists());
    }

    #[test]
    fn 쓸_수_없는_폴더의_오류_글은_node의_fs와_같다() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (root, api) = (dir.path().to_str().unwrap(), dir.path().join("api"));
        std::fs::create_dir(&api).unwrap();
        std::fs::set_permissions(&api, std::fs::Permissions::from_mode(0o555)).unwrap();
        for (path, want) in [("api/Dockerfile.b-studio", "EACCES: permission denied"), ("gone/Dockerfile.b-studio", "ENOENT: no such file or directory")] {
            let file = GeneratedFile { path: path.to_owned(), content: "만든 글".to_owned() };
            let Err(Halt::Thrown(message)) = write_file(root, &file) else { panic!("{path}: 실패해야 한다") };
            assert_eq!(message, format!("{want}, open '{root}/{path}'"));
        }
        std::fs::set_permissions(&api, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn 본_뒤에_바뀐_자리에도_링크를_따라_쓰거나_사용자_파일을_덮어쓰지_않는다() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let file = |path: &str| GeneratedFile { path: path.to_owned(), content: "만든 글".to_owned() };
        let other = dir.path().join("other");
        std::fs::write(&other, "다른 파일").unwrap();
        std::os::unix::fs::symlink(&other, dir.path().join("compose.b-studio.yaml")).unwrap();
        assert!(matches!(write_file(root, &file("compose.b-studio.yaml")), Err(Halt::Studio(400, _))));
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "다른 파일");
        std::fs::write(dir.path().join(SPEC_FILE), "사용자 글").unwrap();
        assert!(matches!(write_file(root, &file(SPEC_FILE)), Err(Halt::Thrown(_))));
        assert_eq!(std::fs::read_to_string(dir.path().join(SPEC_FILE)).unwrap(), "사용자 글");
    }

    #[test]
    fn 본_뒤에_파이프로_바뀐_자리에서_멈추지_않고_전에_만든_파일은_통째로_바꾼다() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let file = |path: &str| GeneratedFile { path: path.to_owned(), content: "새 글".to_owned() };
        let pipe = std::ffi::CString::new(format!("{root}/{GENERATED_DOCKERFILE}")).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        assert!(matches!(write_file(root, &file(GENERATED_DOCKERFILE)), Err(Halt::Studio(400, _))));
        let old = dir.path().join("compose.b-studio.yaml");
        std::fs::write(&old, "전에 만든 더 긴 글".repeat(10)).unwrap();
        write_file(root, &file("compose.b-studio.yaml")).unwrap();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "새 글");
    }

    #[test]
    fn 온전히_읽지_못한_등록_파일은_빈_목록이_아니다() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("projects.json");
        let read = |text: &str| {
            std::fs::write(&file, text).unwrap();
            read_for_write(file.to_str().unwrap()).map(|data| data.projects.len())
        };
        assert_eq!(read(r#"{"projects":[1,null]}"#), Ok(2));
        assert_eq!(read(""), Ok(0));
        let deep = format!(r#"{{"projects":[],"x":{}{}}}"#, "[".repeat(5000), "]".repeat(5000));
        assert!(matches!(read(&deep), Err(Halt::Unknown(_))));
        assert!(matches!(read(&format!(r#"{{"projects":[],"x":"{}"}}"#, "x".repeat(MAX_REGISTRY_BYTES as usize))), Err(Halt::Unknown(_))));
        assert!(matches!(read("{"), Err(Halt::Thrown(_))));
    }

    #[test]
    fn 폴더_이름으로_id를_만든다() {
        let taken = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<HashSet<String>>();
        for (folder, id) in [("/a/My App", "my-app"), ("/a/쇼핑몰", "project"), ("/a/--x--", "x"), ("/a/9_b", "9-b"), ("/", "project"), ("/a/a -- b", "a----b")] {
            assert_eq!(project_id_for(folder, &taken(&[])), id, "{folder}");
        }
        assert_eq!(project_id_for("/a/web", &taken(&["web", "web-2"])), "web-3");
    }
}
