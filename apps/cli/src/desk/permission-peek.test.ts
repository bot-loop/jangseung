/** 권한을 묻는 도구가 하려는 일을 카드에 보인다(ADR-386) */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cardLines, spaceScreen } from './cards';
import { DeskApp, type DeskClient, type DeskIo } from './desk';
import { initialState, type DeskState } from './keys';
import { peekFor } from './permission-peek';
import { stringWidth, stripAnsi } from './screen';
import { defaultSprite } from './sprite';
import { DEFAULT_THEME } from './theme';
import type { ActivityLogView, DeskItem, PermissionPeekView } from './types';

const NOW = Date.parse('2027-01-02T12:00:00Z');
const AT = '2027-01-02T11:59:50.000Z';
const LATER = '2027-01-02T11:59:55.000Z';
const item = (patch: Partial<DeskItem> = {}): DeskItem => ({
  kind: 'session', id: 's', title: '결제 실패 경로', projectName: 'shop', state: 'working', backend: 'claude-code', lastActivityAt: AT, permissionAt: AT,
  terminal: { cli: 'up', waiting: 'permission', message: 'Edit 허락 필요: src/pay.ts' }, ...patch,
});
const draw = (target: DeskItem, permission: PermissionPeekView | undefined, options: { selected?: boolean; width?: number } = {}) =>
  cardLines({ item: target, selected: options.selected ?? false, flagged: false, withLimits: false, sprite: defaultSprite('claude-code'), ...(permission ? { permission } : {}) }, options.width ?? 84, DEFAULT_THEME, NOW);
const text = (lines: readonly string[]) => lines.map(stripAnsi).join('\n');
const SIX = ['- a1', '- a2', '- a3', '+ b1', '+ b2', '+ b3'];

describe('카드', () => {
  it('지금 줄 바로 아래에 바뀌는 줄을 보인다. 고르지 않은 카드는 세 줄이고 더 있다고 적는다', () => {
    const folded = draw(item(), { at: AT, lines: SIX }).map(stripAnsi);
    const now = folded.findIndex((line) => line.includes('Edit 허락 필요: src/pay.ts'));
    expect(folded[now + 1]).toContain('- a1');
    expect(text(folded)).toContain('- a3');
    expect(text(folded)).not.toContain('+ b1');
    expect(text(folded)).toContain('… 더 있습니다');
    const picked = text(draw(item(), { at: AT, lines: SIX }, { selected: true }));
    expect(picked).toContain('+ b3');
    expect(picked).not.toContain('더 있습니다');
    expect(text(draw(item(), { at: AT, lines: SIX, truncated: true }, { selected: true }))).toContain('… 더 있습니다');
  });

  it('지금 묻는 권한의 내용이 아니거나 권한을 묻지 않으면 그리지 않는다', () => {
    const peek = { at: AT, lines: ['+ 비밀스러운 줄'] };
    expect(text(draw(item(), peek))).toContain('비밀스러운');
    expect(text(draw(item({ permissionAt: LATER }), peek))).not.toContain('비밀스러운');
    expect(text(draw(item({ permissionAt: undefined }), peek))).not.toContain('비밀스러운');
    expect(text(draw(item({ terminal: { cli: 'up', waiting: 'idle' } }), peek))).not.toContain('비밀스러운');
  });

  it('지금 줄에 이미 다 보이는 명령은 되풀이하지 않고, 좁아서 잘리면 나눠서 다 보인다', () => {
    const ask = item({ terminal: { cli: 'up', waiting: 'permission', message: 'Bash 허락 필요: rm -rf build/output/web dist/old' } });
    const peek = { at: AT, lines: ['rm -rf build/output/web dist/old'] };
    expect(text(draw(ask, peek)).match(/rm -rf/g)).toHaveLength(1);
    const narrow = draw(ask, peek, { width: 46 });
    expect(text(narrow)).toContain('dist/old');
    for (const line of narrow) expect(stringWidth(stripAnsi(line))).toBe(46);
    // 쓰기 거절이 함께 있으면 지금 줄이 밀려 잘릴 수 있다
    expect(text(draw({ ...ask, turnDenied: 1 }, peek)).match(/rm -rf/g)).toHaveLength(2);
  });

  it('앞 도구의 거절을 지금 줄에 보일 때는 무엇을 묻는지부터 적는다', () => {
    const failed = item({ now: { tool: 'Write', target: 'x.ts', at: AT, error: '쓰기 범위 밖입니다' } });
    const lines = draw(failed, { at: AT, lines: ['+ b'] }).map(stripAnsi);
    const ask = lines.findIndex((line) => line.includes('Edit 허락 필요: src/pay.ts'));
    expect(ask).toBeGreaterThan(0);
    expect(lines[ask + 1]).toContain('+ b');
  });

  it('보이지 않는 까닭과 지운 글자를 알린다', () => {
    expect(text(draw(item(), { at: AT, lines: [], withheld: 'secret' }))).toContain('비밀 값이 들 수 있어 내용을 보이지 않습니다');
    const ask = item({ terminal: { cli: 'up', waiting: 'permission', message: 'Bash 허락 필요: ls' } });
    const shown = text(draw(ask, { at: AT, lines: ['ls'], stripped: true }));
    expect(shown).toContain('보이지 않는 글자가 섞여 있어');
  });

  it('낮은 화면에서는 내용을 빼서라도 카드가 들어가게 하고, 한 줄도 폭을 넘지 않는다', () => {
    const state = { ...initialState(), items: [item()], view: 'space', permissions: { s: { at: AT, lines: SIX } } } as DeskState;
    const high = spaceScreen(state, { x: 0, y: 0, w: 100, h: 40 }, NOW).lines;
    expect(text(high)).toContain('- a1');
    const low = text(spaceScreen(state, { x: 0, y: 0, w: 100, h: 14 }, NOW).lines);
    expect(low).toContain('╰');
    expect(low).not.toContain('- a1');
    for (const h of [8, 10, 12]) for (const line of spaceScreen(state, { x: 0, y: 0, w: 100, h }, NOW).lines) expect(stringWidth(stripAnsi(line))).toBe(100);
  });
});

describe('받은 내용 거르기', () => {
  it('모르는 꼴은 버리고, 제어 문자를 지우고, 줄 수와 길이에 상한을 둔다', () => {
    for (const raw of [undefined, null, 1, 'x', {}, { at: AT }, { at: AT, lines: 'x' }]) expect(peekFor(item(), raw)).toBeUndefined();
    expect(peekFor(item(), { at: AT, lines: ['+ a\x1b[2J\u202eb', 3] })).toEqual({ at: AT, lines: ['+ ab'], truncated: true });
    const big = peekFor(item(), { at: AT, lines: Array.from({ length: 50 }, () => 'x'.repeat(5_000)) });
    expect(big?.lines).toHaveLength(12);
    expect(big?.lines[0]).toHaveLength(400);
    expect(big?.truncated).toBe(true);
    expect(peekFor(item(), { at: AT, lines: ['새는 값'], withheld: '모르는 까닭' })).toEqual({ at: AT, lines: [], withheld: 'unknown' });
  });
});

class FakeIo implements DeskIo {
  out: string[] = [];
  write(data: string) {
    this.out.push(data);
  }
  size() {
    return { cols: 120, rows: 40 };
  }
  onInput() {}
  onResize() {}
  setRaw() {}
}

class FakeClient implements DeskClient {
  calls: string[] = [];
  pending: Array<{ resolve: (value: ActivityLogView) => void; reject: (error: Error) => void }> = [];
  push: (items: DeskItem[]) => void = () => {};
  async agents() {
    return { items: [] };
  }
  async projects() {
    return [];
  }
  async accounts() {
    return [];
  }
  async rules() {
    return { allowed: ['claude-code'], defaultBackend: 'claude-code' };
  }
  async preview() {
    return { backend: 'claude-code', rule: 'default' as const, matched: '' };
  }
  async start(): Promise<never> {
    throw new Error('쓰지 않는다');
  }
  async open() {}
  async resize() {}
  async input() {}
  async stop() {}
  async resume() {}
  async rename() {}
  stream(_ids: readonly string[], _on: unknown, signal: AbortSignal): Promise<void> {
    return new Promise((resolve) => signal.addEventListener('abort', () => resolve()));
  }
  agentsStream(on: (overview: { items: DeskItem[] }) => void, signal: AbortSignal): Promise<void> {
    this.push = (items) => on({ items });
    return new Promise((resolve) => signal.addEventListener('abort', () => resolve()));
  }
  agentActivity(id: string): Promise<ActivityLogView> {
    this.calls.push(id);
    return new Promise((resolve, reject) => this.pending.push({ resolve, reject }));
  }
}

describe('desk가 내용을 받는 때', () => {
  let client: FakeClient;
  let app: DeskApp;
  beforeEach(() => {
    vi.useFakeTimers({ now: NOW });
    client = new FakeClient();
    app = new DeskApp(client, [item({ id: 'z', permissionAt: undefined, terminal: { cli: 'up' } })], new FakeIo(), {});
    void app.run();
  });
  afterEach(() => {
    vi.useRealTimers();
  });
  const settle = () => vi.advanceTimersByTimeAsync(50);
  const held = () => app.state.permissions ?? {};
  const answer = (at: number, permission?: PermissionPeekView) => client.pending[at]!.resolve({ agents: [], ...(permission ? { permission } : {}) });

  it('권한을 묻는 세션만, 한 권한에 한 번만 묻고, 풀리면 바로 지운다', async () => {
    await settle();
    client.push([item({ id: 'a' }), item({ id: 'b', permissionAt: undefined, terminal: { cli: 'up', waiting: 'idle' } })]);
    expect(client.calls).toEqual(['a']);
    answer(0, { at: AT, lines: ['+ a'] });
    await settle();
    expect(held()).toEqual({ a: { at: AT, lines: ['+ a'] } });
    client.push([item({ id: 'a', costUsd: 1 })]);
    expect(client.calls).toEqual(['a']);
    expect(held()).toHaveProperty('a');
    client.push([item({ id: 'a', permissionAt: undefined, terminal: { cli: 'up' } })]);
    expect(held()).toEqual({});
  });

  it('다음 권한으로 바뀌면 앞 내용을 바로 지우고 다시 묻는다. 늦게 온 앞 답은 버린다', async () => {
    await settle();
    client.push([item({ id: 'a' })]);
    client.push([item({ id: 'a', permissionAt: LATER })]);
    expect(client.calls).toEqual(['a', 'a']);
    answer(1, { at: LATER, lines: ['+ 새것'] });
    answer(0, { at: AT, lines: ['+ 앞것'] });
    await settle();
    expect(held()).toEqual({ a: { at: LATER, lines: ['+ 새것'] } });
    client.push([item({ id: 'a', permissionAt: '2027-01-02T12:00:01.000Z' })]);
    expect(held()).toEqual({});
  });

  it('받지 못하면(옛 스튜디오, 권한 없음) 조용히 한 줄만 보이고, 받는 사이 풀리면 넣지 않는다', async () => {
    await settle();
    client.push([item({ id: 'a' })]);
    client.pending[0]!.reject(new Error('404'));
    await settle();
    expect(held()).toEqual({});
    client.push([item({ id: 'a', permissionAt: LATER })]);
    client.push([]);
    answer(1, { at: LATER, lines: ['+ x'] });
    await settle();
    expect(held()).toEqual({});
  });
});
