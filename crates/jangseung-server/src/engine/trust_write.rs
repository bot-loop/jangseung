//! 세션 폴더를 CLI의 폴더 신뢰 기록에 적고, 이 호출이 적은 것만 거두는 모듈(⑤d-4b, #1537, ADR-262). 옛 TS는 `claude-trust.ts`(`trustSessionFolder`·`sourceFolderTrusted`·
//! `execSurfaceChange`·`untrustSessionFolders`)와 `sessions.ts`의 `recordFolderTrust`·`forgetFolderTrust`다(ADR-222).
//!
//! `create_run`(ADR-263)이 세션을 표에 올린 뒤 부르고, 만들다 실패하면 거두는 쪽을 부른다. 이 모듈은 부르는 쪽이 값을 주면 설정 파일을 읽고(쓰고) 결과를 값으로 돌려준다.
//! 세션 객체가 없으므로 `session.folderTrust`와 `emit(notice)`는 `RecordOutcome`의 값으로 돌려준다.
//!
//! **이 기록은 열어 주는 쪽이다**: 설정 파일의 `projects[경로].hasTrustDialogAccepted`가 true인 폴더에서 CLI는 묻지 않고 훅·MCP 서버를 실행한다. 그래서
//! - 원본을 사람이 믿었는지는 **좁게**(정확히 일치할 때만) 읽고, 읽지 못하면·모르면 "믿지 않음"(`SourceTrust::NotTrusted`/`Unknown`)이다.
//! - 쓰는 폴더는 세션 폴더 루트 안의 **실제 폴더**만이다(링크·`..`·글자와 실제 경로가 갈라지면 거절).
//! - **확신하지 못하면 쓰지 않는다.** 설정 파일이 없음·읽지 못함·JSON 꼴을 모름·같은 글자로 다시 쓸 수 없음·확인과 쓰기 사이에 바뀜은 쓰지 않고 `Refused`다
//!   (Node도 같은 갈래에서 쓰지 않는다). Node는 쓰는데 이 모듈이 같은 글자가 된다고 확신하지 못하는 입력(UTF-8이 아닌 바이트, 상한을 넘는 크기, 읽는 깊이를 넘는 JSON,
//!   상대 경로, UTF-8이 아닌 실제 경로)은 `Unknown`이다: 쓰지 않았고, 부르는 쪽이 만들기를 501로 닫는다. `catch`로 삼켜 진행하는 자리는 없다.
//! - 거두는 쪽(`untrust_recorded`)은 믿음을 **줄이는** 쪽이지만 지우는 코드이기도 하다: 이 호출이 적은 항목만 지운다(`Undo`로 받은 것). 그 폴더 아래의 다른 키는 건드리지 않는다.
//!
//! 쓰는 방식은 Node와 같다: 읽고(링크면 가리키는 실제 파일) → 같은 들여쓰기·줄바꿈·끝 줄바꿈으로 다시 직렬화해 **원본과 한 글자도 다르지 않을 때만** 고치고 →
//! 같은 폴더의 임시 파일(원본과 같은 권한, 배타 생성)에 쓰고 → rename 직전에 원본을 다시 읽어 내용·mtime·크기·inode가 같은지 보고 → rename한다.
//! 다르면 임시 파일을 버리고 다시 읽는다(상한 5번). 같은 프로세스의 쓰기는 한 줄로 세운다(전역 잠금). 점검과 rename 사이의 아주 짧은 틈은 남는다(claude의 잠금을 쓰지 않는다. Node와 같다).
//!
//! 함수마다 막는 쪽/여는 쪽은 각 함수 위에 적었다.
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use jangseung_guard::js;
use jangseung_guard::js_json::{self, JsObject, JsValue, LoneParseError};

use super::json_out;
use super::trust::{claude_config_file_in, MAX_CONFIG_BYTES};
use crate::auth::{self, Env};

/// CLI가 적는 키
const FIELD: &str = "hasTrustDialogAccepted";
/// claude가 그 폴더에서 읽어 명령을 실행하거나 서버를 띄우는 설정 파일(훅·MCP)
const EXEC_SURFACE: [&str; 3] = [".claude/settings.json", ".claude/settings.local.json", ".mcp.json"];

/// 쓰기 호출의 조절 값. 시험이 경쟁과 임시 파일 자리를 흉내 낸다
pub struct Options<'a> {
    /// 파일이 바뀌어 다시 읽는 상한(Node의 `maxAttempts`, 기본 5)
    pub max_attempts: usize,
    /// 시험용: 임시 파일을 쓴 뒤 마지막 점검 직전에 부른다(Node의 `beforeCommit`)
    pub before_commit: Option<&'a dyn Fn()>,
    /// 시험용: 임시 파일 이름의 무작위 부분을 정해 둔다(자리가 이미 있을 때를 시험한다)
    pub temp_suffix: Option<&'a str>,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options { max_attempts: 5, before_commit: None, temp_suffix: None }
    }
}

/// 이 호출이 적은 것 하나: 키, 적기 전 값(없었으면 None), 적은 뒤 값. 거둘 때 이것만 본다
#[derive(Debug, Clone, PartialEq)]
pub struct Undo {
    pub key: String,
    pub before: Option<JsValue>,
    pub after: JsValue,
}

/// `TrustResult`(`{ok:true,changed}` / `{ok:false,reason,missing?}`)에 "모름"을 더한 것
#[derive(Debug, Clone, PartialEq)]
pub enum TrustWrite {
    /// 썼거나(`changed`) 바꿀 것이 없었다. `undo`는 이 호출이 적은 항목이다(바꾸지 않았으면 비어 있다)
    Done { changed: bool, undo: Vec<Undo> },
    /// Node도 쓰지 않는 갈래다. `missing`은 설정 파일이 없어서다
    Refused { reason: String, missing: bool },
    /// Node가 쓰는지 확신할 수 없어 쓰지 않았다(부르는 쪽이 501로 닫는다)
    Unknown { reason: String },
}

/// `sourceFolderTrusted`의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceTrust {
    Trusted,
    /// `missing`: 설정 파일이 없다. `not_trusted`: 파일은 읽었고 원본을 믿은 기록이 없다(흔한 경우라 알림을 내지 않는다)
    NotTrusted { reason: String, missing: bool, not_trusted: bool },
    /// Node와 같게 읽는다고 확신할 수 없다(믿은 것으로 치지 않는다. 부르는 쪽이 501로 닫는다)
    Unknown { reason: String },
}

/// `execSurfaceChange`의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecSurface {
    Same,
    /// 달라진 파일 이름
    Changed(String),
    /// 세션 폴더의 파일을 읽지 못했다(Node는 던져서 `recordFolderTrust`의 `catch`로 간다)
    Unreadable(String),
    Unknown(String),
}

/// `recordFolderTrust`가 시작할 때 보는 터미널 판정(부르는 쪽이 `terminal_gate`로 만든다)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalGate {
    /// `sessionTerminalAllowed()`
    pub terminal_allowed: bool,
    /// `sessionTerminalMode() === 'host'`
    pub mode_host: bool,
    /// `terminalCliKind(session) === 'claude'`
    pub cli_is_claude: bool,
    /// `selfAgentTerminal(session)`
    pub self_agent: bool,
}

/// 세션의 AI 계정(`sessionAccount`). 이 엔진은 계정 목록을 읽지 않으므로 부르는 쪽이 정해서 준다
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Account {
    /// 기본 계정(설정 폴더 없음)
    Default,
    /// 계정의 설정 폴더(`account.configDir`)
    ConfigDir(String),
    /// 계정을 찾지 못해 `sessionAccount`가 던진 오류의 글
    Failed(String),
}

/// `session.folderTrust`
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderTrustState {
    Recorded,
    NotRecorded { reason: String },
}

/// `recordFolderTrust`의 입력
pub struct RecordRequest<'a> {
    pub env: &'a Env,
    /// `sessionsRoot()`
    pub sessions_root: &'a str,
    pub gate: TerminalGate,
    /// 다른 세션에서 이어받은 세션(`seed !== undefined`)
    pub seeded: bool,
    pub account: Account,
    /// (작업 폴더, 원본)의 짝. Node가 `[workDir, sourceTop]`, `[project.root, source.root]`로 준다
    pub pairs: &'a [(String, String)],
}

/// `recordFolderTrust`의 결과(부작용은 설정 파일뿐이고 세션 객체·이벤트는 값으로 돌려준다)
#[derive(Debug, Clone, PartialEq)]
pub struct RecordOutcome {
    /// `session.folderTrust`에 적을 값. None이면 건드리지 않는다(터미널 조건이 아니라 적으려 하지 않았다)
    pub folder_trust: Option<FolderTrustState>,
    /// `emit(session, {type:'notice', text})`로 낼 글(시각은 부르는 쪽이 붙인다)
    pub notice: Option<String>,
    /// 이 호출이 적은 것. 만들다 실패하면 `forget_folder_trust`에 넘긴다
    pub undo: Vec<Undo>,
    /// Some이면 모른다: 부르는 쪽이 만들기를 501로 닫는다. 쓴 것은 되돌렸다(되돌리지 못했으면 `undo`에 남아 있다)
    pub unknown: Option<String>,
}

/// `forgetFolderTrust`의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgetOutcome {
    /// Node의 `console.error`로 남길 줄
    pub logs: Vec<String>,
    /// 거두지 못했고 Node가 거두는지 확신할 수 없다
    pub unknown: Option<String>,
}

// ── 터미널 판정 ─────────────────────────────────────────────────────

/// 열어 주는 쪽의 조건을 부작용 없이 만든다. `terminalCliKind`와 `selfAgentTerminal`을 옮겼다(해시로 못 박은 `sessions.ts`의 같은 함수와 갈라지면 생성기가 멈춘다).
/// 모르는 백엔드는 claude로 떨어진다(Node와 같다: 그 경우 세션 터미널이 열기 전에 거절한다). 인자는 모두 부르는 쪽이 읽은 값이다
pub fn terminal_gate(terminal_allowed: bool, mode_host: bool, backend: &str, experimental: bool, model_proxy_ready: bool) -> TerminalGate {
    let cli_is_claude = if !mode_host {
        // 컨테이너 방식은 claude와 codex만 띄운다
        backend != "codex"
    } else {
        match backend {
            "codex" => false,
            "commandcode" | "opencode" | "gemini" => !experimental,
            _ => true,
        }
    };
    TerminalGate { terminal_allowed, mode_host, cli_is_claude, self_agent: backend == "api" && (mode_host || model_proxy_ready) }
}

// ── 경로 ───────────────────────────────────────────────────────────

/// `path.relative(root, target)`이 루트 안의 아래 경로일 때 그 상대 경로. 같거나 밖이면 None. 둘 다 정리된 절대 경로여야 한다.
/// 막는 쪽/여는 쪽: **여는 쪽**(허용 목록)에서 쓴다. 문자열 접두가 아니라 구분자 경계로 본다(`/a/b`는 `/a/bc`를 품지 않는다)
fn inside(root: &str, target: &str) -> Option<String> {
    let prefix = if root == "/" { "/".to_owned() } else { format!("{root}/") };
    let rest = target.strip_prefix(&prefix)?;
    (!rest.is_empty()).then(|| rest.to_owned())
}

enum KeyFail {
    Refuse(String),
    Unknown(String),
}

/// 적을 폴더의 키(실제 경로). `trustedKey`: 글자로 본 위치와 실제 위치의 루트 기준 상대 경로가 같아야 한다 — 다르면 루트 안의 링크이거나 대소문자가 다른 글자다.
/// 막는 쪽/여는 쪽: **여는 쪽**(이 키를 설정 파일에 적으면 그 폴더가 믿어진다). 그래서 모르는 입력(상대 경로, UTF-8이 아닌 실제 경로)은 적지 않는다
fn trusted_key(folder: &str, sessions_root: &str) -> Result<String, KeyFail> {
    if folder.is_empty() || sessions_root.is_empty() {
        return Err(KeyFail::Refuse("폴더 경로가 비어 있습니다".to_owned()));
    }
    if !folder.starts_with('/') || !sessions_root.starts_with('/') {
        return Err(KeyFail::Unknown("폴더나 세션 폴더 루트가 상대 경로입니다: Node는 작업 폴더에 달려 있어 같은 폴더를 가리킨다고 확신할 수 없습니다".to_owned()));
    }
    let (lexical_root, lexical) = (auth::path_resolve(sessions_root, "/"), auth::path_resolve(folder, "/"));
    let Some(lexical_rel) = inside(&lexical_root, &lexical) else {
        return Err(KeyFail::Refuse("세션 폴더 루트 밖의 경로라 신뢰를 적지 않았습니다".to_owned()));
    };
    let checked = || -> Result<(PathBuf, PathBuf, bool), std::io::Error> {
        let real_root = fs::canonicalize(sessions_root)?;
        let real = fs::canonicalize(folder)?;
        let is_dir = fs::metadata(&real)?.is_dir();
        Ok((real_root, real, is_dir))
    };
    let (real_root, real, is_dir) = checked().map_err(|error| KeyFail::Refuse(format!("세션 폴더를 확인하지 못했습니다: {error}")))?;
    let (Some(real_root_text), Some(real_text)) = (real_root.to_str(), real.to_str()) else {
        // 글자 비교가 닿는 곳까지는 Node와 같게 거절하되, 키가 될 글자를 만들 수 없는 실제 경로는 모른다
        return Err(KeyFail::Unknown("실제 경로가 UTF-8이 아니라 키로 쓸 글자를 Node와 같게 만들 수 없습니다".to_owned()));
    };
    let Some(real_rel) = inside(real_root_text, real_text) else {
        return Err(KeyFail::Refuse("세션 폴더 루트 밖을 가리키는 경로(링크)라 신뢰를 적지 않았습니다".to_owned()));
    };
    if real_rel != lexical_rel {
        return Err(KeyFail::Refuse("경로 글자가 실제 폴더와 달라(링크 또는 대소문자) 신뢰를 적지 않았습니다".to_owned()));
    }
    if !is_dir {
        return Err(KeyFail::Refuse("폴더가 아니라 신뢰를 적지 않았습니다".to_owned()));
    }
    Ok(real_text.to_owned())
}

// ── 설정 파일 읽기와 같은 꼴로 다시 쓰기 ───────────────────────────

struct Snapshot {
    real: PathBuf,
    text: String,
    mtime: (i64, i64),
    size: u64,
    ino: u64,
    dev: u64,
    mode: u32,
}

enum SnapFail {
    Io(std::io::Error),
    NotFile,
    /// Node는 읽는데 이 읽기는 확신할 수 없다
    Unsure(String),
}

/// `readSnapshot`: 링크면 가리키는 실제 파일을 읽는다. 일반 파일이 아니면 읽지 않는다(파이프를 열면 멈춘다). 상한을 넘으면 **읽기 전에** 모른다
fn read_snapshot(file: &Path) -> Result<Snapshot, SnapFail> {
    let real = fs::canonicalize(file).map_err(SnapFail::Io)?;
    if !fs::symlink_metadata(&real).map_err(SnapFail::Io)?.is_file() {
        return Err(SnapFail::NotFile);
    }
    let opened = fs::File::open(&real).map_err(SnapFail::Io)?;
    let meta = opened.metadata().map_err(SnapFail::Io)?;
    if meta.len() > MAX_CONFIG_BYTES {
        return Err(SnapFail::Unsure(format!("설정 파일({})이 너무 커서({}바이트) 읽지 않았습니다", real.display(), meta.len())));
    }
    let bytes = match read_limited(&opened, MAX_CONFIG_BYTES) {
        Ok(bytes) => bytes,
        Err(ReadFail::Io(error)) => return Err(SnapFail::Io(error)),
        Err(ReadFail::TooBig) => return Err(SnapFail::Unsure(format!("설정 파일({})이 읽는 도중 상한({MAX_CONFIG_BYTES}바이트)을 넘어 읽지 않았습니다", real.display()))),
    };
    let text = String::from_utf8(bytes).map_err(|_| SnapFail::Unsure(format!("설정 파일({})에 UTF-8이 아닌 바이트가 있어 Node와 같은 글자로 읽는다고 확신할 수 없습니다", real.display())))?;
    let after = opened.metadata().map_err(SnapFail::Io)?;
    Ok(Snapshot { real, text, mtime: (after.mtime(), after.mtime_nsec()), size: after.len(), ino: after.ino(), dev: after.dev(), mode: after.mode() & 0o7777 })
}

fn same(a: &Snapshot, b: &Snapshot) -> bool {
    a.real == b.real && a.text == b.text && a.mtime == b.mtime && a.size == b.size && a.ino == b.ino && a.dev == b.dev
}

/// 정규식 `/\n([ \t]+)"/`의 첫 일치에서 공백·탭 묶음
fn find_indent(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(found) = text[at..].find('\n') {
        let start = at + found + 1;
        let mut end = start;
        while end < bytes.len() && (bytes[end] == b' ' || bytes[end] == b'\t') {
            end += 1;
        }
        if end > start && end < bytes.len() && bytes[end] == b'"' {
            return Some(&text[start..end]);
        }
        at = start;
    }
    None
}

/// 원본의 들여쓰기·줄바꿈·끝 줄바꿈 꼴로 다시 쓰는 함수(`serializerFor`). 한 줄 파일이면 한 줄로 쓴다. 들여쓰기는 `JSON.stringify`처럼 앞 10글자까지만 쓴다
struct Serializer {
    crlf: bool,
    indent: Option<String>,
    trailing: bool,
}

fn serializer_for(text: &str) -> Serializer {
    let indent = text.contains('\n').then(|| find_indent(text).unwrap_or("  ").chars().take(10).collect::<String>());
    Serializer { crlf: text.contains("\r\n"), indent, trailing: text.ends_with('\n') }
}

impl Serializer {
    /// 다시 쓴 글. 글이 `limit`바이트를 넘으면 그 자리에서 멈추고 None이다(끝까지 만들지 않는다).
    /// 깊이 깊은 배열에 원소가 많으면 들여쓰기 때문에 다시 쓴 글이 원본의 수천 배가 되어 메모리가 바닥난다(Rust는 할당 실패에 프로세스가 죽는다. Node는 `RangeError`로 거절한다)
    fn apply_within(&self, value: &JsValue, limit: usize) -> Option<String> {
        let mut body = String::new();
        if !write_value(value, self.indent.as_deref(), 0, limit, &mut body) {
            return None;
        }
        if self.crlf {
            // 줄바꿈마다 한 바이트가 는다: 바꾸기 전에 본다
            if body.len().saturating_add(body.bytes().filter(|byte| *byte == b'\n').count()) > limit {
                return None;
            }
            body = body.replace('\n', "\r\n");
        }
        if self.trailing {
            body.push_str(if self.crlf { "\r\n" } else { "\n" });
        }
        (body.len() <= limit).then_some(body)
    }
}

/// 같은 값의 토큰 열인지 보는 JSON 토큰(Node `sameJsonTokens`와 같은 규칙, ADR-370). 문자열은 UTF-16 코드 단위로 푼 값이다(외톨이 서로게이트 이스케이프까지 `JSON.parse`가 읽는 값과 같다)
#[derive(PartialEq)]
enum Token<'a> {
    Punct(u8),
    Str(Vec<u16>),
    /// 숫자·true·false·null의 원문 글자
    Word(&'a str),
}

fn is_json_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

fn is_json_punct(byte: u8) -> bool {
    matches!(byte, b'{' | b'}' | b'[' | b']' | b':' | b',')
}

/// `true`·`false`·`null`·JSON 숫자 문법(`-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`)
fn json_word_ok(word: &str) -> bool {
    if matches!(word, "true" | "false" | "null") {
        return true;
    }
    let bytes = word.as_bytes();
    let digits = |at: &mut usize| -> usize {
        let start = *at;
        while *at < bytes.len() && bytes[*at].is_ascii_digit() {
            *at += 1;
        }
        *at - start
    };
    let mut at = usize::from(bytes.first() == Some(&b'-'));
    match bytes.get(at) {
        Some(b'0') => at += 1,
        Some(b'1'..=b'9') => {
            digits(&mut at);
        }
        _ => return false,
    }
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        if digits(&mut at) == 0 {
            return false;
        }
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        if digits(&mut at) == 0 {
            return false;
        }
    }
    at == bytes.len()
}

/// `at`부터 다음 토큰. 끝이면 `Ok(None)`, 읽을 수 없는 글자면 `Err`
fn next_token<'a>(text: &'a str, at: &mut usize) -> Result<Option<Token<'a>>, ()> {
    let bytes = text.as_bytes();
    while *at < bytes.len() && is_json_space(bytes[*at]) {
        *at += 1;
    }
    let Some(&first) = bytes.get(*at) else { return Ok(None) };
    if is_json_punct(first) {
        *at += 1;
        return Ok(Some(Token::Punct(first)));
    }
    if first == b'"' {
        let mut units: Vec<u16> = Vec::new();
        let mut chars = text[*at + 1..].char_indices();
        loop {
            let (offset, c) = chars.next().ok_or(())?;
            match c {
                '"' => {
                    *at += 1 + offset + 1;
                    return Ok(Some(Token::Str(units)));
                }
                '\\' => {
                    let (_, escape) = chars.next().ok_or(())?;
                    match escape {
                        '"' | '\\' | '/' => units.push(escape as u16),
                        'b' => units.push(0x08),
                        'f' => units.push(0x0c),
                        'n' => units.push(0x0a),
                        'r' => units.push(0x0d),
                        't' => units.push(0x09),
                        'u' => {
                            let mut unit: u16 = 0;
                            for _ in 0..4 {
                                let (_, digit) = chars.next().ok_or(())?;
                                unit = unit * 16 + digit.to_digit(16).ok_or(())? as u16;
                            }
                            units.push(unit);
                        }
                        _ => return Err(()),
                    }
                }
                c if (c as u32) < 0x20 => return Err(()),
                c => {
                    let mut buf = [0u16; 2];
                    units.extend_from_slice(c.encode_utf16(&mut buf));
                }
            }
        }
    }
    let start = *at;
    let mut end = start;
    while end < bytes.len() && !is_json_space(bytes[end]) && !is_json_punct(bytes[end]) && bytes[end] != b'"' {
        end += 1;
    }
    *at = end;
    let word = &text[start..end];
    if json_word_ok(word) {
        Ok(Some(Token::Word(word)))
    } else {
        Err(())
    }
}

/// 두 JSON 글이 같은 값의 같은 토큰 열인가(Node `sameJsonTokens`). 구조 토큰과 순서, 문자열(키 포함)은 풀어 낸 값, 숫자·true·false·null은 원문 글자가 같아야 한다.
/// 공백과 이스케이프 꼴은 보지 않는다. 읽지 못하는 글자가 있으면 다르다고 본다(**여는 쪽**이라 모르면 거절). 길이에 비례하는 한 번 훑기이고 재귀가 없다
pub(crate) fn same_tokens(original: &str, rewritten: &str) -> bool {
    if original == rewritten {
        return true;
    }
    let (mut a, mut b) = (0, 0);
    loop {
        match (next_token(original, &mut a), next_token(rewritten, &mut b)) {
            (Ok(None), Ok(None)) => return true,
            (Ok(Some(left)), Ok(Some(right))) if left == right => {}
            _ => return false,
        }
    }
}

/// `JSON.stringify(값, null, gap)`. 객체의 순서는 JS의 순서(정수 꼴 키가 먼저)다. 문자열은 `json_out`과 같은 글자(짝 없는 서로게이트는 `\ud800` 꼴)다
/// 글이 `limit`바이트를 넘으면 false를 돌려주고 멈춘다(부르는 쪽은 그 글을 쓰지 않는다)
fn write_value(value: &JsValue, gap: Option<&str>, depth: usize, limit: usize, out: &mut String) -> bool {
    // 들여쓰기를 붙이기 전에 상한을 본다. 넘으면 붙이지 않고 false다(줄인 글을 만들지 않는다: 줄인 글이 우연히 원본과 같아지면 안 된다)
    let pad = |n: usize, out: &mut String| -> bool {
        let Some(gap) = gap else { return true };
        if out.len().saturating_add(1).saturating_add(gap.len().saturating_mul(n)) > limit {
            return false;
        }
        out.push('\n');
        out.push_str(&gap.repeat(n));
        true
    };
    if out.len() > limit {
        return false;
    }
    match value {
        JsValue::Null => out.push_str("null"),
        JsValue::Bool(on) => out.push_str(if *on { "true" } else { "false" }),
        JsValue::Num(n) if n.is_finite() => out.push_str(&js::number_to_string(*n)),
        JsValue::Num(_) => out.push_str("null"),
        JsValue::Str(text) => json_out::write_str(text, out),
        JsValue::Arr(items) if items.is_empty() => out.push_str("[]"),
        JsValue::Arr(items) => {
            out.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                if !pad(depth + 1, out) || !write_value(item, gap, depth + 1, limit, out) {
                    return false;
                }
            }
            if !pad(depth, out) {
                return false;
            }
            out.push(']');
        }
        JsValue::Obj(object) if object.entries().is_empty() => out.push_str("{}"),
        JsValue::Obj(object) => {
            out.push('{');
            for (at, (key, item)) in object.entries_js_order().into_iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                if !pad(depth + 1, out) {
                    return false;
                }
                json_out::write_str(key, out);
                out.push(':');
                if gap.is_some() {
                    out.push(' ');
                }
                if !write_value(item, gap, depth + 1, limit, out) {
                    return false;
                }
            }
            if !pad(depth, out) {
                return false;
            }
            out.push('}');
        }
    }
    out.len() <= limit
}

/// 같은 설정 파일을 동시에 고치지 않게 한 줄로 세운다(프로세스 안, Node의 `exclusive`). 다른 프로세스(claude)와는 `rewrite`의 점검이 맡는다.
/// 한 호출이 패닉으로 끝나도 다음 호출이 막히지 않게 중독된 잠금을 그대로 쓴다(잠금이 지키는 것은 파일이지 메모리가 아니다)
static QUEUE: Mutex<()> = Mutex::new(());

fn exclusive<T>(work: impl FnOnce() -> T) -> T {
    let _turn = QUEUE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    work()
}

fn random_hex() -> Result<String, String> {
    use std::io::Read;
    let mut bytes = [0u8; 4];
    fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes)).map_err(|error| format!("임시 파일 이름을 만들지 못했습니다: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// 설정 파일을 읽고 `mutate`로 고쳐 바꿔치기한다(`rewriteConfig`). `mutate`가 None을 돌려주면 바꿀 것이 없다. 다시 써도 우리가 바꾸지 않은 값이 달라지는 파일
/// (원본과 다시 쓴 글이 같은 값의 토큰 열이 아니면)은 쓰지 않는다. 이스케이프 꼴과 공백은 값이 아니다(ADR-370).
/// 막는 쪽/여는 쪽: 쓰기는 **여는 쪽**이다. 확신 못 하면 쓰지 않는다(`Refused`·`Unknown`). 임시 파일은 이 호출이 만든 것만 지운다
fn rewrite(file: &Shown, options: &Options, mutate: &mut dyn FnMut(&mut JsObject) -> Option<Vec<Undo>>) -> TrustWrite {
    let shown = file.0.display();
    for _ in 0..options.max_attempts {
        let before = match read_snapshot(&file.0) {
            Ok(snapshot) => snapshot,
            Err(SnapFail::Io(error)) => {
                return TrustWrite::Refused { reason: format!("claude 설정 파일({shown})을 읽지 못했습니다(없으면 만들지 않습니다): {error}"), missing: error.kind() == std::io::ErrorKind::NotFound };
            }
            Err(SnapFail::NotFile) => return TrustWrite::Refused { reason: format!("claude 설정 파일({shown})을 읽지 못했습니다(없으면 만들지 않습니다): 설정 파일이 일반 파일이 아닙니다"), missing: false },
            Err(SnapFail::Unsure(reason)) => return TrustWrite::Unknown { reason },
        };
        let mut config = match js_json::parse_lone_encoded(&before.text) {
            Ok(config) => config,
            Err(LoneParseError::Invalid) => return TrustWrite::Refused { reason: format!("claude 설정 파일({shown})이 올바른 JSON이 아니라 고치지 않았습니다: JSON을 읽지 못했습니다"), missing: false },
            Err(LoneParseError::TooDeep) => return TrustWrite::Unknown { reason: format!("claude 설정 파일({shown})이 이 엔진이 읽는 깊이를 넘어 Node와 같게 읽는다고 확신할 수 없습니다") },
        };
        if !matches!(config, JsValue::Obj(_)) {
            return TrustWrite::Refused { reason: format!("claude 설정 파일({shown})의 최상위가 객체가 아니라 고치지 않았습니다"), missing: false };
        }
        let serializer = serializer_for(&before.text);
        // 우리가 바꾸지 않은 값이 그대로인가: 공백 없이 다시 쓴 글(같은 값이면 원본보다 길 수 없다: 넘으면 끝까지 만들지 않고 거절한다)을 같은 값의 토큰 열로 견준다(ADR-370)
        let compact = Serializer { crlf: false, indent: None, trailing: false };
        if !compact.apply_within(&config, before.text.len()).is_some_and(|text| same_tokens(&before.text, &text)) {
            return TrustWrite::Refused { reason: format!("claude 설정 파일({shown})을 같은 꼴로 다시 쓸 수 없어(숫자 정밀도·들여쓰기·이스케이프 등) 다른 값이 바뀔 수 있어 고치지 않았습니다"), missing: false };
        }
        let JsValue::Obj(root) = &mut config else { unreachable!("위에서 객체임을 확인했다") };
        let undo = match root.get_mut("projects") {
            Some(JsValue::Obj(projects)) => mutate(projects),
            Some(_) => return TrustWrite::Refused { reason: format!("claude 설정 파일({shown})의 projects가 객체가 아니라 고치지 않았습니다"), missing: false },
            None => {
                let mut projects = JsObject::new();
                let undo = mutate(&mut projects);
                if undo.is_some() {
                    root.set("projects", JsValue::Obj(projects));
                }
                undo
            }
        };
        let Some(undo) = undo else { return TrustWrite::Done { changed: false, undo: Vec::new() } };
        // 고친 글은 원본에 항목 몇 개가 는 것이다. 상한(읽는 상한의 두 배)을 넘으면 쓰지 않는다
        let Some(rewritten) = serializer.apply_within(&config, (MAX_CONFIG_BYTES as usize).saturating_mul(2)) else {
            return TrustWrite::Refused { reason: format!("claude 설정 파일({shown})을 고친 글이 너무 커서 쓰지 않았습니다"), missing: false };
        };

        let suffix = match options.temp_suffix {
            Some(suffix) => suffix.to_owned(),
            None => match random_hex() {
                Ok(suffix) => suffix,
                Err(reason) => return TrustWrite::Refused { reason: format!("claude 설정 파일({shown})을 쓰지 못했습니다: {reason}"), missing: false },
            },
        };
        let name = before.real.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let temp = before.real.with_file_name(format!("{name}.b-studio-{}-{suffix}.tmp", std::process::id()));
        // 이 호출이 만든 임시 파일만 지운다(배타 생성이 실패한 자리는 남의 것이다)
        let mut created = false;
        let outcome: Result<bool, std::io::Error> = (|| {
            let mut out = fs::OpenOptions::new().write(true).create_new(true).mode(before.mode).open(&temp)?;
            created = true;
            out.write_all(rewritten.as_bytes())?;
            out.set_permissions(fs::Permissions::from_mode(before.mode))?;
            out.sync_all()?;
            drop(out);
            if let Some(hook) = options.before_commit {
                hook();
            }
            let Ok(now) = read_snapshot(&file.0) else { return Ok(false) };
            if !same(&before, &now) {
                return Ok(false);
            }
            fs::rename(&temp, &before.real)?;
            Ok(true)
        })();
        match outcome {
            Ok(true) => return TrustWrite::Done { changed: true, undo },
            Ok(false) => {
                let _ = fs::remove_file(&temp);
            }
            Err(error) => {
                if created {
                    let _ = fs::remove_file(&temp);
                }
                return TrustWrite::Refused { reason: format!("claude 설정 파일({shown})을 쓰지 못했습니다: {error}"), missing: false };
            }
        }
    }
    TrustWrite::Refused { reason: format!("claude 설정 파일({shown})이 계속 바뀌어({}번 다시 읽음) 쓰지 않았습니다", options.max_attempts), missing: false }
}

/// `rewrite`에 넘기는 설정 파일 경로(보이는 글자와 읽는 자리가 같다)
struct Shown(PathBuf);

fn accepted(entry: &JsObject) -> bool {
    matches!(entry.get(FIELD), Some(JsValue::Bool(true)))
}

// ── 적기 ───────────────────────────────────────────────────────────

/// 세션 폴더를 믿는 폴더로 적는다(`trustSessionFolder`). 던지지 않는다: 쓰지 않았으면 사유를 돌려주고 신뢰 창이 뜨게 둔다.
/// 막는 쪽/여는 쪽: **여는 쪽**. 세션 폴더 루트 안의 실제 폴더(링크 아님)만, 파일이 이상하면 쓰지 않는다
pub fn trust_session_folder(file: &Path, folder: &str, sessions_root: &str, options: &Options) -> TrustWrite {
    let key = match trusted_key(folder, sessions_root) {
        Ok(key) => key,
        Err(KeyFail::Refuse(reason)) => return TrustWrite::Refused { reason, missing: false },
        Err(KeyFail::Unknown(reason)) => return TrustWrite::Unknown { reason },
    };
    let file = Shown(file.to_path_buf());
    exclusive(|| {
        rewrite(&file, options, &mut |projects| {
            let before = projects.get(&key).cloned();
            let after = match projects.get_mut(&key) {
                Some(JsValue::Obj(entry)) => {
                    if accepted(entry) {
                        return None;
                    }
                    entry.set(FIELD, JsValue::Bool(true));
                    JsValue::Obj(entry.clone())
                }
                _ => {
                    let mut entry = JsObject::new();
                    entry.set(FIELD, JsValue::Bool(true));
                    projects.set(&key, JsValue::Obj(entry.clone()));
                    JsValue::Obj(entry)
                }
            };
            Some(vec![Undo { key: key.clone(), before, after }])
        })
    })
}

// ── 거두기 ─────────────────────────────────────────────────────────

/// **이 호출이 적은 항목만** 거둔다. Node의 `untrustSessionFolders`는 세션 폴더 아래의 모든 키를 지우지만, 이쪽은 `Undo`로 받은 키만 본다.
/// 막는 쪽/여는 쪽: 믿음을 **줄이는** 쪽이다. 그래도 지우는 코드라 넓게 맞추지 않고 키를 글자 그대로 찾는다(대소문자·정규화를 접지 않는다).
/// 지금 값이 우리가 적은 값과 같으면 적기 전 값으로 되돌리고(없었으면 키를 지운다), 그 사이 다른 쪽이 항목을 고쳤으면 그 폴더의 믿음(`hasTrustDialogAccepted`)만 거둔다.
/// 키가 이미 없으면 아무것도 하지 않는다. 여러 번·동시에 불려도 같은 결과다
pub fn untrust_recorded(file: &Path, undo: &[Undo], options: &Options) -> TrustWrite {
    let file = Shown(file.to_path_buf());
    exclusive(|| {
        rewrite(&file, options, &mut |projects| {
            let mut changed = false;
            for item in undo {
                let Some(current) = projects.get(&item.key) else { continue };
                if *current == item.after {
                    match &item.before {
                        Some(before) => projects.set(&item.key, before.clone()),
                        None => projects.remove(&item.key),
                    }
                    changed = true;
                } else if let Some(JsValue::Obj(entry)) = projects.get_mut(&item.key) {
                    if accepted(entry) {
                        // 적기 전 항목에 이 필드가 있었으면(믿지 않는 값) 그 값으로, 없었으면 필드만 지운다
                        match item.before.as_ref().and_then(|before| match before {
                            JsValue::Obj(old) => old.get(FIELD).cloned(),
                            _ => None,
                        }) {
                            Some(old) => entry.set(FIELD, old),
                            None => entry.remove(FIELD),
                        }
                        changed = true;
                    }
                }
            }
            changed.then(Vec::new)
        })
    })
}

/// 세션 폴더와 그 아래의 신뢰 기록을 모두 지운다(`untrustSessionFolders`, #1936). Node와 **같은 키 집합**만 지운다:
/// 글자 경로(`path.resolve`)와, 세션 폴더 루트의 실제 경로 안에 있을 때의 실제 경로(폴더가 이미 없으면 루트의 실제 경로 아래 같은 이름)를 접두로 하고,
/// 키와 접두를 NFC + 소문자로 접어 "같거나 그 아래"(`k === prefix || k.startsWith(prefix + '/')`)인 키다. 루트 밖이거나 루트 자체면 아무것도 지우지 않는다.
/// 막는 쪽/여는 쪽: 믿음을 **줄이는** 쪽이다. 그래도 사용자 파일을 다시 쓰므로 `rewrite`가 같은 글자로 다시 쓴다고 확신할 때만 쓴다.
/// 이것보다 넓게 맞추는 확인(`trust::check`, NFKD 접기·루트 밖 실제 경로)은 부르는 쪽이 쓴 뒤에 다시 돌린다. 여기서 Node보다 넓게 지우지 않는 것은 사용자의 다른 폴더 기록을 지우지 않기 위해서다
pub fn untrust_session_folders(file: &Path, folder: &str, sessions_root: &str, options: &Options) -> TrustWrite {
    if folder.is_empty() || sessions_root.is_empty() {
        return TrustWrite::Refused { reason: "폴더 경로가 비어 있습니다".to_owned(), missing: false };
    }
    if !folder.starts_with('/') || !sessions_root.starts_with('/') {
        return TrustWrite::Unknown { reason: "폴더나 세션 폴더 루트가 상대 경로입니다: Node는 작업 폴더에 달려 있어 같은 폴더를 가리킨다고 확신할 수 없습니다".to_owned() };
    }
    let (lexical_root, lexical) = (auth::path_resolve(sessions_root, "/"), auth::path_resolve(folder, "/"));
    let Some(lexical_rel) = inside(&lexical_root, &lexical) else {
        return TrustWrite::Refused { reason: "세션 폴더 루트 밖의 경로라 신뢰 기록을 지우지 않았습니다".to_owned(), missing: false };
    };
    let mut prefixes = vec![lexical.clone()];
    if let Ok(real_root) = fs::canonicalize(&lexical_root) {
        let Some(real_root_text) = real_root.to_str() else {
            return TrustWrite::Unknown { reason: "세션 폴더 루트의 실제 경로가 UTF-8이 아니라 Node와 같은 글자로 맞출 수 없습니다".to_owned() };
        };
        match fs::canonicalize(&lexical) {
            Ok(real) => {
                let Some(real_text) = real.to_str() else {
                    return TrustWrite::Unknown { reason: "세션 폴더의 실제 경로가 UTF-8이 아니라 Node와 같은 글자로 맞출 수 없습니다".to_owned() };
                };
                if inside(real_root_text, real_text).is_some() {
                    prefixes.push(real_text.to_owned());
                }
            }
            // 폴더가 이미 없다: 루트의 실제 경로 아래 같은 이름도 본다
            Err(_) => prefixes.push(format!("{real_root_text}/{lexical_rel}")),
        }
    }
    let folded: Vec<String> = prefixes.iter().map(|prefix| super::trust::fold(prefix)).collect();
    let file = Shown(file.to_path_buf());
    exclusive(|| {
        rewrite(&file, options, &mut |projects| {
            let doomed: Vec<String> = projects
                .entries()
                .iter()
                .map(|(key, _)| key.clone())
                .filter(|key| {
                    let k = super::trust::fold(key);
                    folded.iter().any(|prefix| k == *prefix || k.strip_prefix(prefix.as_str()).is_some_and(|rest| rest.starts_with('/')))
                })
                .collect();
            for key in &doomed {
                projects.remove(key);
            }
            (!doomed.is_empty()).then(Vec::new)
        })
    })
}

// ── 원본을 믿었는가 ─────────────────────────────────────────────────

/// 사람이 CLI에서 원본 폴더를 이미 믿었는가(`sourceFolderTrusted`). 원본의 실제 경로나 그것을 담은 가장 가까운 git 저장소 루트의 키가 정확히(대소문자까지)
/// true여야 믿은 것이다. 저장소 바깥 상위 폴더의 신뢰는 세지 않는다.
/// 막는 쪽/여는 쪽: 이 판정이 true면 세션 폴더가 믿어지므로 **여는 쪽**이다. 그래서 좁게 맞춘다(정확히 일치, 정규화·접기 없음). 읽지 못하거나 모르면 "믿지 않음"이다.
/// Node와 다른 점: `.git`을 조회하다 "없음" 말고 오류가 나면 Node는 저장소가 아니라고 보고 더 바깥으로 올라가지만, 이쪽은 모른다고 답한다
pub fn source_folder_trusted(file: &Path, source_root: &str) -> SourceTrust {
    if !source_root.starts_with('/') {
        return SourceTrust::Unknown { reason: "원본 폴더가 상대 경로라 Node와 같은 폴더를 가리킨다고 확신할 수 없습니다".to_owned() };
    }
    let shown = file.display();
    let real = match fs::canonicalize(source_root) {
        Ok(real) => real,
        Err(error) => return SourceTrust::NotTrusted { reason: format!("원본 폴더를 확인하지 못해 신뢰를 적지 않았습니다: {error}"), missing: false, not_trusted: false },
    };
    let mut candidates = vec![real.clone()];
    let mut dir = real.clone();
    loop {
        match fs::symlink_metadata(dir.join(".git")) {
            Ok(_) => {
                if dir != real {
                    candidates.push(dir.clone());
                }
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ENOTDIR) => {}
            Err(error) => return SourceTrust::Unknown { reason: format!("원본 폴더의 .git을 조회하지 못해 저장소 루트를 정할 수 없습니다: {error}") },
        }
        match dir.parent() {
            Some(parent) => dir = parent.to_path_buf(),
            None => break,
        }
    }
    let unreadable = |error: String, missing: bool| SourceTrust::NotTrusted { reason: format!("claude 설정 파일({shown})을 읽지 못해 원본을 믿었는지 알 수 없습니다: {error}"), missing, not_trusted: false };
    let snapshot = match read_snapshot(file) {
        Ok(snapshot) => snapshot,
        Err(SnapFail::Io(error)) => return unreadable(error.to_string(), error.kind() == std::io::ErrorKind::NotFound),
        Err(SnapFail::NotFile) => return unreadable("설정 파일이 일반 파일이 아닙니다".to_owned(), false),
        Err(SnapFail::Unsure(reason)) => return SourceTrust::Unknown { reason },
    };
    let config = match js_json::parse_lone_encoded(&snapshot.text) {
        Ok(config) => config,
        Err(LoneParseError::Invalid) => return unreadable("JSON을 읽지 못했습니다".to_owned(), false),
        Err(LoneParseError::TooDeep) => return SourceTrust::Unknown { reason: format!("claude 설정 파일({shown})이 이 엔진이 읽는 깊이를 넘어 원본을 믿었는지 확신할 수 없습니다") },
    };
    let Some(projects) = config.prop("projects").and_then(|projects| match projects {
        JsValue::Obj(projects) => Some(projects),
        _ => None,
    }) else {
        return not_trusted();
    };
    for candidate in &candidates {
        let Some(key) = candidate.to_str() else {
            return SourceTrust::Unknown { reason: "원본의 실제 경로가 UTF-8이 아니라 키와 같은지 확신할 수 없습니다".to_owned() };
        };
        if matches!(projects.get(key), Some(JsValue::Obj(entry)) if accepted(entry)) {
            return SourceTrust::Trusted;
        }
    }
    not_trusted()
}

fn not_trusted() -> SourceTrust {
    SourceTrust::NotTrusted { reason: "원본 폴더를 claude에서 믿은 적이 없어 세션 폴더에도 신뢰를 적지 않았습니다(원본 폴더에서 claude를 한 번 띄워 믿으면 그 뒤 세션은 묻지 않습니다)".to_owned(), missing: false, not_trusted: true }
}

/// 세션 폴더의 실행 설정 파일이 원본과 달라졌는가(`execSurfaceChange`). 세션 폴더에 있는 파일은 원본에 같은 바이트로 있어야 하고(원본에만 있는 파일은 괜찮다),
/// 링크나 일반 파일이 아닌 것은 달라진 것으로 본다.
/// 막는 쪽/여는 쪽: "같다"가 쓰기를 여는 쪽이라 **좁게** 본다. Node는 조회(`lstat`) 오류를 모두 "없음"으로 세지만(권한 오류도), 이쪽은 "없음"(파일 없음·위 폴더가 폴더가 아님)만 없는 것으로
/// 세고 나머지 오류는 달라진 것으로 센다. 상한을 넘는 파일은 모른다
pub fn exec_surface_change(work: &Path, source: &Path) -> ExecSurface {
    const MAX: u64 = MAX_CONFIG_BYTES;
    for name in EXEC_SURFACE {
        let mine_path = work.join(name);
        let info = match fs::symlink_metadata(&mine_path) {
            Ok(info) => info,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ENOTDIR) => continue,
            Err(_) => return ExecSurface::Changed(name.to_owned()),
        };
        if !info.is_file() {
            return ExecSurface::Changed(name.to_owned());
        }
        // 파일까지 가는 길의 폴더가 링크면(작업 폴더의 `.claude`가 다른 곳을 가리킴) 지금 같은 바이트여도 링크 너머가 나중에 바뀔 수 있다: 달라진 것으로 본다(Node는 따라간다)
        let mut dir = work.to_path_buf();
        let parts: Vec<&str> = name.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            dir.push(part);
            match fs::symlink_metadata(&dir) {
                Ok(meta) if meta.is_dir() => {}
                _ => return ExecSurface::Changed(name.to_owned()),
            }
        }
        let read = |path: &Path| -> Result<Vec<u8>, ReadFail> {
            let opened = fs::File::open(path).map_err(ReadFail::Io)?;
            if opened.metadata().map_err(ReadFail::Io)?.len() > MAX {
                return Err(ReadFail::TooBig);
            }
            read_limited(&opened, MAX)
        };
        let mine = match read(&mine_path) {
            Ok(bytes) => bytes,
            Err(ReadFail::Io(error)) => return ExecSurface::Unreadable(format!("{}을 읽지 못했습니다: {error}", mine_path.display())),
            Err(ReadFail::TooBig) => return ExecSurface::Unknown(format!("{name}이 너무 커서 원본과 견주지 않았습니다")),
        };
        // 원본 쪽이 일반 파일이 아니면(파이프를 열면 멈춘다) 읽지 않고 달라진 것으로 본다. 링크는 따라가 본다(원본은 사람의 폴더다)
        let theirs_path = source.join(name);
        if !fs::metadata(&theirs_path).map(|meta| meta.is_file()).unwrap_or(false) {
            return ExecSurface::Changed(name.to_owned());
        }
        match read(&theirs_path) {
            Ok(theirs) if theirs == mine => {}
            Ok(_) | Err(ReadFail::Io(_)) => return ExecSurface::Changed(name.to_owned()),
            Err(ReadFail::TooBig) => return ExecSurface::Unknown(format!("원본의 {name}이 너무 커서 견주지 않았습니다")),
        }
    }
    ExecSurface::Same
}

enum ReadFail {
    Io(std::io::Error),
    TooBig,
}

/// 상한 + 1바이트까지만 읽고 넘으면 `TooBig`(크기를 본 뒤 파일이 커져도 상한을 넘겨 읽지 않는다). 읽기 오류는 `Io`로 따로 돌려준다
fn read_limited(opened: impl std::io::Read, max: u64) -> Result<Vec<u8>, ReadFail> {
    use std::io::Read;
    let mut bytes = Vec::new();
    opened.take(max.saturating_add(1)).read_to_end(&mut bytes).map_err(ReadFail::Io)?;
    if bytes.len() as u64 > max {
        return Err(ReadFail::TooBig);
    }
    Ok(bytes)
}

// ── 쓰기 흐름 ───────────────────────────────────────────────────────

fn notice_failed(reason: &str) -> String {
    format!("claude의 폴더 신뢰를 적지 못했습니다. 터미널에서 claude가 폴더 신뢰를 물으면 직접 고르세요 ({reason})")
}

fn not_recorded(reason: String, notice: Option<String>, undo: Vec<Undo>) -> RecordOutcome {
    RecordOutcome { folder_trust: Some(FolderTrustState::NotRecorded { reason }), notice, undo, unknown: None }
}

fn unknown_outcome(reason: String, undo: Vec<Undo>) -> RecordOutcome {
    RecordOutcome { folder_trust: None, notice: None, undo, unknown: Some(reason) }
}

fn config_dir(account: &Account) -> Option<&str> {
    match account {
        Account::ConfigDir(dir) => Some(dir),
        _ => None,
    }
}

/// 복사 모드 세션 폴더를 믿는 폴더로 적는 일의 판단과 실행(`recordFolderTrust`). 순서는 Node와 같다: 터미널 판정 → 이어받은 세션 → 계정 →
/// 짝마다 원본을 믿었는지(하나라도 아니면 아무것도 쓰지 않는다) → 짝마다 실행 설정 파일이 원본과 같은지 → 짝마다 적기(하나가 실패해도 나머지를 시도한다).
/// 막는 쪽/여는 쪽: **여는 쪽**이다. 모든 확인을 지나야 쓰고, 어느 확인이든 모르면 쓰지 않는다. 쓰다가 모르게 되면 이 호출이 쓴 것을 되돌린다
pub fn record_folder_trust(request: &RecordRequest, options: &Options) -> RecordOutcome {
    let gate = request.gate;
    if !gate.terminal_allowed || !gate.mode_host || !gate.cli_is_claude || gate.self_agent {
        return RecordOutcome { folder_trust: None, notice: None, undo: Vec::new(), unknown: None };
    }
    // 다른 세션에서 이어받은 세션의 내용에는 에이전트가 쓴 것이 섞여 있다: 적지 않는다(신뢰 창이 뜬다)
    if request.seeded {
        return not_recorded("다른 세션에서 이어받은 세션이라(에이전트가 쓴 내용이 섞여 있다) 폴더 신뢰를 적지 않았습니다".to_owned(), None, Vec::new());
    }
    if let Account::Failed(message) = &request.account {
        return not_recorded(message.clone(), Some(notice_failed(message)), Vec::new());
    }
    let file = match claude_config_file_in(config_dir(&request.account), request.env) {
        Ok(file) => file,
        Err(reason) => return unknown_outcome(reason, Vec::new()),
    };
    // 같은 작업 폴더가 두 번 나오면 자리는 처음 것, 원본은 나중 것(`new Map(...)`)
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for (work, original) in request.pairs {
        match pairs.iter_mut().find(|(known, _)| known == work) {
            Some(slot) => slot.1 = original,
            None => pairs.push((work, original)),
        }
    }
    if pairs.is_empty() {
        return unknown_outcome("적을 폴더 짝이 없습니다".to_owned(), Vec::new());
    }
    // 원본이 세션 저장소 안(다른 세션의 작업 폴더)이면 그 폴더의 믿음은 사람이 아니라 이 모듈이 적은 것일 수 있다: 믿음을 이어 주지 않는다.
    // Node는 이어 준다. 같게 하지 않고 모른다고 답한다(만들기를 닫는다). 실제 경로를 풀지 못한 원본은 아래 판정이 "믿지 않음"으로 다룬다
    if let Ok(root) = fs::canonicalize(request.sessions_root) {
        for (_, original) in &pairs {
            if fs::canonicalize(original).is_ok_and(|real| real.starts_with(&root)) {
                return unknown_outcome("원본 폴더가 세션 저장소 안에 있어 사람이 믿은 폴더인지 확신할 수 없습니다".to_owned(), Vec::new());
            }
        }
    }
    for (_, original) in &pairs {
        match source_folder_trusted(&file, original) {
            SourceTrust::Trusted => {}
            SourceTrust::NotTrusted { reason, missing, not_trusted } => {
                let notice = (!missing && !not_trusted).then(|| notice_failed(&reason));
                return not_recorded(reason, notice, Vec::new());
            }
            SourceTrust::Unknown { reason } => return unknown_outcome(reason, Vec::new()),
        }
    }
    for (folder, original) in &pairs {
        match exec_surface_change(Path::new(folder), Path::new(original)) {
            ExecSurface::Same => {}
            ExecSurface::Changed(name) => {
                let reason = format!("세션 폴더의 {name}이(가) 원본과 달라 신뢰를 적지 않았습니다");
                let notice = format!("claude의 폴더 신뢰를 적지 않았습니다. 터미널에서 claude가 폴더 신뢰를 물으면 확인하고 고르세요 ({reason})");
                return not_recorded(reason, Some(notice), Vec::new());
            }
            ExecSurface::Unreadable(reason) => return not_recorded(reason.clone(), Some(notice_failed(&reason)), Vec::new()),
            ExecSurface::Unknown(reason) => return unknown_outcome(reason, Vec::new()),
        }
    }
    let mut written: Vec<Undo> = Vec::new();
    let mut failure: Option<(String, bool)> = None;
    for (folder, _) in &pairs {
        match trust_session_folder(&file, folder, request.sessions_root, options) {
            TrustWrite::Done { undo, .. } => written.extend(undo),
            TrustWrite::Refused { reason, missing } => {
                failure.get_or_insert((reason, missing));
            }
            TrustWrite::Unknown { reason } => {
                // 쓰다 모르게 됐다: 이 호출이 쓴 것을 되돌린다. 되돌리지 못하면 목록을 남긴다
                let rest = if written.is_empty() || matches!(untrust_recorded(&file, &written, options), TrustWrite::Done { .. }) { Vec::new() } else { written };
                return unknown_outcome(reason, rest);
            }
        }
    }
    match failure {
        None => RecordOutcome { folder_trust: Some(FolderTrustState::Recorded), notice: None, undo: written, unknown: None },
        Some((reason, missing)) => {
            // 설정 파일이 아예 없으면(claude를 한 번도 쓰지 않은 계정) 알림은 내지 않는다
            let notice = (!missing).then(|| notice_failed(&reason));
            not_recorded(reason, notice, written)
        }
    }
}

/// 만들다 실패했을 때 이 호출이 적은 신뢰를 거두는 일의 판단과 실행(`forgetFolderTrust`). 내 폴더 세션이면 아무것도 하지 않는다.
/// 막는 쪽/여는 쪽: 믿음을 줄이는 쪽이다. **이 호출이 적은 것만** 거둔다(Node는 세션 폴더 아래 모든 키를 지운다 — 새로 만든 폴더라 같은 경우가 대부분이고, 다른 경우는 ADR-262에 적었다).
/// 거둘 것이 없으면 설정 파일을 열지도 않는다. 던지지 않는다: 못 거두면 `console.error`로 남길 줄을 돌려준다(설정 파일이 없으면 줄도 없다)
pub fn forget_folder_trust(env: &Env, account: &Account, workspace_local: bool, undo: &[Undo], options: &Options) -> ForgetOutcome {
    let mut outcome = ForgetOutcome { logs: Vec::new(), unknown: None };
    if workspace_local || undo.is_empty() {
        return outcome;
    }
    let line = |reason: &str| format!("[jangseung] 폴더 신뢰 기록을 지우지 못했습니다: {reason}");
    if let Account::Failed(message) = account {
        outcome.logs.push(line(message));
        return outcome;
    }
    let file = match claude_config_file_in(config_dir(account), env) {
        Ok(file) => file,
        Err(reason) => {
            outcome.logs.push(line(&reason));
            outcome.unknown = Some(reason);
            return outcome;
        }
    };
    match untrust_recorded(&file, undo, options) {
        TrustWrite::Done { .. } | TrustWrite::Refused { missing: true, .. } => {}
        TrustWrite::Refused { reason, .. } => outcome.logs.push(line(&reason)),
        TrustWrite::Unknown { reason } => {
            outcome.logs.push(line(&reason));
            outcome.unknown = Some(reason);
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 토큰_견주기는_이스케이프_꼴과_공백을_값으로_보지_않는다() {
        assert!(same_tokens("{\"a\":\"\\u2014 \\/ \\u00E9\"}", "{ \"a\" : \"— / é\" }"));
        assert!(same_tokens("[\"\\uD83D\\uDE00\"]", "[\"😀\"]"));
        assert!(same_tokens("{\"\\u0061\":1}", "{\"a\":1}"));
        // 외톨이 서로게이트도 코드 단위가 같으면 같다
        assert!(same_tokens("[\"\\ud800x\\uDC00\"]", "[\"\\uD800x\\udc00\"]"));
        assert!(same_tokens("\n\t{ }\r\n", "{}"));
    }

    #[test]
    fn 토큰_견주기는_숫자_글자가_다르면_다르다고_본다() {
        for (a, b) in [("1.0", "1"), ("1e5", "100000"), ("1E5", "1e5"), ("-0", "0"), ("12345678901234567890", "12345678901234567000"), ("0.10", "0.1")] {
            assert!(!same_tokens(&format!("[{a}]"), &format!("[{b}]")), "{a} {b}");
        }
        assert!(same_tokens("[1.5e+21,-2]", "[ 1.5e+21 , -2 ]"));
    }

    #[test]
    fn 토큰_견주기는_구조_순서_끝_읽지_못하는_글자가_다르면_다르다고_본다() {
        assert!(!same_tokens("{\"a\":1,\"b\":2}", "{\"b\":2,\"a\":1}"));
        assert!(!same_tokens("{\"a\":1,\"a\":2}", "{\"a\":2}"));
        assert!(!same_tokens("{\"a\":1}", "{\"a\":\"1\"}"));
        assert!(!same_tokens("[true]", "[false]"));
        assert!(!same_tokens("[null]", "[\"null\"]"));
        // 한쪽이 먼저 끝나면 다르다(토큰 열 끝도 본다)
        assert!(!same_tokens("[1]", "[1] 2"));
        assert!(!same_tokens("[1] 2", "[1]"));
        assert!(!same_tokens("{\"a\":\"\\u2014\"", "{\"a\":\"—\"}"));
        // 읽지 못하는 글자(잘린 문자열, 잘못된 이스케이프, 제어 글자, 문법 밖 낱말)는 같은 글이어도 같다고 하지 않는다
        for bad in ["[\"abc", "[\"\\x\"]", "[\"\\u12\"]", "[\"a\tb\"]", "[tru]", "[01]", "[1.]", "[+1]", "\u{feff}[1]"] {
            assert!(!same_tokens(bad, &format!("{bad} ")), "{bad}");
        }
    }

    #[test]
    fn 토큰_견주기는_긴_글도_한_번_훑는다() {
        let big = format!("[{}]", "\"\\u2014\",".repeat(200_000) + "0");
        let raw = format!("[{}]", "\"—\",".repeat(200_000) + "0");
        assert!(same_tokens(&big, &raw));
    }

    #[test]
    fn 들여쓰기는_첫_줄바꿈_뒤_공백과_탭_묶음이고_없으면_두_칸이다() {
        assert_eq!(find_indent("{\n    \"a\": 1\n}"), Some("    "));
        assert_eq!(find_indent("{\n\t\"a\": 1\n}"), Some("\t"));
        assert_eq!(find_indent("{\n \t\"a\": 1\n}"), Some(" \t"));
        // 첫 일치는 따옴표가 바로 따라오는 줄이다
        assert_eq!(find_indent("[\n  1,\n   \"x\"\n]"), Some("   "));
        assert_eq!(find_indent("{}\n"), None);
        assert_eq!(serializer_for("{}\n").indent.as_deref(), Some("  "));
        assert_eq!(serializer_for("{}").indent, None);
        assert_eq!(serializer_for(&format!("{{\n{}\"a\":1}}", " ".repeat(11))).indent.as_deref().map(str::len), Some(10));
    }

    /// 상한 + 1바이트에서 멈춘다: 100만 바이트짜리 원본에서 11바이트만 읽는다(결과만 보면 다 읽고 나서 막아도 같다)
    #[test]
    fn 읽는_양은_상한에서_멈춘다() {
        struct Counting<'a>(std::io::Cursor<Vec<u8>>, &'a std::cell::Cell<u64>);
        impl std::io::Read for Counting<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.read(buf)?;
                self.1.set(self.1.get() + n as u64);
                Ok(n)
            }
        }
        let served = std::cell::Cell::new(0);
        assert!(matches!(read_limited(Counting(std::io::Cursor::new(vec![b'x'; 1_000_000]), &served), 10), Err(ReadFail::TooBig)));
        assert_eq!(served.get(), 11);
        assert_eq!(read_limited(std::io::Cursor::new(vec![b'x'; 10]), 10).ok().map(|b| b.len()), Some(10));
    }

    #[test]
    fn 다시_쓰기는_상한을_넘는_순간_멈춘다() {
        // 깊이 깊은 배열에 원소가 많으면 들여쓰기 때문에 다시 쓴 글이 원본의 수천 배가 된다. 원본 길이를 넘으면 이미 같은 글이 아니므로 거기서 멈춘다
        let depth = 1500;
        let text = format!("{}{}{}\n", "[".repeat(depth), vec!["1"; 4000].join(","), "]".repeat(depth));
        let value = js_json::parse_lone_encoded(&text).ok().unwrap();
        let serializer = serializer_for(&text);
        assert_eq!(serializer.apply_within(&value, text.len()), None);
        // 상한 안이면 그대로 쓴다
        let small = "{\n  \"a\": [\n    1\n  ]\n}\n";
        let value = js_json::parse_lone_encoded(small).ok().unwrap();
        assert_eq!(serializer_for(small).apply_within(&value, small.len()).as_deref(), Some(small));
        assert_eq!(serializer_for(small).apply_within(&value, small.len() - 1), None);
    }

    #[test]
    fn 접두_맞추기는_구분자_경계로_본다() {
        assert_eq!(inside("/a/b", "/a/b/c").as_deref(), Some("c"));
        assert_eq!(inside("/a/b", "/a/b"), None);
        assert_eq!(inside("/a/b", "/a/bc"), None);
        assert_eq!(inside("/a/b", "/a"), None);
        assert_eq!(inside("/", "/x/y").as_deref(), Some("x/y"));
        assert_eq!(inside("/", "/"), None);
    }
}
