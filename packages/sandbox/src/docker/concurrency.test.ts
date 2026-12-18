import { describe, expect, it } from 'vitest';
import { mapWithLimit } from './concurrency';

const tick = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

describe('mapWithLimit', () => {
  it('동시에 도는 수가 limit을 넘지 않고 결과는 입력 순서다', async () => {
    let running = 0;
    let peak = 0;
    const out = await mapWithLimit([1, 2, 3, 4, 5, 6, 7, 8, 9], 4, async (n) => {
      running += 1;
      peak = Math.max(peak, running);
      await tick(10 + (n % 3) * 5);
      running -= 1;
      return n * 2;
    });
    expect(out).toEqual([2, 4, 6, 8, 10, 12, 14, 16, 18]);
    expect(peak).toBe(4);
  });

  it('항목이 limit보다 적으면 항목 수만큼만 돈다', async () => {
    let peak = 0;
    let running = 0;
    await mapWithLimit(['a', 'b'], 4, async () => {
      running += 1;
      peak = Math.max(peak, running);
      await tick(5);
      running -= 1;
    });
    expect(peak).toBe(2);
    expect(await mapWithLimit([], 4, async () => 1)).toEqual([]);
  });

  it('하나가 실패하면 첫 실패를 던지고, 남은 항목도 run을 부른다(항목마다 알림이 나가야 한다)', async () => {
    const called: number[] = [];
    await expect(
      mapWithLimit([1, 2, 3, 4, 5], 2, async (n) => {
        called.push(n);
        if (n === 1) throw new Error('boom');
        await tick(5);
      }),
    ).rejects.toThrow('boom');
    await tick(40);
    expect(called.sort()).toEqual([1, 2, 3, 4, 5]);
  });

  it('limit이 1 이상의 정수가 아니면 거절한다', async () => {
    for (const limit of [0, -1, 1.5, Number.NaN]) await expect(mapWithLimit([1], limit, async () => 1)).rejects.toThrow(RangeError);
  });
});
