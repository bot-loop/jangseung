import { lstat, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import type { LoadedProject } from '@jangseung/spec';
import { afterEach, describe, expect, it } from 'vitest';
import { GENERATED_DOCKERFILE, syncSystemPackages } from './system-packages-sync';

const made: string[] = [];

async function tempProjectRoot(): Promise<string> {
  const root = await mkdtemp(path.join(tmpdir(), 'b-studio-syspkg-'));
  made.push(root);
  return root;
}

afterEach(async () => {
  await Promise.all(made.splice(0).map((dir) => rm(dir, { recursive: true, force: true })));
});

const NODE_DOCKERFILE = ['FROM node:22-bookworm-slim', '', 'WORKDIR /workspace', 'EXPOSE 3000', ''].join('\n');
const SPRING_DOCKERFILE = ['FROM eclipse-temurin:21-jdk', '', 'WORKDIR /workspace', 'EXPOSE 8080', ''].join('\n');

function fakeProject(root: string, managed: LoadedProject['managed']): LoadedProject {
  return { root, managed } as unknown as LoadedProject;
}

describe('syncSystemPackages(도그푸딩 마찰 113, ADR-137)', () => {
  it('studio.yaml의 systemPackages를 Dockerfile.b-studio에 반영한다', async () => {
    const root = await tempProjectRoot();
    await mkdir(path.join(root, 'commerce'), { recursive: true });
    await writeFile(path.join(root, 'commerce', GENERATED_DOCKERFILE), SPRING_DOCKERFILE);
    const project = fakeProject(root, [['commerce', { source: 'managed', template: 'spring-boot', path: 'commerce', port: 8080, preview: 'openapi', systemPackages: ['ffmpeg'] } as never]]);

    const changed = await syncSystemPackages(project, ['commerce']);

    expect(changed).toEqual(['commerce/Dockerfile.b-studio']);
    const written = await readFile(path.join(root, 'commerce', GENERATED_DOCKERFILE), 'utf8');
    expect(written).toContain('RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg');
  });

  it('path가 "."인 루트 서비스도 올바른 자리에 쓴다', async () => {
    const root = await tempProjectRoot();
    await writeFile(path.join(root, GENERATED_DOCKERFILE), NODE_DOCKERFILE);
    const project = fakeProject(root, [['web', { source: 'managed', template: 'nextjs', path: '.', port: 3000, preview: 'browser', systemPackages: ['imagemagick'] } as never]]);

    const changed = await syncSystemPackages(project, ['web']);

    expect(changed).toEqual([GENERATED_DOCKERFILE]);
    const written = await readFile(path.join(root, GENERATED_DOCKERFILE), 'utf8');
    expect(written).toContain('imagemagick');
  });

  it('services로 넘기지 않은(다시 띄우지 않는) 서비스는 건드리지 않는다', async () => {
    const root = await tempProjectRoot();
    await mkdir(path.join(root, 'commerce'), { recursive: true });
    await writeFile(path.join(root, 'commerce', GENERATED_DOCKERFILE), SPRING_DOCKERFILE);
    const project = fakeProject(root, [['commerce', { source: 'managed', template: 'spring-boot', path: 'commerce', port: 8080, preview: 'openapi', systemPackages: ['ffmpeg'] } as never]]);

    const changed = await syncSystemPackages(project, []); // 아무 서비스도 다시 안 띄움

    expect(changed).toEqual([]);
    const untouched = await readFile(path.join(root, 'commerce', GENERATED_DOCKERFILE), 'utf8');
    expect(untouched).toBe(SPRING_DOCKERFILE);
  });

  it('jangseung이 만든 Dockerfile이 없는 서비스(직접 쓴 Dockerfile)는 건드리지 않는다', async () => {
    const root = await tempProjectRoot();
    await mkdir(path.join(root, 'commerce'), { recursive: true });
    // Dockerfile.b-studio가 아예 없음 — 사용자가 직접 다른 이름의 Dockerfile을 쓰는 경우
    const project = fakeProject(root, [['commerce', { source: 'managed', template: 'spring-boot', path: 'commerce', port: 8080, preview: 'openapi', systemPackages: ['ffmpeg'] } as never]]);

    await expect(syncSystemPackages(project, ['commerce'])).resolves.toEqual([]);
  });

  it('systemPackages를 선언하지 않은 서비스는 바꾸지 않는다(변경 없음)', async () => {
    const root = await tempProjectRoot();
    await writeFile(path.join(root, GENERATED_DOCKERFILE), NODE_DOCKERFILE);
    const project = fakeProject(root, [['web', { source: 'managed', template: 'nextjs', path: '.', port: 3000, preview: 'browser' } as never]]);

    expect(await syncSystemPackages(project, ['web'])).toEqual([]);
    expect(await readFile(path.join(root, GENERATED_DOCKERFILE), 'utf8')).toBe(NODE_DOCKERFILE);
  });

  it('선언을 지우면 이미 설치된 블록도 지워진다(재현 가능 — 선언이 유일한 출처)', async () => {
    const root = await tempProjectRoot();
    await writeFile(path.join(root, GENERATED_DOCKERFILE), NODE_DOCKERFILE);
    const withFfmpeg = fakeProject(root, [['web', { source: 'managed', template: 'nextjs', path: '.', port: 3000, preview: 'browser', systemPackages: ['ffmpeg'] } as never]]);
    await syncSystemPackages(withFfmpeg, ['web']);
    expect(await readFile(path.join(root, GENERATED_DOCKERFILE), 'utf8')).toContain('ffmpeg');

    const withoutPackages = fakeProject(root, [['web', { source: 'managed', template: 'nextjs', path: '.', port: 3000, preview: 'browser', systemPackages: [] } as never]]);
    await syncSystemPackages(withoutPackages, ['web']);

    expect(await readFile(path.join(root, GENERATED_DOCKERFILE), 'utf8')).toBe(NODE_DOCKERFILE);
  });

  it('모르는 베이스 이미지 계열은 조용히 넘어가지 않고 예외를 던진다(호출부가 재시작 실패로 다룬다)', async () => {
    const root = await tempProjectRoot();
    await writeFile(path.join(root, GENERATED_DOCKERFILE), 'FROM rust:1-slim\nWORKDIR /workspace\n');
    const project = fakeProject(root, [['web', { source: 'managed', template: 'nextjs', path: '.', port: 3000, preview: 'browser', systemPackages: ['ffmpeg'] } as never]]);

    await expect(syncSystemPackages(project, ['web'])).rejects.toThrow(/패키지 계열/);
  });

  const webWithFfmpeg = ['web', { source: 'managed', template: 'nextjs', path: 'web', port: 3000, preview: 'browser', systemPackages: ['ffmpeg'] } as never] as LoadedProject['managed'][number];

  it.each([
    ['Dockerfile 자리', 'web/Dockerfile.b-studio', 'Dockerfile.b-studio'],
    ['서비스 폴더', 'web', ''],
  ])('%s가 프로젝트 밖을 가리키는 링크면 그 너머를 고치지 않고 예외를 던진다', async (_name, place, target) => {
    const [root, outside] = [await tempProjectRoot(), await tempProjectRoot()];
    const victim = path.join(outside, GENERATED_DOCKERFILE);
    await writeFile(victim, NODE_DOCKERFILE);
    await mkdir(path.dirname(path.join(root, place)), { recursive: true });
    await symlink(path.join(outside, target), path.join(root, place));

    await expect(syncSystemPackages(fakeProject(root, [webWithFfmpeg]), ['web'])).rejects.toThrow('web/Dockerfile.b-studio: 프로젝트 밖을 가리키는 링크라 고치지 않았습니다');
    expect(await readFile(victim, 'utf8')).toBe(NODE_DOCKERFILE);
  });

  it('밖을 가리키는 링크여도 고칠 것이 없으면 그대로 지나간다', async () => {
    const [root, outside] = [await tempProjectRoot(), await tempProjectRoot()];
    await writeFile(path.join(outside, GENERATED_DOCKERFILE), NODE_DOCKERFILE);
    await symlink(outside, path.join(root, 'web'));
    const project = fakeProject(root, [['web', { source: 'managed', template: 'nextjs', path: 'web', port: 3000, preview: 'browser' } as never]]);

    expect(await syncSystemPackages(project, ['web'])).toEqual([]);
  });

  it('프로젝트 안을 가리키는 상대 링크는 전처럼 그 파일을 고치고 링크는 남긴다', async () => {
    const root = await tempProjectRoot();
    for (const dir of ['web', 'shared']) await mkdir(path.join(root, dir));
    await writeFile(path.join(root, 'shared', GENERATED_DOCKERFILE), NODE_DOCKERFILE);
    await symlink(`../shared/${GENERATED_DOCKERFILE}`, path.join(root, 'web', GENERATED_DOCKERFILE));

    expect(await syncSystemPackages(fakeProject(root, [webWithFfmpeg]), ['web'])).toEqual(['web/Dockerfile.b-studio']);
    expect(await readFile(path.join(root, 'shared', GENERATED_DOCKERFILE), 'utf8')).toContain('ffmpeg');
    expect((await lstat(path.join(root, 'web', GENERATED_DOCKERFILE))).isSymbolicLink()).toBe(true);
  });
});
