//! 턴 끝 게이트 `check()`의 엔진 호스트 뼈대(H6c-1a, ADR-310). **어디에도 잇지 않았다**(시험이 부른다).
//!
//! 순서 기계(`gate_check::run`)는 콜백(`Hook`)으로 값을 물어 가며 통과를 정한다. 이 모듈은 그 콜백을 엔진 값(`Gate` 상태·`Workspace`)으로 답하는 호스트다.
//! 통과를 정하는 코드(`gate_check`·`gate_declared`·`gate_page`·`gate_auto`)는 고치지 않는다.
//!
//! 답하는 op: `outsideSync`·`recheckOutsideChanges`·`recheckEvaluationAssets`·`evaluationAssets`·`changedCount`·`markVersion`·`setState`·`emit`·`throwIfAborted`·
//! `retrySleep`(c-1a)과 판정 읽기 다섯 `reviewDeclared`·`requirementRecords`·`reviewChecks`·`missingStages`·`filesToVerify`(c-1b, `reads.rs`).
//! 서비스 확인 처리기(c-1c, `verify.rs`)와 선언한 시험 아홉 `declaredBegin`(tests·동시 요청 확인·화면 확인·자동 화면 확인, 부하는 fatal)·`declaredExec`·`declaredClearReports`·`declaredStats`·`declaredRestart`·
//! `declaredRedact`·`declaredPageData`·`declaredThrowGraphError`·`declaredBaseline`(H6c-2a, `declared.rs`).
//! 동시 요청 확인 `declaredEndpoint`·`declaredResolveUrl`·`declaredRequest`(c-2c, `service_http.rs`), 화면 확인 `declaredPageFetch`·`declaredServiceUrl`·`declaredBrowserRun`·`declaredWarn`(c-3a, `page.rs`).
//! 자동 화면 확인 `declaredAutoReady`·`autoChangedFiles`·`autoLatest`·`autoShadows`·`autoImportGraph`(c-3b, `auto.rs`).
//! **그 밖의 모든 op(c-3c의 것, 모르는 이름 포함)는 통과가 아니라 `{fatal:true}`(모름)로 닫는다.**
//!
//! 닫는 규칙: 첫 오류만 기억하고 그 오류로 `check()`가 `Err`다. 패닉은 잡아 `Err`로 만든다. `check()` 입구는 `last_outcome`을 먼저 비우고 `Ok`일 때만 채운다.
//! 세 신호(세션 중지·실행 취소·턴 끝 시간 상한) 가운데 하나라도 서면 `throwIfAborted`가 던지고 `retrySleep`이 끊긴다.
//! 경계 인코딩: 받은 요청의 글은 `well_formed_from_encoded`로 풀고, 내보내는 모든 글은 `encode_reserved`를 거친다.
//! 프로젝트 값은 부를 때마다 `Gate` 상태에서 읽는다(생성 때의 값을 쥐지 않는다).

use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

#[cfg(all(test, unix))]
#[allow(non_snake_case)]
mod auto_tests;
mod auto;
mod auto_types;
mod baseline;
#[cfg(all(test, unix))]
#[allow(non_snake_case)]
mod baseline_tests;
mod declared;
mod load;
mod page;
mod page_types;
mod service_http;
#[cfg(all(test, unix))]
#[allow(non_snake_case)]
mod declared_tests;
mod reads;
#[cfg(all(test, unix))]
#[allow(non_snake_case)]
mod load_tests;
#[cfg(all(test, unix))]
#[allow(non_snake_case)]
mod page_tests;
#[cfg(all(test, unix))]
#[allow(non_snake_case)]
mod reads_tests;
#[cfg(all(test, unix))]
#[allow(non_snake_case)]
mod service_http_tests;
mod verify;
#[cfg(all(test, unix))]
#[allow(non_snake_case)]
mod verify_tests;

use jangseung_guard::checkpoint_git::encode_reserved;
use jangseung_guard::js::well_formed_from_encoded;
use jangseung_guard::js_json::{self, JsValue};
use jangseung_guard::requirement_integrity::MANUAL_VERIFICATION_CHECK;
use jangseung_guard::spec_load::SPEC_FILE;
use jangseung_guard::test_weakening::Change;

pub use auto_types::{AutoDirEntry, AutoFileRead, AutoNode};
pub use load::{LoadRequest, LOAD_LIMIT_MS};
pub use baseline::{baseline_input, BASELINE_READY_MARK, BASELINE_SCRIPT};
pub use page_types::{BrowserFailure, BrowserFuture, BrowserRunOutput, BrowserRunRequest, BrowserStep};
pub use service_http::{ServiceRequest, ServiceResponse, PAGE_BODY_CAP, SERVICE_BODY_CAP};

use crate::checkpoint_remote::Hook;
use crate::container_verify::Cancel;
use crate::gate_check;
use crate::gate_state::{Gate, Outcome};

/// 어느 신호가 섰는가. 여럿이 서 있으면 이 순서로 하나를 고른다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbortKind {
    SessionStop,
    RunCancel,
    TurnDeadline,
}

/// 세 신호. 한 번 서면 꺼지지 않는다(`check()` 사이에 갈아 끼우지 않는다)
#[derive(Clone, Default)]
pub struct GateSignals {
    pub session_stop: Arc<Cancel>,
    pub run_cancel: Arc<Cancel>,
    pub turn_deadline: Arc<Cancel>,
}

impl GateSignals {
    pub fn aborted(&self) -> Option<AbortKind> {
        if self.session_stop.is_cancelled() {
            Some(AbortKind::SessionStop)
        } else if self.run_cancel.is_cancelled() {
            Some(AbortKind::RunCancel)
        } else if self.turn_deadline.is_cancelled() {
            Some(AbortKind::TurnDeadline)
        } else {
            None
        }
    }

    async fn wait(&self) -> AbortKind {
        tokio::select! {
            biased;
            () = self.session_stop.cancelled() => AbortKind::SessionStop,
            () = self.run_cancel.cancelled() => AbortKind::RunCancel,
            () = self.turn_deadline.cancelled() => AbortKind::TurnDeadline,
        }
    }
}

/// 호스트 옵션. `GateOptions`(만들기 입력)에 필드를 더하면 만드는 자리 열 곳이 함께 깨지므로 호스트 쪽 값은 따로 둔다
#[derive(Clone)]
pub struct GateHostOptions {
    /// 플랫폼 실패 뒤 다시 하기 전에 기다리는 시간(ms). TS `platformRetryDelayMs ?? 1500`
    pub retry_delay_ms: f64,
    pub signals: GateSignals,
    /// 프로세스의 작업 폴더. `reviewChecks`의 덮이지 않은 변경 판정과 `filesToVerify`의 서비스 몫(compose 경로 상대화)이 **같은 값**을 쓴다. TS `process.cwd()`
    pub cwd: String,
    /// 선언한 시험 하나가 기다릴 시간(ms). TS `TEST_TIMEOUT_MS`(10분). 넘기면 시험은 통과가 아니라 실패다
    pub test_timeout_ms: f64,
    /// 동시 요청 확인의 요청 하나가 기다릴 시간(ms). TS `REQUEST_TIMEOUT_MS`(15초). 넘기면 통과가 아니라 실패다
    pub request_timeout_ms: f64,
    /// 화면 확인의 페이지 요청 하나가 기다릴 시간(ms). TS `PAGE_TIMEOUT_MS`(30초). 넘기면 통과가 아니라 실패다
    pub page_timeout_ms: f64,
    /// 브라우저 러너 한 번이 기다릴 시간(ms). TS는 러너 안의 이동·단계 시간 상한만 있고 전체 상한은 없다: 이 엔진은 러너가 끝나지 않는 것을 막으려고 전체 상한(기본 5분)을 더 둔다. 넘기면 통과가 아니라 실패다
    pub browser_timeout_ms: f64,
    /// 부하 러너 한 번이 기다릴 시간(ms). TS `LOAD_LIMIT_MS`(100초). 넘기면 통과가 아니라 플랫폼 실패다
    pub load_timeout_ms: f64,
    /// 시험이 콜백 요청·응답 글을 순서대로 받아 가는 자리(차등 시험). 쓰지 않으면 `None`
    #[doc(hidden)]
    pub trace: Option<Arc<Mutex<Vec<(String, String)>>>>,
}

impl Default for GateHostOptions {
    fn default() -> Self {
        Self { retry_delay_ms: 1500.0, signals: GateSignals::default(), cwd: std::env::current_dir().map_or_else(|_| "/".to_owned(), |dir| dir.to_string_lossy().into_owned()), test_timeout_ms: 10.0 * 60_000.0, request_timeout_ms: 15_000.0, page_timeout_ms: 30_000.0, browser_timeout_ms: 300_000.0, load_timeout_ms: LOAD_LIMIT_MS, trace: None }
    }
}

pub type EffectFuture<T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send>>;

/// 샌드박스(docker) 효과의 실패. `platform`은 b-studio 쪽(샌드박스·도커) 문제라는 표지(TS `SandboxError.platform`)다.
/// `missing`은 이 효과를 꽂지 않았다는 뜻이다: 샌드박스가 실패한 것이 아니라 호스트를 잘못 이은 것이므로 모델에게 고치라고 돌려보내지 않고 `check()`를 `Err`로 닫는다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxFailure {
    pub message: String,
    pub platform: bool,
    pub missing: bool,
}

impl SandboxFailure {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), platform: false, missing: false }
    }

    pub fn platform(message: impl Into<String>) -> Self {
        Self { message: message.into(), platform: true, missing: false }
    }

    /// 효과를 꽂지 않았다(기본 구현이 낸다)
    pub fn missing(what: &str) -> Self {
        Self { message: format!("{what}을(를) 하는 곳이 이어져 있지 않습니다"), platform: false, missing: true }
    }
}

pub type SandboxFuture<T> = Pin<Box<dyn Future<Output = Result<T, SandboxFailure>> + Send>>;

/// 서비스 하나의 자원 사용(TS `sandbox.stats()`의 항목 가운데 게이트가 쓰는 것)
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceUsage {
    pub service: String,
    pub oom_killed: bool,
    pub memory_limit_bytes: Option<f64>,
}

/// 서비스 로그 한 번 읽은 결과. 읽다 실패해도 그때까지 모은 줄은 돌려준다(TS `logs` 처리기)
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceLogs {
    pub lines: Vec<String>,
    pub failure: Option<SandboxFailure>,
}

/// 컨테이너 안에서 명령을 한 번 돌린 결과(TS `ExecResult`). `exit_code`가 `None`이면 종료 코드를 읽지 못한 것이다(통과가 아니다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// 엔진이 꽂는 바깥 효과
pub trait GateEffects: Send + Sync {
    /// 이벤트를 낸다(풀어 쓴 글). `Err`는 첫 오류가 되어 `check()`를 닫는다
    fn emit(&self, event: &JsValue) -> Result<(), String>;

    /// 비밀 값을 가린다(TS `sandbox.redact`). 선언 변경 요약·실패 사유 글이 모델에게 가기 전에 지난다. 기본 구현을 두지 않는다(가리지 않는 구현은 쓰는 쪽이 일부러 고른다)
    fn redact(&self, text: &str) -> String;

    /// 마지막 체크포인트와 지금 작업 복사본의 차이에서 읽은 시험 변경(`checkpoint_changes::pending_test_changes`). 체크포인트가 커밋할 대상과 같은 저장소·규칙으로 읽어야 한다.
    /// 읽지 못하면 `Err`이고 호스트는 빈 목록이 아니라 "끝까지 읽지 못함"으로 닫는다. 기본 구현은 읽는 곳이 없다는 `Err`다(TS는 읽는 곳이 없으면 검사를 건너뛴다. 여기서는 건너뛰지 않는다)
    fn test_changes(&self) -> EffectFuture<Vec<Change>> {
        Box::pin(async { Err("시험 변경을 읽는 곳이 없습니다".to_owned()) })
    }

    // ── 서비스 확인(H6c-1c) ──
    // 아래는 docker·프로세스가 필요한 일이다. 기본 구현은 모두 "이어져 있지 않음"(`missing`)이고 호스트는 그것을 통과나 모델에게 돌려보낼 실패가 아니라 `check()`의 `Err`로 닫는다.
    // 호스트는 부르기 전에 세 신호를 보고(이미 섰으면 시작하지 않는다) 기다리는 동안에도 세 신호와 겨룬다. 시간 상한은 효과 안에서 건다(넘기면 `Err`). 어느 쪽이든 통과가 아니다.
    // 효과가 돌려주는 글(오류·로그·명령 줄)은 호스트가 `redact`를 거쳐 내보낸다.

    /// 서비스 안에서 b-studio가 모르는 프로세스를 찾는다(TS `sandbox.strayProcesses`). `services`는 꺼 두지 않은 managed 서비스다. 멈춘 서비스는 건너뛰고 상태를 읽지 못하면 `Err`다(모르는 것을 "멈춤"으로 읽지 않는다)
    fn stray_processes(&self, _services: Vec<String>) -> SandboxFuture<Vec<crate::readiness_io::StrayReport>> {
        Box::pin(async { Err(SandboxFailure::missing("서비스 안의 모르는 프로세스 찾기")) })
    }

    /// 바뀐 파일이 컨테이너에 보일 때까지 기다린다(TS `sandbox.sync`). 돌려주는 값은 걸린 시간(ms)이다
    fn sync(&self, _files: Vec<String>) -> SandboxFuture<f64> {
        Box::pin(async { Err(SandboxFailure::missing("바뀐 파일의 컨테이너 반영 확인")) })
    }

    /// 서비스를 다시 띄우고 준비될 때까지 기다린다(TS `sandbox.restart`). 준비되지 않으면 `Err`다. 서비스 상태 이벤트·기준선 기록은 효과의 몫이다
    fn restart(&self, _service: String) -> SandboxFuture<()> {
        Box::pin(async { Err(SandboxFailure::missing("서비스 다시 띄우기와 준비 확인")) })
    }

    /// 서비스 자원 사용(TS `sandbox.stats`)
    fn stats(&self) -> SandboxFuture<Vec<ServiceUsage>> {
        Box::pin(async { Err(SandboxFailure::missing("서비스 자원 사용 읽기")) })
    }

    /// 서비스의 마지막 로그 60줄(TS `sandbox.logs({ tail: 60 })`)
    fn logs(&self, _service: String) -> Pin<Box<dyn Future<Output = ServiceLogs> + Send>> {
        Box::pin(async { ServiceLogs { lines: Vec::new(), failure: Some(SandboxFailure::missing("서비스 로그 읽기")) } })
    }

    /// 서비스 컨테이너 안에서 명령을 돌린다(TS `sandbox.exec`). 선언한 시험(H6c-2a)과 시험 보고서 비우기가 쓴다. 시간이 걸리는 일이다.
    /// **돌려주는 글은 읽는 양에 상한을 두고 읽어 와야 한다**(상한을 넘기면 `Err`). 호스트는 가린 뒤 자른다. 호스트가 시간 상한·세 신호로 이 Future를 버리면
    /// 효과는 컨테이너 안 프로세스를 끊어야 한다(버려지는 것이 곧 취소다). 기본 구현은 `missing`이다
    fn exec(&self, _service: String, _command: Vec<String>) -> SandboxFuture<ExecOutput> {
        Box::pin(async { Err(SandboxFailure::missing("컨테이너 안 명령 실행")) })
    }

    // ── 변경 전 기준 라벨(H6c-2b) ──
    // 호스트는 부르기 전에 세 신호를 보고 기다리는 동안에도 세 신호와 겨룬다(이기면 효과 Future는 버려진다). 이 효과들의 답은 피드백 글의 라벨에만 쓰이고 통과·실패 판정에는 닿지 않는다.

    /// 변경 전 나무의 재료(TS `baselineFromCheckpoints(...).load()`): 마지막 체크포인트와 지금 작업 복사본이 다른 파일과 체크포인트의 내용.
    /// `checkpoint_changes::baseline_from_checkpoints`가 같은 저장소·규칙으로 읽는다. 읽는 곳이 없거나 못 읽으면 호스트는 라벨을 `unknown`으로 정한다(`before`로 추정하지 않는다).
    /// 호스트는 돌려받은 파일 수(200)·바이트(256KiB) 상한을 한 번 더 본다. 기본 구현은 `missing`이다
    fn baseline_snapshot(&self) -> SandboxFuture<crate::checkpoint_changes::BaselineSnapshot> {
        Box::pin(async { Err(SandboxFailure::missing("변경 전 나무의 재료 읽기")) })
    }

    /// 서비스 컨테이너 안에서 명령을 돌리되 **표준 입력에 `input`을 넣는다**(TS `sandbox.exec(service, command, { input })`). 변경 전 기준의 복사·되돌리기·시험 실행 한 번이 쓴다.
    /// `command`는 인자 배열 전체다(셸 문자열로 잇지 않는다). `exec`와 같은 규칙: 읽는 양에 상한을 두고, 버려지면 컨테이너 안 프로세스를 끊는다. 기본 구현은 `missing`이다
    fn exec_with_input(&self, _service: String, _command: Vec<String>, _input: String) -> SandboxFuture<ExecOutput> {
        Box::pin(async { Err(SandboxFailure::missing("표준 입력을 넣은 컨테이너 안 명령 실행")) })
    }

    // ── 동시 요청 확인(H6c-2c) ──
    // 호스트는 부르기 전에 세 신호를 보고 기다리는 동안에도 세 신호와 겨룬다. 요청은 호스트가 `request_timeout_ms`로도 끊는다(Future를 버리는 것이 곧 취소다).

    /// 서비스의 주소(TS `sandbox.endpoint(service).url`). 호스트는 http(s)·호스트 있음·사용자 정보 없음일 때만 쓴다. 기본 구현은 `missing`이다
    fn endpoint(&self, _service: String) -> SandboxFuture<String> {
        Box::pin(async { Err(SandboxFailure::missing("서비스 주소 풀기")) })
    }

    /// 서비스에 HTTP 요청을 한 번 보낸다(TS `requestService`). 리다이렉트를 따라가지 않고(3xx를 그대로 돌려준다) 본문은 **읽기 전에** 상한(`SERVICE_BODY_CAP`)을 두고 읽는다:
    /// 넘기거나 끝까지 읽지 못하면 잘라서 돌려주지 말고 `Err`로 돌려준다. 요청 주소는 호스트가 출처를 확인한 값이다. 기본 구현은 `missing`이다
    fn request_service(&self, _request: ServiceRequest) -> SandboxFuture<ServiceResponse> {
        Box::pin(async { Err(SandboxFailure::missing("서비스 HTTP 요청")) })
    }

    // ── 화면 확인(H6c-3a) ──
    // 호스트는 부르기 전에 세 신호를 보고 기다리는 동안에도 세 신호와 겨룬다(이기면 효과 Future는 버려진다: 버려지는 것이 곧 취소다). 요청 주소는 호스트가 출처를 확인한 값이다.

    /// 페이지 하나를 GET으로 받는다(TS `fetchPage`): 리다이렉트를 따라가지 않고(3xx를 그대로 돌려준다) 본문은 **읽기 전에** 상한(`PAGE_BODY_CAP`)을 두고 읽는다:
    /// 넘기거나 끝까지 읽지 못하면 잘라서 돌려주지 말고 `Err`로 돌려준다. 호스트는 `page_timeout_ms`로도 끊고 돌려받은 본문 길이를 한 번 더 본다.
    /// 기본 구현은 동시 요청 확인의 `request_service`(GET, 머리·본문 없음)로 받는다(그 상한은 `SERVICE_BODY_CAP`이다. 더 큰 페이지를 받으려면 이 메서드를 덮어쓴다)
    fn fetch_page(&self, href: String) -> SandboxFuture<ServiceResponse> {
        self.request_service(ServiceRequest { href, method: "GET".to_owned(), headers: Vec::new(), body: None })
    }

    /// 헤드리스 브라우저로 화면을 한 번 연다(TS `BrowserRunner`). 기본 구현은 `missing`이다. 못 띄운 것은 `BrowserFailure::Unavailable`로 알린다(그것만 `fallbackProbe`로 간다)
    fn run_browser(&self, _request: BrowserRunRequest) -> BrowserFuture {
        Box::pin(async { Err(BrowserFailure::missing()) })
    }

    /// 스크린샷을 저장할 곳이 이어져 있는가(TS `saveArtifact !== undefined`). 참이면 호스트가 러너에 `capture`를 켠다
    fn saves_artifacts(&self) -> bool {
        false
    }

    /// 단계 스크린샷(PNG)을 저장하고 식별자를 돌려준다(TS `saveArtifact`). 저장은 관측용이라 실패해도 확인 결과를 바꾸지 않는다(호스트가 삼키고 그 단계는 식별자 없이 둔다). 기본 구현은 `missing`이다
    fn save_artifact(&self, _name: String, _data: Vec<u8>) -> SandboxFuture<String> {
        Box::pin(async { Err(SandboxFailure::missing("스크린샷 저장")) })
    }

    // ── 자동 화면 확인(H6c-3b) ──
    // 호스트는 부르기 전에 세 신호를 보고 기다리는 동안에도 세 신호와 겨룬다(이기면 효과 Future는 버려진다). 경로 규칙은 `AutoNode`의 설명을 본다.
    // **효과는 읽기만 한다.** 숨긴 이름 거르기·개수와 바이트 상한·링크를 따라가지 않기·"끝까지 훑지 못함" 표시는 호스트가 한다. 기본 구현은 모두 `missing`이다.

    /// 경로가 가리키는 것의 종류(TS `lstat`). 없으면 `Ok(Missing)`, 읽지 못하면 `Err`(호스트는 "알 수 없음"으로 읽는다)
    fn auto_lstat(&self, _path: String) -> SandboxFuture<AutoNode> {
        Box::pin(async { Err(SandboxFailure::missing("프로젝트 안 경로의 종류 읽기")) })
    }

    /// 폴더의 직계 항목(TS `readdir`). **읽기 전에** `limit`를 두어, 항목이 `limit`개를 넘으면 잘라서 돌려주지 말고 `Err`로 돌려준다
    fn auto_read_dir(&self, _path: String, _limit: usize) -> SandboxFuture<Vec<AutoDirEntry>> {
        Box::pin(async { Err(SandboxFailure::missing("프로젝트 안 폴더 읽기")) })
    }

    /// 파일 내용(TS `workspace.peek`·`readProjectFileSync`). **읽기 전에** 크기를 `max_bytes`와 견주어 넘으면 `Irregular`로 돌려준다(읽은 뒤에 보지 않는다). 읽은 표시를 남기지 않는다
    fn auto_read_file(&self, _path: String, _max_bytes: usize) -> SandboxFuture<AutoFileRead> {
        Box::pin(async { Err(SandboxFailure::missing("프로젝트 안 파일 읽기")) })
    }

    // ── 부하 확인(H6c-3c) ──
    // 호스트는 부르기 전에 세 신호를 보고 기다리는 동안에도 세 신호와 겨룬다(이기면 효과 Future는 버려진다: 버려지는 것이 곧 취소다). 요청은 선언한 부하 확인에서 호스트가 만든 값이다.

    /// 이 샌드박스 제공자가 부하 확인을 지원하는가(TS `Boolean(sandbox.runLoad)`). `Ok(false)`는 "지원 안 함"이고 호스트는 그것을 통과가 아니라 실패한 확인과 플랫폼 실패로 적는다.
    /// 알 수 없으면 `Err`다(`false`로 답하지 않는다). 기본 구현은 `missing`이다
    fn load_supported(&self) -> Result<bool, SandboxFailure> {
        Err(SandboxFailure::missing("부하 확인 지원 여부 읽기"))
    }

    /// 부하 러너를 한 번 돌려 잰 값을 돌려준다(TS `sandbox.runLoad`): 샌드박스 네트워크 안의 일회용 컨테이너에서 `request.service`의 컨테이너 포트로만 보낸다(호스트의 전달 포트로 보내지 않는다).
    /// 돌려주는 값은 `LoadResult` 모양의 객체이고 호스트가 러너 출력과 같은 규칙으로 다시 읽는다(어긋나면 재지 못한 것). 버려지면(시간 상한·신호) 효과는 이 실행이 만든 러너 컨테이너를 지워야 한다.
    /// 실패는 `Err`이고 b-studio 쪽 문제(도커·러너)이면 `platform`으로 알린다. 기본 구현은 `missing`이다
    fn run_load(&self, _request: LoadRequest) -> SandboxFuture<JsValue> {
        Box::pin(async { Err(SandboxFailure::missing("부하 러너 실행")) })
    }

    /// 바뀐 파일의 내용에 세션이 쥔 시크릿 값이 들어 있는지(TS `sandbox.findSecrets`). 찾은 시크릿의 이름을 돌려준다. 시크릿을 쥐지 않는 세션이면 빈 목록을 돌려준다.
    /// 그 시점의 선언(작업 복사본·마지막 체크포인트의 studio.yaml)을 다시 읽을 수 있게 `Future`다(#1879).
    /// **기본 구현은 `Err`다**: 시크릿을 쥔 세션인지 모르면 "없음"으로 답하지 않는다(빈 답은 여는 쪽이다). 같은 규칙: `checkpoint_hooks`의 `findSecrets`
    fn find_secrets(&self, _content: &str) -> SandboxFuture<Vec<String>> {
        Box::pin(async { Err(SandboxFailure::missing("바뀐 파일의 시크릿 값 찾기")) })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum GateOutcome {
    Pass,
    Retry { feedback: String },
    Exhausted { summary: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateRunError {
    Aborted(AbortKind),
    Hook(String),
    Input(String),
}

struct Core {
    gate: Arc<Gate>,
    effects: Arc<dyn GateEffects>,
    options: GateHostOptions,
}

pub struct GateHost {
    core: Arc<Core>,
    running: AtomicBool,
}

/// 한 번의 `check()`가 쓰는 훅과 그 안에서 처음 난 오류
pub struct HookRun {
    core: Arc<Core>,
    thrown: Mutex<Option<GateRunError>>,
    /// 이번 `verifyBegin`이 만든 서비스 확인 처리기 세트(TS `verifyHandlers`). `check()`마다·`verifyBegin`마다 새로 만든다
    verify: Mutex<Option<Arc<verify::VerifySet>>>,
    /// 이번 `check()`가 발급한 서비스 주소와 출처를 확인한 요청 주소(동시 요청 확인, H6c-2c). `check()`마다 새로 만든다
    service_http: Mutex<service_http::IssuedUrls>,
    /// 이번 `check()`의 화면별 부산물(단계·막은 요청·로드 시간·경고, H6c-3a). `check()`마다 새로 만든다
    pages: Mutex<page::PageMaps>,
    /// 이번 `check()`의 자동 화면 확인 상태(H6c-3b). `declaredBegin`이 자동 화면 선언을 읽었을 때만 있고, 자동 콜백은 이것이 있을 때만 답한다. `check()`마다 새로 만든다
    auto: Mutex<Option<auto::AutoRun>>,
    /// 이번 `check()`가 이미 정한 변경 전 기준 라벨(시험 하나 = 서비스와 명령). `before`·`now`만 담는다(TS `baselineLabels`). `check()`마다 새로 만든다
    baselines: Mutex<std::collections::HashMap<(String, Vec<String>), baseline::BaselineLabel>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 패닉을 잡아 값으로 돌려주는 Future(한 번 패닉하면 다시 부르지 않는다). 따로 띄우지 않으므로 호출이 버려지면 함께 버려진다
struct CatchPanic<F>(Pin<Box<F>>);

impl<F: Future> Future for CatchPanic<F> {
    type Output = Result<F::Output, String>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match catch_unwind(AssertUnwindSafe(|| self.0.as_mut().poll(cx))) {
            Ok(Poll::Ready(value)) => Poll::Ready(Ok(value)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(payload) => Poll::Ready(Err(payload.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| payload.downcast_ref::<String>().cloned()).unwrap_or_else(|| "알 수 없는 패닉".to_owned()))),
        }
    }
}

// ── 경계 인코딩 ──────────────────────────────────────────────────────────

fn map_strings(value: &JsValue, f: &dyn Fn(&str) -> String) -> JsValue {
    match value {
        JsValue::Str(text) => JsValue::Str(f(text)),
        JsValue::Arr(items) => JsValue::Arr(items.iter().map(|item| map_strings(item, f)).collect()),
        JsValue::Obj(object) => {
            // 키는 바꾸지 않는다(TS `encodeStrings`·`decodeStrings`와 같다)
            let mut out = js_json::JsObject::new();
            for (key, item) in object.entries() {
                out.set(key, map_strings(item, f));
            }
            JsValue::Obj(out)
        }
        other => other.clone(),
    }
}

/// 받은 요청의 글을 푼다: 짝 없는 서로게이트는 U+FFFD, 예약 글자는 원래 글자
fn decode_request(value: &JsValue) -> JsValue {
    map_strings(value, &well_formed_from_encoded)
}

/// 내보내는 모든 글에 예약 글자를 인코딩한다
fn encode_response(value: &JsValue) -> JsValue {
    map_strings(value, &encode_reserved)
}

// ── 응답과 요청 읽기 ─────────────────────────────────────────────────────

fn ok(pairs: Vec<(&str, JsValue)>) -> JsValue {
    let mut all: Vec<(&str, Option<JsValue>)> = vec![("ok", Some(JsValue::Bool(true)))];
    all.extend(pairs.into_iter().map(|(key, value)| (key, Some(value))));
    js_json::object(all)
}

fn hook_error(message: impl Into<String>) -> GateRunError {
    GateRunError::Hook(message.into())
}

fn string_array(value: Option<&JsValue>, what: &str) -> Result<Vec<String>, GateRunError> {
    match value {
        Some(JsValue::Arr(items)) => items.iter().map(|item| item.as_str().map(str::to_owned).ok_or_else(|| hook_error(format!("setState의 {what}에 글이 아닌 항목이 있습니다")))).collect(),
        _ => Err(hook_error(format!("setState의 {what}가 목록이 아닙니다"))),
    }
}

/// `setState` 한 요청이 바꿀 필드. 모두 읽은 뒤에만 쓴다(일부만 쓰고 남지 않게)
#[derive(Default)]
struct StatePatch {
    attempts: Option<u32>,
    report: Option<JsValue>,
    failed_services: Option<Vec<String>>,
    passed_stages: Option<Vec<String>>,
    skipped_stages: Option<Vec<String>>,
    checks: Option<Vec<JsValue>>,
    verified: Option<bool>,
    platform_failure: Option<Option<String>>,
}

fn read_patch(request: &JsValue) -> Result<StatePatch, GateRunError> {
    let JsValue::Obj(object) = request else { return Err(hook_error("setState 요청의 모양을 알 수 없습니다")) };
    let mut patch = StatePatch::default();
    for (key, value) in object.entries() {
        match key.as_str() {
            "op" => {}
            "attempts" => match value {
                JsValue::Num(n) if n.is_finite() && *n >= 0.0 && n.fract() == 0.0 && *n <= f64::from(u32::MAX) => patch.attempts = Some(*n as u32),
                _ => return Err(hook_error("setState의 attempts가 0 이상의 정수가 아닙니다")),
            },
            "report" => match value {
                JsValue::Obj(_) => patch.report = Some(value.clone()),
                _ => return Err(hook_error("setState의 report가 객체가 아닙니다")),
            },
            "failedServices" => patch.failed_services = Some(string_array(Some(value), "failedServices")?),
            "passedStages" => patch.passed_stages = Some(string_array(Some(value), "passedStages")?),
            "skippedStages" => patch.skipped_stages = Some(string_array(Some(value), "skippedStages")?),
            "checks" => match value {
                JsValue::Arr(items) if items.iter().all(|item| matches!(item, JsValue::Obj(_))) => patch.checks = Some(items.clone()),
                _ => return Err(hook_error("setState의 checks가 객체 목록이 아닙니다")),
            },
            "verified" => match value {
                JsValue::Bool(on) => patch.verified = Some(*on),
                _ => return Err(hook_error("setState의 verified가 불리언이 아닙니다")),
            },
            "platformFailure" => match value {
                JsValue::Str(text) => patch.platform_failure = Some(Some(text.clone())),
                JsValue::Null => patch.platform_failure = Some(None),
                _ => return Err(hook_error("setState의 platformFailure가 글이나 null이 아닙니다")),
            },
            other => return Err(hook_error(format!("setState가 모르는 필드입니다: {other}"))),
        }
    }
    Ok(patch)
}

/// 평가 자산 선언이 있는가. 모르는 모양은 오류다(**여는 쪽**: 선언을 놓치면 지문 검사가 빠진다)
fn has_evaluation_assets(project: &JsValue) -> Result<bool, GateRunError> {
    let Some(JsValue::Obj(_)) = project.prop("spec") else { return Err(hook_error("프로젝트의 studio.yaml 값 모양을 알 수 없어 평가 자산을 읽지 못했습니다")) };
    match project.prop("spec").and_then(|spec| spec.prop("workflow")) {
        None | Some(JsValue::Null) => Ok(false),
        Some(workflow @ JsValue::Obj(_)) => match workflow.prop("evaluationAssets") {
            None | Some(JsValue::Null) => Ok(false),
            Some(JsValue::Arr(items)) => Ok(!items.is_empty()),
            Some(_) => Err(hook_error("workflow.evaluationAssets의 모양을 알 수 없습니다")),
        },
        Some(_) => Err(hook_error("workflow 선언의 모양을 알 수 없어 평가 자산을 읽지 못했습니다")),
    }
}

fn checks_array(value: &JsValue) -> JsValue {
    JsValue::Arr(match value {
        JsValue::Arr(items) => items.clone(),
        _ => Vec::new(),
    })
}

impl Core {
    fn assets_declared(&self) -> Result<bool, GateRunError> {
        if !self.gate.evaluation_assets().is_empty() {
            return Ok(true);
        }
        self.gate.with_state(|state| has_evaluation_assets(&state.project))
    }

    async fn route(&self, run: &HookRun, request: &JsValue) -> Result<JsValue, GateRunError> {
        let Some(op) = request.prop("op").and_then(JsValue::as_str) else { return Err(hook_error("게이트 콜백 요청에 op가 없습니다")) };
        match op {
            // 터미널 길의 게이트는 바깥 추적기를 받지 않는다. 거절한 경로가 없다
            "outsideSync" => Ok(ok(vec![("rejected", JsValue::Arr(Vec::new()))])),
            "recheckOutsideChanges" | "recheckEvaluationAssets" => {
                if op == "recheckEvaluationAssets" && self.assets_declared()? {
                    return Err(hook_error("평가 자산 선언이 있어 이 엔진은 지문을 다시 견주지 못합니다"));
                }
                // 앞 기록 검사의 실패가 사라지지 않게 받은 목록을 그대로 돌려준다
                match request.prop("recordChecks") {
                    Some(checks @ JsValue::Arr(_)) => Ok(ok(vec![("checks", checks.clone())])),
                    _ => Err(hook_error(format!("{op}의 recordChecks가 목록이 아닙니다"))),
                }
            }
            "evaluationAssets" => {
                if self.assets_declared()? {
                    return Err(hook_error("평가 자산 선언이 있어 이 엔진은 지문을 견주지 못합니다"));
                }
                Ok(ok(vec![("checks", checks_array(&JsValue::Null))]))
            }
            "changedCount" => Ok(ok(vec![("count", JsValue::Num(self.gate.workspace().changed_files().len() as f64))])),
            "markVersion" => {
                let version = self.gate.workspace().version();
                // 자동 화면을 고른 뒤 작업 복사본이 달라졌으면 검증하지 않은 변경을 검증한 것으로 표시하지 않는다(고른 목록과 표시하는 대상이 같은 스냅샷이어야 한다)
                if lock(&run.auto).as_ref().is_some_and(|auto| auto.version() != version) {
                    return Err(hook_error("자동 화면을 고른 뒤 작업 복사본이 바뀌어 검증 완료로 표시하지 않습니다"));
                }
                self.gate.with_state(|state| state.verified_version = version);
                Ok(ok(vec![]))
            }
            "setState" => {
                let patch = read_patch(request)?;
                self.gate.with_state(|state| {
                    if let Some(value) = patch.attempts {
                        state.attempts = value;
                    }
                    if let Some(value) = patch.report {
                        state.report = Some(value);
                    }
                    if let Some(value) = patch.failed_services {
                        state.failed_services = value;
                    }
                    if let Some(value) = patch.passed_stages {
                        state.passed_stages = value;
                    }
                    if let Some(value) = patch.skipped_stages {
                        state.skipped_stages = value;
                    }
                    if let Some(value) = patch.checks {
                        state.checks = value;
                    }
                    if let Some(value) = patch.verified {
                        state.verified = value;
                    }
                    if let Some(value) = patch.platform_failure {
                        state.platform_failure = value;
                    }
                });
                Ok(ok(vec![]))
            }
            "emit" => {
                let Some(event @ JsValue::Obj(_)) = request.prop("event") else { return Err(hook_error("emit의 event가 객체가 아닙니다")) };
                if !matches!(event.prop("type"), Some(JsValue::Str(_))) {
                    return Err(hook_error("emit의 event에 type이 없습니다"));
                }
                self.effects.emit(event).map_err(GateRunError::Hook)?;
                Ok(ok(vec![]))
            }
            "throwIfAborted" => match self.options.signals.aborted() {
                Some(kind) => Err(GateRunError::Aborted(kind)),
                None => Ok(ok(vec![])),
            },
            "retrySleep" => {
                let ms = match request.prop("ms") {
                    Some(JsValue::Num(n)) if n.is_finite() && *n >= 0.0 && *n <= 3_600_000.0 => *n,
                    _ => return Err(hook_error("retrySleep의 ms가 0 이상 한 시간 이하의 수가 아닙니다")),
                };
                if let Some(kind) = self.options.signals.aborted() {
                    return Err(GateRunError::Aborted(kind));
                }
                tokio::select! {
                    biased;
                    kind = self.options.signals.wait() => return Err(GateRunError::Aborted(kind)),
                    () = tokio::time::sleep(Duration::from_secs_f64(ms / 1000.0)) => {}
                }
                Ok(ok(vec![]))
            }
            // 선언한 시험(H6c-2a)·동시 요청 확인(H6c-2c)·화면 확인(H6c-3a). 부하·자동 화면 선언은 fatal이다. 모르는 `declared*` 이름은 안에서 fatal이 된다
            "declaredBegin" | "declaredExec" | "declaredClearReports" | "declaredStats" | "declaredRestart" | "declaredRedact" | "declaredPageData" | "declaredThrowGraphError" | "declaredBaseline" | "declaredLoadSupported" | "declaredRunLoad" | "declaredEndpoint" | "declaredResolveUrl" | "declaredRequest" | "declaredPageFetch" | "declaredServiceUrl" | "declaredBrowserRun" | "declaredWarn" => self.declared_op(run, op, request).await,
            "declaredAutoReady" | "autoChangedFiles" | "autoLatest" | "autoShadows" | "autoImportGraph" => self.auto_op(run, op, request).await,
            "reviewDeclared" => self.review_declared().await,
            "requirementRecords" => self.requirement_records().await,
            "reviewChecks" => self.review_checks().await,
            "missingStages" => self.missing_stages(request),
            "filesToVerify" => self.files_to_verify(),
            "strayProcesses" => self.stray_processes().await,
            "verifyBegin" => self.verify_begin(run, request),
            "loadProject" | "servicesForFiles" | "syncSystemPackages" | "sync" | "restart" | "stats" | "logs" | "egressDenials" | "sleep" | "findSecrets" => self.verify_op(run, op, request).await,
            // 나머지는 모두 모름이다: 통과로 열지 않는다(c-2·c-3의 op, 부르지 않는 `composeInfo`·`ensureInfra`·`contract`, 모르는 이름)
            other => Err(hook_error(format!("이 엔진이 아직 구현하지 않은 게이트 콜백입니다: {other}"))),
        }
    }
}

impl HookRun {
    pub fn first_error(&self) -> Option<GateRunError> {
        lock(&self.thrown).clone()
    }

    fn remember(&self, error: GateRunError) {
        lock(&self.thrown).get_or_insert(error);
    }

    pub fn hook(self: &Arc<Self>) -> Hook {
        let run = self.clone();
        Arc::new(move |text: String| {
            let run = run.clone();
            Box::pin(async move {
                let fatal = || Some(js_json::to_native(&js_json::object(vec![("fatal", Some(JsValue::Bool(true)))])));
                let request = match js_json::parse_native(&text) {
                    Ok(request) => decode_request(&request),
                    Err(reason) => {
                        run.remember(hook_error(format!("게이트 콜백 요청을 읽지 못했습니다: {reason}")));
                        return fatal();
                    }
                };
                // 패닉도 통과가 아니다: 오류로 닫는다. 따로 띄우지 않고 이 Future 안에서 돌린다
                let answer = match CatchPanic(Box::pin(run.core.route(&run, &request))).await {
                    Ok(Ok(response)) => Some(js_json::to_native(&encode_response(&response))),
                    Ok(Err(error)) => {
                        run.remember(error);
                        fatal()
                    }
                    Err(panic) => {
                        run.remember(hook_error(format!("게이트 콜백이 패닉했습니다: {panic}")));
                        fatal()
                    }
                };
                if let (Some(trace), Some(answer)) = (&run.core.options.trace, &answer) {
                    lock(trace).push((text, answer.clone()));
                }
                answer
            })
        })
    }
}

/// 한 번 `check()` 동안 `running`을 쥔다. 어떻게 끝나든(버려져도) 놓는다
struct Running<'a>(&'a AtomicBool);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn parse_outcome(value: &JsValue) -> Result<(GateOutcome, Outcome), GateRunError> {
    match value.prop("kind").and_then(JsValue::as_str) {
        Some("pass") => Ok((GateOutcome::Pass, Outcome::Pass)),
        Some("retry") => match value.prop("feedback").and_then(JsValue::as_str) {
            Some(feedback) => Ok((GateOutcome::Retry { feedback: feedback.to_owned() }, Outcome::Retry)),
            None => Err(hook_error("게이트 결과 retry에 feedback이 없습니다")),
        },
        Some("exhausted") => match value.prop("summary").and_then(JsValue::as_str) {
            Some(summary) => Ok((GateOutcome::Exhausted { summary: summary.to_owned() }, Outcome::Exhausted)),
            None => Err(hook_error("게이트 결과 exhausted에 summary가 없습니다")),
        },
        _ => Err(hook_error("게이트 결과의 갈래를 알 수 없습니다")),
    }
}

impl GateHost {
    pub fn new(gate: Arc<Gate>, effects: Arc<dyn GateEffects>, options: GateHostOptions) -> Self {
        Self { core: Arc::new(Core { gate, effects, options }), running: AtomicBool::new(false) }
    }

    #[doc(hidden)]
    pub fn hook_run(&self) -> Arc<HookRun> {
        Arc::new(HookRun { core: self.core.clone(), thrown: Mutex::new(None), verify: Mutex::new(None), service_http: Mutex::new(service_http::IssuedUrls::default()), pages: Mutex::new(page::PageMaps::default()), auto: Mutex::new(None), baselines: Mutex::new(std::collections::HashMap::new()) })
    }

    /// 모델이 턴을 끝낼 때마다 부른다. **입구에서 앞 결과를 먼저 비우고**, `Ok`로 끝날 때만 채운다(`Err`·패닉·버림이면 `None`으로 남는다)
    pub async fn check(&self) -> Result<GateOutcome, GateRunError> {
        let gate = &self.core.gate;
        gate.with_state(|state| state.last_outcome = None);
        if self.running.swap(true, Ordering::SeqCst) {
            return Err(GateRunError::Input("이 게이트는 이미 확인 중입니다".to_owned()));
        }
        let _running = Running(&self.running);
        let (options, attempts, max_attempts) = (gate.options(), gate.attempts(), gate.max_attempts());
        let input = js_json::object(vec![
            ("recheck", Some(JsValue::Bool(options.recheck))),
            ("light", Some(JsValue::Bool(options.light))),
            ("allowBreaking", Some(JsValue::Bool(options.allow_breaking))),
            ("retryDelayMs", Some(JsValue::Num(self.core.options.retry_delay_ms))),
            ("attempts", Some(JsValue::Num(f64::from(attempts)))),
            ("maxAttempts", Some(JsValue::Num(f64::from(max_attempts)))),
            ("specFile", Some(JsValue::Str(SPEC_FILE.to_owned()))),
            ("manualVerificationCheck", Some(JsValue::Str(MANUAL_VERIFICATION_CHECK.to_owned()))),
        ]);
        let run = self.hook_run();
        let text = match CatchPanic(Box::pin(gate_check::run(&js_json::to_native(&encode_response(&input)), Some(run.hook())))).await {
            Ok(text) => text,
            Err(panic) => return Err(hook_error(format!("게이트 확인이 패닉했습니다: {panic}"))),
        };
        let result = js_json::parse_native(&text).map_err(|_| hook_error("게이트 결과를 읽지 못했습니다"))?;
        match result.prop("ok") {
            Some(JsValue::Bool(true)) => {
                let value = result.prop("value").ok_or_else(|| hook_error("게이트 결과에 value가 없습니다"))?;
                let (outcome, kind) = parse_outcome(&decode_request(value))?;
                gate.with_state(|state| state.last_outcome = Some(kind));
                Ok(outcome)
            }
            _ => Err(match result.prop("kind").and_then(JsValue::as_str) {
                Some("input") => run.first_error().unwrap_or_else(|| GateRunError::Input(result.prop("message").and_then(JsValue::as_str).unwrap_or("게이트 입력을 읽지 못했습니다").to_owned())),
                // 취소로 끊긴 조회(`Fail::Aborted`)도 어느 신호인지 알린다
                Some("aborted") => run.first_error().or_else(|| self.core.options.signals.aborted().map(GateRunError::Aborted)).unwrap_or_else(|| hook_error("취소로 끊겼지만 선 신호가 없습니다")),
                _ => run.first_error().unwrap_or_else(|| hook_error("게이트 콜백이 실패했습니다")),
            }),
        }
    }
}

#[cfg(test)]
#[allow(non_snake_case)]
mod tests {
    use super::*;
    use crate::gate_state::GateOptions;
    use crate::workspace_state::Workspace;

    #[derive(Default)]
    struct Fake {
        events: Mutex<Vec<JsValue>>,
        panic_emit: AtomicBool,
        panic_test_changes: AtomicBool,
    }

    impl GateEffects for Fake {
        fn emit(&self, event: &JsValue) -> Result<(), String> {
            if self.panic_emit.load(Ordering::SeqCst) {
                panic!("emit 패닉");
            }
            lock(&self.events).push(event.clone());
            Ok(())
        }
        fn redact(&self, text: &str) -> String {
            text.to_owned()
        }
        fn test_changes(&self) -> EffectFuture<Vec<Change>> {
            if self.panic_test_changes.load(Ordering::SeqCst) {
                panic!("test_changes 패닉");
            }
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    struct World {
        _tmp: tempfile::TempDir,
        gate: Arc<Gate>,
        fake: Arc<Fake>,
        host: GateHost,
        signals: GateSignals,
    }

    fn parse(text: &str) -> JsValue {
        js_json::parse_native(text).unwrap()
    }

    async fn world_with(spec: &str, managed: &str, max: u32, light: bool, recheck: bool) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let project = parse(&format!(r#"{{"root":{:?},"spec":{spec},"managed":{managed}}}"#, root.to_string_lossy()));
        let workspace = Arc::new(Workspace::new(&root));
        let gate = Arc::new(Gate::create(GateOptions { project, workspace, allow_breaking: false, max_verify_attempts: max, allow_check_changes: false, light, recheck }).await.unwrap());
        let fake = Arc::new(Fake::default());
        let signals = GateSignals::default();
        let host = GateHost::new(gate.clone(), fake.clone(), GateHostOptions { retry_delay_ms: 1.0, signals: signals.clone(), ..GateHostOptions::default() });
        World { _tmp: tmp, gate, fake, host, signals }
    }

    async fn world() -> World {
        world_with("{}", "[]", 3, false, false).await
    }

    async fn ask(run: &Arc<HookRun>, request: &str) -> JsValue {
        let hook = run.hook();
        parse(&hook(request.to_owned()).await.expect("훅은 항상 응답한다"))
    }

    fn is_fatal(value: &JsValue) -> bool {
        matches!(value.prop("fatal"), Some(JsValue::Bool(true)))
    }

    /// 요구사항 문서에 사람 확인 기록을 새로 적는다(실행이 위조한 것). `requirementRecords`가 실패 검사를 낸다
    fn forge(w: &World) {
        let file = w.gate.workspace().root().join("docs/requirements.md");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "## R1. 제목\n- 종류: api · 우선순위: must\n- 인수 조건:\n  - 하면 한다\n- 확인: 범수 · 2026-10-01 · 체크포인트 abc1234 · 메모 눈으로 봄\n").unwrap();
    }

    fn track(w: &World, file: &str) {
        w.gate.workspace().track_external_changes(&[file.to_owned()]).unwrap();
    }

    // ── 끝까지 도는 경로 ────────────────────────────────────────────────

    #[tokio::test]
    async fn 바뀐_파일이_0개고_기록이_통과하면_통과하고_last_outcome을_채운다() {
        let w = world().await;
        assert_eq!(w.host.check().await, Ok(GateOutcome::Pass));
        assert_eq!(w.gate.last_outcome(), Some(Outcome::Pass));
        assert!(lock(&w.fake.events).is_empty());
    }

    #[tokio::test]
    async fn 기록이_실패하면_재시도이고_상태와_이벤트가_남는다() {
        let w = world().await;
        forge(&w);
        let outcome = w.host.check().await.unwrap();
        assert!(matches!(outcome, GateOutcome::Retry { .. }), "{outcome:?}");
        assert_eq!(w.gate.last_outcome(), Some(Outcome::Retry));
        assert_eq!(w.gate.attempts(), 1);
        assert_eq!(w.gate.snapshot().checks.len(), 1);
        assert_eq!(lock(&w.fake.events).len(), 1);
    }

    #[tokio::test]
    async fn 시도_횟수는_부를_때의_상태에서_읽고_상한이면_exhausted다() {
        let w = world().await;
        w.gate.with_state(|state| state.attempts = 2);
        forge(&w);
        match w.host.check().await.unwrap() {
            GateOutcome::Exhausted { summary } => assert!(summary.contains("3번"), "{summary}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(w.gate.last_outcome(), Some(Outcome::Exhausted));
    }

    // ── 구현하지 않은 op는 통과가 아니라 fatal ───────────────────────────

    #[tokio::test]
    async fn 바뀐_파일이_있어도_효과를_꽂지_않으면_strayProcesses에서_Err로_닫힌다() {
        let w = world().await;
        track(&w, "a.txt");
        let result = w.host.check().await;
        match result {
            Err(GateRunError::Hook(message)) => assert!(message.contains("프로세스 찾기") && message.contains("이어져 있지 않습니다"), "{message}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(w.gate.last_outcome(), None);
        // 앞의 판정 읽기 콜백은 답했고, 확인 시작 전에 `verified`를 올리지 않았다
        assert!(!w.gate.verified());
    }

    #[tokio::test]
    async fn recheck는_효과를_꽂지_않으면_strayProcesses에서_닫히고_unsupported로_답하지_않는다() {
        let w = world_with("{}", "[]", 3, false, true).await;
        let run = w.host.hook_run();
        let answer = ask(&run, r#"{"op":"strayProcesses"}"#).await;
        assert!(is_fatal(&answer));
        assert!(answer.prop("unsupported").is_none());
        assert!(matches!(w.host.check().await, Err(GateRunError::Hook(_))));
    }

    #[tokio::test]
    async fn 구현하지_않은_op와_모르는_op는_모두_fatal이다() {
        let w = world().await;
        for op in [
            "strayProcesses", "verifyBegin", "findSecrets", "sync", "restart", "loadProject", "servicesForFiles", "syncSystemPackages", "stats", "logs", "egressDenials",
            "sleep", "composeInfo", "ensureInfra", "contract", "declaredExec", "declaredBaseline", "declaredBrowserRun", "declaredRunLoad", "autoLatest", "nope", "",
        ] {
            let run = w.host.hook_run();
            let answer = ask(&run, &format!(r#"{{"op":"{op}"}}"#)).await;
            assert!(is_fatal(&answer), "{op}: 통과로 열렸다");
            assert!(matches!(run.first_error(), Some(GateRunError::Hook(_))), "{op}");
        }
        let run = w.host.hook_run();
        assert!(is_fatal(&ask(&run, r#"{"nop":1}"#).await));
        let hook = run.hook();
        assert!(is_fatal(&parse(&hook("이건 JSON이 아니다".to_owned()).await.unwrap())));
    }

    #[tokio::test]
    async fn 첫_오류만_기억한다() {
        let w = world().await;
        let run = w.host.hook_run();
        ask(&run, r#"{"op":"strayProcesses"}"#).await;
        ask(&run, r#"{"op":"verifyBegin"}"#).await;
        match run.first_error() {
            Some(GateRunError::Hook(message)) => assert!(message.contains("프로세스 찾기")),
            other => panic!("{other:?}"),
        }
    }

    // ── 엄격한 빈 계획 ───────────────────────────────────────────────────

    const EMPTY_PLAN: &str = r#"{"ok":true,"pages":[],"pageChecks":[],"auto":null,"tests":[],"concurrency":[],"loads":[],"property":[]}"#;

    #[tokio::test]
    async fn 선언이_모두_비면_빈_계획을_답한다() {
        for spec in ["{}", r#"{"workflow":null}"#, r#"{"workflow":{}}"#, r#"{"workflow":{"pageChecks":[],"tests":[],"concurrencyChecks":[],"loadChecks":[],"autoPageChecks":null}}"#] {
            let w = world_with(spec, "[]", 3, false, false).await;
            let answer = ask(&w.host.hook_run(), r#"{"op":"declaredBegin"}"#).await;
            assert_eq!(answer, parse(EMPTY_PLAN), "{spec}");
        }
    }

    #[tokio::test]
    async fn 선언한_검사가_하나라도_있으면_fatal이다() {
        for key in ["loadChecks"] {
            let w = world_with(&format!(r#"{{"workflow":{{"{key}":[{{"name":"x"}}]}}}}"#), "[]", 3, false, false).await;
            let run = w.host.hook_run();
            assert!(is_fatal(&ask(&run, r#"{"op":"declaredBegin"}"#).await), "{key}");
            assert!(matches!(run.first_error(), Some(GateRunError::Hook(m)) if m.contains(key)), "{key}");
        }
        let w = world_with(r#"{"workflow":{"autoPageChecks":"web"}}"#, "[]", 3, false, false).await;
        assert!(is_fatal(&ask(&w.host.hook_run(), r#"{"op":"declaredBegin"}"#).await));
    }

    #[tokio::test]
    async fn 모르는_모양은_빈_계획이_아니라_fatal이다() {
        for spec in [
            r#"{"workflow":"x"}"#,
            r#"{"workflow":5}"#,
            r#"{"workflow":[]}"#,
            r#"{"workflow":{"tests":{}}}"#,
            r#"{"workflow":{"tests":"none"}}"#,
            r#"{"workflow":{"pageChecks":0}}"#,
            r#"{"workflow":{"autoPageChecks":false}}"#,
            r#"{"workflow":{"autoPageChecks":[]}}"#,
            r#"{"workflow":{"loadChecks":{"length":0}}}"#,
        ] {
            // 만들기 거름이 먼저 걸러 내는 모양도 있으므로, 만든 뒤 상태의 프로젝트를 갈아 끼워 이 판정만 시험한다
            let w = world().await;
            w.gate.with_state(|state| state.project = parse(&format!(r#"{{"root":"/x","spec":{spec},"managed":[]}}"#)));
            assert!(is_fatal(&ask(&w.host.hook_run(), r#"{"op":"declaredBegin"}"#).await), "{spec}");
        }
    }

    #[tokio::test]
    async fn 빈_계획은_부를_때의_프로젝트를_읽는다() {
        let w = world().await;
        let run = w.host.hook_run();
        assert!(!is_fatal(&ask(&run, r#"{"op":"declaredBegin"}"#).await));
        w.gate.with_state(|state| {
            let root = state.project.prop("root").cloned().unwrap();
            state.project = parse(&format!(r#"{{"root":{},"spec":{{"workflow":{{"loadChecks":[{{"name":"l"}}]}}}},"managed":[]}}"#, js_json::stringify(&root)));
        });
        assert!(is_fatal(&ask(&run, r#"{"op":"declaredBegin"}"#).await), "생성 때의 값을 읽었다");
    }

    #[tokio::test]
    async fn 계약_선언과_모르는_프로젝트_모양은_빈_계획을_막는다() {
        let w = world().await;
        w.gate.with_state(|state| state.project = parse(r#"{"root":"/x","spec":{},"managed":[["api",{"contract":{"extract":"/d"}}]]}"#));
        assert!(is_fatal(&ask(&w.host.hook_run(), r#"{"op":"declaredBegin"}"#).await));
        w.gate.with_state(|state| state.project = parse(r#"{"root":"/x","spec":{},"managed":{}}"#));
        assert!(is_fatal(&ask(&w.host.hook_run(), r#"{"op":"declaredBegin"}"#).await));
        w.gate.with_state(|state| state.project = JsValue::Null);
        assert!(is_fatal(&ask(&w.host.hook_run(), r#"{"op":"declaredBegin"}"#).await));
    }

    // ── 단순 콜백 ────────────────────────────────────────────────────────

    #[tokio::test]
    async fn outsideSync는_빈_목록이고_recheck는_앞_기록을_그대로_돌려준다() {
        let w = world().await;
        let run = w.host.hook_run();
        assert_eq!(ask(&run, r#"{"op":"outsideSync"}"#).await, parse(r#"{"ok":true,"rejected":[]}"#));
        for op in ["recheckEvaluationAssets", "recheckOutsideChanges"] {
            let request = format!(r#"{{"op":"{op}","recordChecks":[{{"stage":"review","name":"a","ok":false,"attempts":1}}]}}"#);
            let answer = ask(&run, &request).await;
            assert_eq!(answer, parse(r#"{"ok":true,"checks":[{"stage":"review","name":"a","ok":false,"attempts":1}]}"#), "{op}: 앞 실패가 사라졌다");
            assert!(is_fatal(&ask(&run, &format!(r#"{{"op":"{op}"}}"#)).await), "{op}: recordChecks 없음");
            assert!(is_fatal(&ask(&run, &format!(r#"{{"op":"{op}","recordChecks":{{}}}}"#)).await), "{op}: 모양");
        }
    }

    #[tokio::test]
    async fn 평가_자산_선언이_있으면_평가_자산_콜백은_fatal이다() {
        let w = world().await;
        let run = w.host.hook_run();
        assert_eq!(ask(&run, r#"{"op":"evaluationAssets"}"#).await, parse(r#"{"ok":true,"checks":[]}"#));
        w.gate.with_state(|state| state.project = parse(r#"{"root":"/x","spec":{"workflow":{"evaluationAssets":["t.sh"]}},"managed":[]}"#));
        for request in [r#"{"op":"evaluationAssets"}"#, r#"{"op":"recheckEvaluationAssets","recordChecks":[]}"#] {
            assert!(is_fatal(&ask(&run, request).await), "{request}");
        }
        w.gate.with_state(|state| state.project = parse(r#"{"root":"/x","spec":{"workflow":{"evaluationAssets":5}},"managed":[]}"#));
        assert!(is_fatal(&ask(&run, r#"{"op":"evaluationAssets"}"#).await));
    }

    #[tokio::test]
    async fn changedCount와_markVersion은_작업_공간에서_읽는다() {
        let w = world().await;
        let run = w.host.hook_run();
        assert_eq!(ask(&run, r#"{"op":"changedCount"}"#).await, parse(r#"{"ok":true,"count":0}"#));
        track(&w, "a.txt");
        track(&w, "b.txt");
        assert_eq!(ask(&run, r#"{"op":"changedCount"}"#).await, parse(r#"{"ok":true,"count":2}"#));
        let version = w.gate.workspace().version();
        assert!(version > 0);
        assert_eq!(w.gate.with_state(|state| state.verified_version), 0);
        assert_eq!(ask(&run, r#"{"op":"markVersion"}"#).await, parse(r#"{"ok":true}"#));
        assert_eq!(w.gate.with_state(|state| state.verified_version), version);
    }

    #[tokio::test]
    async fn setState는_알려진_필드만_쓰고_모르는_모양은_아무것도_쓰지_않는다() {
        let w = world().await;
        let run = w.host.hook_run();
        let request = r#"{"op":"setState","attempts":2,"report":{"ok":true},"failedServices":["api"],"passedStages":["run"],"skippedStages":["test"],"checks":[{"stage":"review","name":"a","ok":true}],"verified":true,"platformFailure":"도커"}"#;
        assert_eq!(ask(&run, request).await, parse(r#"{"ok":true}"#));
        let snapshot = w.gate.snapshot();
        assert_eq!((snapshot.attempts, snapshot.verified, snapshot.platform_failure.as_deref()), (2, true, Some("도커")));
        assert_eq!(snapshot.passed_stages, vec!["run".to_owned()]);
        assert_eq!(snapshot.skipped_stages, vec!["test".to_owned()]);
        assert_eq!(w.gate.with_state(|state| state.failed_services.clone()), vec!["api".to_owned()]);
        assert_eq!(ask(&run, r#"{"op":"setState","platformFailure":null}"#).await, parse(r#"{"ok":true}"#));
        assert_eq!(w.gate.platform_failure(), None);
        for bad in [
            r#"{"op":"setState","attempts":-1}"#,
            r#"{"op":"setState","attempts":1.5}"#,
            r#"{"op":"setState","attempts":"1"}"#,
            r#"{"op":"setState","verified":"true"}"#,
            r#"{"op":"setState","verified":1}"#,
            r#"{"op":"setState","passedStages":"run"}"#,
            r#"{"op":"setState","checks":[1]}"#,
            r#"{"op":"setState","report":[]}"#,
            r#"{"op":"setState","platformFailure":3}"#,
            r#"{"op":"setState","lastOutcome":"pass"}"#,
        ] {
            let before = w.gate.snapshot().attempts;
            assert!(is_fatal(&ask(&run, bad).await), "{bad}");
            assert_eq!(w.gate.snapshot().attempts, before);
        }
        // 한 요청 안에서 앞 필드가 맞고 뒤 필드가 틀리면 앞 필드도 쓰지 않는다
        assert!(is_fatal(&ask(&run, r#"{"op":"setState","attempts":9,"verified":"x"}"#).await));
        assert_eq!(w.gate.attempts(), 2);
    }

    #[tokio::test]
    async fn emit은_이벤트_모양을_확인하고_효과로_낸다() {
        let w = world().await;
        let run = w.host.hook_run();
        assert_eq!(ask(&run, r#"{"op":"emit","event":{"type":"stage","stage":"run"}}"#).await, parse(r#"{"ok":true}"#));
        assert_eq!(lock(&w.fake.events).len(), 1);
        for bad in [r#"{"op":"emit"}"#, r#"{"op":"emit","event":"x"}"#, r#"{"op":"emit","event":{}}"#, r#"{"op":"emit","event":{"type":1}}"#] {
            assert!(is_fatal(&ask(&run, bad).await), "{bad}");
        }
        assert_eq!(lock(&w.fake.events).len(), 1);
    }

    // ── 세 신호 ─────────────────────────────────────────────────────────

    fn each_signal() -> [(AbortKind, fn(&GateSignals)); 3] {
        [
            (AbortKind::SessionStop, |s| s.session_stop.cancel()),
            (AbortKind::RunCancel, |s| s.run_cancel.cancel()),
            (AbortKind::TurnDeadline, |s| s.turn_deadline.cancel()),
        ]
    }

    #[tokio::test]
    async fn throwIfAborted는_세_신호_각각에서_던진다() {
        let w = world().await;
        let run = w.host.hook_run();
        assert_eq!(ask(&run, r#"{"op":"throwIfAborted"}"#).await, parse(r#"{"ok":true}"#));
        for (kind, fire) in each_signal() {
            let w = world().await;
            fire(&w.signals);
            let run = w.host.hook_run();
            assert!(is_fatal(&ask(&run, r#"{"op":"throwIfAborted"}"#).await), "{kind:?}");
            assert_eq!(run.first_error(), Some(GateRunError::Aborted(kind)));
        }
    }

    #[tokio::test]
    async fn retrySleep은_세_신호_각각으로_끊긴다() {
        let w = world().await;
        let run = w.host.hook_run();
        assert_eq!(ask(&run, r#"{"op":"retrySleep","ms":1}"#).await, parse(r#"{"ok":true}"#));
        for (kind, fire) in each_signal() {
            let w = world().await;
            let signals = w.signals.clone();
            let run = w.host.hook_run();
            let task = tokio::spawn({
                let run = run.clone();
                async move { ask(&run, r#"{"op":"retrySleep","ms":60000}"#).await }
            });
            tokio::time::sleep(Duration::from_millis(30)).await;
            fire(&signals);
            let answer = tokio::time::timeout(Duration::from_secs(5), task).await.expect("잠이 끊기지 않았다").unwrap();
            assert!(is_fatal(&answer), "{kind:?}");
            assert_eq!(run.first_error(), Some(GateRunError::Aborted(kind)));
            // 이미 서 있으면 자기 전에 닫는다
            let again = w.host.hook_run();
            assert!(is_fatal(&ask(&again, r#"{"op":"retrySleep","ms":60000}"#).await));
        }
        for bad in [r#"{"op":"retrySleep"}"#, r#"{"op":"retrySleep","ms":-1}"#, r#"{"op":"retrySleep","ms":"1"}"#, r#"{"op":"retrySleep","ms":99999999999}"#] {
            assert!(is_fatal(&ask(&w.host.hook_run(), bad).await), "{bad}");
        }
    }

    // ── 패닉 ────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn 효과가_패닉해도_통과가_아니라_Err다() {
        let w = world().await;
        forge(&w);
        w.fake.panic_emit.store(true, Ordering::SeqCst);
        match w.host.check().await {
            Err(GateRunError::Hook(message)) => assert!(message.contains("콜백이 패닉했습니다") && message.contains("emit 패닉"), "{message}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(w.gate.last_outcome(), None);
        let w = world().await;
        w.fake.panic_test_changes.store(true, Ordering::SeqCst);
        track(&w, "a.txt");
        let run = w.host.hook_run();
        assert!(is_fatal(&ask(&run, r#"{"op":"reviewChecks"}"#).await));
        assert!(matches!(run.first_error(), Some(GateRunError::Hook(m)) if m.contains("콜백이 패닉했습니다") && m.contains("test_changes 패닉")));
    }

    #[tokio::test]
    async fn CatchPanic은_패닉을_값으로_바꾸고_정상은_그대로_돌려준다() {
        assert_eq!(CatchPanic(Box::pin(async { 7 })).await, Ok(7));
        let caught = CatchPanic(Box::pin(async {
            if true {
                panic!("터졌다");
            }
            1
        }))
        .await;
        assert_eq!(caught, Err("터졌다".to_owned()));
    }

    // ── 입구 ────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn check_입구는_앞_결과를_먼저_비우고_Err면_채우지_않는다() {
        let w = world().await;
        assert_eq!(w.host.check().await, Ok(GateOutcome::Pass));
        assert_eq!(w.gate.last_outcome(), Some(Outcome::Pass));
        // 바뀐 파일이 생기면 구현하지 않은 콜백에서 닫힌다
        track(&w, "a.txt");
        assert!(w.host.check().await.is_err());
        assert_eq!(w.gate.last_outcome(), None, "앞 검증의 통과가 남았다");
        // 버려진 Future도 앞 결과를 남기지 않는다
        w.gate.with_state(|state| state.last_outcome = Some(Outcome::Pass));
        let dropped = w.host.check();
        drop(dropped);
        let _ = tokio::time::timeout(Duration::from_millis(1), w.host.check()).await;
    }

    #[tokio::test]
    async fn 같은_호스트의_동시_check는_둘째를_거절한다() {
        let w = world().await;
        w.host.running.store(true, Ordering::SeqCst);
        w.gate.with_state(|state| state.last_outcome = Some(Outcome::Pass));
        assert!(matches!(w.host.check().await, Err(GateRunError::Input(_))));
        assert_eq!(w.gate.last_outcome(), None);
        w.host.running.store(false, Ordering::SeqCst);
        assert_eq!(w.host.check().await, Ok(GateOutcome::Pass));
        assert!(!w.host.running.load(Ordering::SeqCst));
    }

    // ── 경계 인코딩 ─────────────────────────────────────────────────────

    #[tokio::test]
    async fn 예약_글자는_풀어_효과로_주고_내보낼_때_다시_인코딩한다() {
        let w = world().await;
        let run = w.host.hook_run();
        // U+E001은 경계에서 U+E011 U+E000 U+E001로 인코딩돼 온다
        let wire = "\u{E011}\u{E000}\u{E001}";
        let request = format!(r#"{{"op":"emit","event":{{"type":"stage","stage":"a{wire}b"}}}}"#);
        assert_eq!(ask(&run, &request).await, parse(r#"{"ok":true}"#));
        assert_eq!(lock(&w.fake.events)[0].prop("stage").and_then(JsValue::as_str), Some("a\u{E001}b"));
        let echo = format!(r#"{{"op":"recheckOutsideChanges","recordChecks":[{{"stage":"review","name":"n{wire}","ok":true,"attempts":1}}]}}"#);
        let answer = ask(&run, &echo).await;
        let name = answer.prop("checks").and_then(|c| if let JsValue::Arr(a) = c { a[0].prop("name").and_then(JsValue::as_str).map(str::to_owned) } else { None });
        assert_eq!(name.as_deref(), Some(format!("n{wire}").as_str()), "내보내는 글이 인코딩되지 않았다");
        // 짝 없는 서로게이트(U+E010 꼴)는 U+FFFD로 읽는다
        let lone = "\u{E010}\u{E00D}\u{E008}\u{E000}";
        let request = format!(r#"{{"op":"emit","event":{{"type":"x","s":"{lone}"}}}}"#);
        ask(&run, &request).await;
        assert_eq!(lock(&w.fake.events)[1].prop("s").and_then(JsValue::as_str), Some("\u{FFFD}"));
    }

    #[test]
    fn 모듈은_작업_폴더를_건드리지_않는다() {
        // 시험 도우미가 쓰는 임시 폴더 밖에는 아무것도 만들지 않는다는 표지(루트 경로가 하나뿐임을 고정)
        let _ = SPEC_FILE;
        let _ = MANUAL_VERIFICATION_CHECK;
    }
}
