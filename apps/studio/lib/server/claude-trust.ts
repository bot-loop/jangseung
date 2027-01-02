/**
 * b-studio가 만든 세션 폴더를 claude의 폴더 신뢰에 적고 지운다(ADR-222).
 *
 * claude는 새 폴더(특히 Git 저장소)마다 "이 폴더를 믿습니까" 창을 띄우고, 믿는다고 답하면 설정 파일
 * (기본 계정은 `~/.claude.json`, 다른 계정은 `$CLAUDE_CONFIG_DIR/.claude.json`)의 `projects["<경로>"].hasTrustDialogAccepted`를 true로 적는다.
 * 무인으로 여러 세션을 돌리려면 사람이 그 창을 칸마다 누를 수 없다. 그래서 b-studio가 직접 만든 세션 폴더에 한해 그 값을 미리 적는다.
 *
 * 이 기록은 **믿을 폴더를 넓히는 허용 목록**이다. 그래서:
 *  - 적는 쪽은 좁게 맞춘다: 세션 폴더 루트 안의 실제 폴더만. 링크·`..`·대소문자 차이처럼 경로 글자와 실제 폴더가 갈라지면 적지 않는다.
 *  - 지우는 쪽은 넓게 맞춘다: 믿음을 줄이는 방향이라 그 세션 폴더 아래의 모든 키를 대소문자를 가리지 않고 지운다.
 *  - 파일이 없거나 JSON이 깨졌거나 꼴을 알 수 없으면 쓰지 않는다. 신뢰 창이 뜨게 둔다(fail-closed). UTF-8이 아닌 바이트가 있어도(읽으면 다른 글자로 바뀌어 원래 바이트를 잃는다) 쓰지 않는다.
 *  - 원본이 세션 폴더 저장소 안이면 그 폴더의 믿음은 사람이 아니라 b-studio가 적은 것일 수 있어 이어 주지 않는다.
 *  - 정해진 파일은 열기 전에 일반 파일인지 본다(파이프를 열면 멈춘다). 열 때는 `O_NONBLOCK`으로 열고 연 fd의 `fstat`을 기준으로 삼는다.
 *
 * 설정 파일은 claude도 쓴다. 읽고-고치고-같은 폴더의 임시 파일에 쓰고-rename하되, rename 직전에 원본이 바뀌었으면(내용·mtime·크기·inode)
 * 임시 파일을 버리고 다시 읽는다. 읽는 크기 상한(64MiB)을 넘으면 읽기 전에(`fstat` 크기) 쓰지 않고 실패로 알리고, 읽는 중에 넘어도 끊는다. 점검과 rename 사이의 아주 짧은 틈은 남는다(claude의 잠금을 쓰지 않는다).
 */
import { randomBytes } from 'node:crypto';
import { constants as fsConstants, realpath as realpathCallback } from 'node:fs';
import { type FileHandle, lstat, open, rename, rm, stat } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { readEnv } from '@jangseung/spec/env';
import { syncContent } from '@jangseung/spec/durable-write';

export type TrustResult = { ok: true; changed: boolean } | { ok: false; reason: string; /** 설정 파일이 없어서 못 쓴 경우 */ missing?: true };

export interface TrustOptions {
  /** b-studio가 세션 폴더를 만드는 루트. 이 밖의 경로는 적지 않는다 */
  sessionsRoot: string;
  /** 계정의 설정 폴더(CLAUDE_CONFIG_DIR). 기본 계정이면 없다 */
  configDir?: string;
  env?: Record<string, string | undefined>;
  home?: string;
  /** 파일이 바뀌어 다시 읽는 상한(기본 5) */
  maxAttempts?: number;
  /** 시험용: 임시 파일을 쓴 뒤 마지막 점검 직전에 부른다. 경쟁을 흉내 낸다 */
  beforeCommit?: () => Promise<void>;
  /** 시험용: 임시 파일 이름의 무작위 부분을 정해 둔다(그 자리에 남의 파일이 이미 있을 때를 시험한다) */
  tempSuffix?: string;
}

/** 설정 파일·실행 설정 파일을 읽는 상한(Rust 모듈의 `MAX_CONFIG_BYTES`와 같다) */
export const MAX_CONFIG_BYTES = 64 * 1024 * 1024;

class TooBigError extends Error {}
class NotRegularFileError extends Error {}

/**
 * 일반 파일만 열어 상한까지 읽는다. 열기 전에 `lstat`을 믿지 않고 `O_NONBLOCK`으로 열어(파이프 읽기 열기는 쓰는 쪽이 없어도 바로 돌아온다) 연 fd의 `fstat`이
 * 일반 파일일 때만 읽는다(열기 전 확인과 연 뒤 사이에 바뀌어도 fd가 기준이다). 크기는 읽기 전에 보고, 읽는 중에 상한을 넘으면 끊는다.
 * `follow`가 false면 마지막 요소가 링크일 때 열지 않는다
 */
async function readRegularFile(file: string, max: number, follow = true): Promise<{ bytes: Buffer; handle: { size: number; mtimeMs: number; ino: number; mode: number } }> {
  const handle = await open(file, fsConstants.O_RDONLY | fsConstants.O_NONBLOCK | (follow ? 0 : fsConstants.O_NOFOLLOW));
  try {
    const before = await handle.stat();
    if (!before.isFile()) throw new NotRegularFileError('일반 파일이 아닙니다');
    if (before.size > max) throw new TooBigError(`너무 커서(${before.size}바이트) 읽지 않았습니다`);
    const bytes = await readBounded(handle, max);
    const after = await handle.stat();
    return { bytes, handle: { size: after.size, mtimeMs: after.mtimeMs, ino: after.ino, mode: after.mode & 0o7777 } };
  } finally {
    await handle.close();
  }
}

async function readBounded(handle: FileHandle, max: number): Promise<Buffer> {
  const chunks: Buffer[] = [];
  let total = 0;
  for (;;) {
    const chunk = Buffer.alloc(Math.min(1 << 20, max + 1 - total));
    const { bytesRead } = await handle.read(chunk, 0, chunk.length, null);
    if (bytesRead === 0) break;
    total += bytesRead;
    if (total > max) throw new TooBigError('읽는 도중 상한을 넘어 읽지 않았습니다');
    chunks.push(chunk.subarray(0, bytesRead));
  }
  return Buffer.concat(chunks, total);
}

/** 올바른 UTF-8이 아니면 던진다(`ignoreBOM`: 앞의 BOM을 지우지 않고 글자로 남겨 JSON 읽기가 거절하게 한다, 옛 `readFile`과 같다). `readFile(…, 'utf8')`은 U+FFFD로 바꿔 읽어 그대로 다시 쓰면 원래 바이트를 잃는다 */
function decodeStrict(bytes: Buffer, what: string): string {
  try {
    return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    throw new Error(`${what}에 UTF-8이 아닌 바이트가 있어 같은 글자로 읽는다고 확신할 수 없습니다`);
  }
}

const DEFAULT_ATTEMPTS = 5;

/** 저장된 이름으로 돌려주는 realpath(대소문자를 구분하지 않는 볼륨에서도 실제 이름이다). fs/promises의 realpath에는 native가 없다 */
const realpathNative = promisify(realpathCallback.native);

/**
 * claude가 읽는 설정 파일. 계정 폴더(감싸개가 CLAUDE_CONFIG_DIR로 넘긴다) → `JANGSEUNG_CLAUDE_CONFIG_DIR` → 홈 순서다.
 * 터미널에는 정해 둔 이름만 넘어가므로(host-terminal의 허용 이름) 서버 프로세스의 CLAUDE_CONFIG_DIR은 `JANGSEUNG_TERMINAL_ENV`에 적었을 때만 따른다.
 * 사용자의 셸 시작 파일이 따로 CLAUDE_CONFIG_DIR을 내보내는 환경이면 b-studio는 알 수 없으니, 기본 계정의 설정 폴더를 `JANGSEUNG_CLAUDE_CONFIG_DIR`로 알려 준다
 * (시험도 이 변수를 빈 임시 폴더로 돌려 사용자의 실제 `~/.claude.json`을 건드리지 않는다)
 */
export function claudeConfigFile(configDir: string | undefined, env: Record<string, string | undefined> = process.env, home: string = homedir()): string {
  const passed = (readEnv(env, 'JANGSEUNG_TERMINAL_ENV') ?? '').split(',').some((name) => name.trim() === 'CLAUDE_CONFIG_DIR');
  const fromEnv = passed ? env.CLAUDE_CONFIG_DIR?.trim() : undefined;
  return path.join(configDir || readEnv(env, 'JANGSEUNG_CLAUDE_CONFIG_DIR')?.trim() || fromEnv || home, '.claude.json');
}

/** 어떤 오류든 던지지 않고 사유로 바꾼다. 사유는 사람에게 보인다 */
function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function isInside(root: string, target: string): string | undefined {
  const rel = path.relative(root, target);
  if (!rel || rel === '..' || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)) return undefined;
  return rel;
}

/**
 * 적을 폴더의 실제 경로. 세션 폴더 루트 안의 실제 폴더가 아니면 사유를 돌려준다.
 * 글자로 본 위치(`resolve`)와 실제 위치(`realpath`)의 루트 기준 상대 경로가 같아야 한다 — 다르면 루트 안의 링크이거나
 * 대소문자가 다른 글자다(대소문자를 구분하지 않는 볼륨은 realpath가 저장된 이름으로 돌려준다). claude가 비교하는 키는 실제 경로다
 */
async function trustedKey(folder: string, sessionsRoot: string): Promise<{ key: string } | { reason: string }> {
  if (!folder || !sessionsRoot) return { reason: '폴더 경로가 비어 있습니다' };
  try {
    const lexicalRel = isInside(path.resolve(sessionsRoot), path.resolve(folder));
    if (lexicalRel === undefined) return { reason: '세션 폴더 루트 밖의 경로라 신뢰를 적지 않았습니다' };
    const realRoot = await realpathNative(sessionsRoot);
    const real = await realpathNative(folder);
    const realRel = isInside(realRoot, real);
    if (realRel === undefined) return { reason: '세션 폴더 루트 밖을 가리키는 경로(링크)라 신뢰를 적지 않았습니다' };
    if (realRel !== lexicalRel) return { reason: '경로 글자가 실제 폴더와 달라(링크 또는 대소문자) 신뢰를 적지 않았습니다' };
    if (!(await stat(real)).isDirectory()) return { reason: '폴더가 아니라 신뢰를 적지 않았습니다' };
    return { key: real };
  } catch (error) {
    return { reason: `세션 폴더를 확인하지 못했습니다: ${describe(error)}` };
  }
}

interface Snapshot {
  real: string;
  text: string;
  mtimeMs: number;
  size: number;
  ino: number;
  mode: number;
}

async function readSnapshot(file: string): Promise<Snapshot> {
  // 설정 파일이 링크(dotfiles 관리 등)면 링크를 지키고 가리키는 파일을 바꾼다
  const real = await realpathNative(file);
  const { bytes, handle } = await readRegularFile(real, MAX_CONFIG_BYTES).catch((error) => {
    if (error instanceof NotRegularFileError) throw new Error('설정 파일이 일반 파일이 아닙니다');
    if (error instanceof TooBigError) throw new Error(`설정 파일(${real})이 ${error.message}`);
    throw error;
  });
  const text = decodeStrict(bytes, `설정 파일(${real})`);
  return { real, text, mtimeMs: handle.mtimeMs, size: handle.size, ino: handle.ino, mode: handle.mode };
}

function same(a: Snapshot, b: Snapshot): boolean {
  return a.real === b.real && a.text === b.text && a.mtimeMs === b.mtimeMs && a.size === b.size && a.ino === b.ino;
}

/** 원본의 들여쓰기·줄바꿈·끝 줄바꿈 꼴로 다시 쓰는 함수. 한 줄 파일이면 한 줄로 쓴다 */
function serializerFor(text: string): (value: unknown) => string {
  const newline = text.includes('\r\n') ? '\r\n' : '\n';
  const indent = text.includes('\n') ? (/\n([ \t]+)"/.exec(text)?.[1] ?? '  ') : undefined;
  const trailing = /\r?\n$/.test(text) ? newline : '';
  return (value) => {
    const body = JSON.stringify(value, null, indent);
    return (newline === '\r\n' ? body.replace(/\n/g, '\r\n') : body) + trailing;
  };
}

type JsonToken = { kind: 'punct' | 'word'; text: string } | { kind: 'string'; value: string };

const JSON_SPACE = new Set([' ', '\t', '\n', '\r']);
const JSON_PUNCT = new Set(['{', '}', '[', ']', ':', ',']);
const JSON_WORD = /^(?:true|false|null|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)$/;

/** `at`부터 다음 JSON 토큰 하나. 끝이면 `null`, 읽을 수 없는 글자면 `'invalid'`. 문자열은 JSON.parse가 읽는 값(외톨이 서로게이트 포함)이고, 숫자·true·false·null은 원문 글자 그대로다 */
function nextJsonToken(text: string, at: { pos: number }): JsonToken | null | 'invalid' {
  while (at.pos < text.length && JSON_SPACE.has(text[at.pos] as string)) at.pos += 1;
  if (at.pos >= text.length) return null;
  const first = text[at.pos] as string;
  if (JSON_PUNCT.has(first)) {
    at.pos += 1;
    return { kind: 'punct', text: first };
  }
  if (first === '"') {
    let end = at.pos + 1;
    for (;;) {
      if (end >= text.length) return 'invalid';
      const char = text[end] as string;
      if (char === '\\') end += 2;
      else if (char === '"') break;
      else end += 1;
    }
    const lexeme = text.slice(at.pos, end + 1);
    at.pos = end + 1;
    try {
      const value: unknown = JSON.parse(lexeme);
      return typeof value === 'string' ? { kind: 'string', value } : 'invalid';
    } catch {
      return 'invalid';
    }
  }
  let end = at.pos;
  while (end < text.length && !JSON_SPACE.has(text[end] as string) && !JSON_PUNCT.has(text[end] as string) && text[end] !== '"') end += 1;
  const word = text.slice(at.pos, end);
  at.pos = end;
  return JSON_WORD.test(word) ? { kind: 'word', text: word } : 'invalid';
}

/**
 * 두 JSON 글이 같은 값의 같은 토큰 열인가. 구조 토큰과 순서, 문자열(키 포함)은 풀어 낸 값, 숫자·true·false·null은 원문 글자가 같아야 한다.
 * 공백과 이스케이프 꼴(`\u2014`와 `—`, `\/`와 `/`, 대소문자 hex)은 보지 않는다. 읽지 못하는 글자가 있으면 다르다고 본다(여는 쪽이라 모르면 거절).
 * 길이에 비례하는 한 번 훑기다. Rust `trust_write.rs`의 `same_tokens`와 같은 규칙이다(ADR-370)
 */
export function sameJsonTokens(original: string, rewritten: string): boolean {
  if (original === rewritten) return true;
  const a = { pos: 0 };
  const b = { pos: 0 };
  for (;;) {
    const left = nextJsonToken(original, a);
    const right = nextJsonToken(rewritten, b);
    if (left === 'invalid' || right === 'invalid') return false;
    if (left === null || right === null) return left === right;
    if (left.kind !== right.kind) return false;
    if (left.kind === 'string' ? left.value !== (right as { value: string }).value : left.text !== (right as { text: string }).text) return false;
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/**
 * 설정 파일을 읽고 `mutate`로 고쳐 바꿔치기한다. `mutate`가 false를 돌려주면 바꿀 것이 없다.
 * 다시 써도 우리가 바꾸지 않은 값이 달라지는 파일(원본과 다시 쓴 글이 같은 값의 토큰 열이 아니면)은 쓰지 않는다. 이스케이프 꼴과 공백은 값이 아니라 같다고 본다(ADR-370).
 * 같다고 보면 `serialize(고친 config)`를 쓰므로 이스케이프는 날 글자로 바뀐다(값은 같다)
 */
async function rewriteConfig(file: string, options: TrustOptions, mutate: (projects: Record<string, unknown>) => boolean): Promise<TrustResult> {
  const max = options.maxAttempts ?? DEFAULT_ATTEMPTS;
  for (let attempt = 1; attempt <= max; attempt += 1) {
    let before: Snapshot;
    try {
      before = await readSnapshot(file);
    } catch (error) {
      const missing = (error as NodeJS.ErrnoException).code === 'ENOENT';
      return { ok: false, reason: `claude 설정 파일(${file})을 읽지 못했습니다(없으면 만들지 않습니다): ${describe(error)}`, ...(missing ? { missing: true as const } : {}) };
    }
    let config: unknown;
    try {
      config = JSON.parse(before.text);
    } catch (error) {
      return { ok: false, reason: `claude 설정 파일(${file})이 올바른 JSON이 아니라 고치지 않았습니다: ${describe(error)}` };
    }
    if (!isRecord(config)) return { ok: false, reason: `claude 설정 파일(${file})의 최상위가 객체가 아니라 고치지 않았습니다` };
    const serialize = serializerFor(before.text);
    // 다시 써도 우리가 바꾸지 않은 값이 그대로인가: 공백 없이 다시 쓴 글(길이를 부풀리지 않는다)을 같은 값의 토큰 열로 견준다
    if (!sameJsonTokens(before.text, JSON.stringify(config))) {
      return { ok: false, reason: `claude 설정 파일(${file})을 같은 꼴로 다시 쓸 수 없어(숫자 정밀도·들여쓰기·이스케이프 등) 다른 값이 바뀔 수 있어 고치지 않았습니다` };
    }
    if (config.projects !== undefined && !isRecord(config.projects)) return { ok: false, reason: `claude 설정 파일(${file})의 projects가 객체가 아니라 고치지 않았습니다` };
    const projects = (config.projects ?? {}) as Record<string, unknown>;
    if (!mutate(projects)) return { ok: true, changed: false };
    config.projects = projects;

    const temp = path.join(path.dirname(before.real), `${path.basename(before.real)}.b-studio-${process.pid}-${options.tempSuffix ?? randomBytes(4).toString('hex')}.tmp`);
    // 이 호출이 만든 임시 파일만 지운다(배타 생성이 실패한 자리는 남의 것이다)
    let created = false;
    try {
      const out = await open(temp, 'wx', before.mode);
      created = true;
      try {
        await out.writeFile(serialize(config));
        await out.chmod(before.mode);
        // 이 파일은 claude의 로그인과 설정이 든 사용자의 것이다. 이름을 바꾸기 전에 내용을 디스크에 내린다(ADR-388)
        await syncContent(out);
      } finally {
        await out.close();
      }
      await options.beforeCommit?.();
      let now: Snapshot;
      try {
        now = await readSnapshot(file);
      } catch {
        await rm(temp, { force: true });
        continue;
      }
      if (!same(before, now)) {
        await rm(temp, { force: true });
        continue;
      }
      await rename(temp, before.real);
      return { ok: true, changed: true };
    } catch (error) {
      if (created) await rm(temp, { force: true }).catch(() => {});
      return { ok: false, reason: `claude 설정 파일(${file})을 쓰지 못했습니다: ${describe(error)}` };
    }
  }
  return { ok: false, reason: `claude 설정 파일(${file})이 계속 바뀌어(${max}번 다시 읽음) 쓰지 않았습니다` };
}

/** 같은 설정 파일을 동시에 고치지 않게 한 줄로 세운다(프로세스 안). 다른 프로세스(claude)와는 rewriteConfig의 점검이 맡는다 */
let queue: Promise<unknown> = Promise.resolve();
function exclusive<T>(work: () => Promise<T>): Promise<T> {
  const next = queue.then(work, work);
  queue = next.catch(() => {});
  return next;
}

/** 세션 폴더를 claude가 믿는 폴더로 적는다. 던지지 않는다: 실패하면 사유를 돌려주고 신뢰 창이 뜨게 둔다 */
export async function trustSessionFolder(folder: string, options: TrustOptions): Promise<TrustResult> {
  try {
    const target = await trustedKey(folder, options.sessionsRoot);
    if ('reason' in target) return { ok: false, reason: target.reason };
    const file = claudeConfigFile(options.configDir, options.env, options.home);
    return await exclusive(() =>
      rewriteConfig(file, options, (projects) => {
        const entry = projects[target.key];
        if (isRecord(entry)) {
          if (entry.hasTrustDialogAccepted === true) return false;
          entry.hasTrustDialogAccepted = true;
        } else {
          projects[target.key] = { hasTrustDialogAccepted: true };
        }
        return true;
      }),
    );
  } catch (error) {
    return { ok: false, reason: describe(error) };
  }
}

/**
 * 사람이 claude에서 원본 폴더를 이미 믿었는가. 세션 폴더의 내용은 원본에서 복사한 것이라, b-studio가 폴더를 만들었다는 것은
 * 그 내용(훅·MCP 서버를 정하는 설정)을 믿을 근거가 아니다. 원본의 실제 경로나 그것을 담은 가장 가까운 git 저장소 루트의 키가
 * 정확히(대소문자까지) true여야 믿은 것이다 — claude는 git 저장소 안에서 저장소 루트로 신뢰를 정하고, 저장소 바깥 상위 폴더의 신뢰는
 * 그 저장소에 닿지 않는다. 허용 목록이라 좁게 맞추고, 파일을 읽지 못하면 믿지 않은 것으로 본다
 */
export async function sourceFolderTrusted(
  sourceRoot: string,
  options: Pick<TrustOptions, 'configDir' | 'env' | 'home' | 'sessionsRoot'>,
): Promise<{ trusted: true } | { trusted: false; reason: string; /** 설정 파일이 없다 */ missing?: true; /** 파일은 읽었고 원본을 믿은 기록이 없다(흔한 경우라 알림을 내지 않는다) */ notTrusted?: true }> {
  const file = claudeConfigFile(options.configDir, options.env, options.home);
  let candidates: string[];
  try {
    const real = await realpathNative(sourceRoot);
    // 원본이 세션 저장소 안(다른 세션의 작업 폴더)이면 그 폴더의 믿음은 b-studio가 적은 것일 수 있다: 이어 주지 않는다.
    // 실제 경로끼리 견주고(링크·`..`를 푼다) 대소문자·정규화는 접어 넓게 막는다(거부 쪽이라 넓게 맞춘다). 저장소 루트를 풀지 못하면 믿지 않는다
    if (!options.sessionsRoot) return { trusted: false, reason: '세션 폴더 루트를 몰라 원본이 세션 저장소 안인지 확인하지 못해 신뢰를 적지 않았습니다' };
    const realRoot = await realpathNative(options.sessionsRoot);
    if (real === realRoot || isInside(realRoot, real) !== undefined || fold(real) === fold(realRoot) || fold(real).startsWith(fold(realRoot) + path.sep)) {
      return { trusted: false, reason: '원본 폴더가 세션 저장소 안에 있어 사람이 믿은 폴더인지 확신할 수 없어 신뢰를 적지 않았습니다' };
    }
    candidates = [real];
    for (let dir = real; ; dir = path.dirname(dir)) {
      // `.git`이 없는 것(ENOENT·ENOTDIR)만 저장소가 아니라고 본다. 그 밖의 오류(권한 등)는 저장소 루트를 정할 수 없어 믿지 않는다
      const isRepo = await lstat(path.join(dir, '.git')).then(
        () => true,
        (error: NodeJS.ErrnoException) => {
          if (error.code === 'ENOENT' || error.code === 'ENOTDIR') return false;
          throw error;
        },
      );
      if (isRepo) {
        if (dir !== real) candidates.push(dir);
        break;
      }
      if (path.dirname(dir) === dir) break;
    }
  } catch (error) {
    return { trusted: false, reason: `원본 폴더를 확인하지 못해 신뢰를 적지 않았습니다: ${describe(error)}` };
  }
  let config: unknown;
  try {
    // 일반 파일만, 상한까지, 올바른 UTF-8일 때만 읽는다(아니면 믿었는지 알 수 없어 믿지 않은 것으로 본다)
    const { bytes } = await readRegularFile(await realpathNative(file), MAX_CONFIG_BYTES);
    config = JSON.parse(decodeStrict(bytes, `설정 파일(${file})`));
  } catch (error) {
    const missing = (error as NodeJS.ErrnoException).code === 'ENOENT';
    return { trusted: false, reason: `claude 설정 파일(${file})을 읽지 못해 원본을 믿었는지 알 수 없습니다: ${describe(error)}`, ...(missing ? { missing: true as const } : {}) };
  }
  const projects = isRecord(config) && isRecord(config.projects) ? config.projects : {};
  if (candidates.some((key) => isRecord(projects[key]) && projects[key].hasTrustDialogAccepted === true)) return { trusted: true };
  return { trusted: false, notTrusted: true, reason: '원본 폴더를 claude에서 믿은 적이 없어 세션 폴더에도 신뢰를 적지 않았습니다(원본 폴더에서 claude를 한 번 띄워 믿으면 그 뒤 세션은 묻지 않습니다)' };
}

/** claude가 그 폴더에서 읽어 명령을 실행하거나 서버를 띄우는 설정 파일(훅·MCP) */
const EXEC_SURFACE = ['.claude/settings.json', '.claude/settings.local.json', '.mcp.json'] as const;

/**
 * 세션 폴더의 실행 설정 파일이 원본과 달라졌는가. 다르면 그 파일 이름을 돌려준다. 세션 폴더에 있는 파일은 원본에 같은 바이트로 있어야 하고
 * (원본에만 있는 파일은 괜찮다: 커밋하지 않은 로컬 설정은 복사본에 없다), 링크나 일반 파일이 아닌 것은 달라진 것으로 본다.
 * 에이전트가 이어받은 세션(작업 분해 레인)에서 훅을 더했으면 그 내용은 사람이 믿은 원본이 아니다
 */
export async function execSurfaceChange(workFolder: string, sourceFolder: string): Promise<string | undefined> {
  for (const name of EXEC_SURFACE) {
    const work = path.join(workFolder, name);
    const info = await lstat(work).then(
      (found) => found,
      (error: NodeJS.ErrnoException) => {
        // 없는 것(파일 없음·위 폴더가 폴더가 아님)만 건너뛴다. 그 밖의 조회 오류는 달라진 것으로 본다(Rust 모듈과 같다)
        if (error.code === 'ENOENT' || error.code === 'ENOTDIR') return undefined;
        return null;
      },
    );
    if (info === undefined) continue;
    if (info === null || !info.isFile()) return name;
    // 파일까지 가는 길의 폴더(`.claude`)가 링크면 지금 같은 바이트여도 링크 너머가 나중에 바뀔 수 있다: 달라진 것으로 본다
    const parts = name.split('/');
    let dir = workFolder;
    for (const part of parts.slice(0, -1)) {
      dir = path.join(dir, part);
      if (!(await lstat(dir).then((found) => found.isDirectory(), () => false))) return name;
    }
    // 작업 폴더 쪽은 링크를 따라가지 않고 연다. 원본 쪽은 사람의 폴더라 링크는 따라가되 일반 파일이 아니면(파이프 등) 읽지 않는다
    const mine = await readRegularFile(work, MAX_CONFIG_BYTES, false).then(
      (read) => read.bytes,
      (error) => {
        if (error instanceof TooBigError || error instanceof NotRegularFileError) return null;
        throw error;
      },
    );
    if (mine === null) return name;
    const theirs = await readRegularFile(path.join(sourceFolder, name), MAX_CONFIG_BYTES).then(
      (read) => read.bytes,
      () => undefined,
    );
    if (!theirs || !mine.equals(theirs)) return name;
  }
  return undefined;
}

/** 대소문자·유니코드 정규화를 가리지 않고 맞추는 글자 꼴(지우는 쪽만 쓴다) */
const fold = (value: string): string => value.normalize('NFC').toLowerCase();

/**
 * 세션 폴더와 그 아래 모든 키를 지운다. 폴더가 이미 지워졌어도 경로 글자로 지운다(실제 경로와 글자 경로 둘 다).
 * 막는 쪽이 아니라 믿음을 줄이는 쪽이라 넓게 맞춘다(대소문자 무시). 세션 폴더 루트 밖이거나 루트 자체면 아무것도 지우지 않는다
 */
export async function untrustSessionFolders(folder: string, options: TrustOptions): Promise<TrustResult> {
  try {
    if (!folder || !options.sessionsRoot) return { ok: false, reason: '폴더 경로가 비어 있습니다' };
    const lexical = path.resolve(folder);
    const lexicalRoot = path.resolve(options.sessionsRoot);
    if (isInside(lexicalRoot, lexical) === undefined) return { ok: false, reason: '세션 폴더 루트 밖의 경로라 신뢰 기록을 지우지 않았습니다' };
    const prefixes = new Set([lexical]);
    try {
      const realRoot = await realpathNative(lexicalRoot);
      const real = await realpathNative(lexical);
      if (isInside(realRoot, real) !== undefined) prefixes.add(real);
    } catch {
      // 폴더가 이미 없다: 글자 경로로만 지운다. 루트의 실제 경로 아래 같은 이름도 함께 본다
      try {
        const realRoot = await realpathNative(lexicalRoot);
        prefixes.add(path.join(realRoot, path.relative(lexicalRoot, lexical)));
      } catch {
        // 루트도 없다: 글자 경로만
      }
    }
    const folded = [...prefixes].map(fold);
    const file = claudeConfigFile(options.configDir, options.env, options.home);
    return await exclusive(() =>
      rewriteConfig(file, options, (projects) => {
        let changed = false;
        for (const key of Object.keys(projects)) {
          const k = fold(key);
          if (folded.some((prefix) => k === prefix || k.startsWith(prefix + path.sep))) {
            delete projects[key];
            changed = true;
          }
        }
        return changed;
      }),
    );
  } catch (error) {
    return { ok: false, reason: describe(error) };
  }
}
