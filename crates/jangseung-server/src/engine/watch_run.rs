//! 켠 세션의 ready 뒤 감시: 서비스 로그 따라가기와 5초 사용량·샌드박스 연결 상태(`followLogs`·`watchUsage`·`newSandboxLinkTracker`, `apps/studio/lib/server/sessions.ts`·`lib/sandbox-link.ts`, ⑤e-3c, ADR-272, #1587).
//! 켜기가 `ready`로 끝나 거울에 옮긴 직후 `boot_run`이 시작한다(Node의 `applyStatus` ready 갈래). 파일 감시(`files_changed`)는 `file_watch`가 하고 그 작업도 여기 슬롯이 쥔다(ADR-346).
//!
//! Node와 같은 것
//! - 로그: `docker compose logs --follow --no-color --timestamps --tail 100`(서비스를 좁히지 않는다)의 줄마다 `{type:'log', service, text, at}`. 시작할 때 기록에 있던 줄(서비스·시각·글이 모두 같은 것)은 건너뛴다(그 집합은 시작할 때 한 번만 만든다).
//!   시각이 없는 줄은 지금 시각이고, 시각 글을 읽지 못하면 거기서 끝난다(Node는 `Date`가 던져 구독이 끝난다).
//! - 사용량: 시작하자마자 한 번, 그 뒤 5초마다 `compose ps` → `inspect` → `stats --no-stream`을 읽어(`read_stats`) 스냅샷 `usage`에 `{at, services}`를 쓰고 `{type:'usage', at, services}`를 낸다. `at`은 읽기 **전** 시각이다.
//!   이전 읽기가 끝나지 않았으면 그 주기는 건너뛴다. 읽기마다 샌드박스 연결 상태 판정(`sandbox-link.ts`, 연속 2번)을 거쳐 바뀔 때만 `{type:'sandbox_link', link?}`를 내고 스냅샷 `sandboxLink`를 맞춘다.
//!   시작할 때 앞선 연결 상태가 남아 있으면 지우고 알린다.
//! - 감시의 실패(docker 실패·시간 초과·패닉)는 세션 상태를 바꾸지 않는다. 사용량의 실패는 연결 상태 판정에 들어가고, 로그의 실패는 구독이 끝날 뿐이다.
//!
//! Node와 다른 것(안전한 쪽)
//! - 멈추기·지우기·종료의 취소 신호를 **표 잠금 안에서** 보고 쓴다: 멈춘 세션의 기록과 스냅샷에는 이 감시의 이벤트·값이 늦게 쓰이지 않는다(Node는 읽기가 끝난 뒤 `usage`를 쓸 수 있다).
//! - 감시를 다시 시작하면(`failed` 뒤 다시 켜서 `ready`) 앞 감시를 끊고 새로 시작한다. 연결 상태 판정도 새로 시작한다(Node는 사용량 타이머가 남아 있으면 다시 만들지 않는다).
//! - 시크릿을 가리지 않는다(시크릿 값을 넣어 만든 샌드박스는 켜기 전 거름이 닫는다).
//!
//! 이 Future가 버려지면: 감시는 따로 띄운 작업이다. 취소하면 작업이 끝나고 `docker compose logs --follow` 자식은 버려지면서 죽는다(`kill_on_drop`). 읽기 도중의 `compose ps`·`inspect`·`stats` 자식도 같다.
//! 패닉하면: 작업마다 패닉을 잡아 서버 로그에만 남기고 그 감시만 끝난다(세션 상태·다른 감시는 그대로).
//! 종료 신호가 오면: `LiveBoot::cancel`이 감시의 취소 신호를 올린다(종료 정리·멈추기·지우기가 모두 이 길을 지난다). 이 프로세스가 곧 끝나면 자식은 입력 끝을 만나 스스로 끝난다(Node와 같다).
//!
//! 잠금 순서: 감시 슬롯 잠금 → (놓은 뒤) 표 잠금. 표 잠금을 쥔 채 슬롯 잠금을 잡지 않고, 어느 잠금도 쥔 채 `await`하지 않는다.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jangseung_guard::compose_args::{compose_command_args, compose_logs_args};
use jangseung_guard::docker_format::parse_log_line;
use jangseung_guard::js;
use jangseung_guard::js_json::{self, object, JsValue};
use jangseung_io::container_verify::Cancel;
use jangseung_io::log_stream::run_command_log_stream;
use jangseung_io::snapshot_io::{read_stats, StatsInput, StatsOutcome};
use jangseung_io::up_loop::ComposeRef;
use tokio::task::JoinHandle;

use super::boot_run::{log_time_iso, LiveBoot};
use super::cleanup::iso_now;
use super::create_run::CatchPanic;
use super::serve::{locked, Shared};

/// 로그를 따라갈 때 처음 읽는 줄 수(`followLogs(session, 100)`)
const FOLLOW_TAIL: &str = "100";
/// 멈출 때 작업이 끝나기를 기다리는 상한. 넘으면 작업을 버린다(자식은 버려지면서 죽는다)
const STOP_WAIT: Duration = Duration::from_secs(5);
/// 사용량 읽기 주기(`USAGE_INTERVAL_MS`)
pub const USAGE_INTERVAL: Duration = Duration::from_secs(5);

// ───────────────────────── 샌드박스 연결 상태(`sandbox-link.ts`) ─────────────────────────

/// 한 번의 실패나 빈 목록으로 상태를 바꾸지 않는다(`SANDBOX_LINK_THRESHOLD`)
const LINK_THRESHOLD: u32 = 2;
const MAX_REASON_LENGTH: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Link {
    /// `unreachable` 또는 `missing`
    state: &'static str,
    since: String,
    reason: String,
}

impl Link {
    fn to_value(&self) -> JsValue {
        object(vec![("state", Some(JsValue::str(self.state))), ("since", Some(JsValue::str(self.since.clone()))), ("reason", Some(JsValue::str(self.reason.clone())))])
    }
}

/// 사용량 읽기 한 번의 결과: 읽었으면 컨테이너 수, 못 읽었으면 사유
#[derive(Debug, Clone)]
pub(super) enum Probe {
    Ok { containers: usize },
    Failed { reason: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct LinkTracker {
    failures: u32,
    empties: u32,
    since: Option<String>,
    pub(super) link: Option<Link>,
}

/// `advanceSandboxLink`. `ready`는 세션이 "준비됨"인지: 기동 중이거나 멈춘 세션에서 컨테이너가 없는 것은 정상이라 빈 목록을 문제로 세지 않는다
pub(super) fn advance(tracker: &LinkTracker, probe: &Probe, now: &str, ready: bool) -> LinkTracker {
    match probe {
        Probe::Failed { reason } => {
            let failures = tracker.failures + 1;
            let since = match &tracker.since {
                Some(since) if tracker.failures > 0 => since.clone(),
                _ => now.to_owned(),
            };
            let first_line = js::trim(reason).split('\n').next().unwrap_or("");
            let reason = truncate_utf16(first_line, MAX_REASON_LENGTH);
            let reason = if reason.is_empty() { "도커가 응답하지 않습니다".to_owned() } else { reason };
            let link = if failures >= LINK_THRESHOLD { Some(Link { state: "unreachable", since: since.clone(), reason }) } else { tracker.link.clone() };
            LinkTracker { failures, empties: 0, since: Some(since), link }
        }
        Probe::Ok { containers: 0 } if ready => {
            let empties = tracker.empties + 1;
            let since = match &tracker.since {
                Some(since) if tracker.empties > 0 => since.clone(),
                _ => now.to_owned(),
            };
            let link = if empties >= LINK_THRESHOLD {
                Some(Link { state: "missing", since: since.clone(), reason: "이 세션의 컨테이너가 하나도 없습니다".to_owned() })
            } else {
                tracker.link.clone().filter(|link| link.state == "missing")
            };
            LinkTracker { failures: 0, empties, since: Some(since), link }
        }
        // 컨테이너가 보이거나, 준비됨이 아닌 세션이다: 문제없음으로 되돌린다
        Probe::Ok { .. } => LinkTracker::default(),
    }
}

/// `String.prototype.slice(0, n)`(UTF-16 코드 단위). 쌍을 이루는 글자의 가운데에서 자르게 되면 그 글자는 빼고 자른다
fn truncate_utf16(text: &str, limit: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for ch in text.chars() {
        used += ch.len_utf16();
        if used > limit {
            break;
        }
        out.push(ch);
    }
    out
}

// ───────────────────────── 감시를 쥐는 곳 ─────────────────────────

struct Task {
    cancel: Arc<Cancel>,
    handle: JoinHandle<()>,
}

#[derive(Default)]
struct Slots {
    logs: Option<Task>,
    usage: Option<Task>,
    /// 파일 감시(`session.fileWatcher`, ADR-346)
    files: Option<Task>,
}

/// 세션마다 하나. 로그 따라가기(`session.logFollower`)와 사용량 타이머(`session.usageTimer`), 파일 감시(`session.fileWatcher`)를 쥔다
#[derive(Default)]
pub struct Watchers {
    slots: Mutex<Slots>,
}

/// 감시가 쓰는 값(켜기가 끝날 때 한 번 모은다)
pub(super) struct WatchCtx {
    pub shared: Shared,
    pub id: String,
    pub boot: Arc<LiveBoot>,
    pub compose: ComposeRef,
    pub override_path: String,
    pub managed: Vec<String>,
    pub stats_timeout_ms: f64,
    pub usage_interval: Duration,
    /// 시험용: 두 감시가 첫 걸음에서 패닉한다
    pub panic: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Watchers {
    /// 감시를 시작한다(`followLogs` + `watchUsage`). 앞 감시가 있으면 끊는다. 이미 취소됐으면(멈추기·지우기·종료가 먼저였다) 아무것도 하지 않는다.
    /// 취소 신호를 슬롯 잠금 안에서 본다: `LiveBoot::cancel`은 신호를 올린 **뒤** 같은 잠금으로 감시를 끊으므로, 시작은 그 앞에서 끝나 끊기거나 신호를 보고 하지 않는다
    pub(super) fn start(&self, ctx: WatchCtx) -> bool {
        let ctx = Arc::new(ctx);
        let mut slots = lock(&self.slots);
        if ctx.boot.is_cancelled() {
            return false;
        }
        for old in [slots.logs.take(), slots.usage.take()].into_iter().flatten() {
            old.cancel.cancel();
        }
        let (logs_cancel, usage_cancel) = (Arc::new(Cancel::default()), Arc::new(Cancel::default()));
        let logs = {
            let (ctx, cancel) = (ctx.clone(), logs_cancel.clone());
            tokio::spawn(async move {
                if CatchPanic::new(follow_logs(ctx.clone(), cancel)).await.is_err() {
                    eprintln!("[b-studio] 세션 {}의 로그 따라가기가 비정상으로 끝났습니다(패닉). 세션 상태는 그대로입니다", ctx.id);
                }
            })
        };
        let usage = {
            let (ctx, cancel) = (ctx.clone(), usage_cancel.clone());
            tokio::spawn(async move {
                if CatchPanic::new(watch_usage(ctx.clone(), cancel)).await.is_err() {
                    eprintln!("[b-studio] 세션 {}의 사용량 감시가 비정상으로 끝났습니다(패닉). 세션 상태는 그대로입니다", ctx.id);
                }
            })
        };
        slots.logs = Some(Task { cancel: logs_cancel, handle: logs });
        slots.usage = Some(Task { cancel: usage_cancel, handle: usage });
        true
    }

    /// 세 감시에 취소 신호를 올린다(기다리지 않는다). `LiveBoot::cancel`이 부른다
    pub(super) fn cancel_all(&self) {
        let slots = lock(&self.slots);
        for task in [&slots.logs, &slots.usage, &slots.files].into_iter().flatten() {
            task.cancel.cancel();
        }
    }

    /// 파일 감시를 시작한다(`watchFiles`). `seen`은 시작 전에 훑은 지금 모습이다. 살아 있는 파일 감시가 있으면 새로 만들지 않는다(`if (session.fileWatcher) return`).
    /// 이미 취소됐으면(멈추기·지우기·종료가 먼저였다) 시작하지 않는다. 취소 신호를 슬롯 잠금 안에서 보는 까닭은 `start`와 같다. 시작했으면 `true`
    pub(super) fn start_files(&self, ctx: super::file_watch::FileWatchCtx, seen: super::file_watch::Tree) -> bool {
        let ctx = Arc::new(ctx);
        let mut slots = lock(&self.slots);
        if ctx.boot.is_cancelled() {
            return false;
        }
        if slots.files.as_ref().is_some_and(|task| !task.handle.is_finished() && !task.cancel.is_cancelled()) {
            return false;
        }
        if let Some(old) = slots.files.take() {
            old.cancel.cancel();
        }
        let cancel = Arc::new(Cancel::default());
        let handle = {
            let (ctx, cancel) = (ctx.clone(), cancel.clone());
            tokio::spawn(async move {
                if CatchPanic::new(super::file_watch::watch_files(ctx.clone(), cancel, seen)).await.is_err() {
                    eprintln!("[b-studio] 세션 {}의 파일 감시가 비정상으로 끝났습니다(패닉). 세션 상태는 그대로입니다", ctx.id);
                }
            })
        };
        slots.files = Some(Task { cancel, handle });
        true
    }

    /// `session.fileWatcher?.close()`: 파일 감시를 끊고 끝나기를 기다린다. 묶던 알림은 버린다
    pub(super) async fn stop_files(&self) {
        let task = lock(&self.slots).files.take();
        finish(task).await;
    }

    /// 시험용: 파일 감시가 지금 살아 있는가
    pub(super) fn files_running(&self) -> bool {
        lock(&self.slots).files.as_ref().is_some_and(|task| !task.handle.is_finished())
    }

    /// `session.logFollower?.abort()`: 로그 따라가기를 끊고 끝나기를 기다린다
    pub(super) async fn stop_logs(&self) {
        let task = lock(&self.slots).logs.take();
        finish(task).await;
    }

    /// `clearInterval(session.usageTimer)`: 사용량 타이머를 끊고 끝나기를 기다린다
    pub(super) async fn stop_usage(&self) {
        let task = lock(&self.slots).usage.take();
        finish(task).await;
    }

    /// 시험용: 지금 감시가 살아 있는가(로그, 사용량)
    pub(super) fn running(&self) -> (bool, bool) {
        let slots = lock(&self.slots);
        (slots.logs.as_ref().is_some_and(|task| !task.handle.is_finished()), slots.usage.as_ref().is_some_and(|task| !task.handle.is_finished()))
    }
}

async fn finish(task: Option<Task>) {
    let Some(mut task) = task else { return };
    task.cancel.cancel();
    if tokio::time::timeout(STOP_WAIT, &mut task.handle).await.is_err() {
        // 끝나지 않는 작업은 버린다(안의 자식은 버려지면서 죽는다)
        task.handle.abort();
    }
}

// ───────────────────────── 공통 ─────────────────────────

impl WatchCtx {
    /// 이 감시가 멈춰야 하는가: 세션 전체의 취소(멈추기·지우기·종료)이거나 이 감시만의 취소(다시 시작·멈추기 단계)
    fn silent(&self, cancel: &Cancel) -> bool {
        self.boot.is_cancelled() || cancel.is_cancelled()
    }

    async fn stopped(&self, cancel: &Cancel) {
        cancel.cancelled().await;
    }

    /// 표에 이벤트를 낸다. 취소 신호를 표 잠금 안에서 본다(멈추기의 `mark_services_stopped`는 신호를 올린 뒤 이 잠금을 잡으므로, 신호를 못 본 이벤트는 그 앞에서 끝나 거기서 덮인다)
    fn emit(&self, cancel: &Cancel, event: &JsValue) {
        let mut table = locked(&self.shared);
        if self.silent(cancel) {
            return;
        }
        if let Some(entry) = table.entry_mut(&self.id) {
            if let Err(reason) = entry.emit_event(event, iso_now()) {
                eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
            }
        }
    }
}

// ───────────────────────── 로그 따라가기 ─────────────────────────

/// 기록에 있는 로그 줄의 키(`service at text`). `skipAlreadySeen`
pub(super) fn seen_logs(shared: &Shared, id: &str) -> HashSet<String> {
    let table = locked(shared);
    table
        .get(id)
        .map(|entry| {
            entry
                .record()
                .logs()
                .iter()
                .filter_map(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .filter(|event| event["type"] == "log")
                .map(|event| format!("{} {} {}", event["service"].as_str().unwrap_or(""), event["at"].as_str().unwrap_or(""), event["text"].as_str().unwrap_or("")))
                .collect()
        })
        .unwrap_or_default()
}

async fn follow_logs(ctx: Arc<WatchCtx>, cancel: Arc<Cancel>) {
    if ctx.panic {
        panic!("시험이 시킨 패닉: 로그 따라가기");
    }
    let seen = seen_logs(&ctx.shared, &ctx.id);
    let args = compose_command_args(&ctx.id_sandbox(), &ctx.compose.project_root, &ctx.compose.compose_path, &ctx.override_path, &compose_logs_args(&[], true, FOLLOW_TAIL));
    let (mut stream, pump) = run_command_log_stream(&ctx.compose.docker_bin, &args, ctx.compose.env.as_deref(), None);
    let read = async {
        while let Some(raw) = stream.next_line().await {
            let Some(line) = parse_log_line(&raw) else { continue };
            let (Some(service), Some(text)) = (line.prop("service").and_then(JsValue::as_str), line.prop("text").and_then(JsValue::as_str)) else { continue };
            let at = match line.prop("at") {
                Some(JsValue::Str(at)) => match log_time_iso(at) {
                    Some(at) => at,
                    // Node는 `new Date(at).toISOString()`이 던져 구독이 끝난다
                    None => return,
                },
                _ => iso_now(),
            };
            if ctx.silent(&cancel) {
                return;
            }
            if seen.contains(&format!("{service} {at} {text}")) {
                continue;
            }
            let event = object(vec![("type", Some(JsValue::str("log"))), ("service", Some(JsValue::str(service))), ("text", Some(JsValue::str(text))), ("at", Some(JsValue::Str(at)))]);
            ctx.emit(&cancel, &event);
        }
    };
    // 취소되면 두 Future를 버린다(자식 프로세스는 버려질 때 죽는다). 줄이 끝나면(EOF·docker 실패) 구독이 끝날 뿐이다.
    // 읽기가 먼저 끝나면(시각을 읽지 못함) 펌프도 버려 `logs --follow` 자식을 남기지 않는다. 펌프가 먼저 끝나면 남은 줄을 다 읽는다
    let both = async {
        tokio::pin!(pump);
        tokio::pin!(read);
        tokio::select! {
            biased;
            _ = &mut read => {}
            _ = &mut pump => read.await,
        }
    };
    tokio::select! {
        _ = both => {}
        _ = ctx.stopped(&cancel) => {}
    }
}

impl WatchCtx {
    fn id_sandbox(&self) -> String {
        self.boot.base().id.clone()
    }
}

// ───────────────────────── 사용량 ─────────────────────────

/// JS 숫자를 글로 쓴 모양(`15000 / 1000` → `15`)
fn js_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

async fn watch_usage(ctx: Arc<WatchCtx>, cancel: Arc<Cancel>) {
    if ctx.panic {
        panic!("시험이 시킨 패닉: 사용량 감시");
    }
    // 새로 재기 시작한다. 앞선 샌드박스에서 남은 연결 상태를 들고 가지 않는다
    {
        let mut table = locked(&ctx.shared);
        if !ctx.silent(&cancel) {
            if let Some(entry) = table.entry_mut(&ctx.id) {
                let had = entry.snapshot().prop("sandboxLink").is_some_and(JsValue::truthy);
                if had {
                    if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
                        snapshot.remove("sandboxLink");
                    }
                    let event = object(vec![("type", Some(JsValue::str("sandbox_link")))]);
                    if let Err(reason) = entry.emit_event(&event, iso_now()) {
                        eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", ctx.id);
                    }
                }
            }
        }
    }
    let mut tracker = LinkTracker::default();
    // 이전 읽기가 끝나지 않았으면 그 주기는 건너뛴다(`measuring`): 읽기를 이 루프 안에서 기다리고, 놓친 주기는 몰아서 하지 않는다
    let mut ticker = tokio::time::interval(ctx.usage_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = ctx.stopped(&cancel) => return,
            _ = ticker.tick() => {}
        }
        if ctx.silent(&cancel) {
            return;
        }
        // `{ at: new Date().toISOString(), services: await stats() }`: 시각은 읽기 전이다
        let at = iso_now();
        let input = StatsInput { compose: ctx.compose.clone(), override_path: ctx.override_path.clone(), managed: ctx.managed.clone(), edge_service: jangseung_guard::edge_config::EDGE_SERVICE.to_owned(), timeout_ms: ctx.stats_timeout_ms };
        let outcome = tokio::select! {
            outcome = read_stats(&input) => outcome,
            _ = ctx.stopped(&cancel) => return,
        };
        match read_result(outcome, ctx.stats_timeout_ms) {
            Ok(services) => {
                let containers = match &services {
                    JsValue::Arr(items) => items.len(),
                    _ => 0,
                };
                let usage = object(vec![("at", Some(JsValue::Str(at.clone()))), ("services", Some(services.clone()))]);
                let event = object(vec![("type", Some(JsValue::str("usage"))), ("at", Some(JsValue::Str(at))), ("services", Some(services))]);
                observe_ok(&ctx, &cancel, &mut tracker, usage, &event, containers);
            }
            Err(reason) => observe_failed(&ctx, &cancel, &mut tracker, reason),
        }
    }
}

/// `stats()`의 결과를 값이나 사유로: 던진 오류의 `detail ?? message`(`SandboxError`)나 `message`(그 밖의 오류)
fn read_result(outcome: StatsOutcome, timeout_ms: f64) -> Result<JsValue, String> {
    let unanswered = format!("도커가 {}초 안에 응답하지 않았습니다", js_number(timeout_ms / 1000.0));
    match outcome {
        StatsOutcome::Done(json) => js_json::parse_native(&json),
        StatsOutcome::ListFailed { timed_out, stderr } | StatsOutcome::InspectFailed { timed_out, stderr } => Err(if timed_out { unanswered } else { stderr }),
        StatsOutcome::TimedOut => Err(unanswered),
        StatsOutcome::Parse(message) => Err(message),
    }
}

/// 읽었다: 스냅샷 `usage`와 이벤트, 연결 상태. 취소됐으면 아무것도 쓰지 않는다
fn observe_ok(ctx: &WatchCtx, cancel: &Cancel, tracker: &mut LinkTracker, usage: JsValue, event: &JsValue, containers: usize) {
    let mut table = locked(&ctx.shared);
    if ctx.silent(cancel) {
        return;
    }
    let Some(entry) = table.entry_mut(&ctx.id) else { return };
    if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
        snapshot.set("usage", usage);
    }
    if let Err(reason) = entry.emit_event(event, iso_now()) {
        eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", ctx.id);
    }
    observe(&ctx.id, entry, tracker, &Probe::Ok { containers });
}

/// 못 읽었다: 한 번으로는 상태를 바꾸지 않는다(재시작 중이면 컨테이너가 잠깐 없을 수 있다)
fn observe_failed(ctx: &WatchCtx, cancel: &Cancel, tracker: &mut LinkTracker, reason: String) {
    let mut table = locked(&ctx.shared);
    if ctx.silent(cancel) {
        return;
    }
    let Some(entry) = table.entry_mut(&ctx.id) else { return };
    observe(&ctx.id, entry, tracker, &Probe::Failed { reason });
}

fn observe(id: &str, entry: &mut super::table::Entry, tracker: &mut LinkTracker, probe: &Probe) {
    let ready = entry.view().and_then(|view| view.status()).and_then(JsValue::as_str) == Some("ready");
    let before = tracker.link.clone();
    *tracker = advance(tracker, probe, &iso_now(), ready);
    if before == tracker.link {
        return;
    }
    if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
        match &tracker.link {
            Some(link) => snapshot.set("sandboxLink", link.to_value()),
            None => snapshot.remove("sandboxLink"),
        }
    }
    let event = object(vec![("type", Some(JsValue::str("sandbox_link"))), ("link", tracker.link.as_ref().map(Link::to_value))]);
    if let Err(reason) = entry.emit_event(&event, iso_now()) {
        eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {id}: {reason}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fail(reason: &str) -> Probe {
        Probe::Failed { reason: reason.to_owned() }
    }

    #[test]
    fn 연속_두_번_실패해야_닿지_않음으로_바뀌고_첫_줄만_쓴다() {
        let first = advance(&LinkTracker::default(), &fail("소켓이 끊겼습니다\n둘째 줄"), "t1", true);
        assert_eq!(first.link, None);
        let second = advance(&first, &fail("소켓이 끊겼습니다\n둘째 줄"), "t2", true);
        let link = second.link.expect("두 번째 실패에서 바뀐다");
        assert_eq!((link.state, link.since.as_str(), link.reason.as_str()), ("unreachable", "t1", "소켓이 끊겼습니다"));
    }

    #[test]
    fn 빈_사유는_기본_글이고_200자_넘는_글은_자른다() {
        let tracker = advance(&advance(&LinkTracker::default(), &fail("  "), "a", true), &fail(&"가".repeat(300)), "b", true);
        // 두 번째 실패의 사유가 쓰인다
        assert_eq!(tracker.link.as_ref().map(|link| link.reason.chars().count()), Some(200));
        let empty = advance(&advance(&LinkTracker::default(), &fail(""), "a", true), &fail(""), "b", true);
        assert_eq!(empty.link.map(|link| link.reason), Some("도커가 응답하지 않습니다".to_owned()));
    }

    #[test]
    fn 준비됨이_아니면_빈_목록을_문제로_세지_않고_컨테이너가_보이면_되돌린다() {
        let empty = Probe::Ok { containers: 0 };
        let mut tracker = LinkTracker::default();
        for _ in 0..3 {
            tracker = advance(&tracker, &empty, "t", false);
        }
        assert_eq!(tracker, LinkTracker::default());
        let once = advance(&LinkTracker::default(), &empty, "t1", true);
        assert_eq!(once.link, None);
        let twice = advance(&once, &empty, "t2", true);
        assert_eq!(twice.link.as_ref().map(|link| (link.state, link.since.as_str())), Some(("missing", "t1")));
        let back = advance(&twice, &Probe::Ok { containers: 2 }, "t3", true);
        assert_eq!(back, LinkTracker::default());
    }

    #[test]
    fn 실패_사이에_성공이_끼면_다시_센다() {
        let one = advance(&LinkTracker::default(), &fail("x"), "t1", true);
        let ok = advance(&one, &Probe::Ok { containers: 1 }, "t2", true);
        let again = advance(&ok, &fail("x"), "t3", true);
        assert_eq!(again.link, None);
        assert_eq!(again.since.as_deref(), Some("t3"));
    }

    #[test]
    fn 시간_초과_글의_초는_js_숫자_모양이다() {
        assert_eq!(js_number(15.0), "15");
        assert_eq!(js_number(1.5), "1.5");
        assert_eq!(js_number(0.05), "0.05");
    }
}
