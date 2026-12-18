//! 게이트 호스트(`jangseung_io::gate_host::GateHost`)에 꽂을 진짜 `GateEffects`의 읽기 효과(H6e-2a, ADR-328, #1784). **어디에도 잇지 않았다**(시험이 부른다).
//!
//! 채우는 메서드는 아홉이다: `emit`·`redact`·`test_changes`·`baseline_snapshot`·`find_secrets`·`auto_lstat`·`auto_read_dir`·`auto_read_file`. 나머지(서비스 안 명령·다시 띄우기·자원·로그·주소·HTTP·화면·부하)는
//! 기본 `missing` 그대로다(e-2b·e-2c). 새 판정을 만들지 않았다: 시험 변경은 `checkpoint_changes::pending_test_changes`, 변경 전 재료는 `baseline_from_checkpoints`, 시크릿은 `checkpoint_hooks`의 같은 규칙,
//! 자동 읽기는 링크를 따라가지 않는 `workspace_io`를 감싼다.
//!
//! **막는 쪽/여는 쪽.** 빈 답이 통과로 이어지는 효과(`find_secrets`의 빈 목록·`test_changes`의 빈 목록·자동 읽기의 "없음")는 **여는 쪽**이다. 그래서 읽지 못함·상한 초과·링크·모르는 모양은 빈 답이 아니라 오류(`Err`)로 닫는다.
//! - 작업 공간(프로젝트 루트)과 변경을 읽는 저장소(작업 복사본)가 실제로 같은 폴더가 아니면(읽지 못해도) 모든 읽기가 `Err`다(`check_same_folder`: 확인하는 쪽과 읽는 쪽이 같은 입력이어야 한다).
//! - 자동 읽기는 숨긴 이름(`.env`류·생성물 폴더)이 낀 경로를 파일 시스템에 묻지 않고 `Err`로 닫는다(거부 목록: 대소문자·유니코드 접기·역슬래시를 `workspace_guard::is_denied`가 넓게 읽는다). 호스트도 거르지만 효과가 한 번 더 건다.
//! - 자동 읽기는 루트 서술자에서 조각마다 `O_NOFOLLOW`로 내려간다(링크·`..`·절대 경로·루트 밖은 `Err`). 이름은 파일 시스템이 푼다(문자열 비교가 아니다).
//! - "없음"(`Missing`)은 루트 폴더 자신이 아직 읽히는 것을 확인한 뒤에만 낸다(루트가 사라진 것을 "파일 없음"으로 읽지 않는다).
//! - 폴더 읽기는 항목을 **읽는 도중에** 센다(상한 + 1개째에서 멈추고 `Err`). 파일은 열린 서술자의 크기를 읽기 전에 본다. 읽는 동안 바뀐 파일은 `Irregular`다.
//! - 시크릿: 이 엔진의 세션은 시크릿 값을 쥐지 않는다(만들기·켜기가 거절). 쥔 세션이면 "없음"이라 답하지 않는다: `find_secrets`는 `Err`, `redact`는 원문을 돌려주지 않고 고정 글을 돌려준다.
//!   가림은 호스트가 자르기 전에·찾기 전에 부른다(이 효과는 받은 글을 그대로 가린다).
//!   켜기 거름은 만들 때·다시 켤 때만 보므로 세션 중에 studio.yaml에 선언이 들어올 수 있다(#1879, ADR-356). `find_secrets`는 부를 때마다 **그 시점의 선언**(만들 때 쥔 시크릿 ∪
//!   기억한 마지막 체크포인트의 커밋 판·생성 파일 스냅샷 ∪ 작업 복사본의 studio.yaml, `close_revert::secrets_undeclared_now`)이 없음을 확인했을 때만 빈 목록이다.
//!   선언이 있거나 확인하지 못하면 `Err`(모름)이고 호스트는 그것을 통과가 아니라 검증을 끝내지 못한 것으로 닫는다. 바뀐 파일이 없으면 호스트가 부르지 않아 막지 않는다.
//!   예외 하나(Node와 같다): 확인하지 못한 까닭이 작업 복사본 studio.yaml의 **형식 오류 하나뿐**이면 빈 목록을 돌려주고 판정은 게이트의 선언 오류("읽을 수 없게 바꿨습니다")에 맡긴다.
//!   이때도 체크포인트는 예외 없이 거절한다(`checkpoint_commit`). 가림은 값을 몰라 가릴 수 없으므로 원문을 그대로 돌려주고, 확인하지 못한 사실을 세션에 한 번 알린다(이름·경로·값 없음).
//!
//! Node와 다른 것(시험으로 고정): ① `emit`은 표에 세션이 없으면 오류다(Node는 빠진 세션에도 이벤트를 쌓는다). ② 자동 읽기는 숨긴 이름이 낀 경로를 `Err`로 닫는다(Node `workspace.lstat`도 던진다).
//! ③ 폴더 상한은 숨긴 이름까지 센다. ④ UTF-8이 아닌 이름은 손실 변환하지 않고 `Err`다. ⑤ 모든 읽기 앞에 프로젝트 루트와 작업 복사본이 같은 폴더인지 본다(Node는 같은 값을 두 번 따로 쥔다).

use std::path::Path;
use std::sync::Arc;

use jangseung_guard::js_json::{object, JsValue};
use jangseung_guard::test_weakening::Change;
use jangseung_guard::workspace_guard::is_denied;
use jangseung_io::checkpoint_changes::{baseline_from_checkpoints, pending_test_changes, BaselineSnapshot};
use jangseung_io::checkpoint_remote::Repo;
use jangseung_io::gate_host::{BrowserFuture, BrowserRunRequest, LoadRequest, AutoDirEntry, AutoFileRead, AutoNode, EffectFuture, ExecOutput, GateEffects, SandboxFailure, SandboxFuture, ServiceLogs, ServiceRequest, ServiceResponse, ServiceUsage};
use jangseung_io::workspace_io::{self, FileRead, Kind};

use super::boot_run::LiveBoot;
use super::checkpoint_hooks::{find_secrets_rule, redact_rule};
use super::cleanup::iso_now;
use super::close_revert::EngineRevertEffects;
use super::gate_browser::{browser_future, save_future, BrowserRunner, BrowserSetup};
use super::gate_sandbox::{SandboxLimits, SandboxPart};
use super::sandbox_boot::BootOptions;
use super::sandbox_create::SandboxConfig;
use super::serve::{locked, EngineApp, Shared, State};
use super::terminal_prompt::fail_text;
use super::terminal_run::ActiveRun;
use super::terminal_verification::{check_same_folder, last_checkpoint_sha};

/// 그 시점의 studio.yaml이 시크릿을 선언했거나 그 선언을 확인하지 못해 바뀐 파일의 시크릿 검사를 끝내지 못했다(#1879). 서버 경로와 이름을 싣지 않는다(까닭은 서버 로그에)
pub const GATE_SECRETS_UNKNOWN: &str = "작업 복사본이나 마지막 체크포인트의 studio.yaml이 시크릿을 선언했거나 그 선언을 확인하지 못해 바뀐 파일의 시크릿 검사를 끝내지 못했습니다(까닭은 서버 로그에 있습니다)";

/// 시크릿 값을 쥔 세션이 가릴 수 없을 때 `redact`가 돌려주는 글(원문을 내보내지 않는다)
pub const REDACT_REFUSED: &str = "[가림 불가: 시크릿 값을 쥔 세션이라 글을 내보내지 않습니다]";

/// 세션 하나와 그 열린 실행에 묶인 읽기 효과
#[derive(Clone)]
pub struct EngineGateEffects {
    pub(super) boot: Arc<LiveBoot>,
    pub(super) shared: Shared,
    pub(super) id: String,
    pub(super) run_id: String,
    /// 시험이 어긋난 프로젝트 루트를 흉내 내려고 쓴다(없으면 세션의 프로젝트 값에서 읽는다)
    project_root: Option<String>,
    /// 시험이 시크릿을 쥔 세션을 흉내 내려고 쓴다. **닫는 쪽으로만** 바꾼다(켜 두면 세션이 시크릿을 쥐지 않아도 쥔 것으로 읽는다. 끄는 길은 없다)
    secrets_held: bool,
    reader: Arc<EngineRevertEffects>,
    /// 샌드박스 효과가 쓰는 값(H6e-2b). 잇지 않았으면(`None`) 샌드박스 효과는 모두 `missing`이다. 설정을 읽지 못했으면 그 까닭이 들어 있다
    pub(super) sandbox: Option<Result<Arc<SandboxPart>, String>>,
    pub(super) limits: SandboxLimits,
    /// 화면 확인 러너(H6e-2c). 시험이 가짜로 바꾼다
    pub(super) browser: BrowserSetup,
}

impl EngineGateEffects {
    pub fn new(boot: Arc<LiveBoot>, shared: Shared, id: &str, run_id: &str) -> Self {
        let reader = Arc::new(EngineRevertEffects::new(boot.clone(), shared.clone(), id));
        EngineGateEffects { boot, shared, id: id.to_owned(), run_id: run_id.to_owned(), project_root: None, secrets_held: false, reader, sandbox: None, limits: SandboxLimits::default(), browser: BrowserSetup::default() }
    }

    /// 프로젝트 루트를 고정한다(시험: 작업 복사본과 다른 폴더를 가리키게 해 모든 읽기가 닫히는지 본다)
    pub fn with_project_root(mut self, root: &str) -> Self {
        self.project_root = Some(root.to_owned());
        self
    }

    /// 시크릿 값을 쥔 세션인 것으로 읽는다(시험: 시크릿 효과가 "없음"이라 답하지 않고 닫는지 본다)
    pub fn with_secrets_held(mut self) -> Self {
        self.secrets_held = true;
        self
    }

    /// 샌드박스 효과(서비스 안 명령·다시 띄우기·자원·로그·주소·HTTP)가 쓸 설정을 잇는다(H6e-2b). 잇지 않은 효과의 해당 메서드는 `missing`이다
    #[must_use]
    pub fn with_sandbox(mut self, config: Result<SandboxConfig, String>, options: BootOptions) -> Self {
        self.sandbox = Some(config.map(|config| Arc::new(SandboxPart::new(config, options))));
        self
    }

    /// 읽는 양·시간 상한을 바꾼다(시험이 큰 출력과 긴 시간을 기다리지 않으려고 쓴다)
    #[must_use]
    pub fn with_sandbox_limits(mut self, limits: SandboxLimits) -> Self {
        self.limits = limits;
        self
    }

    /// 화면 확인 러너와 실행 파일 목록을 바꾼다(시험이 진짜 Chromium을 띄우지 않으려고 쓴다)
    #[must_use]
    pub fn with_browser(mut self, executables: Option<Vec<String>>, runner: BrowserRunner) -> Self {
        self.browser = BrowserSetup { executables, runner };
        self
    }

    fn has_secrets(&self) -> bool {
        self.secrets_held || self.boot.has_secrets()
    }

    /// 체크포인트 저장소(`session.checkpoints`): 체크포인트를 남기는 쪽이 쓰는 것과 **같은 함수**로 연다
    fn repo(&self) -> Repo {
        self.reader.repo()
    }

    /// 프로젝트 루트. 작업 트리(작업 복사본, 내 폴더 방식은 사용자 폴더)와 실제로 같은 폴더일 때만 돌려준다(읽지 못해도 `Err`).
    /// 내 폴더 방식은 사용자 폴더 자리가 만들 때의 폴더인지도 먼저 본다: 자리가 링크로 바뀌면 루트와 작업 트리가 같은 링크 너머로 풀려 같은 폴더 확인만으로는 통과한다(#1883)
    async fn checked_root(&self) -> Result<String, String> {
        let root = match &self.project_root {
            Some(root) => root.clone(),
            None => self.boot.project().prop("root").and_then(JsValue::as_str).map(str::to_owned).ok_or_else(|| "프로젝트 값에서 root를 읽지 못했습니다".to_owned())?,
        };
        self.boot.local_folder_unchanged()?;
        check_same_folder(&root, self.boot.work_tree()).await?;
        Ok(root)
    }

    fn checkpoint_sha(&self) -> Result<Option<String>, String> {
        locked(&self.shared).get(&self.id).map(|entry| last_checkpoint_sha(entry.snapshot())).ok_or_else(|| "세션이 표에 없어 마지막 체크포인트를 읽지 못했습니다".to_owned())?
    }
}

/// 숨긴 이름이 낀 경로인가. 거부 목록이라 역슬래시도 구분자로 읽는다(넓게)
fn is_hidden(path: &str) -> bool {
    path.replace('\\', "/").split('/').any(is_denied)
}

fn hidden_failure() -> SandboxFailure {
    SandboxFailure::new("숨긴 이름이 낀 경로는 읽지 않습니다")
}

fn read_failure(failure: &workspace_io::Failure) -> SandboxFailure {
    SandboxFailure::new(format!("프로젝트 안 경로를 읽지 못했습니다({})", failure.code()))
}

fn node_of(kind: Kind) -> AutoNode {
    match kind {
        Kind::File => AutoNode::File,
        Kind::Dir => AutoNode::Dir,
        Kind::Link => AutoNode::Link,
        Kind::Other => AutoNode::Other,
    }
}

/// 루트 폴더 자신이 아직 읽히는가. "없음"을 낼 때만 본다(루트가 사라진 것을 파일 없음으로 읽지 않는다)
fn root_alive(root: &Path) -> bool {
    matches!(workspace_io::lstat_project_file(root, "."), Ok(stat) if stat.kind == Kind::Dir)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, SandboxFailure> + Send + 'static) -> Result<T, SandboxFailure> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(_) => Err(SandboxFailure::new("프로젝트 안 경로를 읽는 작업이 끝나지 못했습니다")),
    }
}

impl GateEffects for EngineGateEffects {
    fn emit(&self, event: &JsValue) -> Result<(), String> {
        // 토큰은 러너만 낸다(세션 이벤트에 없다). 게이트와 도구가 내는 것만 옮긴다(Node `onEvent`)
        if event.prop("type").and_then(JsValue::as_str) == Some("tokens") {
            return Ok(());
        }
        let wrapped = object(vec![("type", Some(JsValue::str("agent"))), ("runId", Some(JsValue::str(&self.run_id))), ("event", Some(event.clone()))]);
        match locked(&self.shared).entry_mut(&self.id) {
            Some(entry) => entry.emit_event(&wrapped, iso_now()),
            None => Err("세션이 표에 없어 이벤트를 내지 못했습니다".to_owned()),
        }
    }

    fn redact(&self, text: &str) -> String {
        redact_rule(self.has_secrets(), text).unwrap_or_else(|| REDACT_REFUSED.to_owned())
    }

    fn test_changes(&self) -> EffectFuture<Vec<Change>> {
        let this = self.clone();
        Box::pin(async move {
            this.checked_root().await?;
            let mut repo = this.repo();
            pending_test_changes(&mut repo).await.map_err(|fail| fail_text(&fail))
        })
    }

    fn baseline_snapshot(&self) -> SandboxFuture<BaselineSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.checked_root().await.map_err(SandboxFailure::new)?;
            // 서버가 아는 마지막 체크포인트(`session.snapshot.checkpoints[0]`)다. 저장소의 HEAD가 아니다. 읽지 못하면 "기준 없음"이 아니라 오류다
            let sha = this.checkpoint_sha().map_err(SandboxFailure::new)?;
            let mut repo = this.repo();
            Ok(baseline_from_checkpoints(&mut repo, sha.as_deref()).await)
        })
    }

    fn find_secrets(&self, _content: &str) -> SandboxFuture<Vec<String>> {
        let this = self.clone();
        Box::pin(async move {
            find_secrets_rule(this.has_secrets()).ok_or_else(|| SandboxFailure::new("시크릿 값을 쥔 세션이라 바뀐 파일에서 시크릿을 찾지 못했습니다"))?;
            // 그 시점의 선언(#1879). 서버가 아는 마지막 체크포인트(Node `snapshot.checkpoints[0]`)의 선언을 본다. 커밋은 이것과 기억한 Git이 같을 때만 남는다(`MemoryDisagrees`)
            let sha = this.checkpoint_sha().ok().flatten();
            match this.reader.check_secrets_now(sha.as_deref()).await {
                Ok(()) => Ok(Vec::new()),
                // 까닭이 작업 복사본 studio.yaml의 형식 오류 하나뿐이면 게이트가 같은 파일을 다시 읽다 선언 오류로 돌려보낸다(에이전트가 고칠 수 있다). 체크포인트는 따로 거절한다
                Err(unconfirmed) if unconfirmed.only_working_spec_invalid => Ok(Vec::new()),
                Err(_) => Err(SandboxFailure::new(GATE_SECRETS_UNKNOWN)),
            }
        })
    }

    fn stray_processes(&self, services: Vec<String>) -> SandboxFuture<Vec<jangseung_io::readiness_io::StrayReport>> {
        let this = self.clone();
        Box::pin(async move { this.sb_stray(services).await })
    }

    fn sync(&self, files: Vec<String>) -> SandboxFuture<f64> {
        let this = self.clone();
        Box::pin(async move { this.sb_sync(files).await })
    }

    fn restart(&self, service: String) -> SandboxFuture<()> {
        let this = self.clone();
        Box::pin(async move { this.sb_restart(service).await })
    }

    fn stats(&self) -> SandboxFuture<Vec<ServiceUsage>> {
        let this = self.clone();
        Box::pin(async move { this.sb_stats().await })
    }

    fn logs(&self, service: String) -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceLogs> + Send>> {
        let this = self.clone();
        Box::pin(async move { this.sb_logs(service).await })
    }

    fn exec(&self, service: String, command: Vec<String>) -> SandboxFuture<ExecOutput> {
        let this = self.clone();
        Box::pin(async move { this.sb_exec(service, command, None).await })
    }

    fn exec_with_input(&self, service: String, command: Vec<String>, input: String) -> SandboxFuture<ExecOutput> {
        let this = self.clone();
        Box::pin(async move { this.sb_exec(service, command, Some(input)).await })
    }

    fn endpoint(&self, service: String) -> SandboxFuture<String> {
        let this = self.clone();
        Box::pin(async move { this.sb_endpoint(service).await })
    }

    fn request_service(&self, request: ServiceRequest) -> SandboxFuture<ServiceResponse> {
        let this = self.clone();
        Box::pin(async move {
            let cap = this.limits.service_body_cap;
            this.sb_http(request, cap).await
        })
    }

    fn fetch_page(&self, href: String) -> SandboxFuture<ServiceResponse> {
        let this = self.clone();
        Box::pin(async move {
            let cap = this.limits.page_body_cap;
            this.sb_http(ServiceRequest { href, method: "GET".to_owned(), headers: Vec::new(), body: None }, cap).await
        })
    }

    fn run_browser(&self, request: BrowserRunRequest) -> BrowserFuture {
        browser_future(self.clone(), request)
    }

    fn saves_artifacts(&self) -> bool {
        self.br_saves_artifacts()
    }

    fn save_artifact(&self, name: String, data: Vec<u8>) -> SandboxFuture<String> {
        save_future(self.clone(), name, data)
    }

    fn load_supported(&self) -> Result<bool, SandboxFailure> {
        self.ld_supported()
    }

    fn run_load(&self, request: LoadRequest) -> SandboxFuture<JsValue> {
        let this = self.clone();
        Box::pin(async move { this.ld_run(request).await })
    }

    fn auto_lstat(&self, path: String) -> SandboxFuture<AutoNode> {
        let this = self.clone();
        Box::pin(async move {
            if is_hidden(&path) {
                return Err(hidden_failure());
            }
            let root = this.checked_root().await.map_err(SandboxFailure::new)?;
            blocking(move || {
                let root = Path::new(&root);
                match workspace_io::lstat_project_file(root, &path) {
                    Ok(stat) => Ok(node_of(stat.kind)),
                    Err(failure) if failure.is_missing() && root_alive(root) => Ok(AutoNode::Missing),
                    Err(failure) => Err(read_failure(&failure)),
                }
            })
            .await
        })
    }

    fn auto_read_dir(&self, path: String, limit: usize) -> SandboxFuture<Vec<AutoDirEntry>> {
        let this = self.clone();
        Box::pin(async move {
            if is_hidden(&path) {
                return Err(hidden_failure());
            }
            let root = this.checked_root().await.map_err(SandboxFailure::new)?;
            blocking(move || match workspace_io::read_dir_limited(Path::new(&root), &path, limit) {
                Ok(entries) => Ok(entries.into_iter().map(|entry| AutoDirEntry { name: entry.name, kind: node_of(entry.kind) }).collect()),
                Err(failure) => Err(read_failure(&failure)),
            })
            .await
        })
    }

    fn auto_read_file(&self, path: String, max_bytes: usize) -> SandboxFuture<AutoFileRead> {
        let this = self.clone();
        Box::pin(async move {
            if is_hidden(&path) {
                return Err(hidden_failure());
            }
            let root = this.checked_root().await.map_err(SandboxFailure::new)?;
            blocking(move || {
                let root = Path::new(&root);
                match workspace_io::read_project_file(root, &path, max_bytes as f64) {
                    FileRead::Bytes { content, complete: true } if content.len() <= max_bytes => Ok(AutoFileRead::Bytes(content)),
                    FileRead::Bytes { .. } => Ok(AutoFileRead::Irregular("읽는 동안 바뀌었거나 끝까지 읽지 못했습니다".to_owned())),
                    FileRead::Missing if root_alive(root) => Ok(AutoFileRead::Missing),
                    FileRead::Missing => Err(SandboxFailure::new("프로젝트 폴더를 읽지 못해 파일이 없는지 알 수 없습니다")),
                    FileRead::Irregular(reason) => Ok(AutoFileRead::Irregular(reason)),
                }
            })
            .await
        })
    }
}

impl LiveBoot {
    /// 이 세션과 열린 실행에 묶인 게이트 읽기 효과(H6e-2a). `run_id`는 `agent` 이벤트의 `runId`다
    pub fn gate_effects(self: &Arc<Self>, shared: &Shared, id: &str, run_id: &str) -> EngineGateEffects {
        EngineGateEffects::new(self.clone(), shared.clone(), id, run_id)
    }
}

impl EngineApp {
    /// 시험용: 이 엔진이 만든 살아 있는 세션에 묶인 게이트 효과를 **실행 없이** 만든다(읽기 효과와 샌드박스 효과를 모두 잇는다). 어디에도 잇지 않았다
    #[doc(hidden)]
    pub fn live_gate_effects(&self, session_id: &str, run_id: &str) -> Result<EngineGateEffects, String> {
        let (boot, shared) = self.live_session(session_id).ok_or_else(|| "살아 있는 세션이 없습니다".to_owned())?;
        Ok(boot.gate_effects(&shared, session_id, run_id).with_sandbox(self.sandbox_config(), self.boot_options().clone()))
    }

    /// 이 엔진이 만든 살아 있는 세션의 **걸린 실행**에 묶인 게이트 읽기 효과. 세션이 없거나 이 프로세스가 만든 것이 아니거나 `run`이 이 세션에 걸린 실행이 아니면 `Err`다. 어디에도 잇지 않았다
    pub async fn terminal_gate_effects(&self, session_id: &str, run: &Arc<ActiveRun>) -> Result<EngineGateEffects, String> {
        let shared = match &*self.state().await {
            State::Ready(shared) => shared.clone(),
            State::Refused(reason) => return Err(reason.clone()),
        };
        let boot = {
            let table = locked(&shared);
            let entry = table.get(session_id).ok_or_else(|| "세션을 찾을 수 없습니다".to_owned())?;
            entry.live_boot().ok_or_else(|| "이 프로세스가 만든 세션이 아닙니다".to_owned())?
        };
        match boot.run_slot().current() {
            Some(current) if Arc::ptr_eq(&current, run) => {}
            _ => return Err("이 세션에 걸린 실행이 아니라 게이트 효과를 만들지 않았습니다".to_owned()),
        }
        Ok(boot.gate_effects(&shared, session_id, &run.id).with_sandbox(self.sandbox_config(), self.boot_options().clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 숨긴_이름이_낀_경로는_대소문자와_역슬래시와_깊이와_상관없이_숨긴다() {
        for path in [".env", ".ENV", ".env.local", "a/.env", "a/b/.Env.production", ".git/config", "node_modules/x", "a\\.env", "NODE_MODULES/x"] {
            assert!(is_hidden(path), "{path}");
        }
        for path in [".", "app/readme.txt", "src/env.ts", ".env.example", "environment/a.ts"] {
            assert!(!is_hidden(path), "{path}");
        }
    }

    #[test]
    fn 루트가_읽히는지는_폴더가_있을_때만_참이다() {
        let dir = tempfile::tempdir().unwrap();
        assert!(root_alive(dir.path()));
        let gone = dir.path().join("gone");
        assert!(!root_alive(&gone), "없는 루트");
        std::fs::write(dir.path().join("file"), "x").unwrap();
        assert!(!root_alive(&dir.path().join("file")), "파일은 루트가 아니다");
    }

    #[test]
    fn 시크릿을_쥔_세션의_가림은_원문을_돌려주지_않는다() {
        assert_eq!(redact_rule(false, "sk_abc").as_deref(), Some("sk_abc"));
        assert_eq!(redact_rule(true, "sk_abc"), None);
        assert_eq!(find_secrets_rule(false), Some(Vec::new()));
        assert_eq!(find_secrets_rule(true), None);
        assert!(!REDACT_REFUSED.contains("sk_abc"));
    }
}
