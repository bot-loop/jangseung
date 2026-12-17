import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { terminalHookRoutes, type TerminalGatewayHandlers } from './terminal-gateway';

/**
 * 이 컴퓨터 방식 CLI가 로컬 토큰 파일을 가리키는 도구 호출을 관문이 막는가(#1850). 사례표는 Rust 시험(`engine_terminal_local_token.rs`)과 같은 파일이다.
 * 임시 HOME만 쓴다(진짜 `~/.cache/jangseung`을 읽거나 쓰지 않는다). 막는 길은 쉬운 길(이름이나 링크로 가리키기)뿐이고, 스크립트로 조립한 경로는 막지 못한다(표의 `limit`)
 */
interface Case {
  name: string;
  route: '/read-guard' | '/pre-tool';
  tool: string;
  input: unknown;
  cwd?: string | null;
  env?: Record<string, string>;
  expect: 'deny' | 'allow';
  /** 막는 글의 종류: `gateway`면 관문 폴더(#1887), 없으면 로컬 토큰 */
  reason?: 'gateway';
  limit?: boolean;
}

const table = JSON.parse(readFileSync(path.join(import.meta.dirname, '../../../../crates/jangseung-server/tests/vectors/local-token-guard-cases.json'), 'utf8')) as { cases: Case[] };

let root = '';
let home = '';
let work = '';

beforeAll(() => {
  root = mkdtempSync(path.join(tmpdir(), 'local-token-guard-'));
  home = path.join(root, 'home');
  work = path.join(root, 'work');
  for (const name of ['jangseung', 'b-studio']) {
    mkdirSync(path.join(home, '.cache', name, 'launch'), { recursive: true });
    writeFileSync(path.join(home, '.cache', name, 'launch', 'local-token'), 'secret\n', { mode: 0o600 });
  }
  mkdirSync(path.join(root, 'elsewhere'));
  writeFileSync(path.join(root, 'elsewhere', 'custom-secret'), 'secret\n');
  mkdirSync(work);
  writeFileSync(path.join(work, 'a.txt'), 'a\n');
  writeFileSync(path.join(work, 'local-token.ts'), 'export {};\n');
  symlinkSync(path.join(home, '.cache', 'jangseung', 'launch', 'local-token'), path.join(work, 'tok-link'));
  symlinkSync(path.join(home, '.cache', 'jangseung', 'launch'), path.join(work, 'launch-link'));
  symlinkSync(path.join(home, '.cache'), path.join(work, 'cache-link'));
  // 관문 폴더(#1887): 가짜 토큰만 쓴다
  const gateway = path.join(home, '.cache', 'jangseung', 'agent-gateway', 'sb-1');
  mkdirSync(path.join(gateway, 'bin'), { recursive: true });
  for (const name of ['b-studio-gateway.json', 'settings.json', 'b-studio-hook.mjs']) writeFileSync(path.join(gateway, name), '{"token":"fake"}\n', { mode: 0o600 });
  for (const dir of [path.join(home, '.cache', 'b-studio', 'agent-gateway', 'sb-2'), path.join(root, 'gw-custom', 'sb-3')]) {
    mkdirSync(dir, { recursive: true });
    writeFileSync(path.join(dir, 'b-studio-gateway.json'), '{"token":"fake"}\n', { mode: 0o600 });
  }
  symlinkSync(gateway, path.join(work, 'gw-link'));
  symlinkSync(path.join(gateway, 'b-studio-gateway.json'), path.join(work, 'addr-link'));
});

afterAll(() => {
  if (root) rmSync(root, { recursive: true, force: true });
});

function fill(value: unknown): unknown {
  if (typeof value === 'string') return value.replaceAll('{ROOT}', root).replaceAll('{HOME}', home).replaceAll('{WORK}', work);
  if (Array.isArray(value)) return value.map(fill);
  if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, fill(item)]));
  return value;
}

function handlers(seen: string[]): TerminalGatewayHandlers {
  return {
    note: async () => undefined,
    prompt: async () => ({}),
    preTool: async (input) => {
      seen.push(String(input.tool_name));
      return {};
    },
    stop: async () => ({}),
    sessionEnd: async () => {},
    stopFailure: async () => {},
    notification: async () => {},
    telemetry: async () => {},
    toolSpecs: [] as never,
    runTool: async () => ({ ok: false, content: '' }),
  };
}

function denied(answer: Record<string, unknown>): string | undefined {
  const output = answer.hookSpecificOutput as Record<string, unknown> | undefined;
  return output?.permissionDecision === 'deny' ? String(output.permissionDecisionReason) : undefined;
}

describe('로컬 토큰 파일(#1850)과 관문 폴더(#1887)를 가리키는 도구 호출', () => {
  it('사례표가 읽기·찾기·셸·쓰기 도구와 두 경로를 모두 덮는다', () => {
    const tools = new Set(table.cases.map((item) => item.tool));
    for (const tool of ['Read', 'Grep', 'Glob', 'Bash', 'Edit', 'Write', 'MultiEdit', 'NotebookEdit']) expect(tools.has(tool), tool).toBe(true);
    expect(table.cases.filter((item) => item.route === '/read-guard').length).toBeGreaterThan(10);
    expect(table.cases.filter((item) => item.route === '/pre-tool').length).toBeGreaterThan(10);
  });

  for (const item of table.cases) {
    it(`${item.route} ${item.name} → ${item.expect}${item.limit ? '(한계)' : ''}`, async () => {
      const seen: string[] = [];
      const env: Record<string, string | undefined> = { HOME: home, ...(fill(item.env ?? {}) as Record<string, string>) };
      const routes = terminalHookRoutes(handlers(seen), { env });
      const input: Record<string, unknown> = { session_id: 's1', hook_event_name: 'PreToolUse', tool_name: item.tool, tool_input: fill(item.input) };
      if (item.cwd !== null) input.cwd = item.cwd === undefined ? work : fill(item.cwd);
      const answer = await routes[item.route](input as never, { body: 'object' });
      const reason = denied(answer);
      if (item.expect === 'deny') {
        expect(reason, JSON.stringify(answer)).toContain(item.reason === 'gateway' ? '관문의 설정 폴더' : '로컬 토큰');
        // 막는 글에 내부 문서 번호나 토큰 경로를 싣지 않는다
        expect(reason).not.toMatch(/ADR-\d/);
        expect(reason).not.toContain(home);
        // 막았으면 세션의 쓰기 직전 처리(실행 열기·변경 전 기준)까지 가지 않는다
        expect(seen).toEqual([]);
      } else {
        expect(reason, JSON.stringify(answer)).toBeUndefined();
        if (item.route === '/pre-tool') expect(seen).toEqual([item.tool]);
      }
    });
  }

  it('읽지 못한 본문의 읽기 도구는 막는다(모르면 걸린 것)', async () => {
    const routes = terminalHookRoutes(handlers([]), { env: { HOME: home } });
    for (const body of ['empty', 'not_object', 'invalid'] as const) {
      const answer = await routes['/read-guard']({} as never, { body });
      expect(denied(answer), body).toBeDefined();
    }
  });
});
