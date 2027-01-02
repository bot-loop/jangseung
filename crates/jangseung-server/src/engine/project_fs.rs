//! 프로젝트 폴더를 읽는 작은 도구(#1300 ①). Node의 `readFile(...).catch(() => undefined)`·`stat(...).then(() => true, () => false)`·`readdir(..., { withFileTypes: true })`와 같은 답을 낸다.
//!
//! 이 폴더의 내용은 우리가 정하지 않았다. Node와 같게 읽는다고 확신할 수 없는 것(너무 큰 파일, 파이프·장치, JSON 읽기의 깊이 상한)을 만나면 **없는 것으로 보지 않고** 까닭을 적어 둔다(`Look::unknown`).
//! 부르는 쪽이 끝에 한 번 물어 501로 닫는다. 파이프를 열어 요청이 멈추는 일이 없게 막지 않는 열기(`O_NONBLOCK`)를 쓰고 일반 파일만 읽는다.
use std::cell::RefCell;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;

use jangseung_guard::js_json::{self, JsValue, LoneParseError};

/// 프로젝트·폴더 경로가 답을 내지 못하고 멈춘 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Halt {
    /// Node의 `StudioError`(상태 코드와 글)
    Studio(u16, String),
    /// Node가 던지는 그 밖의 `Error`의 글. 상태 코드는 라우트가 정한다(폴더 열기·다시 잇기는 400, 빼기는 500)
    Thrown(String),
    /// Node와 같은 답을 확신할 수 없다(501)
    Unknown(String),
}

/// 짝 없는 서로게이트를 옮기는 예약 글자(U+E000..=U+E01F)가 든 값이면 모른다. 이 글자는 인코딩인지 원래 글자인지 가릴 수 없다
pub(super) fn ensure_plain(value: &JsValue) -> Result<(), Halt> {
    if js_json::stringify(value).chars().any(|c| ('\u{E000}'..='\u{E01F}').contains(&c)) {
        return Err(Halt::Unknown("폴더의 내용이나 이름에 읽는 방식이 갈릴 수 있는 글자가 있습니다".to_owned()));
    }
    Ok(())
}

/// 파일 하나를 읽는 상한. 읽는 것은 설정·빌드 파일과 소스 몇 개다. 넘으면 읽은 것을 쓰지 않고 모른다
const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;

/// `readdir`가 돌려준 항목 하나. 이름이 UTF-8이 아니면 Node처럼 U+FFFD로 바꾼 글자다(그 이름으로는 두 엔진 모두 파일을 열지 못한다)
pub(super) struct Dirent {
    pub name: String,
    /// `isDirectory()`: 링크는 폴더가 아니다
    pub dir: bool,
    /// `isFile()`
    pub file: bool,
    /// `isSymbolicLink()`
    pub link: bool,
}

/// 요청 하나가 폴더를 보는 동안의 눈. 확신할 수 없는 것을 처음 만난 까닭을 기억한다
#[derive(Default)]
pub(super) struct Look {
    unknown: RefCell<Option<String>>,
}

impl Look {
    /// 지금까지 확신할 수 없는 것을 만났는가
    pub fn unknown(&self) -> Option<String> {
        self.unknown.borrow().clone()
    }

    pub fn note_unknown(&self, reason: impl Into<String>) {
        self.unknown.borrow_mut().get_or_insert_with(|| reason.into());
    }

    /// `readFile(file, 'utf8').catch(() => undefined)`: 잘못된 UTF-8은 U+FFFD가 되고 BOM은 그대로 남는다
    pub fn read_text(&self, file: &str) -> Option<String> {
        let handle = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(file).ok()?;
        let info = handle.metadata().ok()?;
        if info.is_dir() {
            return None;
        }
        if !info.is_file() {
            self.note_unknown(format!("일반 파일이 아니라 읽지 않았습니다: {file}"));
            return None;
        }
        let mut bytes = Vec::new();
        handle.take(MAX_TEXT_BYTES + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > MAX_TEXT_BYTES {
            self.note_unknown(format!("파일이 너무 커서 읽지 않았습니다(상한 4MiB): {file}"));
            return None;
        }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// `readJson(file)`: 없거나 비었거나 JSON이 아니면 `undefined`. 값의 글자는 짝 없는 서로게이트를 인코딩한 것이라 ASCII 키와 값을 보는 데만 쓴다
    pub fn read_json(&self, file: &str) -> Option<JsValue> {
        let text = self.read_text(file).filter(|text| !text.is_empty())?;
        match js_json::parse_lone_encoded(&text) {
            Ok(value) => Some(value),
            Err(LoneParseError::Invalid) => None,
            Err(LoneParseError::TooDeep) => {
                self.note_unknown(format!("JSON의 중첩이 너무 깊어 읽지 않았습니다: {file}"));
                None
            }
        }
    }

    /// `stat(file).then(() => true, () => false)`: 링크를 따라간다
    pub fn exists(&self, file: &str) -> bool {
        std::fs::metadata(file).is_ok()
    }

    /// `(await stat(target)).isDirectory()`, 실패는 거짓
    pub fn is_dir(&self, target: &str) -> bool {
        std::fs::metadata(target).is_ok_and(|info| info.is_dir())
    }
}

/// `readdir(dir, { withFileTypes: true })`. libuv의 `scandir`처럼 이름의 바이트 순서다. 하나라도 읽지 못하면 Node처럼 통째로 실패한다
pub(super) fn read_dir(dir: &str) -> std::io::Result<Vec<Dirent>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        entries.push((entry.file_name(), kind));
    }
    entries.sort_by(|(a, _), (b, _)| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    Ok(entries.into_iter().map(|(name, kind)| Dirent { name: name.to_string_lossy().into_owned(), dir: kind.is_dir(), file: kind.is_file(), link: kind.is_symlink() }).collect())
}

/// libuv의 오류 이름과 설명(`uv_err_name`·`uv_strerror`). 이 표에 없는 번호는 같은 글을 낸다고 확신할 수 없다
pub(super) fn uv_error(error: &std::io::Error) -> Option<(&'static str, &'static str)> {
    Some(match error.raw_os_error()? {
        libc::ENOENT => ("ENOENT", "no such file or directory"),
        libc::EACCES => ("EACCES", "permission denied"),
        libc::EPERM => ("EPERM", "operation not permitted"),
        libc::ENOTDIR => ("ENOTDIR", "not a directory"),
        libc::EISDIR => ("EISDIR", "illegal operation on a directory"),
        libc::EEXIST => ("EEXIST", "file already exists"),
        libc::ELOOP => ("ELOOP", "too many symbolic links encountered"),
        libc::ENAMETOOLONG => ("ENAMETOOLONG", "name too long"),
        libc::ENOSPC => ("ENOSPC", "no space left on device"),
        libc::EROFS => ("EROFS", "read-only file system"),
        libc::EIO => ("EIO", "i/o error"),
        libc::EMFILE => ("EMFILE", "too many open files"),
        _ => return None,
    })
}

/// `node_error`와 같되 오류를 이름(`EACCES`)으로 받는다(`workspace_io`의 실패)
pub(super) fn node_error_named(name: &str, call: &str, path: &str) -> Halt {
    let known = (1..=133 /* 리눅스와 macOS의 오류 번호가 모두 이 안이다 */).map(std::io::Error::from_raw_os_error).find(|error| uv_error(error).is_some_and(|(code, _)| code == name));
    known.map_or_else(|| Halt::Unknown(format!("파일 시스템 오류의 글을 Node와 같게 쓸 수 없습니다({call}): {name}")), |error| node_error(&error, call, path))
}

/// Node `fs`가 던지는 오류: `<코드>: <설명>, <호출> '<경로>'`
pub(super) fn node_error(error: &std::io::Error, call: &str, path: &str) -> Halt {
    match uv_error(error) {
        Some((code, text)) => Halt::Thrown(format!("{code}: {text}, {call} '{path}'")),
        None => Halt::Unknown(format!("파일 시스템 오류의 글을 Node와 같게 쓸 수 없습니다({call}): {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 파이프는_열다_멈추지_않고_모른다고_적는다() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("package.json");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let look = Look::default();
        assert!(look.read_json(pipe.to_str().unwrap()).is_none());
        assert!(look.unknown().is_some_and(|reason| reason.contains("일반 파일이 아니라")));
    }

    #[test]
    fn 상한을_넘은_파일과_깊은_json은_없는_것이_아니라_모르는_것이다() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.json");
        std::fs::write(&file, vec![b' '; MAX_TEXT_BYTES as usize + 1]).unwrap();
        let look = Look::default();
        assert!(look.read_text(file.to_str().unwrap()).is_none());
        assert!(look.unknown().unwrap().contains("너무 커서"));
        std::fs::write(&file, "[".repeat(20_000) + &"]".repeat(20_000)).unwrap();
        let look = Look::default();
        assert!(look.read_json(file.to_str().unwrap()).is_none());
        assert!(look.unknown().unwrap().contains("중첩"));
        // 깨진 JSON과 없는 파일은 Node도 undefined다
        std::fs::write(&file, "{").unwrap();
        let look = Look::default();
        assert!(look.read_json(file.to_str().unwrap()).is_none());
        assert!(look.read_text(dir.path().join("none").to_str().unwrap()).is_none());
        assert_eq!(look.unknown(), None);
    }

    #[test]
    fn 폴더_목록은_이름의_바이트_순서다() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b", "Z", "가", "10", "2", ".x", "_"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        let names: Vec<String> = read_dir(dir.path().to_str().unwrap()).unwrap().into_iter().map(|entry| entry.name).collect();
        assert_eq!(names, [".x", "10", "2", "Z", "_", "b", "가"]);
    }
}
