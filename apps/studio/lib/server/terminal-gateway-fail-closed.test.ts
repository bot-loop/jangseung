import { describe, expect, it, vi } from 'vitest';
import { FAILED_PRE_TOOL_DENY, FAILED_PROMPT_BLOCK, terminalHookRoutes, type TerminalGatewayHandlers } from './terminal-gateway';

/**
 * 막는 판정을 하는 훅(요청 시작, 쓰기 직전)의 처리가 던졌을 때(#1498). 옛 코드는 그대로 던져 훅 서버가 5xx로 답했고,
 * 훅 스크립트는 5xx에 CLI를 막지 않는다: 사용량 파일이 깨지면 한도 확인 없이 요청이 시작됐다.
 * 판정을 끝까지 하지 못했으면 통과가 아니라 막는다.
 */
function handlers(over: Partial<TerminalGatewayHandlers>): TerminalGatewayHandlers {
  return {
    note: async () => undefined,
    prompt: async () => ({}),
    preTool: async () => ({}),
    stop: async () => ({ message: '닫았습니다' }),
    sessionEnd: async () => {},
    stopFailure: async () => {},
    notification: async () => {},
    telemetry: async () => {},
    toolSpecs: () => [] as never,
    runTool: async () => ({ ok: true, content: '' }),
    ...over,
  } as TerminalGatewayHandlers;
}

describe('막는 판정 훅의 처리가 던지면 막는다', () => {
  it('요청 시작 처리가 던지면 5xx가 아니라 막는 답을 준다(까닭의 원문은 싣지 않는다)', async () => {
    const logged = vi.spyOn(console, 'error').mockImplementation(() => {});
    try {
      const routes = terminalHookRoutes(handlers({ prompt: async () => { throw new Error('/secret/path/tokens.json을 읽지 못했습니다'); } }));
      const answer = await routes['/prompt']({ prompt: '구조를 설명해 줘' });
      expect(answer).toEqual({ decision: 'block', reason: FAILED_PROMPT_BLOCK });
      expect(JSON.stringify(answer)).not.toContain('/secret/path');
    } finally {
      logged.mockRestore();
    }
  });

  it('쓰기 직전 처리가 던지면 5xx가 아니라 도구를 거절한다', async () => {
    const logged = vi.spyOn(console, 'error').mockImplementation(() => {});
    try {
      const routes = terminalHookRoutes(handlers({ preTool: async () => { throw new Error('쓰기 범위를 읽지 못했습니다'); } }));
      // CLI는 훅 입력에 cwd를 싣는다. 없으면 상대 경로가 어디를 가리키는지 몰라 로컬 토큰 판정이 먼저 막는다(#1850)
      const answer = await routes['/pre-tool']({ tool_name: 'Write', tool_input: { file_path: 'a.ts' }, cwd: '/w' });
      expect(answer).toEqual({ hookSpecificOutput: { hookEventName: 'PreToolUse', permissionDecision: 'deny', permissionDecisionReason: FAILED_PRE_TOOL_DENY } });
    } finally {
      logged.mockRestore();
    }
  });

  it('던지지 않으면 지금처럼 답한다', async () => {
    const routes = terminalHookRoutes(handlers({ prompt: async () => ({ blocked: '한도를 넘었습니다' }), preTool: async () => ({ deny: '범위 밖입니다' }) }));
    expect(await routes['/prompt']({ prompt: 'x' })).toEqual({ decision: 'block', reason: '한도를 넘었습니다' });
    expect(await routes['/pre-tool']({ tool_name: 'Write' })).toMatchObject({ hookSpecificOutput: { permissionDecision: 'deny', permissionDecisionReason: '범위 밖입니다' } });
  });
});
