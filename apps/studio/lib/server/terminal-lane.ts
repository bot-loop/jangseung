import type { AgentUsage, RunMetrics } from '@jangseung/agent';
import type { StudioEvent } from '@/lib/studio-events';
import { terminalPasteText } from '@/lib/terminal';
import { openSessionTerminal, sessionTerminalAtStartScreen, sessionTerminalCliAlive, writeSessionTerminal } from './session-terminal';
import { limitWaitView } from './session-limit-wait';
import { cancelRun, getSnapshot, openTerminalRunId, sessionFolderTrustFailure, sessionHistory, sessionTerminalTarget, sessionUntrustedSource, setTerminalTaskContext, subscribe, type TerminalTaskContext } from './sessions';
import type { PlanTaskChecks } from './plan-task-checks';
import type { TaskCardDone } from './task-cards';

/**
 * 작업 카드의 한 작업을 세션 터미널에서 돌린다(#B6a). 카드를 레인으로 묶은 실행기가 이 모듈을 부른다:
 * 세션 터미널을 열고(open은 실행기가 한다) → CLI가 뜨기를 기다리고 → 요청을 붙여 넣고 →
 * 그 실행의 run_finished를 기다린다. 게이트·사용량·한도는 지금의 터미널 실행(sessions.ts) 그대로 적용된다.
 *
 * deps는 테스트가 바꿔 끼우는 자리다(터미널·세션 시계를 가짜로 둔다). 실제 값이 기본이다.
 */
export interface TerminalLaneDriver {
  /** 세션 터미널을 연다(크기 120×32). 이미 열려 있으면 크기만 맞춘다 */
  open(sessionId: string): Promise<void>;
  /** 터미널 안에 CLI가 떠 있는가 */
  cliAlive(sessionId: string): boolean;
  /** 터미널에 키 입력(바이트)을 보낸다 */
  write(sessionId: string, data: string): void;
}

export interface TerminalTaskOptions {
  /**
   * 이 카드가 쓸 수 있는 경로(작업 복사본 기준 상대). 터미널 실행의 쓰기 범위로 건다.
   * **빈 목록은 "어디에도 쓰지 못한다"는 뜻이다**(허용 목록이라 빈 것은 모두 범위 밖). 범위를 걸지 않으려면(Fleet) undefined로 둔다 —
   * 그러면 카드 맥락을 걸지 않아 지금의 일반 터미널 실행과 같다
   */
  writableScope: readonly string[] | undefined;
  /** 이 카드의 완료 검사. 이 실행 동안만 게이트의 test 단계에 더한다 */
  doneTests: readonly TaskCardDone[];
  /** 명세 파일의 작업에만 더 거는 확인(계약 파일, 나와야 하는 파일, 시도 상한). 쓰기 범위가 있을 때만 걸린다 */
  plan?: PlanTaskChecks;
  /** 우리가 붙여 넣은 요청의 run_started를 잡은 순간 한 번 부른다(그 실행의 runId). 이후 이벤트를 runId로 받으려는 쪽이 쓴다 */
  onStarted?: (runId: string) => void;
  /** 지금 무엇을 기다리는지 화면에 알린다(없으면 undefined). human이 참이면 사람이 그 칸에서 답해야 이어진다 */
  onWaiting?: (note: string | undefined, human?: boolean) => void;
}

export interface TerminalTaskDeps {
  driver: TerminalLaneDriver;
  subscribe: (sessionId: string, listener: (event: StudioEvent) => void) => () => void;
  readEvents: (sessionId: string) => StudioEvent[];
  setTaskContext: (sessionId: string, context: TerminalTaskContext | undefined) => void;
  /** 세션이 아직 살아 있는가를 알기 위한 상태 읽기 */
  status: (sessionId: string) => string | undefined;
  /**
   * 그 세션에 걸린 "사람을 기다림" 표시(없으면 undefined, B7). 실행을 기다리는 동안 카드 레인에 그대로 보여 준다
   */
  attention: (sessionId: string) => { kind: string; message: string } | undefined;
  /** 사용 한도에 걸린 실행을 닫지 않고 기다리는 중인가(ADR-385). 사람을 부르지 않는다 */
  limitWaiting: (sessionId: string) => boolean;
  /** 그 세션에 열려 있는 터미널 실행의 id(없으면 undefined). 비정상 종료 뒤 남은 실행을 찾는다 */
  openRunId: (sessionId: string) => string | undefined;
  /** 실행 하나를 취소한다(CLI에 Esc, 중단 신호를 받은 쪽이 되돌리고 닫는다) */
  cancelRun: (sessionId: string, runId: string) => void;
  /** 그 세션 폴더의 신뢰를 미리 적지 못한 사유(적었거나 적으려 하지 않았으면 undefined). 있을 때만 폴더 신뢰 안내를 보인다 */
  trustFailure: (sessionId: string) => string | undefined;
  /** 사람이 claude에서 한 번 믿으면 다음 세션부터 묻지 않게 되는 원본 폴더. 믿어도 다시 묻는 세션이면 undefined */
  untrustedSource: (sessionId: string) => string | undefined;
  /** CLI가 시작 창에서 사람의 답을 기다린다고 보이는가 */
  atStartScreen: (sessionId: string) => boolean;
  /** 취소한 실행이 닫히기를 기다리는 상한. 넘으면 맥락을 지우지 않고 남긴다 */
  closeTimeoutMs: number;
  /** CLI가 뜨기를 기다리는 상한 */
  cliTimeoutMs: number;
  /** 붙여 넣은 요청이 실행으로 이어지기를 기다리는 상한(Enter를 한 번 더 보낸 뒤 이 시간을 또 기다린다) */
  submitTimeoutMs: number;
  /** 그 실행의 run_finished를 기다리는 상한 */
  runTimeoutMs: number;
  /** run_finished 뒤 늦게 오는 텔레메트리를 더 기다리는 시간(#726) */
  usageGraceMs: number;
  /** 기다리는 동안 다시 확인하는 주기 */
  pollMs: number;
  sleep: (ms: number) => Promise<void>;
}

/** 이 모듈 안 기본 driver. 실행기(task-plans)가 터미널을 열 때도 이것을 쓴다 */
export const terminalLaneDriver: TerminalLaneDriver = {
  open: async (sessionId) => {
    await openSessionTerminal(sessionId, sessionTerminalTarget(sessionId), { cols: 120, rows: 32 }, undefined, { awaitCli: true });
  },
  cliAlive: (sessionId) => sessionTerminalCliAlive(sessionId),
  write: (sessionId, data) => writeSessionTerminal(sessionId, data),
};

// 세션 작업 복사본은 Git 저장소라, claude가 새 세션 폴더마다 폴더 신뢰를 묻는다(상위 폴더의 신뢰는 일반 폴더에는
// 이어지지만 Git 저장소인 하위 폴더에는 이어지지 않는다 — claude 2.1.302 실측). b-studio는 자기가 만든 세션 폴더를 세션을 만들 때
// claude의 설정 파일에 미리 적는다(ADR-222). 그래서 안내는 그 기록이 실패했을 때만 보인다. 권한 확인 창은 대신 고르지 않는다
const WAIT_CLI_NOTE = '터미널의 claude가 뜨기를 기다립니다.';

function trustFailureNote(reason: string): string {
  return `${WAIT_CLI_NOTE} 이 세션 폴더의 신뢰를 미리 적지 못했습니다(${reason}) — claude가 폴더 신뢰를 물으면 격자에서 그 칸을 열어 "Yes, I trust this folder"를 고르세요.`;
}

/** 기다리는 시간도 작업의 상한 안에서 센다: 기다림이 상한을 늘리지 않는다 */
function limitWaitNote(deps: TerminalTaskDeps): string {
  return `사용 한도에 걸려 CLI가 이어 가기를 기다립니다. 기다리는 시간도 이 작업의 상한(${Math.round(deps.runTimeoutMs / 60_000)}분)에 들어가고, 넘으면 실패로 닫고 되돌립니다.`;
}

/** CLI가 시작 창에서 멈췄다(보통은 폴더 신뢰). 대신 고르지 않는다(ADR-222). 답하는 명령은 보이는 쪽이 세션 id로 붙인다 */
function startScreenNote(sessionId: string, deps: TerminalTaskDeps): string {
  const source = deps.untrustedSource(sessionId);
  const failure = deps.trustFailure(sessionId);
  const trust = source
    ? ` 폴더 신뢰를 묻는 것이면, 원본 폴더(${source})에서 claude를 한 번 켜 신뢰를 고르면 다음부터 묻지 않습니다.`
    : failure
      ? ` 폴더 신뢰를 미리 적지 못했습니다(${failure}).`
      : '';
  return `CLI가 시작 창에서 사람의 답을 기다립니다(폴더 신뢰 등). ${Math.ceil(deps.cliTimeoutMs / 60_000)}분 안에 답하지 않으면 실패합니다.${trust}`;
}

/**
 * 비정상 종료 뒤 맥락을 남길 때 오류 글에 덧붙이는 안내(#B6a 수정 5). 남아 있다는 사실과 푸는 방법(세션을 멈추기)을 적는다.
 * 우리 실행이 아직 시작되지 않았으면 붙여 넣은 글이 나중에 들어갈 수 있다는 것을, 시작됐으면 실행이 남아 있다는 것을 적는다
 */
const LEFTOVER_QUEUED_NOTE = '[jangseung] 붙여 넣은 요청이 나중에 들어갈 수 있어 카드의 쓰기 범위를 그 세션에 남겨 둡니다. 풀려면 세션을 멈추세요.';
const LEFTOVER_RUN_NOTE = '[jangseung] 카드의 쓰기 범위가 그 세션에 남아 있습니다 — 실행을 닫지 못했습니다. 풀려면 세션을 멈추세요.';

/** 쓰기 범위를 걸지 않은 실행(Fleet)이 비정상 종료한 뒤 덧붙이는 안내. 남길 맥락이 없어 요청이 남아 있을 수 있다는 사실만 적는다 */
const LEFTOVER_UNSCOPED_NOTE = '[jangseung] 붙여 넣은 요청이 터미널에 남아 나중에 들어갈 수 있습니다. 세션을 열어 확인하세요.';

const defaultDeps: TerminalTaskDeps = {
  driver: terminalLaneDriver,
  subscribe,
  readEvents: sessionHistory,
  setTaskContext: setTerminalTaskContext,
  status: (sessionId) => getSnapshot(sessionId)?.status,
  attention: (sessionId) => getSnapshot(sessionId)?.terminalAttention,
  limitWaiting: (sessionId) => limitWaitView(sessionId) !== undefined,
  openRunId: openTerminalRunId,
  cancelRun,
  trustFailure: sessionFolderTrustFailure,
  untrustedSource: (sessionId) => sessionUntrustedSource(sessionId),
  atStartScreen: (sessionId) => sessionTerminalAtStartScreen(sessionId),
  closeTimeoutMs: 60_000,
  cliTimeoutMs: 10 * 60_000,
  submitTimeoutMs: 30_000,
  runTimeoutMs: 30 * 60_000,
  usageGraceMs: 2_000,
  pollMs: 500,
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
};

export interface TerminalTaskResult {
  runId: string;
  status: string;
  summary: string;
  usage?: AgentUsage;
  metrics?: RunMetrics;
  durationMs?: number;
  /** CLI가 텔레메트리로 알려 온 이 실행의 비용 합(달러). 하나도 없으면 없다(0으로 채우지 않는다) */
  costUsd?: number;
}

/**
 * 카드의 한 작업을 세션 터미널에서 돌린다.
 *  1. 카드 맥락(쓰기 범위·완료 검사)을 세션에 건다 — 게이트와 쓰기 검사가 이 값을 본다
 *  2. CLI가 뜰 때까지 기다린다(폴더 신뢰 확인을 사람이 눌러 줘야 할 수 있다)
 *  3. 붙여 넣기 전에 열린 실행이 없어질 때까지 기다린 뒤, 이벤트를 구독하고 요청을 붙여 넣는다(bracketed paste + Enter)
 *  4. 우리가 붙여 넣은 글의 run_started를 기다린다(다른 요청의 실행은 무시). 오지 않으면 Enter를 한 번 더 보낸다
 *  5. 그 runId의 run_finished를 기다리고, 늦게 온 텔레메트리까지 더해 사용량을 만든다
 *  6. 맥락은 **우리 실행의 run_finished를 받았거나 세션이 멈췄을 때만** 지운다. 그 밖의 비정상 종료는 열린 실행을
 *     취소해 보되 맥락을 남긴다(붙여 넣은 글이 나중에 들어가 계속 돌 수 있으므로) — 오류 글에 남은 사실과 푸는 방법을 적는다
 */
export async function runTerminalTask(
  sessionId: string,
  request: string,
  options: TerminalTaskOptions,
  overrides?: Partial<TerminalTaskDeps>,
): Promise<TerminalTaskResult> {
  const deps: TerminalTaskDeps = { ...defaultDeps, ...overrides };
  if (options.writableScope !== undefined) deps.setTaskContext(sessionId, { writableScope: options.writableScope, doneTests: options.doneTests, ...(options.plan ? { plan: options.plan } : {}) });
  let unsubscribe: (() => void) | undefined;
  /** 붙여 넣은 뒤인가. 이 뒤로는 터미널의 실행이 열려 있을 수 있다 */
  let pasted = false;
  /** 우리가 붙여 넣은 요청의 실행을 잡았는가(그 실행의 run_finished만 정상 종료로 본다) */
  let ourRunStarted = false;
  try {
    // 1·2. CLI가 뜰 때까지 기다린다
    await waitForCli(sessionId, deps, options.onWaiting);
    options.onWaiting?.(undefined);

    const pasteText = terminalPasteText(request);
    if (!pasteText) throw new Error('붙여 넣을 요청 글이 비어 있습니다');

    // 4. 붙여 넣기 전에 열린 실행이 없을 때까지 기다린다 — 열린 실행에 우리 글이 이어 붙으면(terminal_prompt)
    // 우리 run_started가 오지 않는다. 상한을 넘으면 붙여 넣지 않는다(아직 붙여 넣기 전이라 맥락은 지워도 된다)
    if (!(await waitForNoOpenRun(sessionId, deps))) throw new Error('터미널에 앞선 실행이 남아 있어 요청을 붙여 넣지 않았습니다(시간 안에 끝나지 않았습니다)');

    // 3. 이벤트를 구독한 뒤 붙여 넣는다. 이미 있던 실행(앞 작업 등)은 건너뛰고, 우리가 붙여 넣은 글의 실행만 잡는다
    const box: { started?: Extract<StudioEvent, { type: 'run_started' }>; finished?: Extract<StudioEvent, { type: 'run_finished' }> } = {};
    const usages: Array<{ runId: string; usage: AgentUsage; costUsd?: number }> = [];
    const seen = new Set(deps.readEvents(sessionId).flatMap((event) => (event.type === 'run_started' ? [event.runId] : [])));
    unsubscribe = deps.subscribe(sessionId, (event) => {
      if (event.type === 'run_started' && event.via === 'terminal' && box.started === undefined && !seen.has(event.runId) && isOurRequest(event.request, pasteText)) {
        box.started = event;
        // 폴링을 기다리지 않고 바로 알린다 — 그 사이 오는 체크포인트 같은 이벤트를 알리는 쪽이 놓치지 않게
        try {
          options.onStarted?.(event.runId);
        } catch {
          // 알림 실패가 실행을 깨뜨리면 안 된다
        }
      } else if (event.type === 'run_usage') usages.push({ runId: event.runId, usage: event.usage, ...(event.costUsd !== undefined ? { costUsd: event.costUsd } : {}) });
      else if (event.type === 'run_finished' && box.started !== undefined && event.runId === box.started.runId) box.finished = event;
    });
    deps.driver.write(sessionId, `\x1b[200~${pasteText}\x1b[201~`);
    pasted = true;
    deps.driver.write(sessionId, '\r');

    // 4. 요청이 실행으로 이어졌는가. 안 되면 Enter를 한 번 더 보낸다
    let started = await waitFor(sessionId, deps, deps.submitTimeoutMs, () => box.started);
    if (!started) {
      deps.driver.write(sessionId, '\r');
      started = await waitFor(sessionId, deps, deps.submitTimeoutMs, () => box.started);
    }
    if (!started) throw new Error('요청이 터미널의 claude에 들어가지 않았습니다(입력 줄에 글이 남아 있으면 그 칸에서 Enter를 누르세요)');
    ourRunStarted = true;

    // 5. 그 실행의 끝을 기다린다. 기다리는 동안 CLI가 확인 창에서 멈추면 카드에 그 사실을 보여 준다(B7)
    const finished = await waitForRun(sessionId, deps, () => box.finished, options.onWaiting);
    if (!finished) throw new Error(`터미널 실행이 ${Math.round(deps.runTimeoutMs / 60_000)}분 안에 끝나지 않았습니다${deps.limitWaiting(sessionId) ? '(사용 한도에 걸려 CLI가 이어 가기를 기다리던 중이었습니다)' : ''}`);
    await deps.sleep(deps.usageGraceMs);
    const ofRun = usages.filter((entry) => entry.runId === started!.runId);
    const usage = ofRun.length > 0 ? sumUsage(ofRun.map((entry) => entry.usage)) : finished.usage;
    // 비용은 하나라도 알려 온 것이 있을 때만 싣는다(없으면 필드를 두지 않는다 — 0과 모름을 구분한다)
    let costUsd: number | undefined;
    for (const entry of ofRun) if (entry.costUsd !== undefined) costUsd = (costUsd ?? 0) + entry.costUsd;
    // 정상 종료: 기다린 실행이 닫혔다. 맥락을 지우고 결과를 돌려준다
    deps.setTaskContext(sessionId, undefined);
    return {
      runId: started.runId,
      status: finished.status,
      summary: finished.summary,
      ...(usage ? { usage } : {}),
      ...(finished.metrics ? { metrics: finished.metrics } : {}),
      ...(finished.durationMs !== undefined ? { durationMs: finished.durationMs } : {}),
      ...(costUsd !== undefined ? { costUsd } : {}),
    };
  } catch (error) {
    // 붙여 넣은 뒤에는 우리 요청의 run_finished를 받았거나 세션이 멈췄을 때만 지운다(#B6a 수정 5).
    // 세션이 멈추면 실행도 맥락도 의미가 없다(이어서 작업하면 새 세션 객체라 맥락이 사라진다)
    const status = deps.status(sessionId);
    if (status === 'stopped' || status === 'failed') {
      deps.setTaskContext(sessionId, undefined);
      throw error;
    }
    // 붙여 넣기 전이면 이 세션에 우리 요청이 들어가지 않았다 — 지워도 된다
    if (!pasted) {
      deps.setTaskContext(sessionId, undefined);
      throw error;
    }
    // 그 밖의 비정상 종료: 열린 실행을 취소해 보되 맥락은 남긴다(닫힌 쪽). 붙여 넣은 글은 입력 줄·CLI 대기열에
    // 남아 나중에 들어가 계속 돌 수 있으므로, 지금 지우면 범위·완료 검사 없이 일하게 된다
    await cancelOpenRuns(sessionId, deps);
    const note = options.writableScope === undefined ? LEFTOVER_UNSCOPED_NOTE : ourRunStarted ? LEFTOVER_RUN_NOTE : LEFTOVER_QUEUED_NOTE;
    throw new Error(`${errorMessage(error)}\n${note}`);
  } finally {
    options.onWaiting?.(undefined);
    unsubscribe?.();
  }
}

/** AI 리뷰의 고침 결과(review-round.ts의 ReviewFixResult와 같은 꼴) */
export type TerminalReviewFixResult = { ok: true; checkpoint?: { sha: string; shortSha: string } } | { ok: false; error: string };

/**
 * AI 리뷰의 고침 요청을 세션 터미널에서 돌린다. 터미널을 열고 runTerminalTask로 붙여 넣어 그 실행의 끝을 기다린다.
 * 쓰기 범위는 걸지 않는다(리뷰 고침은 지금도 쓰기 범위가 없다). 끝난 실행이 done이 아니거나 터미널 실행이 던지면 ok: false다.
 * 체크포인트는 끝난 뒤 세션의 가장 최근 것을 읽는다(채팅식 고침과 같다)
 */
export async function runReviewFixOnTerminal(
  sessionId: string,
  request: string,
  options: { timeoutMs: number; latestCheckpoint: () => { sha: string; shortSha: string } | undefined },
  overrides?: Partial<TerminalTaskDeps>,
): Promise<TerminalReviewFixResult> {
  const driver = overrides?.driver ?? terminalLaneDriver;
  try {
    await driver.open(sessionId);
    const result = await runTerminalTask(sessionId, request, { writableScope: undefined, doneTests: [] }, { runTimeoutMs: options.timeoutMs, ...overrides });
    if (result.status !== 'done') return { ok: false, error: result.summary };
    const checkpoint = options.latestCheckpoint();
    return { ok: true, checkpoint: checkpoint ? { sha: checkpoint.sha, shortSha: checkpoint.shortSha } : undefined };
  } catch (error) {
    return { ok: false, error: errorMessage(error) };
  }
}

/**
 * 붙여 넣기 전에 열린 터미널 실행이 없어질 때까지 기다린다(#B6a 수정 5). 열린 실행에 우리 글이 이어 붙으면
 * (terminal_prompt) 우리 run_started가 오지 않기 때문이다. 없어지면 참, 상한을 넘거나 세션이 멈추면 거짓
 */
async function waitForNoOpenRun(sessionId: string, deps: TerminalTaskDeps): Promise<boolean> {
  const started = Date.now();
  for (;;) {
    if (deps.openRunId(sessionId) === undefined) return true;
    const status = deps.status(sessionId);
    if (status === 'stopped' || status === 'failed') return false;
    if (Date.now() - started > deps.submitTimeoutMs) return false;
    await deps.sleep(deps.pollMs);
  }
}

/**
 * 비정상 종료 뒤 열린 터미널 실행을 취소한다(#B6a 수정 5). 열린 실행이 바뀌면 그 실행도 취소하고,
 * 열린 실행이 없어질 때까지(또는 closeTimeoutMs까지) 기다린다. **맥락은 지우지 않는다** — 지우는 판단은
 * 부르는 쪽의 규칙(우리 실행의 run_finished 또는 세션 stopped/failed)만 따른다
 */
async function cancelOpenRuns(sessionId: string, deps: TerminalTaskDeps): Promise<void> {
  let cancelled: string | undefined;
  const started = Date.now();
  for (;;) {
    const runId = deps.openRunId(sessionId);
    if (runId === undefined) return;
    if (runId !== cancelled) {
      try {
        deps.cancelRun(sessionId, runId);
      } catch {
        // 그 사이 닫혔다. 다음 회차에 다시 본다
      }
      cancelled = runId;
    }
    if (Date.now() - started > deps.closeTimeoutMs) return;
    await deps.sleep(deps.pollMs);
  }
}

/**
 * run_started가 우리가 붙여 넣은 요청의 실행인가(#B6a 수정 5). CLI는 붙여 넣은 글을 `<pasted_content …>` 표시로
 * 감쌀 수 있으므로 그 표시를 지운 뒤, 붙여 넣은 글의 첫 줄(앞뒤 공백 정리, 80자까지)을 포함하는지 본다.
 * 사람이 그 사이 친 요청 등 다른 실행과 섞이지 않게 한다
 */
function isOurRequest(runRequest: unknown, pasteText: string): boolean {
  if (typeof runRequest !== 'string') return false;
  const stripped = runRequest.replace(/<\/?pasted_content[^>]*>/g, '');
  const firstLine = (pasteText.split('\n')[0] ?? '').trim().slice(0, 80);
  return firstLine !== '' && stripped.includes(firstLine);
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

async function waitForCli(sessionId: string, deps: TerminalTaskDeps, onWaiting: TerminalTaskOptions['onWaiting']): Promise<void> {
  const started = Date.now();
  let asking: boolean | undefined;
  for (;;) {
    const before = asking;
    asking = deps.atStartScreen(sessionId);
    if (asking !== before) {
      const trustFailure = deps.trustFailure(sessionId);
      onWaiting?.(asking ? startScreenNote(sessionId, deps) : trustFailure === undefined ? WAIT_CLI_NOTE : trustFailureNote(trustFailure), asking);
    }
    if (deps.driver.cliAlive(sessionId)) return;
    assertAlive(sessionId, deps);
    if (Date.now() - started > deps.cliTimeoutMs) throw new Error(asking ? 'CLI의 시작 창에 답이 없어 멈췄습니다(폴더 신뢰 등)' : `${WAIT_CLI_NOTE}\n시간 안에 뜨지 않았습니다`);
    await deps.sleep(deps.pollMs);
  }
}

/** 조건이 참이 될 때까지 기다린다. 상한을 넘으면 undefined. 기다리는 사이 세션이 멈추면 던진다 */
async function waitFor<T>(sessionId: string, deps: TerminalTaskDeps, timeoutMs: number, get: () => T | undefined): Promise<T | undefined> {
  const started = Date.now();
  for (;;) {
    const value = get();
    if (value !== undefined) return value;
    assertAlive(sessionId, deps);
    if (Date.now() - started > timeoutMs) return undefined;
    await deps.sleep(deps.pollMs);
  }
}

/**
 * 붙여 넣은 실행의 run_finished를 기다린다(B7). 기다리는 동안 세션에 "사람을 기다림" 표시가 걸리면(권한 확인 창·
 * 되묻기·입력 대기) 카드 레인에 그대로 보여 주고, 풀리면 지운다. 같은 문구를 되풀이하지 않으려고 바뀔 때만 onWaiting을 부른다
 */
async function waitForRun(
  sessionId: string,
  deps: TerminalTaskDeps,
  get: () => Extract<StudioEvent, { type: 'run_finished' }> | undefined,
  onWaiting: TerminalTaskOptions['onWaiting'],
): Promise<Extract<StudioEvent, { type: 'run_finished' }> | undefined> {
  const started = Date.now();
  let shown: string | undefined;
  for (;;) {
    const value = get();
    if (value !== undefined) return value;
    assertAlive(sessionId, deps);
    if (Date.now() - started > deps.runTimeoutMs) return undefined;
    const attention = deps.attention(sessionId);
    const note = attention ? `칸에서 claude가 확인을 기다립니다: ${attention.message}` : deps.limitWaiting(sessionId) ? limitWaitNote(deps) : undefined;
    if (note !== shown) {
      shown = note;
      // 입력 대기 알림(idle_prompt)은 CLI가 쉰다는 말이라 사람을 부르지 않는다
      onWaiting?.(note, attention !== undefined && attention.kind !== 'idle_prompt');
    }
    await deps.sleep(deps.pollMs);
  }
}

function assertAlive(sessionId: string, deps: TerminalTaskDeps): void {
  const status = deps.status(sessionId);
  if (status === 'stopped' || status === 'failed') throw new Error(`세션 ${sessionId}이 멈춰 요청을 기다리지 못했습니다 (${status})`);
}

function sumUsage(list: readonly AgentUsage[]): AgentUsage {
  return list.reduce<AgentUsage>(
    (total, usage) => ({
      inputTokens: total.inputTokens + usage.inputTokens,
      outputTokens: total.outputTokens + usage.outputTokens,
      cacheReadTokens: total.cacheReadTokens + usage.cacheReadTokens,
      cacheWriteTokens: total.cacheWriteTokens + usage.cacheWriteTokens,
    }),
    { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 },
  );
}
