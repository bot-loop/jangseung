//! 터미널 턴 끝 본체의 게이트 단계(`engine/turn_gate.rs`, H6e-5b-1, ADR-334, #1796)를 가짜 효과로 본다. 어디에도 잇지 않았다: 시험이 `turn_end_gate`를 직접 부른다.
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
use jangseung_guard::connection_judge::rejected_change_feedback;
use jangseung_io::change_tracker::{ChangeTracker, Fingerprinter, PendingFiles, TrackerOptions};
use jangseung_io::gate_host::{EffectFuture, GateEffects, GateHost, GateHostOptions, GateOutcome};
use jangseung_io::gate_state::{Gate, GateOptions, Outcome};
use jangseung_io::workspace_state::Workspace;
use jangseung_server::engine::terminal_verification::{BootFailure, Verification, VerificationError};
use jangseung_server::engine::turn_front::{FrontHost, GateEntry, TurnDeadline, WatchProbe};
use jangseung_server::engine::turn_gate::{exhaust_reason_suffix, max_turns_text_of, pass_confirmed, turn_end_gate, turn_end_threw, GateStageHost, GateStageOutcome, PassEntry};
use jangseung_server::engine::turn_signals::{gate_signals, CheckingGuard, PendingViolation};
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

// ═════════════════════════ 통과 ═════════════════════════

#[tokio::test]
async fn 게이트가_통과하고_모두_깨끗하면_checking을_쥔_채_통과를_넘긴다() {
    let w = World::new(3, vec![vec![]]).await;

    let entry = passed(w.gate().await);

    assert!(w.run.terminal().checking, "통과는 checking을 쥔 채 넘긴다(저장이 끝날 때까지)");
    assert!(w.run.terminal().gate_reached, "게이트까지 갔다고 세워야 한다(R6)");
    assert!(!w.front.closed(&w.run), "이 조각은 실행을 통과로 닫지 않는다");
    assert_eq!(w.front.finished(), None, "닫기 이벤트가 없어야 한다");
    assert_eq!(entry.gate.last_outcome, Some(Outcome::Pass));
    assert_eq!(entry.unsettled_attempts, 0);
    assert!(!entry.max_turns_reached);
    assert_eq!(entry.entry.text, "마지막 답");
    assert!(Arc::ptr_eq(&entry.verification, &w.verification));
    assert_eq!(w.sync_count(), 2, "게이트 앞뒤로 한 번씩 읽어야 한다");
    drop(entry);
    assert!(!w.run.terminal().checking, "넘겨받은 쪽이 놓으면 checking이 내려간다");
}

#[tokio::test]
async fn 통과가_들고_있는_추적_표는_마지막_동기화의_것이다() {
    let w = World::new(3, vec![vec![], vec![]]).await;
    let entry = passed(w.gate().await);
    assert_eq!(entry.tracked, w.verification.tracker.tracked());
    assert!(entry.tracked.is_empty());
}

#[tokio::test]
async fn 검증을_준비하지_못하면_gate_reached를_세우지_않는다() {
    let w = World::new(3, vec![vec![]]).await;
    *guard(&w.stage.verification) = Some(Err(VerificationError::failed("기준을 만들지 못했습니다")));

    let reply = closed(w.gate().await);

    assert!(!w.run.terminal().gate_reached);
    assert_eq!(status_of(&w.front), "error");
    assert_eq!(summary_of(&w.front), "검증을 끝내지 못했습니다: 기준을 만들지 못했습니다");
    assert!(reply.message.as_deref().unwrap().contains("검증을 끝내지 못했습니다"));
    assert!(!w.run.terminal().checking);
    assert!(w.front.closed(&w.run));
}

// ═════════════════════════ 재시도 ═════════════════════════

#[tokio::test]
async fn 게이트가_돌려보내면_피드백을_싣고_실행은_열어_둔다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();

    let text = feedback(w.gate().await);

    assert!(text.starts_with("[jangseung 검증 게이트]"), "{text}");
    assert_eq!(w.run.terminal().last_feedback.as_deref(), Some(text.as_str()), "lastFeedback을 적어야 한다");
    assert!(!w.front.closed(&w.run), "재시도는 실행을 닫지 않는다");
    assert_eq!(w.front.finished(), None);
    assert!(!w.run.terminal().checking, "재시도로 끝나면 checking이 내려간다");
    assert!(w.run.terminal().gate_reached);
    assert_eq!(w.run.terminal().unsettled_attempts, 0, "게이트 쪽 재시도는 게이트 밖 횟수가 아니다");
    assert!(!w.front.log().iter().any(|line| line.starts_with("revert")), "재시도는 되돌리지 않는다");
}

#[tokio::test]
async fn 재시도_갈림길에서_CLI가_이미_끝났으면_피드백_대신_실패로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    // 검사가 도는 중에 CLI가 끝났다: 코어가 미룬다는 표시를 남긴다
    w.front.state().terminal_turn_failed(w.run.ticket, true);

    let reply = closed(w.gate().await);

    assert_eq!(status_of(&w.front), "failed");
    assert!(summary_of(&w.front).starts_with("검증을 통과하지 못한 채 CLI가 끝났습니다."), "{}", summary_of(&w.front));
    assert!(reply.message.is_some());
    assert!(w.front.closed(&w.run));
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 이미_닫힌_실행에는_피드백을_보내지_않는다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    let (closer, target) = (w.front.clone(), w.run.clone());
    // 게이트가 도는 사이 다른 쪽이 실행을 닫았다
    *guard(&w.effects.on_emit) = Some(Box::new(move || {
        closer.state().begin_terminal_close(target.ticket, CloseKind::Settle(FinishedStatus::Cancelled));
    }));

    let reply = closed(w.gate().await);

    assert_eq!(reply, StopOutcome::default(), "닫힌 실행에 되돌려 줄 피드백이 없다");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 게이트_밖_사유로_돌려보낸_횟수는_센다_거절된_경로() {
    let w = World::new(3, vec![vec![".env"]]).await;

    let text = feedback(w.gate().await);

    assert_eq!(text, rejected_change_feedback(&[".env".to_owned()]));
    assert_eq!(w.run.terminal().unsettled_attempts, 1);
    assert_eq!(w.verification.gate.attempts(), 0, "거절된 경로가 있으면 게이트를 돌리지 않는다");
    assert_eq!(w.verification.gate.last_outcome(), None);
    assert!(!w.front.closed(&w.run));
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 게이트_밖_사유로_돌려보낸_횟수는_센다_검증하는_동안_바뀐_파일() {
    let w = World::new(3, vec![vec![], vec!["a.txt"]]).await;

    let text = feedback(w.gate().await);

    assert!(text.starts_with("[jangseung 검증 게이트] 검증하는 동안 바뀐 파일이 있어 통과로 인정하지 않았습니다."), "{text}");
    assert!(text.contains("- a.txt") && text.ends_with("뒤에서 파일을 바꾸는 명령이 돌고 있으면 끝낸 뒤 턴을 끝내세요."), "{text}");
    assert_eq!(w.run.terminal().unsettled_attempts, 1);
    assert_eq!(w.verification.gate.last_outcome(), Some(Outcome::Pass), "게이트는 통과였지만 그 뒤 바뀌어 통과로 넘기지 않는다");
    assert!(!w.run.terminal().checking);
}

// ═════════════════════════ 소진 ═════════════════════════

#[tokio::test]
async fn 게이트가_스스로_소진하면_요약에_마지막_실패를_붙여_닫고_failed_이벤트를_낸다() {
    let w = World::new(1, vec![vec![]]).await;
    w.forge();

    closed(w.gate().await);

    assert_eq!(status_of(&w.front), "failed");
    let summary = summary_of(&w.front);
    assert!(summary.starts_with("검증을 통과하지 못했습니다") || summary.contains("1번"), "{summary}");
    assert!(summary.contains(" — 마지막 실패: "), "마지막 실패 이유가 붙어야 한다: {summary}");
    let failed = w.front.events_of("agent").into_iter().find(|event| event["event"]["type"] == "failed").expect("failed 이벤트가 있어야 한다");
    assert_eq!(failed["event"]["result"]["status"], "failed");
    assert_eq!(failed["event"]["result"]["gateOutcome"], "exhausted");
    assert_eq!(failed["event"]["result"]["summary"], summary);
    assert_eq!(failed["event"]["result"]["verifyAttempts"], 1);
    // 보고서가 없으면 `report` 키가 없다(Node는 undefined 속성을 JSON에 쓰지 않는다). `report: null`이 이벤트로 새지 않는다
    assert!(failed["event"]["result"].as_object().expect("결과는 객체").get("report").is_none(), "{failed}");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 소진으로_닫은_뒤에도_남은_위반은_다음_실행으로_넘어간다() {
    let w = World::new(1, vec![vec![]]).await;
    w.forge();
    w.run.terminal().violation = Some("소진 전의 위반".to_owned());

    closed(w.gate().await);

    assert_eq!(w.run.terminal().violation, None);
    assert_eq!(w.front.violation.pending.take().as_deref(), Some("소진 전의 위반"), "위반이 닫힌 실행과 함께 사라졌다");
}

#[tokio::test]
async fn 시도_상한은_게이트_스냅샷의_횟수로_센다_거울이_낮아도_소진한다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    // 게이트 밖 사유로 이미 두 번 돌려보냈다. 거울(gate_attempts)은 0이다(갱신되지 않았다). 이번 재시도로 게이트 횟수가 1이 되어 2+1=3이 상한이다
    w.run.terminal().unsettled_attempts = 2;
    assert_eq!(w.run.terminal().gate_attempts, 0);

    closed(w.gate().await);

    assert_eq!(status_of(&w.front), "failed");
    let summary = summary_of(&w.front);
    assert!(summary.starts_with("검증 재시도 상한(3번)에 닿았습니다(게이트 1번, 게이트 밖 사유 2번)"), "{summary}");
    assert!(!summary.contains(" — 마지막 실패"), "게이트가 이번 턴에 직접 소진한 결과가 아니면 마지막 실패를 붙이지 않는다: {summary}");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 재시도_상한을_넘기는_재시도는_없다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    w.run.terminal().unsettled_attempts = 3;

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "상한에 닿았는데 피드백이 나갔다: {outcome:?}");
    assert_eq!(status_of(&w.front), "failed");
}

#[tokio::test]
async fn 게이트_밖_사유로_상한에_닿으면_그_사유_글로_닫고_마지막_실패는_붙이지_않는다() {
    let w = World::new(3, vec![vec![], vec!["a.txt"]]).await;
    w.run.terminal().unsettled_attempts = 2;

    closed(w.gate().await);

    assert_eq!(w.run.terminal().unsettled_attempts, 3);
    assert_eq!(summary_of(&w.front), "검증하는 동안 파일이 계속 바뀌어 통과시키지 않았습니다: a.txt");
}

#[tokio::test]
async fn 턴_상한에_닿은_실행은_재시도하지_않고_최대_턴_수로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    w.run.terminal().limit_reason = Some("max_turns");

    closed(w.gate().await);

    assert_eq!(summary_of(&w.front), "최대 턴 수(30)를 넘었습니다");
    assert_eq!(status_of(&w.front), "failed");
}

#[tokio::test]
async fn 플랫폼_실패가_적힌_게이트의_소진은_플랫폼_실패로_닫고_마지막_실패를_붙이지_않는다() {
    let w = World::new(1, vec![vec![]]).await;
    w.forge();
    // 게이트 상태에 플랫폼 실패를 적는다(`setState` 훅 연산). 게이트가 소진해도 지워지지 않아야 한다
    let helper = GateHost::new(w.verification.gate.clone(), w.effects.clone(), GateHostOptions::default());
    let answer = (helper.hook_run().hook())(r#"{"op":"setState","platformFailure":"도커가 죽었습니다"}"#.to_owned()).await.unwrap();
    assert!(answer.contains("true"), "{answer}");

    closed(w.gate().await);

    let finished = w.front.finished().unwrap();
    assert_eq!(finished["platformFailure"], "도커가 죽었습니다", "소진이 플랫폼 실패를 잃었다: {finished}");
    assert!(!summary_of(&w.front).contains(" — 마지막 실패"), "{}", summary_of(&w.front));
}

// ═════════════════════════ 시간 상한·취소·멈춤 ═════════════════════════

#[tokio::test]
async fn 검증_준비가_상한을_넘기면_상한_글로_닫고_통과하지_않는다() {
    let w = World::new(3, vec![vec![]]).await;
    *guard(&w.stage.verify_sleep) = Duration::from_secs(30);

    let reply = closed(w.gate_within(Duration::from_millis(80)).await);

    assert_eq!(status_of(&w.front), "failed");
    assert!(summary_of(&w.front).starts_with("검증이 시간 상한("), "{}", summary_of(&w.front));
    assert!(reply.message.is_some());
    assert!(!w.run.terminal().gate_reached, "기준을 못 만들었으면 게이트까지 간 것이 아니다");
    assert!(w.run.deadline.is_cancelled(), "상한 신호가 서야 한다");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 게이트가_도는_중에_상한을_넘기면_상한_글로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    *guard(&w.effects.on_emit) = Some(Box::new(|| std::thread::sleep(Duration::from_millis(400))));

    closed(w.gate_within(Duration::from_millis(100)).await);

    assert!(summary_of(&w.front).starts_with("검증이 시간 상한("), "{}", summary_of(&w.front));
    assert_eq!(w.run.terminal().last_feedback, None, "상한 뒤에 끝난 결과는 쓰지 않는다");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 상한이_이미_지난_진입은_아무것도_부르지_않고_닫는다() {
    let w = World::new(3, vec![vec![]]).await;

    closed(w.gate_within(Duration::ZERO).await);

    assert!(summary_of(&w.front).starts_with("검증이 시간 상한("));
    assert!(w.front.log_has("verification") || !w.front.log_has("effects"), "{:?}", w.front.log());
    assert_eq!(w.verification.gate.attempts(), 0);
}

#[tokio::test]
async fn 검증_준비_중_실행이_취소되면_취소로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    let run = w.run.clone();
    w.front.hook("verification", move || run.cancel.cancel());

    closed(w.gate().await);

    assert_eq!(status_of(&w.front), "cancelled");
    assert!(!w.run.terminal().checking);
    assert_eq!(w.verification.gate.attempts(), 0);
}

#[tokio::test]
async fn 게이트가_도는_중_실행이_취소되면_통과도_재시도도_아니고_취소로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    let run = w.run.clone();
    *guard(&w.effects.on_emit) = Some(Box::new(move || run.cancel.cancel()));

    closed(w.gate().await);

    assert_eq!(status_of(&w.front), "cancelled");
    assert_eq!(w.run.terminal().last_feedback, None);
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 세션이_멈추면_취소로_닫고_되돌리지_않으며_글을_싣지_않는다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    let stop = w.front.stop.clone();
    *guard(&w.effects.on_emit) = Some(Box::new(move || stop.cancel()));

    let reply = closed(w.gate().await);

    assert_eq!(reply, StopOutcome::default(), "세션 멈춤은 빈 답이다(Node의 `{{}}`)");
    assert_eq!(status_of(&w.front), "cancelled");
    assert_eq!(summary_of(&w.front), "세션을 멈췄습니다.");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 게이트가_끝난_뒤_도착한_취소는_통과를_막는다() {
    let w = World::new(3, vec![vec![]]).await;
    let run = w.run.clone();
    // 게이트는 통과로 끝났고, 판정 직전의 미룬 위반 확인 자리에서 취소가 선다
    w.front.hook("pending_set", move || run.cancel.cancel());

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "취소된 실행이 통과로 나갔다: {outcome:?}");
    assert_eq!(status_of(&w.front), "cancelled");
    assert_ne!(summary_of(&w.front), "[jangseung] 실행이 취소되어 통과로 닫지 않습니다", "판정(throw_cancel)이 먼저 잡아야 한다. 통과 직전 재확인은 마지막 방어선이다");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 통과를_돌려주기_직전의_재확인이_늦게_온_취소를_막는다() {
    let w = World::new(3, vec![vec![]]).await;
    let run = w.run.clone();
    // 첫 확인(판정 직전)은 지나가고 둘째 확인(통과 직전)에서 취소가 선다
    w.front.hook("pending_set", || {});
    w.front.hook("pending_set", move || run.cancel.cancel());

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert_eq!(status_of(&w.front), "cancelled");
    assert_eq!(summary_of(&w.front), "[jangseung] 실행이 취소되어 통과로 닫지 않습니다");
}

#[tokio::test]
async fn 통과를_돌려주기_직전의_재확인이_늦게_온_세션_멈춤을_막는다() {
    let w = World::new(3, vec![vec![]]).await;
    let stop = w.front.stop.clone();
    w.front.hook("pending_set", || {});
    w.front.hook("pending_set", move || stop.cancel());

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert_eq!(summary_of(&w.front), "세션을 멈췄습니다.");
}

#[tokio::test]
async fn 통과를_돌려주기_직전의_재확인이_늦게_선_상한을_막는다() {
    let w = World::new(3, vec![vec![]]).await;
    let run = w.run.clone();
    w.front.hook("pending_set", || {});
    w.front.hook("pending_set", move || run.deadline.cancel());

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert!(summary_of(&w.front).starts_with("검증이 시간 상한("), "{}", summary_of(&w.front));
}

// ═════════════════════════ 위반 ═════════════════════════

#[tokio::test]
async fn 게이트가_도는_동안_온_실행_위반은_통과를_막고_위반으로_닫는다() {
    // 검증 준비 중에 위반이 적힌다. 게이트는 통과로 끝나지만 통과시키지 않는다
    let w = World::new(3, vec![vec![]]).await;
    let run = w.run.clone();
    w.front.hook("verification", move || run.terminal().violation = Some("관문 파일이 바뀌었습니다".to_owned()));

    closed(w.gate().await);

    assert_eq!(w.verification.gate.last_outcome(), Some(Outcome::Pass), "게이트는 통과였다");
    assert_eq!(status_of(&w.front), "failed");
    assert_eq!(summary_of(&w.front), format!("{VIOLATION_PREFIX}관문 파일이 바뀌었습니다"));
    assert_eq!(w.run.terminal().violation, None, "위반으로 닫는 쪽이 가져간다");
    assert!(!w.front.violation.pending.is_set());
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 재시도로_끝난_게이트에_온_위반은_실행에_남겨_다음_턴_끝이_닫는다() {
    // Node와 같다: 재시도는 위반을 보지 않는다. 위반은 실행에 남고 에이전트가 턴을 끝내면 앞쪽(1단계)이 위반으로 닫는다
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    let run = w.run.clone();
    *guard(&w.effects.on_emit) = Some(Box::new(move || run.terminal().violation = Some("재시도 중 위반".to_owned())));

    let text = feedback(w.gate().await);

    assert!(text.starts_with("[jangseung 검증 게이트]"));
    assert_eq!(w.run.terminal().violation.as_deref(), Some("재시도 중 위반"), "위반이 사라지면 안 된다");
    assert!(!w.front.closed(&w.run));
}

#[tokio::test]
async fn 게이트가_통과로_끝난_뒤_온_실행_위반도_통과를_막는다() {
    let w = World::new(3, vec![vec![]]).await;
    let run = w.run.clone();
    // 게이트는 통과였다. 판정 직전의 확인 자리에서 감시가 위반을 적는다
    w.front.hook("pending_set", move || run.terminal().violation = Some("뒤늦은 위반".to_owned()));

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert_eq!(summary_of(&w.front), format!("{VIOLATION_PREFIX}뒤늦은 위반"));
}

#[tokio::test]
async fn 통과를_돌려주기_직전에_적힌_실행_위반도_통과를_막는다() {
    let w = World::new(3, vec![vec![]]).await;
    let run = w.run.clone();
    w.front.hook("pending_set", || {});
    w.front.hook("pending_set", move || run.terminal().violation = Some("마지막 순간 위반".to_owned()));

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert_eq!(summary_of(&w.front), format!("{VIOLATION_PREFIX}마지막 순간 위반"));
}

#[tokio::test]
async fn 세션에_미룬_위반이_있으면_게이트_뒤에_한_번만_가져가_위반으로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    let pending = w.front.clone();
    w.front.hook("pending_set", move || {
        pending.violation.pending.put("미룬 위반");
    });

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert_eq!(summary_of(&w.front), format!("{VIOLATION_PREFIX}미룬 위반"));
    assert_eq!(w.front.count("take_pending"), 1);
    assert!(!w.front.violation.pending.is_set());
}

#[tokio::test]
async fn 통과를_돌려주기_직전에_온_미룬_위반도_통과를_막는다() {
    let w = World::new(3, vec![vec![]]).await;
    let pending = w.front.clone();
    w.front.hook("pending_set", || {});
    w.front.hook("pending_set", move || {
        pending.violation.pending.put("마지막 순간 미룬 위반");
    });

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert_eq!(summary_of(&w.front), format!("{VIOLATION_PREFIX}마지막 순간 미룬 위반"));
}

#[tokio::test]
async fn 위반이_아닌_이유로_닫은_뒤_실행에_남은_위반은_다음_실행으로_넘어간다() {
    let w = World::new(3, vec![vec![]]).await;
    *guard(&w.stage.verification) = Some(Err(VerificationError::failed("기준을 만들지 못했습니다")));
    w.run.terminal().violation = Some("남은 위반".to_owned());

    closed(w.gate().await);

    assert_eq!(w.run.terminal().violation, None);
    assert_eq!(w.front.violation.pending.take().as_deref(), Some("남은 위반"), "위반이 닫힌 실행과 함께 사라졌다");
}

#[tokio::test]
async fn 상한으로_닫은_뒤에도_남은_위반은_넘어간다() {
    let w = World::new(3, vec![vec![]]).await;
    *guard(&w.stage.verify_sleep) = Duration::from_secs(30);
    w.run.terminal().violation = Some("상한 전의 위반".to_owned());

    closed(w.gate_within(Duration::from_millis(60)).await);

    assert_eq!(w.front.violation.pending.take().as_deref(), Some("상한 전의 위반"));
}

// ═════════════════════════ 열린 쪽을 막는 것: 재지 못한 것은 통과가 아니다 ═════════════════════════

#[tokio::test]
async fn 게이트_효과가_오류이면_통과가_아니라_실패로_닫는다() {
    // 바뀐 파일이 있으면 게이트가 샌드박스 효과(프로세스 찾기)를 묻는다. 이 가짜 효과에는 없다(missing → Err)
    let w = World::new(3, vec![vec!["a.txt"]]).await;

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert_eq!(status_of(&w.front), "error");
    assert!(summary_of(&w.front).starts_with("검증을 끝내지 못했습니다: "), "{}", summary_of(&w.front));
    assert!(!w.run.terminal().checking);
    assert_eq!(w.verification.gate.last_outcome(), None);
}

#[tokio::test]
async fn 게이트_효과를_만들지_못하면_통과가_아니라_실패로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    *guard(&w.stage.effects) = Err("효과를 만들지 못했습니다".to_owned());

    closed(w.gate().await);

    assert_eq!(status_of(&w.front), "error");
    assert_eq!(summary_of(&w.front), "검증을 끝내지 못했습니다: 효과를 만들지 못했습니다");
    assert_eq!(w.verification.gate.attempts(), 0);
}

#[tokio::test]
async fn 변경_읽기가_실패하면_통과가_아니라_실패로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    // 추적기의 읽기가 실패하도록 한다: 목록 대신 지문 읽기를 깨뜨린 새 추적기를 끼운다
    let workspace = w.verification.workspace.clone();
    let pending: PendingFiles = Arc::new(|| Box::pin(async { Err("git status가 실패했습니다".to_owned()) }));
    let fingerprint: Fingerprinter = Arc::new(|_| Box::pin(async { Ok(Default::default()) }));
    let tracker = Arc::new(ChangeTracker::new(workspace.clone(), pending, TrackerOptions { tolerate_existing: false, fingerprint }));
    let broken = Arc::new(Verification { workspace, tracker, gate: w.verification.gate.clone(), gate_tests: JsValue::Arr(Vec::new()) });
    *guard(&w.stage.verification) = Some(Ok(broken));

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert_eq!(status_of(&w.front), "error");
    assert!(summary_of(&w.front).contains("git status가 실패했습니다"), "{}", summary_of(&w.front));
    assert_eq!(w.verification.gate.attempts(), 0, "읽지 못했으면 게이트를 돌리지 않는다");
}

#[tokio::test]
async fn 게이트_앞_거절된_경로_읽기가_실패하면_이어지는_읽기가_되어도_통과가_아니다() {
    // 첫 읽기(거절된 경로)만 실패하고 뒤 읽기는 된다. 첫 실패를 "거절된 경로 없음"으로 접으면 게이트가 돌고 통과한다
    let w = World::new(3, vec![vec![]]).await;
    let workspace = w.verification.workspace.clone();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    let pending: PendingFiles = Arc::new(move || {
        let call = counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { if call == 0 { Err("첫 읽기 실패".to_owned()) } else { Ok(vec![]) } })
    });
    let fingerprint: Fingerprinter = Arc::new(|_| Box::pin(async { Ok(Default::default()) }));
    let tracker = Arc::new(ChangeTracker::new(workspace.clone(), pending, TrackerOptions { tolerate_existing: false, fingerprint }));
    let broken = Arc::new(Verification { workspace, tracker, gate: w.verification.gate.clone(), gate_tests: JsValue::Arr(Vec::new()) });
    *guard(&w.stage.verification) = Some(Ok(broken));

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "첫 읽기 실패가 통과로 접혔다: {outcome:?}");
    assert_eq!(status_of(&w.front), "error");
    assert!(summary_of(&w.front).contains("첫 읽기 실패"), "{}", summary_of(&w.front));
    assert_eq!(w.verification.gate.attempts(), 0, "거절된 경로를 읽지 못했으면 게이트를 돌리지 않는다");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 통과_뒤_지문_맞추기_읽기가_실패해도_통과가_아니다() {
    // 첫 읽기(거절된 경로)는 되고 둘째 읽기(통과 뒤 바뀐 것)가 실패한다
    let w = World::new(3, vec![vec![]]).await;
    let workspace = w.verification.workspace.clone();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    let pending: PendingFiles = Arc::new(move || {
        let call = counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { if call == 0 { Ok(vec![]) } else { Err("두 번째 읽기 실패".to_owned()) } })
    });
    let fingerprint: Fingerprinter = Arc::new(|_| Box::pin(async { Ok(Default::default()) }));
    let tracker = Arc::new(ChangeTracker::new(workspace.clone(), pending, TrackerOptions { tolerate_existing: false, fingerprint }));
    let broken = Arc::new(Verification { workspace, tracker, gate: w.verification.gate.clone(), gate_tests: JsValue::Arr(Vec::new()) });
    *guard(&w.stage.verification) = Some(Ok(broken));

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert_eq!(status_of(&w.front), "error");
    assert!(summary_of(&w.front).contains("두 번째 읽기 실패"));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn 샌드박스_켜기의_플랫폼_실패는_되돌리지_않고_플랫폼_실패로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    *guard(&w.stage.verification) = Some(Err(VerificationError { message: "샌드박스를 켜지 못했습니다: 도커가 응답하지 않습니다".to_owned(), boot: Some(BootFailure { platform: true, reason: "도커가 응답하지 않습니다".to_owned() }), aborted: false }));

    closed(w.gate().await);

    assert_eq!(status_of(&w.front), "error");
    assert!(summary_of(&w.front).starts_with("검증을 끝내지 못했습니다: 샌드박스를 켜지 못했습니다: 도커가 응답하지 않습니다"), "{}", summary_of(&w.front));
    let finished = w.front.finished().unwrap();
    assert_eq!(finished["platformFailure"], "샌드박스를 켜지 못했습니다: 도커가 응답하지 않습니다");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 코드가_원인일_수_있는_켜기_실패는_플랫폼_실패로_가리지_않는다() {
    let w = World::new(3, vec![vec![]]).await;
    *guard(&w.stage.verification) = Some(Err(VerificationError { message: "샌드박스를 켜지 못했습니다: 서비스가 준비되지 않았습니다".to_owned(), boot: Some(BootFailure { platform: false, reason: "서비스가 준비되지 않았습니다".to_owned() }), aborted: false }));

    closed(w.gate().await);

    let finished = w.front.finished().unwrap();
    assert!(finished.get("platformFailure").is_none(), "{finished}");
}

// ═════════════════════════ catch ═════════════════════════

#[tokio::test]
async fn e5a가_던진_Threw는_실패로_닫고_checking을_내린다() {
    let w = World::new(3, vec![vec![]]).await;
    let entry = w.entry(Duration::from_secs(3300));
    assert!(w.run.terminal().checking);

    let reply = tokio::time::timeout(TIMEOUT, turn_end_threw(&*w.stage, &w.run, entry, "바뀐 파일 목록을 읽지 못했습니다")).await.unwrap();

    assert_eq!(status_of(&w.front), "error");
    assert_eq!(summary_of(&w.front), "검증을 끝내지 못했습니다: 바뀐 파일 목록을 읽지 못했습니다");
    assert!(reply.message.is_some());
    assert!(!w.run.terminal().checking, "잡기가 GateEntry를 떨어뜨려 checking을 내려야 한다");
    assert!(w.front.closed(&w.run));
}

#[tokio::test]
async fn Threw를_받았을_때_세션이_멈췄으면_취소로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    let entry = w.entry(Duration::from_secs(3300));
    w.front.stop.cancel();

    let reply = turn_end_threw(&*w.stage, &w.run, entry, "읽지 못했습니다").await;

    assert_eq!(reply, StopOutcome::default());
    assert_eq!(status_of(&w.front), "cancelled");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn Threw를_받았을_때_상한이_지났으면_상한_글로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    let entry = w.entry(Duration::from_secs(3300));
    w.run.deadline.cancel();

    turn_end_threw(&*w.stage, &w.run, entry, "읽지 못했습니다").await;

    assert!(summary_of(&w.front).starts_with("검증이 시간 상한("), "{}", summary_of(&w.front));
}

#[tokio::test]
async fn Threw로_닫은_뒤_남은_위반은_넘어간다() {
    let w = World::new(3, vec![vec![]]).await;
    let entry = w.entry(Duration::from_secs(3300));
    w.run.terminal().violation = Some("남은 위반".to_owned());

    turn_end_threw(&*w.stage, &w.run, entry, "읽지 못했습니다").await;

    assert_eq!(w.front.violation.pending.take().as_deref(), Some("남은 위반"));
}

// ═════════════════════════ 순수 함수 ═════════════════════════

fn check(stage: &str, name: &str, ok: bool, detail: Option<&str>) -> JsValue {
    let mut fields = vec![("stage", Some(JsValue::str(stage))), ("name", Some(JsValue::str(name))), ("ok", Some(JsValue::Bool(ok)))];
    if let Some(detail) = detail {
        fields.push(("detail", Some(JsValue::str(detail))));
    }
    js_json::object(fields)
}

#[test]
fn 마지막_실패_꼬리는_실패한_검사_이름과_이유_세_줄을_붙인다() {
    let checks = vec![check("test", "ok-one", true, None), check("test", "app-test", false, Some("변경 전 기준: 없음\nFAIL app-test\n  expected 1\n종료 코드 1\n넷째 줄"))];
    assert_eq!(exhaust_reason_suffix(&checks, None), " — 마지막 실패: test/app-test (FAIL app-test / expected 1 / 종료 코드 1)");
}

#[test]
fn 마지막_실패_꼬리는_플랫폼_실패이거나_실패한_검사가_없으면_비어_있다() {
    let checks = vec![check("test", "app-test", false, Some("FAIL"))];
    assert_eq!(exhaust_reason_suffix(&checks, Some("도커")), "");
    assert_eq!(exhaust_reason_suffix(&[check("test", "a", true, None)], None), "");
    assert_eq!(exhaust_reason_suffix(&[], None), "");
}

#[test]
fn 마지막_실패_꼬리는_이스케이프와_긴_글을_거르고_줄인다() {
    let long = "가".repeat(150);
    let checks = vec![check("test", "t", false, Some(&format!("\u{1b}[31mFAIL\u{1b}[0m\t  빨강\n{long}")))];
    let suffix = exhaust_reason_suffix(&checks, None);
    assert!(suffix.starts_with(" — 마지막 실패: test/t (FAIL 빨강 / "), "{suffix}");
    assert!(!suffix.contains('\u{1b}'));
    let why = suffix.split(" (").nth(1).unwrap().trim_end_matches(')');
    assert!(why.encode_utf16().count() <= 281, "{}", why.encode_utf16().count());
    assert!(suffix.contains('…'));
}

#[test]
fn 마지막_실패_꼬리는_검사_이름을_셋까지만_적는다() {
    let checks: Vec<JsValue> = (1..=5).map(|index| check("s", &format!("n{index}"), false, None)).collect();
    assert_eq!(exhaust_reason_suffix(&checks, None), " — 마지막 실패: s/n1, s/n2, s/n3 외 2개");
}

#[test]
fn 최대_턴_수_글은_프로젝트의_workflow_maxTurns이고_없으면_0이다() {
    let with = js_json::parse_native(r#"{"spec":{"workflow":{"maxTurns":45}}}"#).unwrap();
    assert_eq!(max_turns_text_of(&with), "45");
    for text in [r#"{"spec":{}}"#, r#"{"spec":{"workflow":{}}}"#, r#"{"spec":{"workflow":{"maxTurns":null}}}"#, r#"{}"#] {
        assert_eq!(max_turns_text_of(&js_json::parse_native(text).unwrap()), "0", "{text}");
    }
}

#[test]
fn 통과는_게이트가_통과로_끝났고_상태도_통과일_때만_확인된다() {
    assert!(pass_confirmed(&GateOutcome::Pass, Some(Outcome::Pass)));
    assert!(!pass_confirmed(&GateOutcome::Pass, None));
    assert!(!pass_confirmed(&GateOutcome::Pass, Some(Outcome::Retry)));
    assert!(!pass_confirmed(&GateOutcome::Pass, Some(Outcome::Exhausted)));
    assert!(!pass_confirmed(&GateOutcome::Retry { feedback: String::new() }, Some(Outcome::Pass)));
    assert!(!pass_confirmed(&GateOutcome::Exhausted { summary: String::new() }, Some(Outcome::Pass)));
}

// ═════════════════════════ 독립 검토 지적(#1799) ═════════════════════════

#[tokio::test]
async fn 게이트가_도는_동안_다른_길로_닫힌_실행은_통과로_넘기지_않는다() {
    let w = World::new(3, vec![vec![]]).await;
    let (front, run) = (w.front.clone(), w.run.clone());
    // 판정 직전(미룬 위반을 보는 순간)에 다른 쪽이 실행을 닫는다
    w.front.hook("pending_set", move || {
        front.state().begin_terminal_close(run.ticket, CloseKind::Settle(FinishedStatus::Cancelled));
    });

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "닫힌 실행을 통과로 넘겼다: {outcome:?}");
    assert!(!w.run.terminal().checking);
}

#[tokio::test]
async fn 재시도를_돌려주기_직전에_턴_상한이_지났으면_상한_글로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    w.forge();
    let run = w.run.clone();
    // 게이트가 재시도로 끝난 뒤, 판정 직전에 상한이 선다
    w.front.hook("pending_set", move || run.deadline.cancel());

    closed(w.gate().await);

    assert!(summary_of(&w.front).starts_with("검증이 시간 상한("), "{}", summary_of(&w.front));
}

#[tokio::test]
async fn 게이트_단계_안의_패닉은_열린_실행으로_남기지_않고_실패로_닫는다() {
    let w = World::new(3, vec![vec![]]).await;
    w.front.hook("verification", || panic!("검증 준비가 패닉했다"));

    let outcome = w.gate().await;

    assert!(matches!(outcome, GateStageOutcome::Closed(_)), "{outcome:?}");
    assert!(w.front.closed(&w.run), "패닉 뒤에 실행이 열린 채 남았다");
    assert!(!w.run.terminal().checking);
}
