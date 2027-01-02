import { existsSync, mkdtempSync, readFileSync, renameSync, rmSync, statSync, writeFileSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { loadDeskLayout, saveDeskLayout, type DeskLayout } from './config';
import { createTabsStore, TABS_FILE } from './tabs-store';
import type { SavedTab, TabsSnapshot } from './tabs';

/** 이 이름으로 끝나는 파일의 쓰기만 실패한다 */
const disk = vi.hoisted(() => ({ full: undefined as string | undefined }));
vi.mock('@jangseung/spec/durable-write', async (original) => {
  const real = await original<typeof import('@jangseung/spec/durable-write')>();
  const writeDurableSync: typeof real.writeDurableSync = (file, ...rest) => {
    if (disk.full && file.endsWith(disk.full)) throw new Error('ENOSPC');
    real.writeDurableSync(file, ...rest);
  };
  return { ...real, writeDurableSync };
});

/** 0.7.0의 loadDeskLayout·saveDeskLayout을 그대로 옮긴 것(옛 판의 읽고 다시 저장하기). config.ts가 바뀌어도 이 셈은 옛 판 그대로여야 한다 */
function oldDeskRoundTrip(dir: string, change: (layout: any) => void = () => {}): void {
  const file = join(dir, 'desk-state.json');
  const values = JSON.parse(readFileSync(file, 'utf8')) as Record<string, unknown>;
  const layout = values.layout === 2 || values.layout === 4 ? values.layout : 1;
  const saved = Array.isArray(values.slots) ? values.slots : [];
  const slots = Array.from({ length: 4 }, (_, slot) => {
    const id = saved[slot];
    return typeof id === 'string' && id && slot < layout ? id : undefined;
  });
  const focus = typeof values.focus === 'number' && Number.isInteger(values.focus) && values.focus >= 0 && values.focus < layout ? values.focus : 0;
  const ids = (value: unknown) => (Array.isArray(value) ? value.filter((id): id is string => typeof id === 'string' && id !== '') : undefined);
  const flagged = ids(values.flagged);
  const unseenDone = ids(values.unseenDone);
  const loaded = { layout, slots, focus, zoom: values.zoom === true, sidebarHidden: values.sidebarHidden === true, ...(flagged ? { flagged } : {}), ...(unseenDone ? { unseenDone } : {}) };
  change(loaded);
  mkdirSync(dirname(file), { recursive: true });
  const temp = `${file}.old.tmp`;
  writeFileSync(temp, `${JSON.stringify({ ...loaded, slots: loaded.slots.map((id: string | undefined) => id ?? null) }, null, 2)}\n`);
  renameSync(temp, file);
}

const ROW = { dir: 'row', ratio: 0.5, a: 'pane', b: 'pane' } as const;
const tab = (id: string, patch: Partial<SavedTab> = {}): SavedTab => ({ id, space: 'shop', grid: 'pane', slots: [undefined], focus: 0, zoom: false, ...patch });
const snapshot = (tabs: SavedTab[], selected = tabs[0]!.id, patch: Partial<TabsSnapshot> = {}): TabsSnapshot => ({ tabs, tab: selected, lastTab: [{ space: 'shop', tab: selected }], sidebarHidden: false, flagged: [], unseenDone: [], ...patch });

let dir: string;
beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'desk-tabs-'));
});
afterEach(() => {
  disk.full = undefined;
  rmSync(dir, { recursive: true, force: true });
});

const store = () => createTabsStore(dir, { load: () => loadDeskLayout(dir), save: (layout: DeskLayout) => saveDeskLayout(dir, layout) });
const read = () => JSON.parse(readFileSync(join(dir, TABS_FILE), 'utf8'));
const ids = () => read().tabs.map((entry: any) => entry.id);
const two = () => [tab('t1', { grid: ROW, slots: ['s1', 's2'], focus: 1, name: '구현' }), tab('t2', { slots: ['s3'] })];

/** 읽은 것을 기준으로 삼는다(desk가 시작할 때 하는 일) */
function started() {
  const handle = store();
  const loaded = handle.load();
  if (loaded.tabs) handle.remember(snapshot(loaded.tabs.tabs, loaded.tabs.tab, { lastTab: loaded.tabs.lastTab }));
  return { handle, loaded };
}

describe('desk-tabs.json(#2008, ADR-375)', () => {
  it('저장한 탭을 다시 읽고, 파일은 0600이며, 옛 배치 파일에는 고른 탭을 옛 꼴로 옮겨 적는다', () => {
    store().save(snapshot(two()));
    expect(statSync(join(dir, TABS_FILE)).mode & 0o777).toBe(0o600);
    expect(loadDeskLayout(dir)).toMatchObject({ layout: 2, slots: ['s1', 's2', undefined, undefined], focus: 1, zoom: false });
    const loaded = store().load();
    expect(loaded.tabs!.tabs).toEqual(two());
    expect(loaded.tabs!.tab).toBe('t1');
    expect(loaded.notices).toEqual([]);
  });

  it('칸이 3개 이상이면 4칸으로 적고, 고른 칸이 다섯째 뒤면 넷째 자리에 넣는다', () => {
    const three = { dir: 'col', ratio: 0.5, a: ROW, b: ROW } as const;
    const six = { dir: 'row', ratio: 0.5, a: three, b: ROW } as const;
    store().save(snapshot([tab('t1', { grid: six, slots: ['a', 'b', 'c', 'd', 'e', 'f'], focus: 5 })]));
    expect(loadDeskLayout(dir)).toMatchObject({ layout: 4, slots: ['a', 'b', 'c', 'f'], focus: 3 });
  });

  it('옛 판이 읽고 다시 저장해도 탭이 모두 남는다', () => {
    store().save(snapshot(two()));
    oldDeskRoundTrip(dir);
    const loaded = store().load();
    expect(loaded.tabs!.tabs).toEqual(two());
  });

  it('옛 판이 바꾼 칸은 그때의 탭에 보이고 다른 탭은 그대로다', () => {
    store().save(snapshot(two()));
    oldDeskRoundTrip(dir, (layout) => {
      layout.layout = 1;
      layout.focus = 0;
      layout.slots = ['s9', undefined, undefined, undefined];
    });
    const { handle, loaded } = started();
    expect(loaded.tabs!.tabs[0]).toMatchObject({ id: 't1', grid: 'pane', slots: ['s9'], name: '구현' });
    expect(loaded.tabs!.tabs[1]).toEqual(two()[1]);
    // 바꾸지 않고 저장해도 옛 판의 변경이 파일에 남는다
    handle.save(snapshot(loaded.tabs!.tabs, 't1'));
    expect(read().tabs[0].slots).toEqual(['s9']);
  });

  it('직접 나눈 배치의 탭은 옛 판의 변경으로 덮지 않고 그 뒤에 새 탭으로 넣는다', () => {
    const custom = tab('t1', { grid: { dir: 'col', ratio: 0.5, a: 'pane', b: 'pane' }, slots: ['s1', 's2'] });
    store().save(snapshot([custom, tab('t2')]));
    oldDeskRoundTrip(dir, (layout) => (layout.slots = ['s9', undefined, undefined, undefined]));
    const loaded = store().load();
    expect(loaded.tabs!.tabs.map((entry) => entry.id).slice(0, 1)).toEqual(['t1']);
    expect(loaded.tabs!.tabs).toHaveLength(3);
    expect(loaded.tabs!.tabs[0]).toEqual(custom);
    expect(loaded.tabs!.tabs[1]).toMatchObject({ slots: ['s9', undefined], space: 'shop' });
    expect(loaded.tabs!.tab).toBe(loaded.tabs!.tabs[1]!.id);
  });

  it('탭 파일만 쓰고 끊겼으면 배치 파일이 앞 거울과 같아 옛 판의 변경으로 보지 않는다', () => {
    store().save(snapshot(two()));
    const stale = readFileSync(join(dir, 'desk-state.json'), 'utf8');
    store().save(snapshot([tab('t1', { grid: ROW, slots: ['s4', 's5'] }), tab('t2', { slots: ['s3'] })]));
    writeFileSync(join(dir, 'desk-state.json'), stale);
    expect(store().load().tabs!.tabs[0]!.slots).toEqual(['s4', 's5']);
  });

  it('모르는 version의 파일은 읽지도 쓰지도 않는다', () => {
    const text = JSON.stringify({ version: 2, tabs: [{ id: 'zz' }] });
    writeFileSync(join(dir, TABS_FILE), text);
    const handle = store();
    const loaded = handle.load();
    expect(loaded.tabs).toBeUndefined();
    expect(loaded.notices).toEqual([expect.stringContaining('새 판이 쓴 탭은 그대로 두었습니다')]);
    handle.save(snapshot(two()));
    expect(readFileSync(join(dir, TABS_FILE), 'utf8')).toBe(text);
    expect(loadDeskLayout(dir)!.slots[0]).toBe('s1');
  });

  it.each([
    ['JSON이 아님', '{ 깨짐'],
    ['꼴이 틀림', '{"version":1,"tabs":3}'],
    ['너무 큼', `{"version":1,"tabs":[],"pad":"${'a'.repeat(1024 * 1024)}"}`],
  ])('깨진 파일(%s)은 .broken에 원래 내용을 남기고 배치 파일로 시작한다', (_name, text) => {
    writeFileSync(join(dir, TABS_FILE), text);
    const loaded = store().load();
    expect(loaded.tabs).toBeUndefined();
    expect(loaded.notices).toHaveLength(1);
    expect(readFileSync(join(dir, `${TABS_FILE}.broken`), 'utf8')).toBe(text);
    expect(existsSync(join(dir, TABS_FILE))).toBe(false);
  });

  it('탭 하나만 틀리면 그 탭만 고친다', () => {
    const deep = (depth: number): unknown => (depth === 0 ? 'pane' : { dir: 'row', ratio: 0.5, a: deep(depth - 1), b: 'pane' });
    writeFileSync(
      join(dir, TABS_FILE),
      `{"version":1,"lastTab":[],"mirror":{"tab":"b","now":null,"before":null},"tabs":[
        {"id":"a","space":"shop","grid":{"dir":"diagonal"},"slots":["s1","s2","s3"],"focus":9,"zoom":false},
        {"id":"b","space":"shop","grid":{"dir":"row","ratio":1e999,"a":"pane","b":"pane"},"slots":["shell:1","pin:x:y"],"focus":1,"zoom":true},
        {"id":"c","space":"shop","grid":${JSON.stringify(deep(9))},"slots":["s2","s4"],"focus":0,"zoom":false},
        {"id":"a","space":"blog","grid":"pane","slots":["s7"],"focus":0,"zoom":false},
        {"space":"shop"}
      ]}`,
    );
    const loaded = store().load();
    const tabs = loaded.tabs!.tabs;
    expect(tabs.map((entry) => entry.id)).toEqual(['a', 'b', 'c']);
    expect(tabs[0]).toMatchObject({ focus: 0, slots: ['s1', 's2', 's3', undefined] });
    expect(tabs[1]).toMatchObject({ grid: { ratio: 0.5 }, slots: [undefined, undefined], focus: 1, zoom: true });
    // 같은 세션이 두 탭에 있으면 고른 탭(mirror.tab), 그다음 앞의 탭 것을 남긴다
    expect(tabs[2]!.slots).toEqual([undefined, 's4']);
    expect(loaded.tabs!.tab).toBe('b');
  });

  it('두 desk가 번갈아 써도 서로 만든 탭이 남고, 닫은 탭은 되살아나지 않는다', () => {
    store().save(snapshot([tab('t1', { slots: ['s1'] }), tab('t2')]));
    const one = started();
    const other = started();
    // 첫 desk가 t3를 만들고 t2를 닫는다
    one.handle.save(snapshot([tab('t1', { slots: ['s1'] }), tab('t3', { slots: ['s3'] })]));
    // 둘째 desk는 t4를 만든다(t2는 바꾸지 않았다)
    other.handle.save(snapshot([tab('t1', { slots: ['s1'] }), tab('t2'), tab('t4', { slots: ['s4'] })]));
    expect(ids().sort()).toEqual(['t1', 't3', 't4']);
    one.handle.save(snapshot([tab('t1', { slots: ['s1'] }), tab('t3', { slots: ['s3'] })]));
    expect(ids().sort()).toEqual(['t1', 't3', 't4']);
    other.handle.save(snapshot([tab('t1', { slots: ['s1'] }), tab('t2'), tab('t4', { slots: ['s4'] })]));
    expect(ids().sort()).toEqual(['t1', 't3', 't4']);
  });

  it('바꾸지 않은 탭은 파일의 것을 남긴다', () => {
    store().save(snapshot(two()));
    const one = started();
    const other = started();
    one.handle.save(snapshot([two()[0]!, tab('t2', { slots: ['s8'] })]));
    other.handle.save(snapshot(two()));
    expect(read().tabs[1].slots).toEqual(['s8']);
  });

  it('없는 세션이라 비운 채 시작한 것은 바꾼 것으로 치지 않는다', () => {
    store().save(snapshot(two()));
    const handle = store();
    const loaded = handle.load();
    const emptied = loaded.tabs!.tabs.map((entry) => ({ ...entry, slots: entry.slots.map(() => undefined), focus: 0 }));
    handle.remember(snapshot(emptied, 't1'));
    handle.save(snapshot(emptied, 't1'));
    expect(read().tabs.map((entry: any) => entry.slots)).toEqual([['s1', 's2'], ['s3']]);
  });

  it('탭 파일을 쓰지 못하면 배치 파일도 바꾸지 않고 던진다', () => {
    store().save(snapshot(two()));
    const before = readFileSync(join(dir, 'desk-state.json'), 'utf8');
    disk.full = TABS_FILE;
    expect(() => store().save(snapshot([tab('t1', { slots: ['zz'] })]))).toThrow();
    expect(readFileSync(join(dir, 'desk-state.json'), 'utf8')).toBe(before);
  });
  it.each([
    ['지워짐', () => rmSync(join(dir, TABS_FILE))],
    ['깨짐', () => writeFileSync(join(dir, TABS_FILE), '{ 깨짐')],
  ])('켜 둔 사이 탭 파일이 %s: 다음 저장에도 바꾸지 않은 탭과 비운 칸이 남는다', (_name, spoil) => {
    store().save(snapshot(two()));
    const handle = store();
    const loaded = handle.load();
    // 세션이 목록에 없어 t2의 칸을 비운 채 시작했다
    const held = [loaded.tabs!.tabs[0]!, { ...loaded.tabs!.tabs[1]!, slots: [undefined] }];
    handle.remember(snapshot(held, 't1'));
    spoil();
    handle.save(snapshot(held, 't1'));
    expect(ids()).toEqual(['t1', 't2']);
    expect(read().tabs[1].slots).toEqual(['s3']);
    spoil();
    handle.save(snapshot([{ ...held[0]!, name: '새 이름' }, held[1]!], 't1'));
    expect(ids()).toEqual(['t1', 't2']);
    expect(read().tabs[0].name).toBe('새 이름');
  });

  it('탭 파일 없이 시작해 저장한 뒤 지워져도 탭이 모두 남는다', () => {
    const handle = store();
    handle.load();
    handle.save(snapshot(two()));
    rmSync(join(dir, TABS_FILE));
    handle.save(snapshot(two()));
    expect(ids()).toEqual(['t1', 't2']);
  });

  it('두 desk가 같은 세션을 다른 탭에 두면 저장한 파일에는 한 번만 남는다', () => {
    store().save(snapshot([tab('t1'), tab('t2')]));
    const one = started();
    const other = started();
    one.handle.save(snapshot([tab('t1', { slots: ['s1'] }), tab('t2')]));
    other.handle.save(snapshot([tab('t1'), tab('t2', { slots: ['s1'] })]));
    expect(read().tabs.flatMap((entry: any) => entry.slots).filter(Boolean)).toEqual(['s1']);
  });

  it('옮긴 차례를 저장한다', () => {
    store().save(snapshot(two()));
    const { handle } = started();
    handle.save(snapshot([two()[1]!, two()[0]!], 't1'));
    expect(ids()).toEqual(['t2', 't1']);
  });

  const written = (tabs: unknown[], extra: Record<string, unknown> = {}) => JSON.stringify({ version: 1, lastTab: [], mirror: { tab: 'a', now: null, before: null }, tabs, ...extra });

  it('잎이 9개를 넘는 나무는 바로 고르는 배치로 고친다', () => {
    const balanced = (leaves: number): unknown => (leaves === 1 ? 'pane' : { dir: 'row', ratio: 0.5, a: balanced(Math.ceil(leaves / 2)), b: balanced(Math.floor(leaves / 2)) });
    writeFileSync(join(dir, TABS_FILE), written([{ id: 'a', space: 'shop', grid: balanced(10), slots: ['s1'], focus: 0, zoom: false }]));
    expect(store().load().tabs!.tabs[0]!.grid).toBe('pane');
  });

  it('1MiB를 넘는 파일은 꼴이 맞아도 읽지 않는다', () => {
    writeFileSync(join(dir, TABS_FILE), written([tab('a')], { pad: 'a'.repeat(1024 * 1024) }));
    expect(store().load().tabs).toBeUndefined();
    expect(existsSync(join(dir, `${TABS_FILE}.broken`))).toBe(true);
  });

  it('읽을 때 탭 이름의 제어 글자를 지운다', () => {
    writeFileSync(join(dir, TABS_FILE), written([{ ...tab('a'), name: 'x\u001b[31my\u0007' }]));
    expect(store().load().tabs!.tabs[0]!.name).toBe('x[31my');
  });

  it('살릴 수 없는 탭이 있으면 원래 파일을 .broken에 복사해 둔다', () => {
    const text = written([tab('a'), { space: 'shop', slots: ['s7'] }]);
    writeFileSync(join(dir, TABS_FILE), text);
    const loaded = store().load();
    expect(loaded.tabs!.tabs.map((entry) => entry.id)).toEqual(['a']);
    expect(readFileSync(join(dir, `${TABS_FILE}.broken`), 'utf8')).toBe(text);
    expect(loaded.notices).toEqual([expect.stringContaining('.broken')]);
  });

  it('.broken에 복사하지 못해도 읽기는 던지지 않고, 원래 파일은 덮지 않는다', () => {
    store().save(snapshot(two()));
    const value = read();
    value.tabs.push({ space: 'shop' });
    writeFileSync(join(dir, TABS_FILE), JSON.stringify(value));
    mkdirSync(join(dir, `${TABS_FILE}.broken`));
    const original = readFileSync(join(dir, TABS_FILE), 'utf8');
    const handle = store();
    const loaded = handle.load();
    expect(loaded.tabs!.tabs.map((entry) => entry.id)).toEqual(['t1', 't2']);
    expect(loaded.notices.join(' ')).toContain('복사하지 못했습니다');
    expect(() => handle.save(snapshot(two()))).toThrow();
    expect(readFileSync(join(dir, TABS_FILE), 'utf8')).toBe(original);
  });

  it('켜 둔 사이 살릴 수 없는 탭이 생기면 저장이 덮기 전에 .broken에 복사한다', () => {
    const { handle } = started();
    handle.save(snapshot(two()));
    const value = read();
    value.tabs.push({ space: 'shop', note: 'written-by-another-desk' });
    writeFileSync(join(dir, TABS_FILE), JSON.stringify(value));
    handle.save(snapshot(two()));
    expect(readFileSync(join(dir, `${TABS_FILE}.broken`), 'utf8')).toContain('written-by-another-desk');
  });
});
