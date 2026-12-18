//! desk 사이드바가 세션마다 보이는 "바뀐 파일 수"의 기억(`apps/studio/lib/server/session-pending-count.ts`·`sessions.ts`의 `pendingFilesCache`, #1675, ADR-341).
//! 세션 목록은 에이전트가 일하는 동안 자주 다시 만들어지는데, 그때마다 세션마다 git을 부르면 세션이 많을수록 비싸다. 그래서 값을 5초 동안 기억하고,
//! 읽기는 동시에 2개까지만 돌리며, 목록을 만드는 쪽은 기다리지 않는다(`get`은 늘 바로 답한다: 기억한 값, 없으면 모름).
//!
//! **화면용 값이다. 막는 쪽도 여는 쪽도 아니다.** 틀리는 방향은 "모름"이다: 읽지 못했거나 모른다고 답한 읽기는 0이 아니라 `None`이고, 앞서 알던 값도 낡았으므로 버린다.
//! 값이 바뀔 때만 목록을 다시 만들게 알린다(같은 값에 알리면 알림이 읽기를 부르고 읽기가 알림을 부르는 고리가 된다).
//!
//! 체크포인트 기준이 바뀌면(체크포인트 남김·문서 체크포인트·되돌리기·Git 맞추기) 기억한 값은 옛 기준으로 센 틀린 값이다(트러블슈팅 589, #1711, Rust #1895).
//! - [`PendingFiles::invalidate`]: 기억을 버리고(모름) 뒤에서 다시 읽게 예약한다. 이미 돌던 읽기는 바뀌기 전 상태를 읽었을 수 있으므로 **세대 번호**가 달라졌으면 그 값을 버리고 다시 읽는다.
//! - [`PendingFiles::refresh`]: `invalidate`하고, 그 뒤에 시작한 읽기가 끝날 때까지(성공하든 실패하든) 기다린다. 상한(2초) 뒤에는 값은 모름인 채로 풀린다(화면용 값이 체크포인트 흐름을 붙잡지 않게).
//!   기억이 없으면(목록이 이 세션을 본 적 없으면) 바로 풀린다. 오래 부르지 않아 기억을 지울 때도 기다리는 쪽을 푼다.
//! 읽기가 패닉하거나 그 작업이 버려져도 차례와 기다리는 쪽을 푼다(값은 모름).
//! 멈춘 세션은 읽지 않는다(`session.stop.signal.aborted`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jangseung_guard::js_json::JsValue;
use tokio::sync::oneshot;
// tokio 시계: 운영에서는 단조 시계 그대로이고, 시험의 멈춘 시계(`start_paused`)를 따른다
use tokio::time::Instant;

use super::serve::{locked, Shared};
use super::terminal_core::BoxFut;

/// 한 번 읽은 값을 쓰는 시간
const TTL: Duration = Duration::from_secs(5);
/// 동시에 읽는 수
const CONCURRENCY: usize = 2;
/// 이 배수만큼 오래 부르지 않은 세션의 기억은 지운다
const FORGET_AFTER_TTLS: u32 = 60;
/// `refresh`가 다시 읽기를 기다리는 상한(`PENDING_COUNT_REFRESH_TIMEOUT_MS`)
pub const REFRESH_TIMEOUT: Duration = Duration::from_secs(2);

/// 세션 하나의 바뀐 파일 수를 읽는다(모르면·읽지 못하면 `None`)
pub type ReadFn = Arc<dyn Fn(Shared, String) -> BoxFut<'static, Option<u64>> + Send + Sync>;

#[derive(Default)]
struct Slot {
    value: Option<u64>,
    read_at: Option<Instant>,
    asked_at: Option<Instant>,
    /// `invalidate`할 때마다 오른다. 읽기는 시작할 때의 세대를 들고 있다가, 끝났을 때 달라졌으면 값을 버린다
    generation: u64,
    /// 세대가 맞는 읽기가 끝나면 푼다(`refresh`). 버려진 읽기는 풀지 않는다
    waiters: Vec<oneshot::Sender<()>>,
}

impl Slot {
    fn release(&mut self) {
        for waiter in self.waiters.drain(..) {
            let _ = waiter.send(());
        }
    }
}

#[derive(Default)]
struct Inner {
    slots: HashMap<String, Slot>,
    queue: VecDeque<String>,
    running: HashSet<String>,
}

impl Inner {
    fn queued(&self, id: &str) -> bool {
        self.queue.iter().any(|queued| queued == id)
    }

    /// 기억을 버리고 세대를 올린다. 기억이 없으면 `None`, 있으면 새로 읽기를 띄워야 하는가
    fn invalidate(&mut self, id: &str, now: Instant) -> Option<bool> {
        let busy = self.running.contains(id) || self.queued(id);
        let slot = self.slots.get_mut(id)?;
        slot.generation += 1;
        slot.value = None;
        slot.read_at = None;
        slot.asked_at = Some(now);
        // 돌고 있는 읽기는 끝나면서 세대가 달라진 것을 보고 스스로 다시 예약한다
        if !busy {
            self.queue.push_back(id.to_owned());
        }
        Some(!busy)
    }
}

pub struct PendingFiles {
    inner: Mutex<Inner>,
    read: ReadFn,
    refresh_timeout: Mutex<Duration>,
}

impl Default for PendingFiles {
    fn default() -> Self {
        Self::with_reader(Arc::new(|shared: Shared, id: String| Box::pin(async move { read_one(&shared, &id).await })))
    }
}

/// 코드 화면에서 빼는 경로(`isDeniedPath`, 거부 목록이라 넓게). 구간 하나라도 생성물 폴더·`.env` 계열·작업 공간이 숨기는 이름·릴레이 임시 이름이면 뺀다
pub fn is_denied_path(file: &str) -> bool {
    const GENERATED: [&str; 7] = [".git", "node_modules", ".next", "build", ".gradle", ".venv", "__pycache__"];
    const RELAY_PREFIX: &str = ".b-studio-relay-";
    file.split(['\\', '/']).any(|segment| {
        // `/^\.env(\..*)?$/`: `.`은 줄 끝 글자를 건너뛰지 못한다
        let env_name = segment == ".env" || segment.strip_prefix(".env.").is_some_and(|rest| !rest.contains(['\n', '\r', '\u{2028}', '\u{2029}']));
        GENERATED.contains(&segment) || env_name || jangseung_guard::workspace_guard::is_denied(segment) || segment.contains(RELAY_PREFIX)
    })
}

impl PendingFiles {
    /// 읽는 함수를 받는다(시험이 읽기의 끝을 쥔다)
    pub fn with_reader(read: ReadFn) -> Self {
        PendingFiles { inner: Mutex::default(), read, refresh_timeout: Mutex::new(REFRESH_TIMEOUT) }
    }

    /// 시험용: `refresh`의 기다림 상한을 바꾼다
    #[doc(hidden)]
    pub fn set_refresh_timeout(&self, limit: Duration) {
        *self.refresh_timeout.lock().unwrap_or_else(PoisonError::into_inner) = limit;
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 기억한 값(없거나 모르면 `None`). 낡았으면 뒤에서 다시 읽게 예약한다. tokio 실행 안에서 불러야 한다
    pub fn get(self: &Arc<Self>, id: &str, shared: &Shared) -> Option<u64> {
        let now = Instant::now();
        let value = {
            let mut inner = self.inner();
            let stale: Vec<String> = inner
                .slots
                .iter()
                .filter(|(key, slot)| slot.asked_at.is_some_and(|at| now.duration_since(at) > TTL * FORGET_AFTER_TTLS) && !inner.running.contains(*key) && !inner.queued(key))
                .map(|(key, _)| key.clone())
                .collect();
            for key in stale {
                // 기억을 지울 때도 기다리는 쪽을 푼다
                if let Some(mut slot) = inner.slots.remove(&key) {
                    slot.release();
                }
            }
            let slot = inner.slots.entry(id.to_owned()).or_default();
            slot.asked_at = Some(now);
            let value = slot.value;
            let due = slot.read_at.is_none_or(|at| now.duration_since(at) >= TTL);
            if due && !inner.running.contains(id) && !inner.queued(id) {
                inner.queue.push_back(id.to_owned());
            }
            value
        };
        self.drain(shared);
        value
    }

    /// 이 세션의 기준(마지막 체크포인트)이 바뀌었다(`invalidate`). 기억한 값은 틀린 값이므로 쓰지 않고(모름) 뒤에서 다시 읽게 예약한다.
    /// 이미 돌고 있던 읽기는 늦게 끝나도 그 값을 쓰지 않고 다시 읽는다. 기억이 없으면 할 일이 없다. 기다리지 않는다. tokio 실행 안에서 불러야 한다
    pub fn invalidate(self: &Arc<Self>, id: &str, shared: &Shared) {
        let schedule = self.inner().invalidate(id, Instant::now());
        if schedule == Some(true) {
            self.drain(shared);
        }
    }

    /// `invalidate`하고, 그 뒤에 시작한 읽기가 끝날 때까지(성공하든 실패하든) 기다린다. 기억이 없으면 바로 풀린다.
    /// 읽기가 멈추거나 다른 세션 차례에 밀리거나 기준이 거듭 바뀌어 세대가 맞는 읽기가 끝나지 않아도 상한 뒤에는 푼다(값은 그대로 모름).
    /// 이 Future가 버려져도 기억은 이미 버렸으므로 남는 것은 없다(기다리는 자리만 남고 다음 읽기가 치운다)
    pub async fn refresh(self: &Arc<Self>, id: &str, shared: &Shared) {
        // 세대를 올리는 것과 기다리는 자리를 다는 것은 한 잠금 안에서 한다: 사이에 옛 세대의 읽기가 끝나 이 자리를 풀면 옛 값을 기다린 셈이 된다
        let (waiter, schedule) = {
            let mut inner = self.inner();
            let Some(schedule) = inner.invalidate(id, Instant::now()) else { return };
            let (tx, rx) = oneshot::channel();
            if let Some(slot) = inner.slots.get_mut(id) {
                slot.waiters.push(tx);
            }
            (rx, schedule)
        };
        if schedule {
            self.drain(shared);
        }
        let limit = *self.refresh_timeout.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = tokio::time::timeout(limit, waiter).await;
    }

    /// 읽을 차례가 있고 자리가 있으면 읽기를 띄운다
    fn drain(self: &Arc<Self>, shared: &Shared) {
        loop {
            let (id, started) = {
                let mut inner = self.inner();
                if inner.running.len() >= CONCURRENCY {
                    return;
                }
                let Some(id) = inner.queue.pop_front() else { return };
                inner.running.insert(id.clone());
                let started = inner.slots.get(&id).map(|slot| slot.generation);
                (id, started)
            };
            let (this, shared) = (self.clone(), shared.clone());
            tokio::spawn(async move {
                // 읽기가 패닉하거나 이 작업이 버려져도 차례와 기다리는 쪽을 푼다: 그때 값은 모름이다
                let mut turn = Turn { this: this.clone(), id: id.clone(), started, done: false };
                let read = (this.read)(shared.clone(), id.clone()).await;
                turn.done = true;
                this.finish(&id, started, read);
                this.drain(&shared);
            });
        }
    }

    /// 읽기가 끝났다. 읽는 사이 세대가 달라졌으면 값을 버리고 다시 예약한다(`drain`은 부르는 쪽이 한다)
    fn finish(&self, id: &str, started: Option<u64>, value: Option<u64>) {
        let changed = {
            let mut inner = self.inner();
            inner.running.remove(id);
            let requeue = inner.slots.get(id).is_some_and(|slot| Some(slot.generation) != started);
            if requeue {
                // 읽는 사이 기준이 바뀌었다. 이 값은 바뀌기 전 상태일 수 있으므로 버리고 다시 읽는다
                if !inner.queued(id) {
                    inner.queue.push_back(id.to_owned());
                }
                false
            } else {
                match inner.slots.get_mut(id) {
                    Some(slot) => {
                        let before = slot.value;
                        slot.value = value;
                        slot.read_at = Some(Instant::now());
                        slot.release();
                        before != value
                    }
                    None => false,
                }
            }
        };
        if changed {
            super::agents_pulse::notify();
        }
    }
}

/// 띄운 읽기 하나의 차례. 끝을 알리지 못하고 버려지면(패닉·작업 버림) 값은 모름으로 차례를 푼다
struct Turn {
    this: Arc<PendingFiles>,
    id: String,
    started: Option<u64>,
    done: bool,
}

impl Drop for Turn {
    fn drop(&mut self) {
        if !self.done {
            // 버려지는 중에는 새 작업을 띄우지 않는다(실행이 내려가는 중일 수 있다). 남은 차례는 다음 `get`이 띄운다
            self.this.finish(&self.id, self.started, None);
        }
    }
}

/// `read`: 멈춘 세션·없는 세션은 모름이다. 읽지 못해도 모름이다(0이 아니다)
async fn read_one(shared: &Shared, id: &str) -> Option<u64> {
    let mut repo = {
        let table = locked(shared);
        let entry = table.get(id)?;
        let boot = entry.live_boot()?;
        if boot.is_cancelled() {
            return None;
        }
        // 내 폴더 방식에서 사용자 폴더 자리가 바뀌었으면 모름이다(링크 너머를 세지 않는다)
        boot.checked_repo().ok()?
    };
    let changes = jangseung_io::checkpoint_changes::pending_changes(&mut repo).await.ok()?;
    Some(changes.iter().filter(|change| !is_denied_path(&change.file)).count() as u64)
}

/// 이 표(서버)의 기억. 표 잠금을 쥔 채 부르지 않는다
pub fn of(shared: &Shared) -> Arc<PendingFiles> {
    locked(shared).pending_files().clone()
}

/// 목록이 읽는 쪽에서 `JsValue`로 쓴다
pub fn to_value(count: u64) -> JsValue {
    JsValue::Num(count as f64)
}

#[cfg(test)]
mod tests {
    //! 읽기를 시험이 쥔다(끝낼 때를 정한다). 시간은 tokio의 멈춘 시계라 상한 시험도 실제로 기다리지 않는다
    use super::*;
    use crate::engine::table::Engine;

    /// 패닉하라는 값
    const PANIC: u64 = u64::MAX;

    #[derive(Default)]
    struct Reads {
        /// 시작한 읽기(세션 id, 끝내는 손잡이). 손잡이를 버리면 그 읽기는 모름으로 끝난다
        started: Mutex<Vec<(String, Option<oneshot::Sender<Option<u64>>>)>>,
    }

    impl Reads {
        fn count(&self) -> usize {
            self.started.lock().unwrap().len()
        }

        /// `n`번째 읽기를 `value`로 끝낸다
        fn finish(&self, n: usize, value: Option<u64>) {
            let sender = self.started.lock().unwrap()[n].1.take().expect("이미 끝낸 읽기");
            let _ = sender.send(value);
        }
    }

    fn world() -> (Arc<PendingFiles>, Arc<Reads>, Shared) {
        let reads = Arc::new(Reads::default());
        let sink = reads.clone();
        let read: ReadFn = Arc::new(move |_shared, id| {
            let (tx, rx) = oneshot::channel();
            sink.started.lock().unwrap().push((id, Some(tx)));
            Box::pin(async move {
                let value = rx.await.ok().flatten();
                assert_ne!(value, Some(PANIC), "읽기가 패닉했다");
                value
            })
        });
        (Arc::new(PendingFiles::with_reader(read)), reads, Arc::new(Mutex::new(Engine::new())))
    }

    /// 띄운 작업이 돌 차례를 준다
    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    async fn started(reads: &Reads, want: usize) {
        settle().await;
        assert_eq!(reads.count(), want, "시작한 읽기 수");
    }

    /// 값을 기억시킨다: 첫 `get`이 띄운 읽기를 `value`로 끝낸다
    async fn remembered(cache: &Arc<PendingFiles>, reads: &Reads, shared: &Shared, value: u64) {
        assert_eq!(cache.get("s1", shared), None, "처음은 모름");
        started(reads, 1).await;
        reads.finish(0, Some(value));
        settle().await;
        assert_eq!(cache.get("s1", shared), Some(value));
    }

    #[tokio::test(start_paused = true)]
    async fn 기억한_값은_5초_동안_다시_읽지_않는다() {
        let (cache, reads, shared) = world();
        remembered(&cache, &reads, &shared, 1).await;
        tokio::time::advance(Duration::from_secs(4)).await;
        assert_eq!(cache.get("s1", &shared), Some(1));
        started(&reads, 1).await;
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(cache.get("s1", &shared), Some(1), "낡아도 새 값이 올 때까지는 기억한 값을 낸다");
        started(&reads, 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn invalidate는_기억을_버려_모름으로_두고_다시_읽는다() {
        let (cache, reads, shared) = world();
        remembered(&cache, &reads, &shared, 1).await;
        cache.invalidate("s1", &shared);
        assert_eq!(cache.get("s1", &shared), None, "버린 값은 쓰지 않는다");
        started(&reads, 2).await;
        reads.finish(1, Some(0));
        settle().await;
        assert_eq!(cache.get("s1", &shared), Some(0));
    }

    #[tokio::test(start_paused = true)]
    async fn invalidate_앞에_시작한_읽기가_늦게_끝나면_그_값을_버리고_다시_읽는다() {
        let (cache, reads, shared) = world();
        assert_eq!(cache.get("s1", &shared), None);
        started(&reads, 1).await;
        // 읽는 사이 체크포인트가 남았다
        cache.invalidate("s1", &shared);
        started(&reads, 1).await;
        reads.finish(0, Some(1));
        settle().await;
        assert_eq!(cache.get("s1", &shared), None, "바뀌기 전 상태를 읽은 값을 쓰지 않는다");
        started(&reads, 2).await;
        reads.finish(1, Some(0));
        settle().await;
        assert_eq!(cache.get("s1", &shared), Some(0));
    }

    #[tokio::test(start_paused = true)]
    async fn invalidate는_기억이_없으면_아무것도_읽지_않는다() {
        let (cache, reads, shared) = world();
        cache.invalidate("s1", &shared);
        started(&reads, 0).await;
    }

    #[tokio::test(start_paused = true)]
    async fn refresh는_그_뒤에_시작한_읽기가_끝날_때까지_기다린다() {
        let (cache, reads, shared) = world();
        remembered(&cache, &reads, &shared, 1).await;
        let task = tokio::spawn({
            let (cache, shared) = (cache.clone(), shared.clone());
            async move { cache.refresh("s1", &shared).await }
        });
        started(&reads, 2).await;
        assert!(!task.is_finished(), "새 값이 오기 전에는 풀리지 않는다");
        reads.finish(1, Some(0));
        task.await.unwrap();
        assert_eq!(cache.get("s1", &shared), Some(0), "풀렸을 때는 새로 읽은 값이 있다");
    }

    #[tokio::test(start_paused = true)]
    async fn refresh는_돌던_옛_읽기가_끝나도_풀리지_않고_다시_읽은_값을_기다린다() {
        let (cache, reads, shared) = world();
        assert_eq!(cache.get("s1", &shared), None);
        started(&reads, 1).await;
        let task = tokio::spawn({
            let (cache, shared) = (cache.clone(), shared.clone());
            async move { cache.refresh("s1", &shared).await }
        });
        settle().await;
        reads.finish(0, Some(1));
        started(&reads, 2).await;
        assert!(!task.is_finished(), "옛 세대의 읽기는 기다리는 쪽을 풀지 않는다");
        assert_eq!(cache.get("s1", &shared), None);
        reads.finish(1, Some(0));
        task.await.unwrap();
        assert_eq!(cache.get("s1", &shared), Some(0));
    }

    #[tokio::test(start_paused = true)]
    async fn refresh는_읽기가_끝나지_않아도_2초_뒤에_모름인_채로_풀린다() {
        let (cache, reads, shared) = world();
        remembered(&cache, &reads, &shared, 1).await;
        let at = tokio::time::Instant::now();
        // 상한이 없으면 이 시험이 멈추지 않게 바깥에 더 큰 상한을 둔다
        tokio::time::timeout(Duration::from_secs(60), cache.refresh("s1", &shared)).await.expect("상한 뒤에도 풀리지 않았다");
        let waited = at.elapsed();
        assert!(waited >= REFRESH_TIMEOUT && waited < REFRESH_TIMEOUT + Duration::from_millis(500), "{waited:?}");
        assert_eq!(REFRESH_TIMEOUT, Duration::from_secs(2), "Node `PENDING_COUNT_REFRESH_TIMEOUT_MS`와 같다");
        assert_eq!(cache.get("s1", &shared), None, "값은 모름이다");
        started(&reads, 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn refresh는_읽지_못해도_풀린다() {
        let (cache, reads, shared) = world();
        remembered(&cache, &reads, &shared, 1).await;
        let task = tokio::spawn({
            let (cache, shared) = (cache.clone(), shared.clone());
            async move { cache.refresh("s1", &shared).await }
        });
        started(&reads, 2).await;
        reads.finish(1, None);
        tokio::time::timeout(Duration::from_millis(100), task).await.expect("읽지 못한 읽기도 기다리는 쪽을 푼다").unwrap();
        assert_eq!(cache.get("s1", &shared), None);
    }

    #[tokio::test(start_paused = true)]
    async fn refresh는_읽기가_패닉해도_풀리고_다음_읽기를_막지_않는다() {
        let (cache, reads, shared) = world();
        remembered(&cache, &reads, &shared, 1).await;
        let task = tokio::spawn({
            let (cache, shared) = (cache.clone(), shared.clone());
            async move { cache.refresh("s1", &shared).await }
        });
        started(&reads, 2).await;
        reads.finish(1, Some(PANIC));
        tokio::time::timeout(Duration::from_millis(100), task).await.expect("패닉한 읽기도 기다리는 쪽을 푼다").unwrap();
        // 패닉한 읽기도 모름으로 끝난 읽기다(5초 동안 쓴다). 차례가 풀렸으므로 그 뒤의 get이 다시 읽는다
        assert_eq!(cache.get("s1", &shared), None);
        started(&reads, 2).await;
        tokio::time::advance(TTL).await;
        assert_eq!(cache.get("s1", &shared), None);
        started(&reads, 3).await;
        reads.finish(2, Some(0));
        settle().await;
        assert_eq!(cache.get("s1", &shared), Some(0));
    }

    #[tokio::test(start_paused = true)]
    async fn refresh는_기억이_없으면_읽지_않고_바로_풀린다() {
        let (cache, reads, shared) = world();
        tokio::time::timeout(Duration::from_millis(1), cache.refresh("s1", &shared)).await.expect("기억이 없으면 기다리지 않는다");
        started(&reads, 0).await;
    }

    #[tokio::test(start_paused = true)]
    async fn 기억을_지울_때도_기다리는_쪽을_푼다() {
        let (cache, _reads, shared) = world();
        let (tx, rx) = oneshot::channel();
        {
            let mut inner = cache.inner();
            let slot = inner.slots.entry("old".to_owned()).or_default();
            slot.asked_at = Some(Instant::now());
            slot.waiters.push(tx);
        }
        tokio::time::advance(TTL * (FORGET_AFTER_TTLS + 1)).await;
        cache.get("s1", &shared);
        assert!(!cache.inner().slots.contains_key("old"), "오래 부르지 않은 기억은 지운다");
        tokio::time::timeout(Duration::from_millis(1), rx).await.expect("기다리는 쪽이 풀리지 않았다").expect("푼다고 알리지 않았다");
    }
}
