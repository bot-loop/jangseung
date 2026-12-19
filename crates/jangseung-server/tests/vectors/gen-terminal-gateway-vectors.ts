/**
 * 세션 터미널 관문(훅 라우트) 벡터 생성기(ADR-275, #1594). 기대값은 진짜 TS(`apps/studio/lib/server/terminal-gateway.ts`의 `terminalHookRoutes`)가 만든다. 손으로 쓰지 않는다.
 *
 * 처리기 묶음(`handlerSets`)마다 모든 훅 라우트에 본문 종류 네 가지(object·empty·not_object·invalid)를 줘서
 *  - 라우트 이름과 순서,
 *  - 답(`JSON.stringify`한 글자) 또는 던진 오류의 글,
 *  - 대화 id를 알린 횟수
 * 를 적는다. Rust(`tests/engine_terminal_gateway.rs`)가 같은 묶음으로 진짜 훅 서버를 띄워 HTTP로 같은 요청을 보내고, 상태와 글자가 같은지 견준다
 * (던진 오류는 Rust에서 5xx와 `{"error": 글}`이다. `hook-server.ts`가 던진 것을 그렇게 답한다).
 *
 * 훅 스크립트(`AGENT_HOOK_SCRIPT`)도 같은 실행에서 파일로 쓴다. 통합 시험이 그 본문 그대로 `b-studio-hook.mjs`로 써서 `node`로 띄운다(T2가 훅 스크립트를 Rust로 옮기는 동안 이 조각은 TS 본문을 읽어 쓴다).
 *
 * 실행(저장소 루트): pnpm exec tsx --tsconfig apps/studio/tsconfig.json crates/jangseung-server/tests/vectors/gen-terminal-gateway-vectors.ts
 * 진짜 docker·모델·claude·네트워크를 쓰지 않는다. 임시 폴더도 쓰지 않는다.
 */
import { writeFileSync } from 'node:fs';
import path from 'node:path';
import { AGENT_HOOK_SCRIPT } from '../../../../packages/sandbox/src/index';
import { FAILED_PRE_TOOL_DENY, FAILED_PROMPT_BLOCK, terminalHookRoutes, UNREADABLE_PRE_TOOL_DENY, UNREADABLE_PROMPT_BLOCK, UNREADABLE_READ_DENY, type TerminalGatewayHandlers } from '../../../../apps/studio/lib/server/terminal-gateway';

const DIR = import.meta.dirname;
const OUT = process.env.VECTOR_OUT ?? path.join(DIR, 'terminal-gateway-vectors.json');
const HOOK_OUT = process.env.HOOK_OUT ?? path.join(DIR, 'terminal-gateway-hook.mjs');

/** 처리기가 없을 때 Rust 기본 처리기가 내는 오류 글. Rust 쪽 `NO_HANDLER`와 같아야 한다(시험이 견준다) */
const MISSING = '관문의 처리기가 없습니다';

type Ret<T> = { ret: T } | { throw: string };
interface HandlerConfig {
  note: Ret<string | null>;
  prompt: Ret<{ blocked?: string; note?: string }>;
  preTool: Ret<{ deny?: string; message?: string }>;
  stop: Ret<{ feedback?: string; message?: string }>;
  sessionEnd: Ret<null>;
  stopFailure: Ret<null>;
  notification: Ret<null>;
  activity: Ret<null>;
  statusline: Ret<null>;
  telemetry: Ret<null>;
  /** `absent`는 Node의 선택 처리기가 없는 것(없으면 거절), Rust에서는 기본 처리기 */
  startupCheck: 'absent' | Ret<string | null>;
}

const ok: Ret<null> = { ret: null };
const missing: Ret<never> = { throw: MISSING };

const handlerSets: Record<string, HandlerConfig> = {
  // 처리기가 하나도 없다. Node에는 없는 상태라 모두 던지는 처리기로 흉내 낸다(Rust는 기본 처리기)
  missing: { note: missing, prompt: missing, preTool: missing, stop: missing, sessionEnd: missing, stopFailure: missing, notification: missing, activity: missing, statusline: missing, telemetry: missing, startupCheck: 'absent' },
  empty: { note: { ret: null }, prompt: { ret: {} }, preTool: { ret: {} }, stop: { ret: {} }, sessionEnd: ok, stopFailure: ok, notification: ok, activity: ok, statusline: ok, telemetry: ok, startupCheck: { ret: null } },
  plain: {
    note: { ret: '안내' },
    prompt: { ret: { note: '덧붙임' } },
    preTool: { ret: { message: '알림' } },
    stop: { ret: { message: '통과' } },
    sessionEnd: ok,
    stopFailure: ok,
    notification: ok,
    activity: ok,
    statusline: ok,
    telemetry: ok,
    startupCheck: { ret: null },
  },
  blocking: {
    note: { ret: '안내' },
    prompt: { ret: { blocked: '실행 중', note: '버려진 덧붙임' } },
    preTool: { ret: { deny: '범위 밖', message: '버려진 알림' } },
    stop: { ret: { feedback: '검증 실패', message: '버려진 글' } },
    sessionEnd: ok,
    stopFailure: ok,
    notification: ok,
    activity: ok,
    statusline: ok,
    telemetry: ok,
    startupCheck: { ret: '이 폴더에서는 띄우지 않습니다' },
  },
  // 빈 글은 거짓이다: 막지 않고 덧붙이지 않는다
  falsy: { note: { ret: '' }, prompt: { ret: { blocked: '', note: '' } }, preTool: { ret: { deny: '', message: '' } }, stop: { ret: { feedback: '', message: '' } }, sessionEnd: ok, stopFailure: ok, notification: ok, activity: ok, statusline: ok, telemetry: ok, startupCheck: { ret: '' } },
  nasty: {
    note: { ret: '한글 😀 é "따옴표" \\ \n 줄바꿈  ' },
    prompt: { ret: { blocked: "'$`${x}`\"\\\n한글 😀" } },
    preTool: { ret: { deny: '--settings x\t\u0001' } },
    stop: { ret: { feedback: '\u007f\u0000 끝' } },
    sessionEnd: ok,
    stopFailure: ok,
    notification: ok,
    activity: ok,
    statusline: ok,
    telemetry: ok,
    startupCheck: { ret: '한글 😀 \n' },
  },
  // 모든 처리가 던진다: 막는 판정(요청 시작·쓰기 직전)만 막는 답이고, 나머지는 5xx다
  throwing: {
    note: { throw: 'note 실패' },
    prompt: { throw: '/secret/path/tokens.json을 읽지 못했습니다' },
    preTool: { throw: '쓰기 범위를 읽지 못했습니다' },
    stop: { throw: '닫지 못했습니다' },
    sessionEnd: { throw: 'sessionEnd 실패' },
    stopFailure: { throw: 'stopFailure 실패' },
    notification: { throw: 'notification 실패' },
    activity: { throw: 'activity 실패' },
    statusline: { throw: 'statusline 실패' },
    telemetry: { throw: 'telemetry 실패' },
    startupCheck: { throw: 'startupCheck 실패' },
  },
};

const KINDS = ['object', 'empty', 'not_object', 'invalid'] as const;
const ROUTES = ['/ping', '/session-start', '/prompt', '/pre-tool', '/read-guard', '/stop', '/notification', '/session-end', '/stop-failure', '/activity', '/statusline', '/v1/logs', '/startup-check'] as const;

function unwrap<T>(value: Ret<T>): Promise<T> {
  return 'throw' in value ? Promise.reject(new Error(value.throw)) : Promise.resolve(value.ret);
}

function toHandlers(config: HandlerConfig, seen: string[]): TerminalGatewayHandlers {
  return {
    note: async () => (await unwrap(config.note)) ?? undefined,
    prompt: () => unwrap(config.prompt),
    preTool: () => unwrap(config.preTool),
    stop: () => unwrap(config.stop),
    sessionEnd: async () => void (await unwrap(config.sessionEnd)),
    stopFailure: async () => void (await unwrap(config.stopFailure)),
    notification: async () => void (await unwrap(config.notification)),
    activity: async () => void (await unwrap(config.activity)),
    statusline: async () => void (await unwrap(config.statusline)),
    telemetry: async () => void (await unwrap(config.telemetry)),
    ...(config.startupCheck === 'absent' ? {} : { startupCheck: async () => (await unwrap(config.startupCheck as Ret<string | null>)) ?? undefined }),
    conversation: (id: string) => void seen.push(id),
    toolSpecs: [] as never,
    runTool: async () => ({ ok: false, content: '' }),
  };
}

type Observed = { status: 200; text: string } | { status: 500; message: string };
async function observe(call: () => Promise<unknown>): Promise<Observed> {
  try {
    return { status: 200, text: JSON.stringify(await call()) };
  } catch (error) {
    return { status: 500, message: (error as Error).message };
  }
}

// 처리가 던져 막는 답을 줄 때 TS가 서버 로그에 남기는 글은 시험 출력에 섞이지 않게 막는다
console.error = () => {};

const cases: Array<{ set: string; route: string; kind: string; withSession: boolean; expect: Observed }> = [];
for (const [name, config] of Object.entries(handlerSets)) {
  const routes = terminalHookRoutes(toHandlers(config, []));
  for (const route of ROUTES) {
    for (const kind of KINDS) {
      // 대화 id가 든 본문은 object일 때만 의미가 있다. 입력은 `{}`다(읽지 못한 본문은 입력이 비어 있다)
      const input = {};
      const expect = await observe(() => routes[route](input, { body: kind }));
      cases.push({ set: name, route, kind, withSession: false, expect });
    }
  }
}

// 대화 id: 요청이 오간 뒤에 오는 훅(요청·쓰기 직전·턴 끝·실패 끝·활동)에서만 알리고(#1953), 기록이 던져도 답은 그대로다
const seen: string[] = [];
const conversationRoutes = terminalHookRoutes(toHandlers(handlerSets.plain, seen));
const conversation: Array<{ route: string; seenAfter: number; expect: Observed }> = [];
for (const route of ROUTES) {
  const before = seen.length;
  const expect = await observe(() => conversationRoutes[route]({ session_id: 'abc' }, { body: 'object' }));
  conversation.push({ route, seenAfter: seen.length - before, expect });
}
const throwingConversation = terminalHookRoutes({
  ...toHandlers(handlerSets.blocking, []),
  conversation: () => {
    throw new Error('저장 실패');
  },
});
const conversationThrows = await observe(() => throwingConversation['/stop']({ session_id: 'a1' }, { body: 'object' }));

writeFileSync(
  OUT,
  `${JSON.stringify(
    {
      generatedBy: 'gen-terminal-gateway-vectors.ts',
      missingMessage: MISSING,
      constants: { FAILED_PRE_TOOL_DENY, FAILED_PROMPT_BLOCK, UNREADABLE_PRE_TOOL_DENY, UNREADABLE_PROMPT_BLOCK, UNREADABLE_READ_DENY },
      routeNames: Object.keys(terminalHookRoutes(toHandlers(handlerSets.empty, []))),
      handlerSets,
      cases,
      conversation,
      conversationThrows,
    },
    null,
    1,
  )}\n`,
);
writeFileSync(HOOK_OUT, AGENT_HOOK_SCRIPT);
console.log(`${cases.length}개 사례를 ${OUT}에, 훅 스크립트를 ${HOOK_OUT}에 적었습니다`);
process.exit(0);
