//! 내 폴더(local) 방식 세션의 폴더 변경 알림(`relayChanges`, `apps/studio/lib/server/sessions.ts`, 컨테이너 쪽 `packages/sandbox/src/docker/compose-provider.ts`·`relay.ts`·`sync-relay.ts`, #1883 조각 3).
//! 사용자가 IDE로 사용자 폴더에 만들거나 지운 파일·폴더를 서비스의 개발 서버가 알아채게 한다(트러블슈팅 29). 호스트에서 바뀐 파일은 바인드 마운트로 보이지만
//! 컨테이너 커널을 거치지 않아 개발 서버의 감시기(inotify)에 알림이 가지 않는다. 그래서 컨테이너 안에서 새 폴더를 옆 이름으로 옮겼다 되돌리거나(`m:`),
//! 부모 폴더에 숨긴 임시 폴더를 만들었다 지운다(`n:`). 사용자 파일의 내용은 바꾸지 않는다.
//!
//! 순서(Node와 같다)
//! 1. 켠 뒤 파일 감시(`file_watch`)가 묶은 변경을 알린 직후(`files_changed` 다음), 그 창에서 **만들거나 지운 경로**(`renamed`)가 있으면 부른다.
//!    작업 복사본 세션은 부르지 않는다(`if (session.snapshot.workspace === 'local')`).
//! 2. 건너뛰기: 요청·되돌리기·가져오기를 처리하는 중(`session.life.claims.busy`, 게이트가 서비스를 다시 띄워 반영한다), 스냅샷 상태가 `ready`가 아님, 경로가 없음.
//!    건너뛴 경로는 모아 두지 않는다.
//! 3. 옮겼다 되돌린 폴더의 알림이 돌아오는 동안(5초, `RELAY_ECHO_MS`) 같은 경로는 다시 알리지 않는다(종류와 무관하게 건너뛴다). 경로마다 종류를 읽는다:
//!    없으면 `deleted`, 폴더면 `directory`(그 경로를 5초 기억한다), 아니면 `file`.
//! 4. 알림은 차례로 잇는다(`session.relaying` 사슬): 앞 알림이 끝난 뒤 다음 알림을 한다. 감시는 기다리지 않고 계속 훑는다.
//! 5. compose 설정(`compose … config --format json`, 덮어쓰기 파일 포함)을 처음 알릴 때 한 번 읽어 기억한다. 읽지 못했거나 JSON이 아니면 기억하지 않고(다음에 다시 읽는다) 이번 알림은 실패다.
//! 6. 판정과 실행은 Node가 쓰는 Rust 함수 그대로다(`jangseung_io::sync_relay::relay_changes`: 바인드 마운트 → 서비스별 계획 → 서비스마다 `compose … exec -T <서비스> sh -c <알림 스크립트> sh <인자…>`).
//!    **경로는 셸 문자열에 끼워 넣지 않고 위치 인자로 넘긴다**(공백·따옴표·`$`·줄바꿈·`-`로 시작하는 이름도 인자 하나다). 스크립트는 `mv --`·`mkdir --`로 옵션을 끊는다.
//!    프로젝트 루트 밖이거나 루트 자체인 경로, 어느 바인드 마운트에도 들지 않는 경로는 계획이 뺀다(알리지 않는다).
//! 7. 컨테이너가 "알렸다"고 출력한 인자의 경로만 서비스별로 모아(처음 나온 순서) `{type:'log', service, text, at}`를 낸다. `at`은 알림이 끝난 때 한 번 정한다.
//!    글: `[jangseung] 폴더에서 만들거나 지운 경로를 개발 서버에 알렸습니다: a, b`. 기록에 쌓인다(Node `emit`과 같다).
//! 8. 실패(설정을 읽지 못함·설정 모양을 모름)는 서버 로그에만 남긴다. 멈추기·지우기·종료로 취소된 뒤에는 남기지 않는다.
//!
//! Node와 다른 것
//! - **경로 종류는 링크를 따라가지 않고 읽는다**(`lstat`). Node는 `statSync`라 폴더를 가리키는 링크를 `directory`로 보고 옮기기(`m:`)를 시킨다.
//!   이 엔진은 링크를 `file`로 보고 부모 폴더 목록을 다시 읽게 한다(`n:`). 링크 너머(사용자 폴더 밖일 수 있다)를 읽지 않는다. 개발 서버는 어느 쪽이든 새 링크를 본다.
//!   깨진 링크도 Node는 `deleted`, 이 엔진은 `file`이다(둘 다 부모 폴더 알림이라 컨테이너에 하는 일은 같다).
//! - 종류를 읽지 못한 경로(없음 말고 권한 등)는 `deleted`로 본다(부모 폴더 알림). Node의 `statSync`는 그때 던져 그 묶음의 알림이 모두 빠진다.
//! - "만들거나 지운 경로"는 훑기로 본다(`file_watch`): 앞 훑기에 없던 경로·사라진 경로·종류가 바뀐 경로·같은 이름의 다른 파일(inode가 바뀜, 이름 바꾸기로 저장하는 편집기)이다.
//!   Node는 OS 알림의 `rename` 종류를 쓴다(운영체제마다 무엇을 `rename`으로 알리는지 다르다). 훑는 사이에 생겼다 지워진 경로는 보지 못한다.
//! - 알림 하나가 패닉하면 그 알림만 버리고(서버 로그) 감시와 다음 알림은 이어 간다.
//!
//! 막는 쪽/여는 쪽: 이 알림은 판정·게이트·허용을 바꾸지 않는 **알림**이다(어느 쪽도 아니다). 컨테이너 안에서 사용자 폴더의 폴더를 옮겼다 되돌리므로 "사용자 폴더를 건드리는" 쪽이다:
//! 옮기는 것은 **이번 창에서 새로 생긴 폴더**(`directory`이고 마운트 폴더 자체나 그 상위가 아닌 것)뿐이고, 그 밖은 부모 폴더에 임시 폴더를 만들었다 지운다.
//! 경로를 고르는 쪽(감시의 훑기·숨기는 경로 거름 `is_denied_path`)은 거부 목록이라 넓게 맞춘다(더 적게 알릴 뿐이다). 컨테이너에 넘길 경로는 프로젝트 루트 안·마운트 안만이다(계획이 거른다).
//!
//! 이 Future가 버려지면: 알림은 파일 감시 작업 안에서 돈다(같은 작업). 감시 작업이 끝나면(멈추기의 `stop_files`가 5초 뒤 버림) 도는 docker 자식은 버려지면서 죽는다(`kill_on_drop`).
//!   설정 기억은 읽기가 끝나 JSON을 확인한 뒤에만 쓴다(반쯤 쓴 기억이 없다). 컨테이너 안의 옮기기 도중이면 폴더가 옆 이름(`.b-studio-relay-<번호>-<이름>`)으로 남을 수 있다(Node와 같다).
//! 패닉하면: 알림 하나의 패닉은 잡아 서버 로그에 남기고 감시는 이어 간다. 설정 기억은 그대로다.
//! 종료 신호가 오면: `LiveBoot::cancel` → `Watchers::cancel_all`이 감시의 취소 신호를 올린다. 도는 docker 호출은 그 신호로 죽고(`run_command`의 취소), 그 뒤의 `log`는 내지 않는다.
//!
//! 잠금 순서: 설정 기억(`tokio::sync::Mutex`, 쥔 채 docker를 기다린다) → (놓은 뒤) 표 잠금. 표 잠금을 쥔 채 기다리지 않는다.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use jangseung_guard::compose_args::compose_command_args;
use jangseung_guard::js_json::{object, JsValue};
use jangseung_guard::relay::FileChange;
use jangseung_io::container_verify::Cancel;
use jangseung_io::process::run_command;
use jangseung_io::sync_relay::{relay_changes, RelayInput, RelayOutcome};
use jangseung_io::up_loop::ComposeRef;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::Instant;

use super::cleanup::iso_now;
use super::create_run::CatchPanic;
use super::file_watch::FileWatchCtx;
use super::serve::locked;

/// 컨테이너 안에서 파일 감시기가 알아챌 변경을 만드는 스크립트(`RELAY_SCRIPT`, `packages/sandbox/src/docker/relay.ts`). 시험이 TS 원문과 같은 글인지 견준다.
/// 인자는 위치 인자로 받는다(`for arg do`). `m:<경로>`는 새 폴더를 옆 이름으로 옮겼다 되돌리고, `n:<폴더>`는 숨긴 임시 폴더를 만들었다 지운다. 알린 인자를 한 줄씩 출력한다
pub const RELAY_SCRIPT: &str = r#"status=0
for arg do
  p=${arg#?:}
  case "$arg" in
    m:*)
      [ -d "$p" ] || continue
      t="${p%/*}/.b-studio-relay-$$-${p##*/}"
      mv -- "$p" "$t" || { status=1; continue; }
      if [ -e "$p" ]; then mv -- "$t" "$p.b-studio-relay-kept" || status=1; else mv -- "$t" "$p" || status=1; fi
      ;;
    n:*)
      [ -d "$p" ] || continue
      t="$p/.b-studio-relay-$$"
      { mkdir -- "$t" && rmdir -- "$t"; } || { status=1; continue; }
      ;;
    *) continue ;;
  esac
  printf "%s\n" "$arg"
done
exit $status"#;

/// 옮겼다 되돌린 폴더의 변경 알림이 돌아오는 동안 같은 경로를 다시 옮기지 않는다(`RELAY_ECHO_MS`)
pub const RELAY_ECHO: Duration = Duration::from_millis(5_000);

/// `log` 이벤트 글의 머리
pub const RELAY_LOG_HEAD: &str = "[jangseung] 폴더에서 만들거나 지운 경로를 개발 서버에 알렸습니다: ";

/// 알림이 쓰는 값(켜기가 끝날 때 한 번 모은다). 내 폴더 세션에만 있다
pub(super) struct RelayCtx {
    /// 샌드박스를 부를 대상(만들 때의 compose 파일·프로젝트 폴더·환경)
    pub compose: ComposeRef,
    pub override_path: String,
    /// managed 서비스 (이름, 프로젝트 루트 기준 폴더). Node의 샌드박스는 만들 때의 프로젝트를 쓰므로 켜기 값을 만들 때 한 번 정한다. 읽지 못했으면 까닭이다(알리지 않는다)
    pub managed: Result<Vec<(String, String)>, String>,
    /// 상대 경로를 풀 기준 폴더(Node `process.cwd()`)
    pub cwd: String,
    /// 시험용: 첫 알림에서 한 번 패닉한다
    pub panic: bool,
}

/// 같은 경로를 다시 옮기지 않으려고 기억하는 폴더와 그 때(`session.relayed`). 감시 작업 하나가 쥔다
#[derive(Default)]
pub(super) struct Echo {
    relayed: HashMap<String, Instant>,
}

/// `relayChanges`의 앞부분(동기): 오래된 기억을 지우고, 기억에 든 경로를 빼고, 나머지의 종류를 읽는다. 폴더는 기억에 넣는다.
/// 종류는 링크를 따라가지 않고 읽는다(`lstat`): 사용자 폴더 안의 링크가 가리키는 곳(밖일 수 있다)을 보지 않는다
pub(super) fn classify(root: &Path, renamed: &BTreeSet<String>, echo: &mut Echo, now: Instant) -> Vec<FileChange> {
    echo.relayed.retain(|_, at| now.saturating_duration_since(*at) <= RELAY_ECHO);
    let changes: Vec<FileChange> = renamed
        .iter()
        .filter(|file| !echo.relayed.contains_key(*file))
        .map(|file| {
            let kind = match std::fs::symlink_metadata(root.join(file)) {
                Ok(meta) if meta.file_type().is_dir() => "directory",
                Ok(_) => "file",
                // 없거나 읽지 못했다: 지운 것으로 보아 부모 폴더를 알린다
                Err(_) => "deleted",
            };
            FileChange { file: file.clone(), kind: kind.to_owned() }
        })
        .collect();
    for change in &changes {
        if change.kind == "directory" {
            echo.relayed.insert(change.file.clone(), now);
        }
    }
    changes
}

/// project 값의 managed 서비스 (이름, 폴더). 모양을 모르면 까닭이다
pub(super) fn managed_paths(project: &JsValue) -> Result<Vec<(String, String)>, String> {
    let Some(JsValue::Arr(items)) = project.prop("managed") else { return Err("프로젝트의 managed 목록을 읽지 못했습니다".to_owned()) };
    items
        .iter()
        .map(|item| match item {
            JsValue::Arr(parts) if parts.len() == 2 => match (parts[0].as_str(), parts[1].prop("path").and_then(JsValue::as_str)) {
                (Some(name), Some(path)) => Ok((name.to_owned(), path.to_owned())),
                _ => Err("프로젝트의 managed 서비스 이름·폴더를 읽지 못했습니다".to_owned()),
            },
            _ => Err("프로젝트의 managed 항목 모양을 모릅니다".to_owned()),
        })
        .collect()
}

/// 알림을 차례로 하는 일꾼(`session.relaying` 사슬). 감시가 보낸 묶음을 하나씩 알린다. 취소되거나 감시가 끝나면(보내는 쪽이 사라짐) 끝난다
pub(super) async fn relay_worker(ctx: Arc<FileWatchCtx>, cancel: Arc<Cancel>, mut batches: UnboundedReceiver<Vec<FileChange>>) {
    let Some(relay) = ctx.relay.as_ref() else { return };
    let mut panic_next = relay.panic;
    loop {
        let batch = tokio::select! {
            _ = cancel.cancelled() => return,
            batch = batches.recv() => batch,
        };
        let Some(changes) = batch else { return };
        let panic_now = std::mem::replace(&mut panic_next, false);
        if CatchPanic::new(relay_once(&ctx, relay, changes, &cancel, panic_now)).await.is_err() {
            eprintln!("[b-studio] 세션 {}의 폴더 변경 알림이 비정상으로 끝났습니다(패닉). 파일 감시는 이어 갑니다", ctx.id);
        }
    }
}

/// 알림 하나(`sandbox.relayChanges` + `log` 이벤트)
async fn relay_once(ctx: &FileWatchCtx, relay: &RelayCtx, changes: Vec<FileChange>, cancel: &Cancel, panic_now: bool) {
    if panic_now {
        panic!("시험이 시킨 패닉: 폴더 변경 알림");
    }
    let failed = |reason: &str| {
        if !ctx.silent(cancel) {
            eprintln!("[b-studio] 세션 {}의 폴더 변경을 서비스에 알리지 못했습니다: {reason}", ctx.id);
        }
    };
    if changes.is_empty() {
        return;
    }
    let managed = match &relay.managed {
        Ok(managed) => managed.clone(),
        Err(reason) => return failed(reason),
    };
    let config = match compose_config(ctx, relay, cancel).await {
        Ok(config) => config,
        Err(reason) => return failed(&reason),
    };
    let input = RelayInput {
        compose: relay.compose.clone(),
        override_path: relay.override_path.clone(),
        cwd: relay.cwd.clone(),
        config_json: config,
        managed,
        changes,
        script: RELAY_SCRIPT.to_owned(),
    };
    match relay_changes(&input, cancel).await {
        RelayOutcome::Done(relayed) => emit_logs(ctx, cancel, &relayed),
        RelayOutcome::Problem(reason) => failed(&reason),
    }
}

/// 세션 동안 한 번 읽어 기억하는 compose 설정(`#composeConfig`). 읽지 못했거나 JSON이 아니면 기억하지 않는다(다음 알림이 다시 읽는다)
async fn compose_config(ctx: &FileWatchCtx, relay: &RelayCtx, cancel: &Cancel) -> Result<String, String> {
    let mut held = ctx.boot.relay_config().lock().await;
    if let Some(config) = held.as_ref() {
        return Ok(config.clone());
    }
    let compose = &relay.compose;
    let project_name = compose.project_name.clone().unwrap_or_default();
    let args = compose_command_args(&project_name, &compose.project_root, &compose.compose_path, &relay.override_path, &["config".to_owned(), "--format".to_owned(), "json".to_owned()]);
    let result = run_command(&compose.docker_bin, &args, None, compose.env.as_deref(), None, cancel.cancelled()).await;
    if result.exit_code != 0 {
        return Err(format!("샌드박스 설정을 읽지 못했습니다 ({}): {}", project_name, result.stderr.trim()));
    }
    serde_json::from_str::<serde_json::Value>(&result.stdout).map_err(|error| format!("샌드박스 설정을 해석하지 못했습니다 ({project_name}): {error}"))?;
    *held = Some(result.stdout.clone());
    Ok(result.stdout)
}

/// 알린 경로를 서비스별로 모아(처음 나온 순서, `Map.groupBy`) `log` 이벤트를 낸다. 취소 신호를 표 잠금 안에서 본다
fn emit_logs(ctx: &FileWatchCtx, cancel: &Cancel, relayed: &[(String, String)]) {
    if relayed.is_empty() {
        return;
    }
    let at = iso_now();
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for (service, file) in relayed {
        match groups.iter_mut().find(|(name, _)| name == service) {
            Some((_, files)) => files.push(file),
            None => groups.push((service, vec![file])),
        }
    }
    let mut table = locked(&ctx.shared);
    if ctx.silent(cancel) {
        return;
    }
    let Some(entry) = table.entry_mut(&ctx.id) else { return };
    for (service, files) in groups {
        let text = format!("{RELAY_LOG_HEAD}{}", files.join(", "));
        let event = object(vec![("type", Some(JsValue::str("log"))), ("service", Some(JsValue::str(service))), ("text", Some(JsValue::Str(text))), ("at", Some(JsValue::Str(at.clone())))]);
        if let Err(reason) = entry.emit_event(&event, at.clone()) {
            eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", ctx.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TS의 `RELAY_SCRIPT`(`packages/sandbox/src/docker/relay.ts`)와 같은 글이다. 어느 한쪽만 고치면 컨테이너 안 알림이 어긋난다
    #[test]
    fn 알림_스크립트는_ts_원문과_같다() {
        let source = include_str!("../../../../packages/sandbox/src/docker/relay.ts");
        let prefix = source.split("export const RELAY_PREFIX = '").nth(1).and_then(|rest| rest.split('\'').next()).expect("RELAY_PREFIX");
        assert_eq!(prefix, ".b-studio-relay-");
        let start = source.find("export const RELAY_SCRIPT = [").expect("TS 원문") + "export const RELAY_SCRIPT = [".len();
        let body = &source[start..start + source[start..].find("].join('\\n');").expect("끝")];
        let lines: Vec<String> = body
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//"))
            .map(|line| {
                let line = line.trim_end_matches(',');
                let quote = line.chars().next().unwrap();
                assert!(quote == '\'' || quote == '`', "{line}");
                let inner = &line[1..line.len() - 1];
                if quote == '`' {
                    // 템플릿 글: `${RELAY_PREFIX}`를 값으로, `\$`를 `$`로
                    inner.replace("${RELAY_PREFIX}", prefix).replace("\\$", "$")
                } else {
                    // JS 홑따옴표 글: `\\`는 역슬래시 하나다
                    inner.replace("\\\\", "\\")
                }
            })
            .collect();
        assert_eq!(RELAY_SCRIPT, lines.join("\n"));
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn kinds(changes: &[FileChange]) -> Vec<(String, String)> {
        changes.iter().map(|change| (change.file.clone(), change.kind.clone())).collect()
    }

    #[test]
    fn 종류는_링크를_따라가지_않고_읽고_없으면_지운_것이다() {
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("dir")).unwrap();
        std::fs::write(root.join("file"), "x").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("link-to-dir")).unwrap();
        std::os::unix::fs::symlink(root.join("없음"), root.join("broken")).unwrap();
        let mut echo = Echo::default();
        let changes = classify(root, &set(&["broken", "dir", "file", "gone", "link-to-dir"]), &mut echo, Instant::now());
        assert_eq!(
            kinds(&changes),
            [("broken", "file"), ("dir", "directory"), ("file", "file"), ("gone", "deleted"), ("link-to-dir", "file")].map(|(a, b)| (a.to_owned(), b.to_owned()))
        );
        // 폴더만 기억한다
        assert_eq!(echo.relayed.keys().map(String::as_str).collect::<Vec<_>>(), ["dir"]);
    }

    #[test]
    fn 기억한_경로는_5초_안에는_종류와_무관하게_건너뛰고_지나면_다시_본다() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("dir")).unwrap();
        let mut echo = Echo::default();
        let start = Instant::now();
        assert_eq!(classify(root, &set(&["dir"]), &mut echo, start).len(), 1);
        std::fs::remove_dir(root.join("dir")).unwrap();
        // 지운 경로라도 기억에 들었으면 건너뛴다(Node `if (session.relayed.has(file)) return []`)
        assert!(classify(root, &set(&["dir"]), &mut echo, start + Duration::from_millis(4_999)).is_empty());
        assert!(classify(root, &set(&["dir"]), &mut echo, start + RELAY_ECHO).is_empty(), "정확히 5초는 아직 기억한다(`> RELAY_ECHO_MS`일 때만 지운다)");
        assert_eq!(kinds(&classify(root, &set(&["dir"]), &mut echo, start + RELAY_ECHO + Duration::from_millis(1))), [("dir".to_owned(), "deleted".to_owned())]);
    }

    #[test]
    fn managed_목록은_이름과_폴더이고_모양을_모르면_까닭이다() {
        let project = jangseung_guard::js_json::parse(r#"{"managed":[["app",{"path":"app"}],["api",{"path":"."}]]}"#).unwrap();
        assert_eq!(managed_paths(&project).unwrap(), [("app".to_owned(), "app".to_owned()), ("api".to_owned(), ".".to_owned())]);
        for bad in [r#"{}"#, r#"{"managed":{}}"#, r#"{"managed":[["app"]]}"#, r#"{"managed":[["app",{}]]}"#, r#"{"managed":[[5,{"path":"a"}]]}"#] {
            assert!(managed_paths(&jangseung_guard::js_json::parse(bad).unwrap()).is_err(), "{bad}");
        }
    }
}
