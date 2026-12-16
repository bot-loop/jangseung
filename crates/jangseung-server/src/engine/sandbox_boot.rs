//! 만든 샌드박스를 켠다(`LocalDockerSandbox.start`, `packages/sandbox/src/docker/compose-provider.ts`, ADR-264, #1544).
//! 어디에도 잇지 않았다: 세션 표·저장 파일·이벤트 기록·라우트를 건드리지 않고, 값(서비스 상태·부팅 네트워크)은 콜백(`sink`)으로만 내보낸다.
//!
//! 순서(Node와 같다): 서비스 상태 알림(선택에서 빠진 managed는 `off`) → `compose build <선택 서비스>`(선택이 비면 부르지 않는다) → 포트 충돌 재시도가 있는 `up`
//! (만들기 `--no-start` → 확인 → 시작 → 확인) → 서비스별 준비 확인(동시에, 일시 오류로 죽었으면 한 번만 `--force-recreate`, 하나가 실패하면 나머지 중단)
//! → 준비된 서비스의 프로세스 기준선 → `stats`로 부팅 네트워크(실패해도 계속). 판정과 docker 순서는 `jangseung_io`·`jangseung_guard`의 같은 함수를 부른다(Node가 napi로 부르는 것과 같다).
//! 이 파일이 새로 한 것: 거름, 순서 엮기, 결과를 Node의 `SandboxError`와 같은 글로 바꾸기, 서비스 동시 확인과 "하나가 실패하면 나머지 중단", 취소.
//!
//! **실패하거나 취소돼도 이 모듈은 샌드박스를 내리지 않는다**(Node와 같다). 컨테이너를 지우는 것은 호출자의 몫이다(`destroy_created`).
//! 예외 하나: compose 파일이 계속 바뀌어 `.git` 보호를 확정하지 못하면 `up_with_git_mask`가 `compose down`을 부른다(Node도 같다. 이 갈래를 도는 벡터는 없다).
//! 막는 쪽/여는 쪽: 켜기 전 거름(`screen_project`)은 **닫는 쪽**이다. 모양을 모르면(필드가 없거나 타입이 다르면) 거른다. 나머지는 결과를 그대로 전하는 쪽이다(막는 판정은 확인 단계에 있다).
//!
//! 버려지면: 이 Future가 버려지면 안의 Future가 모두 버려지고, 띄운 docker 자식은 `kill_on_drop`으로 죽는다. 이미 끝난 호출(`up`으로 만든 컨테이너 등)과 작업 폴더는 그대로 남는다.
//! 그때 `created`의 포트·마스크는 override 파일과 어긋났을 수 있어, 그 `created`로는 다시 켜지 않는다(`boot_in_flight`, 모름으로 닫는다).
//! 패닉하면: 서비스별 확인 안에서 난 패닉(알림을 받는 쪽 포함)은 잡아 그 서비스의 실패로 다루고 나머지를 멈춘다. 그 밖의 자리(시작 알림)의 패닉은 호출자에게 올라간다.
//! 취소되면: `Cancel`이 깨면 진행 중인 docker 자식을 죽이고 `Cancelled`(또는 Node처럼 그 단계의 실패 글)로 돌려준다. 만든 컨테이너는 남는다.
//!
//! Node와 다른 것(ADR-264): 알림을 받는 쪽이 없어도 `stats`를 부른다(Node는 `onBootNetwork`가 없으면 부르지 않는다). 취소 사유는 기본 하나뿐이다.
//! 서비스 하나가 실패하면 나머지 서비스의 확인이 멈출 때까지 기다린 뒤 돌려준다(Node는 첫 실패를 바로 돌려주고 나머지는 뒤에서 멈춘다. 돌려주는 값은 같다).
//! docker 환경은 만들 때 정한 것을 쓴다(Node는 호출마다 프로세스 환경에서 다시 만든다). 이미 취소된 채로 시작하면 docker를 한 번도 부르지 않는다(Node는 build 자식을 띄웠다 죽일 수 있다).

use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::task::{Context, Poll};

use jangseung_guard::compose_args::{compose_command_args, compose_failure_message, compose_up_remove_orphans_args, managed_service_required_message, readiness_stopped_message, sandbox_build_args, service_recreate_args};
use jangseung_guard::compose_helpers::{describe_docker_failure, sandbox_build_no_cache};
use jangseung_guard::compose_override::compose_up_args;
use std::time::Duration;

use jangseung_guard::edge_config::{edge_port_for, EDGE_SERVICE, EGRESS_NETWORK, SANDBOX_NETWORK};
use jangseung_guard::git_mask::AssetCopy;
use jangseung_guard::js;
use jangseung_guard::js_json::{self, JsValue};
use jangseung_guard::secrets::Redactor;
use jangseung_guard::stray_processes::ScannedProcess;
use jangseung_guard::usage::boot_network_from_usage;
use jangseung_io::container_verify::{Cancel, FailureKind, VerifyFailure};
use jangseung_io::port_retry::{up_with_port_retry, RetryInput, RetryOutcome};
use jangseung_io::process::run_command;
use jangseung_io::readiness_io::{await_ready_once, scan_processes, AwaitOutcome, ReadyCheck, ReadyInput, ScanInput, ScanOutcome};
use jangseung_io::snapshot_io::{read_stats, StatsInput, StatsOutcome};
use jangseung_io::stream_exec::ExecOutput;
use jangseung_io::up_loop::{up_with_git_mask, ComposeRef, DepsProblem, LoadProblem, Phase, UpInput, UpOutcome, WriteProblem};
use tokio::sync::Mutex;

use super::sandbox_create::{error as sandbox_error, load_problem_error, override_input, CreatedSandbox, SandboxConfig};

/// `STUDIO_CALLER`(`@jangseung/spec`)
const STUDIO_CALLER: &str = "studio";
const SERVICE_LABEL: &str = "com.docker.compose.service";
/// 포트 충돌 재시도의 시도 횟수(`PORT_RETRY_ATTEMPTS`)
const PORT_RETRY_ATTEMPTS: u32 = 3;
/// 컨테이너를 지우지 못했을 때 정책·마스크 실패 글에 덧붙는 말
const REMOVAL_FAILED: &str = " 그 컨테이너를 지우지 못했습니다 — 아직 돌고 있을 수 있습니다";
/// 서비스 안에서 PID 1과 세션이 다른 프로세스를 찾는 스크립트(`PROCESS_SCAN_SCRIPT`, `packages/sandbox/src/docker/stray-processes.ts`). 호출 열 벡터가 같은 글인지 견준다
pub(super) const PROCESS_SCAN_SCRIPT: &str = r#"proc=${SCAN_PROC:-/proc}; self=${SCAN_SELF:-$$}
field() { sed 's/^.*) //' "$1" 2>/dev/null | cut -d' ' -f"$2"; }
root=$(field "$proc/1/stat" 4); [ -n "$root" ] || { echo "$proc/1/stat를 읽지 못했습니다" >&2; exit 3; }
mine=$(field "$proc/$self/stat" 4)
for d in "$proc"/[0-9]*; do
  line=$(sed 's/^.*) //' "$d/stat" 2>/dev/null) || continue
  set -- $line
  [ -n "$4" ] || continue
  [ "$1" = Z ] && continue
  [ "$4" = "$root" ] && continue
  [ -n "$mine" ] && [ "$4" = "$mine" ] && continue
  start=$(echo "$line" | cut -d' ' -f20)
  echo "${d##*/} $start $(tr '\0' ' ' < "$d/cmdline" 2>/dev/null | cut -c1-200)"
done"#;

// ── 값 ───────────────────────────────────────────────────────────────────

/// 서비스 선택(`StartOptions.services`). 없으면 모든 서비스
#[derive(Debug, Clone, Default)]
pub struct BootRequest {
    pub services: Option<Vec<String>>,
}

/// 서비스 준비 정책의 덮어쓰기(`LocalDockerProviderOptions.readiness`). 서비스의 `ready.timeoutSeconds`가 우선한다
#[derive(Debug, Clone, Default)]
pub struct ReadinessOverride {
    pub success_threshold: Option<f64>,
    pub timeout_ms: Option<f64>,
    pub interval_ms: Option<f64>,
}

/// 켜기의 시간·간격(Node의 기본값과 같다. 시험이 줄인다)
#[derive(Debug, Clone)]
pub struct BootOptions {
    /// 의존 서비스가 준비됐는지 다시 확인하는 간격(`dependencyPollMs`)
    pub dependency_poll_ms: u64,
    /// 의존 서비스를 기다리는 상한(`DEPENDENCY_WAIT_MS`)
    pub dependency_wait_ms: u64,
    /// 사용량 조회 전체의 상한(`statsTimeoutMs`)
    pub stats_timeout_ms: f64,
    /// ready 뒤 사용량 읽기 주기(`USAGE_INTERVAL_MS`, ADR-272)
    pub usage_interval: Duration,
    /// ready 뒤 파일 감시가 작업 폴더를 훑는 주기(ADR-346)
    pub file_poll: Duration,
    /// 파일 감시가 변경을 묶는 시간(`debounceMs`, ADR-346)
    pub file_debounce: Duration,
    pub readiness: ReadinessOverride,
}

impl Default for BootOptions {
    fn default() -> Self {
        Self { dependency_poll_ms: 500, dependency_wait_ms: 300_000, stats_timeout_ms: 15_000.0, usage_interval: super::watch_run::USAGE_INTERVAL, file_poll: super::file_watch::FILE_POLL, file_debounce: super::file_watch::FILE_DEBOUNCE, readiness: ReadinessOverride::default() }
    }
}

/// 서비스 상태(`ServiceStatusEvent.phase`)
#[derive(Debug, Clone, PartialEq)]
pub enum ServicePhase {
    Starting,
    /// 확인 한 번의 결과(`ProbeResult`의 JSON)
    Probing { probe_json: String },
    Ready { container_port: f64, url: String },
    Failed { reason: String },
    /// 선택에서 빠졌다. 실패가 아니다
    Off,
}

/// 켜는 동안 값으로만 내보내는 알림
#[derive(Debug, Clone, PartialEq)]
pub enum BootEvent {
    Status { service: String, phase: ServicePhase },
    /// 일시 오류로 죽어 한 번 다시 만들 때(`onTransientRetry`)
    TransientRetry { service: String, reason: String },
    /// `[{service, rxBytes, txBytes}]`의 JSON(`onBootNetwork`)
    BootNetwork { json: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    pub service: String,
    pub container_port: f64,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct BootSuccess {
    pub endpoints: Vec<Endpoint>,
    /// 준비된 서비스마다 그때 떠 있던 프로세스. 읽지 못한 서비스는 `None`이다: 호출자는 그 서비스의 옛 기준선을 지워야 한다(Node의 `#recordProcessBaseline`이 지운다).
    /// 남겨 두면 그 사이 생긴 프로세스가 아는 것으로 통과한다
    pub baselines: Vec<(String, Option<Vec<ScannedProcess>>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootErrorKind {
    /// 이 조각이 Node와 같게 한다고 확신할 수 없는 모양이라 시작하지 않았다(docker를 부르지 않았다)
    Unsupported,
    Failed,
    /// 취소됐다(Node의 `AbortError`)
    Cancelled,
}

/// 켜기 실패. `message`·`platform`은 Node의 `SandboxError`(`error.message`·`error.platform`)와 같다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootError {
    pub kind: BootErrorKind,
    pub message: String,
    pub platform: bool,
}

fn failure(message: impl Into<String>, detail: Option<&str>, platform: bool) -> BootError {
    let e = sandbox_error(message, detail, platform);
    BootError { kind: BootErrorKind::Failed, message: e.message, platform: e.platform }
}

/// `new Error(message)`: 플랫폼 표시가 없다
fn plain(message: impl Into<String>) -> BootError {
    BootError { kind: BootErrorKind::Failed, message: message.into(), platform: false }
}

/// 이미 취소된 신호를 던질 때(`signal.throwIfAborted()`)의 `DOMException`
fn aborted_signal() -> BootError {
    BootError { kind: BootErrorKind::Cancelled, message: "This operation was aborted".to_owned(), platform: false }
}

/// 쉬는 중에 취소됐을 때 `timers/promises`의 `sleep`이 던지는 `AbortError`
fn aborted_sleep() -> BootError {
    BootError { kind: BootErrorKind::Cancelled, message: "The operation was aborted".to_owned(), platform: false }
}

// ── 도커에 닿지 못한 글 ──────────────────────────────────────────────────

/// `isDockerUnreachable`: /Cannot connect to the Docker daemon|error during connect|docker daemon is not running|dial unix [^\n]*docker\.sock[^\n]*(no such file|connection refused)/i
/// (JS의 `i`는 ASCII만 접는다. `[^\n]`는 줄 안만 본다)
pub fn is_docker_unreachable(stderr: &str) -> bool {
    let text = stderr.to_ascii_lowercase();
    if ["cannot connect to the docker daemon", "error during connect", "docker daemon is not running"].iter().any(|needle| text.contains(needle)) {
        return true;
    }
    text.split('\n').any(|line| {
        let Some(dial) = line.find("dial unix ") else { return false };
        let after_dial = &line[dial + "dial unix ".len()..];
        let Some(sock) = after_dial.find("docker.sock") else { return false };
        let rest = &after_dial[sock + "docker.sock".len()..];
        rest.contains("no such file") || rest.contains("connection refused")
    })
}

// ── 켜기 전 거름 ─────────────────────────────────────────────────────────

fn array(value: Option<&JsValue>) -> Option<&[JsValue]> {
    match value {
        Some(JsValue::Arr(items)) => Some(items),
        _ => None,
    }
}

/// `[이름, 값]` 쌍의 목록을 읽는다. 모양이 다르면 `None`
fn pairs(value: Option<&JsValue>) -> Option<Vec<(&str, &JsValue)>> {
    array(value)?
        .iter()
        .map(|item| match item {
            JsValue::Arr(parts) if parts.len() == 2 => Some((parts[0].as_str()?, &parts[1])),
            _ => None,
        })
        .collect()
}

/// 계약(contract)을 선언한 managed 서비스의 이름(사용자 결정 F1, #1300). `Err`는 모양을 읽을 수 없다는 뜻이다. **막는 쪽**(만들기·켜기 거름이 쓴다)이라 넓게 잡는다.
///
/// Node가 계약 기준을 잡는 조건은 `Boolean(service.contract)`(`packages/agent/src/verify.ts`의 `hasContract`, 같은 파일의 `captureBaselines`가 `spec.contract.extract`를 가져온다)이다.
/// 스키마는 `contract`를 `{ extract, propertyChecks? }` 객체로만 받으므로 읽은 프로젝트에서 값이 거짓인 경우는 없지만, 여기서는 값이 무엇이든(`null`·빈 객체·거짓 값 포함) **키가 있으면** 선언으로 센다.
/// 두 곳을 본다: 읽은 프로젝트의 `managed`(Node가 읽는 곳), 원문 `spec.services`(`source`가 `external`이 아닌 서비스, 모르는 `source`도 센다). 어느 한 곳이라도 있으면 선언이다.
/// 외부 서비스(`source: external`)의 `contract.url`은 Node의 게이트가 읽지 않으므로(기준을 잡지 않는다) 세지 않는다
pub(super) fn contract_declaring_services(project: &JsValue) -> Result<Vec<String>, ()> {
    let mut names: Vec<String> = Vec::new();
    for (name, service) in pairs(project.prop("managed")).ok_or(())? {
        if !matches!(service, JsValue::Obj(_)) {
            return Err(());
        }
        if service.prop("contract").is_some() {
            names.push(name.to_owned());
        }
    }
    // 원문 `spec.services`는 읽은 프로젝트에 늘 있다. 없으면 `managed`만 본다(합성한 값). 있는데 객체가 아니면 모른다
    match project.prop("spec").and_then(|spec| spec.prop("services")) {
        None => {}
        Some(JsValue::Obj(services)) => {
            for (name, service) in services.entries() {
                if !matches!(service, JsValue::Obj(_)) {
                    return Err(());
                }
                if service.prop("source").and_then(JsValue::as_str) != Some("external") && service.prop("contract").is_some() && !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        Some(_) => return Err(()),
    }
    Ok(names)
}

/// 외부 API(`source: external`)를 선언한 서비스의 이름(사용자 결정 ①, #1300 H7b). `Err`는 모양을 읽을 수 없다는 뜻이다. **막는 쪽**(켜기 거름)이라 넓게 잡는다.
/// 두 곳을 본다: 읽은 프로젝트의 `external`(Node의 `call_external_api`가 읽는 곳), 원문 `spec.services`에서 `source`가 `external`인 서비스. 어느 한 곳이라도 있으면 선언이다.
/// 이 엔진은 `call_external_api`를 옮기지 않으므로(정책 프록시를 거치는 호출이 없다) 도구 목록에도 올리지 않고, 외부 API가 있는 프로젝트는 켜지 않는다
pub(super) fn external_declaring_services(project: &JsValue) -> Result<Vec<String>, ()> {
    let mut names: Vec<String> = Vec::new();
    match project.prop("external") {
        None | Some(JsValue::Null) => {}
        Some(JsValue::Arr(entries)) => {
            for entry in entries {
                let JsValue::Arr(pair) = entry else { return Err(()) };
                let Some(JsValue::Str(name)) = pair.first() else { return Err(()) };
                names.push(name.clone());
            }
        }
        Some(_) => return Err(()),
    }
    match project.prop("spec").and_then(|spec| spec.prop("services")) {
        None => {}
        Some(JsValue::Obj(services)) => {
            for (name, service) in services.entries() {
                if !matches!(service, JsValue::Obj(_)) {
                    return Err(());
                }
                if service.prop("source").and_then(JsValue::as_str) == Some("external") && !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        Some(_) => return Err(()),
    }
    Ok(names)
}

/// 이 조각이 Node와 같게 켠다고 확신할 수 없는 모양이면 까닭을 돌려준다(부작용 없음, docker를 부르지 않는다). 모르는 입력은 닫는 쪽이다.
/// 닫는 모양: 스냅샷을 쓰는 서비스, 공유 볼륨, `databases` 선언, 시크릿 선언, 평가 자산 선언, 계약(contract) 선언, 외부 API(external) 선언, 모양을 읽을 수 없는 프로젝트 값, 프로젝트에 없는 서비스를 고른 요청
pub fn screen_project(project: &JsValue, request: &BootRequest) -> Result<(), Vec<String>> {
    let mut reasons: Vec<String> = Vec::new();
    if !matches!(project, JsValue::Obj(_)) {
        return Err(vec!["프로젝트 값의 모양을 알 수 없습니다".to_owned()]);
    }
    match pairs(project.prop("managed")) {
        None => reasons.push("managed 서비스 목록의 모양을 알 수 없습니다".to_owned()),
        Some(list) => {
            for (name, service) in list {
                if !matches!(service.prop("port"), Some(JsValue::Num(_))) {
                    reasons.push(format!("서비스 {name}의 포트를 읽을 수 없습니다"));
                }
                match service.prop("snapshots") {
                    None | Some(JsValue::Null) => {}
                    Some(JsValue::Arr(items)) if items.is_empty() => {}
                    Some(_) => reasons.push(format!("서비스 {name}가 의존성 스냅샷을 씁니다")),
                }
                match service.prop("ready") {
                    None | Some(JsValue::Null) => {}
                    Some(ready @ JsValue::Obj(_)) => {
                        if ready.prop("path").and_then(JsValue::as_str).is_none() {
                            reasons.push(format!("서비스 {name}의 준비 확인 경로를 읽을 수 없습니다"));
                        }
                    }
                    Some(_) => reasons.push(format!("서비스 {name}의 준비 확인 모양을 알 수 없습니다")),
                }
            }
        }
    }
    match contract_declaring_services(project) {
        Ok(names) if names.is_empty() => {}
        Ok(names) => reasons.push(format!("계약(contract)을 선언한 서비스가 있습니다: {}", names.join(", "))),
        Err(()) => reasons.push("계약(contract) 선언의 모양을 알 수 없습니다".to_owned()),
    }
    match external_declaring_services(project) {
        Ok(names) if names.is_empty() => {}
        Ok(names) => reasons.push(format!("외부 API(external)를 선언한 서비스가 있습니다: {}", names.join(", "))),
        Err(()) => reasons.push("외부 API(external) 선언의 모양을 알 수 없습니다".to_owned()),
    }
    let compose_services: Option<Vec<&str>> = array(project.prop("composeServices")).and_then(|items| items.iter().map(JsValue::as_str).collect());
    if compose_services.is_none() {
        reasons.push("compose 서비스 목록의 모양을 알 수 없습니다".to_owned());
    }
    // 목록이 있어야 하고 비어 있어야 한다. 없거나 배열이 아니면 모르는 것이다
    for (key, what) in [("sharedVolumes", "공유 볼륨"), ("databases", "databases 선언"), ("secrets", "시크릿 선언")] {
        match array(project.prop(key)) {
            Some(items) if items.is_empty() => {}
            Some(_) => reasons.push(format!("{what}이 있는 프로젝트입니다")),
            None => reasons.push(format!("{what} 목록의 모양을 알 수 없습니다")),
        }
    }
    let spec = project.prop("spec");
    if !matches!(spec, Some(JsValue::Obj(_))) {
        reasons.push("studio.yaml 값의 모양을 알 수 없습니다".to_owned());
    }
    match spec.and_then(|spec| spec.prop("databases")) {
        None | Some(JsValue::Null) => {}
        Some(JsValue::Obj(object)) if object.entries().is_empty() => {}
        Some(_) => reasons.push("studio.yaml에 databases 선언이 있습니다".to_owned()),
    }
    match spec.and_then(|spec| spec.prop("workflow")).and_then(|workflow| workflow.prop("evaluationAssets")) {
        None | Some(JsValue::Null) => {}
        Some(JsValue::Arr(items)) if items.is_empty() => {}
        Some(_) => reasons.push("평가 자산 선언이 있는 프로젝트입니다".to_owned()),
    }
    match project.prop("publicUrlRefs") {
        None | Some(JsValue::Null) => {}
        Some(JsValue::Arr(items)) => {
            if items.iter().any(|item| item.prop("targetService").and_then(JsValue::as_str).is_none()) {
                reasons.push("공개 주소 참조의 모양을 알 수 없습니다".to_owned());
            }
        }
        Some(_) => reasons.push("공개 주소 참조의 모양을 알 수 없습니다".to_owned()),
    }
    if let (Some(selected), Some(known)) = (&request.services, &compose_services) {
        for name in selected {
            if !known.contains(&name.as_str()) {
                reasons.push(format!("프로젝트에 없는 서비스를 골랐습니다: {name}"));
            }
            // 고른 이름은 docker 인자로 그대로 간다. 옵션처럼 읽힐 이름(`--push`)은 닫는다
            if !plain_service_name(name) {
                reasons.push("docker 인자로 넘길 수 없는 서비스 이름을 골랐습니다".to_owned());
            }
        }
    }
    if reasons.is_empty() {
        Ok(())
    } else {
        Err(reasons)
    }
}

/// `^[A-Za-z0-9][A-Za-z0-9._-]*$`
fn plain_service_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphanumeric()) && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn unsupported(reasons: &[String]) -> BootError {
    BootError { kind: BootErrorKind::Unsupported, message: format!("이 프로젝트는 Rust 엔진이 아직 켜지 못합니다: {}", reasons.join("; ")), platform: false }
}

// ── 프로젝트에서 읽는 값 ─────────────────────────────────────────────────

struct ServiceInfo {
    name: String,
    port: f64,
    ready: Option<ReadyInfo>,
}

struct ReadyInfo {
    path: String,
    expect_status: f64,
    timeout_seconds: Option<f64>,
}

/// managed 서비스 이름(`project.managed`의 키). 사용량 읽기가 쓴다
pub(super) fn managed_names(project: &JsValue) -> Vec<String> {
    services_of(project).into_iter().map(|service| service.name).collect()
}

fn services_of(project: &JsValue) -> Vec<ServiceInfo> {
    pairs(project.prop("managed"))
        .unwrap_or_default()
        .into_iter()
        .map(|(name, service)| ServiceInfo {
            name: name.to_owned(),
            port: match service.prop("port") {
                Some(JsValue::Num(port)) => *port,
                _ => 0.0,
            },
            ready: match service.prop("ready") {
                Some(ready @ JsValue::Obj(_)) => Some(ReadyInfo {
                    path: ready.prop("path").and_then(JsValue::as_str).unwrap_or("").to_owned(),
                    // `service.ready?.expectStatus ?? 0`
                    expect_status: match ready.prop("expectStatus") {
                        Some(JsValue::Num(status)) => *status,
                        _ => 0.0,
                    },
                    // `timeoutSeconds ? … : …`: 0은 없는 것과 같다
                    timeout_seconds: match ready.prop("timeoutSeconds") {
                        Some(JsValue::Num(seconds)) if *seconds != 0.0 && !seconds.is_nan() => Some(*seconds),
                        _ => None,
                    },
                }),
                _ => None,
            },
        })
        .collect()
}

/// `[...new Set(project.publicUrlRefs.map((ref) => ref.targetService))]`
fn public_url_targets(project: &JsValue) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    for item in array(project.prop("publicUrlRefs")).unwrap_or(&[]) {
        if let Some(target) = item.prop("targetService").and_then(JsValue::as_str) {
            if !targets.iter().any(|seen| seen == target) {
                targets.push(target.to_owned());
            }
        }
    }
    targets
}

// ── 결과를 Node의 오류로 ─────────────────────────────────────────────────

/// `#composeFailure`: 도커에 닿지 못한 것이 분명할 때만 플랫폼 쪽으로 표시한다
fn compose_failure(command: &str, stderr: &str, id: &str) -> BootError {
    failure(compose_failure_message(command, id), Some(&describe_docker_failure(stderr)), is_docker_unreachable(stderr))
}

fn verify_error(failed: &VerifyFailure, id: &str, phase: Phase) -> BootError {
    let stderr = failed.stderr.clone().unwrap_or_default();
    let detail = failed.detail.as_deref();
    let left = if failed.removal_failed { REMOVAL_FAILED } else { "" };
    let created = phase == Phase::Created;
    match failed.kind {
        FailureKind::ListFailed => failure(format!("컨테이너 목록을 확인하지 못했습니다 ({id})"), Some(&stderr), true),
        FailureKind::NoContainers => failure(format!("컨테이너가 보이지 않아 .git 보호를 확인하지 못했습니다 ({id})"), None, true),
        FailureKind::InspectFailed => failure(format!("컨테이너 마운트를 확인하지 못했습니다 ({id})"), Some(&stderr), true),
        FailureKind::InspectUnparsed => failure(format!("컨테이너 마운트(docker inspect)를 해석하지 못했습니다 ({id})"), None, true),
        FailureKind::InspectPartial => failure(format!("컨테이너 마운트를 일부만 확인했습니다 ({id})"), None, true),
        FailureKind::VolumeFailed => failure(format!("볼륨 정보를 확인하지 못했습니다 ({id})"), Some(&stderr), true),
        FailureKind::VolumeUnparsed => failure(format!("볼륨 정보(docker volume inspect)를 해석하지 못했습니다 ({id})"), None, true),
        FailureKind::VolumePartial => failure(format!("볼륨 정보를 일부만 확인했습니다 ({id})"), detail, true),
        // 에이전트가 고친 compose 파일이 원인이므로 플랫폼 실패로 표시하지 않는다
        FailureKind::Policy => {
            let head = if created { format!("컨테이너에 샌드박스 격리를 벗어나는 설정이 있어 시작하지 않았습니다 ({id}){left}") } else { format!("컨테이너에 샌드박스 격리를 벗어나는 설정이 있어 내렸습니다 ({id}){left}") };
            failure(head, detail, false)
        }
        FailureKind::Mask => {
            let head = if created { format!("컨테이너에 .git 읽기 전용 마운트가 빠져 시작하지 않았습니다 ({id}){left}") } else { format!("컨테이너에 .git 읽기 전용 마운트가 빠져 내렸습니다 ({id}){left}") };
            failure(head, detail, true)
        }
    }
}

fn override_error(problem: WriteProblem) -> BootError {
    match problem {
        // 만들지 못한 것(입력의 모양)은 예전처럼 `buildOverride`가 던지던 오류 그대로
        WriteProblem::Build(message) => plain(message),
        WriteProblem::Write(message) => failure("compose override 파일을 쓰지 못했습니다", Some(&message), true),
    }
}

fn load_error(problem: LoadProblem) -> BootError {
    // 시크릿이 없는 켜기이므로 가리는 값이 없다
    let e = load_problem_error(problem, &Redactor::new(Vec::new()));
    BootError { kind: BootErrorKind::Failed, message: e.message, platform: e.platform }
}

// ── 취소·동시 실행 ───────────────────────────────────────────────────────

/// 준비 확인을 멈춘 이유(`AbortSignal.any([options.signal, giveUp.signal])`의 `reason`)
#[derive(Debug, Clone)]
enum AbortReason {
    User,
    /// 첫 실패의 오류가 신호의 이유다(`giveUp.abort(error)`)
    GiveUp(BootError),
}

/// 어느 신호를 보는가: 사용자의 취소만(`options.signal`), 또는 사용자의 취소와 "하나가 실패해 멈춤"을 합친 것
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Main,
    Ready,
}

/// 패닉을 잡아 값으로 돌려주는 Future(한 번 패닉하면 다시 부르지 않는다)
pub(super) struct Guarded<F>(pub(super) Pin<Box<F>>);

impl<F: Future> Future for Guarded<F> {
    type Output = Result<F::Output, String>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match catch_unwind(AssertUnwindSafe(|| self.0.as_mut().poll(cx))) {
            Ok(Poll::Ready(value)) => Poll::Ready(Ok(value)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(payload) => Poll::Ready(Err(payload.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| payload.downcast_ref::<String>().cloned()).unwrap_or_else(|| "알 수 없는 패닉".to_owned()))),
        }
    }
}

type Task<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 모두 끝날 때까지 한 작업에서 번갈아 돌린다(작업을 따로 띄우지 않으므로 호출이 버려지면 모두 버려진다). 결과는 넘긴 순서다
async fn join_all<T>(tasks: Vec<Task<'_, T>>) -> Vec<T> {
    let mut slots: Vec<Option<Task<'_, T>>> = tasks.into_iter().map(Some).collect();
    let mut results: Vec<Option<T>> = slots.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (slot, result) in slots.iter_mut().zip(results.iter_mut()) {
            if let Some(task) = slot {
                match task.as_mut().poll(cx) {
                    Poll::Ready(value) => {
                        *result = Some(value);
                        *slot = None;
                    }
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    results.into_iter().map(|r| r.expect("끝난 작업은 값이 있다")).collect()
}

/// 켜는 동안 모두가 읽는 것. 서비스별 확인이 한 작업 안에서 번갈아 돌므로 빌려 쓴다
struct Run<'a> {
    config: &'a SandboxConfig,
    project: &'a JsValue,
    id: String,
    services: Vec<ServiceInfo>,
    options: &'a BootOptions,
    sink: &'a (dyn Fn(BootEvent) + Send + Sync),
    /// 사용자의 취소(`options.signal`)
    user: &'a Cancel,
    /// 사용자의 취소와 "하나가 실패해 멈춤"을 합친 신호(`signal`)
    inner: Cancel,
    reason: std::sync::Mutex<Option<AbortReason>>,
    failed_first: std::sync::Mutex<Option<String>>,
    /// `Promise.all`이 돌려줄 오류: 먼저 실패한 쪽
    first_error: std::sync::Mutex<Option<BootError>>,
    /// `#upQueue`: up은 한 번에 하나만 돈다. 안의 값은 override에 마지막으로 쓴 마스크와 배정한 포트(`#gitMask`·`#hostPorts`)
    up_state: Mutex<UpState>,
    compose: ComposeRef,
    override_path: String,
    assets: Vec<AssetCopy>,
}

struct UpState {
    mask: jangseung_guard::up_loop::Mask,
    host_ports: Vec<(String, u16)>,
}

impl<'a> Run<'a> {
    fn emit(&self, event: BootEvent) {
        (self.sink)(event);
    }

    /// `onStatus` 껍데기: 멈춘 서비스는 자기 문제로 실패한 것이 아니므로 원인 서비스를 알려 준다
    fn status(&self, service: &str, phase: ServicePhase) {
        let phase = match phase {
            ServicePhase::Failed { reason } => {
                let first = self.failed_first.lock().unwrap().clone();
                match first {
                    Some(first) if first != service && !self.user.is_cancelled() => ServicePhase::Failed { reason: readiness_stopped_message(&first) },
                    _ => ServicePhase::Failed { reason },
                }
            }
            other => other,
        };
        self.emit(BootEvent::Status { service: service.to_owned(), phase });
    }

    fn cancel_of(&self, scope: Scope) -> &Cancel {
        match scope {
            Scope::Main => self.user,
            Scope::Ready => &self.inner,
        }
    }

    /// `signal?.throwIfAborted()`: 취소됐으면 던질 오류
    fn throw_if_aborted(&self, scope: Scope) -> Option<BootError> {
        if !self.cancel_of(scope).is_cancelled() {
            return None;
        }
        Some(match (scope, self.reason.lock().unwrap().clone()) {
            (Scope::Ready, Some(AbortReason::GiveUp(error))) => error,
            _ => aborted_signal(),
        })
    }

    /// 실패한 서비스가 나머지 확인을 멈추게 한다(`failedFirst ??= name; giveUp.abort(error)`)
    fn give_up(&self, name: &str, error: &BootError) {
        self.failed_first.lock().unwrap().get_or_insert_with(|| name.to_owned());
        self.first_error.lock().unwrap().get_or_insert_with(|| error.clone());
        self.reason.lock().unwrap().get_or_insert(AbortReason::GiveUp(error.clone()));
        self.inner.cancel();
    }

    /// 사용자의 취소를 합친 신호로 옮긴다
    fn forward_user_cancel(&self) {
        self.reason.lock().unwrap().get_or_insert(AbortReason::User);
        self.inner.cancel();
    }

    fn compose_args(&self, rest: &[String]) -> Vec<String> {
        compose_command_args(&self.id, &self.compose.project_root, &self.compose.compose_path, &self.override_path, rest)
    }

    /// `#docker`: 이미 취소됐으면 부르지 않고 던진다. 부르는 동안 취소되면 자식을 죽이고 부분 출력과 종료 코드 1을 돌려준다
    async fn docker(&self, args: &[String], scope: Scope) -> Result<ExecOutput, BootError> {
        if let Some(error) = self.throw_if_aborted(scope) {
            return Err(error);
        }
        let cancel = self.cancel_of(scope);
        Ok(run_command(&self.compose.docker_bin, args, None, self.compose.env.as_deref(), None, cancel.cancelled()).await)
    }

    /// `#composeOrThrow`: `up`은 줄(`up_state`)을 지난다
    async fn compose_or_throw(&self, rest: &[String], scope: Scope) -> Result<ExecOutput, BootError> {
        let result = if rest.first().map(String::as_str) == Some("up") { self.up_once(rest, scope).await? } else { self.docker(&self.compose_args(rest), scope).await? };
        if result.exit_code != 0 {
            return Err(compose_failure(rest.first().map(String::as_str).unwrap_or(""), &result.stderr, &self.id));
        }
        Ok(result)
    }

    fn up_input(&self, state: &UpState, args: Vec<String>) -> UpInput {
        UpInput {
            compose: self.compose.clone(),
            cwd: self.config.process_cwd().to_owned(),
            override_path: self.override_path.clone(),
            override_input: override_input(self.project, &self.id, self.config.edge_script(), &state.host_ports),
            mask: state.mask.clone(),
            assets: self.assets.clone(),
            args,
            sandbox_network: SANDBOX_NETWORK.to_owned(),
            egress_network: EGRESS_NETWORK.to_owned(),
            edge_service: EDGE_SERVICE.to_owned(),
            studio_caller: STUDIO_CALLER.to_owned(),
            service_label: SERVICE_LABEL.to_owned(),
            poll_ms: self.options.dependency_poll_ms,
            wait_ms: self.options.dependency_wait_ms,
        }
    }

    /// `#upWithGitMask`: 만들기 → 확인 → 시작 → 확인. 결과를 `ExecResult`로(compose의 실패 결과 포함), 확인하지 못했거나 위반이 있으면 던진다
    async fn up_once(&self, args: &[String], scope: Scope) -> Result<ExecOutput, BootError> {
        let mut state = self.up_state.lock().await;
        // 이미 취소됐으면 아무것도 부르지 않는다
        if let Some(error) = self.throw_if_aborted(scope) {
            return Err(error);
        }
        let input = self.up_input(&state, args.to_vec());
        let result = up_with_git_mask(&input, self.cancel_of(scope)).await;
        // 쓴 마스크는 실패해도 받는다(상태가 파일과 어긋나지 않게)
        state.mask = result.mask;
        self.up_result_to_exec(result.outcome, scope)
    }

    /// `upResultToExec`
    fn up_result_to_exec(&self, outcome: UpOutcome, scope: Scope) -> Result<ExecOutput, BootError> {
        let id = &self.id;
        match outcome {
            UpOutcome::Done(output) => Ok(output),
            UpOutcome::Aborted => Err(self.throw_if_aborted(scope).unwrap_or_else(|| failure(format!("컨테이너 만들기가 취소됐습니다 ({id})"), None, false))),
            UpOutcome::Load(problem) => Err(load_error(problem)),
            UpOutcome::Override(problem) => Err(override_error(problem)),
            UpOutcome::Verify { failure: failed, phase } => Err(verify_error(&failed, id, phase)),
            UpOutcome::Missing(missing) => Err(failure(format!("만든 컨테이너를 찾지 못해 시작하지 않았습니다 ({id})"), Some(&missing.join(", ")), true)),
            UpOutcome::Deps(DepsProblem::Failed(stderr)) => {
                let shown = if js::trim(&stderr).is_empty() { "docker 실행 실패" } else { stderr.as_str() };
                Err(failure("compose 설정을 읽지 못해 서비스를 시작할 순서를 정할 수 없습니다", Some(shown), true))
            }
            UpOutcome::Deps(DepsProblem::Unparsed) => Err(failure("compose 설정(config --format json)을 해석하지 못해 서비스를 시작할 순서를 정할 수 없습니다", None, true)),
            UpOutcome::NotStable => Err(failure(format!("compose 파일이 계속 바뀌어 .git 보호를 확정하지 못했습니다. 서비스를 내렸습니다 ({id})"), None, false)),
        }
    }

    /// `#composeUpWithPortRetry`: 시도 → 충돌이면 포트 전부 다시 뽑기 → override 다시 쓰기 → 일부만 뜬 컨테이너 지우기 → 다시. 반복 전체가 줄의 한 칸이다
    async fn up_with_port_retry(&self, up_args: &[String]) -> Result<(), BootError> {
        let mut state = self.up_state.lock().await;
        if let Some(error) = self.throw_if_aborted(Scope::Main) {
            return Err(error);
        }
        let retry = RetryInput { up: self.up_input(&state, compose_up_remove_orphans_args(up_args)), public_url_targets: public_url_targets(self.project), secrets: Vec::new(), attempts: PORT_RETRY_ATTEMPTS };
        let result = up_with_port_retry(retry, self.user).await;
        // 마지막으로 쓴 마스크와 배정한 포트는 실패해도 받는다
        state.mask = result.mask;
        if let Some(ports) = result.host_ports {
            state.host_ports = ports;
        }
        let id = &self.id;
        match result.outcome {
            RetryOutcome::PortAlloc(message) => Err(plain(message)),
            RetryOutcome::Regenerate(problem) => Err(override_error(problem)),
            RetryOutcome::Up(outcome) => match self.up_result_to_exec(outcome, Scope::Main)? {
                output if output.exit_code == 0 => Ok(()),
                output => Err(compose_failure("up", &output.stderr, id)),
            },
            RetryOutcome::Exhausted(outcome) => {
                // 성공은 첫 종류(`Up`)에서만 나온다. 포기한 결과가 성공으로 읽히면 모르는 결과다
                let cause = match self.up_result_to_exec(outcome, Scope::Main) {
                    Ok(output) if output.exit_code == 0 => failure(format!("컨테이너 만들기 결과를 알 수 없어 시작하지 않았습니다 ({id})"), Some("exhausted"), true),
                    Ok(output) => compose_failure("up", &output.stderr, id),
                    Err(error) => error,
                };
                Err(failure(format!("{}\n포트 충돌이 반복돼 {PORT_RETRY_ATTEMPTS}회 재시도 후 포기했습니다", cause.message), None, true))
            }
        }
    }

    /// 서비스 하나의 준비 정책: 기본 → 덮어쓰기 → `ready.timeoutSeconds`
    fn policy_of(&self, service: &ServiceInfo) -> (f64, f64, f64) {
        let (mut threshold, mut timeout, mut interval) = (2.0, 180_000.0, 1_000.0);
        let over = &self.options.readiness;
        threshold = over.success_threshold.unwrap_or(threshold);
        timeout = over.timeout_ms.unwrap_or(timeout);
        interval = over.interval_ms.unwrap_or(interval);
        if let Some(seconds) = service.ready.as_ref().and_then(|ready| ready.timeout_seconds) {
            timeout = seconds * 1_000.0;
        }
        (threshold, timeout, interval)
    }

    /// 준비 확인 실패를 알리고 던진다(`fail`)
    fn fail<T>(&self, name: &str, error: BootError) -> Result<T, BootError> {
        self.status(name, ServicePhase::Failed { reason: error.message.clone() });
        Err(error)
    }

    /// `awaitReady`(ready.ts): 엔드포인트 읽기 → 확인 반복 → 실패면 이유. 일시 오류로 죽었으면 한 번만 다시 만든다
    async fn await_ready(&self, name: &str) -> Result<Endpoint, BootError> {
        let Some(service) = self.services.iter().find(|service| service.name == name) else {
            return Err(failure(managed_service_required_message(name), None, false));
        };
        let names: Vec<String> = self.services.iter().map(|service| service.name.clone()).collect();
        let edge_port = edge_port_for(&names, name).map_err(plain)?.to_string();
        let (success_threshold, timeout_ms, interval_ms) = self.policy_of(service);
        let id = &self.id;
        let mut attempt: i64 = 1;
        loop {
            let input = ReadyInput {
                compose: self.compose.clone(),
                override_path: self.override_path.clone(),
                service: name.to_owned(),
                edge_service: EDGE_SERVICE.to_owned(),
                edge_port: edge_port.clone(),
                ready: service.ready.as_ref().map(|ready| ReadyCheck { path: ready.path.clone(), expect_status: ready.expect_status, success_threshold, timeout_ms, interval_ms }),
                attempt,
                secrets: Vec::new(),
                aborted: self.inner.is_cancelled(),
            };
            let on_probe = |json: String| -> Pin<Box<dyn Future<Output = bool> + Send>> {
                self.status(name, ServicePhase::Probing { probe_json: json });
                Box::pin(async { true })
            };
            match await_ready_once(&input, &self.inner, &on_probe).await {
                AwaitOutcome::Ready { port } => {
                    // 확인한 포트와 알리는 포트는 같은 값이다
                    let url = format!("http://127.0.0.1:{}", js::number_to_string(port));
                    self.status(name, ServicePhase::Ready { container_port: service.port, url: url.clone() });
                    return Ok(Endpoint { service: name.to_owned(), container_port: service.port, url });
                }
                // 엔드포인트를 읽지 못한 것은 확인 전의 오류다(`failed`를 알리지 않고 던진다)
                AwaitOutcome::EndpointDocker { stderr, .. } => return Err(compose_failure("port", &stderr, id)),
                AwaitOutcome::EndpointUnparsed(reason) => return Err(plain(if reason.is_empty() { "공개된 호스트 포트를 찾을 수 없습니다".to_owned() } else { reason })),
                // 옛 `new URL(path, endpoint.url)`이 던지던 것이다
                AwaitOutcome::InvalidPort => return self.fail(name, plain("Invalid URL")),
                AwaitOutcome::Failed { reason, .. } => return self.fail(name, plain(reason)),
                // 트러블슈팅 #90: 일시 오류(ETXTBSY 등)로 죽었으면 같은 컨테이너를 한 번만 다시 띄워 본다(attempt가 1일 때만 이렇게 돌려준다)
                AwaitOutcome::Recreate { reason } => {
                    self.emit(BootEvent::TransientRetry { service: name.to_owned(), reason });
                    self.status(name, ServicePhase::Starting);
                    self.compose_or_throw(&service_recreate_args(name), Scope::Ready).await?;
                    attempt += 1;
                }
                AwaitOutcome::Aborted { at_top } => {
                    // 옛 `waitForReady`: 확인 사이는 `signal.throwIfAborted()`, 쉬는 중은 `sleep`의 AbortError
                    if at_top {
                        if let Some(error) = self.throw_if_aborted(Scope::Ready) {
                            return self.fail(name, error);
                        }
                    } else if self.inner.is_cancelled() {
                        return self.fail(name, aborted_sleep());
                    }
                    return self.fail(name, failure(format!("준비 확인이 취소됐지만 취소 신호를 읽지 못했습니다 ({id})"), None, true));
                }
                AwaitOutcome::Stopped => return self.fail(name, failure(format!("준비 확인이 멈췄습니다 ({id})"), None, true)),
            }
        }
    }
}

// ── 켜기 ─────────────────────────────────────────────────────────────────

/// 켜기 전에 거를 것을 거르고, 만든 샌드박스를 켠다. 실패하거나 취소돼도 샌드박스를 내리지 않는다.
/// `created`의 마스크·포트는 override에 마지막으로 쓴 값으로 맞춘다(실패해도). 알림은 `sink`로만 나간다
pub async fn boot_sandbox(
    config: &SandboxConfig,
    created: &mut CreatedSandbox,
    project: &JsValue,
    request: &BootRequest,
    options: &BootOptions,
    cancel: &Cancel,
    sink: &(dyn Fn(BootEvent) + Send + Sync),
) -> Result<BootSuccess, BootError> {
    if let Err(reasons) = screen_project(project, request) {
        return Err(unsupported(&reasons));
    }
    // 거름은 선언을 보지만 docker에 가는 값은 만들 때 받은 것이다. 이 모듈은 시크릿을 가리지 않으므로 값을 받은 샌드박스는 켜지 않는다
    if created.has_secrets() {
        return Err(unsupported(&["시크릿 값을 넣어 만든 샌드박스입니다".to_owned()]));
    }
    // 앞선 켜기가 버려졌으면(요청이 끊겼거나 패닉) override에 쓴 포트·마스크를 돌려받지 못했을 수 있다. 어긋난 값으로 다시 켜지 않는다
    if created.boot_in_flight() {
        return Err(unsupported(&["앞선 켜기가 중간에 끊겨 포트·마스크 상태를 알 수 없습니다".to_owned()]));
    }
    created.set_boot_in_flight(true);
    let run = Run {
        config,
        project,
        id: created.id.clone(),
        services: services_of(project),
        options,
        sink,
        user: cancel,
        inner: Cancel::default(),
        reason: std::sync::Mutex::new(None),
        failed_first: std::sync::Mutex::new(None),
        first_error: std::sync::Mutex::new(None),
        up_state: Mutex::new(UpState { mask: created.git_mask.clone(), host_ports: created.host_ports.clone() }),
        compose: created.compose_ref(config.docker_bin()),
        override_path: created.override_path.clone(),
        assets: created.evaluation_assets.iter().map(|slot| AssetCopy { path: slot.path.clone(), source: slot.source.clone() }).collect(),
    };
    let outcome = run.start(request).await;
    // 마지막으로 쓴 마스크와 포트로 맞춘다(실패해도)
    let state = run.up_state.lock().await;
    created.git_mask = state.mask.clone();
    created.host_ports = state.host_ports.clone();
    drop(state);
    drop(run);
    created.set_boot_in_flight(false);
    outcome
}

/// 서비스 하나를 다시 띄우고 준비를 확인한 결과(`LocalDockerSandbox.restart`의 반환값과 그 뒤 `#recordProcessBaseline`이 남기는 값)
#[derive(Debug, Clone)]
pub struct RestartSuccess {
    pub endpoint: Endpoint,
    /// 다시 띄운 서비스에서 지금 떠 있는 프로세스. 읽지 못했으면 `None`이다: 호출자는 그 서비스의 옛 기준선을 지워야 한다
    pub baseline: Option<Vec<ScannedProcess>>,
}

/// managed 서비스 하나를 다시 만들어 띄운다(`LocalDockerSandbox.restart`, ADR-296, #1647): 상태 `starting` 알림 → `up --build --no-deps --force-recreate <서비스>`(`up`은 켜기와 같은 줄·마스크·포트 상태를 지난다)
/// → 준비 확인(켜기와 같은 `await_ready`: 일시 오류로 죽었으면 한 번만 다시 만든다) → 프로세스 기준선 읽기. 켜기 전 거름·시크릿·끊긴 표시는 `boot_sandbox`와 같은 자리에서 같은 글로 닫는다.
/// 샌드박스를 내리지 않는다(실패해도 컨테이너는 남는다). `created`의 마스크·포트는 override에 마지막으로 쓴 값으로 맞춘다(실패·취소여도).
///
/// 버려지면: 이 Future가 버려지면 docker 자식은 `kill_on_drop`으로 죽지만 `up`이 override에 쓴 포트·마스크는 `created`에 돌려받지 못할 수 있어 `boot_in_flight`가 참으로 남는다(`boot_sandbox`와 같다. 그 `created`로는 다시 켜지도 다시 띄우지도 않는다).
/// 패닉하면: 같은 이유로 표시를 지우지 않고 실패로 돌려준다.
pub async fn restart_sandbox_service(
    config: &SandboxConfig,
    created: &mut CreatedSandbox,
    project: &JsValue,
    name: &str,
    options: &BootOptions,
    cancel: &Cancel,
    sink: &(dyn Fn(BootEvent) + Send + Sync),
) -> Result<RestartSuccess, BootError> {
    if let Err(reasons) = screen_project(project, &BootRequest::default()) {
        return Err(unsupported(&reasons));
    }
    if created.has_secrets() {
        return Err(unsupported(&["시크릿 값을 넣어 만든 샌드박스입니다".to_owned()]));
    }
    if created.boot_in_flight() {
        return Err(unsupported(&["앞선 켜기나 재시작이 중간에 끊겨 포트·마스크 상태를 알 수 없습니다".to_owned()]));
    }
    created.set_boot_in_flight(true);
    let run = Run {
        config,
        project,
        id: created.id.clone(),
        services: services_of(project),
        options,
        sink,
        user: cancel,
        inner: Cancel::default(),
        reason: std::sync::Mutex::new(None),
        failed_first: std::sync::Mutex::new(None),
        first_error: std::sync::Mutex::new(None),
        up_state: Mutex::new(UpState { mask: created.git_mask.clone(), host_ports: created.host_ports.clone() }),
        compose: created.compose_ref(config.docker_bin()),
        override_path: created.override_path.clone(),
        assets: created.evaluation_assets.iter().map(|slot| AssetCopy { path: slot.path.clone(), source: slot.source.clone() }).collect(),
    };
    let outcome = match Guarded(Box::pin(run.restart(name))).await {
        Ok(outcome) => outcome,
        // 패닉: 어디까지 했는지, override에 마지막으로 쓴 값이 무엇인지 모른다. `boot_in_flight`를 지우지 않는다
        Err(panic) => return Err(failure(format!("서비스 {name}를 다시 띄우는 중 내부 오류가 났습니다: {panic}"), None, false)),
    };
    let state = run.up_state.lock().await;
    created.git_mask = state.mask.clone();
    created.host_ports = state.host_ports.clone();
    drop(state);
    drop(run);
    created.set_boot_in_flight(false);
    outcome
}

impl<'a> Run<'a> {
    async fn start(&self, request: &BootRequest) -> Result<BootSuccess, BootError> {
        // 서비스 선택(ADR-083): 주면 그 서비스만 띄우고 나머지 managed 서비스는 'off'로 알린다(실패가 아니다). `new Set(options.services)`처럼 중복은 하나로 센다
        let mut selected: Option<Vec<String>> = None;
        if let Some(names) = &request.services {
            let mut unique: Vec<String> = Vec::new();
            for name in names {
                if !unique.contains(name) {
                    unique.push(name.clone());
                }
            }
            selected = Some(unique);
        }
        let is_selected = |name: &str| selected.as_ref().is_none_or(|names| names.iter().any(|n| n == name));
        for service in &self.services {
            self.status(&service.name, if is_selected(&service.name) { ServicePhase::Starting } else { ServicePhase::Off });
        }

        // JANGSEUNG_SANDBOX_BUILD_NO_CACHE=1이면 이 프로젝트의 이미지만 레이어 캐시 없이 빌드한다
        let env_value = jangseung_guard::env_name::lookup_env_pairs(self.config.base_env(), "JANGSEUNG_SANDBOX_BUILD_NO_CACHE");
        // 선택이 있는데 띄울 게 없으면(전부 꺼 둠) build를 부르지 않는다 — 인자 없는 build는 "전부 빌드"라는 뜻이라서다
        if let Some(args) = sandbox_build_args(sandbox_build_no_cache(env_value), selected.clone()) {
            self.compose_or_throw(&args, Scope::Main).await?;
        }
        self.up_with_port_retry(&compose_up_args(request.services.as_deref(), EDGE_SERVICE)).await?;

        // 한 서비스가 준비에 실패하면 나머지 서비스의 준비 확인도 멈춘다
        let starting: Vec<&ServiceInfo> = self.services.iter().filter(|service| is_selected(&service.name)).collect();
        if self.user.is_cancelled() {
            self.forward_user_cancel();
        }
        let tasks: Vec<Task<'_, Result<Endpoint, BootError>>> = starting
            .iter()
            .map(|service| {
                let name = service.name.as_str();
                Box::pin(async move {
                    let result = match Guarded(Box::pin(self.await_ready(name))).await {
                        Ok(result) => result,
                        // 패닉은 샌드박스·도커 쪽 실패가 아니다: Node에서도 준비 확인에서 던진 일반 예외는 `SandboxError`가 아니라 플랫폼 표시가 없다(게이트가 에이전트 탓이 아니라고 읽지 않게, ADR-217)
                        Err(panic) => Err(failure(format!("서비스 {name}의 준비 확인 중 내부 오류가 났습니다: {panic}"), None, false)),
                    };
                    if let Err(error) = &result {
                        self.give_up(name, error);
                    }
                    result
                }) as Task<'_, Result<Endpoint, BootError>>
            })
            .collect();
        let all = join_all(tasks);
        tokio::pin!(all);
        let mut forwarded = self.user.is_cancelled();
        let results = loop {
            tokio::select! {
                biased;
                _ = self.user.cancelled(), if !forwarded => {
                    self.forward_user_cancel();
                    forwarded = true;
                }
                results = &mut all => break results,
            }
        };
        if let Some(error) = self.first_error.lock().unwrap().clone() {
            return Err(error);
        }
        let endpoints: Vec<Endpoint> = results.into_iter().collect::<Result<_, _>>()?;

        // 준비된 서비스마다 그때 떠 있던 프로세스를 기준선으로 남긴다(#765). 읽지 못한 서비스는 기준선이 없다
        let scans: Vec<Task<'_, (String, Option<Vec<ScannedProcess>>)>> = starting
            .iter()
            .map(|service| {
                let name = service.name.clone();
                Box::pin(async move {
                    let found = self.baseline_of(&name).await;
                    (name, found)
                }) as Task<'_, (String, Option<Vec<ScannedProcess>>)>
            })
            .collect();
        let baselines: Vec<(String, Option<Vec<ScannedProcess>>)> = join_all(scans).await;

        self.report_boot_network().await;
        Ok(BootSuccess { endpoints, baselines })
    }

    /// `restart(name)`(compose-provider.ts): managed인지 보고 → `starting` → 다시 만들기 → 준비 확인 → 기준선. 준비 확인은 사용자의 취소를 합친 신호(`inner`)로 멈춘다(켜기와 같다)
    async fn restart(&self, name: &str) -> Result<RestartSuccess, BootError> {
        // `#managed(name)`
        if !self.services.iter().any(|service| service.name == name) {
            return Err(failure(managed_service_required_message(name), None, false));
        }
        self.status(name, ServicePhase::Starting);
        // 소스를 마운트하는 개발 이미지는 이미지가 그대로여도 컨테이너를 새로 만들어야 변경이 반영된다
        self.compose_or_throw(&service_recreate_args(name), Scope::Main).await?;
        if self.user.is_cancelled() {
            self.forward_user_cancel();
        }
        let ready = self.await_ready(name);
        tokio::pin!(ready);
        let mut forwarded = self.user.is_cancelled();
        let endpoint = loop {
            tokio::select! {
                biased;
                _ = self.user.cancelled(), if !forwarded => {
                    self.forward_user_cancel();
                    forwarded = true;
                }
                result = &mut ready => break result,
            }
        }?;
        let baseline = self.baseline_of(name).await;
        Ok(RestartSuccess { endpoint, baseline })
    }

    /// `#recordProcessBaseline`의 읽는 쪽: 서비스 안에서 PID 1과 세션이 다른 프로세스를 찾는다. 읽지 못하면 `None`(호출자가 옛 기준선을 지운다). 켜기와 재시작이 같은 함수를 쓴다
    async fn baseline_of(&self, name: &str) -> Option<Vec<ScannedProcess>> {
        let input = ScanInput { compose: self.compose.clone(), override_path: self.override_path.clone(), script: PROCESS_SCAN_SCRIPT.to_owned(), secrets: Vec::new() };
        match scan_processes(&input, name, None).await {
            ScanOutcome::Processes(processes) => Some(processes),
            ScanOutcome::Error(_) => None,
        }
    }

    /// 서비스가 모두 준비된 직후 한 번 stats를 읽어 기동 중 받은 바이트를 알린다. 못 읽어도(알림을 받는 쪽이 던져도) 기동은 계속한다
    async fn report_boot_network(&self) {
        let input = StatsInput {
            compose: self.compose.clone(),
            override_path: self.override_path.clone(),
            managed: self.services.iter().map(|service| service.name.clone()).collect(),
            edge_service: EDGE_SERVICE.to_owned(),
            timeout_ms: self.options.stats_timeout_ms,
        };
        let StatsOutcome::Done(json) = read_stats(&input).await else { return };
        let Ok(usage) = js_json::parse_native(&json) else { return };
        let Ok(network) = boot_network_from_usage(&usage, EDGE_SERVICE) else { return };
        let event = BootEvent::BootNetwork { json: js_json::stringify(&network) };
        let _ = catch_unwind(AssertUnwindSafe(|| self.emit(event)));
    }
}
