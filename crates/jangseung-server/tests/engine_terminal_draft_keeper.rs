//! 쓰다 만 글 지킴이(ADR-369, #1943)의 행동 시험. 진짜 `DraftKeeper`에 가짜 CLI 화면을 먹이고 가짜 터미널 쓰기를 건다. 임시 폴더만 쓴다.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jangseung_server::engine::terminal_core::TerminalSize;
use jangseung_server::engine::terminal_draft::{read_draft_file, write_draft_file, DraftFile, DraftKeeper, DraftSeal, DraftSetup, DraftTiming, InputState, LeftoverEntry, LeftoverFn, LiveEntry, WriteFn};

const SIZE: TerminalSize = TerminalSize { cols: 100, rows: 12 };
const DRAFT: &str = "README.md의 첫 줄만 읽어서 알려 줘.";

fn rule() -> String {
    "─".repeat(90)
}

/// 실제 Claude Code 입력창 모양의 화면 바이트(붙여 넣기 모드 켬)
fn screen(box_lines: &[&str]) -> Vec<u8> {
    let mut lines = vec!["  ⎿  Stop says: ok".to_owned(), String::new(), rule()];
    lines.extend(box_lines.iter().map(|line| (*line).to_owned()));
    lines.push(rule());
    lines.push("  ⏵⏵ auto mode on".to_owned());
    format!("\x1b[?2004h\x1b[2J\x1b[H{}", lines.join("\r\n")).into_bytes()
}

fn setup_in(dir: &Path) -> DraftSetup {
    let file = dir.join(".git").join("b-studio").join("terminal-draft.json");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    let seal = DraftSeal::new(vec![7; 32], file.to_string_lossy().into_owned());
    let mut setup = DraftSetup::new(file, seal, Arc::new(|| true));
    setup.timing = DraftTiming { save_every: Duration::from_millis(20), signal_timeout: Duration::from_millis(400), box_wait: Duration::from_millis(300), poll: Duration::from_millis(10) };
    setup
}

fn tmp() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("draft-keeper-").tempdir().unwrap()
}

fn wait_until(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if check() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

#[derive(Clone, Default)]
struct Probe {
    written: Arc<Mutex<Vec<String>>>,
    leftovers: Arc<Mutex<Vec<Option<String>>>>,
}

impl Probe {
    fn written(&self) -> Vec<String> {
        self.written.lock().unwrap().clone()
    }
    fn leftovers(&self) -> Vec<Option<String>> {
        self.leftovers.lock().unwrap().clone()
    }
}

/// 쓰기를 받으면 CLI가 입력창에 그린 것처럼 화면을 바꾸는 가짜 CLI를 건 지킴이
fn start(setup: &DraftSetup, resumed: bool, echo: bool) -> (Arc<DraftKeeper>, Probe) {
    let probe = Probe::default();
    let slot: Arc<Mutex<Option<Arc<DraftKeeper>>>> = Arc::new(Mutex::new(None));
    let (written, slot_for_write) = (probe.written.clone(), slot.clone());
    let write: WriteFn = Arc::new(move |data: &[u8]| {
        let text = String::from_utf8_lossy(data).into_owned();
        written.lock().unwrap().push(text.clone());
        if echo {
            if let (Some(pasted), Some(keeper)) = (text.strip_prefix("\x1b[200~").and_then(|rest| rest.strip_suffix("\x1b[201~")), slot_for_write.lock().unwrap().clone()) {
                keeper.feed(&screen(&[&format!("❯ {pasted}")]));
            }
        }
        true
    });
    let leftovers = probe.leftovers.clone();
    let on_leftover: LeftoverFn = Arc::new(move |text| leftovers.lock().unwrap().push(text));
    let keeper = Arc::new(DraftKeeper::start(setup, SIZE, resumed, write, on_leftover).unwrap());
    *slot.lock().unwrap() = Some(keeper.clone());
    keeper.wait_loaded();
    (keeper, probe)
}

fn file_of(setup: &DraftSetup) -> DraftFile {
    read_draft_file(&setup.file, &setup.seal)
}

fn seed(setup: &DraftSetup, data: &DraftFile) {
    write_draft_file(&setup.file, data, &setup.seal).unwrap();
}

fn live(text: &str) -> DraftFile {
    DraftFile { live: Some(LiveEntry { text: text.into(), saved_at: "T".into() }), leftover: None }
}

#[test]
fn 입력창에_글이_있으면_일정_간격으로_저장하고_비면_파일을_지운다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    let (keeper, _probe) = start(&setup, false, true);
    keeper.feed(&screen(&[&format!("❯ {DRAFT}")]));
    wait_until("저장", || file_of(&setup).live.map(|live| live.text) == Some(DRAFT.to_owned()));
    keeper.feed(&screen(&["❯"]));
    wait_until("비우면 지움", || !setup.file.exists());
    keeper.stop();
    keeper.wait_stopped();
}

/// Claude Code 전체 화면 모드(대체 화면)의 입력창 바이트: 가로줄의 칸 수를 고른다
fn fullscreen(rule_len: usize, box_line: &str) -> Vec<u8> {
    let rule = "─".repeat(rule_len);
    format!("\x1b[?2004h\x1b[?1049h\x1b[2J\x1b[H  ⎿  Stop says: ok\r\n\r\n{rule}\r\n{box_line}\r\n{rule}\r\n  ⏵⏵ auto mode on").into_bytes()
}

#[test]
fn 전체_화면_모드의_입력창도_저장하고_가로줄이_너비를_채우지_않는_대체_화면은_건드리지_않는다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    let (keeper, _probe) = start(&setup, false, true);
    keeper.feed(&fullscreen(usize::from(SIZE.cols), &format!("❯ {DRAFT}")));
    wait_until("전체 화면 입력창 저장", || file_of(&setup).live.map(|live| live.text) == Some(DRAFT.to_owned()));
    let before = std::fs::read_to_string(&setup.file).unwrap();
    // 너비보다 한 칸 짧은 가로줄(다른 전체 화면 프로그램)은 모른다: 저장해 둔 글을 바꾸지도 지우지도 않는다
    keeper.feed(&fullscreen(usize::from(SIZE.cols) - 1, "❯ 다른 프로그램의 글"));
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(std::fs::read_to_string(&setup.file).unwrap(), before);
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 실제_claude_전체_화면_입력창의_nbsp_모양을_저장한다() {
    // claude v2.1.352는 입력창 첫 줄을 `❯` + U+00A0 + 글로 그리고, 이어지는 줄은 보통 공백 두 칸으로 그린다(2026-12-19 #1806 실측)
    let dir = tmp();
    let setup = setup_in(dir.path());
    let (keeper, _probe) = start(&setup, false, true);
    keeper.feed(&fullscreen(usize::from(SIZE.cols), "❯\u{a0}첫째 줄 사과\r\n  둘째 줄 포도"));
    wait_until("NBSP 입력창 저장", || file_of(&setup).live.map(|live| live.text) == Some("첫째 줄 사과\n둘째 줄 포도".to_owned()));
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 입력창을_알아보지_못하면_저장_파일을_그대로_둔다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    seed(&setup, &live("그대로 둘 글"));
    let (keeper, _probe) = start(&setup, false, true);
    // 이어 붙인 대화가 없으므로 위 글은 "쓰다 만 글"로 옮겨 간다. 그 뒤 입력창을 모르는 화면(쉘)이 와도 파일은 건드리지 않는다
    wait_until("보여 주기", || file_of(&setup).leftover.is_some());
    let before = std::fs::read_to_string(&setup.file).unwrap();
    keeper.feed(b"\x1b[2J\x1b[H$ ls\r\na.txt\r\n");
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(std::fs::read_to_string(&setup.file).unwrap(), before);
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 이어_붙인_대화이면_신호가_온_뒤_빈_입력창에_괄호_붙여_넣기로_되살리고_엔터는_보내지_않는다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    seed(&setup, &live(DRAFT));
    let (keeper, probe) = start(&setup, true, true);
    keeper.feed(&screen(&["❯"]));
    // 신호가 오기 전에 빈 화면이 와도 저장해 둔 글을 지우지 않는다
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(file_of(&setup).live.map(|live| live.text), Some(DRAFT.to_owned()), "신호 전에는 저장하지 않는다");
    keeper.cli_up();
    wait_until("되살림", || !probe.written().is_empty());
    assert_eq!(probe.written(), vec![format!("\x1b[200~{DRAFT}\x1b[201~")], "붙여 넣기 한 덩어리뿐이고 Enter가 없다");
    wait_until("저장 유지", || file_of(&setup).live.map(|live| live.text) == Some(DRAFT.to_owned()));
    assert!(probe.leftovers().iter().all(Option::is_none) || probe.leftovers().is_empty(), "남긴 글이 없다: {:?}", probe.leftovers());
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 이어_붙인_대화가_아니면_입력창에_넣지_않고_쓰다_만_글로_보여_준다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    seed(&setup, &live(DRAFT));
    let (keeper, probe) = start(&setup, false, true);
    keeper.feed(&screen(&["❯"]));
    keeper.cli_up();
    wait_until("남김", || probe.leftovers().contains(&Some(DRAFT.to_owned())));
    assert!(probe.written().is_empty(), "입력창에 쓰지 않는다");
    let data = file_of(&setup);
    assert_eq!(data.leftover.map(|left| left.text), Some(DRAFT.to_owned()));
    assert!(data.live.is_none());
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 입력창에_이미_글이_있거나_여러_줄이거나_붙여_넣기를_받지_않으면_넣지_않고_남긴다() {
    for (name, saved, shown) in [
        ("이미 글이 있음", DRAFT.to_owned(), screen(&["❯ 다른 글"])),
        ("여러 줄", "첫 줄\n둘째 줄".to_owned(), screen(&["❯"])),
        ("붙여 넣기 모드 꺼짐", DRAFT.to_owned(), format!("\x1b[2J\x1b[H{}\r\n❯\r\n{}\r\n  s", rule(), rule()).into_bytes()),
        ("선택지 창", DRAFT.to_owned(), screen(&["❯ 1. Yes", "  2. No"])),
    ] {
        let dir = tmp();
        let setup = setup_in(dir.path());
        seed(&setup, &live(&saved));
        let (keeper, probe) = start(&setup, true, true);
        keeper.feed(&shown);
        keeper.cli_up();
        wait_until(name, || probe.leftovers().contains(&Some(saved.clone())));
        assert!(probe.written().is_empty(), "{name}: 쓰지 않는다");
        keeper.stop();
        keeper.wait_stopped();
    }
}

#[test]
fn 되살린_글이_입력창에_보이지_않으면_되살렸다고_하지_않고_남긴다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    seed(&setup, &live(DRAFT));
    let (keeper, probe) = start(&setup, true, false);
    keeper.feed(&screen(&["❯"]));
    keeper.cli_up();
    wait_until("남김", || probe.leftovers().contains(&Some(DRAFT.to_owned())));
    assert_eq!(probe.written().len(), 1, "한 번 쓰고 확인하지 못해 남겼다");
    assert!(file_of(&setup).leftover.is_some());
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 터미널에_쓰지_못하면_남긴다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    seed(&setup, &live(DRAFT));
    let leftovers: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let seen = leftovers.clone();
    let keeper = DraftKeeper::start(&setup, SIZE, true, Arc::new(|_: &[u8]| false), Arc::new(move |text| seen.lock().unwrap().push(text))).unwrap();
    keeper.wait_loaded();
    keeper.feed(&screen(&["❯"]));
    keeper.cli_up();
    wait_until("남김", || leftovers.lock().unwrap().contains(&Some(DRAFT.to_owned())));
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 신호가_오지_않으면_기한이_지난_뒤_남긴다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    seed(&setup, &live(DRAFT));
    let (keeper, probe) = start(&setup, true, true);
    keeper.feed(&screen(&["❯"]));
    wait_until("기한", || probe.leftovers().contains(&Some(DRAFT.to_owned())));
    assert!(probe.written().is_empty());
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 사용자가_요청을_보내면_쓰다_만_글을_치운다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    seed(&setup, &DraftFile { live: None, leftover: Some(LeftoverEntry { text: "남은 글".into(), saved_at: "T".into(), reason: "r".into() }) });
    let (keeper, probe) = start(&setup, false, true);
    assert_eq!(probe.leftovers(), vec![Some("남은 글".to_owned())], "열 때 desk에 보여 줄 글을 알린다");
    assert!(keeper.clear_leftover());
    assert_eq!(probe.leftovers().last(), Some(&None));
    assert!(file_of(&setup).leftover.is_none());
    assert!(!setup.file.exists(), "둘 다 비면 파일을 지운다");
    keeper.stop();
    keeper.wait_stopped();
    assert!(!keeper.clear_leftover(), "멈춘 뒤에는 거짓: 부른 쪽이 파일에서 치운다");
}

#[test]
fn 새_글을_쓰기_시작하면_앞의_쓰다_만_글은_넘어간_것이다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    seed(&setup, &DraftFile { live: None, leftover: Some(LeftoverEntry { text: "남은 글".into(), saved_at: "T".into(), reason: "r".into() }) });
    let (keeper, probe) = start(&setup, false, true);
    keeper.feed(&screen(&["❯ 새 글"]));
    wait_until("새 글 저장", || file_of(&setup).live.map(|live| live.text) == Some("새 글".to_owned()));
    assert!(file_of(&setup).leftover.is_none());
    assert_eq!(probe.leftovers().last(), Some(&None));
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 닫을_때_마지막으로_한_번_저장하고_닫은_뒤에는_쓰지_않는다() {
    let dir = tmp();
    let mut setup = setup_in(dir.path());
    setup.timing.save_every = Duration::from_secs(60);
    let (keeper, _probe) = start(&setup, false, true);
    keeper.feed(&screen(&[&format!("❯ {DRAFT}")]));
    assert!(!setup.file.exists(), "간격 전에는 쓰지 않는다");
    keeper.stop();
    keeper.wait_stopped();
    assert_eq!(file_of(&setup).live.map(|live| live.text), Some(DRAFT.to_owned()), "닫을 때 한 번 저장한다");
    std::fs::remove_dir_all(dir.path().join(".git")).unwrap();
    keeper.feed(&screen(&["❯ 닫은 뒤에 온 글"]));
    keeper.stop();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!dir.path().join(".git").exists(), "닫은 뒤에는 폴더도 만들지 않는다");
}

#[test]
fn 닫는_중인_쓰기가_끝나기_전에는_닫기를_기다리는_쪽이_돌아오지_않는다() {
    let dir = tmp();
    let mut setup = setup_in(dir.path());
    setup.timing.save_every = Duration::from_secs(60);
    let release = Arc::new(Mutex::new(false));
    let gate = release.clone();
    setup.before_write = Some(Arc::new(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !*gate.lock().unwrap() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }));
    let (keeper, _probe) = start(&setup, false, true);
    keeper.feed(&screen(&[&format!("❯ {DRAFT}")]));
    keeper.stop();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!keeper.is_stopped(), "마지막 저장이 문 앞에서 멈춰 있다");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let settled = Arc::new(AtomicUsize::new(0));
    let flag = settled.clone();
    let handle = std::thread::spawn(move || {
        rt.block_on(jangseung_server::engine::terminal_draft::settle_draft_stops());
        flag.store(1, Ordering::SeqCst);
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(settled.load(Ordering::SeqCst), 0, "settle은 쓰기가 끝나기를 기다린다");
    *release.lock().unwrap() = true;
    handle.join().unwrap();
    assert!(setup.file.exists());
}

#[test]
fn 시크릿이_있어_확인이_거절되면_파일을_쓰지_않는다() {
    let dir = tmp();
    let mut setup = setup_in(dir.path());
    setup.can_save = Arc::new(|| false);
    let (keeper, _probe) = start(&setup, false, true);
    keeper.feed(&screen(&[&format!("❯ {DRAFT}")]));
    std::thread::sleep(Duration::from_millis(150));
    keeper.stop();
    keeper.wait_stopped();
    assert!(!setup.file.exists(), "거절되면 쓰지 않는다");
    assert!(!dir.path().join(".git").join("b-studio").exists(), "폴더도 만들지 않는다");
}

#[test]
fn 확인하다_패닉해도_쓰지_않고_지킴이는_계속_돈다() {
    let dir = tmp();
    let mut setup = setup_in(dir.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    setup.can_save = Arc::new(move || {
        if count.fetch_add(1, Ordering::SeqCst) == 0 {
            panic!("확인이 터졌다");
        }
        true
    });
    let (keeper, _probe) = start(&setup, false, true);
    keeper.feed(&screen(&[&format!("❯ {DRAFT}")]));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!setup.file.exists(), "패닉한 확인은 거절이다");
    keeper.feed(&screen(&["❯ 다음 글"]));
    wait_until("다음 저장", || file_of(&setup).live.map(|live| live.text) == Some("다음 글".to_owned()));
    keeper.stop();
    keeper.wait_stopped();
}

#[cfg(unix)]
#[test]
fn 저장_자리가_링크면_쓰지_않고_링크_너머를_건드리지_않는다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, dir.path().join(".git").join("b-studio")).unwrap();
    let (keeper, _probe) = start(&setup, false, true);
    keeper.feed(&screen(&[&format!("❯ {DRAFT}")]));
    std::thread::sleep(Duration::from_millis(150));
    keeper.stop();
    keeper.wait_stopped();
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn 입력창_상태는_비었다고_읽힌_때만_비어_있다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    let (keeper, _probe) = start(&setup, false, true);
    assert_eq!(keeper.input_state(), InputState::Unknown, "아직 아무것도 안 그려졌다");
    keeper.feed(&screen(&["❯"]));
    assert_eq!(keeper.input_state(), InputState::Empty);
    keeper.feed(&screen(&["❯ 글"]));
    assert_eq!(keeper.input_state(), InputState::Typed);
    keeper.feed(&screen(&["❯ 1. Yes"]));
    assert_eq!(keeper.input_state(), InputState::Unknown, "선택지 창");
    keeper.feed(&format!("\x1b[?2004l\x1b[2J\x1b[H{}\r\n❯\r\n{}\r\n  s", rule(), rule()).into_bytes());
    assert_eq!(keeper.input_state(), InputState::Unknown, "붙여 넣기를 받지 않으면 모른다");
    keeper.feed(&screen(&["❯"]));
    keeper.feed(b"\x1b[?1049h\x1b[2J");
    assert_eq!(keeper.input_state(), InputState::Unknown, "전체 화면");
    keeper.stop();
    keeper.wait_stopped();
    assert_eq!(keeper.input_state(), InputState::Unknown, "멈춘 뒤");
}

#[test]
fn 화면이_바뀌지_않으면_다시_쓰지_않는다() {
    let dir = tmp();
    let mut setup = setup_in(dir.path());
    let writes = Arc::new(AtomicUsize::new(0));
    let count = writes.clone();
    setup.before_write = Some(Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    }));
    let (keeper, _probe) = start(&setup, false, true);
    keeper.feed(&screen(&[&format!("❯ {DRAFT}")]));
    wait_until("첫 쓰기", || writes.load(Ordering::SeqCst) == 1);
    // 화면이 더 오지 않으면 저장 간격이 몇 번 지나도 쓰지 않는다(Node도 바뀐 화면이 왔을 때만 저장한다)
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 자원_소진_큰_출력과_수많은_크기_바꾸기에도_멈추지_않고_패닉하지_않는다() {
    let dir = tmp();
    let setup = setup_in(dir.path());
    let (keeper, _probe) = start(&setup, false, true);
    let start = Instant::now();
    // 큰 SU/SD/IL/DL·REP과 긴 글, 많은 크기 바꾸기
    for round in 0..200u32 {
        keeper.feed(format!("\x1b[2;5r\x1b[65535S\x1b[65535T\x1b[65535L\x1b[65535M\x1b[3;1H\x1b[65535b{}", "가".repeat(400)).as_bytes());
        keeper.resize(TerminalSize { cols: 2 + (round % 300) as u16, rows: 1 + (round % 60) as u16 });
        let _ = keeper.input_state();
    }
    keeper.feed(&vec![b'a'; 4 * 1024 * 1024]);
    keeper.feed(&vec![0xff; 1024 * 1024]);
    keeper.stop();
    keeper.wait_stopped();
    assert!(start.elapsed() < Duration::from_secs(20), "너무 오래 걸렸다: {:?}", start.elapsed());
    let _: PathBuf = setup.file.clone();
}
