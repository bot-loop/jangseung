//! `checkpoint_save`의 순서와 실패 갈래 시험(H6d-2b, ADR-324). 효과는 호출을 기록하는 가짜다: 어떤 갈래에서 **어떤 상태 변경이 일어났고 일어나지 않았는지**를 본다.
//! 진짜 git·진짜 세션과의 시험은 `tests/engine_checkpoint_state.rs`의 "저장 본체" 절이 한다.
use std::sync::Mutex;

use super::*;
use crate::engine::checkpoint_commit::OtherFailure;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const PREV: &str = "fedcba9876543210fedcba9876543210fedcba98";
const OTHER: &str = "1111111111111111111111111111111111111111";

struct Fake {
    log: Mutex<Vec<String>>,
    commit: Mutex<Option<Result<CommitOutcome, CommitError>>>,
    head_state: Mutex<Result<HeadState, String>>,
    latest: Mutex<Result<Option<Value>, String>>,
    snapshot_head: Mutex<Result<Option<String>, String>>,
    record: Mutex<Result<(), String>>,
    /// 몇 번째 `record_checkpoint`부터 실패하는가(0이면 처음부터). `None`이면 `record` 값을 따른다
    record_fails_from: Mutex<Option<usize>>,
    records: Mutex<Vec<(String, Vec<String>, Option<Memory>)>>,
    reload: Mutex<bool>,
    screen: Mutex<Result<(), Vec<String>>>,
    stopped: bool,
    reattach: bool,
    reconciled: Mutex<Reconciled>,
    violation: Mutex<Option<String>>,
    ignored: Mutex<Result<Vec<String>, String>>,
    /// 바뀐 파일 수 다시 읽기(`refresh`)도 기록에 남긴다(#1895). 끄면 기존 순서 시험이 그대로다
    track_pending: bool,
}

impl Fake {
    fn new(commit: Result<CommitOutcome, CommitError>) -> Self {
        Fake {
            log: Mutex::new(Vec::new()),
            commit: Mutex::new(Some(commit)),
            head_state: Mutex::new(Ok(HeadState { head: SHA.to_owned(), branch: Some("main".to_owned()) })),
            latest: Mutex::new(Ok(Some(json!({"sha": SHA, "shortSha": "01234567"})))),
            snapshot_head: Mutex::new(Ok(Some(PREV.to_owned()))),
            record: Mutex::new(Ok(())),
            record_fails_from: Mutex::new(None),
            records: Mutex::new(Vec::new()),
            reload: Mutex::new(true),
            screen: Mutex::new(Ok(())),
            stopped: false,
            reattach: true,
            reconciled: Mutex::new(Reconciled { failed: false, summary: String::new() }),
            violation: Mutex::new(None),
            ignored: Mutex::new(Ok(Vec::new())),
            track_pending: false,
        }
    }

    fn push(&self, entry: &str) {
        self.log.lock().unwrap().push(entry.to_owned());
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    /// 세션 상태를 바꾸는 호출이 하나라도 있었는가(기록·알림·크기·F3·기억·되붙이기·되돌리기)
    fn mutated(&self) -> bool {
        self.log().iter().any(|entry| entry.starts_with("record") || entry.starts_with("notice") || entry.starts_with("size") || entry.starts_with("reload") || entry.starts_with("reattach") || entry.starts_with("reconcile") || entry.starts_with("merge") || entry.starts_with("note_checks"))
    }
}

impl SaveEffects for Fake {
    fn commit<'a>(&'a self, _request: &'a SaveRequest<'a>) -> BoxFut<'a, Result<CommitOutcome, CommitError>> {
        self.push("commit");
        let result = self.commit.lock().unwrap().take().expect("commit은 한 번만 부른다");
        Box::pin(async move { result })
    }
    fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>> {
        self.push("head_state");
        let result = self.head_state.lock().unwrap().clone();
        Box::pin(async move { result })
    }
    fn refresh_pending(&self) -> BoxFut<'_, ()> {
        if self.track_pending {
            self.push("refresh");
        }
        Box::pin(async {})
    }
    fn latest_checkpoint(&self) -> BoxFut<'_, Result<Option<Value>, String>> {
        self.push("list");
        let result = self.latest.lock().unwrap().clone();
        Box::pin(async move { result })
    }
    fn snapshot_head(&self) -> Result<Option<String>, String> {
        self.snapshot_head.lock().unwrap().clone()
    }
    fn record_checkpoint<'a>(&'a self, run_id: &'a str, checkpoint: &'a Value, trailers: &'a [String], memory: Option<Memory>) -> BoxFut<'a, Result<(), String>> {
        let count = self.records.lock().unwrap().len();
        self.push(&format!("record:{run_id}:{}", checkpoint["sha"].as_str().unwrap_or("?")));
        let failing = self.record_fails_from.lock().unwrap().is_some_and(|from| count >= from);
        let result = if failing { Err("기록 실패".to_owned()) } else { self.record.lock().unwrap().clone() };
        if result.is_ok() {
            self.records.lock().unwrap().push((run_id.to_owned(), trailers.to_vec(), memory));
            *self.snapshot_head.lock().unwrap() = Ok(checkpoint["sha"].as_str().map(str::to_owned));
        }
        Box::pin(async move { result })
    }
    fn ignored_changed_since<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<Vec<String>, String>> {
        self.push(&format!("ignored:{sha}"));
        let result = self.ignored.lock().unwrap().clone();
        Box::pin(async move { result })
    }
    fn notice(&self, text: &str) {
        self.push(&format!("notice:{text}"));
    }
    fn reload_project(&self) -> BoxFut<'_, bool> {
        self.push("reload");
        let result = *self.reload.lock().unwrap();
        Box::pin(async move { result })
    }
    fn screen_project(&self) -> Result<(), Vec<String>> {
        self.push("screen");
        self.screen.lock().unwrap().clone()
    }
    fn schedule_change_size(&self, sha: &str) {
        self.push(&format!("size:{sha}"));
    }
    fn schedule_merge_preview(&self, sha: &str) {
        self.push(&format!("merge:{sha}"));
    }
    fn collect_test_reports(&self, _checks: &[JsValue]) {
        self.push("collect");
    }
    fn note_gate_checks(&self, _checks: Vec<JsValue>) {
        self.push("note_checks");
    }
    fn stopped(&self) -> bool {
        self.stopped
    }
    fn reattach(&self) -> bool {
        self.push("reattach");
        self.reattach
    }
    fn reconcile_terminal_git(&self) -> BoxFut<'_, Reconciled> {
        self.push("reconcile");
        let result = self.reconciled.lock().unwrap().clone();
        Box::pin(async move { result })
    }
    fn violation(&self) -> Option<String> {
        self.push("violation");
        self.violation.lock().unwrap().clone()
    }
}

fn committed(reload: bool) -> CommitOutcome {
    CommitOutcome::Committed {
        checkpoint: json!({"sha": SHA, "shortSha": "01234567", "files": ["a.ts"]}),
        sha: SHA.to_owned(),
        committed_sha: SHA.to_owned(),
        subject: "feat: 시험".to_owned(),
        trailers: vec!["Workflow-Passed: implement".to_owned()],
        previous_head: PREV.to_owned(),
        spec_changed: reload,
        excluded_changed: Vec::new(),
        reload_project: reload,
    }
}

fn error(failure: CommitFailure, committed_sha: Option<&str>) -> CommitError {
    CommitError { failure, committed_sha: committed_sha.map(str::to_owned) }
}

fn facts() -> CommitFacts {
    CommitFacts { checks_json: "[]".to_owned(), passed_stages: vec!["implement".to_owned()], ..CommitFacts::default() }
}

async fn save(fake: &Fake) -> SaveResult {
    let facts = facts();
    let tracked = || BTreeMap::new();
    let request = SaveRequest { run_id: "run-1", request: "요청", request_is_answer: false, facts: &facts, tracked: &tracked, on_committed: None, gate_checks: Some(vec![js_check()]) };
    save_checkpoint(fake, &request).await
}

fn js_check() -> JsValue {
    jangseung_guard::js_json::object(vec![("name", Some(JsValue::str("run")))])
}

// ── 순서 ──

#[tokio::test]
async fn 커밋_뒤_순서는_기록_크기_알림_f3_그_뒤_게이트_검사_위반_판정이다() {
    let fake = Fake::new(Ok(committed(true)));
    let result = save(&fake).await;
    let SaveResult::Passed(passed) = result else { panic!("{result:?}") };
    assert_eq!(passed.after, SavedStep::Settle);
    assert_eq!(passed.checkpoint.unwrap()["sha"], SHA);
    assert_eq!(
        fake.log(),
        ["commit", "head_state", &format!("record:run-1:{SHA}"), &format!("merge:{SHA}"), &format!("size:{SHA}"), &format!("ignored:{PREV}"), "reload", "screen", "note_checks", "collect", "violation"],
        "목록·게이트 기록·기억·이벤트는 record 한 번이고, 위반 판정이 마지막이다"
    );
    // 게이트 기록은 커밋에 실제로 붙인 트레일러로, 기억은 방금 만든 커밋으로 한 번에 넘긴다
    let records = fake.records.lock().unwrap().clone();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].1, ["Workflow-Passed: implement"]);
    assert_eq!(records[0].2, Some(Memory { branch: "main".to_owned(), last_checkpoint: SHA.to_owned() }));
}

#[tokio::test]
async fn 기억할_sha는_다시_읽은_head가_아니라_방금_만든_커밋이다() {
    // 만든 직후에 끼어든 커밋이 있어도 기억은 만든 커밋이다(다음 검사가 잡는다)
    let fake = Fake::new(Ok(committed(false)));
    *fake.head_state.lock().unwrap() = Ok(HeadState { head: OTHER.to_owned(), branch: Some("dev".to_owned()) });
    let SaveResult::Passed(_) = save(&fake).await else { panic!() };
    assert_eq!(fake.records.lock().unwrap()[0].2, Some(Memory { branch: "dev".to_owned(), last_checkpoint: SHA.to_owned() }));
}

#[tokio::test]
async fn f3는_바뀐_것이_없으면_하지_않는다() {
    let fake = Fake::new(Ok(committed(false)));
    let SaveResult::Passed(_) = save(&fake).await else { panic!() };
    assert!(!fake.log().iter().any(|entry| entry == "reload" || entry == "screen"), "{:?}", fake.log());
}

#[tokio::test]
async fn 남길_변경이_없으면_기록도_크기도_게이트_검사도_없고_통과다() {
    let fake = Fake::new(Ok(CommitOutcome::NoChange { excluded_changed: vec![], refreshed: false, reload_project: false }));
    let SaveResult::Passed(passed) = save(&fake).await else { panic!() };
    assert!(passed.checkpoint.is_none());
    assert_eq!(fake.log(), ["commit", "violation"]);
}

#[tokio::test]
async fn 생성_파일만_바뀌었으면_체크포인트_없이_f3만_한다() {
    let fake = Fake::new(Ok(CommitOutcome::NoChange { excluded_changed: vec!["studio.yaml".into()], refreshed: true, reload_project: true }));
    let SaveResult::Passed(passed) = save(&fake).await else { panic!() };
    assert!(passed.checkpoint.is_none());
    assert_eq!(fake.log(), ["commit", "reload", "screen", "violation"]);
}

#[tokio::test]
async fn 다시_읽은_값이_켜기_거름에_걸리면_알리고_통과는_그대로다() {
    let fake = Fake::new(Ok(committed(true)));
    *fake.screen.lock().unwrap() = Err(vec!["databases 선언이 있습니다".to_owned()]);
    let SaveResult::Passed(_) = save(&fake).await else { panic!() };
    assert!(fake.log().iter().any(|entry| entry.starts_with("notice:studio.yaml을 다시 읽었지만") && entry.contains("databases 선언이 있습니다")), "{:?}", fake.log());
}

#[tokio::test]
async fn 다시_읽지_못했으면_거름을_보지_않는다() {
    // 못 읽으면 옛 값 그대로다(`reload_project`가 알림을 냈다). 옛 값을 거름에 또 걸지 않는다
    let fake = Fake::new(Ok(committed(true)));
    *fake.reload.lock().unwrap() = false;
    let SaveResult::Passed(_) = save(&fake).await else { panic!() };
    assert!(!fake.log().iter().any(|entry| entry == "screen"));
}

#[tokio::test]
async fn 무시된_파일_알림은_읽지_못해도_통과를_막지_않고_있으면_앞_스무_개만_알린다() {
    let fake = Fake::new(Ok(committed(false)));
    *fake.ignored.lock().unwrap() = Err("읽지 못함".to_owned());
    let SaveResult::Passed(_) = save(&fake).await else { panic!() };
    assert!(!fake.log().iter().any(|entry| entry.starts_with("notice")));

    let fake = Fake::new(Ok(committed(false)));
    *fake.ignored.lock().unwrap() = Ok((0..22).map(|i| format!("f{i}.log")).collect());
    let SaveResult::Passed(_) = save(&fake).await else { panic!() };
    let notice = fake.log().into_iter().find(|entry| entry.starts_with("notice")).unwrap();
    assert!(notice.contains("f19.log") && !notice.contains("f20.log") && notice.ends_with("외 2개"), "{notice}");
}

#[tokio::test]
async fn 저장_중_위반이_접수되었으면_체크포인트는_두고_실패_판정이다() {
    let fake = Fake::new(Ok(committed(false)));
    *fake.violation.lock().unwrap() = Some("금지 경로를 건드렸습니다".to_owned());
    let SaveResult::Passed(passed) = save(&fake).await else { panic!() };
    assert_eq!(passed.after, SavedStep::FailViolation);
    assert_eq!(passed.violation.as_deref(), Some("금지 경로를 건드렸습니다"));
    assert!(passed.checkpoint.is_some(), "체크포인트는 그대로 둔다");
    assert_eq!(fake.log().last().map(String::as_str), Some("violation"), "위반 판정은 저장이 모두 끝난 뒤 마지막에 읽는다");
}

#[tokio::test]
async fn 남길_변경이_없어도_저장_중_위반은_통과로_닫지_않는다() {
    let fake = Fake::new(Ok(CommitOutcome::NoChange { excluded_changed: vec![], refreshed: false, reload_project: false }));
    *fake.violation.lock().unwrap() = Some("위반".to_owned());
    let SaveResult::Passed(passed) = save(&fake).await else { panic!() };
    assert_eq!(passed.after, SavedStep::FailViolation);
}

// ── 커밋이 실패한 갈래: 아무 상태도 바꾸지 않는다 ──

#[tokio::test]
async fn 커밋이_실패하면_기록_알림_크기_f3_기억_어느_것도_일어나지_않는다() {
    let failures = [
        CommitFailure::Other(OtherFailure::NoGitMemory),
        CommitFailure::Other(OtherFailure::MemoryDisagrees { memory: PREV.into(), snapshot: OTHER.into() }),
        CommitFailure::Other(OtherFailure::Texts("x".into())),
        CommitFailure::Other(OtherFailure::Hook),
        CommitFailure::Other(OtherFailure::SecretsUnconfirmed),
        CommitFailure::Other(OtherFailure::Conflict(vec!["a".into()])),
        CommitFailure::Other(OtherFailure::Checkpoint("c".into())),
        CommitFailure::Other(OtherFailure::Io("i".into())),
        CommitFailure::Other(OtherFailure::Unreadable("u".into())),
    ];
    for failure in failures {
        let fake = Fake::new(Err(error(failure.clone(), None)));
        let result = save(&fake).await;
        let SaveResult::Failed(failed) = result else { panic!("{failure:?}: {result:?}") };
        assert_eq!(failed.landed, Landed::No, "{failure:?}");
        assert!(failed.committed_sha.is_none());
        assert_eq!(fake.log(), ["commit"], "{failure:?}: 커밋이 실패했는데 상태가 바뀌었다");
        assert!(!fake.mutated());
        assert!(fake.records.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn 그_밖의_실패는_되붙이지_않고_되돌리지_않고_그대로_다시_던진다() {
    let fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    let SaveResult::Failed(failed) = save(&fake).await else { panic!() };
    assert!(failed.commit_error.is_some());
    assert!(!fake.log().iter().any(|entry| entry == "reattach" || entry == "reconcile"), "{:?}", fake.log());
}

#[tokio::test]
async fn 내용이_바뀌었으면_되붙이고_돌려보낸다_기록도_되돌리기도_없다() {
    let fake = Fake::new(Err(error(CommitFailure::StagedMismatch { files: vec!["a.ts".into(), "b.ts".into()] }, None)));
    let result = save(&fake).await;
    assert_eq!(result, SaveResult::Moved { files: vec!["a.ts".into(), "b.ts".into()] });
    assert_eq!(fake.log(), ["commit", "reattach"]);
}

#[tokio::test]
async fn head가_움직였으면_되붙이고_되돌린다_되돌려_닫았으면_닫기_요약을_돌려준다() {
    let fake = Fake::new(Err(error(CommitFailure::HeadMoved { expected: PREV.into(), actual: OTHER.into() }, None)));
    *fake.reconciled.lock().unwrap() = Reconciled { failed: true, summary: "되돌렸습니다".to_owned() };
    assert_eq!(save(&fake).await, SaveResult::Closed { summary: "되돌렸습니다".to_owned() });
    assert_eq!(fake.log(), ["commit", "reattach", "reconcile"], "되붙인 뒤에 되돌린다(닫기가 붙은 실행을 닫는다)");
}

#[tokio::test]
async fn head가_움직였는데_되돌리기가_닫지_않았으면_오류를_다시_던진다_남은_체크포인트는_없다() {
    let fake = Fake::new(Err(error(CommitFailure::HeadMoved { expected: PREV.into(), actual: OTHER.into() }, None)));
    let SaveResult::Failed(failed) = save(&fake).await else { panic!() };
    assert_eq!(failed.landed, Landed::No);
    assert!(matches!(failed.commit_error.unwrap().failure, CommitFailure::HeadMoved { .. }));
    assert_eq!(fake.log(), ["commit", "reattach", "reconcile"]);
}

#[tokio::test]
async fn 커밋이_올랐다면_head_moved와_staged_mismatch도_그_갈래로_가지_않는다() {
    // 커밋이 올랐는데 되붙이고 돌려보내면 그 위에 체크포인트가 또 쌓인다. 그 밖으로 다루고 남은 체크포인트를 확인한다
    for failure in [CommitFailure::HeadMoved { expected: String::new(), actual: String::new() }, CommitFailure::StagedMismatch { files: vec![] }] {
        let fake = Fake::new(Err(error(failure.clone(), Some(SHA))));
        let result = save(&fake).await;
        let SaveResult::Failed(failed) = result else { panic!("{failure:?}: {result:?}") };
        assert_eq!(failed.committed_sha.as_deref(), Some(SHA));
        assert!(!fake.log().iter().any(|entry| entry == "reattach" || entry == "reconcile"), "{failure:?}: {:?}", fake.log());
        assert_eq!(failed.landed, Landed::Yes, "목록(list)의 첫 체크포인트가 올라간 커밋이다");
    }
}

// ── 커밋은 올랐는데 뒤 단계가 실패한 갈래: 통과로 접지 않는다 ──

#[tokio::test]
async fn 커밋이_올랐는데_목록에_적지_못하면_통과가_아니고_남은_체크포인트를_확인한다() {
    let fake = Fake::new(Ok(committed(true)));
    *fake.record_fails_from.lock().unwrap() = Some(0);
    let result = save(&fake).await;
    let SaveResult::Failed(failed) = result else { panic!("{result:?}") };
    assert_eq!(failed.committed_sha.as_deref(), Some(SHA));
    // 맞추기도 같은 기록 호출이라 또 실패한다: 남았다고 보지 않는다
    assert_eq!(failed.landed, Landed::Unknown);
    assert!(failed.landed_checkpoint.is_none());
    let log = fake.log();
    assert!(!log.iter().any(|entry| entry.starts_with("size") || entry.starts_with("merge") || entry == "reload" || entry == "note_checks" || entry == "violation"), "{log:?}");
}

#[tokio::test]
async fn 첫_기록이_실패해도_둘째_기록이_되면_남은_체크포인트로_맞추고_통과는_아니다() {
    // 일시적인 실패: 목록이 낡았다가 맞춰진다. 맞춘 결과는 `Yes`지만 저장은 통과가 아니라 다시 던지는 오류다
    let fake = Fake::new(Ok(committed(false)));
    *fake.record.lock().unwrap() = Ok(());
    *fake.record_fails_from.lock().unwrap() = None;
    // 첫 호출만 실패시키려고 `record`를 한 번 바꾼다
    let first = Mutex::new(true);
    struct Once<'a>(&'a Fake, &'a Mutex<bool>);
    impl SaveEffects for Once<'_> {
        fn commit<'a>(&'a self, request: &'a SaveRequest<'a>) -> BoxFut<'a, Result<CommitOutcome, CommitError>> {
            self.0.commit(request)
        }
        fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>> {
            self.0.head_state()
        }
        fn latest_checkpoint(&self) -> BoxFut<'_, Result<Option<Value>, String>> {
            self.0.latest_checkpoint()
        }
        fn snapshot_head(&self) -> Result<Option<String>, String> {
            self.0.snapshot_head()
        }
        fn record_checkpoint<'a>(&'a self, run_id: &'a str, checkpoint: &'a Value, trailers: &'a [String], memory: Option<Memory>) -> BoxFut<'a, Result<(), String>> {
            if std::mem::replace(&mut *self.1.lock().unwrap(), false) {
                self.0.push("record-fail");
                return Box::pin(async { Err("일시적인 실패".to_owned()) });
            }
            self.0.record_checkpoint(run_id, checkpoint, trailers, memory)
        }
        fn ignored_changed_since<'a>(&'a self, sha: &'a str) -> BoxFut<'a, Result<Vec<String>, String>> {
            self.0.ignored_changed_since(sha)
        }
        fn notice(&self, text: &str) {
            self.0.notice(text)
        }
        fn reload_project(&self) -> BoxFut<'_, bool> {
            self.0.reload_project()
        }
        fn screen_project(&self) -> Result<(), Vec<String>> {
            self.0.screen_project()
        }
        fn schedule_change_size(&self, sha: &str) {
            self.0.schedule_change_size(sha)
        }
        fn note_gate_checks(&self, checks: Vec<JsValue>) {
            self.0.note_gate_checks(checks)
        }
        fn stopped(&self) -> bool {
            self.0.stopped()
        }
        fn reattach(&self) -> bool {
            self.0.reattach()
        }
        fn reconcile_terminal_git(&self) -> BoxFut<'_, Reconciled> {
            self.0.reconcile_terminal_git()
        }
        fn violation(&self) -> Option<String> {
            self.0.violation()
        }
    }
    let wrapped = Once(&fake, &first);
    let facts = facts();
    let tracked = || BTreeMap::new();
    let request = SaveRequest { run_id: "run-1", request: "요청", request_is_answer: false, facts: &facts, tracked: &tracked, on_committed: None, gate_checks: None };
    let result = save_checkpoint(&wrapped, &request).await;
    let SaveResult::Failed(failed) = result else { panic!("{result:?}") };
    assert_eq!(failed.landed, Landed::Yes);
    assert_eq!(failed.landed_checkpoint.unwrap()["sha"], SHA);
    // 맞출 때의 기록은 게이트 기록에 적지 않는다(트레일러 없음)와 기억을 함께 넘긴다
    let records = fake.records.lock().unwrap().clone();
    assert_eq!(records.len(), 1);
    assert!(records[0].1.is_empty());
    assert_eq!(records[0].2, Some(Memory { branch: "main".to_owned(), last_checkpoint: SHA.to_owned() }));
}

#[tokio::test]
async fn git_기억을_정하지_못하면_목록은_적고_통과가_아니다() {
    for state in [Err("읽지 못함".to_owned()), Ok(HeadState { head: SHA.to_owned(), branch: None }), Ok(HeadState { head: String::new(), branch: Some("main".to_owned()) })] {
        let fake = Fake::new(Ok(committed(true)));
        *fake.head_state.lock().unwrap() = state.clone();
        let result = save(&fake).await;
        let SaveResult::Failed(failed) = result else { panic!("{state:?}: {result:?}") };
        assert_eq!(failed.committed_sha.as_deref(), Some(SHA));
        assert_eq!(failed.landed, Landed::Yes, "{state:?}: 목록에는 적었고 HEAD도 그 커밋이다");
        // 기억 없이 기록했다(두 기억을 어긋나게 만들 기억은 넘기지 않는다)
        assert_eq!(fake.records.lock().unwrap()[0].2, None);
        assert!(!fake.log().iter().any(|entry| entry.starts_with("size") || entry == "reload" || entry == "violation"), "{:?}", fake.log());
    }
}

// ── landed_checkpoint ──

fn latest(sha: &str) -> Result<Option<Value>, String> {
    Ok(Some(json!({"sha": sha, "shortSha": &sha[..8.min(sha.len())]})))
}

#[tokio::test]
async fn 커밋하지_않았거나_멈춘_세션이면_읽지도_않는다() {
    let fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    assert_eq!(landed_checkpoint(&fake, "r", None).await.state, Landed::No);
    assert!(fake.log().is_empty());
    let mut stopped = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    stopped.stopped = true;
    assert_eq!(landed_checkpoint(&stopped, "r", Some(SHA)).await.state, Landed::No);
    assert!(stopped.log().is_empty());
}

#[tokio::test]
async fn 목록을_읽지_못했거나_모양이_틀리면_모르는_것이다() {
    for latest_value in [Err("읽지 못함".to_owned()), latest("abc"), latest(&SHA.to_uppercase()), Ok(Some(json!({"shortSha": "x"}))), Ok(Some(json!({"sha": 7})))] {
        let fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
        *fake.latest.lock().unwrap() = latest_value.clone();
        let landed = landed_checkpoint(&fake, "r", Some(SHA)).await;
        assert_eq!(landed.state, Landed::Unknown, "{latest_value:?}");
        assert!(landed.checkpoint.is_none());
        assert!(fake.records.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn 목록이_비었거나_다른_커밋이_위에_있으면_없다() {
    for latest_value in [Ok(None), latest(OTHER)] {
        let fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
        *fake.latest.lock().unwrap() = latest_value.clone();
        let landed = landed_checkpoint(&fake, "r", Some(SHA)).await;
        assert_eq!(landed.state, Landed::No, "{latest_value:?}");
        assert!(fake.records.lock().unwrap().is_empty(), "남지 않은 체크포인트를 목록에 적지 않는다");
    }
}

#[tokio::test]
async fn 목록이_이미_맞으면_다시_적지_않는다() {
    let fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    *fake.snapshot_head.lock().unwrap() = Ok(Some(SHA.to_owned()));
    let landed = landed_checkpoint(&fake, "r", Some(SHA)).await;
    assert_eq!(landed.state, Landed::Yes);
    assert_eq!(fake.log(), ["list"]);
}

#[tokio::test]
async fn 목록이_낡았으면_기억과_함께_맞추고_알림_자리를_부른다() {
    let fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    let landed = landed_checkpoint(&fake, "run-9", Some(SHA)).await;
    assert_eq!(landed.state, Landed::Yes);
    assert_eq!(fake.log(), ["list", "head_state", &format!("record:run-9:{SHA}"), &format!("merge:{SHA}"), &format!("size:{SHA}")]);
}

#[tokio::test]
async fn 맞추다_기억을_정하지_못하거나_기록이_실패하면_모르는_것이고_아무것도_적지_않는다() {
    let fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    *fake.head_state.lock().unwrap() = Err("읽지 못함".to_owned());
    assert_eq!(landed_checkpoint(&fake, "r", Some(SHA)).await.state, Landed::Unknown);
    assert!(fake.records.lock().unwrap().is_empty());
    assert!(!fake.log().iter().any(|entry| entry.starts_with("record")), "기억을 정하지 못하면 기록하지도 않는다: {:?}", fake.log());

    let fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    *fake.record_fails_from.lock().unwrap() = Some(0);
    assert_eq!(landed_checkpoint(&fake, "r", Some(SHA)).await.state, Landed::Unknown);
    assert!(!fake.log().iter().any(|entry| entry.starts_with("size")));

    let fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    *fake.snapshot_head.lock().unwrap() = Err("읽지 못함".to_owned());
    assert_eq!(landed_checkpoint(&fake, "r", Some(SHA)).await.state, Landed::Unknown);
}

// ── desk 목록의 바뀐 파일 수(#1895) ──

#[tokio::test]
async fn 커밋이_오르면_기억하기_전에_바뀐_파일_수를_새로_읽는다() {
    let mut fake = Fake::new(Ok(committed(false)));
    fake.track_pending = true;
    let result = save(&fake).await;
    assert!(matches!(result, SaveResult::Passed(_)), "{result:?}");
    assert_eq!(fake.log()[..4], ["commit", "refresh", "head_state", &format!("record:run-1:{SHA}")], "Node `rememberGit`의 첫 줄과 같은 자리: 체크포인트 이벤트보다 앞이다");
}

#[tokio::test]
async fn 남길_변경이_없거나_커밋이_실패하면_바뀐_파일_수를_다시_읽지_않는다() {
    let mut fake = Fake::new(Ok(CommitOutcome::NoChange { excluded_changed: vec![], refreshed: false, reload_project: false }));
    fake.track_pending = true;
    save(&fake).await;
    assert!(!fake.log().iter().any(|entry| entry == "refresh"), "{:?}", fake.log());

    let mut failed = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    failed.track_pending = true;
    save(&failed).await;
    assert!(!failed.log().iter().any(|entry| entry == "refresh"), "{:?}", failed.log());
}

#[tokio::test]
async fn 남은_체크포인트를_목록에_맞출_때만_바뀐_파일_수를_새로_읽는다() {
    let mut fake = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    fake.track_pending = true;
    assert_eq!(landed_checkpoint(&fake, "run-9", Some(SHA)).await.state, Landed::Yes);
    assert_eq!(fake.log()[..3], ["list", "refresh", "head_state"]);

    let mut listed = Fake::new(Err(error(CommitFailure::Other(OtherFailure::Hook), None)));
    listed.track_pending = true;
    *listed.snapshot_head.lock().unwrap() = Ok(Some(SHA.to_owned()));
    assert_eq!(landed_checkpoint(&listed, "r", Some(SHA)).await.state, Landed::Yes);
    assert_eq!(listed.log(), ["list"], "목록이 이미 맞으면 기준이 바뀌지 않았다");
}
