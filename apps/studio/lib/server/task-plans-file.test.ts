import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, readdir, readFile, rename, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import type { Sandbox } from '@jangseung/sandbox';
import type { LoadedProject } from '@jangseung/spec';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { TaskPlanTaskView, TaskPlanView } from '../task-plan-types';

const execFileAsync = promisify(execFile);

/**
 * 저장소의 명세 파일을 처음부터 끝까지 돌린다(#2047). 진짜로 도는 것: 명세 읽기, 계획 실행기, 세션, git 작업 복사본, 체크포인트, 턴 끝 판정, 통합.
 * 가짜는 둘이다: 샌드박스(완료 명령은 작업 복사본에서 실제로 돌린다)와 터미널 안의 CLI(붙여 넣은 글을 받아 `fake.agent`대로 파일을 쓰고 끝났다고 말한다)
 */
const fake = vi.hoisted(() => ({
  root: '',
  /** 작업 id와 몇 번째 차례인지를 받아 작업 폴더에서 일한다. false를 돌려주면 그 차례에 끝났다고 말하지 않고 붙잡혀 있다 */
  agent: (async () => {}) as (task: string, turn: number, work: string) => Promise<void | false>,
  /** 에이전트가 불린 기록. 확인된 작업이 다시 돌지 않는지 본다 */
  turns: [] as string[],
  requests: {} as Record<string, string>,
  sessions: 0,
  /** 터미널 안의 CLI가 시작 창(폴더 신뢰 등)에서 멈춰 있는가. 세션 id면 그 세션만 */
  startScreen: false as boolean | string,
  /** createSession에 넘어간 백엔드와 모델 */
  options: [] as Array<{ backend?: string; modelId?: string }>,
}));

vi.mock('@jangseung/sandbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/sandbox')>();
  const create = async (project: LoadedProject): Promise<Sandbox> => {
    const endpoint = (service: string) => ({ service, containerPort: 3000, url: 'http://127.0.0.1:1' });
    return {
      id: `studio-planfile-${(fake.sessions += 1)}`,
      name: 'fake',
      start: async () => [],
      restart: async (service: string) => endpoint(service),
      sync: async () => ({ elapsedMs: 0, checks: 1 }),
      endpoint: async (service: string) => endpoint(service),
      state: async () => 'running',
      stats: async () => [],
      async *logs() {},
      async exec(_service: string, command: string[]) {
        // 게이트가 스스로 부르는 명령(보고서 자리, 변경 전 기준)은 답만 한다
        if (command[2]?.includes('b-studio')) return { exitCode: 0, stdout: '', stderr: '' };
        try {
          const { stdout, stderr } = await execFileAsync(command[0]!, command.slice(1), { cwd: project.root });
          return { exitCode: 0, stdout, stderr };
        } catch (error) {
          return { exitCode: 1, stdout: '', stderr: String((error as { stderr?: string }).stderr ?? error) };
        }
      },
      execToFile: async () => ({ exitCode: 0, stdout: '', stderr: '' }),
      execFromFile: async () => ({ exitCode: 0, stdout: '', stderr: '' }),
      redact: (text: string) => text,
      findSecrets: () => [],
      destroy: async () => {},
    } as unknown as Sandbox;
  };
  return { ...actual, providerFromEnv: () => ({ name: 'fake', isolation: undefined, create }) };
});

vi.mock('./projects', () => ({ findProject: async () => (await import('@jangseung/spec')).loadProject(fake.root) }));
vi.mock('@jangseung/agent', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@jangseung/agent')>()),
  preflightClaudeCode: async () => ({ ok: true as const }),
  preflightCodex: async () => ({ ok: true as const }),
}));
vi.mock('./session-terminal', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./session-terminal')>()),
  sessionTerminalMode: () => 'host',
  isTerminalRunnableBackend: (backend: string) => backend === 'claude-code' || backend === 'codex',
  disposeSessionTerminal: async () => {},
  interruptSessionTerminal: () => {},
  noteSessionTerminalCli: () => {},
  warnSessionTerminal: () => {},
  terminalPause: () => undefined,
}));
vi.mock('./sessions', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./sessions')>();
  return {
    ...actual,
    createSession: async (...args: Parameters<typeof actual.createSession>) => {
      fake.options.push({ backend: args[3]?.backend, modelId: args[3]?.modelId });
      return actual.createSession(...args);
    },
  };
});
vi.mock('./terminal-lane', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./terminal-lane')>();
  const { getSnapshot, terminalGatewayHandlersForTest } = await import('./sessions');
  /** 터미널 안의 CLI: 붙여 넣은 글을 받아 일하고, 끝났다고 말하고, 돌려받으면 다시 한다 */
  const cli = async (sessionId: string, pasted: string): Promise<void> => {
    const gateway = terminalGatewayHandlersForTest(sessionId);
    const task = /^\[명세 [^/]+\/([^\]]+)\]/.exec(pasted)?.[1] ?? '?';
    fake.requests[task] = pasted;
    await gateway.prompt({ prompt: pasted });
    for (let turn = 1; turn <= 20; turn++) {
      fake.turns.push(`${task}#${turn}`);
      if ((await fake.agent(task, turn, getSnapshot(sessionId)!.workDir)) === false) return;
      const answer = await gateway.stop({ last_assistant_message: '다 했습니다.' });
      if (answer.feedback === undefined) return;
    }
  };
  const stuck = (sessionId: string): boolean => fake.startScreen === true || fake.startScreen === sessionId;
  const driver = {
    open: async () => {},
    cliAlive: (id: string) => !stuck(id),
    write: (sessionId: string, data: string) => {
      const pasted = /^\x1b\[200~([\s\S]*)\x1b\[201~$/.exec(data)?.[1];
      if (pasted !== undefined) setTimeout(() => void cli(sessionId, pasted), 0);
    },
  };
  return {
    ...actual,
    terminalLaneDriver: driver,
    runTerminalTask: (sessionId: string, request: string, options: Parameters<typeof actual.runTerminalTask>[2]) => actual.runTerminalTask(sessionId, request, options, { driver, usageGraceMs: 0, pollMs: 5, atStartScreen: stuck }),
  };
});

let root = '';
let plans: typeof import('./task-plans');

// 환경 변수는 되돌리지 않는다. 계획이 도는 중에 시험이 실패하면 레인은 뒤에서 계속 돌며 계획과 세션을 적는데, 그 자리는 쓸 때의 환경 변수로 정해진다.
// 되돌려 두면 사용자의 ~/.cache/jangseung에 쓴다. 시험 파일마다 프로세스가 따로라 다른 파일에는 닿지 않는다
beforeEach(async () => {
  root = await mkdtemp(path.join(tmpdir(), 'plan-file-run-'));
  Object.assign(process.env, {
    HOME: path.join(root, 'home'),
    JANGSEUNG_MODE: 'claude-code',
    JANGSEUNG_BACKENDS: 'claude-code,codex',
    JANGSEUNG_AUTH: 'none',
    JANGSEUNG_EXPERIMENTAL: '1',
    JANGSEUNG_SESSIONS_DIR: path.join(root, 'sessions'),
    JANGSEUNG_TASK_PLANS_DIR: path.join(root, 'plans'),
    JANGSEUNG_USAGE_DIR: path.join(root, 'usage'),
    JANGSEUNG_CLAUDE_CONFIG_DIR: path.join(root, 'claude'),
    GIT_AUTHOR_NAME: 'verify',
    GIT_AUTHOR_EMAIL: 'verify@example.com',
    GIT_COMMITTER_NAME: 'verify',
    GIT_COMMITTER_EMAIL: 'verify@example.com',
  });
  fake.root = path.join(root, 'project');
  fake.agent = async () => {};
  fake.turns = [];
  fake.requests = {};
  fake.sessions = 0;
  fake.startScreen = false;
  fake.options = [];
  await file('studio.yaml', `version: 1
name: demo
services:
  app: { source: managed, template: nextjs, path: app, port: 3000, preview: browser }
workflow:
  required: [implement, checkpoint]
`);
  await file('compose.yaml', 'services:\n  app: { image: "busybox:1.37" }\n');
  await file('app/readme.txt', '데모\n');
  await file('contract.yaml', 'openapi: 3.1.0\n');
  await execFileAsync('git', ['init', '-q', '-b', 'main', fake.root]);
  await commit();
  delete (globalThis as { __bStudioTaskPlans?: unknown }).__bStudioTaskPlans;
  vi.resetModules();
  plans = await import('./task-plans');
});

async function file(name: string, content: string, base = fake.root): Promise<void> {
  await mkdir(path.dirname(path.join(base, name)), { recursive: true });
  await writeFile(path.join(base, name), content);
}

async function commit(): Promise<void> {
  await execFileAsync('git', ['-C', fake.root, 'add', '-A']);
  await execFileAsync('git', ['-C', fake.root, 'commit', '-q', '--allow-empty', '-m', 'x']);
}

const header = 'version: 1\nid: demo\ncontracts: [{ path: contract.yaml }]\ntasks:\n';
const A = `  - { id: a, title: 가, body: 가를 만든다, allowed_paths: [app/a], expected_files: [app/a/out.txt], done_command: 'grep -q done app/a/out.txt', max_attempts: 2 }\n`;
const B = `  - { id: b, title: 나, body: 나를 만든다, allowed_paths: [app/b], blocked_by: [a], expected_files: [app/b/out.txt], max_attempts: 2 }\n`;

async function start(source: string, begin = true): Promise<TaskPlanView> {
  await file('plans/demo.yaml', source);
  await commit();
  return plans.createTaskPlan({ projectId: 'demo', owner: 'kim', planFile: 'plans/demo.yaml', start: begin });
}

async function until(id: string, done: (plan: TaskPlanView) => boolean): Promise<TaskPlanView> {
  const started = Date.now();
  for (;;) {
    const plan = plans.getTaskPlan(id, 'kim');
    if (done(plan)) return plan;
    if (Date.now() - started > 25_000) throw new Error(`기다리던 상태가 되지 않았습니다: ${JSON.stringify(plan, null, 1)}`);
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}
const ended = (plan: TaskPlanView): boolean => ['done', 'failed', 'interrupted', 'rejected'].includes(plan.status);
const taskOf = (plan: TaskPlanView, id: string): TaskPlanTaskView => plan.lanes.flatMap((lane) => lane.tasks).find((task) => task.id === id)!;
/** 작업마다 시킨 대로 하는 에이전트 */
const good = async (task: string, _turn: number, work: string): Promise<void> => file(`app/${task}/out.txt`, 'done\n', work);

describe('명세 파일을 돌린다', () => {
  it('처음부터 끝까지: 작업마다 확인하고, 합친 결과에서 다시 확인해 체크포인트를 남긴다', async () => {
    fake.agent = good;
    const created = await start(header + A + B + `  - { id: c, title: 다, body: 다를 만든다, allowed_paths: [app/c], expected_files: [app/c/out.txt], backend: codex, model: small, tell: { context: [contract.yaml], steps: [먼저 읽는다], avoid: [새 라이브러리] } }\n`);
    const plan = await until(created.id, ended);
    expect(plan.error).toBeUndefined();
    expect(plan.status).toBe('done');
    expect(plan.source).toBe('file');
    expect(plan.lanes.map((lane) => [lane.status, lane.tasks.map((task) => [task.id, task.status])])).toEqual([
      ['done', [['a', 'done'], ['b', 'done']]],
      ['done', [['c', 'done']]],
    ]);
    expect(plan.integration).toMatchObject({ status: 'done', files: ['app/a/out.txt', 'app/b/out.txt', 'app/c/out.txt'] });
    // AI와 모델은 적은 대로 띄운다. 통합은 모델을 부르지 않는다
    expect(fake.options).toEqual(expect.arrayContaining([{ backend: 'codex', modelId: 'small' }]));
    // 요청 글은 강제되는 것과 바라는 것을 나눠 적는다
    const request = fake.requests.c!;
    expect(request.indexOf('하지 않습니다:\n- 새 라이브러리')).toBeGreaterThan(0);
    const enforced = request.slice(request.indexOf('실행기가 막거나 확인하는 것'));
    expect(enforced).toContain('고쳐도 되는 경로: app/c');
    expect(enforced).toContain('고치면 안 되는 계약 파일: contract.yaml');
    expect(enforced).toContain('나와야 하는 파일(이번 작업에서 만들거나 고쳐야 합니다): app/c/out.txt');
    expect(enforced).not.toContain('새 라이브러리');
  }, 40_000);

  it('틀린 파일은 문제를 모두 알리고 세션도 계획도 만들지 않는다', async () => {
    const bad = `version: 1\nid: demo\nowner: kim\ntasks:\n  - { id: a, title: 가, body: 가, allowed_paths: [app], done_command: 'true', blocked_by: [zz] }\n  - { id: b, title: 나, body: 나, allowed_paths: [app/b], done_command: 'true' }\n`;
    const error = await start(bad).then(
      () => undefined,
      (caught: Error & { status?: number }) => caught,
    );
    expect(error?.status).toBe(400);
    for (const text of ['문제가 3개', 'owner: 모르는 키입니다', "없는 작업 'zz'", '고쳐도 되는 경로가 겹칩니다']) expect(error?.message).toContain(text);
    expect(plans.listTaskPlans('kim')).toEqual([]);
    expect(fake.sessions).toBe(0);
    expect(await readdir(path.join(root, 'plans')).catch(() => [])).toEqual([]);

    // 이 서버에서 띄울 수 없는 AI도 시작 전에 안다
    await expect(start(header + A.replace('max_attempts: 2', 'backend: gemini'))).rejects.toThrow('tasks a: 이 서버의 세션 터미널에서 띄울 수 없는 AI입니다: gemini');
  });

  it('끝났다고 한 것과 확인된 것이 상태에서 나뉜다', async () => {
    const seen: string[] = [];
    let id = '';
    fake.agent = async (task, turn, work) => {
      // 첫 차례에는 만들지 않고 끝났다고만 한다
      if (turn > 1) await good(task, turn, work);
      seen.push(taskOf(plans.getTaskPlan(id, 'kim'), task).status);
    };
    const created = await start(header + A.replace("'grep -q done app/a/out.txt'", "'sleep 0.3; grep -q done app/a/out.txt'"));
    id = created.id;
    // 완료 명령이 도는 동안은 끝났다고 한 것일 뿐이다
    const claimed = await until(id, (plan) => plan.lanes[0]?.tasks[0]?.status === 'claimed' && plan.lanes[0].tasks[0].attempts === 1);
    expect(claimed.status).toBe('running');
    expect(taskOf(claimed, 'a').checkpoint).toBeUndefined();
    const plan = await until(id, ended);
    expect(plan.status).toBe('done');
    // 돌려보낸 뒤에는 다시 도는 중이다
    expect(seen).toEqual(['running', 'running']);
    expect(taskOf(plan, 'a')).toMatchObject({ status: 'done', attempts: 1, feedback: expect.stringContaining('나와야 하는 파일이 없거나 비어 있습니다: app/a/out.txt') });
  }, 40_000);

  it.each<[string, string, (work: string, turn: number) => Promise<void>, string]>([
    ['범위 밖에 썼다', A, async (work) => (await good('a', 1, work), file('app/other.txt', 'x', work)), '밖 파일을 바꿨습니다: app/other.txt'],
    ['계약 파일을 바꿨다', A, async (work) => (await good('a', 1, work), file('contract.yaml', 'openapi: 3.0.0\n', work)), 'contract.yaml'],
    ['나와야 하는 파일이 없다', A.replace("done_command: 'grep -q done app/a/out.txt', ", ''), async (work) => file('app/a/note.txt', 'x', work), '나오지 않았습니다: app/a/out.txt'],
    ['완료 명령이 실패했다', A, async (work) => file('app/a/out.txt', 'not yet\n', work), 'done-a'],
  ])('확인하지 못하면 통과시키지 않고, 시도 상한에서 멈춰 사람을 부른다: %s', async (_name, source, work, reason) => {
    fake.agent = async (_task, turn, folder) => work(folder, turn);
    const created = await start(header + source + B);
    const plan = await until(created.id, ended);
    expect(plan.status).toBe('failed');
    expect(fake.turns).toEqual(['a#1', 'a#2']);
    expect(taskOf(plan, 'a')).toMatchObject({ status: 'failed', attempts: 2, needsHuman: true });
    expect(taskOf(plan, 'a').feedback).toContain(reason);
    // 실패한 작업을 기다리던 작업은 시작하지 않는다
    expect(taskOf(plan, 'b')).toMatchObject({ status: 'skipped' });
    expect(plan.integration).toBeUndefined();
  }, 40_000);

  it('작업 복사본에는 있지만 체크포인트에 들지 않은 파일은 나온 것이 아니다', async () => {
    await file('.gitignore', '*.log\n');
    fake.agent = async (_task, _turn, work) => (await file('app/a/out.log', 'done\n', work), file('app/a/note.txt', 'x', work));
    const created = await start(header + `  - { id: a, title: 가, body: 가, allowed_paths: [app/a], expected_files: [app/a/out.log], done_command: 'grep -q done app/a/out.log' }\n`);
    const plan = await until(created.id, ended);
    expect(plan.status).toBe('failed');
    expect(taskOf(plan, 'a')).toMatchObject({ status: 'failed', needsHuman: true });
    expect(plan.lanes[0]!.error).toContain('나와야 하는 파일이 체크포인트에 없습니다: app/a/out.log');
  }, 40_000);

  it('완료 명령이 계약 파일을 바꿔도 통과하지 못한다', async () => {
    fake.agent = good;
    const created = await start(header + A.replace("'grep -q done app/a/out.txt'", "'echo >> contract.yaml'"));
    const plan = await until(created.id, ended);
    expect(plan.status).toBe('failed');
    expect(JSON.stringify(plan.lanes)).toContain('contract.yaml');
  }, 40_000);

  it('CLI가 시작 창에서 멈추면 레인에 사람을 기다린다고 남기고, 답하면 지우고 이어 간다', async () => {
    fake.agent = good;
    fake.startScreen = true;
    const created = await start(header + A);
    const plan = await until(created.id, (next) => next.lanes[0]?.waitingHuman === true);
    expect(plan.lanes[0]!.waiting).toContain('시작 창');
    expect(fake.turns).toEqual([]);
    fake.startScreen = false;
    const end = await until(created.id, ended);
    expect(end.status).toBe('done');
    expect(end.lanes[0]!.waiting).toBeUndefined();
    expect(end.lanes[0]!.waitingHuman).toBeUndefined();
  }, 40_000);

  it('작업이 사용 한도에 걸려도 기다렸다 이어 가면 그 작업이 시도를 쓰지 않고 끝난다(ADR-385)', async () => {
    process.env.JANGSEUNG_TERMINAL_LIMIT_WAIT = '1';
    try {
      const { terminalGatewayHandlersForTest } = await import('./sessions');
      let id = '';
      const notes: Array<string | undefined> = [];
      fake.agent = async (task, turn, work) => {
        await good(task, turn, work);
        const gateway = terminalGatewayHandlersForTest(plans.getTaskPlan(id, 'kim').lanes[0]!.sessionId!);
        await gateway.stopFailure({ hook_event_name: 'StopFailure', error: 'rate_limit' });
        const waiting = await until(id, (plan) => plan.lanes[0]!.waiting !== undefined);
        notes.push(waiting.lanes[0]!.waiting, String(waiting.lanes[0]!.waitingHuman));
        await gateway.notification({ hook_event_name: 'Notification', notification_type: 'quota_auto_resume_fired' });
      };
      id = (await start(header + A)).id;
      const end = await until(id, ended);
      expect(notes).toEqual([expect.stringContaining('사용 한도에 걸려 CLI가 이어 가기를 기다립니다'), 'undefined']);
      expect(end.status).toBe('done');
      expect(fake.turns).toEqual(['a#1']);
      expect(taskOf(end, 'a').attempts ?? 0).toBe(0);
      expect(end.lanes[0]!.waiting).toBeUndefined();
    } finally {
      delete process.env.JANGSEUNG_TERMINAL_LIMIT_WAIT;
    }
  }, 40_000);

  it('이어서 돌리면 확인된 작업은 다시 돌지 않고, 시작할 때의 명세로 돈다', async () => {
    fake.agent = async (task, turn, work) => (task === 'a' ? good(task, turn, work) : file('app/b/wrong.txt', 'x', work));
    const created = await start(header + A + B);
    const failed = await until(created.id, ended);
    expect([taskOf(failed, 'a').status, taskOf(failed, 'b').status]).toEqual(['done', 'failed']);
    expect(fake.turns).toEqual(['a#1', 'b#1', 'b#2']);
    const firstSession = failed.lanes[0]!.sessionId;

    // 명세 파일을 아주 다른 것으로 바꾸고 커밋해도 붙잡은 내용으로 돈다
    await file('plans/demo.yaml', 'version: 1\nid: other\ntasks: []\n');
    await commit();
    fake.turns = [];
    fake.agent = async (task, turn, work) => {
      expect(await readFile(path.join(work, 'app/a/out.txt'), 'utf8')).toBe('done\n');
      await good(task, turn, work);
    };
    plans.resumeTaskPlan(created.id, 'kim');
    const plan = await until(created.id, ended);
    expect(plan.error).toBeUndefined();
    expect(plan.status).toBe('done');
    expect(fake.turns).toEqual(['b#1']);
    expect(taskOf(plan, 'b')).toMatchObject({ status: 'done' });
    expect(taskOf(plan, 'b').needsHuman).toBeUndefined();
    expect(plan.lanes[0]!.previousSessionIds).toEqual([firstSession]);
    // 앞 세션에서 확인된 작업의 파일도 통합에 들어간다
    expect(plan.integration).toMatchObject({ files: ['app/a/out.txt', 'app/b/out.txt'] });
    expect(() => plans.resumeTaskPlan(created.id, 'kim')).toThrow('이어서 돌릴 수 있는 계획이 아닙니다');
  }, 40_000);

  it('앞 작업의 결과가 남아 있지 않으면 원본에서 조용히 다시 시작하지 않고 멈춘다', async () => {
    fake.agent = async (task, turn, work) => (task === 'a' ? good(task, turn, work) : undefined);
    const created = await start(header + A + B);
    const failed = await until(created.id, ended);
    // 뒤에서 도는 git이 아직 쓰고 있으면 지우기는 ENOTEMPTY로 실패한다. 이름을 바꿔 한 번에 치운다
    await rename(failed.lanes[0]!.workDir!, path.join(fake.root, '..', 'gone'));
    fake.turns = [];
    plans.resumeTaskPlan(created.id, 'kim');
    expect(await until(created.id, ended)).toMatchObject({ status: 'failed' });
    expect(fake.turns).toEqual([]);
  }, 40_000);

  it('스튜디오를 다시 시작해도 확인된 작업 다음부터 이어서 돌릴 수 있다', async () => {
    let held = false;
    fake.agent = async (task, turn, work) => {
      if (task === 'a') return good(task, turn, work);
      held = true;
      return false;
    };
    const created = await start(header + A + B);
    await until(created.id, () => held);
    delete (globalThis as { __bStudioTaskPlans?: unknown }).__bStudioTaskPlans;
    vi.resetModules();
    plans = await import('./task-plans');
    const stopped = plans.getTaskPlan(created.id, 'kim');
    expect([stopped.status, taskOf(stopped, 'a').status, taskOf(stopped, 'b').status]).toEqual(['interrupted', 'done', 'failed']);
    fake.turns = [];
    fake.agent = good;
    plans.resumeTaskPlan(created.id, 'kim');
    expect(await until(created.id, ended)).toMatchObject({ status: 'done' });
    expect(fake.turns).toEqual(['b#1']);
  }, 40_000);

  it('시작 창에서 기다리다 스튜디오가 다시 시작됐으면, 이어서 돌릴 때 낡은 기다림을 지운다', async () => {
    fake.agent = good;
    fake.startScreen = true;
    const created = await start(header + A);
    const before = await until(created.id, (next) => next.lanes[0]?.waitingHuman === true);
    delete (globalThis as { __bStudioTaskPlans?: unknown }).__bStudioTaskPlans;
    vi.resetModules();
    plans = await import('./task-plans');
    expect(plans.getTaskPlan(created.id, 'kim')).toMatchObject({ status: 'interrupted', lanes: [{ waitingHuman: true }] });
    // 앞 스튜디오의 레인은 이 프로세스에 아직 돈다. 죽은 것처럼 그 세션은 풀어 주지 않는다
    fake.startScreen = before.lanes[0]!.sessionId!;
    const [lane] = plans.resumeTaskPlan(created.id, 'kim').lanes;
    expect([lane!.waiting, lane!.waitingHuman]).toEqual([undefined, undefined]);
    expect(await until(created.id, ended)).toMatchObject({ status: 'done' });
  }, 40_000);

  it('도는 동안 명세 파일이 바뀌어도 시작할 때의 내용으로 돈다', async () => {
    fake.agent = async (task, turn, work) => {
      await file('plans/demo.yaml', (header + A + B).replace('app/b/out.txt', 'app/b/changed.txt'));
      await good(task, turn, work);
    };
    const created = await start(header + A + B);
    const plan = await until(created.id, ended);
    expect(plan.status).toBe('done');
    expect(taskOf(plan, 'b').expectedFiles).toEqual(['app/b/out.txt']);
  }, 40_000);

  it('needs_approval인 작업은 사람이 허락할 때까지 세션도 만들지 않는다. 거절하면 시작하지 않고 멈춘다', async () => {
    fake.agent = good;
    const source = header + A.replace('max_attempts: 2', 'needs_approval: true') + B.replace('max_attempts: 2', 'needs_approval: true');
    const created = await start(source);
    const waiting = await until(created.id, (plan) => plan.lanes[0]?.status === 'waiting_approval');
    expect(taskOf(waiting, 'a').status).toBe('waiting_approval');
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(fake.sessions).toBe(0);
    expect(() => plans.answerTaskApproval(created.id, 'kim', 'b', { approve: true })).toThrow('승인을 기다리는 작업이 아닙니다');
    plans.answerTaskApproval(created.id, 'kim', 'a', { approve: true });

    await until(created.id, (plan) => taskOf(plan, 'b').status === 'waiting_approval');
    expect(fake.turns).toEqual(['a#1']);
    plans.answerTaskApproval(created.id, 'kim', 'b', { approve: false, reason: '내일 본다' });
    const plan = await until(created.id, ended);
    expect(plan.status).toBe('failed');
    expect(taskOf(plan, 'b')).toMatchObject({ status: 'failed', summary: '사람이 시작을 허락하지 않았습니다: 내일 본다' });

    // 이어서 돌리면 다시 묻는다
    plans.resumeTaskPlan(created.id, 'kim');
    await until(created.id, (next) => taskOf(next, 'b').status === 'waiting_approval');
    plans.answerTaskApproval(created.id, 'kim', 'b', { approve: true });
    expect(await until(created.id, ended)).toMatchObject({ status: 'done' });
    expect(fake.turns).toEqual(['a#1', 'b#1']);
  }, 40_000);

  it('커밋하지 않은 계약 파일은 에이전트를 부르기 전에 멈춘다', async () => {
    await file('plans/demo.yaml', header + A);
    await commit();
    await file('contract.yaml', 'openapi: 3.1.1\n');
    const created = await plans.createTaskPlan({ projectId: 'demo', owner: 'kim', planFile: 'plans/demo.yaml', start: true });
    const plan = await until(created.id, ended);
    expect(plan).toMatchObject({ status: 'failed' });
    expect(plan.lanes[0]!.error).toContain('커밋한 뒤');
    expect(fake.turns).toEqual([]);
  }, 40_000);

  it('시작하라고 하지 않으면 내용을 보여 주고 승인을 기다린다. 같은 파일을 두 번 걸지 않는다', async () => {
    fake.agent = good;
    const created = await start(header + A, false);
    const plan = await until(created.id, (next) => next.status === 'awaiting_approval');
    expect(taskOf(plan, 'a')).toMatchObject({ status: 'queued', maxAttempts: 2, expectedFiles: ['app/a/out.txt'] });
    expect(fake.sessions).toBe(0);
    // 적은 것과 다른 AI로 조용히 돌지 않는다
    expect(() => plans.setLaneBackend(created.id, 'kim', 'lane-1', { backend: 'codex' })).toThrow('명세 파일에 적은 대로');
    await expect(start(header + A)).rejects.toThrow(`이 명세 파일로 만든 계획이 이미 있습니다: ${created.id}`);
    plans.approveTaskPlan(created.id, 'kim');
    expect(await until(created.id, ended)).toMatchObject({ status: 'done' });
  }, 40_000);
});
