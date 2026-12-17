//! 터미널 턴 끝 본체의 앞쪽(`engine/turn_front.rs`, H6e-5a, ADR-332, #1793)을 가짜 효과로 본다. 어디에도 잇지 않았다: 시험이 `turn_end_front`를 직접 부른다.
//!
//! 수명 코어(`SessionState`)와 실행 열기(`begin_terminal_run`)·닫기(`close_run`)는 진짜이고, 세션에 닿는 효과(Git·감시·지문·바뀐 파일·되돌리기)만 호출을 기록하는 가짜다.
//! 진짜 세션 위의 시험은 `engine_close_run_session.rs`의 끝 절이 본다. 끼어들기(위반이 판정 사이에 오는 경우)는 가짜 효과의 훅으로 결정적으로 만든다.
//! 모든 기다림에는 상한이 있다. 파일·docker·네트워크·실제 모델을 쓰지 않는다.
#![allow(dead_code)]
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_io::container_verify::Cancel;
use jangseung_io::gate_host::AbortKind;
use jangseung_server::auth::Env;
use jangseung_server::engine::close_revert::{HeadState, RestoreOutcome, RevertEffects};
use jangseung_server::engine::close_run::{settle_terminal_run, CloseHost, ClosedRevert, RevertCall, Settled};
use jangseung_server::engine::create_reads::GitMemory;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_gateway::StopOutcome;
use jangseung_server::engine::terminal_run::{begin_terminal_run, ActiveRun, BeginOptions, Begun, EligibilityFacts, RunEffects, RunHost, RunSlot};
use jangseung_server::engine::terminal_watch::WatchView;
use jangseung_server::engine::turn_front::{live_watch_violation, turn_end_front, verify_watch, FrontHost, FrontOutcome, WatchProbe, STOP_HOOK_SECONDS, UNKNOWN_STEP_REASON, WATCH_MISSING};
use jangseung_server::engine::turn_signals::{CheckingGuard, PendingViolation};
use jangseung_server::engine::violation_run::{Point, ViolationHost};
use jangseung_session::outcome::FinishedStatus;
use jangseung_session::status::{SessionState, SessionStatus};
use jangseung_session::terminal::CloseKind;
use serde_json::Value;
use tokio::time::Instant;

const TIMEOUT: Duration = Duration::from_secs(20);

type Log = Arc<Mutex<Vec<String>>>;

fn guard<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// ───────────────────────── 가짜 세션 호스트 ─────────────────────────

struct FakeHost {
    state: SessionState,
    runs: RunSlot,
    log: Log,
    events: Mutex<Vec<Value>>,
    next_id: AtomicU64,
}

impl FakeHost {
    fn new(log: Log) -> Arc<Self> {
        Arc::new(FakeHost { state: SessionState::new(SessionStatus::Idle).unwrap(), runs: RunSlot::default(), log, events: Mutex::new(Vec::new()), next_id: AtomicU64::new(1) })
    }
}

impl RunHost for FakeHost {
    fn state(&self) -> &SessionState {
        &self.state
    }
    fn runs(&self) -> &RunSlot {
        &self.runs
    }
    fn eligibility(&self) -> EligibilityFacts {
        EligibilityFacts { host_mode: true, backend: "claude-code".to_owned(), workspace_local: false, scope_bound: false }
    }
    fn still_current(&self) -> bool {
        true
    }
    fn new_run_id(&self) -> Result<String, String> {
        Ok(format!("run{}", self.next_id.fetch_add(1, Ordering::SeqCst)))
    }
    fn env_var(&self, _name: &str) -> Option<String> {
        None
    }
    fn now_ms(&self) -> u64 {
        5_000
    }
    fn iso_now(&self) -> String {
        "2026-12-10T00:00:00.000Z".to_owned()
    }
    fn owner(&self) -> Option<String> {
        Some("local".to_owned())
    }
    fn tokens(&self) -> Option<JsValue> {
        Some(js_json::parse("{\"input\":7}").unwrap())
    }
    fn run_backend(&self) -> String {
        "claude-code".to_owned()
    }
    fn allow_check_changes_next(&self) -> bool {
        false
    }
    fn clear_allow_check_changes_next(&self) {}
    fn emit(&self, event: &JsValue) {
        let value: Value = serde_json::from_str(&js_json::stringify(event)).unwrap();
        guard(&self.log).push(format!("emit:{}", value["type"].as_str().unwrap()));
        guard(&self.events).push(value);
    }
    fn mirror_busy(&self) {}
    fn start_stall_watch(&self, _stall_ms: u64) {}
    fn watch_cancel(&self, _run: &Arc<ActiveRun>) {}
}

struct Passing;

impl RunEffects for Passing {
    fn save_local_edits(&self) -> jangseung_server::engine::terminal_core::BoxFut<'_, Result<Option<jangseung_guard::js_json::JsValue>, String>> {
        Box::pin(async { Ok(None) })
    }

    fn relaying(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn realign_git(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async { Ok("fp".to_owned()) })
    }
    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>> {
        Box::pin(async { None })
    }
}

// ───────────────────────── 가짜 닫기 호스트 ─────────────────────────

struct FakeClose {
    host: Arc<FakeHost>,
    log: Log,
    env: Env,
}

impl FakeClose {
    fn new(log: Log) -> Arc<Self> {
        Arc::new(FakeClose { host: FakeHost::new(log.clone()), log, env: Env::from_pairs(Vec::<(String, String)>::new()) })
    }
}

impl CloseHost for FakeClose {
    fn local(&self) -> bool {
        false
    }

    fn keep_agent_changes(&self) -> jangseung_server::engine::terminal_core::BoxFut<'_, ()> {
        Box::pin(async {})
    }

    fn run_host(&self) -> &dyn RunHost {
        &*self.host
    }
    fn stopping(&self) -> bool {
        false
    }
    fn ready(&self) -> bool {
        true
    }
    fn booted(&self) -> bool {
        true
    }
    fn env(&self) -> &Env {
        &self.env
    }
    fn session_limit(&self) -> Result<Option<f64>, String> {
        Ok(None)
    }
    fn model_id(&self) -> Option<String> {
        Some("claude-sonnet".to_owned())
    }
    fn next_demo(&self) -> (Option<String>, Option<String>) {
        (None, None)
    }
    fn revert(&self, call: RevertCall) -> BoxFut<'_, Result<ClosedRevert, String>> {
        Box::pin(async move {
            guard(&self.log).push(format!("revert:read_only={}", call.read_only));
            Ok(ClosedRevert { files: vec![], kept_docs: vec![] })
        })
    }
    fn push_note(&self, note: &str) {
        guard(&self.log).push(format!("note:{note}"));
    }
    fn notice(&self, text: &str) {
        guard(&self.log).push(format!("notice:{text}"));
    }
    fn clear_attention(&self) {}
    fn note_closed_run(&self, _run_id: &str, _started_ms: i64, _ended_ms: i64) {}
    fn record_observation(&self, _gate_reached: bool, _status: &str, _platform_failure: Option<&str>, _model_id: Option<&str>, _latency_ms: f64) -> BoxFut<'_, bool> {
        Box::pin(async { true })
    }
    fn persist(&self) -> BoxFut<'_, ()> {
        Box::pin(async {})
    }
}

// ───────────────────────── 가짜 Git 효과 ─────────────────────────

struct FakeRevert {
    memory: Mutex<Option<GitMemory>>,
    head: Mutex<HeadState>,
    ancestor: AtomicBool,
    log: Log,
}

impl FakeRevert {
    fn new(log: Log) -> Self {
        FakeRevert {
            memory: Mutex::new(Some(GitMemory { branch: "main".to_owned(), last_checkpoint: "cp1".to_owned(), origin_url: None })),
            head: Mutex::new(HeadState { head: "cp1".to_owned(), branch: Some("main".to_owned()) }),
            ancestor: AtomicBool::new(true),
            log,
        }
    }

    fn agent_committed(&self) {
        guard(&self.head).head = "cp2".to_owned();
    }

    fn note(&self, line: &str) {
        guard(&self.log).push(line.to_owned());
    }
}

impl RevertEffects for FakeRevert {
    fn git_memory(&self) -> Option<GitMemory> {
        guard(&self.memory).clone()
    }
    fn last_checkpoint_sha(&self) -> Result<String, String> {
        Ok("cp1".to_owned())
    }
    fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>> {
        let head = {
            let current = guard(&self.head);
            HeadState { head: current.head.clone(), branch: current.branch.clone() }
        };
        Box::pin(async move { Ok(head) })
    }
    fn is_ancestor<'a>(&'a self, _ancestor: &'a str, _descendant: &'a str) -> BoxFut<'a, bool> {
        let answer = self.ancestor.load(Ordering::SeqCst);
        Box::pin(async move { answer })
    }
    fn uncommit_to<'a>(&'a self, _sha: &'a str) -> BoxFut<'a, Result<u64, String>> {
        self.note("git:uncommit");
        guard(&self.head).head = "cp1".to_owned();
        Box::pin(async { Ok(1) })
    }
    fn push_note(&self, note: &str) {
        self.note(&format!("git:note:{note}"));
    }
    fn restore_remembered_head(&self, _remembered: &GitMemory) -> BoxFut<'_, Result<RestoreOutcome, String>> {
        self.note("git:restore");
        guard(&self.head).head = "cp1".to_owned();
        Box::pin(async { Ok(RestoreOutcome { files: vec!["a.txt".to_owned()], patch: "p".to_owned(), backup: None }) })
    }
    fn pending_files(&self) -> BoxFut<'_, Result<Vec<String>, String>> {
        Box::pin(async { Ok(vec![]) })
    }
    fn commit_docs(&self, _paths: &[String], _expected_head: &str) -> BoxFut<'_, Result<Option<Value>, String>> {
        Box::pin(async { Ok(None) })
    }
    fn discard(&self) -> BoxFut<'_, Result<RestoreOutcome, String>> {
        Box::pin(async { Ok(RestoreOutcome { files: vec![], patch: String::new(), backup: None }) })
    }
    fn ignored_changed_since(&self, _sha: &str) -> BoxFut<'_, Result<Vec<String>, String>> {
        Box::pin(async { Ok(vec![]) })
    }
    fn notice(&self, text: &str) {
        self.note(&format!("git:notice:{text}"));
    }
    fn record_docs_checkpoint(&self, _checkpoint: &Value) -> Result<(), String> {
        Ok(())
    }
    fn remember_git<'a>(&'a self, _head: Option<&'a str>, _branch: Option<&'a str>, _created: Option<&'a str>) -> BoxFut<'a, ()> {
        Box::pin(async {})
    }
    fn reload_project(&self) -> BoxFut<'_, bool> {
        Box::pin(async { true })
    }
}

// ───────────────────────── 가짜 감시 ─────────────────────────

struct FakeWatch {
    view: Mutex<WatchView>,
    /// `recheck`가 끝나면 바뀌는 보기
    after_recheck: Mutex<Option<WatchView>>,
    rechecks: AtomicUsize,
}

impl FakeWatch {
    fn healthy() -> Arc<Self> {
        Self::with(&[], &[])
    }

    fn with(live: &[&str], problems: &[&str]) -> Arc<Self> {
        Arc::new(FakeWatch {
            view: Mutex::new(WatchView { live: live.iter().map(|text| (*text).to_owned()).collect(), problems: problems.iter().map(|text| (*text).to_owned()).collect() }),
            after_recheck: Mutex::new(None),
            rechecks: AtomicUsize::new(0),
        })
    }
}

impl WatchProbe for FakeWatch {
    fn view(&self) -> WatchView {
        guard(&self.view).clone()
    }
    fn recheck(&self) -> BoxFut<'_, ()> {
        Box::pin(async move {
            self.rechecks.fetch_add(1, Ordering::SeqCst);
            if let Some(next) = guard(&self.after_recheck).take() {
                *guard(&self.view) = next;
            }
        })
    }
}

// ───────────────────────── 접수 호스트와 앞쪽 호스트 ─────────────────────────

struct FakeViolation {
    close: Arc<FakeClose>,
    alive: AtomicBool,
    pending: PendingViolation,
}

impl ViolationHost for FakeViolation {
    fn close(&self) -> &dyn CloseHost {
        &*self.close
    }
    fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
    fn put_pending(&self, reason: &str) -> Option<String> {
        self.pending.put(reason)
    }
    fn clear_pending(&self) {
        self.pending.clear();
    }
    fn at(&self, _point: Point) -> BoxFut<'_, ()> {
        Box::pin(async {})
    }
}

type Hook = Box<dyn FnOnce() + Send>;

struct FakeFront {
    violation: FakeViolation,
    revert: FakeRevert,
    watch: Mutex<Option<Arc<dyn WatchProbe>>>,
    fingerprint: Mutex<Result<String, String>>,
    files: Mutex<VecDeque<Result<Vec<String>, String>>>,
    excluded: Mutex<VecDeque<Result<Vec<String>, String>>>,
    stop: Arc<Cancel>,
    deadline: Mutex<Duration>,
    log: Log,
    /// 이름이 같은 효과가 불릴 때 한 번 실행하는 끼어들기
    hooks: Mutex<Vec<(&'static str, Hook)>>,
    /// `violation()`이 n번 불린 뒤 실행하는 끼어들기(남은 횟수, 동작)
    after_calls: Mutex<Option<(usize, Hook)>>,
}

impl FakeFront {
    fn new() -> Arc<Self> {
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        Arc::new(FakeFront {
            violation: FakeViolation { close: FakeClose::new(log.clone()), alive: AtomicBool::new(true), pending: PendingViolation::default() },
            revert: FakeRevert::new(log.clone()),
            watch: Mutex::new(Some(FakeWatch::healthy())),
            fingerprint: Mutex::new(Ok("fp".to_owned())),
            files: Mutex::new(VecDeque::new()),
            excluded: Mutex::new(VecDeque::new()),
            stop: Arc::new(Cancel::default()),
            deadline: Mutex::new(Duration::from_secs(3300)),
            log,
            hooks: Mutex::new(Vec::new()),
            after_calls: Mutex::new(None),
        })
    }

    fn note(&self, line: impl Into<String>) {
        guard(&self.log).push(line.into());
    }

    fn log(&self) -> Vec<String> {
        guard(&self.log).clone()
    }

    fn log_has(&self, prefix: &str) -> bool {
        self.log().iter().any(|line| line.starts_with(prefix))
    }

    fn count(&self, line: &str) -> usize {
        self.log().iter().filter(|item| item.as_str() == line).count()
    }

    fn events(&self) -> Vec<Value> {
        guard(&self.violation.close.host.events).clone()
    }

    fn events_of(&self, kind: &str) -> Vec<Value> {
        self.events().into_iter().filter(|event| event["type"] == kind).collect()
    }

    fn finished(&self) -> Option<Value> {
        self.events_of("run_finished").into_iter().next()
    }

    fn texts(&self) -> Vec<String> {
        self.events_of("agent").iter().filter(|event| event["event"]["type"] == "text").map(|event| event["event"]["text"].as_str().unwrap().to_owned()).collect()
    }

    fn state(&self) -> &SessionState {
        &self.violation.close.host.state
    }

    fn hook(&self, name: &'static str, action: impl FnOnce() + Send + 'static) {
        guard(&self.hooks).push((name, Box::new(action)));
    }

    fn fire(&self, name: &str) {
        let action = {
            let mut hooks = guard(&self.hooks);
            hooks.iter().position(|(hook, _)| *hook == name).map(|index| hooks.remove(index).1)
        };
        if let Some(action) = action {
            action();
        }
    }

    fn set_files(&self, items: Vec<Result<Vec<String>, String>>) {
        *guard(&self.files) = items.into();
    }

    fn set_excluded(&self, items: Vec<Result<Vec<String>, String>>) {
        *guard(&self.excluded) = items.into();
    }

    async fn open(self: &Arc<Self>, request: &str, read_only: bool) -> Arc<ActiveRun> {
        let host = &self.violation.close.host;
        let begun = tokio::time::timeout(TIMEOUT, begin_terminal_run(&**host, &Passing, request, BeginOptions { from_prompt: true, read_only: Some(read_only) })).await.unwrap().unwrap();
        let Begun::Opened(run) = begun else { panic!("열려야 한다") };
        guard(&self.log).clear();
        guard(&host.events).clear();
        run
    }

    fn closed(&self, run: &ActiveRun) -> bool {
        self.state().terminal_run_closed(run.ticket)
    }
}

impl FrontHost for FakeFront {
    fn violation(&self) -> &dyn ViolationHost {
        let fire = {
            let mut slot = guard(&self.after_calls);
            match slot.take() {
                Some((1, action)) => Some(action),
                Some((left, action)) => {
                    *slot = Some((left - 1, action));
                    None
                }
                None => None,
            }
        };
        if let Some(action) = fire {
            action();
        }
        &self.violation
    }
    fn revert(&self) -> &dyn RevertEffects {
        &self.revert
    }
    fn watch(&self) -> Option<Arc<dyn WatchProbe>> {
        guard(&self.watch).clone()
    }
    fn pending_violation_set(&self) -> bool {
        self.fire("pending_set");
        self.violation.pending.is_set()
    }
    fn take_pending_violation(&self) -> Option<String> {
        self.note("take_pending");
        self.fire("take_pending");
        self.violation.pending.take()
    }
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        self.note("fingerprint");
        self.fire("fingerprint");
        let answer = guard(&self.fingerprint).clone();
        Box::pin(async move { answer })
    }
    fn pending_files(&self) -> BoxFut<'_, Result<Vec<String>, String>> {
        self.note("pending_files");
        self.fire("pending_files");
        let answer = guard(&self.files).pop_front().unwrap_or_else(|| Ok(vec![]));
        Box::pin(async move { answer })
    }
    fn pending_excluded_files(&self) -> BoxFut<'_, Result<Vec<String>, String>> {
        self.note("pending_excluded_files");
        self.fire("pending_excluded_files");
        let answer = guard(&self.excluded).pop_front().unwrap_or_else(|| Ok(vec![]));
        Box::pin(async move { answer })
    }
    fn session_stop(&self) -> Arc<Cancel> {
        self.stop.clone()
    }
    fn gate_deadline(&self) -> Duration {
        *guard(&self.deadline)
    }
}

async fn front(host: &Arc<FakeFront>, run: &Arc<ActiveRun>, text: &str) -> FrontOutcome {
    tokio::time::timeout(TIMEOUT, turn_end_front(&**host, run, text, Instant::now())).await.expect("턴 끝의 앞쪽이 끝나지 않았습니다")
}

fn closed_reply(outcome: FrontOutcome) -> StopOutcome {
    match outcome {
        FrontOutcome::Closed(reply) => reply,
        other => panic!("닫혔어야 한다: {other:?}"),
    }
}

fn status_of(host: &FakeFront) -> String {
    host.finished().expect("run_finished가 있어야 한다")["status"].as_str().unwrap().to_owned()
}

fn summary_of(host: &FakeFront) -> String {
    // 되돌린 결과를 말하는 꼬리("바뀐 파일은 없었습니다.")는 닫기 조립의 몫이라 사유만 본다
    let text = host.finished().expect("run_finished가 있어야 한다")["summary"].as_str().unwrap().to_owned();
    text.split("\n\n바뀐 파일은 없었습니다.").next().unwrap().to_owned()
}

fn files(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

const VIOLATION_PREFIX: &str = "[jangseung] 검증을 우회할 수 있는 일이 감지되어 이 요청을 실패로 닫습니다: ";

// ═════════════════════════ verify_watch ═════════════════════════

#[tokio::test]
async fn 감시_등록이_없으면_문제로_읽는다() {
    assert_eq!(verify_watch(None).await.as_deref(), Some(WATCH_MISSING));
}

#[tokio::test]
async fn 살아_있는_위반은_이어_붙여_돌려주고_다시_검사하지_않는다() {
    let watch = FakeWatch::with(&["pid 101", "관문 파일"], &[]);
    assert_eq!(verify_watch(Some(&*watch)).await.as_deref(), Some("pid 101 / 관문 파일"));
    assert_eq!(watch.rechecks.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn 믿을_수_없으면_한_번_더_검사하고_그래도_그렇다면_사유다() {
    let watch = FakeWatch::with(&[], &["ps 실패", "pid 모름"]);
    assert_eq!(verify_watch(Some(&*watch)).await.as_deref(), Some("관문 감시가 확인하지 못했습니다: ps 실패, pid 모름"));
    assert_eq!(watch.rechecks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn 다시_검사해_풀리면_통과이고_위반이_드러나면_위반이다() {
    let watch = FakeWatch::with(&[], &["ps 실패"]);
    *guard(&watch.after_recheck) = Some(WatchView { live: vec![], problems: vec![] });
    assert_eq!(verify_watch(Some(&*watch)).await, None);
    let watch = FakeWatch::with(&[], &["ps 실패"]);
    *guard(&watch.after_recheck) = Some(WatchView { live: vec!["pid 5".to_owned()], problems: vec![] });
    assert_eq!(verify_watch(Some(&*watch)).await.as_deref(), Some("pid 5"));
}

#[tokio::test]
async fn 믿을_수_있는_감시는_통과다() {
    let watch = FakeWatch::healthy();
    assert_eq!(verify_watch(Some(&*watch)).await, None);
    assert_eq!(watch.rechecks.load(Ordering::SeqCst), 0);
}

// ═════════════════════════ 1단계: 닫힘·위반 ═════════════════════════

#[tokio::test]
async fn 닫힌_실행은_아무것도_하지_않고_답_글도_내지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    settle_terminal_run(host.close(), &run, &Settled { status: FinishedStatus::Done, summary: "끝", incomplete: None, unguarded_writes: false }).await;
    guard(&host.violation.close.host.events).clear();
    guard(&host.log).clear();

    let reply = closed_reply(front(&host, &run, "답").await);

    assert_eq!(reply, StopOutcome::default());
    assert!(host.texts().is_empty(), "닫힌 실행에 답 글을 내지 않는다");
    assert!(!host.log_has("git:") && !host.log_has("fingerprint"), "{:?}", host.log());
    assert!(!run.terminal().checking);
}

#[tokio::test]
async fn 미룬_위반은_한_번만_가져가_실패로_닫고_되돌린다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.violation.pending.put("훅 없이 뜬 CLI");

    let reply = closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}훅 없이 뜬 CLI"));
    assert!(reply.message.as_deref().unwrap().contains("훅 없이 뜬 CLI"));
    assert_eq!(host.count("take_pending"), 1, "미룬 위반은 한 번만 가져간다");
    assert!(!host.violation.pending.is_set(), "가져간 위반이 남았다");
    assert!(host.log_has("revert:"), "되돌려야 한다: {:?}", host.log());
    assert!(host.texts().is_empty(), "1단계에서 닫으면 답 글을 내지 않는다(Node와 같다)");
}

#[tokio::test]
async fn 미룬_위반은_다음_실행이_두_번_가져가지_못한다() {
    let host = FakeFront::new();
    let first = host.open("첫째", false).await;
    host.violation.pending.put("하나뿐인 위반");
    closed_reply(front(&host, &first, "").await);
    let second = host.open("둘째", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);

    let outcome = front(&host, &second, "").await;

    assert!(matches!(outcome, FrontOutcome::ToGate(_)), "{outcome:?}");
    assert_eq!(host.count("take_pending"), 0);
}

#[tokio::test]
async fn 미룬_위반을_가져갔는데_다른_쪽이_먼저_닫았으면_되돌려_담는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.violation.pending.put("담긴 위반");
    let (closer, target) = (host.clone(), run.clone());
    // 가져가는 순간 다른 쪽이 실행을 닫는다(CLI 종료가 먼저 닫은 경우)
    host.hook("take_pending", move || {
        closer.state().begin_terminal_close(target.ticket, CloseKind::Settle(FinishedStatus::Cancelled));
    });

    let reply = closed_reply(front(&host, &run, "").await);

    assert_eq!(reply, StopOutcome::default(), "닫지 않은 쪽은 글을 싣지 않는다");
    assert_eq!(host.violation.pending.take().as_deref(), Some("담긴 위반"), "위반이 사라졌다");
}

#[tokio::test]
async fn 실행의_위반은_실패로_닫고_가져가며_다음_실행의_몫으로_남지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    run.terminal().violation = Some("관문 파일이 바뀌었습니다".to_owned());

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}관문 파일이 바뀌었습니다"));
    assert_eq!(run.terminal().violation, None, "위반으로 닫는 쪽이 가져간다");
    assert!(!host.violation.pending.is_set(), "처리한 위반이 다음 실행에 또 갔다");
}

#[tokio::test]
async fn 감시가_위반을_찾으면_실행에_적고_실패로_닫는다() {
    let host = FakeFront::new();
    *guard(&host.watch) = Some(FakeWatch::with(&["pid 101: 훅 없이 뜬 CLI"], &[]));
    let run = host.open("요청", false).await;

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}pid 101: 훅 없이 뜬 CLI"));
}

#[tokio::test]
async fn 믿을_수_없는_감시는_통과로_닫지_않고_위반으로_닫는다() {
    let host = FakeFront::new();
    *guard(&host.watch) = Some(FakeWatch::with(&[], &["ps 실패"]));
    let run = host.open("요청", true).await;

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}관문 감시가 확인하지 못했습니다: ps 실패"));
}

#[tokio::test]
async fn 감시_등록이_없으면_바뀐_것이_없어도_통과하지_못한다() {
    let host = FakeFront::new();
    *guard(&host.watch) = None;
    // 바뀐 것 없음(settle_unchanged로 통과할 모양)과 읽기만(read_only_done으로 통과할 모양) 둘 다
    for read_only in [false, true] {
        let run = host.open("요청", read_only).await;
        closed_reply(front(&host, &run, "답").await);
        assert_eq!(status_of(&host), "failed", "read_only={read_only}");
        assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}{WATCH_MISSING}"), "read_only={read_only}");
        host.violation.close.host.events.lock().unwrap().clear();
    }
}

#[tokio::test]
async fn 감시가_적은_위반은_이미_적힌_위반을_덮지_않는다() {
    let host = FakeFront::new();
    *guard(&host.watch) = Some(FakeWatch::with(&["감시의 위반"], &[]));
    let run = host.open("요청", false).await;
    run.terminal().violation = Some("앞서 적힌 위반".to_owned());

    closed_reply(front(&host, &run, "").await);

    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}앞서 적힌 위반"));
}

#[tokio::test]
async fn 닫힌_실행에는_감시_위반을_적지_않는다() {
    let host = FakeFront::new();
    *guard(&host.watch) = Some(FakeWatch::with(&["감시의 위반"], &[]));
    let run = host.open("요청", false).await;
    host.state().begin_terminal_close(run.ticket, CloseKind::Settle(FinishedStatus::Done));

    closed_reply(front(&host, &run, "").await);

    assert_eq!(run.terminal().violation, None, "닫힌 실행에 적은 위반은 사라진다");
}

#[tokio::test]
async fn 기다림_사이에_온_위반은_다음_판정이_먼저_본다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    let target = run.clone();
    // 지문을 읽는 사이에 감시가 위반을 적는다
    host.hook("fingerprint", move || {
        target.terminal().violation = Some("검증 중에 온 위반".to_owned());
    });

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed", "읽기만 지문이 같아도 위반이 있으면 통과하지 못한다");
    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}검증 중에 온 위반"));
}

#[tokio::test]
async fn 통과로_닫기_직전에_온_위반은_통과로_닫지_못하고_위반으로_닫는다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    let (target, front_host) = (run.clone(), host.clone());
    // 지문을 읽은 뒤 `violation()`이 둘째로 불릴 때: (1) 다음 판정의 닫힘 읽기 (2) `settle_done`의 닫기 호스트 읽기. 그 둘째 자리는 판정이 끝난 뒤 통과로 닫기 직전이다
    host.hook("fingerprint", move || {
        *guard(&front_host.after_calls) = Some((2, Box::new(move || target.terminal().violation = Some("판정 뒤에 온 위반".to_owned()))));
    });

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed", "위반이 있는데 통과로 닫혔다");
    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}판정 뒤에 온 위반"));
}

// ═════════════════════════ 1단계: Git 맞추기 ═════════════════════════

#[tokio::test]
async fn 만들기_실행은_에이전트가_만든_커밋을_풀고_실행을_닫지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.revert.agent_committed();
    host.set_files(vec![Ok(files(&["a.txt"]))]);

    let outcome = front(&host, &run, "답").await;

    assert!(matches!(outcome, FrontOutcome::ToGate(_)), "{outcome:?}");
    assert_eq!(host.count("git:uncommit"), 1);
    assert!(!host.closed(&run));
}

#[tokio::test]
async fn 읽기만_실행은_풀지_않고_되돌리고_실패로_닫는다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    host.revert.agent_committed();

    let reply = closed_reply(front(&host, &run, "답").await);

    assert_eq!(host.count("git:uncommit"), 0, "읽기만은 풀지 않는다");
    assert_eq!(host.count("git:restore"), 1);
    assert_eq!(status_of(&host), "failed");
    assert!(reply.message.is_some());
}

#[tokio::test]
async fn git_맞추기가_닫으면_그_글을_돌려주고_통과로_넘어가지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    *guard(&host.revert.memory) = None;

    let reply = closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), jangseung_session::terminal_text::GIT_MEMORY_MISSING_REASON.to_owned() + "");
    assert!(reply.message.as_deref().unwrap().contains("Git"), "{reply:?}");
    assert!(host.texts().is_empty());
}

#[tokio::test]
async fn git_맞추기가_닫은_실행에_남은_위반은_사라지지_않고_다음_실행의_몫이_된다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    *guard(&host.revert.memory) = None;
    let target = run.clone();
    // 판정이 `NeedGit`을 낸 뒤 맞추기가 닫기 호스트를 읽는 순간(둘째 `close()` 호출) 실행에 위반이 적힌다. 맞추기는 위반이 아닌 이유로 닫으므로 그 위반은 다음 실행의 몫으로 넘어가야 한다
    *guard(&host.after_calls) = Some((2, Box::new(move || target.terminal().violation = Some("맞추기 중에 온 위반".to_owned()))));

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), jangseung_session::terminal_text::GIT_MEMORY_MISSING_REASON);
    assert_eq!(host.violation.pending.take().as_deref(), Some("맞추기 중에 온 위반"), "닫힌 실행과 함께 위반이 사라졌다");
    assert_eq!(run.terminal().violation, None);
}

#[tokio::test]
async fn 맞추기가_닫은_뒤에_담긴_미룬_위반은_이_실행이_가져가지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    *guard(&host.revert.memory) = None;
    let target = host.clone();
    // 맞추기가 닫은 닫힘은 이 실행의 것이다. 맞추기 도중 담긴 미룬 위반은 다음 실행의 몫이라 판정이 다시 읽어 가져가면 안 된다
    *guard(&host.after_calls) = Some((2, Box::new(move || {
        target.violation.pending.put("다음 실행의 몫");
    })));

    closed_reply(front(&host, &run, "").await);

    assert_eq!(summary_of(&host), jangseung_session::terminal_text::GIT_MEMORY_MISSING_REASON);
    assert_eq!(host.count("take_pending"), 0);
    assert_eq!(host.violation.pending.take().as_deref(), Some("다음 실행의 몫"));
}

// ═════════════════════════ 1단계: 읽기만 ═════════════════════════

#[tokio::test]
async fn 읽기만은_지문이_같으면_게이트_없이_통과로_닫는다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;

    let reply = closed_reply(front(&host, &run, "답입니다").await);

    assert_eq!(reply, StopOutcome::default());
    assert_eq!(status_of(&host), "done");
    assert_eq!(summary_of(&host), "답입니다");
    assert!(host.closed(&run));
    assert!(host.texts().is_empty(), "읽기만 통과는 1단계에서 닫혀 답 글 이벤트를 내지 않는다(Node와 같다)");
    assert!(!run.terminal().checking);
}

#[tokio::test]
async fn 읽기만_통과의_요약은_답이_없으면_정해진_글이다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;

    closed_reply(front(&host, &run, "").await);

    assert_eq!(summary_of(&host), "바꾼 파일 없이 끝났습니다.");
}

#[tokio::test]
async fn 읽기만_실행에서_지문이_달라졌으면_바뀐_파일을_말하며_실패로_닫는다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    *guard(&host.fingerprint) = Ok("다른 지문".to_owned());
    host.set_files(vec![Ok(files(&["a.txt", "b.txt", "a.txt"]))]);
    host.set_excluded(vec![Ok(files(&["c.txt", "b.txt"]))]);

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), "[jangseung] 읽기만 요청인데 파일이 바뀌었습니다: a.txt, b.txt, c.txt");
    assert!(host.log_has("revert:read_only=true"), "읽기만이 위반으로 닫히면 문서도 되돌린다: {:?}", host.log());
}

#[tokio::test]
async fn 바뀐_파일은_다섯_개까지만_말한다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    *guard(&host.fingerprint) = Ok("다른 지문".to_owned());
    host.set_files(vec![Ok(files(&["1", "2", "3", "4", "5", "6", "7"]))]);

    closed_reply(front(&host, &run, "").await);

    assert_eq!(summary_of(&host), "[jangseung] 읽기만 요청인데 파일이 바뀌었습니다: 1, 2, 3, 4, 5");
}

#[tokio::test]
async fn 지문을_읽지_못하면_통과가_아니라_확인하지_못해_실패로_닫는다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    *guard(&host.fingerprint) = Err("읽지 못했습니다".to_owned());

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), "[jangseung] 읽기만 요청인데 파일이 바뀌었는지 확인하지 못했습니다");
}

#[tokio::test]
async fn 열릴_때_지문이_없었으면_확인하지_못한_것으로_실패로_닫는다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    run.terminal().read_only_fingerprint = None;

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), "[jangseung] 읽기만 요청인데 파일이 바뀌었는지 확인하지 못했습니다");
}

#[tokio::test]
async fn 바뀐_파일_목록을_읽지_못해도_읽기만_실패는_닫힌다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    *guard(&host.fingerprint) = Ok("다른 지문".to_owned());
    host.set_files(vec![Err("읽지 못했습니다".to_owned())]);

    closed_reply(front(&host, &run, "").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), "[jangseung] 읽기만 요청인데 파일이 바뀌었습니다(바뀐 파일 목록은 읽지 못했습니다)");
}

#[tokio::test]
async fn 앞선_변경이_있는_읽기만은_지문이_같아도_통과로_닫지_않고_게이트로_간다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    run.terminal().read_only_after_work = true;
    host.set_files(vec![Ok(files(&["a.txt"]))]);

    let outcome = front(&host, &run, "답").await;

    assert!(matches!(outcome, FrontOutcome::ToGate(_)), "{outcome:?}");
    assert!(!host.closed(&run));
}

#[tokio::test]
async fn 읽기만이_아닌_실행은_지문을_읽지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);

    front(&host, &run, "").await;

    assert_eq!(host.count("fingerprint"), 0);
}

// ═════════════════════════ 답 글·상한·checking ═════════════════════════

#[tokio::test]
async fn 게이트로_넘어갈_때_답_글을_이벤트로_내고_checking을_세운다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);

    let outcome = front(&host, &run, "작업을 마쳤습니다").await;

    let FrontOutcome::ToGate(entry) = outcome else { panic!("게이트로 넘어가야 한다") };
    assert_eq!(host.texts(), vec!["작업을 마쳤습니다".to_owned()]);
    assert_eq!(entry.text, "작업을 마쳤습니다");
    assert!(run.terminal().checking, "checking이 서 있어야 한다");
    drop(entry);
    assert!(!run.terminal().checking, "넘겨받은 쪽이 놓으면 내려간다");
}

#[tokio::test]
async fn 답이_비었으면_글_이벤트를_내지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);

    let outcome = front(&host, &run, "").await;

    assert!(matches!(outcome, FrontOutcome::ToGate(_)));
    assert!(host.texts().is_empty());
}

#[tokio::test]
async fn 긴_답은_8000_코드_단위로_자르고_줄임을_밝힌다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);
    let long = "가".repeat(8010);

    let outcome = front(&host, &run, &long).await;

    assert!(matches!(outcome, FrontOutcome::ToGate(_)));
    assert_eq!(host.texts(), vec![format!("{}… (10자 줄임)", "가".repeat(8000))]);
}

#[tokio::test]
async fn 바뀐_것이_없으면_통과로_닫고_checking을_내린다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;

    let reply = closed_reply(front(&host, &run, "답만 했습니다").await);

    assert_eq!(reply, StopOutcome::default());
    assert_eq!(status_of(&host), "done");
    assert_eq!(summary_of(&host), "답만 했습니다");
    assert_eq!(host.texts(), vec!["답만 했습니다".to_owned()], "2단계에서 닫으면 답 글은 이미 나갔다");
    assert!(!run.terminal().checking, "어떤 끝에서도 checking이 내려간다");
    assert_eq!(host.count("pending_files") + host.count("pending_excluded_files"), 2, "둘 다 읽어야 한다");
}

#[tokio::test]
async fn 바뀐_파일이_있으면_생성_파일은_읽지_않고_게이트로_간다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);

    let outcome = front(&host, &run, "").await;

    assert!(matches!(outcome, FrontOutcome::ToGate(_)));
    assert_eq!(host.count("pending_excluded_files"), 0);
}

#[tokio::test]
async fn 생성_파일만_바뀌어도_바뀐_것이_없다고_접지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_excluded(vec![Ok(files(&["dist/out.js"]))]);

    let outcome = front(&host, &run, "").await;

    assert!(matches!(outcome, FrontOutcome::ToGate(_)), "{outcome:?}");
    assert!(!host.closed(&run));
}

#[tokio::test]
async fn 바뀐_파일을_읽지_못하면_바뀐_것_없음으로_접지_않고_던진_것으로_돌려준다() {
    for (tracked, generated) in [(Err("읽지 못했습니다".to_owned()), Ok(vec![])), (Ok(vec![]), Err("생성 파일을 읽지 못했습니다".to_owned()))] {
        let host = FakeFront::new();
        let run = host.open("요청", false).await;
        host.set_files(vec![tracked]);
        host.set_excluded(vec![generated]);

        let outcome = front(&host, &run, "답").await;

        let FrontOutcome::Threw(entry, error) = outcome else { panic!("던진 것으로 돌려줘야 한다: {outcome:?}") };
        assert!(error.contains("읽지 못했습니다"), "{error}");
        assert!(run.terminal().checking, "catch가 닫을 때까지 checking이 서 있다");
        assert!(!host.closed(&run), "닫지 않는다(catch의 몫)");
        assert!(host.finished().is_none());
        drop(entry);
        assert!(!run.terminal().checking);
    }
}

#[tokio::test]
async fn 변경_전_기준이_이미_있으면_바뀐_것이_없어도_게이트로_간다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    // 기준을 만들기 시작했다(앞 시도에서 게이트를 거친 실행): 바뀐 것이 없어도 지름길로 닫지 않는다
    let started = run.clone();
    let task = tokio::spawn(async move {
        let _ = started.ensure_verification(|| std::future::pending()).await;
    });
    for _ in 0..200 {
        if run.verification_started() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(run.verification_started());

    let outcome = front(&host, &run, "").await;

    assert!(matches!(outcome, FrontOutcome::ToGate(_)), "{outcome:?}");
    task.abort();
}

#[tokio::test]
async fn checking이_이미_서_있으면_들어가지_않고_실패로_닫는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);
    let other = CheckingGuard::enter(&run).expect("처음은 들어간다");

    let reply = closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert!(reply.message.is_some());
    assert!(run.terminal().checking, "남의 checking을 내리지 않는다");
    drop(other);
    assert!(!run.terminal().checking);
}

#[tokio::test]
async fn 둘째_단계_도중_패닉이_나도_checking은_내려간다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.hook("pending_files", || panic!("시험이 시킨 패닉"));
    let (task_host, task_run) = (host.clone(), run.clone());

    let joined = tokio::spawn(async move { turn_end_front(&*task_host, &task_run, "답", Instant::now()).await }).await;

    assert!(joined.is_err(), "패닉이 전해져야 한다");
    assert!(!run.terminal().checking, "패닉에도 checking이 내려간다");
}

#[tokio::test]
async fn 둘째_단계에서_위반이_오면_위반으로_닫고_checking을_내린다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    let target = run.clone();
    host.hook("pending_files", move || target.terminal().violation = Some("검사 중에 온 위반".to_owned()));
    host.set_files(vec![Ok(vec![])]);

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed", "바뀐 것 없음으로 통과하지 못한다");
    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}검사 중에 온 위반"));
    assert!(!run.terminal().checking);
}

#[tokio::test]
async fn 바뀐_것_없음으로_통과하기_직전에_온_위반도_통과로_닫지_못한다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    let (target, front_host) = (run.clone(), host.clone());
    // 생성 파일을 읽은 뒤 `violation()`이 둘째로 불릴 때(판정의 닫힘 읽기 다음 `settle_done`의 닫기 호스트 읽기)
    host.hook("pending_excluded_files", move || {
        *guard(&front_host.after_calls) = Some((2, Box::new(move || target.terminal().violation = Some("통과 직전의 위반".to_owned()))));
    });

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}통과 직전의 위반"));
}

// ═════════════════════════ 턴 상한 ═════════════════════════

#[tokio::test(start_paused = true)]
async fn 상한은_훅이_도착한_때부터_세고_넘으면_상한_신호를_세운다() {
    let host = FakeFront::new();
    *guard(&host.deadline) = Duration::from_secs(10);
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);
    let arrived = Instant::now();
    tokio::time::sleep(Duration::from_secs(4)).await;

    let FrontOutcome::ToGate(entry) = turn_end_front(&*host, &run, "", arrived).await else { panic!("게이트로 넘어가야 한다") };

    assert_eq!(entry.deadline.remaining(), Duration::from_secs(6), "도착한 때부터 센다");
    let slow = entry.deadline.within(async {
        tokio::time::sleep(Duration::from_secs(60)).await;
        1
    });
    assert_eq!(slow.await.unwrap_err(), AbortKind::TurnDeadline);
    assert!(run.deadline.is_cancelled(), "상한 신호가 서 있다(게이트 호스트가 같은 신호를 쥔다)");
    assert!(entry.deadline.signals().turn_deadline.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn 상한_안에_끝나면_값이고_신호는_서지_않는다() {
    let host = FakeFront::new();
    *guard(&host.deadline) = Duration::from_secs(10);
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);

    let FrontOutcome::ToGate(entry) = turn_end_front(&*host, &run, "", Instant::now()).await else { panic!() };

    assert_eq!(entry.deadline.within(async { 7 }).await.unwrap(), 7);
    assert!(!run.deadline.is_cancelled());
}

#[tokio::test]
async fn 신호는_복사본이_아니라_같은_것이다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);

    let FrontOutcome::ToGate(entry) = front(&host, &run, "").await else { panic!() };

    assert!(Arc::ptr_eq(&entry.deadline.signals().session_stop, &host.stop));
    assert!(Arc::ptr_eq(&entry.deadline.signals().run_cancel, &run.cancel));
    assert!(Arc::ptr_eq(&entry.deadline.signals().turn_deadline, &run.deadline));
}

#[tokio::test(start_paused = true)]
async fn 상한을_넘겨_닫는_사유는_초를_반올림해_적는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);
    let arrived = Instant::now();
    let FrontOutcome::ToGate(entry) = turn_end_front(&*host, &run, "", arrived).await else { panic!() };
    tokio::time::sleep(Duration::from_millis(1500)).await;

    let text = entry.deadline.reason();

    assert_eq!(text, jangseung_session::terminal_text::deadline_reason("3300", &STOP_HOOK_SECONDS.to_string(), "2"));
    assert!(text.contains("3300초") && text.contains("3600초") && text.contains("2초"), "{text}");
}

// ═════════════════════════ 알아보지 못한 단계 ═════════════════════════

#[tokio::test]
async fn 알아보지_못한_단계의_사유는_node와_같은_글이다() {
    assert_eq!(UNKNOWN_STEP_REASON, "[jangseung] 턴 끝의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다");
    assert_eq!(WATCH_MISSING, "관문 감시가 등록되어 있지 않아 위반이 없는지 확인하지 못했습니다. 터미널을 닫았다가 다시 여세요");
}

#[tokio::test]
async fn 위반이_있으면_바뀐_파일이_있어도_게이트로_넘기지_않고_위반으로_닫는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.set_files(vec![Ok(files(&["a.txt"]))]);
    run.terminal().violation = Some("바뀐 파일과 함께 온 위반".to_owned());

    let outcome = front(&host, &run, "답").await;

    let reply = closed_reply(outcome);
    assert!(reply.message.is_some());
    assert_eq!(status_of(&host), "failed");
    assert_eq!(summary_of(&host), format!("{VIOLATION_PREFIX}바뀐 파일과 함께 온 위반"));
    assert_eq!(host.count("pending_files"), 0, "위반이 있으면 파일을 읽기 전에 닫는다");
}

#[tokio::test]
async fn 위반으로_닫으려는_순간_다른_쪽이_먼저_닫았어도_실행에_남은_위반은_다음_실행의_몫이_된다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    run.terminal().violation = Some("처리되지 못한 위반".to_owned());
    let (closer, target) = (host.clone(), run.clone());
    // 판정의 닫힘 읽기(첫 `close()`) 다음, 위반으로 닫기를 시작하려고 닫기 호스트를 읽는 순간(둘째)에 취소가 먼저 닫는다. 취소는 위반을 가져가지 않는다
    *guard(&host.after_calls) = Some((2, Box::new(move || {
        closer.state().begin_terminal_close(target.ticket, CloseKind::Settle(FinishedStatus::Cancelled));
    })));

    let reply = closed_reply(front(&host, &run, "").await);

    assert_eq!(reply, StopOutcome::default(), "닫지 않은 쪽은 글을 싣지 않는다");
    assert_eq!(host.violation.pending.take().as_deref(), Some("처리되지 못한 위반"), "닫힌 실행과 함께 위반이 사라졌다");
    assert_eq!(run.terminal().violation, None);
}

#[tokio::test]
async fn 위반이_아닌_이유로_닫은_실행에_닫는_도중_적힌_위반은_다음_실행의_몫이_된다() {
    let host = FakeFront::new();
    let run = host.open("요청", true).await;
    *guard(&host.fingerprint) = Err("읽지 못했습니다".to_owned());
    let target = run.clone();
    // 판정의 닫힘 읽기(첫 `close()`) 다음, 읽기만 실패로 닫으려고 닫기 호스트를 읽는 순간(둘째)에 위반이 적힌다. 위반이 아닌 이유로 닫으므로 그 위반은 가져가지 않는다
    *guard(&host.after_calls) = Some((5, Box::new(move || target.terminal().violation = Some("닫는 도중 온 위반".to_owned()))));

    closed_reply(front(&host, &run, "").await);

    assert_eq!(summary_of(&host), "[jangseung] 읽기만 요청인데 파일이 바뀌었는지 확인하지 못했습니다");
    assert_eq!(host.violation.pending.take().as_deref(), Some("닫는 도중 온 위반"), "닫힌 실행과 함께 위반이 사라졌다");
}

#[tokio::test]
async fn 통과로_닫으려는_순간_다른_쪽이_먼저_닫았으면_그_사이_적힌_위반도_다음_실행의_몫이_된다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    let (closer, target) = (host.clone(), run.clone());
    // 판정이 끝난 뒤 닫기 호스트를 읽는 순간에 취소가 먼저 닫고 위반이 함께 적힌다. 통과로 닫으려던 쪽은 닫지 못했다
    *guard(&host.after_calls) = Some((7, Box::new(move || {
        closer.state().begin_terminal_close(target.ticket, CloseKind::Settle(FinishedStatus::Cancelled));
        target.terminal().violation = Some("먼저 닫힌 뒤 남은 위반".to_owned());
    })));

    let reply = closed_reply(front(&host, &run, "답").await);

    assert_eq!(reply, StopOutcome::default());
    assert_eq!(host.violation.pending.take().as_deref(), Some("먼저 닫힌 뒤 남은 위반"));
}

// ───────────────────────── 독립 검토 지적(#1795) ─────────────────────────

/// 다시 검사가 끝나지 않는 감시(일꾼이 끝을 알리지 못하고 죽은 경우)
struct HangingWatch;

impl WatchProbe for HangingWatch {
    fn view(&self) -> WatchView {
        WatchView { live: vec![], problems: vec!["ps 실패".to_owned()] }
    }
    fn recheck(&self) -> BoxFut<'_, ()> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test(start_paused = true)]
async fn 다시_검사가_끝나지_않으면_기다리지_않고_믿을_수_없는_감시로_읽는다() {
    let watch = HangingWatch;
    let verdict = tokio::time::timeout(Duration::from_secs(600), verify_watch(Some(&watch))).await.expect("다시 검사를 끝없이 기다렸다");
    assert!(verdict.is_some(), "끝나지 않은 검사를 통과로 읽었다");
}

/// 요청 시작(새 실행을 열 때)의 살아 있는 위반 읽기도 다시 검사에 상한을 둔다(H6e-6). 끝나지 않는 다시 검사를 "위반 없음"으로 읽으면 열린 쪽이다
#[tokio::test(start_paused = true)]
async fn 요청_시작의_살아_있는_위반_읽기도_다시_검사를_끝없이_기다리지_않는다() {
    struct HangingLive;
    impl WatchProbe for HangingLive {
        fn view(&self) -> WatchView {
            WatchView { live: vec!["모르는 CLI".to_owned()], problems: vec![] }
        }
        fn recheck(&self) -> BoxFut<'_, ()> {
            Box::pin(std::future::pending())
        }
    }
    let verdict = tokio::time::timeout(Duration::from_secs(600), live_watch_violation(&HangingLive)).await.expect("다시 검사를 끝없이 기다렸다");
    assert!(verdict.is_some_and(|text| text.contains("제때 다시 검사하지 못했습니다") && text.contains("모르는 CLI")), "끝나지 않은 검사를 위반 없음으로 읽었다");
    // 위반이 없고 정상이면 다시 검사하지 않고 없다
    let healthy = FakeWatch::healthy();
    assert_eq!(live_watch_violation(&*healthy).await, None);
    assert_eq!(healthy.rechecks.load(Ordering::SeqCst), 0);
    // 위반이 다시 검사 뒤에도 있으면 그 글
    let live = FakeWatch::with(&["a", "b"], &[]);
    assert_eq!(live_watch_violation(&*live).await.as_deref(), Some("a / b"));
}

#[tokio::test]
async fn 통과로_닫기_직전에_담긴_미룬_위반은_통과로_닫지_못한다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    // 판정이 네 번 미룬 위반을 본 뒤(1단계: Git 맞추기 앞뒤 2번, 2단계: 바뀐 것 읽기 앞뒤 2번)에 위반이 담긴다(취소 중에 와서 실행이 아니라 세션에 미뤄진 경우)
    for _ in 0..4 {
        host.hook("pending_set", || {});
    }
    let pending = host.clone();
    host.hook("pending_set", move || {
        pending.violation.pending.put("마지막 판정 뒤에 담긴 위반");
    });

    let _ = front(&host, &run, "답").await;

    assert_ne!(status_of(&host), "done", "위반이 담긴 실행이 통과로 닫혔다");
    assert!(summary_of(&host).contains("마지막 판정 뒤에 담긴 위반"));
    assert!(host.violation.pending.take().is_none(), "이 실행이 가져가 닫았어야 한다");
}

#[tokio::test]
async fn 취소된_실행은_바뀐_것이_없어도_통과로_닫지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    run.cancel.cancel();

    let _ = front(&host, &run, "답").await;

    assert!(host.closed(&run));
    assert_ne!(status_of(&host), "done", "취소된 실행이 통과로 닫혔다");
}

#[tokio::test]
async fn 미룬_위반을_가져오지_못했으면_가짜_위반을_되돌려_담지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    host.violation.pending.put("담긴 위반");
    let (other, target) = (host.clone(), run.clone());
    // 가져가기 직전에 다른 쪽이 위반을 가져가고 실행을 닫는다
    host.hook("take_pending", move || {
        other.violation.pending.take();
        other.state().begin_terminal_close(target.ticket, CloseKind::Settle(FinishedStatus::Cancelled));
    });

    let _ = front(&host, &run, "").await;

    assert!(host.violation.pending.take().is_none(), "가져오지 못한 위반을 가짜로 되돌려 담았다");
}

// ═════════════════════════ 사용자 취소(#1843, ADR-344) ═════════════════════════

/// 화면의 취소는 코어의 단계를 `취소 중`으로 먼저 바꾸고 신호는 나중에 세운다. 바뀐 것 없음을 확인한 뒤 통과로 닫기 직전에 그 단계 변경만 들어와도 통과(`done`)로 닫지 않고 취소로 닫는다
#[tokio::test]
async fn 바뀐_것_없음으로_통과하기_직전에_취소_단계만_서도_통과로_닫지_않는다() {
    let host = FakeFront::new();
    let run = host.open("요청", false).await;
    let (target, front_host) = (run.clone(), host.clone());
    // 생성 파일을 읽은 직후(판정이 바뀐 것 없음을 정한 뒤, `settle_done`의 취소 신호 확인보다 앞)
    host.hook("pending_excluded_files", move || {
        assert!(matches!(front_host.state().cancel_run(&target.id), Ok(jangseung_session::claim::CancelOutcome::Started)));
    });

    closed_reply(front(&host, &run, "답").await);

    assert_eq!(status_of(&host), "cancelled", "취소 중인 실행이 통과로 닫혔다");
    assert!(host.closed(&run));
}
