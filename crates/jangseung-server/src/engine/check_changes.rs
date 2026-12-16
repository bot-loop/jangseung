//! 확인 선언 변경 허용(#1844, ADR-345): `POST /api/sessions/:id/check-changes`(Node `app/api/sessions/[id]/check-changes/route.ts`·`setTerminalCheckChanges`)와
//! 만들기의 `allowCheckChanges: true`가 쓰는 표시(`snapshot.allowCheckChangesNext`)를 세우고 지우는 자리다.
//!
//! 표시는 **게이트를 여는** 값이다: 사람의 요청이 연 만들기 실행 하나가 가져가면(`terminal_run::begin_terminal_run`) 그 실행의 턴 끝 게이트가 studio.yaml의 지금 확인 선언으로 돌고
//! 시험 파일의 삭제·건너뛰기 표시를 받아들인다(`terminal_verification`이 `allow_check_changes`를 게이트 옵션에 싣는다). 가져가는 실행·지우는 때는 `terminal_run`과 ADR-345의 표에 있다.
//!
//! 막는 검사다. 판정마다 "막는 쪽인지 여는 쪽인지"를 적는다.
//! - 터미널 통로 앞부분(`terminal_route::prelude`: 이 컴퓨터 주소 → 로컬 토큰 → 복구): **막는 쪽**. 모르면 지나가지 않는다. 사용자 확인은 앞단(`serve::open_for`)이 먼저 했다.
//!   에이전트가 같은 컴퓨터에서 스튜디오 포트로 직접 보내는 요청은 로컬 토큰이 없어 여기서(그보다 앞의 앞단에서) 걸린다(Node 주석과 같은 까닭).
//! - 세션을 바꿀 권한(`mutate::manage_refusal`)과 만든 사람 검사(`terminal_route::owner_refusal`): **여는 쪽(허용 목록)**. 이름이 정확히 같을 때만 연다. 관리자도 남의 세션에는 못 켠다(#1353).
//! - 본문(`allow_body`): 글자 그대로 `true`·`false`일 때만 읽는다. Node가 던지는 본문(`null`)·이 읽기와 JS의 읽기가 갈릴 수 있는 본문·파싱 상한을 넘는 본문은 모른다(501)이고 아무것도 바꾸지 않는다.
//! - **권한을 확인한 id와 표시를 세우는 id는 같다**: 요청 경로의 id 하나(`plain_id`를 지난 글자)를 그대로 쓴다.
use std::sync::Arc;

use axum::http::header::HeaderMap;
use axum::response::Response;
use hyper::body::Bytes;
use jangseung_guard::js_json::{self, JsValue, LoneParseError};
use jangseung_session::store::TempName;

use super::boot_run::LiveBoot;
use super::mutate::{manage_refusal, require_live};
use super::serve::{error_json, json_body, locked, not_implemented, EngineApp, Shared, NOT_FOUND};
use super::table::Engine;
use super::terminal_route::{owner_refusal, prelude};

/// 스냅샷의 표시 이름(Node `snapshot.allowCheckChangesNext`)
pub const FLAG: &str = "allowCheckChangesNext";

/// 본문을 **파싱하는** 상한: 64KiB. 정상 본문은 `{"allow":true}`다. 넘으면 파싱하지 않고 모른다(501)로 닫는다(Node는 읽는다). 10MB의 413은 이보다 앞이다
pub const MAX_CHECK_CHANGES_BODY_BYTES: usize = 64 * 1024;

const ALLOW_NOT_BOOL: &str = "allow는 true나 false여야 합니다";

#[derive(Debug, PartialEq, Eq)]
enum Allow {
    Ok(bool),
    /// Node의 400(`typeof body.allow !== 'boolean'`)
    Bad,
    /// Node와 같은 답을 확신할 수 없다(501)
    Unknown(&'static str),
}

/// `(await request.json().catch(() => ({}))) as { allow?: unknown }` 뒤 `typeof body.allow !== 'boolean'`.
/// `request.json()`은 UTF-8 BOM을 떼고 잘못된 UTF-8은 U+FFFD로 읽는다. 읽지 못하는 본문(빈 본문 포함)은 `{}`가 되어 400이다.
/// 글자·수·배열은 `allow`가 없어 400이다. `null`은 Node가 `null.allow`에서 던져 500이 되므로 모른다(501)로 닫는다
fn allow_body(body: &[u8]) -> Allow {
    if body.len() > MAX_CHECK_CHANGES_BODY_BYTES {
        return Allow::Unknown("요청 본문이 이 엔진이 읽는 크기를 넘어 답하지 않습니다");
    }
    let body = body.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(body);
    let text = String::from_utf8_lossy(body);
    let value = match js_json::parse(&text) {
        Ok(value) => value,
        Err(_) => {
            return match js_json::parse_lone_encoded(&text) {
                Err(LoneParseError::Invalid) => Allow::Bad,
                // 깊이 상한을 넘었거나, 이 읽기는 못 읽지만 JS는 읽는 글: 모른다
                Err(LoneParseError::TooDeep) | Ok(_) => Allow::Unknown("요청 본문을 Node와 같게 읽는다고 확신할 수 없어 답하지 않습니다"),
            };
        }
    };
    match value {
        JsValue::Null => Allow::Unknown("Node가 이 본문(null)에서 오류를 내므로 같은 답을 확신할 수 없어 답하지 않습니다"),
        JsValue::Obj(_) => match value.prop("allow") {
            Some(JsValue::Bool(allow)) => Allow::Ok(*allow),
            _ => Allow::Bad,
        },
        _ => Allow::Bad,
    }
}

/// 표시를 세우거나 지운다(`setTerminalCheckChanges`의 표 쪽). `requireSession`: 없으면 404, 보관 세션은 409, 만드는 중이면 501.
/// 돌려주는 값은 저장에 쓸 켜기 값과 "지금 켜져 있는가"다. 표 잠금 안에서 부른다
pub(super) fn set_flag(engine: &mut Engine, id: &str, allow: bool) -> Result<(Arc<LiveBoot>, bool), Response> {
    let boot = require_live(engine, id)?;
    let Some(entry) = engine.entry_mut(id) else { return Err(error_json(404, NOT_FOUND)) };
    let JsValue::Obj(snapshot) = entry.snapshot_mut() else { return Err(not_implemented("세션 스냅샷을 읽지 못해 아무것도 바꾸지 않았습니다")) };
    if allow {
        snapshot.set(FLAG, JsValue::Bool(true));
    } else {
        snapshot.remove(FLAG);
    }
    let armed = matches!(snapshot.get(FLAG), Some(JsValue::Bool(true)));
    Ok((boot, armed))
}

/// `schedulePersist`: 이 엔진은 모았다 쓰지 않고 바로 쓴다(요청이 끊겨도 쓰기는 끝까지 돈다). 못 써도 응답은 그대로다(Node의 저장도 응답과 따로 돈다).
/// 읽어 온 세션에는 표시가 이어지지 않으므로(`snapshot.rs`) 저장된 표시가 다음 시작에 쓰이는 일은 없다
pub(super) async fn persist(shared: &Shared, id: &str, boot: Arc<LiveBoot>) {
    let (shared, id) = (shared.clone(), id.to_owned());
    match tokio::task::spawn_blocking(move || boot.persist_now(&shared, &id, TempName::Random)).await {
        Ok(Ok(())) => {}
        Ok(Err(reason)) => eprintln!("[b-studio] 확인 선언 변경 허용을 저장하지 못했습니다: {reason}"),
        Err(error) => eprintln!("[b-studio] 확인 선언 변경 허용의 저장 작업이 중단됐습니다: {error}"),
    }
}

/// `POST /api/sessions/:id/check-changes`. 순서(Node `route.ts`): 터미널 통로 앞부분(403) → 세션을 바꿀 권한(403) → 만든 사람(인증을 켠 서버만, 없는 세션 404·403) → 본문(400) → 세션(404·409) → 200 `{"armed":bool}`
pub(super) async fn handle(app: &Arc<EngineApp>, user: &str, id: &str, headers: &HeaderMap, raw: Bytes) -> Response {
    let (shared, policy) = match prelude(app, headers).await {
        Ok(ready) => ready,
        Err(response) => return response,
    };
    {
        let engine = locked(&shared);
        if let Err(refusal) = manage_refusal(&engine, id, user, &policy).and_then(|()| owner_refusal(app, &engine, id, user)) {
            return refusal.into_response();
        }
    }
    let allow = match tokio::task::spawn_blocking(move || allow_body(&raw)).await.unwrap_or(Allow::Unknown("요청 본문을 읽다 오류가 났습니다")) {
        Allow::Ok(allow) => allow,
        Allow::Bad => return error_json(400, ALLOW_NOT_BOOL),
        Allow::Unknown(reason) => return not_implemented(reason),
    };
    // 본문을 읽는 사이 세션이 지워졌거나 바뀌었을 수 있어 세우는 잠금 안에서 다시 찾는다. 응답은 이 잠금 안에서 정한 값이다
    let (boot, armed) = match set_flag(&mut locked(&shared), id, allow) {
        Ok(done) => done,
        Err(response) => return response,
    };
    persist(&shared, id, boot).await;
    json_body(200, format!("{{\"armed\":{armed}}}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 본문은_객체의_allow가_true나_false일_때만_읽는다() {
        assert_eq!(allow_body(br#"{"allow":true}"#), Allow::Ok(true));
        assert_eq!(allow_body(br#"{"allow":false}"#), Allow::Ok(false));
        assert_eq!(allow_body(b"\xEF\xBB\xBF{\"allow\":true}"), Allow::Ok(true));
        assert_eq!(allow_body(br#"{"allow":true,"allow":false}"#), Allow::Ok(false));
        assert_eq!(allow_body(br#" {"x":1,"allow":true} "#), Allow::Ok(true));
        for bad in [&br#"{"allow":"true"}"#[..], br#"{"allow":1}"#, br#"{"allow":null}"#, br#"{"allow":[true]}"#, b"{}", b"", b"   ", b"nope", b"[true]", b"true", b"5", br#""allow""#, br#"{"Allow":true}"#, b"{\"allow\":true", b"\xff\xfe"] {
            assert_eq!(allow_body(bad), Allow::Bad, "{:?}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn node가_던지는_본문과_상한을_넘는_본문은_모른다() {
        assert!(matches!(allow_body(b"null"), Allow::Unknown(_)));
        assert!(matches!(allow_body(b" null "), Allow::Unknown(_)));
        let big = format!(r#"{{"allow":true,"pad":"{}"}}"#, "x".repeat(MAX_CHECK_CHANGES_BODY_BYTES));
        assert!(matches!(allow_body(big.as_bytes()), Allow::Unknown(_)));
        let fits = format!(r#"{{"allow":true,"pad":"{}"}}"#, "x".repeat(MAX_CHECK_CHANGES_BODY_BYTES - 64));
        assert_eq!(allow_body(fits.as_bytes()), Allow::Ok(true));
        // 깊이 상한을 넘는 글은 이 읽기가 JS와 같게 읽는다고 확신할 수 없다
        let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
        assert!(!matches!(allow_body(deep.as_bytes()), Allow::Ok(_)));
    }
}
