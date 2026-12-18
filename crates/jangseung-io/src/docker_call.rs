//! 켜기 경로의 docker 자식 하나를 **취소 신호와 시간 상한을 함께** 걸어 돌린다(#1545).
//! 취소도 상한도 없는 자식은 데몬이 응답하지 않거나 컨테이너가 얼면(`docker pause`) 끝나지 않고, 사용자 취소도 그 자리에서는 듣지 않는다.
//! 상한이 지나면 자식을 멈추고 **성공이 아니라 실패**로 돌려준다(종료 코드 `TIMEOUT_EXIT_CODE`, 이유가 stderr 끝에 붙는다): 시간 안에 읽지 못한 것은 "모른다"다.
//!
//! 상한을 걸지 않는 자리(이유는 부르는 쪽 주석에): 이미지를 빌드할 수 있는 `up`, 사용자가 기다리는 `logs --follow`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::container_verify::Cancel;
use crate::process::run_command_with_limit;
use crate::stream_exec::ExecOutput;

#[cfg(test)]
thread_local! {
    static LIMIT_FOR_TEST: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// docker 자식 하나의 시간 상한. `ps`·`port`·`inspect`·`exec`·`config`처럼 데몬이 바로 답하는 호출이 30초 안에 끝나지 않으면 데몬이나 컨테이너가 멈춘 것으로 본다
pub const DOCKER_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// 상한을 넘겨 멈춘 자식의 종료 코드(`timeout(1)`과 같다)
pub const TIMEOUT_EXIT_CODE: i32 = 124;

/// 시험이 상한을 줄여 쓴다(현재 스레드에서만. `#[tokio::test]`는 스레드 하나라 다른 시험에 새지 않는다)
#[cfg(test)]
pub(crate) fn set_limit_for_test(limit: Duration) {
    LIMIT_FOR_TEST.with(|cell| cell.set(Some(limit)));
}

pub(crate) fn call_limit() -> Duration {
    #[cfg(test)]
    if let Some(limit) = LIMIT_FOR_TEST.with(std::cell::Cell::get) {
        return limit;
    }
    DOCKER_CALL_TIMEOUT
}

/// `bin args`를 `cancel`과 `limit`을 함께 걸어 돌린다. 취소되면 자식을 멈추고(`run_command`의 취소 결과 그대로) 돌려준다 — 부르는 쪽이 취소를 따로 본다.
/// `limit`이 지나면 자식을 멈추고 종료 코드 `TIMEOUT_EXIT_CODE`와 "얼마 안에 끝나지 않아 멈췄다"는 글을 stderr 끝에 붙여 돌려준다(성공으로 읽을 길이 없다)
pub(crate) async fn run_bounded(bin: &str, args: &[String], env: Option<&[(String, String)]>, cancel: Option<&Cancel>, limit: Duration) -> ExecOutput {
    run_bounded_capped(bin, args, env, cancel, limit, usize::MAX).await
}

/// `run_bounded`에 출력 상한(스트림마다 바이트, 넘으면 자식을 죽인다)을 더한 것. 상한은 `run_command_with_limit`이 256MB로 다시 자른다
pub(crate) async fn run_bounded_capped(bin: &str, args: &[String], env: Option<&[(String, String)]>, cancel: Option<&Cancel>, limit: Duration, output_limit: usize) -> ExecOutput {
    let timed_out = AtomicBool::new(false);
    let stop = async {
        match cancel {
            Some(cancel) => {
                tokio::select! {
                    () = cancel.cancelled() => {}
                    () = tokio::time::sleep(limit) => timed_out.store(true, Ordering::SeqCst),
                }
            }
            None => {
                tokio::time::sleep(limit).await;
                timed_out.store(true, Ordering::SeqCst);
            }
        }
    };
    let mut output = run_command_with_limit(bin, args, None, env, None, stop, output_limit).await;
    if timed_out.load(Ordering::SeqCst) {
        output.exit_code = TIMEOUT_EXIT_CODE;
        // 취소 때 채운 "The operation was aborted"는 시간 초과의 설명이 아니다
        if output.stderr == "The operation was aborted" {
            output.stderr.clear();
        }
        if !output.stderr.is_empty() && !output.stderr.ends_with('\n') {
            output.stderr.push('\n');
        }
        output.stderr.push_str(&format!("docker 호출이 {}초 안에 끝나지 않아 멈췄습니다", limit.as_secs_f64()));
    }
    output
}

/// 취소(있으면)와 기본 상한(`call_limit()`)을 건 docker 호출
pub(crate) async fn run_docker_bounded(bin: &str, args: &[String], env: Option<&[(String, String)]>, cancel: Option<&Cancel>) -> ExecOutput {
    run_bounded(bin, args, env, cancel, call_limit()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Vec<String> {
        vec!["-c".to_owned(), script.to_owned()]
    }

    #[tokio::test]
    async fn 상한이_지나면_자식을_멈추고_124와_이유를_돌려준다() {
        let started = std::time::Instant::now();
        let output = run_bounded("sh", &sh("echo partial; echo oops >&2; sleep 5"), None, None, Duration::from_millis(300)).await;
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        assert_eq!(output.exit_code, TIMEOUT_EXIT_CODE);
        assert!(output.stderr.starts_with("oops\n"), "{:?}", output.stderr);
        assert!(output.stderr.ends_with("docker 호출이 0.3초 안에 끝나지 않아 멈췄습니다"), "{:?}", output.stderr);
    }

    #[tokio::test]
    async fn 상한_안에_끝나면_그_결과_그대로다() {
        let output = run_bounded("sh", &sh("echo hi; echo err >&2; exit 3"), None, None, Duration::from_secs(5)).await;
        assert_eq!((output.exit_code, output.stdout.as_str(), output.stderr.as_str()), (3, "hi\n", "err\n"));
    }

    #[tokio::test]
    async fn 취소하면_상한을_기다리지_않고_끝나며_시간_초과로_읽지_않는다() {
        let cancel = std::sync::Arc::new(Cancel::default());
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            trigger.cancel();
        });
        let started = std::time::Instant::now();
        let output = run_bounded("sh", &sh("sleep 5"), None, Some(&cancel), Duration::from_secs(60)).await;
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        assert_eq!(output.exit_code, 1);
        assert!(!output.stderr.contains("끝나지 않아"), "{:?}", output.stderr);
    }

    #[test]
    fn 기본_상한은_30초다() {
        assert_eq!(DOCKER_CALL_TIMEOUT, Duration::from_secs(30));
        assert_eq!(call_limit(), DOCKER_CALL_TIMEOUT);
    }
}
