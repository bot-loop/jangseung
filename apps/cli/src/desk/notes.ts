/**
 * desk에서 쓰다가 본 문제를 남기는 메모(#1982). 앞글쇠 다음 b로 한 줄을 적으면 그때의 화면 글과 상태를 이 컴퓨터에 파일로 남긴다.
 * 여기에는 가림, 화면 글 만들기, 저장소, 이슈에 붙일 글이 있다. 어디로도 보내거나 올리지 않는다.
 *
 * 가림은 자르기 전에 한다. 화면 줄은 그리면서 이미 폭에 맞춰 잘리므로, 그린 줄을 가리지 않고
 * 상태의 글과 칸의 이어진 글을 먼저 가린 뒤 다시 그린다. 마지막에 그린 화면 전체를 한 번 더 가린다.
 */
import { redactCredentials } from '@jangseung/agent';
import { MIN_SECRET_LENGTH, parseDotenv, Redactor, stripAnsi } from '@jangseung/sandbox';
import { redactCredentialShapes, redactCutShapes, redactPrivateKeys } from '@jangseung/sandbox/credential-shapes';
import { pickDataPathIn } from '@jangseung/spec/data-dirs';
import { writeDurableSync } from '@jangseung/spec/durable-write';
import { readEnv } from '@jangseung/spec/env';
import { randomBytes } from 'node:crypto';
import { chmodSync, closeSync, constants, existsSync, fstatSync, lstatSync, mkdirSync, openSync, readdirSync, readFileSync, realpathSync } from 'node:fs';
import { homedir, hostname, userInfo } from 'node:os';
import path, { isAbsolute, resolve } from 'node:path';
import type { DeskState } from './keys';
import { renderScreen, type PaneView } from './render';
import { charWidth } from './screen';
import { agentStatus, deskSessions, gateStatus } from './sidebar';
import { hasSplitSecret } from './wrapped';

export const NOTES_DIR = 'desk-notes';
/** 메모 파일 하나의 상한. 읽기 전에 크기로 본다 */
export const MAX_NOTE_BYTES = 1024 * 1024;
/** 목록에 보이는 메모 수(새것부터) */
export const MAX_LISTED_NOTES = 200;
/** 아래 상한들은 모두 가린 뒤에 자른다 */
const MAX_TEXT_CHARS = 2_000;
const MAX_FIELD_CHARS = 500;
const MAX_SCREEN_LINES = 500;
const MAX_LINE_CHARS = 1_000;
const NOTE_ID = /^\d{8}-\d{6}-[0-9a-f]{6}$/;
const WITHHELD = '[가리지 못해 남기지 않았습니다]';

export interface DeskNoteSession {
  id: string;
  title: string;
  project: string;
  /** 세션의 상태 값과 화면에 보이던 상태 글 */
  state: string;
  status: string;
  backend?: string;
  reason?: string;
  gate?: { state?: string; checkpoints?: number; label: string };
}

export interface DeskNote {
  version: 1;
  id: string;
  createdAt: string;
  text: string;
  /** jangseung 판 */
  jangseung: string;
  terminal: { cols: number; rows: number };
  /** 보던 화면 종류 */
  screen: string;
  session?: DeskNoteSession;
  screenText: string[];
}

export type NewDeskNote = Omit<DeskNote, 'id'>;

export interface DeskNoteStore {
  /** 남긴 메모의 id를 돌려준다. 실패하면 던진다 */
  save(note: NewDeskNote): string;
}

// ── 가림 ──

/**
 * 가리지 못하면 undefined다. 부른 쪽은 그 글을 남기지 않는다.
 * rows를 주면 끝의 rows줄만 남길 글(칸 글)이다: 그 줄에 닿지 않는 나뉜 값 때문에는 버리지 않는다
 */
export type NoteRedact = (text: string, rows?: number) => string | undefined;

/** 값이 비밀이라고 이름이 말하는 환경 변수. 경로를 담는 이름은 뺀다 */
const SECRET_ENV_NAME = /password|passwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credential|auth|^(?:JANGSEUNG|B_STUDIO)_SECRET_/i;
const PATH_ENV_NAME = /(?:^|_)(?:PWD|SOCK|PATH|FILE|DIR|HOME)$/i;
const escapeRegExp = (text: string): string => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/**
 * 여러 줄짜리 아는 값을 가린다. 값끼리 겹칠 수 있어(앞부분이 같거나 끝이 맞물림) 원문에서 모든 자리를 먼저 찾아 합친 뒤 바꾼다.
 * 줄바꿈 수는 지킨다
 */
function redactMultiline(text: string, values: ReadonlyArray<readonly [string, string]>): string {
  const found: Array<{ from: number; to: number; name: string }> = [];
  for (const [name, value] of values) {
    for (let at = text.indexOf(value); at >= 0; at = text.indexOf(value, at + 1)) found.push({ from: at, to: at + value.length, name });
  }
  found.sort((a, b) => a.from - b.from || b.to - a.to);
  const merged: typeof found = [];
  for (const range of found) {
    const last = merged.at(-1);
    if (last && range.from < last.to) last.to = Math.max(last.to, range.to);
    else merged.push({ ...range });
  }
  let out = '';
  let end = 0;
  for (const { from, to, name } of merged) {
    out += `${text.slice(end, from)}[${name} 가림]${text.slice(from, to).replace(/[^\n]/g, '')}`;
    end = to;
  }
  return out + text.slice(end);
}

function homeRedactor(env: NodeJS.ProcessEnv): (text: string) => string {
  const homes = new Set<string>();
  const home = env.HOME || homedir();
  homes.add(home);
  try {
    homes.add(realpathSync(home));
  } catch {
    // 없는 폴더면 글자 그대로만 가린다
  }
  const usable = [...homes].filter((entry) => path.isAbsolute(entry) && entry.length > 1).sort((a, b) => b.length - a.length);
  // macOS 파일 시스템은 대소문자를 구분하지 않으므로 넓게 맞춘다(가림은 넓게 맞춰도 더 가릴 뿐이다)
  const exact = usable.map((entry) => new RegExp(`${escapeRegExp(entry)}(?![A-Za-z0-9_-])`, 'gi'));
  // CLI의 기록 폴더 이름처럼 구분자를 -로 바꾼 꼴
  const dashed = usable.map((entry) => new RegExp(escapeRegExp(entry.replace(/[^A-Za-z0-9]/g, '-')), 'gi'));
  return (text) => {
    let result = text;
    for (const pattern of exact) result = result.replace(pattern, '~');
    for (const pattern of dashed) result = result.replace(pattern, '-~');
    // 남의 홈과, 잘려서 끝까지 남지 않은 홈 경로
    return result.replace(/(?<![A-Za-z0-9.])\/(?:Users|home)\/[^/\s'"`:;,()<>[\]{}|…│]+/gi, '~');
  };
}

/** 시크릿 파일 크기 상한. 읽기 전에 본다 */
const MAX_SECRETS_BYTES = 1024 * 1024;

/** 시크릿 파일이 설정돼 있는데 읽지 못했다. 불완전한 가림으로는 아무것도 저장하지 않는다 */
export class SecretsFileError extends Error {
  constructor() {
    super('JANGSEUNG_SECRETS_FILE을 읽지 못해 가릴 값을 알 수 없습니다');
  }
}

function readSecretsFile(file: string): Record<string, string> {
  // 서버(resolveSecrets)처럼 링크를 따라간다. 막는 열기를 해 두지 않으면 FIFO에서 멈춘다
  const fd = openSync(file, constants.O_RDONLY | constants.O_NONBLOCK);
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || stat.size > MAX_SECRETS_BYTES) throw new SecretsFileError();
    return parseDotenv(readFileSync(fd, 'utf8'));
  } finally {
    closeSync(fd);
  }
}

/**
 * 서버가 시크릿 파일에서 읽는 값. 상대 경로는 서버 프로세스의 작업 폴더 기준이다:
 * `jangseung launch`는 jangseung 폴더, studio 패키지를 직접 띄우면 apps/studio다. 있는 것은 모두 읽는다
 */
function secretsFileValues(env: NodeJS.ProcessEnv, appRoot = process.cwd()): Array<[string, string]> {
  const file = readEnv(env, 'JANGSEUNG_SECRETS_FILE');
  if (!file) return [];
  const candidates = isAbsolute(file) ? [file] : [resolve(appRoot, file), resolve(appRoot, 'apps', 'studio', file)];
  const found = candidates.filter((candidate) => existsSync(candidate));
  if (!found.length) throw new SecretsFileError();
  try {
    return found.flatMap((candidate) => Object.entries(readSecretsFile(candidate)).filter(([, value]) => value.length >= MIN_SECRET_LENGTH));
  } catch {
    throw new SecretsFileError();
  }
}

function realHome(home: string | undefined): string {
  try {
    return home ? realpathSync(home) : '';
  } catch {
    return home ?? '';
  }
}

/** 셸 프롬프트에 보이는 컴퓨터 이름과 `사용자@`. 이슈에 붙는 글이라 함께 가린다 */
function machineRedactor(): (text: string) => string {
  const full = hostname();
  const hosts = [full, full.split('.')[0]!].filter((name) => name.length >= 4).map((name) => new RegExp(escapeRegExp(name), 'gi'));
  let user = '';
  try {
    user = userInfo().username;
  } catch {
    // 알 수 없으면 컴퓨터 이름만 가린다
  }
  const at = user ? new RegExp(`(?<![A-Za-z0-9_.-])${escapeRegExp(user)}@`, 'gi') : undefined;
  return (text) => hosts.reduce((result, pattern) => result.replace(pattern, '[컴퓨터]'), at ? text.replace(at, '[사용자]@') : text);
}

export function createNoteRedactor(env: NodeJS.ProcessEnv, options: { appRoot?: string } = {}): NoteRedact {
  const known = Object.entries(env).filter(
    ([name, value]) => value !== undefined && value.length >= MIN_SECRET_LENGTH && SECRET_ENV_NAME.test(name) && !PATH_ENV_NAME.test(name),
  ) as Array<[string, string]>;
  known.push(...secretsFileValues(env, options.appRoot));
  const values = new Redactor(known);
  const home = homeRedactor(env);
  const machine = machineRedactor();
  const bare = (value: string) => value.replace(/\s+/g, '');
  const homes = [...new Set([env.HOME ?? '', realHome(env.HOME)])].filter((value) => value.length >= MIN_SECRET_LENGTH);
  // 온전히 보이면 줄 단위 가림이 처리하므로, 나뉜 것을 찾을 때만 쓴다
  const split = new Redactor(
    [...known, ...homes.map((value): [string, string] => ['HOME', value])]
      .map(([name, value]): [string, string] => [name, bare(value)])
      .filter(([, value]) => value.length >= MIN_SECRET_LENGTH),
  );

  const plain = (text: string) => stripAnsi(text).replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, '');
  // 아는 값의 원문·URI·base64 가운데 가장 긴 꼴(URI는 바이트의 세 배)보다 넉넉하게 잡는다
  const reach = 3 * Math.max(0, ...[...known.map(([, value]) => value), ...homes].map((value) => Buffer.byteLength(value)));
  const multiline = known.filter(([, value]) => value.includes('\n'));
  const redact = ((text: string, rows?: number) => {
    try {
      const original = plain(text);
      // 여러 줄을 줄이는 가림(여러 줄짜리 아는 값, 개인 키)은 줄 수를 지키며 먼저 한다. 그래야 남길 줄의 자리가 가린 글에서도 같다
      const lined = redactPrivateKeys(redactMultiline(original, multiline));
      const total = lined.split('\n').length;
      const visibleFrom = rows === undefined ? 0 : Math.max(0, total - rows);
      const unmasked = homes.reduce((value, dir) => value.split(dir).join('~'), values.redact(lined));
      if (hasSplitSecret(original, unmasked, split, reach, visibleFrom)) return undefined;
      let result = redactCredentials(values.redact(lined));
      result = redactCutShapes(redactCredentialShapes(result));
      result = machine(home(result));
      // 짝 없는 키 표시는 남길 부분에서만 본다
      return /PRIVATE KEY-----/.test(result.split('\n').slice(-(total - visibleFrom)).join('\n')) ? undefined : result;
    } catch {
      return undefined;
    }
  }) satisfies NoteRedact;
  return redact;
}

// ── 화면 글 ──

/** 칸 하나의 가리기 전 내용. text는 지난 줄부터 지금 화면 끝까지의 이어진 줄이다 */
export interface PaneCapture {
  text?: string[];
  cols: number;
  rows: number;
  title?: string;
  note?: string;
}

/** 그림·색·키 값은 글이 아니다(앞글쇠는 제어 글자라 가림이 지우면 뜻이 바뀐다) */
const NOT_TEXT = new Set(['theme', 'sprites', 'kitty', 'prefixKey', 'pending']);

/** 상태 안의 모든 글을 가린 사본. 키 블록의 일부만 든 글이 있으면 withheld를 켠다 */
function redactDeep(value: unknown, redact: NoteRedact, found: { withheld: boolean }): unknown {
  if (typeof value === 'string') {
    // 시작 표시만 있고 끝이 다른 글(다음 줄)에 있으면 본문을 가릴 수 없다
    const partial = value.includes('PRIVATE KEY-----') && !/-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*-----END [A-Z ]*PRIVATE KEY-----/.test(value);
    const result = redact(value);
    // 나뉜 값이 의심되는 글은 그 글만 버린다. 키 블록은 본문이 어느 글에 있는지 몰라 화면을 통째로 버린다
    if (partial) found.withheld = true;
    return result ?? WITHHELD;
  }
  if (Array.isArray(value)) return value.map((entry) => redactDeep(entry, redact, found));
  if (value instanceof Map) return new Map([...value].map(([key, entry]) => [key, redactDeep(entry, redact, found)]));
  if (value === null || typeof value !== 'object' || (Object.getPrototypeOf(value) !== Object.prototype && Object.getPrototypeOf(value) !== null)) return value;
  return Object.fromEntries(Object.entries(value).map(([key, entry]) => [key, NOT_TEXT.has(key) ? entry : redactDeep(entry, redact, found)]));
}

/** 가린 글을 칸 폭에 맞춰 다시 나눈다 */
function wrapCells(line: string, cols: number): string[] {
  const rows: string[] = [];
  let row = '';
  let width = 0;
  for (const char of line) {
    const size = charWidth(char.codePointAt(0)!);
    if (width + size > cols && row) {
      rows.push(row);
      row = '';
      width = 0;
    }
    row += char;
    width += size;
  }
  rows.push(row);
  return rows;
}

function paneView(pane: PaneCapture, redact: NoteRedact): PaneView {
  let lines: string[] = [];
  if (pane.text) {
    const text = redact(pane.text.join('\n'), pane.rows);
    lines = (text === undefined ? [WITHHELD] : text.split('\n')).flatMap((line) => wrapCells(line, Math.max(1, pane.cols))).slice(-pane.rows);
  }
  const clean = (value: string) => redact(value) ?? WITHHELD;
  return { lines, ...(pane.title ? { title: clean(pane.title) } : {}), ...(pane.note ? { note: clean(pane.note) } : {}) };
}

/** 지금 화면을 가린 내용으로 다시 그린 글. 메모 입력 줄과 앞글쇠 안내는 없다. report.dropped는 버린 글이 있는지다 */
export function captureScreenText(state: DeskState, size: { cols: number; rows: number }, panes: readonly PaneCapture[], redact: NoteRedact, report: { dropped?: 'all' | 'some' } = {}): string[] {
  const all = (): string[] => {
    report.dropped = 'all';
    return [WITHHELD];
  };
  const found = { withheld: false };
  const clean = redactDeep({ ...state, note: undefined, prefix: false, browsing: false, kitty: undefined }, redact, found) as DeskState;
  if (found.withheld) return all();
  const views = panes.map((pane) => paneView(pane, redact));
  const frame = renderScreen(clean, size, views);
  const text = redact(frame.lines.map((line) => stripAnsi(line).trimEnd()).join('\n'));
  if (text === undefined) return all();
  // 좁은 화면에서는 표시가 잘리므로 칸 내용도 본다
  if (text.includes('[가리지') || views.some((view) => view.lines.join('').includes('[가리지'))) report.dropped = 'some';
  return text.split('\n').slice(0, MAX_SCREEN_LINES).map((line) => line.slice(0, MAX_LINE_CHARS));
}

/** 가린 뒤에 자른다 */
export function cleanField(redact: NoteRedact, value: string, max = MAX_FIELD_CHARS): string {
  return (redact(value) ?? WITHHELD).slice(0, max);
}

export function cleanNoteText(redact: NoteRedact, value: string): string {
  return cleanField(redact, value, MAX_TEXT_CHARS);
}

/** 보던 화면 종류. 겹친 화면은 위에 그려지는 것이 이긴다(renderScreen과 같은 차례) */
export function screenKind(state: DeskState): string {
  if (state.records) return '기록';
  if (state.detail) return '세션 자세히';
  if (state.help) return '도움말';
  if (state.settings) return '설정';
  if (state.changes) return '지금 변경';
  if (state.folder) return '폴더 열기';
  if (state.runtime) return '실행 화면';
  if (state.fleets) return '여러 AI 비교';
  if (state.requirements) return '요구사항·문서';
  if (state.prompt) return '새 요청';
  if (state.rename) return '이름 바꾸기';
  if (state.tabName) return '탭 이름';
  if (state.confirm) return '확인 창';
  if (state.inside) return state.inside.depth === 2 ? '활동 기록' : '에이전트 안';
  if (state.tree) return '에이전트 나무';
  if (state.switcher) return '빠른 전환';
  if (state.plans) return '작업 나누기';
  if (state.view === 'space') return '카드 화면';
  if (state.view === 'usage') return '사용량';
  return `${state.copy ? '복사 모드 · ' : ''}칸 화면(${state.zoom ? '크게 보기' : `${state.layout}칸`})`;
}

/** 고른 세션: 칸 화면이면 고른 칸의 세션, 아니면(셸·빈 칸 포함) 사이드바에서 고른 세션. 덮는 화면이 세션을 들고 있으면 그것 */
export function noteSession(state: DeskState, redact: NoteRedact): DeskNoteSession | undefined {
  const sessions = deskSessions(state.items);
  const covering = state.detail?.id ?? state.requirements?.sessionId ?? state.runtime?.id ?? state.changes?.id ?? state.inside?.id;
  const focused = state.view === undefined && state.focus < state.layout ? state.slots[state.focus] : undefined;
  const item = sessions.find((entry) => entry.id === covering) ?? sessions.find((entry) => entry.id === focused) ?? sessions[state.selected];
  if (!item) return undefined;
  const gate = gateStatus(item);
  return {
    id: cleanField(redact, item.id),
    title: cleanField(redact, item.title),
    project: cleanField(redact, item.projectName),
    state: item.state,
    status: agentStatus(item).label,
    ...(item.backend ? { backend: cleanField(redact, item.backend) } : {}),
    ...(item.reason ? { reason: cleanField(redact, item.reason) } : {}),
    ...(gate || item.gate ? { gate: { ...(item.gate ? { state: item.gate.state, checkpoints: item.gate.checkpoints } : {}), label: gate?.label ?? '판정 없음' } } : {}),
  };
}

// ── 저장 ──

const owned = (uid: number): boolean => process.getuid === undefined || process.getuid() === uid;

export function notesDir(configDir: string): string {
  return pickDataPathIn(configDir, NOTES_DIR);
}

/** 폴더를 만들고 본인만 읽게 한다. 링크·남의 폴더면 던진다 */
function ensureDir(dir: string): void {
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const stat = lstatSync(dir);
  if (!stat.isDirectory() || !owned(stat.uid)) throw new Error('메모 폴더가 링크이거나 주인이 다릅니다');
  chmodSync(dir, 0o700);
}

function newId(at: Date): string {
  const two = (value: number) => String(value).padStart(2, '0');
  return `${at.getFullYear()}${two(at.getMonth() + 1)}${two(at.getDate())}-${two(at.getHours())}${two(at.getMinutes())}${two(at.getSeconds())}-${randomBytes(3).toString('hex')}`;
}

export function createNoteStore(configDir: string): DeskNoteStore {
  return {
    save(note) {
      const dir = notesDir(configDir);
      ensureDir(dir);
      const id = newId(new Date(note.createdAt));
      const body = `${JSON.stringify({ ...note, id }, null, 2)}\n`;
      if (Buffer.byteLength(body) > MAX_NOTE_BYTES) throw new Error('메모가 너무 큽니다');
      writeDurableSync(path.join(dir, `${id}.json`), body, { mode: 0o600 });
      return id;
    },
  };
}

function isNote(value: unknown): value is DeskNote {
  if (!value || typeof value !== 'object') return false;
  const note = value as Record<string, unknown>;
  const terminal = note.terminal as Record<string, unknown> | undefined;
  const session = note.session as Record<string, unknown> | undefined;
  return (
    note.version === 1 &&
    ['id', 'createdAt', 'text', 'jangseung', 'screen'].every((key) => typeof note[key] === 'string') &&
    typeof terminal?.cols === 'number' &&
    typeof terminal.rows === 'number' &&
    Array.isArray(note.screenText) &&
    note.screenText.every((line) => typeof line === 'string') &&
    (session === undefined || (typeof session === 'object' && session !== null && ['id', 'title', 'project', 'state', 'status'].every((key) => typeof session[key] === 'string')))
  );
}

/** 메모 하나를 읽는다. 없으면 undefined, 믿지 못할 파일이면 까닭을 담아 던진다 */
export function readNote(configDir: string, id: string): DeskNote | undefined {
  if (!NOTE_ID.test(id)) return undefined;
  const dir = notesDir(configDir);
  let fd: number;
  try {
    if (!lstatSync(dir).isDirectory()) throw new Error('메모 폴더가 폴더가 아닙니다(링크는 허용하지 않습니다)');
    fd = openSync(path.join(dir, `${id}.json`), constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return undefined;
    throw error;
  }
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile()) throw new Error('일반 파일이 아닙니다');
    if (!owned(stat.uid)) throw new Error('주인이 이 사용자가 아닙니다');
    if ((stat.mode & 0o077) !== 0) throw new Error('권한이 600이 아닙니다');
    if (stat.size > MAX_NOTE_BYTES) throw new Error('너무 큽니다');
    const note: unknown = JSON.parse(readFileSync(fd, 'utf8'));
    if (!isNote(note) || note.id !== id) throw new Error('꼴이 맞지 않습니다');
    return note;
  } finally {
    closeSync(fd);
  }
}

/** 새것부터. unreadable은 읽지 못한 파일 수, older는 상한 밖이라 보이지 않는 수 */
export function listNotes(configDir: string): { notes: DeskNote[]; unreadable: number; older: number } {
  let names: string[];
  try {
    names = readdirSync(notesDir(configDir));
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return { notes: [], unreadable: 0, older: 0 };
    throw error;
  }
  const ids = names.flatMap((name) => (name.endsWith('.json') && NOTE_ID.test(name.slice(0, -5)) ? [name.slice(0, -5)] : [])).sort().reverse();
  const notes: DeskNote[] = [];
  let unreadable = 0;
  for (const id of ids.slice(0, MAX_LISTED_NOTES)) {
    try {
      const note = readNote(configDir, id);
      if (note) notes.push(note);
    } catch {
      unreadable += 1;
    }
  }
  return { notes, unreadable, older: Math.max(0, ids.length - MAX_LISTED_NOTES) };
}

// ── 보여 주기 ──

/** 터미널에 찍을 글: 제어 문자를 뺀다 */
const printable = (text: string): string => stripAnsi(text).replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ');

function localTime(iso: string): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return printable(iso);
  const two = (value: number) => String(value).padStart(2, '0');
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} ${two(at.getHours())}:${two(at.getMinutes())}`;
}

export function noteLine(note: DeskNote): string {
  const text = printable(note.text);
  return `${note.id}  ${localTime(note.createdAt)}  ${printable(note.screen)}  ${text.length > 60 ? `${text.slice(0, 59)}…` : text}`;
}

/** 시간대를 붙인 현지 시각 */
function zonedTime(iso: string): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return printable(iso);
  const offset = -at.getTimezoneOffset();
  const two = (value: number) => String(Math.floor(value)).padStart(2, '0');
  return `${localTime(iso)} ${offset < 0 ? '-' : '+'}${two(Math.abs(offset) / 60)}:${two(Math.abs(offset) % 60)}`;
}

/** 이슈에 붙일 글(마크다운). 세션 제목처럼 남이 지은 글은 코드로 감싸 @이름 알림과 서식이 일어나지 않게 한다 */
export function noteIssueText(note: DeskNote): string {
  const code = (text: string) => `\`${printable(text).replaceAll('`', "'")}\``;
  const session = note.session;
  const screen = note.screenText.map((line) => printable(line).trimEnd());
  const ticks = Math.max(3, ...screen.flatMap((line) => (line.match(/`+/g) ?? []).map((run) => run.length + 1)));
  const fence = '`'.repeat(ticks);
  return [
    '### 본 것',
    '',
    printable(note.text),
    '',
    '### 그때의 상태',
    '',
    `- 시각: ${code(zonedTime(note.createdAt))}`,
    `- jangseung 판: ${code(note.jangseung)}`,
    `- 터미널 크기: ${code(`${note.terminal.cols}x${note.terminal.rows}`)}`,
    `- 화면: ${code(note.screen)}`,
    ...(session
      ? [
          `- 세션: ${code(session.title)} (프로젝트 ${code(session.project)}${session.backend ? `, AI ${code(session.backend)}` : ''})`,
          `- 세션 상태: ${code(`${session.status} (${session.state})`)}`,
          `- 게이트: ${session.gate ? code(`${session.gate.label}${session.gate.checkpoints === undefined ? '' : ` · 체크포인트 ${session.gate.checkpoints}개`}`) : '기록 없음'}`,
          ...(session.reason ? [`- 까닭: ${code(session.reason)}`] : []),
        ]
      : ['- 세션: 고른 세션 없음']),
    '',
    '### 화면 글',
    '',
    `${fence}text`,
    ...screen,
    fence,
  ].join('\n');
}
