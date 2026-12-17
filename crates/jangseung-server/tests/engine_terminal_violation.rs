//! 감시 위반 접수와 CLI 종료·턴 실패의 터미널 실행 닫기(`engine/violation_run.rs`, H6e-3, ADR-330, #1788)를 가짜 효과로 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다.
//!
//! 수명 코어(`SessionState`)와 실행 열기(`begin_terminal_run`)는 진짜이고, 세션에 닿는 효과만 순서를 기록하는 가짜다. 진짜 세션 위의 시험은 `engine_close_run_session.rs`의 끝 절이 본다.
//! **위반이 어떤 순서로 와도 사라지지 않는가**는 순서를 결정적으로 끼워 넣어 본다: 잠금을 쥔 틈(`intake_gap`·`settle_terminal_run_gap`)에 반대쪽을 다른 스레드로 띄우고
//! 그쪽이 잠금에서 기다리는지 확인하거나, 비동기 틈(`Point`)에서 멈춰 반대쪽을 끼운다. 수천 번 돌려 운에 맡기는 시험만이 아니다(끝의 반복 시험은 보조다).
//! 모든 기다림에는 상한이 있다. 파일·docker·네트워크를 쓰지 않는다.
#![allow(dead_code)]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_server::auth::Env;
use jangseung_server::engine::close_run::{abandon_for_violation, abandon_terminal_run, settle_terminal_run, settle_terminal_run_gap, settle_terminal_run_unless_violation, Abandon, CloseHost, ClosedRevert, RevertCall, SettleOutcome, Settled};
use jangseung_server::engine::turn_signals::{retry_route, CheckingGuard, PendingViolation};
use jangseung_server::engine::violation_run::{carry_run_violation, intake, intake_gap, terminal_cli_ended, terminal_cli_ended_gap, terminal_turn_failed, terminal_turn_failed_gap, terminal_violation, Intake, Point, ViolationHost};
use jangseung_session::claim::Phase;
use jangseung_session::terminal::Retry;
use jangseung_session::terminal_text::cli_ended_reason;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_run::{begin_terminal_run, ActiveRun, BeginOptions, Begun, EligibilityFacts, RunEffects, RunHost, RunSlot};
use jangseung_session::outcome::FinishedStatus;
use jangseung_session::status::{SessionState, SessionStatus};
use jangseung_session::terminal::EndStatus;
use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(20);

type Log = Arc<Mutex<Vec<String>>>;

fn guard<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// ───────────────────────── 가짜 호스트 ─────────────────────────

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
        "2026-12-07T00:00:00.000Z".to_owned()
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
    fn mirror_busy(&self) {
        // 끝 알림은 점유를 푼 뒤, 열린 실행 자리를 뗀 뒤에 온다
        // 실행을 열 때는 열린 실행 자리의 잠금을 쥔 채 불린다(자리를 읽으면 막힌다). 점유가 풀린 뒤(닫기)에만 자리를 본다
        let busy = self.state.busy();
        let slot_empty = if busy { "?".to_owned() } else { self.runs.current().is_none().to_string() };
        guard(&self.log).push(format!("mirror:busy={busy},slot_empty={slot_empty}"));
    }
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

/// `revert`가 하는 일
enum RevertBehavior {
    Ok(ClosedRevert),
    Err(String),
    /// 끝나지 않는다(Future가 버려지는 시험)
    Hang,
    Panic,
}

struct FakeClose {
    host: Arc<FakeHost>,
    log: Log,
    /// `stopping()`이 차례로 돌려줄 값. 다 쓰면 마지막 값을 계속 돌려준다
    stopping: Mutex<Vec<bool>>,
    ready: AtomicBool,
    booted: AtomicBool,
    revert: Mutex<RevertBehavior>,
    /// 되돌리기가 불린 순간 중단 신호가 이미 올라 있었는가
    cancel_seen: Mutex<Vec<bool>>,
    run: Mutex<Option<Arc<ActiveRun>>>,
    limit: Mutex<Result<Option<f64>, String>>,
    model: Mutex<Option<String>>,
    env: Env,
    observation: AtomicBool,
}

impl FakeClose {
    fn new() -> Arc<Self> {
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        Arc::new(FakeClose {
            host: FakeHost::new(log.clone()),
            log,
            stopping: Mutex::new(vec![false]),
            ready: AtomicBool::new(true),
            booted: AtomicBool::new(true),
            revert: Mutex::new(RevertBehavior::Ok(ClosedRevert { files: vec![], kept_docs: vec![] })),
            cancel_seen: Mutex::new(Vec::new()),
            run: Mutex::new(None),
            limit: Mutex::new(Ok(None)),
            model: Mutex::new(Some("claude-sonnet".to_owned())),
            env: Env::from_pairs(Vec::<(String, String)>::new()),
            observation: AtomicBool::new(true),
        })
    }

    fn note(&self, text: impl Into<String>) {
        guard(&self.log).push(text.into());
    }

    fn log(&self) -> Vec<String> {
        guard(&self.log).clone()
    }

    fn clear_log(&self) {
        guard(&self.log).clear();
    }

    fn events(&self) -> Vec<Value> {
        guard(&self.host.events).clone()
    }

    fn set_stopping(&self, script: &[bool]) {
        *guard(&self.stopping) = script.to_vec();
    }

    fn set_revert(&self, behavior: RevertBehavior) {
        *guard(&self.revert) = behavior;
    }

    /// 실행을 연다
    async fn open(self: &Arc<Self>, request: &str) -> Arc<ActiveRun> {
        let begun = tokio::time::timeout(TIMEOUT, begin_terminal_run(&*self.host, &Passing, request, BeginOptions { from_prompt: true, read_only: Some(false) })).await.unwrap().unwrap();
        let Begun::Opened(run) = begun else { panic!("열려야 한다") };
        self.clear_log();
        guard(&self.host.events).clear();
        *guard(&self.run) = Some(run.clone());
        run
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
        let mut script = guard(&self.stopping);
        if script.len() > 1 {
            script.remove(0)
        } else {
            script[0]
        }
    }
    fn ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }
    fn booted(&self) -> bool {
        self.booted.load(Ordering::SeqCst)
    }
    fn env(&self) -> &Env {
        &self.env
    }
    fn session_limit(&self) -> Result<Option<f64>, String> {
        guard(&self.limit).clone()
    }
    fn model_id(&self) -> Option<String> {
        guard(&self.model).clone()
    }
    fn next_demo(&self) -> (Option<String>, Option<String>) {
        (Some("다음 요청".to_owned()), None)
    }
    fn revert(&self, call: RevertCall) -> BoxFut<'_, Result<ClosedRevert, String>> {
        Box::pin(async move {
            self.note(format!("revert:host_only={},cancelled={},read_only={}", call.host_only, call.cancelled, call.read_only));
            let cancelled = guard(&self.run).as_ref().is_some_and(|run| run.cancel.is_cancelled());
            guard(&self.cancel_seen).push(cancelled);
            let behavior = {
                let current = guard(&self.revert);
                match &*current {
                    RevertBehavior::Ok(done) => RevertBehavior::Ok(done.clone()),
                    RevertBehavior::Err(text) => RevertBehavior::Err(text.clone()),
                    RevertBehavior::Hang => RevertBehavior::Hang,
                    RevertBehavior::Panic => RevertBehavior::Panic,
                }
            };
            match behavior {
                RevertBehavior::Ok(done) => Ok(done),
                RevertBehavior::Err(text) => Err(text),
                RevertBehavior::Hang => std::future::pending().await,
                RevertBehavior::Panic => panic!("시험이 시킨 패닉: revert"),
            }
        })
    }
    fn push_note(&self, note: &str) {
        self.note(format!("note:{note}"));
    }
    fn notice(&self, text: &str) {
        self.note(format!("notice:{text}"));
    }
    fn clear_attention(&self) {
        self.note("attention");
    }
    fn note_closed_run(&self, run_id: &str, started_ms: i64, ended_ms: i64) {
        self.note(format!("closed_run:{run_id}:{started_ms}:{ended_ms}"));
    }
    fn record_observation(&self, gate_reached: bool, status: &str, platform_failure: Option<&str>, model_id: Option<&str>, _latency_ms: f64) -> BoxFut<'_, bool> {
        let line = format!("observe:gate={gate_reached},status={status},platform={platform_failure:?},model={model_id:?}");
        Box::pin(async move {
            self.note(line);
            self.observation.load(Ordering::SeqCst)
        })
    }
    fn persist(&self) -> BoxFut<'_, ()> {
        Box::pin(async move { self.note("persist") })
    }
}

fn abandon<'a>(status: EndStatus, reason: Option<&'a str>) -> Abandon<'a> {
    Abandon { status, reason, platform_failure: None, outcome_known: false }
}

async fn close(fake: &Arc<FakeClose>, run: &Arc<ActiveRun>, input: Abandon<'_>) -> String {
    tokio::time::timeout(TIMEOUT, abandon_terminal_run(&**fake, run, &input)).await.expect("닫기가 끝나지 않았습니다")
}

fn files(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}


// ───────────────────────── 접수 호스트 ─────────────────────────

/// 시험이 멈추는 지점: 닿으면 `reached`를 알리고 `go`를 기다린다
#[derive(Default)]
struct Gate {
    reached: tokio::sync::Notify,
    go: tokio::sync::Notify,
}

struct FakeViolation {
    close: Arc<FakeClose>,
    alive: AtomicBool,
    pending: PendingViolation,
    /// `alive()`가 차례로 돌려줄 값(다 쓰면 `alive`)
    alive_script: Mutex<Vec<bool>>,
    gates: Mutex<Vec<(Point, Arc<Gate>)>>,
}

impl FakeViolation {
    fn new() -> Arc<Self> {
        Arc::new(FakeViolation { close: FakeClose::new(), alive: AtomicBool::new(true), pending: PendingViolation::default(), alive_script: Mutex::new(Vec::new()), gates: Mutex::new(Vec::new()) })
    }

    fn gate(&self, point: Point) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        guard(&self.gates).push((point, gate.clone()));
        gate
    }

    fn events_of(&self, kind: &str) -> Vec<Value> {
        self.close.events().into_iter().filter(|event| event["type"] == kind).collect()
    }

    fn warnings(&self) -> Vec<String> {
        self.events_of("agent").iter().filter(|event| event["event"]["type"] == "warning").map(|event| event["event"]["message"].as_str().unwrap().to_owned()).collect()
    }

    fn notices(&self) -> Vec<String> {
        self.close.log().into_iter().filter_map(|line| line.strip_prefix("notice:").map(str::to_owned)).collect()
    }

    fn finished(&self) -> Vec<Value> {
        self.events_of("run_finished")
    }
}

impl ViolationHost for FakeViolation {
    fn close(&self) -> &dyn CloseHost {
        &*self.close
    }
    fn alive(&self) -> bool {
        let mut script = guard(&self.alive_script);
        if script.is_empty() {
            self.alive.load(Ordering::SeqCst)
        } else {
            script.remove(0)
        }
    }
    fn put_pending(&self, reason: &str) -> Option<String> {
        self.pending.put(reason)
    }
    fn clear_pending(&self) {
        self.pending.clear();
    }
    fn at(&self, point: Point) -> BoxFut<'_, ()> {
        let gate = guard(&self.gates).iter().find(|(at, _)| *at == point).map(|(_, gate)| gate.clone());
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.reached.notify_one();
                tokio::time::timeout(TIMEOUT, gate.go.notified()).await.expect("시험이 멈춘 지점을 풀어 주지 않았습니다");
            }
        })
    }
}

const REASON: &str = "관문 파일이 바뀌었습니다";
const MESSAGE: &str = "[jangseung] 검증을 우회할 수 있는 일이 감지되었습니다: 관문 파일이 바뀌었습니다";
const CLOSE_REASON: &str = "[jangseung] 검증을 우회할 수 있는 일이 감지되어 이 요청을 실패로 닫습니다: 관문 파일이 바뀌었습니다";

fn settled() -> Settled<'static> {
    Settled { status: FinishedStatus::Done, summary: "통과", incomplete: None, unguarded_writes: false }
}

fn ticket_state(fake: &Arc<FakeViolation>, run: &Arc<ActiveRun>) -> (bool, bool, bool) {
    let state = &fake.close.host.state;
    (state.terminal_run_open(run.ticket), state.terminal_run_saving(run.ticket), state.terminal_run_closed(run.ticket))
}

async fn violate(fake: &Arc<FakeViolation>, reason: &str) {
    tokio::time::timeout(TIMEOUT, terminal_violation(&**fake, reason)).await.expect("접수가 끝나지 않았습니다");
}

// ───────────────────────── 위반이 오는 순서 ─────────────────────────

#[tokio::test]
async fn 열린_실행에_오면_실행에_적고_경고를_내고_실패로_닫고_되돌리며_다음_실행의_몫은_없다() {
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    violate(&fake, REASON).await;
    assert_eq!(fake.warnings(), vec![MESSAGE.to_owned()]);
    let finished = fake.finished();
    assert_eq!(finished.len(), 1, "{:?}", fake.close.log());
    assert_eq!(finished[0]["status"], "failed");
    assert!(finished[0]["summary"].as_str().unwrap().starts_with(CLOSE_REASON), "{}", finished[0]["summary"]);
    assert!(fake.close.log().iter().any(|line| line == "revert:host_only=false,cancelled=false,read_only=false"), "되돌려야 한다: {:?}", fake.close.log());
    assert_eq!(ticket_state(&fake, &run), (false, false, true));
    assert_eq!(run.terminal().violation, None, "닫은 쪽이 위반을 가져갔다");
    assert_eq!(fake.pending.take(), None, "처리한 위반을 다음 실행에 또 보내면 안 된다");
    assert!(fake.notices().is_empty(), "열린 실행의 위반은 알림이 아니라 그 실행의 경고다");
}

#[tokio::test]
async fn 저장_중인_실행에_오면_실행에_적기만_하고_닫지_않는다_저장_뒤_판정은_통과로_닫지_못한다() {
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    assert!(fake.close.host.state.set_phase(run.ticket, Phase::Saving));
    violate(&fake, REASON).await;
    assert_eq!(fake.warnings(), vec![MESSAGE.to_owned()]);
    assert_eq!(run.terminal().violation.as_deref(), Some(REASON));
    assert_eq!(ticket_state(&fake, &run), (false, true, false), "저장 중인 실행은 그대로다");
    assert_eq!(fake.pending.take(), None, "저장 중의 위반은 그 실행의 것이지 다음 실행의 것이 아니다");
    assert!(fake.finished().is_empty());
    // 저장 뒤 판정이 `Settle`을 내도 통과로 닫지 못한다
    let outcome = settle_terminal_run_unless_violation(&*fake.close, &run, &settled()).await;
    assert_eq!(outcome, SettleOutcome::Violation(REASON.to_owned()));
    assert_eq!(ticket_state(&fake, &run), (false, true, false), "닫기를 시작하지 않았다");
    assert!(fake.finished().is_empty());
    // 위반으로 닫는 쪽만 실패로 닫는다. 이 닫기가 위반을 가져간다
    let closed = abandon_for_violation(&*fake.close, &run, &Abandon { status: EndStatus::Failed, reason: Some(CLOSE_REASON), platform_failure: None, outcome_known: false }).await;
    assert!(closed.is_some());
    assert_eq!(run.terminal().violation, None);
    assert_eq!(fake.finished()[0]["status"], "failed");
}

#[tokio::test]
async fn 판정이_settle이어도_닫기를_시작하기_앞에_온_위반은_통과로_닫히지_않는다() {
    // 접수가 `intake_gap`의 틈에서 잠금을 쥔 채일 때 통과로 닫기가 오면 기다린다. 접수가 끝나면 위반을 읽고 닫지 않는다
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    let (host, settler) = (fake.clone(), run.clone());
    let mut thread = None;
    let picked = intake_gap(&*fake, REASON, || {
        let handle = tokio::runtime::Handle::current();
        thread = Some(std::thread::spawn(move || handle.block_on(settle_terminal_run_unless_violation(&*host.close, &settler, &settled()))));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!thread.as_ref().unwrap().is_finished(), "접수가 잠금을 쥔 동안 통과로 닫기가 닫기를 시작했다");
    });
    assert!(matches!(picked, Intake::Open(_)));
    let outcome = tokio::task::spawn_blocking(move || thread.unwrap().join().unwrap()).await.unwrap();
    assert_eq!(outcome, SettleOutcome::Violation(REASON.to_owned()));
    assert_eq!(ticket_state(&fake, &run), (true, false, false), "통과로 닫지 않았다");
    assert!(fake.finished().is_empty());
}

#[tokio::test]
async fn 통과로_닫기를_시작한_뒤에_온_위반은_그_실행에_붙지_않고_다음_실행의_몫이_된다() {
    // 반대 순서: 통과로 닫기가 잠금을 쥔 채 닫기를 시작하는 틈에 접수가 오면 기다렸다가 닫는 중인 실행을 본다
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    let (host, writer) = (fake.clone(), run.clone());
    let mut thread = None;
    let outcome = settle_terminal_run_gap(&*fake.close, &run, &settled(), || {
        let handle = tokio::runtime::Handle::current();
        thread = Some(std::thread::spawn(move || {
            let _ = &writer;
            handle.block_on(terminal_violation(&*host, REASON))
        }));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!thread.as_ref().unwrap().is_finished(), "통과로 닫기가 잠금을 쥔 동안 접수가 위반을 적었다");
    })
    .await;
    assert_eq!(outcome, SettleOutcome::Closed);
    tokio::task::spawn_blocking(move || thread.unwrap().join().unwrap()).await.unwrap();
    assert_eq!(run.terminal().violation, None, "닫힌 실행에 위반을 적지 않았다");
    assert_eq!(fake.finished().len(), 1);
    assert_eq!(fake.finished()[0]["status"], "done");
    assert_eq!(fake.pending.take().as_deref(), Some(REASON), "다음 실행이 가져간다");
    assert_eq!(fake.notices(), vec![MESSAGE.to_owned()]);
}

#[tokio::test]
async fn 닫는_중인_실행에_오면_실행에_적지_않고_다음_실행의_몫으로_담는다() {
    for (label, kind) in [("실패로 닫는 중", 0), ("취소로 닫는 중", 1), ("통과로 닫는 중", 2)] {
        let fake = FakeViolation::new();
        let run = fake.close.open("요청").await;
        // 닫기를 시작만 하고 단계는 돌지 않았다(`begin_terminal_close`)
        let state = &fake.close.host.state;
        let began = match kind {
            0 => state.begin_terminal_close(run.ticket, jangseung_session::terminal::CloseKind::Abandon(close_facts(EndStatus::Failed))),
            1 => state.begin_terminal_close(run.ticket, jangseung_session::terminal::CloseKind::Abandon(close_facts(EndStatus::Cancelled))),
            _ => state.begin_terminal_close(run.ticket, jangseung_session::terminal::CloseKind::Settle(FinishedStatus::Done)),
        };
        assert!(began.is_some(), "{label}");
        violate(&fake, REASON).await;
        assert_eq!(run.terminal().violation, None, "{label}: 닫는 중인 실행에 붙었다");
        assert_eq!(fake.pending.take().as_deref(), Some(REASON), "{label}");
        assert!(fake.warnings().is_empty(), "{label}");
        assert_eq!(fake.notices(), vec![MESSAGE.to_owned()], "{label}");
    }
}

fn close_facts(status: EndStatus) -> jangseung_session::terminal::CloseFacts {
    jangseung_session::terminal::CloseFacts { status, stopping: false, platform_failure: false, local: false, ready: true, booted: true, has_reason: true }
}

#[tokio::test]
async fn 취소_중인_실행에_오면_다음_실행의_몫으로_담는다() {
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    assert!(fake.close.host.state.set_phase(run.ticket, Phase::Cancelling));
    violate(&fake, REASON).await;
    assert_eq!(run.terminal().violation, None);
    assert_eq!(fake.pending.take().as_deref(), Some(REASON));
}

#[tokio::test]
async fn 실행이_없으면_알림을_내고_담아_다음_실행이_한_번만_가져간다() {
    let fake = FakeViolation::new();
    violate(&fake, REASON).await;
    assert_eq!(fake.notices(), vec![MESSAGE.to_owned()]);
    assert!(fake.warnings().is_empty());
    assert!(fake.pending.is_set(), "읽기만 하는 확인이 가져가면 안 된다");
    assert_eq!(fake.pending.take().as_deref(), Some(REASON));
    assert_eq!(fake.pending.take(), None, "같은 위반이 두 실행에 갔다");
    // 닫힌 실행이 세션에 걸려 있지 않은 경우도 같다(앞 실행이 닫혔다)
    let run = fake.close.open("요청").await;
    let closed = close(&fake.close, &run, abandon(EndStatus::Failed, Some("실패"))).await;
    assert!(!closed.is_empty());
    violate(&fake, "둘째").await;
    assert_eq!(fake.pending.take().as_deref(), Some("둘째"));
}

#[tokio::test]
async fn 세션이_죽었으면_어느_자리에서도_아무것도_남기지_않는다() {
    for open in [false, true] {
        let fake = FakeViolation::new();
        let run = if open { Some(fake.close.open("요청").await) } else { None };
        fake.alive.store(false, Ordering::SeqCst);
        violate(&fake, REASON).await;
        assert!(!fake.pending.is_set(), "open={open}");
        assert!(fake.warnings().is_empty() && fake.notices().is_empty() && fake.finished().is_empty(), "open={open}");
        if let Some(run) = run {
            assert_eq!(run.terminal().violation, None);
            assert_eq!(ticket_state(&fake, &run), (true, false, false), "실행을 닫지 않는다(멈추기가 닫는다)");
        }
    }
}

#[tokio::test]
async fn 담는_사이_세션이_멈추면_담은_위반을_스스로_지운다() {
    // 멈추기의 `clear_violation`이 이미 돈 뒤에 담았다: 멈춘 세션에 위반이 남지 않는다
    let fake = FakeViolation::new();
    // 첫 `alive()`(접수 때)는 살아 있고, 담은 뒤의 재확인은 죽었다
    *guard(&fake.alive_script) = vec![true, false];
    violate(&fake, REASON).await;
    assert!(!fake.pending.is_set(), "멈춘 세션에 위반이 남았다");
}

#[tokio::test]
async fn 두_위반이_겹치면_열린_실행은_한_번만_닫고_어느_쪽도_처리되지_않은_채_남지_않는다() {
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    let gate = fake.gate(Point::AfterOpenAccepted);
    let first = tokio::spawn({
        let fake = fake.clone();
        async move { violate(&fake, "첫째").await }
    });
    tokio::time::timeout(TIMEOUT, gate.reached.notified()).await.unwrap();
    // 첫째는 적은 뒤 `serial`을 기다리기 앞에서 멈췄다. 둘째가 와서 덮어 적는다(둘 다 열린 실행으로 받는다)
    assert_eq!(run.terminal().violation.as_deref(), Some("첫째"));
    let picked = intake(&*fake, "둘째");
    assert!(matches!(picked, Intake::Open(_)));
    assert_eq!(run.terminal().violation.as_deref(), Some("둘째"), "마지막 것이 적힌다(Node와 같다)");
    gate.go.notify_one();
    tokio::time::timeout(TIMEOUT, first).await.unwrap().unwrap();
    // 첫째의 접수가 닫았다. 둘째의 닫기 쪽은 이미 닫혀 있어 아무것도 하지 않는다
    assert_eq!(fake.finished().len(), 1);
    assert_eq!(run.terminal().violation, None);
    let again = abandon_for_violation(&*fake.close, &run, &Abandon { status: EndStatus::Failed, reason: Some("둘째"), platform_failure: None, outcome_known: false }).await;
    assert_eq!(again, None, "이미 닫았다");
    assert_eq!(fake.finished().len(), 1);
    assert_eq!(fake.pending.take(), None, "처리된 위반이 다음 실행으로 새어 나갔다");
}

#[tokio::test]
async fn 같은_실행에_담긴_위반이_있는데_또_오면_새것이_덮고_덮인_것을_돌려준다() {
    let fake = FakeViolation::new();
    violate(&fake, "첫째").await;
    violate(&fake, "둘째").await;
    assert_eq!(fake.notices().len(), 2, "알림은 둘 다 냈다");
    assert_eq!(fake.pending.take().as_deref(), Some("둘째"));
    assert_eq!(fake.pending.take(), None);
}

#[tokio::test]
async fn 접수가_적은_뒤_다른_쪽이_먼저_닫으면_위반은_다음_실행의_몫으로_넘어간다() {
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    let gate = fake.gate(Point::AfterOpenAccepted);
    let intake_task = tokio::spawn({
        let fake = fake.clone();
        async move { violate(&fake, REASON).await }
    });
    tokio::time::timeout(TIMEOUT, gate.reached.notified()).await.unwrap();
    assert_eq!(run.terminal().violation.as_deref(), Some(REASON));
    // 위반이 닫기를 시작하기 앞에 사용자의 취소가 먼저 실행을 닫는다
    let summary = close(&fake.close, &run, abandon(EndStatus::Cancelled, Some("취소했습니다"))).await;
    assert!(!summary.is_empty());
    assert_eq!(run.terminal().violation.as_deref(), Some(REASON), "취소는 위반을 처리하지 않았다");
    gate.go.notify_one();
    tokio::time::timeout(TIMEOUT, intake_task).await.unwrap().unwrap();
    assert_eq!(run.terminal().violation, None);
    assert_eq!(fake.pending.take().as_deref(), Some(REASON), "위반이 사라졌다");
    assert_eq!(fake.finished().len(), 1);
    assert_eq!(fake.finished()[0]["status"], "cancelled");
}

#[tokio::test]
async fn 통과로_닫기는_위반이_없으면_닫고_이미_닫혔으면_아무것도_하지_않는다() {
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    assert_eq!(settle_terminal_run_unless_violation(&*fake.close, &run, &settled()).await, SettleOutcome::Closed);
    assert_eq!(fake.finished()[0]["status"], "done");
    assert_eq!(settle_terminal_run_unless_violation(&*fake.close, &run, &settled()).await, SettleOutcome::AlreadyClosed);
    assert_eq!(fake.finished().len(), 1);
    // 이미 닫은 실행에 위반이 적혀 있어도(앞 실행의 것) 닫힌 것은 닫힌 것이다: 위반이 있으면 닫지 않지만, 닫힌 실행은 `Violation`이 아니라 위반을 읽는 순서다
    let other = fake.close.open("둘째").await;
    other.terminal().violation = Some("열 때 읽은 위반".to_owned());
    assert_eq!(settle_terminal_run_unless_violation(&*fake.close, &other, &settled()).await, SettleOutcome::Violation("열 때 읽은 위반".to_owned()));
    assert_eq!(ticket_state(&fake, &other), (true, false, false));
}

#[tokio::test]
async fn 위반이_있는_채_통과로_닫는_옛_함수는_위반을_보지_않는다_그래서_본체는_unless를_써야_한다() {
    // `settle_terminal_run`(옛 함수)은 위반을 읽지 않는다. 턴 끝 본체가 이것을 쓰면 위반이 적힌 실행이 `done`으로 닫힌다 — 이 시험이 그 차이를 고정한다
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    run.terminal().violation = Some(REASON.to_owned());
    settle_terminal_run(&*fake.close, &run, &settled()).await;
    assert_eq!(fake.finished()[0]["status"], "done");
}

// ───────────────────────── 경쟁 반복(보조) ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 접수와_통과로_닫기를_동시에_돌려도_위반이_통과한_실행에_붙거나_사라지지_않는다() {
    // 결정적인 시험은 위에 있다. 이것은 실제 동시 실행에서도 같은 불변식이 지켜지는지 보는 보조다
    for round in 0..300 {
        let fake = FakeViolation::new();
        let run = fake.close.open("요청").await;
        let (a, b) = (fake.clone(), fake.clone());
        let (settler, runner) = (run.clone(), run.clone());
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let (ba, bb) = (barrier.clone(), barrier);
        let handle = tokio::runtime::Handle::current();
        let ha = handle;
        let settle = std::thread::spawn(move || {
            ba.wait();
            ha.block_on(settle_terminal_run_unless_violation(&*a.close, &settler, &settled()))
        });
        let report = std::thread::spawn(move || {
            bb.wait();
            let picked = intake(&*b, REASON);
            drop(runner);
            picked
        });
        let (outcome, picked) = tokio::task::spawn_blocking(move || (settle.join().unwrap(), report.join().unwrap())).await.unwrap();
        match (outcome, picked) {
            // 접수가 먼저: 위반을 읽고 닫지 않았다
            (SettleOutcome::Violation(reason), Intake::Open(_)) => {
                assert_eq!(reason, REASON, "round {round}");
                assert_eq!(ticket_state(&fake, &run), (true, false, false), "round {round}");
            }
            // 닫기가 먼저: 접수는 닫는 중인 실행을 보고 담도록 돌려준다(실행에는 적지 않았다)
            (SettleOutcome::Closed, Intake::Deferred) => {
                assert_eq!(run.terminal().violation, None, "round {round}: 통과한 실행에 위반이 붙었다");
                assert_eq!(fake.finished()[0]["status"], "done", "round {round}");
            }
            other => panic!("round {round}: 있을 수 없는 조합 {other:?}"),
        }
    }
}

// ───────────────────────── CLI 종료 ─────────────────────────

#[tokio::test]
async fn cli가_끝나면_피드백이_없으면_취소로_있으면_실패로_닫고_되돌린다() {
    // 피드백 없음 → 취소
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    terminal_cli_ended(&*fake).await;
    let finished = fake.finished();
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0]["status"], "cancelled");
    assert_eq!(finished[0]["summary"], "CLI가 끝나 요청을 닫았습니다.\n\n바뀐 파일은 없었습니다.", "{}", finished[0]["summary"]);
    assert!(fake.close.log().iter().any(|line| line.starts_with("revert:host_only=false,cancelled=true")), "{:?}", fake.close.log());
    assert_eq!(ticket_state(&fake, &run), (false, false, true));
    assert_eq!(fake.close.log().iter().filter(|line| *line == "attention").count(), 2, "CLI 종료는 앞에서 한 번, 닫기의 끝 알림에서 한 번 지운다: {:?}", fake.close.log());

    // 피드백 있음 → 실패, 사유에 마지막 검증 결과가 실린다
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    run.terminal().last_feedback = Some("테스트가 실패했습니다".to_owned());
    terminal_cli_ended(&*fake).await;
    let finished = fake.finished();
    assert_eq!(finished[0]["status"], "failed");
    assert!(finished[0]["summary"].as_str().unwrap().starts_with(&cli_ended_reason("테스트가 실패했습니다")), "{}", finished[0]["summary"]);
}

#[tokio::test]
async fn cli_종료의_피드백은_utf16_4000자로_자른다() {
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    run.terminal().last_feedback = Some("뷁".repeat(5000));
    terminal_cli_ended(&*fake).await;
    let summary = fake.finished()[0]["summary"].as_str().unwrap().to_owned();
    let expected_clip = jangseung_server::engine::terminal_prompt::clip_text(&"뷁".repeat(5000), 4000);
    assert!(summary.starts_with(&cli_ended_reason(&expected_clip)), "{summary}");
    assert!(summary.chars().filter(|ch| *ch == '뷁').count() <= 4000);
}

#[tokio::test]
async fn cli가_끝났을_때_열린_실행이_없으면_표시만_지우고_아무것도_닫지_않는다() {
    let fake = FakeViolation::new();
    terminal_cli_ended(&*fake).await;
    assert_eq!(fake.close.log(), vec!["attention".to_owned()]);
    // 저장 중·취소 중·닫는 중인 실행도 열린 실행이 아니다
    for phase in [Phase::Saving, Phase::Cancelling] {
        let fake = FakeViolation::new();
        let run = fake.close.open("요청").await;
        assert!(fake.close.host.state.set_phase(run.ticket, phase));
        terminal_cli_ended(&*fake).await;
        assert!(fake.finished().is_empty(), "{phase:?}");
        assert!(!fake.close.host.state.terminal_run_closed(run.ticket), "{phase:?}");
    }
}

#[tokio::test]
async fn 검사가_도는_중에_cli가_끝나면_미룬다_닫지_않고_재시도가_실패로_닫게_표시한다() {
    for turn_failed in [false, true] {
        let fake = FakeViolation::new();
        let run = fake.close.open("요청").await;
        let _checking = CheckingGuard::enter(&run).unwrap();
        if turn_failed {
            terminal_turn_failed(&*fake, Some("rate_limit")).await;
        } else {
            terminal_cli_ended(&*fake).await;
        }
        assert!(fake.finished().is_empty(), "turn_failed={turn_failed}: 검사가 도는 중에 닫았다");
        assert_eq!(ticket_state(&fake, &run), (true, false, false));
        assert_eq!(fake.close.host.state.terminal_retry(run.ticket), Retry::CloseFailed, "turn_failed={turn_failed}: 미룬다는 표시가 없다");
    }
}

#[tokio::test]
async fn 턴이_api_오류로_끝나면_늘_실패로_닫고_되돌린다_피드백이_있으면_사유에_싣는다() {
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    terminal_turn_failed(&*fake, Some("rate_limit")).await;
    let finished = fake.finished();
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0]["status"], "failed");
    assert!(finished[0]["summary"].as_str().unwrap().starts_with("API 오류(rate_limit)로 턴이 끝나 요청을 닫았습니다."), "{}", finished[0]["summary"]);
    assert!(fake.close.log().iter().any(|line| line.starts_with("revert:host_only=false,cancelled=false")), "{:?}", fake.close.log());
    // 사람 기다림 표시는 닫기의 끝 알림이 한 번 지운다. CLI 종료처럼 앞에서 한 번 더 지우지 않는다
    let attention = |fake: &Arc<FakeViolation>| fake.close.log().iter().filter(|line| *line == "attention").count();
    assert_eq!(attention(&fake), 1, "{:?}", fake.close.log());
    assert_eq!(ticket_state(&fake, &run), (false, false, true));

    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    run.terminal().last_feedback = Some("앞선 결과".to_owned());
    terminal_turn_failed(&*fake, Some("a b")).await;
    let summary = fake.finished()[0]["summary"].as_str().unwrap().to_owned();
    assert!(summary.starts_with("API 오류(알 수 없는 오류)로 턴이 끝나 요청을 닫았습니다.\n\n앞선 검증 결과:\n앞선 결과"), "{summary}");

    // 열린 실행이 없으면 아무것도 하지 않는다
    let fake = FakeViolation::new();
    terminal_turn_failed(&*fake, None).await;
    assert!(fake.close.log().is_empty());
}

#[tokio::test]
async fn cli_종료와_턴_실패로_닫은_실행에_남은_위반은_다음_실행의_몫이다() {
    for turn_failed in [false, true] {
        let fake = FakeViolation::new();
        let run = fake.close.open("요청").await;
        run.terminal().violation = Some(REASON.to_owned());
        if turn_failed {
            terminal_turn_failed(&*fake, Some("overloaded")).await;
        } else {
            terminal_cli_ended(&*fake).await;
        }
        assert_eq!(fake.finished().len(), 1, "turn_failed={turn_failed}");
        assert_eq!(run.terminal().violation, None);
        assert_eq!(fake.pending.take().as_deref(), Some(REASON), "turn_failed={turn_failed}: 위반이 사라졌다");
    }
    // 위반이 없으면 담지 않는다
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    terminal_cli_ended(&*fake).await;
    carry_run_violation(&*fake, &run).await;
    assert_eq!(fake.pending.take(), None);
}

/// 검사가 끝나는 순간(재시도 판정과 `checking` 내리기)을 CLI 종료·턴 실패가 사실을 읽은 뒤 판정하기 전의 틈에 끼워 넣는다(조건 3, #1780).
/// 사실을 한 잠금에서 읽고 판정하지 않으면 낡은 `checking`(참)으로 "미룸"을 남기고, 그 미룸을 읽을 검사는 이미 피드백을 돌려주고 끝나 실행이 열린 채 남는다.
/// 틈에서 검사 쪽은 별도 스레드로 돌고(실행의 잠금을 먼저 잡는다), 잠금이 쥐어져 있으면 막혀 틈이 끝난 뒤에 돈다
#[tokio::test]
async fn 사실을_읽고_판정하는_사이에_검사가_끝나도_실행이_열린_채_남지_않는다() {
    for turn_failed in [false, true] {
        let fake = FakeViolation::new();
        let run = fake.close.open("요청").await;
        let checking = CheckingGuard::enter(&run).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel::<Retry>();
        let inspection = {
            let (fake, run) = (fake.clone(), run.clone());
            let checking = std::sync::Mutex::new(Some(checking));
            move || {
                std::thread::spawn(move || {
                    // 검사의 끝: 피드백을 적고(`retry_or_close`가 하는 첫 일) 재시도 판정을 읽고 `checking`을 내린다
                    run.terminal().last_feedback = Some("검증 결과".to_owned());
                    let route = fake.close.host.state.terminal_retry(run.ticket);
                    drop(checking.lock().unwrap().take());
                    let _ = sender.send(route);
                });
            }
        };
        let wait = |receiver: &std::sync::mpsc::Receiver<Retry>| receiver.recv_timeout(Duration::from_millis(300)).ok();
        let mut seen: Option<Retry> = None;
        let gap = || {
            inspection();
            seen = wait(&receiver);
        };
        if turn_failed {
            terminal_turn_failed_gap(&*fake, Some("rate_limit"), gap).await;
        } else {
            terminal_cli_ended_gap(&*fake, gap).await;
        }
        // 틈에서 검사가 끝났다면 그 검사가 읽은 재시도 판정은 미룸이 서기 전의 것이다. 그 뒤에 미룸이 서면 아무도 읽지 않으므로 실행은 닫혀 있어야 한다
        let route = seen.or_else(|| receiver.recv_timeout(Duration::from_secs(5)).ok()).expect("검사 쪽이 끝나지 않았습니다");
        let closed = fake.close.host.state.terminal_run_closed(run.ticket);
        assert!(route == Retry::CloseFailed || closed, "turn_failed={turn_failed}: 검사는 피드백을 돌려주고 끝났는데 CLI 종료가 미룸만 남겨 실행이 열린 채 남았다");
    }
}

/// 검사가 재시도(피드백)로 돌려주기로 정한 뒤 `CheckingGuard`가 떨어지기 전에 CLI가 끝나면, 그 CLI 종료가 직접 닫아야 한다(미룸만 남기면 아무도 닫지 않는다)
#[tokio::test]
async fn 검사가_피드백으로_정한_뒤에는_checking이_내려가_cli_종료가_직접_닫는다() {
    for turn_failed in [false, true] {
        let fake = FakeViolation::new();
        let run = fake.close.open("요청").await;
        run.terminal().last_feedback = Some("검증 결과".to_owned());
        let _checking = CheckingGuard::enter(&run).unwrap();
        assert_eq!(retry_route(&fake.close.host.state, &run), Retry::Feedback);
        assert!(!run.terminal().checking, "피드백으로 정했으면 같은 잠금에서 checking을 내려야 한다");
        if turn_failed {
            terminal_turn_failed(&*fake, Some("rate_limit")).await;
        } else {
            terminal_cli_ended(&*fake).await;
        }
        assert_eq!(fake.finished().len(), 1, "turn_failed={turn_failed}: CLI 종료가 닫아야 한다");
        assert!(fake.close.host.state.terminal_run_closed(run.ticket));
    }
    // 미룸이 서 있으면 돌려주지 않고 닫는 갈래이고 checking은 부른 쪽이 내린다
    let fake = FakeViolation::new();
    let run = fake.close.open("요청").await;
    let _checking = CheckingGuard::enter(&run).unwrap();
    terminal_cli_ended(&*fake).await;
    assert_eq!(retry_route(&fake.close.host.state, &run), Retry::CloseFailed);
    assert!(run.terminal().checking, "닫는 갈래는 checking을 건드리지 않는다");
}
