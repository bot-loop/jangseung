//! 세션 만들기(`POST /api/sessions`)의 **앞부분**(ADR-258, #1525). 요청을 거절하는 모든 갈래(400·403·404·500)를 Node와 같은 순서·같은 글로 답한다.
//! 이 앞부분은 **디스크와 docker에 아무것도 쓰지 않는다**: 읽는 것은 환경 변수, 프로젝트 폴더(`studio.yaml`·compose 파일), 프로젝트 등록부, 계정 목록 파일뿐이다.
//! 거절 갈래를 모두 지난 요청 가운데 **좁은 대상**(작업 복사본 방식 + 기본 계정 + `claude-code` + 데모 아님, 라우트는 늘 지연 기동)만 만든다(`create_run`, ADR-263).
//! 내 폴더 방식(`workspace: "local"`)은 일반 만들기(ADR-351)와 첫 요청과 함께 만들기(`route: direct`, ADR-364)에서 같은 좁은 대상으로 만든다. 규칙으로 고르기(`route: rules`)의 내 폴더 방식은 아직 501이다.
//! 그 밖의 요청은 만들기가 시작될 자리에서 **아무것도 만들기 전에** 501로 답한다. 좁은 대상이라도 이 엔진이 Node와 같게 할 수 없는 입력(`create_run::plan`이 만들기 전에 거른다)은 501이다.
//!
//! 판정 순서(Node: `app/api/sessions/route.ts` → `lib/server/{access,terminal-access,routed-session,sessions,ai-accounts,projects}.ts`)는 ADR-258의 표에 있다.
//! 이 모듈의 단계 번호는 그 표의 번호다. **뒤의 판정을 앞당겨 Node와 다른 답을 내지 않는다**: 순서 중간에 옮길 수 없는 판정(CLI 로그인 확인, Command Code·OpenCode 모델 목록 읽기)이
//! 끼어 있으면 그 자리에서 501이고 그 뒤의 거절 갈래는 옮기지 않는다.
//!
//! 막는 검사다. 판정마다 "막는 쪽인지 여는 쪽인지"를 적는다.
//! - 이 라우트에 닿는 조건(`Access::Allowed`, 로컬 토큰 쿠키): **여는 쪽(허용 목록)**. 앞단이 사용자를 확인한 요청만 닿는다(`serve::open_for`). 이 모듈은 사용자 이름을 쓰지 않는다.
//! - 세션 터미널 접근(`assert_local_request`): **막는 쪽**. 이 컴퓨터의 주소가 아니면 거절한다. 인증 설정을 읽지 못하면 이 컴퓨터의 주소만(Node와 같다).
//! - 백엔드·계정·프로젝트·workspace 검사: **막는 쪽**. 목록(`allowedBackends`)·계정 파일·프로젝트 폴더에 없으면 거절한다. 모르는 입력은 거절이 아니라 501(열지 않는다)이다.
//! - 내 폴더 방식의 허용(`JANGSEUNG_AUTH=none`일 때만, 403): **막는 쪽**. 인증 설정을 읽지 못하면 허용하지 않는다(`auth_is_none`이 `Some(true)`일 때만 연다).
//! - 내 폴더 방식을 만들 대상에 넣는 판정(`narrow`): **여는 쪽(허용 목록)**. `route`가 없고 claude-code·기본 계정일 때만 연다. 사용자 폴더의 자리(`project.root`)를 글자로 읽지 못하거나 절대 경로가 아니면 `create_run::plan`이 501로 닫는다.
//! - 내 폴더 점유(`claim_local_folder`, `create_run`): **막는 쪽(거부 목록)**. 같은 폴더인지 모르면 409로 거절한다(Node와 같은 레지스트리 판정).
//! - 규칙으로 고르기의 후보 훑기(`check_rules`, ADR-349): **여는 쪽**(규칙이 고른 AI로 만든다). 로그인을 확인하지 못하는 후보에 닿거나 규칙 파일·키워드를 Node와 같게 읽는다고 확신할 수 없으면 건너뛰지 않고 501이다.
//! - 프로젝트 찾기(`projects::find`): **여는 쪽(허용 목록)**. 폴더 이름은 id의 꼴(`[a-z0-9-]`)과 `read_dir` 이름이 정확히 같을 때만 연다.
//! - 파싱 상한(`MAX_CREATE_BODY_BYTES`)·알 수 없는 본문: 501(열지 않는다).
use std::sync::Arc;

use axum::http::header::HeaderMap;
use axum::response::Response;
use jangseung_guard::js_json::{self, JsObject, JsValue, LoneParseError};
use hyper::body::Bytes;

use super::backend_ready::{assert_backend_ready, PreflightRequest, DEFAULT_PREFLIGHT_TIMEOUT};
use super::create_reads::ReadFailure;
use super::create_run::{self, Plan};
use super::backend_rules;
use super::first_request::{self, Routed};
use jangseung_guard::backend_rules::{match_candidates, Chooser, Intent, Kind, Next};
use super::terminal_open;
use super::projects::{self, Find, FoundProject};
use super::serve::{error_json, experimental_enabled, not_implemented, EngineApp};
use crate::auth::{self, Env};
use crate::routes::ai_accounts;

/// 만들기 본문을 **파싱하는** 상한: 64KiB. 정상 본문은 프로젝트 id·백엔드 이름·모델 이름·첫 요청 글이다(첫 요청은 사람이 쓴 글이다).
/// 파서의 `JsObject::set`이 키마다 선형으로 훑어 서로 다른 키가 수십만 개인 본문에서 O(n²)이 되므로(ADR-257 보안 검토, 트러블슈팅 370), 넘으면 파싱하지 않고 모른다(501)로 닫는다.
/// 10MB 상한의 413(`MAX_BODY_BYTES`)은 이보다 앞이다. 64KiB를 넘는 첫 요청은 이 엔진에서 501이다(Node는 받는다)
pub const MAX_CREATE_BODY_BYTES: usize = 64 * 1024;

/// 만들기가 실제로 시작될 자리에 닿았으나 좁은 대상이 아닐 때의 501 글(서버 경로는 싣지 않는다)
const REACHED_CREATE: &str = "세션을 만드는 단계(작업 복사본·샌드박스)에 닿았습니다. 이 엔진은 기본 계정의 Claude Code 세션(작업 복사본·내 폴더 방식)만 만들고 이 요청은 아직 만들지 않아 아무것도 만들지 않았습니다";

/// 판정의 결과: 거절·모름은 `Err`(응답), 만들기가 시작될 자리까지 오면 `Ok`
pub(super) type Check<T> = Result<T, Response>;

/// 이 모듈이 판정할 수 없는 입력(501)
pub(super) fn unknown(reason: &str) -> Response {
    not_implemented(&format!("Node와 같은 답을 확신할 수 없어 답하지 않습니다: {reason}"))
}

pub(super) fn bad(status: u16, message: &str) -> Response {
    error_json(status, message)
}

/// 요청 본문이 JS의 읽기와 갈릴 수 있을 때(짝 없는 서로게이트로 적은 글)는 그 글을 응답에 싣지 않는다: 이 읽기는 U+FFFD로 바꿔 읽는다
fn echoable(text: &str) -> Check<&str> {
    if text.contains('\u{FFFD}') {
        return Err(unknown("요청의 글에 읽는 방식이 갈릴 수 있는 글자가 있어 응답에 싣지 않습니다"));
    }
    Ok(text)
}

/// `POST /api/sessions`. 판정 순서는 ADR-258의 표다. 거절 갈래를 모두 지난 좁은 대상만 만든다(ADR-263). `user`는 인증 판단이 확인한 사용자(세션의 만든 사람)
pub async fn handle(app: &Arc<EngineApp>, headers: &HeaderMap, raw: Bytes, user: &str) -> Response {
    match check(app, headers, raw).await {
        Ok(plan) => create_run::execute(app, plan, user).await,
        Err(response) => response,
    }
}

async fn check(app: &EngineApp, headers: &HeaderMap, raw: Bytes) -> Check<Plan> {
    let env = app.env();
    // 1) 본문: `(await request.json().catch(() => ({})))`
    let body = parse_body(raw).await?;
    let field = |name: &str| body.prop(name);

    // 2) 세션 터미널: `body.terminal === true`면 `assertTerminalAccess`(이 컴퓨터 주소 → 로컬 토큰 → 사용자 → 세션 복구). 일반 `requireUser`는 앞단이 이미 확인했다
    let terminal_requested = matches!(field("terminal"), Some(JsValue::Bool(true)));
    if terminal_requested {
        assert_local_request(env, headers)?;
        // 로컬 토큰은 앞단(`auth::decide`)이 모든 요청에 요구한다(ADR-252). 여기서 다시 보지 않는다
        // Node는 이 자리에서 `recoverSessions()`를 하지만 이 엔진은 하지 않는다: 복구는 이전 서버가 남긴 샌드박스를 치우려고 docker를 부를 수 있어 "아무것도 쓰지 않는다"와 맞지 않는다(ADR-258 결정 2)
    }

    // 3) projectId
    let Some(JsValue::Str(project_id)) = field("projectId") else { return Err(bad(400, "projectId가 필요합니다")) };
    // 4) accountId는 글자여야 한다(목록에 있는지는 만들 때 본다)
    let account_id = match field("accountId") {
        None => None,
        Some(JsValue::Str(id)) => Some(id.as_str()),
        Some(_) => return Err(bad(400, "accountId는 문자열이어야 합니다")),
    };
    // 5) workspace: `body.workspace ?? 'copy'`
    let local = match field("workspace") {
        None | Some(JsValue::Null) => false,
        Some(JsValue::Str(value)) if value == "copy" => false,
        Some(JsValue::Str(value)) if value == "local" => true,
        Some(_) => return Err(bad(400, "workspace는 copy나 local이어야 합니다")),
    };

    // 6) route가 있으면 규칙·직접 고름 길(`startRoutedSession`)
    if let Some(route) = field("route") {
        return check_routed(app, &body, route, project_id, account_id, local, terminal_requested).await;
    }
    check_plain(app, &body, project_id, account_id, local).await
}

// ───────────────────────── 본문 ─────────────────────────

/// 본문을 읽는다. `request.json()`은 UTF-8 BOM을 떼고 잘못된 UTF-8은 U+FFFD로 읽는다. 읽지 못하면(빈 본문 포함) `{}`다.
/// JSON `null`은 Node가 `body.terminal`에서 TypeError를 던져 500으로 답한다(글이 V8의 오류 글이다): 옮기지 않고 모른다(501).
/// 파싱은 `spawn_blocking`에서 한다(큰 본문이 실행 스레드를 막지 않게)
async fn parse_body(raw: Bytes) -> Check<JsValue> {
    if raw.len() > MAX_CREATE_BODY_BYTES {
        return Err(unknown("요청 본문이 커서 읽지 않았습니다"));
    }
    let parsed = tokio::task::spawn_blocking(move || read_json(&raw)).await.unwrap_or(Read::Unknown);
    match parsed {
        Read::Value(value) => Ok(value),
        Read::Empty => Ok(JsValue::Obj(JsObject::new())),
        Read::Unknown => Err(unknown("요청 본문을 Node와 같게 읽는다고 확신할 수 없습니다")),
    }
}

enum Read {
    Value(JsValue),
    /// JS도 읽지 못하는 글(깨진 JSON·빈 본문): `{}`로 본다
    Empty,
    /// JSON `null`, 깊이 상한을 넘은 글, 이 읽기는 못 읽지만 JS는 읽는 글
    Unknown,
}

fn read_json(raw: &[u8]) -> Read {
    let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let text = String::from_utf8_lossy(raw);
    match js_json::parse(&text) {
        Ok(JsValue::Null) => Read::Unknown,
        Ok(value) => Read::Value(value),
        Err(_) => match js_json::parse_lone_encoded(&text) {
            Err(LoneParseError::Invalid) => Read::Empty,
            Err(LoneParseError::TooDeep) | Ok(_) => Read::Unknown,
        },
    }
}

// ───────────────────────── 환경에서 읽는 판정 ─────────────────────────

const SESSION_MODES: [&str; 7] = ["api", "claude-code", "codex", "commandcode", "opencode", "gemini", "demo"];
const SESSION_BACKENDS: [&str; 6] = ["api", "claude-code", "codex", "commandcode", "opencode", "gemini"];

/// `sessionMode()`: 모르는 값은 500(오타가 조용히 다른 모드로 떨어지지 않게)
fn session_mode(env: &Env) -> Check<&'static str> {
    session_mode_text(env).map_err(|message| bad(500, &message))
}

fn session_mode_text(env: &Env) -> Result<&'static str, String> {
    let value = env.get("JANGSEUNG_MODE").map(auth::js_trim).unwrap_or("");
    if value.is_empty() {
        return Ok("api");
    }
    match SESSION_MODES.iter().find(|known| **known == value) {
        Some(mode) => Ok(mode),
        None => Err(format!("JANGSEUNG_MODE는 api, claude-code, codex, commandcode, opencode, gemini, demo 중 하나여야 합니다 (지금 값: {value})")),
    }
}

/// `allowedBackends(serverMode)`: 서버 모드가 먼저, `JANGSEUNG_BACKENDS`(쉼표, 앞뒤 공백, 빈 항목 뺌)가 그 뒤에 들어간 순서. demo는 demo뿐
fn allowed_backends(env: &Env, server_mode: &'static str) -> Check<Vec<&'static str>> {
    allowed_backends_text(env, server_mode).map_err(|message| bad(500, &message))
}

fn allowed_backends_text(env: &Env, server_mode: &'static str) -> Result<Vec<&'static str>, String> {
    if server_mode == "demo" {
        return Ok(vec!["demo"]);
    }
    let mut allowed = vec![server_mode];
    for raw in env.get("JANGSEUNG_BACKENDS").unwrap_or("").split(',') {
        let value = auth::js_trim(raw);
        if value.is_empty() {
            continue;
        }
        let Some(known) = SESSION_BACKENDS.iter().find(|known| **known == value) else {
            return Err(format!("JANGSEUNG_BACKENDS에 알 수 없는 백엔드가 있습니다: {value} (api, claude-code, codex, commandcode, opencode, gemini)"));
        };
        if !allowed.contains(known) {
            allowed.push(known);
        }
    }
    Ok(allowed)
}

/// `allowedBackends()`(서버 모드도 그 자리에서 읽는다). 규칙 파일 읽기(`backend_rules`)가 형식 검사에 쓴다. 서버 설정이 틀리면 그 글
pub(super) fn allowed_list(env: &Env) -> Result<Vec<&'static str>, String> {
    allowed_backends_text(env, session_mode_text(env)?)
}

/// `assertResumableBackend(snapshot)`(다시 켜기, ADR-347): 세션이 저장한 백엔드를 **지금 서버가 허용**해야 한다(허용 목록이다: 목록에 없으면 409). 서버 설정이 틀리면 Node처럼 500
pub(super) fn resumable_backend(env: &Env, backend: &str) -> Check<()> {
    let allowed = allowed_backends(env, session_mode(env)?)?;
    if allowed.contains(&backend) {
        return Ok(());
    }
    Err(bad(
        409,
        &format!("이 세션은 {backend} 백엔드로 만들었는데, 지금 스튜디오는 이 백엔드를 허용하지 않습니다. JANGSEUNG_MODE={backend}로 실행하거나 JANGSEUNG_BACKENDS에 {backend}를 넣은 뒤 이어서 작업하세요"),
    ))
}

/// `resolveSessionBackend(requested)`: 요청이 없으면(빈 글자 포함) 서버 모드, 있으면 허용 목록에서만 받는다
fn resolve_backend(env: &Env, requested: Option<&str>) -> Check<&'static str> {
    let server_mode = session_mode(env)?;
    let allowed = allowed_backends(env, server_mode)?;
    if server_mode == "demo" {
        if requested.is_some_and(|value| !value.is_empty() && value != "demo") {
            return Err(bad(400, "데모 모드에서는 백엔드를 고를 수 없습니다"));
        }
        return Ok("demo");
    }
    let Some(requested) = requested.filter(|value| !value.is_empty()) else { return Ok(server_mode) };
    match allowed.iter().find(|backend| **backend == requested) {
        Some(backend) => Ok(backend),
        None => Err(bad(400, &format!("이 서버에서 쓸 수 없는 백엔드입니다: {} (쓸 수 있는 백엔드: {})", echoable(requested)?, allowed.join(", ")))),
    }
}

/// `sessionTokenLimit()`: `JANGSEUNG_SESSION_TOKEN_LIMIT`는 비었거나 양의 정수여야 한다(밑줄은 무시). 아니면 500
fn check_token_limit(env: &Env) -> Check<()> {
    let Some(value) = env.get("JANGSEUNG_SESSION_TOKEN_LIMIT") else { return Ok(()) };
    let text = auth::js_trim(value).replace('_', "");
    if text.is_empty() {
        return Ok(());
    }
    // `/^\d+$/`(ASCII 숫자)이고 `Number(text) > 0`: 0만으로 된 글은 거절한다
    if !text.bytes().all(|b| b.is_ascii_digit()) || text.bytes().all(|b| b == b'0') {
        return Err(bad(500, &format!("JANGSEUNG_SESSION_TOKEN_LIMIT는 양의 정수여야 합니다 (지금 값: {value})")));
    }
    Ok(())
}

/// `previewConfig()`: `JANGSEUNG_PREVIEW_DOMAIN`을 정했으면 점이 들어간 호스트 이름이어야 하고 `JANGSEUNG_PREVIEW_PORT`(기본 4100)는 1~65535의 정수여야 한다. 아니면 500
fn check_preview(env: &Env) -> Check<()> {
    let Some(domain) = env.get("JANGSEUNG_PREVIEW_DOMAIN").map(auth::js_trim).filter(|value| !value.is_empty()) else { return Ok(()) };
    // 소문자로 바꾼 글을 오류 글에 싣는다: ASCII가 아니면 JS와 같은 글이 되는지 확신할 수 없다
    if !domain.is_ascii() {
        return Err(unknown("미리보기 도메인에 ASCII가 아닌 글자가 있습니다"));
    }
    let domain = domain.to_ascii_lowercase();
    let port_text = env.get("JANGSEUNG_PREVIEW_PORT");
    let port = match port_text {
        None => 4100.0,
        Some(text) => auth::js_number(text).unwrap_or(f64::NAN),
    };
    let valid_domain = {
        let labels: Vec<&str> = domain.split('.').collect();
        labels.len() >= 2
            && labels.iter().all(|label| {
                let bytes = label.as_bytes();
                let alnum = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
                !bytes.is_empty() && alnum(&bytes[0]) && alnum(&bytes[bytes.len() - 1]) && bytes.iter().all(|b| alnum(b) || *b == b'-')
            })
    };
    if valid_domain && port.is_finite() && port.fract() == 0.0 && (1.0..=65535.0).contains(&port) {
        return Ok(());
    }
    Err(bad(500, &format!("JANGSEUNG_PREVIEW_DOMAIN은 점이 들어간 호스트 이름, JANGSEUNG_PREVIEW_PORT는 포트 번호여야 합니다 (지금 값: {domain}, {})", port_text.unwrap_or("4100"))))
}

// ───────────────────────── 세션 터미널 판정 ─────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalMode {
    Container,
    Host,
}

/// `resolveTerminalMode(env)`의 결과
pub(super) struct Terminal {
    pub(super) allowed: bool,
    pub(super) mode: Option<TerminalMode>,
    pub(super) reason: String,
    /// 인증을 켠 서버 방식이 닫힌 까닭이다(`terminalClosedMessage`가 이 까닭을 그대로 보인다)
    pub(super) server: bool,
}

/// `resolveTerminalMode(env)`(`lib/server/terminal-allowed.ts`)를 같은 순서로 옮겼다. 허용 목록이다: 아래에 적은 조합만 열고 모르는 값·틀린 설정은 닫는다
pub(super) fn resolve_terminal(env: &Env) -> Terminal {
    let value = env.get("JANGSEUNG_TERMINAL").map(auth::js_trim).unwrap_or("");
    let mode = match value {
        "" | "host" => TerminalMode::Host,
        "container" => TerminalMode::Container,
        other => {
            return Terminal { allowed: false, mode: None, reason: format!("JANGSEUNG_TERMINAL은 container, host 중 하나여야 합니다 (지금 값: {other})"), server: false };
        }
    };
    let closed = |reason: &str, server: bool| Terminal { allowed: false, mode: Some(mode), reason: reason.to_string(), server };
    match auth::auth_mode_name(env) {
        Some("none") => {
            if mode == TerminalMode::Container && !experimental_enabled(env) {
                return closed("컨테이너 방식 세션 터미널은 JANGSEUNG_EXPERIMENTAL=1이 필요합니다", false);
            }
            Terminal { allowed: true, mode: Some(mode), reason: String::new(), server: false }
        }
        Some("token" | "proxy") => {
            if env.get("JANGSEUNG_SERVER_TERMINAL").map(auth::js_trim) != Some("1") {
                return closed("세션 터미널은 개인 PC 모드에서만 씁니다. 인증을 켠 서버 방식에서는 운영자가 JANGSEUNG_SERVER_TERMINAL=1로 켜야 합니다(컨테이너 방식, JANGSEUNG_TERMINAL=container, JANGSEUNG_EXPERIMENTAL=1도 필요합니다)", true);
            }
            if value != "container" {
                return closed("인증을 켠 서버 방식의 세션 터미널은 컨테이너 안에서만 돕니다. JANGSEUNG_TERMINAL=container를 적으세요(이 컴퓨터 방식은 서버 방식에서 쓰지 않습니다)", true);
            }
            if !experimental_enabled(env) {
                return closed("서버 방식의 컨테이너 세션 터미널은 JANGSEUNG_EXPERIMENTAL=1이 필요합니다", true);
            }
            Terminal { allowed: true, mode: Some(TerminalMode::Container), reason: String::new(), server: false }
        }
        _ => closed("세션 터미널은 개인 PC 모드에서만 씁니다(인증 설정을 읽지 못했습니다)", false),
    }
}

/// `terminalClosedMessage()`
pub(super) fn terminal_closed_message(env: &Env) -> String {
    let resolved = resolve_terminal(env);
    if !resolved.allowed && resolved.server {
        return resolved.reason;
    }
    "세션 터미널은 개인 PC 모드에서만 씁니다(컨테이너 방식은 JANGSEUNG_EXPERIMENTAL=1도 필요합니다)".to_string()
}

/// `assertLocalRequest(headers)`: 인증을 켠 서버 방식(token·proxy)이면 운영자가 서버 방식 터미널을 켰을 때(`resolved.allowed`)는 어느 주소든, 아니면 이 컴퓨터 주소만 받는다.
/// 인증을 끈 개인 PC(설정을 읽지 못한 경우 포함)는 이 컴퓨터의 주소만 받는다. `JANGSEUNG_ALLOWED_HOSTS`의 이름은 앞단(`decide`)은 받지만 이 검사는 받지 않는다.
/// **막는 쪽**: 주소를 모르면(Host 없음·모르는 꼴) 이 컴퓨터 주소가 아니다
pub(super) fn assert_local_request(env: &Env, headers: &HeaderMap) -> Check<()> {
    let host: Vec<(String, String)> = headers.get_all("host").iter().map(|value| ("host".to_string(), auth::latin1(value.as_bytes()))).collect();
    let loopback = auth::is_loopback_host(&host);
    let resolved = resolve_terminal(env);
    if matches!(auth::auth_mode_name(env), Some("token" | "proxy")) {
        if resolved.allowed || loopback {
            return Ok(());
        }
        return Err(bad(403, &resolved.reason));
    }
    if !loopback {
        return Err(bad(403, "세션 터미널은 이 컴퓨터의 주소(127.0.0.1 · localhost)로 연 화면에서만 씁니다"));
    }
    Ok(())
}

/// `terminalBackends(mode)(backend)`: 터미널로 띄울 수 없는 까닭. 띄울 수 있으면 `None`
pub(super) fn terminal_backend_reason(env: &Env, mode: TerminalMode, backend: &str) -> Option<String> {
    let experimental_cli = |name: &str, label: &str| -> Option<String> {
        if mode != TerminalMode::Host {
            return Some(format!("{name} 세션은 이 컴퓨터 방식 터미널(JANGSEUNG_TERMINAL=host)에서만 띄웁니다. 컨테이너 방식은 지원하지 않습니다"));
        }
        if !experimental_enabled(env) {
            return Some(format!("{label} 세션 터미널은 실험 기능이라 JANGSEUNG_EXPERIMENTAL=1이 필요합니다"));
        }
        None
    };
    match backend {
        "claude-code" | "codex" => None,
        // API(자체 CLI)는 이 컴퓨터 방식만(ADR-245)
        "api" => (mode != TerminalMode::Host).then(|| "컨테이너 방식 터미널은 API 모드(자체 CLI)를 띄우지 않습니다. Claude Code나 Codex를 고르세요".to_string()),
        "commandcode" => experimental_cli("Command Code", "Command Code"),
        "opencode" => experimental_cli("OpenCode", "OpenCode"),
        "gemini" => experimental_cli("Gemini", "Gemini"),
        _ => Some("터미널에서 띄울 수 없는 AI입니다(Claude Code·Codex·Command Code·OpenCode·Gemini·API만)".to_string()),
    }
}

// ───────────────────────── 프로젝트·계정 ─────────────────────────

/// `findProject(id)`가 `undefined`면 404. 읽는 방식을 확신할 수 없으면 501
async fn require_project(env: &Env, project_id: &str) -> Check<Box<FoundProject>> {
    match projects::find(env, project_id).await {
        Find::Found(found) => Ok(found),
        Find::NotFound => Err(bad(404, "프로젝트를 찾을 수 없습니다")),
        Find::Unknown(reason) => {
            // 서버의 경로는 응답에 싣지 않고 로그에만 남긴다
            eprintln!("[b-studio 앞단] 프로젝트를 Node와 같게 찾는다고 확신할 수 없어 세션 만들기를 501로 답합니다: {reason}");
            Err(unknown("프로젝트를 찾는 설정을 Node와 같게 읽는다고 확신할 수 없습니다(서버 로그에 까닭)"))
        }
    }
}

/// `resolveSessionAccount(accountId, backend)`: 목록에 없거나 다른 CLI의 계정이면 400
async fn resolve_account(env: &Env, account_id: Option<&str>, backend: &str) -> Check<()> {
    let Some(id) = account_id else { return Ok(()) };
    let (env_copy, id_owned) = (env.clone(), id.to_string());
    let found = tokio::task::spawn_blocking(move || ai_accounts::find(&env_copy, &id_owned)).await.unwrap_or(None);
    match found {
        None => Err(unknown("계정 목록 파일을 Node와 같게 읽는다고 확신할 수 없습니다")),
        Some(None) => Err(bad(400, &format!("계정이 목록에 없습니다: {}", echoable(id)?))),
        Some(Some(account)) if account.backend != backend => Err(bad(400, &format!("{} 계정은 {}의 계정입니다(고른 AI: {backend})", account.name, account.backend))),
        Some(Some(_)) => Ok(()),
    }
}

// ───────────────────────── route 없이: 일반 세션 만들기 ─────────────────────────

/// `route`가 없는 요청: 라우트의 나머지 검사 → `newSessionModel` → `createSession`의 거절 갈래. `findProject`가 성공한 자리가 만들기가 시작될 자리다:
/// 좁은 대상이면 `create_run::plan`이 만들 수 있는지 아무것도 만들기 전에 마저 거른 뒤 `Plan`을 돌려주고, 아니면 501이다
async fn check_plain(app: &EngineApp, body: &JsValue, project_id: &str, account_id: Option<&str>, local: bool) -> Check<Plan> {
    let env = app.env();
    // 7) `terminal`은 route와 함께만(terminal: true는 위 2)에서 접근 검사를 이미 지났다)
    if body.prop("terminal").is_some() {
        return Err(bad(400, "terminal은 route(rules·direct)와 함께만 받습니다"));
    }
    // 8) 모델: `body.model ?? body.modelId`(둘 다 null이면 null이라 거절된다)
    let requested_model = match (body.prop("model"), body.prop("modelId")) {
        (Some(JsValue::Null) | None, other) => other,
        (model, _) => model,
    };
    if requested_model.is_some_and(|value| !matches!(value, JsValue::Str(_))) {
        return Err(bad(400, "model은 문자열이어야 합니다"));
    }
    // 9) backend는 글자여야 한다
    let requested_backend = match body.prop("backend") {
        None => None,
        Some(JsValue::Str(value)) => Some(value.as_str()),
        Some(_) => return Err(bad(400, "backend는 문자열이어야 합니다")),
    };
    // 10) `resolveSessionBackend`: 500(설정)·400(허용 목록 밖)
    let backend = resolve_backend(env, requested_backend)?;
    // 11) `newSessionModel`: Command Code·OpenCode는 모델 목록을 읽어(CLI를 실행할 수 있다) 고른 모델을 검사한다. 옮길 수 없는 판정이 여기서 끼어든다: 이 뒤는 501
    if backend == "commandcode" || backend == "opencode" {
        return Err(unknown("이 백엔드는 모델 목록을 읽어 검사해야 해서(CLI를 실행할 수 있다) 이 엔진이 판정하지 않습니다"));
    }
    // 12) `createSession`: 계정(400) → 토큰 한도(500) → 미리보기 설정(500) → 내 폴더(403) → 프로젝트(404). 빈 accountId는 넘기지 않는다(`accountId ? { accountId } : {}`)
    resolve_account(env, account_id.filter(|id| !id.is_empty()), backend).await?;
    check_token_limit(env)?;
    check_preview(env)?;
    check_local_allowed(env, local)?;
    let found = require_project(env, project_id).await?;
    // 13) 여기부터 `recoverSessions`·폴더 점유(`claimFolder`, 내 폴더 방식만)·`startSession`(폴더 만들기, 작업 복사본, 샌드박스)이다.
    //     좁은 대상(작업 복사본·내 폴더 방식, 계정을 고르지 않음, `claude-code`)만 만든다. 계정을 고른 요청은 기본 계정(CLI 이름과 같은 id)이어도 만들지 않는다:
    //     목록 파일의 같은 id 항목이 설정 폴더를 가질 수 있어 Node가 계정을 붙이는지 이 엔진이 확신할 수 없다. 그 밖은 아무것도 만들기 전에 501.
    //     폴더 점유는 Node처럼 복구 뒤에 잡는다(`create_run::Run::go`)
    let narrow = backend == "claude-code" && account_id.filter(|id| !id.is_empty()).is_none();
    if !narrow {
        return Err(not_implemented(REACHED_CREATE));
    }
    let requested = match requested_model {
        Some(JsValue::Str(text)) => Some(text.as_str()),
        _ => None,
    };
    let workspace = if local { create_run::Kind::Local } else { create_run::Kind::Copy };
    create_run::plan(app, project_id, session_mode(env)?, requested, *found, None, workspace).await
}

// ───────────────────────── route가 있으면: 규칙·직접 고름 ─────────────────────────

/// `route`가 있는 요청. 라우트의 검사 → `startRoutedSession`(터미널로만) → `findProject` → `chooseDirect`(허용 → 터미널로 띄울 수 있는가 → CLI 로그인 확인) → `createSession`.
/// 직접 고른 claude-code는 좁은 대상(복사본·기본 계정·이 컴퓨터 방식 터미널)이면 만든 뒤 터미널을 열며 첫 요청을 넘긴다(T9, ADR-340). 규칙으로 고르기는 `check_rules`(ADR-349)
async fn check_routed(app: &EngineApp, body: &JsValue, route: &JsValue, project_id: &str, account_id: Option<&str>, local: bool, terminal_requested: bool) -> Check<Plan> {
    let env = app.env();
    let rules = match route {
        JsValue::Str(value) if value == "rules" => true,
        JsValue::Str(value) if value == "direct" => false,
        _ => return Err(bad(400, "route는 rules나 direct여야 합니다")),
    };
    let field = |name: &str| body.prop(name);
    if rules && (field("backend").is_some() || field("model").is_some() || field("modelId").is_some() || account_id.is_some()) {
        return Err(bad(400, "규칙으로 고를 때는 backend·model·accountId를 함께 보내지 않습니다"));
    }
    let mut direct_backend: Option<&str> = None;
    if !rules {
        match field("backend") {
            Some(JsValue::Str(value)) if !value.is_empty() => direct_backend = Some(value.as_str()),
            _ => return Err(bad(400, "직접 고를 때는 backend가 필요합니다")),
        }
        if field("model").is_some_and(|value| !matches!(value, JsValue::Str(_))) {
            return Err(bad(400, "model은 문자열이어야 합니다"));
        }
        if field("modelId").is_some() {
            return Err(bad(400, "직접 고를 때는 modelId 대신 model을 씁니다"));
        }
    }
    let request_text = match field("request") {
        Some(JsValue::Str(text)) if !auth::js_trim(text).is_empty() => Some(auth::js_trim(text)),
        _ => None,
    };
    let Some(request_text) = request_text else {
        return Err(bad(400, "규칙이나 직접 고름으로 보낼 때는 request(첫 요청)가 필요합니다"));
    };
    let ask = match field("intent") {
        None | Some(JsValue::Null) => false,
        Some(JsValue::Str(value)) if value == "build" => false,
        Some(JsValue::Str(value)) if value == "ask" => true,
        Some(_) => return Err(bad(400, "intent는 build나 ask여야 합니다")),
    };
    if field("terminal").is_some_and(|value| !matches!(value, JsValue::Bool(true))) {
        return Err(bad(400, "terminal은 true만 받습니다"));
    }
    if field("allowCheckChanges").is_some_and(|value| !matches!(value, JsValue::Bool(_))) {
        return Err(bad(400, "allowCheckChanges는 true나 false여야 합니다"));
    }
    // `startRoutedSession`: 첫 요청은 터미널로만 보낸다
    if !terminal_requested {
        return Err(bad(400, "첫 요청은 세션 터미널로만 보냅니다(terminal: true를 함께 보내세요). 채팅식 실행은 지원하지 않습니다"));
    }
    let terminal = resolve_terminal(env);
    if !terminal.allowed {
        return Err(bad(400, &format!("터미널로 보낼 수 없는 서버입니다. {}", terminal_closed_message(env))));
    }
    let found = require_project(env, project_id).await?;
    let mode = terminal.mode.unwrap_or(TerminalMode::Host);
    // 확인 선언 변경 허용은 만들기 실행의 첫 요청에서만 켠다(Node: `allowCheckChanges === true && intent === 'build'`). 세우고 지우는 것은 만든 뒤(`first_request::finish`, ADR-345)
    let allow_check_changes = matches!(field("allowCheckChanges"), Some(JsValue::Bool(true))) && !ask;
    // 규칙으로 고르기(`chooseBackend`, ADR-349): 규칙 파일을 읽고 맞는 후보마다 허용 → 터미널로 띄울 수 있는가 → CLI 로그인 확인
    let Some(backend) = direct_backend else {
        return check_rules(app, project_id, found, &request_text, ask, local, allow_check_changes, mode).await;
    };
    // `chooseDirect`: 허용 목록(400) → 터미널로 띄울 수 있는가(400) → CLI 로그인 확인
    let allowed = allowed_backends(env, session_mode(env)?)?;
    if !allowed.contains(&backend) {
        return Err(bad(400, &format!("이 스튜디오가 허용하지 않는 백엔드입니다(JANGSEUNG_BACKENDS): {}", echoable(backend)?)));
    }
    if let Some(reason) = terminal_backend_reason(env, mode, backend) {
        return Err(bad(400, &format!("{}: {reason}", echoable(backend)?)));
    }
    // 여기부터는 이 엔진이 만들고 여는 좁은 대상만 간다. 그 밖은 **아무것도 만들거나 실행하기 전에** 501이다(허용 목록: 모르는 것은 닫는다).
    // 대상은 작업 복사본 + 기본 계정 + claude-code + 이 컴퓨터 방식 터미널이다. 계정을 고른 요청은 기본 계정(CLI 이름과 같은 id)이어도 만들지 않는다(`create_run`과 같은 까닭)
    if backend != "claude-code" {
        return Err(unknown("첫 요청과 함께 만들기는 claude-code만 옮겼습니다"));
    }
    if account_id.is_some_and(|id| !id.is_empty()) {
        return Err(unknown("첫 요청과 함께 만들기는 기본 계정만 옮겼습니다"));
    }
    let requested_model = match field("model") {
        Some(JsValue::Str(text)) => Some(text.as_str()),
        _ => None,
    };
    let routed = Routed::new(&request_text, ask, requested_model, allow_check_changes);
    narrow_first_request(app, &request_text, routed.paste())?;
    // `chooseDirect`의 로그인 확인. 안 되면 409, 확신할 수 없으면 501. 세션을 만들기 전이다
    if let Err(message) = claude_code_ready(app, &found).await? {
        return Err(bad(409, &format!("고른 AI를 쓸 수 없어 요청을 보내지 않았습니다. {backend}: {message}")));
    }
    let model = routed.model().map(str::to_owned);
    // 이 뒤는 일반 만들기와 같다(`createSession`): 계정(고르지 않음) → 토큰 한도(500) → 미리보기 설정(500) → 모델 기본값 → 작업 복사본·샌드박스
    check_token_limit(env)?;
    check_preview(env)?;
    check_local_allowed(env, local)?;
    let workspace = if local { create_run::Kind::Local } else { create_run::Kind::Copy };
    create_run::plan(app, project_id, session_mode(env)?, model.as_deref(), *found, Some(routed), workspace).await
}

/// 내 폴더 방식의 허용(`createSession`의 `localFolderAllowed`, 403): 인증을 끈 개인 PC에서만. **막는 쪽**이라 인증 설정을 읽지 못하면 허용하지 않는다
fn check_local_allowed(env: &Env, local: bool) -> Check<()> {
    if local && !matches!(auth::auth_is_none(env), Some(true)) {
        return Err(bad(403, "내 폴더에서 바로 작업하기는 인증을 끈 개인 PC(JANGSEUNG_AUTH=none)에서만 쓸 수 있습니다. 여러 사람이 쓰는 서버에서는 복사본으로 시작하세요"));
    }
    Ok(())
}

/// 첫 요청과 함께 만들기의 좁은 대상 가운데 고른 AI와 무관한 조건. 아무것도 만들거나 실행하기 전에 501이다
fn narrow_first_request(app: &EngineApp, request_text: &str, paste: &str) -> Check<()> {
    let env = app.env();
    // 요구사항 id(`R4.1` 같은 토큰)가 든 요청은 설계 문서의 승인 상태를 읽어 막을 수 있다(`assertDesignApprovedForRequest`). 그 판정은 옮기지 않았다.
    // 읽기만 요청도 같다(Node는 만들기 의도에서만 보지만, 의도로 가르지 않고 닫는다: 넓게 닫는 쪽으로 틀린다).
    // **원문과 CLI로 갈 다듬은 글을 모두 본다**: 원문만 보면 `R` 뒤에 제어 문자를 끼운 글이 검사를 비켜 가고 다듬은 뒤 `R4.1`이 되어 CLI로 간다(독립 검토 지적, Node도 같은 틈)
    let ids_in = |text: &str| !jangseung_guard::test_discovery::extract_requirement_ids(text).is_empty();
    if ids_in(request_text) || ids_in(paste) {
        return Err(unknown("요구사항 id가 든 첫 요청은 설계 문서의 승인 상태를 읽어야 해서 이 엔진이 아직 판정하지 않습니다"));
    }
    // 만든 뒤 터미널을 열 수 있어야 한다(이 컴퓨터 방식 + 훅을 돌릴 node). 열 수 없는 서버에서 세션만 만들고 501로 답하지 않는다
    if terminal_open::host_mode_of(env) != Some(true) {
        return Err(unknown("첫 요청과 함께 만들기는 이 컴퓨터 방식 터미널만 옮겼습니다"));
    }
    if let Err(reason) = app.host_backend() {
        eprintln!("[b-studio 앞단] 첫 요청과 함께 만들기를 501로 답합니다(터미널을 열 준비): {reason}");
        return Err(not_implemented(&reason));
    }
    Ok(())
}

/// claude-code 기본 계정의 로그인 확인(`assertBackendReady('claude-code', project.root)`): `claude auth status`를 빈 임시 폴더에서 띄운다
/// (원본 프로젝트 폴더는 실행 파일을 고르지 않는 곳으로만, #1845). `Ok(Err(글))`은 Node가 409로 거절하는 까닭(`로컬 Claude Code를 쓸 수 없습니다: …`), 확신할 수 없으면 501
async fn claude_code_ready(app: &EngineApp, found: &FoundProject) -> Check<Result<(), String>> {
    let request = PreflightRequest {
        command: "claude".to_owned(),
        command_args: Vec::new(),
        project_root: found.project.prop("root").and_then(JsValue::as_str).map(str::to_owned).unwrap_or_default(),
        temp_root: std::env::temp_dir(),
        env: app.process_env(),
        timeout: DEFAULT_PREFLIGHT_TIMEOUT,
    };
    match assert_backend_ready("claude-code", &request).await {
        Ok(()) => Ok(Ok(())),
        Err(ReadFailure::Failed { message, .. }) => Ok(Err(message)),
        Err(ReadFailure::Unknown(reason)) => {
            eprintln!("[b-studio 앞단] 첫 요청과 함께 만들기를 501로 답합니다(로그인 확인): {reason}");
            Err(unknown("고른 AI의 CLI 로그인을 Node와 같게 확인한다고 확신할 수 없습니다(서버 로그에 까닭)"))
        }
    }
}

// ───────────────────────── 규칙으로 고르기 ─────────────────────────

/// `route: rules`(ADR-349). Node `chooseBackend`: 작업 종류(`classifyTask`) → 규칙 파일(캐시, `backend_rules`) → 맞는 규칙을 위에서부터 + 기본값(없으면 서버 기본) →
/// 후보마다 허용 목록 → 터미널로 띄울 수 있는가(`terminalBackends`) → 로그인 확인(같은 CLI·계정은 한 번). 모두 쓸 수 없으면 409(까닭을 모은 글).
/// 고른 AI가 claude-code 기본 계정이면 직접 고르기와 같은 좁은 대상으로 만든다. **로그인 확인을 이 엔진이 할 수 없는 후보(다른 CLI·계정)에 닿으면 그 자리에서 501이다**:
/// Node라면 그 확인이 실패해 다음 후보로 가거나 성공해 그 AI로 만들었을 것이라, 확인하지 않고 건너뛰거나 고르지 않는다(여는 쪽이라 끝까지 확인하지 못하면 모른다).
#[allow(clippy::too_many_arguments)]
async fn check_rules(app: &EngineApp, project_id: &str, found: Box<FoundProject>, request_text: &str, ask: bool, local: bool, allow_check_changes: bool, mode: TerminalMode) -> Check<Plan> {
    let env = app.env();
    let kind = Routed::kind_of(request_text);
    let field = |name: &str| kind.as_ref().and_then(|kind| kind.prop(name)).and_then(JsValue::as_str).map(str::to_owned);
    let (Some(complexity), Some(risk)) = (field("complexity"), field("risk")) else {
        return Err(unknown("요청의 작업 종류를 읽지 못했습니다"));
    };
    // 규칙 파일은 Node처럼 이 자리에서 읽어 캐시한다(뒤의 판정이 501로 닫아도 Node는 여기까지 와서 읽었다).
    // 쓸 수 없는 규칙 파일(읽지 못함·깨진 JSON·형식 오류·이제 허용하지 않는 백엔드)은 규칙 없이 고르지 않고 409로 거절한다(#1866): 로그인 확인·좁은 대상 검사보다 앞이다
    let rules = match backend_rules::read(app.backend_rules(), env).await {
        Ok(backend_rules::Rules::Use(rules)) => rules,
        Ok(backend_rules::Rules::Refused(message)) => return Err(bad(409, &message)),
        Err(reason) => {
            eprintln!("[b-studio 앞단] 규칙으로 고르기를 501로 답합니다(규칙 파일): {reason}");
            return Err(unknown("저장한 규칙을 Node와 같게 읽는다고 확신할 수 없습니다(서버 로그에 까닭)"));
        }
    };
    let intent = if ask { Intent::Ask } else { Intent::Build };
    let matched = match match_candidates(&rules, request_text, intent, Kind { complexity: &complexity, risk: &risk }) {
        Ok(matched) => matched,
        Err(reason) => return Err(unknown(&reason)),
    };
    // 맞는 규칙도 기본값도 없을 때의 서버 기본(`defaultBackend()` = `resolveSessionBackend(undefined)`). Node는 기본값이 없을 때만 부른다(서버 설정이 틀리면 500)
    let default = if rules.fallback.is_none() { Some(resolve_backend(env, None)?.to_owned()) } else { None };
    let allowed: Vec<String> = allowed_backends(env, session_mode(env)?)?.into_iter().map(str::to_owned).collect();
    let mut chooser = Chooser::new(&rules, matched, || default.ok_or(()), allowed).map_err(|()| unknown("서버 기본 백엔드를 정하지 못했습니다"))?;
    // 좁은 대상 가운데 고른 AI와 무관한 조건은 로그인 확인(CLI 실행) 전에 본다
    if local {
        return Err(unknown("첫 요청과 함께 만들기는 작업 복사본 방식과 기본 계정만 옮겼습니다"));
    }
    narrow_first_request(app, request_text, &first_request::terminal_paste_text(request_text, ask))?;
    let only = |backend: &str| terminal_backend_reason(env, mode, backend);
    let decision = loop {
        match chooser.next(&only) {
            Next::Check { backend, account_id } => {
                if backend != "claude-code" || account_id.is_some() {
                    return Err(unknown("규칙이 고른 후보 가운데 이 엔진이 로그인을 확인하지 못하는 AI(claude-code 기본 계정 밖)가 있습니다"));
                }
                let ready = claude_code_ready(app, &found).await?;
                chooser.answer(ready);
            }
            Next::Chosen(decision) => break decision,
            Next::Exhausted(message) => return Err(bad(409, &message)),
        }
    };
    // 로그인을 확인한 후보만 고른다: claude-code 기본 계정뿐이다
    debug_assert!(decision.target.backend == "claude-code" && decision.target.account_id.is_none());
    let model = decision.target.model.clone();
    let routed = Routed::chosen(request_text, ask, model.clone(), allow_check_changes, decision.to_js(kind));
    // 이 뒤는 직접 고르기와 같다(`newSessionModel(projectId, backend, routing.model)` → `createSession`)
    check_token_limit(env)?;
    check_preview(env)?;
    create_run::plan(app, project_id, session_mode(env)?, model.as_deref(), *found, Some(routed), create_run::Kind::Copy).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())))
    }

    #[test]
    fn 내_폴더_방식은_인증을_끈_것을_읽은_때만_허용한다() {
        assert_eq!(status_of(check_local_allowed(&env(&[("JANGSEUNG_AUTH", "none")]), true)), 0);
        assert_eq!(status_of(check_local_allowed(&env(&[]), true)), 0);
        // 복사본 방식은 인증과 상관없다
        assert_eq!(status_of(check_local_allowed(&env(&[("JANGSEUNG_AUTH", "proxy")]), false)), 0);
        // 인증을 켰거나 인증 설정을 읽지 못하면 막는다(막는 쪽)
        assert_eq!(status_of(check_local_allowed(&env(&[("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", &"S".repeat(32))]), true)), 403);
        assert_eq!(status_of(check_local_allowed(&env(&[("JANGSEUNG_AUTH", "proxy")]), true)), 403);
        assert_eq!(status_of(check_local_allowed(&env(&[("JANGSEUNG_AUTH", "token")]), true)), 403);
        assert_eq!(status_of(check_local_allowed(&env(&[("JANGSEUNG_AUTH", "bogus")]), true)), 403);
    }

    fn status_of<T>(result: Check<T>) -> u16 {
        match result {
            Ok(_) => 0,
            Err(response) => response.status().as_u16(),
        }
    }

    #[test]
    fn 서버_모드와_허용_백엔드는_node와_같은_순서다() {
        assert_eq!(session_mode(&env(&[])).unwrap(), "api");
        assert_eq!(session_mode(&env(&[("JANGSEUNG_MODE", "  codex ")])).unwrap(), "codex");
        assert_eq!(status_of(session_mode(&env(&[("JANGSEUNG_MODE", "Codex")])).map(|_| ())), 500);
        let e = env(&[("JANGSEUNG_MODE", "claude-code"), ("JANGSEUNG_BACKENDS", " codex ,, gemini,codex, claude-code")]);
        assert_eq!(allowed_backends(&e, "claude-code").unwrap(), ["claude-code", "codex", "gemini"]);
        assert_eq!(status_of(allowed_backends(&env(&[("JANGSEUNG_BACKENDS", "nope")]), "api").map(|_| ())), 500);
        // demo는 JANGSEUNG_BACKENDS를 읽지 않는다
        assert_eq!(allowed_backends(&env(&[("JANGSEUNG_BACKENDS", "nope")]), "demo").unwrap(), ["demo"]);
    }

    #[test]
    fn 백엔드_해석은_빈_글자를_없는_것으로_본다() {
        let e = env(&[("JANGSEUNG_MODE", "claude-code"), ("JANGSEUNG_BACKENDS", "codex")]);
        assert_eq!(resolve_backend(&e, None).unwrap(), "claude-code");
        assert_eq!(resolve_backend(&e, Some("")).unwrap(), "claude-code");
        assert_eq!(resolve_backend(&e, Some("codex")).unwrap(), "codex");
        assert_eq!(status_of(resolve_backend(&e, Some("gemini")).map(|_| ())), 400);
        let demo = env(&[("JANGSEUNG_MODE", "demo")]);
        assert_eq!(resolve_backend(&demo, Some("demo")).unwrap(), "demo");
        assert_eq!(resolve_backend(&demo, Some("")).unwrap(), "demo");
        assert_eq!(status_of(resolve_backend(&demo, Some("codex")).map(|_| ())), 400);
    }

    #[test]
    fn 토큰_한도와_미리보기_설정의_거절() {
        for ok in ["", "  ", "_", "100", " 1_000 ", "0001"] {
            assert_eq!(status_of(check_token_limit(&env(&[("JANGSEUNG_SESSION_TOKEN_LIMIT", ok)]))), 0, "{ok:?}");
        }
        for bad in ["0", "00", "-1", "1.5", "abc", "1e3", "０１"] {
            assert_eq!(status_of(check_token_limit(&env(&[("JANGSEUNG_SESSION_TOKEN_LIMIT", bad)]))), 500, "{bad:?}");
        }
        assert_eq!(status_of(check_preview(&env(&[]))), 0);
        assert_eq!(status_of(check_preview(&env(&[("JANGSEUNG_PREVIEW_DOMAIN", "preview.example.com")]))), 0);
        assert_eq!(status_of(check_preview(&env(&[("JANGSEUNG_PREVIEW_DOMAIN", "Preview.Example.com"), ("JANGSEUNG_PREVIEW_PORT", "0x1000")]))), 0);
        for bad in [("localhost", "4100"), ("a..b", "4100"), ("-a.b", "4100"), ("a.b-", "4100"), ("a.b", "0"), ("a.b", "65536"), ("a.b", "1.5"), ("a.b", ""), ("a.b", "abc")] {
            assert_eq!(status_of(check_preview(&env(&[("JANGSEUNG_PREVIEW_DOMAIN", bad.0), ("JANGSEUNG_PREVIEW_PORT", bad.1)]))), 500, "{bad:?}");
        }
        // 비 ASCII 도메인은 오류 글을 확신할 수 없어 501
        assert_eq!(status_of(check_preview(&env(&[("JANGSEUNG_PREVIEW_DOMAIN", "예제.com")]))), 501);
    }

    #[test]
    fn 세션_터미널_판정은_허용_목록이다() {
        let none = |extra: &[(&str, &str)]| {
            let mut pairs = vec![("JANGSEUNG_AUTH", "none")];
            pairs.extend_from_slice(extra);
            resolve_terminal(&env(&pairs))
        };
        assert!(none(&[]).allowed);
        assert!(none(&[("JANGSEUNG_TERMINAL", "host")]).allowed);
        assert!(!none(&[("JANGSEUNG_TERMINAL", "container")]).allowed);
        assert!(none(&[("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")]).allowed);
        let typo = none(&[("JANGSEUNG_TERMINAL", "kontainer"), ("JANGSEUNG_EXPERIMENTAL", "1")]);
        assert!(!typo.allowed && typo.mode.is_none());
        let proxy = |extra: &[(&str, &str)]| {
            let mut pairs = vec![("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", "P".repeat(32).leak() as &str)];
            pairs.extend_from_slice(extra);
            resolve_terminal(&env(&pairs))
        };
        assert!(!proxy(&[]).allowed && proxy(&[]).server);
        assert!(!proxy(&[("JANGSEUNG_SERVER_TERMINAL", "1")]).allowed);
        assert!(!proxy(&[("JANGSEUNG_SERVER_TERMINAL", "1"), ("JANGSEUNG_TERMINAL", "container")]).allowed);
        assert!(proxy(&[("JANGSEUNG_SERVER_TERMINAL", "1"), ("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")]).allowed);
        // 이 컴퓨터 방식은 서버 방식에서 어떤 경우에도 닫는다
        assert!(!proxy(&[("JANGSEUNG_SERVER_TERMINAL", "1"), ("JANGSEUNG_TERMINAL", "host"), ("JANGSEUNG_EXPERIMENTAL", "1")]).allowed);
    }

    #[test]
    fn 본문은_node의_request_json과_같이_읽는다() {
        assert!(matches!(read_json(b""), Read::Empty));
        assert!(matches!(read_json(b"{"), Read::Empty));
        assert!(matches!(read_json(b"null"), Read::Unknown));
        assert!(matches!(read_json(b"[]"), Read::Value(JsValue::Arr(_))));
        assert!(matches!(read_json(b"5"), Read::Value(JsValue::Num(_))));
        // UTF-8 BOM은 뗀다
        assert!(matches!(read_json(b"\xEF\xBB\xBF{\"projectId\":\"a\"}"), Read::Value(JsValue::Obj(_))));
        // 같은 키는 뒤가 이긴다
        let Read::Value(value) = read_json(br#"{"projectId":"a","projectId":"b"}"#) else { panic!() };
        assert_eq!(value.prop("projectId").and_then(JsValue::as_str), Some("b"));
    }

    #[test]
    fn 짝_없는_서로게이트로_읽을_글은_응답에_싣지_않는다() {
        assert!(echoable("abc").is_ok());
        assert!(echoable("a\u{FFFD}").is_err());
    }
}
