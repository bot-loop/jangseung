//! 실행 취소 라우트(#1843, ADR-344): `POST /api/sessions/:id/runs/:runId/cancel`.
//! Node(`app/api/sessions/[id]/runs/[runId]/cancel/route.ts`, `lib/server/sessions.ts`의 `cancelRun`과 실행 열기가 취소 신호에 붙인 닫기)를 옮겼다.
//! 판정은 새로 만들지 않았다: 받을지(실행 없음·다른 실행 id·저장 중은 409, 이미 취소 중이면 조용히)는 수명 코어의 `cancel_run`이, 닫는 할 일(되돌리기·끝 글)은 코어의 `begin_terminal_close`가 정한다.
//! 이 모듈은 권한 → 세션 → 코어 판정 → 효과를 **잇는다**. 닫기는 CLI 종료·턴 실패와 같은 `close_without_verdict`(`serial` 뒤에서 `abandon_terminal_run`)다.
//!
//! # 순서 (Node와 같다)
//! 1. 권한(`authorizeSessionTerminalDriver`): 세션을 바꿀 권한(`manage_refusal`, 없는 세션은 지난다) → 인증을 켠 서버에서 세션 터미널을 쓸 수 있으면 만든 사람만(`owner_refusal`, 관리자도 안 된다·없는 세션 404).
//!    로그인(401)·다른 출처(403)·로컬 토큰은 앞단(`auth::decide`)이 먼저 본다. 이 엔진은 앞단이 사용자를 확인한 요청만 받는다(`serve::open_for`).
//! 2. 세션(`requireSession`): 없으면 404, 보관 세션은 409, 이 프로세스가 만드는 중이면 501(`mutate::require_live`).
//! 3. 코어 판정(`cancel_run`): 거절이면 그 상태와 글, 이미 취소 중이면 202. 통과하면 단계가 `취소 중`이 된다.
//! 4. 효과(기다림 없이): 멈춘 까닭 `user` → 스냅샷 `cancelling: 'user'` → `run_cancelling` 이벤트 → 취소 신호 → CLI에 Esc → 닫기 태스크. 202 `{runId}`로 바로 답한다(결과는 `run_finished`로 알린다).
//!
//! # 막는 쪽/여는 쪽
//! - `manage_refusal`·`owner_refusal`: **여는 쪽(허용 목록)**. 이름이 저장된 값과 정확히 같을 때만 연다. 모르는 입력(글자가 아닌 만든 사람)은 501이다.
//! - 세션 확인·코어 판정: **막는 쪽**. 모르면 거절한다.
//! - 취소 자체는 **닫는 쪽**이다(실행을 "완료가 아님"으로 닫고 변경을 되돌린다). 그래서 통과로 닫히는 길을 따로 막는다: 코어의 `begin_terminal_pass`가 단계가 `취소 중`이면 통과로 닫기를 시작하지 않는다.
//!   이 라우트는 코어의 단계를 먼저 바꾸고 신호를 나중에 세운다. 그 사이에 턴 끝이 통과로 닫으려 해도 닫지 못하고 취소로 닫는다. 턴 끝 훅은 `취소 중` 실행을 열린 실행으로 보지 않는다(`is_open`).
//! - 되돌리기는 **지우는 쪽**이다. 멈추는 중이면 하지 않는다(코어의 `decide_close`).
//! - **권한을 확인한 id와 취소하는 실행은 같다**: 경로에서 읽은 id 하나(`plain_id`)로 권한·세션·닫기 호스트를 찾고, 닫기 호스트의 켜기 값이 세션 확인에서 읽은 것과 같은지(`Arc::ptr_eq`) 본다.
//!   실행 id도 경로의 글자(`plain_id`)를 코어와 열린 실행의 id에 그대로 견준다.
//!
//! # Node와 다른 점
//! 1. 닫기는 실행 열기가 붙인 듣는 쪽(`watch_cancel`)이 아니라 이 라우트가 띄운 태스크가 한다(`watch_cancel`은 빈 구현이다: 한도 멈춤의 닫기는 옮기지 않았다).
//! 2. Node는 검사(`checking`) 중이면 듣는 쪽이 닫지 않고 게이트에 맡긴다. 이 엔진의 태스크는 늘 띄우되 `serial` 뒤에서 닫는다: 턴 끝이 `serial`을 쥐고 있으면 끝나기를 기다리고, 그쪽이 이미 닫았으면 아무것도 하지 않는다.
//!    게이트가 재시도(피드백)로 끝나 실행을 열어 두는 틈(진짜 동시에 돈다)에도 열린 채 남지 않는다. 보통의 경우 결과는 Node와 같다(게이트가 취소로 닫는다).
//! 3. 닫을 호스트를 만들지 못하면(샌드박스 설정을 읽지 못함) 아무것도 바꾸기 전에 501이다. Node는 그런 실패가 없다.
//! 4. 경로의 세션 id·실행 id가 안전한 글자가 아니면 501이다(`serve::classify`). Node는 퍼센트 디코드한 글자로 409·404를 답한다.
//!
//! # 끊기면 무엇이 남나
//! - **Future가 버려지면**: 판정 앞의 기다림(복구·본문·닫기 호스트)에서 버려지면 아무것도 바뀌지 않는다. 코어 판정부터 태스크를 띄울 때까지는 기다림이 없어 중간에 버려지지 않는다.
//!   띄운 닫기 태스크는 요청과 상관없이 끝까지 돈다(Node처럼 결과는 이벤트로 알린다).
//! - **패닉하면**: 판정 뒤 태스크를 띄우기 전의 효과(스냅샷·이벤트)가 패닉하면 단계는 `취소 중`인 채 신호가 서지 않을 수 있다. 그 실행은 통과로 닫히지 않는다(턴 끝이 집지 않고, 통과로 닫기는 `취소 중`이면
//!   시작하지 않으며, 저장 단계로 넘기지 않는다). 닫히는 것은 CLI 종료·멈추기 때다. 닫기 태스크가 패닉하면 닫기의 보호자(`Detach`·`ReleaseOnDrop`)가 점유와 자리를 비우고 서버 로그에 남긴다.
//! - **종료 신호가 오면**: 닫기 태스크는 `turn_tasks`에 표를 받아 서버 종료가 상한까지 기다린다. 닫기를 시작하는 순간 멈추는 중이면 되돌리지 않고 닫는다(코어 판정, 다른 닫기와 같다).
use std::sync::Arc;

use axum::response::Response;
use jangseung_guard::js_json::{object, JsValue};
use jangseung_session::claim::CancelOutcome;
use jangseung_session::terminal::EndStatus;

use super::close_run::CloseHost;
use super::create;
use super::create_run::CatchPanic;
use super::mutate::{manage_refusal, require_live, Refusal};
use super::serve::{error_json, json_body, locked, not_implemented, EngineApp, Shared};
use super::table::Engine;
use super::terminal_route::owner_refusal;
use super::terminal_run::ActiveRun;
use super::violation_run::{close_without_verdict, EngineViolationHost};
use crate::auth::{self, ManagePolicy};

/// `authorizeSessionTerminalDriver`: 세션을 바꿀 권한 → (인증을 켠 서버에서 세션 터미널을 쓸 수 있으면) 만든 사람만
pub(super) fn driver_refusal(app: &EngineApp, engine: &Engine, id: &str, user: &str, policy: &ManagePolicy) -> Result<(), Refusal> {
    manage_refusal(engine, id, user, policy)?;
    let env = app.env();
    if auth::auth_mode_name(env) != Some("none") && create::resolve_terminal(env).allowed {
        owner_refusal(app, engine, id, user)?;
    }
    Ok(())
}

fn accepted(run_id: &str) -> Response {
    json_body(202, serde_json::json!({ "runId": run_id }).to_string())
}

/// `snapshot.cancelling = 'user'`. 점유가 풀리면 `mirror_busy`가 지운다
fn mark_cancelling_user(shared: &Shared, id: &str) {
    let mut table = locked(shared);
    if let Some(JsValue::Obj(snapshot)) = table.entry_mut(id).map(|entry| entry.snapshot_mut()) {
        snapshot.set("cancelling", JsValue::str("user"));
    }
}

/// 취소한 실행을 닫는다(Node: 취소 신호를 듣는 쪽의 `abandonTerminalRun(cancelled)`). 사유 글 없이 닫아 끝 글은 "요청을 취소하고 …"다
async fn close_cancelled(host: &EngineViolationHost, run: &Arc<ActiveRun>) {
    close_without_verdict(host, run, EndStatus::Cancelled, None).await;
}

/// `POST /api/sessions/:id/runs/:runId/cancel`
pub(super) async fn cancel(app: &Arc<EngineApp>, shared: &Shared, id: &str, run_id: &str, user: &str, policy: &ManagePolicy) -> Response {
    // 1·2) 권한과 세션
    let boot = {
        let engine = locked(shared);
        if let Err(refusal) = driver_refusal(app, &engine, id, user, policy) {
            return refusal.into_response();
        }
        match require_live(&engine, id) {
            Ok(boot) => boot,
            Err(response) => return response,
        }
    };
    // 닫을 호스트를 판정 앞에 만든다: 만들지 못하면 아무것도 바꾸지 않고 답한다
    let host = match app.terminal_violation_host(id).await {
        Ok(host) => host,
        Err(reason) => return not_implemented(&format!("이 세션의 실행을 닫을 수단을 만들지 못해 취소하지 않았습니다: {reason}")),
    };
    if !Arc::ptr_eq(host.close_host().boot(), &boot) {
        return not_implemented("세션이 그 사이 바뀌어 같은 세션의 실행을 취소한다고 확신할 수 없어 취소하지 않았습니다");
    }
    // 3) 판정은 코어가 한다: 실행 없음·다른 실행 id·저장 중은 409, 이미 취소 중이면 조용히 돌아온다. 통과하면 단계가 `취소 중`이 된다
    match boot.state().cancel_run(run_id) {
        Err(fail) => return error_json(fail.status, &fail.message),
        Ok(CancelOutcome::AlreadyCancelling) => return accepted(run_id),
        Ok(CancelOutcome::Started) => {}
    }
    // 4) 효과. 여기부터 태스크를 띄울 때까지 기다림이 없다
    let Some(run) = boot.run_slot().current().filter(|run| run.id == run_id) else { return accepted(run_id) };
    run.terminal().stop_reason = Some("user");
    mark_cancelling_user(shared, id);
    host.close_host().run_host().emit(&object(vec![("type", Some(JsValue::str("run_cancelling"))), ("runId", Some(JsValue::str(run_id)))]));
    run.cancel.cancel();
    // CLI에도 멈추라고 알린다(Esc). 터미널이 없으면 아무 일도 하지 않는다. 닫는 일은 아래 태스크가 한다
    if let Err(error) = app.terminals().interrupt(id) {
        eprintln!("[b-studio] 취소한 세션의 CLI에 멈추라고 알리지 못했습니다 {id}: {error:?}");
    }
    let ticket = app.turn_tasks().enter();
    let session = id.to_owned();
    tokio::spawn(async move {
        let _ticket = ticket;
        if CatchPanic::new(close_cancelled(&host, &run)).await.is_err() {
            eprintln!("[b-studio] 취소한 실행을 닫다 비정상으로 끝났습니다 {session}");
        }
    });
    accepted(run_id)
}
