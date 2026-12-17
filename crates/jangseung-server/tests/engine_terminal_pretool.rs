//! 터미널 쓰기 직전 처리기(`engine/terminal_pretool.rs`, `TerminalHooks::pre_tool`, H5, ADR-288, #1625)를 본다. 열기(`terminal_route`의 501)는 그대로라 어디에도 잇지 않았고, 시험이 처리기를 직접 부른다.
//!
//! 층 셋
//! - 순수 조각: 도구 입력에서 바꿀 파일 꺼내기, 작업 복사본 기준 상대 경로. 값은 `session-terminal-classify.ts`·`sessions.ts`를 읽어 적었다(진짜 TS를 돌려 견주지 않았다).
//! - 가짜 호스트·가짜 효과(`pre_tool_decision`): 거절 갈래 표, 순서, 최종 허용이 마지막 기다림 뒤의 한 번인 것, 기준 실패·패닉·취소, 동시에 오는 두 쓰기 훅, 한도 읽기 실패. 수명 코어(`SessionState`)는 진짜다.
//! - 진짜 세션(가짜 docker, `EngineApp::terminal_handlers(id)`): 기준 사진(`terminal-pass-checkpoint`·`terminal-sandbox-boot-fails-denies-write`·`terminal-policy-violation-boot`·`terminal-read-only-denies-writes`)의
//!   `/pre-tool` 입력을 관문 라우트로 넣고 출력을 견준다. HEAD가 옮겨진 채 도구가 실행을 여는 길, 훅 연결이 끊겨도 끝까지 도는 것.
//! 모든 폴더는 임시 폴더다. docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다. 기다리는 곳에는 모두 상한이 있고 순서는 sleep이 아니라 신호로 강제한다.
mod common;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_io::change_tracker::{ChangeTracker, Fingerprinter, PendingFiles, TrackerOptions};
use jangseung_io::container_verify::Cancel;
use jangseung_io::gate_state::{Gate, GateOptions};
use jangseung_io::workspace_state::Workspace;
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_gateway::{dispatch, GatewayHandlers, PreToolOutcome, HOOK_ROUTES};
use jangseung_server::engine::terminal_pretool::{pre_tool_decision, terminal_relative_path, tool_file_paths, PreToolEffects, PreToolHost, PreToolInput};
use jangseung_server::engine::terminal_prompt::{PromptEffects, PromptHost, UsageSource};
use jangseung_server::engine::terminal_run::{begin_terminal_run, open_terminal_run, ActiveRun, BeginOptions, Begun, EligibilityFacts, RunEffects, RunHost, RunSlot};
use jangseung_server::engine::terminal_verification::{BootFailure, Verification, VerificationError};
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use jangseung_session::outcome::FinishedStatus;
use jangseung_session::status::{SessionState, SessionStatus};
use jangseung_session::terminal::CloseKind;
use jangseung_session::terminal_text::{terminal_read_only_deny, TERMINAL_RUN_CLOSED_DENY, TERMINAL_UNDECIDED_TOOL_DENY, TERMINAL_USAGE_SILENT_DENY, TERMINAL_USAGE_UNREADABLE_DENY};
use common::{raw_request, RawResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Notify};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const TIMEOUT: Duration = Duration::from_secs(30);
const PASS_PHOTO: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/terminal-pass-checkpoint.json");
const BOOT_FAILS_PHOTO: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/terminal-sandbox-boot-fails-denies-write.json");
const POLICY_PHOTO: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/terminal-policy-violation-boot.json");
const READ_ONLY_PHOTO: &str = include_str!("../../../apps/studio/server/baseline/__baselines__/terminal-read-only-denies-writes.json");
const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");

fn guard<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn js(value: &Value) -> JsValue {
    js_json::parse(&value.to_string()).unwrap()
}

// ═════════════════════════ 순수 조각 ═════════════════════════

fn paths(tool: &str, input: Value) -> Option<Vec<String>> {
    tool_file_paths(tool, Some(&js(&input)))
}

fn strings(items: &[&str]) -> Option<Vec<String>> {
    Some(items.iter().map(|item| (*item).to_owned()).collect())
}

#[test]
fn 바꿀_파일은_file_path_다음_notebook_path의_첫_글이고_없으면_빈_목록이다() {
    assert_eq!(paths("Write", json!({"file_path": "/w/a.txt", "content": "x"})), strings(&["/w/a.txt"]));
    assert_eq!(paths("NotebookEdit", json!({"notebook_path": "/w/n.ipynb"})), strings(&["/w/n.ipynb"]));
    // 둘 다 있으면 file_path가 먼저고 하나만 낸다
    assert_eq!(paths("Edit", json!({"notebook_path": "/w/n", "file_path": "/w/f"})), strings(&["/w/f"]));
    // 공백뿐인 값은 건너뛴다(앞뒤 공백은 그대로 둔다)
    assert_eq!(paths("Edit", json!({"file_path": "  ", "notebook_path": " /w/n "})), strings(&[" /w/n "]));
    // 경로가 없는 도구·글이 아닌 값은 빈 목록이다(셸 도구)
    assert_eq!(paths("Bash", json!({"command": "rm -rf x"})), strings(&[]));
    assert_eq!(paths("Write", json!({"file_path": 7})), strings(&[]));
    // 다른 이름의 열쇠(`path`·`filePath`)는 claude 갈래에서 읽지 않는다(Node의 claude 갈래가 그렇다)
    assert_eq!(paths("Write", json!({"path": "/w/a", "filePath": "/w/b"})), strings(&[]));
    // 객체가 아닌 입력은 빈 목록이다
    for bad in [json!(null), json!("글"), json!(3), json!(["/w/a"])] {
        assert_eq!(paths("Write", bad), strings(&[]));
    }
    assert_eq!(tool_file_paths("Write", None), strings(&[]));
}

#[test]
fn 패치_도구는_본문을_엄격하게_읽고_알아보지_못하면_모른다() {
    let patch = |body: &str| paths("apply_patch", json!({"command": body}));
    assert_eq!(patch("*** Begin Patch\n*** Update File: a.txt\n@@\n-x\n+y\n*** Add File: b/c.txt\n+z\n*** End Patch"), strings(&["a.txt", "b/c.txt"]));
    assert_eq!(patch("  *** Delete File:  d.txt  \r\n*** Move to: e.txt\r\n"), strings(&["d.txt", "e.txt"]));
    // 경로가 하나도 없거나 빈 머리글이나 아는 줄이 아닌 `***` 줄이 있으면 모른다(허용 목록을 열지 않는다)
    for bad in ["", "*** Begin Patch\n*** End Patch", "*** Update File: \n", "*** Update File: a\n*** Rename File: a -> b\n", "*** Update File: a\u{2028}b\n", "***x"] {
        assert_eq!(patch(bad), None, "{bad:?}");
    }
    // 본문이 글이 아니거나 `command`가 없으면 모른다. 객체가 아닌 입력도 모른다
    assert_eq!(paths("patch", json!({"command": 3})), None);
    assert_eq!(paths("patch", json!({})), None);
    assert_eq!(paths("patch", json!("글")), None);
    assert_eq!(tool_file_paths("apply_patch", None), None);
}

#[test]
fn 상대_경로는_작업_복사본_기준이고_밖이면_없다() {
    let root = "/s/demo-1";
    assert_eq!(terminal_relative_path("/s/demo-1/app/a.txt", root).as_deref(), Some("app/a.txt"));
    assert_eq!(terminal_relative_path("  /s/demo-1/app/a.txt \n", root).as_deref(), Some("app/a.txt"));
    assert_eq!(terminal_relative_path("/s/demo-1", root).as_deref(), Some(""));
    assert_eq!(terminal_relative_path("/s/demo-1/", root).as_deref(), Some(""));
    assert_eq!(terminal_relative_path("/s/demo-1/a/../b.txt", root).as_deref(), Some("b.txt"));
    // 밖(형제 폴더·`..`·접두사만 같은 폴더·루트 위)은 없다
    for outside in ["/s/demo-10/a", "/s/demo-1/../x", "/s", "/", "/etc/passwd", "/s/demo-1/../../etc"] {
        assert_eq!(terminal_relative_path(outside, root), None, "{outside}");
    }
    // 상대 경로는 그대로(앞뒤 공백만 자른다). `..`도 그대로 낸다: 고정하는 쪽(`Workspace`)이 밖이면 적지 않고 돌아온다
    assert_eq!(terminal_relative_path(" app/a.txt ", root).as_deref(), Some("app/a.txt"));
    assert_eq!(terminal_relative_path("../x", root).as_deref(), Some("../x"));
    // 컨테이너 방식의 `/workspace`는 이 컴퓨터 방식에서 작업 복사본 밖이다
    assert_eq!(terminal_relative_path("/workspace/app/a.txt", root), None);
}

// ═════════════════════════ 가짜 호스트·가짜 효과 ═════════════════════════

/// 변경 전 기준 자리를 채우는 값(가짜 읽개·임시 작업 공간)
async fn verified() -> Arc<Verification> {
    let root = PathBuf::from("/nonexistent-h5-pretool");
    let workspace = Arc::new(Workspace::new(&root));
    let pending: PendingFiles = Arc::new(|| Box::pin(async { Ok(Vec::new()) }));
    let fingerprint: Fingerprinter = Arc::new(|_| Box::pin(async { Ok(BTreeMap::new()) }));
    let tracker = Arc::new(ChangeTracker::new(workspace.clone(), pending, TrackerOptions { tolerate_existing: false, fingerprint }));
    let project = js_json::parse_native(&format!(r#"{{"root":{:?},"spec":{{}},"managed":[]}}"#, root.to_string_lossy())).unwrap();
    let gate = Gate::create(GateOptions { project, workspace: workspace.clone(), allow_breaking: false, max_verify_attempts: 3, allow_check_changes: false, light: false, recheck: false }).await.unwrap();
    Arc::new(Verification { workspace, tracker, gate: Arc::new(gate), gate_tests: JsValue::Arr(Vec::new()) })
}

struct FakeHost {
    state: SessionState,
    runs: RunSlot,
    log: Arc<Mutex<Vec<String>>>,
    env: Mutex<HashMap<String, String>>,
    allow_next: AtomicBool,
    next_id: AtomicU64,
    events: Mutex<Vec<Value>>,
    label: Mutex<Option<String>>,
    token_limit: Mutex<Result<Option<f64>, String>>,
    tokens: Mutex<Option<JsValue>>,
    owner: Mutex<Option<String>>,
    kind: Mutex<String>,
    silent: AtomicBool,
    stop: Cancel,
    current: AtomicBool,
    now: AtomicU64,
}

const NOW: u64 = 1_800_000_000_000;

impl FakeHost {
    fn new() -> Arc<Self> {
        Arc::new(FakeHost {
            state: SessionState::new(SessionStatus::Idle).unwrap(),
            runs: RunSlot::default(),
            log: Arc::new(Mutex::new(Vec::new())),
            env: Mutex::new(HashMap::new()),
            allow_next: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            events: Mutex::new(Vec::new()),
            label: Mutex::new(None),
            token_limit: Mutex::new(Ok(None)),
            tokens: Mutex::new(None),
            owner: Mutex::new(Some("kim".to_owned())),
            kind: Mutex::new("claude".to_owned()),
            silent: AtomicBool::new(false),
            stop: Cancel::default(),
            current: AtomicBool::new(true),
            now: AtomicU64::new(NOW),
        })
    }
    fn events(&self) -> Vec<Value> {
        guard(&self.events).clone()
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
        EligibilityFacts { host_mode: true, backend: "claude-code".to_owned(), workspace_local: false, scope_bound: false }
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
        self.allow_next.load(Ordering::SeqCst)
    }
    fn clear_allow_check_changes_next(&self) {
        self.allow_next.store(false, Ordering::SeqCst);
    }
    fn emit(&self, event: &JsValue) {
        let value: Value = serde_json::from_str(&js_json::stringify(event)).unwrap();
        guard(&self.log).push(format!("emit:{}", value["type"].as_str().unwrap_or("")));
        guard(&self.events).push(value);
    }
    fn mirror_busy(&self) {}
    fn start_stall_watch(&self, _stall_ms: u64) {}
    fn watch_cancel(&self, _run: &Arc<ActiveRun>) {}
}

impl PromptHost for FakeHost {
    fn set_label(&self, label: &str) {
        *guard(&self.label) = Some(label.to_owned());
    }
    fn take_notes(&self) -> Vec<String> {
        Vec::new()
    }
    fn session_token_limit(&self) -> Result<Option<f64>, String> {
        guard(&self.token_limit).clone()
    }
}

impl PreToolHost for FakeHost {
    fn label(&self) -> Option<String> {
        guard(&self.label).clone()
    }
    fn cli_kind(&self) -> String {
        guard(&self.kind).clone()
    }
    fn work_dir(&self) -> Result<String, String> {
        Ok("/work".to_owned())
    }
    fn max_turns_text(&self) -> String {
        "3".to_owned()
    }
    fn usage_silent(&self) -> bool {
        self.silent.load(Ordering::SeqCst)
    }
    fn set_usage_silent(&self) {
        self.silent.store(true, Ordering::SeqCst);
    }
    fn session_stopped(&self) -> bool {
        self.stop.is_cancelled()
    }
    fn stopped(&self) -> BoxFut<'_, ()> {
        Box::pin(async move { self.stop.cancelled().await })
    }
}

struct Usage {
    result: Mutex<Result<f64, String>>,
    calls: AtomicU64,
}

impl UsageSource for Usage {
    fn user_tokens(&self, _user: &str, _period: &str) -> Result<f64, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        guard(&self.result).clone()
    }
}

struct FakeEffects {
    log: Arc<Mutex<Vec<String>>>,
    realign: Mutex<Result<(), String>>,
    /// 변경 전 기준 만들기의 결과(만들 때마다 읽는다)
    build_result: Mutex<Result<(), VerificationError>>,
    builds: AtomicU64,
    hold_build: AtomicBool,
    build_entered: Notify,
    build_release: Notify,
    panic_build: AtomicBool,
    pins: Mutex<Vec<String>>,
    hold_pin: AtomicBool,
    pin_entered: Notify,
    pin_release: Notify,
    /// 고정하는 사이에 일어나는 일(시험이 닫기를 시작하는 자리)
    on_pin: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl FakeEffects {
    fn new(host: &FakeHost) -> Arc<Self> {
        Arc::new(FakeEffects {
            log: host.log.clone(),
            realign: Mutex::new(Ok(())),
            build_result: Mutex::new(Ok(())),
            builds: AtomicU64::new(0),
            hold_build: AtomicBool::new(false),
            build_entered: Notify::new(),
            build_release: Notify::new(),
            panic_build: AtomicBool::new(false),
            pins: Mutex::new(Vec::new()),
            hold_pin: AtomicBool::new(false),
            pin_entered: Notify::new(),
            pin_release: Notify::new(),
            on_pin: Mutex::new(None),
        })
    }
    fn pins(&self) -> Vec<String> {
        guard(&self.pins).clone()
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
        Box::pin(async move {
            guard(&self.log).push("realign".to_owned());
            guard(&self.realign).clone()
        })
    }
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async { Ok("fp".to_owned()) })
    }
    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>> {
        Box::pin(async { None })
    }
}

impl PromptEffects for FakeEffects {
    fn changes_outside_tools(&self) -> BoxFut<'_, Result<bool, String>> {
        Box::pin(async { Ok(false) })
    }
}

impl PreToolEffects for FakeEffects {
    fn verification<'a>(&'a self, run: &'a Arc<ActiveRun>) -> BoxFut<'a, Result<Arc<Verification>, VerificationError>> {
        Box::pin(async move {
            run.ensure_verification(|| async move {
                self.builds.fetch_add(1, Ordering::SeqCst);
                guard(&self.log).push("build".to_owned());
                if self.hold_build.load(Ordering::SeqCst) {
                    self.build_entered.notify_one();
                    self.build_release.notified().await;
                }
                assert!(!self.panic_build.load(Ordering::SeqCst), "기준 만들기 안의 패닉(시험)");
                let result = guard(&self.build_result).clone();
                match result {
                    Ok(()) => Ok(verified().await),
                    Err(error) => Err(error),
                }
            })
            .await
        })
    }

    fn pin<'a>(&'a self, _verification: &'a Verification, file: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async move {
            guard(&self.log).push(format!("pin:{file}"));
            guard(&self.pins).push(file.to_owned());
            if let Some(hook) = guard(&self.on_pin).as_ref() {
                hook();
            }
            if self.hold_pin.load(Ordering::SeqCst) {
                self.pin_entered.notify_one();
                self.pin_release.notified().await;
            }
        })
    }
}

struct Rig {
    host: Arc<FakeHost>,
    effects: Arc<FakeEffects>,
    usage: Arc<Usage>,
}

fn rig() -> Rig {
    let host = FakeHost::new();
    let effects = FakeEffects::new(&host);
    Rig { host, effects, usage: Arc::new(Usage { result: Mutex::new(Ok(0.0)), calls: AtomicU64::new(0) }) }
}

impl Rig {
    async fn decide(&self, tool: &str, tool_input: Value) -> Result<PreToolOutcome, String> {
        let (host, effects, usage): (Arc<dyn PreToolHost>, Arc<dyn PreToolEffects>, Arc<dyn UsageSource>) = (self.host.clone(), self.effects.clone(), self.usage.clone());
        let input = PreToolInput { tool: tool.to_owned(), tool_input: Some(js(&tool_input)) };
        tokio::time::timeout(TIMEOUT, pre_tool_decision(host, effects, usage, input)).await.expect("쓰기 직전 처리가 제때 끝나지 않았습니다")
    }

    async fn write(&self) -> Result<PreToolOutcome, String> {
        self.decide("Write", json!({"file_path": "/work/app/a.txt", "content": "x"})).await
    }

    /// 사람의 요청이 연 실행(읽기만 표시는 요청 글이 정한다)
    async fn open(&self, request: &str) -> Arc<ActiveRun> {
        let begun = begin_terminal_run(&*self.host, &*self.effects, request, BeginOptions { from_prompt: true, read_only: None }).await.unwrap();
        let Begun::Opened(run) = begun else { panic!("열려야 한다") };
        run
    }

    fn set_session_limit(&self, limit: f64, tokens: f64) {
        *guard(&self.host.token_limit) = Ok(Some(limit));
        *guard(&self.host.tokens) = Some(js(&json!({"inputTokens": tokens, "outputTokens": 0, "cacheReadTokens": 0, "cacheWriteTokens": 0})));
    }

    fn assert_nothing_started(&self) {
        assert!(open_terminal_run(&*self.host).is_none() && !self.host.state.busy(), "실행이 열렸다");
        assert_eq!(self.effects.builds.load(Ordering::SeqCst), 0, "기준을 만들었다");
        assert!(self.effects.pins().is_empty(), "고정했다");
        assert!(!self.host.log().iter().any(|line| line == "realign"), "실행을 열려고 했다");
    }
}

fn allowed() -> PreToolOutcome {
    PreToolOutcome::default()
}

fn denied(text: &str) -> Result<PreToolOutcome, String> {
    Ok(PreToolOutcome { deny: Some(text.to_owned()), message: None })
}

#[tokio::test]
async fn 읽기_도구는_아무것도_읽거나_기다리지_않고_허용한다_이름은_정확히_맞아야_한다() {
    let r = rig();
    // 한도를 넘었고 사람 한도 설정이 틀려도(읽으면 Err) 읽기 도구는 그 앞에서 끝난다
    r.set_session_limit(1.0, 5.0);
    r.host.env.lock().unwrap().insert("JANGSEUNG_USER_TOKEN_LIMIT".to_owned(), "abc".to_owned());
    for tool in ["Read", "Glob", "Grep", "WebFetch", "WebSearch", "TodoWrite", "ToolSearch", "AskUserQuestion", "Agent", "Task"] {
        assert_eq!(r.decide(tool, json!({})).await, Ok(allowed()), "{tool}");
    }
    r.assert_nothing_started();
    assert_eq!(r.usage.calls.load(Ordering::SeqCst), 0);
    // 이름이 조금이라도 다르면 바꾸는 도구다(대소문자·빈칸·접두사·접미사·비문자). 한도가 먼저 걸린다(이름을 넓게 읽으면 여기서 통과한다)
    *r.host.env.lock().unwrap() = HashMap::new();
    for tool in ["read", "Read ", " Read", "READ", "mcp__x__Read", "Readx", "xRead", "Re ad", "", "Write", "Bash"] {
        let outcome = r.decide(tool, json!({})).await.unwrap();
        assert!(outcome.deny.is_some_and(|text| text.contains("토큰 한도")), "{tool:?}");
    }
    // 훅 입력의 tool_name이 글이 아니면 빈 이름이라 바꾸는 도구다
    let input = PreToolInput::from_hook(&js(&json!({"tool_name": 7, "tool_input": {}})));
    assert_eq!(input.tool, "");
    assert_eq!(PreToolInput::from_hook(&js(&json!({"tool_name": "Read"}))).tool_input, None);
    r.assert_nothing_started();
}

#[tokio::test]
async fn 다른_cli는_읽기_도구도_허용하지_않고_거절한다() {
    let r = rig();
    for kind in ["codex", "commandcode", "opencode", "gemini", ""] {
        *guard(&r.host.kind) = kind.to_owned();
        assert!(r.decide("Read", json!({})).await.is_err(), "{kind:?}");
        assert!(r.write().await.is_err(), "{kind:?}");
    }
    r.assert_nothing_started();
}

#[tokio::test]
async fn 토큰_한도를_넘었으면_실행을_열기_전에_거절한다() {
    let r = rig();
    r.set_session_limit(1.0, 5.0);
    let text = "[jangseung] 이 세션은 토큰 한도(1)에 도달해 새 요청을 받지 않습니다. 새 세션을 시작해 이어서 작업하세요";
    assert_eq!(r.write().await, denied(text));
    r.assert_nothing_started();
    // 사람 한도: 설정은 있고 사용량 파일 합계가 한도 이상이다
    let r = rig();
    r.host.env.lock().unwrap().extend([("JANGSEUNG_USER_TOKEN_LIMIT".to_owned(), "100".to_owned())]);
    *guard(&r.usage.result) = Ok(100.0);
    let outcome = r.write().await.unwrap();
    assert!(outcome.deny.as_deref().is_some_and(|text| text.starts_with("[jangseung] 오늘 쓸 수 있는 토큰 한도(100)에 도달해")), "{outcome:?}");
    r.assert_nothing_started();
}

#[tokio::test]
async fn 한도를_읽지_못하면_한도_없음이_아니라_막는다() {
    // 사람별 사용량 파일을 읽지 못함(앞 칸)
    let r = rig();
    r.host.env.lock().unwrap().insert("JANGSEUNG_USER_TOKEN_LIMIT".to_owned(), "100".to_owned());
    *guard(&r.usage.result) = Err("읽지 못함".to_owned());
    assert!(r.write().await.is_err());
    r.assert_nothing_started();
    // 설정이 틀림
    let r = rig();
    r.host.env.lock().unwrap().insert("JANGSEUNG_USER_TOKEN_LIMIT".to_owned(), "-3".to_owned());
    assert!(r.write().await.is_err());
    // 세션 한도 값을 읽지 못함
    let r = rig();
    *guard(&r.host.token_limit) = Err("읽지 못함".to_owned());
    assert!(r.write().await.is_err());
    r.assert_nothing_started();
    // 기준을 만들고 고정하는 사이에 읽기가 깨졌다: 허용이 아니라 막는다(최종 판정의 읽기)
    let r = rig();
    r.host.env.lock().unwrap().insert("JANGSEUNG_USER_TOKEN_LIMIT".to_owned(), "100".to_owned());
    let usage = r.usage.clone();
    *guard(&r.effects.on_pin) = Some(Box::new(move || *guard(&usage.result) = Err("사이에 깨짐".to_owned())));
    assert!(r.write().await.is_err());
    assert_eq!(r.effects.pins(), vec!["app/a.txt".to_owned()]);
}

#[tokio::test]
async fn 거절_갈래마다_글이_맞고_기준을_만들기_전에_거절한다() {
    // 바쁨: 다른 점유가 있다
    let r = rig();
    let _other = r.host.state.begin_terminal_run("other").unwrap();
    let busy = jangseung_server::engine::terminal_run::terminal_busy(&*r.host).expect("바쁨 글");
    assert_eq!(r.write().await, denied(&busy));
    r.assert_nothing_started_except_claim();

    // 읽기만
    let r = rig();
    r.open("[읽기만] 설명해 주세요").await;
    assert_eq!(r.write().await, denied(&terminal_read_only_deny("[읽기만]")));
    assert_eq!(r.effects.builds.load(Ordering::SeqCst), 0);

    // 턴 상한·한도로 멈춤·모르는 한도 종류·사용량 끊김·읽지 못한 호출
    for (reason, expected) in [
        (Some("max_turns"), "[jangseung] 턴 상한(3)에 닿았습니다. 지금까지 한 것을 정리하고 턴을 끝내세요".to_owned()),
        // 한도 종류(`limitKind`)는 텔레메트리(H7)가 세운다. 글이 없으면 판정하지 못해 막는 글이다
        (Some("budget"), TERMINAL_UNDECIDED_TOOL_DENY.to_owned()),
        // 알아보지 못한 사유 글도 막는다(한도로 읽는다: `Limit::Unknown`이 아니라 모르는 글이라 생기는 거절)
        (Some("zzz"), TERMINAL_UNDECIDED_TOOL_DENY.to_owned()),
    ] {
        let r = rig();
        let run = r.open("고쳐 주세요").await;
        run.terminal().limit_reason = reason.map(|text| Box::leak(text.to_owned().into_boxed_str()) as &'static str);
        assert_eq!(r.write().await, denied(&expected), "{reason:?}");
        assert_eq!(r.effects.builds.load(Ordering::SeqCst), 0, "{reason:?}");
    }

    // 사용량 소식이 끊겼다: 쓰기 훅 10개를 넘고 열린 지 30초가 지났고 소식이 한 번도 없었다(열 번째까지는 허용 쪽이다)
    let r = rig();
    let run = r.open("고쳐 주세요").await;
    run.terminal().opened_ms = NOW - 31_000;
    run.terminal().write_hooks = 9;
    assert_eq!(r.write().await, Ok(allowed()), "열 번째 쓰기 훅까지는 끊김이 아니다");
    assert!(!r.host.usage_silent());
    assert_eq!(r.write().await, denied(TERMINAL_USAGE_SILENT_DENY), "열한 번째");
    assert!(r.host.usage_silent(), "세션에 끊김 표시가 선다(다음 실행에도 이어 막는다)");
    // 소식을 받은 실행은 끊긴 것이 아니다
    run.terminal().telemetry_seen = true;
    r.host.silent.store(false, Ordering::SeqCst);
    assert_eq!(r.write().await, Ok(allowed()));
    // 읽지 못한 호출이 있었고 토큰 한도가 있으면 막고, 한도가 없으면 턴으로 계속 본다
    let r = rig();
    let run = r.open("고쳐 주세요").await;
    run.terminal().usage_incomplete = true;
    assert_eq!(r.write().await, Ok(allowed()), "토큰 한도가 없으면 읽지 못한 호출은 막지 않는다");
    *guard(&r.host.token_limit) = Ok(Some(1_000_000.0));
    assert_eq!(r.write().await, denied(TERMINAL_USAGE_UNREADABLE_DENY));

    // 닫기를 시작한 실행은 더는 열린 실행이 아니고 점유가 풀리기 전이라 바쁨이다(닫힘 글은 기다리는 사이에 닫히는 훅의 몫이다: 아래 시험)
    let r = rig();
    let run = r.open("[읽기만] 설명").await;
    r.host.state.begin_terminal_close(run.ticket, CloseKind::Settle(FinishedStatus::Done)).unwrap();
    let busy = jangseung_server::engine::terminal_run::terminal_busy(&*r.host).expect("바쁨 글");
    assert_eq!(r.write().await, denied(&busy));
    assert_eq!(r.effects.builds.load(Ordering::SeqCst), 0);
}

impl Rig {
    /// 바쁨 거절은 점유를 이 시험이 잡아 두었으므로 실행을 열지 않았다는 것만 본다
    fn assert_nothing_started_except_claim(&self) {
        assert!(open_terminal_run(&*self.host).is_none());
        assert_eq!(self.effects.builds.load(Ordering::SeqCst), 0);
        assert!(self.effects.pins().is_empty());
    }
}

#[tokio::test]
async fn 요청_없이_도구가_실행을_열면_맞추기_확인을_거치고_이름은_마지막_요청_글이다() {
    let r = rig();
    *guard(&r.host.label) = Some("hello.txt를 고쳐 주세요".to_owned());
    r.host.allow_next.store(true, Ordering::SeqCst);
    assert_eq!(r.write().await, Ok(allowed()));
    let run = open_terminal_run(&*r.host).unwrap();
    assert_eq!(run.terminal().request, "hello.txt를 고쳐 주세요");
    assert!(run.terminal().opened_by_tool);
    assert!(!run.terminal().allow_check_changes, "요청 훅 없이 도구가 연 실행은 확인 선언 변경 허용을 가져가지 않는다");
    assert!(r.host.allow_next.load(Ordering::SeqCst), "켜 둔 허용은 남는다");
    assert_eq!(run.terminal().write_hooks, 1);
    // 맞추기 확인이 열기 앞에 있다
    let log = r.host.log();
    let (realign, build) = (log.iter().position(|line| line == "realign").unwrap(), log.iter().position(|line| line == "build").unwrap());
    assert!(realign < build, "{log:?}");

    // 요청 글이 없으면 이어진 작업 이름이다. 읽기만 표시는 이름이 정한다
    let r = rig();
    assert_eq!(r.write().await, Ok(allowed()));
    assert_eq!(open_terminal_run(&*r.host).unwrap().terminal().request, "터미널에서 이어진 작업");
    let r = rig();
    *guard(&r.host.label) = Some("[읽기만] 읽어 주세요".to_owned());
    assert_eq!(r.write().await, denied(&terminal_read_only_deny("[읽기만]")));
    assert!(open_terminal_run(&*r.host).unwrap().terminal().read_only);

    // 맞추기 확인이 실패하면(HEAD가 옮겨졌다) 열지 않고 거절한다
    let r = rig();
    *guard(&r.effects.realign) = Err("HEAD가 다르다".to_owned());
    let outcome = r.write().await.unwrap();
    assert_eq!(outcome.deny.as_deref(), Some("[jangseung] 스튜디오 밖에서 바꾼 파일을 체크포인트로 남기지 못해 요청을 시작하지 않았습니다: HEAD가 다르다"));
    r.assert_nothing_started_except_realign();
}

impl Rig {
    fn assert_nothing_started_except_realign(&self) {
        assert!(open_terminal_run(&*self.host).is_none() && !self.host.state.busy(), "실행이 열렸거나 점유가 남았다");
        assert_eq!(self.effects.builds.load(Ordering::SeqCst), 0);
        assert!(self.effects.pins().is_empty());
    }
}

#[tokio::test]
async fn 허용_길은_기준을_만들고_고정한_뒤_허용하고_호출을_기록하며_쓰기_훅을_센다() {
    let r = rig();
    r.open("고쳐 주세요").await;
    let outcome = r.decide("Write", json!({"file_path": "/work/app/a.txt", "content": "가".repeat(3000)})).await;
    assert_eq!(outcome, Ok(allowed()));
    let run = open_terminal_run(&*r.host).unwrap();
    assert_eq!(run.terminal().write_hooks, 1);
    assert!(run.verification_ready());
    assert_eq!(r.effects.pins(), vec!["app/a.txt".to_owned()]);
    // 호출 기록: 이름과 입력(글 값은 2000자까지)
    let call = r.host.events().into_iter().find(|event| event["event"]["type"] == "tool_call").expect("tool_call 이벤트");
    assert_eq!(call["runId"], run.id.as_str());
    assert_eq!(call["event"]["name"], "Write");
    assert_eq!(call["event"]["input"]["file_path"], "/work/app/a.txt");
    assert_eq!(call["event"]["input"]["content"].as_str().unwrap().chars().count(), 2000 + "… (1000자 줄임)".chars().count());
    // 순서: 이벤트 → 기준 만들기 → 고정
    let log = r.host.log();
    let at = |name: &str| log.iter().position(|line| line == name).unwrap_or_else(|| panic!("{name}: {log:?}"));
    assert!(at("emit:agent") < at("build") && at("build") < at("pin:app/a.txt"), "{log:?}");
    // 같은 실행의 둘째 훅은 기준을 다시 만들지 않는다
    assert_eq!(r.write().await, Ok(allowed()));
    assert_eq!(r.effects.builds.load(Ordering::SeqCst), 1);
    assert_eq!(open_terminal_run(&*r.host).unwrap().terminal().write_hooks, 2);
    // 도구 서버의 도구는 호출 기록을 남기지 않는다(그쪽이 남긴다)
    let before = r.host.events().len();
    assert_eq!(r.decide("mcp__b-studio__run_in_service", json!({"service": "app"})).await, Ok(allowed()));
    assert_eq!(r.host.events().len(), before);
}

#[tokio::test]
async fn 고정은_바꿀_파일마다_작업_복사본_기준_상대_경로로_하고_밖이거나_모르면_하지_않는다() {
    let r = rig();
    r.open("고쳐 주세요").await;
    for (tool, input, expected) in [
        ("Write", json!({"file_path": "/work/.github/workflows/ci.yml"}), vec![".github/workflows/ci.yml"]),
        ("Edit", json!({"file_path": "app/b.txt"}), vec!["app/b.txt"]),
        ("NotebookEdit", json!({"notebook_path": "/work/n.ipynb"}), vec!["n.ipynb"]),
        ("apply_patch", json!({"command": "*** Begin Patch\n*** Update File: x.txt\n*** Add File: y/z.txt\n*** End Patch"}), vec!["x.txt", "y/z.txt"]),
        // 작업 복사본 밖·루트 자신·경로 없음·알 수 없음은 고정하지 않는다(도구는 막지 않는다)
        ("Write", json!({"file_path": "/etc/passwd"}), vec![]),
        ("Write", json!({"file_path": "/work"}), vec![]),
        ("Bash", json!({"command": "rm x"}), vec![]),
        ("apply_patch", json!({"command": "엉뚱한 글"}), vec![]),
    ] {
        guard(&r.effects.pins).clear();
        assert_eq!(r.decide(tool, input.clone()).await, Ok(allowed()), "{tool} {input}");
        assert_eq!(r.effects.pins(), expected.iter().map(|file| (*file).to_owned()).collect::<Vec<_>>(), "{tool} {input}");
    }
}

#[tokio::test]
async fn 기준을_만드는_사이_닫기가_시작되면_고정하지_않고_거절한다() {
    let r = rig();
    let run = r.open("고쳐 주세요").await;
    r.effects.hold_build.store(true, Ordering::SeqCst);
    let (host, effects, usage): (Arc<dyn PreToolHost>, Arc<dyn PreToolEffects>, Arc<dyn UsageSource>) = (r.host.clone(), r.effects.clone(), r.usage.clone());
    let input = PreToolInput { tool: "Write".to_owned(), tool_input: Some(js(&json!({"file_path": "/work/a.txt"}))) };
    let task = tokio::spawn(pre_tool_decision(host, effects, usage, input));
    tokio::time::timeout(TIMEOUT, r.effects.build_entered.notified()).await.unwrap();
    r.host.state.begin_terminal_close(run.ticket, CloseKind::Settle(FinishedStatus::Done)).unwrap();
    r.effects.build_release.notify_one();
    assert_eq!(task.await.unwrap(), denied(TERMINAL_RUN_CLOSED_DENY));
    assert!(r.effects.pins().is_empty(), "이미 거절할 것이면 보호 경로를 고정하지 않는다");
}

/// 고정하는 사이(마지막 기다림)에 시작되는 일마다 허용이 나가지 않는다. 최종 판정이 기다림 앞에 있으면 모두 허용으로 샌다
#[tokio::test]
async fn 마지막_기다림_사이에_닫기_취소_세션_중지_읽기만_한도가_서면_허용하지_않는다() {
    type Trigger = Box<dyn Fn(&Rig, &Arc<ActiveRun>) + Send + Sync>;
    let cases: Vec<(&str, Trigger, String)> = vec![
        ("닫기 시작", Box::new(|r, run| {
            let _ = r.host.state.begin_terminal_close(run.ticket, CloseKind::Settle(FinishedStatus::Done));
        }), TERMINAL_RUN_CLOSED_DENY.to_owned()),
        ("실행 취소", Box::new(|_, run| run.cancel.cancel()), TERMINAL_RUN_CLOSED_DENY.to_owned()),
        ("시간 상한", Box::new(|_, run| run.deadline.cancel()), TERMINAL_RUN_CLOSED_DENY.to_owned()),
        ("세션 중지", Box::new(|r, _| r.host.stop.cancel()), TERMINAL_RUN_CLOSED_DENY.to_owned()),
        ("세션이 바뀜", Box::new(|r, _| r.host.current.store(false, Ordering::SeqCst)), TERMINAL_RUN_CLOSED_DENY.to_owned()),
        ("읽기만 이어 붙음", Box::new(|_, run| run.terminal().read_only = true), terminal_read_only_deny("[읽기만]")),
        ("턴 상한", Box::new(|_, run| run.terminal().limit_reason = Some("max_turns")), "[jangseung] 턴 상한(3)에 닿았습니다. 지금까지 한 것을 정리하고 턴을 끝내세요".to_owned()),
    ];
    for (name, trigger, expected) in cases {
        let r = Arc::new(rig());
        let run = r.open("고쳐 주세요").await;
        r.effects.hold_pin.store(true, Ordering::SeqCst);
        let (host, effects, usage): (Arc<dyn PreToolHost>, Arc<dyn PreToolEffects>, Arc<dyn UsageSource>) = (r.host.clone(), r.effects.clone(), r.usage.clone());
        let input = PreToolInput { tool: "Write".to_owned(), tool_input: Some(js(&json!({"file_path": "/work/a.txt"}))) };
        let task = tokio::spawn(pre_tool_decision(host, effects, usage, input));
        tokio::time::timeout(TIMEOUT, r.effects.pin_entered.notified()).await.unwrap();
        trigger(&r, &run);
        r.effects.pin_release.notify_one();
        assert_eq!(task.await.unwrap(), denied(&expected), "{name}");
    }
}

#[tokio::test]
async fn 기준을_못_만들면_거절하고_경고를_남기며_고친_뒤에는_다시_만든다() {
    let r = rig();
    r.open("고쳐 주세요").await;
    *guard(&r.effects.build_result) = Err(VerificationError { message: "샌드박스를 켜지 못했습니다: 도커".to_owned(), boot: Some(BootFailure { platform: true, reason: "도커".to_owned() }), aborted: false });
    let expected = "[jangseung] 샌드박스를 준비하지 못해 파일을 바꿀 수 있는 도구를 막았습니다: 샌드박스를 켜지 못했습니다: 도커\n원인을 고친 뒤 다시 시도하세요. 터미널의 셸에서 사람이 직접 고칠 수 있습니다.";
    assert_eq!(r.write().await, denied(expected));
    let warning = r.host.events().into_iter().find(|event| event["event"]["type"] == "warning").expect("경고 이벤트");
    assert_eq!(warning["event"]["message"], expected);
    assert!(r.effects.pins().is_empty());
    assert!(!open_terminal_run(&*r.host).unwrap().verification_ready() && !open_terminal_run(&*r.host).unwrap().verification_started(), "실패한 기준이 남았다");
    // 같은 실행의 다음 훅이 기준 없이 허용되는 길이 없다: 다시 만들고, 또 실패하면 또 거절한다
    assert_eq!(r.write().await, denied(expected));
    assert_eq!(r.effects.builds.load(Ordering::SeqCst), 2);
    // 고쳤다
    *guard(&r.effects.build_result) = Ok(());
    assert_eq!(r.write().await, Ok(allowed()));
    assert_eq!(r.effects.builds.load(Ordering::SeqCst), 3);
    assert_eq!(r.effects.pins().len(), 1);
}

#[tokio::test]
async fn 기준_만들기가_패닉하거나_취소로_끝나도_거절한다() {
    let r = rig();
    r.open("고쳐 주세요").await;
    r.effects.panic_build.store(true, Ordering::SeqCst);
    let outcome = r.write().await.unwrap();
    assert!(outcome.deny.as_deref().is_some_and(|text| text.contains("변경 전 기준을 만들다 비정상으로 끝났습니다") && text.starts_with("[jangseung] 샌드박스를 준비하지 못해")), "{outcome:?}");
    assert!(r.effects.pins().is_empty());
    assert!(!open_terminal_run(&*r.host).unwrap().verification_ready());
    // 취소(세션 중지·실행 취소·시간 상한)로 끝난 기준은 닫힘 글이다
    r.effects.panic_build.store(false, Ordering::SeqCst);
    *guard(&r.effects.build_result) = Err(VerificationError { message: "세션 중지으로 변경 전 기준을 만들지 않았습니다".to_owned(), boot: None, aborted: true });
    assert_eq!(r.write().await, denied(TERMINAL_RUN_CLOSED_DENY));
    assert!(r.effects.pins().is_empty());
}

#[tokio::test]
async fn 이미_만든_기준이_있어도_취소나_상한_신호가_서_있으면_거절한다() {
    for name in ["취소", "시간 상한", "세션 중지"] {
        let r = rig();
        let run = r.open("고쳐 주세요").await;
        assert_eq!(r.write().await, Ok(allowed()), "{name}");
        assert!(run.verification_ready());
        match name {
            "취소" => run.cancel.cancel(),
            "시간 상한" => run.deadline.cancel(),
            _ => r.host.stop.cancel(),
        }
        let pins = r.effects.pins().len();
        assert_eq!(r.write().await, denied(TERMINAL_RUN_CLOSED_DENY), "{name}");
        assert_eq!(r.effects.pins().len(), pins, "{name}: 거절한 훅이 고정했다");
    }
}

#[tokio::test]
async fn 기준을_기다리는_사이_취소나_세션_중지가_서면_기다리던_일을_놓고_거절한다() {
    for name in ["취소", "세션 중지"] {
        let r = rig();
        let run = r.open("고쳐 주세요").await;
        r.effects.hold_build.store(true, Ordering::SeqCst);
        let (host, effects, usage): (Arc<dyn PreToolHost>, Arc<dyn PreToolEffects>, Arc<dyn UsageSource>) = (r.host.clone(), r.effects.clone(), r.usage.clone());
        let input = PreToolInput { tool: "Write".to_owned(), tool_input: Some(js(&json!({"file_path": "/work/a.txt"}))) };
        let task = tokio::spawn(pre_tool_decision(host, effects, usage, input));
        tokio::time::timeout(TIMEOUT, r.effects.build_entered.notified()).await.unwrap();
        if name == "취소" {
            run.cancel.cancel();
        } else {
            r.host.stop.cancel();
        }
        // 기준 만들기가 끝나기를 기다리지 않고 거절한다
        assert_eq!(tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap(), denied(TERMINAL_RUN_CLOSED_DENY), "{name}");
        assert!(r.effects.pins().is_empty());
    }
}

#[tokio::test]
async fn 두_쓰기_훅이_동시에_첫_기준을_만들면_한_번만_만들고_둘_다_같은_결과를_받는다() {
    // 성공
    let r = Arc::new(rig());
    r.open("고쳐 주세요").await;
    r.effects.hold_build.store(true, Ordering::SeqCst);
    let (a, b) = (tokio::spawn({
        let r = r.clone();
        async move { r.decide("Write", json!({"file_path": "/work/a.txt"})).await }
    }), tokio::spawn({
        let r = r.clone();
        async move { r.decide("Edit", json!({"file_path": "/work/b.txt"})).await }
    }));
    tokio::time::timeout(TIMEOUT, r.effects.build_entered.notified()).await.unwrap();
    // 둘째가 첫 시도를 기다리기 시작할 때까지 기다린 뒤 푼다
    let run = open_terminal_run(&*r.host).unwrap();
    for _ in 0..400 {
        if run.verification_holders() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(run.verification_holders() >= 3, "둘째 훅이 첫 시도를 기다리지 않는다: {}", run.verification_holders());
    r.effects.build_release.notify_one();
    assert_eq!((a.await.unwrap(), b.await.unwrap()), (Ok(allowed()), Ok(allowed())));
    assert_eq!(r.effects.builds.load(Ordering::SeqCst), 1);
    let mut pins = r.effects.pins();
    pins.sort();
    assert_eq!(pins, vec!["a.txt".to_owned(), "b.txt".to_owned()]);
    assert_eq!(run.terminal().write_hooks, 2);

    // 실패: 기다린 쪽도 모두 거절이다(기준 없이 허용되는 쪽이 없다)
    let r = Arc::new(rig());
    r.open("고쳐 주세요").await;
    r.effects.hold_build.store(true, Ordering::SeqCst);
    *guard(&r.effects.build_result) = Err(VerificationError::failed("실패"));
    let (a, b) = (tokio::spawn({
        let r = r.clone();
        async move { r.write().await }
    }), tokio::spawn({
        let r = r.clone();
        async move { r.write().await }
    }));
    tokio::time::timeout(TIMEOUT, r.effects.build_entered.notified()).await.unwrap();
    let run = open_terminal_run(&*r.host).unwrap();
    for _ in 0..400 {
        if run.verification_holders() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r.effects.build_release.notify_one();
    let (a, b) = (a.await.unwrap().unwrap(), b.await.unwrap().unwrap());
    assert!(a.deny.is_some() && a == b, "{a:?} {b:?}");
    assert!(r.effects.pins().is_empty());
}

#[tokio::test]
async fn 열린_실행에_이어_붙은_훅은_닫힌_뒤의_쓰기를_허용하지_않는다() {
    // 실행이 닫힌 뒤에 온 쓰기 훅은 새 실행을 열지 않고 닫힌 실행으로 가지도 않는다: 점유가 풀리기 전이면 바쁨, 풀린 뒤면 새 실행이다
    let r = rig();
    let run = r.open("고쳐 주세요").await;
    assert_eq!(r.write().await, Ok(allowed()));
    r.host.state.begin_terminal_close(run.ticket, CloseKind::Settle(FinishedStatus::Done)).unwrap();
    let outcome = r.write().await.unwrap();
    assert!(outcome.deny.is_some(), "닫는 중인 실행이 있는데 허용했다: {outcome:?}");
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
        let world = World { _temp: temp, root, sessions, home, projects, bin, http_port };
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

#[tokio::test]
async fn 진짜_세션에서_첫_쓰기_훅은_샌드박스를_켜고_기준을_만든_뒤_node_사진의_출력대로_허용한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    let (prompt_input, prompt_output) = photo_exchange(PASS_PHOTO, "/prompt", &world, &session);
    assert_eq!(hook(&handlers, "/prompt", &prompt_input).await, prompt_output);
    assert_eq!(world.count("build"), 0, "요청 시작은 샌드박스를 켜지 않는다");
    let (input, output) = photo_exchange(PASS_PHOTO, "/pre-tool", &world, &session);
    assert_eq!(hook(&handlers, "/pre-tool", &input).await, output, "Node가 낸 훅 응답과 다르다");
    // 이 훅이 켰고 기준을 만들었다
    assert!(world.count("build") >= 1 && world.count("up") >= 1, "{:?}", world.calls());
    let host = host_of(&engine, &session.id).await;
    let run = open_terminal_run(&host).expect("열린 실행");
    assert!(run.verification_ready() && run.terminal().write_hooks == 1);
    // 둘째 쓰기 훅은 다시 켜지 않는다
    let builds = world.count("build");
    assert_eq!(hook(&handlers, "/pre-tool", &input).await, output);
    assert_eq!(world.count("build"), builds);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_켜기가_실패하면_node_사진의_거절_글과_견준다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, with(success_answers(), &[("build.code", "1"), ("build.err", "build failed: base image not found\n")])).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    let (prompt_input, prompt_output) = photo_exchange(BOOT_FAILS_PHOTO, "/prompt", &world, &session);
    assert_eq!(hook(&handlers, "/prompt", &prompt_input).await, prompt_output);
    let (input, output) = photo_exchange(BOOT_FAILS_PHOTO, "/pre-tool", &world, &session);
    let got = hook(&handlers, "/pre-tool", &input).await;
    let reason = got["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap_or_else(|| panic!("거절이어야 한다: {got}"));
    let expected = output["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap();
    // 앞머리와 꼬리(Node와 같은 글)는 글자까지 같아야 하고, 켜기 실패의 사유 글은 Rust 켜기(ADR-265)가 만든 글이다
    let (head, tail) = ("[jangseung] 샌드박스를 준비하지 못해 파일을 바꿀 수 있는 도구를 막았습니다: ", "\n원인을 고친 뒤 다시 시도하세요. 터미널의 셸에서 사람이 직접 고칠 수 있습니다.");
    assert!(reason.starts_with(head) && reason.ends_with(tail) && expected.starts_with(head) && expected.ends_with(tail));
    if reason != expected {
        eprintln!("[견줌 차이] Node 사진: {expected:?}\n[견줌 차이] Rust: {reason:?}");
    }
    assert_eq!(got["hookSpecificOutput"]["permissionDecision"], "deny");
    assert_eq!(reason, expected, "켜기 실패 사유의 글이 Node와 다르다");
    // 기준이 없다: 같은 실행의 다음 훅도 기준 없이 허용되지 않는다(다시 만들려다 또 실패한다)
    let host = host_of(&engine, &session.id).await;
    let run = open_terminal_run(&host).unwrap();
    assert!(!run.verification_ready() && !run.verification_started());
    let again = hook(&handlers, "/pre-tool", &input).await;
    assert_eq!(again["hookSpecificOutput"]["permissionDecision"], "deny");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_격리를_벗어나는_설정이면_기준을_못_잡아_node_사진의_거절_글과_견준다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, with(success_answers(), &[("inspect.out", INSPECT_PRIVILEGED)])).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    let (prompt_input, prompt_output) = photo_exchange(POLICY_PHOTO, "/prompt", &world, &session);
    assert_eq!(hook(&handlers, "/prompt", &prompt_input).await, prompt_output);
    let (input, output) = photo_exchange(POLICY_PHOTO, "/pre-tool", &world, &session);
    let got = hook(&handlers, "/pre-tool", &input).await;
    let reason = got["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap_or_else(|| panic!("거절이어야 한다: {got}"));
    let expected = output["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap();
    if reason != expected {
        eprintln!("[견줌 차이] Node 사진: {expected:?}\n[견줌 차이] Rust: {reason:?}");
    }
    assert_eq!(reason, expected, "정책 위반 거절 글이 Node와 다르다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_읽기만_요청의_쓰기는_기준을_만들기_전에_node_사진의_글로_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    let (prompt_input, prompt_output) = photo_exchange(READ_ONLY_PHOTO, "/prompt", &world, &session);
    assert_eq!(hook(&handlers, "/prompt", &prompt_input).await, prompt_output);
    let (input, output) = photo_exchange(READ_ONLY_PHOTO, "/pre-tool", &world, &session);
    assert_eq!(hook(&handlers, "/pre-tool", &input).await, output, "Node가 낸 훅 응답과 다르다");
    assert_eq!(world.count("build"), 0, "읽기만 거절이 샌드박스를 켰다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_읽기_도구는_샌드박스도_실행도_열지_않고_허용한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    // CLI는 훅 입력에 cwd를 싣는다. 없으면 상대 경로가 어디를 가리키는지 몰라 로컬 토큰 판정이 막는다(#1850)
    let got = hook(&handlers, "/pre-tool", &json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "tool_input": {"file_path": "x"}, "session_id": "c", "cwd": "/w"})).await;
    assert_eq!(got, json!({}));
    assert!(world.calls().is_empty());
    let host = host_of(&engine, &session.id).await;
    assert!(open_terminal_run(&host).is_none() && !host.state().busy());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_에이전트가_커밋으로_head를_옮겼으면_풀고_실행을_연다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let work = world.work_dir(&session.id);
    let first = git(&work, &["rev-parse", "HEAD"]).trim().to_owned();
    std::fs::write(work.join("app/extra.txt"), "끼워 넣음\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["-c", "user.name=x", "-c", "user.email=x@example.invalid", "commit", "-m", "끼워 넣은 커밋", "--no-verify"]);
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    // 요청 시작 훅 없이 곧바로 쓰기 도구가 온다(이어진 턴). 열기 앞 맞추기(H6e-4)가 커밋을 풀어 변경으로 돌리고 연다
    hook(&handlers, "/pre-tool", &json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"file_path": work.join("app/a.txt").to_string_lossy(), "content": "x"}, "session_id": "c"})).await;
    assert_eq!(git(&work, &["rev-parse", "HEAD"]).trim(), first, "HEAD는 기억한 체크포인트로 돌아왔다");
    assert_eq!(std::fs::read_to_string(work.join("app/extra.txt")).unwrap(), "끼워 넣음\n", "내용은 변경으로 남는다");
    let host = host_of(&engine, &session.id).await;
    assert!(open_terminal_run(&host).is_some(), "실행이 열렸다");
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_켜기가_패닉해도_거절하고_기준이_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, true).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let handlers: Arc<dyn GatewayHandlers> = engine.app.terminal_handlers(&session.id).await.unwrap();
    let (prompt_input, _) = photo_exchange(PASS_PHOTO, "/prompt", &world, &session);
    hook(&handlers, "/prompt", &prompt_input).await;
    let (input, _) = photo_exchange(PASS_PHOTO, "/pre-tool", &world, &session);
    let got = hook(&handlers, "/pre-tool", &input).await;
    assert_eq!(got["hookSpecificOutput"]["permissionDecision"], "deny", "{got}");
    let host = host_of(&engine, &session.id).await;
    let run = open_terminal_run(&host).unwrap();
    assert!(!run.verification_ready());
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_훅_연결이_끊겨도_기준_만들기와_허용_판정은_끝까지_돌고_다음_훅이_그_기준을_받는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    // 켜기(build)가 한동안 걸린다: 그 사이에 훅 연결이 끊긴다
    let session = make_session(&world, &engine, with(success_answers(), &[("build.sleep", "1")])).await;
    let hooks = engine.app.terminal_handlers(&session.id).await.unwrap();
    let body = js(&json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"file_path": world.work_dir(&session.id).join("app/a.txt").to_string_lossy(), "content": "x"}, "session_id": "c"}));
    {
        let mut future = Box::pin(hooks.pre_tool(&body));
        std::future::poll_fn(|cx| {
            let _ = std::future::Future::poll(future.as_mut(), cx);
            std::task::Poll::Ready(())
        })
        .await;
        // 여기서 Future를 버린다(훅 스크립트의 시간 초과)
    }
    let host = host_of(&engine, &session.id).await;
    wait_until("버려진 훅의 기준 만들기가 끝남", || open_terminal_run(&host).is_some_and(|run| run.verification_ready())).await;
    let builds = world.count("build");
    assert_eq!(builds, 1);
    // 다음 쓰기 훅은 만든 기준을 받아 허용된다(다시 켜지 않는다)
    let again = tokio::time::timeout(Duration::from_secs(60), hooks.pre_tool(&body)).await.unwrap();
    assert_eq!(again, Ok(PreToolOutcome::default()));
    assert_eq!(world.count("build"), builds);
    stop(&engine, &session.id).await;
}

#[tokio::test]
async fn 진짜_세션에서_멈췄거나_없는_세션이면_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world, false).await;
    let session = make_session(&world, &engine, success_answers()).await;
    let none = engine.app.terminal_handlers("nope").await.unwrap();
    let body = js(&json!({"tool_name": "Read", "tool_input": {}}));
    assert!(none.pre_tool(&body).await.is_err(), "없는 세션은 읽기 도구도 허용하지 않는다");
    stop(&engine, &session.id).await;
    let stopped = engine.app.terminal_handlers(&session.id).await.unwrap();
    assert!(stopped.pre_tool(&body).await.is_err());
}
