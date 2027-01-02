import { describe, expect, it, vi } from 'vitest';
import type { StudioEvent } from '../studio-events';
import type { TaskCardDone } from './task-cards';

vi.mock('./sessions', () => ({
  getSnapshot: () => undefined,
  sessionHistory: () => [],
  sessionTerminalTarget: () => ({}),
  setTerminalTaskContext: () => {},
  subscribe: () => () => {},
  openTerminalRunId: () => undefined,
  cancelRun: () => {},
  sessionFolderTrustFailure: () => undefined,
}));
const opens = vi.hoisted(() => [] as unknown[][]);
vi.mock('./session-terminal', () => ({
  openSessionTerminal: async (...args: unknown[]) => void opens.push(args),
  sessionTerminalCliAlive: () => false,
  writeSessionTerminal: () => {},
}));

import { runReviewFixOnTerminal, runTerminalTask, terminalLaneDriver, type TerminalTaskDeps, type TerminalTaskOptions } from './terminal-lane';

const options = (overrides: Partial<TerminalTaskOptions> = {}): TerminalTaskOptions => ({ writableScope: ['api/src'], doneTests: [], ...overrides });

async function until(check: () => boolean, message: string): Promise<void> {
  const started = Date.now();
  while (!check()) {
    if (Date.now() - started > 2_000) throw new Error(message);
    await new Promise((resolve) => setTimeout(resolve, 2));
  }
}

function harness(
  config: {
    alive?: boolean | (() => boolean);
    startOnEnter?: number;
    runTimeoutMs?: number;
    closeTimeoutMs?: number;
    submitTimeoutMs?: number;
    /** 붙여 넣기 전에 열려 있는 실행 id */
    preOpen?: string;
    /** 첫 Enter에서 다른 요청의 run_started를 먼저 보낸다 */
    foreignFirst?: boolean;
    /** run_started.request를 <pasted_content>로 감싼다 */
    wrap?: boolean;
    /** 폴더 신뢰를 미리 적지 못한 사유(없으면 적었거나 적으려 하지 않은 것) */
    trustFailure?: string;
    /** 사람이 claude에서 한 번 믿으면 되는 원본 폴더 */
    untrustedSource?: string;
  } = {},
) {
  const writes: string[] = [];
  const contexts: Array<{ writableScope: readonly string[]; doneTests: readonly TaskCardDone[] } | undefined> = [];
  /** 가짜 세션 상태·열린 실행. 테스트가 바꿔 멈춤·늦은 종료·다른 실행을 흉내 낸다 */
  const state = { status: 'ready' as string, open: config.preOpen as string | undefined, cancels: [] as string[], attention: undefined as { kind: string; message: string } | undefined, startScreen: false };
  let listener: ((event: StudioEvent) => void) | undefined;
  let pastedText = '';
  let enters = 0;
  let runs = 0;
  let lastRunId = '';
  const startOnEnter = config.startOnEnter ?? 1;
  const alive = () => (typeof config.alive === 'function' ? config.alive() : (config.alive ?? true));

  const emit = (event: StudioEvent): void => listener?.(event);
  const driver = {
    open: async () => {},
    cliAlive: () => alive(),
    write: (_sessionId: string, data: string) => {
      writes.push(data);
      // bracketed paste로 들어온 우리 글을 기억한다 — run_started의 request와 견줄 때 쓴다
      if (data.startsWith('\x1b[200~')) {
        pastedText = data.slice('\x1b[200~'.length, -'\x1b[201~'.length);
        return;
      }
      if (data !== '\r') return;
      enters += 1;
      if (enters !== startOnEnter) return;
      if (config.foreignFirst) emit({ type: 'run_started', runId: 'foreign-1', request: '사람이 그 사이 친 다른 요청', via: 'terminal' });
      lastRunId = `run-${++runs}`;
      state.open = lastRunId;
      const requestText = config.wrap ? `<pasted_content id="x">\n${pastedText}\n</pasted_content id="x">` : pastedText;
      emit({ type: 'run_started', runId: lastRunId, request: requestText, via: 'terminal' });
    },
  };

  const deps: Partial<TerminalTaskDeps> = {
    driver,
    subscribe: (_sessionId, next) => {
      listener = next;
      return () => {
        listener = undefined;
      };
    },
    readEvents: () => [],
    setTaskContext: (_sessionId, context) => {
      contexts.push(context);
    },
    status: () => state.status,
    attention: () => state.attention,
    trustFailure: () => config.trustFailure,
    untrustedSource: () => config.untrustedSource,
    atStartScreen: () => state.startScreen,
    openRunId: () => state.open,
    cancelRun: (_sessionId, runId) => {
      state.cancels.push(runId);
    },
    cliTimeoutMs: 200,
    submitTimeoutMs: config.submitTimeoutMs ?? 60,
    runTimeoutMs: config.runTimeoutMs ?? 400,
    closeTimeoutMs: config.closeTimeoutMs ?? 200,
    usageGraceMs: 0,
    pollMs: 2,
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  };
  return { writes, deps, contexts, emit, state, startedRunId: () => lastRunId };
}

describe('터미널 레인의 한 작업', () => {
  it('CLI가 뜬 뒤 요청을 붙여 넣고, run_started·run_finished를 기다려 결과를 돌려준다', async () => {
    const h = harness();
    const waiting: Array<string | undefined> = [];
    const running = runTerminalTask('s1', 'do it', options({ onWaiting: (note) => waiting.push(note) }), h.deps);

    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
    expect(h.writes[0]).toBe('\x1b[200~do it\x1b[201~');
    expect(h.writes[1]).toBe('\r');

    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝냈습니다', durationMs: 11, usage: { inputTokens: 1, outputTokens: 2, cacheReadTokens: 3, cacheWriteTokens: 0 } });

    const result = await running;
    expect(result).toEqual({ runId: 'run-1', status: 'done', summary: '끝냈습니다', usage: { inputTokens: 1, outputTokens: 2, cacheReadTokens: 3, cacheWriteTokens: 0 }, durationMs: 11 });
    // 기다리는 안내가 켜졌다가 꺼진다
    expect(waiting[0]).toContain('터미널의 claude가 뜨기를 기다립니다');
    expect(waiting.at(-1)).toBeUndefined();
    // 맥락을 걸고(쓰기 범위·완료 검사) 끝나면 지운다
    expect(h.contexts).toEqual([{ writableScope: ['api/src'], doneTests: [] }, undefined]);
  });

  it('레인이 여는 터미널은 CLI가 스스로 뜨기를 기다린다고 알리고 연다(시작 창 판정을 받게, #2047)', async () => {
    await terminalLaneDriver.open('s1');
    expect(opens.at(-1)).toMatchObject(['s1', {}, { cols: 120, rows: 32 }, undefined, { awaitCli: true }]);
    expect(opens.at(-1)![4]).not.toHaveProperty('initialPrompt');
  });

  it('CLI가 시작 창에서 멈추면 사람이 답해야 한다고 알리고, 답하면 지우고 이어 간다. 대신 누르지 않는다(#2047)', async () => {
    let alive = false;
    const h = harness({ alive: () => alive, trustFailure: '믿은 적이 없어 적지 않았습니다', untrustedSource: '/work/orders' });
    h.deps.cliTimeoutMs = 10 * 60_000;
    const waiting: Array<[string | undefined, boolean]> = [];
    const running = runTerminalTask('s1', 'do it', options({ onWaiting: (note, human) => waiting.push([note, human === true]) }), h.deps);
    await until(() => waiting.length > 0, '안내가 없습니다');
    expect(waiting[0]).toEqual([expect.stringContaining('뜨기를 기다립니다'), false]);

    h.state.startScreen = true;
    await until(() => waiting.at(-1)![1], '사람을 기다린다고 알리지 않았습니다');
    const note = waiting.at(-1)![0]!;
    expect(note).toContain('시작 창');
    expect(note).toContain('10분');
    // 다음부터 묻지 않게 하는 길: 어느 폴더에서 무엇을 하는지
    expect(note).toContain('/work/orders');
    expect(note).toContain('다음부터 묻지 않습니다');
    await new Promise((resolve) => setTimeout(resolve, 20));
    // 바뀔 때만 알린다. 터미널에는 아무것도 쓰지 않았다
    expect(waiting).toHaveLength(2);
    expect(h.writes).toEqual([]);

    alive = true;
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
    expect(waiting.at(-1)).toEqual([undefined, false]);
    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    await running;
  });

  it('한 번 믿어도 다시 묻는 세션(이어받은 세션 등)에는 그 까닭만 적고, 신뢰 기록에 문제가 없으면 신뢰 이야기를 하지 않는다. 답이 없으면 그렇게 말하고 실패한다', async () => {
    for (const [trustFailure, text] of [['다른 세션에서 이어받은 세션이라 적지 않았습니다', '이어받은 세션'], [undefined, '시작 창']] as const) {
      const h = harness({ alive: false, ...(trustFailure ? { trustFailure } : {}) });
      h.state.startScreen = true;
      const notes: string[] = [];
      await expect(runTerminalTask('s1', 'do it', options({ onWaiting: (note, human) => void (human && notes.push(note!)) }), h.deps)).rejects.toThrow('시작 창에 답이 없어');
      expect(notes).toEqual([expect.stringContaining(text)]);
      expect(notes[0]).not.toContain('다음부터 묻지 않습니다');
    }
  });

  it('실행을 기다리는 동안 CLI가 확인을 기다리면 카드에 그 사실을 보여 주고, 풀리면 지운다(B7)', async () => {
    const h = harness();
    const waiting: Array<string | undefined> = [];
    const running = runTerminalTask('s1', 'do it', options({ onWaiting: (note) => waiting.push(note) }), h.deps);
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');

    // CLI가 권한 확인 창에서 멈춘다(터미널Attention이 걸린다)
    h.state.attention = { kind: 'permission_prompt', message: 'Do you want to create …?' };
    await until(() => waiting.some((note) => note?.includes('확인을 기다립니다')), '확인 기다림을 알리지 않았습니다');
    expect(waiting.at(-1)).toBe('칸에서 claude가 확인을 기다립니다: Do you want to create …?');

    // 사람이 확인하고 CLI가 움직인다 → 표시가 풀린다
    h.state.attention = undefined;
    await until(() => waiting.at(-1) === undefined, '기다림을 지우지 않았습니다');

    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    await running;
    expect(waiting.at(-1)).toBeUndefined();
  });

  it('권한·질문 창은 사람을 기다리는 것이고, CLI가 쉰다는 알림(idle_prompt)은 아니다(#2047)', async () => {
    for (const [kind, human] of [['permission_prompt', true], ['elicitation_dialog', true], ['idle_prompt', false]] as const) {
      const h = harness();
      const waiting: Array<[string | undefined, boolean]> = [];
      const running = runTerminalTask('s1', 'do it', options({ onWaiting: (note, asked) => waiting.push([note, asked === true]) }), h.deps);
      await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
      h.state.attention = { kind, message: '확인' };
      await until(() => waiting.at(-1)?.[0]?.includes('확인을 기다립니다') === true, '확인 기다림을 알리지 않았습니다');
      expect(waiting.at(-1)![1]).toBe(human);
      h.state.attention = undefined;
      await until(() => waiting.at(-1)?.[0] === undefined, '기다림을 지우지 않았습니다');
      expect(waiting.at(-1)![1]).toBe(false);
      h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
      await running;
    }
  });

  it('CLI가 늦게 떠도 기다렸다가 진행하고, 기다리는 동안 무엇을 기다리는지 알린다', async () => {
    let checks = 0;
    const h = harness({ alive: () => (checks += 1) > 3 });
    const waiting: Array<string | undefined> = [];
    const running = runTerminalTask('s1', 'do it', options({ onWaiting: (note) => waiting.push(note) }), h.deps);

    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
    // 신뢰를 미리 적었으면(또는 적으려 하지 않았으면) 폴더 신뢰 안내를 보이지 않는다(ADR-222)
    expect(waiting[0]).toBe('터미널의 claude가 뜨기를 기다립니다.');
    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    await running;
    expect(waiting.at(-1)).toBeUndefined();
  });

  it('폴더 신뢰를 미리 적지 못했으면 그 사유와 함께 격자에서 고르라고 알린다', async () => {
    let checks = 0;
    const h = harness({ alive: () => (checks += 1) > 3, trustFailure: '설정 파일이 없습니다' });
    const waiting: Array<string | undefined> = [];
    const running = runTerminalTask('s1', 'do it', options({ onWaiting: (note) => waiting.push(note) }), h.deps);
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
    expect(waiting[0]).toContain('터미널의 claude가 뜨기를 기다립니다');
    expect(waiting[0]).toContain('설정 파일이 없습니다');
    expect(waiting[0]).toContain('Yes, I trust this folder');
    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    await running;
  });

  it('CLI가 끝내 뜨지 않으면 던진다', async () => {
    const h = harness({ alive: false });
    await expect(runTerminalTask('s1', 'do it', options(), h.deps)).rejects.toThrow('시간 안에 뜨지 않았습니다');
    expect(h.contexts.at(-1)).toBeUndefined();
  });

  it('첫 Enter가 먹지 않으면 한 번 더 보내고, 그래도 run_started가 오면 성공한다', async () => {
    const h = harness({ startOnEnter: 2 });
    const running = runTerminalTask('s1', 'do it', options(), h.deps);

    await until(() => h.writes.filter((data) => data === '\r').length >= 2, '두 번째 Enter를 보내지 않았습니다');
    expect(h.writes).toEqual(['\x1b[200~do it\x1b[201~', '\r', '\r']);
    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    await expect(running).resolves.toMatchObject({ status: 'done' });
  });

  it('Enter를 두 번 보내도 실행이 시작되지 않으면 던진다', async () => {
    const h = harness({ startOnEnter: 99 });
    await expect(runTerminalTask('s1', 'do it', options(), h.deps)).rejects.toThrow('요청이 터미널의 claude에 들어가지 않았습니다');
    expect(h.writes.filter((data) => data === '\r')).toHaveLength(2);
  });

  it('run_finished 뒤 늦게 온 run_usage까지 더해 사용량을 만든다(캐시 토큰 포함)', async () => {
    const h = harness();
    const running = runTerminalTask('s1', 'do it', options(), h.deps);
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');

    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝', usage: { inputTokens: 1, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 } });
    h.emit({ type: 'run_usage', runId: h.startedRunId(), model: 'm', usage: { inputTokens: 100, outputTokens: 50, cacheReadTokens: 10, cacheWriteTokens: 5 } });
    h.emit({ type: 'run_usage', runId: h.startedRunId(), model: 'm', usage: { inputTokens: 1, outputTokens: 2, cacheReadTokens: 3, cacheWriteTokens: 4 } });

    const result = await running;
    expect(result.usage).toEqual({ inputTokens: 101, outputTokens: 52, cacheReadTokens: 13, cacheWriteTokens: 9 });
  });

  it('붙여 넣는 글의 제어 문자(붙여 넣기 끝 표시 포함)를 지우고 구간 표시를 씌운다', async () => {
    const h = harness();
    const request = 'do\u0000it\x1b[201~ more\u0007';
    const running = runTerminalTask('s1', request, options(), h.deps);
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');

    const body = h.writes[0]!.slice('\x1b[200~'.length, -'\x1b[201~'.length);
    expect(body).not.toContain('\x1b');
    expect(body).toBe('doit[201~ more');

    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    await running;
  });

  it('붙여 넣을 글이 제어 문자뿐이면 던진다', async () => {
    const h = harness();
    await expect(runTerminalTask('s1', '\u0000\u0001', options(), h.deps)).rejects.toThrow('붙여 넣을 요청 글이 비어 있습니다');
  });

  it('기다리는 사이 세션이 멈추면 바로 던지고 맥락을 지운다', async () => {
    const h = harness({ alive: false });
    h.deps.status = () => 'stopped';
    await expect(runTerminalTask('s1', 'do it', options(), h.deps)).rejects.toThrow('멈춰 요청을 기다리지 못했습니다');
    expect(h.contexts.at(-1)).toBeUndefined();
  });

  it('완료 검사를 넘겨받으면 세션 맥락에 그대로 싣는다', async () => {
    const h = harness();
    const doneTests: TaskCardDone[] = [{ name: 'done-card-1', service: 'api', command: ['sh', '-c', 'true'] }];
    const running = runTerminalTask('s1', 'do it', options({ doneTests }), h.deps);
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
    expect(h.contexts[0]).toEqual({ writableScope: ['api/src'], doneTests });

    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    await running;
  });

  it('CLI가 알려 온 비용(run_usage.costUsd)을 더해 싣고, 없으면 필드를 두지 않는다', async () => {
    const h = harness();
    const running = runTerminalTask('s1', 'do it', options(), h.deps);
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
    const usage = { inputTokens: 1, outputTokens: 1, cacheReadTokens: 0, cacheWriteTokens: 0 };
    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    h.emit({ type: 'run_usage', runId: h.startedRunId(), model: 'm', usage, costUsd: 0.02 });
    h.emit({ type: 'run_usage', runId: h.startedRunId(), model: 'm', usage, costUsd: 0.03 });
    expect((await running).costUsd).toBeCloseTo(0.05);

    // 비용을 안 알려 왔으면 필드를 두지 않는다(0으로 채우지 않는다)
    const h2 = harness();
    const running2 = runTerminalTask('s2', 'do it', options(), h2.deps);
    await until(() => h2.writes.length >= 2, '붙여 넣지 않았습니다');
    h2.emit({ type: 'run_finished', runId: h2.startedRunId(), status: 'done', summary: '끝', usage });
    expect((await running2).costUsd).toBeUndefined();
  });

  it('한도를 기다리는 동안 사람을 부르지 않고 알리며, 기다린 시간도 작업의 상한에 넣는다(ADR-385)', async () => {
    const h = harness({ runTimeoutMs: 80 });
    const waiting: Array<[string | undefined, boolean | undefined]> = [];
    const running = runTerminalTask('s1', 'do it', options({ onWaiting: (note, human) => waiting.push([note, human]) }), { ...h.deps, limitWaiting: () => true });
    await expect(running).rejects.toThrow('끝나지 않았습니다(사용 한도에 걸려 CLI가 이어 가기를 기다리던 중이었습니다)');
    expect(waiting).toContainEqual([expect.stringContaining('사용 한도에 걸려'), false]);
    expect(h.state.cancels).toEqual(['run-1']);
  });
});

describe('비정상 종료 뒤 맥락은 우리 실행의 run_finished 또는 세션 멈춤에서만 지운다 (수정 4·5)', () => {
  /** 던진 오류를 값으로 받아, 처리하지 않은 rejection이 되지 않게 한다 */
  const settle = <T>(promise: Promise<T>): Promise<{ value?: T; error?: Error }> =>
    promise.then(
      (value) => ({ value }),
      (error: unknown) => ({ error: error as Error }),
    );

  it('실행 시간 초과면 열린 실행을 취소하고, 실행이 바뀌면 그것도 취소하며, 맥락은 남긴다 (수정 4 (a) 갱신 · 5 (a))', async () => {
    const h = harness({ runTimeoutMs: 60, closeTimeoutMs: 400 });
    const running = settle(runTerminalTask('s1', 'do it', options(), h.deps));

    await until(() => h.state.cancels.length >= 1, '실행을 취소하지 않았습니다');
    expect(h.state.cancels).toEqual(['run-1']);
    expect(h.contexts.at(-1)).toBeDefined();

    // 열린 실행이 다른 id로 바뀌면 닫힘으로 보지 않고 그 실행도 취소한다
    h.state.open = 'run-2';
    await until(() => h.state.cancels.length >= 2, '바뀐 실행을 취소하지 않았습니다');
    expect(h.state.cancels).toEqual(['run-1', 'run-2']);

    // 열린 실행이 없어져도 우리 실행의 run_finished를 받지 않았으므로 맥락은 남는다
    h.state.open = undefined;
    const outcome = await running;
    expect(outcome.error?.message).toContain('끝나지 않았습니다');
    expect(outcome.error?.message).toContain('카드의 쓰기 범위가 그 세션에 남아 있습니다');
    expect(h.contexts.at(-1)).toBeDefined();
  });

  it('취소해도 상한 안에 닫히지 않으면 맥락을 지우지 않고 안내를 덧붙여 던진다 (수정 4 (b))', async () => {
    const h = harness({ runTimeoutMs: 40, closeTimeoutMs: 40 });
    const outcome = await settle(runTerminalTask('s1', 'do it', options(), h.deps));

    expect(h.state.cancels).toEqual(['run-1']);
    expect(outcome.error?.message).toContain('카드의 쓰기 범위가 그 세션에 남아 있습니다');
    // 맥락을 지우지 않았다(setTaskContext(undefined)가 불리지 않았다)
    expect(h.contexts.at(-1)).toBeDefined();
  });

  it('붙여 넣은 뒤 우리 run_started가 오지 않으면 맥락을 남기고, 세션이 멈추면 지운다 (수정 5 (b))', async () => {
    // 남긴다: 붙여 넣은 글이 나중에 들어갈 수 있다
    const h = harness({ startOnEnter: 99 });
    const outcome = await settle(runTerminalTask('s1', 'do it', options(), h.deps));
    expect(outcome.error?.message).toContain('들어가지 않았습니다');
    expect(outcome.error?.message).toContain('붙여 넣은 요청이 나중에 들어갈 수 있어');
    expect(h.contexts.at(-1)).toBeDefined();

    // 세션이 멈추면 지운다
    const h2 = harness({ startOnEnter: 99 });
    const running = settle(runTerminalTask('s2', 'do it', options(), h2.deps));
    await until(() => h2.writes.length >= 2, '붙여 넣지 않았습니다');
    h2.state.status = 'stopped';
    const stopped = await running;
    expect(stopped.error?.message).toContain('멈춰');
    expect(h2.contexts.at(-1)).toBeUndefined();
  });

  it('다른 요청의 run_started가 먼저 와도 무시하고, 우리 실행의 run_finished로 정상 종료한다 (수정 5 (c))', async () => {
    const h = harness({ foreignFirst: true });
    const running = settle(runTerminalTask('s1', 'do it', options(), h.deps));
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');

    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝', durationMs: 5 });
    const outcome = await running;
    expect(outcome.value).toMatchObject({ runId: 'run-1', status: 'done' });
    // 우리 실행이 끝났으니 맥락을 지웠다
    expect(h.contexts.at(-1)).toBeUndefined();
  });

  it('붙여 넣은 요청이 <pasted_content>로 감싸져 와도 우리 실행으로 잡는다 (수정 5 (d))', async () => {
    const h = harness({ wrap: true });
    const running = settle(runTerminalTask('s1', 'do it', options(), h.deps));
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');

    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    const outcome = await running;
    expect(outcome.value).toMatchObject({ runId: 'run-1', status: 'done' });
    expect(h.contexts.at(-1)).toBeUndefined();
  });

  it('붙여 넣기 전에 열린 실행이 있으면 닫히기를 기다렸다가 붙여 넣는다 (수정 5 (e))', async () => {
    const h = harness({ preOpen: 'run-pre', submitTimeoutMs: 300 });
    const running = settle(runTerminalTask('s1', 'do it', options(), h.deps));

    // 앞선 실행이 열려 있는 동안에는 붙여 넣지 않는다
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(h.writes).toEqual([]);
    expect(h.state.cancels).toEqual([]);

    h.state.open = undefined;
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '끝' });
    const outcome = await running;
    expect(outcome.value).toMatchObject({ status: 'done' });
    expect(h.contexts.at(-1)).toBeUndefined();
  });

  it('붙여 넣기 전에 열린 실행이 상한 안에 닫히지 않으면 붙여 넣지 않고 던지며 맥락을 지운다 (수정 5 (e))', async () => {
    const h = harness({ preOpen: 'run-pre', submitTimeoutMs: 40 });
    await expect(runTerminalTask('s1', 'do it', options(), h.deps)).rejects.toThrow('앞선 실행이 남아 있어');

    expect(h.writes).toEqual([]);
    expect(h.state.cancels).toEqual([]);
    expect(h.contexts.at(-1)).toBeUndefined();
  });
});

describe('Fleet이 쓰는 옵션: onStarted·범위 없는 실행', () => {
  it('우리 요청의 run_started를 잡는 순간 onStarted를 한 번 부른다(다른 요청의 실행에는 부르지 않는다)', async () => {
    const h = harness({ foreignFirst: true });
    const started: string[] = [];
    const running = runTerminalTask('s1', 'do it', options({ onStarted: (runId) => started.push(runId) }), h.deps);

    await until(() => started.length > 0, 'onStarted가 불리지 않았습니다');
    // 사람이 그 사이 친 다른 요청(foreign-1)이 아니라 우리 글의 실행이다
    expect(started).toEqual(['run-1']);
    h.emit({ type: 'run_finished', runId: 'run-1', status: 'done', summary: '끝' });
    await running;
    expect(started).toEqual(['run-1']);
  });

  it('writableScope가 undefined면 카드 맥락을 걸지 않는다(빈 목록은 어디에도 못 쓴다는 뜻이라 걸어야 한다)', async () => {
    const unscoped = harness();
    const first = runTerminalTask('s1', 'do it', options({ writableScope: undefined }), unscoped.deps);
    await until(() => unscoped.writes.length >= 2, '붙여 넣지 않았습니다');
    unscoped.emit({ type: 'run_finished', runId: unscoped.startedRunId(), status: 'done', summary: '끝' });
    await first;
    expect(unscoped.contexts.filter((context) => context !== undefined)).toEqual([]);

    const empty = harness();
    const second = runTerminalTask('s1', 'do it', options({ writableScope: [] }), empty.deps);
    await until(() => empty.writes.length >= 2, '붙여 넣지 않았습니다');
    empty.emit({ type: 'run_finished', runId: empty.startedRunId(), status: 'done', summary: '끝' });
    await second;
    expect(empty.contexts[0]).toEqual({ writableScope: [], doneTests: [] });
  });
});

describe('AI 리뷰의 고침을 터미널에서 돌린다', () => {
  const checkpoint = { sha: 'a'.repeat(40), shortSha: 'aaaaaaa' };

  it('쓰기 범위 없이 붙여 넣어 돌리고, done이면 가장 최근 체크포인트와 함께 ok를 돌려준다', async () => {
    const h = harness();
    const running = runReviewFixOnTerminal('s1', '리뷰 지적을 고치세요', { timeoutMs: 10_000, latestCheckpoint: () => ({ ...checkpoint, files: ['x'] } as typeof checkpoint) }, h.deps);
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
    expect(h.writes[0]).toBe('\x1b[200~리뷰 지적을 고치세요\x1b[201~');
    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'done', summary: '고쳤습니다' });
    // 체크포인트는 sha·shortSha만 돌려준다(채팅식 고침과 같은 꼴)
    await expect(running).resolves.toEqual({ ok: true, checkpoint });
    // 쓰기 범위를 걸지 않았다(맥락을 건 적이 없다)
    expect(h.contexts.filter((context) => context !== undefined)).toEqual([]);
  });

  it('끝난 실행이 done이 아니면 그 요약을 오류로 돌려준다', async () => {
    const h = harness();
    const running = runReviewFixOnTerminal('s1', '고치세요', { timeoutMs: 10_000, latestCheckpoint: () => checkpoint }, h.deps);
    await until(() => h.writes.length >= 2, '붙여 넣지 않았습니다');
    h.emit({ type: 'run_finished', runId: h.startedRunId(), status: 'error', summary: '검증 실패: 테스트가 깨졌습니다' });
    await expect(running).resolves.toEqual({ ok: false, error: '검증 실패: 테스트가 깨졌습니다' });
  });

  it('터미널을 열지 못하거나 실행이 던지면 던지지 않고 ok: false로 돌려주며, 시간 상한은 부르는 쪽이 정한다', async () => {
    const h = harness();
    const failing = await runReviewFixOnTerminal('s1', '고치세요', { timeoutMs: 10_000, latestCheckpoint: () => undefined }, { ...h.deps, driver: { ...h.deps.driver!, open: async () => { throw new Error('터미널을 열지 못했습니다'); } } });
    expect(failing).toEqual({ ok: false, error: '터미널을 열지 못했습니다' });

    // 상한(timeoutMs)이 터미널 실행의 상한으로 간다: 시작은 됐지만 끝나지 않으면 그 시간 뒤에 ok: false
    const slow = harness();
    const withoutTimeout: Partial<TerminalTaskDeps> = { ...slow.deps };
    delete withoutTimeout.runTimeoutMs;
    const timedOut = await runReviewFixOnTerminal('s1', '고치세요', { timeoutMs: 30, latestCheckpoint: () => undefined }, withoutTimeout);
    expect(timedOut.ok).toBe(false);
    expect(timedOut.ok === false && timedOut.error).toContain('터미널 실행이');
  });
});
