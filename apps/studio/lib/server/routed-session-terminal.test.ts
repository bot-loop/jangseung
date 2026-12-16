import { mkdtemp } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { StudioEvent } from '@/lib/studio-events';

/**
 * 새 요청을 터미널로 보낸다(#836). 규칙으로 고른 AI의 CLI 터미널을 열고, CLI가 뜨면 첫 요청을 붙여 넣는다.
 * 세션·프로젝트는 가짜, 규칙 파일과 고르기는 진짜 코드다. 터미널은 가짜 driver로 바꿔 끼운다
 */
const fake = vi.hoisted(() => ({
  notReady: {} as Record<string, string>,
  created: [] as Array<{ projectId: string; options: Record<string, unknown> }>,
  designError: undefined as string | undefined,
  /** 확인 선언 변경 허용을 켠 세션(#916) */
  armed: [] as string[],
  /** 세션마다 지금 켜져 있는 확인 선언 변경 허용 표시(#1848). 끄기도 적는다 */
  flags: {} as Record<string, boolean>,
}));

vi.mock('./sessions', async () => {
  const { StudioError } = await import('./errors');
  return {
    allowedBackends: () => new Set(['claude-code', 'codex', 'commandcode', 'opencode', 'gemini', 'api']),
    resolveSessionBackend: () => 'claude-code',
    assertBackendReady: async (backend: string) => {
      if (fake.notReady[backend]) throw new StudioError(409, fake.notReady[backend]);
    },
    createSession: async (projectId: string, _owner: string, _workspace: string, options: Record<string, unknown>) => {
      fake.created.push({ projectId, options });
      return { id: `s${fake.created.length}`, projectId, backend: options.backend };
    },
    setTerminalCheckChanges: (id: string, allow: boolean) => {
      if (allow) fake.armed.push(id);
      fake.flags[id] = allow;
      return allow;
    },
  };
});
vi.mock('./projects', () => ({ findProject: async (id: string) => (id === 'orders' ? { root: '/tmp/orders', spec: { name: 'orders' } } : undefined) }));
vi.mock('./design-pipeline', () => ({
  assertDesignApprovedForRequest: async () => {
    if (fake.designError) throw new Error(fake.designError);
  },
}));

import { resetBackendRulesCache, saveBackendRules } from './backend-rules';
import { resetProjectModelDefaultsCache } from './model-defaults';
import { startRoutedSession, type RoutedTerminalDeps } from './routed-session';

/**
 * 가짜 터미널. open이 받은 첫 요청을 기록하고, 받는다고 한 백엔드면 쓴 것으로 돌려준다. 실행 시작(run_started)은 startAfter ms 뒤에 보낸다
 * (주지 않으면 보내지 않는다). driver에 키 입력 자리가 없다: 첫 요청은 CLI 실행 인자로만 간다
 */
function terminal(options: { startAfter?: number; mode?: 'host' | 'container'; allowed?: boolean; accepts?: boolean; openFails?: string } = {}) {
  const opened: Array<{ id: string; initialPrompt?: string }> = [];
  const listeners = new Map<string, (event: StudioEvent) => void>();
  const deps: Partial<RoutedTerminalDeps> = {
    allowed: () => options.allowed ?? true,
    mode: () => options.mode ?? 'host',
    driver: {
      open: async (id, initialPrompt) => {
        opened.push({ id, ...(initialPrompt !== undefined ? { initialPrompt } : {}) });
        if (options.openFails) throw new Error(options.openFails);
        if (options.startAfter !== undefined) setTimeout(() => listeners.get(id)?.({ type: 'run_started', runId: 'run-t', via: 'terminal', request: 'x' } as unknown as StudioEvent), options.startAfter);
        return { initialPromptUsed: options.accepts ?? true };
      },
    },
    subscribe: (id, listener) => {
      listeners.set(id, listener);
      return () => listeners.delete(id);
    },
    startTimeoutMs: 40,
    pollMs: 1,
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  };
  return { deps, opened };
}

const saved = { rules: process.env.JANGSEUNG_BACKEND_RULES_FILE, models: process.env.JANGSEUNG_MODEL_DEFAULTS_FILE };

beforeEach(async () => {
  const dir = await mkdtemp(path.join(tmpdir(), 'b-studio-routed-terminal-'));
  process.env.JANGSEUNG_BACKEND_RULES_FILE = path.join(dir, 'rules.json');
  process.env.JANGSEUNG_MODEL_DEFAULTS_FILE = path.join(dir, 'models.json');
  resetBackendRulesCache();
  resetProjectModelDefaultsCache();
  fake.notReady = {};
  fake.created = [];
  fake.designError = undefined;
  fake.armed = [];
  fake.flags = {};
});

afterEach(() => {
  for (const [key, value] of [['JANGSEUNG_BACKEND_RULES_FILE', saved.rules], ['JANGSEUNG_MODEL_DEFAULTS_FILE', saved.models]] as const) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
});

const base = { projectId: 'orders', user: 'kim', workspace: 'copy' as const, intent: 'build' as const, terminal: true as const };

describe('startRoutedSession — 터미널로(#836)', () => {
  it('terminal을 주지 않으면(채팅식) 세션을 만들기 전에 400으로 거절한다', async () => {
    saveBackendRules({ rules: [{ when: {}, backend: 'codex' }] });
    await expect(startRoutedSession({ projectId: 'orders', user: 'kim', workspace: 'copy', intent: 'build', request: '주문 목록 화면을 고쳐 줘' })).rejects.toMatchObject({ status: 400, message: expect.stringContaining('터미널') });
    expect(fake.created).toEqual([]);
  });

  it('고른 AI로 세션을 만들고, 첫 요청을 CLI 실행 인자로 넘겨 터미널을 연다. 키 입력을 보내지 않는다', async () => {
    saveBackendRules({ rules: [{ when: {}, backend: 'codex' }] });
    const t = terminal({ startAfter: 2 });
    const result = await startRoutedSession({ ...base, request: '주문 목록 화면을 고쳐 줘' }, t.deps);

    expect(fake.created[0]?.options).toMatchObject({ backend: 'codex', boot: 'on-demand' });
    expect(t.opened).toEqual([{ id: 's1', initialPrompt: '주문 목록 화면을 고쳐 줘' }]);
    expect(result).toMatchObject({ session: { id: 's1' }, routing: { backend: 'codex', rule: 0 }, terminal: { opened: true, pasted: true } });
    expect(result.terminal?.pasteError).toBeUndefined();
  });

  it('확인 선언 변경 허용(#916)을 실으면 터미널을 열기 전에 그 세션의 다음 요청에 켜 둔다. 싣지 않으면 켜지 않는다', async () => {
    saveBackendRules({ rules: [{ when: {}, backend: 'codex' }] });
    await startRoutedSession({ ...base, request: '테스트 선언을 바꿔 줘', allowCheckChanges: true }, terminal({ startAfter: 2 }).deps);
    expect(fake.armed).toEqual(['s1']);
    await startRoutedSession({ ...base, request: '주문 화면을 고쳐 줘' }, terminal({ startAfter: 2 }).deps);
    expect(fake.armed).toEqual(['s1']);
    // 질문(읽기만)은 게이트를 돌리지 않으므로 켜지 않는다
    await startRoutedSession({ ...base, intent: 'ask', request: '선언이 뭐야?', allowCheckChanges: true }, terminal({ startAfter: 2 }).deps);
    expect(fake.armed).toEqual(['s1']);
  });

  describe('#1848: 만들기에서 세운 허용은 첫 요청을 넘겼는데 상한 안에 시작되지 않은 때만 남긴다', () => {
    const armed = { ...base, request: '테스트 선언을 바꿔 줘', allowCheckChanges: true };

    it('터미널을 열지 못하면 지운다', async () => {
      const result = await startRoutedSession(armed, terminal({ openFails: '터미널을 띄우지 못했습니다' }).deps);
      expect(result.sendError).toContain('터미널을 띄우지 못했습니다');
      expect(fake.armed).toEqual(['s1']);
      expect(fake.flags.s1).toBe(false);
    });

    it('첫 요청을 넘기지 못하면(이미 열려 있던 터미널) 지운다: 사람이 그 터미널에 직접 넣는 다른 요청이 가져가지 않게', async () => {
      const result = await startRoutedSession(armed, terminal({ accepts: false }).deps);
      expect(result.terminal).toMatchObject({ opened: true, pasted: false });
      expect(fake.flags.s1).toBe(false);
    });

    it('실행이 시작되면 지운다(읽기만으로 시작해 가져가지 않은 때도)', async () => {
      // 가짜 세션 모듈은 표시를 가져가지 않는다: 첫 요청이 읽기만으로 판정돼 시작된 실행과 같다
      const result = await startRoutedSession(armed, terminal({ startAfter: 2 }).deps);
      expect(result.terminal).toMatchObject({ opened: true, pasted: true });
      expect(result.terminal?.pasteError).toBeUndefined();
      expect(fake.flags.s1).toBe(false);
    });

    it('넘겼는데 상한 안에 시작되지 않으면 남긴다: CLI가 묻는 창에 답한 뒤 이어지는 첫 요청이 가져간다', async () => {
      const result = await startRoutedSession(armed, terminal().deps);
      expect(result.terminal).toMatchObject({ opened: true, pasted: true, pasteError: expect.stringContaining('시작되지 않았습니다') });
      expect(fake.flags.s1).toBe(true);
    });

    it('허용을 싣지 않은 만들기는 표시를 건드리지 않는다', async () => {
      await startRoutedSession({ ...base, request: '주문 화면을 고쳐 줘' }, terminal({ accepts: false }).deps);
      expect(fake.flags).toEqual({});
    });
  });

  it('질문은 읽기만 표시를 붙인 글을 넘긴다', async () => {
    const t = terminal({ startAfter: 1 });
    await startRoutedSession({ ...base, intent: 'ask', request: '구조를 설명해 줘' }, t.deps);
    expect(t.opened[0]?.initialPrompt).toBe('[읽기만] 구조를 설명해 줘');
  });

  it('터미널을 쓸 수 없는 설정이면 고르기 전에 400, 세션을 만들지 않는다', async () => {
    const t = terminal({ allowed: false });
    await expect(startRoutedSession({ ...base, request: '고쳐 줘' }, t.deps)).rejects.toMatchObject({ status: 400 });
    expect(fake.created).toEqual([]);
  });

  it('터미널에서 띄울 수 없는 AI는 다음 후보로 넘어간다. 컨테이너 방식도 Codex는 띄운다(ADR-245), Command Code는 건너뛴다', async () => {
    saveBackendRules({ rules: [{ when: {}, backend: 'commandcode' }, { when: {}, backend: 'codex' }], fallback: { backend: 'claude-code' } });
    const host = await startRoutedSession({ ...base, request: '고쳐 줘' }, terminal({ startAfter: 1 }).deps);
    expect(host.routing).toMatchObject({ backend: 'codex', rule: 1, skipped: [{ backend: 'commandcode' }] });

    const container = await startRoutedSession({ ...base, request: '고쳐 줘' }, terminal({ mode: 'container', startAfter: 1 }).deps);
    expect(container.routing).toMatchObject({ backend: 'codex', rule: 1 });
    expect(container.routing.skipped.map((skip) => skip.backend)).toEqual(['commandcode']);
  });

  it('Command Code는 실험 스위치가 켜진 이 컴퓨터 방식에서만 터미널 세션으로 만든다. 꺼져 있거나 컨테이너 방식이면 400', async () => {
    const before = process.env.JANGSEUNG_EXPERIMENTAL;
    try {
      delete process.env.JANGSEUNG_EXPERIMENTAL;
      await expect(startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'commandcode' } }, terminal().deps)).rejects.toMatchObject({ status: 400 });
      process.env.JANGSEUNG_EXPERIMENTAL = '1';
      await expect(startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'commandcode' } }, terminal({ mode: 'container' }).deps)).rejects.toMatchObject({ status: 400 });
      const made = fake.created.length;
      const host = await startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'commandcode' } }, terminal({ startAfter: 1 }).deps);
      expect(host.routing.backend).toBe('commandcode');
      expect(fake.created.length).toBe(made + 1);
      expect(fake.created.at(-1)?.options.backend).toBe('commandcode');
    } finally {
      if (before === undefined) delete process.env.JANGSEUNG_EXPERIMENTAL;
      else process.env.JANGSEUNG_EXPERIMENTAL = before;
    }
  });

  it('OpenCode도 실험 스위치가 켜진 이 컴퓨터 방식에서만 터미널 세션으로 만든다. 꺼져 있거나 컨테이너 방식이면 400(ADR-241)', async () => {
    const before = process.env.JANGSEUNG_EXPERIMENTAL;
    try {
      delete process.env.JANGSEUNG_EXPERIMENTAL;
      await expect(startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'opencode' } }, terminal().deps)).rejects.toMatchObject({ status: 400 });
      process.env.JANGSEUNG_EXPERIMENTAL = '1';
      await expect(startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'opencode' } }, terminal({ mode: 'container' }).deps)).rejects.toMatchObject({ status: 400 });
      const made = fake.created.length;
      const host = await startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'opencode' } }, terminal({ startAfter: 1 }).deps);
      expect(host.routing.backend).toBe('opencode');
      expect(fake.created.length).toBe(made + 1);
      expect(fake.created.at(-1)?.options.backend).toBe('opencode');
    } finally {
      if (before === undefined) delete process.env.JANGSEUNG_EXPERIMENTAL;
      else process.env.JANGSEUNG_EXPERIMENTAL = before;
    }
  });

  it('Gemini도 같다(ADR-242): 실험 스위치가 켜진 이 컴퓨터 방식에서만 터미널 세션으로 만든다. 꺼져 있거나 컨테이너 방식이면 400', async () => {
    const before = process.env.JANGSEUNG_EXPERIMENTAL;
    try {
      delete process.env.JANGSEUNG_EXPERIMENTAL;
      await expect(startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'gemini' } }, terminal().deps)).rejects.toMatchObject({ status: 400 });
      process.env.JANGSEUNG_EXPERIMENTAL = '1';
      await expect(startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'gemini' } }, terminal({ mode: 'container' }).deps)).rejects.toMatchObject({ status: 400 });
      const made = fake.created.length;
      const host = await startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'gemini' } }, terminal({ startAfter: 1 }).deps);
      expect(host.routing.backend).toBe('gemini');
      expect(fake.created.length).toBe(made + 1);
      expect(fake.created.at(-1)?.options.backend).toBe('gemini');
    } finally {
      if (before === undefined) delete process.env.JANGSEUNG_EXPERIMENTAL;
      else process.env.JANGSEUNG_EXPERIMENTAL = before;
    }
  });

  it('직접 고른 AI가 터미널에서 띄울 수 없으면 400, 세션을 만들지 않는다', async () => {
    await expect(startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'commandcode' } }, terminal().deps)).rejects.toMatchObject({ status: 400 });
    await expect(startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'commandcode' } }, terminal({ mode: 'container' }).deps)).rejects.toMatchObject({ status: 400 });
    expect(fake.created).toEqual([]);
  });

  it('API 모드(자체 CLI)는 이 컴퓨터 방식 터미널에서만 띄울 수 있다. 컨테이너 방식은 거른다', async () => {
    // 직접 고르면 host에서는 세션이 api로 만들어진다
    const host = await startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'api' } }, terminal({ startAfter: 1 }).deps);
    expect(host.routing.backend).toBe('api');
    expect(fake.created.at(-1)?.options.backend).toBe('api');

    // 컨테이너 방식은 api 세션에도 claude를 띄우므로 직접 고르면 400, 세션을 만들지 않는다
    const before = fake.created.length;
    await expect(startRoutedSession({ ...base, request: '고쳐 줘', direct: { backend: 'api' } }, terminal({ mode: 'container' }).deps)).rejects.toMatchObject({ status: 400 });
    expect(fake.created.length).toBe(before);

    // 규칙으로 고를 때도 컨테이너 방식은 api를 건너뛴다
    saveBackendRules({ rules: [{ when: {}, backend: 'api' }], fallback: { backend: 'claude-code' } });
    const container = await startRoutedSession({ ...base, request: '고쳐 줘' }, terminal({ mode: 'container', startAfter: 1 }).deps);
    expect(container.routing).toMatchObject({ backend: 'claude-code', rule: 'fallback' });
    expect(container.routing.skipped.map((skip) => skip.backend)).toEqual(['api']);
    const hostRule = await startRoutedSession({ ...base, request: '고쳐 줘' }, terminal({ startAfter: 1 }).deps);
    expect(hostRule.routing).toMatchObject({ backend: 'api', rule: 0 });
  });

  it('정해진 시간 안에 실행이 시작되지 않으면 넘긴 사실과 함께, CLI가 묻는 창에 답하면 이어진다는 안내를 돌려준다(오래 붙잡지 않는다)', async () => {
    const t = terminal();
    const started = Date.now();
    const result = await startRoutedSession({ ...base, request: '고쳐 줘' }, t.deps);
    expect(Date.now() - started).toBeLessThan(1_000);
    expect(result.terminal).toMatchObject({ opened: true, pasted: true });
    expect(result.terminal?.pasteError).toMatch(/묻는 창/);
  });

  it('터미널이 이미 열려 있었거나 첫 요청을 받지 않는 방식이면 넘기지 못했다고 알린다(키 입력으로 대신 넣지 않는다)', async () => {
    const t = terminal({ accepts: false });
    const result = await startRoutedSession({ ...base, request: '고쳐 줘' }, t.deps);
    expect(result.terminal).toMatchObject({ opened: true, pasted: false });
    expect(result.terminal?.pasteError).toMatch(/직접/);
  });

  it('만들기 요청의 설계 승인이 막히면 터미널을 열지 않고 세션과 까닭을 돌려준다', async () => {
    fake.designError = '승인되지 않은 설계가 다루는 요구사항입니다';
    const t = terminal();
    const result = await startRoutedSession({ ...base, request: 'R3 구현' }, t.deps);
    expect(t.opened).toEqual([]);
    expect(result).toMatchObject({ session: { id: 's1' }, sendError: '승인되지 않은 설계가 다루는 요구사항입니다' });
    expect(result.terminal).toBeUndefined();
  });
});
