import { beforeEach, describe, expect, it, vi } from 'vitest';

const spies = vi.hoisted(() => ({
  requireUser: vi.fn((): string => 'kim'),
  routingStats: vi.fn(async (): Promise<unknown> => ({ rows: [], excluded: { asks: 0, unfinished: 0 } })),
}));

vi.mock('@/lib/server/access', () => ({ requireUser: spies.requireUser }));
vi.mock('@/lib/server/routing-stats', () => ({ routingStats: spies.routingStats }));

import { GET } from './route';

function request(query = ''): Request {
  return new Request(`http://studio.local/api/routing/stats${query}`);
}

beforeEach(() => {
  spies.routingStats.mockClear();
});

describe('GET /api/routing/stats', () => {
  it('from을 주면 그대로 넘기고, 주지 않으면 넘기지 않는다', async () => {
    expect((await GET(request('?from=2026-11-18T00:00:00.000Z&projectId=orders'))).status).toBe(200);
    expect(spies.routingStats).toHaveBeenLastCalledWith({ projectId: 'orders', from: '2026-11-18T00:00:00.000Z' });
    expect((await GET(request())).status).toBe(200);
    expect(spies.routingStats).toHaveBeenLastCalledWith({ projectId: undefined });
  });

  it('시각으로 읽히지 않는 from은 400이고 통계를 부르지 않는다', async () => {
    const response = await GET(request('?from=어제'));
    expect(response.status).toBe(400);
    expect(spies.routingStats).not.toHaveBeenCalled();
  });
});
