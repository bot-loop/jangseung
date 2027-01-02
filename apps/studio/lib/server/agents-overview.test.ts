import { describe, expect, it } from 'vitest';
import type { FleetView } from '@/lib/fleet-types';
import type { SessionSnapshot, StudioEvent } from '@/lib/studio-events';
import type { TaskPlanView } from '@/lib/task-plan-types';
import { activityOf, buildAgentOverview, gateStatusOf, terminalStatusOf, TITLE_CHARS, type SessionOverviewSource } from './agents-overview';

const NOW = Date.parse('2026-09-29T12:00:00.000Z');

function snapshot(overrides: Partial<SessionSnapshot> = {}): SessionSnapshot {
  return {
    id: 's1',
    projectId: 'orders',
    projectName: 'orders',
    workDir: '/tmp/orders',
    status: 'ready',
    mode: 'api',
    running: false,
    services: [],
    checkpoints: [],
    ...overrides,
  };
}

function source(overrides: Partial<SessionOverviewSource> = {}): SessionOverviewSource {
  return { snapshot: snapshot(), recent: [], updatedAt: '2026-09-29T11:00:00.000Z', ...overrides };
}

const finished = (runId: string, status: 'done' | 'failed' | 'error' | 'cancelled'): StudioEvent => ({ type: 'run_finished', runId, status, summary: '' });
const cancelling = (runId: string, reason?: 'budget'): StudioEvent => ({ type: 'run_cancelling', runId, reason });

function overview(input: { sessions?: SessionOverviewSource[]; plans?: TaskPlanView[]; fleets?: FleetView[] }) {
  return buildAgentOverview({ sessions: input.sessions ?? [], plans: input.plans ?? [], fleets: input.fleets ?? [], now: NOW });
}

describe('state 판정', () => {
  const cases: Array<[Partial<SessionSnapshot>, string]> = [
    [{ status: 'starting' }, 'booting'],
    [{ status: 'ready', running: true }, 'working'],
    [{ status: 'ready', running: false }, 'idle'],
    [{ status: 'stopped' }, 'stopped'],
    [{ status: 'failed', error: '샌드박스를 시작하지 못했습니다' }, 'error'],
  ];

  it('세션 상태·실행 여부로 state를 정한다', () => {
    for (const [patch, expected] of cases) {
      const { items } = overview({ sessions: [source({ snapshot: snapshot(patch) })] });
      expect(items[0]!.state, JSON.stringify(patch)).toBe(expected);
    }
  });

  it('스냅샷이 없으면 fallbackState를 쓰고, 그것도 없으면 stopped다', () => {
    const lane = plan({ lanes: [{ id: 'a', paths: ['web'], status: 'failed', tasks: [], sessionId: 'gone', error: '게이트 실패' }] });
    const { items } = overview({ plans: [lane] });
    expect(items[0]).toMatchObject({ kind: 'lane', state: 'error', attention: 'gate_failed' });
  });
});

describe('attention 판정', () => {
  it('개입이 필요한 일이 없는 스냅샷은 attention이 없다. 옛 기록의 pendingQuestion 필드는 읽기에 영향이 없다', () => {
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ running: true }) })] });
    expect(items[0]!.attention).toBeUndefined();
    const legacy = { ...snapshot({ running: true }), pendingQuestion: { runId: 'r0', question: '어느 쪽으로 할까요?', options: ['표', '카드'], allowOther: false } } as unknown as SessionSnapshot;
    expect(overview({ sessions: [source({ snapshot: legacy })] }).items[0]!.attention).toBeUndefined();
  });

  it('승인 대기 계획은 approval이고, 승인 전에는 레인 세션이 아직 없다', () => {
    const awaiting = plan({ status: 'awaiting_approval', id: 'p1', request: '주문에 필터 추가', planning: { usage: { inputTokens: 5, outputTokens: 1, cacheReadTokens: 0, cacheWriteTokens: 0 }, durationMs: 10 } });
    const { items, totals } = overview({ plans: [awaiting] });
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({ kind: 'lane', id: 'plan:p1', href: '/task-plans?id=p1', group: { kind: 'plan', id: 'p1', href: '/task-plans?id=p1' }, attention: 'approval', title: '주문에 필터 추가' });
    expect(items[0]!.tokens).toEqual({ inputTokens: 5, outputTokens: 1, cacheReadTokens: 0, cacheWriteTokens: 0 });
    expect(totals).toMatchObject({ total: 1, attention: 1, working: 0 });
  });

  it('명세 파일의 작업이 시작 전 승인을 기다리면 도는 중인 계획도 approval로 올리고 레인 세션은 그대로 보인다 (#2047)', () => {
    const task = (status: 'waiting_approval' | 'running') => ({ id: 'a', title: 'a', request: 'a', paths: ['a'], dependsOn: [], status });
    const lanes = (status: 'waiting_approval' | 'running') => [{ id: 'lane-1', paths: ['a'], status, tasks: [task(status)], sessionId: 's1' }];
    const sessions = [source()];
    const waiting = overview({ sessions, plans: [plan({ id: 'p1', status: 'running', lanes: lanes('waiting_approval') })] });
    expect(waiting.items.map((item) => [item.id, item.attention])).toEqual([['plan:p1', 'approval'], ['s1', undefined]]);
    expect(overview({ sessions, plans: [plan({ id: 'p1', status: 'running', lanes: lanes('running') })] }).items.map((item) => item.id)).toEqual(['s1']);
    // 끝난 계획에 남은 상태로는 부르지 않는다
    expect(overview({ sessions, plans: [plan({ id: 'p1', status: 'failed', lanes: lanes('waiting_approval') })] }).items.map((item) => item.id)).toEqual(['s1']);
  });

  it('마지막 실행이 failed면 gate_failed, 세션 오류면 error', () => {
    const failed = overview({ sessions: [source({ snapshot: snapshot(), recent: [finished('r1', 'failed')] })] });
    expect(failed.items[0]!.attention).toBe('gate_failed');

    const errored = overview({ sessions: [source({ snapshot: snapshot({ status: 'failed', error: '기동 실패' }) })] });
    expect(errored.items[0]!.attention).toBe('error');
  });

  it('마지막 실행이 done이어도 어긋남을 보고했으면 needs_review이고, 까닭에 두 값을 적는다 (#666)', () => {
    const mismatch = { requestValue: '배송비 3,000원', checkValue: 'OrderTest는 2,500원', followed: 'check' as const, note: '테스트를 따랐습니다' };
    const reported = overview({ sessions: [source({ snapshot: snapshot(), recent: [{ ...finished('r1', 'done'), mismatches: [mismatch] } as StudioEvent] })] });
    expect(reported.items[0]).toMatchObject({ attention: 'needs_review' });
    expect(reported.items[0]!.reason).toContain('배송비 3,000원');
    expect(reported.items[0]!.reason).toContain('OrderTest는 2,500원');
    expect(reported.totals.attention).toBe(1);

    // 보고가 없는 done은 개입 필요가 아니다
    expect(overview({ sessions: [source({ snapshot: snapshot(), recent: [finished('r1', 'done')] })] }).items[0]!.attention).toBeUndefined();
    // 실패가 이긴다(검증 실패 > 확인 필요)
    const failed = overview({ sessions: [source({ snapshot: snapshot(), recent: [{ ...finished('r1', 'failed'), mismatches: [mismatch] } as StudioEvent] })] });
    expect(failed.items[0]!.attention).toBe('gate_failed');
  });

  it('레인 작업이 어긋남을 보고했으면 끝난 레인도 needs_review다 (#666)', () => {
    const mismatch = { requestValue: 'a', checkValue: 'b', followed: 'request' as const, note: 'n' };
    const lanes = plan({
      status: 'done',
      lanes: [{ id: 'a', paths: ['web'], status: 'done', sessionId: 'gone', tasks: [{ id: 't1', title: 't', request: 'r', paths: ['web'], dependsOn: [], status: 'done', mismatches: [mismatch] }] }],
    });
    expect(overview({ plans: [lanes] }).items[0]).toMatchObject({ kind: 'lane', attention: 'needs_review' });
  });

  it('토큰 한도로 취소된 마지막 실행은 budget', () => {
    const budget = overview({ sessions: [source({ snapshot: snapshot(), recent: [cancelling('r1', 'budget'), finished('r1', 'cancelled')] })] });
    expect(budget.items[0]!.attention).toBe('budget');

    // 사용자가 취소한 것(reason 없음)은 개입 필요가 아니다
    const user = overview({ sessions: [source({ snapshot: snapshot(), recent: [cancelling('r1'), finished('r1', 'cancelled')] })] });
    expect(user.items[0]!.attention).toBeUndefined();
  });

  it('여러 사유가 겹치면 우선순위가 높은 하나만 남긴다(approval > gate_failed > error > budget)', () => {
    const failedAndBudget = snapshot({ status: 'failed', error: '오류' });
    const { items } = overview({ sessions: [source({ snapshot: failedAndBudget, recent: [cancelling('r1', 'budget'), finished('r1', 'failed')] })] });
    // gate_failed가 이기고, error·budget은 남지 않는다
    expect(items[0]!.attention).toBe('gate_failed');

    const gateAndError = overview({ sessions: [source({ snapshot: snapshot({ status: 'failed', error: '오류' }), recent: [finished('r1', 'failed')] })] });
    expect(gateAndError.items[0]!.attention).toBe('gate_failed');
  });
});

describe('활동 한 줄', () => {
  it('마지막 에이전트 이벤트를 사람이 읽는 한 줄로 만든다', () => {
    expect(activityOf([{ type: 'agent', runId: 'r1', event: { type: 'tool_call', name: 'run_in_service', input: {} } }])).toBe('도구 run_in_service');
    expect(activityOf([{ type: 'agent', runId: 'r1', event: { type: 'stage', stage: 'implement', source: 'platform' } }])).toBe('단계: 구현');
    expect(activityOf([{ type: 'agent', runId: 'r1', event: { type: 'workflow_check', check: { stage: 'test', name: 'api-unit', ok: true, attempts: 1 } } }])).toBe('게이트: api-unit');
    // 설명할 수 없는 이벤트뿐이면 모델 응답 대기다
    expect(activityOf([{ type: 'agent', runId: 'r1', event: { type: 'session', backend: 'api', model: 'm' } }])).toBe('모델 응답 대기');
    expect(activityOf([])).toBe('모델 응답 대기');
  });

  it('작업 중일 때만 activity를 붙인다', () => {
    const working = overview({ sessions: [source({ snapshot: snapshot({ running: true }), recent: [{ type: 'agent', runId: 'r1', event: { type: 'tool_call', name: 'read_file', input: {} } }] })] });
    expect(working.items[0]!.activity).toBe('도구 read_file');

    const idle = overview({ sessions: [source({ snapshot: snapshot({ running: false }), recent: [{ type: 'agent', runId: 'r1', event: { type: 'tool_call', name: 'read_file', input: {} } }] })] });
    expect(idle.items[0]!.activity).toBeUndefined();
  });
});

describe('목록·합계·정렬', () => {
  it('세션의 AI 계정(#885)을 실어 desk가 그 계정의 사용량(#889)과 그림(#890)을 잇게 한다. 기본 계정 세션에는 없다', () => {
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ id: 's1', accountId: 'acct-1a2b3c4d' }) }), source({ snapshot: snapshot({ id: 's2' }) })] });
    expect(items.find((item) => item.id === 's1')).toMatchObject({ accountId: 'acct-1a2b3c4d' });
    expect(items.find((item) => item.id === 's2')).not.toHaveProperty('accountId');
  });

  it('다음 요청에 확인 선언 변경 허용이 켜진 세션에 표시를 싣는다(#916)', () => {
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ id: 's1', allowCheckChangesNext: true }) }), source({ snapshot: snapshot({ id: 's2' }) })] });
    expect(items.find((item) => item.id === 's1')).toMatchObject({ checkChangesArmed: true });
    expect(items.find((item) => item.id === 's2')).not.toHaveProperty('checkChangesArmed');
  });

  it('레인 세션은 session으로 중복해 올리지 않는다', () => {
    const lane = plan({ status: 'running', lanes: [{ id: 'a', paths: ['web'], status: 'running', tasks: [], sessionId: 's1' }] });
    const { items, totals } = overview({
      sessions: [source({ snapshot: snapshot({ id: 's1', running: true, tokens: { inputTokens: 10, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 0 } }) })],
      plans: [lane],
    });
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({ kind: 'lane', id: 's1' });
    expect(totals.tokens).toEqual({ inputTokens: 10, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 0 });
  });

  it('계획이 끝나 자원을 돌려주려고 멈춘 레인 세션은 중지가 아니라 끝남(done)이다(#868)', () => {
    const lane = plan({ status: 'done', lanes: [{ id: 'a', paths: ['web'], status: 'done', tasks: [], sessionId: 's1' }] });
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ id: 's1', status: 'stopped' }) })], plans: [lane] });
    expect(items[0]).toMatchObject({ kind: 'lane', id: 's1', state: 'done' });
    expect(items[0]!.attention).toBeUndefined();
  });

  it('끝난 레인의 세션 기록이 없어도 끝남이다(#868)', () => {
    const lane = plan({ status: 'done', lanes: [{ id: 'a', paths: ['web'], status: 'done', tasks: [], sessionId: 'gone' }] });
    expect(overview({ plans: [lane] }).items[0]).toMatchObject({ kind: 'lane', state: 'done' });
  });

  it('아직 도는 계획의 레인 세션을 사람이 멈췄으면 그대로 중지다(#868)', () => {
    const lane = plan({ status: 'running', lanes: [{ id: 'a', paths: ['web'], status: 'running', tasks: [], sessionId: 's1' }] });
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ id: 's1', status: 'stopped' }) })], plans: [lane] });
    expect(items[0]).toMatchObject({ kind: 'lane', state: 'stopped' });
  });

  it('레인·플릿 구성원의 세션이 없으면(지워졌다) sessionMissing으로 알리고, 세션이 있으면 알리지 않는다', () => {
    const lanes = plan({ status: 'running', lanes: [{ id: 'a', paths: ['web'], status: 'failed', tasks: [], sessionId: 'gone', error: '게이트 실패' }, { id: 'b', paths: ['api'], status: 'running', tasks: [], sessionId: 's1' }] });
    const fleet = fleetView({
      members: [{ sessionId: 'gone2', backend: 'api', modelId: 'm', label: 'M', provider: 'openai', status: 'failed', usage: { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 } }],
    });
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ id: 's1', running: true }) })], plans: [lanes], fleets: [fleet] });
    const byId = new Map(items.map((entry) => [entry.id, entry]));
    expect(byId.get('gone')).toMatchObject({ kind: 'lane', sessionMissing: true });
    expect(byId.get('gone2')).toMatchObject({ kind: 'fleet', sessionMissing: true });
    expect(byId.get('s1')!.sessionMissing).toBeUndefined();
  });

  it('플릿 구성원은 fleet 종류로 올린다', () => {
    const fleet = fleetView({
      members: [{ sessionId: 's1', backend: 'api', modelId: 'm', label: 'M', provider: 'openai', status: 'running', usage: { inputTokens: 3, outputTokens: 1, cacheReadTokens: 0, cacheWriteTokens: 0 } }],
    });
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ id: 's1', running: true }) })], fleets: [fleet] });
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({ kind: 'fleet', id: 's1', projectName: 'orders', title: '같은 요청' });
  });

  it('개입 필요 → 작업 중 → 나머지 순으로 정렬한다', () => {
    const { items } = overview({
      sessions: [
        source({ snapshot: snapshot({ id: 'idle', running: false }), updatedAt: '2026-09-29T11:59:00.000Z', lastRequest: '쉬는 세션' }),
        source({ snapshot: snapshot({ id: 'work', running: true }), updatedAt: '2026-09-29T11:58:00.000Z', lastRequest: '작업 중 세션' }),
        source({ snapshot: snapshot({ id: 'need', running: false }), updatedAt: '2026-09-29T11:57:00.000Z', lastRequest: '실패한 세션', recent: [finished('r1', 'failed')] }),
      ],
    });
    expect(items.map((item) => item.id)).toEqual(['need', 'work', 'idle']);
  });

  it('합계에 전체·개입 필요·작업 중 수와 토큰 합을 담는다', () => {
    const usage = (input: number) => ({ inputTokens: input, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 });
    const { totals } = overview({
      sessions: [
        source({ snapshot: snapshot({ id: 'a', running: true, tokens: usage(10) }) }),
        source({ snapshot: snapshot({ id: 'b', tokens: usage(20) }), recent: [finished('r1', 'failed')] }),
      ],
    });
    expect(totals).toEqual({ total: 2, attention: 1, working: 1, tokens: { inputTokens: 30, outputTokens: 2, cacheReadTokens: 4, cacheWriteTokens: 6 } });
  });

  it('실행 중이면 요청 시작부터의 진행 시간을 잰다', () => {
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ running: true }), runningSince: '2026-09-29T11:30:00.000Z' })] });
    expect(items[0]!.runningForMs).toBe(30 * 60_000);

    const idle = overview({ sessions: [source({ snapshot: snapshot({ running: false }), runningSince: '2026-09-29T11:30:00.000Z' })] });
    expect(idle.items[0]!.runningForMs).toBeUndefined();
  });

  it('제목은 요청 앞 80자로 줄이고, 요청이 없으면 프로젝트 이름을 쓴다', () => {
    const long = 'ㄱ'.repeat(TITLE_CHARS + 5);
    const { items } = overview({ sessions: [source({ lastRequest: long }), source({ snapshot: snapshot({ id: 's2' }) })] });
    expect(items.find((item) => item.id === 's1')!.title).toBe(`${'ㄱ'.repeat(TITLE_CHARS)}…`);
    expect(items.find((item) => item.id === 's2')!.title).toBe('orders');
  });
});

function plan(overrides: Partial<TaskPlanView> = {}): TaskPlanView {
  return { id: 'p1', owner: 'kim', projectId: 'orders', request: '요청', modelId: 'm', status: 'running', createdAt: '2026-09-29T11:00:00.000Z', lanes: [], ...overrides };
}

function fleetView(overrides: Partial<FleetView> = {}): FleetView {
  return {
    id: 'f1',
    owner: 'kim',
    projectId: 'orders',
    projectName: 'orders',
    request: '같은 요청',
    allowBreaking: false,
    createdAt: '2026-09-29T11:00:00.000Z',
    members: [],
    ...overrides,
  };
}

describe('개입 사유 한 줄(작업 서랍, 이슈 #720)', () => {
  it('세션 오류는 오류 문구의 첫 줄을 색 코드 없이 짧게 붙인다', () => {
    const error = '앱이 켜지다가 종료됐습니다 (컨테이너 exited) \u001b[31mFATAL\u001b[39m: Too many open files\n두 번째 줄';
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ status: 'failed', error }) })] });

    expect(items[0]!.reason).toBe('앱이 켜지다가 종료됐습니다 (컨테이너 exited) FATAL: Too many open files');
  });

  it('긴 오류는 잘라서 끝에 말줄임을 붙인다', () => {
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ status: 'failed', error: 'x'.repeat(500) }) })] });

    expect(items[0]!.reason!.length).toBeLessThanOrEqual(121);
    expect(items[0]!.reason!.endsWith('…')).toBe(true);
  });

  it('검증 실패는 마지막 실행 요약을 사유로 쓴다', () => {
    const recent: StudioEvent[] = [{ type: 'run_finished', runId: 'r1', status: 'failed', summary: '테스트 2개가 실패했습니다\n자세한 내용' }];
    const { items } = overview({ sessions: [source({ recent })] });

    expect(items[0]!.reason).toBe('테스트 2개가 실패했습니다');
  });

  it('개입할 일이 없으면 사유를 붙이지 않는다', () => {
    const { items } = overview({ sessions: [source()] });

    expect(items[0]!.reason).toBeUndefined();
  });
});


describe('띄우는 중인 세션의 시작 시각(#961)', () => {
  it('starting이면 띄우기 시작한 시각을 싣는다', () => {
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ status: 'starting' }), bootingSince: '2026-09-29T11:58:00.000Z' })] });
    expect(items[0]!.state).toBe('booting');
    expect(items[0]!.bootingSince).toBe('2026-09-29T11:58:00.000Z');
  });

  it('띄우기가 끝났으면 시각을 싣지 않는다', () => {
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ status: 'ready' }), bootingSince: '2026-09-29T11:58:00.000Z' })] });
    expect(items[0]!.bootingSince).toBeUndefined();
  });
});

describe('끊긴 듯함 추정(ADR-304)', () => {
  const inferred = { kind: 'interrupted' as const, at: '2026-12-07T00:00:00.000Z' };

  it('열린 실행·떠 있는 CLI·사람의 창 없음일 때만 싣는다', () => {
    expect(terminalStatusOf({ cliAlive: true }, snapshot({ running: true, terminalInferred: inferred }), NOW)).toEqual({ cli: 'up', inferred: 'interrupted' });
    // 닫힌 실행(running=false)에 남은 표시는 내보내지 않는다
    expect(terminalStatusOf({ cliAlive: true }, snapshot({ running: false, terminalInferred: inferred }), NOW).inferred).toBeUndefined();
    // CLI가 없다
    expect(terminalStatusOf({ cliAlive: false }, snapshot({ running: true, terminalInferred: inferred }), NOW).inferred).toBeUndefined();
    // 권한 창이 떠 있다
    const asking = snapshot({ running: true, terminalInferred: inferred, terminalAttention: { kind: 'permission_prompt', message: '', at: '2026-12-07T00:00:00.000Z' } });
    expect(terminalStatusOf({ cliAlive: true }, asking, NOW)).toMatchObject({ waiting: 'permission' });
    expect(terminalStatusOf({ cliAlive: true }, asking, NOW).inferred).toBeUndefined();
    // 표시가 없으면 없다
    expect(terminalStatusOf({ cliAlive: true }, snapshot({ running: true }), NOW).inferred).toBeUndefined();
  });
});

describe('사용 한도를 기다림(ADR-385)', () => {
  it('열린 실행과 떠 있는 CLI가 있을 때만 싣는다', () => {
    const limitWait = { since: '2027-01-02T00:00:00.000Z', until: '2027-01-02T06:00:00.000Z' };
    expect(terminalStatusOf({ cliAlive: true, limitWait }, snapshot({ running: true }), NOW)).toEqual({ cli: 'up', limitWait });
    expect(terminalStatusOf({ cliAlive: true, limitWait }, snapshot({ running: false }), NOW)).toEqual({ cli: 'up' });
    expect(terminalStatusOf({ cliAlive: false, limitWait }, snapshot({ running: true }), NOW)).toEqual({ cli: 'down' });
  });
});

describe('쓰다 만 글(ADR-237)', () => {
  it('내보내는 글에서 ESC·제어·글 방향 문자를 뺀다(desk가 화면 줄에 그대로 그린다)', () => {
    expect(terminalStatusOf({ cliAlive: true, draft: '앞\x1b[2J\x1b]0;x\x07뒤\u202e끝\n둘째' }, snapshot(), NOW).draft).toBe('앞[2J]0;x뒤끝\n둘째');
    expect(terminalStatusOf({ cliAlive: true, draft: '\x1b\u202e' }, snapshot(), NOW)).toEqual({ cli: 'up' });
  });
});

describe('CLI가 시작 창에서 멈춘 세션(#966)', () => {
  it('첫 요청을 넘긴 지 몇 초가 지나도 CLI가 뜨지 않으면 입력을 기다린다고 알린다', () => {
    const status = terminalStatusOf({ cliAlive: false, startPendingSince: NOW - 10_000 }, snapshot(), NOW);
    expect(status).toMatchObject({ cli: 'down', waiting: 'input' });
    expect(status.message).toContain('폴더 신뢰');
  });

  it('막 열었으면(CLI가 뜨는 중) 기다림으로 보지 않는다', () => {
    expect(terminalStatusOf({ cliAlive: false, startPendingSince: NOW - 2_000 }, snapshot(), NOW)).toEqual({ cli: 'down' });
  });

  it('카드 항목에도 실린다', () => {
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ status: 'idle' }), terminal: { cliAlive: false, startPendingSince: NOW - 30_000 } })] });
    expect(items[0]!.terminal).toMatchObject({ cli: 'down', waiting: 'input' });
  });
});

describe('시작 창에서 CLI가 끝나 셸이 앞에 남은 세션(#1873)', () => {
  const pending = { cliAlive: false, startPendingSince: NOW - 10_000 };

  it('앞 프로세스가 셸이면 시작 창이 아니라 CLI가 떠 있지 않다고만 알린다(쓰다 만 글은 그대로)', () => {
    expect(terminalStatusOf({ ...pending, foreground: () => 'shell' }, snapshot(), NOW)).toEqual({ cli: 'down' });
    expect(terminalStatusOf({ ...pending, draft: '쓰던 글', foreground: () => 'shell' }, snapshot(), NOW)).toEqual({ cli: 'down', draft: '쓰던 글' });
  });

  it('앞이 우리 CLI·다른 프로그램·모름이거나 판정이 던지면 시작 창 알림을 그대로 둔다(모를 때 끝났다고 단정하지 않는다)', () => {
    for (const foreground of [() => 'cli' as const, () => 'other' as const, () => 'unknown' as const]) {
      expect(terminalStatusOf({ ...pending, foreground }, snapshot(), NOW), foreground()).toMatchObject({ cli: 'down', waiting: 'input' });
    }
    const throwing = () => {
      throw new Error('읽지 못함');
    };
    expect(terminalStatusOf({ ...pending, foreground: throwing }, snapshot(), NOW)).toMatchObject({ cli: 'down', waiting: 'input' });
    expect(terminalStatusOf(pending, snapshot(), NOW)).toMatchObject({ cli: 'down', waiting: 'input' });
  });

  it('시작 창이 아니면 앞 프로세스를 읽지 않는다(목록 응답마다 세션 수만큼 읽지 않는다)', () => {
    let asked = 0;
    const foreground = () => {
      asked += 1;
      return 'shell' as const;
    };
    terminalStatusOf({ cliAlive: true, foreground }, snapshot(), NOW);
    terminalStatusOf({ cliAlive: false, foreground }, snapshot(), NOW);
    terminalStatusOf({ cliAlive: false, startPendingSince: NOW - 2_000, foreground }, snapshot(), NOW);
    expect(asked).toBe(0);
    terminalStatusOf({ ...pending, foreground }, snapshot(), NOW);
    expect(asked).toBe(1);
  });

  it('카드 항목에도 실린다', () => {
    const { items } = overview({ sessions: [source({ snapshot: snapshot({ status: 'idle' }), terminal: { ...pending, foreground: () => 'shell' } })] });
    expect(items[0]!.terminal).toEqual({ cli: 'down' });
  });
});

describe('상태 줄 사용량(usage)', () => {
  it('세션의 활동 보기에 있는 사용량을 항목에 그대로 싣고, 없으면 키를 만들지 않는다', () => {
    const usage = { fiveHour: { usedPct: 30, resetsAt: '2026-11-27T05:00:00.000Z' }, cacheHitRatio: 0.9, effort: 'high' };
    const { items } = overview({ sessions: [source({ live: { usage } }), source({ snapshot: snapshot({ id: 's2' }), live: { lastAt: '2026-09-29T11:00:00.000Z' } })] });
    expect(items[0]!.usage).toEqual(usage);
    expect('usage' in items[1]!).toBe(false);
  });
});

describe('gateStatusOf의 지난 단계 수 (#1983)', () => {
  const agent = (event: unknown) => ({ type: 'agent', runId: 'r1', event }) as StudioEvent;
  const passed = [agent({ type: 'verify_start', files: [] }), agent({ type: 'verify_result', report: { ok: true }, text: '', moreChecks: true }), agent({ type: 'gate_done', ok: true })];
  const made = { sha: 'new', passedStages: ['run', 'contract_check', 'test'] };
  const older = { sha: 'old', passedStages: ['run', 'contract_check'] };
  const snapshot = { running: false, checkpoints: [made, older] } as unknown as SessionSnapshot;

  it('이번 실행이 남긴 체크포인트의 단계 수다', () => {
    const recent = [...passed, { type: 'checkpoint', runId: 'r1', checkpoint: made } as unknown as StudioEvent];
    expect(gateStatusOf(snapshot, recent)).toEqual({ state: 'passed', checkpoints: 2, passedStages: 3 });
  });

  it('이번 실행이 체크포인트를 남기지 않았으면 앞 체크포인트의 수를 가져오지 않는다', () => {
    expect(gateStatusOf(snapshot, passed)).toEqual({ state: 'passed', checkpoints: 2 });
  });
});
