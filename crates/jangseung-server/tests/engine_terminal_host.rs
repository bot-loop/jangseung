//! 이 컴퓨터 방식 터미널 백엔드 준비 시험(ADR-274, #1593).
//!
//! - 벡터 차등: 진짜 TS가 만든 값과 Rust의 값을 견준다.
//!   - 관문 파일 맵: `packages/sandbox/src/host-terminal-text-vectors.json`의 `expectedHostGatewayFiles`(이름·순서·권한·내용 바이트. 훅 스크립트 본문 포함)와
//!     `host-terminal-gateway-tree.json`(관문 폴더를 쓴 뒤의 파일 나무)
//!   - PTY 띄우기 값(실행 파일·인자·환경 순서)과 사용자 상태 줄 읽기: `vectors/terminal-host-vectors.json`(생성기 `vectors/gen-terminal-host-vectors.ts`)
//! - 따로 쓴 시험: CLI 찾기(인자 배열), 상태 줄의 안전(FIFO·상한), 백엔드(403·준비·기억 맵·열기·`reachable`·지우기).
//!
//! 진짜 claude·docker·모델·GitHub를 쓰지 않는다. 가짜 claude는 임시 폴더의 스크립트다. 임시 폴더만 쓰고 3000번 포트를 쓰지 않는다
//! (`reachable` 시험의 가짜 관문은 임의 포트의 루프백 서버다).

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_server::engine::terminal_core::{clamp_size, Foreground, OpenOptions, TerminalBackend, TerminalSize, TerminalTarget};
use jangseung_server::engine::terminal_host::{find_host_cli, first_absolute_line, host_foreground, user_status_line_command, HostBackendConfig, HostTerminalBackend};
use jangseung_session::terminal::gateway::CliKind;
use jangseung_session::terminal::host_files::{expected_host_gateway_files, host_shell_job_control, pty_launch, GatewayAddress, HostCliFiles, PtyLaunch, AGENT_HOOK_SCRIPT};
use common::write_executable;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TEXT_VECTORS: &str = include_str!("../../../packages/sandbox/src/host-terminal-text-vectors.json");
const TREE: &str = include_str!("../../../packages/sandbox/src/host-terminal-gateway-tree.json");
const HOST_VECTORS: &str = include_str!("vectors/terminal-host-vectors.json");

fn pairs(value: &Value) -> Vec<(String, String)> {
    value.as_array().unwrap().iter().map(|pair| (pair[0].as_str().unwrap().to_owned(), pair[1].as_str().unwrap().to_owned())).collect()
}

fn opt_str(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

// ───────────────────────── 파일 맵 ─────────────────────────

fn address_of(value: &Value) -> GatewayAddress {
    GatewayAddress {
        hook_url: value["hookUrl"].as_str().unwrap().to_owned(),
        hook_token: value["hookToken"].as_str().unwrap().to_owned(),
        telemetry_token: value["telemetryToken"].as_str().unwrap().to_owned(),
        mcp_url: value["mcpUrl"].as_str().unwrap().to_owned(),
        mcp_token: value["mcpToken"].as_str().unwrap().to_owned(),
    }
}

fn cli_of(value: &Value) -> HostCliFiles {
    HostCliFiles {
        kind: CliKind::parse(value["kind"].as_str().unwrap()).unwrap(),
        cli_path: value["cliPath"].as_str().unwrap().to_owned(),
        node_path: value["nodePath"].as_str().unwrap().to_owned(),
        config_dir: opt_str(value, "configDir"),
        status_line: opt_str(value, "statusLine"),
    }
}

#[test]
fn 관문_파일_맵은_진짜_ts와_이름_순서_권한_바이트가_같다() {
    let vectors: Vec<Value> = serde_json::from_str(TEXT_VECTORS).unwrap();
    let cases: Vec<&Value> = vectors.iter().filter(|vector| vector["fn"] == "expectedHostGatewayFiles").collect();
    assert_eq!(cases.len(), 3, "claude 둘, codex 하나");
    let mut compared = 0;
    for case in cases {
        let args = case["args"].as_array().unwrap();
        let (address, dir, cli) = (address_of(&args[0]), args[1].as_str().unwrap(), cli_of(&args[2]));
        let actual = expected_host_gateway_files(&address, dir, &cli);
        if cli.kind != CliKind::Claude {
            // 실험 갈래는 맵을 만들지 않고 거절한다(감시가 엉뚱한 파일을 기준으로 삼지 않게)
            assert!(actual.is_err(), "claude가 아닌 갈래는 거절한다");
            continue;
        }
        let actual = actual.unwrap();
        let expected = case["expected"].as_object().unwrap();
        let want: Vec<(&String, &Value)> = expected.iter().collect();
        // serde_json 객체는 키를 정렬하므로 순서는 원본 글에서 따로 읽는다: 이름의 집합과 순서가 같은지는 아래 이름 열이 본다
        assert_eq!(actual.len(), want.len(), "파일 수 {:?}", actual.iter().map(|f| &f.name).collect::<Vec<_>>());
        for file in &actual {
            let spec = &expected[&file.name];
            assert_eq!(file.mode as u64, spec["mode"].as_u64().unwrap(), "권한 {}", file.name);
            assert_eq!(file.content, spec["content"].as_str().unwrap(), "내용 {}", file.name);
        }
        compared += 1;
    }
    assert_eq!(compared, 2);
}

#[test]
fn 관문_파일_이름의_순서는_옛_ts_객체의_순서와_같다() {
    // 감시의 위반 목록과 쓰기 순서가 이 순서를 따른다. 벡터 원문에서 첫 claude 사례의 `expected` 키 순서를 읽는다
    let at = TEXT_VECTORS.find("\"fn\": \"expectedHostGatewayFiles\"").expect("벡터");
    let block = &TEXT_VECTORS[at..];
    let mut last = 0;
    for name in ["settings.json", "mcp.json", "b-studio-hook.mjs", "b-studio-gateway.json", "bin/claude", "shell/zsh/.zshenv", "shell/zsh/.zprofile", "shell/zsh/.zshrc", "shell/zsh/.zlogin", "shell/bashrc"] {
        let pos = block[last..].find(&format!("\"{name}\":{{\"content\"")).unwrap_or_else(|| panic!("{name}")) + last;
        last = pos;
    }
    let address = GatewayAddress { hook_url: "http://127.0.0.1:41234".into(), hook_token: "hook-token".into(), telemetry_token: "telemetry-token".into(), mcp_url: "http://127.0.0.1:41235/mcp".into(), mcp_token: "mcp-token".into() };
    let cli = HostCliFiles { kind: CliKind::Claude, cli_path: "/usr/local/bin/claude".into(), node_path: "/usr/local/bin/node".into(), config_dir: None, status_line: Some("my-line".into()) };
    let names: Vec<String> = expected_host_gateway_files(&address, "/gateway", &cli).unwrap().into_iter().map(|file| file.name).collect();
    assert_eq!(
        names,
        ["settings.json", "mcp.json", "b-studio-hook.mjs", "b-studio-gateway.json", "bin/claude", "statusline.json", "shell/zsh/.zshenv", "shell/zsh/.zprofile", "shell/zsh/.zshrc", "shell/zsh/.zlogin", "shell/bashrc"]
    );
}

#[test]
fn 훅_스크립트는_한_곳의_바이트이고_진짜_ts_상수와_같다() {
    let vectors: Vec<Value> = serde_json::from_str(TEXT_VECTORS).unwrap();
    let case = vectors.iter().find(|vector| vector["fn"] == "expectedHostGatewayFiles").unwrap();
    assert_eq!(case["expected"]["b-studio-hook.mjs"]["content"].as_str().unwrap(), AGENT_HOOK_SCRIPT);
    // 맵에 들어가는 것도 같은 값이다
    let address = address_of(&case["args"][0]);
    let cli = cli_of(&case["args"][2]);
    let files = expected_host_gateway_files(&address, "/gateway", &cli).unwrap();
    assert_eq!(files.iter().find(|file| file.name == "b-studio-hook.mjs").unwrap().content, AGENT_HOOK_SCRIPT);
}

#[test]
fn 상태_줄이_빈_글이면_파일을_두지_않는다() {
    let address = GatewayAddress { hook_url: "u".into(), hook_token: "t".into(), telemetry_token: "o".into(), mcp_url: "m".into(), mcp_token: "k".into() };
    let mut cli = HostCliFiles { kind: CliKind::Claude, cli_path: "/c".into(), node_path: "/n".into(), config_dir: None, status_line: Some(String::new()) };
    assert!(expected_host_gateway_files(&address, "/g", &cli).unwrap().iter().all(|file| file.name != "statusline.json"));
    cli.status_line = Some("x".into());
    assert!(expected_host_gateway_files(&address, "/g", &cli).unwrap().iter().any(|file| file.name == "statusline.json"));
}

// ───────────────────────── PTY 띄우기 ─────────────────────────

#[test]
fn pty_띄우기_값은_진짜_ts와_순서까지_같다() {
    let vectors: Value = serde_json::from_str(HOST_VECTORS).unwrap();
    let cases = vectors["launch"].as_array().unwrap();
    assert_eq!(cases.len(), 33);
    let mut bad = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let env = pairs(&case["env"]);
        let account = case.get("accountEnv").map(pairs).unwrap_or_default();
        let gateway_dir = opt_str(case, "gatewayDir");
        let actual = pty_launch(gateway_dir.as_deref(), CliKind::Claude, &env, opt_str(case, "initialPrompt").as_deref(), opt_str(case, "resumeConversation").as_deref(), opt_str(case, "model").as_deref(), &account);
        let expected = &case["expected"];
        match (actual, expected.get("error")) {
            (Err(message), Some(want)) => {
                if Some(message.as_str()) != want.as_str() {
                    bad.push(format!("{name}: 오류 글 {message:?} != {want:?}"));
                }
            }
            (Ok(launch), None) => {
                if launch.file != expected["file"].as_str().unwrap() {
                    bad.push(format!("{name}: file {}", launch.file));
                }
                let args: Vec<&str> = expected["args"].as_array().unwrap().iter().map(|arg| arg.as_str().unwrap()).collect();
                if launch.args.iter().map(String::as_str).collect::<Vec<_>>() != args {
                    bad.push(format!("{name}: args {:?}", launch.args));
                }
                if launch.env != pairs(&expected["env"]) {
                    bad.push(format!("{name}: env {:?}\n  기대 {:?}", launch.env, pairs(&expected["env"])));
                }
                // 창 크기는 코어의 자르기와 같다
                let size = clamp_size(
                    case.get("size").map(|size| size["cols"].as_f64().unwrap()).or(Some(100.0)),
                    case.get("size").map(|size| size["rows"].as_f64().unwrap()).or(Some(30.0)),
                );
                if (u64::from(size.cols), u64::from(size.rows)) != (expected["cols"].as_u64().unwrap(), expected["rows"].as_u64().unwrap()) {
                    bad.push(format!("{name}: 크기 {size:?}"));
                }
            }
            (actual, want) => bad.push(format!("{name}: 결과 모양이 다르다 {actual:?} / {want:?}")),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn 서버_환경의_비밀은_pty로_내려가지_않는다() {
    let env: Vec<(String, String)> = [("HOME", "/h"), ("PATH", "/usr/bin"), ("SECRET_TOKEN", "s"), ("NODE_OPTIONS", "--require /x"), ("CLAUDECODE", "1"), ("JANGSEUNG_X", "1"), ("SHELL", "/bin/bash")]
        .iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect();
    let launch = pty_launch(Some("/gw"), CliKind::Claude, &env, None, None, None, &[]).unwrap();
    let names: Vec<&str> = launch.env.iter().map(|(key, _)| key.as_str()).collect();
    for hidden in ["SECRET_TOKEN", "NODE_OPTIONS", "CLAUDECODE", "JANGSEUNG_X"] {
        assert!(!names.contains(&hidden), "{hidden}가 내려갔다: {names:?}");
    }
    assert!(names.contains(&"HOME"));
}

#[test]
fn 터미널의_cli는_세션_도중_스스로_업데이트하지_않는다() {
    // #1898: 업데이트가 띄운 자식 claude를 감시가 훅 없는 CLI로 보아 요청을 실패로 닫았다. 감시는 그대로 두고 업데이트를 끈다
    let pairs_of = |items: &[(&str, &str)]| items.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect::<Vec<(String, String)>>();
    let value = |launch: &PtyLaunch| launch.env.iter().filter(|(key, _)| key == "DISABLE_AUTOUPDATER").map(|(_, value)| value.clone()).collect::<Vec<_>>();
    for gateway in [Some("/gw"), None] {
        let launch = pty_launch(gateway, CliKind::Claude, &pairs_of(&[("HOME", "/h"), ("SHELL", "/bin/zsh")]), None, None, None, &[]).unwrap();
        assert_eq!(value(&launch), vec!["1".to_owned()], "관문 폴더 {gateway:?}");
    }
    // 사용자가 넘길 이름으로 적고 다른 값을 줘도 우리 값이 이긴다(한 번만 들어간다)
    let env = pairs_of(&[("HOME", "/h"), ("JANGSEUNG_TERMINAL_ENV", "DISABLE_AUTOUPDATER"), ("DISABLE_AUTOUPDATER", "0")]);
    let launch = pty_launch(Some("/gw"), CliKind::Claude, &env, None, None, None, &[]).unwrap();
    assert_eq!(value(&launch), vec!["1".to_owned()]);
}

// ───────────────────────── 사용자 상태 줄 ─────────────────────────

#[test]
fn 상태_줄_읽기는_진짜_ts와_같다() {
    let vectors: Value = serde_json::from_str(HOST_VECTORS).unwrap();
    let cases = vectors["statusLine"].as_array().unwrap();
    assert_eq!(cases.len(), 18);
    let mut bad = Vec::new();
    for case in cases {
        let world = tempfile::tempdir().unwrap();
        let base = world.path();
        std::fs::create_dir_all(base.join("home")).unwrap();
        for (name, content) in case["files"].as_object().unwrap() {
            let file = base.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content.as_str().unwrap()).unwrap();
        }
        let account = case["account"].as_bool().unwrap().then(|| base.join("account").to_string_lossy().into_owned());
        let actual = user_status_line_command(account.as_deref(), Some(&base.join("home").to_string_lossy()));
        // 작업 폴더의 파일은 둘 다 읽지 않는다(ADR-276): 사례에는 작업 폴더 파일이 들어 있어도 Node 값과 같아야 한다
        let expected = case["expected"].as_str().map(str::to_owned);
        if actual != expected {
            bad.push(format!("{}: {actual:?} != {expected:?}", case["name"]));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn 상태_줄_읽기는_fifo에서_멈추지_않는다() {
    // 계정 폴더의 설정 자리에 FIFO가 있어도 열다가 붙잡히지 않는다(표준 라이브러리의 열기는 여기서 막힌다)
    let world = tempfile::tempdir().unwrap();
    let account = world.path().join("account");
    std::fs::create_dir_all(&account).unwrap();
    let fifo = std::ffi::CString::new(account.join("settings.json").to_string_lossy().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let account = account.to_string_lossy().into_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(user_status_line_command(Some(&account), None));
    });
    let result = rx.recv_timeout(Duration::from_secs(10)).expect("FIFO에서 멈췄다");
    assert_eq!(result, None, "FIFO는 읽지 않는다");
}

#[test]
fn 상태_줄_파일이_상한보다_크면_읽지_않는다() {
    let world = tempfile::tempdir().unwrap();
    let account = world.path().join("account");
    std::fs::create_dir_all(&account).unwrap();
    // 앞부분은 맞는 JSON이다. 상한(1MiB)을 넘는 파일은 통째로 믿지 않는다
    let big = format!(r#"{{"statusLine":{{"command":"big"}},"pad":"{}"}}"#, "x".repeat(2 * 1024 * 1024));
    std::fs::write(account.join("settings.json"), big).unwrap();
    assert_eq!(user_status_line_command(Some(&account.to_string_lossy()), None), None);
}

#[test]
fn 상태_줄_파일의_상한_경계는_1mib_그대로다() {
    // 끝에 공백을 덧붙여도 유효한 JSON이라, 상한 검사가 없으면 경계 바로 위의 파일도 읽힌다
    const CAP: usize = 1024 * 1024;
    let world = tempfile::tempdir().unwrap();
    let account = world.path().join("account");
    std::fs::create_dir_all(&account).unwrap();
    let body = r#"{"statusLine":{"command":"edge"}}"#;
    for (size, want) in [(CAP, Some("edge")), (CAP + 1, None)] {
        let text = format!("{body}{}", " ".repeat(size - body.len()));
        assert_eq!(text.len(), size);
        std::fs::write(account.join("settings.json"), text).unwrap();
        assert_eq!(user_status_line_command(Some(&account.to_string_lossy()), None).as_deref(), want, "{size}바이트");
    }
}

#[test]
fn 상태_줄은_링크를_따라가_읽는다_옛_코드와_같다() {
    let world = tempfile::tempdir().unwrap();
    let account = world.path().join("account");
    std::fs::create_dir_all(&account).unwrap();
    std::fs::write(world.path().join("real.json"), r#"{"statusLine":{"command":"via-link"}}"#).unwrap();
    std::os::unix::fs::symlink(world.path().join("real.json"), account.join("settings.json")).unwrap();
    assert_eq!(user_status_line_command(Some(&account.to_string_lossy()), None).as_deref(), Some("via-link"));
}

// ───────────────────────── CLI 찾기 ─────────────────────────

fn env_of(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
}

#[tokio::test]
async fn cli_찾기는_설정된_절대_경로를_그대로_쓴다() {
    // 있는지는 보지 않는다(옛 코드와 같다). 앞뒤 공백은 지운다
    let found = find_host_cli(&env_of(&[("JANGSEUNG_CLAUDE_BIN", "  /opt/x/claude  "), ("PATH", "/nonexistent")]), CliKind::Claude).await.unwrap();
    assert_eq!(found, "/opt/x/claude");
}

#[tokio::test]
async fn cli_찾기는_상대_경로_설정을_버리고_path에서_찾는다() {
    let world = tempfile::tempdir().unwrap();
    let bin = world.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_executable(&bin.join("claude"), "#!/bin/sh\nexit 0\n");
    let env = env_of(&[("JANGSEUNG_CLAUDE_BIN", "relative/claude"), ("PATH", &bin.to_string_lossy())]);
    assert_eq!(find_host_cli(&env, CliKind::Claude).await.unwrap(), bin.join("claude").to_string_lossy());
}

#[tokio::test]
async fn cli_찾기는_못_찾으면_던지고_빈_path는_찾지_못한_것이다() {
    let world = tempfile::tempdir().unwrap();
    let error = find_host_cli(&env_of(&[("PATH", &world.path().to_string_lossy())]), CliKind::Claude).await.unwrap_err();
    assert!(error.starts_with("이 컴퓨터에서 claude CLI를 찾지 못했습니다\n"), "{error}");
    assert!(error.contains("JANGSEUNG_CLAUDE_BIN"));
}

#[test]
fn command_v_출력은_첫_줄이_절대_경로일_때만_경로다() {
    assert_eq!(first_absolute_line("/usr/bin/claude\n").as_deref(), Some("/usr/bin/claude"));
    assert_eq!(first_absolute_line("\n  /usr/bin/claude\n/other/claude\n").as_deref(), Some("/usr/bin/claude"), "앞뒤 빈 줄을 지우고 첫 줄만 본다");
    // 셸 함수·별칭·내장은 이름만 찍는다. 상대 경로도 믿지 않는다
    assert_eq!(first_absolute_line("claude\n"), None);
    assert_eq!(first_absolute_line("alias claude='x'\n"), None);
    assert_eq!(first_absolute_line("rel/claude\n"), None);
    assert_eq!(first_absolute_line("./claude\n"), None);
    assert_eq!(first_absolute_line(""), None);
    // 첫 줄이 절대 경로가 아니면 둘째 줄이 절대 경로여도 쓰지 않는다
    assert_eq!(first_absolute_line("claude\n/usr/bin/claude\n"), None);
}

#[tokio::test]
async fn cli_찾기는_설정_값을_셸_글로_잇지_않는다() {
    // PATH 항목과 설정 값에 셸 문법이 있어도 실행되지 않는다(이름은 인자 배열로만 넘어간다)
    let world = tempfile::tempdir().unwrap();
    let marker = world.path().join("pwned");
    let hostile = format!("$(touch {m}); `touch {m}`; touch {m}", m = marker.display());
    let env = env_of(&[("PATH", &hostile), ("JANGSEUNG_CLAUDE_BIN", &format!("rel/$(touch {})", marker.display()))]);
    let _ = find_host_cli(&env, CliKind::Claude).await;
    assert!(!marker.exists(), "설정 값이 셸에서 실행됐다");
    // 절대 경로 설정에 셸 문법이 있어도 글자 그대로 돌려줄 뿐이다
    let literal = format!("/tmp/x; touch {}", marker.display());
    let found = find_host_cli(&env_of(&[("JANGSEUNG_CLAUDE_BIN", &literal)]), CliKind::Claude).await.unwrap();
    assert_eq!(found, literal);
    assert!(!marker.exists());
}

#[tokio::test]
async fn cli_찾기는_실험_갈래를_찾지_않는다() {
    for kind in [CliKind::Codex, CliKind::CommandCode, CliKind::OpenCode, CliKind::Gemini] {
        assert!(find_host_cli(&env_of(&[("PATH", "/usr/bin")]), kind).await.is_err());
    }
}

// ───────────────────────── 백엔드 ─────────────────────────

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    work: PathBuf,
    bin: PathBuf,
    claude: PathBuf,
}

fn world() -> World {
    let dir = tempfile::Builder::new().prefix("bsh").tempdir_in("/tmp").unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let (root, work, bin) = (base.join("gateways"), base.join("work"), base.join("bin"));
    for folder in [&work, &bin] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let claude = bin.join("claude");
    write_executable(
        &claude,
        "#!/bin/sh\necho FAKE_CLAUDE_START\necho \"ARGS:$*\"\necho \"CFG:${CLAUDE_CONFIG_DIR-unset}\"\necho \"SECRET:${SECRET_TOKEN-unset}\"\necho \"CWD:$(pwd -P)\"\necho FAKE_CLAUDE_END\n",
    );
    World { _dir: dir, root, work, bin, claude }
}

fn node_path() -> String {
    let out = std::process::Command::new("/bin/sh").args(["-c", "command -v node"]).output().unwrap();
    let path = String::from_utf8(out.stdout).unwrap().trim().to_owned();
    assert!(path.starts_with('/'), "시험에 node가 필요합니다(훅 스크립트 ping)");
    path
}

fn backend_with(world: &World, local: bool, extra_env: &[(&str, &str)], account: Option<String>) -> HostTerminalBackend {
    let mut env = env_of(&[("HOME", &world._dir.path().join("home").to_string_lossy()), ("PATH", &world.bin.to_string_lossy()), ("SECRET_TOKEN", "do-not-pass"), ("SHELL", "/bin/sh")]);
    env.extend(env_of(extra_env));
    let account_dir: Option<jangseung_server::engine::terminal_host::AccountDir> = account.map(|dir| Arc::new(move |_: &TerminalTarget| Some(dir.clone())) as _);
    HostTerminalBackend::new(HostBackendConfig { local_folder_allowed: Arc::new(move || local), gateway_root: world.root.clone(), node_path: node_path(), env, account_dir })
}

fn target(world: &World, sandbox_id: &str) -> TerminalTarget {
    TerminalTarget { sandbox_id: sandbox_id.to_owned(), root: world.work.to_string_lossy().into_owned(), ..TerminalTarget::default() }
}

fn gateway_text(port: u16) -> String {
    format!(r#"{{"hookUrl":"http://127.0.0.1:{port}","hookToken":"hook-token","telemetryToken":"telemetry-token","mcpUrl":"http://127.0.0.1:1/mcp","mcpToken":"mcp-token"}}"#)
}

#[tokio::test]
async fn 이_컴퓨터_방식이_아닌_서버는_403으로_거절하고_아무것도_쓰지_않는다() {
    let world = world();
    let backend = backend_with(&world, false, &[], None);
    let error = backend.prepare_checked(&target(&world, "s-403"), Some(&gateway_text(1))).await.unwrap_err();
    assert_eq!(error.status, 403);
    assert!(error.message.contains("개인 PC 모드"));
    assert!(!world.root.exists(), "거절하면 관문 폴더를 만들지 않는다");
    // 코어가 받는 길도 거절이다
    assert!(backend.prepare(&target(&world, "s-403"), Some(&gateway_text(1))).await.is_err());
}

#[tokio::test]
async fn 실험_cli는_준비하지_않고_알_수_없는_cli도_거절한다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    for (cli, status) in [("codex", 501), ("gemini", 501), ("commandcode", 501), ("opencode", 501), ("nope", 409)] {
        let mut t = target(&world, "s-exp");
        t.cli = Some(cli.to_owned());
        let error = backend.prepare_checked(&t, Some(&gateway_text(1))).await.unwrap_err();
        assert_eq!(error.status, status, "{cli}");
    }
    assert!(!world.root.exists());
}

#[tokio::test]
async fn cli를_못_찾으면_관문을_쓰지_않는다() {
    let world = world();
    std::fs::remove_file(&world.claude).unwrap();
    let backend = backend_with(&world, true, &[], None);
    let error = backend.prepare_checked(&target(&world, "s-nocli"), Some(&gateway_text(1))).await.unwrap_err();
    assert!(error.message.contains("claude CLI를 찾지 못했습니다"), "{}", error.message);
    assert!(!world.root.exists());
}

#[tokio::test]
async fn 관문_주소가_틀리면_쓰지_않는다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    for bad in ["not json", "{}", r#"{"hookUrl":"u","hookToken":"","mcpUrl":"m","mcpToken":"k"}"#, r#"{"hookUrl":1,"hookToken":"t","telemetryToken":"o","mcpUrl":"m","mcpToken":"k"}"#,
        // 관측 토큰이 없거나 비면 훅 토큰으로 대신하지 않고 거절한다(#1887)
        r#"{"hookUrl":"u","hookToken":"t","mcpUrl":"m","mcpToken":"k"}"#, r#"{"hookUrl":"u","hookToken":"t","telemetryToken":"","mcpUrl":"m","mcpToken":"k"}"#] {
        let error = backend.prepare_checked(&target(&world, "s-addr"), Some(bad)).await.unwrap_err();
        assert!(error.message.contains("관문 주소"), "{bad}: {}", error.message);
    }
    assert!(backend.gateways().is_empty());
}

#[tokio::test]
async fn 준비는_옛_ts와_같은_나무를_쓰고_기억한_맵으로_검사가_깨끗하다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let place = backend.prepare_checked(&target(&world, "studio-orders-abc"), Some(&gateway_text(41234))).await.unwrap();
    // 폴더 이름: 루트 아래 샌드박스 id. 돌려준 자리는 링크를 푼 진짜 경로다
    assert_eq!(Path::new(&place), world.root.join("studio-orders-abc"));
    let tree: Value = serde_json::from_str(TREE).unwrap();
    let mut actual: Vec<(String, String, u64)> = Vec::new();
    walk(&world.root, &world.root, &mut actual);
    actual.sort();
    let mut want: Vec<(String, String, u64)> = tree["written"].as_array().unwrap().iter().map(|e| (e["path"].as_str().unwrap().to_owned(), e["kind"].as_str().unwrap().to_owned(), e["mode"].as_u64().unwrap())).collect();
    want.sort();
    assert_eq!(actual, want);

    // 쓰는 쪽과 검사하는 쪽이 같은 맵이다: 기억한 맵으로 검사하면 깨끗하고, 같은 값이 디스크에 있다
    let saved = backend.gateways().get(&place).expect("기억한 관문");
    assert!(saved.violations().is_empty());
    assert_eq!(saved.sandbox_id, "studio-orders-abc");
    for file in &saved.expected {
        assert_eq!(std::fs::read_to_string(Path::new(&place).join(&file.name)).unwrap(), file.content, "{}", file.name);
    }
    let settings = &saved.expected.iter().find(|file| file.name == "settings.json").unwrap().content;
    assert!(settings.contains(&node_path()), "훅 명령의 node는 설정으로 받은 경로다");
    assert!(settings.contains(&format!("{place}/b-studio-hook.mjs")));

    // 고치면 같은 맵이 위반으로 알리고, 같은 맵으로 복구하면 깨끗하다
    std::fs::write(Path::new(&place).join("settings.json"), "{}\n").unwrap();
    assert_eq!(saved.violations(), vec!["settings.json".to_owned()]);
    saved.restore().unwrap();
    assert!(saved.violations().is_empty());
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String, u64)>) {
    use std::os::unix::fs::PermissionsExt;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = std::fs::symlink_metadata(&path).unwrap();
        let rel = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
        let kind = if meta.is_dir() { "dir" } else if meta.is_file() { "file" } else { "other" };
        out.push((rel, kind.to_owned(), u64::from(meta.permissions().mode() & 0o777)));
        if meta.is_dir() {
            walk(root, &path, out);
        }
    }
}

#[tokio::test]
async fn 준비는_계정_폴더의_상태_줄을_기대_파일에_넣고_계정_폴더를_감싸개에_적는다() {
    let world = world();
    let account = world._dir.path().join("accounts-work").to_string_lossy().into_owned();
    std::fs::create_dir_all(&account).unwrap();
    std::fs::write(Path::new(&account).join("settings.json"), r#"{"statusLine":{"command":"my-status-line"}}"#).unwrap();
    // 작업 폴더의 상태 줄은 에이전트가 쓸 수 있는 자리라 이어 부르지 않는다
    std::fs::create_dir_all(world.work.join(".claude")).unwrap();
    std::fs::write(world.work.join(".claude/settings.local.json"), r#"{"statusLine":{"command":"agent-written"}}"#).unwrap();
    let backend = backend_with(&world, true, &[], Some(account.clone()));
    let place = backend.prepare_checked(&target(&world, "s-status"), Some(&gateway_text(1))).await.unwrap();
    let saved = backend.gateways().get(&place).unwrap();
    assert_eq!(saved.cli.status_line.as_deref(), Some("my-status-line"));
    assert_eq!(saved.cli.config_dir.as_deref(), Some(account.as_str()));
    let statusline = saved.expected.iter().find(|file| file.name == "statusline.json").expect("원래 상태 줄 파일");
    assert_eq!(statusline.content, "{\"command\":\"my-status-line\"}\n");
    assert!(saved.expected.iter().find(|file| file.name == "bin/claude").unwrap().content.contains("CLAUDE_CONFIG_DIR"));
    // 상태 줄이 없어지면 지난번에 적어 둔 파일도 지워진다(같은 폴더를 다시 쓰는 길)
    std::fs::remove_file(Path::new(&account).join("settings.json")).unwrap();
    let again = backend.prepare_checked(&target(&world, "s-status"), Some(&gateway_text(1))).await.unwrap();
    assert!(!Path::new(&again).join("statusline.json").exists());
}

#[tokio::test]
async fn 다시_준비하면_기억한_맵이_새_것으로_바뀐다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let first = backend.prepare_checked(&target(&world, "s-again"), Some(&gateway_text(1111))).await.unwrap();
    let second = backend.prepare_checked(&target(&world, "s-again"), Some(&gateway_text(2222))).await.unwrap();
    assert_eq!(first, second);
    assert_eq!(backend.gateways().len(), 1);
    let saved = backend.gateways().get(&second).unwrap();
    assert_eq!(saved.address.hook_url, "http://127.0.0.1:2222");
    assert!(saved.violations().is_empty(), "디스크도 새 맵이다");
}

#[tokio::test]
async fn 지우면_폴더와_기억이_모두_사라지고_링크_너머는_건드리지_않는다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let place = backend.prepare_checked(&target(&world, "s-rm"), Some(&gateway_text(1))).await.unwrap();
    assert_eq!(backend.gateways().len(), 1);
    // 하위 폴더를 링크로 바꿔 두면 그 너머의 파일은 남는다
    let outside = world._dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("settings.json"), "keep").unwrap();
    std::fs::remove_dir_all(Path::new(&place).join("shell")).unwrap();
    std::os::unix::fs::symlink(&outside, Path::new(&place).join("shell")).unwrap();
    backend.remove("s-rm").await.unwrap();
    assert!(backend.gateways().is_empty());
    assert!(!Path::new(&place).exists());
    assert_eq!(std::fs::read_to_string(outside.join("settings.json")).unwrap(), "keep");
    // 없는 세션을 지워도 오류가 아니다
    backend.remove("s-none").await.unwrap();
}

// 가짜 관문: 임의 포트의 루프백 서버. 요청마다 정한 상태 코드로 답한다
async fn fake_gateway(status: u16) -> (u16, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hit = Arc::new(AtomicBool::new(false));
    let seen = hit.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut got = Vec::new();
                while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => got.extend_from_slice(&buf[..n]),
                    }
                }
                if String::from_utf8_lossy(&got).starts_with("POST /ping ") {
                    seen.store(true, Ordering::SeqCst);
                }
                let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}").as_bytes()).await;
            });
        }
    });
    (port, hit)
}

#[tokio::test]
async fn reachable은_훅_스크립트의_ping이_닿을_때만_참이다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let (port, hit) = fake_gateway(200).await;
    let place = backend.prepare_checked(&target(&world, "s-ping"), Some(&gateway_text(port))).await.unwrap();
    assert!(backend.reachable(&place).await);
    assert!(hit.load(Ordering::SeqCst), "관문 폴더의 훅 스크립트가 실제로 ping을 보냈다");
}

#[tokio::test]
async fn reachable은_관문이_200이_아니거나_닿지_않으면_거짓이다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let (port, _) = fake_gateway(500).await;
    let place = backend.prepare_checked(&target(&world, "s-500"), Some(&gateway_text(port))).await.unwrap();
    assert!(!backend.reachable(&place).await, "500이면 닿지 못한 것");
    // 닫힌 포트
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = closed.local_addr().unwrap().port();
    drop(closed);
    let place = backend.prepare_checked(&target(&world, "s-dead"), Some(&gateway_text(dead))).await.unwrap();
    assert!(!backend.reachable(&place).await);
    // 기억하지 않은 관문은 열지 않는다
    assert!(!backend.reachable("/nonexistent/gateway").await);
    assert!(!backend.reachable("").await);
}

#[tokio::test]
async fn reachable은_훅_스크립트가_고쳐_쓰였으면_ping을_돌려_보지_않고_거짓이다() {
    // 훅 스크립트를 항상 성공하는 것으로 바꿔도(= 닿지 못하게 만든 뒤 "닿았다"를 얻는 길) 쓴 그대로가 아니므로 열지 않는다
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let (port, hit) = fake_gateway(200).await;
    let place = backend.prepare_checked(&target(&world, "s-tamper"), Some(&gateway_text(port))).await.unwrap();
    std::fs::write(Path::new(&place).join("b-studio-hook.mjs"), "process.exit(0);\n").unwrap();
    assert!(!backend.reachable(&place).await);
    assert!(!hit.load(Ordering::SeqCst), "고쳐 쓰인 스크립트는 돌리지도 않는다");
    // 복구하면 다시 닿는다(같은 맵으로)
    backend.gateways().get(&place).unwrap().restore().unwrap();
    assert!(backend.reachable(&place).await);
    // 권한이 달라져도 쓴 그대로가 아니다
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(Path::new(&place).join("b-studio-gateway.json"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!backend.reachable(&place).await);
}

#[tokio::test]
async fn 설정으로_준_node가_없으면_reachable은_거짓이다() {
    let world = world();
    let mut env = env_of(&[("PATH", &world.bin.to_string_lossy())]);
    env.push(("HOME".into(), world._dir.path().to_string_lossy().into_owned()));
    let backend = HostTerminalBackend::new(HostBackendConfig { local_folder_allowed: Arc::new(|| true), gateway_root: world.root.clone(), node_path: "/nonexistent/node".into(), env, account_dir: None });
    let (port, _) = fake_gateway(200).await;
    let place = backend.prepare_checked(&target(&world, "s-nonode"), Some(&gateway_text(port))).await.unwrap();
    assert!(!backend.reachable(&place).await);
}

struct Collected {
    data: Arc<Mutex<Vec<u8>>>,
    exited: Arc<AtomicBool>,
}

fn collect_options(initial_prompt: Option<&str>, resume: Option<&str>) -> (OpenOptions, Collected) {
    let data = Arc::new(Mutex::new(Vec::new()));
    let exited = Arc::new(AtomicBool::new(false));
    let (d, e) = (data.clone(), exited.clone());
    let options = OpenOptions {
        id: "main".into(),
        size: TerminalSize { cols: 100, rows: 30 },
        initial_prompt: initial_prompt.map(str::to_owned),
        resume_conversation: resume.map(str::to_owned),
        on_data: Arc::new(move |bytes| d.lock().unwrap().extend_from_slice(&bytes)),
        on_exit: Arc::new(move |_| e.store(true, Ordering::SeqCst)),
    };
    (options, Collected { data, exited })
}

async fn wait_for(collected: &Collected, needle: &str) -> String {
    for _ in 0..400 {
        let text = String::from_utf8_lossy(&collected.data.lock().unwrap()).into_owned();
        if text.contains(needle) {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다린 글이 안 나왔다: {needle}\n받은 것: {}", String::from_utf8_lossy(&collected.data.lock().unwrap()));
}

#[tokio::test]
async fn 열기는_관문_폴더의_감싸개로_cli를_작업_폴더에서_띄우고_비밀은_내려가지_않는다() {
    let world = world();
    let account = world._dir.path().join("acct").to_string_lossy().into_owned();
    let backend = backend_with(&world, true, &[], Some(account.clone()));
    let place = backend.prepare_checked(&target(&world, "s-open"), Some(&gateway_text(1))).await.unwrap();
    let (options, collected) = collect_options(Some("로그인 화면을 만들어 주세요"), None);
    let handle = backend.open(&place, options).await.unwrap();
    let text = wait_for(&collected, "FAKE_CLAUDE_END").await;
    // 감싸개가 붙인 인자 순서(`--mcp-config M --settings S`) 뒤에 첫 요청이 온다
    let args = text.lines().find(|line| line.starts_with("ARGS:")).unwrap();
    let mcp = format!("--mcp-config {place}/mcp.json --settings {place}/settings.json");
    assert!(args.contains(&mcp), "{args}");
    assert!(args.contains("로그인 화면을 만들어 주세요"), "{args}");
    assert!(text.contains(&format!("CFG:{account}")), "계정 폴더가 CLI까지 간다: {text}");
    assert!(text.contains("SECRET:unset"), "서버 환경의 비밀이 내려갔다: {text}");
    assert!(text.contains(&format!("CWD:{}", world.work.display())), "작업 복사본에서 뜬다: {text}");
    handle.close();
    for _ in 0..200 {
        if collected.exited.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("닫은 뒤 종료 알림이 오지 않았다");
}

#[tokio::test]
async fn 열기는_이어_붙일_대화와_모델을_cli_인자로_넘긴다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let mut t = target(&world, "s-resume");
    t.model = Some("claude-opus-4-1".into());
    let place = backend.prepare_checked(&t, Some(&gateway_text(1))).await.unwrap();
    let (options, collected) = collect_options(None, Some("0f9c3a52-1111-4222-8333-444455556666"));
    let handle = backend.open(&place, options).await.unwrap();
    let text = wait_for(&collected, "FAKE_CLAUDE_END").await;
    let args = text.lines().find(|line| line.starts_with("ARGS:")).unwrap();
    assert!(args.contains("--resume 0f9c3a52-1111-4222-8333-444455556666"), "{args}");
    assert!(args.contains("--model=claude-opus-4-1"), "{args}");
    assert!(text.contains("CFG:unset"), "기본 계정이면 아무것도 넘기지 않는다");
    handle.close();
}

#[tokio::test]
async fn 열기는_준비하지_않은_자리와_관문_없는_자리를_거절한다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let (options, _) = collect_options(None, None);
    assert!(backend.open("/nonexistent/gateway", options).await.is_err());
    let (options, _) = collect_options(None, None);
    assert!(backend.open("", options).await.is_err());
    // 관문 없이 준비하면 빈 자리를 돌려주고 아무것도 기억하지 않는다
    assert_eq!(backend.prepare_checked(&target(&world, "s-none"), None).await.unwrap(), "");
    assert!(backend.gateways().is_empty());
    assert!(!world.root.exists());
}

#[tokio::test]
async fn 열기는_틀린_첫_요청을_cli를_띄우기_전에_거절한다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let place = backend.prepare_checked(&target(&world, "s-badprompt"), Some(&gateway_text(1))).await.unwrap();
    let (options, collected) = collect_options(Some("a\u{0}b"), None);
    let error = backend.open(&place, options).await.err().expect("NUL은 거절");
    assert!(error.contains("NUL"), "{error}");
    assert!(collected.data.lock().unwrap().is_empty());
}

#[tokio::test]
async fn 작업_폴더가_없으면_열지_못한다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let mut t = target(&world, "s-nowork");
    t.root = world.work.join("gone").to_string_lossy().into_owned();
    let place = backend.prepare_checked(&t, Some(&gateway_text(1))).await.unwrap();
    let (options, _) = collect_options(None, None);
    let error = backend.open(&place, options).await.err().unwrap();
    assert!(error.starts_with("이 컴퓨터에서 터미널을 열지 못했습니다"), "{error}");
    // PTY 오류의 자세한 글(작업 폴더 경로가 든다)은 서버 로그로만 가고, 응답 글에는 서버 경로가 없다(#1813)
    let base = world.root.parent().unwrap().to_string_lossy().into_owned();
    assert!(!error.contains(&base) && !error.contains("/tmp"), "응답 글에 서버 경로가 있다: {error}");
}

/// 관문 폴더 자리가 링크면 준비를 거절한다. 거절 글에 서버 경로를 싣지 않는다(#1813). 링크 너머는 건드리지 않는다
#[tokio::test]
async fn 관문_폴더_자리가_링크면_거절하고_글에_경로를_싣지_않는다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let elsewhere = world.work.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(&world.root).unwrap();
    std::os::unix::fs::symlink(&elsewhere, world.root.join("s-linked")).unwrap();
    let error = backend.prepare_checked(&target(&world, "s-linked"), Some(&gateway_text(1))).await.unwrap_err();
    assert_eq!(error.status, 500);
    assert!(error.message.starts_with("관문 폴더가 심볼릭 링크입니다"), "{}", error.message);
    let base = world.root.parent().unwrap().to_string_lossy().into_owned();
    assert!(!error.message.contains(&base) && !error.message.contains("/tmp") && !error.message.contains("s-linked"), "거절 글에 서버 경로가 있다: {}", error.message);
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "링크 너머에 쓰지 않는다");
    assert!(backend.gateways().is_empty());
}

/// 관문 폴더 만들기·링크 오류의 응답 글: 첫 줄(제목)만 남기고 경로가 든 둘째 줄은 싣지 않는다. 경로가 없는 오류는 그대로다
#[test]
fn 관문_입출력_오류의_응답_글에는_경로가_없다() {
    use jangseung_io::host_gateway::GatewayIoError;
    use jangseung_server::engine::terminal_host::gateway_error_for_response;
    let secret = "/secret/place/gateways/s-1";
    assert_eq!(gateway_error_for_response(GatewayIoError::Link(PathBuf::from(secret))), "관문 폴더가 심볼릭 링크입니다");
    assert_eq!(gateway_error_for_response(GatewayIoError::MakeDir(PathBuf::from(secret))), "관문 폴더를 만들지 못했습니다");
    let io = gateway_error_for_response(GatewayIoError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied)));
    assert!(!io.is_empty() && !io.contains("/secret"), "{io}");
}

#[test]
fn 작업_폴더의_상태_줄은_이어_부르지_않는다() {
    // 작업 폴더의 설정은 에이전트가 쓸 수 있다. 그 명령이 게이트 밖에서 호스트 셸로 실행되면 안 된다(ADR-262의 실행 표면)
    let world = tempfile::tempdir().unwrap();
    let claude = world.path().join("project/.claude");
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::write(claude.join("settings.local.json"), r#"{"statusLine":{"command":"agent-local"}}"#).unwrap();
    std::fs::write(claude.join("settings.json"), r#"{"statusLine":{"command":"agent-project"}}"#).unwrap();
    assert_eq!(user_status_line_command(None, Some(&world.path().join("home").to_string_lossy())), None);
    // 계정 폴더의 것이 있으면 그것만 쓴다
    let account = world.path().join("account");
    std::fs::create_dir_all(&account).unwrap();
    std::fs::write(account.join("settings.json"), r#"{"statusLine":{"command":"user-line"}}"#).unwrap();
    assert_eq!(user_status_line_command(Some(&account.to_string_lossy()), None).as_deref(), Some("user-line"));
}

#[tokio::test]
async fn reachable은_확인한_바이트를_돌리고_그_뒤에_바뀐_디스크_파일은_돌리지_않는다() {
    let world = world();
    let backend = backend_with(&world, true, &[], None);
    let (port, _) = fake_gateway(200).await;
    let place = backend.prepare_checked(&target(&world, "s-toctou"), Some(&gateway_text(port))).await.unwrap();
    let marker = world._dir.path().join("tampered-ran");
    let script = Path::new(&place).join("b-studio-hook.mjs");
    let evil = format!("import {{ writeFileSync }} from 'node:fs';\nwriteFileSync({:?}, 'x');\nprocess.exit(0);\n", marker.to_string_lossy());
    // 쓴 그대로인지 본 직후, 스크립트를 돌리기 전에 디스크의 스크립트를 바꾼다(순서는 갈고리가 강제한다)
    let swapped = Arc::new(AtomicBool::new(false));
    let (flag, path) = (swapped.clone(), script.clone());
    backend.__set_probe_hook(Arc::new(move |_| {
        std::fs::write(&path, &evil).unwrap();
        flag.store(true, Ordering::SeqCst);
    }));
    let reached = backend.reachable(&place).await;
    assert!(swapped.load(Ordering::SeqCst), "갈고리가 불렸다");
    assert!(!marker.exists(), "확인하지 않은 바이트가 실행됐다");
    assert!(reached, "확인한 바이트(진짜 훅 스크립트)가 가짜 관문에 ping을 보내 닿는다");
}

// ───────────────────────── 앞 프로세스(#1873) ─────────────────────────

const FG_SETTINGS: &str = "/g/settings.json";
const FG_MCP: &str = "/g/mcp.json";

fn fg_hooked() -> Vec<String> {
    ["/usr/local/bin/claude", "--mcp-config", FG_MCP, "--settings", FG_SETTINGS, "주문 화면 고쳐 줘"].iter().map(|s| (*s).to_owned()).collect()
}

fn fg(shell: Option<u32>, group: Option<i32>, job_control: bool, argv: &dyn Fn(i64) -> std::io::Result<Option<Vec<String>>>) -> Foreground {
    host_foreground(shell, group, job_control, FG_SETTINGS, FG_MCP, argv)
}

#[test]
fn 앞_프로세스_판정은_node의_hostforeground와_같다() {
    let hooked = |pid: i64| Ok(if pid == 200 { Some(fg_hooked()) } else { None });
    assert_eq!(fg(Some(100), Some(200), false, &hooked), Foreground::Cli);
    let node = |_: i64| Ok(Some(["/usr/local/bin/node", "/opt/lib/node_modules/@anthropic-ai/claude-code/cli.js", "--mcp-config", FG_MCP, "--settings", FG_SETTINGS].iter().map(|s| (*s).to_owned()).collect()));
    assert_eq!(fg(Some(100), Some(200), false, &node), Foreground::Cli);
    // 앞 그룹이 셸: 작업 제어를 하는 셸(zsh)이면 셸, 아니면(bash --rcfile, /bin/sh -c) 모름. argv를 읽지도 않는다
    let never = |_: i64| -> std::io::Result<Option<Vec<String>>> { panic!("셸이 앞이면 argv를 읽지 않는다") };
    assert_eq!(fg(Some(100), Some(100), true, &never), Foreground::Shell);
    assert_eq!(fg(Some(100), Some(100), false, &never), Foreground::Unknown);
    // 셸 pid·앞 그룹을 모르거나 2보다 작으면 모름
    for (shell, group) in [(None, Some(200)), (Some(100), None), (Some(100), Some(1)), (Some(100), Some(0)), (Some(100), Some(-5)), (Some(1), Some(200)), (Some(0), Some(200))] {
        assert_eq!(fg(shell, group, true, &hooked), Foreground::Unknown, "{shell:?} {group:?}");
    }
    // argv를 읽지 못하면 모름, 대표가 끝났으면 다른 것
    assert_eq!(fg(Some(100), Some(200), true, &|_| Err(std::io::Error::other("권한 없음"))), Foreground::Unknown);
    assert_eq!(fg(Some(100), Some(200), true, &|_| Ok(None)), Foreground::Other);
    // 우리 설정이 붙지 않은 프로그램은 다른 것
    let cases: Vec<Vec<String>> = vec![
        vec!["tmux".into(), "new-session".into()],
        vec!["/usr/local/bin/claude".into(), "주문 화면 고쳐 줘".into()],
        vec!["/usr/local/bin/claude".into(), format!("--mcp-config {FG_MCP} --settings {FG_SETTINGS}")],
        [fg_hooked(), vec!["--settings".into(), "/tmp/other.json".into()]].concat(),
        vec!["/usr/local/bin/claude".into(), "--mcp-config".into(), "/other/mcp.json".into(), "--settings".into(), "/other/settings.json".into()],
        vec!["/bin/sh".into(), "/g/bin/claude".into(), "요청".into()],
    ];
    for argv in cases {
        let shown = argv.join(" ");
        assert_eq!(fg(Some(100), Some(200), true, &move |_| Ok(Some(argv.clone()))), Foreground::Other, "{shown}");
    }
}

#[test]
fn 작업_제어는_관문_폴더로_zsh를_띄울_때만이다() {
    let env = |shell: Option<&str>| {
        let mut pairs = vec![("HOME".to_owned(), "/home/u".to_owned())];
        if let Some(shell) = shell {
            pairs.push(("SHELL".to_owned(), shell.to_owned()));
        }
        pairs
    };
    assert!(host_shell_job_control(Some("/g"), &env(Some("/bin/zsh"))));
    assert!(host_shell_job_control(Some("/g"), &env(Some("/usr/local/bin/zsh"))));
    for shell in [Some("/bin/bash"), Some("/opt/homebrew/bin/fish"), None, Some("zsh")] {
        assert!(!host_shell_job_control(Some("/g"), &env(shell)), "{shell:?}");
    }
    assert!(!host_shell_job_control(None, &env(Some("/bin/zsh"))));
    assert!(!host_shell_job_control(Some(""), &env(Some("/bin/zsh"))));
}

fn shell_path(name: &str) -> Option<String> {
    let out = std::process::Command::new("/bin/sh").args(["-c", &format!("command -v {name}")]).output().ok()?;
    let path = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    path.starts_with('/').then_some(path)
}

/// 진짜 셸로 열고 가짜 claude(2초 자고 끝남)가 도는 동안과 끝난 뒤의 앞 프로세스를 모은다. 그 셸이 없으면 None
async fn foreground_over_a_run(shell: &str) -> Option<(Vec<Foreground>, String)> {
    let shell = shell_path(shell)?;
    let world = world();
    // 설치된 claude 꼴: 패키지 폴더의 스크립트를 해석기가 띄운다(`[해석기, …/@anthropic-ai/claude-code/…, --mcp-config, …]`). `bin/claude` 같은 아무 스크립트는 우리 CLI로 인정하지 않는다
    let package = world._dir.path().join("lib/node_modules/@anthropic-ai/claude-code");
    std::fs::create_dir_all(&package).unwrap();
    let claude = std::fs::canonicalize(&package).unwrap().join("cli.sh");
    write_executable(&claude, "#!/bin/sh\necho FAKE_CLAUDE_START\n/bin/sleep 2\necho FAKE_CLAUDE_END\n");
    let home = world._dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let env = env_of(&[
        ("HOME", &home.to_string_lossy()),
        ("PATH", &format!("{}:/usr/bin:/bin", world.bin.to_string_lossy())),
        ("SHELL", &shell),
        ("JANGSEUNG_CLAUDE_BIN", &claude.to_string_lossy()),
    ]);
    let backend = HostTerminalBackend::new(HostBackendConfig { local_folder_allowed: Arc::new(|| true), gateway_root: world.root.clone(), node_path: node_path(), env, account_dir: None });
    let place = backend.prepare_checked(&target(&world, "s-fg"), Some(&gateway_text(1))).await.unwrap();
    let (options, collected) = collect_options(Some("주문 화면 고쳐 줘"), None);
    let handle = backend.open(&place, options).await.unwrap();
    let mut seen = Vec::new();
    let mut note = |value: Foreground| {
        if seen.last() != Some(&value) {
            seen.push(value);
        }
    };
    for _ in 0..200 {
        note(backend.foreground(&place, &handle));
        if String::from_utf8_lossy(&collected.data.lock().unwrap()).contains("FAKE_CLAUDE_END") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // 가짜가 끝나고 셸이 입력을 기다릴 만큼 기다린 뒤 한 번 더 본다
    tokio::time::sleep(Duration::from_millis(500)).await;
    note(backend.foreground(&place, &handle));
    let text = String::from_utf8_lossy(&collected.data.lock().unwrap()).into_owned();
    handle.close();
    Some((seen, text))
}

#[tokio::test]
async fn zsh로_연_터미널은_cli가_도는_동안_cli이고_끝나면_셸이다() {
    let Some((seen, text)) = foreground_over_a_run("zsh").await else {
        eprintln!("zsh가 없어 건너뛴다");
        return;
    };
    assert!(text.contains("FAKE_CLAUDE_START"), "{text}");
    let cli = seen.iter().position(|value| *value == Foreground::Cli).unwrap_or_else(|| panic!("CLI가 도는 동안 cli를 보지 못했다: {seen:?}"));
    assert_eq!(seen.last(), Some(&Foreground::Shell), "끝난 뒤 셸이어야 한다: {seen:?}");
    assert!(seen[cli..].iter().all(|value| matches!(value, Foreground::Cli | Foreground::Shell | Foreground::Other)), "{seen:?}");
}

#[tokio::test]
async fn bash로_연_터미널은_cli가_도는_동안에도_끝난_뒤에도_셸이라고_하지_않는다() {
    // bash --rcfile은 시작 파일을 도는 동안 작업 제어가 없어 CLI가 셸 그룹에서 돈다: 셸이라고 하면 상태가 떠 있는 CLI를 "끝났다"고 알린다
    let Some((seen, text)) = foreground_over_a_run("bash").await else {
        eprintln!("bash가 없어 건너뛴다");
        return;
    };
    assert!(text.contains("FAKE_CLAUDE_START"), "{text}");
    assert!(!seen.contains(&Foreground::Shell), "{seen:?}");
    assert!(!seen.contains(&Foreground::Cli), "앞 그룹이 셸이라 cli로 확인하지 못한다: {seen:?}");
}

/// 사용자의 .zshrc가 시작 파일을 도는 동안 표준 입출력을 다른 곳으로 돌려 두는 경우(p10k 즉시 프롬프트: 입력은 /dev/null, 출력은 임시 파일, 첫 프롬프트에서 되돌림).
/// 그대로 CLI를 띄우면 CLI는 터미널이 아닌 줄 알고 대화형으로 뜨지 않는다(claude는 `--print`로 빠져 "Input must be provided"로 끝난다)
#[tokio::test]
async fn zsh_시작_파일이_입출력을_돌려_두어도_처음_띄우는_cli는_터미널에_붙는다() {
    let Some(shell) = shell_path("zsh") else {
        eprintln!("zsh가 없어 건너뛴다");
        return;
    };
    let world = world();
    let package = world._dir.path().join("lib/node_modules/@anthropic-ai/claude-code");
    std::fs::create_dir_all(&package).unwrap();
    let claude = std::fs::canonicalize(&package).unwrap().join("cli.sh");
    write_executable(
        &claude,
        "#!/bin/sh\nif [ -t 0 ]; then echo FAKE_STDIN_TTY; else echo FAKE_STDIN_NOT_TTY; fi\nif [ -t 1 ]; then echo FAKE_STDOUT_TTY; else echo FAKE_STDOUT_NOT_TTY; fi\necho FAKE_CLAUDE_END\n",
    );
    let home = world._dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    // p10k 즉시 프롬프트의 꼴: 원래 입출력을 남겨 두고 돌린 뒤, 첫 프롬프트 직전(precmd)에 되돌린다
    std::fs::write(
        home.join(".zshrc"),
        "exec {_kin}<&0 {_kout}>&1 {_kerr}>&2 </dev/null >\"$HOME/instant.out\" 2>&1\n\
         _krestore() { exec <&$_kin >&$_kout 2>&$_kerr; precmd_functions=(${precmd_functions:#_krestore}); }\n\
         precmd_functions+=(_krestore)\n",
    )
    .unwrap();
    let env = env_of(&[
        ("HOME", &home.to_string_lossy()),
        ("PATH", &format!("{}:/usr/bin:/bin", world.bin.to_string_lossy())),
        ("SHELL", &shell),
        ("JANGSEUNG_CLAUDE_BIN", &claude.to_string_lossy()),
    ]);
    let backend = HostTerminalBackend::new(HostBackendConfig { local_folder_allowed: Arc::new(|| true), gateway_root: world.root.clone(), node_path: node_path(), env, account_dir: None });
    let place = backend.prepare_checked(&target(&world, "s-tty"), Some(&gateway_text(1))).await.unwrap();
    let (options, collected) = collect_options(None, None);
    let handle = backend.open(&place, options).await.unwrap();
    let mut text = String::new();
    for _ in 0..200 {
        text = String::from_utf8_lossy(&collected.data.lock().unwrap()).into_owned();
        if text.contains("[jangseung] claude에서 나왔습니다") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    handle.close();
    let captured = std::fs::read_to_string(home.join("instant.out")).unwrap_or_default();
    assert!(text.contains("FAKE_STDIN_TTY") && text.contains("FAKE_STDOUT_TTY"), "터미널에 붙지 않았다\n터미널: {text}\n돌려 둔 출력: {captured}");
    assert!(!captured.contains("FAKE_"), "CLI의 출력이 돌려 둔 곳으로 갔다: {captured}");
}
