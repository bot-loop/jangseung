import { lstat, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const fake = vi.hoisted(() => ({ root: '' }));
vi.mock('./sessions', () => ({
  exploreQaBackendFor: () => ({ projectRoot: `${fake.root}/project` }),
  sessionStateDir: () => `${fake.root}/state`,
}));

import { EXPLORE_QA_RUN_FILE, writeExploreQaRunFile } from './explore-qa-run-file';
import { saveExploreQaRun } from './explore-qa-runs';

const YAML = 'version: 1\nname: demo # 이름\nworkflow:\n  pageChecks:\n    - { service: web, path: / }\n';

describe('탐색형 QA 실행을 studio.yaml에 저장한다', () => {
  const at = (relative: string) => path.join(fake.root, relative);

  beforeEach(async () => {
    fake.root = await mkdtemp(path.join(tmpdir(), 'explore-qa-save-'));
    await mkdir(at('project/config'), { recursive: true });
    await writeExploreQaRunFile(at(`state/${EXPLORE_QA_RUN_FILE}`), {
      id: 'explore-1',
      service: 'web',
      goal: { goal: '주문 화면을 본다', startPath: '/orders' },
      status: 'done',
      actions: [{ index: 1, tool: 'qa_navigate', input: { path: '/orders' }, ok: true, newDiagnosticsCount: 0, url: 'http://127.0.0.1:1/orders', at: 1 }],
      findings: [],
      expectedRejections: [],
      texts: [],
      startedAt: 1,
      finishedAt: 2,
    });
  });
  afterEach(() => rm(fake.root, { recursive: true, force: true }));

  it('주석을 남긴 채 화면 확인 하나를 더한다', async () => {
    await writeFile(at('project/studio.yaml'), YAML);
    expect(await saveExploreQaRun('s1', { service: 'web' })).toMatchObject({ path: 'studio.yaml' });
    expect(await readFile(at('project/studio.yaml'), 'utf8')).toMatch(/name: demo # 이름[\s\S]*path: \/orders/);
  });

  it('studio.yaml이 프로젝트 밖을 가리키는 링크면 그 너머를 고치지 않고 거절한다', async () => {
    await writeFile(at('outside.yaml'), YAML);
    await symlink(at('outside.yaml'), at('project/studio.yaml'));
    await expect(saveExploreQaRun('s1', { service: 'web' })).rejects.toThrow('studio.yaml: 프로젝트 밖을 가리키는 링크라 고치지 않았습니다');
    expect(await readFile(at('outside.yaml'), 'utf8')).toBe(YAML);
  });

  it('프로젝트 안을 가리키는 상대 링크면 그 파일에 저장하고 링크는 남긴다', async () => {
    await writeFile(at('project/config/studio.yaml'), YAML);
    await symlink('config/studio.yaml', at('project/studio.yaml'));
    await saveExploreQaRun('s1', { service: 'web' });
    expect(await readFile(at('project/config/studio.yaml'), 'utf8')).toContain('/orders');
    expect((await lstat(at('project/studio.yaml'))).isSymbolicLink()).toBe(true);
  });
});
