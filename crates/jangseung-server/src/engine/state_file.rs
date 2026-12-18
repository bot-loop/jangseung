//! 세션 상태 폴더(`<세션 폴더>/.git/b-studio` 아래)의 작은 파일을 **폴더 서술자 기준으로** 읽고·바꿔 쓰고·지운다(화면 꼬리 ADR-368, 쓰다 만 글 ADR-369).
//!
//! 상태 폴더는 에이전트가 쓸 수 있는 작업 복사본 안이다. 경로로 "위 폴더가 링크가 아닌지 확인한 뒤 그 경로에 쓰기"를 하면, 확인과 쓰기 사이에 에이전트가
//! `.git/b-studio` 같은 위 폴더를 링크로 바꿔 작업 복사본 밖에 파일을 만들게 할 수 있다(커밋 보안 검토, #1943). 그래서:
//! - 루트(세션 폴더, 서버가 만든 믿는 값)를 연 서술자에서 조각마다 `openat(O_DIRECTORY|O_NOFOLLOW)`로 내려간다. 어느 조각이든 링크·폴더가 아닌 것이면 실패다.
//! - 폴더 만들기(`mkdirat`, 0700)·임시 파일(`O_CREAT|O_EXCL|O_NOFOLLOW`, 0600)·바꾸기(`renameat`)·지우기(`unlinkat`)·읽기(`openat(O_NOFOLLOW|O_NONBLOCK)`)를
//!   모두 **내려가서 연 폴더 서술자 기준**으로 한다. 경로를 다시 풀지 않으므로 그 사이 위 폴더가 바뀌어도 연 폴더 밖에 닿지 않는다.
//! - `.git`(이미 있어야 하는 폴더)은 만들지 않는다: 지운 세션 폴더를 되살리지 않는다.
//!
//! **막는 쪽**이다. 모르는 것(읽지 못한 메타데이터, 일반 파일이 아님)은 쓰지 않고 읽지 않고 지우지 않는다. 오류 글에 서버 경로를 싣지 않는다.

use std::ffi::CString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// 실패의 종류(서버 경로를 담지 않는다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateFail {
    /// 이미 있어야 하는 폴더(`.git`)가 없다
    NoGit,
    /// 어느 조각이 링크이거나 폴더가 아니거나, 파일이 일반 파일이 아니다
    NotPlain,
    /// 경로가 정해진 꼴이 아니다
    BadPath,
    /// 그 밖의 운영체제 오류(errno 번호)
    Io(i32),
}

impl StateFail {
    pub fn describe(&self) -> String {
        match self {
            StateFail::NoGit => "세션 폴더의 .git이 없습니다".to_owned(),
            StateFail::NotPlain => "저장 자리가 폴더가 아니거나 링크이거나 일반 파일이 아닙니다".to_owned(),
            StateFail::BadPath => "저장 자리가 정해진 꼴이 아닙니다".to_owned(),
            StateFail::Io(code) => format!("{:?}", std::io::Error::from_raw_os_error(*code).kind()),
        }
    }
}

/// 상태 파일의 자리: `root/<git>/<made…>/<name>`. `made`는 없으면 0700으로 만드는 폴더들이다
pub struct Place {
    root: std::path::PathBuf,
    git: String,
    made: Vec<String>,
    name: String,
}

impl Place {
    /// `file`을 `root/<git>/<made 조각 made_depth개>/<name>`으로 나눈다. 조각이 모자라거나 이름이 아니면(`..`·`.`·빈 이름) `BadPath`다
    pub fn split(file: &Path, made_depth: usize) -> Result<Place, StateFail> {
        let mut parts: Vec<String> = Vec::new();
        let mut current = file;
        for _ in 0..(made_depth + 2) {
            let name = current.file_name().ok_or(StateFail::BadPath)?.to_str().ok_or(StateFail::BadPath)?;
            if name.is_empty() || name == "." || name == ".." || name.contains('/') {
                return Err(StateFail::BadPath);
            }
            parts.push(name.to_owned());
            current = current.parent().ok_or(StateFail::BadPath)?;
        }
        if current.as_os_str().is_empty() {
            return Err(StateFail::BadPath);
        }
        parts.reverse();
        let name = parts.pop().ok_or(StateFail::BadPath)?;
        let git = parts.remove(0);
        Ok(Place { root: current.to_path_buf(), git, made: parts, name })
    }
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn cname(name: &str) -> Result<CString, StateFail> {
    CString::new(name).map_err(|_| StateFail::BadPath)
}

fn openat(dir: RawFd, name: &CString, flags: libc::c_int, mode: libc::c_uint) -> Result<OwnedFd, i32> {
    loop {
        // SAFETY: name은 NUL로 끝나는 C 문자열이고 dir은 열려 있는 서술자다
        let fd = unsafe { libc::openat(dir, name.as_ptr(), flags | libc::O_CLOEXEC, mode) };
        if fd >= 0 {
            // SAFETY: openat이 새로 돌려준 서술자의 소유권을 넘겨받는다
            return Ok(unsafe { OwnedFd::from_raw_fd(fd) });
        }
        let code = errno();
        if code != libc::EINTR {
            return Err(code);
        }
    }
}

/// `dir` 안 `name`의 종류(링크를 따라가지 않는다). 없으면 `Ok(None)`
fn kind_at(dir: RawFd, name: &CString) -> Result<Option<libc::mode_t>, StateFail> {
    // SAFETY: stat은 0으로 채운 값이 유효하고 아래 호출이 채운다
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: name은 NUL로 끝나고 st는 쓸 수 있는 자리다
    if unsafe { libc::fstatat(dir, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } == 0 {
        return Ok(Some(st.st_mode & libc::S_IFMT));
    }
    match errno() {
        libc::ENOENT => Ok(None),
        code => Err(StateFail::Io(code)),
    }
}

/// `dir` 안 폴더 `name`을 링크를 따라가지 않고 연다. 없으면 `Ok(None)`, 링크·폴더가 아닌 것이면 `NotPlain`
fn open_dir(dir: RawFd, name: &str) -> Result<Option<OwnedFd>, StateFail> {
    let c = cname(name)?;
    match openat(dir, &c, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW, 0) {
        Ok(fd) => Ok(Some(fd)),
        Err(libc::ENOENT) => Ok(None),
        // 링크에서 리눅스는 ENOTDIR, macOS는 ELOOP를 낸다. 어느 쪽이든 쓰지 않는다
        Err(libc::ELOOP | libc::ENOTDIR | libc::EMLINK) => Err(StateFail::NotPlain),
        Err(code) => Err(StateFail::Io(code)),
    }
}

fn open_root(root: &Path) -> Result<OwnedFd, StateFail> {
    let c = CString::new(root.as_os_str().as_bytes()).map_err(|_| StateFail::BadPath)?;
    // 루트(세션 폴더)는 서버가 정한 믿는 값이다. 여기서부터 아래는 링크를 따라가지 않는다
    // SAFETY: c는 NUL로 끝나는 C 문자열이다
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        return match errno() {
            libc::ENOENT => Err(StateFail::NoGit),
            code => Err(StateFail::Io(code)),
        };
    }
    // SAFETY: open이 새로 돌려준 서술자의 소유권을 넘겨받는다
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// 파일이 들 폴더의 서술자. `make`면 `made` 폴더를 0700으로 만든다(`.git`은 만들지 않는다). 없어서 못 내려가면 `Ok(None)`(`make`가 아닐 때)
fn descend(place: &Place, make: bool) -> Result<Option<OwnedFd>, StateFail> {
    let root = open_root(&place.root)?;
    let Some(mut current) = open_dir(root.as_raw_fd(), &place.git)? else {
        return if make { Err(StateFail::NoGit) } else { Ok(None) };
    };
    for part in &place.made {
        let next = match open_dir(current.as_raw_fd(), part)? {
            Some(fd) => fd,
            None if make => {
                let c = cname(part)?;
                // SAFETY: c는 NUL로 끝나고 current는 열려 있는 폴더 서술자다
                if unsafe { libc::mkdirat(current.as_raw_fd(), c.as_ptr(), 0o700) } != 0 && errno() != libc::EEXIST {
                    return Err(StateFail::Io(errno()));
                }
                // 만든 뒤에도 같은 방식으로 연다(그 사이 링크로 바뀌었으면 실패)
                open_dir(current.as_raw_fd(), part)?.ok_or(StateFail::NotPlain)?
            }
            None => return Ok(None),
        };
        current = next;
    }
    Ok(Some(current))
}

/// 읽는다. 없으면 `Ok(None)`. 링크·일반 파일이 아님·`max`보다 큼은 `NotPlain`이다(크기는 연 핸들의 `fstat`으로 읽기 전에 본다)
pub fn read(file: &Path, made_depth: usize, max: u64) -> Result<Option<Vec<u8>>, StateFail> {
    let place = Place::split(file, made_depth)?;
    let Some(dir) = descend(&place, false)? else { return Ok(None) };
    let c = cname(&place.name)?;
    // O_NONBLOCK: FIFO로 바뀌어 있어도 열다가 멈추지 않는다. O_NOFOLLOW: 링크는 열지 않는다
    let fd = match openat(dir.as_raw_fd(), &c, libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK, 0) {
        Ok(fd) => fd,
        Err(libc::ENOENT) => return Ok(None),
        Err(libc::ELOOP | libc::EMLINK) => return Err(StateFail::NotPlain),
        Err(code) => return Err(StateFail::Io(code)),
    };
    let mut handle = File::from(fd);
    let info = handle.metadata().map_err(|error| StateFail::Io(error.raw_os_error().unwrap_or(0)))?;
    if !info.is_file() || info.len() > max {
        return Err(StateFail::NotPlain);
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    (&mut handle).take(info.len()).read_to_end(&mut bytes).map_err(|error| StateFail::Io(error.raw_os_error().unwrap_or(0)))?;
    Ok(Some(bytes))
}

/// 바꿔 쓴다: 같은 폴더 서술자 안에 예측할 수 없는 이름의 임시 파일을 `O_EXCL|O_NOFOLLOW`(0600)로 만들어 쓰고 `renameat`으로 바꾼다.
/// 자리에 일반 파일이 아닌 것(링크·폴더)이 있으면 쓰지 않는다. 실패하면 이 호출이 만든 임시 파일만 지운다
pub fn replace(file: &Path, made_depth: usize, data: &[u8], suffix: &str) -> Result<(), StateFail> {
    let place = Place::split(file, made_depth)?;
    let dir = descend(&place, true)?.ok_or(StateFail::NoGit)?;
    #[cfg(test)]
    tests::between_check_and_write();
    let target = cname(&place.name)?;
    match kind_at(dir.as_raw_fd(), &target)? {
        None => {}
        Some(kind) if kind == libc::S_IFREG => {}
        Some(_) => return Err(StateFail::NotPlain),
    }
    let temp = cname(&format!("{}.{suffix}.tmp", place.name))?;
    let fd = openat(dir.as_raw_fd(), &temp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW, 0o600).map_err(StateFail::Io)?;
    let mut handle = File::from(fd);
    let written = handle.write_all(data);
    drop(handle);
    let unlink_temp = || {
        // SAFETY: temp는 NUL로 끝나고 dir은 열려 있는 폴더 서술자다
        unsafe { libc::unlinkat(dir.as_raw_fd(), temp.as_ptr(), 0) };
    };
    if let Err(error) = written {
        unlink_temp();
        return Err(StateFail::Io(error.raw_os_error().unwrap_or(0)));
    }
    // SAFETY: 두 이름 모두 NUL로 끝나고 같은 폴더 서술자 기준이다
    if unsafe { libc::renameat(dir.as_raw_fd(), temp.as_ptr(), dir.as_raw_fd(), target.as_ptr()) } != 0 {
        let code = errno();
        unlink_temp();
        return Err(StateFail::Io(code));
    }
    Ok(())
}

/// 지운다. 일반 파일일 때만 지운다(링크·폴더는 건드리지 않는다). 없거나 자리가 없으면 할 일이 없다
pub fn remove(file: &Path, made_depth: usize) -> Result<(), StateFail> {
    let place = Place::split(file, made_depth)?;
    let Some(dir) = descend(&place, false)? else { return Ok(()) };
    let c = cname(&place.name)?;
    match kind_at(dir.as_raw_fd(), &c)? {
        Some(kind) if kind == libc::S_IFREG => {
            // SAFETY: c는 NUL로 끝나고 dir은 열려 있는 폴더 서술자다
            if unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), 0) } != 0 && errno() != libc::ENOENT {
                return Err(StateFail::Io(errno()));
            }
            Ok(())
        }
        None => Ok(()),
        Some(_) => Err(StateFail::NotPlain),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    thread_local! {
        /// 폴더를 내려간 뒤, 파일을 만들기 전에 부르는 시험용 갈고리(확인과 쓰기 사이의 바꿔치기를 결정적으로 재현한다)
        static BETWEEN: std::cell::RefCell<Option<Box<dyn FnMut()>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn between_check_and_write() {
        BETWEEN.with(|hook| {
            if let Some(call) = hook.borrow_mut().as_mut() {
                call();
            }
        });
    }

    fn world() -> (tempfile::TempDir, std::path::PathBuf) {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("session");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        (base, root)
    }

    #[test]
    fn 쓰고_읽고_지운다() {
        let (_base, root) = world();
        let file = root.join(".git/b-studio/terminal-scrollback/screen.txt");
        replace(&file, 2, b"one", "a").unwrap();
        replace(&file, 2, b"two", "b").unwrap();
        assert_eq!(read(&file, 2, 100).unwrap().as_deref(), Some(&b"two"[..]));
        let names: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "임시 파일이 남았다: {names:?}");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(file.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        remove(&file, 2).unwrap();
        assert_eq!(read(&file, 2, 100).unwrap(), None);
    }

    #[test]
    fn git이_없으면_만들지_않는다() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("session");
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join(".git/b-studio/terminal-draft.json");
        assert_eq!(replace(&file, 1, b"x", "a"), Err(StateFail::NoGit));
        assert!(!root.join(".git").exists());
        assert_eq!(read(&file, 1, 100).unwrap(), None);
        assert_eq!(remove(&file, 1), Ok(()));
    }

    /// 위 폴더가 링크면(확인 뒤에 바뀐 것과 같은 상태) 링크 너머에 아무것도 만들지 않고, 읽지 않고, 지우지 않는다
    #[test]
    fn 위_폴더가_링크면_링크_너머에_닿지_않는다() {
        for (made_depth, link_at) in [(1usize, ".git"), (1, ".git/b-studio"), (2, ".git/b-studio"), (2, ".git/b-studio/terminal-scrollback")] {
            let (base, root) = world();
            let outside = base.path().join("outside");
            std::fs::create_dir_all(outside.join("terminal-scrollback")).unwrap();
            std::fs::write(outside.join("victim"), "keep").unwrap();
            let link = root.join(link_at);
            if link.exists() {
                std::fs::remove_dir_all(&link).unwrap();
            } else {
                std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            }
            symlink(&outside, &link).unwrap();
            let file = if made_depth == 1 { root.join(".git/b-studio/victim") } else { root.join(".git/b-studio/terminal-scrollback/victim") };
            assert_eq!(replace(&file, made_depth, b"bad", "a"), Err(StateFail::NotPlain), "{link_at}");
            assert_eq!(read(&file, made_depth, 100), Err(StateFail::NotPlain), "{link_at}");
            assert_eq!(remove(&file, made_depth), Err(StateFail::NotPlain), "{link_at}");
            assert_eq!(std::fs::read_to_string(outside.join("victim")).unwrap(), "keep", "{link_at}");
            assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 2, "링크 너머에 무언가 생겼다: {link_at}");
        }
    }

    /// 확인과 쓰기 사이에 위 폴더를 바꿔치는 경합(커밋 보안 검토 #1943): 폴더를 내려간 뒤 `b-studio`를 옮기고 그 자리에 밖을 가리키는 링크를 둔다.
    /// 연 폴더 서술자 기준으로 쓰므로 파일은 옮겨진 원래 폴더에 생기고 링크 너머(밖)에는 아무것도 생기지 않는다. 경로로 다시 풀어 쓰면 밖에 생긴다
    #[test]
    fn 확인과_쓰기_사이에_위_폴더를_링크로_바꿔도_밖에_쓰지_않는다() {
        for made_depth in [1usize, 2] {
            let (base, root) = world();
            let outside = base.path().join("outside");
            std::fs::create_dir_all(outside.join("terminal-scrollback")).unwrap();
            let state = root.join(".git/b-studio");
            let parked = root.join(".git/parked");
            std::fs::create_dir_all(state.join("terminal-scrollback")).unwrap();
            let file = if made_depth == 1 { state.join("terminal-draft.json") } else { state.join("terminal-scrollback/screen.txt") };
            {
                let (state, parked, outside) = (state.clone(), parked.clone(), outside.clone());
                BETWEEN.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        std::fs::rename(&state, &parked).unwrap();
                        symlink(&outside, &state).unwrap();
                    }))
                });
            }
            let result = replace(&file, made_depth, b"x", "a");
            BETWEEN.with(|hook| *hook.borrow_mut() = None);
            assert_eq!(result, Ok(()), "{made_depth}");
            let leaked: Vec<_> = walk(&outside);
            assert!(leaked.is_empty(), "링크 너머에 파일이 생겼다({made_depth}): {leaked:?}");
            let landed = if made_depth == 1 { parked.join("terminal-draft.json") } else { parked.join("terminal-scrollback/screen.txt") };
            assert_eq!(std::fs::read(&landed).unwrap(), b"x", "{made_depth}");
        }
    }

    fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                out.extend(walk(&path));
            } else {
                out.push(path);
            }
        }
        out
    }

    #[test]
    fn 자리에_일반_파일이_아닌_것이_있으면_쓰지_않고_지우지_않는다() {
        let (base, root) = world();
        let outside = base.path().join("target.txt");
        std::fs::write(&outside, "keep").unwrap();
        std::fs::create_dir_all(root.join(".git/b-studio")).unwrap();
        let file = root.join(".git/b-studio/terminal-draft.json");
        symlink(&outside, &file).unwrap();
        assert_eq!(replace(&file, 1, b"bad", "a"), Err(StateFail::NotPlain));
        assert_eq!(read(&file, 1, 100), Err(StateFail::NotPlain));
        assert_eq!(remove(&file, 1), Err(StateFail::NotPlain));
        assert!(std::fs::symlink_metadata(&file).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(replace(&file, 1, b"bad", "a"), Err(StateFail::NotPlain));
        assert_eq!(remove(&file, 1), Err(StateFail::NotPlain));
        assert!(file.is_dir());
    }

    #[test]
    fn 상한을_넘으면_읽지_않는다() {
        let (_base, root) = world();
        let file = root.join(".git/b-studio/terminal-draft.json");
        replace(&file, 1, b"0123456789", "a").unwrap();
        assert_eq!(read(&file, 1, 9), Err(StateFail::NotPlain));
        assert_eq!(read(&file, 1, 10).unwrap().as_deref(), Some(&b"0123456789"[..]));
    }
}
