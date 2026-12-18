//! 세션을 바꾸는 라우트(ADR-257, #1520, ADR-266): 이름 바꾸기(`PATCH /api/sessions/:id`), 멈추기(`DELETE /api/sessions/:id`), 지우기(`POST /api/sessions/:id/delete`).
//!
//! 복구로 올린 보관 세션은 이름 바꾸기와 멈추기에 Node도 409(보관 세션) 또는 404(없는 세션)만 답한다: 성공 길(200)이 없다. 지우기만 디스크를 바꾼다.
//! **이 프로세스가 만든 살아 있는 세션**(`POST /api/sessions`, ADR-263)은 Node와 같게 한다(ADR-266): 이름 바꾸기는 스냅샷·`label` 이벤트·저장, 멈추기는 `stop_run`(수명 코어의 단계 순서),
//! 지우기는 보관 세션과 같은 확인(+ 점유 판정) 뒤 표·등록에서 빼고 폴더를 지운다. 켜기 값을 아직 쥐지 않은(만드는 중인) 세션은 아무것도 바꾸지 않고 501이다.
//! 권한(403)과 이름 바꾸기의 본문 검사(400)는 모두 같다. 순서와 글은 Node(`app/api/sessions/[id]/**/route.ts`, `lib/server/{access,sessions}.ts`)와 같다.
//!
//! 막는 검사다. 판정마다 "막는 쪽인지 여는 쪽인지"를 적는다.
//! - 권한(`authorize`, `auth::can_manage`): **여는 쪽(허용 목록)**. 사용자 이름이 만든 사람과 정확히 같거나 관리자일 때만, 또는 인증을 끈 모드에서만 연다. 설정을 읽지 못하면 닫는다(501).
//!   이름은 접지 않는다(대소문자·정규화를 가리지 않는다). 글자가 아닌 `owner`는 사용자 이름과 같을 수 없다.
//! - 지우기 판정(`delete_check`·`delete_busy`)과 지우기(`remove_session_home`): **막는 쪽**. 세션 저장소 바로 아래의 이 세션 폴더(링크·파일이 아님)만 지운다. 지우기 직전에 `remove_session_home`이 다시 확인한다.
//!   저장 파일에서 온 값이 글자가 아니거나(Node의 napi 호출이 던지는 입력) 경로가 UTF-8이 아니면 지우지 않고 501로 답한다. 이 모듈은 `remove_dir_all`을 직접 부르지 않는다.
//! - 신뢰 기록 거두기(`trust::forget_for_delete`, #1936): **막는 쪽**. 맞는 키는 Node와 같은 집합만 거두고, 넓게 맞추는 확인을 다시 통과해야 연다. 남거나 모르면 표에서 빼기 전에 501.
//! - 이름 다듬기(`clean_label`)와 길이 검사: 이름을 **더 짧게 다듬지 않는다**(Node와 같은 규칙으로만). 모르는 본문은 501(`label_body`).
//!
//! 지우기의 순서: 403 → 404 → (살아 있는 세션이 `failed`면 먼저 멈춤, 실패는 삼킴) → `delete_check`(409·500) → 점유 판정(409) → **신뢰 기록 거두기와 다시 확인(501)** → 표·등록에서 뺌 → 저장 쓰기 끝 기다림 → `remove_session_home`(500) → 200 `{"ok":true}`.
//! 표에서 빼는 것이 폴더 지우기보다 앞이라(Node와 같다) 폴더 지우기가 500이면 세션은 표에서 사라지고 폴더는 남는다.
//! 표 전체의 잠금은 파일 작업 동안 들지 않는다. 세션별 잠금(`Entry::session_lock`)은 표에서 빼기부터 폴더 지우기까지 든다: 정리의 늦은 저장(`cleanup::record_sandbox_outcome`)이 지운 폴더를 되살리지 못한다.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::header::{HeaderMap, CONTENT_LENGTH};
use axum::response::Response;
use jangseung_guard::js;
use jangseung_guard::js_json::{self, object, JsValue, LoneParseError};
use jangseung_session::lifecycle::{delete_check, remove_session_home, DeleteInput};
use hyper::body::Bytes;

use super::boot_run::{BootRunError, LiveBoot};
use super::cleanup::iso_now;
use super::serve::{error_json, json_body, locked, not_implemented, EngineApp, Shared, NOT_FOUND};
use super::stop_run::StopResult;
use super::table::{Engine, Entry};
use super::trust::{self, Trust};
use crate::auth::{self, ManagePolicy};

/// 본문 상한 10MB(`DEFAULT_MAX_BODY_BYTES`, `server/app.ts`)
pub const MAX_BODY_BYTES: usize = 10 * 1024 * 1024;

/// 이름 바꾸기(PATCH) 본문을 **파싱하는** 상한: 64KiB. `label`은 1000글자 이하여야 하고, 모두 `\uXXXX`(6바이트)로 적어도 6,000바이트,
/// 서로게이트 쌍으로 적은 이모지(12바이트)여도 12,000바이트다. 글자·키·공백 여유를 두어도 64KiB면 넉넉하다. 이보다 큰 본문은 정상 요청이 아니다.
/// 파서의 `JsObject::set`이 키마다 선형으로 훑어 서로 다른 키가 수십만 개인 본문에서 O(n²)이 되므로(보안 검토 #1521), 넘으면 파싱하지 않고 모른다(501)로 닫는다.
/// 10MB 상한의 413(`MAX_BODY_BYTES`)은 이보다 앞이다
pub const MAX_LABEL_BODY_BYTES: usize = 64 * 1024;

pub(super) const STOPPED: &str = "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다";
const LABEL_NOT_STRING: &str = "label은 문자열이어야 합니다";

/// 요청 본문 상한을 넘었을 때의 응답(`server/app.ts`)
fn too_large() -> Response {
    error_json(413, "요청 본문이 너무 큽니다")
}

/// `Number(content-length) > limit`: 선언한 길이가 상한을 넘으면 읽지 않는다. 숫자가 아닌 값은 HTTP 계층이 이미 거절했으므로 여기서는 숫자(너무 길어 넘치는 것 포함)만 본다
fn declared_too_large(headers: &HeaderMap) -> bool {
    headers.get_all(CONTENT_LENGTH).iter().any(|value| {
        let digits = value.as_bytes();
        !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) && std::str::from_utf8(digits).ok().and_then(|text| text.parse::<u128>().ok()).is_none_or(|length| length > MAX_BODY_BYTES as u128)
    })
}

/// 본문을 상한까지 읽는다. 선언한 길이는 **읽기 전에** 보고, 읽는 중에도 넘으면 멈춘다(`readBody`, `server/http.ts`). 본문을 쓰지 않는 요청도 Node는 상한까지 읽는다
pub async fn read_body(headers: &HeaderMap, mut body: axum::body::Body) -> Result<Bytes, Response> {
    use http_body_util::BodyExt;
    if declared_too_large(headers) {
        return Err(too_large());
    }
    let mut out: Vec<u8> = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|error| error_json(400, &format!("요청 본문을 읽지 못했습니다: {error}")))?;
        if let Ok(data) = frame.into_data() {
            if out.len() + data.len() > MAX_BODY_BYTES {
                return Err(too_large());
            }
            out.extend_from_slice(&data);
        }
    }
    Ok(Bytes::from(out))
}

/// 권한을 거절하거나 판정할 수 없는 까닭. 응답이 되기도 하고(`authorize`), 터미널 묶음 통로에서는 그 id의 닫힘 조각의 글이 되기도 한다
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Refusal {
    /// Node가 던지는 `StudioError`(상태 코드와 글)
    Deny(u16, String),
    /// Node와 같은 답을 확신할 수 없다(501). 열지 않는 쪽이다
    Unknown(String),
}

impl Refusal {
    pub(super) fn into_response(self) -> Response {
        match self {
            Refusal::Deny(status, message) => error_json(status, &message),
            Refusal::Unknown(message) => not_implemented(&message),
        }
    }

    /// 화면(닫힘 조각)에 보일 글
    pub(super) fn message(&self) -> &str {
        match self {
            Refusal::Deny(_, message) | Refusal::Unknown(message) => message,
        }
    }
}

/// 세션을 바꾸는 권한(`authorizeSession`): 없는 세션은 그냥 지난다(각 동작이 404로 알린다)
pub(super) fn manage_refusal(engine: &Engine, id: &str, user: &str, policy: &ManagePolicy) -> Result<(), Refusal> {
    let Some(entry) = engine.get(id) else { return Ok(()) };
    let owner = entry.view().and_then(|view| view.owner());
    if auth::can_manage(user, owner.and_then(JsValue::as_str), policy) {
        return Ok(());
    }
    let message = match owner {
        // `snapshot.owner ? ... : ...`: 빈 글자·null·없음은 "기록되지 않음"
        Some(value) if value.truthy() => match value.as_str() {
            Some(name) => format!("이 세션은 {name}님이 만들었습니다. 만든 사람이나 관리자만 바꿀 수 있습니다"),
            // 글자가 아닌 만든 사람: JS가 글자로 바꾼 값을 확신할 수 없다
            None => return Err(Refusal::Unknown("만든 사람이 글자가 아닌 세션이라 Node와 같은 답을 확신할 수 없어 답하지 않습니다".to_owned())),
        },
        _ => "만든 사람이 기록되지 않은 세션이라 관리자만 바꿀 수 있습니다".to_owned(),
    };
    Err(Refusal::Deny(403, message))
}

fn authorize(engine: &Engine, id: &str, user: &str, policy: &ManagePolicy) -> Result<(), Response> {
    manage_refusal(engine, id, user, policy).map_err(Refusal::into_response)
}

/// 이 프로세스가 만드는 중인(켜기 값을 아직 쥐지 않은) 세션을 바꾸는 요청의 501 글(아무것도 바꾸지 않았다)
const LIVE_NOT_READY: &str = "이 프로세스가 만드는 중인 세션의 이름 바꾸기·멈추기·지우기는 이 엔진이 아직 옮기지 않아 아무것도 바꾸지 않았습니다";

/// 세션 이름의 최대 길이(글자 수, `SESSION_LABEL_MAX`)
const LABEL_MAX: usize = 60;

/// `requireSession(id)`: 없으면 404, 보관 세션은 409. 이 프로세스가 만든 세션이면 켜기 값을 돌려준다(아직 쥐지 않았으면 501)
pub(super) fn require_live(engine: &Engine, id: &str) -> Result<Arc<LiveBoot>, Response> {
    match engine.get(id) {
        None => Err(error_json(404, NOT_FOUND)),
        Some(entry) if !entry.is_created_here() => Err(error_json(409, STOPPED)),
        Some(entry) => entry.live_boot().ok_or_else(|| not_implemented(LIVE_NOT_READY)),
    }
}

/// `DELETE /api/sessions/:id`(`stopSession`)
pub async fn stop(app: &Arc<EngineApp>, shared: &Shared, id: &str, user: &str, policy: &ManagePolicy) -> Response {
    {
        let engine = locked(shared);
        if let Err(response) = authorize(&engine, id, user, policy) {
            return response;
        }
        if let Err(response) = require_live(&engine, id) {
            return response;
        }
    }
    stop_response(app.stop_live(shared, id).await)
}

/// `POST /api/sessions/:id/boot`(`bootSession`, ⑤e-3b, ADR-271): 권한(403) → 세션(없으면 404, 보관 세션은 409, 만드는 중이면 501) → 켜기 → 202와 스냅샷.
/// 켜기(`ensure_booted`)는 따로 띄운 작업이라 요청이 끊겨 이 Future가 버려져도 끝까지 돌고 상태·저장을 마무리한다. 켜기 전 거름에 걸리면(`Unsupported`) 아무것도 바꾸지 않고 501이다
pub async fn boot(app: &Arc<EngineApp>, shared: &Shared, id: &str, user: &str, policy: &ManagePolicy) -> Response {
    {
        let engine = locked(shared);
        if let Err(response) = authorize(&engine, id, user, policy) {
            return response;
        }
        if let Err(response) = require_live(&engine, id) {
            return response;
        }
    }
    match app.ensure_booted(id).await {
        Ok(()) => {}
        Err(BootRunError::Unsupported(reason)) => return not_implemented(&reason),
        Err(BootRunError::Failed { status, message, .. }) => return error_json(status, &message),
    }
    // 켠 뒤 표에서 빠졌다(다른 지우기가 끝났다): 응답을 만들 스냅샷이 없다
    match locked(shared).get(id) {
        Some(entry) => json_body(202, super::json_out::stringify(entry.snapshot())),
        None => error_json(404, NOT_FOUND),
    }
}

fn stop_response(result: StopResult) -> Response {
    match result {
        StopResult::Snapshot(text) => json_body(200, text),
        StopResult::Failed { status, message } => error_json(status, &message),
        StopResult::Unknown(reason) => not_implemented(&reason),
        // 확인한 뒤 표에서 빠졌다(다른 지우기가 끝났다)
        StopResult::NotLive => error_json(404, NOT_FOUND),
    }
}

/// `cleanSessionLabel`: 제어 글자(`\u0000-\u001f`, `\u007f-\u009f`)를 빼고 JS의 `trim()`으로 앞뒤 빈칸을 뗀다
fn clean_label(label: &str) -> String {
    let kept: String = label.chars().filter(|c| !matches!(*c as u32, 0x00..=0x1f | 0x7f..=0x9f)).collect();
    js::trim(&kept).to_owned()
}

/// `PATCH /api/sessions/:id`(`patchSchema` → `setSessionLabel`): 권한 → 본문 → 세션 → 길이. **본문 검사가 세션 찾기보다 앞이다**(없는 id라도 본문이 틀리면 400).
/// 표 전체의 잠금은 권한 판정과 마지막 세션 확인에서만 짧게 든다: 본문 파싱은 잠금 밖의 `spawn_blocking`에서 한다(큰 본문이 표를 막지 않게)
pub async fn rename(shared: &Shared, id: &str, user: &str, policy: &ManagePolicy, body: Bytes) -> Response {
    {
        let engine = locked(shared);
        if let Err(response) = authorize(&engine, id, user, policy) {
            return response;
        }
    }
    let checked = if body.len() > MAX_LABEL_BODY_BYTES {
        Label::Unknown
    } else {
        tokio::task::spawn_blocking(move || label_body(&body)).await.unwrap_or(Label::Unknown)
    };
    let label = match checked {
        Label::Ok(label) => label,
        Label::Bad => return error_json(400, LABEL_NOT_STRING),
        Label::Unknown => return not_implemented("요청 본문을 Node와 같게 읽는다고 확신할 수 없어 답하지 않습니다"),
    };
    // 보관 세션은 길이 검사(`sessionLabelProblem`)보다 먼저 409다(`requireSession`이 앞이다). 본문을 읽는 사이 세션이 지워졌을 수 있어 다시 본다.
    // 바꾸기·이벤트·응답은 한 잠금 안이다(응답이 이 요청이 바꾼 스냅샷이다)
    let (boot, response) = {
        let mut engine = locked(shared);
        let boot = match require_live(&engine, id) {
            Ok(boot) => boot,
            Err(response) => return response,
        };
        let clean = clean_label(&label);
        if clean.chars().count() > LABEL_MAX {
            return error_json(400, &format!("세션 이름은 {LABEL_MAX}자까지입니다"));
        }
        let Some(entry) = engine.entry_mut(id) else { return error_json(404, NOT_FOUND) };
        if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
            if clean.is_empty() {
                snapshot.remove("label");
            } else {
                snapshot.set("label", JsValue::Str(clean.clone()));
            }
        }
        let at = iso_now();
        entry.set_updated_at(at.clone());
        // 보고 있는 화면이 바로 바뀌게 알린다(`emit`이 기록에 쌓을지는 기록이 정한다)
        let event = if clean.is_empty() { object(vec![("type", Some(JsValue::str("label")))]) } else { object(vec![("type", Some(JsValue::str("label"))), ("label", Some(JsValue::Str(clean)))]) };
        if let Err(reason) = entry.emit_event(&event, at) {
            eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {id}: {reason}");
        }
        (boot, json_body(200, super::json_out::stringify(entry.snapshot())))
    };
    // `schedulePersist`: 이 엔진은 모았다 쓰지 않고 바로 쓴다(쓰는 사이 요청이 끊겨도 쓰기는 끝까지 돈다). 못 써도 응답은 그대로다(Node의 저장은 응답과 따로 돈다)
    let (shared, id) = (shared.clone(), id.to_owned());
    let written = tokio::task::spawn_blocking(move || boot.persist_now(&shared, &id, jangseung_session::store::TempName::Random)).await;
    match written {
        Ok(Ok(())) => {}
        Ok(Err(reason)) => eprintln!("[b-studio] 바꾼 세션 이름을 저장하지 못했습니다: {reason}"),
        Err(error) => eprintln!("[b-studio] 바꾼 세션 이름의 저장 작업이 중단됐습니다: {error}"),
    }
    response
}

enum Label {
    /// 다듬기 전의 `label`
    Ok(String),
    Bad,
    /// 이 읽기와 JS의 읽기가 갈릴 수 있는 본문
    Unknown,
}

/// `z.object({ label: z.string().max(1_000) }).safeParse(await request.json().catch(() => undefined))`.
/// `request.json()`은 UTF-8 BOM을 떼고 잘못된 UTF-8은 U+FFFD로 읽는다. 객체(배열 아님)이고 `label`이 1000글자(코드 포인트) 이하의 글자여야 한다. 그 밖(깨진 JSON·빈 본문 포함)은 모두 같은 400이다
fn label_body(body: &[u8]) -> Label {
    let body = body.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(body);
    let text = String::from_utf8_lossy(body);
    let value = match js_json::parse(&text) {
        Ok(value) => value,
        Err(_) => {
            return match js_json::parse_lone_encoded(&text) {
                Err(LoneParseError::Invalid) => Label::Bad,
                // 이 읽기의 깊이 상한을 넘었거나, 이 읽기는 못 읽지만 JS는 읽는 글(NUL로 시작하는 키): 모른다
                Err(LoneParseError::TooDeep) | Ok(_) => Label::Unknown,
            };
        }
    };
    match value.prop("label") {
        // zod 4의 `max`는 UTF-16 단위가 아니라 유니코드 글자(코드 포인트) 수로 센다(실측: 이모지 1000개 통과, 1001개 거절). 짝 없는 서로게이트는 U+FFFD 하나이고 JS도 하나로 센다
        Some(JsValue::Str(label)) if label.chars().count() <= 1_000 => Label::Ok(label.clone()),
        _ => Label::Bad,
    }
}

/// 지우기 판정에 쓰는 값(표에서 꺼내 둔다: 파일 작업은 표 잠금 밖에서 한다)
struct Plan {
    home: std::path::PathBuf,
    status: String,
    workspace: Option<String>,
    work_dir: String,
    state_dir: Option<String>,
    local: bool,
    /// `snapshot.accountId`가 참(truthy)인가
    has_account: bool,
}

/// `string | null | undefined`만 받는다. 그 밖은 Node의 napi 호출이 던지는 입력이라 모른다
fn optional_text(value: Option<&JsValue>) -> Result<Option<String>, ()> {
    match value {
        None | Some(JsValue::Null) => Ok(None),
        Some(JsValue::Str(text)) => Ok(Some(text.clone())),
        Some(_) => Err(()),
    }
}

fn plan(entry: &Entry) -> Result<Plan, Response> {
    let unknown = || not_implemented("저장된 세션의 상태·경로 값이 글자가 아니어서 Node와 같은 답을 확신할 수 없어 지우지 않았습니다");
    let view = entry.view().ok_or_else(unknown)?;
    // 보관 세션은 읽어 온 폴더, 이 프로세스가 만든 세션은 만들 때 정한 세션 폴더(저장 파일이 있는 곳)
    let home = match (entry.home(), entry.live_boot()) {
        (Some(home), _) => home.to_path_buf(),
        (None, Some(boot)) => PathBuf::from(boot.state_dir()),
        (None, None) => return Err(unknown()),
    };
    let workspace = optional_text(view.workspace()).map_err(|()| unknown())?;
    let state_dir = optional_text(view.get("stateDir")).map_err(|()| unknown())?;
    let work_dir = match view.get("workDir") {
        Some(JsValue::Str(text)) => text.clone(),
        _ => return Err(unknown()),
    };
    let local = workspace.as_deref() == Some("local");
    // `String(snapshot.status)`로 바꿔 읽으면 `["stopped"]`도 "stopped"가 되어 멈춤 검사를 지난다(JS의 `!==`는 지나지 않는다). 글자일 때만 받는다
    let status = match view.status() {
        Some(JsValue::Str(text)) => text.clone(),
        _ => return Err(unknown()),
    };
    Ok(Plan { home, status, workspace, work_dir, state_dir, local, has_account: view.account_id().is_some_and(JsValue::truthy) })
}

/// `POST /api/sessions/:id/delete`(`deleteSession`)
pub async fn delete(app: &Arc<EngineApp>, shared: &Shared, id: &str, user: &str, policy: &ManagePolicy) -> Response {
    let (env, root) = (app.env().clone(), app.sessions_dir().to_path_buf());
    // 살아 있는 세션은 켜기 값을 쥐어야 한다(만드는 중이면 모른다). 켜지 못한(failed) 세션은 목록에 멈출 버튼이 없다: 남은 컨테이너를 먼저 정리하고 지운다(실패는 삼킨다, Node의 `.catch(() => {})`).
    // 멈추기가 모르는 채 돌아오면(설정을 읽지 못함) 아무것도 바뀌지 않았고 상태가 failed 그대로라 아래 판정이 409로 막는다
    let failed_live = {
        let engine = locked(shared);
        if let Err(response) = authorize(&engine, id, user, policy) {
            return response;
        }
        match engine.get(id) {
            Some(entry) if entry.is_created_here() => match entry.live_boot() {
                Some(_) => entry.view().and_then(|view| view.status()).and_then(JsValue::as_str) == Some("failed"),
                None => return not_implemented(LIVE_NOT_READY),
            },
            Some(_) => false,
            None => return error_json(404, NOT_FOUND),
        }
    };
    if failed_live {
        let _ = app.stop_live(shared, id).await;
    }
    let session_lock = {
        let engine = locked(shared);
        match engine.get(id) {
            Some(entry) => entry.session_lock(),
            None => return error_json(404, NOT_FOUND),
        }
    };
    // 이 세션에 대한 저장(정리의 늦은 저장)과 다른 지우기를 막는다. 표 전체의 잠금이 아니다
    let _session = session_lock.lock_owned().await;
    // 잠금을 기다리는 사이 다른 지우기가 끝났을 수 있다
    let (plan, boot) = {
        let engine = locked(shared);
        match engine.get(id) {
            Some(entry) => match plan(entry) {
                Ok(plan) => (plan, entry.live_boot()),
                Err(response) => return response,
            },
            None => return error_json(404, NOT_FOUND),
        }
    };
    let (Some(root_text), Some(home_text)) = (root.to_str(), plan.home.to_str()) else {
        return not_implemented("세션 폴더 경로가 UTF-8이 아니어서 지우지 않았습니다");
    };
    let (root_text, home_text) = (root_text.to_owned(), home_text.to_owned());

    // 판정과 신뢰 기록 확인은 디스크를 읽는다: 실행 스레드를 막지 않게 따로 돌리고, 표 잠금은 들지 않는다
    let checked = {
        let (env, root, id) = (env.clone(), root_text.clone(), id.to_owned());
        let (home, status, workspace, work_dir, state_dir) = (plan.home.clone(), plan.status.clone(), plan.workspace.clone(), plan.work_dir.clone(), plan.state_dir.clone());
        let (home_text, local, has_account) = (home_text.clone(), plan.local, plan.has_account);
        let boot = boot.clone();
        tokio::task::spawn_blocking(move || {
            let input = DeleteInput { status: &status, workspace: workspace.as_deref(), root: &root, home: &home_text, session_id: &id, work_dir: &work_dir, state_dir: state_dir.as_deref() };
            if let Err(fail) = delete_check(&input) {
                return Err(error_json(fail.status, &fail.message));
            }
            // 실행·보조 작업·터미널 실행·올리기가 점유 중이면 상태가 idle이어도 지우지 않는다(`claims.checkDelete()`). 이 판정과 아래 표에서 빼기 사이에 기다림이 없다
            if let Some(boot) = &boot {
                if let Err(fail) = boot.state().delete_busy() {
                    return Err(error_json(fail.status, &fail.message));
                }
            }
            // 신뢰 기록은 폴더가 있을 때 확인해야 실제 경로로 맞출 수 있다(Node도 폴더보다 먼저 한다)
            // 맞는 키가 있으면 Node와 같은 키 집합을 거두고, 넓게 맞추는 확인을 다시 통과해야 지운다(#1936)
            match trust::forget_for_delete(&env, Path::new(&root), &home, local, has_account) {
                Trust::Clear => Ok(()),
                Trust::Blocked { public, log } => {
                    // 서버의 절대 경로는 응답에 싣지 않고 로그에만 남긴다
                    eprintln!("[b-studio] 세션 {id}를 지우지 않았습니다(claude 설정 파일의 신뢰 기록을 Node와 같게 지울 수 없음): {log}");
                    Err(not_implemented(&format!("claude 설정 파일의 신뢰 기록을 Node와 같게 지울 수 없어 이 세션을 지우지 않았습니다: {public}")))
                }
            }
        })
        .await
    };
    match checked {
        Ok(Ok(())) => {}
        Ok(Err(response)) => return response,
        Err(_) => return not_implemented("세션을 지우기 전 확인 중 오류가 나서 지우지 않았습니다"),
    }

    // 표에서 뺀다(폴더 지우기보다 앞이다: Node와 같다). 세션 잠금을 들고 있어 정리의 늦은 저장이 이 사이에 폴더를 다시 만들지 못한다
    if locked(shared).remove(id).is_none() {
        return error_json(404, NOT_FOUND);
    }
    if let Some(boot) = &boot {
        // `registry.unregister(id)`. 켜는 작업이 남아 있으면(멈춘 뒤 끝나지 않은 켜기) 이 뒤의 알림이 쓰지 않게 취소 신호를 올린다: 표에 세션이 없어 거울·저장은 어차피 쓰지 않는다
        app.registry().unregister(id);
        boot.cancel();
        // 표에서 뺀 세션의 터미널과 관문을 닫는다(Node는 켜지 않은 세션에 열린 터미널을 남긴다. 이 엔진은 남기지 않는다, ADR-279)
        app.close_terminal_for_delete(id, &boot.base().id).await;
    }
    let user_dir = plan.local.then_some(plan.work_dir.clone());
    let id_owned = id.to_owned();
    // 닫는 중인 터미널의 화면 꼬리 마지막 저장이 끝난 뒤에 지운다(늦게 끝난 쓰기가 지운 폴더를 되살리거나 지우기와 겹치지 않게, ADR-368)
    super::terminal_scrollback::settle_stops().await;
    // 쓰다 만 글 지킴이의 마지막 저장도 기다린다(ADR-369, Node `settleDraftStops`). 두 지킴이는 같은 표를 쓰지만 이름으로 적어 둔다
    super::terminal_draft::settle_draft_stops().await;
    let state_dir = plan.state_dir.clone().unwrap_or_else(|| plan.work_dir.clone());
    let draft = super::terminal_draft::draft_file(Path::new(&state_dir));
    let scrollback = super::terminal_scrollback::scrollback_file(Path::new(&state_dir));
    let removed = tokio::task::spawn_blocking(move || {
        // 화면 꼬리 파일(가린 화면 글)도 먼저 지운다. 폴더를 통째로 지우는 것이 거절돼도 남지 않게. 일반 파일일 때만 지운다
        super::terminal_scrollback::remove_scrollback_file(&scrollback);
        // 쓰다 만 글 파일(입력창에 친 글)도 같다(Node는 폴더 지우기에 맡긴다). 일반 파일일 때만 지운다
        super::terminal_draft::remove_draft_file(&draft);
        // 이미 시작한 저장 쓰기가 끝나기를 기다린다(표에서 뺀 뒤라 새 쓰기는 파일을 쓰지 않는다). 안 그러면 쓰는 중이던 저장이 지운 폴더를 되살린다
        if let Some(boot) = &boot {
            boot.quiesce_persist();
        }
        remove_session_home(&root_text, &home_text, &id_owned, user_dir.as_deref())
    })
    .await;
    match removed {
        Ok(Ok(())) => json_body(200, "{\"ok\":true}".to_owned()),
        Ok(Err(fail)) => error_json(fail.status, &fail.message),
        Err(_) => error_json(500, "세션 폴더를 지우는 중 오류가 났습니다"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(text: &str) -> &'static str {
        match label_body(text.as_bytes()) {
            Label::Ok(_) => "ok",
            Label::Bad => "bad",
            Label::Unknown => "unknown",
        }
    }

    #[test]
    fn 본문은_객체의_label이_천_글자_이하의_글자일_때만_맞다() {
        assert_eq!(label(r#"{"label":"이름"}"#), "ok");
        assert_eq!(label(r#"{"label":""}"#), "ok");
        assert_eq!(label(r#"{"label":"a","extra":1}"#), "ok");
        for bad in ["", "   ", "{", "null", "[]", r#"["label"]"#, r#""label""#, "7", "{}", r#"{"label":1}"#, r#"{"label":null}"#, r#"{"label":["a"]}"#, r#"{"Label":"a"}"#] {
            assert_eq!(label(bad), "bad", "{bad}");
        }
        // 길이는 코드 포인트 수다(zod 4): 이모지도 하나
        let body = |n: usize, unit: &str| format!(r#"{{"label":"{}"}}"#, unit.repeat(n));
        assert_eq!(label(&body(1000, "a")), "ok");
        assert_eq!(label(&body(1001, "a")), "bad");
        assert_eq!(label(&body(1000, "😀")), "ok");
        assert_eq!(label(&body(1001, "😀")), "bad");
        // 결합 문자도 따로 센다
        assert_eq!(label(&body(501, "a\u{301}")), "bad");
        // 같은 키가 두 번이면 마지막 값이다
        assert_eq!(label(r#"{"label":1,"label":"a"}"#), "ok");
        assert_eq!(label(r#"{"label":"a","label":1}"#), "bad");
    }

    #[test]
    fn 본문의_bom은_떼고_잘못된_utf8은_바꿔_읽는다() {
        let mut with_bom = vec![0xEF, 0xBB, 0xBF];
        with_bom.extend_from_slice(br#"{"label":"a"}"#);
        assert!(matches!(label_body(&with_bom), Label::Ok(_)));
        let mut bad_utf8 = br#"{"label":"a"#.to_vec();
        bad_utf8.extend_from_slice(&[0xFF, b'"', b'}']);
        assert!(matches!(label_body(&bad_utf8), Label::Ok(_)));
        // 깊어서 이 읽기가 못 읽는 글은 모른다
        let deep = format!(r#"{{"label":"a","x":{}{}}}"#, "[".repeat(2100), "]".repeat(2100));
        assert!(matches!(label_body(deep.as_bytes()), Label::Unknown));
    }

    /// `cleanSessionLabel`: 제어 글자(`\u0000-\u001f`, `\u007f-\u009f`)를 빼고 JS의 `trim()`으로 앞뒤를 뗀다
    #[test]
    fn 이름은_제어_글자를_빼고_js의_trim으로_앞뒤를_뗀다() {
        assert_eq!(clean_label("  결제 화면  "), "결제 화면");
        assert_eq!(clean_label("줄\n바꿈\x1b[31m"), "줄바꿈[31m");
        assert_eq!(clean_label("\u{7f}\u{85}\u{9f}가"), "가");
        // Rust의 `trim`은 BOM을 떼지 않고 JS의 `trim`은 뗀다. 줄 구분자(U+2028·2029)·NBSP·전각 공백도 뗀다
        assert_eq!(clean_label("\u{feff}가\u{feff}"), "가");
        assert_eq!(clean_label("\u{2028}\u{a0}\u{3000}가\u{2029}"), "가");
        // 가운데의 공백은 그대로다. 제어 글자만 남은 이름은 비어(이름 지우기) 있다
        assert_eq!(clean_label("가 \u{a0} 나"), "가 \u{a0} 나");
        assert_eq!(clean_label("\u{1}\u{2}  \u{1f}"), "");
        // 이모지·결합 문자는 그대로 둔다
        assert_eq!(clean_label("😀a\u{301}"), "😀a\u{301}");
    }

    #[test]
    fn 선언한_길이가_상한을_넘으면_읽기_전에_걸린다() {
        let headers = |values: &[&str]| {
            let mut map = HeaderMap::new();
            for value in values {
                map.append(CONTENT_LENGTH, value.parse().unwrap());
            }
            map
        };
        assert!(!declared_too_large(&headers(&[])));
        assert!(!declared_too_large(&headers(&["0"])));
        assert!(!declared_too_large(&headers(&["10485760"])));
        assert!(declared_too_large(&headers(&["10485761"])));
        assert!(declared_too_large(&headers(&["99999999999999999999999999999999999999999999"])));
    }

    /// 저장된 `status`가 글자가 아니면(`["stopped"]` 같은 배열) JS의 `!==`는 멈춤 검사를 지나지 않는다. 글자로 바꿔 읽어 지나지 않게 닫는다
    #[test]
    fn 글자가_아닌_status는_지우기_판정에_넣지_않고_닫는다() {
        let entry = |status: &str| {
            let snapshot = js_json::parse(&format!(r#"{{"id":"a","status":{status},"workDir":"/s/p-a","services":[],"checkpoints":[]}}"#)).unwrap();
            Entry::archived("a".to_owned(), std::path::PathBuf::from("/s/p-a"), snapshot, js_json::parse("{}").unwrap(), None, jangseung_session::SessionRecord::new(false))
        };
        assert!(plan(&entry(r#""stopped""#)).is_ok());
        for odd in [r#"["stopped"]"#, "null", "7", "true", r#"{"a":1}"#] {
            let refused = plan(&entry(odd)).err().unwrap_or_else(|| panic!("{odd}는 닫아야 한다"));
            assert_eq!(refused.status().as_u16(), 501, "{odd}");
        }
    }
}
