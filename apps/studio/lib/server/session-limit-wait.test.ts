import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { closeLimitWait, limitWaitView, startLimitWait, type LimitWaitRun } from './session-limit-wait';

/** 기다림의 시계(ADR-385). 훅에서 닫기까지는 `sessions-terminal-limit-wait.test.ts`가 실제 세션으로 본다 */
beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

const HOUR = 60 * 60_000;
function run(patch: Partial<LimitWaitRun> = {}): LimitWaitRun & { closed: string[] } {
  const closed: string[] = [];
  return { runId: 'r1', maxMs: HOUR, signal: new AbortController().signal, cliAlive: () => true, notify: () => {}, resumed: () => {}, close: async (why) => closed.push(why), closed, ...patch };
}

describe('한도를 기다리는 시계', () => {
  it('아무 신호가 없어도 상한이 지나면 스스로 닫고, 한 번만 닫는다', async () => {
    const wait = run();
    expect(startLimitWait('s1', wait)).toBe(true);
    await vi.advanceTimersByTimeAsync(HOUR - 20_000);
    expect(wait.closed).toEqual([]);
    await vi.advanceTimersByTimeAsync(40_000);
    expect(wait.closed).toHaveLength(1);
    await closeLimitWait('s1', '또');
    await vi.advanceTimersByTimeAsync(HOUR);
    expect(wait.closed).toHaveLength(1);
    // 상한을 다 쓴 실행은 다시 기다리지 않는다
    expect(startLimitWait('s1', wait)).toBe(false);
  });

  it('컴퓨터가 잠들어 타이머가 쉬었어도 깨어난 뒤 시각으로 판단한다', async () => {
    const wait = run();
    startLimitWait('s2', wait);
    vi.setSystemTime(Date.now() + 8 * HOUR);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(wait.closed).toHaveLength(1);
  });

  it('실행이 다른 길로 닫히면 기다림도 시계도 없다', async () => {
    const stop = new AbortController();
    const wait = run({ signal: stop.signal });
    startLimitWait('s3', wait);
    stop.abort();
    expect(limitWaitView('s3')).toBeUndefined();
    expect(vi.getTimerCount()).toBe(0);
    expect(startLimitWait('s3', wait)).toBe(false);
  });

  it('새 실행은 앞 실행이 기다린 시간을 물려받지 않는다', () => {
    const now = Date.now();
    startLimitWait('s4', run(), now);
    expect(limitWaitView('s4')!.until).toBe(new Date(now + HOUR).toISOString());
    void closeLimitWait('s4', '끝', now + HOUR / 2);
    startLimitWait('s4', run({ runId: 'r2' }), now + HOUR);
    expect(limitWaitView('s4')!.until).toBe(new Date(now + 2 * HOUR).toISOString());
  });
});
