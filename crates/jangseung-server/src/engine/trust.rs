//! 보관 세션을 지울 때의 claude 폴더 신뢰 기록 확인(ADR-257, #1520). Node는 복사 방식 세션을 지울 때 `forgetFolderTrust`가 사용자의 claude 설정 파일(`.claude.json`)의
//! `projects`에서 그 세션 폴더(와 그 아래)의 키를 지운다(`claude-trust.ts`의 `untrustSessionFolders`). `check`는 읽기만 한다.
//! 지우기는 `forget_for_delete`를 부른다(#1936): 맞는 키가 있으면 Node와 같은 키 집합을 거두고(`trust_write::untrust_session_folders`, 같은 글자로 다시 쓴다고 확신할 때만), 다시 `check`와 같게 본다.
//!
//! 판정은 셋이다.
//! - `Clear`: Node도 파일을 쓰지 않는다(내 폴더 세션, 설정 파일이 없음, 깨진 JSON, 객체가 아님, `projects`가 없거나 객체가 아님, 맞는 키가 없음). 그대로 지운다.
//! - `Blocked(까닭)`: 맞는 키가 남아 있거나(`check`는 있으면, `forget_for_delete`는 거둔 뒤에도 남으면), 이 엔진이 Node와 같은 파일을 읽는다고 확신할 수 없다(AI 계정 세션, 상대 경로, 홈을 모름, 읽기 오류, 너무 깊은 JSON).
//!   부르는 쪽은 **표에서 빼기 전에** 501로 답하고 세션을 지우지 않는다.
//!
//! 막는 쪽인가 여는 쪽인가: 이 확인은 지우기를 **막는 쪽(거부 목록)**이다. 키 맞추기(NFC·소문자, 글자 경로와 실제 경로)는 넓게 맞춘다 — 넓히면 501이 늘 뿐이다.
//! Node의 지우는 쪽이 넓게 맞추는 것(믿음을 줄이는 방향)보다 이쪽이 더 넓어야 한다: Node가 지울 키를 이쪽이 놓치면 사용자 파일에 남아야 할 정리가 안 된 채 세션이 사라진다.
//! 그래서 Node의 접기(NFC + 소문자)에 더해 NFKD + 소문자로도 맞춘다. 모르는 입력은 걸린 것으로 센다.
use std::path::{Path, PathBuf};

use jangseung_guard::js_json::{self, JsValue, LoneParseError};
use unicode_normalization::UnicodeNormalization;

use crate::auth::{self, Env};

/// 설정 파일을 읽는 상한. 넘으면 읽지 않고 걸린 것으로 센다
pub(crate) const MAX_CONFIG_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Trust {
    Clear,
    /// 지울 수 없다. `public`은 응답 본문에 싣는 경로 없는 글이고, `log`는 서버 로그에만 남기는 자세한 글이다
    /// (설정 파일의 위치·홈 같은 서버의 절대 경로는 응답에 싣지 않는다)
    Blocked { public: &'static str, log: String },
}

fn blocked(public: &'static str, log: impl Into<String>) -> Trust {
    Trust::Blocked { public, log: log.into() }
}

/// `claudeConfigFile(configDir, env, home)`: `path.join(configDir || JANGSEUNG_CLAUDE_CONFIG_DIR?.trim() || (JANGSEUNG_TERMINAL_ENV에 CLAUDE_CONFIG_DIR이 적혔을 때만) CLAUDE_CONFIG_DIR?.trim() || home, '.claude.json')`.
/// 이 확인은 계정별 `configDir`을 모른다(`config_dir`는 늘 없다). 상대 경로면 Node의 작업 폴더에 달려 있어 같은 파일이라고 확신할 수 없다
pub fn claude_config_file(env: &Env) -> Result<PathBuf, String> {
    claude_config_file_in(None, env)
}

/// 같은 규칙에 계정의 설정 폴더(`configDir`)를 앞에 둔다. 빈 글자는 `||`처럼 없는 것으로 본다(`trim`하지 않는다: Node는 계정 값을 그대로 쓴다).
/// 쓰기 모듈(`trust_write`, ADR-262)이 쓴다: 읽는 쪽과 쓰는 쪽이 같은 파일을 가리키게 위치를 정하는 곳은 여기 한 곳이다
pub fn claude_config_file_in(config_dir: Option<&str>, env: &Env) -> Result<PathBuf, String> {
    let trimmed = |name: &str| env.get(name).map(|value| auth::js_trim(value).to_owned()).filter(|value| !value.is_empty());
    let passed = env.get("JANGSEUNG_TERMINAL_ENV").unwrap_or("").split(',').any(|name| auth::js_trim(name) == "CLAUDE_CONFIG_DIR");
    let from_env = if passed { trimmed("CLAUDE_CONFIG_DIR") } else { None };
    let dir = match config_dir.filter(|dir| !dir.is_empty()).map(str::to_owned).or_else(|| trimmed("JANGSEUNG_CLAUDE_CONFIG_DIR")).or(from_env) {
        Some(dir) => dir,
        None => auth::home_dir(env).ok_or("홈 폴더를 알 수 없습니다")?,
    };
    if !dir.starts_with('/') {
        return Err(format!("claude 설정 폴더가 상대 경로입니다({dir}): Node는 작업 폴더가 달라 같은 파일을 가리킨다고 확신할 수 없습니다"));
    }
    Ok(PathBuf::from(auth::path_resolve(&format!("{dir}/.claude.json"), "/")))
}

/// Node의 `fold`: NFC로 합치고 소문자로
pub(super) fn fold(value: &str) -> String {
    value.nfc().collect::<String>().to_lowercase()
}

/// 더 넓게 맞추는 접기: NFKD로 풀고 소문자로(호환 문자·분해 순서 차이도 같게 본다)
fn fold_wide(value: &str) -> String {
    value.nfkd().collect::<String>().to_lowercase()
}

/// 키가 접두 글자와 같거나 그 아래인가(`k === prefix || k.startsWith(prefix + path.sep)`)
fn under(key: &str, prefix: &str) -> bool {
    key == prefix || key.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
}

/// 지울 폴더의 글자 경로와 실제 경로(`untrustSessionFolders`의 `prefixes`). 폴더가 이미 없으면 세션 저장 루트의 실제 경로 아래 같은 이름도 본다.
/// 넓게 맞추는 쪽이라 실제 경로가 루트 밖을 가리켜도 더한다
fn prefixes(root: &Path, home: &Path) -> Vec<String> {
    let lexical = auth::path_resolve(&home.to_string_lossy(), "/");
    let mut out = vec![lexical.clone()];
    if let Ok(real_root) = std::fs::canonicalize(root) {
        match std::fs::canonicalize(home) {
            Ok(real) => out.push(real.to_string_lossy().into_owned()),
            Err(_) => {
                if let Some(name) = Path::new(&lexical).file_name() {
                    out.push(real_root.join(name).to_string_lossy().into_owned());
                }
            }
        }
    }
    out
}

/// 설정 파일의 글자. 없으면 None(Node도 "없음"으로 보고 쓰지 않는다). 읽지 못하면 까닭
fn read_config(file: &Path) -> Result<Option<String>, String> {
    read_config_limited(file, MAX_CONFIG_BYTES)
}

/// 상한 + 1바이트까지만 읽고 넘으면 막는다. 크기를 본 뒤 파일이 커져도 상한을 넘겨 읽지 않는다
fn read_bounded(reader: impl std::io::Read, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    reader.take(max.saturating_add(1)).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > max {
        return Err(format!("너무 커서({max}바이트 상한) 읽지 않았습니다"));
    }
    Ok(bytes)
}

fn read_config_limited(file: &Path, max: u64) -> Result<Option<String>, String> {
    let real = match std::fs::canonicalize(file) {
        Ok(real) => real,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("claude 설정 파일({})을 읽지 못했습니다: {error}", file.display())),
    };
    let meta = std::fs::symlink_metadata(&real).map_err(|error| format!("claude 설정 파일({})을 읽지 못했습니다: {error}", real.display()))?;
    if !meta.is_file() {
        return Err(format!("claude 설정 파일({})이 일반 파일이 아닙니다", real.display()));
    }
    if meta.len() > max {
        return Err(format!("claude 설정 파일({})이 너무 커서({}바이트) 읽지 않았습니다", real.display(), meta.len()));
    }
    // 크기를 본 뒤 파일이 커질 수 있다: 연 파일에서 상한 + 1바이트까지만 읽는다
    let opened = std::fs::File::open(&real).map_err(|error| format!("claude 설정 파일({})을 읽지 못했습니다: {error}", real.display()))?;
    let bytes = read_bounded(opened, max).map_err(|error| format!("claude 설정 파일({})이 {error}", real.display()))?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// 이 세션을 지워도 claude 설정 파일에 남는 신뢰 기록이 없는가. 파일은 읽기만 한다
///
/// `local`은 `snapshot.workspace === 'local'`, `has_account`는 `snapshot.accountId`가 참(truthy)인지다. 표의 잠금을 든 채 부르지 않도록 값만 받는다
pub fn check(env: &Env, root: &Path, home: &Path, local: bool, has_account: bool) -> Trust {
    match inspect(env, root, home, local, has_account) {
        Seen::Clear => Trust::Clear,
        Seen::Blocked(trust) => trust,
        Seen::Found { file, key } => blocked(FOUND, format!("{}: 맞는 키 {key}", file.display())),
    }
}

const FOUND: &str = "claude 설정 파일에 이 세션 폴더의 신뢰 기록이 있습니다";

/// `check`의 안쪽: 맞는 키가 있음(`Found`)을 다른 막힘과 가른다. `Found`일 때만 지우기가 키를 거둘 수 있다
enum Seen {
    Clear,
    Found { file: PathBuf, key: String },
    Blocked(Trust),
}

/// 세션을 지우기 전에 이 세션 폴더의 신뢰 기록을 거둔다(`forgetFolderTrust`, #1936).
/// - 맞는 키가 없거나 Node도 쓰지 않는 갈래면 `Clear`(아무것도 쓰지 않는다). 모르는 갈래(계정 세션·상대 경로·읽기 오류·너무 깊은 JSON)는 `check`와 같게 `Blocked`.
/// - 맞는 키가 있으면 Node와 **같은 키 집합**만 지운다(`untrust_session_folders`). 쓰지 못했거나(같은 글자로 다시 쓸 수 없음·계속 바뀜 등) 모르면 `Blocked`.
/// - 쓴 뒤 **넓게 맞추는 확인(`check`의 안쪽)을 다시 돌린다**. 거기서 키가 남아 있으면(NFKD로만 맞는 키, 루트 밖을 가리키는 실제 경로의 키 등 Node가 지우지 않는 키) `Blocked`.
///   그래서 지우기가 열리는 것은 "다시 읽은 파일에 넓게 맞춰도 남은 키가 없다"일 때뿐이다(확인한 파일과 지운 뒤의 파일이 같다).
///
/// 막는 쪽/여는 쪽: 지우기를 **막는 쪽**이다(모르면 막는다). 쓰기는 믿음을 줄이는 쪽이고, Node보다 넓게 지우지 않는다(사용자의 다른 폴더 기록을 지우지 않는다)
pub fn forget_for_delete(env: &Env, root: &Path, home: &Path, local: bool, has_account: bool) -> Trust {
    let file = match inspect(env, root, home, local, has_account) {
        Seen::Clear => return Trust::Clear,
        Seen::Blocked(trust) => return trust,
        Seen::Found { file, .. } => file,
    };
    let (Some(folder), Some(sessions_root)) = (home.to_str(), root.to_str()) else {
        return blocked("세션 폴더 경로가 UTF-8이 아니라 신뢰 기록을 Node와 같게 지울 수 없습니다", "UTF-8이 아닌 경로");
    };
    match super::trust_write::untrust_session_folders(&file, folder, sessions_root, &super::trust_write::Options::default()) {
        super::trust_write::TrustWrite::Done { .. } => {}
        // 그 사이 파일이 사라졌다: 다시 보면 Clear다
        super::trust_write::TrustWrite::Refused { missing: true, .. } => {}
        super::trust_write::TrustWrite::Refused { reason, .. } => return blocked("claude 설정 파일의 신뢰 기록을 지우지 못했습니다", reason),
        super::trust_write::TrustWrite::Unknown { reason } => return blocked("claude 설정 파일의 신뢰 기록을 Node와 같게 지운다고 확신할 수 없습니다", reason),
    }
    match inspect(env, root, home, local, has_account) {
        Seen::Clear => Trust::Clear,
        Seen::Blocked(trust) => trust,
        Seen::Found { file, key } => blocked("claude 설정 파일에 Node가 지우지 않는 이 세션 폴더의 신뢰 기록이 남아 있습니다", format!("{}: 남은 키 {key}", file.display())),
    }
}

fn inspect(env: &Env, root: &Path, home: &Path, local: bool, has_account: bool) -> Seen {
    // `forgetFolderTrust`: `workspace === 'local'`이면 아무것도 하지 않는다(내 폴더 세션은 사용자 폴더를 믿은 기록을 건드리지 않는다)
    if local {
        return Seen::Clear;
    }
    // `sessionAccount`: 계정이 있으면 그 계정의 설정 폴더를 읽는다(계정 목록은 이 엔진이 읽지 않는다)
    if has_account {
        return Seen::Blocked(blocked("이 세션은 AI 계정을 써서 claude 설정 파일의 위치를 이 엔진이 정할 수 없습니다", "AI 계정 세션"));
    }
    let file = match claude_config_file(env) {
        Ok(file) => file,
        Err(reason) => return Seen::Blocked(blocked("claude 설정 파일의 위치를 Node와 같게 정할 수 없습니다", reason)),
    };
    let text = match read_config(&file) {
        Ok(Some(text)) => text,
        Ok(None) => return Seen::Clear,
        Err(reason) => return Seen::Blocked(blocked("claude 설정 파일을 읽지 못했습니다", reason)),
    };
    let config = match js_json::parse(&text) {
        Ok(config) => config,
        // JS도 읽지 못하는 글이면 Node는 쓰지 않는다. 이 읽기의 깊이 상한에 걸려 못 읽은 것이면 모른다
        Err(_) => match js_json::parse_lone_encoded(&text) {
            Err(LoneParseError::Invalid) => return Seen::Clear,
            Err(LoneParseError::TooDeep) => return Seen::Blocked(blocked("claude 설정 파일이 이 엔진이 읽는 깊이를 넘어 지울 신뢰 기록이 있는지 알 수 없습니다", format!("{}: 깊이 상한 초과", file.display()))),
            // 이 읽기는 못 읽지만 다른 읽기는 읽는 글(NUL로 시작하는 키 등): 모른다
            Ok(_) => return Seen::Blocked(blocked("claude 설정 파일을 Node와 같게 읽는다고 확신할 수 없습니다", format!("{}: 이 읽기와 JS의 읽기가 갈릴 수 있는 글", file.display()))),
        },
    };
    // 객체가 아니거나 `projects`가 객체가 아니면 Node는 쓰지 않는다
    let Some(JsValue::Obj(projects)) = config.prop("projects") else { return Seen::Clear };
    let prefixes = prefixes(root, home);
    let folded: Vec<String> = prefixes.iter().map(|prefix| fold(prefix)).collect();
    let wide: Vec<String> = prefixes.iter().map(|prefix| fold_wide(prefix)).collect();
    for (key, _) in projects.entries() {
        let (a, b) = (fold(key), fold_wide(key));
        if folded.iter().any(|prefix| under(&a, prefix)) || wide.iter().any(|prefix| under(&b, prefix)) {
            return Seen::Found { file, key: key.clone() };
        }
    }
    Seen::Clear
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())))
    }

    #[test]
    fn 설정_파일_위치는_node의_claude_config_file과_같은_순서다() {
        let at = |pairs: &[(&str, &str)]| claude_config_file(&env(pairs)).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(at(&[("HOME", "/h")]).unwrap(), "/h/.claude.json");
        assert_eq!(at(&[("HOME", "/h"), ("JANGSEUNG_CLAUDE_CONFIG_DIR", " /c/ ")]).unwrap(), "/c/.claude.json");
        // 빈 값은 다음으로 넘어간다(`||`)
        assert_eq!(at(&[("HOME", "/h"), ("JANGSEUNG_CLAUDE_CONFIG_DIR", "  ")]).unwrap(), "/h/.claude.json");
        // 서버의 CLAUDE_CONFIG_DIR은 JANGSEUNG_TERMINAL_ENV에 적었을 때만 따른다
        assert_eq!(at(&[("HOME", "/h"), ("CLAUDE_CONFIG_DIR", "/e")]).unwrap(), "/h/.claude.json");
        assert_eq!(at(&[("HOME", "/h"), ("CLAUDE_CONFIG_DIR", "/e"), ("JANGSEUNG_TERMINAL_ENV", "A, CLAUDE_CONFIG_DIR")]).unwrap(), "/e/.claude.json");
        assert_eq!(at(&[("HOME", "/h"), ("CLAUDE_CONFIG_DIR", "/e"), ("JANGSEUNG_CLAUDE_CONFIG_DIR", "/c"), ("JANGSEUNG_TERMINAL_ENV", "CLAUDE_CONFIG_DIR")]).unwrap(), "/c/.claude.json");
        // `path.join`은 `..`를 정리한다
        assert_eq!(at(&[("HOME", "/h/x/../y")]).unwrap(), "/h/y/.claude.json");
        // 상대 경로·빈 홈은 Node의 작업 폴더에 달려 있다
        assert!(at(&[("HOME", "rel")]).is_err());
        assert!(at(&[("HOME", "")]).is_err());
        assert!(at(&[("HOME", "/h"), ("JANGSEUNG_CLAUDE_CONFIG_DIR", "rel")]).is_err());
    }

    #[test]
    fn 접두_맞추기는_같거나_그_아래만_본다() {
        assert!(under("/a/b", "/a/b"));
        assert!(under("/a/b/c", "/a/b"));
        assert!(!under("/a/bc", "/a/b"));
        assert!(!under("/a", "/a/b"));
    }

    #[test]
    fn 접기는_대소문자와_유니코드_정규화를_가리지_않는다() {
        assert_eq!(fold("/A/Café"), fold("/a/cafe\u{301}"));
        assert_eq!(fold_wide("/ＡＢＣ"), fold_wide("/abc"));
    }

    /// 상한을 넘게 읽지 않는다: 크기를 본 뒤 파일이 커져도 읽는 양이 상한 + 1바이트에서 멈추고 막는다
    #[test]
    fn 설정_파일을_읽는_양은_상한에서_멈추고_넘으면_막는다() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        std::fs::write(&file, "0123456789").unwrap();
        assert_eq!(read_config_limited(&file, 10).unwrap().as_deref(), Some("0123456789"));
        let over = read_config_limited(&file, 9).unwrap_err();
        assert!(over.contains("너무 커서"), "{over}");
        assert!(read_config_limited(&dir.path().join("none.json"), 10).unwrap().is_none());
        // 크기를 본 뒤 커진 파일: 읽는 안쪽 함수에 "본 크기"를 속여 줄 수 있다(상한 + 1바이트까지만 읽고 막는다)
        // 얼마나 읽었는지 센다: 100만 바이트짜리 원본에서 상한(10) + 1바이트만 읽고 멈춰야 한다(결과만 보면 다 읽고 나서 막아도 같다)
        struct Counting<'a>(std::io::Cursor<Vec<u8>>, &'a std::cell::Cell<u64>);
        impl std::io::Read for Counting<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.read(buf)?;
                self.1.set(self.1.get() + n as u64);
                Ok(n)
            }
        }
        let served = std::cell::Cell::new(0);
        assert!(read_bounded(Counting(std::io::Cursor::new(vec![b'x'; 1_000_000]), &served), 10).is_err());
        assert_eq!(served.get(), 11, "상한 + 1바이트까지만 읽는다");
        assert_eq!(read_bounded(std::io::Cursor::new(vec![b'x'; 10]), 10).unwrap().len(), 10);
    }
}
