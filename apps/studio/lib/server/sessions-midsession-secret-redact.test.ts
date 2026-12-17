import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import type { Sandbox } from '@jangseung/sandbox';
import type { StudioEvent } from '@/lib/studio-events';
import { afterAll, beforeEach, describe, expect, it, vi } from 'vitest';

const execFileAsync = promisify(execFile);

/**
 * 이슈 #1879(2번): 게이트의 시크릿 누출 검사와 출력 가림은 **샌드박스를 만들 때 선언한 시크릿**의 값만 알았다. 세션 중에 studio.yaml에
 * 새로 선언한 시크릿의 값은 체크포인트에는 들어가지 않지만(#1862) 게이트를 지나고, 화면(활동 기록·코드 탭 diff)과 세션 기록에 그대로 남았다.
 * 진짜로 하는 것: 파일 시스템의 git 저장소·체크포인트·게이트·되돌리기·시크릿 찾기(Rust). 가짜로 바꾸는 것: 샌드박스(Docker)·세션 터미널·findProject.
 * 가짜 샌드박스는 진짜(`LocalDockerSandbox`)와 같게 만들 때 받은 값으로 가리고 찾으며, `addSecrets`로 받은 값을 더한다.
 * 시크릿 값은 지어낸 값이다. 실제 Docker·모델·GitHub를 부르지 않는다.
 */
const fake = vi.hoisted(() => ({ root: '', held: [] as string[][] }));

vi.mock('@jangseung/sandbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/sandbox')>();
  const sandboxWith = (secrets: Record<string, string>): Sandbox => {
    let known: Record<string, string> = { ...secrets };
    let redactor = new actual.Redactor(known);
    return {
      id: 'studio-midsession-secret-redact-fake',
      name: 'fake',
      async start() {
        return [];
      },
      async restart(service: string) {
        return { service, containerPort: 8080, url: 'http://127.0.0.1:1' };
      },
      async sync() {
        return { elapsedMs: 0, checks: 1 };
      },
      async endpoint(service: string) {
        return { service, containerPort: 8080, url: 'http://127.0.0.1:1' };
      },
      async state() {
        return 'running';
      },
      async stats() {
        return [];
      },
      async *logs() {},
      async exec() {
        return { exitCode: 0, stdout: '', stderr: '' };
      },
      async execToFile() {
        return { exitCode: 0, stdout: '', stderr: '' };
      },
      async execFromFile() {
        return { exitCode: 0, stdout: '', stderr: '' };
      },
      redact: (text: string) => redactor.redact(text),
      findSecrets: (text: string) => redactor.find(text),
      addSecrets: (added: Record<string, string>) => {
        known = { ...added, ...known };
        redactor = new actual.Redactor(known);
      },
      async callExternal() {
        return { decision: 'deny' as const, status: 404, body: '', masked: 0 };
      },
      async destroy() {},
    } as unknown as Sandbox;
  };
  return {
    ...actual,
    providerFromEnv: () => ({
      name: 'fake',
      isolation: undefined,
      create: async (_project: unknown, { secrets = {} }: { secrets?: Record<string, string> } = {}) => {
        fake.held.push(Object.keys(secrets));
        return sandboxWith(secrets);
      },
    }),
  };
});

vi.mock('./projects', () => ({
  findProject: async () => (await import('@jangseung/spec')).loadProject(fake.root),
}));

vi.mock('./session-terminal', async () => (await import('./test-support/session-terminal-stub')).sessionTerminalStub());

import { GATE_SECRETS_UNKNOWN, SECRETS_UNREDACTED_NOTICE } from './checkpoint-secrets';
import { createSession, getSnapshot, liveChanges, sessionTerminalActivityLog, stopSession, subscribe } from './sessions';
import { failTerminalTurn, openTerminalRunWithFiles, stopTerminalTurn } from './test-support/terminal-run';

/** 지어낸 시크릿 값(8자 이상) */
const SECRET_VALUE = 'pk_test_fake_1879_zxcvbn';
const SECOND_VALUE = 'pk_test_fake_1879_second_qwer';
/** 낱말 경계로 자르는 곳에서도 쪼개지는 값(`-`가 낱말을 끊는다) */
const CUT_VALUE = 'pk-test-fake-1879-cut-asdfgh';

let root: string;
const saved = {
  mode: process.env.JANGSEUNG_MODE,
  auth: process.env.JANGSEUNG_AUTH,
  experimental: process.env.JANGSEUNG_EXPERIMENTAL,
  sessions: process.env.JANGSEUNG_SESSIONS_DIR,
  projectsState: process.env.JANGSEUNG_PROJECTS_STATE_DIR,
  secret: process.env.JANGSEUNG_SECRET_PAYMENT_KEY,
  other: process.env.JANGSEUNG_SECRET_OTHER_KEY,
  second: process.env.JANGSEUNG_SECRET_SECOND_KEY,
  cut: process.env.JANGSEUNG_SECRET_CUT_KEY,
  file: process.env.JANGSEUNG_SECRETS_FILE,
};

function studioYaml(secrets: string[] = []): string {
  const declared = secrets.length > 0 ? `secrets:\n${secrets.map((name) => `  ${name}: { services: [api] }\n`).join('')}` : '';
  return `version: 1
name: midredact
services:
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi }
${declared}workflow:
  required: [plan, implement, run, contract_check, checkpoint]
review:
  auto: false
`;
}

async function git(cwd: string, ...args: string[]): Promise<string> {
  const { stdout } = await execFileAsync('git', ['-C', cwd, '-c', 'user.name=test', '-c', 'user.email=test@example.com', ...args]);
  return stdout.trim();
}

async function setupRepo(secrets: string[] = []): Promise<string> {
  const source = path.join(root, 'project');
  await execFileAsync('git', ['init', '-q', '-b', 'main', source]);
  await mkdir(path.join(source, 'api/src'), { recursive: true });
  await writeFile(path.join(source, 'api/src/Order.java'), 'class Order {}\n');
  await writeFile(path.join(source, 'studio.yaml'), studioYaml(secrets));
  await writeFile(path.join(source, 'compose.yaml'), 'services:\n  api: { build: ./api }\n');
  await git(source, 'add', '-A');
  await git(source, 'commit', '-q', '-m', 'init');
  fake.root = source;
  return source;
}

beforeEach(async () => {
  fake.held = [];
  root = await mkdtemp(path.join(tmpdir(), 'b-studio-midsession-secret-redact-'));
  process.env.JANGSEUNG_MODE = 'api';
  process.env.JANGSEUNG_AUTH = 'none';
  process.env.JANGSEUNG_EXPERIMENTAL = '1';
  process.env.JANGSEUNG_SESSIONS_DIR = path.join(root, 'sessions');
  process.env.JANGSEUNG_PROJECTS_STATE_DIR = path.join(root, 'projects-state');
  // 서버는 값을 갖고 있다. 세션을 만들 때의 studio.yaml이 선언하지 않았을 뿐이다
  process.env.JANGSEUNG_SECRET_PAYMENT_KEY = SECRET_VALUE;
  process.env.JANGSEUNG_SECRET_SECOND_KEY = SECOND_VALUE;
  process.env.JANGSEUNG_SECRET_CUT_KEY = CUT_VALUE;
  delete process.env.JANGSEUNG_SECRET_OTHER_KEY;
  delete process.env.JANGSEUNG_SECRETS_FILE;
  Object.assign(process.env, {
    GIT_AUTHOR_NAME: 'verify',
    GIT_AUTHOR_EMAIL: 'verify@example.com',
    GIT_COMMITTER_NAME: 'verify',
    GIT_COMMITTER_EMAIL: 'verify@example.com',
    JANGSEUNG_GIT_AUTHOR_NAME: 'verify',
    JANGSEUNG_GIT_AUTHOR_EMAIL: 'verify@example.com',
  });
});

afterAll(() => {
  for (const [key, value] of [
    ['JANGSEUNG_MODE', saved.mode],
    ['JANGSEUNG_AUTH', saved.auth],
    ['JANGSEUNG_EXPERIMENTAL', saved.experimental],
    ['JANGSEUNG_SESSIONS_DIR', saved.sessions],
    ['JANGSEUNG_PROJECTS_STATE_DIR', saved.projectsState],
    ['JANGSEUNG_SECRET_PAYMENT_KEY', saved.secret],
    ['JANGSEUNG_SECRET_OTHER_KEY', saved.other],
    ['JANGSEUNG_SECRET_SECOND_KEY', saved.second],
    ['JANGSEUNG_SECRET_CUT_KEY', saved.cut],
    ['JANGSEUNG_SECRETS_FILE', saved.file],
  ] as const) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
});

async function waitForSettled(id: string, timeoutMs = 10_000): Promise<string> {
  const started = Date.now();
  for (;;) {
    const status = getSnapshot(id)?.status ?? 'missing';
    if (status === 'ready' || status === 'failed' || status === 'stopped') return status;
    if (Date.now() - started > timeoutMs) throw new Error(`세션이 준비되지 않았습니다 (${status})`);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

async function waitFor<T>(predicate: () => T | undefined, timeoutMs = 10_000): Promise<T> {
  const started = Date.now();
  for (;;) {
    const value = predicate();
    if (value !== undefined) return value;
    if (Date.now() - started > timeoutMs) throw new Error('기대한 상태가 되지 않았습니다');
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

async function startCopySession(secrets: string[] = []): Promise<{ id: string; workDir: string }> {
  await setupRepo(secrets);
  const id = (await createSession('midredact', 'kim', 'copy')).id;
  expect(await waitForSettled(id)).toBe('ready');
  return { id, workDir: getSnapshot(id)!.workDir };
}

/** 세션 기록 파일(디스크)의 모든 글 */
async function persistedText(id: string): Promise<string> {
  const dir = path.join(root, 'sessions');
  const { stdout } = await execFileAsync('grep', ['-rl', id, dir]).catch(() => ({ stdout: '' }));
  const files = stdout.split('\n').filter(Boolean);
  return (await Promise.all(files.map((file) => readFile(file, 'utf8').catch(() => '')))).join('\n');
}

describe('되돌림 이벤트의 패치도 가린다(#1879)', () => {
  it('되돌림 패치: 만들 때 쥔 시크릿의 값도 되돌림 이벤트의 패치에 남지 않는다(가림은 자르기 전에)', async () => {
    const { id } = await startCopySession(['PAYMENT_KEY']);
    const events: StudioEvent[] = [];
    const unsubscribe = subscribe(id, (event) => events.push(event));
    const run = await openTerminalRunWithFiles(id, '결제', { 'api/src/Order.java': `class Order { String key = "${SECRET_VALUE}"; }\n` });
    await failTerminalTurn(run);
    await waitFor(() => events.find((event) => event.type === 'run_finished'));
    const reverted = events.find((event) => event.type === 'reverted');
    expect(reverted).toBeDefined();
    expect(JSON.stringify(reverted)).toContain('Order.java');
    expect(JSON.stringify(reverted)).not.toContain(SECRET_VALUE);
    unsubscribe();
    await stopSession(id).catch(() => {});
  }, 30_000);
});

describe('세션 중에 새로 선언한 시크릿도 게이트의 누출 검사와 출력 가림에 든다(#1879)', () => {
  it('게이트: 같은 요청이 studio.yaml에 시크릿을 선언하고 코드에 그 값을 적으면 게이트의 누출 검사가 돌려보낸다(값은 어느 출구에도 없다)', async () => {
    const { id, workDir } = await startCopySession();
    expect(fake.held).toEqual([[]]);
    const events: StudioEvent[] = [];
    const unsubscribe = subscribe(id, (event) => events.push(event));
    const run = await openTerminalRunWithFiles(id, '결제 키를 넣는다', {
      'studio.yaml': studioYaml(['PAYMENT_KEY']),
      'api/src/Order.java': `class Order { String key = "${SECRET_VALUE}"; }\n`,
    });
    const before = getSnapshot(id)!.checkpoints.length;
    const answer = await stopTerminalTurn(run);
    // 게이트 피드백(누출 검사)으로 돌려보낸다. 체크포인트 쪽의 거절("체크포인트를 남기지 않았습니다")까지 가지 않는다
    expect(JSON.stringify(answer)).toContain('시크릿 값이 파일에 들어갔습니다');
    expect(JSON.stringify(answer)).toContain('PAYMENT_KEY');
    expect(JSON.stringify(answer)).not.toContain(SECRET_VALUE);
    expect(getSnapshot(id)!.checkpoints.length).toBe(before);
    // 실행을 실패로 닫으면 되돌린다. 되돌림 이벤트(패치)·세션 기록 어디에도 값이 없다
    await failTerminalTurn(run);
    await waitFor(() => events.find((event) => event.type === 'run_finished'));
    expect(events.some((event) => event.type === 'reverted')).toBe(true);
    expect(JSON.stringify(events)).not.toContain(SECRET_VALUE);
    expect(await persistedText(id)).not.toContain(SECRET_VALUE);
    expect(await git(workDir, 'log', '--all', '-p', '--no-color')).not.toContain(SECRET_VALUE);
    unsubscribe();
    await stopSession(id).catch(() => {});
  }, 40_000);

  it('활동 기록: studio.yaml에 새로 선언한 뒤의 도구 입력·출력에서 값을 가린다', async () => {
    const { id } = await startCopySession();
    const run = await openTerminalRunWithFiles(id, '결제 키 확인', { 'studio.yaml': studioYaml(['PAYMENT_KEY']) });
    await run.gateway.preTool({ tool_name: 'Bash', tool_use_id: 'b1', tool_input: { command: `grep -r ${SECRET_VALUE} api` } });
    await run.gateway.activity!({ hook_event_name: 'PostToolUse', tool_name: 'Bash', tool_use_id: 'b1', tool_response: { stdout: `api/src/Order.java: ${SECRET_VALUE}` } });
    // 같은 도구가 studio.yaml에 선언을 쓰고 그 출력에 값이 나온다(쓰기 직전에는 아직 선언이 없었다)
    await run.gateway.preTool({ tool_name: 'Bash', tool_use_id: 'b2', tool_input: { command: 'sh ./declare-more.sh' } });
    await writeFile(path.join(run.work, 'studio.yaml'), studioYaml(['PAYMENT_KEY', 'SECOND_KEY']));
    await run.gateway.activity!({ hook_event_name: 'PostToolUse', tool_name: 'Bash', tool_use_id: 'b2', tool_response: { stdout: `second ${SECOND_VALUE}` } });
    const log = JSON.stringify(sessionTerminalActivityLog(id));
    expect(log).toContain('b1');
    expect(log).toContain('b2');
    expect(log).not.toContain(SECRET_VALUE);
    expect(log).not.toContain(SECOND_VALUE);
    await failTerminalTurn(run);
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('코드 탭 diff: 작업 복사본에 새로 선언한 시크릿의 값이 든 파일의 지금 변경에서 값을 가린다', async () => {
    const { id, workDir } = await startCopySession();
    await writeFile(path.join(workDir, 'studio.yaml'), studioYaml(['PAYMENT_KEY']));
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    await writeFile(path.join(workDir, 'api/src/Order.java'), `class Order { String key = "${SECRET_VALUE}"; }\n`);
    const changes = JSON.stringify(await liveChanges(id));
    expect(changes).toContain('docs/notes.md');
    expect(changes).toContain('api/src/Order.java');
    expect(changes).not.toContain(SECRET_VALUE);
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('도구 호출 이벤트: 값이 자르는 경계에 걸쳐도 자르기 전에 가려 앞부분이 남지 않는다', async () => {
    const { id } = await startCopySession();
    const events: StudioEvent[] = [];
    const unsubscribe = subscribe(id, (event) => events.push(event));
    const run = await openTerminalRunWithFiles(id, '긴 문서', { 'studio.yaml': studioYaml(['CUT_KEY']) });
    for (let at = 1960; at <= 2010; at += 2) {
      await run.gateway.preTool({ tool_name: 'Write', tool_use_id: `w${at}`, tool_input: { file_path: '/workspace/docs/long.md', content: `${'x'.repeat(at)} ${CUT_VALUE} ${'y '.repeat(1500)}` } });
    }
    const calls = events.filter((event) => event.type === 'agent' && (event as { event: { type: string } }).event.type === 'tool_call');
    expect(calls.length).toBeGreaterThanOrEqual(26);
    // 값의 앞 조각(`pk-test`)도 남지 않는다
    expect(JSON.stringify(calls)).not.toContain(CUT_VALUE.slice(0, 7));
    unsubscribe();
    await failTerminalTurn(run);
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('일부만 구할 수 있으면: 값을 구하지 못한 선언이 있어도 구한 값은 가린다', async () => {
    const { id, workDir } = await startCopySession();
    await writeFile(path.join(workDir, 'studio.yaml'), studioYaml(['PAYMENT_KEY', 'OTHER_KEY']));
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    const changes = JSON.stringify(await liveChanges(id));
    expect(changes).toContain('docs/notes.md');
    expect(changes).not.toContain(SECRET_VALUE);
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('모른다: 값을 구할 수 없는 새 선언이 있으면 게이트가 바뀐 파일을 통과시키지 않고, 가리지 못할 수 있다고 한 번 알린다', async () => {
    const { id } = await startCopySession();
    const events: StudioEvent[] = [];
    const unsubscribe = subscribe(id, (event) => events.push(event));
    const run = await openTerminalRunWithFiles(id, '다른 키', {
      'studio.yaml': studioYaml(['OTHER_KEY']),
      'api/src/Order.java': 'class Order { String memo; }\n',
    });
    const before = getSnapshot(id)!.checkpoints.length;
    const answer = JSON.stringify(await stopTerminalTurn(run));
    expect(answer).toContain(GATE_SECRETS_UNKNOWN);
    expect(answer).not.toContain(root);
    expect(getSnapshot(id)!.checkpoints.length).toBe(before);
    const notices = events.filter((event): event is Extract<StudioEvent, { type: 'notice' }> => event.type === 'notice' && event.text === SECRETS_UNREDACTED_NOTICE);
    expect(notices).toHaveLength(1);
    expect(notices[0]!.text).not.toContain(root);
    unsubscribe();
    await failTerminalTurn(run).catch(() => {});
    await stopSession(id).catch(() => {});
  }, 40_000);
});
