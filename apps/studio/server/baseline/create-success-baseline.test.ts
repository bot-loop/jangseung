import { readdir } from 'node:fs/promises';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import { createWorld, photoText, startFrontTarget, startNodeTarget, startRustTarget, type Target, type World } from './harness';
import { baselinePath, readBaseline } from './run-scenario';
import { assertWorldIsolated, createSuccessScenarios, runCreateSuccessScenario, SuccessDriver } from './create-success-scenarios';

/**
 * 세션 만들기 성공 길의 기준 사진(ADR-263, #1541). 사진(`__baselines__/create-success-*.json`)은 Node 서버(앞단 + Node)가 낸 값으로 고정하고,
 * 같은 시나리오를 Rust 엔진(`--engine rust`, Node 없음)에 돌려 **같은 사진 파일과 글자까지 같아야** 통과한다. Rust 엔진은 건너뛰는 길이 없다.
 * 좁은 대상(작업 복사본·내 폴더 방식 + 기본 계정 + claude-code, 라우트는 늘 지연 기동)만 견준다. 그 밖의 요청은 Node는 만들고 Rust 엔진은 아무것도 만들기 전에 501이라 사진으로 견줄 수 없다:
 * 아래 두 번째 시험이 Rust 엔진만 돌려 501과 "아무것도 만들어지지 않음"을 본다.
 * Node 쪽 사진을 새로 만들거나 갱신하는 것은 `pnpm test:baseline:update`다. 그때도 Rust 엔진은 방금 쓴 사진과 견준다.
 */
const startNode: (world: World) => Promise<Target> = process.env.STUDIO_BASELINE_TARGET === 'node' ? startNodeTarget : startFrontTarget;

describe('세션 만들기의 성공 시나리오', () => {
  it('시나리오 이름은 하나씩이고 create-success-로 시작한다', () => {
    const names = createSuccessScenarios.map((scenario) => scenario.name);
    expect(new Set(names).size).toBe(names.length);
    for (const name of names) expect(name).toMatch(/^create-success-[a-z-]+$/);
  });

  describe.each(createSuccessScenarios.map((scenario) => [scenario.name, scenario] as const))('%s', (_name, scenario) => {
    it(
      `${scenario.covers}`,
      async ({ expect }) => {
        const node = await runCreateSuccessScenario(scenario, startNode);
        await expect(photoText(node)).toMatchFileSnapshot(baselinePath(scenario.name));

        const rust = await runCreateSuccessScenario(scenario, startRustTarget);
        // Rust 엔진의 사진은 Node 서버가 낸 사진 파일과 같아야 한다
        expect(photoText(rust)).toBe(await readBaseline(scenario.name));
      },
      360_000,
    );
  });
});

describe('좁은 대상이 아닌 만들기(Rust 엔진만)', () => {
  it(
    '첫 요청과 함께 만드는 내 폴더 방식·다른 AI·계정 지정은 아무것도 만들기 전에 501이고 세션 폴더·임시 폴더·설정 파일·docker 호출이 하나도 늘지 않는다',
    async () => {
      const world = await createWorld({});
      let target: Target | undefined;
      try {
        assertWorldIsolated(world);
        // 원본을 믿은 설정 파일이 있어도 쓰지 않는다
        const config = `${JSON.stringify({ projects: { [world.projectRoot]: { hasTrustDialogAccepted: true } } }, null, 2)}\n`;
        const { writeFile, readFile } = await import('node:fs/promises');
        await writeFile(path.join(world.home, '.claude.json'), config);
        target = await startRustTarget(world);
        const driver = new SuccessDriver(target.origin, world);
        const requests: Array<[string, Record<string, unknown>]> = [
          // 내 폴더 방식의 일반 만들기는 옮겼다(ADR-351, `create-success-local`). 첫 요청과 함께 만들기는 터미널을 열어야 해서 아직 501이다
          ['첫 요청과 함께 만드는 내 폴더 방식', { workspace: 'local', route: 'direct', backend: 'claude-code', request: '안녕', terminal: true }],
          ['다른 AI', { backend: 'codex' }],
          ['계정 지정', { accountId: 'claude-code' }],
        ];
        // codex는 허용 목록에 없으면 400이다: 이 시험의 세계는 서버 모드(claude-code)만 허용한다. 허용한 서버에서 따로 본다
        for (const [step, extra] of requests) {
          await driver.post(step, { projectId: world.projectId, ...extra });
          const last = driver.exchanges.at(-1)!;
          if (step === '다른 AI') expect([400, 501]).toContain(last.status);
          else expect(last.status).toBe(501);
          expect(JSON.stringify(last.body)).not.toContain(world.root);
        }
        expect(await readdir(world.sessionsDir)).toEqual([]);
        expect((await readdir(path.join(world.root, 'tmp'))).filter((name) => name.startsWith('b-studio-'))).toEqual([]);
        expect(await readFile(path.join(world.home, '.claude.json'), 'utf8')).toBe(config);
        expect(await world.dockerCalls()).toEqual([]);
      } finally {
        await target?.stop();
        await world.cleanup();
      }
    },
    120_000,
  );
});
