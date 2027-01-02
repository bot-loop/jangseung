import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

/** fsync가 불린 순간의 폴더를 보고(dir이 있을 때), 고른 오류로 답한다 */
const sync = vi.hoisted(() => ({ calls: [] as Array<Record<string, string>>, code: undefined as string | undefined, dir: '' }));

async function onSync(): Promise<void> {
  const fs = await vi.importActual<typeof import('node:fs')>('node:fs');
  noteSync(fs);
}

function noteSync(fs: Pick<typeof import('node:fs'), 'readdirSync' | 'readFileSync'>): void {
  if (sync.dir) sync.calls.push(Object.fromEntries(fs.readdirSync(sync.dir).map((name) => [name.endsWith('.tmp') ? 'temp' : name, fs.readFileSync(path.join(sync.dir, name), 'utf8')])));
  if (sync.code) throw Object.assign(new Error(sync.code), { code: sync.code });
}

vi.mock('node:fs', async (original) => {
  const fs = await original<typeof import('node:fs')>();
  return { ...fs, fsyncSync: () => noteSync(fs) };
});
vi.mock('node:fs/promises', async (original) => {
  const fs = await original<typeof import('node:fs/promises')>();
  return { ...fs, open: async (...args: Parameters<typeof fs.open>) => Object.assign(await fs.open(...args), { sync: onSync }) };
});

const { setAsideBroken, writeDurable, writeDurableSync } = await import('./durable-write');

let dir: string;
let file: string;
beforeEach(() => {
  dir = mkdtempSync(path.join(tmpdir(), 'durable-'));
  file = path.join(dir, 'f.json');
  Object.assign(sync, { calls: [], code: undefined, dir });
});
afterEach(() => rmSync(dir, { recursive: true, force: true }));

describe.each([
  ['동기', async (...args: Parameters<typeof writeDurableSync>) => writeDurableSync(...args)],
  ['비동기', writeDurable],
])('갑자기 꺼져도 남는 쓰기(ADR-388), %s', (_name, write) => {
  it('새 내용을 다 쓴 임시 파일을 디스크에 내린 뒤에 이름을 바꾼다', async () => {
    writeFileSync(file, '앞');
    await write(file, '뒤');
    // 디스크에 내리는 순간 새 내용은 임시 파일에 다 있고, 제자리에는 아직 앞 내용이 있다
    expect(sync.calls).toEqual([{ 'f.json': '앞', temp: '뒤' }]);
    expect(readFileSync(file, 'utf8')).toBe('뒤');
    expect(readdirSync(dir)).toEqual(['f.json']);
  });

  it('디스크에 내리지 못하면 던지고, 앞 파일을 남기고, 임시 파일을 치운다', async () => {
    writeFileSync(file, '앞');
    for (const code of ['EIO', 'ENOSPC']) {
      sync.code = code;
      await expect(write(file, '뒤')).rejects.toThrow(code);
      expect(readFileSync(file, 'utf8')).toBe('앞');
      expect(readdirSync(dir)).toEqual(['f.json']);
    }
  });

  it('fsync를 받지 않는 파일 시스템에서는 그대로 쓴다', async () => {
    for (const code of ['EINVAL', 'ENOTSUP', 'EOPNOTSUPP', 'ENOSYS']) {
      sync.code = code;
      await write(file, code);
      expect(readFileSync(file, 'utf8')).toBe(code);
    }
  });

  it('이름을 바꾸지 못하면 임시 파일을 치운다', async () => {
    mkdirSync(path.join(file, 'x'), { recursive: true });
    sync.dir = '';
    await expect(write(file, '뒤')).rejects.toThrow();
    expect(readdirSync(dir)).toEqual(['f.json']);
  });

  it('권한을 주면 umask와 상관없이 그 값이고, 목적지가 링크면 링크 자체를 갈아 끼운다', async () => {
    const target = path.join(dir, 'target');
    writeFileSync(target, '그대로');
    symlinkSync(target, file);
    const before = process.umask(0o277);
    try {
      await write(file, '비밀', { mode: 0o600 });
    } finally {
      process.umask(before);
    }
    expect(statSync(file).mode & 0o777).toBe(0o600);
    expect(readFileSync(target, 'utf8')).toBe('그대로');
  });

  it('같은 파일에 함께 써도 서로의 임시 파일을 건드리지 않는다', async () => {
    sync.dir = '';
    await Promise.all(Array.from({ length: 20 }, (_, at) => write(file, `v${at}`)));
    expect(readFileSync(file, 'utf8')).toMatch(/^v\d+$/);
    expect(readdirSync(dir)).toEqual(['f.json']);
  });
});

it('깨진 파일을 옆으로 옮기고 그 경로를 준다. 없으면 던진다', () => {
  writeFileSync(file, '{깨짐');
  expect(setAsideBroken(file)).toBe(`${file}.broken`);
  expect(readFileSync(`${file}.broken`, 'utf8')).toBe('{깨짐');
  expect(() => setAsideBroken(file)).toThrow();
});
