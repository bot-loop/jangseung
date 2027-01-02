/**
 * 관제 화면(#101)의 집계.
 *
 * 세션·작업 분해 레인·플릿 구성원을 한 목록으로 모으고, "지금 사람이 봐야 할 것"(개입 필요)을 먼저 세운다.
 * GitHub Copilot Mission Control·VS Code Agent Sessions의 "개입 필요" 인박스처럼, 전체 나열이 아니라 볼 것을 먼저 보여 주는 것이 목적이다.
 *
 * 판정 규칙(state·attention)은 순수 함수로 두고 테스트한다. 수집기는 기존 목록 함수가 돌려주는 것만 쓴다 —
 * 권한 규칙을 새로 만들지 않는다(로그인한 사람이 볼 수 있는 것은 그대로).
 */
import type { AgentEvent, AgentUsage, RequestMismatch } from '@jangseung/agent';
import { stripAnsi } from '@jangseung/sandbox';
import type { FleetView } from '@/lib/fleet-types';
import { mismatchLine } from '@/lib/mismatch';
import type { SessionMode, SessionSnapshot, StudioEvent } from '@/lib/studio-events';
import type { TaskPlanView } from '@/lib/task-plan-types';
import { listFleets } from './fleets';
import type { ChangeSizeView } from './session-change-size';
import type { GateRepeatView } from './session-gate-repeat';
import { sessionTerminalPresence } from './session-terminal';
import { cleanDraftText } from './session-terminal-draft';
import { START_PENDING_MESSAGE, startScreenShown } from './start-screen';
import type { ActivityContext, ActivityNow, ActivitySubagent, ActivityTodos, ActivityUsage, TerminalActivityView } from './terminal-activity';
import type { AgentCapabilities, TerminalAgentRow } from './terminal-agents';
import { limitWaitView, type LimitWaitView } from './session-limit-wait';
import { overviewSessions, sessionBackend, sessionCapabilities, sessionBranch, sessionChangeSize, sessionGateRepeat, sessionPendingFiles, sessionHistory, sessionTerminalActivity, sessionTerminalAgents } from './sessions';
import { listTaskPlans } from './task-plans';
import { totalTokens } from '@/lib/usage';
import { userLimitSetting } from './session-limits';
import { pickTokenLimitView, tokenLimitView, type TokenLimitView } from './token-limit-stages';
import { userTokens } from './usage-state';
import { buildTokenReports, tokenPricing, type TokenPricing } from './token-report';

export type AgentKind = 'session' | 'lane' | 'fleet';
/** dormant: 샌드박스를 아직 켜지 않은 세션(지연 기동). idle: 켜져 있지만 요청을 처리하지 않는다 */
/** done: 작업 카드 계획이 끝나 자원을 돌려주려고 멈춘 레인(사람이 멈춘 stopped와 가른다, #868) */
export type AgentState = 'working' | 'idle' | 'booting' | 'dormant' | 'stopped' | 'done' | 'error';
/** 개입이 필요한 이유. 여러 개면 우선순위가 높은 것 하나만 남긴다 */
export type AgentAttention = 'approval' | 'gate_failed' | 'needs_review' | 'error' | 'budget';

/** 개입 필요 우선순위(앞일수록 먼저) */
export const ATTENTION_PRIORITY: readonly AgentAttention[] = ['approval', 'gate_failed', 'needs_review', 'error', 'budget'];
/** 제목은 요청 앞 이 글자 수로 줄인다 */
export const TITLE_CHARS = 80;
/** 개입 사유 한 줄은 이 글자 수로 줄인다 */
export const REASON_CHARS = 120;

export interface AgentItem {
  kind: AgentKind;
  /** 세션 id(레인·플릿은 그 구성원의 세션 id). 계획 승인 대기는 `plan:<id>` */
  id: string;
  title: string;
  projectName: string;
  /** 누르면 이동할 곳(세션 화면·작업 분해 화면) */
  href: string;
  owner?: string;
  state: AgentState;
  attention?: AgentAttention;
  /** 개입이 필요한 까닭 한 줄(세션 오류의 첫 줄, 검증 실패한 실행의 요약). 알 수 없으면 없다 */
  reason?: string;
  /** 이 항목이 실제로 쓰는 백엔드(레인은 그 레인이 고른 backend). 알 수 없으면 없다 */
  backend?: SessionMode;
  lastActivityAt: string;
  /** 실행 중일 때 요청 시작부터 지난 시간 */
  runningForMs?: number;
  tokens?: AgentUsage;
  /** 실행 중일 때 마지막 에이전트 이벤트 한 줄 */
  activity?: string;
  /** 여러 명 비교(fleet)·나눠서 병렬(plan)에 속한 항목이면 그 작업. 작업 화면이 이 값으로 한 줄로 묶는다 */
  group?: AgentGroup;
  /** 레인·플릿 구성원의 세션이 없다(지워졌다): 계획·플릿 기록만 남아 열거나 고칠 수 없다. desk는 이 항목을 올리지 않는다 */
  sessionMissing?: boolean;
  /** 세션 터미널을 연 세션일 때만(#835): CLI가 떠 있는지, 권한 확인 창에서 사람을 기다리는지 */
  terminal?: AgentTerminalStatus;
  /**
   * 권한을 묻기 시작한 시각(ADR-386). 권한을 기다릴 때만 있다. 묻는 내용(명령·코드)은 여기 싣지 않는다: 이 목록은 로그인한 모두가 보고,
   * 내용은 세션을 만든 사람과 관리자만 보는 활동 기록 통로가 준다. desk는 이 시각으로 받은 내용이 지금 것인지 가린다
   */
  permissionAt?: string;
  /** 게이트의 지금 상태와 게이트를 통과한 체크포인트 수(#835). 세션 스냅샷이 없으면 없다 */
  gate?: AgentGateStatus;
  /** 세션 기록의 실행 비용 합(추정, 가격표 기준). 모르면 없다 */
  costUsd?: number;
  /** 터미널 CLI의 메인·서브에이전트별 토큰·상태·하는 일(#843). 터미널 사용량을 받은 적이 없으면 없다 */
  agents?: AgentDetail[];
  /** 이 에이전트가 할 수 있는 범위(#843). 기억에 없는 세션이면 없다 */
  capabilities?: AgentCapabilities;
  /** 세션을 띄운 AI 계정(#885). 기본 계정이면 없다. desk가 그 계정의 사용량 막대(#889)와 그림(#890)을 잇는다 */
  accountId?: string;
  /** 다음 요청에 확인 선언 변경 허용이 켜져 있다(#916, ADR-164) */
  checkChangesArmed?: true;
  /** 터미널 CLI가 지금(또는 방금) 쓰는 도구와 대상(#920). 턴이 끝나면 없다 */
  now?: ActivityNow;
  /** 터미널 CLI가 알린 지금의 모델 이름(#1439). 알리지 않았으면 없다(모름) */
  model?: string;
  /** 같은 세션에서 모델이 바뀐 것을 보았다(#1439). desk가 "캐시를 처음부터 다시 계산합니다" 한 줄을 보인다 */
  modelChange?: { from: string; to: string };
  /** 에이전트의 할 일 목록 진행(#920) */
  todos?: ActivityTodos;
  /** 문맥 창을 얼마나 썼는가(#920). Claude는 상태 줄, Codex는 그 대화의 세션 기록 숫자(#978)에서 온다 */
  context?: ActivityContext;
  /** 상태 줄이 알린 5시간·주간 한도·캐시 적중률·비용·effort(#1468). 알린 것만 있다. 보여 주는 데만 쓴다(판정에 쓰지 않는다) */
  usage?: ActivityUsage;
  /** 턴 끝의 마지막 답 한 줄(#920, 200자 안) */
  lastMessage?: string;
  /** 터미널 CLI가 지금 요청(턴)을 시작한 시각(#933). 작업 중일 때만. desk가 "몇 분째"를 센다 */
  workingSince?: string;
  /** 샌드박스를 띄우기 시작한 시각(#961). 띄우는 중일 때만. 처음 이미지를 받으면 몇 분 걸려 desk가 "몇 분째"를 센다 */
  bootingSince?: string;
  /** 이번(끝났으면 마지막) 요청에서 관문이 거절한 쓰기 수(#955). 거절이 없었으면 없다 */
  turnDenied?: number;
  /**
   * 같은 프로젝트의 다른 세션과 최신 체크포인트를 합쳐 본 결과(ADR-267). 충돌이거나 확인하지 못한 상대가 있을 때만 있다.
   * 알림만 한다: 게이트 판정·상태·확인 필요에 들어가지 않는다
   */
  mergePreview?: MergePreviewSummary;
  /**
   * 세션·사람 토큰 한도에 대한 사용 비율(#1427). 두 한도가 모두 걸려 있으면 더 빠듯한 쪽이다. 한도가 없으면 없다.
   * percent·used가 없으면 사용량을 읽지 못한 것(모름)이지 0%가 아니다
   */
  tokenLimit?: TokenLimitView;
  /**
   * 같은 게이트 실패가 연속으로 되풀이되어 사람에게 알린 상태(#1568): 연속 횟수와 실패한 검사. 열린 터미널 실행에서만 있고, 알림만 한다(게이트는 그대로 돈다).
   * 연속이 끊기거나 게이트를 통과하거나 실행이 닫히면 없어진다
   */
  gateRepeat?: GateRepeatView;
  /**
   * 가장 최근 체크포인트가 알릴 만큼 컸다는 표시(ADR-269): 파일 수·줄 수와 가장 많이 바뀐 파일. 알림만 한다(게이트·체크포인트는 그대로).
   * 새 체크포인트가 남거나 되돌려 그 체크포인트가 최신이 아니게 되면 없어진다
   */
  changeSize?: ChangeSizeView;
  /** 세션이 일하는 Git 브랜치(#1675). 모르면 없다 */
  branch?: string;
  /** 마지막 체크포인트 이후 바뀐 파일 수(#1675). 모르면 없고, 0은 바뀐 것이 없다는 뜻이다 */
  pendingFiles?: number;
}

/** `studio status`·desk가 보이는 병합 미리 재생 요약. 파일 이름은 앞 다섯 개만 싣는다(전체 수는 total) */
export interface MergePreviewSummary {
  conflicts: Array<{ peer: string; peerLabel?: string; files: string[]; total: number }>;
  unknown: Array<{ peer: string; peerLabel?: string; reason: string }>;
  /** 충돌하지 않는다고 확인한 상대 수 */
  clean: number;
}

/** 스냅샷의 병합 미리 재생 항목을 요약으로 바꾼다. 충돌도 모름도 없으면 없다(깨끗한 것만으로는 알릴 것이 없다) */
export function mergePreviewSummary(snapshot: Pick<SessionSnapshot, 'mergePreview' | 'status'> | undefined): MergePreviewSummary | undefined {
  const entries = snapshot?.mergePreview;
  if (!entries || entries.length === 0 || snapshot?.status === 'stopped') return undefined;
  const summary: MergePreviewSummary = { conflicts: [], unknown: [], clean: 0 };
  for (const entry of entries) {
    const who = { peer: entry.peer, ...(entry.peerLabel ? { peerLabel: entry.peerLabel } : {}) };
    if (entry.state === 'conflict') summary.conflicts.push({ ...who, files: (entry.files ?? []).slice(0, 5), total: entry.total ?? entry.files?.length ?? 0 });
    else if (entry.state === 'unknown') summary.unknown.push({ ...who, reason: entry.reason ?? '모름' });
    else summary.clean += 1;
  }
  return summary.conflicts.length > 0 || summary.unknown.length > 0 ? summary : undefined;
}

/** 에이전트 내역 한 행(#843). studio desk와 작업 화면이 그대로 그린다 */
export type AgentDetail = TerminalAgentRow;
export type { AgentCapabilities };

export interface AgentTerminalStatus {
  cli: 'up' | 'down';
  /** 사람을 기다리는 까닭(#920): 권한 확인·되묻기·입력 필요·입력 대기. CLI가 떠 있을 때만 */
  waiting?: AgentWaitingKind;
  /** 기다리는 까닭 한 줄(CLI가 보인 문구, #920). 없으면 없다 */
  message?: string;
  /** 입력창에 되살리지 못한 "쓰다 만 글"(ADR-237). 복사할 수 있게 desk가 보인다. 없으면 없다 */
  draft?: string;
  /**
   * 사람이 끊은 턴으로 **추정**한다(ADR-304): 끊는 키 뒤 1초 안에 훅이 없었다. 끝났다는 증거가 아니다 — 표시와 기다리기에만 쓰고, 다음 훅이 오면 사라진다.
   * 실행이 열려 있고 CLI가 떠 있고 사람을 기다리는 창이 없을 때만 싣는다
   */
  inferred?: 'interrupted';
  /** 사용 한도에 걸려 CLI가 이어 가기를 기다린다(ADR-385). until은 늦어도 닫는 시각이고 한도가 풀리는 시각이 아니다. 실행이 열려 있고 CLI가 떠 있을 때만 */
  limitWait?: LimitWaitView;
}

export type AgentWaitingKind = 'permission' | 'question' | 'input' | 'idle';

/** CLI의 알림 종류 → 화면이 쓰는 기다림의 종류(#920). 모르는 종류는 싣지 않는다 */
const WAITING_KIND: Readonly<Record<string, AgentWaitingKind>> = {
  permission_prompt: 'permission',
  elicitation_dialog: 'question',
  agent_needs_input: 'input',
  idle_prompt: 'idle',
};

/**
 * verifying: 지금 실행에서 검증이 시작됐고 아직 결과가 없다. passed·failed: 지금(또는 마지막) 실행의 마지막 검증 판정.
 * none: 이번 실행에 판정이 없다(질문, 바꾼 것 없음, 취소, 아직 검증 전)
 */
export interface AgentGateStatus {
  state: 'verifying' | 'passed' | 'failed' | 'none';
  checkpoints: number;
  /** 통과한 마지막 실행이 남긴 체크포인트의 지난 단계 수(#1983). 남긴 것이 없으면 싣지 않는다 */
  passedStages?: number;
}

/** 항목이 속한 작업. href는 그 작업의 화면(비교·병렬 화면에서 그 작업을 연다) */
export interface AgentGroup {
  kind: 'fleet' | 'plan';
  id: string;
  href: string;
}

export interface AgentTotals {
  total: number;
  attention: number;
  working: number;
  /** 개입 필요·작업 여부와 상관없이 목록에 있는 항목의 세션 토큰 합 */
  tokens: AgentUsage;
}

/** 관제 화면이 쓰는 세션 원자료(수집기 `overviewSessions`가 만든다) */
export interface SessionOverviewSource {
  snapshot: SessionSnapshot;
  /** 마지막 실행 결과·활동을 판단할 최근 이벤트만 */
  recent: readonly StudioEvent[];
  updatedAt: string;
  /** 실행 중이면 요청 시작 시각 */
  runningSince?: string;
  /** 샌드박스를 띄우는 중이면 띄우기 시작한 시각(#961) */
  bootingSince?: string;
  /** 마지막 요청(제목) */
  lastRequest?: string;
  /** 이 프로세스에서 세션 터미널을 연 적이 있으면 그 CLI가 떠 있는지(withDeskFacts가 붙인다) */
  terminal?: TerminalPresence;
  /** 세션 기록 전체에서 계산한 실행 비용 합(withDeskFacts가 붙인다) */
  costUsd?: number;
  /** 에이전트 내역(withDeskFacts가 붙인다, #843) */
  agents?: readonly TerminalAgentRow[];
  /** 할 수 있는 범위(withDeskFacts가 붙인다, #843) */
  capabilities?: AgentCapabilities;
  /** 터미널 CLI의 활동(withDeskFacts가 붙인다, #920) */
  live?: TerminalActivityView;
  /** 토큰 한도 사용 비율(withDeskFacts가 붙인다, #1427) */
  tokenLimit?: TokenLimitView;
  /** 같은 게이트 실패의 되풀이(withDeskFacts가 붙인다, #1568) */
  gateRepeat?: GateRepeatView;
  /** 최근 체크포인트의 변경 크기(withDeskFacts가 붙인다, ADR-269) */
  changeSize?: ChangeSizeView;
  /** 세션이 일하는 Git 브랜치(#1675). 모르면 없다 */
  branch?: string;
  /** 마지막 체크포인트 이후 바뀐 파일 수(#1675). 모르면 없고, 0은 바뀐 것이 없다는 뜻이다 */
  pendingFiles?: number;
}

/** studio desk 사이드바의 사실을 모으는 곳. 테스트가 바꿔 끼운다 */
export interface DeskFactDeps {
  terminal: (sessionId: string) => TerminalPresence | undefined;
  costUsd: (sessionId: string) => number | undefined;
  /** 에이전트 내역(#843). 주지 않으면 붙이지 않는다 */
  agents?: (sessionId: string) => readonly TerminalAgentRow[] | undefined;
  /** 할 수 있는 범위(#843). 주지 않으면 붙이지 않는다 */
  capabilities?: (sessionId: string) => AgentCapabilities | undefined;
  /** 터미널 CLI의 활동(#920). 주지 않으면 붙이지 않는다 */
  live?: (sessionId: string) => TerminalActivityView | undefined;
  /** 토큰 한도 사용 비율(#1427). 주지 않으면 붙이지 않는다 */
  tokenLimit?: (snapshot: SessionSnapshot) => TokenLimitView | undefined;
  /** 같은 게이트 실패의 되풀이(#1568). 주지 않으면 붙이지 않는다 */
  gateRepeat?: (sessionId: string) => GateRepeatView | undefined;
  /** 최근 체크포인트의 변경 크기(ADR-269). 주지 않으면 붙이지 않는다 */
  changeSize?: (sessionId: string) => ChangeSizeView | undefined;
  /** 세션의 Git 브랜치(#1675). 주지 않거나 모르면 붙이지 않는다 */
  branch?: (sessionId: string) => string | undefined;
  /** 바뀐 파일 수(#1675). 주지 않거나 모르면 붙이지 않는다 */
  pendingFiles?: (sessionId: string) => number | undefined;
}

/** 브랜치 이름은 git이 준 글이라 제어 문자·이스케이프를 거르고 길이를 자른다. 거르고 나서 비면 모름이다 */
function cleanBranch(branch: string | undefined): string | undefined {
  if (!branch) return undefined;
  const clean = stripAnsi(branch).replace(/[\u0000-\u001f\u007f-\u009f]/g, '').trim();
  return clean ? clean.slice(0, 200) : undefined;
}

/** 수집한 세션에 터미널 CLI 상태와 비용을 붙인다(#835). 모르는 값은 붙이지 않는다 */
export function withDeskFacts(sessions: readonly SessionOverviewSource[], deps: DeskFactDeps): SessionOverviewSource[] {
  return sessions.map((source) => {
    const terminal = deps.terminal(source.snapshot.id);
    const costUsd = deps.costUsd(source.snapshot.id);
    const agents = deps.agents?.(source.snapshot.id);
    const capabilities = deps.capabilities?.(source.snapshot.id);
    const live = deps.live?.(source.snapshot.id);
    const tokenLimit = deps.tokenLimit?.(source.snapshot);
    const gateRepeat = deps.gateRepeat?.(source.snapshot.id);
    const changeSize = deps.changeSize?.(source.snapshot.id);
    const branch = cleanBranch(deps.branch?.(source.snapshot.id));
    const pendingFiles = deps.pendingFiles?.(source.snapshot.id);
    return {
      ...source,
      ...(terminal ? { terminal } : {}),
      ...(costUsd !== undefined ? { costUsd } : {}),
      ...(agents && agents.length > 0 ? { agents } : {}),
      ...(capabilities ? { capabilities } : {}),
      ...(live ? { live } : {}),
      ...(tokenLimit ? { tokenLimit } : {}),
      ...(gateRepeat ? { gateRepeat } : {}),
      ...(changeSize ? { changeSize } : {}),
      ...(branch ? { branch } : {}),
      ...(pendingFiles !== undefined ? { pendingFiles } : {}),
    };
  });
}

export interface AgentOverviewInput {
  sessions: readonly SessionOverviewSource[];
  plans: readonly TaskPlanView[];
  fleets: readonly FleetView[];
  /** 진행 시간 계산 기준 시각. 테스트가 고정한다 */
  now?: number;
}

interface AgentRow {
  kind: AgentKind;
  id: string;
  href: string;
  title: string;
  projectName: string;
  owner?: string;
  snapshot?: SessionSnapshot;
  recent?: readonly StudioEvent[];
  updatedAt: string;
  runningSince?: string;
  bootingSince?: string;
  /** 스냅샷이 없을 때의 상태(레인·플릿 구성원의 세션이 사라졌을 때) */
  fallbackState?: AgentState;
  /** 스냅샷이 없을 때의 개입 사유 */
  fallbackAttention?: AgentAttention;
  /** 스냅샷이 없을 때 개입 사유를 설명하는 원문(레인 오류) */
  fallbackReason?: string;
  /** 계획 승인 대기(세션 밖 사실) */
  approval?: boolean;
  /** 끝난 레인이다. 통합이 레인 세션을 멈춰 자원을 돌려주므로, 멈춘 세션을 중지 대신 끝남으로 본다(#868) */
  finishedLane?: boolean;
  /** 이 항목이 쓰는 백엔드 */
  backend?: SessionMode;
  /** 스냅샷이 없을 때의 토큰 */
  tokens?: AgentUsage;
  group?: AgentGroup;
  /** 레인·플릿 구성원의 세션이 없다(지워졌다). 기록만 남아 열 수 없다 */
  sessionMissing?: boolean;
  terminal?: TerminalPresence;
  costUsd?: number;
  agents?: readonly TerminalAgentRow[];
  capabilities?: AgentCapabilities;
  live?: TerminalActivityView;
  tokenLimit?: TokenLimitView;
  gateRepeat?: GateRepeatView;
  changeSize?: ChangeSizeView;
  /** 세션이 일하는 Git 브랜치(#1675). 모르면 없다 */
  branch?: string;
  /** 마지막 체크포인트 이후 바뀐 파일 수(#1675). 모르면 없고, 0은 바뀐 것이 없다는 뜻이다 */
  pendingFiles?: number;
}

function emptyUsage(): AgentUsage {
  return { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 };
}

/**
 * 세션·레인·플릿을 한 목록으로 모은다. 같은 세션이 레인·플릿에 속하면 그 종류로 한 번만 올린다(중복 방지).
 * 정렬: 개입 필요 먼저, 그다음 작업 중, 그다음 최근 활동 순.
 */
export function buildAgentOverview(input: AgentOverviewInput): { items: AgentItem[]; totals: AgentTotals } {
  const now = input.now ?? Date.now();
  const byId = new Map(input.sessions.map((source) => [source.snapshot.id, source]));
  const consumed = new Set<string>();
  const rows: AgentRow[] = [];

  // 작업 분해: 승인 대기 중이면 레인 세션이 아직 없다. 계획 하나를 항목으로 올려 승인을 기다린다고 알린다.
  // 명세 파일의 작업이 시작 전 승인을 기다릴 때도 같다(도는 중인 계획이라 레인 세션도 함께 올린다, #2047)
  for (const plan of input.plans) {
    const awaiting = plan.status === 'awaiting_approval';
    if (awaiting || (plan.status === 'running' && plan.lanes.some((lane) => lane.tasks.some((task) => task.status === 'waiting_approval')))) {
      rows.push({
        kind: 'lane',
        id: `plan:${plan.id}`,
        href: `/task-plans?id=${encodeURIComponent(plan.id)}`,
        title: plan.request,
        projectName: plan.projectId,
        owner: plan.owner,
        updatedAt: plan.createdAt,
        approval: true,
        fallbackState: 'idle',
        tokens: plan.planning?.usage,
        group: planGroup(plan.id),
      });
    }
    if (awaiting) continue;
    for (const lane of plan.lanes) {
      if (!lane.sessionId) continue;
      const source = byId.get(lane.sessionId);
      if (source) consumed.add(lane.sessionId);
      rows.push({
        kind: 'lane',
        id: lane.sessionId,
        href: `/sessions/${lane.sessionId}`,
        title: plan.request,
        projectName: plan.projectId,
        owner: plan.owner,
        ...(source
          ? { snapshot: source.snapshot, recent: source.recent, updatedAt: source.updatedAt, ...(source.runningSince ? { runningSince: source.runningSince } : {}), ...(source.bootingSince ? { bootingSince: source.bootingSince } : {}), ...deskFactsOf(source), ...(lane.status === 'done' ? { finishedLane: true } : {}) }
          : { updatedAt: lane.finishedAt ?? lane.startedAt ?? plan.createdAt, fallbackState: laneState(lane.status), fallbackAttention: laneAttention(lane), ...(lane.error ? { fallbackReason: lane.error } : {}), sessionMissing: true }),
        // 레인은 그 레인이 고른 백엔드(세션이 있으면 스냅샷)를 보여 준다
        backend: source ? sessionBackend(source.snapshot) : lane.backend,
        group: planGroup(plan.id),
      });
    }
  }

  // 플릿 구성원
  for (const fleet of input.fleets) {
    for (const member of fleet.members) {
      const source = byId.get(member.sessionId);
      if (source) consumed.add(member.sessionId);
      rows.push({
        kind: 'fleet',
        id: member.sessionId,
        href: `/sessions/${member.sessionId}`,
        title: fleet.request,
        projectName: fleet.projectName,
        owner: fleet.owner,
        ...(source
          ? { snapshot: source.snapshot, recent: source.recent, updatedAt: source.updatedAt, ...(source.runningSince ? { runningSince: source.runningSince } : {}), ...(source.bootingSince ? { bootingSince: source.bootingSince } : {}), ...deskFactsOf(source) }
          : { updatedAt: member.finishedAt ?? member.startedAt ?? fleet.createdAt, fallbackState: fleetMemberState(member.status), fallbackAttention: fleetMemberAttention(member.status), sessionMissing: true }),
        backend: source ? sessionBackend(source.snapshot) : undefined,
        tokens: source?.snapshot.tokens ?? member.usage,
        group: { kind: 'fleet', id: fleet.id, href: `/fleets?id=${encodeURIComponent(fleet.id)}` },
      });
    }
  }

  // 나머지 단일 세션
  for (const source of input.sessions) {
    if (consumed.has(source.snapshot.id)) continue;
    rows.push({
      kind: 'session',
      id: source.snapshot.id,
      href: `/sessions/${source.snapshot.id}`,
      // 사람이 붙인 이름이 있으면 그것이 제목이다(#864)
      title: source.snapshot.label?.trim() || source.lastRequest?.trim() || source.snapshot.projectName,
      projectName: source.snapshot.projectName,
      owner: source.snapshot.owner,
      snapshot: source.snapshot,
      recent: source.recent,
      updatedAt: source.updatedAt,
      backend: sessionBackend(source.snapshot),
      ...(source.runningSince ? { runningSince: source.runningSince } : {}), ...(source.bootingSince ? { bootingSince: source.bootingSince } : {}),
      ...deskFactsOf(source),
    });
  }

  const items = rows.map((row) => evaluate(row, now)).sort(compareItems);
  return { items, totals: totalsOf(items) };
}

function deskFactsOf(source: SessionOverviewSource): Pick<AgentRow, 'terminal' | 'costUsd' | 'agents' | 'capabilities' | 'live' | 'tokenLimit' | 'gateRepeat' | 'changeSize' | 'branch' | 'pendingFiles'> {
  return {
    ...(source.live ? { live: source.live } : {}),
    ...(source.terminal ? { terminal: source.terminal } : {}),
    ...(source.costUsd !== undefined ? { costUsd: source.costUsd } : {}),
    ...(source.agents ? { agents: source.agents } : {}),
    ...(source.capabilities ? { capabilities: source.capabilities } : {}),
    ...(source.tokenLimit ? { tokenLimit: source.tokenLimit } : {}),
    ...(source.gateRepeat ? { gateRepeat: source.gateRepeat } : {}),
    ...(source.changeSize ? { changeSize: source.changeSize } : {}),
    ...(source.branch ? { branch: source.branch } : {}),
    ...(source.pendingFiles !== undefined ? { pendingFiles: source.pendingFiles } : {}),
  };
}

function planGroup(id: string): AgentGroup {
  return { kind: 'plan', id, href: `/task-plans?id=${encodeURIComponent(id)}` };
}

/** 라우트가 쓰는 수집기. 기존 목록 함수가 돌려주는 것만 모은다(권한 규칙을 새로 만들지 않는다) */
export async function listAgentOverview(user: string): Promise<{ items: AgentItem[]; totals: AgentTotals }> {
  const pricing = tokenPricing(process.env);
  const sessions = withDeskFacts(await overviewSessions(), {
    terminal: (id) => {
      const presence = sessionTerminalPresence(id);
      const limitWait = limitWaitView(id);
      return presence && limitWait ? { ...presence, limitWait } : presence;
    },
    // 기록을 읽지 못한 세션(사라진 보관 기록 등)은 비용을 모르는 것으로 둔다. 목록 전체를 실패시키지 않는다
    costUsd: (id) => {
      try {
        return sessionCostUsd(sessionHistory(id), pricing);
      } catch {
        return undefined;
      }
    },
    agents: (id) => sessionTerminalAgents(id, pricing),
    capabilities: (id) => sessionCapabilities(id),
    live: (id) => sessionTerminalActivity(id),
    tokenLimit: (snapshot) => sessionTokenLimitView(snapshot),
    gateRepeat: (id) => sessionGateRepeat(id),
    changeSize: (id) => sessionChangeSize(id),
    branch: (id) => sessionBranch(id),
    pendingFiles: (id) => sessionPendingFiles(id),
  });
  return buildAgentOverview({ sessions, plans: listTaskPlans(user), fleets: listFleets(user) });
}

/**
 * 세션의 토큰 한도 사용 비율(#1427). 세션 한도는 스냅샷의 합계로, 사람 한도는 세션 주인의 사용량 파일로 센다(사용량 API를 더 부르지 않는다).
 * 사람 사용량 파일을 읽지 못하면 그 한도는 %를 싣지 않는다(모름). 한도 설정이 잘못돼 던지면 사람 한도는 싣지 않는다(막는 쪽이 따로 알린다)
 */
export function sessionTokenLimitView(snapshot: SessionSnapshot, at = new Date()): TokenLimitView | undefined {
  const session = snapshot.tokenLimit !== undefined ? tokenLimitView('session', snapshot.tokenLimit, totalTokens(snapshot.tokens)) : undefined;
  let user: TokenLimitView | undefined;
  try {
    const setting = userLimitSetting(snapshot.owner);
    if (setting && snapshot.owner) {
      let used: number | undefined;
      try {
        used = userTokens(snapshot.owner, setting.window, at);
      } catch {
        used = undefined;
      }
      user = tokenLimitView('user', setting.limit, used);
    }
  } catch {
    user = undefined;
  }
  return pickTokenLimitView([session, user]);
}

/** 세션 기록의 실행별 추정 비용 합. 비용을 아는 실행이 하나도 없으면 없다 */
export function sessionCostUsd(events: readonly StudioEvent[], pricing: TokenPricing): number | undefined {
  let total: number | undefined;
  for (const report of buildTokenReports(events, pricing)) {
    if (report.estimatedCostUsd !== undefined) total = (total ?? 0) + report.estimatedCostUsd;
  }
  return total;
}

/** 한 항목의 상태·개입 사유·활동을 판정한다 */
function evaluate(row: AgentRow, now: number): AgentItem {
  const state = stateOf(row);
  const attention = attentionOf(row);
  const reason = attention ? reasonOf(row, attention) : undefined;
  const tokens = row.tokens ?? row.snapshot?.tokens;
  const mergePreview = mergePreviewSummary(row.snapshot);
  const terminal = row.terminal ? terminalStatusOf(row.terminal, row.snapshot, now) : undefined;
  const permissionAt = terminal?.waiting === 'permission' ? row.snapshot?.terminalAttention?.at : undefined;
  const runningForMs = state === 'working' && row.runningSince ? Math.max(0, now - Date.parse(row.runningSince)) : undefined;
  return {
    kind: row.kind,
    id: row.id,
    title: truncateTitle(row.title),
    projectName: row.projectName,
    href: row.href,
    ...(row.owner ? { owner: row.owner } : {}),
    state,
    ...(attention ? { attention } : {}),
    ...(reason ? { reason } : {}),
    ...(row.backend ? { backend: row.backend } : {}),
    // 훅의 마지막 소식이 기록보다 늦으면 그것이 마지막 활동이다(#933). 읽기 도구·서브에이전트 훅은 기록에 남지 않는다.
    // 작업 중인 터미널 세션은 CLI의 소식(훅·모델 요청)만 센다(#955): 서버가 낸 정체 경고·샌드박스 이벤트도 기록 시각을 옮겨 "소식 없음"을 늦췄다
    lastActivityAt: state === 'working' && row.live?.lastAt ? row.live.lastAt : laterOf(row.updatedAt, row.live?.lastAt),
    ...(runningForMs !== undefined ? { runningForMs } : {}),
    ...(tokens ? { tokens } : {}),
    ...(state === 'working' ? { activity: activityOf(row.recent ?? []) } : {}),
    ...(row.group ? { group: row.group } : {}),
    ...(row.sessionMissing ? { sessionMissing: true } : {}),
    ...(terminal ? { terminal } : {}),
    ...(permissionAt ? { permissionAt } : {}),
    ...(row.snapshot ? { gate: gateStatusOf(row.snapshot, row.recent ?? []) } : {}),
    ...(row.costUsd !== undefined ? { costUsd: row.costUsd } : {}),
    // 메인 행의 상태는 이 항목의 실행 상태다. 장부는 실행 상태를 모른다
    ...agentsOf(row.agents, row.live?.subagents, state),
    ...(row.capabilities ? { capabilities: row.capabilities } : {}),
    ...(row.snapshot?.accountId ? { accountId: row.snapshot.accountId } : {}),
    // 다음 요청에 확인 선언 변경 허용이 켜져 있다(#916). desk가 카드와 세션 자세히에 보인다
    ...(row.snapshot?.allowCheckChangesNext ? { checkChangesArmed: true as const } : {}),
    // 터미널 CLI의 활동(#920). 서버가 훅에서 모은 그대로 싣는다
    ...(row.live?.now ? { now: row.live.now } : {}),
    ...(row.live?.todos ? { todos: row.live.todos } : {}),
    ...(row.live?.context ? { context: row.live.context } : {}),
    ...(row.live?.usage ? { usage: row.live.usage } : {}),
    ...(row.live?.lastMessage ? { lastMessage: row.live.lastMessage } : {}),
    ...(row.live?.workingSince ? { workingSince: row.live.workingSince } : {}),
    ...(state === 'booting' && row.bootingSince ? { bootingSince: row.bootingSince } : {}),
    ...(row.live?.turnDenied ? { turnDenied: row.live.turnDenied } : {}),
    ...(mergePreview ? { mergePreview } : {}),
    ...(row.live?.model ? { model: row.live.model } : {}),
    ...(row.live?.modelChange ? { modelChange: row.live.modelChange } : {}),
    ...(row.tokenLimit ? { tokenLimit: row.tokenLimit } : {}),
    ...(row.gateRepeat ? { gateRepeat: row.gateRepeat } : {}),
    ...(row.changeSize ? { changeSize: row.changeSize } : {}),
    ...(row.branch ? { branch: row.branch } : {}),
    ...(row.pendingFiles !== undefined ? { pendingFiles: row.pendingFiles } : {}),
  };
}

/** 두 ISO 시각 가운데 늦은 것. 둘째가 없거나 읽을 수 없으면 첫째 */
function laterOf(first: string, second: string | undefined): string {
  return second && Date.parse(second) > Date.parse(first) ? second : first;
}


const ZERO_USAGE: AgentUsage = { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 };

/**
 * 에이전트 내역(#843)에 훅으로 안 서브에이전트 인스턴스를 합친다(#920). desk 카드는 agents의 subagent 행을 읽는다.
 * Claude 텔레메트리는 종류 단위로만 토큰을 알려 주므로, 인스턴스를 아는 종류는 그 종류의 행을 인스턴스 행들로 바꾸고
 * 종류의 토큰·비용은 그 종류의 첫 인스턴스 행에 싣는다(행의 합은 그대로). 메인 행의 상태는 이 항목의 실행 상태다
 */
function agentsOf(ledger: readonly TerminalAgentRow[] | undefined, instances: readonly ActivitySubagent[] | undefined, state: AgentState): { agents?: AgentDetail[] } {
  const rows: AgentDetail[] = (ledger ?? []).map((agent) => (agent.kind === 'main' ? { ...agent, state: state === 'working' ? ('working' as const) : ('idle' as const) } : agent));
  if (!instances || instances.length === 0) return rows.length > 0 ? { agents: rows } : {};
  const byType = new Map<string, ActivitySubagent[]>();
  for (const instance of instances) byType.set(instance.type, [...(byType.get(instance.type) ?? []), instance]);
  const instanceRow = (instance: ActivitySubagent, carried?: TerminalAgentRow): AgentDetail => ({
    id: `claude:agent:${instance.id}`,
    name: instance.description ?? instance.type,
    kind: 'subagent',
    state: instance.state,
    type: instance.type,
    ...(instance.description ? { description: instance.description } : {}),
    ...(instance.tool ? { tool: instance.tool } : {}),
    ...(instance.startedAt ? { startedAt: instance.startedAt } : {}),
    ...(instance.lastAt ? { lastAt: instance.lastAt } : {}),
    ...(instance.result ? { result: instance.result } : {}),
    // 텔레메트리가 이 종류의 토큰을 알리기 전이거나 같은 종류의 둘째 이후 인스턴스면 이 행의 토큰은 모른다(0이 아니다, #942)
    tokens: carried?.tokens ?? ZERO_USAGE,
    ...(carried ? {} : { tokensUnknown: true }),
    ...(carried?.costUsd !== undefined ? { costUsd: carried.costUsd } : {}),
  });
  const merged: AgentDetail[] = [];
  for (const agent of rows) {
    const known = agent.id.startsWith('claude:') ? byType.get(agent.id.slice('claude:'.length)) : undefined;
    if (!known) {
      merged.push(agent);
      continue;
    }
    byType.delete(agent.id.slice('claude:'.length));
    known.forEach((instance, index) => merged.push(instanceRow(instance, index === 0 ? agent : undefined)));
  }
  // 아직 토큰을 받지 못한 종류의 인스턴스도 보인다(맡은 일을 알 수 있다)
  for (const list of byType.values()) for (const instance of list) merged.push(instanceRow(instance));
  return { agents: merged };
}

/** 이 프로세스에서 연 세션 터미널의 사정(session-terminal의 sessionTerminalPresence) */
export interface TerminalPresence {
  cliAlive: boolean;
  /** CLI가 스스로 뜨기를 기다리기 시작한 시각(ms, #966, #2047). CLI가 뜨면 없다 */
  startPendingSince?: number;
  /** 입력창에 되살리지 못한 "쓰다 만 글"(ADR-237) */
  draft?: string;
  /** 지금 터미널의 앞(전경) 프로세스(#1873). 시작 창으로 보일 때만 부른다. 백엔드가 주지 않으면 없다(모름) */
  foreground?: () => 'cli' | 'shell' | 'other' | 'unknown';
  /** 사용 한도를 기다리는 중이면 그 시각들(ADR-385) */
  limitWait?: LimitWaitView;
}

/** 내보낼 "쓰다 만 글": 제어 문자·방향 문자를 뺀다(desk가 화면 줄에 그대로 그리므로 서버도 거른다) */
function draftOf(text: string | undefined): string | undefined {
  const clean = text ? cleanDraftText(text) : '';
  return clean.trim() === '' ? undefined : clean;
}

/** CLI가 떠 있고 사람을 기다리면 그 까닭과 문구(#920). 모르는 알림 종류는 기다림으로 보지 않는다 */
export function terminalStatusOf(terminal: TerminalPresence, snapshot: SessionSnapshot | undefined, now: number = Date.now()): AgentTerminalStatus {
  // 첫 요청을 넘겼거나 레인이 열었는데 CLI가 뜨지 않았다(#966, #2047): 시작하며 묻는 창(폴더 신뢰 등)에서 사람을 기다린다. 막 연 터미널은 CLI가 뜨는 중이다.
  // 시작 창 키 보내기(writeStartScreenKeys)와 같은 판정을 쓴다(#1873). 여기는 표시일 뿐이다(막지도 열지도 않는다).
  // CLI가 시작 창에서 끝나면 시작 훅이 오지 않아 판정은 시작 창으로 남는다: 앞 프로세스가 셸이라고 **확인되면** CLI가 떠 있지 않다고만 알린다.
  // 모르면(읽지 못함·다른 프로그램·백엔드가 주지 않음·던짐) 끝났다고 단정하지 않고 시작 창 알림을 그대로 둔다
  if (startScreenShown(terminal, now)) {
    return { cli: 'down', waiting: 'input', message: START_PENDING_MESSAGE, ...(draftOf(terminal.draft) ? { draft: draftOf(terminal.draft) } : {}) };
  }
  const attention = terminal.cliAlive ? snapshot?.terminalAttention : undefined;
  const waiting = attention ? WAITING_KIND[attention.kind] : undefined;
  const message = waiting && attention?.message ? oneLine(attention.message) : undefined;
  // 추정은 열린 실행(snapshot.running)과 떠 있는 CLI가 있고 사람의 창(권한·질문·입력)이 없을 때만 보인다. 닫힌 실행에 남은 표시는 내보내지 않는다
  const inferred = terminal.cliAlive && snapshot?.running === true && snapshot.terminalInferred && (!waiting || waiting === 'idle') ? snapshot.terminalInferred.kind : undefined;
  const limitWait = terminal.cliAlive && snapshot?.running === true ? terminal.limitWait : undefined;
  return { cli: terminal.cliAlive ? 'up' : 'down', ...(waiting ? { waiting } : {}), ...(message ? { message } : {}), ...(inferred ? { inferred } : {}), ...(limitWait ? { limitWait } : {}), ...(draftOf(terminal.draft) ? { draft: draftOf(terminal.draft) } : {}) };
}

/**
 * 게이트 상태는 마지막 실행(마지막 run_started 뒤의 기록)만 본다 — 앞 실행의 판정을 새 실행에 들고 오지 않는다.
 * 그 실행의 마지막 검증 이벤트가 결과면 그 결과, 시작이고 실행이 아직 열려 있으면 verifying.
 * 검증 이벤트가 없으면(최근 기록에서 잘렸거나 결과 없이 끝남) 실행이 failed로 끝났을 때만 failed다.
 * 체크포인트는 게이트 통과 기록(Workflow-Passed)이 있는 것만 센다(세션 시작·검증 없이 남긴 체크포인트는 빼고)
 */
export function gateStatusOf(snapshot: SessionSnapshot, recent: readonly StudioEvent[]): AgentGateStatus {
  const checkpoints = snapshot.checkpoints.filter((checkpoint) => (checkpoint.passedStages?.length ?? 0) > 0).length;
  const startIndex = recent.findLastIndex((event) => event.type === 'run_started');
  const run = startIndex >= 0 ? recent.slice(startIndex + 1) : recent;
  const finished = run.findLast((event) => event.type === 'run_finished');
  let lastVerify: Extract<AgentEvent, { type: 'verify_start' | 'verify_result' }> | undefined;
  // verify_result는 서비스 재시작·준비 판정·계약까지의 결과다. 그 뒤 선언 검사·리뷰는 workflow_check로 따로 온다(#989).
  // 마지막 검증 시작 뒤(검증 없이 기록 검사만 돈 경우는 실행 전체)에 실패한 검사가 있으면 통과가 아니다
  let checkFailed = false;
  // moreChecks인 verify_result 뒤에는 선언 검사·리뷰가 더 돌고 gate_done으로 끝난다(#1155). 그 전에는 통과가 아니다.
  // moreChecks가 없는 기록(옛 기록, 서비스 확인 실패)은 verify_result가 곧 끝이다
  let gateOpen = false;
  let gateDoneOk: boolean | undefined;
  for (const event of run) {
    if (event.type !== 'agent') continue;
    if (event.event.type === 'verify_start' || event.event.type === 'verify_result') {
      if (event.event.type === 'verify_start') checkFailed = false;
      gateOpen = event.event.type === 'verify_result' && event.event.moreChecks === true;
      gateDoneOk = undefined;
      lastVerify = event.event;
    } else if (event.event.type === 'gate_done') {
      gateOpen = false;
      gateDoneOk = event.event.ok;
    } else if (event.event.type === 'workflow_check' && !event.event.check.ok) {
      checkFailed = true;
    }
  }
  const open = gateOpen && lastVerify?.type === 'verify_result' && lastVerify.report.ok;
  const state: AgentGateStatus['state'] =
    checkFailed && lastVerify?.type !== 'verify_start'
      ? 'failed'
      : open
        ? // 끝난 실행에 gate_done이 없으면(취소·오류) 통과를 모른다. 실패로 끝난 실행만 failed다
          !finished && snapshot.running
          ? 'verifying'
          : finished?.type === 'run_finished' && finished.status === 'failed'
            ? 'failed'
            : 'none'
        : lastVerify?.type === 'verify_result'
      ? lastVerify.report.ok && gateDoneOk !== false
        ? 'passed'
        : 'failed'
      : lastVerify?.type === 'verify_start' && !finished && snapshot.running
        ? 'verifying'
        : finished?.type === 'run_finished' && finished.status === 'failed'
          ? 'failed'
          : 'none';
  // 지난 단계 수는 이번 실행이 마지막 검증 뒤에 남긴 체크포인트의 것만 센다. 앞 체크포인트의 수를 가져오면 다른 내용의 통과가 된다(#1983)
  const verifiedAt = run.findLastIndex((event) => event.type === 'agent' && event.event === lastVerify);
  const made = state === 'passed' ? run.slice(verifiedAt + 1).findLast((event) => event.type === 'checkpoint') : undefined;
  const passed = made?.type === 'checkpoint' ? (made.checkpoint.passedStages?.length ?? 0) : 0;
  return { state, checkpoints, ...(passed > 0 ? { passedStages: passed } : {}) };
}

function stateOf(row: AgentRow): AgentState {
  const snapshot = row.snapshot;
  if (!snapshot) return row.fallbackState ?? 'stopped';
  if (snapshot.status === 'failed') return 'error';
  if (snapshot.status === 'starting') return 'booting';
  if (snapshot.status === 'stopped') return row.finishedLane ? 'done' : 'stopped';
  // 샌드박스를 아직 켜지 않은 세션(지연 기동)은 "대기(샌드박스 꺼짐)"로 보여 준다
  if (snapshot.status === 'idle') return 'dormant';
  return snapshot.running ? 'working' : 'idle';
}

/**
 * 개입 사유 하나를 고른다(우선순위: approval > gate_failed > needs_review > error > budget).
 * needs_review는 마지막 실행이 done이지만 에이전트가 요청과 확인의 어긋남을 알렸다는 뜻이다(#666).
 */
function attentionOf(row: AgentRow): AgentAttention | undefined {
  const snapshot = row.snapshot;
  const recent = row.recent ?? [];
  const finished = lastFinishedRun(recent);
  const candidates: AgentAttention[] = [];
  if (row.approval) candidates.push('approval');
  if (finished?.status === 'failed') candidates.push('gate_failed');
  if (finished?.status === 'done' && finished.mismatches?.length) candidates.push('needs_review');
  if (snapshot && (snapshot.status === 'failed' || snapshot.error)) candidates.push('error');
  if (!snapshot && row.fallbackAttention) candidates.push(row.fallbackAttention);
  if (finished?.status === 'cancelled' && cancelledByBudget(recent, finished.runId)) candidates.push('budget');
  return ATTENTION_PRIORITY.find((attention) => candidates.includes(attention));
}

/** 개입 사유를 설명하는 한 줄. 사유 이름(오류·검증 실패)만으로는 무엇을 할지 모르므로 원문의 첫 줄을 붙인다 */
function reasonOf(row: AgentRow, attention: AgentAttention): string | undefined {
  const snapshot = row.snapshot;
  if (!snapshot) return row.fallbackReason ? oneLine(row.fallbackReason) : undefined;
  if (attention === 'error' && snapshot.error) return oneLine(snapshot.error);
  if (attention === 'gate_failed') {
    const event = (row.recent ?? []).findLast((candidate) => candidate.type === 'run_finished');
    if (event?.type === 'run_finished' && event.summary) return oneLine(event.summary);
  }
  if (attention === 'needs_review') {
    const mismatch = lastFinishedRun(row.recent ?? [])?.mismatches?.[0];
    if (mismatch) return oneLine(mismatchLine(mismatch));
  }
  return undefined;
}

/** 색 코드를 지우고 비어 있지 않은 첫 줄만 남겨 REASON_CHARS로 자른다 */
function oneLine(text: string): string | undefined {
  const line = stripAnsi(text)
    .split('\n')
    .map((candidate) => candidate.replace(/\s+/g, ' ').trim())
    .find(Boolean);
  if (!line) return undefined;
  return line.length > REASON_CHARS ? `${line.slice(0, REASON_CHARS).trimEnd()}…` : line;
}

function lastFinishedRun(recent: readonly StudioEvent[]): { runId: string; status: string; mismatches?: RequestMismatch[] } | undefined {
  const event = recent.findLast((candidate) => candidate.type === 'run_finished');
  return event?.type === 'run_finished' ? { runId: event.runId, status: event.status, ...(event.mismatches ? { mismatches: event.mismatches } : {}) } : undefined;
}

function cancelledByBudget(recent: readonly StudioEvent[], runId: string): boolean {
  return recent.some((event) => event.type === 'run_cancelling' && event.runId === runId && event.reason === 'budget');
}

/** 실행 중일 때 마지막 에이전트 이벤트를 한 줄로. 없으면 "모델 응답 대기" */
export function activityOf(recent: readonly StudioEvent[]): string {
  for (let index = recent.length - 1; index >= 0; index -= 1) {
    const event = recent[index]!;
    if (event.type !== 'agent') continue;
    const described = describeActivity(event.event);
    if (described) return described;
  }
  return '모델 응답 대기';
}

const STAGE_LABEL: Record<string, string> = {
  plan: '계획',
  implement: '구현',
  run: '실행',
  browser_check: '화면 확인',
  contract_check: '계약 확인',
  test: '테스트',
  concurrency_check: '동시 요청 확인',
  load_check: '부하 확인',
  review: '리뷰',
  checkpoint: '체크포인트',
};

/** 에이전트 이벤트를 활동 한 줄로. 설명할 것이 없으면 undefined */
function describeActivity(event: Exclude<AgentEvent, { type: 'tokens' }>): string | undefined {
  switch (event.type) {
    case 'tool_call':
      return `도구 ${event.name}`;
    case 'stage':
      return `단계: ${STAGE_LABEL[event.stage] ?? event.stage}`;
    case 'workflow_check':
      return `게이트: ${event.check.name}`;
    case 'verify_start':
      return `검증 준비: 파일 ${event.files.length}개`;
    case 'gate_done':
      return event.ok ? '검증 게이트 통과' : '검증 게이트 실패';
    case 'verify_result':
      // 서비스·계약까지의 결과다. 선언 검사는 뒤에 따로 돈다(#989)
      return event.report.ok ? '서비스 확인 통과' : '검증 실패';
    case 'policy':
      return event.decision === 'deny' ? `정책 차단: ${event.tool}` : undefined;
    case 'route':
      return '모델 선택';
    case 'text':
      return '모델 응답';
    default:
      return undefined;
  }
}

function laneState(status: TaskPlanView['lanes'][number]['status']): AgentState {
  if (status === 'running') return 'working';
  if (status === 'booting') return 'booting';
  if (status === 'failed') return 'error';
  if (status === 'done') return 'done';
  return 'stopped';
}

function laneAttention(lane: TaskPlanView['lanes'][number]): AgentAttention | undefined {
  if (lane.status === 'failed') return lane.error?.includes('게이트') || lane.error?.includes('검증') ? 'gate_failed' : 'error';
  // 작업 하나라도 요청과 확인의 어긋남을 알렸으면 끝난 레인도 확인이 필요하다(#666)
  if (lane.tasks.some((task) => task.mismatches?.length)) return 'needs_review';
  return undefined;
}

function fleetMemberState(status: FleetView['members'][number]['status']): AgentState {
  if (status === 'running') return 'working';
  if (status === 'booting') return 'booting';
  if (status === 'failed' || status === 'error') return 'error';
  return 'stopped';
}

function fleetMemberAttention(status: FleetView['members'][number]['status']): AgentAttention | undefined {
  if (status === 'failed') return 'gate_failed';
  if (status === 'error') return 'error';
  return undefined;
}

/** 개입 필요 먼저, 그다음 작업 중, 그다음 최근 활동 순 */
function compareItems(a: AgentItem, b: AgentItem): number {
  const rank = (item: AgentItem) => (item.attention ? 0 : item.state === 'working' ? 1 : 2);
  return rank(a) - rank(b) || b.lastActivityAt.localeCompare(a.lastActivityAt);
}

function totalsOf(items: readonly AgentItem[]): AgentTotals {
  const tokens = emptyUsage();
  let attention = 0;
  let working = 0;
  for (const item of items) {
    if (item.attention) attention += 1;
    if (item.state === 'working') working += 1;
    if (!item.tokens) continue;
    tokens.inputTokens += item.tokens.inputTokens;
    tokens.outputTokens += item.tokens.outputTokens;
    tokens.cacheReadTokens += item.tokens.cacheReadTokens;
    tokens.cacheWriteTokens += item.tokens.cacheWriteTokens;
  }
  return { total: items.length, attention, working, tokens };
}

function truncateTitle(title: string): string {
  const trimmed = title.trim();
  return trimmed.length > TITLE_CHARS ? `${trimmed.slice(0, TITLE_CHARS)}…` : trimmed;
}
