import { execFile } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import type { Sandbox } from '@jangseung/sandbox';
import type { StudioEvent } from '@/lib/studio-events';
import { afterAll, beforeEach, describe, expect, it, vi } from 'vitest';

const execFileAsync = promisify(execFile);

/**
 * 이슈 #1862: 세션 중에 남기는 체크포인트(게이트 체크포인트·문서 체크포인트·되돌리기의 문서 지키기·내 폴더 방식의 직접 수정)의 시크릿 찾기는
 * `sandbox.findSecrets`, 곧 **샌드박스를 만들 때 선언한 시크릿**의 값으로만 찾았다. 세션 중에 studio.yaml에 새로 선언한 시크릿은 서버가 값을
 * 갖고 있어도 찾지 못해, 그 값이 든 파일이 체크포인트 커밋에 들어갔다.
 * 진짜로 하는 것: 파일 시스템의 git 저장소·체크포인트·게이트·되돌리기·시크릿 찾기(Rust). 가짜로 바꾸는 것: 샌드박스(Docker)·세션 터미널·findProject.
 * 가짜 샌드박스의 시크릿 찾기는 진짜와 같게 **만들 때 받은 값**으로만 찾는다. 시크릿 값은 지어낸 값이다. 실제 Docker·모델·GitHub를 부르지 않는다.
 */
const fake = vi.hoisted(() => ({ root: '', held: [] as string[][], onFind: undefined as undefined | ((text: string) => void) }));

vi.mock('@jangseung/sandbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/sandbox')>();
  const sandboxWith = (secrets: Record<string, string>): Sandbox => {
    const redactor = new actual.Redactor(secrets);
    return {
      id: 'studio-midsession-secret-decl-fake',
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
      findSecrets: (text: string) => {
        fake.onFind?.(text);
        return redactor.find(text);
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

import { SESSION_SECRETS_UNKNOWN } from './checkpoint-secrets';
import { commitWorkingCopyDocs, createSession, getSnapshot, stopSession, subscribe } from './sessions';
import { completeTerminalRun, failTerminalTurn, openTerminalRunWithFiles, stopTerminalTurn, terminalRunOf } from './test-support/terminal-run';

/** 지어낸 시크릿 값(8자 이상) */
const SECRET_VALUE = 'pk_test_fake_1862_qwerty';

let root: string;
const saved = {
  mode: process.env.JANGSEUNG_MODE,
  auth: process.env.JANGSEUNG_AUTH,
  sessions: process.env.JANGSEUNG_SESSIONS_DIR,
  projectsState: process.env.JANGSEUNG_PROJECTS_STATE_DIR,
  secret: process.env.JANGSEUNG_SECRET_PAYMENT_KEY,
  other: process.env.JANGSEUNG_SECRET_OTHER_KEY,
  file: process.env.JANGSEUNG_SECRETS_FILE,
};

function studioYaml(secrets: string[] = []): string {
  const declared = secrets.length > 0 ? `secrets:\n${secrets.map((name) => `  ${name}: { services: [api] }\n`).join('')}` : '';
  return `version: 1
name: midsecret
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

/** 체크포인트 저장소의 모든 커밋(모든 ref와 reflog)의 내용 */
async function everyCommittedText(gitDir: string): Promise<string> {
  const { stdout } = await execFileAsync('git', [`--git-dir=${gitDir}`, 'log', '--all', '--reflog', '-p', '--no-color'], { maxBuffer: 16 * 1024 * 1024 });
  return stdout;
}

beforeEach(async () => {
  fake.held = [];
  fake.onFind = undefined;
  root = await mkdtemp(path.join(tmpdir(), 'b-studio-midsession-secret-decl-'));
  process.env.JANGSEUNG_MODE = 'api';
  process.env.JANGSEUNG_AUTH = 'none';
  process.env.JANGSEUNG_SESSIONS_DIR = path.join(root, 'sessions');
  process.env.JANGSEUNG_PROJECTS_STATE_DIR = path.join(root, 'projects-state');
  // 서버는 값을 갖고 있다. 세션을 만들 때의 studio.yaml이 선언하지 않았을 뿐이다
  process.env.JANGSEUNG_SECRET_PAYMENT_KEY = SECRET_VALUE;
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
    ['JANGSEUNG_SESSIONS_DIR', saved.sessions],
    ['JANGSEUNG_PROJECTS_STATE_DIR', saved.projectsState],
    ['JANGSEUNG_SECRET_PAYMENT_KEY', saved.secret],
    ['JANGSEUNG_SECRET_OTHER_KEY', saved.other],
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
  const id = (await createSession('midsecret', 'kim', 'copy')).id;
  expect(await waitForSettled(id)).toBe('ready');
  return { id, workDir: getSnapshot(id)!.workDir };
}

async function commitDocsError(id: string, paths: string[]): Promise<{ message: string } | undefined> {
  let error: { message: string } | undefined;
  await commitWorkingCopyDocs(id, paths, 'docs: 메모').catch((caught: unknown) => {
    error = caught as { message: string };
  });
  return error;
}

/**
 * 이슈 #1879의 ③: 시크릿 찾기를 만든 뒤 커밋하기 전에 studio.yaml이 바뀌는 틈. 찾기는 만든 시점의 선언으로 값을 구한다. 커밋은 그 뒤 파일을 읽고 스테이징한다.
 * 그 사이에 선언이 바뀌면 새로 선언된 시크릿의 값이 든 파일이 검사 없이 커밋될 수 있다. 가짜 샌드박스의 `findSecrets`(커밋이 파일을 읽는 동안 불린다)가 선언을 바꾼다.
 * 커밋 직전에 찾기를 만든 근거(studio.yaml의 지문)를 다시 보고 달라졌으면 커밋하지 않는다
 */
describe('시크릿 찾기를 만든 뒤 커밋 전에 studio.yaml이 바뀌면 커밋하지 않는다(#1879 ③)', () => {
  it('문서 체크포인트: 찾기를 만든 뒤 선언이 바뀌면 값이 든 문서를 남기지 않는다', async () => {
    const { id, workDir } = await startCopySession();
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    // 찾기는 선언이 없는 지금 만들어진다. 커밋이 문서를 읽는 동안 선언이 바뀐다(찾기는 모른다)
    fake.onFind = () => {
      fake.onFind = undefined;
      writeFileSync(path.join(workDir, 'studio.yaml'), studioYaml(['PAYMENT_KEY']));
    };
    const error = await commitDocsError(id, ['docs/notes.md']);
    expect(fake.onFind).toBeUndefined();
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(error?.message).toContain('studio.yaml이 바뀌었거나');
    expect(error?.message).not.toContain(SECRET_VALUE);
    expect(error?.message).not.toContain(workDir);
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('내 폴더 방식의 직접 수정: 찾기를 만든 뒤 선언이 바뀌면 값이 든 파일을 체크포인트로 남기지 않고 요청을 시작하지 않는다', async () => {
    const source = await setupRepo();
    const created = await createSession('midsecret', 'kim', 'local');
    const id = created.id;
    expect(await waitForSettled(id)).toBe('ready');
    await writeFile(path.join(source, 'api/src/Order.java'), `class Order { String key = "${SECRET_VALUE}"; }\n`);
    fake.onFind = (text) => {
      if (!text.startsWith('직접 수정')) return;
      fake.onFind = undefined;
      writeFileSync(path.join(source, 'studio.yaml'), studioYaml(['PAYMENT_KEY']));
    };
    const answer = await terminalRunOf(id).gateway.prompt({ prompt: '다음 일' });
    expect(fake.onFind).toBeUndefined();
    expect(await everyCommittedText(path.join(created.stateDir!, '.git'))).not.toContain(SECRET_VALUE);
    expect(JSON.stringify(answer)).toContain('studio.yaml이 바뀌었거나');
    expect(JSON.stringify(answer)).not.toContain(SECRET_VALUE);
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('선언이 그대로면 같은 문서가 지금처럼 남는다(오탐 없음)', async () => {
    const { id, workDir } = await startCopySession();
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), '평범한 메모\n');
    let calls = 0;
    fake.onFind = () => void (calls += 1);
    const error = await commitDocsError(id, ['docs/notes.md']);
    expect(error).toBeUndefined();
    expect(calls).toBeGreaterThan(0);
    expect(await git(workDir, 'log', '-1', '--format=%s')).toContain('docs');
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('게이트 체크포인트: 찾기를 만든 뒤 studio.yaml이 다시 쓰이면(내용이 같아도) 체크포인트를 남기지 않는다', async () => {
    const { id, workDir } = await startCopySession();
    const events: StudioEvent[] = [];
    const unsubscribe = subscribe(id, (event) => events.push(event));
    const run = await openTerminalRunWithFiles(id, '메모를 넣는다', { 'api/src/Order.java': 'class Order { int n = 1; }\n' });
    const before = getSnapshot(id)!.checkpoints.length;
    // 게이트의 누출 검사는 파일을 먼저 읽는다(통과). 체크포인트는 커밋 메시지로 찾기를 처음 부르고(이때 찾기는 이미 만들어졌다) 그 뒤에 파일을 읽는다: 메시지를 읽을 때 선언을 바꾼다
    fake.onFind = (text) => {
      if (!text.includes('검증 통과')) return;
      fake.onFind = undefined;
      // 게이트 체크포인트는 내용이 달라진 studio.yaml을 스테이징 대조(`StagedMismatch`)가 먼저 잡는다. 이 시험은 그 대조가 못 보는 쪽을 본다:
      // 내용은 그대로 다시 쓰인 것(선언을 바꿨다 되돌린 것과 같다)을 커밋 직전의 지문 확인이 잡는다
      writeFileSync(path.join(workDir, 'studio.yaml'), readFileSync(path.join(workDir, 'studio.yaml')));
    };
    await stopTerminalTurn(run);
    expect(fake.onFind).toBeUndefined();
    await failTerminalTurn(run);
    await waitFor(() => events.find((event) => event.type === 'run_finished'));
    expect(getSnapshot(id)!.checkpoints.length).toBe(before);
    unsubscribe();
    await stopSession(id).catch(() => {});
  }, 40_000);
});

describe('세션 중에 새로 선언한 시크릿도 체크포인트의 시크릿 찾기에 든다(#1862)', () => {
  it('문서 체크포인트: 작업 복사본의 studio.yaml에 새로 선언한 시크릿의 값이 문서에 있으면 남기지 않는다', async () => {
    const { id, workDir } = await startCopySession();
    // 전제: 샌드박스는 시크릿 없이 만들어졌다
    expect(fake.held).toEqual([[]]);
    await writeFile(path.join(workDir, 'studio.yaml'), studioYaml(['PAYMENT_KEY']));
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);

    const error = await commitDocsError(id, ['docs/notes.md']);
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(error?.message).toContain('PAYMENT_KEY');
    expect(error?.message).not.toContain(SECRET_VALUE);
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('게이트 체크포인트: 같은 요청이 studio.yaml에 시크릿을 선언하고 코드에 그 값을 적어도 체크포인트에 값이 들어가지 않는다', async () => {
    const { id, workDir } = await startCopySession();
    const events: StudioEvent[] = [];
    const unsubscribe = subscribe(id, (event) => events.push(event));
    const run = await openTerminalRunWithFiles(id, '결제 키를 넣는다', {
      'studio.yaml': studioYaml(['PAYMENT_KEY']),
      'api/src/Order.java': `class Order { String key = "${SECRET_VALUE}"; }\n`,
    });
    const before = getSnapshot(id)!.checkpoints.length;
    const answer = await stopTerminalTurn(run);
    // #1879부터는 게이트의 누출 검사가 같은 선언으로 먼저 찾아 돌려보낸다(이름만 알린다). 체크포인트의 찾기는 그 뒤의 두 번째 겹이다
    expect(JSON.stringify(answer)).toContain('PAYMENT_KEY');
    expect(JSON.stringify(answer)).not.toContain(SECRET_VALUE);
    await failTerminalTurn(run);
    await waitFor(() => events.find((event) => event.type === 'run_finished'));
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    // 체크포인트는 남지 않았다. 바뀐 파일은 보관본을 남기고 되돌렸다
    expect(getSnapshot(id)!.checkpoints.length).toBe(before);
    expect(events.some((event) => event.type === 'reverted')).toBe(true);
    unsubscribe();
    await stopSession(id).catch(() => {});
  }, 40_000);

  it('되돌리기의 문서 지키기: 실패한 요청이 시크릿을 선언하고 문서에 값을 적어도 문서 체크포인트에 값이 들어가지 않는다', async () => {
    const { id, workDir } = await startCopySession();
    const events: StudioEvent[] = [];
    const unsubscribe = subscribe(id, (event) => events.push(event));
    const run = await openTerminalRunWithFiles(id, '결제 메모', {
      'studio.yaml': studioYaml(['PAYMENT_KEY']),
      'docs/notes.md': `결제 키: ${SECRET_VALUE}\n`,
    });
    await failTerminalTurn(run);
    const finished = await waitFor(() => events.find((event): event is Extract<StudioEvent, { type: 'run_finished' }> => event.type === 'run_finished'));
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    // 문서 체크포인트는 남지 않았다. 시크릿 값이 든 문서를 찾아 되돌리기가 멈췄다(값이 아니라 이름만 알린다): 이미 있던 "찾은 시크릿" 갈래와 같다
    expect(events.some((event) => event.type === 'docs_checkpoint')).toBe(false);
    expect(finished.summary).toContain('PAYMENT_KEY');
    expect(finished.summary).not.toContain(SECRET_VALUE);
    // 문서는 잃지 않았다(작업 복사본에 그대로다)
    expect(await readFile(path.join(workDir, 'docs/notes.md'), 'utf8')).toContain(SECRET_VALUE);
    unsubscribe();
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('마지막 체크포인트만 선언한 시크릿: 게이트를 지난 체크포인트가 선언하고 작업 복사본에서만 지워도 문서 체크포인트가 값을 찾는다', async () => {
    const { id, workDir } = await startCopySession();
    // 게이트를 지나 시크릿 선언이 체크포인트에 들어간다(값은 아직 어디에도 적지 않았다)
    await completeTerminalRun(id, '결제 키 선언', { 'studio.yaml': studioYaml(['PAYMENT_KEY']) });
    expect(await git(workDir, 'show', 'HEAD:studio.yaml')).toContain('PAYMENT_KEY');
    // 사람이 작업 복사본에서만 선언을 지우고 문서에 값을 적는다
    await writeFile(path.join(workDir, 'studio.yaml'), studioYaml());
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);

    const error = await commitDocsError(id, ['docs/notes.md']);
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(error?.message).toContain('PAYMENT_KEY');
    await stopSession(id).catch(() => {});
  }, 40_000);

  it('내 폴더 방식: 폴더에서 시크릿을 새로 선언하고 파일에 값을 적어도 다음 요청의 직접 수정 체크포인트에 값이 들어가지 않는다', async () => {
    const source = await setupRepo();
    const created = await createSession('midsecret', 'kim', 'local');
    const id = created.id;
    expect(await waitForSettled(id)).toBe('ready');
    const stateDir = created.stateDir!;
    // 사람이 IDE에서 시크릿을 선언하고 코드에 값을 적었다
    await writeFile(path.join(source, 'studio.yaml'), studioYaml(['PAYMENT_KEY']));
    await writeFile(path.join(source, 'api/src/Order.java'), `class Order { String key = "${SECRET_VALUE}"; }\n`);

    const answer = await terminalRunOf(id).gateway.prompt({ prompt: '다음 일' });
    expect(await everyCommittedText(path.join(stateDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(JSON.stringify(answer)).toContain('PAYMENT_KEY');
    expect(JSON.stringify(answer)).not.toContain(SECRET_VALUE);
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('값을 구할 수 없는 새 선언(모른다): 남길 문서가 있으면 시크릿 검사 없이 남기지 않는다. 글에 서버 경로를 싣지 않는다', async () => {
    const { id, workDir } = await startCopySession();
    await writeFile(path.join(workDir, 'studio.yaml'), studioYaml(['OTHER_KEY']));
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), '평범한 메모\n');
    const headBefore = await git(workDir, 'rev-parse', 'HEAD');

    const error = await commitDocsError(id, ['docs/notes.md']);
    expect(error?.message).toContain(SESSION_SECRETS_UNKNOWN);
    expect(error?.message).not.toContain(workDir);
    expect(error?.message).not.toContain(root);
    expect(await git(workDir, 'rev-parse', 'HEAD')).toBe(headBefore);
    // 값을 시크릿 파일에 넣으면(다시 시작하지 않아도 매번 읽는다) 같은 문서를 남길 수 있다
    const secretsFile = path.join(root, 'secrets.env');
    await writeFile(secretsFile, 'OTHER_KEY=other_value_1862_abcdef\n');
    process.env.JANGSEUNG_SECRETS_FILE = secretsFile;
    expect(await commitWorkingCopyDocs(id, ['docs/notes.md'], 'docs: 메모')).toMatchObject({ files: ['docs/notes.md'] });
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('작업 복사본의 studio.yaml을 읽지 못하면(링크) 모르는 것으로 닫는다', async () => {
    const { id, workDir } = await startCopySession();
    const outside = path.join(root, 'outside.yaml');
    await writeFile(outside, studioYaml(['PAYMENT_KEY']));
    await rm(path.join(workDir, 'studio.yaml'));
    await symlink(outside, path.join(workDir, 'studio.yaml'));
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);

    const error = await commitDocsError(id, ['docs/notes.md']);
    expect(error?.message).toContain(SESSION_SECRETS_UNKNOWN);
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('작업 복사본의 studio.yaml이 가리키는 곳 없는 링크이거나 FIFO면 모르는 것으로 닫고 멈추지 않는다', async () => {
    const { id, workDir } = await startCopySession();
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), '평범한 메모\n');
    await rm(path.join(workDir, 'studio.yaml'));
    await symlink(path.join(workDir, 'nowhere.yaml'), path.join(workDir, 'studio.yaml'));
    expect((await commitDocsError(id, ['docs/notes.md']))?.message).toContain(SESSION_SECRETS_UNKNOWN);
    await rm(path.join(workDir, 'studio.yaml'));
    await execFileAsync('mkfifo', [path.join(workDir, 'studio.yaml')]);
    expect((await commitDocsError(id, ['docs/notes.md']))?.message).toContain(SESSION_SECRETS_UNKNOWN);
    await rm(path.join(workDir, 'studio.yaml'));
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('만들 때 쥔 시크릿은 다시 구하지 않는다: 세션 중에 서버의 값이 사라져도 평범한 문서는 남긴다(막지 않는다)', async () => {
    const { id, workDir } = await startCopySession(['PAYMENT_KEY']);
    expect(fake.held).toEqual([['PAYMENT_KEY']]);
    delete process.env.JANGSEUNG_SECRET_PAYMENT_KEY;
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), '평범한 메모\n');
    expect(await commitWorkingCopyDocs(id, ['docs/notes.md'], 'docs: 메모')).toMatchObject({ files: ['docs/notes.md'] });
    // 쥔 값은 그대로 찾는다
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    const error = await commitDocsError(id, ['docs/notes.md']);
    expect(error?.message).toContain('PAYMENT_KEY');
    expect(await readFile(path.join(workDir, 'docs/notes.md'), 'utf8')).toContain(SECRET_VALUE);
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    await stopSession(id).catch(() => {});
  }, 30_000);
});
