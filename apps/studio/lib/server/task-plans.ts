import { randomBytes, randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, unlinkSync } from 'node:fs';
import { homedir } from 'node:os';
import path from 'node:path';
import {
  addSubIssue,
  Board,
  canCreatePullRequest,
  CheckpointStore,
  createIssue,
  DEFAULT_MAX_ATTEMPTS,
  extractRequirementMentions,
  failureNotesFromEvents,
  isInScope,
  loadPlanFile,
  parseRemote,
  planAskFromClient,
  planLanes,
  planLimitsFromEnv,
  PlanBackendSchema,
  boardMcpToolSpecs,
  externalBoardAccess,
  readProjectFileSync,
  requestLaneContracts,
  requestTaskPlan,
  runTaskGraph,
  TaskPlanError,
  tokenMatches,
  type PlanLimits,
  type BoardAccess,
  type Effort,
  type Note,
  type PlanAsk,
  type PlanBackend,
  type PlanFileLoad,
  type RemoteLocation,
  type TaskLane,
  type Topology,
  type VerifyMode,
} from '@jangseung/agent';
import { claudeCodeAsk } from './claude-code-ask';
import { assertDesignApprovedForRequest } from './design-pipeline';
import type { Checkpoint } from '@jangseung/agent';
import type { LoadedProject } from '@jangseung/spec';
import { Redactor, resolveSecrets } from '@jangseung/sandbox';
import type { WorkflowPageCheck } from '@jangseung/spec';
import type { SessionMode, StudioEvent } from '@/lib/studio-events';
import { summarizeTaskPlan } from '@/lib/task-plan-metrics';
import {
  planModelAlias,
  type TaskPlanBoardTokenView,
  type TaskPlanBoardView,
  type TaskPlanCheckpointView,
  type TaskPlanContractsView,
  type TaskPlanIntegrationView,
  type TaskPlanIssueRef,
  type TaskPlanIssuesView,
  type TaskPlanLaneView,
  type TaskPlanNoteView,
  type TaskPlanStatus,
  type TaskPlanStepStatus,
  type TaskPlanStrategy,
  type TaskPlanTaskView,
  type TaskPlanView,
} from '@/lib/task-plan-types';
import { StudioError } from './errors';
import { clientForModel, listModelOptions, modelById } from './model-registry';
import { findProject } from './projects';
import { cachedRepositoryToken, localFolderAllowed } from './repo-token';
import { allowedBackends, applyServerChanges, seedServerChanges, commitPendingWorkingCopyDocs, createSession, getSnapshot, resolveSessionBackend, sessionTerminalAllowed, setTerminalBoard, stopAndDeleteSession, stopSession, subscribe } from './sessions';
import { isTerminalRunnableBackend, sessionTerminalMode } from './session-terminal';
import { terminalClosedMessage } from './terminal-allowed';
import { createStartGate, FIRST_CANCELLED_NOTE, WAIT_FIRST_RESPONSE_NOTE, type StartGate } from './staggered-start';
import { runTerminalTask, terminalLaneDriver } from './terminal-lane';
import { cardsToPlan, type TaskCardDone } from './task-cards';
import { changedContracts, type PlanTaskChecks } from './plan-task-checks';
import { findAiAccount } from './ai-accounts';
import { pickCachePath } from '@jangseung/spec/data-dirs';
import { readEnv } from '@jangseung/spec/env';
import { writeDurableSync } from '@jangseung/spec/durable-write';

/**
 * 한 요청을 작업 계획으로 나눠 실행한다.
 *  1. 모델이 작업·쓰기 범위·의존 관계를 JSON으로 제안하고 planLanes가 검증한다 (틀리면 실행하지 않는다)
 *  2. 검증을 통과한 계획은 사람이 승인할 때까지 멈춘다. 승인 없이는 어떤 레인 세션도 만들지 않는다
 *  3. 의존 관계로 이어진 작업은 한 세션(레인)에서 차례로, 독립 레인은 서로 다른 세션에서 동시에 돌린다
 *     작업마다 쓰기 범위를 실행기 정책으로 걸어 레인끼리 변경이 겹치지 않게 한다
 *  4. 모든 레인이 게이트를 통과하면 새 세션에서 레인들의 최종 파일을 같은 루프·게이트로 다시 적용해 합친 결과를 검증한다
 * 자동 병합·푸시·배포는 하지 않는다. 통합 세션의 체크포인트를 사람이 검토하고 기존 PR 흐름으로 넘긴다
 */
const MAX_REQUEST = 20_000;
const BOOT_TIMEOUT_MS = 20 * 60_000;
/** 통합 세션에 다시 쓸 파일 하나의 상한. 생성물이나 바이너리가 레인 결과에 섞였을 때 통합을 멈춘다 */
const MAX_INTEGRATION_FILE_BYTES = 256 * 1024;

/**
 * 계획·게시판·가림기 상태. 개발 서버에서 페이지와 API 라우트가 이 모듈을 따로 불러오거나 HMR로 다시 읽어도 같은 상태를 보도록
 * 전역에 둔다(sessions.ts와 같은 이유). 따로 두면 페이지 쪽이 디스크에서 다시 읽어 진행 중인 계획을 "재시작으로 멈춤"(중단됨)으로 잘못 보였다
 */
/** 계획 밖 에이전트에 내준 게시판 토큰 하나(서버 메모리에만 둔다. 미리보기 토큰과 같은 규칙 — 평문, 재시작하면 사라진다) */
interface BoardIdentityToken {
  id: string;
  token: string;
  lane: string;
  group?: string;
  createdAt: string;
  revokedAt?: string;
}

interface TaskPlanStore {
  plans: Map<string, TaskPlanView>;
  boards: Map<string, Board>;
  /** 계획 id → 그 게시판에 내준 외부 토큰들. boards와 같은 이유로 서버 메모리에만 있다 */
  boardTokens: Map<string, BoardIdentityToken[]>;
  redactors: Map<string, Redactor>;
  integrationPageChecks: Map<string, readonly WorkflowPageCheck[]>;
  /** 시작 전 승인을 기다리는 명세 작업(`계획 id/작업 id`) → 답을 받는 함수. 재시작하면 사라지고 계획은 이어서 돌릴 수 있게 멈춘다 */
  approvals: Map<string, (answer: { approve: boolean; reason?: string }) => void>;
  loaded: boolean;
}
const globalPlans = globalThis as typeof globalThis & { __bStudioTaskPlans?: TaskPlanStore };
const planStore: TaskPlanStore = (globalPlans.__bStudioTaskPlans ??= {
  plans: new Map(),
  boards: new Map(),
  boardTokens: new Map(),
  redactors: new Map(),
  integrationPageChecks: new Map(),
  approvals: new Map(),
  loaded: false,
});

const plans = planStore.plans;
/** 계획별 조율 게시판. 서버 메모리에만 있고, 재시작하면 사라진다(그때는 조율 없이 이어서 한다) */
const boards = planStore.boards;
const boardTokens = planStore.boardTokens;
/**
 * S3에서 모델이 게시판에 쓴 본문·refs를 게시 전에 가리는 가림기. 조율 모듈(coordination/)이 아니라
 * 실행기에서 만든다 — 게시판은 샌드박스·시크릿을 모르고, 값은 여기서만 다룬다.
 */
const redactors = planStore.redactors;
/** S7 조정자 중계가 실행 시점에 계획 모델을 부르기 위해 createTaskPlan의 project를 보관한다(게시판과 같은 수명) */
const planProjects = new Map<string, LoadedProject>();
/**
 * 계획별 통합 게이트 전용 pageChecks(S 서버 안에서만 넘긴다). 레인 게이트는 그대로 두고 통합 세션에만 덧붙인다.
 * 게시판처럼 서버 메모리에만 있고 재시작하면 사라진다(그때는 통합을 다시 시도해도 확인 없이 돈다)
 */
const integrationPageChecks = planStore.integrationPageChecks;

/**
 * 조율 전략 S2~S5. presetPlan과 같은 규칙으로 서버 안에서만 넘긴다(HTTP 라우트는 받지 않는다).
 * 이 필드가 없으면 지금 동작(공유 없음)과 한 글자도 다르지 않다.
 *  - S2 계약 먼저: 계획의 인터페이스 계약을 레인 시작 전에 플랫폼이 게시. 레인은 읽기만
 *  - S3 게시판: 레인이 contract·fact를 쓰고 읽음. topology로 읽기 범위를 제한
 *  - S4 통합 후 수리: 공유 없음. 통합 게이트 실패 시 통합 세션에 모델 수리 요청 한 번
 *  - S5 실패 서명만: 작업마다 플랫폼이 검증 실패 서명을 게시. 레인은 읽기만(모델 쓰기 끔)
 */
export interface CoordinationInput {
  strategy: TaskPlanStrategy;
  /** 읽기 범위 topology. S3에서만 의미가 있고 기본 mesh */
  topology?: Topology;
  /** S2: 레인 시작 전에 플랫폼이 게시할 인터페이스 계약 */
  contracts?: Array<{ body: string; refs: string[] }>;
}

/**
 * 이 서버의 계획 상한. 시작할 때 설정에서 한 번 읽는다(JANGSEUNG_MAX_LANES·JANGSEUNG_MAX_PLAN_TASKS).
 * 잘못된 값은 기본값(3·6)으로 돌리고 경고를 남긴다 — 화면도 이 값을 보여 준다.
 */
export const PLAN_LIMITS: PlanLimits = planLimitsFromEnv();

/**
 * 모델에게 계획을 받을 수 있는 모드. 유료 API(api)와 이 PC에 로그인한 Claude Code 구독(claude-code)뿐이다.
 * codex·commandcode·opencode·demo는 아직 계획 호출 경로가 없다(고정 계획만 쓴다) — 나중 작업이다.
 */
export const PLANNER_MODES = ['api', 'claude-code'] as const;

/** 로컬 Claude Code 계획 호출에 쓸 모델. 없으면 로그인 계정의 기본 모델을 쓴다 */
function claudeCodePlanModel(): string | undefined {
  return readEnv(process.env, 'JANGSEUNG_CLAUDE_CODE_MODEL')?.trim() || undefined;
}

/** 로컬 CLI로 만든 계획의 기록용 모델 id 접두어. 벤치의 `local-cli:` 규칙과 같다 */
const LOCAL_CLI_MODEL_PREFIX = 'local-cli:';

/** 이 계획을 만든 모델의 기록용 id. 모델 레지스트리 id가 아니라 이 PC의 CLI 모델 이름이다 */
function claudeCodePlanModelId(): string {
  return `${LOCAL_CLI_MODEL_PREFIX}${claudeCodePlanModel() ?? 'default'}`;
}

/** 이 백엔드에서 실제로 고를 수 있는 노력 단계 네 가지만 받는다. 그 밖의 값(빈 문자열 포함)은 조용히 버린다 */
function asEffort(value: string | undefined): Effort | undefined {
  return value === 'low' || value === 'medium' || value === 'high' || value === 'max' ? value : undefined;
}

/**
 * 계획·계약을 부르는 방법. 기록된 모델 id가 `local-cli:`면 그 CLI로 **도구 없이 한 번** 부르고,
 * 아니면 모델 레지스트리 클라이언트로 부른다. 다시 시작한 계획(resume)도 같은 규칙을 탄다.
 * 세션에서 이어받은 노력(추론 강도) 단계가 있으면(plan.effort) 두 경로 모두 그대로 실어 보낸다.
 */
function plannerAskFor(plan: TaskPlanView, project: LoadedProject): PlanAsk {
  if (plan.modelId.startsWith(LOCAL_CLI_MODEL_PREFIX)) {
    const model = plan.modelId.slice(LOCAL_CLI_MODEL_PREFIX.length);
    return claudeCodeAsk({ cwd: project.root, ...(model && model !== 'default' ? { model } : {}), ...(plan.effort ? { effort: plan.effort } : {}) });
  }
  return planAskFromClient(clientForModel(modelById(plan.modelId), plan.effort));
}

export async function createTaskPlan(input: {
  projectId: string;
  /**
   * 계획 전체를 나타내는 요청 글. 카드 계획(cards)에서는 없거나 비어도 된다 — 그때는 카드 제목들로 만든 글을 쓴다.
   * 그 밖의 계획(모델·고정)에서는 필수다
   */
  request?: string;
  /**
   * API 모드는 모델 레지스트리 id. 로컬 Claude Code 모드는 보통 쓰지 않지만(모델은 그 CLI가 정한다),
   * 세션에서 이어받은 값(별칭 `sonnet`·`opus`·`haiku`·`fable`, 빈 문자열 = 계정 기본)을 명시적으로 넘길 수 있다
   * (나눠서 병렬 제안 수락 경로, ADR-068). 넘기면 그 값을 그대로 기록·레인·통합 세션에 쓴다
   */
  modelId?: string;
  /** 세션에서 이어받은 노력(추론 강도) 단계. 이 백엔드·모델이 지원하지 않으면 조용히 무시한다 */
  effort?: string;
  owner: string;
  /**
   * 서버 안에서만 넘긴다(벤치마크·테스트). HTTP 라우트는 이 필드를 넘기지 않는다.
   * ADR-051에서 쓰기 범위를 서버 안에서만 넘긴 것과 같은 규칙이다.
   * 있으면 모델 레지스트리 확인을 건너뛰고 이 계획을 planLanes로 검증해 쓴다.
   */
  presetPlan?: unknown;
  /**
   * 사람이 쓴 작업 카드들(#B6a). HTTP 라우트가 받는다. 모델을 부르지 않고 카드를 레인으로 묶어,
   * 레인마다 세션 터미널에서 돌린다. 세션 터미널을 쓸 수 있을 때만 받는다(JANGSEUNG_EXPERIMENTAL=1, 개인 PC 모드).
   * presetPlan과 함께 줄 수 없다
   */
  cards?: unknown;
  /**
   * 프로젝트 폴더 안 작업 명세 파일의 상대 경로(#2047). 여기서 한 번 읽어 검사하고 그 내용을 계획에 붙잡는다.
   * 문제가 있으면 모두 적은 400으로 거절하고 아무것도 만들지 않는다. cards·presetPlan과 함께 줄 수 없다
   */
  planFile?: string;
  /** 명세 파일을 곧바로 시작하는가. 아니면 승인을 기다린다(작업대가 내용을 보여 준 뒤 시작한다) */
  start?: boolean;
  /** 서버 안에서만 넘긴다(벤치마크·테스트). 조율 전략 S2~S5와 topology·계약. HTTP 라우트는 이 필드를 넘기지 않는다 */
  coordination?: CoordinationInput;
  /**
   * 서버 안에서만 넘긴다(벤치마크·테스트). 통합 게이트에만 덧붙일 pageChecks. HTTP 라우트는 이 필드를 넘기지 않는다.
   * presetPlan·coordination과 같은 규칙이다. 레인 게이트는 그대로 두고 통합 세션에만 더한다
   */
  integrationChecks?: { pageChecks?: WorkflowPageCheck[] };
  /**
   * 서버 안에서만 넘긴다(벤치마크·테스트). 'light'면 레인 실행과 통합 실행(S4 수리 포함)에 가볍게 확인을 넘긴다.
   * HTTP 라우트는 이 필드를 넘기지 않는다(presetPlan·coordination과 같은 규칙). 없으면 full
   */
  verify?: VerifyMode;
  /**
   * 세션의 "나눠서 병렬로 하기"(ADR-068)로 이 계획을 만들 때, 그 세션 id. presetPlan 등과 달리 HTTP 라우트도
   * 받는다(대화의 넘기기 화면이 보낸다) — 같은 프로젝트·소유자의 세션인지 여기서 확인한다. 있으면 레인·통합
   * 세션이 프로젝트 원본이 아니라 이 세션의 최신 체크포인트에서 시작한다(ADR-096).
   */
  sourceSessionId?: string;
  /**
   * 레인을 돌리는 방식. 레인마다 세션 터미널을 열어 그 안의 CLI에 요청을 붙여 넣는 terminal 하나뿐이고, 없으면 terminal이다(ADR-221).
   * 'chat'(채팅식 실행)과 모르는 값은 세션도 계획도 만들기 전에 400으로 거절한다. HTTP 라우트도 받는다
   */
  runner?: string;
}): Promise<TaskPlanView> {
  const mode = readEnv(process.env, 'JANGSEUNG_MODE')?.trim() || 'api';
  const preset = input.presetPlan;
  const cards = input.cards;
  if (cards !== undefined && preset !== undefined) throw new StudioError(400, '작업 카드(cards)와 고정 계획(presetPlan)을 함께 넘길 수 없습니다');
  if (input.planFile !== undefined && (cards !== undefined || preset !== undefined)) throw new StudioError(400, '명세 파일(planFile)은 작업 카드나 고정 계획과 함께 넘길 수 없습니다');
  // 사람이 쓴 계획(카드, 명세 파일)은 모델을 부르지 않는다
  const written = cards !== undefined || input.planFile !== undefined;
  if (input.runner === 'chat') throw new StudioError(400, '채팅식 작업 분해는 더 이상 지원하지 않습니다. 레인은 세션 터미널에서 돌립니다(runner를 빼거나 terminal로 보내세요)');
  if (input.runner !== undefined && input.runner !== 'terminal') throw new StudioError(400, 'runner는 terminal이어야 합니다');
  // 사람이 쓴 계획은 모델을 부르지 않으므로 JANGSEUNG_MODE 검사(PLANNER_MODES)를 하지 않는다. 세션 터미널 확인은 아래에서 한다
  if (!written) {
    if (preset === undefined) {
      // 모델이 만드는 계획은 모델을 부를 수 있는 모드에서만 만든다(유료 API 또는 이 PC에 로그인한 Claude Code 구독)
      if (!(PLANNER_MODES as readonly string[]).includes(mode)) {
        throw new StudioError(
          409,
          `모델이 만드는 작업 계획은 JANGSEUNG_MODE=${PLANNER_MODES.join(' 또는 ')}에서만 만들 수 있습니다 (지금 모드: ${mode}). 이 모드에서는 고정 계획만 쓸 수 있습니다`,
        );
      }
    } else if (mode !== 'api' && mode !== 'claude-code' && mode !== 'codex' && mode !== 'commandcode' && mode !== 'opencode') {
      // 고정 계획은 모델을 부르지 않으므로 claude-code·codex·commandcode·opencode 모드에서도 쓴다. demo는 지금처럼 거부한다
      throw new StudioError(409, '고정 계획은 JANGSEUNG_MODE=api, claude-code, codex, commandcode 또는 opencode에서만 사용할 수 있습니다');
    }
    // 카드가 아닌 계획의 거절은 모델을 부르거나 세션·계획을 만들기 전에 동기로 한다(조용히 빠뜨리지 않는다). 모드 검사 다음에 해서 모드의 안내가 먼저 나온다
    assertPlanTerminalRunnable(input);
  }
  const requestText = (input.request ?? '').trim();
  // 요청 글은 카드 계획이면 없어도 된다(카드 제목으로 만든다). 그 밖의 계획에서는 필수다
  if (!requestText && !written) throw new StudioError(400, '요청 내용을 입력하세요');
  if (requestText.length > MAX_REQUEST) throw new StudioError(400, `요청은 ${MAX_REQUEST.toLocaleString()}자까지 입력할 수 있습니다`);

  let modelId = input.modelId?.trim() ?? '';
  if (written) {
    // 사람이 쓴 계획은 모델을 부르지 않는다. 세션 터미널을 쓸 수 있을 때만 만들고, 기록용 모델 id는 'terminal'이다
    if (!sessionTerminalAllowed()) throw new StudioError(409, `${cards !== undefined ? '작업 카드는' : '명세 파일은'} 세션 터미널을 쓸 수 있을 때(개인 PC 모드, 컨테이너 방식이면 JANGSEUNG_EXPERIMENTAL=1도) 씁니다. ${terminalClosedMessage()}`);
    // 카드 계획도 통합이 서버가 쓰는 길 하나뿐이다. 그 길에 못 싣는 확인·조율·방식은 만들기 전에 거절한다
    assertIntegrationRunnable(input);
    modelId = 'terminal';
  } else if (preset === undefined) {
    if (mode === 'claude-code') {
      // 세션에서 이어받은 명시적 모델이 있으면(빈 문자열 = 이어받은 세션도 "기본"을 썼다는 뜻) 그 별칭을 그대로 쓴다.
      // 아예 넘기지 않았으면(세션 없이 이 화면에서 바로 만든 계획) 예전처럼 서버 환경 변수·계정 기본으로 돌아간다.
      // 모델 레지스트리는 확인하지 않고, 기록에는 그 CLI 모델 이름(local-cli:…)을 남긴다
      modelId = input.modelId !== undefined ? `${LOCAL_CLI_MODEL_PREFIX}${modelId || 'default'}` : claudeCodePlanModelId();
    } else {
      const model = listModelOptions().find((candidate) => candidate.id === modelId && candidate.enabled !== false);
      if (!model) throw new StudioError(400, `등록되지 않은 모델입니다: ${modelId}`);
      if (!model.configured) throw new StudioError(400, `${model.label}의 API 키 환경 변수가 설정되지 않았습니다`);
      if (!model.capabilities.includes('tools')) throw new StudioError(400, `${model.label}은 Coding Agent 도구 호출을 지원하지 않습니다`);
      modelId = model.id;
    }
  } else if (!modelId) {
    // 고정 계획에는 모델 호출이 없다. modelId는 기록용이라 비어 있으면 안 된다
    throw new StudioError(400, 'modelId가 필요합니다');
  }

  const project = await findProject(input.projectId);
  if (!project) throw new StudioError(404, '프로젝트를 찾을 수 없습니다');
  // 카드 → 계획. 형식이 틀리면 여기서 400으로 거절한다(모델을 부르지 않으므로 계획 단계 실패가 없다).
  // 완료 조건을 돌릴 서비스 목록은 이 프로젝트의 관리형 서비스 이름이다
  const cardData = cards === undefined ? undefined : cardsToPlan(cards, project.managed.map(([name]) => name));
  // 계획 검증(경로 형식·상한)도 응답 전에 동기로 돌린다(#B6a 수정 4). 그래야 잘못된 카드가 400으로 거절되고 계획이 저장되지 않는다
  if (cardData) {
    try {
      planLanes(cardData.plan, PLAN_LIMITS);
    } catch (error) {
      if (error instanceof TaskPlanError) throw new StudioError(400, error.message);
      throw error;
    }
  }
  const fileData = input.planFile === undefined ? undefined : readPlanFile(project, input.planFile);
  // 요청 글이 없으면(사람이 쓴 계획) 작업 제목들로 만든 한 줄을 계획의 요청으로 쓴다
  const request = requestText || (fileData ? titlesRequest(`명세 ${fileData.plan.id}`, fileData.plan.tasks) : titlesRequest('작업 카드', cardData!.plan.tasks));
  // 같은 프로젝트·소유자의 세션에서 넘긴 것인지 확인한다 — 다른 사람·다른 프로젝트의 세션에서 시작하지 못하게 막는다
  if (input.sourceSessionId !== undefined) {
    const source = getSnapshot(input.sourceSessionId);
    if (!source || source.projectId !== input.projectId || source.owner !== input.owner) {
      throw new StudioError(404, '넘긴 세션을 찾을 수 없습니다');
    }
    // 레인·통합이 이 세션의 최신 체크포인트에서 시작한다(ADR-096) — 그 시점에 아직 커밋하지 않은 문서 변경(저장
    // 실패 등으로 작업 복사본에만 남은 docs/)이 있으면 레인을 시작하기 전에 먼저 체크포인트로 남겨 이어받게 한다.
    // 실패해도(시크릿 오탐 등) 계획은 그대로 진행한다 — 안전망이지 필수 경로가 아니다
    await commitPendingWorkingCopyDocs(input.sourceSessionId, '문서: 작업을 나누기 전 남은 문서 변경을 정리한다').catch((error: unknown) => {
      console.error(`[b-studio] 세션 ${input.sourceSessionId}의 문서 체크포인트를 남기지 못했습니다`, error);
    });
    // 설계 파이프라인(ADR-100): 레인으로 나누는 것도 구현의 한 형태다. 요청이 언급한 요구사항을 다루는 설계가
    // 있는데 아직 승인되지 않았으면 레인을 만들기 전에 막는다(옵트인 — 그 요구사항을 다루는 설계가 없으면 통과)
    await assertDesignApprovedForRequest(input.sourceSessionId, request);
  }
  // S3만 모델이 게시판에 쓴다. 그 본문·refs는 계획 기록과 화면에 남으므로 게시 전에 프로젝트 시크릿 값을 가린다.
  // 가림은 조율 모듈이 아니라 실행기(여기)에서 한다. 샌드박스와 같은 값을 쓴다
  const redactor = input.coordination && ['S3', 'S6', 'S7'].includes(input.coordination.strategy)
    ? new Redactor(await resolveSecrets(project))
    : undefined;
  // 모르는 값은 조용히 버린다(이어받은 세션이 노력 단계를 지원하지 않는 백엔드였을 수도 있다) — 잘못된 값으로 계획 만들기를 막지 않는다
  const effort = asEffort(input.effort);

  ensureLoaded();
  if (fileData) {
    // 같은 명세를 두 번 돌리면 같은 일을 두 벌 한다. 실패한 계획은 이어서 돌리거나 새로 시작할 수 있다
    const active = [...plans.values()].find((other) => other.projectId === input.projectId && other.owner === input.owner && other.planFile?.path === fileData.path && ['planning', 'awaiting_approval', 'running', 'integrating'].includes(other.status));
    if (active) throw new StudioError(409, `이 명세 파일로 만든 계획이 이미 있습니다: ${active.id} (${active.status})`);
  }
  const plan: TaskPlanView = {
    id: randomUUID().slice(0, 8),
    owner: input.owner,
    projectId: input.projectId,
    request,
    modelId,
    ...(effort ? { effort } : {}),
    status: 'planning',
    createdAt: new Date().toISOString(),
    lanes: [],
    ...(preset === undefined ? {} : { preset: true as const }),
    // 사람이 쓴 작업 카드로 만든 계획. 레인은 세션 터미널에서 돈다
    ...(cardData !== undefined ? { source: 'cards' as const } : {}),
    // 저장소의 명세 파일로 만든 계획. 읽은 내용과 계약 파일의 checksum을 여기서 붙잡는다
    ...(fileData ? { source: 'file' as const, planFile: { id: fileData.plan.id, path: fileData.path, sha256: fileData.sha256, contracts: fileData.contracts } } : {}),
    // 레인은 늘 세션 터미널에서 돈다. 이 필드가 없는 기록은 채팅식이던 옛 계획이라 실행하지 않는다
    runner: 'terminal' as const,
    // 가볍게 확인은 레인·통합 실행에 그대로 넘긴다. 없으면(full) 지금과 한 글자도 다르지 않다
    ...(input.verify === 'light' ? { verify: 'light' as const } : {}),
    ...(input.sourceSessionId !== undefined ? { sourceSessionId: input.sourceSessionId } : {}),
  };
  plans.set(plan.id, plan);
  planProjects.set(plan.id, project);
  attachCoordination(plan, input.coordination, redactor);
  if (input.integrationChecks?.pageChecks?.length) integrationPageChecks.set(plan.id, input.integrationChecks.pageChecks);
  persist(plan);
  void execute(plan, preset, cardData, fileData && { ...fileData, start: input.start === true }).catch((error: unknown) => fail(plan, describe(error)));
  return clone(plan);
}

type PlanFileData = Extract<PlanFileLoad, { ok: true }> & { path: string; services: readonly string[] };

/** 명세 파일을 읽어 검사한다. 문제가 있으면 모두 적어 400으로 거절한다 */
function readPlanFile(project: LoadedProject, file: string): PlanFileData {
  const services = project.managed.map(([name]) => name);
  const relative = path.posix.normalize(file.trim().replaceAll('\\', '/'));
  const loaded = loadPlanFile(project.root, relative, { limits: PLAN_LIMITS, services });
  const problems = loaded.ok ? [] : [...loaded.problems];
  if (loaded.ok) {
    const serverDefault = resolveSessionBackend(undefined);
    const allowed = allowedBackends();
    for (const task of loaded.plan.tasks) {
      const backend = task.backend ?? serverDefault;
      if (!allowed.has(backend) || !isTerminalRunnableBackend(backend)) problems.push(`tasks ${task.id}: 이 서버의 세션 터미널에서 띄울 수 없는 AI입니다: ${backend}${task.backend ? '' : '(서버 기본). backend를 적으세요'}`);
    }
  }
  if (!loaded.ok || problems.length > 0) {
    throw new StudioError(400, `명세 파일에 문제가 ${problems.length}개 있어 시작하지 않았습니다(${relative})\n${problems.map((problem) => `- ${problem}`).join('\n')}`);
  }
  return { ...loaded, path: relative, services };
}

/**
 * 카드가 아닌 계획을 터미널에서 돌려도 되는지 만들기 전에 본다(거절하는 쪽: 허용 목록이라 모르는 입력은 거절한다).
 * 터미널 레인은 아직 가벼운 확인·통합 페이지 확인·노력 단계를 CLI에 넘기지 못하고, 조율은 게시판 도구를 붙일 수 있는 S2·S3·S5만 받는다 —
 * 조용히 빠뜨리면 사람이 건 조건이 안 걸린 채 통과하므로 입력이 오면 거절한다.
 * 레인을 띄울 백엔드는 모델 계획이면 서버 기본(레인 작업의 backend는 버려진다), 고정 계획이면 레인이 고른 값(없으면 서버 기본)이다
 */
function assertPlanTerminalRunnable(input: { presetPlan?: unknown; coordination?: CoordinationInput; verify?: VerifyMode; integrationChecks?: { pageChecks?: WorkflowPageCheck[] }; effort?: string }): void {
  if (!sessionTerminalAllowed()) throw new StudioError(409, `터미널 방식 작업 분해는 세션 터미널을 쓸 수 있을 때(개인 PC 모드, 컨테이너 방식이면 JANGSEUNG_EXPERIMENTAL=1도) 씁니다. ${terminalClosedMessage()}`);
  // 허용 목록(모르는 전략도 거절). S2·S3·S5·S7은 게시판 도구를 레인 터미널에 붙이고(S7의 중계는 레인 실행기와 무관), S4는 통합 세션 터미널에 수리를 보낸다.
  // S6은 트레이스가 모델 글·도구 결과·턴 경계로 만들어지는데 터미널 훅에는 도구 호출뿐이라, 줄인 트레이스로 돌리면 벤치 비교가 달라져 받지 않는다
  const strategy = input.coordination?.strategy;
  if (input.coordination && !(strategy === 'S2' || strategy === 'S3' || strategy === 'S4' || strategy === 'S5' || strategy === 'S7')) {
    throw new StudioError(400, `터미널 레인은 아직 조율 전략 ${String(strategy)}과(와) 함께 쓸 수 없습니다(S2·S3·S4·S5·S7만 받습니다)`);
  }
  if (input.verify === 'light') throw new StudioError(400, '터미널 레인은 아직 가볍게 확인(verify: light)을 받지 못합니다');
  if (asEffort(input.effort)) throw new StudioError(400, '터미널 레인은 아직 노력 단계(effort)를 CLI에 넘기지 못합니다');
  const serverDefault = resolveSessionBackend(undefined);
  const backends = new Set<string>();
  if (input.presetPlan === undefined) {
    backends.add(serverDefault);
  } else {
    // 고정 계획은 레인을 만들기 전에 검증해 레인마다 backend를 본다(카드와 같이 형식 오류는 TaskPlanError → 400)
    let lanes: TaskLane[];
    try {
      lanes = planLanes(input.presetPlan, PLAN_LIMITS);
    } catch (error) {
      if (error instanceof TaskPlanError) throw new StudioError(400, error.message);
      throw error;
    }
    for (const lane of lanes) for (const task of lane.tasks) backends.add(task.backend ?? serverDefault);
  }
  for (const backend of backends) {
    if (!isTerminalRunnableBackend(backend)) throw new StudioError(400, `아직 터미널에서 띄우지 못하는 백엔드입니다: ${backend}`);
  }
  assertIntegrationRunnable(input);
}

/**
 * 레인 결과를 합치는 통합은 서버가 파일을 쓰고 터미널 턴 끝과 같은 판정으로 닫는 길 하나뿐이다(ADR-224, 채팅식 통합은 없다).
 * 그 길에 실을 수 없는 입력은 만들기 전에 거절한다(거절하는 쪽: 모르는 입력은 거절한다). 가벼운 확인은 터미널 판정이 같은 뜻으로 받는지 모르고,
 * S4 수리는 모델 호출이 필요하며, 컨테이너 방식은 터미널 판정이 검사 동안 멈출 에이전트 컨테이너가 통합 세션에 없다
 */
function assertIntegrationRunnable(input: { verify?: VerifyMode }): void {
  const reason = integrationBlockReason(input.verify);
  if (reason) throw new StudioError(reason.status, reason.message);
}

/** 통합을 서버가 쓰는 길로 할 수 없는 까닭. 할 수 있으면 undefined. 새 계획의 만들기 검사와 옛 계획의 통합 재시도가 같은 판정을 쓴다 */
function integrationBlockReason(verify: VerifyMode | undefined): { status: number; message: string } | undefined {
  if (verify === 'light') return { status: 400, message: '가볍게 확인(verify: light)은 통합을 서버가 쓰는 길로 닫을 수 없어 받지 못합니다(채팅식 통합은 없습니다)' };
  if (sessionTerminalMode() === 'container') {
    return { status: 409, message: '컨테이너 방식 터미널에서는 레인 결과를 합치는 통합을 아직 지원하지 않아 작업 분해를 쓸 수 없습니다(이 컴퓨터 방식에서 쓰세요)' };
  }
  return undefined;
}

/**
 * 조율을 켠 계획에 게시판을 붙인다. S2·S5는 모델 쓰기를 끄고(레인은 읽기만), S3만 레인이 쓴다.
 * 게시판은 계획이 끝나면 함께 사라진다(저장하지 않는다). 상태는 plan.board로 복사해 기록에 남긴다.
 */
function attachCoordination(plan: TaskPlanView, input: CoordinationInput | undefined, redactor?: Redactor): void {
  if (!input) return;
  // S7은 레인끼리 직접 보지 못하는 것이 정의라 기본 topology가 star다
  const topology = input.topology ?? (input.strategy === 'S7' ? 'star' : 'mesh');
  // S6은 플랫폼이 턴마다 트레이스를 게시하고, S7은 조정자가 중계를 게시한다 — 기본 한도(메모 2KB·레인당 8개)로는 바로 막힌다
  const limits =
    input.strategy === 'S6'
      ? { noteBytes: 8192, writesPerLane: 64, readLimit: 100, readBytesPerLane: 262144 }
      : input.strategy === 'S7'
        ? { writesPerLane: 32, readLimit: 100, readBytesPerLane: 262144 }
        : undefined;
  const board = new Board({
    topology,
    hub: 'plan',
    ...(limits ? { limits } : {}),
    // S2·S5·S6은 레인 읽기 전용이다. 끄면 실행기가 post_note를 도구 목록에서 뺀다. S3와 S7은 레인이 쓴다
    modelWrites: input.strategy === 'S3' || input.strategy === 'S7',
    onChange: () => {
      syncBoard(plan, board);
      persist(plan);
    },
  });
  boards.set(plan.id, board);
  if (redactor) redactors.set(plan.id, redactor);
  plan.coordination = { strategy: input.strategy, topology };
  if (input.strategy === 'S2') {
    // 계약은 레인 시작 전에 플랫폼이 한 번 게시한다. 같은 본문은 게시판이 중복으로 걸러 준다
    for (const contract of input.contracts ?? []) {
      board.post({ kind: 'contract', body: contract.body, refs: contract.refs }, { lane: 'plan', by: 'platform' });
    }
  }
  syncBoard(plan, board);
}

/** 게시판 상태를 계획 기록용으로 복사한다. 메모 id는 화면에 쓰지 않아 뺀다 */
function syncBoard(plan: TaskPlanView, board: Board): void {
  const view: TaskPlanBoardView = { notes: board.snapshot().map(noteView), stats: board.stats() };
  plan.board = view;
}

function noteView(note: Note): TaskPlanNoteView {
  return {
    kind: note.kind,
    body: note.body,
    refs: note.refs,
    lane: note.author.lane,
    ...(note.author.task !== undefined ? { task: note.author.task } : {}),
    by: note.author.by,
    ...(note.group !== undefined ? { group: note.group } : {}),
    priority: note.priority,
    at: note.at,
  };
}

/** 토큰이 내줄 레인 이름. 영문·숫자로 시작하고 ASCII만 받는다 — 화면·MCP 설정 문구에 그대로 들어간다 */
const EXTERNAL_LANE_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
/** 끝난 계획에는 토큰을 새로 내주지 않는다. interrupted(재시작으로 멈춤)는 다시 이어질 수 있어 뺀다 */
const BOARD_TOKEN_BLOCKED_STATUSES = new Set<TaskPlanStatus>(['done', 'failed', 'rejected']);

function tokenSummary(entry: BoardIdentityToken): TaskPlanBoardTokenView {
  return { id: entry.id, lane: entry.lane, ...(entry.group !== undefined ? { group: entry.group } : {}), createdAt: entry.createdAt, ...(entry.revokedAt ? { revokedAt: entry.revokedAt } : {}) };
}

export interface BoardTokenMint {
  tokenId: string;
  /** 평문 토큰. 이 호출의 응답에서만 나온다 — 그 뒤로는 서버도 다시 보여주지 않는다 */
  token: string;
  lane: string;
  group?: string;
  plan: TaskPlanView;
}

/**
 * 이 계획의 게시판에 외부 에이전트(다른 Claude Code 세션·herdr·Codex CLI 등) 하나를 위한 토큰을 내준다.
 * 소유자만 부를 수 있다. 레인 이름은 이미 쓰는 실제 레인·허브 이름과 겹칠 수 없다 — 겹치면 같은 lane으로
 * Board에 섞여 쓰기 한도·topology 그룹 판단이 꼬인다.
 */
export function mintBoardToken(id: string, owner: string, input: { lane: string; group?: string }): BoardTokenMint {
  const plan = findPlan(id, owner);
  if (BOARD_TOKEN_BLOCKED_STATUSES.has(plan.status)) throw new StudioError(409, '끝난 계획에는 외부 에이전트를 새로 연결할 수 없습니다');
  const board = boards.get(id);
  if (!board) throw new StudioError(409, '이 계획에는 조율 게시판이 없습니다');
  const lane = input.lane.trim();
  if (!EXTERNAL_LANE_NAME.test(lane)) throw new StudioError(400, '레인 이름은 영문·숫자로 시작하는 64자 이내 ASCII(._- 허용)여야 합니다');
  if (lane === 'plan' || lane === 'hub' || plan.lanes.some((existing) => existing.id === lane)) {
    throw new StudioError(409, `"${lane}"은(는) 이미 이 계획이 쓰는 이름입니다. 다른 이름을 쓰세요`);
  }
  const group = input.group?.trim() || undefined;
  const list = boardTokens.get(id) ?? [];
  if (list.some((entry) => !entry.revokedAt && entry.lane === lane)) throw new StudioError(409, `"${lane}" 이름으로 이미 쓸 수 있는 토큰이 있습니다. 먼저 거두세요`);
  const entry: BoardIdentityToken = { id: randomUUID().slice(0, 8), token: randomBytes(24).toString('hex'), lane, ...(group ? { group } : {}), createdAt: new Date().toISOString() };
  list.push(entry);
  boardTokens.set(id, list);
  plan.externalAgents = [...(plan.externalAgents ?? []), tokenSummary(entry)];
  persist(plan);
  return { tokenId: entry.id, token: entry.token, lane: entry.lane, ...(entry.group !== undefined ? { group: entry.group } : {}), plan: clone(plan) };
}

/** 토큰 하나를 거둔다(소유자만). 거둔 토큰은 바로 그 순간부터 MCP 요청이 전부 401이 된다 */
export function revokeBoardToken(id: string, owner: string, tokenId: string): TaskPlanView {
  const plan = findPlan(id, owner);
  const entry = (boardTokens.get(id) ?? []).find((candidate) => candidate.id === tokenId);
  if (!entry) throw new StudioError(404, '토큰을 찾을 수 없습니다');
  entry.revokedAt ??= new Date().toISOString();
  plan.externalAgents = (plan.externalAgents ?? []).map((item) => (item.id === tokenId ? tokenSummary(entry) : item));
  persist(plan);
  return clone(plan);
}

/**
 * 계획이 끝나면(done·failed·rejected) 함께 부른다. 토큰은 저장하지 않으므로 메모리의 revokedAt만 찍으면
 * 그 뒤로는 resolveBoardToken이 전부 거부한다 — 디스크에 남는 건 요약(plan.externalAgents)뿐이다.
 */
function revokeAllBoardTokens(id: string): void {
  const list = boardTokens.get(id);
  if (!list || list.length === 0) return;
  const now = new Date().toISOString();
  for (const entry of list) entry.revokedAt ??= now;
  const plan = plans.get(id);
  if (plan?.externalAgents) plan.externalAgents = plan.externalAgents.map((item) => (item.revokedAt ? item : { ...item, revokedAt: now }));
}

/**
 * 게시판 MCP 라우트가 Authorization 헤더만으로 신원을 찾는다(로그인 쿠키가 아니다 — 토큰 자체가 그 신원의
 * 증명이다). 계획마다 토큰 수가 적어(보통 한 자리) 모두 훑어 시간이 달라지지 않게 비교해도 괜찮다.
 */
export function resolveBoardToken(id: string, authorization: string | null): { access: BoardAccess } | undefined {
  const board = boards.get(id);
  if (!board) return undefined;
  const list = boardTokens.get(id) ?? [];
  const match = list.find((entry) => !entry.revokedAt && tokenMatches(authorization ?? undefined, entry.token));
  if (!match) return undefined;
  const redactor = redactors.get(id);
  const redact = (text: string) => (redactor ? redactor.redact(text) : text);
  const base = externalBoardAccess(board, { lane: match.lane, ...(match.group !== undefined ? { group: match.group } : {}) }, redact);
  return {
    access: {
      ...base,
      // 읽기도 통계·화면에 남도록 스냅샷을 갱신한다(laneBoard의 read와 같은 이유, 이슈 #393 참고)
      read: (options) => {
        const result = base.read(options);
        const plan = plans.get(id);
        if (plan) {
          syncBoard(plan, board);
          persist(plan);
        }
        return result;
      },
    },
  };
}

export function listTaskPlans(owner: string): TaskPlanView[] {
  ensureLoaded();
  return [...plans.values()]
    .filter((plan) => plan.owner === owner)
    .sort((a, b) => b.createdAt.localeCompare(a.createdAt))
    .slice(0, 30)
    .map(clone);
}

export function getTaskPlan(id: string, owner: string): TaskPlanView {
  return clone(findPlan(id, owner));
}

/** 계획을 찾아 소유자를 확인한다. 승인·거부도 같은 규칙을 쓴다 */
function findPlan(id: string, owner: string): TaskPlanView {
  ensureLoaded();
  const plan = plans.get(id);
  if (!plan) throw new StudioError(404, '작업 계획을 찾을 수 없습니다');
  if (plan.owner !== owner) throw new StudioError(403, '이 작업 계획을 볼 수 없습니다');
  return plan;
}

/**
 * 사람이 계획을 승인하면 그때 레인 실행을 시작한다. 승인 전에는 세션을 만들지 않는다.
 * publishIssues를 고르면 레인 실행과 별개로 추적 이슈·하위 이슈를 원격에 올린다. 이슈 올리기가 실패해도 계획 실행·상태 전이는 바뀌지 않는다
 */
export function approveTaskPlan(id: string, owner: string, { publishIssues = false }: { publishIssues?: boolean } = {}): TaskPlanView {
  const plan = findPlan(id, owner);
  if (plan.status !== 'awaiting_approval') throw new StudioError(409, '승인을 기다리는 계획이 아닙니다');
  // 채팅식으로 만든 옛 계획(runner 없음)은 레인을 돌릴 길이 없다
  if (plan.runner !== 'terminal') throw new StudioError(409, '채팅식으로 만든 옛 계획은 더 이상 실행할 수 없습니다. 새로 만드세요');
  plan.approvedBy = owner;
  plan.approvedAt = new Date().toISOString();
  persist(plan);
  if (publishIssues) void publishPlanIssues(plan).catch(() => {});
  void runApprovedPlan(plan).catch((error: unknown) => fail(plan, describe(error)));
  return clone(plan);
}

/** 통합 세션 id로 그 계획의 하위 이슈 번호를 찾는다. 통합 PR 미리보기의 기본 이슈 번호로 쓴다 */
export function integrationIssues(sessionId: string): number[] {
  ensureLoaded();
  const plan = [...plans.values()].find((candidate) => candidate.integration?.sessionId === sessionId);
  if (!plan?.issues) return [];
  const issuesByTask = plan.issues.tasks;
  const numbers = plan.lanes.flatMap((lane) => lane.tasks.map((task) => issuesByTask[task.id]?.number));
  return [...new Set(numbers.filter((number): number is number => number !== undefined))];
}

/**
 * 통합 세션 id로 그 계획의 요청 글·레인 작업들이 언급한 요구사항 id("[R4]" 모양)를 모은다(ADR-115). 레인은
 * 요구사항 id를 구조화된 필드로 갖지 않으므로(계획은 작업·쓰기 범위만 안다), 계획 요청 글과 작업 제목·요청
 * 글에서 찾는다. 하나라도 있으면 "이 세션은 요구사항을 다루는 작업 분해 계획의 통합 세션"이라는 신호로 쓰여,
 * sessions.ts의 PR 초안이 레인을 하나로 합친 병합 커밋 하나만으로는 못 찾는 요구사항까지(ADR-110 폴백) 기본으로
 * 연결한다. 계획을 찾지 못하거나(통합 세션이 아니다) 언급이 없으면 빈 배열 — 그러면 세션 커밋만으로 범위를 좁힌다.
 */
export function planRequirementIds(sessionId: string): string[] {
  ensureLoaded();
  const plan = [...plans.values()].find((candidate) => candidate.integration?.sessionId === sessionId);
  if (!plan) return [];
  const texts = [plan.request, ...plan.lanes.flatMap((lane) => lane.tasks.flatMap((task) => [task.title, task.request]))];
  return extractRequirementMentions(texts);
}

const TRACKING_TITLE_LIMIT = 60;
const TRACKING_REQUEST_LIMIT = 4_000;

/**
 * 계획을 원격 저장소의 추적 이슈와 작업별 하위 이슈로 올린다.
 * 프로젝트가 원격 저장소이고 그 호스트의 토큰이 있을 때만(createPullRequest와 같은 판정) 시도하며, 아니면 조용히 건너뛴다.
 * GitHub이면 하위 이슈 API로 연결하고, Gitea·GitLab은 추적 이슈 본문에 체크리스트를 넣는다.
 * 이미 이슈를 만든 계획(재시작 뒤 재개 등)은 다시 만들지 않는다.
 */
async function publishPlanIssues(plan: TaskPlanView): Promise<void> {
  if (plan.issues?.tracking || Object.keys(plan.issues?.tasks ?? {}).length > 0) return;

  let remote: RemoteLocation;
  let token: string | undefined;
  try {
    const project = await findProject(plan.projectId);
    const source = project && (await CheckpointStore.inspectSource(project.root, { allowSubfolder: project.spec.repository?.monorepo === true }));
    const candidate = source?.originUrl ? parseRemote(source.originUrl) : undefined;
    // 세션의 이슈 발행·PR 생성과 같은 토큰 찾기를 쓴다(ADR-107) — gh CLI 로그인만으로도 작업을 이슈로 올릴 수 있어야 한다
    token = candidate && (candidate.kind === 'github' || candidate.kind === 'gitea') ? await cachedRepositoryToken(candidate.kind, { allowGhCli: localFolderAllowed() }) : undefined;
    // 원격을 확인하지 못하거나 올릴 수 없는 호스트·토큰이면 계획만 실행하고 이슈는 만들지 않는다
    if (!candidate || !canCreatePullRequest(candidate, process.env, token)) return;
    remote = candidate;
  } catch {
    return;
  }

  const issues: TaskPlanIssuesView = (plan.issues = { tasks: {} });
  persist(plan);
  try {
    // 하위 이슈를 먼저 만들어, GitHub가 아니어도 추적 이슈 본문에 체크리스트를 넣을 수 있게 한다
    for (const lane of plan.lanes) {
      for (const task of lane.tasks) {
        const created = await createIssue(remote, { title: task.title, body: taskIssueBody(plan, lane, task) }, { token });
        issues.tasks[task.id] = { number: created.number, url: created.url };
        persist(plan);
      }
    }
    const tracking = await createIssue(remote, { title: trackingTitle(plan), body: trackingIssueBody(plan, remote) }, { token });
    issues.tracking = { number: tracking.number, url: tracking.url };
    persist(plan);

    if (remote.kind === 'github') {
      for (const ref of Object.values(issues.tasks)) await addSubIssue(remote, tracking.number, ref.number, { token });
    }
  } catch (error) {
    // 실패해도 계획 실행·상태 전이는 그대로 두고 이유만 남긴다
    issues.error = describe(error);
  }
  persist(plan);
}

function trackingTitle(plan: TaskPlanView): string {
  return `[작업 분해] ${plan.request.slice(0, TRACKING_TITLE_LIMIT)}`;
}

function trackingIssueBody(plan: TaskPlanView, remote: RemoteLocation): string {
  const request = plan.request.length > TRACKING_REQUEST_LIMIT ? `${plan.request.slice(0, TRACKING_REQUEST_LIMIT)}\n\n(요청이 길어 뒷부분을 생략했습니다)` : plan.request;
  const rows = plan.lanes.flatMap((lane) =>
    lane.tasks.map((task) => `| ${lane.id} | ${task.title} | ${task.paths.join(', ') || '-'} | ${task.dependsOn.join(', ') || '-'} |`),
  );
  // GitHub는 하위 이슈로 연결하므로 체크리스트를 넣지 않는다. 나머지 호스트는 본문 목록으로 남긴다
  const checklist =
    remote.kind === 'github'
      ? []
      : plan.lanes.flatMap((lane) =>
          lane.tasks.flatMap((task) => {
            const ref: TaskPlanIssueRef | undefined = plan.issues?.tasks[task.id];
            return ref ? [`- [ ] #${ref.number} ${task.title}`] : [];
          }),
        );
  return [
    request,
    '',
    '| 레인 | 작업 | 쓰기 범위 | 의존 |',
    '| --- | --- | --- | --- |',
    ...rows,
    ...(checklist.length > 0 ? ['', ...checklist] : []),
    '',
    `jangseung 작업 분해 계획 ${plan.id}에서 만들었습니다.`,
  ].join('\n');
}

function taskIssueBody(plan: TaskPlanView, lane: TaskPlanLaneView, task: TaskPlanTaskView): string {
  return [
    task.request,
    '',
    `- 레인: ${lane.id}`,
    `- 쓰기 범위: ${task.paths.join(', ') || '-'}`,
    `- 의존: ${task.dependsOn.join(', ') || '없음'}`,
    '',
    `jangseung 작업 분해 계획 ${plan.id}에서 만들었습니다.`,
  ].join('\n');
}

/**
 * 레인 백엔드로 고를 수 있는 값(화면 드롭다운이 이 목록을 보여 준다). demo는 뺀다(데모는 섞지 않는다) —
 * 세션을 만들 때 쓰는 allowedBackends()(sessions.ts, JANGSEUNG_MODE·JANGSEUNG_BACKENDS)와 같은 규칙이다.
 */
export function selectableLaneBackends(): PlanBackend[] {
  return [...allowedBackends()].filter((backend): backend is PlanBackend => backend !== 'demo');
}

/**
 * 레인마다 다른 백엔드·모델을 고른다(이슈 #398). 작업 분해 화면에서 레인 카드의 선택기가 이 함수를 부른다.
 * 승인 대기 중에만 바꿀 수 있다 — 레인 세션을 만들기 전에 결정이 끝나야 하기 때문이다(레인 세션을 만든 뒤에는
 * 그 세션이 이미 그 백엔드로 떠 있어 바꿀 수 없다).
 *
 * backend를 비우면(undefined·빈 문자열) "세션과 같음"(상속, 지금까지의 동작 그대로)으로 되돌린다.
 * backend를 주면 이 서버가 허용하는 백엔드인지 확인한다(allowedBackends, sessions.ts의 세션 백엔드 확인과 같은 규칙 —
 * 모르는 백엔드나 이 서버가 끈 백엔드를 레인에 몰래 흘려보내지 않는다).
 *
 * 레인의 모든 작업에 같은 backend·model을 싣는다 — planLanes가 "같은 레인의 작업은 backend·model이 같아야 한다"고
 * 요구하는 것과 같은 규칙이다(한 레인은 한 세션에서 돈다).
 */
export function setLaneBackend(planId: string, owner: string, laneId: string, input: { backend?: string; model?: string; effort?: string }): TaskPlanView {
  const plan = findPlan(planId, owner);
  if (plan.status !== 'awaiting_approval') throw new StudioError(409, '승인 대기 중인 계획만 레인 백엔드를 바꿀 수 있습니다');
  const lane = plan.lanes.find((candidate) => candidate.id === laneId);
  if (!lane) throw new StudioError(404, '레인을 찾을 수 없습니다');

  const backend = input.backend?.trim();
  // 명세 파일의 계획은 파일에 적은 AI와 모델로 돈다. 계정만 따로 고를 수 있다(계정은 이 컴퓨터의 것이라 저장소 파일에 적지 않는다)
  if (plan.source === 'file') {
    if ((backend || undefined) !== lane.backend) throw new StudioError(409, '이 계획의 AI와 모델은 명세 파일에 적은 대로 돕니다. 바꾸려면 계획을 거부하고 파일을 고친 뒤 다시 시작하세요');
    return clone(plan);
  }
  // 고른 계정은 그 CLI의 계정이다. AI가 바뀌면(세션과 같음 포함) 맞지 않으니 지운다(#893)
  if (backend !== lane.backend) lane.accountId = undefined;
  if (!backend) {
    // 세션과 같음으로 되돌린다 — 레인·작업에서 backend·model·effort를 모두 지운다(지금까지의 상속 동작과 같다)
    lane.backend = undefined;
    lane.model = undefined;
    lane.effort = undefined;
    for (const task of lane.tasks) {
      task.backend = undefined;
      task.model = undefined;
    }
    persist(plan);
    return clone(plan);
  }
  if (!PlanBackendSchema.safeParse(backend).success) {
    throw new StudioError(400, `알 수 없는 백엔드입니다: ${backend} (api, claude-code, codex, commandcode 또는 opencode)`);
  }
  const allowed = allowedBackends();
  if (!allowed.has(backend as SessionMode)) {
    const list = selectableLaneBackends();
    throw new StudioError(400, `이 서버에서 쓸 수 없는 백엔드입니다: ${backend} (쓸 수 있는 백엔드: ${list.length > 0 ? list.join(', ') : '없음'})`);
  }
  const model = input.model?.trim() || undefined;
  if (model && model.length > 120) throw new StudioError(400, '모델 이름은 120자까지 입력할 수 있습니다');
  const effort = asEffort(input.effort);
  // 터미널 계획의 레인은 터미널로 띄울 수 있는 백엔드여야 하고 노력 단계를 CLI에 넘기지 못한다 — 승인한 뒤에야 알게 되지 않게 지금 거절한다
  if (plan.runner === 'terminal') {
    if (!isTerminalRunnableBackend(backend)) throw new StudioError(400, `아직 터미널에서 띄우지 못하는 백엔드입니다: ${backend}`);
    if (effort) throw new StudioError(400, '터미널 레인은 아직 노력 단계(effort)를 CLI에 넘기지 못합니다');
  }

  lane.backend = backend as PlanBackend;
  lane.model = model;
  lane.effort = effort;
  for (const task of lane.tasks) {
    task.backend = backend as PlanBackend;
    task.model = model;
  }
  persist(plan);
  return clone(plan);
}

/**
 * 승인 대기 중인 계획에서 레인 하나를 띄울 AI 계정을 고른다(#893, 터미널 작업대의 작업 나누기 화면).
 * 계정은 레인이 고른 AI(backend)의 계정이어야 한다. AI를 고르지 않은 레인("세션과 같음")에는 계정을 고를 수 없다.
 * 빈 id는 계정을 지운다(그 CLI의 기본 계정). 레인 세션을 만들 때 이 계정의 설정 폴더로 CLI를 띄운다(createSession의 accountId)
 */
export async function setLaneAccount(planId: string, owner: string, laneId: string, accountId: string, env: NodeJS.ProcessEnv = process.env): Promise<TaskPlanView> {
  const plan = findPlan(planId, owner);
  if (plan.status !== 'awaiting_approval') throw new StudioError(409, '승인 대기 중인 계획만 레인 계정을 바꿀 수 있습니다');
  const lane = plan.lanes.find((candidate) => candidate.id === laneId);
  if (!lane) throw new StudioError(404, '레인을 찾을 수 없습니다');
  const id = accountId.trim();
  if (!id) {
    lane.accountId = undefined;
    persist(plan);
    return clone(plan);
  }
  if (!lane.backend) throw new StudioError(400, '레인 AI를 먼저 고르세요. 세션과 같음인 레인에는 계정을 고를 수 없습니다');
  const account = await findAiAccount(id, env);
  if (!account) throw new StudioError(400, `계정이 목록에 없습니다: ${id}`);
  if (account.backend !== lane.backend) throw new StudioError(400, `${account.name} 계정은 ${account.backend}의 계정입니다(레인 AI: ${lane.backend})`);
  // 기다리는 동안 승인됐을 수 있다
  if (plan.status !== 'awaiting_approval') throw new StudioError(409, '승인 대기 중인 계획만 레인 계정을 바꿀 수 있습니다');
  lane.accountId = account.id;
  persist(plan);
  return clone(plan);
}

/** 사람이 계획을 거부하면 세션을 만들지 않고 멈춘다 */
export function rejectTaskPlan(id: string, owner: string, reason?: string): TaskPlanView {
  const plan = findPlan(id, owner);
  if (plan.status !== 'awaiting_approval') throw new StudioError(409, '승인을 기다리는 계획이 아닙니다');
  plan.status = 'rejected';
  plan.rejectedReason = reason?.trim() || undefined;
  plan.finishedAt = new Date().toISOString();
  revokeAllBoardTokens(id);
  persist(plan);
  return clone(plan);
}

/**
 * 작업 계획 기록을 지운다. 레인을 실행 중이거나(running) 통합 중(integrating)이거나 계획을 짜는 중(planning)이면
 * 지우지 않는다 — 아직 세션·게시판이 살아 움직이는 중이라 지울 수 없다(승인 대기·끝남·실패·거부·재시작으로 멈춤은 지울 수 있다).
 * 지울 때는 이 계획을 통째로 지우겠다는 의사가 이미 분명하므로, 레인 세션과 통합 세션의 기록도 함께 지운다
 * (세션이 아직 켜져 있으면 먼저 멈춘 뒤 지운다).
 */
export async function deleteTaskPlan(id: string, owner: string): Promise<void> {
  const plan = findPlan(id, owner);
  if (plan.status === 'running' || plan.status === 'integrating' || plan.status === 'planning') {
    throw new StudioError(409, '진행 중인 작업 계획은 지울 수 없습니다. 끝나거나 멈춘 뒤 지우세요');
  }
  plans.delete(id);
  boards.delete(id);
  boardTokens.delete(id);
  redactors.delete(id);
  integrationPageChecks.delete(id);
  removePlanFile(id);
  const sessionIds = [...plan.lanes.flatMap((lane) => [lane.sessionId, ...(lane.previousSessionIds ?? [])]), plan.integration?.sessionId].filter((value): value is string => Boolean(value));
  await Promise.all(sessionIds.map((sessionId) => stopAndDeleteSession(sessionId)));
}

function removePlanFile(id: string): void {
  try {
    unlinkSync(path.join(root(), `${id}.json`));
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'ENOENT') console.error(`[b-studio] 작업 계획 ${id} 파일을 지우지 못했습니다`, error);
  }
}

/**
 * 재시작으로 멈춘 계획의 통합만 다시 시작한다.
 * 레인 세션은 이미 없어졌지만 남겨 둔 결과 기록이 있으므로 레인을 다시 돌리지 않고 합치는 단계만 반복한다
 */
export function resumeTaskPlan(id: string, owner: string): TaskPlanView {
  const plan = findPlan(id, owner);
  if (plan.source === 'file') return resumePlanFile(plan);
  if (plan.status !== 'interrupted') throw new StudioError(409, '이어서 할 수 있는 계획이 아닙니다');
  plan.error = undefined;
  void integrate(plan).catch((error: unknown) => fail(plan, describe(error)));
  return clone(plan);
}

/**
 * 명세 파일 계획을 이어서 돌린다. 확인된(done) 작업은 다시 돌지 않고, 실패했거나 건너뛰었거나 도중에 끊긴 작업부터 시도를 새로 센다.
 * 시작할 때 붙잡은 내용으로 돈다(명세 파일을 다시 읽지 않는다). 레인이 모두 끝나 있으면 합치는 단계만 다시 한다
 */
function resumePlanFile(plan: TaskPlanView): TaskPlanView {
  if ((plan.status !== 'failed' && plan.status !== 'interrupted') || plan.lanes.length === 0) throw new StudioError(409, `이어서 돌릴 수 있는 계획이 아닙니다 (${plan.status})`);
  for (const lane of plan.lanes) {
    if (lane.status === 'done') continue;
    // 마지막 작업까지 확인하고 레인을 닫기 전에 끊겼다. 결과는 작업마다 이미 적었다
    if (lane.tasks.every((task) => task.status === 'done')) {
      lane.status = 'done';
      lane.error = undefined;
      continue;
    }
    if (lane.sessionId) {
      // 앞 세션의 CLI가 남아 있으면 같은 일을 둘이 한다
      void stopSession(lane.sessionId).catch(() => {});
      lane.previousSessionIds = [...(lane.previousSessionIds ?? []), lane.sessionId];
    }
    lane.sessionId = undefined;
    lane.status = 'queued';
    lane.error = undefined;
    // 스튜디오가 죽으면 기다리던 글이 남는다. 지금 기다리는 것으로 읽히지 않게 한다
    lane.waiting = undefined;
    lane.waitingHuman = undefined;
    lane.finishedAt = undefined;
    for (const task of lane.tasks) {
      if (task.status === 'done') continue;
      // 시도는 새로 센다. 앞에서 실패한 기록이 이번 것으로 읽히지 않게 지운다
      for (const key of ['summary', 'run', 'attempts', 'feedback', 'needsHuman', 'approvedAt', 'checkpoint'] as const) delete task[key];
      task.status = 'queued';
    }
  }
  plan.status = 'running';
  plan.error = undefined;
  plan.finishedAt = undefined;
  plan.integration = undefined;
  persist(plan);
  void runApprovedPlan(plan).catch((error: unknown) => fail(plan, describe(error)));
  return clone(plan);
}

const approvalKey = (planId: string, taskId: string): string => `${planId}/${taskId}`;

/** 명세 파일에서 `needs_approval`인 작업을 시작하게 하거나 거절한다 */
export function answerTaskApproval(id: string, owner: string, taskId: string, answer: { approve: boolean; reason?: string }): TaskPlanView {
  const plan = findPlan(id, owner);
  if (!plan.lanes.some((lane) => lane.tasks.some((task) => task.id === taskId))) throw new StudioError(404, '작업을 찾을 수 없습니다');
  const settle = planStore.approvals.get(approvalKey(id, taskId));
  if (!settle) throw new StudioError(409, '승인을 기다리는 작업이 아닙니다');
  settle(answer);
  return clone(plan);
}

/** 이 작업을 시작해도 된다는 사람의 답을 기다린다. 거절하면 던진다. 승인이 필요 없는 작업은 바로 지나간다 */
async function waitForTaskApproval(plan: TaskPlanView, lane: TaskPlanLaneView, task: TaskPlanTaskView): Promise<void> {
  if (!task.needsApproval) return;
  const key = approvalKey(plan.id, task.id);
  const before = lane.status;
  lane.status = 'waiting_approval';
  task.status = 'waiting_approval';
  const answer = await new Promise<{ approve: boolean; reason?: string }>((resolve) => {
    planStore.approvals.set(key, resolve);
    persist(plan);
  });
  planStore.approvals.delete(key);
  if (!answer.approve) {
    task.summary = `사람이 시작을 허락하지 않았습니다${answer.reason ? `: ${answer.reason}` : ''}`;
    throw new Error(`${task.id}: ${task.summary}`);
  }
  task.approvedAt = new Date().toISOString();
  lane.status = before;
}

async function execute(plan: TaskPlanView, preset?: unknown, cards?: ReturnType<typeof cardsToPlan>, file?: PlanFileData & { start: boolean }): Promise<void> {
  const project = await findProject(plan.projectId);
  if (!project) return fail(plan, '프로젝트를 찾을 수 없습니다');

  // 모델이 계획을 만드는 경로인가(카드·고정 계획은 모델을 부르지 않는다)
  const usedModel = preset === undefined && cards === undefined && file === undefined;
  let lanes: TaskLane[];
  let cardDone: Record<string, TaskCardDone> | undefined;
  try {
    if (cards !== undefined) {
      // 사람이 쓴 카드는 모델을 부르지 않는다. plan.planning은 남기지 않는다(모델 호출이 없었다)
      lanes = planLanes(cards.plan, PLAN_LIMITS);
      cardDone = cards.done;
    } else if (file !== undefined) {
      lanes = planLanes(
        { tasks: file.plan.tasks.map((task) => ({ id: task.id, title: task.title, request: task.body, paths: task.allowedPaths, dependsOn: task.blockedBy, backend: task.backend, model: task.model })) },
        PLAN_LIMITS,
      );
      cardDone = Object.fromEntries(
        file.plan.tasks.flatMap((task) => (task.doneCommand === undefined ? [] : [[task.id, { name: `done-${task.id}`, service: task.doneService ?? file.services[0]!, command: ['sh', '-c', task.doneCommand] }]])),
      );
    } else if (preset === undefined) {
      const planned = await requestTaskPlan(plannerAskFor(plan, project), project, plan.request, undefined, PLAN_LIMITS);
      plan.planning = { usage: planned.usage, durationMs: planned.durationMs };
      lanes = planned.lanes;
    } else {
      // 고정 계획은 모델을 부르지 않는다. plan.planning은 남기지 않는다(모델 호출이 없었다)
      lanes = planLanes(preset, PLAN_LIMITS);
    }
  } catch (error) {
    // 계획 검증이 실패해도 모델 호출에 쓴 토큰과 시간은 남긴다. 아래 fail()이 지표를 계산한다
    if (error instanceof TaskPlanError && error.usage) {
      plan.planning = { usage: error.usage, durationMs: error.durationMs ?? 0 };
    }
    return fail(plan, `작업 계획을 만들지 못했습니다: ${describe(error)}`);
  }
  // 모델이 만든 계획(API 모드)은 backend를 쓰지 않는다 — 계획 프롬프트를 바꾸지 않았으므로 모델이 실수로 넣어도 무시한다.
  // 고정 계획(presetPlan, 서버 안에서만)만 backend·model을 쓴다
  const laneTasks = usedModel ? lanes.map((lane) => ({ ...lane, tasks: lane.tasks.map((task) => ({ ...task, backend: undefined, model: undefined })) })) : lanes;
  plan.lanes = laneTasks.map((lane) => ({
    id: lane.id,
    paths: lane.paths,
    // 레인이 고른 백엔드·모델을 화면·기록에 남긴다(레인 작업들이 공유한다)
    ...(lane.tasks[0]?.backend ? { backend: lane.tasks[0].backend } : {}),
    ...(lane.tasks[0]?.model ? { model: lane.tasks[0].model } : {}),
    status: 'queued',
    // 카드 계획이면 완료 검사를 작업에 남긴다(다시 시작해도 이것으로 완료 검사를 다시 만든다). 명령은 ['sh','-c', 문자열]이다
    tasks: lane.tasks.map((task) => ({
      ...task,
      ...(cardDone?.[task.id] ? { doneCommand: cardDone[task.id]!.command.slice(2).join(' '), doneService: cardDone[task.id]!.service } : {}),
      ...planFileFields(file, task.id),
      status: 'queued',
    })),
  }));
  // 레인을 만든 직후, 레인을 돌리기 전에 레인 사이 계약을 받아 S2로 게시한다.
  // 실패해도 계획은 계속 간다(계약 없이) — 경고 한 줄만 남긴다
  if (usedModel && lanes.length >= 2 && !plan.coordination && contractsSetting()) {
    await askLaneContracts(plan, project, lanes);
  }
  // 사람이 쓴 카드에서 "실행"을 누른 것, 명세 파일을 시작하라고 부른 것이 승인이다(승인 함수가 남기는 것과 같은 필드). 모델 계획은 승인을 기다린다
  if (cards !== undefined || file?.start) {
    plan.approvedBy = plan.owner;
    plan.approvedAt = new Date().toISOString();
    persist(plan);
    await runApprovedPlan(plan);
    return;
  }
  // 사람이 승인할 때까지 여기서 멈춘다. 승인 없이 레인을 돌리지 않는다
  plan.status = 'awaiting_approval';
  persist(plan);
}

/** 명세 파일의 작업에만 있는 칸 */
function planFileFields(file: PlanFileData | undefined, taskId: string): Partial<TaskPlanTaskView> {
  const task = file?.plan.tasks.find((candidate) => candidate.id === taskId);
  if (!task) return {};
  return { expectedFiles: task.expectedFiles, maxAttempts: task.maxAttempts, ...(task.needsApproval ? { needsApproval: true as const } : {}), tell: task.tell };
}

/**
 * 레인 사이 계약을 계획 모델에게 받을지. 기본은 꺼짐이다 — 효과를 재기 전에는 켜지 않는다(ADR-059 보강 예정).
 * 켜더라도 API 모드의 모델 계획(presetPlan 아님)에서, 레인이 둘 이상이고, 조율 입력이 없을 때만 받는다.
 * 벤치가 coordination을 넘기면(고정 계약) 그쪽이 우선이라 여기서는 모델을 부르지 않는다.
 */
function contractsSetting(): boolean {
  return readEnv(process.env, 'JANGSEUNG_PLAN_CONTRACTS')?.trim().toLowerCase() === 'on';
}

/**
 * 계약을 한 번 받아 S2 게시판을 붙이고 게시한다. 레인 실행 전에 끝나야 레인이 계약을 읽을 수 있다.
 * 모델이 쓴 본문·refs는 계획 기록과 화면에 남으므로 S3의 모델 게시와 같은 규칙으로 시크릿 값을 가린다.
 */
async function askLaneContracts(plan: TaskPlanView, project: LoadedProject, lanes: readonly TaskLane[]): Promise<void> {
  try {
    // 계약도 계획과 **같은 호출**로 받는다(API나 이 PC의 Claude Code). 모드를 섞지 않는다
    const asked = await requestLaneContracts(plannerAskFor(plan, project), project, plan.request, lanes);
    const redactor = new Redactor(await resolveSecrets(project));
    const contracts = asked.contracts.map((contract) => ({ body: redactor.redact(contract.body), refs: contract.refs.map((ref) => redactor.redact(ref)) }));
    attachCoordination(plan, { strategy: 'S2', contracts }, redactor);
    plan.contracts = { source: 'model', count: contracts.length, usage: asked.usage, durationMs: asked.durationMs };
    persist(plan);
  } catch (error) {
    // 형식 오류면 그때까지 쓴 토큰과 시간이 오류에 붙어 있다. 버리지 않고 기록에 남긴다
    const spent = error instanceof TaskPlanError ? error.usage : undefined;
    const contracts: TaskPlanContractsView = {
      source: 'model',
      count: 0,
      ...(spent ? { usage: spent, durationMs: error instanceof TaskPlanError ? (error.durationMs ?? 0) : 0 } : {}),
      warning: `레인 사이 계약을 받지 못해 계약 없이 진행합니다: ${describe(error)}`,
    };
    plan.contracts = contracts;
    console.warn(`[b-studio] 작업 분해 ${plan.id}: ${contracts.warning}`);
    persist(plan);
  }
}

async function runApprovedPlan(plan: TaskPlanView): Promise<void> {
  plan.status = 'running';
  persist(plan);

  // S7: 레인이 도는 동안 조정자가 레인 메모를 모델로 요약해 중계한다(레인끼리는 star라 직접 보지 못한다)
  const relay = plan.coordination?.strategy === 'S7' ? startOrchestratorRelay(plan) : undefined;
  // 레인끼리는 의존 관계가 없으므로 작업 그래프로 동시에 돌린다. 한 레인이 실패해도 다른 레인은 끝까지 돌려 결과를 남긴다
  // 캐시를 나눠 쓰는 레인(같은 세션 옵션)끼리는 하나를 먼저 띄우고 그 첫 응답 뒤에 나머지를 띄운다(#1317)
  const gates = new Map<string, StartGate>();
  // 이어서 돌리는 계획의 끝난 레인은 다시 돌리지 않는다
  const starts = plan.lanes.filter((lane) => lane.status !== 'done').map((lane) => {
    // 시작하기 전에 사람을 기다리는 레인이 먼저 띄우는 레인이 되면 나머지가 그 승인까지 기다린다. 나눠 쓰지 않는다
    if (lane.tasks.find((task) => task.status !== 'done')?.needsApproval) return { lane, gate: createStartGate(), first: true };
    const key = JSON.stringify(laneSessionOption(plan, lane));
    const shared = gates.get(key);
    const gate = shared ?? createStartGate();
    gates.set(key, gate);
    return { lane, gate, first: shared === undefined };
  });
  const results = await runTaskGraph(
    starts.map(({ lane, gate, first }) => ({ id: lane.id, run: () => (first ? runLane(plan, lane, { observe: gate.observe }).finally(gate.release) : runLane(plan, lane, { wait: gate.wait })) })),
    { concurrency: PLAN_LIMITS.maxLanes },
  ).finally(() => relay?.stop());
  await relay?.finished;
  const failed = results.filter((result) => result.status !== 'succeeded');
  if (failed.length > 0) return fail(plan, `레인이 게이트를 통과하지 못해 통합하지 않습니다: ${failed.map((result) => `${result.id} (${result.error})`).join(', ')}`);

  await integrate(plan);
}

/** start: 먼저 띄우는 레인은 observe로 자기 이벤트를 알리고, 나머지는 wait로 차례를 기다린다 */
async function runLane(plan: TaskPlanView, lane: TaskPlanLaneView, start: { observe?: StartGate['observe']; wait?: StartGate['wait'] }): Promise<void> {
  lane.status = 'booting';
  lane.startedAt = new Date().toISOString();
  persist(plan);
  const bootStarted = performance.now();
  // 터미널 레인의 게시판 접근(#1346). 작업이 도는 동안에만 값이 있다 — 관문이 도구를 받을 때마다 이 값을 읽는다
  let currentAccess: BoardAccess | undefined;
  let boardAttachedTo: string | undefined;
  let stopObserving: (() => void) | undefined;
  // 이어서 돌리는 명세 계획이면 확인된 작업 다음부터다. 그 밖에는 늘 처음부터다
  const first = lane.tasks.findIndex((task) => task.status !== 'done');
  let current = lane.tasks[first];
  try {
    if (!current) throw new Error(`${lane.id}에 돌릴 작업이 없습니다`);
    const seed = first > 0 ? resumeSeed(lane, lane.tasks[first - 1]!) : seedFromSessionOption(plan);
    // 앞서 확인된 작업들이 바꾼 파일. 새 세션의 체크포인트에는 이것이 들어 있지 않다
    const changedBefore = first > 0 ? (lane.changedFiles ?? []) : [];
    // 사람의 승인을 기다리는 동안에는 샌드박스와 CLI를 띄우지 않는다
    await waitForTaskApproval(plan, lane, current);
    const snapshot = await createSession(plan.projectId, plan.owner, 'copy', { ...laneSessionOption(plan, lane), ...seed });
    lane.sessionId = snapshot.id;
    persist(plan);
    if (start.observe) stopObserving = subscribe(snapshot.id, start.observe);
    await waitForReady(snapshot.id);
    lane.bootMs = Math.round(performance.now() - bootStarted);
    lane.bootRxBytes = bootRxBytes(snapshot.id);
    await assertContractsInCopy(plan, snapshot.workDir);
    if (start.wait) await waitForTurn(plan, lane, snapshot.id, start.wait);
    const terminalBoard = terminalLaneBoard(plan);
    if (terminalBoard) {
      // CLI는 터미널을 열 때 도구 목록을 읽는다 — 열기 전에 붙인다. 이름이 겹치면 던져 레인을 실패시킨다(게시판 없이 조용히 돌리지 않는다)
      setTerminalBoard(snapshot.id, { specs: boardMcpToolSpecs({ modelWrites: terminalBoard.modelWrites }), access: () => currentAccess });
      boardAttachedTo = snapshot.id;
    }
    // 터미널 레인은 세션 터미널을 연다 — 그 안의 CLI에 요청을 붙여 넣어 돌린다(화면 없는 실행기 대신)
    await terminalLaneDriver.open(snapshot.id);
    lane.status = 'running';
    persist(plan);

    for (const [index, task] of lane.tasks.entries()) {
      if (index < first) continue;
      current = task;
      // 첫 작업의 승인은 세션을 띄우기 전에 받았다
      if (index > first) await waitForTaskApproval(plan, lane, task);
      task.status = 'running';
      persist(plan);
      const board = laneBoard(plan, lane, task.id);
      // S6: 이 레인의 진행 트레이스를 턴마다 fact 메모로 게시해 다른 레인이 읽게 한다(Cognition의 전체 공유 처방)
      const stopTracePosting = plan.coordination?.strategy === 'S6' ? attachTracePoster(plan, lane, snapshot.id) : undefined;
      let outcome: Awaited<ReturnType<typeof runTerminalTask>>;
      if (boardAttachedTo) currentAccess = board;
      try {
        outcome = await runTerminalTask(
          snapshot.id,
          taskRequest(plan, lane, index),
          {
            // 카드의 쓰기 범위와 완료 검사를 그 작업의 실행 동안만 건다
            writableScope: task.paths,
            doneTests: taskDoneTests(task),
            ...(plan.planFile ? { plan: planTaskChecks(plan, plan.planFile.contracts, task) } : {}),
            onWaiting: (note, human) => {
              lane.waiting = note;
              lane.waitingHuman = human ? true : undefined;
              persist(plan);
            },
          },
        );
      } finally {
        stopTracePosting?.();
        // 성공·실패·던짐 모두 작업이 끝나면 접근을 푼다: 작업 사이에 CLI가 게시판을 부르면 실패한다
        currentAccess = undefined;
      }
      // S5: 성공·실패와 무관하게 그 실행의 검증 실패 서명을 플랫폼이 게시해 다른 레인이 읽게 한다
      if (plan.coordination?.strategy === 'S5') postFailures(plan, lane, snapshot.id);
      task.run = {
        status: outcome.status,
        durationMs: outcome.durationMs,
        usage: outcome.usage,
        metrics: outcome.metrics,
        // 터미널 실행이 CLI 텔레메트리로 알려 온 비용이 있으면 남긴다(없으면 필드를 두지 않는다)
        ...(outcome.costUsd !== undefined ? { costUsd: outcome.costUsd } : {}),
      };
      task.summary = outcome.summary;
      // 요청과 확인의 어긋남(#666)은 채팅식 실행의 알림으로만 왔다. 터미널 실행에는 그 길이 없어 새로 남기지 않는다
      delete task.mismatches;
      if (outcome.status !== 'done') throw new Error(`${task.id}: ${outcome.status} ${outcome.summary}`);
      if (plan.planFile) await assertCommitted(task, snapshot.id);
      task.status = 'done';
      task.checkpoint = checkpointView(getSnapshot(snapshot.id)?.checkpoints[0]);
      // 명세 계획은 뒤 작업이 실패해도 여기까지의 결과에서 이어서 돌 수 있어야 한다
      if (plan.planFile) recordLaneResult(lane, snapshot.id, changedBefore);
      persist(plan);
    }
    lane.status = 'done';
    recordLaneResult(lane, snapshot.id, changedBefore);
    persist(plan);
  } catch (error) {
    lane.status = 'failed';
    lane.error = describe(error);
    if (current && current.status !== 'done' && current.status !== 'queued') {
      // 끝났다고 한 채 닫혔으면 그 한 번도 확인하지 못한 시도다
      if (current.status === 'claimed') current.attempts = (current.attempts ?? 0) + 1;
      current.status = 'failed';
      if (plan.planFile) current.needsHuman = true;
    }
    for (const rest of lane.tasks) if (rest.status === 'queued') rest.status = 'skipped';
    persist(plan);
    throw error;
  } finally {
    currentAccess = undefined;
    stopObserving?.();
    if (boardAttachedTo) setTerminalBoard(boardAttachedTo, undefined);
    lane.finishedAt = new Date().toISOString();
    persist(plan);
  }
}

/**
 * 세션이 보관 처리된 뒤에도 통합이 결과를 다시 읽을 수 있게 작업 폴더와 바꾼 파일을 계획에 남긴다.
 * 체크포인트는 최신부터 정렬돼 있고 마지막은 세션 시작 체크포인트라 변경 목록에서 뺀다
 */
function recordLaneResult(lane: TaskPlanLaneView, sessionId: string, changedBefore: readonly string[]): void {
  const snapshot = getSnapshot(sessionId);
  if (!snapshot) return;
  lane.workDir = snapshot.workDir;
  lane.changedFiles = [...new Set([...changedBefore, ...snapshot.checkpoints.slice(0, -1).flatMap((checkpoint) => checkpoint.files)])].sort();
  // 통합이 작업 폴더의 지금 파일이 아니라 이 커밋에 든 파일을 꺼내 쓴다(이슈 #744). 체크포인트는 최신부터라 [0]이 마지막이다
  lane.checkpointSha = snapshot.checkpoints[0]?.sha;
}

/** 이어서 돌리는 레인이 시작할 커밋. 기록이 없으면 원본에서 조용히 다시 시작하지 않고 던진다 */
function resumeSeed(lane: TaskPlanLaneView, last: TaskPlanTaskView): { seedFromCheckpoint: { workDir: string; sha: string } } {
  if (!lane.workDir || !last.checkpoint) throw new Error(`앞에서 확인된 작업 ${last.id}의 결과 기록이 없어 이어서 돌릴 수 없습니다. 명세 파일을 새로 시작하세요`);
  return { seedFromCheckpoint: { workDir: lane.workDir, sha: last.checkpoint.sha } };
}

/** 작업 복사본의 계약 파일이 시작할 때 본 것과 같은가. 커밋하지 않은 계약 파일은 복사본에 들어가지 않으므로 에이전트를 부르기 전에 멈춘다 */
async function assertContractsInCopy(plan: TaskPlanView, workDir: string): Promise<void> {
  const contracts = plan.planFile?.contracts ?? [];
  if (contracts.length === 0) return;
  const changed = changedContracts(await new CheckpointStore(workDir).projectRoot(), contracts);
  if (changed.length > 0) throw new Error(`작업 복사본의 계약 파일이 시작할 때와 다릅니다: ${changed.join(', ')}. 작업 복사본은 커밋된 내용에서 만듭니다. 계약 파일을 커밋한 뒤 명세 파일을 새로 시작하세요`);
}

/** 이 작업의 실행 동안 턴 끝 판정에 거는 것과, 그 결과를 작업 상태에 옮기는 자리 */
function planTaskChecks(plan: TaskPlanView, contracts: PlanTaskChecks['contracts'], task: TaskPlanTaskView): PlanTaskChecks {
  return {
    contracts,
    expectedFiles: task.expectedFiles ?? [],
    expectedChanged: task.doneCommand === undefined,
    maxAttempts: task.maxAttempts ?? DEFAULT_MAX_ATTEMPTS,
    onClaimed: () => {
      task.status = 'claimed';
      persist(plan);
    },
    onReturned: (feedback) => {
      task.status = 'running';
      task.attempts = (task.attempts ?? 0) + 1;
      task.feedback = feedback.replace(/^\[jangseung\] /, '').slice(0, 2_000);
      persist(plan);
    },
  };
}

/**
 * 통과했다는 실행이 남긴 커밋에 나와야 하는 파일이 들었는지 본다. 턴 끝 판정은 작업 폴더를 봤고, 통합과 이어서 돌리기는 커밋을 쓴다.
 * .gitignore에 든 파일처럼 폴더에만 있으면 확인됨이 아니다. 계약 파일은 여기서 보지 않는다: 어느 작업의 경로에도 들 수 없고,
 * 범위 밖 변경과 검증하는 동안의 변경은 게이트가 커밋 전에 막는다
 */
async function assertCommitted(task: TaskPlanTaskView, sessionId: string): Promise<void> {
  const snapshot = getSnapshot(sessionId);
  const sha = snapshot?.checkpoints[0]?.sha;
  if (!snapshot || !sha) throw new Error(`${task.id}: 통과한 실행의 체크포인트를 찾지 못했습니다`);
  const store = new CheckpointStore(snapshot.workDir);
  for (const file of task.expectedFiles ?? []) {
    const blob = await store.blobAt(file, sha);
    if (blob.kind !== 'file' || blob.content.length === 0) throw new Error(`${task.id}: 나와야 하는 파일이 체크포인트에 없습니다: ${file}`);
  }
}

/**
 * 터미널 레인에 게시판 도구를 붙일지(#1346). 게시판이 있고 전략이 S2·S3·S5·S7일 때만 값이 있다(S7은 레인이 쓰고 조정자 중계가 읽는다).
 * S4는 레인에 게시판을 주지 않고, S6은 만들기 단계에서 거절한다.
 */
function terminalLaneBoard(plan: TaskPlanView): { modelWrites: boolean } | undefined {
  const strategy = plan.coordination?.strategy;
  if (strategy !== 'S2' && strategy !== 'S3' && strategy !== 'S5' && strategy !== 'S7') return undefined;
  const board = boards.get(plan.id);
  return board ? { modelWrites: board.modelWrites } : undefined;
}

/** 레인 세션들의 최종 파일을 새 세션에 같은 루프·게이트로 다시 적용한다. git 병합 없이 합친 결과를 한 번 더 검증하기 위해서다 */
async function integrate(plan: TaskPlanView): Promise<void> {
  plan.status = 'integrating';
  const integration: TaskPlanIntegrationView = (plan.integration = { status: 'booting' as TaskPlanStepStatus, files: [] as string[], deleted: [] as string[] });
  persist(plan);

  const writes: Array<{ path: string; content: string }> = [];
  const deletes: string[] = [];
  try {
    // 옛 계획의 통합 재시도(재시작 뒤)도 채팅식 통합으로 돌아가지 않는다. 서버가 쓰는 길로 닫을 수 없는 계획은 까닭을 적어 멈춘다
    const blocked = integrationBlockReason(plan.verify);
    if (blocked) throw new Error(blocked.message);
    for (const lane of plan.lanes) {
      // 재시작 뒤에는 레인 세션이 없어도 남겨 둔 기록으로 통합한다. 기록이 없으면 합칠 근거가 없으므로 멈춘다
      if (!lane.workDir || !lane.changedFiles) throw new Error(`${lane.id} 의 결과 기록이 없어 통합할 수 없습니다`);
      const changed = lane.changedFiles;
      const outside = changed.filter((file) => !isInScope(file, lane.paths));
      // 명령으로 만든 파일처럼 도구 게이트를 거치지 않은 변경도 체크포인트에는 들어온다. 범위 밖이면 합치지 않는다
      if (outside.length > 0) throw new Error(`${lane.id}가 쓰기 범위 밖 파일을 바꿨습니다: ${outside.join(', ')}`);
      for (const file of changed) {
        const read = await readLaneFile(lane, file);
        // 체크포인트/작업 폴더에 없는 파일은 레인이 지운 것이다. 지운 것도 통합이 함께 지운다
        if (read.kind === 'deleted') {
          deletes.push(file);
          continue;
        }
        // 커밋된 파일이 링크·서브모듈·폴더면 그 내용을 통합에 실을 수 없다. 조용히 넘기지 않고 멈춘다
        if (read.kind === 'unsupported') throw new Error(`${lane.id}의 ${file}은 링크·서브모듈이라 통합하지 않습니다`);
        const content = read.content;
        if (content.byteLength > MAX_INTEGRATION_FILE_BYTES || content.includes(0)) throw new Error(`${lane.id}의 ${file}은 텍스트 파일로 다시 적용할 수 없습니다`);
        writes.push({ path: file, content: content.toString('utf8') });
      }
    }
    if (writes.length === 0 && deletes.length === 0) throw new Error('바꾼 파일이 없어 통합할 내용이 없습니다');
    // 레인 결과는 이미 메모리로 옮겼다. 통합 샌드박스를 띄우기 전에 레인 샌드박스를 내려, 동시에 뜨는 샌드박스를 레인 수 이하로 둔다
    await stopLaneSessions(plan);

    integration.startedAt = new Date().toISOString();
    const bootStarted = performance.now();
    // 통합 게이트에만 확인을 덧붙인다(레인·통합 모두 이 세션에서 파일을 적용한 뒤 같은 루프·게이트를 돈다)
    const extraPageChecks = integrationPageChecks.get(plan.id);
    // Command Code 모드는 모델을 세션에 고정하지 않으므로 sessionModelOption이 빈 객체를 돌려준다(빈 모델 id를 넘기지 않는다)
    const snapshot = await createSession(plan.projectId, plan.owner, 'copy', {
      ...sessionModelOption(plan),
      ...(extraPageChecks ? { extraPageChecks } : {}),
      ...seedFromSessionOption(plan),
    });
    Object.assign(integration, { sessionId: snapshot.id });
    // 통합 세션의 원본에도 없는 파일은 지울 수 없다. delete_file이 실패하면 통합 전체가 멈추므로 지울 목록에서 뺀다
    const integrationRoot = getSnapshot(snapshot.id)?.workDir;
    if (!integrationRoot) throw new Error('통합 세션의 작업 폴더를 찾지 못했습니다');
    // 체크포인트의 파일 목록은 프로젝트 폴더 기준이다. 모노레포 하위 폴더 세션이면 작업 폴더(저장소 복사본) 아래의 그 폴더라, 작업 폴더로 보면 지울 파일이 없다고 조용히 빠진다(#1343)
    const integrationProjectRoot = await new CheckpointStore(integrationRoot).projectRoot();
    const removable = deletes.filter((file) => existsSync(path.join(integrationProjectRoot, file)));
    // 레인이 만들었다가 지운 파일만 있으면 적용할 변경이 없다. 빈 턴은 게이트를 그냥 통과하므로 여기서 멈춘다
    if (writes.length === 0 && removable.length === 0) throw new Error('통합 세션에 적용할 변경이 없습니다 (레인이 만들었다가 지운 파일만 있었습니다)');
    integration.files = [...writes.map((write) => write.path), ...removable].sort();
    integration.deleted = removable;
    persist(plan);
    await waitForReady(snapshot.id);
    integration.bootMs = Math.round(performance.now() - bootStarted);
    integration.bootRxBytes = bootRxBytes(snapshot.id);
    integration.status = 'running';
    persist(plan);

    const writableScope = [...new Set(plan.lanes.flatMap((lane) => lane.paths))];
    // 레인마다 통과했던 완료 검사를 합친 결과에서 다시 돌린다. 읽지 못하면 "검사 없음"으로 넘기지 않고 통합을 멈춘다(위 try의 catch가 실패로 닫는다)
    const doneTests = integrationDoneTests(plan);
    const request = `작업 분해 통합: ${plan.request}`;
    // 서버가 레인 결과를 작업 폴더에 쓰고 터미널 턴 끝과 같은 판정으로 닫는다(ADR-224). 채팅식 실행도 모델 호출도 없다.
    // 가벼운 확인·S4·컨테이너 방식은 이 길에 실을 수 없어 위에서 멈췄다(integrationBlockReason)
    const applied = await applyServerChanges(snapshot.id, {
      request,
      writes,
      deletes: removable,
      writableScope,
      doneTests,
      // 명세 계획은 합친 결과에서도 계약 파일과 나와야 하는 파일을 본다. 고칠 에이전트가 없으므로 한 번이다
      ...(plan.planFile ? { plan: { contracts: plan.planFile.contracts, expectedFiles: plan.lanes.flatMap((lane) => lane.tasks.flatMap((task) => task.expectedFiles ?? [])), expectedChanged: false, maxAttempts: 1 } } : {}),
    });
    const appliedCheckpoint: Checkpoint | undefined = applied.checkpoint;
    // 모델을 부르지 않으므로 usage·metrics는 없다
    integration.run = { status: applied.status, durationMs: applied.durationMs };
    // 통과했는데 체크포인트가 남지 않았으면 합친 결과의 근거가 없다
    let settled: { status: string; summary: string } =
      applied.status === 'done' && applied.checkpoint === undefined ? { status: 'failed', summary: '검증은 통과했지만 합친 결과가 체크포인트로 남지 않았습니다(바뀐 파일이 없었습니다)' } : applied;
    // S4: 통합 게이트가 실패하면 통합 세션의 터미널에 수리 요청을 한 번만 보내 끝을 기다린다(공유 없이 실패 뒤에만 비용을 내는 대조군).
    // 서버가 쓰는 길은 실패하면 작업 폴더를 되돌리므로, 수리 전에 레인 결과를 미확정 변경으로 다시 써 수리 CLI가 합친(실패한) 상태에서 시작하게 한다.
    // 그 변경은 수리 실행의 턴 끝 게이트(완료 검사 포함)가 검증한다(seedServerChanges). 통과는 수리 전에 없던 새 체크포인트가 있을 때만이다
    let repairedCheckpoint: Checkpoint | undefined;
    if (applied.status !== 'done' && plan.coordination?.strategy === 'S4') {
      const before = new Set((getSnapshot(snapshot.id)?.checkpoints ?? []).map((checkpoint) => checkpoint.sha));
      await seedServerChanges(snapshot.id, { writes, deletes: removable, writableScope });
      await terminalLaneDriver.open(snapshot.id);
      const repair = await runTerminalTask(snapshot.id, repairRequest(plan, applied.summary), { writableScope, doneTests });
      let repairStatus = repair.status;
      let repairSummary = repair.summary;
      if (repair.status === 'done') {
        // 수리 전 체크포인트 집합과 견준다. 새 체크포인트가 없거나 읽지 못하면 통과가 아니다(빈 턴·옛 체크포인트를 합친 결과로 적지 않는다)
        const fresh = (getSnapshot(snapshot.id)?.checkpoints ?? []).find((checkpoint) => !before.has(checkpoint.sha));
        if (fresh) repairedCheckpoint = fresh;
        else {
          repairStatus = 'failed';
          repairSummary = '수리가 통과로 끝났지만 수리 전에 없던 새 체크포인트가 남지 않았습니다(바뀐 것이 없거나 읽지 못했습니다)';
        }
      }
      integration.repair = { attempted: true, status: repairStatus, run: { status: repairStatus, durationMs: repair.durationMs, usage: repair.usage, metrics: repair.metrics } };
      settled = { status: repairStatus, summary: repairSummary };
    }
    if (settled.status !== 'done') throw new Error(`합친 결과가 게이트를 통과하지 못했습니다: ${settled.status} ${settled.summary}`);
    // 판정이 남긴 체크포인트를 그대로 적는다(다시 읽지 않는다). 수리가 통과시켰으면 수리가 남긴 체크포인트다
    Object.assign(integration, { status: 'done', checkpoint: checkpointView(repairedCheckpoint ?? (applied.status === 'done' ? appliedCheckpoint : undefined)) });
    plan.status = 'done';
    plan.finishedAt = new Date().toISOString();
    recordMetrics(plan);
    persist(plan);
  } catch (error) {
    Object.assign(integration, { status: 'failed', error: describe(error) });
    fail(plan, `통합하지 못했습니다: ${describe(error)}`);
  } finally {
    integration.finishedAt = new Date().toISOString();
    // 통합 전에 실패했어도 레인 세션의 자원은 돌려준다. 기록과 체크포인트는 남아 다시 열 수 있다
    await stopLaneSessions(plan);
    // 끝났으면(성공 'done'·실패 둘 다) 외부 토큰을 거둔다. 실패는 fail()도 거두므로 두 번째 호출은 아무 일도 하지 않는다
    revokeAllBoardTokens(plan.id);
    // finally에서 넣은 finishedAt이 파일에 남도록 마지막으로 저장한다
    persist(plan);
  }
}

async function stopLaneSessions(plan: TaskPlanView): Promise<void> {
  await Promise.all(plan.lanes.map((lane) => (lane.sessionId ? stopSession(lane.sessionId).catch(() => {}) : undefined)));
}

/** 통합이 레인이 바꾼 파일 하나를 어떻게 읽었는지: 내용 / 레인이 지운 것 / 링크·특수 파일이라 실을 수 없는 것 */
type LaneFileRead = { kind: 'content'; content: Buffer } | { kind: 'deleted' } | { kind: 'unsupported' };

/**
 * 통합이 레인이 바꾼 파일 하나를 읽는다. 레인의 마지막 체크포인트(lane.checkpointSha)가 있으면 그 커밋에 든 파일을
 * git에서 꺼낸다 — 작업 폴더의 지금 파일이 아니라 커밋된 값이라, 레인이 끝난 뒤에도 그 칸의 터미널이 살아 있어
 * 파일을 프로젝트 밖 비밀 파일을 가리키는 링크로 바꿔도 그 내용을 읽어 통합 체크포인트에 싣지 않는다(이슈 #744).
 * 옛 계획(checkpointSha 없음)은 작업 폴더에서 링크를 따라가지 않고 읽는다(readProjectFileSync — 마지막 요소뿐 아니라
 * 상위 폴더가 링크여도 거절한다. `src` 폴더를 바깥 링크로 바꾸면 O_NOFOLLOW만으로는 그 너머를 읽었다). 어느 쪽이든
 * 그 시점에 파일이 없으면 지운 것으로 본다
 */
async function readLaneFile(lane: TaskPlanLaneView, file: string): Promise<LaneFileRead> {
  const workDir = lane.workDir!;
  if (lane.checkpointSha) {
    const blob = await new CheckpointStore(workDir).blobAt(file, lane.checkpointSha);
    if (blob.kind === 'missing') return { kind: 'deleted' };
    if (blob.kind === 'unsupported') return { kind: 'unsupported' };
    return { kind: 'content', content: blob.content };
  }
  // 상한 없는 읽기 — 크기 초과는 아래 통합 쪽의 크기 검사가 "링크·서브모듈"이 아니라 제 문구로 알리게 한다
  // 파일 목록이 프로젝트 폴더 기준이므로 같은 폴더에서 읽는다(모노레포 하위 폴더 세션, #1343)
  const read = readProjectFileSync(await new CheckpointStore(workDir).projectRoot(), file, Number.POSITIVE_INFINITY);
  if (read.kind === 'missing') return { kind: 'deleted' };
  if (read.kind === 'irregular') return { kind: 'unsupported' };
  return { kind: 'content', content: Buffer.from(read.content, 'utf8') };
}

/**
 * commandcode·opencode 모드는 세션 모델을 고른 모델(`JANGSEUNG_CMD_MODEL`·`JANGSEUNG_OPENCODE_MODEL`)이나 세션 선택에서 정한다.
 * 계획의 `modelId`(`local-cli-commandcode:...` 같은 기록용 id)를 세션 모델로 넘기면 그 값이 CLI `-m`으로 나가므로 넘기지 않는다.
 *
 * 로컬 Claude Code 계획의 기록용 id(`local-cli:sonnet`)는 그 자체로는 실제 모델 이름이 아니다 — 접두어가 붙은 채로
 * 세션에 넘기면 sessions.ts의 cliModelOverride가 "계획 기록용 id"로 보고 걸러내 서버 기본으로 떨어진다(레인·통합 세션이
 * 계획과 다른 모델로 도는 버그였다). planModelAlias로 접두어를 뗀 실제 별칭(sonnet 등)만 세션에 넘긴다.
 */
function sessionModelOption(plan: TaskPlanView): { modelId?: string; effort?: Effort } {
  // 터미널 레인의 통합은 스크립트 턴이라 모델을 부르지 않는다 — 모델 옵션을 넘기지 않는다
  if (plan.runner === 'terminal') return {};
  const mode = readEnv(process.env, 'JANGSEUNG_MODE')?.trim();
  if (mode === 'commandcode' || mode === 'opencode') return {};
  const resolved = planModelAlias(plan.modelId);
  return { ...(resolved ? { modelId: resolved } : {}), ...(plan.effort ? { effort: plan.effort } : {}) };
}

/**
 * 레인 세션을 만들 때의 옵션. 레인 작업이 backend·model을 실었으면 그것으로 세션을 만든다(레인마다 다른 백엔드).
 * 없으면 기존처럼 계획의 modelId·effort와 서버 모드를 쓴다. 한 레인의 작업은 planLanes가 backend·model이 같도록 보장한다.
 */
function laneSessionOption(plan: TaskPlanView, lane: TaskPlanLaneView): { modelId?: string; effort?: Effort; backend?: string; accountId?: string } {
  // 고른 계정은 그 계정의 CLI로 띄운다(#893). 계정은 레인 AI의 계정이라 백엔드도 함께 넘긴다
  const account = lane.accountId && lane.backend ? { backend: lane.backend, accountId: lane.accountId } : undefined;
  // 카드 계획의 터미널 레인은 모델 옵션을 넘기지 않는다(그 레인의 CLI가 모델을 정한다)
  if (plan.runner === 'terminal' && plan.source === 'cards') return account ?? {};
  if (plan.runner === 'terminal') {
    // 모델·고정 계획의 터미널 레인: 레인이 고른 backend·model을 넘기고, 모델은 CLI를 처음 띄울 때 --model로 간다(terminalModel).
    // 고른 모델이 없으면 모델 계획의 계획 별칭을 넘긴다(채팅 레인과 같은 모델). 고정 계획의 modelId는 기록용이라 넘기지 않는다.
    // 계획 별칭은 claude 계열의 이름이라 다른 백엔드(레인이 codex를 고른 경우)에는 넘기지 않는다
    const head = lane.tasks[0];
    const backend = head?.backend ?? lane.backend;
    const alias = !plan.preset && plan.modelId.startsWith(LOCAL_CLI_MODEL_PREFIX) && (backend === undefined || backend === 'claude-code') ? planModelAlias(plan.modelId) : '';
    const model = head?.model ?? lane.model ?? (alias || undefined);
    return { ...(backend ? { backend } : {}), ...(model ? { modelId: model } : {}), ...(account ? { accountId: account.accountId } : {}) };
  }
  const option = laneModelOption(plan, lane);
  return account ? { ...option, accountId: account.accountId } : option;
}

function laneModelOption(plan: TaskPlanView, lane: TaskPlanLaneView): { modelId?: string; effort?: Effort; backend?: string } {
  const head = lane.tasks[0];
  const backend = head?.backend;
  if (!backend) return sessionModelOption(plan);
  // 레인이 고른 노력 단계가 있으면 그 값을, 없으면 계획 기본(plan.effort)을 쓴다(지금까지의 동작과 같다, #398)
  const effort = lane.effort ?? plan.effort;
  // api는 모델 레지스트리 id를, commandcode·opencode는 그 CLI의 모델 id를 세션에 넘긴다. claude-code·codex도 고른 모델을 세션에 실어
  // 러너가 그 값을 쓰게 한다(없으면 환경 변수 = 계획 기본)
  if (backend === 'commandcode' || backend === 'opencode') return { backend, ...(head.model ? { modelId: head.model } : {}) };
  if (backend === 'api') return { backend, modelId: head.model ?? plan.modelId, ...(effort ? { effort } : {}) };
  return { backend, ...(head.model ? { modelId: head.model } : {}), ...(effort ? { effort } : {}) };
}

/**
 * 계획이 세션의 "나눠서 병렬로 하기"로 만들어졌으면(sourceSessionId) 레인·통합 세션이 프로젝트 원본이 아니라
 * 그 세션의 최신 체크포인트에서 시작하게 한다(ADR-096). 세션에서 시작하지 않은 계획(화면의 "계획 만들기" 탭)은
 * sourceSessionId가 없어 빈 객체를 돌려주고, createSession은 지금처럼 프로젝트 원본에서 시작한다.
 */
function seedFromSessionOption(plan: TaskPlanView): { seedFromSessionId?: string } {
  return plan.sourceSessionId ? { seedFromSessionId: plan.sourceSessionId } : {};
}

function taskRequest(plan: TaskPlanView, lane: TaskPlanLaneView, index: number): string {
  const task = lane.tasks[index]!;
  if (plan.planFile) return planFileRequest(plan, plan.planFile, lane, index);
  const previous = lane.tasks.slice(0, index).map((item) => `- ${item.title}`).join('\n');
  let request = `${task.request}

[작업 분해] 전체 요청: ${plan.request}
이 작업이 파일을 쓸 수 있는 경로: ${task.paths.join(', ')} (그 밖의 쓰기는 실행기가 막습니다)${previous ? `\n같은 작업 공간에서 먼저 끝난 작업:\n${previous}` : ''}`;
  // 조율을 켠 실행에서만 요청 끝에 한 줄을 더한다. 도구는 실행기가 알아서 목록에 넣는다
  const guidance = coordinationGuidance(plan.coordination?.strategy);
  if (guidance) request = `${request}\n${guidance}`;
  // 카드에 완료 명령이 있으면 그 카드의 실행 동안 게이트의 test 단계에 더해진다는 것을 알린다
  if (task.doneCommand) request = `${request}\n완료 조건: 플랫폼이 턴의 끝에 \`${task.doneCommand}\`(${task.doneService})을 돌려 통과해야 체크포인트를 남깁니다.`;
  return request;
}

/** 이 작업에 걸 완료 검사(gate의 workflow.tests에 넣을 꼴). 카드에 완료 명령이 없으면 빈 배열 */
function taskDoneTests(task: TaskPlanTaskView): TaskCardDone[] {
  return task.doneCommand && task.doneService ? [{ name: `done-${task.id}`, service: task.doneService, command: ['sh', '-c', task.doneCommand] }] : [];
}

/**
 * 통합 게이트에 넘길 완료 검사: 모든 레인·작업의 완료 검사를 모은다. 같은 검사(서비스와 명령이 모두 같은 것)는 한 번만 남긴다 —
 * 이름(`done-작업id`)은 작업마다 달라 비교에 쓰지 않는다. 명령 한 글자라도 다르면 다른 검사다.
 * 작업에 완료 명령과 서비스 중 한쪽만 있거나 명령이 비어 있으면 읽지 못한 것이다: 건너뛰면 레인에서 통과한 검사가 통합에서 조용히 빠지므로 던진다
 */
function integrationDoneTests(plan: TaskPlanView): TaskCardDone[] {
  const seen = new Set<string>();
  const tests: TaskCardDone[] = [];
  for (const lane of plan.lanes) {
    if (!Array.isArray(lane.tasks)) throw new Error(`${lane.id}의 작업 기록이 없어 완료 검사를 모을 수 없습니다`);
    for (const task of lane.tasks) {
      const hasCommand = task.doneCommand !== undefined;
      const hasService = task.doneService !== undefined;
      if (!hasCommand && !hasService) continue;
      if (!hasCommand || !hasService || task.doneCommand!.trim() === '' || task.doneService!.trim() === '') {
        throw new Error(`${lane.id}의 작업 ${task.id}는 완료 검사를 읽을 수 없어(명령 또는 서비스가 비어 있습니다) 통합 검증에서 다시 돌릴 수 없습니다`);
      }
      for (const test of taskDoneTests(task)) {
        const key = JSON.stringify([test.service, test.command]);
        if (seen.has(key)) continue;
        seen.add(key);
        tests.push(test);
      }
    }
  }
  return tests;
}

/** 사람이 쓴 계획에 요청 글이 없을 때 쓸 한 줄(#B6a 수정 2-3). 작업 제목들을 · 로 잇고, 200자를 넘으면 자르고 …를 붙인다 */
function titlesRequest(label: string, tasks: ReadonlyArray<{ title: string }>): string {
  const text = `${label}: ${tasks.map((task) => task.title).join(' · ')}`;
  return text.length > 200 ? `${text.slice(0, 200)}…` : text;
}

/**
 * 명세 파일의 작업을 에이전트에게 주는 글. 실행기가 막거나 확인하는 것과 지켜 주기를 바라는 것을 나눠 적는다.
 * 에이전트가 확인되는 것을 미리 알아야 헛된 시도를 덜 하고, 바라는 것을 강제되는 규칙으로 오해하지 않는다
 */
function planFileRequest(plan: TaskPlanView, file: NonNullable<TaskPlanView['planFile']>, lane: TaskPlanLaneView, index: number): string {
  const task = lane.tasks[index]!;
  const tell = task.tell ?? { context: [], steps: [], avoid: [] };
  const others = plan.lanes.flatMap((other) => (other.id === lane.id ? [] : other.tasks.map((item) => item.title)));
  const sections: Array<[string, string[]]> = [
    ['먼저 읽을 파일', tell.context.map((item) => `- ${item}`)],
    ['이 차례로 합니다', tell.steps.map((item, at) => `${at + 1}. ${item}`)],
    ['하지 않습니다', tell.avoid.map((item) => `- ${item}`)],
    ['같은 작업 공간에서 먼저 끝난 작업', lane.tasks.slice(0, index).map((item) => `- ${item.title}`)],
    ['다른 작업 공간에서 함께 도는 작업(여기서 하지 않습니다)', others.map((item) => `- ${item}`)],
    [
      '실행기가 막거나 확인하는 것. 하나라도 어긋나면 끝난 것이 아닙니다',
      [
        `- 고쳐도 되는 경로: ${task.paths.join(', ')}`,
        ...(file.contracts.length > 0 ? [`- 고치면 안 되는 계약 파일: ${file.contracts.map((contract) => contract.path).join(', ')}`] : []),
        ...((task.expectedFiles ?? []).length > 0 ? [`- 나와야 하는 파일${task.doneCommand === undefined ? '(이번 작업에서 만들거나 고쳐야 합니다)' : ''}: ${task.expectedFiles!.join(', ')}`] : []),
        ...(task.doneCommand ? [`- 완료 명령: ${task.doneService} 서비스에서 \`${task.doneCommand}\`가 통과해야 합니다`] : []),
        `- 시도: ${task.maxAttempts ?? DEFAULT_MAX_ATTEMPTS}번까지. 그 안에 통과하지 못하면 사람에게 넘깁니다`,
      ],
    ],
  ];
  return [`[명세 ${file.id}/${task.id}] ${task.title}`, '', task.request.trim(), ...sections.flatMap(([title, lines]) => (lines.length > 0 ? ['', `${title}:`, ...lines] : []))].join('\n');
}

function coordinationGuidance(strategy: TaskPlanStrategy | undefined): string | undefined {
  switch (strategy) {
    case 'S2':
      return '[조율] 시작 전에 read_notes로 공유된 계약을 확인하세요';
    case 'S3':
      // 레인이 시작 직후 read_notes부터 부르면 상대 레인이 계약을 내기 전이라 빈 결과를 받는다(E11, 이슈 #393).
      // 게시가 먼저여야 상대가 읽을 때 빈손이 되지 않는다 — 읽기보다 게시를 앞세우도록 순서를 명시한다
      return '[조율] 다른 레인과 맞물리는 인터페이스가 있으면 read_notes보다 먼저 post_note(contract)로 게시하세요. 그다음 시작 전과 끝내기 전에 read_notes로 다른 레인의 계약을 확인하고, 아직 게시 전이라는 안내가 오면 잠시 뒤 다시 read_notes를 부르세요';
    case 'S5':
      return '[조율] 시작 전에 read_notes로 다른 레인의 검증 실패를 확인하세요';
    case 'S6':
      return '[조율] 다른 레인의 진행 트레이스가 fact 메모로 계속 게시됩니다. 시작 전과 파일을 바꾸기 전에 read_notes로 읽고, 상대가 이미 정한 이름·모양과 모순되지 않게 하세요';
    case 'S7':
      return '[조율] 당신의 메모는 다른 레인에 직접 보이지 않습니다. 다른 레인과 맞물리는 인터페이스와 진행 사실을 post_note(contract·fact)로 짧게 게시하면 조정자가 요약해 중계합니다. 시작 전과 끝내기 전에 read_notes로 조정자의 중계를 확인하세요';
    default:
      // S4는 공유 없음. 레인에는 아무것도 넘기지 않는다
      return undefined;
  }
}

/**
 * 레인 작업 요청에 넘길 게시판 접근. 레인 id와 작업 id로 신원을 고정하고, 쓰기 여부는 전략이 정한다.
 * S4(공유 없음)이거나 게시판이 없으면 넘기지 않아 도구 목록이 지금과 같다.
 */
function laneBoard(plan: TaskPlanView, lane: TaskPlanLaneView, taskId: string): BoardAccess | undefined {
  const board = boards.get(plan.id);
  const strategy = plan.coordination?.strategy;
  if (!board || !strategy || strategy === 'S4') return undefined;
  const redactor = redactors.get(plan.id);
  // 모델이 쓴 본문·refs는 계획 기록과 화면에 남는다. 게시 전에 프로젝트 시크릿 값을 가린다(가림 형식은 샌드박스와 같다)
  const redact = (text: string) => (redactor ? redactor.redact(text) : text);
  return {
    lane: lane.id,
    task: taskId,
    modelWrites: board.modelWrites,
    // 계층 구조의 같은 그룹 비교(note.group === reader.group)가 성립하도록, 읽을 때와 같은 기준(laneGroup)으로 그룹을 넣는다
    post: (input) => {
      const group = laneGroup(lane);
      return board.post(
        { kind: input.kind, body: redact(input.body), ...(input.refs ? { refs: input.refs.map(redact) } : {}), ...(group !== undefined ? { group } : {}) },
        { lane: lane.id, task: taskId, by: 'model' },
      );
    },
    read: (options) => {
      const result = board.read({ lane: lane.id, group: laneGroup(lane) }, options);
      // 읽기 통계도 화면·지표에 남도록 스냅샷을 갱신한다(저장은 다음 상태 전이가 한다)
      syncBoard(plan, board);
      const notice = contractNotice(plan, lane, board);
      return notice ? { ...result, notice } : result;
    },
  };
}

/** 계층 구조에서 같은 그룹으로 묶는 기준: 레인의 첫 쓰기 범위. 병렬 레인의 범위는 겹치지 않으므로 서로 다른 그룹이 된다 */
function laneGroup(lane: TaskPlanLaneView): string | undefined {
  return lane.paths[0];
}

/**
 * S3에서 다른 레인이 아직 계약을 게시하지 않았으면 그 사실을 안내로 덧붙인다(E11, 이슈 #393, ADR-116).
 * 하드 배리어가 아니라 안내다 — 레인 실행을 막지 않고, 다시 읽을지는 모델이 정한다. 레인이 또 read_notes를
 * 부르면 그때 게시판 상태를 다시 보므로 이 함수는 상태를 따로 들고 있지 않다(매번 다시 계산한다).
 *
 * topology와는 무관하게 계획의 전체 레인 집합으로 판단한다 — star에서 상대 메모를 못 읽는 레인도
 * "상대가 아직 게시 전"이라는 사실 자체는 알아야 한다(쳐낼 메모가 없는 것과 아직 없는 것은 다르다).
 *
 * S2는 플랫폼이 레인을 돌리기 전에 계약을 미리 게시하므로(attachCoordination이 동기로 끝난다) 이 경쟁이
 * 생기지 않는다. S4·S5는 레인이 계약을 쓰지 않는다. 그래서 S3에서만 본다.
 */
function contractNotice(plan: TaskPlanView, lane: TaskPlanLaneView, board: Board): string | undefined {
  if (plan.coordination?.strategy !== 'S3') return undefined;
  const posted = board.contractAuthors();
  const waiting = plan.lanes.filter((other) => other.id !== lane.id && !posted.has(other.id)).map((other) => other.id);
  if (waiting.length === 0) return undefined;
  return `[조율] ${waiting.join(', ')}가 아직 계약을 게시하지 않았습니다. 작업을 시작하기 전에 잠시 뒤 read_notes를 한 번 더 호출하세요`;
}

/**
 * S6: 레인 세션의 진행 트레이스를 턴 단위 fact 메모로 게시한다(모델 본문·도구 요약, 시크릿 가림).
 * 게시는 플랫폼 명의다 — 레인의 post_note는 꺼져 있고(modelWrites=false), 플랫폼 메모는 어느 topology에서도 읽힌다.
 */
function attachTracePoster(plan: TaskPlanView, lane: TaskPlanLaneView, sessionId: string): () => void {
  const board = boards.get(plan.id);
  if (!board) return () => {};
  const redactor = redactors.get(plan.id);
  const clip = (text: string, max: number) => (text.length > max ? `${text.slice(0, max)}…` : text);
  let parts: string[] = [];
  const unsubscribe = subscribe(sessionId, (event) => {
    if (event.type !== 'agent') return;
    const agentEvent = event.event;
    if (agentEvent.type === 'text' && agentEvent.text.trim()) {
      parts.push(clip(agentEvent.text.trim(), 400));
    } else if (agentEvent.type === 'tool_call') {
      parts.push(`→ ${agentEvent.name} ${clip(JSON.stringify(agentEvent.input ?? {}), 160)}`);
    } else if (agentEvent.type === 'tool_result') {
      parts.push(`← ${agentEvent.name} ${agentEvent.ok ? 'ok' : '실패'} ${clip(agentEvent.content, 240)}`);
    } else if (agentEvent.type === 'turn_usage' && parts.length > 0) {
      const body = `[trace ${lane.id} t${agentEvent.turn}]\n${clip(parts.join('\n'), 7000)}`;
      parts = [];
      board.post(
        { kind: 'fact', body: redactor ? redactor.redact(body) : body, refs: lane.tasks[0]?.paths ? [...lane.tasks[0].paths] : [] },
        { lane: lane.id, by: 'platform' },
      );
    }
  });
  return unsubscribe;
}

/** S7 중계 주기. 너무 짧으면 중계 호출이 토큰을 낭비하고, 너무 길면 레인이 빈손으로 기다린다 */
const RELAY_INTERVAL_MS = 8000;
/** S7 중계 호출 상한. 벤치 과제 기준 넉넉한 값이고, 루프 폭주를 막는 마지막 울타리다 */
const RELAY_MAX_CALLS = 24;
/** 연속 실패가 이 수에 닿으면 중계를 포기한다(기록은 남긴다) — 네트워크 장애가 레인 시간을 늘리지 않게 */
const RELAY_MAX_CONSECUTIVE_FAILURES = 3;

/**
 * S7: 조정자 중계. 레인이 게시한(모델 명의) 메모를 주기적으로 모아 계획 모델에게 요약을 받고,
 * 플랫폼 명의로 재게시한다 — star에서 레인은 서로를 직접 보지 못하고 중계만 읽는다(Anthropic 오케스트레이터 패턴).
 * 사용량은 plan.orchestrator에 누적한다(계획·계약 호출과 같은 합산 규칙).
 */
function startOrchestratorRelay(plan: TaskPlanView): { stop: () => void; finished: Promise<void> } {
  const board = boards.get(plan.id);
  const project = planProjects.get(plan.id);
  let stopped = false;
  const stop = () => {
    stopped = true;
  };
  if (!board || !project) {
    console.error(`[b-studio] S7 중계를 시작하지 못했습니다: board=${Boolean(board)} project=${Boolean(project)}`);
    return { stop, finished: Promise.resolve() };
  }
  const ask = plannerAskFor(plan, project);
  const relayed = new Set<string>();
  let consecutiveFailures = 0;
  const finished = (async () => {
    // 계획이 실패·타임아웃으로 끝나면 stop()이 안 불려도 스스로 멈춘다(스모크에서 좀비 중계가 다음 실행까지 살아남았다)
    while (!stopped && plan.status === 'running' && (plan.orchestrator?.calls ?? 0) < RELAY_MAX_CALLS) {
      await new Promise((resolve) => setTimeout(resolve, RELAY_INTERVAL_MS));
      if (stopped || plan.status !== 'running') break;
      const fresh = board
        .read({ lane: 'plan' })
        .notes.filter((note) => note.author.by === 'model' && !relayed.has(note.id));
      if (fresh.length === 0) continue;
      for (const note of fresh) relayed.add(note.id);
      const listing = fresh.map((note) => `- [${note.kind}] (${note.author.lane}) ${note.body}`).join('\n');
      try {
        const started = performance.now();
        const answer = await ask(
          {
            system:
              '너는 병렬 작업 레인 사이의 조정자다. 레인들은 서로의 메모를 직접 보지 못한다. ' +
              '아래 메모에서 다른 레인이 작업을 맞추는 데 필요한 사실(인터페이스 이름·모양·경로·진행 상태)만 뽑아 간결한 한국어로 재서술하라. 추측은 쓰지 마라.',
            user: listing,
          },
          undefined,
        );
        const durationMs = Math.round(performance.now() - started);
        const current = plan.orchestrator ?? {
          calls: 0,
          usage: { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 },
          durationMs: 0,
        };
        plan.orchestrator = {
          calls: current.calls + 1,
          usage: {
            inputTokens: current.usage.inputTokens + answer.usage.inputTokens,
            outputTokens: current.usage.outputTokens + answer.usage.outputTokens,
            cacheReadTokens: current.usage.cacheReadTokens + answer.usage.cacheReadTokens,
            cacheWriteTokens: current.usage.cacheWriteTokens + answer.usage.cacheWriteTokens,
          },
          durationMs: current.durationMs + durationMs,
        };
        persist(plan);
        board.post({ kind: 'fact', body: `[중계]\n${answer.text.trim().slice(0, 1800)}`, refs: [] }, { lane: 'plan', by: 'platform' });
        consecutiveFailures = 0;
      } catch (error) {
        // 중계 한 번의 실패로 레인을 멈추지 않는다. 실패는 기록해 측정에서 보이게 한다
        consecutiveFailures += 1;
        console.error(`[b-studio] S7 중계 호출 실패(계획 ${plan.id}, 연속 ${consecutiveFailures})`, error);
        if (consecutiveFailures >= RELAY_MAX_CONSECUTIVE_FAILURES) {
          console.error(`[b-studio] S7 중계를 포기합니다(계획 ${plan.id}) — 레인은 중계 없이 계속 돈다`);
          break;
        }
      }
    }
  })();
  return { stop, finished };
}

/** S5: 레인 세션 기록에서 검증 실패 서명을 뽑아 플랫폼 이름으로 게시한다 */
function postFailures(plan: TaskPlanView, lane: TaskPlanLaneView, sessionId: string): void {
  const board = boards.get(plan.id);
  if (!board) return;
  for (const note of failureNotesFromEvents(readSessionEvents(sessionId))) {
    board.post({ kind: 'failure', body: note.body, refs: note.refs }, { lane: lane.id, by: 'platform' });
  }
}

/** 세션 기록을 다시 보내 주는 subscribe를 등록→즉시 해제해 통째로 읽는다. 읽기 실패는 빈 배열로 둔다 */
function readSessionEvents(sessionId: string): StudioEvent[] {
  const events: StudioEvent[] = [];
  try {
    const unsubscribe = subscribe(sessionId, (event) => events.push(event));
    unsubscribe();
  } catch {
    // 없는 세션이거나 기록을 읽지 못하면 서명도 없다
  }
  return events;
}

/** 기동 직후 세션 스냅샷이 읽은 수신 바이트 합. 못 읽었으면 undefined */
function bootRxBytes(sessionId: string): number | undefined {
  const network = getSnapshot(sessionId)?.bootNetwork;
  return network ? network.reduce((sum, entry) => sum + entry.rxBytes, 0) : undefined;
}

/** 먼저 띄운 레인의 첫 응답을 기다린다(#1317). 그 레인을 사람이 취소했거나 기다리는 동안 이 세션이 멈췄으면 던져 띄우지 않는다 */
async function waitForTurn(plan: TaskPlanView, lane: TaskPlanLaneView, sessionId: string, wait: StartGate['wait']): Promise<void> {
  lane.waiting = WAIT_FIRST_RESPONSE_NOTE;
  persist(plan);
  const outcome = await wait();
  delete lane.waiting;
  if (outcome === 'cancelled') throw new Error(FIRST_CANCELLED_NOTE);
  const status = getSnapshot(sessionId)?.status;
  if (status === 'stopped' || status === 'failed') throw new Error(`먼저 띄운 세션을 기다리는 동안 세션 ${sessionId}이 멈춰 시작하지 않았습니다 (${status})`);
}

function waitForReady(sessionId: string): Promise<void> {
  return waitForEvent(
    sessionId,
    () => {
      const snapshot = getSnapshot(sessionId);
      if (snapshot?.status === 'ready') return { done: true };
      // 원인(샌드박스 기동 실패, 포트·자원 부족 등)을 그대로 남겨야 레인·통합 실패를 코드 문제와 환경 문제로 나눌 수 있다
      if (snapshot?.status === 'failed' || snapshot?.status === 'stopped') {
        return { done: true, error: `세션 ${sessionId}을 준비하지 못했습니다 (${snapshot.status}${snapshot.error ? `: ${snapshot.error}` : ''})` };
      }
      return { done: false };
    },
    BOOT_TIMEOUT_MS,
  );
}

/** S4: 통합 게이트 실패를 통합 세션의 CLI에 되돌려 준다. 원래 요청 + 실패 요약 + 쓰기 범위 안에서 고치라는 지시 */
function repairRequest(plan: TaskPlanView, summary: string): string {
  return `${plan.request}

[조율] 레인 ${plan.lanes.length}개의 결과를 합친 뒤 검증이 실패했습니다: ${summary}
쓰기 범위 안에서 고쳐 검증을 다시 통과시키세요.`;
}

async function waitForEvent(sessionId: string, check: () => { done: boolean; error?: string }, timeoutMs: number): Promise<void> {
  const started = Date.now();
  for (;;) {
    const result = check();
    if (result.error) throw new Error(result.error);
    if (result.done) return;
    if (Date.now() - started > timeoutMs) throw new Error(`세션 ${sessionId}이 ${Math.round(timeoutMs / 60_000)}분 안에 끝나지 않았습니다`);
    await new Promise((resolve) => setTimeout(resolve, 1_000));
  }
}

function checkpointView(checkpoint: Checkpoint | undefined): TaskPlanCheckpointView | undefined {
  return checkpoint ? { sha: checkpoint.sha, shortSha: checkpoint.shortSha, files: checkpoint.files } : undefined;
}

function fail(plan: TaskPlanView, error: string): void {
  plan.status = 'failed';
  plan.error = error;
  plan.finishedAt = new Date().toISOString();
  for (const lane of plan.lanes) {
    if (lane.status === 'queued') lane.status = 'skipped';
    for (const task of lane.tasks) if (task.status === 'queued') task.status = 'skipped';
  }
  revokeAllBoardTokens(plan.id);
  recordMetrics(plan);
  persist(plan);
}

/** 계획 전체 지표를 기록한다. 이 계산이 예외를 던져도 계획의 상태 전이를 바꾸면 안 된다 */
function recordMetrics(plan: TaskPlanView): void {
  try {
    plan.metrics = summarizeTaskPlan(plan);
  } catch (error) {
    console.error('[b-studio] 작업 계획 지표를 계산하지 못했습니다', error);
  }
}

/** 통합이 레인 세션 없이 결과를 다시 읽으려면 작업 폴더와 바꾼 파일 기록이 있어야 한다 */
function hasResultRecord(lane: TaskPlanLaneView): boolean {
  return Boolean(lane.workDir && lane.changedFiles);
}

function ensureLoaded(): void {
  if (planStore.loaded) return;
  planStore.loaded = true;
  try {
    for (const name of readdirSync(root())) {
      if (!name.endsWith('.json')) continue;
      try {
        const parsed = JSON.parse(readFileSync(path.join(root(), name), 'utf8')) as TaskPlanView;
        if (!parsed?.id || !Array.isArray(parsed.lanes)) continue;
        // 서버가 재시작되면 진행 중이던 계획은 이어서 돌릴 수 없다. 끝나지 않은 채 멈춘 것으로 남긴다.
        // 승인 대기(awaiting_approval)는 진행 중이 아니므로 그대로 두고, 서버가 다시 떠도 승인을 기다린다
        if (parsed.status === 'planning' || parsed.status === 'running' || parsed.status === 'integrating') {
          // 레인이 모두 끝나 통합만 남았으면 샌드박스가 사라져도 통합만 다시 시도할 수 있게 남긴다.
          // 다만 그 결과를 다시 읽을 기록(작업 폴더·바꾼 파일)이 레인마다 있어야 한다. 기록이 없으면 이어서 할 수 없는데 안내만 하면 누를 때마다 실패한다
          // 명세 파일의 계획은 확인된 작업 다음부터 이어서 돌 수 있다
          const resumable = parsed.source === 'file' && parsed.lanes.length > 0;
          const allLanesDone = parsed.lanes.length > 0 && parsed.lanes.every((lane) => lane.status === 'done');
          if (resumable) {
            parsed.status = 'interrupted';
            parsed.error = '스튜디오가 다시 시작돼 멈췄습니다. 확인된 작업은 남아 있고 그다음부터 이어서 돌릴 수 있습니다.';
            for (const lane of parsed.lanes) {
              if (lane.status === 'done') continue;
              lane.status = 'failed';
              lane.error ??= '스튜디오가 다시 시작돼 멈췄습니다';
              for (const task of lane.tasks) if (task.status !== 'done') task.status = task.status === 'queued' || task.status === 'skipped' ? 'skipped' : 'failed';
            }
          } else if (allLanesDone && parsed.integration?.status !== 'done') {
            if (parsed.lanes.every(hasResultRecord)) {
              parsed.status = 'interrupted';
              parsed.error = '스튜디오가 다시 시작됐습니다. 레인 결과는 남아 있으니 통합을 다시 시도할 수 있습니다.';
            } else {
              parsed.status = 'failed';
              parsed.error = '스튜디오가 다시 시작됐고 레인 결과 기록이 없어 이어서 할 수 없습니다';
            }
          } else {
            parsed.status = 'failed';
            parsed.error = '스튜디오가 다시 시작돼 진행 중이던 작업 계획을 멈췄습니다';
          }
        }
        // 채팅식으로 만든 옛 계획(runner 없음)은 승인을 기다리던 것도 레인을 돌릴 길이 없다. 기록으로만 남기고 닫는다
        if (parsed.status === 'awaiting_approval' && parsed.runner !== 'terminal') {
          parsed.status = 'failed';
          parsed.error = '채팅식으로 만든 옛 계획은 더 이상 실행할 수 없어 닫았습니다. 새로 만드세요';
        }
        plans.set(parsed.id, parsed);
      } catch {
        // 손상된 기록 하나 때문에 다른 계획을 못 보게 하지 않는다
      }
    }
  } catch {
    // 아직 기록 폴더가 없다
  }
}

function persist(plan: TaskPlanView): void {
  const directory = root();
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  writeDurableSync(path.join(directory, `${plan.id}.json`), JSON.stringify(plan, null, 2), { mode: 0o600 });
}

function root(): string {
  return path.resolve(readEnv(process.env, 'JANGSEUNG_TASK_PLANS_DIR') ?? pickCachePath(homedir(), 'task-plans'));
}

function clone(plan: TaskPlanView): TaskPlanView {
  return structuredClone(plan);
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
