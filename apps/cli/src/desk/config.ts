/**
 * desk의 설정 파일(desk.json)과 배치 기억(desk-state.json, #874). 둘 다 `$XDG_CONFIG_HOME/jangseung`(없으면 `~/.config/jangseung`)에 둔다. 파일마다 새 자리가 있으면 새 자리, 없고 옛 자리(`…/b-studio`)가 있으면 옛 자리다.
 * 설정의 잘못된 값은 기본값으로 두고 무엇이 틀렸는지 돌려준다(desk가 아래 줄에 알린다). 배치는 깨졌으면 버린다
 */
import { pickDataPathIn } from '@jangseung/spec/data-dirs';
import { setAsideBroken, writeDurableSync } from '@jangseung/spec/durable-write';
import { mkdirSync, readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, isAbsolute, join } from 'node:path';
import type { PaneLayout } from './screen';
import type { GraphicsSetting } from './kitty';
import { THEMES, type ThemeName } from './theme';
import { parseFeatures, type FeatureChoices } from '../features';

/** 앞글쇠: 받는 글자와 화면에 보일 이름(늘 `Ctrl-x` 꼴이라 안내 글의 폭이 바뀌지 않는다) */
export interface DeskPrefix {
  key: string;
  label: string;
}

export type ColorSetting = 'auto' | 'truecolor' | '256';

export interface DeskConfig {
  prefix?: DeskPrefix;
  /** 앞글쇠를 누른 동안 macOS 입력 소스를 영문으로 바꿨다가 되돌린다(기본 끔, input-source.ts) */
  prefixAscii?: boolean;
  notify?: boolean;
  /** 작업이 끝났을 때의 벨·OS 알림(#922, 기본 켬). notify가 끄면 이것도 꺼진다 */
  notifyDone?: boolean;
  /** 권한·질문·입력 필요일 때의 벨·OS 알림(#922, 기본 켬) */
  notifyInput?: boolean;
  mouse?: boolean;
  /** 칸 안에서 끌거나 두 번 눌러 고른 글을 바로 클립보드에 넣는다(기본 켬) */
  copyOnSelect?: boolean;
  color?: ColorSetting;
  /** 색 팔레트(#887): dark(기본)·light */
  theme?: ThemeName;
  /** 카드 그림을 고르는 법(#902): random(기본, 이름 붙인 그림이 없으면 그림 폴더에서 세션마다 무작위)·named(이름 붙인 그림만)·off(기본 그림만) */
  sprites?: SpriteSetting;
  /** 움짤을 움직일지(기본 켬) */
  animate?: boolean;
  /** 그림을 그리는 법: auto(기본, Ghostty·kitty면 Kitty 그래픽)·kitty·blocks(반칸 블록) */
  graphics?: GraphicsSetting;
  /** 하루 한 번 새 판을 확인해 알린다. false면 끈다. 없으면 설치본에서만 켠다(저장소 체크아웃은 끔) */
  updateCheck?: boolean;
  /** 기능 탭에서 켜고 끈 것(ADR-383). 적지 않은 기능은 기본값이다 */
  features?: FeatureChoices;
}

export type SpriteSetting = 'random' | 'named' | 'off';

/** 되살릴 배치. slots는 칸 자리마다의 세션 id다 */
export interface DeskLayout {
  layout: PaneLayout;
  slots: Array<string | undefined>;
  focus: number;
  zoom: boolean;
  sidebarHidden: boolean;
  /** 알린 뒤 아직 보지 않은 세션(#922). 없으면 없다 */
  flagged?: string[];
  /** 끝났지만 아직 보지 않은 세션(#922) */
  unseenDone?: string[];
}

const CONFIG_FILE = 'desk.json';
const LAYOUT_FILE = 'desk-state.json';
const SLOT_COUNT = 4;
/** 터미널이 다른 키와 같은 글자로 보내는 Ctrl 글쇠: c(끊기), h(지우기), i(Tab), j(줄바꿈), m(Enter) */
const RESERVED = new Set(['c', 'h', 'i', 'j', 'm']);
const COLORS: readonly ColorSetting[] = ['auto', 'truecolor', '256'];
const SPRITE_SETTINGS: readonly SpriteSetting[] = ['random', 'named', 'off'];
const GRAPHICS: readonly GraphicsSetting[] = ['auto', 'kitty', 'blocks'];

export function deskConfigDir(env: NodeJS.ProcessEnv = process.env): string {
  const xdg = env.XDG_CONFIG_HOME;
  // XDG 명세는 상대 경로를 무시하라고 한다
  const base = xdg && isAbsolute(xdg) ? xdg : join(env.HOME || homedir(), '.config');
  // 이름 바꾸기 7단계: 새 폴더 이름. 파일마다 옛 폴더(`b-studio`)에 있는지 따로 보고 고른다(`pickDataPathIn`)
  return join(base, 'jangseung');
}

/** "C-a", "Ctrl-a", "ctrl+A" 꼴의 앞글쇠. 받지 않는 글쇠면 undefined */
export function parsePrefix(text: string): DeskPrefix | undefined {
  const match = /^(?:c|ctrl)[-+]([a-z])$/i.exec(text.trim());
  if (!match) return undefined;
  const letter = match[1]!.toLowerCase();
  if (RESERVED.has(letter)) return undefined;
  return { key: String.fromCharCode(letter.charCodeAt(0) - 96), label: `Ctrl-${letter}` };
}

/** desk.json의 값. 없으면 values가 비고 missing이다. 읽지 못했으면 problem에 까닭이 있다 */
function readConfigFile(dir: string): { values: Record<string, unknown>; missing?: boolean; problem?: string } {
  let raw: string;
  try {
    raw = readFileSync(pickDataPathIn(dir, CONFIG_FILE), 'utf8');
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    return code === 'ENOENT' ? { values: {}, missing: true } : { values: {}, problem: `${CONFIG_FILE}을 열지 못해 기본 설정을 씁니다(${code ?? '모르는 오류'})` };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { values: {}, problem: `${CONFIG_FILE}을 JSON으로 읽지 못해 기본 설정을 씁니다` };
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return { values: {}, problem: `${CONFIG_FILE}은 객체여야 해서 기본 설정을 씁니다` };
  return { values: parsed as Record<string, unknown> };
}

/** 기능 탭에서 켜고 끈 값과 알릴 것(ADR-383). 파일이 없거나 깨졌으면 고른 것이 없고, 그 까닭이 notes에 있다 */
export function loadFeatures(dir: string): { chosen: FeatureChoices; notes: string[]; missing: boolean } {
  const { values, missing, problem } = readConfigFile(dir);
  const { chosen, notes } = parseFeatures(values.features);
  return { chosen, notes: problem ? [problem] : notes, missing: missing === true };
}

export function loadDeskConfig(dir: string): { config: DeskConfig; warnings: string[] } {
  const { values, problem } = readConfigFile(dir);
  if (problem) return { config: {}, warnings: [problem] };
  const config: DeskConfig = {};
  const warnings: string[] = [];
  const features = parseFeatures(values.features);
  if (Object.keys(features.chosen).length > 0) config.features = features.chosen;
  warnings.push(...features.notes);
  if (values.prefix !== undefined) {
    const prefix = typeof values.prefix === 'string' ? parsePrefix(values.prefix) : undefined;
    if (prefix) config.prefix = prefix;
    else warnings.push(`prefix는 "C-a" 꼴이어야 합니다(Ctrl-c·h·i·j·m은 쓸 수 없음). Ctrl-b를 씁니다`);
  }
  for (const key of ['notify', 'notifyDone', 'notifyInput', 'mouse', 'copyOnSelect', 'animate', 'updateCheck'] as const) {
    if (values[key] === undefined) continue;
    if (typeof values[key] === 'boolean') config[key] = values[key];
    else warnings.push(key === 'updateCheck' ? 'updateCheck는 true나 false여야 합니다. 설치본에서만 확인하는 기본값을 씁니다' : `${key}는 true나 false여야 합니다. 기본값(켬)을 씁니다`);
  }
  if (values.prefixAscii !== undefined) {
    if (typeof values.prefixAscii === 'boolean') config.prefixAscii = values.prefixAscii;
    else warnings.push('prefixAscii는 true나 false여야 합니다. 기본값(끔)을 씁니다');
  }
  if (values.sprites !== undefined) {
    if (SPRITE_SETTINGS.includes(values.sprites as SpriteSetting)) config.sprites = values.sprites as SpriteSetting;
    else warnings.push(`sprites는 "random", "named", "off" 중 하나여야 합니다. random을 씁니다`);
  }
  if (values.graphics !== undefined) {
    if (GRAPHICS.includes(values.graphics as GraphicsSetting)) config.graphics = values.graphics as GraphicsSetting;
    else warnings.push(`graphics는 "auto", "kitty", "blocks" 중 하나여야 합니다. auto를 씁니다`);
  }
  if (values.color !== undefined) {
    if (COLORS.includes(values.color as ColorSetting)) config.color = values.color as ColorSetting;
    else warnings.push(`color는 "auto", "truecolor", "256" 중 하나여야 합니다. auto를 씁니다`);
  }
  if (values.theme !== undefined) {
    if (THEMES.includes(values.theme as ThemeName)) config.theme = values.theme as ThemeName;
    else warnings.push(`theme은 ${THEMES.map((name) => `"${name}"`).join(', ')} 중 하나여야 합니다. dark를 씁니다`);
  }
  return { config, warnings };
}

/**
 * 설정 화면(#890)에서 바꾼 값을 desk.json에 쓴다. 받은 값만 바꾸고 파일에 있던 다른 값(모르는 키 포함)은 그대로 둔다.
 * 파일이 없으면 받은 값으로 새로 쓴다. 읽지 못하거나 JSON 객체가 아니면 그 파일을 `desk.json.broken`으로 옮기고 새로 쓴다(손으로 적은 값을 되찾을 수 있게). 실패하면 던진다
 */
export function saveDeskConfig(dir: string, patch: DeskConfig): void {
  const { values, problem } = readConfigFile(dir);
  const next: Record<string, unknown> = { ...values };
  for (const [key, value] of Object.entries(patch) as Array<[keyof DeskConfig, DeskConfig[keyof DeskConfig]]>) {
    if (value === undefined) continue;
    // 기능은 바꾼 것만 고치고 파일에 있던 나머지는 남긴다
    if (key === 'features') next[key] = { ...(next[key] && typeof next[key] === 'object' && !Array.isArray(next[key]) ? next[key] : {}), ...(value as FeatureChoices) };
    // 앞글쇠는 사람이 읽고 고치는 꼴(Ctrl-a)로 남긴다. 읽을 때 parsePrefix가 받는다
    else next[key] = key === 'prefix' ? (value as DeskPrefix).label : value;
  }
  const file = pickDataPathIn(dir, CONFIG_FILE);
  mkdirSync(dirname(file), { recursive: true });
  if (problem) setAsideBroken(file);
  writeDurableSync(file, `${JSON.stringify(next, null, 2)}\n`);
}

/** 밖 터미널이 24비트 색을 그리는가. 설정이 앞서고, auto면 COLORTERM을 본다(truecolor·24bit가 아니면 256색으로 낮춘다) */
export function colorDepth(env: NodeJS.ProcessEnv, setting: ColorSetting = 'auto'): 'truecolor' | '256' {
  if (setting !== 'auto') return setting;
  const colorterm = (env.COLORTERM ?? '').toLowerCase();
  return colorterm === 'truecolor' || colorterm === '24bit' ? 'truecolor' : '256';
}

export function loadDeskLayout(dir: string): DeskLayout | undefined {
  let parsed: unknown;
  try {
    parsed = JSON.parse(readFileSync(pickDataPathIn(dir, LAYOUT_FILE), 'utf8'));
  } catch {
    return undefined;
  }
  if (!parsed || typeof parsed !== 'object') return undefined;
  const values = parsed as Record<string, unknown>;
  const layout: PaneLayout = values.layout === 2 || values.layout === 4 ? values.layout : 1;
  const saved = Array.isArray(values.slots) ? values.slots : [];
  const slots = Array.from({ length: SLOT_COUNT }, (_, slot) => {
    const id = saved[slot];
    return typeof id === 'string' && id && slot < layout ? id : undefined;
  });
  const focus = typeof values.focus === 'number' && Number.isInteger(values.focus) && values.focus >= 0 && values.focus < layout ? values.focus : 0;
  const ids = (value: unknown): string[] | undefined => (Array.isArray(value) ? value.filter((id): id is string => typeof id === 'string' && id !== '') : undefined);
  const flagged = ids(values.flagged);
  const unseenDone = ids(values.unseenDone);
  return { layout, slots, focus, zoom: values.zoom === true, sidebarHidden: values.sidebarHidden === true, ...(flagged ? { flagged } : {}), ...(unseenDone ? { unseenDone } : {}) };
}

/** 배치를 쓴다. 실패하면 던진다 */
export function saveDeskLayout(dir: string, layout: DeskLayout): void {
  const file = pickDataPathIn(dir, LAYOUT_FILE);
  mkdirSync(dirname(file), { recursive: true });
  writeDurableSync(file, `${JSON.stringify({ ...layout, slots: layout.slots.map((id) => id ?? null) }, null, 2)}\n`);
}
