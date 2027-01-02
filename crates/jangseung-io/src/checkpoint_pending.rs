//! 작업 복사본의 변경 읽기 — 마지막 체크포인트 이후 바뀐 파일의 목록(`pending_files`)·생성 파일 목록(`pending_excluded_files`)·내용 지문(`pending_fingerprint`)과
//! 스테이징했을 때의 지문(`staged_fingerprints`)(H1, #1608, ADR-280). 옛 TS는 `packages/agent/src/checkpoints.ts`의 `CheckpointStore.pendingFiles`·`pendingExcludedFiles`·
//! `pendingFingerprint`·`stagedFingerprints`와 그것들이 앞에서 부르는 `#assertNoNestedRepos`·`#assertNoHiddenIndexChanges`다.
//!
//! **어디에도 잇지 않았다.** 요청 시작·쓰기 직전·턴 끝 처리기(H3·H5·H6)가 이 읽기 위에 선다. git을 부르는 코드는 [`crate::checkpoint_remote`]의 [`Repo`]를 그대로 쓴다 —
//! 하드닝·위치 인자·환경·인덱스 잠금 재시도·오류 글·글자 인코딩이 체크포인트의 다른 경로와 같아야 한다. 인자는 모두 배열이고 셸 글로 잇지 않는다.
//!
//! **막는 검사의 입력이다**(읽기만 실행이 작업 복사본을 바꿨는지, 변경 추적기가 무엇을 바꿨는지는 이 값으로 정해진다). 호출부별 막는 쪽/여는 쪽:
//! - `pending_files`·`pending_fingerprint`·`staged_fingerprints`의 **읽기 실패는 오류**다. 끝까지 읽지 못한 것을 "변경 없음"으로 접지 않는다(부르는 쪽이 "확인하지 못함"으로 닫는다).
//! - 네 함수 모두 **git을 부르기 전에** 저장소 설정(`assert_safe_local_git`)을 본다. Node의 `pendingFiles`·`pendingChanges`·`pendingPatch`도 같은 확인을 먼저 한다. 하드닝 인자(`core.hooksPath`·`core.fsmonitor=false`·`core.attributesFile`·`--no-replace-objects`·`core.commitGraph=false`)는 `Repo`의 모든 호출에 들어 있다.
//! - `assert_no_hidden_index_changes`·`assert_no_nested_repos`: 막는 쪽(거부 목록). 모르는 입력(읽지 못한 이름, 못 읽은 `lstat`)은 걸린 것으로 처리한다.
//! - 지문의 `deleted`: Node와 같다(E4). 파일을 열지 못하거나 읽다 실패하면 내용 대신 `deleted`를 적는다. 읽을 수 있던 파일이 읽을 수 없게 되면 지문이 달라지므로 변경으로 잡힌다.
//!
//! Node와 일부러 다른 것(시험으로 고정):
//! ① 지문은 링크를 따라가지 않는다. Node의 `readFile`은 링크 너머의 내용을 읽는다(프로젝트 밖의 파일 변경이 지문을 바꾸고, 같은 내용의 다른 파일로 옮긴 링크는 놓친다).
//!    Rust는 링크를 `link:<가리키는 곳의 sha256>`으로 적는다. 경로의 어느 조각이 링크여도 따라가지 않는다(`workspace_io`의 dirfd·`O_NOFOLLOW`). 부모가 링크인 자리는 `deleted`다.
//! ② 지문을 읽는 동안 파일이 바뀌었으면(`complete=false`) 오류다. Node는 그때그때 읽은 내용을 해시했다.
//! ③ git이 낸 이름에 U+FFFD가 있으면(UTF-8이 아닌 이름은 글자로 바뀌어 그 이름으로는 파일을 열 수 없다) 지문은 오류다. Node는 `deleted`로 적어 그 파일을 고쳐도 지문이 같았다.
//!    `staged_fingerprints`는 부모 폴더가 링크이거나 `lstat`이 "없음" 말고 실패한 경우도 오류다(Node는 `missing`).
//! ④ 숨은 인덱스 확인의 임시 폴더는 `Drop`으로 지운다(오류·취소에서도 남지 않는다). Node는 `finally`다.
//! ⑤ 표시가 걸린 경로의 이름에 U+FFFD가 있으면 그 경로를 다시 찾을 수 없으므로 명시적으로 오류다(Node는 `lstat`이 없다고 답해 결과적으로 같은 오류가 된다. 글만 다르다).
//!
//! 이 모듈이 바꾸지 않은 기존 동작(Node와 같음): 생성 파일 목록(`pending_excluded_files`)은 체크포인트(HEAD)에 생성 파일 스냅샷이 없으면 견주지 않는다(체크포인트의 `excludedDiff`와 같은 규칙).
//! 체크포인트를 만들 때 생성 파일이 하나도 없었다면 스냅샷이 없어, 그 뒤에 생긴 생성 파일의 변경은 이 목록에 오르지 않는다. 시험(`excluded-new-generated-file`·`excluded-without-snapshot`)이 이 동작을 고정한다.
//!
//! 출력 크기: `git status`의 출력이 `GIT_MAX_BUFFER`(64MiB)를 넘으면 `exec_git`이 오류로 끝낸다(조용히 자르지 않는다). 시험하지 않았다.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use jangseung_guard::checkpoint_git as cg;
use jangseung_guard::js;
use jangseung_guard::node_path;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::checkpoint_remote::{sort_utf16, Fail, Repo};
use crate::workspace_io::{hash_project_file, lstat_project_file, readlink_project_file, FileHash, Kind};

type Res<T> = Result<T, Fail>;

/// `hash-object`·`add`에 한 번에 넘기는 경로 수(인자 길이 상한을 넘지 않게). Node와 같다
pub(crate) const CHUNK: usize = 200;
/// 숨은 인덱스 확인이 만드는 임시 폴더의 이름 머리. Node와 같다
const SCRATCH_PREFIX: &str = "b-studio-index-flag-";

macro_rules! g {
    ($($arg:expr),* $(,)?) => { vec![$(String::from($arg)),*] };
}

pub(crate) fn cat(parts: Vec<Vec<String>>) -> Vec<String> {
    parts.into_iter().flatten().collect()
}

fn fail<T>(message: impl Into<String>) -> Res<T> {
    Err(Fail::Checkpoint(message.into()))
}

/// git이 낸 글자(인코딩한 꼴)를 이름으로 되돌린다
pub(crate) fn dec(text: &str) -> String {
    js::well_formed_from_encoded(text)
}

/// 이름을 git 인자로 넘기는 꼴로 만든다(`Repo::git`이 인자를 되돌려 쓴다)
pub(crate) fn enc(text: &str) -> String {
    cg::encode_reserved(text)
}

/// 프로젝트 폴더(저장소 루트 + 하위 폴더). 옛 `projectRoot()`
async fn project_root(repo: &mut Repo) -> String {
    let subdir = dec(&repo.subdir().await);
    if subdir.is_empty() {
        repo.root.clone()
    } else {
        node_path::join(&[&repo.root, &subdir])
    }
}

/// 마지막 체크포인트 이후 바뀐 파일(새 파일과 삭제 포함, 프로젝트 기준, JS `sort()` 순서)(옛 `pendingFiles`).
/// 순서: 중첩 저장소 확인 → 숨은 인덱스 확인 → `git status`. 앞의 둘 중 하나라도 못 하면 목록을 내지 않는다
pub async fn pending_files(repo: &mut Repo) -> Res<Vec<String>> {
    // git을 부르기 전에 저장소 설정을 본다: `status`·`diff-index`·`add`는 저장소 설정의 필터(`filter.*.clean`)를 돌릴 수 있고 에이전트가 그 설정을 쓸 수 있다
    repo.assert_safe_local_git().await?;
    assert_no_nested_repos(repo).await?;
    assert_no_hidden_index_changes(repo).await?;
    let scope = repo.scope().await;
    let output = repo.git(cat(vec![g!["status", "--porcelain=v1", "-z", "--untracked-files=all"], scope])).await?;
    let subdir = dec(&repo.subdir().await);
    // 판정 함수는 raw 글자를 받는다(옛 TS가 `#git`의 raw 출력을 넘겼다). git 출력은 인코딩된 꼴이므로 되돌린다
    Ok(sort_utf16(cg::pending_files(&dec(&output), &subdir)))
}

/// 체크포인트가 git 추적에서 뺀 생성 파일(`excludedFiles` 제공자의 후보) 중 HEAD의 스냅샷과 내용이 다른 것(옛 `pendingExcludedFiles`).
/// 제공자가 없으면(`has_excluded_files`가 거짓) 빈 목록이다. 후보 이름은 경계에서 검사한다(프로젝트 밖을 가리키면 오류)
pub async fn pending_excluded_files(repo: &mut Repo) -> Res<Vec<String>> {
    repo.assert_safe_local_git().await?;
    match crate::checkpoint_local::dispatch(repo, "pendingExcludedFiles", &json!({})).await {
        Some(Ok(value)) => match value.as_array() {
            Some(files) => files.iter().map(|file| file.as_str().map(str::to_owned).ok_or_else(|| Fail::Checkpoint("생성 파일 목록의 꼴이 올바르지 않습니다".to_owned()))).collect(),
            None => fail("생성 파일 목록의 꼴이 올바르지 않습니다"),
        },
        Some(Err(error)) => Err(error),
        None => fail("생성 파일 읽기 경로를 찾지 못했습니다"),
    }
}

pub(crate) async fn assert_no_nested_repos(repo: &mut Repo) -> Res<()> {
    match crate::checkpoint_local::dispatch(repo, "assertNoNestedRepos", &json!({})).await {
        Some(result) => result.map(|_| ()),
        None => fail("중첩 저장소 확인 경로를 찾지 못했습니다"),
    }
}

/// 마지막 체크포인트 이후 바뀐 파일(추적 밖 생성물 포함)의 지문(옛 `pendingFingerprint`). 줄마다 `<경로> <내용 sha256 | deleted>`, 경로를 JS `sort()` 순서로 `\n`으로 잇는다.
/// 파일을 읽지 못했거나 없으면 `deleted`다(E4). 링크는 `link:<가리키는 곳의 sha256>`이다(위 ①)
pub async fn pending_fingerprint(repo: &mut Repo) -> Res<String> {
    // `subdir` 읽기(`git config`)도 git이라 맨 앞에서 본다
    repo.assert_safe_local_git().await?;
    let root = project_root(repo).await;
    let tracked = pending_files(repo).await?;
    let generated = pending_excluded_files(repo).await?;
    let files = merge_sorted(tracked, generated);
    // 파일을 읽고 해시하는 일은 막는 호출이라 비동기 실행기를 붙잡지 않게 따로 돌린다
    let lines = tokio::task::spawn_blocking(move || -> Res<Vec<String>> { files.iter().map(|file| Ok(format!("{file} {}", content_print(&root, file)?))).collect() })
        .await
        .map_err(|error| Fail::Checkpoint(format!("파일의 지문을 읽는 일이 중단됐습니다: {error}")))??;
    Ok(lines.join("\n"))
}

/// 추적 파일과 생성 파일의 목록을 중복 없이 JS `sort()` 순서로 합친다
fn merge_sorted(tracked: Vec<String>, generated: Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    sort_utf16(tracked.into_iter().chain(generated).filter(|file| seen.insert(file.clone())).collect())
}

/// 파일 하나의 내용 지문. 일반 파일은 sha256(소문자 16진), 링크는 `link:<대상 글자의 sha256>`, 열 수 없거나 없거나 일반 파일이 아니면 `deleted`
fn content_print(root: &str, file: &str) -> Res<String> {
    if file.contains('\u{FFFD}') {
        // git이 UTF-8이 아닌 이름을 U+FFFD로 바꿔 냈다. 그 이름으로는 실제 파일을 찾을 수 없으므로 `deleted`로 접지 않는다
        return fail(format!("파일 이름이 UTF-8이 아니어서 지문을 읽지 못했습니다: {file}"));
    }
    let base = Path::new(root);
    match lstat_project_file(base, file) {
        Ok(stat) => match stat.kind {
            Kind::Link => match readlink_project_file(base, file) {
                Ok(target) => Ok(format!("link:{}", hex(&Sha256::digest(target.as_bytes())))),
                Err(failure) if failure.is_missing() => Ok("deleted".to_owned()),
                Err(failure) => fail(format!("링크를 읽지 못해 지문을 읽지 못했습니다: {file} — {}", failure.code())),
            },
            Kind::File => print_of_hash(file, hash_project_file(base, file)),
            // 폴더·장치: Node의 `readFile`이 실패하는 자리
            Kind::Dir | Kind::Other => Ok("deleted".to_owned()),
        },
        // 없음, 부모가 링크, 열 수 없는 부모: 파일을 읽을 수 없다
        Err(_) => Ok("deleted".to_owned()),
    }
}

/// 일반 파일을 조각으로 읽어 해시한 결과의 지문(내용 전체를 메모리에 올리지 않는다)
fn print_of_hash(file: &str, hashed: FileHash) -> Res<String> {
    match hashed {
        FileHash::Hash { hex, complete: true } => Ok(hex),
        FileHash::Hash { .. } => fail(format!("파일을 읽는 동안 바뀌어 지문을 읽지 못했습니다: {file}")),
        // 열 수 없다(권한·링크로 바뀜·없어짐): Node의 `readFile` 실패와 같다
        FileHash::Missing | FileHash::Irregular(_) => Ok("deleted".to_owned()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 작업 복사본의 파일이 지금 스테이징되면 인덱스에 들어갈 모습의 지문(프로젝트 기준 경로 → 지문)(옛 `stagedFingerprints`).
/// 일반 파일은 git이 add할 때와 같은 변환(줄 끝, 필터)을 거친 `blob:<id>`, 없는 파일은 `missing`, 링크는 `link:<가리키는 곳>`, 그 밖(폴더, 장치)은 `other`다.
/// 맨 앞에서 저장소 설정을 본다(`hash-object`도 add처럼 필터를 돈다, 이슈 #706). 끝까지 읽지 못하면 오류다
pub async fn staged_fingerprints(repo: &mut Repo, files: &[String]) -> Res<BTreeMap<String, String>> {
    repo.assert_safe_local_git().await?;
    let root = project_root(repo).await;
    let subdir = dec(&repo.subdir().await);
    let list: Vec<String> = files.to_vec();
    let (mut prints, regular) = tokio::task::spawn_blocking(move || -> Res<(BTreeMap<String, String>, Vec<String>)> {
        let base = Path::new(&root);
        let mut prints = BTreeMap::new();
        let mut regular: Vec<String> = Vec::new();
        for file in list {
            match lstat_project_file(base, &file) {
                Ok(stat) => match stat.kind {
                    Kind::Link => match readlink_project_file(base, &file) {
                        Ok(target) => {
                            prints.insert(file, format!("link:{target}"));
                        }
                        Err(failure) => return fail(format!("링크를 읽지 못해 지문을 읽지 못했습니다: {file} — {}", failure.code())),
                    },
                    Kind::File => regular.push(file),
                    Kind::Dir | Kind::Other => {
                        prints.insert(file, "other".to_owned());
                    }
                },
                // 없다는 답(ENOENT·ENOTDIR)만 `missing`이다. 부모가 링크이거나 그 밖의 오류는 읽지 못한 것이다
                Err(failure) if failure.is_missing() => {
                    prints.insert(file, "missing".to_owned());
                }
                Err(failure) => return fail(format!("파일 자리를 확인하지 못해 지문을 읽지 못했습니다: {file} — {}", failure.code())),
            }
        }
        Ok((prints, regular))
    })
    .await
    .map_err(|error| Fail::Checkpoint(format!("파일의 지문을 읽는 일이 중단됐습니다: {error}")))??;
    // 인자 길이 상한을 넘지 않게 나눠 부른다. 순서대로 한 줄에 id 하나가 온다
    let mut done: HashSet<&String> = HashSet::new();
    let unique: Vec<&String> = regular.iter().filter(|file| done.insert(*file)).collect();
    for chunk in unique.chunks(CHUNK) {
        let paths: Vec<String> = chunk.iter().map(|file| enc(&if subdir.is_empty() { (*file).clone() } else { format!("{subdir}/{file}") })).collect();
        let output = repo.git(cat(vec![g!["hash-object", "--"], paths])).await?;
        for (file, print) in pair_blob_ids(chunk, &output)? {
            prints.insert(file, print);
        }
    }
    Ok(prints)
}

/// `hash-object`가 낸 줄(파일마다 id 하나, 순서대로)을 파일에 맞춘다. 그 사이에 파일이 사라지거나 바뀌어 개수가 맞지 않으면 어느 것도 믿지 않는다
fn pair_blob_ids(chunk: &[&String], output: &str) -> Res<Vec<(String, String)>> {
    let ids: Vec<&str> = output.split('\n').filter(|id| !id.is_empty()).collect();
    if ids.len() != chunk.len() {
        return fail("파일의 지문을 읽는 동안 작업 복사본이 바뀌었습니다");
    }
    Ok(chunk.iter().zip(ids).map(|(file, id)| ((*file).clone(), format!("blob:{id}"))).collect())
}

// ── 숨은 인덱스 확인 ─────────────────────────────────────────────────────

/// 인덱스에 `skip-worktree`·`assume-unchanged` 표시가 걸린 경로(프로젝트 범위). 이름을 읽지 못하면 오류다
pub(crate) async fn flagged_paths(repo: &mut Repo) -> Res<Vec<String>> {
    let scope = repo.scope().await;
    let listing = dec(&repo.git(cat(vec![g!["ls-files", "-v", "-z"], scope])).await?);
    // 태그: `H`는 보통, `S`는 skip-worktree, 소문자는 assume-unchanged(`s`는 둘 다). 그 밖의 태그(M·R·C·K·?)는 표시가 아니다
    let mut flagged: Vec<String> = Vec::new();
    for record in listing.split('\0') {
        // 태그 한 글자와 공백 뒤가 경로다. 세 글자 미만이면 경로가 없다
        if record.chars().count() < 3 {
            continue;
        }
        let tag = record.chars().next().unwrap_or(' ');
        if tag == 'S' || tag.is_ascii_lowercase() {
            let file: String = record.chars().skip(2).collect();
            if file.contains('\u{FFFD}') {
                return fail("인덱스 표시가 걸린 파일의 이름이 UTF-8이 아니어서 끝까지 확인하지 못했습니다. 표시를 지우거나 파일 이름을 바꾼 뒤 다시 시도하세요");
            }
            flagged.push(file);
        }
    }
    Ok(flagged)
}

/// 표시가 걸린 경로 가운데 진짜 인덱스의 항목이 HEAD와 다른 것(`diff-index --cached`). 진짜 커밋의 `add -A`는 표시가 걸린 경로를 읽지 않아 이 스테이징된 내용을 그대로 담는다
pub(crate) async fn flagged_index_changed(repo: &Repo, flagged: &[String]) -> Res<HashSet<String>> {
    let mut hidden: HashSet<String> = HashSet::new();
    // 경로를 패턴으로 읽지 않는다
    let literal = [("GIT_LITERAL_PATHSPECS", "1")];
    for chunk in flagged.chunks(CHUNK) {
        let paths: Vec<String> = chunk.iter().map(|file| enc(file)).collect();
        let changed = repo.run_git_env(cat(vec![g!["diff-index", "--cached", "--name-only", "-z", "HEAD", "--"], paths]), &literal).await?;
        hidden.extend(dec(&changed).split('\0').filter(|file| !file.is_empty()).map(str::to_owned));
    }
    Ok(hidden)
}

/// 시험 변경 읽기용: 표시가 걸린 경로의 진짜 인덱스 항목이 HEAD와 같아야 한다(작업 폴더 쪽은 임시 인덱스가 표시 없이 다시 읽는다). 다르면 진짜 커밋이 담을 내용을 읽지 못하므로 오류다
pub(crate) async fn assert_flagged_index_matches_head(repo: &mut Repo) -> Res<()> {
    let flagged = flagged_paths(repo).await?;
    if flagged.is_empty() {
        return Ok(());
    }
    let changed = flagged_index_changed(repo, &flagged).await?;
    if changed.is_empty() {
        return Ok(());
    }
    let shown = sort_utf16(changed.iter().cloned().collect()).into_iter().take(5).collect::<Vec<_>>().join(", ");
    fail(format!(
        "인덱스 표시(skip-worktree·assume-unchanged)가 걸린 파일에 스테이징된 변경이 있어 체크포인트가 담을 내용을 끝까지 확인하지 못합니다({shown}{}). 표시를 지운 뒤 다시 시도하세요: git update-index --no-skip-worktree --no-assume-unchanged -- <파일>",
        if changed.len() > 5 { " 등" } else { "" }
    ))
}

/// 진짜 인덱스에 `skip-worktree`·`assume-unchanged` 표시가 걸린 경로의 변경이 있으면 던진다(옛 `#assertNoHiddenIndexChanges`, 이슈 #1444, ADR-236). 막는 검사다(거부 목록): 확인하지 못하면 통과가 아니다.
/// 표시가 걸린 경로는 `git status`·`git add -A`가 작업 폴더를 읽지 않아, 표시를 건 뒤 고치거나 지운 파일을 바뀐 파일 목록과 체크포인트가 함께 놓친다.
/// 표시가 걸린 경로마다 (a) 진짜 인덱스 항목이 HEAD와 같아야 하고(`diff-index --cached`), (b) 작업 폴더가 HEAD와 같아야 한다(HEAD에서 새로 만든 임시 인덱스에 `add -A` 해 `diff --cached`).
/// 진짜 인덱스·작업 트리는 건드리지 않는다. 새 객체는 임시 폴더에만 쓴다(`GIT_OBJECT_DIRECTORY`). sparse-checkout의 예외는 두지 않는다
pub(crate) async fn assert_no_hidden_index_changes(repo: &mut Repo) -> Res<()> {
    let flagged = flagged_paths(repo).await?;
    if flagged.is_empty() {
        return Ok(());
    }
    let mut hidden = flagged_index_changed(repo, &flagged).await?;
    let mut present: Vec<String> = Vec::new();
    for file in &flagged {
        // `lstat`이 없다는 답(ENOENT·ENOTDIR)만 "없음"이다. 그 밖의 오류는 읽지 못한 것이므로 있는 것으로 두어 아래 비교가 던지게 한다
        let exists = match tokio::fs::symlink_metadata(node_path::join(&[&repo.root, file])).await {
            Ok(_) => true,
            Err(error) => !is_missing_error(&error),
        };
        if exists {
            present.push(file.clone());
        } else {
            hidden.insert(file.clone());
        }
    }
    if !present.is_empty() {
        let scratch = Scratch::make(repo.env.temp_dir()).map_err(|error| Fail::Io(format!("{error}")))?;
        let objects = scratch.path.join("objects");
        std::fs::create_dir(&objects).map_err(|error| Fail::Io(format!("{error}")))?;
        let real_objects = node_path::resolve(&repo.root, &[js::trim(&dec(&repo.git(g!["rev-parse", "--git-path", "objects"]).await?))]);
        let (index, objects) = (scratch.path.join("index").to_string_lossy().into_owned(), objects.to_string_lossy().into_owned());
        let env = [("GIT_INDEX_FILE", index.as_str()), ("GIT_LITERAL_PATHSPECS", "1"), ("GIT_OBJECT_DIRECTORY", objects.as_str()), ("GIT_ALTERNATE_OBJECT_DIRECTORIES", real_objects.as_str())];
        repo.assert_safe_local_git().await?;
        repo.run_git_env(g!["read-tree", "HEAD"], &env).await?;
        for chunk in present.chunks(CHUNK) {
            let paths: Vec<String> = chunk.iter().map(|file| enc(file)).collect();
            repo.run_git_env(cat(vec![g!["add", "-A", "--"], paths.clone()]), &env).await?;
            let changed = repo.run_git_env(cat(vec![g!["diff", "--cached", "--name-only", "-z", "HEAD", "--"], paths]), &env).await?;
            hidden.extend(dec(&changed).split('\0').filter(|file| !file.is_empty()).map(str::to_owned));
        }
        drop(scratch);
    }
    if hidden.is_empty() {
        return Ok(());
    }
    let shown = sort_utf16(hidden.iter().cloned().collect()).into_iter().take(5).collect::<Vec<_>>().join(", ");
    fail(format!(
        "인덱스 표시(skip-worktree·assume-unchanged)가 걸린 파일이 HEAD와 달라 변경을 끝까지 확인하지 못합니다({shown}{}). sparse-checkout으로 작업 폴더에서 뺀 파일도 같습니다. 표시를 지운 뒤 다시 시도하세요: git update-index --no-skip-worktree --no-assume-unchanged -- <파일>",
        if hidden.len() > 5 { " 등" } else { "" }
    ))
}

pub(crate) fn is_missing_error(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(error.raw_os_error(), Some(code) if code == libc::ENOENT || code == libc::ENOTDIR)
    }
    #[cfg(not(unix))]
    {
        error.kind() == std::io::ErrorKind::NotFound
    }
}

/// 임시 폴더. 만들 때 이미 있으면 다른 이름으로 다시 하고(`create_dir`), 놓으면(오류·취소·패닉 포함) 지운다
pub(crate) struct Scratch {
    pub(crate) path: PathBuf,
}

impl Scratch {
    fn make(base: &Path) -> std::io::Result<Self> {
        Self::make_with(base, SCRATCH_PREFIX)
    }

    /// `base`(프로세스의 임시 폴더) 아래에 이름 머리를 정해 만든다(`pending_test_changes`는 Node와 같은 `b-studio-test-diff-`를 쓴다)
    pub(crate) fn make_with(base: &Path, prefix: &str) -> std::io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        for _ in 0..100 {
            let path = base.join(format!("{prefix}{}-{nanos:x}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "임시 폴더 이름이 계속 겹칩니다"))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // 지우지 못해도 확인의 결과는 바뀌지 않는다. 임시 폴더 안의 것은 이 확인이 만든 객체와 인덱스뿐이다
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 지문_줄이_파일_수와_다르면_어느_것도_믿지_않는다() {
        let (a, b) = ("a.txt".to_owned(), "b.txt".to_owned());
        let chunk = [&a, &b];
        assert_eq!(pair_blob_ids(&chunk, "1111\n2222\n").unwrap(), vec![("a.txt".to_owned(), "blob:1111".to_owned()), ("b.txt".to_owned(), "blob:2222".to_owned())]);
        for output in ["", "1111\n", "1111\n2222\n3333\n"] {
            assert!(matches!(pair_blob_ids(&chunk, output), Err(Fail::Checkpoint(_))), "{output:?}");
        }
    }

    #[test]
    fn 파일_이름이_utf8이_아니면_지문은_오류다() {
        assert!(content_print("/nonexistent", "bad\u{FFFD}.txt").is_err());
        assert_eq!(content_print("/nonexistent", "plain.txt").unwrap(), "deleted");
    }

    #[test]
    fn 읽는_동안_바뀐_파일은_deleted가_아니라_오류다() {
        let hashed = |complete| FileHash::Hash { hex: "ab".to_owned(), complete };
        assert_eq!(print_of_hash("a", hashed(true)).unwrap(), "ab");
        assert!(print_of_hash("a", hashed(false)).is_err());
        assert_eq!(print_of_hash("a", FileHash::Missing).unwrap(), "deleted");
        assert_eq!(print_of_hash("a", FileHash::Irregular("x".to_owned())).unwrap(), "deleted");
    }

    #[test]
    fn 추적과_생성_파일의_합은_중복이_없고_정렬돼_있다() {
        let list = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(merge_sorted(list(&["b", "a"]), list(&["a", "c"])), list(&["a", "b", "c"]));
    }
}
