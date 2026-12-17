//! 게이트 호스트의 서비스 확인 콜백(H6c-1c, ADR-312): `strayProcesses`·`verifyBegin`과 `verifyBegin`이 만드는 처리기 세트(`loadProject`·`servicesForFiles`·`syncSystemPackages`·`sync`·`restart`·
//! `stats`·`logs`·`egressDenials`·`sleep`·`findSecrets`). 옛 TS는 `packages/agent/src/gate-check.ts`의 `strayProcesses`·`verifyBegin`과 `verify.ts`의 `restartHooks`·`secretHandlers`다.
//!
//! 통과를 정하는 코드(`gate_check`·`verify_io`·`verify_judge`)는 고치지 않는다. 여기는 그 코드가 부르는 콜백에 답한다. docker·프로세스가 필요한 일은 효과 trait(`GateEffects`)에 맡긴다.
//!
//! 호출부별 막는 쪽/여는 쪽(확인을 끝까지 하지 못한 것은 통과가 아니라 실패나 모름이다):
//! - `strayProcesses`: **여는 쪽**(틀리면 모르는 프로세스가 남은 서비스를 그대로 둔다). `unsupported`로는 절대 답하지 않는다. 효과가 실패하면 managed 전부를 다시 띄우게 하고(TS와 같다),
//!   효과를 꽂지 않았으면 fatal이다. 묻지 않은 서비스·겹친 보고·모르는 모양은 fatal이다.
//! - `verifyBegin`: **여는 쪽**(계약 확인이 빠진다). 계약을 선언한 서비스가 있으면 fatal이다(이 엔진은 계약을 비교하지 않는다). 모르는 모양도 fatal이다.
//! - `sync`·`restart`: **막는 쪽**. 효과 오류·취소·`missing`은 값(`ok:false`)이나 fatal이고 통과가 되지 않는다. 효과가 돌려준 시간이 유한한 0 이상이 아니면 fatal이다.
//! - `findSecrets`: **여는 쪽**(빈 답은 "시크릿 없음"). 효과가 답하지 못하면 빈 답이 아니라 fatal이다. 찾기는 원문에서 하고 효과가 돌려준 이름을 가려 내보낸다.
//! - `egressDenials`: 진단일 뿐이다. 판정(`ok`·`platformFailure`)에 닿지 않는다(ADR-299). 빈 목록으로 답한다.
//! - `syncSystemPackages`: **막는 쪽**. 지금 Dockerfile이 선언과 같을 때만 통과하고 쓰지 않는다. 모르면 fatal이다.
//! - `servicesForFiles`: 동기화·재시작 대상을 **좁히는** 칸이다. 코어를 그대로 부르고 모르는 모양은 fatal이다.
//!
//! 같은 값을 읽는 자리: 프로젝트는 `verifyBegin`을 부를 때의 `Gate` 상태에서 읽고(`reviewDeclared`가 갈아 끼운 값을 따른다), `cwd`는 `filesToVerify`·`reviewChecks`와 같은 호스트 옵션 한 곳이다.
//! 파일 목록은 `verifyBegin`이 받은 것을 처리기 세트가 쥐고(요청의 `files`는 읽지 않는다), 플랫폼 실패 재시도의 둘째 `verifyBegin`이 새 세트를 만든다.
//! 세 신호: 효과를 시작하기 전에 이미 섰으면 시작하지 않고, 기다리는 동안에도 겨룬다. 효과가 돌려준 글(오류·로그·명령 줄·이름)은 `redact`를 거쳐 나간다(로그는 가린 뒤 자른다).

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_guard::node_path;
use jangseung_guard::services::{is_compose_file, services_for_files};
use jangseung_guard::spec_load::SPEC_FILE;
use jangseung_guard::system_packages::apply_system_packages;
use jangseung_guard::usage::format_bytes;

use super::reads::{managed_of, text_or_empty};
use super::{hook_error, lock, ok, AbortKind, Core, GateRunError, HookRun, SandboxFailure};

/// b-studio가 만든 Dockerfile의 이름(`GENERATED_DOCKERFILE`, `packages/agent/src/system-packages-sync.ts`)
const GENERATED_DOCKERFILE: &str = "Dockerfile.b-studio";
/// 실패한 재시작에 붙이는 최근 로그 줄 수(`tail: 60`)
const LOG_TAIL: usize = 60;

type Res<T> = Result<T, GateRunError>;

/// 이번 `verifyBegin`이 만든 처리기 세트(TS `verifyChangesSetup`의 `handlers`)
pub(super) struct VerifySet {
    /// 이번 검증이 다루는 파일(요청의 `files`는 읽지 않는다)
    files: Vec<String>,
    /// `verifyBegin`을 부른 때의 프로젝트의 root(TS `loadProject(project.root)`)
    root: String,
    /// `loadProject`가 다시 읽은 선언. 이 세트 안에서만 바뀐다(게이트 상태의 프로젝트는 건드리지 않는다)
    declared: Mutex<Arc<JsValue>>,
}

/// `{ ok: false, error: { message, platform?, aborted? }, ...extra }`
pub(super) fn failed(message: String, platform: bool, aborted: bool, extra: Vec<(&str, Option<JsValue>)>) -> JsValue {
    let error = js_json::object(vec![("message", Some(JsValue::Str(message))), ("platform", platform.then_some(JsValue::Bool(true))), ("aborted", aborted.then_some(JsValue::Bool(true)))]);
    let mut all: Vec<(&str, Option<JsValue>)> = vec![("ok", Some(JsValue::Bool(false))), ("error", Some(error))];
    all.extend(extra);
    js_json::object(all)
}

pub(super) fn strings(items: &[String]) -> JsValue {
    JsValue::Arr(items.iter().map(JsValue::str).collect())
}

fn string_list(value: Option<&JsValue>, what: &str) -> Res<Vec<String>> {
    match value {
        Some(JsValue::Arr(items)) => items.iter().map(|item| item.as_str().map(str::to_owned).ok_or_else(|| hook_error(format!("{what}에 글이 아닌 항목이 있습니다")))).collect(),
        _ => Err(hook_error(format!("{what}가 글 목록이 아닙니다"))),
    }
}

/// `offServices`. 없거나 `null`이면 `None`, 글 목록이면 그 목록, 그 밖은 오류다
pub(super) fn off_services(project: &JsValue) -> Res<Option<Vec<String>>> {
    match project.prop("offServices") {
        None | Some(JsValue::Null) => Ok(None),
        Some(JsValue::Arr(items)) => items.iter().map(|item| item.as_str().map(str::to_owned).ok_or_else(|| hook_error("offServices에 글이 아닌 항목이 있습니다"))).collect::<Res<Vec<_>>>().map(Some),
        Some(_) => Err(hook_error("offServices의 모양을 알 수 없습니다")),
    }
}

pub(super) fn root_of(project: &JsValue) -> Res<String> {
    project.prop("root").and_then(JsValue::as_str).map(str::to_owned).ok_or_else(|| hook_error("프로젝트 값의 root를 읽지 못했습니다"))
}

/// `SpecError.message`: 글 + (항목이 있으면) 줄마다 `  - 항목`
pub(super) fn spec_failure_text(failure: jangseung_guard::spec_load::SpecFailure) -> String {
    let mut text = failure.message;
    if !failure.issues.is_empty() {
        text = format!("{text}\n{}", failure.issues.iter().map(|issue| format!("  - {issue}")).collect::<Vec<_>>().join("\n"));
    }
    text
}

impl Core {
    pub(super) fn redacted(&self, text: &str) -> String {
        self.effects.redact(text)
    }

    /// 효과를 시작하기 전에 이미 선 신호가 있으면 그 신호를, 없으면 효과를 시작해 끝나길 기다리되 서는 신호와 겨룬다. 신호가 이기면 효과 Future는 버려진다(따로 띄우지 않는다)
    pub(super) async fn guarded<T, F: Future<Output = T>>(&self, start: impl FnOnce() -> F) -> Result<T, AbortKind> {
        if let Some(kind) = self.options.signals.aborted() {
            return Err(kind);
        }
        let effect = start();
        tokio::select! {
            biased;
            kind = self.options.signals.wait() => Err(kind),
            value = effect => Ok(value),
        }
    }

    /// 효과의 실패에서 "이어져 있지 않음"은 모델에게 돌려보낼 실패가 아니라 호스트를 잘못 이은 것이므로 `check()`를 닫는다
    pub(super) fn sandbox_failure(&self, failure: SandboxFailure) -> Res<SandboxFailure> {
        if failure.missing {
            return Err(hook_error(failure.message));
        }
        Ok(SandboxFailure { message: self.redacted(&failure.message), ..failure })
    }

    /// `strayProcesses`: 서비스 안에서 b-studio가 모르는 프로세스를 찾는다(TS `gate-check.ts` 173). 응답 `{reports}`나 `{ok:false, error, managed}`
    pub(super) async fn stray_processes(&self) -> Res<JsValue> {
        let project = self.gate.with_state(|state| state.project.clone());
        let managed = managed_of(&project)?;
        let all: Vec<String> = managed.iter().map(|service| service.name.clone()).collect();
        let off = off_services(&project)?;
        let names: Vec<String> = all.iter().filter(|name| !off.as_ref().is_some_and(|off| off.contains(name))).cloned().collect();
        // 취소로 끊겼는지는 여기서 알리고(`aborted`), 던질지는 순서 기계가 정한다. 그 밖의 실패는 managed 전부를 다시 띄우는 쪽으로 읽힌다
        let result = match self.guarded(|| self.effects.stray_processes(names.clone())).await {
            Err(_) => return Ok(failed("취소돼 서비스 안의 프로세스를 확인하지 않았습니다".to_owned(), false, true, vec![("managed", Some(strings(&all)))])),
            Ok(result) => result,
        };
        match result {
            Err(failure) => {
                let failure = self.sandbox_failure(failure)?;
                let aborted = self.options.signals.aborted().is_some();
                Ok(failed(failure.message, failure.platform, aborted, vec![("managed", Some(strings(&all)))]))
            }
            Ok(reports) => {
                let mut seen: Vec<&str> = Vec::new();
                let mut out = Vec::new();
                for report in &reports {
                    // 묻지 않은 서비스나 같은 서비스의 두 보고는 읽을 수 없는 답이다(다시 띄울 서비스를 마음대로 늘리지 않는다)
                    if !names.contains(&report.service) || seen.contains(&report.service.as_str()) {
                        return Err(hook_error(format!("프로세스 확인 보고의 서비스({})가 물은 목록에 없거나 겹칩니다", report.service)));
                    }
                    seen.push(&report.service);
                    match &report.error {
                        Some(error) => out.push(js_json::object(vec![("service", Some(JsValue::str(&report.service))), ("error", Some(JsValue::Str(self.redacted(error))))])),
                        None => {
                            let mut processes = Vec::new();
                            for (pid, command) in &report.processes {
                                if !pid.is_finite() {
                                    return Err(hook_error("프로세스 확인 보고의 pid가 수가 아닙니다"));
                                }
                                processes.push(js_json::object(vec![("pid", Some(JsValue::Num(*pid))), ("command", Some(JsValue::Str(self.redacted(command))))]));
                            }
                            out.push(js_json::object(vec![("service", Some(JsValue::str(&report.service))), ("processes", Some(JsValue::Arr(processes)))]));
                        }
                    }
                }
                Ok(ok(vec![("reports", JsValue::Arr(out))]))
            }
        }
    }

    /// `verifyBegin`: 이번 검증의 입력을 부를 때의 프로젝트로 만들고 처리기 세트를 새로 만든다(TS `verifyChangesSetup`). 응답 `{input}`
    pub(super) fn verify_begin(&self, run: &HookRun, request: &JsValue) -> Res<JsValue> {
        let files = string_list(request.prop("files"), "verifyBegin의 files")?;
        let project = self.gate.with_state(|state| state.project.clone());
        let root = root_of(&project)?;
        let off = off_services(&project)?;
        let Some(JsValue::Arr(entries)) = project.prop("managed") else { return Err(hook_error("프로젝트 값의 managed를 읽지 못했습니다")) };
        let mut managed = Vec::new();
        for entry in entries {
            let JsValue::Arr(pair) = entry else { return Err(hook_error("managed 항목이 [이름, 서비스] 꼴이 아닙니다")) };
            let (Some(JsValue::Str(name)), Some(spec @ JsValue::Obj(_))) = (pair.first(), pair.get(1)) else { return Err(hook_error("managed 항목이 [이름, 서비스] 꼴이 아닙니다")) };
            // 계약 비교는 이 엔진이 하지 않는다. 선언을 알면서 확인을 빼고 통과시키지 않는다
            if spec.prop("contract").is_some_and(JsValue::truthy) {
                return Err(hook_error(format!("서비스 {name}에 계약 선언이 있어 이 엔진은 계약을 확인하지 못합니다")));
            }
            managed.push(js_json::object(vec![("name", Some(JsValue::str(name))), ("hasContract", Some(JsValue::Bool(false)))]));
        }
        let compose_path = text_or_empty(&project, "composePath")?;
        let compose_changed = files.iter().any(|file| is_compose_file(&root, compose_path, &self.options.cwd, file));
        let allow_breaking = self.gate.options().allow_breaking;
        let input = js_json::object(vec![
            ("root", Some(JsValue::Str(root.clone()))),
            ("files", Some(strings(&files))),
            ("offServices", Some(off.as_deref().map_or(JsValue::Null, strings))),
            ("managed", Some(JsValue::Arr(managed))),
            ("specFile", Some(JsValue::str(SPEC_FILE))),
            ("composeChanged", Some(JsValue::Bool(compose_changed))),
            ("hasEnsureInfra", Some(JsValue::Bool(false))),
            ("allowBreaking", Some(JsValue::Bool(allow_breaking))),
        ]);
        *lock(&run.verify) = Some(Arc::new(VerifySet { files, root, declared: Mutex::new(Arc::new(project)) }));
        Ok(ok(vec![("input", input)]))
    }

    /// 처리기 세트가 답하는 op. `verifyBegin` 전에는 세트가 없어 모두 fatal이다
    pub(super) async fn verify_op(&self, run: &HookRun, op: &str, request: &JsValue) -> Res<JsValue> {
        let Some(set) = lock(&run.verify).clone() else { return Err(hook_error(format!("verifyBegin 전에 서비스 확인 콜백({op})이 불렸습니다"))) };
        match op {
            "loadProject" => Ok(match crate::spec_load::load_project(&set.root).await {
                Ok(project) => {
                    *lock(&set.declared) = Arc::new(project);
                    ok(vec![])
                }
                // 스키마에 맞지 않으면 옛 선언으로 계속하고 이유만 알린다
                Err(failure) => failed(spec_failure_text(failure), false, false, vec![]),
            }),
            "servicesForFiles" => {
                let declared = lock(&set.declared).clone();
                let managed = managed_of(&declared)?;
                let (root, compose_path) = (text_or_empty(&declared, "root")?, text_or_empty(&declared, "composePath")?);
                let mapping = services_for_files(&managed, root, compose_path, &self.options.cwd, &set.files);
                let names: Option<Vec<String>> = mapping.services.iter().map(|index| managed.get(*index).map(|service| service.name.clone())).collect();
                let unmatched: Option<Vec<String>> = mapping.unmatched.iter().map(|index| set.files.get(*index).cloned()).collect();
                let (Some(names), Some(unmatched)) = (names, unmatched) else { return Err(hook_error("서비스 몫 계산의 위치가 범위를 벗어났습니다")) };
                Ok(ok(vec![("services", strings(&names)), ("unmatched", strings(&unmatched))]))
            }
            "syncSystemPackages" => {
                let services = string_list(request.prop("services"), "syncSystemPackages의 services")?;
                let declared = lock(&set.declared).clone();
                check_system_packages(&declared, &services).await?;
                Ok(ok(vec![]))
            }
            "sync" => {
                let files = set.files.clone();
                match self.guarded(|| self.effects.sync(files)).await {
                    // 취소는 값으로 알리되 `aborted`는 달지 않는다(TS의 `attempt`와 같다). 이어지는 `throwIfAborted`가 닫는다
                    Err(_) => Ok(failed("취소돼 바뀐 파일의 반영을 확인하지 않았습니다".to_owned(), false, false, vec![])),
                    Ok(Ok(elapsed)) => {
                        if !elapsed.is_finite() || elapsed < 0.0 {
                            return Err(hook_error("반영 확인 시간이 0 이상의 유한한 수가 아닙니다"));
                        }
                        Ok(ok(vec![("elapsedMs", JsValue::Num(elapsed))]))
                    }
                    Ok(Err(failure)) => {
                        let failure = self.sandbox_failure(failure)?;
                        Ok(failed(failure.message, failure.platform, false, vec![]))
                    }
                }
            }
            "restart" => {
                let Some(service) = request.prop("service").and_then(JsValue::as_str).map(str::to_owned) else { return Err(hook_error("restart의 service가 글이 아닙니다")) };
                match self.guarded(|| self.effects.restart(service)).await {
                    Err(_) => Ok(failed("취소돼 서비스를 다시 띄우지 않았습니다".to_owned(), false, true, vec![])),
                    Ok(Ok(())) => Ok(ok(vec![])),
                    Ok(Err(failure)) => {
                        let failure = self.sandbox_failure(failure)?;
                        Ok(failed(failure.message, failure.platform, self.options.signals.aborted().is_some(), vec![]))
                    }
                }
            }
            "stats" => match self.guarded(|| self.effects.stats()).await {
                Err(_) => Ok(failed("취소돼 서비스 사용량을 읽지 않았습니다".to_owned(), false, false, vec![])),
                Ok(Ok(usages)) => {
                    let entries = usages
                        .iter()
                        .map(|usage| {
                            // `memoryLimitBytes ? ` (${formatBytes(…)})` : ''`
                            let limit = match usage.memory_limit_bytes {
                                Some(bytes) if bytes != 0.0 && !bytes.is_nan() => format!(" ({})", format_bytes(Some(bytes))),
                                _ => String::new(),
                            };
                            js_json::object(vec![("service", Some(JsValue::str(&usage.service))), ("oomKilled", Some(JsValue::Bool(usage.oom_killed))), ("limit", Some(JsValue::Str(limit)))])
                        })
                        .collect();
                    Ok(ok(vec![("entries", JsValue::Arr(entries))]))
                }
                Ok(Err(failure)) => {
                    let failure = self.sandbox_failure(failure)?;
                    Ok(failed(failure.message, failure.platform, false, vec![]))
                }
            },
            "logs" => {
                let Some(service) = request.prop("service").and_then(JsValue::as_str).map(str::to_owned) else { return Err(hook_error("logs의 service가 글이 아닙니다")) };
                let logs = match self.guarded(|| self.effects.logs(service)).await {
                    Err(_) => return Ok(failed("취소돼 서비스 로그를 읽지 않았습니다".to_owned(), false, false, vec![("lines", Some(JsValue::Arr(Vec::new())))])),
                    Ok(logs) => logs,
                };
                // 가린 뒤 자른다(자른 뒤에 가리면 잘린 값이 가림 대상과 일치하지 않아 남는다)
                let redacted: Vec<String> = logs.lines.iter().map(|line| self.redacted(line)).collect();
                let from = redacted.len().saturating_sub(LOG_TAIL);
                let lines = strings(&redacted[from..]);
                match logs.failure {
                    None => Ok(ok(vec![("lines", lines)])),
                    Some(failure) => {
                        let failure = self.sandbox_failure(failure)?;
                        Ok(failed(failure.message, failure.platform, false, vec![("lines", Some(lines))]))
                    }
                }
            }
            // 막힌 접속 진단은 비워 둔다. 판정에 닿지 않는다(모듈 머리말)
            "egressDenials" => Ok(ok(vec![("denials", JsValue::Arr(Vec::new()))])),
            "sleep" => {
                let ms = match request.prop("ms") {
                    Some(JsValue::Num(n)) if n.is_finite() && *n >= 0.0 && *n <= 3_600_000.0 => *n,
                    _ => return Err(hook_error("sleep의 ms가 0 이상 한 시간 이하의 수가 아닙니다")),
                };
                match self.guarded(|| tokio::time::sleep(Duration::from_secs_f64(ms / 1000.0))).await {
                    Err(kind) => Err(GateRunError::Aborted(kind)),
                    Ok(()) => Ok(ok(vec![])),
                }
            }
            "findSecrets" => {
                let Some(JsValue::Str(content)) = request.prop("content") else { return Err(hook_error("findSecrets의 content가 글이 아닙니다")) };
                // 찾기는 원문에서 한다. 효과가 시크릿을 쥐는지 모르면 빈 답이 아니라 fatal이다. 취소되면 찾지 않은 것이다(통과가 아니다)
                match self.guarded(|| self.effects.find_secrets(content)).await {
                    Err(kind) => Err(GateRunError::Aborted(kind)),
                    Ok(Ok(found)) => Ok(ok(vec![("secrets", JsValue::Arr(found.iter().map(|name| JsValue::Str(self.redacted(name))).collect()))])),
                    Ok(Err(failure)) => Err(hook_error(failure.message)),
                }
            }
            other => Err(hook_error(format!("이 엔진이 구현하지 않은 서비스 확인 콜백입니다: {other}"))),
        }
    }
}

/// `syncSystemPackages`: 다시 띄울 서비스의 생성 Dockerfile이 지금 선언과 이미 같은지 본다. 같지 않으면 쓰지 않고 오류다(이 엔진은 Dockerfile을 고쳐 쓰지 않는다, ADR-299)
async fn check_system_packages(declared: &JsValue, services: &[String]) -> Res<()> {
    let root = root_of(declared)?;
    let Some(JsValue::Arr(managed)) = declared.prop("managed") else { return Err(hook_error("프로젝트 값의 managed를 읽지 못했습니다")) };
    for entry in managed {
        let JsValue::Arr(pair) = entry else { return Err(hook_error("managed 항목이 [이름, 서비스] 꼴이 아닙니다")) };
        let (Some(JsValue::Str(name)), Some(spec)) = (pair.first(), pair.get(1)) else { return Err(hook_error("managed 항목이 [이름, 서비스] 꼴이 아닙니다")) };
        if !services.iter().any(|wanted| wanted == name) {
            continue;
        }
        let Some(JsValue::Str(path)) = spec.prop("path") else { return Err(hook_error(format!("서비스 {name}의 path를 읽지 못했습니다"))) };
        let packages: Vec<String> = match spec.prop("systemPackages") {
            None | Some(JsValue::Null) => Vec::new(),
            Some(JsValue::Arr(items)) => items.iter().map(|item| item.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>().ok_or_else(|| hook_error(format!("서비스 {name}의 systemPackages 항목이 글이 아닙니다")))?,
            Some(_) => return Err(hook_error(format!("서비스 {name}의 systemPackages가 배열이 아닙니다"))),
        };
        let relative = if path == "." { GENERATED_DOCKERFILE.to_owned() } else { format!("{path}/{GENERATED_DOCKERFILE}") };
        let file = node_path::join(&[&root, &relative]);
        let current = match tokio::fs::read(&file).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            // b-studio가 만든 Dockerfile이 아니면 건드리지 않는다
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(hook_error(format!("{relative}를 읽지 못해 systemPackages를 맞출 수 있는지 알 수 없습니다: {error}"))),
        };
        let next = apply_system_packages(&current, &packages).map_err(|reason| hook_error(format!("{relative}에 systemPackages를 적용하지 못했습니다: {reason}")))?;
        if next != current {
            return Err(hook_error(format!("{relative}가 studio.yaml의 systemPackages 선언과 달라 맞춰야 하지만, 이 엔진은 Dockerfile을 고쳐 쓰지 않아 서비스 {name}를 다시 띄우지 않았습니다")));
        }
    }
    Ok(())
}
