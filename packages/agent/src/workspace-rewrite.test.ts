import { mkdir, mkdtemp, readFile, rename, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const hook = vi.hoisted(() => ({ afterResolve: undefined as (() => Promise<void>) | undefined }));
// 실제 위치를 본 직후에 자리를 바꿔, 확인과 쓰기 사이의 틈을 고정한다
vi.mock('node:fs/promises', async (importOriginal) => {
  const actual = await importOriginal<typeof import('node:fs/promises')>();
  const realpath = async (file: string) => {
    const real = await actual.realpath(file);
    if (file.endsWith('.yaml')) await hook.afterResolve?.();
    return real;
  };
  return { ...actual, realpath };
});

import { rewriteProjectFile } from './workspace';

describe('rewriteProjectFile: 실제 위치를 본 뒤에 바뀌어도 링크를 따라가지 않는다', () => {
  let base = '';
  const at = (relative: string) => path.join(base, relative);

  beforeEach(async () => {
    base = await mkdtemp(path.join(tmpdir(), 'b-studio-rewrite-'));
    for (const dir of ['project/config', 'outside']) await mkdir(at(dir), { recursive: true });
    await writeFile(at('project/config/a.yaml'), '안\n');
    await writeFile(at('outside/a.yaml'), '밖\n');
  });
  afterEach(async () => {
    hook.afterResolve = undefined;
    await rm(base, { recursive: true, force: true });
  });

  it.each([
    ['파일', 'project/config/a.yaml', 'outside/a.yaml'],
    ['상위 폴더', 'project/config', 'outside'],
  ])('%s가 밖을 가리키는 링크로 바뀌면 쓰지 않고 던진다', async (_name, place, target) => {
    hook.afterResolve = async () => {
      await rename(at(place), at('moved'));
      await symlink(at(target), at(place));
    };
    await expect(rewriteProjectFile(at('project'), 'config/a.yaml', '새 글\n')).rejects.toThrow('config/a.yaml: 연 파일이 프로젝트 밖에 있습니다');
    expect(await readFile(at('outside/a.yaml'), 'utf8')).toBe('밖\n');
  });
});
