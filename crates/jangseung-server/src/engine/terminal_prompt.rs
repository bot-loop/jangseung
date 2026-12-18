//! 터미널 요청 시작(UserPromptSubmit) 처리기(H3, ADR-282, #1612). `apps/studio/lib/server/sessions.ts`의 `terminalGatewayHandlers`의 `prompt` 갈래
//! (`noteTerminalBusy` → `closeHumanPrompt` → `noteSessionTerminalCli`)와 `terminalPromptSubmitted`(7323~7385), 그 판정이 읽는 `terminalBudgetMessage`·`startLimitMessage`를 옮겼다.
//! 판정은 새로 짜지 않았다: 요청 글 분류(`classify_prompt`)·결정(`decide_prompt`)·읽기만 표시(`read_only_after_work`)·확인 선언 변경 허용(`takes_check_changes`)·토큰 한도(`limits::judge`)·글(`terminal_text`)은
//! 이미 Rust에 있는 것을 부른다. 이 모듈이 하는 일은 그 판정의 **사실을 읽고 순서대로 부르는 것**이다.
//!
//! **어디에도 잇지 않았다**: 처리기(`TerminalHooks::prompt`)는 만들었지만 열기(`terminal_route`의 501)는 그대로다(E2). 시험만 이 처리기를 부른다.
//!
//! # 막는 쪽/여는 쪽
//! 이 모듈의 판정은 모두 **막는 쪽**이다(요청 거절·열지 않음). 모르는 입력은 허용이 아니라 `Err`다. 처리기가 `Err`를 내면 관문이 막는 답(`FAILED_PROMPT_BLOCK`)을 낸다.
//! - 토큰 한도: 세션 한도를 먼저 보고(파일을 읽지 않는다), 사람 한도는 설정 → 사용량 파일 순으로 읽는다. **설정이 없을 때만** 확인을 건너뛴다.
//!   설정이 틀렸거나(양의 정수가 아님) 기간 이름이 틀렸거나 사용량 파일을 읽지 못했거나 사용량 폴더·오늘 날짜를 정하지 못하면 `Err`다(Node는 던진다).
//!   "없음"을 판정하는 읽기는 환경 변수 값이고, 이 값은 `Env` 스냅샷(`auth::ENV_KEYS`)에 이름이 있어야 읽힌다: 이름이 빠지면 한도가 조용히 꺼지므로 `auth`의 시험이 이름을 고정한다.
//! - 읽기만으로 바뀌는 이어 붙임: `read_only`를 **먼저** 세우고(N1) 지문을 기다린다. 지문·변경 목록을 읽지 못하면 `Err`(지문)이거나 "있는 것으로"(변경 목록)다.
//!   기다린 뒤 그 실행이 아직 열려 있는지 다시 본다: 닫혔으면 읽기만 표시가 닫힌 실행에 붙은 것이라 다음 도구가 연 새 실행에 이어지지 않으므로 `Err`로 요청을 막는다(Node에는 없는 칸).
//!
//! # Node와 다르게 한 점
//! 1. 이어 붙임에서 기다린 뒤 실행이 닫혔으면 `Err`다(위). Node는 닫힌 실행에 표시만 남기고 요청을 보낸다.
//! 2. 읽기만 지문은 **먼저 잡은 것을 지킨다**: 기다린 뒤 이미 다른 요청이 지문을 세웠으면 덮어쓰지 않는다(Node의 `??=`는 기다린 값으로 덮는다. 나중 지문으로 덮으면 사이의 변경이 "바뀐 것 없음"이 된다).
//! 3. 요청 글을 자를 때 서로게이트 쌍 가운데를 자르면 U+FFFD가 된다(Node는 짝 없는 서로게이트가 남는다. Rust 문자열은 담지 못하고, Node 경계도 같은 규칙이다).
//! 4. 처리 전체를 `tokio::spawn`으로 돌린다: 훅 연결이 끊겨도 **끝까지 돈다**(Node와 같다). 열기만 되돌리면 CLI는 요청이 열린 실행 없이 이어져(훅 스크립트가 닿지 못함을 경고로만 읽는다)
//!    첫 도구가 연 실행은 읽기만·확인 선언 변경 허용을 모른다. 끝까지 돌리면 응답이 없어도 실행이 열려 턴 끝이 검증한다. 되돌릴 일은 열기 안의 `Rollback`이 맡는다(오류·패닉).
//! 5. Git 맞추기(`realignGitBeforeRun`)는 `close_revert::realign_before_run`이 한다(H6e-4, ADR-329): 턴 사이에 끼운 커밋은 풀고(`reset --soft`), 풀 수 없는 모양이면 보관본을 남기고 기억한 체크포인트로 되돌린다. 맞추지 못하면 `Err`다.
//!    기억한 Git이 없으면 Node처럼 건너뛴다. 원격 가져오기 기다림(`session.relaying`)은 이 엔진이 만든 세션에 없다.
//! 6. "쓰다 만 글"(`promptSubmitted` 갈래)은 훅 처리기(`terminal_hooks`)가 치운다(T7c, ADR-369). "지금 하는 일"(`noteTurnStarted`)은 옮기지 않았다(화면용, E6). CLI 표시(`note_cli(true)`)는 세션을 읽을 수 있을 때만 켠다(Node는 세션이 멈췄어도 켠다).
//! 7. 열기는 `claude-code`·이 컴퓨터 방식·작업 복사본·쓰기 범위 없음만 연다(E3·E5). 다른 것은 `Err`다.
//!
//! 이 모듈은 사람의 요청이 오는 훅이라 막는 판정이다. 감시 위반을 읽는 자리는 등록부가 이어지지 않았으면 "읽을 수 없음"을 위반으로 적어(턴 끝이 실패로 닫는다) 열린 쪽으로 틀리지 않게 한다.

use std::path::PathBuf;
use std::sync::Arc;

use jangseung_guard::js;
use jangseung_guard::js_json::{object, JsValue};
use jangseung_io::checkpoint_pending::pending_fingerprint;
use jangseung_io::checkpoint_remote::{Fail, Repo};
use jangseung_session::limits::{judge, Input, UserShare, Verdict};
use jangseung_session::terminal::classify::{classify_prompt, read_only_after_work};
use jangseung_session::terminal::prompt::{decide_prompt, PromptBlock, PromptDecision, PromptFacts};
use jangseung_session::terminal_text::{terminal_check_changes_note, SPEC_FILE, TERMINAL_READ_ONLY_NOTE, TERMINAL_UNDECIDED_DENY};
use jangseung_session::usage::user_usage;

use super::boot_run::LiveBoot;
use super::close_revert::{realign_before_run, EngineRevertEffects};
use super::serve::Shared;
use super::terminal_core::BoxFut;
use super::terminal_gateway::PromptOutcome;
use super::terminal_run::{
    begin_terminal_run, close_human_prompt, note_terminal_activity, note_terminal_busy, open_terminal_run, terminal_busy, ActiveRun, BeginOptions, Begun, EngineRunHost, RunEffects, RunError, RunHost,
};
use super::terminal_watch::WatchRegistry;
use super::terminal_verification::changes_outside_tools;
use crate::auth::{home_dir, Env};

/// `TERMINAL_REQUEST_LIMIT`: 요청 글을 세션 기록·실행 이름에 남길 때의 길이(UTF-16 코드 단위)
pub const TERMINAL_REQUEST_LIMIT: usize = 8000;

// ───────────────────────── 글 다듬기 ─────────────────────────

/// `clipText(text, limit)`: 길이(UTF-16 코드 단위)가 `limit`을 넘으면 앞 `limit`개 + `… (N자 줄임)`. 서로게이트 쌍 가운데를 자르면 U+FFFD가 된다(위 3)
pub fn clip_text(text: &str, limit: usize) -> String {
    let length = js::utf16_len(text);
    if length > limit {
        format!("{}… ({}자 줄임)", js::truncate_utf16(text, limit), length - limit)
    } else {
        text.to_owned()
    }
}

/// `formatTokenCount`: `new Intl.NumberFormat('ko-KR', { notation: 'compact', maximumFractionDigits: 1 }).format(count)`.
/// 0 이상의 정수만 다룬다(1000 미만은 그대로, 천·만·억·조 단위, 소수 첫째 자리까지 반올림(올림 쪽), 조는 더 큰 단위가 없어 다섯 자리부터 천 단위 쉼표). 그 밖(음수·소수·무한·2^53 초과)은 `Err`다:
/// 이 글은 거절하는 글에만 쓰이므로 `Err`여도 요청은 막힌다
pub fn format_token_count(count: f64) -> Result<String, String> {
    const UNITS: [(u128, &str); 4] = [(1_000_000_000_000, "조"), (100_000_000, "억"), (10_000, "만"), (1_000, "천")];
    if !(count.is_finite() && count >= 0.0 && count.fract() == 0.0 && count <= 9_007_199_254_740_992.0) {
        return Err(format!("토큰 수를 글로 쓰지 못했습니다: {count}"));
    }
    let n = count as u128;
    if n < 1_000 {
        return Ok(n.to_string());
    }
    // 가장 큰 단위부터: 반올림한 값이 한 칸 위 단위의 문턱에 닿으면 그 단위로 올린다(9950 → 1만)
    let mut index = UNITS.iter().position(|(unit, _)| n >= *unit).unwrap_or(UNITS.len() - 1);
    loop {
        let (unit, name) = UNITS[index];
        let tenths = (n * 10 + unit / 2) / unit;
        if index > 0 && tenths * unit >= UNITS[index - 1].0 * 10 {
            index -= 1;
            continue;
        }
        let (whole, fraction) = (tenths / 10, tenths % 10);
        let digits = whole.to_string();
        let mut grouped = String::new();
        // ICU의 한국어는 다섯 자리부터 쉼표를 쓴다(1000만, 10,000조)
        for (at, digit) in digits.chars().enumerate() {
            if digits.len() >= 5 && at > 0 && (digits.len() - at) % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(digit);
        }
        return Ok(if fraction == 0 { format!("{grouped}{name}") } else { format!("{grouped}.{fraction}{name}") });
    }
}

// ───────────────────────── 토큰 한도 설정 ─────────────────────────

/// `UsageWindow`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageWindow {
    Day,
    Month,
}

/// `UserLimitSetting`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UserLimitSetting {
    pub limit: f64,
    pub window: UsageWindow,
}

/// `parsePositiveInteger`: 비우면 없음. 앞뒤 빈칸을 자르고 밑줄을 지운 뒤 숫자만이고 0보다 커야 한다. 아니면 던진다(오타가 조용히 "한도 없음"이 되지 않게)
pub fn parse_positive_integer(value: Option<&str>, name: &str) -> Result<Option<f64>, String> {
    let Some(value) = value else { return Ok(None) };
    let text = js::trim(value).replace('_', "");
    if text.is_empty() {
        return Ok(None);
    }
    let number = if text.bytes().all(|byte| byte.is_ascii_digit()) { text.parse::<f64>().ok() } else { None };
    match number {
        Some(number) if number > 0.0 => Ok(Some(number)),
        _ => Err(format!("{name}는 양의 정수여야 합니다 (지금 값: {value})")),
    }
}

/// `parseUsageWindow`: 비우면 하루. `day`·`month`(대소문자 무시) 말고는 던진다
pub fn parse_usage_window(value: Option<&str>) -> Result<UsageWindow, String> {
    let Some(value) = value else { return Ok(UsageWindow::Day) };
    let text = js::trim(value).to_lowercase();
    match text.as_str() {
        "" | "day" => Ok(UsageWindow::Day),
        "month" => Ok(UsageWindow::Month),
        _ => Err(format!("JANGSEUNG_USER_TOKEN_WINDOW는 day 또는 month여야 합니다 (지금 값: {value})")),
    }
}

/// `userLimitSetting(by)`: 누가 보냈는지 모르면 없다. 한도를 정하지 않았으면 없다. 설정이 잘못됐으면 `Err`
pub fn user_limit_setting(get: &dyn Fn(&str) -> Option<String>, by: Option<&str>) -> Result<Option<UserLimitSetting>, String> {
    if by.is_none_or(str::is_empty) {
        return Ok(None);
    }
    let Some(limit) = parse_positive_integer(get("JANGSEUNG_USER_TOKEN_LIMIT").as_deref(), "JANGSEUNG_USER_TOKEN_LIMIT")? else { return Ok(None) };
    let window = parse_usage_window(get("JANGSEUNG_USER_TOKEN_WINDOW").as_deref())?;
    Ok(Some(UserLimitSetting { limit, window }))
}

/// `describeWindow`
pub(super) fn describe_window(window: UsageWindow) -> &'static str {
    match window {
        UsageWindow::Day => "오늘",
        UsageWindow::Month => "이번 달",
    }
}

/// `periodKey(window, at)`: 서버가 있는 곳의 날짜(`2026-09-12` 또는 `2026-09`)
pub fn period_key(window: UsageWindow, year: i64, month: u32, day: u32) -> String {
    match window {
        UsageWindow::Month => format!("{year}-{month:02}"),
        UsageWindow::Day => format!("{year}-{month:02}-{day:02}"),
    }
}

/// 그 시각의 이 서버 지역 날짜(년, 월, 일). JS의 `getFullYear`·`getMonth`·`getDate`와 같은 규칙(`TZ`)이다. 못 읽으면 `Err`
pub fn local_date(epoch_ms: u64) -> Result<(i64, u32, u32), String> {
    let seconds = libc::time_t::try_from(epoch_ms / 1000).map_err(|_| "오늘 날짜를 정하지 못했습니다".to_owned())?;
    // SAFETY: `tm`은 0으로 채운 값이고 `localtime_r`은 두 포인터를 이 호출 동안만 쓴다
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    let filled = unsafe { libc::localtime_r(&seconds, &mut parts) };
    if filled.is_null() {
        return Err("오늘 날짜를 정하지 못했습니다".to_owned());
    }
    Ok((i64::from(parts.tm_year) + 1900, u32::try_from(parts.tm_mon + 1).unwrap_or(0), u32::try_from(parts.tm_mday).unwrap_or(0)))
}

// ───────────────────────── 사용량 ─────────────────────────

/// 사람이 이 기간에 쓴 토큰 수를 읽는 자리(`userTokens`). 읽을 수 없으면 `Err`다(한도가 조용히 꺼지지 않게)
pub trait UsageSource: Send + Sync {
    fn user_tokens(&self, user: &str, period: &str) -> Result<f64, String>;
}

/// 사용량 폴더(`usageStateDir()`): `JANGSEUNG_USAGE_DIR` 또는 `$HOME/.cache/{jangseung|b-studio}/usage`(자리 고르기는 `jangseung_guard::data_dir`). 상대 경로는 Node와 기준이 달라(Node는 시작할 때 작업 폴더를 `apps/studio`로 바꾼다) 정하지 못한 것으로 보고 `Err`다
pub fn usage_dir(env: &Env) -> Result<PathBuf, String> {
    let raw = match env.get("JANGSEUNG_USAGE_DIR") {
        Some(dir) => dir.to_owned(),
        None => {
            let home = home_dir(env).ok_or_else(|| "사용량 폴더를 정하지 못했습니다(HOME을 읽지 못했습니다)".to_owned())?;
            jangseung_guard::data_dir::pick_cache(&home, "usage")
        }
    };
    // 빈 값은 Node의 `path.resolve('')`(작업 폴더)이고 상대 경로는 기준이 다르다: 정하지 못한 것으로 본다
    if raw.is_empty() || !jangseung_guard::node_path::is_absolute(&raw) {
        return Err(format!("사용량 폴더가 절대 경로가 아니어서 정하지 못했습니다: {raw}"));
    }
    Ok(PathBuf::from(jangseung_guard::node_path::resolve("/", &[&raw])))
}

/// 부를 때마다 환경에서 폴더를 정해 읽는다. 폴더는 한도가 있을 때만 필요하다(Node의 `usageStateDir()`도 그때만 불린다): 정하지 못하면 그 부름이 `Err`다
pub struct EnvUsage {
    env: Env,
}

impl EnvUsage {
    pub fn new(env: Env) -> Self {
        EnvUsage { env }
    }
}

impl UsageSource for EnvUsage {
    fn user_tokens(&self, user: &str, period: &str) -> Result<f64, String> {
        FileUsage::new(usage_dir(&self.env)?).user_tokens(user, period)
    }
}

/// 파일 하나(`tokens.json`)의 읽기. 읽기는 Node와 같은 함수(`jangseung_session::usage`)다
pub struct FileUsage {
    dir: PathBuf,
}

impl FileUsage {
    pub fn new(dir: PathBuf) -> Self {
        FileUsage { dir }
    }
}

impl UsageSource for FileUsage {
    fn user_tokens(&self, user: &str, period: &str) -> Result<f64, String> {
        Ok(user_usage(&self.dir, period, user)?.map_or(0.0, |usage| usage.total()))
    }
}

// ───────────────────────── 토큰 한도 글 ─────────────────────────

/// 세션 합계(`totalTokens(session.snapshot.tokens)`): 없으면 0, 네 값 가운데 수가 아닌 것이 있으면 NaN(판정이 넘은 것으로 본다)
pub fn total_tokens(tokens: Option<&JsValue>) -> f64 {
    let Some(tokens) = tokens else { return 0.0 };
    ["inputTokens", "outputTokens", "cacheReadTokens", "cacheWriteTokens"]
        .iter()
        .map(|key| match tokens.prop(key) {
            Some(JsValue::Num(number)) => *number,
            _ => f64::NAN,
        })
        .sum()
}

/// `startLimitMessage(session, by)`: 세션·사람 토큰 한도에 이미 닿았으면 새 요청을 거절하는 글. 넘지 않았으면 `None`.
/// 사람별 사용량을 읽지 못하면(설정 오류 포함) `Err`다
pub fn start_limit_message(
    get: &dyn Fn(&str) -> Option<String>,
    now_ms: u64,
    session_tokens: f64,
    session_limit: Option<f64>,
    by: Option<&str>,
    usage: &dyn UsageSource,
) -> Result<Option<String>, String> {
    let verdict = judge_limits(get, now_ms, session_tokens, session_limit, by, usage)?;
    match verdict {
        Verdict::Session => Ok(Some(format!(
            "이 세션은 토큰 한도({})에 도달해 새 요청을 받지 않습니다. 새 세션을 시작해 이어서 작업하세요",
            format_token_count(session_limit.unwrap_or(0.0))?
        ))),
        Verdict::User => {
            let personal = user_limit_setting(get, by)?;
            let (window, limit) = personal.map_or((UsageWindow::Day, 0.0), |setting| (setting.window, setting.limit));
            Ok(Some(format!("{} 쓸 수 있는 토큰 한도({})에 도달해 새 요청을 받지 않습니다. 기간이 바뀐 뒤에 다시 요청하세요", describe_window(window), format_token_count(limit)?)))
        }
        Verdict::Within => Ok(None),
    }
}

/// `judgeLimits`: 세션 한도가 먼저이고(그때는 파일을 읽지 않는다), 사람 한도는 설정 → 파일의 사람 합계 순으로 읽는다
fn judge_limits(get: &dyn Fn(&str) -> Option<String>, now_ms: u64, session_tokens: f64, session_limit: Option<f64>, by: Option<&str>, usage: &dyn UsageSource) -> Result<Verdict, String> {
    if judge(&Input { session_total: session_tokens, session_limit, user: None }) == Verdict::Session {
        return Ok(Verdict::Session);
    }
    let Some(setting) = user_limit_setting(get, by)? else { return Ok(Verdict::Within) };
    let Some(by) = by else { return Ok(Verdict::Within) };
    let (year, month, day) = local_date(now_ms)?;
    let file_total = usage.user_tokens(by, &period_key(setting.window, year, month, day))?;
    Ok(judge(&Input { session_total: session_tokens, session_limit, user: Some(UserShare { limit: setting.limit, file_total, saved: 0.0, accum: 0.0 }) }))
}

// ───────────────────────── 처리 ─────────────────────────

/// 요청 시작이 세션에서 읽고 쓰는 것(`RunHost`에 더해)
pub trait PromptHost: RunHost {
    /// `session.terminalLabel = prompt`
    fn set_label(&self, label: &str);
    /// `session.terminalNotes?.splice(0) ?? []`
    fn take_notes(&self) -> Vec<String>;
    /// `session.snapshot.tokenLimit`. 한도가 없으면 `Ok(None)`. 읽지 못하는 꼴이면 `Err`
    fn session_token_limit(&self) -> Result<Option<f64>, String>;
}

/// 요청 시작이 기다리는 것(`RunEffects`에 더해)
pub trait PromptEffects: RunEffects {
    /// `changesOutsideTools(session)`: 도구를 거치지 않고 바뀐 파일(추적 파일과 생성 파일)이 하나라도 있는가. 읽지 못하면 `Err`
    fn changes_outside_tools(&self) -> BoxFut<'_, Result<bool, String>>;
}

/// 스냅샷의 `tokenLimit`: 없으면 한도 없음, 수면 그 값, 그 밖의 꼴은 읽지 못한 것이라 `Err`다(한도가 조용히 꺼지지 않게)
pub fn session_limit_from(value: Option<&JsValue>) -> Result<Option<f64>, String> {
    match value {
        None => Ok(None),
        Some(JsValue::Num(limit)) => Ok(Some(*limit)),
        Some(_) => Err("세션의 토큰 한도 값을 읽지 못했습니다".to_owned()),
    }
}

/// 판정에 넣을 한도 글. 요청 시작이 한도를 읽을 때 쓴다(`terminalBudgetMessage`)
pub(super) fn budget_message(host: &dyn PromptHost, usage: &dyn UsageSource) -> Result<Option<String>, String> {
    let get = |name: &str| host.env_var(name);
    let session_limit = host.session_token_limit()?;
    let owner = host.owner();
    start_limit_message(&get, host.now_ms(), total_tokens(host.tokens().as_ref()), session_limit, owner.as_deref(), usage)
}

pub(super) fn run_error(error: RunError) -> String {
    match error {
        RunError::Unsupported(reason) | RunError::Failed(reason) => reason,
    }
}

/// 이어 붙임이 끝났을 때 그 실행이 아직 열려 있는가(같은 실행이어야 한다)
fn still_open(host: &dyn RunHost, run: &Arc<ActiveRun>) -> bool {
    open_terminal_run(host).is_some_and(|open| Arc::ptr_eq(&open, run))
}

/// `terminalPromptSubmitted`. `prompt`는 훅 입력의 `prompt`(글이 아니면 `None`). 호출자가 세션을 읽을 수 있는지(`terminalSession`)를 먼저 확인했다.
/// 세션을 읽을 수 없거나 한도·지문·열기가 실패하면 `Err`다(관문이 막는 답을 낸다)
pub async fn prompt_submitted(host: Arc<dyn PromptHost>, effects: Arc<dyn PromptEffects>, usage: Arc<dyn UsageSource>, prompt: Option<String>) -> Result<PromptOutcome, String> {
    // 분류는 자르기 전의 원문에서 한다(읽기만 표시는 앞에서 읽는다). 글이 아니거나 분류 뒤 글이 비면 아무것도 하지 않는다(Node와 같다)
    let Some(classified) = prompt.as_deref().map(classify_prompt) else { return Ok(PromptOutcome::default()) };
    let request = clip_text(&classified.unwrapped, TERMINAL_REQUEST_LIMIT);
    if request.is_empty() {
        return Ok(PromptOutcome::default());
    }
    // 마지막 요청 글: 판정 앞에서 세우고 거절·`/` 명령에도 남는다
    host.set_label(&request);
    let run_host: &dyn RunHost = &*host;
    // 사실은 이 자리에서 한꺼번에 읽는다. 바쁨·한도는 앞 칸에서 끝나면 읽지 않는다
    let opened = open_terminal_run(run_host);
    let busy = if opened.is_some() { None } else { terminal_busy(run_host) };
    let slash = classified.slash_command;
    let budget = if opened.is_some() || busy.is_some() || slash { None } else { budget_message(&*host, &*usage)? };
    let decision = decide_prompt(&PromptFacts {
        open_run: opened.is_some(),
        run_read_only: opened.as_ref().is_some_and(|run| run.terminal().read_only),
        prompt_read_only: classified.read_only,
        busy: busy.is_some(),
        slash,
        budget: budget.is_some(),
    });
    match (decision, opened) {
        (PromptDecision::Attach { mark_read_only, read_only }, Some(run)) => attach(&*host, &*effects, &run, &request, mark_read_only, read_only).await,
        // `/` 명령은 CLI 안에서 끝나는 것이 많다. 실행은 작업이 시작될 때 연다
        (PromptDecision::Nothing, _) => Ok(PromptOutcome::default()),
        (PromptDecision::Open, _) => open(&*host, &*effects, &request, classified.read_only).await,
        // 막는 쪽: 바쁨과 토큰 한도는 요청을 거절한다. 여는 것은 `Open` 하나뿐이고 그 밖의 결정은 거절이다
        (PromptDecision::Block(kind), _) => Ok(PromptOutcome { blocked: Some(blocked_text(kind, budget, busy)), note: None }),
        (PromptDecision::Attach { .. }, None) => Ok(PromptOutcome { blocked: Some(TERMINAL_UNDECIDED_DENY.to_owned()), note: None }),
    }
}

fn blocked_text(kind: PromptBlock, budget: Option<String>, busy: Option<String>) -> String {
    match kind {
        PromptBlock::Budget => budget,
        PromptBlock::Busy => busy,
    }
    .filter(|text| !text.is_empty())
    .unwrap_or_else(|| TERMINAL_UNDECIDED_DENY.to_owned())
}

/// 열린 실행에 이어 붙인다
async fn attach(host: &dyn PromptHost, effects: &dyn PromptEffects, run: &Arc<ActiveRun>, request: &str, mark_read_only: bool, read_only: bool) -> Result<PromptOutcome, String> {
    let run_host: &dyn RunHost = host;
    // 앞 요청이 끝나지 않았다(사용자가 도중에 끊고 다시 말했다). 같은 실행에 잇는다: 변경 전 기준이 그대로 유지된다
    run_host.emit(&object(vec![
        ("type", Some(JsValue::str("terminal_prompt"))),
        ("runId", Some(JsValue::str(&run.id))),
        ("text", Some(JsValue::str(request))),
        ("at", Some(JsValue::str(run_host.iso_now()))),
    ]));
    note_terminal_activity(run_host, run);
    if mark_read_only {
        // 읽기만을 **먼저** 세운다(N1). 아래의 지문·변경 목록 읽기는 기다림이다: 기다린 뒤에 세우면 그 사이 온 쓰기 직전 훅이 허용된다(여는 쪽).
        // 지문을 읽지 못해도 읽기만은 켜진 채 남고 요청은 막힌다(`Err`). 턴 끝은 지문이 없으면 확인하지 못한 것으로 닫는다
        let was_read_only = {
            let mut state = run.terminal();
            std::mem::replace(&mut state.read_only, true)
        };
        let needs_fingerprint = run.terminal().read_only_fingerprint.is_none();
        if needs_fingerprint {
            let fingerprint = effects.pending_fingerprint().await?;
            // 먼저 잡은 지문을 지킨다(위 2)
            let mut state = run.terminal();
            if state.read_only_fingerprint.is_none() {
                state.read_only_fingerprint = Some(fingerprint);
            }
        }
        // 앞선 변경이 있는 실행에 이어 켜지는가는 켜는 줄에서 읽는다. 읽지 못하면 있는 것으로 본다(지름길 대신 게이트로 간다, 막는 쪽)
        if !was_read_only {
            let changed_before = effects.changes_outside_tools().await.ok();
            if read_only_after_work(false, run.verification_started(), changed_before) {
                run.terminal().read_only_after_work = true;
            }
        }
    }
    // 기다리는 사이 실행이 닫혔으면 표시가 닫힌 실행에 붙었다: 요청을 막는다(위 1)
    if !still_open(run_host, run) {
        return Err("요청을 이어 붙이는 사이 실행이 닫혀 읽기만 표시를 지킬 수 없어 보내지 않았습니다".to_owned());
    }
    let now_read_only = run.terminal().read_only;
    Ok(PromptOutcome { blocked: None, note: (now_read_only || read_only).then(|| TERMINAL_READ_ONLY_NOTE.to_owned()) })
}

/// 새 실행을 연다
async fn open(host: &dyn PromptHost, effects: &dyn PromptEffects, request: &str, read_only: bool) -> Result<PromptOutcome, String> {
    let run_host: &dyn RunHost = host;
    let begun = begin_terminal_run(run_host, effects, request, BeginOptions { from_prompt: true, read_only: Some(read_only) }).await.map_err(run_error)?;
    let run = match begun {
        Begun::Busy(text) => return Ok(PromptOutcome { blocked: Some(text), note: None }),
        Begun::Opened(run) => run,
    };
    // CLI가 모르는 채 되돌려진 변경이 있으면 이 요청의 맥락에 덧붙여 알린다(한 번만). 읽기만 글 → 확인 선언 변경 허용 글 순서다
    let mut notes = host.take_notes();
    let (read_only, allow_check_changes) = {
        let state = run.terminal();
        (state.read_only, state.allow_check_changes)
    };
    if read_only {
        notes.push(TERMINAL_READ_ONLY_NOTE.to_owned());
    }
    if allow_check_changes {
        notes.push(terminal_check_changes_note(SPEC_FILE));
    }
    Ok(PromptOutcome { blocked: None, note: (!notes.is_empty()).then(|| notes.join("\n")) })
}

/// 훅 하나의 앞 효과(`noteTerminalBusy`·`closeHumanPrompt`)
pub fn note_prompt_arrived(host: &dyn RunHost) {
    note_terminal_busy(host);
    close_human_prompt(host, None);
}

// ───────────────────────── 엔진 연결 ─────────────────────────

impl PromptHost for EngineRunHost {
    fn set_label(&self, label: &str) {
        self.boot().set_terminal_label(label);
        // 새 요청(턴)이 시작됐다: 화면의 "지금 하는 일"을 지우고 몇 분째인지 센다(`noteTurnStarted`, #933). 마지막 요청 글을 세운 바로 다음이다
        self.boot().activity().note_turn_started(i64::try_from(self.now_ms()).unwrap_or(i64::MAX));
    }

    fn take_notes(&self) -> Vec<String> {
        self.boot().take_terminal_notes()
    }

    fn session_token_limit(&self) -> Result<Option<f64>, String> {
        match self.with_snapshot(|snapshot| snapshot.prop("tokenLimit").cloned()) {
            None => Err("세션 스냅샷을 읽지 못했습니다".to_owned()),
            Some(value) => session_limit_from(value.as_ref()),
        }
    }
}

pub(super) fn fail_text(fail: &Fail) -> String {
    match fail {
        Fail::Checkpoint(message) | Fail::Io(message) => message.clone(),
        other => format!("{other:?}"),
    }
}

/// 진짜 세션의 기다리는 효과. 체크포인트 저장소(`boot.checked_repo()`)의 Git·작업 트리와 터미널의 감시 등록부를 읽는다
pub struct EnginePromptEffects {
    boot: Arc<LiveBoot>,
    shared: Shared,
    id: String,
    /// 열린 터미널의 감시 등록부. 이어지지 않았으면(`None`) 감시를 읽을 수 없는 것이고, 실행에 위반으로 적는다
    watches: Option<Arc<WatchRegistry>>,
}

impl EnginePromptEffects {
    pub fn new(boot: Arc<LiveBoot>, shared: Shared, id: &str, watches: Option<Arc<WatchRegistry>>) -> Self {
        EnginePromptEffects { boot, shared, id: id.to_owned(), watches }
    }

    /// 체크포인트 저장소(`session.checkpoints`): 작업 복사본의 Git. 변경 전 기준 만들기(H4e)와 같은 함수로 연다.
    /// 내 폴더 방식은 사용자 폴더 자리를 먼저 본다(바뀌었으면 `Err`, git을 부르지 않는다)
    fn repo(&self) -> Result<Repo, String> {
        self.boot.checked_repo()
    }
}

impl RunEffects for EnginePromptEffects {
    /// 이 엔진이 만든 세션에는 원격 가져오기를 기다릴 것이 없다(`relaying`은 가져오기 라우트만 늘린다. 이 엔진은 그 라우트를 열지 않았다)
    fn relaying(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    /// `realignGitBeforeRun`(H6e-4, ADR-329): 기억한 Git이 없으면 건너뛴다(Node와 같다). 있으면 `realign_before_run`이 맞춘다 — 턴 사이에 끼운 커밋은 풀고, 풀 수 없는 모양이면
    /// 보관본을 남기고 기억한 체크포인트로 되돌린다. 맞추지 못하면 `Err`라 열지 않는다
    fn realign_git(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async move { realign_before_run(&EngineRevertEffects::new(self.boot.clone(), self.shared.clone(), &self.id)).await })
    }

    /// `saveLocalEdits(session)`(ADR-353): 내 폴더 방식이 아니면 아무것도 하지 않는다
    fn save_local_edits(&self) -> BoxFut<'_, Result<Option<JsValue>, String>> {
        Box::pin(async move { super::local_edits::save_local_edits(&self.boot, &self.shared, &self.id).await })
    }

    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async move {
            let mut repo = self.repo()?;
            pending_fingerprint(&mut repo).await.map_err(|fail| format!("작업 복사본의 지문을 읽지 못했습니다: {}", fail_text(&fail)))
        })
    }

    /// `liveWatchViolation`: 감시가 등록돼 있고 살아 있는 위반이 있으면 한 번 더 검사해 그 글. 등록부가 이어지지 않았거나 등록이 없으면 읽을 수 없는 것이므로 위반으로 적는다
    /// (열린 쪽으로 틀리지 않게. Node는 등록 없음을 "감시하지 않는 터미널"로 읽지만 턴 끝 `verify_watch`가 등록 없음을 문제로 읽으므로 같은 규칙으로 맞춘다, #1803 독립 검토)
    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>> {
        Box::pin(async move {
            let Some(registry) = &self.watches else { return Some("관문 감시의 등록부를 읽을 수 없어 확인하지 못했습니다".to_owned()) };
            // 감시는 샌드박스 id를 열쇠로 등록된다(`target.sandbox_id`). **다른 열쇠(세션 id)로 한 번 더 찾지 않는다**: 열쇠를 틀리게 등록한 감시를 이 세션의 것으로 읽으면 확인하지 않은 감시를 믿게 된다(ADR-339)
            let Some(control) = registry.get(self.boot.sandbox_id()) else { return Some(super::turn_front::WATCH_MISSING.to_owned()) };
            super::turn_front::live_watch_violation(&*control).await
        })
    }
}

impl PromptEffects for EnginePromptEffects {
    fn changes_outside_tools(&self) -> BoxFut<'_, Result<bool, String>> {
        Box::pin(async move {
            let mut repo = self.repo()?;
            Ok(!changes_outside_tools(&mut repo).await?.is_empty())
        })
    }
}
