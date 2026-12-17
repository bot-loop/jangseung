//! `packages/spec/src/load.ts`의 파일 읽기. 판정(교차 검증)은 `jangseung_guard::spec_load`가 하고,
//! 여기는 경로 확인·realpath·O_NOFOLLOW 열기·크기 제한·읽기만 한다. 오류 글은 옛 TS와 같다.

use jangseung_guard::js_json::{JsObject, JsValue};
use jangseung_guard::node_path;
use jangseung_guard::spec_load::{self, SpecFailure, SPEC_FILE};
use std::io::ErrorKind;
use tokio::io::AsyncReadExt;

const MAX_YAML_BYTES: usize = 4 * 1024 * 1024;

fn is_inside(cwd: &str, parent: &str, target: &str) -> bool {
    let relative = node_path::relative(cwd, parent, target);
    relative.is_empty() || (relative != ".." && !relative.starts_with("../") && !node_path::is_absolute(&relative))
}

fn eof_error(error: &std::io::Error) -> bool {
    error.kind() == ErrorKind::NotFound
}

fn missing(file: &str) -> SpecFailure {
    SpecFailure::message(format!("파일이 없습니다: {file}"))
}

fn open_flags() -> i32 {
    #[cfg(unix)]
    {
        libc::O_NOFOLLOW | libc::O_NONBLOCK
    }
    #[cfg(not(unix))]
    {
        0
    }
}

async fn read_project_text(cwd: &str, root: &str, relative: &str) -> Result<String, SpecFailure> {
    let file = node_path::resolve(cwd, &[root, relative]);
    if node_path::is_absolute(relative) || !is_inside(cwd, root, &file) {
        return Err(SpecFailure::message(format!("{relative}: 프로젝트 폴더 안의 경로만 쓸 수 있습니다")));
    }
    let outside = || SpecFailure::message(format!("{relative}: 프로젝트 폴더 밖을 가리키는 링크는 읽지 않습니다"));
    let open_failed = || SpecFailure::message(format!("{relative}: 파일을 열 수 없습니다"));
    let read_failed = || SpecFailure::message(format!("{relative}: 파일을 읽을 수 없습니다"));

    let (real_root, real_file) = match tokio::join!(tokio::fs::canonicalize(root), tokio::fs::canonicalize(&file)) {
        (Ok(root), Ok(file)) => (root.to_string_lossy().into_owned(), file.to_string_lossy().into_owned()),
        (Err(error), _) | (_, Err(error)) if eof_error(&error) => return Err(missing(&file)),
        _ => return Err(open_failed()),
    };
    if !is_inside(cwd, &real_root, &real_file) {
        return Err(outside());
    }

    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        options.custom_flags(open_flags());
    }
    let mut handle = match options.open(&real_file).await {
        Ok(handle) => handle,
        Err(error) => {
            if eof_error(&error) {
                return Err(missing(&file));
            }
            if error.raw_os_error() == Some(libc::ELOOP) {
                return Err(outside());
            }
            return Err(open_failed());
        }
    };

    let opened = match handle.metadata().await {
        Ok(metadata) => metadata,
        Err(error) => {
            if eof_error(&error) {
                return Err(missing(&file));
            }
            return Err(read_failed());
        }
    };
    if !opened.is_file() {
        return Err(SpecFailure::message(format!("{relative}: 일반 파일이 아닙니다")));
    }
    if opened.len() > MAX_YAML_BYTES as u64 {
        return Err(SpecFailure::message(format!("{relative}: 파일이 너무 큽니다({MAX_YAML_BYTES}바이트까지)")));
    }

    // 확인과 여는 것 사이에 경로가 링크로 바뀌었을 수 있다: 연 파일이 지금 그 경로의 프로젝트 안 파일과 같은지 다시 본다
    let (root_now, file_now) = match tokio::join!(tokio::fs::canonicalize(root), tokio::fs::canonicalize(&file)) {
        (Ok(root), Ok(file)) => (root.to_string_lossy().into_owned(), file.to_string_lossy().into_owned()),
        (Err(error), _) | (_, Err(error)) if eof_error(&error) => return Err(missing(&file)),
        _ => return Err(read_failed()),
    };
    let now = match tokio::fs::symlink_metadata(&file_now).await {
        Ok(metadata) => metadata,
        Err(error) => {
            if eof_error(&error) {
                return Err(missing(&file));
            }
            return Err(read_failed());
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !is_inside(cwd, &root_now, &file_now) || now.dev() != opened.dev() || now.ino() != opened.ino() {
            return Err(outside());
        }
    }

    let mut buffer = Vec::new();
    let mut limited = (&mut handle).take((MAX_YAML_BYTES + 1) as u64);
    if let Err(error) = limited.read_to_end(&mut buffer).await {
        if eof_error(&error) {
            return Err(missing(&file));
        }
        return Err(read_failed());
    }
    if buffer.len() > MAX_YAML_BYTES {
        return Err(SpecFailure::message(format!("{relative}: 파일이 너무 큽니다({MAX_YAML_BYTES}바이트까지)")));
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

fn yaml_where(line: usize, col: usize) -> String {
    if line == 0 {
        return String::new();
    }
    if col > 0 {
        format!("({line}번째 줄 {col}번째 칸)")
    } else {
        format!("({line}번째 줄)")
    }
}

fn parse_yaml(text: &str, label: &str, merge: bool) -> Result<JsValue, SpecFailure> {
    match jangseung_guard::yaml::parse(text, merge) {
        jangseung_guard::yaml::Outcome::Value(json) => {
            jangseung_guard::js_json::parse_native(&json).map_err(|error| SpecFailure::message(format!("{label}: {error}")))
        }
        jangseung_guard::yaml::Outcome::Unsupported { reason, line, col } => Err(SpecFailure::message(format!(
            "{label}: 이 YAML 꼴은 지원하지 않습니다: {reason}{}",
            yaml_where(line, col)
        ))),
        jangseung_guard::yaml::Outcome::Syntax { message, line, col } => Err(SpecFailure::message(format!(
            "{label}의 YAML 문법이 올바르지 않습니다{}: {message}",
            yaml_where(line, col)
        ))),
    }
}

fn path_text(issue: &jangseung_guard::spec_schema::Issue) -> String {
    if issue.path.is_empty() {
        return "(root)".to_owned();
    }
    issue
        .path
        .iter()
        .map(|seg| match seg {
            jangseung_guard::spec_schema::Seg::Key(key) => key.clone(),
            jangseung_guard::spec_schema::Seg::Index(index) => index.to_string(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// studio.yaml **글**이 선언한 시크릿 이름(#1859). 파일을 읽지 않는다: 체크포인트에 커밋된 판·생성 파일 스냅샷처럼 작업 복사본이 아닌 곳의 글을 읽을 때 쓴다.
/// `load_project`와 같은 YAML·스키마 판정(`StudioSpecSchema`)을 지나야 한다. 상한을 넘거나 형식이 틀리면 `Err`다(모르는 입력을 선언이 없다고 읽지 않는다)
pub fn spec_secret_names(text: &str) -> Result<Vec<String>, SpecFailure> {
    secret_names_of(text).map_err(WorkingSpecError::into_failure)
}

/// `spec_secret_names`의 몸. 실패를 형식 오류(YAML·스키마, `load_project`도 같은 글에서 실패한다)와 그 밖(상한 초과·스키마를 지난 뒤의 모르는 모양)으로 나눈다
fn secret_names_of(text: &str) -> Result<Vec<String>, WorkingSpecError> {
    if text.len() > MAX_YAML_BYTES {
        return Err(WorkingSpecError::Unread(SpecFailure::message(format!("{SPEC_FILE}: 파일이 너무 큽니다({MAX_YAML_BYTES}바이트까지)"))));
    }
    let value = parse_yaml(text, SPEC_FILE, false).map_err(WorkingSpecError::Invalid)?;
    let spec = jangseung_guard::spec_schema::validate("StudioSpecSchema", Some(&value));
    if !spec.issues.is_empty() {
        let issues = spec.issues.iter().map(|issue| format!("{}: {}", path_text(issue), issue.message)).collect();
        return Err(WorkingSpecError::Invalid(SpecFailure::issues(format!("{SPEC_FILE} 형식이 올바르지 않습니다"), issues)));
    }
    let value = spec.value.ok_or_else(|| WorkingSpecError::Unread(SpecFailure::message(format!("{SPEC_FILE} 형식이 올바르지 않습니다"))))?;
    match value.prop("secrets") {
        None => Ok(Vec::new()),
        Some(JsValue::Obj(secrets)) => Ok(secrets.entries_js_order().into_iter().map(|(name, _)| name.to_owned()).collect()),
        Some(_) => Err(WorkingSpecError::Unread(SpecFailure::message(format!("{SPEC_FILE}의 secrets를 읽지 못했습니다")))),
    }
}

/// 작업 복사본의 studio.yaml이 선언한 시크릿을 확인하지 못한 까닭(#1879)
#[derive(Debug, Clone)]
pub enum WorkingSpecError {
    /// 끝까지 읽지 못했거나(밖을 가리키는 링크·일반 파일이 아님·상한 초과·열기 오류) 스키마를 지난 뒤의 모양을 알아보지 못했다
    Unread(SpecFailure),
    /// 끝까지 읽었지만 YAML·스키마 형식이 틀렸다. 게이트는 같은 파일을 `load_project`로 다시 읽다 같은 까닭으로 실패해 선언 오류로 돌려보낸다
    Invalid(SpecFailure),
}

impl WorkingSpecError {
    pub fn failure(&self) -> &SpecFailure {
        match self {
            WorkingSpecError::Unread(failure) | WorkingSpecError::Invalid(failure) => failure,
        }
    }

    pub fn into_failure(self) -> SpecFailure {
        match self {
            WorkingSpecError::Unread(failure) | WorkingSpecError::Invalid(failure) => failure,
        }
    }

    /// 형식 오류인가(끝까지 읽은 글의 YAML·스키마 오류)
    pub fn is_invalid(&self) -> bool {
        matches!(self, WorkingSpecError::Invalid(_))
    }
}

/// 작업 복사본(`dir`)의 studio.yaml이 **지금** 선언한 시크릿 이름(#1862). `load_project`와 같은 규칙(`read_project_text`: 프로젝트 안 경로·밖을 가리키는 링크 거절·
/// O_NOFOLLOW·일반 파일·상한은 읽기 전)으로 읽고 `spec_secret_names`로 판정한다. 프로젝트 폴더는 있는데 studio.yaml이 없으면 빈 목록이다(선언이 없다).
/// 그 밖에 읽지 못하거나 형식이 틀리면 `Err`다(모르는 입력을 선언이 없다고 읽지 않는다). 형식 오류(`Invalid`)와 읽지 못함(`Unread`)을 나눠 돌려준다(#1879)
pub async fn working_spec_secret_names(dir: &str) -> Result<Vec<String>, WorkingSpecError> {
    let cwd = std::env::current_dir().map_err(|_| WorkingSpecError::Unread(SpecFailure::message("현재 폴더를 알 수 없습니다")))?;
    let cwd = cwd.to_string_lossy().into_owned();
    let root = node_path::resolve(&cwd, &[dir]);
    if tokio::fs::metadata(&root).await.is_ok_and(|meta| meta.is_dir()) {
        let file = node_path::resolve(&cwd, &[&root, SPEC_FILE]);
        if matches!(tokio::fs::symlink_metadata(&file).await, Err(error) if eof_error(&error)) {
            return Ok(Vec::new());
        }
    }
    let text = read_project_text(&cwd, &root, SPEC_FILE).await.map_err(WorkingSpecError::Unread)?;
    secret_names_of(&text)
}

pub async fn load_project(dir: &str) -> Result<JsValue, SpecFailure> {
    let cwd = std::env::current_dir().map_err(|_| SpecFailure::message("현재 폴더를 알 수 없습니다"))?;
    let cwd = cwd.to_string_lossy().into_owned();
    let root = node_path::resolve(&cwd, &[dir]);

    let spec_text = read_project_text(&cwd, &root, SPEC_FILE).await?;
    let spec_value = parse_yaml(&spec_text, SPEC_FILE, false)?;
    let spec = jangseung_guard::spec_schema::validate("StudioSpecSchema", Some(&spec_value));
    if !spec.issues.is_empty() {
        let issues = spec.issues.iter().map(|issue| format!("{}: {}", path_text(issue), issue.message)).collect();
        return Err(SpecFailure::issues(format!("{SPEC_FILE} 형식이 올바르지 않습니다"), issues));
    }
    let spec_value = spec.value.ok_or_else(|| SpecFailure::message(format!("{SPEC_FILE} 형식이 올바르지 않습니다")))?;
    let compose_name = spec_value.prop("compose").and_then(JsValue::as_str).unwrap_or("compose.yaml").to_owned();
    let compose_path = node_path::resolve(&cwd, &[&root, &compose_name]);

    let compose_text = read_project_text(&cwd, &root, &compose_name).await?;
    let compose_value = parse_yaml(&compose_text, &compose_name, true)?;
    let compose = jangseung_guard::spec_schema::validate_compose(&compose_value);
    if !compose.issues.is_empty() {
        return Err(SpecFailure::message(format!("{compose_name}에 services 항목이 없습니다")));
    }
    let compose_value = compose.value.ok_or_else(|| SpecFailure::message(format!("{compose_name}에 services 항목이 없습니다")))?;
    spec_load::build_project(&root, &spec_value, &compose_value, &compose_path)
}

/// napi가 돌려줄 JSON. `{ ok: true, project }` 또는 `{ ok: false, message, issues }`
pub fn result_json(result: Result<JsValue, SpecFailure>) -> String {
    let mut out = JsObject::new();
    match result {
        Ok(project) => {
            out.set("ok", JsValue::Bool(true));
            out.set("project", project);
        }
        Err(failure) => {
            out.set("ok", JsValue::Bool(false));
            out.set("message", JsValue::Str(failure.message));
            out.set("issues", JsValue::Arr(failure.issues.into_iter().map(JsValue::Str).collect()));
        }
    }
    jangseung_guard::js_json::to_native(&JsValue::Obj(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = "version: 1\nname: demo\nservices:\n  app: { source: managed, template: nextjs, path: app, port: 3000, preview: browser }\n";

    fn with_secret(name: &str) -> String {
        format!("{SPEC}secrets:\n  {name}:\n    services: [app]\n")
    }

    fn dir() -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap().join("p");
        std::fs::create_dir_all(&root).unwrap();
        (temp, root)
    }

    #[tokio::test]
    async fn 작업_복사본의_선언을_읽고_없으면_빈_목록이다() {
        let (_temp, root) = dir();
        let at = root.to_str().unwrap();
        assert_eq!(working_spec_secret_names(at).await.unwrap(), Vec::<String>::new(), "studio.yaml이 없으면 선언이 없다");
        std::fs::write(root.join(SPEC_FILE), SPEC).unwrap();
        assert_eq!(working_spec_secret_names(at).await.unwrap(), Vec::<String>::new());
        std::fs::write(root.join(SPEC_FILE), with_secret("PAYMENT_KEY")).unwrap();
        assert_eq!(working_spec_secret_names(at).await.unwrap(), vec!["PAYMENT_KEY".to_owned()]);
    }

    #[tokio::test]
    async fn 프로젝트_안을_가리키는_링크는_따라가고_밖을_가리키는_링크는_읽지_않는다() {
        let (temp, root) = dir();
        let at = root.to_str().unwrap();
        std::fs::write(root.join("real.yaml"), with_secret("INSIDE_KEY")).unwrap();
        std::os::unix::fs::symlink(root.join("real.yaml"), root.join(SPEC_FILE)).unwrap();
        assert_eq!(working_spec_secret_names(at).await.unwrap(), vec!["INSIDE_KEY".to_owned()], "load_project와 같이 프로젝트 안 링크는 읽는다");
        std::fs::remove_file(root.join(SPEC_FILE)).unwrap();
        let outside = std::fs::canonicalize(temp.path()).unwrap().join("outside.yaml");
        std::fs::write(&outside, SPEC).unwrap();
        std::os::unix::fs::symlink(&outside, root.join(SPEC_FILE)).unwrap();
        assert!(!working_spec_secret_names(at).await.unwrap_err().is_invalid(), "밖을 가리키는 링크는 선언이 없다고 읽지 않고, 형식 오류로도 읽지 않는다");
        // 가리키는 곳이 없는 링크도 없는 파일이 아니다(모르는 입력)
        std::fs::remove_file(root.join(SPEC_FILE)).unwrap();
        std::os::unix::fs::symlink(root.join("nowhere.yaml"), root.join(SPEC_FILE)).unwrap();
        assert!(working_spec_secret_names(at).await.is_err());
    }

    #[tokio::test]
    async fn 형식이_틀리거나_일반_파일이_아니거나_너무_크면_모른다() {
        let (_temp, root) = dir();
        let at = root.to_str().unwrap();
        std::fs::write(root.join(SPEC_FILE), format!("{SPEC}secrets:\n  lower_case:\n    services: [app]\n")).unwrap();
        assert!(working_spec_secret_names(at).await.unwrap_err().is_invalid(), "스키마 형식 오류");
        std::fs::write(root.join(SPEC_FILE), "version: [\n").unwrap();
        assert!(working_spec_secret_names(at).await.unwrap_err().is_invalid(), "YAML 형식 오류");
        std::fs::remove_file(root.join(SPEC_FILE)).unwrap();
        std::fs::create_dir(root.join(SPEC_FILE)).unwrap();
        assert!(!working_spec_secret_names(at).await.unwrap_err().is_invalid(), "폴더는 형식 오류가 아니라 읽지 못한 것이다");
        std::fs::remove_dir(root.join(SPEC_FILE)).unwrap();
        std::fs::write(root.join(SPEC_FILE), format!("{SPEC}#{}\n", "x".repeat(MAX_YAML_BYTES))).unwrap();
        assert!(!working_spec_secret_names(at).await.unwrap_err().is_invalid(), "상한 초과는 형식 오류가 아니다");
    }
}
