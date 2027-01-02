/**
 * 탭의 저장(ADR-375). 탭은 `desk-tabs.json`(0600)에 두고, `desk-state.json`에는 고른 탭을 옛 판의 꼴(거울)로 옮겨 적는다.
 * 옛 판은 아는 필드만 읽고 파일 전체를 다시 쓰므로, 탭을 옛 파일에 두면 옛 판이 한 번 저장할 때 모두 사라진다.
 *
 * - 옛 판이 바꿨는지는 거울(`now`·`before`)과 옛 파일의 네 값을 견줘 안다. 쓰는 차례는 탭 파일, 그다음 배치 파일이다
 * - 깨진 파일은 `.broken`으로 바꿔 달고, 모르는 `version`은 읽지도 쓰지도 않는다
 * - 쓰기 직전에 다시 읽어 탭 단위로 합친다. 이 desk가 바꾼 탭은 이 desk의 것, 아니면 파일의 것이다
 */
import { pickDataPathIn } from '@jangseung/spec/data-dirs';
import { setAsideBroken, writeDurableSync } from '@jangseung/spec/durable-write';
import { copyFileSync, mkdirSync, readFileSync, statSync } from 'node:fs';
import { dirname } from 'node:path';
import type { DeskLayout } from './config';
import { gridFor, leafCount, MAX_PANES, presetFor, presetOf, PRESET_GRIDS, type PaneGrid, type PaneLayout } from './screen';
import { MAX_TAB_NAME, newTabId, SLOT_COUNT, type LastTab, type SavedTab, type TabsSnapshot } from './tabs';

export const TABS_FILE = 'desk-tabs.json';
const VERSION = 1;
const MAX_BYTES = 1024 * 1024;
const MAX_DEPTH = 8;

interface Four {
  layout: PaneLayout;
  slots: Array<string | null>;
  focus: number;
  zoom: boolean;
}

interface FileTabs {
  lastTab: LastTab[];
  tabs: SavedTab[];
  mirror: { tab: string; now: Four | null; before: Four | null };
}

/** lossy: 살릴 수 없어 버린 탭이 있다 */
type Read = { kind: 'none' } | { kind: 'ok'; data: FileTabs; lossy: boolean } | { kind: 'broken' } | { kind: 'newer' };

export interface LoadedDesk {
  /** 옛 배치 파일의 값(사이드바 숨김·안 본 표시, 탭 파일이 없으면 칸 배치도) */
  layout?: DeskLayout;
  tabs?: { tabs: SavedTab[]; tab: string; lastTab: LastTab[] };
  /** 아래 줄에 한 번 알릴 것 */
  notices: string[];
}

export interface DeskTabsStore {
  load(): LoadedDesk;
  /** 시작할 때 손에 든 것. 이것과 같은 탭은 이 desk가 바꾸지 않은 탭이다(없는 세션이라 비운 것도 바꾼 것으로 치지 않는다) */
  remember(snapshot: TabsSnapshot): void;
  /** 탭 파일, 그다음 배치 파일을 쓴다. 실패하면 던진다 */
  save(snapshot: TabsSnapshot): void;
}

/** 옛 배치 파일을 읽고 쓰는 곳(config.ts의 loadDeskLayout·saveDeskLayout) */
export interface LayoutFile {
  load(): DeskLayout | undefined;
  save(layout: DeskLayout): void;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

/** 나무를 검사한다. 모양이 틀렸거나 잎·깊이가 상한을 넘으면 undefined. 비율이 유한하지 않으면 0.5다 */
function parseGrid(value: unknown, depth = 0): PaneGrid | undefined {
  if (value === 'pane') return 'pane';
  if (depth >= MAX_DEPTH || !isObject(value) || (value.dir !== 'row' && value.dir !== 'col')) return undefined;
  const a = parseGrid(value.a, depth + 1);
  const b = parseGrid(value.b, depth + 1);
  if (!a || !b) return undefined;
  const ratio = typeof value.ratio === 'number' && Number.isFinite(value.ratio) ? Math.min(0.95, Math.max(0.05, value.ratio)) : 0.5;
  return { dir: value.dir, ratio, a, b };
}

function parseTab(value: unknown): SavedTab | undefined {
  if (!isObject(value) || typeof value.id !== 'string' || !value.id || typeof value.space !== 'string') return undefined;
  const saved = Array.isArray(value.slots) ? value.slots : [];
  let grid = parseGrid(value.grid);
  // 나무가 틀리면 칸 수에 맞는 바로 고르는 배치로 고친다
  if (!grid || leafCount(grid) > MAX_PANES) grid = PRESET_GRIDS[presetFor(saved.length)];
  const slots = Array.from({ length: leafCount(grid) }, (_, at) => {
    const id = saved[at];
    return typeof id === 'string' && id && !id.startsWith('shell:') && !id.startsWith('pin:') ? id : undefined;
  });
  const focus = typeof value.focus === 'number' && Number.isInteger(value.focus) && value.focus >= 0 && value.focus < slots.length ? value.focus : 0;
  const name = typeof value.name === 'string' ? [...value.name.replace(/[\x00-\x1f\x7f-\x9f]/g, '')].slice(0, MAX_TAB_NAME).join('') : '';
  return { id: value.id, space: value.space, ...(name ? { name } : {}), grid, slots, focus, zoom: value.zoom === true };
}

/** 같은 세션이 두 탭에 있으면 앞선 차례의 탭 것만 남긴다. order가 먼저 볼 탭의 id다 */
function onePaneEach(tabs: readonly SavedTab[], order: readonly string[]): SavedTab[] {
  const rank = (id: string) => {
    const at = order.indexOf(id);
    return at < 0 ? order.length : at;
  };
  const seen = new Set<string>();
  const cleaned = new Map<string, SavedTab>();
  for (const tab of [...tabs].sort((a, b) => rank(a.id) - rank(b.id))) {
    const slots = tab.slots.map((id) => {
      if (id === undefined || seen.has(id)) return undefined;
      seen.add(id);
      return id;
    });
    cleaned.set(tab.id, { ...tab, slots });
  }
  return tabs.map((tab) => cleaned.get(tab.id)!);
}

function parseFour(value: unknown): Four | null | undefined {
  if (value === null) return null;
  if (!isObject(value) || !Array.isArray(value.slots)) return undefined;
  return four({ layout: value.layout as PaneLayout, slots: value.slots.map((id) => (typeof id === 'string' ? id : undefined)), focus: value.focus as number, zoom: value.zoom === true });
}

function four(layout: Pick<DeskLayout, 'layout' | 'slots' | 'focus' | 'zoom'>): Four {
  return { layout: layout.layout, slots: Array.from({ length: SLOT_COUNT }, (_, at) => layout.slots[at] ?? null), focus: layout.focus, zoom: layout.zoom === true };
}

const same = (a: Four | null, b: Four): boolean => a !== null && JSON.stringify(a) === JSON.stringify(b);

function parseFile(value: unknown): Read {
  if (!isObject(value) || typeof value.version !== 'number') return { kind: 'broken' };
  if (value.version !== VERSION) return { kind: 'newer' };
  if (!Array.isArray(value.tabs) || !isObject(value.mirror) || typeof value.mirror.tab !== 'string') return { kind: 'broken' };
  const now = parseFour(value.mirror.now);
  const before = parseFour(value.mirror.before);
  if (now === undefined || before === undefined) return { kind: 'broken' };
  const ids = new Set<string>();
  let lossy = false;
  const parsed = value.tabs.flatMap((entry) => {
    const tab = parseTab(entry);
    if (!tab) lossy = true;
    // 같은 탭 id는 뒤의 것을 버린다
    if (!tab || ids.has(tab.id)) return [];
    ids.add(tab.id);
    return [tab];
  });
  const lastTab = (Array.isArray(value.lastTab) ? value.lastTab : []).flatMap((entry) => (isObject(entry) && typeof entry.space === 'string' && typeof entry.tab === 'string' && ids.has(entry.tab) ? [{ space: entry.space, tab: entry.tab }] : []));
  return { kind: 'ok', lossy, data: { lastTab, tabs: onePaneEach(parsed, [value.mirror.tab]), mirror: { tab: value.mirror.tab, now, before } } };
}

export function readTabsFile(file: string): Read {
  let text: string;
  try {
    // 크기는 읽기 전에 본다
    if (statSync(file).size > MAX_BYTES) return { kind: 'broken' };
    text = readFileSync(file, 'utf8');
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === 'ENOENT' ? { kind: 'none' } : { kind: 'broken' };
  }
  try {
    return parseFile(JSON.parse(text));
  } catch {
    return { kind: 'broken' };
  }
}

/** 탭 하나를 옛 배치의 꼴로: 잎이 1·2개면 그 수, 3개 이상이면 4칸. 고른 칸이 다섯째 뒤면 넷째 자리에 넣는다 */
export function mirrorOf(tab: Pick<SavedTab, 'grid' | 'slots' | 'focus' | 'zoom'>): Pick<DeskLayout, 'layout' | 'slots' | 'focus' | 'zoom'> {
  const layout = presetFor(leafCount(tab.grid));
  const slots = Array.from({ length: SLOT_COUNT }, (_, at) => (at < layout ? tab.slots[at] : undefined));
  if (tab.focus >= SLOT_COUNT) slots[SLOT_COUNT - 1] = tab.slots[tab.focus];
  return { layout, slots, focus: Math.min(tab.focus, layout - 1), zoom: tab.zoom };
}

function print(tab: SavedTab): string {
  return JSON.stringify([tab.space, tab.name ?? null, gridFor(leafCount(tab.grid), tab.grid), tab.slots.map((id) => id ?? null), tab.focus, tab.zoom]);
}

export function createTabsStore(dir: string, layoutFile: LayoutFile): DeskTabsStore {
  const file = () => pickDataPathIn(dir, TABS_FILE);
  /** 이 desk가 마지막으로 안 그 탭의 모습 */
  const base = new Map<string, string>();
  /** 이 desk가 든 적이 있는 탭. 지금 없으면 이 desk가 닫은 것이다 */
  const known = new Set<string>();
  /** 파일에서 본 탭. 바꾸지 않았는데 파일에 없으면 다른 desk가 닫은 것이다 */
  const inFile = new Set<string>();
  /** 읽으면서 고친 탭(옛 판의 변경). 저장하기 전까지 이 desk의 것이 이긴다 */
  const dirty = new Set<string>();
  /**
   * 마지막으로 읽거나 쓴 정상 파일의 탭. 켜 둔 사이 파일이 지워지거나 깨지면 이것을 파일의 것으로 본다:
   * 「파일이 없다」는 「다른 desk가 닫았다」가 아니다
   */
  let seen: FileTabs | undefined;
  let baseOrder: string[] = [];
  let baseLast: LastTab[] = [];

  const aside = () => setAsideBroken(file());
  /** 버리는 탭이 있으면 저장이 덮기 전에 원래 내용을 남긴다 */
  const keepCopy = () => {
    const path = file();
    copyFileSync(path, `${path}.broken`);
  };

  const changed = (tab: SavedTab) => dirty.has(tab.id) || base.get(tab.id) !== print(tab);

  const merge = (data: FileTabs | undefined, snapshot: TabsSnapshot): { tabs: SavedTab[]; lastTab: LastTab[] } => {
    const ours = new Map(snapshot.tabs.map((tab) => [tab.id, tab]));
    const closed = (id: string) => known.has(id) && !ours.has(id);
    const theirs = new Set((data?.tabs ?? []).map((tab) => tab.id));
    const result: SavedTab[] = [];
    for (const tab of data?.tabs ?? []) {
      if (closed(tab.id)) continue;
      const mine = ours.get(tab.id);
      result.push(mine && changed(mine) ? mine : tab);
    }
    for (const tab of snapshot.tabs) {
      if (theirs.has(tab.id) || (inFile.has(tab.id) && !changed(tab))) continue;
      result.push(tab);
    }
    // 차례는 이 desk가 바꿨을 때만 이 desk의 것이다
    const common = (order: readonly string[]) => order.filter((id) => ours.has(id) && base.has(id)).join(' ');
    if (common(baseOrder) !== common(snapshot.tabs.map((tab) => tab.id))) {
      const at = new Map(snapshot.tabs.map((tab, index) => [tab.id, index]));
      result.sort((a, b) => (at.get(a.id) ?? snapshot.tabs.length) - (at.get(b.id) ?? snapshot.tabs.length));
    }
    const mineFirst = [...snapshot.tabs.filter(changed).map((tab) => tab.id), snapshot.tab];
    const tabs = onePaneEach(result, mineFirst);
    const last = new Map((data?.lastTab ?? []).map((entry) => [entry.space, entry.tab]));
    const here = ours.get(snapshot.tab)?.space;
    for (const entry of snapshot.lastTab) {
      if (entry.space === here || baseLast.find((old) => old.space === entry.space)?.tab !== entry.tab) last.set(entry.space, entry.tab);
    }
    const alive = new Set(tabs.map((tab) => tab.id));
    return { tabs, lastTab: [...last].filter(([, tab]) => alive.has(tab)).map(([space, tab]) => ({ space, tab })) };
  };

  const track = (snapshot: TabsSnapshot) => {
    for (const tab of snapshot.tabs) {
      known.add(tab.id);
      base.set(tab.id, print(tab));
    }
    baseOrder = snapshot.tabs.map((tab) => tab.id);
    baseLast = snapshot.lastTab.map((entry) => ({ ...entry }));
  };

  return {
    load() {
      const layout = layoutFile.load();
      const read = readTabsFile(file());
      const notices: string[] = [];
      if (read.kind === 'newer') notices.push(`${TABS_FILE}: 새 판이 쓴 탭은 그대로 두었습니다`);
      if (read.kind === 'broken') {
        try {
          aside();
          notices.push(`${TABS_FILE}이 깨져 ${TABS_FILE}.broken으로 옮기고 칸 배치만으로 시작합니다`);
        } catch {
          notices.push(`${TABS_FILE}을 읽지 못해 칸 배치만으로 시작합니다`);
        }
      }
      if (read.kind === 'ok') {
        seen = read.data;
        if (read.lossy) {
          // 복사하지 못해도 desk는 켠다. 저장은 덮기 전에 다시 복사하고, 그때도 못 하면 던져 원래 파일을 남긴다
          try {
            keepCopy();
            notices.push(`${TABS_FILE}의 탭 일부를 읽지 못해 원래 파일을 ${TABS_FILE}.broken에 복사해 두었습니다`);
          } catch {
            notices.push(`${TABS_FILE}의 탭 일부를 읽지 못했고 ${TABS_FILE}.broken에 복사하지 못했습니다. 원래 파일을 덮지 않으려 탭을 저장하지 않습니다`);
          }
        }
      }
      const out = { ...(layout ? { layout } : {}), notices };
      if (read.kind !== 'ok' || read.data.tabs.length === 0) return out;
      const { data } = read;
      for (const tab of data.tabs) inFile.add(tab.id);
      let tabs = data.tabs;
      let selected = tabs.find((tab) => tab.id === data.mirror.tab)?.id ?? tabs[0]!.id;
      if (layout && !same(data.mirror.now, four(layout)) && !same(data.mirror.before, four(layout))) {
        // 옛 판이 바꿨다. 바로 고르는 배치의 탭이면 그 탭의 칸을 바꾸고, 직접 나눈 배치면 그 뒤에 새 탭으로 넣는다
        const at = tabs.findIndex((tab) => tab.id === selected);
        const target = tabs[at]!;
        const panes = { grid: PRESET_GRIDS[layout.layout], slots: layout.slots.slice(0, layout.layout), focus: layout.focus, zoom: layout.zoom };
        if (presetOf(target.grid)) tabs = tabs.map((tab) => (tab.id === target.id ? { ...tab, ...panes } : tab));
        else {
          selected = newTabId();
          tabs = [...tabs.slice(0, at + 1), { id: selected, space: target.space, ...panes }, ...tabs.slice(at + 1)];
        }
        dirty.add(selected);
        // 옛 판의 배치에 든 세션은 그 탭에만 둔다. 다른 탭에서 빠진 것도 저장한다
        const cleaned = onePaneEach(tabs, [selected]);
        for (const [index, tab] of cleaned.entries()) if (print(tab) !== print(tabs[index]!)) dirty.add(tab.id);
        tabs = cleaned;
      }
      return { ...out, tabs: { tabs, tab: selected, lastTab: data.lastTab } };
    },

    remember(snapshot) {
      track(snapshot);
    },

    save(snapshot) {
      let read = readTabsFile(file());
      if (read.kind === 'broken') {
        // 옮기지 못하면 던진다. 읽지 못한 파일을 덮지 않는다
        aside();
        read = { kind: 'none' };
      }
      if (read.kind === 'ok' && read.lossy) keepCopy();
      const marks = { sidebarHidden: snapshot.sidebarHidden, flagged: snapshot.flagged, unseenDone: snapshot.unseenDone };
      const mine = snapshot.tabs.find((tab) => tab.id === snapshot.tab) ?? snapshot.tabs[0]!;
      if (read.kind === 'newer') {
        layoutFile.save({ ...mirrorOf(mine), ...marks });
        return;
      }
      const merged = merge(read.kind === 'ok' ? read.data : seen, snapshot);
      const mirrored = mirrorOf(merged.tabs.find((tab) => tab.id === snapshot.tab) ?? mine);
      const current = layoutFile.load();
      const content: FileTabs & { version: number } = {
        version: VERSION,
        lastTab: merged.lastTab,
        tabs: merged.tabs,
        mirror: { tab: snapshot.tab, now: four(mirrored), before: current ? four(current) : null },
      };
      const path = file();
      mkdirSync(dirname(path), { recursive: true });
      writeDurableSync(path, `${JSON.stringify({ ...content, tabs: content.tabs.map((tab) => ({ ...tab, slots: tab.slots.map((id) => id ?? null) })) }, null, 2)}\n`, { mode: 0o600 });
      seen = content;
      for (const tab of merged.tabs) inFile.add(tab.id);
      dirty.clear();
      track(snapshot);
      layoutFile.save({ ...mirrored, ...marks });
    },
  };
}
