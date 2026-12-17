import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import type { Sandbox } from '@jangseung/sandbox';
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { StudioEvent } from '../studio-events';

/**
 * 도구가 도는 중에 온 턴 끝(stop)이 실행을 먼저 닫은 뒤 같은 턴에서 바뀐 파일(#1804)을 실제 sessions.ts로 본다. 가짜는 샌드박스(Docker)와 세션 터미널(CLI)뿐이다.
 * CLI가 하는 일(훅 부르기, 작업 복사본의 파일 고치기)은 시험이 직접 한다. 위조한 stop은 관문 토큰을 가진 에이전트가 Bash 안에서 보낸 것과 같은 훅 호출이다.
 * 준비 코드는 `sessions-terminal-turn-end-rest.test.ts`와 같다.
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
  /** 붙잡힌 명령이 중단 신호로 끝난 횟수 */
  abortedExecs: 0,
  onAbort: undefined as (() => void) | undefined,
  /** 세션 터미널(CLI)에 보낸 Esc의 기록 */
  interrupts: [] as string[],
  /** 서비스가 떠 있는 주소(시험마다 계약을 내놓는 작은 서버) */
  serviceUrl: 'http://127.0.0.1:1',
  /** 세션 터미널 방식. 'host'(이 컴퓨터 방식)면 작업 복사본의 Git을 더 의심한다(이슈 #706) */
  terminalMode: 'container' as 'container' | 'host',
  /** 시험이 studio.yaml에 쓸 턴 상한 */
  maxTurns: undefined as number | undefined,
}));

vi.mock('@jangseung/sandbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/sandbox')>();
  const sandbox = {
    id: 'studio-stopclose-fake',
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
    async exec(_service: string, command: string[], options?: { signal?: AbortSignal }) {
      if (command[0] === 'sh' && command[2]?.startsWith('rm -f /tmp/b-studio-test-report.json ')) return { exitCode: 0, stdout: '', stderr: '' };
      fake.execCalls.push(command);
      if (fake.holdWord && command.includes(fake.holdWord)) {
        // 붙잡힌 명령은 풀리거나 넘겨받은 중단 신호가 서면 끝난다(신호가 선 횟수를 센다)
        await new Promise<void>((resolve) => {
          void fake.hold?.then(resolve);
          options?.signal?.addEventListener(
            'abort',
            () => {
              fake.abortedExecs += 1;
              fake.onAbort?.();
              resolve();
            },
            { once: true },
          );
        });
      }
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
  sessionTerminalMode: () => fake.terminalMode,
  warnSessionTerminal: () => {},
  terminalPause: () => undefined,
}));

import { createSession, getSnapshot, openTerminalRunId, sessionTerminalTarget, stopSession, subscribe, terminalGatewayHandlersForTest } from './sessions';

const saved = { mode: process.env.JANGSEUNG_MODE, auth: process.env.JANGSEUNG_AUTH, sessions: process.env.JANGSEUNG_SESSIONS_DIR, experimental: process.env.JANGSEUNG_EXPERIMENTAL, usage: process.env.JANGSEUNG_USAGE_DIR };

const STUDIO_YAML = `version: 1
name: termturn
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
  const root = await mkdtemp(path.join(tmpdir(), 'b-studio-stopclose-session-'));
  const project = path.join(root, 'project');
  await mkdir(path.join(project, 'api/src'), { recursive: true });
  await writeFile(path.join(project, 'studio.yaml'), STUDIO_YAML);
  fake.maxTurns = undefined;
  fake.terminalMode = 'container';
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
  fake.interrupts = [];
  fake.abortedExecs = 0;
  fake.onAbort = undefined;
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

async function open({ lazy = false, workspace = 'copy', maxTurns }: { lazy?: boolean; workspace?: 'copy' | 'local'; maxTurns?: number } = {}): Promise<Opened> {
  if (maxTurns !== undefined) await writeFile(path.join(fake.root, 'studio.yaml'), `${STUDIO_YAML}  maxTurns: ${maxTurns}\n`);
  const id = (await createSession('termturn', 'kim', workspace, lazy ? { boot: 'on-demand' as const } : {})).id;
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



const ORIGINAL = 'class Order {}\n';
const CHANGED = 'class Order { String memo; }\n';
const fileOf = (session: Opened, file = 'api/src/Order.java') => readFile(path.join(session.work, file), 'utf8');
const edit = (session: Opened, file: string, content: string) => writeFile(path.join(session.work, file), content);
const WRITE = { tool_name: 'Write', tool_input: { file_path: '/workspace/api/src/Order.java', content: CHANGED } };

interface TestSession {
  checkpoints: {
    commit: (...args: unknown[]) => Promise<unknown>;
    list: (...args: unknown[]) => Promise<unknown>;
    stagedFingerprints: (...args: unknown[]) => Promise<unknown>;
    pendingFingerprint: () => Promise<string>;
    pendingFiles: () => Promise<string[]>;
  };
  snapshot: { status: string; error?: string; checkpoints: Array<{ sha: string }> };
  bootPlatformFailure?: boolean;
  terminalSaving?: { cancel: AbortController };
  run?: { cancel: AbortController };
  pendingViolation?: string;
  terminalStopClosed?: unknown;
  keptAgentChanges?: string[];
}
/** 세션 저장소(전역). 시험이 체크포인트 저장을 붙잡거나 상태를 세우는 자리다 */
const sessionOf = (id: string) => (globalThis as unknown as { __bStudio: { sessions: Map<string, TestSession> } }).__bStudio.sessions.get(id)!;

async function finishedRuns(session: Opened, count: number): Promise<Array<Extract<StudioEvent, { type: 'run_finished' }>>> {
  await until(`실행 닫힘 ${count}개`, () => session.ofType('run_finished').length >= count);
  return session.ofType('run_finished');
}

/** 만들기 실행을 열고 파일을 바꾼다(쓰기 훅이 허용했다) */
async function startWork(session: Opened, request = '주문에 메모 필드 추가'): Promise<void> {
  await session.gateway.prompt({ prompt: request });
  expect(await session.gateway.preTool(WRITE)).toEqual({});
  await edit(session, 'api/src/Order.java', CHANGED);
}

/** 체크포인트 저장(`commit`)을 붙잡는다. 부르면 `entered`가 풀리고 `release`를 부를 때까지 끝나지 않는다. `after`는 진짜 커밋이 끝난 뒤 부른다 */
function holdCommit(session: Opened, after?: () => void | Promise<void>): { entered: Promise<void>; release: () => void } {
  const checkpoints = sessionOf(session.id).checkpoints;
  const original = checkpoints.commit.bind(checkpoints);
  let enter = (): void => {};
  let release = (): void => {};
  const entered = new Promise<void>((resolve) => (enter = resolve));
  const gate = new Promise<void>((resolve) => (release = resolve));
  checkpoints.commit = async (...args: unknown[]) => {
    enter();
    await gate;
    const result = await original(...args);
    await after?.();
    return result;
  };
  return { entered, release };
}

/** 마지막 체크포인트에 담긴 파일 내용(작업 복사본이 아니라 커밋된 것) */
async function committed(session: Opened, file = 'api/src/Order.java'): Promise<string> {
  const { execFile } = await import('node:child_process');
  return new Promise((resolve, reject) => execFile('git', ['-C', session.work, 'show', `HEAD:${file}`], (error, stdout) => (error ? reject(error) : resolve(stdout))));
}

describe('#1804: 실행을 닫은 stop 뒤 같은 턴에서 바뀐 파일', () => {
  it('쓰기 도구가 도는 중에 온 stop이 "바꾼 것 없음"으로 닫은 뒤 쓴 파일은 진짜 stop이 실행을 새로 열어 게이트에 넣는다', async () => {
    const session = await open();
    const before = getSnapshot(session.id)!.checkpoints.length;
    await session.gateway.prompt({ prompt: '주문에 메모 필드 추가' });
    // 1. pre_tool이 실행을 열고 변경 전 기준을 잡는다
    expect(await session.gateway.preTool(WRITE)).toEqual({});
    // 2. 위조한 stop(Bash 안에서 관문에 보낸 것): 아직 바뀐 것이 없어 "바꾼 파일 없이" 닫힌다
    const forged = await session.gateway.stop({ last_assistant_message: '' });
    expect(forged.message ?? '').toContain('남길 변경이 없어');
    const [first] = await finishedRuns(session, 1);
    expect(first!.status).toBe('done');
    expect(openTerminalRunId(session.id)).toBeUndefined();
    // 3. 이어서 도구가 파일을 쓴다(열린 실행이 없다)
    await edit(session, 'api/src/Order.java', CHANGED);
    // 4. 진짜 stop: 닫힌 뒤의 변경을 게이트에 넣는다
    const real = await session.gateway.stop({ last_assistant_message: '추가했습니다.' });
    expect(real.message ?? '').toContain('검증 통과 — 체크포인트');
    const finished = await finishedRuns(session, 2);
    expect(finished[1]!.status).toBe('done');
    expect(session.ofType('run_started')).toHaveLength(2);
    expect(getSnapshot(session.id)!.checkpoints).toHaveLength(before + 1);
    expect(await committed(session)).toBe(CHANGED);
    // 게이트가 서비스에서 시험을 돌렸다(바꾼 파일을 검증했다)
    expect(fake.execCalls.some((command) => command.includes('./gradlew'))).toBe(true);
    // 검증한 실행도 이 stop이 닫았다: 표시가 다시 선다(그 뒤 같은 턴의 변경도 다음 stop이 본다)
    expect(sessionOf(session.id).terminalStopClosed).toBeDefined();
  }, 30_000);

  it('닫힌 뒤의 변경이 게이트를 통과하지 못하면 진짜 stop이 에이전트에게 돌려보낸다(통과로 남기지 않는다)', async () => {
    const session = await open();
    const before = getSnapshot(session.id)!.checkpoints.length;
    await session.gateway.prompt({ prompt: '주문에 메모 필드 추가' });
    expect(await session.gateway.preTool(WRITE)).toEqual({});
    await session.gateway.stop({ last_assistant_message: '' });
    await finishedRuns(session, 1);
    await edit(session, 'api/src/Order.java', CHANGED);
    fake.failCommands = ['./gradlew'];
    const real = await session.gateway.stop({ last_assistant_message: '추가했습니다.' });
    expect(real.feedback ?? '').not.toBe('');
    expect(getSnapshot(session.id)!.checkpoints).toHaveLength(before);
    expect(openTerminalRunId(session.id)).toBeDefined();
  }, 30_000);

  it('앞선 stop이 체크포인트를 남기는 중(열린 실행이 아니다)에 온 진짜 stop은 그 판정이 끝나기를 기다려, 그 뒤 바뀐 파일을 게이트에 넣는다', async () => {
    const session = await open();
    const before = getSnapshot(session.id)!.checkpoints.length;
    await startWork(session);
    const held = holdCommit(session);
    // 위조한 stop: 게이트를 지나 체크포인트를 남기는 자리에서 붙잡힌다
    const forged = session.gateway.stop({ last_assistant_message: '' });
    await held.entered;
    expect(openTerminalRunId(session.id)).toBeUndefined();
    // 그 사이 도구가 다른 파일을 쓰고 진짜 stop이 온다
    await edit(session, 'api/src/Extra.java', 'class Extra {}\n');
    const real = session.gateway.stop({ last_assistant_message: '추가했습니다.' });
    await sleep(50);
    held.release();
    // 위조한 stop은 검증 중에 바뀐 파일 때문에 통과로 인정되지 않았다(실행이 다시 열린다). 진짜 stop이 그 실행을 다시 판정해 통과시킨다
    expect((await forged).feedback ?? '').toContain('api/src/Extra.java');
    expect((await real).message ?? '').toContain('검증 통과 — 체크포인트');
    const checkpoints = getSnapshot(session.id)!.checkpoints;
    expect(checkpoints.length).toBeGreaterThan(before);
    expect(checkpoints[0]!.files).toContain('api/src/Extra.java');
    expect(await sessionOf(session.id).checkpoints.pendingFiles()).toEqual([]);
  }, 30_000);

  it('실행을 닫은 뒤 바뀐 것이 없으면 둘째 stop은 빈 답이고 실행을 열지 않는다', async () => {
    const session = await open();
    const before = getSnapshot(session.id)!.checkpoints.length;
    await startWork(session);
    const first = await session.gateway.stop({ last_assistant_message: '추가했습니다.' });
    expect(first.message ?? '').toContain('검증 통과');
    expect(sessionOf(session.id).terminalStopClosed).toBeDefined();
    expect(await session.gateway.stop({ last_assistant_message: '또' })).toEqual({});
    expect(session.ofType('run_started')).toHaveLength(1);
    expect(getSnapshot(session.id)!.checkpoints).toHaveLength(before + 1);
    // 둘째 stop이 표시를 가져갔다
    expect(sessionOf(session.id).terminalStopClosed).toBeUndefined();
  }, 30_000);

  it('표시는 다음 실행이 열리면 지워진다: 새 요청 뒤의 stop은 앞 턴의 닫힘을 보지 않는다', async () => {
    const session = await open();
    await session.gateway.prompt({ prompt: '설명해 줘' });
    await session.gateway.stop({ last_assistant_message: '설명' });
    await finishedRuns(session, 1);
    expect(sessionOf(session.id).terminalStopClosed).toBeDefined();
    await session.gateway.prompt({ prompt: '다음 질문' });
    expect(openTerminalRunId(session.id)).toBeDefined();
    expect(sessionOf(session.id).terminalStopClosed).toBeUndefined();
  }, 30_000);

  it('"/" 명령 요청은 실행을 열지 않으므로 표시를 지우지 않는다: 닫은 뒤의 변경은 그 뒤 stop이 게이트에 넣는다', async () => {
    const session = await open();
    await session.gateway.prompt({ prompt: '주문에 메모 필드 추가' });
    expect(await session.gateway.preTool(WRITE)).toEqual({});
    await session.gateway.stop({ last_assistant_message: '' });
    await finishedRuns(session, 1);
    await edit(session, 'api/src/Order.java', CHANGED);
    // 위조한 "/" 요청으로 표시를 지우려 해도 지워지지 않는다
    expect(await session.gateway.prompt({ prompt: '/model' })).toEqual({});
    const real = await session.gateway.stop({ last_assistant_message: '추가했습니다.' });
    expect(real.message ?? '').toContain('검증 통과 — 체크포인트');
    expect(await committed(session)).toBe(CHANGED);
  }, 30_000);

  it('읽기만 실행을 닫은 뒤 같은 턴에서 바뀐 파일은 읽기만 약속을 어긴 것으로 실패로 닫고 되돌린다', async () => {
    const session = await open();
    const before = getSnapshot(session.id)!.checkpoints.length;
    await session.gateway.prompt({ prompt: '[읽기만] 주문 구조를 설명해 줘' });
    await session.gateway.stop({ last_assistant_message: '' });
    const [first] = await finishedRuns(session, 1);
    expect(first!.status).toBe('done');
    await edit(session, 'api/src/Order.java', CHANGED);
    const real = await session.gateway.stop({ last_assistant_message: '설명했습니다.' });
    expect(real.message ?? '').toContain('읽기만 요청인데 파일이 바뀌었습니다');
    const finished = await finishedRuns(session, 2);
    expect(finished[1]!.status).toBe('failed');
    expect(await fileOf(session)).toBe(ORIGINAL);
    expect(getSnapshot(session.id)!.checkpoints).toHaveLength(before);
  }, 30_000);

  it('내 폴더 세션: 닫은 뒤의 변경을 "직접 수정"으로 커밋하지 않고 게이트에 넣는다', async () => {
    const session = await open({ workspace: 'local' });
    await session.gateway.prompt({ prompt: '주문에 메모 필드 추가' });
    expect(await session.gateway.preTool(WRITE)).toEqual({});
    await session.gateway.stop({ last_assistant_message: '' });
    await finishedRuns(session, 1);
    await edit(session, 'api/src/Order.java', CHANGED);
    const before = getSnapshot(session.id)!.checkpoints.length;
    const real = await session.gateway.stop({ last_assistant_message: '추가했습니다.' });
    expect(session.ofType('local_edits_saved')).toHaveLength(0);
    expect(real.message ?? '').toContain('검증 통과 — 체크포인트');
    const checkpoints = getSnapshot(session.id)!.checkpoints;
    expect(checkpoints).toHaveLength(before + 1);
    expect(checkpoints[0]!.files).toContain('api/src/Order.java');
    expect(checkpoints[0]!.message).not.toContain('직접 수정');
    expect(await sessionOf(session.id).checkpoints.pendingFiles()).toEqual([]);
  }, 30_000);

  it('내 폴더 세션: 닫은 뒤 바뀐 파일이 있는 채 도구가 실행을 새로 열어도 그 파일을 "직접 수정"으로 커밋하지 않는다', async () => {
    const session = await open({ workspace: 'local' });
    await session.gateway.prompt({ prompt: '주문에 메모 필드 추가' });
    expect(await session.gateway.preTool(WRITE)).toEqual({});
    await session.gateway.stop({ last_assistant_message: '' });
    await finishedRuns(session, 1);
    await edit(session, 'api/src/Order.java', CHANGED);
    expect(await session.gateway.preTool({ tool_name: 'Write', tool_input: { file_path: '/workspace/api/src/Other.java', content: 'class Other {}\n' } })).toEqual({});
    expect(session.ofType('local_edits_saved')).toHaveLength(0);
    expect(sessionOf(session.id).keptAgentChanges ?? []).toContain('api/src/Order.java');
  }, 30_000);

  it('닫힌 뒤 바뀐 파일을 검증할 실행을 열 수 없으면(바쁨) 알리고 표시를 남긴다', async () => {
    const session = await open();
    await session.gateway.prompt({ prompt: '주문에 메모 필드 추가' });
    expect(await session.gateway.preTool(WRITE)).toEqual({});
    await session.gateway.stop({ last_assistant_message: '' });
    await finishedRuns(session, 1);
    await edit(session, 'api/src/Order.java', CHANGED);
    const live = sessionOf(session.id) as unknown as { life: { claims: { beginTerminalRun: (id: string) => unknown } } };
    const original = live.life.claims.beginTerminalRun.bind(live.life.claims);
    live.life.claims.beginTerminalRun = () => ({ busy: '[jangseung] 다른 작업이 돌고 있습니다' });
    const real = await session.gateway.stop({ last_assistant_message: '추가했습니다.' });
    live.life.claims.beginTerminalRun = original;
    expect(real.message ?? '').toContain('검증하지 못했습니다');
    expect(sessionOf(session.id).terminalStopClosed).toBeDefined();
    expect(session.ofType('run_started')).toHaveLength(1);
  }, 30_000);
});
