//! 세션 터미널 상태기계(ADR-273, #1589). `apps/studio/lib/server/session-terminal.ts`의 상태 부분을 옮긴 모듈이다. **어디에도 잇지 않았다**(라우트·SSE·관문·감시·훅은 뒤 조각).
//!
//! 담은 것: 세션마다 하나인 상태(재생 버퍼, 구독자, 열기, CLI 표시), 열기의 동시성(같은 세션의 동시 열기는 한 번만 만들고 나머지는 같은 결과를 기다린다),
//! 입력·크기·닫기·정리, 옛 터미널의 늦은 종료가 새 터미널을 지우지 않게 하는 세대 번호, 서버 종료 때 살아 있는 PTY를 모두 닫는 `dispose_all`.
//! 실제 PTY를 만들고 자리를 준비하는 일은 `TerminalBackend`가 맡는다(이 조각에서는 시험용 가짜만 쓴다).
//!
//! 잠금 규칙(데드락·남는 것을 막으려고 정했다)
//! - 세션 표(`map`)와 세션 상태(`Cell`)는 표준 `Mutex`다. 둘을 함께 쥐는 곳은 `unsubscribe`뿐이고 순서는 표 → 상태다. 상태를 쥔 채 표를 잡지 않는다.
//! - 잠금을 쥔 채 부르는 바깥 코드는 구독자 콜백뿐이다. 이 콜백은 코어를 다시 부르면 안 된다(채널로 넘기기만 한다). (`resume_conversation`·`alive`·`gateway`는 여는 작업 안에서 잠금 없이 부른다.)
//! - 표에서 칸을 지우는 쪽(`unsubscribe`·`dispose`)은 표 잠금 안에서 칸의 `removed`를 세운다. 칸을 찾은 쪽(`with_cell`)은 칸을 잠근 뒤 `removed`를 보고 처음부터 다시 한다.
//!   PTY 쓰기·크기·닫기, 감시 멈춤, 입력창 갈고리는 잠금을 놓은 뒤에 부른다(`Effects`).
//! - 잠금은 오염(panic)돼도 그대로 쓴다. 패닉한 콜백 하나가 `dispose_all`을 막지 않게 한다.
//!
//! 이 Future가 버려지면: 열기 작업은 `tokio::spawn`한 별도 작업이라 부른 쪽이 Future를 버려도 끝까지 간다. 정리(`dispose`)도 같다.
//! 패닉하면: 열기 작업은 `CatchPanic`으로 감싸 오류로 닫고, 열기 표시(`opening`)는 `Drop` 보호자가 늘 풀며 기다리던 쪽에 오류를 알린다.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine as _;
use tokio::sync::{mpsc, watch};

use super::create_run::CatchPanic;
use super::terminal_draft::{clear_leftover_in_file, DraftKeeper, DraftSetup, DraftTap, InputState, LeftoverFn, WriteFn};
use super::terminal_scrollback::{load_scrollback_replay, settle_stops, ScrollbackKeeper, ScrollbackSetup, ScrollbackTap, TapPair};

/// 다시 연결한 화면에 되돌려 줄 최근 출력의 상한(Node `REPLAY_BYTES`)
pub const REPLAY_BYTES: usize = 512 * 1024;
/// 한 번에 받는 입력의 상한, UTF-8 바이트(Node `MAX_TERMINAL_INPUT`)
pub const MAX_TERMINAL_INPUT: usize = 256 * 1024;
/// 터미널 id(Node `TERMINAL_ID`)
pub const TERMINAL_ID: &str = "main";

const MIN_COLS: f64 = 20.0;
const MAX_COLS: f64 = 400.0;
const MIN_ROWS: f64 = 5.0;
const MAX_ROWS: f64 = 200.0;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

// ───────────────────────── 값 ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

/// `clampTerminalSize`와 같다: 숫자가 아니거나 유한하지 않으면 기본(100x30), 아니면 내림한 뒤 cols 20..400·rows 5..200으로 자른다.
/// JS의 `Math.floor`·`Math.min/max`와 같은 순서다. `None`은 숫자가 아닌 값(문자열·null·없음)이다
pub fn clamp_size(cols: Option<f64>, rows: Option<f64>) -> TerminalSize {
    fn one(value: Option<f64>, min: f64, max: f64, fallback: f64) -> u16 {
        let number = match value {
            Some(v) if v.is_finite() => v.floor(),
            _ => fallback,
        };
        number.max(min).min(max) as u16
    }
    TerminalSize { cols: one(cols, MIN_COLS, MAX_COLS, 100.0), rows: one(rows, MIN_ROWS, MAX_ROWS, 30.0) }
}

/// 열기·크기 요청의 날 값(검사 전). 숫자가 아니면 `None`
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SizeRequest {
    pub cols: Option<f64>,
    pub rows: Option<f64>,
}

impl SizeRequest {
    fn clamp(self) -> TerminalSize {
        clamp_size(self.cols, self.rows)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusState {
    Closed,
    Opening,
    Open,
}

impl StatusState {
    fn as_str(self) -> &'static str {
        match self {
            StatusState::Closed => "closed",
            StatusState::Opening => "opening",
            StatusState::Open => "open",
        }
    }
}

/// 화면에 가는 메시지. `to_json`이 Node의 `JSON.stringify(message)`와 같은 글자(키 순서 포함)를 낸다
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalMessage {
    /// 출력 바이트(JSON에서는 base64)
    Data(Vec<u8>),
    Status { state: StatusState, message: Option<String>, size: Option<TerminalSize> },
    Exit { code: Option<i32> },
    Cli { alive: bool },
    Warning { message: String },
}

fn json_str(text: &str) -> String {
    serde_json::to_string(text).expect("문자열은 늘 JSON이 된다")
}

impl TerminalMessage {
    pub fn to_json(&self) -> String {
        match self {
            TerminalMessage::Data(bytes) => format!("{{\"kind\":\"data\",\"data\":\"{}\"}}", base64::engine::general_purpose::STANDARD.encode(bytes)),
            TerminalMessage::Status { state, message, size } => {
                let mut out = format!("{{\"kind\":\"status\",\"state\":\"{}\"", state.as_str());
                if let Some(message) = message {
                    out.push_str(&format!(",\"message\":{}", json_str(message)));
                }
                if let Some(size) = size {
                    out.push_str(&format!(",\"size\":{{\"cols\":{},\"rows\":{}}}", size.cols, size.rows));
                }
                out.push('}');
                out
            }
            TerminalMessage::Exit { code } => match code {
                Some(code) => format!("{{\"kind\":\"exit\",\"code\":{code}}}"),
                None => "{\"kind\":\"exit\",\"code\":null}".to_string(),
            },
            TerminalMessage::Cli { alive } => format!("{{\"kind\":\"cli\",\"alive\":{alive}}}"),
            TerminalMessage::Warning { message } => format!("{{\"kind\":\"warning\",\"message\":{}}}", json_str(message)),
        }
    }
}

/// Node의 `StudioError`에 해당하는 오류(상태 코드와 글)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalError {
    pub status: u16,
    pub message: String,
}

impl TerminalError {
    fn new(status: u16, message: impl Into<String>) -> Self {
        TerminalError { status, message: message.into() }
    }
}

impl std::fmt::Display for TerminalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.status, self.message)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenOutcome {
    pub initial_prompt_used: bool,
}

// ───────────────────────── 백엔드 ─────────────────────────

/// 열린 PTY. 메서드는 모두 동기다(portable-pty가 blocking I/O). 코어는 잠금을 놓은 뒤에 부른다
pub trait PtyHandle: Send + Sync {
    fn write(&self, data: &[u8]) -> io::Result<()>;
    fn resize(&self, cols: u16, rows: u16) -> io::Result<()>;
    /// 자식을 닫는다(PTY는 SIGHUP). 여러 번 불려도 안전해야 한다
    fn close(&self);
    fn pid(&self) -> Option<u32> {
        None
    }
    /// 앞(전경) 프로세스 그룹 번호(tcgetpgrp, #1873). 모르면 `None`
    fn foreground_process_group(&self) -> Option<i32> {
        None
    }
}

/// 터미널의 앞(전경) 프로세스가 무엇인가(#1873, Node `HostForeground`). `Shell`은 "앞에 돌던 CLI가 끝나 셸로 돌아왔다"는 확인이다
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foreground {
    Cli,
    Shell,
    Other,
    Unknown,
}

/// 쓰다 만 글(DraftKeeper, T7)이 붙을 자리: 출력 바이트를 넘겨받는 갈고리. 코어는 잠금 밖에서 부른다
pub trait OutputTap: Send + Sync {
    fn feed(&self, _chunk: &[u8]) {}
    fn resize(&self, _size: TerminalSize) {}
    /// CLI가 떴다고 알려 왔다(되살릴 글을 넣을 때)
    fn cli_up(&self) {}
    /// 터미널이 닫히거나 끝났다
    fn stop(&self) {}
}

/// 감시를 멈추는 함수(한 번만 불린다)
pub type WatchStop = Box<dyn FnOnce() + Send>;

/// 열 터미널에 대한 값(Node `TerminalTarget`에서 코어가 쓰는 것과 백엔드가 읽는 일반 값)
#[derive(Default, Clone)]
pub struct TerminalTarget {
    pub sandbox_id: String,
    /// 작업 복사본(호스트 경로). 코어는 읽지 않고 백엔드에 넘기기만 한다
    pub root: String,
    pub cli: Option<String>,
    pub model: Option<String>,
    /// 세션이 아직 살아 있는가. 없으면 늘 살아 있다
    pub alive: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// 관문을 띄우고 주소(백엔드가 읽는 불투명한 글)를 돌려준다. 던지면 열기가 실패한다
    pub gateway: Option<Arc<dyn Fn() -> BoxFut<'static, Result<String, String>> + Send + Sync>>,
    /// 이어 붙일 지난 CLI 대화 id
    pub resume_conversation: Option<Arc<dyn Fn() -> Option<String> + Send + Sync>>,
    /// 감시가 위반을 찾았을 때
    pub on_violation: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    /// 출력 바이트 갈고리(T7)
    pub tap: Option<Arc<dyn OutputTap>>,
    /// 화면 꼬리의 저장·재생(T7b). 있으면 열 때 지난 화면을 읽어 재생 맨 앞에 두고 지킴이를 갈고리로 단다
    pub scrollback: Option<ScrollbackSetup>,
    /// 입력창에 쓰다 만 글의 저장·되살림(T7c, ADR-369). 있고 백엔드가 이어 붙이기를 받으면(이 컴퓨터 방식) 지킴이를 갈고리로 단다
    pub draft: Option<DraftSetup>,
    /// 열기가 실패하면(패닉 포함) 열기 표시를 풀기 **전에** 부른다: 부르는 쪽이 만든 것(관문·폴더)을 되돌린다. 표시를 쥔 채라 그 사이의 새 열기는 기다린다
    pub on_open_failed: Option<Arc<dyn Fn() -> BoxFut<'static, ()> + Send + Sync>>,
}

pub struct OpenOptions {
    pub id: String,
    pub size: TerminalSize,
    pub initial_prompt: Option<String>,
    pub resume_conversation: Option<String>,
    /// 출력 덩어리마다. 백엔드는 PTY의 읽기 스레드에서 부른다
    pub on_data: Arc<dyn Fn(Vec<u8>) + Send + Sync>,
    /// 끝났을 때 한 번(종료 코드, 모르면 None). 마지막 출력(on_data) 뒤에 부른다
    pub on_exit: Arc<dyn Fn(Option<i32>) + Send + Sync>,
}

/// 터미널을 여는 자리(Node `TerminalBackend`). 오류는 사람이 읽을 글이다
pub trait TerminalBackend: Send + Sync {
    /// 띄우기 전 검사. `Ok(Some(까닭))`이면 409로 거절하고, 던지면(Err) 502다. 읽지 못한 것은 괜찮다고 말하지 않는다
    fn preflight<'a>(&'a self, _target: &'a TerminalTarget) -> BoxFut<'a, Result<Option<String>, String>> {
        Box::pin(async { Ok(None) })
    }
    fn prepare<'a>(&'a self, target: &'a TerminalTarget, gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>>;
    fn open<'a>(&'a self, place: &'a str, options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>>;
    fn remove<'a>(&'a self, sandbox_id: &'a str) -> BoxFut<'a, Result<(), String>>;
    fn reachable<'a>(&'a self, place: &'a str) -> BoxFut<'a, bool>;
    fn unreachable_message(&self) -> String;
    fn accepts_initial_prompt(&self) -> bool {
        false
    }
    fn accepts_resume(&self) -> bool {
        false
    }
    /// 열린 터미널의 앞(전경) 프로세스(#1873, Node `backend.foreground`). 동기다(상태 목록이 부른다). 기본은 모름
    fn foreground(&self, _place: &str, _handle: &Arc<dyn PtyHandle>) -> Foreground {
        Foreground::Unknown
    }
    /// 열린 터미널을 감시한다(T4). 기본은 감시 없음
    fn watch(&self, _place: &str, _handle: Arc<dyn PtyHandle>, _target: &TerminalTarget, _report: Arc<dyn Fn(String) + Send + Sync>) -> Option<WatchStop> {
        None
    }
}

impl PtyHandle for jangseung_io::pty::HostPty {
    fn write(&self, data: &[u8]) -> io::Result<()> {
        jangseung_io::pty::HostPty::write(self, data)
    }
    fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        jangseung_io::pty::HostPty::resize(self, cols, rows)
    }
    fn close(&self) {
        let _ = jangseung_io::pty::HostPty::kill(self);
    }
    fn pid(&self) -> Option<u32> {
        jangseung_io::pty::HostPty::pid(self)
    }
    fn foreground_process_group(&self) -> Option<i32> {
        jangseung_io::pty::HostPty::foreground_process_group(self)
    }
}

/// 진짜 PTY를 열어 `OpenOptions`의 콜백에 잇는다(진짜 백엔드가 쓸 한 줄 어댑터. 이 조각에서는 어디에도 잇지 않고 시험만 부른다)
pub fn spawn_host_pty(file: &str, args: &[String], cwd: &str, env: &[(String, String)], options: OpenOptions) -> Result<Arc<dyn PtyHandle>, String> {
    let on_data = options.on_data.clone();
    let on_exit = options.on_exit.clone();
    let pty = jangseung_io::pty::open_host_pty(
        file,
        args,
        "xterm-256color",
        options.size.cols,
        options.size.rows,
        cwd,
        env,
        Arc::new(move |bytes| on_data(bytes)),
        Arc::new(move |code| on_exit(Some(code))),
    )
    .map_err(|error| error.to_string())?;
    Ok(Arc::new(pty))
}

// ───────────────────────── 상태 ─────────────────────────

type Listener = Box<dyn Fn(&TerminalMessage) -> bool + Send + Sync>;
type OpeningTx = Arc<watch::Sender<Option<Result<(), TerminalError>>>>;

struct Live {
    gen: u64,
    handle: Arc<dyn PtyHandle>,
    tap: Option<Arc<dyn OutputTap>>,
    /// 갈고리에 넘길 출력의 순서 줄. 설치 때 쌓인 출력과 그 뒤에 온 출력이 뒤바뀌지 않게 한다
    tap_queue: Arc<TapQueue>,
    watch_stop: Option<WatchStop>,
    /// 이 터미널의 앞 프로세스를 백엔드에 묻는다(#1873). 터미널이 끝나거나 닫히면 `Live`와 함께 사라진다
    foreground: Arc<dyn Fn() -> Foreground + Send + Sync>,
    /// 쓰다 만 글 지킴이(입력창을 읽는다). 터미널이 열려 있는 동안만 있다
    draft: Option<Arc<DraftKeeper>>,
}

/// 갈고리(`OutputTap::feed`)에 넘길 출력의 순서 줄. 줄에 넣는 일은 상태 잠금 안에서(순서가 정해진다), 넘기는 일은 잠금 밖에서 한 번에 한 쪽만 한다
#[derive(Default)]
struct TapQueue {
    inner: Mutex<(VecDeque<Vec<u8>>, bool)>,
}

impl TapQueue {
    fn lock(&self) -> MutexGuard<'_, (VecDeque<Vec<u8>>, bool)> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn push(&self, chunk: Vec<u8>) {
        self.lock().0.push_back(chunk);
    }

    /// 줄을 비운다. 이미 다른 쪽이 비우고 있으면 그쪽이 이어서 넘기므로 바로 돌아온다
    fn drain(&self, tap: &Arc<dyn OutputTap>) {
        {
            let mut queue = self.lock();
            if queue.1 {
                return;
            }
            queue.1 = true;
        }
        loop {
            let next = {
                let mut queue = self.lock();
                match queue.0.pop_front() {
                    Some(chunk) => chunk,
                    None => {
                        queue.1 = false;
                        return;
                    }
                }
            };
            if let Err(payload) = catch_unwind(AssertUnwindSafe(|| tap.feed(&next))) {
                log_panic("출력 갈고리(feed)", &payload);
            }
        }
    }
}

struct Incoming {
    gen: u64,
    chunks: VecDeque<Vec<u8>>,
    bytes: usize,
    early_exit: Option<Option<i32>>,
}

impl Incoming {
    /// 재생 버퍼와 같은 규칙(512KiB, 덩어리 단위, 하나뿐이면 안 버림)으로 상한을 둔다
    fn push(&mut self, chunk: Vec<u8>) {
        self.bytes += chunk.len();
        self.chunks.push_back(chunk);
        while self.bytes > REPLAY_BYTES && self.chunks.len() > 1 {
            if let Some(first) = self.chunks.pop_front() {
                self.bytes -= first.len();
            }
        }
    }
}

/// 삼킨 패닉을 서버 로그에 남긴다
fn log_panic(what: &str, payload: &Box<dyn std::any::Any + Send>) {
    let text = payload.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| payload.downcast_ref::<String>().cloned()).unwrap_or_else(|| "(알 수 없는 패닉)".into());
    eprintln!("[b-studio] 세션 터미널: {what}이(가) 패닉했습니다: {text}");
}

struct State {
    sandbox_id: String,
    live: Option<Live>,
    /// 가장 나중에 만들기 시작한 터미널의 세대. 이 세대의 출력만 받는다(옛 터미널의 늦은 출력은 버린다)
    latest_gen: u64,
    /// PTY를 만드는 동안 온 출력·종료를 담는다(만들어진 뒤에 설치와 함께 흘린다)
    incoming: Option<Incoming>,
    opening: Option<OpeningTx>,
    chunks: VecDeque<Vec<u8>>,
    bytes: usize,
    listeners: Vec<(u64, Listener)>,
    size: TerminalSize,
    cli: bool,
    start_pending_since: Option<u64>,
    opened: bool,
    /// 입력창에 되살리지 못해 desk에 보이는 "쓰다 만 글"(Node `draftLeftover`). 터미널이 닫혀도 남는다
    draft_leftover: Option<String>,
    /// 쓰다 만 글의 저장 자리와 도장. 터미널이 닫혀도 "쓰다 만 글"을 치우려고 기억한다(Node `draftFile`)
    draft_place: Option<DraftSetup>,
    /// 표에서 지운 칸이다(잠금 안에서 세운다). 이 칸을 잡은 쪽은 표시를 보고 `state_for`부터 다시 한다
    removed: bool,
}

impl State {
    fn new() -> Self {
        State {
            sandbox_id: String::new(),
            live: None,
            latest_gen: 0,
            incoming: None,
            opening: None,
            chunks: VecDeque::new(),
            bytes: 0,
            listeners: Vec::new(),
            size: clamp_size(None, None),
            cli: false,
            start_pending_since: None,
            opened: false,
            draft_leftover: None,
            draft_place: None,
            removed: false,
        }
    }

    /// 구독자 하나의 오류가 다른 구독자에게 번지지 않는다. 끊긴 구독자(콜백이 false)와 패닉한 구독자(다음 메시지에도 패닉한다)는 치운다
    fn emit(&mut self, message: &TerminalMessage) {
        self.listeners.retain(|(_, listener)| match catch_unwind(AssertUnwindSafe(|| listener(message))) {
            Ok(keep) => keep,
            Err(payload) => {
                log_panic("구독자 콜백", &payload);
                false
            }
        });
    }

    /// Node `remember`: 합이 상한을 넘으면 맨 앞 덩어리를 버린다. 덩어리가 하나뿐이면 버리지 않는다
    fn remember(&mut self, chunk: Vec<u8>) {
        self.bytes += chunk.len();
        self.chunks.push_back(chunk);
        while self.bytes > REPLAY_BYTES && self.chunks.len() > 1 {
            if let Some(first) = self.chunks.pop_front() {
                self.bytes -= first.len();
            }
        }
    }

    fn status_now(&self) -> TerminalMessage {
        let state = if self.live.is_some() {
            StatusState::Open
        } else if self.opening.is_some() {
            StatusState::Opening
        } else {
            StatusState::Closed
        };
        TerminalMessage::Status { state, message: None, size: self.live.as_ref().map(|_| self.size) }
    }
}

struct Cell {
    state: Mutex<State>,
}

impl Cell {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// 잠금을 놓은 뒤에 할 일(PTY 닫기, 감시 멈춤, 갈고리). 하나가 패닉해도 나머지를 한다
#[derive(Default)]
struct Effects {
    calls: Vec<Box<dyn FnOnce() + Send>>,
    notify: bool,
}

impl Effects {
    fn push(&mut self, call: impl FnOnce() + Send + 'static) {
        self.calls.push(Box::new(call));
    }

    fn run(self, core: &TerminalCore) {
        for call in self.calls {
            if let Err(payload) = catch_unwind(AssertUnwindSafe(call)) {
                log_panic("잠금 밖 후속 작업", &payload);
            }
        }
        if self.notify {
            let notify = core.inner.on_agents_changed.clone();
            if let Err(payload) = catch_unwind(AssertUnwindSafe(|| notify())) {
                log_panic("CLI 표시 알림", &payload);
            }
        }
    }
}

/// 열려 있는 터미널을 떼어 낸다: 갈고리와 감시를 멈추고(Node `stopDraft`·`stopWatching`), `close`면 PTY도 닫는다. 떼어 낸 것이 있었는지 돌려준다
fn end_live(state: &mut State, effects: &mut Effects, close: bool) -> bool {
    let Some(mut live) = state.live.take() else { return false };
    if let Some(tap) = live.tap.take() {
        effects.push(move || tap.stop());
    }
    if let Some(stop) = live.watch_stop.take() {
        effects.push(stop);
    }
    if close {
        let handle = live.handle.clone();
        effects.push(move || handle.close());
    }
    true
}

/// Node `setCli`: 떴거나 끝났으면 더는 시작을 기다리지 않는다. 바뀌었으면 알린다
fn set_cli(state: &mut State, effects: &mut Effects, alive: bool) {
    state.start_pending_since = None;
    if state.cli == alive {
        return;
    }
    state.cli = alive;
    state.emit(&TerminalMessage::Cli { alive });
    if alive {
        if let Some(tap) = state.live.as_ref().and_then(|live| live.tap.clone()) {
            effects.push(move || tap.cli_up());
        }
    }
    effects.notify = true;
}

// ───────────────────────── 코어 ─────────────────────────

struct CoreInner {
    map: Mutex<HashMap<String, Arc<Cell>>>,
    next_gen: AtomicU64,
    next_listener: AtomicU64,
    shutdown: AtomicBool,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    on_agents_changed: Arc<dyn Fn() + Send + Sync>,
    /// 시험이 순서를 강제하려고 거는 갈고리(`__set_test_hook`)
    test_hook: Mutex<Option<Arc<dyn Fn(&'static str) + Send + Sync>>>,
}

/// 세션 터미널 상태 전체. 복제해도 같은 상태를 가리킨다
#[derive(Clone)]
pub struct TerminalCore {
    inner: Arc<CoreInner>,
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Default for TerminalCore {
    fn default() -> Self {
        Self::new(Arc::new(now_ms), Arc::new(|| {}))
    }
}

/// 구독 보호자. 놓으면(drop) 구독이 풀린다
pub struct Subscription {
    core: TerminalCore,
    session: String,
    cell: Arc<Cell>,
    id: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.core.unsubscribe(&self.session, &self.cell, self.id);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Presence {
    pub cli_alive: bool,
    pub start_pending_since: Option<u64>,
}

/// 터미널 상태 하나를 읽은 값(쓰다 만 글을 싣는다). `Presence`는 값 비교를 쓰는 시험이 많아 따로 둔다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftPresence {
    pub cli_alive: bool,
    pub start_pending_since: Option<u64>,
    /// 입력창에 되살리지 못해 desk에 보이는 글(정리 전)
    pub draft: Option<String>,
}

impl TerminalCore {
    /// `clock`은 시각(ms), `on_agents_changed`는 CLI 표시가 바뀔 때(Node `notifyAgentsChanged`)
    pub fn new(clock: Arc<dyn Fn() -> u64 + Send + Sync>, on_agents_changed: Arc<dyn Fn() + Send + Sync>) -> Self {
        TerminalCore {
            inner: Arc::new(CoreInner {
                map: Mutex::new(HashMap::new()),
                next_gen: AtomicU64::new(1),
                next_listener: AtomicU64::new(1),
                shutdown: AtomicBool::new(false),
                clock,
                on_agents_changed,
                test_hook: Mutex::new(None),
            }),
        }
    }

    fn map(&self) -> MutexGuard<'_, HashMap<String, Arc<Cell>>> {
        self.inner.map.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn get(&self, session: &str) -> Option<Arc<Cell>> {
        self.map().get(session).cloned()
    }

    /// 세션마다 상태는 하나다. 구독이 먼저 오든 열기가 먼저 오든 같은 것을 쓴다
    fn state_for(&self, session: &str) -> Arc<Cell> {
        self.map().entry(session.to_string()).or_insert_with(|| Arc::new(Cell { state: Mutex::new(State::new()) })).clone()
    }

    /// 시험 전용: 순서가 갈리는 자리(`after_lookup`: 칸을 찾은 직후, `dispose_after_wait`: 정리가 여는 일을 기다린 직후)에서 불리는 갈고리를 건다
    #[doc(hidden)]
    pub fn __set_test_hook(&self, hook: Arc<dyn Fn(&'static str) + Send + Sync>) {
        *self.inner.test_hook.lock().unwrap_or_else(|p| p.into_inner()) = Some(hook);
    }

    fn hook(&self, point: &'static str) {
        let hook = self.inner.test_hook.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(hook) = hook {
            hook(point);
        }
    }

    /// 칸을 찾아 잠그고 `f`를 부른다. 찾은 뒤 잠그기 전에 그 칸이 표에서 지워졌으면(`removed`) 처음부터 다시 한다 —
    /// 지워진 칸에 PTY나 구독자가 붙지 않게 한다(찾기와 잠그기 사이의 확인-잡기 틈)
    fn with_cell<R>(&self, session: &str, f: impl FnOnce(&Arc<Cell>, &mut State) -> R) -> (Arc<Cell>, R) {
        let mut f = Some(f);
        loop {
            let cell = self.state_for(session);
            self.hook("after_lookup");
            let mut state = cell.lock();
            if state.removed {
                continue;
            }
            let result = (f.take().expect("한 번만 부른다"))(&cell, &mut state);
            drop(state);
            return (cell, result);
        }
    }

    // ── 구독 ──

    /// 구독하면 최근 출력과 지금 상태를 곧바로 받는다(재생 → 상태 → CLI). 콜백이 false를 돌려주면(끊김) 치운다
    pub fn subscribe(&self, session: &str, listener: impl Fn(&TerminalMessage) -> bool + Send + Sync + 'static) -> Subscription {
        let id = self.inner.next_listener.fetch_add(1, Ordering::Relaxed);
        let (cell, ()) = self.with_cell(session, |_, state| {
            let mut alive = true;
            let mut send = |message: &TerminalMessage| {
                if alive {
                    alive = match catch_unwind(AssertUnwindSafe(|| listener(message))) {
                        Ok(keep) => keep,
                        Err(payload) => {
                            log_panic("구독자 콜백", &payload);
                            false
                        }
                    };
                }
            };
            if !state.chunks.is_empty() {
                let all: Vec<u8> = state.chunks.iter().flat_map(|chunk| chunk.iter().copied()).collect();
                send(&TerminalMessage::Data(all));
            }
            send(&state.status_now());
            send(&TerminalMessage::Cli { alive: state.cli });
            if alive {
                state.listeners.push((id, Box::new(listener)));
            }
        });
        Subscription { core: self.clone(), session: session.to_string(), cell, id }
    }

    /// 채널로 받는 구독. 받는 쪽을 버리면 다음 메시지에서 치워진다
    pub fn subscribe_channel(&self, session: &str) -> (Subscription, mpsc::UnboundedReceiver<TerminalMessage>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let subscription = self.subscribe(session, move |message| tx.send(message.clone()).is_ok());
        (subscription, rx)
    }

    fn unsubscribe(&self, session: &str, cell: &Arc<Cell>, id: u64) {
        // 표 → 상태 순서
        let mut map = self.map();
        let mut state = cell.lock();
        state.listeners.retain(|(listener_id, _)| *listener_id != id);
        // 열린 적 없는 빈 자리만 치운다. 열린 터미널은 화면이 닫혀도 살아 있다
        let empty = state.listeners.is_empty() && state.live.is_none() && state.opening.is_none() && state.chunks.is_empty();
        if empty && map.get(session).is_some_and(|current| Arc::ptr_eq(current, cell)) {
            // 표에서 지우는 일과 지웠다는 표시는 한 잠금 안에서 한다(찾아 둔 쪽이 표시를 본다)
            state.removed = true;
            map.remove(session);
        }
    }

    // ── 열기 ──

    /// 세션의 터미널을 연다. 이미 열려 있으면 크기만 맞추고, 동시에 여러 번 불려도 만들기는 한 번이다(나머지는 같은 결과를 기다리고 `false`를 받는다).
    /// 부르는 즉시(첫 `await` 전에) 누가 여는 쪽인지 정해진다. 여는 일은 별도 작업이라 돌려준 Future를 버려도 끝까지 간다
    pub fn open(&self, session: &str, target: Arc<TerminalTarget>, size: SizeRequest, backend: Arc<dyn TerminalBackend>, initial_prompt: Option<String>) -> BoxFut<'static, Result<OpenOutcome, TerminalError>> {
        let wanted = size.clamp();
        let mut effects = Effects::default();
        let mut old_sandbox = None;

        let (cell, role) = self.with_cell(session, |_, state| {
            // 샌드박스가 바뀌었으면 옛 터미널은 옛 것이다. 터미널만 정리하고 구독자는 둔다.
            // 이미 열기 중이어도 같다: 옛 것을 지우는 일은 하고(Node는 열기 확인보다 앞에서 지운다), 열기 중인 것은 기다린다
            if !state.sandbox_id.is_empty() && state.sandbox_id != target.sandbox_id {
                if end_live(state, &mut effects, true) {
                    set_cli(state, &mut effects, false);
                    state.emit(&TerminalMessage::Status { state: StatusState::Closed, message: None, size: None });
                }
                old_sandbox = Some(std::mem::take(&mut state.sandbox_id));
                state.chunks.clear();
                state.bytes = 0;
                state.opened = false;
            }
            state.sandbox_id = target.sandbox_id.clone();
            if let Some((handle, tap)) = state.live.as_ref().map(|live| (live.handle.clone(), live.tap.clone())) {
                state.size = wanted;
                Role::Existing { handle, tap }
            } else if let Some(tx) = state.opening.clone() {
                Role::Waiter(tx.subscribe())
            } else if self.inner.shutdown.load(Ordering::SeqCst) {
                Role::Refused(TerminalError::new(502, "터미널을 열지 못했습니다: 서버가 종료되는 중입니다"))
            } else {
                let prompt = if backend.accepts_initial_prompt() { initial_prompt.clone() } else { None };
                // 지난 대화는 이 프로세스에서 이 샌드박스의 터미널을 처음 열 때만 이어 붙인다. 첫 요청이 있으면 새 대화다
                // (대화 id를 묻는 일은 옛 샌드박스를 치운 뒤에 한다: Node와 같은 순서)
                let resume = backend.accepts_resume() && prompt.is_none() && !state.opened;
                let (tx, rx) = watch::channel(None);
                let tx: OpeningTx = Arc::new(tx);
                state.opening = Some(tx.clone());
                state.emit(&TerminalMessage::Status { state: StatusState::Opening, message: None, size: None });
                Role::Opener { tx, rx, prompt, resume }
            }
        });
        effects.run(self);
        // 옛 샌드박스를 치우는 일은 여는 작업이 없는 갈래에서도 한다(별도 작업이라 Future를 버려도 끝까지 간다)
        let removal = match (&role, old_sandbox.clone()) {
            (Role::Waiter(_), Some(old)) => {
                let backend = backend.clone();
                Some(tokio::spawn(async move {
                    let _ = backend.remove(&old).await;
                }))
            }
            _ => None,
        };

        match role {
            Role::Refused(error) => Box::pin(async move { Err(error) }),
            Role::Existing { handle, tap } => {
                let result = handle.resize(wanted.cols, wanted.rows).map_err(|error| TerminalError::new(500, error.to_string()));
                if let Some(tap) = tap {
                    let _ = catch_unwind(AssertUnwindSafe(|| tap.resize(wanted)));
                }
                Box::pin(async move { result.map(|()| OpenOutcome { initial_prompt_used: false }) })
            }
            Role::Waiter(mut rx) => Box::pin(async move {
                if let Some(removal) = removal {
                    let _ = removal.await;
                }
                match rx.wait_for(|value| value.is_some()).await {
                    Ok(value) => (*value).clone().expect("wait_for가 Some을 기다렸다").map(|()| OpenOutcome { initial_prompt_used: false }),
                    Err(_) => Err(TerminalError::new(502, "터미널을 열지 못했습니다: 여는 작업이 끝나기 전에 멈췄습니다")),
                }
            }),
            Role::Opener { tx, mut rx, prompt, resume } => {
                let used = prompt.is_some();
                // 열기 표시를 세운 즉시 보호자를 만든다: spawn이 패닉하거나 작업이 첫 폴링 전에 버려져도 표시가 남지 않는다
                let guard = OpeningGuard { cell: cell.clone(), tx, done: false };
                let work = OpenWork { core: self.clone(), cell, target, backend, wanted, prompt, resume, old_sandbox };
                // 부른 쪽이 Future를 버려도 여는 일은 끝까지 간다
                tokio::spawn(work.run(guard));
                Box::pin(async move {
                    match rx.wait_for(|value| value.is_some()).await {
                        Ok(value) => (*value).clone().expect("wait_for가 Some을 기다렸다").map(|()| OpenOutcome { initial_prompt_used: used }),
                        Err(_) => Err(TerminalError::new(502, "터미널을 열지 못했습니다: 여는 작업이 끝나기 전에 멈췄습니다")),
                    }
                })
            }
        }
    }

    // ── PTY가 부르는 자리 ──

    fn on_data(&self, cell: &Arc<Cell>, gen: u64, bytes: Vec<u8>) {
        let tap = {
            let mut state = cell.lock();
            if state.latest_gen != gen {
                // 더 나중에 연 터미널이 있다: 옛 터미널의 늦은 출력은 새 재생 버퍼에 섞지 않는다
                return;
            }
            if let Some(live) = state.live.as_ref() {
                // 갈고리에 넘길 순서는 잠금 안에서 정한다
                let tap = live.tap.clone().map(|tap| {
                    live.tap_queue.push(bytes.clone());
                    (tap, live.tap_queue.clone())
                });
                state.remember(bytes.clone());
                state.emit(&TerminalMessage::Data(bytes));
                tap
            } else if let Some(incoming) = state.incoming.as_mut().filter(|incoming| incoming.gen == gen) {
                incoming.push(bytes);
                return;
            } else {
                // 닫힌(또는 끝난) 가장 나중 터미널의 마지막 출력. Node와 같게 받는다
                state.remember(bytes.clone());
                state.emit(&TerminalMessage::Data(bytes));
                return;
            }
        };
        if let Some((tap, queue)) = tap {
            queue.drain(&tap);
        }
    }

    fn on_exit(&self, cell: &Arc<Cell>, gen: u64, code: Option<i32>) {
        let mut effects = Effects::default();
        {
            let mut state = cell.lock();
            if state.live.as_ref().is_some_and(|live| live.gen == gen) {
                exit_locked(&mut state, &mut effects, code);
            } else if let Some(incoming) = state.incoming.as_mut().filter(|incoming| incoming.gen == gen) {
                incoming.early_exit = Some(code);
            }
            // 그 밖(닫고 새로 연 뒤 옛 터미널의 늦은 종료)은 새 터미널을 지우지 않는다
        }
        effects.run(self);
    }

    // ── 입력·크기·닫기 ──

    /// 입력을 PTY에 쓴다. UTF-8 바이트로 256KiB를 넘으면 413, 터미널이 없으면 409
    pub fn write(&self, session: &str, data: &str) -> Result<(), TerminalError> {
        if data.len() > MAX_TERMINAL_INPUT {
            return Err(TerminalError::new(413, "터미널 입력이 너무 깁니다"));
        }
        let handle = self.get(session).and_then(|cell| cell.lock().live.as_ref().map(|live| live.handle.clone()));
        let Some(handle) = handle else { return Err(TerminalError::new(409, "터미널이 열려 있지 않습니다")) };
        handle.write(data.as_bytes()).map_err(|error| TerminalError::new(500, error.to_string()))
    }

    /// 터미널 안의 CLI에 하던 일을 멈추라고 알린다(Esc). 터미널이 없으면 아무 일도 하지 않는다
    pub fn interrupt(&self, session: &str) -> Result<(), TerminalError> {
        let handle = self.get(session).and_then(|cell| cell.lock().live.as_ref().map(|live| live.handle.clone()));
        match handle {
            Some(handle) => handle.write(b"\x1b").map_err(|error| TerminalError::new(500, error.to_string())),
            None => Ok(()),
        }
    }

    /// 열려 있지 않으면 조용히 넘긴다
    pub fn resize(&self, session: &str, size: SizeRequest) -> Result<(), TerminalError> {
        let Some(cell) = self.get(session) else { return Ok(()) };
        let wanted = size.clamp();
        let (handle, tap) = {
            let mut state = cell.lock();
            let Some(live) = state.live.as_ref() else { return Ok(()) };
            let pair = (live.handle.clone(), live.tap.clone());
            state.size = wanted;
            pair
        };
        let result = handle.resize(wanted.cols, wanted.rows).map_err(|error| TerminalError::new(500, error.to_string()));
        if let Some(tap) = tap {
            let _ = catch_unwind(AssertUnwindSafe(|| tap.resize(wanted)));
        }
        result
    }

    /// 터미널만 닫는다(Node `closeSessionTerminal`). 터미널이 없으면 아무 일도 하지 않는다
    pub fn close(&self, session: &str) {
        if let Some(cell) = self.get(session) {
            self.close_cell(&cell);
        }
    }

    fn close_cell(&self, cell: &Arc<Cell>) -> bool {
        let mut effects = Effects::default();
        let closed = {
            let mut state = cell.lock();
            if end_live(&mut state, &mut effects, true) {
                set_cli(&mut state, &mut effects, false);
                state.emit(&TerminalMessage::Status { state: StatusState::Closed, message: None, size: None });
                true
            } else {
                false
            }
        };
        effects.run(self);
        closed
    }

    /// 세션이 멈출 때 부른다. 여는 중이면 끝나기를 기다린 뒤 닫고 표에서 지우고 준비한 것을 지운다. 별도 작업이라 Future를 버려도 끝까지 간다.
    /// 닫기·표 지우기·`removed` 표시는 표와 칸 잠금을 함께 쥔 한 번에 한다: 기다린 뒤에 새 열기가 시작됐으면 지우지 않고 그 열기도 기다린다
    /// (지운 칸에 PTY가 남지 않는다). 지운 뒤에 시작한 열기는 새 칸을 쓴다
    pub fn dispose(&self, session: &str, sandbox_id: &str, backend: Arc<dyn TerminalBackend>) -> BoxFut<'static, ()> {
        let checked = self.dispose_checked(session, sandbox_id, backend);
        Box::pin(async move {
            let _ = checked.await;
        })
    }

    /// `dispose`와 같되 정리하던 작업이 패닉해 끝나지 못했으면 `Err`를 돌려준다(멈추기의 "터미널 정리" 단계가 던지는 단계라, 정리가 끝나지 않았는데 끝났다고 하지 않게 한다, ADR-279).
    /// 호출하는 순간 작업을 띄운다(돌려준 Future를 기다리지 않아도 간다)
    pub fn dispose_checked(&self, session: &str, sandbox_id: &str, backend: Arc<dyn TerminalBackend>) -> BoxFut<'static, Result<(), String>> {
        let core = self.clone();
        let session = session.to_string();
        let sandbox_id = sandbox_id.to_string();
        let handle = tokio::spawn(async move {
            loop {
                let Some(cell) = core.get(&session) else { break };
                // 열고 있는 중이면 끝나기를 기다린 뒤에 닫는다. 기다리지 않으면 지운 뒤에 터미널이 생긴다
                let waiting = cell.lock().opening.clone();
                if let Some(tx) = waiting {
                    let mut rx = tx.subscribe();
                    let _ = rx.wait_for(|value| value.is_some()).await;
                }
                core.hook("dispose_after_wait");
                let mut effects = Effects::default();
                let done = {
                    let mut map = core.map();
                    if !map.get(&session).is_some_and(|current| Arc::ptr_eq(current, &cell)) {
                        // 그 사이 칸이 바뀌었다(이미 지워졌거나 새 칸): 다시 본다
                        false
                    } else {
                        let mut state = cell.lock();
                        if state.opening.is_some() {
                            // 기다린 사이 새 열기가 시작됐다: 그것도 기다린다
                            false
                        } else {
                            if end_live(&mut state, &mut effects, true) {
                                set_cli(&mut state, &mut effects, false);
                                state.emit(&TerminalMessage::Status { state: StatusState::Closed, message: None, size: None });
                            }
                            state.removed = true;
                            map.remove(&session);
                            true
                        }
                    }
                };
                effects.run(&core);
                if done {
                    break;
                }
            }
            // 닫는 터미널의 화면 꼬리·쓰다 만 글의 마지막 저장이 끝난 뒤에 돌려준다(그 뒤에 세션 폴더가 지워질 수 있다. 두 지킴이는 같은 표를 쓴다)
            settle_stops().await;
            let _ = backend.remove(&sandbox_id).await;
        });
        Box::pin(async move { handle.await.map_err(|_| "세션 터미널을 닫던 작업이 중간에 멈췄습니다".to_owned()) })
    }

    /// 서버가 끝날 때(종료 신호) 살아 있는 PTY를 모두 닫는다. 기다리지 않는다(여는 중인 것은 열리는 즉시 닫힌다). 닫은 개수를 돌려준다.
    /// 이 뒤의 열기는 거절한다
    pub fn dispose_all(&self) -> usize {
        self.inner.shutdown.store(true, Ordering::SeqCst);
        let cells: Vec<Arc<Cell>> = self.map().values().cloned().collect();
        cells.iter().filter(|cell| self.close_cell(cell)).count()
    }

    // ── CLI 표시·경고·읽기 ──

    /// 에이전트 CLI가 떴다·끝났다(관문의 훅이 부른다). 터미널이 열려 있지 않으면 떴다는 알림은 받지 않는다
    pub fn note_cli(&self, session: &str, alive: bool) {
        let Some(cell) = self.get(session) else { return };
        let mut effects = Effects::default();
        {
            let mut state = cell.lock();
            let alive = alive && state.live.is_some();
            set_cli(&mut state, &mut effects, alive);
        }
        effects.run(self);
    }

    pub fn warn(&self, session: &str, message: &str) {
        if let Some(cell) = self.get(session) {
            cell.lock().emit(&TerminalMessage::Warning { message: message.to_string() });
        }
    }

    /// 이 프로세스에서 세션 터미널을 연 적이 있으면 그 CLI가 떠 있는지. 없으면 `None`
    pub fn presence(&self, session: &str) -> Option<Presence> {
        let cell = self.get(session)?;
        let state = cell.lock();
        Some(Presence { cli_alive: state.cli, start_pending_since: state.start_pending_since })
    }

    /// `presence`에 쓰다 만 글을 더한 것(desk 사이드바)
    pub fn presence_with_draft(&self, session: &str) -> Option<DraftPresence> {
        let cell = self.get(session)?;
        let state = cell.lock();
        Some(DraftPresence { cli_alive: state.cli, start_pending_since: state.start_pending_since, draft: state.draft_leftover.clone() })
    }

    /// 그 세션 터미널의 Claude 입력창이 지금 화면에서 보이고 비어 있는가(정체 재촉의 확인). 쓰다 만 글 지킴이가 있는 터미널만 읽을 수 있다 —
    /// 터미널이 없거나 지킴이가 없거나(도장 열쇠 없음·시크릿 아님과 상관없이 이 방식이 아님) 입력창 모양이 보이지 않으면 `Unknown`이다. 모르면 보내지 않는다
    pub fn input_state(&self, session: &str) -> InputState {
        let Some(cell) = self.get(session) else { return InputState::Unknown };
        let Some(keeper) = cell.lock().live.as_ref().and_then(|live| live.draft.clone()) else { return InputState::Unknown };
        catch_unwind(AssertUnwindSafe(|| keeper.input_state())).unwrap_or(InputState::Unknown)
    }

    /// desk에 보이는 "쓰다 만 글"을 치운다(사용자가 요청을 보냈다 = 앞의 글은 넘어갔다). 터미널이 닫혀 있어도 파일에서 치운다. 실패해도 던지지 않는다.
    /// 막는 일(지킴이의 치우기·파일 읽기 쓰기)은 따로 뗀 작업에서 한다
    pub fn clear_draft_leftover(&self, session: &str) -> BoxFut<'static, ()> {
        let core = self.clone();
        let session = session.to_owned();
        Box::pin(async move {
            let Some(cell) = core.get(&session) else { return };
            let (keeper, place) = {
                let state = cell.lock();
                if state.draft_leftover.is_none() {
                    return;
                }
                (state.live.as_ref().and_then(|live| live.draft.clone()), state.draft_place.clone())
            };
            let work = tokio::task::spawn_blocking(move || {
                if let Some(keeper) = keeper {
                    if keeper.clear_leftover() {
                        return;
                    }
                }
                if let Some(place) = place {
                    clear_leftover_in_file(&place);
                }
            });
            if work.await.is_err() {
                eprintln!("[b-studio] 쓰다 만 글을 치우다 내부 오류가 났습니다");
            }
            cell.lock().draft_leftover = None;
            (core.inner.on_agents_changed)();
        })
    }

    /// 이 세션의 터미널이 지금 떠 있거나 여는 중인가(열기가 실패한 뒤 되돌려도 되는지 가리는 데 쓴다: 살아 있거나 다른 열기가 도는 것은 건드리지 않는다)
    pub fn is_active(&self, session: &str) -> bool {
        self.get(session).is_some_and(|cell| {
            let state = cell.lock();
            state.live.is_some() || state.opening.is_some()
        })
    }

    /// 이 세션 터미널의 앞(전경) 프로세스(#1873, Node `sessionTerminalPresence().foreground`). 열린 터미널이 없거나 백엔드가 패닉하면 모름.
    /// 백엔드는 잠금 밖에서 부른다(argv를 읽는 시스템 호출이 든다)
    pub fn foreground(&self, session: &str) -> Foreground {
        let Some(cell) = self.get(session) else { return Foreground::Unknown };
        let Some(ask) = cell.lock().live.as_ref().map(|live| live.foreground.clone()) else { return Foreground::Unknown };
        catch_unwind(AssertUnwindSafe(|| ask())).unwrap_or(Foreground::Unknown)
    }

    pub fn cli_alive(&self, session: &str) -> bool {
        self.presence(session).is_some_and(|presence| presence.cli_alive)
    }
}

/// 끝난 터미널(Node `onExit`): 갈고리·감시를 멈추고 CLI 표시를 내리고 exit를 알린다. PTY는 이미 끝났으니 닫지 않는다
fn exit_locked(state: &mut State, effects: &mut Effects, code: Option<i32>) {
    end_live(state, effects, false);
    set_cli(state, effects, false);
    state.emit(&TerminalMessage::Exit { code });
}

enum Role {
    Refused(TerminalError),
    Existing { handle: Arc<dyn PtyHandle>, tap: Option<Arc<dyn OutputTap>> },
    Waiter(watch::Receiver<Option<Result<(), TerminalError>>>),
    Opener { tx: OpeningTx, rx: watch::Receiver<Option<Result<(), TerminalError>>>, prompt: Option<String>, resume: bool },
}

/// 열기 표시를 늘 푼다(패닉·작업 버려짐 포함). 기다리던 쪽에 결과를 알린다
struct OpeningGuard {
    cell: Arc<Cell>,
    tx: OpeningTx,
    done: bool,
}

impl OpeningGuard {
    fn finish(mut self, result: Result<(), TerminalError>) {
        self.release(result);
    }

    fn release(&mut self, result: Result<(), TerminalError>) {
        if self.done {
            return;
        }
        self.done = true;
        self.cell.lock().opening = None;
        self.tx.send_replace(Some(result));
    }
}

impl Drop for OpeningGuard {
    fn drop(&mut self) {
        self.release(Err(TerminalError::new(502, "터미널을 열지 못했습니다: 여는 작업이 끝나기 전에 멈췄습니다")));
    }
}

struct Failure {
    message: String,
    refused: bool,
}

impl Failure {
    fn plain(message: impl Into<String>) -> Self {
        Failure { message: message.into(), refused: false }
    }
}

struct OpenWork {
    core: TerminalCore,
    cell: Arc<Cell>,
    target: Arc<TerminalTarget>,
    backend: Arc<dyn TerminalBackend>,
    wanted: TerminalSize,
    prompt: Option<String>,
    /// 지난 대화를 이어 붙일 차례인가(대화 id는 옛 샌드박스를 치운 뒤에 묻는다)
    resume: bool,
    old_sandbox: Option<String>,
}

impl OpenWork {
    async fn run(self, guard: OpeningGuard) {
        let core = self.core.clone();
        let cell = self.cell.clone();
        let undo = self.target.on_open_failed.clone();
        let gen_slot = Arc::new(AtomicU64::new(0));
        let outcome = CatchPanic::new(self.work(gen_slot.clone())).await;
        let failure = match outcome {
            Ok(Ok(())) => {
                guard.finish(Ok(()));
                return;
            }
            Ok(Err(failure)) => failure,
            Err(()) => Failure::plain("내부 오류로 열기가 멈췄습니다"),
        };
        // 실패: 설치된 것이 있으면 닫아 되돌리고(Node는 설치된 터미널을 남겼다), 화면에 사유를 알린다
        let gen = gen_slot.load(Ordering::SeqCst);
        let mut effects = Effects::default();
        {
            let mut state = cell.lock();
            if gen != 0 && state.live.as_ref().is_some_and(|live| live.gen == gen) {
                end_live(&mut state, &mut effects, true);
                set_cli(&mut state, &mut effects, false);
            }
            if state.incoming.as_ref().is_some_and(|incoming| incoming.gen == gen) {
                state.incoming = None;
            }
            state.emit(&TerminalMessage::Status { state: StatusState::Closed, message: Some(failure.message.clone()), size: None });
        }
        effects.run(&core);
        // 부르는 쪽이 만든 것(관문·폴더)을 열기 표시를 쥔 채 되돌린다: 그 사이의 새 열기는 기다리므로 되돌림이 새 열기의 것을 지우지 않는다
        if let Some(undo) = undo {
            if CatchPanic::new(undo()).await.is_err() {
                eprintln!("[b-studio] 열기에 실패한 터미널을 되돌리다 내부 오류가 났습니다");
            }
        }
        let error = if failure.refused { TerminalError::new(409, failure.message) } else { TerminalError::new(502, format!("터미널을 열지 못했습니다: {}", failure.message)) };
        guard.finish(Err(error));
    }

    async fn work(self, gen_slot: Arc<AtomicU64>) -> Result<(), Failure> {
        let OpenWork { core, cell, target, backend, wanted, prompt, resume, old_sandbox } = self;
        if let Some(old) = old_sandbox {
            let _ = backend.remove(&old).await;
        }
        let resume = if resume { target.resume_conversation.as_ref().and_then(|f| f()) } else { None };
        let alive = || target.alive.as_ref().is_none_or(|f| f());
        if !alive() {
            return Err(Failure::plain("세션이 멈췄습니다"));
        }
        // 띄우기 전 검사. 거절하면 관문도 터미널도 만들지 않는다
        match backend.preflight(&target).await {
            Err(message) => return Err(Failure::plain(message)),
            Ok(Some(refusal)) if !refusal.is_empty() => return Err(Failure { message: refusal, refused: true }),
            Ok(_) => {}
        }
        // 관문을 먼저 띄운다. 터미널 안의 CLI는 뜨자마자 훅을 부른다
        let gateway = match target.gateway.as_ref() {
            Some(start) => Some(start().await.map_err(Failure::plain)?),
            None => None,
        };
        let place = backend.prepare(&target, gateway.as_deref()).await.map_err(Failure::plain)?;
        // 자리를 준비하는 동안 세션이 멈췄으면 방금 만든 것을 지우고 열지 않는다
        if !alive() {
            let _ = backend.remove(&target.sandbox_id).await;
            return Err(Failure::plain("세션이 멈췄습니다"));
        }
        // 관문에 닿지 못하면 열지 않는다(닿지 못하게 만들기가 검증을 끄는 방법이 되지 않게)
        if gateway.is_some() && !backend.reachable(&place).await {
            return Err(Failure::plain(backend.unreachable_message()));
        }

        // 지난 화면(디스크에 남긴 꼬리)을 읽는다. 읽지 못하면 빈 재생으로 시작한다 — 열기를 막지 않는다.
        // 앞 터미널을 닫으며 하는 마지막 저장이 끝난 뒤에 읽는다(닫고 바로 다시 열어도 그 화면이 이어진다)
        // 쓰다 만 글 지킴이의 마지막 저장도 같은 표로 기다린다(앞 터미널을 닫고 바로 다시 열어도 그 글을 읽는다)
        if target.draft.is_some() {
            settle_stops().await;
        }
        let previous = match target.scrollback.as_ref() {
            Some(setup) => {
                settle_stops().await;
                let file = setup.file.clone();
                tokio::task::spawn_blocking(move || load_scrollback_replay(&file)).await.ok().flatten()
            }
            None => None,
        };

        // 세대를 정하고 들어오는 출력을 받을 자리를 만든 뒤 PTY를 만든다(만드는 동안 온 출력·종료를 잃지 않는다)
        let gen = core.inner.next_gen.fetch_add(1, Ordering::SeqCst);
        {
            let mut state = cell.lock();
            if core.inner.shutdown.load(Ordering::SeqCst) {
                return Err(Failure::plain("서버가 종료되는 중입니다"));
            }
            state.latest_gen = gen;
            state.incoming = Some(Incoming { gen, chunks: VecDeque::new(), bytes: 0, early_exit: None });
        }
        gen_slot.store(gen, Ordering::SeqCst);
        let on_data: Arc<dyn Fn(Vec<u8>) + Send + Sync> = {
            let (core, cell) = (core.clone(), cell.clone());
            Arc::new(move |bytes| {
                let _ = catch_unwind(AssertUnwindSafe(|| core.on_data(&cell, gen, bytes)));
            })
        };
        let on_exit: Arc<dyn Fn(Option<i32>) + Send + Sync> = {
            let (core, cell) = (core.clone(), cell.clone());
            Arc::new(move |code| {
                let _ = catch_unwind(AssertUnwindSafe(|| core.on_exit(&cell, gen, code)));
            })
        };
        let options = OpenOptions { id: TERMINAL_ID.to_string(), size: wanted, initial_prompt: prompt.clone(), resume_conversation: resume.clone(), on_data, on_exit };
        let handle = backend.open(&place, options).await.map_err(Failure::plain)?;
        // 화면 꼬리 지킴이: 지난 화면을 먼저 먹여 이번 기록이 그 뒤에 이어지게 한다. 설치가 실패해 버려지면 `Drop`이 멈춘다(바뀐 것이 없어 쓰지 않는다)
        let scrollback_tap: Option<Arc<dyn OutputTap>> = target
            .scrollback
            .as_ref()
            .and_then(|setup| ScrollbackKeeper::start(setup, wanted, previous.as_ref().map(|previous| previous.seed.as_str())))
            .map(|keeper| Arc::new(ScrollbackTap::new(keeper)) as Arc<dyn OutputTap>);
        // 입력창에 쓰다 만 글을 지킨다(ADR-237·369). 이어 붙이기를 받는 방식(이 컴퓨터)에서 저장 자리를 받았을 때만. 출력을 놓치지 않게 터미널이 설치되기 전에 만든다
        let draft_keeper: Option<Arc<DraftKeeper>> = match (target.draft.as_ref(), backend.accepts_resume()) {
            (Some(setup), true) => {
                let write: WriteFn = {
                    let (cell, handle) = (cell.clone(), handle.clone());
                    // 되살리는 사이에 터미널이 바뀌었으면 쓰지 않는다
                    Arc::new(move |data: &[u8]| {
                        let current = cell.lock().live.as_ref().is_some_and(|live| live.gen == gen);
                        current && handle.write(data).is_ok()
                    })
                };
                let on_leftover: LeftoverFn = {
                    let (cell, notify) = (cell.clone(), core.inner.on_agents_changed.clone());
                    Arc::new(move |text: Option<String>| {
                        let changed = {
                            let mut state = cell.lock();
                            if state.draft_leftover == text {
                                false
                            } else {
                                state.draft_leftover = text;
                                true
                            }
                        };
                        if changed {
                            notify();
                        }
                    })
                };
                DraftKeeper::start(setup, wanted, resume.is_some(), write, on_leftover).map(Arc::new)
            }
            _ => None,
        };
        let draft_tap: Option<Arc<dyn OutputTap>> = draft_keeper.clone().map(|keeper| Arc::new(DraftTap::new(keeper)) as Arc<dyn OutputTap>);
        let tap: Option<Arc<dyn OutputTap>> = [target.tap.clone(), scrollback_tap, draft_tap].into_iter().flatten().reduce(|first, second| Arc::new(TapPair(first, second)) as Arc<dyn OutputTap>);

        // 설치. 서버가 끝나는 중이면 방금 만든 PTY를 바로 닫는다
        let mut effects = Effects::default();
        let early_exit;
        {
            let mut state = cell.lock();
            if core.inner.shutdown.load(Ordering::SeqCst) {
                drop(state);
                handle.close();
                return Err(Failure::plain("서버가 종료되는 중입니다"));
            }
            let incoming = state.incoming.take().filter(|incoming| incoming.gen == gen);
            let tap_queue = Arc::new(TapQueue::default());
            let foreground: Arc<dyn Fn() -> Foreground + Send + Sync> = {
                let (backend, place, handle) = (backend.clone(), place.clone(), handle.clone());
                Arc::new(move || backend.foreground(&place, &handle))
            };
            state.live = Some(Live { gen, handle: handle.clone(), tap: tap.clone(), tap_queue: tap_queue.clone(), watch_stop: None, foreground, draft: draft_keeper.clone() });
            state.opened = true;
            // 터미널이 닫혀도 "쓰다 만 글"을 치우려고 저장 자리를 기억한다(지킴이가 없으면 잊는다)
            state.draft_place = draft_keeper.as_ref().and(target.draft.clone());
            state.start_pending_since = if prompt.is_some() && !state.cli { Some((core.inner.clock)()) } else { None };
            state.size = wanted;
            state.chunks.clear();
            state.bytes = 0;
            // 지난 화면을 재생 맨 앞에 둔다. 이미 붙어 있는 화면에도 보낸다(화면은 열기보다 먼저 구독한다)
            if let Some(previous) = previous {
                state.remember(previous.replay.clone());
                state.emit(&TerminalMessage::Data(previous.replay));
            }
            early_exit = incoming.as_ref().and_then(|incoming| incoming.early_exit);
            let has_tap = tap.is_some();
            for chunk in incoming.into_iter().flat_map(|incoming| incoming.chunks) {
                if has_tap {
                    tap_queue.push(chunk.clone());
                }
                state.remember(chunk.clone());
                state.emit(&TerminalMessage::Data(chunk));
            }
            if let Some(tap) = tap.clone() {
                // 이 뒤에 온 출력은 같은 줄의 뒤에 선다(설치 때 쌓인 출력이 먼저 넘어간다)
                effects.push(move || tap_queue.drain(&tap));
            }
            if let Some(code) = early_exit {
                // 만드는 동안 이미 끝났다: 설치한 터미널을 곧바로 끝낸다(exit 뒤에 open을 말하지 않는다)
                exit_locked(&mut state, &mut effects, code);
            }
        }
        effects.run(&core);
        if early_exit.is_some() {
            return Ok(());
        }

        // 저장해 둔 글을 읽을 때까지 기다린다. CLI가 뜬다는 신호가 와도 지킴이는 그 읽기가 끝난 뒤에 되살릴 글을 안다
        if let Some(keeper) = draft_keeper {
            let _ = tokio::task::spawn_blocking(move || keeper.wait_loaded()).await;
        }

        // 감시(T4가 채운다). 위반은 경고로 화면에 보내고 세션에 알린다
        let report: Arc<dyn Fn(String) + Send + Sync> = {
            let (core, cell, target) = (core.clone(), cell.clone(), target.clone());
            Arc::new(move |reason: String| {
                let current = {
                    let mut state = cell.lock();
                    let current = state.live.as_ref().is_some_and(|live| live.gen == gen);
                    if current {
                        state.emit(&TerminalMessage::Warning { message: reason.clone() });
                    }
                    current
                };
                let _ = &core;
                if current {
                    if let Some(on_violation) = target.on_violation.as_ref() {
                        let _ = catch_unwind(AssertUnwindSafe(|| on_violation(&reason)));
                    }
                }
            })
        };
        let stop = catch_unwind(AssertUnwindSafe(|| backend.watch(&place, handle.clone(), &target, report))).map_err(|_| Failure::plain("감시를 시작하다 내부 오류가 났습니다"))?;
        if let Some(stop) = stop {
            let leftover = {
                let mut state = cell.lock();
                match state.live.as_mut().filter(|live| live.gen == gen) {
                    Some(live) => {
                        live.watch_stop = Some(stop);
                        None
                    }
                    None => Some(stop),
                }
            };
            // 그 사이 끝났으면 바로 멈춘다
            if let Some(stop) = leftover {
                let _ = catch_unwind(AssertUnwindSafe(stop));
            }
        }
        let mut state = cell.lock();
        if state.live.as_ref().is_some_and(|live| live.gen == gen) {
            let message = TerminalMessage::Status { state: StatusState::Open, message: None, size: None };
            state.emit(&message);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_matches_node_rules() {
        assert_eq!(clamp_size(None, None), TerminalSize { cols: 100, rows: 30 });
        assert_eq!(clamp_size(Some(5.0), Some(1.0)), TerminalSize { cols: 20, rows: 5 });
        assert_eq!(clamp_size(Some(1000.0), Some(1000.0)), TerminalSize { cols: 400, rows: 200 });
        assert_eq!(clamp_size(Some(100.9), Some(30.9)), TerminalSize { cols: 100, rows: 30 });
        assert_eq!(clamp_size(Some(f64::NAN), Some(f64::INFINITY)), TerminalSize { cols: 100, rows: 30 });
        assert_eq!(clamp_size(Some(-0.5), Some(-3.0)), TerminalSize { cols: 20, rows: 5 });
    }
}
