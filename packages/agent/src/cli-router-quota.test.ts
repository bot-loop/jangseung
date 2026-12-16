import { describe, expect, it } from 'vitest';
import { AUTO_TIERS, routeCliTier, routeCliTierWithQuota, type QuotaInput } from './cli-router';

/**
 * 구독 한도를 보는 자동 모델 고르기(#1842). 한도 값과 지금 시각을 인자로 넘겨 순수하게 시험한다(사용량 API·실제 모델을 부르지 않는다).
 * 경계: 올리기는 두 창 모두 여유 +0.15 이상, 내리기는 여유 −0.10 미만이거나 사용률 85% 이상, 95% 이상이면 만들기도 sonnet까지
 */
const NOW = Date.parse('2026-12-11T00:00:00Z');
const FIVE_HOUR_MS = 5 * 60 * 60_000;
const WEEK_MS = 7 * 24 * 60 * 60_000;

const SIMPLE = '버튼 문구를 바꿔줘';
const RISKY = '결제 승인 로직을 고쳐줘';
const ASK = '이 함수가 뭘 하는지 설명해줘';

/** 남은 시간 비율(leftRatio)이 정확히 나오게 초기화 시각을 정한다 */
function win(kind: 'five_hour' | 'weekly', usedPercent: number, leftRatio: number) {
  const length = kind === 'five_hour' ? FIVE_HOUR_MS : WEEK_MS;
  return { kind, usedPercent, resetsAt: new Date(NOW + leftRatio * length).toISOString() };
}

function quota(five: ReturnType<typeof win> | undefined, weekly: ReturnType<typeof win> | undefined, fetchedAt = NOW - 60_000): QuotaInput {
  return { windows: [five, weekly].filter((window) => window !== undefined), fetchedAt: new Date(fetchedAt).toISOString() };
}

/** 두 창 모두 여유가 넉넉하다(+0.3) */
const ROOMY = () => quota(win('five_hour', 20, 0.5), win('weekly', 20, 0.5));

describe('routeCliTierWithQuota — 올리기(fable)', () => {
  it('자동 후보에 fable이 들어 있고 가장 높은 단계다', () => {
    expect(AUTO_TIERS).toEqual(['haiku', 'sonnet', 'opus', 'fable']);
  });

  it('복잡·위험 요청이고 두 창의 여유가 정확히 +0.15면 fable로 올린다(경계 포함)', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 35, 0.5), win('weekly', 35, 0.5)), NOW);
    expect(decision.tier).toBe('fable');
    expect(decision.base).toBe('opus');
    expect(decision.adjustment).toBe('up');
    expect(decision.quota.windows.map((window) => window.margin)).toEqual([0.15, 0.15]);
  });

  it('한 창만 여유가 +0.15에 못 미치면(+0.1499) 올리지 않는다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 20, 0.5), win('weekly', 35.01, 0.5)), NOW);
    expect(decision.tier).toBe('opus');
    expect(decision.adjustment).toBe('none');
    expect(decision.quota.windows[1]?.margin).toBe(0.1499);
  });

  it('한 창만 여유가 있고 다른 창의 값이 없으면 올리지 않는다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 10, 0.5), undefined), NOW);
    expect(decision.tier).toBe('opus');
    expect(decision.quota.known).toBe(true);
  });

  it('단순한 만들기 요청은 여유가 넉넉해도 sonnet이다(올리기는 복잡·위험 요청만)', () => {
    expect(routeCliTierWithQuota({ prompt: SIMPLE, intent: 'build' }, ROOMY(), NOW).tier).toBe('sonnet');
  });

  it('읽기만 하는 질문은 여유가 넉넉해도 haiku다', () => {
    expect(routeCliTierWithQuota({ prompt: ASK, intent: 'ask' }, ROOMY(), NOW).tier).toBe('haiku');
  });
});

describe('routeCliTierWithQuota — 내리기', () => {
  it('여유가 정확히 −0.10이면 내리지 않는다(미만일 때만)', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 60, 0.5), win('weekly', 20, 0.5)), NOW);
    expect(decision.quota.windows[0]?.margin).toBe(-0.1);
    expect(decision.tier).toBe('opus');
    expect(decision.quota.pressure).toBe(false);
  });

  it('어느 한 창의 여유가 −0.10 미만(−0.1001)이면 opus를 sonnet으로 한 단계 내린다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 20, 0.5), win('weekly', 60.01, 0.5)), NOW);
    expect(decision.quota.windows[1]?.margin).toBe(-0.1001);
    expect(decision.tier).toBe('sonnet');
    expect(decision.adjustment).toBe('down');
    expect(decision.quota.pressure).toBe(true);
  });

  it('사용률이 85%면 여유가 있어도 한 단계 내린다(경계 포함), 84.9%면 내리지 않는다', () => {
    const at85 = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 85, 0.1), win('weekly', 20, 0.5)), NOW);
    expect(at85.quota.windows[0]?.margin).toBe(0.05);
    expect(at85.tier).toBe('sonnet');
    const below = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 84.9, 0.1), win('weekly', 20, 0.5)), NOW);
    expect(below.tier).toBe('opus');
  });

  it('만들기 요청은 내려도 sonnet 아래로 가지 않는다(만들기에 haiku를 쓰지 않는다)', () => {
    const decision = routeCliTierWithQuota({ prompt: SIMPLE, intent: 'build' }, quota(win('five_hour', 90, 0.5), win('weekly', 20, 0.5)), NOW);
    expect(decision.tier).toBe('sonnet');
  });

  it('세션이 fable로 성공했어도 압박이면 fable을 opus로 한 단계 내린다(85%), 95%면 sonnet까지 내린다', () => {
    const at90 = routeCliTierWithQuota({ prompt: RISKY, intent: 'build', stickyTier: 'fable' }, quota(win('five_hour', 90, 0.05), win('weekly', 20, 0.5)), NOW);
    expect(at90.tier).toBe('opus');
    expect(at90.quota.severe).toBe(false);
    const at95 = routeCliTierWithQuota({ prompt: RISKY, intent: 'build', stickyTier: 'fable' }, quota(win('five_hour', 95, 0.05), win('weekly', 20, 0.5)), NOW);
    expect(at95.tier).toBe('sonnet');
    expect(at95.quota.severe).toBe(true);
    const at949 = routeCliTierWithQuota({ prompt: RISKY, intent: 'build', stickyTier: 'fable' }, quota(win('five_hour', 94.9, 0.05), win('weekly', 20, 0.5)), NOW);
    expect(at949.tier).toBe('opus');
  });

  it('95% 이상이어도 질문은 haiku다', () => {
    expect(routeCliTierWithQuota({ prompt: ASK, intent: 'ask', stickyTier: 'opus' }, quota(win('five_hour', 99, 0.5), win('weekly', 99, 0.5)), NOW).tier).toBe('haiku');
  });
});

describe('routeCliTierWithQuota — 모름이면 지금 동작(ADR-091 그대로, fable 없음)', () => {
  const cases: Array<[string, string, 'ask' | 'build', 'haiku' | 'sonnet' | 'opus' | undefined]> = [
    ['단순 만들기', SIMPLE, 'build', undefined],
    ['위험 만들기', RISKY, 'build', undefined],
    ['질문', ASK, 'ask', undefined],
    ['opus로 성공한 세션의 단순 만들기', SIMPLE, 'build', 'opus'],
  ];

  it.each(cases)('한도 값이 없으면 %s는 기존 고르기와 같은 단계·이유다', (_name, prompt, intent, stickyTier) => {
    const base = routeCliTier({ prompt, intent, ...(stickyTier ? { stickyTier } : {}) });
    const decision = routeCliTierWithQuota({ prompt, intent, ...(stickyTier ? { stickyTier } : {}) }, undefined, NOW);
    expect({ tier: decision.tier, reason: decision.reason, stuckTo: decision.stuckTo }).toEqual({ tier: base.tier, reason: base.reason, stuckTo: base.stuckTo });
    expect(decision.quota.known).toBe(false);
    expect(decision.adjustment).toBe('none');
  });

  it('읽은 지 30분이 넘은 값은 모름으로 본다(정확히 30분은 쓴다)', () => {
    const old = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 20, 0.5), win('weekly', 20, 0.5), NOW - 30 * 60_000 - 1), NOW);
    expect(old.quota.known).toBe(false);
    expect(old.tier).toBe('opus');
    const edge = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 20, 0.5), win('weekly', 20, 0.5), NOW - 30 * 60_000), NOW);
    expect(edge.quota.known).toBe(true);
    expect(edge.tier).toBe('fable');
  });

  it('읽은 시각을 모르는 값은 모름으로 본다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, { windows: ROOMY().windows }, NOW);
    expect(decision.quota.known).toBe(false);
    expect(decision.tier).toBe('opus');
  });

  it('한도를 모르면 세션이 fable로 성공했어도 fable을 고르지 않는다(지금 고르기처럼 fable 기억은 보지 않는다)', () => {
    const base = routeCliTier({ prompt: SIMPLE, intent: 'build' });
    const decision = routeCliTierWithQuota({ prompt: SIMPLE, intent: 'build', stickyTier: 'fable' }, undefined, NOW);
    expect(decision.tier).toBe(base.tier);
  });
});

describe('routeCliTierWithQuota — 초기화 시각이 지난 창', () => {
  it('초기화가 지난 창은 값을 쓰지 않아 다른 창이 넉넉해도 올리지 않는다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 20, -0.0001), win('weekly', 10, 0.9)), NOW);
    expect(decision.quota.windows[0]?.state).toBe('reset_passed');
    expect(decision.quota.windows[0]?.margin).toBeUndefined();
    expect(decision.tier).toBe('opus');
  });

  it('초기화가 지난 창의 옛 사용률(96%)로 내리지 않는다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 96, 0), win('weekly', 20, 0.5)), NOW);
    expect(decision.quota.windows[0]?.state).toBe('reset_passed');
    expect(decision.tier).toBe('opus');
    expect(decision.quota.pressure).toBe(false);
  });

  it('남은 창이 압박이면 내린다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 20, -0.5), win('weekly', 88, 0.5)), NOW);
    expect(decision.tier).toBe('sonnet');
  });

  it('두 창 모두 초기화가 지났으면 모름이다(지금 동작)', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 20, -0.1), win('weekly', 20, -0.1)), NOW);
    expect(decision.quota.known).toBe(false);
    expect(decision.tier).toBe('opus');
  });

  it('초기화 시각이 없는 창은 여유를 모르지만 사용률 경계(85%)는 본다', () => {
    const decision = routeCliTierWithQuota(
      { prompt: RISKY, intent: 'build' },
      { windows: [{ kind: 'five_hour', usedPercent: 86 }, win('weekly', 20, 0.5)], fetchedAt: new Date(NOW).toISOString() },
      NOW,
    );
    expect(decision.quota.windows[0]).toMatchObject({ state: 'no_margin', usedPercent: 86 });
    expect(decision.tier).toBe('sonnet');
  });
});

describe('routeCliTierWithQuota — stickiness', () => {
  it('압박이 아니면 세션에서 성공한 opus를 단순 요청에도 그대로 둔다', () => {
    const decision = routeCliTierWithQuota({ prompt: SIMPLE, intent: 'build', stickyTier: 'opus' }, quota(win('five_hour', 50, 0.5), win('weekly', 50, 0.5)), NOW);
    expect(decision.tier).toBe('opus');
    expect(decision.stuckTo).toBe(true);
  });

  it('압박이면 세션에서 성공한 opus도 sonnet으로 내리고(stickiness를 깬다) 이유에 적는다', () => {
    const decision = routeCliTierWithQuota({ prompt: SIMPLE, intent: 'build', stickyTier: 'opus' }, quota(win('five_hour', 20, 0.5), win('weekly', 80, 0.5)), NOW);
    expect(decision.tier).toBe('sonnet');
    expect(decision.stuckTo).toBe(false);
    expect(decision.reason).toContain('한도');
    expect(decision.reason).toContain('Opus');
  });

  it('압박이 아니면 세션에서 성공한 fable을 여유가 +0.15에 못 미쳐도 그대로 둔다', () => {
    const decision = routeCliTierWithQuota({ prompt: SIMPLE, intent: 'build', stickyTier: 'fable' }, quota(win('five_hour', 50, 0.5), win('weekly', 50, 0.5)), NOW);
    expect(decision.tier).toBe('fable');
    expect(decision.stuckTo).toBe(true);
  });
});

describe('routeCliTierWithQuota — 고른 이유', () => {
  it('이유에 창별 사용률과 여유를 적는다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 35, 0.5), win('weekly', 60.01, 0.5)), NOW);
    expect(decision.reason).toContain('5시간 사용 35%·여유 +0.15');
    expect(decision.reason).toContain('주간 사용 60.01%·여유 -0.10');
  });

  it('올렸으면 이유에 Fable과 올린 까닭을 적는다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, ROOMY(), NOW);
    expect(decision.reason).toContain('Fable');
    expect(decision.reason).toContain('여유');
  });

  it('초기화가 지난 창은 이유에 그렇다고 적는다', () => {
    const decision = routeCliTierWithQuota({ prompt: RISKY, intent: 'build' }, quota(win('five_hour', 20, -0.5), win('weekly', 20, 0.5)), NOW);
    expect(decision.reason).toContain('5시간 초기화 지남');
  });
});

describe('routeCliTierWithQuota — 첫 요청이 없을 때(터미널을 요청 없이 띄움)', () => {
  it('빈 요청은 오류 없이 보통 만들기로 보고 sonnet을 고른다(한도를 몰라도)', () => {
    const decision = routeCliTierWithQuota({ prompt: '', intent: 'build' }, undefined, NOW);
    expect(decision.tier).toBe('sonnet');
    expect(decision.complexity).toBe('normal');
    expect(decision.risk).toBe('normal');
    expect(decision.reason).toContain('첫 요청');
  });

  it('여유가 넉넉해도 빈 요청은 fable로 올리지 않는다(올리기는 복잡·위험 요청만)', () => {
    expect(routeCliTierWithQuota({ prompt: '  ', intent: 'build' }, ROOMY(), NOW).tier).toBe('sonnet');
  });

  it('빈 요청에도 stickiness와 한도 압박 규칙을 그대로 쓴다', () => {
    expect(routeCliTierWithQuota({ prompt: '', intent: 'build', stickyTier: 'opus' }, quota(win('five_hour', 50, 0.5), win('weekly', 50, 0.5)), NOW).tier).toBe('opus');
    expect(routeCliTierWithQuota({ prompt: '', intent: 'build', stickyTier: 'fable' }, quota(win('five_hour', 90, 0.05), win('weekly', 20, 0.5)), NOW).tier).toBe('opus');
    expect(routeCliTierWithQuota({ prompt: '', intent: 'build', stickyTier: 'opus' }, quota(win('five_hour', 96, 0.05), win('weekly', 20, 0.5)), NOW).tier).toBe('sonnet');
  });

  it('규칙표(routeCliTier)는 지금처럼 빈 요청을 거절한다', () => {
    expect(() => routeCliTier({ prompt: '', intent: 'build' })).toThrow();
  });
});
