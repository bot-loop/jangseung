import { randomBytes } from 'node:crypto';
import { encodeLoneSurrogates, native } from '@jangseung/sandbox';

/**
 * 에이전트 CLI의 훅 명령이 부르는 서버(이슈 #670·#673).
 * 요청 본문은 CLI가 훅에 준 JSON이고, 응답은 CLI가 훅의 출력으로 읽을 JSON이다. 127.0.0.1의 임의 포트에만 열고,
 * 서버마다 새로 만든 bearer 토큰이 맞는 요청만 받는다.
 *
 * 전송은 Rust가 한다(ADR-201, crates/jangseung-io/src/loopback_server.rs): 포트 열기, Host·토큰 확인, 메서드와 요청 대상 원문의 라우트 비교,
 * 본문 4MiB 상한, 닫기. 여기는 Rust가 넘긴 원래 바이트를 옛 서버와 똑같이 읽고(`JSON.parse`) 처리를 부른다. 값을 꺼내는 일은 `JSON.parse`에 남긴다.
 * `JSON.parse`와 받는 입력이 다르면(짝 없는 서로게이트 이스케이프, 중복 키, 큰 수) 입력의 값이 달라지기 때문이다. 읽혔는지의 종류는 ADR-219에서 코어가 가른다(`readHookBody`).
 * 옛 `node:http` 서버는 지웠다(#1347).
 */

/** CLI가 훅에 준 입력. 필드는 훅 종류마다 달라 쓰는 쪽이 꺼내 확인한다(바깥에서 온 값이다) */
export type HookInput = Readonly<Record<string, unknown>>;
/**
 * 요청 본문이 어떻게 읽혔는가(ADR-219): `object`는 입력 객체로 읽었다. `empty`는 본문이 없고, `not_object`는 JSON이지만 객체가 아니고, `invalid`는 JSON이 아니다.
 * 셋 다 입력은 `{}`다(옛 서버와 같다). 막는 판정이 쓰는 훅(쓰기 직전, 요청 시작)은 `object`가 아니면 읽지 못한 것으로 보고 거절해야 한다 — `{}`로 판정하면 도구 이름이 없는 것으로 읽어 허용이 될 수 있다
 */
export type HookBodyKind = 'empty' | 'object' | 'not_object' | 'invalid';
export interface HookMeta {
  body: HookBodyKind;
}
export type HookHandler = (input: HookInput, meta?: HookMeta) => Promise<Record<string, unknown>>;

/**
 * 훅 요청 본문(Rust가 4MiB 상한을 읽기 전에 건 뒤 넘긴 바이트)을 읽는다. 종류는 Rust 코어가 가르고(`terminal::watch::hook_body_kind`),
 * 값은 `JSON.parse`로 꺼낸다. 둘이 어긋나면(코어는 객체로 읽는데 `JSON.parse`가 던지거나, 코어가 읽지 못하는데 `JSON.parse`는 읽는다) 읽지 못한 것으로 둔다 — 거절하는 쪽이다.
 * 옛 구현은 `legacyHookInput`(#1347에서 지움)이었다
 */
export function readHookBody(body: Buffer): { input: HookInput; kind: HookBodyKind } {
  const named = native.terminalHookBodyKind(body);
  const kind: HookBodyKind = named === 'empty' || named === 'object' || named === 'not_object' ? named : 'invalid';
  if (kind !== 'object') return { input: {}, kind };
  try {
    const parsed: unknown = JSON.parse(body.toString('utf8'));
    if (typeof parsed === 'object' && parsed !== null && !Array.isArray(parsed)) return { input: parsed as HookInput, kind };
    return { input: {}, kind: 'not_object' };
  } catch {
    return { input: {}, kind: 'invalid' };
  }
}

export interface HookServer {
  /** 뒤에 경로(/stop 등)를 붙여 부른다 */
  url: string;
  port: number;
  /** 모든 라우트를 부르는 토큰 */
  token: string;
  /** `scopedRoutes`의 라우트만 부르는 토큰(#1887). `scopedRoutes`를 주지 않았으면 없다 */
  scopedToken?: string;
  close(): Promise<void>;
}

export interface HookServerOptions {
  /**
   * 루프백 말고도 받을 Host 이름. 컨테이너 안의 CLI는 호스트를 `host.docker.internal`로 부르므로 그 이름을 여기에 넣는다.
   * 넣지 않으면 루프백 이름만 받는다(브라우저가 다른 이름으로 이 포트를 부르게 만드는 DNS 재바인딩을 막는다)
   */
  allowedHosts?: readonly string[];
  /**
   * 따로 만든 토큰(`scopedToken`)으로만 부를 수 있는 라우트(#1887). 관측 수신처럼 에이전트의 환경에 실릴 수 있는 값을 훅 토큰과 나눈다.
   * 그 토큰으로 다른 라우트를 부르면 401이다. 라우트는 Rust가 처리기에 넘기는 번호와 같은 비교로 고른다
   */
  scopedRoutes?: readonly string[];
}

export async function startHookServer(routes: Readonly<Record<string, HookHandler>>, { allowedHosts = [], scopedRoutes }: HookServerOptions = {}): Promise<HookServer> {
  const token = randomBytes(24).toString('hex');
  const scopedToken = scopedRoutes === undefined ? undefined : randomBytes(24).toString('hex');
  const scopedTokens = scopedToken === undefined ? [] : [{ token: scopedToken, routes: (scopedRoutes ?? []).map(encodeLoneSurrogates) }];
  // 옛 서버는 `Object.hasOwn(routes, url)`로 요청마다 찾았다. 이름은 시작할 때의 것으로 고정하고(Rust가 요청 대상 원문과 견준다), 처리는 부를 때 찾는다
  const names = Object.getOwnPropertyNames(routes);
  const { id, port } = await native.startLoopbackServer(token, allowedHosts.map(encodeLoneSurrogates), names.map(encodeLoneSurrogates), scopedTokens, async ({ route, body }) => {
    const handler = Object.hasOwn(routes, names[route] ?? '') ? routes[names[route] as string] : undefined;
    if (!handler) return reply(404, { error: 'not found' });
    // 읽지 못한 본문은 입력 `{}`로 처리를 부르되 `meta.body`로 알린다. 막는 판정이 쓰는 훅은 그것을 보고 거절한다
    const { input, kind } = readHookBody(body);
    try {
      return reply(200, await handler(input, { body: kind }));
    } catch (error) {
      // 5xx로 답한다. 훅 명령이 이것을 어떻게 다룰지는 쓰는 쪽이 정한다(관문 러너의 PreToolUse는 거절로 바꾼다)
      return reply(500, { error: error instanceof Error ? error.message : String(error) });
    }
  });
  let closed = false;
  return {
    url: `http://127.0.0.1:${port}`,
    port,
    token,
    ...(scopedToken === undefined ? {} : { scopedToken }),
    async close() {
      if (closed) return;
      closed = true;
      await native.closeLoopbackServer(id);
    },
  };
}

function reply(status: number, body: unknown): { status: number; body: Buffer } {
  return { status, body: Buffer.from(JSON.stringify(body) ?? '', 'utf8') };
}
