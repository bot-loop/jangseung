//! `close_revert`의 단계 순서·판정 시험(H6a-2, ADR-298). 효과는 호출을 기록하는 가짜다. 진짜 git과의 시험은 tests/engine_close_revert.rs, 진짜 TS와의 견줌은 tests/close_revert_vectors.rs가 한다.
use std::collections::VecDeque;
use std::sync::Mutex;

use super::*;

fn head(sha: &str, branch: Option<&str>) -> Result<HeadState, String> {
    Ok(HeadState { head: sha.to_owned(), branch: branch.map(str::to_owned) })
}

fn outcome(files: &[&str], patch: &str, backup: Option<Value>) -> RestoreOutcome {
    RestoreOutcome { files: files.iter().map(|file| (*file).to_owned()).collect(), patch: patch.to_owned(), backup }
}

fn memory(sha: &str) -> GitMemory {
    GitMemory { branch: "main".to_owned(), last_checkpoint: sha.to_owned(), origin_url: None }
}

struct Fake {
    log: Mutex<Vec<String>>,
    memory: Mutex<Option<GitMemory>>,
    last_sha: Result<String, String>,
    /// `head_state` 호출마다 하나씩 꺼낸다. 다 쓰면 마지막 것을 되풀이한다
    heads: Mutex<VecDeque<Result<HeadState, String>>>,
    last_head: Mutex<Option<Result<HeadState, String>>>,
    restores: Mutex<VecDeque<Result<RestoreOutcome, String>>>,
    pending: Result<Vec<String>, String>,
    commit: Result<Option<Value>, String>,
    discard: Result<RestoreOutcome, String>,
    ignored: Result<Vec<String>, String>,
    record_docs: Result<(), String>,
    reload_ok: bool,
    ancestor: bool,
    uncommit: Result<u64, String>,
    /// 바뀐 파일 수 기억 버리기(`invalidate`·`refresh`)도 기록에 남긴다(#1895). 끄면 기존 순서 시험이 그대로다
    track_pending: bool,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            log: Mutex::new(Vec::new()),
            memory: Mutex::new(Some(memory("cp1"))),
            last_sha: Ok("cp1".to_owned()),
            heads: Mutex::new(VecDeque::from([head("cp1", Some("main"))])),
            last_head: Mutex::new(None),
            restores: Mutex::new(VecDeque::new()),
            pending: Ok(Vec::new()),
            commit: Ok(None),
            discard: Ok(outcome(&["a.txt"], "patch-1", None)),
            ignored: Ok(Vec::new()),
            record_docs: Ok(()),
            reload_ok: true,
            ancestor: false,
            uncommit: Ok(0),
            track_pending: false,
        }
    }

    fn heads(self, list: Vec<Result<HeadState, String>>) -> Fake {
        *self.heads.lock().unwrap() = VecDeque::from(list);
        self
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn push(&self, line: String) {
        self.log.lock().unwrap().push(line);
    }
}

impl RevertEffects for Fake {
    fn git_memory(&self) -> Option<GitMemory> {
        self.memory.lock().unwrap().clone()
    }
    fn last_checkpoint_sha(&self) -> Result<String, String> {
        self.last_sha.clone()
    }
    fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>> {
        self.push("head_state".to_owned());
        let next = {
            let mut queue = self.heads.lock().unwrap();
            let mut last = self.last_head.lock().unwrap();
            match queue.pop_front() {
                Some(item) => {
                    *last = Some(item.clone());
                    item
                }
                None => last.clone().expect("head_state를 한 번도 준비하지 않았습니다"),
            }
        };
        Box::pin(async move { next })
    }
    fn restore_remembered_head(&self, remembered: &GitMemory) -> BoxFut<'_, Result<RestoreOutcome, String>> {
        self.push(format!("restore:{}/{}", remembered.branch, remembered.last_checkpoint));
        let next = self.restores.lock().unwrap().pop_front().unwrap_or_else(|| Err("restore를 준비하지 않았습니다".to_owned()));
        Box::pin(async move { next })
    }
    fn is_ancestor<'a>(&'a self, _ancestor: &'a str, _descendant: &'a str) -> BoxFut<'a, bool> {
        let answer = self.ancestor;
        Box::pin(async move { answer })
    }
    fn uncommit_to<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<u64, String>> {
        self.push(format!("uncommit:{sha}"));
        let answer = self.uncommit.clone();
        Box::pin(async move { answer })
    }
    fn push_note(&self, note: &str) {
        self.push(format!("note:{note}"));
    }
    fn pending_files(&self) -> BoxFut<'_, Result<Vec<String>, String>> {
        self.push("pending".to_owned());
        let answer = self.pending.clone();
        Box::pin(async move { answer })
    }
    fn commit_docs(&self, paths: &[String], expected_head: &str) -> BoxFut<'_, Result<Option<Value>, String>> {
        self.push(format!("commit_docs:{}@{expected_head}", paths.join(",")));
        let answer = self.commit.clone();
        Box::pin(async move { answer })
    }
    fn discard(&self) -> BoxFut<'_, Result<RestoreOutcome, String>> {
        self.push("discard".to_owned());
        let answer = self.discard.clone();
        Box::pin(async move { answer })
    }
    fn ignored_changed_since(&self, sha: &str) -> BoxFut<'_, Result<Vec<String>, String>> {
        self.push(format!("ignored:{sha}"));
        let answer = self.ignored.clone();
        Box::pin(async move { answer })
    }
    fn notice(&self, text: &str) {
        self.push(format!("notice:{text}"));
    }
    fn record_docs_checkpoint(&self, checkpoint: &Value) -> Result<(), String> {
        self.push(format!("docs_checkpoint:{}", checkpoint["sha"].as_str().unwrap_or("?")));
        self.record_docs.clone()
    }
    fn remember_git<'a>(&'a self, head: Option<&'a str>, branch: Option<&'a str>, created: Option<&'a str>) -> BoxFut<'a, ()> {
        self.push(format!("remember:{}/{}/{}", head.unwrap_or("-"), branch.unwrap_or("-"), created.unwrap_or("-")));
        if let (Some(head), Some(branch)) = (head, branch) {
            *self.memory.lock().unwrap() = Some(GitMemory { branch: branch.to_owned(), last_checkpoint: created.unwrap_or(head).to_owned(), origin_url: None });
        }
        Box::pin(async {})
    }
    fn reload_project(&self) -> BoxFut<'_, bool> {
        self.push("reload".to_owned());
        let ok = self.reload_ok;
        Box::pin(async move { ok })
    }
    fn invalidate_pending(&self) {
        if self.track_pending {
            self.push("invalidate".to_owned());
        }
    }
    fn refresh_pending(&self) -> BoxFut<'_, ()> {
        if self.track_pending {
            self.push("refresh".to_owned());
        }
        Box::pin(async {})
    }
}

fn docs_checkpoint(sha: &str, files: &[&str]) -> Value {
    json!({ "sha": sha, "shortSha": &sha[..sha.len().min(7)], "message": "지키기", "files": files })
}

async fn run(fx: &Fake) -> Result<Reverted, String> {
    revert_run(fx, &RevertOptions::default()).await
}

// ───────────────────────── 순서 ─────────────────────────

#[tokio::test]
async fn 문서가_없으면_맞추기_문서_확인_버리기_알림_둘째_맞추기_순서다() {
    let fx = Fake::new();
    let done = run(&fx).await.unwrap();
    assert_eq!(fx.log(), ["head_state", "pending", "discard", "ignored:cp1", "head_state"]);
    assert_eq!(done.files, ["a.txt"]);
    assert_eq!(done.patch, "patch-1");
    assert_eq!(done.backup, None);
    assert!(done.kept_docs.is_empty());
    assert!(!done.database_touched);
    assert_eq!(done.next, RevertTail::RestartServices);
}

#[tokio::test]
async fn 문서가_있으면_지키고_버리고_기록하고_그_체크포인트를_기억한_뒤_둘째_맞추기를_한다() {
    let mut fx = Fake::new().heads(vec![head("cp1", Some("main")), head("d1", Some("main")), head("d1", Some("main"))]);
    fx.pending = Ok(vec!["docs/a.md".to_owned(), "src/x.ts".to_owned()]);
    fx.commit = Ok(Some(docs_checkpoint("d1", &["docs/a.md"])));
    let done = run(&fx).await.unwrap();
    assert_eq!(
        fx.log(),
        [
            "head_state",
            "pending",
            "commit_docs:docs/a.md@cp1",
            "discard",
            "ignored:cp1",
            "docs_checkpoint:d1",
            // 지금 HEAD를 읽되 기억하는 것은 방금 만든 문서 체크포인트다
            "head_state",
            "remember:d1/main/d1",
            "head_state",
        ]
    );
    assert_eq!(done.kept_docs, ["docs/a.md"]);
}

#[tokio::test]
async fn 무시된_파일_알림의_기준은_문서를_지키기_전의_마지막_체크포인트다() {
    let mut fx = Fake::new().heads(vec![head("cp1", Some("main")), head("d1", Some("main"))]);
    fx.pending = Ok(vec!["docs/a.md".to_owned()]);
    fx.commit = Ok(Some(docs_checkpoint("d1", &["docs/a.md"])));
    run(&fx).await.unwrap();
    assert!(fx.log().contains(&"ignored:cp1".to_owned()), "{:?}", fx.log());
    assert!(!fx.log().iter().any(|line| line == "ignored:d1"));
}

#[tokio::test]
async fn 읽기만_요청의_위반은_문서를_지키지_않고_보관본만_남기고_버린다() {
    let mut fx = Fake::new();
    fx.pending = Ok(vec!["docs/a.md".to_owned()]);
    let done = revert_run(&fx, &RevertOptions { read_only: true, ..RevertOptions::default() }).await.unwrap();
    assert_eq!(fx.log(), ["head_state", "discard", "ignored:cp1", "head_state"], "읽기만 위반은 바뀐 문서를 읽지도 커밋하지도 않는다");
    assert!(done.kept_docs.is_empty());
}

#[tokio::test]
async fn 문서_커밋_뒤_기억하기는_분리된_head나_읽기_실패면_기억하지_않고_알린다() {
    // HEAD를 읽지 못함: 기억하지 않는다(코어가 거른다). 인자는 None으로 간다
    let mut fx = Fake::new().heads(vec![head("cp1", Some("main")), Err("읽지 못함".to_owned()), head("cp1", Some("main"))]);
    fx.pending = Ok(vec!["docs/a.md".to_owned()]);
    fx.commit = Ok(Some(docs_checkpoint("d1", &["docs/a.md"])));
    // 기억이 그대로(cp1)이고 HEAD도 cp1이라 둘째 맞추기는 같음
    run(&fx).await.unwrap();
    assert!(fx.log().contains(&"remember:-/-/d1".to_owned()), "{:?}", fx.log());
}

// ───────────────────────── 맞추기 ─────────────────────────

#[tokio::test]
async fn 기억이_없으면_맞추지_않고_문서도_지키지_않고_알린다() {
    let mut fx = Fake::new();
    *fx.memory.lock().unwrap() = None;
    fx.pending = Ok(vec!["docs/a.md".to_owned(), "src/x.ts".to_owned()]);
    let done = run(&fx).await.unwrap();
    assert_eq!(fx.log(), ["pending", "discard", &format!("notice:{DOCS_KEPT_NO_MEMORY_NOTICE}"), "ignored:cp1"], "기억이 없으면 HEAD가 어디인지 모른다: 열지 않는다. 둘째 맞추기도 없다");
    assert!(done.kept_docs.is_empty());
}

#[tokio::test]
async fn 다른_브랜치면_보관본을_남기고_되돌린_결과로_끝낸다_문서도_버리기도_둘째_맞추기도_없다() {
    let backup = json!({ "id": "b1" });
    let fx = Fake::new().heads(vec![head("x9", Some("other")), head("cp1", Some("main"))]);
    fx.restores.lock().unwrap().push_back(Ok(outcome(&["z.txt", "a.txt"], "restored-patch", Some(backup.clone()))));
    let done = run(&fx).await.unwrap();
    assert_eq!(fx.log(), ["head_state", "restore:main/cp1", "head_state", "ignored:cp1"]);
    assert_eq!(done.files, ["z.txt", "a.txt"], "맞추기가 낸 목록 그대로(순서를 다시 정하지 않는다)");
    assert_eq!(done.patch, "restored-patch");
    assert_eq!(done.backup, Some(backup));
}

#[tokio::test]
async fn 같은_브랜치에서_head만_다르면_조상을_읽지_않고_되돌린다() {
    let fx = Fake::new().heads(vec![head("x9", Some("main")), head("cp1", Some("main"))]);
    fx.restores.lock().unwrap().push_back(Ok(outcome(&["a.txt"], "", None)));
    run(&fx).await.unwrap();
    assert!(fx.log().contains(&"restore:main/cp1".to_owned()), "{:?}", fx.log());
}

#[tokio::test]
async fn 분리된_head도_되돌린다() {
    let fx = Fake::new().heads(vec![head("x9", None), head("cp1", Some("main"))]);
    fx.restores.lock().unwrap().push_back(Ok(outcome(&["a.txt"], "", None)));
    run(&fx).await.unwrap();
    assert_eq!(fx.log()[1], "restore:main/cp1");
}

#[tokio::test]
async fn 되돌리기가_실패하면_그_오류로_끝나고_문서도_버리기도_하지_않는다() {
    let fx = Fake::new().heads(vec![head("x9", Some("other"))]);
    fx.restores.lock().unwrap().push_back(Err("보관본을 쓰지 못했습니다".to_owned()));
    let error = run(&fx).await.unwrap_err();
    assert_eq!(error, "보관본을 쓰지 못했습니다");
    assert_eq!(fx.log(), ["head_state", "restore:main/cp1"], "되돌리지 못했으면 아무것도 지우지 않는다");
}

#[tokio::test]
async fn 되돌린_뒤_끝_상태가_기억과_다르거나_읽지_못하면_되돌리지_못한_것이다() {
    for (label, after) in [("다른 곳", head("x9", Some("other"))), ("읽지 못함", Err("읽기 실패".to_owned())), ("분리됨", head("cp1", None))] {
        let fx = Fake::new().heads(vec![head("x9", Some("other")), after]);
        fx.restores.lock().unwrap().push_back(Ok(outcome(&["a.txt"], "", None)));
        let error = run(&fx).await.unwrap_err();
        assert_eq!(error, "되돌린 뒤에도 HEAD·브랜치가 jangseung이 기억한 것과 다릅니다", "{label}");
        assert!(!fx.log().contains(&"discard".to_owned()), "{label}");
    }
}

#[tokio::test]
async fn 첫_head_읽기가_실패하면_그_오류로_끝난다() {
    let fx = Fake::new().heads(vec![Err("git이 없습니다".to_owned())]);
    assert_eq!(run(&fx).await.unwrap_err(), "git이 없습니다");
    assert_eq!(fx.log(), ["head_state"]);
}

#[tokio::test]
async fn 둘째_맞추기가_되돌리지_못하면_오류다_이미_버린_뒤여도_삼키지_않는다() {
    // 첫 맞추기는 같음, 버리는 사이에 끼어든 커밋으로 둘째 맞추기가 어긋난다
    let fx = Fake::new().heads(vec![head("cp1", Some("main")), head("x9", Some("main"))]);
    fx.restores.lock().unwrap().push_back(Err("되돌리지 못했습니다".to_owned()));
    let error = run(&fx).await.unwrap_err();
    assert_eq!(error, "되돌리지 못했습니다");
    assert!(fx.log().contains(&"discard".to_owned()));
}

#[tokio::test]
async fn 둘째_맞추기가_되돌리면_파일은_합집합을_utf16순으로_패치는_잇고_보관본은_둘째_것이다() {
    let second_backup = json!({ "id": "b2" });
    let mut fx = Fake::new().heads(vec![head("cp1", Some("main")), head("x9", Some("main")), head("cp1", Some("main"))]);
    fx.discard = Ok(outcome(&["b", "～"], "first;", Some(json!({ "id": "b1" }))));
    fx.restores.lock().unwrap().push_back(Ok(outcome(&["😀", "a", "b"], "second", Some(second_backup.clone()))));
    let done = run(&fx).await.unwrap();
    // UTF-16 코드 단위 순서: U+D83D(😀의 앞 절반)가 U+FF5E(～)보다 앞이다. 바이트 순서와 다르다
    assert_eq!(done.files, ["a", "b", "😀", "～"]);
    assert_eq!(done.patch, "first;second");
    assert_eq!(done.backup, Some(second_backup));
}

#[tokio::test]
async fn 둘째_맞추기의_보관본이_없으면_첫_보관본을_둔다() {
    let mut fx = Fake::new().heads(vec![head("cp1", Some("main")), head("x9", Some("main")), head("cp1", Some("main"))]);
    fx.discard = Ok(outcome(&["b"], "p", Some(json!({ "id": "b1" }))));
    fx.restores.lock().unwrap().push_back(Ok(outcome(&["c"], "q", None)));
    let done = run(&fx).await.unwrap();
    assert_eq!(done.backup, Some(json!({ "id": "b1" })));
    assert_eq!(done.files, ["b", "c"]);
}

// ───────────────────────── 문서 지키기 ─────────────────────────

#[tokio::test]
async fn 요구사항_문서만_뺀다_나머지_문서는_지킨다() {
    let mut fx = Fake::new().heads(vec![head("cp1", Some("main")), head("d1", Some("main"))]);
    fx.pending = Ok(vec!["docs/a.md".to_owned(), "docs/requirements.md".to_owned(), "docs/requirements-notes.md".to_owned(), "README.md".to_owned(), "src/x.ts".to_owned()]);
    fx.commit = Ok(Some(docs_checkpoint("d1", &["README.md", "docs/a.md", "docs/requirements-notes.md"])));
    let done = run(&fx).await.unwrap();
    let log = fx.log();
    assert!(log.contains(&"commit_docs:docs/a.md,docs/requirements-notes.md,README.md@cp1".to_owned()), "{log:?}");
    let discard_at = log.iter().position(|line| line == "discard").unwrap();
    let notice_at = log.iter().position(|line| line == &format!("notice:{REQUIREMENTS_KEPT_NOTICE}")).expect("알림");
    let ignored_at = log.iter().position(|line| line.starts_with("ignored:")).unwrap();
    assert!(discard_at < notice_at && notice_at < ignored_at, "알림은 버린 뒤, 무시된 파일 알림 앞이다(Node의 검증 기록 알림 자리): {log:?}");
    assert_eq!(done.kept_docs, ["README.md", "docs/a.md", "docs/requirements-notes.md"]);
}

#[tokio::test]
async fn 요구사항_문서만_바뀌었으면_커밋하지_않고_알린다() {
    let mut fx = Fake::new();
    fx.pending = Ok(vec!["docs/requirements.md".to_owned(), "src/x.ts".to_owned()]);
    let done = run(&fx).await.unwrap();
    assert!(!fx.log().iter().any(|line| line.starts_with("commit_docs") || line.starts_with("docs_checkpoint")), "{:?}", fx.log());
    assert!(fx.log().contains(&format!("notice:{REQUIREMENTS_KEPT_NOTICE}")));
    assert!(done.kept_docs.is_empty());
}

#[tokio::test]
async fn 요구사항_문서의_다른_이름_꼴도_뺀다_막는_쪽은_넓게_맞춘다() {
    // 대소문자·유니코드 정규화(전각)·보이지 않는 문자·끝의 점·`./`·역슬래시. 문서 경로(여는 쪽)로 인정되는 꼴만 추려 시험한다
    let variants = ["docs/Requirements.md", "docs/REQUIREMENTS.MD", "docs/requirements.md.", "docs/requirements.md\u{200b}", "docs/./requirements.md", "docs/requirements.md ", "docs\\requirements.md", "docs/ｒequirements.md"];
    for variant in variants {
        let mut fx = Fake::new();
        fx.pending = Ok(vec![variant.to_owned(), "docs/ok.md".to_owned()]);
        fx.commit = Ok(Some(docs_checkpoint("d1", &["docs/ok.md"])));
        let fx = fx.heads(vec![head("cp1", Some("main")), head("d1", Some("main"))]);
        run(&fx).await.unwrap();
        let committed: Vec<String> = fx.log().into_iter().filter(|line| line.starts_with("commit_docs")).collect();
        assert_eq!(committed, ["commit_docs:docs/ok.md@cp1"], "{variant:?}가 문서 체크포인트로 갔다");
        assert!(fx.log().contains(&format!("notice:{REQUIREMENTS_KEPT_NOTICE}")), "{variant:?}");
    }
}

#[tokio::test]
async fn 문서_경로가_아닌_꼴은_커밋_대상에_넣지_않는다() {
    let mut fx = Fake::new().heads(vec![head("cp1", Some("main")), head("d1", Some("main"))]);
    // 정확히 같은 모양만 문서다: 폴더 아래 .md, 다른 폴더의 .md, 줄바꿈이 든 이름은 문서가 아니다
    fx.pending = Ok(vec!["docs/a.md".to_owned(), "src/readme.md".to_owned(), "docs/b\nc.md".to_owned(), ".md".to_owned(), "docs/".to_owned(), "x.MD".to_owned()]);
    fx.commit = Ok(Some(docs_checkpoint("d1", &["docs/a.md"])));
    run(&fx).await.unwrap();
    assert!(fx.log().contains(&"commit_docs:docs/a.md@cp1".to_owned()), "{:?}", fx.log());
}

#[tokio::test]
async fn 문서_커밋이_실패하면_버리지_않고_그_오류로_끝난다() {
    let mut fx = Fake::new();
    fx.pending = Ok(vec!["docs/a.md".to_owned()]);
    fx.commit = Err("HEAD가 움직였습니다".to_owned());
    assert_eq!(run(&fx).await.unwrap_err(), "HEAD가 움직였습니다");
    assert!(!fx.log().contains(&"discard".to_owned()));
}

#[tokio::test]
async fn 바뀐_파일_목록을_읽지_못하면_버리지_않는다() {
    let mut fx = Fake::new();
    fx.pending = Err("중첩 저장소가 있습니다".to_owned());
    assert_eq!(run(&fx).await.unwrap_err(), "중첩 저장소가 있습니다");
    assert_eq!(fx.log(), ["head_state", "pending"]);
}

#[tokio::test]
async fn 문서_커밋이_없음을_돌려주면_기록도_기억도_하지_않는다() {
    let mut fx = Fake::new();
    fx.pending = Ok(vec!["docs/a.md".to_owned()]);
    fx.commit = Ok(None);
    let done = run(&fx).await.unwrap();
    assert!(!fx.log().iter().any(|line| line.starts_with("docs_checkpoint") || line.starts_with("remember")), "{:?}", fx.log());
    assert!(done.kept_docs.is_empty());
}

#[tokio::test]
async fn 문서_체크포인트에_sha가_없으면_오류다() {
    let mut fx = Fake::new();
    fx.pending = Ok(vec!["docs/a.md".to_owned()]);
    fx.commit = Ok(Some(json!({ "files": ["docs/a.md"] })));
    assert!(run(&fx).await.unwrap_err().contains("sha"));
}

#[tokio::test]
async fn 문서_체크포인트를_기록하지_못하면_오류다() {
    let mut fx = Fake::new();
    fx.pending = Ok(vec!["docs/a.md".to_owned()]);
    fx.commit = Ok(Some(docs_checkpoint("d1", &["docs/a.md"])));
    fx.record_docs = Err("기록 실패".to_owned());
    assert_eq!(run(&fx).await.unwrap_err(), "기록 실패");
}

// ───────────────────────── 버리기·알림 ─────────────────────────

#[tokio::test]
async fn 버리기가_실패하면_그_오류로_끝나고_뒤_단계는_없다() {
    let mut fx = Fake::new();
    fx.discard = Err("보관본을 쓰지 못했습니다".to_owned());
    assert_eq!(run(&fx).await.unwrap_err(), "보관본을 쓰지 못했습니다");
    assert_eq!(fx.log(), ["head_state", "pending", "discard"]);
}

#[tokio::test]
async fn 무시된_파일_목록을_읽지_못하면_알림만_생략하고_계속한다() {
    let mut fx = Fake::new();
    fx.ignored = Err("읽기 실패".to_owned());
    let done = run(&fx).await.unwrap();
    assert!(!fx.log().iter().any(|line| line.starts_with("notice:")));
    assert_eq!(done.files, ["a.txt"]);
}

#[tokio::test]
async fn 무시된_파일_알림은_스무_개까지_보이고_나머지는_개수로_적는다() {
    let mut fx = Fake::new();
    fx.ignored = Ok((1..=3).map(|n| format!("f{n}.log")).collect());
    run(&fx).await.unwrap();
    assert!(fx.log().contains(&format!("notice:{IGNORED_NOTICE}: f1.log, f2.log, f3.log")), "{:?}", fx.log());

    let mut fx = Fake::new();
    fx.ignored = Ok((1..=21).map(|n| format!("f{n}")).collect());
    run(&fx).await.unwrap();
    let shown: Vec<String> = (1..=20).map(|n| format!("f{n}")).collect();
    assert!(fx.log().contains(&format!("notice:{IGNORED_NOTICE}: {} 외 1개", shown.join(", "))), "{:?}", fx.log());

    let mut fx = Fake::new();
    fx.ignored = Ok((1..=20).map(|n| format!("f{n}")).collect());
    run(&fx).await.unwrap();
    assert!(!fx.log().iter().any(|line| line.contains("외 ")), "스무 개면 '외'가 붙지 않는다");
}

#[tokio::test]
async fn 기준_체크포인트를_읽지_못하면_아무것도_하지_않는다() {
    let mut fx = Fake::new();
    fx.last_sha = Err("세션 스냅샷을 읽지 못했습니다".to_owned());
    assert_eq!(run(&fx).await.unwrap_err(), "세션 스냅샷을 읽지 못했습니다");
    assert!(fx.log().is_empty(), "{:?}", fx.log());
}

// ───────────────────────── 끝 ─────────────────────────

#[tokio::test]
async fn 되돌린_파일에_studio_yaml이_있으면_다시_읽는다() {
    let mut fx = Fake::new();
    fx.discard = Ok(outcome(&["app/x.ts", "studio.yaml"], "", None));
    let done = run(&fx).await.unwrap();
    assert_eq!(fx.log().last().unwrap(), "reload");
    assert_eq!(done.next, RevertTail::RestartServices);
}

#[tokio::test]
async fn studio_yaml이_없으면_다시_읽지_않는다() {
    let mut fx = Fake::new();
    fx.discard = Ok(outcome(&["app/studio.yaml", "Studio.yaml"], "", None));
    run(&fx).await.unwrap();
    assert!(!fx.log().contains(&"reload".to_owned()), "이름은 Node처럼 정확히 같을 때만 읽는다: {:?}", fx.log());
}

#[tokio::test]
async fn 되돌린_파일도_다시_띄울_서비스도_없으면_끝이고_다시_읽지_않는다() {
    let mut fx = Fake::new();
    fx.discard = Ok(outcome(&[], "", None));
    let done = run(&fx).await.unwrap();
    assert_eq!(done.next, RevertTail::Nothing);
    assert!(!fx.log().contains(&"reload".to_owned()));
}

#[tokio::test]
async fn 파일이_없어도_다시_띄울_서비스가_있으면_끝이_아니다() {
    let mut fx = Fake::new();
    fx.discard = Ok(outcome(&[], "", None));
    let done = revert_run(&fx, &RevertOptions { also_restart: vec!["api".to_owned()], ..RevertOptions::default() }).await.unwrap();
    assert_eq!(done.next, RevertTail::RestartServices);
}

#[tokio::test]
async fn 켜지_않은_세션은_알림만_하고_studio_yaml은_그래도_다시_읽는다() {
    let mut fx = Fake::new();
    fx.discard = Ok(outcome(&["studio.yaml"], "", None));
    let done = revert_run(&fx, &RevertOptions { host_only: true, ..RevertOptions::default() }).await.unwrap();
    assert_eq!(done.next, RevertTail::HostOnlyReport);
    assert_eq!(fx.log().last().unwrap(), "reload", "Node는 host_only 알림 앞에서 project를 다시 읽는다");
}

#[tokio::test]
async fn 다시_읽지_못해도_되돌리기는_성공이다_알림은_효과가_낸다() {
    let mut fx = Fake::new();
    fx.discard = Ok(outcome(&["studio.yaml"], "", None));
    fx.reload_ok = false;
    assert!(run(&fx).await.is_ok());
}

#[tokio::test]
async fn 프로젝트_루트로_읽히는_이름과_알아볼_수_없는_이름은_문서로_지키지_않는다() {
    for odd in ["docs/..", "docs/../..", "docs/../../outside.md"] {
        let mut fx = Fake::new().heads(vec![head("cp1", Some("main")), head("d1", Some("main"))]);
        fx.pending = Ok(vec![odd.to_owned(), "docs/ok.md".to_owned()]);
        fx.commit = Ok(Some(docs_checkpoint("d1", &["docs/ok.md"])));
        run(&fx).await.unwrap();
        let committed: Vec<String> = fx.log().into_iter().filter(|line| line.starts_with("commit_docs")).collect();
        assert_eq!(committed, ["commit_docs:docs/ok.md@cp1"], "{odd:?}");
    }
}

// ───────────────────────── 풀기(H6e-4, ADR-329) ─────────────────────────

fn ahead() -> Fake {
    // 기억은 cp1, HEAD는 같은 브랜치의 c2(에이전트가 만든 커밋). 풀면 HEAD가 cp1로 돌아온다
    let mut fx = Fake::new().heads(vec![head("c2", Some("main")), head("cp1", Some("main"))]);
    fx.ancestor = true;
    fx.uncommit = Ok(1);
    fx
}

fn log_has(fx: &Fake, needle: &str) -> bool {
    fx.log().iter().any(|line| line.contains(needle))
}

#[tokio::test]
async fn 조상일_때만_풀고_푼_뒤_다시_읽어_기억과_같으면_알림과_다음_요청_글을_남긴다() {
    let fx = ahead();
    let realigned = realign_git(&fx, &memory("cp1"), true).await.unwrap();
    assert!(matches!(realigned, Realignment::Unwound(1)), "{realigned:?}");
    assert_eq!(fx.log().len(), 5, "{:?}", fx.log());
    assert_eq!(fx.log()[..2], ["head_state", "uncommit:cp1"]);
    assert_eq!(fx.log()[2], "head_state", "푼 뒤 끝 상태를 다시 읽는다");
    assert!(fx.log()[3].starts_with("notice:[jangseung] 작업 복사본에 jangseung이 만들지 않은 커밋 1개가 있어 풀었습니다."), "{:?}", fx.log());
    assert!(fx.log()[4].starts_with("note:") && fx.log()[4].ends_with("터미널에서 git commit 하지 마세요 — jangseung이 커밋합니다."), "{:?}", fx.log());
    assert!(!log_has(&fx, "restore"));
}

#[tokio::test]
async fn 풀기는_허용하지_않으면_조상이어도_보관본을_남기고_되돌린다() {
    let mut fx = ahead();
    fx.restores.lock().unwrap().push_back(Ok(outcome(&["x.txt"], "p", None)));
    fx.heads = Mutex::new(VecDeque::from([head("c2", Some("main")), head("cp1", Some("main"))]));
    let realigned = realign_git(&fx, &memory("cp1"), false).await.unwrap();
    let Realignment::Restored { which, .. } = realigned else { panic!("{realigned:?}") };
    assert_eq!(which, "기록에 jangseung이 만들지 않은 커밋이 있음");
    assert!(!log_has(&fx, "uncommit"), "{:?}", fx.log());
}

#[tokio::test]
async fn 조상이_아니면_풀지_않고_되돌린다_되감김() {
    let mut fx = ahead();
    fx.ancestor = false;
    fx.restores.lock().unwrap().push_back(Ok(outcome(&[], "", None)));
    let realigned = realign_git(&fx, &memory("cp1"), true).await.unwrap();
    let Realignment::Restored { which, .. } = realigned else { panic!("{realigned:?}") };
    assert_eq!(which, "기록이 jangseung의 체크포인트보다 뒤로 되감기거나 고쳐짐");
    assert!(!log_has(&fx, "uncommit"), "조상이 아닌 곳으로는 풀지 않는다: {:?}", fx.log());
}

#[tokio::test]
async fn 브랜치가_다르거나_분리된_head면_조상을_읽지도_풀지도_않고_되돌린다() {
    for (branch, text) in [(Some("other"), "브랜치가 other(으)로 바뀜"), (None, "HEAD가 브랜치가 아니라 커밋을 가리킴")] {
        let mut fx = Fake::new().heads(vec![head("c2", branch), head("cp1", Some("main"))]);
        fx.ancestor = true; // 조상이라고 답해도 같은 브랜치가 아니면 쓰이지 않는다
        fx.restores.lock().unwrap().push_back(Ok(outcome(&[], "", None)));
        let realigned = realign_git(&fx, &memory("cp1"), true).await.unwrap();
        let Realignment::Restored { which, .. } = realigned else { panic!("{realigned:?}") };
        assert_eq!(which, text);
        assert!(!log_has(&fx, "uncommit"), "{:?}", fx.log());
    }
}

#[tokio::test]
async fn 푼_뒤_끝_상태가_기억과_다르면_되돌리는_쪽으로_다시_맞춘다() {
    for after in [head("c3", Some("main")), head("cp1", Some("other")), Err("읽지 못함".to_owned())] {
        let mut fx = Fake::new().heads(vec![head("c2", Some("main")), after, head("cp1", Some("main"))]);
        fx.ancestor = true;
        fx.uncommit = Ok(1);
        fx.restores.lock().unwrap().push_back(Ok(outcome(&["x.txt"], "p", None)));
        let realigned = realign_git(&fx, &memory("cp1"), true).await.unwrap();
        let Realignment::Restored { which, .. } = realigned else { panic!("{realigned:?}") };
        assert_eq!(which, "맞추는 동안 작업 복사본의 Git 기록이 또 바뀜");
        assert!(!log_has(&fx, "notice:"), "받아들이지 않은 풀기는 알리지 않는다: {:?}", fx.log());
    }
}

#[tokio::test]
async fn 되돌린_뒤에도_기억과_다르거나_읽지_못하면_되돌리지_못한_것이다() {
    for after in [head("zz", Some("main")), Err("읽지 못함".to_owned())] {
        let fx = Fake::new().heads(vec![head("c2", Some("other")), after]);
        fx.restores.lock().unwrap().push_back(Ok(outcome(&[], "", None)));
        let realigned = realign_git(&fx, &memory("cp1"), true).await.unwrap();
        assert!(matches!(realigned, Realignment::Unrestorable { .. }), "{realigned:?}");
    }
    // 되돌리기 자체가 실패해도 같다
    let fx = Fake::new().heads(vec![head("c2", Some("other"))]);
    fx.restores.lock().unwrap().push_back(Err("보관본을 쓰지 못함".to_owned()));
    assert!(matches!(realign_git(&fx, &memory("cp1"), true).await.unwrap(), Realignment::Unrestorable { error, .. } if error == "보관본을 쓰지 못함"));
}

#[tokio::test]
async fn 푸는_데_실패하면_오류로_끝나고_되돌리기도_하지_않는다() {
    let mut fx = ahead();
    fx.uncommit = Err("index.lock".to_owned());
    assert_eq!(realign_git(&fx, &memory("cp1"), true).await.unwrap_err(), "index.lock");
    assert!(!log_has(&fx, "restore") && !log_has(&fx, "notice:"), "{:?}", fx.log());
}

#[tokio::test]
async fn head를_읽지_못하면_오류다() {
    let fx = Fake::new().heads(vec![Err("읽지 못함".to_owned())]);
    assert_eq!(realign_git(&fx, &memory("cp1"), true).await.unwrap_err(), "읽지 못함");
}

#[tokio::test]
async fn 되돌리기는_조상이어도_풀지_않는다() {
    // 되돌리기(`revert_run`)는 `allow_unwind:false`다. 에이전트가 만든 커밋 위에서도 보관본을 남기고 기억한 체크포인트로 되돌린다
    let mut fx = Fake::new().heads(vec![head("c2", Some("main")), head("cp1", Some("main")), head("cp1", Some("main")), head("cp1", Some("main"))]);
    fx.ancestor = true;
    fx.restores.lock().unwrap().push_back(Ok(outcome(&["x.txt"], "p", None)));
    run(&fx).await.unwrap();
    assert!(!log_has(&fx, "uncommit"), "{:?}", fx.log());
}

#[tokio::test]
async fn 열기_앞_맞추기는_풀고_알리며_기억이_없으면_건너뛴다() {
    let fx = ahead();
    realign_before_run(&fx).await.unwrap();
    assert!(log_has(&fx, "uncommit:cp1"));
    assert!(fx.log().iter().any(|line| line.starts_with("note:") && line.contains("터미널에서 git commit 하지 마세요")), "{:?}", fx.log());

    let none = Fake::new();
    *none.memory.lock().unwrap() = None;
    realign_before_run(&none).await.unwrap();
    assert!(none.log().is_empty(), "{:?}", none.log());
}

#[tokio::test]
async fn 열기_앞_맞추기는_되돌렸으면_알림과_글을_남기고_되돌리지_못하면_오류다() {
    let fx = Fake::new().heads(vec![head("c2", Some("other")), head("cp1", Some("main"))]);
    fx.restores.lock().unwrap().push_back(Ok(outcome(&["x.txt"], "p", Some(json!({ "id": "backup-0000001" })))));
    realign_before_run(&fx).await.unwrap();
    let notices: Vec<_> = fx.log().into_iter().filter(|line| line.starts_with("notice:") || line.starts_with("note:")).collect();
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert!(notices[0].contains("브랜치가 other(으)로 바뀜") && notices[0].contains("(id: backup-0000001)"), "{notices:?}");

    let bad = Fake::new().heads(vec![head("c2", Some("other"))]);
    bad.restores.lock().unwrap().push_back(Err("실패".to_owned()));
    let error = realign_before_run(&bad).await.unwrap_err();
    assert!(error.contains("되돌리지 못했습니다: 실패"), "{error}");
}

// ───────────────────────── desk 목록의 바뀐 파일 수(#1895) ─────────────────────────

#[tokio::test]
async fn 바뀐_파일_수_기억은_버린_뒤에_버리고_문서_체크포인트를_기억하기_전에_새로_읽는다() {
    let mut fx = Fake::new().heads(vec![head("cp1", Some("main")), head("d1", Some("main")), head("d1", Some("main"))]);
    fx.pending = Ok(vec!["docs/a.md".to_owned(), "src/x.ts".to_owned()]);
    fx.commit = Ok(Some(docs_checkpoint("d1", &["docs/a.md"])));
    fx.track_pending = true;
    run(&fx).await.unwrap();
    assert_eq!(
        fx.log(),
        ["head_state", "pending", "commit_docs:docs/a.md@cp1", "discard", "invalidate", "ignored:cp1", "docs_checkpoint:d1", "refresh", "head_state", "remember:d1/main/d1", "head_state"],
        "Node: 버린 뒤 invalidate, `rememberGit`의 첫 줄에서 refresh"
    );
}

#[tokio::test]
async fn 버리기가_실패해도_바뀐_파일_수_기억은_버린다() {
    let mut fx = Fake::new();
    fx.discard = Err("보관본을 쓰지 못함".to_owned());
    fx.track_pending = true;
    assert!(run(&fx).await.is_err());
    assert_eq!(fx.log(), ["head_state", "pending", "discard", "invalidate"], "버리다 실패해도 일부 바뀌었을 수 있다");
}

#[tokio::test]
async fn 풀기와_되돌리기는_성공하든_실패하든_바뀐_파일_수_기억을_버린다() {
    let mut fx = ahead();
    fx.track_pending = true;
    realign_git(&fx, &memory("cp1"), true).await.unwrap();
    assert_eq!(fx.log()[..3], ["head_state", "uncommit:cp1", "invalidate"]);

    let mut failed = ahead();
    failed.uncommit = Err("풀지 못함".to_owned());
    failed.track_pending = true;
    assert!(realign_git(&failed, &memory("cp1"), true).await.is_err());
    assert_eq!(failed.log(), ["head_state", "uncommit:cp1", "invalidate"]);

    for restored in [Ok(outcome(&["x.txt"], "p", None)), Err("되돌리지 못함".to_owned())] {
        let mut fx = Fake::new().heads(vec![head("c2", Some("other")), head("cp1", Some("main"))]);
        fx.track_pending = true;
        fx.restores.lock().unwrap().push_back(restored);
        realign_git(&fx, &memory("cp1"), true).await.unwrap();
        assert_eq!(fx.log()[..3], ["head_state", "restore:main/cp1", "invalidate"]);
    }
}

#[tokio::test]
async fn 맞출_것이_없으면_바뀐_파일_수_기억을_건드리지_않는다() {
    let mut fx = Fake::new();
    fx.track_pending = true;
    assert!(matches!(realign_git(&fx, &memory("cp1"), true).await.unwrap(), Realignment::Same));
    assert_eq!(fx.log(), ["head_state"]);
}
