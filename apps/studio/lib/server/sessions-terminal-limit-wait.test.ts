import { spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import type { Sandbox } from '@jangseung/sandbox';
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { StudioEvent } from '../studio-events';

/**
 * 사용 한도에 걸린 실행을 닫지 않고 CLI가 이어 가기를 기다린다(ADR-385)를 실제 sessions.ts로 본다. 가짜는 샌드박스(Docker)와 세션 터미널(컨테이너의 CLI)뿐이다.
 * 훅은 시험이 직접 부른다. 진짜 한도에서 훅이 오는 차례는 확인하지 못했으므로, 올 수 있는 차례를 모두 늘어놓고 본다
 */
const fake = vi.hoisted(() => ({
  root: '',
  execCalls: [] as string[][],
  failCommands: [] as string[],
  /** holdWord가 든 명령은 hold가 풀릴 때까지 끝나지 않는다(검증을 도는 중으로 붙잡아 둔다) */
  holdWord: undefined as string | undefined,
  hold: undefined as Promise<void> | undefined,
  /** 터미널 안에 CLI가 떠 있는가 */
  cliAlive: true as boolean,
  /** 세션 터미널(CLI)에 보낸 Esc의 기록 */
  interrupts: [] as string[],
  /** 서비스가 떠 있는 주소(시험마다 계약을 내놓는 작은 서버) */
  serviceUrl: 'http://127.0.0.1:1',
}));

vi.mock('@jangseung/sandbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/sandbox')>();
  const sandbox = {
    id: 'studio-limitwait-fake',
    name: 'fake',
    async start() {
      return [];
    },
    async restart(service: string) {
      return { service, containerPort: 8080, url: fake.serviceUrl };
    },
    async sync() {
      return { elapsedMs: 0, checks: 1 };
    },
    async endpoint(service: string) {
      return { service, containerPort: 8080, url: fake.serviceUrl };
    },
    async state() {
      return 'running';
    },
    async stats() {
      return [];
    },
    async *logs() {},
    async exec(_service: string, command: string[]) {
      if (command[0] === 'sh' && command[2]?.startsWith('rm -f /tmp/b-studio-test-report.json ')) return { exitCode: 0, stdout: '', stderr: '' };
      fake.execCalls.push(command);
      if (fake.holdWord && command.includes(fake.holdWord)) await fake.hold;
      if (fake.failCommands.some((word) => command.includes(word))) return { exitCode: 1, stdout: '', stderr: 'FAILED: OrderTest' };
      return { exitCode: 0, stdout: 'ok', stderr: '' };
    },
    async execToFile() {
      return { exitCode: 0, stdout: '', stderr: '' };
    },
    async execFromFile() {
      return { exitCode: 0, stdout: '', stderr: '' };
    },
    redact: (text: string) => text,
    findSecrets: () => [],
    async callExternal() {
      return { decision: 'deny' as const, status: 404, body: '', masked: 0 };
    },
    async destroy() {},
  } as unknown as Sandbox;
  return { ...actual, providerFromEnv: () => ({ name: 'fake', isolation: undefined, create: async () => sandbox }) };
});

vi.mock('./projects', () => ({ findProject: async () => (await import('@jangseung/spec')).loadProject(fake.root) }));
vi.mock('@jangseung/agent', async (importOriginal) => ({ ...(await importOriginal<typeof import('@jangseung/agent')>()), preflightCodex: async () => ({ ok: true as const }) }));
vi.mock('./session-terminal', () => ({
  disposeSessionTerminal: async () => {},
  interruptSessionTerminal: (sessionId: string) => {
    fake.interrupts.push(sessionId);
  },
  noteSessionTerminalCli: () => {},
  sessionTerminalCliAlive: () => fake.cliAlive,
  sessionTerminalMode: () => 'container',
  warnSessionTerminal: () => {},
  terminalPause: () => undefined,
}));

import { checkLimitWait, limitWaitView, terminalLimitWaitMs } from './session-limit-wait';
import { cancelRun, createSession, getSnapshot, openTerminalRunId, sessionHistory, sessionTerminalTarget, stopSession, subscribe, terminalGatewayHandlersForTest } from './sessions';

const saved = { mode: process.env.JANGSEUNG_MODE, auth: process.env.JANGSEUNG_AUTH, sessions: process.env.JANGSEUNG_SESSIONS_DIR, experimental: process.env.JANGSEUNG_EXPERIMENTAL, usage: process.env.JANGSEUNG_USAGE_DIR };

const STUDIO_YAML = `version: 1
name: limitwait
services:
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi, contract: { extract: /v3/api-docs } }
workflow:
  required: [plan, implement, run, contract_check, test, review, checkpoint]
  tests:
    - name: unit
      service: api
      command: [./gradlew, test]
`;

beforeEach(async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'b-studio-limitwait-session-'));
  const project = path.join(root, 'project');
  await mkdir(path.join(project, 'api/src'), { recursive: true });
  await writeFile(path.join(project, 'studio.yaml'), STUDIO_YAML);
  await writeFile(path.join(project, 'compose.yaml'), 'services:\n  api: { build: ./api }\n');
  await writeFile(path.join(project, 'api/src/Order.java'), 'class Order {}\n');
  fake.root = project;
  fake.execCalls = [];
  fake.failCommands = [];
  fake.holdWord = undefined;
  fake.hold = undefined;
  fake.interrupts = [];
  fake.cliAlive = true;
  process.env.JANGSEUNG_TERMINAL_LIMIT_WAIT = '1';
  delete process.env.JANGSEUNG_TERMINAL_LIMIT_WAIT_HOURS;
  await serveContract();
  process.env.JANGSEUNG_MODE = 'api';
  process.env.JANGSEUNG_AUTH = 'none';
  process.env.JANGSEUNG_EXPERIMENTAL = '1';
  process.env.JANGSEUNG_SESSIONS_DIR = path.join(root, 'sessions');
  process.env.JANGSEUNG_USAGE_DIR = path.join(root, 'usage');
  Object.assign(process.env, {
    GIT_AUTHOR_NAME: 'verify',
    GIT_AUTHOR_EMAIL: 'verify@example.com',
    GIT_COMMITTER_NAME: 'verify',
    GIT_COMMITTER_EMAIL: 'verify@example.com',
    JANGSEUNG_GIT_AUTHOR_NAME: 'verify',
    JANGSEUNG_GIT_AUTHOR_EMAIL: 'verify@example.com',
  });
});

const servers: Server[] = [];
const contract = {
  openapi: '3.0.1',
  paths: { '/api/orders': { get: { responses: { '200': { content: { 'application/json': { schema: { $ref: '#/components/schemas/OrderResponse' } } } } } } } },
  components: { schemas: { OrderResponse: { type: 'object', properties: { id: { type: 'string' }, memo: { type: 'string' } } } } },
};

/** 게이트가 계약을 뽑는 서비스 */
async function serveContract(): Promise<void> {
  const server = createServer((_request, response) => {
    response.writeHead(200, { 'content-type': 'application/json' });
    response.end(JSON.stringify(contract));
  });
  servers.push(server);
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  fake.serviceUrl = `http://127.0.0.1:${(server.address() as { port: number }).port}`;
}

const openSessions: string[] = [];
afterEach(async () => {
  for (const server of servers.splice(0)) await new Promise<void>((resolve) => server.close(() => resolve()));
  // 붙잡아 둔 약속을 풀고 세션을 멈춘다(남은 비동기 일이 다음 시험에 새지 않게)
  for (const id of openSessions.splice(0)) await stopSession(id).catch(() => {});
});

afterAll(() => {
  for (const [key, value] of [
    ['JANGSEUNG_MODE', saved.mode],
    ['JANGSEUNG_AUTH', saved.auth],
    ['JANGSEUNG_SESSIONS_DIR', saved.sessions],
    ['JANGSEUNG_EXPERIMENTAL', saved.experimental],
    ['JANGSEUNG_USAGE_DIR', saved.usage],
    ['JANGSEUNG_TERMINAL_LIMIT_WAIT', undefined],
    ['JANGSEUNG_TERMINAL_LIMIT_WAIT_HOURS', undefined],
    ['JANGSEUNG_TERMINAL_STALL_SECONDS', undefined],
  ] as const) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
});

interface Opened {
  id: string;
  work: string;
  gateway: ReturnType<typeof terminalGatewayHandlersForTest>;
  events: StudioEvent[];
  ofType<T extends StudioEvent['type']>(type: T): Array<Extract<StudioEvent, { type: T }>>;
}

async function open(backend?: 'codex'): Promise<Opened> {
  const id = (await createSession('limitwait', 'kim', 'copy', backend ? { backend } : {})).id;
  openSessions.push(id);
  const started = Date.now();
  while (getSnapshot(id)?.status !== 'ready') {
    if (Date.now() - started > 10_000) throw new Error(`세션이 준비되지 않았습니다 (${getSnapshot(id)?.status})`);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  const events: StudioEvent[] = [];
  subscribe(id, (event) => events.push(event));
  const { root } = sessionTerminalTarget(id);
  return { id, work: root, gateway: terminalGatewayHandlersForTest(id), events, ofType: (type) => events.filter((event): event is Extract<StudioEvent, { type: typeof type }> => event.type === type) };
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function until(what: string, ready: () => boolean): Promise<void> {
  const started = Date.now();
  while (!ready()) {
    if (Date.now() - started > 10_000) throw new Error(`${what}이(가) 오지 않았습니다`);
    await sleep(10);
  }
}

async function finishedRuns(session: Opened, count: number): Promise<Array<Extract<StudioEvent, { type: 'run_finished' }>>> {
  await until(`실행 닫힘 ${count}개`, () => session.ofType('run_finished').length >= count);
  return session.ofType('run_finished');
}

const ORIGINAL = 'class Order {}\n';
const fileOf = (session: Opened, file = 'api/src/Order.java') => readFile(path.join(session.work, file), 'utf8');
const edit = (session: Opened, file: string, content: string) => writeFile(path.join(session.work, file), content);
const WRITE = { tool_name: 'Write', tool_input: { file_path: '/workspace/api/src/Order.java', content: 'class Order { String memo; }\n' } };


/** 사용 한도 같은 API 오류로 턴이 끝났을 때 CLI가 Stop 대신 보내는 훅의 입력(error가 종류다. CLI 2.1.326 실행 파일에서 읽었다) */
const failure = (error?: unknown) => ({ hook_event_name: 'StopFailure', ...(error === undefined ? {} : { error }), last_assistant_message: 'API Error: usage limit reached' });

async function openRunWithEdit(session: Opened, prompt = '주문에 메모 필드 추가'): Promise<void> {
  await session.gateway.prompt({ prompt });
  expect(await session.gateway.preTool(WRITE)).toEqual({});
  await edit(session, 'api/src/Order.java', 'class Order { String memo; }\n');
}

type Hooks = Opened['gateway'];
const limit = (session: Opened) => session.gateway.stopFailure(failure('rate_limit'));
const notify = (session: Opened, kind: string) => session.gateway.notification({ hook_event_name: 'Notification', notification_type: kind, message: kind });
const CHANGED = 'class Order { String memo; }\n';
const HOUR = 60 * 60_000;

/** 파일을 바꾼 실행이 한도에 걸려 기다리는 중까지 */
async function limited(): Promise<{ session: Opened; runId: string }> {
  const session = await open();
  await openRunWithEdit(session);
  const runId = openTerminalRunId(session.id)!;
  await limit(session);
  return { session, runId };
}

/** 실패로 닫히고 파일이 되돌아갔고 게이트를 돌리지 않았다 */
async function expectFailed(session: Opened, why: string): Promise<void> {
  const finished = await finishedRuns(session, 1);
  expect(finished).toHaveLength(1);
  expect(finished[0]).toMatchObject({ status: 'failed' });
  expect(finished[0]!.summary).toContain(why);
  expect(await fileOf(session)).toBe(ORIGINAL);
  expect(openTerminalRunId(session.id)).toBeUndefined();
  expect(getSnapshot(session.id)!.running).toBe(false);
  expect(limitWaitView(session.id)).toBeUndefined();
  expect(fake.execCalls.filter((command) => command.includes('test'))).toEqual([]);
}

describe('꺼져 있으면 지금과 같다', () => {
  it.each([undefined, '0'])('설정이 %j이면 바로 실패로 닫고 되돌린다', async (value) => {
    if (value === undefined) delete process.env.JANGSEUNG_TERMINAL_LIMIT_WAIT;
    else process.env.JANGSEUNG_TERMINAL_LIMIT_WAIT = value;
    const { session } = await limited();
    await expectFailed(session, 'API 오류(rate_limit)로 턴이 끝나 요청을 닫았습니다.');
    expect(JSON.stringify(sessionHistory(session.id))).not.toContain('이어 가기를 기다립니다');
    expect(Object.keys(getSnapshot(session.id)!).filter((key) => /limitwait/i.test(key))).toEqual([]);
  }, 30_000);

  it('모르는 값이면 실행을 열지 않고 까닭을 말한다', async () => {
    const session = await open();
    process.env.JANGSEUNG_TERMINAL_LIMIT_WAIT = 'yes';
    await expect(session.gateway.prompt({ prompt: '설명해줘' })).rejects.toThrow(/JANGSEUNG_TERMINAL_LIMIT_WAIT는 1/);
    expect(getSnapshot(session.id)!.running).toBe(false);
    for (const hours of ['0', '25', '1.5', 'x']) expect(() => terminalLimitWaitMs({ JANGSEUNG_TERMINAL_LIMIT_WAIT: '1', JANGSEUNG_TERMINAL_LIMIT_WAIT_HOURS: hours })).toThrow(/1 이상 24 이하/);
    expect(terminalLimitWaitMs({ JANGSEUNG_TERMINAL_LIMIT_WAIT: '1' })).toBe(6 * HOUR);
    expect(terminalLimitWaitMs({ JANGSEUNG_TERMINAL_LIMIT_WAIT: '1', JANGSEUNG_TERMINAL_LIMIT_WAIT_HOURS: '2' })).toBe(2 * HOUR);
  }, 30_000);
});

describe('켜면 한도에서 기다렸다가 같은 실행으로 잇는다', () => {
  // 한도가 풀린 뒤 어떤 훅이 먼저 오는지는 문서에 없다. 무엇이 먼저 와도 같은 실행이다
  it.each<[string, (gateway: Hooks) => Promise<unknown>]>([
    ['요청 훅', (gateway) => gateway.prompt({ prompt: 'Continue from where you left off.' })],
    ['쓰기 도구 훅', (gateway) => gateway.preTool(WRITE)],
    ['이어 갔다는 알림', (gateway) => gateway.notification({ hook_event_name: 'Notification', notification_type: 'quota_auto_resume_fired', message: '' })],
    ['아무 신호 없이 턴 끝', async () => {}],
  ])('%s이(가) 먼저 와도 한 실행으로 게이트를 통과하고 시도를 쓰지 않는다', async (name, resume) => {
    const { session, runId } = await limited();
    expect(session.ofType('run_finished')).toEqual([]);
    expect(session.ofType('reverted')).toEqual([]);
    expect(await fileOf(session)).toBe(CHANGED);
    expect(openTerminalRunId(session.id)).toBe(runId);
    expect(limitWaitView(session.id)).toBeDefined();

    await resume(session.gateway);
    if (name !== '아무 신호 없이 턴 끝') expect(limitWaitView(session.id)).toBeUndefined();
    const answer = await session.gateway.stop({ last_assistant_message: '추가했습니다.' });
    expect(answer.message).toContain('검증 통과');
    const finished = await finishedRuns(session, 1);
    expect(finished).toHaveLength(1);
    expect(finished[0]).toMatchObject({ runId, status: 'done' });
    expect(session.ofType('run_started').map((event) => event.runId)).toEqual([runId]);
    expect(session.ofType('agent').filter((event) => event.event.type === 'verify_start')).toHaveLength(1);
    expect(await fileOf(session)).toBe(CHANGED);
    expect(limitWaitView(session.id)).toBeUndefined();
  }, 30_000);

  it('이어 간 뒤에도 게이트는 그대로다: 검사가 실패하면 통과시키지 않고 돌려보낸다', async () => {
    const { session } = await limited();
    fake.failCommands = ['test'];
    expect((await session.gateway.stop({ last_assistant_message: '추가했습니다.' })).feedback).toContain('OrderTest');
    // 돌려보낸 뒤 또 한도에 걸려 닫히면 앞선 검증 결과도 함께 적는다
    await limit(session);
    await notify(session, 'quota_auto_resume_disabled');
    expect((await finishedRuns(session, 1))[0]!.summary).toContain('OrderTest');
    expect(await fileOf(session)).toBe(ORIGINAL);
  }, 30_000);

  it('메인이 움직였다는 증거가 아닌 것으로는 기다림을 풀지 않는다', async () => {
    const { session } = await limited();
    const since = limitWaitView(session.id);
    // 한도 앞에서 끝난 도구의 훅이 늦게 닿았다
    await session.gateway.activity!({ hook_event_name: 'PostToolUse', tool_name: 'Read' });
    const clock = vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 60_000);
    try {
      await session.gateway.activity!({ hook_event_name: 'PostToolUse', tool_name: 'Read', agent_id: 'sub-1' });
      await session.gateway.activity!({ hook_event_name: 'SubagentStop' });
      await session.gateway.preTool({ tool_name: 'Read', tool_input: {}, agent_id: 'sub-1' });
      await session.gateway.prompt({ prompt: '/model' });
      await session.gateway.statusline!({});
      await limit(session);
      expect(limitWaitView(session.id)).toEqual(since);
      // 시간이 지나 온 메인의 도구 훅은 증거다
      await session.gateway.activity!({ hook_event_name: 'PreToolUse', tool_name: 'Read' });
      expect(limitWaitView(session.id)).toBeUndefined();
    } finally {
      clock.mockRestore();
    }
    expect(session.ofType('run_finished')).toEqual([]);
  }, 30_000);

  it('기다리는 동안 정체로 알리지 않는다', async () => {
    process.env.JANGSEUNG_TERMINAL_STALL_SECONDS = '1';
    try {
      const { session } = await limited();
      await sleep(2_600);
      const warnings = session.ofType('agent').flatMap((event) => (event.event.type === 'warning' ? [event.event.message] : []));
      expect(warnings).toHaveLength(1);
      expect(warnings[0]).toContain('이어 가기를 기다립니다');
    } finally {
      delete process.env.JANGSEUNG_TERMINAL_STALL_SECONDS;
    }
  }, 30_000);

  it('기다리는 세션은 다른 세션의 실행과 게이트를 붙잡지 않는다', async () => {
    const { session: held } = await limited();
    const other = await open();
    await openRunWithEdit(other);
    expect((await other.gateway.stop({ last_assistant_message: '추가했습니다.' })).message).toContain('검증 통과');
    expect(limitWaitView(held.id)).toBeDefined();
    expect(held.ofType('run_finished')).toEqual([]);
  }, 30_000);
});

describe('이어지지 않으면 실패로 닫고 되돌린다', () => {
  it.each(['quota_auto_resume_disabled', 'quota_auto_resume_stale', 'idle_prompt'])('알림 %s', async (kind) => {
    const { session } = await limited();
    await notify(session, kind);
    await expectFailed(session, '이어지지 않아 요청을 닫았습니다');
    expect(getSnapshot(session.id)!.terminalAttention).toBeUndefined();
  }, 30_000);

  it('CLI가 끝났다: 취소가 아니라 실패다', async () => {
    const { session } = await limited();
    await session.gateway.sessionEnd({ hook_event_name: 'SessionEnd', reason: 'prompt_input_exit' });
    await expectFailed(session, 'CLI가 끝났습니다.');
  }, 30_000);

  it('CLI가 끝 훅 없이 사라졌다', async () => {
    const { session } = await limited();
    checkLimitWait(session.id);
    expect(limitWaitView(session.id)).toBeDefined();
    fake.cliAlive = false;
    checkLimitWait(session.id);
    await expectFailed(session, 'CLI가 떠 있지 않습니다.');
  }, 30_000);

  it('상한이 지났다. 한도에 거듭 걸려도 상한은 새로 시작하지 않는다', async () => {
    process.env.JANGSEUNG_TERMINAL_LIMIT_WAIT_HOURS = '1';
    const { session } = await limited();
    const now = Date.now();
    checkLimitWait(session.id, now + HOUR - 60_000);
    expect(limitWaitView(session.id)).toBeDefined();
    // 50분 기다린 뒤 이어 갔다가 바로 다시 걸렸다: 남은 것은 10분이다
    const clock = vi.spyOn(Date, 'now').mockReturnValue(now + 50 * 60_000);
    try {
      await notify(session, 'quota_auto_resume_fired');
      await limit(session);
    } finally {
      clock.mockRestore();
    }
    checkLimitWait(session.id, now + 59 * 60_000);
    expect(limitWaitView(session.id)).toBeDefined();
    checkLimitWait(session.id, now + HOUR + 60_000);
    await expectFailed(session, '기다리는 상한(1시간)이 지났습니다.');
  }, 30_000);

  it('사람이 취소했다: 지금처럼 취소로 닫고 되돌린다', async () => {
    const { session, runId } = await limited();
    cancelRun(session.id, runId);
    const [finished] = await finishedRuns(session, 1);
    expect(finished).toMatchObject({ runId, status: 'cancelled' });
    expect(await fileOf(session)).toBe(ORIGINAL);
    expect(limitWaitView(session.id)).toBeUndefined();
  }, 30_000);

  it('세션을 멈추면 기다림도 없다', async () => {
    const { session } = await limited();
    await stopSession(session.id);
    expect(limitWaitView(session.id)).toBeUndefined();
  }, 30_000);

  it.each(['authentication_failed', undefined])('사용 한도가 아닌 오류(%s)는 기다리지 않는다. 기다리던 중에 와도 닫는다', async (error) => {
    const session = await open();
    await openRunWithEdit(session);
    await limit(session);
    await session.gateway.stopFailure(failure(error));
    await expectFailed(session, '로 턴이 끝나 요청을 닫았습니다');
  }, 30_000);

  it('claude가 아닌 CLI는 기다리지 않는다', async () => {
    process.env.JANGSEUNG_BACKENDS = 'api,codex';
    try {
      const session = await open('codex');
      await openRunWithEdit(session);
      await limit(session);
      await expectFailed(session, 'API 오류(rate_limit)로 턴이 끝나 요청을 닫았습니다.');
    } finally {
      delete process.env.JANGSEUNG_BACKENDS;
    }
  }, 30_000);
});

describe('스튜디오를 다시 띄우면', () => {
  it('기다림이 남지 않고, 열려 있던 실행은 끝난 것으로 닫힌다', async () => {
    const { session, runId } = await limited();
    // 저장은 모아서 한다. 기다림이 시작된 뒤의 상태가 적힌 것을 본다
    const file = path.join(session.work, '.git', 'b-studio', 'session.json');
    const started = Date.now();
    let text = '';
    while (!text.includes('이어 가기를 기다립니다')) {
      if (Date.now() - started > 10_000) throw new Error('저장되지 않았습니다');
      await sleep(50);
      text = await readFile(file, 'utf8').catch(() => '');
    }
    expect(Object.keys((JSON.parse(text) as { snapshot: object }).snapshot).filter((key) => /wait/i.test(key))).toEqual([]);

    // 꺼진 스튜디오가 남긴 것으로 보이게 하고, 빈 기억으로 다시 읽는다
    const dead = spawnSync('true').pid!;
    await stopSession(session.id);
    await writeFile(file, JSON.stringify({ ...(JSON.parse(text) as object), owner: { pid: dead } }));
    const memory = globalThis as { __bStudio?: unknown; __bStudioLimitWaits?: unknown };
    delete memory.__bStudio;
    delete memory.__bStudioLimitWaits;
    vi.resetModules();
    const again = await import('./sessions');
    await again.recoverSessions();
    expect(again.getSnapshot(session.id)!.running).toBe(false);
    expect((await import('./session-limit-wait')).limitWaitView(session.id)).toBeUndefined();
    const history = again.sessionHistory(session.id);
    expect(history.filter((event) => event.type === 'run_finished')).toMatchObject([{ runId, status: expect.stringMatching(/^(error|failed|cancelled)$/) }]);
  }, 30_000);
});
