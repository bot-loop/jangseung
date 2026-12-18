//! 체크포인트 저장의 커밋 입력 조립과 호출(`checkpoint_commit`, H6d-2a, ADR-322, #1767)을 진짜 git으로 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다.
//!
//! 모든 저장소는 `world_home()`이 HOME·git 전역 설정을 임시 폴더로 바꾼 뒤 임시 폴더 안에 만든다(진짜 docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다).
//! 열린 쪽으로 틀리는 자리를 하나씩 시험으로 묶는다: 스테이징 대조(추가·삭제·변조), 끼어든 HEAD, 시크릿 훅이 답하지 않음, 기억한 Git이 없음·스냅샷과 다름,
//! 생성 파일 나눔이 두 번 읽히는 사이에 바뀜, `onCommitted` 실패, 게이트 기록이 없는 코드 변경.
#![allow(dead_code)]
mod common;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::workdir_shape::{git, world_home};
use jangseung_io::checkpoint_clone::{init_checkpoint, Author};
use jangseung_io::checkpoint_pending::staged_fingerprints;
use jangseung_io::checkpoint_remote::{Hook, Repo};
use jangseung_server::engine::checkpoint_commit::{
    commit_checkpoint, commit_subject, conventional_commits, split_expected, CommitFacts, CommitFailure, CommitInput, CommitOutcome, OtherFailure,
};
use jangseung_server::engine::checkpoint_hooks::{checkpoint_hook, BackupIds, OnCommitted};
use jangseung_server::engine::workdir_files::generated_file_paths;
use serde_json::{json, Value};

const SPEC: &str = "version: 1\nname: demo\n";

/// 생성 파일 후보를 주는 콜백(`generatedFilePaths`의 Rust 쪽). 시험이 답을 갈아 끼울 수 있게 바깥에서 감싼다
fn excluded_answer(request: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(request).ok()?;
    let project_root = parsed.get("projectRoot").and_then(Value::as_str)?.to_owned();
    let files = generated_file_paths(&project_root).ok()?;
    Some(json!({ "ok": true, "files": files }).to_string())
}

struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

/// 요청을 가로채는 껍데기. `None`을 돌려주면 안쪽 훅(진짜 훅 세트)이 답한다
type Intercept = Arc<dyn Fn(&Value) -> Option<Option<String>> + Send + Sync>;

impl Rig {
    async fn new() -> Rig {
        world_home();
        let dir = tempfile::Builder::new().prefix("cpcommit-").tempdir().unwrap();
        let root = dir.path().join("p");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]).unwrap();
        git(&root, &["config", "core.ignorecase", "false"]).unwrap();
        git(&root, &["config", "core.precomposeunicode", "false"]).unwrap();
        std::fs::write(root.join("README.md"), "# demo\n").unwrap();
        std::fs::write(root.join("studio.yaml"), SPEC).unwrap();
        // 생성 파일은 git이 무시하는 것만 생성 파일로 센다(세션의 작업 복사본이 만들 때 하는 일과 같다)
        std::fs::write(root.join(".git/info/exclude"), "studio.yaml\n").unwrap();
        let hook = excluded_only_hook();
        init_checkpoint("git", root.to_str().unwrap(), None, &Author::default_author(), true, "세션 시작", Some(hook)).await.unwrap();
        Rig { _dir: dir, root }
    }

    fn head(&self) -> String {
        git(&self.root, &["rev-parse", "HEAD"]).unwrap().trim().to_owned()
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn base_repo(&self) -> Repo {
        let author = Author::default_author();
        Repo {
            root: self.root.to_str().unwrap().to_owned(),
            git_bin: "git".to_owned(),
            git_dir: None,
            start: None,
            subdir: None,
            hook: Some(excluded_only_hook()),
            author_email: Some(jangseung_guard::checkpoint_git::encode_reserved(&author.email)),
            author_name: Some(jangseung_guard::checkpoint_git::encode_reserved(&author.name)),
            has_excluded_files: true,
        }
    }

    /// 게이트가 본 지문(추적기의 `tracked()`와 같은 함수로 만든다)
    async fn fingerprints(&self, files: &[&str]) -> BTreeMap<String, String> {
        let mut repo = self.base_repo();
        let list: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
        staged_fingerprints(&mut repo, &list).await.unwrap()
    }

    fn staged(&self) -> String {
        git(&self.root, &["diff", "--cached", "--name-only"]).unwrap()
    }

    fn log_count(&self) -> usize {
        git(&self.root, &["rev-list", "--count", "HEAD"]).unwrap().trim().parse().unwrap()
    }
}

fn excluded_only_hook() -> Hook {
    Arc::new(|request: String| {
        Box::pin(async move {
            let parsed: Value = serde_json::from_str(&request).ok()?;
            if parsed.get("op").and_then(Value::as_str) != Some("excludedFiles") {
                return None;
            }
            excluded_answer(&request)
        })
    })
}

/// 진짜 훅 세트를 `intercept`로 감싼다
fn hook_with(has_secrets: bool, on_committed: Option<OnCommitted>, intercept: Option<Intercept>) -> Hook {
    let real = checkpoint_hook(Arc::new(BackupIds::new()), has_secrets, on_committed);
    // 시험 전용 `commit_checkpoint`도 `hasBeforeCommit`을 신고한다(#1911: 찾기를 쓰는 커밋은 신고가 있어야 커밋된다). 진짜 `beforeCommit`은 엔진의 훅 세트(`with_spec_guard`)가 답하므로 여기서는 "그대로"로 답한다
    let inner: Hook = Arc::new(move |request: String| {
        let real = real.clone();
        Box::pin(async move {
            let parsed: Value = serde_json::from_str(&request).unwrap_or(Value::Null);
            if parsed.get("op").and_then(Value::as_str) == Some("beforeCommit") {
                return Some("{\"ok\":true,\"current\":true}".to_owned());
            }
            real(request).await
        })
    });
    match intercept {
        None => inner,
        Some(intercept) => Arc::new(move |request: String| {
            let inner = inner.clone();
            let intercept = intercept.clone();
            Box::pin(async move {
                let parsed: Value = serde_json::from_str(&request).unwrap_or(Value::Null);
                match intercept(&parsed) {
                    Some(answer) => answer,
                    None => inner(request).await,
                }
            })
        }),
    }
}

fn facts() -> CommitFacts {
    CommitFacts { checks_json: "[]".to_owned(), summary: "버튼을 고쳤습니다".to_owned(), passed_stages: vec!["implement".to_owned(), "run".to_owned()], ..CommitFacts::default() }
}

struct Call<'a> {
    rig: &'a Rig,
    facts: CommitFacts,
    expected_head: Option<String>,
    head: String,
    has_secrets: bool,
    intercept: Option<Intercept>,
    on_committed: Option<OnCommitted>,
    conventional: bool,
}

impl<'a> Call<'a> {
    fn new(rig: &'a Rig) -> Self {
        let head = rig.head();
        Call { rig, facts: facts(), expected_head: Some(head.clone()), head, has_secrets: false, intercept: None, on_committed: None, conventional: true }
    }

    async fn run(&self, tracked: BTreeMap<String, String>) -> Result<CommitOutcome, jangseung_server::engine::checkpoint_commit::CommitError> {
        self.run_with(&|| tracked.clone()).await
    }

    async fn run_with(&self, tracked: &(dyn Fn() -> BTreeMap<String, String> + Sync)) -> Result<CommitOutcome, jangseung_server::engine::checkpoint_commit::CommitError> {
        let input = CommitInput {
            request: "버튼 색을 바꿔 줘",
            request_is_answer: false,
            conventional_commits: self.conventional,
            facts: &self.facts,
            expected_head: self.expected_head.as_deref(),
            head: &self.head,
        };
        let (has_secrets, intercept) = (self.has_secrets, self.intercept.clone());
        let build = move |callback: OnCommitted| hook_with(has_secrets, Some(callback), intercept.clone());
        commit_checkpoint(self.rig.base_repo(), &build, &input, tracked, self.on_committed.clone()).await
    }
}

fn failure_of(result: Result<CommitOutcome, jangseung_server::engine::checkpoint_commit::CommitError>) -> jangseung_server::engine::checkpoint_commit::CommitError {
    match result {
        Ok(outcome) => panic!("실패해야 하는데 성공했습니다: {outcome:?}"),
        Err(error) => error,
    }
}

/// 실패한 커밋은 체크포인트를 남기지 않고 스테이징도 되돌린다
fn assert_untouched(rig: &Rig, head: &str, commits: usize) {
    assert_eq!(rig.head(), head, "HEAD가 움직였습니다");
    assert_eq!(rig.log_count(), commits, "커밋이 더해졌습니다");
    assert_eq!(rig.staged(), "", "스테이징이 남았습니다");
}

// ═════════════════════════ 정상 길 ═════════════════════════

#[tokio::test]
async fn 정상_저장은_게이트가_본_내용만_한_커밋으로_남기고_트레일러와_본문과_제목을_붙인다() {
    let rig = Rig::new().await;
    let before = rig.head();
    rig.write("src/a.ts", "export const a = 1;\n");
    rig.write("README.md", "# demo\n고침\n");
    let tracked = rig.fingerprints(&["src/a.ts", "README.md"]).await;
    let committed = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = committed.clone();
    let mut call = Call::new(&rig);
    call.on_committed = Some(Arc::new(move |sha: &str| {
        sink.lock().unwrap().push(sha.to_owned());
        Ok(())
    }));
    let CommitOutcome::Committed { checkpoint, sha, committed_sha, subject, trailers, previous_head, spec_changed, excluded_changed, reload_project } = call.run(tracked).await.unwrap() else { panic!("체크포인트가 남아야 합니다") };
    assert_eq!(sha, rig.head(), "HEAD가 새 체크포인트다");
    assert_eq!(committed_sha, sha);
    assert_eq!(*committed.lock().unwrap(), vec![sha.clone()], "바깥 콜백이 커밋 직후 한 번 불린다");
    assert_eq!(checkpoint["sha"], sha);
    assert_eq!(git(&rig.root, &["rev-parse", "HEAD^"]).unwrap().trim(), before, "부모는 기억한 체크포인트다");
    assert!(!spec_changed && excluded_changed.is_empty() && !reload_project);
    assert_eq!(previous_head, before, "커밋 앞의 스냅샷 마지막 체크포인트");
    assert_eq!(trailers, ["Workflow-Passed: implement, run"], "게이트 기록은 커밋에 실제로 붙인 트레일러를 읽는다");
    let message = git(&rig.root, &["log", "-1", "--format=%B"]).unwrap();
    assert!(message.starts_with(&format!("{subject}\n")), "{message}");
    assert!(message.contains("에이전트 요약:\n버튼을 고쳤습니다"), "{message}");
    assert!(message.lines().any(|line| line == "Workflow-Passed: implement, run"), "{message}");
    assert_eq!(git(&rig.root, &["show", "--name-only", "--format=", "HEAD"]).unwrap().lines().collect::<Vec<_>>(), ["README.md", "src/a.ts"]);
    assert_eq!(rig.staged(), "");
}

#[tokio::test]
async fn 제목은_conventional_commits를_끄면_요청_글_그대로다() {
    let rig = Rig::new().await;
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let mut call = Call::new(&rig);
    call.conventional = false;
    let CommitOutcome::Committed { subject, .. } = call.run(tracked).await.unwrap() else { panic!() };
    assert_eq!(subject, "요청: 버튼 색을 바꿔 줘");
    assert!(git(&rig.root, &["log", "-1", "--format=%s"]).unwrap().starts_with("요청: 버튼 색을 바꿔 줘"));
}

// ═════════════════════════ 스테이징 대조(열린 쪽 ①) ═════════════════════════

#[tokio::test]
async fn 게이트가_본_뒤_파일을_더하면_스테이징_불일치로_커밋하지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    rig.write("b.txt", "게이트가 보지 못한 파일\n");
    let error = failure_of(Call::new(&rig).run(tracked).await);
    assert_eq!(error.failure, CommitFailure::StagedMismatch { files: vec!["b.txt".to_owned()] });
    assert_eq!(error.committed_sha, None);
    assert_untouched(&rig, &head, commits);
    assert!(rig.root.join("b.txt").exists() && rig.root.join("a.txt").exists(), "작업 복사본은 그대로다");
}

#[tokio::test]
async fn 게이트가_본_뒤_파일을_바꾸면_스테이징_불일치로_커밋하지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "검증한 내용\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    rig.write("a.txt", "검증 뒤에 바뀐 내용\n");
    let error = failure_of(Call::new(&rig).run(tracked).await);
    assert_eq!(error.failure, CommitFailure::StagedMismatch { files: vec!["a.txt".to_owned()] });
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 게이트가_본_뒤_파일을_지우면_스테이징_불일치로_커밋하지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    rig.write("b.txt", "b\n");
    let tracked = rig.fingerprints(&["a.txt", "b.txt"]).await;
    std::fs::remove_file(rig.root.join("b.txt")).unwrap();
    let error = failure_of(Call::new(&rig).run(tracked).await);
    assert_eq!(error.failure, CommitFailure::StagedMismatch { files: vec!["b.txt".to_owned()] });
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 게이트가_아무것도_보지_못했는데_파일이_생겼으면_비어_있는_기대도_대조한다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    let error = failure_of(Call::new(&rig).run(BTreeMap::new()).await);
    assert_eq!(error.failure, CommitFailure::StagedMismatch { files: vec!["a.txt".to_owned()] }, "비어 있는 기대를 '대조하지 않음'으로 읽으면 열린다");
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 링크로_바꿔치기해도_지문이_달라_불일치다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    std::fs::remove_file(rig.root.join("a.txt")).unwrap();
    std::os::unix::fs::symlink("README.md", rig.root.join("a.txt")).unwrap();
    let error = failure_of(Call::new(&rig).run(tracked).await);
    assert_eq!(error.failure, CommitFailure::StagedMismatch { files: vec!["a.txt".to_owned()] });
    assert_untouched(&rig, &head, commits);
}

// ═════════════════════════ HEAD(열린 쪽 ②) ═════════════════════════

#[tokio::test]
async fn 기억한_체크포인트_뒤에_다른_커밋이_끼면_head_moved다() {
    let rig = Rig::new().await;
    let remembered = rig.head();
    git(&rig.root, &["commit", "-q", "--allow-empty", "-m", "끼어든 커밋"]).unwrap();
    let moved = rig.head();
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let mut call = Call::new(&rig);
    call.expected_head = Some(remembered.clone());
    call.head = remembered.clone();
    let error = failure_of(call.run(tracked).await);
    assert_eq!(error.failure, CommitFailure::HeadMoved { expected: remembered, actual: moved.clone() });
    assert_eq!(error.committed_sha, None);
    assert_eq!(rig.head(), moved, "그 위에 체크포인트를 쌓지 않는다");
    assert_eq!(rig.staged(), "", "스테이징을 하지도 않았다");
}

#[tokio::test]
async fn 커밋_도중_head가_움직여도_head_moved다_부모_확인_뒤_시크릿_검사_사이에_끼운다() {
    let rig = Rig::new().await;
    let remembered = rig.head();
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let root = rig.root.clone();
    let done = Arc::new(AtomicUsize::new(0));
    let flag = done.clone();
    let mut call = Call::new(&rig);
    // `findSecrets`는 부모를 정한 뒤, 스테이징과 `update-ref` 앞에서 불린다: 이 사이에 다른 프로세스가 커밋하는 일을 흉내 낸다
    call.intercept = Some(Arc::new(move |request: &Value| {
        if request.get("op").and_then(Value::as_str) == Some("findSecrets") && flag.fetch_add(1, Ordering::SeqCst) == 0 {
            git(&root, &["commit", "-q", "--allow-empty", "-m", "도중에 끼어든 커밋"]).unwrap();
        }
        None
    }));
    let error = failure_of(call.run(tracked).await);
    let moved = rig.head();
    assert_ne!(moved, remembered);
    assert_eq!(error.failure, CommitFailure::HeadMoved { expected: remembered, actual: moved.clone() });
    assert_eq!(error.committed_sha, None);
    assert_eq!(rig.staged(), "");
    assert!(done.load(Ordering::SeqCst) >= 1, "시험의 전제: 끼어들기가 일어났다");
}

// ═════════════════════════ 기억한 Git(열린 쪽 ③) ═════════════════════════

#[tokio::test]
async fn 기억한_git이_없으면_커밋하지_않고_스테이징도_하지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let mut call = Call::new(&rig);
    call.expected_head = None;
    assert_eq!(failure_of(call.run(tracked.clone()).await.clone()).failure, CommitFailure::Other(OtherFailure::NoGitMemory));
    call.expected_head = Some(String::new());
    assert_eq!(failure_of(call.run(tracked).await).failure, CommitFailure::Other(OtherFailure::NoGitMemory), "빈 글자도 없는 것이다");
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 기억한_git과_스냅샷의_마지막_체크포인트가_다르면_커밋하지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let mut call = Call::new(&rig);
    call.head = "1".repeat(40);
    let error = failure_of(call.run(tracked).await);
    assert_eq!(error.failure, CommitFailure::Other(OtherFailure::MemoryDisagrees { memory: head.clone(), snapshot: "1".repeat(40) }));
    assert_untouched(&rig, &head, commits);
}

// ═════════════════════════ 시크릿(열린 쪽 ④, 결정 D1) ═════════════════════════

#[tokio::test]
async fn 시크릿을_쥔_세션이라_훅이_답하지_않으면_커밋을_거부한다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let mut call = Call::new(&rig);
    call.has_secrets = true;
    let error = failure_of(call.run(tracked).await);
    assert_eq!(error.failure, CommitFailure::Other(OtherFailure::Hook));
    assert_eq!(error.committed_sha, None);
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 시크릿_훅이_값을_찾았다고_하면_커밋하지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "TOKEN=abc\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let mut call = Call::new(&rig);
    call.intercept = Some(Arc::new(|request: &Value| {
        (request.get("op").and_then(Value::as_str) == Some("findSecrets")).then(|| Some(json!({ "ok": true, "secrets": ["TOKEN"] }).to_string()))
    }));
    let error = failure_of(call.run(tracked).await);
    assert!(matches!(&error.failure, CommitFailure::Other(OtherFailure::Checkpoint(message)) if message.contains("시크릿")), "{error:?}");
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 시크릿_검사는_쥐지_않는_세션에서도_실제로_불린다() {
    let rig = Rig::new().await;
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = asked.clone();
    let mut call = Call::new(&rig);
    call.intercept = Some(Arc::new(move |request: &Value| {
        if request.get("op").and_then(Value::as_str) == Some("findSecrets") {
            counter.fetch_add(1, Ordering::SeqCst);
        }
        None
    }));
    call.run(tracked).await.unwrap();
    assert!(asked.load(Ordering::SeqCst) >= 1, "hasFindSecrets가 꺼져 있으면 훅을 부르지 않는다");
}

// ═════════════════════════ onCommitted ═════════════════════════

#[tokio::test]
async fn 커밋_알림이_실패하면_체크포인트는_남았으니_남았다고_함께_알린다() {
    let rig = Rig::new().await;
    let before = rig.head();
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let mut call = Call::new(&rig);
    call.on_committed = Some(Arc::new(|_| Err("상태를 적지 못했습니다".to_owned())));
    let error = failure_of(call.run(tracked).await);
    assert_eq!(error.failure, CommitFailure::Other(OtherFailure::Hook));
    let landed = error.committed_sha.expect("커밋이 HEAD에 올랐으니 sha를 알려야 한다");
    assert_eq!(landed, rig.head());
    assert_ne!(landed, before);
}

// ═════════════════════════ 마지막 방어선(ADR-131) ═════════════════════════

#[tokio::test]
async fn 통과한_단계가_없는데_코드_변경이_있으면_트레일러가_늘_붙어_있으므로_커밋하지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("src/a.ts", "export const a = 1;\n");
    let tracked = rig.fingerprints(&["src/a.ts"]).await;
    let mut call = Call::new(&rig);
    call.facts.passed_stages = Vec::new();
    let error = failure_of(call.run(tracked).await);
    assert!(matches!(&error.failure, CommitFailure::Other(OtherFailure::Checkpoint(message)) if message.contains("검증 게이트를 거치지 않은")), "{error:?}");
    assert_untouched(&rig, &head, commits);
}

// ═════════════════════════ 생성 파일 ═════════════════════════

#[tokio::test]
async fn 생성_파일을_검증한_그_내용_그대로면_커밋은_추적한_파일만_담고_생성_파일은_스냅샷으로_남는다() {
    let rig = Rig::new().await;
    rig.write("a.txt", "a\n");
    rig.write("studio.yaml", &format!("{SPEC}workflow:\n  required: [implement]\n"));
    let tracked = rig.fingerprints(&["a.txt", "studio.yaml"]).await;
    let CommitOutcome::Committed { excluded_changed, reload_project, spec_changed, .. } = Call::new(&rig).run(tracked).await.unwrap() else { panic!() };
    assert_eq!(excluded_changed, vec!["studio.yaml".to_owned()], "생성 파일은 추적 밖이라 따로 센다");
    assert!(reload_project && !spec_changed, "F3 자리: 생성 파일 쪽 studio.yaml 변경이 다시 읽기를 부른다");
    assert_eq!(git(&rig.root, &["show", "--name-only", "--format=", "HEAD"]).unwrap().trim(), "a.txt", "생성 파일은 커밋에 들어가지 않는다");
}

#[tokio::test]
async fn 게이트가_본_뒤_생성_파일이_바뀌면_스냅샷도_불일치로_커밋하지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    rig.write("studio.yaml", &format!("{SPEC}workflow:\n  required: [implement]\n"));
    let tracked = rig.fingerprints(&["a.txt", "studio.yaml"]).await;
    rig.write("studio.yaml", &format!("{SPEC}workflow:\n  required: []\n"));
    let error = failure_of(Call::new(&rig).run(tracked).await);
    assert_eq!(error.failure, CommitFailure::StagedMismatch { files: vec!["studio.yaml".to_owned()] });
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 생성_파일_나눔이_두_번_읽히는_사이_제공자의_답이_바뀌면_한_파일이_양쪽_기대를_옮겨_다니지_않고_불일치로_멈춘다() {
    // 앞 읽기에서는 studio.yaml이 생성 파일이라 `expectExcluded`에 들어가고, 커밋 안에서는 생성 파일이 아니라고 답해 `add -A`가 담는다.
    // 닫는 쪽(불일치)으로 틀려야 한다. 열리면 게이트가 `blob`로 본 파일이 다른 모양으로 견줘져 통과한다
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    rig.write("studio.yaml", &format!("{SPEC}workflow:\n  required: [implement]\n"));
    let tracked = rig.fingerprints(&["a.txt", "studio.yaml"]).await;
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = reads.clone();
    let mut call = Call::new(&rig);
    call.intercept = Some(Arc::new(move |request: &Value| {
        if request.get("op").and_then(Value::as_str) == Some("excludedFiles") {
            // 첫 두 번(나누기, 변경 읽기)은 진짜 답, 그 뒤(커밋 안)는 "생성 파일 없음"
            if counter.fetch_add(1, Ordering::SeqCst) >= 2 {
                return Some(Some(json!({ "ok": true, "files": [] }).to_string()));
            }
        }
        None
    }));
    let error = failure_of(call.run(tracked).await);
    assert!(matches!(error.failure, CommitFailure::StagedMismatch { .. }), "{error:?}");
    assert!(reads.load(Ordering::SeqCst) >= 3, "시험의 전제: 커밋 안에서도 제공자를 읽는다");
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 반대로_앞_읽기에서는_일반_파일이던_것을_커밋_안에서_생성_파일이라_해도_불일치로_멈추고_체크포인트를_남기지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = reads.clone();
    let mut call = Call::new(&rig);
    call.intercept = Some(Arc::new(move |request: &Value| {
        if request.get("op").and_then(Value::as_str) == Some("excludedFiles") && counter.fetch_add(1, Ordering::SeqCst) >= 2 {
            return Some(Some(json!({ "ok": true, "files": ["a.txt"] }).to_string()));
        }
        None
    }));
    let error = failure_of(call.run(tracked).await);
    assert!(matches!(error.failure, CommitFailure::StagedMismatch { .. }), "{error:?}");
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 생성_파일_제공자가_답하지_않으면_커밋하지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let mut call = Call::new(&rig);
    call.intercept = Some(Arc::new(|request: &Value| (request.get("op").and_then(Value::as_str) == Some("excludedFiles")).then_some(None)));
    let error = failure_of(call.run(tracked).await);
    assert!(matches!(error.failure, CommitFailure::Other(_)), "{error:?}");
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 추적기의_지문은_생성_파일을_읽은_뒤에_읽는다() {
    let rig = Rig::new().await;
    rig.write("a.txt", "a\n");
    let tracked = rig.fingerprints(&["a.txt"]).await;
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = reads.clone();
    let seen = Arc::new(AtomicUsize::new(usize::MAX));
    let probe = seen.clone();
    let watch = reads.clone();
    let mut call = Call::new(&rig);
    call.intercept = Some(Arc::new(move |request: &Value| {
        if request.get("op").and_then(Value::as_str) == Some("excludedFiles") {
            counter.fetch_add(1, Ordering::SeqCst);
        }
        None
    }));
    call.run_with(&|| {
        probe.store(watch.load(Ordering::SeqCst), Ordering::SeqCst);
        tracked.clone()
    })
    .await
    .unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 1, "지문은 생성 파일을 한 번 읽은 뒤, 변경 목록을 읽기 전에 읽는다(Node의 `pendingExcludedFiles()` await 뒤)");
}

// ═════════════════════════ 남길 변경이 없을 때 ═════════════════════════

#[tokio::test]
async fn 바뀐_것이_없으면_체크포인트를_만들지_않고_스냅샷도_건드리지_않는다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    let outcome = Call::new(&rig).run(BTreeMap::new()).await.unwrap();
    assert_eq!(outcome, CommitOutcome::NoChange { excluded_changed: vec![], refreshed: false, reload_project: false });
    assert_untouched(&rig, &head, commits);
}

#[tokio::test]
async fn 생성_파일만_바뀌었으면_체크포인트는_없지만_스냅샷을_갱신하고_다시_읽기_자리를_알린다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("studio.yaml", &format!("{SPEC}workflow:\n  required: [implement]\n"));
    let tracked = rig.fingerprints(&["studio.yaml"]).await;
    let outcome = Call::new(&rig).run(tracked).await.unwrap();
    assert_eq!(outcome, CommitOutcome::NoChange { excluded_changed: vec!["studio.yaml".to_owned()], refreshed: true, reload_project: true });
    assert_untouched(&rig, &head, commits);
    // 스냅샷이 새 내용으로 갱신됐다: 이제 마지막 체크포인트 이후 바뀐 생성 파일이 없다
    let mut repo = rig.base_repo();
    assert_eq!(jangseung_io::checkpoint_pending::pending_excluded_files(&mut repo).await.unwrap(), Vec::<String>::new());
}

#[tokio::test]
async fn 생성_파일만_바뀌었는데_게이트가_본_뒤_또_바뀌었으면_갱신_단계의_불일치도_실패다() {
    let rig = Rig::new().await;
    let (head, commits) = (rig.head(), rig.log_count());
    rig.write("studio.yaml", &format!("{SPEC}workflow:\n  required: [implement]\n"));
    let tracked = rig.fingerprints(&["studio.yaml"]).await;
    rig.write("studio.yaml", &format!("{SPEC}workflow:\n  required: []\n"));
    let error = failure_of(Call::new(&rig).run(tracked).await);
    assert!(matches!(error.failure, CommitFailure::StagedMismatch { .. }), "{error:?}");
    assert_untouched(&rig, &head, commits);
    let mut repo = rig.base_repo();
    assert_eq!(jangseung_io::checkpoint_pending::pending_excluded_files(&mut repo).await.unwrap(), vec!["studio.yaml".to_owned()], "갱신하지 않았으니 여전히 바뀐 것이다");
}

// ═════════════════════════ 순수 부품 ═════════════════════════

#[test]
fn 기대_지문_나누기는_정확히_같은_이름만_생성_파일로_본다() {
    let tracked: BTreeMap<String, String> = [("a.txt", "blob:1"), ("studio.yaml", "blob:2"), ("Studio.yaml", "blob:3"), ("studio.yaml ", "blob:4")].into_iter().map(|(file, print)| (file.to_owned(), print.to_owned())).collect();
    let (staged, excluded) = split_expected(&tracked, &["studio.yaml".to_owned()]);
    assert_eq!(excluded, vec![("studio.yaml".to_owned(), "blob:2".to_owned())]);
    assert_eq!(staged.iter().map(|(file, _)| file.as_str()).collect::<Vec<_>>(), ["Studio.yaml", "a.txt", "studio.yaml "]);
    let (staged, excluded) = split_expected(&tracked, &[]);
    assert_eq!((staged.len(), excluded.len()), (4, 0));
}

#[test]
fn 제목_규칙은_꺼_있음일_때만_끈다() {
    let project = |text: &str| jangseung_guard::js_json::parse_native(text).unwrap();
    assert!(conventional_commits(&project(r#"{"spec":{"checkpoints":{"conventionalCommits":true}}}"#)));
    assert!(!conventional_commits(&project(r#"{"spec":{"checkpoints":{"conventionalCommits":false}}}"#)));
    // 기본값이 채워지지 않은 모양은 스키마 기본값(true)이다
    for text in [r#"{}"#, r#"{"spec":{}}"#, r#"{"spec":{"checkpoints":{}}}"#, r#"{"spec":{"checkpoints":{"conventionalCommits":"no"}}}"#] {
        assert!(conventional_commits(&project(text)), "{text}");
    }
}

#[test]
fn 제목은_변경_종류를_따라_만들고_규칙을_끄면_요청_글이다() {
    let facts = facts();
    let on = CommitInput { request: "로그인 버튼을 고쳐 줘", request_is_answer: false, conventional_commits: true, facts: &facts, expected_head: None, head: "" };
    let off = CommitInput { conventional_commits: false, ..CommitInput { request: "로그인 버튼을 고쳐 줘", request_is_answer: false, conventional_commits: true, facts: &facts, expected_head: None, head: "" } };
    let changes = vec![("src/login.ts".to_owned(), "modified")];
    assert_ne!(commit_subject(&on, &changes), "요청: 로그인 버튼을 고쳐 줘");
    assert_eq!(commit_subject(&off, &changes), "요청: 로그인 버튼을 고쳐 줘");
}

// ═════════════════════════ 진짜 TS와 견준 벡터 ═════════════════════════

const VECTORS: &str = include_str!("vectors/checkpoint-commit-vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

#[test]
fn 본문과_트레일러가_진짜_ts의_체크포인트_본문과_트레일러와_글자까지_같다() {
    let table = vectors();
    let cases = table["texts"].as_array().unwrap();
    assert!(cases.len() >= 800, "{}", cases.len());
    let mut impact = 0;
    for case in cases {
        let facts = CommitFacts {
            report_json: case["reportJson"].as_str().map(str::to_owned),
            report_unserializable: false,
            checks_json: case["checksJson"].as_str().unwrap().to_owned(),
            verify_attempts: case["verifyAttempts"].as_f64().unwrap(),
            summary: case["summary"].as_str().unwrap().to_owned(),
            passed_stages: case["passedStages"].as_array().unwrap().iter().map(|stage| stage.as_str().unwrap().to_owned()).collect(),
            verify: case["verify"].as_str().map(str::to_owned),
            incomplete: case["incomplete"].as_str().map(str::to_owned),
            unguarded_writes: case["unguardedWrites"].as_bool().unwrap(),
        };
        let (body, trailers) = jangseung_server::engine::checkpoint_commit::checkpoint_texts(&facts).unwrap();
        assert_eq!(body, case["body"].as_str().unwrap(), "{case}");
        let want: Vec<String> = case["trailers"].as_array().unwrap().iter().map(|line| line.as_str().unwrap().to_owned()).collect();
        assert_eq!(trailers, want, "{case}");
        impact += want.iter().filter(|line| line.starts_with("Workflow-Impact:")).count();
    }
    assert!(impact > 0, "시험의 전제: 영향 범위 트레일러가 붙는 사례가 있다");
}

#[test]
fn 제목이_진짜_ts의_제목_줄과_같다() {
    let table = vectors();
    let cases = table["subject"].as_array().unwrap();
    assert!(cases.len() >= 200, "{}", cases.len());
    let mut conventional = 0;
    for case in cases {
        let changes: Vec<(String, &'static str)> = case["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|change| {
                let kind = match change["change"].as_str().unwrap() {
                    "added" => "added",
                    "deleted" => "deleted",
                    _ => "modified",
                };
                (change["file"].as_str().unwrap().to_owned(), kind)
            })
            .collect();
        let facts = CommitFacts { summary: case["summary"].as_str().unwrap().to_owned(), ..CommitFacts::default() };
        let input = CommitInput {
            request: case["request"].as_str().unwrap(),
            request_is_answer: case["requestIsAnswer"].as_bool().unwrap(),
            conventional_commits: case["conventionalCommits"].as_bool().unwrap(),
            facts: &facts,
            expected_head: None,
            head: "",
        };
        assert_eq!(commit_subject(&input, &changes), case["expected"].as_str().unwrap(), "{case}");
        conventional += usize::from(input.conventional_commits);
    }
    assert!(conventional > 0 && conventional < cases.len());
}
