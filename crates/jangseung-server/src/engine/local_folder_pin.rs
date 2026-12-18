//! 내 폴더 방식 세션이 **만들 때 잰 사용자 폴더의 실제 경로**(링크를 푼 경로)를 세션 폴더의 체크포인트 저장소(`.git/`) 안 작은 파일에 남기고 다시 읽는다(#1903, ADR-353 덧붙임).
//! Node(`apps/studio/lib/server/local-folder-pin.ts`, #1902)와 **같은 파일·같은 형식**이다: 두 엔진이 서로 만든 세션을 이어받을 수 있다.
//! 새 파일은 `.git/` 안이라 스냅샷 스키마와 기준 사진의 파일 목록에 보이지 않는다.
//!
//! 이어서 작업할 때(서버를 껐다 켠 뒤) 폴더 자리를 다시 재면, 꺼진 사이 그 자리가 다른 폴더를 가리키는 링크로 바뀐 것을 "만들 때의 자리"로 믿어
//! `local_folder_unchanged`가 통과하고 되돌리기·커밋이 그 폴더에 닿는다. 그래서 만들 때 잰 값을 파일에 남기고 다시 읽을 때는 그 값을 쓴다.
//!
//! # 막는 쪽/여는 쪽
//! - 읽기(`read_pinned_folder`): **막는 쪽**(이 값과 지금 자리가 같을 때만 사용자 폴더를 건드린다). 모르는 입력은 `None`(늘 거절)이다: 빈 값·상대 경로·줄바꿈·널·글자가 아닌 바이트·ENOENT가 아닌 읽기 오류.
//!   파일이 없는 옛 세션(ENOENT)만 그 시점 `lstat`이 링크가 아닌 진짜 폴더일 때 지금 실제 경로를 쓴다(Node와 같다). 링크·파일·없는 경로·읽기 실패는 `None`이다.
//! - 쓰기(`write_pinned_folder`): 임시 파일에 쓴 뒤 rename한다(0600). 쓰지 못하면 `Err`이고 부른 쪽이 만들기를 닫는다.
use std::path::{Path, PathBuf};

use jangseung_session::store::{write_file_atomic, TempName};

/// 세션 폴더 안의 위치(Node의 `PINNED_FOLDER_FILE`과 같다)
pub const PINNED_FOLDER_FILE: &str = ".git/jangseung-local-folder-real";

/// 지금 사용자 폴더의 실제 경로. 읽지 못하거나 글자(UTF-8)로 쓸 수 없으면 `None`(기억 파일은 글자로 남긴다)
pub fn measure_real_folder(work_dir: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(work_dir).ok()?;
    (real.is_absolute() && real.to_str().is_some()).then_some(real)
}

/// 만들 때 잰 실제 경로를 세션 폴더(`state_dir`)에 남긴다. 줄바꿈 없이 경로 그대로, 0600, 임시 파일 + rename
pub fn write_pinned_folder(state_dir: &Path, real: &Path) -> Result<(), String> {
    let Some(text) = real.to_str() else { return Err(format!("실제 경로를 글자로 쓸 수 없습니다: {}", real.display())) };
    write_file_atomic(&state_dir.join(PINNED_FOLDER_FILE), text.as_bytes(), Some(0o600), TempName::Random)
}

/// 이어서 작업할 때 쓸 기억. 파일이 있으면 그 값(규칙에 안 맞으면 `None`). 파일이 없는 옛 세션은 그 시점 자리가 링크가 아닌 진짜 폴더일 때만 지금 실제 경로, 아니면 `None`
pub fn read_pinned_folder(state_dir: &Path, work_dir: &Path) -> Option<PathBuf> {
    match std::fs::read(state_dir.join(PINNED_FOLDER_FILE)) {
        Ok(bytes) => {
            let text = String::from_utf8(bytes).ok()?;
            let path = Path::new(&text);
            (!text.is_empty() && path.is_absolute() && !text.contains('\n') && !text.contains('\0')).then(|| PathBuf::from(&text))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let info = std::fs::symlink_metadata(work_dir).ok()?;
            if info.file_type().is_symlink() || !info.is_dir() {
                return None;
            }
            measure_real_folder(work_dir)
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 쓰기는_줄바꿈_없이_0600이고_자리에_폴더가_있으면_쓰지_못한다() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        write_pinned_folder(dir.path(), Path::new("/real/place")).unwrap();
        let file = dir.path().join(PINNED_FOLDER_FILE);
        assert_eq!(std::fs::read(&file).unwrap(), b"/real/place");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        // 다시 써도 같은 자리를 바꿔 끼운다
        write_pinned_folder(dir.path(), Path::new("/real/other")).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"/real/other");
        // 쓰지 못하면 Err(부른 쪽이 만들기를 닫는다)
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(write_pinned_folder(dir.path(), Path::new("/real/place")).is_err());
    }

    #[test]
    fn 글자가_아닌_바이트는_기준_없음이다() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(PINNED_FOLDER_FILE), [b'/', 0xff, 0xfe]).unwrap();
        assert_eq!(read_pinned_folder(dir.path(), dir.path()), None);
    }
}
