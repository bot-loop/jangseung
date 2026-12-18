//! 지금 변경(`jangseung_io::live_changes`, #1938, ADR-367) 시험.
//! - 벡터 차등: 진짜 TS(`CheckpointStore.pendingChanges`·`pendingPatch`·`list`와 `sessions.ts`의 `liveChanges`·`newFilePatch`·`countPatchLines`)가 같은 저장소 상태에서 낸 JSON 글자(키 순서까지)
//!   (`vectors/live-changes-vectors.json`, 생성기 `vectors/gen-live-changes-vectors.ts`)와 Rust의 글자를 견준다. 상태는 벡터의 `steps`를 같은 순서로 돌려 만든다.
//! - Node와 일부러 다른 것(위험한 저장소 설정, 패턴 모양 이름, 링크를 따라가지 않는 새 파일 읽기)과 가림·상한 순서는 이 파일의 시험이 따로 고정한다.
//! 임시 폴더만 쓴다. HOME·git 전역 설정은 임시 폴더로 바꾼다(`common::workdir_shape::world_home`). 원격·docker·실제 CLI·3000번 포트를 쓰지 않는다.
mod common;

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;

use base64::Engine;
use common::workdir_shape::{git, world_home};
use jangseung_io::checkpoint_clone::{init_checkpoint, Author};
use jangseung_io::checkpoint_remote::Repo;
use jangseung_io::live_changes::{live_changes, to_json, LiveChanges};
use jangseung_server::engine::agents_pending::is_denied_path;
use serde_json::Value;
use sha2::{Digest, Sha256};

const VECTORS: &str = include_str!("vectors/live-changes-vectors.json");

fn is_root() -> bool {
    // SAFETY: geteuid는 인자도 부작용도 없다
    unsafe { libc::geteuid() == 0 }
}

fn repo_at(root: &Path) -> Repo {
    let author = Author::default_author();
    Repo {
        root: root.to_str().unwrap().to_owned(),
        git_bin: "git".to_owned(),
        git_dir: None,
        start: None,
        subdir: None,
        hook: None,
        author_email: Some(jangseung_guard::checkpoint_git::encode_reserved(&author.email)),
        author_name: Some(jangseung_guard::checkpoint_git::encode_reserved(&author.name)),
        has_excluded_files: false,
    }
}

fn remove_any(path: &Path) {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path).unwrap(),
        Ok(_) => std::fs::remove_file(path).unwrap(),
        Err(_) => {}
    }
}

async fn apply(root: &Path, step: &Value) {
    let at = |key: &str| root.join(step[key].as_str().unwrap());
    match step["op"].as_str().unwrap() {
        "write" => {
            let path = at("path");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            remove_any(&path);
            let bytes = match step.get("base64").and_then(Value::as_str) {
                Some(text) => base64::engine::general_purpose::STANDARD.decode(text).unwrap(),
                None => step.get("content").and_then(Value::as_str).unwrap_or("").as_bytes().to_vec(),
            };
            std::fs::write(&path, bytes).unwrap();
            if let Some(mode) = step.get("mode").and_then(Value::as_str) {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(u32::from_str_radix(mode, 8).unwrap())).unwrap();
            }
        }
        "fill" => {
            let path = at("path");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            remove_any(&path);
            let text = format!(
                "{}{}{}",
                step.get("head").and_then(Value::as_str).unwrap_or(""),
                step["unit"].as_str().unwrap().repeat(step["times"].as_u64().unwrap() as usize),
                step.get("tail").and_then(Value::as_str).unwrap_or("")
            );
            std::fs::write(&path, text).unwrap();
        }
        "mkdir" => std::fs::create_dir_all(at("path")).unwrap(),
        "link" => {
            let path = at("path");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(step["target"].as_str().unwrap(), path).unwrap();
        }
        "rm" => remove_any(&at("path")),
        "rename" => std::fs::rename(at("from"), at("to")).unwrap(),
        "chmod" => std::fs::set_permissions(at("path"), std::fs::Permissions::from_mode(u32::from_str_radix(step["mode"].as_str().unwrap(), 8).unwrap())).unwrap(),
        "git" => {
            let args: Vec<&str> = step["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
            git(root, &args).unwrap_or_else(|error| panic!("git {args:?} 실패: {error}"));
        }
        "init" => {
            init_checkpoint("git", root.to_str().unwrap(), None, &Author::default_author(), false, "세션 시작", None).await.unwrap();
        }
        other => panic!("모르는 단계 {other}"),
    }
}

fn identity(text: &str) -> Option<String> {
    Some(text.to_owned())
}

async fn read(repo: &mut Repo, project: &Path) -> Result<LiveChanges, jangseung_io::checkpoint_remote::Fail> {
    live_changes(repo, project.to_str().unwrap(), is_denied_path, identity).await
}

/// 마지막에 오는 `"head":"<짧은 sha>"`를 자리표시자로 바꾼다. 바꾸기 전에 그 값이 저장소의 `git rev-parse --short HEAD`와 같은지 본다
fn mask_head(root: &Path, json: &str) -> (String, bool) {
    let Some(at) = json.rfind(",\"head\":\"") else { return (json.to_owned(), false) };
    let head = json[at + 9..].strip_suffix("\"}").unwrap_or_else(|| panic!("head가 끝에 오지 않았다: {json}"));
    assert_eq!(head, git(root, &["rev-parse", "--short", "HEAD"]).unwrap().trim(), "head가 마지막 체크포인트의 짧은 sha가 아니다");
    (format!("{}{}", &json[..at], ",\"head\":\"<HEAD>\"}"), true)
}

fn sha256(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[tokio::test]
async fn 벡터_진짜_ts와_같은_글자를_키_순서까지_낸다() {
    world_home();
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    assert!(cases.len() >= 14, "벡터 사례가 줄었다: {}", cases.len());
    let mut failures: Vec<String> = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        if name.starts_with("unreadable") && is_root() {
            // root는 권한 비트와 상관없이 읽는다. 벡터는 권한 없는 사용자로 만들었다
            continue;
        }
        let dir = tempfile::Builder::new().prefix("lcdiff-").tempdir().unwrap();
        let root = dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        for step in case["steps"].as_array().unwrap() {
            apply(&root, step).await;
        }
        let project = root.join(case["subdir"].as_str().unwrap());
        let mut repo = repo_at(&root);
        let expected = &case["expected"];
        let actual = read(&mut repo, &project).await;
        // Node와 일부러 다른 것: 위험한 저장소 설정은 Rust가 먼저 본다(모듈 머리말 ③)
        if name == "dangerous-config" {
            match &actual {
                Err(error) if format!("{error:?}").contains("Git 설정") => {}
                other => failures.push(format!("[{name}] 위험한 설정은 오류여야 한다: {other:?}")),
            }
            continue;
        }
        match (expected["ok"].as_bool().unwrap(), actual) {
            (true, Ok(changes)) => {
                let (json, has_head) = mask_head(&root, &to_json(&changes));
                if has_head != expected["head"].as_bool().unwrap() {
                    failures.push(format!("[{name}] head 유무가 다르다(Rust {has_head})"));
                }
                if json.encode_utf16().count() as u64 != expected["length"].as_u64().unwrap() || sha256(&json) != expected["sha256"].as_str().unwrap() {
                    let node = expected.get("json").and_then(Value::as_str).map_or_else(|| format!("(글자 없음, 요약 {})", expected["outline"]), str::to_owned);
                    failures.push(format!("[{name}] 글자가 다르다\n  Node: {node}\n  Rust: {}", if json.len() < 4000 { json.clone() } else { format!("(길이 {})", json.len()) }));
                } else if let Some(node) = expected.get("json").and_then(Value::as_str) {
                    assert_eq!(json, node, "[{name}]");
                }
            }
            (false, Err(_)) => {}
            (want, got) => failures.push(format!("[{name}] 성공 여부가 다르다: Node ok={want}, Rust {got:?}")),
        }
        // 읽을 수 없는 파일이 임시 폴더 정리를 막지 않게
        let _ = std::process::Command::new("chmod").args(["-R", "u+rwX"]).arg(&root).status();
    }
    assert!(failures.is_empty(), "{}개 어긋남:\n{}", failures.len(), failures.join("\n"));
}

// ── Node와 일부러 다른 것, Node에 없는 시험 ───────────────────────────────

async fn plain_repo(name: &str) -> (tempfile::TempDir, std::path::PathBuf, Repo) {
    world_home();
    let dir = tempfile::Builder::new().prefix(name).tempdir().unwrap();
    let root = dir.path().join("p");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]).unwrap();
    git(&root, &["config", "core.ignorecase", "false"]).unwrap();
    git(&root, &["config", "core.precomposeunicode", "false"]).unwrap();
    std::fs::write(root.join("README.md"), "# demo\n").unwrap();
    init_checkpoint("git", root.to_str().unwrap(), None, &Author::default_author(), false, "세션 시작", None).await.unwrap();
    let repo = repo_at(&root);
    (dir, root, repo)
}

fn files_of(changes: &LiveChanges) -> Vec<&str> {
    changes.files.iter().map(|file| file.file.as_str()).collect()
}

#[tokio::test]
async fn 새_파일은_링크를_따라가지_않고_프로젝트_밖을_읽지_않는다() {
    let (dir, root, mut repo) = plain_repo("lclink-").await;
    std::fs::write(dir.path().join("outside.txt"), "OUTSIDE-SECRET\n").unwrap();
    symlink("../outside.txt", root.join("link-out")).unwrap();
    symlink("README.md", root.join("link-in")).unwrap();
    std::fs::create_dir_all(root.join("real")).unwrap();
    std::fs::write(root.join("real/inner.txt"), "inner\n").unwrap();
    let json = to_json(&read(&mut repo, &root).await.unwrap());
    assert!(!json.contains("OUTSIDE-SECRET"), "링크 너머(프로젝트 밖)를 읽었다: {json}");
    assert!(json.contains(r#"{"file":"link-in","change":"added","unsupported":true,"added":0,"removed":0}"#), "{json}");
    assert!(json.contains(r#"{"file":"link-out","change":"added","unsupported":true,"added":0,"removed":0}"#), "{json}");
    assert!(json.contains("+inner"), "{json}");
    // 읽는 사이 파일이 링크로 바뀌는 틈(Node는 lstat 뒤 open): 열 때부터 링크를 따라가지 않으므로 같은 경로가 링크가 되면 내용을 내지 않는다
    std::fs::write(root.join("race.txt"), "RACE-SECRET\n").unwrap();
    let before = read(&mut repo, &root).await.unwrap();
    assert!(to_json(&before).contains("RACE-SECRET"));
    std::fs::remove_file(root.join("race.txt")).unwrap();
    symlink("../outside.txt", root.join("race.txt")).unwrap();
    let after = to_json(&read(&mut repo, &root).await.unwrap());
    assert!(!after.contains("RACE-SECRET") && !after.contains("OUTSIDE-SECRET"), "{after}");
}

#[tokio::test]
async fn 새_파일은_상한까지만_읽는다_아주_큰_파일도_바로_끝난다() {
    let (_dir, root, mut repo) = plain_repo("lcsparse-").await;
    // 256MiB짜리 성긴 파일: 앞부분만 읽으면 바로 끝나고, 통째로 읽으면 메모리를 쓴다
    let file = std::fs::File::create(root.join("huge.txt")).unwrap();
    std::io::Write::write_all(&mut &file, "한 줄\n".repeat(30_000).as_bytes()).unwrap();
    file.set_len(256 << 20).unwrap();
    drop(file);
    let started = std::time::Instant::now();
    let changes = read(&mut repo, &root).await.unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    let json = to_json(&changes);
    assert!(json.contains(r#""truncated":true"#), "{}", &json[..200.min(json.len())]);
    assert!(json.len() < 400_000, "{}", json.len());
}

#[tokio::test]
async fn 가림은_자르기_전에_하고_가리지_못하면_내용을_내지_않는다() {
    let (_dir, root, mut repo) = plain_repo("lcredact-").await;
    // 패치 글자 수 상한(200000) 근처에서 시크릿이 걸쳐도 앞부분이 남지 않는다: 시크릿이 상한 앞뒤로 걸치도록 길이를 바꿔 가며 모든 어긋남을 본다
    let secret = "SECRETVALUE";
    let redact = |text: &str| Some(text.replace(secret, "[가림]"));
    let build = |pad: usize| {
        let mut lines = String::new();
        for _ in 0..1990 {
            lines.push_str(&format!("{}\n", "p".repeat(98)));
        }
        format!("# demo\n{lines}{}{secret}{}\n", "q".repeat(pad), "z".repeat(500))
    };
    // 시크릿이 패치의 어디에 놓이는지 한 번 재 둔다(가림 없이 읽는다). 앞은 모두 ASCII라 바이트 위치가 글자 위치다
    std::fs::write(root.join("README.md"), build(0)).unwrap();
    let probe = read(&mut repo, &root).await.unwrap();
    let jangseung_io::live_changes::Shown::Patch { patch, .. } = &probe.files[0].shown else { panic!("{:?}", probe.files[0]) };
    let at = patch.find(secret).expect("시크릿이 패치에 없다");
    assert!((150_000..199_990).contains(&at), "시험 틀이 어긋났다: {at}");
    for shift in 0..=secret.len() + 1 {
        // 시크릿이 상한(200000)의 5글자 앞에서 시작하는 경우부터 한 글자씩 밀어 가며 상한 앞뒤의 모든 걸침을 본다
        std::fs::write(root.join("README.md"), build(200_000 - 5 + shift - at)).unwrap();
        let changes = live_changes(&mut repo, root.to_str().unwrap(), is_denied_path, redact).await.unwrap();
        let json = to_json(&changes);
        assert!(!json.contains("SECR") && !json.contains("ECRETVALUE") && !json.contains("RETVALUE"), "shift {shift}: 시크릿의 앞부분이 남았다");
        // 가린 뒤에 자르므로 잘려도 가린 글자(또는 그 일부)만 남는다
        assert!(json.contains("[... 길어서") || json.contains("길어서"), "shift {shift}: 상한에 닿지 않아 시험이 아무것도 보지 못했다");
    }
    // 가리지 못하면(None) 새 파일이든 바뀐 파일이든 오류다
    assert!(live_changes(&mut repo, root.to_str().unwrap(), is_denied_path, |_| None).await.is_err());
    std::fs::write(root.join("README.md"), "# demo\n").unwrap();
    std::fs::write(root.join("fresh.txt"), "x\n").unwrap();
    assert!(live_changes(&mut repo, root.to_str().unwrap(), is_denied_path, |_| None).await.is_err(), "새 파일의 가림 실패를 건너뛰었다");
}

#[tokio::test]
async fn 거부_목록은_내용을_읽기_전에_뺀다() {
    let (_dir, root, mut repo) = plain_repo("lcdeny-").await;
    std::fs::write(root.join(".env"), "KEY=VALUE\n").unwrap();
    std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
    std::fs::write(root.join("node_modules/x/i.js"), "m\n").unwrap();
    std::fs::write(root.join("shown.txt"), "s\n").unwrap();
    let changes = read(&mut repo, &root).await.unwrap();
    assert_eq!(files_of(&changes), ["shown.txt"]);
    // 거부 판정을 모두 거절로 바꾸면 목록이 비고, 모두 통과로 바꾸면 보인다(판정이 읽기 앞에서 쓰인다)
    let none = live_changes(&mut repo, root.to_str().unwrap(), |_| true, identity).await.unwrap();
    assert!(none.files.is_empty());
    let all = live_changes(&mut repo, root.to_str().unwrap(), |_| false, identity).await.unwrap();
    assert!(files_of(&all).contains(&".env"));
}

#[tokio::test]
async fn 패턴_모양_이름은_그_파일의_diff만_읽는다() {
    let (_dir, root, mut repo) = plain_repo("lcglob-").await;
    std::fs::write(root.join("a*b.txt"), "star\n").unwrap();
    std::fs::write(root.join("axb.txt"), "x\n").unwrap();
    std::fs::write(root.join("[a].txt"), "bracket\n").unwrap();
    std::fs::write(root.join("a.txt"), "plain\n").unwrap();
    git(&root, &["add", "-A"]).unwrap();
    git(&root, &["-c", "user.name=x", "-c", "user.email=x@example.invalid", "commit", "-q", "-m", "files"]).unwrap();
    for name in ["a*b.txt", "axb.txt", "[a].txt", "a.txt"] {
        std::fs::write(root.join(name), format!("changed {name}\n")).unwrap();
    }
    let changes = read(&mut repo, &root).await.unwrap();
    for file in &changes.files {
        let jangseung_io::live_changes::Shown::Patch { patch, .. } = &file.shown else { panic!("{file:?}") };
        let others: Vec<&str> = ["a*b.txt", "axb.txt", "[a].txt", "a.txt"].into_iter().filter(|name| *name != file.file).collect();
        for other in others {
            assert!(!patch.contains(&format!("changed {other}")), "{}의 diff에 {other}의 변경이 섞였다:\n{patch}", file.file);
        }
        assert!(patch.contains(&format!("changed {}", file.file)), "{}", file.file);
    }
    assert_eq!(changes.files.len(), 4);
}

#[tokio::test]
async fn 읽지_못하면_빈_목록이_아니라_오류다() {
    let (_dir, root, mut repo) = plain_repo("lcfail-").await;
    std::fs::write(root.join("a.txt"), "a\n").unwrap();
    // 위험한 저장소 설정
    git(&root, &["config", "filter.evil.clean", "sh -c \"exit 0\""]).unwrap();
    assert!(read(&mut repo, &root).await.is_err());
    git(&root, &["config", "--unset", "filter.evil.clean"]).unwrap();
    assert!(read(&mut repo, &root).await.is_ok());
    // 중첩 저장소
    std::fs::create_dir_all(root.join("inner/.git")).unwrap();
    std::fs::write(root.join("inner/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
    assert!(read(&mut repo, &root).await.is_err());
    // 저장소가 아닌 폴더
    let none = tempfile::Builder::new().prefix("lcnone-").tempdir().unwrap();
    let mut broken = repo_at(none.path());
    assert!(read(&mut broken, none.path()).await.is_err());
}

#[tokio::test]
async fn 읽을_수_없는_새_파일은_내용_없이_알린다() {
    if is_root() {
        return;
    }
    let (_dir, root, mut repo) = plain_repo("lcperm-").await;
    std::fs::write(root.join("secret.txt"), "TOP-SECRET\n").unwrap();
    std::fs::set_permissions(root.join("secret.txt"), std::fs::Permissions::from_mode(0)).unwrap();
    let json = to_json(&read(&mut repo, &root).await.unwrap());
    assert!(json.contains(r#"{"file":"secret.txt","change":"added","unsupported":true,"added":0,"removed":0}"#), "{json}");
    std::fs::set_permissions(root.join("secret.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
}
