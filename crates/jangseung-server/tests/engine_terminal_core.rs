//! 세션 터미널 상태기계 시험(ADR-273, #1589).
//!
//! - 벡터 차등: 진짜 TS(`session-terminal.ts`)가 같은 단계에서 낸 메시지 열(글자까지)·백엔드 호출 열·단계 결과(`vectors/terminal-core-vectors.json`,
//!   생성기 `vectors/gen-terminal-core-vectors.ts`)와 Rust의 것을 견준다. 가짜 백엔드(가짜 PTY)만 쓴다.
//! - 옮기면서 Node와 다르게 한 곳(세대·만드는 동안 온 출력·종료 신호·패닉·Future 버림)과 진짜 PTY 한 개는 이 파일의 따로 쓴 시험이 본다.
//!
//! 진짜 docker·claude·모델은 쓰지 않는다. 진짜 PTY는 `sh`만 띄운다(임시 폴더에서).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_server::engine::terminal_core::{
    spawn_host_pty, BoxFut, Foreground, OpenOptions, OutputTap, PtyHandle, SizeRequest, StatusState, TerminalBackend, TerminalCore, TerminalError, TerminalMessage, TerminalSize, TerminalTarget, WatchStop,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

const VECTORS: &str = include_str!("vectors/terminal-core-vectors.json");

type Log = Arc<Mutex<Vec<String>>>;

fn push(log: &Log, line: impl Into<String>) {
    log.lock().unwrap().push(line.into());
}

// ───────────────────────── 가짜 PTY·백엔드 ─────────────────────────

struct FakeTerm {
    no: usize,
    log: Log,
    on_data: Arc<dyn Fn(Vec<u8>) + Send + Sync>,
    on_exit: Arc<dyn Fn(Option<i32>) + Send + Sync>,
}

impl PtyHandle for FakeTerm {
    fn write(&self, data: &[u8]) -> std::io::Result<()> {
        let text = String::from_utf8_lossy(data).to_string();
        let shown = if text.encode_utf16().count() > 64 { format!("{}…({}B)", text.chars().take(16).collect::<String>(), data.len()) } else { text };
        push(&self.log, format!("term{}:write:{}", self.no, serde_json::to_string(&shown).unwrap()));
        Ok(())
    }
    fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        push(&self.log, format!("term{}:resize:{cols}x{rows}", self.no));
        Ok(())
    }
    fn close(&self) {
        push(&self.log, format!("term{}:close", self.no));
    }
}

#[derive(Default, Clone)]
struct FakeOpts {
    hold: bool,
    preflight: Option<String>,
    preflight_throws: Option<String>,
    prepare_throws: Option<String>,
    prepare_panics: bool,
    gateway_throws: Option<String>,
    unreachable: bool,
    accepts_prompt: bool,
    accepts_resume: bool,
    watch: bool,
    remove_throws: bool,
    /// PTY를 만드는 `open` 안에서 멈춘다(`release_open`까지)
    hold_open: bool,
    /// 열기(open) 안에서 곧바로 흘릴 것(만드는 동안 온 출력·종료)
    during_open: Vec<DuringOpen>,
    /// 앞 프로세스 판정(#1873). 없으면 백엔드의 기본(모름)을 쓴다
    foreground: Option<Foreground>,
    foreground_panics: bool,
}

#[derive(Clone)]
enum DuringOpen {
    Data(Vec<u8>),
    Exit(Option<i32>),
}

struct Fake {
    opts: FakeOpts,
    log: Log,
    terms: Mutex<Vec<Arc<FakeTerm>>>,
    release: Arc<Notify>,
    release_open: Arc<Notify>,
    /// `watch`가 불릴 때 실행할 것(감시 단계에서 일어나는 일을 흉내 낸다)
    on_watch: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    report: Mutex<Option<Arc<dyn Fn(String) + Send + Sync>>>,
}

impl Fake {
    fn new(opts: FakeOpts) -> Arc<Fake> {
        Arc::new(Fake { opts, log: Arc::new(Mutex::new(Vec::new())), terms: Mutex::new(Vec::new()), release: Arc::new(Notify::new()), release_open: Arc::new(Notify::new()), on_watch: Mutex::new(None), report: Mutex::new(None) })
    }
    fn term(&self, no: usize) -> Arc<FakeTerm> {
        self.terms.lock().unwrap()[no].clone()
    }
    fn calls(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl TerminalBackend for Fake {
    fn preflight<'a>(&'a self, _target: &'a TerminalTarget) -> BoxFut<'a, Result<Option<String>, String>> {
        Box::pin(async move {
            if self.opts.preflight.is_none() && self.opts.preflight_throws.is_none() {
                return Ok(None);
            }
            push(&self.log, "preflight");
            match &self.opts.preflight_throws {
                Some(message) => Err(message.clone()),
                None => Ok(self.opts.preflight.clone()),
            }
        })
    }
    fn prepare<'a>(&'a self, target: &'a TerminalTarget, gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async move {
            push(&self.log, format!("prepare:{}:gw={}", target.sandbox_id, gateway.is_some()));
            if self.opts.hold {
                self.release.notified().await;
            }
            if self.opts.prepare_panics {
                panic!("준비가 패닉했다(시험용)");
            }
            if let Some(message) = &self.opts.prepare_throws {
                return Err(message.clone());
            }
            Ok(format!("{}-place", target.sandbox_id))
        })
    }
    fn open<'a>(&'a self, place: &'a str, options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        Box::pin(async move {
            let prompt = options.initial_prompt.as_ref().map(|p| serde_json::to_string(p).unwrap()).unwrap_or_else(|| "none".into());
            let resume = options.resume_conversation.as_ref().map(|p| serde_json::to_string(p).unwrap()).unwrap_or_else(|| "none".into());
            push(&self.log, format!("open:{place}:{}:{}x{}:prompt={prompt}:resume={resume}", options.id, options.size.cols, options.size.rows));
            if self.opts.hold_open {
                self.release_open.notified().await;
            }
            let mut terms = self.terms.lock().unwrap();
            let term = Arc::new(FakeTerm { no: terms.len(), log: self.log.clone(), on_data: options.on_data.clone(), on_exit: options.on_exit.clone() });
            terms.push(term.clone());
            drop(terms);
            for item in &self.opts.during_open {
                match item {
                    DuringOpen::Data(bytes) => (options.on_data)(bytes.clone()),
                    DuringOpen::Exit(code) => (options.on_exit)(*code),
                }
            }
            Ok(term as Arc<dyn PtyHandle>)
        })
    }
    fn remove<'a>(&'a self, sandbox_id: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            push(&self.log, format!("remove:{sandbox_id}"));
            if self.opts.remove_throws {
                Err("remove failed".into())
            } else {
                Ok(())
            }
        })
    }
    fn reachable<'a>(&'a self, place: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async move {
            push(&self.log, format!("reachable:{place}"));
            !self.opts.unreachable
        })
    }
    fn unreachable_message(&self) -> String {
        "관문에 닿지 못합니다(시험용 글)".into()
    }
    fn accepts_initial_prompt(&self) -> bool {
        self.opts.accepts_prompt
    }
    fn accepts_resume(&self) -> bool {
        self.opts.accepts_resume
    }
    fn foreground(&self, place: &str, _handle: &Arc<dyn PtyHandle>) -> Foreground {
        if self.opts.foreground_panics {
            panic!("앞 프로세스 판정이 패닉했다(시험용)");
        }
        match self.opts.foreground {
            Some(value) => {
                push(&self.log, format!("foreground:{place}"));
                value
            }
            None => Foreground::Unknown,
        }
    }
    fn watch(&self, place: &str, _handle: Arc<dyn PtyHandle>, _target: &TerminalTarget, report: Arc<dyn Fn(String) + Send + Sync>) -> Option<WatchStop> {
        if let Some(hook) = self.on_watch.lock().unwrap().as_ref() {
            hook();
        }
        if !self.opts.watch {
            return None;
        }
        push(&self.log, format!("watch:start:{place}"));
        *self.report.lock().unwrap() = Some(report);
        let log = self.log.clone();
        Some(Box::new(move || push(&log, "watch:stop")))
    }
}

fn target(sandbox: &str, alive: Option<Arc<AtomicBool>>, log: &Log, gateway: bool, resume: Option<&str>) -> Arc<TerminalTarget> {
    let mut target = TerminalTarget { sandbox_id: sandbox.to_string(), root: "/work/root".into(), ..Default::default() };
    if let Some(alive) = alive {
        target.alive = Some(Arc::new(move || alive.load(Ordering::SeqCst)));
    }
    if gateway {
        let log = log.clone();
        target.gateway = Some(Arc::new(move || {
            let log = log.clone();
            Box::pin(async move {
                push(&log, "gateway");
                Ok("gw".to_string())
            })
        }));
    }
    if let Some(resume) = resume {
        let (log, resume) = (log.clone(), resume.to_string());
        target.resume_conversation = Some(Arc::new(move || {
            push(&log, "resume-lookup");
            Some(resume.clone())
        }));
    }
    let violation_log = log.clone();
    target.on_violation = Some(Arc::new(move |reason: &str| push(&violation_log, format!("violation:{reason}"))));
    Arc::new(target)
}

fn compact(json: String) -> String {
    if json.encode_utf16().count() > 2000 {
        let digest = Sha256::digest(json.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        return format!("<{}:{hex}>", json.encode_utf16().count());
    }
    json
}

fn num(value: &Value) -> Option<f64> {
    value.as_f64()
}

fn size_of(step: &Value) -> SizeRequest {
    SizeRequest { cols: step.get("cols").and_then(num), rows: step.get("rows").and_then(num) }
}

fn repeat_or(step: &Value, key: &str) -> Option<String> {
    if let Some(repeat) = step.get("repeat") {
        return Some(repeat["text"].as_str().unwrap().repeat(repeat["count"].as_u64().unwrap() as usize));
    }
    step.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

fn error_json(error: &TerminalError) -> Value {
    json!({"error": {"status": error.status, "message": error.message}})
}

enum Pending {
    Open(BoxFut<'static, Result<jangseung_server::engine::terminal_core::OpenOutcome, TerminalError>>),
    Dispose(BoxFut<'static, ()>),
}

async fn run_scenario(index: usize, scenario: &Value) -> (Value, Value) {
    let spec = &scenario["backend"];
    let flag = |key: &str| spec.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
    let text = |key: &str| spec.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let fake = Fake::new(FakeOpts {
        hold: flag("hold"),
        preflight: text("preflight"),
        preflight_throws: text("preflightThrows"),
        prepare_throws: text("prepareThrows"),
        gateway_throws: text("gatewayThrows"),
        unreachable: flag("unreachable"),
        accepts_prompt: flag("acceptsPrompt"),
        accepts_resume: flag("acceptsResume"),
        watch: flag("watch"),
        remove_throws: flag("removeThrows"),
        ..Default::default()
    });
    let core = TerminalCore::default();
    let alive = Arc::new(AtomicBool::new(true));
    let events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mut subs: Vec<(String, jangseung_server::engine::terminal_core::Subscription)> = Vec::new();
    let mut pending: HashMap<String, Pending> = HashMap::new();
    let mut results: Vec<Value> = Vec::new();
    let spec_target = &scenario["target"];
    let default_sandbox = spec_target["sandbox"].as_str().unwrap_or("sb1").to_string();
    let gateway = spec_target["gateway"].as_bool().unwrap_or(false);
    let resume = spec_target["resume"].as_str().map(str::to_string);
    let session = |step: &Value| format!("vec-{index}-{}", step["session"].as_str().unwrap_or("a"));
    // 관문을 못 띄우는 사례: 가짜 관문이 던진다
    let gateway_throws = fake.opts.gateway_throws.clone();

    let make_target = |sandbox: &str| -> Arc<TerminalTarget> {
        let base = target(sandbox, Some(alive.clone()), &fake.log, gateway, resume.as_deref());
        if let Some(message) = gateway_throws.clone() {
            let mut t = (*base).clone();
            let log = fake.log.clone();
            t.gateway = Some(Arc::new(move || {
                let (log, message) = (log.clone(), message.clone());
                Box::pin(async move {
                    push(&log, "gateway");
                    Err(message)
                })
            }));
            return Arc::new(t);
        }
        base
    };

    for step in scenario["steps"].as_array().unwrap() {
        let id = session(step);
        let mut result = Value::Null;
        let op = step["op"].as_str().unwrap();
        match op {
            "subscribe" => {
                let sub = step["sub"].as_str().unwrap().to_string();
                let (events, name) = (events.clone(), sub.clone());
                let subscription = core.subscribe(&id, move |message| {
                    events.lock().unwrap().push(json!({"sub": name, "json": compact(message.to_json())}));
                    true
                });
                subs.push((sub, subscription));
            }
            "unsubscribe" => {
                let sub = step["sub"].as_str().unwrap();
                if let Some(pos) = subs.iter().position(|(name, _)| name == sub) {
                    subs.remove(pos);
                }
            }
            "open" => {
                let sandbox = step["sandbox"].as_str().unwrap_or(&default_sandbox).to_string();
                let prompt = step.get("prompt").and_then(|v| v.as_str()).map(str::to_string);
                let call = core.open(&id, make_target(&sandbox), size_of(step), fake.clone(), prompt);
                if let Some(name) = step["call"].as_str() {
                    pending.insert(name.to_string(), Pending::Open(call));
                } else {
                    result = match call.await {
                        Ok(outcome) => json!({"ok": {"initialPromptUsed": outcome.initial_prompt_used}}),
                        Err(error) => error_json(&error),
                    };
                }
            }
            "await" => {
                result = match pending.remove(step["call"].as_str().unwrap()).unwrap() {
                    Pending::Open(call) => match call.await {
                        Ok(outcome) => json!({"ok": {"initialPromptUsed": outcome.initial_prompt_used}}),
                        Err(error) => error_json(&error),
                    },
                    Pending::Dispose(call) => {
                        call.await;
                        json!({"ok": null})
                    }
                };
            }
            "release" => fake.release.notify_one(),
            "setAlive" => alive.store(step["value"].as_bool().unwrap(), Ordering::SeqCst),
            "emit" => {
                let term = fake.term(step["term"].as_u64().unwrap_or(0) as usize);
                let bytes = match repeat_or(step, "text") {
                    Some(text) => text.into_bytes(),
                    None => step["bytes"].as_array().unwrap().iter().map(|b| b.as_u64().unwrap() as u8).collect(),
                };
                (term.on_data)(bytes);
            }
            "exit" => {
                let term = fake.term(step["term"].as_u64().unwrap_or(0) as usize);
                (term.on_exit)(step["code"].as_i64().map(|c| c as i32));
            }
            "input" => {
                let data = repeat_or(step, "data").unwrap();
                result = match core.write(&id, &data) {
                    Ok(()) => json!({"ok": null}),
                    Err(error) => error_json(&error),
                };
            }
            "interrupt" => {
                core.interrupt(&id).unwrap();
            }
            "resize" => core.resize(&id, size_of(step)).unwrap(),
            "close" => core.close(&id),
            "dispose" => {
                let sandbox = step["sandbox"].as_str().unwrap_or(&default_sandbox).to_string();
                let call = core.dispose(&id, &sandbox, fake.clone());
                if let Some(name) = step["call"].as_str() {
                    pending.insert(name.to_string(), Pending::Dispose(call));
                } else {
                    call.await;
                }
            }
            "cli" => core.note_cli(&id, step["alive"].as_bool().unwrap()),
            "warn" => core.warn(&id, step["message"].as_str().unwrap()),
            "violation" => {
                let report = fake.report.lock().unwrap().clone();
                if let Some(report) = report {
                    report(step["reason"].as_str().unwrap().to_string());
                }
            }
            "presence" => {
                result = match core.presence(&id) {
                    Some(presence) => json!({"cliAlive": presence.cli_alive, "pending": presence.start_pending_since.is_some()}),
                    None => Value::Null,
                };
            }
            other => panic!("모르는 단계: {other}"),
        }
        settle().await;
        results.push(result);
    }

    // 생성기와 같은 마무리: 구독을 풀고 세션마다 정리한다(첫 등장 순서)
    subs.clear();
    let mut seen = Vec::new();
    for step in scenario["steps"].as_array().unwrap() {
        let key = step["session"].as_str().unwrap_or("a").to_string();
        if !seen.contains(&key) {
            seen.push(key);
        }
    }
    for key in seen {
        core.dispose(&format!("vec-{index}-{key}"), &default_sandbox, fake.clone()).await;
    }

    let events = events.lock().unwrap().clone();
    (json!({"events": events, "calls": fake.calls(), "results": results}), scenario["expect"].clone())
}

#[tokio::test(flavor = "current_thread")]
async fn rust_matches_node_message_streams_call_logs_and_results() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let scenarios = vectors["scenarios"].as_array().unwrap();
    assert!(scenarios.len() >= 29, "사례가 줄었다");
    let mut failures = Vec::new();
    for (index, scenario) in scenarios.iter().enumerate() {
        // 멈춰 버리는 변이가 시험 전체를 붙잡지 않게 사례마다 상한을 둔다
        let Ok((got, want)) = tokio::time::timeout(Duration::from_secs(20), run_scenario(index + 1, scenario)).await else {
            failures.push(format!("{}: 20초 안에 끝나지 않았다", scenario["name"].as_str().unwrap()));
            continue;
        };
        if got != want {
            let name = scenario["name"].as_str().unwrap();
            // 처음 달라지는 자리만 보인다
            let mut detail = String::new();
            for key in ["results", "calls", "events"] {
                if got[key] != want[key] {
                    let (g, w) = (got[key].as_array().unwrap(), want[key].as_array().unwrap());
                    let at = (0..g.len().max(w.len())).find(|i| g.get(*i) != w.get(*i)).unwrap_or(0);
                    detail.push_str(&format!("\n  {key}[{at}]\n    rust: {}\n    node: {}", g.get(at).map(|v| v.to_string()).unwrap_or("(없음)".into()), w.get(at).map(|v| v.to_string()).unwrap_or("(없음)".into())));
                }
            }
            failures.push(format!("{name}{detail}"));
        }
    }
    assert!(failures.is_empty(), "Node와 다른 사례 {}개:\n{}", failures.len(), failures.join("\n"));
}

// ───────────────────────── Rust만의 시험 ─────────────────────────

fn open_target(sandbox: &str) -> Arc<TerminalTarget> {
    target(sandbox, None, &Arc::new(Mutex::new(Vec::new())), false, None)
}

fn dflt() -> SizeRequest {
    SizeRequest { cols: Some(100.0), rows: Some(30.0) }
}

fn collect(core: &TerminalCore, session: &str) -> (jangseung_server::engine::terminal_core::Subscription, Arc<Mutex<Vec<TerminalMessage>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    let subscription = core.subscribe(session, move |m| {
        sink.lock().unwrap().push(m.clone());
        true
    });
    (subscription, seen)
}

#[tokio::test(flavor = "current_thread")]
async fn old_terminals_late_output_is_dropped_after_reopen() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts::default());
    core.open("s", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    core.close("s");
    core.open("s", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    let (_sub, seen) = collect(&core, "s");
    (fake.term(0).on_data)(b"old-late".to_vec());
    (fake.term(1).on_data)(b"new".to_vec());
    let messages = seen.lock().unwrap().clone();
    let data: Vec<_> = messages.iter().filter_map(|m| if let TerminalMessage::Data(d) = m { Some(d.clone()) } else { None }).collect();
    assert_eq!(data, vec![b"new".to_vec()], "옛 터미널의 늦은 출력이 새 재생 버퍼에 섞였다");
}

#[tokio::test(flavor = "current_thread")]
async fn output_and_exit_while_the_pty_is_being_created_are_not_lost() {
    let core = TerminalCore::default();
    let (_sub, seen) = collect(&core, "s");
    let fake = Fake::new(FakeOpts { during_open: vec![DuringOpen::Data(b"hello".to_vec()), DuringOpen::Data(b" world".to_vec())], ..Default::default() });
    core.open("s", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    let kinds: Vec<_> = seen.lock().unwrap().iter().map(|m| m.to_json()).collect();
    assert_eq!(
        kinds,
        vec![
            r#"{"kind":"status","state":"closed"}"#,
            r#"{"kind":"cli","alive":false}"#,
            r#"{"kind":"status","state":"opening"}"#,
            r#"{"kind":"data","data":"aGVsbG8="}"#,
            r#"{"kind":"data","data":"IHdvcmxk"}"#,
            r#"{"kind":"status","state":"open"}"#,
        ]
    );
    // 만드는 동안 이미 끝난 터미널: exit를 알리고 open은 말하지 않으며 열린 채 남지 않는다
    let core2 = TerminalCore::default();
    let (_sub2, seen2) = collect(&core2, "s");
    let fake2 = Fake::new(FakeOpts { during_open: vec![DuringOpen::Data(b"bye".to_vec()), DuringOpen::Exit(Some(3))], ..Default::default() });
    core2.open("s", open_target("sb"), dflt(), fake2.clone(), None).await.unwrap();
    let json: Vec<_> = seen2.lock().unwrap().iter().map(|m| m.to_json()).collect();
    assert_eq!(json[2..], [r#"{"kind":"status","state":"opening"}"#, r#"{"kind":"data","data":"Ynll"}"#, r#"{"kind":"exit","code":3}"#]);
    assert_eq!(core2.write("s", "x").unwrap_err().status, 409);
}

#[tokio::test(flavor = "current_thread")]
async fn dispose_all_closes_every_live_terminal_and_refuses_later_opens() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts::default());
    for session in ["a", "b", "c"] {
        core.open(session, open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    }
    core.close("b");
    assert_eq!(core.dispose_all(), 2, "살아 있는 터미널만 센다");
    let closes: Vec<_> = fake.calls().into_iter().filter(|c| c.ends_with(":close")).collect();
    assert_eq!(closes.len(), 3, "b는 먼저 닫았고 a·c가 닫혔다");
    assert_eq!(core.write("a", "x").unwrap_err().status, 409);
    let refused = core.open("d", open_target("sb"), dflt(), fake.clone(), None).await.unwrap_err();
    assert_eq!(refused.status, 502);
    assert!(refused.message.contains("종료되는 중"));
    assert_eq!(core.dispose_all(), 0, "두 번 불러도 안전하다");
}

#[tokio::test(flavor = "current_thread")]
async fn a_terminal_created_after_dispose_all_started_is_closed_when_it_lands() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts { hold: true, ..Default::default() });
    let call = core.open("a", open_target("sb"), dflt(), fake.clone(), None);
    settle().await;
    assert_eq!(core.dispose_all(), 0, "아직 만들지 않았다");
    fake.release.notify_one();
    let error = call.await.unwrap_err();
    assert!(error.message.contains("종료되는 중"), "{error}");
    settle().await;
    // 준비만 했고 PTY는 만들지 않았다(만든 뒤였다면 닫혔다)
    assert!(!fake.calls().iter().any(|c| c.starts_with("open:")), "{:?}", fake.calls());
    assert!(core.presence("a").is_some());
    let (_sub, seen) = collect(&core, "a");
    assert_eq!(seen.lock().unwrap()[0], TerminalMessage::Status { state: StatusState::Closed, message: None, size: None });
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_the_open_future_does_not_cancel_the_open() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts { hold: true, ..Default::default() });
    let call = core.open("a", open_target("sb"), dflt(), fake.clone(), None);
    settle().await;
    drop(call);
    fake.release.notify_one();
    settle().await;
    let (_sub, seen) = collect(&core, "a");
    assert!(matches!(seen.lock().unwrap()[0], TerminalMessage::Status { state: StatusState::Open, .. }));
    core.write("a", "alive").unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_the_dispose_future_still_finishes_the_cleanup() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts::default());
    core.open("a", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    drop(core.dispose("a", "sb", fake.clone()));
    settle().await;
    let calls = fake.calls();
    assert!(calls.contains(&"term0:close".to_string()) && calls.contains(&"remove:sb".to_string()), "{calls:?}");
    assert!(core.presence("a").is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn a_panic_while_opening_ends_as_an_error_and_clears_the_opening_mark() {
    let core = TerminalCore::default();
    let (_sub, seen) = collect(&core, "a");
    let bad = Fake::new(FakeOpts { prepare_panics: true, hold: true, ..Default::default() });
    let first = core.open("a", open_target("sb"), dflt(), bad.clone(), None);
    let second = core.open("a", open_target("sb"), dflt(), bad.clone(), None);
    bad.release.notify_one();
    let (e1, e2) = (first.await.unwrap_err(), second.await.unwrap_err());
    assert_eq!((e1.status, e2.status), (502, 502));
    assert_eq!(e1, e2, "기다리던 쪽도 같은 오류");
    assert!(e1.message.contains("내부 오류"), "{e1}");
    assert!(matches!(seen.lock().unwrap().last().unwrap(), TerminalMessage::Status { state: StatusState::Closed, message: Some(_), .. }));
    // 열기 표시가 남지 않아 다시 열 수 있다
    let good = Fake::new(FakeOpts::default());
    core.open("a", open_target("sb"), dflt(), good.clone(), None).await.unwrap();
    core.write("a", "ok").unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn a_panicking_or_closed_subscriber_does_not_hurt_the_others() {
    let core = TerminalCore::default();
    let _bad = core.subscribe("a", |m| {
        if matches!(m, TerminalMessage::Warning { .. }) {
            panic!("구독자가 패닉했다(시험용)");
        }
        true
    });
    let (gone, gone_rx) = core.subscribe_channel("a");
    drop(gone_rx);
    let (_good, seen) = collect(&core, "a");
    core.warn("a", "w1");
    core.warn("a", "w2");
    let warnings = seen.lock().unwrap().iter().filter(|m| matches!(m, TerminalMessage::Warning { .. })).count();
    assert_eq!(warnings, 2);
    // 패닉한 구독자 때문에 잠금이 오염돼도 이어서 쓴다
    let fake = Fake::new(FakeOpts::default());
    core.open("a", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    assert_eq!(core.dispose_all(), 1);
    drop(gone);
}

#[derive(Default)]
struct RecordingTap {
    log: Mutex<Vec<String>>,
}

impl OutputTap for RecordingTap {
    fn feed(&self, chunk: &[u8]) {
        self.log.lock().unwrap().push(format!("feed:{}", String::from_utf8_lossy(chunk)));
    }
    fn resize(&self, size: TerminalSize) {
        self.log.lock().unwrap().push(format!("resize:{}x{}", size.cols, size.rows));
    }
    fn cli_up(&self) {
        self.log.lock().unwrap().push("cli_up".into());
    }
    fn stop(&self) {
        self.log.lock().unwrap().push("stop".into());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_output_tap_sees_bytes_resizes_cli_and_stop() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts { during_open: vec![DuringOpen::Data(b"early".to_vec())], ..Default::default() });
    let tap = Arc::new(RecordingTap::default());
    let mut t = (*open_target("sb")).clone();
    t.tap = Some(tap.clone());
    core.open("a", Arc::new(t), dflt(), fake.clone(), None).await.unwrap();
    (fake.term(0).on_data)(b"live".to_vec());
    core.resize("a", SizeRequest { cols: Some(120.0), rows: Some(40.0) }).unwrap();
    core.note_cli("a", true);
    (fake.term(0).on_exit)(Some(0));
    assert_eq!(*tap.log.lock().unwrap(), ["feed:early", "feed:live", "resize:120x40", "cli_up", "stop"]);
}

#[tokio::test(flavor = "current_thread")]
async fn the_agents_changed_hook_fires_when_the_cli_flag_changes() {
    let count = Arc::new(Mutex::new(0));
    let sink = count.clone();
    let core = TerminalCore::new(Arc::new(|| 1), Arc::new(move || *sink.lock().unwrap() += 1));
    let fake = Fake::new(FakeOpts::default());
    core.open("a", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    core.note_cli("a", true);
    core.note_cli("a", true);
    core.close("a");
    assert_eq!(*count.lock().unwrap(), 2, "켜짐 한 번, 꺼짐 한 번");
}

// ── 진짜 PTY(sh만) ──

struct ShellBackend {
    script: String,
    cwd: String,
    pids: Mutex<Vec<u32>>,
}

impl TerminalBackend for ShellBackend {
    fn prepare<'a>(&'a self, _target: &'a TerminalTarget, _gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async { Ok(String::new()) })
    }
    fn open<'a>(&'a self, _place: &'a str, options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        Box::pin(async move {
            let handle = spawn_host_pty("/bin/sh", &["-c".to_string(), self.script.clone()], &self.cwd, &[("PATH".to_string(), "/usr/bin:/bin".to_string())], options)?;
            if let Some(pid) = handle.pid() {
                self.pids.lock().unwrap().push(pid);
            }
            Ok(handle)
        })
    }
    fn remove<'a>(&'a self, _sandbox_id: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn reachable<'a>(&'a self, _place: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async { true })
    }
    fn unreachable_message(&self) -> String {
        String::new()
    }
}

async fn wait_for(seen: &Arc<Mutex<Vec<TerminalMessage>>>, pred: impl Fn(&TerminalMessage) -> bool) -> bool {
    for _ in 0..200 {
        if seen.lock().unwrap().iter().any(&pred) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_real_pty_delivers_output_before_exit_and_the_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let core = TerminalCore::default();
    let (_sub, seen) = collect(&core, "s");
    let backend = Arc::new(ShellBackend { script: "printf 'hi-from-pty'; exit 3".into(), cwd: dir.path().to_string_lossy().into(), pids: Mutex::new(vec![]) });
    core.open("s", open_target("sb"), dflt(), backend, None).await.unwrap();
    assert!(wait_for(&seen, |m| matches!(m, TerminalMessage::Exit { code: Some(3) })).await, "exit 3을 받지 못했다");
    let messages = seen.lock().unwrap().clone();
    let exit_at = messages.iter().position(|m| matches!(m, TerminalMessage::Exit { .. })).unwrap();
    let all: Vec<u8> = messages[..exit_at].iter().filter_map(|m| if let TerminalMessage::Data(d) = m { Some(d.clone()) } else { None }).flatten().collect();
    assert!(String::from_utf8_lossy(&all).contains("hi-from-pty"), "마지막 출력이 종료보다 먼저 와야 한다: {:?}", String::from_utf8_lossy(&all));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispose_all_ends_a_real_child_process() {
    let dir = tempfile::tempdir().unwrap();
    let core = TerminalCore::default();
    let (_sub, seen) = collect(&core, "s");
    let backend = Arc::new(ShellBackend { script: "exec sleep 60".into(), cwd: dir.path().to_string_lossy().into(), pids: Mutex::new(vec![]) });
    core.open("s", open_target("sb"), dflt(), backend.clone(), None).await.unwrap();
    let pid = backend.pids.lock().unwrap()[0] as i32;
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "자식이 떠 있어야 한다");
    assert_eq!(core.dispose_all(), 1);
    // 닫는 즉시 closed가 가고, 자식은 SIGHUP으로 끝난다(PTY의 on_exit가 오고 프로세스가 사라진다)
    assert!(wait_for(&seen, |m| matches!(m, TerminalMessage::Status { state: StatusState::Closed, .. })).await);
    let mut gone = false;
    for _ in 0..100 {
        // 끝난 자식은 wait 스레드가 거둔다. kill(pid,0)이 실패하면 사라진 것이다
        if unsafe { libc::kill(pid, 0) } != 0 {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "dispose_all 뒤에도 자식 프로세스가 남았다");
}

#[tokio::test(flavor = "current_thread")]
async fn a_pty_that_lands_after_dispose_all_is_closed_at_once() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts { hold_open: true, ..Default::default() });
    let call = core.open("a", open_target("sb"), dflt(), fake.clone(), None);
    settle().await;
    assert!(fake.calls().iter().any(|c| c.starts_with("open:")), "PTY를 만드는 중이어야 한다");
    assert_eq!(core.dispose_all(), 0, "아직 설치 전이라 닫을 것이 없다");
    fake.release_open.notify_one();
    let error = call.await.unwrap_err();
    assert!(error.message.contains("종료되는 중"), "{error}");
    assert!(fake.calls().contains(&"term0:close".to_string()), "만들어진 PTY가 닫히지 않았다: {:?}", fake.calls());
    assert_eq!(core.write("a", "x").unwrap_err().status, 409);
}

#[test]
fn the_opening_mark_is_cleared_even_when_the_open_task_is_dropped() {
    // 여는 작업이 끝나지 않은 채 버려지는 경우(런타임이 내려감): 보호자의 Drop이 열기 표시를 푼다
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts { hold: true, ..Default::default() });
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let waiter = runtime.block_on(async {
        let first = core.open("a", open_target("sb"), dflt(), fake.clone(), None);
        settle().await;
        std::mem::forget(first);
        // 기다리는 쪽 하나를 더 만들어 둔다(런타임이 내려간 뒤 깨어난다)
        core.open("a", open_target("sb"), dflt(), fake.clone(), None)
    });
    drop(runtime);
    let (_sub, seen) = collect(&core, "a");
    assert!(matches!(seen.lock().unwrap()[0], TerminalMessage::Status { state: StatusState::Closed, .. }), "열기 표시가 남았다: {:?}", seen.lock().unwrap()[0]);
    let other = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let error = other.block_on(waiter).unwrap_err();
    assert_eq!(error.status, 502, "기다리던 쪽이 영영 기다리면 안 된다");
}

// ───────────────────────── 독립 검토 반영(#1589) ─────────────────────────

async fn wait_until(what: &str, cond: impl Fn() -> bool) {
    for _ in 0..400 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("조건에 닿지 못했다: {what}");
}

/// 갈고리에서 멈췄다가 풀리는 한 쌍(시간이 아니라 신호로 순서를 강제한다)
struct Gate {
    hit_rx: Mutex<std::sync::mpsc::Receiver<()>>,
    go_tx: Mutex<std::sync::mpsc::Sender<()>>,
}

fn pause_once_at(core: &TerminalCore, point: &'static str) -> Gate {
    let (hit_tx, hit_rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel();
    let (hit_tx, go_rx) = (Mutex::new(hit_tx), Mutex::new(go_rx));
    let fired = AtomicBool::new(false);
    core.__set_test_hook(Arc::new(move |p| {
        if p == point && !fired.swap(true, Ordering::SeqCst) {
            hit_tx.lock().unwrap().send(()).unwrap();
            go_rx.lock().unwrap().recv().unwrap();
        }
    }));
    Gate { hit_rx: Mutex::new(hit_rx), go_tx: Mutex::new(go_tx) }
}

impl Gate {
    fn wait_hit(&self) {
        self.hit_rx.lock().unwrap().recv().unwrap();
    }
    fn go(&self) {
        self.go_tx.lock().unwrap().send(()).unwrap();
    }
}

/// 1. 칸을 찾은 뒤 잠그기 전에 구독 해제가 그 칸을 표에서 지워도, 열기는 지워진 칸에 붙지 않는다
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cell_removed_between_lookup_and_lock_is_not_used_by_open() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts::default());
    let sub = core.subscribe("s", |_| true);
    let gate = pause_once_at(&core, "after_lookup");
    let opener = {
        let (core, fake, handle) = (core.clone(), fake.clone(), tokio::runtime::Handle::current());
        std::thread::spawn(move || {
            let _enter = handle.enter();
            core.open("s", open_target("sb"), dflt(), fake, None)
        })
    };
    gate.wait_hit();
    drop(sub); // 칸이 비었으니 표에서 지운다
    gate.go();
    opener.join().unwrap().await.unwrap();
    core.write("s", "x").expect("열린 터미널이 표에 있는 칸에 붙어야 한다");
    assert_eq!(core.dispose_all(), 1, "dispose_all이 닫지 못하는 PTY가 남았다");
    assert!(fake.calls().contains(&"term0:close".to_string()));
}

/// 1(구독 쪽). 지워진 칸에 새 구독자가 붙지 않는다: 그 뒤의 열기가 구독자에게 보인다
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subscriber_never_attaches_to_a_removed_cell() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts::default());
    let first = core.subscribe("s", |_| true);
    let gate = pause_once_at(&core, "after_lookup");
    let late = {
        let (core, seen) = (core.clone(), Arc::new(Mutex::new(Vec::<TerminalMessage>::new())));
        let sink = seen.clone();
        let handle = std::thread::spawn(move || (core.subscribe("s", move |m| { sink.lock().unwrap().push(m.clone()); true }), ()));
        (handle, seen)
    };
    gate.wait_hit();
    drop(first);
    gate.go();
    let (_late_sub, ()) = late.0.join().unwrap();
    core.open("s", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    assert!(late.1.lock().unwrap().iter().any(|m| matches!(m, TerminalMessage::Status { state: StatusState::Open, .. })), "늦게 붙은 구독자가 열기를 보지 못했다(지워진 칸에 붙었다)");
}

/// 2. 정리가 여는 일을 기다린 뒤 새 열기가 시작되면, 그 열기도 기다려 닫는다(지운 칸에 PTY가 남지 않는다)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispose_also_closes_an_open_that_started_after_its_wait() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts { hold: true, ..Default::default() });
    let first = core.open("s", open_target("sb"), dflt(), fake.clone(), None);
    wait_until("첫 prepare", || fake.calls().iter().any(|c| c.starts_with("prepare:"))).await;
    let gate = pause_once_at(&core, "dispose_after_wait");
    let disposed = core.dispose("s", "sb", fake.clone());
    fake.release.notify_one();
    first.await.unwrap();
    gate.wait_hit();
    (fake.term(0).on_exit)(Some(0));
    let second = core.open("s", open_target("sb"), dflt(), fake.clone(), None);
    wait_until("둘째 prepare", || fake.calls().iter().filter(|c| c.starts_with("prepare:")).count() == 2).await;
    gate.go();
    fake.release.notify_one();
    second.await.unwrap();
    disposed.await;
    assert!(fake.calls().contains(&"term1:close".to_string()), "정리 뒤에 닫히지 않은 PTY가 남았다: {:?}", fake.calls());
    assert_eq!(core.write("s", "x").unwrap_err().status, 409);
}

/// 6. 여는 작업을 띄우다 패닉해도(런타임 밖) 열기 표시가 남지 않는다
#[test]
fn a_panic_while_spawning_the_open_task_leaves_no_opening_mark() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts::default());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| core.open("s", open_target("sb"), dflt(), fake.clone(), None)));
    assert!(result.is_err(), "런타임 밖에서는 spawn이 패닉해야 이 시험이 뜻을 가진다");
    let (_sub, seen) = collect(&core, "s");
    assert!(matches!(seen.lock().unwrap()[0], TerminalMessage::Status { state: StatusState::Closed, .. }), "열기 표시가 남았다: {:?}", seen.lock().unwrap()[0]);
}

/// 8. PTY를 만드는 동안 온 출력에도 상한이 있다(재생 버퍼와 같은 규칙)
#[tokio::test(flavor = "current_thread")]
async fn output_while_the_pty_is_being_created_is_capped() {
    let core = TerminalCore::default();
    let (_sub, seen) = collect(&core, "s");
    let chunk = vec![b'x'; 300 * 1024];
    let fake = Fake::new(FakeOpts { during_open: vec![DuringOpen::Data(chunk.clone()), DuringOpen::Data(chunk.clone()), DuringOpen::Data(chunk)], ..Default::default() });
    core.open("s", open_target("sb"), dflt(), fake, None).await.unwrap();
    let data = seen.lock().unwrap().iter().filter(|m| matches!(m, TerminalMessage::Data(_))).count();
    assert_eq!(data, 1, "만드는 동안 쌓인 출력이 상한 없이 흘렀다");
}

/// 9. 패닉한 구독자는 치운다(다음 메시지에도 패닉한다)
#[tokio::test(flavor = "current_thread")]
async fn a_subscriber_that_panicked_is_removed() {
    let core = TerminalCore::default();
    let calls = Arc::new(Mutex::new(0));
    let sink = calls.clone();
    let _bad = core.subscribe("a", move |m| {
        if matches!(m, TerminalMessage::Warning { .. }) {
            *sink.lock().unwrap() += 1;
            panic!("구독자가 패닉했다(시험용)");
        }
        true
    });
    core.warn("a", "w1");
    core.warn("a", "w2");
    assert_eq!(*calls.lock().unwrap(), 1, "패닉한 구독자가 계속 불린다");
}

/// 5. 설치 때 쌓인 출력이 먼저 갈고리에 넘어간다(그 사이에 온 새 출력이 앞서지 않는다)
struct BlockingTap {
    entered: Mutex<std::sync::mpsc::Sender<()>>,
    go: Mutex<std::sync::mpsc::Receiver<()>>,
    log: Mutex<Vec<String>>,
}

impl OutputTap for BlockingTap {
    fn feed(&self, chunk: &[u8]) {
        if chunk == b"early" {
            self.entered.lock().unwrap().send(()).unwrap();
            self.go.lock().unwrap().recv().unwrap();
        }
        self.log.lock().unwrap().push(String::from_utf8_lossy(chunk).to_string());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_output_reaches_the_tap_before_output_that_arrives_meanwhile() {
    let core = TerminalCore::default();
    let fake = Fake::new(FakeOpts { during_open: vec![DuringOpen::Data(b"early".to_vec())], ..Default::default() });
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel();
    let tap = Arc::new(BlockingTap { entered: Mutex::new(entered_tx), go: Mutex::new(go_rx), log: Mutex::new(vec![]) });
    let mut t = (*open_target("sb")).clone();
    t.tap = Some(tap.clone());
    let call = core.open("s", Arc::new(t), dflt(), fake.clone(), None);
    entered_rx.recv().unwrap(); // 설치를 마친 작업이 첫 출력을 갈고리에 넘기는 중이다
    (fake.term(0).on_data)(b"live".to_vec());
    go_tx.send(()).unwrap();
    call.await.unwrap();
    wait_until("갈고리 둘", || tap.log.lock().unwrap().len() == 2).await;
    assert_eq!(*tap.log.lock().unwrap(), ["early", "live"]);
}

/// 4(Node와 같은 모양을 못 박는다). 감시를 시작하는 사이 터미널이 닫혀도 열기는 성공으로 끝나되
/// `open`을 말하지 않고 감시는 곧바로 멈춘다(Node는 `open`을 말한다 — ADR-273에 적었다)
#[tokio::test(flavor = "current_thread")]
async fn closing_while_the_watch_is_starting_ends_closed_and_stops_the_watch() {
    let core = TerminalCore::default();
    let (_sub, seen) = collect(&core, "s");
    let fake = Fake::new(FakeOpts { watch: true, ..Default::default() });
    let closer = core.clone();
    *fake.on_watch.lock().unwrap() = Some(Box::new(move || closer.close("s")));
    core.open("s", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    assert!(!seen.lock().unwrap().iter().any(|m| matches!(m, TerminalMessage::Status { state: StatusState::Open, .. })), "닫힌 터미널을 열렸다고 알렸다");
    assert!(fake.calls().contains(&"watch:stop".to_string()));
    assert_eq!(core.write("s", "x").unwrap_err().status, 409);
}

#[tokio::test(flavor = "current_thread")]
async fn a_failed_opens_undo_runs_while_the_opening_mark_is_held() {
    // 열기가 실패한 뒤의 되돌림(관문·폴더 지우기)은 열기 표시를 쥔 채 돈다: 그 사이에 온 새 열기는 새로 열지 않고 기다린다.
    // 표시를 먼저 풀면 새 열기가 관문을 띄운 뒤에 옛 되돌림이 그 관문을 지울 수 있다(커밋 보안 검토 지적, ADR-339)
    let core = TerminalCore::default();
    let bad = Fake::new(FakeOpts { unreachable: true, ..Default::default() });
    let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let mut failing = (*target("sb", None, &bad.log, true, None)).clone();
    failing.on_open_failed = Some({
        let (entered, release) = (entered.clone(), release.clone());
        Arc::new(move || {
            let (entered, release) = (entered.clone(), release.clone());
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
            })
        })
    });
    let first = tokio::spawn(core.open("a", Arc::new(failing), dflt(), bad.clone(), None));
    tokio::time::timeout(Duration::from_secs(5), entered.notified()).await.expect("열기가 실패했는데 되돌림을 부르지 않았다");
    assert!(core.is_active("a"), "되돌림이 도는 동안 열기 표시가 서 있어야 한다");
    let good = Fake::new(FakeOpts::default());
    let second = tokio::spawn(core.open("a", open_target("sb"), dflt(), good.clone(), None));
    settle().await;
    assert!(good.calls().is_empty(), "되돌림이 끝나기 전에 새 열기가 시작됐다: {:?}", good.calls());
    release.notify_one();
    assert_eq!(first.await.unwrap().unwrap_err().status, 502);
    assert_eq!(second.await.unwrap().unwrap_err().status, 502, "기다리던 쪽은 같은 실패를 받는다");
    // 되돌림이 끝난 뒤에는 다시 열 수 있다
    core.open("a", open_target("sb"), dflt(), good.clone(), None).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn a_panic_while_opening_still_runs_the_undo_before_releasing_the_mark() {
    let core = TerminalCore::default();
    let bad = Fake::new(FakeOpts { prepare_panics: true, ..Default::default() });
    let undone = Arc::new(AtomicBool::new(false));
    let mut failing = (*target("sb", None, &bad.log, true, None)).clone();
    failing.on_open_failed = Some({
        let undone = undone.clone();
        Arc::new(move || {
            let undone = undone.clone();
            Box::pin(async move { undone.store(true, Ordering::SeqCst) })
        })
    });
    assert_eq!(core.open("a", Arc::new(failing), dflt(), bad.clone(), None).await.unwrap_err().status, 502);
    assert!(undone.load(Ordering::SeqCst), "패닉한 열기도 되돌림을 돌려야 한다");
}

/// 앞 프로세스 판정(#1873)은 열린 터미널에서만 백엔드에 묻는다. 연 적 없거나 닫았거나 끝났으면, 그리고 백엔드가 패닉하면 모름이다
#[tokio::test(flavor = "current_thread")]
async fn the_foreground_is_asked_of_the_backend_only_while_a_terminal_is_open() {
    let core = TerminalCore::default();
    assert_eq!(core.foreground("s"), Foreground::Unknown, "연 적 없는 세션");
    let fake = Fake::new(FakeOpts { foreground: Some(Foreground::Shell), ..Default::default() });
    core.open("s", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    assert_eq!(core.foreground("s"), Foreground::Shell);
    assert!(fake.calls().contains(&"foreground:sb-place".to_owned()), "연 자리로 묻는다: {:?}", fake.calls());
    core.close("s");
    assert_eq!(core.foreground("s"), Foreground::Unknown, "닫은 터미널");

    core.open("s", open_target("sb"), dflt(), fake.clone(), None).await.unwrap();
    assert_eq!(core.foreground("s"), Foreground::Shell);
    (fake.term(1).on_exit)(Some(0));
    assert_eq!(core.foreground("s"), Foreground::Unknown, "끝난 터미널(pid·그룹 번호가 다른 프로세스에 다시 쓰였을 수 있다)");

    let plain = Fake::new(FakeOpts::default());
    core.open("p", open_target("sp"), dflt(), plain.clone(), None).await.unwrap();
    assert_eq!(core.foreground("p"), Foreground::Unknown, "판정을 주지 않는 백엔드");

    let panicking = Fake::new(FakeOpts { foreground_panics: true, ..Default::default() });
    core.open("q", open_target("sq"), dflt(), panicking.clone(), None).await.unwrap();
    assert_eq!(core.foreground("q"), Foreground::Unknown, "패닉하면 모름");
    core.write("q", "x").unwrap();
}
