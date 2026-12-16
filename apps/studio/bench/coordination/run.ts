/**
 * 협업 벤치마크 실행기.
 *
 * 작업 분해의 두 전략(S0 직렬화 / S1 격리 병렬)을 같은 과제·같은 모델로 반복 실행해 원자료를 남긴다.
 * 운영 코드(apps/studio/lib, packages)는 고치지 않고, e2e처럼 환경 변수를 세운 뒤 서버 내부 함수를 dynamic import로 부른다.
 * 사람 승인 게이트는 그대로 지난다(approveTaskPlan을 직접 부른다). 새 HTTP 라우트나 우회 경로를 만들지 않는다.
 *
 * 백엔드(--backend, --dry가 아니면 필수):
 *   openai      유료 API. BENCH_UPSTREAM_* 환경 변수와 로컬 프록시를 쓴다. --dry는 이 백엔드의 가짜 상류다
 *   claude-code 본인 PC에 로그인된 Claude 구독 CLI. 프록시·상류를 띄우지 않고, 계획도 모델에게 받지 않는다(presetPlan)
 *   codex       본인 PC에 ChatGPT로 로그인된 Codex CLI. claude-code와 같지만 모델은 계정 기본값을 쓸 수 있다
 *   commandcode 본인 PC에 로그인된 Command Code CLI. claude-code와 같지만 모델을 고를 수 있고 무료 모델로 비용 없이 돌릴 수 있다
 *   opencode    본인 PC에 설치된 OpenCode CLI. --model이 필수다(무료 Zen 모델은 b-studio 구성에서 거절된다)
 *
 *   pnpm bench:coordination --dry
 *   BENCH_UPSTREAM_BASE_URL=... BENCH_UPSTREAM_API_KEY=... BENCH_UPSTREAM_MODEL=... pnpm bench:coordination --backend openai
 *   pnpm bench:coordination --backend claude-code --model sonnet
 *   pnpm bench:coordination --backend codex
 *   pnpm bench:coordination --backend commandcode --model poolside/laguna-s-2.1-free --free-only
 *   pnpm bench:coordination --backend opencode --model <로그인한 제공자의 모델>
 */
import { spawnSync } from 'node:child_process';
import { appendFile, cp, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { runAcceptance, type AcceptanceResult } from './acceptance';
import { concurrencyLabel, parseArgs, parseTopology, resolveConcurrency, selectStrategies } from './args';
import { runConcurrent } from './concurrent-run';
import {
  assertContractsBackend,
  assertContractsStrategy,
  assertCoordinationBackend,
  assertTerminalBench,
  assertPlainBaselineBackend,
  cliBackendsInUse,
  parseLaneBackends,
  planModelId,
  resolveBackend,
  resolveContractsSource,
  resolveRateLimitPolicy,
  resolveSelfCheck,
  resolveVerify,
  sessionBackendOf,
  verifyNotice,
  type Backend,
  type BenchLaneGroup,
  type BenchVerify,
  type ContractsSource,
} from './backends';
import { classify } from './classify';
import { claudeCodeContractAsk } from './contracts';
import {
  handoffEventsTrusted,
  handoffTestFor,
  installHandoff,
  readFileState,
  resolveHandoff,
  runReportsFromEvents,
  summarizeHandoff,
  unknownHandoff,
  withHandoffAsk,
  type HandoffChoice,
  type InstalledHandoff,
} from './handoff';
import { startDryProvider } from './dry-provider';
import { envFailureAbortMessage, envFailuresExceeded, nextEnvFailureStreak, resolveMaxEnvFailures } from './env-guard';
import { evaluateMemoryGuard, memoryGuardMessage, parseDockerMemTotalMb, perRunMemoryMb, sumDockerStatsMb } from './memory-guard';
import { runPlainBaseline, type PlainBaselineResult } from './plain-baseline';
import { startProxy, type ProxyHandle } from './proxy';
import { redact } from './redact';
import { laneTaskRow, summarize, type BenchEscalation, type BenchHandoffRow, type BenchLaneRow, type BenchRow } from './summary';
import { BENCH_TASKS, integrationChecksFor, missingCoordinationTools, planFor, STRATEGY_LABELS, type BenchTask, type LaneBackends, type PlannedPlan, type Strategy } from './tasks';
import { loadProject } from '@jangseung/spec';
import { contractAskFromClient, planLanes, planLimitsFromEnv, requestLaneContracts, type ContractAsk, type LaneContractsResult } from '@jangseung/agent';
import { planBriefsFromEvents, signatureKey, traceFromEvents, type LaneTrace, type PlanBriefRecord } from './trace';
import type { AgentUsage, SelfCheckMode, Topology } from '@jangseung/agent';
import { costForUsageByModel, parsePriceTable, type TokenPrices } from '../../lib/token-types';
import type { SessionSnapshot, StudioEvent } from '../../lib/studio-events';
import type { TaskPlanMetrics } from '../../lib/task-plan-metrics';
import type { TaskPlanView } from '../../lib/task-plan-types';
import { gitState, type GitState } from './git-state';

type TaskPlansModule = typeof import('../../lib/server/task-plans');
type SessionsModule = typeof import('../../lib/server/sessions');

/**
 * 벤치 프로젝트 이름. 동시 실행(--concurrency)일 때는 부모가 자식마다 JANGSEUNG_BENCH_PROJECT_ID로
 * 고유한 이름을 준다(예: bench-orders-3) — 샌드박스 id·compose 프로젝트 이름(studio-<이름>-<hex>)이 겹치지 않게 한다.
 * 값은 샌드박스 id 정규식(SANDBOX_ID)과 같은 글자만 허용한다: 소문자로 시작하고 소문자·숫자·하이픈만.
 */
const PROJECT_ID = resolveProjectId(process.env.JANGSEUNG_BENCH_PROJECT_ID);

function resolveProjectId(value: string | undefined): string {
  const trimmed = value?.trim();
  if (!trimmed) return 'bench-orders';
  if (!/^[a-z][a-z0-9-]*$/.test(trimmed)) throw new Error(`JANGSEUNG_BENCH_PROJECT_ID는 소문자로 시작하고 소문자·숫자·하이픈만 쓸 수 있습니다 (지금 값: ${trimmed})`);
  return trimmed;
}

/** openai 백엔드가 모델 레지스트리에 등록하는 id */
const MODEL_ID = 'bench-coordination';
const APPROVAL_TIMEOUT_MS = 10 * 60_000;
const RUN_TIMEOUT_MS = 40 * 60_000;
/** P0에서 세션(샌드박스)이 준비될 때까지 기다리는 시간 */
const BOOT_TIMEOUT_MS = 20 * 60_000;
const POLL_MS = 2_000;
/** 생성물 폴더. 프로젝트 복사본을 만들 때 뺀다 */
const GENERATED_FILES = /[/\\](node_modules|\.next|build|\.gradle)([/\\]|$)/;
/** 벤치 프로젝트 원본. 복사본을 만들기 전에도(동시 실행의 메모리 확인 등) 여기서 바로 읽을 수 있다 */
const EXAMPLES_DIR = path.resolve(import.meta.dirname, '../../../../examples/orders');

function selectTasks(taskIds: string[] | undefined, dry: boolean): BenchTask[] {
  const ids = dry ? ['orders-list'] : taskIds;
  if (!ids || ids.length === 0) return BENCH_TASKS;
  return ids.map((id) => {
    const task = BENCH_TASKS.find((candidate) => candidate.id === id);
    if (!task) throw new Error(`알 수 없는 과제입니다: ${id} (가능: ${BENCH_TASKS.map((candidate) => candidate.id).join(', ')})`);
    return task;
  });
}

/** 사전 확인(원칙 5). 다른 프로젝트 컨테이너가 있으면 --force 없이는 종료 코드 2로 멈춘다 */
function preflight(force: boolean): string {
  const ps = spawnSync('docker', ['ps', '--format', '{{.Names}}'], { encoding: 'utf8' });
  if (ps.error || ps.status !== 0) {
    throw new Error(`Docker를 쓸 수 없습니다. Docker Desktop이나 Colima를 먼저 실행하세요 (${ps.error?.message ?? ps.stderr?.trim() ?? `docker ps 종료 코드 ${ps.status}`})`);
  }
  const foreign = ps.stdout.split('\n').map((line) => line.trim()).filter((name) => name && !name.startsWith('studio-'));
  if (foreign.length > 0 && !force) {
    console.error('다른 프로젝트 컨테이너가 떠 있습니다. 메모리를 나눠 쓰면 다른 프로젝트 DB가 OOM으로 죽을 수 있습니다:');
    for (const name of foreign) console.error(`  - ${name}`);
    console.error('계속하려면 --force를 주세요.');
    process.exit(2);
  }
  if (foreign.length > 0) console.warn(`경고: --force로 진행합니다. 다른 컨테이너 ${foreign.length}개가 떠 있습니다.`);

  const info = spawnSync('docker', ['info', '--format', '{{.MemTotal}}'], { encoding: 'utf8' });
  return info.status === 0 ? info.stdout.trim() || '알 수 없음' : '알 수 없음';
}

/**
 * 동시 실행(--concurrency N) 전 메모리 확인(원칙 5의 확장). 필요한 메모리 = N × 샌드박스 한 벌(examples/orders/studio.yaml의
 * resources + edge 오버헤드) + 여유분. Docker VM 전체 메모리에서 이미 도는 컨테이너가 쓰는 만큼(docker stats)을 뺀 값과 비교한다.
 * 부족하면 preflight와 같은 방식으로 --force 없이는 종료 코드 2로 멈춘다. docker 명령을 못 쓰면 확인을 건너뛰고 경고만 남긴다
 * (Docker 자체가 없으면 이미 preflight에서 멈췄을 것이므로, 여기서 실패하는 경우는 --format을 못 알아듣는 낯선 Docker 정도다)
 */
async function memoryGuard(examplesDir: string, force: boolean, concurrency: number): Promise<void> {
  const info = spawnSync('docker', ['info', '--format', '{{.MemTotal}}'], { encoding: 'utf8' });
  if (info.error || info.status !== 0) {
    console.warn(`경고: Docker 전체 메모리를 확인하지 못해 동시 실행 메모리 확인을 건너뜁니다 (${info.error?.message ?? info.stderr?.trim() ?? `종료 코드 ${info.status}`}).`);
    return;
  }
  const stats = spawnSync('docker', ['stats', '--no-stream', '--format', '{{.MemUsage}}'], { encoding: 'utf8' });
  const usedMb = !stats.error && stats.status === 0 ? sumDockerStatsMb(stats.stdout) : 0;
  const totalMb = parseDockerMemTotalMb(info.stdout);
  const project = await loadProject(examplesDir);
  const perRunMb = perRunMemoryMb(project.resources ?? {});
  const result = evaluateMemoryGuard({ concurrency, perRunMb, totalMb, usedMb });
  if (!result.ok && !force) {
    console.error(memoryGuardMessage(result, concurrency));
    process.exit(2);
  }
  if (!result.ok) console.warn(`경고: --force로 진행합니다.\n${memoryGuardMessage(result, concurrency)}`);
}

function gitCommit(): string {
  return gitState().shortCommit;
}

/** meta.json에 남기는 코드 상태. 짧은 해시(gitCommit)는 예전 결과와 맞추려고 그대로 둔다(이슈 #704) */
function gitMeta(state: GitState): { gitCommitFull: string; gitDirty: boolean | 'unknown'; gitDirtyFiles?: string[] } {
  return { gitCommitFull: state.commit, gitDirty: state.dirty, ...(state.dirtyFiles.length > 0 ? { gitDirtyFiles: state.dirtyFiles } : {}) };
}

function runningContainers(prefix: string): string[] {
  const ps = spawnSync('docker', ['ps', '--format', '{{.Names}}'], { encoding: 'utf8' });
  if (ps.status !== 0) return [];
  return ps.stdout.split('\n').map((line) => line.trim()).filter((name) => name.startsWith(prefix));
}

function price(name: string): number {
  const raw = process.env[name]?.trim();
  if (!raw) {
    console.warn(`경고: ${name}이(가) 없어 0으로 둡니다. 추정 비용이 실제와 다를 수 있습니다.`);
    return 0;
  }
  const value = Number(raw);
  if (!Number.isFinite(value) || value < 0) throw new Error(`${name}은 0 이상의 숫자여야 합니다 (지금 값: ${raw})`);
  return value;
}

/** 단가 파일(모델 이름 일부 → 단가 JSON)을 읽어 검증한다. 값을 코드에 적지 않는다 */
async function loadPriceTable(file: string): Promise<Record<string, TokenPrices>> {
  const resolved = path.resolve(file);
  let text: string;
  try {
    text = await readFile(resolved, 'utf8');
  } catch (error) {
    throw new Error(`단가 파일을 읽지 못했습니다(${resolved}): ${describe(error)}`);
  }
  try {
    return parsePriceTable(JSON.parse(text));
  } catch (error) {
    throw new Error(`단가 파일이 올바르지 않습니다(${resolved}): ${describe(error)}`);
  }
}

function requiredEnv(name: string): string {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`openai 백엔드에는 ${name} 환경 변수가 필요합니다`);
  return value;
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function emptyUsage(): AgentUsage {
  return { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 };
}

/** 사용량을 다른 곳에 더한다 */
function addUsage(target: AgentUsage, source: AgentUsage): void {
  target.inputTokens += source.inputTokens;
  target.outputTokens += source.outputTokens;
  target.cacheReadTokens += source.cacheReadTokens;
  target.cacheWriteTokens += source.cacheWriteTokens;
}

/**
 * `--free-only`는 commandcode·opencode에서만 쓴다.
 * commandcode는 무료가 아닌 `--model`이면 오류다. opencode는 `usable`까지 본다 — 무료 Zen 모델은 b-studio 구성에서 거절되고,
 * 쓸 수 있는 무료 모델이 하나도 없으면 시작 전에 이유와 함께 멈춘다.
 * 모델 목록을 못 불러오면(commandcode) 확인할 수 없어 통과시킨다.
 */
async function assertFreeOnlyModel(backend: Backend, model: string | undefined): Promise<void> {
  if (backend !== 'commandcode' && backend !== 'opencode') throw new Error('--free-only는 --backend commandcode 또는 opencode에서만 쓸 수 있습니다');
  if (!model) return;
  if (backend === 'opencode') {
    const { listOpenCodeModels } = await import('@jangseung/agent');
    const models = await listOpenCodeModels().catch(() => []);
    const found = models.find((candidate) => candidate.id === model);
    if (found && (!found.free || !found.usable)) throw new Error(`--free-only: ${model}은(는) 쓸 수 있는 무료 모델이 아닙니다${found.reason ? `: ${found.reason}` : ''}`);
    if (!models.some((candidate) => candidate.free && candidate.usable)) {
      throw new Error('--free-only: 쓸 수 있는 무료 모델이 없습니다. `opencode auth login`으로 제공자에 로그인한 뒤 그 제공자의 무료 모델을 고르세요');
    }
    return;
  }
  const { listCommandCodeModels } = await import('@jangseung/agent');
  const models = await listCommandCodeModels().catch(() => []);
  const found = models.find((candidate) => candidate.id === model);
  if (found && !found.free) throw new Error(`--free-only: ${model}은(는) 무료 모델이 아닙니다`);
}

interface RunContext {
  taskPlans: TaskPlansModule;
  sessions: SessionsModule;
  localUser: string;
  backend: Backend;
  /** openai 백엔드에서만 있다 */
  proxy?: ProxyHandle;
  priceInput: number;
  priceOutput: number;
  requestedModel: string;
  planModelId: string;
  /** S3의 읽기 범위. 다른 전략에는 영향이 없다 */
  topology: Topology;
  /** 레인 그룹 → 그 레인 세션의 backend·model(--lane-backend). 비어 있으면 모든 레인이 계획 기본(서버 모드) */
  laneBackends: LaneBackends;
  /** 통합 게이트에 api 값 확인을 덧붙이는지. 행마다 기록한다 */
  integrationChecks: boolean;
  /** 검증 범위(--verify). 'light'면 레인·통합 실행에 가볍게 확인을 넘긴다. 기본 full */
  verify: BenchVerify;
  /** 자가 확인 범위(--self-check). lean이면 JANGSEUNG_SELF_CHECK=lean으로 모든 b-studio 세션에 적용한다. P0는 영향 없음 */
  selfCheck: SelfCheckMode;
  /** 레인 사이 계약의 출처(--contracts). S2에서만 뜻이 있다 */
  contractsSource: ContractsSource;
  /** --prices 단가 표(모델 이름 일부 → 단가). 없으면 모델별 API 환산 비용을 계산하지 않는다 */
  prices?: Record<string, TokenPrices>;
  /** --concurrency N. 자식 프로세스면 부모의 N(--child-concurrency), 아니면 이 프로세스 자신의 값(직렬이면 1).
   * 동시 실행일 때의 시간 지표는 직렬 실행과 비교할 수 없어 행마다 남겨 둔다 */
  concurrency: number;

  /** 테스트를 함께 건네는 조건(--handoff-tests correct|conflict, --protect-handoff). none이면 없다 */
  handoff?: HandoffChoice;

  /** 벤치가 만든 프로젝트 복사본. P0는 이 폴더에서 Claude Code를 돌린다 */
  projectDir: string;
  /** P0 실행마다 복사본을 처음 상태로 되돌린다(반복이 서로 영향을 주지 않게) */
  resetProject: () => Promise<void>;
  /** 모델이 쓴 계약 원문을 결과 폴더에 남긴다(나중에 불일치 원인을 보기 위해). 이름은 실행마다 다르다 */
  saveContracts: (name: string, payload: unknown) => Promise<void>;
  /** 테스트를 건넨 실행에서 레인 실행의 마지막 보고 원문을 결과 폴더에 남긴다(#653). 행과 요약에는 넣지 않는다 */
  saveReports: (name: string, payload: unknown) => Promise<void>;
}

async function runOnce(context: RunContext, task: BenchTask, strategy: Strategy, order: number, repeat: number, activeSessions: Set<string>): Promise<BenchRow> {
  // P0는 작업 분해를 쓰지 않는다. 복사본에서 Claude Code를 돌린 뒤 세션만 띄워 인수 검사한다
  if (strategy === 'P0') return runPlainOnce(context, task, order, repeat, activeSessions);

  const startedAt = new Date().toISOString();
  const { taskPlans, sessions, localUser } = context;
  // 테스트를 건네면 api 작업 요청 끝에 부탁 문장을 붙인다(없으면 예전과 같은 계획 그대로)
  const handoffSpec = context.handoff ? handoffTestFor(task.id) : undefined;
  if (context.handoff && !handoffSpec) throw new Error(`과제 ${task.id}에는 건넬 테스트가 없습니다`);
  const fixedPlan = planFor(task, strategy, context.topology, context.laneBackends);
  const planJson = handoffSpec ? withHandoffAsk(fixedPlan, handoffSpec.file) : fixedPlan;
  let handoffInstalled: InstalledHandoff | undefined;
  // --integration-checks일 때만 엮인 과제의 통합 게이트에 확인을 더한다(독립 과제는 없다)
  const integrationChecks = context.integrationChecks ? integrationChecksFor(task) : undefined;
  // 계약의 출처. S2에서만 뜻이 있다(다른 전략은 계약을 쓰지 않는다)
  let contracts: BenchRow['contracts'] =
    strategy === 'S2' ? { source: context.contractsSource, count: planJson.coordination?.contracts?.length ?? 0 } : undefined;
  let coordination = planJson.coordination;
  let plan: TaskPlanView = { id: '', owner: localUser, projectId: PROJECT_ID, request: '', modelId: context.planModelId, status: 'failed', createdAt: startedAt, lanes: [] };
  let planId: string | undefined;
  let acceptance: AcceptanceResult[] | undefined;
  let harnessError: string | undefined;

  try {
    // 실행마다 복사본을 처음 상태로 되돌린 뒤 이 과제의 테스트를 넣는다(앞 실행이 남긴 것이 섞이지 않게).
    // 세션은 이 복사본에서 작업 폴더를 만들므로(커밋 없는 cp 경로) 세션을 만들기 전에 넣어야 한다
    if (context.handoff) {
      await context.resetProject();
      handoffInstalled = await installHandoff(context.projectDir, task.id, context.handoff);
    }
    // openai 백엔드는 프록시가 계획 요청에 이 JSON을 돌려준다. 로컬 CLI 백엔드는 계획을 서버 안에서 넘긴다
    if (context.backend === 'openai' && context.proxy) context.proxy.setPlan(planJson);
    // 모델 계약: 고정 계획은 그대로 두고 계약만 계획 모델에게 받아 coordination.contracts로 넘긴다.
    // 실패하면 계약 없이 돌리지 않고 이 실행을 실패로 남긴다(계약 없이 돌면 S1을 S2라고 적는 셈이다)
    if (strategy === 'S2' && context.contractsSource === 'model') {
      const asked = await askModelContracts(context, task, planJson, `${task.id}-r${repeat}-${order}`);
      contracts = { source: 'model', count: asked.contracts.length, usage: asked.usage, durationMs: asked.durationMs };
      coordination = { ...planJson.coordination!, contracts: asked.contracts };
    }
    const created = await taskPlans.createTaskPlan({
      projectId: PROJECT_ID,
      request: task.request,
      modelId: context.planModelId,
      owner: localUser,
      // 레인은 세션 터미널에서 돈다(ADR-243). 벤치 서버 프로세스는 이 컴퓨터 방식 터미널을 쓰도록 환경을 맞췄다(benchEnv)
      runner: 'terminal',
      ...(context.backend === 'openai' ? {} : { presetPlan: planJson }),
      // S2~S5의 조율 설정은 서버 안에서만 넘긴다. S0·S1은 없다
      ...(coordination ? { coordination } : {}),
      // 통합 게이트 전용 확인도 서버 안에서만 넘긴다(--integration-checks)
      ...(integrationChecks ? { integrationChecks } : {}),
      // 가볍게 확인(--verify light)도 서버 안에서만 넘긴다. 레인·통합 실행이 이 값을 쓴다
      ...(context.verify === 'light' ? { verify: context.verify } : {}),
    });
    planId = created.id;
    plan = await waitForPlan(taskPlans, created.id, localUser, ['awaiting_approval', 'failed'], APPROVAL_TIMEOUT_MS, '계획이 승인 대기에 이르지 않았습니다', activeSessions);
    if (plan.status === 'awaiting_approval') {
      taskPlans.approveTaskPlan(created.id, localUser);
      plan = await waitForPlan(taskPlans, created.id, localUser, ['done', 'failed'], RUN_TIMEOUT_MS, '작업 분해가 끝나지 않았습니다', activeSessions);
    }

    const integrationId = plan.integration?.sessionId;
    if (plan.status === 'done' && integrationId) {
      const snapshot = sessions.getSnapshot(integrationId);
      const urls = { api: serviceUrl(snapshot, 'api'), web: serviceUrl(snapshot, 'web') };
      acceptance = await runAcceptance(task.acceptance, urls);
    }
  } catch (error) {
    harnessError = describe(error);
    if (planId) {
      try {
        plan = taskPlans.getTaskPlan(planId, localUser);
      } catch {
        // 계획을 다시 읽지 못하면 마지막으로 본 상태를 그대로 쓴다
      }
    }
  }

  const laneSessionIds = plan.lanes.flatMap((lane) => (lane.sessionId ? [lane.sessionId] : []));
  const integrationSessionId = plan.integration?.sessionId;
  const sessionIds = [...laneSessionIds, ...(integrationSessionId ? [integrationSessionId] : [])];
  // 세션을 내리기 전에 기록에서 실제로 쓴 모델 이름과 탐색·실패 흔적을 읽는다. 읽기 실패는 실행 결과를 바꾸지 않는다
  const observedModels = readObservedModels(sessions, sessionIds);
  const sessionEvents = readSessionEvents(sessions, sessionIds);
  // 승격은 세션 기록의 model_escalated 이벤트로 확인한다
  const escalation = readEscalation(sessionEvents);
  // 계획-실행 분리(ADR-075)의 계획 원문을 세션을 내리기 전에 남긴다. E8은 벤치가 세션 폴더를 지워 계획 텍스트를 보지 못했다
  const planBriefs: PlanBriefRecord[] = [...sessionEvents.entries()].flatMap(([id, events]) => planBriefsFromEvents(id, events));
  // trace 계산이 실패해도 실행 결과(성공·분류)는 바뀌지 않게, 그 세션의 trace만 생략하고 경고를 남긴다
  const traces: LaneTrace[] = [];
  for (const id of laneSessionIds) {
    const events = sessionEvents.get(id);
    if (!events) continue;
    try {
      traces.push(traceFromEvents(id, events));
    } catch (error) {
      console.warn(`세션 ${id}의 탐색·실패 기록을 계산하지 못했습니다: ${describe(error)}`);
    }
  }
  const integrationEvents = integrationSessionId ? sessionEvents.get(integrationSessionId) : undefined;
  let integrationTrace: LaneTrace | undefined;
  if (integrationSessionId && integrationEvents) {
    try {
      integrationTrace = traceFromEvents(integrationSessionId, integrationEvents);
    } catch (error) {
      console.warn(`세션 ${integrationSessionId}의 탐색·실패 기록을 계산하지 못했습니다: ${describe(error)}`);
    }
  }

  const explore = { filesReadTotal: 0, filesReadUnionAcrossLanes: 0, readCallsTotal: 0 };
  const failures = { signaturesTotal: 0, distinctSignatures: 0, repeatedFailures: 0 };
  try {
    // 탐색 합계는 레인만 센다. 통합 세션은 모델 없이 스크립트 턴으로 돌아 탐색이 아니다
    const failureSignatures = [...traces.flatMap((trace) => trace.failureSignatures), ...(integrationTrace?.failureSignatures ?? [])];
    explore.filesReadTotal = traces.reduce((sum, trace) => sum + trace.filesRead.length, 0);
    explore.filesReadUnionAcrossLanes = new Set(traces.flatMap((trace) => trace.filesRead)).size;
    explore.readCallsTotal = traces.reduce((sum, trace) => sum + (trace.toolCalls.read_file ?? 0), 0);
    failures.signaturesTotal = failureSignatures.length;
    failures.distinctSignatures = new Set(failureSignatures.map(signatureKey)).size;
    failures.repeatedFailures = traces.reduce((sum, trace) => sum + trace.repeatedFailures, 0) + (integrationTrace?.repeatedFailures ?? 0);
  } catch (error) {
    console.warn(`탐색·실패 합계를 계산하지 못했습니다: ${describe(error)}`);
  }

  // 오래된 도구 결과를 비운 합계. 세션 기록의 context_cleared 이벤트를 센다(레인·통합 모두).
  const contextCleared = { count: 0, chars: 0 };
  for (const events of sessionEvents.values()) {
    for (const event of events) {
      if (event.type !== 'agent' || event.event.type !== 'context_cleared') continue;
      contextCleared.count += event.event.clearedCount;
      contextCleared.chars += event.event.clearedChars;
    }
  }

  // 건넨 테스트의 끝 상태와 기록은 세션을 내리기 전에 읽는다(내린 뒤에는 샌드박스 상태가 바뀐다)
  let handoffRow: BenchHandoffRow | undefined;
  if (context.handoff && handoffSpec) {
    handoffRow = handoffInstalled
      ? await observeHandoff(context, handoffInstalled, plan, laneSessionIds, integrationSessionId, sessionEvents)
      : unknownHandoff(context.handoff, handoffSpec.file);
    // 레인 실행이 끝나며 남긴 보고 원문을 결과 폴더에 남긴다(H15-5는 사람이 읽고 센다). 저장 실패는 실행 결과를 바꾸지 않고 경고만 남긴다
    try {
      const reports = laneSessionIds.flatMap((id) => runReportsFromEvents(id, sessionEvents.get(id) ?? []));
      await context.saveReports(`${task.id}-r${repeat}-${order}`, { taskId: task.id, repeat, order, handoff: handoffRow, reports });
    } catch (error) {
      console.warn(`마지막 보고를 저장하지 못했습니다: ${describe(error)}`);
    }
  }

  // 세션을 모두 내린다. 실패·시간 초과로 끝났어도 남기지 않는다.
  // stopSession이 실패하면 activeSessions에 남겨, 남은 컨테이너가 있을 때 다시 시도한다
  for (const id of sessionIds) {
    try {
      await sessions.stopSession(id);
      activeSessions.delete(id);
    } catch (error) {
      console.warn(`세션 ${id}을 내리지 못했습니다: ${describe(error)}`);
    }
  }

  let leftoverContainers = runningContainers(`studio-${PROJECT_ID}-`);
  if (leftoverContainers.length > 0) {
    // 남은 컨테이너가 있으면 못 내린 세션을 한 번 더 시도하고 다시 확인한다
    for (const id of [...activeSessions]) {
      try {
        await sessions.stopSession(id);
        activeSessions.delete(id);
      } catch (error) {
        console.warn(`세션 ${id}을 다시 내리지 못했습니다: ${describe(error)}`);
      }
    }
    leftoverContainers = runningContainers(`studio-${PROJECT_ID}-`);
  }
  // 건넨 테스트를 넣은 복사본을 처음 상태로 되돌린다. 다음 실행에 앞 과제의 테스트가 남으면 안 된다.
  // 되돌리지 못하면 이 행을 오류로 남긴다(P0와 같은 규칙)
  if (context.handoff) {
    try {
      await context.resetProject();
    } catch (error) {
      harnessError ??= `프로젝트 복사본을 되돌리지 못했습니다: ${describe(error)}`;
    }
  }
  const success = !harnessError && plan.status === 'done' && Boolean(acceptance) && acceptance!.every((result) => result.ok);
  const classification = classify(plan, acceptance, harnessError);
  const proxyStats = context.proxy?.takeStats();
  const metrics = plan.metrics;
  const estimatedCostUsd =
    (context.priceInput * ((metrics?.usage.inputTokens ?? 0) + (metrics?.usage.cacheReadTokens ?? 0) + (metrics?.usage.cacheWriteTokens ?? 0)) +
      context.priceOutput * (metrics?.usage.outputTokens ?? 0)) /
    1_000_000;

  // 모델별 API 환산 비용. 계획 호출(P0)도 같은 방식으로 그 모델(openai는 상류 모델)의 사용량에 더한다
  const usageByModel: Record<string, AgentUsage> = {};
  for (const [model, usage] of Object.entries(metrics?.usageByModel ?? {})) usageByModel[model] = { ...usage };
  if (plan.planning && context.backend === 'openai') addUsage((usageByModel[context.requestedModel] ??= emptyUsage()), plan.planning.usage);
  const cost = context.prices ? costForUsageByModel(usageByModel, context.prices) : {};

  return {
    order,
    repeat,
    taskId: task.id,
    coupled: task.coupled,
    strategy,
    concurrency: context.concurrency,
    integrationChecks: context.integrationChecks,
    verify: context.verify,
    selfCheck: context.selfCheck,
    model: context.requestedModel,
    observedModels,
    startedAt,
    finishedAt: new Date().toISOString(),
    planId,
    planStatus: plan.status,
    planError: plan.error,
    lanes: plan.lanes.map(
      (lane): BenchLaneRow => ({
        id: lane.id,
        sessionId: lane.sessionId,
        status: lane.status,
        // 레인 그룹(첫 쓰기 경로)과 이 레인이 고른 백엔드·모델(--lane-backend). 없으면 계획 기본
        group: lane.paths[0],
        backend: lane.backend,
        model: lane.model,
        bootMs: lane.bootMs,
        error: lane.error,
        tasks: lane.tasks.map(laneTaskRow),
      }),
    ),
    integration: plan.integration
      ? {
          status: plan.integration.status,
          bootMs: plan.integration.bootMs,
          run: plan.integration.run,
          error: plan.integration.error,
          // S4 수리 여부. 전에는 행에 옮기지 않아 E4 첫 묶음에서 수리 4회가 요약에 보이지 않았다(통합 세션 도구 기록으로 되찾음)
          ...(plan.integration.repair ? { repair: { attempted: plan.integration.repair.attempted, status: plan.integration.repair.status } } : {}),
        }
      : undefined,
    traces,
    integrationTrace,
    explore,
    failures,
    contextCleared,
    escalation,
    ...(planBriefs.length > 0 ? { planBriefs } : {}),
    metrics,
    coordination: plan.metrics?.coordination,
    contracts,
    ...(handoffRow ? { handoff: handoffRow } : {}),
    acceptance,
    success,
    category: classification.category,
    detail: classification.detail,
    proxy: proxyStats,
    leftoverContainers,
    estimatedCostUsd,
    ...(cost.costUsd !== undefined ? { costUsd: cost.costUsd } : {}),
    ...(cost.costNote ? { costNote: cost.costNote } : {}),
  };
}

/**
 * 건넨 테스트가 끝난 뒤 어떤 상태인지 세션 기록과 작업 폴더에서 읽는다(세션을 내리기 전에 부른다).
 * - changed: 통합 세션 작업 폴더와 레인 세션 작업 폴더의 그 파일을 원본과 견준다. 통합 세션은 레인이 바꾼 파일을 보호 경로 때문에
 *   다시 쓰지 못하고 원본인 채로 남을 수 있어(통합은 실패한다) 레인도 함께 읽는다. 통합 세션이 없으면(레인에서 끝남) 레인만 읽는다
 * - 쓰기 시도·거절: 레인 세션 기록에서만 센다. 통합 세션의 쓰기는 레인 결과를 스크립트로 다시 쓰는 것이라 에이전트의 시도가 아니다
 * - api-unit: 레인 → 통합 순서로 이은 기록의 마지막 값
 */
async function observeHandoff(
  context: RunContext,
  installed: InstalledHandoff,
  plan: TaskPlanView,
  laneSessionIds: string[],
  integrationSessionId: string | undefined,
  sessionEvents: Map<string, StudioEvent[]>,
): Promise<BenchHandoffRow> {
  const choice = context.handoff!;
  const readIds = [...(integrationSessionId ? [integrationSessionId] : []), ...laneSessionIds];
  const states = await Promise.all(readIds.map((id) => readFileState(context.sessions.getSnapshot(id)?.workDir, installed.file, installed.source)));
  const laneEvents = laneSessionIds.flatMap((id) => {
    const events = sessionEvents.get(id);
    return events ? [events] : [];
  });
  const defaultLaneBackend = sessionBackendOf(context.backend);
  const laneBackends = plan.lanes.filter((lane) => lane.sessionId).map((lane) => lane.backend ?? defaultLaneBackend);
  // 기록을 읽지 못한 레인이 있으면 센 값이 모자라므로 믿지 않는다
  const eventsTrusted = laneEvents.length === laneSessionIds.length && handoffEventsTrusted(laneBackends);
  const integrationEvents = integrationSessionId ? sessionEvents.get(integrationSessionId) : undefined;
  return summarizeHandoff({
    ...choice,
    file: installed.file,
    states,
    laneEvents,
    testEvents: [...laneEvents, ...(integrationEvents ? [integrationEvents] : [])],
    eventsTrusted,
  });
}

/**
 * 고정 계획의 레인으로 계약을 받아 온다(--contracts model). 제품(studio)과 같은 함수·프롬프트를 쓴다.
 * 원문은 결과 폴더에 남긴다(요약·JSONL에는 수치만 넣는다 — 나중에 불일치 원인을 보려고).
 * 실패(형식 오류·사용 한도·연결 실패)는 삼키지 않는다: 계약 없이 돌리면 그 행은 S1을 S2라고 적는 것이 된다.
 */
async function askModelContracts(context: RunContext, task: BenchTask, planJson: PlannedPlan, name: string): Promise<LaneContractsResult> {
  // 계획 상한도 제품과 같은 설정을 본다(JANGSEUNG_MAX_LANES). 레인을 늘리는 실험에서 벤치가 먼저 막지 않게
  const lanes = planLanes(planJson, planLimitsFromEnv());
  const project = await loadProject(context.projectDir);
  const asked = await requestLaneContracts(await contractAskFor(context), project, task.request, lanes);
  await context.saveContracts(name, {
    taskId: task.id,
    strategy: 'S2',
    source: 'model',
    model: context.requestedModel,
    lanes: lanes.map((lane) => lane.id),
    contracts: asked.contracts,
    usage: asked.usage,
    durationMs: asked.durationMs,
  });
  return asked;
}

/** 백엔드별 계약 호출. openai는 실행기와 같은 ModelClient 경로(프록시 경유), claude-code는 SDK 한 번 호출 */
async function contractAskFor(context: RunContext): Promise<ContractAsk> {
  if (context.backend === 'openai') {
    const { clientForModel, modelById } = await import('../../lib/server/model-registry');
    return contractAskFromClient(clientForModel(modelById(MODEL_ID)));
  }
  if (context.backend === 'claude-code') return claudeCodeContractAsk({ cwd: context.projectDir, model: context.requestedModel });
  // 시작 전에 막히지만(assertContractsBackend), 여기서도 조용히 다른 경로로 가지 않는다
  throw new Error(`--contracts model은 --backend openai 또는 claude-code에서만 쓸 수 있습니다 (지금 백엔드: ${context.backend})`);
}

/**
 * P0 기준선 실행. 다른 전략과 달리 작업 계획을 만들지 않는다.
 * ① 새 프로젝트 복사본 → ② `runPlainBaseline`(Claude Code가 과제 전체를 직접 고침) →
 * ③ 그 복사본으로 세션만 만들어 샌드박스를 띄우고(에이전트 요청 없음) 서비스가 준비되면 `runAcceptance`로 인수 검사 →
 * ④ 세션·샌드박스를 다른 전략과 같은 경로로 정리(남은 컨테이너 검사 포함).
 * 세션을 띄우는 방법은 작업 분해를 만들기 전 경로(스튜디오 서버의 createSession)를 그대로 따른다.
 */
async function runPlainOnce(context: RunContext, task: BenchTask, order: number, repeat: number, activeSessions: Set<string>): Promise<BenchRow> {
  const startedAt = new Date().toISOString();
  const startedMs = performance.now();
  const { sessions, localUser } = context;
  let baseline: PlainBaselineResult | undefined;
  let acceptance: AcceptanceResult[] | undefined;
  let harnessError: string | undefined;
  let bootMs: number | undefined;
  let bootRxBytes: number | undefined;
  let sessionId: string | undefined;

  try {
    // ① 복사본을 처음 상태로 되돌린다(반복이 서로 영향을 주지 않게). 스튜디오가 프로젝트로 알아보는 폴더다
    await context.resetProject();
    // ② Claude Code가 복사본을 직접 고친다. Bash가 없어 스스로 실행해 확인하지는 못한다
    baseline = await runPlainBaseline({ projectDir: context.projectDir, task, model: context.requestedModel });
    // ③ 작업 분해 없이 세션만 만들어 샌드박스를 띄운다(에이전트 요청은 보내지 않는다)
    const bootStarted = performance.now();
    const created = await sessions.createSession(PROJECT_ID, localUser);
    sessionId = created.id;
    activeSessions.add(sessionId);
    const snapshot = await waitForSession(sessions, sessionId, ['ready', 'failed', 'stopped'], BOOT_TIMEOUT_MS, '샌드박스가 준비되지 않았습니다');
    bootMs = Math.round(performance.now() - bootStarted);
    // 기동 중 받은 바이트(#94). 다른 전략의 기동 수신 열과 같은 기준으로 비교한다
    bootRxBytes = (snapshot.bootNetwork ?? []).reduce((sum, entry) => sum + entry.rxBytes, 0);
    if (snapshot.status === 'ready') {
      acceptance = await runAcceptance(task.acceptance, { api: serviceUrl(snapshot, 'api'), web: serviceUrl(snapshot, 'web') });
    } else {
      harnessError = snapshot.error ?? `샌드박스 상태 ${snapshot.status}`;
    }
  } catch (error) {
    harnessError = describe(error);
  }

  // ④ 세션을 내리고, 못 내리면 남은 컨테이너를 다시 확인한다(다른 전략과 같은 정리 경로)
  if (sessionId) await closeSession(sessions, sessionId, activeSessions);
  let leftoverContainers = runningContainers(`studio-${PROJECT_ID}-`);
  if (leftoverContainers.length > 0) {
    for (const id of [...activeSessions]) await closeSession(sessions, id, activeSessions);
    leftoverContainers = runningContainers(`studio-${PROJECT_ID}-`);
  }
  // ⑤ 복사본을 다시 처음 상태로 되돌린다. P0는 복사본을 직접 고치므로, 되돌리지 않으면 뒤따르는 다른 전략의 세션이
  // 이미 구현된 프로젝트에서 시작한다(E3 첫 묶음에서 S0가 "바꾼 파일 없음"으로 실패한 원인). 실패하면 이 행을 오류로 남긴다
  try {
    await context.resetProject();
  } catch (error) {
    harnessError ??= `프로젝트 복사본을 되돌리지 못했습니다: ${describe(error)}`;
  }

  const plan = plainPlan(context, task, startedAt, baseline);
  const classification = classify(plan, acceptance, harnessError);
  const usage = baseline?.usage ?? { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 };
  const metrics: TaskPlanMetrics = {
    endToEndMs: Math.round(performance.now() - startedMs),
    usage,
    modelCalls: baseline?.modelCalls ?? 0,
    maxContextTokens: baseline?.maxContextTokens ?? 0,
    bootMsTotal: bootMs ?? 0,
    bootMsMax: bootMs ?? 0,
    bootRxBytesTotal: bootRxBytes ?? 0,
    modelMs: 0,
    toolMs: 0,
    gateMs: 0,
    sessions: sessionId ? 1 : 0,
    ...(baseline && Object.keys(baseline.usageByModel).length > 0 ? { usageByModel: baseline.usageByModel } : {}),
  };
  // P0도 S0와 같은 규칙으로 모델별 단가를 곱한다(비교할 두 행의 비용 계산이 달라지면 안 된다)
  const cost = context.prices ? costForUsageByModel(metrics.usageByModel ?? {}, context.prices) : {};
  const success = !harnessError && baseline?.status === 'done' && Boolean(acceptance) && acceptance!.every((result) => result.ok);
  const estimatedCostUsd =
    (context.priceInput * (usage.inputTokens + usage.cacheReadTokens + usage.cacheWriteTokens) + context.priceOutput * usage.outputTokens) / 1_000_000;

  return {
    order,
    repeat,
    taskId: task.id,
    coupled: task.coupled,
    strategy: 'P0',
    concurrency: context.concurrency,
    integrationChecks: context.integrationChecks,
    verify: context.verify,
    // P0는 b-studio 프롬프트·도구를 쓰지 않아 자가 확인 범위와 무관하다. 필드를 남기지 않는다
    model: context.requestedModel,
    observedModels: baseline ? Object.keys(baseline.usageByModel).sort() : [],
    startedAt,
    finishedAt: new Date().toISOString(),
    planStatus: plan.status,
    lanes: [],
    traces: [],
    ...(baseline ? { plainTurns: baseline.turnLog } : {}),
    explore: { filesReadTotal: 0, filesReadUnionAcrossLanes: 0, readCallsTotal: 0 },
    failures: { signaturesTotal: 0, distinctSignatures: 0, repeatedFailures: 0 },
    // P0는 b-studio 러너를 쓰지 않으므로 오래된 도구 결과 비우기와 무관하다
    contextCleared: { count: 0, chars: 0 },
    // P0는 b-studio 게이트가 없어 승격 판정이 일어나지 않는다
    escalation: { escalated: false },
    metrics,
    acceptance,
    success,
    category: classification.category,
    detail: classification.detail,
    leftoverContainers,
    estimatedCostUsd,
    ...(cost.costUsd !== undefined ? { costUsd: cost.costUsd } : {}),
    ...(cost.costNote ? { costNote: cost.costNote } : {}),
  };
}

/** P0의 분류용 최소 계획. TaskPlanView가 없어 classify에 넘길 모양만 만든다 */
function plainPlan(context: RunContext, task: BenchTask, startedAt: string, baseline: PlainBaselineResult | undefined): TaskPlanView {
  const done = baseline?.status === 'done';
  return {
    id: '',
    owner: context.localUser,
    projectId: PROJECT_ID,
    request: task.request,
    modelId: context.planModelId,
    status: done ? 'done' : 'failed',
    createdAt: startedAt,
    // 승인 개념이 없다. 실패를 plan_rejected로 잘못 분류하지 않도록 승인 시각을 채운다
    ...(done ? {} : { approvedAt: startedAt }),
    ...(baseline && baseline.status !== 'done' ? { error: baseline.summary || '기준선 실행이 실패했습니다' } : {}),
    lanes: [],
  };
}

async function waitForSession(sessions: SessionsModule, id: string, statuses: string[], timeoutMs: number, message: string): Promise<SessionSnapshot> {
  const started = Date.now();
  for (;;) {
    const snapshot = sessions.getSnapshot(id);
    if (!snapshot) throw new Error(`세션 ${id}을(를) 찾을 수 없습니다`);
    if (statuses.includes(snapshot.status)) return snapshot;
    if (Date.now() - started > timeoutMs) throw new Error(`시간 초과: ${message}`);
    await delay(POLL_MS);
  }
}

/** 세션 하나를 내린다. 실패해도 멈추지 않고 activeSessions에 남겨 남은 컨테이너 검사에서 다시 시도한다 */
async function closeSession(sessions: SessionsModule, id: string, activeSessions: Set<string>): Promise<void> {
  try {
    await sessions.stopSession(id);
    activeSessions.delete(id);
  } catch (error) {
    console.warn(`세션 ${id}을 내리지 못했습니다: ${describe(error)}`);
  }
}

/**
 * 세션 기록을 다시 보내 주는 subscribe를 등록→즉시 해제해 실제로 쓴 모델 이름을 읽는다.
 * 모델은 `{ type: 'agent', event: { type: 'session', model } }` 이벤트에 있다. 실패는 빈 배열로 둔다.
 */
function readObservedModels(sessions: SessionsModule, sessionIds: string[]): string[] {
  const models = new Set<string>();
  for (const id of sessionIds) {
    try {
      const unsubscribe = sessions.subscribe(id, (event) => {
        if (event.type === 'agent' && event.event.type === 'session') models.add(event.event.model);
      });
      unsubscribe();
    } catch {
      // 없는 세션이거나 기록을 읽지 못하면 넘어간다
    }
  }
  return [...models];
}

/** 세션 기록에서 승격 이벤트를 찾는다. 승격은 한 실행에 한 번이므로 첫 이벤트만 본다 */
function readEscalation(eventsBySession: Map<string, StudioEvent[]>): BenchEscalation {
  for (const events of eventsBySession.values()) {
    for (const event of events) {
      if (event.type === 'agent' && event.event.type === 'model_escalated') return { escalated: true, attempt: event.event.attempt };
    }
  }
  return { escalated: false };
}

/** 세션 기록을 통째로 다시 받아 온다. 읽기 실패는 빈 결과로 두고 실행을 막지 않는다 */
function readSessionEvents(sessions: SessionsModule, sessionIds: string[]): Map<string, StudioEvent[]> {
  const collected = new Map<string, StudioEvent[]>();
  for (const id of sessionIds) {
    try {
      const events: StudioEvent[] = [];
      const unsubscribe = sessions.subscribe(id, (event) => events.push(event));
      unsubscribe();
      collected.set(id, events);
    } catch {
      // 없는 세션이거나 기록을 읽지 못하면 그 세션의 trace를 생략한다
    }
  }
  return collected;
}

async function waitForPlan(
  taskPlans: TaskPlansModule,
  id: string,
  owner: string,
  statuses: string[],
  timeoutMs: number,
  message: string,
  activeSessions: Set<string>,
): Promise<TaskPlanView> {
  const started = Date.now();
  for (;;) {
    const plan = taskPlans.getTaskPlan(id, owner);
    // 진행 중인 세션을 기록해 두면 Ctrl+C·예외 때 모두 내릴 수 있다
    for (const lane of plan.lanes) if (lane.sessionId) activeSessions.add(lane.sessionId);
    if (plan.integration?.sessionId) activeSessions.add(plan.integration.sessionId);
    if (statuses.includes(plan.status)) return plan;
    if (Date.now() - started > timeoutMs) throw new Error(`시간 초과: ${message}`);
    await delay(POLL_MS);
  }
}

function serviceUrl(snapshot: { services: Array<{ name: string; url?: string }> } | undefined, name: string): string | undefined {
  return snapshot?.services.find((service) => service.name === name)?.url;
}

function timestamp(): string {
  const now = new Date();
  const pad = (value: number) => String(value).padStart(2, '0');
  return `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
}

/**
 * CLI 백엔드 로그인 확인. 쓰는 CLI마다 시작 전에 한 번 부른다(계획 기본 + 레인 백엔드).
 * 실패하면 false를 돌려주고 호출자가 종료 코드 3으로 멈춘다. 프롬프트를 보내지 않으므로 모델 사용량을 쓰지 않는다
 */
async function preflightCli(backend: Backend, cwd: string): Promise<boolean> {
  if (backend === 'openai') return true;
  if (backend === 'claude-code') {
    const { preflightClaudeCode } = await import('@jangseung/agent');
    // 띄우는 폴더는 빈 임시 폴더다(#1845). 작업 폴더는 실행 파일을 고르지 않는 폴더로만 넘긴다
    const preflight = await preflightClaudeCode({ projectRoot: cwd });
    if (!preflight.ok) {
      console.error(`로컬 Claude Code를 쓸 수 없습니다: ${preflight.reason}`);
      return false;
    }
    console.log(`로컬 Claude Code 로그인 확인: ${preflight.account.subscriptionType ?? preflight.account.apiKeySource ?? '로그인 계정'}`);
    return true;
  }
  if (backend === 'codex') {
    const { preflightCodex } = await import('@jangseung/agent');
    const preflight = await preflightCodex();
    if (!preflight.ok) {
      console.error(`로컬 Codex를 쓸 수 없습니다: ${preflight.reason}`);
      return false;
    }
    console.log('로컬 Codex 로그인 확인');
    return true;
  }
  if (backend === 'opencode') {
    const { preflightOpenCode } = await import('@jangseung/agent');
    const preflight = await preflightOpenCode();
    if (!preflight.ok) {
      console.error(`로컬 OpenCode를 쓸 수 없습니다: ${preflight.reason}`);
      return false;
    }
    console.log('로컬 OpenCode 확인');
    return true;
  }
  const { preflightCommandCode } = await import('@jangseung/agent');
  const preflight = await preflightCommandCode();
  if (!preflight.ok) {
    console.error(`로컬 Command Code를 쓸 수 없습니다: ${preflight.reason}`);
    return false;
  }
  console.log('로컬 Command Code 로그인 확인');
  return true;
}

async function main(): Promise<void> {
  const args = parseArgs(process.argv.slice(2));
  // 백엔드와 사용 한도 정책은 Docker를 건드리기 전에 확정한다(모델 경로를 조용히 고르지 않는다)
  const choice = resolveBackend({ dry: args.dry, backend: args.backend, model: args.model });
  const backend = choice.backend;
  if (args.freeOnly) await assertFreeOnlyModel(backend, choice.model);
  const rateLimit = resolveRateLimitPolicy(args.onRateLimit, args.rateLimitWaitMinutes);
  // environment 실패가 연달아 몇 번이면 멈출지(이슈 #411). Docker를 건드리기 전에 값부터 확인한다
  const maxEnvFailures = resolveMaxEnvFailures(args.maxEnvFailures);
  // 검증 범위(--verify). 기본 full(지금과 같다). light면 레인·통합 실행이 가볍게 확인한다
  const verify = resolveVerify(args.verify);
  // 자가 확인 범위(--self-check). 스튜디오 서버 코드가 같은 프로세스에서 돌므로 환경 변수로 모든 세션에 적용한다
  const selfCheck = resolveSelfCheck(args.selfCheck);
  process.env.JANGSEUNG_SELF_CHECK = selfCheck;
  // 레인 백엔드(--lane-backend)도 시작 전에 확정한다. 모르는 레인 그룹·백엔드는 여기서 오류를 낸다
  const laneBackendChoices = parseLaneBackends(args.laneBackends);
  const laneBackends: LaneBackends = new Map(
    [...laneBackendChoices].map(([group, lane]) => [group, { backend: sessionBackendOf(lane.backend), ...(lane.model ? { model: lane.model } : {}) }]),
  );
  // 단가 표도 시작 전에 읽는다. 값은 파일로만 받고 코드에 적지 않는다(잘못된 파일이면 Docker를 건드리기 전에 멈춘다)
  const prices = args.prices ? await loadPriceTable(args.prices) : undefined;
  const dry = args.dry;
  const repeats = args.repeats ?? (dry ? 1 : 3);
  if (!Number.isInteger(repeats) || repeats < 1) throw new Error(`--repeats는 1 이상의 정수여야 합니다 (지금 값: ${args.repeats})`);
  const tasks = selectTasks(args.taskIds, dry);
  const strategies = selectStrategies(args.strategies, dry);
  const topology = parseTopology(args.topology);
  // P0는 로컬 Claude Code 전용이다. Docker·모델을 건드리기 전에 백엔드를 확인한다
  assertPlainBaselineBackend(backend, strategies);
  // 조율 전략(S2·S3·S5·S6·S7)은 게시판(post_note·read_notes)을 지원하는 백엔드에서만 쓴다. 지원 표는 한 곳(backendSupportsBoard)에서만 본다
  assertCoordinationBackend(strategies, backend, laneBackendChoices);
  // 레인은 세션 터미널에서 돈다(채팅식 실행은 없다). 터미널로 못 띄우는 백엔드·전략·검증 범위는 여기서 막는다
  assertTerminalBench({ backend, laneBackends: laneBackendChoices, strategies, verify });
  // P0는 b-studio 게이트를 쓰지 않아 verify가 적용되지 않는다. light와 함께 주면 무시하고 한 줄 알린다
  const verifyWarning = verifyNotice(verify, strategies);
  if (verifyWarning) console.warn(verifyWarning);
  // 계약 출처도 시작 전에 확정한다. model 계약을 계약을 쓰지 않는 전략과 함께 돌리면 무엇을 잰 것인지 알 수 없다
  const contractsSource = resolveContractsSource(args.contracts);
  assertContractsStrategy(contractsSource, strategies);
  assertContractsBackend(contractsSource, backend);
  // 테스트를 함께 건네는 옵션(이슈 #650). 거부 규칙은 Docker를 건드리기 전에 확인한다. P0는 --dry가 조용히 빼기 전의 값(args.strategies)으로 본다
  const handoff = resolveHandoff({ handoffTests: args.handoffTests, protectHandoff: args.protectHandoff, requestedStrategies: args.strategies, taskIds: tasks.map((task) => task.id) });
  if (handoff && strategies.some((strategy) => strategy !== 'S0')) {
    console.warn(
      '경고: 건넨 테스트는 S0(한 레인)에서 쓰도록 만들었습니다. 레인을 나누는 전략에서는 web 레인의 게이트도 api-unit을 돌려 건넨 테스트에 걸릴 수 있고, ' +
        '레인 사이 합치기가 보호 경로 때문에 막힐 수 있어 결과를 S0와 같은 뜻으로 읽을 수 없습니다.',
    );
  }
  // S0는 api·web 작업을 한 레인에 넣는다. 레인 백엔드가 갈리면 한 세션으로 돌릴 수 없으므로 시작 전에 막는다
  if (strategies.includes('S0')) {
    const serverLaneBackend = sessionBackendOf(backend);
    const effective = (group: BenchLaneGroup) => (laneBackendChoices.get(group) ? sessionBackendOf(laneBackendChoices.get(group)!.backend) : serverLaneBackend);
    if (effective('api') !== effective('web')) {
      throw new Error(`S0는 api·web 작업을 한 레인에 넣어 레인 백엔드가 갈릴 수 없습니다 (api: ${effective('api')}, web: ${effective('web')}). S1 이상에서 쓰세요`);
    }
  }

  // 1. 사전 확인 — 다른 프로젝트 컨테이너가 있으면 여기서 멈춘다
  const dockerMemTotal = preflight(args.force);

  // 2. 백엔드별 준비
  const requestedModel = backend === 'claude-code' ? choice.model! : backend === 'codex' || backend === 'commandcode' || backend === 'opencode' ? choice.model ?? 'default' : dry ? 'dry' : requiredEnv('BENCH_UPSTREAM_MODEL');

  const concurrency = resolveConcurrency(args.concurrency);
  if (concurrency > 1) {
    // 동시 실행(--concurrency N). 이 프로세스는 실행을 직접 돌리지 않는다 — 스스로(run.ts)를 자식 프로세스로 최대 N개까지
    // 띄우고 결과를 모은다(concurrent-run.ts). 자식마다 process.env·workRoot·프록시 포트·샌드박스 프로젝트 이름이 따로다
    await memoryGuard(EXAMPLES_DIR, args.force, concurrency);
    const outRoot = args.out ? path.resolve(args.out) : path.join(homedir(), '.cache/jangseung/bench/coordination', timestamp());
    // openai 백엔드의 상류 키. 자식 결과는 이미 각자 가려서 쓰지만, 자식이 죽어 부모가 만드는 대체 행(synthesizeCrashRow)에도 같은 규칙을 적용한다
    const mergeSecrets = backend === 'openai' ? [dry ? 'dry' : requiredEnv('BENCH_UPSTREAM_API_KEY')].filter((value) => value.length >= 8) : [];
    await runConcurrent({
      args,
      concurrency,
      backend,
      requestedModel,
      tasks,
      strategies,
      repeats,
      outRoot,
      dockerMemTotal,
      commitAtStart: gitCommit(),
      gitAtStart: gitMeta(gitState()),
      contractsSource,
      verify,
      topology,
      laneBackends,
      rateLimit,
      integrationChecks: args.integrationChecks ?? false,
      selfCheck,
      secrets: mergeSecrets,
    });
    return;
  }

  // 이 프로세스가 행·meta.json·summary.md에 남길 동시성 값. 자식 프로세스면 부모가 준 표시값(--child-concurrency),
  // 아니면 이 프로세스 자신의 --concurrency(직렬이면 1, 지금과 같다)
  const concurrencyForRecord = concurrencyLabel(args);
  const priceInput = price('BENCH_PRICE_INPUT_PER_M');
  const priceOutput = price('BENCH_PRICE_OUTPUT_PER_M');

  let proxy: ProxyHandle | undefined;
  let upstream: { baseUrl: string; close(): Promise<void> } | undefined;
  let secrets: string[] = [];
  if (backend === 'openai') {
    const upstreamApiKey = dry ? 'dry' : requiredEnv('BENCH_UPSTREAM_API_KEY');
    upstream = dry ? await startDryProvider() : { baseUrl: requiredEnv('BENCH_UPSTREAM_BASE_URL'), close: async () => {} };
    proxy = await startProxy({ upstreamBaseUrl: upstream.baseUrl, upstreamApiKey });
    secrets = dry ? [] : [upstreamApiKey].filter((value) => value.length >= 8);
  }

  const outRoot = args.out ? path.resolve(args.out) : path.join(homedir(), '.cache/jangseung/bench/coordination', timestamp());
  await mkdir(outRoot, { recursive: true });
  const workRoot = await mkdtemp(path.join(homedir(), '.cache/jangseung/bench-work-'));
  const activeSessions = new Set<string>();
  const startedAt = new Date().toISOString();
  // 실행 중에 작업 트리가 바뀌어도(병합·pull) 이미 올라간 코드는 시작 시점의 것이다. 그래서 커밋은 시작할 때 읽는다
  const stateAtStart = gitState();
  const commitAtStart = stateAtStart.shortCommit;

  let cleaned = false;
  const cleanup = async (): Promise<void> => {
    if (cleaned) return;
    cleaned = true;
    const { stopSession } = await import('../../lib/server/sessions');
    for (const id of activeSessions) await stopSession(id).catch(() => {});
    activeSessions.clear();
    await proxy?.close().catch(() => {});
    await upstream?.close().catch(() => {});
    await rm(workRoot, { recursive: true, force: true }).catch(() => {});
  };
  process.on('SIGINT', () => {
    void cleanup().finally(() => process.exit(130));
  });

  const rows: BenchRow[] = [];
  let abortReason: string | undefined;

  try {
    // 3. 임시 루트에 프로젝트 복사와 환경 변수 준비 (e2e와 같은 방식)
    const projectsDir = path.join(workRoot, 'projects');
    const projectDir = path.join(projectsDir, PROJECT_ID);
    const examplesDir = EXAMPLES_DIR;
    // P0는 실행마다 이 복사본을 처음 상태로 되돌려 Claude Code가 과제를 직접 고치게 한다
    const resetProject = async (): Promise<void> => {
      await rm(projectDir, { recursive: true, force: true });
      await cp(examplesDir, projectDir, { recursive: true, filter: (source) => !GENERATED_FILES.test(source) });
      const specFile = path.join(projectDir, 'studio.yaml');
      await writeFile(specFile, (await readFile(specFile, 'utf8')).replace(/^name: orders$/m, `name: ${PROJECT_ID}`));
    };
    await resetProject();
    // 조율 도구가 허용 목록에 없으면 S2·S3·S5·S6·S7이 S1과 같아진다. 결과를 모으기 전에 멈춘다
    const allowedTools = (await loadProject(projectDir)).spec.workflow?.allowedTools;
    const missing = strategies.flatMap((strategy) => missingCoordinationTools(strategy, allowedTools).map((name) => `${strategy}: ${name}`));
    if (missing.length > 0) {
      throw new Error(`조율 도구가 프로젝트 허용 목록(workflow.allowedTools)에 없어 전략이 동작하지 않습니다: ${missing.join(', ')}`);
    }

    await mkdir(path.join(workRoot, 'sessions'), { recursive: true });
    const benchEnv: Record<string, string> = {
      JANGSEUNG_AUTH: 'none',
      JANGSEUNG_PROJECTS_DIR: projectsDir,
      JANGSEUNG_SESSIONS_DIR: path.join(workRoot, 'sessions'),
      JANGSEUNG_TASK_PLANS_DIR: path.join(workRoot, 'task-plans'),
      JANGSEUNG_MODEL_OBSERVATIONS_FILE: path.join(workRoot, 'model-observations.json'),
      // 레인은 이 컴퓨터 방식 세션 터미널에서 돈다. Command Code 터미널은 실험 스위치가 필요하다
      JANGSEUNG_TERMINAL: 'host',
      ...(backend === 'commandcode' || [...laneBackendChoices.values()].some((lane) => lane.backend === 'commandcode') ? { JANGSEUNG_EXPERIMENTAL: '1' } : {}),
    };
    if (backend === 'openai') {
      const registryFile = path.join(workRoot, 'models.json');
      await writeFile(
        registryFile,
        JSON.stringify([
          {
            id: MODEL_ID,
            provider: 'openai',
            model: requestedModel,
            label: 'Bench upstream',
            capabilities: ['tools', 'json'],
            contextWindow: 200_000,
            pricing: { inputPerMillion: priceInput, outputPerMillion: priceOutput },
            baselineQuality: 0.8,
            baselineLatencyMs: 100,
            baseUrl: proxy!.baseUrl,
            apiKeyEnv: 'JANGSEUNG_BENCH_PROXY_KEY',
          },
        ]),
        { mode: 0o600 },
      );
      Object.assign(benchEnv, { JANGSEUNG_MODE: 'api', JANGSEUNG_MODEL_REGISTRY: registryFile, JANGSEUNG_BENCH_PROXY_KEY: 'local' });
    } else if (backend === 'claude-code') {
      // claude-code는 모델 레지스트리를 쓰지 않는다. 세션 생성도 고정 계획도 레지스트리를 요구하지 않는다
      Object.assign(benchEnv, { JANGSEUNG_MODE: 'claude-code', JANGSEUNG_CLAUDE_CODE_MODEL: requestedModel });
    } else if (backend === 'codex') {
      // codex도 모델 레지스트리를 쓰지 않는다. 모델을 주지 않으면 로그인 계정의 기본 모델을 쓴다
      Object.assign(benchEnv, { JANGSEUNG_MODE: 'codex' });
      if (choice.model) benchEnv.JANGSEUNG_CODEX_MODEL = choice.model;
    } else if (backend === 'opencode') {
      // opencode도 모델 레지스트리를 쓰지 않는다. 모델을 주지 않으면 러너의 무료 기본 모델을 쓴다
      Object.assign(benchEnv, { JANGSEUNG_MODE: 'opencode' });
      if (choice.model) benchEnv.JANGSEUNG_OPENCODE_MODEL = choice.model;
    } else {
      // commandcode도 모델 레지스트리를 쓰지 않는다. 모델을 주지 않으면 로그인 계정의 기본 모델을 쓴다
      Object.assign(benchEnv, { JANGSEUNG_MODE: 'commandcode' });
      if (choice.model) benchEnv.JANGSEUNG_CMD_MODEL = choice.model;
    }
    // 레인이 서버 모드와 다른 백엔드를 고르면 스튜디오가 세션별로 허용해야 한다(허용 목록은 서버가 정한다)
    const laneSessionBackends = [...new Set([...laneBackendChoices.values()].map((lane) => sessionBackendOf(lane.backend)))];
    if (laneSessionBackends.length > 0) benchEnv.JANGSEUNG_BACKENDS = laneSessionBackends.join(',');
    Object.assign(process.env, benchEnv);

    // 4. 로컬 CLI 로그인 확인. 쓰는 CLI마다 한 번씩(계획 기본 + 레인 백엔드). 프롬프트를 보내지 않으므로 모델 사용량을 쓰지 않는다
    for (const cli of cliBackendsInUse(backend, laneBackendChoices)) {
      if (!(await preflightCli(cli, projectDir))) {
        process.exitCode = 3;
        return;
      }
    }

    const taskPlans = await import('../../lib/server/task-plans');
    const sessions = await import('../../lib/server/sessions');
    const auth = await import('../../lib/server/auth');

    /** 모델 계약 원문은 결과 폴더에 따로 남긴다(요약·JSONL에는 수치만 넣는다) */
    const saveContracts = async (name: string, payload: unknown): Promise<void> => {
      const directory = path.join(outRoot, 'contracts');
      await mkdir(directory, { recursive: true });
      await writeFile(path.join(directory, `${name}.json`), redact(JSON.stringify(payload, null, 2), secrets), { mode: 0o600 });
    };

    /** 테스트를 건넨 실행의 마지막 보고 원문도 결과 폴더에 따로 남긴다(#653) */
    const saveReports = async (name: string, payload: unknown): Promise<void> => {
      const directory = path.join(outRoot, 'reports');
      await mkdir(directory, { recursive: true });
      await writeFile(path.join(directory, `${name}.json`), redact(JSON.stringify(payload, null, 2), secrets), { mode: 0o600 });
    };

    const context: RunContext = {
      taskPlans,
      sessions,
      localUser: auth.LOCAL_USER,
      backend,
      proxy,
      priceInput,
      priceOutput,
      requestedModel,
      planModelId: planModelId(backend, requestedModel, MODEL_ID),
      topology,
      laneBackends,
      integrationChecks: args.integrationChecks ?? false,
      verify,
      selfCheck,
      contractsSource,
      ...(prices ? { prices } : {}),
      concurrency: concurrencyForRecord,
      ...(handoff ? { handoff } : {}),

      projectDir,
      resetProject,
      saveContracts,
      saveReports,
    };

    // 5. 반복·과제·전략 순서. 반복마다 전략 순서를 뒤집어 시간에 따른 환경 변화가 한 전략에 몰리지 않게 한다
    // --order-start·--repeat-index는 내부용이다(동시 실행 부모가 자식 하나에 단위 하나를 맡길 때만 준다).
    // 그 밖에는 항상 생략되어 지금과 같이 order=0에서 시작해 1..repeats를 모두 돈다
    let order = args.orderStart ?? 0;
    const record = async (task: BenchTask, strategy: Strategy, repeat: number, retryOf?: number): Promise<BenchRow> => {
      order += 1;
      console.log(`[${order}] 반복 ${repeat}/${repeats} · ${task.id} · ${strategy} (${STRATEGY_LABELS[strategy]})${retryOf === undefined ? '' : ` (재시도 of ${retryOf})`}`);
      const row = await runOnce(context, task, strategy, order, repeat, activeSessions);
      const stored: BenchRow = retryOf === undefined ? row : { ...row, retryOf };
      rows.push(stored);
      await appendFile(path.join(outRoot, 'results.jsonl'), `${redact(JSON.stringify(stored), secrets)}\n`);
      console.log(`    → ${stored.success ? '성공' : stored.category} (계획 ${stored.planStatus}${stored.detail ? ` · ${stored.detail.slice(0, 120)}` : ''})`);
      return stored;
    };

    // --repeat-index가 있으면(자식 프로세스) 그 반복 번호 하나만 돈다. 없으면 지금과 같이 1..repeats를 모두 돈다
    const repeatStart = args.repeatIndex ?? 1;
    const repeatEnd = args.repeatIndex ?? repeats;
    // environment 실패 연속 횟수(이슈 #411, 실험 E10). environment가 아닌 결과가 하나라도 끼면 0으로 돌아간다
    let envFailureStreak = 0;
    for (let repeat = repeatStart; repeat <= repeatEnd && !abortReason; repeat += 1) {
      const ordered = repeat % 2 === 1 ? strategies : [...strategies].reverse();
      for (const task of tasks) {
        for (const strategy of ordered) {
          let row = await record(task, strategy, repeat);
          // 남은 컨테이너가 있으면 재시도하지 않고 아래 '남은 컨테이너' 중단 경로로 멈춘다
          if (row.leftoverContainers.length === 0 && row.category === 'rate_limited' && rateLimit.policy === 'wait') {
            console.warn(`사용 한도에 걸렸습니다. ${rateLimit.waitMinutes}분 기다린 뒤 같은 실행을 한 번만 다시 시도합니다.`);
            await delay(rateLimit.waitMinutes * 60_000);
            row = await record(task, strategy, repeat, row.order);
          }
          if (row.leftoverContainers.length > 0) {
            abortReason = `남은 컨테이너가 있어 멈춥니다: ${row.leftoverContainers.join(', ')}`;
            console.error(abortReason);
            break;
          }
          if (row.category === 'rate_limited') {
            abortReason =
              rateLimit.policy === 'wait'
                ? '다시 시도한 실행도 사용 한도에 걸려 멈춥니다.'
                : `사용 한도에 걸려 멈춥니다 (--on-rate-limit wait로 기다렸다 다시 시도할 수 있습니다).`;
            console.error(abortReason);
            break;
          }
          // environment가 연달아 한도에 이르면 네트워크 등 환경 장애로 보고 멈춘다. 같은 원인으로 남은 실행을
          // 모두 돌리며 시간(토큰)을 쓰는 대신, 이미 남긴 결과는 그대로 두고 사람이 원인을 보게 한다
          envFailureStreak = nextEnvFailureStreak(envFailureStreak, row.category);
          if (envFailuresExceeded(envFailureStreak, maxEnvFailures)) {
            abortReason = envFailureAbortMessage(envFailureStreak, maxEnvFailures);
            console.error(abortReason);
            break;
          }
        }
        if (abortReason) break;
      }
    }
  } finally {
    await cleanup();
  }

  const finishedAt = new Date().toISOString();
  const observedModels = [...new Set(rows.flatMap((row) => row.observedModels))];
  await writeFile(
    path.join(outRoot, 'summary.md'),
    redact(summarize(rows, { backend, requestedModel, contracts: contractsSource, verify, concurrency: concurrencyForRecord }), secrets),
  );
  await writeFile(
    path.join(outRoot, 'meta.json'),
    redact(
      JSON.stringify(
        {
          startedAt,
          finishedAt,
          dry,
          backend,
          requestedModel,
          observedModels,
          dockerMemTotal,
          gitCommit: commitAtStart,
          ...gitMeta(stateAtStart),
          // 끝날 때 다르면 기록한다. 결과를 해석할 때 어느 코드로 돌았는지 헷갈리지 않게
          ...(gitCommit() === commitAtStart ? {} : { gitCommitAtEnd: gitCommit() }),
          tasks: tasks.map((task) => task.id),
          strategies,
          topology,
          // 레인 그룹 → { backend, model }. 비어 있으면 모든 레인이 계획 기본(서버 모드)
          laneBackends: Object.fromEntries(laneBackends),
          contracts: contractsSource,
          pricesPath: args.prices,
          repeats,
          runs: rows.length,
          onRateLimit: rateLimit.policy,
          rateLimitWaitMinutes: rateLimit.waitMinutes,
          integrationChecks: args.integrationChecks ?? false,
          verify,
          selfCheck,
          concurrency: concurrencyForRecord,
          maxEnvFailures,
          ...(handoff ? { handoffTests: handoff.variant, protectHandoff: handoff.protect } : {}),
          abortReason,
        },
        null,
        2,
      ),
      secrets,
    ),
    { mode: 0o600 },
  );

  console.log(`\n결과: ${outRoot}`);
  console.log(`  results.jsonl (${rows.length}줄), summary.md, meta.json`);
  if (abortReason) process.exitCode = 1;
}

main().catch((error: unknown) => {
  console.error(describe(error));
  process.exitCode = 1;
});
