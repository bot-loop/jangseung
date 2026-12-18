//! 복구의 순수 부분(`sessions.ts`의 `recover`, ADR-254): 저장 폴더를 읽고 → 복구 판정 → 끝나지 않은 실행 닫기 → 보관 스냅샷 만들기.
//!
//! 부작용은 하지 않는다. 옛 `recover`가 이어서 하던 샌드박스 정리(`cleanupSandbox`)와 세션 터미널 찌꺼기 치우기(`cleanupTerminalLeftovers`)는
//! 실행하지 않고 "치울 것 목록"(`Cleanup`)으로 돌려준다. 파일도 쓰지 않는다(옛 `cleanupSandbox`는 정리가 끝난 뒤 저장 파일을 다시 썼다).
//! 그래서 이 함수가 만든 스냅샷은 Node에서 정리가 끝나기 전의 모습이다: `error`는 "정리하는 중입니다"이고, 정리가 실패하거나 끝났을 때 Node가 덮어쓰는 글은 여기에 없다.
//! 치울 것을 실행하는 쪽은 `cleanup`이다(ADR-256).
//!
//! 주인 프로세스가 살아 있는지(`isProcessAlive`)와 이 프로세스의 pid(`process.pid`)는 부르는 쪽이 준다(`RecoverEnv`). 이 함수는 pid를 보지 않는다.

use jangseung_guard::js_json::JsValue;
use jangseung_session::json_text::{parse_encoded, ReadFail};
use jangseung_session::lifecycle::recover_plan;
use jangseung_session::store::{read_sessions, StoredSession};
use std::path::{Path, PathBuf};

use super::snapshot::{archived_snapshot, SnapshotView};
use super::table::{Engine, Entry};

/// `INTERRUPTED_BY_RESTART`(`sessions.ts`). 서버가 멈춰 끝나지 못한 세션에 닫는 이벤트의 글. 바뀌면 벡터(옛 TS가 낸 답)가 알린다
pub const INTERRUPTED_BY_RESTART: &str = "스튜디오 서버가 멈춰 끝내지 못했습니다";
/// `INTERRUPTED_BY_STOP`(`sessions.ts`). 중지된 세션에 닫는 이벤트의 글
pub const INTERRUPTED_BY_STOP: &str = "샌드박스를 중지해 끝내지 못했습니다";
/// 끼어든 세션의 스냅샷 `error`(`recover`). 샌드박스 정리가 끝나기 전의 글이다
pub const CLEANING_UP: &str = "스튜디오 서버가 다시 시작돼 이전 샌드박스를 정리하는 중입니다.";

/// 부르는 쪽이 주는 값
pub struct RecoverEnv<'a> {
    /// 이 프로세스의 pid(`process.pid`)
    pub self_pid: f64,
    /// `isProcessAlive(pid)`: 신호 0으로 존재만 본다. 다른 사용자의 프로세스(EPERM)도 살아 있는 것으로 센다
    /// 둘째 값은 저장 파일의 `savedAt`(글자일 때). 다시 쓰인 pid를 가려내는 데 쓴다(#1921)
    pub owner_alive: &'a dyn Fn(f64, Option<&str>) -> bool,
}

/// 복구가 끝낸 뒤 부르는 쪽이 치워야 할 것(실행하지 않는다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleanup {
    pub session_id: String,
    /// 저장한 샌드박스 id. 그대로 믿지 않는다(`sandbox_id_ok`가 거짓이면 이 id로 컨테이너를 지우지 않는다)
    pub sandbox_id: String,
    /// 저장한 샌드박스 제공자 이름(`data.sandbox.provider`). 없거나 글자가 아니면 없다(지금 제공자와 같다고 볼 수 없다)
    pub provider: Option<String>,
    /// `${providerName}`: 저장한 제공자 값을 JS가 글자로 바꾼 것(없으면 `undefined`). 정리 실패 글에 그대로 들어간다
    pub provider_text: String,
    /// 샌드박스를 정리한다(서버가 멈춰 끝나지 못한 세션)
    pub sandbox: bool,
    /// 세션 터미널의 컨테이너와 관문 설정을 치운다(멈춘 세션은 멈출 때 이미 지웠다)
    pub terminal: bool,
    pub sandbox_id_ok: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SkipReason {
    /// 저장 파일의 상태를 읽지 못했다(JSON이 아니거나 읽는 깊이를 넘었다). Node의 `readStoredSessions`도 건너뛴다
    Unreadable(String),
    /// 저장 모양이 복구·목록이 읽는 자리와 맞지 않는다(`snapshot.id`·`sandbox.id`·`savedAt`이 글자가 아니다, `snapshot.services`·`snapshot.checkpoints`가 배열이 아니다).
    /// Node의 `storedShapeError`와 같은 확인이다(#1510). 그 세션만 건너뛰고 파일은 그대로 둔다
    Malformed(String),
    /// 같은 id가 이미 표에 있다(`store.sessions.has(id) || archived.has(id)`)
    Duplicate,
    /// 같은 세션 폴더를 쓰는 다른 스튜디오 프로세스가 실행 중이다
    OwnerAlive(f64),
    /// 저장한 기록을 올리지 못했거나 끝나지 못한 요청을 닫지 못했다(예: null 이벤트). 파일은 그대로 둔다
    History(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Skipped {
    pub home: PathBuf,
    pub session_id: Option<String>,
    pub reason: SkipReason,
}

#[derive(Debug, Default)]
pub struct Recovery {
    /// 보관 세션으로 올린 수
    pub archived: usize,
    pub cleanups: Vec<Cleanup>,
    pub skipped: Vec<Skipped>,
}

fn field<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    value.prop(key)
}

impl Engine {
    /// 저장 폴더를 읽어 표를 채운다(`recoverSessions`의 순수 부분). 읽기는 `jangseung_session::store::read_sessions`가 한다
    pub fn recover_dir(&mut self, root: &Path, env: &RecoverEnv<'_>) -> Recovery {
        self.recover_stored(read_sessions(root), env)
    }

    /// 읽은 세션들을 하나씩 복구한다(이름 순서)
    pub fn recover_stored(&mut self, stored: Vec<StoredSession>, env: &RecoverEnv<'_>) -> Recovery {
        let mut report = Recovery::default();
        for found in stored {
            self.recover_one(found, env, &mut report);
        }
        report
    }

    fn recover_one(&mut self, found: StoredSession, env: &RecoverEnv<'_>, report: &mut Recovery) {
        let StoredSession { home, rest, mut record, history_error } = found;
        let skip = |report: &mut Recovery, session_id: Option<String>, reason: SkipReason| report.skipped.push(Skipped { home: home.clone(), session_id, reason });

        let data = match parse_encoded(&rest) {
            Ok(data) => data,
            Err(ReadFail::Invalid) => return skip(report, None, SkipReason::Unreadable("저장 파일이 JSON이 아닙니다".to_owned())),
            Err(ReadFail::TooDeep) => return skip(report, None, SkipReason::Unreadable("저장 파일이 너무 깊어(2,000단계 초과) 읽지 못했습니다".to_owned())),
        };
        // 형식 검사(`readSessions`)가 `snapshot.id`·`snapshot.workDir`·`sandbox.id`·`owner.pid`가 있음을 이미 봤다
        let Some(snapshot) = field(&data, "snapshot") else { return skip(report, None, SkipReason::Unreadable("snapshot이 없습니다".to_owned())) };
        let Some(view) = SnapshotView::new(snapshot) else { return skip(report, None, SkipReason::Unreadable("snapshot이 객체가 아닙니다".to_owned())) };
        // 저장 모양 확인(Node의 `storedShapeError`와 같은 항목, 같은 순서). 틀리면 그 세션만 건너뛴다: 기본값으로 채워 "있다"로 올리지 않고,
        // 틀린 파일의 id로 치울 것을 만들지도 않는다
        if let Some(reason) = shape_error(&data, &view) {
            return skip(report, view.id().map(str::to_owned), SkipReason::Malformed(reason));
        }
        // 모양 확인이 `snapshot.id`가 글자임을 봤다
        let Some(id) = view.id().map(str::to_owned) else { return skip(report, None, SkipReason::Malformed("snapshot.id가 글자가 아닙니다".to_owned())) };
        if self.contains(&id) {
            return skip(report, Some(id), SkipReason::Duplicate);
        }

        let owner_pid = field(&data, "owner").and_then(|owner| field(owner, "pid")).map(JsValue::to_number).unwrap_or(f64::NAN);
        let sandbox = field(&data, "sandbox");
        // 모양 확인이 `sandbox.id`가 글자임을 봤다
        let Some(sandbox_id) = sandbox.and_then(|sandbox| field(sandbox, "id")).and_then(JsValue::as_str) else {
            return skip(report, Some(id), SkipReason::Malformed("sandbox.id가 글자가 아닙니다".to_owned()));
        };
        let saved_at = field(&data, "savedAt").and_then(JsValue::as_str);
        let plan = recover_plan(&view.status_text(), owner_pid, env.self_pid, (env.owner_alive)(owner_pid, saved_at), sandbox_id);
        if plan.skip {
            return skip(report, Some(id), SkipReason::OwnerAlive(owner_pid));
        }

        // idle은 샌드박스를 한 번도 켜지 않은 세션이라 정리할 컨테이너가 없다. 끼어든 요청도 없다
        let interrupted = plan.interrupted;
        let closed = match history_error {
            Some(reason) => Err(reason),
            None => record.close_unfinished(if interrupted { INTERRUPTED_BY_RESTART } else { INTERRUPTED_BY_STOP }).map(|_| ()),
        };
        if let Err(reason) = closed {
            return skip(report, Some(id), SkipReason::History(reason));
        }

        let archived = match archived_snapshot(snapshot, interrupted.then_some(CLEANING_UP)) {
            Ok(archived) => archived,
            // 모양 확인을 지나면 일어나지 않는다. 일어나면 그 세션만 건너뛴다(Node는 `recoverSessions`가 세션마다 잡아 건너뛴다)
            Err(error) => return skip(report, Some(id), SkipReason::Malformed(error.0)),
        };
        let provider_value = sandbox.and_then(|sandbox| field(sandbox, "provider"));
        let provider = provider_value.and_then(JsValue::as_str).map(str::to_owned);
        let provider_text = provider_value.map_or_else(|| "undefined".to_owned(), JsValue::to_js_string);
        let updated_at = field(&data, "savedAt").cloned();
        if interrupted || plan.cleanup_terminal {
            report.cleanups.push(Cleanup { session_id: id.clone(), sandbox_id: sandbox_id.to_owned(), provider, provider_text, sandbox: interrupted, terminal: plan.cleanup_terminal, sandbox_id_ok: plan.sandbox_id_ok });
        }
        self.insert_archived(Entry::archived(id, home, archived, data, updated_at, record));
        report.archived += 1;
    }
}

/// 저장 모양이 맞는지 본다(Node `storedShapeError`, session-store.ts). 틀리면 까닭이다. 항목과 순서가 Node와 같다.
/// 닫는 쪽이다: 모르는 모양은 맞지 않는 것으로 본다
fn shape_error(data: &JsValue, snapshot: &SnapshotView<'_>) -> Option<String> {
    let is_text = |value: Option<&JsValue>| matches!(value, Some(JsValue::Str(_)));
    let is_array = |value: Option<&JsValue>| matches!(value, Some(JsValue::Arr(_)));
    if !is_text(snapshot.get("id")) {
        return Some("snapshot.id가 글자가 아닙니다".to_owned());
    }
    if !is_array(snapshot.services()) {
        return Some("snapshot.services가 배열이 아닙니다".to_owned());
    }
    if !is_array(snapshot.checkpoints()) {
        return Some("snapshot.checkpoints가 배열이 아닙니다".to_owned());
    }
    if !is_text(field(data, "sandbox").and_then(|sandbox| field(sandbox, "id"))) {
        return Some("sandbox.id가 글자가 아닙니다".to_owned());
    }
    if !is_text(field(data, "savedAt")) {
        return Some("savedAt이 글자가 아닙니다".to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(dir: &std::path::Path, name: &str, pid: i64, status: &str) {
        let file = jangseung_session::store::session_file(&dir.join(name));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let id = name.rsplit('-').next().unwrap();
        let text = format!(
            r#"{{"version":1,"savedAt":"2026-01-01","owner":{{"pid":{pid}}},"snapshot":{{"id":"{id}","workDir":"/w","status":"{status}","services":[],"checkpoints":[]}},"history":[{{"type":"run_started","runId":"r","request":"x"}}],"sandbox":{{"id":"studio-orders-abcdef","provider":"local-docker"}}}}"#
        );
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn 주인이_살아_있으면_건드리지_않고_치울_것에도_올리지_않는다() {
        let dir = tempfile::tempdir().unwrap();
        stored(dir.path(), "orders-aaaa0001", 100, "ready");
        stored(dir.path(), "orders-aaaa0002", 200, "ready");
        stored(dir.path(), "orders-aaaa0003", 100, "stopped");
        let alive = |pid: f64, _: Option<&str>| pid == 100.0;
        let mut engine = Engine::new();
        let report = engine.recover_dir(dir.path(), &RecoverEnv { self_pid: 7.0, owner_alive: &alive });
        let ids: Vec<&str> = engine.entries().map(Entry::id).collect();
        assert_eq!(ids, ["aaaa0002"]);
        assert_eq!(report.skipped.len(), 2);
        assert!(report.skipped.iter().all(|skipped| skipped.reason == SkipReason::OwnerAlive(100.0)));
        assert_eq!(report.cleanups.len(), 1);
        assert!(report.cleanups[0].sandbox && report.cleanups[0].terminal && report.cleanups[0].sandbox_id_ok);
        assert_eq!(report.cleanups[0].provider.as_deref(), Some("local-docker"));
    }

    #[test]
    fn 이_프로세스가_주인이면_살아_있어도_복구한다() {
        let dir = tempfile::tempdir().unwrap();
        stored(dir.path(), "orders-aaaa0001", 7, "ready");
        let alive = |_: f64, _: Option<&str>| true;
        let mut engine = Engine::new();
        let report = engine.recover_dir(dir.path(), &RecoverEnv { self_pid: 7.0, owner_alive: &alive });
        assert_eq!(report.archived, 1);
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn 멈춘_세션은_터미널을_치우지_않고_idle은_샌드박스만_건너뛴다() {
        let dir = tempfile::tempdir().unwrap();
        stored(dir.path(), "orders-aaaa0001", 100, "stopped");
        stored(dir.path(), "orders-aaaa0002", 100, "idle");
        let alive = |_: f64, _: Option<&str>| false;
        let mut engine = Engine::new();
        let report = engine.recover_dir(dir.path(), &RecoverEnv { self_pid: 7.0, owner_alive: &alive });
        assert_eq!(report.archived, 2);
        assert_eq!(report.cleanups.len(), 1);
        assert_eq!(report.cleanups[0].session_id, "aaaa0002");
        assert!(!report.cleanups[0].sandbox && report.cleanups[0].terminal);
    }

    #[test]
    fn 모양이_틀린_세션만_건너뛰고_뒤_세션은_복구한다_파일은_그대로다() {
        let dir = tempfile::tempdir().unwrap();
        stored(dir.path(), "orders-aaaa0001", 100, "stopped");
        let edits: [(&str, fn(String) -> String); 8] = [
            ("orders-bbbb0001", |t| t.replace(r#""services":[],"#, "")),
            ("orders-bbbb0002", |t| t.replace(r#""services":[]"#, r#""services":"web""#)),
            ("orders-bbbb0003", |t| t.replace(r#""checkpoints":[]"#, r#""checkpoints":null"#)),
            ("orders-bbbb0004", |t| t.replace(r#""checkpoints":[]"#, r#""checkpoints":"ab""#)),
            ("orders-bbbb0005", |t| t.replace(r#""id":"studio-orders-abcdef""#, r#""id":5"#)),
            ("orders-bbbb0006", |t| t.replace(r#""savedAt":"2026-01-01""#, r#""savedAt":7"#)),
            ("orders-bbbb0007", |t| t.replace(r#""savedAt":"2026-01-01","#, "")),
            ("orders-bbbb0008", |t| t.replace(r#""id":"bbbb0008""#, r#""id":12"#)),
        ];
        let mut before = Vec::new();
        for (name, edit) in edits {
            stored(dir.path(), name, 100, "stopped");
            let file = jangseung_session::store::session_file(&dir.path().join(name));
            let text = std::fs::read_to_string(&file).unwrap();
            let edited = edit(text.clone());
            assert_ne!(edited, text, "{name}: 고친 곳이 없습니다");
            std::fs::write(&file, &edited).unwrap();
            before.push(edited.into_bytes());
        }
        stored(dir.path(), "orders-cccc0001", 100, "ready");
        let alive = |_: f64, _: Option<&str>| false;
        let mut engine = Engine::new();
        let report = engine.recover_dir(dir.path(), &RecoverEnv { self_pid: 7.0, owner_alive: &alive });
        let ids: Vec<&str> = engine.entries().map(Entry::id).collect();
        assert_eq!(ids, ["aaaa0001", "cccc0001"]);
        assert_eq!(report.archived, 2);
        assert_eq!(report.skipped.iter().filter(|skipped| matches!(skipped.reason, SkipReason::Malformed(_))).count(), 8);
        // 틀린 파일의 id로는 아무것도 치우지 않는다
        assert_eq!(report.cleanups.len(), 1);
        assert_eq!(report.cleanups[0].session_id, "cccc0001");
        for ((name, _), bytes) in edits.iter().zip(before) {
            assert_eq!(std::fs::read(jangseung_session::store::session_file(&dir.path().join(name))).unwrap(), bytes);
        }
    }

    #[test]
    fn 복구는_디스크를_바꾸지_않는다() {
        let dir = tempfile::tempdir().unwrap();
        stored(dir.path(), "orders-aaaa0001", 100, "ready");
        let file = jangseung_session::store::session_file(&dir.path().join("orders-aaaa0001"));
        let before = std::fs::read(&file).unwrap();
        let alive = |_: f64, _: Option<&str>| false;
        Engine::new().recover_dir(dir.path(), &RecoverEnv { self_pid: 7.0, owner_alive: &alive });
        assert_eq!(std::fs::read(&file).unwrap(), before);
        let names: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1);
    }
}
