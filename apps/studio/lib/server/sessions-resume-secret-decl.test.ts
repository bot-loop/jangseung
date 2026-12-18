import { execFile } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { mkdir, mkdtemp, readdir, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import type { Sandbox } from '@jangseung/sandbox';
import { afterAll, beforeEach, describe, expect, it, vi } from 'vitest';

const execFileAsync = promisify(execFile);

/**
 * 이슈 #1859: 다시 켜기(resumeSession)에서 게이트 없이 남기는 체크포인트(복사 모드의 문서 지키기, 내 폴더 방식의 직접 수정)의
 * 시크릿 찾기는 **버리기 전 작업 복사본의 studio.yaml이 선언한 시크릿**으로만 값을 찾았다. 작업 복사본에서만 선언을 지우면
 * 마지막 체크포인트가 선언한 시크릿의 값이 문서에 들어 있어도 찾지 못한 채 체크포인트에 커밋됐다.
 * 진짜로 하는 것: 파일 시스템의 git 저장소·체크포인트·버리기·시크릿 찾기(Rust). 가짜로 바꾸는 것: 샌드박스(Docker)와 findProject.
 * 시크릿 값은 지어낸 값이다. 실제 Docker·모델·GitHub를 부르지 않는다.
 */
const fake = vi.hoisted(() => ({ root: '', created: 0, onFind: undefined as undefined | ((text: string) => void), afterLoad: undefined as undefined | { root: string; run: () => void } }));

vi.mock('@jangseung/sandbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/sandbox')>();
  const sandbox = {
    id: 'studio-resume-secret-decl-fake',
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
    redact: (text: string) => text,
    findSecrets: () => [],
    async callExternal() {
      return { decision: 'deny' as const, status: 404, body: '', masked: 0 };
    },
    async destroy() {},
  } as unknown as Sandbox;
  // 다시 켜기의 시크릿 찾기(`resumeSecretFinder`)는 `Redactor`로 찾는다. 커밋이 파일을 읽는 동안 불리는 `find`에 끼워 studio.yaml을 바꾼다(#1907)
  class HookedRedactor extends actual.Redactor {
    override find(text: string): string[] {
      fake.onFind?.(text);
      return super.find(text);
    }
  }
  return {
    ...actual,
    Redactor: HookedRedactor,
    providerFromEnv: () => ({
      name: 'fake',
      isolation: undefined,
      create: async () => {
        fake.created += 1;
        return sandbox;
      },
    }),
  };
});

// 선언을 읽은 직후(찾기를 만들기 전) studio.yaml을 바꾸는 끼우개. 지문을 선언을 읽기 **전에** 잡는지 가른다(#1907)
vi.mock('@jangseung/spec', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/spec')>();
  return {
    ...actual,
    loadProject: async (...args: Parameters<typeof actual.loadProject>) => {
      const project = await actual.loadProject(...args);
      const hook = fake.afterLoad;
      if (hook && path.resolve(String(args[0])) === path.resolve(hook.root)) {
        fake.afterLoad = undefined;
        hook.run();
      }
      return project;
    },
  };
});

vi.mock('./projects', () => ({
  findProject: async () => (await import('@jangseung/spec')).loadProject(fake.root),
}));

import { CHECKPOINT_SECRETS_UNKNOWN } from './checkpoint-secrets';
import { createSession, getSnapshot, resumeSession, stopSession } from './sessions';

/** 지어낸 시크릿 값(8자 이상) */
const SECRET_VALUE = 'pk_test_fake_1859_abcdef';

let root: string;
const saved = {
  mode: process.env.JANGSEUNG_MODE,
  auth: process.env.JANGSEUNG_AUTH,
  sessions: process.env.JANGSEUNG_SESSIONS_DIR,
  projectsState: process.env.JANGSEUNG_PROJECTS_STATE_DIR,
  secret: process.env.JANGSEUNG_SECRET_PAYMENT_KEY,
  other: process.env.JANGSEUNG_SECRET_OTHER_KEY,
};

async function git(cwd: string, ...args: string[]): Promise<string> {
  const { stdout } = await execFileAsync('git', ['-C', cwd, '-c', 'user.name=test', '-c', 'user.email=test@example.com', ...args]);
  return stdout.trim();
}

const webOnly = `version: 1
name: secretdecl
services:
  web: { source: managed, template: nextjs, path: web, port: 3000, preview: browser }
review:
  auto: false
`;
const webWithSecret = `version: 1
name: secretdecl
services:
  web: { source: managed, template: nextjs, path: web, port: 3000, preview: browser }
secrets:
  PAYMENT_KEY: { services: [web] }
review:
  auto: false
`;
const composeWeb = 'services:\n  web: { build: ./web }\n';

async function setupRepo(studioYaml: string, { excludeSpec = false } = {}): Promise<string> {
  const source = path.join(root, 'project');
  await execFileAsync('git', ['init', '-q', '-b', 'main', source]);
  // 폴더 열기(ADR-067)가 만든 뒤 `.git/info/exclude`로 뺀 것처럼 studio.yaml을 git 추적 밖에 둔다(생성 파일 스냅샷, ADR-141)
  if (excludeSpec) await writeFile(path.join(source, '.git/info/exclude'), '/studio.yaml\n');
  await mkdir(path.join(source, 'web'), { recursive: true });
  await writeFile(path.join(source, 'web/page.tsx'), 'export default function Page() { return null; }\n');
  await writeFile(path.join(source, 'studio.yaml'), studioYaml);
  await writeFile(path.join(source, 'compose.yaml'), composeWeb);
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
  fake.created = 0;
  fake.onFind = undefined;
  fake.afterLoad = undefined;
  root = await mkdtemp(path.join(tmpdir(), 'b-studio-resume-secret-decl-'));
  process.env.JANGSEUNG_MODE = 'api';
  process.env.JANGSEUNG_AUTH = 'none';
  process.env.JANGSEUNG_SESSIONS_DIR = path.join(root, 'sessions');
  process.env.JANGSEUNG_PROJECTS_STATE_DIR = path.join(root, 'projects-state');
  process.env.JANGSEUNG_SECRET_PAYMENT_KEY = SECRET_VALUE;
  delete process.env.JANGSEUNG_SECRET_OTHER_KEY;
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

async function resumeError(id: string): Promise<{ status?: number; message: string; name?: string } | undefined> {
  let error: { status?: number; message: string; name?: string } | undefined;
  await resumeSession(id).catch((caught: unknown) => {
    error = caught as { status?: number; message: string; name?: string };
  });
  return error;
}

describe('다시 켜기의 게이트 없는 체크포인트는 마지막 체크포인트가 선언한 시크릿도 찾는다(#1859)', () => {
  it('복사 모드: 작업 복사본에서만 선언을 지우고 문서에 값을 적어도 문서 체크포인트에 값이 들어가지 않는다', async () => {
    await setupRepo(webWithSecret);
    const id = (await createSession('secretdecl', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    await stopSession(id);

    // 끝내지 못한 요청이 작업 복사본에서만 시크릿 선언을 지우고 문서에 값을 적었다
    await writeFile(path.join(workDir, 'studio.yaml'), webOnly);
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    fake.created = 0;

    const error = await resumeError(id);
    // 값은 어떤 커밋에도 들어가지 않았다
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    // 문서 체크포인트가 시크릿을 찾아 거절했다(값이 아니라 이름만 알린다). 새 샌드박스는 만들지 않았고 세션은 멈춘 채다
    expect(error?.message).toContain('PAYMENT_KEY');
    expect(error?.message).not.toContain(SECRET_VALUE);
    expect(fake.created).toBe(0);
    expect(getSnapshot(id)?.status).toBe('stopped');
    // 버리기 앞에서 멈췄으므로 작업 복사본의 문서는 그대로다(사람이 값을 지우고 다시 켤 수 있다)
    expect(await readFile(path.join(workDir, 'docs/notes.md'), 'utf8')).toContain(SECRET_VALUE);
  }, 30_000);

  it('내 폴더 방식: 폴더에서만 선언을 지우고 파일에 값을 적어도 직접 수정 체크포인트에 값이 들어가지 않는다', async () => {
    const source = await setupRepo(webWithSecret);
    const created = await createSession('secretdecl', 'kim', 'local');
    const id = created.id;
    expect(await waitForSettled(id)).toBe('ready');
    const stateDir = created.stateDir!;
    await stopSession(id);

    await writeFile(path.join(source, 'studio.yaml'), webOnly);
    await mkdir(path.join(source, 'docs'), { recursive: true });
    await writeFile(path.join(source, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    fake.created = 0;

    const error = await resumeError(id);
    expect(await everyCommittedText(path.join(stateDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(error).toMatchObject({ status: 409 });
    expect(error?.message).toContain('PAYMENT_KEY');
    expect(error?.message).not.toContain(SECRET_VALUE);
    expect(fake.created).toBe(0);
    expect(getSnapshot(id)?.status).toBe('stopped');
  }, 30_000);

  it('복사 모드: studio.yaml이 git 추적 밖(생성 파일 스냅샷)이어도 체크포인트 쪽 선언으로 찾는다', async () => {
    await setupRepo(webWithSecret, { excludeSpec: true });
    const id = (await createSession('secretdecl', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    const headSha = getSnapshot(id)!.checkpoints[0]!.sha;
    // 전제: 체크포인트 커밋에는 studio.yaml이 없고 스냅샷에만 있다
    expect(await git(workDir, 'ls-tree', '--name-only', headSha)).not.toContain('studio.yaml');
    expect(await readFile(path.join(workDir, '.git', 'b-studio', 'excluded', headSha, 'files', 'studio.yaml'), 'utf8')).toBe(webWithSecret);
    await stopSession(id);

    await writeFile(path.join(workDir, 'studio.yaml'), webOnly);
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    fake.created = 0;

    const error = await resumeError(id);
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(error?.message).toContain('PAYMENT_KEY');
    expect(fake.created).toBe(0);
    expect(getSnapshot(id)?.status).toBe('stopped');
  }, 30_000);

  it('복사 모드: 체크포인트에만 선언된 시크릿의 값이 없으면(찾을 수 없다) 바뀐 문서가 있을 때 아무것도 바꾸기 전에 409로 거절한다', async () => {
    await setupRepo(webWithSecret);
    const id = (await createSession('secretdecl', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    await stopSession(id);
    delete process.env.JANGSEUNG_SECRET_PAYMENT_KEY;

    await writeFile(path.join(workDir, 'studio.yaml'), webOnly);
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    const headBefore = await git(workDir, 'rev-parse', 'HEAD');
    fake.created = 0;

    const error = await resumeError(id);
    expect(error).toMatchObject({ status: 409 });
    expect(error!.message).toContain(CHECKPOINT_SECRETS_UNKNOWN);
    expect(error!.message).not.toContain(workDir);
    expect(error!.message).not.toContain(root);
    // 아무것도 바꾸지 않았다: HEAD·작업 복사본 그대로, 보관본 없음, 새 샌드박스 없음
    expect(await git(workDir, 'rev-parse', 'HEAD')).toBe(headBefore);
    expect(await readFile(path.join(workDir, 'studio.yaml'), 'utf8')).toBe(webOnly);
    expect(await readFile(path.join(workDir, 'docs/notes.md'), 'utf8')).toContain(SECRET_VALUE);
    await expect(readdir(path.join(workDir, '.git', 'b-studio', 'discarded'))).rejects.toThrow();
    expect(fake.created).toBe(0);
    expect(getSnapshot(id)?.status).toBe('stopped');
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
  }, 30_000);

  it('복사 모드: 마지막 체크포인트의 studio.yaml 형식이 틀리면(모르는 입력) 바뀐 문서가 있을 때 아무것도 바꾸기 전에 409로 거절한다', async () => {
    await setupRepo(webOnly);
    const id = (await createSession('secretdecl', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    await stopSession(id);

    // 마지막 체크포인트의 studio.yaml이 형식에 맞지 않는다(시크릿 이름 규칙 위반). 작업 복사본의 것은 올바르다
    await writeFile(path.join(workDir, 'studio.yaml'), `${webOnly}secrets:\n  lower_case: { services: [web] }\n`);
    await git(workDir, 'commit', '-q', '-am', 'broken spec at head');
    const headBefore = await git(workDir, 'rev-parse', 'HEAD');
    await writeFile(path.join(workDir, 'studio.yaml'), webOnly);
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), '문서\n');
    fake.created = 0;

    const error = await resumeError(id);
    expect(error).toMatchObject({ status: 409 });
    expect(error!.message).toContain(CHECKPOINT_SECRETS_UNKNOWN);
    expect(await git(workDir, 'rev-parse', 'HEAD')).toBe(headBefore);
    expect(await readFile(path.join(workDir, 'docs/notes.md'), 'utf8')).toBe('문서\n');
    expect(fake.created).toBe(0);
  }, 30_000);

  it('내 폴더 방식: 체크포인트에만 선언된 시크릿의 값이 없으면 직접 수정을 체크포인트로 남기지 않고 409로 거절한다', async () => {
    const source = await setupRepo(webWithSecret);
    const created = await createSession('secretdecl', 'kim', 'local');
    const id = created.id;
    expect(await waitForSettled(id)).toBe('ready');
    const stateDir = created.stateDir!;
    await stopSession(id);
    delete process.env.JANGSEUNG_SECRET_PAYMENT_KEY;

    await writeFile(path.join(source, 'studio.yaml'), webOnly);
    await writeFile(path.join(source, 'web/page.tsx'), `export const key = '${SECRET_VALUE}';\n`);
    const headBefore = await execFileAsync('git', [`--git-dir=${path.join(stateDir, '.git')}`, 'rev-parse', 'HEAD']).then(({ stdout }) => stdout.trim());
    fake.created = 0;

    const error = await resumeError(id);
    expect(error).toMatchObject({ status: 409 });
    expect(error!.message).toContain(CHECKPOINT_SECRETS_UNKNOWN);
    expect(error!.message).not.toContain(SECRET_VALUE);
    expect(await execFileAsync('git', [`--git-dir=${path.join(stateDir, '.git')}`, 'rev-parse', 'HEAD']).then(({ stdout }) => stdout.trim())).toBe(headBefore);
    expect(await everyCommittedText(path.join(stateDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(fake.created).toBe(0);
  }, 30_000);

  it('복사 모드: 체크포인트의 선언을 확인하지 못해도 바뀐 문서가 없으면 막지 않는다(버린 뒤의 다시 읽기가 판정한다, #1856)', async () => {
    await setupRepo(webOnly);
    const id = (await createSession('secretdecl', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    await stopSession(id);
    // 마지막 체크포인트가 값이 없는 시크릿 OTHER_KEY를 선언한다(작업 복사본은 선언하지 않는다). 바뀐 문서는 없다
    await writeFile(path.join(workDir, 'studio.yaml'), `${webOnly}secrets:\n  OTHER_KEY: { services: [web] }\n`);
    await git(workDir, 'commit', '-q', '-am', 'declare other key');
    await writeFile(path.join(workDir, 'studio.yaml'), webOnly);
    fake.created = 0;

    const error = await resumeError(id);
    // 문서 지키기 앞에서 막지 않고 버리기까지 갔다: 버린 뒤의 다시 읽기(#1856)가 값이 없어 거절한다
    expect(error).toMatchObject({ status: 409 });
    expect(error!.message).toContain('멈춘 채');
    expect(error!.message).not.toContain(CHECKPOINT_SECRETS_UNKNOWN);
    expect(await readdir(path.join(workDir, '.git', 'b-studio', 'discarded'))).toHaveLength(1);
    expect(fake.created).toBe(0);
  }, 30_000);
});

/**
 * 이슈 #1907: 다시 켜기의 찾기(`resumeSecretFinder`)도 만든 근거(작업 복사본 studio.yaml의 지문)를 들고 다니다 커밋 직전에 다시 본다(ADR-358).
 * 찾기는 선언이 없는 지금 만들어진다. 커밋이 파일을 읽는 동안(`find`가 불린다) 선언이 바뀌고 값이 든 파일이 이미 있다
 */
describe('다시 켜기의 시크릿 찾기를 만든 뒤 커밋 전에 studio.yaml이 바뀌면 커밋하지 않는다(#1907)', () => {
  it('복사 모드: 문서 지키기가 찾기를 만든 뒤 선언이 바뀌면 값이 든 문서를 남기지 않고 아무것도 버리지 않는다', async () => {
    await setupRepo(webOnly);
    const id = (await createSession('secretdecl', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    await stopSession(id);
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    const headBefore = await git(workDir, 'rev-parse', 'HEAD');
    fake.created = 0;
    fake.onFind = () => {
      fake.onFind = undefined;
      writeFileSync(path.join(workDir, 'studio.yaml'), webWithSecret);
    };

    const error = await resumeError(id);
    expect(fake.onFind).toBeUndefined();
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(await git(workDir, 'rev-parse', 'HEAD')).toBe(headBefore);
    expect(error?.message).toContain('studio.yaml이 바뀌었거나');
    expect(error?.message).not.toContain(SECRET_VALUE);
    expect(error?.message).not.toContain(workDir);
    expect(fake.created).toBe(0);
    expect(await readFile(path.join(workDir, 'docs/notes.md'), 'utf8')).toContain(SECRET_VALUE);
  }, 30_000);

  it('내 폴더 방식: 직접 수정이 찾기를 만든 뒤 선언이 바뀌면 값이 든 파일을 체크포인트로 남기지 않고 409로 거절한다', async () => {
    const source = await setupRepo(webOnly);
    const created = await createSession('secretdecl', 'kim', 'local');
    const id = created.id;
    expect(await waitForSettled(id)).toBe('ready');
    const stateDir = created.stateDir!;
    await stopSession(id);
    await writeFile(path.join(source, 'web/page.tsx'), `export const key = '${SECRET_VALUE}';\n`);
    fake.created = 0;
    fake.onFind = () => {
      fake.onFind = undefined;
      writeFileSync(path.join(source, 'studio.yaml'), webWithSecret);
    };

    const error = await resumeError(id);
    expect(fake.onFind).toBeUndefined();
    expect(await everyCommittedText(path.join(stateDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(error).toMatchObject({ status: 409 });
    expect(error?.message).toContain('studio.yaml이 바뀌었거나');
    expect(error?.message).not.toContain(SECRET_VALUE);
    expect(fake.created).toBe(0);
  }, 30_000);

  it('복사 모드: 선언을 읽은 직후(찾기를 만들기 전) 선언이 바뀌어도 지문이 읽기 전에 잡혀 있어 값이 든 문서를 남기지 않는다', async () => {
    await setupRepo(webOnly);
    const id = (await createSession('secretdecl', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    await stopSession(id);
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), `결제 키: ${SECRET_VALUE}\n`);
    fake.created = 0;
    fake.afterLoad = { root: workDir, run: () => writeFileSync(path.join(workDir, 'studio.yaml'), webWithSecret) };

    const error = await resumeError(id);
    expect(fake.afterLoad).toBeUndefined();
    expect(await everyCommittedText(path.join(workDir, '.git'))).not.toContain(SECRET_VALUE);
    expect(error?.message).toContain('studio.yaml이 바뀌었거나');
    expect(fake.created).toBe(0);
  }, 30_000);

  it('선언이 그대로면 같은 문서가 지금처럼 남는다(오탐 없음)', async () => {
    await setupRepo(webOnly);
    const id = (await createSession('secretdecl', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    await stopSession(id);
    await mkdir(path.join(workDir, 'docs'), { recursive: true });
    await writeFile(path.join(workDir, 'docs/notes.md'), '평범한 메모\n');
    let calls = 0;
    fake.onFind = () => void (calls += 1);

    const error = await resumeError(id);
    expect(error).toBeUndefined();
    expect(calls).toBeGreaterThan(0);
    expect(await everyCommittedText(path.join(workDir, '.git'))).toContain('평범한 메모');
  }, 30_000);
});
