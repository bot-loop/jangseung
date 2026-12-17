//! 터미널 실행 닫기의 조립(`engine/close_run.rs`, H6a-4b, ADR-301, #1662)을 가짜 효과로 본다. 어디에도 잇지 않았다: 시험이 새 함수를 직접 부른다.
//!
//! 수명 코어(`SessionState`)와 실행 열기(`begin_terminal_run`)는 진짜이고, 세션에 닿는 효과(`CloseHost`)만 순서를 기록하는 가짜다.
//! 진짜 세션 위의 시험은 `engine_close_run_session.rs`가 본다.
//! 단계 순서는 코어의 닫기 판정 벡터(`apps/studio/lib/server/session-terminal-close-vectors.json`, 진짜 TS가 낸 값) 가운데 내 폴더 방식이 아닌 것 전부로 견준다:
//! 판정이 내린 일(되돌리기·켜지 않은 세션 되돌리기·플랫폼 알림·아무것도 안 함)이 이 모듈의 단계로 그대로 나타나는가.
//! 모든 기다림에는 상한이 있다. 파일·docker·네트워크를 쓰지 않는다.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_server::auth::Env;
use jangseung_server::engine::close_run::{abandon_terminal_run, settle_terminal_run, Abandon, CloseHost, ClosedRevert, RevertCall, Settled};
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
    /// 내 폴더 세션인가(`local()`)
    local: AtomicBool,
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
            local: AtomicBool::new(false),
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
        self.local.load(Ordering::SeqCst)
    }

    fn keep_agent_changes(&self) -> jangseung_server::engine::terminal_core::BoxFut<'_, ()> {
        Box::pin(async move { self.note("keep") })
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

// ───────────────────────── 단계 순서 ─────────────────────────

/// 진짜 TS의 닫기 판정 벡터 전부(내 폴더 방식 포함, ADR-353)로: 판정이 내린 일이 이 모듈의 단계로 그대로 나타나고, 끝 알림이 판정의 끝 상태로 나간다.
/// 내 폴더 세션이 되돌리지 않고 닫으면(`kept`) 점유를 풀기 전에 남은 변경을 기억한다(`keepAgentChanges`)
#[tokio::test]
async fn 닫기_판정_벡터_전부에서_판정이_내린_단계만_순서대로_돈다() {
    let vectors: Value = serde_json::from_str(include_str!("../../../apps/studio/lib/server/session-terminal-close-vectors.json")).expect("벡터 파일");
    let mut seen = 0;
    for (key, vector) in vectors.as_object().unwrap() {
        let Some(rest) = key.strip_prefix("session-terminal-close-legacy:legacyClose(") else { continue };
        let facts: Value = serde_json::from_str(rest.strip_suffix(')').unwrap()).unwrap();
        let facts = &facts[0];
        let local = facts["local"].as_bool().unwrap();
        let expected = &vector["v"];
        let fake = FakeClose::new();
        fake.local.store(local, Ordering::SeqCst);
        let run = fake.open("요청").await;
        fake.set_stopping(&[facts["stopping"].as_bool().unwrap()]);
        fake.ready.store(facts["ready"].as_bool().unwrap(), Ordering::SeqCst);
        fake.booted.store(facts["booted"].as_bool().unwrap(), Ordering::SeqCst);
        let status = EndStatus::parse(facts["status"].as_str().unwrap()).unwrap();
        let platform = facts["platformFailure"].as_bool().unwrap().then_some("도커가 응답하지 않습니다");
        let reason = facts["hasReason"].as_bool().unwrap().then_some("사유");
        close(&fake, &run, Abandon { status, reason, platform_failure: platform, outcome_known: false }).await;
        let log = fake.log();
        let steps: Vec<&str> = log.iter().map(String::as_str).filter(|line| line.starts_with("revert:") || line.starts_with("notice:")).collect();
        let want_step = match expected["action"].as_str().unwrap() {
            "revert" => Some(format!("revert:host_only=false,cancelled={},read_only=false", status == EndStatus::Cancelled)),
            "revert_host_only" => Some(format!("revert:host_only=true,cancelled={},read_only=false", status == EndStatus::Cancelled)),
            "notice_platform" => Some("notice:".to_owned()),
            _ => None,
        };
        match &want_step {
            Some(want) => assert!(steps.len() == 1 && steps[0].starts_with(want.as_str()), "{key}: 단계 {steps:?} != {want}"),
            None => assert!(steps.is_empty(), "{key}: 단계가 없어야 한다: {steps:?}"),
        }
        // 기억하기: 되돌리지 않는 닫기(`kept`)에서만, 그리고 점유를 풀기 전에
        let keep_at = log.iter().position(|line| line == "keep");
        let mirror_at = log.iter().position(|line| line == "mirror:busy=false,slot_empty=true");
        if expected["text"] == "kept" {
            assert!(keep_at.is_some() && keep_at < mirror_at, "{key}: 되돌리지 않고 닫으면 점유를 풀기 전에 기억한다: {log:?}");
        } else {
            assert!(keep_at.is_none(), "{key}: 기억하지 않는다: {log:?}");
        }
        // 끝 알림은 늘 있고, 멈추는 중이 아니면 판정의 끝 상태로 `run_finished`가 나간다
        assert!(log.iter().any(|line| line == "mirror:busy=false,slot_empty=true"), "{key}: 떼고 푼 뒤에 끝 알림이어야 한다: {log:?}");
        let finished: Vec<Value> = fake.events().into_iter().filter(|event| event["type"] == "run_finished").collect();
        if facts["stopping"].as_bool().unwrap() {
            assert!(finished.is_empty(), "{key}: 멈추는 중에는 끝 알림을 내지 않는다");
        } else {
            assert_eq!(finished.len(), 1, "{key}");
            assert_eq!(finished[0]["status"], expected["status"], "{key}");
        }
        assert!(run.cancel.is_cancelled(), "{key}: 중단 신호가 올라야 한다");
        assert!(!fake.host.state.busy(), "{key}: 점유가 풀려야 한다");
        seen += 1;
    }
    // 상태 3 x 멈춤 2 x 플랫폼 2 x 내 폴더 2 x 준비 2 x 켬 2 x 사유 2 = 192
    assert_eq!(seen, 192, "벡터가 모두 돌아야 한다");
}

#[tokio::test]
async fn 되돌린_실행의_단계는_되돌리기_알림_떼기_끝알림_저장_순서다() {
    let fake = FakeClose::new();
    fake.set_revert(RevertBehavior::Ok(ClosedRevert { files: files(&["a.txt", "b.txt"]), kept_docs: vec![] }));
    let run = fake.open("고쳐 주세요").await;
    let summary = close(&fake, &run, abandon(EndStatus::Failed, Some("검증을 통과하지 못했습니다"))).await;
    let log = fake.log();
    assert_eq!(log.len(), 8, "{log:?}");
    assert_eq!(log[0], "revert:host_only=false,cancelled=false,read_only=false");
    assert!(log[1].starts_with("note:[jangseung] 앞 요청(\"고쳐 주세요\")의 변경은") && log[1].contains("되돌린 파일 2개: a.txt, b.txt."), "{}", log[1]);
    assert_eq!(&log[2..], ["mirror:busy=false,slot_empty=true", "attention", "closed_run:run1:5000:5000", "observe:gate=false,status=failed,platform=None,model=Some(\"claude-sonnet\")", "emit:run_finished", "persist"]);
    assert_eq!(summary, "검증을 통과하지 못했습니다\n\n바뀐 파일 2개를 되돌렸습니다(대화 탭에서 되살릴 수 있습니다).");
    // 끝 알림의 글은 돌려주는 글과 같다
    let finished = &fake.events()[0];
    assert_eq!(finished["summary"], summary.as_str());
    assert_eq!(finished["runId"], "run1");
    assert_eq!(finished["sessionTokens"], serde_json::json!({ "input": 7 }));
    assert_eq!(finished["nextDemoRequest"], "다음 요청");
    assert!(finished.get("platformFailure").is_none() && finished.get("usage").is_none(), "{finished}");
}

#[tokio::test]
async fn 중단_신호는_되돌리기보다_먼저_올라간다() {
    let fake = FakeClose::new();
    let run = fake.open("요청").await;
    assert!(!run.cancel.is_cancelled());
    close(&fake, &run, abandon(EndStatus::Cancelled, None)).await;
    assert_eq!(*guard(&fake.cancel_seen), vec![true], "되돌리기가 불릴 때 기다리던 훅이 허용을 받지 못하게 신호가 올라 있어야 한다");
}

#[tokio::test]
async fn 이미_닫은_실행은_아무것도_하지_않는다() {
    let fake = FakeClose::new();
    let run = fake.open("요청").await;
    close(&fake, &run, abandon(EndStatus::Failed, Some("첫째"))).await;
    let before = fake.log();
    let events = fake.events().len();
    let again = close(&fake, &run, abandon(EndStatus::Failed, Some("둘째"))).await;
    assert_eq!(again, "", "이미 닫았으면 빈 글");
    settle_terminal_run(&*fake, &run, &Settled { status: FinishedStatus::Done, summary: "통과", incomplete: None, unguarded_writes: false }).await;
    assert_eq!(fake.log(), before, "두 번 닫지 않는다");
    assert_eq!(fake.events().len(), events);
    // 통과로 먼저 닫은 실행을 실패로 다시 닫지도 않는다
    let other = fake.open("또 다른 요청").await;
    settle_terminal_run(&*fake, &other, &Settled { status: FinishedStatus::Done, summary: "통과", incomplete: None, unguarded_writes: false }).await;
    fake.clear_log();
    assert_eq!(close(&fake, &other, abandon(EndStatus::Failed, Some("뒤늦은 실패"))).await, "");
    assert!(fake.log().is_empty(), "{:?}", fake.log());
    // 코어에서 이미 닫기를 시작한 실행(이 모듈을 거치지 않았다)은 이 모듈도 건드리지 않는다: 중단 신호를 올리지 않고 아무 효과도 부르지 않는다
    fake.clear_log();
    let taken = fake.open("코어가 먼저 닫은 요청").await;
    assert!(fake.host.state.begin_terminal_close(taken.ticket, jangseung_session::terminal::CloseKind::Settle(FinishedStatus::Done)).is_some());
    settle_terminal_run(&*fake, &taken, &Settled { status: FinishedStatus::Done, summary: "통과", incomplete: None, unguarded_writes: false }).await;
    assert!(fake.log().is_empty() && fake.events().is_empty(), "{:?}", fake.log());
    assert!(!taken.cancel.is_cancelled(), "이미 닫힌 실행에 중단 신호를 올리지 않는다");
}

// ───────────────────────── 멈추는 중 ─────────────────────────

#[tokio::test]
async fn 멈추는_중이면_되돌리지_않고_끝_알림도_내지_않으며_돌려주는_값은_사유_그대로다() {
    let fake = FakeClose::new();
    fake.set_stopping(&[true]);
    let run = fake.open("요청").await;
    let summary = close(&fake, &run, abandon(EndStatus::Failed, Some("사유 글"))).await;
    assert_eq!(summary, "사유 글");
    let log = fake.log();
    assert!(!log.iter().any(|line| line.starts_with("revert:")), "{log:?}");
    assert!(!log.iter().any(|line| line.starts_with("observe:")), "멈추는 중에는 관측을 남기지 않는다: {log:?}");
    assert!(fake.events().is_empty(), "{:?}", fake.events());
    // 점유 거울·주의 지우기·닫힌 실행 적기는 한다
    assert!(log.contains(&"attention".to_owned()) && log.iter().any(|line| line.starts_with("closed_run:")), "{log:?}");
    assert!(!fake.host.state.busy());
}

/// 시작 때는 멈추는 중이라 글이 정해졌는데 끝 알림 때는 신호가 내려가 있는 경우(시험의 가짜가 만든다): 글은 "세션을 멈췄습니다."이고 platformFailure 키는 없다
#[tokio::test]
async fn 멈춤으로_닫은_실행의_끝_글은_세션을_멈췄다고_말하고_플랫폼_사유를_싣지_않는다() {
    let fake = FakeClose::new();
    fake.set_stopping(&[true, false]);
    let run = fake.open("요청").await;
    let summary = close(&fake, &run, Abandon { status: EndStatus::Failed, reason: Some("사유 글"), platform_failure: Some("도커 죽음"), outcome_known: false }).await;
    assert_eq!(summary, "사유 글");
    let finished = &fake.events()[0];
    assert_eq!(finished["summary"], "세션을 멈췄습니다.");
    assert_eq!(finished["status"], "cancelled");
    assert!(finished.get("platformFailure").is_none(), "{finished}");
}

// ───────────────────────── 되돌리기 실패 ─────────────────────────

#[tokio::test]
async fn 되돌리지_못하면_이유를_글로_남기고_알림을_쌓지_않고_계속_닫는다() {
    let fake = FakeClose::new();
    fake.set_revert(RevertBehavior::Err("보관본을 쓰지 못했습니다".to_owned()));
    let run = fake.open("요청").await;
    let summary = close(&fake, &run, abandon(EndStatus::Failed, Some("사유"))).await;
    assert_eq!(summary, "사유\n\n변경을 되돌리지 못했습니다: 보관본을 쓰지 못했습니다.");
    let log = fake.log();
    assert!(!log.iter().any(|line| line.starts_with("note:")), "되돌리지 못했으면 알림을 쌓지 않는다: {log:?}");
    assert_eq!(fake.events()[0]["summary"], summary.as_str(), "끝 알림은 되돌리지 못했다고 말한다");
    assert!(!fake.host.state.busy() && fake.host.runs.current().is_none());
}

#[tokio::test]
async fn 내_폴더_세션은_되돌리지_못하면_점유를_풀기_전에_남은_변경을_기억하고_작업_복사본_세션은_아니다() {
    for local in [true, false] {
        let fake = FakeClose::new();
        fake.local.store(local, Ordering::SeqCst);
        fake.set_revert(RevertBehavior::Err("보관본을 쓰지 못했습니다".to_owned()));
        let run = fake.open("요청").await;
        close(&fake, &run, abandon(EndStatus::Failed, Some("사유"))).await;
        let log = fake.log();
        let keep_at = log.iter().position(|line| line == "keep");
        let mirror_at = log.iter().position(|line| line == "mirror:busy=false,slot_empty=true");
        // 가짜는 내 폴더 여부와 상관없이 부름을 적는다(진짜 효과가 작업 복사본 세션에서 아무것도 하지 않는다). 부르는 자리와 순서만 본다
        assert!(keep_at.is_some() && keep_at < mirror_at, "local={local}: {log:?}");
    }
    // 되돌렸으면 기억하지 않는다
    let fake = FakeClose::new();
    fake.local.store(true, Ordering::SeqCst);
    let run = fake.open("요청").await;
    close(&fake, &run, abandon(EndStatus::Failed, Some("사유"))).await;
    assert!(!fake.log().contains(&"keep".to_owned()), "{:?}", fake.log());
}

#[tokio::test]
async fn 내_폴더_세션의_플랫폼_쪽_문제는_알리지_않고_되돌린다() {
    let fake = FakeClose::new();
    fake.local.store(true, Ordering::SeqCst);
    fake.set_revert(RevertBehavior::Ok(ClosedRevert { files: files(&["app/hello.txt"]), kept_docs: vec![] }));
    let run = fake.open("요청").await;
    let summary = close(&fake, &run, Abandon { status: EndStatus::Failed, reason: Some("검증 못함"), platform_failure: Some("도커가 응답하지 않습니다"), outcome_known: false }).await;
    let log = fake.log();
    assert_eq!(log[0], "revert:host_only=false,cancelled=false,read_only=false", "{log:?}");
    assert!(!log.iter().any(|line| line.starts_with("notice:")), "{log:?}");
    assert_eq!(summary, "검증 못함\n\n바뀐 파일 1개를 되돌렸습니다(대화 탭에서 되살릴 수 있습니다).");
    assert_eq!(fake.events().iter().find(|event| event["type"] == "run_finished").unwrap()["platformFailure"], "도커가 응답하지 않습니다");
}

#[tokio::test]
async fn 취소한_실행은_되돌린_결과를_취소_글로_말한다() {
    let fake = FakeClose::new();
    fake.set_revert(RevertBehavior::Ok(ClosedRevert { files: files(&["x"]), kept_docs: vec![] }));
    let run = fake.open("요청").await;
    let summary = close(&fake, &run, abandon(EndStatus::Cancelled, None)).await;
    assert_eq!(summary, "요청을 취소하고 바뀐 파일 1개를 되돌렸습니다");
    assert!(fake.log()[0].contains("cancelled=true"), "{:?}", fake.log());
    // 되돌린 것이 없으면 알림을 쌓지 않는다
    let again = FakeClose::new();
    let run = again.open("요청").await;
    close(&again, &run, abandon(EndStatus::Cancelled, None)).await;
    assert!(!again.log().iter().any(|line| line.starts_with("note:")));
}

#[tokio::test]
async fn 켜지_않은_세션과_켜는_중인_세션은_판정대로_닫는다() {
    // 켜지 않았다: 컨테이너 없이 작업 복사본만 되돌린다
    let fake = FakeClose::new();
    fake.booted.store(false, Ordering::SeqCst);
    fake.ready.store(false, Ordering::SeqCst);
    let run = fake.open("요청").await;
    close(&fake, &run, abandon(EndStatus::Failed, Some("사유"))).await;
    assert_eq!(fake.log()[0], "revert:host_only=true,cancelled=false,read_only=false");
    // 켜는 중이거나 켜지 못했다: 되돌리지 못한 채 닫는다
    let fake = FakeClose::new();
    fake.booted.store(true, Ordering::SeqCst);
    fake.ready.store(false, Ordering::SeqCst);
    let run = fake.open("요청").await;
    let summary = close(&fake, &run, abandon(EndStatus::Failed, Some("사유"))).await;
    assert!(!fake.log().iter().any(|line| line.starts_with("revert:")), "{:?}", fake.log());
    assert_eq!(summary, "사유\n\n샌드박스가 켜지는 중이거나 켜지지 못해 변경을 되돌리지 못했습니다. 바뀐 파일은 작업 복사본에 그대로 남아 있습니다.");
}

#[tokio::test]
async fn 읽기만_요청의_위반은_문서도_되돌리게_하고_앞선_변경이_있으면_아니다() {
    let fake = FakeClose::new();
    let run = fake.open("요청").await;
    run.terminal().read_only = true;
    close(&fake, &run, abandon(EndStatus::Failed, Some("사유"))).await;
    assert!(fake.log()[0].ends_with("read_only=true"), "{:?}", fake.log());
    let fake = FakeClose::new();
    let run = fake.open("요청").await;
    {
        let mut state = run.terminal();
        state.read_only = true;
        state.read_only_after_work = true;
    }
    close(&fake, &run, abandon(EndStatus::Failed, Some("사유"))).await;
    assert!(fake.log()[0].ends_with("read_only=false"), "{:?}", fake.log());
}

// ───────────────────────── 플랫폼 쪽 문제 ─────────────────────────

#[tokio::test]
async fn 플랫폼_쪽_문제는_되돌리지_않고_알림을_낸_뒤_저장한다() {
    let fake = FakeClose::new();
    let run = fake.open("요청").await;
    let summary = close(&fake, &run, Abandon { status: EndStatus::Failed, reason: Some("검증 못함"), platform_failure: Some("도커가 응답하지 않습니다"), outcome_known: false }).await;
    let log = fake.log();
    assert!(!log.iter().any(|line| line.starts_with("revert:")), "{log:?}");
    assert_eq!(log[0], "notice:jangseung 쪽(샌드박스·도커) 문제로 검증하지 못했습니다. 바꾼 코드의 문제가 아니라서 변경을 되돌리지 않고 작업 복사본에 그대로 뒀습니다(체크포인트는 남기지 않았습니다). 문제를 해결한 뒤 다음 요청을 보내면 그때 이 변경을 다시 검증합니다: 도커가 응답하지 않습니다");
    assert_eq!(log[1], "persist", "알림도 저장을 예약한다(Node의 emit)");
    assert_eq!(summary, "검증 못함\n\n변경은 되돌리지 않았습니다.");
    let finished = &fake.events()[0];
    assert_eq!(finished["platformFailure"], "도커가 응답하지 않습니다");
    assert!(log.contains(&"observe:gate=false,status=failed,platform=Some(\"도커가 응답하지 않습니다\"),model=Some(\"claude-sonnet\")".to_owned()), "{log:?}");
}

// ───────────────────────── 끝 알림 ─────────────────────────

#[tokio::test]
async fn 관측은_게이트까지_간_실행의_사실을_그대로_넘긴다() {
    let fake = FakeClose::new();
    let run = fake.open("요청").await;
    run.terminal().gate_reached = true;
    close(&fake, &run, abandon(EndStatus::Failed, Some("사유"))).await;
    assert!(fake.log().iter().any(|line| line.starts_with("observe:gate=true,status=failed,")), "{:?}", fake.log());
    let fake = FakeClose::new();
    *guard(&fake.model) = None;
    let run = fake.open("요청").await;
    run.terminal().gate_reached = true;
    settle_terminal_run(&*fake, &run, &Settled { status: FinishedStatus::Done, summary: "통과", incomplete: None, unguarded_writes: false }).await;
    assert!(fake.log().iter().any(|line| line == "observe:gate=true,status=done,platform=None,model=None"), "{:?}", fake.log());
}

#[tokio::test]
async fn 통과로_닫으면_되돌리지_않고_끝_알림에_턴_상한과_쓰기_사실을_싣는다() {
    let fake = FakeClose::new();
    let run = fake.open("요청").await;
    settle_terminal_run(&*fake, &run, &Settled { status: FinishedStatus::Done, summary: "다 했습니다", incomplete: Some("max_turns"), unguarded_writes: true }).await;
    let log = fake.log();
    assert_eq!(log[0], "mirror:busy=false,slot_empty=true", "{log:?}");
    assert!(!log.iter().any(|line| line.starts_with("revert:") || line.starts_with("notice:")), "{log:?}");
    let finished = &fake.events()[0];
    assert_eq!(finished["status"], "done");
    assert_eq!(finished["summary"], "다 했습니다");
    assert_eq!(finished["incomplete"], "max_turns");
    assert_eq!(finished["unguardedWrites"], true);
    assert_eq!(log.last().unwrap(), "persist");
}

#[tokio::test]
async fn 닫힌_실행을_실행이_열린_시각부터_닫은_시각까지로_적는다() {
    let fake = FakeClose::new();
    let run = fake.open("요청").await;
    settle_terminal_run(&*fake, &run, &Settled { status: FinishedStatus::Done, summary: "통과", incomplete: None, unguarded_writes: false }).await;
    assert!(fake.log().contains(&"closed_run:run1:5000:5000".to_owned()), "{:?}", fake.log());
}

#[tokio::test]
async fn 한도_설정을_읽지_못하면_요약을_바꾸지_않고_끝까지_닫는다() {
    let fake = FakeClose::new();
    *guard(&fake.limit) = Err("한도 값을 읽지 못했습니다".to_owned());
    let run = fake.open("요청").await;
    let summary = close(&fake, &run, abandon(EndStatus::Failed, Some("사유"))).await;
    assert_eq!(summary, "사유", "글을 지어내지 않는다");
    assert_eq!(fake.events().len(), 1, "그래도 끝 알림은 나간다");
    assert!(!fake.host.state.busy());
}

// ───────────────────────── 끊기면 ─────────────────────────

#[tokio::test]
async fn 닫기_future가_버려져도_점유와_열린_실행_자리가_풀리고_다음_실행을_열_수_있다() {
    let fake = FakeClose::new();
    fake.set_revert(RevertBehavior::Hang);
    let run = fake.open("요청").await;
    assert!(fake.host.state.busy());
    // 되돌리기 단계에서 멈춘 채 버려진다
    let timed = tokio::time::timeout(Duration::from_millis(200), abandon_terminal_run(&*fake, &run, &abandon(EndStatus::Failed, Some("사유")))).await;
    assert!(timed.is_err(), "되돌리기가 끝나지 않으니 시간이 지나야 한다");
    assert!(fake.log().iter().any(|line| line.starts_with("revert:")));
    assert!(!fake.host.state.busy(), "점유가 풀려야 한다");
    assert!(fake.host.runs.current().is_none(), "열린 실행 자리가 비어야 한다");
    assert!(!fake.log().iter().any(|line| line.starts_with("closed_run:") || line == "emit:run_finished" || line == "persist"), "끝 알림은 나가지 않는다: {:?}", fake.log());
    // 다음 요청이 막히지 않는다
    let next = tokio::time::timeout(TIMEOUT, begin_terminal_run(&*fake.host, &Passing, "다음", BeginOptions { from_prompt: true, read_only: Some(false) })).await.unwrap().unwrap();
    assert!(matches!(next, Begun::Opened(_)), "{next:?}");
    // 이미 닫기를 시작한 실행은 다시 닫히지 않는다
    assert_eq!(close(&fake, &run, abandon(EndStatus::Failed, Some("다시"))).await, "");
}

#[tokio::test]
async fn 닫기_중_패닉해도_점유와_열린_실행_자리가_풀린다() {
    let fake = FakeClose::new();
    fake.set_revert(RevertBehavior::Panic);
    let run = fake.open("요청").await;
    let worker = fake.clone();
    let for_task = run.clone();
    let joined = tokio::spawn(async move { abandon_terminal_run(&*worker, &for_task, &abandon(EndStatus::Failed, Some("사유"))).await }).await;
    assert!(joined.is_err_and(|error| error.is_panic()), "패닉은 삼키지 않고 부른 쪽으로 올라간다");
    assert!(!fake.host.state.busy());
    assert!(fake.host.runs.current().is_none());
}
