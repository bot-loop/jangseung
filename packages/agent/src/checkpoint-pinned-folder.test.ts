import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, readFile, readdir, rename, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CheckpointStore } from './checkpoints';

/**
 * 내 폴더 방식(작업 트리가 사용자 폴더, 저장소는 따로)에서 사용자 폴더 자리가 만든 뒤에 링크·파일로 바뀌거나 없어지면(#1885)
 * 지우거나 되돌리는 효과가 그 자리 너머를 건드리지 않는지 본다. 임시 폴더만 쓴다. 폴더 A가 세션의 폴더, B는 링크가 가리킬 다른 저장소다.
 */
vi.setConfig({ testTimeout: 60_000 });

const execFileAsync = promisify(execFile);
const MOVED = '내 폴더가 세션을 만들 때의 자리에 없습니다';

let base: string;
const saved = { global: process.env.GIT_CONFIG_GLOBAL, nosystem: process.env.GIT_CONFIG_NOSYSTEM };

beforeEach(async () => {
  base = await mkdtemp(path.join(tmpdir(), 'checkpoint-pinned-folder-'));
  await writeFile(path.join(base, 'global.gitconfig'), '');
  process.env.GIT_CONFIG_GLOBAL = path.join(base, 'global.gitconfig');
  process.env.GIT_CONFIG_NOSYSTEM = '1';
});

afterEach(async () => {
  for (const [key, value] of [['GIT_CONFIG_GLOBAL', saved.global], ['GIT_CONFIG_NOSYSTEM', saved.nosystem]] as const) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
  await rm(base, { recursive: true, force: true }).catch(() => {});
});

async function git(cwd: string, ...args: string[]): Promise<string> {
  const { stdout } = await execFileAsync('git', ['-C', cwd, '-c', 'user.name=t', '-c', 'user.email=t@example.com', ...args]);
  return stdout.trim();
}

interface World {
  a: string;
  b: string;
  store: CheckpointStore;
  first: string;
}

/** A: 세션의 사용자 폴더(저장소 없음, 추적 파일 하나가 체크포인트에 있다). B: 따로 있는 저장소(추적 파일 하나가 고쳐져 있고 추적 안 된 파일이 있다) */
async function world(): Promise<World> {
  const a = path.join(base, 'a');
  const b = path.join(base, 'b');
  await mkdir(a);
  await mkdir(b);
  await writeFile(path.join(a, 'mine.txt'), 'A original\n');
  await git(b, 'init', '-q');
  await writeFile(path.join(b, 'tracked.txt'), 'B committed\n');
  await git(b, 'add', '-A');
  await git(b, 'commit', '-q', '-m', 'b');
  await writeFile(path.join(b, 'tracked.txt'), 'B edited by user\n');
  await writeFile(path.join(b, 'untracked.txt'), 'B untracked\n');
  const store = new CheckpointStore(a, { gitDir: path.join(base, 'state', '.git'), pinWorkTree: true });
  const first = (await store.init('세션 시작 (내 폴더)')).sha;
  await writeFile(path.join(a, 'mine.txt'), 'A pending edit\n');
  return { a, b, store, first };
}

/** 부른 결과를 글로 돌려준다(성공이면 'ok'). B가 그대로인지 먼저 보려고 거절 확인을 뒤로 둔다 */
async function attempt(call: () => Promise<unknown>): Promise<string> {
  return call().then(() => 'ok', (error: unknown) => String(error instanceof Error ? error.message : error));
}

async function snapshotB(b: string): Promise<Record<string, string>> {
  const out: Record<string, string> = {};
  for (const name of (await readdir(b)).filter((entry) => entry !== '.git').sort()) out[name] = await readFile(path.join(b, name), 'utf8');
  return out;
}

const swaps: Record<string, (w: World) => Promise<void>> = {
  '링크로 바뀜': async (w) => {
    await rename(w.a, `${w.a}.moved`);
    await symlink(w.b, w.a);
  },
  '파일로 바뀜': async (w) => {
    await rename(w.a, `${w.a}.moved`);
    await writeFile(w.a, 'now a file');
  },
  '없어짐': async (w) => {
    await rename(w.a, `${w.a}.moved`);
  },
};

describe('내 폴더 자리가 바뀌면 되돌리기·버리기가 그 자리 너머를 건드리지 않는다(#1885)', () => {
  for (const [name, swap] of Object.entries(swaps)) {
    it(`${name}: commit·commitPaths는 거절한다`, async () => {
      const w = await world();
      await swap(w);
      expect(await attempt(() => w.store.commit('요청: 시험', undefined, { allowEmpty: true }))).toContain(MOVED);
      expect(await attempt(() => w.store.commitPaths(['mine.txt'], '직접 수정'))).toContain(MOVED);
    });

    it(`${name}: discard는 거절하고 B의 파일이 그대로다`, async () => {
      const w = await world();
      const before = await snapshotB(w.b);
      await swap(w);
      const outcome = await attempt(() => w.store.discard());
      expect(await snapshotB(w.b)).toEqual(before);
      expect(outcome).toContain(MOVED);
    });

    it(`${name}: restore는 거절하고 B의 파일이 그대로다`, async () => {
      const w = await world();
      const before = await snapshotB(w.b);
      await swap(w);
      const outcome = await attempt(() => w.store.restore(w.first));
      expect(await snapshotB(w.b)).toEqual(before);
      expect(outcome).toContain(MOVED);
    });

    it(`${name}: restoreRememberedHead는 거절하고 B의 파일이 그대로다`, async () => {
      const w = await world();
      const before = await snapshotB(w.b);
      const state = await w.store.headState();
      await swap(w);
      const outcome = await attempt(() => w.store.restoreRememberedHead({ branch: state.branch ?? 'x', lastCheckpoint: w.first }));
      expect(await snapshotB(w.b)).toEqual(before);
      expect(outcome).toContain(MOVED);
    });
  }

  it('자리가 그대로면 discard가 변경을 버린다', async () => {
    const w = await world();
    const result = await w.store.discard();
    expect(result.files).toContain('mine.txt');
    expect(await readFile(path.join(w.a, 'mine.txt'), 'utf8')).toBe('A original\n');
  });

  it('자리가 그대로면 restore가 체크포인트로 되돌린다', async () => {
    const w = await world();
    await w.store.restore(w.first);
    expect(await readFile(path.join(w.a, 'mine.txt'), 'utf8')).toBe('A original\n');
  });

  it('만들 때 실제 경로를 읽지 못했으면(없는 폴더로 만듦) 늘 거절한다', async () => {
    const ghost = new CheckpointStore(path.join(base, 'ghost'), { gitDir: path.join(base, 'ghost-git', '.git'), pinWorkTree: true });
    await expect(ghost.discard()).rejects.toThrow(MOVED);
  });

  it('pinWorkTree를 주지 않은 작업 복사본 방식은 그대로 동작한다', async () => {
    const copy = path.join(base, 'copy');
    await mkdir(copy);
    await writeFile(path.join(copy, 'f.txt'), 'one\n');
    const store = new CheckpointStore(copy);
    await store.init('시작');
    await writeFile(path.join(copy, 'f.txt'), 'two\n');
    await store.discard();
    expect(await readFile(path.join(copy, 'f.txt'), 'utf8')).toBe('one\n');
  });
});
