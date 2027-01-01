//! jangseung-guard를 Node에 붙이는 napi 층. 형 변환만 하고 판정은 하지 않는다.
//! TS 쪽 껍데기는 `packages/sandbox/src/native.ts`다.

use jangseung_guard::{container_policy, credential_shapes, docs, js, secrets};
use napi::{Error, Result};
use napi_derive::napi;

/// `container_json`은 TS가 `JSON.stringify`로 만든 `docker inspect` 한 항목. 읽지 못하면 던진다(시작하지 않는 쪽)
#[napi]
pub fn find_policy_violations(
    container_json: String,
    project_name: String,
    sandbox_network: String,
    egress_network: String,
    edge_service: String,
    studio_caller: String,
) -> Result<Vec<String>> {
    let options = container_policy::PolicyOptions {
        project_name: &project_name,
        sandbox_network: &sandbox_network,
        egress_network: &egress_network,
        edge_service: &edge_service,
        studio_caller: &studio_caller,
    };
    container_policy::find_violations_json(&container_json, &options).map_err(Error::from_reason)
}

#[napi]
pub fn is_sensitive_host_path(source: String) -> bool {
    container_policy::is_sensitive_host_path(&source)
}

/// [이름, 값] 쌍을 나온 순서대로 돌려준다
#[napi]
pub fn parse_dotenv(text: String) -> Vec<Vec<String>> {
    secrets::parse_dotenv(&text).into_iter().map(|(k, v)| vec![k, v]).collect()
}

#[napi]
pub struct NativeRedactor {
    inner: secrets::Redactor,
}

#[napi]
impl NativeRedactor {
    /// `names[i]`와 `values[i]`가 한 쌍. JS `Object.entries`의 순서대로 받는다(같은 길이의 값끼리 그 순서를 지킨다)
    #[napi(constructor)]
    pub fn new(names: Vec<String>, values: Vec<String>) -> Result<Self> {
        if names.len() != values.len() {
            return Err(Error::from_reason("시크릿 이름과 값의 개수가 다릅니다"));
        }
        Ok(Self { inner: secrets::Redactor::new(names.into_iter().zip(values).collect()) })
    }

    #[napi]
    pub fn redact(&self, text: String) -> String {
        self.inner.redact(&text)
    }

    #[napi]
    pub fn find(&self, text: String) -> Vec<String> {
        self.inner.find(&text)
    }
}

// ── git-mask(ADR-191 2단계 첫 묶음). 큰 구조는 JSON 문자열로 주고받는다. TS 껍데기: packages/sandbox/src/docker/git-mask.ts

use jangseung_guard::git_mask;

fn parse<T: serde::de::DeserializeOwned>(json: &str, what: &str) -> Result<T> {
    serde_json::from_str(json).map_err(|e| Error::from_reason(format!("{what}을(를) 읽지 못했습니다: {e}")))
}

fn record_json(record: &[(String, Vec<git_mask::MaskVolume>)]) -> String {
    git_mask::record_to_json(record).to_string()
}

#[napi]
pub fn plan_git_mask(mounts_json: String, entries_json: String, cwd: String) -> Result<String> {
    let mounts: Vec<git_mask::Mount> = parse(&mounts_json, "마운트 목록")?;
    let entries: Vec<git_mask::GitEntry> = parse(&entries_json, ".git 목록")?;
    Ok(record_json(&git_mask::plan_git_mask(&cwd, &mounts, &entries)))
}

#[napi]
pub fn plan_evaluation_asset_mask(mounts_json: String, project_root: String, assets_json: String, cwd: String) -> Result<String> {
    let mounts: Vec<git_mask::Mount> = parse(&mounts_json, "마운트 목록")?;
    let assets: Vec<git_mask::AssetCopy> = parse(&assets_json, "평가 자산 목록")?;
    Ok(record_json(&git_mask::plan_evaluation_asset_mask(&cwd, &mounts, &project_root, &assets)))
}

/// 모양을 모르는 compose 설정이면 던진다(TS가 SandboxError로 바꾼다)
#[napi]
pub fn collect_host_mounts(config_json: String, cwd: String) -> Result<String> {
    let config: serde_json::Value = parse(&config_json, "compose 설정")?;
    let mounts = git_mask::collect_host_mounts(&cwd, &config).map_err(Error::from_reason)?;
    Ok(serde_json::to_string(&mounts).expect("직렬화"))
}

/// `volume_json`이 `undefined`면 TS가 `null`을 넘긴다
#[napi]
pub fn bound_device(volume_json: String) -> Result<Option<String>> {
    let volume: serde_json::Value = parse(&volume_json, "볼륨 설정")?;
    git_mask::bound_device(Some(&volume)).map_err(Error::from_reason)
}

#[napi]
pub fn is_inside_posix(parent: String, target: String) -> bool {
    git_mask::is_inside_posix(&parent, &target)
}

// ── 출력 해석 함수(ADR-191 2단계 2b-1). 큰 구조는 JSON 문자열로 주고받는다. `NaN`·`Infinity`는 JSON으로 쓸 수 없어 표시 객체로
// 오간다(js_json 모듈). TS 껍데기: packages/sandbox/src/docker/{usage,snapshots,stray-processes,format}.ts

use jangseung_guard::js_json::{self, JsValue};
use jangseung_guard::{docker_format, snapshots, stray_processes, usage};
use napi::bindgen_prelude::{Buffer, Function};

fn out(value: &JsValue) -> String {
    js_json::to_native(value)
}

fn input(json: &str, what: &str) -> Result<JsValue> {
    js_json::parse_native(json).map_err(|e| Error::from_reason(format!("{what}을(를) 읽지 못했습니다: {e}")))
}

fn fail<T>(result: std::result::Result<T, String>) -> Result<T> {
    result.map_err(Error::from_reason)
}

#[napi]
pub fn parse_docker_bytes(text: String) -> Option<f64> {
    usage::parse_docker_bytes(&text)
}

#[napi]
pub fn parse_stats_output(stdout: String) -> Result<String> {
    let rows = fail(usage::parse_stats_output(&stdout))?;
    Ok(out(&JsValue::Arr(rows.iter().map(usage::StatsRow::to_value).collect())))
}

#[napi]
pub fn parse_inspect_output(stdout: String) -> Result<String> {
    Ok(out(&fail(usage::parse_inspect_output(&stdout))?))
}

#[napi]
pub fn merge_usage(inspected_json: String, stats_json: String, managed_names: Vec<String>, edge_service: String) -> Result<String> {
    let (inspected, stats) = (input(&inspected_json, "inspect 행")?, input(&stats_json, "stats 행")?);
    Ok(out(&fail(usage::merge_usage(&inspected, &stats, &managed_names, &edge_service))?))
}

#[napi]
pub fn boot_network_from_usage(usage_json: String, exclude: String) -> Result<String> {
    Ok(out(&fail(usage::boot_network_from_usage(&input(&usage_json, "사용량")?, &exclude))?))
}

#[napi]
pub fn format_bytes(bytes: Option<f64>) -> String {
    usage::format_bytes(bytes)
}

#[napi]
pub fn describe_usage(usage_json: String) -> Result<String> {
    fail(usage::describe_usage(&input(&usage_json, "사용량")?))
}

/// `present[i]`가 거짓이면 파일이 없는 것이다(`contents[i]`는 자리만 채운 빈 버퍼)
#[napi]
pub fn snapshot_name(project: String, service: String, volume: String, paths: Vec<String>, present: Vec<bool>, contents: Vec<Buffer>) -> Result<String> {
    if paths.len() != present.len() || paths.len() != contents.len() {
        return Err(Error::from_reason("키 파일의 경로·유무·내용 개수가 다릅니다"));
    }
    let files: Vec<(String, Option<Vec<u8>>)> = paths.into_iter().zip(present).zip(contents).map(|((path, present), content)| (path, present.then(|| content.to_vec()))).collect();
    Ok(snapshots::snapshot_name(&project, &service, &volume, &files))
}

#[napi]
pub fn snapshot_slot(project: String, service: String, volume: String) -> String {
    snapshots::snapshot_slot(&project, &service, &volume)
}

#[napi]
pub fn compose_volume_name(compose_project: String, volume: String) -> String {
    snapshots::compose_volume_name(&compose_project, &volume)
}

/// 시각은 JS `Date.parse`로 읽어야 해서 읽는 함수를 받는다
#[napi]
pub fn snapshots_to_prune(inspect_output: String, keep: f64, parse_date: Function<String, f64>) -> Result<Vec<String>> {
    let failure = std::cell::RefCell::new(None);
    let names = snapshots::snapshots_to_prune(&inspect_output, keep, &|text| match parse_date.call(text.to_owned()) {
        Ok(ms) => ms,
        Err(e) => {
            failure.borrow_mut().get_or_insert(e);
            f64::NAN
        }
    });
    match failure.into_inner() {
        Some(e) => Err(e),
        None => Ok(names),
    }
}

#[napi]
pub fn describe_snapshot_event(event_json: String) -> Result<Option<String>> {
    fail(snapshots::describe_snapshot_event(&input(&event_json, "스냅샷 사건")?))
}

#[napi]
pub fn parse_process_scan(stdout: String) -> String {
    out(&JsValue::Arr(stray_processes::parse_process_scan(&stdout).iter().map(stray_processes::ScannedProcess::to_value).collect()))
}

/// 기준선이 없으면 TS가 빈 목록을 넘긴다(모두 모르는 것이 된다)
#[napi]
pub fn foreign_processes(now_pids: Vec<f64>, now_starts: Vec<String>, baseline_pids: Vec<f64>, baseline_starts: Vec<String>) -> Result<Vec<u32>> {
    if now_pids.len() != now_starts.len() || baseline_pids.len() != baseline_starts.len() {
        return Err(Error::from_reason("pid와 시작 시각의 개수가 다릅니다"));
    }
    let now: Vec<(f64, String)> = now_pids.into_iter().zip(now_starts).collect();
    let baseline: Vec<(f64, String)> = baseline_pids.into_iter().zip(baseline_starts).collect();
    Ok(stray_processes::foreign_processes(&now, Some(&baseline)).into_iter().map(|i| i as u32).collect())
}

#[napi]
pub fn parse_egress_denial(text: String) -> Option<String> {
    docker_format::parse_egress_denial(&text).map(|v| out(&v))
}

#[napi]
pub fn egress_audit_excerpt(lines: Vec<String>, max: f64) -> Vec<String> {
    docker_format::egress_audit_excerpt(&lines, max)
}

#[napi]
pub fn parse_host_port(stdout: String) -> Result<f64> {
    fail(docker_format::parse_host_port(&stdout))
}

fn pairs(rows: Vec<(String, String)>) -> Vec<Vec<String>> {
    rows.into_iter().map(|(a, b)| vec![a, b]).collect()
}

#[napi]
pub fn parse_container_states(stdout: String) -> Result<Vec<Vec<String>>> {
    fail(docker_format::parse_container_states(&stdout)).map(pairs)
}

#[napi]
pub fn parse_container_state(stdout: String) -> Result<String> {
    fail(docker_format::parse_container_state(&stdout))
}

/// [경로, 값] 쌍
#[napi]
pub fn parse_sync_output(stdout: String) -> Vec<Vec<String>> {
    pairs(docker_format::parse_sync_output(&stdout))
}

#[napi]
pub fn parse_log_line(raw: String) -> Option<String> {
    docker_format::parse_log_line(&raw).map(|v| out(&v))
}

#[napi]
pub struct NativeSyncObservations {
    inner: docker_format::SyncObservations,
}

#[napi]
impl NativeSyncObservations {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self { inner: docker_format::SyncObservations::new() }
    }

    #[napi]
    pub fn record(&mut self, file: String, value: Option<String>) {
        self.inner.record(&file, value.as_deref());
    }

    /// `expected_missing`은 기대값이 "MISSING"(지워져야 함)인 파일들
    #[napi]
    pub fn describe_timeout(&self, pending: Vec<String>, expected_missing: Vec<String>, timeout_ms: f64) -> String {
        self.inner.describe_timeout(&pending, &expected_missing, timeout_ms)
    }
}

impl Default for NativeSyncObservations {
    fn default() -> Self {
        Self::new()
    }
}

// ── compose override와 edge 설정(ADR-191 2단계 2b-2a). 격리를 정하는 판정이다. TS 껍데기: packages/sandbox/src/{edge-config,docker/format}.ts
// 입력은 JSON 문자열(encodeNative), 출력도 JSON 문자열이다. 모양이 어긋난 입력은 던진다(샌드박스를 만들지 않는 쪽)

use jangseung_guard::{compose_override, edge_config, public_url};

/// 상수(서비스 이름, 프록시 포트, 이미지, 네트워크 이름, 기본 허용 호스트). TS는 따로 적지 않고 이 값을 읽는다
#[napi]
pub fn edge_constants() -> String {
    out(&edge_config::constants())
}

/// `managed_names`는 managed 서비스 이름을 순서대로. 없는 이름이면 던진다
#[napi]
pub fn edge_port_for(managed_names: Vec<String>, service: String) -> Result<u32> {
    fail(edge_config::edge_port_for(&managed_names, &service))
}

#[napi]
pub fn direct_hosts(services: Vec<String>, externals: Vec<String>) -> Vec<String> {
    edge_config::direct_hosts(&services, &externals)
}

#[napi]
pub fn proxy_environment(direct: Vec<String>) -> String {
    out(&edge_config::pairs_to_object(&edge_config::proxy_environment(&direct)))
}

/// `input_json`: `{ managed: [[이름, 포트]], services: [...], egress?: [...], external?: [[이름, { baseUrl, policy }]] }`
#[napi]
pub fn edge_environment(input_json: String) -> Result<String> {
    let value = input(&input_json, "edge 설정 입력")?;
    Ok(out(&fail(compose_override::edge_environment_from(&value))?))
}

/// `input_json`은 `buildOverride`의 입력(packages/sandbox/src/docker/format.ts가 만든다)
#[napi]
pub fn build_override(input_json: String) -> Result<String> {
    let value = input(&input_json, "override 입력")?;
    Ok(out(&fail(compose_override::build_override(&value))?))
}

#[napi]
pub fn compose_up_args(explicit: Option<Vec<String>>, edge_service: String) -> Vec<String> {
    compose_override::compose_up_args(explicit.as_deref(), &edge_service)
}

/// 자리 표시자 채우기(spec의 TS와 같은 규칙인지 차등 시험으로 묶는다). `host_ports_json`은 서비스 이름 → 포트인 객체
#[napi]
pub fn resolve_public_url_placeholders(value: String, host_ports_json: String) -> Result<String> {
    let ports = input(&host_ports_json, "호스트 포트")?;
    let JsValue::Obj(ports) = ports else { return Err(Error::from_reason("호스트 포트는 객체여야 합니다")) };
    Ok(public_url::resolve(&value, &mut |svc| match ports.get(svc) {
        Some(port) => format!("http://127.0.0.1:{}", port.to_js_string()),
        None => public_url::placeholder(svc),
    }))
}

// ── relay(ADR-191 2단계 2b-2b 첫 묶음, #1026). TS 껍데기: packages/sandbox/src/docker/relay.ts

use jangseung_guard::relay;

/// `services_json`은 `Object.entries(services)`, `service_paths_json`은 `Object.entries(servicePaths)`(JS 순서를 TS가 정한다)
#[napi]
pub fn bind_mounts(services_json: String, managed: Vec<String>, service_paths_json: String, cwd: String) -> Result<String> {
    let services: Vec<(String, serde_json::Value)> = parse(&services_json, "compose 서비스 목록")?;
    let service_paths: Vec<(String, String)> = parse(&service_paths_json, "서비스 경로 목록")?;
    let mounts = relay::bind_mounts(&cwd, &services, &managed, &service_paths).map_err(Error::from_reason)?;
    serde_json::to_string(&mounts).map_err(|e| Error::from_reason(e.to_string()))
}

/// 결과는 서비스가 처음 나온 순서의 `[서비스, 알림 목록][]`(TS가 Map으로 바꾼다)
#[napi]
pub fn plan_relay(project_root: String, changes_json: String, mounts_json: String, cwd: String) -> Result<String> {
    let changes: Vec<relay::FileChange> = parse(&changes_json, "변경 목록")?;
    let mounts: Vec<relay::BindMount> = parse(&mounts_json, "마운트 목록")?;
    serde_json::to_string(&relay::plan_relay(&cwd, &project_root, &changes, &mounts)).map_err(|e| Error::from_reason(e.to_string()))
}

// ── readiness(ADR-191 2단계 2b-2b, #1034). TS 껍데기: packages/sandbox/src/readiness.ts

use jangseung_guard::readiness;

#[napi]
pub fn decide_readiness(history_json: String, policy_json: String, elapsed_ms: f64) -> Result<String> {
    let history: Vec<readiness::Probe> = parse(&history_json, "확인 기록")?;
    let policy: readiness::ReadinessPolicy = parse(&policy_json, "준비 정책")?;
    serde_json::to_string(&readiness::decide_readiness(&history, &policy, elapsed_ms)).map_err(|e| Error::from_reason(e.to_string()))
}

#[napi]
pub fn is_transient_boot_error(lines: Vec<String>) -> bool {
    readiness::is_transient_boot_error(&lines)
}

#[napi]
pub fn should_retry_transient_crash(attempt: i64, excerpt: Vec<String>) -> bool {
    readiness::should_retry_transient_crash(attempt, &excerpt)
}

#[napi]
pub fn crash_log_excerpt(lines: Vec<String>, max: u32) -> Vec<String> {
    readiness::crash_log_excerpt(&lines, max as usize)
}

// ── I/O 조율: stream-exec(2단계 2c-1, #1041). 자식 프로세스 출력을 파일로 흘리거나 파일을 입력으로 넣는다.
// 판정은 하지 않는다 — jangseung-io가 syscall을 하고, 여기는 JS 값을 바꾸고 AbortSignal을 취소에 잇는다(ADR-193).
// 동기 함수로 둔다: !Send인 AbortSignal을 JS 스레드에서 받아 Send한 Notify로 바꾸면, 작업 future는 Notify만 들어 Send다.
use jangseung_io::stream_exec;
use napi::bindgen_prelude::{AbortSignal, AsyncBlock, AsyncBlockBuilder};
use napi::threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi::{Env, Status};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Notify;

/// TS `ExecResult`와 같은 모양. napi가 `{ exitCode, stdout, stderr }`로 바꾼다
#[napi(object)]
pub struct ExecResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl From<stream_exec::ExecOutput> for ExecResult {
    fn from(output: stream_exec::ExecOutput) -> Self {
        Self { exit_code: output.exit_code, stdout: output.stdout, stderr: output.stderr }
    }
}

fn env_pairs(env: Option<HashMap<String, String>>) -> Option<Vec<(String, String)>> {
    env.map(|map| map.into_iter().collect())
}

/// abort되면 Notify를 깨워 작업 future를 떨어뜨리고, 자식은 kill_on_drop으로 죽는다.
/// 콜백은 JS 객체 수명 동안 살아(from_napi_value가 Rc를 공유한다) abort 때 불린다. abort가 먼저 와도 Notify가 permit을 쥔다.
fn abort_notify(signal: Option<AbortSignal>) -> Arc<Notify> {
    let notify = Arc::new(Notify::new());
    if let Some(signal) = signal {
        let on_abort = notify.clone();
        signal.on_abort(move || on_abort.notify_one());
    }
    notify
}

/// stdout을 `output_file`로 흘리고 stderr만 잡는다. `signal`로 취소하면 자식을 죽인다
#[napi]
pub fn run_command_to_file(
    env: Env,
    bin: String,
    args: Vec<String>,
    output_file: String,
    env_vars: Option<HashMap<String, String>>,
    signal: Option<AbortSignal>,
) -> Result<AsyncBlock<ExecResult>> {
    let pairs = env_pairs(env_vars);
    let cancel = abort_notify(signal);
    let future = async move {
        let work = stream_exec::run_command_to_file(&bin, &args, &output_file, pairs.as_deref());
        tokio::select! {
            result = work => result.map(ExecResult::from).map_err(|error| Error::from_reason(error.to_string())),
            _ = cancel.notified() => Err(Error::from_reason("취소되었습니다")),
        }
    };
    AsyncBlockBuilder::new(future).build(&env)
}

/// `input_file`을 stdin으로 넣고 stdout·stderr를 잡는다. `signal`로 취소하면 자식을 죽인다
#[napi]
pub fn run_command_from_file(
    env: Env,
    bin: String,
    args: Vec<String>,
    input_file: String,
    env_vars: Option<HashMap<String, String>>,
    signal: Option<AbortSignal>,
) -> Result<AsyncBlock<ExecResult>> {
    let pairs = env_pairs(env_vars);
    let cancel = abort_notify(signal);
    let future = async move {
        let work = stream_exec::run_command_from_file(&bin, &args, &input_file, pairs.as_deref());
        tokio::select! {
            result = work => result.map(ExecResult::from).map_err(|error| Error::from_reason(error.to_string())),
            _ = cancel.notified() => Err(Error::from_reason("취소되었습니다")),
        }
    };
    AsyncBlockBuilder::new(future).build(&env)
}

/// `bin args`를 한 번 실행하고 stdout·stderr를 모은다(TS `#docker`). `signal`로 취소하면
/// 2c-1과 달리 거절하지 않고 그때까지의 부분 출력과 exitCode 1을 돌려준다(#1043).
/// 취소를 거절로 올리지 않으려면 select를 napi가 아니라 작업 안에서 해야 하므로, 취소 future를 넘긴다.
#[napi]
pub fn run_command(
    env: Env,
    bin: String,
    args: Vec<String>,
    input: Option<String>,
    env_vars: Option<HashMap<String, String>>,
    cwd: Option<String>,
    max_buffer: Option<u32>,
    signal: Option<AbortSignal>,
) -> Result<AsyncBlock<ExecResult>> {
    let pairs = env_pairs(env_vars);
    let cancel = abort_notify(signal);
    let future = async move {
        let output = match max_buffer {
            Some(limit) => {
                jangseung_io::process::run_command_with_limit(&bin, &args, input.as_deref(), pairs.as_deref(), cwd.as_deref(), cancel.notified(), limit as usize).await
            }
            None => jangseung_io::process::run_command(&bin, &args, input.as_deref(), pairs.as_deref(), cwd.as_deref(), cancel.notified()).await,
        };
        Ok(ExecResult::from(output))
    };
    AsyncBlockBuilder::new(future).build(&env)
}

// === 로그 스트림(ADR-193, 2c-3b): docker compose logs를 AsyncIterator로 당긴다 ===
// TS `compose-provider.ts`의 `logs()`(`spawn` + `readline`)를 옮긴 것. 당기기(pull) 모델이라 소비가 느리면
// jangseung-io 채널이 차서 docker 읽기가 막힌다(백프레셔). `parseLogLine`·`redact`·`Date` 변환은 TS가 한다.
use jangseung_io::log_stream;
use napi::bindgen_prelude::AsyncGenerator;
use tokio::sync::Mutex as AsyncMutex;

/// `docker compose logs`의 stdout을 줄 단위로 당겨 주는 async iterator. `next()`는 채널의 `recv().await`다.
#[napi(async_iterator)]
pub struct LogStream {
    inner: Arc<AsyncMutex<log_stream::LogStream>>,
    cancel: Arc<Notify>,
}

#[napi]
impl LogStream {
    /// `bin args`(= `docker compose logs ...`)를 띄운다. `signal`이 깨면 구독을 끊고 자식을 kill한다.
    #[napi(constructor)]
    pub fn new(
        bin: String,
        args: Vec<String>,
        env_vars: Option<HashMap<String, String>>,
        cwd: Option<String>,
        signal: Option<AbortSignal>,
    ) -> Self {
        let pairs = env_pairs(env_vars);
        let (stream, pump) = log_stream::run_command_log_stream(&bin, &args, pairs.as_deref(), cwd.as_deref());
        let cancel = stream.cancel_handle();
        // pump(docker를 끝까지 읽는 루프)를 napi의 global 런타임에 올린다.
        // JS 메인 스레드라 `tokio::spawn`은 "no reactor"로 패닉한다 — `bindgen_prelude::spawn`이 global RT.spawn이다.
        napi::bindgen_prelude::spawn(pump);
        if let Some(signal) = signal {
            let on_abort = cancel.clone();
            signal.on_abort(move || on_abort.notify_one());
        }
        Self { inner: Arc::new(AsyncMutex::new(stream)), cancel }
    }
}

#[napi]
impl AsyncGenerator for LogStream {
    type Yield = String;
    type Next = ();
    type Return = ();

    // future가 Send+'static이라 self를 빌릴 수 없다 → Arc<Mutex<Receiver>>를 clone해 넘긴다.
    fn next(&mut self, _value: Option<()>) -> impl std::future::Future<Output = Result<Option<String>>> + Send + 'static {
        let inner = self.inner.clone();
        async move { Ok(inner.lock().await.next_line().await) }
    }

    // JS가 `break`/`return`하면 불린다 → 구독을 끊고 자식을 kill한다(소비자 drop도 jangseung-io가 잡지만 명시한다).
    fn complete(&mut self, _value: Option<()>) -> impl std::future::Future<Output = Result<Option<String>>> + Send + 'static {
        self.cancel.notify_one();
        async move { Ok(None) }
    }
}

// === 링크 안전 파일 시스템 준비(ADR-193, 2c-1b) ===
// TS `evaluation-assets.ts`의 `prepareSlot`·`removeEvaluationAssets`.
// 판정과 syscall은 jangseung-io의 safe_fs가 한다. 여기는 형 변환만 한다. 오류는 메시지 그대로 JS Error가 된다.
use jangseung_io::safe_fs;
use std::path::PathBuf;

fn fs_error(error: std::io::Error) -> Error {
    Error::from_reason(error.to_string())
}

/// 평가 자산 복사본 자리를 준비한다. `kind`는 `"file"`·`"directory"`, 그 밖의 값은 거부한다
#[napi]
pub async fn prepare_evaluation_asset_slot(source: String, kind: String, parent: String) -> Result<()> {
    let kind = match kind.as_str() {
        "file" => safe_fs::SlotKind::File,
        "directory" => safe_fs::SlotKind::Directory,
        other => return Err(Error::from_reason(format!("알 수 없는 자리 종류입니다: {other}"))),
    };
    safe_fs::prepare_slot_async(PathBuf::from(source), kind, PathBuf::from(parent)).await.map_err(fs_error)
}

/// 한 샌드박스의 복사본 폴더를 지운다. 그 폴더가 링크면 링크만, 안의 링크도 따라가지 않는다
#[napi]
pub async fn remove_sandbox_directory(dir: String) -> Result<()> {
    safe_fs::remove_sandbox_dir_async(PathBuf::from(dir)).await.map_err(fs_error)
}

// ── git-mask의 파일 시스템 I/O(2c-6). 판정은 jangseung-guard, syscall은 jangseung-io::git_mask_fs ──

/// TS `GitEntry`와 같은 모양
#[napi(object)]
pub struct GitEntryJs {
    pub dir: String,
    pub kind: String,
    pub has_state: bool,
    pub aliases: Vec<String>,
}

impl From<jangseung_io::git_mask_fs::GitEntry> for GitEntryJs {
    fn from(entry: jangseung_io::git_mask_fs::GitEntry) -> Self {
        Self { dir: entry.dir, kind: entry.kind, has_state: entry.has_state, aliases: entry.aliases }
    }
}

/// 프로젝트 폴더에서 위로 올라가며 `.git`이 든 폴더를 찾는다
#[napi]
pub fn detect_git_entries(env: Env, project_root: String, mount_sources: Vec<String>, cwd: String) -> Result<AsyncBlock<Vec<GitEntryJs>>> {
    AsyncBlockBuilder::new(async move {
        let entries = jangseung_io::git_mask_fs::detect_git_entries(&project_root, &mount_sources, &cwd).await;
        Ok(entries.into_iter().map(GitEntryJs::from).collect())
    })
    .build(&env)
}

// === 호스트 PTY(ADR-193, 2c-4a): node-pty를 portable-pty로 대체한다 ===
// 양방향이다: write/resize/kill은 동기 메서드, 출력(on_data)·종료(on_exit)는 ThreadsafeFunction으로 역류한다(2c-3a 밀어내기 경계 재사용).
// PTY는 blocking I/O라 jangseung-io가 std::thread로 격리한다 — 여기선 TSFN을 감싼 콜백만 주입한다.
use napi::bindgen_prelude::Buffer as NapiBuffer;

/// 호스트에 연 가상 터미널. TS host-terminal.ts의 `HostPty`(node-pty)를 대신한다.
#[napi]
pub struct HostPty {
    inner: Arc<jangseung_io::pty::HostPty>,
}

#[napi]
impl HostPty {
    /// `file args`로 PTY를 열고 띄운다. `on_data`는 출력(Buffer)마다, `on_exit`는 종료 코드로 한 번 불린다.
    /// `cols`/`rows`는 u32로 받아 u16으로 좁힌다(napi가 u16을 직접 받지 않는다). `env`는 상속 없이 통째 치환한다.
    #[napi(constructor)]
    pub fn new(
        file: String,
        args: Vec<String>,
        name: String,
        cols: u32,
        rows: u32,
        cwd: String,
        env_vars: HashMap<String, String>,
        on_data: ThreadsafeFunction<NapiBuffer, (), NapiBuffer, Status, false>,
        on_exit: ThreadsafeFunction<i32, (), i32, Status, false>,
    ) -> Result<Self> {
        let data_cb: jangseung_io::pty::OnData = Arc::new(move |bytes: Vec<u8>| {
            on_data.call(bytes.into(), ThreadsafeFunctionCallMode::NonBlocking);
        });
        let exit_cb: jangseung_io::pty::OnExit = Arc::new(move |code: i32| {
            on_exit.call(code, ThreadsafeFunctionCallMode::NonBlocking);
        });
        let pairs = env_pairs(Some(env_vars)).unwrap_or_default();
        let pty = jangseung_io::pty::open_host_pty(
            &file,
            &args,
            &name,
            cols as u16,
            rows as u16,
            &cwd,
            &pairs,
            data_cb,
            exit_cb,
        )
        .map_err(|error| Error::from_reason(error.to_string()))?;
        Ok(Self { inner: Arc::new(pty) })
    }

    /// 자식 pid(감시가 이 아래의 CLI를 찾는 데 쓴다). 플랫폼이 못 주면 undefined.
    #[napi(getter)]
    pub fn pid(&self) -> Option<u32> {
        self.inner.pid()
    }

    /// PTY에 입력을 쓴다.
    #[napi]
    pub fn write(&self, data: NapiBuffer) -> Result<()> {
        self.inner.write(&data).map_err(|error| Error::from_reason(error.to_string()))
    }

    /// 터미널 크기를 바꾼다(SIGWINCH).
    #[napi]
    pub fn resize(&self, cols: u32, rows: u32) -> Result<()> {
        self.inner.resize(cols as u16, rows as u16).map_err(|error| Error::from_reason(error.to_string()))
    }

    /// 자식을 죽인다(셸과 그 안의 CLI가 함께 끝난다).
    #[napi]
    pub fn kill(&self) -> Result<()> {
        self.inner.kill().map_err(|error| Error::from_reason(error.to_string()))
    }

    /// 앞(전경) 프로세스 그룹 번호(`tcgetpgrp`, #1873). 키 입력은 이 그룹이 받는다. 읽지 못하면 null(모름)
    #[napi]
    pub fn foreground_pgid(&self) -> Option<i32> {
        self.inner.foreground_process_group()
    }
}

// === 양방향 exec 세션(ADR-193, 2c-4b): docker exec -i 터미널 ===
// TS `agent-terminal.ts`의 `openAgentTerminal`이 쓰는 `spawn`을 옮긴 것. 출력·종료는 **하나의** ThreadsafeFunction으로 밀어
// 보낸다 — TSFN은 함수마다 큐가 따로라, 데이터용과 종료용을 나누면 종료가 마지막 출력보다 먼저 JS에 닿을 수 있다.
// write·close·kill은 동기다(채널에 넣거나 Notify를 깨우기만 한다).
use jangseung_io::exec_stream;

/// JS로 가는 사건 하나. `exited`가 false면 `data`가 있고, true면 `code`가 종료 코드다(시그널로 죽었으면 null).
#[napi(object)]
pub struct ExecEvent {
    pub data: Option<Buffer>,
    pub exited: bool,
    pub code: Option<i32>,
}

#[napi]
pub struct ExecSession {
    handle: exec_stream::ExecHandle,
}

#[napi]
impl ExecSession {
    /// `bin args`를 띄운다. `on_event`는 Rust 작업 스레드에서 `(event)` 한 인자로 불린다. 띄우기 실패도 `exited`(코드 -2)로 온다.
    #[napi(constructor)]
    pub fn new(
        bin: String,
        args: Vec<String>,
        env_vars: Option<HashMap<String, String>>,
        cwd: Option<String>,
        on_event: ThreadsafeFunction<ExecEvent, (), ExecEvent, Status, false>,
    ) -> Self {
        let pairs = env_pairs(env_vars);
        let callback: exec_stream::OnEvent = Arc::new(move |event| {
            let event = match event {
                exec_stream::ExecEvent::Data(data) => ExecEvent { data: Some(Buffer::from(data)), exited: false, code: None },
                exec_stream::ExecEvent::Exit(code) => ExecEvent { data: None, exited: true, code },
            };
            on_event.call(event, ThreadsafeFunctionCallMode::NonBlocking);
        });
        let (handle, pump) = exec_stream::spawn_exec(&bin, &args, pairs.as_deref(), cwd.as_deref(), callback);
        // JS 메인 스레드라 tokio::spawn은 "no reactor"로 패닉한다 — LogStream과 같이 global 런타임에 올린다
        napi::bindgen_prelude::spawn(pump);
        Self { handle }
    }

    /// stdin에 쓴다. 닫힌 뒤의 쓰기는 조용히 버리고 false를 준다
    #[napi]
    pub fn write(&self, data: Buffer) -> bool {
        self.handle.write(data.to_vec())
    }

    /// stdin을 닫는다(EOF)
    #[napi]
    pub fn end(&self) {
        self.handle.end_stdin();
    }

    /// 자식에게 SIGTERM을 보낸다
    #[napi]
    pub fn terminate(&self) {
        self.handle.terminate();
    }
}

use std::path::Path;

fn io_error(context: &str, error: std::io::Error) -> Error {
    Error::from_reason(format!("{context}: {error}"))
}

async fn blocking<T: Send + 'static>(task: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(task).await.map_err(|e| Error::from_reason(format!("I/O 작업이 중단됐습니다: {e}")))
}

// ── 테스트 발견(ADR-191 3a). 결과는 JSON 문자열이다(옛 TS의 JSON.stringify와 같은 글자). TS 껍데기: packages/agent/src/test-discovery.ts

use jangseung_guard::test_discovery;

#[napi]
pub fn extract_requirement_ids(text: String) -> Vec<String> {
    test_discovery::extract_requirement_ids(&text)
}

#[napi]
pub fn extract_requirement_ids_with_suites(suite_path: Option<Vec<String>>, title: String) -> Vec<String> {
    test_discovery::extract_requirement_ids_with_suites(&suite_path.unwrap_or_default(), &title)
}

#[napi]
pub fn discover_junit_file(file_path: String, content: String) -> String {
    test_discovery::discover_junit_file(&file_path, &content).to_json()
}

#[napi]
pub fn detect_js_framework(content: String) -> String {
    test_discovery::detect_js_framework(&content).to_owned()
}

/// `framework`가 없으면(undefined·null) 내용으로 짐작한다
#[napi]
pub fn discover_js_file(file_path: String, content: String, framework: Option<String>) -> String {
    test_discovery::discover_js_file(&file_path, &content, framework.as_deref()).to_json()
}

#[napi]
pub fn discover_pytest_file(file_path: String, content: String) -> String {
    test_discovery::discover_pytest_file(&file_path, &content).to_json()
}

#[napi]
pub fn is_test_file_path(file_path: String) -> bool {
    test_discovery::is_test_file_path(&file_path)
}

/// 테스트 파일로 보이지 않으면 null
#[napi]
pub fn discover_tests_in_file(file_path: String, content: String) -> Option<String> {
    test_discovery::discover_tests_in_file(&file_path, &content).map(|file| file.to_json())
}

/// 모양이 어긋난 입력은 던진다
#[napi]
pub fn flatten_discovered_file(file_json: String) -> Result<String> {
    fail(test_discovery::flatten_discovered_file(&file_json))
}

// ── agent: requirement-issues(3단계 3c). 객체는 JSON 문자열로 받고, 문장은 그대로 주고받는다
use jangseung_guard::requirement_issues as ri;

#[napi]
pub fn req_issue_label() -> String {
    ri::REQUIREMENT_LABEL.to_owned()
}

#[napi]
pub fn req_issue_label_set(requirement_json: String, status: String) -> Result<Vec<String>> {
    Ok(ri::requirement_label_set(&input(&requirement_json, "요구사항")?, &status))
}

#[napi]
pub fn req_issue_build_tracking_body(project_name: String, rows_json: String, updated_at: Option<String>) -> Result<String> {
    fail(ri::build_tracking_issue_body(&project_name, &input(&rows_json, "추적 표")?, updated_at.as_deref()))
}

#[napi]
pub fn req_issue_build_status_comment(requirement_id: String, status: String, rows_json: String) -> Result<String> {
    fail(ri::build_status_comment(&requirement_id, &status, &input(&rows_json, "근거 표")?))
}

/// 처음 맞는 댓글의 자리(없으면 -1)
#[napi]
pub fn req_issue_find_pinned_status_comment(bodies: Vec<String>, requirement_id: String) -> i32 {
    ri::find_pinned_status_comment(&bodies, &requirement_id)
}

#[napi]
pub fn req_issue_extract_mentions(texts: Vec<String>) -> Vec<String> {
    ri::extract_requirement_mentions(&texts)
}

#[napi]
pub fn req_issue_build_addendum(refs_json: String, include_closes: bool) -> Result<String> {
    fail(ri::build_requirements_addendum(&input(&refs_json, "구현 참조")?, include_closes))
}

#[napi]
pub fn req_issue_build_review_context(entries_json: String) -> Result<String> {
    fail(ri::build_review_requirements_context(&input(&entries_json, "요구사항 목록")?))
}

#[napi]
pub fn req_issue_is_allowed_endpoint(pathname: String) -> bool {
    ri::is_allowed_requirement_endpoint(&pathname)
}

// ── agent: import-graph(ADR-191 3단계 3b). `packages/agent/src/import-graph.ts`의 순수 코어. 큰 구조는 JSON 문자열(encodeNative·decodeNative),
// 문자열 목록은 그대로 주고받는다. 별칭 설정은 `{ baseUrl?, paths: [{ pattern, targets }] }`, 역방향 그래프는 `[[파일, [import하는 파일…]], …]`(넣은 순서)다.
use jangseung_guard::import_graph::{self, AliasConfig, AliasPath, Token};
use std::collections::HashSet;

fn alias_to_value(alias: &AliasConfig, base_url_first: bool) -> JsValue {
    let base_url = alias.base_url.as_ref().map(|b| JsValue::str(b.clone()));
    let paths = JsValue::Arr(
        alias
            .paths
            .iter()
            .map(|p| js_json::object(vec![("pattern", Some(JsValue::str(p.pattern.clone()))), ("targets", Some(JsValue::Arr(p.targets.iter().map(|t| JsValue::str(t.clone())).collect())))]))
            .collect(),
    );
    // 옛 TS가 만든 객체의 키 순서: base에 baseUrl이 있었으면 baseUrl이 먼저, 아니면 paths가 먼저
    if base_url_first {
        js_json::object(vec![("baseUrl", base_url), ("paths", Some(paths))])
    } else {
        js_json::object(vec![("paths", Some(paths)), ("baseUrl", base_url)])
    }
}

fn alias_from_json(json: &str) -> Result<AliasConfig> {
    let value = input(json, "별칭 설정")?;
    let base_url = value.prop("baseUrl").and_then(JsValue::as_str).map(str::to_owned);
    let mut paths = Vec::new();
    if let Some(JsValue::Arr(items)) = value.prop("paths") {
        for item in items {
            let pattern = item.prop("pattern").and_then(JsValue::as_str).ok_or_else(|| Error::from_reason("별칭 paths 항목에 pattern이 없습니다"))?.to_owned();
            let targets = match item.prop("targets") {
                Some(JsValue::Arr(t)) => t.iter().filter_map(JsValue::as_str).map(str::to_owned).collect(),
                _ => return Err(Error::from_reason("별칭 paths 항목에 targets가 없습니다")),
            };
            paths.push(AliasPath { pattern, targets });
        }
    }
    Ok(AliasConfig { base_url, paths })
}

#[napi]
pub fn import_graph_is_page_file(relative: String) -> bool {
    import_graph::is_page_file_in_service(&relative)
}

#[napi]
pub fn import_graph_route_wrapper_folder(relative: String) -> Option<String> {
    import_graph::route_wrapper_folder(&relative)
}

#[napi]
pub fn import_graph_is_source_file(relative: String) -> bool {
    import_graph::is_graph_source_file(&relative)
}

/// 토큰 목록(JSON). `["s", 값, 템플릿 여부]`, `["w", 단어]`, `["p", UTF-16 코드 단위(수)]`, `["r"]`(정규식 리터럴)
#[napi]
pub fn import_graph_tokenize(source: String) -> String {
    let tokens = import_graph::tokenize(&source)
        .into_iter()
        .map(|t| match t {
            Token::Str { value, template } => JsValue::Arr(vec![JsValue::str("s"), JsValue::Str(value), JsValue::Bool(template)]),
            Token::Word(w) => JsValue::Arr(vec![JsValue::str("w"), JsValue::Str(w)]),
            Token::P(unit) => JsValue::Arr(vec![JsValue::str("p"), JsValue::Num(f64::from(unit))]),
            Token::Re => JsValue::Arr(vec![JsValue::str("r")]),
        })
        .collect();
    out(&JsValue::Arr(tokens))
}

#[napi]
pub fn import_graph_extract_specifiers(source: String) -> Vec<String> {
    import_graph::extract_import_specifiers(&source)
}

#[napi]
pub fn import_graph_normalize_path(value: String) -> Option<String> {
    import_graph::normalize_service_path(&value)
}

#[napi]
pub fn import_graph_dir_of(file: String) -> String {
    import_graph::dir_of(&file)
}

#[napi]
pub fn import_graph_strip_jsonc(text: String) -> String {
    import_graph::strip_jsonc(&text)
}

#[napi]
pub fn import_graph_extends_path(text: String, config_dir: String) -> Option<String> {
    import_graph::tsconfig_extends_path(&text, &config_dir)
}

/// `baseJson`은 extends로 물려받은 별칭 설정(없으면 null). 결과는 별칭 설정 JSON
#[napi]
pub fn import_graph_parse_alias_config(text: String, config_dir: String, base_json: Option<String>) -> Result<String> {
    let base = base_json.map(|json| alias_from_json(&json)).transpose()?;
    let (alias, base_url_first) = import_graph::parse_alias_config(&text, &config_dir, base.as_ref());
    Ok(out(&alias_to_value(&alias, base_url_first)))
}

#[napi]
pub fn import_graph_resolve_import(specifier: String, from_file: String, files: Vec<String>, alias_json: String) -> Result<Option<String>> {
    let alias = alias_from_json(&alias_json)?;
    let files: HashSet<String> = files.into_iter().collect();
    Ok(import_graph::resolve_import(&specifier, &from_file, &files, &alias))
}

/// `sourceFiles[i]`의 내용이 `sourceTexts[i]`다(넣은 순서). 결과는 `[[파일, [import하는 파일…]], …]`
#[napi]
pub fn import_graph_build_reverse(source_files: Vec<String>, source_texts: Vec<String>, files: Vec<String>, alias_json: String) -> Result<String> {
    if source_files.len() != source_texts.len() {
        return Err(Error::from_reason("소스 파일 이름과 내용의 개수가 다릅니다"));
    }
    let alias = alias_from_json(&alias_json)?;
    let files: HashSet<String> = files.into_iter().collect();
    let sources: Vec<(String, String)> = source_files.into_iter().zip(source_texts).collect();
    let reverse = import_graph::build_reverse_graph(&sources, &files, &alias);
    Ok(out(&JsValue::Arr(
        reverse.into_iter().map(|(target, importers)| JsValue::Arr(vec![JsValue::Str(target), JsValue::Arr(importers.into_iter().map(JsValue::Str).collect())])).collect(),
    )))
}

/// `reverseJson`은 `[[파일, [import하는 파일…]], …]`. 결과는 `{ candidates: [{ page, cause, distance, tie }], truncated: [{ cause, stoppedAt }] }`
#[napi]
pub fn import_graph_trace_pages(changed: Vec<String>, reverse_json: String, files: Vec<String>, max_depth: f64) -> Result<String> {
    let value = input(&reverse_json, "역방향 그래프")?;
    let JsValue::Arr(rows) = value else { return Err(Error::from_reason("역방향 그래프가 배열이 아닙니다")) };
    let mut reverse: import_graph::ReverseGraph = Vec::new();
    for row in &rows {
        let JsValue::Arr(pair) = row else { return Err(Error::from_reason("역방향 그래프 항목이 배열이 아닙니다")) };
        let (Some(JsValue::Str(target)), Some(JsValue::Arr(list))) = (pair.first(), pair.get(1)) else { return Err(Error::from_reason("역방향 그래프 항목의 모양이 맞지 않습니다")) };
        reverse.push((target.clone(), list.iter().filter_map(JsValue::as_str).map(str::to_owned).collect()));
    }
    let result = import_graph::trace_pages(&changed, &reverse, &files, max_depth);
    let candidates = result
        .candidates
        .into_iter()
        .map(|c| {
            js_json::object(vec![
                ("page", Some(JsValue::Str(c.page))),
                ("cause", Some(JsValue::Str(c.cause))),
                ("distance", Some(JsValue::Num(f64::from(c.distance)))),
                ("tie", Some(JsValue::Num(f64::from(c.tie)))),
            ])
        })
        .collect();
    let truncated = result.truncated.into_iter().map(|t| js_json::object(vec![("cause", Some(JsValue::Str(t.cause))), ("stoppedAt", Some(JsValue::Str(t.stopped_at)))])).collect();
    Ok(out(&js_json::object(vec![("candidates", Some(JsValue::Arr(candidates))), ("truncated", Some(JsValue::Arr(truncated)))])))
}

// ── 테스트 실행·결과(ADR-191 3d). 결과 객체는 JSON 문자열이다(`NaN`·`Infinity`가 나올 수 있는 결과는 표시 객체로, js_json 참고).
// TS 껍데기: packages/agent/src/{test-run,test-results}.ts

use jangseung_guard::{test_results, test_run};

/// 상수는 Rust가 정한 값을 TS가 읽어 쓴다(한 곳이 정한다)
#[napi]
pub fn test_run_constants() -> String {
    format!(
        "{{\"jestLikeReportPath\":{},\"pytestReportPath\":{},\"containerProjectRoot\":{}}}",
        jangseung_guard::js::json_quote(test_run::JEST_LIKE_REPORT_PATH),
        jangseung_guard::js::json_quote(test_run::PYTEST_REPORT_PATH),
        jangseung_guard::js::json_quote(test_run::CONTAINER_PROJECT_ROOT),
    )
}

/// 알 수 없는 실행기는 던진다
#[napi]
pub fn build_test_run_plan(
    runner: String,
    file: Option<String>,
    class_name: Option<String>,
    test_name: Option<String>,
    wrapper: Option<bool>,
    extra_report_roots: Vec<String>,
) -> Result<String> {
    fail(test_run::build_test_run_plan(&runner, file.as_deref(), class_name.as_deref(), test_name.as_deref(), wrapper, &extra_report_roots)).map(|plan| plan.to_json())
}

#[napi]
pub fn clear_test_reports_command(extra_report_roots: Vec<String>) -> Vec<String> {
    test_run::clear_test_reports_command(&extra_report_roots)
}

#[napi]
pub fn report_roots_for_includes(includes: Vec<String>, root: String) -> Vec<String> {
    test_run::report_roots_for_includes(&includes, &root)
}

#[napi]
pub fn split_collected_reports(stdout: String, single_file_label: String) -> String {
    test_run::reports_to_json(&test_run::split_collected_reports(&stdout, &single_file_label))
}

/// `package_json`은 부르는 쪽의 `package.json` 값(없으면 undefined·null)
#[napi]
pub fn detect_runner(template: String, has_pom_xml: Option<bool>, package_json: Option<String>) -> Result<Option<String>> {
    let package_json = package_json.map(|text| input(&text, "package.json")).transpose()?;
    Ok(test_run::detect_runner(&template, has_pom_xml == Some(true), package_json.as_ref()).map(str::to_owned))
}

#[napi]
pub fn runner_label(runner: String) -> Result<String> {
    fail(test_run::runner_label(&runner)).map(str::to_owned)
}

/// 범위 밖 엔티티(`&#x110000;`)는 던진다
#[napi]
pub fn parse_j_unit_xml(xml: String) -> Result<String> {
    fail(test_results::parse_junit_xml(&xml)).map(|run| out(&run))
}

/// JSON이 아니면 빈 결과, JSON `null`이면 던진다
#[napi]
pub fn parse_jest_like_json(json: String) -> Result<String> {
    fail(test_results::parse_jest_like_json(&json)).map(|run| out(&run))
}

/// 행마다 짝지은 케이스의 위치(없으면 -1). 행·케이스는 판정에 쓰는 필드만 담은 JSON, `ids`는 같은 객체면 같은 값
#[napi]
pub fn attach_results(rows_json: String, cases_json: String, ids: Vec<u32>) -> Result<Vec<i64>> {
    fail(test_results::attach_results(&rows_json, &cases_json, &ids))
}

#[napi]
pub fn count_by_status(statuses_json: String) -> Result<String> {
    fail(test_results::count_by_status(&statuses_json))
}

#[napi]
pub fn build_fix_test_prefill(row_json: String) -> Result<String> {
    fail(test_results::build_fix_test_prefill(&row_json))
}

#[napi]
pub fn build_add_test_prefill(requirement_json: String) -> Result<String> {
    fail(test_results::build_add_test_prefill(&requirement_json))
}

// ── 게이트 리뷰 판정(ADR-191 3단계 3e). 확인 선언 변경(declared-checks), 근거 줄(check-evidence), 부하 판정(load-check), 계약 비교(contract-diff).
// 입력·출력은 JSON 문자열이다(`NaN`·`Infinity`·`-0`은 표시 객체, js_json 모듈). 판정 입력은 짝 없는 서로게이트가 있으면 던진다(review_input).
// 모양이 어긋난 입력은 던진다. TS 껍데기: packages/agent/src/{declared-checks,check-evidence,load-check,contract-diff}.ts
use jangseung_guard::{check_evidence, contract_diff, declared_checks, load_check, review_input};

/// 판정에 쓸 JSON. 짝 없는 서로게이트가 있으면 던진다
fn review_json(json: &str, what: &str) -> Result<JsValue> {
    fail(review_input::parse_checked(json, what))
}

fn change_of(added: Vec<String>, removed: Vec<String>, changed: Vec<String>) -> declared_checks::DeclaredCheckChange {
    declared_checks::DeclaredCheckChange { added, removed, changed }
}

#[napi]
pub fn diff_declared_checks(started_json: String, latest_json: String) -> Result<String> {
    let (started, latest) = (review_json(&started_json, "시작할 때의 선언")?, review_json(&latest_json, "지금의 선언")?);
    Ok(out(&fail(declared_checks::diff_declared_checks(Some(&started), Some(&latest)))?.to_value()))
}

#[napi]
pub fn weakened_declarations(started_json: String, latest_json: String) -> Result<Vec<String>> {
    let (started, latest) = (review_json(&started_json, "시작할 때의 선언")?, review_json(&latest_json, "지금의 선언")?);
    fail(declared_checks::weakened_declarations(Some(&started), Some(&latest)))
}

#[napi]
pub fn has_declared_check_change(added: Vec<String>, removed: Vec<String>, changed: Vec<String>) -> bool {
    declared_checks::has_declared_check_change(&change_of(added, removed, changed))
}

#[napi]
pub fn describe_declared_check_change(added: Vec<String>, removed: Vec<String>, changed: Vec<String>) -> String {
    declared_checks::describe_declared_check_change(&change_of(added, removed, changed))
}

/// 남은 선언이 없으면 null
#[napi]
pub fn with_declared_checks(started_json: String, latest_json: String) -> Result<Option<String>> {
    let (started, latest) = (review_json(&started_json, "시작할 때의 선언")?, review_json(&latest_json, "지금의 선언")?);
    Ok(fail(declared_checks::with_declared_checks(Some(&started), Some(&latest)))?.map(|merged| out(&merged)))
}

#[napi]
pub fn load_request_for(check_json: String) -> Result<String> {
    Ok(out(&fail(load_check::load_request_for(&review_json(&check_json, "부하 확인 선언")?))?))
}

#[napi]
pub fn describe_load_expect(expect_json: String) -> Result<String> {
    fail(load_check::describe_load_expect(&review_json(&expect_json, "응답 시간 기준")?))
}

#[napi]
pub fn judge_load(check_json: String, result_json: String) -> Result<String> {
    let (check, result) = (review_json(&check_json, "부하 확인 선언")?, review_json(&result_json, "부하 결과")?);
    Ok(out(&fail(load_check::judge_load(&check, &result))?.to_value()))
}

/// 시크릿을 가리는 JS 함수를 부른다. 던지면 그 이유를 돌려준다
fn redactor<'a, 'f>(redact: &'a Function<'f, String, String>) -> impl Fn(&str) -> std::result::Result<String, String> + 'a {
    move |text| redact.call(text.to_owned()).map_err(|e| e.reason.clone())
}

/// 근거 줄에 쓰는 JSON. 판정이 아니라 설명이라 짝 없는 서로게이트는 U+FFFD로 읽는다
fn evidence_json(json: &str, what: &str) -> Result<JsValue> {
    input(json, what)
}

/// 확인 기록의 글 하나를 가린다(선언한 값 → 자격 증명 모양). 게이트가 남길 때와 근거 API가 낼 때 같은 규칙이다
#[napi]
pub fn redact_record(text: String, command: bool, redact: Function<String, String>) -> Result<String> {
    fail(credential_shapes::redact_record(&text, command, &redactor(&redact)))
}

#[napi]
pub fn finish_evidence(lines: Vec<String>, redact: Function<String, String>) -> Result<Vec<String>> {
    fail(check_evidence::finish_evidence(&lines, &redactor(&redact)))
}

#[napi]
pub fn browser_page_evidence(page_json: String, result_json: String, context_json: String, redact: Function<String, String>) -> Result<Vec<String>> {
    let (page, result, context) = (evidence_json(&page_json, "화면 확인 선언")?, evidence_json(&result_json, "화면 확인 결과")?, evidence_json(&context_json, "근거 맥락")?);
    fail(check_evidence::browser_page_evidence(&page, &result, Some(&context), &redactor(&redact)))
}

#[napi]
pub fn http_page_evidence(page_json: String, response_json: String, context_json: String, redact: Function<String, String>) -> Result<Vec<String>> {
    let (page, response, context) = (evidence_json(&page_json, "화면 확인 선언")?, evidence_json(&response_json, "HTTP 응답")?, evidence_json(&context_json, "근거 맥락")?);
    fail(check_evidence::http_page_evidence(&page, &response, Some(&context), &redactor(&redact)))
}

#[napi]
pub fn test_evidence(service: String, command: Vec<String>, elapsed_ms: f64) -> Vec<String> {
    check_evidence::test_evidence(&service, &command, elapsed_ms)
}

/// before가 `null`이면 이전 문서가 없다
#[napi]
pub fn diff_contracts(before_json: String, after_json: String) -> Result<String> {
    let (before, after) = (review_json(&before_json, "이전 계약")?, review_json(&after_json, "지금 계약")?);
    let changes = fail(contract_diff::diff_contracts(Some(&before), &after))?;
    Ok(out(&JsValue::Arr(changes.iter().map(contract_diff::ContractChange::to_value).collect())))
}

#[napi]
pub fn summarize_contract(document_json: String) -> Result<String> {
    fail(contract_diff::summarize_contract(&review_json(&document_json, "계약")?))
}

#[napi]
pub fn format_contract_changes(changes_json: String) -> Result<String> {
    // 변경 목록은 비교 결과를 글자로 옮길 뿐이라 짝 없는 서로게이트는 U+FFFD로 읽는다(근거 줄과 같다)
    fail(contract_diff::format_contract_changes(&input(&changes_json, "계약 변경 목록")?))
}

// ── 토큰 예산·모델 선택(ADR-191 3f). 큰 구조는 JSON 문자열(NaN·Infinity는 표시 객체). TS 껍데기: packages/agent/src/{tool-output,model-router,cli-router}.ts

use jangseung_guard::{cli_router, model_router, tool_output};

#[napi]
pub fn clip_command_output(text: String, budget: f64) -> String {
    tool_output::clip_command_output(&text, budget)
}

#[napi]
pub fn clip_text(text: String, budget: f64, hint: Option<String>) -> String {
    tool_output::clip_text(&text, budget, hint.as_deref())
}

#[napi]
pub fn visible_html(html: String) -> String {
    tool_output::visible_html(&html)
}

#[napi]
pub fn is_html_content(content_type: Option<String>, text: String) -> bool {
    tool_output::is_html_content(content_type.as_deref(), &text)
}

#[napi]
pub fn repeat_note_prefix() -> String {
    tool_output::REPEAT_NOTE_PREFIX.to_owned()
}

#[napi]
pub fn repeat_note(call: f64) -> String {
    tool_output::repeat_note(call)
}

#[napi]
pub fn is_repeat_note(text: String) -> bool {
    tool_output::is_repeat_note(&text)
}

#[napi]
pub fn estimate_tokens(text: String) -> f64 {
    model_router::estimate_tokens(&text)
}

#[napi]
pub fn classify_complexity(prompt: String, input_tokens: f64) -> String {
    model_router::classify_complexity(&prompt, input_tokens).to_owned()
}

#[napi]
pub fn classify_risk(prompt: String) -> String {
    model_router::classify_risk(&prompt).to_owned()
}

#[napi]
pub fn classify_task(prompt: String) -> String {
    model_router::classify_task(&prompt)
}

#[napi]
pub fn estimate_cost(pricing_json: String, usage_json: String) -> Result<Option<f64>> {
    fail(model_router::estimate_cost(&pricing_json, &usage_json))
}

#[napi]
pub fn route_model(profiles_json: String, request_json: String, stats_json: String) -> Result<String> {
    fail(model_router::route_model(&profiles_json, &request_json, &stats_json))
}

#[napi]
pub fn aggregate_model_stats(observations_json: String) -> Result<String> {
    fail(model_router::aggregate_model_stats(&observations_json))
}

#[napi]
pub fn validate_model_profiles(input_json: String, url_facts_json: String) -> Result<String> {
    fail(model_router::validate_model_profiles(&input_json, &url_facts_json))
}

#[napi]
pub fn route_cli_tier(prompt: String, intent: String, sticky_tier: Option<String>) -> Result<String> {
    fail(cli_router::route_cli_tier(&prompt, &intent, sticky_tier.as_deref()))
}

/// 구독 한도를 보는 자동 고르기(#1842). `quota_json`은 `{windows:[{kind, usedPercent, resetsAtMs?}], fetchedAtMs?, fiveHourSamples?:[{atMs, usedPercent, resetsAtMs}]}` 또는 없음(모름)
#[napi]
pub fn route_cli_tier_with_quota(prompt: String, intent: String, sticky_tier: Option<String>, quota_json: Option<String>, now_ms: f64) -> Result<String> {
    fail(cli_router::route_cli_tier_with_quota(&prompt, &intent, sticky_tier.as_deref(), quota_json.as_deref(), now_ms))
}

/// 5시간 창 바닥 예상(#1864). 자동 고르기와 같은 입력(`fiveHourSamples` 포함)·같은 계산이다. 결과는 `{state, unknownReason?, ratePerHour?, exhaustsAtMs?, resetsAtMs?}`
#[napi]
pub fn estimate_five_hour_burn(quota_json: String, now_ms: f64) -> Result<String> {
    fail(cli_router::estimate_five_hour_burn(&quota_json, now_ms))
}

// ── agent: coordination(3단계 3i). 객체는 JSON 문자열(encodeNative·decodeNative). 선언한 모양이 어긋난 입력은 던진다
use jangseung_guard::coordination;

#[napi]
pub fn coord_normalize_message(text: String) -> String {
    coordination::normalize_message(&text)
}

#[napi]
pub fn coord_signature_key(signature_json: String) -> Result<String> {
    fail(coordination::signature_key(&input(&signature_json, "실패 서명")?))
}

#[napi]
pub fn coord_signatures_from_report(report_json: String) -> Result<String> {
    Ok(out(&JsValue::Arr(fail(coordination::signatures_from_report(&input(&report_json, "검증 보고서")?))?)))
}

#[napi]
pub fn coord_signature_from_check(check_json: String) -> Result<String> {
    Ok(out(&fail(coordination::signature_from_check(&input(&check_json, "워크플로 확인")?))?))
}

#[napi]
pub fn coord_failure_notes_from_report(report_json: String, checks_json: String) -> Result<String> {
    let notes = coordination::failure_notes_from_report(&input(&report_json, "검증 보고서")?, &input(&checks_json, "워크플로 확인 목록")?);
    Ok(out(&JsValue::Arr(fail(notes)?)))
}

#[napi]
pub fn coord_failure_notes_from_events(events_json: String) -> Result<String> {
    Ok(out(&JsValue::Arr(fail(coordination::failure_notes_from_events(&input(&events_json, "세션 이벤트")?))?)))
}

#[napi]
pub fn coord_note_bytes(body: String) -> f64 {
    coordination::note_bytes(&body) as f64
}

#[napi]
pub fn coord_can_read(topology: String, reader_lane: String, reader_group: Option<String>, note_by: String, note_lane: String, note_group: Option<String>, hub: String) -> bool {
    coordination::can_read(&topology, &reader_lane, reader_group.as_deref(), &note_by, &note_lane, note_group.as_deref(), &hub)
}

// ── 커밋 메시지 만들기·PR 리뷰의 순수 판정(ADR-191 3g). TS 껍데기: packages/agent/src/commit-message.ts, pr-review.ts
// 지적·입력 객체는 encodeNative한 JSON 문자열로 받는다. 결과 객체는 JSON 문자열이다(옛 TS의 JSON.stringify와 같은 글자)

use jangseung_guard::{commit_message, pr_review};

fn commit_changes<'a>(files: &'a [String], kinds: &'a [String]) -> Vec<commit_message::Change<'a>> {
    files.iter().zip(kinds).map(|(file, change)| commit_message::Change { file, change }).collect()
}

#[napi]
pub fn classify_commit(request: String, files: Vec<String>, kinds: Vec<String>) -> String {
    commit_message::classify_commit(&request, &commit_changes(&files, &kinds)).to_owned()
}

#[napi]
pub fn generate_commit_subject(request: String, files: Vec<String>, kinds: Vec<String>, agent_summary: Option<String>, request_is_answer: bool) -> String {
    commit_message::generate_commit_subject(&request, &commit_changes(&files, &kinds), agent_summary.as_deref(), request_is_answer)
}

#[napi]
pub fn summarize_commit_text(text: String, max_chars: f64) -> String {
    commit_message::summarize(&text, max_chars)
}

#[napi]
pub fn to_commit_mood(text: String) -> String {
    commit_message::to_commit_mood(&text)
}

#[napi]
pub fn pr_review_fix_marker() -> String {
    pr_review::FIX_MARKER.to_owned()
}

#[napi]
pub fn is_blocking_severity(severity: String) -> bool {
    pr_review::is_blocking_severity(&severity)
}

#[napi]
pub fn has_blocking_findings(severities: Vec<String>) -> bool {
    pr_review::has_blocking_findings(&severities)
}

/// `[blocker, major, minor, nit]`
#[napi]
pub fn pr_review_severity_counts(severities: Vec<String>) -> Vec<u32> {
    pr_review::severity_counts(&severities).to_vec()
}

#[napi]
pub fn next_pr_review_step(severities: Vec<String>, round: f64, max_rounds: f64) -> String {
    pr_review::next_pr_review_step(&severities, round, max_rounds).to_owned()
}

/// `{ diff, truncated, omittedFiles }` JSON. 상한이 정수가 아니면 던진다(구분이 없는 diff를 자를 때만)
#[napi]
pub fn truncate_diff(diff: String, max_chars: f64) -> Result<String> {
    Ok(fail(pr_review::truncate_diff(&diff, max_chars))?.to_json())
}

#[napi]
pub fn diff_file_paths(diff: String) -> Vec<String> {
    pr_review::diff_file_paths(&diff)
}

#[napi]
pub fn extract_diff_referenced_names(diff: String) -> Vec<String> {
    pr_review::extract_diff_referenced_names(&diff)
}

#[napi]
pub fn build_pr_review_external_context(paths: Vec<String>, excerpts: Vec<String>, max_chars: f64) -> String {
    pr_review::build_pr_review_external_context(&paths, &excerpts, max_chars)
}

#[napi]
pub fn build_pr_review_user_prompt(input_json: String) -> Result<String> {
    fail(pr_review::build_pr_review_user_prompt(&input(&input_json, "리뷰 요청")?))
}

#[napi]
pub fn pr_review_marker(round: f64) -> String {
    pr_review::pr_review_marker(round)
}

#[napi]
pub fn build_pr_review_comment(input_json: String) -> Result<String> {
    fail(pr_review::build_pr_review_comment(&input(&input_json, "리뷰 코멘트 입력")?))
}

#[napi]
pub fn build_pr_review_resolved_context(resolved_json: String) -> Result<String> {
    fail(pr_review::build_pr_review_resolved_context(&input(&resolved_json, "닫은 지적 목록")?))
}

/// `{ finding, reason? }` JSON
#[napi]
pub fn build_review_resolution_comment(input_json: String) -> Result<String> {
    let value = input(&input_json, "닫은 지적")?;
    let finding = value.prop("finding").ok_or_else(|| Error::from_reason("finding이 없습니다"))?;
    fail(pr_review::build_review_resolution_comment(finding, value.prop("reason")))
}

#[napi]
pub fn build_pr_review_fix_request(findings_json: String) -> Result<String> {
    fail(pr_review::build_pr_review_fix_request(&input(&findings_json, "지적 목록")?))
}

/// 고침 요청이 아니거나 제목이 없으면 null
#[napi]
pub fn extract_pr_review_fix_titles(request: String) -> Option<Vec<String>> {
    pr_review::extract_pr_review_fix_titles(&request)
}

// ── agent: next-routes·project-status·stuck-loading(ADR-191 3단계 3h). TS 껍데기: packages/agent/src/{next-routes,project-status,stuck-loading}.ts

use jangseung_guard::{next_routes as nr, project_status as ps, stuck_loading as sl};

fn sample_params(json: &str) -> Result<js_json::JsObject> {
    match input(json, "sampleParams")? {
        JsValue::Obj(o) => Ok(o),
        _ => Err(Error::from_reason("sampleParams가 객체가 아닙니다")),
    }
}

#[napi]
pub fn next_routes_is_id_like_segment(name: String) -> bool {
    nr::is_id_like_segment(&name)
}

/// `max_pages`는 `Math.floor` 전의 값 그대로(`NaN`·`Infinity` 포함), `max_pages_cap`은 spec의 `AUTO_PAGE_MAX`
#[napi]
pub fn next_routes_from_changed_files(
    files: Vec<String>,
    service_path: String,
    sample_params_json: String,
    max_pages: f64,
    max_pages_cap: f64,
    fallback_value: Option<String>,
) -> Result<String> {
    let params = sample_params(&sample_params_json)?;
    Ok(out(&nr::routes_from_changed_files(&files, &service_path, &params, max_pages, max_pages_cap, fallback_value.as_deref()).to_value()))
}

#[napi]
pub fn next_routes_from_candidates(
    candidates_json: String,
    service_path: String,
    sample_params_json: String,
    max_pages: f64,
    max_pages_cap: f64,
    fallback_value: Option<String>,
) -> Result<String> {
    let params = sample_params(&sample_params_json)?;
    let candidates = fail(nr::parse_candidates(&input(&candidates_json, "후보 목록")?))?;
    Ok(out(&nr::routes_from_candidates(&candidates, &service_path, &params, max_pages, max_pages_cap, fallback_value.as_deref()).to_value()))
}

#[napi]
pub fn project_status_build(input_json: String) -> Result<String> {
    Ok(out(&fail(ps::build_project_status(&input(&input_json, "현황 입력")?))?))
}

/// `evidence_json`이 null이면 증거를 모르는 것(HTTP 모드)
#[napi]
pub fn stuck_loading_detect(text: String, evidence_json: Option<String>) -> Result<Option<String>> {
    let evidence = match evidence_json {
        Some(json) => Some(input(&json, "증거")?),
        None => None,
    };
    Ok(sl::detect_stuck_loading(&text, evidence.as_ref()))
}

use jangseung_guard::{cli_failure, services};

#[napi]
pub fn services_for_files(input_json: String) -> Result<String> {
    fail(services::services_for_files_json(&input_json))
}

#[napi]
pub fn owns_file(path: String, includes: Vec<String>, file: String) -> bool {
    services::owns_file(&path, &includes, &file)
}

#[napi]
pub fn is_compose_file(root: String, compose_path: String, cwd: String, file: String) -> bool {
    services::is_compose_file(&root, &compose_path, &cwd, &file)
}

#[napi]
pub fn describe_cli_text(raw: String) -> String {
    cli_failure::describe_cli_text(&raw)
}

#[napi]
pub fn cli_failure_reason(summary: String, detail: String) -> String {
    cli_failure::failure_reason(&summary, &detail)
}

// ── 요구사항 순수 코어(ADR-191 3단계 3j). 객체는 JSON 문자열(NaN·Infinity는 표시 객체, js_json 모듈). 모양이 어긋난 입력은 던진다.
// 짝 없는 서로게이트는 U+FFFD로 읽는다. TS 껍데기: packages/agent/src/requirements.ts, doc-lint.ts
use jangseung_guard::{doc_lint, requirements as rq};

/// 값이 없으면 `null`·`undefined`를 받는다(`requirement?`)
fn optional_input(json: Option<&str>, what: &str) -> Result<Option<JsValue>> {
    json.map(|text| input(text, what)).transpose()
}

fn positions(indexes: Vec<usize>) -> Vec<u32> {
    indexes.into_iter().map(|i| i as u32).collect()
}

#[napi]
pub fn req_core_requirements_file() -> String {
    rq::REQUIREMENTS_FILE.to_owned()
}

#[napi]
pub fn req_core_find_mentioned_ids(text: String) -> Vec<String> {
    rq::find_mentioned_ids(&text)
}

/// `[{ id, rev? }]`
#[napi]
pub fn req_core_implements_trailers(text: String) -> String {
    let items = rq::extract_implements_trailers(&text)
        .into_iter()
        .map(|(id, rev)| js_json::object(vec![("id", Some(JsValue::Str(id))), ("rev", rev.map(JsValue::Num))]))
        .collect();
    out(&JsValue::Arr(items))
}

#[napi]
pub fn req_core_checkpoint_mention_indexes(messages: Vec<String>, id: String) -> Vec<u32> {
    positions(rq::find_checkpoint_mention_indexes(&messages, &id))
}

#[napi]
pub fn req_core_gate_check_mention_indexes(names: Vec<String>, id: String) -> Vec<u32> {
    positions(rq::find_gate_check_mention_indexes(&names, &id))
}

#[napi]
pub fn req_core_is_likely_test_file(path: String) -> bool {
    rq::is_likely_test_file(&path)
}

/// 바꿀 것이 없으면 null
#[napi]
pub fn req_core_aligned_scenario_ids(requirement_id: String, scenario_ids: Vec<String>) -> Result<Option<Vec<String>>> {
    fail(rq::aligned_scenario_ids(&requirement_id, &scenario_ids))
}

/// 바뀐 것이 없으면 null
#[napi]
pub fn req_core_revise(requirement_json: String, now: String) -> Result<Option<String>> {
    Ok(fail(rq::revise_requirement_if_changed(&input(&requirement_json, "요구사항")?, &now))?.map(|r| out(&r)))
}

#[napi]
pub fn req_core_carry_forward(next_json: String, previous_json: String) -> Result<String> {
    Ok(out(&fail(rq::carry_forward_requirement_revision(&input(&next_json, "요구사항")?, &input(&previous_json, "이전 요구사항")?))?))
}

#[napi]
pub fn req_core_discard_revision(requirement_json: String) -> Result<String> {
    Ok(out(&fail(rq::discard_revision(&input(&requirement_json, "요구사항")?))?))
}

#[napi]
pub fn req_core_status(evidence_json: String, requirement_json: Option<String>) -> Result<String> {
    let evidence = input(&evidence_json, "증거")?;
    let requirement = optional_input(requirement_json.as_deref(), "요구사항")?;
    Ok(fail(rq::compute_requirement_status(&evidence, requirement.as_ref()))?.to_owned())
}

#[napi]
pub fn req_core_verification_source(evidence_json: String, requirement_json: Option<String>) -> Result<String> {
    let evidence = input(&evidence_json, "증거")?;
    let requirement = optional_input(requirement_json.as_deref(), "요구사항")?;
    Ok(fail(rq::requirement_verification_source(&evidence, requirement.as_ref()))?.to_owned())
}

#[napi]
pub fn req_core_confidence(status: String) -> String {
    rq::requirement_confidence(&status).to_owned()
}

#[napi]
pub fn req_core_summarize_coverage(requirements_json: String, status_json: String) -> Result<String> {
    Ok(out(&fail(rq::summarize_coverage(&input(&requirements_json, "요구사항 목록")?, &input(&status_json, "상태 표")?))?))
}

#[napi]
pub fn req_core_lint_requirement(requirement_json: String) -> Result<String> {
    let warnings = fail(rq::lint_requirement(&input(&requirement_json, "요구사항")?))?;
    Ok(out(&JsValue::Arr(warnings.iter().map(rq::LintWarning::to_value).collect())))
}

#[napi]
pub fn req_core_requirement_is_ready(requirement_json: String) -> Result<bool> {
    fail(rq::requirement_is_ready(&input(&requirement_json, "요구사항")?))
}

#[napi]
pub fn req_core_ready_badge(requirements_json: String) -> Result<bool> {
    fail(rq::requirements_ready_badge(&input(&requirements_json, "요구사항 목록")?))
}

/// `{ movedIndexes, manualSteps }`
#[napi]
pub fn req_core_partition_manual_steps(requirements_json: String, manual_steps: Vec<String>) -> Result<String> {
    let (moved, steps) = fail(rq::partition_manual_steps(&input(&requirements_json, "요구사항 목록")?, &manual_steps))?;
    Ok(out(&js_json::object(vec![
        ("movedIndexes", Some(JsValue::Arr(moved.into_iter().map(|i| JsValue::Num(i as f64)).collect()))),
        ("manualSteps", Some(JsValue::Arr(steps.into_iter().map(JsValue::Str).collect()))),
    ])))
}

#[napi]
pub fn req_core_work_prefill(requirement_json: String) -> Result<String> {
    fail(rq::build_requirement_work_prefill(&input(&requirement_json, "요구사항")?))
}

#[napi]
pub fn req_core_all_must_prefill(requirements_json: String) -> Result<String> {
    fail(rq::build_all_must_haves_prefill(&input(&requirements_json, "요구사항 목록")?))
}

#[napi]
pub fn req_core_unexecuted_tests(requirement_id: String, rows_json: String) -> Result<String> {
    Ok(out(&fail(rq::find_unexecuted_tests(&requirement_id, &input(&rows_json, "테스트 실행 행")?))?))
}

/// `[{ line, code, message }]`
#[napi]
pub fn doc_lint_text(text: String) -> String {
    out(&JsValue::Arr(doc_lint::lint_text(&text).iter().map(doc_lint::Finding::to_value).collect()))
}

// ── agent: "문서" 탭(3단계 3k)

/// `{path, title, paragraph}` JSON
#[napi]
pub fn docs_build_doc_summary(path: String, markdown: String) -> String {
    let (path, title, paragraph) = docs::build_doc_summary(&path, &markdown);
    format!(r#"{{"path":{},"title":{},"paragraph":{}}}"#, js::json_quote(&path), js::json_quote(&title), js::json_quote(&paragraph))
}

// ── 레인 계약(ADR-191 3m). project·lanes는 읽는 필드만 담은 JSON 문자열. TS 껍데기: packages/agent/src/lane-contracts.ts
use jangseung_guard::plan_brief;

#[napi]
pub fn build_contract_system(project_json: String, max_contracts: f64) -> Result<String> {
    fail(plan_brief::build_contract_system(&input(&project_json, "프로젝트 요약")?, max_contracts))
}

/// lanes: `[{ id, paths, tasks: [{ id, title, request }] }]`
#[napi]
pub fn build_contract_user(request: String, lanes_json: String) -> Result<String> {
    fail(plan_brief::build_contract_user(&request, &input(&lanes_json, "레인 목록")?))
}

// ── agent: 설계 파이프라인(3단계 3o)
use jangseung_guard::design_pipeline;

#[napi]
pub fn design_pipeline_doc_path(number: f64, title: String) -> String {
    design_pipeline::design_pipeline_doc_path(number, &title)
}

#[napi]
pub fn design_pipeline_sidecar_path(doc_path: String) -> String {
    design_pipeline::design_pipeline_sidecar_path(&doc_path)
}

/// 막는 기록들의 순번 목록. 모양이 어긋난 기록은 던진다(껍데기는 던지면 구현을 시작하지 않는다)
#[napi]
pub fn design_pipeline_check_approval(requirement_ids: Vec<String>, docs_json: String) -> Result<Vec<u32>> {
    let indexes = fail(design_pipeline::check_design_approval(&requirement_ids, &docs_json))?;
    Ok(indexes.into_iter().map(|i| i as u32).collect())
}

#[napi]
pub fn design_pipeline_review_independence(implementer: String, reviewer: String) -> String {
    design_pipeline::review_independence(&implementer, &reviewer).to_owned()
}

// ── 탐색 QA의 판정·변환·프롬프트(ADR-191 3p). 구조가 있는 입력은 encodeNative한 JSON 문자열. TS 껍데기: packages/agent/src/explore-qa.ts
use jangseung_guard::explore_qa;

#[napi]
pub fn explore_qa_diagnostics_count(console_errors: f64, page_errors: f64, failed_requests: f64, accessibility_violations: f64, horizontal_overflow_px: f64) -> f64 {
    explore_qa::diagnostics_count(console_errors, page_errors, failed_requests, accessibility_violations, horizontal_overflow_px)
}

#[napi]
pub fn explore_qa_match_score(name: String, text: String, role: String, test_id: Option<String>, tag: String, needle: String) -> f64 {
    explore_qa::match_score(&name, &text, &role, test_id.as_deref(), &tag, &needle)
}

#[napi]
pub fn explore_qa_describe_scroll_position(y: f64, max: f64, at_bottom: bool, at_top: bool) -> String {
    explore_qa::describe_scroll_position(y, max, at_bottom, at_top)
}

/// result: `{ url, title, elements: [{ ref, role, name, testId? }], truncated }`. 모양이 어긋나면 던진다
#[napi]
pub fn explore_qa_format_snapshot(result_json: String, max_elements: f64) -> Result<String> {
    fail(explore_qa::format_snapshot(&input(&result_json, "스냅샷")?, max_elements))
}

#[napi]
pub fn explore_qa_normalize_ref(value: String) -> Option<String> {
    explore_qa::normalize_ref(&value)
}

#[napi]
pub fn explore_qa_is_inspection_goal(goal_text: String) -> bool {
    explore_qa::is_inspection_goal(&goal_text)
}

#[napi]
pub fn explore_qa_build_system_prompt(goal_text: Option<String>) -> String {
    explore_qa::build_qa_system_prompt(goal_text.as_deref())
}

/// goal: `{ goal, startPath, confirmText? }`
#[napi]
pub fn explore_qa_build_user_prompt(goal_json: String) -> Result<String> {
    Ok(explore_qa::build_qa_user_prompt(&input(&goal_json, "탐색 목표")?))
}

#[napi]
pub fn explore_qa_build_wrap_up_prompt(reason: String) -> String {
    explore_qa::build_wrap_up_prompt(&reason)
}

/// 입력은 `explore_qa::judge` 문서의 모양. `{status, reason}` JSON. review.findings가 배열이 아니면 던진다
#[napi]
pub fn explore_qa_judge(input_json: String, page_text: String) -> Result<String> {
    let (status, reason) = fail(explore_qa::judge(&input(&input_json, "판정 입력")?, &page_text))?;
    Ok(format!(r#"{{"status":{},"reason":{}}}"#, js::json_quote(&status), js::json_quote(&reason)))
}

/// actions: `[{ index, tool, ok, stableSelector?, text?, key?, forText? }]`. `{steps, skipped}` JSON(encodeNative 형식). 배열이 아니면 던진다
#[napi]
pub fn explore_qa_to_page_check_steps(actions_json: String) -> Result<String> {
    let steps = fail(explore_qa::to_page_check_steps(&input(&actions_json, "행동 기록")?))?;
    Ok(js_json::to_native(&steps))
}

/// element: `{ ref, role, name, testId? }`
#[napi]
pub fn explore_qa_format_element(element_json: String) -> Result<String> {
    Ok(explore_qa::format_element(&input(&element_json, "요소")?))
}

// ── 저장소 연동(3단계 3n). 짝 없는 서로게이트는 U+FFFD로 읽는다. TS 껍데기: packages/agent/src/repository.ts
use jangseung_guard::repository as repo;

#[napi]
pub fn repo_remote_needs_url(trimmed: String) -> bool {
    repo::remote_needs_url(&trimmed)
}

/// `{kind, display, host?, path?, webUrl?}` JSON. 스킴 꼴이면 `new URL`의 조각(`protocol`·`host`·`hostname`·디코드한 `pathname`)을 모두 준다
#[napi]
pub fn repo_parse_remote(url: String, protocol: Option<String>, host: Option<String>, hostname: Option<String>, pathname: Option<String>, provider: Option<String>) -> String {
    let parsed = protocol.as_deref().map(|protocol| repo::ParsedUrl {
        protocol,
        host: host.as_deref().unwrap_or(""),
        hostname: hostname.as_deref().unwrap_or(""),
        pathname: pathname.as_deref().unwrap_or(""),
    });
    out(&repo::parse_remote(&url, parsed.as_ref(), provider.as_deref()).to_value())
}

#[napi]
pub fn repo_compare_url(kind: String, web_url: Option<String>, base: String, branch: String) -> Option<String> {
    repo::compare_url(&kind, web_url.as_deref(), &base, &branch)
}

#[napi]
pub fn repo_can_create_pull_request(kind: String, token: Option<String>, env_token: Option<String>) -> bool {
    repo::can_create_pull_request(&kind, token.as_deref(), env_token.as_deref())
}

#[napi]
pub fn repo_parse_pull_request_number(url: String) -> Option<f64> {
    repo::parse_pull_request_number(&url)
}

/// `{total, checked, items:[{checked, text}]}` JSON
#[napi]
pub fn repo_parse_task_list(body: Option<String>) -> String {
    out(&repo::parse_task_list(body.as_deref()))
}

#[napi]
pub fn repo_parse_closing_references(text: Option<String>) -> Vec<f64> {
    repo::parse_closing_references(text.as_deref())
}

#[napi]
pub fn repo_map_review_state(raw: String) -> String {
    repo::map_review_state(&raw).to_owned()
}

/// `{patch?, truncated}` JSON
#[napi]
pub fn repo_cap_patch(patch: Option<String>, running_total: f64) -> String {
    out(&repo::cap_patch(patch.as_deref(), running_total))
}

#[napi]
pub fn repo_combine_check_status(completed: Vec<bool>, conclusions: Vec<Option<String>>) -> String {
    let conclusions: Vec<Option<&str>> = conclusions.iter().map(Option::as_deref).collect();
    repo::combine_check_status(&completed, &conclusions).to_owned()
}

#[napi]
pub fn repo_merge_managed_pull_request_body(existing_body: Option<String>, managed_body: String) -> String {
    repo::merge_managed_pull_request_body(existing_body.as_deref(), &managed_body)
}

#[napi]
pub fn repo_managed_body_squeezed_out(body: String, managed_body: String) -> bool {
    repo::managed_body_squeezed_out(&body, &managed_body)
}

#[napi]
pub fn repo_cap_body(body: String) -> String {
    repo::cap_body(&body)
}

/// `{title, body, missing}` JSON. 모양이 어긋난 입력은 던진다
#[napi]
pub fn repo_build_pull_request(input_json: String) -> Result<String> {
    Ok(out(&fail(repo::build_pull_request(&input_json))?))
}

// ── 경로 이름·도구 정책(ADR-191 3q). 막는 검사다. TS 껍데기: packages/agent/src/{path-names,policy}.ts
use jangseung_guard::path_policy;

/// 꼴을 맞출 수 없으면(프로젝트 밖, 절대 경로, NUL, POSIX 역슬래시) null. `backslash_sep`은 `path.sep === '\\'`
#[napi]
pub fn normalize_project_path(file: String, lenient: bool, backslash_sep: bool) -> Option<String> {
    path_policy::normalize_project_path(&file, lenient, backslash_sep)
}

#[napi]
pub fn fold_name(segment: String) -> String {
    path_policy::fold_name(&segment)
}

#[napi]
pub fn canonical_project_path(file: String, lenient: bool, backslash_sep: bool) -> Option<String> {
    path_policy::canonical_project_path(&file, lenient, backslash_sep)
}

#[napi]
pub fn is_protected_path(file: String, candidate: String, backslash_sep: bool) -> bool {
    path_policy::is_protected_path(&file, &candidate, backslash_sep)
}

#[napi]
pub fn is_within_scope(file: String, scope: String, backslash_sep: bool) -> bool {
    path_policy::is_within_scope(&file, &scope, backslash_sep)
}

#[napi]
pub fn is_tool_allowed(tool: String, allowed_tools: Vec<String>) -> bool {
    path_policy::is_tool_allowed(&tool, &allowed_tools)
}

#[napi]
pub fn has_approval_token(token: Option<String>) -> bool {
    path_policy::has_approval_token(token.as_deref())
}

/// `{"decision":"allow"|"deny","reason"?}` JSON. policy_json은 `{allowedTools?, deniedCommands?, requireApprovalFor?, protectedPaths?, writablePaths?}` 또는 `null`.
/// 모양이 어긋난 정책은 던진다(부르는 쪽이 요청을 거부로 처리한다)
#[napi]
pub fn check_tool_policy(
    tool: String,
    file: String,
    scope_file: String,
    command: Vec<String>,
    policy_json: String,
    approval_token: Option<String>,
    default_denied: Vec<String>,
    backslash_sep: bool,
) -> Result<String> {
    let policy: Option<path_policy::Policy> = serde_json::from_str(&policy_json).map_err(|e| Error::from_reason(format!("실행 정책의 모양이 어긋났습니다: {e}")))?;
    let decision = path_policy::check_tool_policy(&tool, &file, &scope_file, &command, policy.as_ref(), approval_token.as_deref(), &default_denied, backslash_sep);
    Ok(match decision.reason {
        Some(reason) => format!(r#"{{"decision":"deny","reason":{}}}"#, js::json_quote(&reason)),
        None => r#"{"decision":"allow"}"#.to_owned(),
    })
}

// ── 체크포인트의 git 출력 판정(ADR-191 3단계 3s). 형 변환만 한다. 문자열 목록·JSON 문자열로 주고받는다.
// TS 껍데기: packages/agent/src/checkpoints.ts

use jangseung_guard::checkpoint_git as cg;

/// 형식을 읽지 못하면 null(부르는 쪽이 던진다)
#[napi]
pub fn checkpoint_dangerous_local_config(output: String, separate_git_dir: bool) -> Option<Vec<String>> {
    cg::dangerous_local_config(&output, separate_git_dir)
}

#[napi]
pub fn checkpoint_info_attributes(text: String) -> Vec<String> {
    cg::info_attributes(&text)
}

/// 기대 쪽 글자(`expectedKeys`·`expectedValues`)는 TS가 `encodeLoneSurrogates`한 것. 결과의 경로도 그 인코딩이다
#[napi]
pub fn checkpoint_staged_mismatch(ls_files: String, staged_names: String, subdir: String, expected_keys: Vec<String>, expected_values: Vec<String>) -> Vec<String> {
    cg::staged_mismatch(&ls_files, &staged_names, &subdir, &expected_keys, &expected_values)
}

#[napi]
pub fn checkpoint_pending_files(output: String, subdir: String) -> Vec<String> {
    cg::pending_files(&output, &subdir)
}

/// [경로, 종류] 쌍
#[napi]
pub fn checkpoint_pending_changes(output: String, subdir: String) -> Vec<Vec<String>> {
    cg::pending_changes(&output, &subdir).into_iter().map(|(file, change)| vec![file, change.to_owned()]).collect()
}

/// [추가, 삭제]
#[napi]
pub fn checkpoint_commit_stat(output: String) -> Vec<f64> {
    let (insertions, deletions) = cg::commit_stat(&output);
    vec![insertions, deletions]
}

/// [sha, shortSha, subject, author] 목록
#[napi]
pub fn checkpoint_remote_commits(output: String) -> Vec<Vec<String>> {
    cg::remote_commits(&output).into_iter().map(Vec::from).collect()
}

/// `ourEmail`은 TS가 `encodeLoneSurrogates`한 글자
#[napi]
pub fn checkpoint_author_is_ours(git_email: String, our_email: String) -> bool {
    cg::author_is_ours(&git_email, &our_email)
}

/// `[{sha, shortSha, subject, body, ours, trailers, verifyTrailers, incompleteTrailers, impactTrailers}]` JSON
#[napi]
pub fn checkpoint_session_records(output: String, our_email: String) -> String {
    out(&cg::session_records(&output, &our_email))
}

/// `{sha, shortSha, subject, createdAt, ours, trailers, verifyTrailers, incompleteTrailers}` JSON
#[napi]
pub fn checkpoint_show_record(output: String, our_email: String) -> String {
    out(&cg::show_record(&output, &our_email))
}

#[napi]
pub fn checkpoint_commit_message(subject: String, body: Option<String>, trailers: Vec<String>) -> String {
    cg::commit_message(&subject, body.as_deref(), &trailers)
}

#[napi]
pub fn checkpoint_strip_space(text: String) -> String {
    cg::strip_space(&text)
}

#[napi]
pub fn checkpoint_one_line(message: String) -> String {
    cg::one_line(&message)
}

#[napi]
pub fn checkpoint_cap_text(text: String, max: u32) -> String {
    cg::cap_text(&text, max as usize)
}

#[napi]
pub fn checkpoint_subcommand(args: Vec<String>) -> Option<String> {
    cg::subcommand(&args)
}

#[napi]
pub fn checkpoint_redact_credentials(text: String) -> String {
    cg::redact_credentials(&text)
}

#[napi]
pub fn checkpoint_is_index_lock_failure(stderr: String) -> bool {
    cg::is_index_lock_failure(&stderr)
}

#[napi]
pub fn checkpoint_with_object_particle(word: String) -> String {
    cg::with_object_particle(&word)
}

#[napi]
pub fn checkpoint_is_dot_git(name: String) -> bool {
    cg::is_dot_git(&name)
}

#[napi]
pub fn checkpoint_is_sha(text: String) -> bool {
    cg::is_sha(&text)
}

#[napi]
pub fn checkpoint_is_backup_id(text: String) -> bool {
    cg::is_backup_id(&text)
}

/// `{base, missingBase?}` JSON
#[napi]
pub fn checkpoint_pull_request_target(listed: String, base_ref: String, info_base: String) -> String {
    out(&cg::pull_request_target(&listed, &base_ref, &info_base))
}

/// 환경 변수 이름과 같은 자리의 남길지(true)·뺄지(false)
#[napi]
pub fn checkpoint_git_env_keep(keys: Vec<String>) -> Vec<bool> {
    cg::git_env_keep(&keys)
}

// ── agent: 연결·인증·조율 판정(3단계 3t). 호스트·토큰·출처를 견주는 입력은 TS가 encodeLoneSurrogates한 글자를 보낸다.
// 구조가 있는 입력은 encodeNative한 JSON 문자열이다
use jangseung_guard::connection_judge;

#[napi]
pub fn conn_authorize(host: Option<String>, authorization: Option<String>, token: String, allowed_hosts: Vec<String>) -> Option<String> {
    connection_judge::authorize(host.as_deref(), authorization.as_deref(), &token, &allowed_hosts).map(|denied| out(&connection_judge::denial_value(denied)))
}

#[napi]
pub fn conn_host_allowed(host: Option<String>, allowed_hosts: Vec<String>) -> bool {
    connection_judge::host_allowed(host.as_deref(), &allowed_hosts)
}

#[napi]
pub fn conn_token_matches(authorization: Option<String>, token: String) -> bool {
    connection_judge::token_matches(authorization.as_deref(), &token)
}

#[napi]
pub fn conn_is_allowed_request(protocol: String, origin: String, allowed_origins: Vec<String>) -> bool {
    connection_judge::is_allowed_request(&protocol, &origin, &allowed_origins)
}

#[napi]
pub fn conn_is_automatic_favicon_path(pathname: String) -> bool {
    connection_judge::is_automatic_favicon_path(&pathname)
}

#[napi]
pub fn conn_describe_step(click: Option<String>, fill_selector: Option<String>, press: Option<String>, wait_for: Option<String>) -> String {
    connection_judge::describe_step(click.as_deref(), fill_selector.as_deref(), press.as_deref(), wait_for.as_deref())
}

#[napi]
pub fn conn_rejected_change_feedback(rejected: Vec<String>) -> String {
    connection_judge::rejected_change_feedback(&rejected)
}

#[napi]
pub fn coord_board_validate(model_writes: bool, by: String, kind: String, body: String, refs_len: f64, note_bytes_limit: f64) -> Option<String> {
    coordination::board_validate(model_writes, &by, &kind, &body, refs_len as usize, note_bytes_limit)
}

/// 입력 `[{priority, at, id, bytes}]`(읽을 수 있는 메모, 들어온 순서). 결과 `{selected: [위치], truncated, bytes}` JSON. 모양이 어긋난 입력은 던진다
#[napi]
pub fn coord_board_pick_notes(notes_json: String, read_limit: f64, budget: f64) -> Result<String> {
    let value = input(&notes_json, "읽을 메모 목록")?;
    let JsValue::Arr(items) = &value else { return Err(Error::from_reason("읽을 메모 목록이 배열이 아닙니다")) };
    let mut keys = Vec::with_capacity(items.len());
    for item in items {
        let number = |key: &str| match item.prop(key) {
            Some(JsValue::Num(n)) => Ok(*n),
            _ => Err(Error::from_reason(format!("메모의 {key}이(가) 수가 아닙니다"))),
        };
        let text = |key: &str| match item.prop(key) {
            Some(JsValue::Str(s)) => Ok(s.clone()),
            _ => Err(Error::from_reason(format!("메모의 {key}이(가) 문자열이 아닙니다"))),
        };
        keys.push(coordination::NoteSortKey { priority: number("priority")?, at: text("at")?, id: text("id")?, bytes: number("bytes")? });
    }
    let (selected, truncated, bytes) = coordination::board_pick_notes(&keys, read_limit, budget);
    let selected = JsValue::Arr(selected.into_iter().map(|i| JsValue::Num(i as f64)).collect());
    Ok(out(&jangseung_guard::js_json::object(vec![("selected", Some(selected)), ("truncated", Some(JsValue::Bool(truncated))), ("bytes", Some(JsValue::Num(bytes)))])))
}

#[napi]
pub fn coord_mcp_post_input_error(args_json: String) -> Result<Option<String>> {
    Ok(coordination::mcp_post_input_error(&input(&args_json, "post_note 입력")?))
}

#[napi]
pub fn coord_mcp_read_input_error(args_json: String) -> Result<Option<String>> {
    Ok(coordination::mcp_read_input_error(&input(&args_json, "read_notes 입력")?))
}

#[napi]
pub fn coord_format_note(kind: String, priority: f64, lane: String, body: String, refs: Vec<String>) -> String {
    coordination::format_note(&kind, priority, &lane, &body, &refs)
}

// ── 검증 통과 판정·도구 입력 검사(ADR-191 3단계 3u). 막는 검사이고 일부는 여는 쪽(서비스 허용 목록·origin)이다. TS 껍데기: packages/agent/src/{verify,tools}.ts
use jangseung_guard::{tool_input, verify_judge};

#[napi]
pub fn verify_ok(restarted_ready: Vec<bool>, contract_errored: Vec<bool>, change_breaking: Vec<bool>, allow_breaking: bool, secret_leaks: u32, spec_error: bool) -> bool {
    verify_judge::verify_ok(&restarted_ready, &contract_errored, &change_breaking, allow_breaking, secret_leaks as usize, spec_error)
}

#[napi]
pub fn verify_platform_failure(sync_error: Option<String>, sync_platform: bool, services: Vec<String>, ready: Vec<bool>, platform: Vec<bool>, errors: Vec<String>) -> Option<String> {
    verify_judge::platform_failure_of(sync_error.as_deref(), sync_platform, &services, &ready, &platform, &errors)
}

#[napi]
pub fn verify_mentions_deleted_file(log_tail: Vec<String>, deleted: Vec<String>) -> bool {
    verify_judge::mentions_deleted_file(&log_tail, &deleted)
}

/// 읽을 수 없는 보고서도 던지지 않고 "검증 실패"로 시작하는 글을 돌려준다
#[napi]
pub fn verify_format_report(report_json: String, allow_breaking: bool, spec_file: String) -> String {
    verify_judge::format_verification_report(&report_json, allow_breaking, &spec_file)
}

/// 맞으면 null, 아니면 던질 오류 글. value_json은 encodeNative한 값(없으면 undefined)
#[napi]
pub fn tool_input_error(kind: String, key: String, value_json: Option<String>) -> Option<String> {
    tool_input::input_error(&kind, &key, value_json.as_deref())
}

#[napi]
pub fn tool_clamp(value: f64, min: f64, max: f64) -> f64 {
    tool_input::clamp(value, min, max)
}

#[napi]
pub fn tool_compose_service_names(compose: Option<Vec<String>>, managed: Vec<String>) -> Vec<String> {
    tool_input::compose_service_names(compose.as_deref(), &managed)
}

#[napi]
pub fn tool_service_allowed(name: String, managed: Vec<String>) -> bool {
    tool_input::service_allowed(&name, &managed)
}

#[napi]
pub fn tool_service_or_addon_allowed(name: String, compose: Option<Vec<String>>, managed: Vec<String>) -> bool {
    tool_input::service_or_addon_allowed(&name, compose.as_deref(), &managed)
}

#[napi]
pub fn tool_summarize_approval(name: String, input_json: Option<String>) -> String {
    tool_input::summarize_approval(&name, input_json.as_deref())
}

#[napi]
pub fn tool_http_path_ok(path: String) -> bool {
    tool_input::http_path_ok(&path)
}

#[napi]
pub fn tool_same_origin(request_origin: String, service_origin: String) -> bool {
    tool_input::same_origin(&request_origin, &service_origin)
}

use jangseung_guard::gate_helpers as gh;

/// 오류 표지 글자. 없으면 null
#[napi]
pub fn gate_next_error_marker(text: String, expect_status: f64) -> Option<String> {
    gh::next_error_marker(&text, expect_status).map(str::to_owned)
}

/// `{service, mode, expectStatus, viewport?}` JSON → pageChecks 모양 JSON
#[napi]
pub fn gate_auto_page_check(config_json: String, route_path: String) -> Result<String> {
    Ok(out(&gh::auto_page_check(&input(&config_json, "자동 페이지 설정")?, &route_path)))
}

#[napi]
pub fn gate_contains_api_text(text: String, value: String) -> bool {
    gh::contains_api_text(&text, &value)
}

#[napi]
pub fn gate_contains_api_number(text: String, value: f64) -> bool {
    gh::contains_api_number(&text, value)
}

#[napi]
pub fn gate_missing_api_value(service: String, json_path: String, value_text: Option<String>, value_number: Option<f64>, page_path: String) -> String {
    gh::missing_api_value(&service, &json_path, value_text.as_deref(), value_number, &page_path)
}

/// finding: `{text, visible, problem?}`. 알 수 없는 문제 종류는 던진다
#[napi]
pub fn gate_viewport_problem_text(finding_json: String, width: f64, height: f64) -> Result<String> {
    fail(gh::viewport_problem_text_for(&input(&finding_json, "화면 글자 결과")?, width, height))
}

/// `{expected:[{key,text}], report: null | {width,height,findings:[{key,text,visible,problem?}]}}` JSON → 문제 문구 목록
#[napi]
pub fn gate_viewport_problems(input_json: String) -> Result<Vec<String>> {
    fail(gh::viewport_problems(&input(&input_json, "첫 화면 글자 판정 입력")?))
}

#[napi]
pub fn gate_missing_all_text(values: Vec<String>) -> String {
    gh::missing_all_text(&values)
}

#[napi]
pub fn gate_missing_any_text(values: Vec<String>) -> String {
    gh::missing_any_text(&values)
}

#[napi]
pub fn gate_dynamic_probe_data_hint(probed_id: String) -> String {
    gh::dynamic_probe_data_hint(&probed_id)
}

/// 동적 세그먼트인 `split('/')` 조각의 번호
#[napi]
pub fn gate_dynamic_segments(page_file: String) -> Vec<f64> {
    gh::dynamic_segments(&page_file).into_iter().map(|i| i as f64).collect()
}

/// sampleParams는 `[[키, 값], …]`
#[napi]
pub fn gate_accepted_notes(spec_file: String, in_run_keys: Vec<String>, sample_params: Vec<Vec<String>>, in_run_sample_id_from: bool, from_service: Option<String>, from_path: Option<String>) -> Vec<String> {
    let params = sample_pairs(sample_params);
    let from = from_service.as_deref().zip(from_path.as_deref());
    gh::accepted_notes(&spec_file, &in_run_keys, &params, in_run_sample_id_from, from)
}

#[napi]
pub fn gate_uses_in_run_value(page_file: String, in_run_keys: Vec<String>, in_run_sample_id_from: bool, used_fallback_count: f64) -> bool {
    gh::uses_in_run_value(&page_file, &in_run_keys, in_run_sample_id_from, used_fallback_count as usize)
}

#[napi]
pub fn gate_sampled_values(page_file: String, sample_params: Vec<Vec<String>>) -> Option<String> {
    gh::sampled_values(&page_file, &sample_pairs(sample_params))
}

fn sample_pairs(entries: Vec<Vec<String>>) -> Vec<(String, String)> {
    entries.into_iter().filter_map(|mut entry| if entry.len() == 2 { let v = entry.pop()?; Some((entry.pop()?, v)) } else { None }).collect()
}

#[napi]
pub fn gate_strip_html(html: String) -> String {
    gh::strip_html(&html)
}

/// `[{stage, name, attempts, detail?}]` JSON
#[napi]
pub fn gate_format_failed_checks(checks_json: String) -> Result<String> {
    fail(gh::format_failed_checks(&input(&checks_json, "실패한 검사 목록")?))
}

#[napi(object)]
pub struct GateFingerprintJs {
    /// 같으면 같은 실패다
    pub key: String,
    /// 실패한 검사의 `단계/이름`(정규화한 글). 보이기 전에 TS가 길이를 줄인다
    pub checks: Vec<String>,
}

/// 게이트가 돌려보낸 결과 글에서 실패 지문을 만든다(ADR-268). 만들 수 없으면 null(반복으로 세지 않는다)
#[napi]
pub fn gate_failure_fingerprint(feedback: String) -> Option<GateFingerprintJs> {
    jangseung_guard::gate_repeat::fingerprint(&feedback).map(|fp| GateFingerprintJs { key: fp.key, checks: fp.checks })
}

/// `{successCount?: {exactly?, atMost?}, allStatusIn?: number[]}` JSON
#[napi]
pub fn gate_describe_concurrency_expect(expect_json: String) -> Result<String> {
    fail(gh::describe_concurrency_expect(&input(&expect_json, "동시 요청 기대")?))
}

/// 동시 요청 확인의 `readJsonPath`(ADR-195 4f A5b-2). `text`·`json_path`·`equals_json`은 `encodeLoneSurrogates`한 글자다.
/// 돌려주는 값: `{ shown, equal }`(`shown`은 `JSON.stringify(actual)` 또는 `undefined`라는 글자, `equal`은 `actual === equals`) 또는 JSON이 너무 깊어 읽지 못했으면 `{ tooDeep: true }`.
/// 시험이 JS `readJsonPath`와 견주려고 부른다
#[napi]
pub fn gate_read_json_path(text: String, json_path: String, equals_json: String) -> Result<String> {
    let equals = input(&equals_json, "기대 값")?;
    let out = match gh::read_json_path(&text, &json_path) {
        Ok(value) => js_json::object(vec![("shown", Some(JsValue::Str(value.display()))), ("equal", Some(JsValue::Bool(value.strict_equals(&equals))))]),
        Err(_) => js_json::object(vec![("tooDeep", Some(JsValue::Bool(true)))]),
    };
    Ok(js_json::stringify(&out))
}

// ── agent: 작업 공간의 막는 검사(3단계 3w). TS 껍데기: packages/agent/src/workspace.ts
use jangseung_guard::workspace_guard as wg;

/// 숨긴 이름(생성물 폴더·`.env` 계열)인가. 거부 목록이라 짝 없는 서로게이트가 U+FFFD로 합쳐져도 더 막을 뿐이다
#[napi]
pub fn workspace_is_denied(segment: String) -> bool {
    wg::is_denied(&segment)
}

#[napi]
pub fn workspace_is_secret_file(file: String) -> bool {
    wg::is_secret_file(&file)
}

/// `path.relative(root, target)`의 결과가 안쪽인가. 허용 목록이라 TS가 `encodeLoneSurrogates`한 글자를 보낸다
#[napi]
pub fn workspace_is_inside(relative: String, backslash_sep: bool) -> bool {
    wg::is_inside_relative(&relative, backslash_sep)
}

/// 0 없음, 1 절대 경로, 2 쓸 수 없는 글자
#[napi]
pub fn workspace_input_problem(file: String, backslash_sep: bool, external: bool) -> u32 {
    u32::from(wg::input_problem(&file, backslash_sep, external))
}

// ── agent: 워크플로 판정(3단계 3v). 트레일러 만들기·읽기, 단계, 릴리스 조건 판정, 검토, 확인 요약. 형 변환만 한다.
// TS 껍데기: packages/agent/src/workflow.ts, packages/agent/src/checkpoints.ts

use jangseung_guard::workflow as wf;

#[napi]
pub fn workflow_format_passed_trailer(stages: Vec<String>) -> String {
    wf::format_workflow_trailer(&stages)
}

#[napi]
pub fn workflow_format_verify_trailer(mode: String) -> String {
    wf::format_verify_trailer(&mode)
}

#[napi]
pub fn workflow_format_incomplete_trailer(reason: String) -> String {
    wf::format_incomplete_trailer(&reason)
}

#[napi]
pub fn workflow_parse_passed_trailer(values: Vec<String>) -> Option<Vec<String>> {
    wf::parse_workflow_trailer_values(&values)
}

#[napi]
pub fn workflow_parse_verify_trailer(values: Vec<String>) -> Option<String> {
    wf::parse_verify_trailer_values(&values).map(str::to_owned)
}

#[napi]
pub fn workflow_parse_incomplete_trailer(values: Vec<String>) -> Option<String> {
    wf::parse_incomplete_trailer_values(&values).map(str::to_owned)
}

#[napi]
pub fn workflow_is_doc_checkpoint_path(file: String) -> bool {
    wf::is_doc_checkpoint_path(&file)
}

#[napi]
pub fn workflow_has_empty_passed_trailer(trailers: Vec<String>) -> bool {
    wf::has_empty_passed_trailer(&trailers)
}

#[napi]
pub fn workflow_has_docs_verify_trailer(trailers: Vec<String>) -> bool {
    wf::has_docs_verify_trailer(&trailers)
}

#[napi]
pub fn workflow_stages(required: Option<Vec<String>>, page_checks: u32, tests: u32, concurrency_checks: u32, load_checks: u32) -> Vec<String> {
    wf::workflow_stages(required.as_deref(), page_checks as usize, tests as usize, concurrency_checks as usize, load_checks as usize)
}

#[napi]
pub fn workflow_missing_verification_stages(stages: Vec<String>, passed: Vec<String>) -> Vec<u32> {
    wf::missing_verification_stages(&stages, &passed).into_iter().map(|index| index as u32).collect()
}

#[napi]
pub fn workflow_protected_paths(protected: Option<Vec<String>>, evaluation_assets: Option<Vec<String>>) -> Vec<String> {
    wf::protected_paths_for(protected.as_deref().unwrap_or(&[]), evaluation_assets.as_deref().unwrap_or(&[]))
}

#[napi]
pub fn workflow_max_turns(json: String) -> Result<String> {
    fail(wf::max_turns_json(&json))
}

#[napi]
pub fn workflow_review_changes(json: String) -> Result<String> {
    fail(wf::review_changes_json(&json))
}

/// `git diff --name-status -z -M` 출력 → `{entries:[{status,path,from?,scan}]}`. 어긋난 출력은 던진다(이슈 #1436)
#[napi]
pub fn workflow_test_change_entries(output: String) -> Result<String> {
    fail(jangseung_guard::test_weakening::parse_name_status_json(&output))
}

/// `git diff -U0` 출력 → 파일별로 더해진 줄(`string[][]`). 파일 수가 `expected`와 다르면 던진다(이슈 #1436)
#[napi]
pub fn workflow_test_change_added_lines(patch: String, expected: u32) -> Result<String> {
    fail(jangseung_guard::test_weakening::added_lines_json(&patch, expected as usize))
}

#[napi]
pub fn workflow_uncovered_change_warnings(json: String) -> Result<String> {
    fail(wf::uncovered_change_warnings_json(&json))
}

#[napi]
pub fn workflow_format_checked_coverage(json: String, declared_check_name: String) -> Result<String> {
    fail(wf::format_checked_coverage_json(&json, &declared_check_name))
}

// ── 작업 계획·요구사항 검증 기록 무결성(ADR-191 3단계 3x). 막는 판정이다. TS 껍데기: packages/agent/src/{task-plan,requirement-integrity}.ts
// 글자는 TS가 `encodeLoneSurrogates`해서 보내고 결과의 글자는 TS가 `decodeLoneSurrogates`로 푼다. 어긋난 모양의 입력은 던진다
use jangseung_guard::{requirement_integrity as rint, task_plan as tp};

/// `{maxLanes, maxTasks, warnings}` JSON. 값이 없으면 null
#[napi]
pub fn task_plan_limits(max_lanes: Option<String>, max_tasks: Option<String>) -> String {
    let (lanes, tasks, warnings) = tp::plan_limits(max_lanes.as_deref(), max_tasks.as_deref());
    serde_json::json!({ "maxLanes": lanes, "maxTasks": tasks, "warnings": warnings }).to_string()
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanTaskInput {
    id: String,
    #[serde(default)]
    depends_on: Vec<String>,
    backend: Option<String>,
    model: Option<String>,
    paths: Vec<String>,
}

/// `tasks_json`은 `[{id, dependsOn, backend?, model?, paths}]`(글자는 인코딩한 것). `{error}` 또는 `{lanes: [{id, tasks: [순번], paths}]}` JSON
#[napi]
pub fn task_plan_lanes(tasks_json: String, max_tasks: f64, max_lanes: f64, backslash_sep: bool) -> Result<String> {
    let inputs: Vec<PlanTaskInput> = parse::<Vec<PlanTaskInput>>(&tasks_json, "작업 계획")?;
    let tasks: Vec<tp::PlanTask> = inputs.into_iter().map(|t| tp::PlanTask { id: t.id, depends_on: t.depends_on, backend: t.backend, model: t.model, paths: t.paths }).collect();
    Ok(match tp::plan_lanes(&tasks, max_tasks, max_lanes, backslash_sep) {
        Err(message) => serde_json::json!({ "error": message }),
        Ok(lanes) => serde_json::json!({ "lanes": lanes.into_iter().map(|l| serde_json::json!({ "id": l.id, "tasks": l.tasks, "paths": l.paths })).collect::<Vec<_>>() }),
    }
    .to_string())
}

/// 명세 파일의 문제를 모두 모은다. `tasks_json`은 `task_plan_lanes`와 같은 꼴이고 `reserved`는 아무 작업도 고치지 못하는 파일이다. `[{task?: 입력 순번, message}]` JSON
#[napi]
pub fn task_plan_problems(tasks_json: String, reserved: Vec<String>, max_tasks: f64, max_lanes: f64, backslash_sep: bool) -> Result<String> {
    let inputs: Vec<PlanTaskInput> = parse::<Vec<PlanTaskInput>>(&tasks_json, "작업 명세")?;
    let tasks: Vec<tp::PlanTask> = inputs.into_iter().map(|t| tp::PlanTask { id: t.id, depends_on: t.depends_on, backend: t.backend, model: t.model, paths: t.paths }).collect();
    let problems = tp::plan_problems(&tasks, &reserved, max_tasks, max_lanes, backslash_sep);
    Ok(serde_json::Value::from(problems.into_iter().map(|p| serde_json::json!({ "task": p.task, "message": p.message })).collect::<Vec<_>>()).to_string())
}

/// `file`·`paths`는 TS가 `encodeLoneSurrogates`한 글자
#[napi]
pub fn task_plan_is_in_scope(file: String, paths: Vec<String>, backslash_sep: bool) -> bool {
    tp::is_in_scope(&file, &paths, backslash_sep)
}

fn diff_json(diff: &rint::Diff) -> String {
    serde_json::to_string(diff).expect("직렬화")
}

/// `{forged, removed, tampered}` JSON. `*Effective`·`afterIds`는 TS가 `parseRequirementsMarkdown`으로 읽은 id 목록(인코딩한 글자)
#[napi]
pub fn req_integrity_diff(before: Option<String>, after: Option<String>, before_effective: Vec<String>, after_effective: Vec<String>, after_ids: Vec<String>) -> String {
    diff_json(&rint::diff_verification_records(before.as_deref(), after.as_deref(), &before_effective, &after_effective, &after_ids))
}

#[napi]
pub fn req_integrity_has_tamper(diff_json: String) -> Result<bool> {
    Ok(rint::has_verification_tamper(&parse::<rint::Diff>(&diff_json, "검증 기록 변화")?))
}

#[napi]
pub fn req_integrity_describe_tamper(diff_json: String) -> Result<Vec<String>> {
    Ok(rint::describe_verification_tamper(&parse::<rint::Diff>(&diff_json, "검증 기록 변화")?))
}

#[napi]
pub fn req_integrity_describe_removed(diff_json: String) -> Result<Vec<String>> {
    Ok(rint::describe_removed_verifications(&parse::<rint::Diff>(&diff_json, "검증 기록 변화")?))
}

#[napi]
pub fn req_integrity_tampered_ids(diff_json: String) -> Result<Vec<String>> {
    Ok(rint::tampered_requirement_ids(&parse::<rint::Diff>(&diff_json, "검증 기록 변화")?))
}

/// `{unchanged: true}` · `{needsIds: 글}`(그 글의 요구사항 id 목록을 `textIds`로 주고 다시 부른다) · `{text}` JSON
#[napi]
pub fn req_integrity_restore(before: Option<String>, after: String, before_effective: Vec<String>, after_effective: Vec<String>, after_ids: Vec<String>, text_ids: Option<Vec<String>>) -> String {
    match rint::restore_verification_records(before.as_deref(), &after, &before_effective, &after_effective, &after_ids, text_ids.as_deref()) {
        rint::Restore::Unchanged => serde_json::json!({ "unchanged": true }),
        rint::Restore::NeedsIds(text) => serde_json::json!({ "needsIds": text }),
        rint::Restore::Text(text) => serde_json::json!({ "text": text }),
    }
    .to_string()
}

/// `[{stage, name, ok, attempts, detail}]` JSON
#[napi]
pub fn req_integrity_review(before: Option<String>, after: Option<String>, before_effective: Vec<String>, after_effective: Vec<String>, after_ids: Vec<String>) -> String {
    serde_json::to_string(&rint::review_requirement_records(before.as_deref(), after.as_deref(), &before_effective, &after_effective, &after_ids)).expect("직렬화")
}

// ── agent: 요구사항 추적표와 시험 파일 훑기(3단계 3z). TS 껍데기: packages/agent/src/requirements.ts
use jangseung_guard::requirements_trace as rt;

/// 시험 파일 하나에서 뽑은 것(JSON). 시험 파일이 아니면 null. 이름·경로는 TS가 `encodeLoneSurrogates`해서 보낸다
#[napi]
pub fn req_trace_file_index(path: String, content: String) -> Result<Option<String>> {
    Ok(fail(rt::file_index(&path, &content))?.map(|index| out(&index.to_value())))
}

fn indexes_input(indexes_json: &str) -> Result<Vec<rt::IndexedFile>> {
    // `[index | null]`을 `[{ path, index }]`로 읽는다(경로는 결과에서 TS가 자리로 찾으므로 여기서는 쓰지 않는다)
    let parsed = input(indexes_json, "시험 파일 색인")?;
    let items = match &parsed {
        JsValue::Arr(items) => items,
        _ => return Err(Error::from_reason("시험 파일 색인은 배열이어야 합니다")),
    };
    items
        .iter()
        .map(|item| match item {
            JsValue::Null => Ok(rt::IndexedFile { path: String::new(), index: None }),
            other => fail(rt::FileIndex::from_value(other)).map(|index| rt::IndexedFile { path: String::new(), index: Some(index) }),
        })
        .collect()
}

/// `[[파일 자리, 이름]]`
#[napi]
pub fn req_trace_scan_requirement(indexes_json: String, id: String) -> Result<String> {
    Ok(out(&rt::found_value(&rt::scan_for_requirement_id(&indexes_input(&indexes_json)?, &id))))
}

fn trace_array<'a>(params: &'a JsValue, key: &str) -> Result<&'a [JsValue]> {
    match params.prop(key) {
        Some(JsValue::Arr(items)) => Ok(items),
        _ => Err(Error::from_reason(format!("{key}은(는) 배열이어야 합니다"))),
    }
}

fn trace_run_rows(params: &JsValue) -> Result<&[JsValue]> {
    match params.prop("testRunRows") {
        None | Some(JsValue::Null) => Ok(&[]),
        Some(JsValue::Arr(items)) => Ok(items),
        _ => Err(Error::from_reason("testRunRows는 배열이어야 합니다")),
    }
}

/// `{ requirement, checkpoints, testFiles: [{ path, index }], gateChecks, testRunRows, parentEvidence }` → 시나리오 id 목록
#[napi]
pub fn req_trace_unverified_scenario_ids(params_json: String) -> Result<String> {
    let params = input(&params_json, "시나리오 확인 입력")?;
    let files = fail(rt::indexed_files(params.prop("testFiles")))?;
    let requirement = params.prop("requirement").ok_or_else(|| Error::from_reason("requirement가 없습니다"))?;
    let parent = params.prop("parentEvidence").ok_or_else(|| Error::from_reason("parentEvidence가 없습니다"))?;
    let ids = fail(rt::find_unverified_scenario_ids(requirement, trace_array(&params, "checkpoints")?, &files, trace_array(&params, "gateChecks")?, trace_run_rows(&params)?, parent))?;
    Ok(out(&JsValue::Arr(ids)))
}

use jangseung_guard::static_shadow as ss;

/// 고정 경로와 겹치는지(3단계 3aa)의 한 단계. `input_json`은 `{servicePath, pageFile, values, check, maxFolders}`, `known_json`은 지금까지 읽은
/// `{lstat: {경로: missing|error|link|dir|other}, readdir: {폴더: null | [[이름, l|d|f]]}}`(경로는 프로젝트 루트 기준 상대 경로).
/// `{need: {kind: "lstat"|"readdir", path}}`(읽고 다시 부른다) · `{shadows: [{name, where}]}` · `{unknown: 메시지}` JSON
#[napi]
pub fn static_shadow_step(input_json: String, known_json: String) -> Result<String> {
    let input = parse::<ss::Input>(&input_json, "고정 경로 확인 입력")?;
    let known = parse::<ss::Known>(&known_json, "읽은 폴더 목록")?;
    Ok(match ss::step(&input, &known) {
        ss::Step::Need(ss::Need::Lstat(path)) => serde_json::json!({ "need": { "kind": "lstat", "path": path } }),
        ss::Step::Need(ss::Need::Readdir(path)) => serde_json::json!({ "need": { "kind": "readdir", "path": path } }),
        ss::Step::Shadows(shadows) => serde_json::json!({ "shadows": shadows.into_iter().map(|s| serde_json::json!({ "name": s.name, "where": s.place })).collect::<Vec<_>>() }),
        ss::Step::Unknown(message) => serde_json::json!({ "unknown": message }),
    }
    .to_string())
}

// ── agent: 로컬 CLI 러너의 실행 파일 고르기·판정·사용량(ADR-191 3단계 3ac). TS 껍데기: packages/agent/src/claude-cli-process.ts, claude-code-runner.ts
use jangseung_guard::runner_judge as rj;
use jangseung_io::cli_command as cli_cmd;

/// 통과하면 `{ path }`(그 글자를 그대로 spawn에 쓴다), 못 찾으면 `{ reason }`. PATH·루트의 파일 상태는 여기서 읽는다(확인한 경로 = 띄울 경로)
#[napi]
pub fn cli_resolve_command(command: String, path_value: Option<String>, forbidden_root: Option<String>) -> String {
    let result = cli_cmd::resolve_cli_command(&command, path_value.as_deref(), forbidden_root.as_deref());
    out(&match result {
        Ok(path) => js_json::object(vec![("path", Some(JsValue::str(path)))]),
        Err(reason) => js_json::object(vec![("reason", Some(JsValue::str(reason)))]),
    })
}

#[napi]
pub fn cli_child_path(value: String, forbidden_root: Option<String>) -> String {
    cli_cmd::child_path(&value, forbidden_root.as_deref())
}

/// 입력은 result 메시지의 `{ subtype, is_error, result, stop_reason, errors }`(encodeNative한 JSON). 실패가 아니면 null
#[napi]
pub fn runner_describe_result_failure(message_json: String) -> Result<Option<String>> {
    Ok(rj::describe_result_failure(&input(&message_json, "결과 메시지")?))
}

/// 입력은 init 메시지의 `{ mcp_servers, mcp_server_errors }`(encodeNative한 JSON). 연결됐으면 null
#[napi]
pub fn runner_mcp_setup_failure(message_json: String, server: String) -> Result<Option<String>> {
    Ok(rj::mcp_setup_failure(&input(&message_json, "init 메시지")?, &server))
}

#[napi]
pub fn runner_no_result_message(has_exit: bool, error_message: Option<String>, signal: Option<String>, code: Option<f64>, stderr: String) -> String {
    rj::no_result_message(has_exit, error_message.as_deref(), signal.as_deref(), code, &stderr)
}

/// 입력은 result의 `modelUsage`(encodeNative한 JSON, 없으면 `null`). 결과 `{ total: AgentUsage, byModel: Record<string, AgentUsage> }`. null 항목이 있으면 던진다(옛 TS도 던졌다)
#[napi]
pub fn runner_usage_of(model_usage_json: String) -> Result<String> {
    let value = input(&model_usage_json, "modelUsage")?;
    let (total, by_model) = fail(rj::usage_of(Some(&value)))?;
    Ok(out(&js_json::object(vec![("total", Some(total.to_value())), ("byModel", Some(rj::by_model_value(&by_model)))])))
}

// ── agent: 요구사항 문서 읽기·쓰기(3단계 3ab). TS 껍데기: packages/agent/src/requirements.ts. 글자는 모두 TS가 `encodeLoneSurrogates`한 것이고 결과도 같은 인코딩이다
use jangseung_guard::requirements_markdown as rmd;

/// `{drafts, jsonBlock, assumptions, manualSteps}`(`encodeNative`와 같은 표기의 JSON). zod 검증 앞의 초안과 첫 JSON 블록의 글자. 던지지 않는다
#[napi]
pub fn req_md_parse_body(raw: String) -> String {
    out(&rmd::parse_body(&raw).to_value())
}

/// `requirements`는 몸통에서 읽어 zod가 검증한 목록, `stored`는 JSON 블록에서 zod가 검증한 요구사항 목록. 합친 목록 JSON
#[napi]
pub fn req_md_merge(requirements_json: String, stored_json: String) -> Result<String> {
    let requirements = input(&requirements_json, "요구사항 목록")?;
    let stored = input(&stored_json, "JSON 블록의 요구사항 목록")?;
    Ok(out(&fail(rmd::merge_stored(&requirements, &stored))?))
}

/// `{requirements, statusById, assumptions, manualSteps}`(encodeNative) → 마크다운. 모양이 어긋나면 던진다
#[napi]
pub fn req_md_serialize(input_json: String) -> Result<String> {
    fail(rmd::serialize(&input(&input_json, "요구사항 문서 입력")?))
}

// ── agent: 작은 판정 모음(3단계 3af). 형 변환만 한다. 이름·글은 껍데기가 encodeLoneSurrogates해서 보내고 결과 글에서 되돌린다.
use jangseung_guard::{database_branches, task_graph};

/// 덤프 바이트를 조각으로 먹이면 해시에 넣을 바이트를 돌려준다. `\restrict`·`\unrestrict` 줄을 빼고 줄 끝 글자는 그대로 둔다(줄을 통째로 쥐지 않는다)
#[napi]
pub struct NativeDumpNormalizer {
    inner: database_branches::DumpNormalizer,
}

#[napi]
impl NativeDumpNormalizer {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self { inner: database_branches::DumpNormalizer::new() }
    }

    #[napi]
    pub fn feed(&mut self, chunk: Buffer) -> Buffer {
        self.inner.feed(&chunk).into()
    }

    #[napi]
    pub fn finish(&mut self) -> Buffer {
        self.inner.finish().into()
    }
}

/// 되돌릴 덤프를 먼저 넣어 볼 임시 DB 이름. 입력·결과 모두 인코딩한 글자
#[napi]
pub fn agent_restore_database_name(encoded_name: String) -> String {
    database_branches::restore_database_name(&encoded_name)
}

/// 임시 덤프 파일 이름 목록 → 같은 길이의 pid(우리가 쓰는 꼴이 아니면 null). 지우는 코드라 모르는 이름은 null(지우지 않는다)
#[napi]
pub fn agent_temp_dump_pids(names: Vec<String>) -> Vec<Option<u32>> {
    names.iter().map(|name| database_branches::stale_temp_pid(name)).collect()
}

/// `[{ id, dependsOn }]`(id는 인코딩한 글자) → 실행할 수 없는 꼴이면 TaskGraphError 메시지(인코딩한 글자), 아니면 null. 모양이 어긋난 입력은 던진다
#[napi]
pub fn agent_task_graph_error(nodes_json: String) -> Result<Option<String>> {
    let value = input(&nodes_json, "작업 그래프")?;
    let JsValue::Arr(items) = value else { return Err(Error::from_reason("작업 그래프는 배열이어야 합니다")) };
    let mut nodes = Vec::with_capacity(items.len());
    for item in &items {
        let id = match item.prop("id") {
            Some(JsValue::Str(id)) => id.clone(),
            _ => return Err(Error::from_reason("작업 id는 문자열이어야 합니다")),
        };
        let depends_on = match item.prop("dependsOn") {
            None => Vec::new(),
            Some(JsValue::Arr(deps)) => deps
                .iter()
                .map(|dep| match dep {
                    JsValue::Str(s) => Ok(s.clone()),
                    _ => Err(Error::from_reason("의존성 id는 문자열이어야 합니다")),
                })
                .collect::<Result<Vec<_>>>()?,
            Some(_) => return Err(Error::from_reason("dependsOn은 배열이어야 합니다")),
        };
        nodes.push(task_graph::Node { id, depends_on });
    }
    Ok(task_graph::validate(&nodes))
}

// ── agent: 요구사항 모델 답 읽기(3단계 3ad). TS 껍데기: packages/agent/src/requirements.ts, task-plan.ts. 글자는 모두 TS가 `encodeLoneSurrogates`한 것이고 결과도 같은 인코딩이다
use jangseung_guard::requirements_replies as rrp;

/// 답에서 `JSON.parse`에 건넬 글자와 `jsonrepair`에 건넬 글자(둘). `{`가 없으면 빈 배열
#[napi]
pub fn req_reply_extract_json(text: String) -> Vec<String> {
    rrp::extract_reply_json(&text).map_or_else(Vec::new, |(candidate, tail)| vec![candidate, tail])
}

use jangseung_guard::yaml;

/// spec의 YAML 읽기(ADR-197). `kind`는 `"value"`(`json`이 값, `JSON.parse`+`decodeNative`로 읽는다)·`"syntax"`(문법 오류 또는 JS `yaml`도 실패하는 입력)·`"unsupported"`(지원하지 않는 꼴) 중 하나. 줄·칸은 1부터, 모르면 0
#[napi(object)]
pub struct YamlParseOut {
    pub kind: String,
    pub json: Option<String>,
    pub message: Option<String>,
    pub line: u32,
    pub col: u32,
}

#[napi]
pub fn yaml_parse(text: String, merge: bool) -> YamlParseOut {
    // 읽다가 패닉이 나도 값으로 이어지지 않게 지원하지 않는 꼴로 돌려준다(닫는 쪽)
    let outcome = std::panic::catch_unwind(|| yaml::parse(&text, merge))
        .unwrap_or_else(|_| yaml::Outcome::Unsupported { reason: "읽는 중 내부 오류가 났습니다".to_owned(), line: 0, col: 0 });
    match outcome {
        yaml::Outcome::Value(json) => YamlParseOut { kind: "value".to_owned(), json: Some(json), message: None, line: 0, col: 0 },
        yaml::Outcome::Syntax { message, line, col } => YamlParseOut { kind: "syntax".to_owned(), json: None, message: Some(message), line: line as u32, col: col as u32 },
        yaml::Outcome::Unsupported { reason, line, col } => YamlParseOut { kind: "unsupported".to_owned(), json: None, message: Some(reason), line: line as u32, col: col as u32 },
    }
}

// ── agent: 작업 공간의 파일 시스템 I/O(ADR-195 4f A3). TS 껍데기: packages/agent/src/workspace.ts·change-tracker.ts.
// 판정과 syscall은 jangseung-io::workspace_io가 한다. 여기는 형 변환과 스레드 접착만 한다.
// 실패는 거절된 Error의 message로 온다: `LINK`·`OUTSIDE`·`DENIED`·`MISSING`·`NOT_REGULAR`·`TOO_LARGE:<크기>`·`OS:<오류 이름>`·`OTHER:<글>`
use jangseung_io::workspace_io as wio;

fn wio_error(failure: wio::Failure) -> Error {
    Error::from_reason(failure.code())
}

/// 읽은 결과. `kind`는 `"missing"`·`"bytes"`·`"irregular"`
#[napi(object)]
pub struct WorkspaceFileRead {
    pub kind: String,
    pub content: Option<Buffer>,
    pub complete: Option<bool>,
    pub reason: Option<String>,
}

fn file_read_js(read: wio::FileRead) -> WorkspaceFileRead {
    match read {
        wio::FileRead::Missing => WorkspaceFileRead { kind: "missing".to_owned(), content: None, complete: None, reason: None },
        wio::FileRead::Bytes { content, complete } => WorkspaceFileRead { kind: "bytes".to_owned(), content: Some(Buffer::from(content)), complete: Some(complete), reason: None },
        wio::FileRead::Irregular(reason) => WorkspaceFileRead { kind: "irregular".to_owned(), content: None, complete: None, reason: Some(reason) },
    }
}

/// 경로로 열되 마지막 조각이 링크면 따라가지 않고, 일반 파일이고 상한 이하일 때만 읽는다(동기)
#[napi]
pub fn workspace_read_regular_file(absolute: String, max_bytes: f64) -> WorkspaceFileRead {
    file_read_js(wio::read_regular_file(std::path::Path::new(&absolute), max_bytes))
}

/// 루트 기준 경로의 파일을 읽는다. 경로의 어느 조각도 링크를 따라가지 않는다(동기)
#[napi]
pub fn workspace_read_project_file(root: String, relative: String, max_bytes: f64) -> WorkspaceFileRead {
    file_read_js(wio::read_project_file(std::path::Path::new(&root), &relative, max_bytes))
}

/// 경로가 다룰 수 있는 곳인지 보고 저장된 이름(루트 기준, `/`로 이은 것)을 돌려준다
#[napi]
pub async fn workspace_resolve(root: String, relative: String, must_exist: bool) -> Result<String> {
    blocking(move || wio::resolve(std::path::Path::new(&root), &relative, must_exist)).await?.map_err(wio_error)
}

#[napi(object)]
pub struct WorkspaceDirEntry {
    pub name: String,
    /// `"file"`·`"dir"`·`"link"`·`"other"`
    pub kind: String,
}

#[napi]
pub async fn workspace_read_dir(root: String, relative: String) -> Result<Vec<WorkspaceDirEntry>> {
    let entries = blocking(move || wio::read_dir(std::path::Path::new(&root), &relative)).await?.map_err(wio_error)?;
    Ok(entries.into_iter().map(|entry| WorkspaceDirEntry { name: entry.name, kind: entry.kind.as_str().to_owned() }).collect())
}

#[napi(object)]
pub struct WorkspaceStat {
    pub kind: String,
    pub size: f64,
}

#[napi]
pub async fn workspace_lstat(root: String, relative: String) -> Result<WorkspaceStat> {
    let stat = blocking(move || wio::lstat(std::path::Path::new(&root), &relative)).await?.map_err(wio_error)?;
    Ok(WorkspaceStat { kind: stat.kind.as_str().to_owned(), size: stat.size as f64 })
}

#[napi]
pub async fn workspace_read_file(root: String, relative: String, max_bytes: Option<f64>) -> Result<Buffer> {
    let bytes = blocking(move || wio::read_file(std::path::Path::new(&root), &relative, max_bytes)).await?.map_err(wio_error)?;
    Ok(Buffer::from(bytes))
}

#[napi]
pub async fn workspace_write_file(root: String, relative: String, data: Buffer, make_dirs: bool) -> Result<()> {
    let data = data.to_vec();
    blocking(move || wio::write_file(std::path::Path::new(&root), &relative, &data, make_dirs)).await?.map_err(wio_error)
}

/// `workspace_write_file`과 같되 숨긴 이름을 거르지 않는다(프로젝트가 저장소의 `build/…` 같은 폴더 아래에 있을 수 있다)
#[napi]
pub async fn workspace_write_project_file(root: String, relative: String, data: Buffer, make_dirs: bool) -> Result<()> {
    let data = data.to_vec();
    blocking(move || wio::write_project_file(std::path::Path::new(&root), &relative, &data, make_dirs)).await?.map_err(wio_error)
}

/// 파일 끝에 덧붙인다. 여는 방법은 `workspace_write_project_file`과 같다
#[napi]
pub async fn workspace_append_project_file(root: String, relative: String, data: Buffer, make_dirs: bool) -> Result<()> {
    let data = data.to_vec();
    blocking(move || wio::append_project_file(std::path::Path::new(&root), &relative, &data, make_dirs)).await?.map_err(wio_error)
}

#[napi]
pub async fn workspace_remove_file(root: String, relative: String) -> Result<()> {
    blocking(move || wio::remove_file(std::path::Path::new(&root), &relative)).await?.map_err(wio_error)
}

/// 변경 감지용 지문(파일마다 한 개, 넘긴 순서대로)
#[napi]
pub async fn workspace_fingerprints(root: String, files: Vec<String>) -> Result<Vec<String>> {
    blocking(move || files.iter().map(|file| wio::fingerprint(std::path::Path::new(&root), file)).collect()).await
}

/// 보호 경로 파일의 쓰기 직전 고정값(ADR-196). 고정과 비교가 같은 Rust 읽기를 쓴다
#[napi]
pub struct WorkspacePinStore {
    inner: std::sync::Mutex<wio::PinStore>,
}

#[napi]
impl WorkspacePinStore {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self { inner: std::sync::Mutex::new(wio::PinStore::new()) }
    }

    #[napi]
    pub fn contains(&self, relative: String) -> bool {
        self.inner.lock().map(|pins| pins.contains(&relative)).unwrap_or(true)
    }

    #[napi]
    pub fn pin(&self, root: String, relative: String) {
        if let Ok(mut pins) = self.inner.lock() {
            pins.pin(std::path::Path::new(&root), &relative);
        }
    }

    #[napi]
    pub fn pin_unpinned(&self, relative: String, reason: String) {
        if let Ok(mut pins) = self.inner.lock() {
            pins.pin_unpinned(&relative, &reason);
        }
    }

    /// 고정값이 있고 지금 내용이 바이트까지 같은 파일. 잠금을 얻지 못하면 하나도 같다고 하지 않는다(열린 쪽 판정이라 모르면 아니다)
    #[napi]
    pub fn restored(&self, root: String, files: Vec<String>) -> Vec<String> {
        self.inner.lock().map(|pins| pins.restored(std::path::Path::new(&root), &files)).unwrap_or_default()
    }
}

impl Default for WorkspacePinStore {
    fn default() -> Self {
        Self::new()
    }
}

// ── 체크포인트 실행(ADR-195 4f A1): 바이트 그대로 돌려주는 실행과 `git archive | tar -x`
use jangseung_io::process_bytes;

/// `run_command`와 같되 stdin·stdout·stderr가 바이트다. 종료 코드는 신호로 죽으면 null, 띄우기 실패는 `spawnError`
#[napi(object)]
pub struct BytesResult {
    pub exit_code: Option<i32>,
    pub stdout: Buffer,
    pub stderr: Buffer,
    pub aborted: bool,
    pub overflowed: bool,
    pub spawn_error: Option<String>,
}

// napi 인자 꼴을 `run_command`와 맞춘다(인자 배열, 환경, cwd, 상한, 신호)
#[allow(clippy::too_many_arguments)]
#[napi]
pub fn run_command_bytes(
    env: Env,
    bin: String,
    args: Vec<String>,
    input: Option<Buffer>,
    env_vars: Option<HashMap<String, String>>,
    cwd: Option<String>,
    max_buffer: u32,
    signal: Option<AbortSignal>,
) -> Result<AsyncBlock<BytesResult>> {
    let pairs = env_pairs(env_vars);
    let cancel = abort_notify(signal);
    let future = async move {
        let output = process_bytes::run_command_bytes(&bin, &args, input.as_deref(), pairs.as_deref(), cwd.as_deref(), cancel.notified(), max_buffer as usize).await;
        Ok(BytesResult {
            exit_code: output.exit_code,
            stdout: Buffer::from(output.stdout),
            stderr: Buffer::from(output.stderr),
            aborted: output.aborted,
            overflowed: output.overflowed,
            spawn_error: output.spawn_error,
        })
    };
    AsyncBlockBuilder::new(future).build(&env)
}

// ── 샌드박스 조율의 순수 도우미(ADR-195 4f A4a). 큰 구조는 JSON 문자열로 주고받는다(출력 해석 함수와 같은 규칙).
// TS 껍데기: packages/sandbox/src/docker/{compose-deps,compose-env,load-runner,free-port,compose-provider}.ts

use jangseung_guard::{compose_deps, compose_env, compose_helpers, load_runner};

#[napi]
pub fn parse_depends_on(config_json: String) -> Result<String> {
    Ok(out(&compose_deps::parse_depends_on(&input(&config_json, "compose 설정")?)))
}

#[napi]
pub fn start_waves(services: Vec<String>, depends_on_json: String) -> Result<Vec<Vec<String>>> {
    Ok(compose_deps::start_waves(&services, &input(&depends_on_json, "depends_on")?))
}

#[napi]
pub fn awaited_condition(service: String, later: Vec<String>, depends_on_json: String) -> Result<Option<String>> {
    Ok(compose_deps::awaited_condition(&service, &later, &input(&depends_on_json, "depends_on")?).map(str::to_owned))
}

/// 이름과 값은 같은 자리끼리 짝이다. 허용 목록을 거른 뒤 시크릿을 얹은 [이름, 값] 목록을 돌려준다
#[napi]
pub fn compose_environment(secret_names: Vec<String>, secret_values: Vec<String>, env_names: Vec<String>, env_values: Vec<String>) -> Result<Vec<Vec<String>>> {
    if secret_names.len() != secret_values.len() || env_names.len() != env_values.len() {
        return Err(Error::from_reason("환경 변수의 이름과 값 개수가 다릅니다"));
    }
    let secrets: Vec<(String, String)> = secret_names.into_iter().zip(secret_values).collect();
    let env: Vec<(String, String)> = env_names.into_iter().zip(env_values).collect();
    Ok(compose_env::compose_environment(&secrets, &env).into_iter().map(|(name, value)| vec![name, value]).collect())
}

#[napi]
pub fn load_threads(concurrent: f64, daemon_cpus: Option<f64>) -> f64 {
    load_runner::load_threads(concurrent, daemon_cpus)
}

#[napi]
pub fn load_run_args(name: String, network: String, sandbox_id: String, threads: f64, image: String) -> Vec<String> {
    load_runner::load_run_args(&load_runner::LoadRunPlan { name: &name, network: &network, sandbox_id: &sandbox_id, threads, image: &image })
}

#[napi]
pub fn load_config(request_json: String, port: f64, threads: f64) -> Result<String> {
    Ok(out(&fail(load_runner::load_config(&input(&request_json, "부하 요청")?, port, threads))?))
}

#[napi]
pub fn load_script(runner: String, config_json: String) -> String {
    load_runner::load_script(&runner, &config_json)
}

#[napi]
pub fn parse_load_output(stdout: String, requests: f64, concurrent: f64) -> Option<String> {
    load_runner::parse_load_output(&stdout, requests, concurrent).map(|value| out(&value))
}

#[napi]
pub fn is_port_bind_conflict(stderr: String) -> bool {
    compose_helpers::is_port_bind_conflict(&stderr)
}

#[napi]
pub fn docker_out_of_space() -> String {
    compose_helpers::DOCKER_OUT_OF_SPACE.to_owned()
}

/// 디스크 부족이면 덧붙일 안내 문구, 아니면 null. 원문은 TS가 그대로 들고 있으므로 돌려주지 않는다(짝 없는 서로게이트가 U+FFFD로 바뀌지 않게)
#[napi]
pub fn docker_out_of_space_note(text: String) -> Option<String> {
    compose_helpers::out_of_space_note(&text).map(str::to_owned)
}

#[napi(object)]
pub struct UpArgs {
    pub create: Vec<String>,
    pub services: Vec<String>,
    pub by_id: bool,
}

#[napi]
pub fn split_up_args(args: Vec<String>) -> UpArgs {
    let split = compose_helpers::split_up_args(&args);
    UpArgs { create: split.create, services: split.services, by_id: split.by_id }
}

#[napi]
pub fn sandbox_build_no_cache(value: Option<String>) -> bool {
    compose_helpers::sandbox_build_no_cache(value.as_deref())
}

/// 127.0.0.1에서 비어 있는 호스트 포트 하나. 40000~59999 대역에서 먼저 찾고, 막혀 있으면 OS 배정으로 돌아간다
#[napi]
pub async fn find_free_host_port() -> Result<u32> {
    let port = blocking(jangseung_io::host_port::find_free_host_port).await?.map_err(|e| io_error("빈 포트를 찾지 못했습니다", e))?;
    Ok(u32::from(port))
}

// ── 컨테이너 사후 확인과 확인한 컨테이너 시작(ADR-195 4f A4b) ──
// 판정은 jangseung-guard(container_verify), docker를 부르는 순서는 jangseung-io(container_verify)가 한다. 여기는 값 변환만 한다.
use jangseung_guard::container_verify as container_judge;
use jangseung_guard::git_mask as gm;
use jangseung_io::container_verify as cv;

#[napi(object)]
pub struct VerifyInputJs {
    pub docker_bin: String,
    pub env_vars: Option<HashMap<String, String>>,
    pub list_args: Vec<String>,
    pub project_root: String,
    pub cwd: String,
    pub project_name: String,
    pub sandbox_network: String,
    pub egress_network: String,
    pub edge_service: String,
    pub studio_caller: String,
    pub service_label: String,
    /// 서비스 → 마운트 계획(`MaskVolume[]`)의 JSON
    pub git_mask_json: String,
    /// 평가 자산 복사본(`{ path, source }[]`)의 JSON
    pub assets_json: String,
}

#[napi(object)]
pub struct VerifiedContainerJs {
    pub id: String,
    pub service: Option<String>,
    /// 확인할 때 이미 떠 있었는가. 시작 되돌리기가 이것은 멈추지 않는다(없으면 떠 있지 않았던 것)
    pub running: Option<bool>,
}

/// `kind`가 `verified`면 `containers`가 확인한 컨테이너다. 그 밖의 값은 실패이고 `containers`는 비어 있다
#[napi(object)]
pub struct VerifyResultJs {
    pub kind: String,
    pub containers: Vec<VerifiedContainerJs>,
    /// 실패한 docker 명령의 stderr 원문(가리기 전)
    pub stderr: Option<String>,
    pub detail: Option<String>,
    pub platform: bool,
    pub removal_failed: bool,
}

/// 만든 컨테이너를 시작하기 전에 확인한다(목록 → inspect → volume inspect → 판정 → 위반 컨테이너 지우기). 던지지 않고 결과로 돌려준다
#[napi]
pub fn verify_containers(env: Env, input: VerifyInputJs) -> Result<AsyncBlock<VerifyResultJs>> {
    let git_mask = gm::record_from_json(&parse::<serde_json::Value>(&input.git_mask_json, "마스크 계획")?).map_err(Error::from_reason)?;
    let assets: Vec<gm::AssetCopy> = parse(&input.assets_json, "평가 자산 복사본")?;
    let verify_input = cv::VerifyInput {
        docker_bin: input.docker_bin,
        env: env_pairs(input.env_vars),
        list_args: input.list_args,
        project_root: input.project_root,
        cwd: input.cwd,
        project_name: input.project_name,
        sandbox_network: input.sandbox_network,
        egress_network: input.egress_network,
        edge_service: input.edge_service,
        studio_caller: input.studio_caller,
        service_label: input.service_label,
        git_mask,
        assets,
    };
    AsyncBlockBuilder::new(async move {
        Ok(match cv::verify_containers(&verify_input).await {
            cv::VerifyOutcome::Verified(containers) => VerifyResultJs {
                kind: "verified".to_owned(),
                containers: containers.into_iter().map(|c| VerifiedContainerJs { id: c.id, service: c.service, running: Some(c.running) }).collect(),
                stderr: None,
                detail: None,
                platform: false,
                removal_failed: false,
            },
            cv::VerifyOutcome::Failed(failure) => VerifyResultJs {
                kind: failure.kind.as_str().to_owned(),
                containers: Vec::new(),
                stderr: failure.stderr,
                detail: failure.detail,
                platform: failure.kind.platform(),
                removal_failed: failure.removal_failed,
            },
        })
    })
    .build(&env)
}

#[napi(object)]
pub struct StartInputJs {
    pub docker_bin: String,
    pub env_vars: Option<HashMap<String, String>>,
    pub verified: Vec<VerifiedContainerJs>,
    pub services: Vec<String>,
    /// 서비스 → (의존 → 조건)의 JSON(`encodeNative`). 서비스가 둘 이상일 때만 쓴다
    pub depends_on_json: Option<String>,
    pub poll_ms: u32,
    pub wait_ms: u32,
}

#[napi(object)]
pub struct StartResultJs {
    pub missing: Vec<String>,
    pub aborted: bool,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// 확인한 컨테이너만 id로 시작한다. `signal`로 취소하면 기다림을 멈추고 `aborted`를 켠다
#[napi]
pub fn start_verified_containers(env: Env, input: StartInputJs, signal: Option<AbortSignal>) -> Result<AsyncBlock<StartResultJs>> {
    let depends_on = match &input.depends_on_json {
        Some(json) => Some(self::input(json, "depends_on")?),
        None => None,
    };
    let start_input = cv::StartInput {
        docker_bin: input.docker_bin,
        env: env_pairs(input.env_vars),
        verified: input.verified.into_iter().map(|c| cv::VerifiedContainer { id: c.id, service: c.service, running: c.running.unwrap_or(false) }).collect(),
        services: input.services,
        depends_on,
        poll_ms: u64::from(input.poll_ms),
        wait_ms: u64::from(input.wait_ms),
    };
    let cancel = Arc::new(cv::Cancel::default());
    if let Some(signal) = signal {
        let on_abort = cancel.clone();
        signal.on_abort(move || on_abort.cancel());
    }
    AsyncBlockBuilder::new(async move {
        let outcome = cv::start_verified(&start_input, &cancel).await;
        Ok(StartResultJs { missing: outcome.missing, aborted: outcome.aborted, exit_code: outcome.result.exit_code, stdout: outcome.result.stdout, stderr: outcome.result.stderr })
    })
    .build(&env)
}

/// 합친 마스크에서 평가 자산 볼륨만 고른다(JSON)
#[napi]
pub fn select_evaluation_asset_volumes(env: Env, volumes_json: String, assets_json: String, cwd: String) -> Result<AsyncBlock<String>> {
    let volumes: Vec<gm::MaskVolume> = parse(&volumes_json, "마스크 볼륨")?;
    let assets: Vec<gm::AssetCopy> = parse(&assets_json, "평가 자산 복사본")?;
    AsyncBlockBuilder::new(async move { Ok(serde_json::to_string(&cv::select_evaluation_asset_volumes(&volumes, &assets, &cwd).await).expect("직렬화")) }).build(&env)
}

/// 컨테이너의 실제 마운트에서 가림이 빠진 자리를 돌려준다. 모양을 몰라 확인하지 못하면 던진다(부르는 쪽이 통과로 읽지 않는다)
#[napi]
pub fn find_missing_masks(
    env: Env,
    project_root: String,
    mounts_json: String,
    volume_options_json: String,
    planned_json: String,
    tmpfs: Vec<String>,
    cwd: String,
) -> Result<AsyncBlock<Vec<String>>> {
    let mounts = container_judge::parse_mounts(&serde_json::json!({ "Mounts": parse::<serde_json::Value>(&mounts_json, "마운트 목록")? })).map_err(Error::from_reason)?;
    let volumes: HashMap<String, serde_json::Value> = parse(&volume_options_json, "볼륨 옵션")?;
    let planned: Vec<gm::MaskVolume> = parse(&planned_json, "평가 자산 계획")?;
    AsyncBlockBuilder::new(async move { cv::find_missing_masks(&project_root, &mounts, &volumes, &planned, &tmpfs, &cwd).await.map_err(Error::from_reason) }).build(&env)
}

// ── 컨테이너 만들기 반복과 .git 마스크 계산·override 쓰기(ADR-195 4f A4c-1) ──
// 판정은 jangseung-guard(up_loop), docker를 부르는 순서와 파일 쓰기는 jangseung-io(up_loop)가 한다. 여기는 값 변환만 한다.
// TS 껍데기: packages/sandbox/src/docker/up-loop.ts. 던지지 않고 결과(`kind`)로 돌려준다
use jangseung_guard::up_loop as up_judge;
use jangseung_io::up_loop as ul;

#[napi(object)]
pub struct ComposeRefJs {
    pub docker_bin: String,
    pub env_vars: Option<HashMap<String, String>>,
    pub project_root: String,
    pub compose_path: String,
    pub project_name: Option<String>,
}

fn compose_ref(js: ComposeRefJs) -> ul::ComposeRef {
    ul::ComposeRef { docker_bin: js.docker_bin, env: env_pairs(js.env_vars), project_root: js.project_root, compose_path: js.compose_path, project_name: js.project_name }
}

#[napi(object)]
pub struct UpInputJs {
    pub compose: ComposeRefJs,
    pub cwd: String,
    pub override_path: String,
    /// `buildOverride`의 입력(`encodeNative`)에서 `gitMask`만 뺀 것
    pub override_input_json: String,
    /// 지금 override 파일에 쓰여 있는 마스크(서비스 → `MaskVolume[]`)의 JSON
    pub mask_json: String,
    pub assets_json: String,
    pub args: Vec<String>,
    pub sandbox_network: String,
    pub egress_network: String,
    pub edge_service: String,
    pub studio_caller: String,
    pub service_label: String,
    pub poll_ms: u32,
    pub wait_ms: u32,
}

/// `kind`: `done`(exitCode·stdout·stderr) · `aborted` · `config-failed`(stderr) · `config-unparsed` · `mask-error`(message·detail·platform) ·
/// `override-build`(message) · `override-write`(message) · `verify`(verifyKind·phase·stderr·detail·platform·removalFailed) · `missing`(missing) ·
/// `deps-failed`(stderr) · `deps-unparsed` · `not-stable` · `ok`(load·compute·write의 성공). `maskJson`은 마지막에 쓴(또는 계산한) 마스크다
#[napi(object)]
pub struct UpResultJs {
    pub kind: String,
    pub mask_json: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub message: Option<String>,
    pub detail: Option<String>,
    pub platform: bool,
    pub verify_kind: Option<String>,
    pub phase: Option<String>,
    pub removal_failed: bool,
    pub missing: Vec<String>,
}

fn up_result(kind: &str, mask_json: String) -> UpResultJs {
    UpResultJs {
        kind: kind.to_owned(),
        mask_json,
        exit_code: 0,
        stdout: String::new(),
        stderr: String::new(),
        message: None,
        detail: None,
        platform: false,
        verify_kind: None,
        phase: None,
        removal_failed: false,
        missing: Vec::new(),
    }
}

fn load_problem_result(problem: ul::LoadProblem, mask_json: String) -> UpResultJs {
    match problem {
        ul::LoadProblem::ConfigFailed(stderr) => UpResultJs { stderr, ..up_result("config-failed", mask_json) },
        ul::LoadProblem::ConfigUnparsed => up_result("config-unparsed", mask_json),
        ul::LoadProblem::Mask(error) => UpResultJs { message: Some(error.message), detail: error.detail, platform: error.platform, ..up_result("mask-error", mask_json) },
    }
}

fn write_problem_result(problem: ul::WriteProblem, mask_json: String) -> UpResultJs {
    match problem {
        ul::WriteProblem::Build(message) => UpResultJs { message: Some(message), ..up_result("override-build", mask_json) },
        ul::WriteProblem::Write(message) => UpResultJs { message: Some(message), ..up_result("override-write", mask_json) },
    }
}

fn up_input_from(input: UpInputJs) -> Result<ul::UpInput> {
    let override_input = self::input(&input.override_input_json, "override 입력")?;
    let mask = gm::record_from_json(&parse::<serde_json::Value>(&input.mask_json, "마스크 계획")?).map_err(Error::from_reason)?;
    let assets: Vec<gm::AssetCopy> = parse(&input.assets_json, "평가 자산 복사본")?;
    Ok(ul::UpInput {
        compose: compose_ref(input.compose),
        cwd: input.cwd,
        override_path: input.override_path,
        override_input,
        mask,
        assets,
        args: input.args,
        sandbox_network: input.sandbox_network,
        egress_network: input.egress_network,
        edge_service: input.edge_service,
        studio_caller: input.studio_caller,
        service_label: input.service_label,
        poll_ms: u64::from(input.poll_ms),
        wait_ms: u64::from(input.wait_ms),
    })
}

fn abort_cancel(signal: Option<AbortSignal>) -> Arc<cv::Cancel> {
    let cancel = Arc::new(cv::Cancel::default());
    if let Some(signal) = signal {
        let on_abort = cancel.clone();
        signal.on_abort(move || on_abort.cancel());
    }
    cancel
}

fn up_outcome_result(outcome: ul::UpOutcome, mask_json: String) -> UpResultJs {
    match outcome {
        ul::UpOutcome::Done(output) => UpResultJs { exit_code: output.exit_code, stdout: output.stdout, stderr: output.stderr, ..up_result("done", mask_json) },
        ul::UpOutcome::Aborted => up_result("aborted", mask_json),
        ul::UpOutcome::Load(problem) => load_problem_result(problem, mask_json),
        ul::UpOutcome::Override(problem) => write_problem_result(problem, mask_json),
        ul::UpOutcome::Verify { failure, phase } => UpResultJs {
            stderr: failure.stderr.unwrap_or_default(),
            detail: failure.detail,
            platform: failure.kind.platform(),
            verify_kind: Some(failure.kind.as_str().to_owned()),
            phase: Some(phase.as_str().to_owned()),
            removal_failed: failure.removal_failed,
            ..up_result("verify", mask_json)
        },
        ul::UpOutcome::Missing(missing) => UpResultJs { missing, ..up_result("missing", mask_json) },
        ul::UpOutcome::Deps(ul::DepsProblem::Failed(stderr)) => UpResultJs { stderr, ..up_result("deps-failed", mask_json) },
        ul::UpOutcome::Deps(ul::DepsProblem::Unparsed) => up_result("deps-unparsed", mask_json),
        ul::UpOutcome::NotStable => up_result("not-stable", mask_json),
    }
}

/// 컨테이너를 만들고(`up --no-start`) 확인하고 확인한 것만 시작한다. 시도마다 compose 파일의 마운트를 다시 읽어 `.git` 마스크를 맞추고 override를 쓴다
#[napi]
pub fn up_with_git_mask(env: Env, input: UpInputJs, signal: Option<AbortSignal>) -> Result<AsyncBlock<UpResultJs>> {
    let up_input = up_input_from(input)?;
    let cancel = abort_cancel(signal);
    AsyncBlockBuilder::new(async move {
        let result = ul::up_with_git_mask(&up_input, &cancel).await;
        let mask_json = gm::record_to_json(&result.mask).to_string();
        Ok(up_outcome_result(result.outcome, mask_json))
    })
    .build(&env)
}

/// `compose config`를 읽어 서비스별 마스크 마운트를 계산한다(`loadGitMask`). 성공이면 `kind`가 `ok`이고 `maskJson`이 마스크다
#[napi]
pub fn load_git_mask(env: Env, compose: ComposeRefJs, assets_json: String, cwd: String) -> Result<AsyncBlock<UpResultJs>> {
    let assets: Vec<gm::AssetCopy> = parse(&assets_json, "평가 자산 복사본")?;
    let compose = compose_ref(compose);
    AsyncBlockBuilder::new(async move {
        Ok(match ul::load_git_mask(&compose, &assets, &cwd).await {
            Ok(mask) => up_result("ok", gm::record_to_json(&mask).to_string()),
            Err(problem) => load_problem_result(problem, String::new()),
        })
    })
    .build(&env)
}

/// 정규화한 compose 설정(JSON)에서 서비스별 마스크 마운트를 계산한다(`computeGitMask`). 모양을 모르는 설정이면 `mask-error`다
#[napi]
pub fn compute_git_mask(env: Env, project_root: String, config_json: String, assets_json: String, cwd: String) -> Result<AsyncBlock<UpResultJs>> {
    let config: serde_json::Value = parse(&config_json, "compose 설정")?;
    let assets: Vec<gm::AssetCopy> = parse(&assets_json, "평가 자산 복사본")?;
    AsyncBlockBuilder::new(async move {
        Ok(match ul::compute_git_mask(&project_root, &config, &assets, &cwd).await {
            Ok(mask) => up_result("ok", gm::record_to_json(&mask).to_string()),
            Err(error) => load_problem_result(ul::LoadProblem::Mask(error), String::new()),
        })
    })
    .build(&env)
}

/// 마스크를 얹은 override를 JSON으로 임시 파일에 쓰고 rename한다. 만들기·쓰기에 실패하면 `override-build`·`override-write`다
#[napi]
pub fn write_compose_override(env: Env, path: String, input_json: String, mask_json: String) -> Result<AsyncBlock<UpResultJs>> {
    let override_input = self::input(&input_json, "override 입력")?;
    let mask = gm::record_from_json(&parse::<serde_json::Value>(&mask_json, "마스크 계획")?).map_err(Error::from_reason)?;
    AsyncBlockBuilder::new(async move {
        Ok(match ul::write_override(&path, &override_input, &mask).await {
            Ok(()) => up_result("ok", up_judge_mask_json(&mask)),
            Err(problem) => write_problem_result(problem, up_judge_mask_json(&mask)),
        })
    })
    .build(&env)
}

fn up_judge_mask_json(mask: &up_judge::Mask) -> String {
    gm::record_to_json(mask).to_string()
}

// ── 파일 반영 확인·변경 알림·포트 충돌 재시도(ADR-195 4f A4c-2) ──
// 판정은 jangseung-guard(sync_relay), 호스트 파일 읽기와 docker를 부르는 순서는 jangseung-io(sync_relay·port_retry)가 한다. TS 껍데기: packages/sandbox/src/docker/sync-relay.ts
use jangseung_io::port_retry as pr;
use jangseung_io::sync_relay as sr;

#[napi(object)]
pub struct SyncInputJs {
    /// `projectRoot`는 컨테이너의 `/project`로 읽기 전용 마운트하는 폴더다
    pub compose: ComposeRefJs,
    pub files: Vec<String>,
    pub timeout_ms: f64,
    pub script: String,
    pub image: String,
    pub poll_ms: u32,
}

/// `kind`: `done`(elapsedMs·checks) · `host-read`(file·message) · `docker`(stderr) · `timeout`(message) · `aborted`
#[napi(object)]
pub struct SyncResultJs {
    pub kind: String,
    pub elapsed_ms: f64,
    pub checks: u32,
    pub file: Option<String>,
    pub message: Option<String>,
    pub stderr: String,
}

/// 바뀐 파일(과 함께 사라진 폴더)의 호스트 sha256을 구하고, 컨테이너가 보는 해시가 모두 같아질 때까지 다시 확인한다. 던지지 않고 결과(`kind`)로 돌려준다
#[napi]
pub fn sync_files(env: Env, input: SyncInputJs, signal: Option<AbortSignal>) -> Result<AsyncBlock<SyncResultJs>> {
    let sync_input = sr::SyncInput { compose: compose_ref(input.compose), files: input.files, timeout_ms: input.timeout_ms, script: input.script, image: input.image, poll_ms: u64::from(input.poll_ms) };
    let cancel = abort_cancel(signal);
    AsyncBlockBuilder::new(async move {
        let blank = || SyncResultJs { kind: String::new(), elapsed_ms: 0.0, checks: 0, file: None, message: None, stderr: String::new() };
        Ok(match sr::sync_files(&sync_input, &cancel).await {
            sr::SyncOutcome::Done { elapsed_ms, checks } => SyncResultJs { kind: "done".into(), elapsed_ms: elapsed_ms as f64, checks, ..blank() },
            sr::SyncOutcome::HostRead { file, message } => SyncResultJs { kind: "host-read".into(), file: Some(file), message: Some(message), ..blank() },
            sr::SyncOutcome::Docker { stderr } => SyncResultJs { kind: "docker".into(), stderr, ..blank() },
            sr::SyncOutcome::Timeout(message) => SyncResultJs { kind: "timeout".into(), message: Some(message), ..blank() },
            sr::SyncOutcome::Aborted => SyncResultJs { kind: "aborted".into(), ..blank() },
        })
    })
    .build(&env)
}

#[napi(object)]
pub struct RelayInputJs {
    pub compose: ComposeRefJs,
    pub override_path: String,
    pub cwd: String,
    /// `compose config --format json`의 stdout 원문
    pub config_json: String,
    pub managed_names: Vec<String>,
    /// `managed_names`와 같은 자리끼리 짝: 프로젝트 루트 기준 서비스 폴더
    pub managed_paths: Vec<String>,
    /// `[{ file, kind }]`의 JSON
    pub changes_json: String,
    pub script: String,
}

/// `kind`: `done`(relayedJson: `[[서비스, 파일]]`) · `problem`(message)
#[napi(object)]
pub struct RelayResultJs {
    pub kind: String,
    pub relayed_json: String,
    pub message: Option<String>,
}

/// 바뀐 파일을 서비스 컨테이너의 파일 감시기에 알린다. 컨테이너 스크립트가 **출력으로 알렸다고 한** 경로만 돌려준다
#[napi]
pub fn relay_changes(env: Env, input: RelayInputJs, signal: Option<AbortSignal>) -> Result<AsyncBlock<RelayResultJs>> {
    if input.managed_names.len() != input.managed_paths.len() {
        return Err(Error::from_reason("managed 서비스의 이름과 폴더 목록의 길이가 다릅니다"));
    }
    let changes: Vec<relay::FileChange> = parse(&input.changes_json, "변경 목록")?;
    let relay_input = sr::RelayInput {
        compose: compose_ref(input.compose),
        override_path: input.override_path,
        cwd: input.cwd,
        config_json: input.config_json,
        managed: input.managed_names.into_iter().zip(input.managed_paths).collect(),
        changes,
        script: input.script,
    };
    let cancel = abort_cancel(signal);
    AsyncBlockBuilder::new(async move {
        Ok(match sr::relay_changes(&relay_input, &cancel).await {
            sr::RelayOutcome::Done(relayed) => RelayResultJs { kind: "done".into(), relayed_json: serde_json::to_string(&relayed).expect("직렬화"), message: None },
            sr::RelayOutcome::Problem(message) => RelayResultJs { kind: "problem".into(), relayed_json: "[]".into(), message: Some(message) },
        })
    })
    .build(&env)
}

#[napi(object)]
pub struct PortRetryInputJs {
    /// 첫 시도의 입력. `args`는 `up --detach --remove-orphans …` 전체다
    pub up: UpInputJs,
    /// 다시 뽑을 호스트 포트의 대상 서비스(중복 없이 처음 나온 순서)
    pub public_url_targets: Vec<String>,
    /// 가릴 시크릿 (이름, 값)을 같은 자리끼리 짝으로
    pub secret_names: Vec<String>,
    pub secret_values: Vec<String>,
    pub attempts: u32,
}

/// `kind`: `up`(성공이거나 충돌이 아닌 실패. `up`에 결과) · `exhausted`(마지막 시도까지 충돌. `up`에 마지막 결과) · `port-alloc`(message) ·
/// `regenerate`(`up.kind`가 `override-build`·`override-write`). `hostPortsJson`은 다시 뽑았으면 `{서비스: 포트}`, 아니면 빈 문자열이다
#[napi(object)]
pub struct PortRetryResultJs {
    pub kind: String,
    pub up: UpResultJs,
    pub message: Option<String>,
    pub host_ports_json: String,
}

/// `compose up`을 돌리되 포트 바인드 충돌이면 미리 고른 포트를 전부 다시 뽑아 override를 다시 쓰고 일부만 뜬 컨테이너를 지운 뒤 다시 한다
#[napi]
pub fn up_with_port_retry(env: Env, input: PortRetryInputJs, signal: Option<AbortSignal>) -> Result<AsyncBlock<PortRetryResultJs>> {
    if input.secret_names.len() != input.secret_values.len() {
        return Err(Error::from_reason("시크릿의 이름과 값 목록의 길이가 다릅니다"));
    }
    let retry_input = pr::RetryInput {
        up: up_input_from(input.up)?,
        public_url_targets: input.public_url_targets,
        secrets: input.secret_names.into_iter().zip(input.secret_values).collect(),
        attempts: input.attempts,
    };
    let cancel = abort_cancel(signal);
    AsyncBlockBuilder::new(async move {
        let result = pr::up_with_port_retry(retry_input, &cancel).await;
        let mask_json = gm::record_to_json(&result.mask).to_string();
        let host_ports_json = match &result.host_ports {
            Some(ports) => {
                let mut object = serde_json::Map::new();
                for (service, port) in ports {
                    object.insert(service.clone(), serde_json::Value::from(*port));
                }
                serde_json::Value::Object(object).to_string()
            }
            None => String::new(),
        };
        let (kind, up, message) = match result.outcome {
            pr::RetryOutcome::Up(outcome) => ("up", up_outcome_result(outcome, mask_json), None),
            pr::RetryOutcome::Exhausted(outcome) => ("exhausted", up_outcome_result(outcome, mask_json), None),
            pr::RetryOutcome::PortAlloc(message) => ("port-alloc", up_result("ok", mask_json), Some(message)),
            pr::RetryOutcome::Regenerate(problem) => ("regenerate", write_problem_result(problem, mask_json), None),
        };
        Ok(PortRetryResultJs { kind: kind.to_owned(), up, message, host_ports_json })
    })
    .build(&env)
}

// ── 준비 확인·모르는 프로세스 검사·인프라 확인(ADR-195 4f A4c-3a) ──
// 판정은 jangseung-guard(readiness·docker_format·stray_processes), docker를 부르는 순서·HTTP·반복은 jangseung-io(readiness_io)가 한다.
// 컨테이너를 다시 만드는 `up`은 여기서 부르지 않는다(TS의 `#upQueue`·`#gitMask`를 지나야 한다). TS 껍데기: packages/sandbox/src/docker/ready.ts
use jangseung_io::readiness_io as rio;

#[napi(object)]
pub struct AwaitReadyInputJs {
    pub compose: ComposeRefJs,
    pub override_path: String,
    pub service: String,
    pub edge_service: String,
    /// edge가 이 서비스를 위해 열어 둔 컨테이너 포트(`String(edgePortFor(...))`)
    pub edge_port: String,
    /// false면 엔드포인트만 읽는다(아래 ready* 필드는 쓰지 않는다)
    pub has_ready: bool,
    pub ready_path: String,
    pub expect_status: f64,
    pub success_threshold: f64,
    pub timeout_ms: f64,
    pub interval_ms: f64,
    pub attempt: u32,
    pub secret_names: Vec<String>,
    pub secret_values: Vec<String>,
    /// 부르는 시점에 이미 취소돼 있었다
    pub aborted: bool,
}

/// `kind`: `ready`(port) · `endpoint-docker`(exitCode·stderr) · `endpoint-unparsed`(reason) · `invalid-port` · `failed`(reason·historyJson) ·
/// `recreate`(reason) · `aborted`(atTop) · `stopped`
#[napi(object)]
pub struct AwaitReadyResultJs {
    pub kind: String,
    pub port: f64,
    pub reason: Option<String>,
    pub history_json: String,
    pub exit_code: i32,
    pub stderr: String,
    pub at_top: bool,
}

fn zip_secrets(names: Vec<String>, values: Vec<String>) -> Result<Vec<(String, String)>> {
    if names.len() != values.len() {
        return Err(Error::from_reason("시크릿의 이름과 값 목록의 길이가 다릅니다"));
    }
    Ok(names.into_iter().zip(values).collect())
}

/// 준비 확인 한 시도: 엔드포인트 읽기 → 확인 반복 → 실패면 이유 만들기. 던지지 않고 결과(`kind`)로 돌려준다. `onProbe`는 확인이 끝날 때마다 `ProbeResult`의 JSON을
/// 받고 계속하면 true를 돌려준다(알림을 처리할 때까지 기다린다)
#[napi]
pub fn await_ready_once(
    env: Env,
    input: AwaitReadyInputJs,
    on_probe: ThreadsafeFunction<String, bool, String, Status, false>,
    signal: Option<AbortSignal>,
) -> Result<AsyncBlock<AwaitReadyResultJs>> {
    let secrets = zip_secrets(input.secret_names, input.secret_values)?;
    let ready_input = rio::ReadyInput {
        compose: compose_ref(input.compose),
        override_path: input.override_path,
        service: input.service,
        edge_service: input.edge_service,
        edge_port: input.edge_port,
        ready: input.has_ready.then_some(rio::ReadyCheck {
            path: input.ready_path,
            expect_status: input.expect_status,
            success_threshold: input.success_threshold,
            timeout_ms: input.timeout_ms,
            interval_ms: input.interval_ms,
        }),
        attempt: i64::from(input.attempt),
        secrets,
        aborted: input.aborted,
    };
    let cancel = abort_cancel(signal);
    let on_probe = Arc::new(on_probe);
    AsyncBlockBuilder::new(async move {
        let notify = move |json: String| -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>> {
            let on_probe = on_probe.clone();
            Box::pin(async move { on_probe.call_async(json).await.unwrap_or(false) })
        };
        let blank = |kind: &str| AwaitReadyResultJs { kind: kind.to_owned(), port: 0.0, reason: None, history_json: String::new(), exit_code: 0, stderr: String::new(), at_top: false };
        Ok(match rio::await_ready_once(&ready_input, &cancel, &notify).await {
            rio::AwaitOutcome::Ready { port } => AwaitReadyResultJs { port, ..blank("ready") },
            rio::AwaitOutcome::EndpointDocker { exit_code, stderr } => AwaitReadyResultJs { exit_code, stderr, ..blank("endpoint-docker") },
            rio::AwaitOutcome::EndpointUnparsed(reason) => AwaitReadyResultJs { reason: Some(reason), ..blank("endpoint-unparsed") },
            rio::AwaitOutcome::InvalidPort => blank("invalid-port"),
            rio::AwaitOutcome::Failed { reason, history } => {
                let history_json = format!("[{}]", history.iter().map(rio::ProbeRecord::to_json).collect::<Vec<_>>().join(","));
                AwaitReadyResultJs { reason: Some(reason), history_json, ..blank("failed") }
            }
            rio::AwaitOutcome::Recreate { reason } => AwaitReadyResultJs { reason: Some(reason), ..blank("recreate") },
            rio::AwaitOutcome::Aborted { at_top } => AwaitReadyResultJs { at_top, ..blank("aborted") },
            rio::AwaitOutcome::Stopped => blank("stopped"),
        })
    })
    .build(&env)
}

#[napi(object)]
pub struct ScanInputJs {
    pub compose: ComposeRefJs,
    pub override_path: String,
    /// 컨테이너에서 도는 찾기 스크립트(TS의 `PROCESS_SCAN_SCRIPT`)
    pub script: String,
    pub secret_names: Vec<String>,
    pub secret_values: Vec<String>,
}

fn scan_input(input: ScanInputJs) -> Result<rio::ScanInput> {
    Ok(rio::ScanInput { compose: compose_ref(input.compose), override_path: input.override_path, script: input.script, secrets: zip_secrets(input.secret_names, input.secret_values)? })
}

fn processes_json(processes: &[jangseung_guard::stray_processes::ScannedProcess]) -> String {
    serde_json::Value::Array(processes.iter().map(|process| serde_json::json!({ "pid": process.pid, "start": process.start, "command": process.command })).collect()).to_string()
}

/// `kind`: `processes`(processesJson: `[{pid,start,command}]`) · `error`(message)
#[napi(object)]
pub struct ScanResultJs {
    pub kind: String,
    pub processes_json: String,
    pub message: Option<String>,
}

/// 서비스 안에서 PID 1과 세션이 다른 프로세스를 찾는다. 던지지 않고 결과로 돌려준다(읽지 못하면 `error`)
#[napi]
pub fn scan_service_processes(env: Env, input: ScanInputJs, service: String, signal: Option<AbortSignal>) -> Result<AsyncBlock<ScanResultJs>> {
    let scan = scan_input(input)?;
    let cancel = abort_cancel(signal);
    AsyncBlockBuilder::new(async move {
        Ok(match rio::scan_processes(&scan, &service, Some(&cancel)).await {
            rio::ScanOutcome::Processes(processes) => ScanResultJs { kind: "processes".into(), processes_json: processes_json(&processes), message: None },
            rio::ScanOutcome::Error(message) => ScanResultJs { kind: "error".into(), processes_json: "[]".into(), message: Some(message) },
        })
    })
    .build(&env)
}

/// `kind`: `done`(reportsJson: `[{service, error}|{service, processes:[{pid,command}]}]`) · `error`(message: 컨테이너 상태를 읽지 못했다)
#[napi(object)]
pub struct StrayResultJs {
    pub kind: String,
    pub reports_json: String,
    pub message: Option<String>,
}

/// 서비스마다 running이면 찾아서 기준선(`[[서비스, [[pid, 시작 시각]]]]`의 JSON)에 없던 프로세스만 알린다
#[napi]
pub fn stray_processes(env: Env, input: ScanInputJs, services: Vec<String>, baseline_json: String, signal: Option<AbortSignal>) -> Result<AsyncBlock<StrayResultJs>> {
    let scan = Arc::new(scan_input(input)?);
    let baseline: Vec<(String, Vec<(f64, String)>)> = parse(&baseline_json, "프로세스 기준선")?;
    let cancel = abort_cancel(signal);
    AsyncBlockBuilder::new(async move {
        Ok(match rio::stray_processes(scan, services, baseline, cancel).await {
            Ok(reports) => {
                let value = serde_json::Value::Array(
                    reports
                        .iter()
                        .map(|report| match &report.error {
                            Some(error) => serde_json::json!({ "service": report.service, "error": error }),
                            None => serde_json::json!({ "service": report.service, "processes": report.processes.iter().map(|(pid, command)| serde_json::json!({ "pid": pid, "command": command })).collect::<Vec<_>>() }),
                        })
                        .collect(),
                );
                StrayResultJs { kind: "done".into(), reports_json: value.to_string(), message: None }
            }
            Err(message) => StrayResultJs { kind: "error".into(), reports_json: "[]".into(), message: Some(message) },
        })
    })
    .build(&env)
}

/// 넘긴 서비스 이름 중 컨테이너가 running이 아닌(혹은 없는) 것. `ps` 출력을 해석하지 못하면 모두 running이 아닌 것이다
#[napi]
pub fn missing_services(env: Env, compose: ComposeRefJs, override_path: String, names: Vec<String>, signal: Option<AbortSignal>) -> Result<AsyncBlock<Vec<String>>> {
    let compose = compose_ref(compose);
    let cancel = abort_cancel(signal);
    AsyncBlockBuilder::new(async move { Ok(rio::missing_services(&compose, &override_path, &names, Some(&cancel)).await) }).build(&env)
}

// ── 의존성 스냅샷·공유 볼륨·stats(ADR-195 4f A4c-3b) ──
// 판정은 jangseung-guard(snapshots·usage), 키 파일 읽기와 docker를 부르는 순서는 jangseung-io(snapshot_io)가 한다.
// `up`은 여기서 부르지 않는다(TS의 `#upQueue`·`#gitMask`를 지나야 한다). 이벤트(`onSnapshot`)를 알리는 것도 TS다. TS 껍데기: packages/sandbox/src/docker/snapshot-run.ts
use jangseung_io::snapshot_io as sio;

#[napi(object)]
pub struct SnapshotScopeJs {
    /// studio.yaml의 프로젝트 이름(스냅샷 이름·자리에 든다)
    pub project_name: String,
    pub sandbox_id: String,
}

fn snapshot_scope(js: SnapshotScopeJs) -> sio::Scope {
    sio::Scope { project_name: js.project_name, sandbox_id: js.sandbox_id }
}

#[napi(object)]
pub struct PlanVolumeJs {
    pub service: String,
    pub volume: String,
    /// 프로젝트 루트 기준 서비스 폴더
    pub spec_path: String,
    pub key: Vec<String>,
}

#[napi(object)]
pub struct SnapshotPlanJs {
    pub service: String,
    pub volume: String,
    pub snapshot: String,
    pub slot: String,
    pub sandbox_volume: String,
}

fn snapshot_plan(js: SnapshotPlanJs) -> sio::Plan {
    sio::Plan { service: js.service, volume: js.volume, snapshot: js.snapshot, slot: js.slot, sandbox_volume: js.sandbox_volume }
}

/// 키 파일을 호스트에서 읽어 스냅샷마다 이름을 만든다. docker를 부르지 않는다
#[napi]
pub fn plan_snapshots(env: Env, scope: SnapshotScopeJs, root: String, volumes: Vec<PlanVolumeJs>) -> Result<AsyncBlock<Vec<SnapshotPlanJs>>> {
    let scope = snapshot_scope(scope);
    let volumes: Vec<sio::PlanVolume> = volumes.into_iter().map(|v| sio::PlanVolume { service: v.service, volume: v.volume, spec_path: v.spec_path, key: v.key }).collect();
    AsyncBlockBuilder::new(async move {
        let plans = sio::plan_snapshots(&scope, &root, &volumes).await;
        Ok(plans.into_iter().map(|p| SnapshotPlanJs { service: p.service, volume: p.volume, snapshot: p.snapshot, slot: p.slot, sandbox_volume: p.sandbox_volume }).collect())
    })
    .build(&env)
}

/// `kind`: `missing` · `seeded`(elapsedMs) · `failed`(reason)
#[napi(object)]
pub struct SeedResultJs {
    pub kind: String,
    pub elapsed_ms: f64,
    pub reason: Option<String>,
}

/// 스냅샷이 있으면 이 샌드박스의 볼륨을 만들어 채운다. 던지지 않고 결과(`kind`)로 돌려준다
#[napi]
pub fn seed_snapshot(env: Env, compose: ComposeRefJs, scope: SnapshotScopeJs, plan: SnapshotPlanJs, image: String, signal: Option<AbortSignal>) -> Result<AsyncBlock<SeedResultJs>> {
    let (compose, scope, plan) = (compose_ref(compose), snapshot_scope(scope), snapshot_plan(plan));
    let cancel = abort_cancel(signal);
    AsyncBlockBuilder::new(async move {
        Ok(match sio::seed_snapshot(&compose, &scope, &plan, &image, Some(&cancel)).await {
            sio::SeedOutcome::Missing => SeedResultJs { kind: "missing".into(), elapsed_ms: 0.0, reason: None },
            sio::SeedOutcome::Seeded { elapsed_ms } => SeedResultJs { kind: "seeded".into(), elapsed_ms: elapsed_ms as f64, reason: None },
            sio::SeedOutcome::Failed { reason } => SeedResultJs { kind: "failed".into(), elapsed_ms: 0.0, reason: Some(reason) },
        })
    })
    .build(&env)
}

/// `kind`: `existing` · `captured`(elapsedMs) · `failed`(message·detail)
#[napi(object)]
pub struct CaptureResultJs {
    pub kind: String,
    pub elapsed_ms: f64,
    pub message: Option<String>,
    pub detail: Option<String>,
}

/// 설치가 끝난 샌드박스 볼륨을 스냅샷 볼륨으로 복사한다. 정리는 하지 않는다(`pruneSnapshots`)
#[napi]
pub fn capture_snapshot(env: Env, compose: ComposeRefJs, scope: SnapshotScopeJs, plan: SnapshotPlanJs, image: String) -> Result<AsyncBlock<CaptureResultJs>> {
    let (compose, scope, plan) = (compose_ref(compose), snapshot_scope(scope), snapshot_plan(plan));
    AsyncBlockBuilder::new(async move {
        Ok(match sio::capture_snapshot(&compose, &scope, &plan, &image).await {
            sio::CaptureOutcome::Existing => CaptureResultJs { kind: "existing".into(), elapsed_ms: 0.0, message: None, detail: None },
            sio::CaptureOutcome::Captured { elapsed_ms } => CaptureResultJs { kind: "captured".into(), elapsed_ms: elapsed_ms as f64, message: None, detail: None },
            sio::CaptureOutcome::Failed { message, detail } => CaptureResultJs { kind: "failed".into(), elapsed_ms: 0.0, message: Some(message), detail: Some(detail) },
        })
    })
    .build(&env)
}

/// `kind`: `done`(removed: `volume rm`을 부른 이름) · `dates-unknown` · `refused`
#[napi(object)]
pub struct PruneResultJs {
    pub kind: String,
    pub removed: Vec<String>,
}

/// 같은 자리의 스냅샷 가운데 최근 2개만 남긴다. `parseDates`는 만든 시각 글의 JSON 배열을 받아 같은 길이의 숫자 JSON 배열(읽을 수 없으면 null)을 돌려준다(JS `Date.parse`)
#[napi]
pub fn prune_snapshots(
    env: Env,
    compose: ComposeRefJs,
    scope: SnapshotScopeJs,
    plan: SnapshotPlanJs,
    parse_dates: ThreadsafeFunction<String, String, String, Status, false>,
) -> Result<AsyncBlock<PruneResultJs>> {
    let (compose, scope, plan) = (compose_ref(compose), snapshot_scope(scope), snapshot_plan(plan));
    let parse_dates = Arc::new(parse_dates);
    AsyncBlockBuilder::new(async move {
        let parser: sio::DateParser = Arc::new(move |texts: Vec<String>| {
            let parse_dates = parse_dates.clone();
            Box::pin(async move {
                let json = serde_json::to_string(&texts).ok()?;
                let answer = parse_dates.call_async(json).await.ok()?;
                let values: Vec<Option<f64>> = serde_json::from_str(&answer).ok()?;
                Some(values.into_iter().map(|value| value.unwrap_or(f64::NAN)).collect())
            })
        });
        Ok(match sio::prune_snapshots(&compose, &scope, &plan, &parser).await {
            sio::PruneOutcome::Done { removed } => PruneResultJs { kind: "done".into(), removed },
            sio::PruneOutcome::DatesUnknown => PruneResultJs { kind: "dates-unknown".into(), removed: Vec::new() },
            sio::PruneOutcome::Refused => PruneResultJs { kind: "refused".into(), removed: Vec::new() },
        })
    })
    .build(&env)
}

/// `failed`가 false면 모두 만들었다. 실패는 먼저 끝난 하나의 명령·종료 코드(출력이 상한을 넘으면 `code`가 없다)·출력이다
#[napi(object)]
pub struct SharedVolumesResultJs {
    pub failed: bool,
    pub command: String,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// external 볼륨을 만든다(compose는 만들어 주지 않는다). 던지지 않고 결과로 돌려준다
#[napi]
pub fn ensure_shared_volumes(env: Env, docker_bin: String, names: Vec<String>) -> Result<AsyncBlock<SharedVolumesResultJs>> {
    AsyncBlockBuilder::new(async move {
        Ok(match sio::ensure_shared_volumes(&docker_bin, &names).await {
            None => SharedVolumesResultJs { failed: false, command: String::new(), code: None, stdout: String::new(), stderr: String::new() },
            Some(failure) => SharedVolumesResultJs { failed: true, command: failure.command, code: failure.code, stdout: failure.stdout, stderr: failure.stderr },
        })
    })
    .build(&env)
}

#[napi(object)]
pub struct StatsInputJs {
    pub compose: ComposeRefJs,
    pub override_path: String,
    pub managed: Vec<String>,
    pub edge_service: String,
    pub timeout_ms: f64,
}

/// `kind`: `done`(json: `ServiceUsage[]`을 `encodeNative`한 글) · `list-failed`·`inspect-failed`(timedOut·stderr) · `timed-out` · `parse`(message)
#[napi(object)]
pub struct StatsResultJs {
    pub kind: String,
    pub json: String,
    pub timed_out: bool,
    pub stderr: String,
    pub message: Option<String>,
}

/// `compose ps` → `inspect` → 실행 중인 것만 `stats`를 상한 시간 안에 읽는다. 던지지 않고 결과(`kind`)로 돌려준다
#[napi]
pub fn read_stats(env: Env, input: StatsInputJs) -> Result<AsyncBlock<StatsResultJs>> {
    let stats_input = sio::StatsInput { compose: compose_ref(input.compose), override_path: input.override_path, managed: input.managed, edge_service: input.edge_service, timeout_ms: input.timeout_ms };
    AsyncBlockBuilder::new(async move {
        let blank = |kind: &str| StatsResultJs { kind: kind.to_owned(), json: String::new(), timed_out: false, stderr: String::new(), message: None };
        Ok(match sio::read_stats(&stats_input).await {
            sio::StatsOutcome::Done(json) => StatsResultJs { json, ..blank("done") },
            sio::StatsOutcome::ListFailed { timed_out, stderr } => StatsResultJs { timed_out, stderr, ..blank("list-failed") },
            sio::StatsOutcome::InspectFailed { timed_out, stderr } => StatsResultJs { timed_out, stderr, ..blank("inspect-failed") },
            sio::StatsOutcome::TimedOut => blank("timed-out"),
            sio::StatsOutcome::Parse(message) => StatsResultJs { message: Some(message), ..blank("parse") },
        })
    })
    .build(&env)
}

// ── 체크포인트 원격 경로(ADR-195 4f A2) ──
// git을 부르는 순서는 jangseung-io(checkpoint_remote)가 한다. 체크포인트 상태(백업·제외 스냅샷·캐시)는 TS가 들고, 순서 중간에 필요하면 `hook`으로 부른다.
// 입력·출력은 JSON 글이다(op마다 모양이 다르다). 글자는 `encodeLoneSurrogates`한 꼴이다. TS 껍데기: packages/agent/src/checkpoints.ts
use jangseung_io::checkpoint_remote as cr;
use napi::bindgen_prelude::Promise;

/// `op`: repository · headState · remoteUrl · uncommitTo · recordPullRequest · assertTrustedGit · assertSafeLocalGit · assertNoConfigHooks · pullRequestTarget · push · integrateRemote · acceptRemote · baseStatus · integrateBase · restoreRememberedHead,
/// 그리고 로컬 경로·사이드카(D1a): checkpoint · list · patch · fileAt · blobAt · listBlobs · sessionDiff · diffSince · commitBefore ·
/// discardedBackups · refreshExcludedSnapshot · stageExcludedSnapshot · placeExcludedSnapshot · carryForwardExcludedSnapshot ·
/// excludedDiff · applyExcludedDiff · pendingExcludedFiles · ignoredChangedSince · backupChanges · pruneBackups,
/// 쓰기·걷기(D1c): configure · init · commit · commitPaths · discard · restore · assertNoNestedRepos · findNestedGitRepos.
/// `hook`은 요청(JSON 글)을 받아 응답(JSON 글)을 돌려주는 JS 함수다. 던지지 않고 결과(`ok`)로 돌려준다
#[napi]
pub fn checkpoint_remote(env: Env, op: String, input: String, hook: ThreadsafeFunction<String, Promise<String>, String, Status, false>) -> Result<AsyncBlock<String>> {
    let hook = Arc::new(hook);
    // 여기는 JS 스레드다. 아래 비동기 일(tokio 스레드)이 환경을 직접 읽으면 JS가 `process.env`를 바꾸는 순간과 겹쳐 죽는다(#1904)
    let process_env = cr::ProcessEnv::read();
    AsyncBlockBuilder::new(async move {
        let hook: cr::Hook = Arc::new(move |request: String| {
            let hook = hook.clone();
            Box::pin(async move {
                let pending = hook.call_async(request).await.ok()?;
                pending.await.ok()
            })
        });
        Ok(cr::run(&op, &input, Some(hook), process_env).await)
    })
    .build(&env)
}

// ── 게이트의 남은 I/O: 평가 자산 지문과 화면 확인 관측(D2) ──
// 판정은 jangseung-guard(gate_assets), 파일 훑기·비교는 jangseung-io(gate_assets)가 한다. 저장·엔드포인트는 TS가 들고 `hook`으로 부른다.
// TS 껍데기: packages/agent/src/gate.ts
use jangseung_io::gate_assets as ga_io;

/// 선언한 평가 자산의 지문. `{kind:'ok',digests:[[경로,sha256]]}` 또는 `{kind:'error',detail}` JSON
#[napi]
pub fn gate_fingerprint_evaluation_assets(env: Env, root: String, assets: Vec<String>) -> Result<AsyncBlock<String>> {
    AsyncBlockBuilder::new(async move { Ok(ga_io::baseline_json(&ga_io::fingerprint(&root, &assets).await)) }).build(&env)
}

/// 기준선과 지금 지문을 견줘 `evaluation-assets` 검사 결과(JSON 배열)를 만든다
#[napi]
pub fn gate_evaluate_evaluation_assets(env: Env, root: String, assets: Vec<String>, baseline: String, has_tests: bool) -> Result<AsyncBlock<String>> {
    AsyncBlockBuilder::new(async move { Ok(ga_io::evaluate(&root, &assets, &baseline, has_tests).await) }).build(&env)
}

/// 화면 확인이 요청해도 되는 출처(JSON 배열). `endpoint` 요청(JSON)에 `{ok:true,url}` 또는 `{ok:false}`로 답한다
#[napi]
pub fn gate_service_origins(env: Env, names: Vec<String>, skipped: Vec<String>, hook: ThreadsafeFunction<String, Promise<String>, String, Status, false>) -> Result<AsyncBlock<String>> {
    let hook = Arc::new(hook);
    AsyncBlockBuilder::new(async move {
        let hook: cr::Hook = Arc::new(move |request: String| {
            let hook = hook.clone();
            Box::pin(async move {
                let pending = hook.call_async(request).await.ok()?;
                pending.await.ok()
            })
        });
        Ok(ga_io::service_origins(&names, &skipped, Some(&hook)).await)
    })
    .build(&env)
}

/// 단계 스크린샷 저장. `saveArtifact` 요청(JSON)에 `{ok:true,artifact}` 또는 `{ok:false,message}`로 답한다. `{steps,warnings}` JSON
#[napi]
pub fn gate_save_steps(env: Env, name: String, steps_json: String, has_save: bool, hook: ThreadsafeFunction<String, Promise<String>, String, Status, false>) -> Result<AsyncBlock<String>> {
    let hook = Arc::new(hook);
    AsyncBlockBuilder::new(async move {
        let hook: cr::Hook = Arc::new(move |request: String| {
            let hook = hook.clone();
            Box::pin(async move {
                let pending = hook.call_async(request).await.ok()?;
                pending.await.ok()
            })
        });
        Ok(ga_io::save_steps(&name, &steps_json, has_save, Some(&hook)).await)
    })
    .build(&env)
}

// ── 게이트 검증의 조율(ADR-195 4f A5a) ──
// 판정은 jangseung-guard(verify_judge), 부르는 순서·재시도·결과 조립은 jangseung-io(verify_io)가 한다. 샌드박스·프로젝트·계약은 TS가 들고 `hook`으로 부른다.
// 입력·출력은 JSON 글이다(`encodeNative`·`encodeLoneSurrogates`한 꼴). TS 껍데기: packages/agent/src/verify.ts
use jangseung_io::verify_io as vio;

/// `op`: verifyChanges · restartServicesFor · findSecretLeaks · captureBaselines. `hook`은 요청(JSON 글)을 받아 응답(JSON 글)을 돌려주는 JS 함수다.
/// 던지지 않고 결과(`ok`·`kind`)로 돌려준다
#[napi]
pub fn verify_run(env: Env, op: String, input: String, hook: ThreadsafeFunction<String, Promise<String>, String, Status, false>) -> Result<AsyncBlock<String>> {
    let hook = Arc::new(hook);
    AsyncBlockBuilder::new(async move {
        let hook: vio::Hook = Arc::new(move |request: String| {
            let hook = hook.clone();
            Box::pin(async move {
                let pending = hook.call_async(request).await.ok()?;
                pending.await.ok()
            })
        });
        Ok(vio::run(&op, &input, Some(hook)).await)
    })
    .build(&env)
}

// ── 게이트 check의 상태 기계(ADR-195 4f A5b-1) ──
// 순서·분기·결과 조립은 jangseung-io(gate_check)가 하고, 서비스 확인은 같은 크레이트의 verify_io를 바로 부른다. 상태·sandbox·workspace·project는 TS가 들고 `hook`으로 부른다.
// 입력·출력은 JSON 글이다(`encodeNative`·`encodeLoneSurrogates`한 꼴). 던지지 않고 결과(`ok`·`kind`)로 돌려준다. TS 껍데기: packages/agent/src/gate-check.ts
use jangseung_io::gate_check as gcheck;

#[napi]
pub fn gate_check_run(env: Env, input: String, hook: ThreadsafeFunction<String, Promise<String>, String, Status, false>) -> Result<AsyncBlock<String>> {
    let hook = Arc::new(hook);
    AsyncBlockBuilder::new(async move {
        let hook: gcheck::Hook = Arc::new(move |request: String| {
            let hook = hook.clone();
            Box::pin(async move {
                let pending = hook.call_async(request).await.ok()?;
                pending.await.ok()
            })
        });
        Ok(gcheck::run(&input, Some(hook)).await)
    })
    .build(&env)
}

// ── 샌드박스 끝맺음·부하 러너·사내 API 호출·만들기 준비(ADR-195 4f A4c-3c) ──
// 판정은 jangseung-guard(load_runner·external_call·docker_format), docker를 부르는 순서와 지우는 대상은 jangseung-io(lifecycle_io)가 한다.
// `up`은 여기서 부르지 않는다. 던지지 않고 결과(`kind`)로 돌려준다(작업 폴더 만들기만 던진다). TS 껍데기: packages/sandbox/src/docker/lifecycle-run.ts
use jangseung_io::lifecycle_io as lio;

/// `execChecked`가 던지던 것과 같은 정보. `kind`: `ok` · `invalid-id`(샌드박스 id의 꼴이 아니다) · `failed`(code가 없으면 출력이 상한을 넘었다)
#[napi(object)]
pub struct CheckedResultJs {
    pub kind: String,
    pub message: String,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

fn checked_blank(kind: &str) -> CheckedResultJs {
    CheckedResultJs { kind: kind.to_owned(), message: String::new(), code: None, stdout: String::new(), stderr: String::new() }
}

fn images_result(result: std::result::Result<(), lio::RemoveImagesError>) -> CheckedResultJs {
    match result {
        Ok(()) => checked_blank("ok"),
        Err(lio::RemoveImagesError::InvalidId) => checked_blank("invalid-id"),
        Err(lio::RemoveImagesError::Exec(failure)) => CheckedResultJs { message: failure.message, code: failure.code, stdout: failure.stdout, stderr: failure.stderr, ..checked_blank("failed") },
    }
}

/// 이 샌드박스가 빌드한 이미지를 지운다(`image ls --filter reference=<id>-*` 결과 가운데 `<id>-`로 시작하는 것만 `image rm`)
#[napi]
pub fn remove_sandbox_images(env: Env, docker_bin: String, sandbox_id: String, cwd: Option<String>) -> Result<AsyncBlock<CheckedResultJs>> {
    AsyncBlockBuilder::new(async move { Ok(images_result(lio::remove_sandbox_images(&docker_bin, &sandbox_id, cwd.as_deref()).await)) }).build(&env)
}

/// `kind`: `done`(failure: 지우기가 실패했으면 그 글) · `invalid-id`
#[napi(object)]
pub struct CleanupResultJs {
    pub kind: String,
    pub failure: Option<String>,
}

/// compose 파일 없이 프로젝트 이름으로 지우고 평가 자산 복사본 폴더를 지운다
#[napi]
pub fn cleanup_sandbox(env: Env, docker_bin: String, sandbox_id: String, asset_root: String, cwd: Option<String>) -> Result<AsyncBlock<CleanupResultJs>> {
    AsyncBlockBuilder::new(async move {
        Ok(match lio::cleanup_sandbox(&docker_bin, &sandbox_id, &asset_root, cwd.as_deref()).await {
            lio::CleanupOutcome::InvalidId => CleanupResultJs { kind: "invalid-id".into(), failure: None },
            lio::CleanupOutcome::Done { failure } => CleanupResultJs { kind: "done".into(), failure },
        })
    })
    .build(&env)
}

#[napi(object)]
pub struct DestroyInputJs {
    pub compose: ComposeRefJs,
    pub override_path: String,
    pub work_dir: String,
    pub asset_root: String,
    pub cwd: Option<String>,
}

/// `kind`: `done` · `invalid-id`. `done`이면 단계마다의 결과: `downFailed`(stderr), `images`(`ok`·`invalid-id`·`failed`), `workDir`·`assets`(지우지 못한 이유)
#[napi(object)]
pub struct DestroyResultJs {
    pub kind: String,
    pub down_failed: bool,
    pub down_stderr: String,
    pub images: CheckedResultJs,
    pub work_dir: Option<String>,
    pub assets: Option<String>,
}

/// `down` → 이 샌드박스가 빌드한 이미지 → 작업 폴더 → 평가 자산 복사본 폴더. `up`의 줄을 타지 않는다
#[napi]
pub fn destroy_sandbox(env: Env, input: DestroyInputJs) -> Result<AsyncBlock<DestroyResultJs>> {
    let input = lio::DestroyInput { compose: compose_ref(input.compose), override_path: input.override_path, work_dir: input.work_dir, asset_root: input.asset_root, cwd: input.cwd };
    AsyncBlockBuilder::new(async move {
        Ok(match lio::destroy_sandbox(&input).await {
            lio::DestroyOutcome::InvalidId => DestroyResultJs { kind: "invalid-id".into(), down_failed: false, down_stderr: String::new(), images: checked_blank("ok"), work_dir: None, assets: None },
            lio::DestroyOutcome::Done { down, images, work_dir, assets } => DestroyResultJs {
                kind: "done".into(),
                down_failed: down.is_some(),
                down_stderr: down.map(|failure| failure.stderr).unwrap_or_default(),
                images: images_result(images.map_or(std::result::Result::Ok(()), std::result::Result::Err)),
                work_dir,
                assets,
            },
        })
    })
    .build(&env)
}

/// 임시 폴더 아래에 작업 폴더(`b-studio-` + 6자, 권한 0700)를 만들고 절대 경로를 돌려준다
#[napi]
pub async fn make_work_dir() -> Result<String> {
    lio::make_work_dir().await.map_err(Error::from_reason)
}

/// create가 샌드박스를 돌려주지 못했을 때 이 create가 만든 작업 폴더와 복사본 폴더를 지운다. 지우지 못한 이유 목록을 돌려준다(던지지 않는다)
#[napi]
pub async fn abort_create(work_dir: String, asset_root: String, sandbox_id: String) -> Vec<String> {
    lio::abort_create(&work_dir, &asset_root, &sandbox_id).await
}

#[napi(object)]
pub struct ExternalInputJs {
    pub compose: ComposeRefJs,
    pub override_path: String,
    pub edge_service: String,
    pub externals: Vec<String>,
    pub name: String,
    pub path: String,
    pub edge_script: String,
    pub request_json: String,
}

/// `kind`: `done`(last) · `failed`(stderr) · `not-registered` · `path-not-absolute`
#[napi(object)]
pub struct ExternalResultJs {
    pub kind: String,
    pub last: String,
    pub stderr: String,
}

/// 등록한 사내 API이고 경로가 `/`로 시작할 때만 edge 컨테이너 안에서 호출한다
#[napi]
pub fn call_external(env: Env, input: ExternalInputJs, signal: Option<AbortSignal>) -> Result<AsyncBlock<ExternalResultJs>> {
    let cancel = abort_cancel(signal);
    let input = lio::ExternalInput {
        compose: compose_ref(input.compose),
        override_path: input.override_path,
        edge_service: input.edge_service,
        externals: input.externals,
        name: input.name,
        path: input.path,
        edge_script: input.edge_script,
        request_json: input.request_json,
    };
    AsyncBlockBuilder::new(async move {
        let blank = |kind: &str| ExternalResultJs { kind: kind.to_owned(), last: String::new(), stderr: String::new() };
        Ok(match lio::call_external(&input, Some(&cancel)).await {
            lio::ExternalOutcome::NotRegistered => blank("not-registered"),
            lio::ExternalOutcome::PathNotAbsolute => blank("path-not-absolute"),
            lio::ExternalOutcome::Failed { stderr } => ExternalResultJs { stderr, ..blank("failed") },
            lio::ExternalOutcome::Done { last } => ExternalResultJs { last, ..blank("done") },
        })
    })
    .build(&env)
}

#[napi(object)]
pub struct LoadInputJs {
    pub compose: ComposeRefJs,
    pub override_path: String,
    pub service: String,
    pub port: f64,
    pub sandbox_network: String,
    pub image: String,
    pub request_json: String,
    pub requests: f64,
    pub concurrent: f64,
    pub runner_script: String,
    /// 이미 읽어 둔 도커 CPU 수가 있으면 true(그때 `daemonCpus`가 없으면 알 수 없다는 뜻이다)
    pub cpus_known: bool,
    pub daemon_cpus: Option<f64>,
    pub limit_ms: f64,
    pub signal_already_aborted: bool,
}

/// `kind`: `done`(json: `LoadResult`의 `encodeNative`) · `invalid-id` · `state-unreadable`(message) · `not-running`(message: 상태) · `config-invalid`(message) · `aborted` · `timed-out` ·
/// `runner-failed`(exitCode·stderr) · `unreadable`(stdout). `cpusRead`면 이번에 `docker info`로 읽은 값(`daemonCpus`, 없으면 알 수 없음)을 TS가 캐시한다
#[napi(object)]
pub struct LoadResultJs {
    pub kind: String,
    pub json: String,
    pub message: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub cpus_read: bool,
    pub daemon_cpus: Option<f64>,
}

/// 서비스 상태 확인 → CPU 수 → `docker run`(상한 시간) → 중단·시간 초과면 이 실행이 만든 이름으로만 `rm --force` → 결과 읽기
#[napi]
pub fn run_load(env: Env, input: LoadInputJs, signal: Option<AbortSignal>) -> Result<AsyncBlock<LoadResultJs>> {
    let cancel = abort_cancel(signal);
    let input = lio::LoadInput {
        compose: compose_ref(input.compose),
        override_path: input.override_path,
        service: input.service,
        port: input.port,
        sandbox_network: input.sandbox_network,
        image: input.image,
        request_json: input.request_json,
        requests: input.requests,
        concurrent: input.concurrent,
        runner_script: input.runner_script,
        daemon_cpus: input.cpus_known.then_some(input.daemon_cpus),
        limit_ms: if input.limit_ms.is_finite() && input.limit_ms > 0.0 { input.limit_ms as u64 } else { 0 },
        signal_already_aborted: input.signal_already_aborted,
    };
    AsyncBlockBuilder::new(async move {
        let report = lio::run_load(&input, &cancel).await;
        let blank = |kind: &str| LoadResultJs {
            kind: kind.to_owned(),
            json: String::new(),
            message: String::new(),
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
            cpus_read: report.daemon_cpus_read.is_some(),
            daemon_cpus: report.daemon_cpus_read.flatten(),
        };
        Ok(match report.outcome {
            lio::LoadOutcome::InvalidId => blank("invalid-id"),
            lio::LoadOutcome::StateUnreadable(message) => LoadResultJs { message, ..blank("state-unreadable") },
            lio::LoadOutcome::NotRunning(state) => LoadResultJs { message: state, ..blank("not-running") },
            lio::LoadOutcome::ConfigInvalid(message) => LoadResultJs { message, ..blank("config-invalid") },
            lio::LoadOutcome::Aborted => blank("aborted"),
            lio::LoadOutcome::TimedOut => blank("timed-out"),
            lio::LoadOutcome::RunnerFailed { exit_code, stderr } => LoadResultJs { exit_code, stderr, ..blank("runner-failed") },
            lio::LoadOutcome::Unreadable { stdout } => LoadResultJs { stdout, ..blank("unreadable") },
            lio::LoadOutcome::Done(json) => LoadResultJs { json, ..blank("done") },
        })
    })
    .build(&env)
}

// ── 화면 확인 러너(ADR-199, 4f A6a). 브라우저를 띄워 페이지를 열고 결과를 모으는 일은 jangseung-io가 하고, 여기는 값을 바꾸고 취소를 잇는다.
use jangseung_io::browser as brw;

#[napi(object)]
pub struct BrowserRunInputJs {
    pub executables: Vec<String>,
    pub url: String,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub viewport_script: Option<String>,
    pub viewport_texts: Option<Vec<String>>,
    pub allowed_origins: Option<Vec<String>>,
    pub measure_load: bool,
    pub media_error_script: String,
    pub steps: Vec<BrowserStepInputJs>,
    pub capture: bool,
    pub open_label: String,
}

/// 단계 하나. `kind`: `click`·`fill`·`press`·`waitFor`·`none`(동작 없음). `value`는 선택자(`click`·`fill`·`waitFor`) 또는 키(`press`), `text`는 `fill`의 글자
#[napi(object)]
pub struct BrowserStepInputJs {
    pub label: String,
    pub kind: String,
    pub value: String,
    pub text: Option<String>,
}

#[napi(object)]
pub struct BrowserStepResultJs {
    pub label: String,
    pub ok: bool,
    pub detail: Option<String>,
    pub screenshot: Option<Buffer>,
}

/// `kind`: `done`(나머지 필드) · `unavailable`(message: 브라우저·프록시를 쓸 수 없다) · `failed`(message: 이동·측정 실패) ·
/// `stepFailed`(message: 단계 실패 글, steps: 실패한 단계까지의 기록) · `stepWithoutAction`(message) · `aborted`
#[napi(object)]
pub struct BrowserRunResultJs {
    pub kind: String,
    pub message: String,
    pub status: Option<u32>,
    pub text: String,
    pub page_errors: Vec<String>,
    pub console_errors: Vec<String>,
    pub failed_requests: Vec<String>,
    pub media_errors: Vec<String>,
    pub blocked_requests: Vec<String>,
    pub horizontal_overflow_px: f64,
    pub viewport_texts_json: Option<String>,
    pub load_ms: Option<f64>,
    pub steps: Vec<BrowserStepResultJs>,
}

fn step_results(steps: Vec<brw::BrowserStepRecord>) -> Vec<BrowserStepResultJs> {
    steps.into_iter().map(|step| BrowserStepResultJs { label: step.label, ok: step.ok, detail: step.detail, screenshot: step.screenshot.map(Buffer::from) }).collect()
}

fn browser_result(kind: &str, message: String, output: brw::BrowserRunOutput) -> BrowserRunResultJs {
    BrowserRunResultJs {
        kind: kind.to_owned(),
        message,
        status: output.status.map(u32::from),
        text: output.text,
        page_errors: output.page_errors,
        console_errors: output.console_errors,
        failed_requests: output.failed_requests,
        media_errors: output.media_errors,
        blocked_requests: output.blocked_requests,
        horizontal_overflow_px: output.horizontal_overflow_px,
        viewport_texts_json: output.viewport_texts_json,
        load_ms: output.load_ms,
        steps: step_results(output.steps),
    }
}

/// 모르는 종류의 단계는 동작 없음으로 읽는다(실행하지 않고 입력 오류로 끝난다)
fn browser_step(step: BrowserStepInputJs) -> brw::BrowserStepInput {
    let action = match step.kind.as_str() {
        "click" => brw::BrowserStepAction::Click(step.value),
        "fill" => brw::BrowserStepAction::Fill { selector: step.value, text: step.text.unwrap_or_default() },
        "press" => brw::BrowserStepAction::Press(step.value),
        "waitFor" => brw::BrowserStepAction::WaitFor(step.value),
        _ => brw::BrowserStepAction::None,
    };
    brw::BrowserStepInput { label: step.label, action }
}

/// 헤드리스 브라우저로 페이지를 열어 결과를 모은다(단계·스크린샷 포함). `signal`로 취소하면 브라우저·프록시·임시 폴더를 정리한 뒤 `aborted`로 끝난다
#[napi]
pub fn run_browser_check(env: Env, input: BrowserRunInputJs, signal: Option<AbortSignal>) -> Result<AsyncBlock<BrowserRunResultJs>> {
    let cancel = abort_cancel(signal);
    let input = brw::BrowserRunInput {
        executables: input.executables,
        url: input.url,
        viewport: (input.viewport_width, input.viewport_height),
        viewport_script: input.viewport_script,
        viewport_texts: input.viewport_texts.unwrap_or_default(),
        allowed_origins: input.allowed_origins,
        measure_load: input.measure_load,
        media_error_script: input.media_error_script,
        steps: input.steps.into_iter().map(browser_step).collect(),
        capture: input.capture,
        open_label: input.open_label,
    };
    AsyncBlockBuilder::new(async move {
        Ok(match brw::run_in_browser(&input, &cancel).await {
            Ok(output) => browser_result("done", String::new(), output),
            Err(brw::RunError::Unavailable(message)) => browser_result("unavailable", message, Default::default()),
            Err(brw::RunError::Failed(message)) => browser_result("failed", message, Default::default()),
            Err(brw::RunError::StepWithoutAction(message)) => browser_result("stepWithoutAction", message, Default::default()),
            Err(brw::RunError::StepFailed { message, steps }) => browser_result("stepFailed", message, brw::BrowserRunOutput { steps, ..Default::default() }),
            Err(brw::RunError::Aborted) => browser_result("aborted", String::new(), Default::default()),
        })
    })
    .build(&env)
}

/// 출처 제한의 판정(요청 가로채기와 프록시가 같은 함수를 쓴다). TS `isAllowedRequest`와 같은 입력에 같은 답인지 차등 시험한다
#[napi]
pub fn browser_is_allowed_url(url: String, allowed_origins: Vec<String>) -> bool {
    brw::origin::is_allowed_url(&url, &allowed_origins)
}

// ── 루프백 서버의 전송(ADR-201, 4f A7a) ──
// 리스너·Host/토큰·라우트·본문 상한·닫기는 jangseung-io(loopback_server)가 하고, 라우트에 맞은 요청의 **원래 바이트**를 `handler`(JS)에 넘긴다.
// 처리와 본문 해석은 TS가 한다(packages/agent/src/hook-server.ts). 서버가 열려 있는 동안 `handler`(ThreadsafeFunction)가 Node 이벤트 루프를 붙잡고
// (옛 `node:http` 서버처럼), `close`로 서버가 버려질 때 함께 풀린다. 문자열(토큰·허용 이름·라우트)은 `encodeLoneSurrogates`한 꼴이다
use jangseung_io::loopback_server as lsv;
use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};
use std::sync::Mutex;

/// 콜백에 가는 요청. `route`는 시작할 때 준 `routes`의 번호, `body`는 받은 그대로의 바이트다
#[napi(object)]
pub struct LoopbackRequestJs {
    pub route: u32,
    pub body: Buffer,
}

/// 콜백이 돌려주는 답. 응답 content-type은 application/json 고정이다
#[napi(object)]
pub struct LoopbackResponseJs {
    pub status: u32,
    pub body: Buffer,
}

/// 정한 라우트에만 쓰는 토큰(#1887). 관측 수신(`/v1/logs`)처럼 에이전트의 환경에 실릴 수 있는 값을 훅 토큰과 나눈다
#[napi(object)]
pub struct LoopbackScopedTokenJs {
    pub token: String,
    pub routes: Vec<String>,
}

#[napi(object)]
pub struct LoopbackStartedJs {
    pub id: u32,
    pub port: u32,
}

static LOOPBACK_SERVERS: Mutex<Vec<(u32, Arc<lsv::LoopbackServer>)>> = Mutex::new(Vec::new());
static LOOPBACK_NEXT_ID: AtomicU32 = AtomicU32::new(1);

/// 서버를 열고 id와 실제 포트를 돌려준다. 콜백이 던지거나 답을 주지 못하면 그 요청은 500이다(처리를 거절로 본다)
#[napi]
pub fn start_loopback_server(
    env: Env,
    token: String,
    allowed_hosts: Vec<String>,
    routes: Vec<String>,
    scoped_tokens: Vec<LoopbackScopedTokenJs>,
    handler: ThreadsafeFunction<LoopbackRequestJs, Promise<LoopbackResponseJs>, LoopbackRequestJs, Status, false>,
) -> Result<AsyncBlock<LoopbackStartedJs>> {
    let scoped_tokens: Vec<lsv::ScopedToken> = scoped_tokens.into_iter().map(|scoped| lsv::ScopedToken { token: scoped.token, routes: scoped.routes }).collect();
    let handler = Arc::new(handler);
    AsyncBlockBuilder::new(async move {
        let callback: lsv::Handler = Arc::new(move |request: lsv::HandlerRequest| {
            let handler = handler.clone();
            Box::pin(async move {
                let failed = || lsv::HandlerResponse { status: 500, body: br#"{"error":"internal"}"#.to_vec() };
                let call = LoopbackRequestJs { route: request.route as u32, body: request.body.into() };
                let Ok(pending) = handler.call_async(call).await else { return failed() };
                match pending.await {
                    Ok(answer) => lsv::HandlerResponse { status: u16::try_from(answer.status).unwrap_or(500), body: answer.body.to_vec() },
                    Err(_) => failed(),
                }
            })
        });
        let config = lsv::LoopbackConfig { token, scoped_tokens, allowed_hosts, routes, handler: callback, max_body_bytes: lsv::MAX_BODY_BYTES };
        let server = lsv::LoopbackServer::start(config).await.map_err(|error| Error::from_reason(error.to_string()))?;
        let port = u32::from(server.port);
        let id = LOOPBACK_NEXT_ID.fetch_add(1, AtomicOrdering::Relaxed);
        LOOPBACK_SERVERS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push((id, Arc::new(server)));
        Ok(LoopbackStartedJs { id, port })
    })
    .build(&env)
}

// ── MCP 도구 서버(ADR-201, 4f A7b) ──
// 전송과 프로토콜(JSON-RPC 해석·분배·인자 검사·SSE)은 Rust가 하고, 도구 목록 얻기와 도구 실행만 TS 콜백으로 남는다
// (packages/agent/src/mcp-http-server.ts). 콜백 하나가 두 일을 `kind`로 가른다. 문자열(이름·인자·결과)은 `encodeLoneSurrogates`한 꼴이다

/// 콜백에 가는 일. `kind`가 `list`면 도구 목록(JSON)을, `call`이면 도구 하나를 실행한다. `args`는 검사를 통과한 인자(JSON, `decodeNative`로 읽는다)
#[napi(object)]
pub struct McpCallJs {
    pub kind: String,
    pub name: String,
    pub args: String,
}

#[napi(object)]
pub struct McpImageJs {
    pub data: String,
    pub mime_type: String,
}

/// 콜백의 답. `list`는 `specs`(도구 목록 JSON)나 `error`(목록을 얻지 못한 이유), `call`은 `ok`·`content`·`images`
#[napi(object)]
pub struct McpAnswerJs {
    pub specs: Option<String>,
    pub error: Option<String>,
    pub ok: bool,
    pub content: String,
    pub images: Vec<McpImageJs>,
}

/// MCP 서버를 열고 id와 실제 포트를 돌려준다. 닫는 것은 `close_loopback_server`다. 콜백이 던지면 `list`는 500, `call`은 isError 결과다
#[napi]
pub fn start_mcp_server(
    env: Env,
    token: String,
    allowed_hosts: Vec<String>,
    name: String,
    honor_required: bool,
    handler: ThreadsafeFunction<McpCallJs, Promise<McpAnswerJs>, McpCallJs, Status, false>,
) -> Result<AsyncBlock<LoopbackStartedJs>> {
    let handler = Arc::new(handler);
    AsyncBlockBuilder::new(async move {
        let list_handler = handler.clone();
        let list: lsv::ListTools = Arc::new(move || {
            let handler = list_handler.clone();
            Box::pin(async move {
                let call = McpCallJs { kind: "list".to_owned(), name: String::new(), args: String::new() };
                let pending = handler.call_async(call).await.map_err(|error| error.to_string())?;
                let answer = pending.await.map_err(|error| error.to_string())?;
                match (answer.specs, answer.error) {
                    (Some(specs), _) => Ok(specs),
                    (None, error) => Err(error.unwrap_or_else(|| "도구 목록을 얻지 못했습니다".to_owned())),
                }
            })
        });
        let call_handler = handler;
        let call: lsv::CallTool = Arc::new(move |name: String, args: String| {
            let handler = call_handler.clone();
            Box::pin(async move {
                let failed = |text: &str| jangseung_io::mcp_server::ToolReply { ok: false, content: text.to_owned(), images: Vec::new() };
                let request = McpCallJs { kind: "call".to_owned(), name: name.clone(), args };
                let Ok(pending) = handler.call_async(request).await else { return failed("도구를 실행하지 못했습니다") };
                match pending.await {
                    Ok(answer) => jangseung_io::mcp_server::ToolReply { ok: answer.ok, content: answer.content, images: answer.images.into_iter().map(|image| (image.data, image.mime_type)).collect() },
                    Err(error) => failed(&error.to_string()),
                }
            })
        });
        let config = lsv::McpConfig { token, allowed_hosts, name, honor_required, list, call, max_body_bytes: lsv::MAX_BODY_BYTES, keep_alive: lsv::SSE_KEEP_ALIVE };
        let server = lsv::LoopbackServer::start_mcp(config).await.map_err(|error| Error::from_reason(error.to_string()))?;
        let port = u32::from(server.port);
        let id = LOOPBACK_NEXT_ID.fetch_add(1, AtomicOrdering::Relaxed);
        LOOPBACK_SERVERS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push((id, Arc::new(server)));
        Ok(LoopbackStartedJs { id, port })
    })
    .build(&env)
}

/// 새 연결을 받지 않고 열린 연결(처리 중인 것 포함)을 끊고, 끝나면 돌아온다. 모르는 id나 이미 닫은 id는 아무 일도 하지 않는다
#[napi]
pub fn close_loopback_server(env: Env, id: u32) -> Result<AsyncBlock<()>> {
    AsyncBlockBuilder::new(async move {
        let server = {
            let mut servers = LOOPBACK_SERVERS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            servers.iter().position(|(known, _)| *known == id).map(|at| servers.remove(at).1)
        };
        if let Some(server) = server {
            server.close().await;
        }
        Ok(())
    })
    .build(&env)
}

// ── CLI 프로세스 층(ADR-195 4f A8a) ──
// `claude` CLI 자식의 입출력(띄우기·표준 입력 줄 쓰기·닫기, 표준 출력의 줄 나누기, 표준 오류 끝 2,000자, 닫기 단계, 끝 상태)은 jangseung-io(cli_process)가 하고,
// JSON 해석은 TS가 한다(packages/agent/src/claude-cli-process.ts). 줄과 끝은 **하나의** ThreadsafeFunction으로 순서대로 밀려 온다(exec 세션과 같은 이유: 끝이 줄보다 먼저 닿지 않게).
use jangseung_io::cli_process;
use napi::bindgen_prelude::Uint16Array;

/// JS로 가는 사건 하나. `exited`가 false면 `lines`가 있고, true면 `code`·`signal`·`error_*`가 끝 상태다(띄우기 실패면 `error_code`가 있다)
#[napi(object)]
pub struct CliEventJs {
    pub lines: Option<Vec<String>>,
    pub exited: bool,
    pub code: Option<i32>,
    pub signal: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub errno: Option<i32>,
}

#[napi]
pub struct CliProcess {
    handle: cli_process::CliHandle,
}

fn clamp_ms(ms: f64) -> std::time::Duration {
    // 타이머 값은 TS가 Node `setTimeout`의 규칙으로 정리해서 보낸다. 여기서는 유한한 양수만 받는다
    if ms.is_finite() && ms > 0.0 {
        std::time::Duration::from_secs_f64(ms / 1000.0)
    } else {
        std::time::Duration::from_millis(1)
    }
}

#[napi]
impl CliProcess {
    /// `bin args`를 띄운다(env는 이것만, cwd에서). `on_event`는 Rust 작업 스레드에서 `(event)` 한 인자로 불린다. 띄우기 실패도 `exited`로 온다
    #[napi(constructor)]
    pub fn new(
        bin: String,
        args: Vec<String>,
        env_vars: HashMap<String, String>,
        cwd: String,
        term_after_ms: f64,
        kill_after_ms: f64,
        on_event: ThreadsafeFunction<CliEventJs, (), CliEventJs, Status, false>,
    ) -> Self {
        let callback: cli_process::OnCliEvent = Arc::new(move |event| {
            let event = match event {
                cli_process::CliEvent::Lines(lines) => CliEventJs { lines: Some(lines), exited: false, code: None, signal: None, error_code: None, error_message: None, errno: None },
                cli_process::CliEvent::Exit(exit) => CliEventJs {
                    lines: None,
                    exited: true,
                    code: exit.code,
                    signal: exit.signal,
                    error_code: exit.error.as_ref().map(|error| error.code.clone()),
                    error_message: exit.error.as_ref().map(|error| error.message.clone()),
                    errno: exit.error.as_ref().map(|error| error.errno),
                },
            };
            on_event.call(event, ThreadsafeFunctionCallMode::NonBlocking);
        });
        let config = cli_process::CliConfig {
            bin,
            args,
            env: env_vars.into_iter().collect(),
            cwd: Some(cwd),
            term_after: clamp_ms(term_after_ms),
            kill_after: clamp_ms(kill_after_ms),
            line_high: cli_process::LINE_HIGH,
            line_low: cli_process::LINE_LOW,
        };
        let (handle, pump) = cli_process::spawn_cli(config, callback);
        // JS 메인 스레드라 tokio::spawn은 "no reactor"로 패닉한다 — ExecSession과 같이 global 런타임에 올린다
        napi::bindgen_prelude::spawn(pump);
        Self { handle }
    }

    /// 표준 입력에 한 줄(끝에 `\n`을 붙인다)을 쓴다. 닫힌 뒤의 쓰기는 버린다
    #[napi]
    pub fn write_line(&self, line: String) {
        self.handle.write_line(line);
    }

    /// 줄 `n`개를 소비했다고 알린다. 소비하지 않은 줄이 상한에 닿으면 Rust가 표준 출력 읽기를 멈추므로(자식이 쓰기에서 멈춘다) 소비자는 소비한 만큼 알려야 한다
    #[napi]
    pub fn consumed(&self, n: u32) {
        self.handle.consumed(n as usize);
    }

    /// 표준 입력을 닫는다
    #[napi]
    pub fn close_input(&self) {
        self.handle.close_input();
    }

    /// 끝내 달라고 한다. `now`가 false면 graceful(입력 닫기 → term_after 뒤 SIGTERM → kill_after 뒤 SIGKILL), true면 입력 닫기 + 바로 SIGTERM
    #[napi]
    pub fn stop(&self, now: bool) {
        self.handle.stop(if now { cli_process::StopMode::Now } else { cli_process::StopMode::Graceful });
    }

    /// 표준 오류의 끝부분. UTF-16 단위 그대로다(짝 없는 서로게이트가 남을 수 있어 글자가 아니라 단위로 돌려준다)
    #[napi]
    pub fn stderr_tail(&self) -> Uint16Array {
        Uint16Array::new(self.handle.stderr_tail())
    }
}

/// 차등 시험용: 덩어리 목록을 Node `StringDecoder`+`readline`과 같은 규칙으로 줄로 나눈다(프로세스 없이 순수 부분만 견준다)
#[napi]
pub fn cli_split_lines(chunks: Vec<Buffer>) -> Vec<String> {
    let mut reader = cli_process::LineReader::new();
    let mut lines = Vec::new();
    for chunk in chunks.iter().filter(|chunk| !chunk.is_empty()) {
        lines.extend(reader.write(chunk));
    }
    lines.extend(reader.finish());
    lines
}

/// 차등 시험용: 덩어리 목록의 표준 오류 끝부분(UTF-16 단위)
#[napi]
pub fn cli_stderr_tail_of(chunks: Vec<Buffer>) -> Uint16Array {
    let mut tail = cli_process::StderrTail::new();
    for chunk in &chunks {
        tail.write(chunk);
    }
    tail.finish();
    Uint16Array::new(tail.units())
}

// ── 세션 이벤트 기록(ADR-203, 4f B1a)과 영속(4f B1b) ──
// 세션 하나의 history·logs와 질의. 구독자·SSE는 TS 세션이 쥔다. 이벤트는 `JSON.stringify`한 글자(유한하지 않은 수는 `encodeNative`의 표시 객체)로 오가고,
// 글자 그대로 들고 있다가 그대로 돌려준다. TS 껍데기: apps/studio/lib/server/session-record.ts
// 기록은 `Arc<Mutex<…>>`다: 같은 세션의 `Persister`가 저장할 때 같은 기록을 읽는다(B1b).
#[napi]
pub struct SessionRecord {
    inner: Arc<Mutex<jangseung_session::SessionRecord>>,
}

impl SessionRecord {
    fn wrap(inner: jangseung_session::SessionRecord) -> Self {
        Self { inner: Arc::new(Mutex::new(inner)) }
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, jangseung_session::SessionRecord> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[napi]
impl SessionRecord {
    /// `logs`가 거짓이면 보관 세션의 기록이다(logs 없음)
    #[napi(constructor)]
    pub fn new(logs: bool) -> Self {
        Self::wrap(jangseung_session::SessionRecord::new(logs))
    }

    /// `emit`의 버퍼 처리. 돌려주는 값은 "`updatedAt`을 바꾸고 저장을 예약할 것인가". JSON이 아니면 던진다
    #[napi]
    pub fn push(&self, event_json: String) -> Result<bool> {
        self.guard().push(event_json).map(|outcome| outcome.schedule).map_err(Error::from_reason)
    }

    /// 상한 없이 history 끝에 덧붙인다
    #[napi]
    pub fn append(&self, event_json: String) -> Result<()> {
        self.guard().append(event_json).map_err(Error::from_reason)
    }

    /// history를 통째로 바꾼다. 하나라도 JSON이 아니면 던지고 아무것도 바꾸지 않는다
    #[napi]
    pub fn replace_history(&self, events_json: Vec<String>) -> Result<()> {
        self.guard().replace_history(events_json).map_err(Error::from_reason)
    }

    /// 서버가 멈춰 끝나지 못한 요청·되돌리기·원격 동기화(옛 배포 포함)를 닫는 이벤트를 history 끝에 덧붙인다(상한 없이). 덧붙인 개수.
    /// 이벤트를 읽지 못하면 던지고 아무것도 덧붙이지 않는다
    #[napi]
    pub fn close_unfinished(&self, reason: String) -> Result<u32> {
        self.guard().close_unfinished(&reason).map(|count| count as u32).map_err(Error::from_reason)
    }

    #[napi]
    pub fn has_logs(&self) -> bool {
        self.guard().has_logs()
    }

    /// history의 마지막 `run_started` 이벤트(글자 그대로). 없으면 null
    #[napi]
    pub fn last_run_started(&self) -> Option<String> {
        self.guard().last_run_started().map(str::to_owned)
    }

    /// 끝 n개를 JSON 배열 글자 하나로(이벤트 글자를 쉼표로 이은 것). 이벤트마다 napi 문자열을 만들고 `JSON.parse`를 부르는 비용을 한 번으로 줄인다
    #[napi]
    pub fn tail(&self, n: u32) -> String {
        json_array(&self.guard().tail(n as usize))
    }

    #[napi]
    pub fn history(&self) -> String {
        json_array(&self.guard().history())
    }

    #[napi]
    pub fn logs(&self) -> String {
        json_array(&self.guard().logs())
    }

    #[napi]
    pub fn trimmed_history(&self) -> String {
        json_array(&self.guard().trimmed_history())
    }
}

/// 세션 하나의 저장(ADR-203, 4f B1b): 500ms 모으기와 쓰기를 차례로 잇는 줄. TS 껍데기: apps/studio/lib/server/session-persist.ts
/// `state`는 쓰기를 시작할 때 Node 메인 스레드에서 불린다. 파일 경로와 `head`·`tail`(JSON 객체 글자)을 돌려주고, Rust가 같은 순간에 기록의 저장용 history를 끼운다.
/// 두 콜백은 약한 참조라 이 객체가 Node 프로세스를 붙잡지 않는다
#[napi(object)]
pub struct PersistState {
    pub file: String,
    /// `JSON.stringify({ version, savedAt, owner, snapshot })`
    pub head: String,
    /// `JSON.stringify({ conversation, demoIndex, … git })`(옛 `toPersisted`의 `history` 뒤 키들)
    pub tail: String,
    /// 상태를 만들지 못했다는 이유. 있으면 쓰지 않고 이유를 알린다(콜백이 던지는 대신 이것을 주면 Node가 "잡지 못한 N-API 예외"로 경고하지 않는다)
    pub error: Option<String>,
}

type PersistStateFn = ThreadsafeFunction<u32, PersistState, u32, Status, false, true>;
type PersistErrorFn = ThreadsafeFunction<String, (), String, Status, false, true>;

#[napi]
pub struct Persister {
    inner: jangseung_session::persister::Persister,
}

#[napi]
impl Persister {
    /// `delay_ms`는 시험용이다(없으면 500ms)
    #[napi(constructor)]
    pub fn new(record: &SessionRecord, state: PersistStateFn, on_error: PersistErrorFn, delay_ms: Option<u32>) -> Self {
        use jangseung_session::persister::{BoxFuture, Prepared, Report, Source, Spawn};
        let state = Arc::new(state);
        let on_error = Arc::new(on_error);
        let source: Source = Arc::new(move |record: Arc<Mutex<jangseung_session::SessionRecord>>| {
            let state = state.clone();
            let future: BoxFuture<std::result::Result<Prepared, String>> = Box::pin(async move {
                let (done, result) = tokio::sync::oneshot::channel();
                // 콜백이 돌아온 직후(같은 JS 틱, 그 사이에 이벤트가 끼지 않는다) 같은 스레드에서 기록의 history를 끼워 바이트를 만든다
                let status = state.call_with_return_value(0, ThreadsafeFunctionCallMode::NonBlocking, move |returned: Result<PersistState>, _env: Env| {
                    let prepared = match returned {
                        Ok(PersistState { error: Some(reason), .. }) => Err(format!("저장할 상태를 만들지 못했습니다: {reason}")),
                        Ok(parts) => {
                            let guard = record.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            jangseung_session::store::build_session_bytes(&guard, &parts.head, &parts.tail, true).map(|bytes| Prepared { file: PathBuf::from(parts.file), bytes })
                        }
                        Err(error) => Err(format!("저장할 상태를 만들지 못했습니다: {}", error.reason)),
                    };
                    let _ = done.send(prepared);
                    Ok(())
                });
                if status != Status::Ok {
                    return Err(format!("저장할 상태를 가져오지 못했습니다({status:?})"));
                }
                result.await.unwrap_or_else(|_| Err("저장할 상태를 받지 못했습니다(콜백이 불리지 않고 끝났습니다)".to_owned()))
            });
            future
        });
        let report: Report = Arc::new(move |message: String| {
            on_error.call(message, ThreadsafeFunctionCallMode::NonBlocking);
        });
        let spawn: Spawn = Arc::new(|future: BoxFuture<()>| {
            napi::bindgen_prelude::spawn(future);
        });
        let delay = delay_ms.map_or(jangseung_session::persister::DELAY, |ms| std::time::Duration::from_millis(u64::from(ms)));
        Self { inner: jangseung_session::persister::Persister::with_delay(record.inner.clone(), source, report, spawn, delay) }
    }

    /// 저장을 예약한다(500ms 모으기). 이미 예약돼 있으면 아무것도 하지 않는다
    #[napi]
    pub fn schedule(&self) {
        self.inner.schedule();
    }

    /// 예약을 지운다(쓰지 않는다)
    #[napi]
    pub fn cancel(&self) {
        self.inner.cancel();
    }

    /// 예약을 지우고 쓰기를 줄에 잇는다. 앞의 쓰기가 끝난 뒤에 시작한다. 약속은 이번 쓰기가 끝날 때 풀리고, 실패하면 이유를 담는다(던지지 않는다)
    #[napi]
    pub fn flush(&self, env: Env) -> Result<AsyncBlock<Option<String>>> {
        // 줄에 잇는 것은 이 호출 안에서 한다(호출 순서가 곧 쓰기 순서다)
        let result = self.inner.flush();
        AsyncBlockBuilder::new(async move { Ok(result.await.unwrap_or_else(|_| Some("저장 줄이 끊겨 쓰기 결과를 받지 못했습니다".to_owned()))) }).build(&env)
    }

    /// 지금까지 줄에 선 쓰기가 모두 끝나면 풀린다
    #[napi]
    pub fn idle(&self, env: Env) -> Result<AsyncBlock<()>> {
        let result = self.inner.idle();
        AsyncBlockBuilder::new(async move {
            let _ = result.await;
            Ok(())
        })
        .build(&env)
    }

    /// 종료 신호 처리용: 이 스레드에서 동기로 쓴다. 던질 수 있다
    #[napi]
    pub fn flush_sync(&self, file: String, head: String, tail: String) -> Result<()> {
        self.inner.flush_sync(Path::new(&file), &head, &tail).map_err(Error::from_reason)
    }
}

#[napi(object, object_from_js = false)]
pub struct StoredSessionJs {
    /// 이 세션을 읽어 온 폴더(`<root>/<항목 이름>`). 지우기·이어받기가 폴더를 정하는 값이다(ADR-204)
    pub home: String,
    /// `history`를 뺀 나머지 JSON 객체 글자
    pub rest: String,
    /// 파일의 history를 올린 기록(logs 없음)
    pub record: SessionRecord,
    /// history를 기록에 올리지 못한 이유. 있으면 `record`는 비어 있고 그 세션은 건너뛰어야 한다
    pub history_error: Option<String>,
}

/// 세션 폴더들에서 저장된 세션을 읽는다(옛 `readSessions`): 폴더가 아닌 항목·읽을 수 없는 파일·JSON이 아니거나 형식이 다른 파일은 건너뛴다
#[napi]
pub fn read_sessions(env: Env, root: String) -> Result<AsyncBlock<Vec<StoredSessionJs>>> {
    AsyncBlockBuilder::new(async move {
        let sessions = tokio::task::spawn_blocking(move || jangseung_session::store::read_sessions(Path::new(&root)))
            .await
            .map_err(|error| Error::from_reason(format!("세션 읽기가 중단됐습니다: {error}")))?;
        Ok(sessions.into_iter().map(|stored| StoredSessionJs { home: stored.home.to_string_lossy().into_owned(), rest: stored.rest, record: SessionRecord::wrap(stored.record), history_error: stored.history_error }).collect())
    })
    .build(&env)
}

/// 세션을 지우고 복구하고 이어받는 판정의 거절 이유(ADR-204). `status`는 HTTP 상태다
#[napi(object)]
pub struct LifecycleFail {
    pub status: u32,
    pub message: String,
}

impl From<jangseung_session::lifecycle::Fail> for LifecycleFail {
    fn from(fail: jangseung_session::lifecycle::Fail) -> Self {
        Self { status: u32::from(fail.status), message: fail.message }
    }
}

/// `deleteSessionCheck`의 입력. 저장 파일(또는 메모리)의 세션 상태와 세션을 만들거나 읽어 온 폴더
#[napi(object)]
pub struct DeleteCheckInput {
    pub status: String,
    pub workspace: Option<String>,
    pub root: String,
    pub home: String,
    pub session_id: String,
    pub work_dir: String,
    pub state_dir: Option<String>,
}

/// 세션을 지우기 전의 판정(디스크를 바꾸지 않는다). 거절하면 이유를, 통과하면 null을 돌려준다
#[napi]
pub fn delete_session_check(input: DeleteCheckInput) -> Option<LifecycleFail> {
    jangseung_session::lifecycle::delete_check(&jangseung_session::lifecycle::DeleteInput {
        status: &input.status,
        workspace: input.workspace.as_deref(),
        root: &input.root,
        home: &input.home,
        session_id: &input.session_id,
        work_dir: &input.work_dir,
        state_dir: input.state_dir.as_deref(),
    })
    .err()
    .map(LifecycleFail::from)
}

/// 세션 폴더를 지운다(JS 스레드 밖에서). 지우기 직전에 폴더를 다시 확인하고, 확인하지 못하면 지우지 않고 이유를 돌려준다. 지웠거나 이미 없으면 null
#[napi]
pub fn remove_session_home(env: Env, root: String, home: String, session_id: String, user_dir: Option<String>) -> Result<AsyncBlock<Option<LifecycleFail>>> {
    AsyncBlockBuilder::new(async move {
        let result = tokio::task::spawn_blocking(move || jangseung_session::lifecycle::remove_session_home(&root, &home, &session_id, user_dir.as_deref()))
            .await
            .map_err(|error| Error::from_reason(format!("세션 폴더 지우기가 중단됐습니다: {error}")))?;
        Ok(result.err().map(LifecycleFail::from))
    })
    .build(&env)
}

/// 이어받기 전에 저장 파일이 가리키는 폴더가 세션을 읽어 온 폴더인지 본다. 거절하면 이유를, 통과하면 null을 돌려준다
#[napi]
pub fn resume_session_check(home: String, workspace: Option<String>, work_dir: String, state_dir: Option<String>) -> Option<LifecycleFail> {
    jangseung_session::lifecycle::resume_check(&home, workspace.as_deref(), &work_dir, state_dir.as_deref()).err().map(LifecycleFail::from)
}

#[napi(object)]
pub struct RecoverPlanJs {
    pub skip: bool,
    pub interrupted: bool,
    pub cleanup_terminal: bool,
    pub sandbox_id_ok: bool,
}

/// 복구할 때 세션 하나를 어떻게 할지. `owner_alive`는 TS `isProcessAlive(owner.pid)`의 결과다
#[napi]
pub fn recover_session_plan(status: String, owner_pid: f64, self_pid: f64, owner_alive: bool, sandbox_id: String) -> RecoverPlanJs {
    let plan = jangseung_session::lifecycle::recover_plan(&status, owner_pid, self_pid, owner_alive, &sandbox_id);
    RecoverPlanJs { skip: plan.skip, interrupted: plan.interrupted, cleanup_terminal: plan.cleanup_terminal, sandbox_id_ok: plan.sandbox_id_ok }
}

/// 저장 파일의 주인이 아직 그 세션을 쥐고 있을 수 있는가(#1921). `alive`는 TS `isProcessAlive(pid)`의 결과다.
/// 그 pid를 쓰는 프로세스가 `saved_at`보다 뒤에 시작했으면(다시 쓰인 pid) `false`다. 시각을 읽지 못하면 `alive` 그대로다(Rust 엔진과 같은 코어)
#[napi]
pub fn owner_may_hold(pid: f64, alive: bool, saved_at: Option<String>) -> bool {
    jangseung_io::process_start::owner_may_hold_now(pid, alive, saved_at.as_deref())
}

// ── 세션 상태 전이·멈추기·이어받기 판정·폴더 점유(ADR-205, 4f B2b) ──
// 판정은 jangseung-session(status·registry)이 한다. 부수 효과(샌드박스·터미널·관문·감시·저장)는 TS가 쥐고, 멈추기는 단계마다 `hook`으로 TS를 부른다.
// TS 껍데기: apps/studio/lib/server/session-status.ts
use jangseung_session::registry as session_registry;
use jangseung_session::status as session_status;

impl From<session_registry::Fail> for LifecycleFail {
    fn from(fail: session_registry::Fail) -> Self {
        Self { status: u32::from(fail.status), message: fail.message }
    }
}

/// 상태가 바뀐 것을 TS에 알린다. `applied`가 거짓이면 바뀌지 않았다(늦은 결과)
#[napi(object)]
pub struct StatusChangeJs {
    pub applied: bool,
    pub status: String,
    pub error: Option<String>,
}

/// `requestBoot`의 결과. `action`: `ready` · `stopped` · `wait` · `start`. `start`일 때 `generation`이 이 켜기의 세대이고, `changed`면 `status`(`starting`)로 바뀌었다
#[napi(object)]
pub struct BootRequestJs {
    pub action: String,
    pub generation: f64,
    pub changed: bool,
    pub status: String,
    pub error: Option<String>,
}

/// 멈추기의 결과. 던진 단계가 있으면 `ok`가 거짓이고 그 단계 이름과 이유가 있다
#[napi(object)]
pub struct StopResultJs {
    pub ok: bool,
    pub step: Option<String>,
    pub message: Option<String>,
}

fn stop_result(outcome: session_status::StopOutcome) -> StopResultJs {
    match outcome {
        Ok(()) => StopResultJs { ok: true, step: None, message: None },
        Err(failure) => StopResultJs { ok: false, step: Some(failure.step), message: Some(failure.message) },
    }
}

/// 세션 하나의 상태(`idle`·`starting`·`ready`·`failed`·`stopped`)와 멈추는 중 여부·켜기 세대. TS의 `Session`이 하나씩 쥔다
#[napi]
pub struct SessionState {
    inner: Arc<session_status::SessionState>,
}

#[napi]
impl SessionState {
    /// `initial`은 `idle` 또는 `starting`이다
    #[napi(constructor)]
    pub fn new(initial: String) -> Result<Self> {
        let status = session_status::SessionStatus::parse(&initial).and_then(session_status::SessionState::new).ok_or_else(|| Error::from_reason(format!("처음 상태는 idle 또는 starting이어야 합니다: {initial}")))?;
        Ok(Self { inner: Arc::new(status) })
    }

    #[napi(getter)]
    pub fn status(&self) -> String {
        self.inner.status().as_str().to_owned()
    }

    #[napi(getter)]
    pub fn error(&self) -> Option<String> {
        self.inner.error()
    }

    #[napi(getter)]
    pub fn stopping(&self) -> bool {
        self.inner.stopping()
    }

    #[napi(getter)]
    pub fn generation(&self) -> f64 {
        self.inner.generation() as f64
    }

    /// 켜기 `generation`이 지금도 이 세션의 켜기인가
    #[napi]
    pub fn live(&self, generation: f64) -> bool {
        self.inner.live(generation as u64)
    }

    #[napi]
    pub fn request_boot(&self) -> BootRequestJs {
        use session_status::BootRequest;
        let current = |change: Option<session_status::Change>, action: &str, generation: u64| {
            let changed = change.is_some();
            let change = change.unwrap_or_else(|| self.inner.current());
            BootRequestJs { action: action.to_owned(), generation: generation as f64, changed, status: change.status.as_str().to_owned(), error: change.error }
        };
        match self.inner.request_boot() {
            BootRequest::Ready => current(None, "ready", 0),
            BootRequest::Stopped => current(None, "stopped", 0),
            BootRequest::Wait => current(None, "wait", 0),
            BootRequest::Start { generation, change } => current(change, "start", generation),
        }
    }

    /// 켜기가 끝났다. 지금 세대의 켜기이고 멈추는 중이 아닐 때만 `applied`다
    #[napi]
    pub fn boot_finished(&self, generation: f64, ok: bool, error: Option<String>) -> StatusChangeJs {
        let outcome = if ok { session_status::BootOutcome::Ready } else { session_status::BootOutcome::Failed(error.unwrap_or_default()) };
        match self.inner.boot_finished(generation as u64, outcome) {
            Some(change) => StatusChangeJs { applied: true, status: change.status.as_str().to_owned(), error: change.error },
            None => {
                let current = self.inner.current();
                StatusChangeJs { applied: false, status: current.status.as_str().to_owned(), error: current.error }
            }
        }
    }

    /// `stopped`(이미 멈춤) · `joined`(다른 호출이 멈추는 중) · `started`(이 호출이 멈춘다)
    #[napi]
    pub fn begin_stop(&self) -> String {
        match self.inner.begin_stop() {
            session_status::BeginStop::AlreadyStopped => "stopped",
            session_status::BeginStop::Joined => "joined",
            session_status::BeginStop::Started => "started",
        }
        .to_owned()
    }

    /// `beginStop`이 `started`를 돌려준 호출이 부른다. 단계마다 `hook(단계 이름)`을 불러 그 부수 효과를 TS가 한다. hook은 성공하면 null, 실패하면 이유를 돌려준다(던지지 않는다)
    #[napi]
    pub fn stop(&self, env: Env, hook: ThreadsafeFunction<String, Promise<Option<String>>, String, Status, false>) -> Result<AsyncBlock<StopResultJs>> {
        let inner = self.inner.clone();
        let hook = Arc::new(hook);
        AsyncBlockBuilder::new(async move {
            let outcome = inner
                .run_stop(|name| {
                    let hook = hook.clone();
                    async move {
                        let pending = hook.call_async(name.to_owned()).await.map_err(|error| format!("{name} 단계를 부르지 못했습니다: {}", error.reason))?;
                        match pending.await {
                            Ok(None) => Ok(()),
                            Ok(Some(message)) => Err(message),
                            Err(error) => Err(error.reason.clone()),
                        }
                    }
                })
                .await;
            Ok(stop_result(outcome))
        })
        .build(&env)
    }

    /// `beginStop`이 `joined`를 돌려준 호출이 부른다. 멈추는 중인 호출이 끝나기를 기다려 그 결과를 돌려준다
    #[napi]
    pub fn join_stop(&self, env: Env) -> Result<AsyncBlock<StopResultJs>> {
        let inner = self.inner.clone();
        AsyncBlockBuilder::new(async move { Ok(stop_result(inner.join_stop().await)) }).build(&env)
    }

    // ── 세션의 바쁨: 점유와 표(ADR-207, 4f B3a). 판정은 jangseung-session의 `claim`이 한다. 표는 `token`(0이 아닌 수)이다 ──

    /// 터미널의 실행을 받을 수 없으면 그 이유(글)
    #[napi]
    pub fn terminal_busy(&self) -> Option<String> {
        self.inner.terminal_busy()
    }

    /// 터미널의 실행 하나를 연다. 못 열면 `fail.message`가 그 이유(글)다
    #[napi]
    pub fn begin_terminal_run(&self, run_id: String) -> ClaimResultJs {
        match self.inner.begin_terminal_run(&run_id) {
            Ok(ticket) => ClaimResultJs { token: ticket as f64, fail: None },
            Err(message) => ClaimResultJs { token: 0.0, fail: Some(LifecycleFail { status: 409, message }) },
        }
    }

    /// 실행의 단계(`running`·`cancelling`·`saving`)를 바꾼다. 바뀌었으면 참
    #[napi]
    pub fn set_phase(&self, token: f64, phase: String) -> bool {
        let phase = match phase.as_str() {
            "running" => jangseung_session::claim::Phase::Running,
            "cancelling" => jangseung_session::claim::Phase::Cancelling,
            "saving" => jangseung_session::claim::Phase::Saving,
            _ => return false,
        };
        self.inner.set_phase(token as u64, phase)
    }

    /// 사용자의 취소 요청. `fail`이 없으면 `started`(부른 쪽이 중단 신호를 올린다) 또는 `already`(이미 취소 중)
    #[napi]
    pub fn cancel_run(&self, run_id: String) -> CancelResultJs {
        match self.inner.cancel_run(&run_id) {
            Ok(jangseung_session::claim::CancelOutcome::Started) => CancelResultJs { outcome: "started".to_owned(), fail: None },
            Ok(jangseung_session::claim::CancelOutcome::AlreadyCancelling) => CancelResultJs { outcome: "already".to_owned(), fail: None },
            Err(fail) => CancelResultJs { outcome: String::new(), fail: Some(claim_fail(fail)) },
        }
    }

    /// 열린 실행(진행·취소 중)의 id
    #[napi]
    pub fn open_run(&self) -> Option<String> {
        self.inner.open_run()
    }

    /// 보조 작업(`restore`·`restore_backup`·`sync_remote`·`reverify`)을 시작할 수 있는가
    #[napi]
    pub fn check_task(&self, kind: String) -> Option<LifecycleFail> {
        match jangseung_session::claim::TaskKind::parse(&kind) {
            Some(kind) => self.inner.check_task(kind).err().map(claim_fail),
            None => Some(LifecycleFail { status: 500, message: format!("알 수 없는 보조 작업입니다: {kind}") }),
        }
    }

    /// 보조 작업 하나를 연다
    #[napi]
    pub fn begin_task(&self, kind: String) -> ClaimResultJs {
        match jangseung_session::claim::TaskKind::parse(&kind) {
            Some(kind) => claim_result(self.inner.begin_task(kind)),
            None => ClaimResultJs { token: 0.0, fail: Some(LifecycleFail { status: 500, message: format!("알 수 없는 보조 작업입니다: {kind}") }) },
        }
    }

    /// 기준 브랜치 따라잡기를 연다. 건너뛰면 `token`이 0이다(오류가 아니다)
    #[napi]
    pub fn begin_catch_up(&self) -> f64 {
        self.inner.begin_catch_up().map_or(0.0, |ticket| ticket as f64)
    }

    /// 표로 점유를 푼다. 표가 지금 점유의 표일 때만 풀고 참
    #[napi]
    pub fn release(&self, token: f64) -> bool {
        self.inner.release(token as u64)
    }

    /// 이 표가 지금 점유인가
    #[napi]
    pub fn holds(&self, token: f64) -> bool {
        self.inner.holds(token as u64)
    }

    /// 바쁜가(`snapshot.running`의 원본)
    #[napi(getter)]
    pub fn busy(&self) -> bool {
        self.inner.busy()
    }

    /// `running`을 보고 거절하던 곳의 판정(`set_model`·`save_requirements`·`manual_verify`·`manual_clear`·`write_requirements_doc`)
    #[napi]
    pub fn reject_busy(&self, op: String) -> Option<LifecycleFail> {
        match jangseung_session::claim::BusyOp::parse(&op) {
            Some(op) => self.inner.reject_busy(op).err().map(claim_fail),
            None => Some(LifecycleFail { status: 500, message: format!("알 수 없는 판정입니다: {op}") }),
        }
    }

    /// 원격 올리기를 연다
    #[napi]
    pub fn begin_export(&self) -> ClaimResultJs {
        claim_result(self.inner.begin_export())
    }

    #[napi]
    pub fn release_export(&self, token: f64) -> bool {
        self.inner.release_export(token as u64)
    }

    #[napi(getter)]
    pub fn exporting(&self) -> bool {
        self.inner.exporting()
    }

    /// 지우기 전의 점유 판정
    #[napi]
    pub fn delete_busy(&self) -> Option<LifecycleFail> {
        self.inner.delete_busy().err().map(claim_fail)
    }

    /// 지금 점유의 모습(시험·진단용)
    #[napi]
    pub fn claim_view(&self) -> ClaimViewJs {
        let view = self.inner.claim_view();
        ClaimViewJs { kind: view.kind, run_id: view.run_id, phase: view.phase.map(|phase| phase.as_str().to_owned()), exporting: view.exporting }
    }
}

fn claim_fail(fail: jangseung_session::lifecycle::Fail) -> LifecycleFail {
    LifecycleFail::from(fail)
}

fn claim_result(result: std::result::Result<jangseung_session::claim::Ticket, jangseung_session::lifecycle::Fail>) -> ClaimResultJs {
    match result {
        Ok(ticket) => ClaimResultJs { token: ticket as f64, fail: None },
        Err(fail) => ClaimResultJs { token: 0.0, fail: Some(claim_fail(fail)) },
    }
}

#[napi(object)]
pub struct CancelResultJs {
    /// `started` 또는 `already`. 거절이면 빈 글
    pub outcome: String,
    pub fail: Option<LifecycleFail>,
}

#[napi(object)]
pub struct ClaimViewJs {
    pub kind: Option<String>,
    pub run_id: Option<String>,
    pub phase: Option<String>,
    pub exporting: bool,
}

#[napi(object)]
pub struct ClaimResultJs {
    /// 잡았으면 풀 때 쓰는 번호
    pub token: f64,
    pub fail: Option<LifecycleFail>,
}

/// 세션 맵 수준의 상태: 실행 중인 세션의 상태, 이어받는 중인 세션, 내 폴더 세션의 폴더 점유
#[napi]
pub struct SessionRegistry {
    inner: session_registry::Registry,
}

#[napi]
impl SessionRegistry {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self { inner: session_registry::Registry::new() }
    }

    /// 실행 중인 세션(세션 맵에 든 것)을 올린다. `local`은 내 폴더 세션, `work_dir`은 그 세션의 작업 폴더(내 폴더 세션은 사용자 폴더)다. 같은 id가 있으면 바꾼다
    #[napi]
    pub fn register(&self, id: String, state: &SessionState, local: bool, work_dir: String) {
        self.inner.register(&id, state.inner.clone(), local, &work_dir);
    }

    #[napi]
    pub fn unregister(&self, id: String) {
        self.inner.unregister(&id);
    }

    /// 이어받기를 시작한다. 세션이 없으면 404, 멈추지 않았으면 409, 이미 이어받는 중이면 409. 통과하면 null이고 `resuming`에 든다
    #[napi]
    pub fn begin_resume(&self, id: String, archived: bool) -> Option<LifecycleFail> {
        self.inner.begin_resume(&id, archived).err().map(LifecycleFail::from)
    }

    #[napi]
    pub fn end_resume(&self, id: String) {
        self.inner.end_resume(&id);
    }

    #[napi]
    pub fn resuming(&self, id: String) -> bool {
        self.inner.resuming(&id)
    }

    /// 내 폴더 세션이 쓸 폴더를 잡는다. 글자가 같거나 폴더의 정체(장치·inode)가 같은 폴더에서 실행 중인 다른 세션이 있거나 다른 시작이 잡고 있으면 거절한다
    #[napi]
    pub fn claim_folder(&self, root: String, session_id: Option<String>) -> ClaimResultJs {
        match self.inner.claim_folder(&root, session_id.as_deref()) {
            Ok(token) => ClaimResultJs { token: token as f64, fail: None },
            Err(fail) => ClaimResultJs { token: 0.0, fail: Some(LifecycleFail::from(fail)) },
        }
    }

    #[napi]
    pub fn release_claim(&self, token: f64) {
        self.inner.release_claim(token as u64);
    }

    #[napi]
    pub fn claimed(&self) -> u32 {
        self.inner.claimed() as u32
    }
}

// ── 세션 만들기의 순서와 치우기(ADR-206, 4f B2c) ──
// 순서와 실패 처리는 jangseung-session(create)이 정한다. 단계(복제·프로젝트 읽기·로그인 확인·샌드박스 만들기)와 치우기(샌드박스·맵·레지스트리)는 `hook`으로 TS를 부르고,
// 세션 폴더는 코어가 배타적으로 만들고 B2a의 `remove_session_home`으로 지운다. TS 껍데기: apps/studio/lib/server/session-create.ts
use jangseung_session::create as session_create;

#[napi(object)]
pub struct CreateRunInput {
    pub root: String,
    pub home: String,
    pub session_id: String,
    /// 내 폴더 세션의 사용자 폴더(없으면 작업 복사본 세션)
    pub user_dir: Option<String>,
}

#[napi(object)]
pub struct CreateUndoErrorJs {
    pub name: String,
    pub message: String,
}

/// 만들기의 결과. 실패하면 `ok`가 거짓이고 실패한 단계 이름과 원래 이유가 있다. `undo_errors`는 치우다 실패한 것이다(원래 오류가 아니다)
#[napi(object)]
pub struct CreateResultJs {
    pub ok: bool,
    pub step: Option<String>,
    pub message: Option<String>,
    pub undo_errors: Vec<CreateUndoErrorJs>,
}

/// 세션을 만든다. 단계마다 `hook(단계 이름)`을 부르고, 실패하면 끝낸 단계의 치우기를 거꾸로 `hook(치우기 이름)`으로 부른 뒤 세션 폴더를 지운다.
/// hook은 성공하면 null, 실패하면 이유를 돌려준다(던지지 않는다)
#[napi]
pub fn create_session_run(env: Env, input: CreateRunInput, hook: ThreadsafeFunction<String, Promise<Option<String>>, String, Status, false>) -> Result<AsyncBlock<CreateResultJs>> {
    let hook = Arc::new(hook);
    AsyncBlockBuilder::new(async move {
        let create_input = session_create::CreateInput { root: &input.root, home: &input.home, session_id: &input.session_id, user_dir: input.user_dir.as_deref() };
        let outcome = session_create::run_create(&create_input, |name| {
            let hook = hook.clone();
            async move {
                let pending = hook.call_async(name.to_owned()).await.map_err(|error| format!("{name} 단계를 부르지 못했습니다: {}", error.reason))?;
                match pending.await {
                    Ok(None) => Ok(()),
                    Ok(Some(message)) => Err(message),
                    Err(error) => Err(error.reason.clone()),
                }
            }
        })
        .await;
        Ok(match outcome {
            Ok(()) => CreateResultJs { ok: true, step: None, message: None, undo_errors: Vec::new() },
            Err(failure) => CreateResultJs {
                ok: false,
                step: Some(failure.step),
                message: Some(failure.message),
                undo_errors: failure.undo_errors.into_iter().map(|(name, message)| CreateUndoErrorJs { name, message }).collect(),
            },
        })
    })
    .build(&env)
}

// ── 세션 터미널의 닫기가 쓰는 끝 상태와 단계 호출(RunCallJs) ──
// 옛 채팅식 요청 실행의 끝 결정·단계 순서(`runRequest`·`runOutcome*`)는 채팅 경로와 함께 지웠다(#1493)
use jangseung_session::outcome as session_outcome;

#[napi(object)]
pub struct RunCallJs {
    pub step: String,
    pub arg: String,
}

// ── 세션 터미널 실행의 닫기·열린 실행·CLI 종료·위반 갈 곳(ADR-210, 4f B4a). 판정은 jangseung-session의 `terminal`이 한다. 표는 `beginTerminalRun`이 준 `token`이다 ──
use jangseung_session::terminal as session_terminal;

/// 닫기를 시작할 때의 입력. `kind`가 `settle`이면 `status`만 본다(`done`·`cancelled` 등 끝 상태). `abandon`이면 나머지 사실을 모두 본다
#[napi(object)]
pub struct TerminalCloseInputJs {
    /// `abandon` 또는 `settle`
    pub kind: String,
    /// `abandon`: `failed`·`cancelled`·`error`. `settle`: `done`·`failed`·`awaiting_input`·`error`·`cancelled`
    pub status: String,
    pub stopping: bool,
    pub platform_failure: bool,
    pub local: bool,
    pub ready: bool,
    pub booted: bool,
    pub has_reason: bool,
}

#[napi(object)]
pub struct TerminalCloseDecisionJs {
    /// `none`·`revert`·`revert_host_only`·`notice_platform`·`notice_kept`
    pub action: String,
    pub status: String,
    /// `stopped`·`platform_kept`·`kept`·`reverted`·`cancelled_report`·`settled`
    pub text: String,
}

fn finished_status(text: &str) -> Option<session_outcome::FinishedStatus> {
    use session_outcome::FinishedStatus as F;
    Some(match text {
        "done" => F::Done,
        "failed" => F::Failed,
        "awaiting_input" => F::AwaitingInput,
        "error" => F::Error,
        "cancelled" => F::Cancelled,
        _ => return None,
    })
}

#[napi]
impl SessionState {
    /// 지금 열린 터미널 실행인가(옛 `session.run && !settled && !cancel.aborted`)
    #[napi]
    pub fn terminal_run_open(&self, token: f64) -> bool {
        self.inner.terminal_run_open(token as u64)
    }

    /// 닫기를 시작한 실행인가(옛 `settled`). 모르는 표도 닫힌 것이다
    #[napi]
    pub fn terminal_run_closed(&self, token: f64) -> bool {
        self.inner.terminal_run_closed(token as u64)
    }

    /// 닫기를 시작한다. 처음 부른 호출에만 할 일을 돌려준다(이미 닫았거나 모르는 표면 null). 알 수 없는 끝 상태는 던진다
    #[napi]
    pub fn terminal_close_begin(&self, token: f64, input: TerminalCloseInputJs) -> Result<Option<TerminalCloseDecisionJs>> {
        let kind = match input.kind.as_str() {
            "abandon" => {
                let status = session_terminal::EndStatus::parse(&input.status).ok_or_else(|| Error::from_reason(format!("알 수 없는 끝 상태입니다: {}", input.status)))?;
                session_terminal::CloseKind::Abandon(session_terminal::CloseFacts {
                    status,
                    stopping: input.stopping,
                    platform_failure: input.platform_failure,
                    local: input.local,
                    ready: input.ready,
                    booted: input.booted,
                    has_reason: input.has_reason,
                })
            }
            "settle" => session_terminal::CloseKind::Settle(finished_status(&input.status).ok_or_else(|| Error::from_reason(format!("알 수 없는 끝 상태입니다: {}", input.status)))?),
            other => return Err(Error::from_reason(format!("알 수 없는 닫기 종류입니다: {other}"))),
        };
        Ok(self.inner.begin_terminal_close(token as u64, kind).map(|decision| TerminalCloseDecisionJs {
            action: decision.action.as_str().to_owned(),
            status: decision.status.as_str().to_owned(),
            text: decision.text.as_str().to_owned(),
        }))
    }

    /// `terminalCloseBegin`이 값을 준 호출이 곧바로 부른다. 단계마다 `hook({ step, arg })`를 불러 부수 효과를 TS가 하고, 순서와 표로 점유 풀기는 코어가 한다.
    /// hook은 성공하면 null, 실패하면 이유를 돌려준다(던지지 않는다. 실패해도 코어는 끝까지 가서 점유를 푼다)
    #[napi]
    pub fn terminal_close_run(&self, env: Env, token: f64, hook: ThreadsafeFunction<RunCallJs, Promise<Option<String>>, RunCallJs, Status, false>) -> Result<AsyncBlock<()>> {
        let inner = self.inner.clone();
        let hook = Arc::new(hook);
        AsyncBlockBuilder::new(async move {
            inner
                .run_terminal_close(token as u64, |name, arg| {
                    let hook = hook.clone();
                    async move {
                        let call = RunCallJs { step: name.to_owned(), arg: arg.to_owned() };
                        if let Ok(pending) = hook.call_async(call).await {
                            let _ = pending.await;
                        }
                    }
                })
                .await;
            Ok(())
        })
        .build(&env)
    }

    /// CLI가 끝났다. `nothing`·`defer`(검사 중이라 미룸, 미뤘다는 표시를 남긴다)·`failed`·`cancelled`(그 끝 상태로 닫는다)
    #[napi]
    pub fn terminal_cli_ended(&self, token: f64, checking: bool, has_feedback: bool) -> String {
        match self.inner.terminal_cli_ended(token as u64, checking, has_feedback) {
            session_terminal::CliEnded::Nothing => "nothing",
            session_terminal::CliEnded::Defer => "defer",
            session_terminal::CliEnded::Close(session_terminal::EndStatus::Failed) => "failed",
            session_terminal::CliEnded::Close(session_terminal::EndStatus::Cancelled) => "cancelled",
            session_terminal::CliEnded::Close(session_terminal::EndStatus::Error) => "error",
        }
        .to_owned()
    }

    /// 턴이 API 오류로 끝났다(StopFailure). `nothing`·`defer`(검사 중이라 미룸, 미뤘다는 표시를 남긴다)·`failed`(실패로 닫는다)
    #[napi]
    pub fn terminal_turn_failed(&self, token: f64, checking: bool) -> String {
        match self.inner.terminal_turn_failed(token as u64, checking) {
            session_terminal::CliEnded::Nothing => "nothing",
            session_terminal::CliEnded::Defer => "defer",
            session_terminal::CliEnded::Close(session_terminal::EndStatus::Failed) => "failed",
            session_terminal::CliEnded::Close(session_terminal::EndStatus::Cancelled) => "cancelled",
            session_terminal::CliEnded::Close(session_terminal::EndStatus::Error) => "error",
        }
        .to_owned()
    }

    /// 검사가 재시도로 끝났다. `feedback`(에이전트에게 돌려준다) 또는 `close_failed`(받을 CLI가 없어 실패로 닫는다)
    #[napi]
    pub fn terminal_retry(&self, token: f64) -> String {
        match self.inner.terminal_retry(token as u64) {
            session_terminal::Retry::Feedback => "feedback",
            session_terminal::Retry::CloseFailed => "close_failed",
        }
        .to_owned()
    }

    /// 감시가 위반을 찾았다. `ignore`·`close_open_run`·`defer`
    #[napi]
    pub fn terminal_violation_route(&self, token: f64, alive: bool) -> String {
        match self.inner.terminal_violation_route(token as u64, alive) {
            session_terminal::ViolationRoute::Ignore => "ignore",
            session_terminal::ViolationRoute::CloseOpenRun => "close_open_run",
            session_terminal::ViolationRoute::Defer => "defer",
        }
        .to_owned()
    }
}

/// 닫기 판정(시험·진단용. 실행은 `terminalCloseBegin`이 코어 안에서 같은 판정을 쓴다)
#[napi]
pub fn terminal_decide_close(input: TerminalCloseInputJs) -> Result<TerminalCloseDecisionJs> {
    let status = session_terminal::EndStatus::parse(&input.status).ok_or_else(|| Error::from_reason(format!("알 수 없는 끝 상태입니다: {}", input.status)))?;
    let decision = session_terminal::decide_close(&session_terminal::CloseFacts {
        status,
        stopping: input.stopping,
        platform_failure: input.platform_failure,
        local: input.local,
        ready: input.ready,
        booted: input.booted,
        has_reason: input.has_reason,
    });
    Ok(TerminalCloseDecisionJs { action: decision.action.as_str().to_owned(), status: decision.status.as_str().to_owned(), text: decision.text.as_str().to_owned() })
}

// ── 세션 터미널의 요청 시작·쓰기 직전·MCP 판정(ADR-211, 4f B4b). 순수 판정이다: 사실은 TS가 읽어 넘기고 결정만 돌려준다 ──

/// 요청 시작 판정의 사실
#[napi(object)]
pub struct TerminalPromptFactsJs {
    pub open_run: bool,
    pub run_read_only: bool,
    pub prompt_read_only: bool,
    pub busy: bool,
    pub slash: bool,
    pub budget: bool,
}

#[napi(object)]
pub struct TerminalPromptDecisionJs {
    /// `attach`·`block`·`nothing`·`open`
    pub kind: String,
    /// `attach`일 때: 이 실행에 읽기만을 켠다
    pub mark_read_only: bool,
    /// `attach`일 때: 이어 붙은 뒤 실행이 읽기만이다
    pub read_only: bool,
    /// `block`일 때: `busy`·`budget`. 아니면 빈 글
    pub block: String,
}

/// 요청 시작(UserPromptSubmit) 판정
#[napi]
pub fn terminal_decide_prompt(facts: TerminalPromptFactsJs) -> TerminalPromptDecisionJs {
    use session_terminal::prompt::{decide_prompt, PromptBlock, PromptDecision, PromptFacts};
    let decision = decide_prompt(&PromptFacts {
        open_run: facts.open_run,
        run_read_only: facts.run_read_only,
        prompt_read_only: facts.prompt_read_only,
        busy: facts.busy,
        slash: facts.slash,
        budget: facts.budget,
    });
    let empty = |kind: &str| TerminalPromptDecisionJs { kind: kind.to_owned(), mark_read_only: false, read_only: false, block: String::new() };
    match decision {
        PromptDecision::Attach { mark_read_only, read_only } => TerminalPromptDecisionJs { mark_read_only, read_only, ..empty("attach") },
        PromptDecision::Block(PromptBlock::Busy) => TerminalPromptDecisionJs { block: "busy".to_owned(), ..empty("block") },
        PromptDecision::Block(PromptBlock::Budget) => TerminalPromptDecisionJs { block: "budget".to_owned(), ..empty("block") },
        PromptDecision::Nothing => empty("nothing"),
        PromptDecision::Open => empty("open"),
    }
}

/// 쓰기 직전·MCP 판정의 사실
#[napi(object)]
pub struct TerminalPreToolFactsJs {
    pub read_tool: bool,
    pub budget: bool,
    /// 도구가 속할 실행을 얻었다(거짓이면 바쁨)
    pub got_run: bool,
    pub read_only: bool,
    /// `none`·`max_turns`·`budget`. 그 밖의 글은 알아보지 못한 것이라 거절한다
    pub limit: String,
    pub out_of_scope: bool,
    pub closed: bool,
}

#[napi(object)]
pub struct TerminalPreToolDecisionJs {
    pub allow: bool,
    /// 거절할 때의 까닭 종류. 허용이면 빈 글
    pub deny: String,
}

/// 쓰기 직전(PreToolUse)·b-studio 도구(MCP) 판정. 기다림 앞과 뒤에서 그 순간의 사실로 부르고, 뒤의 답이 최종이다
#[napi]
pub fn terminal_decide_pre_tool(facts: TerminalPreToolFactsJs) -> TerminalPreToolDecisionJs {
    use session_terminal::prompt::{decide_pre_tool, Limit, PreToolDecision, PreToolFacts, RunAccess};
    let decision = decide_pre_tool(&PreToolFacts {
        read_tool: facts.read_tool,
        budget: facts.budget,
        access: if facts.got_run { RunAccess::Got } else { RunAccess::Busy },
        read_only: facts.read_only,
        limit: Limit::parse(&facts.limit),
        out_of_scope: facts.out_of_scope,
        closed: facts.closed,
    });
    match decision {
        PreToolDecision::Allow => TerminalPreToolDecisionJs { allow: true, deny: String::new() },
        PreToolDecision::Deny(kind) => TerminalPreToolDecisionJs { allow: false, deny: kind.as_str().to_owned() },
    }
}

/// 다음 요청에 켜 둔 확인 선언 변경 허용을 이 실행이 가져가는가(ADR-164, ADR-211)
#[napi]
pub fn terminal_takes_check_changes(opened_by_prompt: bool, read_only: bool, allowed_next: bool) -> bool {
    session_terminal::prompt::takes_check_changes(opened_by_prompt, read_only, allowed_next)
}

/// 요청 글의 분류(ADR-215)
#[napi(object)]
pub struct TerminalPromptClassJs {
    /// 읽기만 요청이다(감싸개를 끝까지 벗기며 하나라도 표시로 시작하면 참, 벗기기가 끝나지 않아도 참)
    pub read_only: bool,
    /// 감싸개를 한 번 벗기고 자른 글이 `/`로 시작한다
    pub slash_command: bool,
    /// 감싸개를 한 번 벗기고 앞뒤 빈칸을 자른 글
    pub unwrapped: String,
}

/// 요청 글을 분류한다(순수 함수)
#[napi]
pub fn terminal_classify_prompt(text: String) -> TerminalPromptClassJs {
    let class = session_terminal::classify::classify_prompt(&text);
    TerminalPromptClassJs { read_only: class.read_only, slash_command: class.slash_command, unwrapped: class.unwrapped }
}

/// 읽기 도구인가(Claude Code와 Codex의 표를 함께 본다). 열린 것은 정확히 일치하는 이름뿐이다
#[napi]
pub fn terminal_is_read_tool(name: String) -> bool {
    session_terminal::classify::is_read_tool(session_terminal::watch::CliKind::Claude, &name)
}

/// 갈래별 읽기 도구인가. 모르는 갈래 이름은 거짓이다(여는 쪽이라 좁게)
#[napi]
pub fn terminal_is_read_tool_for(kind: String, name: String) -> bool {
    session_terminal::watch::CliKind::parse(&kind).is_some_and(|kind| session_terminal::classify::is_read_tool(kind, &name))
}

/// 읽기만이 앞선 변경이 있는 실행에 이어 켜질 때 턴 끝에 표시하는가. `changed_before`: 0 없음·1 있음·그 밖(읽지 못함)은 있는 것으로 본다
#[napi]
pub fn terminal_read_only_after_work(already_read_only: bool, verification_started: bool, changed_before: i32) -> bool {
    let changed = match changed_before {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    session_terminal::classify::read_only_after_work(already_read_only, verification_started, changed)
}

// ── 세션 터미널의 턴 끝(Stop 훅) 판정(ADR-212, 4f B4c). 순수 판정이다: 사실은 TS가 읽어 넘기고 다음 할 일만 돌려준다 ──

/// 게이트 앞 단계의 사실. 글 값(`git`·`fingerprint`·`unchanged`·`card`)은 알아보지 못하면 닫는 쪽으로 읽는다
#[napi(object)]
pub struct TerminalTurnEndFactsJs {
    pub closed: bool,
    pub pending_violation: bool,
    pub violation: bool,
    pub read_only: bool,
    pub read_only_after_work: bool,
    /// `unread`·`aligned`·`failed`
    pub git: String,
    /// `unread`·`same`·`different`·`unknown`
    pub fingerprint: String,
    pub verification: bool,
    /// `unread`·`yes`·`no`·`unknown`
    pub unchanged: String,
    pub done_tests: bool,
    pub has_card: bool,
    /// `unread`·`inside`·`outside`
    pub card: String,
    pub unsettled_attempts: u32,
    pub gate_attempts: u32,
    pub max_attempts: u32,
}

#[napi(object)]
pub struct TerminalTurnEndStepJs {
    /// `nothing`·`fail_pending_violation`·`fail_violation`·`need_git`·`git_failed`·`need_fingerprint`·`read_only_fail`·`read_only_done`·`need_unchanged`·`settle_unchanged`·`run_done_tests`·`need_card_scope`·`card_retry`·`card_exhausted`·`run_gate`
    pub kind: String,
    /// `need_git`일 때: 직접 만든 커밋을 풀어 검증에 넣는가
    pub allow_unwind: bool,
    /// `read_only_fail`일 때: 바뀌었는지 확인하지 못했다
    pub unverified: bool,
}

/// 턴 끝의 게이트 앞 판정. 읽지 않은 사실(`unread`)이 필요한 칸에 닿으면 `need_*`를 돌려준다
#[napi]
pub fn terminal_decide_turn_end(facts: TerminalTurnEndFactsJs) -> TerminalTurnEndStepJs {
    use session_terminal::turn_end::{decide_turn_end, CardScope, Fingerprint, GitCheck, TurnEndFacts, TurnEndStep, Unchanged};
    let step = decide_turn_end(&TurnEndFacts {
        closed: facts.closed,
        pending_violation: facts.pending_violation,
        violation: facts.violation,
        read_only: facts.read_only,
        read_only_after_work: facts.read_only_after_work,
        git: GitCheck::parse(&facts.git),
        fingerprint: Fingerprint::parse(&facts.fingerprint),
        verification: facts.verification,
        unchanged: Unchanged::parse(&facts.unchanged),
        done_tests: facts.done_tests,
        has_card: facts.has_card,
        card: CardScope::parse(&facts.card),
        unsettled_attempts: facts.unsettled_attempts,
        gate_attempts: facts.gate_attempts,
        max_attempts: facts.max_attempts,
    });
    let of = |kind: &str| TerminalTurnEndStepJs { kind: kind.to_owned(), allow_unwind: false, unverified: false };
    match step {
        TurnEndStep::Nothing => of("nothing"),
        TurnEndStep::FailPendingViolation => of("fail_pending_violation"),
        TurnEndStep::FailViolation => of("fail_violation"),
        TurnEndStep::NeedGit { allow_unwind } => TerminalTurnEndStepJs { allow_unwind, ..of("need_git") },
        TurnEndStep::GitFailed => of("git_failed"),
        TurnEndStep::NeedFingerprint => of("need_fingerprint"),
        TurnEndStep::ReadOnlyFail { unverified } => TerminalTurnEndStepJs { unverified, ..of("read_only_fail") },
        TurnEndStep::ReadOnlyDone => of("read_only_done"),
        TurnEndStep::NeedUnchanged => of("need_unchanged"),
        TurnEndStep::SettleUnchanged => of("settle_unchanged"),
        TurnEndStep::RunDoneTests => of("run_done_tests"),
        TurnEndStep::NeedCardScope => of("need_card_scope"),
        TurnEndStep::CardRetry => of("card_retry"),
        TurnEndStep::CardExhausted => of("card_exhausted"),
        TurnEndStep::RunGate => of("run_gate"),
    }
}

/// 게이트(또는 완료 검사) 뒤의 사실
#[napi(object)]
pub struct TerminalGateFactsJs {
    /// `gate`·`done_tests`. 알아보지 못하면 `gate`
    pub path: String,
    /// `pass`·`retry`·`exhausted`. 그 밖은 알아보지 못한 결과다
    pub outcome: String,
    pub cancelled: bool,
    pub max_turns_limit: bool,
    pub violation: bool,
    pub unsettled_attempts: u32,
    pub gate_attempts: u32,
    pub max_attempts: u32,
}

#[napi(object)]
pub struct TerminalGateStepJs {
    /// `throw_cancel`·`pass`·`fail_violation`·`retry`·`exhaust`·`unknown`
    pub kind: String,
    /// `exhaust`일 때: 턴 상한 때문이다
    pub max_turns: bool,
    /// `exhaust`일 때: 게이트 밖 사유와 게이트의 횟수를 합쳐 상한에 닿았다
    pub attempts: bool,
}

/// 게이트 뒤 판정: 취소 → 턴 상한 → 통과면 위반 → 재시도·소진
#[napi]
pub fn terminal_decide_gate_outcome(facts: TerminalGateFactsJs) -> TerminalGateStepJs {
    use session_terminal::turn_end::{decide_gate_outcome, GateFacts, GateKind, GatePath, GateStep};
    let step = decide_gate_outcome(&GateFacts {
        path: GatePath::parse(&facts.path),
        outcome: GateKind::parse(&facts.outcome),
        cancelled: facts.cancelled,
        max_turns_limit: facts.max_turns_limit,
        violation: facts.violation,
        unsettled_attempts: facts.unsettled_attempts,
        gate_attempts: facts.gate_attempts,
        max_attempts: facts.max_attempts,
    });
    let of = |kind: &str| TerminalGateStepJs { kind: kind.to_owned(), max_turns: false, attempts: false };
    match step {
        GateStep::ThrowCancel => of("throw_cancel"),
        GateStep::Pass => of("pass"),
        GateStep::FailViolation => of("fail_violation"),
        GateStep::Retry => of("retry"),
        GateStep::Exhaust { max_turns, attempts } => TerminalGateStepJs { max_turns, attempts, ..of("exhaust") },
        GateStep::Unknown => of("unknown"),
    }
}

/// 체크포인트를 남긴 직후 판정: 남기는 동안 위반이 왔으면 `fail_violation`, 아니면 `settle`
#[napi]
pub fn terminal_decide_after_checkpoint(violation: bool) -> String {
    match session_terminal::turn_end::decide_after_checkpoint(violation) {
        session_terminal::turn_end::SavedStep::Settle => "settle".to_owned(),
        session_terminal::turn_end::SavedStep::FailViolation => "fail_violation".to_owned(),
    }
}

// ── 세션 터미널 턴 끝의 나머지(ADR-217, 4f B5c): 예외 경로 분류·게이트 밖 사유·남은 체크포인트·게이트 시간 상한. 순수 판정이다 ──

/// 저장이 남긴 체크포인트를 알아본다. `head_read`: `empty`(읽었고 없음)·`sha`(`head`가 지금 HEAD)·그 밖은 읽지 못함. 결과: `yes`·`no`·`unknown`
#[napi]
pub fn terminal_landed_state(committed: Option<String>, head_read: String, head: Option<String>) -> String {
    use session_terminal::turn_end_rest::{landed_state, HeadRead, Landed};
    let head_text = head.unwrap_or_default();
    let read = match head_read.as_str() {
        "empty" => HeadRead::Empty,
        "sha" => HeadRead::Sha(&head_text),
        _ => HeadRead::Failed,
    };
    match landed_state(committed.as_deref(), read) {
        Landed::Yes => "yes",
        Landed::No => "no",
        Landed::Unknown => "unknown",
    }
    .to_owned()
}

/// 예외 경로의 사실
#[napi(object)]
pub struct TerminalErrorFactsJs {
    pub stopped: bool,
    /// `yes`·`no`·`unknown`. 알아보지 못하면 `unknown`
    pub landed: String,
    pub run_cancelled: bool,
    pub deadline_exceeded: bool,
    /// 던져진 오류가 이번 실행에서 샌드박스를 켜지 못해 난 오류이고 그 켜기 실패가 플랫폼 쪽이었다
    pub boot_platform_failure: bool,
}

#[napi(object)]
pub struct TerminalErrorCloseJs {
    /// `stopped`·`keep_landed`·`cancelled`·`deadline`·`platform`·`failure`
    pub kind: String,
    /// `failure`일 때: 남은 체크포인트를 읽지 못했다
    pub landed_unknown: bool,
}

/// 턴 끝이 던졌을 때 무엇으로 닫을지: 멈춤 → 남은 체크포인트 → 취소 → 시간 상한 → 플랫폼 실패 → 오류
#[napi]
pub fn terminal_decide_turn_end_error(facts: TerminalErrorFactsJs) -> TerminalErrorCloseJs {
    use session_terminal::turn_end_rest::{decide_turn_end_error, ErrorClose, ErrorFacts, Landed};
    let landed = match facts.landed.as_str() {
        "yes" => Landed::Yes,
        "no" => Landed::No,
        _ => Landed::Unknown,
    };
    let close = decide_turn_end_error(&ErrorFacts {
        stopped: facts.stopped,
        landed,
        run_cancelled: facts.run_cancelled,
        deadline_exceeded: facts.deadline_exceeded,
        boot_platform_failure: facts.boot_platform_failure,
    });
    let of = |kind: &str, landed_unknown: bool| TerminalErrorCloseJs { kind: kind.to_owned(), landed_unknown };
    match close {
        ErrorClose::Stopped => of("stopped", false),
        ErrorClose::KeepLanded => of("keep_landed", false),
        ErrorClose::Cancelled => of("cancelled", false),
        ErrorClose::Deadline => of("deadline", false),
        ErrorClose::Platform => of("platform", false),
        ErrorClose::Failure { landed_unknown } => of("failure", landed_unknown),
    }
}

/// 체크포인트를 남기는 중인 실행을 위반을 적을 실행으로 받아들이는가
#[napi]
pub fn terminal_saving_accepts(has_saving: bool, attached_as_session_run: bool, closed: bool) -> bool {
    session_terminal::turn_end_rest::saving_accepts(has_saving, attached_as_session_run, closed)
}

/// 저장 중이던 실행을 다시 여는가
#[napi]
pub fn terminal_should_reattach(session_has_run: bool, closed: bool) -> bool {
    session_terminal::turn_end_rest::should_reattach(session_has_run, closed)
}

/// 체크포인트 저장이 던진 오류의 갈 곳. `kind`: `head_moved`·`staged_mismatch`·그 밖. 결과: `reconcile_then_rethrow`·`retry_moved`·`rethrow`
#[napi]
pub fn terminal_decide_save_failure(kind: String) -> String {
    use session_terminal::turn_end_rest::{decide_save_failure, SaveFailure, SaveStep};
    match decide_save_failure(SaveFailure::parse(&kind)) {
        SaveStep::ReconcileThenRethrow => "reconcile_then_rethrow",
        SaveStep::RetryMoved => "retry_moved",
        SaveStep::Rethrow => "rethrow",
    }
    .to_owned()
}

/// 게이트 단계의 사실. 글 값은 알아보지 못하면 닫는 쪽으로 읽는다
#[napi(object)]
pub struct TerminalGateStageFactsJs {
    pub deadline_exceeded: bool,
    pub pause_failed: bool,
    /// `unread`·`clear`·`found`
    pub rejected: String,
    /// `unread`·`pass`·`retry`·`exhausted`
    pub gate: String,
    /// `unread`·`clear`·`found`
    pub moved: String,
    /// `unread`·`clear`·`found`(실패)
    pub done_tests: String,
}

#[napi(object)]
pub struct TerminalGateStageStepJs {
    /// `need_rejected`·`need_gate`·`need_moved`·`need_done_tests`·`final`
    pub kind: String,
    /// `final`일 때: `pass`·`gate`·`unsettled`·`deadline`
    pub end: String,
    /// `end`가 `gate`일 때: `retry`·`exhausted`·`unknown`
    pub gate: String,
    /// `end`가 `unsettled`일 때: `pause_failed`·`rejected`·`moved`·`done_tests_failed`
    pub unsettled: String,
}

/// 게이트 단계 판정: 시간 상한 → 멈추지 못함 → 거절된 경로 → 게이트 → 통과 뒤 바뀜 → 완료 검사
#[napi]
pub fn terminal_decide_gate_stage(facts: TerminalGateStageFactsJs) -> TerminalGateStageStepJs {
    use session_terminal::turn_end_rest::{decide_gate_stage, GateRead, GateStageFacts, GateStageStep, Probe, StageFinal, Unsettled};
    let step = decide_gate_stage(&GateStageFacts {
        deadline_exceeded: facts.deadline_exceeded,
        pause_failed: facts.pause_failed,
        rejected: Probe::parse(&facts.rejected),
        gate: GateRead::parse(&facts.gate),
        moved: Probe::parse(&facts.moved),
        done_tests: Probe::parse(&facts.done_tests),
    });
    let of = |kind: &str, end: &str, gate: &str, unsettled: &str| TerminalGateStageStepJs { kind: kind.to_owned(), end: end.to_owned(), gate: gate.to_owned(), unsettled: unsettled.to_owned() };
    match step {
        GateStageStep::NeedRejected => of("need_rejected", "", "", ""),
        GateStageStep::NeedGate => of("need_gate", "", "", ""),
        GateStageStep::NeedMoved => of("need_moved", "", "", ""),
        GateStageStep::NeedDoneTests => of("need_done_tests", "", "", ""),
        GateStageStep::Final(StageFinal::Pass) => of("final", "pass", "", ""),
        GateStageStep::Final(StageFinal::Deadline) => of("final", "deadline", "", ""),
        GateStageStep::Final(StageFinal::Gate(read)) => of(
            "final",
            "gate",
            match read {
                GateRead::Retry => "retry",
                GateRead::Exhausted => "exhausted",
                _ => "unknown",
            },
            "",
        ),
        GateStageStep::Final(StageFinal::Unsettled(reason)) => of(
            "final",
            "unsettled",
            "",
            match reason {
                Unsettled::PauseFailed => "pause_failed",
                Unsettled::Rejected => "rejected",
                Unsettled::Moved => "moved",
                Unsettled::DoneTestsFailed => "done_tests_failed",
            },
        ),
    }
}

/// 게이트 시간 상한(ms): Stop 훅 상한(초)보다 여유만큼 앞이다
#[napi]
pub fn terminal_gate_deadline_ms(hook_seconds: u32) -> f64 {
    session_terminal::turn_end_rest::gate_deadline_ms(hook_seconds) as f64
}

// ── Git 맞추기·기억·되돌리기 조합·직접 수정 가르기(ADR-218, 4f B5d). 순수 판정이다: Git 읽기·행동과 알림은 TS가 한다 ──
use jangseung_session::git_realign;

/// 맞추기 판정의 사실
#[napi(object)]
pub struct GitRealignFactsJs {
    pub remembered_head: String,
    pub remembered_branch: String,
    pub head: String,
    /// 분리된 HEAD면 없다
    pub branch: Option<String>,
    /// 기억한 체크포인트가 지금 HEAD의 조상인가. 읽지 않았으면 없다
    pub ancestor: Option<bool>,
    pub allow_unwind: bool,
}

#[napi(object)]
pub struct GitRealignStepJs {
    /// `need_ancestor`·`same`·`unwind`·`restore`
    pub kind: String,
    /// `restore`일 때: `detached`·`branch_changed`·`foreign_commits`·`rewound`·`moved_during_action`
    pub reason: String,
}

fn git_reason_name(reason: git_realign::Reason) -> &'static str {
    match reason {
        git_realign::Reason::Detached => "detached",
        git_realign::Reason::BranchChanged => "branch_changed",
        git_realign::Reason::ForeignCommits => "foreign_commits",
        git_realign::Reason::Rewound => "rewound",
        git_realign::Reason::MovedDuringAction => "moved_during_action",
    }
}

/// 맞추기 판정: 같음 → (조상 읽기) → 풀기 또는 되돌리기
#[napi]
pub fn git_decide_realign(facts: GitRealignFactsJs) -> GitRealignStepJs {
    use git_realign::{Realign, RealignStep};
    let step = git_realign::decide_realign(&git_realign::RealignFacts {
        remembered_head: &facts.remembered_head,
        remembered_branch: &facts.remembered_branch,
        head: &facts.head,
        branch: facts.branch.as_deref(),
        ancestor: facts.ancestor,
        allow_unwind: facts.allow_unwind,
    });
    let of = |kind: &str, reason: &str| GitRealignStepJs { kind: kind.to_owned(), reason: reason.to_owned() };
    match step {
        RealignStep::NeedAncestor => of("need_ancestor", ""),
        RealignStep::Done(Realign::Same) => of("same", ""),
        RealignStep::Done(Realign::Unwind) => of("unwind", ""),
        RealignStep::Done(Realign::Restore(reason)) => of("restore", git_reason_name(reason)),
    }
}

/// 풀거나 되돌린 뒤 다시 읽은 끝 상태가 기억과 같은가. `read`가 거짓이면 읽지 못한 것이다
#[napi]
pub fn git_after_action_aligned(remembered_head: String, remembered_branch: String, read: bool, head: Option<String>, branch: Option<String>) -> bool {
    let owned = if read { head.map(|head| (head, branch)) } else { None };
    let view = owned.as_ref().map(|(head, branch)| (head.as_str(), branch.as_deref()));
    git_realign::after_action(&remembered_head, &remembered_branch, view) == git_realign::After::Aligned
}

#[napi(object)]
pub struct GitMemoryJs {
    pub branch: String,
    pub last_checkpoint: String,
    pub origin_url: Option<String>,
}

/// b-studio가 HEAD를 움직인 자리에서 기억할 값. 모르면(머리·브랜치를 읽지 못함, 분리된 HEAD) 없다
#[napi]
pub fn git_decide_remember(head: String, branch: Option<String>, created: Option<String>) -> Option<GitMemoryJs> {
    git_realign::decide_remember(&head, branch.as_deref(), created.as_deref()).map(|memory| GitMemoryJs { branch: memory.branch, last_checkpoint: memory.last_checkpoint, origin_url: None })
}

/// 처음 기억할 값. `origin`은 `none`·`url`·`failed`(읽지 못함). 모르는 것이 있으면 없다
#[napi]
pub fn git_decide_initial_memory(head: String, branch: Option<String>, origin: String, origin_url: Option<String>) -> Option<GitMemoryJs> {
    let url = origin_url.unwrap_or_default();
    let read = match origin.as_str() {
        "none" => git_realign::OriginRead::None,
        "url" => git_realign::OriginRead::Url(&url),
        _ => git_realign::OriginRead::Failed,
    };
    git_realign::decide_initial_memory(&head, branch.as_deref(), read).map(|(memory, origin_url)| GitMemoryJs { branch: memory.branch, last_checkpoint: memory.last_checkpoint, origin_url })
}

/// 되돌리기가 먼저 맞추기를 하는가
#[napi]
pub fn git_revert_needs_realign(untrusted_git: bool, has_memory: bool) -> bool {
    git_realign::revert_needs_realign(untrusted_git, has_memory)
}

#[napi(object)]
pub struct GitRevertPlanJs {
    /// `fail`·`already_restored`·`discard`
    pub kind: String,
    /// `discard`일 때: 버리기 앞에서 문서를 먼저 지키는가
    pub protect_docs: bool,
}

/// 되돌리기의 순서. `aligned`: `same`·`unwound`·`restored`·`unrestorable`(알아보지 못하면 `unrestorable`로 읽는다)
#[napi]
pub fn git_plan_revert(aligned: String, read_only: bool) -> GitRevertPlanJs {
    use git_realign::{Aligned, RevertPlan};
    let aligned = match aligned.as_str() {
        "same" => Aligned::Same,
        "unwound" => Aligned::Unwound,
        "restored" => Aligned::Restored,
        _ => Aligned::Unrestorable,
    };
    match git_realign::plan_revert(&git_realign::RevertFacts { aligned, read_only }) {
        RevertPlan::Fail => GitRevertPlanJs { kind: "fail".to_owned(), protect_docs: false },
        RevertPlan::AlreadyRestored => GitRevertPlanJs { kind: "already_restored".to_owned(), protect_docs: false },
        RevertPlan::Discard { protect_docs } => GitRevertPlanJs { kind: "discard".to_owned(), protect_docs },
    }
}

/// 되돌린 뒤 무엇을 기억하는가: `docs_checkpoint`·`reread`·`keep`
#[napi]
pub fn git_remember_after_revert(docs_checkpoint: bool, untrusted_git: bool) -> String {
    match git_realign::remember_after_revert(docs_checkpoint, untrusted_git) {
        git_realign::RememberAfter::DocsCheckpoint => "docs_checkpoint",
        git_realign::RememberAfter::Reread => "reread",
        git_realign::RememberAfter::Keep => "keep",
    }
    .to_owned()
}

/// DB 복원 기준점: 문서를 지키기 전의 체크포인트
#[napi]
pub fn git_db_restore_base(before_protect: String, after_protect: Option<String>) -> String {
    git_realign::db_restore_base(&before_protect, after_protect.as_deref()).to_owned()
}

/// 되돌린 뒤 남은 일: `nothing`·`host_only_report`·`restart_services`
#[napi]
pub fn git_revert_tail(files_empty: bool, database_touched: bool, also_restart_empty: bool, host_only: bool) -> String {
    match git_realign::revert_tail(files_empty, database_touched, also_restart_empty, host_only) {
        git_realign::RevertTail::Nothing => "nothing",
        git_realign::RevertTail::HostOnlyReport => "host_only_report",
        git_realign::RevertTail::RestartServices => "restart_services",
    }
    .to_owned()
}

#[napi(object)]
pub struct GitLocalEditsSplitJs {
    pub human: Vec<String>,
    pub agent: Vec<String>,
    pub kept: Vec<String>,
}

/// 바뀐 파일을 직접 수정으로 커밋할 것(`human`)과 변경으로 남길 것(`agent`)으로 가른다. `kept`는 지금도 바뀌어 있는 남긴 에이전트 변경 기억이다
#[napi]
pub fn git_split_local_edits(pending: Vec<String>, kept: Vec<String>) -> GitLocalEditsSplitJs {
    let split = git_realign::split_local_edits(&pending, &kept);
    GitLocalEditsSplitJs { human: split.human, agent: split.agent, kept: split.kept }
}

/// 남긴 에이전트 변경 기억에 파일을 더한다
#[napi]
pub fn git_merge_kept(existing: Vec<String>, added: Vec<String>) -> Vec<String> {
    git_realign::merge_kept(&existing, &added)
}

// ── 세션 터미널의 사용량 귀속·정체 판정(ADR-213, 4f B4d). 순수 판정이다: 기억·저장·알림은 TS가 한다 ──

/// 요청 하나를 처리하기 전의 사실
#[napi(object)]
pub struct TerminalUsageFactsJs {
    pub has_request_id: bool,
    pub counted: bool,
    pub attached: bool,
    pub open_run: bool,
    pub in_open_window: bool,
    pub in_early_slack: bool,
    pub opened_by_tool: bool,
    pub in_closed_run: bool,
    pub in_closed_late: bool,
}

#[napi(object)]
pub struct TerminalUsageStepJs {
    pub count: bool,
    /// `none`·`open`·`closed`
    pub target: String,
    pub count_turn: bool,
    pub check_limits: bool,
    /// 이 요청이 붙은 열린 실행에 사용량 소식이 왔다고 표시한다(ADR-216)
    pub mark_seen: bool,
}

/// 요청 하나를 어떻게 처리할지: 셀지, 붙일 실행, 턴을 셀지, 한도를 볼지
#[napi]
pub fn terminal_decide_usage(facts: TerminalUsageFactsJs) -> TerminalUsageStepJs {
    use session_terminal::usage::{decide_usage, UsageFacts};
    let step = decide_usage(&UsageFacts {
        has_request_id: facts.has_request_id,
        counted: facts.counted,
        attached: facts.attached,
        open_run: facts.open_run,
        in_open_window: facts.in_open_window,
        in_early_slack: facts.in_early_slack,
        opened_by_tool: facts.opened_by_tool,
        in_closed_run: facts.in_closed_run,
        in_closed_late: facts.in_closed_late,
    });
    TerminalUsageStepJs { count: step.count, target: step.target.as_str().to_owned(), count_turn: step.count_turn, check_limits: step.check_limits, mark_seen: step.marks_telemetry_seen() }
}

/// 도구 호출이 연 실행에 붙이는 열린 시각 앞의 시간(ms)
#[napi]
pub fn terminal_early_usage_ms() -> i64 {
    session_terminal::usage::EARLY_USAGE_MS
}

/// 닫힌 실행에 늦게 닿는 사용량을 그 실행의 몫으로 보는 시간(ms)
#[napi]
pub fn terminal_late_usage_ms() -> i64 {
    session_terminal::usage::LATE_USAGE_MS
}

#[napi(object)]
pub struct TerminalStallFactsJs {
    pub open_run: bool,
    pub notified: bool,
    pub idle_ms: i64,
    pub stall_ms: i64,
    /// 재촉 상한(없거나 0이면 꺼짐)
    pub nudge_max: Option<u32>,
    /// 이 실행에 이미 보낸 재촉 수(없으면 0)
    pub nudges_sent: Option<u32>,
    /// 사람 차례다(없으면 아니다)
    pub human_turn: Option<bool>,
    /// CLI가 입력창에 있다는 긍정 신호(없으면 거짓: 재촉하지 않는다)
    pub cli_at_input: Option<bool>,
}

/// 정체 감시 한 회차: `stop`·`nothing`·`notify`·`nudge`
#[napi]
pub fn terminal_decide_stall(facts: TerminalStallFactsJs) -> String {
    use session_terminal::usage::{decide_stall, StallFacts, StallStep};
    // 음수 정체 시간은 알아볼 수 없는 값이라 0으로 읽는다(알리기만 하는 판정)
    let step = decide_stall(&StallFacts { open_run: facts.open_run, notified: facts.notified, idle_ms: facts.idle_ms, stall_ms: facts.stall_ms.max(0) as u64, nudge_max: facts.nudge_max.unwrap_or(0), nudges_sent: facts.nudges_sent.unwrap_or(0), human_turn: facts.human_turn.unwrap_or(false), cli_at_input: facts.cli_at_input.unwrap_or(false) });
    match step {
        StallStep::Stop => "stop",
        StallStep::Nothing => "nothing",
        StallStep::Notify => "notify",
        StallStep::Nudge => "nudge",
    }
    .to_owned()
}

/// 정체 감시 주기(ms)
#[napi]
pub fn terminal_stall_interval_ms(stall_ms: i64) -> i64 {
    session_terminal::usage::stall_interval_ms(stall_ms.max(0) as u64) as i64
}

#[napi(object)]
pub struct TerminalSilenceFactsJs {
    pub cli_sends_usage: bool,
    pub telemetry_seen: bool,
    pub write_hooks: u32,
    pub elapsed_ms: i64,
    pub silent_before: bool,
}

/// 사용량 소식이 끊겼는가: `fine`·`silent`
#[napi]
pub fn terminal_decide_silence(facts: TerminalSilenceFactsJs) -> String {
    use session_terminal::usage::{decide_silence, Silence, SilenceFacts};
    match decide_silence(&SilenceFacts { cli_sends_usage: facts.cli_sends_usage, telemetry_seen: facts.telemetry_seen, write_hooks: facts.write_hooks, elapsed_ms: facts.elapsed_ms, silent_before: facts.silent_before }) {
        Silence::Fine => "fine",
        Silence::Silent => "silent",
    }
    .to_owned()
}

// ── 세션 터미널의 턴 상한 전이와 텔레메트리 본문 해석(ADR-216, 4f B5b). 순수 판정이다 ──

/// 모델 호출 하나(텔레메트리 본문에서 꺼낸 것). 시각은 받은 시각을 기준으로 믿을 수 있는 값이다
#[napi(object)]
pub struct TerminalModelCallJs {
    pub at: i64,
    /// `cli`·`observed`·`received`·`received_off_clock`
    pub time_source: String,
    pub model: String,
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_read_tokens: f64,
    pub cache_write_tokens: f64,
    /// 네 토큰 수를 모두 읽었다. 아니면 읽은 것만 더해졌고 나머지는 0이다
    pub tokens_complete: bool,
    pub request_id: Option<String>,
    pub prompt_id: Option<String>,
    pub session_id: Option<String>,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<f64>,
    pub agent: Option<String>,
    pub conversation_id: Option<String>,
}

#[napi(object)]
pub struct TerminalTelemetryJs {
    pub calls: Vec<TerminalModelCallJs>,
    /// 읽지 못하고 건너뛴 자리의 수(그 안의 모델 호출은 알 수 없다)
    pub defects: u32,
}

/// 텔레메트리 본문(JSON 글)에서 모델 호출을 꺼낸다(순수 함수). `now`는 받은 시각(ms)이다
#[napi]
pub fn terminal_parse_telemetry(body: String, now: i64) -> TerminalTelemetryJs {
    let parsed = session_terminal::telemetry::parse_model_calls(&body, now);
    TerminalTelemetryJs {
        calls: parsed
            .calls
            .into_iter()
            .map(|call| TerminalModelCallJs {
                at: call.at_ms,
                time_source: call.time_source.as_str().to_owned(),
                model: call.model,
                input_tokens: call.input_tokens,
                output_tokens: call.output_tokens,
                cache_read_tokens: call.cache_read_tokens,
                cache_write_tokens: call.cache_write_tokens,
                tokens_complete: call.tokens_complete,
                request_id: call.request_id,
                prompt_id: call.prompt_id,
                session_id: call.session_id,
                cost_usd: call.cost_usd,
                duration_ms: call.duration_ms,
                agent: call.agent,
                conversation_id: call.conversation_id,
            })
            .collect(),
        defects: parsed.defects,
    }
}

#[napi(object)]
pub struct TerminalLimitFactsJs {
    /// `none`·`max_turns`·`budget`(그 밖은 `max_turns`로 읽는다)
    pub reason: String,
    /// 턴 상한. 없으면 턴을 보지 않는다
    pub max_turns: Option<f64>,
    pub model_calls: u32,
    pub aborted: bool,
}

#[napi(object)]
pub struct TerminalLimitStepJs {
    pub reason: String,
    pub check_budget: bool,
}

/// 사용량이 더해진 뒤 한도를 볼 때의 전이: 턴 상한을 본 사유와 토큰 한도를 이어서 볼지
#[napi]
pub fn terminal_decide_limit(facts: TerminalLimitFactsJs) -> TerminalLimitStepJs {
    use session_terminal::limit::{decide_limit, LimitFacts, LimitReason};
    let step = decide_limit(&LimitFacts { reason: LimitReason::parse(&facts.reason), max_turns: facts.max_turns, model_calls: facts.model_calls, aborted: facts.aborted });
    TerminalLimitStepJs { reason: step.reason.as_str().to_owned(), check_budget: step.check_budget }
}

/// 쓰기 직전 훅이 이 실행의 사용량을 확인할 수 없는가
#[napi]
pub fn terminal_usage_unverifiable(silent: bool, incomplete: bool, token_limited: bool) -> bool {
    session_terminal::limit::usage_unverifiable(silent, incomplete, token_limited)
}

// ── 세션 터미널의 감시 판정과 훅 본문 읽기(ADR-219, 4f B5e). 순수 판정이다: ps·파일 읽기·타이머는 TS가 한다 ──

/// 감시 상태. TS는 값을 그대로 들고 다니며 `terminalWatchRound`에 되돌려 준다
#[napi(object)]
pub struct TerminalWatchStateJs {
    /// `claude`·`codex`
    pub kind: String,
    pub warned: Vec<i64>,
    pub live: Vec<i64>,
    /// `unknown`·`ok`·`failed`·`unrestored`(그 밖은 `failed`로 읽는다)
    pub file: String,
    pub file_failures: u32,
    pub file_reported: bool,
    pub file_detail: String,
    /// `unknown`·`ok`·`failed`·`unavailable`(그 밖은 `failed`로 읽는다)
    pub ps: String,
    pub ps_failures: u32,
    pub ps_reported: bool,
}

fn watch_state_from_js(state: &TerminalWatchStateJs) -> session_terminal::watch::WatchState {
    use session_terminal::watch::{CliKind, FileState, PsState, WatchState};
    WatchState {
        // 알아보지 못한 종류는 claude(옛 기본값)로 읽는다
        kind: CliKind::parse(&state.kind).unwrap_or(CliKind::Claude),
        warned: state.warned.clone(),
        live: state.live.clone(),
        file: FileState::parse(&state.file),
        file_failures: state.file_failures,
        file_reported: state.file_reported,
        file_detail: state.file_detail.clone(),
        ps: PsState::parse(&state.ps),
        ps_failures: state.ps_failures,
        ps_reported: state.ps_reported,
    }
}

fn watch_state_to_js(state: session_terminal::watch::WatchState) -> TerminalWatchStateJs {
    TerminalWatchStateJs {
        kind: state.kind.as_str().to_owned(),
        warned: state.warned,
        live: state.live,
        file: state.file.as_str().to_owned(),
        file_failures: state.file_failures,
        file_reported: state.file_reported,
        file_detail: state.file_detail,
        ps: state.ps.as_str().to_owned(),
        ps_failures: state.ps_failures,
        ps_reported: state.ps_reported,
    }
}

/// 처음 상태(검사를 한 번도 하지 않았다)
#[napi]
pub fn terminal_watch_new(kind: String) -> TerminalWatchStateJs {
    use session_terminal::watch::{CliKind, WatchState};
    watch_state_to_js(WatchState::new(CliKind::parse(&kind).unwrap_or(CliKind::Claude)))
}

/// 한 번의 검사 결과
#[napi(object)]
pub struct TerminalWatchInputJs {
    /// 관문 파일 검사: `failed`·`clean`·`changed`
    pub file: String,
    /// `changed`일 때 바뀐 파일 이름
    pub changed: Vec<String>,
    /// `changed`일 때 되돌리지 못한 사유(되돌렸으면 없다)
    pub restore_error: Option<String>,
    /// 프로세스 검사: `unavailable`·`failed`·`listed`(알아보지 못한 글은 `failed`)
    pub ps: String,
    /// `listed`일 때 훅 없는 CLI의 pid
    pub unhooked: Vec<i64>,
}

#[napi(object)]
pub struct TerminalWatchRoundJs {
    pub state: TerminalWatchStateJs,
    /// 알릴 글(순서대로)
    pub reports: Vec<String>,
}

#[napi]
pub fn terminal_watch_round(state: TerminalWatchStateJs, input: TerminalWatchInputJs) -> TerminalWatchRoundJs {
    use session_terminal::watch::{watch_round, FileCheck, PsCheck};
    let file = match input.file.as_str() {
        "clean" => FileCheck::Clean,
        "changed" => FileCheck::Changed { names: input.changed, restore_error: input.restore_error },
        _ => FileCheck::Failed,
    };
    let ps = match input.ps.as_str() {
        "unavailable" => PsCheck::Unavailable,
        "listed" => PsCheck::Listed(input.unhooked),
        _ => PsCheck::Failed,
    };
    let (next, reports) = watch_round(&watch_state_from_js(&state), &file, &ps);
    TerminalWatchRoundJs { state: watch_state_to_js(next), reports }
}

#[napi(object)]
pub struct TerminalWatchViewJs {
    /// 지금 살아 있는 위반(새 실행에 다시 적는다)
    pub live: Vec<String>,
    /// 감시를 믿을 수 없는 사유(비어 있으면 믿을 수 있다)
    pub problems: Vec<String>,
}

#[napi]
pub fn terminal_watch_view(state: TerminalWatchStateJs) -> TerminalWatchViewJs {
    use session_terminal::watch::{health_problems, live_violations};
    let state = watch_state_from_js(&state);
    TerminalWatchViewJs { live: live_violations(&state), problems: health_problems(&state) }
}

#[napi(object)]
pub struct TerminalProcessJs {
    pub pid: i64,
    pub ppid: i64,
    pub args: String,
}

/// 루트 아래에서 도는 훅 없는 CLI의 pid. 루트를 모르면(2보다 작다) 없음(null)이다 — 찾을 수 없다는 뜻이다
#[napi]
pub fn terminal_find_unhooked_cli(root: i64, processes: Vec<TerminalProcessJs>, kind: String, cli_path: String, marker: String) -> Option<Vec<i64>> {
    use session_terminal::watch::{find_unhooked_cli, CliKind, Process};
    let processes: Vec<Process> = processes.into_iter().map(|p| Process { pid: p.pid, ppid: p.ppid, args: p.args }).collect();
    // 알아보지 못한 종류는 claude(좁게 맞추는 쪽)로 읽는다
    find_unhooked_cli(root, &processes, CliKind::parse(&kind).unwrap_or(CliKind::Claude), &cli_path, &marker)
}

/// 루트 아래의 에이전트 CLI로 보이는 프로세스의 pid(ps 한 줄로, 넓게). 루트를 모르면(2보다 작다) 없음(null)이다
#[napi]
pub fn terminal_cli_candidates(root: i64, processes: Vec<TerminalProcessJs>, kind: String, cli_path: String) -> Option<Vec<i64>> {
    use session_terminal::watch::{cli_candidates, CliKind, Process};
    let processes: Vec<Process> = processes.into_iter().map(|p| Process { pid: p.pid, ppid: p.ppid, args: p.args }).collect();
    cli_candidates(root, &processes, CliKind::parse(&kind).unwrap_or(CliKind::Claude), &cli_path)
}

/// 진짜 argv로 본 "우리 설정이 붙었는가"(여는 쪽이라 좁게): 감싸개가 부르는 정확한 자리(`--mcp-config M --settings S`)만 인정한다
#[napi]
pub fn terminal_hooked_argv(argv: Vec<String>, settings_path: String, mcp_path: String, self_agent_loader: Option<String>, self_agent_entry: Option<String>) -> bool {
    // 둘 중 하나만 오면 자체 CLI 자리를 열지 않는다(여는 쪽이라 좁게)
    let self_agent = match (&self_agent_loader, &self_agent_entry) {
        (Some(loader), Some(entry)) => Some((loader.as_str(), entry.as_str())),
        _ => None,
    };
    session_terminal::watch::hooked_argv(&argv, &settings_path, &mcp_path, self_agent)
}

/// 프로세스의 진짜 argv. 이미 끝났으면 null, 읽지 못하면(권한·지원하지 않는 OS·모양이 틀림) 던진다 — 부른 쪽은 통과로 읽지 않는다
#[napi]
pub fn terminal_process_argv(pid: i64) -> Result<Option<Vec<String>>> {
    jangseung_io::process_argv::process_argv(pid).map_err(|error| Error::from_reason(format!("프로세스 {pid}의 argv를 읽지 못했습니다: {error}")))
}

#[napi(object)]
pub struct TerminalEnvEntryJs {
    pub name: String,
    pub value: String,
}

/// 프로세스의 환경(뜰 때의 `NAME=값`). **같은 계정의 프로세스만** 읽는다. 이미 끝났으면 null, 읽지 못하면(권한·root·지원하지 않는 OS·모양이 틀림·가려져 비어 보임) 던진다 —
/// 부른 쪽은 빈 환경이 아니라 "모른다"로 읽는다(붙지 않은 것으로 다룬다)
#[napi]
pub fn terminal_process_env(pid: i64) -> Result<Option<Vec<TerminalEnvEntryJs>>> {
    jangseung_io::process_argv::process_env(pid)
        .map(|env| env.map(|pairs| pairs.into_iter().map(|(name, value)| TerminalEnvEntryJs { name, value }).collect()))
        .map_err(|error| Error::from_reason(format!("프로세스 {pid}의 환경을 읽지 못했습니다: {error}")))
}

/// 새 갈래(commandcode·opencode·gemini)가 우리 설정으로 떴는가(여는 쪽이라 좁게). `env`가 null이면(읽지 못함) 환경이 필요한 갈래는 붙지 않은 것이다.
/// 모르는 갈래 이름·claude·codex는 거짓이다
#[napi]
pub fn terminal_hooked_launch(kind: String, argv: Vec<String>, env: Option<Vec<TerminalEnvEntryJs>>, expected: String) -> bool {
    use session_terminal::watch::{hooked_launch, CliKind};
    let Some(kind) = CliKind::parse(&kind) else { return false };
    let env: Option<Vec<(String, String)>> = env.map(|entries| entries.into_iter().map(|entry| (entry.name, entry.value)).collect());
    hooked_launch(kind, &argv, env.as_deref(), &expected)
}

/// 훅 요청 본문 종류: `empty`·`object`·`not_object`·`invalid`
#[napi]
pub fn terminal_hook_body_kind(body: Buffer) -> String {
    session_terminal::watch::hook_body_kind(&body).as_str().to_owned()
}

/// 닫기의 단계 이름(순서대로)
#[napi]
pub fn terminal_close_steps() -> Vec<String> {
    session_terminal::CLOSE_STEPS.iter().map(|name| (*name).to_owned()).collect()
}

/// 기록의 history로 세션 파일 한 번 쓰기(줄·예약 없이). `full_history`가 거짓이면 저장용 history(`trimHistory`), 참이면 기록 전체다.
/// 바이트는 이 호출 안에서 만들고(같은 순간의 기록) 파일 쓰기는 JS 스레드 밖에서 한다. `head`·`tail`이 객체 글자가 아니면 던진다
#[napi]
pub fn write_session_record(env: Env, record: &SessionRecord, file: String, head: String, tail: String, full_history: bool) -> Result<AsyncBlock<()>> {
    let bytes = jangseung_session::store::build_session_bytes(&record.guard(), &head, &tail, !full_history).map_err(Error::from_reason)?;
    write_bytes_atomic(env, file, bytes, None)
}

/// `write_session_record`의 동기 판: 종료 신호 처리처럼 기다릴 수 없는 곳에서 이 스레드에서 쓴다. 임시 파일 이름은 `<file>.<pid>.exit.tmp`다. 던질 수 있다
#[napi]
pub fn write_session_record_sync(record: &SessionRecord, file: String, head: String, tail: String, full_history: bool) -> Result<()> {
    let bytes = jangseung_session::store::build_session_bytes(&record.guard(), &head, &tail, !full_history).map_err(Error::from_reason)?;
    jangseung_session::store::write_file_atomic(Path::new(&file), &bytes, None, jangseung_session::store::TempName::Exit).map_err(Error::from_reason)
}

/// 사이드카 파일(`test-results.json`·`requirements-draft.json`)을 원자적으로 쓴다: 폴더 만들기 → 호출마다 다른 임시 파일 → rename. `mode`는 새 파일의 권한(예: 0o600)
#[napi]
pub fn write_file_atomic(env: Env, file: String, text: String, mode: Option<u32>) -> Result<AsyncBlock<()>> {
    write_bytes_atomic(env, file, text.into_bytes(), mode)
}

fn write_bytes_atomic(env: Env, file: String, bytes: Vec<u8>, mode: Option<u32>) -> Result<AsyncBlock<()>> {
    AsyncBlockBuilder::new(async move {
        tokio::task::spawn_blocking(move || jangseung_session::store::write_file_atomic(Path::new(&file), &bytes, mode, jangseung_session::store::TempName::Random))
            .await
            .map_err(|error| Error::from_reason(format!("파일 쓰기가 중단됐습니다: {error}")))?
            .map_err(Error::from_reason)
    })
    .build(&env)
}

// ── 토큰 한도 판정과 사람별 사용량 파일(ADR-209, 4f B3c). 판정은 jangseung-session의 `limits`, 파일은 `usage`가 한다 ──

/// 토큰 한도 판정(요청 시작·대화 실행 중·터미널 실행 중이 모두 이 함수 하나를 부른다). `"ok"`·`"session"`·`"user"`를 돌려준다.
/// 사람 한도(`userLimit`)가 없으면 사람 몫은 보지 않는다. 수가 아니거나 음수·무한인 입력은 한도에 닿은 것으로 판정한다(막는 검사라 모르는 입력은 넘은 것으로 본다)
#[napi]
pub fn judge_token_limit(session_total: f64, session_limit: Option<f64>, user_limit: Option<f64>, file_total: f64, saved: f64, accum: f64) -> String {
    let user = user_limit.map(|limit| jangseung_session::limits::UserShare { limit, file_total, saved, accum });
    jangseung_session::limits::judge(&jangseung_session::limits::Input { session_total, session_limit, user }).as_str().to_owned()
}

#[napi(object)]
pub struct UsageJs {
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_read_tokens: f64,
    pub cache_write_tokens: f64,
}

impl From<jangseung_session::usage::Usage> for UsageJs {
    fn from(usage: jangseung_session::usage::Usage) -> Self {
        Self { input_tokens: usage.input, output_tokens: usage.output, cache_read_tokens: usage.cache_read, cache_write_tokens: usage.cache_write }
    }
}

/// 사람별 사용량 파일에서 그 기간·사람의 합계. 쓴 사람이 없으면 null, 파일을 읽을 수 없으면 던진다(한도가 조용히 사라지지 않게)
#[napi]
pub fn usage_user_usage(dir: String, period: String, user: String) -> Result<Option<UsageJs>> {
    jangseung_session::usage::user_usage(Path::new(&dir), &period, &user).map(|usage| usage.map(UsageJs::from)).map_err(Error::from_reason)
}

/// 사람별 사용량 파일 전체를 `{"version":1,"periods":{...}}` 글자로. 파일이 없으면 빈 기록, 읽을 수 없으면 던진다
#[napi]
pub fn usage_read_json(dir: String) -> Result<String> {
    jangseung_session::usage::read_json(Path::new(&dir)).map_err(Error::from_reason)
}

/// 사람별 사용량 파일에 더하고 더한 뒤의 그 사람 합계를 돌려준다. 이 스레드에서 끝난다(프로세스 사이 잠금을 얻을 때까지 `lockWaitMs`(기본 3000)까지 기다린다).
/// 잠금을 얻지 못했거나 파일을 읽을 수 없거나 쓰지 못하면 쓰지 않고 던진다. 돌아왔다는 것은 파일에 쓰였다는 뜻이다
#[napi]
pub fn usage_add(dir: String, period: String, user: String, input_tokens: f64, output_tokens: f64, cache_read_tokens: f64, cache_write_tokens: f64, lock_wait_ms: Option<u32>) -> Result<UsageJs> {
    let usage = jangseung_session::usage::Usage::checked(input_tokens, output_tokens, cache_read_tokens, cache_write_tokens).map_err(Error::from_reason)?;
    let wait = lock_wait_ms.map_or(jangseung_session::usage::DEFAULT_LOCK_WAIT, |ms| std::time::Duration::from_millis(u64::from(ms)));
    jangseung_session::usage::add(Path::new(&dir), &period, &user, &usage, wait).map(UsageJs::from).map_err(Error::from_reason)
}

// ── compose-provider의 인자 조립과 오류 글(ADR-195 4f A4c-4). 실행 순서·클래스 상태는 TS에 남는다.
// `tail`·`edgePort`처럼 옛 TS가 `String(...)`으로 만든 값은 TS가 만든 글자를 그대로 받는다(JS 수 표기를 Rust가 다시 만들지 않는다).
// TS 껍데기: packages/sandbox/src/docker/compose-provider.ts
use jangseung_guard::compose_args;

#[napi]
pub fn compose_command_args(project_name: String, project_root: String, compose_path: String, override_path: String, args: Vec<String>) -> Vec<String> {
    compose_args::compose_command_args(&project_name, &project_root, &compose_path, &override_path, &args)
}

#[napi]
pub fn sandbox_cleanup_args(project_name: String) -> Vec<String> {
    compose_args::sandbox_cleanup_args(&project_name)
}

#[napi]
pub fn service_running_args(name: String, running: bool) -> Vec<String> {
    compose_args::service_running_args(&name, running)
}

#[napi]
pub fn service_recreate_args(name: String) -> Vec<String> {
    compose_args::service_recreate_args(&name)
}

#[napi]
pub fn edge_port_args(edge_service: String, edge_port: String) -> Vec<String> {
    compose_args::edge_port_args(&edge_service, &edge_port)
}

#[napi]
pub fn compose_ps_args(name: String) -> Vec<String> {
    compose_args::compose_ps_args(&name)
}

#[napi]
pub fn compose_logs_args(services: Vec<String>, follow: bool, tail: String) -> Vec<String> {
    compose_args::compose_logs_args(&services, follow, &tail)
}

#[napi]
pub fn compose_exec_args(name: String, command: Vec<String>) -> Vec<String> {
    compose_args::compose_exec_args(&name, &command)
}

/// `selected`가 없으면 전체 빌드, 빈 목록이면 null(부르지 않는다)
#[napi]
pub fn sandbox_build_args(no_cache: bool, selected: Option<Vec<String>>) -> Option<Vec<String>> {
    compose_args::sandbox_build_args(no_cache, selected)
}

#[napi]
pub fn compose_up_remove_orphans_args(up_args: Vec<String>) -> Vec<String> {
    compose_args::compose_up_remove_orphans_args(&up_args)
}

#[napi]
pub fn compose_failure_message(command: String, sandbox_id: String) -> String {
    compose_args::compose_failure_message(&command, &sandbox_id)
}

#[napi]
pub fn compose_service_required_message(name: String, sandbox_id: String) -> String {
    compose_args::compose_service_required_message(&name, &sandbox_id)
}

#[napi]
pub fn managed_service_required_message(name: String) -> String {
    compose_args::managed_service_required_message(&name)
}

#[napi]
pub fn compose_config_unreadable_message(sandbox_id: String) -> String {
    compose_args::compose_config_unreadable_message(&sandbox_id)
}

#[napi]
pub fn readiness_stopped_message(failed_first: String) -> String {
    compose_args::readiness_stopped_message(&failed_first)
}

/// 이벤트 글자(각각 JSON 값 하나)를 이어 JSON 배열 글자로 만든다
fn json_array(events: &[&str]) -> String {
    let mut out = String::with_capacity(events.iter().map(|event| event.len() + 1).sum::<usize>() + 2);
    out.push('[');
    for (at, event) in events.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        out.push_str(event);
    }
    out.push(']');
    out
}

// ── spec의 순수 계산(ADR-195 4e 뒤, 3단계 (a)). `@jangseung/spec`의 `service-selection`·`public-url.findPublicUrlRefs`·
// `system-packages`·`compose-import`를 옮긴 것. 객체는 JSON 문자열(encodeNative·decodeNative)로 주고받고,
// YAML 글자를 받는 함수는 Rust가 직접 읽는다. TS 껍데기: packages/spec/src/{service-selection,public-url,system-packages,compose-import}.ts
use jangseung_guard::js_json::JsObject;
use jangseung_guard::{compose_import, service_selection, system_packages};

fn object_input(json: &str, what: &str) -> Result<JsObject> {
    match input(json, what)? {
        JsValue::Obj(o) => Ok(o),
        _ => Err(Error::from_reason(format!("{what}가 객체가 아닙니다"))),
    }
}

#[napi]
pub fn service_dependency_closure(roots: Vec<String>, graph_json: String) -> Result<Vec<String>> {
    let graph = object_input(&graph_json, "서비스 의존 그래프")?;
    fail(service_selection::dependency_closure(&roots, &graph))
}

#[napi]
pub fn service_default_selection(roots: Vec<String>, graph_json: String) -> Result<Vec<String>> {
    let graph = object_input(&graph_json, "서비스 의존 그래프")?;
    fail(service_selection::default_selection(&roots, &graph))
}

#[napi]
pub fn service_dependents_of(name: String, selected: Vec<String>, graph_json: String) -> Result<Vec<String>> {
    let graph = object_input(&graph_json, "서비스 의존 그래프")?;
    fail(service_selection::dependents_of(&name, &selected, &graph))
}

#[napi]
pub fn service_newly_added(known: Vec<String>, compose_services: Vec<String>) -> Vec<String> {
    service_selection::newly_added(&known, &compose_services)
}

#[napi]
pub fn public_url_find_refs(services_json: String) -> Result<String> {
    let services = input(&services_json, "compose services")?;
    let refs = fail(public_url::find_refs(&services))?;
    let rows: Vec<JsValue> = refs
        .iter()
        .map(|reference| {
            let mut o = JsObject::new();
            o.set("service", JsValue::Str(reference.service.clone()));
            o.set("envKey", JsValue::Str(reference.env_key.clone()));
            o.set("template", JsValue::Str(reference.template.clone()));
            o.set("targetService", JsValue::Str(reference.target_service.clone()));
            JsValue::Obj(o)
        })
        .collect();
    Ok(out(&JsValue::Arr(rows)))
}

#[napi]
pub fn system_package_detect_family(image: String) -> Option<String> {
    system_packages::detect_package_family(&image).map(|family| family.as_str().to_owned())
}

#[napi]
pub fn system_package_apply(dockerfile: String, packages: Vec<String>) -> Result<String> {
    fail(system_packages::apply_system_packages(&dockerfile, &packages))
}

#[napi]
pub fn compose_engine_of_image(image: String) -> Option<String> {
    compose_import::engine_of_image(&image).map(str::to_owned)
}

#[napi]
pub fn compose_is_prod_compose_file(file_name: String) -> bool {
    compose_import::is_prod_compose_file(&file_name)
}

#[napi]
pub fn compose_import_supporting_services(compose_text: String, source_file: String) -> String {
    out(&compose_import::import_supporting_services(&compose_text, &source_file))
}

#[napi]
pub fn compose_propose_postgres_service(database: String, reason: String, service_name: String) -> String {
    out(&compose_import::propose_postgres_service(&database, &reason, &service_name))
}

#[napi]
pub fn compose_suggests_postgres_need(template: String, dependency_text: String) -> bool {
    compose_import::suggests_postgres_need(&template, &dependency_text)
}

#[napi]
pub fn compose_detect_env_references(config_text: String) -> String {
    out(&compose_import::detect_env_references(&config_text))
}

#[napi]
pub fn compose_database_credentials_for(engine: String, environment_json: String) -> Result<Option<String>> {
    let environment = object_input(&environment_json, "환경 변수")?;
    Ok(compose_import::database_credentials_for(&engine, &environment).map(|credentials| out(&compose_import::credentials_value(&credentials))))
}

#[napi]
pub fn compose_needs_dev_default_credentials(engine: String, environment_json: String) -> Result<bool> {
    let environment = object_input(&environment_json, "환경 변수")?;
    Ok(compose_import::needs_dev_default_credentials(&engine, &environment))
}

#[napi]
pub fn compose_with_dev_default_credentials(service_json: String, note: String) -> Result<String> {
    let service = input(&service_json, "부가 서비스")?;
    Ok(out(&fail(compose_import::with_dev_default_credentials(&service, &note))?))
}

#[napi]
pub fn compose_with_default_healthcheck(service_json: String) -> Result<String> {
    let service = input(&service_json, "부가 서비스")?;
    Ok(out(&fail(compose_import::with_default_healthcheck(&service))?))
}

#[napi]
pub fn compose_wire_app_environment(template: String, refs_json: String, infra_json: String) -> Result<String> {
    let refs = input(&refs_json, "환경 참조")?;
    let infra = input(&infra_json, "인프라 목록")?;
    Ok(out(&fail(compose_import::wire_app_environment(&template, &refs, &infra))?))
}

#[napi]
pub fn compose_database_spec_for(engine: String, environment_json: String) -> Result<Option<String>> {
    let environment = object_input(&environment_json, "환경 변수")?;
    Ok(compose_import::database_spec_for(&engine, &environment).map(|spec| out(&spec)))
}

#[napi]
pub fn compose_suffix_from_url_value(value: String) -> String {
    compose_import::suffix_from_url_value(&value)
}

#[napi]
pub fn compose_detect_backend_url_env_from_environment(environment_json: String) -> Result<Option<String>> {
    let environment = object_input(&environment_json, "환경 변수")?;
    Ok(fail(compose_import::detect_backend_url_env_from_environment(&environment))?.map(|found| out(&found)))
}

#[napi]
pub fn compose_detect_backend_url_env_from_code(source_text: String) -> Option<String> {
    compose_import::detect_backend_url_env_from_code(&source_text).map(|found| out(&found))
}

#[napi]
pub fn compose_detect_server_backend_url_env_from_code(source_text: String) -> Option<String> {
    compose_import::detect_server_backend_url_env_from_code(&source_text).map(|found| out(&found))
}

#[napi]
pub fn compose_detect_backend_url_env_from_assignments(source_text: String) -> Option<String> {
    compose_import::detect_backend_url_env_from_assignments(&source_text).map(|found| out(&found))
}

#[napi]
pub fn compose_environment_from_compose_text(compose_text: String, service_name: String) -> Option<String> {
    compose_import::environment_from_compose_text(&compose_text, &service_name).map(|environment| out(&environment))
}

#[napi]
pub fn compose_original_compose_service_for(compose_text: String, service_path: String, service_name: String) -> Option<String> {
    compose_import::original_compose_service_for(&compose_text, &service_path, &service_name).map(|service| out(&service))
}

#[napi]
pub fn compose_cors_environment_from(environment_json: String) -> Result<String> {
    let environment = object_input(&environment_json, "환경 변수")?;
    Ok(out(&compose_import::cors_environment_from(&environment)))
}

// ── 이 컴퓨터 방식 터미널의 관문 글과 폴더(4f C1 5단계). 글은 `jangseung-session::terminal::gateway`, 파일 syscall은 `jangseung-io::host_gateway` ──

/// 검증 함수가 돌려주는 꼴. 실패는 `SandboxError`의 제목·상세 두 글자다(옛 TS가 그 두 글자로 다시 만든다)
fn gateway_ok<T: serde::Serialize>(value: T) -> String {
    serde_json::json!({ "ok": true, "value": value }).to_string()
}

fn gateway_err(error: jangseung_session::terminal::gateway::GatewayError) -> String {
    serde_json::json!({ "ok": false, "title": error.title, "detail": error.detail }).to_string()
}

/// 셸 명령에 넣을 글을 작은따옴표로 감싼다(셸 주입 방지)
#[napi]
pub fn terminal_shell_quote(text: String) -> String {
    session_terminal::gateway::shell_quote(&text)
}

/// CLI 실행 인자로 넘길 첫 요청 글. `{"ok":true,"value"}` 또는 `{"ok":false,"title","detail"}`(JSON)
#[napi]
pub fn terminal_first_prompt_arg(text: String) -> String {
    match session_terminal::gateway::first_prompt_arg(&text) {
        Ok(value) => gateway_ok(value),
        Err(error) => gateway_err(error),
    }
}

/// 이어 붙일 수 있는 꼴의 대화 id인가
#[napi]
pub fn terminal_is_resumable_conversation(id: String) -> bool {
    session_terminal::gateway::is_resumable_conversation(&id)
}

/// CLI 실행 인자로 넘길 대화 id. `{"ok":true,"value"}` 또는 `{"ok":false,"title","detail"}`(JSON)
#[napi]
pub fn terminal_resume_conversation_arg(id: String) -> String {
    match session_terminal::gateway::resume_conversation_arg(&id) {
        Ok(value) => gateway_ok(value),
        Err(error) => gateway_err(error),
    }
}

/// CLI 실행 인자로 넘길 모델 id. `{"ok":true,"value"}` 또는 `{"ok":false,"title","detail"}`(JSON)
#[napi]
pub fn terminal_cli_model_arg(model: String) -> String {
    match session_terminal::gateway::cli_model_arg(&model) {
        Ok(value) => gateway_ok(value),
        Err(error) => gateway_err(error),
    }
}

/// 터미널에 넘길 환경(허용한 이름만). `env`는 `[[이름, 값], …]`의 나온 순서. 결과도 같은 꼴의 JSON 봉투다
#[napi]
pub fn terminal_host_terminal_env(gateway_dir: Option<String>, env: Vec<Vec<String>>) -> String {
    let pairs: Vec<(String, String)> = env
        .into_iter()
        .filter_map(|pair| {
            let mut items = pair.into_iter();
            Some((items.next()?, items.next()?))
        })
        .collect();
    match session_terminal::gateway::host_terminal_env(gateway_dir.as_deref(), &pairs) {
        Ok(value) => gateway_ok(value.into_iter().map(|(key, value)| vec![key, value]).collect::<Vec<_>>()),
        Err(error) => gateway_err(error),
    }
}

/// 이 컴퓨터용 CLI 설정 JSON(`JSON.stringify(settings, null, 2)`와 같은 글자, 끝의 줄바꿈 없음)
#[napi]
pub fn terminal_host_gateway_settings_json(dir: String, node_path: String, hook_url: String, telemetry_token: String) -> String {
    session_terminal::gateway::host_gateway_settings_json(&dir, &node_path, &hook_url, &telemetry_token)
}

/// claude 감싸개 글. 감시가 보는 `<cli> --mcp-config M --settings S` 순서를 지킨다(ADR-219)
#[napi]
pub fn terminal_host_cli_wrapper(dir: String, claude_path: String, config_dir: Option<String>) -> String {
    session_terminal::gateway::host_cli_wrapper(&dir, &claude_path, config_dir.as_deref())
}

#[napi(object)]
pub struct GatewayContentJs {
    pub name: String,
    pub content: String,
}

/// zsh의 관문 폴더에 둘 네 파일(이름, 내용)을 나온 순서대로
#[napi]
pub fn terminal_host_zsh_files(dir: String, kind: String) -> Vec<GatewayContentJs> {
    let kind = session_terminal::gateway::CliKind::parse(&kind).unwrap_or(session_terminal::gateway::CliKind::Claude);
    session_terminal::gateway::host_zsh_files(&dir, kind).into_iter().map(|(name, content)| GatewayContentJs { name, content }).collect()
}

/// bash의 관문 폴더에 둘 시작 파일
#[napi]
pub fn terminal_host_bash_rc(dir: String, kind: String) -> String {
    let kind = session_terminal::gateway::CliKind::parse(&kind).unwrap_or(session_terminal::gateway::CliKind::Claude);
    session_terminal::gateway::host_bash_rc(&dir, kind)
}

/// 터미널을 열면 도는 명령(관문이 없을 때)
#[napi]
pub fn terminal_host_terminal_command(kind: String) -> String {
    let kind = session_terminal::gateway::CliKind::parse(&kind).unwrap_or(session_terminal::gateway::CliKind::Claude);
    session_terminal::gateway::host_terminal_command(kind)
}

/// 셸 함수를 정의할 자리가 없는 셸(fish 등)의 대체 명령
#[napi]
pub fn terminal_host_fallback_command(dir: String, kind: String) -> String {
    let kind = session_terminal::gateway::CliKind::parse(&kind).unwrap_or(session_terminal::gateway::CliKind::Claude);
    session_terminal::gateway::host_fallback_command(&dir, kind)
}

/// 관문의 훅 답 꼴(JSON 글자). `kind`: `none`·`message`·`block`·`session_start`·`prompt_note`·`pre_tool_deny`
#[napi]
pub fn terminal_hook_response(kind: String, text: Option<String>) -> String {
    session_terminal::gateway::hook_response(&kind, text.as_deref())
}

/// 훅 입력(JSON 글)이 이 서버의 로컬 토큰 파일을 가리키면 막는 글, 아니면 없음(#1850). Rust 관문과 같은 판정(`local_token_guard`)이다.
/// `home`·`configured`는 Node가 토큰 자리를 정할 때 쓰는 값(`env.HOME ?? homedir()`, `JANGSEUNG_LOCAL_TOKEN_FILE`)이다. 입력을 읽지 못하면 막는다(모르면 걸린 것)
#[napi]
pub fn terminal_local_token_deny(hook_input_json: String, home: Option<String>, configured: Option<String>, gateway_root: Option<String>) -> Option<String> {
    // 관문 폴더(#1887)도 막는다: 두 기본 뿌리와 `gateway_root`(Node가 `JANGSEUNG_AGENT_GATEWAY_DIR`을 `path.resolve`한 값)
    let targets = jangseung_guard::local_token_guard::local_token_targets(home.as_deref(), configured.as_deref()).with_gateway_dirs(gateway_root.as_deref());
    match jangseung_guard::js_json::parse(&hook_input_json) {
        Ok(input) => jangseung_guard::local_token_guard::local_token_deny(&input, &targets).map(str::to_owned),
        Err(_) => Some(jangseung_guard::local_token_guard::LOCAL_TOKEN_DENY.to_owned()),
    }
}

#[napi(object)]
pub struct GatewayFileJs {
    pub name: String,
    pub content: String,
    pub mode: u32,
}

impl From<GatewayFileJs> for jangseung_io::host_gateway::GatewayFile {
    fn from(file: GatewayFileJs) -> Self {
        Self { name: file.name, content: file.content, mode: file.mode }
    }
}

/// 관문 폴더 자리를 준비하고 링크를 푼 진짜 경로를 돌려준다
#[napi]
pub fn terminal_prepare_host_gateway(env: Env, root: String, sandbox_id: String) -> Result<AsyncBlock<String>> {
    AsyncBlockBuilder::new(async move {
        let dir = tokio::task::spawn_blocking(move || jangseung_io::host_gateway::prepare_gateway_dir(Path::new(&root), &sandbox_id))
            .await
            .map_err(|error| Error::from_reason(format!("관문 폴더 준비가 중단됐습니다: {error}")))?
            .map_err(|error| Error::from_reason(error.message()))?;
        Ok(dir.to_string_lossy().into_owned())
    })
    .build(&env)
}

/// 관문 폴더에 기대하는 파일을 쓴다(내용이 같으면 그대로 두고 권한만 다시 조인다)
#[napi]
pub fn terminal_write_gateway_files(env: Env, dir: String, files: Vec<GatewayFileJs>, statusline_name: String) -> Result<AsyncBlock<()>> {
    let files: Vec<jangseung_io::host_gateway::GatewayFile> = files.into_iter().map(Into::into).collect();
    AsyncBlockBuilder::new(async move {
        tokio::task::spawn_blocking(move || jangseung_io::host_gateway::write_gateway_files(Path::new(&dir), &files, &statusline_name))
            .await
            .map_err(|error| Error::from_reason(format!("관문 파일 쓰기가 중단됐습니다: {error}")))?
            .map_err(|error| Error::from_reason(error.message()))?;
        Ok(())
    })
    .build(&env)
}

/// 관문 폴더가 쓴 그대로인가. 다른 파일·폴더의 이름을 돌려준다(관문 폴더 자체는 '.')
#[napi]
pub fn terminal_check_host_gateway_config(env: Env, dir: String, expected: Vec<GatewayFileJs>) -> Result<AsyncBlock<Vec<String>>> {
    let expected: Vec<jangseung_io::host_gateway::GatewayFile> = expected.into_iter().map(Into::into).collect();
    AsyncBlockBuilder::new(async move {
        tokio::task::spawn_blocking(move || jangseung_io::host_gateway::check_gateway_config(Path::new(&dir), &expected))
            .await
            .map_err(|error| Error::from_reason(format!("관문 파일 확인이 중단됐습니다: {error}")))
    })
    .build(&env)
}

/// 세션이 멈출 때 그 세션의 관문 설정을 지운다(링크를 따라가지 않고, 비었을 때만 폴더를 지운다)
#[napi]
pub fn terminal_remove_host_gateway_config(env: Env, root: String, sandbox_id: String) -> Result<AsyncBlock<()>> {
    AsyncBlockBuilder::new(async move {
        tokio::task::spawn_blocking(move || jangseung_io::host_gateway::remove_gateway_config(Path::new(&root), &sandbox_id))
            .await
            .map_err(|error| Error::from_reason(format!("관문 폴더 지우기가 중단됐습니다: {error}")))?
            .map_err(|error| Error::from_reason(error.message()))?;
        Ok(())
    })
    .build(&env)
}

// ── 세션 조율 함수의 글 조립(ADR-195 4f C1-6a/6b). `Session` 상태·git·파일은 TS가 쥐고, 여기는 같은 값에 같은 글자만 낸다.
// 트레일러는 게이트 통과의 근거라 바이트까지 같아야 한다. TS 껍데기: apps/studio/lib/server/session-text.ts
use jangseung_session::terminal_text;

#[napi]
pub fn session_terminal_texts(spec_file: String) -> String {
    terminal_text::terminal_texts(&spec_file)
}

#[napi]
pub fn session_pretool_deny_text(kind: String, texts_json: String, agent_read_only_mark: String) -> Result<String> {
    fail(terminal_text::pretool_deny_text(&kind, &texts_json, &agent_read_only_mark))
}

#[napi]
pub fn session_checkpoint_body(
    report_json: Option<String>,
    report_unserializable: bool,
    allow_breaking: bool,
    checks_json: String,
    verify_attempts: f64,
    summary: String,
    unguarded_writes: bool,
) -> Result<String> {
    fail(terminal_text::checkpoint_body(
        report_json.as_deref(),
        report_unserializable,
        allow_breaking,
        &checks_json,
        verify_attempts,
        &summary,
        unguarded_writes,
    ))
}

#[napi]
pub fn session_checkpoint_trailers(passed_stages: Option<Vec<String>>, verify: Option<String>, incomplete: Option<String>) -> Vec<String> {
    terminal_text::checkpoint_trailers(passed_stages.as_deref(), verify.as_deref(), incomplete.as_deref())
}

/// 영향 범위 트레일러 한 줄(`Workflow-Impact: {...}`). 기록할 것이 없으면 null
#[napi]
pub fn session_impact_trailer(report_json: Option<String>, checks_json: String) -> Result<Option<String>> {
    fail(terminal_text::impact_trailer(report_json.as_deref(), &checks_json))
}

#[napi]
pub fn session_terminal_result(input_json: String) -> Result<String> {
    fail(terminal_text::terminal_result(&input_json))
}

#[napi]
pub fn session_hook_message(summary: String) -> String {
    terminal_text::hook_message(&summary)
}

#[napi]
pub fn session_done_tests_feedback(failures_json: String) -> Result<String> {
    fail(terminal_text::done_tests_feedback(&failures_json))
}

#[napi]
pub fn session_terminal_stall_message(stall_ms: f64) -> String {
    terminal_text::terminal_stall_message(stall_ms)
}

#[napi]
pub fn session_limit_abort_message(kind: String) -> String {
    terminal_text::limit_abort_message(&kind)
}

#[napi]
pub fn session_api_error_kind(raw: Option<String>) -> String {
    terminal_text::api_error_kind(raw.as_deref())
}

#[napi]
pub fn session_attempts_exhausted_summary(gate_attempts: f64, unsettled_attempts: f64, feedback_clipped: String, max_attempts: f64) -> String {
    terminal_text::attempts_exhausted_summary(gate_attempts, unsettled_attempts, &feedback_clipped, max_attempts)
}

#[napi]
pub fn session_cli_ended_reason(feedback_clipped: String) -> String {
    terminal_text::cli_ended_reason(&feedback_clipped)
}

#[napi]
pub fn session_deadline_reason(deadline_seconds: String, hook_seconds: String, elapsed_seconds: String) -> String {
    terminal_text::deadline_reason(&deadline_seconds, &hook_seconds, &elapsed_seconds)
}

#[napi]
pub fn session_git_realign_unrestorable_message(which: String, error_text: String) -> String {
    terminal_text::git_realign_unrestorable_message(&which, &error_text)
}

#[napi]
pub fn session_git_realign_notice(which: String, files_len: f64, backup_id: Option<String>) -> String {
    terminal_text::git_realign_notice(&which, files_len, backup_id.as_deref())
}

#[napi]
pub fn session_git_realign_failure_reason(which: String, error_text: String) -> String {
    terminal_text::git_realign_failure_reason(&which, &error_text)
}

#[napi]
pub fn session_git_realign_restored_reason(which: String, files_len: f64, backup_id: Option<String>) -> String {
    terminal_text::git_realign_restored_reason(&which, files_len, backup_id.as_deref())
}

#[napi]
pub fn session_landed_plan(committed_sha: Option<String>, listed: bool, latest_sha: Option<String>) -> String {
    terminal_text::landed_plan(committed_sha.as_deref(), listed, latest_sha.as_deref())
}

// ── spec 스키마 검증(3단계 (b)). `packages/spec/src/schema.ts`의 Zod를 Rust로 옮긴 것.
// 결과는 `{ ok, issues: [{ path, message }], value }`(encodeNative·decodeNative). 이름은 TS가 내보내는 스키마 이름이다
use jangseung_guard::spec_schema;

/// 스키마 이름으로 검증한다. `value_json`이 없으면 JS `undefined`다(JSON으로 undefined를 담을 수 없다)
#[napi]
pub fn spec_validate_optional(schema: String, value_json: Option<String>) -> Result<String> {
    let value = value_json.map(|json| jangseung_guard::js_json::parse_schema_input(&json)).transpose().map_err(Error::from_reason)?;
    let outcome = spec_schema::validate_optional(&schema, value.as_ref());
    let mut result = JsObject::new();
    if outcome.issues.is_empty() {
        result.set("ok", JsValue::Bool(true));
        let mut value = outcome.value.unwrap_or(JsValue::Null);
        jangseung_guard::js_json::escape_nul_keys(&mut value);
        result.set("value", value);
    } else {
        result.set("ok", JsValue::Bool(false));
        let issues: Vec<JsValue> = outcome
            .issues
            .into_iter()
            .map(|issue| {
                let mut o = JsObject::new();
                o.set("path", JsValue::Arr(issue.path.into_iter().map(|seg| seg.into_value()).collect()));
                o.set("message", JsValue::Str(issue.message));
                JsValue::Obj(o)
            })
            .collect();
        result.set("issues", JsValue::Arr(issues));
    }
    Ok(out(&JsValue::Obj(result)))
}

#[napi]
pub async fn spec_load_project(dir: String) -> Result<String> {
    let result = jangseung_io::spec_load::load_project(&dir).await;
    Ok(jangseung_io::spec_load::result_json(result))
}

// ── 게이트가 끝에 다시 읽는 파일(2단계 (b)). 파일 읽기는 jangseung-io::gate_workflow, 판정은 jangseung-guard가 한다.
// TS 껍데기: packages/agent/src/gate-workflow.ts. 게이트 인스턴스 상태(바뀐 파일·스냅샷·redact)는 TS가 들고 넘긴다
use jangseung_io::gate_workflow as gw;

/// `{kind:'ok', workflow?}` · `{kind:'missing'}` · `{kind:'irregular', reason}` · `{kind:'specError', message, issues}` JSON
#[napi]
pub fn gate_latest_workflow(env: Env, root: String) -> Result<AsyncBlock<String>> {
    AsyncBlockBuilder::new(async move { Ok(gw::latest_workflow_json(&gw::latest_workflow(&root).await)) }).build(&env)
}

/// `before_text`는 실행 시작 때 TS가 고정한 스냅샷의 글자(없으면 null·undefined). `hook`은 두 글자에서
/// `{beforeEffective,afterEffective,afterIds}`(encodeLoneSurrogates한 id 목록)를 돌려준다. 결과는 검사 JSON 배열
#[napi]
pub fn gate_requirement_record_checks(
    env: Env,
    root: String,
    before_text: Option<String>,
    hook: ThreadsafeFunction<String, Promise<String>, String, Status, false>,
) -> Result<AsyncBlock<String>> {
    let hook = Arc::new(hook);
    AsyncBlockBuilder::new(async move {
        let hook: cr::Hook = Arc::new(move |request: String| {
            let hook = hook.clone();
            Box::pin(async move {
                let pending = hook.call_async(request).await.ok()?;
                pending.await.ok()
            })
        });
        gw::requirement_record_checks(&root, before_text, &hook).await.map_err(Error::from_reason)
    })
    .build(&env)
}

// ── 같은 프로젝트 세션끼리 병합 미리 재생(ADR-267). 재생은 jangseung-io::merge_preview, 결과를 화면·이벤트에 싣는 일은 TS가 한다
use jangseung_io::merge_preview as mp;

/// 두 세션의 최신 체크포인트를 병합해 보고 `{kind:'clean'}`·`{kind:'conflict',files,total}`·`{kind:'unknown',reason}` JSON을 돌려준다.
/// 던지지 않는다(확인하지 못한 것은 `unknown`이다). `git_dir_*`는 각 세션 체크포인트 저장소의 git 디렉터리(절대 경로)
#[napi]
pub fn merge_preview_replay(env: Env, git_dir_a: String, head_a: String, git_dir_b: String, head_b: String, timeout_ms: f64) -> Result<AsyncBlock<String>> {
    // JS 스레드에서 환경을 뜬다(#1904, `checkpoint_remote`와 같다)
    let process_env = cr::ProcessEnv::read();
    AsyncBlockBuilder::new(async move {
        let timeout = if timeout_ms.is_finite() && timeout_ms >= 1.0 { timeout_ms as u64 } else { mp::DEFAULT_TIMEOUT_MS };
        let result = mp::merge_preview(&process_env, "git", &mp::Side { git_dir: &git_dir_a, head: &head_a }, &mp::Side { git_dir: &git_dir_b, head: &head_b }, timeout).await;
        Ok(match result {
            mp::MergePreview::Clean => serde_json::json!({ "kind": "clean" }),
            mp::MergePreview::Conflict { files, total } => serde_json::json!({ "kind": "conflict", "files": files, "total": total }),
            mp::MergePreview::Unknown { reason } => serde_json::json!({ "kind": "unknown", "reason": reason }),
        }
        .to_string())
    })
    .build(&env)
}

// ── macOS 입력 소스(ADR-384). 세 함수 모두 동기다: 부른 JS 스레드(desk는 메인 스레드)에서 그대로 돌아야 한다. TS 껍데기: packages/sandbox/src/input-source.ts
use jangseung_io::input_source;

#[napi]
pub fn input_source_current() -> Result<String> {
    input_source::current().map_err(Error::from_reason)
}

#[napi]
pub fn input_source_ascii() -> Result<String> {
    input_source::ascii_capable().map_err(Error::from_reason)
}

#[napi]
pub fn input_source_select(id: String) -> Result<()> {
    input_source::select(&id).map_err(Error::from_reason)
}
