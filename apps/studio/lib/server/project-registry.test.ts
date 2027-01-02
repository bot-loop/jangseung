import { execFile } from 'node:child_process';
import { lstat, mkdir, mkdtemp, readdir, readFile, readlink, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { CheckpointStore } from '@jangseung/agent';
import { afterEach, describe, expect, it } from 'vitest';
import { excludeFromGit, generatedFilePaths, readRegistry, registerFolder, relinkFolder, unregisterProject, writeGeneratedFile } from './project-registry';

const roots: string[] = [];
afterEach(async () => {
  await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

/** 등록 항목 count개가 든 projects.json 하나. 등록 파일 쓰기(임시 파일)를 직접 겨눈다 */
async function registryFile(count: number): Promise<{ file: string; ids: string[] }> {
  const root = await mkdtemp(path.join(tmpdir(), 'b-studio-registry-'));
  roots.push(root);
  const file = path.join(root, 'projects.json');
  const ids = Array.from({ length: count }, (_, index) => `p-${index}`);
  const projects = ids.map((id) => ({ id, path: `/tmp/${id}`, addedAt: '2026-01-01T00:00:00.000Z' }));
  await writeFile(file, `${JSON.stringify({ version: 1, projects }, null, 2)}\n`);
  return { file, ids };
}

describe('등록 파일 쓰기(임시 이름이 프로세스마다 겹치지 않는다)', () => {
  it('같은 파일에 동시에 여러 번 쓰면 임시 이름이 겹치지 않아 모두 성공하고, 남은 .tmp 없이 뺀 것이 모두 반영된다', async () => {
    const { file, ids } = await registryFile(30);

    // 옛 이름(`${file}.<pid>.tmp`)이면 같은 임시 파일에 겹쳐 써 rename이 ENOENT로 실패한다
    await expect(Promise.all(ids.map((id) => unregisterProject(id, file)))).resolves.toBeDefined();

    expect((await readdir(path.dirname(file))).filter((name) => name.endsWith('.tmp'))).toEqual([]);
    // 읽기-고치기-쓰기가 한 줄로 서므로 앞의 빼기를 뒤의 쓰기가 되살리지 않는다
    expect(await readRegistry(file)).toEqual([]);
  });
});

describe('생성 파일 이름 경계(제품 경로를 막지 않는다)', () => {
  it('generatedFilePaths가 내는 이름은 체크포인트가 거부하지 않는다', async () => {
    const root = await mkdtemp(path.join(tmpdir(), 'b-studio-generated-'));
    roots.push(root);
    await mkdir(path.join(root, 'apps/web'), { recursive: true });
    for (const file of ['studio.yaml', 'compose.b-studio.yaml', 'Dockerfile.b-studio', 'apps/web/Dockerfile.b-studio']) {
      await writeFile(path.join(root, file), 'generated\n');
    }

    // 실제로 내는 이름: studio.yaml·compose.b-studio.yaml·루트/한 단계/두 단계의 Dockerfile.b-studio
    expect(await generatedFilePaths(root)).toEqual(['studio.yaml', 'compose.b-studio.yaml', 'Dockerfile.b-studio', 'apps/web/Dockerfile.b-studio']);

    const store = new CheckpointStore(root, { excludedFiles: (projectRoot) => generatedFilePaths(projectRoot) });
    await expect(store.init()).resolves.toBeDefined();
    await writeFile(path.join(root, 'studio.yaml'), 'changed\n');
    await expect(store.discard()).resolves.toBeDefined();
  });
});

describe('생성 파일 이름 경계(링크 폴더를 따라가지 않는다)', () => {
  it('링크 폴더 아래의 Dockerfile.b-studio는 내지 않는다', async () => {
    const root = await mkdtemp(path.join(tmpdir(), 'b-studio-link-'));
    const outside = await mkdtemp(path.join(tmpdir(), 'b-studio-link-out-'));
    roots.push(root, outside);
    await mkdir(path.join(outside, 'web'), { recursive: true });
    await writeFile(path.join(outside, 'web', 'Dockerfile.b-studio'), 'outside\n');
    // 프로젝트 안의 apps는 프로젝트 밖 폴더를 가리키는 링크다
    await symlink(outside, path.join(root, 'apps'));

    expect(await generatedFilePaths(root)).toEqual([]);
  });
});

describe('만들 파일의 자리(일반 파일이 아니면 쓰지 않는다)', () => {
  const NEXT_APP = { 'package.json': JSON.stringify({ name: 'shop', dependencies: { next: '16.0.0', react: '19.0.0' }, scripts: { dev: 'next dev' } }), 'app/page.tsx': 'export default () => null;\n' };

  /** 등록할 수 있는 폴더 `shop`과 그 옆의 등록 파일 자리 */
  async function world(): Promise<{ root: string; shop: string; registry: string }> {
    const root = await realpath(await mkdtemp(path.join(tmpdir(), 'b-studio-place-')));
    roots.push(root);
    const shop = path.join(root, 'shop');
    await mkdir(path.join(shop, 'app'), { recursive: true });
    for (const [name, text] of Object.entries(NEXT_APP)) await writeFile(path.join(shop, name), text);
    return { root, shop, registry: path.join(root, 'projects.json') };
  }

  /** 폴더 아래의 모든 항목(경로 → 내용) */
  async function tree(root: string): Promise<Record<string, string>> {
    const out: Record<string, string> = {};
    for (const name of (await readdir(root, { recursive: true })).sort()) {
      const file = path.join(root, name);
      const info = await lstat(file);
      out[name] = info.isSymbolicLink() ? `링크 ${await readlink(file)}` : info.isFile() ? await readFile(file, 'utf8') : info.isDirectory() ? '폴더' : '그 밖';
    }
    return out;
  }

  const refusal = (name: string) => ({ status: 400, message: `${name}이(가) 링크이거나 일반 파일이 아니라 쓰지 않았습니다. 지운 뒤 다시 여세요` });

  it.each([
    ['compose.b-studio.yaml', true],
    ['compose.b-studio.yaml', false],
    ['Dockerfile.b-studio', true],
    ['Dockerfile.b-studio', false],
    ['studio.yaml', false],
  ])('%s 자리가 링크면(가리키는 곳이 있음: %s) 하나도 쓰지 않는다', async (name, exists) => {
    const { root, shop, registry } = await world();
    if (exists) await writeFile(path.join(root, 'other'), '다른 파일');
    await symlink(path.join(root, 'other'), path.join(shop, name));
    const before = await tree(root);
    await expect(registerFolder(shop, new Set(), registry)).rejects.toMatchObject(refusal(name));
    expect(await tree(root)).toEqual(before);
  });

  it('자리가 파이프면 멈추지 않고 거절한다', async () => {
    const { root, shop, registry } = await world();
    await promisify(execFile)('mkfifo', [path.join(shop, 'Dockerfile.b-studio')]);
    const before = await tree(root);
    await expect(registerFolder(shop, new Set(), registry)).rejects.toMatchObject(refusal('Dockerfile.b-studio'));
    expect(await tree(root)).toEqual(before);
  });

  it('자리가 폴더면 앞의 파일도 쓰지 않는다', async () => {
    const { root, shop, registry } = await world();
    await mkdir(path.join(shop, 'Dockerfile.b-studio'));
    const before = await tree(root);
    await expect(registerFolder(shop, new Set(), registry)).rejects.toThrow(/^EISDIR: /);
    expect(await tree(root)).toEqual(before);
  });

  it('다시 잇기도 같고 등록을 그대로 둔다', async () => {
    const { root, shop, registry } = await world();
    await writeFile(path.join(root, 'other'), '다른 파일');
    await symlink(path.join(root, 'other'), path.join(shop, 'compose.b-studio.yaml'));
    await writeFile(registry, JSON.stringify({ version: 1, projects: [{ id: 'shop', path: path.join(root, 'old'), addedAt: '' }] }));
    const before = await tree(root);
    await expect(relinkFolder('shop', shop, { assertAllowed: async () => {}, file: registry })).rejects.toMatchObject(refusal('compose.b-studio.yaml'));
    expect(await tree(root)).toEqual(before);
  });

  it('본 뒤에 자리가 바뀌어도 여는 순간 링크를 따라가거나 사용자 파일을 덮어쓰지 않는다', async () => {
    const { root, shop } = await world();
    await writeFile(path.join(root, 'other'), '다른 파일');
    await symlink(path.join(root, 'other'), path.join(shop, 'compose.b-studio.yaml'));
    await writeFile(path.join(shop, 'studio.yaml'), '사용자 파일');
    const before = await tree(root);
    await expect(writeGeneratedFile(shop, { path: 'compose.b-studio.yaml', content: 'x' })).rejects.toMatchObject(refusal('compose.b-studio.yaml'));
    await expect(writeGeneratedFile(shop, { path: 'studio.yaml', content: 'x' })).rejects.toThrow('studio.yaml이 이미 있습니다. 새로 고침한 뒤 다시 여세요');
    expect(await tree(root)).toEqual(before);
  });

  it.each([
    ['web', 'web/Dockerfile.b-studio'],
    ['apps/web', 'apps/web/Dockerfile.b-studio'],
    ['linked', 'linked/web/Dockerfile.b-studio'],
  ])('본 뒤에 상위 폴더 %s가 링크로 바뀌어도 그 너머에 쓰지 않는다', async (link, file) => {
    const { root, shop } = await world();
    await mkdir(path.join(root, 'outside/web'), { recursive: true });
    await mkdir(path.join(shop, 'apps'));
    await symlink(path.join(root, 'outside'), path.join(shop, link));
    const before = await tree(root);
    await expect(writeGeneratedFile(shop, { path: file, content: 'x' })).rejects.toMatchObject(refusal(file));
    expect(await tree(root)).toEqual(before);
  });

  it('쓸 수 없는 폴더의 오류 글은 fs의 것과 같다', async () => {
    const { shop } = await world();
    await mkdir(path.join(shop, 'locked'), { mode: 0o555 });
    for (const [file, want] of [['locked/Dockerfile.b-studio', 'EACCES: permission denied'], ['gone/Dockerfile.b-studio', 'ENOENT: no such file or directory']] as const) {
      await expect(writeGeneratedFile(shop, { path: file, content: 'x' })).rejects.toThrow(`${want}, open '${path.join(shop, file)}'`);
    }
  });

  it('본 뒤에 파이프로 바뀐 자리에서 멈추지 않고, 전에 만든 파일은 통째로 바꾼다', async () => {
    const { shop } = await world();
    await promisify(execFile)('mkfifo', [path.join(shop, 'Dockerfile.b-studio')]);
    await expect(writeGeneratedFile(shop, { path: 'Dockerfile.b-studio', content: 'x' })).rejects.toMatchObject(refusal('Dockerfile.b-studio'));
    await writeFile(path.join(shop, 'compose.b-studio.yaml'), '전에 만든 더 긴 글\n'.repeat(10));
    await writeGeneratedFile(shop, { path: 'compose.b-studio.yaml', content: '새 글\n' });
    expect(await readFile(path.join(shop, 'compose.b-studio.yaml'), 'utf8')).toBe('새 글\n');
  });

  // 압축 파일로 받은 폴더에는 `.git`도 들어올 수 있다. 무시 목록의 자리가 링크면 사용자의 다른 파일에 줄을 더하게 된다
  it.each([
    ['.git/info/exclude', 'rc'],
    ['.git/info/exclude', 'none'],
    ['.git/info', ''],
    ['.git', ''],
  ])('%s가 밖의 %j을(를) 가리키는 링크면 무시 목록을 쓰지 않고 등록한다', async (place, target) => {
    const { root, shop, registry } = await world();
    await mkdir(path.join(root, 'outside'));
    await writeFile(path.join(root, 'outside/rc'), '사용자의 다른 파일\n');
    await mkdir(path.dirname(path.join(shop, place)), { recursive: true });
    await symlink(path.join(root, 'outside', target), path.join(shop, place));
    const before = await tree(path.join(root, 'outside'));

    expect(await registerFolder(shop, new Set(), registry)).toMatchObject({ created: true, excluded: false, written: ['studio.yaml', 'compose.b-studio.yaml', 'Dockerfile.b-studio'] });
    expect(await tree(path.join(root, 'outside'))).toEqual(before);
  });

  it('무시 목록이 링크여도 줄이 이미 있으면 뺀 것으로 본다', async () => {
    const { root, shop } = await world();
    await writeFile(path.join(root, 'shared'), '/studio.yaml\n');
    await mkdir(path.join(shop, '.git/info'), { recursive: true });
    await symlink(path.join(root, 'shared'), path.join(shop, '.git/info/exclude'));

    expect(await excludeFromGit(shop, ['studio.yaml'])).toBe(true);
    expect(await readFile(path.join(root, 'shared'), 'utf8')).toBe('/studio.yaml\n');
  });
});
