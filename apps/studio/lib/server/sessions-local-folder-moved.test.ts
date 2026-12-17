import { mkdir, mkdtemp, readFile, readdir, rename, rm, symlink, writeFile } from 'node:fs/promises';
import { execFile } from 'node:child_process';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import type { Sandbox } from '@jangseung/sandbox';
import type { StudioEvent } from '@/lib/studio-events';
import { afterAll, beforeEach, describe, expect, it, vi } from 'vitest';

/**
 * 내 폴더 세션을 만든 뒤 사용자 폴더 자리가 다른 저장소(B)를 가리키는 링크·파일로 바뀌거나 없어지면(#1885), 체크포인트로 되돌리기가
 * B를 reset·clean하지 않고 실패로 알리는지 실제 sessions.ts로 본다. 가짜는 샌드박스(Docker)와 세션 터미널(CLI)뿐이다. 임시 폴더만 쓴다.
 */
const fake = vi.hoisted(() => ({ root: '', failRestart: false, restartGate: undefined as Promise<void> | undefined }));

vi.mock('@jangseung/sandbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@jangseung/sandbox')>();
  const sandbox = {
    id: 'studio-pinned-folder-fake',
    name: 'fake',
    async start() {
      return [];
    },
    async restart(service: string) {
      // 되살린 변경이 이번에는 게이트를 통과하지 못하는 상황을 흉내 낸다(fake.failRestart)
      // 서비스가 기동하는 데 오래 걸리는 상황(Spring Boot)을 흉내 낸다(fake.restartGate)
      if (fake.restartGate) await fake.restartGate;
      if (fake.failRestart) throw new Error('재시작 실패(테스트)');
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
  return { ...actual, providerFromEnv: () => ({ name: 'fake', isolation: undefined, create: async () => sandbox }) };
});

vi.mock('./projects', () => ({
  findProject: async () => (await import('@jangseung/spec')).loadProject(fake.root),
}));

vi.mock('./session-terminal', async () => (await import('./test-support/session-terminal-stub')).sessionTerminalStub());

import { createSession, getSnapshot, restoreCheckpoint, resumeSession, stopSession, subscribe } from './sessions';

const execFileAsync = promisify(execFile);
const MOVED = '내 폴더가 세션을 만들 때의 자리에 없습니다';
const saved = { mode: process.env.JANGSEUNG_MODE, auth: process.env.JANGSEUNG_AUTH, sessions: process.env.JANGSEUNG_SESSIONS_DIR };
let base: string;

beforeEach(async () => {
  base = await mkdtemp(path.join(tmpdir(), 'b-studio-pinned-folder-'));
  process.env.JANGSEUNG_MODE = 'api';
  process.env.JANGSEUNG_AUTH = 'none';
  process.env.JANGSEUNG_SESSIONS_DIR = path.join(base, 'sessions');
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
  for (const [key, value] of [['JANGSEUNG_MODE', saved.mode], ['JANGSEUNG_AUTH', saved.auth], ['JANGSEUNG_SESSIONS_DIR', saved.sessions]] as const) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
});

const STUDIO_YAML = `version: 1
name: pinproj
services:
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi }
workflow:
  required: [plan, implement, run, contract_check, checkpoint]
review:
  auto: false
`;

async function git(cwd: string, ...args: string[]): Promise<void> {
  await execFileAsync('git', ['-C', cwd, '-c', 'user.name=t', '-c', 'user.email=t@example.com', ...args]);
}

async function snapshotDir(dir: string): Promise<Record<string, string>> {
  const out: Record<string, string> = {};
  for (const name of (await readdir(dir)).filter((entry) => entry !== '.git').sort()) out[name] = await readFile(path.join(dir, name), 'utf8').catch(() => '(not a file)');
  out['api/src/Order.java'] = await readFile(path.join(dir, 'api/src/Order.java'), 'utf8').catch(() => '(none)');
  return out;
}

async function waitFor<T>(what: string, predicate: () => T | undefined): Promise<T> {
  const started = Date.now();
  for (;;) {
    const value = predicate();
    if (value !== undefined) return value;
    if (Date.now() - started > 10_000) throw new Error(`${what}이(가) 오지 않았습니다`);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

/** 내 폴더 세션을 만들고 체크포인트 둘(세션 시작, 직접 고친 뒤 남긴 것)을 둔다. 되돌릴 대상은 첫 체크포인트다 */
async function openLocal(): Promise<{ id: string; a: string; b: string; events: StudioEvent[]; first: string; stateDir: string }> {
  const a = path.join(base, 'a');
  const b = path.join(base, 'b');
  await mkdir(path.join(a, 'api/src'), { recursive: true });
  await writeFile(path.join(a, 'studio.yaml'), STUDIO_YAML);
  await writeFile(path.join(a, 'compose.yaml'), 'services:\n  api: { build: ./api }\n');
  await writeFile(path.join(a, 'api/src/Order.java'), 'class Order {}\n');
  fake.root = a;
  await mkdir(b);
  await git(b, 'init', '-q');
  await mkdir(path.join(b, 'api/src'), { recursive: true });
  await writeFile(path.join(b, 'studio.yaml'), STUDIO_YAML);
  await writeFile(path.join(b, 'compose.yaml'), 'services:\n  api: { build: ./api }\n');
  await writeFile(path.join(b, 'api/src/Order.java'), 'class Order { /* B */ }\n');
  await writeFile(path.join(b, 'tracked.txt'), 'B committed\n');
  await git(b, 'add', '-A');
  await git(b, 'commit', '-q', '-m', 'b');
  await writeFile(path.join(b, 'tracked.txt'), 'B edited by user\n');
  await writeFile(path.join(b, 'api/src/Order.java'), 'class Order { /* B edited */ }\n');
  await writeFile(path.join(b, 'untracked.txt'), 'B untracked\n');
  const id = (await createSession('pinproj', 'kim', 'local')).id;
  await waitFor('세션 준비', () => (getSnapshot(id)?.status === 'ready' ? true : undefined));
  const live = (globalThis as unknown as { __bStudio: { sessions: Map<string, { checkpoints: { commit: (m: string, b?: string, o?: unknown) => Promise<unknown>; list: () => Promise<unknown[]> }; snapshot: { checkpoints: unknown[] } }> } }).__bStudio.sessions.get(id)!;
  const first = getSnapshot(id)!.checkpoints[0]!.sha;
  await writeFile(path.join(a, 'api/src/Order.java'), 'class Order { String memo; }\n');
  await live.checkpoints.commit('직접 수정 시험', undefined, {});
  live.snapshot.checkpoints = await live.checkpoints.list();
  const events: StudioEvent[] = [];
  subscribe(id, (event) => events.push(event));
  await writeFile(path.join(a, 'api/src/Order.java'), 'class Order { String memo; int n; }\n');
  return { id, a, b, events, first, stateDir: (getSnapshot(id) as unknown as { stateDir: string }).stateDir };
}

const swaps: Record<string, (a: string, b: string) => Promise<void>> = {
  '링크로 바뀜': async (a, b) => {
    await rename(a, `${a}.moved`);
    await symlink(b, a);
  },
  '파일로 바뀜': async (a) => {
    await rename(a, `${a}.moved`);
    await writeFile(a, 'now a file');
  },
  '없어짐': async (a) => {
    await rename(a, `${a}.moved`);
  },
};

describe('내 폴더 자리가 바뀐 세션의 체크포인트 되돌리기(#1885)', () => {
  for (const [name, swap] of Object.entries(swaps)) {
    it(`${name}: 되돌리기가 실패로 알리고 B를 건드리지 않는다`, async () => {
      const w = await openLocal();
      try {
        const before = await snapshotDir(w.b);
        await swap(w.a, w.b);
        restoreCheckpoint(w.id, w.first);
        const failed = await waitFor('restore_failed', () => w.events.find((event) => event.type === 'restore_failed'));
        expect(failed.type === 'restore_failed' && failed.error).toContain(MOVED);
        expect(await snapshotDir(w.b)).toEqual(before);
      } finally {
        await stopSession(w.id).catch(() => {});
      }
    }, 30_000);
  }

  it('자리가 그대로면 되돌리기가 된다', async () => {
    const w = await openLocal();
    try {
      restoreCheckpoint(w.id, w.first);
      await waitFor('restored', () => w.events.find((event) => event.type === 'restored'));
      expect(await readFile(path.join(w.a, 'api/src/Order.java'), 'utf8')).toBe('class Order {}\n');
    } finally {
      await stopSession(w.id).catch(() => {});
    }
  }, 30_000);

  /** 서버가 꺼진 사이 자리가 바뀌는 것을 흉내 낸다: 세션을 멈추고, 자리를 바꾼 뒤, 이어서 작업한다. 이어받은 세션에서 첫 체크포인트로 되돌리기를 부른다 */
  async function resumeThenRestore(w: Awaited<ReturnType<typeof openLocal>>, between: () => Promise<void>): Promise<{ events: StudioEvent[]; before: Record<string, string>; refused: string }> {
    await stopSession(w.id);
    const before = await snapshotDir(w.b);
    await between();
    const events: StudioEvent[] = [];
    // 이어서 작업 자체가 폴더 자리 확인에 걸려 거절될 수 있다(체크포인트를 남기는 단계). 그것도 거절이다
    const refused = await resumeSession(w.id).then(() => '', (error: unknown) => String((error as Error).message));
    if (refused === '') {
      await waitFor('세션 준비', () => (getSnapshot(w.id)?.status === 'ready' ? true : undefined));
      subscribe(w.id, (event) => events.push(event));
      restoreCheckpoint(w.id, w.first);
      await waitFor('되돌리기 결과', () => events.find((event) => event.type === 'restore_failed' || event.type === 'restored'));
    }
    return { events, before, refused };
  }
  const toLink = (w: Awaited<ReturnType<typeof openLocal>>) => async () => {
    await rename(w.a, `${w.a}.moved`);
    await symlink(w.b, w.a);
  };
  const failedText = (r: { events: StudioEvent[]; refused: string }) => r.refused + r.events.map((event) => (event.type === 'restore_failed' ? event.error : '')).join('');

  it('(가) 서버가 꺼진 사이 자리가 링크로 바뀌었다가 이어서 작업해도 되돌리기가 거절되고 B가 그대로다', async () => {
    const w = await openLocal();
    try {
      const result = await resumeThenRestore(w, toLink(w));
      const before = result.before;
      expect(failedText(result)).toContain(MOVED);
      expect(await snapshotDir(w.b)).toEqual(before);
    } finally {
      await stopSession(w.id).catch(() => {});
    }
  }, 30_000);

  it('(나) 기억 파일이 없는 옛 세션: 자리가 링크면 거절하고 B가 그대로다', async () => {
    const w = await openLocal();
    try {
      await stopSession(w.id);
      await rm(path.join(w.stateDir, '.git', 'jangseung-local-folder-real'));
      const result = await resumeThenRestore(w, toLink(w));
      const before = result.before;
      expect(failedText(result)).toContain(MOVED);
      expect(await snapshotDir(w.b)).toEqual(before);
    } finally {
      await stopSession(w.id).catch(() => {});
    }
  }, 30_000);

  it('(다) 기억 파일이 없는 옛 세션: 진짜 폴더면 되돌리기가 된다', async () => {
    const w = await openLocal();
    try {
      await stopSession(w.id);
      await rm(path.join(w.stateDir, '.git', 'jangseung-local-folder-real'));
      const { events } = await resumeThenRestore(w, async () => {});
      expect(events.some((event) => event.type === 'restored')).toBe(true);
      expect(await readFile(path.join(w.a, 'api/src/Order.java'), 'utf8')).toBe('class Order {}\n');
    } finally {
      await stopSession(w.id).catch(() => {});
    }
  }, 30_000);

  for (const [name, content] of [['빈 값', ''], ['상대 경로', 'relative/path']] as const) {
    it(`(라) 기억 파일이 깨졌으면(${name}) 거절한다`, async () => {
      const w = await openLocal();
      try {
        const result = await resumeThenRestore(w, async () => {
          await writeFile(path.join(w.stateDir, '.git', 'jangseung-local-folder-real'), content);
        });
        expect(failedText(result)).toContain(MOVED);
        expect(await readFile(path.join(w.a, 'api/src/Order.java'), 'utf8')).toContain('int n');
      } finally {
        await stopSession(w.id).catch(() => {});
      }
    }, 30_000);
  }

  it('(라) 기억 파일을 읽지 못하면(폴더가 자리를 차지함) 거절한다', async () => {
    const w = await openLocal();
    try {
      const result = await resumeThenRestore(w, async () => {
        await rm(path.join(w.stateDir, '.git', 'jangseung-local-folder-real'));
        await mkdir(path.join(w.stateDir, '.git', 'jangseung-local-folder-real'));
      });
      expect(failedText(result)).toContain(MOVED);
      expect(await readFile(path.join(w.a, 'api/src/Order.java'), 'utf8')).toContain('int n');
    } finally {
      await stopSession(w.id).catch(() => {});
    }
  }, 30_000);

  it('(마) 정상으로 이어서 작업하면 되돌리기가 된다', async () => {
    const w = await openLocal();
    try {
      const { events } = await resumeThenRestore(w, async () => {});
      expect(events.some((event) => event.type === 'restored')).toBe(true);
      expect(await readFile(path.join(w.a, 'api/src/Order.java'), 'utf8')).toBe('class Order {}\n');
    } finally {
      await stopSession(w.id).catch(() => {});
    }
  }, 30_000);
});
