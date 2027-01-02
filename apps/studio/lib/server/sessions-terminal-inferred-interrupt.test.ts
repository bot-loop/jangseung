import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import type { Sandbox } from '@jangseung/sandbox';
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { StudioEvent } from '../studio-events';

/**
 * 사람이 끊은 턴을 추정 상태로 표시하는 것(#1668, ADR-304)을 실제 sessions.ts로 본다. 가짜는 샌드박스(Docker)와 세션 터미널(컨테이너의 CLI)뿐이다.
 * CLI가 하는 일은 훅을 부르는 것과 작업 복사본의 파일을 고치는 것이므로 테스트가 그 둘을 직접 한다. 작업 복사본·체크포인트·게이트는 실제 코드가 돈다.
 * 기존 터미널 시험(`sessions-terminal-gateway.test.ts`)의 가짜 샌드박스·가짜 훅 방식과 같다.
 */
const fake = vi.hoisted(() => ({
  root: '',
  execCalls: [] as string[][],
  failCommands: [] as string[],
  /** 켜면 샌드박스를 켜지 못한다(샌드박스·도커 쪽 문제) */
  startFails: false as boolean,
  starts: 0,
  /** 값이 있으면 `start`가 이 약속이 풀릴 때까지 끝나지 않는다(샌드박스를 켜는 중으로 붙잡아 둔다) */
  startHold: undefined as Promise<void> | undefined,
  /** holdWord가 든 명령은 hold가 풀릴 때까지 끝나지 않는다(검증을 도는 중으로 붙잡아 둔다) */
  holdWord: undefined as string | undefined,
  hold: undefined as Promise<void> | undefined,
  /** 세션 터미널(CLI)에 보낸 Esc의 기록 */
  interrupts: [] as string[],
  /** 세션 터미널에 CLI가 떠 있는가 */
  cliAlive: true,
  /** 화면에서 읽은 입력창. 권한·되묻기 창이 떠 있으면 unknown이다 */
  input: 'unknown' as 'empty' | 'typed' | 'unknown',
  inputReads: 0,
  /** 화면 읽기를 붙잡아 둔다. 읽는 사이에 일어난 일을 만들 때 쓴다 */
  inputHold: undefined as Promise<void> | undefined,
  /** 서비스가 떠 있는 주소(시험마다 계약을 내놓는 작은 서버) */
  serviceUrl: 'http://127.0.0.1:1',
}));

vi.mock('@jangseung/sandbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/sandbox')>();
  const sandbox = {
    id: 'studio-stopfail-fake',
    name: 'fake',
    async start() {
      fake.starts += 1;
      if (fake.startHold) await fake.startHold;
      if (fake.startFails) throw new actual.SandboxError('도커에 닿지 못했습니다', 'Cannot connect to the Docker daemon', { platform: true });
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
  sessionTerminalInputState: async () => {
    fake.inputReads += 1;
    await fake.inputHold;
    return fake.input;
  },
  sessionTerminalMode: () => 'container',
  warnSessionTerminal: () => {},
  terminalPause: () => undefined,
}));

import { terminalStatusOf } from './agents-overview';
import { cancelRun, createSession, getSnapshot, noteHumanTerminalInput, openTerminalRunId, sessionTerminalActivityLog, sessionTerminalTarget, stopSession, subscribe, terminalGatewayHandlersForTest } from './sessions';

const saved = { mode: process.env.JANGSEUNG_MODE, auth: process.env.JANGSEUNG_AUTH, sessions: process.env.JANGSEUNG_SESSIONS_DIR, experimental: process.env.JANGSEUNG_EXPERIMENTAL, usage: process.env.JANGSEUNG_USAGE_DIR };

const STUDIO_YAML = `version: 1
name: infer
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
  const root = await mkdtemp(path.join(tmpdir(), 'b-studio-infer-session-'));
  const project = path.join(root, 'project');
  await mkdir(path.join(project, 'api/src'), { recursive: true });
  await writeFile(path.join(project, 'studio.yaml'), STUDIO_YAML);
  await writeFile(path.join(project, 'compose.yaml'), 'services:\n  api: { build: ./api }\n');
  await writeFile(path.join(project, 'api/src/Order.java'), 'class Order {}\n');
  fake.root = project;
  fake.execCalls = [];
  fake.failCommands = [];
  fake.startFails = false;
  fake.starts = 0;
  fake.startHold = undefined;
  fake.holdWord = undefined;
  fake.hold = undefined;
  fake.input = 'unknown';
  fake.inputReads = 0;
  fake.inputHold = undefined;
  fake.interrupts = [];
  fake.cliAlive = true;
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

async function open({ lazy = false }: { lazy?: boolean } = {}): Promise<Opened> {
  const id = (await createSession('infer', 'kim', 'copy', lazy ? { boot: 'on-demand' as const } : {})).id;
  openSessions.push(id);
  const started = Date.now();
  while (getSnapshot(id)?.status !== (lazy ? 'idle' : 'ready')) {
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

const fileOf = (session: Opened, file = 'api/src/Order.java') => readFile(path.join(session.work, file), 'utf8');
const edit = (session: Opened, file: string, content: string) => writeFile(path.join(session.work, file), content);
const WRITE = { tool_name: 'Write', tool_input: { file_path: '/workspace/api/src/Order.java', content: 'class Order { String memo; }\n' } };


async function openRunWithEdit(session: Opened, prompt = '주문에 메모 필드 추가'): Promise<void> {
  await session.gateway.prompt({ prompt });
  expect(await session.gateway.preTool(WRITE)).toEqual({});
  await edit(session, 'api/src/Order.java', 'class Order { String memo; }\n');
}

/** 끝난 훅 하나: 정착 대기(1초)보다 길게 기다린다 */
const SETTLE = 1_200;

const ESC = '\x1b';
const CTRL_C = '\x03';

/** desk·휴대폰이 읽는 터미널 상태(/api/agents의 terminal)를 이 세션의 기억에서 만든다 */
const statusOf = (id: string) => terminalStatusOf({ cliAlive: fake.cliAlive }, getSnapshot(id));
const inferredOf = (session: Opened) => getSnapshot(session.id)!.terminalInferred;


describe('결함의 증상(#1668): 사람이 끊어 Stop 훅이 오지 않으면 실행이 열린 채 "작업 중"으로 남는다', () => {
  it('Esc 뒤 훅이 오지 않아도 지금 코드는 열린 실행을 그대로 두고 아무 표시도 내지 않는다', async () => {
    const session = await open();
    await openRunWithEdit(session);
    const runId = openTerminalRunId(session.id)!;
    noteHumanTerminalInput(session.id, ESC);
    await sleep(SETTLE);
    expect(openTerminalRunId(session.id)).toBe(runId);
    expect(getSnapshot(session.id)!.running).toBe(true);
    // 고치기 전에는 이 표시가 없어 desk·휴대폰·wait가 계속 작업 중으로 본다
    expect(inferredOf(session)).toEqual({ kind: 'interrupted', at: expect.any(String) });
    expect(statusOf(session.id)).toMatchObject({ cli: 'up', inferred: 'interrupted' });
  }, 30_000);
});

describe('끊긴 듯함(추정) 표시 (ADR-304)', () => {
  it('끊는 키(Esc·Ctrl-C) 뒤 1초 안에 훅이 없으면 표시한다. 그 전에는 없다. 실행은 열려 있고 닫기·게이트·되돌림·체크포인트가 없다', async () => {
    for (const key of [ESC, CTRL_C]) {
      const session = await open();
      await openRunWithEdit(session);
      const before = fake.execCalls.length;
      noteHumanTerminalInput(session.id, key);
      await sleep(300);
      expect(inferredOf(session)).toBeUndefined();
      await until('추정 표시', () => inferredOf(session) !== undefined);
      expect(inferredOf(session)).toMatchObject({ kind: 'interrupted' });
      expect(session.ofType('terminal_inferred')).toHaveLength(1);
      // 표시와 기다리기에만 쓴다
      expect(openTerminalRunId(session.id)).toBeDefined();
      expect(getSnapshot(session.id)!.running).toBe(true);
      expect(session.ofType('run_finished')).toEqual([]);
      expect(session.ofType('reverted')).toEqual([]);
      expect(fake.execCalls.slice(before).filter((command) => command.includes('test'))).toEqual([]);
      expect(await fileOf(session)).toBe('class Order { String memo; }\n');
      expect(fake.interrupts).toEqual([]);
    }
  }, 30_000);

  it('정착 대기 안에 어떤 훅이든 오면 표시하지 않는다(진짜 신호가 있었다)', async () => {
    const hooks: Array<[string, (session: Opened) => Promise<unknown>]> = [
      ['preTool', (session) => session.gateway.preTool(WRITE)],
      ['activity', (session) => session.gateway.activity!({ hook_event_name: 'PostToolUse', tool_name: 'Write', tool_input: {} })],
      ['notification', (session) => session.gateway.notification({ hook_event_name: 'Notification', notification_type: 'idle_prompt' })],
    ];
    for (const [name, hook] of hooks) {
      const session = await open();
      await openRunWithEdit(session);
      noteHumanTerminalInput(session.id, ESC);
      await sleep(200);
      await hook(session);
      await sleep(SETTLE);
      expect(inferredOf(session), name).toBeUndefined();
    }
  }, 60_000);

  it('텔레메트리는 훅이 아니다: 정착 대기 안에 와도 표시를 막지 않는다(끊기 앞 요청의 늦은 내보내기일 수 있다)', async () => {
    const session = await open();
    await openRunWithEdit(session);
    noteHumanTerminalInput(session.id, ESC);
    await session.gateway.telemetry({});
    await until('추정 표시', () => inferredOf(session) !== undefined);
  }, 30_000);

  it('표시 뒤 다음 훅(아무것이나)이 오면 지운다. 새 요청이 와도 같은 실행에 붙고 표시는 없다', async () => {
    const session = await open();
    await openRunWithEdit(session);
    noteHumanTerminalInput(session.id, ESC);
    await until('추정 표시', () => inferredOf(session) !== undefined);
    expect(statusOf(session.id).inferred).toBe('interrupted');
    const runId = openTerminalRunId(session.id);
    await session.gateway.notification({ hook_event_name: 'Notification', notification_type: 'idle_prompt' });
    expect(inferredOf(session)).toBeUndefined();
    expect(statusOf(session.id).inferred).toBeUndefined();
    expect(session.ofType('terminal_inferred').map((event) => event.kind)).toEqual(['interrupted', undefined]);
    expect(openTerminalRunId(session.id)).toBe(runId);
  }, 30_000);

  it('다음 요청의 Stop 훅에서 게이트가 평소처럼 돈다(추정이 게이트를 대신하거나 막지 않는다)', async () => {
    const session = await open();
    await openRunWithEdit(session);
    noteHumanTerminalInput(session.id, ESC);
    await until('추정 표시', () => inferredOf(session) !== undefined);
    expect(fake.execCalls.filter((command) => command.includes('test'))).toEqual([]);
    await session.gateway.prompt({ prompt: '이어서 해 줘' });
    expect(inferredOf(session)).toBeUndefined();
    await session.gateway.stop({ last_assistant_message: '추가했습니다.' });
    await finishedRuns(session, 1);
    expect(fake.execCalls.some((command) => command.includes('test'))).toBe(true);
  }, 30_000);

  it('걸지 않는 경우: 끊는 키가 아님·열린 실행 없음·CLI가 없음·사람의 창이 떠 있음·입력창에 있음', async () => {
    // 끊는 키가 아닌 입력(글, 방향키, 붙여넣은 글 속의 제어 글자)
    const keys = openRun();
    async function openRun(): Promise<Opened> {
      const session = await open();
      await openRunWithEdit(session);
      return session;
    }
    const session = await keys;
    for (const data of ['a', '\x1b[A', '\r', `\x1b[200~${CTRL_C}${ESC}\x1b[201~`, `\x1b[200~${CTRL_C}`]) noteHumanTerminalInput(session.id, data);
    await sleep(SETTLE);
    expect(inferredOf(session)).toBeUndefined();

    // 열린 실행이 없다(Stop으로 닫은 뒤의 Esc)
    const closed = await open();
    noteHumanTerminalInput(closed.id, ESC);
    await sleep(SETTLE);
    expect(inferredOf(closed)).toBeUndefined();

    // CLI가 떠 있지 않다(셸에 간 Esc)
    const shell = await openRun();
    fake.cliAlive = false;
    noteHumanTerminalInput(shell.id, ESC);
    await sleep(SETTLE);
    expect(inferredOf(shell)).toBeUndefined();
    fake.cliAlive = true;

    // 권한 창이 떠 있다: Esc는 창을 닫는 키다. 창이 남아 있을 수 있어 추정하지 않는다(Enter가 가면 승인이 눌린다)
    const asking = await openRun();
    await asking.gateway.notification({ hook_event_name: 'Notification', notification_type: 'permission_prompt', message: '허락?' });
    noteHumanTerminalInput(asking.id, ESC);
    await sleep(SETTLE);
    expect(inferredOf(asking)).toBeUndefined();

    // 입력창에 있다는 신호(입력 대기 알림)가 마지막 사건이다: Esc는 턴을 끊은 것이 아니다
    const idle = await openRun();
    await idle.gateway.notification({ hook_event_name: 'Notification', notification_type: 'idle_prompt' });
    noteHumanTerminalInput(idle.id, ESC);
    await sleep(SETTLE);
    expect(inferredOf(idle)).toBeUndefined();
  }, 60_000);

  it('서버가 스스로 보내는 끊기(취소)는 실행을 닫고, 그 사이의 사람 Esc가 닫힌 실행에 표시를 남기지 않는다', async () => {
    const session = await open();
    await openRunWithEdit(session);
    noteHumanTerminalInput(session.id, ESC);
    await session.gateway.sessionEnd({ reason: 'other' });
    await finishedRuns(session, 1);
    await sleep(SETTLE);
    expect(openTerminalRunId(session.id)).toBeUndefined();
    expect(inferredOf(session)).toBeUndefined();
    expect(statusOf(session.id).inferred).toBeUndefined();
  }, 30_000);

  it('실행이 닫히면 이미 건 표시도 지운다(닫힌 실행의 표시가 다음 요청에 남지 않는다)', async () => {
    const session = await open();
    await openRunWithEdit(session);
    noteHumanTerminalInput(session.id, ESC);
    await until('추정 표시', () => inferredOf(session) !== undefined);
    await stopSession(session.id);
    expect(inferredOf(session)).toBeUndefined();
  }, 30_000);

  it('화면의 취소(서버가 보내는 끊기)는 훅 없이 실행을 닫는다: 정착 대기 중이면 표시를 걸지 않고, 건 표시는 지운다. 서버의 Esc는 이 길을 거치지 않는다', async () => {
    const waiting = await open();
    await openRunWithEdit(waiting);
    noteHumanTerminalInput(waiting.id, ESC);
    cancelRun(waiting.id, openTerminalRunId(waiting.id)!);
    await finishedRuns(waiting, 1);
    await sleep(SETTLE);
    expect(inferredOf(waiting)).toBeUndefined();
    expect(waiting.ofType('terminal_inferred')).toEqual([]);
    // 서버가 보낸 Esc 한 번(취소)뿐이다: 사람의 입력이 아니라 추정을 만들지 않았다
    expect(fake.interrupts).toEqual([waiting.id]);

    const marked = await open();
    await openRunWithEdit(marked);
    noteHumanTerminalInput(marked.id, ESC);
    await until('추정 표시', () => inferredOf(marked) !== undefined);
    cancelRun(marked.id, openTerminalRunId(marked.id)!);
    await finishedRuns(marked, 1);
    expect(inferredOf(marked)).toBeUndefined();
    expect(statusOf(marked.id).inferred).toBeUndefined();
    expect(marked.ofType('terminal_inferred').map((event) => event.kind)).toEqual(['interrupted', undefined]);
  }, 30_000);

  it('끊는 키를 연달아 보내도 표시는 하나이고, 두 번째 키 뒤 훅이 오면 걸리지 않는다', async () => {
    const session = await open();
    await openRunWithEdit(session);
    noteHumanTerminalInput(session.id, ESC);
    await sleep(500);
    noteHumanTerminalInput(session.id, ESC);
    await sleep(SETTLE);
    expect(session.ofType('terminal_inferred')).toHaveLength(1);
  }, 30_000);
});

describe('권한·되묻기 창에 사람이 답한 뒤 (ADR-387)', () => {
  const ask = (session: Opened, command = 'rm -rf build') => session.gateway.notification({ hook_event_name: 'PermissionRequest', tool_name: 'Bash', tool_input: { command } });
  const attentionOf = (session: Opened) => getSnapshot(session.id)!.terminalAttention;
  const peekOf = (session: Opened) => sessionTerminalActivityLog(session.id, 'main').permission;
  async function asking(): Promise<Opened> {
    const session = await open();
    await openRunWithEdit(session);
    await ask(session);
    expect(statusOf(session.id).waiting).toBe('permission');
    return session;
  }

  it('Esc·Ctrl-C로 거절해 입력창이 돌아오면 권한 대기와 그 내용을 지우고 끊긴 듯함으로 바꾼다. 실행은 열어 둔다', async () => {
    for (const key of [ESC, CTRL_C]) {
      const session = await asking();
      fake.input = 'empty';
      noteHumanTerminalInput(session.id, key);
      await sleep(300);
      expect(attentionOf(session)).toBeDefined();
      await until('표시 풀림', () => attentionOf(session) === undefined);
      expect(peekOf(session)).toBeUndefined();
      expect(statusOf(session.id)).toEqual({ cli: 'up', inferred: 'interrupted' });
      expect(openTerminalRunId(session.id)).toBeDefined();
      expect(session.ofType('run_finished')).toEqual([]);
      expect(session.ofType('reverted')).toEqual([]);
      // 권한 창이 닫혔으니 그 뒤의 입력 대기 알림은 입력창 신호다
      await session.gateway.notification({ hook_event_name: 'Notification', notification_type: 'idle_prompt' });
      expect(statusOf(session.id).waiting).toBe('idle');
      fake.input = 'unknown';
    }
  }, 30_000);

  it('번호나 Enter로 답하면 표시만 푼다. 허락인지 거절인지 모르므로 끊긴 듯함으로 보지 않는다', async () => {
    for (const key of ['4', '\r']) {
      const session = await asking();
      // 사람이 벌써 다음 글을 쓰고 있어도 입력창은 돌아온 것이다
      fake.input = 'typed';
      noteHumanTerminalInput(session.id, key);
      await until('표시 풀림', () => attentionOf(session) === undefined);
      expect(statusOf(session.id)).toEqual({ cli: 'up' });
      expect(inferredOf(session)).toBeUndefined();
      fake.input = 'unknown';
    }
  }, 30_000);

  it('창이 남아 있거나 화면을 읽지 못하면 그대로 두고, 세 번까지만 본다', async () => {
    const session = await asking();
    noteHumanTerminalInput(session.id, '\x1b[B');
    await sleep(3 * 1_000 + 1_500);
    expect(statusOf(session.id).waiting).toBe('permission');
    expect(peekOf(session)?.lines).toEqual(['rm -rf build']);
    expect(fake.inputReads).toBe(3);
  }, 30_000);

  it('화면이 늦게 바뀌어도 푼다. 그사이 권한 알림이 와도 마찬가지다', async () => {
    const session = await asking();
    noteHumanTerminalInput(session.id, '4');
    await session.gateway.notification({ hook_event_name: 'Notification', notification_type: 'permission_prompt', message: 'Claude needs your permission to use Bash' });
    await until('첫 확인', () => fake.inputReads === 1);
    expect(attentionOf(session)).toBeDefined();
    fake.input = 'empty';
    await until('표시 풀림', () => attentionOf(session) === undefined);
  }, 30_000);

  it('그사이 다음 권한 창이 뜨면 그 표시를 지우지 않는다', async () => {
    const session = await asking();
    fake.input = 'empty';
    noteHumanTerminalInput(session.id, '1');
    await sleep(20);
    await ask(session, 'rm -rf dist');
    await sleep(SETTLE);
    expect(statusOf(session.id).waiting).toBe('permission');
    expect(peekOf(session)?.lines).toEqual(['rm -rf dist']);
  }, 30_000);

  it('키를 이어서 누르면 마지막 키부터 세고, 끊는 키 뒤 훅이 왔으면 끊긴 듯함으로 보지 않는다', async () => {
    const session = await asking();
    fake.input = 'empty';
    noteHumanTerminalInput(session.id, '\x1b[B');
    await sleep(700);
    noteHumanTerminalInput(session.id, ESC);
    await sleep(600);
    expect(attentionOf(session)).toBeDefined();
    await session.gateway.notification({ hook_event_name: 'Notification', notification_type: 'permission_prompt', message: 'Claude needs your permission to use Bash' });
    await until('표시 풀림', () => attentionOf(session) === undefined);
    expect(inferredOf(session)).toBeUndefined();
    expect(fake.inputReads).toBe(1);
  }, 30_000);

  it('화면을 읽는 사이 다음 창이 뜨거나 새 키가 오면 읽은 결과를 쓰지 않는다', async () => {
    for (const between of ['창', '키'] as const) {
      const session = await asking();
      const reads = fake.inputReads;
      let release = () => {};
      fake.inputHold = new Promise((resolve) => (release = resolve));
      fake.input = 'empty';
      noteHumanTerminalInput(session.id, '1');
      await until('화면 읽기', () => fake.inputReads === reads + 1);
      if (between === '창') await ask(session, 'rm -rf dist');
      else noteHumanTerminalInput(session.id, '\x1b[B');
      release();
      await sleep(100);
      expect(peekOf(session)?.lines).toEqual([between === '창' ? 'rm -rf dist' : 'rm -rf build']);
      expect(statusOf(session.id).waiting).toBe('permission');
      if (between === '키') await until('표시 풀림', () => attentionOf(session) === undefined);
    }
  }, 30_000);

  it('입력 대기 표시는 키를 보내도 풀지 않고 화면도 읽지 않는다', async () => {
    const session = await open();
    await openRunWithEdit(session);
    await session.gateway.notification({ hook_event_name: 'Notification', notification_type: 'idle_prompt' });
    fake.input = 'typed';
    noteHumanTerminalInput(session.id, 'h');
    await sleep(SETTLE);
    expect(statusOf(session.id).waiting).toBe('idle');
    expect(fake.inputReads).toBe(0);
  }, 30_000);

  it('CLI가 떠 있지 않거나 세션이 멈추면 화면을 읽지 않는다', async () => {
    const down = await asking();
    fake.cliAlive = false;
    noteHumanTerminalInput(down.id, ESC);
    fake.cliAlive = true;
    const stopped = await asking();
    noteHumanTerminalInput(stopped.id, ESC);
    await stopSession(stopped.id);
    await sleep(SETTLE);
    expect(fake.inputReads).toBe(0);
    expect(attentionOf(down)).toBeDefined();
  }, 30_000);
});
