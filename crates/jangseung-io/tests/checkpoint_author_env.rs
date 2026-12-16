//! #1835: 서버 프로세스 환경의 `GIT_AUTHOR_*`·`GIT_COMMITTER_*`(통과 목록 `PASSED_GIT_ENV`가 git에 넘긴다)가 체크포인트의 작성자를 바꾸지 못한다.
//! 바뀌면 읽는 쪽(`author_is_ours`)이 체크포인트를 우리 것이 아니라고 보고 부정 표시(Workflow-Incomplete)와 통과 기록을 읽지 않는다.
//! 환경을 프로세스 전체에 거는 시험이라 이 파일(시험 바이너리 하나)에 시험을 하나만 둔다. 임시 폴더만 쓴다.
#![cfg(unix)]

use std::path::Path;
use std::process::Command;

use jangseung_io::checkpoint_remote::run;
use serde_json::{json, Value};

const EMAIL: &str = "checkpoints@b-studio.local";
const NAME: &str = "b-studio";

fn git_text(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().expect("git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// napi(Node 엔진)와 Rust 엔진이 함께 쓰는 입구(`checkpoint_remote::run`)로 부른다
async fn call(root: &Path, op: &str, extra: Value) -> Value {
    let mut input = json!({ "root": root.to_str().unwrap(), "gitBin": "git", "authorEmail": EMAIL, "authorName": NAME });
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    let answer: Value = serde_json::from_str(&run(op, &input.to_string(), None).await).unwrap();
    assert_eq!(answer["ok"], json!(true), "{op}: {answer}");
    answer["value"].clone()
}

#[tokio::test]
async fn 서버_환경의_git_작성자_변수가_있어도_체크포인트는_우리_것이고_표시가_읽힌다() {
    for (key, value) in [("GIT_AUTHOR_NAME", "evil"), ("GIT_AUTHOR_EMAIL", "evil@x"), ("GIT_COMMITTER_NAME", "evil"), ("GIT_COMMITTER_EMAIL", "evil@x")] {
        std::env::set_var(key, value);
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("a.txt"), "a\n").unwrap();

    // 첫 체크포인트(`init`의 `commit`)
    call(&root, "init", json!({ "message": "세션 시작" })).await;
    // 에이전트가 작업 복사본의 설정도 바꿨다(환경이 설정보다 앞서므로 환경 쪽이 남은 틈이다)
    git_text(&root, &["config", "user.email", "evil@y"]);
    std::fs::write(root.join("a.txt"), "b\n").unwrap();
    // 턴 체크포인트(`commit_tree`의 `commit-tree`)
    let checkpoint = call(&root, "commit", json!({ "message": "m", "trailers": ["Workflow-Passed: run", "Workflow-Incomplete: max_turns"] })).await;

    assert_eq!(checkpoint.get("incomplete"), Some(&json!("max_turns")), "{checkpoint}");
    assert_eq!(checkpoint.get("passedStages"), Some(&json!(["run"])), "{checkpoint}");
    let expected = format!("{EMAIL}|{EMAIL}|{NAME}|{NAME}");
    assert_eq!(git_text(&root, &["log", "-2", "--format=%ae|%ce|%an|%cn"]), format!("{expected}\n{expected}"));
}
