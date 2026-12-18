//! 터미널 실행 상태와 실행 열기(`engine/terminal_run.rs`, H2, ADR-281, #1609)를 본다. 어디에도 잇지 않은 모듈이라 시험이 직접 부른다.
//!
//! 층 둘
//! - 가짜 호스트·가짜 효과: 단계 순서, 점유 하나, 실패·패닉·Future 버림에서 남는 것, 점유 잃음, 실험 경로 거절, 변경 전 기준 자리. 수명 코어(`SessionState`)는 진짜다.
//! - 진짜 세션 표(가짜 docker): `EngineRunHost`가 스냅샷 거울과 이벤트 통로에 같은 값을 내는지, 이벤트 한 건을 Node가 낸 기준 사진과 견준다.
//!
//! Node와의 견줌
//! - 단계 순서: `beginTerminalRun`(`sessions.ts` 6911~7020)을 코드에서 읽어 기대 순서로 적었다. Node를 돌려 견주지 않았다(`beginTerminalRun`은 세션 객체 전체가 있어야 불린다).
//! - `run_started` 이벤트: 기준 사진 `terminal-pass-checkpoint`·`terminal-read-only-denies-writes`의 이벤트 열에서 Node가 낸 `run_started`와 값을 견준다(`runId`·`at`은 자리표시자로 바꾼 뒤).
//!   키 순서는 사진이 키를 정렬해 담아 견줄 수 없어, `sessions.ts` 7007~7016에서 읽은 순서를 적었다.
//! - 견주지 못한 것: `local_edits_saved`(내 폴더 방식은 열지 않는다), 정체 감시 타이머, 취소 신호 닫기(뒤 조각), 경고 이벤트(`warning`)의 Node 출력(사진에 없다).
//! 기다리는 곳에는 모두 상한이 있고, 순서는 sleep이 아니라 신호로 강제한다. 모든 폴더는 임시 폴더다. docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다.
mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_run::{
    begin_terminal_run, check_eligibility, close_human_prompt, note_terminal_activity, note_terminal_busy, open_terminal_run, terminal_busy, terminal_stall_ms, terminal_stall_nudge_max, ActiveRun, BeginOptions, Begun,
    EligibilityFacts, RunEffects, RunError, RunHost, RunSlot, Verified, STOPPED_BEFORE_OPEN,
};
use jangseung_server::engine::terminal_verification::{Verification, VerificationError};
use jangseung_io::change_tracker::{ChangeTracker, Fingerprinter, PendingFiles, TrackerOptions};
use jangseung_io::gate_state::{Gate, GateOptions};
use jangseung_io::workspace_state::Workspace;
use std::collections::BTreeMap;
use jangseung_session::claim::Phase;
use jangseung_session::status::{SessionState, SessionStatus};
use serde_json::{json, Value};
use tokio::sync::Notify;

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
    facts: Mutex<EligibilityFacts>,
    env: Mutex<HashMap<String, String>>,
    allow_next: AtomicBool,
    current: AtomicBool,
    running: AtomicBool,
    next_id: AtomicU64,
    /// 열린 실행을 붙이기 직전에 한 번 부르는 시험 갈고리
    gap: Mutex<Option<Box<dyn Fn(&FakeHost) + Send + Sync>>>,
    panic_on_emit: AtomicBool,
    events: Mutex<Vec<String>>,
}

impl FakeHost {
    fn new() -> Arc<Self> {
        Arc::new(FakeHost {
            state: SessionState::new(SessionStatus::Idle).unwrap(),
            runs: RunSlot::default(),
            log: Arc::new(Mutex::new(Vec::new())),
            facts: Mutex::new(EligibilityFacts { host_mode: true, backend: "claude-code".to_owned(), workspace_local: false, scope_bound: false }),
            env: Mutex::new(HashMap::new()),
            allow_next: AtomicBool::new(false),
            current: AtomicBool::new(true),
            running: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            gap: Mutex::new(None),
            panic_on_emit: AtomicBool::new(false),
            events: Mutex::new(Vec::new()),
        })
    }

    fn note(&self, text: impl Into<String>) {
        guard(&self.log).push(text.into());
    }

    fn log(&self) -> Vec<String> {
        guard(&self.log).clone()
    }

    fn events(&self) -> Vec<Value> {
        guard(&self.events).iter().map(|text| serde_json::from_str(text).unwrap()).collect()
    }

    fn event_types(&self) -> Vec<String> {
        self.events().iter().map(|event| event["type"].as_str().unwrap().to_owned()).collect()
    }

    fn set_env(&self, name: &str, value: &str) {
        guard(&self.env).insert(name.to_owned(), value.to_owned());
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
        guard(&self.facts).clone()
    }
    fn still_current(&self) -> bool {
        self.current.load(Ordering::SeqCst)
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
        "2026-12-02T00:00:00.000Z".to_owned()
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
        self.allow_next.load(Ordering::SeqCst)
    }
    fn clear_allow_check_changes_next(&self) {
        self.allow_next.store(false, Ordering::SeqCst);
        self.note("clear_allow");
    }
    fn emit(&self, event: &JsValue) {
        if self.panic_on_emit.load(Ordering::SeqCst) {
            panic!("시험이 시킨 패닉: emit");
        }
        let text = js_json::stringify(event);
        let kind = serde_json::from_str::<Value>(&text).unwrap()["type"].as_str().unwrap().to_owned();
        self.note(format!("emit:{kind}"));
        guard(&self.events).push(text);
    }
    fn mirror_busy(&self) {
        let busy = self.state.busy();
        self.running.store(busy, Ordering::SeqCst);
        self.note(format!("mirror:{busy}"));
    }
    fn start_stall_watch(&self, stall_ms: u64) {
        self.note(format!("stall:{stall_ms}"));
    }
    fn watch_cancel(&self, run: &Arc<ActiveRun>) {
        self.note(format!("watch_cancel:{}", run.id));
    }
    fn before_install(&self) {
        self.note("before_install");
        if let Some(hook) = guard(&self.gap).as_ref() {
            hook(self);
        }
    }
}

// ───────────────────────── 가짜 효과 ─────────────────────────

struct FakeEffects {
    log: Log,
    realign_error: Mutex<Option<String>>,
    /// `save_local_edits`의 답(내 폴더 방식의 직접 수정 저장). 기본은 남길 것이 없음
    local_edits: Mutex<Result<Option<Value>, String>>,
    fingerprint: Mutex<Result<String, String>>,
    violation: Mutex<Option<String>>,
    panic_realign: AtomicBool,
    /// `relaying`이 닿았다는 신호와 놓아 주는 신호(순서 강제)
    relaying_entered: Notify,
    relaying_release: Notify,
    hold_relaying: AtomicBool,
    /// `live_watch_violation`이 닿았다는 신호와 놓아 주는 신호
    watch_entered: Notify,
    watch_release: Notify,
    hold_watch: AtomicBool,
    relaying_calls: AtomicU64,
}

impl FakeEffects {
    fn new(host: &FakeHost) -> Arc<Self> {
        Arc::new(FakeEffects {
            log: host.log.clone(),
            realign_error: Mutex::new(None),
            local_edits: Mutex::new(Ok(None)),
            fingerprint: Mutex::new(Ok("fp-1".to_owned())),
            violation: Mutex::new(None),
            panic_realign: AtomicBool::new(false),
            relaying_entered: Notify::new(),
            relaying_release: Notify::new(),
            hold_relaying: AtomicBool::new(false),
            watch_entered: Notify::new(),
            watch_release: Notify::new(),
            hold_watch: AtomicBool::new(false),
            relaying_calls: AtomicU64::new(0),
        })
    }
    fn note(&self, text: &str) {
        guard(&self.log).push(text.to_owned());
    }
}

impl RunEffects for FakeEffects {
    fn save_local_edits(&self) -> jangseung_server::engine::terminal_core::BoxFut<'_, Result<Option<jangseung_guard::js_json::JsValue>, String>> {
        Box::pin(async move {
            self.note("local_edits");
            guard(&self.local_edits).clone().map(|value| value.map(|value| jangseung_session::json_text::parse_encoded(&value.to_string()).ok().expect("JSON")))
        })
    }

    fn relaying(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async move {
            self.relaying_calls.fetch_add(1, Ordering::SeqCst);
            self.note("relaying");
            if self.hold_relaying.load(Ordering::SeqCst) {
                self.relaying_entered.notify_one();
                self.relaying_release.notified().await;
            }
            Ok(())
        })
    }
    fn realign_git(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async move {
            self.note("realign");
            if self.panic_realign.load(Ordering::SeqCst) {
                panic!("시험이 시킨 패닉: realign");
            }
            match guard(&self.realign_error).clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async move {
            self.note("fingerprint");
            guard(&self.fingerprint).clone()
        })
    }
    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>> {
        Box::pin(async move {
            self.note("watch");
            if self.hold_watch.load(Ordering::SeqCst) {
                self.watch_entered.notify_one();
                self.watch_release.notified().await;
            }
            guard(&self.violation).clone()
        })
    }
}

fn prompt_options() -> BeginOptions {
    BeginOptions { from_prompt: true, read_only: None }
}

async fn begin(host: &Arc<FakeHost>, effects: &Arc<FakeEffects>, request: &str, options: BeginOptions) -> Result<Begun, RunError> {
    tokio::time::timeout(TIMEOUT, begin_terminal_run(host.as_ref(), effects.as_ref(), request, options)).await.expect("열기가 제때 끝나지 않았습니다")
}

fn opened(result: Result<Begun, RunError>) -> Arc<ActiveRun> {
    match result {
        Ok(Begun::Opened(run)) => run,
        other => panic!("열려야 한다: {other:?}"),
    }
}

fn busy(result: Result<Begun, RunError>) -> String {
    match result {
        Ok(Begun::Busy(text)) => text,
        other => panic!("바쁨이어야 한다: {other:?}"),
    }
}

/// 점유와 붙은 실행이 모두 비었다(반쯤 남지 않았다)
fn assert_clean(host: &FakeHost) {
    let view = host.state.claim_view();
    assert!(view.kind.is_none(), "점유가 남았다: {view:?}");
    assert!(host.runs.current().is_none(), "붙은 실행이 남았다");
    assert!(!host.running.load(Ordering::SeqCst), "거울이 바쁨으로 남았다");
    assert!(!host.state.busy());
}

// ───────────────────────── 단계 순서와 열린 상태 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 사람의_요청이_여는_실행은_node와_같은_순서로_효과를_부르고_열린_상태가_된다() {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    host.allow_next.store(true, Ordering::SeqCst);
    // 감시가 위반을 알려 주는 경우까지 한 번에: 경고 이벤트는 run_started 앞에 온다
    *guard(&effects.violation) = Some("관문 파일이 바뀌었습니다".to_owned());
    let run = opened(begin(&host, &effects, "[읽기만] 설명해 주세요", prompt_options()).await);
    // sessions.ts 6919~7020: 점유 → relaying → realign → (환경 읽기) → 지문(읽기만) → 감시 위반 → [붙이기] → 경고 → 허용 지움(읽기만이라 안 가져감) → 거울 → run_started → 정체 감시 → 취소 듣개
    assert_eq!(
        host.log(),
        vec!["relaying", "realign", "local_edits", "fingerprint", "watch", "before_install", "emit:agent", "mirror:true", "emit:run_started", "stall:120000", "watch_cancel:run1"],
        "단계 순서가 Node와 다르다"
    );
    assert_eq!(host.event_types(), vec!["agent", "run_started"]);
    assert_eq!(host.events()[0]["event"], json!({"type": "warning", "message": "[jangseung] 검증을 우회할 수 있는 일이 계속되고 있습니다: 관문 파일이 바뀌었습니다"}));
    // 읽기만 실행이라 켜 둔 허용은 가져가지 않았다
    assert!(host.allow_next.load(Ordering::SeqCst));
    let state = run.terminal().clone();
    assert!(state.read_only && !state.allow_check_changes && !state.opened_by_tool);
    assert_eq!(state.read_only_fingerprint.as_deref(), Some("fp-1"));
    assert_eq!(state.violation.as_deref(), Some("관문 파일이 바뀌었습니다"));
    assert_eq!((state.last_activity_ms, state.opened_ms, state.unsettled_attempts, state.model_calls, state.write_hooks), (1_000, 1_000, 0, 0, 0));
    assert!(!state.cli_at_input && !state.checking && !state.usage_incomplete && !state.telemetry_seen && state.limit_reason.is_none());
    // 점유는 이 실행의 표이고 열린 실행이다
    let view = host.state.claim_view();
    assert_eq!((view.kind.as_deref(), view.run_id.as_deref(), view.phase), (Some("run"), Some("run1"), Some(Phase::Running)));
    assert!(host.running.load(Ordering::SeqCst));
    assert_eq!(host.runs.started(), 1);
    assert!(Arc::ptr_eq(&open_terminal_run(host.as_ref()).unwrap(), &run));
    assert_eq!(terminal_busy(host.as_ref()).unwrap(), "[jangseung] 앞선 요청을 처리하는 중입니다(대화 창에서 보낸 요청이거나 검증 결과를 저장하는 중). 끝난 뒤 다시 보내세요.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 점유는_준비보다_먼저_잡히고_거울과_붙은_실행은_준비가_끝난_뒤에_선다() {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    effects.hold_relaying.store(true, Ordering::SeqCst);
    let task = {
        let (host, effects) = (host.clone(), effects.clone());
        tokio::spawn(async move { begin_terminal_run(host.as_ref(), effects.as_ref(), "고쳐 주세요", prompt_options()).await })
    };
    tokio::time::timeout(TIMEOUT, effects.relaying_entered.notified()).await.unwrap();
    // 준비를 기다리는 동안: 점유는 이미 잡혔고, 거울은 아직 바쁨이 아니고, 열린 실행은 아직 붙지 않았다
    assert!(host.state.busy(), "준비 전에 점유를 잡아야 한다");
    assert!(!host.running.load(Ordering::SeqCst), "거울은 붙이는 때 켜진다");
    assert!(host.runs.current().is_none(), "열린 실행은 준비가 끝난 뒤에 붙인다");
    assert!(open_terminal_run(host.as_ref()).is_none());
    // 준비 중에 온 다른 훅은 바쁨을 본다
    let other = busy(begin(&host, &effects, "또 다른 요청", prompt_options()).await);
    assert!(other.contains("앞선 요청을 처리하는 중"), "{other}");
    effects.relaying_release.notify_one();
    let run = opened(tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap());
    assert_eq!(run.id, "run1");
    assert_eq!(effects.relaying_calls.load(Ordering::SeqCst), 1, "바쁜 요청은 준비 효과를 부르지 않는다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 도구가_여는_실행은_허용을_가져가지_않고_사람의_요청이_여는_비읽기_실행만_가져간다() {
    // 사람의 요청 + 읽기만 아님 + 켜 둔 허용 → 가져가고 열린 뒤에 지운다(run_started보다 앞, 거울 앞)
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    host.allow_next.store(true, Ordering::SeqCst);
    let run = opened(begin(&host, &effects, "고쳐 주세요", prompt_options()).await);
    assert!(run.terminal().allow_check_changes);
    assert!(!host.allow_next.load(Ordering::SeqCst));
    assert_eq!(host.log(), vec!["relaying", "realign", "local_edits", "watch", "before_install", "clear_allow", "mirror:true", "emit:run_started", "stall:120000", "watch_cancel:run1"]);
    assert!(run.terminal().read_only_fingerprint.is_none(), "읽기만이 아니면 지문을 잡지 않는다");
    // 도구가 연 실행은 가져가지 않는다
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    host.allow_next.store(true, Ordering::SeqCst);
    let run = opened(begin(&host, &effects, "터미널에서 이어진 작업", BeginOptions { from_prompt: false, read_only: Some(false) }).await);
    let state = run.terminal().clone();
    assert!(!state.allow_check_changes && state.opened_by_tool);
    assert!(host.allow_next.load(Ordering::SeqCst));
    // 열지 못하면(점유를 잃음) 허용은 쓰이지 않은 채 남는다(N2)
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    host.allow_next.store(true, Ordering::SeqCst);
    effects.hold_watch.store(true, Ordering::SeqCst);
    let task = {
        let (host, effects) = (host.clone(), effects.clone());
        tokio::spawn(async move { begin_terminal_run(host.as_ref(), effects.as_ref(), "고쳐 주세요", prompt_options()).await })
    };
    tokio::time::timeout(TIMEOUT, effects.watch_entered.notified()).await.unwrap();
    stop_claim(&host);
    effects.watch_release.notify_one();
    busy(tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap());
    assert!(host.allow_next.load(Ordering::SeqCst), "열지 못했으면 켜 둔 허용은 그대로여야 한다");
}

/// 멈추기가 점유를 비운 것과 같다(`clear_slot`): 그 표로 푼다
fn stop_claim(host: &FakeHost) {
    let view = host.state.claim_view();
    assert!(view.kind.is_some(), "비울 점유가 없다");
    // 표는 모르므로 열린 실행·붙기 전 어느 쪽이든 같은 효과를 내는 길(상태 코어의 해제)을 쓴다: 지금 점유의 표 = 마지막으로 낸 표
    let ticket = (1..=50).find(|ticket| host.state.holds(*ticket)).expect("지금 점유의 표를 찾지 못했다");
    assert!(host.state.release(ticket));
}

// ───────────────────────── 점유는 하나 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 이미_바쁘면_준비도_이벤트도_없이_바쁨_글만_돌려준다() {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    opened(begin(&host, &effects, "첫 요청", prompt_options()).await);
    let before = host.log().len();
    let text = busy(begin(&host, &effects, "둘째 요청", prompt_options()).await);
    assert!(text.starts_with("[jangseung] 앞선 요청을 처리하는 중입니다"), "{text}");
    assert_eq!(host.log().len(), before, "바쁜 요청은 효과를 하나도 부르지 않는다");
    assert_eq!(host.runs.started(), 1);
    // 올리는 중이면 그 글이 먼저다(옛 `terminalBusy`와 같은 순서)
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    host.state.begin_export().unwrap();
    assert!(busy(begin(&host, &effects, "요청", prompt_options()).await).contains("원격 저장소에 올리는 중"));
    // 멈춘 세션은 받지 않는다
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    let _ = host.state.begin_stop();
    assert!(busy(begin(&host, &effects, "요청", prompt_options()).await).contains("중지"));
    assert_clean(&host);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 같은_세션의_훅_열여섯_개가_진짜_동시에_와도_점유와_실행은_하나만_생긴다() {
    for round in 0..30 {
        let host = FakeHost::new();
        let effects = FakeEffects::new(&host);
        effects.hold_relaying.store(true, Ordering::SeqCst);
        let barrier = Arc::new(tokio::sync::Barrier::new(16));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        for index in 0..16 {
            let (host, effects, barrier, tx) = (host.clone(), effects.clone(), barrier.clone(), tx.clone());
            tokio::spawn(async move {
                barrier.wait().await;
                let result = begin_terminal_run(host.as_ref(), effects.as_ref(), &format!("요청 {index}"), BeginOptions { from_prompt: true, read_only: Some(false) }).await;
                let _ = tx.send(result);
            });
        }
        drop(tx);
        // 바쁨 열다섯이 먼저 끝난다(이긴 하나는 준비 효과에서 놓아 줄 때까지 기다린다)
        for _ in 0..15 {
            let result = tokio::time::timeout(TIMEOUT, rx.recv()).await.expect("진 쪽이 제때 끝나지 않았다").unwrap();
            assert!(matches!(result, Ok(Begun::Busy(_))), "라운드 {round}: 진 쪽은 바쁨이어야 한다: {result:?}");
        }
        assert!(host.state.busy(), "라운드 {round}: 이긴 쪽의 점유가 있어야 한다");
        assert!(host.runs.current().is_none());
        effects.relaying_release.notify_one();
        let winner = tokio::time::timeout(TIMEOUT, rx.recv()).await.unwrap().unwrap();
        let run = opened(winner);
        assert_eq!(effects.relaying_calls.load(Ordering::SeqCst), 1, "라운드 {round}: 준비 효과는 한 번만");
        assert_eq!(host.event_types(), vec!["run_started"], "라운드 {round}");
        assert_eq!(host.runs.started(), 1);
        assert!(Arc::ptr_eq(&host.runs.current().unwrap(), &run));
    }
}

// ───────────────────────── 실패·패닉·Future 버림 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 준비가_실패하면_점유를_풀고_node와_같은_글로_거절한다() {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    *guard(&effects.realign_error) = Some("Git 맞추기 실패".to_owned());
    let text = busy(begin(&host, &effects, "고쳐 주세요", prompt_options()).await);
    assert_eq!(text, "[jangseung] 스튜디오 밖에서 바꾼 파일을 체크포인트로 남기지 못해 요청을 시작하지 않았습니다: Git 맞추기 실패");
    assert_eq!(host.log(), vec!["relaying", "realign", "mirror:false"], "준비 뒤 단계(지문·감시·붙이기·이벤트)는 부르지 않는다");
    assert_clean(&host);
    assert_eq!(host.runs.started(), 0);
    // 풀린 점유로 다음 요청이 열린다
    *guard(&effects.realign_error) = None;
    opened(begin(&host, &effects, "다시", prompt_options()).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 내_폴더_방식의_직접_수정을_남기면_run_started_앞에_local_edits_saved를_내고_남기지_못하면_node와_같은_글로_거절한다() {
    // 남겼다: Node `beginTerminalRun`처럼 준비 단계에서 바로 이벤트를 낸다(실행 이벤트보다 앞)
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    let checkpoint = json!({"sha": "a".repeat(40), "message": "직접 수정: 파일 1개", "files": ["app/human.txt"]});
    *guard(&effects.local_edits) = Ok(Some(checkpoint.clone()));
    opened(begin(&host, &effects, "고쳐 주세요", prompt_options()).await);
    assert_eq!(host.event_types(), vec!["local_edits_saved", "run_started"]);
    assert_eq!(host.events()[0], json!({"type": "local_edits_saved", "checkpoint": checkpoint, "reason": "request"}));
    // 남기지 못했다: 점유를 풀고 거절한다. 실행·이벤트가 없다
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    *guard(&effects.local_edits) = Err("시크릿 선언".to_owned());
    let text = busy(begin(&host, &effects, "고쳐 주세요", prompt_options()).await);
    assert_eq!(text, "[jangseung] 스튜디오 밖에서 바꾼 파일을 체크포인트로 남기지 못해 요청을 시작하지 않았습니다: 시크릿 선언");
    assert_eq!(host.log(), vec!["relaying", "realign", "local_edits", "mirror:false"]);
    assert!(host.event_types().is_empty());
    assert_clean(&host);
    // 맞추기가 실패하면 직접 수정 저장을 부르지 않는다(Node: 같은 try 안의 앞 단계)
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    *guard(&effects.realign_error) = Some("Git 맞추기 실패".to_owned());
    *guard(&effects.local_edits) = Ok(Some(checkpoint));
    busy(begin(&host, &effects, "고쳐 주세요", prompt_options()).await);
    assert!(!host.log().contains(&"local_edits".to_owned()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 던지는_자리는_점유를_풀고_실패로_돌려준다() {
    // 정체 감시 주기 오타(열기 전에 던진다)
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    host.set_env("JANGSEUNG_TERMINAL_STALL_SECONDS", "abc");
    let result = begin(&host, &effects, "고쳐 주세요", prompt_options()).await;
    assert_eq!(result.unwrap_err(), RunError::Failed("JANGSEUNG_TERMINAL_STALL_SECONDS는 양의 정수여야 합니다 (지금 값: abc)".to_owned()));
    assert_clean(&host);
    assert!(!host.log().iter().any(|line| line == "watch" || line.starts_with("emit")), "던진 뒤 단계가 돌았다: {:?}", host.log());
    // 읽기만 지문 읽기 실패
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    *guard(&effects.fingerprint) = Err("git status 실패".to_owned());
    let result = begin(&host, &effects, "[읽기만] 설명해 주세요", prompt_options()).await;
    assert_eq!(result.unwrap_err(), RunError::Failed("git status 실패".to_owned()));
    assert_clean(&host);
    assert!(host.events().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 효과가_패닉해도_점유와_붙은_실행이_남지_않는다() {
    // 기다리는 효과 안의 패닉
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    effects.panic_realign.store(true, Ordering::SeqCst);
    let handle = {
        let (host, effects) = (host.clone(), effects.clone());
        tokio::spawn(async move { begin_terminal_run(host.as_ref(), effects.as_ref(), "고쳐 주세요", prompt_options()).await })
    };
    assert!(tokio::time::timeout(TIMEOUT, handle).await.unwrap().unwrap_err().is_panic());
    assert_clean(&host);
    assert!(host.events().is_empty());
    // 붙인 뒤(잠금을 쥔 채) 이벤트를 내다 패닉: 붙인 실행도 떼어야 한다
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    host.panic_on_emit.store(true, Ordering::SeqCst);
    let handle = {
        let (host, effects) = (host.clone(), effects.clone());
        tokio::spawn(async move { begin_terminal_run(host.as_ref(), effects.as_ref(), "고쳐 주세요", prompt_options()).await })
    };
    assert!(tokio::time::timeout(TIMEOUT, handle).await.unwrap().unwrap_err().is_panic());
    assert_clean(&host);
    // 오염된 잠금도 다음 열기를 막지 않는다
    host.panic_on_emit.store(false, Ordering::SeqCst);
    opened(begin(&host, &effects, "다시", prompt_options()).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 열기_future가_버려지면_되돌리고_아무것도_반쯤_남지_않는다() {
    for hold_watch in [false, true] {
        let host = FakeHost::new();
        let effects = FakeEffects::new(&host);
        if hold_watch {
            effects.hold_watch.store(true, Ordering::SeqCst);
        } else {
            effects.hold_relaying.store(true, Ordering::SeqCst);
        }
        let handle = {
            let (host, effects) = (host.clone(), effects.clone());
            tokio::spawn(async move { begin_terminal_run(host.as_ref(), effects.as_ref(), "[읽기만] 설명", prompt_options()).await })
        };
        if hold_watch {
            tokio::time::timeout(TIMEOUT, effects.watch_entered.notified()).await.unwrap();
        } else {
            tokio::time::timeout(TIMEOUT, effects.relaying_entered.notified()).await.unwrap();
        }
        assert!(host.state.busy(), "버리기 전에는 점유가 있어야 한다");
        handle.abort();
        assert!(tokio::time::timeout(TIMEOUT, handle).await.unwrap().unwrap_err().is_cancelled());
        assert_clean(&host);
        assert!(host.events().is_empty());
        // 놓아 주는 신호가 늦게 와도 아무 일도 없다
        effects.relaying_release.notify_one();
        effects.watch_release.notify_one();
        opened(begin(&host, &FakeEffects::new(&host), "다시", prompt_options()).await);
    }
}

// ───────────────────────── 점유 잃음(기다리는 사이 멈추기가 비웠다) ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 기다리는_사이_점유를_잃으면_열지_않고_이벤트도_내지_않는다() {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    effects.hold_watch.store(true, Ordering::SeqCst);
    let task = {
        let (host, effects) = (host.clone(), effects.clone());
        tokio::spawn(async move { begin_terminal_run(host.as_ref(), effects.as_ref(), "고쳐 주세요", prompt_options()).await })
    };
    tokio::time::timeout(TIMEOUT, effects.watch_entered.notified()).await.unwrap();
    stop_claim(&host);
    effects.watch_release.notify_one();
    assert_eq!(busy(tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap()), STOPPED_BEFORE_OPEN);
    assert_clean(&host);
    assert!(host.events().is_empty(), "점유를 잃은 열기가 이벤트를 냈다: {:?}", host.event_types());
    assert_eq!(host.runs.started(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 점유_확인과_붙이기_사이에_멈추기가_비워도_붙은_실행이_남지_않는다() {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    // 붙이기 직전(Node의 "재확인"이 있던 자리)에 멈추기가 점유를 비운다
    *guard(&host.gap) = Some(Box::new(|host: &FakeHost| stop_claim(host)));
    assert_eq!(busy(begin(&host, &effects, "고쳐 주세요", prompt_options()).await), STOPPED_BEFORE_OPEN);
    assert_clean(&host);
    assert!(host.events().is_empty());
    assert!(!host.log().iter().any(|line| line.starts_with("emit") || line.starts_with("stall") || line.starts_with("watch_cancel")), "{:?}", host.log());
    // 세션이 표에서 바뀌었어도(지우기·다시 열기) 같다
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    *guard(&host.gap) = Some(Box::new(|host: &FakeHost| host.current.store(false, Ordering::SeqCst)));
    assert_eq!(busy(begin(&host, &effects, "고쳐 주세요", prompt_options()).await), STOPPED_BEFORE_OPEN);
    assert_clean(&host);
    assert!(host.events().is_empty());
}

// ───────────────────────── 실험 경로 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 실험_경로는_아무것도_잡기_전에_err로_닫는다() {
    let base = EligibilityFacts { host_mode: true, backend: "claude-code".to_owned(), workspace_local: false, scope_bound: false };
    assert_eq!(check_eligibility(&base), Ok(()));
    // 내 폴더 방식은 연다(ADR-360): 사용자 폴더 자리 확인은 여는 쪽(`terminal_open`)이 한다
    assert_eq!(check_eligibility(&EligibilityFacts { workspace_local: true, ..base.clone() }), Ok(()));
    let cases: Vec<(&str, EligibilityFacts)> = vec![
        ("codex", EligibilityFacts { backend: "codex".to_owned(), ..base.clone() }),
        ("commandcode", EligibilityFacts { backend: "commandcode".to_owned(), ..base.clone() }),
        ("opencode", EligibilityFacts { backend: "opencode".to_owned(), ..base.clone() }),
        ("gemini", EligibilityFacts { backend: "gemini".to_owned(), ..base.clone() }),
        ("api", EligibilityFacts { backend: "api".to_owned(), ..base.clone() }),
        ("빈 백엔드", EligibilityFacts { backend: String::new(), ..base.clone() }),
        ("컨테이너", EligibilityFacts { host_mode: false, ..base.clone() }),
        ("쓰기 범위", EligibilityFacts { scope_bound: true, ..base.clone() }),
    ];
    for (name, facts) in cases {
        assert!(check_eligibility(&facts).is_err(), "{name}");
        let host = FakeHost::new();
        let effects = FakeEffects::new(&host);
        *guard(&host.facts) = facts;
        let result = begin(&host, &effects, "고쳐 주세요", prompt_options()).await;
        assert!(matches!(result, Err(RunError::Unsupported(_))), "{name}: {result:?}");
        assert!(host.log().is_empty(), "{name}: 거절은 효과를 부르지 않는다: {:?}", host.log());
        assert_clean(&host);
        assert_eq!(host.state.claim_view().kind, None);
    }
}

// ───────────────────────── 열린 실행의 읽기·표시 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 열린_실행만_열린_것으로_읽히고_입력창_신호와_활동_표시가_움직인다() {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    assert!(open_terminal_run(host.as_ref()).is_none());
    note_terminal_busy(host.as_ref()); // 실행이 없으면 아무 일도 없다
    let run = opened(begin(&host, &effects, "고쳐 주세요", prompt_options()).await);
    {
        let mut state = run.terminal();
        state.cli_at_input = true;
        state.stall_notified = true;
        state.last_activity_ms = 5;
        state.human_prompt_at = Some(500);
    }
    note_terminal_busy(host.as_ref());
    assert!(!run.terminal().cli_at_input);
    note_terminal_activity(host.as_ref(), &run);
    let snapshot = run.terminal().clone();
    assert_eq!((snapshot.last_activity_ms, snapshot.stall_notified), (1_000, false));
    // 사람의 창: 연 지 settle이 안 지났으면 남기고, 지났으면 지운다(now=1000, 열린 500 → 500ms 지남)
    close_human_prompt(host.as_ref(), Some(600));
    assert_eq!(run.terminal().human_prompt_at, Some(500));
    close_human_prompt(host.as_ref(), Some(400));
    assert_eq!(run.terminal().human_prompt_at, None);
    // 취소 중이면 열린 실행이 아니다(닫는 중인 실행에 이어 붙지 않는다)
    assert!(host.state.set_phase(run.ticket, Phase::Cancelling));
    assert!(open_terminal_run(host.as_ref()).is_none());
    assert!(host.runs.current().is_some(), "걸려 있기는 하다(닫는 쪽이 본다)");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 다음_실행이_열리면_앞_실행은_열린_실행이_아니다() {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    let first = opened(begin(&host, &effects, "하나", prompt_options()).await);
    assert!(host.state.release(first.ticket));
    host.mirror_busy();
    let second = opened(begin(&host, &effects, "둘", prompt_options()).await);
    assert_ne!(first.ticket, second.ticket);
    assert!(!host.state.terminal_run_open(first.ticket));
    assert!(Arc::ptr_eq(&open_terminal_run(host.as_ref()).unwrap(), &second));
    assert_eq!(host.runs.started(), 2);
}

// ───────────────────────── 환경 값 ─────────────────────────

fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
    move |name| map.get(name).cloned()
}

#[test]
fn 정체_감시_환경_값은_node와_같게_읽고_오타는_던진다() {
    let stall = |value: Option<&str>| terminal_stall_ms(&env_of(&value.map(|v| vec![("JANGSEUNG_TERMINAL_STALL_SECONDS", v)]).unwrap_or_default()));
    assert_eq!(stall(None), Ok(120_000));
    assert_eq!(stall(Some("")), Ok(120_000));
    assert_eq!(stall(Some("   ")), Ok(120_000));
    assert_eq!(stall(Some("30")), Ok(30_000));
    assert_eq!(stall(Some(" 30 ")), Ok(30_000));
    for bad in ["0", "00", "-1", "1.5", "abc", "1e3", "+5", "٣"] {
        assert_eq!(stall(Some(bad)), Err(format!("JANGSEUNG_TERMINAL_STALL_SECONDS는 양의 정수여야 합니다 (지금 값: {bad})")), "{bad}");
    }
    let nudge = |on: Option<&str>, max: Option<&str>| {
        let mut pairs = Vec::new();
        if let Some(on) = on {
            pairs.push(("JANGSEUNG_TERMINAL_STALL_NUDGE", on));
        }
        if let Some(max) = max {
            pairs.push(("JANGSEUNG_TERMINAL_STALL_NUDGE_MAX", max));
        }
        terminal_stall_nudge_max(&env_of(&pairs))
    };
    assert_eq!(nudge(None, None), Ok(0));
    assert_eq!(nudge(Some(""), Some("3")), Ok(0));
    assert_eq!(nudge(Some("0"), Some("zzz")), Ok(0), "꺼져 있으면 최대 값은 읽지 않는다");
    assert_eq!(nudge(Some("1"), None), Ok(1));
    assert_eq!(nudge(Some("1"), Some("")), Ok(1));
    assert_eq!(nudge(Some("1"), Some("5")), Ok(5));
    assert_eq!(nudge(Some("on"), None), Err("JANGSEUNG_TERMINAL_STALL_NUDGE는 1(켬) 또는 0(끔)이어야 합니다 (지금 값: on)".to_owned()));
    for bad in ["0", "6", "x", "2.5", "-1"] {
        assert_eq!(nudge(Some("1"), Some(bad)), Err(format!("JANGSEUNG_TERMINAL_STALL_NUDGE_MAX는 1 이상 5 이하의 정수여야 합니다 (지금 값: {bad})")), "{bad}");
    }
}

// ───────────────────────── 변경 전 기준 자리 ─────────────────────────

/// 시험이 쓰는 변경 전 기준(H4e에서 `Verified`가 `Arc<Verification>`이 되어 `u32` 같은 값을 넣을 수 없다). 값은 작업 공간의 위치로 구별한다
async fn verified(tag: u32) -> Verified {
    let root = std::path::PathBuf::from(format!("/nonexistent-h4e-{tag}"));
    let workspace = Arc::new(Workspace::new(&root));
    let pending: PendingFiles = Arc::new(|| Box::pin(async { Ok(Vec::new()) }));
    let fingerprint: Fingerprinter = Arc::new(|_| Box::pin(async { Ok(BTreeMap::new()) }));
    let tracker = Arc::new(ChangeTracker::new(workspace.clone(), pending, TrackerOptions { tolerate_existing: false, fingerprint }));
    let project = js_json::parse_native(&format!(r#"{{"root":{:?},"spec":{{}},"managed":[]}}"#, root.to_string_lossy())).unwrap();
    let gate = Gate::create(GateOptions { project, workspace: workspace.clone(), allow_breaking: false, max_verify_attempts: 3, allow_check_changes: false, light: false, recheck: false }).await.unwrap();
    Arc::new(Verification { workspace, tracker, gate: Arc::new(gate), gate_tests: JsValue::Arr(Vec::new()) })
}

fn tag_of(value: &Verified) -> u32 {
    value.workspace.root().to_str().unwrap().strip_prefix("/nonexistent-h4e-").unwrap().parse().unwrap()
}

async fn run_for_verification() -> (Arc<FakeHost>, Arc<ActiveRun>) {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    let run = opened(begin(&host, &effects, "고쳐 주세요", prompt_options()).await);
    (host, run)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 변경_전_기준은_실행마다_한_번_만들고_동시에_부른_쪽은_같은_시도를_기다린다() {
    let (_host, run) = run_for_verification().await;
    let made = Arc::new(AtomicU64::new(0));
    let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let first = {
        let (run, made, entered, release) = (run.clone(), made.clone(), entered.clone(), release.clone());
        tokio::spawn(async move {
            run.ensure_verification(|| async move {
                made.fetch_add(1, Ordering::SeqCst);
                entered.notify_one();
                release.notified().await;
                Ok(verified(7).await)
            })
            .await
        })
    };
    tokio::time::timeout(TIMEOUT, entered.notified()).await.unwrap();
    // 만드는 중에 온 둘째는 새로 만들지 않고 같은 시도를 기다린다
    let second = {
        let (run, made) = (run.clone(), made.clone());
        tokio::spawn(async move {
            run.ensure_verification(|| async move {
                made.fetch_add(100, Ordering::SeqCst);
                Ok(verified(8).await)
            })
            .await
        })
    };
    assert!(!run.verification_ready());
    release.notify_one();
    let (a, b) = (tokio::time::timeout(TIMEOUT, first).await.unwrap().unwrap().unwrap(), tokio::time::timeout(TIMEOUT, second).await.unwrap().unwrap().unwrap());
    assert_eq!(tag_of(&a), 7);
    assert_eq!(tag_of(&b), 7, "둘째도 첫 시도의 값을 받는다");
    assert_eq!(made.load(Ordering::SeqCst), 1);
    assert!(run.verification_ready());
    // 만든 뒤의 호출은 다시 만들지 않는다
    let again = run.ensure_verification(|| async { Ok(verified(9).await) }).await.unwrap();
    assert_eq!(tag_of(&again), 7);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 변경_전_기준이_실패하면_모두_같은_오류를_받고_버려져_다음에_다시_만든다() {
    let (_host, run) = run_for_verification().await;
    let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let first = {
        let (run, entered, release) = (run.clone(), entered.clone(), release.clone());
        tokio::spawn(async move {
            run.ensure_verification(|| async move {
                entered.notify_one();
                release.notified().await;
                Err(VerificationError::failed("샌드박스를 켜지 못했습니다"))
            })
            .await
        })
    };
    tokio::time::timeout(TIMEOUT, entered.notified()).await.unwrap();
    let waiter = {
        let run = run.clone();
        tokio::spawn(async move { run.ensure_verification(|| async { Ok(verified(1).await) }).await })
    };
    // 둘째 호출이 첫 시도를 쥐고 기다리기 시작한 뒤에 푼다(자리 + 첫 호출 + 둘째 호출). 확인 없이 풀면 둘째가 버려진 뒤에 와 자기 시도를 만든다(#1622)
    tokio::time::timeout(TIMEOUT, async {
        while run.verification_holders() < 3 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("둘째 호출이 첫 시도를 기다리지 않았다");
    release.notify_one();
    let (a, b) = (tokio::time::timeout(TIMEOUT, first).await.unwrap().unwrap(), tokio::time::timeout(TIMEOUT, waiter).await.unwrap().unwrap());
    assert_eq!(a.unwrap_err().message, "샌드박스를 켜지 못했습니다");
    assert_eq!(b.unwrap_err().message, "샌드박스를 켜지 못했습니다", "기다리던 쪽은 기준 없이 통과하지 않는다");
    assert!(!run.verification_ready());
    // 실패한 시도는 남지 않는다: 다음 필요 때 다시 만든다
    let retried = run.ensure_verification(|| async { Ok(verified(2).await) }).await.unwrap();
    assert_eq!(tag_of(&retried), 2);
    assert!(run.verification_ready());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 변경_전_기준을_만들다_패닉하거나_부른_쪽이_버려져도_반쯤_남지_않는다() {
    let (_host, run) = run_for_verification().await;
    // 패닉은 오류가 되고 버려진다
    let result = run.ensure_verification(|| async { panic!("시험이 시킨 패닉: 기준") }).await;
    assert!(result.is_err(), "패닉한 기준을 통과로 읽었다");
    assert!(!run.verification_ready());
    // 만들다 모두 버려지면(훅 연결 끊김) 아무것도 남지 않는다
    let entered = Arc::new(Notify::new());
    let handle = {
        let (run, entered) = (run.clone(), entered.clone());
        tokio::spawn(async move {
            run.ensure_verification(|| async move {
                entered.notify_one();
                std::future::pending::<()>().await;
                Ok(verified(0).await)
            })
            .await
        })
    };
    tokio::time::timeout(TIMEOUT, entered.notified()).await.unwrap();
    handle.abort();
    assert!(tokio::time::timeout(TIMEOUT, handle).await.unwrap().unwrap_err().is_cancelled());
    assert!(!run.verification_ready(), "만들다 버려진 기준이 준비된 것으로 남았다");
    let rebuilt = run.ensure_verification(|| async { Ok(verified(3).await) }).await.unwrap();
    assert_eq!(tag_of(&rebuilt), 3);
    // 만드는 쪽 하나가 버려져도 기다리던 다른 쪽이 이어서 만든다
    let (run2_host, run2) = run_for_verification().await;
    let _ = run2_host;
    let (entered2, _never) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let doomed = {
        let (run2, entered2) = (run2.clone(), entered2.clone());
        tokio::spawn(async move {
            run2.ensure_verification(|| async move {
                entered2.notify_one();
                std::future::pending::<()>().await;
                Ok(verified(0).await)
            })
            .await
        })
    };
    tokio::time::timeout(TIMEOUT, entered2.notified()).await.unwrap();
    let survivor = {
        let run2 = run2.clone();
        tokio::spawn(async move { run2.ensure_verification(|| async { Ok(verified(4).await) }).await })
    };
    doomed.abort();
    let value = tokio::time::timeout(TIMEOUT, survivor).await.unwrap().unwrap().unwrap();
    assert_eq!(tag_of(&value), 4);
}
