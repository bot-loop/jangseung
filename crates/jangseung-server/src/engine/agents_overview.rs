//! 에이전트 목록(`GET /api/agents`·`GET /api/agents/stream`)의 집계(`apps/studio/lib/server/agents-overview.ts`의 `buildAgentOverview`·`evaluate`, ADR-341).
//! 세션을 한 목록으로 모으고 "지금 사람이 봐야 할 것"(개입 필요)을 먼저 세운다. 항목의 칸 순서와 값은 Node의 `evaluate`와 같다.
//!
//! **모르면 목록 전체가 `Err`(501)다.** 이 엔진이 같은 값을 확신할 수 없는 칸이 하나라도 있으면 그 칸만 비우지 않고 요청 전체를 닫는다(빈칸은 "없다"는 사실처럼 읽힌다).
//! 닫는 자리(`Err`의 까닭이 곧 응답 글이다):
//! - 작업 분해 계획·플릿 기록이 있다(기록 폴더에 `.json`이 하나라도 있거나, 폴더를 읽지 못하거나, 폴더가 상대 경로다). 이 엔진은 계획·플릿을 읽지 않는다. 없으면 Node가 "없다"로 내는 것과 같다.
//! - 단가를 정한 환경(`JANGSEUNG_PRICE_*`·`JANGSEUNG_TOKEN_PRICES_JSON`)에서 비용을 셀 기록(실행·에이전트 장부)이 있다(비용 합 `costUsd`). 단가가 없으면 CLI가 보고한 비용을 Node와 같게 더한다(`session_cli_cost_usd`, #1935).
//! - CLI가 보고한 비용의 기록이 Node가 그대로 더하지 못하는 모양이다(숫자가 아닌 `costUsd`, 객체가 아닌 `usage`, 글자가 아닌 `runId`).
//! - 저장 파일에서 되살린 에이전트 장부(`agentLedger`)가 있는 보관 세션(`restoreAgentLedger`를 옮기지 않았다).
//! - 토큰 한도(세션 한도·사람 한도)가 걸려 있다(`tokenLimitView`를 옮기지 않았다).
//! - 확인 필요(`needs_review`)로 읽히는 끝난 실행(요청과 확인의 어긋남 `mismatches`, `mismatchLine`을 옮기지 않았다).
//! - 스냅샷의 `terminalInferred`(끊은 턴 추정, 이 엔진은 만들지 않는다), 값의 모양이 Node가 던지는 모양(글자가 아닌 `label`·`lastRequest`·`updatedAt` 등).
//!
//! 칸마다 Node가 정보가 없을 때 내는 것과 같게 비운다: 작업 분해 레인·플릿(`group`)은 이 엔진에 없다. "쓰다 만 글"(`terminal.draft`)은 입력창에 되살리지 못한 글이 있을 때만 싣는다(ADR-369).
//! 잠금: 세션 표 잠금 아래서는 잎 잠금(터미널 칸, `LiveBoot`의 기억들)만 잡는다. 실행 칸(`RunSlot`)과 열린 실행의 상태(`run.terminal()`)는 표 잠금을 놓은 **뒤에** 읽는다
//! (`terminal_run`의 잠금 순서, #1849: 실행 열기가 실행 칸을 쥔 채 표를 잡는다). 그래서 스냅샷과 실행 칸에서 읽은 값(`runningSince`·게이트 반복 알림)은 한 순간의 값이 아니다.
//! 화면용 집계다: **막는 쪽도 여는 쪽도 아니다**(어떤 세션을 보여 줄지는 부르는 쪽이 `open_for`로 정한다. Node도 세션은 로그인한 모두에게 같은 집합이다).

use jangseung_guard::docker_format::strip_ansi;
use jangseung_guard::js::{is_js_whitespace, stable_sort_by, trim, trim_end, truncate_utf16, utf16_len};
use jangseung_guard::js_json::{object, JsValue};
use jangseung_guard::js_locale::locale_compare;
use jangseung_session::json_text::event_to_file;

use super::agents_pending::PendingFiles;
use super::serve::{locked, Shared};
use super::terminal_activity::{parse_iso_ms, ActivityView, Subagent, SubagentState};
use super::terminal_core::{Foreground, TerminalCore};
use crate::auth::Env;

/// 관제 화면이 세션마다 받는 최근 이벤트 수(`OVERVIEW_TAIL`)
const OVERVIEW_TAIL: usize = 40;
/// 제목은 요청 앞 이 글자 수로 줄인다
const TITLE_CHARS: usize = 80;
/// 개입 사유 한 줄은 이 글자 수로 줄인다
const REASON_CHARS: usize = 120;
/// 첫 요청을 넘긴 뒤 이만큼 지나도 CLI가 뜨지 않으면 시작 창에서 멈춘 것으로 본다(#966).
/// Node는 이 판정을 `start-screen.ts`의 `startScreenPending`으로 두고 시작 창 키 보내기(`POST …/terminal/start-keys`, #1873)도 같은 판정을 쓴다.
/// 이 엔진에는 그 길이 없다(없는 라우트라 키를 보내지 않는다: 닫는 쪽). 상태 표시의 "앞 프로세스가 셸이면 시작 창이 아니다"는 Node와 같게 둔다(`terminal_status`)
const START_PENDING_MS: u64 = 8_000;
const START_PENDING_MESSAGE: &str = "그 칸에서 폴더 신뢰 등 CLI 시작 창에 답하세요";

type Res<T> = Result<T, String>;

/// 계산한 목록. `items`는 정렬한 순서다
pub struct Overview {
    pub items: Vec<(String, JsValue)>,
    pub totals: JsValue,
}

/// 요청이 쓰는 도구 모음(표·터미널·환경·바꾼 파일 수 기억)
pub struct Ports<'a> {
    pub shared: &'a Shared,
    pub terminals: &'a TerminalCore,
    pub env: &'a Env,
    pub pending: &'a std::sync::Arc<PendingFiles>,
}

/// 세션 하나의 원자료(표를 읽는 동안 모은다)
struct Source {
    id: String,
    snapshot: JsValue,
    recent: Vec<JsValue>,
    last_request: Option<JsValue>,
    updated_at: JsValue,
    running_since: Option<String>,
    booting_since: Option<String>,
    /// 이 프로세스가 만든 살아 있는 세션인가(Node의 `store.sessions`). 아니면 보관 세션이다
    live: bool,
    /// (CLI가 떠 있는가, 시작 창을 기다리기 시작한 시각, 입력창에 되살리지 못해 남은 "쓰다 만 글")
    terminal: Option<(bool, Option<u64>, Option<String>)>,
    activity: Option<ActivityView>,
    capabilities: Option<JsValue>,
    agent_rows_working: Option<Vec<JsValue>>,
    agent_rows_idle: Option<Vec<JsValue>>,
    branch: Option<String>,
    change_size: Option<jangseung_io::change_size::ChangeSizeView>,
    gate_repeat: Option<(u32, String)>,
    /// 기록에 실행·사용량이 있어 비용을 셀 수 있다
    has_runs: bool,
    /// 단가가 없을 때의 비용 합(CLI가 보고한 비용, `session_cli_cost_usd`)
    cli_cost: Option<f64>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

fn ty(event: &JsValue) -> Option<&str> {
    event.prop("type").and_then(JsValue::as_str)
}

fn present(value: Option<&JsValue>) -> Option<&JsValue> {
    match value {
        None | Some(JsValue::Null) => None,
        some => some,
    }
}

/// 단가를 정한 환경인가(`tokenPricing(process.env)`가 빈 값이 아니다). 모양이 틀린 값도 정한 것으로 센다(넓게)
fn pricing_configured(env: &Env) -> bool {
    PRICE_ENV.iter().any(|name| env.get(name).is_some_and(|value| !trim(value).is_empty()))
}

/// 작업 분해 계획·플릿 기록 폴더(`JANGSEUNG_TASK_PLANS_DIR`·`JANGSEUNG_FLEETS_DIR`)에 기록이 있는가. 없으면 Node가 "없다"로 낸다. 읽지 못하면 모른다
fn no_records(env: &Env, var: &str, rel: &str, what: &str) -> Res<()> {
    let dir = match env.get(var) {
        Some(dir) => dir.to_owned(),
        None => {
            let home = crate::auth::home_dir(env).ok_or_else(|| format!("{what} 기록 폴더를 정할 수 없습니다: 홈 폴더를 알 수 없습니다"))?;
            jangseung_guard::data_dir::pick_cache(&home, rel)
        }
    };
    if !dir.starts_with('/') {
        return Err(format!("{what} 기록 폴더가 상대 경로입니다({dir}): Node는 작업 폴더가 달라 같은 폴더를 가리킨다고 확신할 수 없습니다"));
    }
    match std::fs::read_dir(&dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|error| format!("{what} 기록 폴더를 읽지 못했습니다: {error}"))?;
                if entry.file_name().to_string_lossy().ends_with(".json") {
                    return Err(format!("{what} 기록이 있습니다: 이 엔진은 {what}를 읽지 않아 목록을 같게 만들 수 없습니다"));
                }
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{what} 기록 폴더를 읽지 못했습니다: {error}")),
    }
}

/// 단가가 없을 때 Node가 세션 항목에 싣는 비용(`sessionCostUsd(sessionHistory(id), tokenPricing(env))`, `token-report.ts`의 `buildTokenReports`·`resolveCost`).
/// 실행(`run_started`)마다 그 `runId`로 온 `run_usage.costUsd`를 기록 순서대로 더하고(실행이 닫힌 뒤 늦게 온 것도 `runId`로 찾는다, 같은 `runId`가 다시 시작하면 뒤 실행이다),
/// 비용을 아는 실행들을 **최신 실행부터** 더한다(Node가 보고서를 최신 실행부터 돌려주고 그 순서로 더한다. 부동소수 합은 순서에 따라 값이 다르다).
/// 비용을 보고한 실행이 없으면 `None`(Node의 `undefined`)이다. 모르는 `runId`의 사용량, `costUsd`가 없는 사용량은 더하지 않는다.
/// Node가 그대로 더하지 못하는 모양(숫자가 아닌 `costUsd`, 객체가 아닌 `usage`, 글자가 아닌 `runId`)은 `Err`다: Node는 던져서 비용을 비우거나 숫자가 아닌 값을 더한다
pub fn session_cli_cost_usd(history: &[&str]) -> Res<Option<f64>> {
    let mut runs: Vec<Option<f64>> = Vec::new();
    let mut by_id: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for text in history {
        // 두 종류 말고는 비용에 닿지 않는다(이 글이 없는 이벤트는 그 종류일 수 없다)
        if !text.contains("\"run_started\"") && !text.contains("\"run_usage\"") {
            continue;
        }
        let event = parse_event(text)?;
        let run_id = || event.prop("runId").and_then(JsValue::as_str).ok_or_else(|| "실행 기록의 runId가 글자가 아닙니다".to_owned());
        match ty(&event) {
            Some("run_started") => {
                let id = run_id()?.to_owned();
                runs.push(None);
                by_id.insert(id, runs.len() - 1);
            }
            Some("run_usage") => {
                let Some(&index) = by_id.get(run_id()?) else { continue };
                if !matches!(event.prop("usage"), Some(JsValue::Obj(_))) {
                    return Err("사용량 기록의 usage가 객체가 아니라 비용을 Node와 같게 셀 수 없습니다".to_owned());
                }
                match event.prop("costUsd") {
                    None => {}
                    Some(JsValue::Num(cost)) => runs[index] = Some(runs[index].unwrap_or(0.0) + cost),
                    Some(_) => return Err("CLI가 보고한 비용(costUsd)이 숫자가 아니라 Node와 같게 셀 수 없습니다".to_owned()),
                }
            }
            _ => {}
        }
    }
    let mut total: Option<f64> = None;
    for cost in runs.iter().rev().flatten() {
        total = Some(total.unwrap_or(0.0) + cost);
    }
    Ok(total)
}

fn parse_event(text: &str) -> Res<JsValue> {
    let decoded = event_to_file(text)?;
    jangseung_guard::js_json::parse(&decoded).map_err(|_| "기록의 이벤트를 읽지 못했습니다".to_owned())
}

/// 표 잠금 아래서 모은 원자료와 그 세션의 켜기 값(살아 있는 세션만). 실행 칸은 표를 놓은 뒤 이 켜기 값으로 읽는다
type Collected = (Source, Option<std::sync::Arc<super::boot_run::LiveBoot>>);

/// 표를 읽는 동안 세션마다 원자료를 모은다. 실행 칸(`RunSlot`)과 열린 실행의 상태(`run.terminal()`)는 **표 잠금을 놓은 뒤에** 읽는다(아래 `fill_runs`, #1849)
fn collect(ports: &Ports<'_>, gap: &dyn Fn()) -> Res<Vec<Source>> {
    let mut collected = Vec::new();
    {
        let table = locked(ports.shared);
        collect_locked(&table, ports, gap, &mut collected)?;
    }
    Ok(collected.into_iter().map(fill_runs).collect())
}

/// 표 잠금을 놓은 뒤 실행 칸을 읽어 채운다. 실행 열기(`begin_terminal_run`)가 실행 칸 잠금을 쥔 채 표 잠금을 잡으므로(붙이기·재확인·이벤트·거울),
/// 표 잠금을 쥔 채 실행 칸을 잡으면 둘이 서로 기다려 멈춘다. 그래서 표에서 읽은 값과 실행 칸에서 읽은 값은 한 순간의 값이 아니다(화면용 집계라 판정에 쓰지 않는다)
fn fill_runs((mut source, boot): Collected) -> Source {
    if let Some(boot) = boot {
        source.running_since = boot.run_slot().current().map(|run| run.started_at.clone());
        source.gate_repeat = boot.run_slot().open_run(boot.state()).and_then(|run| {
            let state = run.terminal();
            state.gate_repeat.as_ref().filter(|repeat| repeat.notified).map(|repeat| (repeat.count, super::gate_repeat_note::describe_checks(&repeat.checks)))
        });
    }
    source
}

/// 표 잠금 아래서 읽는 몫. 여기서는 실행 칸·실행 상태 잠금을 잡지 않는다(잡는 것은 표 → 잎 잠금뿐이다: 상태 코어, 켜기 값의 기억들, 터미널 칸)
fn collect_locked(table: &super::table::Engine, ports: &Ports<'_>, gap: &dyn Fn(), sources: &mut Vec<Collected>) -> Res<()> {
    for entry in table.entries() {
        let Some(view) = entry.view() else { return Err("스냅샷이 객체가 아닙니다".to_owned()) };
        let id = entry.id().to_owned();
        let snapshot = entry.snapshot().clone();
        let _ = view;
        let recent = entry.record().tail(OVERVIEW_TAIL).into_iter().map(parse_event).collect::<Res<Vec<_>>>()?;
        let last_request = super::read::last_request(entry).map_err(|error| format!("마지막 요청을 읽지 못했습니다: {error:?}"))?;
        let updated_at = entry.updated_at().cloned().ok_or_else(|| "updatedAt이 없습니다".to_owned())?;
        // 비용을 셀 수 있는 기록인가: 실행이나 사용량이 있다(전체 기록을 훑는다). 단가가 없을 때의 값은 CLI가 보고한 비용의 합이다
        let history = entry.record().history();
        let has_runs = history.iter().any(|text| text.contains("\"run_started\"") || text.contains("\"run_usage\""));
        let cli_cost = session_cli_cost_usd(&history)?;
        // 저장 파일에서 되살릴 장부는 옮기지 않았다
        if entry.data().and_then(|data| data.prop("agentLedger")).is_some() {
            return Err("저장 파일에서 되살린 에이전트 장부가 있는 보관 세션이라 Node와 같은 에이전트 내역을 만들 수 없습니다".to_owned());
        }
        // 멈춘 세션은 Node가 기억(`store.sessions`)에서 빼고 보관(`archived`)으로 옮긴다: 활동·할 수 있는 일·에이전트 내역·브랜치·바뀐 파일 수가 모두 없다
        let boot = entry.live_boot().filter(|_| entry.is_created_here() && snapshot.prop("status").and_then(JsValue::as_str) != Some("stopped"));
        gap();
        let mut source = Source {
            id: id.clone(),
            snapshot,
            recent,
            last_request,
            updated_at,
            running_since: None,
            booting_since: None,
            live: boot.is_some(),
            terminal: ports.terminals.presence_with_draft(&id).map(|presence| (presence.cli_alive, presence.start_pending_since, presence.draft)),
            activity: None,
            capabilities: None,
            agent_rows_working: None,
            agent_rows_idle: None,
            branch: None,
            change_size: None,
            gate_repeat: None,
            has_runs,
            cli_cost,
        };
        if let Some(boot) = &boot {
            if source.snapshot.prop("status").and_then(JsValue::as_str) == Some("starting") {
                source.booting_since = boot.booting_since();
            }
            source.activity = boot.activity().view(now_ms());
            source.capabilities = Some(capabilities_of(&source.snapshot, &boot.project())?);
            source.agent_rows_working = boot.agent_rows(true);
            source.agent_rows_idle = boot.agent_rows(false);
            source.branch = boot.git_memory().map(|memory| memory.branch);
            source.change_size = boot.change_size().filter(|size| source.snapshot.prop("checkpoints").and_then(|list| match list {
                JsValue::Arr(items) => items.first(),
                _ => None,
            }).and_then(|first| first.prop("sha")).and_then(JsValue::as_str) == Some(size.sha.as_str()));
        }
        sources.push((source, boot));
    }
    Ok(())
}

/// `capabilitiesOf(...)`(`sessionCapabilities`). 카드 실행 맥락(`terminalTaskContext`)은 이 엔진이 걸지 않는다
fn capabilities_of(snapshot: &JsValue, project: &JsValue) -> Res<JsValue> {
    let backend = session_backend(snapshot).and_then(JsValue::as_str).ok_or("세션의 백엔드가 글자가 아닙니다")?;
    let model = present(snapshot.prop("modelId")).filter(|model| model.truthy());
    let tools = match project.prop("spec").and_then(|spec| spec.prop("workflow")) {
        None | Some(JsValue::Null) => None,
        Some(workflow @ JsValue::Obj(_)) => match workflow.prop("allowedTools") {
            None | Some(JsValue::Null) => None,
            Some(JsValue::Arr(items)) => Some(items.iter().map(|item| item.as_str().map(JsValue::str).ok_or("allowedTools에 글자가 아닌 값이 있습니다")).collect::<Result<Vec<_>, _>>()?),
            Some(_) => return Err("allowedTools의 모양을 알 수 없습니다".to_owned()),
        },
        Some(_) => return Err("workflow 선언의 모양을 알 수 없습니다".to_owned()),
    };
    let write_scope = match snapshot.prop("workspace").and_then(JsValue::as_str) {
        Some("local") => "프로젝트 폴더 전체",
        _ => "세션 작업 복사본 전체",
    };
    let terminal = matches!(snapshot.prop("terminal"), Some(JsValue::Bool(true)));
    let permission = if terminal { "CLI 권한 확인 + 쓰기 직전 관문 + 턴 끝 게이트" } else { "jangseung 실행 정책 + 게이트" };
    Ok(object(vec![
        ("backend", Some(JsValue::str(backend))),
        ("model", model.cloned()),
        ("tools", Some(match tools {
            Some(list) if !list.is_empty() => JsValue::Arr(list),
            _ => JsValue::str("cli-default"),
        })),
        ("writeScope", Some(JsValue::str(write_scope))),
        ("permission", Some(JsValue::str(permission))),
    ]))
}

/// `sessionBackend(snapshot)`: `snapshot.backend ?? snapshot.mode`
fn session_backend(snapshot: &JsValue) -> Option<&JsValue> {
    present(snapshot.prop("backend")).or_else(|| present(snapshot.prop("mode")))
}

// ───────────────────────── 한 줄·제목 ─────────────────────────

/// `oneLine`: 색 코드를 지우고 비어 있지 않은 첫 줄만 남겨 `REASON_CHARS`로 자른다
fn one_line(text: &str) -> Option<String> {
    let stripped = strip_ansi(text);
    let line = stripped.split('\n').map(collapse).find(|line| !line.is_empty())?;
    if utf16_len(&line) > REASON_CHARS {
        return Some(format!("{}…", trim_end(&truncate_utf16(&line, REASON_CHARS))));
    }
    Some(line)
}

/// `candidate.replace(/\s+/g, ' ').trim()`
fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if is_js_whitespace(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    trim(&out).to_owned()
}

fn truncate_title(title: &str) -> String {
    let trimmed = trim(title);
    if utf16_len(trimmed) > TITLE_CHARS {
        format!("{}…", truncate_utf16(trimmed, TITLE_CHARS))
    } else {
        trimmed.to_owned()
    }
}

/// `value?.trim()`을 읽는다: 없거나 null이면 없다, 글자가 아니면 Node가 던지는 모양이라 모른다
fn trimmed_text<'a>(value: Option<&'a JsValue>, what: &str) -> Res<Option<&'a str>> {
    match present(value) {
        None => Ok(None),
        Some(JsValue::Str(text)) => Ok(Some(trim(text)).filter(|text| !text.is_empty())),
        Some(_) => Err(format!("{what}이 글자가 아닙니다")),
    }
}

// ───────────────────────── 상태·개입 ─────────────────────────

fn running(snapshot: &JsValue) -> bool {
    snapshot.prop("running").is_some_and(JsValue::truthy)
}

fn state_of(snapshot: &JsValue) -> &'static str {
    match snapshot.prop("status").and_then(JsValue::as_str) {
        Some("failed") => "error",
        Some("starting") => "booting",
        Some("stopped") => "stopped",
        // 샌드박스를 아직 켜지 않은 세션(지연 기동)은 "대기(샌드박스 꺼짐)"로 보여 준다
        Some("idle") => "dormant",
        _ => {
            if running(snapshot) {
                "working"
            } else {
                "idle"
            }
        }
    }
}

struct Finished<'a> {
    event: &'a JsValue,
}

fn last_finished(recent: &[JsValue]) -> Option<Finished<'_>> {
    recent.iter().rev().find(|event| ty(event) == Some("run_finished")).map(|event| Finished { event })
}

fn attention_of(snapshot: &JsValue, recent: &[JsValue]) -> Res<Option<&'static str>> {
    let finished = last_finished(recent);
    let status = finished.as_ref().and_then(|finished| finished.event.prop("status")).and_then(JsValue::as_str);
    let mut candidates: Vec<&'static str> = Vec::new();
    if status == Some("failed") {
        candidates.push("gate_failed");
    }
    if status == Some("done") {
        if let Some(mismatches) = finished.as_ref().and_then(|finished| finished.event.prop("mismatches")).filter(|value| value.truthy()) {
            let empty = matches!(mismatches, JsValue::Arr(items) if items.is_empty());
            if !empty {
                return Err("요청과 확인의 어긋남(mismatches)이 있는 실행이라 Node와 같은 확인 필요 사유를 만들 수 없습니다".to_owned());
            }
        }
    }
    if snapshot.prop("status").and_then(JsValue::as_str) == Some("failed") || snapshot.prop("error").is_some_and(JsValue::truthy) {
        candidates.push("error");
    }
    if status == Some("cancelled") {
        let run_id = finished.as_ref().and_then(|finished| finished.event.prop("runId"));
        if recent.iter().any(|event| ty(event) == Some("run_cancelling") && event.prop("runId") == run_id && event.prop("reason").and_then(JsValue::as_str) == Some("budget")) {
            candidates.push("budget");
        }
    }
    Ok(["approval", "gate_failed", "needs_review", "error", "budget"].into_iter().find(|attention| candidates.contains(attention)))
}

fn reason_of(snapshot: &JsValue, recent: &[JsValue], attention: &str) -> Res<Option<String>> {
    if attention == "error" {
        if let Some(error) = snapshot.prop("error").filter(|value| value.truthy()) {
            return Ok(one_line(error.as_str().ok_or("스냅샷의 error가 글자가 아닙니다")?));
        }
    }
    if attention == "gate_failed" {
        if let Some(event) = recent.iter().rev().find(|event| ty(event) == Some("run_finished")) {
            if let Some(summary) = event.prop("summary").filter(|value| value.truthy()) {
                return Ok(one_line(summary.as_str().ok_or("run_finished의 summary가 글자가 아닙니다")?));
            }
        }
    }
    Ok(None)
}

/// `describeActivity(event)`: 설명할 것이 없으면 `None`
fn describe_activity(event: &JsValue) -> Res<Option<String>> {
    let text = |value: Option<&JsValue>, what: &str| value.and_then(JsValue::as_str).map(str::to_owned).ok_or_else(|| format!("{what}이 글자가 아닙니다"));
    Ok(match ty(event) {
        Some("tool_call") => Some(format!("도구 {}", text(event.prop("name"), "도구 이름")?)),
        Some("stage") => {
            let stage = text(event.prop("stage"), "단계 이름")?;
            let label = match stage.as_str() {
                "plan" => "계획",
                "implement" => "구현",
                "run" => "실행",
                "browser_check" => "화면 확인",
                "contract_check" => "계약 확인",
                "test" => "테스트",
                "concurrency_check" => "동시 요청 확인",
                "load_check" => "부하 확인",
                "review" => "리뷰",
                "checkpoint" => "체크포인트",
                other => other,
            };
            Some(format!("단계: {label}"))
        }
        Some("workflow_check") => {
            let check = event.prop("check").ok_or("workflow_check에 check가 없습니다")?;
            Some(format!("게이트: {}", text(check.prop("name"), "검사 이름")?))
        }
        Some("verify_start") => match event.prop("files") {
            Some(JsValue::Arr(files)) => Some(format!("검증 준비: 파일 {}개", files.len())),
            _ => return Err("verify_start의 files가 배열이 아닙니다".to_owned()),
        },
        Some("gate_done") => Some(if event.prop("ok").is_some_and(JsValue::truthy) { "검증 게이트 통과" } else { "검증 게이트 실패" }.to_owned()),
        Some("verify_result") => {
            let report = event.prop("report").ok_or("verify_result에 report가 없습니다")?;
            Some(if report.prop("ok").is_some_and(JsValue::truthy) { "서비스 확인 통과" } else { "검증 실패" }.to_owned())
        }
        Some("policy") => {
            if event.prop("decision").and_then(JsValue::as_str) == Some("deny") {
                Some(format!("정책 차단: {}", text(event.prop("tool"), "도구 이름")?))
            } else {
                None
            }
        }
        Some("route") => Some("모델 선택".to_owned()),
        Some("text") => Some("모델 응답".to_owned()),
        _ => None,
    })
}

fn activity_of(recent: &[JsValue]) -> Res<String> {
    for event in recent.iter().rev() {
        if ty(event) != Some("agent") {
            continue;
        }
        let inner = event.prop("event").ok_or("agent 이벤트에 event가 없습니다")?;
        if let Some(described) = describe_activity(inner)? {
            return Ok(described);
        }
    }
    Ok("모델 응답 대기".to_owned())
}

/// `gateStatusOf(snapshot, recent)`
fn gate_status(snapshot: &JsValue, recent: &[JsValue]) -> Res<JsValue> {
    let checkpoints = match snapshot.prop("checkpoints") {
        Some(JsValue::Arr(list)) => {
            let mut count = 0usize;
            for checkpoint in list {
                let length = match checkpoint.prop("passedStages") {
                    None | Some(JsValue::Null) => 0,
                    Some(JsValue::Arr(stages)) => stages.len(),
                    Some(JsValue::Str(text)) => utf16_len(text),
                    Some(_) => return Err("passedStages의 모양을 알 수 없습니다".to_owned()),
                };
                if length > 0 {
                    count += 1;
                }
            }
            count
        }
        _ => return Err("checkpoints가 배열이 아닙니다".to_owned()),
    };
    let start = recent.iter().rposition(|event| ty(event) == Some("run_started"));
    let run = match start {
        Some(index) => &recent[index + 1..],
        None => recent,
    };
    let finished = run.iter().rev().find(|event| ty(event) == Some("run_finished"));
    // 마지막 검증 이벤트: (verify_result인가, report.ok)
    let mut last_verify: Option<(bool, bool)> = None;
    let mut check_failed = false;
    let mut gate_open = false;
    let mut gate_done_ok: Option<&JsValue> = None;
    for event in run {
        if ty(event) != Some("agent") {
            continue;
        }
        let inner = event.prop("event").ok_or("agent 이벤트에 event가 없습니다")?;
        match ty(inner) {
            Some(kind @ ("verify_start" | "verify_result")) => {
                if kind == "verify_start" {
                    check_failed = false;
                }
                gate_open = kind == "verify_result" && matches!(inner.prop("moreChecks"), Some(JsValue::Bool(true)));
                gate_done_ok = None;
                let report_ok = if kind == "verify_result" {
                    let report = inner.prop("report").ok_or("verify_result에 report가 없습니다")?;
                    report.prop("ok").is_some_and(JsValue::truthy)
                } else {
                    false
                };
                last_verify = Some((kind == "verify_result", report_ok));
            }
            Some("gate_done") => {
                gate_open = false;
                gate_done_ok = inner.prop("ok");
            }
            Some("workflow_check") => {
                let check = inner.prop("check").ok_or("workflow_check에 check가 없습니다")?;
                if !check.prop("ok").is_some_and(JsValue::truthy) {
                    check_failed = true;
                }
            }
            _ => {}
        }
    }
    let finished_failed = finished.is_some_and(|event| event.prop("status").and_then(JsValue::as_str) == Some("failed"));
    let is_result = last_verify.is_some_and(|(result, _)| result);
    let report_ok = last_verify.is_some_and(|(_, ok)| ok);
    let is_start = last_verify.is_some_and(|(result, _)| !result);
    let open = gate_open && is_result && report_ok;
    let state = if check_failed && !is_start {
        "failed"
    } else if open {
        if finished.is_none() && running(snapshot) {
            "verifying"
        } else if finished_failed {
            "failed"
        } else {
            "none"
        }
    } else if is_result {
        if report_ok && !matches!(gate_done_ok, Some(JsValue::Bool(false))) {
            "passed"
        } else {
            "failed"
        }
    } else if is_start && finished.is_none() && running(snapshot) {
        "verifying"
    } else if finished_failed {
        "failed"
    } else {
        "none"
    };
    Ok(object(vec![("state", Some(JsValue::str(state))), ("checkpoints", Some(JsValue::Num(checkpoints as f64)))]))
}

/// `draftOf(text)`: 내보낼 "쓰다 만 글". 제어 문자·방향 문자를 빼고(`clean_draft_text`, 줄바꿈은 남는다) 공백뿐이면 없다. 가림은 Node도 하지 않는다(입력창 글 그대로, 시크릿을 쥔 세션은 애초에 저장하지 않는다)
fn draft_of(text: Option<&str>) -> Option<JsValue> {
    let clean = jangseung_io::change_size::clean_draft_text(text?);
    (!trim(&clean).is_empty()).then(|| JsValue::Str(clean))
}

/// `terminalStatusOf(terminal, snapshot, now)`. "쓰다 만 글"(`draft`)은 입력창에 되살리지 못한 글이 있을 때만 싣는다(ADR-369).
/// `foreground_is_shell`은 시작 창으로 보일 때만 부른다(#1873): 앞 프로세스가 셸이라고 확인되면 시작 창이 아니라 CLI가 떠 있지 않다고만 알린다
fn terminal_status(cli_alive: bool, start_pending_since: Option<u64>, snapshot: &JsValue, now: u64, draft: Option<&str>, foreground_is_shell: impl FnOnce() -> bool) -> Res<JsValue> {
    if !cli_alive && start_pending_since.is_some_and(|since| now.saturating_sub(since) >= START_PENDING_MS) && !foreground_is_shell() {
        return Ok(object(vec![("cli", Some(JsValue::str("down"))), ("waiting", Some(JsValue::str("input"))), ("message", Some(JsValue::str(START_PENDING_MESSAGE))), ("draft", draft_of(draft))]));
    }
    if snapshot.prop("terminalInferred").is_some_and(JsValue::truthy) {
        return Err("끊은 턴 추정(terminalInferred)이 있는 세션이라 Node와 같은 터미널 상태를 만들 수 없습니다".to_owned());
    }
    let attention = if cli_alive { present(snapshot.prop("terminalAttention")) } else { None };
    let waiting = attention.and_then(|attention| match attention.prop("kind").and_then(JsValue::as_str) {
        Some("permission_prompt") => Some("permission"),
        Some("elicitation_dialog") => Some("question"),
        Some("agent_needs_input") => Some("input"),
        Some("idle_prompt") => Some("idle"),
        _ => None,
    });
    let message = match (waiting, attention.and_then(|attention| attention.prop("message")).filter(|value| value.truthy())) {
        (Some(_), Some(message)) => one_line(message.as_str().ok_or("기다림 문구가 글자가 아닙니다")?),
        _ => None,
    };
    Ok(object(vec![
        ("cli", Some(JsValue::str(if cli_alive { "up" } else { "down" }))),
        ("waiting", waiting.map(JsValue::str)),
        ("message", message.map(JsValue::Str)),
        ("draft", draft_of(draft)),
    ]))
}

/// `mergePreviewSummary(snapshot)`
fn merge_preview(snapshot: &JsValue) -> Res<Option<JsValue>> {
    let Some(entries) = snapshot.prop("mergePreview").filter(|value| value.truthy()) else { return Ok(None) };
    let JsValue::Arr(entries) = entries else { return Err("mergePreview가 배열이 아닙니다".to_owned()) };
    if entries.is_empty() || snapshot.prop("status").and_then(JsValue::as_str) == Some("stopped") {
        return Ok(None);
    }
    let (mut conflicts, mut unknown, mut clean) = (Vec::new(), Vec::new(), 0.0);
    for entry in entries {
        let who = |pairs: &mut Vec<(&str, Option<JsValue>)>| {
            pairs.push(("peer", entry.prop("peer").cloned()));
            if let Some(label) = entry.prop("peerLabel").filter(|value| value.truthy()) {
                pairs.push(("peerLabel", Some(label.clone())));
            }
        };
        match entry.prop("state").and_then(JsValue::as_str) {
            Some("conflict") => {
                let mut pairs = Vec::new();
                who(&mut pairs);
                let files: Vec<JsValue> = match present(entry.prop("files")) {
                    None => Vec::new(),
                    Some(JsValue::Arr(files)) => files.iter().take(5).cloned().collect(),
                    Some(_) => return Err("mergePreview의 files가 배열이 아닙니다".to_owned()),
                };
                let total = match present(entry.prop("total")) {
                    Some(total) => total.clone(),
                    None => match present(entry.prop("files")) {
                        Some(JsValue::Arr(all)) => JsValue::Num(all.len() as f64),
                        _ => JsValue::Num(0.0),
                    },
                };
                pairs.push(("files", Some(JsValue::Arr(files))));
                pairs.push(("total", Some(total)));
                conflicts.push(object(pairs));
            }
            Some("unknown") => {
                let mut pairs = Vec::new();
                who(&mut pairs);
                pairs.push(("reason", Some(present(entry.prop("reason")).cloned().unwrap_or_else(|| JsValue::str("모름")))));
                unknown.push(object(pairs));
            }
            _ => clean += 1.0,
        }
    }
    if conflicts.is_empty() && unknown.is_empty() {
        return Ok(None);
    }
    Ok(Some(object(vec![("conflicts", Some(JsValue::Arr(conflicts))), ("unknown", Some(JsValue::Arr(unknown))), ("clean", Some(JsValue::Num(clean)))])))
}

// ───────────────────────── 에이전트 내역 ─────────────────────────

fn zero_usage() -> JsValue {
    object(vec![("inputTokens", Some(JsValue::Num(0.0))), ("outputTokens", Some(JsValue::Num(0.0))), ("cacheReadTokens", Some(JsValue::Num(0.0))), ("cacheWriteTokens", Some(JsValue::Num(0.0)))])
}

fn instance_row(instance: &Subagent) -> JsValue {
    object(vec![
        ("id", Some(JsValue::str(format!("claude:agent:{}", instance.id)))),
        ("name", Some(JsValue::str(instance.description.clone().unwrap_or_else(|| instance.kind.clone())))),
        ("kind", Some(JsValue::str("subagent"))),
        ("state", Some(JsValue::str(if instance.state == SubagentState::Working { "working" } else { "done" }))),
        ("type", Some(JsValue::str(&instance.kind))),
        ("description", instance.description.as_ref().map(JsValue::str)),
        ("tool", instance.tool.as_ref().map(JsValue::str)),
        ("startedAt", instance.started_at.as_ref().map(JsValue::str)),
        ("lastAt", instance.last_at.as_ref().map(JsValue::str)),
        ("result", instance.result.as_ref().map(JsValue::str)),
        ("tokens", Some(zero_usage())),
        ("tokensUnknown", Some(JsValue::Bool(true))),
    ])
}

/// `agentsOf(ledger, instances, state)`. 장부 행과 훅이 안 서브에이전트 인스턴스를 합친다
fn agents_of(ledger: Option<Vec<JsValue>>, instances: &[Subagent]) -> Option<JsValue> {
    let rows = ledger.unwrap_or_default();
    if instances.is_empty() {
        return (!rows.is_empty()).then(|| JsValue::Arr(rows));
    }
    // 종류별로 묶는다(처음 나온 종류 순서)
    let mut by_type: Vec<(&str, Vec<&Subagent>)> = Vec::new();
    for instance in instances {
        match by_type.iter_mut().find(|(kind, _)| *kind == instance.kind) {
            Some((_, list)) => list.push(instance),
            None => by_type.push((&instance.kind, vec![instance])),
        }
    }
    let mut merged: Vec<JsValue> = Vec::new();
    for row in rows {
        // 장부의 `claude:<종류>` 행은 그 종류의 인스턴스 행들로 바뀐다(종류의 토큰은 첫 인스턴스 행에 싣는다)
        let carried_kind = row.prop("id").and_then(JsValue::as_str).and_then(|id| id.strip_prefix("claude:")).map(str::to_owned);
        let known = carried_kind.as_deref().and_then(|kind| by_type.iter().position(|(name, _)| *name == kind));
        let Some(position) = known else {
            merged.push(row);
            continue;
        };
        let (_, list) = by_type.remove(position);
        for (index, instance) in list.into_iter().enumerate() {
            let mut out = instance_row(instance);
            if index == 0 {
                if let JsValue::Obj(object) = &mut out {
                    object.set("tokens", row.prop("tokens").cloned().unwrap_or_else(zero_usage));
                    object.remove("tokensUnknown");
                    if let Some(cost) = row.prop("costUsd") {
                        object.set("costUsd", cost.clone());
                    }
                }
            }
            merged.push(out);
        }
    }
    for (_, list) in by_type {
        merged.extend(list.into_iter().map(instance_row));
    }
    Some(JsValue::Arr(merged))
}

// ───────────────────────── 항목 ─────────────────────────

fn set_opt(pairs: &mut Vec<(&'static str, Option<JsValue>)>, key: &'static str, value: Option<JsValue>) {
    pairs.push((key, value));
}

struct Row {
    id: String,
    value: JsValue,
    attention: bool,
    working: bool,
    last_activity: String,
    tokens: Option<[f64; 4]>,
}

fn tokens_of(value: &JsValue) -> Res<[f64; 4]> {
    let mut out = [0.0; 4];
    for (slot, key) in out.iter_mut().zip(["inputTokens", "outputTokens", "cacheReadTokens", "cacheWriteTokens"]) {
        match value.prop(key) {
            Some(JsValue::Num(number)) if number.is_finite() => *slot = *number,
            _ => return Err("세션 토큰 합계의 모양을 알 수 없습니다".to_owned()),
        }
    }
    Ok(out)
}

fn evaluate(source: &Source, ports: &Ports<'_>, now: i64) -> Res<Row> {
    let snapshot = &source.snapshot;
    let state = state_of(snapshot);
    let attention = attention_of(snapshot, &source.recent)?;
    let reason = match attention {
        Some(attention) => reason_of(snapshot, &source.recent, attention)?,
        None => None,
    };
    let title_source = match (trimmed_text(snapshot.prop("label"), "label")?, trimmed_text(source.last_request.as_ref(), "lastRequest")?) {
        (Some(label), _) => label.to_owned(),
        (None, Some(request)) => request.to_owned(),
        (None, None) => snapshot.prop("projectName").and_then(JsValue::as_str).ok_or("projectName이 글자가 아닙니다")?.to_owned(),
    };
    let project_name = snapshot.prop("projectName").and_then(JsValue::as_str).ok_or("projectName이 글자가 아닙니다")?;
    let updated_at = source.updated_at.as_str().ok_or("updatedAt이 글자가 아닙니다")?;
    let live = source.activity.as_ref();
    // 훅의 마지막 소식이 기록보다 늦으면 그것이 마지막 활동이다(#933). 작업 중인 터미널 세션은 CLI의 소식만 센다(#955)
    let last_activity = match live.and_then(|live| live.last_at.as_deref()) {
        Some(last) if state == "working" => last.to_owned(),
        Some(last) if parse_iso_ms(last).zip(parse_iso_ms(updated_at)).is_some_and(|(second, first)| second > first) => last.to_owned(),
        _ => updated_at.to_owned(),
    };
    let tokens_value = snapshot.prop("tokens").filter(|value| value.truthy());
    let tokens = tokens_value.map(tokens_of).transpose()?;
    let running_for = match (state, &source.running_since) {
        ("working", Some(since)) => Some((now - parse_iso_ms(since).ok_or("요청 시작 시각을 읽지 못했습니다")?).max(0)),
        _ => None,
    };
    // 비용을 셀 수 있는 기록은 단가를 정한 환경에서 Node와 같은 값을 만들 수 없다(단가 계산을 옮기지 않았다). 단가가 없으면 CLI가 보고한 비용의 합이다
    if pricing_configured(ports.env) && (source.has_runs || source.agent_rows_idle.is_some()) {
        return Err("비용(costUsd)을 Node와 같게 셀 수 없습니다: 단가를 정한 환경의 실행 기록이 있습니다".to_owned());
    }
    // 토큰 한도: 세션 한도·사람 한도를 옮기지 않았다
    if snapshot.prop("tokenLimit").is_some() {
        return Err("토큰 한도(tokenLimit)가 걸린 세션이라 사용 비율을 Node와 같게 만들 수 없습니다".to_owned());
    }
    let owner = snapshot.prop("owner").and_then(JsValue::as_str);
    match super::terminal_prompt::user_limit_setting(&|name| ports.env.get(name).map(str::to_owned), owner) {
        Ok(Some(_)) => return Err("사람 토큰 한도가 걸려 있어 사용 비율을 Node와 같게 만들 수 없습니다".to_owned()),
        // 한도 설정이 잘못되면 Node는 사람 한도를 싣지 않는다(막는 쪽이 따로 알린다)
        Ok(None) | Err(_) => {}
    }
    let mut pairs: Vec<(&'static str, Option<JsValue>)> = Vec::new();
    set_opt(&mut pairs, "kind", Some(JsValue::str("session")));
    set_opt(&mut pairs, "id", Some(JsValue::str(&source.id)));
    set_opt(&mut pairs, "title", Some(JsValue::str(truncate_title(&title_source))));
    set_opt(&mut pairs, "projectName", Some(JsValue::str(project_name)));
    set_opt(&mut pairs, "href", Some(JsValue::str(format!("/sessions/{}", source.id))));
    set_opt(&mut pairs, "owner", snapshot.prop("owner").filter(|value| value.truthy()).cloned());
    set_opt(&mut pairs, "state", Some(JsValue::str(state)));
    set_opt(&mut pairs, "attention", attention.map(JsValue::str));
    set_opt(&mut pairs, "reason", reason.map(JsValue::Str));
    set_opt(&mut pairs, "backend", session_backend(snapshot).filter(|value| value.truthy()).cloned());
    set_opt(&mut pairs, "lastActivityAt", Some(JsValue::str(&last_activity)));
    set_opt(&mut pairs, "runningForMs", running_for.map(|ms| JsValue::Num(ms as f64)));
    set_opt(&mut pairs, "tokens", tokens_value.cloned());
    set_opt(&mut pairs, "activity", if state == "working" { Some(JsValue::Str(activity_of(&source.recent)?)) } else { None });
    // 작업 분해·플릿에 속한 항목의 `group`은 이 엔진에 계획·플릿이 없어 늘 없다
    set_opt(&mut pairs, "terminal", match source.terminal {
        Some((cli_alive, since, ref draft)) => Some(terminal_status(cli_alive, since, snapshot, u64::try_from(now).unwrap_or(0), draft.as_deref(), || ports.terminals.foreground(&source.id) == Foreground::Shell)?),
        None => None,
    });
    set_opt(&mut pairs, "gate", Some(gate_status(snapshot, &source.recent)?));
    // 단가를 정한 환경은 위에서 닫았다(실행이 없으면 Node도 비용이 없다)
    set_opt(&mut pairs, "costUsd", source.cli_cost.map(JsValue::Num));
    // 메인 행의 상태는 이 항목의 실행 상태다. 장부는 실행 상태를 모른다
    let ledger = if state == "working" { source.agent_rows_working.clone() } else { source.agent_rows_idle.clone() };
    let instances = live.map_or(&[][..], |live| &live.subagents[..]);
    set_opt(&mut pairs, "agents", agents_of(ledger, instances));
    set_opt(&mut pairs, "capabilities", source.capabilities.clone());
    set_opt(&mut pairs, "accountId", snapshot.prop("accountId").filter(|value| value.truthy()).cloned());
    set_opt(&mut pairs, "checkChangesArmed", snapshot.prop("allowCheckChangesNext").filter(|value| value.truthy()).map(|_| JsValue::Bool(true)));
    set_opt(&mut pairs, "now", live.and_then(|live| live.now.clone()));
    set_opt(&mut pairs, "todos", live.and_then(|live| live.todos.clone()));
    set_opt(&mut pairs, "context", live.and_then(|live| live.context.clone()));
    set_opt(&mut pairs, "usage", live.and_then(|live| live.usage.clone()));
    set_opt(&mut pairs, "lastMessage", live.and_then(|live| live.last_message.clone()).filter(|text| !text.is_empty()).map(JsValue::Str));
    set_opt(&mut pairs, "workingSince", live.and_then(|live| live.working_since.clone()).map(JsValue::Str));
    set_opt(&mut pairs, "bootingSince", if state == "booting" { source.booting_since.clone().map(JsValue::Str) } else { None });
    set_opt(&mut pairs, "turnDenied", live.map(|live| live.turn_denied).filter(|count| *count > 0).map(|count| JsValue::Num(count as f64)));
    set_opt(&mut pairs, "mergePreview", merge_preview(snapshot)?);
    set_opt(&mut pairs, "model", live.and_then(|live| live.model.clone()).map(JsValue::Str));
    set_opt(&mut pairs, "modelChange", live.and_then(|live| live.model_change.clone()).map(|(from, to)| object(vec![("from", Some(JsValue::Str(from))), ("to", Some(JsValue::Str(to)))])));
    set_opt(&mut pairs, "gateRepeat", source.gate_repeat.clone().map(|(count, checks)| object(vec![("count", Some(JsValue::Num(f64::from(count)))), ("checks", Some(JsValue::Str(checks)))])));
    set_opt(&mut pairs, "changeSize", source.change_size.as_ref().map(|size| {
        object(vec![("sha", Some(JsValue::str(&size.sha))), ("files", Some(JsValue::Num(size.files as f64))), ("lines", Some(JsValue::Num(size.lines as f64))), ("top", size.top.as_ref().map(JsValue::str))])
    }));
    set_opt(&mut pairs, "branch", source.branch.as_deref().and_then(clean_branch).map(JsValue::Str));
    set_opt(&mut pairs, "pendingFiles", if source.live { ports.pending.get(&source.id, ports.shared).map(super::agents_pending::to_value) } else { None });
    Ok(Row { id: source.id.clone(), value: object(pairs), attention: attention.is_some(), working: state == "working", last_activity, tokens })
}

/// 브랜치 이름은 git이 준 글이라 제어 문자·이스케이프를 거르고 길이를 자른다. 거르고 나서 비면 모름이다(`cleanBranch`)
fn clean_branch(branch: &str) -> Option<String> {
    let stripped = strip_ansi(branch);
    let kept: String = stripped.chars().filter(|c| !matches!(*c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}')).collect();
    let trimmed = trim(&kept);
    (!trimmed.is_empty()).then(|| truncate_utf16(trimmed, 200))
}

/// 목록을 계산한다. 모르는 것이 하나라도 있으면 `Err`(501)다
/// 단가를 정하는 환경 변수(있으면 비용이 Node와 달라 501). 이 모듈이 읽는 이름은 모두 `auth::ENV_KEYS`에 있어야 실제 바이너리에서 보인다(시험이 확인한다)
pub(crate) const PRICE_ENV: [&str; 5] = ["JANGSEUNG_PRICE_INPUT_PER_M", "JANGSEUNG_PRICE_OUTPUT_PER_M", "JANGSEUNG_PRICE_CACHE_READ_PER_M", "JANGSEUNG_PRICE_CACHE_WRITE_PER_M", "JANGSEUNG_TOKEN_PRICES_JSON"];
const PLANS_ENV: &str = "JANGSEUNG_TASK_PLANS_DIR";
const FLEETS_ENV: &str = "JANGSEUNG_FLEETS_DIR";

pub fn compute(ports: &Ports<'_>) -> Res<Overview> {
    compute_gap(ports, &|| {})
}

/// `compute`의 시험용 틈: 세션 표 잠금을 쥔 동안 세션마다 `gap`을 부른다. 시험이 이 틈에 실행 열기를 끼워 넣어 두 잠금이 엇갈려 멈추지 않는지 본다(#1849)
#[doc(hidden)]
pub fn compute_gap(ports: &Ports<'_>, gap: &dyn Fn()) -> Res<Overview> {
    no_records(ports.env, PLANS_ENV, "task-plans", "작업 분해 계획")?;
    no_records(ports.env, FLEETS_ENV, "fleets", "플릿")?;
    let sources = collect(ports, gap)?;
    let now = now_ms();
    let mut rows = sources.iter().map(|source| evaluate(source, ports, now)).collect::<Res<Vec<_>>>()?;
    // 개입 필요 먼저, 그다음 작업 중, 그다음 최근 활동 순. 하나뿐이면 Node의 `sort`는 비교 함수를 부르지 않는다
    if rows.len() >= 2 {
        for row in &rows {
            if !row.last_activity.chars().all(|c| (' '..='~').contains(&c)) {
                return Err("lastActivityAt에 보이는 ASCII가 아닌 글자가 있어 Node의 정렬(ICU)과 같은 순서를 확신할 수 없습니다".to_owned());
            }
        }
        let rank = |row: &Row| if row.attention { 0.0 } else if row.working { 1.0 } else { 2.0 };
        let keyed: Vec<usize> = (0..rows.len()).collect();
        let order = stable_sort_by(keyed, &|a, b| {
            let (a, b) = (&rows[*a], &rows[*b]);
            let by_rank = rank(a) - rank(b);
            if by_rank != 0.0 {
                by_rank
            } else {
                locale_compare(&b.last_activity, &a.last_activity)
            }
        });
        let mut slots: Vec<Option<Row>> = rows.into_iter().map(Some).collect();
        rows = order.into_iter().filter_map(|index| slots[index].take()).collect();
    }
    let mut total = [0.0f64; 4];
    let (mut attention, mut working) = (0.0, 0.0);
    for row in &rows {
        if row.attention {
            attention += 1.0;
        }
        if row.working {
            working += 1.0;
        }
        if let Some(tokens) = row.tokens {
            for (sum, add) in total.iter_mut().zip(tokens) {
                *sum += add;
            }
        }
    }
    let totals = object(vec![
        ("total", Some(JsValue::Num(rows.len() as f64))),
        ("attention", Some(JsValue::Num(attention))),
        ("working", Some(JsValue::Num(working))),
        (
            "tokens",
            Some(object(vec![
                ("inputTokens", Some(JsValue::Num(total[0]))),
                ("outputTokens", Some(JsValue::Num(total[1]))),
                ("cacheReadTokens", Some(JsValue::Num(total[2]))),
                ("cacheWriteTokens", Some(JsValue::Num(total[3]))),
            ])),
        ),
    ]);
    Ok(Overview { items: rows.into_iter().map(|row| (row.id, row.value)).collect(), totals })
}

#[cfg(test)]
mod env_key_tests {
    /// 이 모듈이 읽는 환경 변수가 실제 바이너리의 환경(`Env::from_process`)에 담기는가. 빠지면 시험의 `Env::from_pairs`로는 보이고 실제로는 늘 없는 것으로 읽혀, "모르면 501"이 "없음"으로 바뀐다(독립 검토 H1)
    #[test]
    fn 목록이_읽는_환경_변수는_모두_실제_환경에_담긴다() {
        let reads = super::PRICE_ENV.iter().copied().chain([super::PLANS_ENV, super::FLEETS_ENV, "JANGSEUNG_USER_TOKEN_LIMIT", "JANGSEUNG_USER_TOKEN_WINDOW", "HOME"]);
        let missing: Vec<&str> = reads.filter(|name| !crate::auth::is_env_key(name)).collect();
        assert_eq!(missing, Vec::<&str>::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 한_줄은_색_코드를_지우고_첫_비어_있지_않은_줄을_120자로_줄인다() {
        assert_eq!(one_line("\u{1b}[31m  컨테이너가   죽었습니다\u{1b}[0m\n둘째 줄").as_deref(), Some("컨테이너가 죽었습니다"));
        assert_eq!(one_line("\n \n뒤 줄").as_deref(), Some("뒤 줄"));
        assert_eq!(one_line("  \n "), None);
        let long = "가".repeat(130);
        assert_eq!(one_line(&long).unwrap(), format!("{}…", "가".repeat(120)));
        assert_eq!(truncate_title(&"나".repeat(81)), format!("{}…", "나".repeat(80)));
        assert_eq!(truncate_title("  짧은 제목  "), "짧은 제목");
    }

    #[test]
    fn 시작_창에서_셸이_앞이면_시작_창_알림을_빼고_시작_창이_아니면_앞_프로세스를_묻지_않는다() {
        // Node terminalStatusOf와 같다(#1873): 셸이라고 확인될 때만 "CLI가 떠 있지 않다"고만 알리고, 모르면 시작 창 알림을 그대로 둔다
        let snapshot = object(vec![]);
        let shown = |cli: bool, since: Option<u64>, now: u64, shell: bool| {
            let asked = std::cell::Cell::new(0);
            let status = terminal_status(cli, since, &snapshot, now, None, || {
                asked.set(asked.get() + 1);
                shell
            })
            .unwrap();
            (jangseung_guard::js_json::stringify(&status), asked.get())
        };
        let started = Some(1_000);
        let late = 1_000 + START_PENDING_MS;
        assert_eq!(shown(false, started, late, true), (r#"{"cli":"down"}"#.to_owned(), 1));
        assert_eq!(shown(false, started, late, false), (format!(r#"{{"cli":"down","waiting":"input","message":"{START_PENDING_MESSAGE}"}}"#), 1));
        // 시작 창이 아니면(CLI가 떠 있음, 첫 요청 없이 엶, 8초 전) 앞 프로세스를 묻지 않는다
        assert_eq!(shown(true, started, late, true), (r#"{"cli":"up"}"#.to_owned(), 0));
        assert_eq!(shown(false, None, late, true), (r#"{"cli":"down"}"#.to_owned(), 0));
        assert_eq!(shown(false, started, late - 1, true), (r#"{"cli":"down"}"#.to_owned(), 0));
    }

    #[test]
    fn 단가_환경이_비어_있으면_정하지_않은_것이다() {
        let env = |pairs: &[(&str, &str)]| Env::from_pairs(pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        assert!(!pricing_configured(&env(&[])));
        assert!(!pricing_configured(&env(&[("JANGSEUNG_PRICE_INPUT_PER_M", "  ")])));
        assert!(pricing_configured(&env(&[("JANGSEUNG_PRICE_INPUT_PER_M", "3")])));
        assert!(pricing_configured(&env(&[("JANGSEUNG_TOKEN_PRICES_JSON", "{}")])));
    }
}
