import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, readdir, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import type { LoadedProject } from '@jangseung/spec';
import type { Sandbox } from '@jangseung/sandbox';
import { afterAll, beforeEach, describe, expect, it, vi } from 'vitest';

const execFileAsync = promisify(execFile);

/**
 * 이슈 #1856: 다시 켜기(resumeSession)는 작업 복사본의 남은 변경을 버린다(게이트를 거치지 않았다). 새 샌드박스·
 * 서비스 선택·세션은 **버린 뒤에 다시 읽은** 프로젝트로 만들어야 한다. 버리기 전에 읽은 값으로 만들면 버린 변경에
 * 든 설정(서비스·명령·포트)이 새 샌드박스에 쓰이고, 버린 뒤의 설정은 확인을 거치지 않는다(Rust 엔진은 #1855·ADR-347에서 닫음).
 * 진짜로 하는 것: 파일 시스템의 git 저장소·체크포인트·버리기·보관본·시크릿 확인. 가짜로 바꾸는 것: 샌드박스(Docker)와
 * findProject(파일을 읽어 그대로 쓴다). 실제 Docker·모델·GitHub를 부르지 않는다.
 */
const fake = vi.hoisted(() => ({ root: '', created: [] as Array<{ managed: string[]; secrets: string[] }> }));

vi.mock('@jangseung/sandbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/sandbox')>();
  const sandbox = {
    id: 'studio-resume-reload-fake',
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
  return {
    ...actual,
    providerFromEnv: () => ({
      name: 'fake',
      isolation: undefined,
      // 새 샌드박스를 무엇으로 만들었는지 적는다(서비스 이름과 넘긴 시크릿 이름)
      create: async (project: LoadedProject, options: { secrets?: Record<string, string> } = {}) => {
        fake.created.push({ managed: project.managed.map(([name]) => name), secrets: Object.keys(options.secrets ?? {}) });
        return sandbox;
      },
    }),
  };
});

vi.mock('./projects', () => ({
  findProject: async () => (await import('@jangseung/spec')).loadProject(fake.root),
}));

import { createSession, getSnapshot, listServiceSelection, resumeSession, stopSession } from './sessions';

let root: string;
const saved = {
  mode: process.env.JANGSEUNG_MODE,
  sessions: process.env.JANGSEUNG_SESSIONS_DIR,
  projectsState: process.env.JANGSEUNG_PROJECTS_STATE_DIR,
  secret: process.env.JANGSEUNG_SECRET_PAYMENT_KEY,
};

async function git(cwd: string, ...args: string[]): Promise<string> {
  const { stdout } = await execFileAsync('git', ['-C', cwd, '-c', 'user.name=test', '-c', 'user.email=test@example.com', ...args]);
  return stdout.trim();
}

const webOnly = `version: 1
name: reloadproj
services:
  web: { source: managed, template: nextjs, path: web, port: 3000, preview: browser }
review:
  auto: false
`;
const webAndApi = `version: 1
name: reloadproj
services:
  web: { source: managed, template: nextjs, path: web, port: 3000, preview: browser }
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi }
review:
  auto: false
`;
const webWithSecret = `version: 1
name: reloadproj
services:
  web: { source: managed, template: nextjs, path: web, port: 3000, preview: browser }
secrets:
  PAYMENT_KEY: { services: [web] }
review:
  auto: false
`;
const composeWeb = 'services:\n  web: { build: ./web }\n';
const composeWebAndApi = 'services:\n  web: { build: ./web }\n  api: { build: ./api }\n';

/** studio.yaml·compose.yaml을 git에 커밋한 원본 저장소 */
async function setupRepo(studioYaml: string): Promise<void> {
  const source = path.join(root, 'project');
  await execFileAsync('git', ['init', '-q', '-b', 'main', source]);
  await mkdir(path.join(source, 'web'), { recursive: true });
  await writeFile(path.join(source, 'web/page.tsx'), 'export default function Page() { return null; }\n');
  await writeFile(path.join(source, 'studio.yaml'), studioYaml);
  await writeFile(path.join(source, 'compose.yaml'), composeWeb);
  await git(source, 'add', '-A');
  await git(source, 'commit', '-q', '-m', 'init');
  fake.root = source;
}

beforeEach(async () => {
  fake.created.length = 0;
  root = await mkdtemp(path.join(tmpdir(), 'b-studio-resume-reload-'));
  process.env.JANGSEUNG_MODE = 'api';
  process.env.JANGSEUNG_AUTH = 'none';
  process.env.JANGSEUNG_SESSIONS_DIR = path.join(root, 'sessions');
  // 실제 ~/.cache/b-studio/projects를 건드리지 않도록 시험 전용 폴더로 돌린다
  process.env.JANGSEUNG_PROJECTS_STATE_DIR = path.join(root, 'projects-state');
  delete process.env.JANGSEUNG_SECRET_PAYMENT_KEY;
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
    ['JANGSEUNG_SESSIONS_DIR', saved.sessions],
    ['JANGSEUNG_PROJECTS_STATE_DIR', saved.projectsState],
    ['JANGSEUNG_SECRET_PAYMENT_KEY', saved.secret],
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

describe('다시 켜기는 남은 변경을 버린 뒤 다시 읽은 프로젝트로만 만든다(#1856)', () => {
  it('작업 복사본에만 더한(커밋하지 않은) 서비스는 새 샌드박스·스냅샷·서비스 선택에 쓰이지 않는다', async () => {
    await setupRepo(webOnly);
    const id = (await createSession('reloadproj', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    await stopSession(id);
    expect(getSnapshot(id)?.status).toBe('stopped');

    // 끝내지 못한 요청이 게이트를 거치지 않고 서비스 api를 더했다(studio.yaml·compose·소스)
    await mkdir(path.join(workDir, 'api'), { recursive: true });
    await writeFile(path.join(workDir, 'api/Main.java'), 'class Main {}\n');
    await writeFile(path.join(workDir, 'studio.yaml'), webAndApi);
    await writeFile(path.join(workDir, 'compose.yaml'), composeWebAndApi);
    fake.created.length = 0;

    await resumeSession(id);
    // 버리기가 실제로 돌았다(작업 복사본은 마지막 체크포인트다)
    expect(await readFile(path.join(workDir, 'studio.yaml'), 'utf8')).toBe(webOnly);
    // 새 샌드박스는 체크포인트 쪽 서비스만으로 만든다
    expect(fake.created).toEqual([{ managed: ['web'], secrets: [] }]);
    expect(getSnapshot(id)!.services.map((service) => service.name)).toEqual(['web']);
    expect(listServiceSelection(id).map((service) => service.name)).not.toContain('api');
    expect(await waitForSettled(id)).toBe('ready');
    await stopSession(id).catch(() => {});
  }, 30_000);

  it('버린 뒤의 프로젝트가 확인에 걸리면 샌드박스를 만들지 않고 멈춘 채 거절하며, 글에 서버 경로를 싣지 않는다', async () => {
    // 체크포인트의 studio.yaml은 시크릿 PAYMENT_KEY를 선언한다. 만들 때만 값이 있다
    await setupRepo(webWithSecret);
    process.env.JANGSEUNG_SECRET_PAYMENT_KEY = 'pk_test_0123456789';
    const id = (await createSession('reloadproj', 'kim', 'copy')).id;
    expect(await waitForSettled(id)).toBe('ready');
    const { workDir } = getSnapshot(id)!;
    await stopSession(id);
    delete process.env.JANGSEUNG_SECRET_PAYMENT_KEY;

    // 끝내지 못한 요청이 작업 복사본에서만 시크릿 선언을 지웠다: 버리기 전에 읽으면 확인을 통과한다
    await writeFile(path.join(workDir, 'studio.yaml'), webOnly);
    fake.created.length = 0;

    let error: { status?: number; message: string } | undefined;
    await resumeSession(id).catch((caught: unknown) => {
      error = caught as { status?: number; message: string };
    });
    expect(error).toMatchObject({ status: 409 });
    expect(error!.message).toContain('멈춘 채');
    expect(error!.message).not.toContain(workDir);
    expect(error!.message).not.toContain(root);
    // 새 샌드박스는 만들지 않았고 세션은 멈춘 채다
    expect(fake.created).toEqual([]);
    expect(getSnapshot(id)?.status).toBe('stopped');
    // 버린 변경은 버려졌고(작업 복사본은 체크포인트), 보관본에 남았다
    expect(await readFile(path.join(workDir, 'studio.yaml'), 'utf8')).toBe(webWithSecret);
    const backupDir = path.join(workDir, '.git', 'b-studio', 'discarded');
    const backups = await readdir(backupDir);
    expect(backups).toHaveLength(1);
    expect(await readFile(path.join(backupDir, backups[0]!, 'changes.patch'), 'utf8')).toContain('-  PAYMENT_KEY');

    // 값을 다시 넣으면 이어서 켤 수 있다(이어받는 중 표시가 남지 않았다)
    process.env.JANGSEUNG_SECRET_PAYMENT_KEY = 'pk_test_0123456789';
    await resumeSession(id);
    expect(fake.created).toEqual([{ managed: ['web'], secrets: ['PAYMENT_KEY'] }]);
    expect(await waitForSettled(id)).toBe('ready');
    await stopSession(id).catch(() => {});
  }, 30_000);
});
