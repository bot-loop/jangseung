//! 터미널 텔레메트리 처리기(`engine/terminal_telemetry.rs`, `TerminalHooks::telemetry`, H7a, ADR-290, #1629)를 본다. 열기(`terminal_route`의 501)는 그대로라 어디에도 잇지 않았고, 시험이 처리기를 직접 부른다.
//!
//! 층 셋
//! - 순수 조각: 턴 상한 전이를 옛 판정이 낸 값(`session-terminal-telemetry-vectors.json`, 252칸)과 견준다. 합계 더하기(`plus_snapshot_tokens`).
//! - 가짜 호스트·가짜 효과(`terminal_telemetry`): 요청 하나의 귀속(셈·붙임·턴), 같은 번호 중복, 읽지 못한 레코드, 끊김 표시, 한도(턴 상한·세션·사람·읽지 못함), 사람 몫 쓰기 실패와 다시 쓰기,
//!   같은 세션의 두 묶음이 동시에 올 때. 수명 코어(`SessionState`)·사람 한도 판정(`limits::judge`)은 진짜다.
//! - 진짜 세션(가짜 docker, `EngineApp::terminal_handlers(id)`): 기준 사진(`terminal-max-turns-fail`)의 `run_usage`·`tokens` 이벤트·실행 지표와 견준다.
//!   같은 세션에서 쓰기 직전 판정이 끊김으로 막다가 텔레메트리가 오면 다시 허용하는 것, 소식이 없으면 계속 막는 것, 앞 실행의 늦은 사용량이 새 실행의 끊김 판정을 끄지 않는 것.
//! 모든 폴더는 임시 폴더다. docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다. 기다리는 곳에는 모두 상한이 있고 순서는 sleep이 아니라 신호로 강제한다(아무 일도 일어나지 않아야 하는 자리 하나만 짧게 기다린다).
#![allow(dead_code)]
mod common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_gateway::{dispatch, GatewayHandlers, HOOK_ROUTES};
use jangseung_server::engine::terminal_prompt::{PromptHost, UsageSource, UsageWindow};
use jangseung_server::engine::terminal_run::{begin_terminal_run, open_terminal_run, release_ticket, ActiveRun, BeginOptions, Begun, EligibilityFacts, RunEffects, RunHost, RunSlot};
use jangseung_server::engine::terminal_telemetry::{plus_snapshot_tokens, terminal_telemetry, TelemetryEffects, TelemetryHost, TelemetryMemory, Tokens, SEEN_USAGE_LIMIT};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use jangseung_session::status::{SessionState, SessionStatus};
use jangseung_session::terminal::limit::{decide_limit, LimitFacts, LimitReason};
use jangseung_session::terminal_text::{TERMINAL_USAGE_SILENT_DENY, TERMINAL_UNDECIDED_TOOL_DENY};
use common::{raw_request, RawResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Notify};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const TIMEOUT: Duration = Duration::from_secs(30);
const FAIL_PHOTO: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/terminal-max-turns-fail.json");
const VECTORS: &str = include_str!("../../../apps/studio/lib/server/session-terminal-telemetry-vectors.json");
const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");

fn guard<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn js(value: &Value) -> JsValue {
    js_json::parse(&value.to_string()).unwrap()
}

// ═════════════════════════ 순수 조각 ═════════════════════════

/// 옛 TS 판정이 낸 값(`legacyTurnLimit`)을 JSON에서 꺼낸 인자 하나. `{"$":"u"}`는 없음(undefined), `{"$":"nan"}`은 NaN이다
fn vector_arg(value: &Value) -> Option<Value> {
    if value.get("$").is_some_and(|marker| marker == "u") {
        return None;
    }
    Some(value.clone())
}

#[test]
fn 턴_상한_전이는_옛_판정이_낸_252칸과_모두_같다() {
    let table: Value = serde_json::from_str(VECTORS).unwrap();
    let table = table.as_object().unwrap();
    let mut cells = 0;
    for (key, expected) in table {
        let Some(rest) = key.strip_prefix("session-terminal-telemetry-legacy:legacyTurnLimit(") else { continue };
        let args: Vec<Value> = serde_json::from_str(rest.strip_suffix(')').unwrap()).unwrap();
        let reason = match vector_arg(&args[0]) {
            None => LimitReason::None,
            Some(Value::String(text)) => LimitReason::parse(&text),
            other => panic!("모르는 사유 {other:?}"),
        };
        let max_turns = match &args[1] {
            value if value.get("$").is_some_and(|marker| marker == "nan") => Some(f64::NAN),
            value => vector_arg(value).map(|number| number.as_f64().unwrap()),
        };
        let model_calls = u32::try_from(args[2].as_u64().unwrap()).unwrap();
        let aborted = args[3].as_bool().unwrap();
        let step = decide_limit(&LimitFacts { reason, max_turns, model_calls, aborted });
        let want = &expected["v"];
        let want_reason = match &want["reason"] {
            Value::String(text) => text.as_str(),
            _ => "none",
        };
        assert_eq!(step.reason.as_str(), want_reason, "{key}");
        assert_eq!(step.check_budget, want["checkBudget"].as_bool().unwrap(), "{key}");
        cells += 1;
    }
    assert_eq!(cells, 3 * 7 * 6 * 2, "옛 판정의 칸 수가 달라졌다");
}

#[test]
fn 세션_합계_더하기는_없는_칸을_0으로_읽고_수가_아닌_칸은_nan으로_읽는다() {
    let usage = Tokens { input_tokens: 1.0, output_tokens: 2.0, cache_read_tokens: 3.0, cache_write_tokens: 4.0 };
    let from_nothing = plus_snapshot_tokens(None, &usage);
    assert_eq!(js_json::stringify(&from_nothing), r#"{"inputTokens":1,"outputTokens":2,"cacheReadTokens":3,"cacheWriteTokens":4}"#);
    let base = js(&json!({"inputTokens": 10, "outputTokens": null, "cacheReadTokens": "x"}));
    let next = plus_snapshot_tokens(Some(&base), &usage);
    assert_eq!(next.prop("inputTokens"), Some(&JsValue::Num(11.0)));
    assert_eq!(next.prop("outputTokens"), Some(&JsValue::Num(2.0)));
    assert!(matches!(next.prop("cacheReadTokens"), Some(JsValue::Num(number)) if number.is_nan()), "수가 아닌 칸은 NaN(한도가 넘은 것으로 본다)");
    assert_eq!(next.prop("cacheWriteTokens"), Some(&JsValue::Num(4.0)));
}

// ═════════════════════════ 가짜 호스트·가짜 효과 ═════════════════════════

const NOW: u64 = 1_800_000_000_000;

struct FakeHost {
    state: SessionState,
    runs: RunSlot,
    memory: TelemetryMemory,
    env: Mutex<HashMap<String, String>>,
    next_id: AtomicU64,
    events: Mutex<Vec<Value>>,
    token_limit: Mutex<Result<Option<f64>, String>>,
    tokens: Mutex<Option<JsValue>>,
    owner: Mutex<Option<String>>,
    max_turns: Mutex<Option<f64>>,
    silent: AtomicBool,
    cancelling: AtomicBool,
    add_fails: AtomicBool,
    now: AtomicU64,
}

impl FakeHost {
    fn new() -> Arc<Self> {
        Arc::new(FakeHost {
            state: SessionState::new(SessionStatus::Idle).unwrap(),
            runs: RunSlot::default(),
            memory: TelemetryMemory::default(),
            env: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            events: Mutex::new(Vec::new()),
            token_limit: Mutex::new(Ok(None)),
            tokens: Mutex::new(None),
            owner: Mutex::new(Some("kim".to_owned())),
            max_turns: Mutex::new(None),
            silent: AtomicBool::new(false),
            cancelling: AtomicBool::new(false),
            add_fails: AtomicBool::new(false),
            now: AtomicU64::new(NOW),
        })
    }
    fn events(&self) -> Vec<Value> {
        guard(&self.events).clone()
    }
    fn types(&self) -> Vec<String> {
        self.events().iter().map(|event| event["type"].as_str().unwrap_or("").to_owned()).collect()
    }
    fn total(&self) -> f64 {
        jangseung_server::engine::terminal_prompt::total_tokens(guard(&self.tokens).as_ref())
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
        self.now.load(Ordering::SeqCst)
    }
    fn iso_now(&self) -> String {
        "2026-12-03T00:00:00.000Z".to_owned()
    }
    fn owner(&self) -> Option<String> {
        guard(&self.owner).clone()
    }
    fn tokens(&self) -> Option<JsValue> {
        guard(&self.tokens).clone()
    }
    fn run_backend(&self) -> String {
        "claude-code".to_owned()
    }
    fn allow_check_changes_next(&self) -> bool {
        false
    }
    fn clear_allow_check_changes_next(&self) {}
    fn emit(&self, event: &JsValue) {
        guard(&self.events).push(serde_json::from_str(&js_json::stringify(event)).unwrap());
    }
    fn mirror_busy(&self) {}
    fn start_stall_watch(&self, _stall_ms: u64) {}
    fn watch_cancel(&self, _run: &Arc<ActiveRun>) {}
}

impl PromptHost for FakeHost {
    fn set_label(&self, _label: &str) {}
    fn take_notes(&self) -> Vec<String> {
        Vec::new()
    }
    fn session_token_limit(&self) -> Result<Option<f64>, String> {
        guard(&self.token_limit).clone()
    }
}

impl TelemetryHost for FakeHost {
    fn memory(&self) -> &TelemetryMemory {
        &self.memory
    }
    fn max_turns(&self) -> Option<f64> {
        *guard(&self.max_turns)
    }
    fn clear_usage_silent(&self) {
        self.silent.store(false, Ordering::SeqCst);
    }
    fn add_session_tokens(&self, usage: &Tokens) -> Result<JsValue, String> {
        if self.add_fails.load(Ordering::SeqCst) {
            return Err("세션 합계를 더하지 못했습니다(시험)".to_owned());
        }
        let mut tokens = guard(&self.tokens);
        let next = plus_snapshot_tokens(tokens.as_ref(), usage);
        *tokens = Some(next.clone());
        Ok(next)
    }
    fn mark_cancelling_budget(&self) {
        self.cancelling.store(true, Ordering::SeqCst);
    }
}

/// 사람 몫 파일(합계 하나)과 그것을 읽는 쪽. 같은 값을 본다
struct FakeFile {
    total: Arc<Mutex<f64>>,
    read_fails: AtomicBool,
}

impl UsageSource for FakeFile {
    fn user_tokens(&self, _user: &str, _period: &str) -> Result<f64, String> {
        if self.read_fails.load(Ordering::SeqCst) {
            return Err("사용량 파일을 읽지 못했습니다(시험)".to_owned());
        }
        Ok(*guard(&self.total))
    }
}

struct FakeEffects {
    file: Arc<Mutex<f64>>,
    interrupts: AtomicU64,
    writes: Mutex<Vec<(String, f64)>>,
    write_fails: AtomicBool,
    /// 첫 쓰기에서 멈춘다(두 묶음이 겹치는 자리를 만든다)
    hold_first_write: AtomicBool,
    write_entered: Notify,
    write_release: Notify,
}

impl TelemetryEffects for FakeEffects {
    fn interrupt(&self) {
        self.interrupts.fetch_add(1, Ordering::SeqCst);
    }
    fn add_user_usage<'a>(&'a self, user: &'a str, _window: UsageWindow, usage: &'a Tokens) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            if self.hold_first_write.swap(false, Ordering::SeqCst) {
                self.write_entered.notify_one();
                self.write_release.notified().await;
            }
            if self.write_fails.load(Ordering::SeqCst) {
                return Err("사람별 사용량 쓰기에 실패했습니다(시험)".to_owned());
            }
            *guard(&self.file) += usage.total();
            guard(&self.writes).push((user.to_owned(), usage.total()));
            Ok(())
        })
    }
}

/// 실행을 여는 데 쓰는 효과(기다리는 것은 모두 통과)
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

struct Rig {
    host: Arc<FakeHost>,
    effects: Arc<FakeEffects>,
    file: Arc<FakeFile>,
}

fn rig() -> Rig {
    let host = FakeHost::new();
    let total = Arc::new(Mutex::new(0.0));
    let effects = Arc::new(FakeEffects {
        file: total.clone(),
        interrupts: AtomicU64::new(0),
        writes: Mutex::new(Vec::new()),
        write_fails: AtomicBool::new(false),
        hold_first_write: AtomicBool::new(false),
        write_entered: Notify::new(),
        write_release: Notify::new(),
    });
    Rig { host, effects, file: Arc::new(FakeFile { total, read_fails: AtomicBool::new(false) }) }
}

/// 모델 요청 레코드 하나. `at`이 있으면 CLI가 준 시각(ms)이다. 토큰은 input·output 둘만 쓴다
fn record(id: Option<&str>, input: u64, output: u64, at: Option<u64>) -> Value {
    let mut attributes = vec![
        json!({"key": "event.name", "value": {"stringValue": "api_request"}}),
        json!({"key": "model", "value": {"stringValue": "claude-sonnet-4-5"}}),
        json!({"key": "input_tokens", "value": {"intValue": input.to_string()}}),
        json!({"key": "output_tokens", "value": {"intValue": output.to_string()}}),
        json!({"key": "cost_usd", "value": {"doubleValue": 0.001}}),
    ];
    if let Some(id) = id {
        attributes.push(json!({"key": "request_id", "value": {"stringValue": id}}));
    }
    attributes.push(json!({"key": "cache_read_tokens", "value": {"intValue": "0"}}));
    attributes.push(json!({"key": "cache_creation_tokens", "value": {"intValue": "0"}}));
    let mut record = json!({"attributes": attributes});
    if let Some(at) = at {
        record["timeUnixNano"] = json!((at * 1_000_000).to_string());
    }
    record
}

fn body(records: Vec<Value>) -> Value {
    json!({"resourceLogs": [{"scopeLogs": [{"logRecords": records}]}]})
}

impl Rig {
    async fn send(&self, body: Value) -> Result<(), String> {
        let (host, effects, usage): (Arc<dyn TelemetryHost>, Arc<dyn TelemetryEffects>, Arc<dyn UsageSource>) = (self.host.clone(), self.effects.clone(), self.file.clone());
        tokio::time::timeout(TIMEOUT, terminal_telemetry(host, effects, usage, js(&body))).await.expect("텔레메트리 처리가 제때 끝나지 않았습니다")
    }

    async fn one(&self, id: Option<&str>, input: u64, output: u64) -> Result<(), String> {
        self.send(body(vec![record(id, input, output, None)])).await
    }

    async fn open(&self) -> Arc<ActiveRun> {
        let begun = begin_terminal_run(&*self.host, &Passing, "요청", BeginOptions { from_prompt: true, read_only: None }).await.unwrap();
        let Begun::Opened(run) = begun else { panic!("열려야 한다") };
        run
    }

    fn set_env(&self, name: &str, value: &str) {
        guard(&self.host.env).insert(name.to_owned(), value.to_owned());
    }

    fn limit_user(&self, limit: u64) {
        self.set_env("JANGSEUNG_USER_TOKEN_LIMIT", &limit.to_string());
    }
}

#[tokio::test]
async fn 요청_하나는_세션_합계와_열린_실행의_합계_턴_소식_표시에_붙고_이벤트_둘을_낸다() {
    let rig = rig();
    let run = rig.open().await;
    rig.host.silent.store(true, Ordering::SeqCst);
    rig.one(Some("r1"), 100, 10).await.unwrap();
    assert_eq!(rig.host.total(), 110.0);
    let state = run.terminal();
    assert_eq!(state.model_calls, 1);
    assert_eq!(state.terminal_usage.model_calls, 1);
    assert_eq!(state.terminal_usage.usage.total(), 110.0);
    assert_eq!(state.terminal_usage.usage_by_model["claude-sonnet-4-5"].total(), 110.0);
    assert!(state.telemetry_seen && !state.usage_incomplete);
    drop(state);
    assert!(!rig.host.silent.load(Ordering::SeqCst), "요청이 오면 세션의 끊김 표시를 푼다");
    // `run_started` 다음에 `run_usage`, `tokens` 순서다. 모양은 Node의 기준 사진과 같다(진짜 세션 시험이 사진과 견준다)
    assert_eq!(rig.host.types(), ["run_started", "run_usage", "tokens"]);
    let events = rig.host.events();
    assert_eq!(events[1]["runId"], run.id);
    assert_eq!(events[1]["costUsd"], 0.001);
    assert_eq!(events[2]["runId"], run.id);
    assert_eq!(events[2]["sessionTokens"], json!({"inputTokens": 100, "outputTokens": 10, "cacheReadTokens": 0, "cacheWriteTokens": 0}));
}

#[tokio::test]
async fn 같은_요청_번호를_다시_받으면_더하지_않고_번호가_없으면_그대로_센다() {
    let rig = rig();
    let run = rig.open().await;
    rig.one(Some("r1"), 100, 0).await.unwrap();
    rig.one(Some("r1"), 100, 0).await.unwrap();
    assert_eq!(rig.host.total(), 100.0, "같은 번호는 한 번만 센다");
    assert_eq!(run.terminal().model_calls, 1);
    assert_eq!(rig.host.types().iter().filter(|kind| *kind == "tokens").count(), 1, "다시 받은 것은 합계 알림도 없다");
    // 번호가 없으면 중복을 가릴 수 없어 그대로 센다
    rig.one(None, 5, 0).await.unwrap();
    rig.one(None, 5, 0).await.unwrap();
    assert_eq!(rig.host.total(), 110.0);
    assert_eq!(run.terminal().model_calls, 3);
}

#[tokio::test]
async fn 실행_밖으로_버린_요청은_기억하지_않아_나중에_맞는_창에서_와도_붙고_이미_센_합계는_다시_더하지_않는다() {
    let rig = rig();
    // 열린 실행이 없을 때 온 요청: 세션 합계에는 더하고 실행에는 붙지 않는다
    rig.one(Some("early"), 40, 0).await.unwrap();
    assert_eq!(rig.host.total(), 40.0);
    assert_eq!(rig.host.types(), ["tokens"]);
    assert_eq!(rig.host.events()[0]["runId"], "");
    assert_eq!(rig.host.memory.seen_len(), 0, "실행 밖으로 버린 번호는 기억하지 않는다");
    let run = rig.open().await;
    // 같은 번호가 실행이 열린 뒤 맞는 창에서 다시 오면 실행에 붙는다(합계는 이미 세어 다시 더하지 않는다)
    rig.one(Some("early"), 40, 0).await.unwrap();
    assert_eq!(rig.host.total(), 40.0);
    assert_eq!(run.terminal().model_calls, 1, "나중에 맞는 창에서 와도 중복으로 보고 놓치지 않는다");
    assert!(run.terminal().telemetry_seen);
    assert_eq!(rig.host.memory.seen_len(), 1);
    // 붙인 번호를 또 받으면 다시 붙이지 않는다
    rig.one(Some("early"), 40, 0).await.unwrap();
    assert_eq!(run.terminal().model_calls, 1);
}

#[tokio::test]
async fn 읽지_못한_레코드가_있으면_열린_실행이_사용량_확인_불가가_되고_끊김_표시는_요청이_있을_때만_푼다() {
    let rig = rig();
    let run = rig.open().await;
    rig.host.silent.store(true, Ordering::SeqCst);
    // 모델 요청이 하나도 없는 본문(읽지 못한 자리만 있다)
    rig.send(json!({"resourceLogs": [{"scopeLogs": [{"logRecords": [7]}]}]})).await.unwrap();
    assert!(run.terminal().usage_incomplete, "읽지 못한 레코드는 0으로 접지 않고 확인 불가로 센다");
    assert!(!run.terminal().telemetry_seen);
    assert!(rig.host.silent.load(Ordering::SeqCst), "요청이 없는 묶음은 끊김 표시를 풀지 않는다");
    assert_eq!(rig.host.total(), 0.0);
    // 읽지 못한 본문(객체가 아니다)도 같다
    rig.send(json!([1, 2])).await.unwrap();
    assert!(rig.host.silent.load(Ordering::SeqCst));
}

#[tokio::test]
async fn 토큰을_일부_못_읽은_호출은_읽은_것만_더하고_실행을_확인_불가로_표시하지만_중복은_표시하지_않는다() {
    let rig = rig();
    let run = rig.open().await;
    let partial = json!({"attributes": [
        {"key": "event.name", "value": {"stringValue": "api_request"}},
        {"key": "model", "value": {"stringValue": "m"}},
        {"key": "input_tokens", "value": {"intValue": "50"}},
        {"key": "output_tokens", "value": {"stringValue": "많이"}},
        {"key": "request_id", "value": {"stringValue": "p1"}},
    ]});
    rig.send(body(vec![partial.clone()])).await.unwrap();
    assert_eq!(rig.host.total(), 50.0, "읽은 것만 더한다(내려잡은 값)");
    assert!(run.terminal().usage_incomplete);
    // 이미 센 번호를 다시 받으면(셈이 없는 호출) 표시를 새로 세우지 않는다: 지운 뒤 다시 받아 본다
    run.terminal().usage_incomplete = false;
    rig.send(body(vec![partial])).await.unwrap();
    assert!(!run.terminal().usage_incomplete);
    assert_eq!(rig.host.total(), 50.0);
}

#[tokio::test]
async fn telemetry_seen은_요청이_실제로_붙은_열린_실행에만_서고_닫힌_실행에_붙은_늦은_사용량은_새_실행을_건드리지_않는다() {
    let rig = rig();
    // 앞 실행이 [NOW-40s, NOW-10s]에 닫혔다(닫는 쪽 H6가 적는 값)
    rig.host.memory.note_closed_run("run0", i64::try_from(NOW).unwrap() - 40_000, i64::try_from(NOW).unwrap() - 10_000);
    rig.host.silent.store(true, Ordering::SeqCst);
    let run = rig.open().await;
    let late = i64::try_from(NOW).unwrap() - 12_000;
    rig.send(body(vec![record(Some("late"), 70, 0, Some(u64::try_from(late).unwrap()))])).await.unwrap();
    let events = rig.host.events();
    let usage = events.iter().find(|event| event["type"] == "run_usage").expect("앞 실행에 붙인 run_usage");
    assert_eq!(usage["runId"], "run0");
    assert_eq!(rig.host.total(), 70.0);
    assert!(!run.terminal().telemetry_seen, "앞 실행의 늦은 사용량이 새 실행의 끊김 판정을 꺼서는 안 된다");
    assert_eq!(run.terminal().model_calls, 0, "닫힌 실행의 몫은 열린 실행의 턴에 세지 않는다");
    assert!(!rig.host.silent.load(Ordering::SeqCst), "소식이 흐르는 세션이라 세션 표시는 푼다");
    // 새 실행에 붙은 요청이 와야 그 실행의 소식이 선다
    rig.one(Some("now"), 1, 0).await.unwrap();
    assert!(run.terminal().telemetry_seen);
}

#[tokio::test]
async fn 열린_실행에_앞선_창과_너무_이른_요청은_도구가_연_실행만_앞선_5초까지_받는다() {
    let rig = rig();
    let run = rig.open().await;
    assert!(!run.terminal().opened_by_tool);
    let started = i64::try_from(NOW).unwrap();
    // 요청 훅이 연 실행은 열린 시각보다 앞선 요청을 받지 않는다
    rig.send(body(vec![record(Some("before"), 10, 0, Some(u64::try_from(started - 2_000).unwrap()))])).await.unwrap();
    assert_eq!(run.terminal().model_calls, 0);
    assert_eq!(rig.host.total(), 10.0, "붙이지 않아도 세션 합계에는 더한다");
    // 도구가 연 실행은 앞선 5초까지 받는다
    run.terminal().opened_by_tool = true;
    rig.send(body(vec![record(Some("slack"), 10, 0, Some(u64::try_from(started - 2_000).unwrap())), record(Some("too-early"), 10, 0, Some(u64::try_from(started - 9_000).unwrap()))])).await.unwrap();
    assert_eq!(run.terminal().model_calls, 1);
    assert_eq!(rig.host.total(), 30.0);
}

#[tokio::test]
async fn 턴_상한에_닿으면_쓰기를_막는_사유만_서고_실행은_열린_채_두며_멈추라고_알리지_않는다() {
    let rig = rig();
    *guard(&rig.host.max_turns) = Some(2.0);
    let run = rig.open().await;
    rig.one(Some("a"), 1, 0).await.unwrap();
    assert_eq!(run.terminal().limit_reason, None);
    rig.one(Some("b"), 1, 0).await.unwrap();
    assert_eq!(run.terminal().limit_reason, Some("max_turns"));
    assert!(open_terminal_run(&*rig.host).is_some(), "턴 상한은 실행을 닫지 않는다");
    assert!(!run.cancel.is_cancelled());
    assert_eq!(rig.effects.interrupts.load(Ordering::SeqCst), 0);
    // 풀리지 않는다
    *guard(&rig.host.max_turns) = None;
    rig.one(Some("c"), 1, 0).await.unwrap();
    assert_eq!(run.terminal().limit_reason, Some("max_turns"));
}

#[tokio::test]
async fn 세션_토큰_한도는_더한_뒤의_합계로_판정해_첫_호출에서도_넘으면_멈추고_한_번만_알린다() {
    let rig = rig();
    *guard(&rig.host.token_limit) = Ok(Some(100.0));
    let run = rig.open().await;
    // 한 호출이 한도를 한 번에 넘는다: 더하기 전 값(0)으로 보면 놓친다
    rig.one(Some("big"), 90, 20).await.unwrap();
    {
        let state = run.terminal();
        assert_eq!(state.limit_reason, Some("budget"));
        assert_eq!(state.limit_kind, Some("session"));
        assert_eq!(state.stop_reason, Some("budget"));
        assert_eq!(state.abort_message.as_deref(), Some("세션 토큰 한도에 도달했습니다"));
    }
    assert!(run.cancel.is_cancelled(), "취소 신호가 선다");
    assert!(rig.host.cancelling.load(Ordering::SeqCst), "스냅샷의 cancelling이 budget이다");
    assert_eq!(rig.effects.interrupts.load(Ordering::SeqCst), 1, "CLI에 멈추라고 알린다");
    assert!(open_terminal_run(&*rig.host).is_none(), "점유 단계가 취소 중이라 더는 열린 실행이 아니다");
    assert!(rig.host.state.holds(run.ticket), "실행을 닫지는 않는다: 점유는 그대로다(닫는 쪽 H6의 몫)");
    assert!(rig.host.types().contains(&"run_cancelling".to_owned()));
    let cancelling = rig.host.events().into_iter().find(|event| event["type"] == "run_cancelling").unwrap();
    assert_eq!(cancelling["reason"], "budget");
    // 더 와도 다시 알리지 않는다
    rig.one(Some("more"), 50, 0).await.unwrap();
    assert_eq!(rig.effects.interrupts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn 사람_한도는_파일_합계에서_저장한_몫을_빼고_누적을_더해_세고_넘으면_user로_멈춘다() {
    let rig = rig();
    rig.limit_user(100);
    let run = rig.open().await;
    rig.one(Some("a"), 60, 0).await.unwrap();
    assert_eq!(*guard(&rig.file.total), 60.0, "사람 몫 파일에 더했다");
    assert_eq!(run.terminal().user_ledger.map(|ledger| (ledger.accum, ledger.saved)), Some((60.0, 60.0)));
    assert_eq!(run.terminal().limit_reason, None, "60은 한도 안이다(저장한 몫을 겹쳐 세지 않는다)");
    rig.one(Some("b"), 50, 0).await.unwrap();
    assert_eq!(run.terminal().limit_kind, Some("user"));
    assert_eq!(run.terminal().abort_message.as_deref(), Some("사람별 토큰 한도에 도달했습니다"));
    assert_eq!(rig.effects.interrupts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn 사람_몫을_쓰지_못한_양은_원장의_누적이_세어_한도를_덜_세지_않고_다음_묶음이_다시_쓴다() {
    let rig = rig();
    rig.limit_user(100);
    rig.effects.write_fails.store(true, Ordering::SeqCst);
    let run = rig.open().await;
    let result = rig.one(Some("a"), 60, 0).await;
    assert_eq!(result, Ok(()), "쓰기 실패는 훅의 실패가 아니다(실행은 계속한다)");
    assert_eq!(*guard(&rig.file.total), 0.0, "파일에는 없다");
    assert_eq!(run.terminal().user_ledger.map(|ledger| (ledger.accum, ledger.saved)), Some((60.0, 0.0)));
    assert_eq!(rig.host.memory.unsaved_total(), 60.0);
    assert_eq!(run.terminal().limit_reason, None);
    // 파일 합계는 여전히 0이지만 누적 60 + 50이 한도(100)를 넘는다: 못 쓴 양도 센다
    rig.one(Some("b"), 50, 0).await.unwrap();
    assert_eq!(run.terminal().limit_kind, Some("user"), "저장하지 못한 사용량이 있어도 한도를 센다");
    // 쓰기가 살아나면 다음 묶음이 못 쓴 몫(60+50)을 모두 다시 쓴다
    rig.effects.write_fails.store(false, Ordering::SeqCst);
    rig.one(Some("c"), 1, 0).await.unwrap();
    assert_eq!(rig.host.memory.unsaved_total(), 0.0);
    assert_eq!(*guard(&rig.file.total), 111.0, "못 쓴 몫과 이번 몫이 한 번씩만 쓰였다");
}

#[tokio::test]
async fn 이미_센_번호만_담긴_묶음도_앞서_쓰지_못한_사람_몫을_다시_쓴다() {
    let rig = rig();
    rig.limit_user(1_000_000);
    rig.effects.write_fails.store(true, Ordering::SeqCst);
    let _run = rig.open().await;
    rig.one(Some("a"), 60, 0).await.unwrap();
    assert_eq!(rig.host.memory.unsaved_total(), 60.0);
    rig.effects.write_fails.store(false, Ordering::SeqCst);
    // 같은 번호만 담긴 묶음: 새로 더할 것이 없어도 못 쓴 몫을 다시 쓴다(ADR-213, U1)
    rig.one(Some("a"), 60, 0).await.unwrap();
    assert_eq!(rig.host.memory.unsaved_total(), 0.0);
    assert_eq!(*guard(&rig.file.total), 60.0);
    assert_eq!(rig.host.total(), 60.0, "합계는 다시 더하지 않는다");
}

#[tokio::test]
async fn 사용량_파일을_읽지_못하거나_설정이_틀리면_한도를_판정하지_못해_멈춘다() {
    // 읽기 실패
    let rig_read = rig();
    rig_read.limit_user(1_000);
    rig_read.file.read_fails.store(true, Ordering::SeqCst);
    let run = rig_read.open().await;
    rig_read.one(Some("a"), 1, 0).await.unwrap();
    assert_eq!(run.terminal().limit_kind, Some("usage_unreadable"));
    assert_eq!(run.terminal().abort_message.as_deref(), Some("사람별 토큰 사용량 기록을 읽지 못했습니다"));
    assert_eq!(rig_read.effects.interrupts.load(Ordering::SeqCst), 1);
    // 설정 오류: 합계는 세고 훅은 실패로 답하되 실행은 멈춘다
    let rig_bad = rig();
    rig_bad.set_env("JANGSEUNG_USER_TOKEN_LIMIT", "열 개");
    let run = rig_bad.open().await;
    let result = rig_bad.one(Some("a"), 7, 0).await;
    assert!(result.is_err(), "{result:?}");
    assert_eq!(rig_bad.host.total(), 7.0, "설정이 틀려도 받은 사용량은 센다");
    assert_eq!(run.terminal().limit_kind, Some("usage_unreadable"));
    // 세션 한도 값이 읽히지 않는 꼴이어도 같다
    let rig_limit = rig();
    *guard(&rig_limit.host.token_limit) = Err("세션의 토큰 한도 값을 읽지 못했습니다".to_owned());
    let run = rig_limit.open().await;
    rig_limit.one(Some("a"), 1, 0).await.unwrap();
    assert_eq!(run.terminal().limit_kind, Some("usage_unreadable"));
}

#[tokio::test]
async fn 같은_번호는_기억_상한_안에서만_가리고_상한을_넘기면_오래된_것부터_잊는다() {
    let rig = rig();
    let run = rig.open().await;
    let records: Vec<Value> = (0..SEEN_USAGE_LIMIT + 100).map(|n| record(Some(&format!("id{n}")), 1, 0, None)).collect();
    rig.send(body(records)).await.unwrap();
    assert_eq!(rig.host.memory.counted_len(), SEEN_USAGE_LIMIT);
    assert_eq!(rig.host.memory.seen_len(), SEEN_USAGE_LIMIT);
    assert_eq!(rig.host.total(), (SEEN_USAGE_LIMIT + 100) as f64);
    assert_eq!(run.terminal().model_calls as usize, SEEN_USAGE_LIMIT + 100);
    // 최근 번호는 가린다
    rig.one(Some(&format!("id{}", SEEN_USAGE_LIMIT + 99)), 1, 0).await.unwrap();
    assert_eq!(rig.host.total(), (SEEN_USAGE_LIMIT + 100) as f64);
}

#[tokio::test]
async fn 같은_세션의_두_묶음은_한_줄로_돌아_더하기와_사람_몫과_판정이_서로_끼지_않는다() {
    let rig = rig();
    rig.limit_user(10_000);
    let run = rig.open().await;
    rig.effects.hold_first_write.store(true, Ordering::SeqCst);
    let (first, second) = (rig.host.clone(), rig.host.clone());
    let (effects, file) = (rig.effects.clone(), rig.file.clone());
    let spawn = |host: Arc<FakeHost>, effects: Arc<FakeEffects>, file: Arc<FakeFile>, body: Value| {
        tokio::spawn(async move {
            let (host, effects, usage): (Arc<dyn TelemetryHost>, Arc<dyn TelemetryEffects>, Arc<dyn UsageSource>) = (host, effects, file);
            terminal_telemetry(host, effects, usage, js(&body)).await
        })
    };
    let one = spawn(first, effects.clone(), file.clone(), body(vec![record(Some("a"), 10, 0, None)]));
    tokio::time::timeout(TIMEOUT, rig.effects.write_entered.notified()).await.expect("첫 묶음이 사람 몫 쓰기에 닿지 않았다");
    // 첫 묶음은 합계를 더하고 사람 몫을 쓰는 중이다. 둘째 묶음은 기다린다(앞의 일이 끝나기 전에는 아무것도 더하지 않는다)
    let two = spawn(second, effects, file, body(vec![record(Some("b"), 20, 0, None)]));
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(rig.host.total(), 10.0, "둘째 묶음이 첫 묶음의 일 사이에 끼어 더했다");
    rig.effects.write_release.notify_one();
    one.await.unwrap().unwrap();
    two.await.unwrap().unwrap();
    assert_eq!(rig.host.total(), 30.0);
    assert_eq!(*guard(&rig.file.total), 30.0);
    assert_eq!(run.terminal().user_ledger.map(|ledger| (ledger.accum, ledger.saved)), Some((30.0, 30.0)));
    assert_eq!(run.terminal().model_calls, 2);
}

#[tokio::test]
async fn 같은_번호가_두_묶음에_동시에_와도_한_번만_더하고_한도는_한_번만_멈춘다() {
    let rig = rig();
    *guard(&rig.host.token_limit) = Ok(Some(100.0));
    let run = rig.open().await;
    let same = body(vec![record(Some("dup"), 60, 0, None)]);
    let (a, b) = tokio::join!(rig.send(same.clone()), rig.send(same));
    a.unwrap();
    b.unwrap();
    assert_eq!(rig.host.total(), 60.0, "같은 번호는 동시에 와도 한 번이다");
    assert_eq!(run.terminal().model_calls, 1);
    // 서로 다른 두 요청이 동시에 한도를 넘긴다: 합계는 둘 다 더하고 멈춤은 한 번이다
    let (c, d) = tokio::join!(rig.one(Some("x"), 30, 0), rig.one(Some("y"), 30, 0));
    c.unwrap();
    d.unwrap();
    assert_eq!(rig.host.total(), 120.0);
    assert_eq!(rig.effects.interrupts.load(Ordering::SeqCst), 1);
    assert_eq!(run.terminal().limit_kind, Some("session"));
}

// ═════════════════════════ 진짜 세션 ═════════════════════════

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const INSPECT: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";
const INSPECT_PRIVILEGED: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0,\"Privileged\":true},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";

fn rows() -> String {
    "{\"Service\":\"app\",\"State\":\"running\"}\n{\"Service\":\"b-studio-edge\",\"State\":\"running\"}\n".to_owned()
}

fn success_answers() -> Vec<(String, String)> {
    let pairs: [(&str, String); 9] = [
        ("config.out", "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}".to_owned()),
        ("list.out", "c1\nc2\n".to_owned()),
        ("inspect.out", INSPECT.to_owned()),
        ("statslist.out", "c1\nc2\n".to_owned()),
        ("stats.out", "{\"Name\":\"c1\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"1kB / 2kB\"}\n{\"Name\":\"c2\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"2.5kB / 3kB\"}\n".to_owned()),
        ("state.app.out", "{\"Service\":\"app\",\"State\":\"running\"}\n".to_owned()),
        ("state.b-studio-edge.out", rows()),
        ("port.20000.out", "0.0.0.0:@HTTP@\n".to_owned()),
        ("exec.app.out", "20 500 sleep 100\n3 40 sh\n".to_owned()),
    ];
    pairs.into_iter().map(|(name, text)| (name.to_owned(), text)).collect()
}

fn with(mut answers: Vec<(String, String)>, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    for (name, text) in extra {
        answers.retain(|(existing, _)| existing != name);
        answers.push(((*name).to_owned(), (*text).to_owned()));
    }
    answers
}

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    bin: PathBuf,
    http_port: u16,
    /// 사람 토큰 한도(`JANGSEUNG_USER_TOKEN_LIMIT`). 기본은 넘을 수 없는 값이고, 한도를 보는 시험이 낮춘다
    user_limit: String,
}

impl World {
    async fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docker = bin.join("docker");
        common::write_executable(&docker, FAKE_DOCKER);
        for _ in 0..500 {
            match std::process::Command::new(&docker).arg("__probe__").env_clear().output() {
                Err(error) if error.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                Err(error) => panic!("가짜 docker를 실행하지 못했습니다: {error}"),
                Ok(_) => break,
            }
        }
        common::write_executable(&bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = listener.local_addr().unwrap().port();
        let status = Arc::new(AtomicU16::new(200));
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let status = status.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buffer = [0u8; 1024];
                    let _ = stream.read(&mut buffer).await;
                    let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").as_bytes()).await;
                });
            }
        });
        let world = World { _temp: temp, root, sessions, home, projects, bin, http_port, user_limit: "1000000000".to_owned() };
        let dir = world.projects.join("demo");
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        world.reset_docker();
        world
    }

    fn env(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_DIR".to_owned(), self.projects.to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECT_REGISTRY".to_owned(), self.root.join("registry.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODEL_DEFAULTS_FILE".to_owned(), self.root.join("model-defaults.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODE".to_owned(), "claude-code".to_owned()),
            ("JANGSEUNG_USAGE_DIR".to_owned(), self.root.join("usage").to_string_lossy().into_owned()),
            ("JANGSEUNG_USER_TOKEN_LIMIT".to_owned(), self.user_limit.clone()),
        ]
    }

    fn process_env(&self) -> Vec<(String, String)> {
        for place in [&self.home, &self.sessions, &self.projects, &self.root.join("tmp")] {
            assert!(place.starts_with(&self.root), "설정 위치가 시험의 임시 폴더 밖입니다: {}", place.display());
        }
        assert!(self.root.starts_with("/tmp") || self.root.starts_with("/private/tmp"), "시험의 임시 폴더가 /tmp 아래가 아닙니다: {}", self.root.display());
        vec![
            ("PATH".to_owned(), format!("{}:/usr/bin:/bin", self.bin.display())),
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_GIT_AUTHOR_NAME".to_owned(), "b-studio".to_owned()),
            ("JANGSEUNG_GIT_AUTHOR_EMAIL".to_owned(), "b-studio@example.invalid".to_owned()),
        ]
    }

    fn reset_docker(&self) {
        let _ = std::fs::remove_file(self.bin.join("calls.log"));
        let _ = std::fs::remove_file(self.bin.join("hang.pid"));
        for entry in std::fs::read_dir(&self.bin).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("n.") {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(self.bin.join("http.port"), self.http_port.to_string()).unwrap();
    }

    fn answers(&self, answers: &[(String, String)]) {
        let dir = self.bin.join("ans");
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, text) in answers {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    fn calls(&self) -> Vec<Vec<String>> {
        let text = std::fs::read_to_string(self.bin.join("calls.log")).unwrap_or_default();
        text.lines()
            .filter(|line| !line.is_empty())
            .map(|line| {
                let (args, _) = line.split_once('\x1d').unwrap_or((line, ""));
                let mut items: Vec<String> = args.split('\x1f').map(|item| item.replace('\x1e', "\n")).collect();
                items.pop();
                items
            })
            .collect()
    }

    fn count(&self, word: &str) -> usize {
        self.calls().iter().filter(|args| args.iter().any(|arg| arg == word)).count()
    }

    fn stored(&self, id: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))).unwrap()).unwrap()
    }

    fn work_dir(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}"))
    }
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

fn fast_options() -> BootOptions {
    BootOptions { dependency_poll_ms: 20, readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() }, ..BootOptions::default() }
}

async fn start(world: &World, boot_panic: bool) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env();
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let mut app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options());
    if boot_panic {
        app = app.with_boot_panic();
    }
    let app = Arc::new(app);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel::<()>();
    let router = engine_router(app.clone(), AuthGate::with_env(Env::from_pairs(pairs)));
    tokio::spawn(async move {
        serve(listener, router, async {
            let _ = stopped.await;
        })
        .await;
    });
    Engine { port, token, app, _stop: stop }
}

async fn send(engine: &Engine, method: &str, path: &str, body: Option<&str>) -> RawResponse {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
    if let Some(body) = body {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    if let Some(body) = body {
        head.push_str(body);
    }
    raw_request(engine.port, &head).await
}

fn json_of(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..800 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

struct Session {
    id: String,
    sandbox: String,
}

async fn make_session(world: &World, engine: &Engine, answers: Vec<(String, String)>) -> Session {
    world.answers(&[("config.out".to_owned(), "{\"name\":\"x\",\"services\":{\"app\":{},\"b-studio-edge\":{}}}".to_owned())]);
    let response = send(engine, "POST", "/api/sessions", Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(response.status(), 201, "{}", String::from_utf8_lossy(&response.body));
    let id = json_of(&response)["id"].as_str().unwrap().to_owned();
    let sandbox = world.stored(&id)["sandbox"]["id"].as_str().unwrap().to_owned();
    std::fs::write(world.bin.join("sandbox.id"), &sandbox).unwrap();
    world.reset_docker();
    world.answers(&answers);
    Session { id, sandbox }
}

async fn stop(engine: &Engine, id: &str) {
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").current_dir(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_SYSTEM", "/dev/null").output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn route(name: &str) -> usize {
    HOOK_ROUTES.iter().position(|route| *route == name).unwrap()
}

/// 사진의 한 훅 교환(입력·출력). 입력의 자리표시자(`<root>`·`<sid>`)는 이 시험의 값으로 바꾼다
fn photo_exchange(photo: &str, path: &str, world: &World, session: &Session) -> (Value, Value) {
    let photo: Value = serde_json::from_str(photo).unwrap();
    let exchange = photo["http"].as_array().unwrap().iter().find(|exchange| exchange["path"] == path).unwrap_or_else(|| panic!("사진에 {path}가 없다"));
    let fill = |text: &str| text.replace("<root>", &world.root.to_string_lossy()).replace("<sid>", &session.id).replace("<sandbox>", &session.sandbox);
    let input: Value = serde_json::from_str(&fill(&exchange["body"]["input"].to_string())).unwrap();
    let output: Value = serde_json::from_str(&fill(&exchange["body"]["output"].to_string())).unwrap();
    (input, output)
}

async fn hook(handlers: &Arc<dyn GatewayHandlers>, path: &str, input: &Value) -> Value {
    let response = tokio::time::timeout(Duration::from_secs(90), dispatch(handlers, route(path), input.to_string().as_bytes())).await.unwrap_or_else(|_| panic!("{path} 훅이 90초 안에 끝나지 않았습니다"));
    assert_eq!(response.status, 200, "{}", String::from_utf8_lossy(&response.body));
    serde_json::from_slice(&response.body).unwrap()
}

async fn host_of(engine: &Engine, id: &str) -> jangseung_server::engine::terminal_run::EngineRunHost {
    engine.app.terminal_run_host(id).await.unwrap()
}



// ───────────────────────── 이벤트 통로 ─────────────────────────

struct EventTap {
    got: Arc<Mutex<Vec<u8>>>,
    task: tokio::task::JoinHandle<()>,
}

impl EventTap {
    async fn open(engine: &Engine, id: &str) -> EventTap {
        let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
        stream.write_all(format!("GET /api/sessions/{id}/events HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n\r\n", engine.token).as_bytes()).await.unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let sink = got.clone();
        let task = tokio::spawn(async move {
            let mut chunk = [0u8; 8192];
            loop {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => sink.lock().unwrap().extend_from_slice(&chunk[..n]),
                }
            }
        });
        let tap = EventTap { got, task };
        wait_until("되감기 열의 끝", || tap.frames().iter().any(|frame| frame["type"] == "snapshot_sync")).await;
        tap
    }

    fn frames(&self) -> Vec<Value> {
        let text = String::from_utf8_lossy(&self.got.lock().unwrap()).into_owned();
        text.lines().filter_map(|line| line.strip_prefix("data: ")).filter_map(|data| serde_json::from_str(data).ok()).collect()
    }

    fn after_sync(&self) -> Vec<Value> {
        let frames = self.frames();
        let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].to_vec()
    }

    fn of_type(&self, kind: &str) -> Vec<Value> {
        self.after_sync().into_iter().filter(|event| event["type"] == kind).collect()
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ───────────────────────── 진짜 세션의 도우미 ─────────────────────────

/// 기준 시나리오(`scenarios.ts`의 `modelRequests`)와 같은 본문
fn model_requests(ids: &[&str]) -> Value {
    let records: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({"attributes": [
                {"key": "event.name", "value": {"stringValue": "api_request"}},
                {"key": "model", "value": {"stringValue": "claude-sonnet-4-5"}},
                {"key": "input_tokens", "value": {"intValue": "100"}},
                {"key": "output_tokens", "value": {"intValue": "10"}},
                {"key": "cost_usd", "value": {"doubleValue": 0.001}},
                {"key": "request_id", "value": {"stringValue": id}},
            ]})
        })
        .collect();
    json!({"resourceLogs": [{"scopeLogs": [{"logRecords": records}]}]})
}

/// 네 토큰 칸을 모두 담은 본문(`model_requests`에 캐시 토큰 두 칸을 더했다)
fn full_requests(ids: &[&str]) -> Value {
    let mut body = model_requests(ids);
    for record in body["resourceLogs"][0]["scopeLogs"][0]["logRecords"].as_array_mut().unwrap() {
        let attributes = record["attributes"].as_array_mut().unwrap();
        attributes.push(json!({"key": "cache_read_tokens", "value": {"intValue": "0"}}));
        attributes.push(json!({"key": "cache_creation_tokens", "value": {"intValue": "0"}}));
    }
    body
}

fn photo_events(photo: &str, kind: &str) -> Vec<Value> {
    let photo: Value = serde_json::from_str(photo).unwrap();
    photo["events"]["run"].as_array().unwrap().iter().filter(|event| event["type"] == kind).cloned().collect()
}

fn with_run_id(mut event: Value) -> Value {
    event["runId"] = json!("<run:1>");
    event
}

fn photo_input(photo: &str, path: &str, world: &World, session: &Session) -> Value {
    photo_exchange(photo, path, world, session).0
}

async fn open_session(world: &World, engine: &Engine) -> (Session, Arc<dyn GatewayHandlers>) {
    let session = make_session(world, engine, success_answers()).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    (session, handlers)
}

fn write_input(world: &World, session: &Session, n: u32) -> Value {
    json!({"hook_event_name": "PreToolUse", "session_id": "conversation-1", "tool_name": "Write", "tool_input": {"file_path": world.work_dir(&session.id).join("app/hello.txt").to_string_lossy(), "content": format!("{n}\n")}, "tool_use_id": format!("toolu_{n}")})
}

/// 사람 몫 파일에서 그 사람의 합계(모든 기간의 네 값을 더한 것). 파일이 없으면 0이다
fn file_total_of(world: &World, user: &str) -> f64 {
    let Ok(text) = std::fs::read_to_string(world.root.join("usage/tokens.json")) else { return 0.0 };
    let root: Value = serde_json::from_str(&text).unwrap();
    root["periods"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(|people| people.get(user))
        .map(|entry| ["inputTokens", "outputTokens", "cacheReadTokens", "cacheWriteTokens"].iter().map(|key| entry[*key].as_f64().unwrap_or(0.0)).sum::<f64>())
        .sum()
}

fn now_ms() -> i64 {
    i64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()).unwrap()
}

#[tokio::test]
async fn 진짜_세션에서_기준_사진의_run_usage_tokens_이벤트와_실행_지표와_같고_턴_상한이_닿는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    // 사진(`terminal-max-turns-fail`)과 같은 studio.yaml: 턴 상한 1
    let yaml = std::fs::read_to_string(world.projects.join("demo/studio.yaml")).unwrap().replace("workflow:\n", "workflow:\n  maxTurns: 1\n");
    std::fs::write(world.projects.join("demo/studio.yaml"), yaml).unwrap();
    let engine = start(&world, false).await;
    let (session, handlers) = open_session(&world, &engine).await;
    let tap = EventTap::open(&engine, &session.id).await;
    let prompt = photo_input(FAIL_PHOTO, "/prompt", &world, &session);
    hook(&handlers, "/prompt", &prompt).await;
    let pre_tool = photo_input(FAIL_PHOTO, "/pre-tool", &world, &session);
    assert_eq!(hook(&handlers, "/pre-tool", &pre_tool).await, json!({}));
    // 텔레메트리 한 묶음(사진의 `driver.telemetry('모델 호출 1번(상한)', modelRequests(['turn-1']))`)
    assert_eq!(hook(&handlers, "/v1/logs", &model_requests(&["turn-1"])).await, json!({}));
    wait_until("tokens 이벤트", || !tap.of_type("tokens").is_empty()).await;
    let usage = tap.of_type("run_usage");
    assert_eq!(usage.len(), 1);
    assert_eq!(with_run_id(usage[0].clone()), photo_events(FAIL_PHOTO, "run_usage")[0], "Node가 낸 run_usage와 다르다");
    let tokens = tap.of_type("tokens");
    assert_eq!(with_run_id(tokens[0].clone()), photo_events(FAIL_PHOTO, "tokens")[0], "Node가 낸 tokens와 다르다");
    assert_eq!(usage[0]["runId"], tokens[0]["runId"]);
    // 실행 지표: 사진의 `run_finished.metrics`(modelCalls 1, usageByModel)
    let host = host_of(&engine, &session.id).await;
    let run = open_terminal_run(&host).expect("턴 상한은 실행을 닫지 않는다");
    let photo: Value = serde_json::from_str(FAIL_PHOTO).unwrap();
    let metrics = photo["events"]["run"].as_array().unwrap().iter().find(|event| event["type"] == "run_finished").unwrap()["metrics"].clone();
    {
        let state = run.terminal();
        assert_eq!(u64::from(state.terminal_usage.model_calls), metrics["modelCalls"].as_u64().unwrap());
        assert_eq!(u64::from(state.model_calls), metrics["modelCalls"].as_u64().unwrap());
        let by_model = metrics["usageByModel"]["claude-sonnet-4-5"].clone();
        let ours = state.terminal_usage.usage_by_model["claude-sonnet-4-5"];
        for (key, value) in [("inputTokens", ours.input_tokens), ("outputTokens", ours.output_tokens), ("cacheReadTokens", ours.cache_read_tokens), ("cacheWriteTokens", ours.cache_write_tokens)] {
            assert_eq!(by_model[key].as_f64(), Some(value), "{key}");
        }
        // 사진의 본문은 캐시 토큰 두 칸이 없어 네 토큰을 다 읽은 것이 아니다: Node도 같은 본문을 확인 불가로 센다(토큰 한도가 있을 때만 막는다)
        assert!(state.usage_incomplete);
        assert_eq!(state.limit_reason, Some("max_turns"), "상한 1에 한 호출로 닿는다(사진의 실행이 턴 상한으로 실패한다)");
        assert!(state.telemetry_seen);
    }
    // 닿은 뒤의 쓰기는 턴 상한 글로 거절한다
    let denied = handlers.pre_tool(&js(&write_input(&world, &session, 2))).await.unwrap();
    assert!(denied.deny.as_deref().is_some_and(|text| text.contains("턴 상한(1)에 닿았습니다")), "{denied:?}");
    // 사람 몫은 진짜 파일에 쓰였다(세션 주인 local)
    assert_eq!(file_total_of(&world, "local"), 110.0, "진짜 사람 몫 파일에 한 번 더해졌다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_끊김으로_막다가_텔레메트리가_붙으면_같은_세션의_쓰기가_다시_허용되고_없으면_계속_막는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let (session, handlers) = open_session(&world, &engine).await;
    hook(&handlers, "/prompt", &photo_input(FAIL_PHOTO, "/prompt", &world, &session)).await;
    // 쓰기 훅 11개(10개를 넘는다)
    for n in 0..11 {
        assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, n))).await.unwrap().deny, None, "{n}번째 쓰기는 아직 허용");
    }
    let host = host_of(&engine, &session.id).await;
    let run = open_terminal_run(&host).expect("열린 실행");
    assert_eq!(run.terminal().write_hooks, 11);
    // 연 지 30초가 지난 것으로 만든다(시각 주입: 실행이 열린 시각을 31초 앞으로 당긴다)
    let opened = run.terminal().opened_ms;
    run.terminal().opened_ms = opened.saturating_sub(31_000);
    let silent = handlers.pre_tool(&js(&write_input(&world, &session, 20))).await.unwrap();
    assert_eq!(silent.deny.as_deref(), Some(TERMINAL_USAGE_SILENT_DENY));
    assert!(jangseung_server::engine::terminal_pretool::PreToolHost::usage_silent(&host), "끊김 표시가 섰다");
    // 소식이 계속 없으면 계속 막는다
    for n in 21..24 {
        assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, n))).await.unwrap().deny.as_deref(), Some(TERMINAL_USAGE_SILENT_DENY));
    }
    // 이 실행에 붙는 사용량 소식이 오면 풀고 다시 허용한다
    hook(&handlers, "/v1/logs", &full_requests(&["s1"])).await;
    assert!(!jangseung_server::engine::terminal_pretool::PreToolHost::usage_silent(&host), "끊김 표시를 푼다");
    assert!(run.terminal().telemetry_seen);
    assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, 30))).await.unwrap().deny, None, "같은 세션의 쓰기가 다시 허용된다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_앞_실행의_늦은_사용량은_세션_표시만_풀고_새_실행의_끊김_판정은_끄지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let (session, handlers) = open_session(&world, &engine).await;
    let tap = EventTap::open(&engine, &session.id).await;
    hook(&handlers, "/prompt", &photo_input(FAIL_PHOTO, "/prompt", &world, &session)).await;
    for n in 0..11 {
        assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, n))).await.unwrap().deny, None);
    }
    let host = host_of(&engine, &session.id).await;
    let first = open_terminal_run(&host).expect("첫 실행");
    let opened = first.terminal().opened_ms;
    first.terminal().opened_ms = opened.saturating_sub(31_000);
    assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, 20))).await.unwrap().deny.as_deref(), Some(TERMINAL_USAGE_SILENT_DENY));
    // 첫 실행을 닫는다(닫는 쪽 H6은 아직 없어 점유를 풀고 막 닫힌 실행으로 적는다)
    let ended = now_ms();
    assert!(release_ticket(&host, first.ticket));
    host.runs().clear_if(first.ticket);
    host.memory().note_closed_run(&first.id, ended - 40_000, ended - 10_000);
    // 새 실행: 세션의 끊김 표시가 남아 있어 첫 쓰기부터 막는다(실행마다 여유를 다시 주지 않는다)
    hook(&handlers, "/prompt", &photo_input(FAIL_PHOTO, "/prompt", &world, &session)).await;
    let second = open_terminal_run(&host).expect("새 실행");
    assert_ne!(second.id, first.id);
    assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, 40))).await.unwrap().deny.as_deref(), Some(TERMINAL_USAGE_SILENT_DENY));
    // 첫 실행의 시각에 드는 늦은 사용량이 온다
    let late = u64::try_from(ended - 12_000).unwrap();
    let mut late_body = full_requests(&["late"]);
    late_body["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0]["timeUnixNano"] = json!((late * 1_000_000).to_string());
    hook(&handlers, "/v1/logs", &late_body).await;
    wait_until("앞 실행에 붙은 run_usage", || tap.of_type("run_usage").iter().any(|event| event["runId"] == first.id.as_str())).await;
    assert!(!jangseung_server::engine::terminal_pretool::PreToolHost::usage_silent(&host), "소식이 흐르는 세션이라 세션 표시는 푼다");
    assert!(!second.terminal().telemetry_seen, "앞 실행에 붙은 사용량이 새 실행의 소식이 되어서는 안 된다");
    // 새 실행은 소식이 없는 채로 쓰기 훅이 쌓이면 끊김으로 다시 막힌다
    for n in 41..52 {
        let _ = handlers.pre_tool(&js(&write_input(&world, &session, n))).await.unwrap();
    }
    let opened = second.terminal().opened_ms;
    second.terminal().opened_ms = opened.saturating_sub(31_000);
    assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, 60))).await.unwrap().deny.as_deref(), Some(TERMINAL_USAGE_SILENT_DENY), "앞 실행의 늦은 사용량이 새 실행의 끊김 판정을 껐다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_사람_한도를_넘으면_종류를_세우고_취소_신호를_올리며_취소_중인_실행은_쓰기를_받지_않는다() {
    let _serial = SERIAL.lock().await;
    let mut world = World::new().await;
    world.user_limit = "100".to_owned();
    let engine = start(&world, false).await;
    let (session, handlers) = open_session(&world, &engine).await;
    hook(&handlers, "/prompt", &photo_input(FAIL_PHOTO, "/prompt", &world, &session)).await;
    assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, 1))).await.unwrap().deny, None);
    let host = host_of(&engine, &session.id).await;
    let run = open_terminal_run(&host).expect("열린 실행");
    // 110 토큰: 사람 한도(100)를 넘는다
    hook(&handlers, "/v1/logs", &full_requests(&["u1"])).await;
    {
        let state = run.terminal();
        assert_eq!(state.limit_reason, Some("budget"));
        assert_eq!(state.limit_kind, Some("user"));
        assert_eq!(state.stop_reason, Some("budget"));
    }
    assert!(run.cancel.is_cancelled());
    assert!(open_terminal_run(&host).is_none(), "점유 단계가 취소 중이라 열린 실행이 아니다");
    assert_eq!(file_total_of(&world, "local"), 110.0);
    let after = handlers.pre_tool(&js(&write_input(&world, &session, 2))).await.unwrap();
    assert!(after.deny.is_some(), "취소 중인 실행에는 쓰기를 허용하지 않는다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_쓰기_직전은_한도_종류로_거절_글을_만들고_종류가_없으면_글을_지어_내지_않는다() {
    let _serial = SERIAL.lock().await;
    let mut world = World::new().await;
    world.user_limit = "100".to_owned();
    let engine = start(&world, false).await;
    let (session, handlers) = open_session(&world, &engine).await;
    hook(&handlers, "/prompt", &photo_input(FAIL_PHOTO, "/prompt", &world, &session)).await;
    assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, 1))).await.unwrap().deny, None);
    let host = host_of(&engine, &session.id).await;
    let run = open_terminal_run(&host).expect("열린 실행");
    // 텔레메트리 처리기가 세우는 상태를 열린 실행에 직접 놓는다(실제로는 같은 때 취소 중으로 바뀌어 이 글에 닿는 것은 경합뿐이다)
    let cases: [(Option<&'static str>, &str); 4] = [
        (Some("user"), "[jangseung] 오늘 쓸 수 있는 토큰 한도(100)에 도달해 파일을 바꾸거나 명령을 돌리는 도구를 쓰지 않았습니다. 턴을 끝내세요"),
        (Some("session"), "[jangseung] 세션 토큰 한도(0)에 도달해 파일을 바꾸거나 명령을 돌리는 도구를 쓰지 않았습니다. 턴을 끝내세요"),
        (Some("usage_unreadable"), "[jangseung] 사람별 토큰 사용량 기록을 읽지 못해 파일을 바꾸거나 명령을 돌리는 도구를 쓰지 않았습니다. 턴을 끝내세요"),
        (None, TERMINAL_UNDECIDED_TOOL_DENY),
    ];
    for (kind, text) in cases {
        {
            let mut state = run.terminal();
            state.limit_reason = Some("budget");
            state.limit_kind = kind;
        }
        assert_eq!(handlers.pre_tool(&js(&write_input(&world, &session, 2))).await.unwrap().deny.as_deref(), Some(text), "{kind:?}");
    }
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_멈췄거나_없는_세션의_텔레메트리는_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let none = engine.app.terminal_handlers("nope").await.unwrap();
    assert!(none.telemetry(&js(&full_requests(&["x"]))).await.is_err());
    stop(&engine, &session.id).await;
    let stopped = engine.app.terminal_handlers(&session.id).await.unwrap();
    assert!(stopped.telemetry(&js(&full_requests(&["x"]))).await.is_err());
}

#[tokio::test]
async fn 진짜_세션에서_훅_연결이_끊겨도_더하기와_사람_몫_쓰기는_끝까지_돈다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let (session, handlers) = open_session(&world, &engine).await;
    let hooks = engine.app.terminal_handlers(&session.id).await.unwrap();
    let body = js(&full_requests(&["gone"]));
    {
        let mut future = Box::pin(hooks.telemetry(&body));
        std::future::poll_fn(|cx| {
            let _ = std::future::Future::poll(future.as_mut(), cx);
            std::task::Poll::Ready(())
        })
        .await;
        // 여기서 Future를 버린다(훅 스크립트의 시간 초과)
    }
    let host = host_of(&engine, &session.id).await;
    wait_until("버려진 훅의 사용량 더하기가 끝남", || host.tokens().is_some_and(|tokens| jangseung_server::engine::terminal_prompt::total_tokens(Some(&tokens)) == 110.0)).await;
    wait_until("사람 몫 파일", || file_total_of(&world, "local") == 110.0).await;
    // 같은 번호를 다시 받아도 더하지 않는다
    hook(&handlers, "/v1/logs", &full_requests(&["gone"])).await;
    assert_eq!(jangseung_server::engine::terminal_prompt::total_tokens(host.tokens().as_ref()), 110.0);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 합계를_더하지_못하면_그_번호를_센_것으로_기억하지_않고_실행을_확인_불가로_표시해_다시_받으면_센다() {
    let rig = rig();
    let run = rig.open().await;
    let same = body(vec![record(Some("r1"), 70, 0, None)]);
    rig.host.add_fails.store(true, Ordering::SeqCst);
    assert!(rig.send(same.clone()).await.is_err());
    assert_eq!(rig.host.total(), 0.0);
    assert_eq!(rig.host.memory.counted_len(), 0, "더하지 못한 번호를 센 것으로 기억하면 다시 와도 영영 세지 않는다");
    assert!(run.terminal().usage_incomplete, "세지 못한 사용량이 있어 토큰 한도를 확인할 수 없다");
    rig.host.add_fails.store(false, Ordering::SeqCst);
    rig.send(same).await.unwrap();
    assert_eq!(rig.host.total(), 70.0, "같은 본문을 다시 받으면 센다");
    assert_eq!(rig.host.memory.counted_len(), 1);
}

#[tokio::test]
async fn 사람_몫_쓰기를_기다리는_사이에도_세션_한도와_턴_상한의_멈춤_표시가_먼저_선다() {
    // 세션 토큰 한도
    let rig = rig();
    rig.limit_user(1_000_000);
    *guard(&rig.host.token_limit) = Ok(Some(100.0));
    let run = rig.open().await;
    rig.effects.hold_first_write.store(true, Ordering::SeqCst);
    let (host, effects, file) = (rig.host.clone(), rig.effects.clone(), rig.file.clone());
    let task = tokio::spawn(async move {
        let (host, effects, usage): (Arc<dyn TelemetryHost>, Arc<dyn TelemetryEffects>, Arc<dyn UsageSource>) = (host, effects, file);
        terminal_telemetry(host, effects, usage, js(&body(vec![record(Some("big"), 150, 0, None)]))).await
    });
    tokio::time::timeout(TIMEOUT, rig.effects.write_entered.notified()).await.expect("사람 몫 쓰기에 닿지 않았다");
    // 쓰기가 아직 끝나지 않았다. 합계는 이미 한도를 넘었으니 멈춤 표시가 서 있어야 쓰기 직전이 거절한다
    assert_eq!(run.terminal().limit_reason, Some("budget"), "쓰기를 기다리는 사이 쓰기 도구가 허용된다");
    assert_eq!(run.terminal().limit_kind, Some("session"));
    assert!(run.cancel.is_cancelled());
    assert_eq!(rig.effects.interrupts.load(Ordering::SeqCst), 1);
    rig.effects.write_release.notify_one();
    task.await.unwrap().unwrap();
    assert_eq!(rig.effects.interrupts.load(Ordering::SeqCst), 1, "쓰기 뒤의 판정이 다시 알리지 않는다");
    // 턴 상한
    let rig = rig2_turn();
    let run = rig.open().await;
    rig.effects.hold_first_write.store(true, Ordering::SeqCst);
    let (host, effects, file) = (rig.host.clone(), rig.effects.clone(), rig.file.clone());
    let task = tokio::spawn(async move {
        let (host, effects, usage): (Arc<dyn TelemetryHost>, Arc<dyn TelemetryEffects>, Arc<dyn UsageSource>) = (host, effects, file);
        terminal_telemetry(host, effects, usage, js(&body(vec![record(Some("t1"), 1, 0, None)]))).await
    });
    tokio::time::timeout(TIMEOUT, rig.effects.write_entered.notified()).await.expect("사람 몫 쓰기에 닿지 않았다");
    assert_eq!(run.terminal().limit_reason, Some("max_turns"), "쓰기를 기다리는 사이 턴 상한 표시가 서 있어야 한다");
    rig.effects.write_release.notify_one();
    task.await.unwrap().unwrap();
}

fn rig2_turn() -> Rig {
    let rig = rig();
    rig.limit_user(1_000_000);
    *guard(&rig.host.max_turns) = Some(1.0);
    rig
}

#[tokio::test]
async fn 턴_상한이_유한한_숫자가_아니면_0으로_읽어_막는_쪽으로_기운다() {
    for cap in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let rig = rig();
        *guard(&rig.host.max_turns) = Some(cap);
        let run = rig.open().await;
        rig.one(Some("a"), 1, 0).await.unwrap();
        assert_eq!(run.terminal().limit_reason, Some("max_turns"), "{cap}");
    }
}
