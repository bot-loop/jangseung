//! 터미널 턴 끝의 통과 뒤 저장과 잡기(`engine/turn_save.rs`, H6e-5b-2, ADR-335, #1800)를 가짜 효과로 본다. 어디에도 잇지 않았다: 시험이 `turn_end_save`를 직접 부른다.
//! 통과를 돌려받는 자리(`PassEntry`)는 게이트 단계(`turn_end_gate`)가 만든 것이거나 시험이 직접 만든 것이다. 진짜 세션·진짜 git 위의 시험은 `engine_close_run_session.rs`의 끝 절이 본다.
//!
//! 수명 코어(`SessionState`)와 실행 열기(`begin_terminal_run`)·닫기(`close_run`)는 진짜이고, 세션에 닿는 효과(Git·감시·지문·바뀐 파일·되돌리기)만 호출을 기록하는 가짜다.
//! 진짜 세션 위의 시험은 `engine_close_run_session.rs`의 끝 절이 본다. 끼어들기(위반이 판정 사이에 오는 경우)는 가짜 효과의 훅으로 결정적으로 만든다.
//! 모든 기다림에는 상한이 있다. 파일·docker·네트워크·실제 모델을 쓰지 않는다.
#![allow(dead_code, non_snake_case)]
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_io::container_verify::Cancel;
use jangseung_server::auth::Env;
use jangseung_server::engine::close_revert::{HeadState, RestoreOutcome, RevertEffects};
use jangseung_server::engine::close_run::{CloseHost, ClosedRevert, RevertCall};
use jangseung_server::engine::create_reads::GitMemory;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_gateway::StopOutcome;
use jangseung_server::engine::terminal_run::{begin_terminal_run, ActiveRun, BeginOptions, Begun, EligibilityFacts, RunEffects, RunHost, RunSlot};
use jangseung_server::engine::terminal_watch::WatchView;
use jangseung_guard::test_weakening::Change;
use jangseung_io::change_tracker::{ChangeTracker, Fingerprinter, PendingFiles, TrackerOptions};
use jangseung_io::gate_host::{EffectFuture, GateEffects};
use jangseung_io::gate_state::{Gate, GateOptions, Outcome};
use jangseung_io::workspace_state::Workspace;
use jangseung_server::engine::terminal_verification::{Verification, VerificationError};
use jangseung_server::engine::turn_front::{FrontHost, GateEntry, TurnDeadline, WatchProbe};
use jangseung_server::engine::turn_gate::{turn_end_gate, GateStageHost, GateStageOutcome, PassEntry};
use jangseung_server::engine::turn_signals::{gate_signals, CheckingGuard, PendingViolation};
use jangseung_server::engine::violation_run::{Point, ViolationHost};
use jangseung_session::outcome::FinishedStatus;
use jangseung_session::status::{SessionState, SessionStatus};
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


fn status_of(host: &FakeFront) -> String {
    host.finished().expect("run_finished가 있어야 한다")["status"].as_str().unwrap().to_owned()
}

fn summary_of(host: &FakeFront) -> String {
    // 되돌린 결과를 말하는 꼬리는 닫기 조립의 몫이라 사유 앞쪽만 본다
    let text = host.finished().expect("run_finished가 있어야 한다")["summary"].as_str().unwrap().to_owned();
    text.split("\n\n바뀐 파일은 없었습니다.").next().unwrap().to_owned()
}

// ───────────────────────── 가짜 게이트 효과 ─────────────────────────

type EffectHook = Box<dyn FnMut() + Send>;

#[derive(Default)]
struct FakeEffects {
    events: Mutex<Vec<JsValue>>,
    /// 게이트가 이벤트를 낼 때(= 재시도로 끝나는 확인 중) 실행하는 끼어들기
    on_emit: Mutex<Option<EffectHook>>,
}

impl GateEffects for FakeEffects {
    fn emit(&self, event: &JsValue) -> Result<(), String> {
        guard(&self.events).push(event.clone());
        if let Some(hook) = guard(&self.on_emit).as_mut() {
            hook();
        }
        Ok(())
    }
    fn redact(&self, text: &str) -> String {
        text.to_owned()
    }
    fn test_changes(&self) -> EffectFuture<Vec<Change>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

// ───────────────────────── 가짜 게이트 단계 호스트 ─────────────────────────

struct FakeStage {
    front: Arc<FakeFront>,
    verification: Mutex<Option<Result<Arc<Verification>, VerificationError>>>,
    verify_sleep: Mutex<Duration>,
    effects: Mutex<Result<Arc<dyn GateEffects>, String>>,
    max_turns: Mutex<String>,
}

impl GateStageHost for FakeStage {
    fn front(&self) -> &dyn FrontHost {
        &*self.front
    }
    fn verification<'a>(&'a self, run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<Verification>, VerificationError>> {
        self.front.note("verification");
        self.front.fire("verification");
        let answer = guard(&self.verification).clone().expect("검증 준비 결과가 정해져 있어야 한다");
        let sleep = *guard(&self.verify_sleep);
        Box::pin(async move {
            run.ensure_verification(move || async move {
                if !sleep.is_zero() {
                    tokio::time::sleep(sleep).await;
                }
                answer
            })
            .await
        })
    }
    fn gate_effects<'a>(&'a self, _run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<dyn GateEffects>, String>> {
        self.front.note("effects");
        let answer = guard(&self.effects).clone();
        Box::pin(async move { answer })
    }
    fn max_turns_text(&self) -> String {
        guard(&self.max_turns).clone()
    }
}

/// `sync`가 읽을 변경 목록을 차례로 준다(끝나면 마지막 것을 되풀이한다)
struct Script {
    items: Vec<Vec<String>>,
    next: usize,
}

struct World {
    _tmp: tempfile::TempDir,
    front: Arc<FakeFront>,
    stage: Arc<FakeStage>,
    run: Arc<ActiveRun>,
    verification: Arc<Verification>,
    effects: Arc<FakeEffects>,
    syncs: Arc<Mutex<Script>>,
    root: std::path::PathBuf,
}

impl World {
    async fn new(max_attempts: u32, syncs: Vec<Vec<&str>>) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let workspace = Arc::new(Workspace::new(&root));
        let script = Arc::new(Mutex::new(Script { items: syncs.into_iter().map(|list| list.into_iter().map(str::to_owned).collect()).collect(), next: 0 }));
        let reader = script.clone();
        let pending: PendingFiles = Arc::new(move || {
            let answer = {
                let mut script = guard(&reader);
                let index = script.next.min(script.items.len().saturating_sub(1));
                script.next += 1;
                script.items.get(index).cloned().unwrap_or_default()
            };
            Box::pin(async move { Ok(answer) })
        });
        let fingerprint: Fingerprinter = Arc::new(|files: Vec<String>| Box::pin(async move { Ok(files.into_iter().map(|file| (file, "fp".to_owned())).collect()) }));
        let tracker = Arc::new(ChangeTracker::new(workspace.clone(), pending, TrackerOptions { tolerate_existing: false, fingerprint }));
        let project = js_json::parse_native(&format!(r#"{{"root":{:?},"spec":{{}},"managed":[]}}"#, root.to_string_lossy())).unwrap();
        let gate = Gate::create(GateOptions { project, workspace: workspace.clone(), allow_breaking: false, max_verify_attempts: max_attempts, allow_check_changes: false, light: false, recheck: false }).await.unwrap();
        let verification = Arc::new(Verification { workspace, tracker, gate: Arc::new(gate), gate_tests: JsValue::Arr(Vec::new()) });
        let effects = Arc::new(FakeEffects::default());
        let front = FakeFront::new();
        let run = front.open("요청", false).await;
        let stage = Arc::new(FakeStage {
            front: front.clone(),
            verification: Mutex::new(Some(Ok(verification.clone()))),
            verify_sleep: Mutex::new(Duration::ZERO),
            effects: Mutex::new(Ok(effects.clone() as Arc<dyn GateEffects>)),
            max_turns: Mutex::new("30".to_owned()),
        });
        World { _tmp: tmp, front, stage, run, verification, effects, syncs: script, root }
    }

    /// 요구사항 문서에 사람 확인 기록을 위조한다(게이트가 재시도를 낸다)
    fn forge(&self) {
        let file = self.root.join("docs/requirements.md");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "## R1. 제목\n- 종류: api · 우선순위: must\n- 인수 조건:\n  - 하면 한다\n- 확인: 범수 · 2026-10-01 · 체크포인트 abc1234 · 메모 눈으로 봄\n").unwrap();
    }

    fn entry(&self, total: Duration) -> GateEntry {
        let checking = CheckingGuard::enter(&self.run).expect("checking을 세울 수 있어야 한다");
        GateEntry { checking, deadline: TurnDeadline::start(gate_signals(&self.front.stop, &self.run), Instant::now(), total), text: "마지막 답".to_owned() }
    }

    async fn gate(&self) -> GateStageOutcome {
        self.gate_within(Duration::from_secs(3300)).await
    }

    async fn gate_within(&self, total: Duration) -> GateStageOutcome {
        let outcome = tokio::time::timeout(TIMEOUT, turn_end_gate(&*self.stage, &self.run, self.entry(total))).await.expect("게이트 단계가 끝나지 않았습니다");
        outcome
    }

    fn sync_count(&self) -> usize {
        guard(&self.syncs).next
    }
}

fn closed(outcome: GateStageOutcome) -> StopOutcome {
    match outcome {
        GateStageOutcome::Closed(reply) => reply,
        other => panic!("닫혔어야 한다: {other:?}"),
    }
}

fn feedback(outcome: GateStageOutcome) -> String {
    match outcome {
        GateStageOutcome::Feedback(StopOutcome { feedback: Some(text), message: None }) => text,
        other => panic!("재시도(feedback)여야 한다: {other:?}"),
    }
}

fn passed(outcome: GateStageOutcome) -> PassEntry {
    match outcome {
        GateStageOutcome::Pass(entry) => entry,
        other => panic!("통과여야 한다: {other:?}"),
    }
}

const VIOLATION_PREFIX: &str = "[jangseung] 검증을 우회할 수 있는 일이 감지되어 이 요청을 실패로 닫습니다: ";
const UNKNOWN_VERDICT: &str = "[jangseung] 검증 결과의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다";

// ───────────────────────── 가짜 저장 효과 ─────────────────────────

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const PREV: &str = "fedcba9876543210fedcba9876543210fedcba98";
const STALE: &str = "1111111111111111111111111111111111111111";

use jangseung_io::gate_state::GateSnapshot;
use jangseung_server::engine::checkpoint_commit::{CommitError, CommitFacts, CommitFailure, CommitOutcome, OtherFailure};
use jangseung_server::engine::checkpoint_save::{Reconciled, SaveEffects, SaveRequest};
use jangseung_server::engine::close_run::{abandon_terminal_run, Abandon};
use jangseung_server::engine::turn_save::{commit_facts_of, turn_end_save, SaveStageHost};
use jangseung_session::git_realign::Memory;
use jangseung_session::terminal::EndStatus;
use serde_json::json;

/// 커밋이 부를 때 하는 일
#[derive(Clone)]
enum Plan {
    /// 체크포인트를 남긴다(`on_committed`를 부른 뒤)
    Land,
    /// 남길 변경이 없다
    NoChange,
    /// 커밋이 실패한다(`on_committed`를 부르지 않는다)
    Fail(CommitError),
    /// `on_committed`를 부른 뒤 패닉한다
    LandThenPanic,
    /// 커밋을 시작하기 전에 패닉한다
    Panic,
    /// 끝나지 않는다
    Hang,
}

/// 커밋이 받은 것
#[derive(Clone, Debug)]
struct Seen {
    facts: CommitFacts,
    tracked: std::collections::BTreeMap<String, String>,
    tracked_again: std::collections::BTreeMap<String, String>,
    request: String,
    run_id: String,
    /// 커밋을 부른 순간 이 실행의 단계가 `저장 중`이었는가
    saving: bool,
    gate_checks: usize,
}

struct FakeSave {
    run: Arc<ActiveRun>,
    front: Arc<FakeFront>,
    plan: Mutex<Plan>,
    seen: Mutex<Option<Seen>>,
    commits: AtomicUsize,
    /// 커밋 안에서(끝내기 전에) 한 번 하는 일: 저장 중 위반·취소·닫기 같은 끼어들기
    during: Mutex<Option<Hook>>,
    /// `violation()`을 읽은 직후 한 번 하는 일
    after_violation_read: Mutex<Option<Hook>>,
    /// 처음 몇 번의 `record_checkpoint`를 실패시키는가(남은 체크포인트를 맞추는 두 번째 기록은 성공한다)
    record_failures: AtomicUsize,
    snapshot_head: Mutex<Result<Option<String>, String>>,
    latest: Mutex<Result<Option<Value>, String>>,
    head_state: Mutex<Result<HeadState, String>>,
    stopped: AtomicBool,
    /// `HeadMoved` 때 되돌리기가 실행을 실패로 닫는가
    reconcile_closes: AtomicBool,
    reconciles: AtomicUsize,
    log: Log,
}

impl FakeSave {
    fn new(run: Arc<ActiveRun>, front: Arc<FakeFront>) -> Arc<Self> {
        let log = front.log.clone();
        Arc::new(FakeSave {
            run,
            front,
            plan: Mutex::new(Plan::Land),
            seen: Mutex::new(None),
            commits: AtomicUsize::new(0),
            during: Mutex::new(None),
            after_violation_read: Mutex::new(None),
            record_failures: AtomicUsize::new(0),
            snapshot_head: Mutex::new(Ok(Some(PREV.to_owned()))),
            latest: Mutex::new(Ok(Some(json!({"sha": SHA, "shortSha": "0123456"})))),
            head_state: Mutex::new(Ok(HeadState { head: SHA.to_owned(), branch: Some("main".to_owned()) })),
            stopped: AtomicBool::new(false),
            reconcile_closes: AtomicBool::new(true),
            reconciles: AtomicUsize::new(0),
            log,
        })
    }

    fn push(&self, line: impl Into<String>) {
        guard(&self.log).push(line.into());
    }

    fn plan(&self, plan: Plan) {
        *guard(&self.plan) = plan;
    }

    fn during(&self, action: impl FnOnce() + Send + 'static) {
        *guard(&self.during) = Some(Box::new(action));
    }

    fn seen(&self) -> Seen {
        guard(&self.seen).clone().expect("커밋이 불렸어야 한다")
    }
}

fn committed_outcome() -> CommitOutcome {
    CommitOutcome::Committed {
        checkpoint: json!({"sha": SHA, "shortSha": "0123456", "files": ["a.txt"]}),
        sha: SHA.to_owned(),
        committed_sha: SHA.to_owned(),
        subject: "feat: 시험".to_owned(),
        trailers: vec!["Workflow-Passed: implement".to_owned()],
        previous_head: PREV.to_owned(),
        spec_changed: false,
        excluded_changed: Vec::new(),
        reload_project: false,
    }
}

impl SaveEffects for FakeSave {
    fn commit<'a>(&'a self, request: &'a SaveRequest<'a>) -> BoxFut<'a, Result<CommitOutcome, CommitError>> {
        self.commits.fetch_add(1, Ordering::SeqCst);
        self.push("commit");
        let saving = self.front.state().terminal_run_saving(self.run.ticket);
        *guard(&self.seen) = Some(Seen {
            facts: request.facts.clone(),
            tracked: (request.tracked)(),
            tracked_again: (request.tracked)(),
            request: request.request.to_owned(),
            run_id: request.run_id.to_owned(),
            saving,
            gate_checks: request.gate_checks.as_ref().map_or(0, Vec::len),
        });
        let plan = guard(&self.plan).clone();
        let on_committed = request.on_committed.clone();
        let during = guard(&self.during).take();
        Box::pin(async move {
            if let Some(action) = during {
                action();
            }
            match plan {
                Plan::Land => {
                    (on_committed.expect("on_committed가 있어야 한다"))(SHA).unwrap();
                    Ok(committed_outcome())
                }
                Plan::NoChange => Ok(CommitOutcome::NoChange { excluded_changed: Vec::new(), refreshed: false, reload_project: false }),
                Plan::Fail(error) => Err(error),
                Plan::LandThenPanic => {
                    (on_committed.expect("on_committed가 있어야 한다"))(SHA).unwrap();
                    panic!("커밋 뒤 일부러 낸 패닉")
                }
                Plan::Panic => panic!("커밋 앞 일부러 낸 패닉"),
                Plan::Hang => {
                    std::future::pending::<()>().await;
                    unreachable!()
                }
            }
        })
    }
    fn head_state(&self) -> BoxFut<'_, Result<HeadState, String>> {
        let answer = guard(&self.head_state).clone();
        Box::pin(async move { answer })
    }
    fn latest_checkpoint(&self) -> BoxFut<'_, Result<Option<Value>, String>> {
        self.push("list");
        let answer = guard(&self.latest).clone();
        Box::pin(async move { answer })
    }
    fn snapshot_head(&self) -> Result<Option<String>, String> {
        guard(&self.snapshot_head).clone()
    }
    fn record_checkpoint<'a>(&'a self, _run_id: &'a str, checkpoint: &'a Value, _trailers: &'a [String], _memory: Option<Memory>) -> BoxFut<'a, Result<(), String>> {
        self.push("record");
        let failing = self.record_failures.load(Ordering::SeqCst);
        let answer = if failing > 0 {
            self.record_failures.store(failing - 1, Ordering::SeqCst);
            Err("기록 실패".to_owned())
        } else {
            Ok(())
        };
        if answer.is_ok() {
            *guard(&self.snapshot_head) = Ok(checkpoint["sha"].as_str().map(str::to_owned));
        }
        Box::pin(async move { answer })
    }
    fn ignored_changed_since<'a>(&'a self, _sha: &'a str) -> BoxFut<'a, Result<Vec<String>, String>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn notice(&self, text: &str) {
        self.push(format!("save-notice:{text}"));
    }
    fn reload_project(&self) -> BoxFut<'_, bool> {
        Box::pin(async { true })
    }
    fn screen_project(&self) -> Result<(), Vec<String>> {
        Ok(())
    }
    fn schedule_change_size(&self, _sha: &str) {}
    fn collect_test_reports(&self, _checks: &[JsValue]) {
        self.push("collect");
    }
    fn note_gate_checks(&self, _checks: Vec<JsValue>) {
        self.push("note_checks");
    }
    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }
    fn reattach(&self) -> bool {
        self.push("reattach");
        self.front.state().reattach_terminal_run(self.run.ticket)
    }
    fn reconcile_terminal_git(&self) -> BoxFut<'_, Reconciled> {
        self.reconciles.fetch_add(1, Ordering::SeqCst);
        self.push("reconcile");
        Box::pin(async move {
            if !self.reconcile_closes.load(Ordering::SeqCst) {
                return Reconciled { failed: false, summary: String::new() };
            }
            // 진짜 되돌리기(`reconcile_terminal_git`)와 같이 실행을 실패로 닫는다
            let reason = "[jangseung] HEAD가 움직여 되돌리고 실패로 닫습니다";
            let summary = abandon_terminal_run(&*self.front.violation.close, &self.run, &Abandon { status: EndStatus::Failed, reason: Some(reason), platform_failure: None, outcome_known: false }).await;
            Reconciled { failed: true, summary }
        })
    }
    fn violation(&self) -> Option<String> {
        self.push("violation");
        let read = self.run.terminal().violation.clone();
        if let Some(action) = guard(&self.after_violation_read).take() {
            action();
        }
        read
    }
}

// ───────────────────────── 가짜 저장 단계 호스트 ─────────────────────────

struct FakeSaveStage {
    stage: Arc<FakeStage>,
    save: Arc<FakeSave>,
    /// 저장 효과를 만들지 못하게 한다
    effects_error: Mutex<Option<String>>,
    effects_panic: AtomicBool,
    effect_calls: AtomicUsize,
}

impl SaveStageHost for FakeSaveStage {
    fn gate_host(&self) -> &dyn GateStageHost {
        &*self.stage
    }
    fn save_effects<'a>(&'a self, _run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<dyn SaveEffects>, String>> {
        self.effect_calls.fetch_add(1, Ordering::SeqCst);
        self.stage.front.note("save_effects");
        assert!(!self.effects_panic.load(Ordering::SeqCst), "저장 효과를 만들다 일부러 낸 패닉");
        let error = guard(&self.effects_error).clone();
        let effects = self.save.clone();
        Box::pin(async move { error.map_or(Ok(effects as Arc<dyn SaveEffects>), Err) })
    }
}

struct Sw {
    w: World,
    save: Arc<FakeSave>,
    host: Arc<FakeSaveStage>,
}

fn snapshot(checks: Vec<JsValue>, stages: &[&str], verified: bool) -> GateSnapshot {
    GateSnapshot {
        attempts: 1,
        platform_failure: None,
        report: Some(js_json::parse_native(r#"{"ok":true,"contracts":[]}"#).unwrap()),
        checks,
        passed_stages: stages.iter().map(|stage| (*stage).to_owned()).collect(),
        skipped_stages: Vec::new(),
        verified,
        last_outcome: Some(Outcome::Pass),
        passed_at_turn_limit: false,
    }
}

fn check(stage: &str, name: &str, ok: bool, detail: Option<&str>) -> JsValue {
    js_json::object(vec![("stage", Some(JsValue::str(stage))), ("name", Some(JsValue::str(name))), ("ok", Some(JsValue::Bool(ok))), ("detail", detail.map(JsValue::str)), ("extra", Some(JsValue::str("빠져야 한다")))])
}

fn table(files: &[(&str, &str)]) -> BTreeMap<String, String> {
    files.iter().map(|(file, print)| ((*file).to_owned(), (*print).to_owned())).collect()
}

use std::collections::BTreeMap;

impl Sw {
    async fn new() -> Sw {
        let w = World::new(3, vec![vec![]]).await;
        let save = FakeSave::new(w.run.clone(), w.front.clone());
        let host = Arc::new(FakeSaveStage { stage: w.stage.clone(), save: save.clone(), effects_error: Mutex::new(None), effects_panic: AtomicBool::new(false), effect_calls: AtomicUsize::new(0) });
        Sw { w, save, host }
    }

    /// 시험이 정한 값으로 통과를 만든다
    fn pass(&self, tracked: &[(&str, &str)], gate: GateSnapshot) -> PassEntry {
        PassEntry {
            entry: self.w.entry(Duration::from_secs(3300)),
            verification: self.w.verification.clone(),
            gate,
            tracked: table(tracked),
            started: Instant::now(),
            unsettled_attempts: 0,
            max_turns_reached: false,
        }
    }

    fn default_pass(&self) -> PassEntry {
        self.pass(&[("a.txt", "fp-a")], snapshot(vec![check("implement", "run", true, None)], &["implement", "run"], true))
    }

    async fn save(&self, pass: PassEntry) -> StopOutcome {
        tokio::time::timeout(TIMEOUT, turn_end_save(&*self.host, &self.w.run, pass)).await.expect("저장 단계가 끝나지 않았습니다")
    }

    async fn go(&self) -> StopOutcome {
        let pass = self.default_pass();
        self.save(pass).await
    }

    fn log(&self) -> Vec<String> {
        self.w.front.log()
    }

    fn commits(&self) -> usize {
        self.save.commits.load(Ordering::SeqCst)
    }

    /// 닫히지 않았으면 `Saving`이 남지 않았고, `checking`은 어떤 끝에서도 내려가 있다
    fn clean(&self) {
        assert!(!self.w.run.terminal().checking, "checking이 남았다");
        assert!(!self.w.front.state().terminal_run_saving(self.w.run.ticket), "단계가 저장 중으로 남았다");
        if self.w.front.closed(&self.w.run) {
            assert_eq!(self.w.front.state().terminal_busy(), None, "닫힌 실행의 점유가 풀리지 않았다");
        }
    }

    fn pending(&self) -> bool {
        self.w.front.violation.pending.is_set()
    }
}

fn done_message(short: &str) -> StopOutcome {
    StopOutcome { feedback: None, message: Some(format!("[jangseung] 검증 통과 — 체크포인트 {short}")) }
}

// ═════════════════════════ 통과 ═════════════════════════

#[tokio::test]
async fn 통과를_저장하고_통과로_닫는다_저장_앞에서_단계는_저장_중이고_끝나면_모두_내려간다() {
    let s = Sw::new().await;

    let answer = s.go().await;

    assert_eq!(answer, done_message("0123456"));
    let seen = s.save.seen();
    assert!(seen.saving, "커밋을 부르는 순간 단계는 저장 중이어야 한다(저장 앞의 쓰기를 막는다)");
    assert_eq!(seen.run_id, s.w.run.id);
    assert_eq!(seen.request, "요청");
    assert!(s.w.front.closed(&s.w.run));
    assert_eq!(status_of(&s.w.front), "done");
    assert_eq!(s.w.front.finished().unwrap()["summary"], "마지막 답", "결과 글은 마지막 답이다");
    assert_eq!(s.w.front.finished().unwrap()["unguardedWrites"], true, "이 컴퓨터 방식이 게이트를 통과했다(#850)");
    assert!(s.w.front.finished().unwrap().get("incomplete").is_none_or(Value::is_null));
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 1, "done 이벤트는 한 번");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "stage").count(), 1, "게이트가 검증했으면 checkpoint 단계를 알린다");
    s.clean();
    // `done`은 닫기 알림(`run_finished`)보다 앞이다
    let types: Vec<String> = s.w.front.events().iter().map(|event| format!("{}:{}", event["type"].as_str().unwrap(), event["event"]["type"].as_str().unwrap_or(""))).collect();
    let done = types.iter().position(|item| item == "agent:done").unwrap();
    let finished = types.iter().position(|item| item.starts_with("run_finished")).unwrap();
    assert!(done < finished, "{types:?}");
}

#[tokio::test]
async fn 커밋_사실은_게이트_스냅샷과_추적_표에서_한_번만_만든다() {
    let s = Sw::new().await;
    let checks = vec![check("implement", "run", true, Some("자세히")), check("run", "build", true, None)];
    let pass = s.pass(&[("a.txt", "fp-a"), ("b.txt", "fp-b")], snapshot(checks, &["implement", "run"], true));

    s.save(pass).await;

    let seen = s.save.seen();
    assert_eq!(seen.tracked, table(&[("a.txt", "fp-a"), ("b.txt", "fp-b")]), "게이트 뒤 마지막 동기화의 표 그대로");
    assert_eq!(seen.tracked, seen.tracked_again, "커밋이 몇 번 읽어도 같은 표다");
    assert_eq!(seen.facts.passed_stages, ["implement", "run"]);
    assert_eq!(seen.facts.verify_attempts, 1.0);
    assert_eq!(seen.facts.summary, "마지막 답");
    assert_eq!(seen.facts.incomplete, None);
    assert!(seen.facts.unguarded_writes);
    assert!(seen.facts.report_json.as_deref().unwrap().contains("contracts"));
    assert!(!seen.facts.report_unserializable);
    // 검사 목록은 stage·name·ok·detail만, 값이 없는 키는 쓰지 않는다
    assert_eq!(seen.facts.checks_json, r#"[{"stage":"implement","name":"run","ok":true,"detail":"자세히"},{"stage":"run","name":"build","ok":true}]"#);
    assert_eq!(seen.gate_checks, 2);
    s.clean();
}

#[tokio::test]
async fn 저장_앞의_표는_통과가_가져온_것이고_게이트_뒤_추적기가_바뀌어도_따라가지_않는다() {
    // 통과를 낸 뒤 추적기가 다른 동기화를 한 번 더 해도(= 검증하지 않은 파일이 생겨도) 저장이 견주는 표는 통과가 가져온 것이다
    let s = Sw::new().await;
    let pass = s.pass(&[("a.txt", "fp-a")], snapshot(vec![], &["implement"], false));
    let live_before = s.w.verification.tracker.tracked();

    s.save(pass).await;

    assert_eq!(s.save.seen().tracked, table(&[("a.txt", "fp-a")]));
    assert_ne!(s.save.seen().tracked, live_before, "시험의 전제: 추적기의 표와 통과가 가져온 표는 다르다");
    assert_eq!(s.w.sync_count(), 0, "저장 앞에서 추적기를 다시 동기화하지 않는다");
}

#[tokio::test]
async fn 게이트가_검증하지_않았으면_checkpoint_단계를_알리지_않는다() {
    let s = Sw::new().await;
    let pass = s.pass(&[], snapshot(vec![], &["implement"], false));

    s.save(pass).await;

    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "stage").count(), 0);
    assert_eq!(s.w.front.finished().unwrap().get("unguardedWrites"), None, "검사를 돌지 않은 실행에는 unguardedWrites를 붙이지 않는다");
}

#[tokio::test]
async fn 남길_변경이_없으면_체크포인트_없이_통과로_닫고_글이_다르다() {
    let s = Sw::new().await;
    s.save.plan(Plan::NoChange);
    let mut pass = s.default_pass();
    pass.entry.text = String::new();

    let answer = s.save(pass).await;

    assert_eq!(answer.message.as_deref(), Some("[jangseung] 검증 통과 — 남길 변경이 없어 체크포인트는 만들지 않았습니다"));
    assert_eq!(status_of(&s.w.front), "done");
    assert_eq!(s.w.front.finished().unwrap()["summary"], "바꾼 파일 없이 끝났습니다.");
    assert!(!s.log().iter().any(|line| line == "note_checks" || line == "record"), "{:?}", s.log());
    s.clean();
}

#[tokio::test]
async fn 답이_비어_있어도_체크포인트를_남기면_그_사실을_요약으로_쓴다() {
    let s = Sw::new().await;
    let mut pass = s.default_pass();
    pass.entry.text = String::new();

    s.save(pass).await;

    assert_eq!(s.w.front.finished().unwrap()["summary"], "검증을 통과해 체크포인트를 남겼습니다.");
    assert_eq!(s.save.seen().facts.summary, "");
}

#[tokio::test]
async fn 턴_상한에_닿아_게이트만_통과한_실행은_하다_만_것으로_표시한다() {
    let s = Sw::new().await;
    let mut pass = s.default_pass();
    pass.max_turns_reached = true;

    s.save(pass).await;

    assert_eq!(s.save.seen().facts.incomplete.as_deref(), Some("max_turns"), "커밋 트레일러가 읽는다");
    assert_eq!(s.w.front.finished().unwrap()["incomplete"], "max_turns");
    let done = s.w.front.events_of("agent").into_iter().find(|event| event["event"]["type"] == "done").unwrap();
    assert_eq!(done["event"]["result"]["incomplete"], "max_turns");
    assert_eq!(status_of(&s.w.front), "done");
}

#[tokio::test]
async fn 실행의_턴_상한_표시가_서_있으면_통과가_가져오지_않아도_표시한다() {
    let s = Sw::new().await;
    s.w.run.terminal().limit_reason = Some("max_turns");

    s.go().await;

    assert_eq!(s.save.seen().facts.incomplete.as_deref(), Some("max_turns"));
}

#[tokio::test]
async fn 게이트_단계가_낸_통과를_그대로_받아_저장까지_이어진다() {
    let s = Sw::new().await;
    let pass = passed(s.w.gate().await);
    assert!(s.w.run.terminal().checking, "통과는 checking을 쥔 채 온다");

    let answer = s.save(pass).await;

    assert_eq!(answer, done_message("0123456"));
    assert_eq!(s.save.seen().facts.passed_stages, s.w.verification.gate.snapshot().passed_stages);
    s.clean();
}

// ═════════════════════════ 저장 앞에서 막힘 ═════════════════════════

/// 저장하지 않고 닫은 갈래의 공통 확인
fn not_saved(s: &Sw) {
    assert_eq!(s.commits(), 0, "저장하지 않아야 한다");
    assert!(!s.log().iter().any(|line| line == "commit"), "{:?}", s.log());
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0, "done을 내지 않았다");
    assert!(s.w.front.closed(&s.w.run));
    s.clean();
}

#[tokio::test]
async fn 세션에_미룬_위반이_있으면_저장하지_않고_위반으로_닫는다() {
    let s = Sw::new().await;
    s.w.front.violation.pending.put("몰래 쓴 파일");

    let answer = s.go().await;

    assert_eq!(answer.message.as_deref().map(|text| text.contains("몰래 쓴 파일")), Some(true), "{answer:?}");
    assert_eq!(status_of(&s.w.front), "failed");
    assert!(summary_of(&s.w.front).starts_with(VIOLATION_PREFIX), "{}", summary_of(&s.w.front));
    assert!(!s.pending(), "가져가서 처리했다");
    not_saved(&s);
}

#[tokio::test]
async fn 세션이_멈추는_중이면_저장하지_않고_취소로_닫는다() {
    let s = Sw::new().await;
    s.w.front.stop.cancel();

    let answer = s.go().await;

    assert_eq!(answer, StopOutcome::default());
    assert_eq!(status_of(&s.w.front), "cancelled");
    assert_eq!(summary_of(&s.w.front), "세션을 멈췄습니다.");
    not_saved(&s);
}

#[tokio::test]
async fn 실행이_취소됐으면_저장하지_않고_취소로_닫고_되돌린다() {
    let s = Sw::new().await;
    s.w.run.cancel.cancel();

    s.go().await;

    assert_eq!(status_of(&s.w.front), "cancelled");
    assert!(s.log().iter().any(|line| line.starts_with("revert:")), "취소로 닫으면 되돌린다: {:?}", s.log());
    not_saved(&s);
}

#[tokio::test]
async fn 한도로_멈추는_중이면_취소_신호가_서기_전이어도_저장하지_않는다() {
    // 한도 판정은 단계를 `취소 중`으로 바꾸고 표시를 적은 뒤에야 취소 신호를 세운다. 그 사이에 저장 중으로 넘어가면 안 된다
    let s = Sw::new().await;
    s.w.run.terminal().limit_reason = Some("budget");
    assert!(s.w.front.state().set_phase(s.w.run.ticket, jangseung_session::claim::Phase::Cancelling));
    assert!(!s.w.run.cancel.is_cancelled(), "시험의 전제: 취소 신호는 아직 서지 않았다");

    s.go().await;

    assert_eq!(status_of(&s.w.front), "cancelled");
    not_saved(&s);
}

#[tokio::test]
async fn 턴_상한이_지났으면_저장하지_않고_실패로_닫는다() {
    let s = Sw::new().await;
    let pass = s.default_pass();
    pass.entry.deadline.signals().turn_deadline.cancel();

    s.save(pass).await;

    assert_eq!(status_of(&s.w.front), "failed");
    assert!(summary_of(&s.w.front).contains("시간") || summary_of(&s.w.front).contains("상한"), "{}", summary_of(&s.w.front));
    not_saved(&s);
}

#[tokio::test]
async fn 실행에_위반이_적혀_있으면_저장하지_않고_위반으로_닫는다() {
    let s = Sw::new().await;
    s.w.run.terminal().violation = Some("감시가 찾은 것".to_owned());

    s.go().await;

    assert_eq!(status_of(&s.w.front), "failed");
    assert!(summary_of(&s.w.front).starts_with(&format!("{VIOLATION_PREFIX}감시가 찾은 것")), "{}", summary_of(&s.w.front));
    assert_eq!(s.w.run.terminal().violation, None, "위반으로 닫는 쪽이 가져갔다");
    not_saved(&s);
}

#[tokio::test]
async fn 이미_다른_길로_닫힌_실행은_저장하지_않고_위반만_다음_실행으로_넘긴다() {
    let s = Sw::new().await;
    s.w.run.terminal().violation = None;
    // 다른 쪽이 먼저 닫았다(통과 판정과 저장 사이): 닫힌 실행에 남은 위반은 사라지지 않는다
    abandon_terminal_run(&*s.w.front.violation.close, &s.w.run, &Abandon { status: EndStatus::Cancelled, reason: None, platform_failure: None, outcome_known: false }).await;
    s.w.run.terminal().violation = Some("닫힌 뒤에 남은 위반".to_owned());
    guard(&s.w.front.log).clear();

    let answer = s.go().await;

    assert_eq!(answer, StopOutcome::default());
    assert_eq!(s.commits(), 0);
    assert!(s.pending(), "남은 위반을 다음 실행의 몫으로 넘겼다");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0);
    s.clean();
}

#[tokio::test]
async fn 저장_효과를_만들지_못하면_저장하지_않고_오류로_닫는다() {
    let s = Sw::new().await;
    *guard(&s.host.effects_error) = Some("세션이 없습니다".to_owned());

    let answer = s.go().await;

    assert_eq!(s.commits(), 0);
    assert_eq!(status_of(&s.w.front), "error");
    assert!(summary_of(&s.w.front).contains("검증을 끝내지 못했습니다: 세션이 없습니다"), "{}", summary_of(&s.w.front));
    assert!(answer.message.is_some());
    s.clean();
}

#[tokio::test]
async fn 저장_효과를_만들다_패닉해도_실행은_닫히고_checking은_내려간다() {
    let s = Sw::new().await;
    s.host.effects_panic.store(true, Ordering::SeqCst);

    s.go().await;

    assert_eq!(s.commits(), 0);
    assert_eq!(status_of(&s.w.front), "error");
    assert!(summary_of(&s.w.front).contains("저장 중 비정상 종료"), "{}", summary_of(&s.w.front));
    assert!(s.w.front.closed(&s.w.run));
    s.clean();
}

// ═════════════════════════ 저장하는 동안·저장 뒤 ═════════════════════════

#[tokio::test]
async fn 저장하는_동안_위반이_접수되면_체크포인트는_두고_통과로_닫지_않는다() {
    let s = Sw::new().await;
    let run = s.w.run.clone();
    // 저장 중 접수는 실행에 적는다(`Intake::Saving`)
    s.save.during(move || run.terminal().violation = Some("저장 중에 감지".to_owned()));

    let answer = s.go().await;

    assert_eq!(s.commits(), 1);
    assert_eq!(status_of(&s.w.front), "failed", "통과가 아니다");
    let summary = summary_of(&s.w.front);
    assert!(summary.starts_with(&format!("{VIOLATION_PREFIX}저장 중에 감지")), "{summary}");
    assert!(summary.contains("체크포인트 0123456로 남겼고"), "남긴 체크포인트를 사유에 적는다: {summary}");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0, "done을 내지 않았다");
    assert!(answer.message.is_some());
    assert_eq!(s.w.run.terminal().violation, None, "위반으로 닫는 쪽이 가져갔다");
    s.clean();
}

#[tokio::test]
async fn 저장_판정을_읽은_뒤_닫기_전에_위반이_와도_통과로_닫히지_않는다() {
    // 저장이 위반을 읽은 직후(= `Settle` 판정이 난 뒤) 접수가 끼어든다. 닫기를 시작하는 잠금이 위반을 읽어 막는다
    let s = Sw::new().await;
    let run = s.w.run.clone();
    *guard(&s.save.after_violation_read) = Some(Box::new(move || run.terminal().violation = Some("판정 뒤에 온 위반".to_owned())));

    s.go().await;

    assert_eq!(status_of(&s.w.front), "failed");
    assert!(summary_of(&s.w.front).starts_with(&format!("{VIOLATION_PREFIX}판정 뒤에 온 위반")), "{}", summary_of(&s.w.front));
    assert!(summary_of(&s.w.front).contains("체크포인트 0123456로 남겼고"), "{}", summary_of(&s.w.front));
    assert_eq!(s.w.run.terminal().violation, None);
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0);
    s.clean();
}

#[tokio::test]
async fn 저장하는_동안_세션에_미룬_위반이_담기면_통과로_닫지_않는다() {
    let s = Sw::new().await;
    let front = s.w.front.clone();
    s.save.during(move || {
        front.violation.pending.put("저장 중 취소 중에 온 위반");
    });

    s.go().await;

    assert_eq!(status_of(&s.w.front), "failed");
    assert!(summary_of(&s.w.front).starts_with(&format!("{VIOLATION_PREFIX}저장 중 취소 중에 온 위반")), "{}", summary_of(&s.w.front));
    assert!(!s.pending());
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0);
    s.clean();
}

#[tokio::test]
async fn 저장하는_동안_실행_취소_신호가_서면_통과로_닫지_않고_취소로_닫는다() {
    let s = Sw::new().await;
    let run = s.w.run.clone();
    s.save.during(move || run.cancel.cancel());

    s.go().await;

    assert_eq!(s.commits(), 1);
    assert_eq!(status_of(&s.w.front), "cancelled");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0);
    s.clean();
}

#[tokio::test]
async fn 저장하는_동안_다른_쪽이_실행을_닫으면_통과_글을_돌려주지_않고_남은_위반을_넘긴다() {
    let s = Sw::new().await;
    let (close, run) = (s.w.front.violation.close.clone(), s.w.run.clone());
    s.save.during(move || {
        // 닫기는 비동기라 닫기 시작(`begin_terminal_close`)만 한다: 다른 쪽이 먼저 닫기를 시작한 순간이다
        close.host.state().begin_terminal_close(run.ticket, jangseung_session::terminal::CloseKind::Settle(FinishedStatus::Cancelled)).expect("닫기를 시작해야 한다");
        run.terminal().violation = Some("닫힌 뒤에 남은 위반".to_owned());
    });

    let answer = s.go().await;

    assert_eq!(answer, StopOutcome::default(), "닫히지 않은 통과 글을 내지 않는다");
    assert!(s.pending(), "닫은 쪽이 가져가지 않은 위반은 다음 실행으로 간다");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0);
}

#[tokio::test]
async fn 위반_없이_저장하는_동안_다른_쪽이_실행을_닫으면_통과_글도_done_이벤트도_내지_않는다() {
    let s = Sw::new().await;
    let (close, run) = (s.w.front.violation.close.clone(), s.w.run.clone());
    s.save.during(move || {
        close.host.state().begin_terminal_close(run.ticket, jangseung_session::terminal::CloseKind::Settle(FinishedStatus::Cancelled)).expect("닫기를 시작해야 한다");
    });

    let answer = s.go().await;

    assert_eq!(answer, StopOutcome::default(), "닫은 쪽이 따로 있으니 통과했다고 말하지 않는다");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 1, "done 이벤트는 닫기 시작 전에 이미 나갔다(닫는 쪽이 따로 있어 더 내지 않는다)");
}

#[tokio::test]
async fn 위반_없이_이미_다른_길로_닫힌_실행은_저장하지_않고_통과_글도_내지_않는다() {
    let s = Sw::new().await;
    abandon_terminal_run(&*s.w.front.violation.close, &s.w.run, &Abandon { status: EndStatus::Cancelled, reason: None, platform_failure: None, outcome_known: false }).await;
    guard(&s.w.front.log).clear();

    let answer = s.go().await;

    assert_eq!(answer, StopOutcome::default());
    assert_eq!(s.commits(), 0, "닫힌 실행은 저장하지 않는다");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0);
}

// ═════════════════════════ Moved ═════════════════════════

fn staged_mismatch(files: &[&str]) -> CommitError {
    CommitError { failure: CommitFailure::StagedMismatch { files: files.iter().map(|file| (*file).to_owned()).collect() }, committed_sha: None }
}

#[tokio::test]
async fn 통과시킨_뒤_내용이_바뀌면_게이트_밖_사유로_세고_실행을_연_채_피드백을_돌려준다() {
    let s = Sw::new().await;
    s.save.plan(Plan::Fail(staged_mismatch(&["a.txt", "b.txt"])));

    let answer = s.go().await;

    let text = answer.feedback.clone().expect("재시도여야 한다");
    assert!(text.contains("검증하는 동안 바뀐 파일이 있어 통과로 인정하지 않았습니다.") && text.contains("- a.txt") && text.contains("- b.txt"), "{text}");
    assert_eq!(answer.message, None);
    assert_eq!(s.w.run.terminal().unsettled_attempts, 1);
    assert_eq!(s.w.run.terminal().committed_sha, None);
    assert!(!s.w.front.closed(&s.w.run), "실행은 열려 있다");
    assert!(s.w.front.state().open_run().is_some(), "단계가 진행으로 돌아왔다");
    assert_eq!(s.w.run.terminal().last_feedback.as_deref(), Some(text.as_str()));
    assert!(s.log().iter().any(|line| line == "reattach"));
    assert!(!s.log().iter().any(|line| line.starts_with("revert:")), "되돌리지 않는다");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0);
    s.clean();
}

#[tokio::test]
async fn 바뀜이_재시도_상한을_비켜_가지_못한다_게이트_밖_횟수와_합쳐_소진으로_닫는다() {
    let s = Sw::new().await;
    s.w.run.terminal().unsettled_attempts = 2;
    s.save.plan(Plan::Fail(staged_mismatch(&["a.txt"])));

    let answer = s.go().await;

    assert_eq!(answer.feedback, None, "피드백으로 열어 두지 않는다");
    assert_eq!(s.w.run.terminal().unsettled_attempts, 3);
    assert_eq!(status_of(&s.w.front), "failed");
    assert!(summary_of(&s.w.front).contains("검증하는 동안 파일이 계속 바뀌어 통과시키지 않았습니다: a.txt"), "{}", summary_of(&s.w.front));
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "failed").count(), 1, "failed 이벤트");
    assert!(s.log().iter().any(|line| line.starts_with("revert:")), "소진은 되돌린다");
    s.clean();
}

#[tokio::test]
async fn 바뀜으로_돌려보낸_뒤에도_세션의_미룬_위반이_와_있으면_피드백으로_열어_두지_않는다() {
    let s = Sw::new().await;
    s.save.plan(Plan::Fail(staged_mismatch(&["a.txt"])));
    let front = s.w.front.clone();
    s.save.during(move || {
        front.violation.pending.put("되붙이기 전에 온 위반");
    });

    let answer = s.go().await;

    assert_eq!(answer.feedback, None);
    assert_eq!(status_of(&s.w.front), "failed");
    assert!(summary_of(&s.w.front).starts_with(VIOLATION_PREFIX), "{}", summary_of(&s.w.front));
    s.clean();
}

#[tokio::test]
async fn 바뀜_뒤_재시도에서_다른_쪽이_이미_닫았으면_피드백을_보내지_않는다() {
    let s = Sw::new().await;
    s.save.plan(Plan::Fail(staged_mismatch(&["a.txt"])));
    let (close, run) = (s.w.front.violation.close.clone(), s.w.run.clone());
    s.save.during(move || {
        close.host.state().begin_terminal_close(run.ticket, jangseung_session::terminal::CloseKind::Settle(FinishedStatus::Cancelled)).expect("닫기를 시작해야 한다");
    });

    let answer = s.go().await;

    assert_eq!(answer, StopOutcome::default());
    assert!(!s.w.run.terminal().checking);
}

// ═════════════════════════ Closed·Failed(catch) ═════════════════════════

fn head_moved() -> CommitError {
    CommitError { failure: CommitFailure::HeadMoved { expected: PREV.to_owned(), actual: STALE.to_owned() }, committed_sha: None }
}

fn other(message: &str, committed: Option<&str>) -> CommitError {
    CommitError { failure: CommitFailure::Other(OtherFailure::Io(message.to_owned())), committed_sha: committed.map(str::to_owned) }
}

#[tokio::test]
async fn 저장_중_head가_움직여_되돌리기가_실행을_닫았으면_그_글로_돌려주고_위반을_넘긴다() {
    let s = Sw::new().await;
    s.save.plan(Plan::Fail(head_moved()));
    // 되돌리는 동안 실행에 위반이 적혀 있었다(닫은 쪽이 가져가지 않는 길)
    s.w.run.terminal().violation = None;

    let answer = s.go().await;

    assert_eq!(s.save.reconciles.load(Ordering::SeqCst), 1);
    assert_eq!(status_of(&s.w.front), "failed");
    assert!(answer.message.as_deref().unwrap().contains("HEAD가 움직여 되돌리고 실패로 닫습니다"), "{answer:?}");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0);
    s.clean();
}

#[tokio::test]
async fn head가_움직였는데_되돌리기가_닫지_않았으면_오류로_닫고_체크포인트는_없다() {
    let s = Sw::new().await;
    s.save.plan(Plan::Fail(head_moved()));
    s.save.reconcile_closes.store(false, Ordering::SeqCst);

    s.go().await;

    assert_eq!(status_of(&s.w.front), "error");
    assert!(summary_of(&s.w.front).contains("검증을 끝내지 못했습니다: HEAD가 기억한 곳"), "{}", summary_of(&s.w.front));
    assert!(!s.log().iter().any(|line| line.starts_with("save-notice:")), "남은 체크포인트가 없다");
    s.clean();
}

#[tokio::test]
async fn 커밋_자체가_실패하면_오류로_닫고_되돌린다() {
    let s = Sw::new().await;
    s.save.plan(Plan::Fail(other("디스크가 가득 찼습니다", None)));

    let answer = s.go().await;

    assert_eq!(status_of(&s.w.front), "error");
    assert!(summary_of(&s.w.front).contains("검증을 끝내지 못했습니다: 디스크가 가득 찼습니다"), "{}", summary_of(&s.w.front));
    assert!(!summary_of(&s.w.front).contains("읽지 못해"), "남은 체크포인트를 읽은 일이 없으니 모른다는 말을 붙이지 않는다");
    assert!(answer.message.is_some());
    assert!(s.log().iter().any(|line| line.starts_with("revert:")));
    assert!(!s.log().iter().any(|line| line == "list"), "커밋하지 않았으면 남은 체크포인트를 읽지 않는다");
    s.clean();
}

#[tokio::test]
async fn 커밋은_올랐는데_뒤_단계가_실패하면_남은_체크포인트를_지키고_되돌리지_않고_알린다() {
    let s = Sw::new().await;
    s.save.record_failures.store(1, Ordering::SeqCst);
    // 저장이 던진 뒤 Git에서 읽은 마지막 체크포인트가 알려 준 커밋이다(`landed`)

    let answer = s.go().await;

    assert_eq!(status_of(&s.w.front), "failed");
    let summary = summary_of(&s.w.front);
    assert!(summary.starts_with("검증을 통과해 체크포인트 0123456를 남겼지만 그 뒤 단계에서 오류가 나 실행을 실패로 닫습니다. 체크포인트와 작업 복사본은 되돌리지 않았습니다: "), "{summary}");
    assert_eq!(answer.message.as_deref(), Some(format!("[jangseung] {}", summary_of(&s.w.front)).as_str()));
    assert!(s.log().iter().any(|line| line.starts_with("notice:[jangseung] 검증을 통과해 체크포인트 0123456를 남겼지만")), "알림을 낸다: {:?}", s.log());
    assert!(!s.log().iter().any(|line| line.starts_with("revert:")), "남은 체크포인트를 되돌리지 않는다");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0);
    s.clean();
}

#[tokio::test]
async fn 남은_체크포인트를_읽지_못하면_모른다고_적고_남았다고_보지_않는다() {
    let s = Sw::new().await;
    s.save.record_failures.store(1, Ordering::SeqCst);
    *guard(&s.save.latest) = Err("git을 읽지 못함".to_owned());

    s.go().await;

    assert_eq!(status_of(&s.w.front), "error");
    assert!(summary_of(&s.w.front).contains("(저장이 남긴 체크포인트가 있는지 Git에서 읽지 못해 확인하지 못했습니다)"), "{}", summary_of(&s.w.front));
    assert!(s.log().iter().any(|line| line.starts_with("revert:")), "남았다고 보지 않으니 되돌린다");
    s.clean();
}

#[tokio::test]
async fn 지금_head가_알려_준_커밋이_아니면_남지_않은_것이다_엉뚱한_sha로_읽지_않는다() {
    let s = Sw::new().await;
    s.save.record_failures.store(1, Ordering::SeqCst);
    *guard(&s.save.latest) = Ok(Some(json!({"sha": STALE, "shortSha": "1111111"})));

    s.go().await;

    assert_eq!(status_of(&s.w.front), "error");
    assert!(!summary_of(&s.w.front).starts_with("검증을 통과해 체크포인트"), "{}", summary_of(&s.w.front));
    assert!(!summary_of(&s.w.front).contains("읽지 못해 확인하지 못했습니다"), "다른 커밋이 HEAD인 것은 읽은 것이다");
    assert!(s.log().iter().any(|line| line.starts_with("revert:")), "남지 않았으니 되돌린다");
    s.clean();
}

#[tokio::test]
async fn 세션이_멈춘_뒤_저장이_던지면_멈춤이_먼저라_취소로_닫고_남은_체크포인트를_읽지_않는다() {
    let s = Sw::new().await;
    s.save.record_failures.store(1, Ordering::SeqCst);
    let stop = s.w.front.stop.clone();
    s.save.during(move || stop.cancel());
    s.save.stopped.store(true, Ordering::SeqCst);

    s.go().await;

    assert_eq!(status_of(&s.w.front), "cancelled");
    assert_eq!(summary_of(&s.w.front), "세션을 멈췄습니다.");
    assert!(!s.log().iter().any(|line| line == "list"), "멈춘 세션은 읽지 않는다");
    s.clean();
}

#[tokio::test]
async fn 커밋_뒤_세션이_멈추면_알려_준_sha가_있어도_남은_체크포인트를_읽지_않는다() {
    let s = Sw::new().await;
    s.save.plan(Plan::LandThenPanic);
    let stop = s.w.front.stop.clone();
    s.save.during(move || stop.cancel());

    s.go().await;

    assert_eq!(status_of(&s.w.front), "cancelled");
    assert!(!s.log().iter().any(|line| line == "list"), "멈춘 세션은 sha가 있어도 읽지 않는다: {:?}", s.log());
    s.clean();
}

#[tokio::test]
async fn 저장이_패닉해도_실행이_열린_채_남지_않고_닫는다() {
    let s = Sw::new().await;
    s.save.plan(Plan::Panic);

    s.go().await;

    assert_eq!(status_of(&s.w.front), "error");
    assert!(summary_of(&s.w.front).contains("저장 중 비정상 종료: 커밋 앞 일부러 낸 패닉"), "{}", summary_of(&s.w.front));
    assert!(s.w.front.closed(&s.w.run));
    s.clean();
}

#[tokio::test]
async fn 커밋_뒤_패닉하면_알려_준_sha로_남은_체크포인트를_읽어_지킨다() {
    let s = Sw::new().await;
    s.save.plan(Plan::LandThenPanic);

    s.go().await;

    assert_eq!(status_of(&s.w.front), "failed");
    assert!(summary_of(&s.w.front).starts_with("검증을 통과해 체크포인트 0123456를 남겼지만"), "{}", summary_of(&s.w.front));
    assert!(!s.log().iter().any(|line| line.starts_with("revert:")), "이미 검증을 지난 체크포인트를 되돌리지 않는다");
    s.clean();
}

#[tokio::test]
async fn 커밋_뒤_패닉했는데_저장_효과를_다시_만들지_못하면_모른다고_닫는다() {
    let s = Sw::new().await;
    s.save.plan(Plan::LandThenPanic);
    // 첫 호출(저장)은 성공하고 패닉 뒤 두 번째 호출(남은 체크포인트 읽기)만 실패한다
    let host = s.host.clone();
    s.save.during(move || *guard(&host.effects_error) = Some("다시 만들지 못함".to_owned()));

    s.go().await;

    assert_eq!(status_of(&s.w.front), "error");
    assert!(summary_of(&s.w.front).contains("(저장이 남긴 체크포인트가 있는지 Git에서 읽지 못해 확인하지 못했습니다)"), "{}", summary_of(&s.w.front));
    s.clean();
}

#[tokio::test]
async fn 앞_실행의_sha가_남아_있어도_이번_저장의_남은_체크포인트로_읽지_않는다() {
    let s = Sw::new().await;
    // 앞 시도가 남긴 sha. 이번 저장은 커밋하기 전에 패닉한다
    s.w.run.terminal().committed_sha = Some(STALE.to_owned());
    *guard(&s.save.latest) = Ok(Some(json!({"sha": STALE, "shortSha": "1111111"})));
    s.save.plan(Plan::Panic);

    s.go().await;

    assert_eq!(status_of(&s.w.front), "error", "낡은 sha로 남았다고 읽으면 되돌리지 않고 닫는다");
    assert!(!summary_of(&s.w.front).starts_with("검증을 통과해 체크포인트"), "{}", summary_of(&s.w.front));
    assert!(s.log().iter().any(|line| line.starts_with("revert:")));
    assert_eq!(s.w.run.terminal().committed_sha, None);
}

// ═════════════════════════ 위반이 사라지지 않는다 ═════════════════════════

#[tokio::test]
async fn 위반이_아닌_이유로_닫는_모든_길_뒤에_실행에_남은_위반을_다음_실행으로_넘긴다() {
    // 저장 중에 실행에 적힌 위반이 있고(`Intake::Saving`) 저장이 위반이 아닌 이유로 끝난다. 위반으로 닫는 길(돌려보내기 앞의 재확인)은 위반으로 닫고, 나머지는 다음 실행으로 넘긴다
    let cases: Vec<(&str, Plan, bool)> = vec![
        ("커밋 오류", Plan::Fail(other("실패", None)), false),
        ("head 이동", Plan::Fail(head_moved()), false),
        ("패닉", Plan::Panic, false),
        ("커밋 뒤 패닉", Plan::LandThenPanic, false),
        ("바뀜(재확인이 위반으로 닫는다)", Plan::Fail(staged_mismatch(&["a.txt"])), true),
    ];
    for (name, plan, closed_for_violation) in cases {
        let s = Sw::new().await;
        let run = s.w.run.clone();
        s.save.during(move || run.terminal().violation = Some("저장 중 접수".to_owned()));
        s.save.plan(plan);

        s.go().await;

        assert_eq!(s.w.run.terminal().violation, None, "{name}: 실행에 위반을 남기지 않는다");
        if closed_for_violation {
            assert!(summary_of(&s.w.front).starts_with(&format!("{VIOLATION_PREFIX}저장 중 접수")), "{name}: {}", summary_of(&s.w.front));
            assert!(!s.pending(), "{name}: 위반으로 닫았으니 다음 실행에 넘기지 않는다");
        } else {
            assert_eq!(s.w.front.violation.pending.take().as_deref(), Some("저장 중 접수"), "{name}: 위반이 사라졌다");
        }
        s.clean();
    }
}

#[tokio::test]
async fn 오류로_닫은_실행에_남은_위반은_다음_실행의_몫이다() {
    let s = Sw::new().await;
    let run = s.w.run.clone();
    s.save.during(move || run.terminal().violation = Some("저장 중 접수".to_owned()));
    s.save.plan(Plan::Fail(other("실패", None)));

    s.go().await;

    assert_eq!(status_of(&s.w.front), "error");
    assert!(s.pending(), "담아 둔 위반이 있어야 한다");
    assert_eq!(s.w.front.violation.pending.take().as_deref(), Some("저장 중 접수"));
}

#[tokio::test]
async fn 남은_체크포인트를_지키며_닫은_실행의_위반도_다음_실행의_몫이다() {
    let s = Sw::new().await;
    let run = s.w.run.clone();
    s.save.during(move || run.terminal().violation = Some("저장 중 접수".to_owned()));
    s.save.record_failures.store(1, Ordering::SeqCst);

    s.go().await;

    assert!(summary_of(&s.w.front).starts_with("검증을 통과해 체크포인트"), "{}", summary_of(&s.w.front));
    assert_eq!(s.w.front.violation.pending.take().as_deref(), Some("저장 중 접수"));
}

#[tokio::test]
async fn 되돌리기가_닫은_실행의_위반도_다음_실행의_몫이다() {
    let s = Sw::new().await;
    let run = s.w.run.clone();
    s.save.during(move || run.terminal().violation = Some("저장 중 접수".to_owned()));
    s.save.plan(Plan::Fail(head_moved()));

    s.go().await;

    assert_eq!(status_of(&s.w.front), "failed");
    assert_eq!(s.w.front.violation.pending.take().as_deref(), Some("저장 중 접수"));
}

// ═════════════════════════ 끝 정리 ═════════════════════════

#[tokio::test]
async fn 끝나지_않는_저장이_버려져도_checking이_내려가고_단계가_저장_중으로_남지_않는다() {
    let s = Sw::new().await;
    s.save.plan(Plan::Hang);
    let pass = s.default_pass();

    let outcome = tokio::time::timeout(Duration::from_millis(300), turn_end_save(&*s.host, &s.w.run, pass)).await;

    assert!(outcome.is_err(), "끝나지 않아야 시험이 된다");
    assert_eq!(s.commits(), 1);
    assert!(!s.w.run.terminal().checking, "버려져도 checking은 내려간다");
    assert!(!s.w.front.state().terminal_run_saving(s.w.run.ticket), "단계가 저장 중으로 남지 않는다");
    assert!(!s.w.front.closed(&s.w.run), "닫지 않았다: 다음 턴 끝이 이 실행을 이어 받는다");
    assert!(s.w.front.state().open_run().is_some(), "진행으로 돌아왔다");
}

#[tokio::test]
async fn 어떤_끝에서도_checking은_내려가고_단계는_저장_중으로_남지_않는다() {
    let plans: Vec<(&str, Plan)> = vec![
        ("통과", Plan::Land),
        ("변경 없음", Plan::NoChange),
        ("바뀜", Plan::Fail(staged_mismatch(&["a.txt"]))),
        ("head 이동", Plan::Fail(head_moved())),
        ("오류", Plan::Fail(other("x", None))),
        ("패닉", Plan::Panic),
        ("커밋 뒤 패닉", Plan::LandThenPanic),
    ];
    for (name, plan) in plans {
        let s = Sw::new().await;
        s.save.plan(plan);
        s.go().await;
        assert!(!s.w.run.terminal().checking, "{name}: checking이 남았다");
        assert!(!s.w.front.state().terminal_run_saving(s.w.run.ticket), "{name}: 저장 중으로 남았다");
        if s.w.front.closed(&s.w.run) {
            assert_eq!(s.w.front.state().terminal_busy(), None, "{name}: 점유가 풀리지 않았다");
        }
    }
}

#[tokio::test]
async fn 통과를_받기_전에_checking이_서_있는_것은_통과가_쥐고_있고_저장이_끝나야_내려간다() {
    let s = Sw::new().await;
    let seen = Arc::new(Mutex::new(None));
    let run = s.w.run.clone();
    let sink = seen.clone();
    s.save.during(move || *guard(&sink) = Some(run.terminal().checking));

    s.go().await;

    assert_eq!(*guard(&seen), Some(true), "저장하는 동안 checking이 서 있다");
    assert!(!s.w.run.terminal().checking);
}

#[tokio::test]
async fn 커밋_사실_조립은_스냅샷의_값을_그대로_옮긴다() {
    let none = snapshot(vec![], &[], false);
    let facts = commit_facts_of(&GateSnapshot { report: None, ..none.clone() }, "요약", false);
    assert_eq!(facts.report_json, None);
    assert_eq!(facts.checks_json, "[]");
    assert!(facts.passed_stages.is_empty());
    assert!(facts.unguarded_writes);
    assert_eq!(facts.incomplete, None);
    // `null` 보고서도 없는 것이다(`!result.report`)
    assert_eq!(commit_facts_of(&GateSnapshot { report: Some(JsValue::Null), ..none.clone() }, "", false).report_json, None);
    let limited = commit_facts_of(&none, "요약", true);
    assert_eq!(limited.incomplete.as_deref(), Some("max_turns"));
    assert_eq!(limited.verify, None);
    assert_eq!(limited.verify_attempts, 1.0);
}

// ═════════════════════════ 독립 검토 지적(#1801) ═════════════════════════

#[tokio::test]
async fn 저장하는_동안_한도_표시만_서도_통과로_닫지_않는다() {
    let s = Sw::new().await;
    let run = s.w.run.clone();
    // 한도 판정은 표시를 먼저 적고 취소 신호는 나중에 세운다: 그 사이에 저장이 끝난다
    s.save.during(move || run.terminal().limit_reason = Some("budget"));

    s.go().await;

    assert_eq!(status_of(&s.w.front), "cancelled");
    assert_eq!(s.w.front.events_of("agent").iter().filter(|event| event["event"]["type"] == "done").count(), 0, "done을 내지 않았다");
}

#[tokio::test]
async fn 사용자_취소가_단계만_바꾸고_신호를_세우기_전이어도_저장하지_않는다() {
    let s = Sw::new().await;
    let id = s.w.run.id.clone();
    assert!(matches!(s.w.front.state().cancel_run(&id), Ok(jangseung_session::claim::CancelOutcome::Started)));
    assert!(!s.w.run.cancel.is_cancelled(), "시험의 전제: 취소 신호는 아직 서지 않았다");
    assert_eq!(s.w.run.terminal().limit_reason, None, "시험의 전제: 한도 표시도 없다");

    s.go().await;

    assert_eq!(status_of(&s.w.front), "cancelled");
    not_saved(&s);
}

#[tokio::test]
async fn 닫히지_않았는데_저장_단계로_못_넘기면_열어_두지_않고_실패로_닫는다() {
    let s = Sw::new().await;
    // 이미 저장 중인 점유(알아보지 못한 상태): 닫히지 않았지만 단계를 바꿀 수 없다
    assert!(s.w.front.state().set_phase(s.w.run.ticket, jangseung_session::claim::Phase::Saving));

    let answer = s.go().await;

    assert_eq!(status_of(&s.w.front), "failed", "{answer:?}");
    assert_eq!(s.commits(), 0, "저장하지 않아야 한다");
    assert!(s.w.front.closed(&s.w.run), "열린 채 남았다");
}


// ═════════════════════════ 독립 검토 지적(#1803) ═════════════════════════

#[tokio::test]
async fn 턴_끝의_앞쪽이_패닉해도_실행을_열린_채_두지_않고_실패로_닫는다() {
    let s = Sw::new().await;
    s.w.front.hook("pending_set", || panic!("앞쪽이 패닉했다"));

    let answer = tokio::time::timeout(TIMEOUT, jangseung_server::engine::terminal_hooks::finish_terminal_turn(&*s.host, &s.w.run, "끝", Instant::now())).await.expect("턴 끝이 끝나지 않았습니다");

    assert!(s.w.front.closed(&s.w.run), "패닉 뒤에 실행이 열린 채 남았다: {answer:?}");
    assert_eq!(status_of(&s.w.front), "failed");
    assert!(!s.w.run.terminal().checking);
}
