//! 터미널 CLI가 지금 하는 일(`apps/studio/lib/server/terminal-activity.ts`, #920·ADR-189, ADR-341). 훅 입력에서 desk 카드에 보일 것만 모은다:
//! `now`(지금 쓰는 도구와 대상)·`todos`·`context`·`usage`·`lastMessage`·`subagents`·`workingSince`·`lastAt`·`turnDenied`·`model`·`modelChange`.
//!
//! **화면용이다. 막는 쪽도 여는 쪽도 아니다.** 게이트·한도·실행 판정은 이 기록을 읽지 않는다. 값은 바깥(CLI)에서 온 것이라 꼴을 확인하고 길이를 자른다.
//! 틀리는 방향은 "모름"이다: 꼴이 틀리면 앞 값을 그대로 두거나 그 칸을 비운다.
//!
//! **가림은 자르기 전에 한다**(`scrub` → `clean`). 도구 대상 한 줄에 자격 증명이 실려 오면 목록에 그대로 나가므로, Node의 가림(주소 속 계정 정보·모양으로 아는 자격 증명·비밀 이름의 대입)을
//! 같은 순서로 옮겼다. 가리지 못하거나(끝 표시만 남은 개인 키 조각) 세션이 비밀 값을 쥐고 있어 이 엔진이 가릴 수 없으면 대상을 싣지 않는다(도구 이름만 남는다).
//!
//! 옮기지 않은 것: 에이전트별 최근 활동 기록(`log`, #1411)은 목록 항목에 싣지 않으므로 옮기지 않았다. 활동 기록 라우트가 생기면 옮긴다.
//! 훅이 알려 주는 것만 센다. 스튜디오(또는 이 엔진)를 다시 띄우면 비어 있다가 다음 훅에서 다시 찬다(Node와 같다).

use std::sync::OnceLock;

use jangseung_guard::docker_format::strip_ansi;
use jangseung_guard::js::{is_js_whitespace, trim, trim_end, truncate_utf16, utf16_len};
use jangseung_guard::js_json::{object, JsObject, JsValue};
use regex::Regex;

use super::cleanup::iso_from_millis;

/// 대상 한 줄의 상한
const TARGET_CHARS: usize = 120;
/// 마지막 답의 상한
const MESSAGE_CHARS: usize = 200;
/// 할 일·설명 한 줄의 상한
const LABEL_CHARS: usize = 80;
/// 세는 할 일의 상한
const TODO_LIMIT: usize = 100;
/// 기억하는 서브에이전트 수의 상한
const SUBAGENT_LIMIT: usize = 30;
/// 끝난 서브에이전트를 남겨 두는 시간(#1421)
pub const DONE_SUBAGENT_KEEP_MS: i64 = 10 * 60_000;
/// Agent 도구 호출에서 받아 두는 설명의 상한
const PENDING_LIMIT: usize = 30;
/// 끝 훅을 먼저 받은 도구 호출 id를 기억하는 수(#955)
const ENDED_LIMIT: usize = 50;
/// 가림이 읽는 원문 한 덩어리의 글자 수(`ACTIVITY_LIMITS.rawChars`)
const RAW_CHARS: usize = 100_000;
/// 모델 이름의 길이 상한
const MODEL_NAME_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq)]
pub struct Now {
    pub tool: String,
    pub target: Option<String>,
    pub at: String,
    pub running: Option<bool>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Todo {
    id: Option<String>,
    label: String,
    status: TodoStatus,
    active: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

fn todo_status(value: Option<&JsValue>) -> Option<TodoStatus> {
    match value.and_then(JsValue::as_str) {
        Some("pending") => Some(TodoStatus::Pending),
        Some("in_progress") => Some(TodoStatus::InProgress),
        Some("completed") => Some(TodoStatus::Completed),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Context {
    pub used_pct: f64,
    pub used: Option<f64>,
    pub size: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentState {
    Working,
    Done,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Subagent {
    pub id: String,
    pub kind: String,
    pub description: Option<String>,
    pub state: SubagentState,
    pub tool: Option<String>,
    pub started_at: Option<String>,
    pub last_at: Option<String>,
    pub result: Option<String>,
}

/// 세션 하나의 활동 기록(`TerminalActivity`)
#[derive(Debug, Clone, Default)]
pub struct Activity {
    now: Option<Now>,
    now_id: Option<String>,
    todos: Vec<Todo>,
    context: Option<Context>,
    /// 상태 줄이 알린 사용량. 키 순서가 JS 객체의 순서다
    usage: Option<JsObject>,
    last_message: Option<String>,
    subagents: Vec<Subagent>,
    pending: Vec<(String, String)>,
    working_since: Option<String>,
    last_at: Option<String>,
    sees_tool_end: bool,
    ended: Vec<String>,
    turn_denied: u64,
    model: Option<String>,
    model_change: Option<(String, String)>,
    model_change_ends_at_turn_end: bool,
}

/// 목록 항목에 싣는 꼴(`TerminalActivityView`). 칸이 하나도 없으면 `Activity::view`가 `None`을 준다
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActivityView {
    pub now: Option<JsValue>,
    pub todos: Option<JsValue>,
    pub context: Option<JsValue>,
    pub usage: Option<JsValue>,
    pub last_message: Option<String>,
    pub subagents: Vec<Subagent>,
    pub working_since: Option<String>,
    pub last_at: Option<String>,
    pub turn_denied: u64,
    pub model: Option<String>,
    pub model_change: Option<(String, String)>,
}

// ───────────────────────── 값 읽기 ─────────────────────────

fn text(value: Option<&JsValue>) -> Option<&str> {
    match value {
        Some(JsValue::Str(text)) if !text.is_empty() => Some(text),
        _ => None,
    }
}

fn number(value: Option<&JsValue>) -> Option<f64> {
    match value {
        Some(JsValue::Num(number)) if number.is_finite() && *number >= 0.0 => Some(*number),
        _ => None,
    }
}

fn is_object(value: Option<&JsValue>) -> bool {
    matches!(value, Some(JsValue::Obj(_)))
}

/// 색 코드와 제어 글자를 지우고 빈칸을 하나로 줄여 `limit` 글자(UTF-16)로 자른다. 남는 것이 없으면 `None`
pub(super) fn clean(value: &str, limit: usize) -> Option<String> {
    let stripped = strip_ansi(value);
    let spaced: String = stripped.chars().map(|c| if c <= '\u{1f}' || c == '\u{7f}' { ' ' } else { c }).collect();
    let mut flat = String::with_capacity(spaced.len());
    let mut in_space = false;
    for c in spaced.chars() {
        if is_js_whitespace(c) {
            if !in_space {
                flat.push(' ');
            }
            in_space = true;
        } else {
            flat.push(c);
            in_space = false;
        }
    }
    let flat = trim(&flat);
    if flat.is_empty() {
        return None;
    }
    if utf16_len(flat) > limit {
        return Some(format!("{}…", trim_end(&truncate_utf16(flat, limit - 1))));
    }
    Some(flat.to_owned())
}

/// 모델 이름을 한 줄·80자 안으로 다듬는다(`cleanModelName`)
pub fn clean_model_name(value: &str) -> Option<String> {
    clean(value, MODEL_NAME_CHARS)
}

fn first_line(value: &str) -> Option<&str> {
    value.split('\n').map(trim).find(|line| !line.is_empty())
}

/// 작업 폴더 안의 경로는 작업 폴더 기준으로 줄인다(`shortPath`)
fn short_path(file: &str, cwd: Option<&str>) -> String {
    if let Some(cwd) = cwd.filter(|cwd| !cwd.is_empty()) {
        if file.starts_with('/') {
            let relative = relative_path(cwd, file);
            if !relative.is_empty() && relative != ".." && !relative.starts_with("../") && !relative.starts_with('/') {
                return relative;
            }
        }
    }
    file.to_owned()
}

/// `path.relative(from, to)`(POSIX). 둘 다 절대 경로일 때만 부른다. `cwd`가 상대 경로면 Node는 프로세스 작업 폴더 기준으로 풀어 같은 답을 확신할 수 없다 — 그때는 줄이지 않는 쪽(`..`)으로 틀린다
fn relative_path(from: &str, to: &str) -> String {
    if !from.starts_with('/') {
        return "..".to_owned();
    }
    let from = crate::auth::path_resolve(from, "/");
    let to = crate::auth::path_resolve(to, "/");
    let a: Vec<&str> = from.split('/').filter(|s| !s.is_empty()).collect();
    let b: Vec<&str> = to.split('/').filter(|s| !s.is_empty()).collect();
    let common = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<&str> = vec![".."; a.len() - common];
    parts.extend(&b[common..]);
    parts.join("/")
}

/// Codex apply_patch 본문의 첫 파일 경로
fn patch_path(patch: Option<&str>) -> Option<String> {
    for line in patch?.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        for head in ["*** Add File: ", "*** Update File: ", "*** Delete File: "] {
            if let Some(rest) = line.strip_prefix(head) {
                // `(.+)$`: 한 글자 이상. 앞뒤 빈칸을 뗐을 때 비면 없다
                if !rest.is_empty() && !trim(rest).is_empty() {
                    return Some(trim(rest).to_owned());
                }
            }
        }
    }
    None
}

fn patch_text(args: &JsObject) -> Option<String> {
    let get = |key: &str| text(args.get(key));
    if let Some(direct) = get("command").or_else(|| get("patch")).or_else(|| get("input")) {
        return Some(direct.to_owned());
    }
    if let Some(JsValue::Arr(items)) = args.get("command") {
        return match items.last() {
            Some(JsValue::Str(last)) if !last.is_empty() => Some(last.clone()),
            _ => None,
        };
    }
    None
}

/// 도구의 대상(자르기 전)
fn raw_target(tool: &str, input: Option<&JsValue>, cwd: Option<&str>) -> Option<String> {
    let empty = JsObject::new();
    let args = match input {
        Some(JsValue::Obj(object)) => object,
        _ => &empty,
    };
    let get = |key: &str| text(args.get(key));
    let file = get("file_path").or_else(|| get("notebook_path")).or_else(|| get("path"));
    if tool == "apply_patch" {
        return patch_path(patch_text(args).as_deref());
    }
    if let Some(command) = get("command") {
        return first_line(command).map(str::to_owned);
    }
    if let Some(JsValue::Arr(parts)) = args.get("command") {
        return Some(parts.iter().filter_map(JsValue::as_str).collect::<Vec<_>>().join(" "));
    }
    if let Some(file) = file {
        return Some(short_path(file, cwd));
    }
    get("description").or_else(|| get("pattern")).or_else(|| get("url")).or_else(|| get("query")).or_else(|| get("subagent_type")).map(str::to_owned)
}

// ───────────────────────── 가림 ─────────────────────────

fn credential_patterns() -> &'static Vec<(Regex, &'static str)> {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        // JS의 `\b`는 ASCII 낱말 경계다(`(?-u:\b)`). JS의 `\s`는 Rust의 `\s`(유니코드 White_Space)와 다르다(JS는 U+FEFF를 넣고 U+0085를 뺀다): 같은 집합을 직접 쓴다.
        // 순서도 Node의 `CREDENTIAL_PATTERNS`와 같다
        const JS_WS: &str = r"[\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";
        let bearer = format!(r"(?i)(?-u:\b)Bearer{JS_WS}+[A-Za-z0-9._~+/=-]{{8,}}");
        let header = format!(r"(?i)(?-u:\b)(authorization|x-api-key|api-key|proxy-authorization)({JS_WS}*[:=]{JS_WS}*)[^\r\n]+");
        let table: [(&str, &str); 11] = [
            (r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)", "[개인 키 가림]"),
            (r"(?-u:\b)AKIA[0-9A-Z]{16}(?-u:\b)", "***"),
            (r"(?-u:\b)gh[pousr]_[A-Za-z0-9]{20,}", "***"),
            (r"(?-u:\b)github_pat_[A-Za-z0-9_]{20,}", "***"),
            (r"(?-u:\b)xox[baprs]-[A-Za-z0-9-]{10,}", "***"),
            (r"(?-u:\b)sk-[A-Za-z0-9_-]{16,}", "***"),
            (r"(?-u:\b)sk_(?:live|test)_[A-Za-z0-9]{12,}", "***"),
            (r"(?-u:\b)AIza[0-9A-Za-z_-]{30,}", "***"),
            (r"(?-u:\b)eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{4,}", "***"),
            (&bearer, "Bearer ***"),
            (&header, "${1}${2}***"),
        ];
        table.iter().map(|(pattern, replacement)| (Regex::new(pattern).expect("자격 증명 정규식"), *replacement)).collect()
    })
}

fn secret_name() -> &'static Regex {
    static NAME: OnceLock<Regex> = OnceLock::new();
    NAME.get_or_init(|| Regex::new(r"(?i)password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credential|auth").expect("비밀 이름 정규식"))
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// `password: "값"`·`API_KEY=값` 같은 대입의 값을 가린다(`redactAssignments`). 이름과 빈칸의 길이에 상한이 없다.
/// 정규식 하나로 하지 않고 "이름+구분자"를 차례로 찾아 이름에 비밀 낱말이 있을 때만 값을 읽는다: 글자마다 한 번씩만 읽어 글 길이에 비례한다.
/// 이름은 앞 글자가 이름 글자가 아닌 곳에서만 시작한다. 비밀 이름이 아닌 대입은 값을 건너뛰지 않으므로 `x=token=값`의 안쪽 대입도 본다
fn redact_assignments(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(value.len());
    let mut from = 0usize;
    let mut i = 0usize;
    while i < n {
        if !is_name_char(chars[i]) || (i > 0 && is_name_char(chars[i - 1])) {
            i += 1;
            continue;
        }
        let mut run_end = i;
        while run_end < n && is_name_char(chars[run_end]) {
            run_end += 1;
        }
        let mut k = run_end;
        if k < n && matches!(chars[k], '"' | '\'') {
            k += 1;
        }
        while k < n && is_js_whitespace(chars[k]) {
            k += 1;
        }
        if k >= n || !matches!(chars[k], ':' | '=') {
            i = run_end;
            continue;
        }
        k += 1;
        while k < n && is_js_whitespace(chars[k]) {
            k += 1;
        }
        let head_end = k;
        let name: String = chars[i..run_end].iter().collect();
        if !secret_name().is_match(&name) {
            i = head_end;
            continue;
        }
        let Some(value_end) = value_end(&chars, head_end) else {
            i = head_end;
            continue;
        };
        out.extend(&chars[from..head_end]);
        out.push_str("***");
        from = value_end;
        i = value_end;
    }
    out.extend(&chars[from..]);
    out
}

/// `"[^"\n]*"|'[^'\n]*'|[^\s,;&)"']+`가 `at`에서 이어 붙는 끝 위치
fn value_end(chars: &[char], at: usize) -> Option<usize> {
    let n = chars.len();
    let first = *chars.get(at)?;
    if first == '"' || first == '\'' {
        let mut j = at + 1;
        while j < n && chars[j] != first && chars[j] != '\n' {
            j += 1;
        }
        if j < n && chars[j] == first {
            return Some(j + 1);
        }
        // 닫는 따옴표가 없으면 세 번째 갈래도 따옴표로 시작할 수 없다
        return None;
    }
    let mut j = at;
    while j < n && !is_js_whitespace(chars[j]) && !matches!(chars[j], ',' | ';' | '&' | ')' | '"' | '\'') {
        j += 1;
    }
    (j > at).then_some(j)
}

/// 글 한 덩어리를 가린다(`scrub`). 가리지 못하면(끝 표시만 남은 개인 키 조각) `None`이다: 부른 쪽은 그 글을 싣지 않는다
fn scrub(raw: &str) -> Option<String> {
    let stripped = strip_ansi(raw);
    let mut result: String = stripped.chars().filter(|c| !matches!(*c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}')).collect();
    // 세션이 아는 비밀 값 가림(`sandbox.redact`)은 비밀 값을 쥔 세션만 필요하다. 이 엔진의 세션은 쥐지 않는다(부른 쪽이 쥔 세션을 거른다).
    // 저장소의 기본 가림(주소 속 계정 정보)
    result = jangseung_guard::checkpoint_git::redact_credentials(&result);
    for (pattern, replacement) in credential_patterns() {
        result = pattern.replace_all(&result, *replacement).into_owned();
    }
    result = redact_assignments(&result);
    if result.contains("PRIVATE KEY-----") {
        return None;
    }
    Some(result)
}

/// 터미널 화면의 글을 디스크에 남기기 전에 가린다(ADR-368, Node `redactTerminalScreen`). 활동 기록과 같은 가림이다. 가리지 못하면(끝 표시만 남은 개인 키 조각) `None`이다: 부른 쪽은 그 글을 쓰지 않는다.
/// 세션이 아는 비밀 값은 이 엔진이 쥐지 않아 가리지 못한다 — 쥔 세션이면 부른 쪽이 아예 쓰지 않는다. 자르기는 이 뒤에 한다
pub(super) fn redact_terminal_screen(raw: &str) -> Option<String> {
    scrub(raw)
}

/// 도구 대상 한 줄을 가린 다음 자른다. 가림을 못 하면 대상을 비운다(`logTarget`). `withhold`는 세션이 비밀 값을 쥐어 이 엔진이 가릴 수 없다는 뜻이다
fn log_target(tool: &str, input: Option<&JsValue>, cwd: Option<&str>, withhold: bool) -> Option<String> {
    if withhold {
        return None;
    }
    let raw = raw_target(tool, input, cwd)?;
    if raw.is_empty() {
        return None;
    }
    // 상한을 넘으면 대상을 싣지 않는다(잘라서 가리면 끝의 비밀 조각이 남을 수 있다. Node는 잘라서 가린다: ADR-341)
    if utf16_len(&raw) > RAW_CHARS {
        return None;
    }
    clean(&scrub(&raw)?, TARGET_CHARS)
}

/// 바깥에서 온 자유 글 한 덩어리를 화면에 싣는 값으로 만든다: 비밀을 쥔 세션이면 싣지 않고, 원문을 상한까지 자른 뒤 가리고, 그다음 자른다.
/// 가리지 못하면 싣지 않는다. 오류·거절 이유·마지막 답·서브에이전트 설명과 결과·할 일 이름이 모두 이 길을 지난다(Node의 카드 칸은 가리지 않는다: ADR-341)
fn shown(raw: &str, limit: usize, withhold: bool) -> Option<String> {
    if withhold {
        return None;
    }
    // 상한을 넘으면 싣지 않는다: 잘라서 가리면 잘린 끝의 비밀 조각이 모양을 잃어 가려지지 않는다
    if utf16_len(raw) > RAW_CHARS {
        return None;
    }
    clean(&scrub(raw)?, limit)
}

/// `shown`과 같되 가린 글의 비어 있지 않은 첫 줄만 싣는다(가림은 줄을 고르기 전에 한다)
fn shown_line(raw: &str, limit: usize, withhold: bool) -> Option<String> {
    if withhold {
        return None;
    }
    if utf16_len(raw) > RAW_CHARS {
        return None;
    }
    let scrubbed = scrub(raw)?;
    first_line(&scrubbed).and_then(|line| clean(line, limit))
}

// ───────────────────────── 할 일 ─────────────────────────

fn todo_list(items: Option<&JsValue>, label: &dyn Fn(&JsObject) -> Option<String>, withhold: bool) -> Option<Vec<Todo>> {
    let JsValue::Arr(items) = items? else { return None };
    let mut list = Vec::new();
    for item in items.iter().take(TODO_LIMIT) {
        let JsValue::Obj(object) = item else { continue };
        let Some(status) = todo_status(object.get("status")) else { continue };
        let Some(name) = label(object).and_then(|name| shown(&name, LABEL_CHARS, withhold)) else { continue };
        list.push(Todo { id: None, label: name, status, active: None });
    }
    Some(list)
}

impl Activity {
    pub fn new() -> Self {
        Self::default()
    }

    /// 할 일을 바꾸는 도구면 목록을 갈아 끼운다(`noteTodoTool`)
    fn note_todo_tool(&mut self, tool: &str, input: Option<&JsValue>, withhold: bool) {
        let Some(JsValue::Obj(input)) = input else { return };
        match tool {
            "TodoWrite" => {
                let label = |item: &JsObject| -> Option<String> {
                    let active = if item.get("status").and_then(JsValue::as_str) == Some("in_progress") { text(item.get("activeForm")) } else { None };
                    active.or_else(|| text(item.get("content"))).map(str::to_owned)
                };
                if let Some(list) = todo_list(input.get("todos"), &label, withhold) {
                    self.todos = list;
                }
            }
            "update_plan" => {
                let label = |item: &JsObject| text(item.get("step")).map(str::to_owned);
                if let Some(list) = todo_list(input.get("plan"), &label, withhold) {
                    self.todos = list;
                }
            }
            "TaskUpdate" => self.note_task_update(input, withhold),
            _ => {}
        }
    }

    /// Claude의 Task 도구(TaskUpdate, #942)
    fn note_task_update(&mut self, input: &JsObject, withhold: bool) {
        let id = text(input.get("taskId")).or_else(|| text(input.get("task_id"))).or_else(|| text(input.get("id")));
        let Some(index) = id.and_then(|id| self.todos.iter().position(|todo| todo.id.as_deref() == Some(id))) else { return };
        let status = input.get("status");
        if status.and_then(JsValue::as_str) == Some("deleted") {
            self.todos.remove(index);
            return;
        }
        let subject = text(input.get("subject")).and_then(|value| shown(value, LABEL_CHARS, withhold));
        let active = text(input.get("activeForm")).or_else(|| text(input.get("active_form"))).and_then(|value| shown(value, LABEL_CHARS, withhold));
        let todo = &mut self.todos[index];
        if let Some(subject) = subject {
            todo.label = subject;
        }
        if let Some(active) = active {
            todo.active = Some(active);
        }
        if let Some(status) = todo_status(status) {
            todo.status = status;
        }
    }

    /// 메인이 도구를 쓰기 시작했다(PreToolUse, `noteToolUse`). 서브에이전트 안의 도구면 그 서브에이전트의 도구로 남긴다.
    /// `withhold`: 세션이 비밀 값을 쥐어 대상을 가릴 수 없다
    pub fn note_tool_use(&mut self, input: &JsValue, at_ms: i64, withhold: bool) {
        let Some(tool) = text(input.prop("tool_name")).and_then(|tool| clean(tool, LABEL_CHARS)) else { return };
        let iso = iso_from_millis(at_ms);
        self.last_at = Some(iso.clone());
        if let Some(agent_id) = text(input.prop("agent_id")) {
            if let Some(subagent) = self.subagents.iter_mut().find(|subagent| subagent.id == agent_id) {
                subagent.tool = Some(tool);
                subagent.last_at = Some(iso);
            }
            return;
        }
        let target = log_target(&tool, input.prop("tool_input"), text(input.prop("cwd")), withhold);
        let id = text(input.prop("tool_use_id")).map(str::to_owned);
        // 비동기 훅은 끝이 시작보다 먼저 닿을 수 있다(#955). 이미 끝난 도구는 도는 중으로 두지 않는다
        let over = id.as_ref().is_some_and(|id| self.ended.contains(id));
        self.now = Some(Now { tool: tool.clone(), target, at: iso, running: Some(!over), error: None });
        self.now_id = id;
        self.note_todo_tool(&tool, input.prop("tool_input"), withhold);
        if tool == "Agent" || tool == "Task" {
            let empty = JsObject::new();
            let args = match input.prop("tool_input") {
                Some(JsValue::Obj(object)) => object,
                _ => &empty,
            };
            let kind = text(args.get("subagent_type")).unwrap_or("general-purpose").to_owned();
            let Some(description) = text(args.get("description")).and_then(|value| shown(value, LABEL_CHARS, withhold)) else { return };
            // 지켜보기 훅은 따로(async) 돌아 SubagentStart가 먼저 닿을 수 있다. 설명을 아직 못 받은 같은 종류가 있으면 거기 붙인다(#942)
            if let Some(waiting) = self.subagents.iter_mut().find(|subagent| subagent.kind == kind && subagent.description.is_none() && subagent.state == SubagentState::Working) {
                waiting.description = Some(description);
            } else {
                self.pending.push((kind, description));
                if self.pending.len() > PENDING_LIMIT {
                    let drop = self.pending.len() - PENDING_LIMIT;
                    self.pending.drain(..drop);
                }
            }
        }
    }

    /// 이 끝 훅이 지금 하는 일의 도구인가: 둘 다 id가 있으면 id로, 아니면 이름으로 맞춘다(#942)
    fn ends_now(&self, input: &JsValue) -> bool {
        let Some(now) = &self.now else { return false };
        let id = text(input.prop("tool_use_id"));
        if let (Some(id), Some(now_id)) = (id, self.now_id.as_deref()) {
            return id == now_id;
        }
        text(input.prop("tool_name")).and_then(|tool| clean(tool, LABEL_CHARS)).as_deref() == Some(now.tool.as_str())
    }

    /// 관문(쓰기 직전의 훅)이 도구를 거절했다(`noteToolDenied`, #942). 거절은 확실히 아는 것이라 끝 훅을 한 번도 받지 않은 CLI여도 싣는다
    /// `withhold`: 세션이 비밀 값을 쥐어 이유를 가릴 수 없다(도는 중만 끈다)
    pub fn note_tool_denied(&mut self, input: &JsValue, reason: &str, at_ms: i64, withhold: bool) {
        self.turn_denied += 1;
        self.last_at = Some(iso_from_millis(at_ms));
        if self.now.is_none() || !self.ends_now(input) {
            return;
        }
        let reason = strip_gate_prefix(reason);
        let why = shown_line(reason, TARGET_CHARS, withhold);
        if let Some(now) = &mut self.now {
            now.running = Some(false);
            if let Some(why) = why {
                now.error = Some(format!("거절됨: {why}"));
            }
        }
    }

    /// 지켜보는 훅 하나(`noteActivityHook`). 모르는 훅은 무시한다
    pub fn note_hook(&mut self, input: &JsValue, at_ms: i64, withhold: bool) {
        let iso = iso_from_millis(at_ms);
        match input.prop("hook_event_name").and_then(JsValue::as_str) {
            Some("PreToolUse") => self.note_tool_use(input, at_ms, withhold),
            Some(event @ ("PostToolUse" | "PostToolUseFailure")) => {
                // 도구가 끝났다(#933). 서브에이전트 안의 도구면 그 서브에이전트의 소식, 메인이면 지금 도는 같은 도구를 끝낸다
                self.last_at = Some(iso.clone());
                self.sees_tool_end = true;
                if let Some(agent_id) = text(input.prop("agent_id")) {
                    if let Some(subagent) = self.subagents.iter_mut().find(|subagent| subagent.id == agent_id) {
                        subagent.last_at = Some(iso);
                    }
                    return;
                }
                if let Some(ended_id) = text(input.prop("tool_use_id")) {
                    self.ended.push(ended_id.to_owned());
                    if self.ended.len() > ENDED_LIMIT {
                        let drop = self.ended.len() - ENDED_LIMIT;
                        self.ended.drain(..drop);
                    }
                }
                if !self.ends_now(input) {
                    return;
                }
                if let Some(now) = &mut self.now {
                    now.running = Some(false);
                    if event == "PostToolUseFailure" {
                        let why = if matches!(input.prop("is_interrupt"), Some(JsValue::Bool(true))) { Some("중단됨".to_owned()) } else { text(input.prop("error")).and_then(|error| shown_line(error, TARGET_CHARS, withhold)) };
                        if let Some(why) = why {
                            now.error = Some(why);
                        }
                    }
                }
            }
            Some("SubagentStart") => {
                let Some(id) = text(input.prop("agent_id")).and_then(|id| clean(id, LABEL_CHARS)) else { return };
                if self.subagents.iter().any(|subagent| subagent.id == id) {
                    return;
                }
                // 자리가 없으면 가장 오래전에 끝난 것을 밀어낸다. 모두 작업 중이면 새 것을 받지 않는다
                if self.subagents.len() >= SUBAGENT_LIMIT && !self.evict_oldest_done() {
                    return;
                }
                let kind = text(input.prop("agent_type")).and_then(|kind| clean(kind, LABEL_CHARS)).unwrap_or_else(|| "subagent".to_owned());
                let description = self.pending.iter().position(|(pending, _)| *pending == kind).map(|index| self.pending.remove(index).1);
                self.subagents.push(Subagent { id, kind, description, state: SubagentState::Working, tool: None, started_at: Some(iso.clone()), last_at: Some(iso.clone()), result: None });
                self.last_at = Some(iso);
            }
            Some("SubagentStop") => {
                let id = text(input.prop("agent_id")).unwrap_or("");
                let Some(subagent) = self.subagents.iter_mut().find(|subagent| subagent.id == id) else { return };
                subagent.state = SubagentState::Done;
                subagent.last_at = Some(iso.clone());
                subagent.tool = None;
                if let Some(result) = text(input.prop("last_assistant_message")).and_then(|value| shown(value, LABEL_CHARS, withhold)) {
                    subagent.result = Some(result);
                }
                self.last_at = Some(iso);
            }
            Some("TaskCreated") => {
                let id = text(input.prop("task_id"));
                let Some(label) = text(input.prop("task_subject")).and_then(|value| shown(value, LABEL_CHARS, withhold)) else { return };
                if self.todos.len() >= TODO_LIMIT || id.is_some_and(|id| self.todos.iter().any(|todo| todo.id.as_deref() == Some(id))) {
                    return;
                }
                self.last_at = Some(iso);
                self.todos.push(Todo { id: id.map(str::to_owned), label, status: TodoStatus::Pending, active: None });
            }
            Some("TaskCompleted") => {
                let id = text(input.prop("task_id"));
                if let Some(todo) = id.and_then(|id| self.todos.iter_mut().find(|todo| todo.id.as_deref() == Some(id))) {
                    todo.status = TodoStatus::Completed;
                }
                self.last_at = Some(iso);
            }
            _ => {}
        }
    }

    fn evict_oldest_done(&mut self) -> bool {
        let mut oldest: Option<usize> = None;
        for (index, subagent) in self.subagents.iter().enumerate() {
            if subagent.state != SubagentState::Done {
                continue;
            }
            // `(subagent.lastAt ?? '') < (oldest.lastAt ?? '')`: 글자 순서(ISO)
            if oldest.is_none_or(|at| subagent.last_at.as_deref().unwrap_or("") < self.subagents[at].last_at.as_deref().unwrap_or("")) {
                oldest = Some(index);
            }
        }
        match oldest {
            Some(index) => {
                self.subagents.remove(index);
                true
            }
            None => false,
        }
    }

    /// 상태 줄 입력(`noteStatusline`): 모델·사용량(한도·캐시·비용·effort)·문맥 창. 문서에 있는 필드만 읽는다. 값이 없거나 범위 밖·형식 이상이면 앞 값을 그대로 둔다
    pub fn note_statusline(&mut self, input: &JsValue) {
        self.note_statusline_model(input);
        self.note_statusline_usage(input);
        let window = match input.prop("context_window") {
            Some(JsValue::Obj(window)) => Some(window),
            _ => None,
        };
        let used_pct = window.and_then(|window| number(window.get("used_percentage")));
        let Some(used_pct) = used_pct.filter(|pct| *pct <= 100.0) else { return };
        let window = window.expect("used_pct가 있으면 window도 있다");
        let size = number(window.get("context_window_size"));
        let used = match window.get("current_usage") {
            Some(JsValue::Obj(current)) => {
                let parts: Vec<Option<f64>> = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"].iter().map(|key| number(current.get(key))).collect();
                parts.iter().all(Option::is_some).then(|| parts.iter().flatten().sum::<f64>())
            }
            _ => None,
        };
        self.context = Some(Context { used_pct, used, size });
    }

    fn note_statusline_usage(&mut self, input: &JsValue) {
        let mut usage = self.usage.clone().unwrap_or_default();
        // rate_limits가 있으면 창마다 갈아 끼운다: 읽을 수 있으면 새 값, 창이 빠졌으면 지운다, 창은 있는데 읽지 못하면 앞 값
        if let Some(JsValue::Obj(limits)) = input.prop("rate_limits") {
            for (from, to) in [("five_hour", "fiveHour"), ("seven_day", "sevenDay")] {
                match limits.get(from) {
                    None | Some(JsValue::Null) => usage.remove(to),
                    Some(raw) => {
                        if let Some(window) = limit_window(raw) {
                            usage.set(to, window);
                        }
                    }
                }
            }
        }
        if let Some(JsValue::Obj(cache)) = input.prop("prompt_cache") {
            if let Some(hit) = number(cache.get("hit_ratio")).filter(|hit| *hit <= 1.0) {
                usage.set("cacheHitRatio", JsValue::Num(hit));
            }
        }
        if let Some(JsValue::Obj(cost)) = input.prop("cost") {
            if let Some(total) = number(cost.get("total_cost_usd")) {
                usage.set("costUsd", JsValue::Num(total));
            }
            if let Some(duration) = number(cost.get("total_duration_ms")) {
                usage.set("durationMs", JsValue::Num(duration));
            }
        }
        // effort는 모델이 지원할 때만 입력에 있다. 모델이 알려졌는데 effort가 없으면 지원하지 않는 모델로 바뀐 것이다
        let level = match input.prop("effort") {
            Some(JsValue::Obj(effort)) => effort.get("level"),
            _ => None,
        };
        match level.and_then(JsValue::as_str) {
            Some(level @ ("low" | "medium" | "high" | "xhigh" | "max")) => usage.set("effort", JsValue::str(level)),
            _ => {
                if is_object(input.prop("model")) && input.prop("effort").is_none() {
                    usage.remove("effort");
                }
            }
        }
        self.usage = if usage.entries().is_empty() { None } else { Some(usage) };
    }

    /// 상태 줄 입력의 `model.id`(`noteStatuslineModel`). 없거나 글이 아니면 앞 값을 그대로 둔다. 앞에 본 모델과 다르면 같은 세션에서 모델이 바뀐 것이다
    fn note_statusline_model(&mut self, input: &JsValue) {
        let model = match input.prop("model") {
            Some(JsValue::Obj(model)) => text(model.get("id")).and_then(clean_model_name),
            _ => None,
        };
        let Some(model) = model else { return };
        if let Some(before) = &self.model {
            if *before != model {
                self.model_change = Some((before.clone(), model.clone()));
                // 턴 도중에 바뀌었으면 그 턴이 끝날 때, 턴 사이에 바뀌었으면 다음 턴이 끝날 때 지운다
                self.model_change_ends_at_turn_end = self.working_since.is_some();
            }
        }
        self.model = Some(model);
    }

    /// CLI가 모델에 요청했다(텔레메트리, `noteActivityPing`, #955). 마지막 소식 시각만 옮긴다
    pub fn note_ping(&mut self, at_ms: i64) {
        self.last_at = Some(iso_from_millis(at_ms));
    }

    /// 새 요청이 왔다(`noteTurnStarted`). 지금 하는 일을 지우고, 다 끝낸 할 일 목록과 끝난 서브에이전트를 비운다. 이때부터 몇 분째인지 센다(#933)
    pub fn note_turn_started(&mut self, at_ms: i64) {
        self.now = None;
        self.now_id = None;
        let iso = iso_from_millis(at_ms);
        self.working_since = Some(iso.clone());
        self.last_at = Some(iso);
        self.turn_denied = 0;
        // 바뀐 모델로 처음 시작하는 턴이다. 이 턴이 끝나면 알림을 지운다
        if self.model_change.is_some() {
            self.model_change_ends_at_turn_end = true;
        }
        self.ended.clear();
        if !self.todos.is_empty() && self.todos.iter().all(|todo| todo.status == TodoStatus::Completed) {
            self.todos.clear();
        }
        // 끝난 시각을 읽지 못하면 오래된 것으로 본다(남겨 둘 까닭을 확인하지 못했다)
        self.subagents.retain(|subagent| {
            if subagent.state != SubagentState::Done {
                return true;
            }
            parse_iso_ms(subagent.last_at.as_deref().unwrap_or("")).is_some_and(|ended| at_ms - ended <= DONE_SUBAGENT_KEEP_MS)
        });
        self.pending.clear();
    }

    /// 턴이 끝났다(Stop, `noteTurnEnded`). 지금 하는 일을 지우고 마지막 답을 남긴다
    /// `withhold`: 세션이 비밀 값을 쥐어 마지막 답을 가릴 수 없다(싣지 않는다)
    pub fn note_turn_ended(&mut self, input: &JsValue, at_ms: i64, withhold: bool) {
        self.now = None;
        self.now_id = None;
        self.working_since = None;
        if self.model_change_ends_at_turn_end {
            self.model_change = None;
            self.model_change_ends_at_turn_end = false;
        }
        self.last_at = Some(iso_from_millis(at_ms));
        if let Some(message) = text(input.prop("last_assistant_message")).and_then(|value| shown(value, MESSAGE_CHARS, withhold)) {
            self.last_message = Some(message);
        }
    }

    /// CLI가 끝났다(`noteCliEnded`). 지금 하는 일을 지운다(할 일·마지막 답은 남긴다)
    pub fn note_cli_ended(&mut self) {
        self.now = None;
        self.now_id = None;
        self.working_since = None;
        for subagent in &mut self.subagents {
            subagent.state = SubagentState::Done;
        }
    }

    /// 화면에 싣는 꼴(`activityView`). 실을 것이 하나도 없으면 `None`
    pub fn view(&self, now_ms: i64) -> Option<ActivityView> {
        let view = ActivityView {
            now: self.now.as_ref().map(|now| now_view(now, self.sees_tool_end)),
            todos: (!self.todos.is_empty()).then(|| todo_summary(&self.todos)),
            context: self.context.as_ref().map(context_value),
            usage: self.usage.as_ref().and_then(|usage| usage_view(usage, now_ms)),
            last_message: self.last_message.clone(),
            subagents: self.subagents.clone(),
            working_since: self.working_since.clone(),
            last_at: self.last_at.clone(),
            turn_denied: self.turn_denied,
            model: self.model.clone(),
            model_change: self.model_change.clone(),
        };
        (view != ActivityView::default()).then_some(view)
    }
}

/// `reason.replace(/^\[(?:jangseung|b-studio)\]\s*/, '')`
fn strip_gate_prefix(reason: &str) -> &str {
    for head in ["[jangseung]", "[b-studio]"] {
        if let Some(rest) = reason.strip_prefix(head) {
            return rest.trim_start_matches(is_js_whitespace);
        }
    }
    reason
}

fn limit_window(value: &JsValue) -> Option<JsValue> {
    let JsValue::Obj(object) = value else { return None };
    let pct = number(object.get("used_percentage"))?;
    let resets = number(object.get("resets_at"))?;
    // 밀리초로 보이는 값(1e11 이상)은 단위를 추측하지 않고 버린다
    if pct > 100.0 || resets <= 0.0 || resets >= 1e11 {
        return None;
    }
    Some(object_value(vec![("usedPct", JsValue::Num(pct)), ("resetsAt", JsValue::str(iso_from_millis((resets * 1000.0).trunc() as i64)))]))
}

fn object_value(pairs: Vec<(&str, JsValue)>) -> JsValue {
    object(pairs.into_iter().map(|(key, value)| (key, Some(value))).collect())
}

/// 도구 끝 훅을 받은 적이 없는 CLI에서는 `running`을 싣지 않는다(#933). 거절·실패는 확실히 끝난 것이라 싣는다(#942). 키 순서: tool, target, at, error, running
fn now_view(now: &Now, sees_tool_end: bool) -> JsValue {
    let with_running = (sees_tool_end || now.error.is_some()) && now.running.is_some();
    object(vec![
        ("tool", Some(JsValue::str(&now.tool))),
        ("target", now.target.as_ref().map(JsValue::str)),
        ("at", Some(JsValue::str(&now.at))),
        ("error", now.error.as_ref().map(JsValue::str)),
        ("running", if with_running { now.running.map(JsValue::Bool) } else { None }),
    ])
}

fn todo_summary(todos: &[Todo]) -> JsValue {
    let doing = todos.iter().find(|todo| todo.status == TodoStatus::InProgress);
    let current = doing.map(|todo| todo.active.clone().unwrap_or_else(|| todo.label.clone())).filter(|current| !current.is_empty());
    object(vec![
        ("done", Some(JsValue::Num(todos.iter().filter(|todo| todo.status == TodoStatus::Completed).count() as f64))),
        ("total", Some(JsValue::Num(todos.len() as f64))),
        ("current", current.map(JsValue::Str)),
    ])
}

fn context_value(context: &Context) -> JsValue {
    object(vec![("usedPct", Some(JsValue::Num(context.used_pct))), ("used", context.used.map(JsValue::Num)), ("size", context.size.map(JsValue::Num))])
}

/// 초기화 시각이 지난 한도 창은 싣지 않는다(`usageView`). 싣을 것이 없으면 `None`
fn usage_view(usage: &JsObject, now_ms: i64) -> Option<JsValue> {
    let mut view = usage.clone();
    for key in ["fiveHour", "sevenDay"] {
        let Some(window) = view.get(key) else { continue };
        let resets = window.prop("resetsAt").and_then(JsValue::as_str).and_then(parse_iso_ms);
        if !resets.is_some_and(|resets| resets > now_ms) {
            view.remove(key);
        }
    }
    (!view.entries().is_empty()).then(|| JsValue::Obj(view))
}

// ───────────────────────── 시각 ─────────────────────────

/// `Date.parse`가 읽는 ISO 꼴(`YYYY-MM-DD`, `YYYY-MM-DDTHH:mm:ss(.sss)?Z`)만 읽는다. 그 밖의 꼴은 같은 값을 확신할 수 없어 `None`이다
pub fn parse_iso_ms(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let digits = |from: usize, len: usize| -> Option<i64> {
        let slice = bytes.get(from..from + len)?;
        slice.iter().all(u8::is_ascii_digit).then(|| slice.iter().fold(0i64, |acc, digit| acc * 10 + i64::from(digit - b'0')))
    };
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let (year, month, day) = (digits(0, 4)?, digits(5, 2)?, digits(8, 2)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut millis_of_day = 0i64;
    if bytes.len() > 10 {
        if bytes[10] != b'T' || bytes.len() < 20 || bytes[13] != b':' || bytes[16] != b':' {
            return None;
        }
        let (hour, minute, second) = (digits(11, 2)?, digits(14, 2)?, digits(17, 2)?);
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        let mut at = 19usize;
        let mut fraction = 0i64;
        if bytes.get(at) == Some(&b'.') {
            let frac = bytes.get(at + 1..)?;
            let len = frac.iter().take_while(|b| b.is_ascii_digit()).count();
            if len == 0 {
                return None;
            }
            let mut padded = [b'0'; 3];
            for (slot, digit) in padded.iter_mut().zip(frac.iter().take(len.min(3))) {
                *slot = *digit;
            }
            fraction = padded.iter().fold(0i64, |acc, digit| acc * 10 + i64::from(digit - b'0'));
            at += 1 + len;
        }
        if &bytes[at..] != b"Z" {
            return None;
        }
        millis_of_day = ((hour * 60 + minute) * 60 + second) * 1000 + fraction;
    }
    // 날짜 → 일 수(Howard Hinnant의 days_from_civil)
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400_000 + millis_of_day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jangseung_guard::js_json::parse;

    fn input(text: &str) -> JsValue {
        parse(text).unwrap()
    }

    #[test]
    fn 시각은_iso를_읽고_모르는_꼴은_받지_않는다() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(parse_iso_ms("2026-12-11T01:02:03.456Z"), Some(1_796_950_923_456));
        assert_eq!(parse_iso_ms("2026-12-11"), Some(1_796_947_200_000));
        assert_eq!(parse_iso_ms("2026-12-11T01:02:03Z"), Some(1_796_950_923_000));
        for odd in ["", "어제", "2026-12-11 01:02:03", "2026-12-11T01:02:03+09:00", "2026-13-11", "2026-12-11T25:00:00.000Z"] {
            assert_eq!(parse_iso_ms(odd), None, "{odd}");
        }
        assert_eq!(iso_from_millis(1_796_950_923_456), "2026-12-11T01:02:03.456Z");
    }

    /// 화면에 실리는 자유 글 칸(오류·거절 이유·마지막 답·서브에이전트 설명과 결과·할 일 이름)마다 비밀을 넣어 본다.
    /// 가린 값만 남거나(withhold=false) 아무것도 남지 않아야(withhold=true) 한다
    fn feed_secret_everywhere(withhold: bool) -> Activity {
        const S: &str = "sk-abcdefghijklmnop12345";
        let mut a = Activity::new();
        let hook = |text: String| input(&text);
        a.note_hook(&hook(format!(r#"{{"hook_event_name":"PreToolUse","tool_name":"TodoWrite","tool_input":{{"todos":[{{"content":"키 {S} 넣기","status":"pending"}}]}}}}"#)), 1, withhold);
        a.note_hook(&hook(format!(r#"{{"hook_event_name":"PreToolUse","tool_name":"Agent","tool_input":{{"subagent_type":"x","description":"키 {S} 확인"}}}}"#)), 2, withhold);
        a.note_hook(&hook(r#"{"hook_event_name":"SubagentStart","agent_id":"g1","agent_type":"x"}"#.to_owned()), 3, withhold);
        a.note_hook(&hook(format!(r#"{{"hook_event_name":"SubagentStop","agent_id":"g1","last_assistant_message":"찾은 키 {S}"}}"#)), 4, withhold);
        a.note_hook(&hook(format!(r#"{{"hook_event_name":"TaskCreated","task_id":"t9","task_subject":"키 {S} 돌리기"}}"#)), 5, withhold);
        a.note_hook(&hook(r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_use_id":"b1","tool_input":{"command":"ls"}}"#.to_owned()), 6, withhold);
        a.note_hook(&hook(format!(r#"{{"hook_event_name":"PostToolUseFailure","tool_name":"Bash","tool_use_id":"b1","error":"인증 실패 {S}"}}"#)), 7, withhold);
        let failed = a.now.clone().unwrap().error;
        a.note_hook(&hook(r#"{"hook_event_name":"PreToolUse","tool_name":"Write","tool_use_id":"w1","tool_input":{"file_path":"a"}}"#.to_owned()), 8, withhold);
        a.note_tool_denied(&hook(r#"{"tool_name":"Write","tool_use_id":"w1"}"#.to_owned()), &format!("[jangseung] 키 {S}가 보입니다"), 9, withhold);
        let denied = a.now.clone().unwrap().error;
        a.note_turn_ended(&hook(format!(r#"{{"last_assistant_message":"키는 {S} 입니다"}}"#)), 10, withhold);
        // 지운 칸(now)의 값도 확인할 수 있게 남겨 둔다
        a.now = Some(Now { tool: "check".into(), target: None, at: String::new(), running: None, error: failed.map(|f| format!("{f}|{}", denied.unwrap_or_default())) });
        a
    }

    /// 가림의 공백은 JS의 `\s`와 같다: U+FEFF로 띄운 Bearer 토큰도 가린다(독립 검토 M1). 상한을 넘는 원문은 잘라 가리지 않고 싣지 않는다(L2)
    #[test]
    fn 가림의_공백은_js와_같고_상한을_넘는_원문은_싣지_않는다() {
        let mut activity = Activity::new();
        activity.note_tool_use(&input("{\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"curl -H 'Bearer\\ufeffabcdefgh12345'\"}}"), 0, false);
        assert_eq!(activity.now.unwrap().target.as_deref(), Some("curl -H 'Bearer ***'"));
        let edge = format!("{}sk-abcdefghijklmnop", "\n".repeat(RAW_CHARS - 10));
        assert_eq!(shown_line(&edge, TARGET_CHARS, false), None);
        assert_eq!(shown(&edge, TARGET_CHARS, false), None);
        assert_eq!(shown(&"가".repeat(RAW_CHARS), LABEL_CHARS, false).map(|text| text.chars().count()), Some(LABEL_CHARS));
    }

    #[test]
    fn 화면에_실리는_자유_글은_모두_가리고_비밀을_쥔_세션은_싣지_않는다() {
        let a = feed_secret_everywhere(false);
        let dump = format!("{a:?}");
        assert!(!dump.contains("sk-abcdefghijklmnop12345"), "가리지 않은 비밀이 남았다: {dump}");
        assert_eq!(a.todos.iter().map(|todo| todo.label.as_str()).collect::<Vec<_>>(), ["키 *** 넣기", "키 *** 돌리기"]);
        assert_eq!(a.subagents[0].description.as_deref(), Some("키 *** 확인"));
        assert_eq!(a.subagents[0].result.as_deref(), Some("찾은 키 ***"));
        assert_eq!(a.now.as_ref().unwrap().error.as_deref(), Some("인증 실패 ***|거절됨: 키 ***가 보입니다"));
        assert_eq!(a.last_message.as_deref(), Some("키는 *** 입니다"));

        let held = feed_secret_everywhere(true);
        let dump = format!("{held:?}");
        assert!(!dump.contains("sk-abcdefghijklmnop12345"), "{dump}");
        assert!(held.todos.is_empty() && held.last_message.is_none() && held.now.as_ref().unwrap().error.is_none(), "{dump}");
        assert!(held.subagents[0].description.is_none() && held.subagents[0].result.is_none(), "{dump}");
    }

    #[test]
    fn 도구_대상은_작업_폴더_기준으로_줄이고_자격_증명은_가린다() {
        let mut activity = Activity::new();
        activity.note_tool_use(&input(r#"{"tool_name":"Write","cwd":"/w/s","tool_input":{"file_path":"/w/s/app/hello.txt"},"tool_use_id":"t1"}"#), 1000, false);
        let view = activity.view(2000).unwrap();
        assert_eq!(jangseung_guard::js_json::stringify(&view.now.unwrap()), r#"{"tool":"Write","target":"app/hello.txt","at":"1970-01-01T00:00:01.000Z"}"#);
        // 작업 폴더 밖의 경로는 그대로다
        activity.note_tool_use(&input(r#"{"tool_name":"Read","cwd":"/w/s","tool_input":{"file_path":"/etc/hosts"}}"#), 1000, false);
        assert_eq!(activity.now.as_ref().unwrap().target.as_deref(), Some("/etc/hosts"));
        for (command, want) in [
            ("curl -H 'Authorization: Bearer abcdefgh12345' https://x", "curl -H 'Authorization: ***"),
            ("export API_KEY=hunter2 && run", "export API_KEY=*** && run"),
            ("git clone https://user:pw@host/repo", "git clone https://***@host/repo"),
            ("echo sk-abcdefghijklmnop12345", "echo ***"),
            ("echo password: \"a b\" ok", "echo password: *** ok"),
        ] {
            let mut activity = Activity::new();
            let hook = format!(r#"{{"tool_name":"Bash","tool_input":{{"command":{}}}}}"#, jangseung_guard::js::json_quote(command));
            activity.note_tool_use(&input(&hook), 0, false);
            assert_eq!(activity.now.unwrap().target.as_deref(), Some(want), "{command}");
        }
    }

    #[test]
    fn 개인_키_조각과_비밀을_쥔_세션은_대상을_싣지_않는다() {
        let mut activity = Activity::new();
        activity.note_tool_use(&input(r#"{"tool_name":"Bash","tool_input":{"command":"echo ----PRIVATE KEY-----"}}"#), 0, false);
        assert_eq!(activity.now.as_ref().unwrap().target, None);
        let mut activity = Activity::new();
        activity.note_tool_use(&input(r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#), 0, true);
        assert_eq!(activity.now.as_ref().unwrap().target, None);
        assert_eq!(activity.now.as_ref().unwrap().tool, "Bash");
    }

    #[test]
    fn 도구_끝_훅을_받은_뒤에만_running을_싣고_턴이_끝나면_지운다() {
        let mut activity = Activity::new();
        activity.note_turn_started(1000);
        activity.note_tool_use(&input(r#"{"tool_name":"Bash","tool_input":{"command":"ls"},"tool_use_id":"a"}"#), 2000, false);
        let text = |activity: &Activity| jangseung_guard::js_json::stringify(&activity.view(3000).unwrap().now.unwrap());
        assert!(!text(&activity).contains("running"));
        activity.note_hook(&input(r#"{"hook_event_name":"PostToolUseFailure","tool_use_id":"a","tool_name":"Bash","error":"첫 줄\n둘째"}"#), 2500, false);
        assert_eq!(text(&activity), r#"{"tool":"Bash","target":"ls","at":"1970-01-01T00:00:02.000Z","error":"첫 줄","running":false}"#);
        activity.note_turn_ended(&input(r#"{"last_assistant_message":"  고쳤습니다.  "}"#), 4000, false);
        let view = activity.view(5000).unwrap();
        assert_eq!((view.now, view.working_since, view.last_message.as_deref()), (None, None, Some("고쳤습니다.")));
    }

    #[test]
    fn 거절은_센다() {
        let mut activity = Activity::new();
        activity.note_tool_use(&input(r#"{"tool_name":"Write","tool_input":{"file_path":"a"},"tool_use_id":"w"}"#), 1000, false);
        activity.note_tool_denied(&input(r#"{"tool_name":"Write","tool_use_id":"w"}"#), "[jangseung] 보호 경로입니다", 1500, false);
        let view = activity.view(2000).unwrap();
        assert_eq!(view.turn_denied, 1);
        assert_eq!(jangseung_guard::js_json::stringify(&view.now.unwrap()), r#"{"tool":"Write","target":"a","at":"1970-01-01T00:00:01.000Z","error":"거절됨: 보호 경로입니다","running":false}"#);
        activity.note_turn_started(3000);
        assert_eq!(activity.view(3000).unwrap().turn_denied, 0);
    }

    #[test]
    fn 서브에이전트와_할_일과_상태_줄을_센다() {
        let mut activity = Activity::new();
        activity.note_tool_use(&input(r#"{"tool_name":"Agent","tool_input":{"subagent_type":"Explore","description":"찾기"}}"#), 1000, false);
        activity.note_hook(&input(r#"{"hook_event_name":"SubagentStart","agent_id":"x1","agent_type":"Explore"}"#), 1100, false);
        activity.note_hook(&input(r#"{"hook_event_name":"TaskCreated","task_id":"t","task_subject":"일"}"#), 1200, false);
        activity.note_tool_use(&input(r#"{"tool_name":"TodoWrite","tool_input":{"todos":[{"status":"in_progress","content":"읽기","activeForm":"읽는 중"},{"status":"completed","content":"끝"}]}}"#), 1300, false);
        activity.note_statusline(&input(r#"{"model":{"id":"claude-a"},"context_window":{"used_percentage":12.5,"context_window_size":200000,"current_usage":{"input_tokens":1,"cache_creation_input_tokens":2,"cache_read_input_tokens":3}},"cost":{"total_cost_usd":0.5},"effort":{"level":"high"}}"#));
        activity.note_statusline(&input(r#"{"model":{"id":"claude-b"}}"#));
        let view = activity.view(2000).unwrap();
        assert_eq!(view.subagents.len(), 1);
        assert_eq!(view.subagents[0].description.as_deref(), Some("찾기"));
        assert_eq!(jangseung_guard::js_json::stringify(&view.todos.unwrap()), r#"{"done":1,"total":2,"current":"읽는 중"}"#);
        assert_eq!(jangseung_guard::js_json::stringify(&view.context.unwrap()), r#"{"usedPct":12.5,"used":6,"size":200000}"#);
        // 둘째 상태 줄은 effort 없이 모델 객체만 와서 지원하지 않는 모델로 바뀐 것이다
        assert_eq!(jangseung_guard::js_json::stringify(&view.usage.unwrap()), r#"{"costUsd":0.5}"#);
        assert_eq!((view.model.as_deref(), view.model_change), (Some("claude-b"), Some(("claude-a".to_owned(), "claude-b".to_owned()))));
        activity.note_cli_ended();
        assert_eq!(activity.view(2000).unwrap().subagents[0].state, SubagentState::Done);
    }
}
