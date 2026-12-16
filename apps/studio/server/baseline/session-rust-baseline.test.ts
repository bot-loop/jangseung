import { describe, expect, it } from 'vitest';
import { photoText, startRustTarget } from './harness';
import { readBaseline, runScenario } from './run-scenario';
import { agentScenarios, deskScenarios, terminalScenarios, type Scenario } from './scenarios';

/**
 * 세션 기준 사진(`session-baseline.test.ts`)의 시나리오를 Rust 엔진(`--engine rust`, Node 없음)에도 돌린다(H8d).
 * 사진(`__baselines__/<이름>.json`)은 Node 서버(앞단 + Node)가 낸 값 그대로다. Rust 엔진의 사진은 **그 파일과 글자까지 같아야** 통과한다. 이 시험은 사진을 만들지도 고치지도 않는다.
 *
 * 범위는 claude-code + 이 컴퓨터 방식(`JANGSEUNG_TERMINAL=host`)이다. 훅 node는 `startRustTarget`이 이 시험을 돌리는 node의 실제 경로를 `JANGSEUNG_HOOK_NODE`로 준다(Node 대상의 환경은 그대로다).
 *
 * Rust 엔진에 아직 없는 것이 필요하거나 사진이 갈리는 시나리오는 `EXCLUDED`에 이름·이유·맡은 조각을 적어 뺀다. 목록의 이름이 실제 시나리오에 없으면 시험이 실패하고(아래 첫 시험),
 * 목록에 없는 시나리오는 전부 돈다. 빠진 시나리오가 조용히 늘지 않게 한다.
 * `kind: 'missing'`은 엔진에 그 기능·라우트가 아직 없는 것, `kind: 'diff'`는 같은 입력에 사진이 갈리는 것(후속 이슈 필요)이다.
 */
interface Exclusion {
  kind: 'missing' | 'diff';
  /** 사진이 갈리거나 돌 수 없는 까닭(사진 diff 요지 + 원인) */
  reason: string;
  /** 맡은 조각 */
  piece: string;
}

const EXCLUDED: Record<string, Exclusion> = {
  // 사진이 갈리는 것(`kind: 'diff'`)은 지금 없다. 파일 감시(`files_changed`·`fileRevision`) 차이로 빠져 있던 18개는 파일 감시를 옮겨(ADR-346) 모두 돌린다

  // ── 엔진에 아직 없어 돌 수 없는 것 ──
  'terminal-local-workspace-platform-failure': { kind: 'missing', reason: '로컬 방식(workspace: local) 세션 만들기가 501이다', piece: '로컬 방식 만들기' },
  'desk-rules-first-request-pass': { kind: 'missing', reason: '규칙으로 고르기(route: rules)는 501이다(규칙 파일을 읽고 후보마다 CLI 로그인을 확인하는 판정을 옮기지 않았다). 직접 고르기의 첫 요청 인자로 만들기(T9)는 있다', piece: '규칙으로 고르기' },
  'desk-stop-resume-turn': { kind: 'missing', reason: '다시 켜기(POST /api/sessions/:id/resume)가 없어 501이고 resumed 이벤트가 오지 않는다', piece: '다시 켜기 라우트(조각 미정)' },
  'desk-stop-while-running': { kind: 'missing', reason: '다시 켜기(POST /api/sessions/:id/resume)가 없어 501이고 resumed 이벤트가 오지 않는다', piece: '다시 켜기 라우트(조각 미정)' },
  'fleet-terminal-two-candidates': { kind: 'missing', reason: 'Fleet 만들기가 없어 501이다(agentScenarios)', piece: 'Fleet' },
  'task-plan-terminal-two-lanes': { kind: 'missing', reason: '작업 분해 만들기가 없어 501이다(agentScenarios)', piece: '작업 분해' },
};

const all: Scenario[] = [...terminalScenarios, ...deskScenarios, ...agentScenarios];
const included = all.filter((scenario) => !(scenario.name in EXCLUDED));

describe('Rust 대상 시나리오 목록', () => {
  it('제외 목록의 이름은 모두 실제 시나리오에 있고, 시나리오 이름은 겹치지 않는다', () => {
    const names = all.map((scenario) => scenario.name);
    expect(new Set(names).size).toBe(names.length);
    expect(Object.keys(EXCLUDED).filter((name) => !names.includes(name))).toEqual([]);
    // 제외 항목은 이유와 맡은 조각을 비우지 않는다
    for (const [name, entry] of Object.entries(EXCLUDED)) {
      expect(entry.reason.length, name).toBeGreaterThan(10);
      expect(entry.piece.length, name).toBeGreaterThan(1);
    }
  });

  it('돌리는 시나리오와 뺀 시나리오를 합치면 전부이고, 돌리는 것이 하나 이상 있다', () => {
    expect(included.length).toBeGreaterThan(0);
    expect(included.length + Object.keys(EXCLUDED).length).toBe(all.length);
  });
});

describe.concurrent('Rust 엔진이 Node 사진과 같은 사진을 내는 세션 시나리오', () => {
  for (const scenario of included) {
    it(
      `${scenario.name}: ${scenario.covers}`,
      async ({ expect }) => {
        const snapshot = await runScenario(scenario, startRustTarget);
        expect(snapshot.docker).toMatchObject({ unknown: [] });
        expect(scenario.check?.(snapshot) ?? []).toEqual([]);
        // 사진은 Node가 만든 파일과 글자까지 같아야 한다(이 시험은 파일을 만들거나 고치지 않는다)
        expect(photoText(snapshot)).toBe(await readBaseline(scenario.name));
      },
      240_000,
    );
  }
});
