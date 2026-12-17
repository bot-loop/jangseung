//! 턴 끝의 신호·시간 상한·`checking` 보호자(`engine/turn_signals.rs`, H6e-1, ADR-327)를 본다. 어디에도 잇지 않았다: 시험이 직접 부른다.
//!
//! 실행(`ActiveRun`)은 가짜 호스트로 연다(진짜 `begin_terminal_run`). 시간은 tokio 가짜 시계(`start_paused`)로 돌려 sleep이 없고 흔들리지 않는다.
//! 진짜 docker·모델·CLI·실제 GitHub·3000번 포트를 쓰지 않는다.
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::JsValue;
use jangseung_io::container_verify::Cancel;
use jangseung_io::gate_host::{AbortKind, GateSignals};
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_run::{begin_terminal_run, ActiveRun, BeginOptions, Begun, EligibilityFacts, RunEffects, RunHost, RunSlot};
use jangseung_server::engine::turn_signals::{gate_signals, within, CheckingGuard};
use jangseung_session::status::{SessionState, SessionStatus};

fn guard<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// ───────────────────────── 가짜 호스트·효과 ─────────────────────────

struct FakeHost {
    state: SessionState,
    runs: RunSlot,
    next_id: AtomicU64,
    env: Mutex<HashMap<String, String>>,
}

impl FakeHost {
    fn new() -> Arc<Self> {
        Arc::new(FakeHost { state: SessionState::new(SessionStatus::Idle).unwrap(), runs: RunSlot::default(), next_id: AtomicU64::new(1), env: Mutex::new(HashMap::new()) })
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
    fn env_var(&self, name: &str) -> Option<String> {
        guard(&self.env).get(name).cloned()
    }
    fn now_ms(&self) -> u64 {
        1_000
    }
    fn iso_now(&self) -> String {
        "2026-12-10T00:00:00.000Z".to_owned()
    }
    fn owner(&self) -> Option<String> {
        Some("local".to_owned())
    }
    fn tokens(&self) -> Option<JsValue> {
        None
    }
    fn run_backend(&self) -> String {
        "claude-code".to_owned()
    }
    fn allow_check_changes_next(&self) -> bool {
        false
    }
    fn clear_allow_check_changes_next(&self) {}
    fn emit(&self, _event: &JsValue) {}
    fn mirror_busy(&self) {}
    fn start_stall_watch(&self, _stall_ms: u64) {}
    fn watch_cancel(&self, _run: &Arc<ActiveRun>) {}
    fn before_install(&self) {}
}

struct FakeEffects;

impl RunEffects for FakeEffects {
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

async fn open_run() -> (Arc<FakeHost>, Arc<ActiveRun>) {
    let host = FakeHost::new();
    let begun = begin_terminal_run(host.as_ref(), &FakeEffects, "고쳐 주세요", BeginOptions { from_prompt: true, read_only: None }).await;
    match begun {
        Ok(Begun::Opened(run)) => (host, run),
        other => panic!("열려야 한다: {other:?}"),
    }
}

const LIMIT: Duration = Duration::from_secs(60);

/// 드롭되면 표시를 세우는 Future 몸통(버려졌는지 본다)
struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

// ───────────────────────── 신호는 같은 Arc다 ─────────────────────────

#[tokio::test]
async fn 게이트_신호는_실행의_신호와_같은_arc를_가리킨다() {
    let (_host, run) = open_run().await;
    let stop = Arc::new(Cancel::default());
    let signals = gate_signals(&stop, &run);
    assert!(Arc::ptr_eq(&signals.session_stop, &stop), "세션 멈춤 신호가 거울이다");
    assert!(Arc::ptr_eq(&signals.run_cancel, &run.cancel), "실행 취소 신호가 거울이다");
    assert!(Arc::ptr_eq(&signals.turn_deadline, &run.deadline), "턴 상한 신호가 거울이다");
    assert_eq!(signals.aborted(), None);
}

#[tokio::test]
async fn 실행을_취소하면_게이트_신호에서_바로_보인다() {
    let (_host, run) = open_run().await;
    let stop = Arc::new(Cancel::default());
    // 신호를 먼저 만들고 그 뒤에 취소한다: 전달 작업을 기다리지 않고 같은 호출에서 보여야 한다
    let signals = gate_signals(&stop, &run);
    run.cancel.cancel();
    assert_eq!(signals.aborted(), Some(AbortKind::RunCancel));
}

#[tokio::test]
async fn 상한_신호와_세션_멈춤도_게이트_신호에서_바로_보인다() {
    let (_host, run) = open_run().await;
    let stop = Arc::new(Cancel::default());
    let signals = gate_signals(&stop, &run);
    run.deadline.cancel();
    assert_eq!(signals.aborted(), Some(AbortKind::TurnDeadline));
    stop.cancel();
    assert_eq!(signals.aborted(), Some(AbortKind::SessionStop));
}

// ───────────────────────── 시간 상한 ─────────────────────────

fn fresh_signals() -> GateSignals {
    GateSignals::default()
}

#[tokio::test(start_paused = true)]
async fn 시간_안에_끝나면_값을_돌려주고_상한_신호는_서지_않는다() {
    let signals = fresh_signals();
    let value = within(&signals, LIMIT, async {
        tokio::time::sleep(Duration::from_secs(10)).await;
        7
    })
    .await;
    assert_eq!(value, Ok(7));
    assert!(!signals.turn_deadline.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn 상한이_먼저_오면_상한_신호를_세우고_future를_버린다() {
    let signals = fresh_signals();
    let dropped = Arc::new(AtomicBool::new(false));
    let flag = DropFlag(dropped.clone());
    let result = within(&signals, LIMIT, async move {
        let _flag = flag;
        tokio::time::sleep(LIMIT * 10).await;
        7
    })
    .await;
    assert_eq!(result, Err(AbortKind::TurnDeadline));
    assert!(signals.turn_deadline.is_cancelled(), "상한이 먼저 왔는데 신호가 서지 않았다");
    assert!(dropped.load(Ordering::SeqCst), "상한이 지났는데 Future가 살아 있다");
}

#[tokio::test(start_paused = true)]
async fn 상한과_같은_순간에_끝나는_future의_값은_돌려주지_않는다() {
    let signals = fresh_signals();
    let result = within(&signals, LIMIT, async {
        tokio::time::sleep(LIMIT).await;
        7
    })
    .await;
    assert_eq!(result, Err(AbortKind::TurnDeadline), "상한이 지났는데 값을 돌려줬다");
    assert!(signals.turn_deadline.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn 시계를_밀며_기다리다_끝난_값도_상한이_지났으면_돌려주지_않는다() {
    // 몸통이 기다리며 시계를 상한 너머로 민다: 상한 타이머가 먼저 돌아 중단으로 끝난다
    let signals = fresh_signals();
    let result = within(&signals, LIMIT, async {
        tokio::time::advance(LIMIT + Duration::from_secs(1)).await;
        7
    })
    .await;
    assert_eq!(result, Err(AbortKind::TurnDeadline), "상한을 넘긴 값이 통과했다");
    assert!(signals.turn_deadline.is_cancelled());
}

/// 가짜 시계를 **기다리지 않고**(첫 폴링에서 바로) `by`만큼 밀고 끝나는 몸통: 시계가 상한에 닿았지만 상한 타이머를 돌릴 틈이 없던 값을 흉내 낸다
async fn jump_clock_then(by: Duration, value: i32) -> i32 {
    let mut advance = Box::pin(tokio::time::advance(by));
    std::future::poll_fn(|cx| {
        let _ = advance.as_mut().poll(cx);
        std::task::Poll::Ready(())
    })
    .await;
    value
}

#[tokio::test(start_paused = true)]
async fn 시계가_상한을_넘은_채_바로_끝난_값은_돌려주지_않는다() {
    let signals = fresh_signals();
    let result = within(&signals, LIMIT, jump_clock_then(LIMIT + Duration::from_secs(1), 7)).await;
    assert_eq!(result, Err(AbortKind::TurnDeadline), "상한을 넘긴 값이 통과했다");
    assert!(signals.turn_deadline.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn 시계가_상한과_정확히_같은_채_바로_끝난_값도_돌려주지_않는다() {
    // 끝난 뒤의 시계 확인은 `>=`여야 한다(같은 순간은 상한이 지난 것으로 읽는다)
    let signals = fresh_signals();
    let result = within(&signals, LIMIT, jump_clock_then(LIMIT, 7)).await;
    assert_eq!(result, Err(AbortKind::TurnDeadline), "상한과 정확히 같은 순간의 값이 통과했다");
    assert!(signals.turn_deadline.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn 상한_직전에_바로_끝난_값은_돌려준다() {
    let signals = fresh_signals();
    let result = within(&signals, LIMIT, jump_clock_then(LIMIT - Duration::from_millis(1), 7)).await;
    assert_eq!(result, Ok(7));
    assert!(!signals.turn_deadline.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn 이미_선_상한_신호는_future를_한_번도_부르지_않고_거절한다() {
    let signals = fresh_signals();
    signals.turn_deadline.cancel();
    let polled = Arc::new(AtomicBool::new(false));
    let seen = polled.clone();
    let result = within(&signals, LIMIT, async move {
        seen.store(true, Ordering::SeqCst);
        7
    })
    .await;
    assert_eq!(result, Err(AbortKind::TurnDeadline));
    assert!(!polled.load(Ordering::SeqCst), "이미 선 상한인데 일을 시작했다");
}

#[tokio::test(start_paused = true)]
async fn 이미_선_취소와_세션_멈춤도_거절한다() {
    for kind in [AbortKind::RunCancel, AbortKind::SessionStop] {
        let signals = fresh_signals();
        match kind {
            AbortKind::RunCancel => signals.run_cancel.cancel(),
            _ => signals.session_stop.cancel(),
        }
        let polled = Arc::new(AtomicBool::new(false));
        let seen = polled.clone();
        let result = within(&signals, LIMIT, async move {
            seen.store(true, Ordering::SeqCst);
            7
        })
        .await;
        assert_eq!(result, Err(kind));
        assert!(!polled.load(Ordering::SeqCst), "{kind:?}가 이미 섰는데 일을 시작했다");
        assert!(!signals.turn_deadline.is_cancelled(), "취소를 상한으로 바꿔 적었다");
    }
}

#[tokio::test(start_paused = true)]
async fn 도는_중에_취소가_오면_future를_버리고_취소를_돌려준다() {
    let signals = fresh_signals();
    let dropped = Arc::new(AtomicBool::new(false));
    let flag = DropFlag(dropped.clone());
    let cancel = signals.run_cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        cancel.cancel();
    });
    let result = within(&signals, LIMIT, async move {
        let _flag = flag;
        tokio::time::sleep(LIMIT * 10).await;
        7
    })
    .await;
    assert_eq!(result, Err(AbortKind::RunCancel));
    assert!(dropped.load(Ordering::SeqCst));
    assert!(!signals.turn_deadline.is_cancelled(), "취소가 먼저인데 상한 신호가 섰다");
}

#[tokio::test(start_paused = true)]
async fn 값을_내는_순간_취소가_서_있으면_값을_돌려주지_않는다() {
    let signals = fresh_signals();
    let cancel = signals.run_cancel.clone();
    let result = within(&signals, LIMIT, async move {
        cancel.cancel();
        7
    })
    .await;
    assert_eq!(result, Err(AbortKind::RunCancel), "취소된 실행의 값이 통과했다");
}

// ───────────────────────── checking 보호자 ─────────────────────────

#[tokio::test]
async fn 보호자는_표시를_세우고_놓으면_내린다() {
    let (_host, run) = open_run().await;
    assert!(!run.terminal().checking);
    let held = CheckingGuard::enter(&run).expect("표시를 세워야 한다");
    assert!(run.terminal().checking);
    drop(held);
    assert!(!run.terminal().checking);
}

#[tokio::test]
async fn 이미_검사_중이면_들어가지_못하고_남의_표시를_내리지_않는다() {
    let (_host, run) = open_run().await;
    let first = CheckingGuard::enter(&run).unwrap();
    assert!(CheckingGuard::enter(&run).is_none(), "검사가 둘 겹쳤다");
    assert!(run.terminal().checking, "들어가지 못한 쪽이 표시를 내렸다");
    drop(first);
    assert!(!run.terminal().checking);
    // 놓은 뒤에는 다시 들어갈 수 있다
    assert!(CheckingGuard::enter(&run).is_some());
}

#[tokio::test]
async fn 패닉이_나도_표시를_내린다() {
    let (_host, run) = open_run().await;
    let for_task = run.clone();
    let joined = tokio::spawn(async move {
        let _held = CheckingGuard::enter(&for_task).unwrap();
        assert!(for_task.terminal().checking);
        panic!("시험이 시킨 패닉");
    })
    .await;
    assert!(joined.is_err());
    assert!(!run.terminal().checking, "패닉 뒤 표시가 남았다");
}

#[tokio::test]
async fn future가_버려져도_표시를_내린다() {
    let (_host, run) = open_run().await;
    let entered = Arc::new(tokio::sync::Notify::new());
    let (for_task, signal) = (run.clone(), entered.clone());
    let task = tokio::spawn(async move {
        let _held = CheckingGuard::enter(&for_task).unwrap();
        signal.notify_one();
        std::future::pending::<()>().await;
    });
    entered.notified().await;
    assert!(run.terminal().checking);
    task.abort();
    let _ = task.await;
    assert!(!run.terminal().checking, "Future를 버렸는데 표시가 남았다");
}

#[tokio::test]
async fn 쥔_잠금이_독이_되어도_표시를_내린다() {
    let (_host, run) = open_run().await;
    let held = CheckingGuard::enter(&run).unwrap();
    // 다른 스레드가 상태 잠금을 쥔 채 패닉해 잠금이 독이 된다
    let poisoner = run.clone();
    let _ = std::thread::spawn(move || {
        let _state = poisoner.terminal();
        panic!("시험이 시킨 패닉: 잠금");
    })
    .join();
    drop(held);
    assert!(!run.terminal().checking, "독이 된 잠금 때문에 표시를 못 내렸다");
}

