import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  claudeKeychainService,
  claudePlanLabel,
  codexPlanLabel,
  createUsageLimits,
  judgeStatus,
  limitAccounts,
  markRecommended,
  readClaudeLimits,
  readCodexLimits,
  routingQuota,
  type AccountLimits,
  type UsageLimitDeps,
} from './usage-limits';

const NOW = Date.parse('2026-10-23T12:00:00Z');

let dir: string;
beforeEach(async () => {
  dir = await mkdtemp(path.join(tmpdir(), 'usage-limits-'));
});
afterEach(async () => {
  await rm(dir, { recursive: true, force: true });
});

function credentials(overrides: Record<string, unknown> = {}) {
  return JSON.stringify({
    claudeAiOauth: { accessToken: 'tok-123', refreshToken: 'ref-456', expiresAt: NOW + 3_600_000, subscriptionType: 'max', rateLimitTier: 'default_claude_max_20x', ...overrides },
  });
}

function usageBody() {
  return {
    five_hour: { utilization: 37, resets_at: '2026-10-23T13:50:00Z' },
    seven_day: { utilization: 90.4, resets_at: '2026-10-26T02:00:00Z' },
    seven_day_opus: null,
  };
}

function deps(overrides: Partial<UsageLimitDeps> = {}): UsageLimitDeps {
  return {
    now: () => NOW,
    platform: 'linux',
    homeDir: dir,
    env: {},
    fetch: vi.fn(async () => Response.json(usageBody())),
    readKeychain: vi.fn(async () => undefined),
    readCodex: vi.fn(async () => ({ windows: [], reached: false })),
    ...overrides,
  };
}

describe('judgeStatus', () => {
  it('가장 많이 쓴 창으로 여유·주의·다 씀을 가른다', () => {
    expect(judgeStatus([{ kind: 'five_hour', usedPercent: 28 }, { kind: 'weekly', usedPercent: 18 }])).toBe('ok');
    expect(judgeStatus([{ kind: 'five_hour', usedPercent: 37 }, { kind: 'weekly', usedPercent: 90 }])).toBe('warn');
    expect(judgeStatus([{ kind: 'weekly', usedPercent: 70 }])).toBe('warn');
    expect(judgeStatus([{ kind: 'weekly', usedPercent: 95 }])).toBe('exhausted');
    expect(judgeStatus([{ kind: 'weekly', usedPercent: 100 }])).toBe('exhausted');
  });

  it('창이 없거나 모두 0%면 쉬는 중이다', () => {
    expect(judgeStatus([])).toBe('idle');
    expect(judgeStatus([{ kind: 'five_hour', usedPercent: 0 }, { kind: 'weekly', usedPercent: 0 }])).toBe('idle');
  });

  it('CLI가 한도에 닿았다고 하면 퍼센트와 상관없이 다 씀이다', () => {
    expect(judgeStatus([{ kind: 'weekly', usedPercent: 40 }], true)).toBe('exhausted');
  });
});

describe('markRecommended', () => {
  const base = (id: string, status: AccountLimits['status'], windows: AccountLimits['windows']): AccountLimits => ({ id, backend: 'claude-code', status, windows, source: 'claude-oauth' });

  it('다 쓰지 않은 계정 가운데 주간 여유가 가장 큰 것 하나만 추천한다', () => {
    const result = markRecommended([
      base('a', 'warn', [{ kind: 'five_hour', usedPercent: 37 }, { kind: 'weekly', usedPercent: 90 }]),
      base('b', 'ok', [{ kind: 'five_hour', usedPercent: 28 }, { kind: 'weekly', usedPercent: 18 }]),
      base('c', 'exhausted', [{ kind: 'weekly', usedPercent: 100 }]),
      base('d', 'ok', [{ kind: 'five_hour', usedPercent: 16 }, { kind: 'weekly', usedPercent: 76 }]),
    ]);
    expect(result.filter((item) => item.recommended).map((item) => item.id)).toEqual(['b']);
  });

  it('주간 여유가 같으면 5시간 여유가 큰 쪽을 고른다', () => {
    const result = markRecommended([
      base('a', 'ok', [{ kind: 'five_hour', usedPercent: 50 }, { kind: 'weekly', usedPercent: 10 }]),
      base('b', 'ok', [{ kind: 'five_hour', usedPercent: 5 }, { kind: 'weekly', usedPercent: 10 }]),
    ]);
    expect(result.find((item) => item.recommended)?.id).toBe('b');
  });

  it('모르는 계정·해당 없는 계정·다 쓴 계정만 있으면 추천하지 않는다', () => {
    const result = markRecommended([
      base('a', 'unknown', []),
      { ...base('b', 'unsupported', []), backend: 'gemini', source: 'none' },
      base('c', 'exhausted', [{ kind: 'five_hour', usedPercent: 100 }, { kind: 'weekly', usedPercent: 20 }]),
    ]);
    expect(result.some((item) => item.recommended)).toBe(false);
  });
});

describe('플랜 이름', () => {
  it('Claude 자격의 구독 종류와 한도 등급으로 플랜을 적는다', () => {
    expect(claudePlanLabel('max', 'default_claude_max_20x')).toBe('Max 20x');
    expect(claudePlanLabel('max', 'default_claude_max_5x')).toBe('Max 5x');
    expect(claudePlanLabel('pro', undefined)).toBe('Pro');
    expect(claudePlanLabel(undefined, undefined)).toBeUndefined();
  });

  it('Codex의 플랜 값을 사람이 읽는 이름으로 바꾼다', () => {
    expect(codexPlanLabel('promax')).toBe('Pro Max');
    expect(codexPlanLabel('plus')).toBe('Plus');
    expect(codexPlanLabel('unknown')).toBeUndefined();
    expect(codexPlanLabel(null)).toBeUndefined();
  });
});

describe('claudeKeychainService', () => {
  it('설정 폴더를 따로 주지 않으면 Claude Code 기본 이름이다', () => {
    expect(claudeKeychainService(undefined)).toBe('Claude Code-credentials');
  });

  it('설정 폴더를 주면 그 경로의 sha256 앞 8자를 붙인다', () => {
    // sha256('/Users/me/.claude-work') 앞 8자
    expect(claudeKeychainService('/Users/me/.claude-work')).toMatch(/^Claude Code-credentials-[0-9a-f]{8}$/);
    expect(claudeKeychainService('/Users/me/.claude-work')).not.toBe(claudeKeychainService('/Users/me/.claude-home'));
  });
});

describe('readClaudeLimits', () => {
  it('자격 파일의 토큰으로 사용량을 읽어 5시간·주간 창과 플랜을 돌려준다', async () => {
    const configDir = path.join(dir, 'claude-a');
    await import('node:fs/promises').then((fs) => fs.mkdir(configDir));
    await writeFile(path.join(configDir, '.credentials.json'), credentials());
    const fetch = vi.fn(async () => Response.json(usageBody()));

    const result = await readClaudeLimits({ id: 'a', backend: 'claude-code', configDir }, deps({ fetch }));

    expect(fetch).toHaveBeenCalledTimes(1);
    const [url, init] = fetch.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe('https://api.anthropic.com/api/oauth/usage');
    expect(new Headers(init.headers).get('authorization')).toBe('Bearer tok-123');
    expect(new Headers(init.headers).get('anthropic-beta')).toBe('oauth-2025-04-20');
    expect(result).toMatchObject({
      plan: 'Max 20x',
      windows: [
        { kind: 'five_hour', usedPercent: 37, resetsAt: '2026-10-23T13:50:00.000Z' },
        { kind: 'weekly', usedPercent: 90.4, resetsAt: '2026-10-26T02:00:00.000Z' },
      ],
    });
  });

  it('설정 폴더가 없으면 홈의 .claude 자격 파일을 읽는다', async () => {
    await import('node:fs/promises').then((fs) => fs.mkdir(path.join(dir, '.claude')));
    await writeFile(path.join(dir, '.claude', '.credentials.json'), credentials());

    const result = await readClaudeLimits({ id: 'claude-code', backend: 'claude-code' }, deps());

    expect(result.windows).toHaveLength(2);
  });

  it('macOS에서는 Keychain을 먼저 읽고, 설정 폴더별 이름을 쓴다', async () => {
    const readKeychain = vi.fn(async () => credentials());
    const configDir = '/Users/me/.claude-work';

    await readClaudeLimits({ id: 'w', backend: 'claude-code', configDir }, deps({ platform: 'darwin', readKeychain }));

    expect(readKeychain).toHaveBeenCalledWith(claudeKeychainService(configDir));
  });

  it('설정 폴더를 준 계정의 Keychain 항목이 없으면 기본 계정 항목으로 넘어가지 않는다', async () => {
    const readKeychain = vi.fn(async (service: string) => (service === 'Claude Code-credentials' ? credentials() : undefined));
    const fetch = vi.fn(async () => Response.json(usageBody()));

    await expect(readClaudeLimits({ id: 'w', backend: 'claude-code', configDir: path.join(dir, 'none') }, deps({ platform: 'darwin', readKeychain, fetch }))).rejects.toThrow('로그인');
    expect(fetch).not.toHaveBeenCalled();
  });

  it('토큰이 만료됐으면 부르지 않고 CLI에서 한 번 쓰라고 안내한다(토큰을 갱신하지 않는다)', async () => {
    await import('node:fs/promises').then((fs) => fs.mkdir(path.join(dir, '.claude')));
    await writeFile(path.join(dir, '.claude', '.credentials.json'), credentials({ expiresAt: NOW - 1000 }));
    const fetch = vi.fn(async () => Response.json(usageBody()));

    await expect(readClaudeLimits({ id: 'c', backend: 'claude-code' }, deps({ fetch }))).rejects.toThrow('한 번 쓰면');
    expect(fetch).not.toHaveBeenCalled();
  });

  it('429면 물러나라는 오류를 낸다', async () => {
    await import('node:fs/promises').then((fs) => fs.mkdir(path.join(dir, '.claude')));
    await writeFile(path.join(dir, '.claude', '.credentials.json'), credentials());

    await expect(readClaudeLimits({ id: 'c', backend: 'claude-code' }, deps({ fetch: vi.fn(async () => new Response('slow down', { status: 429 })) }))).rejects.toMatchObject({ rateLimited: true });
  });

  it('오류 문구에 토큰과 응답 원문을 싣지 않는다', async () => {
    await import('node:fs/promises').then((fs) => fs.mkdir(path.join(dir, '.claude')));
    await writeFile(path.join(dir, '.claude', '.credentials.json'), credentials());

    const error = await readClaudeLimits({ id: 'c', backend: 'claude-code' }, deps({ fetch: vi.fn(async () => new Response('secret-body tok-123', { status: 500 })) })).catch((caught: Error) => caught);

    expect(String(error)).not.toContain('tok-123');
    expect(String(error)).not.toContain('secret-body');
  });
});

describe('readCodexLimits', () => {
  async function fakeAppServer(response: unknown, options: { silent?: boolean } = {}) {
    const script = path.join(dir, 'fake-app-server.mjs');
    await writeFile(
      script,
      `import { createInterface } from 'node:readline';
import { appendFileSync } from 'node:fs';
const log = ${JSON.stringify(path.join(dir, 'requests.log'))};
const rl = createInterface({ input: process.stdin });
rl.on('line', (line) => {
  appendFileSync(log, line + '\\n');
  const message = JSON.parse(line);
  if (${options.silent ? 'true' : 'false'}) return;
  if (message.method === 'initialize') process.stdout.write(JSON.stringify({ id: message.id, result: { userAgent: 'fake' } }) + '\\n');
  if (message.method === 'account/rateLimits/read') process.stdout.write(JSON.stringify({ id: message.id, ...${JSON.stringify(response)} }) + '\\n');
});
`,
    );
    return { command: process.execPath, args: [script] };
  }

  it('app-server에 initialize 뒤 한도를 묻고, 창 길이로 5시간·주간을 가른다', async () => {
    const server = await fakeAppServer({
      result: {
        rateLimits: {
          planType: 'promax',
          rateLimitReachedType: null,
          primary: { usedPercent: 26, windowDurationMins: 10080, resetsAt: 1_792_985_580 },
          secondary: { usedPercent: 12, windowDurationMins: 300, resetsAt: 1_792_940_000 },
        },
      },
    });

    const result = await readCodexLimits({ codexHome: path.join(dir, 'codex-a'), ...server });

    expect(result.plan).toBe('Pro Max');
    expect(result.reached).toBe(false);
    expect(result.windows).toEqual([
      { kind: 'five_hour', usedPercent: 12, resetsAt: new Date(1_792_940_000_000).toISOString() },
      { kind: 'weekly', usedPercent: 26, resetsAt: new Date(1_792_985_580_000).toISOString() },
    ]);
    const { readFile } = await import('node:fs/promises');
    const sent = (await readFile(path.join(dir, 'requests.log'), 'utf8')).trim().split('\n').map((line) => JSON.parse(line) as { method: string });
    expect(sent.map((message) => message.method)).toEqual(['initialize', 'initialized', 'account/rateLimits/read']);
  });

  it('한도에 닿았다는 값이 오면 reached로 알린다', async () => {
    const server = await fakeAppServer({ result: { rateLimits: { planType: 'plus', rateLimitReachedType: 'rate_limit_reached', primary: { usedPercent: 100, windowDurationMins: 300, resetsAt: null }, secondary: null } } });

    const result = await readCodexLimits(server);

    expect(result.reached).toBe(true);
    expect(result.windows).toEqual([{ kind: 'five_hour', usedPercent: 100 }]);
  });

  it('오류 답이면 그 뜻을 담아 실패한다', async () => {
    const server = await fakeAppServer({ error: { code: -32600, message: 'not logged in' } });

    await expect(readCodexLimits(server)).rejects.toThrow('not logged in');
  });

  it('답이 없으면 시간 안에 끝내고 프로세스를 정리한다', async () => {
    const server = await fakeAppServer({}, { silent: true });

    await expect(readCodexLimits({ ...server, timeoutMs: 300 })).rejects.toThrow('답하지 않았습니다');
  });

  it('CODEX_HOME을 계정 폴더로 넘긴다', async () => {
    const script = path.join(dir, 'env.mjs');
    await writeFile(
      script,
      `import { createInterface } from 'node:readline';
createInterface({ input: process.stdin }).on('line', (line) => {
  const message = JSON.parse(line);
  if (message.method === 'initialize') process.stdout.write(JSON.stringify({ id: message.id, result: {} }) + '\\n');
  if (message.method === 'account/rateLimits/read') process.stdout.write(JSON.stringify({ id: message.id, result: { rateLimits: { planType: process.env.CODEX_HOME === ${JSON.stringify(path.join(dir, 'acct'))} ? 'pro' : 'free', primary: null, secondary: null } } }) + '\\n');
});
`,
    );

    const result = await readCodexLimits({ command: process.execPath, args: [script], codexHome: path.join(dir, 'acct') });

    expect(result.plan).toBe('Pro');
  });
});

describe('createUsageLimits', () => {
  async function claudeHome() {
    await import('node:fs/promises').then((fs) => fs.mkdir(path.join(dir, '.claude'), { recursive: true }));
    await writeFile(path.join(dir, '.claude', '.credentials.json'), credentials());
  }

  it('계정마다 상태와 추천을 붙이고, Gemini는 해당 없음으로 둔다', async () => {
    await claudeHome();
    const readCodex = vi.fn(async () => ({ plan: 'Pro', reached: false, windows: [{ kind: 'weekly' as const, usedPercent: 26 }] }));
    const limits = createUsageLimits(deps({ readCodex }));

    const result = await limits.read([
      { id: 'claude-code', backend: 'claude-code' },
      { id: 'codex', backend: 'codex' },
      { id: 'gemini', backend: 'gemini' },
    ]);

    expect(result.map((item) => [item.id, item.status, item.source, item.recommended ?? false])).toEqual([
      ['claude-code', 'warn', 'claude-oauth', false],
      ['codex', 'ok', 'codex-app-server', true],
      ['gemini', 'unsupported', 'none', false],
    ]);
    expect(result[0]?.fetchedAt).toBe(new Date(NOW).toISOString());
  });

  it('Claude는 10분 안에 다시 묻지 않고, refresh여도 최소 간격을 지킨다', async () => {
    await claudeHome();
    let now = NOW;
    const fetch = vi.fn(async () => Response.json(usageBody()));
    const limits = createUsageLimits(deps({ fetch, now: () => now }));
    const accounts = [{ id: 'claude-code', backend: 'claude-code' }];

    await limits.read(accounts);
    now += 5 * 60_000;
    await limits.read(accounts, { refresh: true });
    expect(fetch).toHaveBeenCalledTimes(1);

    now += 6 * 60_000;
    await limits.read(accounts);
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it('Codex는 refresh면 1분 간격만 지키고 다시 묻는다', async () => {
    let now = NOW;
    const readCodex = vi.fn(async () => ({ plan: 'Pro', reached: false, windows: [] }));
    const limits = createUsageLimits(deps({ readCodex, now: () => now }));
    const accounts = [{ id: 'codex', backend: 'codex' }];

    await limits.read(accounts);
    now += 30_000;
    await limits.read(accounts, { refresh: true });
    expect(readCodex).toHaveBeenCalledTimes(1);
    now += 40_000;
    await limits.read(accounts, { refresh: true });
    expect(readCodex).toHaveBeenCalledTimes(2);
  });

  it('동시에 여러 번 불려도 한 번만 묻는다', async () => {
    await claudeHome();
    const fetch = vi.fn(async () => Response.json(usageBody()));
    const limits = createUsageLimits(deps({ fetch }));
    const accounts = [{ id: 'claude-code', backend: 'claude-code' }];

    await Promise.all([limits.read(accounts), limits.read(accounts), limits.read(accounts)]);

    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it('429를 받으면 물러나는 간격을 두 배씩 늘리고, 지난 값을 오래된 값으로 보여 준다', async () => {
    await claudeHome();
    let now = NOW;
    let status = 200;
    const fetch = vi.fn(async () => (status === 200 ? Response.json(usageBody()) : new Response('', { status })));
    const limits = createUsageLimits(deps({ fetch, now: () => now }));
    const accounts = [{ id: 'claude-code', backend: 'claude-code' }];

    await limits.read(accounts);
    status = 429;
    now += 11 * 60_000;
    const limited = await limits.read(accounts);
    expect(limited[0]).toMatchObject({ status: 'warn', stale: true });
    expect(limited[0]?.error).toContain('잠시');

    now += 11 * 60_000; // 물러남이 20분이라 아직 묻지 않는다
    await limits.read(accounts);
    expect(fetch).toHaveBeenCalledTimes(2);
    now += 10 * 60_000;
    await limits.read(accounts);
    expect(fetch).toHaveBeenCalledTimes(3);
  });

  it('처음 읽기가 실패해 지난 값이 없으면, 다시 묻기를 기다리는 동안에도 실패 까닭과 남은 분을 보여 준다(까닭이 "잠시 뒤 다시 묻습니다"로 덮이던 일)', async () => {
    await claudeHome();
    let now = NOW;
    const fetch = vi.fn(async () => new Response('', { status: 429 }));
    const limits = createUsageLimits(deps({ fetch, now: () => now }));
    const accounts = [{ id: 'claude-code', backend: 'claude-code' }];

    const [first] = await limits.read(accounts);
    expect(first?.error).toBe('Claude 사용량 API가 요청을 잠시 막았습니다 · 20분 뒤 다시 묻습니다');
    now += 3 * 60_000;
    const [waiting] = await limits.read(accounts, { refresh: true });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(waiting).toMatchObject({ status: 'unknown', windows: [] });
    // 물러남은 20분이고 3분이 지났다
    expect(waiting?.error).toBe('Claude 사용량 API가 요청을 잠시 막았습니다 · 17분 뒤 다시 묻습니다');
  });

  it('JANGSEUNG_CLAUDE_USAGE_API=0이면 Claude 사용량 API를 부르지 않는다', async () => {
    await claudeHome();
    const fetch = vi.fn(async () => Response.json(usageBody()));
    const limits = createUsageLimits(deps({ fetch, env: { JANGSEUNG_CLAUDE_USAGE_API: '0' } }));

    const [result] = await limits.read([{ id: 'claude-code', backend: 'claude-code' }]);

    expect(fetch).not.toHaveBeenCalled();
    expect(result).toMatchObject({ status: 'unknown', source: 'disabled' });
  });

  it('처음부터 읽지 못하면 모름으로 두고 까닭을 적는다', async () => {
    const limits = createUsageLimits(deps());

    const [result] = await limits.read([{ id: 'claude-code', backend: 'claude-code' }]);

    expect(result).toMatchObject({ status: 'unknown', windows: [] });
    expect(result?.error).toContain('로그인');
  });
});

describe('cached(고르기가 쓰는 캐시된 한도, #1842)', () => {
  async function claudeHome() {
    await import('node:fs/promises').then((fs) => fs.mkdir(path.join(dir, '.claude'), { recursive: true }));
    await writeFile(path.join(dir, '.claude', '.credentials.json'), credentials());
  }
  const account = { id: 'claude-code', backend: 'claude-code' };

  it('읽은 적이 없으면 없음이고 사용량 API를 부르지 않는다', () => {
    const fetch = vi.fn(async () => Response.json(usageBody()));
    const limits = createUsageLimits(deps({ fetch }));
    expect(limits.cached(account)).toBeUndefined();
    expect(fetch).not.toHaveBeenCalled();
  });

  it('마지막으로 읽기에 성공한 값을 돌려주고, 묻는 간격이 지나도 새로 묻지 않는다', async () => {
    await claudeHome();
    let now = NOW;
    const fetch = vi.fn(async () => Response.json(usageBody()));
    const limits = createUsageLimits(deps({ fetch, now: () => now }));
    await limits.read([account]);
    now += 60 * 60_000;
    const cached = limits.cached(account);
    expect(cached).toMatchObject({ status: 'warn', source: 'claude-oauth', fetchedAt: new Date(NOW).toISOString() });
    expect(cached?.windows.map((window) => window.kind)).toEqual(['five_hour', 'weekly']);
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it('마지막 읽기가 실패했으면(429 포함) 지난 값을 쓰지 않는다', async () => {
    await claudeHome();
    let now = NOW;
    let status = 200;
    const fetch = vi.fn(async () => (status === 200 ? Response.json(usageBody()) : new Response('', { status })));
    const limits = createUsageLimits(deps({ fetch, now: () => now }));
    await limits.read([account]);
    status = 429;
    now += 11 * 60_000;
    await limits.read([account]);
    expect(limits.cached(account)).toBeUndefined();
  });

  it('JANGSEUNG_CLAUDE_USAGE_API=0이면 없음이다', async () => {
    await claudeHome();
    const env: Record<string, string | undefined> = {};
    const limits = createUsageLimits(deps({ env }));
    await limits.read([account]);
    env.JANGSEUNG_CLAUDE_USAGE_API = '0';
    expect(limits.cached(account)).toBeUndefined();
  });
});

describe('routingQuota(한도 → 고르기 입력)', () => {
  const fresh: AccountLimits = {
    id: 'claude-code',
    backend: 'claude-code',
    status: 'warn',
    source: 'claude-oauth',
    fetchedAt: '2026-10-23T12:00:00.000Z',
    windows: [
      { kind: 'five_hour', usedPercent: 37, resetsAt: '2026-10-23T13:50:00.000Z' },
      { kind: 'weekly', usedPercent: 90.4, resetsAt: '2026-10-26T02:00:00.000Z' },
      { kind: 'other', usedPercent: 10, minutes: 60 },
    ],
  };

  it('5시간·주간 창과 읽은 시각만 넘긴다', () => {
    expect(routingQuota(fresh)).toEqual({
      fetchedAt: '2026-10-23T12:00:00.000Z',
      windows: [
        { kind: 'five_hour', usedPercent: 37, resetsAt: '2026-10-23T13:50:00.000Z' },
        { kind: 'weekly', usedPercent: 90.4, resetsAt: '2026-10-26T02:00:00.000Z' },
      ],
    });
  });

  it('없거나·모름·오래된 값·오류가 있는 값·Claude가 아닌 값은 넘기지 않는다(모름)', () => {
    expect(routingQuota(undefined)).toBeUndefined();
    expect(routingQuota({ ...fresh, status: 'unknown' })).toBeUndefined();
    expect(routingQuota({ ...fresh, stale: true })).toBeUndefined();
    expect(routingQuota({ ...fresh, error: '잠시 뒤 다시 묻습니다' })).toBeUndefined();
    expect(routingQuota({ ...fresh, source: 'codex-app-server', backend: 'codex' })).toBeUndefined();
    expect(routingQuota({ ...fresh, source: 'disabled' })).toBeUndefined();
  });
});

describe('limitAccounts', () => {
  const home = '/home/kim';

  it('계정 목록에서 한도를 읽을 계정(id·CLI·설정 폴더)만 꺼낸다', () => {
    const list = [
      { id: 'claude-code', name: '기본', backend: 'claude-code', builtin: true as const },
      { id: 'acct-1', name: '피오', backend: 'claude-code', configDir: '/home/kim/.claude-fio', sprite: 'fio.gif' },
      { id: 'codex', name: '마르코', backend: 'codex' },
      { id: 'gemini', name: '기본', backend: 'gemini', builtin: true as const },
    ];

    expect(limitAccounts(list, home)).toEqual([
      { id: 'claude-code', backend: 'claude-code' },
      { id: 'acct-1', backend: 'claude-code', configDir: '/home/kim/.claude-fio' },
      { id: 'codex', backend: 'codex' },
      { id: 'gemini', backend: 'gemini' },
    ]);
  });

  it('한도가 없는 CLI(commandcode·opencode)는 뺀다', () => {
    const list = [{ id: 'opencode', name: '기본', backend: 'opencode' }, { id: 'commandcode', name: '기본', backend: 'commandcode' }];
    expect(limitAccounts(list, home)).toEqual([]);
  });

  it('같은 설정 폴더를 가리키는 계정은 앞의 하나만 둔다(기본 계정의 폴더를 손으로 다시 적은 것 포함)', () => {
    const list = [
      { id: 'claude-code', name: '기본', backend: 'claude-code' },
      { id: 'acct-1', name: '다시 적은 기본', backend: 'claude-code', configDir: '/home/kim/.claude/' },
      { id: 'acct-2', name: '일', backend: 'claude-code', configDir: '/home/kim/.claude-work' },
      { id: 'acct-3', name: '일 또', backend: 'claude-code', configDir: '/home/kim/./.claude-work' },
      { id: 'acct-4', name: '코덱스 일', backend: 'codex', configDir: '/home/kim/.claude-work' },
    ];

    expect(limitAccounts(list, home).map((account) => account.id)).toEqual(['claude-code', 'acct-2', 'acct-4']);
  });
});

describe('소모 속도 표본(#1864)', () => {
  const account = { id: 'claude-code', backend: 'claude-code' };
  const RESET = '2026-10-23T13:50:00.000Z';
  const MIN = 60_000;

  /** 토큰이 오래 가는 자격(표본을 여러 번 쌓는 시험용) */
  async function longHome() {
    await import('node:fs/promises').then((fs) => fs.mkdir(path.join(dir, '.claude'), { recursive: true }));
    await writeFile(path.join(dir, '.claude', '.credentials.json'), credentials({ expiresAt: NOW + 30 * 24 * 3_600_000 }));
  }

  /** 읽을 때마다 사용률을 바꿔 주는 사용량 API. status가 200이 아니면 그 상태로 답한다 */
  function usageApi() {
    const state = { used: 20, status: 200 };
    const fetch = vi.fn(async () =>
      state.status === 200 ? Response.json({ five_hour: { utilization: state.used, resets_at: RESET }, seven_day: { utilization: 30, resets_at: '2026-10-26T02:00:00Z' } }) : new Response('', { status: state.status }),
    );
    return { state, fetch };
  }

  it('읽기에 성공할 때마다 5시간 창의 표본(읽은 시각·사용률·초기화 시각)을 쌓고, 묻지 않은 읽기는 쌓지 않는다', async () => {
    await longHome();
    let now = NOW;
    const api = usageApi();
    const limits = createUsageLimits(deps({ fetch: api.fetch, now: () => now }));
    await limits.read([account]);
    now += 5 * MIN; // 10분 안: 묻지 않고 캐시를 준다
    await limits.read([account]);
    now += 15 * MIN;
    api.state.used = 40;
    await limits.read([account]);

    expect(api.fetch).toHaveBeenCalledTimes(2);
    expect(limits.fiveHourSamples(account)).toEqual([
      { at: new Date(NOW).toISOString(), usedPercent: 20, resetsAt: RESET },
      { at: new Date(NOW + 20 * MIN).toISOString(), usedPercent: 40, resetsAt: RESET },
    ]);
    // 토큰·응답 원문은 표본에 싣지 않는다
    expect(JSON.stringify(limits.fiveHourSamples(account))).not.toContain('tok-123');
  });

  it('표본은 마지막 24개만 둔다', async () => {
    await longHome();
    let now = NOW;
    const api = usageApi();
    const limits = createUsageLimits(deps({ fetch: api.fetch, now: () => now }));
    for (let index = 0; index < 30; index++) {
      api.state.used = index;
      await limits.read([account]);
      now += 10 * MIN;
    }
    const samples = limits.fiveHourSamples(account);
    expect(samples).toHaveLength(24);
    expect(samples[0]?.usedPercent).toBe(6);
    expect(samples.at(-1)?.usedPercent).toBe(29);
  });

  it('실패한 읽기(429 포함)는 쌓지 않고, 실패한 동안은 표본을 넘기지 않는다', async () => {
    await longHome();
    let now = NOW;
    const api = usageApi();
    const limits = createUsageLimits(deps({ fetch: api.fetch, now: () => now }));
    await limits.read([account]);
    api.state.status = 429;
    now += 11 * MIN;
    const [stale] = await limits.read([account]);
    expect(stale?.stale).toBe(true);
    expect(limits.fiveHourSamples(account)).toEqual([]);
    api.state.status = 500;
    now += 30 * MIN;
    await limits.read([account]);
    api.state.status = 200;
    api.state.used = 50;
    now += 30 * MIN;
    await limits.read([account]);
    expect(limits.fiveHourSamples(account).map((sample) => sample.usedPercent)).toEqual([20, 50]);
  });

  it('Claude 사용량 API를 꺼 두면 묻지도 쌓지도 않는다. Codex 한도는 쌓지 않는다', async () => {
    await longHome();
    const api = usageApi();
    const off = createUsageLimits(deps({ fetch: api.fetch, env: { JANGSEUNG_CLAUDE_USAGE_API: '0' } }));
    await off.read([account]);
    expect(api.fetch).not.toHaveBeenCalled();
    expect(off.fiveHourSamples(account)).toEqual([]);

    const readCodex = vi.fn(async () => ({ reached: false, windows: [{ kind: 'five_hour' as const, usedPercent: 10, resetsAt: RESET }] }));
    const codex = createUsageLimits(deps({ readCodex }));
    await codex.read([{ id: 'codex', backend: 'codex' }]);
    expect(codex.fiveHourSamples({ id: 'codex', backend: 'codex' })).toEqual([]);
  });

  it('5시간 창이나 초기화 시각이 없는 읽기는 쌓지 않는다', async () => {
    await longHome();
    const fetch = vi.fn(async () => Response.json({ five_hour: { utilization: 10 }, seven_day: { utilization: 30, resets_at: '2026-10-26T02:00:00Z' } }));
    const limits = createUsageLimits(deps({ fetch }));
    await limits.read([account]);
    expect(limits.fiveHourSamples(account)).toEqual([]);
  });

  it('routingQuota가 표본을 고르기 입력에 싣는다(주지 않으면 싣지 않는다)', () => {
    const fresh: AccountLimits = { id: 'claude-code', backend: 'claude-code', status: 'ok', source: 'claude-oauth', fetchedAt: '2026-10-23T12:00:00.000Z', windows: [{ kind: 'five_hour', usedPercent: 37, resetsAt: RESET }] };
    const samples = [{ at: '2026-10-23T12:00:00.000Z', usedPercent: 37, resetsAt: RESET }];
    expect(routingQuota(fresh, samples)).toEqual({ fetchedAt: '2026-10-23T12:00:00.000Z', windows: [{ kind: 'five_hour', usedPercent: 37, resetsAt: RESET }], fiveHourSamples: samples });
    expect(routingQuota(fresh)).not.toHaveProperty('fiveHourSamples');
    expect(routingQuota({ ...fresh, stale: true }, samples)).toBeUndefined();
  });

  it('읽은 한도에 5시간 창 바닥 예상을 싣는다(모델 고르기와 같은 계산). Claude 계정만이다', async () => {
    await longHome();
    let now = NOW;
    const api = usageApi();
    const readCodex = vi.fn(async () => ({ reached: false, windows: [{ kind: 'five_hour' as const, usedPercent: 10, resetsAt: RESET }] }));
    const limits = createUsageLimits(deps({ fetch: api.fetch, readCodex, now: () => now }));
    const accounts = [account, { id: 'codex', backend: 'codex' }];
    const [first, codex] = await limits.read(accounts);
    expect(first?.fiveHourBurn).toMatchObject({ state: 'unknown' });
    expect(codex).not.toHaveProperty('fiveHourBurn');
    // 40분에 40%(시간당 60%) → 남은 40%는 40분 뒤. 초기화(13:50)보다 30분 이르다
    for (const used of [40, 60]) {
      now += 20 * MIN;
      api.state.used = used;
      await limits.read(accounts);
    }
    const [hot] = await limits.read(accounts);
    expect(hot?.fiveHourBurn).toEqual({ state: 'before_reset', ratePerHour: 60, exhaustsAt: '2026-10-23T13:20:00.000Z', resetsAt: RESET });
    // 고르기에 넘기는 값과 같은 입력이다
    expect(routingQuota(limits.cached(account), limits.fiveHourSamples(account))?.fiveHourSamples).toHaveLength(3);
    // 캐시에 남은 값에는 싣지 않는다(읽을 때마다 새로 셈한다)
    expect(limits.cached(account)).not.toHaveProperty('fiveHourBurn');
  });
});
