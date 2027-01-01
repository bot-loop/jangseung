import { mkdir, mkdtemp, readdir, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { overlayGeneratedFiles } from './project-registry';

const roots: string[] = [];
afterEach(async () => {
  await Promise.all(roots.splice(0).map((dir) => rm(dir, { recursive: true, force: true })));
});

async function tempDir(): Promise<string> {
  const dir = await mkdtemp(path.join(tmpdir(), 'b-studio-overlay-'));
  roots.push(dir);
  return dir;
}

describe('overlayGeneratedFiles', () => {
  it('두 단계 아래 서비스(apps/web, commerce/consumer-app)의 Dockerfile.b-studio도 세션 복사본에 넣는다', async () => {
    const source = await tempDir();
    const copy = await tempDir();
    await mkdir(path.join(copy, '.git', 'info'), { recursive: true });
    for (const relative of ['studio.yaml', 'compose.b-studio.yaml', 'commerce/Dockerfile.b-studio', 'apps/web/Dockerfile.b-studio', 'commerce/consumer-app/Dockerfile.b-studio']) {
      await mkdir(path.dirname(path.join(source, relative)), { recursive: true });
      await writeFile(path.join(source, relative), `# ${relative}\n`);
    }
    // 건너뛸 폴더 안의 같은 이름 파일은 서비스가 아니다
    await mkdir(path.join(source, 'apps', 'web', 'node_modules', 'pkg'), { recursive: true });
    await writeFile(path.join(source, 'apps', 'web', 'node_modules', 'Dockerfile.b-studio'), 'x');

    const copied = await overlayGeneratedFiles(source, copy, copy);

    expect(copied.sort()).toEqual(
      ['apps/web/Dockerfile.b-studio', 'commerce/Dockerfile.b-studio', 'commerce/consumer-app/Dockerfile.b-studio', 'compose.b-studio.yaml', 'studio.yaml'].sort(),
    );
    expect(await readFile(path.join(copy, 'apps/web/Dockerfile.b-studio'), 'utf8')).toBe('# apps/web/Dockerfile.b-studio\n');
    const exclude = await readFile(path.join(copy, '.git', 'info', 'exclude'), 'utf8');
    // Dockerfile.b-studio는 경로 없는 패턴 한 줄로 모든 깊이를 무시한다
    expect(exclude.split('\n')).toContain('Dockerfile.b-studio');
  });

  const refusal = (file: string) => ({ status: 400, message: `${file}을(를) 세션 폴더에 넣지 않았습니다. 커밋된 내용에서 그 자리나 상위 폴더가 링크입니다. 링크를 지우고 커밋한 뒤 다시 시작하세요` });

  it.each([
    ['그 자리가 끊긴 링크', 'compose.b-studio.yaml', 'compose.b-studio.yaml', 'planted'],
    ['상위 폴더가 링크', 'apps/web/Dockerfile.b-studio', 'apps/web', ''],
    ['그 위 폴더가 링크', 'apps/web/Dockerfile.b-studio', 'apps', ''],
  ])('복사본에서 %s면 링크 너머에 쓰지 않고 거절한다', async (_name, file, place, target) => {
    const [source, copy, outside] = [await tempDir(), await tempDir(), await tempDir()];
    await mkdir(path.join(copy, '.git', 'info'), { recursive: true });
    await mkdir(path.dirname(path.join(source, file)), { recursive: true });
    await writeFile(path.join(source, file), 'x\n');
    await mkdir(path.dirname(path.join(copy, place)), { recursive: true });
    await symlink(path.join(outside, target), path.join(copy, place));

    await expect(overlayGeneratedFiles(source, copy, copy)).rejects.toMatchObject(refusal(file));
    expect(await readdir(outside)).toEqual([]);
  });

  it('모노레포의 프로젝트 폴더 자체가 링크여도 저장소 밖에 쓰지 않는다', async () => {
    const [source, copy, outside] = [await tempDir(), await tempDir(), await tempDir()];
    await mkdir(path.join(copy, '.git', 'info'), { recursive: true });
    await writeFile(path.join(source, 'studio.yaml'), 'x\n');
    await symlink(outside, path.join(copy, 'web'));

    await expect(overlayGeneratedFiles(source, path.join(copy, 'web'), copy)).rejects.toMatchObject(refusal('studio.yaml'));
    expect(await readdir(outside)).toEqual([]);
  });

  it('저장소 안을 가리키는 링크로 이미 있는 파일은 그대로 두고, 생성물과 같은 이름의 상위 폴더 아래에도 넣는다', async () => {
    const [source, copy] = [await tempDir(), await tempDir()];
    const project = path.join(copy, 'build', 'shop');
    await mkdir(path.join(copy, '.git', 'info'), { recursive: true });
    await mkdir(path.join(project, 'config'), { recursive: true });
    await writeFile(path.join(project, 'config', 'studio.yaml'), '커밋된 설정\n');
    await symlink('config/studio.yaml', path.join(project, 'studio.yaml'));
    for (const file of ['studio.yaml', 'compose.b-studio.yaml']) await writeFile(path.join(source, file), 'x\n');

    expect(await overlayGeneratedFiles(source, project, copy)).toEqual(['compose.b-studio.yaml']);
    expect(await readFile(path.join(project, 'studio.yaml'), 'utf8')).toBe('커밋된 설정\n');
    expect(await readFile(path.join(project, 'compose.b-studio.yaml'), 'utf8')).toBe('x\n');
    expect(await readFile(path.join(copy, '.git', 'info', 'exclude'), 'utf8')).toContain('/build/shop/compose.b-studio.yaml\n');
  });
});
