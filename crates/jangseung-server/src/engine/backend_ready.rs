//! 세션을 만들기 전의 CLI 로그인 확인(`assertBackendReady` → `preflightClaudeCode`, ADR-261, #1536). 이 컴퓨터의 `claude auth status`를 한 번 부른다.
//! `create_run`의 만들기(좁은 대상)가 `check_backend_ready` 단계에서 부른다(ADR-263).
//!
//! Node가 하는 일(`packages/agent/src/claude-code-shared.ts`의 `preflightClaudeCode`·`runToCompletion`, `claude-cli-process.ts`의 `resolveCliCommand`·`childEnv`)
//! 1. 실행 파일 찾기: 경로가 든 명령은 절대 경로만, 이름만이면 `PATH`의 절대 항목에서 실행할 수 있는 파일. **프로젝트 폴더 안의 후보는 버린다**(`resolve_cli_command`, Node가 napi로 부르는 같은 Rust 함수). 못 찾으면 `spawn <명령> ENOENT: <까닭>`.
//! 2. 환경: `PATH`에서 빈·상대·프로젝트 안 항목을 뺀다(`child_path`). 나머지 환경은 그대로.
//! 3. `<명령> auth status`를 **매번 새로 만드는 빈 고유 폴더**(`<임시 폴더>/jangseung-auth-…`, 0700)에서 띄운다(표준 입력 없음). 끝나면 실패해도 그 폴더를 지운다(#1845).
//!    `claude auth status`는 띄운 폴더의 `.claude/settings.json`(`apiKeyHelper`·`env`)을 읽어 로그인 방식·로그인 여부가 바뀐다(2026-12-11 실측): 원본 프로젝트에서 띄우면 저장소가 로그인 판단을 바꾼다.
//!    폴더를 만들지 못하면 Node는 그 오류 글을 까닭으로 쓰는데 이 엔진은 같은 글을 만들지 않으므로 `Unknown`이다. 표준 출력은 앞 64,000 글자, 표준 오류는 끝 2,000 글자만 모은다. **종료 코드는 보지 않는다**(로그인하지 않았으면 종료 코드 1이 JSON과 함께 온다).
//! 4. 60초 안에 닫히지 않으면 `SIGTERM`을 보내고 2초 뒤에도 살아 있으면 `SIGKILL`(기다리지 않고 바로 실패: `60초 안에 응답하지 않았습니다`).
//! 5. 표준 출력을 JSON으로 읽어 `loggedIn`이 참/거짓인 객체여야 한다. 거짓이면 로그인 안내, 못 읽으면 `인증 상태를 읽지 못했습니다`(표준 오류 끝 두 줄을 덧붙인다).
//! 6. `assertBackendReady`가 실패를 409 `로컬 Claude Code를 쓸 수 없습니다: <까닭>`으로 바꾼다.
//!
//! 막는 검사다(막는 쪽): 실행 파일은 프로젝트 폴더(에이전트가 파일을 쓰는 곳) 안에서 고르지 않는다. 이 모듈이 고르는 실행 파일은 `resolve_cli_command`가 돌려준 글자 하나이고, 그 글자를 그대로 띄운다(확인한 경로와 띄우는 경로가 같다).
//! 모르는 것은 열지 않고 `Unknown`이다: 띄우기 실패의 갈래(`ENOENT`·`EACCES` 말고), 표준 출력이 상한을 넘음, 표준 오류에 읽는 방식이 갈릴 수 있는 글자, JS는 읽는데 이 읽기는 못 읽는 JSON.
//! 인자는 배열로 넘기고 셸을 거치지 않는다. 실행 파일·`PATH`·환경·제한 시간은 인자로 받는다(시험이 임시 폴더의 가짜 스크립트로 바꾼다).
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use jangseung_guard::js;
use jangseung_guard::js_json::{self, JsValue, LoneParseError};
use jangseung_io::cli_command::{child_path, resolve_cli_command};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::create_reads::ReadFailure;

/// `preflightClaudeCode`의 기본 제한 시간
pub const DEFAULT_PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(60);
/// `SIGTERM` 뒤 `SIGKILL`까지
const KILL_AFTER: Duration = Duration::from_secs(2);
/// 표준 출력은 앞 64,000 글자(UTF-16 단위)만 남긴다. 바이트가 이보다 많으면 글자 수를 이 읽기로 확신할 수 없어 모른다
const STDOUT_LIMIT: usize = 64_000;
/// 표준 오류는 끝 2,000 글자만 남긴다. 글자 하나는 UTF-8로 최대 4바이트이니 끝 8,192바이트면 끝 2,000 단위를 덮는다
const STDERR_TAIL_BYTES: usize = 8 * 1024;
const STDERR_TAIL_UNITS: usize = 2_000;

/// `claude auth status`를 부르는 요청
#[derive(Clone)]
pub struct PreflightRequest {
    /// 실행 파일(Node: `claude`). 경로가 들었으면 절대 경로만 받는다
    pub command: String,
    /// 명령 앞에 붙는 인자(Node: `commandArgs`, 보통 비어 있다). 뒤에 `auth status`가 붙는다
    pub command_args: Vec<String>,
    /// 프로젝트 루트(`project.root`): 실행 파일과 자식의 `PATH` 항목을 고르지 않는 폴더(막는 쪽). **띄우는 폴더가 아니다**(#1845)
    pub project_root: String,
    /// 띄울 빈 폴더를 만들 곳(Node: `os.tmpdir()`). 서버는 `std::env::temp_dir()`을 넘긴다. 시험은 자기 임시 폴더를 넘겨 남은 것이 없는지 본다
    pub temp_root: PathBuf,
    /// 자식에게 줄 환경(Node: `process.env`). `PATH`는 `child_path`로 거른다
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
}

/// 환경의 값은 찍지 않는다(이름만): 자식에게 줄 환경에는 저장소 호스트 토큰 같은 비밀이 들어 있다
impl std::fmt::Debug for PreflightRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.env.iter().map(|(key, _)| key.as_str()).collect();
        f.debug_struct("PreflightRequest")
            .field("command", &self.command)
            .field("command_args", &self.command_args)
            .field("project_root", &self.project_root)
            .field("temp_root", &self.temp_root)
            .field("env_names", &names)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// 확인의 결과(`{ ok: true } | { ok: false; reason }`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preflight {
    Ready,
    NotReady(String),
}

/// `assertBackendReady(backend, cwd)`: 백엔드가 `claude-code`면 로그인을 확인하고 실패하면 409.
/// `api`·`demo`는 확인하지 않는다(Node도 아무것도 하지 않는다). 다른 CLI 백엔드(codex·commandcode·opencode·gemini)는 옮기지 않았다: `Unknown`
pub async fn assert_backend_ready(backend: &str, request: &PreflightRequest) -> Result<(), ReadFailure> {
    match backend {
        "api" | "demo" => Ok(()),
        "claude-code" => match preflight_claude_code(request).await? {
            Preflight::Ready => Ok(()),
            Preflight::NotReady(reason) => Err(ReadFailure::Failed { status: 409, message: format!("로컬 Claude Code를 쓸 수 없습니다: {reason}") }),
        },
        other => Err(ReadFailure::Unknown(format!("{other} 백엔드의 로그인 확인은 이 엔진이 옮기지 않았습니다"))),
    }
}

/// `preflightClaudeCode`. 던지는 오류는 모두 `NotReady`의 까닭이 된다(Node의 `catch`와 같다). 같게 읽는다고 확신할 수 없는 것만 `Err(Unknown)`
pub async fn preflight_claude_code(request: &PreflightRequest) -> Result<Preflight, ReadFailure> {
    const PREFIX: &str = "로컬 Claude Code를 실행하지 못했습니다";
    let output = match run_to_completion(request).await? {
        Ok(output) => output,
        Err(message) => return Ok(Preflight::NotReady(format!("{PREFIX}: {message}"))),
    };
    let info = match read_json(&output.stdout) {
        JsonRead::Value(value) => Some(value),
        JsonRead::Broken => None,
        JsonRead::Unknown => return Err(ReadFailure::Unknown("인증 상태 출력을 Node와 같게 읽는다고 확신할 수 없습니다".to_owned())),
    };
    let Some(info) = info else {
        // `JSON.parse`가 던진다: 표준 오류의 끝 두 줄을 덧붙인다
        let stderr = tail_units(&output.stderr)?;
        let trimmed = js::trim(&stderr);
        let detail = if trimmed.is_empty() {
            String::new()
        } else {
            let lines: Vec<&str> = trimmed.split('\n').collect();
            format!(": {}", lines[lines.len().saturating_sub(2)..].join(" / "))
        };
        return Ok(Preflight::NotReady(format!("{PREFIX}: 인증 상태를 읽지 못했습니다{detail}")));
    };
    // `typeof info !== 'object' || info === null || typeof info.loggedIn !== 'boolean'`(배열도 객체이지만 `loggedIn`이 없다)
    let logged_in = match info.prop("loggedIn") {
        Some(JsValue::Bool(on)) if matches!(info, JsValue::Obj(_)) => *on,
        _ => return Ok(Preflight::NotReady(format!("{PREFIX}: 인증 상태를 읽지 못했습니다"))),
    };
    if !logged_in {
        return Ok(Preflight::NotReady("Claude Code에 로그인돼 있지 않습니다. 터미널에서 `claude`를 실행해 /login으로 로그인하세요.".to_owned()));
    }
    Ok(Preflight::Ready)
}

enum JsonRead {
    Value(JsValue),
    /// JS도 읽지 못한다(`JSON.parse`가 던진다)
    Broken,
    /// 깊이 상한을 넘었거나, 이 읽기는 못 읽는데 JS는 읽는다
    Unknown,
}

fn read_json(text: &str) -> JsonRead {
    match js_json::parse(text) {
        Ok(value) => JsonRead::Value(value),
        Err(_) => match js_json::parse_lone_encoded(text) {
            Err(LoneParseError::Invalid) => JsonRead::Broken,
            Err(LoneParseError::TooDeep) | Ok(_) => JsonRead::Unknown,
        },
    }
}

struct Output {
    stdout: String,
    stderr: Vec<u8>,
}

/// 로그인 확인을 띄우는 빈 고유 폴더. 손잡이가 버려지면(성공·실패·제한 시간·요청이 끊겨 Future가 버려짐) 폴더를 지운다.
/// `remove_dir_all`은 링크를 따라가지 않는다: 안에 링크가 생겨도 링크만 지우고, 폴더 자리가 링크로 바뀌어도 그 링크만 지운다
struct ScratchDir(PathBuf);

impl Drop for ScratchDir {
    fn drop(&mut self) {
        // 지우지 못해도 확인 결과는 바꾸지 않는다(판단이 아니라 뒷정리다)
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `mkdtemp(path.join(tmpdir(), 'jangseung-auth-'))`처럼 0700의 새 폴더를 만든다. 이미 있는 이름이면 다른 이름으로 다시 한다(남의 폴더를 쓰지 않는다)
fn make_scratch(root: &Path) -> std::io::Result<ScratchDir> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut last = None;
    for _ in 0..16 {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let path = root.join(format!("jangseung-auth-{}-{nanos:x}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        match std::fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(ScratchDir(path)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("임시 폴더 이름을 고르지 못했습니다")))
}

/// 안쪽 `Err(글)`은 Node의 `reject(new Error(글))`(까닭이 글이 된다). 바깥 `Err`은 같게 읽는다고 확신할 수 없는 것
async fn run_to_completion(request: &PreflightRequest) -> Result<Result<Output, String>, ReadFailure> {
    // Node처럼 실행 파일을 고르기 전에 만든다. 이 손잡이는 이 함수가 끝나거나 버려질 때 함께 버려져 폴더를 지운다
    let scratch = make_scratch(&request.temp_root).map_err(|error| ReadFailure::Unknown(format!("로그인 확인을 띄울 빈 폴더를 만들지 못했습니다({:?})", error.kind())))?;
    let path_value = request.env.iter().find(|(key, _)| key == "PATH").map(|(_, value)| value.as_str());
    let resolved = match resolve_cli_command(&request.command, path_value, Some(&request.project_root)) {
        Ok(path) => path,
        Err(why) => return Ok(Err(format!("spawn {} ENOENT: {why}", request.command))),
    };
    // `childEnv`: `PATH`가 없으면 그대로, 있으면 걸러 낸 값으로 바꾼다
    let env: Vec<(String, String)> = request
        .env
        .iter()
        .map(|(key, value)| if key == "PATH" { (key.clone(), child_path(value, Some(&request.project_root))) } else { (key.clone(), value.clone()) })
        .collect();
    let mut args: Vec<String> = request.command_args.clone();
    args.extend(["auth".to_owned(), "status".to_owned()]);
    let mut command = Command::new(&resolved);
    command.args(&args).current_dir(&scratch.0).env_clear().envs(env).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // 이 확인을 기다리던 쪽이 그만두면(요청이 끊겨 핸들러가 버려진다) 제한 시간도 함께 사라진다: 자식 손잡이가 버려질 때 자식을 끝낸다.
    // 제한 시간 길에서는 `terminate`가 손잡이를 가져가 SIGTERM → 2초 뒤 SIGKILL 순서를 지킨다
    command.kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return match error.kind() {
                std::io::ErrorKind::NotFound => Ok(Err(format!("spawn {resolved} ENOENT"))),
                std::io::ErrorKind::PermissionDenied => Ok(Err(format!("spawn {resolved} EACCES"))),
                other => Err(ReadFailure::Unknown(format!("CLI를 띄우지 못한 까닭을 Node와 같은 글로 옮기지 않았습니다({other:?})"))),
            };
        }
    };
    let pid = child.id();
    let stdout = child.stdout.take().expect("stdout은 piped다");
    let stderr = child.stderr.take().expect("stderr은 piped다");
    // 둘을 동시에 읽는다(한쪽만 읽으면 파이프가 차서 자식이 멈춘다). 상한을 넘는 부분은 버리되 끝까지 읽는다.
    // 읽기를 따로 띄우지 않고 이 호출 안에서 함께 돌린다: 이 호출이 버려지면 읽기도 파이프도 함께 닫힌다
    let finished = {
        let done = async {
            let (out, err, _) = tokio::join!(read_head(stdout, STDOUT_LIMIT + 1), read_tail(stderr, STDERR_TAIL_BYTES), child.wait());
            (out, err)
        };
        tokio::pin!(done);
        tokio::select! {
            result = &mut done => Some(result),
            _ = tokio::time::sleep(request.timeout) => None,
        }
    };
    let Some((stdout, stderr)) = finished else {
        // 제한 시간: 기다리지 않고 실패로 알리고, 자식에게는 SIGTERM, 2초 뒤에도 살아 있으면 SIGKILL
        terminate(child, pid);
        let seconds = request.timeout.as_millis() as f64 / 1000.0;
        return Ok(Err(format!("{}초 안에 응답하지 않았습니다", js::number_to_string(seconds))));
    };
    if stdout.len() > STDOUT_LIMIT {
        return Err(ReadFailure::Unknown("인증 상태 출력이 상한(64,000)을 넘어 Node와 같은 글자 수로 자른다고 확신할 수 없습니다".to_owned()));
    }
    Ok(Ok(Output { stdout: String::from_utf8_lossy(&stdout).into_owned(), stderr }))
}

/// 제한 시간을 넘긴 자식을 끝낸다: 지금 `SIGTERM`, 2초 뒤에도 살아 있으면 `SIGKILL`(Node의 `child.kill('SIGTERM')`과 2초 타이머)
fn terminate(mut child: tokio::process::Child, pid: Option<u32>) {
    // 이미 끝나 거둔 자식에게는 보내지 않는다(번호가 다른 프로세스로 다시 쓰일 수 있다)
    if let (Ok(None), Some(pid)) = (child.try_wait(), pid) {
        // SAFETY: 아직 거두지 않은 우리 자식의 pid에 신호 하나를 보낸다
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
    tokio::spawn(async move {
        if tokio::time::timeout(KILL_AFTER, child.wait()).await.is_err() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
    });
}

async fn read_head(mut stream: impl AsyncRead + Unpin, keep: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return kept,
            Ok(n) => {
                if kept.len() < keep {
                    let take = n.min(keep - kept.len());
                    kept.extend_from_slice(&buffer[..take]);
                }
            }
        }
    }
}

async fn read_tail(mut stream: impl AsyncRead + Unpin, keep: usize) -> Vec<u8> {
    let mut kept: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return kept,
            Ok(n) => {
                kept.extend_from_slice(&buffer[..n]);
                if kept.len() > keep * 2 {
                    kept.drain(..kept.len() - keep);
                }
            }
        }
    }
}

/// `stderr.slice(-2000)`(UTF-16 단위의 끝 2,000). 글자를 반으로 가르거나 읽는 방식이 갈릴 수 있는 글자(U+FFFD, 예약 글자)가 있으면 모른다
fn tail_units(bytes: &[u8]) -> Result<String, ReadFailure> {
    let window = if bytes.len() > STDERR_TAIL_BYTES { &bytes[bytes.len() - STDERR_TAIL_BYTES..] } else { bytes };
    let decoded = String::from_utf8_lossy(window);
    let cut_from_start = bytes.len() > STDERR_TAIL_BYTES;
    let units: Vec<u16> = decoded.encode_utf16().collect();
    let tail = if units.len() > STDERR_TAIL_UNITS {
        let start = units.len() - STDERR_TAIL_UNITS;
        // 서로게이트 쌍의 가운데를 자르면 짝 없는 글자가 된다
        if (0xDC00..0xE000).contains(&units[start]) {
            return Err(ReadFailure::Unknown("표준 오류의 끝 2,000 단위가 글자 가운데에서 잘립니다".to_owned()));
        }
        String::from_utf16(&units[start..]).map_err(|_| ReadFailure::Unknown("표준 오류를 글자로 읽지 못했습니다".to_owned()))?
    } else if cut_from_start {
        // 창이 모자라 앞이 잘렸는데 2,000 단위에 못 미친다: 끝 2,000을 확신할 수 없다
        return Err(ReadFailure::Unknown("표준 오류의 끝 2,000 단위를 확신할 수 없습니다".to_owned()));
    } else {
        decoded.into_owned()
    };
    if tail.chars().any(|c| c == '\u{FFFD}' || ('\u{E000}'..='\u{E01F}').contains(&c)) {
        return Err(ReadFailure::Unknown("표준 오류에 읽는 방식이 갈릴 수 있는 글자가 있습니다".to_owned()));
    }
    Ok(tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 표준_오류의_끝_두_줄을_읽는_글자_규칙() {
        assert_eq!(tail_units("a\nb".as_bytes()).unwrap(), "a\nb");
        // 읽는 방식이 갈릴 수 있는 글자는 모른다
        assert!(tail_units(&[0xff, b'a']).is_err());
        // 상한보다 긴 끝은 끝 2,000 단위만 남긴다
        let long = "가".repeat(2500);
        assert_eq!(tail_units(long.as_bytes()).unwrap().chars().count(), 2000);
    }
}
