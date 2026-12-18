/**
 * 에이전트 목록의 세션 비용(`costUsd`) 벡터 생성기(#1935). 기대값은 진짜 TS(`agents-overview.ts`의 `sessionCostUsd`, 단가는 `tokenPricing({})` — 단가 환경 변수가 없는 경우)가 낸다. 손으로 쓰지 않는다.
 *
 * 사례마다 세션 기록(이벤트 배열)을 적고, 그 기록을 `JSON.stringify`한 줄들을 Rust(tests/engine_session_cost.rs)의 `session_cli_cost_usd`에 그대로 넣어 같은 값을 내는지 견준다.
 * 값은 `String(n)`(JS의 숫자 글자)으로 적는다: 부동소수 합은 더하는 순서에 따라 끝자리가 달라서, 글자까지 같아야 같은 값이다. 비용이 없으면 `null`이다.
 *
 * 실행(저장소 루트): pnpm exec tsx --tsconfig apps/studio/tsconfig.json crates/jangseung-server/tests/vectors/gen-session-cost-vectors.ts
 * 파일을 읽거나 쓰지 않는다(결과 파일 하나만 쓴다). 진짜 docker·모델·GitHub를 쓰지 않는다.
 */
import { writeFileSync } from 'node:fs';
import path from 'node:path';
import { sessionCostUsd } from '../../../../apps/studio/lib/server/agents-overview';
import { tokenPricing } from '../../../../apps/studio/lib/server/token-report';
import type { StudioEvent } from '../../../../apps/studio/lib/studio-events';

const OUT = process.env.VECTOR_OUT ?? path.join(import.meta.dirname, 'session-cost-vectors.json');

const usage = (input: number, output: number) => ({ inputTokens: input, outputTokens: output, cacheReadTokens: 0, cacheWriteTokens: 0 });
const started = (runId: string) => ({ type: 'run_started', runId, request: '요청', by: 'local', via: 'terminal', at: '2026-12-18T00:00:00.000Z', backend: 'claude-code' });
const used = (runId: string, costUsd?: number, model = 'claude-opus-5-5') => ({ type: 'run_usage', runId, model, usage: usage(10, 5), ...(costUsd === undefined ? {} : { costUsd }), durationMs: 100 });
const finished = (runId: string) => ({ type: 'run_finished', runId, status: 'done', summary: '끝', usage: usage(10, 5) });
const tokens = (runId: string) => ({ type: 'tokens', runId, usage: usage(10, 5), sessionTokens: usage(10, 5) });
const tool = (runId: string) => ({ type: 'agent', runId, event: { type: 'tool_call', name: 'Bash', input: { command: 'ls' } } });

const cases: Array<{ name: string; events: unknown[] }> = [
  { name: '기록이 비었다', events: [] },
  { name: '실행이 없다', events: [{ type: 'status', status: 'ready' }] },
  { name: '실행은 있지만 비용을 보고하지 않았다', events: [started('r1'), used('r1'), finished('r1')] },
  { name: '실행 하나에 비용 둘', events: [started('r1'), used('r1', 0.1), tokens('r1'), used('r1', 0.2), finished('r1')] },
  { name: '비용 0도 보고한 값이다', events: [started('r1'), used('r1', 0), finished('r1')] },
  { name: '실행이 시작되기 전의 사용량은 더하지 않는다', events: [used('r1', 9), started('r1'), used('r1', 0.5)] },
  { name: '모르는 실행의 사용량은 더하지 않는다', events: [started('r1'), used('r1', 0.25), used('zz', 7)] },
  { name: '닫힌 뒤 늦게 온 사용량도 그 실행에 더한다', events: [started('r1'), used('r1', 0.1), finished('r1'), started('r2'), used('r2', 0.2), used('r1', 0.3), finished('r2')] },
  // 최신 실행부터 더한다: (0.3 + 0.2) + 0.1 = 0.6, 오래된 것부터면 0.6000000000000001
  { name: '여러 실행은 최신 실행부터 더한다', events: [started('r1'), used('r1', 0.1), started('r2'), used('r2', 0.2), started('r3'), used('r3', 0.3)] },
  { name: '비용을 보고하지 않은 실행은 합에서 빠진다', events: [started('r1'), used('r1', 0.1), started('r2'), used('r2'), started('r3'), used('r3', 0.7)] },
  // 뒤 실행에 더하면 (0.2 + 0.1) + 0.3 = 0.6000000000000001, 앞 실행에 모두 더하면 (0.3 + 0.2) + 0.1 = 0.6
  { name: '같은 runId가 다시 시작하면 뒤 실행에 더한다', events: [started('r1'), used('r1', 0.3), started('r1'), used('r1', 0.2), used('r1', 0.1)] },
  { name: '모델이 달라도 실행 하나의 합이다', events: [started('r1'), used('r1', 0.0001319, 'claude-haiku-5-5'), used('r1', 0.2570844), tool('r1'), used('r1', 0.10121580000000001)] },
  {
    name: '실측 기록과 같은 값들',
    events: [
      started('8d22f645'),
      used('8d22f645', 0.0001319, 'claude-haiku-5-5'),
      tool('8d22f645'),
      used('8d22f645', 0.2570844),
      used('8d22f645', 0.10121580000000001),
      used('8d22f645', 0.0233358),
      used('8d22f645', 0.0185324),
      used('8d22f645', 0.0185868),
      used('8d22f645', 0.020058600000000003),
      used('8d22f645', 0.0316966),
      used('8d22f645', 0.022167799999999998),
      finished('8d22f645'),
    ],
  },
  { name: '아주 작은 값과 큰 값', events: [started('r1'), used('r1', 1e-7), started('r2'), used('r2', 123456.789), used('r2', 5e-324)] },
];

const pricing = tokenPricing({});
if (pricing.single || pricing.byModel || pricing.error) throw new Error('단가가 없는 경우의 벡터인데 단가가 정해졌습니다');

const out = cases.map(({ name, events }) => {
  const history = events.map((event) => JSON.stringify(event));
  const cost = sessionCostUsd(events as StudioEvent[], pricing);
  return { name, history, costUsd: cost === undefined ? null : String(cost) };
});
writeFileSync(OUT, `${JSON.stringify({ cases: out }, null, 2)}\n`);
console.log(`${out.length}개 사례를 ${OUT}에 썼습니다`);
