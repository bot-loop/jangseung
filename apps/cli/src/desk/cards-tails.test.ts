import { describe, expect, it } from 'vitest';
import { spaceScreen } from './cards';
import { initialState, type DeskState } from './keys';
import { openRecords, type RecordsReport } from './records';
import { renderScreen } from './render';
import { stripAnsi } from './screen';
import type { DeskItem } from './types';

// #1931: 같은 제목 세션의 꼬리(#1927)가 사이드바·빠른 전환에만 붙고 카드·확인 필요·기록의 세션별에는 붙지 않았다
const NOW = Date.parse('2026-10-23T12:00:00Z');
const item = (id: string, patch: Partial<DeskItem> = {}): DeskItem => ({
  kind: 'session',
  id,
  title: 'orders',
  projectName: 'shop',
  state: 'idle',
  backend: 'claude-code',
  lastActivityAt: '2026-10-23T11:00:00Z',
  ...patch,
});
const space = (items: DeskItem[], w = 140) =>
  spaceScreen({ ...initialState(), items, view: 'space' } as DeskState, { x: 0, y: 0, w, h: 40 }, NOW).lines.map(stripAnsi).join('\n');

describe('스페이스 화면의 카드와 확인 필요에 같은 제목 세션의 꼬리를 붙인다', () => {
  it('같은 날 같은 제목이면 카드마다 id 앞 네 자리를 붙이고, 제목이 하나뿐인 카드에는 붙이지 않는다', () => {
    const text = space([item('7645a922'), item('58f1fc11'), item('lone0000', { title: '혼자인 제목' })]);
    expect(text).toMatch(/orders #7645/);
    expect(text).toMatch(/orders #58f1/);
    expect(text).toContain('혼자인 제목');
    expect(text).not.toContain('#lone');
  });

  it('날짜가 다르면 날짜를 붙인다', () => {
    const text = space([item('a1', { lastActivityAt: '2026-10-21T12:00:00Z' }), item('b2', { lastActivityAt: '2026-10-22T12:00:00Z' })]);
    expect(text).toMatch(/orders 10\/21/);
    expect(text).toMatch(/orders 10\/22/);
  });

  it('제목이 카드 폭을 넘으면 제목을 줄이고 꼬리는 남긴다', () => {
    const long = '주문 목록 API와 화면을 만들어 주세요 그리고 테스트도 모두 더해 주세요';
    const text = space([item('e6080000', { title: long }), item('145e0000', { title: long })], 90);
    expect(text).toMatch(/…\s*#e608/);
    expect(text).toMatch(/…\s*#145e/);
  });

  it('확인 필요 줄에도 꼬리를 붙인다', () => {
    const failed = (id: string) => item(id, { state: 'error', reason: '검증 실패' });
    const text = space([failed('1c9e0000'), failed('3ff60000')]);
    expect(text).toContain('확인 필요 2');
    const needs = text.split('\n').filter((line) => /^\s+(›\s+)?[12]\s{2}/.test(line));
    expect(needs).toHaveLength(2);
    expect(needs.join('\n')).toMatch(/orders #1c9e/);
    expect(needs.join('\n')).toMatch(/orders #3ff6/);
  });
});

describe('기록 화면의 세션별 줄에 같은 제목 세션의 꼬리를 붙인다', () => {
  const usage = (input: number) => ({ inputTokens: input, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 });
  const report: RecordsReport = {
    totals: usage(30_000),
    sessions: 2,
    usageByModel: {},
    modelCosts: {},
    requests: [
      { sessionId: '1c9e0000', kind: 'normal', request: '첫 요청', usage: usage(20_000), result: 'changed' },
      { sessionId: '3ff60000', kind: 'normal', request: '둘째 요청', usage: usage(10_000), result: 'changed' },
    ],
  } as unknown as RecordsReport;

  it('desk가 아는 같은 제목 세션 둘을 꼬리로 가른다(제목이 넘쳐도 꼬리는 남는다)', () => {
    const title = '[질문] 주문 목록 화면을 어떤 형태로 만들까요? [답] 표';
    const items = [item('1c9e0000', { title }), item('3ff60000', { title })];
    const records = { ...openRecords([{ id: 'p1', name: 'shop' }]), tab: 'tokens' as const, loading: false, report };
    const state = { ...initialState(), items, records } as DeskState;
    const text = renderScreen(state, { cols: 120, rows: 30 }, []).lines.map(stripAnsi).join('\n');
    expect(text).toMatch(/\[질문\] 주문 목록.*…\s*#1c9e\s+█/);
    expect(text).toMatch(/\[질문\] 주문 목록.*…\s*#3ff6\s+█/);
  });
});
