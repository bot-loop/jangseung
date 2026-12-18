//! 벡터 차등 시험(ADR-254, #1508): 진짜 TS(`listSessions`·`getSnapshot`·`sessionHistory`)가 같은 세션 폴더에서 낸 답(`vectors/engine-read-vectors.json`,
//! 생성기 `vectors/gen-engine-read-vectors.ts`)과 Rust `engine`의 답을 견준다.
//!
//! 비교 규칙: 객체의 키를 정렬한 글자의 바이트가 같다(기준 사진의 디스크 비교 `sortedKeys`와 같다. 키 순서에는 뜻이 없다). 배열 순서와 값은 그대로다.
//! Node가 던진 목록은 Rust도 오류여야 한다(모양이 틀린 세션은 복구가 건너뛰므로 Node 목록이 던지는 사례는 없다, #1510). Node는 답하지만 Rust가 같은 답을 확신할 수 없는 사례(`rustMayRefuse`)만 오류로 거절해도 된다.
use jangseung_guard::js_json::JsValue;
use jangseung_session::json_text::parse_encoded;
use jangseung_server::engine::json_out::{canonical, canonical_text};
use jangseung_server::engine::recover::CLEANING_UP;
use jangseung_server::engine::{Engine, ListQuery, RecoverEnv, ReplayError, SkipReason};
use serde_json::Value;
use std::collections::BTreeSet;

const VECTORS: &str = include_str!("vectors/engine-read-vectors.json");

fn write_files(root: &std::path::Path, files: &serde_json::Map<String, Value>) {
    for (relative, text) in files {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text.as_str().unwrap()).unwrap();
    }
}

/// 기대하는 답(`{ok: 글자}`나 `{error: 글자}`)과 Rust의 답을 견준다. 다르면 이유를 돌려준다
fn check_list(expected: &Value, got: &Result<Vec<JsValue>, jangseung_server::engine::ReadError>, may_refuse: bool) -> Option<String> {
    match (expected.get("ok").and_then(Value::as_str), got) {
        (Some(want), Ok(list)) => {
            let have = canonical(&JsValue::Arr(list.clone()));
            (want != have).then(|| format!("목록이 다릅니다\n  Node: {want}\n  Rust: {have}"))
        }
        (Some(_), Err(error)) => (!may_refuse).then(|| format!("Node는 답했는데 Rust가 거절했습니다: {error:?}")),
        (None, Err(_)) => None,
        (None, Ok(_)) => Some(format!("Node는 던졌는데({}) Rust가 답했습니다", expected["error"])),
    }
}

#[test]
fn 진짜_ts와_같은_목록_스냅샷_되감기를_낸다() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = file["cases"].as_array().unwrap();
    let self_pid = file["selfPid"].as_f64().unwrap();
    let (mut lists, mut refused, mut queries, mut snapshots, mut replays, mut events, mut archived, mut malformed) = (0, 0, 0, 0, 0, 0, 0, 0);
    let mut failures: Vec<String> = Vec::new();

    for case in cases {
        let name = case["name"].as_str().unwrap();
        let may_refuse = case.get("rustMayRefuse").is_some();
        let dir = tempfile::tempdir().unwrap();
        write_files(dir.path(), case["files"].as_object().unwrap());
        let alive: Vec<f64> = case["alivePids"].as_array().unwrap().iter().map(|pid| pid.as_f64().unwrap()).collect();
        let owner_alive = move |pid: f64, _: Option<&str>| alive.contains(&pid);
        let mut engine = Engine::new();
        let report = engine.recover_dir(dir.path(), &RecoverEnv { self_pid: case["selfPid"].as_f64().unwrap_or(self_pid), owner_alive: &owner_alive });
        let fail = |what: String| format!("[{name}] {what}");

        // 복구: 표에 오른 세션과 순서, 도중에 멈췄는지
        let want_ids: Vec<&str> = case["archivedIds"].as_array().unwrap().iter().map(|id| id.as_str().unwrap()).collect();
        let have_ids: Vec<&str> = engine.entries().map(|entry| entry.id()).collect();
        if want_ids != have_ids {
            failures.push(fail(format!("표의 세션이 다릅니다\n  Node: {want_ids:?}\n  Rust: {have_ids:?}")));
        }
        // 저장 모양이 틀려 건너뛴 세션 폴더(Node 로그의 "저장 모양이 맞지 않아"). 같은 폴더를 같은 까닭(모양)으로 건너뛴다
        let want_malformed: Vec<&str> = case["malformed"].as_array().unwrap().iter().map(|home| home.as_str().unwrap()).collect();
        let have_malformed: Vec<String> = report
            .skipped
            .iter()
            .filter(|skipped| matches!(skipped.reason, SkipReason::Malformed(_)))
            .map(|skipped| skipped.home.strip_prefix(dir.path()).unwrap().to_string_lossy().into_owned())
            .collect();
        if want_malformed != have_malformed {
            failures.push(fail(format!("모양이 틀려 건너뛴 세션이 다릅니다\n  Node: {want_malformed:?}\n  Rust: {have_malformed:?}")));
        }
        archived += have_ids.len();
        malformed += have_malformed.len();

        // 치울 것: Node의 스냅샷 `error`가 "정리하는 중"인 세션이 샌드박스를 치울 세션이다(Node는 그 세션에서 샌드박스 정리를 시작했다)
        let want_cleaning: BTreeSet<String> = case["snapshots"]
            .as_object()
            .unwrap()
            .iter()
            // 스냅샷 글자에는 짝 없는 서로게이트 이스케이프가 있을 수 있어 serde_json이 아니라 엔진과 같은 읽기로 본다
            .filter_map(|(id, text)| text.as_str().and_then(|text| parse_encoded(text).ok()).map(|snapshot| (id, snapshot)))
            .filter(|(_, snapshot)| snapshot.prop("error").and_then(JsValue::as_str) == Some(CLEANING_UP))
            .map(|(id, _)| id.clone())
            .collect();
        let have_cleaning: BTreeSet<String> = report.cleanups.iter().filter(|cleanup| cleanup.sandbox).map(|cleanup| cleanup.session_id.clone()).collect();
        if want_cleaning != have_cleaning {
            failures.push(fail(format!("샌드박스를 치울 세션이 다릅니다\n  Node: {want_cleaning:?}\n  Rust: {have_cleaning:?}")));
        }

        // 목록
        let list = engine.list();
        lists += 1;
        refused += usize::from(list.is_err() && case["list"].get("ok").is_some());
        if let Some(why) = check_list(&case["list"], &list, may_refuse) {
            failures.push(fail(why));
        }
        for query in case["queries"].as_array().unwrap() {
            let (project_id, limit) = (query["projectId"].as_str(), query["limit"].as_str());
            let got = engine.list_recent(ListQuery { project_id, limit });
            queries += 1;
            if let Some(why) = check_list(&query["result"], &got, may_refuse) {
                failures.push(fail(format!("쿼리 projectId={project_id:?} limit={limit:?}: {why}")));
            }
        }

        // 스냅샷 하나
        for (id, want) in case["snapshots"].as_object().unwrap() {
            snapshots += 1;
            let have = engine.snapshot(id).map(canonical);
            if have.as_deref() != want.as_str() {
                failures.push(fail(format!("스냅샷 {id}가 다릅니다\n  Node: {want}\n  Rust: {have:?}")));
            }
        }

        // 되감기 열
        for (id, want) in case["replays"].as_object().unwrap() {
            replays += 1;
            match (want.as_array(), engine.replay(id)) {
                (Some(want), Ok(raw)) => {
                    events += raw.len();
                    let have: Vec<String> = raw.iter().map(|text| canonical_text(text).unwrap_or_else(|why| format!("<읽지 못함: {why}>"))).collect();
                    let want: Vec<&str> = want.iter().map(|event| event.as_str().unwrap()).collect();
                    if want.len() != have.len() {
                        failures.push(fail(format!("되감기 {id}의 이벤트 수가 다릅니다: Node {} / Rust {}", want.len(), have.len())));
                    } else if let Some(at) = (0..want.len()).find(|&at| want[at] != have[at]) {
                        failures.push(fail(format!("되감기 {id}의 {at}번째 이벤트가 다릅니다\n  Node: {}\n  Rust: {}", want[at], have[at])));
                    }
                }
                (None, Err(ReplayError::NotFound)) => {}
                (want, got) => failures.push(fail(format!("되감기 {id}: Node {want:?} / Rust {got:?}"))),
            }
        }
    }

    println!(
        "사례 {} / 목록 {lists}(Rust가 거절한 것 {refused}) / 목록 쿼리 {queries} / 스냅샷 {snapshots} / 되감기 {replays}(이벤트 {events}) / 표에 오른 세션 {archived} / 모양이 틀려 건너뛴 세션 {malformed}",
        cases.len()
    );
    assert!(failures.is_empty(), "{} 건이 다릅니다\n{}", failures.len(), failures.iter().take(5).cloned().collect::<Vec<_>>().join("\n"));
    // 시험이 아무것도 보지 않는 일을 막는다
    assert!(archived > 60 && snapshots > 60 && queries > 100 && events > 400 && malformed >= 16 && refused <= 1, "시험이 충분히 보지 않는다");
}
