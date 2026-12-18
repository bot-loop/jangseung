import { homedir } from 'node:os';
import path from 'node:path';
import { readEnv } from '@jangseung/spec/env';
import { startHookServer, startToolServer, type HookInput, type HookMeta, type HookServer, type ToolOutcome, type ToolServer, type ToolServerOptions } from '@jangseung/agent';
import { AGENT_GATEWAY_HOST, HOST_GATEWAY_HOST, native, type AgentGatewayAddress, type AgentHookEvent } from '@jangseung/sandbox';
import { sessionTerminalMode } from './session-terminal';

/**
 * 세션 터미널의 관문(이슈 #673 2단계): 컨테이너 안의 CLI가 부르는 서버 둘을 세션마다 띄운다.
 *  - 훅 서버: 대화의 시작, 요청의 시작, 쓰기 직전, 턴의 끝, CLI의 종료
 *  - 도구 서버(MCP): 서비스 컨테이너 안에서 도는 b-studio 도구
 *
 * 둘 다 127.0.0.1에만 열고 서버마다 새 토큰을 쓴다. 컨테이너는 호스트를 `host.docker.internal`로 부르므로 그 이름의 Host만 더 받는다.
 * 주소와 토큰은 컨테이너에 읽기 전용으로 붙는 세션별 설정 파일로 건넨다(환경 변수는 CLI의 사용자 설정이 덮어쓸 수 있다).
 *
 * 컨테이너 안에서 온 값은 모두 바깥에서 온 값이다. 이 토큰을 가진 쪽(터미널 안의 CLI와 그것이 돌린 명령)이 할 수 있는 일은
 * "요청이 시작됐다·끝났다"고 알리는 것과 서비스 컨테이너의 도구를 부르는 것뿐이다. 통과 여부는 여기서 받는 값이 아니라
 * 호스트가 작업 복사본을 직접 보고 돌리는 게이트가 정한다.
 */

/** 훅이 CLI에 돌려줄 답. 훅 종류마다 꼴이 달라 여기 한 곳에서 CLI의 규약으로 옮긴다 */
export interface TerminalGatewayHandlers {
  /** 대화가 시작될 때 CLI의 맥락에 넣을 글. 없으면 넣지 않는다 */
  note(): Promise<string | undefined>;
  /** 사용자가 요청을 보냈다. blocked를 주면 요청을 막고 그 글을 사용자에게 보인다. note는 이 요청의 맥락에 덧붙여 에이전트에게 알린다 */
  prompt(input: HookInput): Promise<{ blocked?: string; note?: string }>;
  /** 파일을 바꿀 수 있는 도구를 쓰기 직전. deny를 주면 도구를 막고, message는 막지 않고 사용자에게만 알린다 */
  preTool(input: HookInput): Promise<{ deny?: string; message?: string }>;
  /** 턴이 끝났다. feedback을 주면 멈추지 못하게 하고 그 글을 에이전트에게 돌려준다. message는 사용자에게만 보인다 */
  stop(input: HookInput): Promise<{ feedback?: string; message?: string }>;
  /** CLI가 끝났다 */
  sessionEnd(input: HookInput): Promise<void>;
  /** API 오류(사용 한도 등)로 턴이 끝났다(StopFailure, #1284). 열린 실행을 실패로 닫는다. CLI는 답을 읽지 않는다 */
  stopFailure(input: HookInput): Promise<void>;
  /**
   * CLI가 사람을 기다린다(Notification 훅, B7): 권한 확인 창·되묻기·입력 대기. 알리기만 하고 판정을 바꾸지 않는다 —
   * 여기서 권한을 대신 허락하거나 CLI의 확인 창을 건너뛰지 않는다
   */
  notification(input: HookInput): Promise<void>;
  /**
   * 지켜보기만 하는 훅(#920): 읽기 도구의 쓰기 직전, 도구의 끝, 서브에이전트의 시작·끝, 할 일. CLI는 답을 기다리지 않는다.
   * 화면의 "지금 하는 일"에만 쓴다. 던져도 빈 답이 간다
   */
  activity?(input: HookInput): Promise<void>;
  /**
   * 감싸개가 CLI를 exec하기 직전에 묻는다(#1475): 이 폴더에서 이 CLI를 띄워도 되는가. 거절하는 글을 돌려주고 열어도 되면 undefined다.
   * 터미널을 열기 전 검사와 같은 코드를 쓴다(`startupConfigRefusal`). 없거나 던지면 감싸개는 띄우지 않는다
   */
  startupCheck?(input: HookInput): Promise<string | undefined>;
  /** 상태 줄 입력(#920). 문맥 창을 얼마나 썼는지 알 수 있다. 던져도 빈 답이 간다 */
  statusline?(input: HookInput): Promise<void>;
  /**
   * CLI가 OTLP/HTTP JSON으로 보낸 텔레메트리 로그 한 묶음(#726). 모델 요청 하나가 끝날 때마다 온다.
   * 판정이 아니라 통로다 — 여기서 던져도 터미널의 CLI는 그대로 돈다(응답은 5xx)
   */
  telemetry(body: unknown): Promise<void>;
  /**
   * 훅 입력에 실린 CLI 대화 id(session_id, #872). 스튜디오를 다시 띄운 뒤 터미널을 열 때 그 대화를 이어 붙이려고 기억한다.
   * 판정에 쓰지 않는다. 던져도 훅의 답은 그대로 간다
   */
  conversation?(id: string): void;
  toolSpecs: Exclude<ToolServerOptions['specs'], unknown[]>;
  runTool(name: string, args: unknown): Promise<ToolOutcome>;
}

export interface TerminalGateway {
  /** 컨테이너 안의 CLI가 부를 주소와 토큰. 컨테이너의 설정 파일에 적는다 */
  address: AgentGatewayAddress;
  close(): Promise<void>;
}

/**
 * 훅 종류에 따른 CLI 답의 꼴(ADR-219, 4f C1 5단계). 꼴은 Rust 코어(`terminal::gateway::hook_response`)가 만들고
 * 여기서는 `JSON.parse`로 받기만 한다. CLI의 규약이 한 곳에 있게 하려는 것이다
 */
const answer = (kind: 'none' | 'message' | 'block' | 'session_start' | 'prompt_note' | 'pre_tool_deny', text?: string): Record<string, unknown> =>
  JSON.parse(native.terminalHookResponse(kind, text)) as Record<string, unknown>;

/** 본문을 읽지 못한 쓰기 직전 훅에 주는 거절 글. 도구 이름 없이 판정하면 허용이 될 수 있어 막는다(ADR-219, N18) */
export const UNREADABLE_PRE_TOOL_DENY = '[jangseung] 도구 호출의 본문을 읽지 못해 파일을 바꿀 수 있는 도구를 막았습니다. 다시 시도해 주세요.';
/** 관측 토큰(#1887)으로 부를 수 있는 유일한 라우트. CLI 설정의 env에 실리는 토큰은 이 라우트에만 맞는다 */
export const TELEMETRY_ROUTE = '/v1/logs';

/** 본문을 읽지 못한 요청 시작 훅에 주는 거절 글 */
export const UNREADABLE_PROMPT_BLOCK = '[jangseung] 요청의 본문을 읽지 못해 보내지 않았습니다. 다시 보내 주세요.';

/** 요청 시작 처리가 던졌을 때 주는 거절 글(#1498). 판정(한도 등)을 끝까지 하지 못했으면 통과가 아니라 막는다. 까닭의 원문(경로가 들어 있을 수 있다)은 싣지 않고 서버 로그에만 남긴다 */
export const FAILED_PROMPT_BLOCK = '[jangseung] 요청을 시작하기 전의 확인(사용 한도 등)을 끝내지 못해 보내지 않았습니다. 스튜디오의 로그를 확인한 뒤 다시 보내 주세요.';
/** 쓰기 직전 처리가 던졌을 때 주는 거절 글(#1498) */
export const FAILED_PRE_TOOL_DENY = '[jangseung] 쓰기 범위를 확인하지 못해 파일을 바꿀 수 있는 도구를 막았습니다. 스튜디오의 로그를 확인한 뒤 다시 시도해 주세요.';

/** 본문을 읽지 못한 읽기 도구 훅(`/read-guard`, #1850)에 주는 거절 글. 무엇을 읽는지 모르면 로컬 토큰 파일이 아니라고 말할 수 없다 */
export const UNREADABLE_READ_DENY = '[jangseung] 도구 호출의 본문을 읽지 못해 읽기 도구를 막았습니다. 다시 시도해 주세요.';
/** 로컬 토큰 판정을 부르지 못했을 때(네이티브 모듈 오류)의 거절 글 */
const LOCAL_TOKEN_CHECK_FAILED = '[jangseung] 이 도구 호출이 스튜디오의 로컬 토큰 파일을 가리키지 않는지 확인하지 못해 막았습니다.';

/** 관문 경로의 선택. `env`는 로컬 토큰 자리를 정하는 환경이다(기본은 이 서버 프로세스의 환경, 시험만 임시 HOME을 준다) */
export interface TerminalHookRouteOptions {
  env?: Readonly<Record<string, string | undefined>>;
}

/**
 * 도구 호출이 이 서버의 로컬 토큰 파일을 가리키면 막는 글(#1850). 판정은 Rust 관문과 같은 함수(`local_token_guard`)다. 토큰 자리는 `localTokenPath`와 같은 값
 * (`env.HOME ?? homedir()`, `JANGSEUNG_LOCAL_TOKEN_FILE`)으로 정하고 두 기본 자리를 함께 막는다. 받아들인 한계(같은 사용자의 프로세스는 막지 못한다)를 바꾸지 않는 이중 방어다
 */
function localTokenRefusal(input: HookInput, env: Readonly<Record<string, string | undefined>>): string | undefined {
  try {
    const gatewayRoot = readEnv(env, 'JANGSEUNG_AGENT_GATEWAY_DIR');
    // 관문 뿌리는 `defaultAgentGatewayRoot`와 같게 `path.resolve`한다. 두 기본 뿌리는 판정이 늘 함께 막는다(#1887)
    return native.terminalLocalTokenDeny(JSON.stringify(input), env.HOME ?? homedir(), readEnv(env, 'JANGSEUNG_LOCAL_TOKEN_FILE') ?? null, gatewayRoot ? path.resolve(gatewayRoot) : null) ?? undefined;
  } catch {
    return LOCAL_TOKEN_CHECK_FAILED;
  }
}

/** 막는 판정을 하는 처리가 던진 것을 서버 로그에 남긴다. 훅의 답에는 싣지 않는다 */
function logJudgeFailure(hook: string, error: unknown): void {
  console.error(`[b-studio] ${hook} 훅의 처리가 실패해 막았습니다:`, error instanceof Error ? error.message : String(error));
}

/** 본문이 입력 객체로 읽혔는가. 메타가 없으면(훅 서버를 거치지 않은 부름) 읽힌 것으로 본다 */
const readable = (meta: HookMeta | undefined): boolean => meta === undefined || meta.body === 'object';

/** 훅 종류 → 처리. 핸들러가 던지면 훅 서버가 5xx로 답하고, 훅 스크립트는 CLI를 막지 않는다(판정은 호스트의 게이트가 한다). 막는 판정을 하는 요청 시작·쓰기 직전만은 던지면 막는 답을 준다(#1498) */
export function terminalHookRoutes(handlers: TerminalGatewayHandlers, options: TerminalHookRouteOptions = {}): Record<`/${AgentHookEvent | 'ping'}` | '/v1/logs' | '/startup-check', (input: HookInput, meta?: HookMeta) => Promise<Record<string, unknown>>> {
  const routes = hookRoutes(handlers, options.env ?? process.env);
  // CLI의 훅 입력에는 대화 id(session_id)가 실린다(Claude Code는 모든 훅, Codex도 같은 이름). 텔레메트리와 ping은 훅 입력이 아니다.
  // 요청이 오간 뒤에만 오는 훅에서 기억한다(#1953): 시작·알림·종료만 오고 끝난 실행(요청 없이 나감)은 대화 기록 파일이 없어 이어 붙일 수 없는데, 그 id가 앞서 기억한 대화를 덮었다
  for (const name of ['/prompt', '/pre-tool', '/stop', '/stop-failure', '/activity'] as const) {
    const route = routes[name];
    routes[name] = async (input, meta) => {
      if (typeof input.session_id === 'string' && input.session_id) {
        try {
          handlers.conversation?.(input.session_id);
        } catch {
          // 이어 붙이기용 기록일 뿐이다. 판정과 훅의 답은 그대로 간다
        }
      }
      return route(input, meta);
    };
  }
  return routes;
}

function hookRoutes(handlers: TerminalGatewayHandlers, env: Readonly<Record<string, string | undefined>>): Record<`/${AgentHookEvent | 'ping'}` | '/v1/logs' | '/startup-check', (input: HookInput, meta?: HookMeta) => Promise<Record<string, unknown>>> {
  return {
    // CLI의 텔레메트리 로그(OTLP/HTTP JSON). 받아서 실행에 붙이고 빈 답(200)을 준다
    '/v1/logs': async (input, meta) => {
      // 읽지 못한 본문을 빈 내보내기로 세지 않는다. 5xx로 답한다(통로라 CLI는 그대로 돈다)
      if (!readable(meta)) throw new Error('텔레메트리 본문을 읽지 못했습니다');
      await handlers.telemetry(input);
      return answer('none');
    },
    // 터미널을 열기 전에 컨테이너에서 여기에 닿는지 묻는다
    '/ping': async () => answer('none'),
    '/session-start': async () => {
      const note = await handlers.note();
      return answer('session_start', note);
    },
    '/prompt': async (input, meta) => {
      // 요청 글을 읽지 못하면 읽기만 요청인지 알 수 없다. 보통 요청으로 열면 읽기만 약속이 풀린다: 보내지 않는다
      if (!readable(meta)) return answer('block', UNREADABLE_PROMPT_BLOCK);
      // 처리가 던지면 훅 서버는 5xx로 답하고 훅 스크립트는 5xx에 CLI를 막지 않는다: 한도 확인 없이 요청이 시작된다(#1498). 판정을 못 했으면 막는다
      let outcome: { blocked?: string; note?: string };
      try {
        outcome = await handlers.prompt(input);
      } catch (error) {
        logJudgeFailure('요청 시작', error);
        return answer('block', FAILED_PROMPT_BLOCK);
      }
      if (outcome.blocked) return answer('block', outcome.blocked);
      return answer('prompt_note', outcome.note);
    },
    '/pre-tool': async (input, meta) => {
      // 본문을 읽지 못한 도구 호출은 `{}`(도구 이름 없음)로 판정하면 읽기 도구도 아니고 경로도 없어 카드 쓰기 범위를 지나 허용이 된다: 막는다
      if (!readable(meta)) return answer('pre_tool_deny', UNREADABLE_PRE_TOOL_DENY);
      // 로컬 토큰 파일을 가리키는 셸·쓰기 도구는 세션의 처리(실행 열기·변경 전 기준)까지 가지 않고 막는다(#1850)
      const refusal = localTokenRefusal(input, env);
      if (refusal) return answer('pre_tool_deny', refusal);
      // 요청 시작과 같다: 쓰기 범위 판정이 던졌으면 허용이 아니라 거절이다(#1498)
      let outcome: Awaited<ReturnType<TerminalGatewayHandlers['preTool']>>;
      try {
        outcome = await handlers.preTool(input);
      } catch (error) {
        logJudgeFailure('쓰기 직전', error);
        return answer('pre_tool_deny', FAILED_PRE_TOOL_DENY);
      }
      if (outcome.deny) return answer('pre_tool_deny', outcome.deny);
      return answer('message', outcome.message);
    },
    // 경로를 받는 읽기 도구(#1850): 로컬 토큰 파일을 가리키는지만 본다. 세션의 처리를 부르지 않는다
    '/read-guard': async (input, meta) => {
      if (!readable(meta)) return answer('pre_tool_deny', UNREADABLE_READ_DENY);
      const refusal = localTokenRefusal(input, env);
      return refusal ? answer('pre_tool_deny', refusal) : answer('none');
    },
    '/stop': async (input) => {
      const { feedback, message } = await handlers.stop(input);
      return feedback ? answer('block', feedback) : answer('message', message);
    },
    '/session-end': async (input) => {
      await handlers.sessionEnd(input);
      return answer('none');
    },
    // 사용 한도 같은 API 오류로 턴이 끝났다(#1284). 닫고 빈 답(200)을 준다 — CLI는 이 답을 읽지 않는다
    '/stop-failure': async (input) => {
      await handlers.stopFailure(input);
      return answer('none');
    },
    // CLI가 확인 창·되묻기·입력 대기에서 멈췄다(B7). 알리기만 하고 빈 답(200)을 준다 — 결정을 바꾸지 않는다
    '/notification': async (input) => {
      await handlers.notification(input);
      return answer('none');
    },
    // 지켜보기만 한다(#920). 처리가 던져도 빈 답이다 — CLI는 이 답을 읽지 않고, 판정과 상관없다
    '/activity': async (input) => {
      await handlers.activity?.(input).catch(() => {});
      return answer('none');
    },
    '/statusline': async (input) => {
      await handlers.statusline?.(input).catch(() => {});
      return answer('none');
    },
    // 감싸개의 exec 직전 검사. 핸들러가 없으면 거절이다(열린 쪽은 "확인했고 문제가 없다"뿐). 던지면 5xx이고 감싸개는 띄우지 않는다
    '/startup-check': async (input) => {
      if (!handlers.startupCheck) return { refusal: '시작 파일을 검사할 수 없어 띄우지 않았습니다' };
      const refusal = await handlers.startupCheck(input);
      return refusal ? { refusal } : { ok: true };
    },
  };
}

export async function startTerminalGateway(handlers: TerminalGatewayHandlers, host?: string): Promise<TerminalGateway> {
  // 컨테이너 방식의 CLI는 호스트를 host.docker.internal로 부른다. 이 컴퓨터 방식의 CLI는 같은 컴퓨터라 루프백으로 부른다
  const gatewayHost = host ?? (sessionTerminalMode() === 'host' ? HOST_GATEWAY_HOST : AGENT_GATEWAY_HOST);
  // 컨테이너 방식은 그 이름을 더 받고, 이 컴퓨터 방식은 루프백 이름만 받는다(다른 이름으로 온 요청은 거부)
  const allowedHosts = gatewayHost === AGENT_GATEWAY_HOST ? [AGENT_GATEWAY_HOST] : [];
  let hook: HookServer | undefined;
  let tools: ToolServer | undefined;
  try {
    // 관측 수신(/v1/logs)에는 따로 만든 토큰을 쓴다(#1887): CLI 설정의 env(OTLP 머리글)에 실려 에이전트가 읽을 수 있는 값이라, 그 토큰으로는 훅을 부르지 못하게 한다
    hook = await startHookServer(terminalHookRoutes(handlers), { allowedHosts, scopedRoutes: [TELEMETRY_ROUTE] });
    tools = await startToolServer({ specs: handlers.toolSpecs, run: handlers.runTool, allowedHosts });
  } catch (error) {
    await hook?.close().catch(() => {});
    throw error;
  }
  const servers = [hook, tools];
  if (!hook.scopedToken) {
    await Promise.allSettled(servers.map((server) => server.close()));
    throw new Error('관문의 관측 토큰을 만들지 못했습니다');
  }
  return {
    address: {
      hookUrl: `http://${gatewayHost}:${hook.port}`,
      hookToken: hook.token,
      telemetryToken: hook.scopedToken,
      mcpUrl: `http://${gatewayHost}:${tools.port}/mcp`,
      mcpToken: tools.token,
    },
    async close() {
      await Promise.allSettled(servers.map((server) => server.close()));
    },
  };
}

interface GatewayEntry {
  /** 띄우는 중이거나 띄운 관문. 동시에 여러 번 불려도 하나만 띄운다 */
  starting: Promise<TerminalGateway>;
}

// 개발 서버의 HMR로 모듈이 다시 로드돼도 떠 있는 관문(열린 터미널이 그 주소를 들고 있다)을 잃지 않도록 전역에 둔다
const globalStore = globalThis as typeof globalThis & { __bStudioTerminalGateways?: Map<string, GatewayEntry> };
const gateways = (globalStore.__bStudioTerminalGateways ??= new Map());

/** 세션의 관문이 떠 있게 하고 그 주소를 돌려준다. handlers는 세션을 id로 찾아야 한다(세션 객체는 이어서 작업할 때 바뀐다) */
export async function ensureSessionGateway(sessionId: string, handlers: () => TerminalGatewayHandlers, start: typeof startTerminalGateway = startTerminalGateway): Promise<AgentGatewayAddress> {
  let entry = gateways.get(sessionId);
  if (!entry) {
    const created: GatewayEntry = { starting: start(handlers()) };
    entry = created;
    gateways.set(sessionId, created);
    // 띄우지 못했으면 자리를 비워 다음에 다시 해 보게 한다
    created.starting.catch(() => {
      if (gateways.get(sessionId) === created) gateways.delete(sessionId);
    });
  }
  return (await entry.starting).address;
}

/** 세션이 멈출 때 부른다. 띄우는 중이면 끝나기를 기다렸다가 닫는다 */
export async function closeSessionGateway(sessionId: string): Promise<void> {
  const entry = gateways.get(sessionId);
  if (!entry) return;
  gateways.delete(sessionId);
  const gateway = await entry.starting.catch(() => undefined);
  await gateway?.close();
}
