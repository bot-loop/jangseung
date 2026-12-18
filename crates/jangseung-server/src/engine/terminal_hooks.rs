//! 세션 관문의 훅 처리기 중 **판정과 무관한 것**(ADR-279, #1606, T6): 대화가 시작될 때 주는 안내 글과 "CLI가 떴다" 표시(`note`), CLI 대화 id 기억(`conversation`), CLI가 끝났다(`session_end`).
//! `apps/studio/lib/server/sessions.ts`의 `terminalGatewayHandlers`(`note`·`conversation`·`sessionEnd`), `terminalGatewayNote`(`packages/agent/src/gateway-tools.ts`), `noteTerminalConversation`, `terminalCliEnded`를 옮겼다.
//! 요청 시작(`prompt`, H3, ADR-282)과 쓰기 직전(`pre_tool`, H5, ADR-288)도 이 처리기가 답한다. 사람을 기다림 표시를 세우는 `notification`(#1816)도 여기 있다(알리기만 하고 판정을 바꾸지 않는다). 판정과 사실 읽기는 `terminal_prompt.rs`·`terminal_pretool.rs`에 있고 여기는 세션을 읽어 효과를 묶고 `tokio::spawn`으로 끝까지 돌리는 자리만이다. 텔레메트리(`telemetry`, H7a, ADR-290)는 `terminal_telemetry.rs`에 있다. 턴 끝(`stop`)·턴 실패(`stop_failure`)·CLI 종료(`session_end`)는 H6e-6(ADR-336)이 이었다: 닫기 전체를 `tokio::spawn`한 태스크에서 끝까지 돌리고 훅은 그 결과를 기다린다.
//! **어디에도 잇지 않았다**: 관문을 띄우는 것은 터미널 열기의 성공 길이고 그 길은 아직 501이다(ADR-278). 열기를 켜는 조각이 `EngineApp::terminal_handlers(id)`로 처리기를 만들어
//! `start_with_handlers(|| handlers, host)`에 넘긴다. 시험만 이 처리기를 부른다.
//!
//! 이 모듈은 **막는 쪽**이다. 처리기가 틀리게 "됐다"고 하면 열린 실행이 닫히지 않은 채 CLI가 끝난 것이 통과가 된다. 그래서
//! - 이 엔진이 닫을 수 없는 일(열린 터미널 실행을 닫기, 실험 CLI의 reload·dispose 갈래)은 통과로 처리하지 않고 `Err`다(훅 서버가 5xx로 답한다. 훅은 판정이 아니라 통지라 CLI는 막히지 않는다).
//! - 세션을 모르거나 멈췄거나 이 서버에서 터미널을 쓸 수 없으면 `Err`다(Node의 `terminalSession`이 던지는 자리).
//! - 모르는 입력(프로젝트 값의 모양)은 안내 글을 지어 내지 않고 `Err`다.
//!
//! 이 모듈의 판정마다 막는 쪽/여는 쪽: 모두 **막는 쪽**이다(세션·허용 검사는 거부, 열린 실행 검사는 거부, 대화 id 모양 검사는 거부 목록). 여는 쪽(허용 목록)은 없다.
//!
//! 갈래별 Node 대응(`session_end`): 아래 `SESSION_END_BRANCHES`가 이 표를 시험이 읽을 수 있는 값으로 둔다.

use std::sync::{Arc, Mutex, PoisonError};

use jangseung_guard::js_json::{object, JsValue};
use jangseung_session::terminal::gateway::is_resumable_conversation;

use super::boot_run::LiveBoot;
use super::cleanup::iso_now;
use super::create::{self, TerminalMode};
use super::mutate::STOPPED;
use super::serve::{experimental_enabled, locked, EngineApp, Shared, State, NOT_FOUND};
use super::terminal_core::{BoxFut, TerminalCore};
use super::terminal_gateway::{GatewayHandlers, HookInput, PreToolOutcome, PromptOutcome, ToolOutcome};
use super::terminal_pretool::{pre_tool_decision, EnginePreToolEffects, PreToolEffects, PreToolHost, PreToolInput};
use super::terminal_prompt::{note_prompt_arrived, prompt_submitted, run_error, EnginePromptEffects, EnvUsage, PromptEffects, PromptHost, UsageSource};
use super::terminal_run::{begin_terminal_run, note_terminal_activity, open_terminal_run, ActiveRun, BeginOptions, Begun, EngineRunHost, RunHost, StopClosed, TERMINAL_FALLBACK_REQUEST};
use super::turn_front::reply;
use super::terminal_restart_tool::RestartTool;
use super::terminal_service_tool::{self_check_of, ExecLimits, ExecTarget, ServiceTools};
use super::terminal_tool::{run_terminal_tool, NotRunningYet, ToolBody, ToolDeps};
use super::terminal_tools::{self, SERVER};
use super::terminal_telemetry::{terminal_telemetry, EngineTelemetryEffects, TelemetryEffects, TelemetryHost};
use super::terminal_watch::WatchRegistry;
use super::turn_front::{turn_end_front, FrontOutcome};
use super::turn_gate::{close_unknown_verdict, turn_end_gate, turn_end_threw, CatchPanic, GateStageOutcome};
use super::turn_save::{turn_end_save, SaveStageHost};
use super::violation_run::{terminal_cli_ended, terminal_turn_failed};
use super::terminal_gateway::StopOutcome;
use tokio::time::Instant;
use crate::auth::Env;


/// 훅 처리가 끝나면(실패해도) 에이전트 목록이 바뀌었을 수 있다고 알린다(`pulseAfterCalls`). 텔레메트리의 토큰·에이전트 내역처럼 세션 이벤트 없이 바뀌는 사실이 있다.
/// 훅 연결이 끊겨 Future가 버려지면 알리지 못한다: 목록 통로가 5초마다 다시 보므로 늦을 뿐이다
/// 훅 입구의 시크릿 선언 다시 읽기(#1879): 작업 복사본 studio.yaml의 지문이 바뀌었을 때만 읽고 확인하지 못했으면 세션에 한 번 알린다(Node `refreshSessionSecretsIfSpecChanged`)
async fn refresh_secrets(boot: &Arc<super::boot_run::LiveBoot>, shared: &super::serve::Shared, id: &str) {
    super::close_revert::EngineRevertEffects::new(boot.clone(), shared.clone(), id).refresh_secrets_if_spec_changed().await;
}

async fn pulsed<T>(work: impl std::future::Future<Output = T>) -> T {
    let out = work.await;
    super::agents_pulse::notify();
    out
}

/// 지금 시각(밀리초). 활동 기록이 쓴다
fn at_ms() -> i64 {
    i64::try_from(super::terminal_core::now_ms()).unwrap_or(i64::MAX)
}

/// 멈춘 세션(`terminalSession`의 409)
const STOPPED_SESSION: &str = "멈춘 세션입니다";

/// `session_end`의 갈래와 Node가 하는 일(시험이 이 목록을 읽어 갈래마다 한 번씩 부른다)
pub const SESSION_END_BRANCHES: [(&str, &str); 5] = [
    ("reload + commandcode(실험)", "Node: mod 다시 불러오기 시계만 켜고 CLI 표시는 그대로(`noteModReloading`). 이 엔진: 시계가 없어 같은 일을 못 하므로 Err"),
    ("dispose + opencode(실험)", "Node: CLI 표시만 내리고 열린 실행은 닫지 않음. 이 엔진: 같은 일을 확인하지 않아 Err(표시도 내리지 않는다)"),
    ("열린 터미널 실행이 있음", "Node: 검사 중이면 미루고 아니면 실패·취소로 닫아 되돌림(`abandonTerminalRun`). 이 엔진: 같다(H6e-6: spawn한 태스크에서 `terminal_cli_ended`가 끝까지 닫는다)"),
    ("열린 실행이 없음", "Node: CLI 표시를 내리고 사람 기다림 표시를 지움(`noteSessionTerminalCli(false)` + `clearTerminalAttention`), 할 일 없음. 이 엔진: 같다"),
    ("세션이 멈췄거나 없음", "Node: CLI 표시를 내린 뒤 `terminalSession`이 던진다. 이 엔진: CLI 표시를 내린 뒤 Err"),
];

// ───────────────────────── 안내 글 ─────────────────────────

/// `terminalGatewayNote(project, mode)`(`packages/agent/src/gateway-tools.ts`). 훅의 덧붙임으로 들어가는 안내 글이다.
/// 서비스 이름은 `project.managed`의 이름들이고, 도구 이름은 이 엔진이 내주는 도구 목록(`terminal_tools::engine_tool_names`)의 순서 그대로다.
/// Node는 기본 다섯 개 뒤에 외부 API가 있으면 `call_external_api`, 계약을 내는 서비스가 있으면 `get_contract`도 적지만, 이 엔진은 두 도구를 내주지 않으므로(켜기가 그 선언을 거절한다, ADR-291) 적지 않는다.
/// 프로젝트 값의 모양이 Node가 읽는 모양이 아니면(Node는 거기서 던진다) 글을 지어 내지 않고 `Err`다
pub fn terminal_gateway_note(project: &JsValue, host: bool) -> Result<String, String> {
    // 도구 이름은 도구 서버가 내주는 목록과 같은 함수의 결과다(목록에 없는 도구를 안내하지 않는다, H7b-1)
    let services = terminal_tools::service_names(project)?;
    let names = terminal_tools::engine_tool_names(project)?;
    let tools = names.iter().map(|name| format!("mcp__{SERVER}__{name}")).collect::<Vec<_>>().join(", ");
    let joined = services.join(", ");
    let listed = if joined.is_empty() { "없음" } else { joined.as_str() };
    let lines: Vec<String> = if host {
        vec![
            "# jangseung".to_owned(),
            format!("이 작업 폴더는 jangseung 세션의 작업 복사본이고, 이 CLI는 이 컴퓨터에서 돈다. 프로젝트의 서비스({listed})는 각자의 컨테이너에서 돌고, 같은 폴더가 그 안에 연결되어 있다."),
            format!("빌드·테스트·서버 명령은 mcp__{SERVER}__run_in_service로 서비스 컨테이너 안에서 돌린다(검증 게이트가 보는 환경이 그쪽이다). 쓸 수 있는 jangseung 도구: {tools}."),
            "커밋하지 않는다. git commit·git push·git reset·git checkout·git stash로 기록이나 브랜치를 바꾸지 않는다. 체크포인트(커밋)는 턴이 끝난 뒤 jangseung이 검증을 통과시켜 남긴다.".to_owned(),
            "작업 폴더 밖의 파일을 바꾸지 않는다.".to_owned(),
            "검증이 실패하면 결과가 \"Stop hook feedback\"으로 돌아온다. 그것은 사용자의 새 요청이 아니라 검증 결과다. 고친 뒤 다시 턴을 끝낸다.".to_owned(),
            "끝내 통과하지 못하면 jangseung이 이번 요청의 변경을 되돌린다(기록에서 되살릴 수 있다).".to_owned(),
            "사용자에게 보이는 글은 한국어로 쓴다.".to_owned(),
        ]
    } else {
        vec![
            "# jangseung".to_owned(),
            format!("이 작업 폴더는 jangseung 세션의 작업 복사본이다. 프로젝트의 서비스({listed})는 이 컨테이너가 아니라 각자의 컨테이너에서 돌고, 같은 폴더가 그 안에 연결되어 있다."),
            format!("이 컨테이너에는 프로젝트의 런타임과 의존성이 없다. 빌드·테스트·서버 명령은 여기의 셸이 아니라 mcp__{SERVER}__run_in_service로 서비스 컨테이너 안에서 돌린다. 쓸 수 있는 jangseung 도구: {tools}."),
            ".git은 읽기 전용이다. 커밋하지 않는다. 턴을 끝내면 jangseung이 검증 게이트(서비스 재시작, API 계약, 선언한 확인)를 돌리고, 통과하면 체크포인트(커밋)를 남긴다.".to_owned(),
            "검증이 실패하면 결과가 \"Stop hook feedback\"으로 돌아온다. 그것은 사용자의 새 요청이 아니라 검증 결과다. 고친 뒤 다시 턴을 끝낸다.".to_owned(),
            "끝내 통과하지 못하면 jangseung이 이번 요청의 변경을 되돌린다(보관본은 남는다). 되돌렸다는 알림을 받으면 파일을 다시 읽는다.".to_owned(),
            "사용자에게 보이는 글은 한국어로 쓴다.".to_owned(),
        ]
    };
    Ok(lines.join("\n"))
}

/// `terminalCliKind(session)`: 세션 터미널에서 띄울 CLI 이름. 컨테이너 방식은 claude와 codex뿐이고, 이 컴퓨터 방식의 실험 CLI는 실험 스위치가 켜졌을 때만이다(아니면 claude다)
pub(super) fn terminal_cli_kind(env: &Env, mode: TerminalMode, backend: &str) -> &'static str {
    if mode != TerminalMode::Host {
        return if backend == "codex" { "codex" } else { "claude" };
    }
    match backend {
        "codex" => "codex",
        "commandcode" if experimental_enabled(env) => "commandcode",
        "opencode" if experimental_enabled(env) => "opencode",
        "gemini" if experimental_enabled(env) => "gemini",
        _ => "claude",
    }
}

/// Node가 CLI 표시나 시계만 만지고 열린 실행을 닫지 않는 실험 CLI의 끝 갈래인가(commandcode의 reload, opencode의 dispose)
fn experimental_end(reason: Option<&str>, kind: &str) -> bool {
    (reason == Some("reload") && kind == "commandcode") || (reason == Some("dispose") && kind == "opencode")
}

// ───────────────────────── 처리기 ─────────────────────────

/// 처리기가 읽는 세션 한 장면(`terminalSession(id)`을 지난 것)
struct Live {
    boot: Arc<LiveBoot>,
    mode: TerminalMode,
    backend: String,
}

/// 세션 하나의 훅 처리기. 세션은 부를 때마다 id로 찾는다(Node가 `terminalSession(id)`로 매번 찾는 것과 같다)
pub struct TerminalHooks {
    id: String,
    /// 변경 전 기준 만들기(`EngineApp::terminal_verification`)가 `Arc<EngineApp>`를 받는다(쓰기 직전, ADR-288)
    app: Arc<EngineApp>,
    shared: Shared,
    terminals: TerminalCore,
    env: Env,
    /// 열린 터미널의 감시 등록부(요청 시작이 새 실행을 열 때 살아 있는 위반을 읽는다, ADR-282). 이어지지 않았으면 `None`이고, 그때는 "읽을 수 없음"을 위반으로 적는다
    watches: Option<Arc<WatchRegistry>>,
    /// 도구 본체를 통째로 바꾸는 값(시험이 끼운다). 없으면 호출마다 세션의 켜기 값으로 `ServiceTools`를 만든다(H7b-3·4·6: `run_in_service`·`service_logs`·`service_stats`·`restart_service`만 돌고 나머지는 거절)
    tool_body: Option<Arc<dyn ToolBody>>,
    /// `run_in_service`의 시간·상한(시험이 줄인다)
    exec_limits: ExecLimits,
    /// 턴 끝의 단계 호스트를 바꾼다(시험이 가짜 게이트 효과를 끼운다). 없으면 호출마다 세션의 진짜 호스트를 만든다(`EngineApp::terminal_save_stage_host`)
    stage_host: Option<Arc<dyn SaveStageHost>>,
    /// 대화 id를 저장하려고 띄운 쓰기들(시험이 끝을 기다린다)
    persists: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl TerminalHooks {
    pub(super) fn new(app: Arc<EngineApp>, shared: Shared, terminals: TerminalCore, env: Env, id: &str) -> Self {
        TerminalHooks { id: id.to_owned(), app, shared, terminals, env, watches: None, tool_body: None, exec_limits: ExecLimits::default(), stage_host: None, persists: Mutex::new(Vec::new()) }
    }

    /// 열린 터미널의 감시 등록부를 잇는다. 열기를 켜는 조각이 감시를 만드는 쪽의 등록부를 넘긴다
    #[must_use]
    pub fn with_watches(mut self, watches: Arc<WatchRegistry>) -> Self {
        self.watches = Some(watches);
        self
    }

    /// 도구 본체를 바꾼다(본체를 옮기는 조각과 시험이 쓴다)
    #[must_use]
    pub fn with_tool_body(mut self, body: Arc<dyn ToolBody>) -> Self {
        self.tool_body = Some(body);
        self
    }

    /// `run_in_service`의 시간 상한과 스트림 상한을 바꾼다(시험이 180초·16MiB를 기다리지 않으려고 쓴다)
    #[must_use]
    pub fn with_exec_limits(mut self, limits: ExecLimits) -> Self {
        self.exec_limits = limits;
        self
    }

    /// 턴 끝의 단계 호스트를 바꾼다(시험이 게이트 효과를 가짜로 끼운다. 진짜 연결은 호출마다 만든다)
    #[must_use]
    pub fn with_stage_host(mut self, host: Arc<dyn SaveStageHost>) -> Self {
        self.stage_host = Some(host);
        self
    }

    /// 세션의 켜기 값으로 만든 도구 본체: docker를 부를 대상은 켜기·감시·정리가 쓰는 `compose_ref`와 같은 값이다. 읽지 못한 값은 `run_in_service`가 실패 결과로 거절한다
    fn service_body(&self, boot: &Arc<LiveBoot>) -> Arc<dyn ToolBody> {
        if let Some(body) = &self.tool_body {
            return body.clone();
        }
        let target = self.app.sandbox_config().map(|config| {
            let base = boot.base();
            ExecTarget { compose: base.compose_ref(config.docker_bin()), override_path: base.override_path.clone(), sandbox_id: base.id.clone() }
        });
        let tools = ServiceTools::new(target.map_err(|reason| format!("샌드박스 설정을 읽지 못했습니다: {reason}")), self_check_of(&self.env), self.exec_limits, Arc::new(NotRunningYet));
        // managed 이름을 읽지 못하면 정하지 않은 채 둔다: `service_logs`·`service_stats`가 거절한다(빈 목록으로 읽지 않는다)
        let tools: Arc<dyn ToolBody> = Arc::new(match terminal_tools::service_names(&boot.project()) {
            Ok(managed) => tools.with_managed(managed),
            Err(_) => tools,
        });
        // `restart_service`(H7b-6): 나머지 도구는 위 본체가 맡는다
        let config = self.app.sandbox_config().map_err(|reason| format!("샌드박스 설정을 읽지 못했습니다: {reason}"));
        Arc::new(RestartTool::new(boot.clone(), config, self.app.boot_options().clone(), self.shared.clone(), &self.id, tools))
    }

    /// `terminalSession(id)`: 이 서버에서 터미널을 쓸 수 있고(403), 세션이 있고(404·보관 409), 멈추지 않았다(409). 세션의 켜기 값이 없으면(만드는 중) 모른다
    fn session(&self) -> Result<Live, String> {
        let terminal = create::resolve_terminal(&self.env);
        if !terminal.allowed {
            return Err(create::terminal_closed_message(&self.env));
        }
        let mode = terminal.mode.unwrap_or(TerminalMode::Host);
        let table = locked(&self.shared);
        let Some(entry) = table.get(&self.id) else { return Err(NOT_FOUND.to_owned()) };
        if !entry.is_created_here() {
            return Err(STOPPED.to_owned());
        }
        let Some(boot) = entry.live_boot() else { return Err("이 프로세스가 만드는 중인 세션이라 훅을 처리할 수 없습니다".to_owned()) };
        let Some(view) = entry.view() else { return Err("세션 스냅샷을 읽지 못했습니다".to_owned()) };
        if boot.is_cancelled() || view.status_text() == "stopped" {
            return Err(STOPPED_SESSION.to_owned());
        }
        let backend = view.backend().and_then(JsValue::as_str).unwrap_or("").to_owned();
        Ok(Live { boot, mode, backend })
    }

    /// `clearTerminalAttention(session)`: 사람을 기다린다는 표시가 있으면 지우고 알린다(CLI가 끝났으면 기다릴 일도 없다)
    fn clear_attention(&self) {
        clear_terminal_attention(&self.shared, &self.id);
    }

    /// 저장 쓰기가 모두 끝나기를 기다린다(시험이 쓴다)
    pub async fn settle(&self) {
        let handles: Vec<_> = self.persists.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect();
        for handle in handles {
            let _ = handle.await;
        }
    }

    /// 턴 끝 전체를 `tokio::spawn`한 태스크에서 끝까지 돌리고(앞쪽 → 게이트 → 저장, 실행의 `serial`을 쥔 채), 이 호출이 실행을 닫았는지 함께 돌려준다(#1804).
    /// 훅 연결이 끊기거나 시간 초과로 이 Future가 버려져도 닫기와 되돌리기가 중간에 멈추지 않는다(#1780 조건 4·5)
    async fn judge_turn(&self, boot: &Arc<LiveBoot>, run: Arc<ActiveRun>, text: &str, arrived: Instant) -> Result<Judged, String> {
        let stage: Arc<dyn SaveStageHost> = match &self.stage_host {
            Some(stage) => stage.clone(),
            None => Arc::new(self.app.terminal_save_stage_host(&self.id, self.watches.clone()).await?),
        };
        let ticket = self.app.turn_tasks().enter();
        let boot = boot.clone();
        let text = text.to_owned();
        match tokio::spawn(async move {
            let _ticket = ticket;
            finish_stop_turn(&*stage, &run, &text, arrived, boot.state(), boot.run_slot()).await
        })
        .await
        {
            Ok(judged) => Ok(judged),
            Err(_) => Err("턴 끝 처리가 비정상으로 끝났습니다".to_owned()),
        }
    }

    /// 열린 실행 없이 온 stop(#1804, Node `terminalTurnEndedAfterClose`). 이 턴 안에서 앞선 stop이 실행을 닫았다면(`stop_closed`) 그 뒤에 바뀐 파일은 어떤 게이트도 지나지 않았다:
    /// 실행을 새로 열어 같은 턴 끝 판정에 넣는다. 닫힌 실행이 읽기만이었으면 그 약속과 처음 지문을 이어받아, 바뀐 것이 있으면 실패로 닫고 되돌린다.
    /// 막는 쪽이다: 바뀐 파일을 읽지 못하면 바뀐 것으로 본다. 실행을 열 수 없으면(바쁨) 표시를 남기고 알린다(다음 실행의 게이트가 작업 복사본 전체를 본다)
    async fn after_close(&self, live: &Live, host: &EngineRunHost, text: &str, arrived: Instant, started: u64) -> Result<StopOutcome, String> {
        let runs = live.boot.run_slot();
        // 판정 중인 stop(체크포인트를 남기는 중이라 열린 실행이 아닐 수 있다)이 있으면 끝나기를 기다린다: 그 판정이 세울 표시를 보고 정한다.
        // 다른 까닭으로 줄을 쥔 쪽(도구 호출·취소 닫기)은 기다리지 않는다: 그 닫기는 표시를 세우지 않는다
        runs.settled_stops().await;
        // 기다리는 사이 앞선 판정이 실행을 돌려보내 다시 열렸으면(이 stop이 온 뒤 새로 연 실행이 없다) 그 실행의 턴 끝으로 본다.
        // 이 stop이 온 뒤 새 실행이 열렸으면 그 실행은 다른 턴이다: 건드리지 않는다(그 실행을 붙이며 표시도 지웠고, 그 턴 끝이 작업 복사본 전체를 본다)
        if let Some(existing) = open_terminal_run(host) {
            if runs.started() != started {
                return Ok(StopOutcome::default());
            }
            note_terminal_activity(host, &existing);
            return Ok(self.judge_turn(&live.boot, existing, text, arrived).await?.answer);
        }
        let Some(closed) = runs.stop_closed() else { return Ok(StopOutcome::default()) };
        let effects = EnginePromptEffects::new(live.boot.clone(), self.shared.clone(), &self.id, self.watches.clone());
        if !effects.changes_outside_tools().await.unwrap_or(true) {
            runs.clear_stop_closed();
            return Ok(StopOutcome::default());
        }
        // 표시를 지우는 것은 실행을 붙이는 `begin_terminal_run`이다
        let label = PreToolHost::label(host).unwrap_or_else(|| TERMINAL_FALLBACK_REQUEST.to_owned());
        match begin_terminal_run(host, &effects, &label, BeginOptions { from_prompt: false, read_only: Some(closed.read_only) }).await.map_err(run_error)? {
            Begun::Busy(busy) => {
                runs.restore_stop_closed(closed);
                Ok(reply(&format!("[jangseung] 실행을 닫은 뒤 바뀐 파일을 지금 검증하지 못했습니다({busy}). 다음 실행의 검증이 함께 봅니다.")))
            }
            Begun::Opened(run) => {
                if closed.read_only {
                    // 읽기만 약속은 닫힌 실행이 열린 때의 지문으로 견준다(지금 잡은 지문은 닫힌 뒤의 변경을 품는다). 없으면 확인하지 못한 것으로 닫힌다(막는 쪽)
                    let mut state = run.terminal();
                    state.read_only_fingerprint = closed.read_only_fingerprint.clone();
                    state.read_only_after_work |= closed.read_only_after_work;
                }
                note_terminal_activity(host, &run);
                Ok(self.judge_turn(&live.boot, run, text, arrived).await?.answer)
            }
        }
    }

    fn persist_later(&self, boot: Arc<LiveBoot>) {
        // Node는 저장을 예약하고(500ms 모음) 실패해도 세션을 계속한다. 이 엔진은 바로 쓴다. 실패는 서버 로그에 남긴다
        let handle = super::session_effects::schedule_persist(&boot, &self.shared, &self.id);
        let mut pending = self.persists.lock().unwrap_or_else(PoisonError::into_inner);
        pending.retain(|handle| !handle.is_finished());
        pending.extend(handle);
    }
}

impl GatewayHandlers for TerminalHooks {
    /// SessionStart: 안내 글을 주고 CLI가 떴다고 표시한다(화면은 그때부터 다른 패널의 글을 터미널에 붙여 넣는다).
    /// `noteModStarted`(Command Code mod가 불러와졌다는 신호로 시계를 세운다)는 옮기지 않았다: 시계를 거는 것은 실험 CLI를 여는 길이고 이 엔진은 그 길을 열지 않는다
    fn note(&self) -> BoxFut<'_, Result<Option<String>, String>> {
        Box::pin(pulsed(async move {
            let live = self.session()?;
            let note = terminal_gateway_note(&live.boot.project(), live.mode == TerminalMode::Host)?;
            self.terminals.note_cli(&self.id, true);
            Ok(Some(note))
        }))
    }

    /// UserPromptSubmit(ADR-282, H3). `terminalGatewayHandlers`의 `prompt` 갈래: 입력창 신호·사람 답 기다림 표시를 거두고, CLI가 떠 있다고 표시하고, `terminalPromptSubmitted`를 돈다.
    /// 처리 전체를 `tokio::spawn`으로 돌린다: 훅 연결이 끊겨 이 Future가 버려져도 끝까지 돈다(Node와 같다, ADR-282). 실패(`Err`)는 관문이 막는 답으로 바꾼다.
    /// "쓰다 만 글"은 치운다(T7c). 화면용인 "지금 하는 일"은 옮기지 않았다(E6)
    fn prompt<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<PromptOutcome, String>> {
        Box::pin(pulsed(async move {
            // `terminalSession`: 이 서버에서 터미널을 쓸 수 있고, 세션이 있고, 멈추지 않았다. 아니면 막는다
            let live = self.session()?;
            let host = Arc::new(EngineRunHost::bind(self.shared.clone(), &self.id, live.boot.clone(), self.env.clone(), live.mode, self.terminals.clone()));
            note_prompt_arrived(&*host);
            self.terminals.note_cli(&self.id, true);
            // 요청을 보냈으니 desk에 보이던 "쓰다 만 글"은 넘어갔다(Node `noteSessionTerminalCli(.., { promptSubmitted: true })`). 기다리지 않는다
            drop(tokio::spawn(self.terminals.clear_draft_leftover(&self.id)));
            let effects: Arc<dyn PromptEffects> = Arc::new(EnginePromptEffects::new(live.boot.clone(), self.shared.clone(), &self.id, self.watches.clone()));
            let usage: Arc<dyn UsageSource> = Arc::new(EnvUsage::new(self.env.clone()));
            let prompt = input.prop("prompt").and_then(JsValue::as_str).map(str::to_owned);
            let host: Arc<dyn PromptHost> = host;
            match tokio::spawn(prompt_submitted(host, effects, usage, prompt)).await {
                Ok(outcome) => outcome,
                Err(_) => Err("요청 시작 처리가 비정상으로 끝났습니다".to_owned()),
            }
        }))
    }

    /// PreToolUse(ADR-288, H5). `terminalGatewayHandlers`의 `preTool` 갈래: 입력창 신호를 거두고 `terminalToolStarting`을 돈다.
    /// 처리 전체를 `tokio::spawn`으로 돌린다(위 `prompt`와 같은 이유): 연결이 끊겨 이 Future가 버려져도 변경 전 기준 만들기와 보호 경로 고정이 끝까지 돈다. 실패(`Err`)·패닉은 관문이 막는 답으로 바꾼다.
    /// 이 컴퓨터 방식이 아니면 거절한다(컨테이너 방식은 `/workspace` 경로 규칙을 옮기지 않았다)
    fn pre_tool<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<PreToolOutcome, String>> {
        Box::pin(pulsed(async move {
            let live = self.session()?;
            if live.mode != TerminalMode::Host {
                return Err("컨테이너 방식 터미널의 쓰기 직전 판정은 이 엔진이 옮기지 않았습니다".to_owned());
            }
            let host = Arc::new(EngineRunHost::bind(self.shared.clone(), &self.id, live.boot.clone(), self.env.clone(), live.mode, self.terminals.clone()));
            let effects: Arc<dyn PreToolEffects> = Arc::new(EnginePreToolEffects::new(self.app.clone(), live.boot.clone(), self.shared.clone(), &self.id, self.watches.clone()));
            let usage: Arc<dyn UsageSource> = Arc::new(EnvUsage::new(self.env.clone()));
            let host: Arc<dyn PreToolHost> = host;
            // 앞 도구가 studio.yaml에 시크릿을 선언했으면 그 사실을 알린다(#1879). 이 엔진은 값을 쥐지 않아 가릴 수는 없다.
            // 다시 읽기는 판정과 같은 태스크에서 돈다: 기다리는 사이 훅 연결이 끊겨 이 Future가 버려져도 기준 만들기와 판정이 끝까지 돈다(#1780 조건 4·5)
            let (boot, shared, id) = (live.boot.clone(), self.shared.clone(), self.id.clone());
            let hook = input.clone();
            let outcome = match tokio::spawn(async move {
                refresh_secrets(&boot, &shared, &id).await;
                // 화면의 "지금 하는 일"(#920): 도구를 쓰기 시작했다. 판정 앞에서 남긴다(읽기 도구도 이 훅으로 온다). 세션이 비밀 값을 쥐면 대상을 싣지 않는다
                boot.activity().note_tool_use(&hook, at_ms(), boot.has_secrets());
                pre_tool_decision(host, effects, usage, PreToolInput::from_hook(&hook)).await
            })
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => Err("쓰기 직전 처리가 비정상으로 끝났습니다".to_owned()),
            };
            // 거절하면 "지금 하는 일"에 거절 까닭을 남긴다(#942): CLI는 거절된 도구의 끝 훅을 보내지 않을 수 있어, 남기지 않으면 카드가 그 도구를 계속 도는 중으로 보인다
            if let Ok(PreToolOutcome { deny: Some(reason), .. }) = &outcome {
                if !reason.is_empty() {
                    live.boot.activity().note_tool_denied(input, reason, at_ms(), live.boot.has_secrets());
                }
            }
            outcome
        }))
    }

    /// 텔레메트리(`/v1/logs`, ADR-290, H7a). `terminalTelemetry`: 모델 요청을 꺼내 세션 합계·사람 몫·열린 실행에 더하고, 사용량 끊김 표시를 풀고, 한도를 넘으면 그 실행을 멈추라고 알린다.
    /// 처리 전체를 `tokio::spawn`으로 돌린다(위 `prompt`와 같은 이유): 훅 연결이 끊겨 이 Future가 버려져도 더하기와 한도 판정이 끝까지 돈다(덜 세는 쪽이 여는 쪽이다).
    /// CLI 종류·터미널 방식으로 거절하지 않는다: 실행을 열 수 없는 세션이어도 받은 사용량은 센다(거절하면 덜 센다). 실패(`Err`)·패닉은 훅 서버가 5xx로 답한다
    fn telemetry<'a>(&'a self, body: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pulsed(async move {
            let live = self.session()?;
            let host: Arc<dyn TelemetryHost> = Arc::new(EngineRunHost::bind(self.shared.clone(), &self.id, live.boot.clone(), self.env.clone(), live.mode, self.terminals.clone()));
            let effects: Arc<dyn TelemetryEffects> = Arc::new(EngineTelemetryEffects::new(self.terminals.clone(), &self.id, self.env.clone()));
            let usage: Arc<dyn UsageSource> = Arc::new(EnvUsage::new(self.env.clone()));
            match tokio::spawn(terminal_telemetry(host, effects, usage, body.clone())).await {
                Ok(outcome) => outcome,
                Err(_) => Err("텔레메트리 처리가 비정상으로 끝났습니다".to_owned()),
            }
        }))
    }

    /// 도구 서버의 도구 목록(ADR-291, H7b-1). 요청마다 세션의 프로젝트 값에서 새로 만든다. 세션을 읽지 못하거나 값의 모양을 모르면 `Err`다(목록을 지어 내지 않는다)
    fn tool_specs(&self) -> BoxFut<'_, Result<String, String>> {
        Box::pin(async move {
            let live = self.session()?;
            terminal_tools::engine_tools_json(&live.boot.project())
        })
    }

    /// 도구 호출(ADR-292, H7b-2). `runTerminalTool`의 순서(`terminal_tool.rs`)로 판정하고 본체를 부른다. 본체는 `run_in_service`만 돌고(H7b-3) 나머지 도구는 거절한다.
    /// 세션을 읽지 못하면 Node처럼 그 글로 거절한다. 컨테이너 방식은 거절한다. 처리 전체를 `tokio::spawn`으로 돌린다(연결이 끊겨도 줄·기록이 끝까지 돈다). 실패·패닉은 관문이 거절 글로 바꾼다
    fn run_tool<'a>(&'a self, name: &'a str, args: &'a str) -> BoxFut<'a, Result<ToolOutcome, String>> {
        Box::pin(pulsed(async move {
            let live = match self.session() {
                Ok(live) => live,
                Err(message) => return Ok(ToolOutcome { ok: false, content: message }),
            };
            if live.mode != TerminalMode::Host {
                return Ok(ToolOutcome { ok: false, content: format!("[jangseung] {name}: 컨테이너 방식 터미널의 도구는 이 엔진이 옮기지 않았습니다") });
            }
            let host = Arc::new(EngineRunHost::bind(self.shared.clone(), &self.id, live.boot.clone(), self.env.clone(), live.mode, self.terminals.clone()));
            let effects: Arc<dyn PreToolEffects> = Arc::new(EnginePreToolEffects::new(self.app.clone(), live.boot.clone(), self.shared.clone(), &self.id, self.watches.clone()));
            let usage: Arc<dyn UsageSource> = Arc::new(EnvUsage::new(self.env.clone()));
            let host: Arc<dyn PreToolHost> = host;
            let deps = ToolDeps { host, effects, usage, body: self.service_body(&live.boot), project: (*live.boot.project()).clone() };
            // 앞 도구가 studio.yaml에 시크릿을 선언했으면 그 사실을 알린다(#1879). 이 엔진은 값을 쥐지 않아 가릴 수는 없다.
            // 다시 읽기는 도구 처리와 같은 태스크에서 돈다: 기다리는 사이 연결이 끊겨도 줄·기록이 끝까지 돈다
            let (boot, shared, id) = (live.boot.clone(), self.shared.clone(), self.id.clone());
            let (name_owned, args_owned) = (name.to_owned(), args.to_owned());
            match tokio::spawn(async move {
                refresh_secrets(&boot, &shared, &id).await;
                run_terminal_tool(deps, name_owned, args_owned).await
            })
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => Err("도구 처리가 비정상으로 끝났습니다".to_owned()),
            }
        }))
    }

    /// SessionEnd. 갈래는 `SESSION_END_BRANCHES`. 열린 실행을 닫는 일은 `tokio::spawn`한 태스크에서 끝까지 돈다(훅 연결이 끊겨 이 Future가 버려져도 닫기와 되돌리기가 중간에 멈추지 않는다)
    fn session_end<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pulsed(async move {
            let reason = input.prop("reason").and_then(JsValue::as_str);
            // `noteTerminalBusy(id)`: 훅이 왔다는 것은 CLI가 움직인다는 뜻이다. 세션을 읽지 못하면 아무 일도 하지 않는다(Node의 `store.sessions.get`)
            if let Ok(live) = self.session() {
                note_prompt_busy(&EngineRunHost::bind(self.shared.clone(), &self.id, live.boot.clone(), self.env.clone(), live.mode, self.terminals.clone()));
            }
            // 실험 CLI의 갈래: Node는 CLI 표시나 시계만 만지고 열린 실행을 닫지 않는다. 이 엔진은 그 일을 옮기지 않았으므로 통과로 처리하지 않는다.
            // (Node는 이 판정에서 `terminalSession`을 부르므로 세션 오류가 먼저다)
            if matches!(reason, Some("reload" | "dispose")) {
                let live = self.session()?;
                let kind = terminal_cli_kind(&self.env, live.mode, &live.backend);
                if experimental_end(reason, kind) {
                    return Err(format!("{kind} CLI의 {} 갈래는 이 엔진이 옮기지 않았습니다", reason.unwrap_or("")));
                }
            }
            // CLI는 끝났다. 뒤에서 무엇이 실패하든 표시는 내린다(Node도 `terminalCliEnded` 앞에서 내린다)
            self.terminals.note_cli(&self.id, false);
            // `terminalSession(id)`: 세션이 없거나 멈췄으면 던진다
            let live = self.session()?;
            // `terminalCliEnded`: 지금 하는 일을 지운다(할 일·마지막 답은 남긴다)
            live.boot.activity().note_cli_ended();
            let violation = self.app.terminal_violation_host(&self.id).await?;
            // 사람을 기다린다는 표시는 `terminal_cli_ended`가 먼저 지운다. 열린 실행이 있으면 검사 중일 때 미루고 아니면 실패·취소로 닫는다(되돌린다)
            let ticket = self.app.turn_tasks().enter();
            match tokio::spawn(async move {
                let _ticket = ticket;
                terminal_cli_ended(&violation).await;
            })
            .await
            {
                Ok(()) => Ok(()),
                Err(_) => Err("CLI 종료 처리가 비정상으로 끝났습니다".to_owned()),
            }
        }))
    }

    /// Stop(턴 끝, H6e-6, ADR-336). `terminalGatewayHandlers`의 `stop` 갈래: 입력창 신호·사람 확인을 거두고 `terminalTurnEnded`를 돈다.
    /// 열린 실행이 없으면 아무것도 바꾸지 않은 턴이라 빈 답이다. 있으면 **턴 끝 전체를 `tokio::spawn`한 태스크에서 끝까지** 돌린다(앞쪽 → 게이트 → 저장, 실행의 `serial`을 쥔 채):
    /// 훅 연결이 끊기거나 시간 초과로 이 Future가 버려져도 닫기와 되돌리기가 중간에 멈추지 않는다(#1780 조건 4·5). 실패(`Err`)·패닉은 관문이 5xx로 답한다(훅은 판정이 아니라 통지라 CLI를 막지 않는다)
    fn stop<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<StopOutcome, String>> {
        Box::pin(pulsed(async move {
            // 게이트 시간 상한은 훅이 도착한 때부터 센다(`serial`을 기다리는 시간도 센다)
            let arrived = Instant::now();
            let live = self.session()?;
            // 이 stop이 온 때까지 열린 실행의 수(#1804). 그 뒤에 열린 실행은 이 stop의 턴이 아니다
            let started = live.boot.run_slot().started();
            // 앞 도구가 studio.yaml에 시크릿을 선언했으면 그 사실을 알린다(#1879). 이 엔진은 값을 쥐지 않아 가릴 수는 없다
            refresh_secrets(&live.boot, &self.shared, &self.id).await;
            // 화면의 "지금 하는 일"을 지우고 마지막 답을 남긴다(#920). 검증 여부와 상관없다
            live.boot.activity().note_turn_ended(input, at_ms(), live.boot.has_secrets());
            let host = EngineRunHost::bind(self.shared.clone(), &self.id, live.boot.clone(), self.env.clone(), live.mode, self.terminals.clone());
            note_prompt_arrived(&host);
            let text = input.prop("last_assistant_message").and_then(JsValue::as_str).map(|text| text.trim().to_owned()).unwrap_or_default();
            if let Some(run) = open_terminal_run(&host) {
                note_terminal_activity(&host, &run);
                self.clear_attention();
                let judged = self.judge_turn(&live.boot, run, &text, arrived).await?;
                // 줄을 서는 사이 다른 stop이 이 실행을 닫았다(도구 안에서 보낸 stop이 먼저 닫는 경우): 아래에서 닫힌 뒤의 변경을 본다
                if !judged.closed_before {
                    return Ok(judged.answer);
                }
            }
            self.after_close(&live, &host, &text, arrived, started).await
        }))
    }

    /// StopFailure(API 오류로 턴이 끝남, ADR-214, H6e-6). `terminalGatewayHandlers`의 `stopFailure` 갈래: 입력창 신호·사람 확인을 거두고 `terminalTurnFailed`를 돈다.
    /// 게이트를 돌리지 않고 늘 실패로 닫고 되돌린다(검사 중이면 미룬다). 닫기 전체를 `tokio::spawn`한 태스크에서 끝까지 돌린다. CLI는 답을 읽지 않는다
    fn stop_failure<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pulsed(async move {
            let live = self.session()?;
            note_prompt_arrived(&EngineRunHost::bind(self.shared.clone(), &self.id, live.boot.clone(), self.env.clone(), live.mode, self.terminals.clone()));
            // 화면의 "지금 하는 일"을 지운다. 마지막 답에는 오류 글이 남는다
            live.boot.activity().note_turn_ended(input, at_ms(), live.boot.has_secrets());
            let violation = self.app.terminal_violation_host(&self.id).await?;
            let error = input.prop("error").and_then(JsValue::as_str).map(str::to_owned);
            let ticket = self.app.turn_tasks().enter();
            // 앞 도구가 studio.yaml에 시크릿을 선언했으면 그 사실을 알린다(#1879). 이 엔진은 값을 쥐지 않아 가릴 수는 없다. 닫기와 같은 태스크에서 돈다(끊겨도 닫기가 멈추지 않는다)
            let (boot, shared, id) = (live.boot.clone(), self.shared.clone(), self.id.clone());
            match tokio::spawn(async move {
                let _ticket = ticket;
                refresh_secrets(&boot, &shared, &id).await;
                terminal_turn_failed(&violation, error.as_deref()).await;
            })
            .await
            {
                Ok(()) => Ok(()),
                Err(_) => Err("턴 실패 처리가 비정상으로 끝났습니다".to_owned()),
            }
        }))
    }

    /// 지켜보기만 하는 훅(#920, `terminalActivityHook`): 화면의 활동에 넣는다(도구 끝·서브에이전트·할 일). 세션이 없거나 멈췄으면 `Err`다(실패해도 훅의 답은 빈 답이다).
    /// 옮기지 않은 것: 메인 에이전트의 도구 훅이 정체 감시와 사람을 기다림 표시를 갱신하는 일(`noteTerminalActivity`의 `settled`) — 여기는 목록에 보일 사실만 모은다
    fn activity<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pulsed(async move {
            if let Ok(live) = self.session() {
                note_prompt_busy(&EngineRunHost::bind(self.shared.clone(), &self.id, live.boot.clone(), self.env.clone(), live.mode, self.terminals.clone()));
            }
            let live = self.session()?;
            // 앞 도구가 studio.yaml에 시크릿을 선언했으면 그 사실을 알린다(#1879). 이 엔진은 값을 쥐지 않아 가릴 수는 없다
            refresh_secrets(&live.boot, &self.shared, &self.id).await;
            live.boot.activity().note_hook(input, at_ms(), live.boot.has_secrets());
            Ok(())
        }))
    }

    /// 상태 줄 입력(`noteStatusline`): 모델·사용량(한도·캐시·비용·effort)·문맥 창. 세션이 없거나 멈췄으면 `Err`다(훅의 답은 빈 답이다)
    fn statusline<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pulsed(async move {
            let live = self.session()?;
            live.boot.activity().note_statusline(input);
            Ok(())
        }))
    }

    /// Notification(CLI가 사람을 기다림, #1816). `terminalGatewayHandlers`의 `notification` 갈래: 입력창 신호를 거두고 `terminalNotification`을 돈다.
    /// 스냅샷에 표시(`terminalAttention`)만 남기고 `terminal_attention` 이벤트를 낸다. 권한을 대신 허락하거나 CLI의 확인 창을 건너뛰지 않는다(알리기만 하고 판정을 바꾸지 않는다).
    /// `PermissionRequest`(codex·Command Code가 권한 창을 알리는 훅)는 옮기지 않았다: claude-code는 이 훅을 쓰지 않는다. `hook_event_name`이 그것이면 종류가 없는 것으로 보고 무시한다.
    /// 세션이 없거나 멈췄으면 `Err`다(Node의 `terminalSession`이 던진다)
    fn notification<'a>(&'a self, input: &'a HookInput) -> BoxFut<'a, Result<(), String>> {
        Box::pin(pulsed(async move {
            // `noteTerminalBusy(id)`: 훅이 왔다는 것은 CLI가 움직인다는 뜻이다. 세션을 읽지 못하면 아무 일도 하지 않는다(Node의 `store.sessions.get`)
            if let Ok(live) = self.session() {
                note_prompt_busy(&EngineRunHost::bind(self.shared.clone(), &self.id, live.boot.clone(), self.env.clone(), live.mode, self.terminals.clone()));
            }
            let live = self.session()?;
            let host = EngineRunHost::bind(self.shared.clone(), &self.id, live.boot, self.env.clone(), live.mode, self.terminals.clone());
            let kind = if input.prop("hook_event_name").and_then(JsValue::as_str) == Some("PermissionRequest") { "" } else { input.prop("notification_type").and_then(JsValue::as_str).unwrap_or("") };
            if kind.is_empty() {
                return Ok(());
            }
            let run = open_terminal_run(&host);
            if kind == "idle_prompt" {
                let Some(run) = run else { return Ok(()) };
                {
                    let mut state = run.terminal();
                    // 사람의 답을 기다리는 창이 떠 있는 동안의 입력 대기 알림은 입력창 신호가 아니다(그 창에 Enter가 가면 승인이 눌린다). 표시도 덮지 않는다
                    if state.human_prompt_at.is_some() {
                        return Ok(());
                    }
                    // 입력창에 있다는 긍정 신호는 이 알림뿐이다
                    state.cli_at_input = true;
                }
                // 화면에 이미 권한·되묻기 표시가 걸려 있으면 입력 대기가 덮지 않는다
                if shown_attention(&self.shared, &self.id).is_some_and(|(shown, _)| ATTENTION_ALWAYS.contains(&shown.as_str())) {
                    return Ok(());
                }
            } else if !ATTENTION_ALWAYS.contains(&kind) {
                // 모르는 종류는 건지 않는다
                return Ok(());
            } else if let Some(run) = run {
                // 사람의 답을 기다리는 창이 열렸다. 이미 열려 있으면 처음 시각을 지킨다
                let now = host.now_ms();
                run.terminal().human_prompt_at.get_or_insert(now);
            }
            // 같은 권한 창을 되풀이해 알리는 일반 문구로, 이미 걸린 권한 문구(무엇을 묻는지)를 덮지 않는다
            if kind == "permission_prompt" && shown_attention(&self.shared, &self.id).is_some_and(|(shown, message)| shown == "permission_prompt" && !message.is_empty()) {
                return Ok(());
            }
            let message = input.prop("message").and_then(JsValue::as_str).map(notification_message).unwrap_or_default();
            set_terminal_attention(&self.shared, &self.id, kind, &message);
            Ok(())
        }))
    }

    /// 훅 입력에 실린 CLI 대화 id를 기억한다. 꼴이 맞는 것만 받고(옵션처럼 보이는 값·셸 글자는 버린다), 바뀌었을 때만 저장한다. 판정에는 쓰지 않는다
    fn conversation(&self, id: &str) {
        if !is_resumable_conversation(id) {
            return;
        }
        // 세션이 없거나 멈췄으면 기억하지 않는다(Node는 `terminalSession`이 던진다)
        let Ok(live) = self.session() else { return };
        // 자체 CLI(api 백엔드의 이 컴퓨터 방식)의 대화는 이어 붙이지 않으므로 기억하지 않는다. 컨테이너 방식의 api는 터미널을 열지 못하는 조합이다(모델 프록시 설정을 이 엔진은 모른다): 기억하지 않는다
        if live.backend == "api" {
            return;
        }
        let cli = terminal_cli_kind(&self.env, live.mode, &live.backend);
        if live.boot.note_terminal_conversation(cli, id) {
            self.persist_later(live.boot);
        }
    }
}

/// `run.terminal.serial(() => finishTerminalTurn(...))`의 몸통. 실행의 `serial`을 쥔 채 앞쪽 → 게이트 → 저장을 차례로 돈다. 던지지 않는다(오류·중단은 각 단계가 안에서 `catch`로 닫는다).
/// 같은 실행의 턴 끝이 둘 겹쳐도(`serial`이 줄 세운다) 뒤쪽은 앞쪽이 닫은 실행을 "닫힘"으로 읽고 빈 답을 낸다. `serial`을 기다리는 사이 다른 쪽이 이 실행을 닫고 새 실행이 열려도
/// 이 함수는 처음 받은 `run`(그 표)으로만 읽고 닫으므로 새 실행에는 아무것도 적지 않는다
pub async fn finish_terminal_turn(stage: &dyn SaveStageHost, run: &Arc<ActiveRun>, text: &str, arrived: Instant) -> StopOutcome {
    let _serial = run.serial.lock().await;
    finish_locked(stage, run, text, arrived).await
}

/// 턴 끝의 판정 결과와, 판정 앞에 이미 실행이 닫혀 있었는가(#1804)
#[derive(Debug)]
pub struct Judged {
    pub answer: StopOutcome,
    /// 줄을 서는 사이 다른 쪽(앞선 stop·감시·취소)이 이 실행을 닫았다. 그때 이 호출은 아무것도 하지 않았다
    pub closed_before: bool,
}

/// `finish_terminal_turn`에 더해, 이 호출이 실행을 닫았으면 `stop_closed` 표시를 세운다(Node `judgeTerminalTurn`, #1804).
/// 닫혔는지는 줄(`serial`) 안에서 판정 앞뒤로 읽는다: 줄 밖에서 세우면 그 사이 줄에 선 다른 stop이 표시를 보지 못한다
pub async fn finish_stop_turn(stage: &dyn SaveStageHost, run: &Arc<ActiveRun>, text: &str, arrived: Instant, state: &jangseung_session::status::SessionState, runs: &super::terminal_run::RunSlot) -> Judged {
    let _judging = runs.stop_judging();
    let _serial = run.serial.lock().await;
    let closed_before = state.terminal_run_closed(run.ticket);
    let answer = finish_locked(stage, run, text, arrived).await;
    if !closed_before && state.terminal_run_closed(run.ticket) {
        let terminal = run.terminal();
        runs.note_stop_closed(StopClosed { read_only: terminal.read_only, read_only_after_work: terminal.read_only_after_work, read_only_fingerprint: terminal.read_only_fingerprint.clone() });
    }
    Judged { answer, closed_before }
}

async fn finish_locked(stage: &dyn SaveStageHost, run: &Arc<ActiveRun>, text: &str, arrived: Instant) -> StopOutcome {
    let gate_host = stage.gate_host();
    // 게이트·저장은 안에서 패닉을 잡지만 앞쪽은 아니다. 앞쪽이 패닉하면 `checking`만 내려가고, 그 사이 CLI 종료가 미룸만 남겼다면 아무도 닫지 않는다:
    // 잡아서 알아보지 못한 판정으로 실패로 닫는다(#1803 독립 검토)
    let front = match CatchPanic(Box::pin(turn_end_front(gate_host.front(), run, text, arrived))).await {
        Ok(front) => front,
        Err(message) => {
            eprintln!("[b-studio] 턴 끝의 앞쪽이 비정상으로 끝났습니다: {message}");
            return close_unknown_verdict(gate_host.front(), run).await;
        }
    };
    match front {
        FrontOutcome::Closed(reply) => reply,
        FrontOutcome::Threw(entry, error) => turn_end_threw(gate_host, run, entry, &error).await,
        FrontOutcome::ToGate(entry) => match turn_end_gate(gate_host, run, entry).await {
            GateStageOutcome::Pass(pass) => turn_end_save(stage, run, pass).await,
            GateStageOutcome::Closed(reply) | GateStageOutcome::Feedback(reply) => reply,
        },
    }
}

impl EngineApp {
    /// 세션 하나의 관문 처리기. 터미널 열기를 켜는 조각이 `start_with_handlers(|| handlers, host)`에 넘긴다(ADR-279). 세션 표를 읽지 못하는 서버는 처리기를 만들지 않는다
    pub async fn terminal_handlers(self: &Arc<Self>, id: &str) -> Result<Arc<TerminalHooks>, String> {
        self.build_terminal_handlers(id, None).await
    }

    /// 감시 등록부를 꽂은 처리기(`terminal_handlers(id)` + `with_watches`). 열기 준비(`prepare_terminal_open`, H8a+b)만 부른다.
    /// 꽂지 않은 처리기는 모든 요청 시작·턴 끝을 "감시 등록 없음"으로 막는다(열린 쪽으로 틀리지 않게)
    pub(super) async fn terminal_handlers_watched(self: &Arc<Self>, id: &str, watches: Arc<WatchRegistry>) -> Result<Arc<TerminalHooks>, String> {
        self.build_terminal_handlers(id, Some(watches)).await
    }

    async fn build_terminal_handlers(self: &Arc<Self>, id: &str, watches: Option<Arc<WatchRegistry>>) -> Result<Arc<TerminalHooks>, String> {
        let shared = match &*self.state().await {
            State::Ready(shared) => shared.clone(),
            State::Refused(reason) => return Err(reason.clone()),
        };
        let hooks = TerminalHooks::new(self.clone(), shared, self.terminals().clone(), self.env().clone(), id);
        Ok(Arc::new(match watches {
            Some(watches) => hooks.with_watches(watches),
            None => hooks,
        }))
    }
}

/// `noteTerminalBusy`만(입력창 신호를 거둔다). 사람 확인 창은 건드리지 않는다
fn note_prompt_busy(host: &EngineRunHost) {
    super::terminal_run::note_terminal_busy(host);
}

/// `clearTerminalAttention(session)`: 사람을 기다린다는 표시(`terminalAttention`)가 있으면 지우고 `terminal_attention` 이벤트를 낸다. 표시가 없거나 세션이 표에 없으면 아무것도 하지 않는다.
/// 엔진 어디서든 부를 수 있게 처리기 밖으로 꺼냈다(실행 닫기 조립이 부른다, H6a-4b). 동작은 그대로다. **지우는 쪽**이다(표시를 거둘 뿐 새로 세우지 않는다)
pub fn clear_terminal_attention(shared: &Shared, id: &str) {
    let mut table = locked(shared);
    let Some(entry) = table.entry_mut(id) else { return };
    if !entry.snapshot().prop("terminalAttention").is_some_and(JsValue::truthy) {
        return;
    }
    if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
        snapshot.remove("terminalAttention");
    }
    let at = iso_now();
    let event = object(vec![("type", Some(JsValue::str("terminal_attention"))), ("at", Some(JsValue::str(&at)))]);
    if let Err(reason) = entry.emit_event(&event, at) {
        eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {id}: {reason}");
    }
}

/// 언제나 사람을 기다리는 것으로 보는 알림 종류(Node `TERMINAL_ATTENTION_ALWAYS`). `idle_prompt`(입력 대기)는 열린 실행이 있을 때만 본다
const ATTENTION_ALWAYS: [&str; 3] = ["permission_prompt", "elicitation_dialog", "agent_needs_input"];

/// 지금 걸린 사람 기다림 표시의 (종류, 문구). 없거나 읽지 못하면 `None`
fn shown_attention(shared: &Shared, id: &str) -> Option<(String, String)> {
    let table = locked(shared);
    let entry = table.get(id)?;
    let shown = entry.snapshot().prop("terminalAttention").filter(|shown| shown.truthy())?;
    let kind = shown.prop("kind").and_then(JsValue::as_str).unwrap_or("").to_owned();
    let message = shown.prop("message").and_then(JsValue::as_str).unwrap_or("").to_owned();
    Some((kind, message))
}

/// `setTerminalAttention(session, kind, message)`: 스냅샷에 `{kind, message, at}`를 두고 같은 내용의 `terminal_attention` 이벤트를 낸다. 알리기만 한다(저장하지 않는다, Node와 같다). 세션이 표에 없으면 아무것도 하지 않는다
fn set_terminal_attention(shared: &Shared, id: &str, kind: &str, message: &str) {
    let mut table = locked(shared);
    let Some(entry) = table.entry_mut(id) else { return };
    let at = iso_now();
    let shown = object(vec![("kind", Some(JsValue::str(kind))), ("message", Some(JsValue::str(message))), ("at", Some(JsValue::str(&at)))]);
    if let JsValue::Obj(snapshot) = entry.snapshot_mut() {
        snapshot.set("terminalAttention", shown);
    }
    let event = object(vec![("type", Some(JsValue::str("terminal_attention"))), ("kind", Some(JsValue::str(kind))), ("message", Some(JsValue::str(message))), ("at", Some(JsValue::str(&at)))]);
    if let Err(reason) = entry.emit_event(&event, at) {
        eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {id}: {reason}");
    }
}

/// `notificationMessage(message)`(`terminal-activity.ts`): Claude 알림의 알려진 영어 문구를 우리말로. 모르는 문구는 그대로 둔다.
/// `/needs your permission to use (.+?)\.?$/i`는 앞뒤 공백을 뗀 글에서 찾고, 뒤의 글이 한 줄이어야 맞는다(`.`은 줄바꿈에 맞지 않는다). 대소문자는 ASCII만 가린다
fn notification_message(message: &str) -> String {
    const PERMISSION: &str = "needs your permission to use ";
    let trimmed = crate::auth::js_trim(message);
    let lower = trimmed.to_ascii_lowercase();
    if let Some(at) = lower.find(PERMISSION) {
        let rest = &trimmed[at + PERMISSION.len()..];
        let one_line = !rest.chars().any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'));
        if one_line && !rest.is_empty() {
            // 게으른 `(.+?)`는 마지막 마침표 하나를 `\.?`에 넘긴다(글이 마침표 하나뿐이면 그것이 글이다)
            let tool = if rest.len() > 1 { rest.strip_suffix('.').unwrap_or(rest) } else { rest };
            return format!("{tool} 허락 필요");
        }
    }
    if lower.contains("waiting for your input") {
        return "입력을 기다립니다".to_owned();
    }
    message.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 실험_cli의_끝_갈래는_정확히_둘이다() {
        assert!(experimental_end(Some("reload"), "commandcode"));
        assert!(experimental_end(Some("dispose"), "opencode"));
        for (reason, kind) in [(Some("reload"), "claude"), (Some("reload"), "opencode"), (Some("dispose"), "commandcode"), (Some("dispose"), "claude"), (Some("other"), "commandcode"), (None, "opencode")] {
            assert!(!experimental_end(reason, kind), "{reason:?} {kind}");
        }
    }

    #[test]
    fn cli_종류는_node의_terminal_cli_kind와_같다() {
        let on = Env::from_pairs([("JANGSEUNG_EXPERIMENTAL", "1")]);
        let off = Env::default();
        let table = [
            (&off, TerminalMode::Host, "claude-code", "claude"),
            (&off, TerminalMode::Host, "codex", "codex"),
            (&off, TerminalMode::Host, "commandcode", "claude"),
            (&on, TerminalMode::Host, "commandcode", "commandcode"),
            (&on, TerminalMode::Host, "opencode", "opencode"),
            (&on, TerminalMode::Host, "gemini", "gemini"),
            (&on, TerminalMode::Container, "commandcode", "claude"),
            (&on, TerminalMode::Container, "codex", "codex"),
            (&on, TerminalMode::Host, "api", "claude"),
        ];
        for (env, mode, backend, expected) in table {
            assert_eq!(terminal_cli_kind(env, mode, backend), expected, "{backend}");
        }
    }
}
