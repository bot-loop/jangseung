//! 터미널 화면 꼬리의 저장과 재생(T7b, ADR-368, #1940. Node `session-terminal-scrollback.ts`). 서버를 다시 띄우면 메모리의 재생 버퍼가 사라져 다시 붙은 화면이 빈 채로 시작하므로,
//! 터미널 화면을 해석해(`terminal_screen`) 읽을 수 있는 글(색·커서 이동 없는 줄들)로 가려 세션 상태 폴더에 남기고, 다시 열 때 재생 맨 앞에 둔다.
//!
//! **쓰는 순서는 늘 정리 → 가림 → 자르기다**(`prepare_scrollback`). 자른 뒤에 가리면 잘린 조각이 가림 대상과 일치하지 않아 남는다.
//!
//! **막는 쪽과 여는 쪽**(AGENTS.md "막는 검사를 고칠 때")
//! - 파일 쓰기·읽기·지우기는 **막는 쪽**이다: 자리(`.git/b-studio/terminal-scrollback`)가 링크이거나 폴더가 아니면, 파일이 일반 파일이 아니면 건드리지 않는다(모르는 것은 막는다).
//!   크기 상한은 읽기 전에 본다(열기 전 `lstat`, 연 핸들의 `fstat`). 링크는 `O_NOFOLLOW`로 열지 못한다. 경로로 `chmod`하지 않는다(링크를 따라가지 않게). 임시 파일은 `create_new`(0600) 뒤 `rename`한다.
//!   `.git`이 없으면(세션 폴더가 지워졌다) 폴더를 만들지 않고 실패한다 — 지운 세션 폴더를 되살리지 않는다.
//! - **시크릿을 쥔 세션은 쓰지 않는다**(`ScrollbackSetup::can_save`): 이 엔진은 세션의 시크릿 값을 쥐지 않아 출력에서 그 값을 가릴 수 없다(Node는 값으로 가린다 — 일부러 다른 점).
//!   저장할 때마다 부르고(세션 중 선언도 잡는다, #1879), 확인하지 못했으면 쓰지 않는다. 화면에 보이는 것을 막지는 않는다(저장만 거른다).
//! - 가림 함수가 글을 내지 못하면(`None`) 그 글은 쓰지 않는다.
//!
//! **끊기면 무엇이 남나**: 지킴이는 따로 띄운 스레드다. 열기 Future가 버려져도 코어는 설치를 끝내므로 지킴이도 설치된다. 터미널이 닫히거나 끝나면 코어가 `OutputTap::stop`을 부르고, 스레드가 마지막 저장을 한 뒤 끝난다.
//! 패닉은 저장 한 번 단위로 잡아 로그만 남기고 다음 저장으로 간다(터미널을 막지 않는다). 종료 신호 뒤 프로세스가 곧바로 끝나면 마지막 저장이 못 돌 수 있다 — 마지막 30초 안의 화면은 남지 않는다.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use jangseung_io::change_size::clean_draft_text;

use super::terminal_activity::redact_terminal_screen;
use super::terminal_core::{OutputTap, TerminalSize};
use super::terminal_screen::Screen;

/// 파일의 상한(바이트). 읽기 전에 크기로 본다
pub const SCROLLBACK_MAX_BYTES: usize = 256 * 1024;
/// 바뀐 화면을 쓰는 간격
pub const SCROLLBACK_SAVE_EVERY: Duration = Duration::from_secs(30);
/// 지난 화면과 이번 화면 사이에 두는 줄
pub const SCROLLBACK_MARK: &str = "── 위는 저장된 이전 화면입니다 ──";

/// 세션 상태 폴더 아래의 저장 파일. 폴더는 이 파일만 든다(0700)
pub fn scrollback_file(state_dir: &Path) -> PathBuf {
    state_dir.join(".git").join("b-studio").join("terminal-scrollback").join("screen.txt")
}

/// 저장할 글을 만든다: 보이지 않는 문자·제어 문자를 뺀 뒤 → 가리고 → 줄 단위로 꼬리를 남긴다(줄의 UTF-8 바이트 + 1을 센다).
/// 가리지 못했으면 `None`이다(쓰지 않는다). 한 줄이 상한보다 크면 그 줄은 남기지 않는다
pub fn prepare_scrollback(screen_text: &str, max_bytes: usize) -> Option<String> {
    // 가림 앞에서 먼저 정리한다: 글자 사이의 보이지 않는 문자가 비밀 값을 쪼개 가림을 비켜 가지 못하게 한다
    let normalized = screen_text.replace("\r\n", "\n").replace('\r', "\n");
    let cleaned = clean_draft_text(&normalized);
    let redacted = redact_terminal_screen(&cleaned)?;
    let mut kept: Vec<&str> = Vec::new();
    let mut bytes = 0usize;
    for line in redacted.split('\n').rev() {
        let size = line.len() + 1;
        if bytes + size > max_bytes {
            break;
        }
        bytes += size;
        kept.push(line);
    }
    kept.reverse();
    Some(kept.join("\n"))
}

pub(super) fn io_message(what: &str, error: &std::io::Error) -> String {
    // 서버의 경로는 싣지 않는다(오류의 종류만)
    format!("{what}: {:?}", error.kind())
}

/// 이 자리(파일의 폴더 둘)가 링크가 아닌 폴더인가. 없는 것은 괜찮다(곧 만든다). 읽지 못했으면 아니다(모르는 것은 막는다)
pub(super) fn place_is_plain(file: &Path) -> bool {
    let Some(dir) = file.parent() else { return false };
    let Some(up) = dir.parent() else { return false };
    for place in [up, dir] {
        match fs::symlink_metadata(place) {
            Ok(info) if !info.is_dir() => return false,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    true
}

/// 저장해 둔 글을 읽는다. 없거나, 링크거나, 일반 파일이 아니거나, 상한을 넘으면 `None`이다(빈 재생으로 시작한다) — 어떤 경우에도 패닉하지 않는다.
/// 크기는 읽기 전에 본다(열기 전 `lstat`, 연 핸들의 `fstat`). 링크는 `O_NOFOLLOW`로 열지 못한다. 읽은 글은 한 번 더 정리한다 — 에이전트가 쓴 파일일 수 있다
pub fn read_scrollback_file(file: &Path) -> Option<String> {
    read_scrollback_file_limited(file, SCROLLBACK_MAX_BYTES)
}

fn read_scrollback_file_limited(file: &Path, max: usize) -> Option<String> {
    if !place_is_plain(file) {
        return None;
    }
    let before = fs::symlink_metadata(file).ok()?;
    if !before.is_file() || before.len() > max as u64 {
        return None;
    }
    // O_NONBLOCK: lstat 뒤에 파일이 FIFO로 바뀌어도 열다가 멈추지 않는다
    let mut handle = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file).ok()?;
    let info = handle.metadata().ok()?;
    if !info.is_file() || info.len() > max as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    (&mut handle).take(info.len()).read_to_end(&mut bytes).ok()?;
    let text = clean_draft_text(&String::from_utf8_lossy(&bytes));
    (!text.is_empty()).then_some(text)
}

pub(super) fn random_suffix() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut bytes = [0u8; 8];
    let filled = fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes)).is_ok();
    if !filled {
        // 운영체제의 난수를 못 읽으면 시각·프로세스·순번으로 만든다(어차피 `create_new`가 겹침을 막는다)
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos() as u64);
        bytes = (nanos ^ (u64::from(std::process::id()) << 32) ^ COUNTER.fetch_add(1, Ordering::Relaxed)).to_le_bytes();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 파일을 쓴다(0600, 폴더 0700, 예측할 수 없는 이름의 임시 파일을 `create_new`로 만들고 `rename`). 자리가 링크면 쓰지 않고 실패한다.
/// `.git`이 없으면(세션 폴더가 지워졌다) 만들지 않고 실패한다 — 지운 세션 폴더를 되살리지 않는다. 경로로 `chmod`하지 않는다(링크를 따라가지 않게)
pub fn write_scrollback_file(file: &Path, text: &str) -> Result<(), String> {
    let dir = file.parent().ok_or("화면 꼬리의 저장 자리가 없습니다")?;
    let up = dir.parent().ok_or("화면 꼬리의 저장 자리가 없습니다")?;
    let git = up.parent().ok_or("화면 꼬리의 저장 자리가 없습니다")?;
    match fs::symlink_metadata(git) {
        Ok(info) if info.is_dir() => {}
        _ => return Err("세션 폴더의 .git이 없어 화면 꼬리를 쓰지 않습니다".to_owned()),
    }
    // 만들기 전에 먼저 본다: 위 폴더가 링크면 `mkdir`이 링크 너머에 폴더를 만든다
    if !place_is_plain(file) {
        return Err("화면 꼬리의 저장 자리가 폴더가 아니거나 링크입니다".to_owned());
    }
    for place in [up, dir] {
        match fs::DirBuilder::new().mode(0o700).create(place) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_message("화면 꼬리의 폴더를 만들지 못했습니다", &error)),
        }
    }
    // 만든 뒤에 다시 본다(그 사이 자리가 바뀌었을 수 있다)
    if !place_is_plain(file) {
        return Err("화면 꼬리의 저장 자리가 폴더가 아니거나 링크입니다".to_owned());
    }
    match fs::symlink_metadata(file) {
        Ok(info) if !info.is_file() => return Err("화면 꼬리의 저장 파일이 일반 파일이 아닙니다".to_owned()),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_message("화면 꼬리의 저장 파일을 읽지 못했습니다", &error)),
    }
    let mut temp_name = file.as_os_str().to_owned();
    temp_name.push(format!(".{}.tmp", random_suffix()));
    let temp = PathBuf::from(temp_name);
    let mut handle = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temp)
        .map_err(|error| io_message("화면 꼬리의 임시 파일을 만들지 못했습니다", &error))?;
    let written = handle.write_all(text.as_bytes());
    drop(handle);
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(io_message("화면 꼬리를 쓰지 못했습니다", &error));
    }
    if let Err(error) = fs::rename(&temp, file) {
        let _ = fs::remove_file(&temp);
        return Err(io_message("화면 꼬리의 파일을 바꾸지 못했습니다", &error));
    }
    Ok(())
}

/// 세션을 지울 때 파일을 지운다. 일반 파일일 때만 지운다 — 링크면 링크도 그 너머의 파일도 건드리지 않고, 폴더면 지우지 않는다.
/// (세션 폴더를 통째로 지우는 것이 어차피 이 파일도 지운다. 이 함수는 그 지우기가 거절돼도 화면 글이 남지 않게 먼저 부른다.) 패닉하지 않는다
pub fn remove_scrollback_file(file: &Path) {
    if !place_is_plain(file) {
        return;
    }
    match fs::symlink_metadata(file) {
        Ok(info) if info.is_file() => {
            if let Err(error) = fs::remove_file(file) {
                eprintln!("[b-studio] 화면 꼬리 파일을 지우지 못했습니다: {:?}", error.kind());
            }
        }
        _ => {}
    }
}

/// 지난 화면: 재생할 바이트와 화면 해석기에 먼저 먹일 글
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replay {
    pub replay: Vec<u8>,
    pub seed: String,
}

/// 지난 화면을 읽어 (재생할 바이트, 씨앗)을 돌려준다. 없으면 `None`이다. 끝에 구분 줄(`SCROLLBACK_MARK`)이 붙는다 —
/// 다음에 저장할 때도 이 줄이 남아 이어진 기록임을 보인다
pub fn load_scrollback_replay(file: &Path) -> Option<Replay> {
    let text = read_scrollback_file(file)?;
    let trimmed = text.trim_end_matches('\n');
    if trimmed.is_empty() {
        return None;
    }
    let seed = format!("{trimmed}\n{SCROLLBACK_MARK}");
    let replay = format!("{}\r\n", seed.replace('\n', "\r\n")).into_bytes();
    Some(Replay { replay, seed })
}

// ───────────────────────── 지킴이 ─────────────────────────

/// 저장해도 되는가. 저장할 때마다 부른다(시크릿 선언을 세션 중에도 잡는다). 확인하지 못했으면 `false`다
pub type SaveGate = Arc<dyn Fn() -> bool + Send + Sync>;

/// 터미널을 열 때 건네는 저장 설정(Node `TerminalScrollbackConfig`)
#[derive(Clone)]
pub struct ScrollbackSetup {
    pub file: PathBuf,
    pub can_save: SaveGate,
    /// 시험이 줄인다
    pub save_every: Duration,
}

impl ScrollbackSetup {
    pub fn new(file: PathBuf, can_save: SaveGate) -> Self {
        ScrollbackSetup { file, can_save, save_every: SCROLLBACK_SAVE_EVERY }
    }
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 멈추는 중인 지킴이의 마지막 저장이 끝났는가
pub(super) struct Done {
    finished: Mutex<bool>,
    changed: Condvar,
}

impl Done {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Done { finished: Mutex::new(false), changed: Condvar::new() })
    }

    pub(super) fn is_done(&self) -> bool {
        *lock(&self.finished)
    }

    pub(super) fn finish(&self) {
        *lock(&self.finished) = true;
        self.changed.notify_all();
    }

    pub(super) fn wait(&self) {
        let mut finished = lock(&self.finished);
        while !*finished {
            finished = self.changed.wait(finished).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

/// 닫는 중인 지킴이의 마지막 저장. 세션 폴더를 지우기 전에 모두 끝나기를 기다린다(`settle_stops`)
pub(super) static INFLIGHT: Mutex<Vec<Arc<Done>>> = Mutex::new(Vec::new());

/// 닫는 중인 지킴이의 마지막 저장이 모두 끝날 때까지 기다린다
pub async fn settle_stops() {
    loop {
        let pending: Vec<Arc<Done>> = lock(&INFLIGHT).iter().filter(|done| !done.is_done()).cloned().collect();
        if pending.is_empty() {
            return;
        }
        for done in pending {
            // 막는 기다림이라 따로 뗀다. 작업이 패닉해도 기다림은 끝난다
            let _ = tokio::task::spawn_blocking(move || done.wait()).await;
        }
    }
}

/// 스레드가 어떻게 끝나든(패닉 포함) 끝났음을 알린다
pub(super) struct DoneGuard(pub(super) Arc<Done>);

impl Drop for DoneGuard {
    fn drop(&mut self) {
        lock(&INFLIGHT).retain(|done| !Arc::ptr_eq(done, &self.0));
        self.0.finish();
    }
}

struct KeeperState {
    screen: Screen,
    dirty: bool,
    stopped: bool,
}

struct KeeperInner {
    state: Mutex<KeeperState>,
    wake: Condvar,
    done: Arc<Done>,
}

/// 한 터미널의 화면을 해석하며 바뀌었으면 일정 간격으로, 멈출 때 한 번 더 저장한다. 출력마다 쓰지 않는다.
/// 쓰기 실패와 가림 실패는 로그만 남기고 터미널을 막지 않는다
pub struct ScrollbackKeeper {
    inner: Arc<KeeperInner>,
}

impl ScrollbackKeeper {
    /// `seed`는 지난 화면(`Replay::seed`): 먼저 먹여 두어 이번 기록이 그 뒤에 이어지게 한다(그것만으로는 바뀐 것이 아니다). 스레드를 띄우지 못하면 `None`이다
    pub fn start(setup: &ScrollbackSetup, size: TerminalSize, seed: Option<&str>) -> Option<Self> {
        let mut screen = Screen::new(usize::from(size.cols), usize::from(size.rows));
        if let Some(seed) = seed {
            screen.write(format!("{}\r\n", seed.replace('\n', "\r\n")).as_bytes());
        }
        let inner = Arc::new(KeeperInner { state: Mutex::new(KeeperState { screen, dirty: false, stopped: false }), wake: Condvar::new(), done: Done::new() });
        let thread_inner = inner.clone();
        let setup = setup.clone();
        match std::thread::Builder::new().name("terminal-scrollback".to_owned()).spawn(move || run(thread_inner, setup)) {
            Ok(_) => Some(ScrollbackKeeper { inner }),
            Err(error) => {
                eprintln!("[b-studio] 화면 꼬리 지킴이를 띄우지 못했습니다: {:?}", error.kind());
                None
            }
        }
    }

    pub fn feed(&self, chunk: &[u8]) {
        let mut state = lock(&self.inner.state);
        if state.stopped {
            return;
        }
        state.dirty = true;
        state.screen.write(chunk);
    }

    pub fn resize(&self, size: TerminalSize) {
        let mut state = lock(&self.inner.state);
        if state.stopped {
            return;
        }
        state.screen.resize(usize::from(size.cols), usize::from(size.rows));
    }

    /// 멈추며 바뀐 것이 있으면 한 번 더 저장한다. 여러 번 불려도 안전하다. 끝나기를 `settle_stops`가 기다린다. 기다리지 않고 돌아온다
    pub fn stop(&self) {
        // 기다릴 자리에 먼저 올린다: 올리기 전에 스레드가 끝나 버려도 `is_done`이 참이라 기다리지 않는다
        {
            let state = lock(&self.inner.state);
            if state.stopped {
                return;
            }
        }
        lock(&INFLIGHT).push(self.inner.done.clone());
        lock(&self.inner.state).stopped = true;
        self.inner.wake.notify_all();
    }

    /// 시험이 쓴다: 마지막 저장이 끝나기를 기다린다
    pub fn wait_stopped(&self) {
        self.inner.done.wait();
    }
}

impl Drop for ScrollbackKeeper {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(inner: Arc<KeeperInner>, setup: ScrollbackSetup) {
    let _guard = DoneGuard(inner.done.clone());
    let mut written: Option<String> = None;
    let mut gate_refused = false;
    loop {
        let deadline = Instant::now() + setup.save_every;
        let (text, stopped) = {
            let mut state = lock(&inner.state);
            while !state.stopped {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                state = inner.wake.wait_timeout(state, deadline - now).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
            }
            let stopped = state.stopped;
            let text = if state.dirty {
                state.dirty = false;
                catch_unwind(AssertUnwindSafe(|| state.screen.screen_text())).ok()
            } else {
                None
            };
            (text, stopped)
        };
        if let Some(text) = text {
            // 저장 한 번이 패닉해도 다음 저장으로 간다
            if catch_unwind(AssertUnwindSafe(|| save(&setup, &text, &mut written, &mut gate_refused))).is_err() {
                eprintln!("[b-studio] 화면 꼬리를 저장하다 내부 오류가 났습니다");
            }
        }
        if stopped {
            return;
        }
    }
}

/// 지금 화면을 가려 저장한다. 가리지 못했거나 바뀐 것이 없으면 쓰지 않는다. 시크릿 선언을 확인하지 못했으면 쓰지 않는다. 던지지 않는다
fn save(setup: &ScrollbackSetup, screen_text: &str, written: &mut Option<String>, gate_refused: &mut bool) {
    let Some(prepared) = prepare_scrollback(screen_text, SCROLLBACK_MAX_BYTES) else {
        eprintln!("[b-studio] 화면 꼬리를 가리지 못해 쓰지 않았습니다");
        return;
    };
    if prepared.is_empty() || written.as_deref() == Some(prepared.as_str()) {
        return;
    }
    let allowed = catch_unwind(AssertUnwindSafe(|| (setup.can_save)())).unwrap_or(false);
    if !allowed {
        // 같은 까닭으로 30초마다 쓰지 않도록 처음 한 번만 알린다
        if !*gate_refused {
            eprintln!("[b-studio] 세션의 시크릿 선언을 확인하지 못했거나 시크릿이 있어 화면 꼬리를 쓰지 않습니다");
        }
        *gate_refused = true;
        return;
    }
    *gate_refused = false;
    match write_scrollback_file(&setup.file, &format!("{prepared}\n")) {
        Ok(()) => *written = Some(prepared),
        Err(message) => eprintln!("[b-studio] 화면 꼬리를 저장하지 못했습니다: {message}"),
    }
}

/// 코어의 출력 갈고리(`OutputTap`)로 지킴이를 잇는다
pub struct ScrollbackTap {
    keeper: ScrollbackKeeper,
}

impl ScrollbackTap {
    pub fn new(keeper: ScrollbackKeeper) -> Self {
        ScrollbackTap { keeper }
    }
}

impl OutputTap for ScrollbackTap {
    fn feed(&self, chunk: &[u8]) {
        self.keeper.feed(chunk);
    }

    fn resize(&self, size: TerminalSize) {
        self.keeper.resize(size);
    }

    fn stop(&self) {
        self.keeper.stop();
    }
}

/// 갈고리 둘을 한 자리에 건다(코어는 갈고리를 하나만 쥔다)
pub struct TapPair(pub Arc<dyn OutputTap>, pub Arc<dyn OutputTap>);

/// 한 쪽이 패닉해도 다른 쪽은 부른다
fn guarded(call: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(call)).is_err() {
        eprintln!("[b-studio] 출력 갈고리에서 내부 오류가 났습니다");
    }
}

impl OutputTap for TapPair {
    fn feed(&self, chunk: &[u8]) {
        guarded(|| self.0.feed(chunk));
        guarded(|| self.1.feed(chunk));
    }

    fn resize(&self, size: TerminalSize) {
        guarded(|| self.0.resize(size));
        guarded(|| self.1.resize(size));
    }

    fn cli_up(&self) {
        guarded(|| self.0.cli_up());
        guarded(|| self.1.cli_up());
    }

    fn stop(&self) {
        guarded(|| self.0.stop());
        guarded(|| self.1.stop());
    }
}
