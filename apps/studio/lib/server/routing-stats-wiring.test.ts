import { describe, expect, it, vi } from 'vitest';
import type { StudioEvent } from '../studio-events';

const history: StudioEvent[] = [
  { type: 'run_started', runId: 'old', request: '옛 요청', backend: 'claude-code', at: '2026-10-01T00:00:00.000Z' },
  { type: 'run_finished', runId: 'old', status: 'failed', summary: '' },
  { type: 'run_started', runId: 'new', request: '새 요청', backend: 'claude-code', at: '2026-12-10T00:00:00.000Z' },
  { type: 'run_finished', runId: 'new', status: 'failed', summary: '' },
] as StudioEvent[];

vi.mock('./sessions', () => ({
  listSessions: async () => [{ id: 's1', projectId: 'p1', backend: 'claude-code' }],
  sessionHistory: () => history,
}));

import { routingStats } from './routing-stats';

describe('routingStats: 저장소의 세션을 기간으로 거른다', () => {
  it('from을 통계에 넘기고, 주지 않으면 모두 센다', async () => {
    const all = await routingStats({});
    expect(all.recentFailures?.map((failure) => failure.request).sort()).toEqual(['새 요청', '옛 요청']);
    const recent = await routingStats({ from: '2026-11-18T00:00:00.000Z' });
    expect(recent.recentFailures?.map((failure) => failure.request)).toEqual(['새 요청']);
    expect(recent.excluded).toEqual({ asks: 0, unfinished: 0, undated: 0 });
  });
});
