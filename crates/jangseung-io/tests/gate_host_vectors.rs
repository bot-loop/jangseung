//! 게이트 호스트(`jangseung_io::gate_host`, H6c-1a 뼈대 ADR-310, H6c-1b 판정 읽기 ADR-311, H6c-2a 선언한 시험 ADR-313, H6c-2c 동시 요청 확인 ADR-314, H6c-2b 변경 전 기준 라벨 ADR-315, H6c-3a 화면 확인 ADR-317, H6c-3b 자동 화면 확인 ADR-318)의 차등 시험.
//! 기대값은 진짜 TS `VerificationGate.check()`가 낸 콜백 대본이다(`vectors/gate-host-vectors.json`, 생성기 `vectors/gen-gate-host-vectors.ts`).
//!
//! `e2e`: 같은 프로젝트·같은 파일·같은 작업 공간으로 Rust 호스트의 `check()`를 돌리고, 순서 기계가 부른 op의 열·요청·응답과 결과·게이트 필드·이벤트가 TS와 같아야 한다.
//! Rust는 모든 op를 **자기 값으로** 답한다(TS 응답을 돌려주지 않는다). 서비스 확인(H6c-1c)은 사례의 `sandbox` 대본을 효과(`GateEffects`)로 답한다. `unordered` 사례는 서비스 사이의 호출 순서를 정렬해 견준다.
//! `probe`: 훅에 요청을 직접 넣어 응답을 견준다. `rustFatal`은 Node와 일부러 다르다(TS는 답하지만 이 엔진은 끝까지 확인하지 못해 fatal로 닫는다).
//! 임시 폴더만 쓴다. docker·git·모델·네트워크를 쓰지 않는다.
#![cfg(unix)]
#![allow(non_snake_case)]

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use jangseung_guard::js_json::{self, JsValue};
use sha2::{Digest, Sha256};
use jangseung_guard::test_weakening::Change;
use jangseung_io::checkpoint_changes::{BaselineFile, BaselineReason, BaselineSnapshot, MAX_BASELINE_BYTES, MAX_BASELINE_FILES};
use jangseung_io::gate_host::{AutoDirEntry, AutoFileRead, AutoNode, BASELINE_READY_MARK, BASELINE_SCRIPT, BrowserFailure, BrowserFuture, BrowserRunOutput, BrowserRunRequest, BrowserStep, EffectFuture, ExecOutput, GateEffects, GateHost, GateHostOptions, GateOutcome, GateSignals, LoadRequest, SandboxFailure, SandboxFuture, ServiceLogs, ServiceRequest, ServiceResponse, ServiceUsage};
use jangseung_io::readiness_io::StrayReport;
use jangseung_io::gate_state::{Gate, GateOptions, Outcome};
use jangseung_io::workspace_state::Workspace;
use serde_json::{json, Value};

const VECTORS: &str = include_str!("vectors/gate-host-vectors.json");

fn to_value(value: &JsValue) -> Value {
    serde_json::from_str(&js_json::to_native(value)).unwrap()
}

fn from_value(value: &Value) -> JsValue {
    js_json::parse_native(&value.to_string()).unwrap()
}

struct Replay {
    events: Mutex<Vec<JsValue>>,
    changes: Result<Vec<Change>, String>,
    /// 생성기의 `sandbox` 대본(없으면 빈 객체)
    script: Value,
    /// 부른 `exec`의 `{service, command}` 기록(TS 가짜 샌드박스의 기록과 견준다)
    exec_calls: Mutex<Vec<Value>>,
    /// 서비스 요청을 받은 순서의 번호(`httpSeq`가 쓴다)와 기록(TS 가짜 `requestService`의 기록과 견준다)
    http_index: AtomicUsize,
    http_calls: Mutex<Vec<Value>>,
    /// 변경 전 기준(H6c-2b): 사례의 재료 명세(없으면 효과를 꽂지 않은 것과 같다)와 부른 `{service, command, input}` 기록
    baseline: Option<Value>,
    baseline_calls: Mutex<Vec<Value>>,
    /// 자동 화면 확인(H6c-3b): 프로젝트 폴더. 폴더·파일 효과는 이 임시 폴더를 읽는다(경로의 중간 조각이 링크이면 `Err`)
    root: std::path::PathBuf,
    /// 화면 확인(H6c-3a): 브라우저 러너를 부른 기록과 스크린샷 저장을 부른 기록
    browser_calls: Mutex<Vec<Value>>,
    save_calls: Mutex<Vec<Value>>,
    /// 부하 확인(H6c-3c): 러너를 부른 요청의 기록(TS 가짜 `runLoad`의 기록과 견준다)
    load_calls: Mutex<Vec<Value>>,
}

/// TS `describeInput`과 같은 규칙: 짧으면 글 그대로, 길면 길이와 sha256
fn describe_input(input: &str) -> Value {
    if input.len() <= 4000 {
        return json!(input);
    }
    let digest = Sha256::digest(input.as_bytes());
    json!({ "len": input.len(), "sha256": digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>() })
}

fn reason_of(code: &str) -> BaselineReason {
    match code {
        "no-baseline" => BaselineReason::NoBaseline,
        "timeout" => BaselineReason::Timeout,
        "too-large" => BaselineReason::TooLarge,
        "untracked-changes" => BaselineReason::UntrackedChanges,
        "unsupported-file" => BaselineReason::UnsupportedFile,
        "setup-failed" => BaselineReason::SetupFailed,
        "platform" => BaselineReason::Platform,
        "aborted" => BaselineReason::Aborted,
        other => panic!("모르는 사유 {other}"),
    }
}

/// 사례의 재료 명세 → 효과가 돌려줄 값. `store`는 TS가 가짜 저장소에서 읽는 것과 같은 파일을 **상한을 보지 않고** 그대로 준다(상한은 호스트가 다시 본다)
fn baseline_of(spec: &Value) -> Result<BaselineSnapshot, SandboxFailure> {
    if let Some(store) = spec.get("store") {
        let files = store["files"].as_array().unwrap().iter().map(|file| BaselineFile { path: file["path"].as_str().unwrap().to_owned(), content: file["bytes"].as_u64().map(|n| vec![b'x'; n as usize]), executable: file["executable"] == true }).collect();
        return Ok(BaselineSnapshot::Ok(files));
    }
    let snapshot = &spec["snapshot"];
    if let Some(message) = snapshot.get("throws").and_then(Value::as_str) {
        return Err(SandboxFailure::new(message));
    }
    if snapshot["kind"] == "unknown" {
        return Ok(BaselineSnapshot::Unknown(reason_of(snapshot["reason"].as_str().unwrap())));
    }
    let files = snapshot["files"].as_array().unwrap().iter().map(|file| BaselineFile { path: file["path"].as_str().unwrap().to_owned(), content: file["content"].as_str().map(|text| text.as_bytes().to_vec()), executable: file["executable"] == true }).collect();
    Ok(BaselineSnapshot::Ok(files))
}

fn failure_of(entry: &Value) -> SandboxFailure {
    let message = entry["message"].as_str().unwrap();
    if entry["platform"] == true { SandboxFailure::platform(message) } else { SandboxFailure::new(message) }
}

impl GateEffects for Replay {
    fn emit(&self, event: &JsValue) -> Result<(), String> {
        self.events.lock().unwrap().push(event.clone());
        Ok(())
    }
    fn redact(&self, text: &str) -> String {
        text.to_owned()
    }
    fn test_changes(&self) -> EffectFuture<Vec<Change>> {
        let result = self.changes.clone();
        Box::pin(async move { result })
    }
    fn stray_processes(&self, _services: Vec<String>) -> SandboxFuture<Vec<StrayReport>> {
        let result = match self.script.get("strayError").and_then(Value::as_str) {
            Some(message) => Err(SandboxFailure::new(message)),
            None => Ok(self
                .script
                .get("strays")
                .and_then(Value::as_array)
                .map(|reports| {
                    reports
                        .iter()
                        .map(|report| StrayReport {
                            service: report["service"].as_str().unwrap().to_owned(),
                            error: report.get("error").and_then(Value::as_str).map(str::to_owned),
                            processes: report.get("processes").and_then(Value::as_array).map(|list| list.iter().map(|p| (p["pid"].as_f64().unwrap(), p["command"].as_str().unwrap().to_owned())).collect()).unwrap_or_default(),
                        })
                        .collect()
                })
                .unwrap_or_default()),
        };
        Box::pin(async move { result })
    }
    fn sync(&self, _files: Vec<String>) -> SandboxFuture<f64> {
        let result = match self.script.get("syncError") {
            Some(entry) => Err(failure_of(entry)),
            None => Ok(3.0),
        };
        Box::pin(async move { result })
    }
    fn restart(&self, service: String) -> SandboxFuture<()> {
        let result = match self.script.get("restart").and_then(|map| map.get(&service)) {
            Some(entry) => Err(failure_of(entry)),
            None => Ok(()),
        };
        Box::pin(async move { result })
    }
    fn stats(&self) -> SandboxFuture<Vec<ServiceUsage>> {
        let result = match self.script.get("statsError").and_then(Value::as_str) {
            Some(message) => Err(SandboxFailure::new(message)),
            None => Ok(self
                .script
                .get("stats")
                .and_then(Value::as_array)
                .map(|list| list.iter().map(|u| ServiceUsage { service: u["service"].as_str().unwrap().to_owned(), oom_killed: u["oomKilled"] == true, memory_limit_bytes: u.get("memoryLimitBytes").and_then(Value::as_f64) }).collect())
                .unwrap_or_default()),
        };
        Box::pin(async move { result })
    }
    fn logs(&self, service: String) -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceLogs> + Send>> {
        // 전부 돌려주고 마지막 60줄 자르기는 호스트가 한다(TS의 가짜 샌드박스는 `tail`을 지켜 자른다)
        let lines: Vec<String> = self.script.get("logs").and_then(|map| map.get(&service)).and_then(Value::as_array).map(|list| list.iter().map(|l| l.as_str().unwrap().to_owned()).collect()).unwrap_or_default();
        let failure = self.script.get("logsError").and_then(|map| map.get(&service)).and_then(Value::as_str).map(SandboxFailure::new);
        Box::pin(async move { ServiceLogs { lines, failure } })
    }
    fn exec(&self, service: String, command: Vec<String>) -> SandboxFuture<ExecOutput> {
        self.exec_calls.lock().unwrap().push(json!({ "service": service, "command": command }));
        let entry = self.script.get("exec").and_then(|map| map.get(format!("{service} {}", command.join(" "))));
        let result = match entry {
            Some(entry) if entry.get("error").is_some() => Err(failure_of(&entry["error"])),
            Some(entry) => Ok(ExecOutput { exit_code: Some(entry.get("exitCode").and_then(Value::as_i64).unwrap_or(0) as i32), stdout: entry.get("stdout").and_then(Value::as_str).unwrap_or("").to_owned(), stderr: entry.get("stderr").and_then(Value::as_str).unwrap_or("").to_owned() }),
            None => Ok(ExecOutput { exit_code: Some(0), stdout: String::new(), stderr: String::new() }),
        };
        Box::pin(async move { result })
    }
    fn baseline_snapshot(&self) -> SandboxFuture<BaselineSnapshot> {
        let result = match &self.baseline {
            Some(spec) => baseline_of(spec),
            None => Err(SandboxFailure::missing("변경 전 나무의 재료 읽기")),
        };
        Box::pin(async move { result })
    }
    fn exec_with_input(&self, service: String, command: Vec<String>, input: String) -> SandboxFuture<ExecOutput> {
        // 스크립트 원문은 Rust 상수와 같을 때만 `<SCRIPT>`로 줄여 적는다(TS 생성기도 같다). 원문 자체는 `const` 사례가 견준다
        let shown: Vec<String> = command.iter().enumerate().map(|(index, part)| if index == 2 && part == BASELINE_SCRIPT { "<SCRIPT>".to_owned() } else { part.clone() }).collect();
        self.baseline_calls.lock().unwrap().push(json!({ "service": service, "command": shown, "input": describe_input(&input) }));
        let entry = self.script.get("baselineExec").cloned().unwrap_or_else(|| json!({}));
        let result = if entry.get("error").is_some() {
            Err(failure_of(&entry["error"]))
        } else {
            let stdout = match entry.get("rawStdout").and_then(Value::as_str) {
                Some(raw) => raw.to_owned(),
                None => format!("{}{}", if entry["ready"] == false { String::new() } else { format!("{BASELINE_READY_MARK}\n") }, entry.get("stdout").and_then(Value::as_str).unwrap_or("")),
            };
            let exit_code = match entry.get("exitCode") {
                Some(Value::Null) => None,
                Some(code) => Some(code.as_i64().unwrap() as i32),
                None => Some(1),
            };
            Ok(ExecOutput { exit_code, stdout, stderr: String::new() })
        };
        let hang = entry["hang"] == true;
        Box::pin(async move {
            if hang {
                std::future::pending::<()>().await;
            }
            result
        })
    }
    fn endpoint(&self, _service: String) -> SandboxFuture<String> {
        let entry = self.script.get("endpoint");
        let result = match entry.and_then(|entry| entry.get("error")) {
            Some(error) => Err(failure_of(error)),
            None => Ok(entry.and_then(|entry| entry.get("url")).and_then(Value::as_str).unwrap_or("http://127.0.0.1:1").to_owned()),
        };
        Box::pin(async move { result })
    }
    fn request_service(&self, request: ServiceRequest) -> SandboxFuture<ServiceResponse> {
        let index = self.http_index.fetch_add(1, Ordering::SeqCst);
        let headers = if request.headers.is_empty() { Value::Null } else { Value::Object(request.headers.iter().map(|(name, value)| (name.clone(), json!(value))).collect()) };
        self.http_calls.lock().unwrap().push(json!({ "href": request.href, "method": request.method, "headers": headers, "body": request.body }));
        let entry = self.script.get("httpSeq").and_then(|seq| seq.get(index)).or_else(|| self.script.get("http").and_then(|map| map.get(format!("{} {}", request.method, request.href))));
        let result = match entry {
            Some(entry) if entry.get("error").is_some() => Err(failure_of(&entry["error"])),
            Some(entry) => Ok(ServiceResponse { status: entry.get("status").and_then(Value::as_u64).unwrap_or(200) as u16, text: entry.get("text").and_then(Value::as_str).unwrap_or("{}").to_owned() }),
            None => Ok(ServiceResponse { status: 200, text: "{}".to_owned() }),
        };
        Box::pin(async move { result })
    }
    fn run_browser(&self, request: BrowserRunRequest) -> BrowserFuture {
        self.browser_calls.lock().unwrap().push(json!({
            "href": request.href,
            "viewport": request.viewport.as_ref().map_or(Value::Null, to_value),
            "viewportTexts": request.viewport_texts,
            "steps": request.steps.as_ref().map_or(Value::Null, to_value),
            "measureLoad": request.measure_load,
            "capture": request.capture,
            "allowedOrigins": request.allowed_origins,
        }));
        let entry = self.script.get("browser").and_then(|map| map.get(&request.href)).cloned().unwrap_or_else(|| json!({}));
        let steps_of = |specs: &Value| -> Vec<BrowserStep> {
            specs
                .as_array()
                .unwrap()
                .iter()
                .map(|spec| BrowserStep { label: spec["label"].as_str().unwrap().to_owned(), ok: spec["ok"] == true, detail: spec.get("detail").and_then(Value::as_str).map(str::to_owned), screenshot: spec.get("shot").and_then(Value::as_str).map(|shot| shot.as_bytes().to_vec()) })
                .collect()
        };
        let default_steps = json!([{ "label": "open /", "ok": true, "shot": "png0" }]);
        let result = if let Some(message) = entry.get("unavailable").and_then(Value::as_str) {
            Err(BrowserFailure::Unavailable(message.to_owned()))
        } else if let Some(failed) = entry.get("stepFailed") {
            Err(BrowserFailure::StepFailed { message: failed["message"].as_str().unwrap().to_owned(), steps: steps_of(failed.get("steps").unwrap_or(&json!([]))) })
        } else if let Some(error) = entry.get("error") {
            Err(BrowserFailure::Failed(failure_of(error)))
        } else {
            let mut fields = json!({ "status": 200, "text": "환영합니다", "pageErrors": [], "consoleErrors": [], "failedRequests": [], "mediaErrors": [], "horizontalOverflowPx": 0 });
            if let Some(load) = entry.get("loadMs") {
                fields["loadMs"] = load.clone();
            }
            if let Some(over) = entry.get("result").and_then(Value::as_object) {
                for (key, value) in over {
                    fields[key] = value.clone();
                }
            }
            let blocked = entry.get("blocked").and_then(Value::as_array).map(|list| list.iter().map(|item| item.as_str().unwrap().to_owned()).collect()).unwrap_or_default();
            Ok(BrowserRunOutput { fields: from_value(&fields), blocked_requests: blocked, steps: steps_of(entry.get("steps").unwrap_or(&default_steps)) })
        };
        Box::pin(async move { result })
    }
    fn load_supported(&self) -> Result<bool, SandboxFailure> {
        Ok(self.script.get("load").and_then(|load| load.get("unsupported")) != Some(&json!(true)))
    }
    fn run_load(&self, request: LoadRequest) -> SandboxFuture<JsValue> {
        // TS가 러너에 넘긴 요청 JSON과 같은 꼴: 없는 값은 적지 않는다
        let mut logged = serde_json::Map::new();
        logged.insert("service".into(), json!(request.service));
        logged.insert("method".into(), json!(request.method));
        logged.insert("path".into(), json!(request.path));
        if !request.headers.is_empty() {
            logged.insert("headers".into(), Value::Object(request.headers.iter().map(|(name, value)| (name.clone(), json!(value))).collect()));
        }
        if let Some(body) = &request.body {
            logged.insert("body".into(), json!(body));
        }
        logged.insert("concurrent".into(), json!(request.concurrent));
        logged.insert("requests".into(), json!(request.requests));
        if request.warmup > 0 {
            logged.insert("warmup".into(), json!(request.warmup));
        }
        if !request.latency_of.is_empty() {
            logged.insert("latencyOf".into(), json!(request.latency_of));
        }
        self.load_calls.lock().unwrap().push(Value::Object(logged));
        let load = self.script.get("load").cloned().unwrap_or_else(|| json!({}));
        let result = if let Some(error) = load.get("error") {
            Err(failure_of(error))
        } else {
            // TS 가짜 러너(`fakeRunLoad`)와 같은 값을 만든다
            let statuses = load.get("statuses").cloned().unwrap_or_else(|| json!({ "200": request.requests }));
            let errors = load.get("errors").cloned().unwrap_or_else(|| json!({}));
            let completed: u64 = statuses.as_object().unwrap().values().map(|amount| amount.as_u64().unwrap()).sum();
            let count = load.get("latencyCount").and_then(Value::as_u64).unwrap_or(completed);
            let latency = if count == 0 { json!({ "count": 0 }) } else { json!({ "count": count, "p50": 10, "p95": load.get("p95").and_then(Value::as_f64).unwrap_or(150.0), "p99": 160, "max": 170 }) };
            Ok(from_value(&json!({
                "requests": request.requests,
                "concurrent": request.concurrent,
                "threads": 1,
                "completed": completed,
                "elapsedMs": 100,
                "statuses": statuses,
                "errors": errors,
                "latency": latency,
                "connect": { "count": request.concurrent, "p50": 1, "p95": 2, "p99": 3, "max": 4, "errors": 0 },
                "loopDelay": { "p99": load.get("loopP99").and_then(Value::as_f64).unwrap_or(1.0), "max": 2 },
                "warmup": { "requests": request.warmup, "errors": 0 },
            })))
        };
        Box::pin(async move { result })
    }
    fn saves_artifacts(&self) -> bool {
        self.script.get("save").is_some()
    }
    fn save_artifact(&self, name: String, data: Vec<u8>) -> SandboxFuture<String> {
        self.save_calls.lock().unwrap().push(json!({ "name": name, "data": base64::engine::general_purpose::STANDARD.encode(&data), "contentType": "image/png" }));
        let result = match self.script.get("save").and_then(Value::as_str) {
            Some("fail") => Err(SandboxFailure::new("디스크 가득")),
            Some("empty") => Ok(String::new()),
            _ => Ok(format!("art:{name}")),
        };
        Box::pin(async move { result })
    }
    fn auto_lstat(&self, path: String) -> SandboxFuture<AutoNode> {
        let result = resolve_in(&self.root, &path).and_then(|full| match std::fs::symlink_metadata(&full) {
            Ok(meta) => Ok(node_of(&meta)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(AutoNode::Missing),
            Err(error) => Err(SandboxFailure::new(error.to_string())),
        });
        Box::pin(async move { result })
    }
    fn auto_read_dir(&self, path: String, limit: usize) -> SandboxFuture<Vec<AutoDirEntry>> {
        let result = resolve_in(&self.root, &path).and_then(|full| {
            let mut out = Vec::new();
            for entry in std::fs::read_dir(&full).map_err(|error| SandboxFailure::new(error.to_string()))? {
                let entry = entry.map_err(|error| SandboxFailure::new(error.to_string()))?;
                let meta = entry.metadata().map_err(|error| SandboxFailure::new(error.to_string()))?;
                out.push(AutoDirEntry { name: entry.file_name().to_string_lossy().into_owned(), kind: node_of(&meta) });
                if out.len() > limit {
                    return Err(SandboxFailure::new(format!("{path}: 항목이 {limit}개를 넘습니다")));
                }
            }
            Ok(out)
        });
        Box::pin(async move { result })
    }
    fn auto_read_file(&self, path: String, max_bytes: usize) -> SandboxFuture<AutoFileRead> {
        let result = resolve_in(&self.root, &path).and_then(|full| match std::fs::symlink_metadata(&full) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(AutoFileRead::Missing),
            Err(error) => Err(SandboxFailure::new(error.to_string())),
            Ok(meta) if !meta.is_file() => Ok(AutoFileRead::Irregular("일반 파일이 아닙니다".to_owned())),
            Ok(meta) if meta.len() as usize > max_bytes => Ok(AutoFileRead::Irregular(format!("너무 큽니다({}바이트)", meta.len()))),
            Ok(_) => std::fs::read(&full).map(AutoFileRead::Bytes).map_err(|error| SandboxFailure::new(error.to_string())),
        });
        Box::pin(async move { result })
    }
    fn find_secrets(&self, _content: &str) -> jangseung_io::gate_host::SandboxFuture<Vec<String>> {
        let found: Vec<String> = self.script.get("secrets").and_then(Value::as_array).map(|list| list.iter().map(|s| s.as_str().unwrap().to_owned()).collect()).unwrap_or_default();
        Box::pin(async move { Ok(found) })
    }
}

fn node_of(meta: &std::fs::Metadata) -> AutoNode {
    let kind = meta.file_type();
    if kind.is_symlink() {
        AutoNode::Link
    } else if kind.is_dir() {
        AutoNode::Dir
    } else if kind.is_file() {
        AutoNode::File
    } else {
        AutoNode::Other
    }
}

/// 프로젝트 기준 경로를 실제 경로로. 마지막 조각을 뺀 중간 조각이 링크이면 `Err`다(효과의 약속: 링크를 따라가지 않는다)
fn resolve_in(root: &std::path::Path, path: &str) -> Result<std::path::PathBuf, SandboxFailure> {
    let mut current = root.to_path_buf();
    let parts: Vec<&str> = if path == "." { Vec::new() } else { path.split('/').collect() };
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        if index + 1 < parts.len() {
            match std::fs::symlink_metadata(&current) {
                Ok(meta) if meta.file_type().is_symlink() => return Err(SandboxFailure::new(format!("{path}: 중간 조각이 링크입니다"))),
                Ok(_) => {}
                Err(_) => return Err(SandboxFailure::new(format!("{path}: 앞 조각을 읽지 못했습니다"))),
            }
        }
    }
    Ok(current)
}

/// 자동 화면 확인의 `autoImportGraph` 응답의 `elapsedMs`는 걸린 시간이라 실행마다 다르다: 수인지만 보고 0으로 바꾼다(생성기도 같다)
fn normalized_pair(request: &str, response: &str, root: &str) -> (Value, Value) {
    let request = norm(&serde_json::from_str(request).unwrap(), root);
    let response = zero_elapsed(&request, norm(&serde_json::from_str(response).unwrap(), root));
    (request, response)
}

fn zero_elapsed(request: &Value, mut response: Value) -> Value {
    if request["op"] == "autoImportGraph" && response["ok"] == true {
        assert!(response["elapsedMs"].is_number(), "elapsedMs가 수가 아니다");
        response["elapsedMs"] = json!(0);
    }
    response
}

/// TS `TestChangeEntry`(JSON) → `Change`
fn change_of(entry: &Value) -> Change {
    let text = |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_owned);
    Change {
        status: entry["status"].as_str().unwrap().chars().next().unwrap(),
        path: entry["path"].as_str().unwrap().to_owned(),
        from: text("from"),
        added: entry.get("added").and_then(Value::as_array).map(|lines| lines.iter().map(|line| line.as_str().unwrap().to_owned()).collect()),
        added_at: entry.get("addedAt").and_then(Value::as_array).map(|at| at.iter().map(|n| n.as_u64().unwrap() as usize).collect()),
        assertions: entry.get("assertions").map(|counts| (counts["added"].as_u64().unwrap() as usize, counts["removed"].as_u64().unwrap() as usize)),
        after: text("after"),
        before: text("before"),
    }
}

/// 프로젝트 폴더 경로는 기계마다 다르다: 생성기와 같이 `<R>`로 바꿔 견준다
fn norm(value: &Value, root: &str) -> Value {
    let mut value: Value = serde_json::from_str(&value.to_string().replace(root, "<R>")).unwrap();
    // `egressDenials`의 `sinceMs`는 시각이라 실행마다 다르다. 수인지만 확인하고 0으로 바꿔 견준다(생성기도 같다)
    if value["op"] == "egressDenials" {
        assert!(value["sinceMs"].is_number(), "sinceMs가 수가 아니다");
        value["sinceMs"] = json!(0);
    }
    value
}

struct Built {
    root: String,
    _tmp: tempfile::TempDir,
    gate: Arc<Gate>,
    replay: Arc<Replay>,
    signals: GateSignals,
    trace: Arc<Mutex<Vec<(String, String)>>>,
    host: GateHost,
}

fn put(root: &std::path::Path, file: &str, text: Option<&str>) {
    let path = root.join(file);
    match text {
        None => {
            let _ = fs::remove_file(&path);
        }
        Some(text) => {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }
}

fn files_of(case: &Value, key: &str) -> Vec<(String, Option<String>)> {
    case.get(key).and_then(Value::as_object).map(|files| files.iter().map(|(file, text)| (file.clone(), text.as_str().map(str::to_owned))).collect()).unwrap_or_default()
}

async fn build(case: &Value) -> Built {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    for (file, text) in files_of(case, "before") {
        put(&root, &file, text.as_deref());
    }
    for (file, bytes) in case.get("bigFiles").and_then(Value::as_object).into_iter().flatten() {
        put(&root, file, Some(&"a".repeat(bytes.as_u64().unwrap() as usize)));
    }
    for (file, target) in case.get("links").and_then(Value::as_object).into_iter().flatten() {
        let link = root.join(file);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target.as_str().unwrap(), link).unwrap();
    }
    let mut spec = json!({});
    if let Some(workflow) = case.get("workflow") {
        spec = json!({ "workflow": workflow });
    }
    let managed = case.get("managed").cloned().unwrap_or_else(|| json!([]));
    let project = from_value(&json!({ "root": root.to_string_lossy(), "spec": spec, "managed": managed }));
    let workspace = Arc::new(Workspace::new(&root));
    let max = case.get("maxAttempts").and_then(Value::as_u64).unwrap_or(3) as u32;
    let options = GateOptions {
        project,
        workspace,
        allow_breaking: false,
        max_verify_attempts: max,
        allow_check_changes: case["allow"] == true,
        light: case["light"] == true,
        recheck: case["recheck"] == true,
    };
    let gate = Arc::new(Gate::create(options).await.unwrap());
    for file in case.get("pin").and_then(Value::as_array).into_iter().flatten() {
        gate.workspace().pin_before_write(file.as_str().unwrap()).await;
    }
    for (file, text) in files_of(case, "after") {
        put(&root, &file, text.as_deref());
    }
    if let Some(tracked) = case.get("tracked").and_then(Value::as_array) {
        let files: Vec<String> = tracked.iter().map(|file| file.as_str().unwrap().to_owned()).collect();
        gate.workspace().track_external_changes(&files).unwrap();
    }
    let changes = match (case.get("testChangesError").and_then(Value::as_str), case.get("testChanges").and_then(Value::as_array)) {
        (Some(reason), _) => Err(reason.to_owned()),
        (None, Some(entries)) => Ok(entries.iter().map(change_of).collect()),
        // TS는 읽는 곳이 없으면 검사를 건너뛴다. 이 엔진은 건너뛰지 않으므로 벡터에서는 "변경 없음"을 읽은 것으로 답한다
        (None, None) => Ok(Vec::new()),
    };
    let replay = Arc::new(Replay { events: Mutex::new(Vec::new()), changes, script: case.get("sandbox").cloned().unwrap_or_else(|| json!({})), exec_calls: Mutex::new(Vec::new()), http_index: AtomicUsize::new(0), http_calls: Mutex::new(Vec::new()), baseline: case.get("baseline").cloned(), baseline_calls: Mutex::new(Vec::new()), root: root.clone(), browser_calls: Mutex::new(Vec::new()), save_calls: Mutex::new(Vec::new()), load_calls: Mutex::new(Vec::new()) });
    let signals = GateSignals::default();
    let trace = Arc::new(Mutex::new(Vec::new()));
    let host = GateHost::new(gate.clone(), replay.clone(), GateHostOptions { retry_delay_ms: 1.0, signals: signals.clone(), trace: Some(trace.clone()), test_timeout_ms: case.get("shortTimeoutMs").and_then(Value::as_f64).unwrap_or(GateHostOptions::default().test_timeout_ms), ..GateHostOptions::default() });
    Built { root: root.to_string_lossy().into_owned(), _tmp: tmp, gate, replay, signals, trace, host }
}

fn fields(gate: &Gate) -> Value {
    let snapshot = gate.snapshot();
    json!({
        "attempts": snapshot.attempts,
        "platformFailure": snapshot.platform_failure,
        "report": snapshot.report.as_ref().map(to_value),
        "checks": snapshot.checks.iter().map(to_value).collect::<Vec<_>>(),
        "passedStages": snapshot.passed_stages,
        "skippedStages": snapshot.skipped_stages,
        "verified": snapshot.verified,
        "lastOutcome": snapshot.last_outcome.map(|outcome| match outcome { Outcome::Pass => "pass", Outcome::Retry => "retry", Outcome::Exhausted => "exhausted" }),
        "canRetry": gate.can_retry(),
    })
}

fn outcome_value(outcome: &GateOutcome) -> Value {
    match outcome {
        GateOutcome::Pass => json!({ "kind": "pass" }),
        GateOutcome::Retry { feedback } => json!({ "kind": "retry", "feedback": feedback }),
        GateOutcome::Exhausted { summary } => json!({ "kind": "exhausted", "summary": summary }),
    }
}

#[tokio::test]
async fn e2e는_TS와_같은_콜백_열과_결과를_낸다() {
    let cases: Vec<Value> = serde_json::from_str(VECTORS).unwrap();
    let mut count = 0;
    for case in cases.iter().filter(|case| case["kind"] == "e2e") {
        let name = case["name"].as_str().unwrap();
        let ops = case["ops"].as_array().unwrap();
        let built = build(case).await;
        // 앞서 센 시도 횟수는 같은 실패 검사를 그만큼 먼저 돌려 만든다(공개 쓰기 자리가 없다)
        let before = case.get("attempts").and_then(Value::as_u64).unwrap_or(0);
        for _ in 0..before {
            let first = built.host.check().await.unwrap();
            assert!(matches!(first, GateOutcome::Retry { .. }), "{name}: 앞 시도가 재시도가 아니다");
        }
        built.replay.events.lock().unwrap().clear();
        built.replay.exec_calls.lock().unwrap().clear();
        built.replay.http_calls.lock().unwrap().clear();
        built.replay.baseline_calls.lock().unwrap().clear();
        built.replay.browser_calls.lock().unwrap().clear();
        built.replay.save_calls.lock().unwrap().clear();
        built.replay.load_calls.lock().unwrap().clear();
        built.replay.http_index.store(0, Ordering::SeqCst);
        built.trace.lock().unwrap().clear();
        let outcome = built.host.check().await;
        if let Some(stop) = case.get("rustStopsAt").and_then(Value::as_str) {
            // Node와 일부러 다르다: 이 엔진은 선언한 검사를 돌리지 못해 그 op에서 모름으로 닫고 통과가 아니다. 그 앞의 열은 TS와 같다
            match &outcome {
                Err(jangseung_io::gate_host::GateRunError::Hook(message)) => assert!(message.contains("선언한 검사"), "{name}: {message}"),
                other => panic!("{name}: 모름으로 닫혀야 한다 {other:?}"),
            }
            assert_eq!(built.gate.last_outcome(), None, "{name}");
            let trace: Vec<(Value, Value)> = built.trace.lock().unwrap().iter().map(|(request, response)| normalized_pair(request, response, &built.root)).collect();
            let (last, before_stop) = trace.split_last().expect("op가 있다");
            assert_eq!(last.0["op"], stop, "{name}");
            assert_eq!(last.1, json!({ "fatal": true }), "{name}");
            for (index, ((request, response), op)) in before_stop.iter().zip(ops).enumerate() {
                assert_eq!(request, &op["request"], "{name}: #{index} 요청");
                assert_eq!(response, &op["response"], "{name}: #{index} {} 응답", request["op"]);
            }
            assert_eq!(&ops[before_stop.len()]["request"]["op"], stop, "{name}: TS도 같은 자리까지 왔다");
            count += 1;
            continue;
        }
        let outcome = match &outcome {
            Ok(value) => json!({ "value": outcome_value(value) }),
            // TS는 던진 오류의 글을 적는다(그래프 오류 등). 이 엔진은 같은 글을 첫 오류로 돌려준다
            Err(jangseung_io::gate_host::GateRunError::Hook(message)) => json!({ "threw": message }),
            Err(error) => json!({ "threw": format!("{error:?}") }),
        };
        assert_eq!(norm(&outcome, &built.root), case["outcome"], "{name}: 결과");
        let mut trace: Vec<(Value, Value)> = built.trace.lock().unwrap().iter().map(|(request, response)| normalized_pair(request, response, &built.root)).collect();
        let mut ts_ops: Vec<(Value, Value)> = ops.iter().map(|op| (op["request"].clone(), op["response"].clone())).collect();
        if case["unordered"] == true {
            // 서비스 여럿이 동시에 도는 호출은 순서가 실행기마다 다르다: 짝을 정렬해 견준다
            trace.sort_by_key(|pair| pair.0.to_string() + &pair.1.to_string());
            ts_ops.sort_by_key(|pair| pair.0.to_string() + &pair.1.to_string());
        } else {
            assert_eq!(trace.iter().map(|(request, _)| request["op"].clone()).collect::<Vec<_>>(), ts_ops.iter().map(|(request, _)| request["op"].clone()).collect::<Vec<_>>(), "{name}: op 열");
        }
        assert_eq!(trace.len(), ts_ops.len(), "{name}: op 수");
        for (index, ((request, response), (ts_request, ts_response))) in trace.iter().zip(&ts_ops).enumerate() {
            assert_eq!(request, ts_request, "{name}: #{index} 요청");
            assert_eq!(response, ts_response, "{name}: #{index} {} 응답", request["op"]);
        }
        // 앞 시도에서 센 횟수는 TS 사례의 시작 값이고, 끝 필드는 둘 다 같아야 한다
        assert_eq!(norm(&fields(&built.gate), &built.root), case["fields"], "{name}: 게이트 필드");
        let events: Vec<Value> = built.replay.events.lock().unwrap().iter().map(to_value).collect();
        assert_eq!(norm(&Value::Array(events), &built.root), case["events"], "{name}: 이벤트");
        let mut exec_calls = built.replay.exec_calls.lock().unwrap().clone();
        if case["unordered"] == true {
            exec_calls.sort_by_key(Value::to_string);
        }
        assert_eq!(Value::Array(exec_calls), case["execCalls"], "{name}: 컨테이너 안 명령 호출");
        let mut http_calls = built.replay.http_calls.lock().unwrap().clone();
        if case["unordered"] == true {
            http_calls.sort_by_key(Value::to_string);
        }
        assert_eq!(Value::Array(http_calls), case["httpCalls"], "{name}: 서비스 요청 호출");
        let mut baseline_calls = built.replay.baseline_calls.lock().unwrap().clone();
        if case["unordered"] == true {
            baseline_calls.sort_by_key(Value::to_string);
        }
        assert_eq!(Value::Array(baseline_calls), case["baselineCalls"], "{name}: 변경 전 기준 실행 호출");
        let mut browser_calls = built.replay.browser_calls.lock().unwrap().clone();
        let mut save_calls = built.replay.save_calls.lock().unwrap().clone();
        if case["unordered"] == true {
            browser_calls.sort_by_key(Value::to_string);
            save_calls.sort_by_key(Value::to_string);
        }
        assert_eq!(Value::Array(browser_calls), case["browserCalls"], "{name}: 브라우저 러너 호출");
        assert_eq!(Value::Array(save_calls), case["saveCalls"], "{name}: 스크린샷 저장 호출");
        let mut load_calls = built.replay.load_calls.lock().unwrap().clone();
        if case["unordered"] == true {
            load_calls.sort_by_key(Value::to_string);
        }
        assert_eq!(Value::Array(load_calls), case["loadCalls"], "{name}: 부하 러너 호출");
        count += 1;
    }
    assert_eq!(count, 181, "e2e 사례 수");
}

#[tokio::test]
async fn probe는_TS와_같은_응답과_필드를_낸다() {
    let cases: Vec<Value> = serde_json::from_str(VECTORS).unwrap();
    let mut count = 0;
    for case in cases.iter().filter(|case| case["kind"] == "probe") {
        let name = case["name"].as_str().unwrap();
        let variants: Vec<usize> = if case["abort"] == true { vec![0, 1, 2] } else { vec![0] };
        for variant in variants {
            let built = build(case).await;
            if case["abort"] == true {
                match variant {
                    0 => built.signals.session_stop.cancel(),
                    1 => built.signals.run_cancel.cancel(),
                    _ => built.signals.turn_deadline.cancel(),
                }
            }
            let run = built.host.hook_run();
            let hook = run.hook();
            // `rustFatal`은 모든 요청이, `rustFatalFrom`은 그 번호부터의 요청이 Node와 일부러 다르게 fatal이다
            let fatal_from = if case["rustFatal"] == true { Some(0) } else { case.get("rustFatalFrom").and_then(Value::as_u64).map(|from| from as usize) };
            for (index, probe) in case["probes"].as_array().unwrap().iter().enumerate() {
                let wire = probe["wire"].as_str().unwrap();
                let answer: Value = norm(&serde_json::from_str(&hook(wire.to_owned()).await.unwrap()).unwrap(), &built.root);
                let answer = zero_elapsed(&serde_json::from_str(wire).unwrap(), answer);
                if fatal_from.is_some_and(|from| index >= from) {
                    assert_eq!(answer, json!({ "fatal": true }), "{name}: Rust는 닫아야 한다");
                    assert!(probe["response"].get("ok").is_some() && probe["response"].get("fatal").is_none(), "{name}: TS는 답한다(일부러 다른 자리)");
                } else {
                    assert_eq!(answer, probe["response"], "{name}: #{index} {}", probe["wire"]);
                }
            }
            if fatal_from.is_none() {
                let mut expected = case["fields"].clone();
                expected["lastOutcome"] = Value::Null;
                assert_eq!(norm(&fields(&built.gate), &built.root), expected, "{name}: 게이트 필드");
                let events: Vec<Value> = built.replay.events.lock().unwrap().iter().map(to_value).collect();
                assert_eq!(norm(&Value::Array(events), &built.root), case["events"], "{name}: 이벤트");
                assert_eq!(Value::Array(built.replay.exec_calls.lock().unwrap().clone()), case["execCalls"], "{name}: 컨테이너 안 명령 호출");
                assert_eq!(Value::Array(built.replay.http_calls.lock().unwrap().clone()), case["httpCalls"], "{name}: 서비스 요청 호출");
                assert_eq!(Value::Array(built.replay.baseline_calls.lock().unwrap().clone()), case["baselineCalls"], "{name}: 변경 전 기준 실행 호출");
                assert_eq!(Value::Array(built.replay.browser_calls.lock().unwrap().clone()), case["browserCalls"], "{name}: 브라우저 러너 호출");
                assert_eq!(Value::Array(built.replay.save_calls.lock().unwrap().clone()), case["saveCalls"], "{name}: 스크린샷 저장 호출");
                assert_eq!(Value::Array(built.replay.load_calls.lock().unwrap().clone()), case["loadCalls"], "{name}: 부하 러너 호출");
            }
        }
        count += 1;
    }
    assert_eq!(count, 162, "probe 사례 수");
}

#[test]
fn 기준_스크립트_표시_상한은_TS_상수와_바이트까지_같다() {
    let cases: Vec<Value> = serde_json::from_str(VECTORS).unwrap();
    let pins: Vec<&Value> = cases.iter().filter(|case| case["kind"] == "const").collect();
    assert_eq!(pins.len(), 1, "const 사례는 하나다");
    let pin = pins[0];
    assert_eq!(pin["script"].as_str().unwrap().as_bytes(), BASELINE_SCRIPT.as_bytes(), "BASELINE_SCRIPT");
    assert_eq!(pin["readyMark"].as_str().unwrap(), BASELINE_READY_MARK);
    assert_eq!(pin["maxFiles"].as_u64().unwrap() as usize, MAX_BASELINE_FILES);
    assert_eq!(pin["maxBytes"].as_u64().unwrap() as usize, MAX_BASELINE_BYTES);
}

#[test]
fn 표준_입력_꼴은_TS와_같다() {
    // 입력 꼴은 e2e 사례의 `baselineCalls[].input`이 TS 글과 견준다. 여기서는 그 글의 한 줄 한 줄이 규칙을 따르는지 본다
    let cases: Vec<Value> = serde_json::from_str(VECTORS).unwrap();
    let case = cases.iter().find(|case| case["name"] == "e2e-baseline-before").unwrap();
    let input = case["baselineCalls"][0]["input"].as_str().unwrap();
    let b64 = |text: &str| base64::engine::general_purpose::STANDARD.encode(text);
    assert_eq!(input, format!("W - {} {}\nD - {} \nW x {} {}\n", b64("api/a.py"), b64("print(0)\n"), b64("api/new.py"), b64("api/run.sh"), b64("#!/bin/sh\n")));
}
