//! 턴 끝 게이트가 읽는 체크포인트 변경 셋 — 시험 변경(`pending_test_changes`)·바뀐 파일과 종류(`pending_changes`)·변경 전 기준(`baseline_from_checkpoints`)(H4f, ADR-289).
//! 옛 TS는 `packages/agent/src/checkpoints.ts`의 `CheckpointStore.pendingTestChanges`·`pendingChanges`와 `packages/agent/src/test-baseline.ts`의 `baselineFromCheckpoints`다.
//!
//! **어디에도 잇지 않았다.** 게이트 `check()`(H6)가 시험 약화 검사의 입력(`pending_test_changes`)과 시험 실패 피드백의 기준(`baseline_from_checkpoints`)으로 부른다.
//! 새 판정 함수를 만들지 않았다: 이름 모양·건너뛰기 표시·단언 수는 `jangseung_guard::test_weakening`, 목록 읽기는 `jangseung_guard::checkpoint_git`, 파일 내용 읽기는 체크포인트의 `blobAt`,
//! 중첩 저장소·숨은 인덱스 확인과 임시 폴더는 [`crate::checkpoint_pending`](H1)을 그대로 쓴다. git은 [`Repo`]로만 부른다(하드닝·인자 배열·인덱스 잠금 재시도가 같다).
//!
//! **막는 검사의 입력이다.** 호출부별 막는 쪽/여는 쪽:
//! - `pending_test_changes`: 끝까지 읽지 못하면 **오류**다(git 실패·중첩 저장소·위험한 저장소 설정·시험 파일이 300개 넘음·설정 파일이 1MB 넘음·변경 내용을 파일에 맞추지 못함·
//!   스테이징만 된 경로를 확인하지 못함). 빈 목록("시험 변경 없음")으로 접지 않는다. 부르는 쪽(H6)이 "확인하지 못함"으로 닫는다.
//! - `pending_changes`: 같다. 맨 앞에서 저장소 설정을 보고, 중첩 저장소와 숨은 인덱스 표시를 확인한다(거부 목록: 모르면 걸린 것).
//! - `baseline_from_checkpoints`: 읽지 못하면 던지지 않고 `Unknown`이다(옛 코드와 같다). `Unknown`은 어디서도 "변경 전에도 실패"가 되지 않는다(라벨 `before`는 `Ok` 스냅샷으로만 나온다).
//!   이 값은 피드백 글에만 쓰고 통과·실패 판정을 바꾸지 않는다(옛 `test-baseline.ts` 머리말).
//!
//! **시험 변경이 숨은 인덱스 확인을 하지 않는 이유**: 진짜 인덱스를 복사하지 않고 HEAD에서 새로 만든 임시 인덱스에 `add -A` 하므로 `skip-worktree`·`assume-unchanged` 표시와 옛 stat 캐시가 없다.
//! 표시 뒤에 지우거나 고친 시험 파일도 내용으로 다시 읽힌다(벡터 `hidden-*`가 Node와 같다고 확인). 확인하면 정확히 읽을 수 있는 것을 거절한다.
//! 목록(`status`)은 표시를 보지 못하므로 확인한다(H1과 같다).
//!
//! Node와 일부러 다른 것(시험으로 고정):
//! ① 스테이징만 된 새 경로(`diff --cached --diff-filter=A`)의 `lstat`이 "없음"(ENOENT·ENOTDIR)이 아닌 이유로 실패하면 오류다. Node는 어떤 실패든 "없음"으로 건너뛰어, 읽을 수 없는 폴더 안의 새 시험 파일이 임시 인덱스에 오르지 못한다.
//! ①-2 스테이징만 된 새 경로 목록은 `--no-renames`로 읽는다(보안 검토 지적, 트러블슈팅 529). Node는 이 인자가 없어 `diff.renames` 설정(기본 켜짐)이 새 경로를 `R`·`C`로 읽어 목록에서 뺀다. Node가 같게 고쳐질 때까지(#1630) 다르다.
//! ①-3 진짜 인덱스의 스테이징된 삭제(`git rm --cached`)를 임시 인덱스에서도 지운 뒤 `add -A` 한다(트러블슈팅 530). Node는 옮기지 않아 무시 목록에 든 채 작업 폴더에 남은 시험 파일의 삭제를 놓친다. Node가 같게 고쳐질 때까지(#1632) 다르다.
//! ①-4 숨은 인덱스 표시가 걸린 경로의 진짜 인덱스 항목이 HEAD와 다르면(약한 내용을 스테이징한 뒤 표시를 걸고 작업 폴더를 되돌림) 오류다(트러블슈팅 530). 작업 폴더 쪽의 변경은 Node처럼 표시 없는 임시 인덱스가 읽는다. Node는 이 경우 빈 목록을 돌려준다(#1632).
//! ② 이름에 U+FFFD가 있는 스테이징 경로(UTF-8이 아닌 이름은 그 이름으로 파일을 열 수 없다)는 오류다.
//! ③ 위험한 저장소 설정에서 `pending_changes`와 기준이 멈춘다(Node의 `pendingChanges`·시험 변경도 같은 판정으로 멈춘다).
//! ④ `pending_changes`는 JS `localeCompare`가 아니라 UTF-16 코드 단위 순서로 정렬한다(Node는 기계의 ICU에 달렸다). 비교는 정렬한 뒤에 한다.
//! ⑤ 체크포인트 sha가 16진수 4~64자가 아니면 `Unknown(SetupFailed)`이다(Node는 아무 글자나 git 인자에 넘겼다). 빈 값은 `NoBaseline`(Node의 `!sha`).
//! ⑥ 기준의 파일 크기 상한을 내용을 읽기 **전에** 크기(`cat-file -s`)로 본다(Node는 읽은 뒤에 보았다). 크기를 묻지 못하면 건너뛰고 읽은 뒤의 합 검사가 막는다(둘 다 `TooLarge`).
//! ⑦ 기준에서 이름에 U+FFFD가 있는 바뀐 파일은 `Unknown(SetupFailed)`이다(그 이름으로는 체크포인트의 파일을 찾을 수 없어 "새 파일"로 잘못 읽힌다).
//! ⑧ 임시 폴더는 `Drop`으로 지운다(오류·취소·패닉에서도 남지 않는다). 안의 링크는 따라가지 않고 링크만 지운다.
//!
//! 상한: 시험 파일·Rust 파일 300개, 설정 파일 하나 1,000,000바이트, 기준의 바뀐 파일 200개·내용 합 256KiB. 모두 넘으면 오류 또는 `TooLarge`이고 조용히 자르지 않는다.
//! 출력 크기: git 한 번의 출력이 64MiB를 넘으면 `exec_git`이 오류로 끝낸다(시험하지 않았다).

use base64::Engine;
use jangseung_guard::checkpoint_git as cg;
use jangseung_guard::js;
use jangseung_guard::node_path;
use jangseung_guard::test_weakening::{parse_name_status_json, patches_by_file, Change};
use serde_json::{json, Value};

use crate::checkpoint_pending::{assert_flagged_index_matches_head, assert_no_hidden_index_changes, assert_no_nested_repos, cat, dec, enc, is_missing_error, pending_excluded_files, Scratch, CHUNK};
use crate::checkpoint_remote::{Fail, Repo};

type Res<T> = Result<T, Fail>;

/// 더해진 줄을 읽는 시험 파일·Rust 파일 수의 상한. 넘으면 끝까지 읽지 못한 것으로 오류다. Node와 같다
const MAX_TEST_CHANGE_FILES: usize = 300;
/// 시험 설정 파일(바뀐 뒤·바뀌기 전) 하나의 바이트 상한. Node와 같다
const MAX_CONFIG_FILE_BYTES: u64 = 1_000_000;
/// 변경 전 기준의 내용 합 상한(바이트)·바뀐 파일 수 상한. `test-baseline.ts`와 같다
pub const MAX_BASELINE_BYTES: usize = 256 * 1024;
pub const MAX_BASELINE_FILES: usize = 200;
/// 시험 변경 읽기의 임시 폴더 이름 머리. Node와 같다
const TEST_DIFF_PREFIX: &str = "b-studio-test-diff-";

macro_rules! g {
    ($($arg:expr),* $(,)?) => { vec![$(String::from($arg)),*] };
}

fn fail<T>(message: impl Into<String>) -> Res<T> {
    Err(Fail::Checkpoint(message.into()))
}

fn io_fail(error: std::io::Error) -> Fail {
    Fail::Io(format!("{error}"))
}

// ── 바뀐 파일과 종류 ─────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Deleted,
    Modified,
}

impl ChangeKind {
    /// TS `PendingChange['change']`의 글자
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeKind::Added => "added",
            ChangeKind::Deleted => "deleted",
            ChangeKind::Modified => "modified",
        }
    }
}

/// 마지막 체크포인트 이후 바뀐 파일 하나(프로젝트 기준 경로)와 바뀐 종류
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingChange {
    pub file: String,
    pub change: ChangeKind,
}

/// 마지막 체크포인트 이후 바뀐 파일과 바뀐 종류, UTF-16 코드 단위 순서(옛 `pendingChanges`). 순서: 저장소 설정 → 중첩 저장소 → 숨은 인덱스 표시 → `git status`.
/// 하나라도 못 하면 목록을 내지 않는다
pub async fn pending_changes(repo: &mut Repo) -> Res<Vec<PendingChange>> {
    // git을 부르기 전에 저장소 설정을 본다(`status`도 필터·fsmonitor를 돌릴 수 있다)
    repo.assert_safe_local_git().await?;
    assert_no_nested_repos(repo).await?;
    assert_no_hidden_index_changes(repo).await?;
    let subdir = dec(&repo.subdir().await);
    let scope = repo.scope().await;
    let output = repo.git(cat(vec![g!["status", "--porcelain=v1", "-z", "--untracked-files=all"], scope])).await?;
    let mut list: Vec<PendingChange> = cg::pending_changes(&dec(&output), &subdir)
        .into_iter()
        .map(|(file, change)| PendingChange {
            file,
            change: match change {
                "added" => ChangeKind::Added,
                "deleted" => ChangeKind::Deleted,
                _ => ChangeKind::Modified,
            },
        })
        .collect();
    list.sort_by(|a, b| js::cmp_utf16(&a.file, &b.file));
    Ok(list)
}

// ── 시험 변경 ────────────────────────────────────────────────────────

/// 마지막 체크포인트(HEAD)와 지금 작업 복사본의 차이에서 시험을 약하게 만들 수 있는 변경을 읽는다(옛 `pendingTestChanges`, 이슈 #1436).
/// 돌려주는 [`Change`]는 `jangseung_guard::test_weakening::review_test_changes`가 그대로 받는 꼴이다: 파일마다 바뀐 종류, 시험 파일·Rust 파일·시험 설정 파일은 더해진 줄
/// (시험 파일은 지운 단언 수도, 시험 설정 파일은 바뀐 뒤 내용과 `package.json`의 바뀌기 전 내용도). 도구를 거치지 않은 셸 변경도 작업 복사본의 차이이므로 같이 잡힌다.
///
/// 이름 바꾸기는 git에게 맡긴다: 커밋이 스테이징할 때와 같게 **임시 인덱스**(HEAD에서 새로 만든 것)에 `add -A`를 하고 `diff --cached -M`으로 짝을 찾는다.
/// 진짜 인덱스·작업 트리는 건드리지 않는다. 새 객체는 임시 폴더에만 쓴다(`GIT_OBJECT_DIRECTORY`). 경로는 이름 문자열로 견주지 않는다.
/// 끝까지 읽지 못하면 오류다
pub async fn pending_test_changes(repo: &mut Repo) -> Res<Vec<Change>> {
    // add는 저장소 설정에 따라 필터(프로그램)를 부를 수 있다. git을 부르기 전에 본다(이슈 #706)
    repo.assert_safe_local_git().await?;
    assert_no_nested_repos(repo).await?;
    // 표시가 걸린 경로에 스테이징된 변경이 있으면 진짜 커밋이 담을 내용을 임시 인덱스가 읽지 못한다(`add -A`가 표시가 걸린 경로를 읽지 않는다)
    assert_flagged_index_matches_head(repo).await?;
    // 이 함수가 끝나면(오류·취소·패닉 포함) `scratch`가 놓이며 임시 폴더를 지운다
    let scratch = Scratch::make_with(repo.env.temp_dir(), TEST_DIFF_PREFIX).map_err(io_fail)?;
    let real_objects = node_path::resolve(&repo.root, &[js::trim(&dec(&repo.git(g!["rev-parse", "--git-path", "objects"]).await?))]);
    let objects_dir = scratch.path.join("objects");
    std::fs::create_dir(&objects_dir).map_err(io_fail)?;
    let (index, objects) = (scratch.path.join("index").to_string_lossy().into_owned(), objects_dir.to_string_lossy().into_owned());
    // GIT_LITERAL_PATHSPECS: 경로가 `*`·`:(`로 시작해도 패턴으로 읽지 않는다
    let env = [("GIT_INDEX_FILE", index.as_str()), ("GIT_LITERAL_PATHSPECS", "1"), ("GIT_OBJECT_DIRECTORY", objects.as_str()), ("GIT_ALTERNATE_OBJECT_DIRECTORIES", real_objects.as_str())];
    // 임시 인덱스는 진짜 인덱스를 복사하지 않고 HEAD에서 새로 만든다(표시·stat 캐시가 없어 추적하는 파일을 모두 내용으로 다시 읽는다)
    repo.run_git_env(g!["read-tree", "HEAD"], &env).await?;
    // 체크포인트 커밋은 진짜 인덱스를 쓴다. 진짜 인덱스에서 스테이징된 삭제(`git rm --cached`)는 HEAD에서 새로 만든 임시 인덱스에 없으므로 먼저 옮긴다:
    // 옮기지 않으면 작업 폴더에 남아 무시 목록에 든 파일 X는 임시 인덱스에서 계속 추적 중이라 `add -A`가 내용을 그대로 읽어 "바뀐 것 없음"이 되지만, 진짜 커밋에서는 X가 빠진다.
    // 지운 뒤의 `add -A`가 무시 대상이 아닌 파일을 다시 더하는 것은 진짜 커밋과 같다. `--no-renames`: 이름 바꾸기 찾기가 삭제를 `R`로 읽어 목록에서 빼지 않게 한다. 목록을 읽지 못하면 오류다
    let scope_for_deleted = repo.scope().await;
    let staged_deleted = dec(&repo.git(cat(vec![g!["diff", "--cached", "--no-renames", "--name-only", "-z", "--diff-filter=D", "HEAD"], scope_for_deleted])).await?);
    let deleted: Vec<String> = staged_deleted.split('\0').filter(|file| !file.is_empty()).map(str::to_owned).collect();
    if let Some(bad) = deleted.iter().find(|file| file.contains('\u{FFFD}')) {
        return fail(format!("스테이징된 삭제의 파일 이름이 UTF-8이 아니어서 끝까지 읽지 못했습니다: {bad}"));
    }
    for chunk in deleted.chunks(CHUNK) {
        let paths: Vec<String> = chunk.iter().map(|file| enc(file)).collect();
        repo.run_git_env(cat(vec![g!["rm", "--cached", "--quiet", "--ignore-unmatch", "--"], paths]), &env).await?;
    }
    // 체크포인트 커밋은 진짜 인덱스를 쓴다. 진짜 인덱스에는 있고 HEAD에는 없는 경로(`git add -f`로 올린 무시 대상 파일 등)는 `add -A`가 다시 만들지 못하므로 그 경로만 강제로 더한다.
    // `--no-renames`: 이름 바꾸기·복사 찾기(`diff.renames` 설정 포함)가 새 경로를 `R`·`C`로 읽어 `A` 목록에서 빼면 그 경로는 임시 인덱스에 오르지 못한다(지운 시험 파일 X와 비슷한 내용의 무시 파일 Y를 `add -f`). 커밋은 Y를 담는다
    let scope = repo.scope().await;
    let staged_only = dec(&repo.git(cat(vec![g!["diff", "--cached", "--no-renames", "--name-only", "-z", "--diff-filter=A", "HEAD"], scope.clone()])).await?);
    let mut present: Vec<String> = Vec::new();
    for file in staged_only.split('\0').filter(|file| !file.is_empty()) {
        if file.contains('\u{FFFD}') {
            return fail(format!("스테이징된 파일의 이름이 UTF-8이 아니어서 끝까지 읽지 못했습니다: {file}"));
        }
        // 작업 트리에서 지워진 것은 바뀐 것이 없으므로 건너뛴다(없는 경로에 add -f는 실패한다). "없음"(ENOENT·ENOTDIR) 말고는 확인하지 못한 것이다
        match tokio::fs::symlink_metadata(node_path::join(&[&repo.root, file])).await {
            Ok(_) => present.push(file.to_owned()),
            Err(error) if is_missing_error(&error) => {}
            Err(error) => return fail(format!("스테이징된 파일의 자리를 확인하지 못해 시험 변경을 끝까지 읽지 못했습니다: {file} — {error}")),
        }
    }
    for chunk in present.chunks(CHUNK) {
        let paths: Vec<String> = chunk.iter().map(|file| enc(file)).collect();
        repo.run_git_env(cat(vec![g!["add", "-f", "--"], paths]), &env).await?;
    }
    repo.run_git_env(cat(vec![g!["add", "-A"], scope]), &env).await?;
    let relative = repo.relative().await;
    let subdir = dec(&repo.subdir().await);
    let listing = repo.run_git_env(cat(vec![g!["diff", "--cached", "-M", "--name-status", "-z"], relative.clone(), g!["HEAD"]]), &env).await?;
    let listed = parse_listing(&dec(&listing))?;
    let to_read: Vec<&Listed> = listed.iter().filter(|entry| entry.scan).collect();
    if to_read.len() > MAX_TEST_CHANGE_FILES {
        return fail(format!("읽어야 할 시험 파일·Rust 파일이 {}개로 너무 많습니다(상한 {MAX_TEST_CHANGE_FILES})", to_read.len()));
    }
    let prefix = if subdir.is_empty() { String::new() } else { format!("{subdir}/") };
    let mut patches = Vec::new();
    if !to_read.is_empty() {
        // --text: 작업 폴더의 .gitattributes(`-diff`·`binary`)로 파일을 이진으로 표시해 줄이 안 보이게 하는 길을 막는다.
        // 이름을 바꾼 짝은 옛 경로도 함께 주어야 git이 짝으로 읽는다. 경로는 저장소 루트 기준이다
        let mut seen = std::collections::HashSet::new();
        let mut pathspecs: Vec<String> = Vec::new();
        for entry in &to_read {
            for file in std::iter::once(&entry.path).chain(entry.from.iter()) {
                if seen.insert(file.clone()) {
                    pathspecs.push(enc(&format!("{prefix}{file}")));
                }
            }
        }
        let patch = repo.run_git_env(cat(vec![g!["diff", "--cached", "-M", "-U0", "--no-color", "--text"], relative, g!["HEAD", "--"], pathspecs]), &env).await?;
        patches = patches_by_file(&dec(&patch), to_read.len()).map_err(Fail::Checkpoint)?;
    }
    // 시험 설정 파일은 바뀐 뒤 내용(패치를 읽은 같은 임시 인덱스에서)과 `package.json`은 바뀌기 전 내용(HEAD에서)도 읽는다(확인하는 집합과 커밋이 담는 집합이 같다)
    let mut result: Vec<Change> = Vec::with_capacity(listed.len());
    let mut next_patch = 0usize;
    for entry in &listed {
        let mut change = Change::bare(entry.status, &entry.path);
        change.from = entry.from.clone();
        let patch = if entry.scan {
            let patch = &patches[next_patch];
            next_patch += 1;
            Some(patch)
        } else {
            None
        };
        if let Some(patch) = patch {
            change.added = Some(patch.added.clone());
            if patch.assertions_removed > 0 {
                change.assertions = Some((patch.assertions_added, patch.assertions_removed));
            }
        }
        if entry.needs_after {
            change.added_at = Some(patch.map(|patch| patch.at.clone()).unwrap_or_default());
            change.after = Some(read_blob(repo, &env, &format!(":0:{prefix}{}", entry.path)).await?);
        }
        if entry.needs_before && entry.status != 'A' {
            change.before = Some(read_blob(repo, &env, &format!("HEAD:{prefix}{}", entry.from.as_ref().unwrap_or(&entry.path))).await?);
        }
        result.push(change);
    }
    drop(scratch);
    Ok(result)
}

/// 이름-상태 목록의 한 항목(`parse_name_status_json`의 결과)
struct Listed {
    status: char,
    path: String,
    from: Option<String>,
    scan: bool,
    needs_after: bool,
    needs_before: bool,
}

fn parse_listing(output: &str) -> Res<Vec<Listed>> {
    // 어긋난 출력은 통과로 읽지 않고 던진다(판정 쪽이 낸 오류를 그대로 올린다)
    let json = parse_name_status_json(output).map_err(Fail::Checkpoint)?;
    let value: Value = serde_json::from_str(&json).map_err(|error| Fail::Checkpoint(format!("변경 목록을 읽지 못했습니다: {error}")))?;
    let Some(entries) = value.get("entries").and_then(Value::as_array) else { return fail("변경 목록의 꼴이 올바르지 않습니다") };
    entries
        .iter()
        .map(|entry| {
            let text = |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_owned);
            let flag = |key: &str| entry.get(key).and_then(Value::as_bool).unwrap_or(false);
            let status = text("status").and_then(|status| status.chars().next());
            match (status, text("path")) {
                (Some(status), Some(path)) => Ok(Listed { status, path, from: text("from"), scan: flag("scan"), needs_after: flag("needsAfter"), needs_before: flag("needsBefore") }),
                _ => fail("변경 목록의 항목을 읽지 못했습니다"),
            }
        })
        .collect()
}

/// 임시 인덱스(`:0:`) 또는 HEAD의 파일 내용. 상한은 읽기 전에 크기만 먼저 묻고 본다
async fn read_blob(repo: &Repo, env: &[(&str, &str)], spec: &str) -> Res<String> {
    let size_text = repo.run_git_env(g!["cat-file", "-s", enc(spec)], env).await?;
    let size: u64 = match js::trim(&size_text).parse() {
        Ok(size) => size,
        Err(_) => return fail(format!("시험 설정 파일의 크기를 읽지 못했습니다: {}", spec_file(spec))),
    };
    if size > MAX_CONFIG_FILE_BYTES {
        return fail(format!("시험 설정 파일이 너무 커서 끝까지 읽지 못했습니다(상한 {MAX_CONFIG_FILE_BYTES}바이트): {}", spec_file(spec)));
    }
    Ok(dec(&repo.run_git_env(g!["show", enc(spec)], env).await?))
}

/// `HEAD:경로`·`:0:경로`에서 경로(오류 글에 쓴다). Node의 `spec.replace(/^[^:]*:/, '')`와 같다
fn spec_file(spec: &str) -> &str {
    spec.split_once(':').map_or(spec, |(_, rest)| rest)
}

// ── 변경 전 기준 ─────────────────────────────────────────────────────

/// 변경 전 나무를 만들 수 없는 까닭. 앞의 다섯은 이 모듈이 정하고, `OutsideService`(컨테이너에 서비스 폴더만 있는데 그 밖의 코드가 바뀌었다)·`Timeout`·`Platform`·`Aborted`는 컨테이너에서 시험을 돌리는 쪽(`runAtBaseline`, H6)이 정한다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaselineReason {
    NoBaseline,
    Timeout,
    TooLarge,
    UntrackedChanges,
    UnsupportedFile,
    SetupFailed,
    OutsideService,
    Platform,
    Aborted,
}

impl BaselineReason {
    /// TS `BaselineReason`의 글자
    pub fn as_str(self) -> &'static str {
        match self {
            BaselineReason::NoBaseline => "no-baseline",
            BaselineReason::Timeout => "timeout",
            BaselineReason::TooLarge => "too-large",
            BaselineReason::UntrackedChanges => "untracked-changes",
            BaselineReason::UnsupportedFile => "unsupported-file",
            BaselineReason::SetupFailed => "setup-failed",
            BaselineReason::OutsideService => "outside-service",
            BaselineReason::Platform => "platform",
            BaselineReason::Aborted => "aborted",
        }
    }
}

/// 기준 체크포인트와 작업 복사본이 다른 파일 하나. `content`가 `None`이면 기준에는 없던 파일(이번에 새로 만든 것)이다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineFile {
    /// 프로젝트 폴더 기준 경로
    pub path: String,
    pub content: Option<Vec<u8>>,
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaselineSnapshot {
    Ok(Vec<BaselineFile>),
    Unknown(BaselineReason),
}

/// 체크포인트 저장소에서 변경 전 기준을 모은다(옛 `baselineFromCheckpoints(...).load()`). 던지지 않는다.
/// `checkpoint_sha`는 서버가 아는 마지막 체크포인트다(저장소의 HEAD가 아니다). 다음이면 기준을 만들지 않고 `Unknown`이다:
/// 체크포인트가 없음, 체크포인트가 추적하지 않는 생성 파일이 바뀜, 링크·서브모듈이 바뀜, 파일이 너무 많거나 큼, git이 실패함
pub async fn baseline_from_checkpoints(repo: &mut Repo, checkpoint_sha: Option<&str>) -> BaselineSnapshot {
    let sha = match checkpoint_sha {
        None | Some("") => return BaselineSnapshot::Unknown(BaselineReason::NoBaseline),
        Some(sha) => sha,
    };
    // git 인자로 넘기므로 모양을 먼저 본다(옵션·rev 식이 들어올 길을 닫는다)
    if !is_hex_sha(sha) {
        return BaselineSnapshot::Unknown(BaselineReason::SetupFailed);
    }
    match load_baseline(repo, sha).await {
        Ok(snapshot) => snapshot,
        Err(_) => BaselineSnapshot::Unknown(BaselineReason::SetupFailed),
    }
}

fn is_hex_sha(sha: &str) -> bool {
    (4..=64).contains(&sha.len()) && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}

async fn load_baseline(repo: &mut Repo, sha: &str) -> Res<BaselineSnapshot> {
    let changes = pending_changes(repo).await?;
    if changes.len() > MAX_BASELINE_FILES {
        return Ok(BaselineSnapshot::Unknown(BaselineReason::TooLarge));
    }
    if !pending_excluded_files(repo).await?.is_empty() {
        return Ok(BaselineSnapshot::Unknown(BaselineReason::UntrackedChanges));
    }
    let mut files: Vec<BaselineFile> = Vec::new();
    let mut bytes = 0usize;
    for PendingChange { file, .. } in changes {
        // 그 이름으로는 체크포인트의 파일을 찾을 수 없다(없는 파일로 읽으면 변경 전 나무가 틀린다)
        if file.contains('\u{FFFD}') {
            return Ok(BaselineSnapshot::Unknown(BaselineReason::SetupFailed));
        }
        // 크기를 먼저 묻는다: 상한을 넘을 파일은 내용을 읽지 않는다. 묻지 못하면(링크·서브모듈·없는 파일) 건너뛰고 아래의 읽기가 정한다
        if let Some(size) = blob_size(repo, sha, &file).await {
            if bytes.saturating_add(size) > MAX_BASELINE_BYTES {
                return Ok(BaselineSnapshot::Unknown(BaselineReason::TooLarge));
            }
        }
        let blob = match crate::checkpoint_local::dispatch(repo, "blobAt", &json!({ "file": enc(&file), "ref": sha })).await {
            Some(result) => result?,
            None => return fail("파일 읽기 경로를 찾지 못했습니다"),
        };
        match blob.get("kind").and_then(Value::as_str) {
            Some("unsupported") => return Ok(BaselineSnapshot::Unknown(BaselineReason::UnsupportedFile)),
            Some("file") => {
                let Some(content) = blob.get("content").and_then(Value::as_str).and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok()) else {
                    return fail("파일 내용의 꼴이 올바르지 않습니다");
                };
                bytes = bytes.saturating_add(content.len());
                if bytes > MAX_BASELINE_BYTES {
                    return Ok(BaselineSnapshot::Unknown(BaselineReason::TooLarge));
                }
                files.push(BaselineFile { path: file, content: Some(content), executable: blob.get("executable").and_then(Value::as_bool).unwrap_or(false) });
            }
            // 그 체크포인트에 없던 파일(이번에 새로 만든 것)
            Some("missing") => files.push(BaselineFile { path: file, content: None, executable: false }),
            _ => return fail("파일 종류를 읽지 못했습니다"),
        }
    }
    Ok(BaselineSnapshot::Ok(files))
}

/// 체크포인트의 파일 크기(바이트). 묻지 못하면 `None`
async fn blob_size(repo: &mut Repo, sha: &str, file: &str) -> Option<usize> {
    let subdir = dec(&repo.subdir().await);
    let target = if subdir.is_empty() { file.to_owned() } else { format!("{subdir}/{file}") };
    let text = repo.git(g!["cat-file", "-s", enc(&format!("{sha}:{target}"))]).await.ok()?;
    js::trim(&text).parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 체크포인트_sha의_모양() {
        for good in ["abcd", "0123456789abcdef0123456789abcdef01234567", "ABCDEF12"] {
            assert!(is_hex_sha(good), "{good}");
        }
        for bad in ["", "abc", "HEAD", "--output=x", "abcd:README.md", "g123", &"a".repeat(65)] {
            assert!(!is_hex_sha(bad), "{bad}");
        }
    }

    #[test]
    fn 오류_글의_경로는_앞의_표시를_뗀다() {
        assert_eq!(spec_file("HEAD:src/a.ts"), "src/a.ts");
        assert_eq!(spec_file("HEAD:a:b.ts"), "a:b.ts");
    }

    #[test]
    fn 임시_폴더를_놓으면_안의_링크는_따라가지_않고_링크만_지운다() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("keep.txt"), "keep").unwrap();
        let scratch = Scratch::make_with(&std::env::temp_dir(), "b-studio-test-diff-unit-").unwrap();
        let path = scratch.path.clone();
        std::os::unix::fs::symlink(outside.path(), path.join("link-to-dir")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("keep.txt"), path.join("link-to-file")).unwrap();
        drop(scratch);
        assert!(!path.exists(), "임시 폴더가 남았다");
        assert_eq!(std::fs::read_to_string(outside.path().join("keep.txt")).unwrap(), "keep", "링크 너머가 지워졌다");
    }
}

// ── 변경 크기(H6d-3a, ADR-321) ───────────────────────────────────────

/// `git diff --numstat -z -M`을 부를 때 쓰는 제한 시간(옛 `changeNumstat`의 `timeout: 10_000`)
const CHANGE_NUMSTAT_TIMEOUT_MS: u64 = 10_000;

/// 체크포인트 하나가 앞 체크포인트(첫 부모) 대비 바꾼 파일별 줄 수. `git diff --numstat -z -M` 출력 그대로다(경로 규칙은 git이 정하고 해석은 부르는 쪽이 한다. 옛 `CheckpointStore.changeNumstat`).
/// 앞 체크포인트가 없으면(세션 시작) `Ok(None)`, git이 실패하면 오류다 — 부르는 쪽(변경 크기 알림, ADR-269)은 둘 다 "모름"으로 읽는다. 경로는 프로젝트 폴더로 한정한다(`--relative`).
/// 읽기 전용이다(저장소를 바꾸지 않는다). diff에는 `Repo`가 외부 diff·textconv를 끄는 인자를 붙인다.
///
/// **Node와 다른 것**: 체크포인트 sha가 16진수 4~64자가 아니면 git을 부르지 않고 오류다(Node는 아무 글자나 git 인자에 넘겨 `HEAD` 같은 이름도 받고 `-`로 시작하는 글은 옵션으로 읽혔다).
/// 호출자는 체크포인트 sha만 넘긴다. 출력은 `Repo::git`과 같은 인코딩이다(되돌리려면 `js::well_formed_from_encoded`)
pub async fn change_numstat(repo: &mut Repo, sha: &str) -> Res<Option<String>> {
    change_numstat_within(repo, sha, CHANGE_NUMSTAT_TIMEOUT_MS).await
}

/// [`change_numstat`]에 제한 시간을 정해 부른다. 시험이 짧은 제한 시간으로 시간 초과가 오류가 되는지 본다
pub async fn change_numstat_within(repo: &mut Repo, sha: &str, timeout_ms: u64) -> Res<Option<String>> {
    if !(4..=64).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return fail("체크포인트 sha가 16진수 4~64자가 아닙니다");
    }
    let Some(parent) = repo.first_parent(sha).await? else { return Ok(None) };
    let relative = repo.relative().await;
    let output = repo.run_git_bytes(cat(vec![g!["diff", "--numstat", "-z", "-M"], relative, g![parent, sha]]), Some(timeout_ms)).await?;
    Ok(Some(enc(&String::from_utf8_lossy(&output))))
}
