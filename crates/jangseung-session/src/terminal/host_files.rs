//! 이 컴퓨터 방식 터미널의 관문 폴더 파일 맵 조립과 PTY 띄우기 값(ADR-274, #1593). 옛 구현은 `packages/sandbox/src/host-terminal.ts`의
//! `expectedHostGatewayFiles`(claude 갈래)·`hostShellLaunch`·`agentManagedMcp`이고, 훅 스크립트 본문은 `docker/agent-terminal.ts`의 `AGENT_HOOK_SCRIPT`였다.
//! Node를 모른다. 파일을 쓰고 견주는 일은 `jangseung_io::host_gateway`가 한다.
//!
//! **파일 맵은 쓰는 쪽과 검사하는 쪽이 같은 값을 쓴다.** 감시(`check_gateway_config`)가 "쓴 그대로인가"를 이 맵의 바이트로 견주므로,
//! 쓰기와 검사와 복구는 `expected_host_gateway_files`가 한 번 만든 같은 맵을 쓴다(부르는 쪽이 한 곳에 기억한다).
//!
//! **훅 스크립트 본문은 `b-studio-hook.mjs` 한 곳이다**(`include_str!`). TS의 `AGENT_HOOK_SCRIPT`는 템플릿 문자열이라 값을 Rust로 바꿔 끼울 길(napi)이 아직 없다.
//! 두 쪽이 같은 바이트인지는 TS 시험(`host-terminal-hook-script.test.ts`)과 고정한 벡터(`host-terminal-text-vectors.json`)가 지킨다. 훅의 이벤트 이름·시간 상한이
//! 바뀌면 TS 쪽 상수에서 이 파일을 다시 만든다(그 시험이 실패해 알려 준다).
//!
//! 이 조각은 claude 갈래만 만든다. 실험 갈래(codex·commandcode·opencode·gemini)와 API 모드의 자체 CLI는 맵을 만들지 않고 오류를 돌려준다(지우지 않았다. 옛 TS가 그대로 있다).

use super::gateway::{
    first_prompt_arg, cli_model_arg, host_bash_rc, host_cli_wrapper, host_fallback_command, host_gateway_settings_json, host_terminal_command, host_terminal_env,
    host_zsh_files, resume_conversation_arg, CliKind, GatewayError, ACCOUNT_DIR_ENV_CLAUDE, ACCOUNT_DIR_ENV_CODEX, CLI_MODEL_ENV, FIRST_PROMPT_ENV, HOOK_SCRIPT_NAME, MCP_FILE,
    RESUME_CONVERSATION_ENV, SETTINGS_FILE, WRAPPER_DIR,
};
use jangseung_guard::js;
use jangseung_guard::js_json::{self, JsObject, JsValue};
use std::path::Path;

/// 관문 폴더의 훅 스크립트 본문(옛 `AGENT_HOOK_SCRIPT`). 감시가 이 이름의 파일을 "쓴 그대로인가" 견준다
pub const AGENT_HOOK_SCRIPT: &str = include_str!("b-studio-hook.mjs");
/// 훅 스크립트가 관문 주소를 읽는 옆 파일(옛 `GATEWAY_FILE_NAME`)
pub const GATEWAY_FILE_NAME: &str = "b-studio-gateway.json";
/// 사용자의 원래 상태 줄을 적어 두는 옆 파일(옛 `STATUSLINE_FILE`, `jangseung_io::host_gateway::STATUSLINE_FILE`과 같은 이름)
pub const STATUSLINE_FILE: &str = "statusline.json";
const MCP_SERVER: &str = "b-studio";
const ZSH_DIR: &str = "shell/zsh";
const BASH_RC_FILE: &str = "shell/bashrc";
/// 관문 파일의 권한: 토큰이 들어 있어 이 사용자만 읽는다. 감싸개만 실행 권한이 있다
pub const FILE_MODE: u32 = 0o600;
pub const WRAPPER_MODE: u32 = 0o700;

/// 관문(훅 서버와 도구 서버)의 주소와 토큰(옛 `AgentGatewayAddress`)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayAddress {
    pub hook_url: String,
    /// 훅 라우트를 부르는 토큰. 관문 폴더의 주소 파일에만 적는다(훅 스크립트가 읽는다). CLI 설정의 `env`에는 싣지 않는다(#1887)
    pub hook_token: String,
    /// 관측 수신(`/v1/logs`)에만 쓰는 토큰(#1887). CLI 설정의 `env`(OTLP 머리글)에 싣는다
    pub telemetry_token: String,
    pub mcp_url: String,
    pub mcp_token: String,
}

/// 관문 폴더에 둘 파일 하나(이름은 관문 폴더 기준). `jangseung_io::host_gateway::GatewayFile`과 같은 칸이다
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostGatewayFile {
    pub name: String,
    pub content: String,
    pub mode: u32,
}

/// 파일 맵을 만들 때 필요한 CLI 값(옛 `HostCli`에서 claude 갈래가 읽는 것)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCliFiles {
    pub kind: CliKind,
    /// 이 컴퓨터에 깔린 CLI의 절대 경로
    pub cli_path: String,
    /// 훅 스크립트를 돌릴 node의 절대 경로
    pub node_path: String,
    /// 기본 계정이 아닐 때 계정 설정 폴더
    pub config_dir: Option<String>,
    /// 사용자가 쓰던 상태 줄 명령
    pub status_line: Option<String>,
}

fn obj(pairs: Vec<(&str, JsValue)>) -> JsValue {
    let mut object = JsObject::new();
    for (key, value) in pairs {
        object.set(key, value);
    }
    JsValue::Obj(object)
}

fn string(text: &str) -> JsValue {
    JsValue::Str(text.to_owned())
}

fn file(content: String) -> (String, u32) {
    (content, FILE_MODE)
}

/// CLI의 관리 MCP 설정(옛 `agentManagedMcp`를 `JSON.stringify(..., null, 2)` + 줄바꿈으로 쓴 글). 주소와 토큰을 그대로 적는다
pub fn managed_mcp_json(address: &GatewayAddress) -> String {
    let value = obj(vec![(
        "mcpServers",
        obj(vec![(
            MCP_SERVER,
            obj(vec![
                ("type", string("http")),
                ("url", string(&address.mcp_url)),
                (
                    "headers",
                    obj(vec![("Authorization", JsValue::Str(format!("Bearer {}", address.mcp_token)))]),
                ),
            ]),
        )]),
    )]);
    format!("{}\n", js_json::stringify_indent(&value, 2, &|s: &str| js::json_quote(s)))
}

/// 관문 주소 파일(옛 `JSON.stringify({ url, token })` + 줄바꿈)
pub fn gateway_address_file(address: &GatewayAddress) -> String {
    let value = obj(vec![("url", string(&address.hook_url)), ("token", string(&address.hook_token))]);
    format!("{}\n", js_json::stringify(&value))
}

/// 원래 상태 줄을 적는 파일(옛 `JSON.stringify({ command })` + 줄바꿈)
pub fn statusline_file(command: &str) -> String {
    format!("{}\n", js_json::stringify(&obj(vec![("command", string(command))])))
}

/// 관문 폴더에 있어야 할 파일: 이름(폴더 기준), 내용, 권한. 순서는 옛 `expectedHostGatewayFiles`의 claude 갈래와 같다
/// (설정, MCP, 훅 스크립트, 주소, 감싸개, 원래 상태 줄이 있으면 그것, zsh 네 파일, bash).
/// claude가 아닌 갈래는 만들지 않고 거절한다: 모르는 갈래를 claude 맵으로 쓰면 감시가 엉뚱한 파일을 기준으로 삼는다
pub fn expected_host_gateway_files(address: &GatewayAddress, dir: &str, cli: &HostCliFiles) -> Result<Vec<HostGatewayFile>, GatewayError> {
    if cli.kind != CliKind::Claude {
        return Err(GatewayError {
            title: format!("{} 터미널의 관문 파일은 이 엔진이 아직 만들지 못합니다", cli.kind.as_str()),
            detail: Some("claude만 지원합니다(나머지는 실험이라 옛 Node 쪽에만 있습니다)".to_owned()),
        });
    }
    let mut files: Vec<(String, (String, u32))> = vec![
        (
            SETTINGS_FILE.to_owned(),
            file(format!("{}\n", host_gateway_settings_json(dir, &cli.node_path, &address.hook_url, &address.telemetry_token))),
        ),
        (MCP_FILE.to_owned(), file(managed_mcp_json(address))),
        (HOOK_SCRIPT_NAME.to_owned(), file(AGENT_HOOK_SCRIPT.to_owned())),
        (GATEWAY_FILE_NAME.to_owned(), file(gateway_address_file(address))),
        (
            format!("{WRAPPER_DIR}/claude"),
            (host_cli_wrapper(dir, &cli.cli_path, cli.config_dir.as_deref()), WRAPPER_MODE),
        ),
    ];
    // 사용자의 원래 상태 줄(#920). 훅 스크립트가 옆의 이 파일을 읽어 이어 부른다. 비어 있으면(JS의 falsy) 쓰지 않는다
    if let Some(command) = cli.status_line.as_deref().filter(|command| !command.is_empty()) {
        files.push((STATUSLINE_FILE.to_owned(), file(statusline_file(command))));
    }
    for (name, content) in host_zsh_files(dir, cli.kind) {
        files.push((format!("{ZSH_DIR}/{name}"), file(content)));
    }
    files.push((BASH_RC_FILE.to_owned(), file(host_bash_rc(dir, cli.kind))));
    Ok(files.into_iter().map(|(name, (content, mode))| HostGatewayFile { name, content, mode }).collect())
}

// ───────────────────────── PTY 띄우기 ─────────────────────────

/// 가상 터미널로 띄울 것: 실행 파일, 인자, 환경(순서가 있다)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PtyLaunch {
    pub file: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// `hostShellLaunch`의 반환(환경은 셸이 더하는 값만)
struct ShellLaunch {
    file: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

fn env_get<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
}

/// 사용자의 로그인 셸을 열 방법(옛 `hostShellLaunch`). 관문 폴더가 없으면 셸 하나로 CLI를 띄우고 끝낸다.
/// `$SHELL`이 절대 경로의 zsh·bash면 시작 파일 자리를 관문 폴더로 돌리고, 그 밖(fish 등)은 `/bin/sh -c`로 감싸개 절대 경로를 띄운다
fn host_shell_launch(gateway_dir: Option<&str>, env: &[(String, String)], kind: CliKind) -> ShellLaunch {
    let Some(dir) = gateway_dir.filter(|dir| !dir.is_empty()) else {
        return ShellLaunch { file: "/bin/sh".to_owned(), args: vec!["-c".to_owned(), host_terminal_command(kind)], env: Vec::new() };
    };
    let shell = env_get(env, "SHELL").filter(|shell| Path::new(shell).is_absolute()).unwrap_or("/bin/sh");
    let name = Path::new(shell).file_name().and_then(|name| name.to_str()).unwrap_or("");
    if name == "zsh" {
        let user_zdotdir = env_get(env, "ZDOTDIR").or_else(|| env_get(env, "HOME")).unwrap_or("");
        return ShellLaunch {
            file: shell.to_owned(),
            args: vec!["-l".to_owned(), "-i".to_owned()],
            env: vec![
                ("ZDOTDIR".to_owned(), Path::new(dir).join(ZSH_DIR).to_string_lossy().into_owned()),
                ("JANGSEUNG_USER_ZDOTDIR".to_owned(), user_zdotdir.to_owned()),
            ],
        };
    }
    if name == "bash" {
        return ShellLaunch {
            file: shell.to_owned(),
            args: vec!["--rcfile".to_owned(), Path::new(dir).join(BASH_RC_FILE).to_string_lossy().into_owned(), "-i".to_owned()],
            env: Vec::new(),
        };
    }
    ShellLaunch { file: "/bin/sh".to_owned(), args: vec!["-c".to_owned(), host_fallback_command(dir, kind)], env: Vec::new() }
}

/// 이 관문 폴더·환경으로 띄우는 셸이 시작 파일에서 띄운 CLI에 자기 작업 그룹을 주는가(#1873, Node `HostAgentTerminal.shellJobControl`).
/// zsh(`.zlogin`)만 참이다(2026-12-17 잼). bash(`--rcfile`)는 시작 파일을 도는 동안 작업 제어가 없어 CLI가 셸 그룹에서 돌고,
/// fish 등은 `/bin/sh -c`로 감싸개를 띄운다. 띄우기와 같은 결정(`host_shell_launch`)을 쓴다
pub fn host_shell_job_control(gateway_dir: Option<&str>, env: &[(String, String)]) -> bool {
    let launch = host_shell_launch(gateway_dir, env, CliKind::Claude);
    Path::new(&launch.file).file_name().and_then(|name| name.to_str()) == Some("zsh")
}

/// 자바스크립트 객체 펼치기(`{...a, ...b}`)처럼 합친다: 이미 있는 이름은 자리를 지키고 값만 바꾼다
fn merge_env(into: &mut Vec<(String, String)>, more: &[(String, String)]) {
    for (key, value) in more {
        match into.iter_mut().find(|(existing, _)| existing == key) {
            Some(slot) => slot.1.clone_from(value),
            None => into.push((key.clone(), value.clone())),
        }
    }
}

/// `GatewayError`를 옛 `SandboxError.message`(제목, 상세가 있으면 줄바꿈 뒤에 앞뒤를 자른 상세)와 같은 글로 만든다
pub fn gateway_error_message(error: &GatewayError) -> String {
    match error.detail.as_deref() {
        Some(detail) if !detail.is_empty() => format!("{}\n{}", error.title, js::trim(detail)),
        _ => error.title.clone(),
    }
}

/// `openHostTerminal`이 PTY에 넘길 값을 정한다. 환경은 옛 코드와 같은 순서로 합친다:
/// 허용한 이름만(`host_terminal_env`) → 계정 폴더 → 셸이 더하는 값 → 첫 요청·이어 붙일 대화·모델. 뒤의 것이 같은 이름을 덮는다.
/// 서버 프로세스의 환경을 통째로 내려보내지 않는다. 오류는 옛 코드와 같은 글이다(환경 이름이 틀린 경우는 "터미널을 열지 못했습니다" 아래에 들어간다)
pub fn pty_launch(
    gateway_dir: Option<&str>,
    kind: CliKind,
    env: &[(String, String)],
    initial_prompt: Option<&str>,
    resume_conversation: Option<&str>,
    model: Option<&str>,
    account_env: &[(String, String)],
) -> Result<PtyLaunch, String> {
    let as_text = |error: GatewayError| gateway_error_message(&error);
    for (name, _) in account_env {
        if name != ACCOUNT_DIR_ENV_CLAUDE && name != ACCOUNT_DIR_ENV_CODEX {
            return Err(format!("계정 환경에 쓸 수 없는 이름이 있습니다\n{name} — {ACCOUNT_DIR_ENV_CLAUDE}·{ACCOUNT_DIR_ENV_CODEX}만 받습니다"));
        }
    }
    let launch = host_shell_launch(gateway_dir, env, kind);
    let mut first: Vec<(String, String)> = Vec::new();
    if let Some(prompt) = initial_prompt {
        first.push((FIRST_PROMPT_ENV.to_owned(), first_prompt_arg(prompt).map_err(as_text)?));
    } else if let Some(id) = resume_conversation {
        first.push((RESUME_CONVERSATION_ENV.to_owned(), resume_conversation_arg(id).map_err(as_text)?));
    }
    if let Some(model) = model {
        merge_env(&mut first, &[(CLI_MODEL_ENV.to_owned(), cli_model_arg(model).map_err(as_text)?)]);
    }
    // 허용 목록 환경을 만들다 틀린 이름을 만나면 옛 코드는 PTY를 띄우는 `try` 안이라 이 제목 아래로 들어간다
    let allowed = host_terminal_env(gateway_dir, env)
        .map_err(|error| format!("이 컴퓨터에서 터미널을 열지 못했습니다\n{}", js::trim(&gateway_error_message(&error))))?;
    let mut merged = allowed;
    merge_env(&mut merged, account_env);
    merge_env(&mut merged, &launch.env);
    merge_env(&mut merged, &first);
    Ok(PtyLaunch { file: launch.file, args: launch.args, env: merged })
}

/// 기본 계정이 아닐 때 PTY 환경에 둘 계정 폴더 변수(옛 `hostAccountEnv`). claude만 이 이름을 쓴다
pub fn host_account_env(kind: CliKind, config_dir: Option<&str>) -> Vec<(String, String)> {
    match (kind, config_dir) {
        (CliKind::Claude, Some(dir)) if !dir.is_empty() => vec![(ACCOUNT_DIR_ENV_CLAUDE.to_owned(), dir.to_owned())],
        _ => Vec::new(),
    }
}
