//! 작업 복사본 준비(`engine::workdir`, ADR-259, #1530) 시험.
//! - 벡터 차등: 진짜 TS(`CheckpointStore`·`overlayGeneratedFiles`·`fs.cp`)가 같은 원본에서 만든 디스크 모양(`vectors/workdir-vectors.json`, 생성기 `vectors/gen-workdir-vectors.ts`)과 Rust의 모양을 견준다.
//! - 성공·실패 갈래마다의 되돌리기, 세션 폴더 배타 생성, 부모가 링크, 되돌리기 대상이 링크로 바뀜, 내 폴더 방식에서 사용자 폴더 그대로, git이 없거나 실패.
//! - 사용자의 저장소(신뢰할 수 없는 설정)가 호스트에서 프로그램을 실행시키지 못한다(보안 검토 지적).
//! 임시 폴더만 쓴다. HOME·git 전역 설정은 임시 폴더로 바꾼다(`common::workdir_shape::world_home`). 원격·docker·실제 CLI를 쓰지 않는다.
mod common;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use jangseung_server::engine::workdir::{claim_local_folder, ensure_id_free, git_author, new_session_id, prepare_workdir, remove_workdir, session_dir, Prepared, WorkdirFailure, WorkdirKind, WorkdirRequest, Workspace};
use jangseung_server::engine::Engine;
use jangseung_session::registry::Registry;
use common::workdir_shape::{build_source, git, git_facts, walk, world_home, Normalizer};
use serde_json::{json, Value};

const VECTORS: &str = include_str!("vectors/workdir-vectors.json");
const PROJECT: &str = "demo";
const ID: &str = "abc12345";

fn real(path: &Path) -> String {
    std::fs::canonicalize(path).unwrap().to_str().unwrap().to_owned()
}

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

async fn run(root: &Path, source: &Path, local: bool, allow_subfolder: bool, git_bin: &str, registry: &Registry) -> Result<Prepared, WorkdirFailure> {
    let claim = if local { Some(claim_local_folder(registry, s(source)).map_err(|f| f)?) } else { None };
    let request = WorkdirRequest {
        sessions_root: s(root),
        project_id: PROJECT,
        session_id: ID,
        source_root: s(source),
        workspace: match &claim {
            Some(claim) => Workspace::Local(claim),
            None => Workspace::Copy,
        },
        allow_subfolder,
        git_bin,
        author: None,
    };
    prepare_workdir(request).await
}

fn shape_of(fixture: &Value, prepared: &Prepared, project: &Path, norm: &Normalizer) -> Value {
    let kind = match prepared.kind {
        WorkdirKind::Cloned => "cloned",
        WorkdirKind::Copied => "copied",
        WorkdirKind::Local => "local",
    };
    let mut files: Vec<String> = prepared.first_checkpoint["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_owned()).collect();
    files.sort();
    let mut shape = json!({ "kind": kind, "firstMessage": prepared.first_checkpoint["message"], "firstFiles": files, "dirty": prepared.source_dirty_files });
    if fixture["workspace"] == "local" {
        let state = Path::new(prepared.state_dir.as_deref().unwrap());
        shape["user"] = json!(walk(project, &[".git"]).iter().map(|l| norm.apply(l)).collect::<Vec<_>>());
        shape["userGit"] = json!(project.join(".git").symlink_metadata().is_ok());
        shape["state"] = json!(walk(state, &[".git"]).iter().map(|l| norm.apply(l)).collect::<Vec<_>>());
        shape["facts"] = git_facts(project, Some(&state.join(".git")), norm);
    } else {
        let work = Path::new(&prepared.work_dir);
        shape["tree"] = json!(walk(work, &[".git"]).iter().map(|l| norm.apply(l)).collect::<Vec<_>>());
        shape["facts"] = git_facts(work, None, norm);
    }
    shape
}

/// 키를 정렬한 글자(키 순서에는 뜻이 없다)
fn canon(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            format!("{{{}}}", keys.iter().map(|k| format!("{k:?}:{}", canon(&map[*k]))).collect::<Vec<_>>().join(","))
        }
        Value::Array(items) => format!("[{}]", items.iter().map(canon).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

fn first_diff(want: &Value, have: &Value, at: &str, out: &mut Vec<String>) {
    match (want, have) {
        (Value::Object(a), Value::Object(b)) => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                first_diff(a.get(key).unwrap_or(&Value::Null), b.get(key).unwrap_or(&Value::Null), &format!("{at}.{key}"), out);
            }
        }
        _ if canon(want) != canon(have) => out.push(format!("{at}\n  Node: {}\n  Rust: {}", canon(want), canon(have))),
        _ => {}
    }
}

#[tokio::test]
async fn 진짜_ts와_같은_디스크_모양을_만든다() {
    world_home();
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    assert_eq!(file["projectId"], PROJECT);
    assert_eq!(file["sessionId"], ID);
    let (mut ok_cases, mut err_cases) = (0, 0);
    let mut failures: Vec<String> = Vec::new();
    for case in file["cases"].as_array().unwrap() {
        let fixture = &case["fixture"];
        let name = fixture["name"].as_str().unwrap();
        let case_dir = tempfile::Builder::new().prefix("wdcase-").tempdir().unwrap();
        let root = case_dir.path().join("sessions");
        let (source_root, project) = build_source(fixture, &case_dir.path().join("srcs"));
        let home = root.join(format!("{PROJECT}-{ID}"));
        let local = fixture["workspace"] == "local";
        let user_before = walk(&project, &[]);
        let registry = Registry::new();
        let result = run(&root, &project, local, fixture.get("allowSubfolder").and_then(Value::as_bool).unwrap_or(false), "git", &registry).await;
        let names = |extra_home: bool| -> Normalizer {
            let mut src = vec![real(&source_root), s(&source_root).to_owned(), real(&project), s(&project).to_owned()];
            src.dedup();
            let mut homes = vec![s(&home).to_owned()];
            let mut roots = vec![s(&root).to_owned(), s(case_dir.path()).to_owned()];
            if extra_home && home.exists() {
                homes.push(real(&home));
                roots.push(real(&root));
            }
            dedup(&mut homes);
            dedup(&mut roots);
            dedup(&mut src);
            Normalizer::new(&src, &homes, &roots)
        };
        match (&case["expected"]["ok"], result) {
            (Value::Bool(true), Ok(prepared)) => {
                ok_cases += 1;
                let have = shape_of(fixture, &prepared, &project, &names(true));
                let mut diffs = Vec::new();
                first_diff(&case["expected"]["shape"], &have, "", &mut diffs);
                for diff in diffs {
                    failures.push(format!("[{name}] 모양이 다릅니다 {diff}"));
                }
                if local && walk(&project, &[]) != user_before {
                    failures.push(format!("[{name}] 내 폴더가 바뀌었습니다"));
                }
            }
            (Value::Bool(false), Err(WorkdirFailure::Failed { message, undo_errors, .. })) => {
                err_cases += 1;
                let want = case["expected"]["message"].as_str().unwrap();
                let have = names(false).apply(&message);
                if want != have {
                    failures.push(format!("[{name}] 오류 글이 다릅니다\n  Node: {want}\n  Rust: {have}"));
                }
                if !undo_errors.is_empty() {
                    failures.push(format!("[{name}] 치우다 실패했습니다: {undo_errors:?}"));
                }
                if home.exists() {
                    failures.push(format!("[{name}] 실패했는데 세션 폴더가 남았습니다"));
                }
                if walk(&project, &[]) != user_before {
                    failures.push(format!("[{name}] 실패했는데 원본이 바뀌었습니다"));
                }
            }
            (want, got) => failures.push(format!("[{name}] 결과 갈래가 다릅니다: Node ok={want}, Rust={got:?}")),
        }
    }
    assert!(ok_cases >= 14 && err_cases >= 2, "사례가 빠졌습니다: 성공 {ok_cases}, 실패 {err_cases}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn dedup(items: &mut Vec<String>) {
    let mut seen = Vec::new();
    items.retain(|item| {
        let new = !seen.contains(item);
        seen.push(item.clone());
        new
    });
}

fn plain_project(base: &Path) -> PathBuf {
    let project = base.join("srcs").join("plain");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("README.md"), "# demo\n").unwrap();
    std::fs::write(project.join("src/a.txt"), "a\n").unwrap();
    project
}

fn script(dir: &Path, name: &str, body: &str) -> String {
    let path = dir.join(name);
    common::write_executable(&path, &format!("#!/bin/sh\n{body}\n"));
    s(&path).to_owned()
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).map(|it| it.map(|e| e.unwrap().file_name().to_str().unwrap().to_owned()).collect()).unwrap_or_default();
    names.sort();
    names
}

#[tokio::test]
async fn git이_실패하면_세션_폴더를_치우고_원본은_그대로다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = plain_project(dir.path());
    let root = dir.path().join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("keep.txt"), "k").unwrap();
    let bin = script(dir.path(), "fake-git", "echo boom >&2\nexit 1");
    let before = walk(&project, &[]);
    let registry = Registry::new();
    let err = run(&root, &project, false, false, &bin, &registry).await.unwrap_err();
    let WorkdirFailure::Failed { status, message, undo_errors } = err else { panic!("오류여야 한다") };
    // 체크포인트 저장소의 실패(`CheckpointError`)는 Node의 `errorResponse`가 400으로 답한다(ADR-263: 기준 사진이 드러냈다)
    assert_eq!(status, 400);
    assert!(message.starts_with("git "), "{message}");
    assert!(undo_errors.is_empty());
    assert_eq!(names_in(&root), vec!["keep.txt"], "세션 폴더가 남지 않고 저장소의 다른 것은 그대로");
    assert_eq!(walk(&project, &[]), before);
    // 내 폴더 방식도 같다
    let err = run(&root, &project, true, false, &bin, &registry).await.unwrap_err();
    assert!(matches!(err, WorkdirFailure::Failed { .. }));
    assert_eq!(names_in(&root), vec!["keep.txt"]);
    assert_eq!(walk(&project, &[]), before, "사용자의 폴더가 그대로다");
    assert!(project.is_dir());
    assert_eq!(registry.claimed(), 0, "점유는 놓았다");
}

#[tokio::test]
async fn git이_없으면_오류이고_아무것도_남지_않는다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = plain_project(dir.path());
    let root = dir.path().join("sessions");
    let registry = Registry::new();
    let err = run(&root, &project, false, false, "/nonexistent/git-xyz", &registry).await.unwrap_err();
    // git을 실행하지 못한 것도 체크포인트 저장소의 실패(`CheckpointError`, 400)다
    assert!(matches!(err, WorkdirFailure::Failed { status: 400, .. }), "{err:?}");
    assert!(names_in(&root).is_empty());
}

#[tokio::test]
async fn 세션_폴더_자리가_이미_있으면_만들지_않고_건드리지_않는다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = plain_project(dir.path());
    let root = dir.path().join("sessions");
    let home = root.join(format!("{PROJECT}-{ID}"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("other-session.json"), "{}").unwrap();
    let registry = Registry::new();
    let err = run(&root, &project, false, false, "git", &registry).await.unwrap_err();
    let WorkdirFailure::Failed { status, message, .. } = err else { panic!() };
    assert_eq!(status, 500);
    assert!(message.contains("이미 있어"), "{message}");
    assert_eq!(names_in(&home), vec!["other-session.json"], "다른 세션의 폴더는 그대로");
    assert_eq!(std::fs::read_to_string(home.join("other-session.json")).unwrap(), "{}");
}

#[tokio::test]
async fn 세션_저장소가_링크여도_링크_너머에_만들고_치울_때도_그_폴더만_지운다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = plain_project(dir.path());
    let target = dir.path().join("real-sessions");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("sentinel"), "s").unwrap();
    let root = dir.path().join("sessions-link");
    symlink(&target, &root).unwrap();
    let registry = Registry::new();
    let prepared = run(&root, &project, false, false, "git", &registry).await.unwrap();
    assert!(target.join(format!("{PROJECT}-{ID}")).join("README.md").is_file());
    let undo = remove_workdir(s(&root), PROJECT, ID, None).await;
    assert!(undo.is_empty(), "{undo:?}");
    assert_eq!(names_in(&target), vec!["sentinel"]);
    assert!(root.symlink_metadata().unwrap().file_type().is_symlink(), "저장소 링크는 그대로");
    assert!(!Path::new(&prepared.session_dir).exists());
    // 실패해도 같다
    let bin = script(dir.path(), "fake-git", "exit 1");
    run(&root, &project, false, false, &bin, &registry).await.unwrap_err();
    assert_eq!(names_in(&target), vec!["sentinel"]);
}

#[tokio::test]
async fn 되돌릴_자리가_링크로_바뀌어도_링크_너머는_그대로고_링크만_지운다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = plain_project(dir.path());
    let root = dir.path().join("sessions");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(outside.join("inner")).unwrap();
    std::fs::write(outside.join("inner/important.txt"), "keep").unwrap();
    let home = root.join(format!("{PROJECT}-{ID}"));
    // 복사가 끝난 뒤(README.md가 생긴 뒤) 첫 git 호출에서 세션 폴더를 링크로 바꾸고 실패한다
    let bin = script(dir.path(), "swap-git", &format!("if [ -e '{h}/README.md' ]; then rm -rf '{h}'; ln -s '{o}' '{h}'; fi\nexit 1", h = s(&home), o = s(&outside)));
    let registry = Registry::new();
    let err = run(&root, &project, false, false, &bin, &registry).await.unwrap_err();
    assert!(matches!(err, WorkdirFailure::Failed { .. }));
    assert!(home.symlink_metadata().is_err(), "링크 자리는 지웠다");
    assert_eq!(std::fs::read_to_string(outside.join("inner/important.txt")).unwrap(), "keep", "링크 너머는 그대로다");
    assert!(project.join("README.md").is_file());
}

#[tokio::test]
async fn 내_폴더_방식은_사용자_폴더를_지우지_않는다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = plain_project(dir.path());
    let root = dir.path().join("sessions");
    let registry = Registry::new();
    let before = walk(&project, &[]);
    let prepared = run(&root, &project, true, false, "git", &registry).await.unwrap();
    assert_eq!(prepared.kind, WorkdirKind::Local);
    assert_eq!(prepared.work_dir, s(&project));
    assert_eq!(prepared.state_dir.as_deref(), Some(prepared.session_dir.as_str()));
    assert_eq!(walk(&project, &[]), before, "복사도 쓰기도 하지 않았다(.git도 만들지 않았다)");
    assert!(project.join(".git").symlink_metadata().is_err());
    assert_eq!(registry.claimed(), 0);
    // 되돌리기: 세션 폴더만 지운다. 사용자 폴더가 세션 폴더 안에 있다고 잘못 알려 줘도 거부한다
    std::fs::create_dir(format!("{}/inside", prepared.session_dir)).unwrap();
    let refused = remove_workdir(s(&root), PROJECT, ID, Some(&format!("{}/inside", prepared.session_dir))).await;
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(Path::new(&prepared.session_dir).is_dir(), "거부했으니 그대로");
    let undo = remove_workdir(s(&root), PROJECT, ID, Some(s(&project))).await;
    assert!(undo.is_empty(), "{undo:?}");
    assert!(!Path::new(&prepared.session_dir).exists());
    assert_eq!(walk(&project, &[]), before);
    // 여러 번 불러도 같다
    assert!(remove_workdir(s(&root), PROJECT, ID, Some(s(&project))).await.is_empty());
}

#[tokio::test]
async fn 되돌리기는_자리를_정하는_값의_꼴을_스스로_확인한다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("sessions");
    std::fs::create_dir_all(root.join("victim-abc12345")).unwrap();
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("f"), "x").unwrap();
    for (project, id) in [("../outside", "abc12345"), ("demo", "../../outside"), ("demo", "abc1234"), ("demo", "ABC12345"), ("Demo", "abc12345"), ("", "abc12345"), ("demo/x", "abc12345"), ("victim", "abc12345\0")] {
        let errors = remove_workdir(s(&root), project, id, None).await;
        assert_eq!(errors.len(), 1, "{project:?} {id:?}: 지우지 않고 알려야 한다");
    }
    // 상대 경로 저장소도 거부
    assert_eq!(remove_workdir("sessions", "demo", "abc12345", None).await.len(), 1);
    assert!(outside.join("f").is_file());
    assert!(root.join("victim-abc12345").is_dir(), "다른 세션의 폴더는 그대로");
    assert!(session_dir(s(&root), "demo", "abc12345").is_some());
    assert!(session_dir(s(&root), "demo", "xyz").is_none());
}

#[tokio::test]
async fn 모르는_입력은_아무것도_만들지_않고_모른다고_한다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = plain_project(dir.path());
    let root = dir.path().join("sessions");
    // 상대 원본 경로
    fn request<'a>(source: &'a str, root: &'a str, id: &'a str) -> WorkdirRequest<'a> {
        WorkdirRequest { sessions_root: root, project_id: PROJECT, session_id: id, source_root: source, workspace: Workspace::Copy, allow_subfolder: false, git_bin: "git", author: None }
    }
    for failure in [
        prepare_workdir(request("relative/path", s(&root), ID)).await,
        prepare_workdir(request(s(&project), s(&root), "xyz")).await,
        prepare_workdir(request(s(&project), "sessions-relative", ID)).await,
        // 세션 저장소가 원본 폴더 안
        prepare_workdir(request(s(&project), s(&project.join("sessions")), ID)).await,
    ] {
        assert!(matches!(failure, Err(WorkdirFailure::Unknown { .. })), "{failure:?}");
    }
    assert!(!root.exists());
    assert!(!project.join("sessions").exists(), "원본 안에 아무것도 만들지 않았다");
    // 원본 폴더 자신이 링크
    let link = dir.path().join("link-to-project");
    symlink(&project, &link).unwrap();
    assert!(matches!(prepare_workdir(request(s(&link), s(&root), ID)).await, Err(WorkdirFailure::Unknown { .. })));
    // 파이프가 든 폴더는 복사하지 않는다(만든 것은 치운다)
    let fifo_project = dir.path().join("srcs/fifo");
    std::fs::create_dir_all(&fifo_project).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(fifo_project.join("pipe")).status().unwrap().success());
    let err = prepare_workdir(request(s(&fifo_project), s(&root), ID)).await.unwrap_err();
    assert!(matches!(err, WorkdirFailure::Unknown { .. }), "{err:?}");
    assert!(names_in(&root).is_empty());
}

/// 커밋에는 `place`가 `target`을 가리키는 링크로 들어 있고, 사용자의 폴더에는 그 자리에 진짜 생성 파일 `file`이 있는 저장소
fn repo_with_committed_link(base: &Path, place: &str, target: &Path, file: &str) -> PathBuf {
    let project = base.join("srcs/linked");
    std::fs::create_dir_all(project.join(place).parent().unwrap()).unwrap();
    std::fs::write(project.join("README.md"), "x\n").unwrap();
    symlink(target, project.join(place)).unwrap();
    git(&project, &["init", "-q", "-b", "main"]).unwrap();
    git(&project, &["add", "-A"]).unwrap();
    git(&project, &["commit", "-q", "-m", "first"]).unwrap();
    std::fs::remove_file(project.join(place)).unwrap();
    std::fs::create_dir_all(project.join(file).parent().unwrap()).unwrap();
    std::fs::write(project.join(file), "x\n").unwrap();
    project
}

#[tokio::test]
async fn 커밋에_든_링크를_따라_생성_파일을_쓰지_않고_node와_같은_글로_거절한다() {
    world_home();
    for (file, place, target) in [("compose.b-studio.yaml", "compose.b-studio.yaml", "planted"), ("apps/web/Dockerfile.b-studio", "apps/web", ""), ("apps/web/Dockerfile.b-studio", "apps", "")] {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let project = repo_with_committed_link(dir.path(), place, &outside.join(target), file);
        let root = dir.path().join("sessions");
        let err = run(&root, &project, false, false, "git", &Registry::new()).await.unwrap_err();
        let WorkdirFailure::Failed { status, message, undo_errors } = err else { panic!("[{place}] {err:?}") };
        assert_eq!((status, message), (400, format!("{file}을(를) 세션 폴더에 넣지 않았습니다. 커밋된 내용에서 그 자리나 상위 폴더가 링크입니다. 링크를 지우고 커밋한 뒤 다시 시작하세요")));
        assert!(undo_errors.is_empty() && names_in(&root).is_empty());
        assert!(names_in(&outside).is_empty(), "[{place}] 링크 너머에 썼습니다");
    }
}

#[tokio::test]
async fn 모노레포의_프로젝트_폴더_자체가_링크여도_저장소_밖에_쓰지_않는다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    let project = repo_with_committed_link(dir.path(), "web", &outside, "web/studio.yaml");
    let root = dir.path().join("sessions");
    let err = run(&root, &project.join("web"), false, true, "git", &Registry::new()).await.unwrap_err();
    assert!(matches!(err, WorkdirFailure::Failed { .. }), "{err:?}");
    assert!(names_in(&outside).is_empty(), "링크 너머에 썼습니다");
}

#[tokio::test]
async fn 원본에_없는_생성_파일의_자리가_끊긴_링크여도_세션을_만든다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = repo_with_committed_link(dir.path(), "compose.b-studio.yaml", &dir.path().join("none"), "studio.yaml");
    symlink(dir.path().join("none"), project.join("compose.b-studio.yaml")).unwrap();
    let root = dir.path().join("sessions");
    let prepared = run(&root, &project, false, false, "git", &Registry::new()).await.unwrap();
    assert!(Path::new(&prepared.work_dir).join("studio.yaml").is_file());
}

#[tokio::test]
async fn 같은_폴더의_내_폴더_점유는_하나뿐이고_놓으면_풀린다() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Registry::new();
    let first = claim_local_folder(&registry, s(dir.path())).unwrap();
    let Err(WorkdirFailure::Failed { status, .. }) = claim_local_folder(&registry, s(dir.path())) else { panic!("409여야 한다") };
    assert_eq!(status, 409);
    drop(first);
    assert!(claim_local_folder(&registry, s(dir.path())).is_ok());
}

#[tokio::test]
async fn 점유한_폴더와_다른_폴더로는_만들지_않는다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let a = plain_project(dir.path());
    let b = dir.path().join("srcs/other");
    std::fs::create_dir_all(&b).unwrap();
    let registry = Registry::new();
    let claim = claim_local_folder(&registry, s(&a)).unwrap();
    let root = dir.path().join("sessions");
    let request = WorkdirRequest { sessions_root: s(&root), project_id: PROJECT, session_id: ID, source_root: s(&b), workspace: Workspace::Local(&claim), allow_subfolder: false, git_bin: "git", author: None };
    assert!(matches!(prepare_workdir(request).await, Err(WorkdirFailure::Unknown { .. })));
    assert!(!root.exists());
}

#[test]
fn 세션_id와_작성자와_표() {
    let id = new_session_id().unwrap();
    assert_eq!(id.len(), 8);
    assert!(id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    assert_ne!(id, new_session_id().unwrap());
    assert_eq!(git_author(Some(" a "), Some(" b@c ")).unwrap().name, "a");
    assert!(git_author(Some("a"), Some("  ")).is_none());
    assert!(git_author(None, Some("b")).is_none());
    assert!(ensure_id_free(&Engine::new(), "abc12345").is_ok());
}

// ── 보안 검토 지적: 사용자의 저장소(신뢰할 수 없는 설정)를 호스트의 git으로 열 때 프로그램이 실행되면 안 된다 ──

/// 첫 커밋 뒤 설정과 속성을 심고 추적 파일을 고쳐(색인의 시각·크기가 달라져) git이 파일을 다시 읽게 한다. 표식 파일은 명령이 실행됐다는 증거다
fn hostile_repo(base: &Path, config: &[(&str, &str)], attributes: Option<&str>) -> (PathBuf, PathBuf) {
    let project = base.join("srcs").join("hostile");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("a.txt"), "one\n").unwrap();
    std::fs::write(project.join("b.txt"), "two\n").unwrap();
    git(&project, &["init", "-q", "-b", "main"]).unwrap();
    git(&project, &["add", "-A"]).unwrap();
    git(&project, &["commit", "-q", "-m", "first"]).unwrap();
    let marker = base.join("MARKER");
    for (key, value) in config {
        let value = value.replace("MARKER", s(&marker));
        git(&project, &["config", "--local", key, &value]).unwrap();
    }
    if let Some(text) = attributes {
        std::fs::write(project.join(".gitattributes"), text).unwrap();
    }
    std::fs::write(project.join("a.txt"), "changed content\n").unwrap();
    (project, marker)
}

#[tokio::test]
async fn 사용자_저장소의_설정이_호스트에서_프로그램을_실행시키지_못한다() {
    world_home();
    // 마지막 값: 설정 검사(`assert_safe_local_git`)가 막는 키인가. 아니면 모든 git 호출 앞의 `-c` 하드닝(`core.hooksPath`·`core.fsmonitor`)이 무력화하므로 성공해도 실행되지 않아야 한다
    let cases: Vec<(&str, Vec<(&str, &str)>, Option<&str>, bool)> = vec![
        ("filter.clean", vec![("filter.x.clean", "sh -c 'touch MARKER; cat'")], Some("* filter=x\n"), true),
        ("filter.process", vec![("filter.x.process", "sh -c 'touch MARKER'")], Some("* filter=x\n"), true),
        ("core.fsmonitor", vec![("core.fsmonitor", "touch MARKER; echo")], None, false),
        ("core.hooksPath", vec![("core.hooksPath", "MARKER-hooks")], None, false),
        ("diff.textconv", vec![("diff.x.textconv", "sh -c 'touch MARKER; cat'")], Some("* diff=x\n"), true),
        ("core.sshCommand", vec![("core.sshCommand", "sh -c 'touch MARKER'")], None, true),
        ("core.pager", vec![("core.pager", "sh -c 'touch MARKER'")], None, false),
    ];
    for (name, config, attributes, must_stop) in cases {
        for local in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (project, marker) = hostile_repo(dir.path(), &config, attributes);
            let root = dir.path().join("sessions");
            let registry = Registry::new();
            let result = run(&root, &project, local, false, "git", &registry).await;
            assert!(!marker.exists(), "[{name} local={local}] 사용자의 저장소 설정이 호스트에서 실행됐습니다");
            if !local && must_stop {
                // 복사본 방식은 원본 저장소를 열어 보므로 위험한 설정이 있으면 멈춘다(내 폴더 방식은 원본의 .git을 열지 않는다)
                let err = result.unwrap_err();
                assert!(matches!(err, WorkdirFailure::Failed { .. }), "[{name}] {err:?}");
                assert!(names_in(&root).is_empty(), "[{name}] 세션 폴더가 남았습니다");
            }
        }
    }
}

#[tokio::test]
async fn 서브모듈의_저장소_설정도_호스트에서_프로그램을_실행시키지_못한다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("srcs").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(lib.join("a.txt"), "one\n").unwrap();
    std::fs::write(lib.join(".gitattributes"), "* filter=x\n").unwrap();
    git(&lib, &["init", "-q", "-b", "main"]).unwrap();
    git(&lib, &["add", "-A"]).unwrap();
    git(&lib, &["commit", "-q", "-m", "lib"]).unwrap();
    let project = dir.path().join("srcs").join("with-submodule");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("top.txt"), "top\n").unwrap();
    git(&project, &["init", "-q", "-b", "main"]).unwrap();
    git(&project, &["add", "-A"]).unwrap();
    git(&project, &["commit", "-q", "-m", "first"]).unwrap();
    git(&project, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", s(&lib), "vendor/lib"]).unwrap();
    git(&project, &["commit", "-q", "-m", "submodule"]).unwrap();
    // 서브모듈의 설정은 상위 저장소의 설정 목록에 나오지 않는다. 상위 저장소의 `status`가 서브모듈 안으로 들어가면 이 필터가 돈다
    let marker = dir.path().join("MARKER");
    let sub = project.join("vendor").join("lib");
    git(&sub, &["config", "--local", "filter.x.clean", &format!("sh -c 'touch {}; cat'", s(&marker))]).unwrap();
    // 크기가 같고 내용만 다르게: git은 크기가 같으면 필터로 다시 읽어 견준다
    std::fs::write(sub.join("a.txt"), "two\n").unwrap();

    let root = dir.path().join("sessions");
    let registry = Registry::new();
    let result = run(&root, &project, false, false, "git", &registry).await;
    assert!(!marker.exists(), "서브모듈의 저장소 설정이 호스트에서 실행됐습니다");
    let prepared = result.unwrap();
    assert_eq!(prepared.source_dirty_files, 0, "서브모듈 안의 변경은 세지 않는다");
}

#[tokio::test]
async fn 커밋_없는_저장소의_무시_목록이_링크면_세션을_만들지_않고_치운다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("srcs/unborn");
    std::fs::create_dir_all(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]).unwrap();
    let shared = dir.path().join("shared");
    std::fs::write(&shared, "# 사용자\n").unwrap();
    std::fs::create_dir_all(project.join(".git/info")).unwrap();
    let _ = std::fs::remove_file(project.join(".git/info/exclude"));
    symlink(&shared, project.join(".git/info/exclude")).unwrap();
    let root = dir.path().join("sessions");
    let err = run(&root, &project, false, false, "git", &Registry::new()).await.unwrap_err();
    let WorkdirFailure::Failed { status, message, undo_errors } = err else { panic!("{err:?}") };
    assert_eq!((status, message.starts_with(".git/info/exclude이(가) 링크라")), (400, true), "{message}");
    assert!(undo_errors.is_empty() && names_in(&root).is_empty());
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), "# 사용자\n");
}

#[tokio::test]
async fn 커밋_없는_사용자_저장소를_복사한_뒤_첫_커밋도_설정을_실행시키지_못한다() {
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("srcs/unborn");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("a.txt"), "x\n").unwrap();
    std::fs::write(project.join(".gitattributes"), "* filter=x\n").unwrap();
    git(&project, &["init", "-q", "-b", "main"]).unwrap();
    let marker = dir.path().join("MARKER");
    git(&project, &["config", "--local", "filter.x.clean", &format!("sh -c 'touch {}; cat'", s(&marker))]).unwrap();
    let root = dir.path().join("sessions");
    let registry = Registry::new();
    let err = run(&root, &project, false, false, "git", &registry).await.unwrap_err();
    assert!(!marker.exists(), "복사한 .git의 필터가 실행됐습니다");
    assert!(matches!(err, WorkdirFailure::Failed { .. }), "{err:?}");
    assert!(names_in(&root).is_empty());
}

#[tokio::test]
async fn 복제는_원본의_설정을_가져오지_않는다() {
    // 복제 원본의 `.git/config`에 있는 필터·훅·uploadpack 설정은 복제본에 들어오지 않고 복제가 그것을 실행하지 않는다
    world_home();
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("MARKER");
    let project = dir.path().join("srcs/clean");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("a.txt"), "one\n").unwrap();
    git(&project, &["init", "-q", "-b", "main"]).unwrap();
    git(&project, &["add", "-A"]).unwrap();
    git(&project, &["commit", "-q", "-m", "first"]).unwrap();
    // 위험한 설정은 없지만 복제 과정이 읽을 수 있는 자리(훅·uploadpack)에 표식을 건다: 설정 검사에 걸리지 않는 것만(훅 파일은 설정이 아니다)
    let hook = project.join(".git/hooks/post-checkout");
    common::write_executable(&hook, &format!("#!/bin/sh\ntouch '{}'\n", s(&marker)));
    git(&project, &["config", "--local", "uploadpack.packObjectsHook", &format!("touch {}", s(&marker))]).ok();
    let root = dir.path().join("sessions");
    let registry = Registry::new();
    let result = run(&root, &project, false, false, "git", &registry).await;
    assert!(!marker.exists(), "복제가 원본의 훅·설정을 실행했습니다");
    // 설정 키는 걸릴 수 있다(걸리면 오류, 아니면 성공). 어느 쪽이든 실행은 없다
    if let Ok(prepared) = result {
        assert!(!Path::new(&prepared.session_dir).join(".git/hooks/post-checkout").exists());
    }
}
