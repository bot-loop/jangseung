//! 터미널의 변경 전 기준 만들기(`engine/terminal_verification.rs`, H4e, ADR-287, #1620)를 본다. 어디에도 잇지 않은 모듈이라 시험이 직접 부른다.
//!
//! 층 셋
//! - 가짜 의존(`VerificationDeps`): 단계 순서, 단계마다 실패·패닉·멈춤을 넣었을 때 기준이 만들어지지 않고 아무것도 남지 않는지, 취소 신호 셋, 켜기 실패의 플랫폼 표시, 다음 호출이 처음부터 다시 만드는지.
//! - 진짜 작업 복사본(임시 git 저장소): 접착(`changes_outside_tools`·`staged_fingerprints` 읽개)과 `tolerate_existing=false`.
//! - 진짜 세션(가짜 docker): `engine_boot_run.rs`의 끝 절이 본다(`EngineApp::terminal_verification`).
//!
//! Node와의 견줌
//! - `terminalVerification`(`sessions.ts` 7248)은 모듈 비공개이고 세션 객체 전체가 있어야 불려 진짜 TS를 직접 부르지 못했다. 단계 순서는 코드를 읽어 적었다.
//!   조사 문서가 적은 vitest(`sessions-addon-service.test.ts`처럼 샌드박스를 가짜로 바꾸고 `createSession`을 부르는 안)는 이 조각에서 시도하지 않았다.
//! - 이 조각이 쓰는 객체(`Workspace`·`ChangeTracker`·`Gate::create`)는 각자의 차등 벡터(H4a·b·d)가 진짜 TS와 견줬다.
//! 모든 폴더는 임시 폴더다. docker·실제 GitHub·모델·3000번 포트를 쓰지 않는다. 기다리는 곳에는 모두 상한이 있고 순서는 sleep이 아니라 신호로 강제한다.
mod common;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use jangseung_guard::js_json::{self, JsValue};
use jangseung_guard::requirements::REQUIREMENTS_FILE;
use jangseung_io::change_tracker::{Fingerprinter, PendingFiles};
use jangseung_io::checkpoint_clone::{init_checkpoint, Author};
use jangseung_io::checkpoint_remote::Hook;
use jangseung_io::container_verify::Cancel;
use jangseung_io::workspace_state::SnapshotRead;
use jangseung_server::engine::terminal_core::BoxFut;
use jangseung_server::engine::terminal_run::{begin_terminal_run, ActiveRun, BeginOptions, Begun, EligibilityFacts, RunEffects, RunHost, RunSlot};
use jangseung_server::engine::terminal_verification::{
    changes_outside_tools_reader, session_repo, session_repo_opener, staged_fingerprint_reader, terminal_verification, BootFailure, Step, Verification, VerificationDeps, VerificationError, TERMINAL_MAX_VERIFY_ATTEMPTS,
};
use jangseung_session::status::{SessionState, SessionStatus};
use jangseung_server::engine::workdir_files::generated_file_paths;
use common::workdir_shape::{git, world_home};
use serde_json::{json, Value};
use tokio::sync::Notify;

const TIMEOUT: Duration = Duration::from_secs(20);

fn guard<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// ───────────────────────── 실행(가짜 호스트) ─────────────────────────

struct FakeHost {
    state: SessionState,
    runs: RunSlot,
    next_id: AtomicU64,
    running: AtomicBool,
}

impl RunHost for FakeHost {
    fn state(&self) -> &SessionState {
        &self.state
    }
    fn runs(&self) -> &RunSlot {
        &self.runs
    }
    fn eligibility(&self) -> EligibilityFacts {
        EligibilityFacts { host_mode: true, backend: "claude-code".to_owned(), workspace_local: false, scope_bound: false }
    }
    fn still_current(&self) -> bool {
        true
    }
    fn new_run_id(&self) -> Result<String, String> {
        Ok(format!("run{}", self.next_id.fetch_add(1, Ordering::SeqCst)))
    }
    fn env_var(&self, _name: &str) -> Option<String> {
        None
    }
    fn now_ms(&self) -> u64 {
        1_000
    }
    fn iso_now(&self) -> String {
        "2026-12-03T00:00:00.000Z".to_owned()
    }
    fn owner(&self) -> Option<String> {
        Some("local".to_owned())
    }
    fn tokens(&self) -> Option<JsValue> {
        None
    }
    fn run_backend(&self) -> String {
        "claude-code".to_owned()
    }
    fn allow_check_changes_next(&self) -> bool {
        false
    }
    fn clear_allow_check_changes_next(&self) {}
    fn emit(&self, _event: &JsValue) {}
    fn mirror_busy(&self) {
        self.running.store(self.state.busy(), Ordering::SeqCst);
    }
    fn start_stall_watch(&self, _stall_ms: u64) {}
    fn watch_cancel(&self, _run: &Arc<ActiveRun>) {}
}

struct Passing;

impl RunEffects for Passing {
    fn save_local_edits(&self) -> jangseung_server::engine::terminal_core::BoxFut<'_, Result<Option<jangseung_guard::js_json::JsValue>, String>> {
        Box::pin(async { Ok(None) })
    }

    fn relaying(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn realign_git(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn pending_fingerprint(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async { Ok("fp".to_owned()) })
    }
    fn live_watch_violation(&self) -> BoxFut<'_, Option<String>> {
        Box::pin(async { None })
    }
}

async fn new_run() -> (Arc<FakeHost>, Arc<ActiveRun>) {
    let host = Arc::new(FakeHost { state: SessionState::new(SessionStatus::Idle).unwrap(), runs: RunSlot::default(), next_id: AtomicU64::new(1), running: AtomicBool::new(false) });
    let begun = tokio::time::timeout(TIMEOUT, begin_terminal_run(host.as_ref(), &Passing, "고쳐 주세요", BeginOptions { from_prompt: true, read_only: None })).await.unwrap().unwrap();
    let Begun::Opened(run) = begun else { panic!("열려야 한다") };
    (host, run)
}

// ───────────────────────── 가짜 의존 ─────────────────────────

#[derive(Clone)]
enum Inject {
    Error(&'static str),
    Panic,
    /// 신호가 올 때까지 멈춘다
    Hang,
    /// `release`가 올 때까지 멈췄다가 이어 간다
    Wait,
}

struct Inner {
    log: Mutex<Vec<String>>,
    inject: Mutex<HashMap<&'static str, Inject>>,
    stop: Cancel,
    root: PathBuf,
    project: Mutex<Option<String>>,
    checkpoint: Mutex<Option<String>>,
    requirements: Mutex<Option<String>>,
    pending: Mutex<Vec<String>>,
    boot_error: Mutex<Option<VerificationError>>,
    readers: Mutex<Option<(PendingFiles, Fingerprinter)>>,
    /// 읽개 클로저가 하나씩 쥐는 표지. 추적기가 버려지면 클로저도 버려져 개수가 돌아온다
    token: Arc<()>,
    entered: Notify,
    release: Notify,
}

struct FakeDeps(Arc<Inner>);

impl FakeDeps {
    fn new(root: &Path) -> Self {
        FakeDeps(Arc::new(Inner {
            log: Mutex::new(Vec::new()),
            inject: Mutex::new(HashMap::new()),
            stop: Cancel::default(),
            root: root.to_owned(),
            project: Mutex::new(None),
            checkpoint: Mutex::new(None),
            requirements: Mutex::new(None),
            pending: Mutex::new(vec!["a.txt".to_owned()]),
            boot_error: Mutex::new(None),
            readers: Mutex::new(None),
            token: Arc::new(()),
            entered: Notify::new(),
            release: Notify::new(),
        }))
    }

    fn log(&self) -> Vec<String> {
        guard(&self.0.log).clone()
    }

    fn inject(&self, name: &'static str, what: Inject) {
        guard(&self.0.inject).insert(name, what);
    }

    /// 살아 있는 읽개 클로저 수(추적기가 쥔다)
    fn leaked(&self) -> usize {
        Arc::strong_count(&self.0.token) - 1
    }

    fn set_project(&self, json: &str) {
        *guard(&self.0.project) = Some(json.to_owned());
    }
}

impl Inner {
    fn note(&self, text: impl Into<String>) {
        guard(&self.log).push(text.into());
    }

    async fn fire(&self, name: &'static str) -> Result<(), String> {
        let action = guard(&self.inject).remove(name);
        match action {
            None => Ok(()),
            Some(Inject::Error(message)) => Err(message.to_owned()),
            Some(Inject::Panic) => panic!("시험이 시킨 패닉: {name}"),
            Some(Inject::Hang) => {
                self.entered.notify_one();
                std::future::pending::<()>().await;
                Ok(())
            }
            Some(Inject::Wait) => {
                self.entered.notify_one();
                self.release.notified().await;
                Ok(())
            }
        }
    }
}

fn project_json(root: &Path, workflow: &str, managed: &str) -> String {
    format!(r#"{{"root":{:?},"spec":{{"workflow":{workflow}}},"managed":{managed}}}"#, root.to_string_lossy())
}

impl VerificationDeps for FakeDeps {
    fn step(&self, step: Step) {
        self.0.note(format!("step:{step:?}"));
    }

    fn is_stopped(&self) -> bool {
        self.0.stop.is_cancelled()
    }

    fn stopped(&self) -> BoxFut<'_, ()> {
        Box::pin(async move { self.0.stop.cancelled().await })
    }

    fn ensure_booted(&self) -> BoxFut<'_, Result<(), VerificationError>> {
        Box::pin(async move {
            self.0.note("boot");
            self.0.fire("boot").await.map_err(|message| VerificationError { message, boot: None, aborted: false })?;
            match guard(&self.0.boot_error).take() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }

    fn ensure_infra(&self) -> BoxFut<'_, Result<(), String>> {
        Box::pin(async move {
            self.0.note("infra");
            self.0.fire("infra").await
        })
    }

    fn project(&self) -> BoxFut<'_, Result<JsValue, String>> {
        Box::pin(async move {
            self.0.note("project");
            self.0.fire("project").await?;
            let text = guard(&self.0.project).clone().unwrap_or_else(|| project_json(&self.0.root, "{}", "[]"));
            js_json::parse_native(&text).map_err(|_| "프로젝트 JSON을 읽지 못했습니다".to_owned())
        })
    }

    fn last_checkpoint(&self) -> BoxFut<'_, Result<Option<String>, String>> {
        Box::pin(async move {
            self.0.note("checkpoint");
            self.0.fire("checkpoint").await?;
            Ok(guard(&self.0.checkpoint).clone())
        })
    }

    fn requirements_at(&self, sha: &str) -> BoxFut<'_, Result<Option<String>, String>> {
        let sha = sha.to_owned();
        Box::pin(async move {
            self.0.note(format!("requirements_at:{sha}"));
            self.0.fire("requirements").await?;
            Ok(guard(&self.0.requirements).clone())
        })
    }

    fn outside_readers(&self, _project: &JsValue) -> BoxFut<'_, Result<(PendingFiles, Fingerprinter), String>> {
        Box::pin(async move {
            self.0.note("readers");
            self.0.fire("readers").await?;
            if let Some(readers) = guard(&self.0.readers).clone() {
                return Ok(readers);
            }
            let (for_pending, for_prints) = (self.0.clone(), self.0.clone());
            let (token_a, token_b) = (self.0.token.clone(), self.0.token.clone());
            let pending: PendingFiles = Arc::new(move || {
                let inner = for_pending.clone();
                let _held = &token_a;
                Box::pin(async move {
                    inner.note("pending");
                    inner.fire("pending").await?;
                    Ok(guard(&inner.pending).clone())
                })
            });
            let prints: Fingerprinter = Arc::new(move |files: Vec<String>| {
                let inner = for_prints.clone();
                let _held = &token_b;
                Box::pin(async move {
                    inner.note("fingerprint");
                    inner.fire("fingerprint").await?;
                    Ok(files.into_iter().map(|file| (file.clone(), format!("blob:{file}"))).collect::<BTreeMap<_, _>>())
                })
            });
            Ok((pending, prints))
        })
    }
}

async fn build(deps: &FakeDeps, run: &Arc<ActiveRun>) -> Result<Arc<Verification>, VerificationError> {
    tokio::time::timeout(TIMEOUT, terminal_verification(deps, run)).await.expect("기준 만들기가 제때 끝나지 않았습니다")
}

fn error_of(result: Result<Arc<Verification>, VerificationError>) -> VerificationError {
    match result {
        Err(error) => error,
        Ok(_) => panic!("실패해야 한다: 기준이 만들어졌다"),
    }
}

fn tmp_root() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::Builder::new().prefix("h4e-").tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    (dir, root)
}

// ───────────────────────── 순서 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 단계_순서는_node와_같다_켜기_인프라_평가_자산_기준_문서_작업_공간_첫_동기화_바깥_동기화_게이트() {
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    *guard(&deps.0.checkpoint) = Some("abc123".to_owned());
    *guard(&deps.0.requirements) = Some("기준 문서\n".to_owned());
    let made = build(&deps, &run).await.unwrap();
    // sessions.ts 7259~7300: ensureBooted → ensureReadySessionInfra → syncEvaluationAssets → 마지막 체크포인트의 문서 → Workspace·beginRun → 추적기 첫 sync → useOutsideSync → Gate.create
    assert_eq!(
        deps.log(),
        vec![
            "step:Boot",
            "boot",
            "step:Infra",
            "infra",
            "step:EvaluationAssets",
            "project",
            "step:Requirements",
            "checkpoint",
            "requirements_at:abc123",
            "step:Workspace",
            "step:TrackerSync",
            "readers",
            "pending",
            "fingerprint",
            "step:UseOutsideSync",
            "step:GateCreate",
        ]
    );
    assert_eq!(made.workspace.root(), root.as_path());
    assert_eq!((made.gate.attempts(), made.gate.max_attempts()), (0, TERMINAL_MAX_VERIFY_ATTEMPTS));
    assert_eq!(TERMINAL_MAX_VERIFY_ATTEMPTS, 3);
    let options = made.gate.options();
    assert!(!options.allow_breaking && !options.light && !options.recheck && !options.allow_check_changes);
    assert_eq!(made.gate_tests, JsValue::Arr(Vec::new()));
    // 첫 동기화가 지문을 읽은 결과가 추적기에 있다(첫 `sync`가 실제로 돌았다)
    assert_eq!(made.tracker.tracked().keys().cloned().collect::<Vec<_>>(), vec!["a.txt".to_owned()]);
    assert_eq!(made.workspace.changed_files(), vec!["a.txt".to_owned()]);
    assert!(run.verification_ready());
    // 같은 실행의 둘째 호출은 다시 만들지 않고 같은 값을 준다
    let again = build(&deps, &run).await.unwrap();
    assert!(Arc::ptr_eq(&made, &again));
    assert_eq!(deps.log().iter().filter(|line| line.as_str() == "boot").count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 요구사항_문서의_기준은_디스크가_아니라_마지막_체크포인트의_것이다() {
    let (_dir, root) = tmp_root();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join(REQUIREMENTS_FILE), "디스크의 지금 글\n").unwrap();
    // 체크포인트의 문서가 있다
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    *guard(&deps.0.checkpoint) = Some("abc123".to_owned());
    *guard(&deps.0.requirements) = Some("체크포인트의 글\n".to_owned());
    let made = build(&deps, &run).await.unwrap();
    assert_eq!(made.workspace.snapshot_read(REQUIREMENTS_FILE).unwrap(), SnapshotRead::Text("체크포인트의 글\n".to_owned()));
    // 체크포인트에 문서가 없다: 디스크에 있어도 "없음"이 기준이다(디스크를 읽지 않는다)
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    *guard(&deps.0.checkpoint) = Some("abc123".to_owned());
    let made = build(&deps, &run).await.unwrap();
    assert_eq!(made.workspace.snapshot_read(REQUIREMENTS_FILE).unwrap(), SnapshotRead::Missing);
    // 체크포인트가 하나도 없다: 문서를 읽지 않고 "없음"이다
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    let made = build(&deps, &run).await.unwrap();
    assert_eq!(made.workspace.snapshot_read(REQUIREMENTS_FILE).unwrap(), SnapshotRead::Missing);
    assert!(deps.log().iter().all(|line| !line.starts_with("requirements_at")), "{:?}", deps.log());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 확인_선언_변경_허용은_실행_상태에서_게이트_옵션으로_간다() {
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    run.terminal().allow_check_changes = true;
    let made = build(&FakeDeps::new(&root), &run).await.unwrap();
    assert!(made.gate.options().allow_check_changes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 테스트_선언은_프로젝트의_workflow_tests를_그대로_들고_간다() {
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.set_project(&project_json(&root, r#"{"tests":[{"name":"unit","command":"pnpm test"}]}"#, "[]"));
    let made = build(&deps, &run).await.unwrap();
    assert_eq!(js_json::stringify(&made.gate_tests), r#"[{"name":"unit","command":"pnpm test"}]"#);
    // 모양을 알 수 없으면 비운 채 만들지 않고 거절한다
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.set_project(&project_json(&root, r#"{"tests":"nope"}"#, "[]"));
    let error = error_of(build(&deps, &run).await);
    assert!(error.message.contains("tests"), "{}", error.message);
    assert!(!run.verification_ready());
}

// ───────────────────────── 실패·패닉: 기준이 만들어지지 않고 남는 것이 없다 ─────────────────────────

/// (주입 이름, 그 단계의 `step:` 표지). 실패한 단계 뒤의 단계는 불리지 않는다
const FAILABLE: [(&str, &str); 7] = [
    ("infra", "step:Infra"),
    ("project", "step:EvaluationAssets"),
    ("checkpoint", "step:Requirements"),
    ("requirements", "step:Requirements"),
    ("readers", "step:TrackerSync"),
    ("pending", "step:TrackerSync"),
    ("fingerprint", "step:TrackerSync"),
];

fn last_step(log: &[String]) -> String {
    log.iter().rev().find(|line| line.starts_with("step:")).cloned().unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 단계마다_실패하면_기준을_만들지_않고_남는_것이_없으며_다음_호출이_처음부터_다시_만든다() {
    for (name, step) in FAILABLE {
        let (_dir, root) = tmp_root();
        let (_host, run) = new_run().await;
        let deps = FakeDeps::new(&root);
        *guard(&deps.0.checkpoint) = Some("abc123".to_owned());
        deps.inject(name, Inject::Error("주입한 실패"));
        let error = error_of(build(&deps, &run).await);
        assert_eq!(error.message, "주입한 실패", "{name}");
        assert!(!error.aborted && error.boot.is_none(), "{name}: {error:?}");
        assert_eq!(last_step(&deps.log()), step, "{name}: 실패한 단계 뒤의 단계를 불렀다: {:?}", deps.log());
        assert!(!deps.log().iter().any(|line| line == "step:GateCreate"), "{name}: 게이트를 만들었다");
        // 남은 것: 준비된 기준도, 만드는 중이라는 표시도 없다. 추적기(읽개 클로저)도 남지 않았다
        assert!(!run.verification_ready() && !run.verification_started(), "{name}");
        assert_eq!(deps.leaked(), 0, "{name}: 실패한 시도의 추적기가 남았다");
        // 다음 호출은 처음부터 다시 만든다
        let before = deps.log().len();
        let made = build(&deps, &run).await.unwrap();
        let second: Vec<String> = deps.log()[before..].to_vec();
        assert_eq!(second.first().map(String::as_str), Some("step:Boot"), "{name}: 다시 만들기가 처음부터 시작하지 않았다: {second:?}");
        assert!(run.verification_ready(), "{name}");
        drop(made);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 단계마다_패닉해도_오류로_닫히고_다음_호출이_다시_만든다() {
    for (name, _) in FAILABLE {
        let (_dir, root) = tmp_root();
        let (_host, run) = new_run().await;
        let deps = FakeDeps::new(&root);
        *guard(&deps.0.checkpoint) = Some("abc123".to_owned());
        deps.inject(name, Inject::Panic);
        let error = error_of(build(&deps, &run).await);
        assert!(error.message.contains("비정상으로 끝났습니다"), "{name}: {}", error.message);
        assert!(!error.aborted, "{name}");
        assert!(!run.verification_ready() && !run.verification_started(), "{name}");
        assert_eq!(deps.leaked(), 0, "{name}: 패닉한 시도의 추적기가 남았다");
        build(&deps, &run).await.unwrap_or_else(|error| panic!("{name}: 다시 만들지 못했다: {error:?}"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 켜기가_실패해도_뒤_단계를_부르지_않는다() {
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.inject("boot", Inject::Error("켜지 못했습니다"));
    let error = error_of(build(&deps, &run).await);
    assert_eq!(error.message, "켜지 못했습니다");
    assert_eq!(deps.log(), vec!["step:Boot", "boot"]);
    assert!(!run.verification_started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 게이트를_못_만들면_기준이_없고_추적기도_남지_않는다() {
    // 계약을 선언한 서비스(F1): 가져오기가 없어 기준을 잡지 못한다
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.set_project(&project_json(&root, "{}", r#"[["api",{"contract":{"extract":"http://x/openapi.json"}}]]"#));
    let error = error_of(build(&deps, &run).await);
    assert!(error.message.contains("계약"), "{}", error.message);
    assert_eq!(last_step(&deps.log()), "step:GateCreate");
    assert!(!run.verification_ready() && !run.verification_started());
    assert_eq!(deps.leaked(), 0, "게이트를 못 만든 시도의 추적기가 남았다");
    // 모르는 모양의 프로젝트도 닫는다
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.set_project(&format!(r#"{{"root":{:?},"spec":{{}},"managed":"x"}}"#, root.to_string_lossy()));
    assert!(build(&deps, &run).await.is_err());
    assert_eq!(deps.leaked(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 평가_자산_선언이_있으면_기준_문서를_읽기_전에_닫는다() {
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.set_project(&project_json(&root, r#"{"evaluationAssets":["fixtures/golden.json"]}"#, "[]"));
    let error = error_of(build(&deps, &run).await);
    assert!(error.message.contains("평가 자산"), "{}", error.message);
    // `syncEvaluationAssetsFromCheckpoint`의 자리에서 닫는다: 그 뒤 단계(체크포인트 읽기)는 불리지 않았다
    assert_eq!(last_step(&deps.log()), "step:EvaluationAssets");
    assert!(!deps.log().iter().any(|line| line == "checkpoint"));
    assert!(!run.verification_started());
    // 모르는 모양도 닫는다(비어 있다고 읽지 않는다)
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.set_project(&project_json(&root, r#"{"evaluationAssets":"x"}"#, "[]"));
    assert!(build(&deps, &run).await.is_err());
    // 빈 목록은 그대로 만든다
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.set_project(&project_json(&root, r#"{"evaluationAssets":[]}"#, "[]"));
    build(&deps, &run).await.unwrap();
}

// ───────────────────────── 켜기 실패의 플랫폼 표시 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 켜기_실패의_플랫폼_표시와_사유가_글로_뭉개지지_않고_기다린_쪽에도_간다() {
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    let deps = Arc::new(FakeDeps::new(&root));
    let failure = VerificationError { message: "샌드박스를 켜지 못했습니다: 도커 데몬에 닿지 못했습니다".to_owned(), boot: Some(BootFailure { platform: true, reason: "도커 데몬에 닿지 못했습니다".to_owned() }), aborted: false };
    *guard(&deps.0.boot_error) = Some(failure.clone());
    deps.inject("boot", Inject::Wait);
    let first = {
        let (deps, run) = (deps.clone(), run.clone());
        tokio::spawn(async move { terminal_verification(deps.as_ref(), &run).await })
    };
    tokio::time::timeout(TIMEOUT, deps.0.entered.notified()).await.unwrap();
    // 만드는 동안 온 둘째는 같은 시도를 기다린다(기다림이 없으면 둘째가 새로 시작해 성공할 수 있어 아래는 "받았다면 같다"로 본다)
    let second = {
        let (deps, run) = (deps.clone(), run.clone());
        tokio::spawn(async move { terminal_verification(deps.as_ref(), &run).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    deps.0.release.notify_one();
    let a = error_of(tokio::time::timeout(TIMEOUT, first).await.unwrap().unwrap());
    assert_eq!(a, failure, "플랫폼 표시를 잃었다");
    assert!(a.platform() && !a.aborted);
    if let Err(b) = tokio::time::timeout(TIMEOUT, second).await.unwrap().unwrap() {
        assert_eq!(b, failure, "기다린 쪽이 다른 오류를 받았다");
    }
    assert!(!run.verification_started() || run.verification_ready(), "실패한 시도가 남았다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 플랫폼이_아닌_켜기_실패는_플랫폼으로_읽히지_않는다() {
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    *guard(&deps.0.boot_error) = Some(VerificationError { message: "샌드박스를 켜지 못했습니다: npm ci 실패".to_owned(), boot: Some(BootFailure { platform: false, reason: "npm ci 실패".to_owned() }), aborted: false });
    let error = error_of(build(&deps, &run).await);
    assert!(!error.platform());
    assert_eq!(error.boot.as_ref().map(|boot| boot.reason.as_str()), Some("npm ci 실패"));
    // 켜기 밖의 실패(인프라)는 표시가 아예 없다
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.inject("infra", Inject::Error("컨테이너가 없습니다"));
    let error = error_of(build(&deps, &run).await);
    assert!(error.boot.is_none() && !error.platform());
}

// ───────────────────────── 취소 신호 셋 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 이미_선_신호가_하나라도_있으면_아무것도_부르지_않고_취소로_닫는다() {
    for which in ["stop", "cancel", "deadline"] {
        let (_dir, root) = tmp_root();
        let (_host, run) = new_run().await;
        let deps = FakeDeps::new(&root);
        match which {
            "stop" => deps.0.stop.cancel(),
            "cancel" => run.cancel.cancel(),
            _ => run.deadline.cancel(),
        }
        let error = error_of(build(&deps, &run).await);
        assert!(error.aborted, "{which}: {error:?}");
        assert_eq!(deps.log(), Vec::<String>::new(), "{which}: 신호가 서 있는데 단계를 불렀다");
        assert!(!run.verification_ready() && !run.verification_started(), "{which}");
        // 한 번 선 신호는 꺼지지 않는다: 다시 불러도 취소다
        assert!(error_of(build(&deps, &run).await).aborted, "{which}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 만드는_도중_신호가_서면_멈추고_남는_것이_없다() {
    for which in ["stop", "cancel", "deadline"] {
        let (_dir, root) = tmp_root();
        let (_host, run) = new_run().await;
        let deps = Arc::new(FakeDeps::new(&root));
        // 첫 동기화를 읽는 중에 멈춘다: 추적기와 작업 공간이 이미 만들어진 뒤다
        deps.inject("pending", Inject::Hang);
        let task = {
            let (deps, run) = (deps.clone(), run.clone());
            tokio::spawn(async move { terminal_verification(deps.as_ref(), &run).await })
        };
        tokio::time::timeout(TIMEOUT, deps.0.entered.notified()).await.unwrap();
        assert!(run.verification_started() && !run.verification_ready(), "{which}: 만드는 중이다");
        match which {
            "stop" => deps.0.stop.cancel(),
            "cancel" => run.cancel.cancel(),
            _ => run.deadline.cancel(),
        }
        let error = error_of(tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap());
        assert!(error.aborted, "{which}: {error:?}");
        assert!(!run.verification_ready() && !run.verification_started(), "{which}: 취소된 시도가 남았다");
        assert_eq!(deps.leaked(), 0, "{which}: 취소된 시도의 추적기가 남았다");
        assert!(!deps.log().iter().any(|line| line == "step:GateCreate"), "{which}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 기준이_만들어진_뒤에_선_신호는_이미_만든_기준을_지우지_않는다() {
    // Node도 같다: 만든 약속은 그대로고, 쓰는 쪽이 신호를 따로 본다
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    let made = build(&deps, &run).await.unwrap();
    run.cancel.cancel();
    assert!(run.verification_ready());
    let again = build(&deps, &run).await.expect("만든 기준은 신호가 서도 그대로다(쓰는 쪽이 신호를 따로 본다)");
    assert!(Arc::ptr_eq(&made, &again));
}

// ───────────────────────── Future가 버려지면 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 부른_쪽이_모두_버려지면_만들던_일이_멈추고_추적기는_남지_않으며_다음_호출이_다시_만든다() {
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    let deps = Arc::new(FakeDeps::new(&root));
    deps.inject("pending", Inject::Hang);
    let task = {
        let (deps, run) = (deps.clone(), run.clone());
        tokio::spawn(async move { terminal_verification(deps.as_ref(), &run).await })
    };
    tokio::time::timeout(TIMEOUT, deps.0.entered.notified()).await.unwrap();
    assert_eq!(deps.leaked(), 2, "첫 동기화를 읽는 중에는 추적기(읽개 둘)가 있다");
    task.abort();
    assert!(tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap_err().is_cancelled());
    // 만들던 일은 멈췄고 만든 것은 버려졌다
    assert_eq!(deps.leaked(), 0, "버려진 시도의 추적기가 남았다");
    assert!(!run.verification_ready(), "버려진 시도가 준비된 기준으로 남았다");
    // "만들기를 시작했다"는 표시는 남는다. 쓰기 훅이 이 실행에서 기준을 만들려 했다는 사실이라 읽기만 판정이 일반 칸(게이트)으로 가는 쪽(닫는 쪽)이다
    assert!(run.verification_started());
    let before = deps.log().len();
    let made = build(&deps, &run).await.unwrap();
    assert_eq!(deps.log()[before..].first().map(String::as_str), Some("step:Boot"), "버려진 뒤의 호출이 처음부터 다시 만들지 않았다");
    assert!(run.verification_ready());
    drop(made);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 만드는_사이와_실패_뒤의_started는_node의_state_verification과_같다() {
    let (_dir, root) = tmp_root();
    let (_host, run) = new_run().await;
    // 처음에는 없다
    assert!(!run.verification_started() && !run.verification_ready());
    let deps = Arc::new(FakeDeps::new(&root));
    deps.inject("infra", Inject::Hang);
    let task = {
        let (deps, run) = (deps.clone(), run.clone());
        tokio::spawn(async move { terminal_verification(deps.as_ref(), &run).await })
    };
    tokio::time::timeout(TIMEOUT, deps.0.entered.notified()).await.unwrap();
    // 만드는 중: Node의 `state.verification !== undefined`는 참이고 준비는 아직이다
    assert!(run.verification_started() && !run.verification_ready());
    deps.0.stop.cancel();
    assert!(error_of(tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap()).aborted);
    // 실패해 버린 시도: Node는 `prepared.catch`가 비운다. 같다
    assert!(!run.verification_started() && !run.verification_ready());
    // 성공: 둘 다 참
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    build(&deps, &run).await.unwrap();
    assert!(run.verification_started() && run.verification_ready());
}

// ───────────────────────── 순환 없음, 바깥 동기화는 약한 참조 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 기준이_사라지면_작업_공간_추적기_게이트가_모두_사라진다() {
    let (_dir, root) = tmp_root();
    let (host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    let made = build(&deps, &run).await.unwrap();
    let (workspace, tracker, gate): (Weak<_>, Weak<_>, Weak<_>) = (Arc::downgrade(&made.workspace), Arc::downgrade(&made.tracker), Arc::downgrade(&made.gate));
    let whole = Arc::downgrade(&made);
    assert_eq!(deps.leaked(), 2, "읽개 클로저 둘(목록·지문)을 추적기가 쥐고 있다");
    drop(made);
    // 실행이 쥐고 있는 동안은 남는다
    assert!(whole.upgrade().is_some() && workspace.upgrade().is_some());
    // 실행이 떨어지면 모두 사라진다(순환이 있으면 남는다)
    host.runs.clear_if(run.ticket);
    drop(run);
    assert!(whole.upgrade().is_none(), "기준이 남았다");
    assert!(workspace.upgrade().is_none(), "작업 공간이 남았다(추적기와 순환)");
    assert!(tracker.upgrade().is_none(), "추적기가 남았다");
    assert!(gate.upgrade().is_none(), "게이트가 남았다");
    assert_eq!(deps.leaked(), 0, "읽개 클로저가 남았다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 보호_경로를_처음_쓰기_직전에_고정하기_전에_바깥_동기화가_돈다() {
    let (_dir, root) = tmp_root();
    std::fs::write(root.join("secret.txt"), "원래 글\n").unwrap();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    // 셸이 이미 이 보호 파일을 바꿨다(도구 밖 변경): 바깥 동기화가 그것을 바뀐 표에 먼저 옮겨야 한다
    *guard(&deps.0.pending) = vec!["secret.txt".to_owned()];
    deps.set_project(&project_json(&root, r#"{"protectedPaths":["secret.txt"]}"#, "[]"));
    let made = build(&deps, &run).await.unwrap();
    let before = deps.log().iter().filter(|line| line.as_str() == "pending").count();
    made.workspace.pin_before_write("secret.txt").await;
    let after = deps.log().iter().filter(|line| line.as_str() == "pending").count();
    assert_eq!(after, before + 1, "고정하기 직전에 바깥 동기화(추적기 sync)가 돌지 않았다");
    // 이미 바뀐 파일이라 고정하지 않았다: 같은 내용이어도 "되돌렸다"로 인정되지 않는다
    assert_eq!(made.workspace.restored_protected_files(&["secret.txt".to_owned()]), Vec::<String>::new(), "이미 바뀐 내용을 원래 내용으로 고정했다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 바뀌지_않은_보호_파일은_고정하고_되돌린_것으로_센다() {
    let (_dir, root) = tmp_root();
    std::fs::write(root.join("secret.txt"), "원래 글\n").unwrap();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    *guard(&deps.0.pending) = Vec::new();
    deps.set_project(&project_json(&root, r#"{"protectedPaths":["secret.txt"]}"#, "[]"));
    let made = build(&deps, &run).await.unwrap();
    made.workspace.pin_before_write("secret.txt").await;
    assert_eq!(made.workspace.restored_protected_files(&["secret.txt".to_owned()]), vec!["secret.txt".to_owned()]);
}

// ───────────────────────── 진짜 작업 복사본: 접착 ─────────────────────────

/// 생성 파일 후보를 주는 콜백(`generatedFilePaths`의 Rust 쪽). 세션의 `session_repo`가 쓰는 것과 같은 일을 한다
fn excluded_hook() -> Hook {
    Arc::new(|request: String| {
        Box::pin(async move {
            let parsed: Value = serde_json::from_str(&request).ok()?;
            if parsed.get("op").and_then(Value::as_str) != Some("excludedFiles") {
                return None;
            }
            let project_root = parsed.get("projectRoot").and_then(Value::as_str)?.to_owned();
            let files = tokio::task::spawn_blocking(move || generated_file_paths(&project_root)).await.ok()?.ok()?;
            Some(json!({ "ok": true, "files": files }).to_string())
        })
    })
}

async fn plain_repo(has_excluded: bool) -> (tempfile::TempDir, PathBuf) {
    world_home();
    let dir = tempfile::Builder::new().prefix("h4e-git-").tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap().join("p");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]).unwrap();
    git(&root, &["config", "core.ignorecase", "false"]).unwrap();
    git(&root, &["config", "core.precomposeunicode", "false"]).unwrap();
    std::fs::write(root.join("README.md"), "# demo\n").unwrap();
    std::fs::write(root.join("studio.yaml"), "version: 1\nname: demo\n").unwrap();
    if has_excluded {
        // 생성 파일은 git 추적에서 뺀다(체크포인트가 `.git/info/exclude`에 적는다)
        std::fs::write(root.join(".git/info/exclude"), "/studio.yaml\n").unwrap();
    }
    let hook = has_excluded.then(excluded_hook);
    init_checkpoint("git", root.to_str().unwrap(), None, &Author::default_author(), has_excluded, "세션 시작", hook).await.unwrap();
    (dir, root)
}

/// 진짜 읽개를 가짜 의존에 꽂는다(나머지 단계는 가짜)
fn real_readers(root: &Path) -> (PendingFiles, Fingerprinter) {
    let open = session_repo_opener(root.to_str().unwrap(), jangseung_io::checkpoint_clone::Author::default_author());
    (changes_outside_tools_reader(open.clone()), staged_fingerprint_reader(open))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 앞서_남은_비밀_파일은_봐주지_않고_거절로_남는다() {
    let (_git, root) = plain_repo(false).await;
    // 앞 실행이 남긴 비밀 파일(untracked)과 일반 변경
    std::fs::write(root.join(".env"), "TOKEN=secret\n").unwrap();
    std::fs::write(root.join("README.md"), "# demo\n수정\n").unwrap();
    let (_host, run) = new_run().await;
    let deps = FakeDeps::new(&root);
    deps.set_project(&project_json(&root, "{}", "[]"));
    *guard(&deps.0.readers) = Some(real_readers(&root));
    let made = build(&deps, &run).await.unwrap();
    // 기준을 만들 때 첫 동기화가 돌았다. 그 결과는 버려지지만 `tolerate_existing=false`라 거절은 "원래 있던 것"이 되지 않는다
    let outcome = made.tracker.sync().await.unwrap();
    assert_eq!(outcome.rejected, vec![".env".to_owned()], "앞서 남은 비밀 파일이 원래 있던 것으로 봐졌다");
    assert!(!made.workspace.changed_files().contains(&".env".to_owned()), "거절한 파일이 바뀐 표에 들어갔다");
    // 일반 변경은 알렸다(첫 동기화에서)
    assert!(made.workspace.changed_files().contains(&"README.md".to_owned()), "{:?}", made.workspace.changed_files());
    // 지문은 git이 스테이징할 때의 것(`blob:`)이다
    let tracked = made.tracker.tracked();
    let expected = git(&root, &["hash-object", "README.md"]).unwrap();
    assert_eq!(tracked.get("README.md").map(String::as_str), Some(format!("blob:{}", expected.trim()).as_str()), "{tracked:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 목록은_추적_파일과_생성_파일의_합집합이다() {
    let (_git, root) = plain_repo(true).await;
    // 추적 파일 변경, 추적 밖 생성 파일 변경, 둘 다 아닌 새 파일
    std::fs::write(root.join("README.md"), "# demo\n수정\n").unwrap();
    std::fs::write(root.join("studio.yaml"), "version: 1\nname: changed\n").unwrap();
    // 두 목록이 서로 다르다: 추적 목록에는 생성 파일이 없고 생성 파일 목록에는 추적 파일이 없다(합집합이 아니면 하나가 빠진다)
    let mut repo = session_repo(root.to_str().unwrap(), &jangseung_io::checkpoint_clone::Author::default_author());
    assert_eq!(jangseung_io::checkpoint_pending::pending_files(&mut repo).await.unwrap(), vec!["README.md".to_owned()]);
    assert_eq!(jangseung_io::checkpoint_pending::pending_excluded_files(&mut repo).await.unwrap(), vec!["studio.yaml".to_owned()]);
    let open = session_repo_opener(root.to_str().unwrap(), jangseung_io::checkpoint_clone::Author::default_author());
    let reader = changes_outside_tools_reader(open);
    let mut files = reader().await.unwrap();
    files.sort();
    assert_eq!(files, vec!["README.md".to_owned(), "studio.yaml".to_owned()], "생성 파일(studio.yaml)의 변경이 빠졌다: 확인 선언을 고친 것이 검증 없이 지나간다");
    // 같은 이름이 두 목록에 있어도 한 번만 나온다
    let unique: std::collections::HashSet<&String> = files.iter().collect();
    assert_eq!(unique.len(), files.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 읽개는_읽지_못하면_변경_없음이_아니라_오류다() {
    let (_git, root) = plain_repo(false).await;
    let missing = root.join("nope");
    let reader = changes_outside_tools_reader(session_repo_opener(missing.to_str().unwrap(), jangseung_io::checkpoint_clone::Author::default_author()));
    assert!(reader().await.is_err(), "저장소가 아닌 곳을 변경 없음으로 읽었다");
    let prints = staged_fingerprint_reader(session_repo_opener(missing.to_str().unwrap(), jangseung_io::checkpoint_clone::Author::default_author()));
    assert!(prints(vec!["a".to_owned()]).await.is_err());
    // 열지 못하는 열개(저장소 위치를 모름)도 오류다
    let failing: jangseung_server::engine::terminal_verification::RepoOpener = Arc::new(|| Err("작업 복사본 위치를 모릅니다".to_owned()));
    assert_eq!(changes_outside_tools_reader(failing.clone())().await.unwrap_err(), "작업 복사본 위치를 모릅니다");
    assert_eq!(staged_fingerprint_reader(failing)(vec!["a".to_owned()]).await.unwrap_err(), "작업 복사본 위치를 모릅니다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 지문_읽개는_스테이징할_때의_지문을_낸다() {
    let (_git, root) = plain_repo(false).await;
    std::fs::write(root.join("a.txt"), "내용\n").unwrap();
    let prints = staged_fingerprint_reader(session_repo_opener(root.to_str().unwrap(), jangseung_io::checkpoint_clone::Author::default_author()));
    let map = prints(vec!["a.txt".to_owned(), "gone.txt".to_owned()]).await.unwrap();
    let expected = git(&root, &["hash-object", "a.txt"]).unwrap();
    assert_eq!(map.get("a.txt").map(String::as_str), Some(format!("blob:{}", expected.trim()).as_str()));
    assert_eq!(map.get("gone.txt").map(String::as_str), Some("missing"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 세션의_저장소는_프롬프트_처리기와_같은_값으로_연다() {
    let repo = session_repo("/work/dir", &jangseung_io::checkpoint_clone::Author::default_author());
    assert_eq!((repo.root.as_str(), repo.git_bin.as_str()), ("/work/dir", "git"));
    assert!(repo.git_dir.is_none() && repo.start.is_none() && repo.subdir.is_none());
    assert!(repo.hook.is_some() && repo.has_excluded_files, "생성 파일 제공자가 빠졌다");
    let author = Author::default_author();
    assert_eq!(repo.author_email.as_deref(), Some(jangseung_guard::checkpoint_git::encode_reserved(&author.email).as_str()));
    assert_eq!(repo.author_name.as_deref(), Some(jangseung_guard::checkpoint_git::encode_reserved(&author.name).as_str()));
}
