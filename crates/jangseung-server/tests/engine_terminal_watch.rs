//! 이 컴퓨터 방식 터미널의 감시 시험(ADR-277, #1598). 옛 구현은 `session-terminal.ts`의 `HOST_BACKEND.watch`와 `host-terminal.ts`의 `listProcesses`다.
//!
//! - 파일 검사·복구: 기억 맵(`SavedGateway`)의 같은 `expected`로 본다. 복구가 다른 값을 쓰면, 복구한 뒤에도 다르면, 링크로 바뀌었으면 어떻게 되는가
//! - 프로세스 검사: `ps` 읽기는 trait이다. 가짜를 주입해 판정(pid 없음·읽기 실패·argv 읽기 실패·후보·위반)을 본다. 진짜 `ps` 자리에는 가짜 실행 파일을 둔다(인자 배열·상한·시간 제한·자식 정리)
//! - 벡터 차등: 진짜 TS가 만든 값(`vectors/terminal-watch-vectors.json`, 생성기 `vectors/gen-terminal-watch-vectors.ts`)과 Rust의 `ps` 읽기·위반 판정을 견준다
//! - 주기·겹침 방지·다시 돌기·멈춤: 진짜 시간으로 짧은 주기를 쓰되 순서는 신호(`Semaphore`·`Notify`)로 강제하고, 기다림에는 모두 상한이 있다(변이 때 멈추지 않게, 트러블슈팅 442)
//! - 기억 없음, 등록·해제의 짝, 한번 설정된 상태가 새 감시에 남지 않는가
//!
//! 진짜 claude·docker·모델·GitHub·`ps`를 쓰지 않는다. 임시 폴더만 쓴다. 기대값에 pid·inode 같은 기계에 달린 값을 쓰지 않는다(시험이 정한 가짜 번호만 쓴다).

mod common;

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_server::engine::terminal_core::{BoxFut, PtyHandle, TerminalBackend, TerminalTarget};
use jangseung_server::engine::terminal_host::{HostBackendConfig, HostTerminalBackend, SavedGateway};
use jangseung_server::engine::terminal_watch::{
    parse_ps, restore_and_verify, restore_failure_text, FileInspector, GatewayFiles, HostWatch, ProcessExpect, ProcessSource, SystemProcesses, WatchConfig, WatchRegistry, WatchSetup, WatchView, FILE_INTERVAL, PS_INTERVAL, PS_OUTPUT_CAP, ROUND_DEADLINE,
};
use jangseung_session::terminal::gateway::CliKind;
use jangseung_session::terminal::watch::{FileCheck, Process, FILE_UNCHECKED, PS_NO_ROOT, PS_UNCHECKED};
use common::write_executable;
use serde_json::Value;
use tokio::sync::Semaphore;

const WATCH_VECTORS: &str = include_str!("vectors/terminal-watch-vectors.json");

// ───────────────────────── 도구 ─────────────────────────

/// 모든 기다림의 상한. 변이로 멈춤이 되지 않게 한다
const LIMIT: Duration = Duration::from_secs(10);
/// 시험이 "주기가 돌지 않게" 둘 때의 주기
const NEVER: Duration = Duration::from_secs(3600);

async fn eventually(what: &str, mut cond: impl FnMut() -> bool) {
    let start = std::time::Instant::now();
    while !cond() {
        assert!(start.elapsed() < LIMIT, "{what}: 시간 안에 이루어지지 않았다");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn within<T>(what: &str, future: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, future).await.unwrap_or_else(|_| panic!("{what}: 시간 안에 끝나지 않았다"))
}

fn gone(pid: i32) -> bool {
    // SAFETY: 신호 0은 존재 확인뿐이다
    unsafe { libc::kill(pid, 0) != 0 }
}

type Reports = Arc<Mutex<Vec<String>>>;

fn reporter() -> (Reports, Arc<dyn Fn(String) + Send + Sync>) {
    let reports: Reports = Arc::new(Mutex::new(Vec::new()));
    let sink = reports.clone();
    (reports, Arc::new(move |text| sink.lock().unwrap().push(text)))
}

fn count_containing(reports: &Reports, needle: &str) -> usize {
    reports.lock().unwrap().iter().filter(|text| text.contains(needle)).count()
}

fn slow(file: Duration, ps: Duration) -> WatchConfig {
    WatchConfig { file_interval: file, ps_interval: ps, ..WatchConfig::default() }
}

// ───────────────────────── 가짜 ─────────────────────────

struct FakeFiles {
    result: Mutex<FileCheck>,
    calls: AtomicUsize,
}

impl FakeFiles {
    fn new(result: FileCheck) -> Arc<Self> {
        Arc::new(Self { result: Mutex::new(result), calls: AtomicUsize::new(0) })
    }
}

impl FileInspector for FakeFiles {
    fn inspect(&self) -> FileCheck {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.result.lock().unwrap().clone()
    }
}

struct FakeProcs {
    list: Mutex<Result<Vec<Process>, String>>,
    argv: Mutex<HashMap<i64, Result<Option<Vec<String>>, String>>>,
    /// 있으면 `list`가 이 신호등의 허락을 받아야 끝난다
    gate: Option<Arc<Semaphore>>,
    calls: AtomicUsize,
    inflight: AtomicUsize,
    max_inflight: AtomicUsize,
    /// 끝나기 전에 Future가 버려진 횟수
    cancelled: AtomicUsize,
}

impl FakeProcs {
    fn new(list: Result<Vec<Process>, String>) -> Arc<Self> {
        Arc::new(Self { list: Mutex::new(list), argv: Mutex::new(HashMap::new()), gate: None, calls: AtomicUsize::new(0), inflight: AtomicUsize::new(0), max_inflight: AtomicUsize::new(0), cancelled: AtomicUsize::new(0) })
    }

    fn gated(list: Result<Vec<Process>, String>) -> (Arc<Self>, Arc<Semaphore>) {
        let gate = Arc::new(Semaphore::new(0));
        let procs = Arc::new(Self { list: Mutex::new(list), argv: Mutex::new(HashMap::new()), gate: Some(gate.clone()), calls: AtomicUsize::new(0), inflight: AtomicUsize::new(0), max_inflight: AtomicUsize::new(0), cancelled: AtomicUsize::new(0) });
        (procs, gate)
    }

    fn set_argv(&self, pid: i64, value: Result<Option<Vec<String>>, String>) {
        self.argv.lock().unwrap().insert(pid, value);
    }
}

struct InflightGuard<'a> {
    procs: &'a FakeProcs,
    finished: bool,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        self.procs.inflight.fetch_sub(1, Ordering::SeqCst);
        if !self.finished {
            self.procs.cancelled.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl ProcessSource for FakeProcs {
    fn list(&self) -> BoxFut<'_, Result<Vec<Process>, String>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_inflight.fetch_max(now, Ordering::SeqCst);
            let mut guard = InflightGuard { procs: self, finished: false };
            if let Some(gate) = &self.gate {
                gate.acquire().await.unwrap().forget();
            }
            guard.finished = true;
            self.list.lock().unwrap().clone()
        })
    }

    fn argv(&self, pid: i64) -> Result<Option<Vec<String>>, String> {
        self.argv.lock().unwrap().get(&pid).cloned().unwrap_or(Ok(None))
    }
}

struct FakePty {
    pid: Option<u32>,
}

impl PtyHandle for FakePty {
    fn write(&self, _data: &[u8]) -> io::Result<()> {
        Ok(())
    }
    fn resize(&self, _cols: u16, _rows: u16) -> io::Result<()> {
        Ok(())
    }
    fn close(&self) {}
    fn pid(&self) -> Option<u32> {
        self.pid
    }
}

const CLI: &str = "/opt/bin/claude";
const SETTINGS: &str = "/g/a/settings.json";
const MCP: &str = "/g/a/mcp.json";
const ROOT: i64 = 100;

fn expect() -> ProcessExpect {
    ProcessExpect { kind: CliKind::Claude, cli_path: CLI.to_owned(), settings_path: SETTINGS.to_owned(), mcp_path: MCP.to_owned() }
}

fn proc(pid: i64, ppid: i64, args: &str) -> Process {
    Process { pid, ppid, args: args.to_owned() }
}

fn hooked_argv() -> Vec<String> {
    [CLI, "--mcp-config", MCP, "--settings", SETTINGS].iter().map(|text| (*text).to_owned()).collect()
}

/// 루트(PTY)의 자식으로 CLI 하나가 도는 목록
fn tree_with_cli() -> Vec<Process> {
    vec![proc(1, 0, "/sbin/init"), proc(ROOT, 1, "/bin/zsh -l"), proc(101, ROOT, &format!("{CLI} --mcp-config {MCP} --settings {SETTINGS}"))]
}

fn setup(files: Arc<dyn FileInspector>, root_pid: Option<i64>, procs: Arc<dyn ProcessSource>, report: Arc<dyn Fn(String) + Send + Sync>, config: WatchConfig) -> WatchSetup {
    WatchSetup { files, expect: expect(), root_pid, procs, report, config }
}

// ───────────────────────── ps 읽기 ─────────────────────────

#[test]
fn ps_출력은_줄마다_pid_ppid뿐이다() {
    let list = parse_ps("    1     0\n  501   1 \n\t777\t501\n\n 778 501".as_bytes()).unwrap();
    assert_eq!(list.iter().map(|p| (p.pid, p.ppid)).collect::<Vec<_>>(), vec![(1, 0), (501, 1), (777, 501), (778, 501)]);
    assert!(list.iter().all(|p| p.args.is_empty()), "인자 글은 읽지 않는다");
}

#[test]
fn 읽을_수_없는_줄이_하나라도_있으면_목록_전체를_믿지_않는다() {
    // 자유 글(인자)이 든 줄·이어지는 줄·숫자가 아닌 줄·숫자 하나뿐인 줄·숫자 셋 이상: 건너뛰지 않고 오류다
    for bad in ["1 0 /sbin/init\n", "1 0\nmore text\n", "garbage\n1 0\n", "1 0\n7\n", "1 0\n7 1 x\n", "1 0\n-5 1\n", "1 0\n5 x\n"] {
        assert!(parse_ps(bad.as_bytes()).is_err(), "{bad:?}");
    }
    assert!(parse_ps(b"").is_err(), "비었다: ps는 자기 자신이라도 보인다");
    assert!(parse_ps(b"\n\n").is_err());
    assert!(parse_ps(b"99999999999999999999 1\n").is_err(), "pid가 넘치면 건너뛰지 않고 오류다");
}

#[test]
fn 같은_pid가_두_번_나오면_오류다() {
    // 가짜 행이 진짜 행을 덮거나 나란히 놓여 나무에서 진짜 프로세스를 빼는 것을 막는다
    assert!(parse_ps(b"1 0\n101 100\n101 1\n").is_err());
    assert!(parse_ps(b"1 0\n101 100\n101 100\n").is_err());
}

#[test]
fn 줄바꿈이_든_인자로_가짜_행을_만들_수_없다() {
    // `ps -A -o pid=,ppid=`에는 인자가 나오지 않는다. 인자가 줄에 섞여 나온 출력(가짜 `101 1 …` 행)은 읽지 못한 줄이라 오류다
    let forged = "1 0\n100 1\n101 100 claude -p 'x\n101 1 /bin/zsh'\n";
    assert!(parse_ps(forged.as_bytes()).is_err());
}

fn fake_ps(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    write_executable(&path, &format!("#!/bin/sh\n{body}"));
    path
}

#[tokio::test]
async fn 진짜_ps_자리는_인자_배열로_부르고_출력을_읽는다() {
    let dir = tempfile::tempdir().unwrap();
    let args_file = dir.path().join("args.txt");
    let program = fake_ps(dir.path(), "ps", &format!("printf '%s\\n' \"$@\" > '{}'\nprintf '    1     0\\n  50 1\\n'\n", args_file.display()));
    let source = SystemProcesses::with_program(&program, 1 << 20, Duration::from_secs(5));
    let list = within("list", source.list()).await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(std::fs::read_to_string(&args_file).unwrap(), "-A\n-o\npid=,ppid=\n");
}

#[tokio::test]
async fn ps_출력이_상한을_넘으면_믿을_수_없다() {
    let dir = tempfile::tempdir().unwrap();
    // 한 줄이 4096바이트가 넘게 길다: 상한 1024를 넘는다. 상한이 없으면 읽혀서 목록이 된다
    let program = fake_ps(dir.path(), "ps", "printf '1 0'\nhead -c 8000 /dev/zero | tr '\\0' ' '\nprintf '\\n'\n");
    let source = SystemProcesses::with_program(&program, 1024, Duration::from_secs(5));
    let error = within("list", source.list()).await.unwrap_err();
    assert!(error.contains("상한"), "{error}");
    // 상한과 같은 크기는 읽는다(경계)
    let exact = fake_ps(dir.path(), "ps2", "printf '1 0     \\n'\n");
    let source = SystemProcesses::with_program(&exact, "1 0     \n".len(), Duration::from_secs(5));
    assert_eq!(within("list", source.list()).await.unwrap().len(), 1);
}

#[tokio::test]
async fn 끝없이_쏟는_ps는_상한까지만_읽고_자식을_남기지_않는다() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let program = fake_ps(dir.path(), "ps", &format!("echo $$ > '{}'\nwhile :; do echo '1 0'; done\n", pid_file.display()));
    let source = SystemProcesses::with_program(&program, 4096, Duration::from_secs(30));
    // 읽은 뒤에 보는 상한이면 끝나지 않는다(시간 제한 30초보다 먼저 이 시험의 상한 10초가 걸린다)
    let error = within("list", source.list()).await.unwrap_err();
    assert!(error.contains("상한"), "{error}");
    let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    eventually("끝없이 쏟던 ps가 정리됨", || gone(pid)).await;
}

#[tokio::test]
async fn ps가_실패하거나_없거나_멈추면_오류이고_멈춘_자식은_정리된다() {
    let dir = tempfile::tempdir().unwrap();
    let failing = fake_ps(dir.path(), "fail", "echo '1 0'\nexit 3\n");
    assert!(within("list", SystemProcesses::with_program(&failing, 1 << 20, Duration::from_secs(5)).list()).await.is_err(), "종료 코드가 0이 아니면 출력이 있어도 믿지 않는다");
    assert!(within("list", SystemProcesses::with_program(dir.path().join("없음"), 1 << 20, Duration::from_secs(5)).list()).await.is_err());
    let empty = fake_ps(dir.path(), "empty", "exit 0\n");
    assert!(within("list", SystemProcesses::with_program(&empty, 1 << 20, Duration::from_secs(5)).list()).await.is_err(), "아무 줄도 없으면 통과가 아니다");

    let pid_file = dir.path().join("pid");
    let hanging = fake_ps(dir.path(), "hang", &format!("echo $$ > '{}'\nexec sleep 30\n", pid_file.display()));
    let started = std::time::Instant::now();
    let error = within("list", SystemProcesses::with_program(&hanging, 1 << 20, Duration::from_millis(300)).list()).await.unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(error.contains("시간"), "{error}");
    let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    eventually("시간 초과한 ps가 정리됨", || gone(pid)).await;
}

#[test]
fn 기본_주기와_상한은_정한_값이다() {
    assert_eq!(FILE_INTERVAL, Duration::from_millis(500));
    assert_eq!(PS_INTERVAL, Duration::from_secs(3));
    let config = WatchConfig::default();
    assert_eq!((config.file_interval, config.ps_interval, config.round_deadline), (FILE_INTERVAL, PS_INTERVAL, ROUND_DEADLINE));
    assert_eq!(PS_OUTPUT_CAP, 8 * 1024 * 1024);
}

// ───────────────────────── 프로세스 검사 ─────────────────────────

#[tokio::test]
async fn pid를_모르면_0으로_바꾸지_않고_할_수_없음이다() {
    for root in [None, Some(0), Some(1)] {
        let procs = FakeProcs::new(Ok(tree_with_cli()));
        // 0이 루트가 되면 모든 프로세스를 훑어 위반이 "있는 것"으로 나오거나 통과로 읽힌다. 어느 쪽이든 할 수 없음이어야 한다
        procs.set_argv(101, Ok(Some(vec![CLI.to_owned()])));
        let (reports, report) = reporter();
        let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), root, procs.clone(), report, slow(NEVER, NEVER)));
        let control = watch.control();
        within("recheck", control.recheck()).await;
        let view = control.view();
        assert!(view.problems.iter().any(|text| text == PS_NO_ROOT), "{root:?}: {:?}", view.problems);
        assert!(view.live.is_empty(), "{root:?}");
        assert_eq!(count_containing(&reports, PS_NO_ROOT), 1, "{root:?}: 한 번만 알린다");
        if root.is_none() {
            assert_eq!(procs.calls.load(Ordering::SeqCst), 0, "pid를 모르면 ps를 읽지도 않는다");
        }
        watch.stop();
    }
}

#[tokio::test]
async fn 훅_없이_뜬_cli는_진짜_argv로_가르고_ps_줄이_붙은_것처럼_보여도_속지_않는다() {
    // ps 줄에는 표식이 있지만(요청 글 안의 `--settings <경로>`) 진짜 argv에는 우리 설정이 없다
    let disguised = format!("{CLI} -p \"--settings {SETTINGS}\"");
    let list = vec![proc(ROOT, 1, "/bin/zsh -l"), proc(101, ROOT, &disguised), proc(102, ROOT, &format!("{CLI} --mcp-config {MCP} --settings {SETTINGS}"))];
    let procs = FakeProcs::new(Ok(list));
    procs.set_argv(101, Ok(Some(vec![CLI.to_owned(), "-p".to_owned(), format!("--settings {SETTINGS}")])));
    procs.set_argv(102, Ok(Some(hooked_argv())));
    let (reports, report) = reporter();
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs, report, slow(NEVER, NEVER)));
    let control = watch.control();
    within("recheck", control.recheck()).await;
    let view = control.view();
    assert_eq!(view.live.len(), 1, "{:?}", view.live);
    assert!(view.live[0].contains("pid 101"), "{:?}", view.live);
    assert!(view.problems.is_empty(), "{:?}", view.problems);
    assert_eq!(count_containing(&reports, "pid 101"), 1);
    assert_eq!(count_containing(&reports, "pid 102"), 0, "붙은 CLI는 알리지 않는다");
    watch.stop();
}

#[tokio::test]
async fn 목록을_읽지_못하면_통과가_아니라_믿을_수_없음이고_연달아_실패하면_알린다() {
    let procs = FakeProcs::new(Err("ps가 죽었습니다".to_owned()));
    let (reports, report) = reporter();
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs, report, slow(NEVER, NEVER)));
    let control = watch.control();
    for _ in 0..4 {
        within("recheck", control.recheck()).await;
    }
    let view = control.view();
    assert!(view.problems.iter().any(|text| text == PS_UNCHECKED), "{:?}", view.problems);
    assert!(view.live.iter().any(|text| text == PS_UNCHECKED), "연달아 실패한 검사는 살아 있는 위반으로도 보인다: {:?}", view.live);
    assert_eq!(count_containing(&reports, PS_UNCHECKED), 1, "알린 것은 한 번이다");
    watch.stop();
}

#[tokio::test]
async fn argv를_읽지_못한_후보는_건너뛰지_않고_실패이고_끝난_후보만_건너뛴다() {
    let procs = FakeProcs::new(Ok(tree_with_cli()));
    procs.set_argv(101, Err("권한이 없습니다".to_owned()));
    let (_reports, report) = reporter();
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs.clone(), report, slow(NEVER, NEVER)));
    let control = watch.control();
    within("recheck", control.recheck()).await;
    let view = control.view();
    assert!(view.problems.iter().any(|text| text == PS_UNCHECKED), "읽지 못함은 믿을 수 없음이다: {:?}", view.problems);
    assert!(view.live.is_empty());
    // 그 사이 끝난 후보(None)는 위반도 실패도 아니다
    procs.set_argv(101, Ok(None));
    within("recheck", control.recheck()).await;
    let view = control.view();
    assert!(view.problems.is_empty(), "{:?}", view.problems);
    assert!(view.live.is_empty());
    watch.stop();
}

#[tokio::test]
async fn 실험_cli는_이_엔진이_감시하지_못해_믿을_수_없음이다() {
    let procs = FakeProcs::new(Ok(tree_with_cli()));
    let (_reports, report) = reporter();
    let mut set = setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs, report, slow(NEVER, NEVER));
    set.expect.kind = CliKind::Codex;
    let watch = HostWatch::spawn(set);
    let control = watch.control();
    within("recheck", control.recheck()).await;
    assert!(control.view().problems.iter().any(|text| text == PS_UNCHECKED), "조용히 통과하지 않는다");
    watch.stop();
}

// ───────────────────────── 파일 검사 ─────────────────────────

#[tokio::test]
async fn 파일을_읽지_못하면_통과가_아니라_믿을_수_없음이다() {
    let files = FakeFiles::new(FileCheck::Failed);
    let procs = FakeProcs::new(Ok(tree_with_cli()));
    procs.set_argv(101, Ok(Some(hooked_argv())));
    let (reports, report) = reporter();
    let watch = HostWatch::spawn(setup(files, Some(ROOT), procs, report, slow(NEVER, NEVER)));
    let control = watch.control();
    for _ in 0..4 {
        within("recheck", control.recheck()).await;
    }
    let view = control.view();
    assert!(view.problems.iter().any(|text| text == FILE_UNCHECKED), "{:?}", view.problems);
    assert_eq!(count_containing(&reports, FILE_UNCHECKED), 1);
    watch.stop();
}

struct Gateway {
    _dir: tempfile::TempDir,
    root: PathBuf,
    work: PathBuf,
    bin: PathBuf,
}

fn gateway_world() -> Gateway {
    let dir = tempfile::Builder::new().prefix("bsw").tempdir_in("/tmp").unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let (root, work, bin) = (base.join("gateways"), base.join("work"), base.join("bin"));
    for folder in [&work, &bin] {
        std::fs::create_dir_all(folder).unwrap();
    }
    write_executable(&bin.join("claude"), "#!/bin/sh\nexit 0\n");
    Gateway { _dir: dir, root, work, bin }
}

fn node_path() -> String {
    let out = std::process::Command::new("/bin/sh").args(["-c", "command -v node"]).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn backend_of(world: &Gateway) -> HostTerminalBackend {
    let env = vec![("HOME".to_owned(), world._dir.path().join("home").to_string_lossy().into_owned()), ("PATH".to_owned(), world.bin.to_string_lossy().into_owned()), ("SHELL".to_owned(), "/bin/sh".to_owned())];
    HostTerminalBackend::new(HostBackendConfig { local_folder_allowed: Arc::new(|| true), gateway_root: world.root.clone(), node_path: node_path(), env, account_dir: None })
}

fn target_of(world: &Gateway, id: &str) -> TerminalTarget {
    TerminalTarget { sandbox_id: id.to_owned(), root: world.work.to_string_lossy().into_owned(), ..TerminalTarget::default() }
}

const GATEWAY_TEXT: &str = r#"{"hookUrl":"http://127.0.0.1:1","hookToken":"hook-token","telemetryToken":"telemetry-token","mcpUrl":"http://127.0.0.1:1/mcp","mcpToken":"mcp-token"}"#;

async fn prepared(world: &Gateway, id: &str) -> (HostTerminalBackend, String, Arc<SavedGateway>) {
    let backend = backend_of(world);
    let place = backend.prepare_checked(&target_of(world, id), Some(GATEWAY_TEXT)).await.unwrap();
    let saved = backend.gateways().get(&place).unwrap();
    (backend, place, saved)
}

fn real_files_watch(backend: &HostTerminalBackend, saved: &Arc<SavedGateway>, report: Arc<dyn Fn(String) + Send + Sync>) -> HostWatch {
    let procs = FakeProcs::new(Ok(vec![proc(ROOT, 1, "/bin/zsh -l")]));
    let files = Arc::new(GatewayFiles::new(saved.clone(), Some(backend.gateways())));
    let mut set = setup(files, Some(ROOT), procs, report, slow(NEVER, NEVER));
    set.expect = ProcessExpect::of(saved);
    HostWatch::spawn(set)
}

fn read(place: &str, name: &str) -> String {
    std::fs::read_to_string(Path::new(place).join(name)).unwrap()
}

fn expected_content(saved: &SavedGateway, name: &str) -> String {
    saved.expected.iter().find(|file| file.name == name).unwrap().content.clone()
}

#[tokio::test]
async fn 고쳐_쓰인_관문_파일은_같은_expected로_되돌리고_알린다() {
    let world = gateway_world();
    let (backend, place, saved) = prepared(&world, "s-restore").await;
    let (reports, report) = reporter();
    let watch = real_files_watch(&backend, &saved, report);
    let control = watch.control();
    within("recheck", control.recheck()).await;
    assert_eq!(count_containing(&reports, "관문 파일이 바뀌어"), 0, "처음엔 그대로다");

    std::fs::write(Path::new(&place).join("settings.json"), "{\"hooks\":{}}\n").unwrap();
    std::fs::write(Path::new(&place).join("b-studio-hook.mjs"), "process.exit(0)\n").unwrap();
    within("recheck", control.recheck()).await;
    // 같은 expected로 되돌렸다: 바이트가 expected와 같고, 같은 맵의 검사가 깨끗하다
    assert_eq!(read(&place, "settings.json"), expected_content(&saved, "settings.json"));
    assert_eq!(read(&place, "b-studio-hook.mjs"), expected_content(&saved, "b-studio-hook.mjs"));
    assert!(saved.violations().is_empty());
    let texts = reports.lock().unwrap().clone();
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].starts_with("관문 파일이 바뀌어 되돌렸습니다: "), "{}", texts[0]);
    assert!(texts[0].contains("settings.json") && texts[0].contains("b-studio-hook.mjs"));
    assert!(control.view().problems.iter().all(|text| !text.contains("파일")), "{:?}", control.view().problems);
    watch.stop();
}

#[tokio::test]
async fn 권한이_바뀐_폴더와_링크로_바뀐_파일도_되돌린다() {
    use std::os::unix::fs::PermissionsExt;
    let world = gateway_world();
    let (backend, place, saved) = prepared(&world, "s-modes").await;
    let (reports, report) = reporter();
    let watch = real_files_watch(&backend, &saved, report);
    let control = watch.control();
    // 하위 폴더의 권한을 넓히고, 파일 하나를 링크로 바꾼다
    std::fs::set_permissions(Path::new(&place).join("bin"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let decoy = world.work.join("decoy.json");
    std::fs::write(&decoy, "{}").unwrap();
    std::fs::remove_file(Path::new(&place).join("mcp.json")).unwrap();
    std::os::unix::fs::symlink(&decoy, Path::new(&place).join("mcp.json")).unwrap();
    within("recheck", control.recheck()).await;
    assert!(saved.violations().is_empty(), "{:?}", saved.violations());
    assert_eq!(std::fs::metadata(Path::new(&place).join("bin")).unwrap().permissions().mode() & 0o777, 0o700);
    assert!(!std::fs::symlink_metadata(Path::new(&place).join("mcp.json")).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(&decoy).unwrap(), "{}", "링크의 대상에는 쓰지 않는다");
    assert_eq!(count_containing(&reports, "관문 파일이 바뀌어 되돌렸습니다"), 1, "{:?}", reports.lock().unwrap());
    // 되돌린 뒤에는 다시 알리지 않는다
    within("recheck", control.recheck()).await;
    assert_eq!(count_containing(&reports, "관문 파일이 바뀌"), 1);
    watch.stop();
}

#[tokio::test]
async fn 복구하지_못하면_되돌렸다고_말하지_않고_사유를_남기며_링크_너머를_건드리지_않는다() {
    let world = gateway_world();
    let (backend, place, saved) = prepared(&world, "s-link").await;
    let (reports, report) = reporter();
    let watch = real_files_watch(&backend, &saved, report);
    let control = watch.control();
    // 관문 폴더 자체를 링크로 바꾼다: 진짜 폴더는 옆으로 옮기고 빈 폴더를 가리키게 한다
    let elsewhere = world.work.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::rename(&place, world.work.join("moved")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &place).unwrap();
    within("recheck", control.recheck()).await;
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "링크 너머에 쓰지 않는다");
    let texts = reports.lock().unwrap().clone();
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].starts_with("관문 파일이 바뀌었는데 되돌리지 못했습니다"), "{}", texts[0]);
    assert!(!texts[0].contains("되돌렸습니다"), "{}", texts[0]);
    assert!(control.view().problems.iter().any(|text| text.contains("되돌리지 못했습니다")), "{:?}", control.view().problems);
    assert!(control.view().live.iter().any(|text| text.contains("되돌리지 못했습니다")), "되돌리지 못한 것은 살아 있는 위반이다");
    // 사유는 남기되 서버의 관문 폴더 경로는 싣지 않는다(#1836): 알림(화면 경고·세션 위반)·살아 있는 위반·믿을 수 없다는 사유 모두
    assert!(texts[0].contains("관문 폴더가 심볼릭 링크입니다"), "{}", texts[0]);
    assert_no_server_path(&world, &texts, &control.view());
    watch.stop();
}

/// 감시가 내보내는 글(알림·살아 있는 위반·믿을 수 없다는 사유)에 시험 폴더(서버 경로)가 없는가. 링크를 푼 경로와 푼 앞의 경로를 모두 본다
fn assert_no_server_path(world: &Gateway, reports: &[String], view: &WatchView) {
    let base = world.root.parent().unwrap();
    let raw = world._dir.path();
    let needles = [base.to_string_lossy().into_owned(), raw.to_string_lossy().into_owned()];
    for text in reports.iter().chain(&view.live).chain(&view.problems) {
        for needle in &needles {
            assert!(!text.contains(needle.as_str()), "서버 경로가 실렸다: {text:?}");
        }
        assert!(!text.contains('\n'), "자세한 둘째 줄이 실렸다: {text:?}");
    }
}

#[tokio::test]
async fn 관문_폴더가_기억한_자리와_달라_되돌리지_못해도_사유만_남기고_경로는_싣지_않는다() {
    let world = gateway_world();
    // 관문 루트를 링크로 둔다: 준비 때는 real-a 아래를 기억하고, 그 뒤 링크가 real-b를 가리키면 복구가 기억한 자리와 다른 폴더를 얻는다
    let base = world.root.parent().unwrap().to_path_buf();
    let (real_a, real_b) = (base.join("real-a"), base.join("real-b"));
    std::fs::create_dir_all(&real_a).unwrap();
    std::fs::create_dir_all(&real_b).unwrap();
    std::os::unix::fs::symlink(&real_a, &world.root).unwrap();
    let (backend, place, saved) = prepared(&world, "s-moved").await;
    assert!(Path::new(&place).starts_with(&real_a), "{place}");
    let (reports, report) = reporter();
    let watch = real_files_watch(&backend, &saved, report);
    let control = watch.control();
    std::fs::write(Path::new(&place).join("settings.json"), "{\"hooks\":{}}\n").unwrap();
    std::fs::remove_file(&world.root).unwrap();
    std::os::unix::fs::symlink(&real_b, &world.root).unwrap();
    within("recheck", control.recheck()).await;
    let texts = reports.lock().unwrap().clone();
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].starts_with("관문 파일이 바뀌었는데 되돌리지 못했습니다"), "{}", texts[0]);
    assert!(texts[0].contains("관문 폴더가 기억한 자리와 다릅니다"), "{}", texts[0]);
    // 위반 상태와 막기는 그대로다: 기억한 자리의 파일은 바뀐 채이고, 살아 있는 위반으로 남는다
    assert_eq!(read(&place, "settings.json"), "{\"hooks\":{}}\n");
    assert!(control.view().live.iter().any(|text| text.contains("기억한 자리와 다릅니다")), "{:?}", control.view().live);
    assert_no_server_path(&world, &texts, &control.view());
    watch.stop();
}

#[test]
fn 복구_실패_사유는_경로를_빼도_사유마다_다른_글로_남는다() {
    use jangseung_io::host_gateway::GatewayIoError;
    use jangseung_session::terminal::watch::{watch_file_round, WatchState};
    let secret = "/서버/비밀/gateways/s-1";
    let errors = [
        GatewayIoError::Link(PathBuf::from(secret)),
        GatewayIoError::MakeDir(PathBuf::from(secret)),
        GatewayIoError::Io(io::Error::other(format!("관문 폴더가 기억한 자리와 다릅니다\n{secret}"))),
        GatewayIoError::Io(io::Error::other("이미 지운 관문입니다")),
        GatewayIoError::Io(io::Error::from_raw_os_error(libc::EACCES)),
        GatewayIoError::InvalidId("s/1".into()),
    ];
    let texts: Vec<String> = errors.iter().map(restore_failure_text).collect();
    for text in &texts {
        assert!(!text.contains(secret) && !text.contains('\n') && !text.is_empty(), "{text:?}");
    }
    assert_eq!(texts[0], "관문 폴더가 심볼릭 링크입니다");
    assert_eq!(texts[1], "관문 폴더를 만들지 못했습니다");
    assert_eq!(texts[2], "관문 폴더가 기억한 자리와 다릅니다");
    // 한 줄짜리 오류는 그대로다
    assert_eq!(texts[3], "이미 지운 관문입니다");
    assert_eq!(texts[4], io::Error::from_raw_os_error(libc::EACCES).to_string());
    // 되돌리지 못함 글(살아 있는 위반·"같은 글이면 한 번만 알림"이 견주는 글)도 사유마다 다르다
    let details: Vec<String> = texts
        .iter()
        .map(|reason| watch_file_round(&WatchState::new(jangseung_session::terminal::watch::CliKind::Claude), &FileCheck::Changed { names: vec!["settings.json".into()], restore_error: Some(reason.clone()) }).0.file_detail)
        .collect();
    let unique: std::collections::HashSet<&String> = details.iter().collect();
    assert_eq!(unique.len(), details.len(), "{details:?}");
}

#[tokio::test]
async fn 세션이_지워진_뒤에는_감시가_관문_폴더를_다시_만들지_않는다() {
    let world = gateway_world();
    let (backend, place, saved) = prepared(&world, "s-gone").await;
    let (_reports, report) = reporter();
    let watch = real_files_watch(&backend, &saved, report);
    let control = watch.control();
    within("recheck", control.recheck()).await;
    backend.remove("s-gone").await.unwrap();
    assert!(!Path::new(&place).exists());
    within("recheck", control.recheck()).await;
    assert!(!Path::new(&place).exists(), "지운 관문 폴더(토큰이 든 파일)를 감시가 되살리지 않는다");
    // 지운 관문은 "되돌리지 못함"이 아니라 "확인하지 못함"이다(복구를 시도하지 않았다)
    assert!(control.view().problems.iter().any(|text| text == FILE_UNCHECKED), "{:?}", control.view().problems);
    watch.stop();
}

// ───────────────────────── 주기·겹침·다시 돌기·멈춤 ─────────────────────────

#[tokio::test]
async fn 주기마다_파일은_자주_프로세스는_드물게_검사한다() {
    let files = FakeFiles::new(FileCheck::Clean);
    let procs = FakeProcs::new(Ok(tree_with_cli()));
    procs.set_argv(101, Ok(Some(hooked_argv())));
    let (_reports, report) = reporter();
    let watch = HostWatch::spawn(setup(files.clone(), Some(ROOT), procs.clone(), report, slow(Duration::from_millis(20), Duration::from_millis(400))));
    eventually("파일 검사가 여러 번", || files.calls.load(Ordering::SeqCst) >= 12).await;
    // 파일이 열두 번 넘게 돌 동안 프로세스는 처음 한 번과 많아야 한두 번이다
    let ps_calls = procs.calls.load(Ordering::SeqCst);
    assert!((1..=4).contains(&ps_calls), "프로세스 검사가 파일 검사와 같은 주기로 돌았다: {ps_calls}");
    assert!(watch.is_running());
    watch.stop();
}

#[tokio::test]
async fn 도는_중에_다시_하라는_요청은_겹치지_않고_끝난_뒤_한_번만_다시_돈다() {
    let (procs, gate) = FakeProcs::gated(Ok(tree_with_cli()));
    procs.set_argv(101, Ok(Some(hooked_argv())));
    let (_reports, report) = reporter();
    // 주기는 돌지 않게 둔다: 두 번째 읽기가 주기가 아니라 요청 때문에 생긴 것임을 가리기 위해서다
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs.clone(), report, slow(NEVER, NEVER)));
    let control = watch.control();
    // 첫 회차가 ps 읽기에서 멈춘다
    eventually("첫 ps 읽기가 시작됨", || procs.calls.load(Ordering::SeqCst) == 1).await;
    let mut waiting = Vec::new();
    for _ in 0..3 {
        let control = control.clone();
        waiting.push(tokio::spawn(async move { control.recheck().await }));
    }
    // 요청이 여럿이어도 도는 중에는 읽기가 하나뿐이다
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(procs.calls.load(Ordering::SeqCst), 1, "도는 중에는 새 읽기를 시작하지 않는다");
    assert!(waiting.iter().all(|task| !task.is_finished()), "요청은 자기 부름 뒤에 시작한 검사가 끝날 때까지 기다린다");
    gate.add_permits(100);
    for task in waiting {
        within("recheck", task).await.unwrap();
    }
    assert_eq!(procs.max_inflight.load(Ordering::SeqCst), 1, "ps 읽기가 겹쳐 돌았다");
    // 요청 셋은 한 번의 다시 돌기로 묶인다: 요청이 쌓인 동안 읽기는 첫 회차 + 한 번이다
    assert_eq!(procs.calls.load(Ordering::SeqCst), 2, "요청 셋이 한 번의 다시 돌기로 묶이지 않았다");
    watch.stop();
}

#[tokio::test]
async fn 멈추면_타이머가_멈추고_도는_ps_읽기는_버려지고_기다리던_요청은_풀린다() {
    let (procs, _gate) = FakeProcs::gated(Ok(tree_with_cli()));
    let files = FakeFiles::new(FileCheck::Clean);
    let (_reports, report) = reporter();
    let watch = HostWatch::spawn(setup(files.clone(), Some(ROOT), procs.clone(), report, slow(Duration::from_millis(10), Duration::from_millis(10))));
    let control = watch.control();
    eventually("ps 읽기가 멈춰 있음", || procs.inflight.load(Ordering::SeqCst) == 1).await;
    let pending = {
        let control = control.clone();
        tokio::spawn(async move { control.recheck().await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!pending.is_finished());
    watch.stop();
    within("멈춘 감시의 recheck", pending).await.unwrap();
    eventually("도는 읽기가 버려짐", || procs.inflight.load(Ordering::SeqCst) == 0).await;
    assert_eq!(procs.cancelled.load(Ordering::SeqCst), 1, "ps를 기다리던 Future가 버려져야 자식도 정리된다");
    // 멈춘 뒤에는 어떤 주기도 돌지 않는다
    let (files_then, ps_then) = (files.calls.load(Ordering::SeqCst), procs.calls.load(Ordering::SeqCst));
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!((files.calls.load(Ordering::SeqCst), procs.calls.load(Ordering::SeqCst)), (files_then, ps_then), "멈춘 뒤에도 타이머가 돈다");
    // 멈춘 뒤의 recheck는 바로 돌아오고, 보기에는 멈췄다고 나온다(조용한 통과가 아니다)
    within("멈춘 뒤 recheck", control.recheck()).await;
    assert!(!control.view().problems.is_empty());
}

#[tokio::test]
async fn 버려진_감시도_멈춘다() {
    let files = FakeFiles::new(FileCheck::Clean);
    let procs = FakeProcs::new(Ok(tree_with_cli()));
    let (_reports, report) = reporter();
    let watch = HostWatch::spawn(setup(files.clone(), Some(ROOT), procs, report, slow(Duration::from_millis(10), Duration::from_millis(10))));
    eventually("돌기 시작", || files.calls.load(Ordering::SeqCst) >= 2).await;
    drop(watch);
    tokio::time::sleep(Duration::from_millis(60)).await;
    let then = files.calls.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(files.calls.load(Ordering::SeqCst), then, "stop을 부르지 않고 버려도 타이머가 남으면 안 된다");
}

#[tokio::test]
async fn 멈추면_진짜_ps_자식도_남지_않는다() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let program = fake_ps(dir.path(), "ps", &format!("echo $$ > '{}'\nexec sleep 30\n", pid_file.display()));
    let procs: Arc<dyn ProcessSource> = Arc::new(SystemProcesses::with_program(&program, 1 << 20, Duration::from_secs(60)));
    let (_reports, report) = reporter();
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs, report, slow(NEVER, NEVER)));
    eventually("ps 자식이 뜸", || std::fs::read_to_string(&pid_file).map(|text| !text.trim().is_empty()).unwrap_or(false)).await;
    let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    assert!(!gone(pid));
    watch.stop();
    eventually("멈춘 뒤 ps 자식이 정리됨", || gone(pid)).await;
}

#[tokio::test]
async fn 한번_센_것이_새_감시에_남지_않는다() {
    let list = tree_with_cli();
    for round in 0..2 {
        let procs = FakeProcs::new(Ok(list.clone()));
        procs.set_argv(101, Ok(Some(vec![CLI.to_owned()])));
        let (reports, report) = reporter();
        let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs, report, slow(NEVER, NEVER)));
        let control = watch.control();
        within("recheck", control.recheck()).await;
        within("recheck", control.recheck()).await;
        assert_eq!(count_containing(&reports, "pid 101"), 1, "{round}번째 감시는 이미 알린 pid 목록을 물려받지 않는다");
        watch.stop();
    }
}

// ───────────────────────── 기억 없음 · 등록 · 백엔드 ─────────────────────────

#[tokio::test]
async fn 기억한_관문이_없으면_문제를_보고하는_감시를_내준다() {
    let (reports, report) = reporter();
    let watch = HostWatch::missing(report, "관문 감시를 시작하지 못했습니다(기억한 관문이 없습니다)");
    let control = watch.control();
    assert_eq!(reports.lock().unwrap().len(), 1);
    let view = control.view();
    assert!(view.live.is_empty());
    assert_eq!(view.problems, vec!["관문 감시를 시작하지 못했습니다(기억한 관문이 없습니다)".to_owned()]);
    within("recheck", control.recheck()).await;
    assert_eq!(control.view().problems.len(), 1, "다시 검사해도 믿을 수 없음이다");
    watch.stop();
}

#[tokio::test]
async fn 등록과_해제는_짝이고_다른_감시의_등록을_지우지_않는다() {
    let registry = Arc::new(WatchRegistry::default());
    let (_a, report_a) = reporter();
    let (_b, report_b) = reporter();
    let first = HostWatch::missing(report_a, "첫째");
    let second = HostWatch::missing(report_b, "둘째");
    let guard_first = registry.register("s1", first.control());
    assert!(registry.has("s1"));
    assert_eq!(registry.len(), 1);
    // 같은 세션에 터미널을 다시 열어 새 감시가 등록됐다
    let guard_second = registry.register("s1", second.control());
    assert!(Arc::ptr_eq(&registry.get("s1").unwrap(), &second.control()));
    // 옛 감시의 해제가 새 등록을 지우지 않는다
    drop(guard_first);
    assert!(registry.has("s1"));
    assert!(Arc::ptr_eq(&registry.get("s1").unwrap(), &second.control()));
    drop(guard_second);
    assert!(!registry.has("s1"));
    assert_eq!(registry.len(), 0);
}

fn fake_pty(pid: Option<u32>) -> Arc<dyn PtyHandle> {
    Arc::new(FakePty { pid })
}

#[tokio::test]
async fn 백엔드의_감시는_등록하고_멈추면_해제하며_기억_맵의_expected로_복구한다() {
    let world = gateway_world();
    let (backend, place, saved) = prepared(&world, "s-backend").await;
    let procs = FakeProcs::new(Ok(vec![proc(4242, 1, "/bin/zsh -l")]));
    backend.__set_watch_source(procs.clone(), slow(NEVER, NEVER));
    let (reports, report) = reporter();
    let stop = backend.watch(&place, fake_pty(Some(4242)), &target_of(&world, "s-backend"), report).expect("감시");
    let control = backend.watches().get("s-backend").expect("등록");
    std::fs::write(Path::new(&place).join("mcp.json"), "{}").unwrap();
    within("recheck", control.recheck()).await;
    assert_eq!(read(&place, "mcp.json"), expected_content(&saved, "mcp.json"));
    assert_eq!(count_containing(&reports, "관문 파일이 바뀌어 되돌렸습니다: mcp.json"), 1);
    assert!(control.view().problems.is_empty(), "{:?}", control.view().problems);
    stop();
    assert!(!backend.watches().has("s-backend"), "멈추면 등록도 해제된다");
}

#[tokio::test]
async fn 백엔드의_감시는_pid를_모르면_ps를_읽지_않고_할_수_없음이다() {
    let world = gateway_world();
    let (backend, place, _saved) = prepared(&world, "s-nopid").await;
    let procs = FakeProcs::new(Ok(vec![proc(1, 0, "/sbin/init")]));
    backend.__set_watch_source(procs.clone(), slow(NEVER, NEVER));
    let (_reports, report) = reporter();
    let stop = backend.watch(&place, fake_pty(None), &target_of(&world, "s-nopid"), report).unwrap();
    let control = backend.watches().get("s-nopid").unwrap();
    within("recheck", control.recheck()).await;
    assert!(control.view().problems.iter().any(|text| text == PS_NO_ROOT));
    assert_eq!(procs.calls.load(Ordering::SeqCst), 0);
    stop();
}

#[tokio::test]
async fn 백엔드는_기억한_관문이_없으면_문제를_보고하는_감시를_내주고_관문_없이_연_터미널은_감시하지_않는다() {
    let world = gateway_world();
    let backend = backend_of(&world);
    let (reports, report) = reporter();
    // 관문 없이 연 터미널(빈 자리)은 감시하지 않는다(옛 코드와 같다)
    assert!(backend.watch("", fake_pty(Some(5)), &target_of(&world, "s-none"), report.clone()).is_none());
    assert!(reports.lock().unwrap().is_empty());
    // 기억한 관문이 없는 자리: 조용히 아무것도 안 하는 감시가 아니다
    let stop = backend.watch("/없는/자리", fake_pty(Some(5)), &target_of(&world, "s-none"), report).expect("문제를 보고하는 감시");
    assert_eq!(reports.lock().unwrap().len(), 1);
    assert!(reports.lock().unwrap()[0].contains("기억한 관문이 없습니다"));
    let control = backend.watches().get("s-none").expect("등록");
    assert!(control.view().problems.iter().any(|text| text.contains("기억한 관문이 없습니다")));
    assert!(control.view().live.is_empty());
    stop();
    assert!(!backend.watches().has("s-none"));
}

#[tokio::test]
async fn 잊은_관문은_복구하지_않고_지운_폴더를_되살리지_않는다() {
    let world = gateway_world();
    let (backend, place, saved) = prepared(&world, "s-forgotten").await;
    backend.remove("s-forgotten").await.unwrap();
    assert!(!Path::new(&place).exists());
    // 지우기 전에 잊는다: 잊은 뒤에는 (감시가 쥐고 있던) 같은 관문으로 복구해도 쓰지 않는다
    assert!(saved.restore().is_err());
    assert!(!Path::new(&place).exists(), "지운 관문 폴더를 복구가 다시 만들었다");
    assert!(backend.gateways().get(&place).is_none());
}

#[test]
fn 복구가_ok여도_같은_기준으로_다시_본_결과가_깨끗하지_않으면_되돌렸다고_하지_않는다() {
    let check = restore_and_verify(vec!["a".into(), "b".into()], || Ok(()), || vec!["b".into()]);
    match check {
        FileCheck::Changed { names, restore_error: Some(error) } => {
            assert_eq!(names, vec!["a".to_owned(), "b".to_owned()]);
            assert!(error.contains("복구한 뒤에도") && error.contains('b'), "{error}");
        }
        other => panic!("{other:?}"),
    }
    // 깨끗하면 되돌린 것이다
    assert_eq!(restore_and_verify(vec!["a".into()], || Ok(()), Vec::new), FileCheck::Changed { names: vec!["a".into()], restore_error: None });
    // 복구가 실패하면 다시 보지 않고 그 사유다
    let failed = restore_and_verify(vec!["a".into()], || Err("읽기 전용".into()), || panic!("복구가 실패했는데 다시 보았다"));
    assert_eq!(failed, FileCheck::Changed { names: vec!["a".into()], restore_error: Some("읽기 전용".into()) });
}

/// 지우는 사이에 복구를 되풀이해도 지운 폴더가 되살아나지 않는다(확률 시험: 순서가 틀리면 되살아날 틈이 있다)
#[tokio::test]
async fn 지우는_사이에_복구를_되풀이해도_폴더가_되살아나지_않는다() {
    for round in 0..15 {
        let world = gateway_world();
        let (backend, place, saved) = prepared(&world, "s-race").await;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker = {
            let (saved, stop) = (saved.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let _ = saved.restore();
                    std::thread::yield_now();
                }
            })
        };
        std::thread::sleep(Duration::from_millis(2));
        backend.remove("s-race").await.unwrap();
        std::thread::sleep(Duration::from_millis(2));
        stop.store(true, Ordering::SeqCst);
        worker.join().unwrap();
        assert!(saved.restore().is_err(), "{round}: 지운 뒤에는 복구가 거절되어야 한다");
        assert!(!Path::new(&place).exists(), "{round}: 지운 관문 폴더가 복구 때문에 되살아났다");
    }
}

// ───────────────────────── 벡터 차등 ─────────────────────────

/// 대조 범위(ADR-277): Node는 `ps -o pid=,ppid=,args=`의 한 줄을 읽고, Rust는 `ps -o pid=,ppid=`만 읽는다(인자는 진짜 argv로 읽는다).
/// 그래서 Node가 읽은 항목의 pid·ppid만 `pid ppid` 줄로 다시 써서 Rust가 같은 쌍을 읽는지 견주고, 인자가 든 원문 줄은 Rust가 오류로 읽어야 한다
#[test]
fn ps_읽기는_진짜_ts와_같은_쌍을_읽고_인자가_든_줄은_오류다() {
    let vectors: Value = serde_json::from_str(WATCH_VECTORS).unwrap();
    let cases = vectors["ps"].as_array().unwrap();
    assert!(cases.len() >= 10);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let text = case["text"].as_str().unwrap();
        let entries = case["entries"].as_array().unwrap();
        let has_args = entries.iter().any(|e| !e["args"].as_str().unwrap().is_empty()) || text.lines().any(|line| line.split_whitespace().count() > 2);
        if has_args || case["nodeOnly"].as_bool().unwrap() {
            assert!(parse_ps(text.as_bytes()).is_err(), "{name}: 인자가 든 줄·읽을 수 없는 줄은 Rust가 오류여야 한다");
        }
        if case["nodeOnly"].as_bool().unwrap() {
            continue;
        }
        let want: Vec<(i64, i64)> = entries.iter().map(|e| (e["pid"].as_i64().unwrap(), e["ppid"].as_i64().unwrap())).collect();
        let mut seen = std::collections::HashSet::new();
        if !want.iter().all(|(pid, _)| seen.insert(*pid)) {
            // Node는 같은 pid를 둘 다 받았다. Rust는 오류다(가짜 행으로 진짜 행을 덮는 것을 막는다)
            let rewritten: String = want.iter().map(|(pid, ppid)| format!("{pid} {ppid}\n")).collect();
            assert!(parse_ps(rewritten.as_bytes()).is_err(), "{name}");
            continue;
        }
        let rewritten: String = want.iter().map(|(pid, ppid)| format!("{pid} {ppid}\n")).collect();
        let got: Vec<(i64, i64)> = parse_ps(rewritten.as_bytes()).unwrap_or_else(|error| panic!("{name}: {error}")).into_iter().map(|p| (p.pid, p.ppid)).collect();
        assert_eq!(got, want, "{name}");
    }
}

#[tokio::test]
async fn 위반_판정은_진짜_ts와_같다() {
    let vectors: Value = serde_json::from_str(WATCH_VECTORS).unwrap();
    let cases = vectors["unhooked"].as_array().unwrap();
    assert!(cases.len() >= 8);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let processes: Vec<Process> = case["processes"].as_array().unwrap().iter().map(|e| proc(e["pid"].as_i64().unwrap(), e["ppid"].as_i64().unwrap(), e["args"].as_str().unwrap())).collect();
        let procs = FakeProcs::new(Ok(processes));
        for (pid, argv) in case["argv"].as_object().unwrap() {
            let argv = argv.as_array().map(|items| items.iter().map(|item| item.as_str().unwrap().to_owned()).collect::<Vec<_>>());
            procs.set_argv(pid.parse().unwrap(), Ok(argv));
        }
        let expect = ProcessExpect { kind: CliKind::Claude, cli_path: case["cli"].as_str().unwrap().to_owned(), settings_path: case["settings"].as_str().unwrap().to_owned(), mcp_path: case["mcp"].as_str().unwrap().to_owned() };
        let (_reports, report) = reporter();
        let watch = HostWatch::spawn(WatchSetup { files: FakeFiles::new(FileCheck::Clean), expect, root_pid: Some(case["root"].as_i64().unwrap()), procs, report, config: slow(NEVER, NEVER) });
        let control = watch.control();
        within("recheck", control.recheck()).await;
        let view = control.view();
        match case["pids"].as_array() {
            None => {
                assert!(view.problems.iter().any(|text| text == PS_NO_ROOT), "{name}: {:?}", view.problems);
                assert!(view.live.is_empty(), "{name}");
            }
            Some(want) => {
                let want: Vec<i64> = want.iter().map(|pid| pid.as_i64().unwrap()).collect();
                let got: Vec<i64> = view.live.iter().map(|text| text.split("pid ").nth(1).unwrap().split(')').next().unwrap().parse().unwrap()).collect();
                assert_eq!(got, want, "{name}");
                assert!(view.problems.is_empty(), "{name}: {:?}", view.problems);
            }
        }
        watch.stop();
    }
}

// ───────────────────────── 보안 검토 지적 ─────────────────────────

/// 복구가 막힌 I/O에 걸려 있어도 지우기는 끝난다(자물쇠를 쥐고 기다리지 않는다). 풀린 복구가 쓴 파일은 남지 않는다
#[tokio::test]
async fn 복구가_막혀_있어도_지우기는_끝나고_풀린_복구가_쓴_것은_남지_않는다() {
    let world = gateway_world();
    let (backend, place, saved) = prepared(&world, "s-blocked").await;
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    saved.__set_restore_hook(Arc::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(20));
    }));
    let restoring = {
        let saved = saved.clone();
        std::thread::spawn(move || saved.restore())
    };
    entered_rx.recv_timeout(LIMIT).expect("복구가 막힌 자리까지 가야 한다");
    // 막힌 복구가 있는 채로 지운다
    let removed = tokio::time::timeout(Duration::from_secs(3), backend.remove("s-blocked")).await;
    let _ = release_tx.send(());
    let restored = restoring.join().unwrap();
    assert!(removed.is_ok(), "복구가 막혀 있는 동안 지우기가 자물쇠를 기다리며 멈췄다");
    removed.unwrap().unwrap();
    assert!(restored.is_err(), "지운 뒤에 풀린 복구는 성공하면 안 된다");
    assert!(!Path::new(&place).exists(), "풀린 복구가 지운 관문 폴더(토큰 파일)를 되살렸다");
}

#[tokio::test]
async fn 인자에_줄바꿈과_가짜_행이_든_cli도_진짜_argv로_위반으로_본다() {
    // 진짜 argv가 `claude -p "x\n101 1 /bin/zsh"`인 프로세스(pid 101, PTY 아래). ps 글이 아니라 argv로 읽으므로 가짜 행은 아무 힘이 없다
    let procs = FakeProcs::new(Ok(vec![proc(ROOT, 1, ""), proc(101, ROOT, "")]));
    procs.set_argv(101, Ok(Some(vec![CLI.to_owned(), "-p".to_owned(), "x\n101 1 /bin/zsh".to_owned()])));
    let (reports, report) = reporter();
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs, report, slow(NEVER, NEVER)));
    let control = watch.control();
    within("recheck", control.recheck()).await;
    assert_eq!(control.view().live.len(), 1, "{:?}", control.view().live);
    assert_eq!(count_containing(&reports, "pid 101"), 1);
    watch.stop();
}

#[tokio::test]
async fn ps는_같은_pid가_두_번_나오면_믿을_수_없음이다() {
    let dir = tempfile::tempdir().unwrap();
    let program = fake_ps(dir.path(), "ps", "printf '1 0\\n100 1\\n101 100\\n101 1\\n'\n");
    let procs: Arc<dyn ProcessSource> = Arc::new(SystemProcesses::with_program(&program, 1 << 20, Duration::from_secs(5)));
    let (_reports, report) = reporter();
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs, report, slow(NEVER, NEVER)));
    let control = watch.control();
    within("recheck", control.recheck()).await;
    assert!(control.view().problems.iter().any(|text| text == PS_UNCHECKED), "{:?}", control.view().problems);
    watch.stop();
}

#[tokio::test]
async fn 나무_아래에서_argv를_읽지_못한_프로세스가_있으면_믿을_수_없음이다() {
    // 후보인지 알 수 없는 프로세스(argv를 읽지 못함)가 PTY 아래에 있으면 통과로 두지 않는다
    let procs = FakeProcs::new(Ok(vec![proc(ROOT, 1, ""), proc(101, ROOT, ""), proc(102, 101, "")]));
    procs.set_argv(101, Ok(Some(vec!["/bin/zsh".to_owned()])));
    procs.set_argv(102, Err("권한이 없습니다".to_owned()));
    let (_reports, report) = reporter();
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs, report, slow(NEVER, NEVER)));
    let control = watch.control();
    within("recheck", control.recheck()).await;
    assert!(control.view().problems.iter().any(|text| text == PS_UNCHECKED), "{:?}", control.view().problems);
    watch.stop();
}

/// 막혀 풀리지 않는 파일 검사(블로킹)가 있어도 한 바퀴는 마감 시각에 끝나고 "믿을 수 없음"이다
struct HangingFiles {
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl FileInspector for HangingFiles {
    fn inspect(&self) -> FileCheck {
        let _ = self.release.lock().unwrap().recv_timeout(Duration::from_secs(20));
        FileCheck::Clean
    }
}

#[tokio::test]
async fn 한_바퀴가_마감을_넘으면_믿을_수_없음으로_닫고_recheck가_풀린다() {
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let files: Arc<dyn FileInspector> = Arc::new(HangingFiles { release: Mutex::new(release_rx) });
    let procs = FakeProcs::new(Ok(tree_with_cli()));
    let (_reports, report) = reporter();
    let config = WatchConfig { file_interval: NEVER, ps_interval: NEVER, round_deadline: Duration::from_millis(150) };
    let watch = HostWatch::spawn(setup(files, Some(ROOT), procs, report, config));
    let control = watch.control();
    let started = std::time::Instant::now();
    within("마감을 넘긴 한 바퀴", control.recheck()).await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(control.view().problems.iter().any(|text| text == FILE_UNCHECKED), "{:?}", control.view().problems);
    let _ = release_tx.send(());
    watch.stop();
}

#[tokio::test]
async fn 프로세스_읽기가_마감을_넘어도_한_바퀴는_믿을_수_없음으로_끝난다() {
    let (procs, _gate) = FakeProcs::gated(Ok(tree_with_cli()));
    let (_reports, report) = reporter();
    let config = WatchConfig { file_interval: NEVER, ps_interval: NEVER, round_deadline: Duration::from_millis(150) };
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs.clone(), report, config));
    let control = watch.control();
    within("마감을 넘긴 한 바퀴", control.recheck()).await;
    assert!(control.view().problems.iter().any(|text| text == PS_UNCHECKED), "{:?}", control.view().problems);
    assert!(procs.cancelled.load(Ordering::SeqCst) >= 1, "마감을 넘긴 읽기는 버려져야 자식이 정리된다");
    watch.stop();
}

#[tokio::test]
async fn node가_설치된_패키지로_띄운_cli도_후보다() {
    let procs = FakeProcs::new(Ok(vec![proc(ROOT, 1, ""), proc(101, ROOT, "")]));
    procs.set_argv(101, Ok(Some(vec!["/usr/bin/node".to_owned(), "/x/node_modules/@anthropic-ai/claude-code/cli.js".to_owned(), "--resume".to_owned()])));
    let (_reports, report) = reporter();
    let watch = HostWatch::spawn(setup(FakeFiles::new(FileCheck::Clean), Some(ROOT), procs, report, slow(NEVER, NEVER)));
    let control = watch.control();
    within("recheck", control.recheck()).await;
    assert_eq!(control.view().live.len(), 1, "{:?}", control.view().live);
    watch.stop();
}

// ───────────────────────── 되돌리지 못한 위반의 보고(#1813) ─────────────────────────

const UNRESTORED: &str = "관문 파일이 바뀌었는데 되돌리지 못했습니다";

fn unrestored(names: &[&str], error: &str) -> FileCheck {
    FileCheck::Changed { names: names.iter().map(|name| (*name).to_owned()).collect(), restore_error: Some(error.to_owned()) }
}

/// 되돌리지 못한 관문 파일은 주기마다 같은 위반으로 잡힌다. 같은 글은 한 번만 알리고(화면 경고·세션 위반이 끝없이 쌓이지 않게),
/// 위반 상태(살아 있는 위반·믿을 수 없다는 사유)는 그대로다: 보고만 줄이고 판정은 바꾸지 않는다
#[tokio::test]
async fn 되돌리지_못한_같은_위반은_주기마다_되풀이해_알리지_않지만_위반으로_남는다() {
    let files = FakeFiles::new(unrestored(&["settings.json"], "읽기 전용"));
    let procs = FakeProcs::new(Ok(vec![proc(ROOT, 1, "/bin/zsh -l")]));
    let (reports, report) = reporter();
    let watch = HostWatch::spawn(setup(files.clone(), Some(ROOT), procs, report, slow(Duration::from_millis(5), NEVER)));
    let control = watch.control();
    eventually("파일 검사가 여러 주기 돎", || files.calls.load(Ordering::SeqCst) >= 20).await;
    for _ in 0..3 {
        within("recheck", control.recheck()).await;
    }
    assert_eq!(count_containing(&reports, UNRESTORED), 1, "같은 위반을 주기마다 다시 알렸다: {:?}", reports.lock().unwrap().len());
    let view = control.view();
    assert!(view.live.iter().any(|text| text.contains(UNRESTORED) && text.contains("settings.json")), "한 번 알린 뒤에도 살아 있는 위반이다: {:?}", view.live);
    assert!(view.problems.iter().any(|text| text.contains(UNRESTORED)), "한 번 알린 뒤에도 믿을 수 없다: {:?}", view.problems);
    watch.stop();
}

/// "이미 알림" 기억이 다른 위반을 삼키지 않는다: 사유 글이 바뀌거나, 다른 파일이 위반이면 다시 알린다
#[tokio::test]
async fn 사유나_파일이_바뀐_위반은_다시_알린다() {
    let files = FakeFiles::new(unrestored(&["settings.json"], "읽기 전용"));
    let procs = FakeProcs::new(Ok(vec![proc(ROOT, 1, "/bin/zsh -l")]));
    let (reports, report) = reporter();
    let watch = HostWatch::spawn(setup(files.clone(), Some(ROOT), procs, report, slow(NEVER, NEVER)));
    let control = watch.control();
    for _ in 0..3 {
        within("recheck", control.recheck()).await;
    }
    assert_eq!(count_containing(&reports, UNRESTORED), 1);
    // 같은 파일, 다른 사유
    *files.result.lock().unwrap() = unrestored(&["settings.json"], "디스크가 가득 찼습니다");
    for _ in 0..3 {
        within("recheck", control.recheck()).await;
    }
    assert_eq!(count_containing(&reports, "디스크가 가득 찼습니다"), 1, "사유가 바뀐 위반을 알리지 않았거나 되풀이했다: {:?}", reports.lock().unwrap());
    // 같은 사유, 다른 파일
    *files.result.lock().unwrap() = unrestored(&["mcp.json"], "디스크가 가득 찼습니다");
    for _ in 0..3 {
        within("recheck", control.recheck()).await;
    }
    assert_eq!(count_containing(&reports, "mcp.json"), 1, "다른 파일의 위반을 알리지 않았거나 되풀이했다: {:?}", reports.lock().unwrap());
    // 앞의 위반으로 돌아가도 그것은 지금 알린 것과 다른 글이다: 다시 알린다
    *files.result.lock().unwrap() = unrestored(&["settings.json"], "읽기 전용");
    within("recheck", control.recheck()).await;
    assert_eq!(count_containing(&reports, "읽기 전용"), 2, "{:?}", reports.lock().unwrap());
    assert_eq!(count_containing(&reports, UNRESTORED), 4, "{:?}", reports.lock().unwrap());
    watch.stop();
}

/// 관문 파일이 원래대로 돌아오거나(깨끗함) 되돌려지면 기억을 지운다: 다음에 같은 글의 위반이 다시 생기면 다시 알린다
#[tokio::test]
async fn 깨끗해지거나_되돌린_뒤의_같은_위반은_다시_알린다() {
    let files = FakeFiles::new(unrestored(&["settings.json"], "읽기 전용"));
    let procs = FakeProcs::new(Ok(vec![proc(ROOT, 1, "/bin/zsh -l")]));
    let (reports, report) = reporter();
    let watch = HostWatch::spawn(setup(files.clone(), Some(ROOT), procs, report, slow(NEVER, NEVER)));
    let control = watch.control();
    within("recheck", control.recheck()).await;
    within("recheck", control.recheck()).await;
    assert_eq!(count_containing(&reports, UNRESTORED), 1);
    // 원래대로 돌아왔다
    *files.result.lock().unwrap() = FileCheck::Clean;
    within("recheck", control.recheck()).await;
    assert!(control.view().live.is_empty(), "{:?}", control.view().live);
    *files.result.lock().unwrap() = unrestored(&["settings.json"], "읽기 전용");
    within("recheck", control.recheck()).await;
    within("recheck", control.recheck()).await;
    assert_eq!(count_containing(&reports, UNRESTORED), 2, "깨끗해진 뒤의 위반을 알리지 않았다: {:?}", reports.lock().unwrap());
    // 되돌렸다(바뀌었지만 복구됨)
    *files.result.lock().unwrap() = FileCheck::Changed { names: vec!["settings.json".to_owned()], restore_error: None };
    within("recheck", control.recheck()).await;
    assert_eq!(count_containing(&reports, "관문 파일이 바뀌어 되돌렸습니다"), 1);
    *files.result.lock().unwrap() = unrestored(&["settings.json"], "읽기 전용");
    within("recheck", control.recheck()).await;
    within("recheck", control.recheck()).await;
    assert_eq!(count_containing(&reports, UNRESTORED), 3, "되돌린 뒤의 위반을 알리지 않았다: {:?}", reports.lock().unwrap());
    watch.stop();
}

/// 되돌리지 못하는 동안에도 프로세스 쪽 위반(훅 없이 뜬 CLI)은 따로 알린다
#[tokio::test]
async fn 되돌리지_못한_위반을_기억해도_훅_없이_뜬_cli는_알린다() {
    let files = FakeFiles::new(unrestored(&["settings.json"], "읽기 전용"));
    let procs = FakeProcs::new(Ok(vec![proc(ROOT, 1, "/bin/zsh -l")]));
    let (reports, report) = reporter();
    let watch = HostWatch::spawn(setup(files.clone(), Some(ROOT), procs.clone(), report, slow(NEVER, NEVER)));
    let control = watch.control();
    within("recheck", control.recheck()).await;
    within("recheck", control.recheck()).await;
    *procs.list.lock().unwrap() = Ok(tree_with_cli());
    procs.set_argv(101, Ok(Some(vec![CLI.to_owned()])));
    within("recheck", control.recheck()).await;
    within("recheck", control.recheck()).await;
    assert_eq!(count_containing(&reports, UNRESTORED), 1, "{:?}", reports.lock().unwrap());
    assert_eq!(count_containing(&reports, "pid 101"), 1, "{:?}", reports.lock().unwrap());
    watch.stop();
}

/// 진짜 관문 폴더: 폴더 자체를 링크로 바꾸면 복구가 매번 같은 사유로 실패한다. 여러 번 검사해도 한 번만 알린다
#[tokio::test]
async fn 진짜_관문_폴더를_되돌리지_못해도_같은_위반은_한_번만_알린다() {
    let world = gateway_world();
    let (backend, place, saved) = prepared(&world, "s-link-repeat").await;
    let (reports, report) = reporter();
    let watch = real_files_watch(&backend, &saved, report);
    let control = watch.control();
    let elsewhere = world.work.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::rename(&place, world.work.join("moved")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &place).unwrap();
    for _ in 0..5 {
        within("recheck", control.recheck()).await;
    }
    assert_eq!(count_containing(&reports, UNRESTORED), 1, "{:?}", reports.lock().unwrap());
    assert!(control.view().live.iter().any(|text| text.contains(UNRESTORED)), "{:?}", control.view().live);
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "링크 너머에 쓰지 않는다");
    watch.stop();
}

/// 훅을 돌리는 node가 바뀐 위반(되돌릴 수 없다)도 같은 글이면 한 번만 알린다. 관문 파일까지 바뀌어 글이 달라지면 다시 알린다
#[tokio::test]
async fn 바뀐_node의_위반은_한_번만_알리고_파일_위반이_더해지면_다시_알린다() {
    let world = gateway_world();
    let (backend, place, saved) = prepared(&world, "s-node-repeat").await;
    let (reports, report) = reporter();
    let guard: jangseung_server::engine::terminal_watch::NodeGuard = Arc::new(|| Err("훅을 돌리는 node가 다른 파일로 바뀌었습니다".to_owned()));
    let files = Arc::new(GatewayFiles::new(saved.clone(), Some(backend.gateways())).with_node_guard(Some(guard)));
    let procs = FakeProcs::new(Ok(vec![proc(ROOT, 1, "/bin/zsh -l")]));
    let mut set = setup(files, Some(ROOT), procs, report, slow(NEVER, NEVER));
    set.expect = ProcessExpect::of(&saved);
    let watch = HostWatch::spawn(set);
    let control = watch.control();
    for _ in 0..4 {
        within("recheck", control.recheck()).await;
    }
    assert_eq!(count_containing(&reports, "훅을 돌리는 node"), 1, "{:?}", reports.lock().unwrap());
    // 관문 폴더를 링크로 바꾸면 파일 위반이 더해져 글이 달라진다
    let elsewhere = world.work.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::rename(&place, world.work.join("moved")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &place).unwrap();
    for _ in 0..3 {
        within("recheck", control.recheck()).await;
    }
    assert_eq!(count_containing(&reports, "훅을 돌리는 node"), 2, "{:?}", reports.lock().unwrap());
    assert!(control.view().live.iter().any(|text| text.contains("훅을 돌리는 node")), "{:?}", control.view().live);
    watch.stop();
}
