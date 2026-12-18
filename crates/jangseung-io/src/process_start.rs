//! 저장 파일의 주인 pid가 지금 그 pid를 쓰는 프로세스와 같은 프로세스일 수 있는지(#1921).
//!
//! 복구는 세션 저장 파일의 `owner.pid`가 살아 있으면 "같은 세션 폴더를 쓰는 다른 스튜디오 프로세스"로 보고 그 세션을 건너뛴다(`recover_plan`의 `skip`).
//! pid는 다시 쓰인다: 몇 달 전에 저장한 pid를 지금 아무 프로세스(빌드·셸 등)가 쓰고 있으면 멈춘 세션이 다음 재시작까지 목록에서 사라졌다.
//!
//! 판정([`owner_may_hold`]): 살아 있지 않으면 주인이 아니다. 살아 있어도 **그 프로세스가 저장 시각보다 뒤에 시작했으면** 저장한 프로세스일 수 없다
//! (저장한 프로세스는 저장할 때 살아 있었고, 같은 pid는 한 번에 한 프로세스만 쓴다). 시작 시각이나 저장 시각을 읽지 못하면 지금처럼 주인일 수 있는 것으로 본다.
//! 이 판정이 `false`면 복구가 그 세션을 올리고(멈추지 않은 세션이면 샌드박스 정리까지) 하므로, 확신할 수 없는 쪽은 모두 `true`(건너뜀)로 기운다.
//!
//! 시작 시각은 커널이 기록한 값이다: macOS는 `proc_pidinfo(PROC_PIDTBSDINFO)`의 시작 시각(벽시계), 리눅스는 `/proc/<pid>/stat`의 시작 tick과 `/proc/stat`의 `btime`.
//! 리눅스 값은 `btime`이 초 단위라 1초쯤 어긋날 수 있다. 그래서 저장 시각보다 [`START_MARGIN_MS`] 넘게 뒤에 시작한 때만 다른 프로세스로 본다.

/// 시작 시각과 저장 시각을 견줄 때의 여유(ms). 이보다 가까우면 같은 프로세스일 수 있는 것으로 본다
pub const START_MARGIN_MS: i64 = 5_000;

/// 주인 pid로 저장 파일을 쓴 프로세스가 아직 그 세션을 쥐고 있을 수 있는가. `alive`는 신호 0으로 본 결과(`isProcessAlive`)다.
/// `started_ms`는 지금 그 pid를 쓰는 프로세스의 시작 시각(1970년부터 ms), `saved_at_ms`는 저장 파일의 `savedAt`이다
pub fn owner_may_hold(alive: bool, started_ms: Option<i64>, saved_at_ms: Option<i64>) -> bool {
    if !alive {
        return false;
    }
    match (started_ms, saved_at_ms) {
        (Some(started), Some(saved)) => started <= saved.saturating_add(START_MARGIN_MS),
        _ => true,
    }
}

/// `owner_may_hold`에 이 기계의 값을 넣는다: 시작 시각은 [`process_start_ms`]로, 저장 시각은 `toISOString` 꼴의 `savedAt`을 읽는다
pub fn owner_may_hold_now(pid: f64, alive: bool, saved_at: Option<&str>) -> bool {
    let started = (pid.is_finite() && pid >= 1.0 && pid <= f64::from(i32::MAX)).then(|| process_start_ms(pid as i32)).flatten();
    owner_may_hold(alive, started, saved_at.and_then(crate::checkpoint_remote::parse_iso_ms))
}

/// 프로세스의 시작 시각(1970년부터 ms). 없거나 읽지 못하면 `None`
#[cfg(target_os = "macos")]
pub fn process_start_ms(pid: i32) -> Option<i64> {
    if pid <= 0 {
        return None;
    }
    // SAFETY: 크기를 맞춘 구조체 하나에 커널이 채운다. 돌려준 크기가 구조체 크기와 같을 때만 읽는다
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, std::ptr::addr_of_mut!(info).cast(), size) };
    if got != size {
        return None;
    }
    let seconds = i64::try_from(info.pbi_start_tvsec).ok()?;
    let micros = i64::try_from(info.pbi_start_tvusec).ok()?;
    seconds.checked_mul(1000)?.checked_add(micros / 1000)
}

/// 프로세스의 시작 시각(1970년부터 ms). 없거나 읽지 못하면 `None`
#[cfg(target_os = "linux")]
pub fn process_start_ms(pid: i32) -> Option<i64> {
    if pid <= 0 {
        return None;
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // 둘째 칸(명령 이름)은 괄호 안이고 공백·괄호를 담을 수 있다: 마지막 `)` 뒤부터 센다(셋째 칸이 상태, 스물두째 칸이 시작 tick)
    let rest = &stat[stat.rfind(')')? + 1..];
    let ticks: i64 = rest.split_whitespace().nth(19)?.parse().ok()?;
    let boot_seconds: i64 = std::fs::read_to_string("/proc/stat").ok()?.lines().find_map(|line| line.strip_prefix("btime ")?.trim().parse().ok())?;
    // SAFETY: 인자 없는 조회다
    let per_second = i64::from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as i32);
    if per_second <= 0 {
        return None;
    }
    boot_seconds.checked_mul(1000)?.checked_add(ticks.checked_mul(1000)? / per_second)
}

/// 이 밖의 OS는 읽지 않는다(주인일 수 있는 것으로 본다)
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn process_start_ms(_pid: i32) -> Option<i64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now_ms() -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
    }

    #[test]
    fn 살아_있지_않으면_주인이_아니고_저장_뒤에_시작한_프로세스도_주인이_아니다() {
        assert!(!owner_may_hold(false, None, None));
        assert!(!owner_may_hold(false, Some(0), Some(10)));
        // 저장 뒤 여유를 넘겨 시작: 다시 쓰인 pid
        assert!(!owner_may_hold(true, Some(10_000 + START_MARGIN_MS + 1), Some(10_000)));
        // 저장 앞이나 여유 안에 시작: 주인일 수 있다
        assert!(owner_may_hold(true, Some(9_000), Some(10_000)));
        assert!(owner_may_hold(true, Some(10_000 + START_MARGIN_MS), Some(10_000)));
        // 하나라도 읽지 못하면 주인일 수 있다(건너뛰는 쪽)
        assert!(owner_may_hold(true, None, Some(10_000)));
        assert!(owner_may_hold(true, Some(i64::MAX), None));
        assert!(owner_may_hold(true, Some(i64::MAX), Some(i64::MAX)));
    }

    #[test]
    fn 이_기계의_시작_시각을_읽는다() {
        let me = process_start_ms(std::process::id() as i32).expect("자기 프로세스의 시작 시각");
        assert!(me <= now_ms() + 1_000, "{me}");
        let before = now_ms();
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let started = process_start_ms(child.id() as i32).expect("자식의 시작 시각");
        child.kill().unwrap();
        child.wait().unwrap();
        // 리눅스는 btime이 초 단위라 1초쯤 어긋날 수 있다
        assert!(started >= before - 1_500 && started <= now_ms() + 1_500, "before={before} started={started}");
        assert_eq!(process_start_ms(0), None);
        assert_eq!(process_start_ms(-5), None);
    }

    #[test]
    fn 저장_뒤에_시작한_살아_있는_프로세스의_pid는_주인으로_보지_않는다() {
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let pid = f64::from(child.id());
        let old = "2026-01-01T00:00:00.000Z";
        assert!(!owner_may_hold_now(pid, true, Some(old)), "저장 뒤에 시작한 프로세스를 주인으로 봤다");
        // 저장 시각이 지금보다 뒤면(그 뒤에 저장했다면) 주인일 수 있다
        assert!(owner_may_hold_now(pid, true, Some("2999-01-01T00:00:00.000Z")));
        // 저장 시각을 읽지 못하면 주인일 수 있다
        assert!(owner_may_hold_now(pid, true, Some("2026-01-01")));
        assert!(owner_may_hold_now(pid, true, None));
        // 범위 밖 pid는 시작 시각을 읽지 않는다(살아 있다고 받은 값 그대로)
        for odd in [0.0, -1.0, f64::NAN, 1e30] {
            assert!(owner_may_hold_now(odd, true, Some(old)), "{odd}");
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
