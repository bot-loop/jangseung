//! 앞단이 Rust 엔진으로 답하는 읽기 라우트(ADR-255, `--engine rust`, 시험용).
//!
//! Node를 띄우지 않는다. 저장된 세션 폴더를 첫 세션 요청 때 한 번 읽어(복구, `engine::recover`) 표를 만들고, 아래 라우트만 답한다.
//! 나머지 경로·메서드는 Node로 넘기지 않고 501로 답한다(같은 세션 폴더를 두 엔진이 복구하지 않게).
//!
//! 막는 검사다. 이 모듈의 판정마다 "막는 쪽인지 여는 쪽인지"를 적는다.
//! - 세션 데이터를 여는 조건(`Access::Allowed`): **여는 쪽(허용 목록)**. 인증 판단(`auth::decide`)이 사용자를 확인한 요청만 연다. 모르는 입력(판단을 끔, 넘김, 공개 경로)은 닫는다.
//! - 경로 맞추기(`classify`): **여는 쪽(허용 목록)**. 원문이 정확히 맞고 id가 안전한 글자뿐일 때만 연다. 정규화·퍼센트 디코드로 맞는 것은 Node가 같은 id로 읽는다고 확신할 수 없어 닫는다(501).
//! - 정리를 실행할 수 없는 폴더(`State::Refused`): **막는 쪽**. 치울 것이 있는데 정리가 읽는 설정(관문 폴더·평가 자산 폴더·임시 폴더)이 Node와 같은 폴더를 가리킨다고 확신할 수 없으면
//!   (상대 경로, 홈을 모름) 아무것도 실행하지 않고 세션 라우트 전부를 501로 답한다. 치울 것이 있어도 설정이 맞으면 Node와 같게 실행한다(`engine::cleanup`, ADR-256).
use std::collections::VecDeque;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::http::header::{HeaderMap, CACHE_CONTROL, CONNECTION, CONTENT_TYPE};
use axum::http::{HeaderName, HeaderValue, Method, Uri};
use axum::response::Response;
use jangseung_session::registry::Registry;
use jangseung_session::store::TempName;
use hyper::body::{Body as HttpBody, Bytes, Frame};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use tokio::sync::OnceCell;
use tokio::time::{interval_at, Instant, Interval, MissedTickBehavior};

use super::cleanup::{self, CleanupConfig};
use super::sandbox_boot::BootOptions;
use super::sandbox_create::{process_env, SandboxConfig};
use super::shutdown::{close_gateways, dispose_terminals, shutdown_cleanup, Shutdown, ShutdownSession};
use super::terminal_core::TerminalCore;
use super::terminal_gateway::SessionGateways;
use super::{check_changes, create, mutate, terminal_route};
use super::{to_json, Cleanup, Engine, ListQuery, RecoverEnv, ReplayError, SkipReason};
use crate::auth::{self, Env};
use crate::routes::has_body;

/// 인증 판단이 이 요청에 대해 알려 준 것
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// 사용자를 확인했다(`Decision::Allow`). `user`는 인증 판단이 확인한 이름이다(권한 판정이 쓴다)
    Allowed { user: String },
    /// 로그인 없이 여는 경로다(`Decision::Pass`)
    Public,
    /// 판단하지 않았다(판단을 끈 시험용 게이트)
    NotJudged,
    /// 앞단이 판단하지 않고 Node가 판단하던 요청이다(`Decision::Defer`). 이 엔진에는 Node가 없다
    Deferred,
}

/// 15초마다 주석 줄을 보낸다(`app/api/sessions/[id]/events/route.ts`의 heartbeat)
pub(super) const PING_EVERY: Duration = Duration::from_secs(15);

/// 표는 정리 작업이 뒤에서 고친다(스냅샷의 `error`, 저장 상태). 잠금은 짧게만 잡고 잠금을 든 채 기다리지 않는다
pub type Shared = Arc<Mutex<Engine>>;

pub(super) enum State {
    Ready(Shared),
    /// 정리를 실행할 수 없어 세션 라우트를 답하지 않는다. 본문에 실을 까닭
    Refused(String),
}

pub(super) fn locked(shared: &Shared) -> std::sync::MutexGuard<'_, Engine> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 종료 신호 뒤 진행 중인 닫기 태스크(턴 끝·턴 실패·CLI 종료)를 기다리는 상한(ADR-336). 세션 하나의 되돌리기는 수 초라 이 안에 끝나는 것이 보통이고,
/// 훅 연결이 끊긴 채 도는 태스크가 프로세스 종료를 붙잡지 않게 한다
pub const TURN_END_SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

pub struct EngineApp {
    sessions_dir: PathBuf,
    env: Env,
    state: OnceCell<Arc<State>>,
    recoveries: AtomicUsize,
    /// 복구가 건 정리 작업들(시험이 끝을 기다리는 데만 쓴다)
    cleanup_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    ping_every: Duration,
    /// 시험용: 정리가 부르는 docker 실행 파일(없으면 `PATH`의 `docker`)
    docker_bin: Option<String>,
    /// 시험용: git 실행 파일(없으면 `PATH`의 `git`)
    git_bin: Option<String>,
    /// 시험용: 자식 프로세스(claude·docker·git)가 보는 프로세스 환경(없으면 이 프로세스의 환경). `Env`가 읽는 이름에 `PATH`·`HOME`이 없어 따로 둔다
    process_env: Option<Vec<(String, String)>>,
    /// 이 프로세스가 만든 살아 있는 세션의 등록(`registerSession`, ADR-263). 폴더 점유·이어받기 판정이 읽는다
    registry: Arc<Registry>,
    /// 종료 정리를 한 번만 하게 하는 손잡이(Node의 `cleaning`)
    shutdown: Shutdown,
    /// 시험용: 다음 세션 id들(앞에서부터 쓴다). 비면 `new_session_id()`가 무작위로 만든다
    session_ids: Mutex<VecDeque<String>>,
    /// 시험용: 이 이름의 만들기 단계에서 패닉한다
    step_panic: Option<&'static str>,
    /// 켜기의 시간·간격(Node의 기본값. 시험이 줄인다)
    boot_options: BootOptions,
    /// 시험용: 켜는 도중(첫 서비스 알림을 받을 때) 패닉한다
    boot_panic: bool,
    /// 시험용: 준비 확인 안에서(첫 `probing` 알림을 받을 때) 패닉한다
    boot_panic_probe: bool,
    /// 시험용: ready 뒤 감시(로그 따라가기·사용량)가 첫 걸음에서 패닉한다
    watch_panic: bool,
    /// 시험용: 내 폴더 세션의 폴더 변경 알림(`relayChanges`)이 첫 묶음에서 패닉한다
    relay_panic: bool,
    /// 시험용: 첫 `failed`를 코어에 알린 뒤 거울에 옮기기 전에 붙잡는다
    finish_pause: Option<Arc<super::boot_run::FinishPause>>,
    /// 멈추기의 기다림 상한(ADR-266)
    stop_limits: super::stop_run::StopLimits,
    /// 시험용: 멈추기의 이 단계에서 한 번 패닉한다
    stop_panic: Option<&'static str>,
    stop_panic_used: AtomicBool,
    /// 멈추기가 "켜기가 끝난 뒤 한 번 더 내리기"를 맡긴 샌드박스(번호, 세션 id, 샌드박스 id). 표 밖에 둔다: 세션이 멈췄거나 지워져도 종료 정리가 이 샌드박스를 내린다(ADR-266)
    pending_down: Arc<Mutex<Vec<(u64, String, String)>>>,
    /// 세션 터미널 상태(재생 버퍼·구독자·열린 PTY, ADR-273). 라우트(ADR-278)가 구독·입력·크기·닫기에 쓴다. 열기는 아직 잇지 않았다
    terminals: TerminalCore,
    /// 세션마다 하나인 관문(훅·도구 서버) 표(ADR-275). 열기를 잇는 조각이 쓴다. 종료 때 모두 닫는다
    gateways: SessionGateways,
    /// 터미널 구독 연결마다 쌓아 둘 수 있는 조각 수(ADR-278)
    terminal_queue: usize,
    /// 병합 미리보기의 쌍 기억과 동시 재생 상한(H6d-3b, ADR-323). 서버마다 하나다. 어디에도 잇지 않았다
    merge_preview: Arc<super::merge_preview_run::PreviewWorld>,
    /// 훅 연결이 끊겨도 끝까지 도는 닫기 태스크(턴 끝·턴 실패·CLI 종료)의 추적기. 종료 신호 때 남은 것을 상한까지 기다린다(H6e-6, ADR-336)
    turn_tasks: Arc<super::turn_tasks::TurnTasks>,
    /// 이 컴퓨터 방식 터미널 백엔드(감시 등록부와 준비한 관문의 기억을 쥔다, H8a+b, ADR-337). 서버가 시작할 때(이 컴퓨터 방식이면) 또는 처음 필요할 때 만든다(`EngineApp::host_backend`). 정한 node의 신원을 함께 쥔다. 서버마다 하나다. 어디에도 잇지 않았다(열기는 501)
    host_backend: Mutex<Option<(Arc<super::terminal_host::HostTerminalBackend>, super::terminal_open::NodeIdentity)>>,
    /// 첫 요청과 함께 만들 때 그 요청의 실행이 시작되기를 기다리는 상한과 확인 간격(Node `RoutedTerminalDeps`의 `startTimeoutMs`·`pollMs`, 기본 10초·250ms). 시험이 줄인다
    first_request_wait: (Duration, Duration),
    /// 지금 열린 에이전트 목록 통로 수(`open`, ADR-341)
    agent_streams: AtomicUsize,
    /// 규칙으로 고르기의 규칙 파일 캐시(Node `readBackendRules`의 `cache`, ADR-349). 서버마다 하나다
    backend_rules: Arc<super::backend_rules::RulesCache>,
}

/// 세션 저장 폴더(`sessionsRoot()`): `path.resolve(JANGSEUNG_SESSIONS_DIR ?? pickCachePath(homedir(), 'sessions'))`.
/// Node는 상대 경로를 자기 작업 폴더(`apps/studio`) 기준으로 읽으므로, 상대 경로는 같은 폴더를 가리킨다고 확신할 수 없다. 거절한다
pub fn sessions_root(env: &Env) -> Result<PathBuf, String> {
    let raw = match env.get("JANGSEUNG_SESSIONS_DIR") {
        Some(dir) => dir.to_string(),
        None => {
            let home = crate::auth::home_dir(env).ok_or("세션 폴더를 정할 수 없습니다: 홈 폴더를 알 수 없습니다")?;
            // `path.join('', '.cache')`은 앞 `/` 없이 상대 경로가 된다. 이름 바꾸기 7단계: 새 자리가 있으면 새 자리, 없고 옛 자리가 있으면 옛 자리, 둘 다 없으면 새 자리
            jangseung_guard::data_dir::pick_cache(&home, "sessions")
        }
    };
    if !raw.starts_with('/') {
        return Err(format!("세션 폴더가 상대 경로입니다({raw}): Node는 작업 폴더가 달라 같은 폴더를 가리킨다고 확신할 수 없습니다. 절대 경로로 적으세요"));
    }
    Ok(PathBuf::from(crate::auth::path_resolve(&raw, "/")))
}

/// 라우트. 원문이 정확히 맞는 것만 있다
#[derive(Debug, PartialEq, Eq)]
enum Route<'a> {
    Health,
    List,
    Snapshot(&'a str),
    Events(&'a str),
    /// `PATCH /api/sessions/:id`
    Rename(&'a str),
    /// `DELETE /api/sessions/:id`
    Stop(&'a str),
    /// `POST /api/sessions/:id/delete`
    Delete(&'a str),
    /// `POST /api/sessions/:id/boot`(ADR-271)
    Boot(&'a str),
    /// `POST /api/sessions/:id/check-changes`(확인 선언 변경 허용, ADR-345)
    CheckChanges(&'a str),
    /// `POST /api/sessions`(세션 만들기, ADR-258): 거절하는 갈래만 답하고 만들기가 시작될 자리에서 501
    Create,
    /// `GET /api/sessions/:id/terminal`(세션 터미널 구독, ADR-278)
    TerminalRead(&'a str),
    /// `POST /api/sessions/:id/terminal`(열기·입력·크기·닫기, ADR-278): 열기의 성공 길은 501
    TerminalWrite(&'a str),
    /// `GET /api/terminals/stream`(터미널 묶음 구독, ADR-278)
    TerminalStream,
    /// `POST /api/sessions/:id/runs/:runId/cancel`(실행 취소, ADR-344)
    Cancel(&'a str, &'a str),
    /// `POST /api/sessions/:id/resume`(멈춘 세션 다시 켜기, ADR-347)
    Resume(&'a str),
    /// `GET /api/sessions/:id/changes`(지금 변경, ADR-367)
    Changes(&'a str),
    /// `GET /api/agents`(에이전트 목록, ADR-341)
    Agents,
    /// `GET /api/agents/stream`(에이전트 목록 통로, ADR-341)
    AgentsStream,
    Other,
}

/// 세션 id로 받는 글자. Node의 라우터는 구간을 퍼센트 디코드해 `[id]`로 넘기고 `new URL`이 점 구간을 정규화한다.
/// 퍼센트·역슬래시·점 구간이 없는 안전한 글자만 받으면 Node가 넘기는 id와 원문이 같다. 그 밖은 같은 id라고 확신할 수 없어 받지 않는다(여는 쪽이라 좁게 맞춘다)
pub(super) fn plain_id(segment: &str) -> bool {
    !segment.is_empty() && !segment.bytes().all(|b| b == b'.') && segment.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

fn classify<'a>(method: &Method, path: &'a str) -> Route<'a> {
    let Some(rest) = path.strip_prefix("/api/sessions/") else {
        return match (method, path) {
            (&Method::GET, "/api/health") => Route::Health,
            (&Method::GET, "/api/sessions") => Route::List,
            (&Method::POST, "/api/sessions") => Route::Create,
            (&Method::GET, "/api/terminals/stream") => Route::TerminalStream,
            (&Method::GET, "/api/agents") => Route::Agents,
            (&Method::GET, "/api/agents/stream") => Route::AgentsStream,
            _ => Route::Other,
        };
    };
    match (method, rest.split_once('/')) {
        (&Method::GET, None) if plain_id(rest) => Route::Snapshot(rest),
        (&Method::GET, Some((id, "events"))) if plain_id(id) => Route::Events(id),
        (&Method::PATCH, None) if plain_id(rest) => Route::Rename(rest),
        (&Method::DELETE, None) if plain_id(rest) => Route::Stop(rest),
        (&Method::POST, Some((id, "delete"))) if plain_id(id) => Route::Delete(id),
        (&Method::POST, Some((id, "boot"))) if plain_id(id) => Route::Boot(id),
        (&Method::POST, Some((id, "check-changes"))) if plain_id(id) => Route::CheckChanges(id),
        (&Method::POST, Some((id, "resume"))) if plain_id(id) => Route::Resume(id),
        (&Method::GET, Some((id, "terminal"))) if plain_id(id) => Route::TerminalRead(id),
        (&Method::GET, Some((id, "changes"))) if plain_id(id) => Route::Changes(id),
        (&Method::POST, Some((id, "terminal"))) if plain_id(id) => Route::TerminalWrite(id),
        (&Method::POST, Some((id, tail))) if plain_id(id) => match cancel_run_id(tail) {
            Some(run_id) => Route::Cancel(id, run_id),
            None => Route::Other,
        },
        _ => Route::Other,
    }
}

/// `runs/:runId/cancel`의 실행 id. 세션 id와 같은 안전한 글자만 받는다(여는 쪽이라 좁게 맞춘다)
fn cancel_run_id(tail: &str) -> Option<&str> {
    tail.strip_prefix("runs/")?.strip_suffix("/cancel").filter(|run_id| plain_id(run_id))
}

pub(super) fn json_body(status: u16, body: String) -> Response {
    crate::routes::json_response(status, body)
}

pub(super) fn error_json(status: u16, message: &str) -> Response {
    json_body(status, serde_json::json!({ "error": message }).to_string())
}

pub(super) fn not_implemented(message: &str) -> Response {
    error_json(501, message)
}

/// 주인 프로세스가 살아 있는지(`isProcessAlive`): 신호 0으로 존재만 본다. 다른 사용자의 프로세스(EPERM)도 살아 있는 것으로 센다.
/// pid가 1..=i32::MAX 밖이면(0·음수·아주 큰 값) Node가 어떻게 답할지 확신할 수 없다(0은 프로세스 그룹이다). 살아 있는 것으로 세어 그 세션을 건너뛴다(닫는 쪽)
fn process_alive(pid: f64) -> bool {
    if !(pid.is_finite() && pid >= 1.0 && pid <= f64::from(i32::MAX)) {
        return true;
    }
    let result = unsafe { libc::kill(pid as i32, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// 저장 파일의 주인이 아직 그 세션을 쥐고 있을 수 있는가(#1921): 살아 있고, 그 pid를 쓰는 프로세스가 저장 시각(`savedAt`)보다 뒤에 시작하지 않았다.
/// 다시 쓰인 pid(저장 뒤에 시작한 다른 프로세스)는 주인이 아니다. 시작 시각·저장 시각을 읽지 못하면 주인일 수 있는 것으로 본다(Node `ownerMayHold`와 같은 코어)
fn owner_alive(pid: f64, saved_at: Option<&str>) -> bool {
    jangseung_io::process_start::owner_may_hold_now(pid, process_alive(pid), saved_at)
}

/// 복구의 결과: 표와, 거기에 걸어야 할 정리
struct Recovered {
    state: State,
    /// 정리를 실행하는 데 쓸 설정과 치울 것. `State::Ready`이고 치울 것이 있을 때만 있다
    cleanup: Option<(CleanupConfig, Vec<Cleanup>)>,
}

/// 저장 폴더를 읽어 표를 만든다(`recoverSessions`). 건너뛴 세션은 Node와 같은 글로 로그에 남긴다(Node가 조용히 건너뛰는 것은 조용히 건너뛴다; 주인이 살아 있어 건너뛴 세션은 두 엔진 모두 남긴다, #1921).
/// 치울 것이 있으면 정리 설정을 읽는다: 읽지 못하면(Node와 같은 폴더라고 확신할 수 없다) 아무것도 실행하지 않고 닫는다
fn recover(dir: &Path, env: &Env) -> Recovered {
    let mut engine = Engine::new();
    let report = engine.recover_dir(dir, &RecoverEnv { self_pid: f64::from(std::process::id()), owner_alive: &owner_alive });
    for skipped in &report.skipped {
        match &skipped.reason {
            SkipReason::Malformed(reason) => eprintln!("[b-studio] 세션 폴더 {}의 저장 모양이 맞지 않아 복구하지 않았습니다: {reason}", skipped.home.display()),
            SkipReason::History(reason) => eprintln!("[b-studio] 세션 {}의 저장한 기록을 읽지 못해 복구하지 않았습니다 {reason}", skipped.session_id.as_deref().unwrap_or("?")),
            // 조용히 건너뛰면 목록에서 세션이 사라져도 흔적이 없다(#1921). Node `recoverOne`과 같은 글
            SkipReason::OwnerAlive(pid) => eprintln!("[b-studio] 세션 {}의 주인 프로세스(pid {pid})가 살아 있어 다른 스튜디오가 쓰는 세션으로 보고 복구하지 않았습니다", skipped.session_id.as_deref().unwrap_or("?")),
            // Node의 `readStoredSessions`도 로그 없이 건너뛴다
            SkipReason::Unreadable(_) | SkipReason::Duplicate => {}
        }
    }
    if report.cleanups.is_empty() {
        return Recovered { state: State::Ready(Arc::new(Mutex::new(engine))), cleanup: None };
    }
    match CleanupConfig::from_env(env) {
        Ok(config) => Recovered { state: State::Ready(Arc::new(Mutex::new(engine))), cleanup: Some((config, report.cleanups)) },
        Err(reason) => {
            let ids: Vec<&str> = report.cleanups.iter().map(|cleanup| cleanup.session_id.as_str()).collect();
            eprintln!("[b-studio 앞단] 세션 폴더 {}에 치울 것이 있는 세션이 있으나 정리를 실행하지 않고 세션 라우트를 501로 답합니다({reason}): {}", dir.display(), ids.join(", "));
            let message = format!("이전 서버가 남긴 샌드박스와 세션 터미널을 Node와 같게 치울 수 없어 세션을 답하지 않습니다(치울 것이 있는 세션 {}개): {reason}", ids.len());
            Recovered { state: State::Refused(message), cleanup: None }
        }
    }
}

impl EngineApp {
    pub fn new(sessions_dir: PathBuf, env: Env) -> Self {
        EngineApp {
            sessions_dir,
            env,
            state: OnceCell::new(),
            recoveries: AtomicUsize::new(0),
            cleanup_tasks: Mutex::new(Vec::new()),
            ping_every: PING_EVERY,
            docker_bin: None,
            git_bin: None,
            process_env: None,
            registry: Arc::new(Registry::new()),
            shutdown: Shutdown::new(),
            session_ids: Mutex::new(VecDeque::new()),
            step_panic: None,
            boot_options: BootOptions::default(),
            boot_panic: false,
            boot_panic_probe: false,
            watch_panic: false,
            relay_panic: false,
            finish_pause: None,
            stop_limits: super::stop_run::StopLimits::default(),
            stop_panic: None,
            stop_panic_used: AtomicBool::new(false),
            pending_down: Arc::default(),
            terminals: TerminalCore::new(Arc::new(super::terminal_core::now_ms), Arc::new(super::agents_pulse::notify)),
            gateways: SessionGateways::new(),
            terminal_queue: super::terminal_route::STREAM_QUEUE,
            merge_preview: Arc::default(),
            turn_tasks: Arc::default(),
            host_backend: Mutex::new(None),
            first_request_wait: (Duration::from_millis(10_000), Duration::from_millis(250)),
            agent_streams: AtomicUsize::new(0),
            backend_rules: Arc::default(),
        }
    }

    pub(super) fn backend_rules(&self) -> &Arc<super::backend_rules::RulesCache> {
        &self.backend_rules
    }

    pub(super) fn agent_streams(&self) -> &AtomicUsize {
        &self.agent_streams
    }

    /// 시험용: 첫 요청의 실행 시작을 기다리는 상한과 확인 간격
    pub fn with_first_request_wait(mut self, timeout: Duration, poll: Duration) -> Self {
        self.first_request_wait = (timeout, poll);
        self
    }

    pub(super) fn first_request_wait(&self) -> (Duration, Duration) {
        self.first_request_wait
    }

    pub(super) fn host_backend_cell(&self) -> &Mutex<Option<(Arc<super::terminal_host::HostTerminalBackend>, super::terminal_open::NodeIdentity)>> {
        &self.host_backend
    }

    /// 닫기 태스크 추적기(`TerminalHooks`가 태스크를 띄울 때 표를 받는다)
    pub fn turn_tasks(&self) -> &Arc<super::turn_tasks::TurnTasks> {
        &self.turn_tasks
    }

    /// 종료 신호 뒤에 진행 중인 닫기 태스크(턴 끝·턴 실패·CLI 종료)가 끝나기를 `limit`까지 기다린다. 끝났으면 0, 상한이 지났으면 남은 수.
    /// 세션을 멈추는 신호(`shutdown`)가 이미 서 있으므로 게이트·저장은 신호를 보고 멈추고 실행을 닫는다(되돌리기까지 마칠 시간을 준다)
    pub async fn wait_turn_ends(&self, limit: std::time::Duration) -> usize {
        self.turn_tasks.wait_idle(limit).await
    }

    /// 병합 미리보기의 서버 전체 기억·상한(H6d-3b)
    pub fn merge_preview(&self) -> &Arc<super::merge_preview_run::PreviewWorld> {
        &self.merge_preview
    }

    /// 체크포인트 저장이 병합 미리보기를 띄울 때 쓰는 기억·재생(H6d-5)
    pub fn merge_preview_wire(&self) -> super::merge_preview_run::MergePreviewWire {
        super::merge_preview_run::MergePreviewWire { world: self.merge_preview.clone(), replay: super::merge_preview_run::git_replay(self.git_bin()) }
    }

    /// 시험용: 터미널 구독 연결마다 쌓아 둘 수 있는 조각 수(넘으면 그 연결을 끊는다)
    pub fn with_terminal_queue(mut self, limit: usize) -> Self {
        self.terminal_queue = limit;
        self
    }

    /// 세션 터미널 상태. 시험이 가짜 터미널을 여는 데도 쓴다
    pub fn terminals(&self) -> &TerminalCore {
        &self.terminals
    }

    /// 세션 관문 표
    pub fn gateways(&self) -> &SessionGateways {
        &self.gateways
    }

    pub(super) fn terminal_queue(&self) -> usize {
        self.terminal_queue
    }

    pub(super) fn ping_every(&self) -> Duration {
        self.ping_every
    }

    /// 시험용: 연결을 열어 두는 동안 주석 줄을 보내는 간격
    pub fn with_ping_every(mut self, every: Duration) -> Self {
        self.ping_every = every;
        self
    }

    /// 시험용: 정리가 부르는 docker 실행 파일. 시험이 진짜 docker를 부르지 않게 한다
    pub fn with_docker_bin(mut self, docker_bin: &str) -> Self {
        self.docker_bin = Some(docker_bin.to_owned());
        self
    }

    /// 시험용: git 실행 파일
    pub fn with_git_bin(mut self, git_bin: &str) -> Self {
        self.git_bin = Some(git_bin.to_owned());
        self
    }

    /// 시험용: 자식 프로세스가 보는 프로세스 환경. 시험이 진짜 `claude`·docker·git을 찾지 못하게 `PATH`를 정한다
    pub fn with_process_env(mut self, pairs: Vec<(String, String)>) -> Self {
        self.process_env = Some(pairs);
        self
    }

    /// 시험용: 다음에 만들 세션들의 id(같은 id를 두 번 주면 id가 겹친 경우를 시험할 수 있다)
    pub fn with_session_ids(self, ids: &[&str]) -> Self {
        *self.session_ids.lock().unwrap_or_else(PoisonError::into_inner) = ids.iter().map(|id| (*id).to_owned()).collect();
        self
    }

    /// 시험용: 이 이름의 만들기 단계가 패닉하게 한다(단계가 패닉해도 되돌리는지 본다)
    pub fn with_step_panic(mut self, step: &'static str) -> Self {
        self.step_panic = Some(step);
        self
    }

    /// 시험용: 켜기의 시간·간격(준비 확인 간격 등)
    pub fn with_boot_options(mut self, options: BootOptions) -> Self {
        self.boot_options = options;
        self
    }

    /// 시험용: 켜는 도중에 패닉하게 한다(요청이나 환경 변수로는 닿지 않는다)
    pub fn with_boot_panic(mut self) -> Self {
        self.boot_panic = true;
        self
    }

    /// 시험용: 준비 확인 안(첫 `probing` 알림을 받을 때)에서 패닉하게 한다
    pub fn with_boot_panic_in_probe(mut self) -> Self {
        self.boot_panic_probe = true;
        self
    }

    /// 시험용: 켜기의 끝(첫 `failed`)을 코어에 알린 뒤 거울에 옮기기 전에 붙잡는 손잡이
    /// 시험용: ready 뒤 감시가 패닉한다(세션 상태는 그대로여야 한다)
    pub fn with_watch_panic(mut self) -> Self {
        self.watch_panic = true;
        self
    }

    /// 시험용: 내 폴더 세션의 폴더 변경 알림이 첫 묶음에서 한 번 패닉한다(감시와 세션은 그대로여야 한다)
    pub fn with_relay_panic(mut self) -> Self {
        self.relay_panic = true;
        self
    }

    pub fn with_finish_pause(mut self, pause: Arc<super::boot_run::FinishPause>) -> Self {
        self.finish_pause = Some(pause);
        self
    }

    /// 시험용: 멈추기의 기다림 상한(켜기 작업을 기다리는 시간, 내리는 호출 하나의 시간)
    pub fn with_stop_limits(mut self, limits: super::stop_run::StopLimits) -> Self {
        self.stop_limits = limits;
        self
    }

    /// 시험용: 멈추기의 이 단계에서 한 번 패닉하게 한다
    pub fn with_stop_panic(mut self, step: &'static str) -> Self {
        self.stop_panic = Some(step);
        self
    }

    pub(super) fn pending_down(&self) -> Arc<Mutex<Vec<(u64, String, String)>>> {
        self.pending_down.clone()
    }

    pub(super) fn stop_limits(&self) -> super::stop_run::StopLimits {
        self.stop_limits
    }

    /// 시험이 정한 패닉 단계를 한 번만 돌려준다(다시 멈출 때는 패닉하지 않는다)
    pub(super) fn take_stop_panic(&self) -> Option<&'static str> {
        let step = self.stop_panic?;
        (!self.stop_panic_used.swap(true, Ordering::SeqCst)).then_some(step)
    }

    pub(super) fn finish_pause(&self) -> Option<Arc<super::boot_run::FinishPause>> {
        self.finish_pause.clone()
    }

    pub(super) fn watch_panic(&self) -> bool {
        self.watch_panic
    }

    pub(super) fn relay_panic(&self) -> bool {
        self.relay_panic
    }

    pub(super) fn boot_panic_probe(&self) -> bool {
        self.boot_panic_probe
    }

    pub(super) fn boot_options(&self) -> &BootOptions {
        &self.boot_options
    }

    pub(super) fn boot_panic(&self) -> bool {
        self.boot_panic
    }

    pub(super) fn step_panic(&self) -> Option<&'static str> {
        self.step_panic
    }

    /// 새 세션 id: 시험이 정해 둔 것이 있으면 그것, 아니면 `randomUUID().slice(0, 8)`
    pub(super) fn next_session_id(&self) -> Result<String, String> {
        match self.session_ids.lock().unwrap_or_else(PoisonError::into_inner).pop_front() {
            Some(id) => Ok(id),
            None => super::workdir::new_session_id(),
        }
    }

    pub(super) fn git_bin(&self) -> &str {
        self.git_bin.as_deref().unwrap_or("git")
    }

    /// 자식 프로세스가 보는 프로세스 환경(`process.env`)
    pub(super) fn process_env(&self) -> Vec<(String, String)> {
        self.process_env.clone().unwrap_or_else(process_env)
    }

    pub(super) fn sessions_dir(&self) -> &Path {
        &self.sessions_dir
    }

    pub(super) fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    /// 샌드박스 만들기·되돌리기·종료 정리가 읽는 설정. Node와 같은 자리를 가리킨다고 확신할 수 없으면 까닭을 돌려준다(만들지도 치우지도 않는다)
    pub(super) fn sandbox_config(&self) -> Result<SandboxConfig, String> {
        let config = SandboxConfig::from_env(&self.env, self.process_env())?;
        Ok(match &self.docker_bin {
            Some(docker_bin) => config.with_docker_bin(docker_bin),
            None => config,
        })
    }

    /// 터미널 턴 끝의 게이트 호스트 옵션(H6e-6, ADR-336). 프로세스의 작업 폴더(`reviewChecks`의 덮이지 않은 변경 판정과 `filesToVerify`의 서비스 몫이 **같은 값**을 쓴다)는
    /// 샌드박스 켜기·되돌리기가 읽는 설정의 값(`process_cwd`)이다: 기본값이 따로 `current_dir`를 읽어 실패하면 `/`로 대신하는 길을 쓰지 않는다. 읽지 못하면 `Err`(통과가 아니라 `catch`로 간다)
    pub(super) fn gate_host_options(&self, signals: jangseung_io::gate_host::GateSignals) -> Result<jangseung_io::gate_host::GateHostOptions, String> {
        let config = self.sandbox_config().map_err(|reason| format!("게이트 설정을 읽지 못했습니다: {reason}"))?;
        Ok(jangseung_io::gate_host::GateHostOptions { signals, cwd: config.process_cwd().to_owned(), ..jangseung_io::gate_host::GateHostOptions::default() })
    }

    /// 표(복구가 끝났고 읽을 수 있을 때만). 아직 한 번도 세션 요청이 없었거나 정리를 실행할 수 없는 폴더면 `None`
    pub(super) fn table(&self) -> Option<Shared> {
        match &**self.state.get()? {
            State::Ready(shared) => Some(shared.clone()),
            State::Refused(_) => None,
        }
    }

    /// 서버가 종료 신호를 받았을 때(`registerCleanup`): 이 프로세스가 만든 세션마다 Node와 같은 순서로 한다(기다리지 않는다, ADR-263·265).
    ///  1. 켜는 중인 작업을 취소한다(`session.stop.abort()`). 취소를 듣지 않는 docker 호출이 멈춰 있어도(#1545) 기다리지 않는다.
    ///  2. 샌드박스를 치우는 명령을 띄운다(위 `shutdown_cleanup`).
    ///  3. 지금 상태를 저장 파일에 **동기로** 쓴다(`flushSync(persistState)`). 상태를 `stopped`로 바꾸지 않는다: 켜는 중이었으면 `starting`이 남아 다음 시작의 복구가 컨테이너를 치운다.
    /// 한 번만 한다(두 번째 신호는 아무것도 하지 않는다). 아직 한 번도 세션을 만들지 않았으면 할 일이 없다
    pub fn shutdown(&self) {
        // 열린 PTY를 모두 닫는다(샌드박스 정리보다 앞이고 표나 세션이 없어도 한다: 터미널은 세션 표와 따로 산다). 이 뒤의 열기는 거절한다. 관문은 `close_gateways`가 닫는다
        dispose_terminals(&self.terminals);
        let Some(shared) = self.table() else { return };
        let mut sessions: Vec<ShutdownSession> = Vec::new();
        let mut boots: Vec<Option<std::sync::Arc<super::boot_run::LiveBoot>>> = Vec::new();
        for entry in locked(&shared).entries() {
            let Some(meta) = entry.live_meta() else { continue };
            let status = entry.view().and_then(|view| view.status()).and_then(|value| value.as_str().map(str::to_owned)).unwrap_or_default();
            sessions.push(ShutdownSession { session_id: entry.id().to_owned(), sandbox_id: meta.sandbox_id.clone(), status });
            boots.push(meta.boot.clone());
        }
        // 멈춘 뒤 끝난 켜기가 만들었을 수 있는 컨테이너: 세션 상태와 무관하게 내린다(같은 샌드박스가 이미 `stopped`가 아닌 세션으로 들어 있으면 거기서 한 번 내린다)
        for (_, session_id, sandbox_id) in self.pending_down.lock().unwrap_or_else(PoisonError::into_inner).iter() {
            if !sessions.iter().any(|known| known.sandbox_id == *sandbox_id && known.status != "stopped") {
                sessions.push(ShutdownSession { session_id: session_id.clone(), sandbox_id: sandbox_id.clone(), status: "pending-down".to_owned() });
                boots.push(None);
            }
        }
        if sessions.is_empty() || !self.shutdown.claim() {
            return;
        }
        for (session, boot) in sessions.iter().zip(&boots) {
            if session.status != "stopped" {
                if let Some(boot) = boot {
                    boot.cancel();
                }
            }
        }
        let config = match self.sandbox_config() {
            Ok(config) => config,
            Err(reason) => {
                eprintln!("[b-studio] 종료 신호를 받았으나 샌드박스를 치우는 설정을 Node와 같게 읽을 수 없어 치우지 않았습니다: {reason}");
                return;
            }
        };
        let report = shutdown_cleanup(&config, &sessions);
        for (id, reason) in &report.skipped {
            eprintln!("[b-studio] 종료할 때 세션을 정리하지 못했습니다 {id}: {reason}");
        }
        // Node는 정리 명령을 만들다 던진 세션은 저장하지 않는다(같은 `try`). 이 엔진은 띄우지 못한 세션도 저장하지 않는다
        for (session, boot) in sessions.iter().zip(&boots) {
            if session.status == "stopped" || report.skipped.iter().any(|(id, _)| *id == session.session_id) {
                continue;
            }
            let Some(boot) = boot else { continue };
            if let Err(reason) = boot.persist_now(&shared, &session.session_id, TempName::Exit) {
                eprintln!("[b-studio] 종료할 때 세션을 정리하지 못했습니다 {}: {reason}", session.session_id);
            }
        }
    }

    /// 서버가 종료 신호를 받았을 때 세션 관문을 모두 닫는다(`shutdown` 뒤에 부른다, 기다린다). 이 뒤의 관문 시작은 거절한다. 닫은 개수를 돌려준다
    pub async fn close_gateways(&self) -> usize {
        close_gateways(&self.gateways).await
    }

    /// 지금까지 저장 폴더를 읽어 복구한 횟수(시험용). 첫 세션 요청 때 한 번만이어야 한다
    pub fn recover_runs(&self) -> usize {
        self.recoveries.load(Ordering::SeqCst)
    }

    /// 지금 쥐고 있는 내 폴더 점유의 수(시험용). 만들기가 끝나면(성공·실패·끊김) 0이어야 한다
    pub fn folder_claims(&self) -> usize {
        self.registry.claimed()
    }

    /// 시험용: 복구가 건 정리 작업이 모두 끝나기를 기다린다. 서버는 기다리지 않는다(Node의 `entry.cleanup`도 응답이 기다리지 않는다)
    pub async fn wait_cleanups(&self) {
        let handles: Vec<_> = std::mem::take(&mut *self.cleanup_tasks.lock().unwrap_or_else(PoisonError::into_inner));
        for handle in handles {
            let _ = handle.await;
        }
    }

    /// 복구는 프로세스마다 한 번이다(`recoverSessions`의 `store.recovery ??=`). 동시에 온 첫 요청들은 같은 복구를 기다린다.
    /// 치울 것은 표에 올린 뒤 따로 걸고 기다리지 않는다: 첫 응답은 정리가 끝나기 전의 모습("정리하는 중")일 수 있다
    pub(super) async fn state(&self) -> Arc<State> {
        self.state
            .get_or_init(|| async {
                self.recoveries.fetch_add(1, Ordering::SeqCst);
                let (dir, env) = (self.sessions_dir.clone(), self.env.clone());
                // 파일을 읽는 일이라 실행 스레드를 막지 않게 따로 돌린다. 실패(패닉)는 "모른다"로 닫는다
                let recovered = tokio::task::spawn_blocking(move || recover(&dir, &env)).await.unwrap_or_else(|_| Recovered { state: State::Refused("세션 폴더를 읽는 중 오류가 났습니다".to_string()), cleanup: None });
                if let (State::Ready(shared), Some((config, cleanups))) = (&recovered.state, recovered.cleanup) {
                    let config = match &self.docker_bin {
                        Some(docker_bin) => config.with_docker_bin(docker_bin),
                        None => config,
                    };
                    let handles = cleanup::spawn_all(shared, config, cleanups);
                    self.cleanup_tasks.lock().unwrap_or_else(PoisonError::into_inner).extend(handles);
                }
                Arc::new(recovered.state)
            })
            .await
            .clone()
    }

    /// 세션 데이터를 여는 조건은 이 한 자리다(여는 쪽): 인증 판단이 사용자를 확인한 요청만. 그 사용자 이름을 돌려준다
    fn open_for(access: &Access) -> Result<&str, Response> {
        match access {
            Access::Allowed { user } => Ok(user),
            _ => Err(not_implemented("이 엔진은 사용자를 확인한 요청에만 세션을 답합니다. 이 요청은 앞단이 사용자를 확인하지 못했고 확인할 Node가 없습니다")),
        }
    }

    pub async fn handle(self: &Arc<Self>, access: Access, method: &Method, uri: &Uri, headers: &HeaderMap, body: Body) -> Response {
        // 읽기 라우트는 GET뿐이고 본문이 있을 수 있는 요청은 받지 않는다(Node는 GET 본문을 읽지 않아 연결을 다르게 다룬다).
        // 바꾸는 라우트는 본문을 상한까지 읽는다(Node도 본문을 쓰지 않는 DELETE·POST에서 읽는다)
        let route = match classify(method, uri.path()) {
            Route::Health | Route::List | Route::Snapshot(_) | Route::Events(_) | Route::TerminalRead(_) | Route::TerminalStream | Route::Agents | Route::AgentsStream | Route::Changes(_) if has_body(headers) => Route::Other,
            route => route,
        };
        match route {
            Route::Health => self.health(),
            Route::List | Route::Snapshot(_) | Route::Events(_) => {
                if let Err(response) = Self::open_for(&access) {
                    return response;
                }
                let state = self.state().await;
                let shared = match &*state {
                    State::Ready(shared) => shared,
                    State::Refused(reason) => return not_implemented(reason),
                };
                match route {
                    Route::List => self.list(&locked(shared), uri),
                    Route::Snapshot(id) => snapshot(&locked(shared), id),
                    Route::Events(id) => self.events(shared, id),
                    _ => unreachable!(),
                }
            }
            Route::Rename(_) | Route::Stop(_) | Route::Delete(_) | Route::Boot(_) | Route::Cancel(..) | Route::Resume(_) => {
                let user = match Self::open_for(&access) {
                    Ok(user) => user,
                    Err(response) => return response,
                };
                // 413은 라우트보다 앞이다(앞단의 거절 → 413 → 라우트). 선언한 길이는 읽기 전에 본다
                let body = match mutate::read_body(headers, body).await {
                    Ok(body) => body,
                    Err(response) => return response,
                };
                let state = self.state().await;
                let shared = match &*state {
                    State::Ready(shared) => shared,
                    State::Refused(reason) => return not_implemented(reason),
                };
                // 설정을 읽지 못하면 누가 바꿀 수 있는지 모른다: 닫는다
                let Some(policy) = auth::manage_policy(&self.env) else {
                    return not_implemented("인증 설정을 읽지 못해 이 요청의 권한을 판정할 수 없어 답하지 않습니다");
                };
                match route {
                    Route::Rename(id) => mutate::rename(shared, id, user, &policy, body).await,
                    Route::Stop(id) => mutate::stop(self, shared, id, user, &policy).await,
                    Route::Delete(id) => mutate::delete(self, shared, id, user, &policy).await,
                    Route::Boot(id) => mutate::boot(self, shared, id, user, &policy).await,
                    Route::Cancel(id, run_id) => super::cancel_run::cancel(self, shared, id, run_id, user, &policy).await,
                    Route::Resume(id) => super::resume_run::resume(self, shared, id, user, &policy).await,
                    _ => unreachable!(),
                }
            }
            Route::Changes(id) => {
                let user = match Self::open_for(&access) {
                    Ok(user) => user,
                    Err(response) => return response,
                };
                let state = self.state().await;
                let shared = match &*state {
                    State::Ready(shared) => shared,
                    State::Refused(reason) => return not_implemented(reason),
                };
                // 설정을 읽지 못하면 누가 볼 수 있는지 모른다: 닫는다
                let Some(policy) = auth::manage_policy(&self.env) else {
                    return not_implemented("인증 설정을 읽지 못해 이 요청의 권한을 판정할 수 없어 답하지 않습니다");
                };
                super::changes_run::handle(shared, id, user, &policy).await
            }
            Route::Agents | Route::AgentsStream => {
                if let Err(response) = Self::open_for(&access) {
                    return response;
                }
                let state = self.state().await;
                let shared = match &*state {
                    State::Ready(shared) => shared,
                    State::Refused(reason) => return not_implemented(reason),
                };
                match route {
                    Route::Agents => super::agents_route::list(self, shared),
                    _ => super::agents_route::stream(self, shared),
                }
            }
            Route::Create => {
                let user = match Self::open_for(&access) {
                    Ok(user) => user,
                    Err(response) => return response,
                };
                // 413은 라우트보다 앞이다(앞단의 거절 → 413 → 라우트). 선언한 길이는 읽기 전에 본다
                let body = match mutate::read_body(headers, body).await {
                    Ok(body) => body,
                    Err(response) => return response,
                };
                create::handle(self, headers, body, user).await
            }
            Route::TerminalRead(_) | Route::TerminalStream => {
                let user = match Self::open_for(&access) {
                    Ok(user) => user,
                    Err(response) => return response,
                };
                match route {
                    Route::TerminalRead(id) => terminal_route::read_one(self, user, id, headers).await,
                    _ => terminal_route::read_many(self, user, uri, headers).await,
                }
            }
            Route::TerminalWrite(id) => {
                let user = match Self::open_for(&access) {
                    Ok(user) => user,
                    Err(response) => return response,
                };
                // 413은 라우트보다 앞이다(앞단의 거절 → 413 → 라우트). 선언한 길이는 읽기 전에 본다
                let body = match mutate::read_body(headers, body).await {
                    Ok(body) => body,
                    Err(response) => return response,
                };
                terminal_route::write(self, user, id, headers, body).await
            }
            Route::CheckChanges(id) => {
                let user = match Self::open_for(&access) {
                    Ok(user) => user,
                    Err(response) => return response,
                };
                // 413은 라우트보다 앞이다(앞단의 거절 → 413 → 라우트). 선언한 길이는 읽기 전에 본다
                let body = match mutate::read_body(headers, body).await {
                    Ok(body) => body,
                    Err(response) => return response,
                };
                check_changes::handle(self, user, id, headers, body).await
            }
            Route::Other => not_implemented("이 엔진은 아직 이 경로나 메서드를 처리하지 않습니다"),
        }
    }

    /// 요청이 읽는 환경 변수(`create`가 쓴다)
    pub(super) fn env(&self) -> &Env {
        &self.env
    }

    /// `GET /api/health`(`app/api/health/route.ts`): 로그인 없이 열린다. 세션 폴더를 읽지 않는다
    fn health(&self) -> Response {
        let body = serde_json::json!({
            "status": "ok",
            "app": "b-studio",
            "terminal": session_terminal_allowed(&self.env),
            "experimental": experimental_enabled(&self.env),
            "apiVersion": 1,
        });
        json_body(200, body.to_string())
    }

    /// `GET /api/sessions`(`app/api/sessions/route.ts`)
    fn list(&self, engine: &Engine, uri: &Uri) -> Response {
        // `url.searchParams.get`은 같은 이름의 첫 값이다(application/x-www-form-urlencoded)
        let pairs: Vec<(String, String)> = url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        let first = |name: &str| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        match engine.list_recent(ListQuery { project_id: first("projectId"), limit: first("limit") }) {
            Ok(sessions) => json_body(200, to_json(&sessions)),
            Err(error) => not_implemented(&format!("Node와 같은 답을 확신할 수 없어 답하지 않습니다: {error:?}")),
        }
    }

    /// `GET /api/sessions/:id/events`(`.../events/route.ts`): 되감기 열을 보내고 연결을 열어 둔다
    fn events(&self, shared: &Shared, id: &str) -> Response {
        let (events, live) = {
            // 되감기 열을 읽는 것과 듣는 쪽을 더하는 것은 한 잠금 안이다(`subscribe`: replay 뒤 `listeners.add`). 사이에 생긴 이벤트를 놓치지 않는다
            let mut engine = locked(shared);
            let events = match engine.replay(id) {
                Ok(events) => events,
                // `subscribe`가 던지는 404는 `ReadableStream`의 생성자가 그대로 던져 `errorResponse`가 JSON으로 답한다
                Err(ReplayError::NotFound) => return error_json(404, NOT_FOUND),
                Err(ReplayError::Unreadable(reason)) => return not_implemented(&format!("기록을 읽지 못해 답하지 않습니다: {reason}")),
            };
            let (sender, receiver) = unbounded_channel();
            match engine.entry_mut(id) {
                Some(entry) => entry.add_listener(sender),
                None => return error_json(404, NOT_FOUND),
            }
            (events, receiver)
        };
        let frames = events.into_iter().map(|event| Bytes::from(format!("data: {event}\n\n"))).collect();
        let mut ping = interval_at(Instant::now() + self.ping_every, self.ping_every);
        ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
        sse_response(Body::new(EventStream { frames, live, ping }))
    }
}

/// 서버가 보내는 이벤트 통로의 응답 머리(`events`·터미널 구독이 같다)
pub(super) fn sse_response(body: Body) -> Response {
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream; charset=utf-8"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache, no-transform"));
    headers.insert(CONNECTION, HeaderValue::from_static("keep-alive"));
    headers.insert(HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
    response
}

pub(super) const NOT_FOUND: &str = "세션을 찾을 수 없습니다";

/// `GET /api/sessions/:id`: 스냅샷 또는 404
fn snapshot(engine: &Engine, id: &str) -> Response {
    match engine.snapshot(id) {
        Some(snapshot) => json_body(200, super::json_out::stringify(snapshot)),
        None => error_json(404, NOT_FOUND),
    }
}

/// 되감기 이벤트를 다 보낸 뒤에는 연결을 열어 두고 간격마다 주석 줄을 보낸다. 손님이 끊으면 이 본문이 버려진다
struct EventStream {
    frames: VecDeque<Bytes>,
    /// 되감기 뒤에 생기는 이벤트(정리가 끝났을 때의 `status` 등). `JSON.stringify(event)` 글자
    live: UnboundedReceiver<String>,
    ping: Interval,
}

impl HttpBody for EventStream {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        if let Some(frame) = self.frames.pop_front() {
            return Poll::Ready(Some(Ok(Frame::data(frame))));
        }
        if let Poll::Ready(Some(event)) = self.live.poll_recv(cx) {
            return Poll::Ready(Some(Ok(Frame::data(Bytes::from(format!("data: {event}\n\n"))))));
        }
        match self.ping.poll_tick(cx) {
            Poll::Ready(_) => Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(b": ping\n\n"))))),
            Poll::Pending => Poll::Pending,
        }
    }
}

// ───────────────────────── /api/health의 terminal·experimental ─────────────────────────

/// `experimentalEnabled(env)`: `JANGSEUNG_EXPERIMENTAL`을 자르고 소문자로 바꿔 1·true·on이면 켠다
pub(super) fn experimental_enabled(env: &Env) -> bool {
    matches!(env.get("JANGSEUNG_EXPERIMENTAL").map(|v| auth::js_trim(v).to_lowercase()).as_deref(), Some("1" | "true" | "on"))
}

/// `sessionTerminalAllowed(env)` = `resolveTerminalMode(env).allowed`(`lib/server/terminal-allowed.ts`). 허용 목록이다: 아래에 적은 조합만 열고 모르는 값·틀린 설정은 닫는다.
/// 이 엔진은 터미널을 열지 못한다. 이 값은 `/api/health`가 Node와 같은 글자를 내기 위한 표시일 뿐이다
fn session_terminal_allowed(env: &Env) -> bool {
    let value = env.get("JANGSEUNG_TERMINAL").map(|v| auth::js_trim(v)).unwrap_or("");
    let container = match value {
        "" | "host" => false,
        "container" => true,
        // 오타도 닫는다
        _ => return false,
    };
    match auth::auth_mode_name(env) {
        Some("none") => !container || experimental_enabled(env),
        Some("token" | "proxy") => {
            // 서버 방식: 운영자 스위치(정확히 `1`)·컨테이너를 적었음·실험 기능이 모두 맞을 때만
            let switch = env.get("JANGSEUNG_SERVER_TERMINAL").map(|v| auth::js_trim(v)) == Some("1");
            switch && container && experimental_enabled(env)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 경로는_원문이_정확히_맞을_때만_받는다() {
        let get = Method::GET;
        assert_eq!(classify(&get, "/api/sessions"), Route::List);
        assert_eq!(classify(&get, "/api/health"), Route::Health);
        assert_eq!(classify(&get, "/api/sessions/s-1_a.b~c"), Route::Snapshot("s-1_a.b~c"));
        assert_eq!(classify(&get, "/api/sessions/abc/events"), Route::Events("abc"));
        assert_eq!(classify(&get, "/api/sessions/abc/changes"), Route::Changes("abc"));
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            assert_eq!(classify(&method, "/api/sessions/abc/changes"), Route::Other, "{method}");
        }
        for other in ["/api/sessions/a%2Fb/changes", "/api/sessions/../changes", "/api/sessions/abc/changes/", "/api/sessions/abc/changes/x", "/api/sessions//changes"] {
            assert_eq!(classify(&get, other), Route::Other, "{other}");
        }
        assert_eq!(classify(&Method::POST, "/api/sessions/abc/boot"), Route::Boot("abc"));
        assert_eq!(classify(&get, "/api/sessions/abc/boot"), Route::Other);
        assert_eq!(classify(&Method::POST, "/api/sessions/abc/check-changes"), Route::CheckChanges("abc"));
        for method in [Method::GET, Method::PATCH, Method::DELETE, Method::PUT] {
            assert_eq!(classify(&method, "/api/sessions/abc/check-changes"), Route::Other, "{method}");
        }
        for other in ["/api/sessions/abc/check-changes/", "/api/sessions/abc/Check-changes", "/api/sessions/a%62c/check-changes", "/api/sessions/../check-changes", "/api/sessions/abc/check-changes/x"] {
            assert_eq!(classify(&Method::POST, other), Route::Other, "{other}");
        }
        assert_eq!(classify(&get, "/api/sessions/events"), Route::Snapshot("events"));
        assert_eq!(classify(&Method::POST, "/api/sessions/abc/runs/r-1/cancel"), Route::Cancel("abc", "r-1"));
        assert_eq!(classify(&Method::POST, "/api/sessions/abc/resume"), Route::Resume("abc"));
        assert_eq!(classify(&Method::GET, "/api/sessions/abc/resume"), Route::Other);
        assert_eq!(classify(&Method::POST, "/api/sessions/a%2Fb/resume"), Route::Other);
        for cancel in ["/api/sessions/abc/runs/r-1/cancel"] {
            for method in [Method::GET, Method::PATCH, Method::DELETE] {
                assert_eq!(classify(&method, cancel), Route::Other, "{method} {cancel}");
            }
        }
        for odd in ["/api/sessions/abc/runs//cancel", "/api/sessions/abc/runs/a/b/cancel", "/api/sessions/abc/runs/%61/cancel", "/api/sessions/abc/runs/../cancel", "/api/sessions/abc/runs/r/cancel/", "/api/sessions/abc/runs/r", "/api/sessions/abc/run/r/cancel", "/api/sessions/a%2Fb/runs/r/cancel"] {
            assert_eq!(classify(&Method::POST, odd), Route::Other, "{odd}");
        }
        for other in [
            "/", "/api/sessions/", "//api/sessions", "/api/sessions//a", "/api/sessions/a/", "/api/sessions/./a", "/api/sessions/a/./events", "/api/sessions/%61", "/api/sessions/a%2Fb", "/api/sessions/.", "/api/sessions/..", "/api/sessions/...",
            "/api/sessions/a\\b", "/api/sessions/a b", "/api/sessions/a:b", "/api/sessions/가", "/api/sessions/a/events/", "/api/sessions/a/event", "/api/sessions/a/events/x", "/API/sessions", "/api/health/", "/api/health/routes",
        ] {
            assert_eq!(classify(&get, other), Route::Other, "{other}");
            for method in [Method::PATCH, Method::DELETE, Method::POST] {
                assert_eq!(classify(&method, other), Route::Other, "{method} {other}");
            }
        }
    }

    #[test]
    fn 세션_폴더는_node와_같은_규칙으로_정한다() {
        let env = |pairs: &[(&str, &str)]| Env::from_pairs(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!(sessions_root(&env(&[("JANGSEUNG_SESSIONS_DIR", "/a//b/./c/../d/")])).unwrap(), PathBuf::from("/a/b/d"));
        assert_eq!(sessions_root(&env(&[("HOME", "/home/u")])).unwrap(), PathBuf::from("/home/u/.cache/jangseung/sessions"));
        // 값이 있으면 HOME보다 앞선다. 빈 글자도 값이다(`??`는 null·undefined만 건너뛴다) — 상대 경로라 거절한다
        assert_eq!(sessions_root(&env(&[("HOME", "/h"), ("JANGSEUNG_SESSIONS_DIR", "/x")])).unwrap(), PathBuf::from("/x"));
        assert!(sessions_root(&env(&[("HOME", "/h"), ("JANGSEUNG_SESSIONS_DIR", "")])).is_err());
        // 상대 경로는 Node의 작업 폴더에 달려 있어 거절한다. 빈 HOME도 상대 경로가 된다
        assert!(sessions_root(&env(&[("JANGSEUNG_SESSIONS_DIR", "rel/x")])).is_err());
        assert!(sessions_root(&env(&[("HOME", "")])).is_err());
    }

    #[test]
    fn 주인_pid_확인은_범위_밖이면_살아_있는_것으로_센다() {
        assert!(owner_alive(f64::from(std::process::id()), None));
        for odd in [0.0, -1.0, 1e30, f64::NAN, f64::INFINITY, 4294967296.0] {
            assert!(owner_alive(odd, None), "{odd}");
            assert!(owner_alive(odd, Some("2026-01-01T00:00:00.000Z")), "{odd}");
        }
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(!owner_alive(f64::from(pid), None));
    }

    /// 멈춘 세션의 저장 파일(주인 pid·저장 시각)
    fn stored_stopped(dir: &Path, id: &str, pid: u32, saved_at: &str) {
        let file = jangseung_session::store::session_file(&dir.join(format!("orders-{id}")));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let text = format!(
            r#"{{"version":1,"savedAt":"{saved_at}","owner":{{"pid":{pid}}},"snapshot":{{"id":"{id}","workDir":"/w","status":"stopped","services":[],"checkpoints":[]}},"history":[],"sandbox":{{"id":"studio-orders-abcdef","provider":"local-docker"}}}}"#
        );
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn 저장_뒤에_시작한_프로세스가_주인_pid를_다시_쓰고_있어도_멈춘_세션을_올린다() {
        // 저장 뒤에 시작한 살아 있는 프로세스: 다시 쓰인 pid(#1921)
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        let dir = tempfile::tempdir().unwrap();
        stored_stopped(dir.path(), "aaaa0001", pid, "2026-01-01T00:00:00.000Z");
        // 같은 pid를 쓰는 프로세스가 저장 뒤에 시작했는지 모르면(저장 시각을 읽을 수 없는 꼴) 지금처럼 건너뛴다
        stored_stopped(dir.path(), "aaaa0002", pid, "2026-01-01");
        // 저장이 그 프로세스가 시작한 뒤라면 주인일 수 있다: 건너뛴다
        stored_stopped(dir.path(), "aaaa0003", pid, "2999-01-01T00:00:00.000Z");
        let recovered = recover(dir.path(), &Env::from_pairs(Vec::<(String, String)>::new()));
        child.kill().unwrap();
        child.wait().unwrap();
        let State::Ready(shared) = recovered.state else { panic!("복구가 거절됐다") };
        let table = locked(&shared);
        assert!(table.get("aaaa0001").is_some(), "다시 쓰인 pid 때문에 멈춘 세션을 건너뛰었다");
        assert!(table.get("aaaa0002").is_none(), "저장 시각을 읽지 못했는데 주인이 아닌 것으로 봤다");
        assert!(table.get("aaaa0003").is_none(), "저장 뒤에 시작하지 않은 주인을 무시했다");
    }
}
