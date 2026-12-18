//! 터미널 CLI 입력창에 쓰다 만 글의 저장과 되살림(T7c, ADR-369, #1943. Node `session-terminal-draft.ts`, ADR-237).
//!
//! 구조는 Node와 같다. 터미널 출력을 입력창 읽기용 화면(`terminal_screen::Screen`, 스크롤백 0·유니코드 11)에 먹여 화면을 유지하고, 입력창 모양을 읽어(`read_claude_input`)
//! 몇 초마다 세션 상태 폴더에 도장(HMAC)을 찍어 저장한다. 다시 열어 CLI가 떴다는 신호가 오면 새 화면의 입력창이 **비어 있다고 읽히고** 붙여 넣기를 받는 상태일 때만 괄호 붙여 넣기로
//! 넣는다. **Enter는 보내지 않는다.** 하나라도 확신이 없으면(모르는 모양·상한 초과·이미 글이 있음·신호 없음·이어 붙인 대화 없음) 넣지 않고 "쓰다 만 글"로 남겨 desk가 보여 준다.
//! 키 입력을 기록해 재생하지 않는다(커서 이동·지우기·비밀번호까지 담는다). 화면에 보이는 입력창의 글만 읽는다.
//!
//! # 막는 쪽과 여는 쪽(AGENTS.md "막는 검사를 고칠 때")
//! - **입력창에 쓰는 것은 여는 쪽**이다(`DraftKeeper`의 되살림): 모든 조건이 확인될 때만 쓰고, 하나라도 모르면 쓰지 않고 "쓰다 만 글"로 남긴다(`restore`).
//!   조건: 이어 붙인 대화·CLI가 떴다는 신호·상한·제어 문자 없음·한 줄·일반 화면의 입력창이 비어 있다고 읽힘·붙여 넣기 모드. 붙여 넣는 바이트는 `ESC[200~ 글 ESC[201~`뿐이다(`paste_bytes`).
//! - **저장 파일의 읽기는 막는 쪽(믿지 않는 쪽)**이다(`read_draft_file`): 파일은 작업 복사본 안이라 에이전트가 쓸 수 있다. 링크·일반 파일이 아님·상한 초과·모양 틀림·도장 틀림·제어 문자는 모두 "없음"으로 읽는다.
//!   크기는 읽기 전에(열기 전 `lstat`, 연 핸들의 `fstat`) 본다. 열기는 `O_NOFOLLOW|O_NONBLOCK`이다.
//! - **저장 파일의 쓰기·지우기도 막는 쪽**이다(`write_draft_file`): 자리(폴더 둘)가 링크이거나 폴더가 아니면, 파일이 일반 파일이 아니면 쓰지 않는다(링크 너머에 쓰지 않는다).
//!   자리를 **만들기 전에** 먼저 본다(Node는 폴더를 만든 뒤에 본다). `.git`이 없으면(세션 폴더가 지워졌다) 폴더를 만들지 않는다. 임시 파일은 `create_new`(0600) 뒤 `rename`한다. 경로로 `chmod`하지 않는다.
//! - **시크릿을 쥔 세션은 쓰지 않는다**(`DraftSetup::can_save`): 이 엔진은 세션의 시크릿 값을 쥐지 않아 입력창 글에서 그 값을 가릴 수 없다. 저장할 때마다 부르고, 확인하지 못했으면 쓰지 않는다
//!   (비어서 파일을 지우는 것은 막지 않는다). Node는 입력창 글을 가리지 않고 쓴다(`cleanDraftText`만) — 일부러 다른 점.
//! - 같은 "꼴 맞추기"를 두 쪽에 함께 쓰지 않는다: 입력창 읽기는 모르면 `Unknown`(되살림은 하지 않고 재촉도 보내지 않는다), 파일 읽기는 모르면 "없음"이다.
//!
//! # 끊기면 무엇이 남나
//! - **Future가 버려지면**: 지킴이는 따로 띄운 스레드라 열기 Future와 무관하다. 설치가 실패해 지킴이가 버려지면 `Drop`이 멈춘다(마지막 저장 한 번을 하고 끝난다).
//! - **패닉하면**: 일(저장·되살림·치우기·신호 기다림) 하나 단위로 잡아 로그만 남기고 다음 일로 간다. 스레드가 어떻게 끝나든 `DoneGuard`가 끝났음을 알려 `settle_stops`가 영원히 기다리지 않는다.
//! - **종료 신호가 오면**: 코어가 갈고리를 멈추며 마지막 저장을 하지만 프로세스가 곧바로 끝나면 못 돌 수 있다. 마지막 몇 초(저장 간격 안)의 입력은 남지 않는다(파일은 반쯤 쓰이지 않는다).

use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit, Mac};
use jangseung_guard::js;
use jangseung_io::change_size::clean_draft_text;
use sha2::Sha256;

use super::terminal_core::{OutputTap, TerminalSize};
use super::terminal_scrollback::{lock, place_is_plain, random_suffix, Done, DoneGuard, SaveGate, INFLIGHT};
use super::terminal_screen::{Screen, ScreenOptions, Unicode};
use crate::auth::{local_token_path, Env};

/// 읽어 저장하는 글의 상한(글자). 넘으면 읽은 것으로 치지 않는다(모름)
pub const MAX_DRAFT_CHARS: usize = 20_000;
/// 입력창에 되살리는 글의 상한(글자). 넘으면 입력창에 넣지 않고 보여 주기만 한다
pub const MAX_RESTORE_CHARS: usize = 2_000;
/// 저장 파일을 읽을 때 받는 크기 상한(바이트). 읽기 전에 본다
pub const MAX_FILE_BYTES: u64 = 128 * 1024;
/// 입력창 아래로 이만큼 줄까지만 상태 줄로 본다(그보다 많으면 입력창이 아닌 화면이다)
pub const MAX_BELOW_RULE: usize = 8;
/// 입력창 안의 최대 줄 수
pub const MAX_BOX_LINES: usize = 40;

/// 저장 파일의 자리(세션 상태 폴더 아래)
pub fn draft_file(state_dir: &Path) -> PathBuf {
    state_dir.join(".git").join("b-studio").join("terminal-draft.json")
}

// ───────────────────────── 입력창 읽기 ─────────────────────────

/// 입력창 읽기 결과. 모르면 `Unknown`이고, 모르는 것은 저장도 복원도 하지 않는다
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputRead {
    Text(String),
    Empty,
    Unknown(String),
}

fn is_rule(line: &str) -> bool {
    let trimmed = js::trim(line);
    let mut count = 0usize;
    for c in trimmed.chars() {
        if c != '─' {
            return false;
        }
        count += 1;
    }
    count >= 10
}

/// `/^\d+[.)]\s/`
fn starts_with_choice_number(head: &str) -> bool {
    let rest = head.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() == head.len() {
        return false;
    }
    let mut chars = rest.chars();
    matches!(chars.next(), Some('.' | ')')) && chars.next().is_some_and(js::is_js_whitespace)
}

/// Claude Code의 입력창을 화면 줄에서 읽는다(Node `readClaudeInput`). 기록한 실제 화면(2026-11, claude-code)의 모양:
/// 가로줄(`─` 열 개 이상만 있는 줄) → `❯ 글`(여러 줄이면 이어지는 줄은 두 칸 들여쓴다) → 가로줄 → 상태 줄들.
/// 이 모양이 아니면 모른다. 번호 선택지(`❯ 1. Yes`)는 입력창이 아니라 묻는 창이라 모른다. `screen`은 화면의 줄이고 흐린 글(자리 표시 문구)은 비워서 준다(`Screen::draft_lines`).
/// 일은 줄 수(화면 높이)에 비례하고 입력창 안 줄 수는 `MAX_BOX_LINES`로 막힌다
pub fn read_claude_input(screen: &[String]) -> InputRead {
    // 화면 아래의 빈 줄은 뺀다(줄 수가 큰 화면에서 입력창 아래가 비어 있는 것은 이상한 것이 아니다)
    let mut end = screen.len();
    while end > 0 && js::trim(&screen[end - 1]).is_empty() {
        end -= 1;
    }
    let lines = &screen[..end];
    let rules: Vec<usize> = lines.iter().enumerate().filter(|(_, line)| is_rule(line)).map(|(index, _)| index).collect();
    // 마지막으로 보이는, 첫 줄이 ❯인 (위 가로줄, 아래 가로줄) 쌍
    for pair in (0..rules.len().saturating_sub(1)).rev() {
        let (top, bottom) = (rules[pair], rules[pair + 1]);
        let Some(first) = lines.get(top + 1) else { continue };
        if bottom - top < 2 || !(first == "❯" || first.starts_with("❯ ")) {
            continue;
        }
        if lines.len() - 1 - bottom > MAX_BELOW_RULE {
            return InputRead::Unknown("입력창 아래에 상태 줄이 아닌 것이 많다".to_owned());
        }
        if bottom - top - 1 > MAX_BOX_LINES {
            return InputRead::Unknown("입력창이 너무 길다".to_owned());
        }
        let body = &lines[top + 1..bottom];
        // `body[0].slice(1).replace(/^ /, '')`
        let after_mark = &body[0]['❯'.len_utf8()..];
        let head = after_mark.strip_prefix(' ').unwrap_or(after_mark);
        // 번호가 붙은 선택지는 입력창이 아니라 묻는 창이다
        if starts_with_choice_number(head) {
            return InputRead::Unknown("선택지를 고르는 창이다".to_owned());
        }
        let mut rest: Vec<&str> = Vec::new();
        for line in &body[1..] {
            if js::trim(line).is_empty() {
                rest.push("");
                continue;
            }
            let Some(inner) = line.strip_prefix("  ") else {
                return InputRead::Unknown("입력창 안의 줄 모양을 모른다".to_owned());
            };
            rest.push(inner);
        }
        let joined = std::iter::once(head).chain(rest).map(js::trim_end).collect::<Vec<_>>().join("\n");
        let text = js::trim_end(&joined);
        if text.is_empty() {
            return InputRead::Empty;
        }
        if text.chars().count() > MAX_DRAFT_CHARS {
            return InputRead::Unknown("글이 너무 길다".to_owned());
        }
        return InputRead::Text(text.to_owned());
    }
    InputRead::Unknown("입력창 모양을 찾지 못했다".to_owned())
}

/// 붙여 넣기 밖으로 새면 안 되는 문자: 제어 문자(ESC 포함), DEL, C1, 줄·문단 구분자
fn is_paste_unsafe(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}')
}

/// 붙여 넣을 글에서 ESC 등 제어 문자를 뺀다(탭은 공백으로 바꾼다). 끼워 넣은 `ESC[201~`는 ESC가 빠져 글자로만 남는다
pub fn sanitize_paste_text(text: &str) -> String {
    text.replace('\t', " ").chars().filter(|c| !is_paste_unsafe(*c)).collect()
}

/// 입력창에 되살리는 글을 보낼 바이트(괄호 붙여 넣기). `ESC[200~ 글 ESC[201~`만이다 — Enter(`\r`)도 줄바꿈도 없다.
/// 거를 것을 거르고 남은 글이 없으면 보낼 것이 없다(`None`)
pub fn paste_bytes(text: &str) -> Option<String> {
    let clean = sanitize_paste_text(text);
    if js::trim(&clean).is_empty() {
        return None;
    }
    Some(format!("\x1b[200~{clean}\x1b[201~"))
}

/// 입력창에 되살려도 되는 글인가. 아니면 까닭을 돌려준다. 여러 줄은 줄바꿈이 CLI의 자동 줄바꿈인지 사람이 친 것인지 알 수 없어 넣지 않는다
pub fn restore_refusal(text: &str) -> Option<String> {
    if text.contains('\n') {
        return Some("여러 줄이라 입력창에 넣지 않았습니다".to_owned());
    }
    if text.chars().count() > MAX_RESTORE_CHARS {
        return Some(format!("{MAX_RESTORE_CHARS}자가 넘어 입력창에 넣지 않았습니다"));
    }
    if sanitize_paste_text(text) != text {
        return Some("제어 문자가 있어 입력창에 넣지 않았습니다".to_owned());
    }
    None
}

// ───────────────────────── 파일과 도장 ─────────────────────────

/// 저장 파일의 도장 열쇠와 자리. 저장 파일은 작업 복사본 안(`.git/b-studio`)이라 에이전트가 쓸 수 있으므로 글을 믿는 근거를 파일 밖에 둔다:
/// studio만 아는 열쇠(작업 복사본 밖, 0600)로 `HMAC(열쇠, 파일 경로·종류·글)`을 파일에 함께 적고, 읽을 때 도장이 맞지 않으면 버린다
#[derive(Clone)]
pub struct DraftSeal {
    key: Vec<u8>,
    /// 이 파일이 속한 자리(파일 경로). 다른 세션의 파일을 옮겨 놓은 것을 가린다
    context: String,
}

impl DraftSeal {
    pub fn new(key: Vec<u8>, context: String) -> Self {
        DraftSeal { key, context }
    }
}

impl std::fmt::Debug for DraftSeal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 열쇠는 어디에도 찍지 않는다
        f.debug_struct("DraftSeal").field("context", &self.context).finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Live,
    Leftover,
}

impl EntryKind {
    fn as_str(self) -> &'static str {
        match self {
            EntryKind::Live => "live",
            EntryKind::Leftover => "leftover",
        }
    }
}

fn mac_of(seal: &DraftSeal, kind: EntryKind, text: &str) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&seal.key).expect("HMAC은 어떤 길이의 키도 받는다");
    mac.update(seal.context.as_bytes());
    mac.update(b"\0");
    mac.update(kind.as_str().as_bytes());
    mac.update(b"\0");
    mac.update(text.as_bytes());
    mac
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 도장 글(소문자 16진 64자). 시험이 Node와 같은지 본다
pub fn mac_hex(seal: &DraftSeal, kind: EntryKind, text: &str) -> String {
    hex_of(&mac_of(seal, kind, text).finalize().into_bytes())
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
        return None;
    }
    (0..32).map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()).collect()
}

/// 도장이 맞는가(시간 일정 비교). 모양이 틀리면 거짓이다
pub fn mac_matches(seal: &DraftSeal, kind: EntryKind, text: &str, mac: &serde_json::Value) -> bool {
    let Some(bytes) = mac.as_str().and_then(unhex) else { return false };
    mac_of(seal, kind, text).verify_slice(&bytes).is_ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveEntry {
    pub text: String,
    pub saved_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftoverEntry {
    pub text: String,
    pub saved_at: String,
    pub reason: String,
}

/// 저장 파일의 내용
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DraftFile {
    /// 마지막으로 읽은 입력창의 글. 입력창이 비면 없다
    pub live: Option<LiveEntry>,
    /// 입력창에 넣지 못해 desk에 보이는 글
    pub leftover: Option<LeftoverEntry>,
}

fn valid_entry(value: &serde_json::Value, kind: EntryKind, seal: &DraftSeal) -> Option<(String, String, Option<String>)> {
    let record = value.as_object()?;
    let text = record.get("text")?.as_str()?;
    let saved_at = record.get("savedAt")?.as_str()?;
    if text.is_empty() || text.chars().count() > MAX_DRAFT_CHARS {
        return None;
    }
    // 제어 문자·방향 문자가 든 글은 읽지 않는다(우리가 쓴 글에는 없다)
    if clean_draft_text(text) != text {
        return None;
    }
    if !mac_matches(seal, kind, text, record.get("mac")?) {
        return None;
    }
    match kind {
        EntryKind::Leftover => {
            let reason = record.get("reason")?.as_str()?;
            Some((text.to_owned(), saved_at.to_owned(), Some(reason.to_owned())))
        }
        EntryKind::Live => Some((text.to_owned(), saved_at.to_owned(), None)),
    }
}

/// 저장 자리(파일의 폴더와 그 위 폴더)가 링크가 아닌지, 파일이 일반 파일인지 본다. 아니면 거짓이다(모르는 것은 막는다)
fn place_and_file_plain(file: &Path) -> bool {
    if !place_is_plain(file) {
        return false;
    }
    match fs::symlink_metadata(file) {
        Ok(info) => info.is_file(),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// 저장 파일을 읽는다. 없거나, 링크거나, 크거나, 모양·도장이 틀리면 없는 것으로 본다(믿을 수 없는 것을 입력창에 넣지 않는다). 크기는 읽기 전에 본다. 패닉하지 않는다
pub fn read_draft_file(file: &Path, seal: &DraftSeal) -> DraftFile {
    read_draft_file_limited(file, seal, MAX_FILE_BYTES).unwrap_or_default()
}

fn read_draft_file_limited(file: &Path, seal: &DraftSeal, max: u64) -> Option<DraftFile> {
    if !place_and_file_plain(file) {
        return None;
    }
    let before = fs::symlink_metadata(file).ok()?;
    if !before.is_file() || before.len() > max {
        return None;
    }
    // O_NONBLOCK: lstat 뒤에 파일이 FIFO로 바뀌어도 열다가 멈추지 않는다. O_NOFOLLOW: 그 사이 링크로 바뀐 것은 열지 못한다
    let mut handle = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file).ok()?;
    let info = handle.metadata().ok()?;
    if !info.is_file() || info.len() > max {
        return None;
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    (&mut handle).take(info.len()).read_to_end(&mut bytes).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&bytes)).ok()?;
    let body = parsed.as_object()?;
    if body.get("version")?.as_f64() != Some(1.0) {
        return None;
    }
    let live = body.get("live").and_then(|value| valid_entry(value, EntryKind::Live, seal)).map(|(text, saved_at, _)| LiveEntry { text, saved_at });
    let leftover = body
        .get("leftover")
        .and_then(|value| valid_entry(value, EntryKind::Leftover, seal))
        .map(|(text, saved_at, reason)| LeftoverEntry { text, saved_at, reason: reason.unwrap_or_default() });
    Some(DraftFile { live, leftover })
}

fn body_of(data: &DraftFile, seal: &DraftSeal) -> String {
    let mut body = String::from("{\"version\":1");
    if let Some(live) = &data.live {
        body.push_str(&format!(
            ",\"live\":{{\"text\":{},\"savedAt\":{},\"mac\":{}}}",
            js::json_quote(&live.text),
            js::json_quote(&live.saved_at),
            js::json_quote(&mac_hex(seal, EntryKind::Live, &live.text))
        ));
    }
    if let Some(left) = &data.leftover {
        body.push_str(&format!(
            ",\"leftover\":{{\"text\":{},\"savedAt\":{},\"reason\":{},\"mac\":{}}}",
            js::json_quote(&left.text),
            js::json_quote(&left.saved_at),
            js::json_quote(&left.reason),
            js::json_quote(&mac_hex(seal, EntryKind::Leftover, &left.text))
        ));
    }
    body.push_str("}\n");
    body
}

/// 파일로 쓸 글(시험이 Node의 파일 꼴과 견준다)
pub fn draft_body(data: &DraftFile, seal: &DraftSeal) -> String {
    body_of(data, seal)
}

/// 저장 파일을 쓴다(0600, 폴더 0700, 예측할 수 없는 이름의 임시 파일을 `create_new`로 만들고 `rename`). 둘 다 비면 지운다.
/// 자리(파일·폴더)가 링크면 쓰지 않고 실패한다. `.git`이 없으면(세션 폴더가 지워졌다) 만들지 않는다. 경로로 `chmod`하지 않는다 — 링크를 따라가 다른 파일의 권한을 바꾸지 않게. 서버의 경로는 오류 글에 싣지 않는다
pub fn write_draft_file(file: &Path, data: &DraftFile, seal: &DraftSeal) -> Result<(), String> {
    let dir = file.parent().ok_or("쓰다 만 글의 저장 자리가 없습니다")?;
    let git = dir.parent().ok_or("쓰다 만 글의 저장 자리가 없습니다")?;
    if !place_and_file_plain(file) {
        return Err("쓰다 만 글의 저장 자리가 폴더가 아니거나 링크이거나 일반 파일이 아닙니다".to_owned());
    }
    if data.live.is_none() && data.leftover.is_none() {
        return match fs::remove_file(file) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(super::terminal_scrollback::io_message("쓰다 만 글의 파일을 지우지 못했습니다", &error)),
        };
    }
    match fs::symlink_metadata(git) {
        Ok(info) if info.is_dir() => {}
        _ => return Err("세션 폴더의 .git이 없어 쓰다 만 글을 쓰지 않습니다".to_owned()),
    }
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(super::terminal_scrollback::io_message("쓰다 만 글의 폴더를 만들지 못했습니다", &error)),
    }
    // 만든 뒤에 다시 본다(그 사이 자리가 바뀌었을 수 있다)
    if !place_and_file_plain(file) {
        return Err("쓰다 만 글의 저장 자리가 폴더가 아니거나 링크이거나 일반 파일이 아닙니다".to_owned());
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
        .map_err(|error| super::terminal_scrollback::io_message("쓰다 만 글의 임시 파일을 만들지 못했습니다", &error))?;
    let written = handle.write_all(body_of(data, seal).as_bytes());
    drop(handle);
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(super::terminal_scrollback::io_message("쓰다 만 글을 쓰지 못했습니다", &error));
    }
    if let Err(error) = fs::rename(&temp, file) {
        let _ = fs::remove_file(&temp);
        return Err(super::terminal_scrollback::io_message("쓰다 만 글의 파일을 바꾸지 못했습니다", &error));
    }
    Ok(())
}

/// 세션을 지울 때 파일을 지운다. 일반 파일일 때만 지운다 — 링크면 링크도 그 너머의 파일도 건드리지 않고, 폴더면 지우지 않는다. 패닉하지 않는다
pub fn remove_draft_file(file: &Path) {
    if place_and_file_plain(file) {
        match fs::remove_file(file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("[b-studio] 쓰다 만 글 파일을 지우지 못했습니다: {:?}", error.kind()),
        }
    }
}

// ───────────────────────── 도장 열쇠 ─────────────────────────

/// 열쇠 파일의 자리: 로컬 토큰과 같은 폴더(작업 복사본 밖)의 `draft-key`(Node `draftSealKey`와 같은 자리). 로컬 토큰 자리를 정하지 못하면 `Err`다
pub fn draft_key_path(env: &Env) -> Result<PathBuf, String> {
    let token = local_token_path(env).map_err(|error| format!("로컬 토큰 자리를 정하지 못했습니다: {error:?}"))?;
    token.parent().map(|dir| dir.join("draft-key")).ok_or_else(|| "로컬 토큰 자리가 없습니다".to_owned())
}

fn read_key(file: &Path) -> Result<Option<Vec<u8>>, String> {
    let info = match fs::symlink_metadata(file) {
        Ok(info) => info,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("쓰다 만 글의 열쇠 파일을 읽지 못했습니다".to_owned()),
    };
    if !info.is_file() || info.len() != 65 {
        return Err("쓰다 만 글의 열쇠 파일이 올바르지 않습니다".to_owned());
    }
    let mut handle = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file).map_err(|_| "쓰다 만 글의 열쇠 파일을 열지 못했습니다".to_owned())?;
    let mut bytes = Vec::new();
    (&mut handle).take(66).read_to_end(&mut bytes).map_err(|_| "쓰다 만 글의 열쇠 파일을 읽지 못했습니다".to_owned())?;
    let text = String::from_utf8_lossy(&bytes);
    unhex(js::trim(&text)).map(Some).ok_or_else(|| "쓰다 만 글의 열쇠 파일이 올바르지 않습니다".to_owned())
}

/// 열쇠를 읽거나(없으면) 만든다. 폴더 0700·파일 0600, 운영체제 난수 32바이트(난수를 못 읽으면 만들지 않는다 — 예측할 수 있는 열쇠를 쓰지 않는다).
/// 만들 때는 임시 파일을 `create_new`로 쓰고 **`link`로 자리에 건다**(이미 있으면 덮지 않고 그것을 읽는다): Node가 같은 열쇠를 동시에 만들어도 한쪽 것만 남는다.
/// 파일이 링크이거나 일반 파일이 아니거나 모양이 틀리면 `Err`다 — 그때는 쓰다 만 글을 저장도 되살리지도 않는다
pub fn read_or_create_draft_key(file: &Path) -> Result<Vec<u8>, String> {
    if let Some(key) = read_key(file)? {
        return Ok(key);
    }
    let dir = file.parent().ok_or("열쇠 폴더가 없습니다")?;
    match fs::DirBuilder::new().recursive(true).mode(0o700).create(dir) {
        Ok(()) => {}
        Err(_) => return Err("쓰다 만 글의 열쇠 폴더를 만들지 못했습니다".to_owned()),
    }
    let mut random = [0u8; 32];
    fs::File::open("/dev/urandom").and_then(|mut source| source.read_exact(&mut random)).map_err(|_| "운영체제 난수를 읽지 못해 열쇠를 만들지 않았습니다".to_owned())?;
    let mut staged_name = file.as_os_str().to_owned();
    staged_name.push(format!(".{}.tmp", random_suffix()));
    let staged = PathBuf::from(staged_name);
    let mut handle = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&staged).map_err(|_| "쓰다 만 글의 열쇠 임시 파일을 만들지 못했습니다".to_owned())?;
    let written = handle.write_all(format!("{}\n", hex_of(&random)).as_bytes());
    drop(handle);
    let linked = written.map_err(|_| "쓰다 만 글의 열쇠를 쓰지 못했습니다".to_owned()).and_then(|()| match fs::hard_link(&staged, file) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err("쓰다 만 글의 열쇠를 자리에 두지 못했습니다".to_owned()),
    });
    let _ = fs::remove_file(&staged);
    linked?;
    read_key(file)?.ok_or_else(|| "쓰다 만 글의 열쇠를 만들지 못했습니다".to_owned())
}

// ───────────────────────── 지킴이 ─────────────────────────

/// 입력창 상태(정체 재촉이 보내기 직전에 묻는다). `Empty`는 입력창 모양이 화면에 있고 글이 없으며 붙여 넣기를 받는 상태일 때뿐이다.
/// 쓰다 만 글이 있으면 `Typed`, 입력창 모양이 없거나(권한·질문 창, 전체 화면, 아직 안 그려짐) 모르는 모양이거나 붙여 넣기를 받지 않으면 `Unknown`이다. 모르면 보내지 않는다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputState {
    Empty,
    Typed,
    Unknown,
}

/// 되살림의 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreOutcome {
    None,
    Restored,
    Left,
}

/// 지킴이의 시간들(시험이 줄인다)
#[derive(Clone, Copy, Debug)]
pub struct DraftTiming {
    /// 몇 ms마다 바뀐 화면을 저장하나
    pub save_every: Duration,
    /// CLI가 떴다는 신호가 오지 않으면 포기하는 시간
    pub signal_timeout: Duration,
    /// 입력창이 비어 보일 때까지 기다리는 시간
    pub box_wait: Duration,
    /// 확인 간격
    pub poll: Duration,
}

impl Default for DraftTiming {
    fn default() -> Self {
        DraftTiming { save_every: Duration::from_secs(5), signal_timeout: Duration::from_secs(90), box_wait: Duration::from_secs(10), poll: Duration::from_millis(250) }
    }
}

/// 터미널을 열 때 건네는 설정(Node `TerminalTarget.draftFile`과 도장)
#[derive(Clone)]
pub struct DraftSetup {
    pub file: PathBuf,
    pub seal: DraftSeal,
    /// 저장해도 되는가. 쓸 때마다 부른다(시크릿 선언을 세션 중에도 잡는다). 확인하지 못했으면 `false`다
    pub can_save: SaveGate,
    pub timing: DraftTiming,
    /// 저장 파일을 쓰기 직전에 부른다(시험이 쓰기를 늦춰 닫기와의 경합을 재현한다)
    pub before_write: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl DraftSetup {
    pub fn new(file: PathBuf, seal: DraftSeal, can_save: SaveGate) -> Self {
        DraftSetup { file, seal, can_save, timing: DraftTiming::default(), before_write: None }
    }
}

/// 터미널에 쓴다(되살림이 입력창에 붙여 넣을 때만 쓴다). 쓰지 못했거나 그 터미널이 아니면 `false`
pub type WriteFn = Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;
/// 보여 줄 "쓰다 만 글"이 바뀔 때(없어지면 `None`). 지킴이 스레드에서 지킴이의 잠금을 쥐지 않고 부른다
pub type LeftoverFn = Arc<dyn Fn(Option<String>) + Send + Sync>;

const GATE_REFUSED: &str = "세션의 시크릿 선언을 확인하지 못했거나 시크릿이 있어 쓰다 만 글을 쓰지 않습니다";

enum Cmd {
    CliUp,
    ClearLeftover(mpsc::Sender<()>),
    Stop,
}

struct Shared {
    screen: Screen,
    dirty: bool,
    closing: bool,
    cmds: VecDeque<Cmd>,
}

struct Inner {
    shared: Mutex<Shared>,
    wake: Condvar,
    done: Arc<Done>,
    /// 저장 파일 읽기가 끝났다(열기가 기다린다)
    loaded: Arc<Done>,
}

/// 입력창 읽기용 화면: 스크롤백 0·유니코드 11(Node `DraftScreen`)
fn draft_screen(size: TerminalSize) -> Screen {
    Screen::with_options(usize::from(size.cols), usize::from(size.rows), DRAFT_SCREEN_OPTIONS)
}

/// 입력창 읽기용 화면의 설정(Node `DraftScreen`의 `scrollback: 0`·유니코드 11). 벡터 시험이 같은 값으로 xterm과 견준다
pub const DRAFT_SCREEN_OPTIONS: ScreenOptions = ScreenOptions { scrollback: 0, unicode: Unicode::V11 };

fn read_input(shared: &Shared) -> InputRead {
    if !shared.screen.is_normal_screen() {
        return InputRead::Unknown("전체 화면이다".to_owned());
    }
    read_claude_input(&shared.screen.draft_lines())
}

/// 한 터미널의 입력창 글을 지킨다. 화면을 먹이고(`feed`), 바뀌었으면 몇 초마다 저장하고, CLI가 뜨면(`cli_up`) 저장해 둔 글을 되살린다.
/// 되살릴 글이 있는 동안(신호가 오기 전)은 저장하지 않는다 — 막 뜬 빈 화면이 저장해 둔 글을 지우면 안 된다.
/// 일은 터미널마다 스레드 하나가 차례로 한다(Node의 `#serial`)
pub struct DraftKeeper {
    inner: Arc<Inner>,
}

impl DraftKeeper {
    /// 스레드를 띄워 저장 파일을 읽고 타이머를 건다. `resumed`: 이 터미널이 지난 대화를 이어 붙여 열렸는가(아니면 저장한 글을 입력창에 넣지 않고 보여 주기만 한다).
    /// 스레드를 띄우지 못하면 `None`이다
    pub fn start(setup: &DraftSetup, size: TerminalSize, resumed: bool, write: WriteFn, on_leftover: LeftoverFn) -> Option<Self> {
        let inner = Arc::new(Inner { shared: Mutex::new(Shared { screen: draft_screen(size), dirty: false, closing: false, cmds: VecDeque::new() }), wake: Condvar::new(), done: Done::new(), loaded: Done::new() });
        let (thread_inner, setup) = (inner.clone(), setup.clone());
        let spawned = std::thread::Builder::new().name("terminal-draft".to_owned()).spawn(move || run(thread_inner, setup, resumed, write, on_leftover));
        match spawned {
            Ok(_) => Some(DraftKeeper { inner }),
            Err(error) => {
                eprintln!("[b-studio] 쓰다 만 글 지킴이를 띄우지 못했습니다: {:?}", error.kind());
                None
            }
        }
    }

    pub fn feed(&self, chunk: &[u8]) {
        let mut shared = lock(&self.inner.shared);
        if shared.closing {
            return;
        }
        shared.dirty = true;
        shared.screen.write(chunk);
    }

    pub fn resize(&self, size: TerminalSize) {
        let mut shared = lock(&self.inner.shared);
        if shared.closing {
            return;
        }
        shared.screen.resize(usize::from(size.cols), usize::from(size.rows));
    }

    /// CLI가 떴다는 신호. 저장해 둔 글이 있으면 새 화면의 입력창이 비어 보일 때 입력창에 붙여 넣는다(기다리지 않고 돌아온다).
    /// 입력창이 비어 보이지 않거나 모르는 모양이거나 붙여 넣기를 받지 않으면 넣지 않고 "쓰다 만 글"로 남긴다
    pub fn cli_up(&self) {
        let mut shared = lock(&self.inner.shared);
        if shared.closing {
            return;
        }
        shared.cmds.push_back(Cmd::CliUp);
        drop(shared);
        self.inner.wake.notify_all();
    }

    /// "쓰다 만 글"을 치운다(사용자가 요청을 보냈다). 치우기가 끝날 때까지 기다린다(막는 호출이다). 이미 멈췄으면 `false`다(부른 쪽이 파일에서 치운다)
    pub fn clear_leftover(&self) -> bool {
        let (tx, rx) = mpsc::channel();
        {
            let mut shared = lock(&self.inner.shared);
            if shared.closing {
                return false;
            }
            shared.cmds.push_back(Cmd::ClearLeftover(tx));
        }
        self.inner.wake.notify_all();
        // 일이 끝나기를 기다린다. 스레드가 끝나 버렸으면 더 기다리지 않는다
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return true,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if self.inner.done.is_done() {
                        return true;
                    }
                }
            }
        }
    }

    /// 지금 화면의 Claude 입력창이 보이고 비어 있는가(정체 재촉이 보내기 직전에 묻는다). 멈추는 중이면 `Unknown`이다. 패닉하지 않는다
    pub fn input_state(&self) -> InputState {
        let shared = lock(&self.inner.shared);
        if shared.closing {
            return InputState::Unknown;
        }
        match catch_unwind(AssertUnwindSafe(|| match read_input(&shared) {
            InputRead::Text(_) => InputState::Typed,
            InputRead::Unknown(_) => InputState::Unknown,
            InputRead::Empty => {
                if shared.screen.bracketed_paste() {
                    InputState::Empty
                } else {
                    InputState::Unknown
                }
            }
        })) {
            Ok(state) => state,
            Err(_) => InputState::Unknown,
        }
    }

    /// 터미널이 닫히거나 끝났다. 되살리기는 멈추고, 마지막으로 한 번 저장한 뒤 끝난다(저장 파일은 되살릴 글이 있으면 그대로 둔다). 여러 번 불려도 안전하다. 기다리지 않고 돌아온다(`settle_stops`가 기다린다)
    pub fn stop(&self) {
        {
            let mut shared = lock(&self.inner.shared);
            if shared.closing {
                return;
            }
            // 기다릴 자리에 먼저 올린다: 올리기 전에 스레드가 끝나 버려도 `is_done`이 참이라 기다리지 않는다
            lock(&INFLIGHT).push(self.inner.done.clone());
            shared.closing = true;
            shared.cmds.push_back(Cmd::Stop);
        }
        self.inner.wake.notify_all();
    }

    /// 저장 파일을 읽을 때까지 기다린다(열기가 부른다: CLI가 떴다는 신호보다 먼저 끝나야 되살릴 글을 안다). 막는 호출이다
    pub fn wait_loaded(&self) {
        self.inner.loaded.wait();
    }

    /// 시험이 쓴다: 마지막 저장이 끝나기를 기다린다
    pub fn wait_stopped(&self) {
        self.inner.done.wait();
    }

    pub fn is_stopped(&self) -> bool {
        self.inner.done.is_done()
    }
}

impl Drop for DraftKeeper {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 닫는 중인 모든 지킴이의 마지막 저장이 끝나기를 기다린다. 세션 지우기가 폴더를 지우기 전에 부른다(화면 꼬리 지킴이와 같은 표를 쓴다)
pub async fn settle_draft_stops() {
    super::terminal_scrollback::settle_stops().await;
}

/// 터미널 출력을 지킴이에 잇는 갈고리
pub struct DraftTap {
    keeper: Arc<DraftKeeper>,
}

impl DraftTap {
    pub fn new(keeper: Arc<DraftKeeper>) -> Self {
        DraftTap { keeper }
    }
}

impl OutputTap for DraftTap {
    fn feed(&self, chunk: &[u8]) {
        self.keeper.feed(chunk);
    }

    fn resize(&self, size: TerminalSize) {
        self.keeper.resize(size);
    }

    fn cli_up(&self) {
        self.keeper.cli_up();
    }

    fn stop(&self) {
        self.keeper.stop();
    }
}

struct Worker {
    inner: Arc<Inner>,
    setup: DraftSetup,
    resumed: bool,
    write: WriteFn,
    on_leftover: LeftoverFn,
    data: DraftFile,
    written: DraftFile,
    /// 입력창에 되살릴 글. 정해질 때까지(되살림·보여 주기·포기) 저장을 막는다
    pending: Option<String>,
    give_up_at: Option<Instant>,
    stopped: bool,
    gate_logged: bool,
}

struct LoadedGuard(Arc<Done>);

impl Drop for LoadedGuard {
    fn drop(&mut self) {
        self.0.finish();
    }
}

fn run(inner: Arc<Inner>, setup: DraftSetup, resumed: bool, write: WriteFn, on_leftover: LeftoverFn) {
    let _guard = DoneGuard(inner.done.clone());
    // 스레드가 어떻게 끝나든 읽기를 기다리는 쪽이 영원히 기다리지 않게 한다
    let _loaded = LoadedGuard(inner.loaded.clone());
    let save_every = setup.timing.save_every;
    let mut worker = Worker { inner: inner.clone(), setup, resumed, write, on_leftover, data: DraftFile::default(), written: DraftFile::default(), pending: None, give_up_at: None, stopped: false, gate_logged: false };
    worker.guarded("쓰다 만 글을 읽다", |worker| worker.load());
    inner.loaded.finish();
    let mut next_save = Instant::now() + save_every;
    loop {
        enum Action {
            Cmd(Cmd),
            Save,
            GiveUp,
        }
        let action = {
            let mut shared = lock(&inner.shared);
            loop {
                if let Some(cmd) = shared.cmds.pop_front() {
                    break Action::Cmd(cmd);
                }
                let now = Instant::now();
                if worker.give_up_at.is_some_and(|at| now >= at) {
                    worker.give_up_at = None;
                    break Action::GiveUp;
                }
                if now >= next_save {
                    next_save = now + save_every;
                    if shared.dirty && !shared.closing {
                        break Action::Save;
                    }
                }
                let wake_at = worker.give_up_at.map_or(next_save, |at| at.min(next_save));
                shared = inner.wake.wait_timeout(shared, wake_at.saturating_duration_since(now)).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
            }
        };
        match action {
            Action::Cmd(Cmd::Stop) => {
                // 마지막으로 한 번 저장한다(되살릴 글이 정해지기 전이면 저장하지 않는다)
                worker.guarded("쓰다 만 글을 저장하다", |worker| worker.save_now());
                worker.stopped = true;
                return;
            }
            Action::Cmd(Cmd::CliUp) => worker.guarded("쓰다 만 글을 되살리다", |worker| worker.on_cli_up().map(|_| ())),
            Action::Cmd(Cmd::ClearLeftover(done)) => {
                worker.guarded("쓰다 만 글을 치우다", |worker| worker.clear_leftover());
                let _ = done.send(());
            }
            Action::Save => worker.guarded("쓰다 만 글을 저장하다", |worker| worker.save_now()),
            Action::GiveUp => worker.guarded("쓰다 만 글을 남기다", |worker| worker.give_up().map(|_| ())),
        }
    }
}

impl Worker {
    /// 일 하나를 돌린다. 오류는 로그만 남기고 패닉도 잡는다(다음 일로 간다). 서버의 경로를 싣지 않는다
    fn guarded(&mut self, what: &str, task: impl FnOnce(&mut Worker) -> Result<(), String>) {
        match catch_unwind(AssertUnwindSafe(|| task(self))) {
            Ok(Ok(())) => {}
            Ok(Err(message)) => {
                // 같은 까닭(시크릿 확인)으로 저장할 때마다 되풀이해 적지 않는다
                if message == GATE_REFUSED && std::mem::replace(&mut self.gate_logged, true) {
                    return;
                }
                eprintln!("[b-studio] {what}: 실패했습니다: {message}");
            }
            Err(_) => eprintln!("[b-studio] {what}: 내부 오류가 났습니다"),
        }
    }

    fn closing(&self) -> bool {
        lock(&self.inner.shared).closing
    }

    fn read(&self) -> InputRead {
        read_input(&lock(&self.inner.shared))
    }

    /// 닫히거나 기한이 될 때까지 기다린다(닫히면 바로 돌아온다)
    fn pause(&self, how_long: Duration) {
        let until = Instant::now() + how_long;
        let mut shared = lock(&self.inner.shared);
        while !shared.closing {
            let now = Instant::now();
            if now >= until {
                return;
            }
            shared = self.inner.wake.wait_timeout(shared, until - now).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
        }
    }

    /// 저장 파일을 읽는다. 되살릴 글이 있으면 신호를 기다리고(`resumed`), 아니면 입력창에 넣지 않고 보여 준다
    fn load(&mut self) -> Result<(), String> {
        let (file, seal) = (self.setup.file.clone(), self.setup.seal.clone());
        self.data = read_draft_file(&file, &seal);
        self.written = self.data.clone();
        if let Some(leftover) = self.data.leftover.clone() {
            (self.on_leftover)(Some(leftover.text));
        }
        let Some(saved) = self.data.live.clone() else { return Ok(()) };
        if self.resumed {
            self.pending = Some(saved.text);
            self.give_up_at = Some(Instant::now() + self.setup.timing.signal_timeout);
            Ok(())
        } else {
            // 이어 붙인 대화가 없으면 이 글이 속한 대화가 아니다. 입력창에 넣지 않고 보여 준다
            self.leave(&saved.text, "이어 붙인 대화가 없어 입력창에 넣지 않았습니다").map(|_| ())
        }
    }

    /// 지금 화면의 입력창을 읽어 저장한다. 되살릴 글이 정해지기 전이거나 입력창을 못 읽었으면 저장 파일을 그대로 둔다
    fn save_now(&mut self) -> Result<(), String> {
        lock(&self.inner.shared).dirty = false;
        if self.pending.is_some() {
            return Ok(());
        }
        let read = self.read();
        if matches!(read, InputRead::Unknown(_)) {
            return Ok(());
        }
        let mut data = DraftFile { live: None, leftover: self.data.leftover.clone() };
        if let InputRead::Text(text) = read {
            // 새 글을 쓰기 시작했으면 앞의 "쓰다 만 글"은 넘어간 것이다
            if data.leftover.as_ref().is_some_and(|leftover| leftover.text != text) {
                self.drop_leftover(&mut data);
            }
            data.live = Some(LiveEntry { text, saved_at: super::cleanup::iso_now() });
        }
        self.persist(data)
    }

    fn clear_leftover(&mut self) -> Result<(), String> {
        if self.data.leftover.is_none() {
            return Ok(());
        }
        let mut data = DraftFile { live: self.data.live.clone(), leftover: None };
        self.drop_leftover(&mut data);
        self.persist(data)
    }

    /// CLI가 떴다는 신호
    fn on_cli_up(&mut self) -> Result<RestoreOutcome, String> {
        let Some(text) = self.pending.clone() else { return Ok(RestoreOutcome::None) };
        self.restore(&text)
    }

    fn restore(&mut self, text: &str) -> Result<RestoreOutcome, String> {
        if self.pending.as_deref() != Some(text) || self.closing() {
            return Ok(RestoreOutcome::None);
        }
        if let Some(refused) = restore_refusal(text) {
            return self.leave(text, &refused);
        }
        let Some(bytes) = paste_bytes(text) else { return self.leave(text, "붙여 넣을 글이 없습니다") };
        // 입력창이 그려지고 비어 있을 때까지 기다린다. 이미 글이 있거나 끝내 모르는 모양이면 넣지 않는다
        let timing = self.setup.timing;
        let deadline = Instant::now() + timing.box_wait;
        let mut read = self.read();
        while matches!(read, InputRead::Unknown(_)) && Instant::now() < deadline && !self.closing() {
            self.pause(timing.poll);
            read = self.read();
        }
        if self.closing() {
            return Ok(RestoreOutcome::None);
        }
        match read {
            InputRead::Text(_) => return self.leave(text, "입력창에 이미 글이 있어 넣지 않았습니다"),
            InputRead::Unknown(reason) => return self.leave(text, &format!("입력창을 알아보지 못해 넣지 않았습니다({reason})")),
            InputRead::Empty => {}
        }
        if !lock(&self.inner.shared).screen.bracketed_paste() {
            return self.leave(text, "CLI가 붙여 넣기를 받는 상태가 아니라 넣지 않았습니다");
        }
        if !(self.write)(bytes.as_bytes()) {
            return self.leave(text, "터미널에 쓰지 못해 넣지 않았습니다");
        }
        // 넣은 글이 입력창에 보이는지 확인한다. 보이지 않으면 되살렸다고 말하지 않는다
        let checked = Instant::now() + timing.box_wait;
        loop {
            self.pause(timing.poll);
            if self.read() == InputRead::Text(text.to_owned()) {
                break;
            }
            if Instant::now() >= checked || self.closing() {
                return self.leave(text, "넣은 글이 입력창에 보이지 않았습니다");
            }
        }
        self.pending = None;
        self.give_up_at = None;
        self.persist(DraftFile { live: Some(LiveEntry { text: text.to_owned(), saved_at: super::cleanup::iso_now() }), leftover: None })?;
        Ok(RestoreOutcome::Restored)
    }

    /// 신호를 기다리다 포기할 때: 그사이 정해졌으면 아무것도 하지 않는다
    fn give_up(&mut self) -> Result<RestoreOutcome, String> {
        let Some(text) = self.pending.clone() else { return Ok(RestoreOutcome::None) };
        if self.closing() {
            return Ok(RestoreOutcome::None);
        }
        self.leave(&text, "CLI가 떴다는 신호가 오지 않았습니다")
    }

    /// 입력창에 넣지 못한 글을 "쓰다 만 글"로 남긴다. 저장하지 못하면(자리가 링크·시크릿 세션 등) 보여 주지 않는다(Node와 같다)
    fn leave(&mut self, text: &str, reason: &str) -> Result<RestoreOutcome, String> {
        self.pending = None;
        self.give_up_at = None;
        let leftover = LeftoverEntry { text: text.to_owned(), saved_at: super::cleanup::iso_now(), reason: reason.to_owned() };
        self.persist(DraftFile { live: None, leftover: Some(leftover) })?;
        (self.on_leftover)(Some(text.to_owned()));
        Ok(RestoreOutcome::Left)
    }

    fn drop_leftover(&mut self, data: &mut DraftFile) {
        data.leftover = None;
        (self.on_leftover)(None);
    }

    fn persist(&mut self, data: DraftFile) -> Result<(), String> {
        // 닫은 뒤에는 새 쓰기를 시작하지 않는다(세션 폴더가 지워지는 중일 수 있다)
        if self.stopped {
            return Ok(());
        }
        self.data = data.clone();
        if self.written == data {
            return Ok(());
        }
        if let Some(before) = self.setup.before_write.clone() {
            before();
        }
        // 지우기(둘 다 비었다)는 막지 않는다. 내용을 쓰는 것만 시크릿 확인을 거친다
        if data.live.is_some() || data.leftover.is_some() {
            let gate = self.setup.can_save.clone();
            if !catch_unwind(AssertUnwindSafe(|| gate())).unwrap_or(false) {
                return Err(GATE_REFUSED.to_owned());
            }
            self.gate_logged = false;
        }
        write_draft_file(&self.setup.file, &data, &self.setup.seal)?;
        self.written = data;
        Ok(())
    }
}

// ───────────────────────── 입력창 읽기를 부르는 쪽 ─────────────────────────

/// 한 파일을 읽어 "쓰다 만 글"만 지운다(터미널이 닫혀 있을 때 desk에 보이던 글을 치운다). 시크릿 확인은 내용이 남을 때만 건다. 실패는 로그만 남긴다
pub fn clear_leftover_in_file(setup: &DraftSetup) {
    let mut data = read_draft_file(&setup.file, &setup.seal);
    if data.leftover.is_none() {
        return;
    }
    data.leftover = None;
    if (data.live.is_some()) && !catch_unwind(AssertUnwindSafe(|| (setup.can_save)())).unwrap_or(false) {
        eprintln!("[b-studio] 쓰다 만 글을 치우지 못했습니다: 시크릿 선언을 확인하지 못했거나 시크릿이 있습니다");
        return;
    }
    if let Err(message) = write_draft_file(&setup.file, &data, &setup.seal) {
        eprintln!("[b-studio] 쓰다 만 글을 치우지 못했습니다: {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|line| (*line).to_owned()).collect()
    }

    #[test]
    fn 선택지_번호_모양() {
        assert!(starts_with_choice_number("1. Yes"));
        assert!(starts_with_choice_number("12) 예"));
        assert!(!starts_with_choice_number("1.Yes"));
        assert!(!starts_with_choice_number("a1. x"));
        assert!(!starts_with_choice_number(""));
    }

    #[test]
    fn 빈_입력창() {
        let rule = "─".repeat(20);
        assert_eq!(read_claude_input(&lines(&["hi", &rule, "❯", &rule, "  ? for shortcuts"])), InputRead::Empty);
    }
}
