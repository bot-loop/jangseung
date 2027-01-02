import { readFileSync, statSync } from 'node:fs';
import { mkdir } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { NO_REVOCATIONS, type Revocations, type SessionClaims } from './auth';
import { readEnv } from '@jangseung/spec/env';
import { dataPathCandidates, pickDataPath } from '@jangseung/spec/data-dirs';
import { writeDurable } from '@jangseung/spec/durable-write';

/**
 * 로그인 무효화 기록. 서명 쿠키는 서버에 세션을 두지 않으므로, 로그아웃한 세션 ID와 운영자가 무효화한 사용자만 파일에 남긴다.
 * 스튜디오 서버의 인증 판단(server/app.ts)이 요청마다 읽으므로 가벼운 모듈만 불러오고, 라우트와 메모리를 나눠 쓴다고 가정하지 않는다
 */
const FILE = 'revocations.json';

interface Cache {
  mtimeMs: number;
  size: number;
  value: Revocations;
}

const globalState = globalThis as typeof globalThis & { __bStudioRevocationFiles?: Map<string, Cache>; __bStudioRevocationWrites?: Promise<unknown> };

/**
 * 무효화 기록을 쓰는 폴더. 환경 변수로 직접 준 값이 있으면 그것, 아니면 `~/.cache/{jangseung|b-studio}/auth`를 자리 고르기 규칙(이름 바꾸기 7단계)으로 고른다:
 * 새 자리가 있으면 새 자리, 없고 옛 자리가 있으면 옛 자리, 둘 다 없으면 새 자리
 */
export function authStateDir(): string {
  return path.resolve(readEnv(process.env, 'JANGSEUNG_AUTH_STATE_DIR') ?? pickDataPath(path.join(homedir(), '.cache'), 'auth'));
}

/**
 * 무효화 기록을 읽을 폴더들. 거부 목록이라 환경 변수로 직접 주지 않았으면 새 자리와 옛 자리를 모두 읽어 합친다
 * (한쪽에 남은 무효화가 다른 쪽을 고른다고 풀리지 않게). 환경 변수로 준 경우는 그 폴더 하나다
 */
export function authStateReadDirs(): string[] {
  const configured = readEnv(process.env, 'JANGSEUNG_AUTH_STATE_DIR');
  if (configured !== undefined) return [path.resolve(configured)];
  const { next, legacy } = dataPathCandidates(path.join(homedir(), '.cache'), 'auth');
  return [path.resolve(next), path.resolve(legacy)];
}

/**
 * 파일이 바뀌었을 때만 다시 읽는다. 파일이 없으면 무효화한 것이 없다. 읽을 수 없으면 던져 인증을 건너뛰지 않게 한다.
 * `dir`를 주면 그 폴더 하나만 읽고, 안 주면 `authStateReadDirs()`의 폴더를 모두 읽어 합친다(같은 키는 큰 값: 더 오래·더 늦게까지 거부한다).
 * 한쪽이라도 읽지 못하면 던진다(없음은 읽지 못한 것이 아니다)
 */
export function readRevocations(dir?: string): Revocations {
  const dirs = dir === undefined ? authStateReadDirs() : [dir];
  const parts = dirs.map(readRevocationsFile).filter((part) => part !== NO_REVOCATIONS);
  if (parts.length === 0) return NO_REVOCATIONS;
  if (parts.length === 1) return parts[0]!;
  return { sessions: mergeMax(parts.map((part) => part.sessions)), users: mergeMax(parts.map((part) => part.users)) };
}

function mergeMax(records: Record<string, number>[]): Record<string, number> {
  const merged: Record<string, number> = {};
  for (const record of records) {
    for (const [key, value] of Object.entries(record)) {
      if (!Object.hasOwn(merged, key) || value > merged[key]!) merged[key] = value;
    }
  }
  return merged;
}

function readRevocationsFile(dir: string): Revocations {
  const file = path.join(dir, FILE);
  let stat;
  try {
    stat = statSync(file);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return NO_REVOCATIONS;
    throw new Error(`${file}을(를) 읽지 못했습니다: ${(error as Error).message}`);
  }
  const files = (globalState.__bStudioRevocationFiles ??= new Map());
  const cached = files.get(file);
  if (cached && cached.mtimeMs === stat.mtimeMs && cached.size === stat.size) return cached.value;
  const value = parseRevocations(readFileSync(file, 'utf8'), file);
  files.set(file, { mtimeMs: stat.mtimeMs, size: stat.size, value });
  return value;
}

function parseRevocations(text: string, file: string): Revocations {
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    throw new Error(`${file}을(를) 읽지 못했습니다: JSON이 아닙니다`);
  }
  const isRecord = (value: unknown): value is Record<string, number> =>
    value !== null && typeof value === 'object' && !Array.isArray(value) && Object.values(value).every((item) => typeof item === 'number');
  const { sessions, users } = (data ?? {}) as { sessions?: unknown; users?: unknown };
  if (!isRecord(sessions) || !isRecord(users)) throw new Error(`${file}을(를) 읽지 못했습니다: sessions와 users가 숫자 값을 가진 객체여야 합니다`);
  return { sessions, users };
}

/** 로그아웃한 세션을 쿠키 만료 시각까지 거부한다 */
export function revokeSession(claims: Pick<SessionClaims, 'sid' | 'expiresAt'>, now = Date.now(), dir?: string): Promise<Revocations> {
  return update(dir, now, (draft) => {
    draft.sessions[claims.sid] = claims.expiresAt;
  });
}

/** 이 시각까지 발급한 사용자의 쿠키를 모두 거부한다. 다시 로그인하면 새 쿠키는 받는다 */
export function revokeUser(user: string, now = Date.now(), dir?: string): Promise<Revocations> {
  return update(dir, now, (draft) => {
    draft.users[user] = now;
  });
}

/** 같은 프로세스의 쓰기는 차례로 하고, 다른 프로세스가 반쯤 쓴 파일을 읽지 않게 통째로 바꾼다 */
function update(dir: string | undefined, now: number, change: (draft: { sessions: Record<string, number>; users: Record<string, number> }) => void): Promise<Revocations> {
  const run = async (): Promise<Revocations> => {
    // 쓸 폴더(`dir`)를 고르는 일과 읽을 폴더들은 따로다: 합친 값을 쓸 폴더에 쓰므로 다른 쪽 자리의 무효화도 같이 남는다
    const writeDir = dir ?? authStateDir();
    const current = readRevocations(dir);
    // 만료된 쿠키는 어차피 거부되므로 기록에서 뺀다
    const draft = { sessions: Object.fromEntries(Object.entries(current.sessions).filter(([, expiresAt]) => expiresAt > now)), users: { ...current.users } };
    change(draft);
    await mkdir(writeDir, { recursive: true, mode: 0o700 });
    await writeDurable(path.join(writeDir, FILE), JSON.stringify({ version: 1, ...draft }, null, 2), { mode: 0o600 });
    return draft;
  };
  const result = (globalState.__bStudioRevocationWrites ?? Promise.resolve()).then(run, run);
  globalState.__bStudioRevocationWrites = result.catch(() => undefined);
  return result;
}
