import { chmod, lstat, mkdir, mkdtemp, readdir, readFile, readlink, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { copyProject } from './copy-project';

// Rust의 같은 시험: crates/jangseung-server/src/engine/workdir_files.rs
describe('git이 아닌 프로젝트 복사: 링크는 git으로 복제한 것과 같다', () => {
  let base = '';
  const at = (relative: string) => path.join(base, relative);

  beforeEach(async () => {
    base = await realpath(await mkdtemp(path.join(tmpdir(), 'b-studio-copy-')));
    for (const dir of ['src/app/deep', 'src/node_modules/x', 'dest', 'outside']) await mkdir(at(dir), { recursive: true });
    await writeFile(at('src/app/a.txt'), '원본\n');
    await writeFile(at('outside/o.txt'), '밖\n');
  });
  afterEach(() => rm(base, { recursive: true, force: true }));

  const copied = (name: string) => readlink(at(`dest/${name}`));

  it('상대 링크는 글자 그대로 옮긴다(끊긴 것, 밖이나 빠지는 폴더를 가리키는 것도)', async () => {
    const links = { rel: 'app/a.txt', dir: 'app', dangling: 'nope', out: '../outside/o.txt', lib: 'node_modules/x', 'app/deep/up': '../a.txt' };
    for (const [name, target] of Object.entries(links)) await symlink(target, at(`src/${name}`));
    await copyProject(at('src'), at('dest'));
    for (const [name, target] of Object.entries(links)) expect(await copied(name), name).toBe(target);
    expect((await readdir(at('dest'))).sort()).toEqual(['app', 'dangling', 'dir', 'lib', 'out', 'rel']);
  });

  it('원본 안을 가리키는 절대 링크만 복사본의 같은 자리로 바꾼다', async () => {
    const links: Array<[string, string, string]> = [
      ['abs', at('src/app/a.txt'), at('dest/app/a.txt')],
      ['root', at('src'), at('dest')],
      ['gone', at('src/nope/x'), at('dest/nope/x')],
      ['dots', `${at('outside')}/../src/app`, at('dest/app')],
      ['out', at('outside/o.txt'), at('outside/o.txt')],
      ['out-gone', at('outside/nope'), at('outside/nope')],
      ['sibling', at('src2/a.txt'), at('src2/a.txt')],
      ['escape', `${at('src')}/../outside/o.txt`, `${at('src')}/../outside/o.txt`],
    ];
    for (const [name, target] of links) await symlink(target, at(`src/${name}`));
    await copyProject(at('src'), at('dest'));
    for (const [name, , want] of links) expect(await copied(name), name).toBe(want);
  });

  it('같은 원본을 다른 이름으로 적은 절대 링크도 바꾼다. 밖의 링크가 원본을 가리키는 것은 따라가 보지 않는다', async () => {
    await symlink(at('src'), at('alias'));
    await symlink(at('src/app'), at('outside/current'));
    await symlink(at('alias/app/a.txt'), at('src/by-alias'));
    await symlink(at('alias/nope/x'), at('src/by-alias-gone'));
    await symlink(at('outside/current'), at('src/through'));
    await copyProject(at('src'), at('dest'));
    expect([await copied('by-alias'), await copied('by-alias-gone'), await copied('through')]).toEqual([at('dest/app/a.txt'), at('dest/nope/x'), at('outside/current')]);

    // 부르는 쪽이 준 원본 경로의 상위 폴더가 링크여도 같다
    await rm(at('dest'), { recursive: true });
    await mkdir(at('dest'));
    await symlink(at('src/app/a.txt'), at('src/by-real'));
    await symlink(at('outside'), at('src/linked'));
    await symlink(at('src/linked/o.txt'), at('src/by-linked'));
    await symlink(base, at('up'));
    await copyProject(at('up/src'), at('dest'));
    expect([await copied('by-real'), await copied('by-linked')]).toEqual([at('dest/app/a.txt'), at('dest/linked/o.txt')]);
  });

  it('복사본의 링크에 써도 원본은 그대로다', async () => {
    await symlink('app/a.txt', at('src/rel'));
    await symlink(at('src/app/a.txt'), at('src/abs'));
    await copyProject(at('src'), at('dest'));
    for (const name of ['rel', 'abs']) {
      await writeFile(at(`dest/${name}`), `${name}\n`);
      expect(await readFile(at('dest/app/a.txt'), 'utf8')).toBe(`${name}\n`);
    }
    expect(await readFile(at('src/app/a.txt'), 'utf8')).toBe('원본\n');
  });

  it('쓰기를 막은 폴더 안의 링크도 옮기고 권한 비트를 지킨다', async () => {
    await symlink(at('src/app/a.txt'), at('src/app/deep/abs'));
    await chmod(at('src/app/deep'), 0o555);
    await copyProject(at('src'), at('dest'));
    expect(await copied('app/deep/abs')).toBe(at('dest/app/a.txt'));
    expect((await lstat(at('dest/app/deep'))).mode & 0o777).toBe(0o555);
    for (const dir of ['src', 'dest']) await chmod(at(`${dir}/app/deep`), 0o755);
  });
});
