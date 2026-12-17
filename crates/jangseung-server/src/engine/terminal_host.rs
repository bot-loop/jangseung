//! 이 컴퓨터 방식 세션 터미널 백엔드의 준비(ADR-274, #1593). 옛 구현은 `apps/studio/lib/server/session-terminal.ts`의 `HOST_BACKEND`(prepare·open·remove·reachable)와
//! `packages/sandbox/src/host-terminal.ts`의 `findHostCli`·`userStatusLineCommand`·`probeHostGateway`·`openHostTerminal`이다. **어디에도 잇지 않았다**(라우트·엔진 부팅·관문 서버·감시는 뒤 조각).
//!
//! 지원 범위는 claude다. 실험 갈래(codex·commandcode·opencode·gemini)와 API 모드의 자체 CLI는 이 엔진이 아직 열지 못한다(`prepare`가 거절한다. 옛 Node 쪽에는 그대로 있다).
//!
//! **막는 검사로서 지키는 것**
//! - 관문 파일은 감시가 "쓴 그대로인가"를 바이트로 견주는 기준이다. 쓰기(`prepare`)·검사(`SavedGateway::violations`)·복구(`SavedGateway::restore`)가 **같은 맵**(`prepare`가 한 번 만든 `expected`)을 쓴다.
//!   맵은 `HostGateways`(기억 맵)에 한 곳으로 둔다. 링크는 따라가지 않는다(쓰기·검사·지우기는 `jangseung_io::host_gateway`가 집행한다).
//! - `reachable`은 확인하지 못하면 열지 않는다(닿지 못하게 만들기가 검증을 끄는 방법이 되지 않게). 옛 코드는 디스크의 훅 스크립트를 그대로 `ping`으로 돌렸다. 여기서는 그 전에
//!   그 폴더가 **쓴 그대로인지**(같은 `expected`) 먼저 본다: 고쳐 쓰인 훅 스크립트를 `ping` 한 번 통과시켜 "닿았다"로 읽지 않게 한다. 기억한 관문이 없어도 열지 않는다.
//! - 설정 값은 셸 문자열로 잇지 않는다. CLI 이름은 `sh -c 'command -v -- "$1"' sh <이름>`의 인자 배열이고, 훅 스크립트·node 경로도 인자 배열이다.
//! - 읽지 못한 것은 "없다"로 말하지 않는다. 상태 줄만은 옛 코드와 같이 읽지 못하면 다음 파일로 간다(상태 줄은 사용자의 것을 이어 부를 뿐 판정에 쓰지 않는다).
//!
//! 옛 Node와 다르게 한 곳(의도)
//! - 상태 줄은 계정 폴더의 설정만 읽는다(작업 폴더의 것은 에이전트가 쓸 수 있어 읽지 않는다). 상태 줄 파일은 1MiB까지만, 일반 파일일 때만 읽는다(작업 폴더의 파일을 에이전트가 쓸 수 있다: FIFO를 놓으면 옛 코드는 열다가 멈춘다. 파일을 열 때 막히지 않게 `O_NONBLOCK`).
//! - 관문 없이(`gateway = None`) 준비한 자리(`""`)는 열지 못한다: `TerminalBackend::open`이 `target`을 받지 않아 작업 폴더를 모른다. 이 엔진은 늘 관문을 먼저 띄운다.
//! - 이 컴퓨터 방식이 아닌 서버의 403은 `prepare_checked`가 상태 코드와 함께 준다. `TerminalBackend::prepare`는 글만 돌려준다(코어의 `prepare` 오류는 글이다).
//! - 관문 폴더의 링크·만들기 오류와 PTY 오류의 응답 글에는 서버 경로를 싣지 않는다(옛 코드는 둘째 줄에 경로를 실었다). 자세한 글은 서버 로그로 간다(`gateway_error_for_response`, ADR-342).

use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use jangseung_guard::js;
use jangseung_guard::js_json::{self, JsValue};
use jangseung_io::host_gateway::{self, GatewayFile};
use jangseung_session::terminal::gateway::{CliKind, HOOK_SCRIPT_NAME};
use jangseung_session::terminal::host_files::{self, GatewayAddress, HostCliFiles, STATUSLINE_FILE};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::terminal_core::{spawn_host_pty, BoxFut, Foreground, OpenOptions, PtyHandle, TerminalBackend, TerminalTarget, WatchStop};
use super::terminal_watch::{GatewayFiles, HostWatch, NodeGuard, ProcessExpect, ProcessSource, SystemProcesses, WatchConfig, WatchRegistry, WatchSetup};

/// 상태 줄 설정 파일을 읽는 상한. 정상 설정 파일은 이보다 훨씬 작다
const SETTINGS_READ_CAP: u64 = 1024 * 1024;
/// 훅 스크립트의 `ping`이 기다리는 시간(초). 옛 `HOST_PING_SECONDS`
const HOST_PING_SECONDS: u64 = 5;
/// CLI를 찾는 `sh -c 'command -v'`가 기다리는 시간
const FIND_CLI_SECONDS: u64 = 15;
/// `command -v`가 돌려줄 수 있는 글의 상한(경로 한 줄)
const FIND_CLI_OUTPUT_CAP: usize = 1024 * 1024;

pub const UNREACHABLE_MESSAGE: &str = "이 컴퓨터에서 jangseung의 관문에 닿지 못합니다. 스튜디오를 다시 띄운 뒤 터미널을 다시 여세요";
const NOT_LOCAL_MESSAGE: &str = "이 컴퓨터 방식 세션 터미널은 인증을 끈 개인 PC 모드에서만 준비할 수 있습니다";

// ───────────────────────── CLI 찾기 ─────────────────────────

/// 환경에서 이름으로 값을 찾는다(서버 환경 스냅샷은 이름이 겹치지 않는다)
fn env_get<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    jangseung_guard::env_name::lookup_env_pairs(env, name)
}

fn cli_not_found(kind: CliKind) -> String {
    let name = kind.as_str();
    format!("이 컴퓨터에서 {name} CLI를 찾지 못했습니다\n{name}를 설치하고 로그인한 뒤 다시 여세요. 다른 자리에 있으면 JANGSEUNG_CLAUDE_BIN에 절대 경로를 적습니다. JANGSEUNG_TERMINAL=container로 띄우면 컨테이너 안에 설치해 씁니다")
}

/// 이 컴퓨터의 claude CLI의 절대 경로를 찾는다(옛 `findHostCli`). `JANGSEUNG_CLAUDE_BIN`이 절대 경로면 그것을(있는지는 보지 않는다. 옛 코드와 같다),
/// 아니면 PATH에서 `sh -c 'command -v -- "$1"' sh claude`로 찾는다. 이름은 인자로 넘기고 셸 글에 잇지 않는다.
/// 찾지 못하면 던진다(오류 글은 사람이 읽을 글): 터미널을 열어 놓고 "명령을 찾을 수 없음"을 보이는 것보다 먼저 알린다
pub async fn find_host_cli(env: &[(String, String)], kind: CliKind) -> Result<String, String> {
    if kind != CliKind::Claude {
        return Err(format!("이 컴퓨터에서 {} CLI를 찾는 것은 이 엔진이 아직 지원하지 않습니다(실험)", kind.as_str()));
    }
    let configured = env_get(env, "JANGSEUNG_CLAUDE_BIN").map(js::trim).filter(|path| Path::new(path).is_absolute());
    if let Some(path) = configured {
        return Ok(path.to_owned());
    }
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "command -v -- \"$1\"", "sh", kind.as_str()])
        .env_clear()
        .envs(env.iter().map(|(key, value)| (key.as_str(), value.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let found = async {
        let mut child = command.spawn().ok()?;
        let mut stdout = child.stdout.take()?;
        let mut bytes = Vec::new();
        // 상한까지만 읽는다: 넘으면 믿지 않는다
        (&mut stdout).take(FIND_CLI_OUTPUT_CAP as u64 + 1).read_to_end(&mut bytes).await.ok()?;
        if bytes.len() > FIND_CLI_OUTPUT_CAP {
            return None;
        }
        let status = child.wait().await.ok()?;
        if !status.success() {
            return None;
        }
        // 바이트 그대로 UTF-8로 읽는다. 깨진 글은 경로로 믿지 않는다
        String::from_utf8(bytes).ok()
    };
    let found = tokio::time::timeout(Duration::from_secs(FIND_CLI_SECONDS), found).await.ok().flatten();
    found.as_deref().and_then(first_absolute_line).ok_or_else(|| cli_not_found(kind))
}

/// `command -v`의 출력에서 CLI의 절대 경로를 고른다(옛 `stdout.trim().split('\n')[0]`과 `path.isAbsolute`). 첫 줄만 보고, 절대 경로가 아니면(셸 함수·별칭·내장 이름, 상대 경로) 없는 것이다
pub fn first_absolute_line(stdout: &str) -> Option<String> {
    let first = js::trim(stdout).split('\n').next().unwrap_or("");
    Path::new(first).is_absolute().then(|| first.to_owned())
}

// ───────────────────────── 사용자 상태 줄 ─────────────────────────

/// 설정 파일 하나에서 `statusLine.command`를 읽는다. 읽지 못하거나 꼴이 틀리거나 b-studio 훅 스크립트를 부르는 명령이면(자기 자신을 다시 부르게 된다) 없는 것이다
fn status_line_in(file: &Path) -> Option<String> {
    // 링크는 따라간다(옛 `readFile`과 같다). 열 때 막히지 않게 `O_NONBLOCK`: FIFO를 놓아 읽기를 붙잡지 못하게 한다
    let handle = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(file).ok()?;
    let meta = handle.metadata().ok()?;
    if !meta.is_file() || meta.len() > SETTINGS_READ_CAP {
        return None;
    }
    let mut bytes = Vec::new();
    // 읽는 동안 커진 파일도 상한까지만 읽고, 넘었으면 믿지 않는다
    handle.take(SETTINGS_READ_CAP + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > SETTINGS_READ_CAP {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let parsed = js_json::parse(&text).ok()?;
    let command = parsed.prop("statusLine")?.prop("command")?;
    let JsValue::Str(command) = command else {
        return None;
    };
    if js::trim(command).is_empty() || command.contains(HOOK_SCRIPT_NAME) {
        return None;
    }
    Some(command.clone())
}

/// 사용자가 쓰던 Claude 상태 줄 명령을 읽기만 한다(옛 `userStatusLineCommand`, #920). **계정 폴더(없으면 `<home>/.claude`)의 `settings.json`만 읽는다.**
/// 옛 코드는 작업 폴더의 `.claude/settings.local.json`·`settings.json`도 읽었지만, 그 파일은 에이전트가 쓸 수 있고 명령이 훅 스크립트를 거쳐 호스트 셸에서 게이트 없이 실행된다
/// (신뢰 모듈이 이 두 파일을 실행 표면으로 따로 다루는 이유와 같다, ADR-262). 그래서 작업 폴더는 읽지 않는다(트러블슈팅 441).
/// `home`을 모르면(환경에 `HOME`이 없다) 기본 계정 폴더는 건너뛴다: 상태 줄을 이어 부르지 못할 뿐이고 판정에는 쓰이지 않는다
pub fn user_status_line_command(config_dir: Option<&str>, home: Option<&str>) -> Option<String> {
    let file = match (config_dir, home) {
        (Some(dir), _) => Path::new(dir).join("settings.json"),
        (None, Some(home)) => Path::new(home).join(".claude").join("settings.json"),
        (None, None) => return None,
    };
    status_line_in(&file)
}

// ───────────────────────── 기억 맵 ─────────────────────────

/// 준비한 관문 하나. 감시와 복구가 **같은** `expected`를 쓰도록 한 곳에 기억한다
pub struct SavedGateway {
    pub sandbox_id: String,
    /// 준비한 관문 폴더(링크를 푼 진짜 경로). 기억 맵의 열쇠이자 터미널의 `place`
    pub place: String,
    pub address: GatewayAddress,
    pub cli: HostCliFiles,
    pub root: PathBuf,
    /// 쓴 그대로인지 견주는 기준. 쓰기·검사·복구가 모두 이것을 쓴다
    pub expected: Vec<GatewayFile>,
    /// 터미널을 띄울 작업 복사본(호스트 경로)
    pub workdir: String,
    pub model: Option<String>,
    /// "이미 잊었다" 표시(원자). 잊은 관문은 다시 쓰지 않는다: 지우는 중인 세션의 토큰 파일을 감시의 복구가 되살리지 않게 한다(ADR-277). 자물쇠가 아니다: 막힐 수 있는 I/O를 쥐고 기다리지 않는다
    forgotten: AtomicBool,
    /// 시험용: 복구가 쓰기 직전에 부른다(막힌 I/O를 흉내 낸다)
    restore_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

fn forgotten_error() -> host_gateway::GatewayIoError {
    host_gateway::GatewayIoError::Io(std::io::Error::other("이미 지운 관문입니다"))
}

impl SavedGateway {
    /// 쓴 그대로가 아닌 이름(관문 폴더 기준). 비어 있으면 그대로다
    pub fn violations(&self) -> Vec<String> {
        host_gateway::check_gateway_config(Path::new(&self.place), &self.expected)
    }

    /// 같은 `expected`로 다시 쓴다(복구). 파일만이 아니라 **폴더 자리**도 다시 확보한다(옛 `writeHostGatewayConfig`가 그랬다):
    /// 검사(`violations`)는 하위 폴더의 권한·링크도 위반으로 세므로 파일만 쓰면 폴더 위반이 남아 되돌렸다고 말한 채 같은 위반을 되풀이한다(ADR-277).
    /// 관문 폴더 자체가 링크로 바뀌었으면 `prepare_gateway_dir`가 거절한다(링크 너머에 쓰지 않는다). 폴더 경로가 기억한 `place`와 다르면 쓰지 않는다
    pub fn restore(&self) -> Result<(), host_gateway::GatewayIoError> {
        // 잊은 관문(세션이 끝나는 중)은 쓰지 않는다
        if self.is_forgotten() {
            return Err(forgotten_error());
        }
        let hook = self.restore_hook.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        if let Some(hook) = hook {
            hook();
        }
        // 자물쇠를 쥐지 않고 쓴다(쓰기가 막혀도 지우기가 기다리지 않는다)
        let written = (|| {
            let dir = host_gateway::prepare_gateway_dir(&self.root, &self.sandbox_id)?;
            if dir != Path::new(&self.place) {
                return Err(host_gateway::GatewayIoError::Io(std::io::Error::other(format!("관문 폴더가 기억한 자리와 다릅니다\n{}", dir.display()))));
            }
            host_gateway::write_gateway_files(&dir, &self.expected, STATUSLINE_FILE)
        })();
        // 쓰는 사이에 잊혔으면 쓴 것을 다시 지운다. 표시는 쓰기 전과 쓴 뒤에 본다: 쓴 뒤의 표시가 서지 않았다면 지우기가 그 뒤에 시작해 쓴 것을 지운다
        if self.is_forgotten() {
            let _ = host_gateway::remove_gateway_config(&self.root, &self.sandbox_id);
            return Err(forgotten_error());
        }
        written
    }

    fn is_forgotten(&self) -> bool {
        self.forgotten.load(Ordering::SeqCst)
    }

    #[doc(hidden)]
    pub fn __set_restore_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self.restore_hook.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hook);
    }

    /// 이 관문을 잊었다고 표시한다(기다리지 않는다)
    fn mark_forgotten(&self) {
        self.forgotten.store(true, Ordering::SeqCst);
    }
}

/// 관문 폴더 경로 → 준비한 관문
#[derive(Default)]
pub struct HostGateways {
    map: Mutex<HashMap<String, Arc<SavedGateway>>>,
}

impl HostGateways {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<SavedGateway>>> {
        self.map.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn get(&self, place: &str) -> Option<Arc<SavedGateway>> {
        self.lock().get(place).cloned()
    }

    fn insert(&self, saved: SavedGateway) {
        self.lock().insert(saved.place.clone(), Arc::new(saved));
    }

    /// 그 세션의 관문을 모두 잊는다. **폴더를 지우기 전에** 부른다: 잊은 관문은 감시가 복구하지 않는다
    fn forget_sandbox(&self, sandbox_id: &str) {
        let removed: Vec<Arc<SavedGateway>> = {
            let mut map = self.lock();
            let places: Vec<String> = map.iter().filter(|(_, saved)| saved.sandbox_id == sandbox_id).map(|(place, _)| place.clone()).collect();
            places.iter().filter_map(|place| map.remove(place)).collect()
        };
        for saved in removed {
            saved.mark_forgotten();
        }
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ───────────────────────── 백엔드 ─────────────────────────

/// 계정 폴더를 고르는 함수(옛 `target.accountDir`). `None`이면 기본 계정이다
pub type AccountDir = Arc<dyn Fn(&TerminalTarget) -> Option<String> + Send + Sync>;

pub struct HostBackendConfig {
    /// 인증을 끈 개인 PC 모드인가(옛 `localFolderAllowed`). 아니면 준비하지 않는다
    pub local_folder_allowed: Arc<dyn Fn() -> bool + Send + Sync>,
    /// 관문 폴더들의 루트(옛 `defaultAgentGatewayRoot()`)
    pub gateway_root: PathBuf,
    /// 훅 스크립트를 돌릴 node의 절대 경로. **설정으로 받는다**(`--engine rust`는 Node를 띄우지 않는다. 나중에 `b-studio hook` 하위 명령으로 바뀐다)
    pub node_path: String,
    /// 서버 프로세스 환경의 스냅샷. CLI 찾기·셸 고르기·PTY 환경(허용 이름만)·`ping`이 이것을 본다
    pub env: Vec<(String, String)>,
    pub account_dir: Option<AccountDir>,
}

/// 상태 코드가 있는 준비 오류(옛 `StudioError`). 코어는 글만 받는다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPrepareError {
    pub status: u16,
    pub message: String,
}

impl HostPrepareError {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
}

pub struct HostTerminalBackend {
    config: Arc<HostBackendConfig>,
    gateways: Arc<HostGateways>,
    /// 시험용: `reachable`이 쓴 그대로인지 본 뒤, 스크립트를 돌리기 전에 부른다(그 사이의 변조를 시험이 끼워 넣는다)
    probe_hook: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
    /// 감시가 `ps`를 읽는 자리와 주기(시험은 가짜와 짧은 주기를 넣는다, ADR-277)
    watch_source: Mutex<(Arc<dyn ProcessSource>, WatchConfig)>,
    /// 열린 터미널의 감시(열기·턴 끝이 묻는 자리). 열쇠는 `target.sandbox_id`다
    watches: Arc<WatchRegistry>,
    /// 훅을 돌리는 node가 정한 그 파일인지 보는 검사(H8c, ADR-339). 엔진이 백엔드를 만들 때 단다(`EngineApp::host_backend`). 감시가 주기마다 부른다. 없으면 감시는 node를 보지 않는다
    node_guard: Mutex<Option<NodeGuard>>,
}

fn parse_gateway_address(text: &str) -> Result<GatewayAddress, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| "관문 주소를 읽지 못했습니다".to_owned())?;
    let field = |name: &str| -> Result<String, String> {
        match value.get(name).and_then(serde_json::Value::as_str) {
            Some(text) if !text.is_empty() => Ok(text.to_owned()),
            _ => Err(format!("관문 주소에 {name}이(가) 없습니다")),
        }
    };
    // 관측 토큰이 없으면 열지 않는다(#1887): 훅 토큰으로 대신하면 CLI 설정의 env에 훅 토큰이 다시 실린다
    Ok(GatewayAddress { hook_url: field("hookUrl")?, hook_token: field("hookToken")?, telemetry_token: field("telemetryToken")?, mcp_url: field("mcpUrl")?, mcp_token: field("mcpToken")? })
}

/// 관문 폴더 입출력 오류를 응답(열기·지우기의 오류 글)에 실을 글로 바꾼다(ADR-342, #1813). 링크·만들기 오류는 글의 둘째 줄이 서버 경로라
/// 제목만 싣고, 경로가 든 자세한 글은 서버 로그로 보낸다(같은 모듈들의 거절 글이 경로를 싣지 않는 것과 같다). 경로가 없는 오류(id·OS 오류)는 그대로다.
/// Node는 같은 오류의 경로를 그대로 내보낸다: 두 엔진의 글이 이 자리에서 다르다(의도)
pub fn gateway_error_for_response(error: host_gateway::GatewayIoError) -> String {
    let title = match &error {
        host_gateway::GatewayIoError::Link(_) => GATEWAY_LINK_MESSAGE,
        host_gateway::GatewayIoError::MakeDir(_) => GATEWAY_MAKE_DIR_MESSAGE,
        host_gateway::GatewayIoError::InvalidId(_) | host_gateway::GatewayIoError::Io(_) => return error.message(),
    };
    eprintln!("[b-studio] 관문 폴더 오류(응답에는 경로를 싣지 않았습니다): {}", error.message().replace('\n', " "));
    title.to_owned()
}

/// 관문 폴더가 링크일 때 응답 글(Node 글의 첫 줄과 같다)
const GATEWAY_LINK_MESSAGE: &str = "관문 폴더가 심볼릭 링크입니다";
/// 관문 폴더 자리를 만들지 못했을 때 응답 글(Node 글의 첫 줄과 같다)
const GATEWAY_MAKE_DIR_MESSAGE: &str = "관문 폴더를 만들지 못했습니다";
/// PTY를 띄우지 못했을 때 응답 글. 자세한 까닭(실행 파일·작업 폴더 경로가 든다)은 서버 로그로 간다
const PTY_FAILED_MESSAGE: &str = "이 컴퓨터에서 터미널을 열지 못했습니다\n자세한 까닭은 서버 로그에 적었습니다";

impl HostTerminalBackend {
    pub fn new(config: HostBackendConfig) -> Self {
        Self {
            config: Arc::new(config),
            gateways: Arc::new(HostGateways::default()),
            probe_hook: Mutex::new(None),
            watch_source: Mutex::new((Arc::new(SystemProcesses::new()), WatchConfig::default())),
            watches: Arc::new(WatchRegistry::default()),
            node_guard: Mutex::new(None),
        }
    }

    /// 그 세션이 기억한 관문(토큰이 든 기대 파일)을 잊는다. 세션이 멈출 때 부른다(폴더를 지우기 **전에**: 잊은 관문은 감시가 복구하지 않는다). 없으면 아무 일도 없다
    pub fn forget_sandbox(&self, sandbox_id: &str) {
        self.gateways.forget_sandbox(sandbox_id);
    }

    /// 감시가 주기마다 부르는 node 신원 검사를 단다. 이미 열린 터미널의 감시에는 닿지 않는다(감시를 시작할 때 쥔다): 백엔드를 만든 직후, 첫 열기 전에 단다
    pub fn set_node_guard(&self, guard: NodeGuard) {
        *self.node_guard.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(guard);
    }

    /// 정해 둔 node가 지금도 그 파일인가(검사를 달지 않았으면 참). 열기 맨 앞의 확인 뒤 관문·파일·ping이 지나는 사이에 바뀌었으면, ping이 통과해도 PTY를 열지 않는다
    pub fn node_unchanged(&self) -> bool {
        let guard = self.node_guard.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        guard.is_none_or(|guard| guard().is_ok())
    }

    #[doc(hidden)]
    pub fn __set_probe_hook(&self, hook: Arc<dyn Fn(&str) + Send + Sync>) {
        *self.probe_hook.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hook);
    }

    #[doc(hidden)]
    pub fn __set_watch_source(&self, procs: Arc<dyn ProcessSource>, config: WatchConfig) {
        *self.watch_source.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = (procs, config);
    }

    /// 열린 터미널의 감시 등록. 열기·턴 끝이 `WatchControl`을 꺼내 묻는다
    pub fn watches(&self) -> Arc<WatchRegistry> {
        self.watches.clone()
    }

    /// 훅 스크립트를 돌릴 node의 절대 경로(설정으로 받은 값 그대로)
    pub fn node_path(&self) -> &str {
        &self.config.node_path
    }

    /// 기억 맵. 감시(T4)와 복구가 같은 `expected`를 읽는다
    pub fn gateways(&self) -> Arc<HostGateways> {
        self.gateways.clone()
    }

    /// 옛 `HOST_BACKEND.prepare`. 관문 주소(`gateway`)는 `{"hookUrl","hookToken","telemetryToken","mcpUrl","mcpToken"}` 글이다(관문 서버를 띄우는 조각이 이 꼴로 준다).
    /// 이 컴퓨터 방식이 아닌 서버면 403, 지원하지 않는 CLI면 501이다
    pub async fn prepare_checked(&self, target: &TerminalTarget, gateway: Option<&str>) -> Result<String, HostPrepareError> {
        if !(self.config.local_folder_allowed)() {
            return Err(HostPrepareError::new(403, NOT_LOCAL_MESSAGE));
        }
        let kind = match target.cli.as_deref() {
            None => CliKind::Claude,
            Some(name) => CliKind::parse(name).ok_or_else(|| HostPrepareError::new(409, format!("알 수 없는 CLI입니다: {name}")))?,
        };
        if kind != CliKind::Claude {
            return Err(HostPrepareError::new(501, format!("{} 터미널은 이 엔진이 아직 열지 못합니다(실험, 옛 Node 쪽에만 있습니다)", kind.as_str())));
        }
        let config_dir = self.config.account_dir.as_ref().and_then(|pick| pick(target)).filter(|dir| !dir.is_empty());
        // CLI를 먼저 찾는다. 못 찾으면 그 오류가 그대로 화면에 간다
        let cli_path = find_host_cli(&self.config.env, kind).await.map_err(|message| HostPrepareError::new(409, message))?;
        // 사용자의 Claude 상태 줄은 b-studio 상태 줄이 이어 부른다(#920). 읽기만 한다
        let status_line = {
            let (config_dir, home) = (config_dir.clone(), env_get(&self.config.env, "HOME").map(str::to_owned));
            tokio::task::spawn_blocking(move || user_status_line_command(config_dir.as_deref(), home.as_deref()))
                .await
                .map_err(|_| HostPrepareError::new(500, "사용자 상태 줄을 읽다 멈췄습니다"))?
        };
        let Some(gateway) = gateway else {
            return Ok(String::new());
        };
        let address = parse_gateway_address(gateway).map_err(|message| HostPrepareError::new(500, message))?;
        let cli = HostCliFiles { kind, cli_path, node_path: self.config.node_path.clone(), config_dir, status_line };
        let (root, sandbox_id) = (self.config.gateway_root.clone(), target.sandbox_id.clone());
        let work = {
            let (address, cli) = (address.clone(), cli.clone());
            move || -> Result<(String, Vec<GatewayFile>), String> {
                let dir = host_gateway::prepare_gateway_dir(&root, &sandbox_id).map_err(gateway_error_for_response)?;
                let place = dir.to_string_lossy().into_owned();
                let files = host_files::expected_host_gateway_files(&address, &place, &cli).map_err(|error| host_files::gateway_error_message(&error))?;
                let expected: Vec<GatewayFile> = files.into_iter().map(|file| GatewayFile { name: file.name, content: file.content, mode: file.mode }).collect();
                host_gateway::write_gateway_files(&dir, &expected, STATUSLINE_FILE).map_err(gateway_error_for_response)?;
                Ok((place, expected))
            }
        };
        let (place, expected) = tokio::task::spawn_blocking(work)
            .await
            .map_err(|_| HostPrepareError::new(500, "관문 폴더를 쓰다 멈췄습니다"))?
            .map_err(|message| HostPrepareError::new(500, message))?;
        // 감시가 꺼내 쓸 것을 폴더 경로로 기억한다. 기대 파일(내용·권한의 근거)을 여기서 한 번 만들어 두고 검사·복구에 쓴다
        self.gateways.insert(SavedGateway {
            sandbox_id: target.sandbox_id.clone(),
            place: place.clone(),
            address,
            cli,
            root: self.config.gateway_root.clone(),
            expected,
            workdir: target.root.clone(),
            model: target.model.clone(),
            forgotten: AtomicBool::new(false),
            restore_hook: Mutex::new(None),
        });
        Ok(place)
    }

    async fn open_checked(&self, place: &str, options: OpenOptions) -> Result<Arc<dyn PtyHandle>, String> {
        if place.is_empty() {
            return Err("관문 없이 준비한 터미널은 이 엔진이 아직 열지 못합니다".to_owned());
        }
        let saved = self.gateways.get(place).ok_or_else(|| "준비한 관문을 찾지 못했습니다. 터미널을 닫았다가 다시 여세요".to_owned())?;
        // ping 뒤 PTY를 띄우기 직전에도 본다: 그 사이에 바뀐 node가 CLI의 첫 훅을 돌리지 않게
        if !self.node_unchanged() {
            return Err("훅을 돌리는 node가 바뀌어 열지 않았습니다. 서버를 다시 띄우세요".to_owned());
        }
        let launch = host_files::pty_launch(
            Some(place),
            saved.cli.kind,
            &self.config.env,
            options.initial_prompt.as_deref(),
            options.resume_conversation.as_deref(),
            saved.model.as_deref(),
            &host_files::host_account_env(saved.cli.kind, saved.cli.config_dir.as_deref()),
        )?;
        let size = super::terminal_core::clamp_size(Some(f64::from(options.size.cols)), Some(f64::from(options.size.rows)));
        let options = OpenOptions { size, ..options };
        let (workdir, file, args, env) = (saved.workdir.clone(), launch.file, launch.args, launch.env);
        tokio::task::spawn_blocking(move || spawn_host_pty(&file, &args, &workdir, &env, options))
            .await
            .map_err(|_| "터미널을 띄우다 멈췄습니다".to_owned())?
            // PTY 오류에는 실행 파일·작업 폴더의 서버 경로가 든다: 응답에는 일반 글을, 자세한 글은 서버 로그로(ADR-342)
            .map_err(|message| {
                eprintln!("[b-studio] 이 컴퓨터에서 터미널을 열지 못했습니다(응답에는 경로를 싣지 않았습니다): {}", js::trim(&message).replace('\n', " "));
                PTY_FAILED_MESSAGE.to_owned()
            })
    }

    /// 관문 폴더의 훅 스크립트를 node로 `ping` 해 닿는지 본다(옛 `probeHostGateway`). 확인하지 못하면 `false`다
    async fn probe(&self, place: &str) -> bool {
        let Some(saved) = self.gateways.get(place) else {
            return false;
        };
        // 터미널이 쓰는 그 폴더가 쓴 그대로인가(같은 `expected`). 고쳐 쓰인 스크립트를 돌려 "닿았다"를 얻지 않는다
        let checked = saved.clone();
        match tokio::task::spawn_blocking(move || checked.violations()).await {
            Ok(bad) if bad.is_empty() => {}
            _ => return false,
        }
        let hook = self.probe_hook.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        if let Some(hook) = hook {
            hook(place);
        }
        // 확인한 바이트를 그대로 돌린다: 디스크의 스크립트를 다시 열지 않는다(확인과 실행 사이에 바뀌어도 확인하지 않은 바이트가 돌지 않는다).
        // `node --input-type=module -e <본문> b-studio-hook.mjs ping`이면 `process.argv[2]`가 `ping`이고, 스크립트가 옆의 주소 파일을
        // `new URL('./b-studio-gateway.json', import.meta.url)`로 읽는 자리는 현재 폴더(관문 폴더)로 풀린다. 주소 파일은 여전히 디스크에서 읽는다(감시가 맡는다)
        let Some(body) = saved.expected.iter().find(|file| file.name == HOOK_SCRIPT_NAME).map(|file| file.content.clone()) else {
            return false;
        };
        let mut command = Command::new(&self.config.node_path);
        command
            .args(["--input-type=module", "-e"])
            .arg(body)
            .arg(HOOK_SCRIPT_NAME)
            .arg("ping")
            .current_dir(place)
            .env_clear()
            .envs(self.config.env.iter().map(|(key, value)| (key.as_str(), value.as_str())))
            // 훅 스크립트는 `ping`에서도 표준 입력을 다 읽는다. 입력이 없어도 바로 닫아 준다
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let Ok(mut child) = command.spawn() else {
            return false;
        };
        match tokio::time::timeout(Duration::from_secs(HOST_PING_SECONDS + 10), child.wait()).await {
            // ping을 돌린 node가 정해 둔 그 파일이어야 닿은 것이다(ping 사이에 바뀌었으면 바뀐 node로 얻은 답이다)
            Ok(Ok(status)) => status.success() && self.node_unchanged(),
            _ => false,
        }
    }
}

/// 이 컴퓨터 방식 터미널의 앞(전경) 프로세스 그룹이 무엇인가(#1873, Node `hostForeground`와 같은 규칙). 시작 창 키를 열어 주는 근거라 **여는 쪽이고 좁게**,
/// 상태가 "CLI가 끝났다"로 읽는 `Shell`은 확인될 때만 준다.
/// - 셸 pid나 앞 그룹을 모르거나 2보다 작으면 모름
/// - 앞 그룹이 셸이면: 작업 제어를 하는 셸(zsh)로 띄웠으면 `Shell`, 아니면(bash --rcfile, /bin/sh -c: CLI가 셸 그룹에서 돈다) 모름
/// - 그룹 대표의 진짜 argv가 감싸개가 붙이는 정확한 자리(`hooked_argv`, 감시가 쓰는 것과 같다)면 `Cli`. 대표가 끝났으면 `Other`, argv를 읽지 못하면 모름, 그 밖은 `Other`
pub fn host_foreground(shell_pid: Option<u32>, group: Option<i32>, job_control: bool, settings_path: &str, mcp_path: &str, read_argv: &dyn Fn(i64) -> std::io::Result<Option<Vec<String>>>) -> Foreground {
    let (Some(shell), Some(group)) = (shell_pid.map(i64::from), group.map(i64::from)) else { return Foreground::Unknown };
    if shell < 2 || group < 2 {
        return Foreground::Unknown;
    }
    if group == shell {
        return if job_control { Foreground::Shell } else { Foreground::Unknown };
    }
    match read_argv(group) {
        Err(_) => Foreground::Unknown,
        Ok(None) => Foreground::Other,
        Ok(Some(argv)) if jangseung_session::terminal::watch::hooked_argv(&argv, settings_path, mcp_path, None) => Foreground::Cli,
        Ok(Some(_)) => Foreground::Other,
    }
}

impl TerminalBackend for HostTerminalBackend {
    /// 옛 `HOST_BACKEND.foreground`(#1873). claude만 판정하고(이 엔진의 관문은 자체 CLI가 없다), 관문 없이 연 터미널·기억한 관문이 없으면 모름
    fn foreground(&self, place: &str, handle: &Arc<dyn PtyHandle>) -> Foreground {
        if place.is_empty() {
            return Foreground::Unknown;
        }
        let Some(saved) = self.gateways.get(place) else { return Foreground::Unknown };
        if saved.cli.kind != CliKind::Claude {
            return Foreground::Unknown;
        }
        let expect = ProcessExpect::of(&saved);
        // 띄울 때와 같은 환경·같은 결정이다(설정 환경은 서버가 뜬 뒤 바뀌지 않는다)
        let job_control = host_files::host_shell_job_control(Some(place), &self.config.env);
        host_foreground(handle.pid(), handle.foreground_process_group(), job_control, &expect.settings_path, &expect.mcp_path, &jangseung_io::process_argv::process_argv)
    }

    fn prepare<'a>(&'a self, target: &'a TerminalTarget, gateway: Option<&'a str>) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async move { self.prepare_checked(target, gateway).await.map_err(|error| error.message) })
    }

    fn open<'a>(&'a self, place: &'a str, options: OpenOptions) -> BoxFut<'a, Result<Arc<dyn PtyHandle>, String>> {
        Box::pin(self.open_checked(place, options))
    }

    fn remove<'a>(&'a self, sandbox_id: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            let (root, id, gateways) = (self.config.gateway_root.clone(), sandbox_id.to_owned(), self.gateways.clone());
            tokio::task::spawn_blocking(move || {
                // 먼저 잊는다: 지우는 사이에 감시의 복구가 토큰이 든 파일을 다시 쓰지 못하게 한다(ADR-277)
                gateways.forget_sandbox(&id);
                host_gateway::remove_gateway_config(&root, &id)
            })
            .await
            .map_err(|_| "관문 설정을 지우다 멈췄습니다".to_owned())?
            .map_err(gateway_error_for_response)?;
            Ok(())
        })
    }

    fn reachable<'a>(&'a self, place: &'a str) -> BoxFut<'a, bool> {
        Box::pin(self.probe(place))
    }

    fn unreachable_message(&self) -> String {
        UNREACHABLE_MESSAGE.to_owned()
    }

    /// 옛 `HOST_BACKEND.watch`(ADR-277). 관문 없이 연 터미널(빈 자리)은 감시하지 않는다. 기억한 관문이 없으면 조용히 넘어가지 않고 문제를 보고하는 감시를 내준다.
    /// 감시는 `target.sandbox_id`로 등록되고, 돌려주는 멈춤 함수가 감시를 멈추고 등록을 지운다(짝)
    fn watch(&self, place: &str, handle: Arc<dyn PtyHandle>, target: &TerminalTarget, report: Arc<dyn Fn(String) + Send + Sync>) -> Option<WatchStop> {
        if place.is_empty() {
            return None;
        }
        const NO_MEMORY: &str = "관문 감시를 시작하지 못했습니다(기억한 관문이 없습니다)";
        let watch = match self.gateways.get(place) {
            None => HostWatch::missing(report, NO_MEMORY),
            Some(_) if tokio::runtime::Handle::try_current().is_err() => HostWatch::missing(report, "관문 감시를 시작하지 못했습니다(실행기를 찾지 못했습니다)"),
            Some(saved) => {
                let (procs, config) = self.watch_source.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
                let node_guard = self.node_guard.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
                HostWatch::spawn(WatchSetup {
                    files: Arc::new(GatewayFiles::new(saved.clone(), Some(self.gateways.clone())).with_node_guard(node_guard)),
                    expect: ProcessExpect::of(&saved),
                    // PTY의 pid. 모르면 프로세스 검사는 "할 수 없음"이다(0으로 바꾸지 않는다)
                    root_pid: handle.pid().map(i64::from),
                    procs,
                    report,
                    config,
                })
            }
        };
        let registration = self.watches.register(&target.sandbox_id, watch.control());
        Some(Box::new(move || {
            watch.stop();
            drop(registration);
        }))
    }

    fn accepts_initial_prompt(&self) -> bool {
        true
    }

    fn accepts_resume(&self) -> bool {
        true
    }
}
