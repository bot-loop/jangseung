//! 세션이 만든 샌드박스를 켠다(`ensureBooted`·`boot`·`finishBoot`, `apps/studio/lib/server/sessions.ts`, ⑤e-2, ADR-265, #1547). `POST /api/sessions/:id/boot`가 이 함수를 부른다(`mutate::boot`, ADR-271). 쓰기 훅·턴 끝 게이트는 아직 잇지 않았다.
//!
//! 컨테이너 일은 `sandbox_boot::boot_sandbox`(ADR-264)가 한다. 이 모듈은 그것을 **세션의 상태·이벤트·스냅샷·저장 파일**과 엮는다:
//! 1. 켜기 전 거름(`screen_project`와 시크릿·끊긴 켜기 표시)을 **상태 코어를 건드리기 전에** 본다. 걸리면 "모름"이고 표·이벤트·저장 파일·docker가 모두 그대로다.
//! 2. 상태 코어(`SessionState::request_boot`)가 갈린다: 이미 ready면 그대로, 중지·멈추는 중이면 409, 켜는 중이면 **같은 켜기의 끝을 기다린다**(켜기는 한 번만 돈다), 시작이면 켜기 작업을 띄운다.
//! 3. 켜기 작업(따로 띄운 작업): notice → 상태 거울과 `status starting` → **`starting`을 저장 파일에 바로 쓴다** → `boot_sandbox` → 서비스 상태·부팅 네트워크를 이벤트와 스냅샷으로 거울 → `boot_finished` → `ready`/`failed`와 저장.
//!
//! 이 Future가 버려지면: 부른 쪽(`ensure_booted`)이 버려져도 켜기 작업은 따로 띄운 작업이라 끝까지 돌고 상태·저장을 마무리한다(`boot_sandbox`는 버려지면 그 `CreatedSandbox`로 다시 켜지 못한다).
//! 패닉하면: 작업 안의 패닉(알림을 받는 쪽 포함)을 잡아 `failed`로 끝내고(`starting`에 남지 않는다), 기다리던 쪽도 같은 실패를 받는다. 어디까지 켰는지 모르는 샌드박스는 다시 켜지 않는다(모름).
//! 종료 신호가 오면: `shutdown`이 취소 신호를 올리고 기다리지 않는다. 취소를 듣지 않는 docker 호출(#1545)이 멈춰 있어도 종료 정리는 끝난다.
//!
//! 막는 쪽/여는 쪽: 거름은 **여는 쪽(켜기를 허용)** 이라 모르는 입력은 닫는다(`Unsupported`). 켜기는 샌드박스를 내리지 않는다(실패해도 컨테이너는 남는다. 지우는 길은 뒤 조각).
//! 하지 않는 것(다음 조각): ready 뒤 감시(로그 따라가기·사용량·파일), 평가 자산 맞추기, DB 저장, 멈추기·지우기·이어서 하기. 거름이 그런 프로젝트를 닫는다.
//!
//! 잠금 순서: `persist_lock`(저장 직렬화) → 세션 표(`locked(shared)`). 슬롯 잠금(`slot`)은 상태 코어의 잠금보다 먼저 잡는다. 표 잠금을 쥔 채 잡는 것은 잎 잠금(상태 코어, 이 값의 기억들)뿐이고 기다리지 않는다. 실행 칸(`RunSlot`)은 표보다 먼저 잡는다(`terminal_run`의 잠금 순서, #1849).
//! 값은 `Debug`로 찍어도 환경 값이 나오지 않는다(`LiveBoot`의 `Debug`는 이름과 상태만 찍고, `CreatedSandbox`는 환경의 이름만 찍는다).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Duration;

use jangseung_guard::compose_args::{compose_command_args, compose_logs_args};
use jangseung_guard::docker_format::parse_log_line;
use jangseung_guard::js_json::{self, object, JsObject, JsValue};
use jangseung_guard::stray_processes::ScannedProcess;
use jangseung_io::change_size::ChangeSizeView;
use jangseung_io::container_verify::Cancel;
use jangseung_io::log_stream::run_command_log_stream;
use jangseung_session::status::{BootOutcome, BootRequest as CoreRequest, Change, SessionState, SessionStatus};
use jangseung_session::store::{session_file, write_file_atomic, TempName};
use tokio::sync::watch;

use super::cleanup::iso_now;
use super::create_reads::{persisted_session_bytes_with, GitMemory, PersistedInput, ReadFailure, ServiceSelection};
use super::create_run::CatchPanic;
use super::sandbox_boot::{boot_sandbox, screen_project, BootError, BootEvent, BootOptions, BootRequest, ServicePhase};
use super::sandbox_boot::managed_names;
use super::sandbox_create::{CreatedSandbox, SandboxConfig};
use super::serve::{locked, EngineApp, Shared, State};
use super::watch_run::{seen_logs, WatchCtx, Watchers};

/// 시험용: `finish`에서 코어에 끝을 알린 뒤 거울에 옮기기 전에 첫 `failed`를 붙잡아 두는 손잡이(코어와 거울 사이의 경쟁을 결정적으로 만든다). 요청이나 환경 변수로는 닿지 않는다
#[derive(Default)]
pub struct FinishPause {
    /// 붙잡혔다
    pub entered: tokio::sync::Notify,
    /// 놓아 준다
    pub release: tokio::sync::Notify,
    used: AtomicBool,
}

/// 켜기가 돌려주는 실패
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootRunError {
    /// Node와 같게 한다고 확신할 수 없다. 표·이벤트·저장 파일·docker는 그대로다
    Unsupported(String),
    /// Node가 이 상태와 글로 거절한다(`StudioError`). `platform`은 켜기 실패가 샌드박스·도커 쪽이었는가(`bootFailureErrors`, 켜기 실패일 때만 참일 수 있다)
    Failed { status: u16, message: String, platform: bool },
}

const STOPPED_MESSAGE: &str = "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다";
const NOTICE_TEXT: &str = "샌드박스를 켜는 중입니다 (처음이면 1분 안팎)";
/// 실패 때 컨테이너에서 읽는 마지막 줄 수와 전체 시간 상한(`FAILURE_LOG_TAIL`·`FAILURE_LOG_TIMEOUT_MS`)
const FAILURE_LOG_TAIL: &str = "100";
const FAILURE_LOG_TIMEOUT: Duration = Duration::from_secs(10);

fn stopped() -> BootRunError {
    BootRunError::Failed { status: 409, message: STOPPED_MESSAGE.to_owned(), platform: false }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ───────────────────────── 세션이 쥔 값 ─────────────────────────

/// 켜기가 서비스마다 읽은 프로세스 기준선(`#recordProcessBaseline`). 읽지 못한 서비스(`None`)는 **옛 기준선을 지운다**: 남겨 두면 그 사이 생긴 프로세스가 아는 것으로 통과한다
#[derive(Default)]
pub struct Baselines {
    inner: Mutex<Vec<(String, Vec<ScannedProcess>)>>,
}

impl Baselines {
    pub fn record(&self, items: Vec<(String, Option<Vec<ScannedProcess>>)>) {
        let mut inner = lock(&self.inner);
        for (service, list) in items {
            inner.retain(|(name, _)| *name != service);
            if let Some(list) = list {
                inner.push((service, list));
            }
        }
    }

    pub fn get(&self, service: &str) -> Option<Vec<ScannedProcess>> {
        lock(&self.inner).iter().find(|(name, _)| name == service).map(|(_, list)| list.clone())
    }

    /// (서비스, 프로세스 수)
    pub fn summary(&self) -> Vec<(String, usize)> {
        lock(&self.inner).iter().map(|(name, list)| (name.clone(), list.len())).collect()
    }
}

/// 저장 파일의 본문을 다시 만들 때 필요한, 만들 때 정해지고 바뀌지 않는 값
pub struct PersistBase {
    pub preview_token: String,
    /// 만들 때 기억한 Git. `LiveBoot::new`가 가변 기억으로 옮겨 가므로 만든 뒤에는 읽지 않는다(바꾸는 길은 `LiveBoot::remember_git`)
    pub git: Option<GitMemory>,
    pub source_dirty_files: usize,
    /// 저장 파일이 있는 세션 상태 폴더(`stateDirOf`: 작업 복사본 방식은 작업 복사본, 내 폴더 방식은 세션 폴더)
    pub state_dir: String,
    /// 내 폴더 방식이면 사용자 폴더(`snapshot.workDir`, 체크포인트 저장소의 작업 트리). 작업 복사본 방식은 없다.
    /// 있으면 체크포인트 저장소는 `<state_dir>/.git`(작업 트리는 이 폴더)이고, 켠 뒤 파일 감시가 이 폴더의 변경을 개발 서버에 알린다(`local_relay`, ADR-355)
    pub local_work_dir: Option<String>,
    /// 체크포인트 작성자(만들 때 작업 복사본 저장소에 넣은 값, 서버 환경 `JANGSEUNG_GIT_AUTHOR_*` 또는 기본값). "우리 커밋"은 이 이메일로 알아본다(#1815).
    /// 서버가 만들 때 한 번 정하고 바꾸지 않는다: 에이전트가 바꿀 수 있는 작업 복사본의 git 설정을 다시 읽지 않는다
    pub author: jangseung_io::checkpoint_clone::Author,
}

impl PersistBase {
    /// 내 폴더 방식이면 "만들 때의 사용자 폴더 실제 경로": 세션 폴더의 기억 파일(`local_folder_pin`)에서 읽는다. 다시 재지 않는다(꺼진 사이 자리가 링크로 바뀌었을 수 있다, #1903).
    /// 읽지 못하면 `None`이고 사용자 폴더를 건드리는 일은 모두 거절한다. 작업 복사본 방식은 `None`(쓰지 않는다)
    pub fn pinned_local_real(&self) -> Option<std::path::PathBuf> {
        let work_dir = self.local_work_dir.as_deref()?;
        super::local_folder_pin::read_pinned_folder(std::path::Path::new(&self.state_dir), std::path::Path::new(work_dir))
    }
}

/// 사용자 폴더 자리(`work_dir`)가 만들 때 잰 실제 경로(`expected`)의 폴더인가(`LiveBoot::local_folder_unchanged`의 본체). 막는 쪽: 읽지 못함·다른 곳·폴더 아님·만들 때 값 없음은 `Err`다
fn local_folder_at(work_dir: &str, expected: Option<&Path>) -> Result<(), String> {
    let moved = || super::local_edits::LOCAL_FOLDER_MOVED.to_owned();
    let Some(expected) = expected else { return Err(moved()) };
    let now = std::fs::canonicalize(work_dir).map_err(|_| moved())?;
    let is_dir = std::fs::metadata(&now).map(|meta| meta.is_dir()).unwrap_or(false);
    if now == expected && is_dir {
        Ok(())
    } else {
        Err(moved())
    }
}

struct Slot {
    /// 지금(또는 마지막) 켜기의 끝을 알리는 신호
    current: Option<watch::Receiver<bool>>,
    /// 마지막 실패가 플랫폼 쪽이었는가와 그 켜기의 세대. 세대가 지금과 같을 때만 읽는다
    platform: Option<(u64, bool)>,
}

/// 이 프로세스가 만든 세션이 켜기에 쓰려고 쥔 값(Node의 `session.sandbox`·`session.project`·`session.serviceSelection`·`session.life`·`session.stop`). 만들기가 끝날 때 한 번 만들어
/// 표의 항목(`Entry`)에 붙고, 세션이 표에서 빠질 때(지우기, 아직 옮기지 않았다) 사라진다. 시크릿 값은 쥐지 않는다(만들기가 시크릿 선언 프로젝트를 닫는다)
pub struct LiveBoot {
    sandbox_id: String,
    provider: &'static str,
    state: Arc<SessionState>,
    /// 만든 그대로의 샌드박스(멈추기가 내릴 때 쓴다. 켜기가 `created`를 쥐고 있어도 읽을 수 있게 따로 쥔다: 내리는 데 쓰는 값(id·작업 폴더·override 경로·compose 대상)은 켜는 동안 바뀌지 않는다, ADR-266)
    base: CreatedSandbox,
    /// `session.project`. studio.yaml을 다시 읽으면 통째로 갈아 끼운다(`reload_project`). 읽는 쪽은 `Arc`를 받아 쓰는 동안 값이 바뀌지 않는다
    project: RwLock<Arc<JsValue>>,
    selection: ServiceSelection,
    /// 만들 때 시크릿 값을 받았는가(`created`는 켜는 동안 잠겨 있어 따로 쥔다)
    has_secrets: bool,
    created: tokio::sync::Mutex<CreatedSandbox>,
    /// `session.stop`: 종료 신호가 올린다. 한 번 올라가면 이 세션의 켜기는 모두 조용히 끝난다
    cancel: Arc<Cancel>,
    persist: PersistBase,
    /// `session.git`: 세션 브랜치·마지막 체크포인트·원격 주소의 기억(`rememberGit`이 바꾼다). 저장 본문이 같은 값을 읽는다. 잠금은 맨 끝이다(이것을 쥔 채 다른 잠금을 잡지 않는다)
    git: Mutex<Option<GitMemory>>,
    /// 체크포인트 백업 id의 순번(`backupSequence`). 세션의 저장소마다 하나만 쓴다
    backup_ids: Arc<super::checkpoint_hooks::BackupIds>,
    /// 저장 파일 쓰기를 차례로 잇는다(켜기 작업의 저장과 종료의 동기 저장이 같은 임시 파일을 쓰지 않게)
    persist_lock: Mutex<()>,
    slot: Mutex<Slot>,
    baselines: Baselines,
    /// ready 뒤 감시(로그 따라가기·사용량, ADR-272)
    watchers: Watchers,
    /// 세션 터미널의 CLI 대화(`session.terminalConversation`: CLI 종류와 대화 id, ADR-279). 저장 파일에 실린다. 훅 처리기가 기억하고 저장 쓰기가 읽는다
    terminal_conversation: Mutex<Option<(String, String)>>,
    /// 사용량 장부(`session.agentLedger`, #1816). 세션 합계에 더한 첫 요청에서 생긴다. 저장 파일에 실린다(화면용 기록이라 판정은 읽지 않는다)
    agent_ledger: Mutex<Option<super::terminal_agents::AgentLedger>>,
    /// 터미널 CLI가 지금 하는 일(`session.terminalActivity`, #920, ADR-341). 훅이 채우고 에이전트 목록이 읽는다. 메모리에만 있다. 잠금은 잎이다
    activity: Mutex<super::terminal_activity::Activity>,
    /// 샌드박스를 띄우기 시작한 시각(`session.bootingSince`, #961). 상태가 `starting`인 동안만 있다
    booting_since: Mutex<Option<String>>,
    /// 열린 터미널 실행(`session.run`)과 연 횟수(`session.runsStarted`, ADR-281). 어디에도 잇지 않았다
    run_slot: super::terminal_run::RunSlot,
    /// 마지막 요청 글(`session.terminalLabel`)과 CLI가 모르는 채 되돌려진 변경의 알림(`session.terminalNotes`, ADR-282). 메모리에만 있다
    terminal_memory: Mutex<TerminalMemory>,
    /// `session.terminalUsageSilent`: 한 번 사용량 소식이 끊긴 것으로 판정된 세션은 소식이 올 때까지 다음 실행에도 이어 막는다(ADR-213, H5). 소식을 받아 지우는 쪽은 텔레메트리 처리기다(H7)
    usage_silent: AtomicBool,
    /// 이 켜기에 정체 감시가 돌고 있는가(`session.terminalStallTimer`, T7a #1933). 세션마다 하나만 돈다. 메모리에만 있다
    stall_watch: AtomicBool,
    /// 텔레메트리 처리가 기억하는 것: 센 요청 번호·실행에 붙인 번호·막 닫힌 실행·사람 몫에 쓰지 못한 양(H7, ADR-290). 메모리에만 있다
    telemetry: super::terminal_telemetry::TelemetryMemory,
    /// `session.changeSize`: 가장 최근에 센 체크포인트의 변경 크기(알릴 만큼 컸을 때만 있다, H6d-3a, ADR-321). 메모리에만 있다. 다른 잠금을 쥔 채 잡는 잠금은 있어도 이것을 쥔 채 다른 잠금을 잡지 않는다
    change_size: Mutex<Option<ChangeSizeView>>,
    /// 병합 미리보기의 "도는 중"·"한 번 더" 표시(`session.mergePreviewBusy`·`mergePreviewAgain`, H6d-3b, ADR-323). 메모리에만 있다. 잠금은 잎이다
    merge_preview: super::merge_preview_run::PreviewSlot,
    test_reports: super::test_reports_run::TestReportsState,
    /// 요구사항 이슈 동기화 알림을 이미 냈는가(H6d-5, ADR-325). 세션마다 한 번만 알린다. 메모리에만 있다
    issue_sync_notified: AtomicBool,
    /// 시크릿 선언을 확인하지 못해 가리지 못할 수 있다는 알림을 이미 냈는가(#1879, Node `session.secretsUnredactedNoticed`). 다시 확인되면 푼다. 메모리에만 있다
    secrets_unredacted_noticed: AtomicBool,
    /// 마지막으로 시크릿 선언을 다시 읽은 때의 작업 복사본 studio.yaml 지문(#1879, Node `session.secretSpecStamp`). 메모리에만 있다. 잠금은 잎이다
    secret_spec_stamp: Mutex<Option<String>>,
    /// 게이트를 거친 체크포인트 sha(`session.gatedCheckpoints`)와 마지막 게이트 검사(`session.lastGateChecks`, H6d-1). 앞의 것은 저장 파일에 실린다. 잠금은 맨 끝이다(이것을 쥔 채 다른 잠금을 잡지 않는다)
    checkpoint_memory: Mutex<super::checkpoint_state::CheckpointMemory>,
    /// 열린 실행이 없을 때 감시가 찾은 위반(`session.pendingViolation`, H6e-1). 다음 실행이 한 번 가져간다. 메모리에만 있다. 잠금은 잎이다(쥔 채 다른 잠금을 잡지 않는다)
    pending_violation: super::turn_signals::PendingViolation,
    /// 내 폴더 방식의 검증 안 된 에이전트 변경 기억(`session.keptAgentChanges`, ADR-218·353). 저장 파일에 실린다. 작업 복사본 방식은 늘 비어 있다. 잠금은 잎이다
    kept_agent_changes: Mutex<Vec<String>>,
    /// 내 폴더 방식이면 만들 때 사용자 폴더의 실제 위치(링크를 푼 경로). 읽지 못했으면 `None`이고 그러면 사용자 폴더를 건드리는 일은 모두 거절한다(`local_folder_unchanged`, ADR-353)
    local_work_real: Option<std::path::PathBuf>,
    /// 폴더 변경 알림이 읽어 기억하는 compose 설정(`#composeConfig`, 샌드박스마다 하나). 읽지 못하면 비운다. 쥔 채 docker를 기다린다(잎 잠금, 다른 잠금을 쥔 채 잡지 않는다)
    relay_config: tokio::sync::Mutex<Option<String>>,
    /// 폴더 변경 알림의 managed 서비스 (이름, 폴더). Node의 샌드박스(`this.project`)처럼 만들 때의 프로젝트로 한 번 정한다
    relay_managed: Result<Vec<(String, String)>, String>,
}

/// 보관 세션의 저장 파일에서 되살린 값(`LiveBoot::archived`)
pub struct ArchivedRestore {
    pub terminal_conversation: Option<(String, String)>,
    pub agent_ledger: Option<super::terminal_agents::AgentLedger>,
    pub gated_checkpoints: Vec<String>,
}

/// `LiveBoot::remember_git`의 결과
pub struct Remembered {
    /// 기억을 바꿨는가
    pub remembered: bool,
    /// 바꾼 뒤 예약한 저장 작업(실행 환경 밖에서 불렸으면 바로 쓰고 없다)
    pub persist: Option<tokio::task::JoinHandle<()>>,
}

/// `session.terminalLabel`·`session.terminalNotes`
#[derive(Default)]
struct TerminalMemory {
    label: Option<String>,
    notes: Vec<String>,
}

impl std::fmt::Debug for LiveBoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveBoot").field("sandbox_id", &self.sandbox_id).field("provider", &self.provider).field("status", &self.state.status()).finish()
    }
}

/// 켜기 요청을 상태 코어에 낸 결과
enum Plan {
    Ready,
    Stopped,
    Wait(Option<watch::Receiver<bool>>),
    Start { generation: u64, change: Option<Change>, done: watch::Sender<bool>, wait: watch::Receiver<bool> },
}

impl LiveBoot {
    pub fn new(created: CreatedSandbox, project: JsValue, selection: ServiceSelection, state: Arc<SessionState>, mut persist: PersistBase) -> Self {
        let git = Mutex::new(persist.git.take());
        // 만들 때 잰 사용자 폴더의 실제 경로(세션 폴더의 기억 파일에서 읽는다, 다시 재지 않는다). 그 뒤 폴더 자리가 링크·파일·없는 경로로 바뀌면 사용자 폴더를 건드리는 일을 거절한다
        let local_work_real = persist.pinned_local_real();
        let relay_managed = super::local_relay::managed_paths(&project);
        LiveBoot {
            sandbox_id: created.id.clone(),
            provider: created.provider,
            has_secrets: created.has_secrets(),
            base: created.clone(),
            state,
            project: RwLock::new(Arc::new(project)),
            selection,
            created: tokio::sync::Mutex::new(created),
            cancel: Arc::default(),
            persist,
            git,
            backup_ids: Arc::new(super::checkpoint_hooks::BackupIds::new()),
            persist_lock: Mutex::new(()),
            slot: Mutex::new(Slot { current: None, platform: None }),
            baselines: Baselines::default(),
            watchers: Watchers::default(),
            terminal_conversation: Mutex::new(None),
            agent_ledger: Mutex::new(None),
            activity: Mutex::new(super::terminal_activity::Activity::new()),
            booting_since: Mutex::new(None),
            run_slot: super::terminal_run::RunSlot::default(),
            terminal_memory: Mutex::new(TerminalMemory::default()),
            usage_silent: AtomicBool::new(false),
            stall_watch: AtomicBool::new(false),
            telemetry: super::terminal_telemetry::TelemetryMemory::default(),
            change_size: Mutex::new(None),
            merge_preview: super::merge_preview_run::PreviewSlot::default(),
            test_reports: super::test_reports_run::TestReportsState::default(),
            issue_sync_notified: AtomicBool::new(false),
            secrets_unredacted_noticed: AtomicBool::new(false),
            secret_spec_stamp: Mutex::new(None),
            checkpoint_memory: Mutex::new(super::checkpoint_state::CheckpointMemory::default()),
            pending_violation: super::turn_signals::PendingViolation::default(),
            kept_agent_changes: Mutex::new(Vec::new()),
            local_work_real,
            relay_config: tokio::sync::Mutex::new(None),
            relay_managed,
        }
    }

    /// 다시 켜기(`resumeSession`, ADR-347)가 새 샌드박스로 만드는 켜기 값. Node의 `newSession`처럼 **새 세션 객체**다: 상태 코어·취소 신호·감시·실행 자리·위반·알림·사용량 기억은 모두 새로 시작한다.
    /// 저장 파일에서 이어지는 값만 옛 값에서 옮긴다: CLI 대화(`terminalConversation`, 다시 연 CLI가 `--resume`으로 이어 붙인다)·사용량 장부(`agentLedger`)·게이트를 거친 체크포인트(`gatedCheckpoints`).
    /// 미리보기 토큰·작업 폴더·작성자·원본의 바뀐 파일 수는 `persist`에 부른 쪽이 옛 값을 넣는다. 백업 id 순번은 옛 것을 잇는다(Node는 새 저장소라 1부터 다시 센다: 같은 초에 난 앞 백업과 id가 겹치지 않게 한다)
    pub(super) fn resumed(created: CreatedSandbox, project: JsValue, selection: ServiceSelection, state: Arc<SessionState>, persist: PersistBase, old: &LiveBoot) -> Self {
        let mut boot = LiveBoot::new(created, project, selection, state, persist);
        boot.backup_ids = old.backup_ids.clone();
        *lock(&boot.terminal_conversation) = old.terminal_conversation();
        *lock(&boot.agent_ledger) = lock(&old.agent_ledger).clone();
        lock(&boot.checkpoint_memory).gated = old.gated_checkpoints();
        boot
    }

    /// 보관 세션(이전 서버가 남긴 세션)을 이어받을 때의 "옛 켜기 값". 저장 파일에서 되살린 값만 든다(`restored`). 켜지도 내리지도 않는다: 작업 복사본의 Git·저장 값을 읽고
    /// 새 켜기 값(`resumed`)에 CLI 대화·사용량 장부·게이트를 거친 체크포인트를 넘기는 데만 쓰이고 새 켜기 값이 표에 들어가면 버려진다
    pub(super) fn archived(created: CreatedSandbox, project: JsValue, state: Arc<SessionState>, persist: PersistBase, restored: ArchivedRestore) -> Self {
        let selection = ServiceSelection { selected: Vec::new(), off_services: Vec::new() };
        let boot = LiveBoot::new(created, project, selection, state, persist);
        *lock(&boot.terminal_conversation) = restored.terminal_conversation;
        *lock(&boot.agent_ledger) = restored.agent_ledger;
        lock(&boot.checkpoint_memory).gated = restored.gated_checkpoints;
        boot
    }

    /// 다시 켜기의 켜기 시작을 상태 코어에서 미리 받는다. **표에 넣기 전에** 부른다: 표에 보인 뒤에는 지금 켜기(`ensure_booted`)가 먼저 시작을 받아 `resumed` 없이 켤 수 있다.
    /// 받은 뒤 띄우지 못하고 버리면(패닉) 세션은 `starting`으로 남는다. 첫 상태가 `starting`이라 상태를 바꾸지 않는다(`Start{change: None}`)
    pub(super) fn claim_resumed_boot(&self) -> Option<ResumedStart> {
        match self.plan() {
            Plan::Start { generation, change, done, wait: _ } => Some(ResumedStart { generation, change, done }),
            Plan::Ready | Plan::Wait(_) | Plan::Stopped => None,
        }
    }

    /// 만들 때 정해 바뀌지 않는 저장 값(다시 켜기가 새 켜기 값에 옮긴다). 기억한 Git은 가변 기억(`git_memory`)에 있어 여기서는 비어 있다
    pub(super) fn persist_base(&self) -> PersistBase {
        PersistBase {
            preview_token: self.persist.preview_token.clone(),
            git: None,
            source_dirty_files: self.persist.source_dirty_files,
            state_dir: self.persist.state_dir.clone(),
            local_work_dir: self.persist.local_work_dir.clone(),
            author: self.persist.author.clone(),
        }
    }

    pub fn baselines(&self) -> &Baselines {
        &self.baselines
    }

    /// 종료 신호(`session.stop.abort()`): 켜는 중인 작업을 취소한다. 기다리지 않는다
    pub(super) fn cancel(&self) {
        self.cancel.cancel();
        // 신호를 올린 뒤에 감시를 끊는다(`Watchers::start`가 같은 순서를 전제로 한다)
        self.watchers.cancel_all();
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// 종료 신호(`session.stop.signal`). 변경 전 기준 만들기가 기다리는 세 신호의 하나다
    pub(super) fn stop_signal(&self) -> &Cancel {
        &self.cancel
    }

    /// 종료 신호의 공유 쥠(`session.stop.signal`). 게이트 호스트가 같은 신호를 쥐어야 해서 `Arc`로 준다(H6e-1)
    pub fn stop_arc(&self) -> Arc<Cancel> {
        self.cancel.clone()
    }

    /// 이 세션과 그 실행의 신호 셋을 게이트 호스트에 줄 `GateSignals`로 만든다(H6e-1). 셋 모두 복사본이 아니라 같은 `Arc`다
    pub fn gate_signals(&self, run: &super::terminal_run::ActiveRun) -> jangseung_io::gate_host::GateSignals {
        super::turn_signals::gate_signals(&self.cancel, run)
    }

    /// 감시가 찾은 위반을 담는다(열린 실행이 없을 때). 이미 담긴 것이 있으면 새것이 덮고 앞의 것을 돌려준다(Node `session.pendingViolation = reason`)
    pub fn put_pending_violation(&self, reason: &str) -> Option<String> {
        self.pending_violation.put(reason)
    }

    /// 담긴 위반을 가져가며 비운다. 두 곳이 동시에 불러도 하나만 받는다
    pub fn take_pending_violation(&self) -> Option<String> {
        self.pending_violation.take()
    }

    /// 담긴 위반이 있는가(가져가지 않는다: `turnEndFacts`의 읽기)
    pub fn has_pending_violation(&self) -> bool {
        self.pending_violation.is_set()
    }

    /// 담긴 위반을 지운다(세션이 멈출 때, Node `clear_violation`)
    pub fn clear_pending_violation(&self) {
        self.pending_violation.clear();
    }

    pub(super) fn watchers(&self) -> &Watchers {
        &self.watchers
    }

    pub(super) fn state(&self) -> &Arc<SessionState> {
        &self.state
    }

    /// 세션이 읽은 프로젝트 값(`session.project`). 관문의 안내 글이 서비스 이름·도구 목록을 읽는다. 받은 값은 그 뒤 `reload_project`가 갈아 끼워도 바뀌지 않는다
    pub fn project(&self) -> Arc<JsValue> {
        self.project.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// studio.yaml을 다시 읽어 세션의 프로젝트 값을 갈아 끼운다(`reloadSessionProject`). 읽었으면 `true`.
    /// 못 읽으면 옛 값을 그대로 두고, 조용히 넘어가지 않도록 `notice` 이벤트를 남기고 `false`다(Node 글 그대로: 오류 글은 `SpecError.message`, 항목은 줄마다 `  - `).
    /// 다시 읽은 값이 켜기 거름(`screen_project`)에 걸려도 값은 갈아 끼운다: 거름은 다음 실행 열기가 다시 본다(이 조각은 잇지 않는다).
    /// 서비스 선택(`selection`)은 프로젝트 값과 따로 쥐므로 Node가 `offServices`를 옮겨 붙이던 일은 필요 없다. 카드 실행 맥락(`terminalTaskContext`)은 이 엔진이 열지 않는다.
    /// 이벤트 기록은 `updatedAt`만 바꾼다. 저장은 부르는 쪽 몫이다(Node의 `emit`은 저장을 예약하지만 이 도우미는 저장 파일을 쓰지 않는다)
    pub async fn reload_project(&self, shared: &Shared, id: &str) -> bool {
        let root = self.project().prop("root").and_then(JsValue::as_str).map(str::to_owned);
        let failure = match root {
            None => "프로젝트 루트를 알 수 없습니다".to_owned(),
            Some(root) => match jangseung_io::spec_load::load_project(&root).await {
                Ok(project) => {
                    *self.project.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(project);
                    return true;
                }
                Err(failure) => spec_failure_text(failure),
            },
        };
        if let Err(reason) = super::session_effects::emit_notice(shared, id, &format!("studio.yaml을 다시 읽지 못해 이전 설정으로 계속합니다: {failure}")) {
            eprintln!("[b-studio] 세션 {id}의 알림을 기록하지 못했습니다: {reason}");
        }
        false
    }

    /// 훅으로 온 CLI 대화를 기억한다(`session.terminalConversation = { cli, id }`). 같은 CLI의 같은 id면 바꾸지 않고 `false`다(저장할 것이 없다)
    pub(super) fn note_terminal_conversation(&self, cli: &str, id: &str) -> bool {
        let mut slot = lock(&self.terminal_conversation);
        if slot.as_ref().is_some_and(|(have_cli, have_id)| have_cli == cli && have_id == id) {
            return false;
        }
        *slot = Some((cli.to_owned(), id.to_owned()));
        true
    }

    /// 세션 합계에 더한 요청을 장부에 넣는다(`noteAgentUsage((session.agentLedger ??= newAgentLedger()), request)`)
    pub(super) fn note_agent_usage(&self, call: &jangseung_session::terminal::telemetry::ModelCall) {
        lock(&self.agent_ledger).get_or_insert_with(Default::default).note_usage(call);
    }

    /// 터미널 CLI의 활동 기록(`session.terminalActivity`). 쥐는 동안 다른 잠금을 잡지 않는다
    pub fn activity(&self) -> MutexGuard<'_, super::terminal_activity::Activity> {
        lock(&self.activity)
    }

    /// 에이전트 내역(`sessionTerminalAgents`)의 행. 요청을 하나도 받지 않았으면 없다(`None`). `main_working`은 메인 행의 상태다
    pub fn agent_rows(&self, main_working: bool) -> Option<Vec<JsValue>> {
        let rows = lock(&self.agent_ledger).as_ref()?.rows(main_working);
        (!rows.is_empty()).then_some(rows)
    }

    /// 샌드박스를 띄우기 시작한 시각(`session.bootingSince`)
    pub fn booting_since(&self) -> Option<String> {
        lock(&self.booting_since).clone()
    }

    /// `applyStatus`의 `if (status !== 'starting') delete session.bootingSince`와 켜기 시작 때의 `session.bootingSince = new Date().toISOString()`: `starting`이 되면 처음 시각만 남기고 아니면 지운다
    pub(super) fn note_booting(&self, starting: bool) {
        let mut since = lock(&self.booting_since);
        if starting {
            since.get_or_insert_with(super::cleanup::iso_now);
        } else {
            *since = None;
        }
    }

    /// 저장 파일에 실을 장부(`serializeAgentLedger`). 요청을 하나도 받지 않았으면 없다
    fn agent_ledger_value(&self) -> Option<JsValue> {
        lock(&self.agent_ledger).as_ref().map(super::terminal_agents::AgentLedger::to_value)
    }

    /// 지금 기억하는 CLI 대화(CLI 종류, 대화 id)
    pub(super) fn terminal_conversation(&self) -> Option<(String, String)> {
        lock(&self.terminal_conversation).clone()
    }

    /// 게이트를 거친 체크포인트 sha(`session.gatedCheckpoints ?? []`). 복제본이다
    pub fn gated_checkpoints(&self) -> Vec<String> {
        lock(&self.checkpoint_memory).gated.clone()
    }

    /// 게이트를 거친 체크포인트를 더한다. 40자리 소문자 16진수가 아니면 더하지 않는다(저장 파일을 읽는 쪽이 어차피 버린다). 더했으면 `true`
    pub(super) fn add_gated_checkpoint(&self, sha: &str) -> bool {
        if !super::checkpoint_state::is_sha(sha) {
            return false;
        }
        lock(&self.checkpoint_memory).gated.push(sha.to_owned());
        true
    }

    /// 마지막으로 게이트를 통과한 실행의 검사 결과(`session.lastGateChecks`). 없으면 아직 통과한 실행이 없다
    pub fn last_gate_checks(&self) -> Option<Vec<JsValue>> {
        lock(&self.checkpoint_memory).last_gate_checks.clone()
    }

    /// `if (passed.checks) session.lastGateChecks = passed.checks`: 받은 것으로 바꾼다. 없는 값으로 지우지 않는다(Node도 지우지 않는다)
    pub fn note_last_gate_checks(&self, checks: Vec<JsValue>) {
        lock(&self.checkpoint_memory).last_gate_checks = Some(checks);
    }

    /// 열린 터미널 실행의 자리(`session.run`, ADR-281)
    pub(super) fn run_slot(&self) -> &super::terminal_run::RunSlot {
        &self.run_slot
    }

    /// `session.terminalUsageSilent === true`
    /// 정체 감시 표시. 감시를 띄우는 쪽과 끝내는 쪽만 쓴다(`terminal_run::EngineRunHost::start_stall_watch`)
    pub(super) fn stall_watch(&self) -> &AtomicBool {
        &self.stall_watch
    }

    pub(super) fn usage_silent(&self) -> bool {
        self.usage_silent.load(Ordering::SeqCst)
    }

    /// 텔레메트리 처리의 기억(`session.countedUsageIds`·`seenUsageIds`·`terminalRun`·`ownerUnsaved`)
    pub(super) fn telemetry_memory(&self) -> &super::terminal_telemetry::TelemetryMemory {
        &self.telemetry
    }

    /// 기억한 변경 크기(`session.changeSize`). 보이는 쪽(desk·상태)은 `sha`가 지금 최신 체크포인트와 같을 때만 보여 준다(옛 `sessionChangeSize`)
    pub fn change_size(&self) -> Option<ChangeSizeView> {
        lock(&self.change_size).clone()
    }

    /// 시험 결과의 메모리 기록과 사이드카 쓰기 차례(H6d-4, `session.testResults`)
    pub fn test_reports(&self) -> &super::test_reports_run::TestReportsState {
        &self.test_reports
    }

    /// 병합 미리보기의 "도는 중" 표시(H6d-3b)
    pub fn merge_preview_slot(&self) -> &super::merge_preview_run::PreviewSlot {
        &self.merge_preview
    }

    /// 요구사항 이슈 동기화 알림을 낼 차례인가. 처음 부른 쪽만 `true`다(세션마다 한 번, H6d-5)
    pub(super) fn claim_issue_sync_notice(&self) -> bool {
        !self.issue_sync_notified.swap(true, Ordering::SeqCst)
    }

    /// 알림을 내지 못했으면 다음 체크포인트가 다시 낼 수 있게 돌려놓는다
    pub(super) fn release_issue_sync_notice(&self) {
        self.issue_sync_notified.store(false, Ordering::SeqCst);
    }

    /// 시크릿 가림 알림 표시를 바꾸고 앞 값을 돌려준다(#1879). `true`로 바꿨는데 앞 값이 `false`였던 쪽만 알린다
    pub(super) fn set_secrets_unredacted_noticed(&self, noticed: bool) -> bool {
        self.secrets_unredacted_noticed.swap(noticed, Ordering::SeqCst)
    }

    /// 마지막으로 시크릿 선언을 다시 읽은 때의 studio.yaml 지문(#1879)
    pub(super) fn secret_spec_stamp(&self) -> Option<String> {
        lock(&self.secret_spec_stamp).clone()
    }

    pub(super) fn set_secret_spec_stamp(&self, stamp: String) {
        *lock(&self.secret_spec_stamp) = Some(stamp);
    }

    /// 변경 크기 기억을 바꾸고 앞 값을 돌려준다(`const before = session.changeSize; session.changeSize = view`)
    pub(super) fn replace_change_size(&self, view: Option<ChangeSizeView>) -> Option<ChangeSizeView> {
        std::mem::replace(&mut *lock(&self.change_size), view)
    }

    /// `session.terminalUsageSilent = true | undefined`
    pub(super) fn set_usage_silent(&self, silent: bool) {
        self.usage_silent.store(silent, Ordering::SeqCst);
    }

    /// 마지막으로 받은 요청 글을 기억한다(`session.terminalLabel = prompt`). 도구가 여는 실행의 이름이 된다
    pub(super) fn set_terminal_label(&self, label: &str) {
        lock(&self.terminal_memory).label = Some(label.to_owned());
    }

    /// 기억한 마지막 요청 글
    pub fn terminal_label(&self) -> Option<String> {
        lock(&self.terminal_memory).label.clone()
    }

    /// 되돌려진 변경의 알림을 쌓는다(`session.terminalNotes.push`). 닫는 쪽(H6)이 쓴다
    pub fn push_terminal_note(&self, note: &str) {
        lock(&self.terminal_memory).notes.push(note.to_owned());
    }

    /// 쌓인 알림을 모두 꺼낸다(`session.terminalNotes?.splice(0) ?? []`)
    pub(super) fn take_terminal_notes(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.terminal_memory).notes)
    }

    /// 지금 기억한 Git(`session.git`). 없으면 Git 상태를 읽지 못한 채 만든 세션이다. 복제본이다(기억이 바뀌어도 받은 값은 그대로다)
    pub fn git_memory(&self) -> Option<GitMemory> {
        lock(&self.git).clone()
    }

    /// b-studio가 스스로 HEAD를 움직인 자리마다 기억해 두는 Git 상태를 맞춘다(`rememberGit`, 이슈 #699). 인자는 판정 코어(`decide_remember`)가 받는 것과 같다:
    /// `head`·`branch`는 방금 읽은 상태(읽지 못했으면 `None`), `created`는 b-studio가 방금 만든 커밋·복원 대상이다(있으면 지금 HEAD를 다시 읽은 값이 아니라 그것을 기억한다).
    /// 읽지 못했거나 분리된 HEAD면 기억하지 않고(**여는 쪽**이라 모르면 건드리지 않는다) 아무것도 예약하지 않는다. 원격 주소는 그대로 둔다(빈 글자는 Node처럼 버린다).
    /// **갱신은 저장 예약과 짝이다**: 바뀌었으면 같은 호출에서 저장을 예약하고 그 작업을 돌려준다(시험이 끝을 기다린다)
    pub fn remember_git(self: &Arc<Self>, shared: &Shared, id: &str, head: Option<&str>, branch: Option<&str>, created: Option<&str>) -> Remembered {
        let Some(memory) = head.and_then(|head| jangseung_session::git_realign::decide_remember(head, branch, created)) else {
            return Remembered { remembered: false, persist: None };
        };
        self.set_git_memory(memory);
        Remembered { remembered: true, persist: super::session_effects::schedule_persist(self, shared, id) }
    }

    /// 기억한 Git을 `memory`로 바꾼다(원격 주소는 그대로, 빈 글자는 버린다). 저장은 예약하지 않는다: 부르는 쪽이 한다.
    /// 체크포인트 저장은 이것을 **표 잠금을 쥔 채** 부른다(`record_checkpoint_with_memory`): 스냅샷의 체크포인트 목록과 이 기억이 같은 잠금 안에서 함께 바뀐다(H6d-2b, 결정 D3).
    /// 잠금 순서는 표 → 기억이다(기억의 잠금은 잎이다)
    pub(super) fn set_git_memory(&self, memory: jangseung_session::git_realign::Memory) {
        let mut git = lock(&self.git);
        let origin_url = git.as_ref().and_then(|have| have.origin_url.clone()).filter(|url| !url.is_empty());
        *git = Some(GitMemory { branch: memory.branch, last_checkpoint: memory.last_checkpoint, origin_url });
    }

    /// 만들 때 시크릿 값을 받았는가(시크릿 훅과 게이트 효과가 같은 값을 본다)
    pub(super) fn has_secrets(&self) -> bool {
        self.has_secrets
    }

    /// 체크포인트 저장소의 훅 세트(`excludedFiles`·`backupIdentity`·`findSecrets`·`redact`·`onCommitted`, H6a-1). 시크릿 값을 넣어 만든 세션이면 시크릿 훅은 답하지 않는다(빈 목록으로 읽지 않는다)
    pub fn checkpoint_hook(&self, on_committed: Option<super::checkpoint_hooks::OnCommitted>) -> jangseung_io::checkpoint_remote::Hook {
        super::checkpoint_hooks::checkpoint_hook(self.backup_ids.clone(), self.has_secrets, on_committed)
    }

    /// 이 세션의 샌드박스 id. 터미널의 감시가 이 이름으로 등록된다
    pub(super) fn sandbox_id(&self) -> &str {
        &self.sandbox_id
    }

    /// 만들 때 정한 샌드박스 제공자(`session.sandbox.provider`)
    pub(super) fn provider(&self) -> &'static str {
        self.provider
    }

    /// 만들 때 정한 서비스 선택(켜기가 `up`에 넘기는 같은 목록)
    pub(super) fn selection(&self) -> &ServiceSelection {
        &self.selection
    }

    /// 켜기가 쓰는 샌드박스(마스크·포트 상태를 쥔다). 켜는 동안과 재시작하는 동안 잠겨 있다(ADR-296)
    pub(super) fn created(&self) -> &tokio::sync::Mutex<CreatedSandbox> {
        &self.created
    }

    /// 내릴 때 쓰는 샌드박스(ADR-266)
    pub(super) fn base(&self) -> &CreatedSandbox {
        &self.base
    }

    /// 저장 파일이 있는 세션 상태 폴더(작업 복사본 방식은 작업 복사본, 내 폴더 방식은 세션 폴더)
    pub(super) fn state_dir(&self) -> &str {
        &self.persist.state_dir
    }

    /// 폴더 변경 알림이 기억하는 compose 설정(`local_relay`)
    pub(super) fn relay_config(&self) -> &tokio::sync::Mutex<Option<String>> {
        &self.relay_config
    }

    /// 내 폴더 방식 세션인가(`snapshot.workspace === 'local'`, 만들 때 정했다)
    pub fn is_local(&self) -> bool {
        self.persist.local_work_dir.is_some()
    }

    /// 검증 안 된 에이전트 변경 기억(`session.keptAgentChanges`). 작업 복사본 방식은 늘 비어 있다
    pub fn kept_agent_changes(&self) -> Vec<String> {
        lock(&self.kept_agent_changes).clone()
    }

    /// 기억을 바꾼다. 작업 복사본 방식에는 적지 않는다(Node의 `keepAgentChanges`·`saveLocalEdits`는 내 폴더 방식에서만 적는다). 저장은 부르는 쪽이 예약한다
    pub(super) fn set_kept_agent_changes(&self, kept: Vec<String>) {
        if self.is_local() {
            *lock(&self.kept_agent_changes) = kept;
        }
    }

    /// 내 폴더 방식에서 사용자 폴더 자리가 만들 때의 그 폴더인가(링크를 푼 실제 위치가 같은 폴더). 사용자 폴더를 git으로 읽거나 되돌리기·버리기·커밋하기 **전에** 본다.
    /// **막는 쪽**이다: 지금 자리를 읽지 못하거나(없는 경로·권한), 링크를 풀면 다른 곳이거나, 폴더가 아니거나(파일), 만들 때 자리를 읽지 못했으면 `Err`다.
    /// 자리가 바뀐 채로 git을 부르면 git이 링크 너머의 다른 폴더를 작업 트리로 읽어 그 폴더를 되돌리거나 추적 안 된 파일을 지운다. 확인과 git 호출 사이의 바꿔치기는 막지 못한다(남긴 한계, ADR-353).
    /// 작업 복사본 방식은 늘 `Ok`다(작업 폴더가 세션 폴더다)
    pub fn local_folder_unchanged(&self) -> Result<(), String> {
        let Some(work_dir) = self.persist.local_work_dir.as_deref() else { return Ok(()) };
        local_folder_at(work_dir, self.local_work_real.as_deref())
    }

    /// 프로젝트 파일이 있는 작업 트리(`snapshot.workDir`): 내 폴더 방식은 사용자 폴더, 작업 복사본 방식은 세션 상태 폴더(작업 복사본)다.
    /// CLI의 작업 폴더·같은 폴더 확인·발행 기록 읽기처럼 **프로젝트 파일**을 보는 자리가 쓴다. 저장 파일·산출물·시험 결과 파일·세션 홈은 `state_dir`이다(Node도 세션 폴더).
    /// 내 폴더 방식에서 이 경로를 읽기 전에는 `local_folder_unchanged`를 먼저 본다
    pub(super) fn work_tree(&self) -> &str {
        self.persist.local_work_dir.as_deref().unwrap_or(&self.persist.state_dir)
    }

    /// 폴더 자리를 먼저 보고 연 체크포인트 저장소. 작업 트리를 읽는 git(바뀐 파일·지문·커밋)은 이것으로 연다(막는 쪽: 자리가 바뀌었으면 git을 부르지 않는다, #1883).
    /// 확인과 git 호출 사이의 바꿔치기는 막지 못한다(ADR-353의 남긴 한계)
    pub(super) fn checked_repo(&self) -> Result<jangseung_io::checkpoint_remote::Repo, String> {
        self.local_folder_unchanged()?;
        Ok(self.repo())
    }

    /// 이 세션의 체크포인트 저장소(`session.checkpoints`). 만들 때 정한 작성자로 연다.
    /// 내 폴더 방식은 사용자 폴더를 작업 트리로, 세션 폴더의 `.git`을 저장소로 연다(Node: `new CheckpointStore(workDir, { author, gitDir })`, 생성 파일 제공자 없음)
    pub(super) fn repo(&self) -> jangseung_io::checkpoint_remote::Repo {
        match &self.persist.local_work_dir {
            Some(work_dir) => super::terminal_verification::local_session_repo(work_dir, &self.persist.state_dir, &self.persist.author),
            None => super::terminal_verification::session_repo(&self.persist.state_dir, &self.persist.author),
        }
    }

    /// 체크포인트 저장소를 그대로 여는 `RepoOpener`(만들 때 정한 작성자). 내 폴더 방식은 `repo`와 같은 저장소다
    pub(super) fn repo_opener(&self) -> super::terminal_verification::RepoOpener {
        match &self.persist.local_work_dir {
            Some(work_dir) => {
                // 열 때마다 폴더 자리를 본다: 만든 읽기를 나중에 불러도 자리가 바뀌었으면 git을 부르지 않는다(확인하는 쪽과 읽는 쪽이 같은 규칙, #1883)
                let (work_dir, state_dir, author, expected) = (work_dir.clone(), self.persist.state_dir.clone(), self.persist.author.clone(), self.local_work_real.clone());
                Arc::new(move || {
                    local_folder_at(&work_dir, expected.as_deref())?;
                    Ok(super::terminal_verification::local_session_repo(&work_dir, &state_dir, &author))
                })
            }
            None => super::terminal_verification::session_repo_opener(&self.persist.state_dir, self.persist.author.clone()),
        }
    }

    /// 지금(또는 마지막) 켜기의 끝 신호. 켠 적이 없으면 없다. 켜기 작업이 어떤 끝이든(정상·패닉·버려짐) `true`가 된다
    pub(super) fn boot_done(&self) -> Option<watch::Receiver<bool>> {
        lock(&self.slot).current.clone()
    }

    /// 저장 쓰기가 모두 끝나기를 기다린다(`persist_lock`을 한 번 쥐었다 놓는다). 세션을 표에서 뺀 **뒤에** 부르면 이미 시작한 쓰기는 끝났고
    /// 새 쓰기는 표에 세션이 없어 파일을 쓰지 않는다: 지운 세션 폴더를 되살리지 못한다(ADR-266)
    pub(super) fn quiesce_persist(&self) {
        drop(lock(&self.persist_lock));
    }

    fn request(&self) -> BootRequest {
        BootRequest { services: Some(self.selection.selected.clone()) }
    }

    /// 켜기 전 거름. **상태 코어를 건드리기 전에** 본다(걸리면 아무것도 바뀌지 않는다). 거름이 보는 프로젝트와 켜기 모듈이 쓰는 프로젝트는 같은 값이다(`self.project`).
    /// 내 폴더 방식도 같은 거름을 지난다(ADR-355): Node의 켜기는 두 방식이 같고, 다른 것은 켠 뒤 파일 감시의 폴더 변경 알림(`local_relay`)뿐이다
    pub(super) fn screen(&self) -> Result<(), BootRunError> {
        if let Err(reasons) = screen_project(&self.project(), &self.request()) {
            return Err(BootRunError::Unsupported(format!("이 프로젝트는 Rust 엔진이 아직 켜지 못합니다: {}", reasons.join("; "))));
        }
        if self.has_secrets {
            return Err(BootRunError::Unsupported("이 프로젝트는 Rust 엔진이 아직 켜지 못합니다: 시크릿 값을 넣어 만든 샌드박스입니다".to_owned()));
        }
        // 켜는 중이면 `created`가 잠겨 있다(그 켜기는 `Wait`로 간다). 잠겨 있지 않은데 표시가 남았으면 앞선 켜기가 중간에 끊긴 것이다: 포트·마스크 상태를 알 수 없어 다시 켜지 않는다
        if let Ok(created) = self.created.try_lock() {
            if created.boot_in_flight() {
                return Err(BootRunError::Unsupported("이 프로젝트는 Rust 엔진이 아직 켜지 못합니다: 앞선 켜기가 중간에 끊겨 포트·마스크 상태를 알 수 없습니다".to_owned()));
            }
        }
        Ok(())
    }

    /// 상태 코어에 켜기를 요청한다(`life.requestBoot()`). 슬롯 잠금을 쥔 채 요청해 "시작"과 "그 켜기의 신호 등록"이 한 번에 된다(그 사이에 온 두 번째 호출이 신호를 못 찾지 않게)
    fn plan(&self) -> Plan {
        let mut slot = lock(&self.slot);
        match self.state.request_boot() {
            CoreRequest::Ready => Plan::Ready,
            CoreRequest::Stopped => Plan::Stopped,
            CoreRequest::Wait => Plan::Wait(slot.current.clone()),
            CoreRequest::Start { generation, change } => {
                let (done, wait) = watch::channel(false);
                slot.current = Some(wait.clone());
                // 새 켜기다: 앞선 켜기의 플랫폼 실패 표시는 이 켜기에 적용되지 않는다
                slot.platform = None;
                Plan::Start { generation, change, done, wait }
            }
        }
    }

    fn set_platform(&self, generation: u64, platform: bool) {
        lock(&self.slot).platform = Some((generation, platform));
    }

    fn platform_of(&self, generation: u64) -> bool {
        lock(&self.slot).platform.is_some_and(|(at, platform)| at == generation && platform)
    }

    /// 지금 상태를 저장 파일에 쓴다(`persistState` + `writeSession`). 쓰기는 차례로 이어지고, 쓸 바이트는 **쓰기를 시작할 때** 만든다(같은 시점의 스냅샷과 기록)
    pub(super) fn persist_now(&self, shared: &Shared, id: &str, name: TempName) -> Result<(), String> {
        let _turn = lock(&self.persist_lock);
        let bytes = {
            let table = locked(shared);
            let entry = table.get(id).ok_or("표에 세션이 없습니다")?;
            // 다시 켜기(ADR-347)가 새 켜기 값으로 바꿔 끼운 뒤의 옛 켜기 값은 쓰지 않는다: 새 스냅샷을 옛 샌드박스 id와 함께 써서 복구가 엉뚱한 샌드박스를 치우게 하지 않는다.
            // 표가 아직 켜기 값을 쥐지 않았으면(만드는 중) 이 켜기 값의 것이다
            if entry.live_boot().is_some_and(|current| !std::ptr::eq(Arc::as_ptr(&current), self)) {
                return Err("이 세션은 다시 켜져 새 켜기 값이 저장합니다(옛 켜기 값의 늦은 저장은 쓰지 않았습니다)".to_owned());
            }
            let saved_at = match entry.updated_at() {
                Some(JsValue::Str(text)) => text.clone(),
                _ => return Err("저장 시각을 읽지 못했습니다".to_owned()),
            };
            let conversation = self.terminal_conversation();
            let git = self.git_memory();
            let gated = self.gated_checkpoints();
            let kept = self.kept_agent_changes();
            let ledger = self.agent_ledger_value();
            let input = PersistedInput {
                agent_ledger: ledger.as_ref(),
                terminal_conversation: conversation.as_ref().map(|(cli, id)| (cli.as_str(), id.as_str())),
                snapshot: entry.snapshot(),
                saved_at: &saved_at,
                pid: std::process::id(),
                source_dirty_files: self.persist.source_dirty_files,
                sandbox_id: &self.sandbox_id,
                provider: self.provider,
                preview_token: &self.persist.preview_token,
                git: git.as_ref(),
                kept_agent_changes: &kept,
                gated_checkpoints: &gated,
            };
            persisted_session_bytes_with(&input, entry.record()).map_err(|failure| match failure {
                ReadFailure::Unknown(reason) => reason,
                ReadFailure::Failed { message, .. } => message,
            })?
        };
        write_file_atomic(&session_file(Path::new(&self.persist.state_dir)), &bytes, None, name)
    }
}

// ───────────────────────── 켜기 작업 ─────────────────────────

/// 어떤 끝이든(정상·패닉·작업이 버려짐) 기다리는 쪽을 깨운다
struct DoneGuard(watch::Sender<bool>);

impl Drop for DoneGuard {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

struct Run {
    shared: Shared,
    id: String,
    boot: Arc<LiveBoot>,
    config: SandboxConfig,
    options: BootOptions,
    generation: u64,
    /// 상태 코어에 끝을 알렸는가(패닉 껍데기가 두 번 알리지 않게)
    finished: AtomicBool,
    /// 시험용: 첫 알림에서 패닉한다
    panic_on_first_event: bool,
    first_event: AtomicBool,
    /// 시험용: 첫 `probing` 알림(준비 확인 안)에서 패닉한다
    panic_on_probe: bool,
    first_probe: AtomicBool,
    pause: Option<Arc<FinishPause>>,
    /// 시험용: ready 뒤 감시가 첫 걸음에서 패닉한다
    panic_in_watch: bool,
    /// 시험용: 폴더 변경 알림이 첫 묶음에서 패닉한다
    panic_in_relay: bool,
    /// 다시 켜기의 켜기(`boot(session, generation, resumed)`)면 그 값. 켜기 시작 알림(notice)을 내지 않고, 켜진 뒤 ready 앞에서 `resumed` 이벤트를 낸다
    resumed: Option<ResumeInfo>,
}

/// 다시 켜기가 상태 코어에서 미리 받은 켜기 시작
pub(super) struct ResumedStart {
    generation: u64,
    change: Option<Change>,
    done: watch::Sender<bool>,
}

/// 다시 켜기가 켜기에 넘기는 값(Node `BootResume`). DB 복원 기준점(`databaseFrom`)은 쓰지 않는다: 켜기 거름이 `databases` 선언을 거절해 복원할 DB가 없다
#[derive(Debug, Clone)]
pub struct ResumeInfo {
    /// 이어서 시작하는 체크포인트(`list[0]`, 다시 켜기가 버리기 뒤에 읽은 목록의 첫 항목)
    pub head: JsValue,
    /// 마지막 체크포인트로 돌아가며 버린 파일
    pub discarded: Vec<String>,
    /// 버린 변경의 보관본(`{id, createdAt, files}`). 버린 것이 없으면 없다
    pub backup: Option<JsValue>,
}

impl ResumeInfo {
    /// `{ type: 'resumed', checkpoint: head, discarded, databases: [], restarted: [], backup }`. 키 순서는 Node의 객체와 같고 `backup`이 없으면 빠진다
    fn event(&self) -> JsValue {
        object(vec![
            ("type", Some(JsValue::str("resumed"))),
            ("checkpoint", Some(self.head.clone())),
            ("discarded", Some(JsValue::Arr(self.discarded.iter().cloned().map(JsValue::Str).collect()))),
            ("databases", Some(JsValue::Arr(Vec::new()))),
            ("restarted", Some(JsValue::Arr(Vec::new()))),
            ("backup", self.backup.clone()),
        ])
    }
}

impl Run {
    fn emit(&self, event: &JsValue, at: String) {
        let mut table = locked(&self.shared);
        // 멈추기가 시작됐거나 서버가 끝나는 중이면 이 켜기의 알림은 늦은 결과다: 멈춘 세션의 기록과 스냅샷을 바꾸지 않는다.
        // 표 잠금 안에서 본다: 멈추기의 `mark_services_stopped`는 취소 신호를 올린 뒤 이 잠금을 잡으므로, 이 확인을 지난 알림은 그 앞에서 끝나 거기서 덮이고 뒤에 오는 알림은 여기서 걸린다(ADR-266)
        if self.silent() {
            return;
        }
        if let Some(entry) = table.entry_mut(&self.id) {
            // Node는 기록에 쌓지 못해도 구독자에게 그대로 전달한다. 이 엔진은 기록에 쌓지 못한 사실을 로그에 남긴다
            if let Err(reason) = entry.emit_event(event, at) {
                eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
            }
        }
    }

    fn emit_now(&self, pairs: Vec<(&str, Option<JsValue>)>) {
        self.emit(&object(pairs), iso_now());
    }

    /// `applyStatus`: 상태가 바뀐 것을 스냅샷에 옮기고 `status` 이벤트를 낸다. 옮겼으면 `true`(늦은 변화라 건너뛰었거나 표에 세션이 없으면 `false`).
    /// `ready`가 되면 감시를 켜는 것은 부른 쪽(`finish`)이다
    fn apply_status(&self, change: &Change) -> bool {
        let mut table = locked(&self.shared);
        // 코어에 끝을 알린 뒤 여기까지 오는 사이에 다음 켜기가 시작됐으면(세대가 올랐으면) 이 변화는 늦은 것이다: 거울·이벤트에 쓰지 않는다.
        // 쓰면 다음 켜기의 `starting` 거울을 `failed`가 덮어 거울은 failed인데 코어는 starting이 된다. 표 잠금을 쥔 채 확인하므로, 다음 켜기의 `request_boot`가
        // 이 확인보다 먼저면 건너뛰고 나중이면 그 켜기의 `apply_status`가 표 잠금을 기다려 이 뒤에 쓴다(세대는 `request_boot`의 시작과 `begin_stop`에서만 오른다)
        if self.boot.state.generation() != self.generation {
            return false;
        }
        let Some(entry) = table.entry_mut(&self.id) else { return false };
        if let Err(reason) = mirror_status(entry, change) {
            eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
        }
        true
    }

    /// `applyStatus`의 ready 갈래: 로그 따라가기와 사용량 감시를 켠다(`followLogs(session, 100)`·`watchUsage`). 파일 감시는 `start_file_watch`가 켠다.
    /// 감시가 켜지지 못해도(취소됐다) 세션 상태는 그대로다
    fn start_watchers(&self) {
        let compose = self.boot.base().compose_ref(self.config.docker_bin());
        let ctx = WatchCtx {
            shared: self.shared.clone(),
            id: self.id.clone(),
            boot: self.boot.clone(),
            compose,
            override_path: self.boot.base().override_path.clone(),
            managed: managed_names(&self.boot.project()),
            stats_timeout_ms: self.options.stats_timeout_ms,
            usage_interval: self.options.usage_interval,
            panic: self.panic_in_watch,
        };
        self.boot.watchers.start(ctx);
    }

    /// `applyStatus`의 ready 갈래의 `watchFiles`(ADR-346): 프로젝트 루트의 지금 모습을 훑은 뒤 파일 감시를 켠다.
    /// 루트를 모르거나 읽지 못하면 서버 로그만 남기고 감시 없이 이어 간다(Node: `watchProjectFiles`가 던지면 로그만). 세션 상태는 그대로다
    async fn start_file_watch(&self) {
        let Some(root) = self.boot.project().prop("root").and_then(JsValue::as_str).map(std::path::PathBuf::from) else {
            eprintln!("[b-studio] 세션 {}의 프로젝트 루트를 몰라 파일 변경을 감시하지 않습니다", self.id);
            return;
        };
        let seen = match super::file_watch::first_scan(&root).await {
            Ok(seen) => seen,
            Err(reason) => {
                eprintln!("[b-studio] 세션 {}의 파일 변경을 감시하지 못했습니다: {reason}", self.id);
                return;
            }
        };
        // 내 폴더 방식이면 감시가 만들거나 지운 경로를 개발 서버에 알린다(`relayChanges`, ADR-355). 작업 복사본 방식은 알리지 않는다
        let relay = self.boot.is_local().then(|| super::local_relay::RelayCtx {
            compose: self.boot.base().compose_ref(self.config.docker_bin()),
            override_path: self.boot.base().override_path.clone(),
            managed: self.boot.relay_managed.clone(),
            cwd: std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_else(|_| "/".to_owned()),
            panic: self.panic_in_relay,
        });
        let ctx = super::file_watch::FileWatchCtx {
            shared: self.shared.clone(),
            id: self.id.clone(),
            boot: self.boot.clone(),
            root,
            poll: self.options.file_poll,
            debounce: self.options.file_debounce,
            panic: self.panic_in_watch,
            relay,
        };
        self.boot.watchers.start_files(ctx, seen);
    }

    /// `onServiceStatus`
    fn on_service_status(&self, service_name: &str, phase: ServicePhase) {
        let mut table = locked(&self.shared);
        if self.silent() {
            return;
        }
        let Some(entry) = table.entry_mut(&self.id) else { return };
        if let Err(reason) = apply_service_status(entry, service_name, phase) {
            eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
        }
    }

    /// `boot`의 알림 콜백(`onStatus`·`onTransientRetry`·`onBootNetwork`)
    fn on_event(&self, event: BootEvent) {
        if self.panic_on_first_event && !self.first_event.swap(true, Ordering::SeqCst) {
            panic!("시험이 시킨 패닉: 켜기");
        }
        if self.panic_on_probe && matches!(event, BootEvent::Status { phase: ServicePhase::Probing { .. }, .. }) && !self.first_probe.swap(true, Ordering::SeqCst) {
            panic!("시험이 시킨 패닉: 준비 확인");
        }
        match event {
            BootEvent::Status { service, phase } => self.on_service_status(&service, phase),
            BootEvent::TransientRetry { service, reason } => {
                let text = format!("[jangseung] {service} 서비스가 일시 오류로 죽어 한 번 더 띄웁니다: {reason}");
                self.emit_now(vec![("type", Some(JsValue::str("log"))), ("service", Some(JsValue::str(service))), ("text", Some(JsValue::Str(text))), ("at", Some(JsValue::Str(iso_now())))]);
            }
            BootEvent::BootNetwork { json } => {
                // 읽을 수 없는 값은 Node에서도 일어나지 않는다(켜기 모듈이 만든 값). 알림을 받는 쪽의 오류는 삼킨다(켜기 모듈이 같게 한다)
                let Ok(network) = js_json::parse(&json) else { return };
                {
                    let mut table = locked(&self.shared);
                    if self.silent() {
                        return;
                    }
                    if let Some(entry) = table.entry_mut(&self.id) {
                        if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
                            snapshot.set("bootNetwork", network.clone());
                        }
                    }
                }
                self.emit_now(vec![("type", Some(JsValue::str("boot_network"))), ("at", Some(JsValue::Str(iso_now()))), ("network", Some(network))]);
            }
        }
    }

    async fn persist(&self) -> Result<(), String> {
        let (boot, shared, id) = (self.boot.clone(), self.shared.clone(), self.id.clone());
        tokio::task::spawn_blocking(move || boot.persist_now(&shared, &id, TempName::Random)).await.map_err(|error| format!("저장 작업이 중단됐습니다: {error}"))?
    }

    /// `finishBoot`: 켜기가 끝났다고 코어에 알리고, 상태가 바뀌었을 때만(늦은 결과가 아닐 때만) 거울에 옮기고 저장한다
    async fn finish(&self, outcome: BootOutcome) {
        let change = self.boot.state.boot_finished(self.generation, outcome);
        self.finished.store(true, Ordering::SeqCst);
        let Some(change) = change else { return };
        if let Some(pause) = &self.pause {
            if change.status == SessionStatus::Failed && !pause.used.swap(true, Ordering::SeqCst) {
                pause.entered.notify_one();
                pause.release.notified().await;
            }
        }
        let applied = self.apply_status(&change);
        if applied && change.status == SessionStatus::Ready {
            self.start_watchers();
            // 파일 감시는 지금 모습을 먼저 훑고 시작한다. 켜기를 기다리던 쪽(쓰기 직전 훅)은 이 함수가 끝나야 깨므로, 그 뒤의 쓰기는 감시가 본다
            self.start_file_watch().await;
        }
        // Node는 저장을 예약하고 실패해도 세션을 계속한다. 이 엔진도 상태를 되돌리지 않는다(켜진 샌드박스는 그대로). 실패는 서버 로그에 남긴다
        if let Err(reason) = self.persist().await {
            eprintln!("[b-studio] 켜기가 끝난 상태({})를 저장하지 못했습니다 {}: {reason}", change.status.as_str(), self.id);
        }
    }

    fn silent(&self) -> bool {
        // `signal.aborted || !session.life.live(generation)`
        self.boot.cancel.is_cancelled() || !self.boot.state.live(self.generation)
    }

    /// `boot` 본체. 켜기 시작 알림 → 저장 → 컨테이너 켜기 → 끝 알림
    async fn go(&self, change: Option<Change>) {
        // 작업이 첫 걸음을 떼기 전에 멈추기가 시작됐으면 아무것도 하지 않는다(알림·저장·docker 모두): 멈춘 세션에 켜기의 흔적을 더하지 않는다(ADR-266)
        if self.silent() {
            return;
        }
        // `ensureBooted`의 순서: notice → 상태 거울(`starting`). 다시 켜기의 켜기(`startBoot`)는 notice를 내지 않는다(Node의 `boot`는 알리지 않고 `ensureBooted`만 알린다)
        if self.resumed.is_none() {
            self.emit(&super::session_effects::notice_event(NOTICE_TEXT, &iso_now()), iso_now());
        }
        if let Some(change) = change {
            let _ = self.apply_status(&change);
        }
        // `starting`을 저장 파일에 바로 쓴다: Node는 500ms 모았다 써서 그 사이 프로세스가 죽으면 복구가 컨테이너를 치우지 않는 틈이 있다.
        // 쓰지 못하면 켜지 않는다(저장 파일이 idle로 남은 채 컨테이너가 뜨는 상태를 만들지 않는다). 실패로 끝내고 docker는 한 번도 부르지 않는다
        if let Err(reason) = self.persist().await {
            eprintln!("[b-studio] 세션 {}의 시작 상태를 저장하지 못해 샌드박스를 켜지 않습니다: {reason}", self.id);
            self.boot.set_platform(self.generation, false);
            self.finish(BootOutcome::Failed(format!("세션 저장 파일을 쓰지 못해 샌드박스를 켜지 않았습니다: {reason}"))).await;
            return;
        }
        let mut created = self.boot.created.lock().await;
        let sink = |event: BootEvent| self.on_event(event);
        let outcome = boot_sandbox(&self.config, &mut created, &self.boot.project(), &self.boot.request(), &self.options, &self.boot.cancel, &sink).await;
        match outcome {
            Ok(success) => {
                // 기준선은 샌드박스의 것이라 이 켜기가 늦은 결과여도 기록한다(읽지 못한 서비스는 옛 것을 지운다)
                self.boot.baselines.record(success.baselines);
                // 켜지는 사이에 종료 신호가 왔거나 세대가 지났으면 나머지는 하지 않는다(결과를 알려도 코어가 무시한다)
                if self.silent() {
                    return;
                }
                // 평가 자산 맞추기·DB 저장은 하지 않는다: 거름이 그런 프로젝트를 닫는다
                // 다시 켜기면 ready 앞에 `resumed`를 낸다(DB 복원은 거름이 닫아 복원한 DB도 다시 띄운 서비스도 없다)
                if let Some(info) = &self.resumed {
                    self.emit_resumed(info);
                }
                self.finish(BootOutcome::Ready).await;
            }
            Err(error) => {
                if self.silent() {
                    return;
                }
                // 실패를 알리기 전에 컨테이너의 마지막 줄을 실행 탭 로그에 남긴다(`captureFailureLogs`)
                self.capture_failure_logs(&created).await;
                drop(created);
                self.fail(error).await;
            }
        }
    }

    /// `emit(session, { type: 'resumed', checkpoint: head, ... })`. 늦은 결과면 아무것도 쓰지 않는다(`emit`과 같은 확인, 같은 잠금)
    fn emit_resumed(&self, info: &ResumeInfo) {
        let mut table = locked(&self.shared);
        if self.silent() {
            return;
        }
        if let Some(entry) = table.entry_mut(&self.id) {
            if let Err(reason) = entry.emit_event(&info.event(), iso_now()) {
                eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
            }
        }
    }

    async fn fail(&self, error: BootError) {
        // `session.bootPlatformFailure = error instanceof SandboxError && error.platform`
        self.boot.set_platform(self.generation, error.platform);
        self.finish(BootOutcome::Failed(error.message)).await;
    }

    /// `captureFailureLogs`: 서비스마다 마지막 100줄을 한 번 읽어(따라가지 않는다) 로그에 더한다. 못 읽어도 실패 알림은 그대로 간다. 전체 10초, 종료 신호가 오면 멈춘다.
    /// Node와 다른 것: 시각 글을 읽지 못하면(`YYYY-MM-DDTHH:MM:SS(.sss)Z`가 아니면) 거기서 멈춘다(Node는 `Date`가 읽을 수 있는 다른 모양도 받는다). 시크릿이 없다고 확인한 샌드박스라 가리지 않는다
    async fn capture_failure_logs(&self, created: &CreatedSandbox) {
        let seen = seen_logs(&self.shared, &self.id);
        let compose = created.compose_ref(self.config.docker_bin());
        let args = compose_command_args(&created.id, &compose.project_root, &compose.compose_path, &created.override_path, &compose_logs_args(&[], false, FAILURE_LOG_TAIL));
        let (mut stream, pump) = run_command_log_stream(&compose.docker_bin, &args, compose.env.as_deref(), None);
        let read = async {
            while let Some(raw) = stream.next_line().await {
                let Some(line) = parse_log_line(&raw) else { continue };
                let (Some(service), Some(text)) = (line.prop("service").and_then(JsValue::as_str), line.prop("text").and_then(JsValue::as_str)) else { continue };
                let at = match line.prop("at") {
                    Some(JsValue::Str(at)) => match log_time_iso(at) {
                        Some(at) => at,
                        None => return,
                    },
                    _ => iso_now(),
                };
                if self.boot.cancel.is_cancelled() {
                    return;
                }
                if seen.contains(&format!("{service} {at} {text}")) {
                    continue;
                }
                self.emit_now(vec![("type", Some(JsValue::str("log"))), ("service", Some(JsValue::str(service))), ("text", Some(JsValue::str(text))), ("at", Some(JsValue::Str(at)))]);
            }
        };
        // 시간이 다 되거나 취소되면 두 Future를 버린다(자식 프로세스는 버려질 때 죽는다)
        tokio::select! {
            _ = tokio::time::timeout(FAILURE_LOG_TIMEOUT, async { tokio::join!(pump, read) }) => {}
            _ = self.boot.cancel.cancelled() => {}
        }
    }

    /// 패닉했다: 어디까지 켰는지 모르므로 `failed`로 끝낸다(`starting`에 남지 않게). 샌드박스는 내리지 않는다
    async fn fail_after_panic(&self) {
        eprintln!("[b-studio] 세션 {}의 켜기 작업이 비정상으로 끝났습니다(패닉)", self.id);
        if self.finished.load(Ordering::SeqCst) {
            return;
        }
        self.boot.set_platform(self.generation, false);
        self.finish(BootOutcome::Failed("샌드박스를 켜는 중 서버 내부 오류가 났습니다(서버 로그)".to_owned())).await;
    }
}

/// 켜기 작업 하나. 패닉도 실패로 끝낸다. 끝나면 기다리는 쪽을 깨운다
async fn run(ctx: Arc<Run>, change: Option<Change>, done: watch::Sender<bool>) {
    let _guard = DoneGuard(done);
    if CatchPanic::new(ctx.go(change)).await.is_err() {
        // 껍데기 안의 정리도 패닉하면 더 할 수 있는 것이 없다(기다리는 쪽은 `DoneGuard`가 깨운다)
        let _ = CatchPanic::new(ctx.fail_after_panic()).await;
    }
}

// ───────────────────────── 입구 ─────────────────────────

impl EngineApp {
    /// 켜기 작업 하나를 띄운다(상태 코어가 `Start`를 돌려준 뒤에만 부른다). 기다리지 않는다
    #[allow(clippy::too_many_arguments)]
    fn spawn_boot(&self, shared: &Shared, session_id: &str, boot: &Arc<LiveBoot>, config: SandboxConfig, generation: u64, change: Option<Change>, done: watch::Sender<bool>, resumed: Option<ResumeInfo>) {
        let ctx = Arc::new(Run {
            shared: shared.clone(),
            id: session_id.to_owned(),
            boot: boot.clone(),
            config,
            options: self.boot_options().clone(),
            generation,
            finished: AtomicBool::new(false),
            panic_on_first_event: self.boot_panic(),
            first_event: AtomicBool::new(false),
            panic_on_probe: self.boot_panic_probe(),
            first_probe: AtomicBool::new(false),
            pause: self.finish_pause(),
            panic_in_watch: self.watch_panic(),
            panic_in_relay: self.relay_panic(),
            resumed,
        });
        tokio::spawn(run(ctx, change, done));
    }

    /// 다시 켜기의 `startBoot(session, resumed)`: 미리 받아 둔 시작(`LiveBoot::claim_resumed_boot`)으로 켜기를 띄우고 **기다리지 않는다**(Node도 `bootPromise`를 남기고 돌아온다)
    pub(super) fn spawn_resumed_boot(&self, shared: &Shared, session_id: &str, boot: &Arc<LiveBoot>, config: SandboxConfig, start: ResumedStart, resumed: ResumeInfo) {
        let ResumedStart { generation, change, done } = start;
        self.spawn_boot(shared, session_id, boot, config, generation, change, done, Some(resumed));
    }

    /// `ensureBooted(session)`: 샌드박스를 켠다. 동시에 여러 번 불려도 한 번만 켜고, 이미 켜져 있으면 그냥 돌아오고, 중지된 세션이면 409로 거절한다.
    /// 거름에 걸리면 아무것도 바꾸지 않고 `Unsupported`다. 부른 Future가 버려져도 켜기는 끝까지 돈다
    pub async fn ensure_booted(self: &Arc<Self>, session_id: &str) -> Result<(), BootRunError> {
        let state = self.state().await;
        let shared = match &*state {
            State::Ready(shared) => shared.clone(),
            State::Refused(reason) => return Err(BootRunError::Unsupported(reason.clone())),
        };
        let found = {
            let table = locked(&shared);
            table.get(session_id).map(|entry| (entry.live_boot(), entry.home().is_some()))
        };
        let Some((boot, archived)) = found else { return Err(BootRunError::Failed { status: 404, message: "세션을 찾을 수 없습니다".to_owned(), platform: false }) };
        let Some(boot) = boot else {
            // `requireSession`: 보관 세션은 409. 이 엔진이 만들지 않은 살아 있는 세션은 켜는 값이 없어 모른다
            return Err(if archived { stopped() } else { BootRunError::Unsupported("이 엔진이 만든 세션이 아니라 켜는 값이 없습니다".to_owned()) });
        };
        let config = self.sandbox_config().map_err(|reason| BootRunError::Unsupported(format!("샌드박스 설정을 Node와 같게 읽지 못했습니다: {reason}")))?;
        boot.screen()?;
        let wait = match boot.plan() {
            Plan::Ready => return Ok(()),
            Plan::Stopped => return Err(stopped()),
            Plan::Wait(wait) => wait,
            Plan::Start { generation, change, done, wait } => {
                // 상태 코어가 시작을 돌려준 뒤에는 await 없이 작업을 띄운다: 이 Future가 여기서 버려져도 켜기는 시작된 채로 남지 않고 끝까지 돈다
                self.spawn_boot(&shared, session_id, &boot, config, generation, change, done, None);
                Some(wait)
            }
        };
        if let Some(mut wait) = wait {
            // 보내는 쪽이 사라져도(작업이 버려졌어도) 끝으로 읽는다: `DoneGuard`가 먼저 알린다
            let _ = wait.wait_for(|done| *done).await;
        }
        // 기다리는 사이에 멈추기가 시작됐으면 켜지 못한 것이 아니라 멈춘 세션이다
        if boot.state.stopping() || boot.state.status() == SessionStatus::Stopped {
            return Err(stopped());
        }
        if boot.state.status() != SessionStatus::Ready {
            let reason = {
                let table = locked(&shared);
                table.get(session_id).and_then(|entry| entry.snapshot().prop("error").and_then(JsValue::as_str).map(str::to_owned))
            };
            // 켜기가 실패한 상태일 때만 플랫폼 표시를 읽는다: 켜는 중이거나 늦은 결과로 상태가 바뀌지 않았다면 남은 표시는 앞선 켜기의 것일 수 있다
            let platform = boot.state.status() == SessionStatus::Failed && boot.platform_of(boot.state.generation());
            return Err(BootRunError::Failed { status: 502, message: format!("샌드박스를 켜지 못했습니다: {}", reason.unwrap_or_else(|| "알 수 없는 이유".to_owned())), platform });
        }
        Ok(())
    }

    /// 시험용: 상태 코어가 보는 세션 상태(스냅샷 거울이 아니다). 거름이 코어를 건드리기 전에 걸렸는지 본다
    pub fn boot_core_status(&self, session_id: &str) -> Option<&'static str> {
        let shared = self.table()?;
        let table = locked(&shared);
        Some(table.get(session_id)?.live_boot()?.state.status().as_str())
    }

    /// 시험용: 이 세션의 상태 코어에 터미널 실행 하나를 연다(이 엔진에는 요청 훅이 없어 실행을 여는 길이 없다). 연 실행의 표를 돌려주고, 열 수 없으면 까닭이다
    pub fn begin_terminal_run_for_test(&self, session_id: &str, run_id: &str) -> Result<u64, String> {
        let shared = self.table().ok_or("세션 표가 없습니다")?;
        let table = locked(&shared);
        let boot = table.get(session_id).and_then(|entry| entry.live_boot()).ok_or("살아 있는 세션이 아닙니다")?;
        boot.state.begin_terminal_run(run_id)
    }

    /// 시험용: 이 세션의 터미널 실행 하나의 단계를 바꾼다(`set_phase`). 바뀌었으면 `true`
    pub fn set_terminal_phase_for_test(&self, session_id: &str, ticket: u64, phase: jangseung_session::claim::Phase) -> bool {
        let Some(shared) = self.table() else { return false };
        let table = locked(&shared);
        table.get(session_id).and_then(|entry| entry.live_boot()).is_some_and(|boot| boot.state.set_phase(ticket, phase))
    }

    /// 시험용: 이 세션의 터미널 실행 하나가 (열려 있는가, 저장 중인가, 닫기를 시작했는가)와 점유의 단계. 살아 있는 세션이 아니면 `None`
    pub fn terminal_run_flags_for_test(&self, session_id: &str, ticket: u64) -> Option<((bool, bool, bool), Option<jangseung_session::claim::Phase>)> {
        let shared = self.table()?;
        let table = locked(&shared);
        let boot = table.get(session_id)?.live_boot()?;
        Some(((boot.state.terminal_run_open(ticket), boot.state.terminal_run_saving(ticket), boot.state.terminal_run_closed(ticket)), boot.state.claim_view().phase))
    }

    /// 시험용: 이 세션의 터미널 실행 하나의 닫기를 시작한다(`begin_terminal_close`, 끝 상태는 완료). 처음 시작했으면 `true`
    pub fn close_terminal_run_for_test(&self, session_id: &str, ticket: u64) -> bool {
        let Some(shared) = self.table() else { return false };
        let table = locked(&shared);
        table
            .get(session_id)
            .and_then(|entry| entry.live_boot())
            .is_some_and(|boot| boot.state.begin_terminal_close(ticket, jangseung_session::terminal::CloseKind::Settle(jangseung_session::outcome::FinishedStatus::Done)).is_some())
    }

    /// 시험용: 이 세션의 점유(열린 터미널 실행 등)를 표로 푼다(`release`). 풀었으면 `true`
    pub fn release_claim_for_test(&self, session_id: &str, ticket: u64) -> bool {
        let Some(shared) = self.table() else { return false };
        let table = locked(&shared);
        table.get(session_id).and_then(|entry| entry.live_boot()).is_some_and(|boot| boot.state.release(ticket))
    }

    /// 시험용: 스냅샷에 "사람을 기다림" 표시(`terminalAttention`)를 건다(Notification 훅으로 거는 길은 #1816에서 생겼지만, 이 시험 도우미는 훅 없이 표시만 건다). 세션이 없으면 `false`
    pub fn set_terminal_attention_for_test(&self, session_id: &str) -> bool {
        let Some(shared) = self.table() else { return false };
        let mut table = locked(&shared);
        let Some(entry) = table.entry_mut(session_id) else { return false };
        match entry.snapshot_mut() {
            JsValue::Obj(snapshot) => {
                snapshot.set("terminalAttention", object(vec![("kind", Some(JsValue::str("permission_prompt"))), ("message", Some(JsValue::str("시험")))]));
                true
            }
            _ => false,
        }
    }

    /// 시험용: ready 뒤 감시가 지금 살아 있는가(로그 따라가기, 사용량). 세션이 없거나 이 엔진이 만든 세션이 아니면 `None`
    pub fn watchers_running(&self, session_id: &str) -> Option<(bool, bool)> {
        let shared = self.table()?;
        let table = locked(&shared);
        Some(table.get(session_id)?.live_boot()?.watchers().running())
    }

    /// 시험용: 파일 감시(ADR-346)가 지금 살아 있는가. 세션이 없거나 이 엔진이 만든 세션이 아니면 `None`
    pub fn file_watch_running(&self, session_id: &str) -> Option<bool> {
        let shared = self.table()?;
        let table = locked(&shared);
        Some(table.get(session_id)?.live_boot()?.watchers().files_running())
    }

    /// 시험용: 이 엔진이 만든 살아 있는 세션의 켜기 값과 세션 표. 세션이 없거나 이 엔진이 만든 세션이 아니면 `None`
    pub fn live_session(&self, session_id: &str) -> Option<(Arc<LiveBoot>, Shared)> {
        let shared = self.table()?;
        let boot = locked(&shared).get(session_id)?.live_boot()?;
        Some((boot, shared))
    }

    /// 시험용: 세션이 쥔 프로세스 기준선(서비스 이름, 프로세스 수). 세션이 없거나 이 엔진이 만든 세션이 아니면 `None`
    pub fn boot_baselines(&self, session_id: &str) -> Option<Vec<(String, usize)>> {
        let shared = self.table()?;
        let table = locked(&shared);
        Some(table.get(session_id)?.live_boot()?.baselines().summary())
    }
}

/// `SpecError.message`: 글 + (항목이 있으면) 줄마다 `  - 항목`(`packages/spec/src/load.ts`). studio.yaml을 읽지 못한 알림과 재시작 훅의 `loadProject` 실패가 같은 글을 쓴다
pub(super) fn spec_failure_text(failure: jangseung_guard::spec_load::SpecFailure) -> String {
    let mut text = failure.message;
    if !failure.issues.is_empty() {
        text = format!("{text}\n{}", failure.issues.iter().map(|issue| format!("  - {issue}")).collect::<Vec<_>>().join("\n"));
    }
    text
}

// ───────────────────────── 스냅샷 거울의 도우미 ─────────────────────────

/// 상태 변화를 스냅샷에 옮기고 `status` 이벤트를 낸다(`applyStatus`). 켜기 작업과 멈추기가 같은 모양으로 쓴다. 기록에 쌓지 못하면 까닭을 돌려준다
pub(super) fn mirror_status(entry: &mut super::table::Entry, change: &Change) -> Result<(), String> {
    if let Some(boot) = entry.live_boot() {
        boot.note_booting(change.status.as_str() == "starting");
    }
    if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
        snapshot.set("status", JsValue::str(change.status.as_str()));
        match &change.error {
            Some(error) => snapshot.set("error", JsValue::str(error.clone())),
            None => snapshot.remove("error"),
        }
    }
    let event = object(vec![("type", Some(JsValue::str("status"))), ("status", Some(JsValue::str(change.status.as_str()))), ("error", change.error.clone().map(JsValue::Str))]);
    entry.emit_event(&event, iso_now())
}

/// `onServiceStatus`의 거울: 서비스 상태 변화를 스냅샷에 옮기고 `service` 이벤트를 낸다(켜기와 재시작이 같은 함수를 쓴다). 서비스가 스냅샷에 없거나 같은 확인 결과가 반복되면 아무것도 하지 않는다.
/// 기록에 쌓지 못하면 까닭을 돌려준다
pub(super) fn apply_service_status(entry: &mut super::table::Entry, service_name: &str, phase: ServicePhase) -> Result<(), String> {
    let Some(service) = service_mut(entry.snapshot_mut(), service_name) else { return Ok(()) };
    match phase {
        ServicePhase::Starting => {
            service.set("state", JsValue::str("starting"));
            service.remove("detail");
        }
        ServicePhase::Probing { probe_json } => {
            let detail = probe_detail(&probe_json);
            // 같은 결과가 반복되므로 바뀔 때만 알린다
            if service.get("state").and_then(JsValue::as_str) == Some("probing") && service.get("detail").and_then(JsValue::as_str) == Some(detail.as_str()) {
                return Ok(());
            }
            service.set("state", JsValue::str("probing"));
            service.set("detail", JsValue::Str(detail));
        }
        ServicePhase::Ready { url, .. } => {
            service.set("state", JsValue::str("ready"));
            service.set("url", JsValue::Str(url));
            // 미리보기 주소는 미리보기 관문을 켠 서버에만 있다(그 서버의 세션은 만들기가 닫는다)
            service.remove("previewUrl");
            service.remove("detail");
        }
        ServicePhase::Failed { reason } => {
            service.set("state", JsValue::str("failed"));
            service.set("detail", JsValue::Str(reason));
        }
        ServicePhase::Off => {
            service.set("state", JsValue::str("off"));
            service.remove("url");
            service.remove("previewUrl");
            service.remove("detail");
        }
    }
    let event = object(vec![
        ("type", Some(JsValue::str("service"))),
        ("service", Some(JsValue::str(service_name))),
        ("state", service.get("state").cloned()),
        ("url", service.get("url").cloned()),
        ("previewUrl", service.get("previewUrl").cloned()),
        ("detail", service.get("detail").cloned()),
    ]);
    entry.emit_event(&event, iso_now())
}

pub(super) fn service_mut<'a>(snapshot: &'a mut JsValue, name: &str) -> Option<&'a mut JsObject> {
    let JsValue::Obj(snapshot) = snapshot else { return None };
    let Some(JsValue::Arr(services)) = snapshot.get_mut("services") else { return None };
    services.iter_mut().find_map(|service| match service {
        JsValue::Obj(object) if object.get("name").and_then(JsValue::as_str) == Some(name) => Some(object),
        _ => None,
    })
}

/// `event.probe.error ?? `HTTP ${event.probe.status}``
fn probe_detail(probe_json: &str) -> String {
    let probe: serde_json::Value = serde_json::from_str(probe_json).unwrap_or(serde_json::Value::Null);
    if let Some(error) = probe.get("error").and_then(serde_json::Value::as_str) {
        return error.to_owned();
    }
    match probe.get("status") {
        Some(serde_json::Value::Number(number)) => match number.as_i64() {
            Some(whole) => format!("HTTP {whole}"),
            None => format!("HTTP {}", number.as_f64().unwrap_or(f64::NAN)),
        },
        _ => "HTTP undefined".to_owned(),
    }
}

/// 컴포즈 로그의 시각 글을 `Date.toISOString()` 모양(밀리초 3자리, `Z`)으로. 이 모양이 아니면 `None`
pub(super) fn log_time_iso(at: &str) -> Option<String> {
    let body = at.strip_suffix('Z')?;
    let (head, fraction) = match body.split_once('.') {
        Some((head, fraction)) => (head, Some(fraction)),
        None => (body, None),
    };
    let bytes = head.as_bytes();
    let shape = bytes.len() == 19
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            10 => *b == b'T',
            13 | 16 => *b == b':',
            _ => b.is_ascii_digit(),
        });
    if !shape {
        return None;
    }
    let number = |from: usize, to: usize| head[from..to].parse::<u32>().ok();
    let (month, day, hour, minute, second) = (number(5, 7)?, number(8, 10)?, number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let millis = match fraction {
        None => "000".to_owned(),
        Some(digits) if (1..=3).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) => format!("{digits:0<3}"),
        Some(_) => return None,
    };
    Some(format!("{head}.{millis}Z"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: f64) -> ScannedProcess {
        ScannedProcess { pid, start: "1".to_owned(), command: "sleep".to_owned() }
    }

    #[test]
    fn 기준선은_읽지_못한_서비스의_옛_것을_지운다() {
        let baselines = Baselines::default();
        baselines.record(vec![("web".to_owned(), Some(vec![process(1.0), process(2.0)])), ("api".to_owned(), Some(vec![process(3.0)]))]);
        assert_eq!(baselines.summary(), vec![("web".to_owned(), 2), ("api".to_owned(), 1)]);
        // 다시 켠 뒤 web은 읽지 못했다: 옛 기준선이 남으면 그 사이 생긴 프로세스가 아는 것으로 통과한다
        baselines.record(vec![("web".to_owned(), None), ("api".to_owned(), Some(vec![process(4.0), process(5.0), process(6.0)]))]);
        assert!(baselines.get("web").is_none());
        assert_eq!(baselines.get("api").map(|list| list.len()), Some(3));
        // 이번에 고르지 않은 서비스(목록에 없음)는 건드리지 않는다
        baselines.record(vec![]);
        assert_eq!(baselines.summary(), vec![("api".to_owned(), 3)]);
    }

    #[test]
    fn 로그_시각은_toisostring_모양으로_맞춘다() {
        assert_eq!(log_time_iso("2026-09-10T11:48:35.123Z").as_deref(), Some("2026-09-10T11:48:35.123Z"));
        assert_eq!(log_time_iso("2026-09-10T11:48:35Z").as_deref(), Some("2026-09-10T11:48:35.000Z"));
        assert_eq!(log_time_iso("2026-09-10T11:48:35.5Z").as_deref(), Some("2026-09-10T11:48:35.500Z"));
        for bad in ["2026-09-10 11:48:35Z", "2026-13-10T11:48:35Z", "2026-09-10T11:48:35+09:00", "2026-09-10T11:48:35.1234Z", "x", ""] {
            assert!(log_time_iso(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn 확인_결과의_자세한_글은_error를_먼저_쓰고_없으면_상태_코드다() {
        assert_eq!(probe_detail(r#"{"ok":false,"error":"연결 거부","status":500}"#), "연결 거부");
        assert_eq!(probe_detail(r#"{"ok":true,"status":200}"#), "HTTP 200");
        assert_eq!(probe_detail(r#"{"ok":false}"#), "HTTP undefined");
    }
}
