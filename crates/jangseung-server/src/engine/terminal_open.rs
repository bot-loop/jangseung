//! 터미널 열기 앞 준비(H8a+b, ADR-337, #1807)와 열기 성공 길(H8c, ADR-339, #1811). 엔진이 이 컴퓨터 방식 터미널 백엔드(`HostTerminalBackend`)를 쥐고, 훅 스크립트를 돌릴 node 경로를 정하고,
//! 처리기에 감시 등록부(`with_watches`)를 꽂고, **열기 범위**를 claude-code + 이 컴퓨터 방식으로 좁힌다. `open_terminal`이 열기 라우트의 `open` 분기다:
//! 준비 → 관문(처리기 꽂음) → `TerminalCore::open`(ping이 통과한 뒤에만 PTY) → 실패·패닉이면 되돌림.
//!
//! **막는 검사로서 지키는 것**(AGENTS.md "막는 검사를 고칠 때")
//! - `open_scope`는 **허용 목록(여는 쪽)**이다. 넓게 맞추면 범위 밖이 범위 안이 된다. 그래서 이름은 글자 그대로(`claude-code`) 견주고(공백·대소문자·보이지 않는 글자를 다듬지 않는다),
//!   읽지 못한 값(`None`)은 모두 거절한다. `terminal_backend_reason`은 이 컴퓨터 방식의 codex·api를 통과시키므로(그것은 "띄울 수 있는 AI인가"를 묻는 다른 질문이다) 이 함수가 닫는다.
//! - `resolve_hook_node`는 **여는 쪽**이다(훅 스크립트를 돌릴 실행 파일을 정한다). 절대 경로가 아니거나, 제어 문자가 끼었거나, 실행 파일이 아니면 거절한다. 링크는 풀어 실제 경로로 쓴다
//!   (정한 뒤에 링크가 다른 파일로 바뀌어도 이 값은 그대로다). 환경 변수가 틀리면 PATH로 돌아가지 않는다(틀린 설정을 조용히 다른 파일로 바꾸지 않는다). PATH의 상대 항목은 건너뛴다(현재 폴더의 `node`를 집지 않는다).
//!   찾지 못하면 열기를 거절한다. 거절 글에는 서버의 경로를 싣지 않는다.
//! - 스크립트는 node로 받지 않는다(첫 바이트가 ELF·Mach-O여야 한다): 버전 관리자의 shim은 작업 폴더의 파일을 읽어 실제로 돌 node를 고를 수 있다.
//! - 백엔드를 한 번 만든 뒤에도 `host_backend`는 부를 때마다 node가 아직 **그 파일**인지 다시 본다: 경로뿐 아니라 신원(장치·inode·크기·ctime·mtime)까지 견준다.
//!   같은 사용자로 도는 에이전트는 사용자 소유의 node를 같은 자리에서 덮어쓸 수 있고, 덮어쓰면 ctime이 바뀐다(같은 사용자는 되돌리지 못한다). 바뀌었으면 서버를 다시 띄울 때까지 거절한다.
//!   백엔드는 바꾸지 않는다(열린 터미널의 감시 등록부를 잃지 않게). 서버는 시작할 때 한 번 정해 둔다(`main.rs`): 첫 열기 전에 PATH 앞쪽 폴더에 심은 파일이 굳지 않게.
//!
//! 옛 Node와 다르게 한 곳(의도): Node는 훅 스크립트를 자기 자신(`process.execPath`)으로 돌린다. 이 엔진은 Node가 아니라서 환경 변수 `JANGSEUNG_HOOK_NODE`(절대 경로) 또는 PATH의 `node`를 쓴다.
//! 훅 스크립트가 Node로 도는 것은 `b-studio hook` 하위 명령이 생길 때까지 받아들인다(#1806 결정 3, D6).

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use super::cleanup::CleanupConfig;
use super::create_run::CatchPanic;
use super::create::{self, TerminalMode};
use super::boot_run::LiveBoot;
use super::serve::EngineApp;
use super::terminal_host::{HostBackendConfig, HostTerminalBackend};
use super::close_revert::{EngineRevertEffects, RevertEffects};
use super::terminal_core::{BoxFut, SizeRequest, TerminalBackend, TerminalTarget};
use super::terminal_draft::{draft_file, draft_key_path, read_or_create_draft_key, DraftSeal, DraftSetup};
use super::terminal_scrollback::{scrollback_file, SaveGate, ScrollbackSetup};
use super::terminal_gateway::{start_with_handlers, GatewayHandlers};
use super::terminal_hooks::TerminalHooks;
use super::terminal_watch::NodeGuard;
use super::terminal_run::{EngineRunHost, RunHost};
use jangseung_guard::js_json::JsValue;
use crate::auth::{self, Env};

/// 훅 스크립트를 돌릴 node를 가리키는 환경 변수(절대 경로)
pub const HOOK_NODE_ENV: &str = "JANGSEUNG_HOOK_NODE";

const NODE_HELP: &str = "터미널의 훅 스크립트는 node로 돕니다. node의 절대 경로를 JANGSEUNG_HOOK_NODE에 적거나 PATH에 node를 두세요";

// ───────────────────────── 열기 범위 ─────────────────────────

/// 열기 범위를 가리는 사실. 값을 읽지 못했으면 `None`이다(그러면 거절한다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenScope {
    /// 이 컴퓨터 방식 터미널인가(`false`는 컨테이너 방식)
    pub host_mode: Option<bool>,
    /// 세션의 백엔드 이름(`claude-code`만 연다)
    pub backend: Option<String>,
    /// 내 폴더 방식인가(작업 복사본이 아니다)
    pub workspace_local: Option<bool>,
    /// 쓰기 범위가 걸린 세션인가(카드 맥락)
    pub scope_bound: Option<bool>,
}

/// 이 세션의 터미널을 이 엔진이 열 수 있는가. 허용 목록: 통과하는 것은 **claude-code + 이 컴퓨터 방식 + 작업 복사본 + 카드 맥락 없음**뿐이다.
/// 그 밖(codex·api·다른 CLI·컨테이너 방식·내 폴더 방식·카드 맥락)과 읽지 못한 값은 까닭을 달아 거절한다. 부르는 쪽이 501로 답한다
pub fn open_scope(facts: &OpenScope) -> Result<(), String> {
    let Some(host_mode) = facts.host_mode else { return Err("터미널 방식을 읽지 못해 열지 않습니다".to_owned()) };
    let Some(backend) = facts.backend.as_deref() else { return Err("세션의 AI를 읽지 못해 열지 않습니다".to_owned()) };
    let Some(workspace_local) = facts.workspace_local else { return Err("세션의 작업 방식을 읽지 못해 열지 않습니다".to_owned()) };
    let Some(scope_bound) = facts.scope_bound else { return Err("세션의 쓰기 범위를 읽지 못해 열지 않습니다".to_owned()) };
    // 판정은 실행 열기의 것과 한 곳이다(`check_eligibility`): 두 길이 다른 범위를 읽지 않게
    super::terminal_run::check_eligibility(&super::terminal_run::EligibilityFacts { host_mode, backend: backend.to_owned(), workspace_local, scope_bound })
}

/// 이 서버의 터미널 방식이 이 컴퓨터 방식인가. 방식을 정할 수 없으면(터미널을 쓸 수 없는 서버·모르는 `JANGSEUNG_TERMINAL` 값) `None`이다
pub fn host_mode_of(env: &Env) -> Option<bool> {
    let terminal = create::resolve_terminal(env);
    // 닫힌 서버(인증을 켠 서버 방식·인증 설정을 읽지 못함)도 `mode`는 적혀 온다: 쓸 수 없는 서버는 정하지 못한 것으로 읽는다
    if !terminal.allowed {
        return None;
    }
    terminal.mode.map(|mode| mode == TerminalMode::Host)
}

// ───────────────────────── node 경로 ─────────────────────────

/// 정한 node 파일의 신원. 같은 사용자로 도는 에이전트는 사용자 소유의 node(nvm 등)를 같은 경로·같은 권한으로 덮어쓸 수 있다. 경로만 보면 그것을 같은 파일로 읽는다.
/// 덮어쓰면 ctime이 바뀌고, 같은 사용자는 ctime을 되돌리지 못한다. 지우고 다시 만들면 inode·ctime이 바뀐다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeIdentity {
    dev: u64,
    ino: u64,
    size: u64,
    ctime: (i64, i64),
    mtime: (i64, i64),
}

/// 기계의 실행 파일인가(ELF·Mach-O·Mach-O 묶음). 스크립트(셸 shim 등)는 받지 않는다: 버전 관리자의 shim은 훅이 도는 작업 폴더의 파일을 읽어 실제로 돌 node를 고를 수 있다
fn native_executable(head: &[u8]) -> bool {
    const MAGICS: [[u8; 4]; 8] = [
        [0x7f, b'E', b'L', b'F'],
        [0xfe, 0xed, 0xfa, 0xce],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xce, 0xfa, 0xed, 0xfe],
        [0xcf, 0xfa, 0xed, 0xfe],
        [0xca, 0xfe, 0xba, 0xbe],
        [0xca, 0xfe, 0xba, 0xbf],
        [0xbe, 0xba, 0xfe, 0xca],
    ];
    head.len() >= 4 && MAGICS.iter().any(|magic| head[..4] == magic[..])
}

/// 실행할 수 있는 일반 파일인가(링크는 따라간다). 통과하면 링크를 푼 실제 경로와 그 파일의 신원. 거절 글에 경로를 싣지 않는다.
/// 신원과 첫 바이트는 연 파일 하나에서 읽는다(확인한 파일과 신원을 적은 파일이 같게)
fn check_node_file(path: &str) -> Result<(String, NodeIdentity), String> {
    use std::io::Read as _;
    use std::os::unix::fs::MetadataExt as _;
    let given = Path::new(path);
    if !given.is_absolute() {
        return Err("절대 경로가 아닙니다".to_owned());
    }
    if path.chars().any(char::is_control) {
        return Err("제어 문자가 들어 있습니다".to_owned());
    }
    let real = std::fs::canonicalize(given).map_err(|_| "그 자리에 파일이 없거나 읽을 수 없습니다".to_owned())?;
    let mut file = std::fs::File::open(&real).map_err(|_| "그 자리에 파일이 없거나 읽을 수 없습니다".to_owned())?;
    let meta = file.metadata().map_err(|_| "파일 정보를 읽을 수 없습니다".to_owned())?;
    if !meta.is_file() {
        return Err("일반 파일이 아닙니다".to_owned());
    }
    // 실행 권한은 이 프로세스의 사용자 기준으로 본다(`access(X_OK)`)
    let c_path = CString::new(real.as_os_str().as_bytes()).map_err(|_| "제어 문자가 들어 있습니다".to_owned())?;
    if unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } != 0 {
        return Err("실행 권한이 없습니다".to_owned());
    }
    let mut head = [0u8; 4];
    let read = file.read(&mut head).map_err(|_| "파일을 읽을 수 없습니다".to_owned())?;
    if !native_executable(&head[..read]) {
        return Err("기계의 실행 파일이 아닙니다(스크립트·shim은 쓰지 않습니다)".to_owned());
    }
    let identity = NodeIdentity { dev: meta.dev(), ino: meta.ino(), size: meta.size(), ctime: (meta.ctime(), meta.ctime_nsec()), mtime: (meta.mtime(), meta.mtime_nsec()) };
    let real = real.to_str().map(str::to_owned).ok_or_else(|| "경로가 UTF-8이 아닙니다".to_owned())?;
    Ok((real, identity))
}

/// 훅 스크립트를 돌릴 node의 실제 절대 경로를 정한다. 순서: `JANGSEUNG_HOOK_NODE`(있으면 그것만, 틀리면 거절) → `process_env`의 PATH에서 처음 찾은 실행 파일 `node`.
/// 환경 변수의 빈 값은 없는 것으로 읽는다(다른 설정 값과 같다). 찾지 못하면 `Err`다
pub fn resolve_hook_node(env: &Env, process_env: &[(String, String)]) -> Result<String, String> {
    resolve_hook_node_identity(env, process_env).map(|(path, _)| path)
}

/// `resolve_hook_node`와 같고, 정한 파일의 신원을 함께 준다(`host_backend`가 기억해 두고 다시 견준다)
fn resolve_hook_node_identity(env: &Env, process_env: &[(String, String)]) -> Result<(String, NodeIdentity), String> {
    let configured = env.get(HOOK_NODE_ENV).map(jangseung_guard::js::trim).filter(|value| !value.is_empty());
    if let Some(value) = configured {
        return check_node_file(value).map_err(|reason| format!("{HOOK_NODE_ENV}가 쓸 수 있는 node가 아닙니다({reason}). {NODE_HELP}"));
    }
    let path = jangseung_guard::env_name::lookup_env_pairs(process_env, "PATH").unwrap_or("");
    for dir in path.split(':') {
        // 빈 항목과 상대 항목은 현재 폴더를 가리킬 수 있다: 건너뛴다
        if !Path::new(dir).is_absolute() {
            continue;
        }
        let candidate: PathBuf = Path::new(dir).join("node");
        if let Some(candidate) = candidate.to_str() {
            if let Ok(found) = check_node_file(candidate) {
                return Ok(found);
            }
        }
    }
    Err(format!("node를 찾지 못했습니다. {NODE_HELP}"))
}

/// 정한 node가 지금도 **그 파일**인지 보는 검사(경로뿐 아니라 신원). 막는 쪽: 지워졌거나 실행 파일이 아니게 됐거나 다른 파일이 됐거나 내용이 바뀌었거나 읽지 못하면 모두 `Err`다.
/// 열기 앞(`host_backend`)과 감시 주기(`GatewayFiles`)가 같은 검사를 쓴다: 확인하는 쪽과 도는 쪽이 같은 파일을 같은 규칙으로 읽는다
fn node_guard(path: String, pinned: NodeIdentity) -> NodeGuard {
    Arc::new(move || match check_node_file(&path) {
        Ok((real, identity)) if real == path && identity == pinned => Ok(()),
        Ok(_) => Err("훅을 돌리는 node가 다른 파일로 바뀌었거나 내용이 바뀌었습니다".to_owned()),
        Err(reason) => Err(format!("훅을 돌리는 node를 더는 쓸 수 없습니다({reason})")),
    })
}

// ───────────────────────── 엔진이 쥐는 것 ─────────────────────────

/// 준비하지 못한 까닭. `status`는 열기 응답의 상태 코드다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRefusal {
    pub status: u16,
    pub message: String,
}

impl OpenRefusal {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
}

/// 열 준비가 끝난 것: 백엔드와, 같은 감시 등록부를 꽂은 세션 처리기
pub struct PreparedOpen {
    pub backend: Arc<HostTerminalBackend>,
    pub handlers: Arc<TerminalHooks>,
    host: EngineRunHost,
}

/// 열기가 실패한 까닭. `status`는 응답의 상태 코드다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFailure {
    pub status: u16,
    pub message: String,
}

/// Node `cliModelOverride`: 앞뒤 공백을 걷고, 비었거나 `local-cli`로 시작하면 없는 것이다
fn cli_model_override(model: &str) -> Option<String> {
    let value = jangseung_guard::js::trim(model);
    (!value.is_empty() && !value.starts_with("local-cli")).then(|| value.to_owned())
}

/// 터미널 CLI를 띄울 때 넘길 모델(#1842). 세션 모델이 "자동"(`auto`)이면 실제 단계(haiku·sonnet·opus·fable 별칭)로 바꾼다: `claude --model auto`는
/// unrecognized_model로 끝난다(트러블슈팅 880). 이 엔진은 구독 한도를 읽지 않으므로 한도는 모름으로 보고 규칙표(ADR-091)대로 고른다(fable 없음).
/// 만들기의 첫 요청 글이 있으면 그 글로, 없거나 읽기만 하는 요청이면 보통 만들기(sonnet)로 본다. 그 밖의 값은 지금처럼 `cli_model_override` 그대로다
pub fn terminal_launch_model(model_id: Option<&str>, initial_prompt: Option<&str>, now_ms: f64) -> Option<String> {
    let model = cli_model_override(model_id?)?;
    if !model.eq_ignore_ascii_case("auto") {
        return Some(model);
    }
    let build = initial_prompt.filter(|text| !text.starts_with(jangseung_session::terminal::classify::READ_ONLY_MARK)).unwrap_or("");
    let decision = jangseung_guard::cli_router::route_cli_tier_with_quota(build, "build", None, None, now_ms).ok()?;
    let parsed = jangseung_guard::js_json::parse(&decision).ok()?;
    // 못 고르면 모델 없이(로그인 계정의 기본 모델로) 띄운다. `auto`를 넘기지는 않는다
    parsed.prop("tier").and_then(JsValue::as_str).map(str::to_owned)
}

impl EngineApp {
    /// 이미 만들어 둔 백엔드(없으면 `None`). 만들지 않고 node도 다시 보지 않는다: 세션을 멈출 때 기억한 관문을 잊는 데만 쓴다
    pub(super) fn existing_host_backend(&self) -> Option<Arc<HostTerminalBackend>> {
        self.host_backend_cell().lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|(backend, _)| backend.clone())
    }

    /// 이 서버의 이 컴퓨터 방식 터미널 백엔드. 처음 부를 때 만들고 그 뒤로는 같은 것을 준다(감시 등록부와 준비한 관문의 기억이 한 곳에 있게).
    /// 만들지 못하면(node·관문 폴더) 까닭을 돌려주고 기억하지 않는다. 만든 뒤에도 부를 때마다 node가 아직 쓸 수 있는지 다시 본다
    pub fn host_backend(&self) -> Result<Arc<HostTerminalBackend>, String> {
        let mut cell = self.host_backend_cell().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((existing, pinned)) = cell.as_ref() {
            // 정한 뒤에 node가 지워졌거나, 실행 파일이 아니게 됐거나, 다른 파일이 되었거나, 같은 자리에서 내용이 바뀌었으면 거절한다. 백엔드는 바꾸지 않는다
            return match check_node_file(existing.node_path()) {
                Ok((real, identity)) if real == existing.node_path() && identity == *pinned => Ok(existing.clone()),
                Ok(_) => Err(format!("정해 둔 node가 다른 파일로 바뀌었거나 내용이 바뀌었습니다. 서버를 다시 띄우세요. {NODE_HELP}")),
                Err(reason) => Err(format!("정해 둔 node를 더는 쓸 수 없습니다({reason}). {NODE_HELP}")),
            };
        }
        let process_env = self.process_env();
        let (node_path, identity) = resolve_hook_node_identity(self.env(), &process_env)?;
        let gateway_root = CleanupConfig::from_env(self.env())?.gateway_root.clone();
        let env = self.env().clone();
        let config = HostBackendConfig {
            // 인증을 끈 개인 PC 모드에서만 준비한다(옛 `localFolderAllowed`). 부를 때마다 읽는다
            local_folder_allowed: Arc::new(move || auth::auth_mode_name(&env) == Some("none")),
            gateway_root,
            node_path,
            env: process_env,
            account_dir: None,
        };
        let backend = Arc::new(HostTerminalBackend::new(config));
        // 감시가 주기마다 같은 파일인지 다시 본다: 열린 뒤에 덮어쓴 node가 다음 훅부터 돌지 못하게(ADR-339)
        backend.set_node_guard(node_guard(backend.node_path().to_owned(), identity));
        *cell = Some((backend.clone(), identity));
        Ok(backend)
    }

    /// 열기 앞 준비: 세션을 확인하고, 열기 범위를 보고(`open_scope`), 백엔드를 쥐고, 감시 등록부를 꽂은 처리기를 만든다. 열기 분기(H8c)가 부른다. **아무것도 만들거나 띄우지 않는다**(관문·터미널·파일).
    /// 거절은 모두 닫는 쪽이다: 범위 밖·읽지 못함·node 없음은 501, 열 수 없는 세션(없음·이 서버가 만들지 않음·멈춤)은 409다. 거절 글에 서버의 경로를 싣지 않는다
    pub async fn prepare_terminal_open(self: &Arc<Self>, id: &str) -> Result<PreparedOpen, OpenRefusal> {
        let host = self.terminal_run_host(id).await.map_err(|_| OpenRefusal::new(409, "열 수 있는 세션이 아닙니다(없거나 이 서버가 만들지 않았거나 멈췄습니다)"))?;
        if !host.still_current() {
            return Err(OpenRefusal::new(409, "열 수 있는 세션이 아닙니다(없거나 이 서버가 만들지 않았거나 멈췄습니다)"));
        }
        let facts = host.eligibility();
        // 방식은 `terminal_run_host`가 읽는 값과 따로 읽는다: 읽지 못하면(터미널을 쓸 수 없는 서버) 거절한다
        let host_mode = host_mode_of(self.env());
        let scope = OpenScope { host_mode, backend: Some(facts.backend), workspace_local: Some(facts.workspace_local), scope_bound: Some(facts.scope_bound) };
        open_scope(&scope).map_err(|reason| OpenRefusal::new(501, reason))?;
        // 내 폴더 방식: CLI를 띄울 사용자 폴더 자리가 만들 때의 폴더인가. 아니면(링크·파일·없음) 관문도 PTY도 만들지 않는다(막는 쪽, 409: 열 수 없는 세션 상태). 글에 서버 경로를 싣지 않는다
        host.boot().local_folder_unchanged().map_err(|reason| OpenRefusal::new(409, reason))?;
        let backend = self.host_backend().map_err(|reason| OpenRefusal::new(501, reason))?;
        let handlers = self.terminal_handlers_watched(id, backend.watches()).await.map_err(|_| OpenRefusal::new(409, "세션 표를 읽지 못해 열지 않습니다"))?;
        Ok(PreparedOpen { backend, handlers, host })
    }

    /// `POST /api/sessions/:id/terminal`의 `open`(Node `openSessionTerminal(id, sessionTerminalTarget(id), body)`). 순서: 준비(범위·node·처리기, 아무것도 만들지 않음) →
    /// 관문 띄우기(`TerminalCore::open`이 부른다) → 훅 ping이 통과해야만 PTY → 감시 등록. 성공하면 `Ok`(응답은 200 `{"ok":true}`).
    ///
    /// **되돌림**(실패·패닉·Future가 버려짐·종료 신호): 여는 일은 따로 띄운 작업이라 부른 쪽이 끊겨도 끝까지 가고, 실패하면(패닉 포함) 그 작업이 이 세션의 관문 서버를 닫고 관문 폴더의 파일(토큰 포함)과
    /// 기억한 관문을 지운다. PTY·감시 등록은 코어가 실패 때 거둔다. 터미널이 이미 살아 있거나 다른 열기가 도는 중이면 건드리지 않는다(그 터미널의 것이다).
    /// 남는 한계: 종료 신호 뒤 프로세스가 곧바로 끝나면 되돌리는 작업이 돌 틈이 없어 관문 폴더(0700)가 남을 수 있다(다음 시작의 정리가 치운다).
    pub async fn open_terminal(self: &Arc<Self>, id: &str, size: SizeRequest) -> Result<(), OpenFailure> {
        self.open_terminal_with(id, size, None).await.map(|_| ())
    }

    /// `open_terminal`에 첫 요청(`initial_prompt`)을 CLI 실행 인자로 넘기는 길을 더한 것(Node `openSessionTerminal(..., { initialPrompt })`, T9, ADR-340).
    /// 돌려주는 값은 첫 요청을 실제로 넘겼는가: 터미널이 이미 살아 있거나 다른 열기가 도는 중이면 코어가 새로 열지 않아 넘기지 못하고 `false`다.
    /// **첫 요청이 들어오는 길은 이 인자뿐이다**: 열기 라우트는 `None`을 넘기고, 본문에서 첫 요청을 읽지 않는다. 글을 다듬는 일은 부르는 쪽(`first_request::terminal_paste_text`)이 하고
    /// 이 함수는 받은 글을 그대로(다시 정규화하지 않고) 코어에 넘긴다. CLI 인자로 조립하는 자리(`pty_launch`)가 `first_prompt_arg`로 마지막 검사를 건다(NUL·빈 글·길이)
    pub async fn open_terminal_with(self: &Arc<Self>, id: &str, size: SizeRequest, initial_prompt: Option<String>) -> Result<bool, OpenFailure> {
        let PreparedOpen { backend, handlers, host } = self.prepare_terminal_open(id).await.map_err(|refusal| OpenFailure { status: refusal.status, message: refusal.message })?;
        let host = Arc::new(host);
        let boot = host.boot().clone();
        let sandbox_id = boot.sandbox_id().to_owned();
        let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |elapsed| elapsed.as_millis() as f64);
        let model = host
            .with_snapshot(|snapshot| terminal_launch_model(snapshot.prop("modelId").and_then(JsValue::as_str), initial_prompt.as_deref(), now_ms))
            .flatten();
        let weak = Arc::downgrade(self);

        let gateway: Arc<dyn Fn() -> BoxFut<'static, Result<String, String>> + Send + Sync> = {
            let (weak, id, handlers) = (weak.clone(), id.to_owned(), handlers);
            Arc::new(move || {
                let (weak, id, handlers) = (weak.clone(), id.clone(), handlers.clone());
                Box::pin(async move {
                    let app = weak.upgrade().ok_or_else(|| "서버가 끝나는 중입니다".to_owned())?;
                    let handlers: Arc<dyn GatewayHandlers> = handlers;
                    let address = app.gateways().ensure(&id, start_with_handlers(move || handlers, "127.0.0.1".to_owned())).await?;
                    Ok(serde_json::json!({ "hookUrl": address.hook_url, "hookToken": address.hook_token, "telemetryToken": address.telemetry_token, "mcpUrl": address.mcp_url, "mcpToken": address.mcp_token }).to_string())
                })
            })
        };
        let target = TerminalTarget {
            sandbox_id: sandbox_id.clone(),
            // CLI의 작업 폴더는 작업 트리다: 내 폴더 방식은 사용자 폴더(Node `sessionTerminalTarget`의 `session.snapshot.workDir`), 작업 복사본 방식은 작업 복사본
            root: boot.work_tree().to_owned(),
            cli: Some("claude".to_owned()),
            model,
            alive: Some({
                let host = host.clone();
                Arc::new(move || host.still_current())
            }),
            gateway: Some(gateway),
            resume_conversation: Some({
                let boot = boot.clone();
                // 기억한 대화가 지금 띄울 CLI의 것일 때만 이어 붙인다
                Arc::new(move || boot.terminal_conversation().filter(|(cli, _)| cli == "claude").map(|(_, conversation)| conversation))
            }),
            on_violation: Some({
                let (weak, id, backend) = (weak, id.to_owned(), backend.clone());
                Arc::new(move |reason: &str| {
                    // 감시가 찾은 위반(관문 파일 변조·훅 없이 뜬 CLI·훅 node가 바뀜)은 세션 쪽에서 처리한다(Node `terminalViolation(id, reason)`)
                    let (Some(app), Ok(runtime)) = (weak.upgrade(), tokio::runtime::Handle::try_current()) else {
                        eprintln!("[b-studio] 감시가 찾은 위반을 세션에 알리지 못했습니다(서버가 끝나는 중이거나 실행기를 찾지 못했습니다): {reason}");
                        return;
                    };
                    let (id, reason, backend) = (id.clone(), reason.to_owned(), backend.clone());
                    runtime.spawn(async move {
                        match app.terminal_violation_host(&id).await {
                            Ok(violation_host) => super::violation_run::terminal_violation(&violation_host, &reason).await,
                            Err(message) => eprintln!("[b-studio] 감시가 찾은 위반을 받을 세션이 없습니다({message}): {reason}"),
                        }
                        // 훅을 돌리는 node가 바뀌었으면 터미널을 닫는다: 바뀐 node가 도는 훅은 관문에 닿지 않을 수 있어(위반을 받을 길이 그 훅뿐이다)
                        // 세션에 담은 위반만으로는 CLI를 멈추지 못한다. 새 열기는 `host_backend`가 서버를 다시 띄울 때까지 거절한다
                        let node_changed = tokio::task::spawn_blocking(move || !backend.node_unchanged()).await.unwrap_or(true);
                        if node_changed {
                            app.terminals().close(&id);
                        }
                    });
                })
            }),
            tap: None,
            scrollback: Some(scrollback_setup(&boot, host.shared(), id)),
            draft: draft_setup(&boot, host.shared(), id, self.env().clone()).await,
            // 코어가 열기 표시를 쥔 채 부른다(실패·패닉): 되돌림과 새 열기가 겹치지 않는다
            on_open_failed: Some({
                let (weak, id, sandbox_id, backend) = (Arc::downgrade(self), id.to_owned(), sandbox_id.clone(), backend.clone());
                Arc::new(move || {
                    let (weak, id, sandbox_id, backend) = (weak.clone(), id.clone(), sandbox_id.clone(), backend.clone());
                    Box::pin(async move { undo_open(weak.upgrade(), &id, &sandbox_id, &backend).await })
                })
            }),
        };

        let (app, session) = (self.clone(), id.to_owned());
        let backend_for_open: Arc<dyn TerminalBackend> = backend;
        // 부른 쪽이 끊겨도 끝까지 가는 별도 작업이다. 되돌림은 코어가 열기 표시를 쥔 채 `on_open_failed`로 한다(여기서 하면 새 열기와 겹친다).
        // 기다리던 쪽(다른 열기가 실패)·이미 열린 터미널 갈래는 되돌리지 않는다: 그 관문은 이 요청의 것이 아니다
        let work = tokio::spawn(async move {
            let core = app.terminals().clone();
            match CatchPanic::new(async { core.open(&session, Arc::new(target), size, backend_for_open, initial_prompt).await }).await {
                Ok(Ok(outcome)) => Ok(outcome.initial_prompt_used),
                Ok(Err(error)) => Err(OpenFailure { status: error.status, message: error.message }),
                Err(()) => Err(OpenFailure { status: 500, message: "터미널을 여는 중 내부 오류가 났습니다".to_owned() }),
            }
        });
        work.await.unwrap_or_else(|_| Err(OpenFailure { status: 500, message: "터미널을 여는 작업이 끝나지 못했습니다".to_owned() }))
    }
}

/// 화면 꼬리의 저장 설정(ADR-368). 파일은 세션 상태 폴더 아래다. **시크릿을 쥔 세션은 쓰지 않는다**: 이 엔진은 세션의 시크릿 값을 쥐지 않아 화면에서 그 값을 가릴 수 없다.
/// 저장할 때마다 시크릿 선언이 없음을 다시 확인하고(세션 중 선언도 잡는다, #1879) 확인하지 못했으면(마지막 체크포인트를 모름·읽지 못함 포함) 쓰지 않는다. 지킴이 스레드에서 부른다
fn scrollback_setup(boot: &Arc<LiveBoot>, shared: &super::serve::Shared, id: &str) -> ScrollbackSetup {
    ScrollbackSetup::new(scrollback_file(Path::new(boot.state_dir())), secrets_gate(boot, shared, id))
}

/// 저장해도 되는가(화면 꼬리·쓰다 만 글이 같이 쓴다): 시크릿 선언이 없음을 마지막 체크포인트에서 다시 확인한다. 확인하지 못했으면 `false`다
fn secrets_gate(boot: &Arc<LiveBoot>, shared: &super::serve::Shared, id: &str) -> SaveGate {
    let effects = Arc::new(EngineRevertEffects::new(boot.clone(), shared.clone(), id));
    let runtime = tokio::runtime::Handle::current();
    Arc::new(move || {
        let Ok(sha) = RevertEffects::last_checkpoint_sha(effects.as_ref()) else { return false };
        !sha.is_empty() && runtime.block_on(effects.secrets_undeclared_now(&sha)).is_ok()
    })
}

/// 쓰다 만 글의 저장 설정(ADR-369). 도장 열쇠는 작업 복사본 밖(로컬 토큰과 같은 폴더)에 있다. **열쇠를 읽거나 만들지 못하면 쓰다 만 글을 저장도 되살리지도 않는다**(`None`) —
/// 터미널은 연다(Node는 열쇠 오류로 열기가 실패한다). 시크릿을 쥔 세션은 저장할 때마다 `can_save`가 막는다
async fn draft_setup(boot: &Arc<LiveBoot>, shared: &super::serve::Shared, id: &str, env: Env) -> Option<DraftSetup> {
    let file = draft_file(Path::new(boot.state_dir()));
    let context = file.to_string_lossy().into_owned();
    let key = tokio::task::spawn_blocking(move || draft_key_path(&env).and_then(|path| read_or_create_draft_key(&path))).await;
    match key {
        Ok(Ok(key)) => Some(DraftSetup::new(file, DraftSeal::new(key, context), secrets_gate(boot, shared, id))),
        Ok(Err(message)) => {
            eprintln!("[b-studio] 쓰다 만 글의 도장 열쇠를 쓸 수 없어 쓰다 만 글을 지키지 않습니다: {message}");
            None
        }
        Err(_) => {
            eprintln!("[b-studio] 쓰다 만 글의 도장 열쇠를 읽다 내부 오류가 났습니다");
            None
        }
    }
}

/// 열기가 실패한 뒤 만들던 것을 되돌린다: 관문 서버, 관문 폴더의 파일(토큰 포함), 기억한 관문. **코어가 열기 표시를 쥔 채 부른다**(`on_open_failed`):
/// 그 사이의 새 열기는 기다리므로 여기서 지우는 것은 이 실패한 열기의 것뿐이다(PTY·감시 등록은 코어가 실패 때 거둔다). 서버가 끝나는 중이어도 폴더는 지운다. 하나가 실패해도 다음을 한다
async fn undo_open(app: Option<Arc<EngineApp>>, id: &str, sandbox_id: &str, backend: &Arc<HostTerminalBackend>) {
    // 토큰이 든 폴더와 기억한 관문을 먼저 지운다. 단계마다 패닉을 따로 잡아 한 단계가 죽어도 다음을 한다(독립 검토 L1)
    match CatchPanic::new(TerminalBackend::remove(backend.as_ref(), sandbox_id)).await {
        Ok(Ok(())) => {}
        Ok(Err(message)) => eprintln!("[b-studio] 열기에 실패한 터미널의 관문 설정을 지우지 못했습니다: {message}"),
        Err(()) => eprintln!("[b-studio] 열기에 실패한 터미널의 관문 설정을 지우다 내부 오류가 났습니다"),
    }
    // 관문 서버 닫기는 상한을 둔다: 열기 표시를 쥔 채 부르므로 여기서 매달리면 이 세션의 새 열기가 모두 기다린다
    if let Some(app) = app {
        match tokio::time::timeout(UNDO_CLOSE_LIMIT, CatchPanic::new(async { app.gateways().close(id).await })).await {
            Ok(Ok(())) => {}
            Ok(Err(())) => eprintln!("[b-studio] 열기에 실패한 터미널의 관문 서버를 닫다 내부 오류가 났습니다"),
            Err(_) => eprintln!("[b-studio] 열기에 실패한 터미널의 관문 서버를 상한 안에 닫지 못했습니다"),
        }
    }
}

/// 되돌림에서 관문 서버를 닫기를 기다리는 상한
const UNDO_CLOSE_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);
