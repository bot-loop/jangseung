//! 세션 만들기의 **읽기만 하는 단계**(ADR-261, #1536, 추적 #1300의 ⑤d-4a). `create_run`(ADR-263)이 좁은 대상의 만들기 단계에서 부르고, 만들기 전에는 원본 프로젝트로 미리 돌려 "모름"을 거른다.
//! 파일을 쓰지 않는다. 실행하는 프로그램은 git(저장소 읽기)뿐이고 `gh`는 실행하지 않는다(CLI 로그인 확인은 `backend_ready`).
//!
//! 옮긴 단계(Node: `apps/studio/lib/server/`)
//! - 모델·노력 기본값(`new-session.ts`의 `newSessionModel`, `model-defaults.ts`): `new_session_model`
//! - 서비스 선택의 읽기 갈래(`service-selection.ts`의 `serviceSelectionFor`, `computeOffServices`, sessions.ts의 `resolveServiceSelection`): `resolve_service_selection`
//! - 저장소 설명(`sessions.ts`의 `describeRepository`, `repo-token.ts`): `describe_repository`·`repository_view`
//! - git 기억(`sessions.ts`의 `initialGitMemory`): `initial_git_memory`
//! - 스냅샷 조립(`sessions.ts`의 `register_session` 콜백과 `projectViews`)·저장 파일 본문(`persistedBody`, `session-store.ts`의 `splitPersisted`): `new_session_snapshot`·`persisted_session_bytes`
//! - 미리보기 토큰(`randomBytes(16).toString('hex')`): `new_preview_token`
//!
//! **모르면 "모름"**(`ReadFailure::Unknown`: 부르는 쪽이 501로 닫는다). Node와 같게 한다고 확신할 수 없는 입력은 기본값으로 가지 않고 모른다. 목록은 ADR-261에 있다.
//! `Failed`는 Node가 그 상태 코드와 글로 거절하는 입력이다(409).
//!
//! 막는 검사인가: 이 모듈의 판정은 대부분 **읽어서 값을 정하는 것**이다. 막고 여는 판정은 둘이다.
//! - 서비스 선택에서 "저장된 선택이 없다"(기본값으로 간다)는 **여는 쪽**이다(기본 선택으로 서비스를 띄운다). 파일을 읽지 못한 경우를 Node처럼 "없다"로 보는 것은 Node와 같지만,
//!   저장된 선택이 있어 Node가 파일을 다시 쓰는 갈래, 읽는 방식이 갈릴 수 있는 입력(깊이·짝 없는 서로게이트·너무 큰 파일)은 기본값으로 가지 않고 모른다.
//! - 저장소 토큰의 gh 대체는 **여는 쪽**이다(PR 만들기가 열린다). `gh`를 실행하지 않으므로 Node가 `gh`를 부를 조건이면 "모름"을 돌려준다(없다고 가정해 `canCreatePullRequest`를 거짓으로 두지 않는다).
use std::path::Path;

use jangseung_guard::js;
use jangseung_guard::js_json::{self, object, JsValue, LoneParseError};
use jangseung_guard::repository::{can_create_pull_request, compare_url, parse_remote, remote_needs_url, ParsedUrl};
use jangseung_guard::service_selection::{default_selection, newly_added};
use jangseung_io::checkpoint_remote::Repo;
use jangseung_session::git_realign::{decide_initial_memory, OriginRead};
use jangseung_session::json_text::parse_encoded;
use jangseung_session::store::build_session_bytes;
use jangseung_session::SessionRecord;
use serde_json::Value;

use super::create::{resolve_terminal, TerminalMode};
use super::json_out;
use super::projects::{self, read_capped};
use super::serve::experimental_enabled;
use crate::auth::{self, Env};

/// 읽기 단계의 실패
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadFailure {
    /// Node와 같은 답을 확신할 수 없다. 부르는 쪽이 501로 닫는다. 까닭은 서버 로그용이다(서버 경로는 응답에 싣지 않는다)
    Unknown(String),
    /// Node가 이 상태 코드와 글로 거절한다
    Failed { status: u16, message: String },
}

fn unknown<T>(reason: impl Into<String>) -> Result<T, ReadFailure> {
    Err(ReadFailure::Unknown(reason.into()))
}

/// 읽는 방식이 갈릴 수 있는 글자: U+FFFD(잘못된 UTF-8을 바꾼 글자)와 이 엔진이 짝 없는 서로게이트를 담는 예약 글자(U+E000..U+E01F)
fn ambiguous(text: &str) -> bool {
    text.chars().any(|c| c == '\u{FFFD}' || ('\u{E000}'..='\u{E01F}').contains(&c))
}

fn check_text(text: &str, what: &str) -> Result<(), ReadFailure> {
    if ambiguous(text) {
        return unknown(format!("{what}에 읽는 방식이 갈릴 수 있는 글자가 있습니다"));
    }
    Ok(())
}

/// 값 전체(키 포함)에 읽는 방식이 갈릴 수 있는 글자가 있는가
fn value_ambiguous(value: &JsValue) -> bool {
    match value {
        JsValue::Str(text) => ambiguous(text),
        JsValue::Arr(items) => items.iter().any(value_ambiguous),
        JsValue::Obj(object) => object.entries().iter().any(|(key, item)| ambiguous(key) || value_ambiguous(item)),
        JsValue::Null | JsValue::Bool(_) | JsValue::Num(_) => false,
    }
}

/// `path.resolve(raw)`: 절대 경로만 받는다. 상대 경로(빈 글자 포함)는 Node의 작업 폴더에 달려 있어 모른다
fn absolute(raw: &str, what: &str) -> Result<String, ReadFailure> {
    if raw.starts_with('/') {
        Ok(auth::path_resolve(raw, "/"))
    } else {
        unknown(format!("{what}가 상대 경로입니다: Node는 작업 폴더가 달라 같은 자리를 가리킨다고 확신할 수 없습니다"))
    }
}

/// `path.resolve(<env> ?? path.join(homedir(), <tail>))`
fn env_or_cache(env: &Env, key: &str, rel: &str) -> Result<String, ReadFailure> {
    match env.get(key) {
        Some(value) => absolute(value, key),
        None => {
            let Some(home) = auth::home_dir(env) else { return unknown(format!("{key}가 없고 홈 폴더를 알 수 없습니다")) };
            // 이름 바꾸기 7단계: 자리(`rel`)마다 새 자리가 있으면 새 자리, 없고 옛 자리가 있으면 옛 자리, 둘 다 없으면 새 자리
            absolute(&jangseung_guard::data_dir::pick(&format!("{home}/.cache"), rel, false), "홈 폴더")
        }
    }
}

/// 파일을 읽어 JSON으로 푼다. 읽지 못하면(없음·폴더·권한) `Ok(None)`. 상한을 넘거나 이 읽기가 JS와 갈릴 수 있으면 모른다. 깨진 JSON은 `Ok(Some(None))`
async fn read_json_file(file: &str) -> Result<Option<Option<JsValue>>, ReadFailure> {
    let bytes = match read_capped(Path::new(file)).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(None),
        Err(reason) => return unknown(reason),
    };
    // `readFile(file, 'utf8')`: 잘못된 UTF-8은 U+FFFD가 되고 BOM은 그대로 남는다(JSON.parse가 거절한다).
    // 짝 없는 서로게이트 이스케이프(`\ud800`)는 U+FFFD로 합치지 않고 예약 글자로 읽는다: 그 글자가 값에 흘러가면 `reserved`가 막는다
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let parsed = tokio::task::spawn_blocking(move || match js_json::parse_lone_encoded(&text) {
        Ok(value) => Ok(Some(value)),
        Err(LoneParseError::Invalid) => Ok(None),
        // 이 읽기가 지원하는 깊이를 넘었다(JS는 읽는다)
        Err(LoneParseError::TooDeep) => Err(()),
    })
    .await;
    match parsed {
        Ok(Ok(value)) => Ok(Some(value)),
        _ => unknown("JSON을 Node와 같게 읽는다고 확신할 수 없습니다"),
    }
}

/// 이 엔진이 짝 없는 서로게이트를 담는 예약 글자(U+E000..U+E01F)가 있는가
fn reserved(text: &str) -> bool {
    text.chars().any(|c| ('\u{E000}'..='\u{E01F}').contains(&c))
}

// ───────────────────────── 모델·노력 기본값 ─────────────────────────

/// `newSessionModel`의 결과(`{ modelId?, effort? }`)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelDefaults {
    pub model_id: Option<String>,
    pub effort: Option<String>,
}

/// `filePath()`: `path.resolve(JANGSEUNG_MODEL_DEFAULTS_FILE ?? pickCachePath(homedir(), 'model-defaults.json'))`
fn model_defaults_file(env: &Env) -> Result<String, ReadFailure> {
    env_or_cache(env, "JANGSEUNG_MODEL_DEFAULTS_FILE", "model-defaults.json")
}

/// `load()`: 문자열 값만 남긴다. 읽지 못하면(없음·폴더·권한·깨진 JSON·객체가 아님) 빈 표다(Node는 오류를 로그에 남기고 빈 표로 간다).
/// Node는 프로세스에서 한 번 읽고 캐시한다. 이 읽기는 부를 때마다 파일을 읽는다(ADR-261 "Node와 다르게 남긴 것")
async fn load_model_store(env: &Env) -> Result<Vec<(String, String)>, ReadFailure> {
    let file = model_defaults_file(env)?;
    let Some(parsed) = read_json_file(&file).await? else { return Ok(Vec::new()) };
    let Some(JsValue::Obj(object)) = parsed else { return Ok(Vec::new()) };
    Ok(object
        .entries()
        .iter()
        .filter_map(|(key, value)| match value {
            JsValue::Str(text) => Some((key.clone(), text.clone())),
            _ => None,
        })
        .collect())
}

/// `newSessionModel(projectId, backend, requestedModel)`. 요청이 모델을 따로 고르지 않았으면(`undefined`) 이 프로젝트·백엔드에서 마지막으로 고른 모델을 쓴다.
/// 요청이 빈 글자면 기억한 값으로 되돌아가지 않고 "없음"이다(`'' ?? x`는 `''`). 노력 단계는 기억한 값만 이어받는다.
/// Command Code·OpenCode는 모델 목록을 읽어(CLI를 실행할 수 있다) 검사하므로 옮기지 않았다: 모른다
pub async fn new_session_model(env: &Env, project_id: &str, backend: &str, requested_model: Option<&str>) -> Result<ModelDefaults, ReadFailure> {
    if backend == "commandcode" || backend == "opencode" {
        return unknown("이 백엔드는 모델 목록을 읽어 검사해야 해서(CLI를 실행할 수 있다) 이 엔진이 판정하지 않습니다");
    }
    let store = load_model_store(env).await?;
    // 같은 키가 둘이면 뒤가 이긴다(JSON.parse의 `Object.entries`는 키마다 한 번이다)
    let lookup = |key: &str| store.iter().rev().find(|(stored, _)| stored == key).map(|(_, value)| value.as_str());
    let remembered = lookup(&format!("{project_id}:{backend}"));
    let model = match requested_model {
        Some(value) => Some(value),
        None => remembered,
    }
    .filter(|value| !value.is_empty());
    let effort = lookup(&format!("{project_id}:{backend}:effort")).filter(|value| !value.is_empty());
    // 짝 없는 서로게이트로 적은 값은 이 읽기가 같은 글자로 돌려줄 수 없다
    if model.is_some_and(reserved) || effort.is_some_and(reserved) {
        return unknown("기억한 모델·노력 값에 읽는 방식이 갈릴 수 있는 글자가 있습니다");
    }
    Ok(ModelDefaults { model_id: model.map(str::to_owned), effort: effort.map(str::to_owned) })
}

// ───────────────────────── 서비스 선택(읽기 갈래) ─────────────────────────

/// 이번에 띄울 서비스와 꺼 둘 서비스(읽기 갈래는 기본 선택뿐이다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSelection {
    /// 띄울 compose 서비스 이름(`defaultServiceSelection`: 관리형 + 기댐 닫힘, 이름 순)
    pub selected: Vec<String>,
    /// `computeOffServices`: compose 서비스 중 선택에 없는 것(compose 파일의 순서)
    pub off_services: Vec<String>,
}

fn string_list(value: Option<&JsValue>) -> Option<Vec<String>> {
    match value {
        Some(JsValue::Arr(items)) => items.iter().map(|item| item.as_str().map(str::to_owned)).collect(),
        _ => None,
    }
}

/// `resolveServiceSelection(project, projectId)`의 읽기 갈래. 저장된 선택이 있어 Node가 파일을 다시 쓰는 갈래(`isDefault` 거짓)는 쓰지 않고 모른다.
/// `project`는 작업 복사본에서 읽은 `load_project`의 값이다
pub async fn resolve_service_selection(env: &Env, project: &JsValue, project_id: &str) -> Result<ServiceSelection, ReadFailure> {
    if !projects::project_id(project_id) {
        return unknown("프로젝트 id의 꼴이 서비스 선택 폴더 이름으로 쓸 수 있는 꼴이 아닙니다");
    }
    let (Some(roots), Some(compose)) = (managed_names(project), string_list(project.prop("composeServices"))) else {
        return unknown("프로젝트 값에서 managed·composeServices를 읽지 못했습니다");
    };
    let Some(JsValue::Obj(graph)) = project.prop("dependsOn") else { return unknown("프로젝트 값에서 dependsOn을 읽지 못했습니다") };
    let dir = env_or_cache(env, "JANGSEUNG_PROJECTS_STATE_DIR", "projects")?;
    let file = format!("{dir}/{project_id}/services.json");

    // `readServiceSelection`: 못 읽거나 빈 파일이거나 깨졌거나 `selected`가 배열이 아니면 "저장한 선택 없음"
    let saved = match read_json_file(&file).await? {
        Some(Some(JsValue::Obj(data))) => string_list_lossy(data.get("selected")).map(|selected| (selected, string_list_lossy(data.get("known")))),
        _ => None,
    };
    if let Some((selected, known)) = saved {
        // `serviceSelectionFor`: 저장한 선택에서 compose에 없는 이름을 거르고, known 이후에 새로 생긴 서비스를 더한다
        let filtered: Vec<&String> = selected.iter().filter(|name| compose.contains(name)).collect();
        let added = known.map(|known| newly_added(&known, &compose)).unwrap_or_default();
        if !filtered.is_empty() || !added.is_empty() {
            return unknown("저장된 서비스 선택이 있어 Node가 선택 파일을 다시 씁니다(이 단계는 파일을 쓰지 않습니다)");
        }
    }
    let selected = match default_selection(&roots, graph) {
        Ok(selected) => selected,
        Err(reason) => return unknown(reason),
    };
    let off_services = compose.iter().filter(|name| !selected.contains(name)).cloned().collect();
    Ok(ServiceSelection { selected, off_services })
}

/// 배열이면 글자 항목만 남긴다(`.filter((entry): entry is string => typeof entry === 'string')`). 배열이 아니면 없음
fn string_list_lossy(value: Option<&JsValue>) -> Option<Vec<String>> {
    match value {
        Some(JsValue::Arr(items)) => Some(items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect()),
        _ => None,
    }
}

/// `project.managed.map(([name]) => name)`
fn managed_names(project: &JsValue) -> Option<Vec<String>> {
    let Some(JsValue::Arr(entries)) = project.prop("managed") else { return None };
    entries
        .iter()
        .map(|entry| match entry {
            JsValue::Arr(pair) => pair.first().and_then(|name| name.as_str()).map(str::to_owned),
            _ => None,
        })
        .collect()
}

// ───────────────────────── 저장소 설명·git 기억 ─────────────────────────

/// 저장소를 읽는 자리(체크포인트 저장소). 내 폴더 방식이 아니라 작업 복사본이면 `git_dir`은 없다
#[derive(Debug, Clone)]
pub struct RepoPlace {
    /// 작업 폴더(`workDir`)
    pub root: String,
    /// git 실행 파일(Node: `PATH`의 `git`). 시험이 바꿔 끼운다
    pub git_bin: String,
    /// 내 폴더 방식의 체크포인트 저장소(`<세션 폴더>/.git`, Node의 `CheckpointStore`의 `gitDir`). 작업 복사본 방식은 없다(작업 폴더의 `.git`).
    /// 없으면 내 폴더 방식의 작업 폴더(사용자 폴더)에서 **사용자의** `.git`을 읽게 되므로, 내 폴더 방식은 반드시 준다
    pub git_dir: Option<String>,
}

fn open_repo(place: &RepoPlace) -> Repo {
    Repo { root: place.root.clone(), git_bin: place.git_bin.clone(), git_dir: place.git_dir.clone(), start: None, subdir: None, hook: None, author_email: None, author_name: None, has_excluded_files: false }
}

/// `decodeURIComponent`: `%XX`가 짝이 맞고 풀린 바이트가 올바른 UTF-8이어야 한다. 아니면 JS는 `URIError`를 던진다
fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = bytes.get(at + 1..at + 3)?;
            let value = u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
            // `from_str_radix`는 `+`를 받는다. `%+1`은 JS가 거절한다
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            out.push(value);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `parseRemote(url)`(`packages/agent/src/repository.ts`): 스킴 꼴은 `new URL`·`decodeURIComponent`로 읽는다. 같게 할 수 없는 입력(ASCII가 아닌 글자, URL로 읽지 못함, 퍼센트 오류)은 모른다
fn remote_location(url: &str, provider: Option<&str>) -> Result<jangseung_guard::repository::RemoteLocation, ReadFailure> {
    let trimmed = js::trim(url);
    if !remote_needs_url(trimmed) {
        return Ok(parse_remote(url, None, provider));
    }
    // 호스트 이름 변환(IDNA)과 경로의 글자 처리는 구현마다 갈릴 수 있어 ASCII만 읽는다
    if !trimmed.is_ascii() {
        return unknown("원격 주소에 ASCII가 아닌 글자가 있어 `new URL`과 같게 읽는다고 확신할 수 없습니다");
    }
    let Ok(parsed) = url::Url::parse(trimmed) else { return unknown("원격 주소를 `new URL`과 같게 읽지 못했습니다") };
    let protocol = format!("{}:", parsed.scheme());
    let hostname = parsed.host_str().unwrap_or("").to_owned();
    let host = match parsed.port() {
        Some(port) => format!("{hostname}:{port}"),
        None => hostname.clone(),
    };
    let Some(pathname) = decode_uri_component(parsed.path()) else { return unknown("원격 주소의 경로를 `decodeURIComponent`와 같게 풀지 못했습니다") };
    Ok(parse_remote(url, Some(&ParsedUrl { protocol: &protocol, host: &host, hostname: &hostname, pathname: &pathname }), provider))
}

fn info_str<'a>(info: &'a Value, key: &str) -> Result<Option<&'a str>, ReadFailure> {
    match info.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            check_text(text, key)?;
            Ok(Some(text))
        }
        Some(_) => unknown(format!("저장소 정보의 {key}가 글자가 아닙니다")),
    }
}

/// `describeRepository`의 뒷부분: 저장소 정보(`CheckpointStore.repository()`의 값)로 화면용 저장소 값(`RepositoryView`)을 만든다.
/// `gh auth token`은 실행하지 않는다: Node가 부를 조건(원격이 github, 환경 변수 토큰 없음, 인증을 끈 개인 PC)이면 모른다
pub fn repository_view(env: &Env, info: &Value, source_dirty_files: usize) -> Result<JsValue, ReadFailure> {
    let (Some(remote_url), Some(base), Some(branch)) = (info_str(info, "remoteUrl")?, info_str(info, "base")?, info_str(info, "branch")?) else {
        return unknown("저장소 정보에 remoteUrl·base·branch가 없습니다");
    };
    let (subdir, pushed_sha, pull_request_url, pull_request_base) = (info_str(info, "subdir")?, info_str(info, "pushedSha")?, info_str(info, "pullRequestUrl")?, info_str(info, "pullRequestBase")?);
    let remote = remote_location(remote_url, env.get("JANGSEUNG_GIT_PROVIDER"))?;
    check_text(&remote.display, "원격 표시")?;
    // `repositoryPullRequestToken`: github·gitea만 토큰을 찾는다. 환경 변수(앞뒤 공백을 뗀 값)가 있으면 그것, 없으면(github만) 개인 PC 모드에서 `gh` 로그인 토큰
    let token_env = |name: &str| env.get(name).map(auth::js_trim).filter(|value| !value.is_empty());
    let token: Option<String> = match remote.kind {
        "github" | "gitea" => {
            let name = if remote.kind == "github" { "JANGSEUNG_GITHUB_TOKEN" } else { "JANGSEUNG_GITEA_TOKEN" };
            match token_env(name) {
                Some(value) => Some(value.to_owned()),
                None if remote.kind == "github" => match auth::auth_is_none(env) {
                    // `localFolderAllowed()`가 거짓이라 `gh`를 부르지 않는다
                    Some(false) => None,
                    // 인증을 끈 개인 PC: Node는 `gh auth token`을 실행한다. 실행하지 않으므로 모른다. 인증 설정을 읽지 못해도 모른다
                    _ => return unknown("이 원격은 Node가 `gh auth token`을 실행하는 조건입니다(이 엔진은 gh를 실행하지 않습니다)"),
                },
                None => None,
            }
        }
        _ => None,
    };
    // `canCreatePullRequest(remote, process.env, token)`: 환경 변수 값은 앞뒤 공백을 떼지 않은 그대로 다음 후보다
    let env_token = match remote.kind {
        "github" => env.get("JANGSEUNG_GITHUB_TOKEN"),
        "gitlab" => env.get("JANGSEUNG_GITLAB_TOKEN"),
        "gitea" => env.get("JANGSEUNG_GITEA_TOKEN"),
        _ => None,
    };
    let can_create = can_create_pull_request(remote.kind, token.as_deref(), env_token);
    let compare = compare_url(remote.kind, remote.web_url.as_deref(), pull_request_base.unwrap_or(base), branch);
    if let Some(compare) = &compare {
        check_text(compare, "작성 페이지 주소")?;
    }
    let text = |value: Option<&str>| value.map(JsValue::str);
    Ok(object(vec![
        ("remote", Some(JsValue::str(remote.display.clone()))),
        ("kind", Some(JsValue::str(remote.kind))),
        ("base", Some(JsValue::str(base))),
        ("branch", Some(JsValue::str(branch))),
        ("subdir", text(subdir)),
        ("sourceDirtyFiles", Some(JsValue::Num(source_dirty_files as f64))),
        ("pushedSha", text(pushed_sha)),
        ("pullRequestUrl", text(pull_request_url)),
        ("compareUrl", compare.map(JsValue::Str)),
        ("canCreatePullRequest", Some(JsValue::Bool(can_create))),
    ]))
}

/// `describeRepository(store, sourceDirtyFiles)`. 원본이 git 저장소가 아니면(`repository()`가 없음) `None`.
/// git을 읽지 못하면 Node는 던진다: 모른다
pub async fn describe_repository(env: &Env, place: &RepoPlace, source_dirty_files: usize) -> Result<Option<JsValue>, ReadFailure> {
    let mut repo = open_repo(place);
    let info = match repo.repository().await {
        Ok(info) => info,
        Err(_) => return unknown("저장소 정보를 읽지 못했습니다(Node는 오류를 던집니다)"),
    };
    if info.is_null() {
        return Ok(None);
    }
    repository_view(env, &info, source_dirty_files).map(Some)
}

/// 처음 기억할 git 상태(`RememberedGit`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitMemory {
    pub branch: String,
    pub last_checkpoint: String,
    pub origin_url: Option<String>,
}

impl GitMemory {
    /// 저장 파일의 `git`(`{ branch, lastCheckpoint, originUrl? }`)
    pub fn to_value(&self) -> JsValue {
        object(vec![
            ("branch", Some(JsValue::str(self.branch.clone()))),
            ("lastCheckpoint", Some(JsValue::str(self.last_checkpoint.clone()))),
            ("originUrl", self.origin_url.clone().map(JsValue::Str)),
        ])
    }
}

impl GitMemory {
    /// 이 엔진이 쓴 저장 파일의 `git`을 읽는다(`to_value`의 역). **우리가 쓰는 꼴만** 받는다: 객체이고 `branch`는 빈 글자가 아닌 글자, `lastCheckpoint`는 40자리 소문자 16진수,
    /// `originUrl`은 없거나 글자이고, 그 밖의 키가 없다. 그 밖(Node가 쓴 모르는 꼴·손상)은 `None`이다. 여는 쪽(이 값으로 되돌리기·체크포인트를 부른다)이라 모르면 받지 않는다
    pub fn from_value(value: &JsValue) -> Option<GitMemory> {
        let JsValue::Obj(object) = value else { return None };
        if object.entries().iter().any(|(key, _)| !matches!(key.as_str(), "branch" | "lastCheckpoint" | "originUrl")) {
            return None;
        }
        let branch = object.get("branch").and_then(JsValue::as_str).filter(|branch| !branch.is_empty())?;
        let last_checkpoint = object.get("lastCheckpoint").and_then(JsValue::as_str).filter(|sha| super::checkpoint_state::is_sha(sha))?;
        let origin_url = match object.get("originUrl") {
            None => None,
            Some(JsValue::Str(url)) => Some(url.clone()),
            Some(_) => return None,
        };
        Some(GitMemory { branch: branch.to_owned(), last_checkpoint: last_checkpoint.to_owned(), origin_url })
    }
}

/// 프로젝트 폴더가 작업 폴더의 하위 폴더인가(모노레포 하위 폴더 프로젝트, 체크포인트 저장소의 `b-studio.subdir`). 하위 폴더 이름을 돌려주고 없으면 빈 글자다.
/// 저장소를 읽지 못하면 모른다(보관 세션 이어받기가 프로젝트 폴더를 정하는 데 쓴다)
pub async fn repository_subdir(place: &RepoPlace) -> Result<String, ReadFailure> {
    let mut repo = open_repo(place);
    let info = match repo.repository().await {
        Ok(info) => info,
        Err(_) => return unknown("저장소 정보를 읽지 못했습니다"),
    };
    match info.get("subdir") {
        None => Ok(String::new()),
        Some(Value::String(subdir)) => Ok(subdir.clone()),
        Some(_) => unknown("저장소의 하위 폴더 값이 글자가 아닙니다"),
    }
}

/// `initialGitMemory(checkpoints)`: HEAD와 브랜치를 읽지 못했거나 분리된 HEAD면 없다. 원격 주소를 읽지 못했으면 기억하지 않는다
pub async fn initial_git_memory(place: &RepoPlace) -> Result<Option<GitMemory>, ReadFailure> {
    let repo = open_repo(place);
    // `headState().then(state => state, () => undefined)`
    let Ok(state) = repo.head_state_value().await else { return Ok(None) };
    let head = state.get("head").and_then(Value::as_str).unwrap_or("");
    let branch = state.get("branch").and_then(Value::as_str).unwrap_or("");
    if head.is_empty() || branch.is_empty() {
        return Ok(None);
    }
    check_text(head, "HEAD")?;
    check_text(branch, "브랜치")?;
    let origin = repo.remote_url_value().await;
    let origin_url = match &origin {
        Value::String(url) => {
            check_text(url, "원격 주소")?;
            Some(url.as_str())
        }
        _ => None,
    };
    let read = match origin_url {
        Some(url) => OriginRead::Url(url),
        None => OriginRead::None,
    };
    Ok(decide_initial_memory(head, Some(branch), read).map(|(memory, origin_url)| GitMemory { branch: memory.branch, last_checkpoint: memory.last_checkpoint, origin_url }))
}

// ───────────────────────── 스냅샷 조립과 저장 파일 본문 ─────────────────────────

/// 새 세션의 스냅샷을 채우는 입력. **좁은 대상만** 옮겼다: 작업 복사본·내 폴더 방식, 지연 기동(`idle`), 기본 계정, claude-code, 데모 아님
pub struct SnapshotInput<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    /// 작업 폴더에서 읽은 `load_project`의 값
    pub project: &'a JsValue,
    pub work_dir: &'a str,
    /// 내 폴더 방식이면 세션 상태 폴더(`stateDir`, 세션 폴더). 있으면 `workspace`가 `local`이고 `stateDir`를 싣는다. 작업 복사본 방식은 없다
    pub state_dir: Option<&'a str>,
    /// 서버 모드(`JANGSEUNG_MODE`)
    pub mode: &'a str,
    /// 이 세션이 쓰는 백엔드(`claude-code`만)
    pub backend: &'a str,
    pub model: &'a ModelDefaults,
    /// `parseTokenLimit(JANGSEUNG_SESSION_TOKEN_LIMIT)`: `token_limit(env)`가 읽는다
    pub token_limit: Option<f64>,
    pub owner: &'a str,
    /// `computeOffServices`의 결과(`ServiceSelection::off_services`)
    pub off_services: &'a [String],
    /// 세션 시작 체크포인트(`Prepared::first_checkpoint`)
    pub first_checkpoint: &'a Value,
    /// `describe_repository`의 값
    pub repository: Option<&'a JsValue>,
}

/// `parseTokenLimit(process.env.JANGSEUNG_SESSION_TOKEN_LIMIT)`. 값이 틀리면 Node가 500으로 거절한다(`create.rs`의 `check_token_limit`가 먼저 걸러 낸다): 여기서는 모른다.
/// 2^53을 넘는 값은 JS의 수 글자와 같게 쓴다고 확신할 수 없어 모른다
pub fn token_limit(env: &Env) -> Result<Option<f64>, ReadFailure> {
    let Some(value) = env.get("JANGSEUNG_SESSION_TOKEN_LIMIT") else { return Ok(None) };
    let text = auth::js_trim(value).replace('_', "");
    if text.is_empty() {
        return Ok(None);
    }
    if !text.bytes().all(|b| b.is_ascii_digit()) || text.bytes().all(|b| b == b'0') {
        return unknown("JANGSEUNG_SESSION_TOKEN_LIMIT가 양의 정수가 아닙니다(Node는 500으로 거절합니다)");
    }
    let number: f64 = text.parse().map_err(|_| ReadFailure::Unknown("토큰 한도를 읽지 못했습니다".to_owned()))?;
    if number > 9_007_199_254_740_991.0 {
        return unknown("토큰 한도가 2^53보다 커서 JS의 수 글자와 같게 쓴다고 확신할 수 없습니다");
    }
    Ok(Some(number))
}

/// `projectViews(project, 'stopped', offServices)`: 지연 기동 세션은 서비스가 꺼진 채 시작한다. 서비스 선택에서 꺼 둔 서비스는 `off`다
fn project_views(env: &Env, project: &JsValue, off_services: &[String]) -> Result<Vec<(&'static str, Option<JsValue>)>, ReadFailure> {
    project_views_in(env, project, off_services, "stopped")
}

/// `projectViews(project, 'starting', offServices)`: 다시 켜기(ADR-347)는 바로 켜므로 서비스가 `starting`으로 시작한다. 터미널을 쓸 수 없으면 `terminalMode`는 싣지 않는다(옛 값을 지우지도 않는다: Node의 펼치기와 같다)
pub fn starting_project_views(env: &Env, project: &JsValue, off_services: &[String]) -> Result<Vec<(&'static str, Option<JsValue>)>, ReadFailure> {
    project_views_in(env, project, off_services, "starting")
}

fn project_views_in(env: &Env, project: &JsValue, off_services: &[String], initial: &'static str) -> Result<Vec<(&'static str, Option<JsValue>)>, ReadFailure> {
    let terminal = resolve_terminal(env);
    let mut views: Vec<(&'static str, Option<JsValue>)> = vec![("experimental", Some(JsValue::Bool(experimental_enabled(env)))), ("terminal", Some(JsValue::Bool(terminal.allowed)))];
    if terminal.allowed {
        // `sessionTerminalMode()`: 열 수 있으면 방식이 정해져 있다
        let mode = match terminal.mode {
            Some(TerminalMode::Container) => "container",
            Some(TerminalMode::Host) => "host",
            None => return unknown("세션 터미널을 열 수 있는데 방식을 알 수 없습니다"),
        };
        views.push(("terminalMode", Some(JsValue::str(mode))));
    }
    let Some(JsValue::Arr(managed)) = project.prop("managed") else { return unknown("프로젝트 값에서 managed를 읽지 못했습니다") };
    let mut services = Vec::with_capacity(managed.len());
    for entry in managed {
        let (Some(name), Some(service)) = (entry_name(entry), entry_value(entry)) else { return unknown("managed 항목이 [이름, 서비스] 꼴이 아닙니다") };
        let state = if off_services.iter().any(|off| off == name) { "off" } else { initial };
        services.push(object(vec![
            ("name", Some(JsValue::str(name))),
            ("template", service.prop("template").cloned()),
            ("preview", service.prop("preview").cloned()),
            ("state", Some(JsValue::str(state))),
            ("hasContract", Some(JsValue::Bool(service.prop("contract").is_some_and(JsValue::truthy)))),
        ]));
    }
    views.push(("services", Some(JsValue::Arr(services))));
    let externals = match project.prop("external") {
        None | Some(JsValue::Null) => Vec::new(),
        Some(JsValue::Arr(entries)) => entries.iter().map(external_view).collect::<Result<Vec<_>, _>>()?,
        Some(_) => return unknown("프로젝트 값의 external이 배열이 아닙니다"),
    };
    views.push(("externals", Some(JsValue::Arr(externals))));
    Ok(views)
}

fn entry_name(entry: &JsValue) -> Option<&str> {
    match entry {
        JsValue::Arr(pair) => pair.first().and_then(JsValue::as_str),
        _ => None,
    }
}

fn entry_value(entry: &JsValue) -> Option<&JsValue> {
    match entry {
        JsValue::Arr(pair) if pair.len() >= 2 && matches!(pair[1], JsValue::Obj(_)) => Some(&pair[1]),
        _ => None,
    }
}

/// `array.join(sep)`: 글자 항목만 받는다(다른 값의 글자 바꾸기는 옮기지 않았다)
fn join_strings(value: Option<&JsValue>, separator: &str) -> Result<String, ReadFailure> {
    match value {
        Some(JsValue::Arr(items)) => {
            let texts: Option<Vec<&str>> = items.iter().map(JsValue::as_str).collect();
            match texts {
                Some(texts) => Ok(texts.join(separator)),
                None => unknown("외부 서비스 규칙의 목록에 글자가 아닌 항목이 있습니다"),
            }
        }
        _ => unknown("외부 서비스 규칙이 배열이 아닙니다"),
    }
}

/// 외부 서비스 하나의 화면 값(`externals`의 항목)
fn external_view(entry: &JsValue) -> Result<JsValue, ReadFailure> {
    let (Some(name), Some(service)) = (entry_name(entry), entry_value(entry)) else { return unknown("external 항목이 [이름, 서비스] 꼴이 아닙니다") };
    let Some(policy) = service.prop("policy").filter(|policy| matches!(policy, JsValue::Obj(_))) else { return unknown("외부 서비스에 policy가 없습니다") };
    let access = match policy.prop("allow") {
        Some(allow) if allow.truthy() => {
            let JsValue::Arr(rules) = allow else { return unknown("외부 서비스의 allow가 배열이 아닙니다") };
            let mut lines = Vec::with_capacity(rules.len());
            for rule in rules {
                let callers = join_strings(rule.prop("callers"), ", ")?;
                let methods = join_strings(rule.prop("methods"), "/")?;
                let paths = join_strings(rule.prop("paths"), ", ")?;
                lines.push(JsValue::Str(format!("{callers}: {methods} {paths}")));
            }
            JsValue::Arr(lines)
        }
        _ => JsValue::Arr(vec![JsValue::str("모든 호출자: GET/HEAD")]),
    };
    Ok(object(vec![
        ("name", Some(JsValue::str(name))),
        ("baseUrl", service.prop("baseUrl").cloned()),
        ("access", Some(access)),
        ("mask", policy.prop("mask").cloned()),
        ("maskPatterns", policy.prop("maskPatterns").cloned()),
        ("authenticated", Some(JsValue::Bool(policy.prop("auth").is_some_and(JsValue::truthy)))),
    ]))
}

/// `register_session` 콜백이 `newSession`에 넘기는 스냅샷(`SessionSnapshot`). 키 순서는 Node의 객체와 같고 `undefined`인 필드는 빠진다
pub fn new_session_snapshot(env: &Env, input: &SnapshotInput<'_>) -> Result<JsValue, ReadFailure> {
    if input.backend != "claude-code" || input.mode == "demo" {
        return unknown("이 스냅샷 조립은 claude-code(데모 아님)만 옮겼습니다");
    }
    if value_ambiguous(input.project) {
        return unknown("프로젝트 값에 읽는 방식이 갈릴 수 있는 글자가 있습니다");
    }
    for (text, what) in [(input.id, "세션 id"), (input.project_id, "프로젝트 id"), (input.work_dir, "작업 폴더"), (input.owner, "소유자")] {
        check_text(text, what)?;
    }
    if let Some(state_dir) = input.state_dir {
        check_text(state_dir, "세션 상태 폴더")?;
    }
    for text in [&input.model.model_id, &input.model.effort].into_iter().flatten() {
        check_text(text, "모델·노력 기본값")?;
    }
    let Some(project_name) = input.project.prop("spec").and_then(|spec| spec.prop("name")).and_then(JsValue::as_str) else { return unknown("프로젝트 값에서 spec.name을 읽지 못했습니다") };
    let checkpoint = to_value(input.first_checkpoint)?;
    let views = project_views(env, input.project, input.off_services)?;
    let mut pairs: Vec<(&str, Option<JsValue>)> = vec![
        ("id", Some(JsValue::str(input.id))),
        ("projectId", Some(JsValue::str(input.project_id))),
        ("projectName", Some(JsValue::str(project_name))),
        ("workDir", Some(JsValue::str(input.work_dir))),
        // `workspace`, `stateDir`(내 폴더 방식만, 없으면 키가 빠진다)의 순서는 Node의 객체와 같다
        ("workspace", Some(JsValue::str(if input.state_dir.is_some() { "local" } else { "copy" }))),
        ("stateDir", input.state_dir.map(JsValue::str)),
        // 지연 기동 세션은 샌드박스가 꺼진 채 idle로 시작한다
        ("status", Some(JsValue::str("idle"))),
        ("mode", Some(JsValue::str(input.mode))),
        ("backend", Some(JsValue::str(input.backend))),
        ("modelId", input.model.model_id.clone().map(JsValue::Str)),
        ("effort", input.model.effort.clone().map(JsValue::Str)),
        ("running", Some(JsValue::Bool(false))),
        ("tokenLimit", input.token_limit.map(JsValue::Num)),
        ("owner", Some(JsValue::str(input.owner))),
    ];
    pairs.extend(views);
    pairs.push(("checkpoints", Some(JsValue::Arr(vec![checkpoint]))));
    pairs.push(("repository", input.repository.cloned()));
    Ok(object(pairs))
}

/// 엔진이 만든 `serde_json` 값을 엔진의 JS 값으로 바꾼다(짝 없는 서로게이트를 담는 방식이 같다)
fn to_value(value: &Value) -> Result<JsValue, ReadFailure> {
    parse_encoded(&value.to_string()).map_err(|_| ReadFailure::Unknown("값을 JS 값으로 읽지 못했습니다".to_owned()))
}

/// 저장 파일 본문의 입력(`persistedBody(session)`). `agentLedger`는 터미널 텔레메트리를 받은 뒤에만 있다(#1816). `keptAgentChanges`는 내 폴더 방식에서 기억이 있을 때만 있다(ADR-353). `terminalConversation`은 훅이 기억한 뒤에만 있다(ADR-279)
pub struct PersistedInput<'a> {
    /// 사용량 장부(`agentLedger`, #1816). 요청을 받은 뒤에만 있다. 없으면 키를 적지 않는다
    pub agent_ledger: Option<&'a JsValue>,
    /// 세션 터미널의 CLI 대화(CLI 종류, 대화 id). 없으면 키를 적지 않는다
    pub terminal_conversation: Option<(&'a str, &'a str)>,
    pub snapshot: &'a JsValue,
    /// `session.updatedAt`(ISO 글자)
    pub saved_at: &'a str,
    /// `process.pid`
    pub pid: u32,
    pub source_dirty_files: usize,
    pub sandbox_id: &'a str,
    /// 샌드박스 제공자 이름(`provider.name`)
    pub provider: &'a str,
    pub preview_token: &'a str,
    pub git: Option<&'a GitMemory>,
    /// 검증 안 된 에이전트 변경 기억(`session.keptAgentChanges`, 내 폴더 방식만, ADR-353). 비면 키를 적지 않는다(옛 파일과 바이트가 같다)
    pub kept_agent_changes: &'a [String],
    /// 게이트를 거친 체크포인트 sha(`session.gatedCheckpoints`, H6d-1). 비면 키를 적지 않는다(옛 파일과 바이트가 같다). 40자리 소문자 16진수가 아닌 글자가 있으면 모른다(`Unknown`)
    pub gated_checkpoints: &'a [String],
}

/// 저장 파일의 바이트(`persistedBody` → `splitPersisted` → 기록의 history를 끼운 글): 새 세션이라 history는 비어 있다. **쓰지 않는다**
pub fn persisted_session_bytes(input: &PersistedInput<'_>) -> Result<Vec<u8>, ReadFailure> {
    persisted_session_bytes_with(input, &SessionRecord::new(true))
}

/// `persisted_session_bytes`와 같되 기록(`history`)을 받는다: 만드는 중에 낸 알림(`emit`)이 저장 파일의 history에 든다(ADR-263). 쓰지 않는다
pub fn persisted_session_bytes_with(input: &PersistedInput<'_>, record: &SessionRecord) -> Result<Vec<u8>, ReadFailure> {
    for (text, what) in [(input.saved_at, "저장 시각"), (input.sandbox_id, "샌드박스 id"), (input.provider, "제공자"), (input.preview_token, "미리보기 토큰")] {
        check_text(text, what)?;
    }
    if let Some((cli, id)) = input.terminal_conversation {
        check_text(cli, "대화의 CLI 종류")?;
        check_text(id, "대화 id")?;
    }
    // 읽는 쪽(`read_gated_checkpoints`)이 버리는 글자를 쓰지 않는다: 게이트를 거친 것으로 보이는 모르는 값을 적지 않는다
    if let Some(bad) = input.gated_checkpoints.iter().find(|sha| !super::checkpoint_state::is_sha(sha)) {
        return unknown(format!("게이트를 거친 체크포인트에 sha가 아닌 글자가 있습니다: {bad:?}"));
    }
    let head = object(vec![
        ("version", Some(JsValue::Num(1.0))),
        ("savedAt", Some(JsValue::str(input.saved_at))),
        ("owner", Some(object(vec![("pid", Some(JsValue::Num(f64::from(input.pid))))]))),
        ("snapshot", Some(input.snapshot.clone())),
    ]);
    let tail = object(vec![
        ("demoIndex", Some(JsValue::Num(0.0))),
        ("sourceDirtyFiles", Some(JsValue::Num(input.source_dirty_files as f64))),
        ("agentLedger", input.agent_ledger.cloned()),
        // `agentLedger` 다음, `sandbox` 앞(`persistedBody`의 키 순서)
        ("terminalConversation", input.terminal_conversation.map(|(cli, id)| object(vec![("cli", Some(JsValue::str(cli))), ("id", Some(JsValue::str(id)))]))),
        ("sandbox", Some(object(vec![("id", Some(JsValue::str(input.sandbox_id))), ("provider", Some(JsValue::str(input.provider)))]))),
        ("previewToken", Some(JsValue::str(input.preview_token))),
        ("git", input.git.map(GitMemory::to_value)),
        // `git` 다음, `gatedCheckpoints` 앞. 비면 키를 적지 않는다: `...(keptAgentChanges?.length > 0 ? { keptAgentChanges } : {})`
        ("keptAgentChanges", (!input.kept_agent_changes.is_empty()).then(|| JsValue::Arr(input.kept_agent_changes.iter().map(JsValue::str).collect()))),
        // 비면 키를 적지 않는다: `...(gatedCheckpoints?.length > 0 ? { gatedCheckpoints } : {})`
        ("gatedCheckpoints", (!input.gated_checkpoints.is_empty()).then(|| JsValue::Arr(input.gated_checkpoints.iter().map(JsValue::str).collect()))),
    ]);
    build_session_bytes(record, &json_out::stringify(&head), &json_out::stringify(&tail), true).map_err(ReadFailure::Unknown)
}

/// `randomBytes(16).toString('hex')`: `/dev/urandom`의 16바이트를 16진수 32자로
pub fn new_preview_token() -> Result<String, String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes)).map_err(|error| format!("무작위 값을 읽지 못했습니다: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 퍼센트_풀기는_decode_uri_component와_같다() {
        assert_eq!(decode_uri_component("/a%20b/%ED%95%9C").as_deref(), Some("/a b/한"));
        assert_eq!(decode_uri_component("/a%25b").as_deref(), Some("/a%b"));
        for bad in ["/%", "/%4", "/%zz", "/%+1", "/%C3", "/%C3A", "/%ED%A0%80", "/%C0%80", "/%F8%80%80%80%80"] {
            assert!(decode_uri_component(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn 토큰_한도는_양의_정수만_읽는다() {
        let env = |value: &str| Env::from_pairs([("JANGSEUNG_SESSION_TOKEN_LIMIT", value)]);
        assert_eq!(token_limit(&Env::default()).unwrap(), None);
        assert_eq!(token_limit(&env("  ")).unwrap(), None);
        assert_eq!(token_limit(&env(" 1_000 ")).unwrap(), Some(1000.0));
        assert!(token_limit(&env("0")).is_err());
        assert!(token_limit(&env("1.5")).is_err());
        assert!(token_limit(&env("99999999999999999999")).is_err());
    }

    #[test]
    fn 저장_파일의_git_기억은_이_엔진이_쓴_꼴만_읽는다() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let read = |text: &str| GitMemory::from_value(&js_json::parse(text).unwrap());
        let ok = format!(r#"{{"branch":"b-studio/x","lastCheckpoint":"{sha}","originUrl":"https://example.invalid/a.git"}}"#);
        assert_eq!(read(&ok), Some(GitMemory { branch: "b-studio/x".to_owned(), last_checkpoint: sha.to_owned(), origin_url: Some("https://example.invalid/a.git".to_owned()) }));
        assert_eq!(read(&format!(r#"{{"branch":"b","lastCheckpoint":"{sha}"}}"#)).map(|memory| memory.origin_url), Some(None));
        for bad in [
            r#"{"branch":"","lastCheckpoint":"0123456789abcdef0123456789abcdef01234567"}"#.to_owned(),
            r#"{"branch":"b","lastCheckpoint":"0123456789ABCDEF0123456789abcdef01234567"}"#.to_owned(),
            r#"{"branch":"b","lastCheckpoint":"abc"}"#.to_owned(),
            format!(r#"{{"branch":"b","lastCheckpoint":"{sha}","originUrl":5}}"#),
            format!(r#"{{"branch":"b","lastCheckpoint":"{sha}","extra":1}}"#),
            format!(r#"{{"branch":7,"lastCheckpoint":"{sha}"}}"#),
            "[]".to_owned(),
            "null".to_owned(),
        ] {
            assert_eq!(read(&bad), None, "{bad}");
        }
    }
}
