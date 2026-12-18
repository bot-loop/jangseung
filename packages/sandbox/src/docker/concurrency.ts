/**
 * `items`마다 `run`을 부르되 동시에 도는 것을 `limit`개로 제한한다(#1545). 결과는 `items`와 같은 순서다.
 * 하나가 실패해도 남은 항목은 그대로 `run`을 부른다(호출하는 쪽이 취소 신호로 곧바로 끝나게 한다) — 항목마다 "실패했다"는 알림이 나가야 해서다.
 * 첫 실패는 `Promise.all`처럼 바로 던진다(나머지를 기다리지 않는다).
 */
export async function mapWithLimit<T, R>(items: readonly T[], limit: number, run: (item: T, index: number) => Promise<R>): Promise<R[]> {
  if (!Number.isInteger(limit) || limit < 1) throw new RangeError(`동시 실행 수는 1 이상의 정수여야 합니다: ${limit}`);
  const results = new Array<R>(items.length);
  let next = 0;
  const worker = async (): Promise<void> => {
    for (;;) {
      const index = next++;
      if (index >= items.length) return;
      results[index] = await run(items[index]!, index);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return results;
}
