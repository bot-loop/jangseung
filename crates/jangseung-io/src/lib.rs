//! b-studio의 I/O를 Rust로 옮긴 크레이트(ADR-193).
//!
//! 판정(무엇이 안전한가, 무엇을 어디에 둘까)은 [`jangseung_guard`]가 하고, 여기는 그 판정이 정한 일을
//! 실제로 하는 syscall만 담는다: 자식 프로세스, 파일, 소켓, PTY. napi를 모른다 — napi 층(`jangseung-node`)이
//! 이 크레이트를 붙이고, 4단계(ADR-191·192)에서 Rust HTTP 서버가 같은 크레이트를 직접 쓴다.

pub mod browser;
pub mod change_size;
pub mod change_tracker;
pub mod checkpoint_changes;
pub mod checkpoint_clone;
mod checkpoint_hook_gate;
pub mod checkpoint_local;
pub mod checkpoint_pending;
pub mod checkpoint_remote;
pub mod cli_command;
pub mod cli_process;
pub mod container_verify;
pub mod docker_call;
pub mod exec_stream;
#[cfg(test)]
mod fake_docker;
pub mod gate_assets;
pub mod gate_auto;
pub mod gate_check;
pub mod gate_declared;
pub mod gate_host;
pub mod gate_page;
mod stage_record;
pub mod gate_state;
pub mod git_mask_fs;
pub mod host_port;
pub mod input_source;
pub mod lifecycle_io;
pub mod live_changes;
pub mod log_stream;
pub mod loopback_server;
pub mod mcp_server;
pub mod merge_preview;
pub mod merge_preview_plan;
pub mod process;
pub mod process_argv;
pub mod process_bytes;
pub mod port_retry;
pub mod process_start;
pub mod pty;
pub mod readiness_io;
pub mod safe_fs;
pub mod snapshot_io;
pub mod stream_exec;
pub mod sync_relay;
pub mod test_report_plan;
pub mod up_loop;
pub mod verify_io;
pub mod workspace_io;
pub mod workspace_state;
pub mod host_gateway;
pub mod spec_load;
pub mod gate_workflow;
pub mod checkpoint_names;
