//! 내 폴더 방식(`workspace: "local"`) 세션의 직접 수정 저장과 에이전트 변경 기억(#1883, ADR-353). `apps/studio/lib/server/sessions.ts`의
//! `saveLocalEdits`·`commitLocalEdits`·`keepAgentChanges`와 멈추기의 `keptAgentChanges` 한 줄을 옮겼다. 판정(`split_local_edits`·`merge_kept`·`UNKNOWN_ENTRY`)은 Node와 같은 코어(`jangseung_session::git_realign`)다.
//! 저장소 효과는 되돌리기와 같은 효과(`close_revert::EngineRevertEffects`: 저장소 자리 `gitDir`·폴더 자리 확인)로 부른다.
//!
//! **터미널 열기는 아직 501이다**(`terminal_run::check_eligibility`): 켜기와 폴더 변경 알림은 옮겼지만(ADR-355) 작업 폴더를 세션 폴더로 보는 자리가 남았다(트러블슈팅 1051).
//! 그래서 이 함수들은 실행 열기·닫기·멈추기에 이어 두었지만 바깥 요청으로는 닿지 않는다. 시험이 진짜 세션에 직접 부른다(`tests/engine_terminal_local.rs`).
//!
//! # 부르는 자리마다 막는 쪽인가 여는 쪽인가
//! - `save_local_edits`의 직접 수정 커밋: **여는 쪽**(게이트 없이 체크포인트를 남긴다). 그래서 ① 내 폴더 방식만 ② 사용자 폴더 자리가 만들 때의 폴더일 때만(`local_folder_unchanged`)
//!   ③ 기억한 Git(`expectedHead`)이 있을 때만 ④ 그 시점의 시크릿 선언(마지막 체크포인트의 커밋 판·생성 파일 스냅샷, 사용자 폴더의 studio.yaml)이 **없음을 확인했을 때만** 연다.
//!   어느 하나라도 아니면 커밋하지 않고 `Err`를 돌려주고 부른 쪽(실행 열기)이 요청을 시작하지 않는다. 사용자 폴더는 되돌리지도 지우지도 않는다.
//! - 직접 수정과 에이전트 변경 가르기(`split_local_edits`): 직접 수정 칸은 여는 쪽이라 이름을 **넓게** 맞춰 에이전트 변경 쪽으로 보낸다(코어). 알아볼 수 없는 이름은 모든 파일과 맞는다.
//! - `keep_agent_changes`: **막는 쪽**(기억한 파일은 다음 요청이 직접 수정으로 커밋하지 않는다). 목록을 읽지 못하면 모든 파일(`..`)로 기억한다.
//! - `kept_on_stop`: 막는 쪽. 열린 실행이 있는 채 멈추면 모든 파일로 기억한다.
//!
//! # Node와 다르게 한 점
//! 1. **시크릿을 선언했거나 확인하지 못하면 직접 수정을 커밋하지 않고 요청을 시작하지 않는다.** Node는 그 시점의 선언으로 값을 찾아(#1874·#1882) 값이 든 파일이 있을 때만 던진다.
//!    이 엔진은 시크릿 값을 쥐지 않아 찾을 수 없다. 커밋하지 않은 채 실행을 열면 사람의 수정이 실행의 변경에 섞여 실패 때 되돌려지므로(보관본은 남는다) 열지 않는 쪽을 골랐다.
//! 2. **기억한 Git이 없으면 커밋하지 않는다.** Node는 `expectedHead` 없이 커밋한다(체크포인트 저장 `checkpoint_commit`과 같은 선택).
//! 3. 사용자 폴더 자리가 바뀌었으면(링크·파일·없는 경로) 커밋하지 않는다. Node는 바뀐 자리를 작업 트리로 읽는다.
//! 4. 커밋 뒤 desk 목록의 바뀐 파일 수 캐시를 새로 읽지 않는다(`pendingFilesCache.refresh`): 이 엔진의 목록 캐시는 5초 기억이 지나면 다시 센다.
//!
//! # 끊기면 무엇이 남나
//! - Future가 버려지면: 커밋 호출 앞이면 아무것도 바뀌지 않는다. 커밋 호출 뒤(`update-ref` 뒤)·기억하기 전이면 세션 저장소에 직접 수정 체크포인트가 남고 기억·스냅샷은 옛 체크포인트를 가리킨다.
//!   다음 실행 열기 앞의 Git 맞추기가 HEAD가 기억과 다른 것을 잡아 보관본을 남기고 기억한 체크포인트로 되돌린다(사람의 수정은 보관본에 있다). 사용자 폴더의 파일은 커밋이 바꾸지 않는다.
//! - 패닉하면: 같다(효과는 패닉을 잡지 않는다. 실행 열기의 보호자가 점유를 푼다).
//! - 종료 신호가 오면: 이 함수는 신호를 보지 않는다. 세션 저장소의 커밋은 끝까지 가거나 시작하지 않는다. 사용자 폴더는 읽기만 한다.

use std::sync::Arc;

use jangseung_guard::js_json::JsValue;
use jangseung_guard::workflow::format_verify_trailer;
use jangseung_session::git_realign::{merge_kept, split_local_edits, UNKNOWN_ENTRY};
use jangseung_session::json_text::parse_encoded;
use serde_json::json;

use super::boot_run::LiveBoot;
use super::checkpoint_hooks::SpecStamp;
use super::close_revert::{temp_index_id, EngineRevertEffects, RevertEffects};
use super::create_reads::GitMemory;
use super::serve::{locked, Shared};
use super::session_effects::schedule_persist;

/// 사용자 폴더 자리가 만들 때의 폴더가 아니어서 건드리지 않았다(서버 경로를 싣지 않는다)
pub const LOCAL_FOLDER_MOVED: &str = "내 폴더가 세션을 만들 때의 자리에 없습니다(링크·파일로 바뀌었거나 없습니다). 그 자리를 건드리지 않았습니다";
/// 시크릿 선언이 있거나 확인하지 못해 직접 수정을 체크포인트로 남기지 않았다(서버 경로와 이름을 싣지 않는다. 까닭은 서버 로그에)
pub const LOCAL_EDITS_SECRETS_REFUSED: &str = "studio.yaml이 시크릿을 선언했거나 그 선언을 확인하지 못해, 스튜디오 밖에서 바꾼 파일을 시크릿 검사 없이 체크포인트로 남기지 않았습니다";
/// 기억한 Git이 없어 직접 수정을 체크포인트로 남기지 않았다
pub const LOCAL_EDITS_NO_MEMORY: &str = "기억한 Git 상태가 없어 스튜디오 밖에서 바꾼 파일을 체크포인트로 남기지 않았습니다";

/// 직접 수정 체크포인트의 본문(`commitLocalEdits`)
const LOCAL_EDITS_BODY: &str = "스튜디오 밖(IDE 등)에서 바꾼 파일입니다. 검증 게이트를 거치지 않았습니다.";

/// 직접 수정을 커밋할 때 HEAD가 있어야 할 곳(`expectedHeadFor`). 이 엔진은 이 컴퓨터 방식뿐이라 늘 기억한 체크포인트다. 기억이 없거나 비었으면 커밋하지 않는다(막는 쪽)
fn expected_head(memory: Option<GitMemory>) -> Result<String, &'static str> {
    memory.map(|memory| memory.last_checkpoint).filter(|head| !head.is_empty()).ok_or(LOCAL_EDITS_NO_MEMORY)
}

/// `saveLocalEdits(session)`: 내 폴더 세션에서 스튜디오 밖(IDE 등)에서 바꾼 파일을 체크포인트로 남긴다. 남겼으면 그 체크포인트, 남길 것이 없으면 `None`이다.
/// `Err`는 요청을 시작하지 않을 까닭이다(부른 쪽이 "…체크포인트로 남기지 못해 요청을 시작하지 않았습니다: "에 붙인다). 작업 복사본 방식은 늘 `Ok(None)`이다
pub async fn save_local_edits(boot: &Arc<LiveBoot>, shared: &Shared, id: &str) -> Result<Option<JsValue>, String> {
    if !boot.is_local() {
        return Ok(None);
    }
    let effects = EngineRevertEffects::new(boot.clone(), shared.clone(), id);
    // 선언을 읽기 전에 지문을 잡고, 커밋 직전에 같은 지문인지 다시 본다(#1879). 지문을 잡지 못하면 선언을 확인하지 못한 것과 같다(막는 쪽)
    let (spec_print, spec_stamp) = effects.spec_basis().await.map_err(|reason| {
        eprintln!("[b-studio] 세션 {id}의 직접 수정을 체크포인트로 남기지 않았습니다: {reason}");
        LOCAL_EDITS_SECRETS_REFUSED.to_owned()
    })?;
    save_local_edits_with_basis(boot, shared, id, &effects, spec_print, spec_stamp).await
}

/// `save_local_edits`의 본체. `spec_print`는 시크릿 선언을 읽기 전에 잡은 studio.yaml의 지문이다
pub async fn save_local_edits_with_basis(
    boot: &Arc<LiveBoot>,
    shared: &Shared,
    id: &str,
    effects: &EngineRevertEffects,
    spec_print: String,
    spec_stamp: SpecStamp,
) -> Result<Option<JsValue>, String> {
    // 목록 읽기도 폴더 자리를 먼저 본다(`pending_files`의 확인)
    let pending = effects.pending_files().await?;
    let split = split_local_edits(&pending, &boot.kept_agent_changes());
    if pending.is_empty() || split.human.is_empty() {
        boot.set_kept_agent_changes(split.kept);
        return Ok(None);
    }
    let expected = expected_head(boot.git_memory()).map_err(str::to_owned)?;
    // 이 엔진은 시크릿 값을 쥐지 않는다: 그 시점에 선언이 없음을 확인했을 때만 커밋한다(막는 쪽)
    if let Err(reason) = effects.secrets_undeclared_now(&expected).await {
        eprintln!("[b-studio] 세션 {id}의 직접 수정을 체크포인트로 남기지 않았습니다: {reason}");
        return Err(LOCAL_EDITS_SECRETS_REFUSED.to_owned());
    }
    // 커밋 직전에 폴더 자리를 다시 본다(선언 확인이 기다린 사이)
    boot.local_folder_unchanged()?;
    let subject = format!("직접 수정: 파일 {}개", split.human.len());
    // 게이트 기록이 없다는 것을 트레일러로 남긴다(#772)
    let trailers = [format_verify_trailer("unverified")];
    // 남긴 에이전트 변경이 없으면 바뀐 파일 전부를 커밋한다. 있으면 사람의 파일만 골라 커밋하고 나머지는 변경으로 둔다. 선언이 없음을 위에서 확인했다(가릴 값이 없다)
    let value = if split.agent.is_empty() {
        effects
            .call_guarded("commit", json!({ "message": subject, "body": LOCAL_EDITS_BODY, "allowEmpty": false, "trailers": trailers, "expectedHead": expected, "hasFindSecrets": false }), spec_print, spec_stamp)
            .await?
    } else {
        effects
            .call_guarded(
                "commitPaths",
                json!({ "paths": split.human, "message": subject, "body": LOCAL_EDITS_BODY, "trailers": trailers, "expectedHead": expected, "hasFindSecrets": false, "tempIndexId": temp_index_id() }),
                spec_print,
                spec_stamp,
            )
            .await?
    };
    // 지금도 바뀌어 있는 남긴 에이전트 변경만 기억에 둔다(커밋됐거나 사람이 되돌린 파일은 뺀다)
    boot.set_kept_agent_changes(split.kept);
    if value.is_null() {
        return Ok(None);
    }
    let checkpoint = parse_encoded(&value.to_string()).map_err(|_| "직접 수정 체크포인트를 읽지 못했습니다".to_owned())?;
    let sha = checkpoint.prop("sha").and_then(JsValue::as_str).map(str::to_owned).ok_or_else(|| "직접 수정 체크포인트의 sha를 읽지 못했습니다".to_owned())?;
    // `session.snapshot.checkpoints = [checkpoint, ...]`
    {
        let mut table = locked(shared);
        let entry = table.entry_mut(id).ok_or_else(|| "세션이 표에 없습니다".to_owned())?;
        let JsValue::Obj(snapshot) = entry.snapshot_mut() else { return Err("세션 스냅샷을 읽지 못했습니다".to_owned()) };
        let mut list = vec![checkpoint.clone()];
        match snapshot.get("checkpoints") {
            Some(JsValue::Arr(old)) => list.extend(old.iter().cloned()),
            _ => return Err("세션 스냅샷의 checkpoints를 읽지 못했습니다".to_owned()),
        }
        snapshot.set("checkpoints", JsValue::Arr(list));
    }
    // `rememberGit(session, checkpoint.sha)`: 지금 HEAD·브랜치를 읽고 방금 만든 커밋을 기억한다. 읽지 못하면 기억하지 않는다(코어)
    let state = effects.head_state().await.ok();
    let done = boot.remember_git(shared, id, state.as_ref().map(|state| state.head.as_str()), state.as_ref().and_then(|state| state.branch.as_deref()), Some(&sha));
    match done.persist {
        Some(persist) => {
            if let Err(reason) = persist.await {
                eprintln!("[b-studio] 세션 {id}의 저장 작업이 끝나지 못했습니다: {reason}");
            }
        }
        None => drop(schedule_persist(boot, shared, id)),
    }
    // 기준(HEAD)이 바뀌었다: desk 목록이 기억한 바뀐 파일 수를 버리고 새로 읽은 값을 기다린다(Node `rememberGit`의 첫 줄, #1895. 상한 2초, 읽지 못해도 풀린다).
    // Node는 기억하기 앞에서 기다리지만 여기서는 맨 끝에 둔다: 이 함수는 훅 처리기의 spawn 밖(`after_close`)에서도 불려, 기다리는 사이 Future가 버려지면 뒤 단계가 빠진다
    effects.refresh_pending().await;
    Ok(Some(checkpoint))
}

/// `keepAgentChanges(session, files?)`: 실행이 되돌리지 못하고 남긴 바뀐 파일을 "검증 안 된 에이전트 변경"으로 기억한다(내 폴더 방식만, ADR-218).
/// `files`가 없으면 지금 바뀐 파일을 읽는다. 읽지 못하면(폴더 자리가 바뀐 경우 포함) 모든 파일로 기억한다(닫는 쪽). 열린 실행이 점유를 쥔 채로 부른다
pub async fn keep_agent_changes(boot: &Arc<LiveBoot>, shared: &Shared, id: &str, files: Option<Vec<String>>) {
    if !boot.is_local() {
        return;
    }
    let pending = match files {
        Some(files) => Some(files),
        None => EngineRevertEffects::new(boot.clone(), shared.clone(), id).pending_files().await.ok(),
    };
    let added = pending.unwrap_or_else(|| vec![UNKNOWN_ENTRY.to_owned()]);
    boot.set_kept_agent_changes(merge_kept(&boot.kept_agent_changes(), &added));
    drop(schedule_persist(boot, shared, id));
}

/// 멈추기 시작에서 정하는 기억(`stopSession`): 열린 실행(또는 저장 중인 실행)이 있는 채 멈추는 내 폴더 세션이면 모든 파일을 검증 안 된 에이전트 변경으로 기억한다.
/// 바꿀 것이 없으면 `None`이다. 중지 신호를 올리기 전에 정한다(실행이 늦게 쓰는 파일까지 덮는다)
pub fn kept_on_stop(local: bool, run_open: bool, existing: &[String]) -> Option<Vec<String>> {
    (local && run_open).then(|| merge_kept(existing, &[UNKNOWN_ENTRY.to_owned()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 기억한_git이_없거나_비었으면_커밋하지_않는다() {
        assert_eq!(expected_head(None), Err(LOCAL_EDITS_NO_MEMORY));
        let memory = |head: &str| GitMemory { branch: "main".to_owned(), last_checkpoint: head.to_owned(), origin_url: None };
        assert_eq!(expected_head(Some(memory(""))), Err(LOCAL_EDITS_NO_MEMORY));
        assert_eq!(expected_head(Some(memory("abc"))), Ok("abc".to_owned()));
    }
}
