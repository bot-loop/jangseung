//! 지금 변경(`GET /api/sessions/:id/changes`, #924·#1938)의 본체: 마지막 체크포인트 이후 바뀐 파일마다 diff를 만들어 화면이 받는 JSON 글로 돌려준다.
//! 옛 TS는 `apps/studio/lib/server/sessions.ts`의 `liveChanges`·`newFilePatch`·`countPatchLines`와 `packages/agent/src/checkpoints.ts`의 `pendingPatch`다.
//!
//! **막는 쪽/여는 쪽.** 호출부마다:
//! - `denied`(코드 화면에서 빼는 경로): **막는 쪽(거부 목록)**. 걸린 파일은 목록에서 빠지고 내용을 읽지 않는다. 판정은 부르는 쪽이 넘긴다(`agents_pending::is_denied_path`).
//! - `redact`: **막는 쪽**. 가린 결과를 만들지 못하면(`None`) 내용을 내보내지 않고 오류로 끝낸다. 가림은 **자르기 전에** 한다(`cap_text` 앞, 새 파일은 패치 전체).
//!   부르는 쪽은 시크릿을 쥐지 않고 지금 선언도 없음을 확인한 세션에서만 원문을 돌려주는 가림을 넘긴다. 그렇지 않은 세션은 이 함수를 부르지 않는다.
//! - 새 파일 읽기(`read_project_prefix`): **여는 쪽(읽기)이라 좁게** 간다. 경로의 어느 조각도 링크를 따라가지 않고, 프로젝트 밖으로 나가는 경로는 읽지 않으며, 연 파일이 일반 파일인지
//!   `fstat`으로 본 뒤 `min(크기, 96KiB)`만 읽는다(**읽기 전에** 상한). 링크·폴더·장치·읽지 못한 파일은 `unsupported`다(내용을 내보내지 않는다).
//! - 끝까지 읽지 못하면(git 실패·중첩 저장소·위험한 저장소 설정·가림 불가·체크포인트 목록 읽기 실패) 빈 목록이 아니라 **오류**다. 조용히 건너뛰는 자리가 없다.
//!
//! Node와 일부러 다른 것(시험으로 고정):
//! ① 새 파일을 읽을 때 링크를 따라가지 않는다. Node는 `lstat` 뒤에 경로로 `open`해 그 사이에 파일을 링크로 바꾸면 링크 너머를 읽는다. 여기서는 열 때부터 `O_NOFOLLOW`이고 중간 폴더도 링크면 읽지 않는다(`unsupported`).
//! ② 패치를 읽을 때 `GIT_LITERAL_PATHSPECS=1`이다. Node는 파일 이름을 git 경로 패턴으로 읽어(`*`·`?`·`[`·`:(`) 이름이 패턴 모양이면 다른 파일의 diff가 그 항목에 섞일 수 있다.
//!    같은 이름의 파일만 읽으므로 평범한 이름에서는 Node와 같다.
//! ③ 저장소 설정을 먼저 본다(`pending_changes`의 `assert_safe_local_git`). Node의 `pendingChanges`·`pendingPatch`는 보지 않고 `status`·`diff`를 부른다(트러블슈팅 474).
//! ④ 체크포인트 목록(`head`)을 읽지 못하면 오류다. Node는 `head`만 빼고 답한다.
//! ⑤ 목록 순서는 JS `localeCompare`가 아니라 UTF-16 코드 단위 순서다(`pending_changes`, ADR-289 ④).

use jangseung_guard::checkpoint_git as cg;
use jangseung_guard::js;
use serde_json::json;

use crate::checkpoint_changes::{pending_changes, ChangeKind};
use crate::checkpoint_pending::{cat, dec, enc};
use crate::checkpoint_remote::{Fail, Repo};
use crate::workspace_io::{read_project_prefix, PrefixRead};

type Res<T> = Result<T, Fail>;

/// 한 번에 내는 파일 수(`LIVE_CHANGES_MAX_FILES`)
pub const MAX_FILES: usize = 300;
/// diff 글자 수(UTF-16 코드 단위)의 합이 이 값에 닿으면 그 뒤 파일은 내용을 읽지 않는다(`LIVE_CHANGES_MAX_CHARS`)
pub const MAX_CHARS: usize = 600_000;
/// 새 파일 하나에서 읽는 바이트(`LIVE_NEW_FILE_BYTES`)
pub const NEW_FILE_BYTES: usize = 96 * 1024;
/// 패치 하나의 글자 수 상한(`MAX_PATCH_CHARS`)
pub const MAX_PATCH_CHARS: usize = 200_000;

/// 파일 하나가 화면에 보이는 모양
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    Patch { patch: String, truncated: bool },
    Binary,
    Unsupported,
    /// 글자 수 합이 상한에 닿아 읽지 않았다
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveFile {
    pub file: String,
    pub change: ChangeKind,
    pub shown: Shown,
    pub added: u64,
    pub removed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveChanges {
    pub files: Vec<LiveFile>,
    pub truncated: bool,
    pub head: Option<String>,
}

/// diff에서 더한 줄과 뺀 줄 수. `+++`·`---`로 시작하는 줄은 세지 않는다(`countPatchLines`)
pub fn count_patch_lines(patch: &str) -> (u64, u64) {
    let (mut added, mut removed) = (0, 0);
    for line in patch.split('\n') {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

/// JS `/^Binary files /m.test(patch)`. 정규식의 `^`는 글 처음과 줄 끝 글자(`\n`·`\r`·U+2028·U+2029) 바로 뒤다
pub fn has_binary_header(patch: &str) -> bool {
    const HEAD: &str = "Binary files ";
    if patch.starts_with(HEAD) {
        return true;
    }
    patch.char_indices().any(|(at, c)| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') && patch[at + c.len_utf8()..].starts_with(HEAD))
}

/// 새 파일의 앞부분(`bytes`, 파일 크기 `size`)을 빈 파일 대비 패치로 만든다(`newFilePatch`의 읽은 뒤 부분). 앞 8000바이트에 NUL이 있으면 바이너리다.
/// 잘렸으면(`size > bytes.len()`) 마지막 `\n` 뒤를 버린다. 글자 해석은 `Buffer.toString('utf8')`처럼 잘못된 바이트마다 U+FFFD다
pub fn new_file_shown(file: &str, bytes: &[u8], size: u64, redact: impl Fn(&str) -> Option<String>) -> Res<Shown> {
    if bytes.iter().take(8_000).any(|byte| *byte == 0) {
        return Ok(Shown::Binary);
    }
    let cut = size > bytes.len() as u64;
    let decoded = String::from_utf8_lossy(bytes);
    let text: &str = if cut { decoded.rfind('\n').map_or("", |at| &decoded[..at + 1]) } else { &decoded };
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let body = lines.iter().map(|line| format!("+{line}")).collect::<Vec<_>>().join("\n");
    let raw = format!("--- /dev/null\n+++ b/{file}\n@@ -0,0 +1,{} @@\n{body}{}", lines.len(), if body.is_empty() { "" } else { "\n" });
    let patch = redact(&raw).ok_or_else(redact_failed)?;
    Ok(Shown::Patch { patch, truncated: cut })
}

fn redact_failed() -> Fail {
    Fail::Checkpoint("변경 내용을 가리지 못해 내보내지 않았습니다".to_owned())
}

/// 파일 하나의 모양. 새 파일은 디스크에서 앞부분을 읽고, 그 밖은 `git diff`다
async fn shown_of(repo: &mut Repo, project_root: &str, file: &str, change: ChangeKind, redact: &(impl Fn(&str) -> Option<String> + Sync)) -> Res<Shown> {
    if change == ChangeKind::Added {
        let (root, relative) = (project_root.to_owned(), file.to_owned());
        let read = tokio::task::spawn_blocking(move || read_project_prefix(std::path::Path::new(&root), &relative, NEW_FILE_BYTES)).await.map_err(|error| Fail::Io(format!("새 파일을 읽는 일이 중단됐습니다: {error}")))?;
        return match read {
            // 읽지 못한 파일(없음·링크·일반 파일이 아님·권한)은 내용 없이 알린다(`unsupported`)
            PrefixRead::Missing | PrefixRead::Irregular(_) => Ok(Shown::Unsupported),
            PrefixRead::Bytes { bytes, size } => new_file_shown(file, &bytes, size, redact),
        };
    }
    let subdir = dec(&repo.subdir().await);
    let target = if subdir.is_empty() { file.to_owned() } else { format!("{subdir}/{file}") };
    let relative = repo.relative().await;
    let output = repo.run_git_env(cat(vec![vec!["diff".to_owned(), "--no-color".to_owned()], relative, vec!["HEAD".to_owned(), "--".to_owned(), enc(&target)]]), &[("GIT_LITERAL_PATHSPECS", "1")]).await?;
    // 가림은 자르기 전에(경계에 걸친 시크릿의 앞부분이 남지 않게). 자르기는 되돌린 글자의 UTF-16 길이로 한다
    let redacted = redact(&dec(&output)).ok_or_else(redact_failed)?;
    let patch = cg::cap_text(&redacted, MAX_PATCH_CHARS);
    if has_binary_header(&patch) {
        return Ok(Shown::Binary);
    }
    let truncated = patch.contains("[... 길어서");
    Ok(Shown::Patch { patch, truncated })
}

/// 마지막 체크포인트 이후의 지금 변경. `project_root`는 프로젝트 폴더(새 파일을 읽는 곳)다
pub async fn live_changes(repo: &mut Repo, project_root: &str, denied: impl Fn(&str) -> bool + Sync, redact: impl Fn(&str) -> Option<String> + Sync) -> Res<LiveChanges> {
    let pending: Vec<_> = pending_changes(repo).await?.into_iter().filter(|change| !denied(&change.file)).collect();
    let mut files = Vec::new();
    let mut chars = 0usize;
    let mut truncated = pending.len() > MAX_FILES;
    for change in pending.into_iter().take(MAX_FILES) {
        if chars >= MAX_CHARS {
            truncated = true;
            files.push(LiveFile { file: change.file, change: change.change, shown: Shown::Skipped, added: 0, removed: 0 });
            continue;
        }
        let shown = shown_of(repo, project_root, &change.file, change.change, &redact).await?;
        let patch = match &shown {
            Shown::Patch { patch, .. } => Some(patch.as_str()),
            _ => None,
        };
        chars += patch.map_or(0, js::utf16_len);
        let (added, removed) = count_patch_lines(patch.unwrap_or(""));
        files.push(LiveFile { file: change.file, change: change.change, shown, added, removed });
    }
    // 최근 체크포인트 하나와 세션 시작이 온다. 첫 항목이 마지막 체크포인트다(#955)
    let listed = match crate::checkpoint_local::dispatch(repo, "list", &json!({ "limit": 2 })).await {
        Some(Ok(value)) => value,
        Some(Err(error)) => return Err(error),
        None => return Err(Fail::Checkpoint("체크포인트 목록 읽기 경로를 찾지 못했습니다".to_owned())),
    };
    let head = match listed.as_array().and_then(|list| list.first()) {
        Some(first) => match first.get("shortSha").and_then(|sha| sha.as_str()) {
            Some(sha) => Some(dec(sha)).filter(|sha| !sha.is_empty()),
            None => return Err(Fail::Checkpoint("체크포인트 목록의 꼴을 읽지 못했습니다".to_owned())),
        },
        None => None,
    };
    Ok(LiveChanges { files, truncated, head })
}

/// `JSON.stringify(문자열)`(짝이 맞는 글자만 오는 글). 제어 글자는 `\b\t\n\f\r`이나 소문자 `\u00xx`, U+2028·U+2029·DEL은 그대로다
fn write_str(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `Response.json(liveChanges)`의 글자. 키 순서는 Node 객체 그대로다: `{files, truncated, head?}`, 파일은 `{file, change, (patch|binary|unsupported), (truncated), added, removed}`
pub fn to_json(changes: &LiveChanges) -> String {
    let mut out = String::from("{\"files\":[");
    for (index, file) in changes.files.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"file\":");
        write_str(&file.file, &mut out);
        out.push_str(&format!(",\"change\":\"{}\"", file.change.as_str()));
        match &file.shown {
            Shown::Patch { patch, truncated } => {
                out.push_str(",\"patch\":");
                write_str(patch, &mut out);
                if *truncated {
                    out.push_str(",\"truncated\":true");
                }
            }
            Shown::Binary => out.push_str(",\"binary\":true"),
            Shown::Unsupported => out.push_str(",\"unsupported\":true"),
            Shown::Skipped => {}
        }
        out.push_str(&format!(",\"added\":{},\"removed\":{}", file.added, file.removed));
        if file.shown == Shown::Skipped {
            out.push_str(",\"truncated\":true");
        }
        out.push('}');
    }
    out.push_str(&format!("],\"truncated\":{}", changes.truncated));
    if let Some(head) = &changes.head {
        out.push_str(",\"head\":");
        write_str(head, &mut out);
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    #[test]
    fn 더한_줄과_뺀_줄은_머리_줄을_세지_않는다() {
        assert_eq!(count_patch_lines("--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n+two\n context\n"), (2, 1));
        // `+++x`는 더한 줄 `++x`지만 머리 줄과 같은 모양이라 세지 않는다(Node와 같다)
        assert_eq!(count_patch_lines("+++x\n---y\n+a\n-b\n"), (1, 1));
        assert_eq!(count_patch_lines(""), (0, 0));
    }

    #[test]
    fn 바이너리_머리는_정규식_m_플래그처럼_줄_끝_글자_뒤에서도_찾는다() {
        assert!(has_binary_header("Binary files a and b differ\n"));
        assert!(has_binary_header("diff --git a/x b/x\nBinary files a/x and b/x differ\n"));
        for end in ['\r', '\u{2028}', '\u{2029}'] {
            assert!(has_binary_header(&format!("+abc{end}Binary files y")), "{end:?}");
        }
        assert!(!has_binary_header("+Binary files at the start of a content line\n"));
        assert!(!has_binary_header("a Binary files b"));
        assert!(!has_binary_header("binary files a and b"));
        assert!(!has_binary_header(""));
    }

    #[test]
    fn 새_파일은_앞_8000바이트에_널이_있을_때만_바이너리다() {
        assert_eq!(new_file_shown("a", &[b'a', 0, b'b'], 3, same).unwrap(), Shown::Binary);
        let mut late = vec![b'a'; 8_000];
        late.push(0);
        assert!(matches!(new_file_shown("a", &late, late.len() as u64, same).unwrap(), Shown::Patch { .. }));
        let mut edge = vec![b'a'; 7_999];
        edge.push(0);
        assert_eq!(new_file_shown("a", &edge, edge.len() as u64, same).unwrap(), Shown::Binary);
    }

    #[test]
    fn 새_파일은_잘렸으면_마지막_줄바꿈_뒤를_버린다() {
        let shown = new_file_shown("f.txt", b"one\ntwo\nthr", 100, same).unwrap();
        assert_eq!(shown, Shown::Patch { patch: "--- /dev/null\n+++ b/f.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n".to_owned(), truncated: true });
        // 줄바꿈이 하나도 없으면 줄 수가 0이고 머리만 남는다
        let none = new_file_shown("f.txt", b"abcdef", 100, same).unwrap();
        assert_eq!(none, Shown::Patch { patch: "--- /dev/null\n+++ b/f.txt\n@@ -0,0 +1,0 @@\n".to_owned(), truncated: true });
        // 잘리지 않았으면 마지막 줄바꿈이 없어도 그 줄을 남긴다. 빈 파일은 줄이 없다
        assert_eq!(new_file_shown("f", b"a\nb", 3, same).unwrap(), Shown::Patch { patch: "--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+a\n+b\n".to_owned(), truncated: false });
        assert_eq!(new_file_shown("f", b"", 0, same).unwrap(), Shown::Patch { patch: "--- /dev/null\n+++ b/f\n@@ -0,0 +1,0 @@\n".to_owned(), truncated: false });
        // CRLF는 `\r`을 줄 안에 둔다
        assert_eq!(new_file_shown("f", b"x\r\ny\r\n", 6, same).unwrap(), Shown::Patch { patch: "--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+x\r\n+y\r\n".to_owned(), truncated: false });
    }

    #[test]
    fn 가림을_만들지_못하면_새_파일도_내용을_내지_않는다() {
        assert!(new_file_shown("f", b"abc\n", 4, |_| None).is_err());
        // 가림은 패치 전체에 한다(머리의 파일 이름 포함)
        let shown = new_file_shown("secret-name", b"v\n", 2, |text| Some(text.replace("secret-name", "[가림]"))).unwrap();
        assert!(matches!(shown, Shown::Patch { patch, .. } if !patch.contains("secret-name")));
    }

    #[test]
    fn json은_node의_키_순서와_이스케이프로_쓴다() {
        let changes = LiveChanges {
            files: vec![
                LiveFile { file: "a\"\\\n\u{1}\u{7f}\u{2028}.txt".to_owned(), change: ChangeKind::Added, shown: Shown::Patch { patch: "p\t\r\u{8}\u{c}".to_owned(), truncated: true }, added: 1, removed: 2 },
                LiveFile { file: "b".to_owned(), change: ChangeKind::Modified, shown: Shown::Binary, added: 0, removed: 0 },
                LiveFile { file: "c".to_owned(), change: ChangeKind::Deleted, shown: Shown::Unsupported, added: 0, removed: 0 },
                LiveFile { file: "d".to_owned(), change: ChangeKind::Modified, shown: Shown::Skipped, added: 0, removed: 0 },
            ],
            truncated: true,
            head: Some("abc1234".to_owned()),
        };
        assert_eq!(
            to_json(&changes),
            "{\"files\":[{\"file\":\"a\\\"\\\\\\n\\u0001\u{7f}\u{2028}.txt\",\"change\":\"added\",\"patch\":\"p\\t\\r\\b\\f\",\"truncated\":true,\"added\":1,\"removed\":2},{\"file\":\"b\",\"change\":\"modified\",\"binary\":true,\"added\":0,\"removed\":0},{\"file\":\"c\",\"change\":\"deleted\",\"unsupported\":true,\"added\":0,\"removed\":0},{\"file\":\"d\",\"change\":\"modified\",\"added\":0,\"removed\":0,\"truncated\":true}],\"truncated\":true,\"head\":\"abc1234\"}"
        );
        assert_eq!(to_json(&LiveChanges { files: vec![], truncated: false, head: None }), "{\"files\":[],\"truncated\":false}");
    }
}
