//! 지금 변경(#924·#1938, ADR-367): `GET /api/sessions/:id/changes`(Node `app/api/sessions/[id]/changes/route.ts`·`liveChanges`). 마지막 체크포인트 이후 바뀐 파일마다 diff를 주고,
//! desk의 "지금 변경" 화면과 `jangseung status`가 읽는다. diff를 만드는 본체는 `jangseung_io::live_changes`다. 이 파일은 라우트의 순서와 **열어도 되는 세션인지**만 정한다.
//!
//! 순서(Node): 사용자 확인(앞단, `serve::open_for`) → 세션을 바꿀 권한(403, `authorizeSession`) → `requireSession`(없으면 404, 보관 세션 409) → 답.
//! 이 읽기는 로컬 토큰·이 컴퓨터 주소를 요구하지 않는다(Node의 라우트도 `requireUser`와 `authorizeSession`뿐이다).
//!
//! **막는 쪽/여는 쪽.** 내용(diff)을 내보내는 길이라 모르면 닫는다(501):
//! - 세션을 바꿀 권한(`manage_refusal`): **여는 쪽(허용 목록)**. 이름이 정확히 같거나 관리자일 때만 연다. 모르는 만든 사람은 501.
//! - 시크릿을 쥔 세션(`has_secrets`), 지금 작업 복사본·마지막 체크포인트의 studio.yaml에 시크릿 선언이 있거나 확인하지 못한 세션: **막는 쪽**. 이 엔진은 값을 쥐지 않아 가릴 수 없으므로
//!   원문을 내보내지 않는다(501, ADR-356·#1879). 가림 함수는 이 확인을 지난 뒤에만 원문을 돌려준다(`redact_rule(false, …)`). 확인한 뒤 읽는 동안 studio.yaml이 바뀌었으면(지문이 다르면) 읽은 것을 버린다.
//! - 원격 저장소가 있는 세션(`snapshot.repository`): **막는 쪽**. Node는 기준 브랜치와의 차이(`base`·`behind`·`ahead`)와 `branch`를 함께 싣는데 그것은 원격을 읽는 일이라 이 엔진이 옮기지 않았다(501).
//! - 만드는 중이거나 멈추는 중인 세션, 사용자 폴더 자리가 바뀐 내 폴더 세션: **막는 쪽**(501).
//! - 읽기 오류(git 실패·중첩 저장소·위험한 저장소 설정·체크포인트 목록): Node는 500이거나 `head`만 빼고 답한다. 이 엔진은 같은 값을 확신할 수 없어 501이다(빈 목록으로 접지 않는다).
//!   까닭은 서버 경로가 들 수 있어 서버 로그에만 쓰고 응답에 싣지 않는다.
//!
//! 끊기면: 읽기뿐이라 세션 상태를 바꾸지 않는다. 요청이 끊겨 Future가 버려지면 git 자식 프로세스는 `exec_git`이 끝낸다. 남는 것은 없다.

use jangseung_guard::js_json::JsValue;

use crate::auth::ManagePolicy;

use super::agents_pending::is_denied_path;
use super::checkpoint_hooks::redact_rule;
use super::close_revert::{secret_spec_stamp, EngineRevertEffects};
use super::mutate::{manage_refusal, require_live};
use super::serve::{json_body, locked, not_implemented, Shared};
use super::terminal_prompt::fail_text;
use super::terminal_verification::last_checkpoint_sha;
use axum::response::Response;

const REMOTE_SESSION: &str = "원격 저장소가 있는 세션의 지금 변경은 기준 브랜치와 비교해야 해서 이 엔진이 아직 옮기지 않았습니다";
const SECRETS_SESSION: &str = "시크릿 값을 쥐었거나 시크릿을 선언했거나 선언을 확인하지 못한 세션은 변경 내용에서 그 값을 가릴 수 없어 이 엔진이 내보내지 않습니다";
const NOT_READY: &str = "세션이 멈추는 중이거나 작업 폴더를 확인하지 못해 지금 변경을 읽지 않았습니다";
const READ_FAILED: &str = "지금 변경을 끝까지 읽지 못해 답하지 않습니다(까닭은 서버 로그에 있습니다)";
const CHANGED_WHILE_READING: &str = "읽는 동안 studio.yaml이 바뀌어 시크릿 가림을 확신할 수 없어 답하지 않습니다";

/// `GET /api/sessions/:id/changes`
pub async fn handle(shared: &Shared, id: &str, user: &str, policy: &ManagePolicy) -> Response {
    let (boot, remote, sha) = {
        let engine = locked(shared);
        if let Err(refusal) = manage_refusal(&engine, id, user, policy) {
            return refusal.into_response();
        }
        let boot = match require_live(&engine, id) {
            Ok(boot) => boot,
            Err(response) => return response,
        };
        let Some(entry) = engine.get(id) else { return super::serve::error_json(404, super::serve::NOT_FOUND) };
        // 저장소 값이 있는 세션(`if (repository)`의 참 거짓과 같이 센다)
        let remote = entry.snapshot().prop("repository").is_some_and(JsValue::truthy);
        (boot, remote, last_checkpoint_sha(entry.snapshot()))
    };
    if boot.is_cancelled() {
        return not_implemented(NOT_READY);
    }
    if remote {
        return not_implemented(REMOTE_SESSION);
    }
    if boot.has_secrets() {
        return not_implemented(SECRETS_SESSION);
    }
    let Some(root) = boot.project().prop("root").and_then(JsValue::as_str).map(str::to_owned) else {
        return not_implemented(NOT_READY);
    };
    // 시크릿 선언을 읽기 전에 지문을 잡고, 다 읽은 뒤 같은 지문인지 다시 본다
    let stamp = secret_spec_stamp(&root).await;
    let sha = match sha {
        Ok(sha) => sha,
        Err(reason) => {
            eprintln!("[b-studio] 세션 {id}의 지금 변경을 읽지 못했습니다: {reason}");
            return not_implemented(READ_FAILED);
        }
    };
    // 이 엔진은 시크릿 값을 쥐지 않아 값으로 찾을 수 없다: 지금 선언이 없음을 확인했을 때만 원문 그대로 가린 것으로 본다(막는 쪽)
    if EngineRevertEffects::new(boot.clone(), shared.clone(), id).check_secrets_now(sha.as_deref()).await.is_err() {
        return not_implemented(SECRETS_SESSION);
    }
    let mut repo = match boot.checked_repo() {
        Ok(repo) => repo,
        Err(reason) => {
            eprintln!("[b-studio] 세션 {id}의 지금 변경을 읽지 못했습니다: {reason}");
            return not_implemented(NOT_READY);
        }
    };
    let read = jangseung_io::live_changes::live_changes(&mut repo, &root, is_denied_path, |text| redact_rule(false, text)).await;
    if secret_spec_stamp(&root).await != stamp {
        return not_implemented(CHANGED_WHILE_READING);
    }
    if boot.is_cancelled() {
        return not_implemented(NOT_READY);
    }
    match read {
        Ok(changes) => json_body(200, jangseung_io::live_changes::to_json(&changes)),
        Err(fail) => {
            eprintln!("[b-studio] 세션 {id}의 지금 변경을 읽지 못했습니다: {}", fail_text(&fail));
            not_implemented(READ_FAILED)
        }
    }
}
