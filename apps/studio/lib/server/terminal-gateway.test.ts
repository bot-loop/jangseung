import { request as httpRequest } from 'node:http';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { closeSessionGateway, ensureSessionGateway, startTerminalGateway, terminalHookRoutes, type TerminalGateway, type TerminalGatewayHandlers } from './terminal-gateway';

const opened: TerminalGateway[] = [];
afterEach(async () => {
  vi.unstubAllEnvs();
  for (const gateway of opened.splice(0)) await gateway.close();
});

function handlers(overrides: Partial<TerminalGatewayHandlers> = {}): TerminalGatewayHandlers {
  return {
    note: async () => undefined,
    prompt: async () => ({}),
    preTool: async () => ({}),
    stop: async () => ({}),
    sessionEnd: async () => {},
    stopFailure: async () => {},
    notification: async () => {},
    telemetry: async () => {},
    toolSpecs: () => [{ name: 'run_in_service', description: '서비스에서 명령 실행', input_schema: { type: 'object', properties: { service: { type: 'string', description: '서비스' } }, required: ['service'] } }] as never,
    runTool: async (name, args) => ({ ok: true, content: `${name} ${JSON.stringify(args)}` }),
    ...overrides,
  };
}

/** 컨테이너가 부르는 것처럼 Host를 host.docker.internal로 싣는다(fetch는 Host를 못 바꾼다) */
function post(url: string, token: string, body: unknown, host?: string): Promise<{ status: number; body: unknown }> {
  const target = new URL(url);
  return new Promise((resolve, reject) => {
    const request = httpRequest(
      { host: '127.0.0.1', port: target.port, path: target.pathname + target.search, method: 'POST', headers: { host: host ?? target.host, 'content-type': 'application/json', authorization: `Bearer ${token}` } },
      (response) => {
        const chunks: Buffer[] = [];
        response.on('data', (chunk: Buffer) => chunks.push(chunk));
        response.on('end', () => resolve({ status: response.statusCode ?? 0, body: JSON.parse(Buffer.concat(chunks).toString('utf8') || 'null') }));
      },
    );
    request.on('error', reject);
    request.end(JSON.stringify(body));
  });
}

describe('API 오류로 턴이 끝났을 때의 훅(#1284)', () => {
  it('/stop-failure는 처리를 받은 입력으로 부르고 빈 답을 준다. 처리가 던지면 던진다(훅 서버가 5xx로 답하고 CLI는 이 답을 읽지 않는다)', async () => {
    const inputs: unknown[] = [];
    const routes = terminalHookRoutes(handlers({ stopFailure: async (input) => void inputs.push(input) }));
    expect(await routes['/stop-failure']({ hook_event_name: 'StopFailure', error: 'rate_limit' })).toEqual({});
    expect(inputs).toEqual([{ hook_event_name: 'StopFailure', error: 'rate_limit' }]);
    const failing = terminalHookRoutes(handlers({ stopFailure: async () => { throw new Error('닫지 못했습니다'); } }));
    await expect(failing['/stop-failure']({ error: 'unknown' })).rejects.toThrow('닫지 못했습니다');
  });
});

describe('CLI 대화 id를 훅 입력에서 받는다(#872)', () => {
  it('요청이 오간 뒤에만 오는 훅(요청·쓰기 직전·턴의 끝·활동·실패 끝)의 session_id를 알린다. 시작·알림·종료와 텔레메트리·ping, id 없는 입력은 알리지 않는다(#1953)', async () => {
    const seen: string[] = [];
    const routes = terminalHookRoutes(handlers({ conversation: (id) => void seen.push(id) }));
    await routes['/session-start']({ session_id: 'a1' });
    await routes['/prompt']({ session_id: 'a2', prompt: '고쳐줘' });
    await routes['/pre-tool']({ session_id: 'a3' });
    await routes['/stop']({ session_id: 'a4' });
    await routes['/notification']({ session_id: 'a5' });
    await routes['/session-end']({ session_id: 'a6' });
    await routes['/activity']({ session_id: 'a7' });
    await routes['/stop-failure']({ session_id: 'a8' });
    await routes['/v1/logs']({ session_id: 'x1' });
    await routes['/ping']({ session_id: 'x2' });
    await routes['/prompt']({ prompt: '고쳐줘' });
    await routes['/prompt']({ session_id: 42 });
    // 시작·알림·종료만 온 실행(요청 없이 끝남)은 대화 기록 파일이 없어 이어 붙일 수 없다. 앞서 기억한 대화를 덮으면 안 된다
    expect(seen).toEqual(['a2', 'a3', 'a4', 'a7', 'a8']);
  });

  it('대화 id를 받다가 던져도 훅의 답은 그대로 간다(판정과 상관없는 기록이다)', async () => {
    const routes = terminalHookRoutes(
      handlers({
        conversation: () => {
          throw new Error('저장 실패');
        },
        stop: async () => ({ feedback: '테스트 실패' }),
      }),
    );
    expect(await routes['/stop']({ session_id: 'a1' })).toEqual({ decision: 'block', reason: '테스트 실패' });
  });
});

describe('관문의 훅 답 (CLI의 규약으로 옮긴다, 이슈 #673)', () => {
  it('요청을 막을 때만 막는 꼴을 낸다. 알릴 것이 있으면 그 요청의 맥락에 덧붙인다', async () => {
    expect(await terminalHookRoutes(handlers())['/prompt']({ prompt: '고쳐줘' })).toEqual({});
    expect(await terminalHookRoutes(handlers({ prompt: async () => ({ note: '앞 요청의 변경을 되돌렸습니다' }) }))['/prompt']({})).toEqual({
      hookSpecificOutput: { hookEventName: 'UserPromptSubmit', additionalContext: '앞 요청의 변경을 되돌렸습니다' },
    });
    // 막는 요청에는 덧붙이지 않는다(에이전트에게 가지 않는 요청이다)
    expect(await terminalHookRoutes(handlers({ prompt: async () => ({ blocked: '실행 중', note: '알림' }) }))['/prompt']({})).toEqual({ decision: 'block', reason: '실행 중' });
    expect(await terminalHookRoutes(handlers({ prompt: async () => ({ blocked: '대화 창의 요청이 실행 중입니다' }) }))['/prompt']({})).toEqual({ decision: 'block', reason: '대화 창의 요청이 실행 중입니다' });
  });

  it('턴의 끝: 검증 결과가 있으면 멈추지 못하게 하고 그 글을 돌려준다. 통과하면 사용자에게만 한 줄 알린다', async () => {
    expect(await terminalHookRoutes(handlers({ stop: async () => ({ feedback: '테스트 실패' }) }))['/stop']({})).toEqual({ decision: 'block', reason: '테스트 실패' });
    expect(await terminalHookRoutes(handlers({ stop: async () => ({ message: '검증 통과 — 체크포인트 abc1234' }) }))['/stop']({})).toEqual({ systemMessage: '검증 통과 — 체크포인트 abc1234' });
    expect(await terminalHookRoutes(handlers())['/stop']({})).toEqual({});
    // 둘 다 오면 막는 쪽이다. 실패한 검증을 "알림"으로 흘려보내지 않는다
    expect(await terminalHookRoutes(handlers({ stop: async () => ({ feedback: '실패', message: '통과' }) }))['/stop']({})).toEqual({ decision: 'block', reason: '실패' });
  });

  it('쓰기 직전: 거절은 CLI의 거절 꼴로, 알림은 막지 않는 한 줄로', async () => {
    expect(await terminalHookRoutes(handlers({ preTool: async () => ({ deny: '요청을 닫았습니다' }) }))['/pre-tool']({})).toEqual({
      hookSpecificOutput: { hookEventName: 'PreToolUse', permissionDecision: 'deny', permissionDecisionReason: '요청을 닫았습니다' },
    });
    expect(await terminalHookRoutes(handlers({ preTool: async () => ({ message: '기준 없이 진행합니다' }) }))['/pre-tool']({})).toEqual({ systemMessage: '기준 없이 진행합니다' });
    expect(await terminalHookRoutes(handlers())['/pre-tool']({})).toEqual({});
  });

  it('닿는지 묻는 요청에는 빈 답을 준다(처리를 부르지 않는다)', async () => {
    expect(await terminalHookRoutes(handlers())['/ping']({})).toEqual({});
  });

  it('사람을 기다리는 알림(Notification)을 처리에 넘기고 빈 답을 준다(결정을 바꾸는 꼴은 내지 않는다, B7)', async () => {
    const seen: unknown[] = [];
    const routes = terminalHookRoutes(handlers({ notification: async (input) => void seen.push(input) }));
    const input = { notification_type: 'permission_prompt', message: 'Do you want to create …?' };
    expect(await routes['/notification'](input)).toEqual({});
    expect(seen).toEqual([input]);
    // 처리하지 않아도(빈 처리기) 빈 답이다 — 알림은 판정이 아니다
    expect(await terminalHookRoutes(handlers())['/notification']({ notification_type: 'idle_prompt' })).toEqual({});
  });

  it('지켜보는 훅(activity)과 상태 줄(statusline)은 처리에 넘기고 언제나 빈 답을 준다. 처리가 던져도 같다(#920)', async () => {
    const seen: Array<[string, unknown]> = [];
    const routes = terminalHookRoutes(handlers({ activity: async (input) => void seen.push(['activity', input]), statusline: async (input) => void seen.push(['statusline', input]) }));
    expect(await routes['/activity']({ hook_event_name: 'PostToolUse', tool_name: 'Read' })).toEqual({});
    expect(await routes['/statusline']({ context_window: { used_percentage: 3 } })).toEqual({});
    expect(seen).toEqual([
      ['activity', { hook_event_name: 'PostToolUse', tool_name: 'Read' }],
      ['statusline', { context_window: { used_percentage: 3 } }],
    ]);
    const throwing = terminalHookRoutes(handlers({ activity: async () => { throw new Error('x'); }, statusline: async () => { throw new Error('y'); } }));
    expect(await throwing['/activity']({})).toEqual({});
    expect(await throwing['/statusline']({})).toEqual({});
    // 처리가 없는 옛 처리기도 빈 답이다
    expect(await terminalHookRoutes(handlers())['/activity']({})).toEqual({});
  });

  it('대화의 시작: 안내 글이 있으면 맥락에 덧붙인다', async () => {
    expect(await terminalHookRoutes(handlers({ note: async () => '# jangseung\n안내' }))['/session-start']({})).toEqual({ hookSpecificOutput: { hookEventName: 'SessionStart', additionalContext: '# jangseung\n안내' } });
    expect(await terminalHookRoutes(handlers())['/session-start']({})).toEqual({});
  });
});

describe('관문 서버', () => {
  it('컨테이너가 부르는 이름으로 온 요청을 받는다. 주소는 컨테이너에서 호스트를 부르는 이름으로 내준다', async () => {
    // 기본 방식이 이 컴퓨터(host)로 바뀌어(ADR-173 덧붙임), 컨테이너 방식은 환경 변수로 명시한다
    vi.stubEnv('JANGSEUNG_TERMINAL', 'container');
    const seen: unknown[] = [];
    const gateway = await startTerminalGateway(
      handlers({
        prompt: async (input) => {
          seen.push(input);
          return {};
        },
      }),
    );
    opened.push(gateway);
    expect(Object.keys(gateway.address).sort()).toEqual(['hookToken', 'hookUrl', 'mcpToken', 'mcpUrl', 'telemetryToken']);
    expect(gateway.address.hookUrl).toMatch(/^http:\/\/host\.docker\.internal:\d+$/);
    expect(gateway.address.mcpUrl).toMatch(/^http:\/\/host\.docker\.internal:\d+\/mcp$/);
    // 두 서버의 토큰은 다르다
    expect(gateway.address.hookToken).not.toBe(gateway.address.mcpToken);

    const url = `${gateway.address.hookUrl}/prompt`;
    const host = new URL(url).host;
    expect(await post(url, gateway.address.hookToken!, { prompt: '고쳐줘' }, host)).toEqual({ status: 200, body: {} });
    expect(seen).toEqual([{ prompt: '고쳐줘' }]);
    // 다른 이름으로 부르면(브라우저가 이 포트를 다른 사이트의 이름으로 부르게 만든 경우) 받지 않는다
    expect((await post(url, gateway.address.hookToken!, {}, 'evil.example.com')).status).toBe(403);
    // 도구 서버의 토큰으로는 훅을 부를 수 없다
    expect((await post(url, gateway.address.mcpToken!, {}, host)).status).toBe(401);
    expect(seen).toHaveLength(1);
  });

  it('텔레메트리 로그(/v1/logs)를 받아 처리에 넘기고 빈 답(200)을 준다. 토큰·Host 규칙은 훅과 같다', async () => {
    const seen: unknown[] = [];
    const gateway = await startTerminalGateway(handlers({ telemetry: async (body) => void seen.push(body) }), '127.0.0.1');
    opened.push(gateway);
    const url = `${gateway.address.hookUrl}/v1/logs`;
    const port = new URL(url).port;
    const body = { resourceLogs: [{ scopeLogs: [{ logRecords: [] }] }] };
    expect(await post(url, gateway.address.hookToken!, body, `127.0.0.1:${port}`)).toEqual({ status: 200, body: {} });
    expect(seen).toEqual([body]);
    // 토큰이 틀리면 받지 않는다
    expect((await post(url, 'wrong-token', body, `127.0.0.1:${port}`)).status).toBe(401);
    // 루프백이 아닌 Host는 받지 않는다
    expect((await post(url, gateway.address.hookToken!, body, `host.docker.internal:${port}`)).status).toBe(403);
    expect(seen).toHaveLength(1);
  });

  it('관측 토큰(CLI 설정의 env에 싣는 값)은 /v1/logs만 부르고 훅 라우트는 401이다(#1887)', async () => {
    const called: string[] = [];
    const note = (name: string) => async () => {
      called.push(name);
      return {};
    };
    const gateway = await startTerminalGateway(
      handlers({ telemetry: async () => void called.push('telemetry'), stop: note('stop') as never, prompt: note('prompt') as never, preTool: note('preTool') as never, sessionEnd: async () => void called.push('sessionEnd') }),
      '127.0.0.1',
    );
    opened.push(gateway);
    const { hookUrl, hookToken, telemetryToken, mcpToken } = gateway.address;
    expect(telemetryToken).toMatch(/^[0-9a-f]{48}$/);
    expect(new Set([hookToken, telemetryToken, mcpToken]).size).toBe(3);
    const port = new URL(hookUrl).port;
    const host = `127.0.0.1:${port}`;
    expect(await post(`${hookUrl}/v1/logs`, telemetryToken, {}, host)).toEqual({ status: 200, body: {} });
    for (const route of ['/stop', '/prompt', '/pre-tool', '/read-guard', '/session-start', '/session-end', '/stop-failure', '/notification', '/activity', '/statusline', '/startup-check', '/ping']) {
      expect((await post(`${hookUrl}${route}`, telemetryToken, { tool_name: 'Write' }, host)).status, route).toBe(401);
    }
    for (const near of ['/v1/logs/', '/V1/logs', '/v1/logs?x=1', '/v1//logs']) {
      expect((await post(`${hookUrl}${near}`, telemetryToken, {}, host)).status, near).toBe(401);
    }
    expect(called).toEqual(['telemetry']);
    // 훅 토큰은 그대로 모든 라우트를 부른다
    expect((await post(`${hookUrl}/stop`, hookToken, {}, host)).status).toBe(200);
    expect((await post(`${hookUrl}/v1/logs`, hookToken, {}, host)).status).toBe(200);
  });

  it('이 컴퓨터 방식이면 루프백 호스트로 열고, host.docker.internal로 온 요청은 받지 않는다', async () => {
    const gateway = await startTerminalGateway(handlers(), '127.0.0.1');
    opened.push(gateway);
    expect(gateway.address.hookUrl).toMatch(/^http:\/\/127\.0\.0\.1:\d+$/);
    expect(gateway.address.mcpUrl).toMatch(/^http:\/\/127\.0\.0\.1:\d+\/mcp$/);

    const url = `${gateway.address.hookUrl}/prompt`;
    const port = new URL(url).port;
    // 루프백 이름(127.0.0.1)으로 온 요청은 받는다
    expect((await post(url, gateway.address.hookToken!, { prompt: '고쳐줘' }, `127.0.0.1:${port}`)).status).toBe(200);
    // 컨테이너 방식의 이름으로 온 요청은 받지 않는다(허용 목록에 넣지 않았다)
    expect((await post(url, gateway.address.hookToken!, {}, `host.docker.internal:${port}`)).status).toBe(403);
  });

  it('jangseung 도구를 MCP로 내주고 호출을 처리에 넘긴다', async () => {
    const gateway = await startTerminalGateway(handlers());
    opened.push(gateway);
    // MCP의 요청 하나(JSON-RPC)를 컨테이너가 부르는 이름으로 보낸다. 답은 JSON이거나 이벤트 한 줄이다
    const call = async (method: string, params: unknown, token = gateway.address.mcpToken!): Promise<{ status: number; result?: { tools?: Array<{ name: string }>; content?: unknown } }> => {
      const url = new URL(gateway.address.mcpUrl!);
      return new Promise((resolve, reject) => {
        const request = httpRequest(
          { host: '127.0.0.1', port: url.port, path: url.pathname, method: 'POST', headers: { host: url.host, 'content-type': 'application/json', accept: 'application/json, text/event-stream', authorization: `Bearer ${token}` } },
          (response) => {
            const chunks: Buffer[] = [];
            response.on('data', (chunk: Buffer) => chunks.push(chunk));
            response.on('end', () => {
              const text = Buffer.concat(chunks).toString('utf8');
              const data = text.split('\n').find((line) => line.startsWith('data: '))?.slice(6) ?? text;
              resolve({ status: response.statusCode ?? 0, result: (JSON.parse(data || '{}') as { result?: never }).result });
            });
          },
        );
        request.on('error', reject);
        request.end(JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }));
      });
    };
    const listed = await call('tools/list', {});
    expect(listed.status).toBe(200);
    expect(listed.result?.tools?.map((tool) => tool.name)).toEqual(['run_in_service']);
    const called = await call('tools/call', { name: 'run_in_service', arguments: { service: 'api' } });
    expect(called.result?.content).toEqual([{ type: 'text', text: 'run_in_service {"service":"api"}' }]);
    // 훅 서버의 토큰으로는 도구를 부를 수 없다
    expect((await call('tools/list', {}, gateway.address.hookToken!)).status).toBe(401);
  });

  it('처리가 던지면 5xx로 답한다. 훅 스크립트는 이것을 막는 답으로 읽지 않는다', async () => {
    const gateway = await startTerminalGateway(
      handlers({
        stop: async () => {
          throw new Error('멈춘 세션입니다');
        },
      }),
    );
    opened.push(gateway);
    const url = `${gateway.address.hookUrl}/stop`;
    expect(await post(url, gateway.address.hookToken!, {}, new URL(url).host)).toEqual({ status: 500, body: { error: '멈춘 세션입니다' } });
  });
});

describe('세션의 관문', () => {
  it('세션마다 하나만 띄운다. 동시에 불려도, 터미널을 다시 열어도 같은 것을 쓴다', async () => {
    let started = 0;
    const start = async (given: TerminalGatewayHandlers): Promise<TerminalGateway> => {
      started += 1;
      await new Promise((resolve) => setTimeout(resolve, 5));
      const gateway = await startTerminalGateway(given);
      opened.push(gateway);
      return gateway;
    };
    const [first, second] = await Promise.all([ensureSessionGateway('s-one', handlers, start), ensureSessionGateway('s-one', handlers, start)]);
    expect(first).toBe(second);
    expect(await ensureSessionGateway('s-one', handlers, start)).toBe(first);
    expect(started).toBe(1);
    // 다른 세션은 다른 관문이다(다른 포트, 다른 토큰)
    const other = await ensureSessionGateway('s-two', handlers, start);
    expect(other.hookToken).not.toBe(first.hookToken);
    expect(started).toBe(2);
    await closeSessionGateway('s-one');
    await closeSessionGateway('s-two');
  });

  it('닫으면 그 주소로는 더 닿지 않고, 다시 열면 새 토큰을 쓴다', async () => {
    const env = await ensureSessionGateway('s-close', handlers);
    const url = `${env.hookUrl}/prompt`;
    expect((await post(url, env.hookToken!, {}, new URL(url).host)).status).toBe(200);
    await closeSessionGateway('s-close');
    await expect(post(url, env.hookToken!, {}, new URL(url).host)).rejects.toThrow();
    const again = await ensureSessionGateway('s-close', handlers);
    expect(again.hookToken).not.toBe(env.hookToken);
    await closeSessionGateway('s-close');
  });

  it('띄우지 못하면 자리를 비워 다음에 다시 해 본다', async () => {
    let attempts = 0;
    const failing = async (): Promise<TerminalGateway> => {
      attempts += 1;
      throw new Error('포트를 열지 못했습니다');
    };
    await expect(ensureSessionGateway('s-fail', handlers, failing)).rejects.toThrow('포트를 열지 못했습니다');
    await expect(ensureSessionGateway('s-fail', handlers, failing)).rejects.toThrow('포트를 열지 못했습니다');
    expect(attempts).toBe(2);
  });
});
