//! 세션의 샌드박스 만들기(`LocalDockerProvider.create`, `packages/sandbox/src/docker/compose-provider.ts`)와 만들기 실패·뒷단계 실패 때의 되돌리기(ADR-260, #1531).
//! 컨테이너를 띄우지 않는다(`up`은 ⑤e). 지연 기동 세션이 만드는 것이 이것뿐이다: 작업 폴더, 평가 자산 복사본, override 파일.
//! `create_run`(ADR-263)이 좁은 대상의 만들기에서 부르고, 종료 정리(`shutdown`)는 서버의 종료 신호가 부른다.
//!
//! 순서(Node와 같다): 제공자 고르기 → 샌드박스 id → 작업 폴더 → [에지 스크립트 → 공개 URL 포트 미리 잡기 → 평가 자산 복사본 → `compose config`(마스크 계산) → override 쓰기].
//! 대괄호 안이 실패하면 이 호출이 만든 작업 폴더와 복사본 폴더만 지운다(`abort_create`). 이미 있는 Rust 코어(`jangseung_io::lifecycle_io`·`up_loop`, `jangseung_guard`)를 그대로 부른다.
//! 이 파일이 새로 옮긴 것: 제공자 고르기·id 만들기·포트 미리 잡기·override 입력 만들기·순서 엮기(TS에만 있던 것). 평가 자산 복사본은 `sandbox_assets`.
//!
//! 지우는 코드다(AGENTS.md "지우는 코드"). 지우는 쪽/막는 쪽: 되돌리기는 모두 **거부 목록처럼 동작**한다 — 샌드박스 id의 꼴(`is_sandbox_id`)이 아니면 아무것도 지우지 않고(`abort_create`·
//! `destroy_sandbox`가 스스로 다시 확인한다), 작업 폴더 이름이 `b-studio-<6자>`가 아니거나 절대 경로가 아니면 지우지 않으며, 링크는 링크 자리만 지운다.
//! 설정(홈·임시 폴더)이 Node와 같은 자리를 가리킨다고 확신할 수 없으면 `SandboxConfig::from_env`가 실패한다(만들지도 지우지도 않는다).
//!
//! Node와 다른 것(ADR-260): `compose config`에 제한 시간을 둔다(Node는 끝없이 기다린다). 파일 쓰기가 링크를 따라가지 않는다(`sandbox_assets`).

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jangseung_guard::compose_env::compose_environment;
use jangseung_guard::git_mask::AssetCopy;
use jangseung_guard::js;
use jangseung_guard::js_json::{JsObject, JsValue};
use jangseung_guard::secrets::Redactor;
use jangseung_guard::up_loop::Mask;
use jangseung_io::lifecycle_io::{abort_create, destroy_sandbox, is_sandbox_id, make_work_dir, DestroyInput, DestroyOutcome};
use jangseung_io::up_loop::{load_git_mask, write_override, ComposeRef, LoadProblem, WriteProblem};

use super::cleanup::CleanupConfig;
use super::sandbox_assets::{prepare_asset_copies, AssetContent, AssetSlot};
use crate::auth::Env;

/// 지금 제공자 이름(`LocalDockerProvider.name`)
pub const PROVIDER_NAME: &str = "local-docker";
/// 에지(출입구) 스크립트. Node는 `packages/sandbox/edge/edge.mjs`를 만들 때마다 읽는다. 같은 파일을 빌드 때 넣는다
pub const EDGE_SCRIPT: &str = include_str!("../../../../packages/sandbox/edge/edge.mjs");
/// `compose config` 한 번의 제한 시간 기본값(Node에는 없다)
pub const DEFAULT_CONFIG_TIMEOUT: Duration = Duration::from_secs(120);

/// 만들기·되돌리기·종료 정리가 읽는 설정
#[derive(Debug, Clone)]
pub struct SandboxConfig {
    pub(super) cleanup: CleanupConfig,
    /// 프로세스의 환경. docker에는 허용 목록만 넘긴다(`compose_environment`)
    base_env: Vec<(String, String)>,
    /// 프로세스의 작업 폴더(`process.cwd()`)
    process_cwd: String,
    edge_script: String,
    config_timeout: Duration,
    /// `sessionTerminalAllowed()`: 종료 정리가 세션 터미널의 컨테이너(`<id>-agent`)도 지울지(Node와 같다)
    terminal_allowed: bool,
}

/// 이 프로세스의 환경(UTF-8이 아닌 값은 U+FFFD로 바꾼다)
pub fn process_env() -> Vec<(String, String)> {
    std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect()
}

impl SandboxConfig {
    /// 환경에서 읽는다. Node와 같은 자리를 가리킨다고 확신할 수 없으면(상대 경로, 홈을 모름, 작업 폴더를 모름) 까닭을 돌려준다. 부르는 쪽이 501로 닫는다
    pub fn from_env(env: &Env, process_env: Vec<(String, String)>) -> Result<Self, String> {
        let cleanup = CleanupConfig::from_env(env)?;
        let process_cwd = std::env::current_dir().map_err(|_| "프로세스의 작업 폴더를 알 수 없습니다".to_owned())?.to_string_lossy().into_owned();
        if !process_cwd.starts_with('/') {
            return Err(format!("프로세스의 작업 폴더가 절대 경로가 아닙니다({process_cwd})"));
        }
        let terminal_allowed = super::create::resolve_terminal(env).allowed;
        Ok(Self { cleanup, base_env: process_env, process_cwd, edge_script: EDGE_SCRIPT.to_owned(), config_timeout: DEFAULT_CONFIG_TIMEOUT, terminal_allowed })
    }

    /// 시험용: 진짜 docker 대신 부를 실행 파일
    pub fn with_docker_bin(mut self, docker_bin: &str) -> Self {
        self.cleanup = self.cleanup.with_docker_bin(docker_bin);
        self
    }

    /// 시험용: 평가 자산 복사본의 루트(Node 시험은 `evaluationAssetRoot` 옵션으로 바꾼다)
    pub fn with_asset_root(mut self, root: &str) -> Self {
        self.cleanup.asset_root = root.to_owned();
        self
    }

    pub fn with_config_timeout(mut self, timeout: Duration) -> Self {
        self.config_timeout = timeout;
        self
    }

    pub fn docker_bin(&self) -> &str {
        &self.cleanup.docker_bin
    }

    pub fn asset_root(&self) -> &str {
        &self.cleanup.asset_root
    }

    /// docker를 띄울 때 넘기는 환경(프로세스의 환경. 종료 정리의 `spawn`이 환경을 물려주는 것과 같다)
    pub(super) fn base_env(&self) -> &[(String, String)] {
        &self.base_env
    }

    /// 프로세스의 작업 폴더(켜기 모듈이 읽는다, ADR-264)
    pub(super) fn process_cwd(&self) -> &str {
        &self.process_cwd
    }

    /// 에지 스크립트(켜기 모듈이 override를 다시 쓸 때 읽는다, ADR-264)
    pub(super) fn edge_script(&self) -> &str {
        &self.edge_script
    }

    /// 세션 터미널을 열 수 있는 서버인가(`sessionTerminalAllowed()`)
    pub fn terminal_allowed(&self) -> bool {
        self.terminal_allowed
    }

    pub fn tmp_dir(&self) -> &str {
        &self.cleanup.tmp_dir
    }

    /// `providerFromEnv()`가 던지는 글. 던지지 않으면 없다
    pub fn provider_error(&self) -> Option<&str> {
        self.cleanup.provider_error.as_deref()
    }
}

/// 만든 샌드박스(`LocalDockerSandbox`가 들고 있는 것). 컨테이너는 없다
#[derive(Clone)]
pub struct CreatedSandbox {
    pub id: String,
    /// 저장 파일의 `sandbox.provider`와 같다(`local-docker`)
    pub provider: &'static str,
    pub work_dir: String,
    pub override_path: String,
    pub host_ports: Vec<(String, u16)>,
    pub git_mask: Mask,
    pub evaluation_assets: Vec<AssetSlot>,
    project_root: String,
    compose_path: String,
    /// docker에 넘기는 환경(허용 목록 + 선언한 시크릿)
    docker_env: Vec<(String, String)>,
    /// 만들 때 시크릿 값을 받았는가(선언과 무관하게 실제로 받은 값). 켜기 모듈은 시크릿을 가리지 않으므로 있으면 켜지 않는다(ADR-264)
    has_secrets: bool,
    /// 켜기가 시작됐고 아직 끝까지 돌아오지 않았다. 켜기가 버려지면 참으로 남는다: override에 쓴 포트·마스크와 이 값이 어긋났을 수 있다
    boot_in_flight: bool,
}

/// 환경 값(시크릿 포함)은 찍지 않는다. 이름만 찍는다
impl std::fmt::Debug for CreatedSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedSandbox")
            .field("id", &self.id)
            .field("provider", &self.provider)
            .field("work_dir", &self.work_dir)
            .field("override_path", &self.override_path)
            .field("host_ports", &self.host_ports)
            .field("git_mask", &self.git_mask)
            .field("evaluation_assets", &self.evaluation_assets)
            .field("project_root", &self.project_root)
            .field("compose_path", &self.compose_path)
            .field("docker_env_names", &self.docker_env.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>())
            .field("has_secrets", &self.has_secrets)
            .field("boot_in_flight", &self.boot_in_flight)
            .finish()
    }
}

impl CreatedSandbox {
    /// 보관 세션(이전 서버가 남긴 세션)을 이어받을 때 "옛 켜기 값"의 자리를 채우는 **빈 샌드박스**. 컨테이너도 작업 폴더도 override 파일도 만들지 않는다(옛 샌드박스는 이미 내려갔다).
    /// 이 값으로 켜거나 내리지 않는다: 옛 켜기 값은 작업 복사본의 Git·저장 값을 읽는 데만 쓰이고 새 켜기 값이 만들어지면 버려진다
    /// `has_secrets: false`는 이어받기가 세션 시작 체크포인트에 시크릿 선언이 없음을 확인한 뒤에만 쓰인다(`resume_run`의 `ARCHIVED_START_SECRETS`): 만들 때 받는 시크릿 값은 그때의 선언에서 온다
    pub(super) fn archived_placeholder(id: &str, project_root: &str) -> CreatedSandbox {
        CreatedSandbox {
            id: id.to_owned(),
            provider: PROVIDER_NAME,
            work_dir: String::new(),
            override_path: String::new(),
            host_ports: Vec::new(),
            git_mask: Vec::new(),
            evaluation_assets: Vec::new(),
            project_root: project_root.to_owned(),
            compose_path: String::new(),
            docker_env: Vec::new(),
            has_secrets: false,
            boot_in_flight: false,
        }
    }

    pub(super) fn has_secrets(&self) -> bool {
        self.has_secrets
    }

    pub(super) fn boot_in_flight(&self) -> bool {
        self.boot_in_flight
    }

    pub(super) fn set_boot_in_flight(&mut self, value: bool) {
        self.boot_in_flight = value;
    }

    /// docker를 부를 대상(켜기 모듈이 읽는다, ADR-264)
    pub(super) fn compose_ref(&self, docker_bin: &str) -> ComposeRef {
        ComposeRef {
            docker_bin: docker_bin.to_owned(),
            env: Some(self.docker_env.clone()),
            project_root: self.project_root.clone(),
            compose_path: self.compose_path.clone(),
            project_name: Some(self.id.clone()),
        }
    }
}

/// 만들기 실패. `message`는 Node의 `error.message`와 같은 글이다(`SandboxError`는 `detail`이 있으면 `message\ndetail`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateError {
    pub message: String,
    pub platform: bool,
    /// 되돌리다 지우지 못한 것(원래 오류를 가리지 않는다)
    pub rollback_failures: Vec<String>,
}

pub(super) fn error(message: impl Into<String>, detail: Option<&str>, platform: bool) -> CreateError {
    let message = message.into();
    let message = match detail.filter(|d| !d.is_empty()) {
        Some(detail) => format!("{message}\n{}", js::trim(detail)),
        None => message,
    };
    CreateError { message, platform, rollback_failures: Vec::new() }
}

/// 샌드박스 id 끝의 16진 6자(`randomBytes(3).toString('hex')`)
fn random_hex6() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    hasher.write_u32(std::process::id());
    hasher.write_u64(COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
    format!("{:016x}", hasher.finish())[..6].to_owned()
}

fn str_prop<'a>(value: &'a JsValue, key: &str) -> Option<&'a str> {
    value.prop(key).and_then(JsValue::as_str)
}

/// `preallocatePublicUrlPorts`: 공개 주소를 참조하는 서비스(중복 없이 처음 나온 순서)마다 빈 호스트 포트를 하나씩 미리 잡는다
async fn preallocate_ports(project: &JsValue) -> Result<Vec<(String, u16)>, String> {
    let mut targets: Vec<String> = Vec::new();
    if let Some(JsValue::Arr(refs)) = project.prop("publicUrlRefs") {
        for reference in refs {
            if let Some(target) = str_prop(reference, "targetService") {
                if !targets.iter().any(|t| t == target) {
                    targets.push(target.to_owned());
                }
            }
        }
    }
    let mut out = Vec::new();
    for target in targets {
        let port = tokio::task::spawn_blocking(jangseung_io::host_port::find_free_host_port).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        out.push((target, port));
    }
    Ok(out)
}

/// `[[이름, 값], …]` 목록의 값만 `value_of`로 바꾼다(`project.managed.map(([name, service]) => [name, service.port])` 꼴). 목록이 없으면 `undefined`처럼 없다
fn map_pairs(project: &JsValue, key: &str, value_of: impl Fn(&JsValue) -> JsValue) -> Option<JsValue> {
    let JsValue::Arr(items) = project.prop(key)? else { return None };
    Some(JsValue::Arr(
        items
            .iter()
            .map(|item| match item {
                JsValue::Arr(parts) if parts.len() == 2 => JsValue::Arr(vec![parts[0].clone(), value_of(&parts[1])]),
                other => other.clone(),
            })
            .collect(),
    ))
}

/// `overrideInputJson`: `{ ...nativeProject(project), sandboxId, edgeScript, hostPorts }`. 값이 없는 필드는 JS의 `undefined`처럼 빠지고, 배열 안의 없는 값은 `null`이다
pub(super) fn override_input(project: &JsValue, sandbox_id: &str, edge_script: &str, host_ports: &[(String, u16)]) -> JsValue {
    let mut out = JsObject::new();
    if let Some(managed) = map_pairs(project, "managed", |service| service.prop("port").cloned().unwrap_or(JsValue::Null)) {
        out.set("managed", managed);
    }
    if let Some(services) = project.prop("composeServices") {
        out.set("composeServices", services.clone());
    }
    if let Some(secrets) = map_pairs(project, "secrets", |secret| secret.prop("services").cloned().unwrap_or(JsValue::Null)) {
        out.set("secrets", secrets);
    }
    let external = map_pairs(project, "external", |service| {
        let mut item = JsObject::new();
        for key in ["baseUrl", "policy"] {
            if let Some(value) = service.prop(key) {
                item.set(key, value.clone());
            }
        }
        JsValue::Obj(item)
    });
    if let Some(external) = external {
        out.set("external", external);
    }
    for key in ["egress", "resources", "publicUrlRefs"] {
        if let Some(value) = project.prop(key) {
            out.set(key, value.clone());
        }
    }
    out.set("sandboxId", JsValue::Str(sandbox_id.to_owned()));
    out.set("edgeScript", JsValue::Str(edge_script.to_owned()));
    let mut ports = JsObject::new();
    for (name, port) in host_ports {
        ports.set(name, JsValue::Num(f64::from(*port)));
    }
    out.set("hostPorts", JsValue::Obj(ports));
    JsValue::Obj(out)
}

/// `compose config`를 읽지 못한 결과를 Node의 `loadProblemError`와 같은 글로 바꾼다
pub(super) fn load_problem_error(problem: LoadProblem, redact: &Redactor) -> CreateError {
    match problem {
        LoadProblem::ConfigFailed(stderr) => {
            let shown = if js::trim(&stderr).is_empty() { "docker 실행 실패".to_owned() } else { stderr };
            error("compose 설정을 읽지 못해 서비스 컨테이너의 .git 보호를 정할 수 없습니다", Some(&redact.redact(&shown)), false)
        }
        LoadProblem::ConfigUnparsed => error("compose 설정(config --format json)을 해석하지 못해 서비스 컨테이너의 .git 보호를 정할 수 없습니다", None, false),
        LoadProblem::Mask(mask) => error(mask.message, mask.detail.as_deref(), mask.platform),
    }
}

/// 샌드박스를 만든다(`provider.create`). `project`는 `jangseung_io::spec_load::load_project`가 돌려준 값이다. `secrets`는 선언한 시크릿의 (이름, 값)이고,
/// `assets`는 마지막 체크포인트에서 꺼낸 평가 자산의 내용이다(둘 다 부르는 쪽이 정한다).
/// 실패하면 이 호출이 만든 작업 폴더와 복사본 폴더를 지운 뒤 원래 오류를 돌려준다(지우다 실패한 것은 `rollback_failures`)
pub async fn create_sandbox(config: &SandboxConfig, project: &JsValue, secrets: &[(String, String)], assets: &[AssetContent]) -> Result<CreatedSandbox, CreateError> {
    // 제공자 고르기(`providerFromEnv`): 틀린 설정이면 아무것도 만들기 전에 거절한다
    if let Some(message) = config.provider_error() {
        return Err(error(message, None, false));
    }
    let spec_name = project.prop("spec").and_then(|spec| str_prop(spec, "name")).ok_or_else(|| error("프로젝트 이름을 읽지 못해 샌드박스를 만들지 않았습니다", None, false))?;
    let id = format!("studio-{spec_name}-{}", random_hex6());
    // Node는 꼴을 보지 않고 만든다(스키마가 이름 꼴을 지킨다). 지우는 쪽이 거절할 id를 만들지 않는다
    if !is_sandbox_id(&id) {
        return Err(error(format!("샌드박스 id의 꼴이 맞지 않아 만들지 않았습니다: {id}"), None, false));
    }
    let root = str_prop(project, "root").ok_or_else(|| error("프로젝트 폴더를 읽지 못해 샌드박스를 만들지 않았습니다", None, false))?.to_owned();
    let compose_path = str_prop(project, "composePath").ok_or_else(|| error("compose 파일 경로를 읽지 못해 샌드박스를 만들지 않았습니다", None, false))?.to_owned();

    let work_dir = make_work_dir().await.map_err(|message| error(message, None, false))?;
    let override_path = jangseung_guard::node_path::join(&[&work_dir, "compose.override.yaml"]);
    let asset_root = config.asset_root().to_owned();
    let redactor = Redactor::new(secrets.to_vec());
    let docker_env = compose_environment(secrets, &config.base_env);

    let built = async {
        let host_ports = preallocate_ports(project).await.map_err(|message| error(message, None, false))?;
        let declared: Vec<String> = match project.prop("spec").and_then(|spec| spec.prop("workflow")).and_then(|workflow| workflow.prop("evaluationAssets")) {
            Some(JsValue::Arr(items)) => items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        };
        let (declared_c, root_c, id_c, assets_c) = (declared, asset_root.clone(), id.clone(), assets.to_vec());
        let slots = tokio::task::spawn_blocking(move || prepare_asset_copies(&declared_c, &root_c, &id_c, &assets_c))
            .await
            .map_err(|e| error(e.to_string(), None, false))?
            .map_err(|message| error(message, None, false))?;
        let compose = ComposeRef { docker_bin: config.docker_bin().to_owned(), env: Some(docker_env.clone()), project_root: root.clone(), compose_path: compose_path.clone(), project_name: Some(id.clone()) };
        let copies: Vec<AssetCopy> = slots.iter().map(|slot| AssetCopy { path: slot.path.clone(), source: slot.source.clone() }).collect();
        let mask = match tokio::time::timeout(config.config_timeout, load_git_mask(&compose, &copies, &config.process_cwd)).await {
            Ok(Ok(mask)) => mask,
            Ok(Err(problem)) => return Err(load_problem_error(problem, &redactor)),
            Err(_) => return Err(error("compose 설정을 읽지 못해 서비스 컨테이너의 .git 보호를 정할 수 없습니다", Some(&format!("docker compose config가 {}초 안에 끝나지 않았습니다", config.config_timeout.as_secs())), true)),
        };
        let input = override_input(project, &id, &config.edge_script, &host_ports);
        match write_override(&override_path, &input, &mask).await {
            Ok(()) => {}
            Err(WriteProblem::Build(message)) => return Err(error(message, None, false)),
            Err(WriteProblem::Write(message)) => return Err(error("compose override 파일을 쓰지 못했습니다", Some(&message), true)),
        }
        Ok((host_ports, slots, mask))
    }
    .await;

    match built {
        Ok((host_ports, evaluation_assets, git_mask)) => Ok(CreatedSandbox {
            id,
            provider: PROVIDER_NAME,
            work_dir,
            override_path,
            host_ports,
            git_mask,
            evaluation_assets,
            project_root: root,
            compose_path,
            docker_env,
            has_secrets: !secrets.is_empty(),
            boot_in_flight: false,
        }),
        Err(mut failure) => {
            // 샌드박스를 돌려주지 못하면 destroy도 불리지 않는다. 이 호출이 만든 것만 지운다
            failure.rollback_failures = abort_create(&work_dir, &asset_root, &id).await;
            Err(failure)
        }
    }
}

/// 만든 샌드박스를 지운다(`sandbox.destroy()`, 세션 만들기가 뒷단계에서 실패했을 때의 되돌리기): `compose down` → 이 샌드박스가 빌드한 이미지 → 작업 폴더 → 복사본 폴더.
/// 샌드박스 id의 꼴이 아니면 아무것도 부르지 않는다(`InvalidId`). 여러 번 불려도 같다(없는 것은 무시한다)
pub async fn destroy_created(config: &SandboxConfig, created: &CreatedSandbox) -> DestroyOutcome {
    destroy_sandbox(&DestroyInput {
        compose: created.compose_ref(config.docker_bin()),
        override_path: created.override_path.clone(),
        work_dir: created.work_dir.clone(),
        asset_root: config.asset_root().to_owned(),
        cwd: Some(config.tmp_dir().to_owned()),
    })
    .await
}
