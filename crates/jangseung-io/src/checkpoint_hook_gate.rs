//! 작업 복사본의 설정에 적힌 git 훅(`hook.<이름>.command`)을 막는 관문.
//!
//! `core.hooksPath=/dev/null`(`GIT_HARDENING`)은 훅 폴더만 끈다. git 2.54는 설정에 적힌 훅을 따로 돌린다. 작업 복사본의 `.git/config`는
//! 에이전트가 고칠 수 있는 자리라, 거기 적힌 명령이 서버 권한으로 돈다. 그래서 훅을 돌릴 수 있는 git 앞에서 설정을 읽고, 작업 복사본의 것
//! (`.git/config`, `config.worktree`, 거기서 끌어온 파일)이 있으면 git을 부르지 않는다. 사용자의 전역·시스템 훅은 그대로 돈다.
//!
//! - 이름마다 `-c hook.<이름>.enabled=false`로 끄지 않는다: 같은 이름의 전역 훅까지 꺼진다.
//! - 막는 쪽이다: 설정을 읽지 못하거나 알아보지 못하면 거부하고, 모르는 하위 명령은 훅을 돌리는 것으로 본다.
//! - 남은 틈: 읽은 뒤 git이 뜨기 전에 설정이 바뀌면 놓친다. git에는 작업 복사본의 설정만 빼는 인자가 없다.

use jangseung_guard::checkpoint_git as cg;

use crate::checkpoint_remote::{enc, spawn_git, Fail, ProcessEnv, Res};

/// 설정을 읽는 시간의 상한. `include`가 끝나지 않는 파일(FIFO 등)을 가리켜도 멈추지 않게 한다
const CONFIG_READ_TIMEOUT_MS: u64 = 30_000;

/// `full`(하드닝 뒤의 인자 전부)이 훅을 돌릴 수 있는 git이면 같은 저장소의 설정을 읽어, 작업 복사본의 훅이 있거나 읽지 못했을 때 거부한다
pub(crate) async fn assert_no_config_hooks(process_env: &ProcessEnv, git_bin: &str, full: &[String], extra_env: &[(&str, &str)]) -> Res<()> {
    if !cg::may_run_config_hooks(full) {
        return Ok(());
    }
    let refuse = |reason: String| Err(Fail::Checkpoint(format!("git {}을(를) 부르지 않았습니다. {reason}", cg::subcommand(full).unwrap_or_default())));
    let mut read: Vec<String> = full[..cg::subcommand_index(full).min(full.len())].to_vec();
    read.extend(["config", "--list", "--includes", "--show-scope", "--show-origin", "-z"].map(str::to_owned));
    let output = match spawn_git(process_env, git_bin, read, Some(CONFIG_READ_TIMEOUT_MS), extra_env).await {
        Ok(bytes) => enc(&String::from_utf8_lossy(&bytes)),
        Err(Fail::Checkpoint(message)) => return refuse(format!("저장소 설정을 읽지 못해 훅이 있는지 확인하지 못했습니다: {message}")),
        Err(other) => return Err(other),
    };
    match cg::foreign_config_hooks(&output) {
        None => refuse("저장소 설정을 알아보지 못해 훅이 있는지 확인하지 못했습니다".to_owned()),
        Some(found) if found.is_empty() => Ok(()),
        Some(found) => refuse(format!("작업 복사본의 Git 설정에 적힌 훅은 돌리지 않습니다:\n- {}\n사람이 직접 고친 것이면 되돌린 뒤 다시 시도하세요.", found.join("\n- "))),
    }
}

#[cfg(test)]
#[path = "checkpoint_hook_gate_tests.rs"]
mod tests;
