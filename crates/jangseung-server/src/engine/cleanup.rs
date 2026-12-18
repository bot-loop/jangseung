//! 복구가 돌려준 "치울 것"(`Cleanup`)을 Node와 같게 실행한다(ADR-256, #1518). `sessions.ts`의 `recoverOne`이 보관 표에 올린 뒤 거는 `entry.cleanup`이다.
//!
//! 순서와 조건은 Node와 같다.
//! 1. 샌드박스(`cleanupSandbox`): 서버가 멈춰 끝나지 못한 세션만. 지금 제공자를 읽고(틀린 설정은 Node가 던지는 글로 실패) → 저장한 제공자와 같은지 보고 →
//!    compose down·이미지·평가 자산 폴더(`jangseung_io::lifecycle_io::cleanup_sandbox`, napi가 부르는 같은 함수) → 스냅샷 `error`를 바꾸고 듣는 쪽에 `status` 이벤트를 보낸다.
//!    **성공했을 때만** 저장 파일을 다시 쓴다(`savedAt`·`owner.pid`·`snapshot`). 실패하면 파일을 그대로 둔다(다음 실행이 다시 정리한다).
//! 2. 터미널 찌꺼기(`cleanupTerminalLeftovers`): 멈추지 않은 세션만, 샌드박스 정리가 끝난 **뒤에**. 샌드박스 id의 꼴이 아니면 docker를 하나도 부르지 않는다.
//!    `disposeSessionTerminal`(지금 방식의 백엔드 하나) 다음에 `removeTerminalLeftovers`(두 방식 모두, 동시에)가 이어서 치운다. 이 길은 저장 파일을 쓰지 않는다.
//!
//! 지우는 코드다(AGENTS.md "지우는 코드"). 지우는 대상과 막는 쪽/여는 쪽:
//! - docker가 지우는 컨테이너·프로젝트 이름은 저장 파일에서 온 값이다. **막는 쪽(거부 목록처럼 동작)**: `is_sandbox_id`가 거짓이면 docker를 부르지 않는다.
//!   이 함수들이 스스로 다시 확인한다(부르는 쪽이 `sandbox_id_ok`를 봤더라도). 지금 제공자가 저장한 제공자와 다르면 내리지 않는다.
//! - 관문 설정 폴더(`<관문 루트>/<id를 안전한 글자로 바꾼 이름>`)는 링크를 따라가지 않는다. 이 컴퓨터 방식은 `jangseung_io::host_gateway::remove_gateway_config`,
//!   컨테이너 방식은 아래 `remove_container_gateway_config`(같은 규칙: 폴더가 링크면 링크 자리만, 파일은 부모가 진짜 폴더일 때만, 빈 폴더만 `remove_dir`).
//!   이 모듈은 `remove_dir_all`을 쓰지 않는다. 평가 자산 폴더 지우기는 `safe_fs`가 링크를 따라가지 않는다.
//! - 설정(관문 루트·평가 자산 루트·임시 폴더)이 상대 경로이거나 홈을 알 수 없으면 Node와 같은 폴더를 가리킨다고 확신할 수 없어 정리를 실행하지 않는다(`CleanupConfig::from_env`가 실패 → 세션 라우트 501).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use jangseung_guard::js;
use jangseung_io::host_gateway::remove_gateway_config;
use jangseung_io::lifecycle_io::{cleanup_sandbox, is_sandbox_id, CleanupOutcome};
use jangseung_session::store::{write_file_atomic, TempName};

use super::recover::Cleanup;
use super::table::Engine;
use crate::auth::{self, Env};

/// 정리가 성공했을 때 스냅샷 `error`에 두는 글(`cleanupSandbox`)
pub const CLEANED: &str = "스튜디오 서버가 다시 시작돼 이전 샌드박스를 정리했습니다. 작업 복사본과 체크포인트는 남아 있어 이어서 작업할 수 있습니다.";

/// 지금 제공자 이름. 지금은 로컬 Docker(compose)뿐이다(`providerFromEnv`)
const PROVIDER_NAME: &str = "local-docker";

/// 세션 터미널의 방식(`resolveTerminalMode`의 `mode`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalMode {
    Container,
    Host,
}

/// 정리가 읽는 설정. 모두 Node와 같은 규칙으로 읽은 값이다
#[derive(Debug, Clone)]
pub struct CleanupConfig {
    /// docker 실행 파일. Node는 `PATH`에서 `docker`를 찾는다. 시험만 가짜 실행 파일로 바꾼다(`EngineApp::with_docker_bin`)
    pub(super) docker_bin: String,
    /// 관문 설정 폴더들의 상위(`defaultAgentGatewayRoot()`)
    pub(super) gateway_root: PathBuf,
    /// 평가 자산 복사본의 상위(`defaultEvaluationAssetRoot()`)
    pub(super) asset_root: String,
    /// docker를 부르는 작업 폴더(`os.tmpdir()`)
    pub(super) tmp_dir: String,
    /// `providerFromEnv()`가 던지는 글(틀린 설정이면). 없으면 로컬 Docker다
    pub(super) provider_error: Option<String>,
    /// `sessionTerminalMode()`. 모르는 값(JANGSEUNG_TERMINAL 오타)이면 Node는 던지고 `disposeSessionTerminal` 단계를 건너뛴다
    pub(super) terminal_mode: Option<TerminalMode>,
}

/// Node의 `os.tmpdir()`(POSIX): `TMPDIR || TMP || TEMP`(libuv는 `TEMPDIR`도 보지만 Node는 JS에서 앞 셋만 본다) 아니면 `/tmp`, 끝의 `/` 하나는 뗀다
fn node_tmpdir(env: &Env) -> String {
    let mut dir = ["TMPDIR", "TMP", "TEMP"].iter().find_map(|key| env.get(key).filter(|value| !value.is_empty())).unwrap_or("/tmp").to_owned();
    if dir.len() > 1 && dir.ends_with('/') {
        dir.pop();
    }
    dir
}

/// `providerFromEnv()`가 던지는 글. 던지지 않으면 없다. 읽는 규칙과 글이 packages/sandbox/src/provider.ts와 같다
fn provider_error(env: &Env) -> Option<String> {
    if env.get("JANGSEUNG_CONTAINER_RUNTIME").is_some_and(|value| !js::trim(value).is_empty()) {
        return Some("`JANGSEUNG_CONTAINER_RUNTIME`은 더는 지원하지 않습니다. 이 환경 변수를 지우세요".to_owned());
    }
    let configured = env.get("JANGSEUNG_SANDBOX_PROVIDER").map(js::trim).unwrap_or("");
    let kind = if configured.is_empty() { "docker" } else { configured };
    if kind.to_lowercase() == "kubernetes" {
        return Some("더는 지원하지 않습니다: Kubernetes 제공자(JANGSEUNG_SANDBOX_PROVIDER=kubernetes)는 지웠습니다. 이 값을 지우면 로컬 Docker로 시작합니다".to_owned());
    }
    if kind != "docker" {
        return Some(format!("JANGSEUNG_SANDBOX_PROVIDER는 docker여야 합니다 (지금 값: {kind})"));
    }
    None
}

impl CleanupConfig {
    /// 시험용: 진짜 docker 대신 부를 실행 파일
    pub fn with_docker_bin(mut self, docker_bin: &str) -> Self {
        self.docker_bin = docker_bin.to_owned();
        self
    }

    /// 환경에서 읽는다. Node와 같은 폴더를 가리킨다고 확신할 수 없으면(상대 경로, 홈을 모름) 까닭을 돌려준다. 여는 쪽이 아니라 **실행하지 않는 쪽**으로 닫는다
    pub fn from_env(env: &Env) -> Result<Self, String> {
        let absolute = |what: &str, raw: String| -> Result<String, String> {
            if !raw.starts_with('/') {
                return Err(format!("{what}가 상대 경로입니다({raw}): Node는 작업 폴더가 달라 같은 폴더를 가리킨다고 확신할 수 없습니다. 절대 경로로 적으세요"));
            }
            Ok(auth::path_resolve(&raw, "/"))
        };
        // `path.join(homedir(), 나머지)`: 홈이 빈 글자면 앞 `/` 없이 상대 경로가 된다
        let under_home = |rest: &str| -> Result<String, String> {
            let home = auth::home_dir(env).ok_or_else(|| "홈 폴더를 알 수 없어 정리할 폴더를 정할 수 없습니다".to_owned())?;
            Ok(if home.is_empty() { rest.to_owned() } else { format!("{home}/{rest}") })
        };
        // 이름 바꾸기 7단계: 자리마다 새 자리(`jangseung`)가 있으면 새 자리, 없고 옛 자리(`b-studio`)가 있으면 옛 자리, 둘 다 없으면 새 자리(TS `pickCachePath`와 같다)
        let cache_under_home = |rel: &str| -> Result<String, String> {
            let cache = under_home(".cache")?;
            Ok(jangseung_guard::data_dir::pick(&cache, rel, false))
        };
        // `path.resolve(process.env.JANGSEUNG_AGENT_GATEWAY_DIR ?? pickCachePath(homedir(), 'agent-gateway'))`
        let gateway_raw = match env.get("JANGSEUNG_AGENT_GATEWAY_DIR") {
            Some(dir) => dir.to_owned(),
            None => cache_under_home("agent-gateway")?,
        };
        // `path.resolve(pickCachePath(homedir(), 'evaluation-assets'))`
        let asset_raw = cache_under_home("evaluation-assets")?;
        let tmp = node_tmpdir(env);
        if !tmp.starts_with('/') {
            return Err(format!("임시 폴더가 상대 경로입니다({tmp}): Node는 작업 폴더가 달라 같은 폴더를 가리킨다고 확신할 수 없습니다. 절대 경로로 적으세요"));
        }
        let terminal_mode = match env.get("JANGSEUNG_TERMINAL").map(auth::js_trim).unwrap_or("") {
            "" | "host" => Some(TerminalMode::Host),
            "container" => Some(TerminalMode::Container),
            _ => None,
        };
        Ok(Self {
            docker_bin: "docker".to_owned(),
            gateway_root: PathBuf::from(absolute("관문 설정 폴더(JANGSEUNG_AGENT_GATEWAY_DIR)", gateway_raw)?),
            asset_root: absolute("평가 자산 폴더", asset_raw)?,
            tmp_dir: tmp,
            provider_error: provider_error(env),
            terminal_mode,
        })
    }
}

/// 샌드박스 정리의 결과: 스냅샷 `error`에 둘 글과 성공했는지
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxOutcome {
    pub error: String,
    pub cleaned: bool,
}

/// `cleanupSandbox`의 앞 절반(`try` 안): 지금 제공자 확인 → 저장한 제공자와 비교 → 내리기. 글은 Node의 `describe(cause)`와 같다
pub async fn clean_sandbox(config: &CleanupConfig, cleanup: &Cleanup) -> SandboxOutcome {
    let id = &cleanup.sandbox_id;
    let attempt: Result<(), String> = async {
        if let Some(message) = &config.provider_error {
            return Err(message.clone());
        }
        // 저장한 제공자가 글자 `local-docker`일 때만 같다(`provider.name !== providerName`은 엄격한 비교)
        if cleanup.provider.as_deref() != Some(PROVIDER_NAME) {
            return Err(format!("지금 설정한 샌드박스 제공자({PROVIDER_NAME})가 이 세션을 만든 제공자({})와 다릅니다", cleanup.provider_text));
        }
        match cleanup_sandbox(&config.docker_bin, id, &config.asset_root, Some(&config.tmp_dir)).await {
            CleanupOutcome::InvalidId => Err(format!("jangseung이 만든 샌드박스 id가 아닙니다: {id}")),
            // `new SandboxError(message, detail)`: detail이 비어 있지 않으면 `${message}\n${detail.trim()}`
            CleanupOutcome::Done { failure: Some(detail) } if !detail.is_empty() => Err(format!("샌드박스 {id}를 정리하지 못했습니다\n{}", js::trim(&detail))),
            CleanupOutcome::Done { failure: Some(_) } => Err(format!("샌드박스 {id}를 정리하지 못했습니다")),
            CleanupOutcome::Done { failure: None } => Ok(()),
        }
    }
    .await;
    match attempt {
        Ok(()) => SandboxOutcome { error: CLEANED.to_owned(), cleaned: true },
        Err(cause) => SandboxOutcome { error: format!("이전 샌드박스 {id}를 정리하지 못했습니다: {cause}"), cleaned: false },
    }
}

/// `new Date().toISOString()`
pub fn iso_now() -> String {
    let millis = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_millis()).unwrap_or(0);
    iso_from_millis(i64::try_from(millis).unwrap_or(i64::MAX))
}

pub(super) fn iso_from_millis(millis: i64) -> String {
    let days = millis.div_euclid(86_400_000);
    let in_day = millis.rem_euclid(86_400_000);
    // 날짜 계산: Howard Hinnant의 civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z", in_day / 3_600_000, in_day / 60_000 % 60, in_day / 1000 % 60, in_day % 1000)
}

// ───────────────────────── 터미널 찌꺼기 ─────────────────────────

/// 에이전트 컨테이너 이름(`agentContainerName`)
pub(super) fn agent_container_name(sandbox_id: &str) -> String {
    let safe: String = sandbox_id.encode_utf16().map(|unit| char::from_u32(u32::from(unit)).filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')).unwrap_or('-')).collect();
    format!("{safe}-agent")
}

/// 컨테이너 방식 관문 폴더에 `removeAgentGatewayConfig`가 지우는 파일 이름(폴더 기준). 지우는 목록이라 이 이름만 지운다
const CONTAINER_GATEWAY_FILES: [&str; 11] = [
    "managed-settings.json",
    "managed-mcp.json",
    "b-studio-hook.mjs",
    "b-studio-gateway.json",
    "b-studio-codex-hook.mjs",
    "codex.env",
    "codex-wrapper",
    "codex-rc",
    "codex-etc/requirements.toml",
    "agent-proxy.json",
    "agent-rc",
];

/// 부모가 진짜 폴더(링크가 아닌 폴더)일 때만 자식의 종류를 본다. 부모가 링크면 그 너머로 들어가지 않는다
fn child_kind(parent: &Path, child: &Path) -> Option<std::fs::FileType> {
    let info = std::fs::symlink_metadata(parent).ok()?;
    if !info.is_dir() || info.file_type().is_symlink() {
        return None;
    }
    std::fs::symlink_metadata(child).ok().map(|meta| meta.file_type())
}

/// 컨테이너 방식이 남긴 관문 설정을 지운다(`removeAgentGatewayConfig`의 Rust 판). 이 코드가 쓴 파일만 지우고 폴더는 비었을 때만 지운다. **링크를 따라가지 않는다**:
/// 관문 폴더 자체가 링크면 링크 자리만 지우고(옛 TS는 링크 너머의 같은 이름 파일을 지웠다), 하위 폴더(`codex-etc`)가 링크면 안으로 들어가지 않는다. 실패는 삼킨다(옛 코드도 삼킨다)
pub fn remove_container_gateway_config(root: &Path, sandbox_id: &str) {
    let Some(dir) = gateway_dir(root, sandbox_id) else { return };
    let Ok(info) = std::fs::symlink_metadata(&dir) else { return };
    if info.file_type().is_symlink() {
        let _ = std::fs::remove_file(&dir);
        return;
    }
    for name in CONTAINER_GATEWAY_FILES {
        let target = dir.join(name);
        let parent = target.parent().unwrap_or(&dir);
        if child_kind(parent, &target).is_some_and(|kind| !kind.is_dir()) {
            let _ = std::fs::remove_file(&target);
        }
    }
    let etc = dir.join("codex-etc");
    if child_kind(&dir, &etc).is_some_and(|kind| kind.is_dir()) {
        let _ = std::fs::remove_dir(&etc);
    }
    let _ = std::fs::remove_dir(&dir);
}

/// `gatewayDirFor`: 정해진 글자만 남기고 나머지는 `-`. 폴더 이름을 정할 수 없으면 없다
fn gateway_dir(root: &Path, sandbox_id: &str) -> Option<PathBuf> {
    jangseung_io::host_gateway::gateway_dir_for(root, sandbox_id).ok()
}

/// `docker rm --force <id>-agent`(`removeAgentContainer`). 실패는 삼킨다. 샌드박스 id의 꼴이 아니면 부르지 않는다(스스로 다시 확인한다)
async fn remove_agent_container(config: &CleanupConfig, sandbox_id: &str) {
    if !is_sandbox_id(sandbox_id) {
        return;
    }
    let status = tokio::process::Command::new(&config.docker_bin)
        .args(["rm", "--force", &agent_container_name(sandbox_id)])
        .current_dir(&config.tmp_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        // 부른 쪽이 시간 상한으로 이 호출을 버리면(멈추기, ADR-266) 자식도 죽는다
        .kill_on_drop(true)
        .status()
        .await;
    drop(status);
}

/// 컨테이너 백엔드의 `remove`(`removeContainerAndConfig`): 컨테이너를 지우고, 실패해도 토큰이 든 관문 설정은 지운다
pub(super) async fn remove_container_backend(config: &CleanupConfig, sandbox_id: &str) {
    // 부르는 쪽도 확인하지만 지우는 함수가 스스로 다시 본다(이 컴퓨터 방식 쪽과 같게)
    if !is_sandbox_id(sandbox_id) {
        return;
    }
    remove_agent_container(config, sandbox_id).await;
    let (root, id) = (config.gateway_root.clone(), sandbox_id.to_owned());
    let _ = tokio::task::spawn_blocking(move || remove_container_gateway_config(&root, &id)).await;
}

/// 이 컴퓨터 방식 백엔드의 `remove`(`removeHostGatewayConfig`). 실패는 삼킨다
pub(super) async fn remove_host_backend(config: &CleanupConfig, sandbox_id: &str) {
    if !is_sandbox_id(sandbox_id) {
        return;
    }
    let (root, id) = (config.gateway_root.clone(), sandbox_id.to_owned());
    let _ = tokio::task::spawn_blocking(move || remove_gateway_config(&root, &id)).await;
}

/// `cleanupTerminalLeftovers`: 샌드박스 id의 꼴이 아니면 로그만 남기고 끝낸다(docker를 부르지 않는다)
pub async fn clean_terminal_leftovers(config: &CleanupConfig, cleanup: &Cleanup) {
    let (session_id, sandbox_id) = (&cleanup.session_id, &cleanup.sandbox_id);
    if !cleanup.sandbox_id_ok || !is_sandbox_id(sandbox_id) {
        eprintln!("[b-studio] 이전 세션 터미널을 정리하지 않았습니다: 샌드박스 id의 꼴이 아닙니다 {session_id}");
        return;
    }
    // `disposeSessionTerminal`: 지금 방식의 백엔드 하나. 방식을 읽지 못하면(JANGSEUNG_TERMINAL 오타) Node는 여기서 던지고 로그만 남긴다
    match config.terminal_mode {
        Some(TerminalMode::Container) => remove_container_backend(config, sandbox_id).await,
        Some(TerminalMode::Host) => remove_host_backend(config, sandbox_id).await,
        None => eprintln!("[b-studio] 이전 세션 터미널을 정리하지 못했습니다 {session_id} JANGSEUNG_TERMINAL은 container, host 중 하나여야 합니다"),
    }
    // `removeTerminalLeftovers`: 스튜디오를 다른 방식으로 띄웠을 수 있다. 두 방식의 찌꺼기를 모두 치운다(`Promise.allSettled`로 동시에)
    tokio::join!(remove_container_backend(config, sandbox_id), remove_host_backend(config, sandbox_id));
}

// ───────────────────────── 실행 ─────────────────────────

/// 정리 한 줄(`entry.cleanup`): 샌드박스 → 터미널. 앞이 실패해도(샌드박스 정리 실패는 글로 남을 뿐 던지지 않는다) 뒤를 한다
async fn run_one(shared: Arc<Mutex<Engine>>, config: Arc<CleanupConfig>, cleanup: Cleanup) {
    if cleanup.sandbox {
        let outcome = clean_sandbox(&config, &cleanup).await;
        record_sandbox_outcome(&shared, &cleanup.session_id, &outcome).await;
    }
    if cleanup.terminal {
        clean_terminal_leftovers(&config, &cleanup).await;
    }
}

/// 표를 고치고 듣는 쪽에 알린 뒤, 성공했을 때만 저장 파일을 다시 쓴다. 쓰기가 실패해도 정리는 이미 끝났다(Node도 로그만 남긴다).
///
/// **세션별 잠금**(ADR-257): 표를 고치는 것부터 저장 파일을 쓰는 것까지를 그 세션의 잠금 안에서 한다. 세션을 지우는 쪽(`mutate::delete_session`)이 같은 잠금을 잡고
/// 표에서 빼고 폴더를 지우므로, 이 쓰기가 지운 폴더를 되살리지 못한다: 잠금을 얻은 뒤 세션이 표에 없으면 아무것도 쓰지 않는다. (Node에는 이 틈이 있다는 것이 코드를 읽은 추정이고, 이 엔진은 막는다.)
/// 표 전체의 잠금(`shared`)은 파일 작업을 하는 동안 들지 않는다
async fn record_sandbox_outcome(shared: &Arc<Mutex<Engine>>, session_id: &str, outcome: &SandboxOutcome) {
    let session_lock = {
        let engine = shared.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = engine.get(session_id) else { return };
        entry.session_lock()
    };
    let _session = session_lock.lock_owned().await;
    let write = {
        let mut engine = shared.lock().unwrap_or_else(PoisonError::into_inner);
        // 잠금을 기다리는 사이 지워졌으면(세션이 표에 없다) 쓰지 않는다
        let Some(entry) = engine.entry_mut(session_id) else { return };
        let saved_at = iso_now();
        entry.finish_sandbox_cleanup(&outcome.error, outcome.cleaned.then_some((saved_at.as_str(), f64::from(std::process::id()))));
        if outcome.cleaned {
            Some(entry.stored_file())
        } else {
            None
        }
    };
    match write {
        Some(Ok((file, bytes))) => {
            let written = tokio::task::spawn_blocking(move || write_file_atomic(&file, &bytes, None, TempName::Random)).await;
            match written {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("[b-studio] 세션 상태를 저장하지 못했습니다 {error}"),
                Err(error) => eprintln!("[b-studio] 세션 상태를 저장하지 못했습니다 {error}"),
            }
        }
        Some(Err(error)) => eprintln!("[b-studio] 세션 상태를 저장하지 못했습니다 {error}"),
        None => {}
    }
}

/// 치울 것마다 정리를 걸고 기다리지 않는다(Node의 `entry.cleanup`). 세션마다 따로 돈다. 돌려주는 핸들은 시험이 끝을 기다리는 데만 쓴다
pub fn spawn_all(shared: &Arc<Mutex<Engine>>, config: CleanupConfig, cleanups: Vec<Cleanup>) -> Vec<tokio::task::JoinHandle<()>> {
    let config = Arc::new(config);
    cleanups.into_iter().map(|cleanup| tokio::spawn(run_one(shared.clone(), config.clone(), cleanup))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())))
    }

    #[test]
    fn iso는_to_iso_string과_같다() {
        assert_eq!(iso_from_millis(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_from_millis(951_782_400_000 + 86_399_999), "2000-02-29T23:59:59.999Z");
        assert_eq!(iso_from_millis(1_764_547_199_999), "2025-11-30T23:59:59.999Z");
        assert_eq!(iso_from_millis(1_767_225_600_000), "2026-01-01T00:00:00.000Z");
        assert_eq!(iso_from_millis(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(iso_from_millis(4_102_444_800_000), "2100-01-01T00:00:00.000Z");
        assert_eq!(iso_now().len(), 24);
    }

    #[test]
    fn 임시_폴더는_node의_tmpdir과_같다() {
        assert_eq!(node_tmpdir(&env(&[])), "/tmp");
        assert_eq!(node_tmpdir(&env(&[("TMPDIR", "/a/b/")])), "/a/b");
        assert_eq!(node_tmpdir(&env(&[("TMPDIR", ""), ("TMP", "/t")])), "/t");
        assert_eq!(node_tmpdir(&env(&[("TMPDIR", "/")])), "/");
        // TEMPDIR은 Node의 JS가 보지 않는다
        assert_eq!(node_tmpdir(&env(&[("TEMPDIR", "/x")])), "/tmp");
    }

    #[test]
    fn 지금_제공자의_틀린_설정은_node와_같은_글이다() {
        assert_eq!(provider_error(&env(&[])), None);
        assert_eq!(provider_error(&env(&[("JANGSEUNG_SANDBOX_PROVIDER", " docker ")])), None);
        assert!(provider_error(&env(&[("JANGSEUNG_CONTAINER_RUNTIME", "runsc")])).unwrap().contains("더는 지원하지 않습니다"));
        assert_eq!(provider_error(&env(&[("JANGSEUNG_CONTAINER_RUNTIME", "  ")])), None);
        assert!(provider_error(&env(&[("JANGSEUNG_SANDBOX_PROVIDER", "Kubernetes")])).unwrap().contains("Kubernetes 제공자"));
        assert_eq!(provider_error(&env(&[("JANGSEUNG_SANDBOX_PROVIDER", "podman")])).unwrap(), "JANGSEUNG_SANDBOX_PROVIDER는 docker여야 합니다 (지금 값: podman)");
        // 빈 값은 기본(docker)이다
        assert_eq!(provider_error(&env(&[("JANGSEUNG_SANDBOX_PROVIDER", "")])), None);
    }

    #[test]
    fn 설정은_절대_경로일_때만_읽는다() {
        let config = CleanupConfig::from_env(&env(&[("HOME", "/h"), ("TMPDIR", "/t/")])).unwrap();
        assert_eq!(config.gateway_root, PathBuf::from("/h/.cache/jangseung/agent-gateway"));
        assert_eq!(config.asset_root, "/h/.cache/jangseung/evaluation-assets");
        assert_eq!(config.tmp_dir, "/t");
        assert_eq!(config.terminal_mode, Some(TerminalMode::Host));
        assert_eq!(CleanupConfig::from_env(&env(&[("HOME", "/h"), ("JANGSEUNG_AGENT_GATEWAY_DIR", "/g/./x/")])).unwrap().gateway_root, PathBuf::from("/g/x"));
        assert!(CleanupConfig::from_env(&env(&[("HOME", "/h"), ("JANGSEUNG_AGENT_GATEWAY_DIR", "rel")])).is_err());
        assert!(CleanupConfig::from_env(&env(&[("HOME", "/h"), ("JANGSEUNG_AGENT_GATEWAY_DIR", "")])).is_err());
        assert!(CleanupConfig::from_env(&env(&[("HOME", "")])).is_err());
        assert!(CleanupConfig::from_env(&env(&[("HOME", "rel")])).is_err());
        assert!(CleanupConfig::from_env(&env(&[("HOME", "/h"), ("TMPDIR", "rel")])).is_err());
        assert_eq!(CleanupConfig::from_env(&env(&[("HOME", "/h"), ("JANGSEUNG_TERMINAL", "container")])).unwrap().terminal_mode, Some(TerminalMode::Container));
        assert_eq!(CleanupConfig::from_env(&env(&[("HOME", "/h"), ("JANGSEUNG_TERMINAL", "kontainer")])).unwrap().terminal_mode, None);
    }

    #[test]
    fn 에이전트_컨테이너_이름은_샌드박스_id에_agent를_붙인다() {
        assert_eq!(agent_container_name("studio-orders-abc123"), "studio-orders-abc123-agent");
        assert_eq!(agent_container_name("a b/c"), "a-b-c-agent");
    }

    #[test]
    fn 컨테이너_관문_설정은_이름_목록의_파일만_지우고_링크_너머는_건드리지_않는다() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        let id = "studio-orders-abc123";
        let dir = root.join(id);
        std::fs::create_dir_all(dir.join("codex-etc")).unwrap();
        for name in CONTAINER_GATEWAY_FILES {
            std::fs::write(dir.join(name), "토큰").unwrap();
        }
        std::fs::write(dir.join("남의.txt"), "남긴다").unwrap();
        remove_container_gateway_config(&root, id);
        // 이름 목록의 파일은 지워지고 codex-etc는 비어서 지워졌다. 목록에 없는 파일이 있으니 관문 폴더는 남는다
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(left, ["남의.txt"]);
        // 둘째 호출(같은 결과로 끝난다)
        remove_container_gateway_config(&root, id);
        assert!(dir.join("남의.txt").exists());
        std::fs::remove_file(dir.join("남의.txt")).unwrap();
        remove_container_gateway_config(&root, id);
        assert!(!dir.exists());

        // 관문 폴더가 링크다: 링크 자리만 지우고 너머의 같은 이름 파일은 그대로다
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("b-studio-gateway.json"), "남의 파일").unwrap();
        std::os::unix::fs::symlink(&outside, &dir).unwrap();
        remove_container_gateway_config(&root, id);
        assert!(std::fs::symlink_metadata(&dir).is_err(), "링크 자리는 지워진다");
        assert_eq!(std::fs::read_to_string(outside.join("b-studio-gateway.json")).unwrap(), "남의 파일");

        // codex-etc가 링크다: 안으로 들어가지 않는다. 관문 폴더는 안 비어 있어(링크가 남는다) 남는다
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(outside.join("requirements.toml"), "남의 파일").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("codex-etc")).unwrap();
        remove_container_gateway_config(&root, id);
        assert_eq!(std::fs::read_to_string(outside.join("requirements.toml")).unwrap(), "남의 파일");
        assert!(std::fs::symlink_metadata(dir.join("codex-etc")).unwrap().file_type().is_symlink());

        // 목록의 이름이 링크다: 링크 자리만 지운다
        let dir2 = root.join("studio-orders-def456");
        std::fs::create_dir_all(&dir2).unwrap();
        std::os::unix::fs::symlink(outside.join("requirements.toml"), dir2.join("codex.env")).unwrap();
        remove_container_gateway_config(&root, "studio-orders-def456");
        assert!(!dir2.exists());
        assert!(outside.join("requirements.toml").exists());
    }

    /// 세션별 잠금(ADR-257): 지우는 쪽이 잠금을 들고 있는 동안 늦은 저장은 기다리고, 기다린 뒤 세션이 표에 없으면 아무것도 쓰지 않는다(지운 폴더를 되살리지 않는다)
    #[tokio::test]
    async fn 지우는_쪽이_세션_잠금을_들고_있으면_늦은_저장은_기다리고_세션이_빠졌으면_쓰지_않는다() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("orders-aaaa0001");
        let file = jangseung_session::store::session_file(&home);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let text = r#"{"version":1,"savedAt":"2026-01-01","owner":{"pid":1},"snapshot":{"id":"aaaa0001","workDir":"/w","status":"stopped","services":[],"checkpoints":[]},"history":[],"sandbox":{"id":"studio-orders-abcdef","provider":"local-docker"}}"#;
        std::fs::write(&file, text).unwrap();
        let mut engine = Engine::new();
        let alive = |_: f64, _: Option<&str>| false;
        engine.recover_dir(dir.path(), &crate::engine::RecoverEnv { self_pid: 7.0, owner_alive: &alive });
        let shared = Arc::new(Mutex::new(engine));
        let lock = shared.lock().unwrap().get("aaaa0001").unwrap().session_lock();
        let guard = lock.lock_owned().await;
        let writer = {
            let shared = shared.clone();
            tokio::spawn(async move { record_sandbox_outcome(&shared, "aaaa0001", &SandboxOutcome { error: "끝".to_owned(), cleaned: true }).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!writer.is_finished(), "잠금을 들고 있는데 저장이 끝났다");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "잠금을 들고 있는 동안 저장 파일은 그대로다");
        // 지우는 쪽이 하는 일: 표에서 빼고 폴더를 지운 뒤 잠금을 놓는다
        shared.lock().unwrap().remove("aaaa0001").unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        drop(guard);
        writer.await.unwrap();
        assert!(!home.exists(), "늦은 저장이 지운 폴더를 되살렸다");
    }
}
