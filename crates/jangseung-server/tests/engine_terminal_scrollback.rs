//! 터미널 화면 꼬리(ADR-368, #1940)의 벡터 시험. 기대값은 진짜 `@xterm/headless`·`prepareScrollback`·`loadScrollbackReplay`가 만든다
//! (`vectors/gen-terminal-scrollback-vectors.ts`).
use base64::Engine as _;
use jangseung_server::engine::terminal_screen::Screen;
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!("vectors/terminal-scrollback-vectors.json")).unwrap()
}

fn b64(text: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(text).unwrap()
}

fn run_screen(case: &Value) -> String {
    let (cols, rows) = (case["cols"].as_u64().unwrap() as usize, case["rows"].as_u64().unwrap() as usize);
    let chunk = case.get("chunk").and_then(Value::as_u64).map(|n| n as usize);
    let mut screen = Screen::new(cols, rows);
    for step in case["steps"].as_array().unwrap() {
        if let Some(size) = step.get("r") {
            screen.resize(size[0].as_u64().unwrap() as usize, size[1].as_u64().unwrap() as usize);
            continue;
        }
        let bytes = b64(step["w"].as_str().unwrap());
        match chunk {
            None => screen.write(&bytes),
            Some(n) => bytes.chunks(n).for_each(|part| screen.write(part)),
        }
    }
    screen.screen_text()
}

/// xterm과 일부러 다른 사례(다름). 크기를 줄여 줄 수가 줄어든 뒤, xterm의 `CircularList.get(길이)`가 버려진 옛 줄(이어진 줄)을 돌려주어
/// 공개 API의 `getLine(길이)?.isWrapped`가 참이 되고, 마지막 줄의 오른쪽 공백이 잘리지 않고 남는다. 이 쪽은 줄 수를 정확히 지켜 마지막 줄을 잘라 낸다.
/// 화면 꼬리를 저장하기 전 `cleanDraftText`가 줄 끝 공백을 다듬지 않으므로 차이는 마지막 줄의 끝 공백뿐이다(이 시험이 그 모양을 고정한다)
// "큰 REP": 스크롤백이 가득 차 xterm의 `CircularList.get(길이)`가 버려진 옛 줄(이어진 줄 표시가 선)을 돌려줘 마지막 줄 끝 공백을 남기는 같은 갈래(크기를 줄이지 않아도 버퍼가 가득 차면 생긴다)
const DIFFERENT: &[&str] = &["무작위 81", "무작위 165", "무작위 171", "무작위 254", "큰 REP"];

/// 이 쪽이 보호 속성(DECSCA)을 세지 않아 선택 지우기가 보호된 칸까지 지우는 사례(이름, 이쪽의 글). xterm은 보호된 칸을 남긴다(`"    bbbb"`).
/// 에이전트 CLI가 쓰는 시퀀스가 아니라 옮기지 않았다(모듈 문서의 "xterm과 다른 점")
const DIFFERENT_EXACT: &[(&str, &str)] = &[("보호 속성 DECSCA 뒤 선택 지우기", "")];

fn is_different(name: &str) -> bool {
    let base = name.strip_suffix("·조각").unwrap_or(name);
    DIFFERENT.contains(&base)
}

fn exact_difference(name: &str) -> Option<&'static str> {
    let base = name.strip_suffix("·조각").unwrap_or(name);
    DIFFERENT_EXACT.iter().find(|(known, _)| *known == base).map(|(_, text)| *text)
}

#[test]
fn 화면_벡터는_xterm과_같은_글을_낸다() {
    let v = vectors();
    let cases = v["screen"].as_array().unwrap();
    assert!(cases.len() > 800, "사례가 줄었다: {}", cases.len());
    let mut failures = Vec::new();
    let mut different = 0usize;
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let expected = case["expected"].as_str().unwrap();
        let got = run_screen(case);
        if let Some(pinned) = exact_difference(name) {
            different += 1;
            if got == expected || got != pinned {
                failures.push(format!("--- {name} (고정한 다름과 다르다)\n xterm: {expected:?}\n rust : {got:?}\n 고정 : {pinned:?}"));
            }
        } else if is_different(name) {
            different += 1;
            if got == expected || got != expected.trim_end_matches(' ') {
                failures.push(format!("--- {name} (다름 모양이 아니다)\n xterm: {expected:?}\n rust : {got:?}"));
            }
        } else if got != expected {
            failures.push(format!("--- {name}\n xterm: {expected:?}\n rust : {got:?}"));
        }
    }
    assert_eq!(different, (DIFFERENT.len() + DIFFERENT_EXACT.len()) * 2, "다름 사례 수");
    assert!(failures.is_empty(), "{}개 다름\n{}", failures.len(), failures.join("\n"));
}

// ═════════════════════════ prepare·replay 벡터 ═════════════════════════

use jangseung_server::engine::terminal_scrollback::{
    load_scrollback_replay, prepare_scrollback, read_scrollback_file, remove_scrollback_file, scrollback_file, settle_stops, write_scrollback_file, ScrollbackKeeper,
    ScrollbackSetup, ScrollbackTap, SCROLLBACK_MARK, SCROLLBACK_MAX_BYTES,
};
use jangseung_server::engine::terminal_core::{OutputTap, TerminalSize};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[test]
fn 상수는_node와_같다() {
    let v = vectors();
    assert_eq!(v["maxBytes"].as_u64().unwrap() as usize, SCROLLBACK_MAX_BYTES);
    assert_eq!(v["mark"].as_str().unwrap(), SCROLLBACK_MARK);
}

#[test]
fn prepare_벡터는_node의_prepare_scrollback과_같은_글을_낸다() {
    let v = vectors();
    let cases = v["prepare"].as_array().unwrap();
    assert!(cases.len() >= 20);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let max = case.get("maxBytes").and_then(Value::as_u64).map_or(SCROLLBACK_MAX_BYTES, |n| n as usize);
        let expected = case["expected"].as_str().map(str::to_owned);
        assert_eq!(prepare_scrollback(case["text"].as_str().unwrap(), max), expected, "{name}");
    }
}

fn temp() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("sb").tempdir_in("/tmp").unwrap()
}

/// `.git`까지 있는 세션 상태 폴더 모양
fn state_dir(temp: &tempfile::TempDir) -> PathBuf {
    let dir = temp.path().join("state");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    dir
}

#[test]
fn replay_벡터는_node의_load_scrollback_replay와_같다() {
    let v = vectors();
    let cases = v["replay"].as_array().unwrap();
    assert!(cases.len() >= 9);
    let root = temp();
    for (index, case) in cases.iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let mut content = case["content"].as_str().unwrap().to_owned();
        if let Some(repeat) = case.get("repeat") {
            content.push_str(&repeat["unit"].as_str().unwrap().repeat(repeat["times"].as_u64().unwrap() as usize));
        }
        assert_eq!(content.len() as u64, case["size"].as_u64().unwrap(), "{name}: 만든 파일의 크기");
        // 실제 꼴(세션 폴더/.git/b-studio/terminal-scrollback/screen.txt). 읽기는 `.git`부터 링크를 따라가지 않으므로 다른 꼴의 경로는 읽지 않는다
        let dir = root.path().join(format!("r{index}"));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let file = scrollback_file(&dir);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &content).unwrap();
        let got = load_scrollback_replay(&file);
        match case["expected"].as_object() {
            None => assert_eq!(got, None, "{name}"),
            Some(expected) => {
                let got = got.unwrap_or_else(|| panic!("{name}: 재생이 없다"));
                assert_eq!(got.replay, b64(expected["replay"].as_str().unwrap()), "{name}: 재생 바이트");
                assert_eq!(got.seed, expected["seed"].as_str().unwrap(), "{name}: 씨앗");
            }
        }
    }
}

// ═════════════════════════ 파일 ═════════════════════════

fn mode_of(path: &Path) -> u32 {
    std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn 쓰기는_폴더_0700_파일_0600으로_남기고_임시_파일을_남기지_않는다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    write_scrollback_file(&file, "첫 글\n").unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "첫 글\n");
    assert_eq!((mode_of(&file), mode_of(file.parent().unwrap())), (0o600, 0o700));
    // 다시 쓰면 바꿔 쓴다
    write_scrollback_file(&file, "둘째 글\n").unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "둘째 글\n");
    let names: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["screen.txt".to_owned()]);
}

#[test]
fn 쓰기는_git이_없으면_아무_폴더도_만들지_않고_실패한다() {
    let root = temp();
    let state = root.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let file = scrollback_file(&state);
    assert!(write_scrollback_file(&file, "글\n").is_err());
    assert!(!state.join(".git").exists(), "지운 세션 폴더를 되살리지 않는다");
    // .git이 링크여도 쓰지 않는다
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, state.join(".git")).unwrap();
    assert!(write_scrollback_file(&file, "글\n").is_err());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "링크 너머에 아무것도 만들지 않는다");
}

#[test]
fn 쓰기는_저장_자리가_링크나_폴더면_거절하고_링크_너머를_건드리지_않는다() {
    let root = temp();
    let state = state_dir(&root);
    let file = scrollback_file(&state);
    let outside = root.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("screen.txt"), "밖\n").unwrap();
    // 파일이 링크
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(outside.join("screen.txt"), &file).unwrap();
    // 일반 파일이 아닌 자리(링크)를 덮어쓰지 않는다: 링크 자리는 일반 파일이 아니다
    assert!(write_scrollback_file(&file, "글\n").is_err());
    assert_eq!(std::fs::read_to_string(outside.join("screen.txt")).unwrap(), "밖\n");
    std::fs::remove_file(&file).unwrap();
    // 폴더가 링크
    std::fs::remove_dir(file.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, file.parent().unwrap()).unwrap();
    assert!(write_scrollback_file(&file, "글\n").is_err());
    assert_eq!(std::fs::read_to_string(outside.join("screen.txt")).unwrap(), "밖\n");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1, "링크 너머에 임시 파일을 만들지 않는다");
    // 위 폴더가 링크
    std::fs::remove_file(file.parent().unwrap()).unwrap();
    let up = file.parent().unwrap().parent().unwrap().to_owned();
    std::fs::remove_dir_all(&up).unwrap();
    std::os::unix::fs::symlink(&outside, &up).unwrap();
    assert!(write_scrollback_file(&file, "글\n").is_err());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
    // 파일 자리가 폴더
    std::fs::remove_file(&up).unwrap();
    std::fs::create_dir_all(&file).unwrap();
    assert!(write_scrollback_file(&file, "글\n").is_err());
}

#[test]
fn 읽기는_링크_폴더_상한_초과_파이프를_모두_없는_것으로_본다() {
    let root = temp();
    let state = state_dir(&root);
    let file = scrollback_file(&state);
    // 없음
    assert_eq!(read_scrollback_file(&file), None);
    write_scrollback_file(&file, "정상\n").unwrap();
    assert_eq!(read_scrollback_file(&file).as_deref(), Some("정상\n"));
    // 상한: 딱 맞으면 읽고 1 넘으면 읽지 않는다
    std::fs::write(&file, "x".repeat(SCROLLBACK_MAX_BYTES)).unwrap();
    assert_eq!(read_scrollback_file(&file).map(|text| text.len()), Some(SCROLLBACK_MAX_BYTES));
    std::fs::write(&file, "x".repeat(SCROLLBACK_MAX_BYTES + 1)).unwrap();
    assert_eq!(read_scrollback_file(&file), None);
    // 링크: 링크 너머에 정상 글이 있어도 읽지 않는다
    let outside = root.path().join("outside.txt");
    std::fs::write(&outside, "밖의 글\n").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&outside, &file).unwrap();
    assert_eq!(read_scrollback_file(&file), None);
    // 폴더 자리가 링크
    std::fs::remove_file(&file).unwrap();
    let real = root.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("screen.txt"), "다른 폴더의 글\n").unwrap();
    let dir = file.parent().unwrap().to_owned();
    std::fs::remove_dir(&dir).unwrap();
    std::os::unix::fs::symlink(&real, &dir).unwrap();
    assert_eq!(read_scrollback_file(&file), None);
    // 파이프: 열다가 멈추지 않고 없는 것으로 본다
    std::fs::remove_file(&dir).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let c_path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    assert_eq!(read_scrollback_file(&file), None);
}

#[test]
fn 읽은_글은_한_번_더_정리한다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    write_scrollback_file(&file, "a\u{200b}b\u{202e}c\u{7}d\n").unwrap();
    assert_eq!(read_scrollback_file(&file).as_deref(), Some("abcd\n"));
}

#[test]
fn 지우기는_일반_파일만_지우고_링크는_링크도_너머도_건드리지_않는다() {
    let root = temp();
    let state = state_dir(&root);
    let file = scrollback_file(&state);
    write_scrollback_file(&file, "글\n").unwrap();
    remove_scrollback_file(&file);
    assert!(!file.exists());
    // 없는 것을 지워도 괜찮다
    remove_scrollback_file(&file);
    // 링크
    let outside = root.path().join("outside.txt");
    std::fs::write(&outside, "밖\n").unwrap();
    std::os::unix::fs::symlink(&outside, &file).unwrap();
    remove_scrollback_file(&file);
    assert!(std::fs::symlink_metadata(&file).unwrap().file_type().is_symlink(), "링크는 그대로");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "밖\n");
    // 폴더 자리가 링크
    std::fs::remove_file(&file).unwrap();
    let real = root.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("screen.txt"), "다른 폴더\n").unwrap();
    let dir = file.parent().unwrap().to_owned();
    std::fs::remove_dir(&dir).unwrap();
    std::os::unix::fs::symlink(&real, &dir).unwrap();
    remove_scrollback_file(&file);
    assert!(real.join("screen.txt").exists(), "링크 너머의 파일은 지우지 않는다");
    // 파일 자리가 폴더
    std::fs::remove_file(&dir).unwrap();
    std::fs::create_dir_all(&file).unwrap();
    remove_scrollback_file(&file);
    assert!(file.is_dir(), "폴더는 지우지 않는다");
}

// ═════════════════════════ 지킴이 ═════════════════════════

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

fn setup(file: &Path, every: Duration, allowed: Arc<AtomicUsize>) -> ScrollbackSetup {
    let mut setup = ScrollbackSetup::new(file.to_owned(), Arc::new(move || allowed.load(Ordering::SeqCst) != 0));
    setup.save_every = every;
    setup
}

fn inode_of(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).unwrap().ino()
}

fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..400 {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

#[test]
fn 지킴이는_바뀌었으면_간격마다_쓰고_같은_글이면_다시_쓰지_않는다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    let keeper = ScrollbackKeeper::start(&setup(&file, Duration::from_millis(50), Arc::new(AtomicUsize::new(1))), SIZE, None).unwrap();
    keeper.feed("안녕\r\n".as_bytes());
    wait_for("첫 저장", || file.exists());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "안녕\n");
    let first = inode_of(&file);
    // 화면이 같은 채로 바뀌었다고 표시된다(커서만 움직인다): 다시 쓰지 않는다(rename은 inode를 바꾼다)
    keeper.feed(b"\x1b[2;1H");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(inode_of(&file), first, "같은 글은 다시 쓰지 않는다");
    // 글이 바뀌면 쓴다
    keeper.feed("둘\r\n".as_bytes());
    wait_for("둘째 저장", || std::fs::read_to_string(&file).is_ok_and(|text| text == "안녕\n둘\n"));
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 지킴이는_멈출_때_한_번_더_저장하고_settle이_그_끝을_기다린다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    let keeper = ScrollbackKeeper::start(&setup(&file, Duration::from_secs(3600), Arc::new(AtomicUsize::new(1))), SIZE, None).unwrap();
    keeper.feed("멈출 때 저장\r\n".as_bytes());
    std::thread::sleep(Duration::from_millis(100));
    assert!(!file.exists(), "간격이 오기 전에는 쓰지 않는다");
    keeper.stop();
    keeper.stop(); // 여러 번 불려도 안전하다
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(settle_stops());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "멈출 때 저장\n", "settle이 돌아온 뒤에는 마지막 저장이 끝나 있다");
    // 멈춘 뒤의 출력은 받지 않는다
    keeper.feed("늦은 출력\r\n".as_bytes());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "멈출 때 저장\n");
}

#[test]
fn 지킴이는_저장해도_되는지_확인하지_못하면_쓰지_않고_허락되면_쓴다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    let allowed = Arc::new(AtomicUsize::new(0));
    let keeper = ScrollbackKeeper::start(&setup(&file, Duration::from_millis(50), allowed.clone()), SIZE, None).unwrap();
    keeper.feed("비밀이 있을 수 있는 화면\r\n".as_bytes());
    std::thread::sleep(Duration::from_millis(400));
    assert!(!file.exists(), "확인하지 못했으면 쓰지 않는다");
    // 같은 글이 거절된 뒤에도 다음 저장에서 다시 묻는다: 허락되면 같은 화면이 쓰인다(바뀐 표시가 다시 서야 한다)
    allowed.store(1, Ordering::SeqCst);
    keeper.feed("다음 줄\r\n".as_bytes());
    wait_for("허락 뒤 저장", || file.exists());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "비밀이 있을 수 있는 화면\n다음 줄\n");
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 지킴이는_저장_확인이_패닉해도_쓰지_않고_계속_돈다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let mut setup = ScrollbackSetup::new(file.clone(), Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        panic!("확인이 패닉했다");
    }));
    setup.save_every = Duration::from_millis(50);
    let keeper = ScrollbackKeeper::start(&setup, SIZE, None).unwrap();
    keeper.feed("글\r\n".as_bytes());
    wait_for("확인을 부름", || calls.load(Ordering::SeqCst) > 0);
    keeper.feed("글 둘\r\n".as_bytes());
    wait_for("계속 돌아 다시 부름", || calls.load(Ordering::SeqCst) > 1);
    assert!(!file.exists());
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 지킴이는_가리지_못한_글을_쓰지_않는다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    let keeper = ScrollbackKeeper::start(&setup(&file, Duration::from_millis(50), Arc::new(AtomicUsize::new(1))), SIZE, None).unwrap();
    // 끝 표시만 남은 개인 키 조각: 가림이 글을 내지 못한다
    keeper.feed("-----END RSA PRIVATE KEY-----\r\n".as_bytes());
    std::thread::sleep(Duration::from_millis(400));
    assert!(!file.exists(), "가리지 못한 글은 쓰지 않는다");
    keeper.stop();
    keeper.wait_stopped();
}

#[test]
fn 지킴이는_씨앗을_먼저_먹이고_바뀐_것이_없으면_쓰지_않는다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    let seed = format!("지난 화면\n{SCROLLBACK_MARK}");
    let keeper = ScrollbackKeeper::start(&setup(&file, Duration::from_millis(50), Arc::new(AtomicUsize::new(1))), SIZE, Some(&seed)).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!file.exists(), "씨앗만으로는 바뀐 것이 아니다");
    keeper.feed("이번 화면\r\n".as_bytes());
    keeper.stop();
    keeper.wait_stopped();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("지난 화면\n{SCROLLBACK_MARK}\n이번 화면\n"));
}

#[test]
fn 지킴이는_크기_바꾸기를_해석에_반영한다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    let tap = ScrollbackTap::new(ScrollbackKeeper::start(&setup(&file, Duration::from_secs(3600), Arc::new(AtomicUsize::new(1))), SIZE, None).unwrap());
    // 열 위치 지정은 화면 너비에 잘린다: 너비 5이면 5번째 칸, 80이면 10번째 칸
    tap.resize(TerminalSize { cols: 5, rows: 24 });
    tap.feed(b"\x1b[10Gx");
    tap.resize(TerminalSize { cols: 80, rows: 24 });
    tap.feed(b"\r\n\x1b[10Gy");
    tap.stop();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(settle_stops());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "    x\n         y\n");
}

#[test]
fn 지킴이가_저장하는_글은_상한을_넘지_않는다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    let keeper = ScrollbackKeeper::start(&setup(&file, Duration::from_secs(3600), Arc::new(AtomicUsize::new(1))), SIZE, None).unwrap();
    let line = format!("{}\r\n", "가".repeat(60));
    for _ in 0..3000 {
        keeper.feed(line.as_bytes());
    }
    keeper.stop();
    keeper.wait_stopped();
    let written = std::fs::metadata(&file).unwrap().len() as usize;
    assert!(written <= SCROLLBACK_MAX_BYTES, "{written}");
    assert!(written > SCROLLBACK_MAX_BYTES - 200, "꼬리를 가득 남긴다: {written}");
    // 쓴 파일은 읽을 수 있다(상한 이하)
    assert!(read_scrollback_file(&file).is_some());
}

// ═════════════════════════ 코어: 닫고 바로 다시 열기 ═════════════════════════

use jangseung_server::engine::terminal_core::{BoxFut, OpenOptions, PtyHandle, SizeRequest, TerminalBackend, TerminalCore, TerminalMessage, TerminalTarget};
use std::sync::Mutex;

struct Pty;

impl PtyHandle for Pty {
    fn write(&self, _data: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
    fn resize(&self, _cols: u16, _rows: u16) -> std::io::Result<()> {
        Ok(())
    }
    fn close(&self) {}
}

/// 가짜 백엔드: 열 때마다 출력 함수를 쥐어 둔다
#[derive(Default)]
struct FakeBackend {
    on_data: Mutex<Option<Arc<dyn Fn(Vec<u8>) + Send + Sync>>>,
}

impl FakeBackend {
    fn output(&self, text: &str) {
        let on_data = self.on_data.lock().unwrap().clone().expect("열린 터미널");
        on_data(text.as_bytes().to_vec());
    }
}

impl TerminalBackend for FakeBackend {
    fn prepare<'a>(&'a self, _target: &'a TerminalTarget, _gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async { Ok("place".to_owned()) })
    }
    fn open<'a>(&'a self, _place: &'a str, options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        *self.on_data.lock().unwrap() = Some(options.on_data.clone());
        Box::pin(async { Ok(Arc::new(Pty) as Arc<dyn PtyHandle>) })
    }
    fn remove<'a>(&'a self, _sandbox_id: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn reachable<'a>(&'a self, _place: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async { true })
    }
    fn unreachable_message(&self) -> String {
        "닿지 않습니다".to_owned()
    }
}

fn core() -> TerminalCore {
    TerminalCore::new(Arc::new(|| 1), Arc::new(|| {}))
}

fn core_target(setup: ScrollbackSetup) -> Arc<TerminalTarget> {
    Arc::new(TerminalTarget { sandbox_id: "sb".to_owned(), root: "/work".to_owned(), scrollback: Some(setup), ..Default::default() })
}

fn data_of(messages: &mut Vec<TerminalMessage>) -> String {
    let mut bytes = Vec::new();
    for message in messages.drain(..) {
        if let TerminalMessage::Data(data) = message {
            bytes.extend_from_slice(&data);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn 닫고_바로_다시_열어도_닫는_중인_마지막_저장이_끝난_뒤에_읽어_재생_맨_앞에_둔다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    // 마지막 저장이 느리다(확인이 400ms 걸린다): 다시 열기가 저장 끝을 기다리지 않으면 지난 화면을 읽지 못한다
    let mut setup = ScrollbackSetup::new(file.clone(), Arc::new(|| {
        std::thread::sleep(Duration::from_millis(400));
        true
    }));
    setup.save_every = Duration::from_secs(3600);
    let target = core_target(setup);
    let (core, backend) = (core(), Arc::new(FakeBackend::default()));
    core.open("s1", target.clone(), SizeRequest::default(), backend.clone(), None).await.unwrap();
    backend.output("첫 화면\r\n");
    core.close("s1");
    // 기다리지 않고 바로 다시 연다
    core.open("s1", target.clone(), SizeRequest::default(), backend.clone(), None).await.unwrap();
    let (_sub, mut rx) = core.subscribe_channel("s1");
    let mut messages = Vec::new();
    while let Ok(message) = rx.try_recv() {
        messages.push(message);
    }
    let replayed = data_of(&mut messages);
    assert_eq!(replayed, format!("첫 화면\r\n{SCROLLBACK_MARK}\r\n"), "재생 맨 앞은 지난 화면과 구분 줄이다(새 출력은 아직 없다)");
    backend.output("둘째 화면\r\n");
    core.close("s1");
    settle_stops().await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("첫 화면\n{SCROLLBACK_MARK}\n둘째 화면\n"));
}

#[tokio::test]
async fn 열기_전에_구독한_화면에도_지난_화면을_보낸다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    write_scrollback_file(&file, "지난 화면\n").unwrap();
    let (core, backend) = (core(), Arc::new(FakeBackend::default()));
    let (_sub, mut rx) = core.subscribe_channel("s2");
    core.open("s2", core_target(ScrollbackSetup::new(file, Arc::new(|| true))), SizeRequest::default(), backend, None).await.unwrap();
    let mut messages = Vec::new();
    while let Ok(message) = rx.try_recv() {
        messages.push(message);
    }
    assert_eq!(data_of(&mut messages), format!("지난 화면\r\n{SCROLLBACK_MARK}\r\n"));
}

#[tokio::test]
async fn 세션이_멈출_때_터미널_정리는_마지막_저장이_끝난_뒤에_돌아온다() {
    let root = temp();
    let file = scrollback_file(&state_dir(&root));
    let mut setup = ScrollbackSetup::new(file.clone(), Arc::new(|| {
        std::thread::sleep(Duration::from_millis(300));
        true
    }));
    setup.save_every = Duration::from_secs(3600);
    let (core, backend) = (core(), Arc::new(FakeBackend::default()));
    core.open("s3", core_target(setup), SizeRequest::default(), backend.clone(), None).await.unwrap();
    backend.output("멈추기 전 화면\r\n");
    core.dispose_checked("s3", "sb", backend.clone()).await.unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "멈추기 전 화면\n", "정리가 돌아온 뒤에는 마지막 저장이 끝나 있다(그 뒤에 세션 폴더가 지워질 수 있다)");
}

#[test]
fn 갈고리_둘은_모두_출력을_받고_모두_멈춘다() {
    use jangseung_server::engine::terminal_scrollback::TapPair;
    #[derive(Default)]
    struct Count(AtomicUsize, AtomicUsize);
    impl OutputTap for Count {
        fn feed(&self, chunk: &[u8]) {
            self.0.fetch_add(chunk.len(), Ordering::SeqCst);
            if chunk == b"panic" {
                panic!("갈고리가 패닉했다");
            }
        }
        fn stop(&self) {
            self.1.fetch_add(1, Ordering::SeqCst);
        }
    }
    let (a, b) = (Arc::new(Count::default()), Arc::new(Count::default()));
    let pair = TapPair(a.clone(), b.clone());
    pair.feed(b"abc");
    pair.feed(b"panic"); // 첫째가 패닉해도 둘째는 받는다
    pair.stop();
    assert_eq!((a.0.load(Ordering::SeqCst), b.0.load(Ordering::SeqCst)), (8, 8));
    assert_eq!((a.1.load(Ordering::SeqCst), b.1.load(Ordering::SeqCst)), (1, 1));
}

/// 커밋 보안 검토: 에이전트 출력의 짧은 순서가 해석기의 일을 크게 부풀리지 못한다.
/// 한 칸의 결합 문자는 `MAX_CELL_CODEPOINTS`(바탕 포함)까지만 쌓이고(xterm과 다른 점), 영역 높이를 넘는 SU·SD·IL·DL은 영역 높이만큼만 돈다(결과는 같다, 벡터가 견줌)
#[test]
fn 짧은_순서가_해석기의_일을_부풀리지_못한다() {
    use jangseung_server::engine::terminal_screen::MAX_CELL_CODEPOINTS;
    let mut screen = Screen::new(20, 3);
    screen.write(format!("e{}x", "\u{301}".repeat(5_000)).as_bytes());
    let text = screen.screen_text();
    assert_eq!(text.chars().count(), MAX_CELL_CODEPOINTS + 1, "칸 하나에 상한까지만 쌓이고 다음 글자는 그대로다: {}", text.chars().count());
    assert!(text.ends_with('x'));

    // 결합 문자를 상한까지 쌓은 칸을 큰 REP로 되풀이하고, 큰 SU·SD·IL·DL을 여러 번 보내도 금방 끝난다
    let started = std::time::Instant::now();
    let mut screen = Screen::new(80, 24);
    screen.write(format!("e{}", "\u{301}".repeat(5_000)).as_bytes());
    screen.write(b"\x1b[65535b");
    let burst = "\x1b[2;23r\x1b[65535S\x1b[65535T\x1b[5;1H\x1b[65535L\x1b[65535M".repeat(2_000);
    screen.write(burst.as_bytes());
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "부풀린 일이 너무 오래 걸렸다: {:?}", started.elapsed());
}
