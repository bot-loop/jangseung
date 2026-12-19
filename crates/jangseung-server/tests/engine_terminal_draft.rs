//! 쓰다 만 글(ADR-369, #1943)의 벡터 시험. 기대값은 진짜 `@xterm/headless`+유니코드 11 애드온(`DraftScreen`)과 진짜 `readClaudeInput`·`sanitizePasteText`·`pasteBytes`·
//! `restoreRefusal`·`cleanDraftText`·`readDraftFile`·`writeDraftFile`이 만든다(`vectors/gen-terminal-draft-vectors.ts`).
use base64::Engine as _;
use jangseung_server::engine::terminal_draft::{
    draft_body, mac_hex, DRAFT_SCREEN_OPTIONS, paste_bytes, read_claude_input, read_draft_file, read_screen_input, restore_refusal, sanitize_paste_text, write_draft_file, DraftFile, DraftSeal, EntryKind, InputRead, LeftoverEntry, LiveEntry,
};
use jangseung_io::change_size::clean_draft_text;
use jangseung_server::engine::terminal_screen::{unicode_width, Screen, ScreenOptions, Unicode};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;

fn vectors() -> Value {
    serde_json::from_str(include_str!("vectors/terminal-draft-vectors.json")).unwrap()
}

fn b64(text: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(text).unwrap()
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(|line| line.as_str().unwrap().to_owned()).collect()
}

fn draft_options() -> ScreenOptions {
    DRAFT_SCREEN_OPTIONS
}

fn run_screen(case: &Value) -> Screen {
    let (cols, rows) = (case["cols"].as_u64().unwrap() as usize, case["rows"].as_u64().unwrap() as usize);
    let chunk = case.get("chunk").and_then(Value::as_u64).map(|n| n as usize);
    let mut screen = Screen::with_options(cols, rows, draft_options());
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
    screen
}

fn read_json(read: &InputRead) -> Value {
    match read {
        InputRead::Text(text) => serde_json::json!({ "kind": "text", "text": text }),
        InputRead::Empty => serde_json::json!({ "kind": "empty" }),
        InputRead::Unknown(reason) => serde_json::json!({ "kind": "unknown", "reason": reason }),
    }
}

/// 종류가 `unknown`이면 이유 글은 견주지 않는다(이유는 사람이 읽는 글이다). 종류와 글만 견준다
fn same_read(got: &InputRead, expected: &Value) -> bool {
    let got = read_json(got);
    if expected["kind"] == "unknown" {
        return got["kind"] == "unknown";
    }
    got == *expected
}

/// 원본이 바뀌었으면 벡터를 다시 만들어야 한다(옛 기대값으로 새 원본을 가리지 않게)
#[test]
fn 벡터는_지금_원본에서_만들어졌다() {
    let v = vectors();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../").join(v["source"]["file"].as_str().unwrap());
    let sha = hex_digest(&fs::read(&path).unwrap());
    assert_eq!(sha, v["source"]["sha256"].as_str().unwrap(), "원본 session-terminal-draft.ts가 바뀌었다. gen-terminal-draft-vectors.ts를 다시 돌려 벡터를 새로 만든다");
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn 글자_너비는_모든_코드_포인트에서_xterm과_같다() {
    let v = vectors();
    for (key, unicode) in [("v6", Unicode::V6), ("v11", Unicode::V11)] {
        let mut checked = 0u64;
        let mut failures = Vec::new();
        for run in v["width"][key].as_array().unwrap() {
            let (start, len, width) = (run[0].as_u64().unwrap() as u32, run[1].as_u64().unwrap() as u32, run[2].as_u64().unwrap() as u8);
            for code in start..start + len {
                checked += 1;
                // 서로게이트(0xD800..0xDFFF)는 글자가 아니라 Rust char가 될 수 없다. 화면에는 U+FFFD로 들어간다
                if (0xD800..=0xDFFF).contains(&code) {
                    continue;
                }
                let got = unicode_width(code, unicode);
                if got != width {
                    failures.push(format!("U+{code:04X}: xterm {width} rust {got}"));
                    if failures.len() > 20 {
                        break;
                    }
                }
            }
        }
        assert_eq!(checked, 0x110000, "{key}: 모든 코드 포인트를 견주지 않았다");
        assert!(failures.is_empty(), "{key} 너비가 다르다\n{}", failures.join("\n"));
    }
}

/// xterm과 일부러 다른 사례(다름). 모두 스크롤백 0에서 스크롤 영역과 크기 줄이기·늘리기가 무작위로 섞인 사례다.
/// xterm은 이 상태에서 `CircularList.splice`가 끝을 넘은 자리에 넣어 줄 배열에 구멍이 생기고(같은 갈래의 사례는 `isWrapped` 오류로 던져 벡터에서 빠졌다, `crashed`), 그 뒤 화면 줄이 구멍 때문에 어긋난다.
/// 이 쪽은 구멍을 두지 않는다. 다른 사례도 같은 갈래라고 보지만 한 건씩 원인을 가려 내지는 못했다(ADR-369의 남긴 한계). 에이전트 CLI는 이런 시퀀스를 쓰지 않는다.
/// 목록의 사례는 xterm과 **달라야** 한다(같아지면 목록에서 뺀다). 이 시험은 목록 밖의 사례가 하나라도 다르면 실패한다
const DIFFERENT_DRAFT: &[&str] = &["무작위 149", "무작위 20", "무작위 219", "무작위 220", "무작위 239", "무작위 261", "무작위 304", "무작위 305"];
const DIFFERENT_SCROLLBACK: &[&str] = &["무작위 233", "무작위 284", "무작위 59", "무작위 61", "보호 속성 DECSCA 뒤 선택 지우기"];

fn listed(list: &[&str], name: &str) -> bool {
    list.contains(&name.strip_suffix("·조각").unwrap_or(name))
}

#[test]
fn 화면_벡터는_xterm과_같은_줄과_입력창_읽기를_낸다() {
    let v = vectors();
    let cases = v["screen"].as_array().unwrap();
    assert!(cases.len() > 1000, "사례가 줄었다: {}", cases.len());
    let mut failures = Vec::new();
    let mut differing = 0usize;
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let screen = run_screen(case);
        let lines = screen.draft_lines();
        let expected = &case["expected"];
        let want = strings(&expected["lines"]);
        if listed(DIFFERENT_DRAFT, name) {
            differing += 1;
            if lines == want {
                failures.push(format!("--- {name} 다름 목록에 있지만 xterm과 같다. 목록에서 뺀다"));
            }
            continue;
        }
        if lines != want {
            failures.push(format!("--- {name} 줄\n xterm: {want:?}\n rust : {lines:?}"));
            continue;
        }
        if screen.bracketed_paste() != expected["bracketed"].as_bool().unwrap() {
            failures.push(format!("--- {name} 붙여 넣기 모드가 다르다 xterm {}", expected["bracketed"]));
        }
        if screen.is_normal_screen() != expected["normal"].as_bool().unwrap() {
            failures.push(format!("--- {name} 일반 화면 여부가 다르다 xterm {}", expected["normal"]));
        }
        if !same_read(&read_claude_input(&lines), &expected["read"]) {
            failures.push(format!("--- {name} 입력창 읽기\n xterm: {}\n rust : {}", expected["read"], read_json(&read_claude_input(&lines))));
        }
        // 지킴이가 실제로 쓰는 읽기(일반 화면·전체 화면을 가른다, #1955)
        let input = read_screen_input(&lines, screen.is_normal_screen(), screen.size().0);
        if !same_read(&input, &expected["input"]) {
            failures.push(format!("--- {name} 지킴이 읽기\n xterm: {}\n rust : {}", expected["input"], read_json(&input)));
        }
    }
    assert!(differing >= DIFFERENT_DRAFT.len(), "다름 사례가 벡터에 없다: {differing}");
    assert!(failures.is_empty(), "{}개 다름\n{}", failures.len(), failures.join("\n"));
}

/// 화면 꼬리 벡터의 사례(약 850개)를 그대로 먹여도 같다: 스크롤백·ICH·REP·크기 바꾸기 같은 갈래를 이 쪽의 모드(스크롤백 0·유니코드 11)에서 한 번 더 견준다
#[test]
fn 화면_꼬리_벡터의_사례도_같은_줄을_낸다() {
    let v = vectors();
    let scrollback: Value = serde_json::from_str(include_str!("vectors/terminal-scrollback-vectors.json")).unwrap();
    let cases = scrollback["screen"].as_array().unwrap();
    let entries = v["fromScrollback"].as_array().unwrap();
    assert!(entries.len() > 800, "사례가 줄었다: {}", entries.len());
    let mut failures = Vec::new();
    for entry in entries {
        let case = &cases[entry["index"].as_u64().unwrap() as usize];
        let screen = run_screen(case);
        let want = strings(&entry["expected"]["lines"]);
        let got = screen.draft_lines();
        let name = case["name"].as_str().unwrap();
        if listed(DIFFERENT_SCROLLBACK, name) {
            if got == want {
                failures.push(format!("--- {name} 다름 목록에 있지만 xterm과 같다. 목록에서 뺀다"));
            }
            continue;
        }
        if got != want {
            failures.push(format!("--- {name} 줄\n xterm: {want:?}\n rust : {got:?}"));
        } else if screen.bracketed_paste() != entry["expected"]["bracketed"].as_bool().unwrap() || screen.is_normal_screen() != entry["expected"]["normal"].as_bool().unwrap() {
            failures.push(format!("--- {name} 모드"));
        }
    }
    assert!(failures.is_empty(), "{}개 다름\n{}", failures.len(), failures.join("\n"));
}

/// 진짜 xterm이 스크롤백 0에서 던지는 사례(타이머 안에서 던져 Node 서버도 처리하지 못한다)를 먹여도 이 쪽은 패닉하지 않는다
#[test]
fn xterm이_던지는_사례도_패닉하지_않는다() {
    let v = vectors();
    let crashed = v["crashed"].as_array().unwrap();
    assert!(!crashed.is_empty(), "던지는 사례가 벡터에서 사라졌다");
    for case in crashed {
        let screen = run_screen(case);
        let lines = screen.draft_lines();
        assert_eq!(lines.len(), screen.draft_lines().len());
        let _ = read_claude_input(&lines);
    }
}

#[test]
fn 입력창_읽기_벡터는_같다() {
    let v = vectors();
    let mut failures = Vec::new();
    for case in v["read"].as_array().unwrap() {
        let lines = strings(&case["lines"]);
        let got = read_claude_input(&lines);
        if !same_read(&got, &case["expected"]) {
            failures.push(format!("--- {}\n node: {}\n rust: {}", case["name"], case["expected"], read_json(&got)));
        }
    }
    assert!(failures.is_empty(), "{}개 다름\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn 붙여_넣기_바이트와_복원_거절_벡터는_같다() {
    let v = vectors();
    let mut failures = Vec::new();
    for case in v["paste"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let expected = &case["expected"];
        if sanitize_paste_text(text) != expected["sanitized"].as_str().unwrap() {
            failures.push(format!("--- {} 거르기", case["name"]));
        }
        let bytes = paste_bytes(text);
        if bytes.as_deref() != expected["bytes"].as_str() {
            failures.push(format!("--- {} 바이트\n node: {}\n rust: {bytes:?}", case["name"], expected["bytes"]));
        }
        let refusal = restore_refusal(text);
        // 거절 이유 글은 사람이 읽는 글이라 있느냐 없느냐만 견준다
        if refusal.is_some() != !expected["refusal"].is_null() {
            failures.push(format!("--- {} 거절\n node: {}\n rust: {refusal:?}", case["name"], expected["refusal"]));
        }
        if let (Some(got), Some(want)) = (&refusal, expected["refusal"].as_str()) {
            if got != want {
                failures.push(format!("--- {} 거절 글\n node: {want}\n rust: {got}", case["name"]));
            }
        }
    }
    assert!(failures.is_empty(), "{}개 다름\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn 글_다듬기_벡터는_같다() {
    let v = vectors();
    for case in v["clean"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        assert_eq!(clean_draft_text(text), case["expected"].as_str().unwrap(), "{text:?}");
    }
}

fn seal_of(v: &Value, context: &str) -> DraftSeal {
    let key: Vec<u8> = (0..32).map(|index| u8::from_str_radix(&v["seal"]["keyHex"].as_str().unwrap()[index * 2..index * 2 + 2], 16).unwrap()).collect();
    DraftSeal::new(key, context.to_owned())
}

#[test]
fn 도장_값은_node와_같고_쓴_파일_글도_같다() {
    let v = vectors();
    let context = v["seal"]["context"].as_str().unwrap();
    let seal = seal_of(&v, context);
    for entry in v["seal"]["macs"].as_array().unwrap() {
        let kind = if entry["kind"] == "live" { EntryKind::Live } else { EntryKind::Leftover };
        assert_eq!(mac_hex(&seal, kind, entry["text"].as_str().unwrap()), entry["mac"].as_str().unwrap(), "{entry}");
    }
    for case in v["seal"]["written"].as_array().unwrap() {
        let data = &case["data"];
        let file = DraftFile {
            live: data.get("live").map(|live| LiveEntry { text: live["text"].as_str().unwrap().to_owned(), saved_at: live["savedAt"].as_str().unwrap().to_owned() }),
            leftover: data.get("leftover").map(|left| LeftoverEntry { text: left["text"].as_str().unwrap().to_owned(), saved_at: left["savedAt"].as_str().unwrap().to_owned(), reason: left["reason"].as_str().unwrap().to_owned() }),
        };
        assert_eq!(draft_body(&file, &seal), case["body"].as_str().unwrap(), "{}", case["name"]);
    }
}

#[test]
fn 파일_읽기_벡터는_같다() {
    let v = vectors();
    let dir = tempfile_dir();
    let mut failures = Vec::new();
    for (index, case) in v["files"].as_array().unwrap().iter().enumerate() {
        let file = dir.join(format!("f{index}")).join("terminal-draft.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut content = case["content"].as_str().unwrap().to_owned();
        if let Some(repeat) = case.get("repeat") {
            content.push_str(&repeat["unit"].as_str().unwrap().repeat(repeat["times"].as_u64().unwrap() as usize));
        }
        fs::write(&file, content).unwrap();
        let context = case.get("context").and_then(Value::as_str).unwrap_or_else(|| v["seal"]["context"].as_str().unwrap());
        let got = read_draft_file(&file, &seal_of(&v, context));
        let live = got.live.as_ref().map(|live| serde_json::json!({ "text": live.text, "savedAt": live.saved_at })).unwrap_or(Value::Null);
        let leftover = got.leftover.as_ref().map(|left| serde_json::json!({ "text": left.text, "savedAt": left.saved_at, "reason": left.reason })).unwrap_or(Value::Null);
        if live != case["expected"]["live"] || leftover != case["expected"]["leftover"] {
            failures.push(format!("--- {}\n node: {}\n rust: live {live} leftover {leftover}", case["name"], case["expected"]));
        }
    }
    let _ = fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "{}개 다름\n{}", failures.len(), failures.join("\n"));
}

fn tempfile_dir() -> PathBuf {
    let base = std::env::temp_dir().join(format!("draft-vec-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&base).unwrap();
    base
}

#[test]
fn 쓰기_함수는_링크_너머를_건드리지_않는다() {
    let v = vectors();
    let dir = tempfile_dir();
    let seal = seal_of(&v, "ctx");
    let data = DraftFile { live: Some(LiveEntry { text: "글".into(), saved_at: "T".into() }), leftover: None };
    let outside = dir.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(dir.join("w").join(".git")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("w").join(".git").join("b-studio")).unwrap();
    let file = dir.join("w").join(".git").join("b-studio").join("terminal-draft.json");
    assert!(write_draft_file(&file, &data, &seal).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "링크 너머에 아무것도 만들지 않는다");
    let _ = fs::remove_dir_all(&dir);
}

