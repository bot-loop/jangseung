//! 이 프로세스가 만든 살아 있는 세션을 멈춘다(`stopSession`, `apps/studio/lib/server/sessions.ts`, ⑤e-3a, ADR-266, #1563). 라우트는 `mutate::stop`(`DELETE /api/sessions/:id`)이고 지우기의 "failed면 먼저 멈춤"도 여기를 부른다.
//!
//! 순서(Node와 같다): 멈추기 시작(`begin_stop`: 이미 멈췄으면 그대로 스냅샷, 다른 호출이 멈추는 중이면 그 끝을 기다림) → 켜기 취소 신호(`session.stop.abort()`) →
//! `allowCheckChangesNext` 지움 → 수명 코어 `run_stop`의 단계 순서(`STOP_STEPS`, 마지막에 저장) → 스냅샷.
//!
//! **단계마다 이 엔진에 대상이 있는가**(없는 단계는 빈 단계다. 근거는 코드에서 찾은 것이고 아래 `NO_TARGET`의 주석에 적었다):
//! - 실제로 한다: `clear_violation`(담아 둔 위반 비우기)·`clear_terminal_attention`(Notification 훅이 세운 사람 기다림 표시 지우기, #1816)·`settle_terminal_run`(열린 터미널 실행 닫기, H6e-3, ADR-330)·`abort_log_follower`·`clear_usage_timer`(ready 뒤 감시를 끊고 끝나기를 기다린다, ADR-272)·`close_file_watcher`(파일 감시를 끊고 끝나기를 기다린다, 묶던 알림은 버린다, ADR-346), `dispose_terminal`(열린 터미널을 닫고 표에서 지움(`TerminalCore::dispose_checked`) + 세션 터미널 방식의 백엔드 하나가 남긴 컨테이너·관문 설정을 지움, 열린 적이 없어도 늘 부른다), `close_gateway`(그 세션의 관문 서버 닫기, ADR-279), `destroy_sandbox`(compose down → 이미지 → 작업 폴더 → 복사본),
//!   `mark_services_stopped`, `apply_status`(상태 거울과 `status` 이벤트, 점유 거울), `clear_sandbox_link`, `flush_persist`.
//! - 빈 단계: 정체 감시(다음 회차에 스스로 끝난다)·미리보기 프록시(이 엔진이 만들지 않는다).
//!
//! 이 Future가 버려지면: 멈추기는 따로 띄운 작업이라 요청이 끊겨도 끝까지 돈다(`begin_stop`이 `Started`를 돌려준 뒤에는 `await` 없이 작업을 띄운다: 멈추는 중으로 남지 않는다).
//! 패닉하면: 단계마다 패닉을 잡아 그 단계의 실패로 센다. 던지는 단계면 멈추기가 그 오류로 끝나고(코어가 "멈추는 중"을 풀어 다시 멈출 수 있다) 삼키는 단계면 이어 간다.
//! 종료 신호가 오면: `shutdown`이 `stopped`가 아닌 세션을 치운다. 멈추는 중이던 세션은 상태가 아직 `stopped`가 아니라 같이 치워진다(같은 `compose down`이 두 번 불려도 같다).
//!
//! **켜는 중 멈추기**: 멈추기는 켜기 작업이 끝나기를 먼저 기다리지 않는다(Node도 취소만 하고 기다리지 않는다). 상태는 코어가 정한다: `begin_stop`이 세대를 올려 켜기의 늦은 결과가
//! 상태를 바꾸지 않고, 켜기 작업의 알림(서비스·부팅 네트워크·로그)도 취소 신호를 보면 거울에 쓰지 않는다(`boot_run`의 `silent`). `destroy_sandbox` 단계만 **켜기 작업이 취소를 듣고 끝나기를
//! 최대 `boot_grace`(기본 15초) 기다린 뒤** 내린다: 켜기가 `up`을 도는 사이에 `down`을 하면 `up`이 컨테이너를 다시 만들 수 있어서다. 기다림이 끝나도록 켜기가 끝나지 않으면(#1545의 취소를 듣지 않는
//! docker 호출이 멈춰 있음) 기다리지 않고 내리고, 그 켜기가 끝난 뒤 **한 번 더 내린다**(따로 띄운 작업. 멈춘 호출이 풀리지 않으면 이 작업만 남고 멈추기 응답은 늦지 않는다).
//! 내리는 호출과 터미널 정리는 각각 `destroy_limit`(기본 5분) 안에 끝나야 한다: 넘으면 자식을 죽이고 그 단계는 실패로 센다(삼키는 단계라 멈추기는 계속된다, Node와 같다). 멈추기 전체의 상한은
//! `boot_grace + 2 * destroy_limit`이다(영원히 기다리는 길이 없다). Node에는 이 상한이 없다.
//!
//! 막는 쪽/여는 쪽: 이 모듈이 지우는 것(컨테이너·이미지·작업 폴더·복사본·관문 설정)은 모두 거부 목록처럼 동작한다. 지우는 함수가 샌드박스 id의 꼴(`is_sandbox_id`)을 스스로 다시 확인하고,
//! 작업 폴더 이름이 `b-studio-<6자>`가 아니면 지우지 않으며, 링크는 링크 자리만 지운다(`jangseung_io::lifecycle_io::destroy_sandbox`, `cleanup`). 이 모듈은 `remove_dir_all`을 부르지 않는다.
//! 설정을 읽지 못하거나(상대 경로·홈을 모름) 터미널 방식을 모르면(`JANGSEUNG_TERMINAL` 오타) **아무것도 바꾸기 전에** 모른다(501)로 닫는다.
//!
//! 잠금 순서: 표 전체의 잠금(`locked(shared)`)은 짧게만 든다(파일·docker 일을 하는 동안 들지 않는다). 저장은 `LiveBoot`의 `persist_lock` → 표 잠금 순서다(`persist_now`). 표 잠금을 쥔 채 다른 잠금을 기다리지 않는다.
//! 켜기 작업이 쥔 샌드박스 잠금(`created`)은 잡지 않는다(내리는 값은 `LiveBoot::base`가 따로 쥐고 있고 켜는 동안 바뀌지 않는다).

use std::sync::Arc;
use std::time::Duration;

use jangseung_guard::js_json::{object, JsValue};
use jangseung_io::lifecycle_io::DestroyOutcome;
use jangseung_session::status::BeginStop;
use jangseung_session::store::TempName;

use super::boot_run::{mirror_status, service_mut, LiveBoot};
use super::cleanup::{iso_now, remove_container_backend, remove_host_backend, CleanupConfig, TerminalMode};
use super::create_run::CatchPanic;
use super::sandbox_create::{destroy_created, SandboxConfig};
use super::serve::{locked, EngineApp, Shared};
use super::terminal_core::{BoxFut, OpenOptions, PtyHandle, TerminalBackend, TerminalTarget};

/// 멈추기의 기다림 상한(기본값은 위 설명). 시험이 줄인다
#[derive(Debug, Clone, Copy)]
pub struct StopLimits {
    /// `destroy_sandbox` 앞에서 켜기 작업이 취소를 듣고 끝나기를 기다리는 시간
    pub boot_grace: Duration,
    /// 내리는 호출 하나(`destroy_sandbox`, `dispose_terminal`)의 시간 상한
    pub destroy_limit: Duration,
}

impl Default for StopLimits {
    fn default() -> Self {
        StopLimits { boot_grace: Duration::from_secs(15), destroy_limit: Duration::from_secs(300) }
    }
}

/// 멈추기의 결과
#[derive(Debug)]
pub(super) enum StopResult {
    /// 멈췄다(이미 멈춘 세션 포함). 응답 본문은 `JSON.stringify(session.snapshot)`
    Snapshot(String),
    /// Node가 이 상태와 글로 거절한다
    Failed { status: u16, message: String },
    /// Node와 같게 한다고 확신할 수 없다. 아무것도 바꾸지 않았다
    Unknown(String),
    /// 표에 없거나 이 엔진이 켜기 값을 쥔 살아 있는 세션이 아니다
    NotLive,
}

/// 빈 단계로 두는 단계들. 대상을 이 엔진이 만들지 않거나 대상이 스스로 끝난다는 근거:
/// - `stop_stall_watch`: 정체 감시(T7a, #1933)는 회차마다 세션이 멈췄거나 다른 켜기로 바뀌었는지(`still_current`) 보고 다음 회차에 스스로 끝난다. 멈출 손잡이를 따로 두지 않았다.
/// - (`close_file_watcher`는 빈 단계가 아니다: ADR-346이 파일 감시를 옮겨 실제 정리로 바꿨다. `abort_log_follower`·`clear_usage_timer`는 ADR-272가 바꿨다(`watch_run`))
/// - (`close_gateway`는 빈 단계가 아니다: ADR-279가 `SessionGateways::close`를 이었다. 관문을 띄우는 길은 아직 없어 지금은 닫을 것이 없지만, 닫는 쪽은 먼저 잇는다)
/// - `close_preview_proxies`: 미리보기 프록시는 요청이 열고, 이 엔진은 미리보기 관문을 열지 않는다(`create_run`이 그 설정을 거른다).
/// - (`clear_violation`·`settle_terminal_run`은 빈 단계가 아니다: ADR-330이 채웠다. 터미널 실행은 요청 훅(H3)이 열고 위반은 감시(H6e)가 담는다. 이전 이 목록은 "이 엔진이 터미널 실행을 만들지 않는다"를 근거로 둘을 비웠다)
const NO_TARGET: [&str; 2] = ["stop_stall_watch", "close_preview_proxies"];
/// 실제로 하는 단계들(수명 코어의 단계 이름과 같다). `step`의 분기와 같아야 한다(아래 시험이 코어의 단계와 맞춰 본다)
#[cfg(test)]
const DONE_HERE: [&str; 12] = ["clear_violation", "clear_terminal_attention", "settle_terminal_run", "abort_log_follower", "clear_usage_timer", "close_file_watcher", "dispose_terminal", "close_gateway", "destroy_sandbox", "mark_services_stopped", "apply_status", "clear_sandbox_link"];

struct StopCtx {
    /// 터미널·관문 표를 쥔다(`terminals`·`gateways`). 멈추는 동안만 사는 값이라 순환이 없다
    app: Arc<EngineApp>,
    shared: Shared,
    id: String,
    boot: Arc<LiveBoot>,
    config: SandboxConfig,
    limits: StopLimits,
    /// 시험용: 이 단계에서 패닉한다
    panic_step: Option<&'static str>,
    /// 한 번 더 내리기를 맡긴 샌드박스 목록(`EngineApp::pending_down`)
    pending: Arc<std::sync::Mutex<Vec<(u64, String, String)>>>,
}

impl StopCtx {
    async fn step(self: &Arc<Self>, name: &'static str) -> Result<(), String> {
        if self.panic_step == Some(name) {
            panic!("시험이 시킨 패닉: 멈추기 {name}");
        }
        match name {
            _ if NO_TARGET.contains(&name) => Ok(()),
            "clear_violation" => {
                // 감시가 담아 둔 위반은 세션이 멈추면 지운다(담을 다음 실행이 없다)
                self.boot.clear_pending_violation();
                Ok(())
            }
            "clear_terminal_attention" => {
                // 사람을 기다린다는 표시는 Notification 훅이 세운다(#1816). 열린 실행 없이도 설 수 있어 멈출 때 따로 지운다(없으면 아무것도 하지 않는다)
                super::terminal_hooks::clear_terminal_attention(&self.shared, &self.id);
                Ok(())
            }
            "settle_terminal_run" => self.settle_terminal_run().await,
            "abort_log_follower" => {
                self.boot.watchers().stop_logs().await;
                Ok(())
            }
            "clear_usage_timer" => {
                self.boot.watchers().stop_usage().await;
                Ok(())
            }
            "close_file_watcher" => {
                // `session.fileWatcher?.close()`: 묶던 알림은 버리고 감시가 끝나기를 기다린다(ADR-346)
                self.boot.watchers().stop_files().await;
                Ok(())
            }
            "dispose_terminal" => self.dispose_terminal().await,
            "close_gateway" => self.close_gateway().await,
            "destroy_sandbox" => self.destroy_sandbox().await,
            "mark_services_stopped" => self.mark_services_stopped(),
            "apply_status" => self.apply_status(),
            "clear_sandbox_link" => self.clear_sandbox_link(),
            "flush_persist" => self.flush_persist().await,
            other => Err(format!("알 수 없는 멈추기 단계입니다: {other}")),
        }
    }

    /// 터미널에서 연 실행은 기다리는 러너가 없다. 여기서 닫아 두지 않으면 세션에 걸린 채 남는다. `settle(cancelled, "세션을 멈췄습니다.")`(Node와 같은 글).
    /// 열린 실행(`진행`)만 닫는다: 저장 중이거나 취소 중인 실행은 닫는 쪽이 따로 있다(턴 끝 본체·취소). 멈추는 중이라 끝났다는 알림(`run_finished`)은 내지 않는다.
    /// 닫기 호스트를 만들지 못하면(샌드박스 설정을 읽지 못함 등) 로그만 남기고 이어 간다: 여기서 멈추기를 실패시키면 `destroy_sandbox`까지 가지 못해
    /// 설정 오류가 이어지는 동안 세션을 멈출 수 없고 컨테이너가 남는다(#1790 독립 검토). 세션이 멈추므로 남은 실행이 통과로 새지는 않는다
    async fn settle_terminal_run(&self) -> Result<(), String> {
        if self.boot.run_slot().current().is_none() {
            return Ok(());
        }
        let host = match self.app.terminal_close_host(&self.id).await {
            Ok(host) => host,
            Err(error) => {
                eprintln!("[b-studio] 멈추기: 터미널 실행을 닫을 준비를 하지 못해 건너뜁니다: {error}");
                return Ok(());
            }
        };
        let rh = super::close_run::CloseHost::run_host(&host);
        if let Some(run) = rh.runs().open_run(rh.state()) {
            super::close_run::settle_terminal_run(&host, &run, &super::close_run::Settled { status: jangseung_session::outcome::FinishedStatus::Cancelled, summary: "세션을 멈췄습니다.", incomplete: None, unguarded_writes: false }).await;
        }
        Ok(())
    }

    /// `disposeSessionTerminal`: 열고 있는 터미널이 있으면 끝나기를 기다린 뒤 닫고 표에서 지우고(`TerminalCore::dispose`), **터미널을 연 적이 없어도** 지금 방식의 백엔드가 남긴 것을 지운다
    /// (`backend.remove(sandboxId).catch(() => {})`: 실패는 삼킨다). 터미널 방식을 읽지 못하는 경우는 멈추기 전에 걸러 이 단계에는 오지 않는다.
    ///
    /// 던지는 단계(Node의 `dispose_terminal`은 `Throw`)다: 터미널을 닫던 작업이 패닉해 끝나지 못했으면 `Err`로 멈추기가 500으로 끝난다(상태 코어가 "멈추는 중"을 풀어 다시 멈출 수 있다).
    /// 터미널이 없으면 `dispose`는 아무것도 하지 않고 곧 돌아온다(여러 번·동시에 불려도 같다). 컨테이너·관문 설정을 지우는 일은 닫은 **뒤에** 상한 안에서 한다(Node와 같은 순서이고, 상한을 넘으면 자식을 죽인다).
    /// 상한을 넘기면 로그만 남기고 이어 간다(삼키던 지우기의 기존 동작). 터미널을 닫는 작업은 따로 띄운 것이라 상한 뒤에도 끝까지 간다
    async fn dispose_terminal(&self) -> Result<(), String> {
        dispose_session_terminal(&self.app, &self.id, &self.boot.base().id, &self.config.cleanup, self.limits.destroy_limit).await
    }

    /// `closeSessionGateway(id)`: 그 세션의 관문(훅·도구 서버)을 닫는다. 띄우는 중이면 끝나기를 기다렸다가 닫는다. 이 뒤에 늦게 온 훅은 닿지 못한다.
    /// 삼키는 단계(`Swallow`)다: 실패하거나 패닉해도 멈추기는 이어 간다. 관문이 없으면 아무 일도 없고 여러 번 불려도 같다.
    /// 닫는 일은 따로 띄워 상한 뒤에도 끝까지 간다(띄우던 중이던 서버를 놓아 버리지 않는다). Node의 활동 기록 지우기(`clearActivityLog`)는 활동 기록을 만드는 훅이 이 엔진에 없어 대상이 없다
    async fn close_gateway(&self) -> Result<(), String> {
        close_session_gateway(&self.app, &self.id, self.limits.destroy_limit).await
    }

    /// `session.sandbox.destroy()`: 켜기가 취소를 듣고 끝나기를 상한까지 기다린 뒤 내린다. 끝나지 않았으면 내린 뒤 그 켜기가 끝나면 한 번 더 내린다
    async fn destroy_sandbox(self: &Arc<Self>) -> Result<(), String> {
        let mut late = None;
        if let Some(mut done) = self.boot.boot_done() {
            if !*done.borrow() && tokio::time::timeout(self.limits.boot_grace, done.wait_for(|finished| *finished)).await.is_err() {
                eprintln!("[b-studio] 세션 {}의 켜기가 취소를 듣고 {}초 안에 끝나지 않아 기다리지 않고 내립니다(끝난 뒤 한 번 더 내립니다)", self.id, self.limits.boot_grace.as_secs());
                late = Some(done);
            }
        }
        let result = self.destroy_once().await;
        if let Some(mut done) = late {
            let ctx = self.clone();
            // 이 작업이 끝나기 전에 서버가 종료되면 사라진다: 종료 정리가 이 목록의 샌드박스도 내린다(세션이 `stopped`여도, 지워져도)
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let token = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ctx.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((token, ctx.id.clone(), ctx.boot.base().id.clone()));
            tokio::spawn(async move {
                let _ = done.wait_for(|finished| *finished).await;
                if let Err(reason) = ctx.destroy_once().await {
                    eprintln!("[b-studio] 세션 {}를 멈춘 뒤 끝난 켜기의 샌드박스를 다시 내리지 못했습니다: {reason}", ctx.id);
                }
                ctx.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|(at, _, _)| *at != token);
            });
        }
        if let Err(reason) = &result {
            eprintln!("[b-studio] 세션 {}의 샌드박스를 내리지 못했습니다(멈추기는 이어 갑니다): {reason}", self.id);
        }
        result
    }

    /// 내리는 호출 하나. 상한을 넘으면 자식을 죽이고(Future를 버린다) 실패로 센다. 실패 글에는 docker의 출력을 싣지 않는다(Node도 이 오류를 삼킨다)
    async fn destroy_once(&self) -> Result<(), String> {
        match tokio::time::timeout(self.limits.destroy_limit, destroy_created(&self.config, self.boot.base())).await {
            Err(_) => Err(format!("샌드박스를 {}초 안에 내리지 못했습니다", self.limits.destroy_limit.as_secs())),
            Ok(DestroyOutcome::InvalidId) => Err(format!("jangseung이 만든 샌드박스 id가 아닙니다: {}", self.boot.base().id)),
            Ok(DestroyOutcome::Done { down, images, work_dir, assets }) => {
                let mut failed: Vec<&str> = Vec::new();
                if down.is_some() {
                    failed.push("compose down");
                }
                if images.is_some() {
                    failed.push("이미지 지우기");
                }
                if work_dir.is_some() {
                    failed.push("작업 폴더 지우기");
                }
                if assets.is_some() {
                    failed.push("평가 자산 복사본 지우기");
                }
                if failed.is_empty() {
                    Ok(())
                } else {
                    Err(format!("{} 실패", failed.join("·")))
                }
            }
        }
    }

    /// 서비스를 모두 `stopped`로 바꾸고 알린다(사라진 주소로 미리보기를 계속 띄우지 않게 한다). 세션이 표에서 이미 빠졌으면 할 일이 없다
    fn mark_services_stopped(&self) -> Result<(), String> {
        let mut table = locked(&self.shared);
        let Some(entry) = table.entry_mut(&self.id) else { return Ok(()) };
        let names: Vec<String> = match entry.snapshot().prop("services") {
            Some(JsValue::Arr(items)) => items.iter().filter_map(|item| item.prop("name").and_then(JsValue::as_str).map(str::to_owned)).collect(),
            _ => Vec::new(),
        };
        for name in names {
            if let Some(service) = service_mut(entry.snapshot_mut(), &name) {
                service.set("state", JsValue::str("stopped"));
                for key in ["url", "previewUrl", "detail"] {
                    service.remove(key);
                }
            }
            let event = object(vec![("type", Some(JsValue::str("service"))), ("service", Some(JsValue::str(name.clone()))), ("state", Some(JsValue::str("stopped")))]);
            // Node의 `emit`은 기록에 쌓지 못해도 던지지 않는다
            if let Err(reason) = entry.emit_event(&event, iso_now()) {
                eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
            }
        }
        Ok(())
    }

    /// 코어가 이 단계 앞에서 상태를 `stopped`로 바꿨다: 거울에 옮기고 알린다(`applyStatus`). 점유 거울도 맞춘다(`mirrorBusy`)
    fn apply_status(&self) -> Result<(), String> {
        let change = self.boot.state().current();
        let busy = self.boot.state().busy();
        let mut table = locked(&self.shared);
        let Some(entry) = table.entry_mut(&self.id) else { return Ok(()) };
        if let Err(reason) = mirror_status(entry, &change) {
            eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
        }
        if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
            snapshot.set("running", JsValue::Bool(busy));
            if !busy {
                snapshot.remove("cancelling");
            }
        }
        Ok(())
    }

    /// 중지한 세션에는 재는 것이 없다: 연결 상태를 지우고 알린다. 상태를 바꾼 뒤에 지운다(먼저 지우면 정리하는 동안 화면이 "준비됨"으로 돌아간다)
    fn clear_sandbox_link(&self) -> Result<(), String> {
        let mut table = locked(&self.shared);
        let Some(entry) = table.entry_mut(&self.id) else { return Ok(()) };
        let has_link = entry.snapshot().prop("sandboxLink").is_some_and(JsValue::truthy);
        if has_link {
            if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
                snapshot.remove("sandboxLink");
            }
            let event = object(vec![("type", Some(JsValue::str("sandbox_link")))]);
            if let Err(reason) = entry.emit_event(&event, iso_now()) {
                eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
            }
        }
        Ok(())
    }

    /// `flushPersist`: 지금 상태를 저장 파일에 쓰고 끝나기를 기다린다. 쓰지 못해도 던지지 않는다(Node의 `flush()`는 던지지 않고 로그만 남긴다)
    async fn flush_persist(&self) -> Result<(), String> {
        let (boot, shared, id) = (self.boot.clone(), self.shared.clone(), self.id.clone());
        match tokio::task::spawn_blocking(move || boot.persist_now(&shared, &id, TempName::Random)).await {
            Ok(Ok(())) => {}
            Ok(Err(reason)) => eprintln!("[b-studio] 멈춘 세션 {}를 저장하지 못했습니다: {reason}", self.id),
            Err(error) => eprintln!("[b-studio] 멈춘 세션 {}의 저장 작업이 중단됐습니다: {error}", self.id),
        }
        Ok(())
    }
}

impl EngineApp {
    /// `stopSession(id)`. 이 프로세스가 만든(켜기 값을 쥔) 세션만 다룬다
    pub(super) async fn stop_live(self: &Arc<Self>, shared: &Shared, id: &str) -> StopResult {
        let boot = match locked(shared).get(id).and_then(|entry| entry.live_boot()) {
            Some(boot) => boot,
            None => return StopResult::NotLive,
        };
        // 아무것도 바꾸기 전에 설정을 읽는다: Node와 같은 자리를 가리킨다고 확신할 수 없으면 모른다
        let config = match self.sandbox_config() {
            Ok(config) => config,
            Err(reason) => return StopResult::Unknown(format!("샌드박스 설정을 Node와 같게 읽지 못해 멈추지 않았습니다: {reason}")),
        };
        if config.cleanup.terminal_mode.is_none() {
            return StopResult::Unknown("JANGSEUNG_TERMINAL이 container, host 중 하나가 아니라 세션 터미널을 정리하는 방식을 알 수 없어 멈추지 않았습니다".to_owned());
        }
        let snapshot_text = || locked(shared).snapshot(id).map(super::json_out::stringify);
        match boot.state().begin_stop() {
            BeginStop::AlreadyStopped => snapshot_text().map_or(StopResult::NotLive, StopResult::Snapshot),
            BeginStop::Joined => match boot.state().join_stop().await {
                Ok(()) => snapshot_text().map_or(StopResult::NotLive, StopResult::Snapshot),
                Err(failure) => StopResult::Failed { status: 500, message: failure.message },
            },
            BeginStop::Started => {
                // 이 줄부터 작업을 띄울 때까지 `await`가 없다: 이 Future가 버려져도 "멈추는 중"으로 남지 않는다
                // 실행이 열려 있는 채 멈추면 그 실행이 바꾼 파일은 되돌려지지 않고 남는다. 내 폴더 세션을 이어서 작업할 때 직접 수정으로 커밋하지 않게
                // 모든 파일을 검증 안 된 에이전트 변경으로 기억한다(ADR-218·353). 중지 신호를 올리기 전에 정한다 — 실행이 늦게 쓰는 파일까지 덮는다. 저장은 멈추기의 저장 단계가 한다
                if let Some(kept) = super::local_edits::kept_on_stop(boot.is_local(), boot.run_slot().current().is_some(), &boot.kept_agent_changes()) {
                    boot.set_kept_agent_changes(kept);
                }
                boot.cancel();
                if let Some(entry) = locked(shared).entry_mut(id) {
                    // 켜 둔 확인 선언 변경 허용은 멈추면 지운다(N2, ADR-215)
                    if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
                        snapshot.remove("allowCheckChangesNext");
                    }
                }
                // 병합 미리 재생(ADR-267, H6d-3b): 이 세션의 표시를 지우고 다른 세션의 항목에서도 이 세션을 뺀다. 알림 기능이라 실패해도 멈추기를 막지 않는다
                super::merge_preview_run::forget_on_stop(shared, id);
                let ctx = Arc::new(StopCtx { app: self.clone(), shared: shared.clone(), id: id.to_owned(), boot: boot.clone(), config, limits: self.stop_limits(), panic_step: self.take_stop_panic(), pending: self.pending_down() });
                let task = tokio::spawn(run_steps(ctx));
                match task.await {
                    Ok(Ok(())) => snapshot_text().map_or(StopResult::NotLive, StopResult::Snapshot),
                    Ok(Err(failure)) => StopResult::Failed { status: 500, message: failure.message },
                    Err(error) => StopResult::Failed { status: 500, message: format!("멈추는 중 서버 내부 오류가 났습니다: {error}") },
                }
            }
        }
    }
}

/// `disposeSessionTerminal`(멈추기의 `dispose_terminal` 단계와 지우기가 쓴다): 열고 있는 터미널이 있으면 끝나기를 기다린 뒤 닫고 표에서 지우고(`TerminalCore::dispose_checked`),
/// **터미널을 연 적이 없어도** 지금 방식의 백엔드가 남긴 것을 지운다(`backend.remove(sandboxId).catch(() => {})`: 실패는 삼킨다).
///
/// 터미널을 닫던 작업이 패닉해 끝나지 못했으면 `Err`다(멈추기는 던지는 단계라 500으로 끝나고 다시 멈출 수 있다). 터미널이 없으면 아무것도 하지 않고 곧 돌아온다(여러 번·동시에 불려도 같다).
/// 컨테이너·관문 설정을 지우는 일은 닫은 **뒤에** 상한 안에서 한다(Node와 같은 순서이고, 상한을 넘으면 자식을 죽인다). 상한을 넘기면 로그만 남기고 `Ok`다(삼키던 지우기의 기존 동작).
/// 터미널을 닫는 작업은 따로 띄운 것이라 상한 뒤에도 끝까지 간다
async fn dispose_session_terminal(app: &Arc<EngineApp>, id: &str, sandbox_id: &str, cleanup: &CleanupConfig, limit: Duration) -> Result<(), String> {
    let closing = app.terminals().dispose_checked(id, sandbox_id, Arc::new(DisposeOnly));
    let run = async {
        closing.await?;
        match cleanup.terminal_mode {
            Some(TerminalMode::Container) => remove_container_backend(cleanup, sandbox_id).await,
            Some(TerminalMode::Host) => {
                // 엔진이 쥔 백엔드가 기억한 관문(토큰이 든 기대 파일)을 폴더를 지우기 전에 잊는다(H8c, ADR-339). 열린 적이 없으면 백엔드가 없고 잊을 것도 없다
                if let Some(backend) = app.existing_host_backend() {
                    backend.forget_sandbox(sandbox_id);
                }
                remove_host_backend(cleanup, sandbox_id).await
            }
            None => {}
        }
        Ok::<(), String>(())
    };
    match tokio::time::timeout(limit, run).await {
        Err(_) => {
            eprintln!("[b-studio] 세션 {id} 터미널 정리가 {}초 안에 끝나지 않아 멈추고 이어 갑니다", limit.as_secs());
            Ok(())
        }
        Ok(result) => result,
    }
}

/// `closeSessionGateway(id)`: 관문을 따로 띄운 작업으로 닫고 상한까지 기다린다. 상한을 넘기거나 작업이 멈추면 `Err`(부르는 쪽이 정한다), 닫는 일은 이어서 한다
async fn close_session_gateway(app: &Arc<EngineApp>, id: &str, limit: Duration) -> Result<(), String> {
    let (app, id) = (app.clone(), id.to_owned());
    let closing = tokio::spawn(async move { app.gateways().close(&id).await });
    match tokio::time::timeout(limit, closing).await {
        Err(_) => Err(format!("관문을 {}초 안에 닫지 못했습니다(닫는 일은 이어서 합니다)", limit.as_secs())),
        Ok(Err(_)) => Err("관문을 닫던 작업이 중간에 멈췄습니다".to_owned()),
        Ok(Ok(())) => Ok(()),
    }
}

impl EngineApp {
    /// 지우기가 쓴다(ADR-279): 표에서 뺀 세션의 터미널과 관문을 닫는다. Node의 `deleteSession`은 이 정리를 직접 하지 않는다(멈춘 세션은 멈출 때 했고, 켜지 않은 idle 세션에 터미널이 열려 있으면 PTY와 관문이 남는다).
    /// 이 엔진은 남기지 않는다. 이미 표에서 뺀 뒤라 실패해도 지우기는 이어 가고 로그만 남긴다. 순서는 멈추기와 같다(터미널 → 관문)
    pub(super) async fn close_terminal_for_delete(self: &Arc<Self>, id: &str, sandbox_id: &str) {
        let limit = self.stop_limits().destroy_limit;
        match self.sandbox_config() {
            Ok(config) => {
                if let Err(reason) = dispose_session_terminal(self, id, sandbox_id, &config.cleanup, limit).await {
                    eprintln!("[b-studio] 지우는 세션 {id}의 터미널을 닫지 못했습니다: {reason}");
                }
            }
            Err(reason) => {
                // 정리 설정을 읽지 못해도 터미널은 닫는다(백엔드가 남긴 파일은 모른다)
                eprintln!("[b-studio] 지우는 세션 {id}의 터미널 설정을 읽지 못해 백엔드가 남긴 것은 지우지 못합니다: {reason}");
                if self.terminals().dispose_checked(id, sandbox_id, Arc::new(DisposeOnly)).await.is_err() {
                    eprintln!("[b-studio] 지우는 세션 {id}의 터미널을 닫지 못했습니다");
                }
            }
        }
        if let Err(reason) = close_session_gateway(self, id, limit).await {
            eprintln!("[b-studio] 지우는 세션 {id}의 관문을 닫지 못했습니다: {reason}");
        }
    }
}

/// 멈추기의 터미널 정리가 `TerminalCore::dispose`에 넘기는 백엔드: 닫은 뒤의 `remove`를 하지 않는다(컨테이너·관문 설정 지우기는 `dispose_terminal`이 상한을 걸어 따로 한다).
/// 다른 일은 시키지 않는 값이라 만들기·열기는 거절한다
struct DisposeOnly;

impl TerminalBackend for DisposeOnly {
    fn prepare<'a>(&'a self, _target: &'a TerminalTarget, _gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async { Err("정리만 하는 백엔드입니다".to_owned()) })
    }
    fn open<'a>(&'a self, _place: &'a str, _options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        Box::pin(async { Err("정리만 하는 백엔드입니다".to_owned()) })
    }
    fn remove<'a>(&'a self, _sandbox_id: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn reachable<'a>(&'a self, _place: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async { false })
    }
    fn unreachable_message(&self) -> String {
        "정리만 하는 백엔드입니다".to_owned()
    }
}

/// 수명 코어의 단계 순서대로 부른다. 단계의 패닉은 그 단계의 실패로 센다
async fn run_steps(ctx: Arc<StopCtx>) -> jangseung_session::status::StopOutcome {
    let core = ctx.boot.clone();
    core.state()
        .run_stop(|name| {
            let ctx = ctx.clone();
            async move {
                match CatchPanic::new(ctx.step(name)).await {
                    Ok(result) => result,
                    Err(()) => Err(format!("멈추는 중 서버 내부 오류가 났습니다(서버 로그): {name}")),
                }
            }
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use jangseung_session::status::STOP_STEPS;

    /// 수명 코어가 단계를 더하거나 이름을 바꾸면 이 엔진이 모르는 채 빈 단계가 되지 않는다: 코어의 모든 단계가 둘 중 하나로 분류돼 있어야 한다
    #[test]
    fn 코어의_모든_멈추기_단계는_하는_단계나_빈_단계로_분류돼_있다() {
        for step in STOP_STEPS.iter() {
            let classified = NO_TARGET.contains(&step.name) || DONE_HERE.contains(&step.name);
            assert!(classified, "분류하지 않은 멈추기 단계: {}", step.name);
        }
        for name in NO_TARGET.iter().chain(DONE_HERE.iter()) {
            assert!(STOP_STEPS.iter().any(|step| step.name == *name), "코어에 없는 단계: {name}");
        }
        assert_eq!(STOP_STEPS.len(), NO_TARGET.len() + DONE_HERE.len());
    }
}
