//! 요구사항 이슈 동기화 자리(H6d-5, ADR-325, #1776). 옛 TS는 `apps/studio/lib/server/sessions.ts`의 `syncRequirementIssuesInBackground`(체크포인트를 남긴 턴 끝마다 부른다)와
//! `requirement-issues.ts`의 `loadStore`(발행 기록 `docs/requirements.issues.json`을 읽는다)다.
//!
//! **실제 GitHub 동기화는 옮기지 않았다**(결정 Q1, 2026-12-10): HTTPS 클라이언트·저장소 호스트 API·요구사항 평가는 이 엔진에 없다. 이 모듈은 체크포인트를 남긴 뒤 부수 효과 자리에서
//! **작업 트리(작업 복사본, 내 폴더 방식은 사용자 폴더)의 발행 기록 파일을 보고**, 동기화할 기록이 있는데도 이 엔진이 하지 않는 경우를 조용히 넘기지 않고 알린다.
//!
//! 판정([`probe`]): 파일이 없거나 `byId`가 비면 아무것도 하지 않는다(Node도 그렇다). `byId`에 항목이 있으면 알린다. **읽지 못하면 "있음"으로 본다**(모르는 것을 "없음"으로 접지 않는다):
//! 모양이 틀림·링크·일반 파일이 아님·상한(1MiB) 초과·읽기 오류. 링크는 따라가지 않는다(`docs` 폴더도 파일도 `O_NOFOLLOW`·`symlink_metadata`로 본다). 크기는 읽기 전에 열린 파일에서 본다.
//!
//! 알리는 규칙: **세션마다 한 번**(체크포인트마다 되풀이하지 않는다). 판정은 체크포인트를 남길 때마다 하되, 알린 뒤에는 파일을 다시 읽지도 않는다.
//! 알림을 기록하지 못했으면 다음 체크포인트가 다시 시도한다. 이 자리는 알림만 한다: 체크포인트·게이트·저장 결과를 막지도 열지도 않는다(알림 기록 실패·패닉도 삼키고 로그만 남긴다).
//!
//! Node와 다른 점:
//! ① Node의 `loadStore`는 읽기·파싱 실패를 모두 "비었음"으로 접는다(조용히 건너뜀). 여기서는 읽지 못하면 알린다.
//! ② Node는 `byId[요구사항 id]`가 있는 요구사항만 일한다. 여기서는 `byId`에 키가 하나라도 있으면(값의 모양과 상관없이) "있음"이다. 어떤 요구사항이 실제로 일했을지 평가하지 않는다(평가를 옮기지 않았다).
//! ③ Node는 `docs`가 링크여도 따라 읽는다. 여기서는 따라가지 않고 모름(=알림)이다.

use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;

use super::boot_run::LiveBoot;
use super::serve::Shared;

/// 발행 기록 파일(작업 복사본 안의 상대 경로)
pub const FILE: &str = "docs/requirements.issues.json";
/// 읽기 상한. 열린 파일의 크기로 읽기 전에 본다
pub const MAX_BYTES: u64 = 1 << 20;
/// 알림 글. 화면에 그대로 나간다
pub const NOTICE: &str = "이 엔진은 아직 요구사항 이슈를 GitHub에 동기화하지 않습니다. 발행 기록(docs/requirements.issues.json)이 있어도 이슈의 상태 댓글·라벨은 이 엔진에서 갱신되지 않습니다";

/// 발행 기록 파일 판정의 결과
#[derive(Debug, PartialEq, Eq)]
pub enum Records {
    /// 파일이 없다(`docs` 폴더가 없거나 일반 파일인 경우 포함)
    Absent,
    /// 읽었고 `byId`가 없거나 비었다
    Empty,
    /// 읽었고 `byId`에 항목이 있다
    Present { count: usize },
    /// 읽지 못했다(까닭). "있음"으로 본다
    Unknown(String),
}

impl Records {
    /// 알릴 것인가: 있거나 모르면 알린다
    pub fn should_notify(&self) -> bool {
        matches!(self, Records::Present { .. } | Records::Unknown(_))
    }
}

fn unknown(reason: impl Into<String>) -> Records {
    Records::Unknown(reason.into())
}

/// 작업 복사본의 발행 기록 파일을 본다. 링크를 따라가지 않고, 크기는 읽기 전에 본다
pub fn probe(work_dir: &Path) -> Records {
    match fs::symlink_metadata(work_dir.join("docs")) {
        Ok(meta) if meta.file_type().is_symlink() => return unknown("docs가 링크입니다"),
        // 일반 파일이면 그 아래에 기록이 있을 수 없다
        Ok(meta) if !meta.is_dir() => return Records::Absent,
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Records::Absent,
        Err(error) => return unknown(format!("docs를 확인하지 못했습니다: {error}")),
    }
    // O_NOFOLLOW: 마지막 구성 요소가 링크면 ELOOP로 거절한다. O_NONBLOCK: 이름 붙은 파이프가 와도 열기에서 멈추지 않는다
    let opened = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC).open(work_dir.join(FILE));
    let file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Records::Absent,
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => return unknown("발행 기록 파일이 링크입니다"),
        Err(error) => return unknown(format!("발행 기록 파일을 열지 못했습니다: {error}")),
    };
    let meta = match file.metadata() {
        Ok(meta) => meta,
        Err(error) => return unknown(format!("발행 기록 파일을 확인하지 못했습니다: {error}")),
    };
    if !meta.is_file() {
        return unknown("발행 기록 파일이 일반 파일이 아닙니다");
    }
    if meta.len() > MAX_BYTES {
        return unknown(format!("발행 기록 파일이 너무 큽니다({} 바이트, 상한 {MAX_BYTES})", meta.len()));
    }
    // 크기를 본 뒤 커졌어도 상한 + 1바이트까지만 읽는다
    let mut bytes = Vec::new();
    if let Err(error) = file.take(MAX_BYTES + 1).read_to_end(&mut bytes) {
        return unknown(format!("발행 기록 파일을 읽지 못했습니다: {error}"));
    }
    if bytes.len() as u64 > MAX_BYTES {
        return unknown("발행 기록 파일이 읽는 사이 상한을 넘었습니다");
    }
    let Ok(Value::Object(top)) = serde_json::from_slice::<Value>(&bytes) else { return unknown("발행 기록 파일의 모양이 올바르지 않습니다") };
    match top.get("byId") {
        None | Some(Value::Null) => Records::Empty,
        Some(Value::Object(by_id)) if by_id.is_empty() => Records::Empty,
        Some(Value::Object(by_id)) => Records::Present { count: by_id.len() },
        Some(_) => unknown("발행 기록 파일의 byId 모양이 올바르지 않습니다"),
    }
}

/// 체크포인트를 남긴 뒤 부른다. 판정하고, 알려야 하며 아직 알리지 않았으면 알림을 한 번 낸다. 알림만 한다: 어떤 실패·패닉도 밖으로 번지지 않는다.
/// 파일을 읽으므로 막히는 일이다. 부르는 쪽이 블로킹 작업으로 띄운다
pub fn notify_if_published(boot: &Arc<LiveBoot>, shared: &Shared, id: &str) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !boot.claim_issue_sync_notice() {
            return; // 이미 알렸다: 다시 읽지도 않는다
        }
        // 발행 기록은 프로젝트 파일이라 작업 트리에서 읽는다(내 폴더 방식은 사용자 폴더). 그 자리가 만들 때의 폴더가 아니면 읽지 않고 모름(=알림)이다(#1883)
        let records = match boot.local_folder_unchanged() {
            Ok(()) => probe(Path::new(boot.work_tree())),
            Err(reason) => Records::Unknown(reason),
        };
        if !records.should_notify() {
            boot.release_issue_sync_notice();
            return;
        }
        let text = match &records {
            Records::Unknown(reason) => format!("{NOTICE} (발행 기록 파일을 읽지 못해 있는 것으로 봅니다: {reason})"),
            _ => NOTICE.to_owned(),
        };
        eprintln!("[b-studio] 세션 {id}: 요구사항 이슈 발행 기록이 있어 동기화 안내를 냅니다: {records:?}");
        match super::session_effects::emit_notice(shared, id, &text) {
            Ok(_) => {}
            Err(reason) => {
                boot.release_issue_sync_notice();
                eprintln!("[b-studio] 세션 {id}의 알림을 기록하지 못했습니다: {reason}");
            }
        }
    }));
    if result.is_err() {
        boot.release_issue_sync_notice();
        eprintln!("[b-studio] 세션 {id}: 요구사항 이슈 발행 기록 판정이 패닉했습니다");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn work() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("docs")).unwrap();
        dir
    }

    fn put(dir: &tempfile::TempDir, text: &str) {
        fs::write(dir.path().join(FILE), text).unwrap();
    }

    fn is_unknown(records: &Records) -> bool {
        matches!(records, Records::Unknown(_))
    }

    #[test]
    fn 파일이_없으면_없음이다() {
        assert_eq!(probe(work().path()), Records::Absent);
        assert_eq!(probe(tempfile::tempdir().unwrap().path()), Records::Absent, "docs 폴더도 없다");
    }

    #[test]
    fn docs가_일반_파일이면_그_아래_기록은_있을_수_없어_없음이다() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("docs"), "x").unwrap();
        assert_eq!(probe(dir.path()), Records::Absent);
    }

    #[test]
    fn by_id가_비었거나_없거나_null이면_비어_있다() {
        for text in ["{\"byId\":{}}", "{\"tracking\":{\"issue\":1}}", "{\"byId\":null}", "{}", " {\"byId\" : { } } \n"] {
            let dir = work();
            put(&dir, text);
            assert_eq!(probe(dir.path()), Records::Empty, "{text}");
        }
    }

    #[test]
    fn by_id에_항목이_있으면_있음이고_개수를_센다() {
        let dir = work();
        put(&dir, "{\"byId\":{\"REQ-1\":{\"issue\":3},\"REQ-2\":null}}");
        assert_eq!(probe(dir.path()), Records::Present { count: 2 }, "값의 모양과 상관없이 키가 있으면 있다");
    }

    #[test]
    fn 모양이_틀리면_모름이다() {
        for text in ["", "not json", "[]", "null", "\"x\"", "{\"byId\":[]}", "{\"byId\":\"x\"}", "{\"byId\":1}", "{\"byId\":{", "\u{feff}{\"byId\":{}}"] {
            let dir = work();
            put(&dir, text);
            let records = probe(dir.path());
            assert!(is_unknown(&records), "{text:?} -> {records:?}");
        }
    }

    #[test]
    fn 링크는_따라가지_않고_모름이다() {
        // 파일이 링크: 가리키는 곳이 비어 있어도 없음이 아니다
        let dir = work();
        let target = dir.path().join("real.json");
        fs::write(&target, "{\"byId\":{}}").unwrap();
        symlink(&target, dir.path().join(FILE)).unwrap();
        assert!(is_unknown(&probe(dir.path())));
        // 깨진 링크
        let dangling = work();
        symlink(dangling.path().join("nowhere"), dangling.path().join(FILE)).unwrap();
        assert!(is_unknown(&probe(dangling.path())));
        // docs가 링크
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("requirements.issues.json"), "{\"byId\":{}}").unwrap();
        let linked = tempfile::tempdir().unwrap();
        symlink(outside.path(), linked.path().join("docs")).unwrap();
        assert!(is_unknown(&probe(linked.path())));
    }

    #[test]
    fn 너무_크면_읽지_않고_모름이다() {
        let dir = work();
        let mut text = String::from("{\"byId\":{},\"pad\":\"");
        text.push_str(&"a".repeat(MAX_BYTES as usize));
        text.push_str("\"}");
        put(&dir, &text);
        assert!(is_unknown(&probe(dir.path())));
        // 상한과 같은 크기는 읽는다
        let exact = work();
        let base = "{\"byId\":{},\"pad\":\"\"}";
        let pad = MAX_BYTES as usize - base.len();
        put(&exact, &format!("{{\"byId\":{{}},\"pad\":\"{}\"}}", "a".repeat(pad)));
        assert_eq!(fs::metadata(exact.path().join(FILE)).unwrap().len(), MAX_BYTES);
        assert_eq!(probe(exact.path()), Records::Empty);
    }

    #[test]
    fn 일반_파일이_아니면_모름이다() {
        let dir = work();
        fs::create_dir(dir.path().join(FILE)).unwrap();
        assert!(is_unknown(&probe(dir.path())));
    }
}
