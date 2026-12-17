//! 게이트 호스트의 서비스 확인 콜백(H6c-1c, ADR-312)의 단위·경계 시험. TS와 견주는 차등 시험은 `tests/gate_host_vectors.rs`다.
//! 훅에 요청을 직접 넣거나(`ask`) 호스트의 `check()`를 끝까지 돌려 응답·게이트 상태·효과 호출을 본다. 임시 폴더만 쓴다. docker·git·모델·네트워크를 쓰지 않는다.
//! 효과(`Fx`)는 대본대로 답하는 가짜다. 효과를 꽂지 않은 기본 구현은 `Bare`가 시험한다.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};

use crate::gate_host::{AbortKind, GateEffects, GateHost, GateHostOptions, GateOutcome, GateRunError, GateSignals, SandboxFailure, SandboxFuture, ServiceLogs, ServiceUsage};
use crate::gate_state::{Gate, GateOptions, Outcome};
use crate::readiness_io::StrayReport;
use crate::workspace_state::Workspace;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 대본대로 답하는 가짜 샌드박스. 부른 기록을 남긴다
struct Fx {
    redact_word: &'static str,
    events: Mutex<Vec<JsValue>>,
    stray: Mutex<Result<Vec<StrayReport>, SandboxFailure>>,
    stray_calls: Mutex<Vec<Vec<String>>>,
    sync: Mutex<Result<f64, SandboxFailure>>,
    sync_calls: Mutex<Vec<Vec<String>>>,
    /// 서비스별 재시작 실패. 없으면 성공이다
    restarts: Mutex<HashMap<String, SandboxFailure>>,
    restart_calls: Mutex<Vec<String>>,
    stats: Mutex<Result<Vec<ServiceUsage>, SandboxFailure>>,
    logs: Mutex<HashMap<String, ServiceLogs>>,
    secrets: Mutex<Result<Vec<String>, SandboxFailure>>,
    secret_calls: Mutex<Vec<String>>,
    /// 참이면 `sync`·`restart`·`stray_processes`가 끝나지 않는다
    hang: AtomicBool,
    panic_restart: AtomicBool,
    /// 이 서비스의 재시작만 끝나지 않는다
    hang_service: Mutex<Option<String>>,
}

impl Fx {
    fn new() -> Self {
        Self {
            redact_word: "SECRET",
            events: Mutex::new(Vec::new()),
            stray: Mutex::new(Ok(Vec::new())),
            stray_calls: Mutex::new(Vec::new()),
            sync: Mutex::new(Ok(12.0)),
            sync_calls: Mutex::new(Vec::new()),
            restarts: Mutex::new(HashMap::new()),
            restart_calls: Mutex::new(Vec::new()),
            stats: Mutex::new(Ok(Vec::new())),
            logs: Mutex::new(HashMap::new()),
            secrets: Mutex::new(Ok(Vec::new())),
            secret_calls: Mutex::new(Vec::new()),
            hang: AtomicBool::new(false),
            panic_restart: AtomicBool::new(false),
            hang_service: Mutex::new(None),
        }
    }
}

impl GateEffects for Fx {
    fn emit(&self, event: &JsValue) -> Result<(), String> {
        lock(&self.events).push(event.clone());
        Ok(())
    }
    fn redact(&self, text: &str) -> String {
        text.replace(self.redact_word, "***")
    }
    fn stray_processes(&self, services: Vec<String>) -> SandboxFuture<Vec<StrayReport>> {
        lock(&self.stray_calls).push(services);
        let result = lock(&self.stray).clone();
        let hang = self.hang.load(Ordering::SeqCst);
        Box::pin(async move {
            if hang {
                std::future::pending::<()>().await;
            }
            result
        })
    }
    fn sync(&self, files: Vec<String>) -> SandboxFuture<f64> {
        lock(&self.sync_calls).push(files);
        let result = lock(&self.sync).clone();
        let hang = self.hang.load(Ordering::SeqCst);
        Box::pin(async move {
            if hang {
                std::future::pending::<()>().await;
            }
            result
        })
    }
    fn restart(&self, service: String) -> SandboxFuture<()> {
        if self.panic_restart.load(Ordering::SeqCst) {
            panic!("restart 패닉");
        }
        lock(&self.restart_calls).push(service.clone());
        let failure = lock(&self.restarts).get(&service).cloned();
        let hang = self.hang.load(Ordering::SeqCst) || lock(&self.hang_service).as_deref() == Some(service.as_str());
        Box::pin(async move {
            if hang {
                std::future::pending::<()>().await;
            }
            match failure {
                Some(failure) => Err(failure),
                None => Ok(()),
            }
        })
    }
    fn stats(&self) -> SandboxFuture<Vec<ServiceUsage>> {
        let result = lock(&self.stats).clone();
        Box::pin(async move { result })
    }
    fn logs(&self, service: String) -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceLogs> + Send>> {
        let logs = lock(&self.logs).get(&service).cloned().unwrap_or(ServiceLogs { lines: Vec::new(), failure: None });
        Box::pin(async move { logs })
    }
    fn test_changes(&self) -> crate::gate_host::EffectFuture<Vec<jangseung_guard::test_weakening::Change>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn find_secrets(&self, content: &str) -> crate::gate_host::SandboxFuture<Vec<String>> {
        lock(&self.secret_calls).push(content.to_owned());
        let result = lock(&self.secrets).clone();
        Box::pin(async move { result })
    }
}

/// 효과를 하나도 꽂지 않은 호스트(기본 구현만 쓴다)
struct Bare;

impl GateEffects for Bare {
    fn emit(&self, _event: &JsValue) -> Result<(), String> {
        Ok(())
    }
    fn redact(&self, text: &str) -> String {
        text.to_owned()
    }
}

struct W {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    gate: Arc<Gate>,
    fx: Arc<Fx>,
    host: GateHost,
    signals: GateSignals,
}

const API_WEB: &str = r#"[["api",{"path":"api","template":"fastapi"}],["web",{"path":"web","template":"nextjs","includes":["shared"]}]]"#;

#[derive(Clone, Copy)]
struct Setup<'a> {
    spec: &'a str,
    managed: &'a str,
    /// 프로젝트 값에 더할 필드(`"offServices":["web"]` 꼴)
    extra: &'a str,
    light: bool,
    recheck: bool,
    allow_breaking: bool,
}

impl Default for Setup<'_> {
    fn default() -> Self {
        Self { spec: "{}", managed: API_WEB, extra: "", light: false, recheck: false, allow_breaking: false }
    }
}

fn parse(text: &str) -> JsValue {
    js_json::parse_native(text).unwrap()
}

async fn world(setup: Setup<'_>) -> W {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let extra = if setup.extra.is_empty() { String::new() } else { format!(",{}", setup.extra) };
    let project = parse(&format!(
        r#"{{"root":{:?},"composePath":"compose.yaml","spec":{},"managed":{}{extra}}}"#,
        root.to_string_lossy(),
        setup.spec,
        setup.managed
    ));
    let workspace = Arc::new(Workspace::new(&root));
    let gate = Arc::new(Gate::create(GateOptions { project, workspace, allow_breaking: setup.allow_breaking, max_verify_attempts: 3, allow_check_changes: false, light: setup.light, recheck: setup.recheck }).await.unwrap());
    let fx = Arc::new(Fx::new());
    let signals = GateSignals::default();
    let options = GateHostOptions { retry_delay_ms: 1.0, signals: signals.clone(), cwd: root.to_string_lossy().into_owned(), ..GateHostOptions::default() };
    let host = GateHost::new(gate.clone(), fx.clone(), options);
    W { _tmp: tmp, root, gate, fx, host, signals }
}

fn track(w: &W, files: &[&str]) {
    let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
    w.gate.workspace().track_external_changes(&files).unwrap();
}

fn write(w: &W, file: &str, text: &str) {
    let path = w.root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

async fn ask(run: &Arc<crate::gate_host::HookRun>, request: &str) -> JsValue {
    parse(&run.hook()(request.to_owned()).await.expect("훅은 항상 응답한다"))
}

fn is_fatal(value: &JsValue) -> bool {
    matches!(value.prop("fatal"), Some(JsValue::Bool(true)))
}

fn is_ok(value: &JsValue) -> bool {
    matches!(value.prop("ok"), Some(JsValue::Bool(true)))
}

fn text_of(value: Option<&JsValue>) -> String {
    value.and_then(JsValue::as_str).unwrap_or("<없음>").to_owned()
}

/// 새 훅 실행에서 `verifyBegin`을 부른 상태로 돌려준다
async fn begun(w: &W, files: &str) -> Arc<crate::gate_host::HookRun> {
    let run = w.host.hook_run();
    let answer = ask(&run, &format!(r#"{{"op":"verifyBegin","files":{files}}}"#)).await;
    assert!(is_ok(&answer), "{answer:?}");
    run
}

fn each_signal() -> [(AbortKind, fn(&GateSignals)); 3] {
    [
        (AbortKind::SessionStop, |s| s.session_stop.cancel()),
        (AbortKind::RunCancel, |s| s.run_cancel.cancel()),
        (AbortKind::TurnDeadline, |s| s.turn_deadline.cancel()),
    ]
}

// ── verifyBegin ─────────────────────────────────────────────────────────

#[tokio::test]
async fn verifyBegin은_이번_검증의_입력을_부를_때의_프로젝트로_만든다() {
    let w = world(Setup { extra: r#""offServices":["web"]"#, ..Setup::default() }).await;
    let run = w.host.hook_run();
    let answer = ask(&run, r#"{"op":"verifyBegin","files":["api/a.py","compose.yaml"]}"#).await;
    let input = answer.prop("input").expect("input");
    assert_eq!(input.prop("root").and_then(JsValue::as_str), Some(w.root.to_string_lossy().as_ref()));
    assert_eq!(js_json::to_native(input.prop("files").unwrap()), r#"["api/a.py","compose.yaml"]"#);
    assert_eq!(js_json::to_native(input.prop("offServices").unwrap()), r#"["web"]"#);
    assert_eq!(js_json::to_native(input.prop("managed").unwrap()), r#"[{"name":"api","hasContract":false},{"name":"web","hasContract":false}]"#);
    assert_eq!(input.prop("specFile").and_then(JsValue::as_str), Some("studio.yaml"));
    assert_eq!(input.prop("composeChanged"), Some(&JsValue::Bool(true)), "compose 파일은 호스트 옵션의 cwd로 읽는다");
    assert_eq!(input.prop("hasEnsureInfra"), Some(&JsValue::Bool(false)));
    assert_eq!(input.prop("allowBreaking"), Some(&JsValue::Bool(false)));
    // 꺼 둔 서비스가 없으면 null이다
    let w2 = world(Setup::default()).await;
    let answer = ask(&w2.host.hook_run(), r#"{"op":"verifyBegin","files":["api/a.py"]}"#).await;
    assert_eq!(answer.prop("input").and_then(|input| input.prop("offServices")), Some(&JsValue::Null));
    assert_eq!(answer.prop("input").and_then(|input| input.prop("composeChanged")), Some(&JsValue::Bool(false)));
    // 다른 cwd에서는 같은 파일이 compose 파일이 아니다(서비스 대응과 같은 `cwd` 한 곳)
    let host = GateHost::new(w.gate.clone(), w.fx.clone(), GateHostOptions { cwd: "/".to_owned(), ..GateHostOptions::default() });
    let answer = ask(&host.hook_run(), r#"{"op":"verifyBegin","files":["compose.yaml"]}"#).await;
    assert_eq!(answer.prop("input").and_then(|input| input.prop("composeChanged")), Some(&JsValue::Bool(false)));
}

#[tokio::test]
async fn verifyBegin은_호환이_깨지는_변경_허용을_게이트_옵션_그대로_넘긴다() {
    // 허용을 켠 게이트만 true다. 켜지 않은 게이트(위 시험)는 false이므로 두 값이 모두 옵션에서 온다
    let w = world(Setup { allow_breaking: true, ..Setup::default() }).await;
    let answer = ask(&w.host.hook_run(), r#"{"op":"verifyBegin","files":["api/a.py"]}"#).await;
    assert_eq!(answer.prop("input").and_then(|input| input.prop("allowBreaking")), Some(&JsValue::Bool(true)));
}

#[tokio::test]
async fn verifyBegin은_계약을_선언한_서비스와_모르는_모양을_닫는다() {
    // 계약 비교는 이 엔진이 하지 않는다: 확인을 빠뜨리고 통과시키지 않는다
    let w = world(Setup::default()).await;
    w.gate.with_state(|state| state.project = parse(r#"{"root":"/x","spec":{},"managed":[["api",{"path":"api","contract":{"extract":"/d"}}]]}"#));
    let run = w.host.hook_run();
    assert!(is_fatal(&ask(&run, r#"{"op":"verifyBegin","files":["a"]}"#).await));
    assert!(matches!(run.first_error(), Some(GateRunError::Hook(m)) if m.contains("계약")));
    let w = world(Setup::default()).await;
    for request in [
        r#"{"op":"verifyBegin"}"#,
        r#"{"op":"verifyBegin","files":"a"}"#,
        r#"{"op":"verifyBegin","files":[1]}"#,
        r#"{"op":"verifyBegin","files":{}}"#,
    ] {
        assert!(is_fatal(&ask(&w.host.hook_run(), request).await), "{request}");
    }
    for project in [
        r#"{"spec":{},"managed":[]}"#,
        r#"{"root":"/x","spec":{},"managed":{}}"#,
        r#"{"root":"/x","spec":{},"managed":[5]}"#,
        r#"{"root":"/x","spec":{},"managed":[],"offServices":"web"}"#,
        r#"{"root":"/x","spec":{},"managed":[],"offServices":[1]}"#,
        r#"{"root":"/x","spec":{},"managed":[],"composePath":5}"#,
    ] {
        w.gate.with_state(|state| state.project = parse(project));
        assert!(is_fatal(&ask(&w.host.hook_run(), r#"{"op":"verifyBegin","files":["a"]}"#).await), "{project}");
    }
}

#[tokio::test]
async fn 처리기는_verifyBegin_전에는_모두_fatal이고_verifyBegin마다_새_파일_목록을_쥔다() {
    let w = world(Setup::default()).await;
    let run = w.host.hook_run();
    for request in [
        r#"{"op":"loadProject"}"#,
        r#"{"op":"servicesForFiles"}"#,
        r#"{"op":"syncSystemPackages","services":[]}"#,
        r#"{"op":"sync"}"#,
        r#"{"op":"restart","service":"api"}"#,
        r#"{"op":"stats"}"#,
        r#"{"op":"logs","service":"api"}"#,
        r#"{"op":"egressDenials","sinceMs":1}"#,
        r#"{"op":"sleep","ms":1}"#,
        r#"{"op":"findSecrets","content":"x"}"#,
    ] {
        assert!(is_fatal(&ask(&run, request).await), "{request}: 처리기 세트 없이 답했다");
    }
    assert!(lock(&w.fx.sync_calls).is_empty() && lock(&w.fx.restart_calls).is_empty());
    // verifyBegin이 파일 목록을 갈아 끼운다(플랫폼 실패 재시도의 둘째 실행도 새 목록이다)
    let run = w.host.hook_run();
    ask(&run, r#"{"op":"verifyBegin","files":["api/a.py"]}"#).await;
    assert!(is_ok(&ask(&run, r#"{"op":"sync"}"#).await));
    ask(&run, r#"{"op":"verifyBegin","files":["web/b.ts","web/c.ts"]}"#).await;
    assert!(is_ok(&ask(&run, r#"{"op":"sync","files":["요청의_파일은_쓰지_않는다"]}"#).await));
    assert_eq!(*lock(&w.fx.sync_calls), vec![vec!["api/a.py".to_owned()], vec!["web/b.ts".to_owned(), "web/c.ts".to_owned()]]);
    // 다른 훅 실행(다른 check)은 앞 실행의 세트를 쥐지 않는다
    let other = w.host.hook_run();
    assert!(is_fatal(&ask(&other, r#"{"op":"sync"}"#).await));
}

#[tokio::test]
async fn 구현하지_않는_계약_부가_서비스_콜백은_verifyBegin_뒤에도_fatal이다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py"]"#).await;
    for request in [r#"{"op":"composeInfo"}"#, r#"{"op":"ensureInfra","addons":["db"]}"#, r#"{"op":"contract","service":"api"}"#, r#"{"op":"declaredExec"}"#] {
        assert!(is_fatal(&ask(&run, request).await), "{request}");
    }
}

// ── 서비스 몫·프로젝트 다시 읽기 ─────────────────────────────────────────

#[tokio::test]
async fn servicesForFiles는_파일을_서비스와_몫이_없는_파일로_가른다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py","shared/s.ts","README.md"]"#).await;
    let answer = ask(&run, r#"{"op":"servicesForFiles"}"#).await;
    assert_eq!(js_json::to_native(&answer), r#"{"ok":true,"services":["api","web"],"unmatched":["README.md"]}"#);
    // studio.yaml과 compose 파일은 모든 서비스에 속한다
    let run = begun(&w, r#"["compose.yaml"]"#).await;
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"servicesForFiles"}"#).await), r#"{"ok":true,"services":["api","web"],"unmatched":[]}"#);
    // 같은 cwd를 쓰므로 다른 cwd에서는 compose 파일이 아니다
    let host = GateHost::new(w.gate.clone(), w.fx.clone(), GateHostOptions { cwd: "/".to_owned(), ..GateHostOptions::default() });
    let run = host.hook_run();
    ask(&run, r#"{"op":"verifyBegin","files":["compose.yaml"]}"#).await;
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"servicesForFiles"}"#).await), r#"{"ok":true,"services":[],"unmatched":["compose.yaml"]}"#);
}

const YAML: &str = "version: 1\nname: demo\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";

#[tokio::test]
async fn loadProject는_처리기의_선언만_갈아_끼우고_게이트_상태의_프로젝트는_건드리지_않는다() {
    let w = world(Setup::default()).await;
    write(&w, "compose.yaml", "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n");
    write(&w, "studio.yaml", YAML);
    let run = begun(&w, r#"["app/x.ts","api/a.py"]"#).await;
    // 다시 읽기 전에는 세션 시작 때의 선언(api·web)이다
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"servicesForFiles"}"#).await), r#"{"ok":true,"services":["api"],"unmatched":["app/x.ts"]}"#);
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"loadProject"}"#).await), r#"{"ok":true}"#);
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"servicesForFiles"}"#).await), r#"{"ok":true,"services":["app"],"unmatched":["api/a.py"]}"#);
    let state_names = w.gate.with_state(|state| js_json::to_native(state.project.prop("managed").unwrap()));
    assert!(state_names.contains("\"api\"") && !state_names.contains("\"app\""), "{state_names}");
    // 다음 verifyBegin은 다시 게이트 상태의 프로젝트에서 시작한다
    let run = begun(&w, r#"["app/x.ts"]"#).await;
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"servicesForFiles"}"#).await), r#"{"ok":true,"services":[],"unmatched":["app/x.ts"]}"#);
}

#[tokio::test]
async fn loadProject가_실패하면_옛_선언으로_계속하고_이유를_돌려준다() {
    let w = world(Setup::default()).await;
    write(&w, "studio.yaml", "version: 1\nname: demo\nservices: 5\n");
    let run = begun(&w, r#"["api/a.py"]"#).await;
    let answer = ask(&run, r#"{"op":"loadProject"}"#).await;
    assert_eq!(answer.prop("ok"), Some(&JsValue::Bool(false)));
    assert!(!text_of(answer.prop("error").and_then(|error| error.prop("message"))).is_empty());
    assert!(!is_fatal(&answer));
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"servicesForFiles"}"#).await), r#"{"ok":true,"services":["api"],"unmatched":[]}"#);
    // 파일이 없을 때도 같다
    fs::remove_file(w.root.join("studio.yaml")).unwrap();
    assert_eq!(ask(&run, r#"{"op":"loadProject"}"#).await.prop("ok"), Some(&JsValue::Bool(false)));
}

#[tokio::test]
async fn syncSystemPackages는_생성_Dockerfile이_선언과_같을_때만_통과한다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py"]"#).await;
    // 생성 Dockerfile이 없으면 건드리지 않는다
    assert!(is_ok(&ask(&run, r#"{"op":"syncSystemPackages","services":["api","web"]}"#).await));
    // 선언이 없고 파일이 선언과 같으면(적용해도 그대로) 통과한다
    write(&w, "api/Dockerfile.b-studio", "FROM python:3.12\nCOPY . .\n");
    assert!(is_ok(&ask(&run, r#"{"op":"syncSystemPackages","services":["api"]}"#).await));
    // 다시 띄우지 않는 서비스의 파일은 읽지 않는다
    write(&w, "web/Dockerfile.b-studio", "FROM node:20\n");
    assert!(is_ok(&ask(&run, r#"{"op":"syncSystemPackages","services":["api"]}"#).await));
    // 선언한 패키지가 파일에 아직 없으면 고쳐 써야 하지만 쓰지 않으므로 닫는다
    let w = world(Setup { managed: r#"[["api",{"path":"api","template":"fastapi","systemPackages":["ffmpeg"]}]]"#, ..Setup::default() }).await;
    write(&w, "api/Dockerfile.b-studio", "FROM python:3.12\nCOPY . .\n");
    let run = begun(&w, r#"["api/a.py"]"#).await;
    let before = fs::read_to_string(w.root.join("api/Dockerfile.b-studio")).unwrap();
    assert!(is_fatal(&ask(&run, r#"{"op":"syncSystemPackages","services":["api"]}"#).await));
    assert_eq!(fs::read_to_string(w.root.join("api/Dockerfile.b-studio")).unwrap(), before, "Dockerfile을 고쳐 썼다");
    for bad in [r#"{"op":"syncSystemPackages"}"#, r#"{"op":"syncSystemPackages","services":"api"}"#, r#"{"op":"syncSystemPackages","services":[1]}"#] {
        assert!(is_fatal(&ask(&run, bad).await), "{bad}");
    }
}

// ── sync·restart·stats·logs ─────────────────────────────────────────────

#[tokio::test]
async fn sync는_만들_때의_파일로_확인하고_실패는_값으로_돌려준다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py"]"#).await;
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"sync"}"#).await), r#"{"ok":true,"elapsedMs":12}"#);
    *lock(&w.fx.sync) = Err(SandboxFailure::platform("도커 SECRET 끊김"));
    let answer = ask(&run, r#"{"op":"sync"}"#).await;
    assert_eq!(js_json::to_native(&answer), r#"{"ok":false,"error":{"message":"도커 *** 끊김","platform":true}}"#, "오류 글은 가린다");
    *lock(&w.fx.sync) = Err(SandboxFailure::new("반영 안 됨"));
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"sync"}"#).await), r#"{"ok":false,"error":{"message":"반영 안 됨"}}"#);
    for bad in [f64::NAN, -1.0, f64::INFINITY] {
        *lock(&w.fx.sync) = Ok(bad);
        assert!(is_fatal(&ask(&run, r#"{"op":"sync"}"#).await), "{bad}: 시간이 아닌 값을 통과시켰다");
    }
}

#[tokio::test]
async fn restart는_성공과_실패를_값으로_돌려주고_취소는_aborted로_알린다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py"]"#).await;
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"restart","service":"api"}"#).await), r#"{"ok":true}"#);
    lock(&w.fx.restarts).insert("web".to_owned(), SandboxFailure::platform("준비 안 됨 SECRET"));
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"restart","service":"web"}"#).await), r#"{"ok":false,"error":{"message":"준비 안 됨 ***","platform":true}}"#);
    assert_eq!(*lock(&w.fx.restart_calls), vec!["api".to_owned(), "web".to_owned()]);
    for bad in [r#"{"op":"restart"}"#, r#"{"op":"restart","service":1}"#] {
        assert!(is_fatal(&ask(&run, bad).await), "{bad}");
    }
}

#[tokio::test]
async fn 이미_선_신호가_있으면_효과를_시작하지_않는다() {
    for (kind, fire) in each_signal() {
        let w = world(Setup::default()).await;
        let run = begun(&w, r#"["api/a.py"]"#).await;
        fire(&w.signals);
        let restart = ask(&run, r#"{"op":"restart","service":"api"}"#).await;
        assert_eq!(restart.prop("ok"), Some(&JsValue::Bool(false)), "{kind:?}");
        assert_eq!(restart.prop("error").and_then(|error| error.prop("aborted")), Some(&JsValue::Bool(true)), "{kind:?}: 취소 표지가 없다");
        let sync = ask(&run, r#"{"op":"sync"}"#).await;
        assert_eq!(sync.prop("ok"), Some(&JsValue::Bool(false)), "{kind:?}");
        assert_eq!(sync.prop("error").and_then(|error| error.prop("aborted")), None, "sync는 취소 표지를 달지 않는다(TS와 같다)");
        let stray = ask(&run, r#"{"op":"strayProcesses"}"#).await;
        assert_eq!(stray.prop("ok"), Some(&JsValue::Bool(false)), "{kind:?}");
        assert_eq!(stray.prop("error").and_then(|error| error.prop("aborted")), Some(&JsValue::Bool(true)));
        assert!(lock(&w.fx.restart_calls).is_empty() && lock(&w.fx.sync_calls).is_empty() && lock(&w.fx.stray_calls).is_empty(), "{kind:?}: 이미 취소됐는데 효과를 시작했다");
    }
}

#[tokio::test]
async fn 기다리는_동안_서는_신호는_세_신호_각각으로_효과를_끊는다() {
    for (kind, fire) in each_signal() {
        for op in ["restart", "sync", "strayProcesses"] {
            let w = world(Setup::default()).await;
            w.fx.hang.store(true, Ordering::SeqCst);
            let run = begun(&w, r#"["api/a.py"]"#).await;
            let request = match op {
                "restart" => r#"{"op":"restart","service":"api"}"#,
                "sync" => r#"{"op":"sync"}"#,
                _ => r#"{"op":"strayProcesses"}"#,
            };
            let task = tokio::spawn({
                let run = run.clone();
                async move { ask(&run, request).await }
            });
            tokio::time::sleep(Duration::from_millis(30)).await;
            fire(&w.signals);
            let answer = tokio::time::timeout(Duration::from_secs(5), task).await.unwrap_or_else(|_| panic!("{kind:?} {op}: 신호가 효과를 끊지 못했다")).unwrap();
            assert_eq!(answer.prop("ok"), Some(&JsValue::Bool(false)), "{kind:?} {op}");
            let aborted = answer.prop("error").and_then(|error| error.prop("aborted")) == Some(&JsValue::Bool(true));
            assert_eq!(aborted, op != "sync", "{kind:?} {op}");
        }
    }
}

#[tokio::test]
async fn sleep은_세_신호로_끊기고_모르는_시간은_거절한다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py"]"#).await;
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"sleep","ms":1}"#).await), r#"{"ok":true}"#);
    for bad in [r#"{"op":"sleep"}"#, r#"{"op":"sleep","ms":-1}"#, r#"{"op":"sleep","ms":"1"}"#, r#"{"op":"sleep","ms":99999999999}"#] {
        assert!(is_fatal(&ask(&run, bad).await), "{bad}");
    }
    for (kind, fire) in each_signal() {
        let w = world(Setup::default()).await;
        let run = begun(&w, r#"["api/a.py"]"#).await;
        let task = tokio::spawn({
            let run = run.clone();
            async move { ask(&run, r#"{"op":"sleep","ms":60000}"#).await }
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        fire(&w.signals);
        let answer = tokio::time::timeout(Duration::from_secs(5), task).await.expect("잠이 끊기지 않았다").unwrap();
        assert!(is_fatal(&answer), "{kind:?}");
        assert_eq!(run.first_error(), Some(GateRunError::Aborted(kind)));
        let again = begun(&w, r#"["a"]"#).await;
        assert!(is_fatal(&ask(&again, r#"{"op":"sleep","ms":60000}"#).await), "이미 선 신호는 자기 전에 닫는다");
    }
}

#[tokio::test]
async fn stats는_사용량을_옮기고_한도_글을_만들며_실패는_값이다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py"]"#).await;
    *lock(&w.fx.stats) = Ok(vec![
        ServiceUsage { service: "api".to_owned(), oom_killed: true, memory_limit_bytes: Some(536_870_912.0) },
        ServiceUsage { service: "web".to_owned(), oom_killed: false, memory_limit_bytes: None },
        ServiceUsage { service: "db".to_owned(), oom_killed: false, memory_limit_bytes: Some(0.0) },
    ]);
    let answer = ask(&run, r#"{"op":"stats"}"#).await;
    assert_eq!(
        js_json::to_native(&answer),
        r#"{"ok":true,"entries":[{"service":"api","oomKilled":true,"limit":" (512MiB)"},{"service":"web","oomKilled":false,"limit":""},{"service":"db","oomKilled":false,"limit":""}]}"#
    );
    *lock(&w.fx.stats) = Err(SandboxFailure::new("통계 SECRET 실패"));
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"stats"}"#).await), r#"{"ok":false,"error":{"message":"통계 *** 실패"}}"#);
}

#[tokio::test]
async fn logs는_가린_뒤_마지막_60줄만_돌려주고_실패해도_모은_줄을_준다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py"]"#).await;
    let lines: Vec<String> = (0..100).map(|n| if n == 99 { "끝 SECRET 줄".to_owned() } else { format!("줄 {n}") }).collect();
    lock(&w.fx.logs).insert("api".to_owned(), ServiceLogs { lines, failure: None });
    let answer = ask(&run, r#"{"op":"logs","service":"api"}"#).await;
    let JsValue::Arr(got) = answer.prop("lines").unwrap() else { panic!() };
    assert_eq!(got.len(), 60);
    assert_eq!(got.first().and_then(JsValue::as_str), Some("줄 40"));
    assert_eq!(got.last().and_then(JsValue::as_str), Some("끝 *** 줄"), "로그 줄을 가리지 않았다");
    lock(&w.fx.logs).insert("web".to_owned(), ServiceLogs { lines: vec!["a".to_owned()], failure: Some(SandboxFailure::new("읽다 끊김 SECRET")) });
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"logs","service":"web"}"#).await), r#"{"ok":false,"error":{"message":"읽다 끊김 ***"},"lines":["a"]}"#);
    assert!(is_fatal(&ask(&run, r#"{"op":"logs"}"#).await));
}

#[tokio::test]
async fn egressDenials는_빈_목록이다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py"]"#).await;
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"egressDenials","sinceMs":5}"#).await), r#"{"ok":true,"denials":[]}"#);
}

// ── findSecrets ─────────────────────────────────────────────────────────

#[tokio::test]
async fn findSecrets는_찾은_이름을_가려_돌려주고_읽지_못하면_빈_답이_아니라_fatal이다() {
    let w = world(Setup::default()).await;
    let run = begun(&w, r#"["api/a.py"]"#).await;
    *lock(&w.fx.secrets) = Ok(vec!["DB_SECRET_URL".to_owned()]);
    // 찾기는 원문에서 한다: 효과는 가리지 않은 내용을 받는다(미리 가리면 값을 못 찾는다)
    let answer = ask(&run, r#"{"op":"findSecrets","content":"x=SECRET"}"#).await;
    assert_eq!(js_json::to_native(&answer), r#"{"ok":true,"secrets":["DB_***_URL"]}"#);
    assert_eq!(*lock(&w.fx.secret_calls), vec!["x=SECRET".to_owned()]);
    *lock(&w.fx.secrets) = Ok(Vec::new());
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"findSecrets","content":""}"#).await), r#"{"ok":true,"secrets":[]}"#);
    *lock(&w.fx.secrets) = Err(SandboxFailure::new("시크릿 목록을 모릅니다"));
    assert!(is_fatal(&ask(&run, r#"{"op":"findSecrets","content":"x"}"#).await));
    assert!(matches!(run.first_error(), Some(GateRunError::Hook(m)) if m.contains("시크릿 목록")));
    assert!(is_fatal(&ask(&run, r#"{"op":"findSecrets"}"#).await));
    assert!(is_fatal(&ask(&run, r#"{"op":"findSecrets","content":5}"#).await));
}

// ── 효과를 꽂지 않은 기본 구현은 모두 닫는다 ─────────────────────────────

#[tokio::test]
async fn 효과를_꽂지_않으면_서비스_확인_콜백은_모두_fatal이고_빈_답으로_열리지_않는다() {
    let w = world(Setup::default()).await;
    let bare = GateHost::new(w.gate.clone(), Arc::new(Bare), GateHostOptions { retry_delay_ms: 1.0, ..GateHostOptions::default() });
    for request in [
        r#"{"op":"strayProcesses"}"#,
        r#"{"op":"sync"}"#,
        r#"{"op":"restart","service":"api"}"#,
        r#"{"op":"stats"}"#,
        r#"{"op":"logs","service":"api"}"#,
        r#"{"op":"findSecrets","content":"x"}"#,
    ] {
        let run = bare.hook_run();
        ask(&run, r#"{"op":"verifyBegin","files":["api/a.py"]}"#).await;
        let answer = ask(&run, request).await;
        assert!(is_fatal(&answer), "{request}: 효과가 없는데 답했다 {answer:?}");
        assert!(answer.prop("unsupported").is_none() && answer.prop("secrets").is_none());
        assert!(matches!(run.first_error(), Some(GateRunError::Hook(m)) if m.contains("이어져 있지 않습니다")), "{request}");
    }
    // 바뀐 파일이 있는 턴은 끝까지 돌지 못하고 Err다
    track(&w, &["api/a.py"]);
    assert!(matches!(bare.check().await, Err(GateRunError::Hook(_))));
    assert_eq!(w.gate.last_outcome(), None);
    assert!(!w.gate.verified());
}

// ── strayProcesses ──────────────────────────────────────────────────────

#[tokio::test]
async fn strayProcesses는_꺼_둔_서비스를_빼고_찾아_보고서를_옮긴다() {
    let w = world(Setup { extra: r#""offServices":["web"]"#, ..Setup::default() }).await;
    *lock(&w.fx.stray) = Ok(vec![StrayReport { service: "api".to_owned(), error: None, processes: vec![(7.0, "node SECRET.js".to_owned()), (9.0, String::new())] }]);
    let run = w.host.hook_run();
    let answer = ask(&run, r#"{"op":"strayProcesses"}"#).await;
    assert_eq!(js_json::to_native(&answer), r#"{"ok":true,"reports":[{"service":"api","processes":[{"pid":7,"command":"node ***.js"},{"pid":9,"command":""}]}]}"#);
    assert_eq!(*lock(&w.fx.stray_calls), vec![vec!["api".to_owned()]], "꺼 둔 서비스를 찾았다");
    *lock(&w.fx.stray) = Ok(vec![StrayReport { service: "api".to_owned(), error: Some("읽지 못함 SECRET".to_owned()), processes: Vec::new() }]);
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"strayProcesses"}"#).await), r#"{"ok":true,"reports":[{"service":"api","error":"읽지 못함 ***"}]}"#);
    *lock(&w.fx.stray) = Ok(Vec::new());
    assert_eq!(js_json::to_native(&ask(&run, r#"{"op":"strayProcesses"}"#).await), r#"{"ok":true,"reports":[]}"#);
}

#[tokio::test]
async fn strayProcesses는_효과가_실패하면_managed_전부를_다시_띄우게_한다() {
    let w = world(Setup { extra: r#""offServices":["web"]"#, ..Setup::default() }).await;
    let run = w.host.hook_run();
    *lock(&w.fx.stray) = Err(SandboxFailure::platform("컨테이너 상태 SECRET"));
    let answer = ask(&run, r#"{"op":"strayProcesses"}"#).await;
    assert_eq!(js_json::to_native(&answer), r#"{"ok":false,"error":{"message":"컨테이너 상태 ***","platform":true},"managed":["api","web"]}"#);
    assert_eq!(answer.prop("unsupported"), None, "확인하지 못했는데 검사를 건너뛴다고 답했다");
}

#[tokio::test]
async fn strayProcesses는_묻지_않은_서비스나_겹친_보고를_통과시키지_않는다() {
    for reports in [
        vec![StrayReport { service: "db".to_owned(), error: None, processes: vec![(1.0, "x".to_owned())] }],
        vec![StrayReport { service: "api".to_owned(), error: None, processes: Vec::new() }, StrayReport { service: "api".to_owned(), error: Some("e".to_owned()), processes: Vec::new() }],
        vec![StrayReport { service: "api".to_owned(), error: None, processes: vec![(f64::NAN, "x".to_owned())] }],
    ] {
        let w = world(Setup { extra: r#""offServices":["web"]"#, ..Setup::default() }).await;
        *lock(&w.fx.stray) = Ok(reports.clone());
        let run = w.host.hook_run();
        assert!(is_fatal(&ask(&run, r#"{"op":"strayProcesses"}"#).await), "{reports:?}");
    }
}

// ── 끝까지 도는 경로 ────────────────────────────────────────────────────

const PY: &str = "print(1)\n";

async fn changed_world(setup: Setup<'_>, files: &[&str]) -> W {
    let w = world(setup).await;
    for file in files {
        write(&w, file, PY);
    }
    track(&w, files);
    w
}

fn events(w: &W) -> Vec<String> {
    lock(&w.fx.events).iter().map(js_json::to_native).collect()
}

#[tokio::test]
async fn 바뀐_파일이_있어도_모두_준비되면_통과하고_확인한_파일과_서비스만_올린다() {
    let w = changed_world(Setup::default(), &["api/a.py", "web/b.ts"]).await;
    assert_eq!(w.host.check().await, Ok(GateOutcome::Pass));
    assert_eq!(w.gate.last_outcome(), Some(Outcome::Pass));
    assert!(w.gate.verified());
    // 확인한 대상 = 내보내는 대상: 반영 확인은 filesToVerify의 목록 그대로, 재시작은 그 파일이 속한 서비스뿐이다
    assert_eq!(*lock(&w.fx.sync_calls), vec![vec!["api/a.py".to_owned(), "web/b.ts".to_owned()]]);
    let mut restarted = lock(&w.fx.restart_calls).clone();
    restarted.sort();
    assert_eq!(restarted, vec!["api".to_owned(), "web".to_owned()]);
    assert_eq!(*lock(&w.fx.stray_calls), vec![vec!["api".to_owned(), "web".to_owned()]]);
    let all = events(&w);
    assert!(all.iter().any(|event| event.contains("\"verify_start\"") && event.contains(r#""files":["api/a.py","web/b.ts"]"#)), "{all:?}");
    assert!(all.iter().any(|event| event.contains("\"verify_result\"")), "{all:?}");
    assert!(all.iter().any(|event| event.contains("\"gate_done\"") && event.contains("\"ok\":true")), "{all:?}");
}

#[tokio::test]
async fn 서비스_하나만_올라오고_나머지가_실패하면_통과가_아니다() {
    let w = changed_world(Setup::default(), &["api/a.py", "web/b.ts"]).await;
    lock(&w.fx.restarts).insert("web".to_owned(), SandboxFailure::new("포트 SECRET 응답 없음"));
    lock(&w.fx.logs).insert("web".to_owned(), ServiceLogs { lines: vec!["Error: boom".to_owned()], failure: None });
    match w.host.check().await.unwrap() {
        GateOutcome::Retry { feedback } => {
            assert!(feedback.contains("web") && feedback.contains("포트 *** 응답 없음") && feedback.contains("Error: boom"), "{feedback}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(w.gate.last_outcome(), Some(Outcome::Retry));
    assert!(!w.gate.verified());
    assert_eq!(w.gate.attempts(), 1);
    assert_eq!(w.gate.with_state(|state| state.failed_services.clone()), vec!["web".to_owned()]);
    // 다음 확인은 준비에 실패한 서비스의 파일을 다시 확인 대상에 넣는다
    lock(&w.fx.restarts).clear();
    assert_eq!(w.host.check().await, Ok(GateOutcome::Pass));
}

#[tokio::test]
async fn 반영_확인이_실패하면_서비스를_올리지_않고_재시도다() {
    let w = changed_world(Setup::default(), &["api/a.py"]).await;
    *lock(&w.fx.sync) = Err(SandboxFailure::new("컨테이너에 파일이 안 보임"));
    match w.host.check().await.unwrap() {
        GateOutcome::Retry { feedback } => assert!(feedback.contains("컨테이너에 파일이 안 보임"), "{feedback}"),
        other => panic!("{other:?}"),
    }
    assert!(lock(&w.fx.restart_calls).is_empty(), "반영을 확인하지 못했는데 재시작했다");
    assert!(!w.gate.verified());
}

#[tokio::test]
async fn 샌드박스_쪽_실패는_한_번_다시_해_보고_그래도_안_되면_소진으로_닫는다() {
    let w = changed_world(Setup::default(), &["api/a.py"]).await;
    lock(&w.fx.restarts).insert("api".to_owned(), SandboxFailure::platform("도커 응답 없음"));
    match w.host.check().await.unwrap() {
        GateOutcome::Exhausted { summary } => assert!(summary.contains("쪽(샌드박스·도커)") && summary.contains("도커 응답 없음"), "{summary}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(lock(&w.fx.restart_calls).len(), 2, "다시 해 보지 않았다");
    assert_eq!(lock(&w.fx.sync_calls).len(), 2, "둘째 실행이 새 처리기로 돌지 않았다");
    assert_eq!(w.gate.attempts(), 0, "플랫폼 실패를 시도 횟수로 셌다");
    assert!(w.gate.platform_failure().is_some());
    assert!(!w.gate.verified());
}

#[tokio::test]
async fn 프로세스_확인에_실패하면_바뀌지_않은_서비스까지_모두_다시_띄운다() {
    let w = changed_world(Setup::default(), &["api/a.py"]).await;
    *lock(&w.fx.stray) = Err(SandboxFailure::new("ps 실패"));
    assert_eq!(w.host.check().await, Ok(GateOutcome::Pass));
    let mut restarted = lock(&w.fx.restart_calls).clone();
    restarted.sort();
    assert_eq!(restarted, vec!["api".to_owned(), "web".to_owned()], "확인하지 못했는데 바뀌지 않은 서비스를 그대로 뒀다");
}

#[tokio::test]
async fn 모르는_프로세스가_있는_서비스는_바뀌지_않았어도_다시_띄운다() {
    let w = changed_world(Setup::default(), &["api/a.py"]).await;
    *lock(&w.fx.stray) = Ok(vec![StrayReport { service: "web".to_owned(), error: None, processes: vec![(5.0, "python -m http.server".to_owned())] }]);
    assert_eq!(w.host.check().await, Ok(GateOutcome::Pass));
    let mut restarted = lock(&w.fx.restart_calls).clone();
    restarted.sort();
    assert_eq!(restarted, vec!["api".to_owned(), "web".to_owned()]);
}

#[tokio::test]
async fn 시크릿이_파일에_들어가면_재시도이고_읽지_못하면_Err다() {
    let w = changed_world(Setup::default(), &["api/a.py"]).await;
    *lock(&w.fx.secrets) = Ok(vec!["DB_URL".to_owned()]);
    match w.host.check().await.unwrap() {
        GateOutcome::Retry { feedback } => assert!(feedback.contains("시크릿") && feedback.contains("DB_URL"), "{feedback}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(*lock(&w.fx.secret_calls), vec![PY.to_owned()]);
    // 시크릿 목록을 모르면(효과가 답하지 못함) 빈 답으로 통과시키지 않는다
    let w = changed_world(Setup::default(), &["api/a.py"]).await;
    *lock(&w.fx.secrets) = Err(SandboxFailure::missing("시크릿 찾기"));
    assert!(matches!(w.host.check().await, Err(GateRunError::Hook(_))));
    assert_eq!(w.gate.last_outcome(), None);
    assert!(!w.gate.verified());
}

#[tokio::test]
async fn 효과가_패닉해도_통과가_아니라_Err다() {
    let w = changed_world(Setup::default(), &["api/a.py"]).await;
    w.fx.panic_restart.store(true, Ordering::SeqCst);
    match w.host.check().await {
        Err(GateRunError::Hook(message)) => assert!(message.contains("restart 패닉"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(w.gate.last_outcome(), None);
    assert!(!w.gate.verified());
}

#[tokio::test]
async fn 확인하는_도중_서는_세_신호는_각각_Aborted로_닫고_통과를_남기지_않는다() {
    for (kind, fire) in each_signal() {
        for hang_op in ["restart", "sync", "stray"] {
            let w = changed_world(Setup::default(), &["api/a.py"]).await;
            match hang_op {
                "restart" => *lock(&w.fx.hang_service) = Some("api".to_owned()),
                _ => w.fx.hang.store(true, Ordering::SeqCst),
            }
            let signals = w.signals.clone();
            let firing = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(40)).await;
                fire(&signals);
            });
            let result = tokio::time::timeout(Duration::from_secs(10), w.host.check()).await.unwrap_or_else(|_| panic!("{kind:?} {hang_op}: 신호가 확인을 끊지 못했다"));
            firing.await.unwrap();
            assert_eq!(result, Err(GateRunError::Aborted(kind)), "{hang_op}");
            assert_eq!(w.gate.last_outcome(), None);
            assert!(!w.gate.verified(), "취소됐는데 검증됨으로 남았다");
        }
    }
}

#[tokio::test]
async fn 확인을_시작하기_전에_이미_선_신호는_효과를_시작하지_않고_Aborted다() {
    for (kind, fire) in each_signal() {
        let w = changed_world(Setup::default(), &["api/a.py"]).await;
        fire(&w.signals);
        assert_eq!(w.host.check().await, Err(GateRunError::Aborted(kind)));
        assert!(lock(&w.fx.restart_calls).is_empty() && lock(&w.fx.sync_calls).is_empty());
    }
}

#[tokio::test]
async fn light는_서비스만_확인하고_선언한_검사는_돌지_않고_통과한다() {
    let w = changed_world(Setup { light: true, ..Setup::default() }, &["api/a.py"]).await;
    assert_eq!(w.host.check().await, Ok(GateOutcome::Pass));
    assert!(w.gate.verified());
    assert_eq!(lock(&w.fx.restart_calls).clone(), vec!["api".to_owned()]);
}

#[tokio::test]
async fn 선언한_검사가_있는_프로젝트는_서비스를_확인한_뒤에도_Err로_닫고_통과를_남기지_않는다() {
    let w = changed_world(Setup { spec: r#"{"workflow":{"loadChecks":[{"name":"l"}]}}"#, ..Setup::default() }, &["api/a.py"]).await;
    match w.host.check().await {
        Err(GateRunError::Hook(message)) => assert!(message.contains("loadChecks"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(lock(&w.fx.restart_calls).clone(), vec!["api".to_owned()], "서비스 확인은 끝까지 했다");
    assert_eq!(w.gate.last_outcome(), None);
    assert!(!w.gate.verified());
}

#[tokio::test]
async fn recheck는_studio_yaml을_바뀐_파일로_보고_모든_서비스를_확인한다() {
    let w = world(Setup { recheck: true, ..Setup::default() }).await;
    // studio.yaml이 없어 다시 읽지 못하면 옛 선언으로 계속하되 통과가 아니라 재시도다
    match w.host.check().await.unwrap() {
        GateOutcome::Retry { feedback } => assert!(feedback.contains("studio.yaml"), "{feedback}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(*lock(&w.fx.sync_calls), vec![vec!["studio.yaml".to_owned()]]);
    let mut restarted = lock(&w.fx.restart_calls).clone();
    restarted.sort();
    assert_eq!(restarted, vec!["api".to_owned(), "web".to_owned()]);
}
