import { describe, expect, it } from 'vitest';
import { cardLines, needsYou, spaceScreen } from './cards';
import { initialState, type DeskState } from './keys';
import { renderScreen } from './render';
import { stripAnsi } from './screen';
import { defaultSprite } from './sprite';
import { DEFAULT_THEME } from './theme';
import type { DeskItem } from './types';

// #959: 3차 실사용 점검에서 남은 것. 권한 대기 중에 이미 쓰기가 거절됐는데 카드는 "Bash 허락 필요"만 보여
// 쓰기가 막힌 줄 모르고 허락하게 됐다. 칸 머리는 카드와 다른 판정("CLI 대기")을 썼다
const NOW = Date.parse('2026-10-26T12:00:00Z');
const ago = (seconds: number) => new Date(NOW - seconds * 1000).toISOString();
const item = (patch: Partial<DeskItem> = {}): DeskItem => ({ kind: 'session', id: 's', title: '결제 실패 경로', projectName: 'broken', state: 'working', backend: 'claude-code', lastActivityAt: ago(20), ...patch });
const draw = (target: DeskItem) =>
  cardLines({ item: target, selected: false, unseen: false, flagged: false, withLimits: false, sprite: defaultSprite('claude-code') }, 84, DEFAULT_THEME, NOW).map(stripAnsi);

describe('권한 대기 중에 이미 쓰기가 거절됐다', () => {
  const waiting = item({
    terminal: { cli: 'up', waiting: 'permission', message: 'Bash 허락 필요: rm -rf build' },
    turnDenied: 2,
  });

  it('카드 지금 줄에 묻는 것과 함께 "쓰기 2번 거절"을 보인다', () => {
    const text = draw(waiting).join('\n');
    expect(text).toContain('권한 대기');
    expect(text).toContain('Bash 허락 필요');
    expect(text).toContain('쓰기 2번 거절');
  });

  it('확인 필요 줄에도 "쓰기 2번 거절"을 보인다', () => {
    expect(needsYou({ items: [waiting] }, NOW)).toHaveLength(1);
    const state: DeskState = { ...initialState(), items: [waiting], view: 'space' } as DeskState;
    const lines = spaceScreen(state, { x: 0, y: 0, w: 140, h: 30 }, NOW).lines.map(stripAnsi);
    const row = lines.find((line) => line.includes('1  결제 실패 경로'));
    expect(row).toBeDefined();
    expect(row).toContain('쓰기 2번 거절');
  });

  it('확인 필요가 넷이면 "외 1개 · 숫자 4로 고르기", 다섯이면 "숫자 4~5로 고르기"다("4~4"로 쓰지 않는다)', () => {
    const many = (count: number) => Array.from({ length: count }, (_, at) => ({ ...waiting, id: `w${at}`, title: `요청 ${at}` }));
    const more = (count: number) => spaceScreen({ ...initialState(), items: many(count), view: 'space' } as DeskState, { x: 0, y: 0, w: 140, h: 30 }, NOW).lines.map(stripAnsi).find((line) => line.includes('외 '));
    expect(more(4)).toContain('외 1개 · 숫자 4로 고르기');
    expect(more(5)).toContain('외 2개 · 숫자 4~5로 고르기');
  });

  it('거절이 없으면 지금처럼 묻는 것만 보인다', () => {
    const text = draw({ ...waiting, turnDenied: 0 }).join('\n');
    expect(text).toContain('Bash 허락 필요');
    expect(text).not.toContain('거절');
  });
});

describe('칸 머리와 카드는 같은 판정을 쓴다', () => {
  const size = { cols: 120, rows: 16 };
  const header = (target: DeskItem) => {
    const state: DeskState = { ...initialState(), items: [target], slots: [target.id, undefined, undefined, undefined] };
    return renderScreen(state, size, [{ lines: [] }]).lines.map(stripAnsi)[1]!;
  };

  it('쓰기가 거절된 채 끝났으면 칸 머리도 "쓰기 N번 거절"이고 "CLI 대기"가 아니다', () => {
    const line = header(item({ state: 'idle', terminal: { cli: 'up', waiting: 'idle' }, turnDenied: 3, gate: { state: 'none', checkpoints: 0 }, lastMessage: '묶었습니다.' }));
    expect(line).toContain('쓰기 3번 거절');
    expect(line).not.toContain('CLI 대기');
  });

  it('검증을 통과해 끝났으면 칸 머리는 "검증 통과" 하나다(판정을 두 번 적지 않는다)', () => {
    const line = header(item({ state: 'idle', terminal: { cli: 'up', waiting: 'idle' }, gate: { state: 'passed', checkpoints: 1 } }));
    expect(line).toContain('검증 통과');
    expect(line).not.toContain('CLI 대기');
    expect(line.match(/통과/g)).toHaveLength(1);
  });
});

describe('확인 필요는 7일 넘게 지난 실패를 접는다', () => {
  const failed = (id: string, seconds: number) => item({ id, title: `실패 ${id}`, state: 'error', reason: '켜지 못했습니다', lastActivityAt: ago(seconds) });
  const DAY = 86_400;
  const waitingOld = item({ id: 'w', title: '오래 묻는 중', lastActivityAt: ago(30 * DAY), terminal: { cli: 'up', waiting: 'permission', message: 'Bash 허락 필요' } });

  it('7일 넘은 실패·오류는 빼고, 사람을 기다리는 것과 최근 실패는 남긴다', () => {
    const items = [failed('old', 8 * DAY), failed('new', DAY), waitingOld];
    expect(needsYou({ items }, NOW).map((entry) => entry.item.id)).toEqual(['w', 'new']);
    // 숫자 키가 고르는 차례와 같다: 접은 것은 번호를 받지 않는다
    expect(needsYou({ items }, NOW + 7 * DAY * 1000).map((entry) => entry.item.id)).toEqual(['w']);
  });

  it('시각을 모르는 실패는 접지 않는다(모르면 보인다)', () => {
    expect(needsYou({ items: [{ ...failed('x', 0), lastActivityAt: '' }] }, NOW)).toHaveLength(1);
  });

  it('접은 수를 확인 필요 줄 아래에 알리고, 모두 접혔어도 그 한 줄은 보인다', () => {
    const screen = (items: DeskItem[]) => spaceScreen({ ...initialState(), items, view: 'space' } as DeskState, { x: 0, y: 0, w: 140, h: 30 }, NOW).lines.map(stripAnsi).join('\n');
    const some = screen([failed('old', 8 * DAY), failed('new', DAY)]);
    expect(some).toContain('확인 필요 1');
    expect(some).toContain('7일 넘게 지난 실패 1개는 접었습니다(사이드바에 있습니다)');
    const all = screen([failed('old', 8 * DAY)]);
    expect(all).not.toContain('확인 필요 1');
    expect(all).toContain('7일 넘게 지난 실패 1개는 접었습니다(사이드바에 있습니다)');
  });
});
