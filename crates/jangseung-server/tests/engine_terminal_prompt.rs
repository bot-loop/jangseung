//! 터미널 요청 시작 처리기(`engine/terminal_prompt.rs`, `TerminalHooks::prompt`, H3, ADR-282, #1612)를 본다. 열기(`terminal_route`의 501)는 그대로라 어디에도 잇지 않았고, 시험이 처리기를 직접 부른다.
//!
//! 층 셋
//! - 순수 조각: 글 자르기·토큰 수 글·기간 이름·설정 값 읽기를 진짜 TS가 낸 벡터(`vectors/terminal-prompt-vectors.json`, 생성기 `vectors/gen-terminal-prompt-vectors.ts`)와 견준다.
//! - 가짜 호스트·가짜 효과(`prompt_submitted`): 판정 앞의 상태, 한도 확인의 순서와 실패, 읽기만 이어 붙임의 순서(N1), 알림 글의 순서. 수명 코어(`SessionState`)는 진짜다.
//! - 진짜 세션(가짜 docker, `EngineApp::terminal_handlers(id)`): 처리기 전체. 진짜 작업 복사본의 Git·지문, 사람별 사용량 파일, 환경 이름 목록, 연결이 끊겨도 끝까지 도는지.
//!
//! Node와의 견줌
//! - 진짜 TS를 부른 것: `formatTokenCount`·`periodKey`·`parseUserTokenLimit`·`parseUsageWindow`·`clipText`(소스에서 잘라 그대로 돌림).
//! - 코드를 읽어 적은 것(Node를 돌려 견주지 못했다): `terminalPromptSubmitted`의 단계 순서, 한도 글의 틀(`startLimitMessage`), 알림 글의 순서. `terminalPromptSubmitted`는 세션 객체 전체가 있어야 불린다.
//! - 기준 사진: `terminal-pass-checkpoint`·`terminal-read-only-denies-writes`의 `/prompt` 입력·출력(요청 글과 거절 없음)과 `terminal_prompt`가 아니라 `run_started`가 나오는 것을 견준다.
//! 모든 폴더는 임시 폴더다. docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다. 기다리는 곳에는 모두 상한이 있고 순서는 sleep이 아니라 신호로 강제한다.
mod common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::{BoxFut, OpenOptions, PtyHandle, SizeRequest, TerminalBackend, TerminalMessage, TerminalTarget};
use jangseung_server::engine::terminal_gateway::{dispatch, GatewayHandlers, PromptOutcome, HOOK_ROUTES};
use jangseung_server::engine::terminal_prompt::{
    clip_text, format_token_count, local_date, session_limit_from, parse_positive_integer, parse_usage_window, period_key, prompt_submitted, start_limit_message, total_tokens, usage_dir, user_limit_setting, PromptEffects, PromptHost,
    UsageSource, UsageWindow, TERMINAL_REQUEST_LIMIT,
};
use jangseung_server::engine::terminal_run::{note_terminal_activity, open_terminal_run, release_ticket, stall_attention_of, stall_tick, ActiveRun, EligibilityFacts, NoStallTerminal, RunEffects, RunHost, RunSlot, StallTerminal};
use jangseung_session::claim::Ticket;
use jangseung_session::status::{SessionState, SessionStatus};
use jangseung_session::terminal_text::{terminal_check_changes_note, terminal_stall_message, SPEC_FILE, TERMINAL_READ_ONLY_NOTE, TERMINAL_UNDECIDED_DENY};
use common::{raw_request, RawResponse};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Notify};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 변경 전 기준 자리를 채우는 값(H4e에서 `Verified`가 `Arc<Verification>`이 되어 `u8` 같은 값을 넣을 수 없다)
async fn verified_for_test() -> Arc<jangseung_server::engine::terminal_verification::Verification> {
    use jangseung_io::change_tracker::{ChangeTracker, Fingerprinter, PendingFiles, TrackerOptions};
    use jangseung_io::gate_state::{Gate, GateOptions};
    use jangseung_io::workspace_state::Workspace;
    let root = std::path::PathBuf::from("/nonexistent-h4e-prompt");
    let workspace = Arc::new(Workspace::new(&root));
    let pending: PendingFiles = Arc::new(|| Box::pin(async { Ok(Vec::new()) }));
    let fingerprint: Fingerprinter = Arc::new(|_| Box::pin(async { Ok(std::collections::BTreeMap::new()) }));
    let tracker = Arc::new(ChangeTracker::new(workspace.clone(), pending, TrackerOptions { tolerate_existing: false, fingerprint }));
    let project = js_json::parse_native(&format!(r#"{{"root":{:?},"spec":{{}},"managed":[]}}"#, root.to_string_lossy())).unwrap();
    let gate = Gate::create(GateOptions { project, workspace: workspace.clone(), allow_breaking: false, max_verify_attempts: 3, allow_check_changes: false, light: false, recheck: false }).await.unwrap();
    Arc::new(jangseung_server::engine::terminal_verification::Verification { workspace, tracker, gate: Arc::new(gate), gate_tests: JsValue::Arr(Vec::new()) })
}

const TIMEOUT: Duration = Duration::from_secs(20);
const VECTORS: &str = include_str!("vectors/terminal-prompt-vectors.json");
const PASS_PHOTO: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/terminal-pass-checkpoint.json");
const READ_ONLY_PHOTO: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/terminal-read-only-denies-writes.json");

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";

const FAILED_BLOCK: &str = "[jangseung] 요청을 시작하기 전의 확인(사용 한도 등)을 끝내지 못해 보내지 않았습니다. 스튜디오의 로그를 확인한 뒤 다시 보내 주세요.";

fn guard<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

// ═════════════════════════ 순수 조각(진짜 TS 벡터) ═════════════════════════

#[test]
fn 토큰_수_글은_진짜_intl이_낸_값과_같다() {
    let cases = vectors()["format"].as_array().unwrap().clone();
    assert!(cases.len() > 500, "벡터가 비었다");
    for case in &cases {
        let count = case["count"].as_f64().unwrap();
        assert_eq!(format_token_count(count).unwrap(), case["text"].as_str().unwrap(), "{count}");
    }
    // 글로 쓰지 못하는 값은 Err다(거절 글에만 쓰이므로 요청은 막힌다)
    for bad in [-1.0, 0.5, f64::NAN, f64::INFINITY, 9_007_199_254_740_994.0, 1e21] {
        assert!(format_token_count(bad).is_err(), "{bad}");
    }
}

#[test]
fn 기간_이름은_진짜_period_key와_같다() {
    for case in vectors()["period"].as_array().unwrap() {
        let window = if case["window"] == "day" { UsageWindow::Day } else { UsageWindow::Month };
        let key = period_key(window, case["year"].as_i64().unwrap(), case["month"].as_u64().unwrap() as u32, case["day"].as_u64().unwrap() as u32);
        assert_eq!(key, case["key"].as_str().unwrap(), "{case}");
    }
}

#[test]
fn 이_서버의_오늘_날짜는_date_명령과_같다() {
    // 자정을 넘기는 순간을 피하려고 앞뒤로 두 번 읽는다
    let date = || String::from_utf8(std::process::Command::new("date").arg("+%Y-%m-%d").output().unwrap().stdout).unwrap().trim().to_owned();
    let now_ms = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    for _ in 0..3 {
        let before = date();
        let (year, month, day) = local_date(now_ms()).unwrap();
        let ours = period_key(UsageWindow::Day, year, month, day);
        if before == date() {
            assert_eq!(ours, before);
            return;
        }
    }
    panic!("날짜가 계속 바뀌었다");
}

#[test]
fn 한도_설정_값은_진짜_parse_함수와_같게_읽고_던진다() {
    for case in vectors()["limit"].as_array().unwrap() {
        let value = case["value"].as_str();
        let got = parse_positive_integer(value, "JANGSEUNG_USER_TOKEN_LIMIT");
        match (case.get("ok"), case.get("throws")) {
            (Some(Value::Null), _) => assert_eq!(got, Ok(None), "{case}"),
            (Some(Value::String(text)), _) => {
                assert_eq!(text, "Infinity");
                assert_eq!(got, Ok(Some(f64::INFINITY)), "{case}");
            }
            (Some(number), _) => assert_eq!(got, Ok(Some(number.as_f64().unwrap())), "{case}"),
            (None, Some(message)) => assert_eq!(got.unwrap_err(), message.as_str().unwrap(), "{case}"),
            _ => unreachable!(),
        }
    }
    for case in vectors()["window"].as_array().unwrap() {
        let got = parse_usage_window(case["value"].as_str());
        match (case.get("ok"), case.get("throws")) {
            (Some(Value::String(name)), _) => assert_eq!(got, Ok(if name == "day" { UsageWindow::Day } else { UsageWindow::Month }), "{case}"),
            (None, Some(message)) => assert_eq!(got.unwrap_err(), message.as_str().unwrap(), "{case}"),
            _ => unreachable!(),
        }
    }
}

#[test]
fn 요청_글_자르기는_소스에서_잘라_돌린_clip_text와_같고_서로게이트_쌍을_자르면_ufffd다() {
    let cases = vectors()["clip"].as_array().unwrap().clone();
    assert!(cases.iter().any(|case| case["cutsPair"] == true), "쌍을 자르는 사례가 없다");
    for case in &cases {
        let got = clip_text(case["text"].as_str().unwrap(), case["limit"].as_u64().unwrap() as usize);
        assert_eq!(got, case["expected"].as_str().unwrap(), "{}", case["name"]);
        if case["cutsPair"] == true {
            assert!(got.contains('\u{FFFD}'), "{}", case["name"]);
        }
    }
    assert_eq!(TERMINAL_REQUEST_LIMIT, 8000);
}

#[test]
fn 한도_설정이_없을_때만_건너뛰고_설정_오류는_던진다() {
    let none = |_: &str| None;
    assert_eq!(user_limit_setting(&none, Some("kim")), Ok(None));
    let env = |pairs: Vec<(&'static str, &'static str)>| move |name: &str| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned());
    // 누가 보냈는지 모르면 설정을 읽지도 않는다(Node의 `if (!by) return undefined`)
    assert_eq!(user_limit_setting(&env(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "abc")]), None), Ok(None));
    assert_eq!(user_limit_setting(&env(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "abc")]), Some("")), Ok(None));
    assert!(user_limit_setting(&env(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "abc")]), Some("kim")).is_err());
    assert!(user_limit_setting(&env(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "5"), ("JANGSEUNG_USER_TOKEN_WINDOW", "week")]), Some("kim")).is_err());
    let set = user_limit_setting(&env(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "5"), ("JANGSEUNG_USER_TOKEN_WINDOW", "Month")]), Some("kim")).unwrap().unwrap();
    assert_eq!((set.limit, set.window), (5.0, UsageWindow::Month));
}

struct Counting {
    reads: AtomicU64,
    total: Mutex<Result<f64, String>>,
    asked: Mutex<Vec<(String, String)>>,
}

impl Counting {
    fn new(total: Result<f64, String>) -> Arc<Self> {
        Arc::new(Counting { reads: AtomicU64::new(0), total: Mutex::new(total), asked: Mutex::new(Vec::new()) })
    }
    fn reads(&self) -> u64 {
        self.reads.load(Ordering::SeqCst)
    }
}

impl UsageSource for Counting {
    fn user_tokens(&self, user: &str, period: &str) -> Result<f64, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        guard(&self.asked).push((user.to_owned(), period.to_owned()));
        guard(&self.total).clone()
    }
}

#[test]
fn 한도_글은_세션_사람_순서로_정하고_세션이_먼저면_파일을_읽지_않는다() {
    let get = |pairs: Vec<(&'static str, &'static str)>| move |name: &str| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned());
    let now = 1_800_000_000_000_u64;
    // 세션 한도에 닿음: 파일을 읽지 않고, 사람 설정이 틀려도 세션 글이 먼저다
    let usage = Counting::new(Ok(0.0));
    let text = start_limit_message(&get(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "abc")]), now, 1500.0, Some(1500.0), Some("kim"), &*usage).unwrap().unwrap();
    assert_eq!(text, "이 세션은 토큰 한도(1.5천)에 도달해 새 요청을 받지 않습니다. 새 세션을 시작해 이어서 작업하세요");
    assert_eq!(usage.reads(), 0);
    // 세션 한도 아래 + 사람 한도에 닿음
    let usage = Counting::new(Ok(100.0));
    let text = start_limit_message(&get(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "100"), ("JANGSEUNG_USER_TOKEN_WINDOW", "month")]), now, 5.0, Some(1500.0), Some("kim"), &*usage).unwrap().unwrap();
    assert_eq!(text, "이번 달 쓸 수 있는 토큰 한도(100)에 도달해 새 요청을 받지 않습니다. 기간이 바뀐 뒤에 다시 요청하세요");
    let asked = guard(&usage.asked).clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, "kim");
    assert_eq!(asked[0].1.len(), 7, "month는 YYYY-MM: {asked:?}");
    let day_usage = Counting::new(Ok(100.0));
    let day = start_limit_message(&get(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "100")]), now, 5.0, None, Some("kim"), &*day_usage).unwrap().unwrap();
    assert!(day.starts_with("오늘 쓸 수 있는 토큰 한도(100)"), "{day}");
    assert_eq!(guard(&day_usage.asked)[0].1.len(), 10);
    // 넘지 않음, 한도 없음, 보낸 사람을 모름: 통과
    let under = Counting::new(Ok(99.0));
    assert_eq!(start_limit_message(&get(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "100")]), now, 5.0, None, Some("kim"), &*under), Ok(None));
    let nobody = Counting::new(Ok(1e9));
    assert_eq!(start_limit_message(&get(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "100")]), now, 5.0, None, None, &*nobody), Ok(None));
    assert_eq!(start_limit_message(&get(vec![]), now, 5.0, None, Some("kim"), &*nobody), Ok(None));
    assert_eq!(nobody.reads(), 0, "설정이 없거나 보낸 사람을 모르면 파일을 읽지 않는다");
    // 읽지 못함은 통과가 아니다: 사용량 읽기 실패, 설정 오류
    let broken = Counting::new(Err("tokens.json을 읽지 못했습니다".to_owned()));
    assert!(start_limit_message(&get(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "100")]), now, 5.0, None, Some("kim"), &*broken).is_err());
    assert!(start_limit_message(&get(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "1e3")]), now, 5.0, None, Some("kim"), &*nobody).is_err());
    // 한도 값이 무한(읽을 수 없는 한도)이면 닿은 것으로 본다. 글로 쓸 수 없어 Err다: 어느 쪽이든 요청은 막힌다
    assert!(start_limit_message(&get(vec![("JANGSEUNG_USER_TOKEN_LIMIT", "99999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999999")]), now, 5.0, None, Some("kim"), &*Counting::new(Ok(0.0))).is_err());
    // 세션 합계의 값이 수가 아니면 NaN이라 한도가 있을 때 닿은 것으로 본다
    let broken_tokens = js_json::parse(r#"{"inputTokens":1,"outputTokens":"x","cacheReadTokens":0,"cacheWriteTokens":0}"#).unwrap();
    assert!(total_tokens(Some(&broken_tokens)).is_nan());
    assert!(start_limit_message(&get(vec![]), now, total_tokens(Some(&broken_tokens)), Some(1000.0), Some("kim"), &*nobody).unwrap().is_some());
    assert_eq!(total_tokens(None), 0.0);
}

#[test]
fn 스냅샷의_세션_한도는_수만_받고_모르는_꼴은_읽지_못한_것이다() {
    assert_eq!(session_limit_from(None), Ok(None));
    assert_eq!(session_limit_from(Some(&JsValue::Num(1500.0))), Ok(Some(1500.0)));
    for odd in [JsValue::str("1500"), JsValue::Null, JsValue::Bool(true), js_json::parse("{}").unwrap(), js_json::parse("[1]").unwrap()] {
        assert!(session_limit_from(Some(&odd)).is_err(), "{odd:?}");
    }
}

#[test]
fn 사용량_폴더는_절대_경로만_받는다() {
    let env = |pairs: &[(&str, &str)]| Env::from_pairs(pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())));
    assert_eq!(usage_dir(&env(&[("JANGSEUNG_USAGE_DIR", "/tmp/u/../u2")])).unwrap(), PathBuf::from("/tmp/u2"));
    assert_eq!(usage_dir(&env(&[("HOME", "/home/x")])).unwrap(), PathBuf::from("/home/x/.cache/jangseung/usage"));
    assert!(usage_dir(&env(&[("JANGSEUNG_USAGE_DIR", "relative/dir")])).is_err());
    assert!(usage_dir(&env(&[("JANGSEUNG_USAGE_DIR", "")])).is_err());
    assert!(usage_dir(&env(&[("HOME", "rel")])).is_err());
}

// ═════════════════════════ 가짜 호스트·가짜 효과 ═════════════════════════

struct FakeHost {
    state: SessionState,
    runs: RunSlot,
    log: Arc<Mutex<Vec<String>>>,
    facts: Mutex<EligibilityFacts>,
    env: Mutex<HashMap<String, String>>,
    current: AtomicBool,
    allow_next: AtomicBool,
    next_id: AtomicU64,
    events: Mutex<Vec<Value>>,
    label: Mutex<Option<String>>,
    notes: Mutex<Vec<String>>,
    token_limit: Mutex<Result<Option<f64>, String>>,
    tokens: Mutex<Option<JsValue>>,
    owner: Mutex<Option<String>>,
}

impl FakeHost {
    fn new() -> Arc<Self> {
        Arc::new(FakeHost {
            state: SessionState::new(SessionStatus::Idle).unwrap(),
            runs: RunSlot::default(),
            log: Arc::new(Mutex::new(Vec::new())),
            facts: Mutex::new(EligibilityFacts { host_mode: true, backend: "claude-code".to_owned(), workspace_local: false, scope_bound: false }),
            env: Mutex::new(HashMap::new()),
            current: AtomicBool::new(true),
            allow_next: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            events: Mutex::new(Vec::new()),
            label: Mutex::new(None),
            notes: Mutex::new(Vec::new()),
            token_limit: Mutex::new(Ok(None)),
            tokens: Mutex::new(None),
            owner: Mutex::new(Some("kim".to_owned())),
        })
    }
    fn set_env(&self, name: &str, value: &str) {
        guard(&self.env).insert(name.to_owned(), value.to_owned());
    }
    fn events(&self) -> Vec<Value> {
        guard(&self.events).clone()
    }
    fn label(&self) -> Option<String> {
        guard(&self.label).clone()
    }
    fn log(&self) -> Vec<String> {
        guard(&self.log).clone()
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
        1_800_000_000_000
    }
    fn iso_now(&self) -> String {
        "2026-12-02T00:00:00.000Z".to_owned()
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
        self.allow_next.load(Ordering::SeqCst)
    }
    fn clear_allow_check_changes_next(&self) {
        self.allow_next.store(false, Ordering::SeqCst);
    }
    fn emit(&self, event: &JsValue) {
        guard(&self.log).push(format!("emit:{}", event.prop("type").and_then(JsValue::as_str).unwrap_or("")));
        guard(&self.events).push(serde_json::from_str(&js_json::stringify(event)).unwrap());
    }
    fn mirror_busy(&self) {}
    fn start_stall_watch(&self, _stall_ms: u64) {}
    fn watch_cancel(&self, _run: &Arc<ActiveRun>) {}
}

impl PromptHost for FakeHost {
    fn set_label(&self, label: &str) {
        guard(&self.log).push("label".to_owned());
        *guard(&self.label) = Some(label.to_owned());
    }
    fn take_notes(&self) -> Vec<String> {
        std::mem::take(&mut guard(&self.notes))
    }
    fn session_token_limit(&self) -> Result<Option<f64>, String> {
        guard(&self.token_limit).clone()
    }
}

struct FakeEffects {
    log: Arc<Mutex<Vec<String>>>,
    fingerprint: Mutex<Result<String, String>>,
    changes: Mutex<Result<bool, String>>,
    realign: Mutex<Result<(), String>>,
    /// 지문 읽기가 닿았다는 신호와 놓아 주는 신호(순서 강제)
    fingerprint_entered: Notify,
    fingerprint_release: Notify,
    hold_fingerprint: AtomicBool,
    changes_entered: Notify,
    changes_release: Notify,
    hold_changes: AtomicBool,
    /// 지문 읽기가 불린 횟수와 `read_only`가 그때 이미 섰는지
    fingerprint_calls: AtomicU64,
    changes_calls: AtomicU64,
}

impl FakeEffects {
    fn new(host: &FakeHost) -> Arc<Self> {
        Arc::new(FakeEffects {
            log: host.log.clone(),
            fingerprint: Mutex::new(Ok("fp-1".to_owned())),
            changes: Mutex::new(Ok(false)),
            realign: Mutex::new(Ok(())),
            fingerprint_entered: Notify::new(),
            fingerprint_release: Notify::new(),
            hold_fingerprint: AtomicBool::new(false),
            changes_entered: Notify::new(),
            changes_release: Notify::new(),
            hold_changes: AtomicBool::new(false),
            fingerprint_calls: AtomicU64::new(0),
            changes_calls: AtomicU64::new(0),
        })
    }
}

impl RunEffects for FakeEffects {
    fn save_local_edits(&self) -> jangseung_server::engine::terminal_core::BoxFut<'_, Result<Option<jangseung_guard::js_json::JsValue>, String>> {
        Box::pin(async { Ok(None) })
    }

    fn relaying(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn realign_git(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async move { guard(&self.realign).clone() })
    }
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async move {
            self.fingerprint_calls.fetch_add(1, Ordering::SeqCst);
            guard(&self.log).push("fingerprint".to_owned());
            if self.hold_fingerprint.load(Ordering::SeqCst) {
                self.fingerprint_entered.notify_one();
                self.fingerprint_release.notified().await;
            }
            guard(&self.fingerprint).clone()
        })
    }
    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>> {
        Box::pin(async { None })
    }
}

impl PromptEffects for FakeEffects {
    fn changes_outside_tools(&self) -> BoxFut<'_, Result<bool, String>> {
        Box::pin(async move {
            self.changes_calls.fetch_add(1, Ordering::SeqCst);
            guard(&self.log).push("changes".to_owned());
            if self.hold_changes.load(Ordering::SeqCst) {
                self.changes_entered.notify_one();
                self.changes_release.notified().await;
            }
            guard(&self.changes).clone()
        })
    }
}

async fn submit(host: &Arc<FakeHost>, effects: &Arc<FakeEffects>, usage: &Arc<Counting>, prompt: Option<&str>) -> Result<PromptOutcome, String> {
    let (host, effects, usage): (Arc<dyn PromptHost>, Arc<dyn PromptEffects>, Arc<dyn UsageSource>) = (host.clone(), effects.clone(), usage.clone());
    tokio::time::timeout(TIMEOUT, prompt_submitted(host, effects, usage, prompt.map(str::to_owned))).await.expect("요청 시작이 제때 끝나지 않았습니다")
}

fn rig() -> (Arc<FakeHost>, Arc<FakeEffects>, Arc<Counting>) {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    (host, effects, Counting::new(Ok(0.0)))
}

fn open_run_of(host: &Arc<FakeHost>) -> Arc<ActiveRun> {
    open_terminal_run(host.as_ref()).expect("열린 실행이 있어야 한다")
}

#[tokio::test]
async fn 글이_아니거나_비면_아무것도_하지_않고_허용한다() {
    let (host, effects, usage) = rig();
    // 한도에 닿은 상태에서도 Node는 `{}`다(분류할 글이 없으면 요청이 아니다. 쓰기 직전 훅이 한도를 따로 막는다)
    *guard(&host.token_limit) = Ok(Some(1.0));
    *guard(&host.tokens) = Some(js_json::parse(r#"{"inputTokens":5,"outputTokens":0,"cacheReadTokens":0,"cacheWriteTokens":0}"#).unwrap());
    for prompt in [None, Some(""), Some("   \n "), Some("\u{feff}  ")] {
        let outcome = submit(&host, &effects, &usage, prompt).await.unwrap();
        assert_eq!(outcome, PromptOutcome::default(), "{prompt:?}");
    }
    assert_eq!(host.label(), None, "빈 요청은 라벨을 세우지 않는다");
    assert!(host.events().is_empty());
    assert_eq!(usage.reads(), 0);
}

#[tokio::test]
async fn 라벨은_판정_앞에서_서고_거절과_슬래시_명령에도_남는다() {
    let (host, effects, usage) = rig();
    // 바쁨(점유만 잡히고 실행은 안 열림)
    let ticket: Ticket = host.state().begin_terminal_run("other").unwrap();
    let busy = submit(&host, &effects, &usage, Some("고쳐 주세요")).await.unwrap();
    assert!(busy.blocked.as_deref().is_some_and(|text| text.contains("앞선 요청을 처리하는 중")), "{busy:?}");
    assert_eq!(host.label().as_deref(), Some("고쳐 주세요"));
    host.state().release(ticket);
    // `/` 명령: 아무것도 하지 않지만 라벨은 남는다. 실행도 열지 않는다
    let slash = submit(&host, &effects, &usage, Some("/model")).await.unwrap();
    assert_eq!(slash, PromptOutcome::default());
    assert_eq!(host.label().as_deref(), Some("/model"));
    assert!(host.runs().current().is_none());
    // 한도 거절에도 남는다
    *guard(&host.token_limit) = Ok(Some(10.0));
    *guard(&host.tokens) = Some(js_json::parse(r#"{"inputTokens":10,"outputTokens":0,"cacheReadTokens":0,"cacheWriteTokens":0}"#).unwrap());
    let limited = submit(&host, &effects, &usage, Some("또 요청")).await.unwrap();
    assert!(limited.blocked.is_some());
    assert_eq!(host.label().as_deref(), Some("또 요청"));
    // 라벨은 판정(사실 읽기) 앞이다: 첫 로그가 라벨이다
    assert_eq!(host.log().first().map(String::as_str), Some("label"));
}

#[tokio::test]
async fn 요청_글은_8000자로_자르되_분류는_자르기_전_원문에서_한다() {
    let (host, effects, usage) = rig();
    let long = format!("[읽기만] {}", "가".repeat(9000));
    let outcome = submit(&host, &effects, &usage, Some(&long)).await.unwrap();
    let run = open_run_of(&host);
    assert!(run.terminal().read_only, "읽기만 표시는 원문에서 읽는다");
    let label = host.label().unwrap();
    assert!(label.ends_with("자 줄임)"), "{}", &label[label.len().saturating_sub(40)..]);
    assert_eq!(label, run.terminal().request);
    assert!(outcome.note.as_deref().is_some_and(|note| note.contains(TERMINAL_READ_ONLY_NOTE)));
    // 자른 글 길이: 8000 코드 단위 + 꼬리
    let tail = format!("… ({}자 줄임)", jangseung_guard::js::utf16_len(long.trim()) - 8000);
    assert!(label.ends_with(&tail), "{tail}");
}

#[tokio::test]
async fn 읽기만_표시는_보이지_않는_글자가_8000자를_넘게_앞서도_원문에서_읽는다() {
    let (host, effects, usage) = rig();
    let long = format!("{}[읽기만] 설명해 주세요", "\u{200b}".repeat(9000));
    submit(&host, &effects, &usage, Some(&long)).await.unwrap();
    let run = open_run_of(&host);
    assert!(run.terminal().read_only, "분류는 자르기 전 원문에서 한다: 자른 글에는 표시가 없다");
    assert!(!run.terminal().request.contains("읽기만"), "실행 이름은 자른 글이다");
}

#[tokio::test]
async fn 새_요청은_실행을_열고_알림_글을_읽기만_다음_확인_선언_변경_허용_순서로_합친다() {
    let (host, effects, usage) = rig();
    guard(&host.notes).extend(["되돌린 변경 알림 하나".to_owned(), "알림 둘".to_owned()]);
    let outcome = submit(&host, &effects, &usage, Some("[읽기만] 설명해 주세요")).await.unwrap();
    assert_eq!(outcome.blocked, None);
    assert_eq!(outcome.note.as_deref(), Some(format!("되돌린 변경 알림 하나\n알림 둘\n{TERMINAL_READ_ONLY_NOTE}").as_str()));
    // 알림은 한 번만 소비한다
    assert!(guard(&host.notes).is_empty());
    let events = host.events();
    assert_eq!(events.iter().map(|event| event["type"].as_str().unwrap()).collect::<Vec<_>>(), ["run_started"]);
    assert_eq!(events[0]["request"], "[읽기만] 설명해 주세요");
    let run = open_run_of(&host);
    assert!(run.terminal().read_only && run.terminal().read_only_fingerprint.is_some() && !run.terminal().opened_by_tool);
    // 사람이 켜 둔 허용을 가져가는 요청: 알림 글 다음에 확인 선언 변경 허용 글(읽기만이면 가져가지 않는다)
    let (host2, effects2, usage2) = rig();
    host2.allow_next.store(true, Ordering::SeqCst);
    guard(&host2.notes).push("알림 하나".to_owned());
    let taken = submit(&host2, &effects2, &usage2, Some("고쳐 주세요")).await.unwrap();
    assert_eq!(taken.note.as_deref(), Some(format!("알림 하나\n{}", terminal_check_changes_note(SPEC_FILE)).as_str()));
    assert!(!host2.allow_next.load(Ordering::SeqCst), "허용은 이 실행이 가져갔다");
    assert!(open_run_of(&host2).terminal().allow_check_changes);
    let (host3, effects3, usage3) = rig();
    host3.allow_next.store(true, Ordering::SeqCst);
    let read_only = submit(&host3, &effects3, &usage3, Some("[읽기만] 읽기만")).await.unwrap();
    assert_eq!(read_only.note.as_deref(), Some(TERMINAL_READ_ONLY_NOTE));
    assert!(host3.allow_next.load(Ordering::SeqCst), "읽기만 요청은 허용을 가져가지 않는다");
    // 요청이 아무 허용도 없으면 글이 없다
    let (host4, effects4, usage4) = rig();
    assert_eq!(submit(&host4, &effects4, &usage4, Some("고쳐 주세요")).await.unwrap(), PromptOutcome::default());
}

#[tokio::test]
async fn 열기가_받지_못하면_거절이고_알림은_소비하지_않는다() {
    let (host, effects, usage) = rig();
    guard(&host.notes).push("남아야 하는 알림".to_owned());
    *guard(&effects.realign) = Err("HEAD가 다릅니다".to_owned());
    let outcome = submit(&host, &effects, &usage, Some("고쳐 주세요")).await.unwrap();
    assert!(outcome.blocked.as_deref().is_some_and(|text| text.contains("스튜디오 밖에서 바꾼 파일") && text.contains("HEAD가 다릅니다")), "{outcome:?}");
    assert_eq!(guard(&host.notes).clone(), ["남아야 하는 알림"], "거절된 요청은 알림을 가져가지 않는다");
    assert!(!host.state().busy(), "점유가 풀렸다");
    // 실험 경로는 Err(막는 답). 내 폴더 방식은 ADR-360부터 열리므로 다른 실험 경로(codex)로 본다
    let (host, effects, usage) = rig();
    guard(&host.facts).backend = "codex".to_owned();
    assert!(submit(&host, &effects, &usage, Some("고쳐 주세요")).await.is_err());
    assert!(host.runs().current().is_none() && !host.state().busy());
}

#[tokio::test]
async fn 토큰_한도에_닿으면_거절하고_읽지_못하면_허용하지_않고_막는다() {
    let (host, effects, usage) = rig();
    *guard(&host.token_limit) = Ok(Some(1500.0));
    *guard(&host.tokens) = Some(js_json::parse(r#"{"inputTokens":1000,"outputTokens":500,"cacheReadTokens":0,"cacheWriteTokens":0}"#).unwrap());
    let outcome = submit(&host, &effects, &usage, Some("고쳐 주세요")).await.unwrap();
    assert_eq!(outcome.blocked.as_deref(), Some("이 세션은 토큰 한도(1.5천)에 도달해 새 요청을 받지 않습니다. 새 세션을 시작해 이어서 작업하세요"));
    assert!(host.runs().current().is_none() && !host.state().busy(), "거절은 실행을 열지 않는다");
    assert_eq!(usage.reads(), 0);
    // 세션 스냅샷의 한도 값을 읽지 못함 → Err(막는 답)
    *guard(&host.token_limit) = Err("세션의 토큰 한도 값을 읽지 못했습니다".to_owned());
    assert!(submit(&host, &effects, &usage, Some("고쳐 주세요")).await.is_err());
    // 사람 한도: 닿음 → 거절, 읽기 실패 → Err, 설정 오류 → Err, 설정 없음 → 열림
    *guard(&host.token_limit) = Ok(None);
    *guard(&host.tokens) = None;
    host.set_env("JANGSEUNG_USER_TOKEN_LIMIT", "100");
    *guard(&usage.total) = Ok(100.0);
    let reached = submit(&host, &effects, &usage, Some("고쳐 주세요")).await.unwrap();
    assert_eq!(reached.blocked.as_deref(), Some("오늘 쓸 수 있는 토큰 한도(100)에 도달해 새 요청을 받지 않습니다. 기간이 바뀐 뒤에 다시 요청하세요"));
    *guard(&usage.total) = Err("tokens.json이 깨졌습니다".to_owned());
    assert!(submit(&host, &effects, &usage, Some("고쳐 주세요")).await.is_err());
    host.set_env("JANGSEUNG_USER_TOKEN_LIMIT", "백");
    assert!(submit(&host, &effects, &usage, Some("고쳐 주세요")).await.is_err());
    host.set_env("JANGSEUNG_USER_TOKEN_LIMIT", "100");
    *guard(&usage.total) = Ok(99.0);
    assert_eq!(submit(&host, &effects, &usage, Some("고쳐 주세요")).await.unwrap().blocked, None);
    assert!(host.runs().current().is_some());
}

#[tokio::test]
async fn 한도는_앞_칸에서_판정이_끝나면_읽지_않는다() {
    // 열린 실행(이어 붙임)·바쁨·슬래시에서는 한도를 읽지 않는다(오류도 나지 않는다)
    let (host, effects, usage) = rig();
    host.set_env("JANGSEUNG_USER_TOKEN_LIMIT", "백");
    assert!(submit(&host, &effects, &usage, Some("/clear")).await.unwrap().blocked.is_none(), "슬래시는 한도를 읽지 않는다");
    let ticket = host.state().begin_terminal_run("other").unwrap();
    assert!(submit(&host, &effects, &usage, Some("고쳐 주세요")).await.unwrap().blocked.is_some(), "바쁨은 한도를 읽지 않는다");
    host.state().release(ticket);
    host.set_env("JANGSEUNG_USER_TOKEN_LIMIT", "100");
    *guard(&usage.total) = Ok(0.0);
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let reads = usage.reads();
    host.set_env("JANGSEUNG_USER_TOKEN_LIMIT", "백");
    submit(&host, &effects, &usage, Some("이어 붙임")).await.unwrap();
    assert_eq!(usage.reads(), reads, "이어 붙임은 한도를 읽지 않는다");
}

// ───────────────────────── 이어 붙임 ─────────────────────────

#[tokio::test]
async fn 이어_붙임은_이벤트와_활동을_남기고_읽기만이_아니면_글을_주지_않는다() {
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    run.terminal().cli_at_input = true;
    run.terminal().stall_notified = true;
    let outcome = submit(&host, &effects, &usage, Some("이어서 말합니다")).await.unwrap();
    assert_eq!(outcome, PromptOutcome::default());
    let events = host.events();
    assert_eq!(events.iter().map(|event| event["type"].as_str().unwrap()).collect::<Vec<_>>(), ["run_started", "terminal_prompt"]);
    let keys: Vec<&str> = events[1].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["type", "runId", "text", "at"]);
    assert_eq!((events[1]["runId"].as_str().unwrap(), events[1]["text"].as_str().unwrap()), (run.id.as_str(), "이어서 말합니다"));
    assert!(!run.terminal().cli_at_input && !run.terminal().stall_notified, "활동 시각을 옮기고 입력창 신호를 거둔다");
    assert_eq!(host.runs().started(), 1, "이어 붙임은 새 실행을 열지 않는다");
    assert_eq!(effects.fingerprint_calls.load(Ordering::SeqCst), 0);
}

/// 지문 읽기가 기다리는 동안 읽기만이 이미 서 있어야 한다(N1)
#[tokio::test]
async fn 이어_붙임에서_읽기만은_지문을_기다리기_전에_먼저_선다() {
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    assert!(!run.terminal().read_only);
    effects.hold_fingerprint.store(true, Ordering::SeqCst);
    let (h, e, u) = (host.clone(), effects.clone(), usage.clone());
    let pending = tokio::spawn(async move { submit(&h, &e, &u, Some("[읽기만] 이제 읽기만")).await });
    tokio::time::timeout(TIMEOUT, effects.fingerprint_entered.notified()).await.expect("지문 읽기에 닿지 못했다");
    assert!(run.terminal().read_only, "기다리는 사이 온 쓰기 훅이 허용되지 않게 읽기만이 먼저 서 있어야 한다");
    assert!(run.terminal().read_only_fingerprint.is_none(), "지문은 아직 없다");
    effects.fingerprint_release.notify_one();
    let outcome = pending.await.unwrap().unwrap();
    assert_eq!(outcome.note.as_deref(), Some(TERMINAL_READ_ONLY_NOTE));
    assert_eq!(run.terminal().read_only_fingerprint.as_deref(), Some("fp-1"));
}

#[tokio::test]
async fn 지문을_읽지_못하면_요청을_막지만_읽기만은_켜진_채_남는다() {
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    *guard(&effects.fingerprint) = Err("git status 실패".to_owned());
    assert!(submit(&host, &effects, &usage, Some("[읽기만] 읽기만")).await.is_err());
    assert!(run.terminal().read_only, "읽기만은 켜진 채 남는다(쓰기가 열리지 않는다)");
    assert!(run.terminal().read_only_fingerprint.is_none(), "지문이 없으면 턴 끝이 확인하지 못한 것으로 닫는다");
}

#[tokio::test]
async fn 먼저_잡은_지문을_지키고_이미_읽기만이면_지문도_변경_목록도_다시_읽지_않는다() {
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("[읽기만] 처음부터 읽기만")).await.unwrap();
    let run = open_run_of(&host);
    assert_eq!(run.terminal().read_only_fingerprint.as_deref(), Some("fp-1"));
    let calls = effects.fingerprint_calls.load(Ordering::SeqCst);
    *guard(&effects.fingerprint) = Ok("fp-2".to_owned());
    submit(&host, &effects, &usage, Some("[읽기만] 또 읽기만")).await.unwrap();
    assert_eq!(effects.fingerprint_calls.load(Ordering::SeqCst), calls, "이미 지문이 있으면 읽지 않는다");
    assert_eq!(effects.changes_calls.load(Ordering::SeqCst), 0, "이미 읽기만이던 실행은 변경 목록을 읽지 않는다");
    assert_eq!(run.terminal().read_only_fingerprint.as_deref(), Some("fp-1"));
    assert!(!run.terminal().read_only_after_work);
    // 지문을 기다리는 사이 다른 요청이 먼저 지문을 세웠으면 그것을 지킨다(나중 값으로 덮지 않는다)
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    effects.hold_fingerprint.store(true, Ordering::SeqCst);
    let (h, e, u) = (host.clone(), effects.clone(), usage.clone());
    let pending = tokio::spawn(async move { submit(&h, &e, &u, Some("[읽기만] 읽기만")).await });
    tokio::time::timeout(TIMEOUT, effects.fingerprint_entered.notified()).await.unwrap();
    run.terminal().read_only_fingerprint = Some("앞서 잡은 지문".to_owned());
    *guard(&effects.fingerprint) = Ok("늦게 잡은 지문".to_owned());
    effects.fingerprint_release.notify_one();
    pending.await.unwrap().unwrap();
    assert_eq!(run.terminal().read_only_fingerprint.as_deref(), Some("앞서 잡은 지문"));
}

#[tokio::test]
async fn 읽기만이_앞선_변경_뒤에_켜졌는지는_변경_목록과_검증_상태로_정하고_읽지_못하면_있는_것으로_본다() {
    // 변경 없음 + 검증 상태 없음 → 표시하지 않는다
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    submit(&host, &effects, &usage, Some("[읽기만] 읽기만")).await.unwrap();
    assert!(!run.terminal().read_only_after_work);
    assert_eq!(effects.changes_calls.load(Ordering::SeqCst), 1);
    // 변경 있음 → 표시
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    *guard(&effects.changes) = Ok(true);
    submit(&host, &effects, &usage, Some("[읽기만] 읽기만")).await.unwrap();
    assert!(run.terminal().read_only_after_work);
    // 변경 목록을 읽지 못함 → 있는 것으로 본다(허용하지 않는다)
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    *guard(&effects.changes) = Err("읽지 못함".to_owned());
    submit(&host, &effects, &usage, Some("[읽기만] 읽기만")).await.unwrap();
    assert!(run.terminal().read_only_after_work, "읽지 못한 변경 목록을 없는 것으로 접으면 안 된다");
    // 변경 없음이어도 검증 상태가 이미 세워졌으면 표시
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    run.ensure_verification(|| async { Ok(verified_for_test().await) }).await.unwrap();
    assert!(run.verification_started());
    submit(&host, &effects, &usage, Some("[읽기만] 읽기만")).await.unwrap();
    assert!(run.terminal().read_only_after_work);
    // 변경 목록을 기다리는 사이 검증 상태가 세워져도 읽는 시점에 본다
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    effects.hold_changes.store(true, Ordering::SeqCst);
    let (h, e, u) = (host.clone(), effects.clone(), usage.clone());
    let pending = tokio::spawn(async move { submit(&h, &e, &u, Some("[읽기만] 읽기만")).await });
    tokio::time::timeout(TIMEOUT, effects.changes_entered.notified()).await.unwrap();
    run.ensure_verification(|| async { Ok(verified_for_test().await) }).await.unwrap();
    effects.changes_release.notify_one();
    pending.await.unwrap().unwrap();
    assert!(run.terminal().read_only_after_work);
}

#[tokio::test]
async fn 기다리는_사이_실행이_닫히면_요청을_막는다() {
    for hold_changes in [false, true] {
        let (host, effects, usage) = rig();
        submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
        let run = open_run_of(&host);
        let (entered, release) = if hold_changes { (&effects.changes_entered, &effects.changes_release) } else { (&effects.fingerprint_entered, &effects.fingerprint_release) };
        if hold_changes {
            effects.hold_changes.store(true, Ordering::SeqCst);
        } else {
            effects.hold_fingerprint.store(true, Ordering::SeqCst);
        }
        let (h, e, u) = (host.clone(), effects.clone(), usage.clone());
        let pending = tokio::spawn(async move { submit(&h, &e, &u, Some("[읽기만] 읽기만")).await });
        tokio::time::timeout(TIMEOUT, entered.notified()).await.unwrap();
        // 기다리는 사이 실행이 닫힌다(점유를 푼다)
        assert!(host.state().release(run.ticket));
        host.runs().clear_if(run.ticket);
        release.notify_one();
        let result = pending.await.unwrap();
        assert!(result.is_err(), "닫힌 실행에 읽기만 표시만 남기고 요청을 보내면 안 된다(hold_changes={hold_changes}): {result:?}");
    }
}

#[tokio::test]
async fn 이어_붙임의_읽기만_글은_이미_읽기만인_실행에도_준다() {
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("[읽기만] 처음부터")).await.unwrap();
    let outcome = submit(&host, &effects, &usage, Some("표시 없는 요청")).await.unwrap();
    assert_eq!(outcome.note.as_deref(), Some(TERMINAL_READ_ONLY_NOTE), "한번 켜진 읽기만은 풀리지 않는다");
    assert!(open_run_of(&host).terminal().read_only);
}

#[tokio::test]
async fn 막는_글을_알아보지_못하면_모르는_거절_글이다() {
    // 한도 글이 비어 있는 거절 결정은 만들 수 없지만, 바쁨 결정에서 글이 없는 경우를 판정 함수가 만들지 않는다는 것을 상수로 고정한다
    assert!(TERMINAL_UNDECIDED_DENY.contains("판정하지 못해"));
    let (host, effects, usage) = rig();
    let _ticket = host.state().begin_terminal_run("other").unwrap();
    let outcome = submit(&host, &effects, &usage, Some("고쳐 주세요")).await.unwrap();
    assert_ne!(outcome.blocked.as_deref(), Some(""));
    assert!(outcome.blocked.is_some());
}

// ═════════════════════════ 진짜 세션 ═════════════════════════

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    bin: PathBuf,
    usage: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin, usage) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"), root.join("usage"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway"), &usage] {
            std::fs::create_dir_all(dir).unwrap();
        }
        common::write_executable(&bin.join("docker"), FAKE_DOCKER);
        common::write_executable(&bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
        let world = World { _temp: temp, root, sessions, home, projects, bin, usage };
        let dir = world.projects.join("demo");
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        world.reset_docker();
        world
    }

    fn env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_DIR".to_owned(), self.projects.to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECT_REGISTRY".to_owned(), self.root.join("registry.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODEL_DEFAULTS_FILE".to_owned(), self.root.join("model-defaults.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODE".to_owned(), "claude-code".to_owned()),
            ("JANGSEUNG_USAGE_DIR".to_owned(), self.usage.to_string_lossy().into_owned()),
        ];
        for (key, value) in extra {
            pairs.retain(|(existing, _)| existing != key);
            pairs.push(((*key).to_owned(), (*value).to_owned()));
        }
        pairs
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
        for entry in std::fs::read_dir(&self.bin).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("n.") {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(self.bin.join("http.port"), "1").unwrap();
    }

    fn answers(&self, answers: &[(&str, &str)]) {
        let dir = self.bin.join("ans");
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, text) in answers {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    fn stored_path(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))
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

async fn start(world: &World, extra_env: &[(&str, &str)]) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(fast_options());
    let app = Arc::new(app);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel::<()>();
    let router = jangseung_server::proxy::engine_router(app.clone(), jangseung_server::proxy::AuthGate::with_env(Env::from_pairs(pairs)));
    tokio::spawn(async move {
        jangseung_server::proxy::serve(listener, router, async {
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
    for _ in 0..400 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

async fn make_session(world: &World, engine: &Engine) -> String {
    world.answers(&[("config.out", "{\"name\":\"x\",\"services\":{\"app\":{}}}")]);
    let made = send(engine, "POST", "/api/sessions", Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", String::from_utf8_lossy(&made.body));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(&id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    world.reset_docker();
    id
}

async fn stop(engine: &Engine, id: &str) {
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", String::from_utf8_lossy(&response.body));
}

struct FakeTerm;

impl PtyHandle for FakeTerm {
    fn write(&self, _data: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
    fn resize(&self, _cols: u16, _rows: u16) -> std::io::Result<()> {
        Ok(())
    }
    fn close(&self) {}
}

struct FakeBackend;

impl TerminalBackend for FakeBackend {
    fn prepare<'a>(&'a self, target: &'a TerminalTarget, _gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async move { Ok(format!("{}-place", target.sandbox_id)) })
    }
    fn open<'a>(&'a self, _place: &'a str, _options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        Box::pin(async move {
            let term: Arc<dyn PtyHandle> = Arc::new(FakeTerm);
            Ok(term)
        })
    }
    fn remove<'a>(&'a self, _sandbox_id: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn reachable<'a>(&'a self, _place: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async { true })
    }
    fn unreachable_message(&self) -> String {
        "닿지 못합니다(시험용)".to_owned()
    }
}

/// 코어에 가짜 터미널을 연다(이 엔진의 열기는 아직 501이라 코어를 직접 부른다)
async fn open_fake(engine: &Engine, id: &str) {
    let target = Arc::new(TerminalTarget { sandbox_id: "sb".to_owned(), root: "/work".to_owned(), ..Default::default() });
    engine.app.terminals().open(id, target, SizeRequest { cols: Some(80.0), rows: Some(24.0) }, Arc::new(FakeBackend), None).await.unwrap();
}

fn input(prompt: &str) -> Value {
    json!({ "prompt": prompt, "session_id": "x" })
}

fn hook_input(value: &Value) -> JsValue {
    js_json::parse(&value.to_string()).unwrap()
}

async fn prompt(engine: &Engine, id: &str, text: &str) -> Result<PromptOutcome, String> {
    let hooks = engine.app.terminal_handlers(id).await.unwrap();
    let body = hook_input(&input(text));
    tokio::time::timeout(Duration::from_secs(60), hooks.prompt(&body)).await.expect("요청 시작이 60초 안에 끝나지 않았습니다")
}

async fn host_of(engine: &Engine, id: &str) -> jangseung_server::engine::terminal_run::EngineRunHost {
    engine.app.terminal_run_host(id).await.unwrap()
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").current_dir(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_SYSTEM", "/dev/null").output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn photo_prompt(photo: &str) -> (Value, Value) {
    let photo: Value = serde_json::from_str(photo).unwrap();
    let exchange = photo["http"].as_array().unwrap().iter().find(|exchange| exchange["path"] == "/prompt").unwrap_or_else(|| panic!("사진에 /prompt가 없다"));
    (exchange["body"]["input"].clone(), exchange["body"]["output"].clone())
}

fn route(name: &str) -> usize {
    HOOK_ROUTES.iter().position(|route| *route == name).unwrap()
}

#[tokio::test]
async fn 진짜_세션에서_새_요청은_실행을_열고_node가_낸_사진의_입력_출력과_같다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    // 사진의 `/prompt` 입력은 Node가 받은 그대로이고, 관문을 지난 훅 응답이 사진의 출력과 글자까지 같다.
    // 일반 요청은 아무 글도 덧붙이지 않고(`{}`), 읽기만 요청은 읽기만 글을 `additionalContext`로 덧붙인다
    open_fake(&engine, &id).await;
    assert!(!engine.app.terminals().cli_alive(&id));
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&id).await.unwrap();
    let host = host_of(&engine, &id).await;
    for (photo, expect_note) in [(PASS_PHOTO, false), (READ_ONLY_PHOTO, true)] {
        let (stored_input, stored_output) = photo_prompt(photo);
        let response = dispatch(&handlers, route("/prompt"), stored_input.to_string().as_bytes()).await;
        assert_eq!(response.status, 200);
        let answered: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(answered, stored_output, "Node가 낸 훅 응답과 다르다");
        let run = open_terminal_run(&host).expect("실행이 열려야 한다");
        assert_eq!(run.terminal().read_only, expect_note);
        assert_eq!(run.terminal().request, stored_input["prompt"].as_str().unwrap());
        assert!(engine.app.terminals().cli_alive(&id), "요청을 보냈다는 것은 CLI가 떠 있다는 뜻이다");
        assert!(jangseung_server::engine::terminal_run::release_ticket(&host, run.ticket));
        host.runs().clear_if(run.ticket);
    }
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 진짜_세션에서_이어_붙임과_읽기만_전환은_진짜_작업_복사본의_지문을_쓴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let first = prompt(&engine, &id, "hello.txt를 고쳐 주세요").await.unwrap();
    assert_eq!(first, PromptOutcome::default());
    let host = host_of(&engine, &id).await;
    let run = open_terminal_run(&host).unwrap();
    // 도구를 거치지 않은 변경이 있는 채 읽기만으로 바뀐다
    std::fs::write(world.work_dir(&id).join("app/readme.txt"), "몰래 바꿈\n").unwrap();
    let second = prompt(&engine, &id, "[읽기만] 지금 상태를 설명해 주세요").await.unwrap();
    assert_eq!(second.note.as_deref(), Some(TERMINAL_READ_ONLY_NOTE));
    {
        let state = run.terminal();
        assert!(state.read_only && state.read_only_after_work, "앞선 변경이 있는 실행에 이어 켜졌다");
        let fingerprint = state.read_only_fingerprint.clone().expect("지문");
        assert!(fingerprint.contains("app/readme.txt "), "{fingerprint}");
    }
    // 이어 붙임은 새 실행을 열지 않는다
    assert_eq!(host.runs().started(), 1);
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 진짜_세션에서_지문을_읽지_못하면_읽기만_요청은_열리지_않고_막는_답이_된다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let work = world.work_dir(&id);
    // 저장소 설정에 필터를 걸어 변경 읽기가 멈추게 한다(읽지 못한 지문은 허용이 아니다). HEAD·브랜치 읽기(Git 맞추기)는 통과한다
    let config = work.join(".git/config");
    let original = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{original}[filter \"evil\"]\n\tclean = touch /tmp/b-studio-should-not-run\n")).unwrap();
    let outcome = prompt(&engine, &id, "[읽기만] 읽기만").await;
    let plain = prompt(&engine, &id, "일반 요청").await;
    std::fs::write(&config, original).unwrap();
    assert!(outcome.is_err(), "읽기만 요청은 지문을 못 읽으면 Err다: {outcome:?}");
    assert_eq!(plain, Ok(PromptOutcome::default()), "일반 요청은 지문을 읽지 않는다");
    assert!(!std::path::Path::new("/tmp/b-studio-should-not-run").exists());
    let host = host_of(&engine, &id).await;
    let run = open_terminal_run(&host).expect("일반 요청은 열렸고 읽기만 요청은 열리지 않았다");
    assert!(!run.terminal().read_only);
    assert!(jangseung_server::engine::terminal_run::release_ticket(&host, run.ticket));
    host.runs().clear_if(run.ticket);
    // 저장소 자체를 읽지 못하면 Git 맞추기가 먼저 막고 요청은 거절이다(열리지 않는다)
    let moved = world.root.join("moved-git");
    std::fs::rename(work.join(".git"), &moved).unwrap();
    let outcome = prompt(&engine, &id, "[읽기만] 읽기만").await;
    std::fs::rename(&moved, work.join(".git")).unwrap();
    let blocked = outcome.expect("거절 글이거나 Err");
    assert!(blocked.blocked.is_some(), "{blocked:?}");
    assert!(open_terminal_run(&host).is_none(), "열린 실행이 남지 않는다");
    assert!(!host.state().busy(), "점유가 풀렸다");
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 진짜_세션에서_턴_사이에_끼운_커밋은_풀어_변경으로_남기고_연다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let work = world.work_dir(&id);
    let first = git(&work, &["rev-parse", "HEAD"]).trim().to_owned();
    std::fs::write(work.join("app/extra.txt"), "끼워 넣음\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["-c", "user.name=x", "-c", "user.email=x@example.invalid", "commit", "-m", "끼워 넣은 커밋", "--no-verify"]);
    let outcome = prompt(&engine, &id, "고쳐 주세요").await.unwrap();
    // 맞추기가 커밋을 풀어 변경으로 돌리고(H6e-4) 알린 뒤 연다
    assert_eq!(outcome.blocked, None, "{outcome:?}");
    assert!(outcome.note.as_deref().is_some_and(|note| note.contains("커밋 1개가 있어 풀었습니다") && note.contains("터미널에서 git commit 하지 마세요")), "{outcome:?}");
    assert_eq!(git(&work, &["rev-parse", "HEAD"]).trim(), first, "HEAD는 기억한 체크포인트로 돌아왔다");
    assert_eq!(std::fs::read_to_string(work.join("app/extra.txt")).unwrap(), "끼워 넣음\n", "내용은 변경으로 남는다");
    assert!(git(&work, &["diff", "--cached", "--name-only"]).contains("app/extra.txt"), "스테이징에 남는다");
    let host = host_of(&engine, &id).await;
    assert!(open_terminal_run(&host).is_some(), "실행이 열렸다");
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 진짜_세션에서_기억한_체크포인트를_되돌리지_못하면_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let work = world.work_dir(&id);
    std::fs::write(work.join("app/extra.txt"), "끼워 넣음\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["-c", "user.name=x", "-c", "user.email=x@example.invalid", "commit", "-m", "끼워 넣은 커밋", "--no-verify"]);
    let head = git(&work, &["rev-parse", "HEAD"]).trim().to_owned();
    // 기억을 저장소에 없는 체크포인트로 어긋나게 한다: 풀지도 되돌리지도 못한다
    let (boot, shared) = engine.app.live_session(&id).unwrap();
    boot.remember_git(&shared, &id, Some(&head), Some("main"), Some(&"a".repeat(40)));
    let result = prompt(&engine, &id, "고쳐 주세요").await;
    let blocked = match result {
        Ok(outcome) => outcome.blocked.clone().unwrap_or_else(|| panic!("거절이어야 한다: {outcome:?}")),
        Err(error) => error,
    };
    assert!(blocked.contains("되돌리지 못했습니다"), "{blocked}");
    assert_eq!(git(&work, &["rev-parse", "HEAD"]).trim(), head, "HEAD를 옮기지 않았다");
    let host = host_of(&engine, &id).await;
    assert!(open_terminal_run(&host).is_none() && !host.state().busy());
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 진짜_세션에서_사람별_한도는_환경_스냅샷의_이름_목록과_사용량_파일로_판정한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 한도 설정은 엔진 환경(`Env`)에 있다. 이 이름들이 목록에 없었다면 한도는 조용히 꺼진다
    let engine = start(&world, &[("JANGSEUNG_USER_TOKEN_LIMIT", "100")]).await;
    let id = make_session(&world, &engine).await;
    let host = host_of(&engine, &id).await;
    let owner = host.owner().expect("세션의 주인");
    let (year, month, day) = local_date(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64).unwrap();
    let write_usage = |used: u64| {
        let file = json!({ "version": 1, "periods": { period_key(UsageWindow::Day, year, month, day): { owner.clone(): { "inputTokens": used, "outputTokens": 0, "cacheReadTokens": 0, "cacheWriteTokens": 0 } } } });
        std::fs::write(world.usage.join("tokens.json"), file.to_string()).unwrap();
    };
    // 파일이 없다 = 쓴 사람이 없다 → 열린다
    let opened = prompt(&engine, &id, "첫 요청").await.unwrap();
    assert_eq!(opened, PromptOutcome::default());
    let run = open_terminal_run(&host).unwrap();
    assert!(jangseung_server::engine::terminal_run::release_ticket(&host, run.ticket));
    host.runs().clear_if(run.ticket);
    // 한도에 닿음 → 거절
    write_usage(100);
    let blocked = prompt(&engine, &id, "또 요청").await.unwrap();
    assert_eq!(blocked.blocked.as_deref(), Some("오늘 쓸 수 있는 토큰 한도(100)에 도달해 새 요청을 받지 않습니다. 기간이 바뀐 뒤에 다시 요청하세요"));
    assert!(open_terminal_run(&host).is_none() && !host.state().busy());
    // 한도 아래 → 열림
    write_usage(99);
    assert_eq!(prompt(&engine, &id, "또 요청").await.unwrap().blocked, None);
    let run = open_terminal_run(&host).unwrap();
    assert!(jangseung_server::engine::terminal_run::release_ticket(&host, run.ticket));
    host.runs().clear_if(run.ticket);
    // 파일을 읽지 못함 → 허용이 아니라 Err(막는 답)
    std::fs::write(world.usage.join("tokens.json"), "{깨진 파일").unwrap();
    assert!(prompt(&engine, &id, "또 요청").await.is_err());
    assert!(open_terminal_run(&host).is_none() && !host.state().busy());
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 진짜_세션에서_세션_한도는_스냅샷에서_읽는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_SESSION_TOKEN_LIMIT", "1500")]).await;
    let id = make_session(&world, &engine).await;
    let host = host_of(&engine, &id).await;
    assert_eq!(host.session_token_limit(), Ok(Some(1500.0)));
    assert_eq!(total_tokens(host.tokens().as_ref()), 0.0);
    // 아직 쓴 토큰이 없어 열린다. 한도에 닿은 글은 가짜 호스트 시험이 본다(이 엔진에는 세션 토큰을 올리는 길이 아직 없다)
    assert_eq!(prompt(&engine, &id, "고쳐 주세요").await, Ok(PromptOutcome::default()));
    let run = open_terminal_run(&host).unwrap();
    assert!(jangseung_server::engine::terminal_run::release_ticket(&host, run.ticket));
    host.runs().clear_if(run.ticket);
    stop(&engine, &id).await;
    let other = start(&world, &[]).await;
    let id = make_session(&world, &other).await;
    assert_eq!(host_of(&other, &id).await.session_token_limit(), Ok(None));
    stop(&other, &id).await;
}

#[tokio::test]
async fn 진짜_세션에서_한도_설정이_틀리면_허용하지_않고_막는_답이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_USER_TOKEN_LIMIT", "백")]).await;
    let id = make_session(&world, &engine).await;
    assert!(prompt(&engine, &id, "고쳐 주세요").await.is_err());
    let host = host_of(&engine, &id).await;
    assert!(open_terminal_run(&host).is_none() && !host.state().busy());
    stop(&engine, &id).await;
}

#[tokio::test]
async fn 진짜_세션에서_멈췄거나_없는_세션이면_막고_감시_등록부가_없으면_위반으로_적는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    // 감시 등록부가 이어지지 않았다 = 감시를 읽을 수 없다: 실행은 열리되 위반이 적혀 턴 끝이 실패로 닫는다
    prompt(&engine, &id, "고쳐 주세요").await.unwrap();
    let host = host_of(&engine, &id).await;
    let run = open_terminal_run(&host).unwrap();
    assert!(run.terminal().violation.as_deref().is_some_and(|text| text.contains("감시")), "{:?}", run.terminal().violation);
    // 감시 등록부를 이었어도 이 세션의 감시가 등록돼 있지 않으면 읽을 수 없는 것이다: 위반으로 적는다(턴 끝 `verify_watch`와 같은 규칙, #1803. Node는 감시하지 않는 터미널로 읽는다)
    assert!(jangseung_server::engine::terminal_run::release_ticket(&host, run.ticket));
    host.runs().clear_if(run.ticket);
    let registry = Arc::new(jangseung_server::engine::terminal_watch::WatchRegistry::default());
    let hooks = engine.app.terminal_handlers(&id).await.unwrap();
    let hooks = Arc::try_unwrap(hooks).ok().expect("처리기가 하나뿐이다").with_watches(registry);
    hooks.prompt(&hook_input(&input("다시 고쳐 주세요"))).await.unwrap();
    let run = open_terminal_run(&host).unwrap();
    assert_eq!(run.terminal().violation.as_deref(), Some(jangseung_server::engine::turn_front::WATCH_MISSING));
    assert!(jangseung_server::engine::terminal_run::release_ticket(&host, run.ticket));
    host.runs().clear_if(run.ticket);
    // 멈춘 세션·없는 세션
    stop(&engine, &id).await;
    assert!(prompt(&engine, &id, "고쳐 주세요").await.is_err());
    let hooks = engine.app.terminal_handlers("nope").await.unwrap();
    assert!(hooks.prompt(&hook_input(&input("고쳐 주세요"))).await.is_err());
    // 처리기가 Err를 내면 관문이 막는 답을 낸다: 스스로 허용으로 답하는 길이 없다
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&id).await.unwrap();
    let response = dispatch(&handlers, route("/prompt"), input("고쳐 주세요").to_string().as_bytes()).await;
    let answered: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!((response.status, answered["decision"].as_str(), answered["reason"].as_str()), (200, Some("block"), Some(FAILED_BLOCK)));
}

#[tokio::test]
async fn 훅_연결이_끊겨_처리기_future를_버려도_열기는_끝까지_돈다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine).await;
    let hooks = engine.app.terminal_handlers(&id).await.unwrap();
    let body = hook_input(&input("[읽기만] 읽기만"));
    {
        // 한 번 돌려 처리를 띄운 뒤(첫 poll이 `tokio::spawn`까지 간다) 버린다
        let mut future = Box::pin(hooks.prompt(&body));
        std::future::poll_fn(|cx| {
            let _ = std::future::Future::poll(future.as_mut(), cx);
            std::task::Poll::Ready(())
        })
        .await;
    }
    let host = host_of(&engine, &id).await;
    wait_until("버려진 요청의 실행이 열림", || open_terminal_run(&host).is_some()).await;
    let run = open_terminal_run(&host).unwrap();
    assert!(run.terminal().read_only && run.terminal().read_only_fingerprint.is_some());
    stop(&engine, &id).await;
}

#[test]
fn 환경_스냅샷에_한도_이름이_있다() {
    // `Env::from_process`는 목록의 이름만 담는다. 목록에서 이름이 빠지면 값이 늘 없음으로 읽혀 한도가 꺼진다: 이 시험이 이름을 고정한다(`auth.rs`의 단위 시험과 둘이 본다)
    std::env::set_var("JANGSEUNG_USER_TOKEN_LIMIT", "77");
    std::env::set_var("JANGSEUNG_USER_TOKEN_WINDOW", "month");
    std::env::set_var("JANGSEUNG_USAGE_DIR", "/tmp/b-studio-prompt-env-check");
    let env = Env::from_process();
    for (name, value) in [("JANGSEUNG_USER_TOKEN_LIMIT", "77"), ("JANGSEUNG_USER_TOKEN_WINDOW", "month"), ("JANGSEUNG_USAGE_DIR", "/tmp/b-studio-prompt-env-check")] {
        assert_eq!(env.get(name), Some(value), "{name}");
        std::env::remove_var(name);
    }
}

// ───────────────────────── 정체 감시(T7a, #1933) ─────────────────────────

/// 한 회차를 돌리고 (이어 가는가, 터미널 경고 줄들)을 돌려준다
fn tick(host: &Arc<FakeHost>, stall_ms: u64, attention: bool) -> (bool, Vec<String>) {
    tick_with(host, stall_ms, attention, &NoStallTerminal)
}

fn tick_with(host: &Arc<FakeHost>, stall_ms: u64, attention: bool, terminal: &dyn StallTerminal) -> (bool, Vec<String>) {
    let warned = Mutex::new(Vec::new());
    let warn = |message: &str| guard(&warned).push(message.to_owned());
    let going = stall_tick(host.as_ref(), stall_ms, attention, &warn, terminal);
    let lines = guard(&warned).clone();
    (going, lines)
}

fn stall_warnings(host: &Arc<FakeHost>) -> Vec<String> {
    host.events().iter().filter(|event| event["type"] == "agent" && event["event"]["type"] == "warning").map(|event| event["event"]["message"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn 정체_감시는_열린_실행이_없으면_멈추고_아무것도_알리지_않는다() {
    let (host, _effects, _usage) = rig();
    assert_eq!(tick(&host, 1_000, false), (false, vec![]));
    assert!(host.events().is_empty());
}

#[tokio::test]
async fn 정체_시간_전에는_알리지_않고_넘으면_기록과_터미널에_한_번만_알리며_움직이면_다시_알린다() {
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    let now = host.now_ms();
    run.terminal().last_activity_ms = now - 999;
    assert_eq!(tick(&host, 1_000, false), (true, vec![]), "정체 시간 전이다");
    run.terminal().last_activity_ms = now - 1_000;
    let message = terminal_stall_message(1_000.0);
    assert_eq!(tick(&host, 1_000, false), (true, vec![message.clone()]));
    let warnings = stall_warnings(&host);
    assert_eq!(warnings, [message.clone()]);
    let event = host.events().into_iter().find(|event| event["type"] == "agent").unwrap();
    assert_eq!(event["runId"].as_str(), Some(run.id.as_str()));
    assert!(run.terminal().stall_notified);
    assert_eq!(tick(&host, 1_000, false), (true, vec![]), "한 번 알린 실행은 움직이기 전까지 다시 알리지 않는다");
    note_terminal_activity(host.as_ref(), &run);
    assert_eq!(tick(&host, 1_000, false), (true, vec![]), "방금 움직였다");
    run.terminal().last_activity_ms = now - 5_000;
    assert_eq!(tick(&host, 1_000, false).1, vec![message.clone()], "움직인 뒤 다시 멈추면 다시 알린다");
    assert_eq!(stall_warnings(&host).len(), 2);
}

#[tokio::test]
async fn 재촉을_켜도_입력창을_읽지_못하면_시도만_세고_알리기만_한다() {
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    {
        let mut state = run.terminal();
        state.stall_nudge_max = 2;
        state.cli_at_input = true;
        state.last_activity_ms = host.now_ms() - 10_000;
    }
    let (going, lines) = tick(&host, 1_000, false);
    assert!(going);
    assert_eq!(lines, [terminal_stall_message(1_000.0)], "글을 쓰지 않고 알린다");
    assert_eq!(run.terminal().stall_nudges_sent, 1, "같은 시도를 되풀이하지 않게 센다");
    assert!(run.terminal().stall_notified);
}

/// 입력창을 읽는 가짜 터미널: 쓴 글을 모은다
struct FakeStall {
    empty: bool,
    attention: bool,
    writes: Mutex<Vec<String>>,
    fail_write: bool,
}

impl FakeStall {
    fn new(empty: bool) -> Self {
        FakeStall { empty, attention: false, writes: Mutex::new(Vec::new()), fail_write: false }
    }
    fn written(&self) -> Vec<String> {
        guard(&self.writes).clone()
    }
}

impl StallTerminal for FakeStall {
    fn input_is_empty(&self) -> bool {
        self.empty
    }
    fn attention_now(&self) -> bool {
        self.attention
    }
    fn write(&self, data: &str) -> bool {
        guard(&self.writes).push(data.to_owned());
        !self.fail_write
    }
}

async fn nudge_ready() -> (Arc<FakeHost>, Arc<ActiveRun>) {
    let (host, effects, usage) = rig();
    submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
    let run = open_run_of(&host);
    {
        let mut state = run.terminal();
        state.stall_nudge_max = 2;
        state.cli_at_input = true;
        state.last_activity_ms = host.now_ms() - 10_000;
    }
    (host, run)
}

#[tokio::test]
async fn 입력창이_비어_있다고_읽히면_재촉_글을_붙여_넣고_엔터를_보내며_알림_대신_재촉_기록을_남긴다() {
    let (host, run) = nudge_ready().await;
    let terminal = FakeStall::new(true);
    let (going, lines) = tick_with(&host, 1_000, false, &terminal);
    assert!(going);
    assert_eq!(terminal.written(), ["\u{1b}[200~멈춘 것 같습니다. 진행 상황을 확인하고 이어서 하거나, 막혔으면 이유를 알려 주세요.\u{1b}[201~".to_owned(), "\r".to_owned()]);
    assert_eq!(lines.len(), 1, "터미널 경고 줄은 재촉을 보냈다는 글 하나다");
    assert!(lines[0].starts_with("정체가 이어져 CLI에 재촉 글을 보냈습니다(") && lines[0].contains("1/2): 멈춘 것 같습니다."), "{}", lines[0]);
    assert!(!run.terminal().stall_notified, "알림이 아니라 재촉이다");
    assert_eq!(run.terminal().stall_nudges_sent, 1);
    assert_eq!(stall_warnings(&host), lines);
    // 바로 뒤 회차는 정체 시간만큼 더 기다린다
    assert_eq!(tick_with(&host, 1_000, false, &terminal), (true, vec![]));
    assert_eq!(terminal.written().len(), 2);
}

#[tokio::test]
async fn 입력창이_비지_않았거나_모르면_재촉을_쓰지_않고_알리기만_한다() {
    let (host, run) = nudge_ready().await;
    let terminal = FakeStall::new(false);
    let (_, lines) = tick_with(&host, 1_000, false, &terminal);
    assert_eq!(lines, [terminal_stall_message(1_000.0)]);
    assert!(terminal.written().is_empty(), "입력창이 비어 있다고 읽히지 않으면 글을 쓰지 않는다");
    assert_eq!(run.terminal().stall_nudges_sent, 1);
    assert!(run.terminal().stall_notified);
}

#[tokio::test]
async fn 읽는_사이_사람의_창이_뜨거나_입력창_신호가_사라졌으면_쓰지_않는다() {
    for case in ["attention", "human_prompt", "not_at_input"] {
        let (host, run) = nudge_ready().await;
        let mut terminal = FakeStall::new(true);
        match case {
            "attention" => terminal.attention = true,
            "human_prompt" => run.terminal().human_prompt_at = Some(host.now_ms()),
            _ => run.terminal().cli_at_input = false,
        }
        let (_, lines) = tick_with(&host, 1_000, false, &terminal);
        assert!(terminal.written().is_empty(), "{case}");
        if case == "attention" {
            assert_eq!(lines, [terminal_stall_message(1_000.0)], "{case}");
        }
    }
}

#[tokio::test]
async fn 재촉_쓰기가_실패하면_알리기만_한다() {
    let (host, run) = nudge_ready().await;
    let mut terminal = FakeStall::new(true);
    terminal.fail_write = true;
    let (_, lines) = tick_with(&host, 1_000, false, &terminal);
    assert_eq!(lines, [terminal_stall_message(1_000.0)]);
    assert_eq!(terminal.written().len(), 1, "첫 쓰기가 실패하면 Enter를 보내지 않는다");
    assert_eq!(run.terminal().stall_nudges_sent, 1);
}

#[tokio::test]
async fn 사람_차례면_재촉_시도도_세지_않고_알리기만_한다() {
    for (attention, prompt_open) in [(true, false), (false, true)] {
        let (host, effects, usage) = rig();
        submit(&host, &effects, &usage, Some("첫 요청")).await.unwrap();
        let run = open_run_of(&host);
        {
            let mut state = run.terminal();
            state.stall_nudge_max = 2;
            state.cli_at_input = true;
            state.last_activity_ms = host.now_ms() - 10_000;
            if prompt_open {
                state.human_prompt_at = Some(host.now_ms());
            }
        }
        assert_eq!(tick(&host, 1_000, attention).1.len(), 1);
        assert_eq!(run.terminal().stall_nudges_sent, 0, "사람 차례(attention={attention}, 창={prompt_open})는 재촉 대상이 아니다");
    }
}

#[test]
fn 사람_차례_표시는_입력_대기가_아닌_것만이고_종류를_모르면_사람_차례다() {
    let snapshot = |attention: Option<&str>| js_json::parse(&match attention { Some(body) => format!("{{\"terminalAttention\":{body}}}"), None => "{}".to_owned() }).unwrap();
    assert!(!stall_attention_of(&snapshot(None)));
    assert!(!stall_attention_of(&snapshot(Some(r#"{"kind":"idle_prompt"}"#))), "입력 대기는 재촉이 겨냥하는 상태다");
    assert!(stall_attention_of(&snapshot(Some(r#"{"kind":"permission_prompt"}"#))));
    assert!(stall_attention_of(&snapshot(Some(r#"{"message":"종류 없음"}"#))), "모르는 표시는 사람 차례로 본다");
}

/// 터미널 통로에서 다음 경고 줄을 기다린다
async fn next_warning(messages: &mut tokio::sync::mpsc::UnboundedReceiver<TerminalMessage>, what: &str) -> String {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(message) = messages.recv().await {
            if let TerminalMessage::Warning { message } = message {
                return message;
            }
        }
        panic!("터미널 통로가 닫혔다");
    })
    .await
    .unwrap_or_else(|_| panic!("{what}: 정체 알림이 10초 안에 오지 않았다"))
}

#[tokio::test]
async fn 진짜_세션에서_감시는_움직인_뒤_다시_알리고_실행이_닫혀_멈춘_뒤에도_새_실행에서_다시_뜬다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_TERMINAL_STALL_SECONDS", "1")]).await;
    let id = make_session(&world, &engine).await;
    open_fake(&engine, &id).await;
    let (_subscription, mut messages) = engine.app.terminals().subscribe_channel(&id);
    prompt(&engine, &id, "hello.txt를 고쳐 주세요").await.unwrap();
    let host = host_of(&engine, &id).await;
    let run = open_terminal_run(&host).expect("실행이 열려야 한다");
    let expected = terminal_stall_message(1_000.0);
    assert_eq!(next_warning(&mut messages, "첫 정체").await, expected);
    assert!(run.terminal().stall_notified);
    // 움직이면(훅이 오면) 다음 정체를 다시 알린다: 감시는 알린 뒤에도 돈다
    note_terminal_activity(&host, &run);
    assert_eq!(next_warning(&mut messages, "움직인 뒤 다시 멈춤").await, expected);
    // 실행을 닫으면 다음 회차에 감시가 멈춘다. 새 실행을 열면 감시가 다시 떠서 알린다
    assert!(release_ticket(&host, run.ticket));
    host.runs().clear_if(run.ticket);
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    while messages.try_recv().is_ok() {}
    prompt(&engine, &id, "다음 요청").await.unwrap();
    assert!(open_terminal_run(&host).is_some_and(|next| !Arc::ptr_eq(&next, &run)), "새 실행이 열려야 한다");
    assert_eq!(next_warning(&mut messages, "새 실행").await, expected);
    stop(&engine, &id).await;
}
