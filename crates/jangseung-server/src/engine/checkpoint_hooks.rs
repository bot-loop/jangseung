//! 체크포인트 저장소의 훅 세트(`checkpoint_remote::Hook`, H6a-1, ADR-297). 옛 TS `CheckpointStore`가 받는 콜백(`excludedFiles`·`backupIdentity`·`findSecrets`·`redact`·`onCommitted`)의 Rust 쪽이다.
//! 되돌리기(`discard`·`restore`·`restoreRememberedHead`)와 체크포인트 저장(`commit`·`commitPaths`)이 같은 세트를 쓴다(H6a·H6d). 어디에도 잇지 않았다.
//!
//! 막는 쪽/여는 쪽: 모르는 `op`는 답하지 않는다(`None` = 콜백 실패 = 그 뒤 단계를 하지 않는다, 막는 쪽). 시크릿 훅(`findSecrets`·`redact`)은 **시크릿을 쥐지 않는 세션에서만** 빈 답을 낸다:
//! 이 엔진의 켜기 거름이 시크릿 선언 프로젝트와 시크릿 값을 넣어 만든 샌드박스를 거절하므로(`screen_project`·`LiveBoot::screen`) 이 엔진의 세션에는 가릴 값이 없다.
//! 그래도 값을 넣어 만든 세션이면 "없다"고 답하지 않고 답하지 않는다(빈 목록으로 읽으면 시크릿이 체크포인트에 들어간다).
//! 켜기 거름은 만들 때·다시 켤 때만 보므로 세션 중에 studio.yaml에 선언이 들어올 수 있다(#1879). 게이트 체크포인트는 `with_secrets_check`로 감싸 **그 시점의 선언**이 없음을 확인했을 때만
//! "없음"으로 답한다(ADR-356, ADR-324 결정 8을 바꿈). 선언이 있거나 확인하지 못하면 답하지 않는다(막는 쪽). 커밋은 바뀐 파일이 있을 때만 `findSecrets`를 부르므로 바뀐 파일이 없으면 막지 않는다.
//! 백업 id(`backupId`): `<ISO 시각에서 콜론과 점을 하이픈으로 바꾼 글자>-<순번 36진수 4자리>`. 순번은 세션마다 하나씩 늘고, 사전순이 생성 순서와 같다(같은 밀리초에 둘을 만들어도 겹치지 않는다).
//! 시계가 거꾸로 가도 앞 id보다 앞서지 않게 앞 시각 아래로는 내려가지 않는다. 순번이 4자리를 넘으면(36^4개) 사전순이 깨지므로 id를 만들지 않고 실패한다.

use std::sync::{Arc, Mutex, PoisonError};

use jangseung_io::checkpoint_remote::Hook;
use serde_json::{json, Value};

use super::cleanup::iso_now;
use super::workdir::excluded_hook;

/// 커밋이 만들어진 직후 부르는 콜백(`onCommitted(sha)`). 실패하면(`Err`) 그 뒤 단계를 하지 않는다
pub type OnCommitted = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

const SEQUENCE_LIMIT: u64 = 36 * 36 * 36 * 36;

/// 시계: ISO 시각 글자(`YYYY-MM-DDTHH:MM:SS.mmmZ`)를 돌려준다. 시험이 갈아 끼운다
type Clock = Arc<dyn Fn() -> String + Send + Sync>;

/// 백업 id와 만든 시각을 정한다(`backupSequence`·`backupId`·`new Date().toISOString()`)
pub struct BackupIds {
    clock: Clock,
    /// (마지막으로 쓴 시각, 순번). 시각 읽기와 순번 올리기를 한 잠금에서 해 두 호출의 순서가 id의 순서와 같다
    last: Mutex<(String, u64)>,
}

impl BackupIds {
    pub fn new() -> Self {
        Self::with_clock(Arc::new(iso_now))
    }

    pub fn with_clock(clock: Clock) -> Self {
        BackupIds { clock, last: Mutex::new((String::new(), 0)) }
    }

    /// (id, 만든 시각)
    pub fn next(&self) -> Result<(String, String), String> {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let now = (self.clock)();
        let stamp = if now.as_str() < last.0.as_str() { last.0.clone() } else { now };
        let sequence = last.1 + 1;
        if sequence >= SEQUENCE_LIMIT {
            return Err("백업 id의 순번이 4자리를 넘어 사전순을 보장할 수 없습니다".to_owned());
        }
        *last = (stamp.clone(), sequence);
        Ok((format!("{}-{}", stamp.replace([':', '.'], "-"), base36_padded(sequence)), stamp))
    }
}

impl Default for BackupIds {
    fn default() -> Self {
        Self::new()
    }
}

fn base36_padded(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while value > 0 {
        out.push(DIGITS[usize::try_from(value % 36).unwrap_or(0)]);
        value /= 36;
    }
    while out.len() < 4 {
        out.push(b'0');
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// 시크릿 찾기의 규칙: 시크릿을 쥐지 않는 세션만 "없음"(빈 목록)으로 답한다. 쥔 세션이면 모른다(`None`). 훅 세트와 게이트 효과(`gate_effects`)가 **같은 규칙**을 쓴다
pub(super) fn find_secrets_rule(has_secrets: bool) -> Option<Vec<String>> {
    (!has_secrets).then(Vec::new)
}

/// 가림의 규칙: 시크릿을 쥐지 않는 세션만 원문 그대로 돌려준다(가릴 값이 없다). 쥔 세션이면 모른다(`None`)
pub(super) fn redact_rule(has_secrets: bool, text: &str) -> Option<String> {
    (!has_secrets).then(|| text.to_owned())
}

/// 그 시점의 시크릿 선언이 없음을 확인하는 함수(#1879). `true`일 때만 "없음"이다
pub type SecretsCheck = Arc<dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>> + Send + Sync>;

/// 훅 세트의 `findSecrets`를 그 시점의 선언 확인(`check`) 뒤에 둔다(#1879, ADR-356). 확인하지 못하면 답하지 않는다(커밋은 `Hook` 오류로 실패한다).
/// 한 훅(커밋 한 번)에서 처음 부른 `findSecrets`가 확인하고 그 결과를 같은 훅의 나머지 `findSecrets`가 쓴다(커밋 메시지와 파일마다 부른다).
/// 다른 요청은 감싼 훅에 그대로 넘긴다. 확인이 "없음"이어도 감싼 훅의 규칙(만들 때 쥔 시크릿)을 그대로 지난다
pub fn with_secrets_check(inner: Hook, check: SecretsCheck) -> Hook {
    let checked: Arc<tokio::sync::OnceCell<bool>> = Arc::default();
    Arc::new(move |request: String| {
        let (inner, check, checked) = (inner.clone(), check.clone(), checked.clone());
        Box::pin(async move {
            let parsed: Value = serde_json::from_str(&request).ok()?;
            if parsed.get("op").and_then(Value::as_str) == Some("findSecrets") && !*checked.get_or_init(|| check()).await {
                return None;
            }
            inner(request).await
        })
    })
}

/// 작업 복사본 studio.yaml의 지문을 지금 읽는 함수(#1879). 지문은 `close_revert::secret_spec_stamp`다
pub type SpecStamp = Arc<dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = String> + Send>> + Send + Sync>;

/// 지문에 "없음"(`x:NotFound`) 말고 읽지 못한 까닭(`x:PermissionDenied` 등)이 들어 있는가. 지문은 `close_revert::secret_spec_stamp`의 `링크|대상` 꼴이다
fn stamp_unreadable(stamp: &str) -> bool {
    stamp.split('|').any(|part| part.starts_with("x:") && part != "x:NotFound")
}

/// 훅 세트의 `beforeCommit`을 "찾기를 만든 근거(studio.yaml의 지문)가 그대로인가"로 답하게 감싼다(#1879). `expected`는 시크릿 선언을 **읽기 전에** 잡은 지문이다.
/// 커밋은 스테이징·트리 쓰기 뒤 `update-ref` 직전에 이것을 묻고, 지문이 다르거나 훅이 답하지 못하면 커밋하지 않는다(막는 쪽).
/// 지문은 링크 자신과 가리키는 곳의 장치·inode·크기·수정·변경 시각이라 선언을 바꿨다 되돌려도(변경 시각이 달라진다) 다르다. 다른 요청은 감싼 훅에 그대로 넘긴다
pub fn with_spec_guard(inner: Hook, expected: String, stamp: SpecStamp) -> Hook {
    Arc::new(move |request: String| {
        let (inner, expected, stamp) = (inner.clone(), expected.clone(), stamp.clone());
        Box::pin(async move {
            let parsed: Value = serde_json::from_str(&request).ok()?;
            if parsed.get("op").and_then(Value::as_str) == Some("beforeCommit") {
                let now = stamp().await;
                // 읽지 못한 지문은 같아도 그대로라고 믿지 않는다(Node `stampUnreadable`과 같다): 두 번 다 같은 까닭으로 읽지 못하면 글이 같아 통과할 뻔했다
                let current = !stamp_unreadable(&expected) && !stamp_unreadable(&now) && now == expected;
                return Some(json!({ "ok": true, "current": current }).to_string());
            }
            inner(request).await
        })
    })
}

/// 훅 세트. `has_secrets`가 참이면 시크릿 훅은 답하지 않는다
pub fn checkpoint_hook(ids: Arc<BackupIds>, has_secrets: bool, on_committed: Option<OnCommitted>) -> Hook {
    let excluded = excluded_hook();
    Arc::new(move |request: String| {
        let (ids, excluded, on_committed) = (ids.clone(), excluded.clone(), on_committed.clone());
        Box::pin(async move {
            let parsed: Value = serde_json::from_str(&request).ok()?;
            match parsed.get("op").and_then(Value::as_str)? {
                "excludedFiles" => excluded(request).await,
                "backupIdentity" => {
                    let (id, created_at) = ids.next().ok()?;
                    Some(json!({ "ok": true, "id": id, "createdAt": created_at }).to_string())
                }
                // 이 세션은 시크릿을 쥐지 않는다. 쥔 세션이면 모른다
                "findSecrets" => {
                    let secrets = find_secrets_rule(has_secrets)?;
                    Some(json!({ "ok": true, "secrets": secrets }).to_string())
                }
                "redact" => {
                    let text = parsed.get("text").and_then(Value::as_str)?;
                    let text = redact_rule(has_secrets, text)?;
                    Some(json!({ "ok": true, "text": text }).to_string())
                }
                "onCommitted" => {
                    let sha = parsed.get("sha").and_then(Value::as_str)?;
                    let callback = on_committed.as_ref()?;
                    callback(sha).ok()?;
                    Some(json!({ "ok": true }).to_string())
                }
                _ => None,
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(stamps: &[&str]) -> BackupIds {
        let list: Vec<String> = stamps.iter().map(|text| (*text).to_owned()).collect();
        let at = std::sync::atomic::AtomicUsize::new(0);
        BackupIds::with_clock(Arc::new(move || list[at.fetch_add(1, std::sync::atomic::Ordering::SeqCst).min(list.len() - 1)].clone()))
    }

    async fn ask(hook: &Hook, request: Value) -> Option<Value> {
        hook(request.to_string()).await.map(|text| serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn 백업_id는_시각과_36진수_순번_네_자리이고_created_at은_같은_시각이다() {
        let ids = fixed(&["2026-12-05T01:02:03.456Z"]);
        assert_eq!(ids.next().unwrap(), ("2026-12-05T01-02-03-456Z-0001".to_owned(), "2026-12-05T01:02:03.456Z".to_owned()));
        assert_eq!(base36_padded(35), "000z");
        assert_eq!(base36_padded(36), "0010");
        assert_eq!(base36_padded(36 * 36 * 36 * 36 - 1), "zzzz");
    }

    #[test]
    fn 같은_밀리초에_만들어도_겹치지_않고_사전순이_생성_순서다() {
        let ids = fixed(&["2026-12-05T01:02:03.456Z"]);
        let made: Vec<String> = (0..80).map(|_| ids.next().unwrap().0).collect();
        let mut sorted = made.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted, made, "겹치거나 사전순이 생성 순서와 다르다");
    }

    #[test]
    fn 시계가_거꾸로_가도_앞_id보다_앞서지_않는다() {
        let ids = fixed(&["2026-12-05T01:02:03.456Z", "2026-12-05T01:02:03.400Z", "2026-12-05T01:02:04.000Z"]);
        let made: Vec<String> = (0..3).map(|_| ids.next().unwrap().0).collect();
        assert!(made.windows(2).all(|pair| pair[0] < pair[1]), "{made:?}");
        assert!(made[1].starts_with("2026-12-05T01-02-03-456Z"), "{made:?}");
    }

    #[test]
    fn 순번이_네_자리를_넘으면_id를_만들지_않는다() {
        let ids = fixed(&["2026-12-05T01:02:03.456Z"]);
        ids.last.lock().unwrap().1 = SEQUENCE_LIMIT - 2;
        assert!(ids.next().is_ok());
        assert!(ids.next().is_err());
    }

    #[tokio::test]
    async fn 훅_세트는_백업_id와_시크릿_없음과_원문_그대로의_가림과_커밋_콜백에_답한다() {
        let committed: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = committed.clone();
        let on: OnCommitted = Arc::new(move |sha| {
            sink.lock().unwrap().push(sha.to_owned());
            Ok(())
        });
        let hook = checkpoint_hook(Arc::new(fixed(&["2026-12-05T01:02:03.456Z"])), false, Some(on));
        assert_eq!(ask(&hook, json!({ "op": "backupIdentity" })).await.unwrap(), json!({ "ok": true, "id": "2026-12-05T01-02-03-456Z-0001", "createdAt": "2026-12-05T01:02:03.456Z" }));
        assert_eq!(ask(&hook, json!({ "op": "findSecrets", "text": "아무 글" })).await.unwrap(), json!({ "ok": true, "secrets": [] }));
        assert_eq!(ask(&hook, json!({ "op": "redact", "text": "diff 본문" })).await.unwrap(), json!({ "ok": true, "text": "diff 본문" }));
        assert_eq!(ask(&hook, json!({ "op": "onCommitted", "sha": "abc" })).await.unwrap(), json!({ "ok": true }));
        assert_eq!(*committed.lock().unwrap(), vec!["abc".to_owned()]);
    }

    #[tokio::test]
    async fn 모르는_요청과_모양이_틀린_요청에는_답하지_않는다() {
        let hook = checkpoint_hook(Arc::new(BackupIds::new()), false, None);
        for request in [json!({ "op": "nope" }), json!({}), json!({ "op": "redact" }), json!({ "op": "onCommitted", "sha": "abc" }), json!({ "op": "onCommitted" })] {
            assert!(ask(&hook, request.clone()).await.is_none(), "{request}");
        }
        assert!(hook("not json".to_owned()).await.is_none());
    }

    #[tokio::test]
    async fn 커밋_콜백이_실패하면_답하지_않는다() {
        let on: OnCommitted = Arc::new(|_| Err("저장 못 함".to_owned()));
        let hook = checkpoint_hook(Arc::new(BackupIds::new()), false, Some(on));
        assert!(ask(&hook, json!({ "op": "onCommitted", "sha": "abc" })).await.is_none());
    }

    /// 시크릿 값을 쥔 세션이면 "시크릿 없음"으로 읽히지 않게 답하지 않는다
    #[tokio::test]
    async fn 시크릿을_쥔_세션이면_시크릿_훅은_답하지_않는다() {
        let hook = checkpoint_hook(Arc::new(BackupIds::new()), true, None);
        assert!(ask(&hook, json!({ "op": "findSecrets", "text": "x" })).await.is_none());
        assert!(ask(&hook, json!({ "op": "redact", "text": "x" })).await.is_none());
        assert!(ask(&hook, json!({ "op": "backupIdentity" })).await.is_some());
    }

    fn fixed_stamp(text: &'static str) -> SpecStamp {
        Arc::new(move || Box::pin(async move { text.to_owned() }))
    }

    /// 커밋 직전 확인: 지문이 같을 때만 `current: true`다. 다른 요청은 감싼 훅이 답한다(#1879)
    #[tokio::test]
    async fn 커밋_직전_확인은_지문이_같을_때만_현재라고_답하고_나머지는_감싼_훅에_넘긴다() {
        let inner = checkpoint_hook(Arc::new(fixed(&["2026-12-05T01:02:03.456Z"])), false, None);
        let same = with_spec_guard(inner.clone(), "a".to_owned(), fixed_stamp("a"));
        assert_eq!(ask(&same, json!({ "op": "beforeCommit" })).await.unwrap(), json!({ "ok": true, "current": true }));
        let changed = with_spec_guard(inner.clone(), "a".to_owned(), fixed_stamp("b"));
        assert_eq!(ask(&changed, json!({ "op": "beforeCommit" })).await.unwrap(), json!({ "ok": true, "current": false }));
        assert!(ask(&changed, json!({ "op": "backupIdentity" })).await.is_some(), "다른 요청은 감싼 훅이 답한다");
        // 감싸지 않은 훅 세트는 beforeCommit에 답하지 않는다(커밋은 Hook 오류로 실패한다: 막는 쪽)
        assert!(ask(&inner, json!({ "op": "beforeCommit" })).await.is_none());
    }

    /// 읽지 못한 지문(`x:` 중 `x:NotFound`가 아닌 것)은 같아도 그대로라고 믿지 않는다(Node `stampUnreadable`과 같다, #1879 보안 검토)
    #[tokio::test]
    async fn 읽지_못한_지문은_같아도_현재라고_답하지_않는다() {
        let inner = checkpoint_hook(Arc::new(fixed(&["2026-12-05T01:02:03.456Z"])), false, None);
        let unreadable = "x:PermissionDenied|x:PermissionDenied";
        let both = with_spec_guard(inner.clone(), unreadable.to_owned(), fixed_stamp(unreadable));
        assert_eq!(ask(&both, json!({ "op": "beforeCommit" })).await.unwrap(), json!({ "ok": true, "current": false }));
        let half = "1:2:3:4.5:6.7|x:PermissionDenied";
        let one_side = with_spec_guard(inner.clone(), half.to_owned(), fixed_stamp(half));
        assert_eq!(ask(&one_side, json!({ "op": "beforeCommit" })).await.unwrap(), json!({ "ok": true, "current": false }));
        // 없음(NotFound)은 "읽었고 없다"이므로 그대로면 현재다(선언이 없는 프로젝트)
        let absent = "x:NotFound|x:NotFound";
        let missing = with_spec_guard(inner.clone(), absent.to_owned(), fixed_stamp(absent));
        assert_eq!(ask(&missing, json!({ "op": "beforeCommit" })).await.unwrap(), json!({ "ok": true, "current": true }));
    }

    fn counting_check(answer: bool) -> (SecretsCheck, Arc<std::sync::atomic::AtomicUsize>) {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        let check: SecretsCheck = Arc::new(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async move { answer })
        });
        (check, calls)
    }

    /// 그 시점의 선언을 확인하지 못하면 `findSecrets`는 "없음"이 아니라 답하지 않는다(#1879). 다른 요청은 그대로 넘긴다
    #[tokio::test]
    async fn 선언_확인이_거절하면_findsecrets만_답하지_않고_나머지는_감싼_훅이_답한다() {
        let (check, calls) = counting_check(false);
        let hook = with_secrets_check(checkpoint_hook(Arc::new(fixed(&["2026-12-05T01:02:03.456Z"])), false, None), check);
        assert!(ask(&hook, json!({ "op": "findSecrets", "text": "x" })).await.is_none());
        assert!(ask(&hook, json!({ "op": "findSecrets", "text": "y" })).await.is_none());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "한 훅(커밋 한 번)에서 한 번만 확인한다");
        assert_eq!(ask(&hook, json!({ "op": "redact", "text": "diff" })).await.unwrap(), json!({ "ok": true, "text": "diff" }));
        assert!(ask(&hook, json!({ "op": "backupIdentity" })).await.is_some());
    }

    #[tokio::test]
    async fn 선언이_없음을_확인하면_감싼_훅의_규칙대로_답한다() {
        let (check, calls) = counting_check(true);
        let hook = with_secrets_check(checkpoint_hook(Arc::new(BackupIds::new()), false, None), check.clone());
        assert_eq!(ask(&hook, json!({ "op": "findSecrets", "text": "x" })).await.unwrap(), json!({ "ok": true, "secrets": [] }));
        // 확인이 "없음"이어도 만들 때 시크릿을 쥔 세션이면 감싼 훅이 답하지 않는다
        let held = with_secrets_check(checkpoint_hook(Arc::new(BackupIds::new()), true, None), check);
        assert!(ask(&held, json!({ "op": "findSecrets", "text": "x" })).await.is_none());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        // 모양이 틀린 요청은 확인하지 않고 답하지 않는다
        assert!(hook("not json".to_owned()).await.is_none());
    }

    #[tokio::test]
    async fn 생성_파일_목록은_기존_제공자가_답한다() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("studio.yaml"), "version: 1\n").unwrap();
        let hook = checkpoint_hook(Arc::new(BackupIds::new()), false, None);
        let answer = ask(&hook, json!({ "op": "excludedFiles", "projectRoot": dir.path().to_str().unwrap() })).await.unwrap();
        assert_eq!(answer["ok"], true);
        assert!(answer["files"].is_array());
    }
}
