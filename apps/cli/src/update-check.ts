import { randomBytes } from 'node:crypto';
import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { pickCachePath } from '@jangseung/spec/data-dirs';
import path from 'node:path';

/**
 * 새 판 확인. GitHub API(무인증 시간당 60회)에 기대지 않고, `https://github.com/<저장소>/releases/latest`가
 * `/releases/tag/vX.Y.Z`로 넘기는 Location 헤더만 읽는다(리다이렉트를 따라가지 않는다). 응답 본문은 읽지 않는다.
 * 저장소 이름을 바꾸면(ADR-302 8단계) 이 상수 한 곳만 고친다
 */
export const RELEASE_REPO = 'bot-loop/jangseung';
export const RELEASE_ORIGIN = 'https://github.com';

export const CHECK_TIMEOUT_MS = 3_000;
/** 성공한 확인은 이 시간 동안 다시 하지 않는다 */
export const CHECK_INTERVAL_MS = 24 * 60 * 60 * 1_000;
/** 실패한 확인은 이 시간 안에는 다시 하지 않는다(막힌 네트워크에서 실행마다 상한만큼 기다리지 않게). 실패는 "새 판 없음"으로 적지 않는다 */
export const FAILURE_BACKOFF_MS = 60 * 60 * 1_000;
/** Location 헤더 길이 상한. 본문은 읽지 않으므로 이것이 응답 크기 상한이다 */
const MAX_LOCATION_LENGTH = 256;

export interface Semver {
  major: number;
  minor: number;
  patch: number;
  /** 사전 배포 식별자(없으면 안정판) */
  pre: string[];
}

const NUMERIC = '(?:0|[1-9]\\d*)';
const PRE_ID = `(?:${NUMERIC}|\\d*[A-Za-z-][0-9A-Za-z-]*)`;
const SEMVER = new RegExp(`^(${NUMERIC})\\.(${NUMERIC})\\.(${NUMERIC})(?:-(${PRE_ID}(?:\\.${PRE_ID})*))?$`);

/** 엄격한 semver(앞에 v 없음, 빌드 메타데이터 `+…` 없음, 숫자의 앞 0 없음). 아니면 undefined */
export function parseSemver(text: string): Semver | undefined {
  const match = SEMVER.exec(text);
  if (!match) return undefined;
  const [, major, minor, patch, pre] = match;
  const numbers = [Number(major), Number(minor), Number(patch)];
  if (!numbers.every(Number.isSafeInteger)) return undefined;
  return { major: numbers[0]!, minor: numbers[1]!, patch: numbers[2]!, pre: pre === undefined ? [] : pre.split('.') };
}

/** semver 2.0.0 우선순위: a가 b보다 새로우면 양수. 사전 배포 판은 같은 숫자의 안정판보다 낮다 */
export function compareSemver(a: Semver, b: Semver): number {
  for (const key of ['major', 'minor', 'patch'] as const) {
    if (a[key] !== b[key]) return a[key] < b[key] ? -1 : 1;
  }
  if (a.pre.length === 0 || b.pre.length === 0) return a.pre.length === b.pre.length ? 0 : a.pre.length === 0 ? 1 : -1;
  for (let i = 0; i < Math.min(a.pre.length, b.pre.length); i += 1) {
    const x = a.pre[i]!;
    const y = b.pre[i]!;
    if (x === y) continue;
    const xNumeric = /^\d+$/.test(x);
    const yNumeric = /^\d+$/.test(y);
    if (xNumeric && yNumeric) return Number(x) < Number(y) ? -1 : 1;
    if (xNumeric !== yNumeric) return xNumeric ? -1 : 1;
    return x < y ? -1 : 1;
  }
  return a.pre.length === b.pre.length ? 0 : a.pre.length < b.pre.length ? -1 : 1;
}

export type LatestResult = { ok: true; version: string } | { ok: false; reason: string };

export interface FetchLatestOptions {
  /** 시험이 로컬 서버로 바꾼다 */
  origin?: string;
  repo?: string;
  fetch?: typeof fetch;
  timeoutMs?: number;
}

/**
 * 최신 릴리스 판을 읽는다. 리다이렉트의 Location이 정확히 `<같은 출처>/<저장소>/releases/tag/v<semver>`일 때만 받는다.
 * 그 밖의 모든 응답(릴리스 없음, 200, 다른 출처, 이상한 태그, 시간 초과, 네트워크 오류)은 "모름"이다
 */
export async function fetchLatestVersion(options: FetchLatestOptions = {}): Promise<LatestResult> {
  const origin = options.origin ?? RELEASE_ORIGIN;
  const repo = options.repo ?? RELEASE_REPO;
  const timeoutMs = options.timeoutMs ?? CHECK_TIMEOUT_MS;
  const doFetch = options.fetch ?? fetch;
  let response: Response;
  try {
    response = await doFetch(`${origin}/${repo}/releases/latest`, {
      redirect: 'manual',
      signal: AbortSignal.timeout(timeoutMs),
      headers: { 'user-agent': 'jangseung-update-check' },
    });
  } catch (error) {
    const name = error instanceof Error ? error.name : '';
    if (name === 'TimeoutError' || name === 'AbortError') return { ok: false, reason: `응답이 ${Math.round(timeoutMs / 100) / 10}초 안에 오지 않음` };
    return { ok: false, reason: `네트워크 오류(${error instanceof Error ? error.message : String(error)})` };
  }
  // 본문은 읽지 않는다
  void response.body?.cancel().catch(() => undefined);
  if (response.status < 300 || response.status >= 400) return { ok: false, reason: `리다이렉트가 아닌 응답(${response.status})` };
  const location = response.headers.get('location');
  if (!location || location.length > MAX_LOCATION_LENGTH) return { ok: false, reason: 'Location 헤더가 없거나 너무 김' };
  let target: URL;
  try {
    target = new URL(location, origin);
  } catch {
    return { ok: false, reason: 'Location 헤더를 읽지 못함' };
  }
  if (target.origin !== new URL(origin).origin || target.search !== '' || target.hash !== '') return { ok: false, reason: '예상한 주소가 아님' };
  const prefix = `/${repo}/releases/tag/`;
  if (!target.pathname.startsWith(prefix)) return { ok: false, reason: '릴리스 태그로 가지 않음(릴리스가 없을 수 있음)' };
  const tag = target.pathname.slice(prefix.length);
  if (!tag.startsWith('v') || parseSemver(tag.slice(1)) === undefined) return { ok: false, reason: `태그가 vX.Y.Z 꼴이 아님: ${tag.slice(0, 40)}` };
  return { ok: true, version: tag.slice(1) };
}

/** 마지막 확인 기록. 성공한 값(checkedAt·latest)과 실패한 시각(failedAt)을 따로 둔다 — 실패는 latest를 지우지도, "최신"으로 적지도 않는다 */
export interface UpdateState {
  checkedAt?: number;
  latest?: string;
  failedAt?: number;
}

/** `~/.cache/jangseung/update-check.json`(옛 `~/.cache/b-studio/update-check.json`만 있으면 그것. launch의 상태 폴더와 같은 곳, HOME 기준) */
export function updateStateFile(env: NodeJS.ProcessEnv = process.env): string {
  return pickCachePath(env.HOME || homedir(), 'update-check.json');
}

/** 모양이 틀리거나 읽지 못하면 빈 기록(= 확인한 적 없음) */
export function readUpdateState(file: string): UpdateState {
  try {
    const parsed = JSON.parse(readFileSync(file, 'utf8')) as Record<string, unknown> | null;
    if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const state: UpdateState = {};
    const time = (value: unknown): number | undefined => (typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : undefined);
    const checkedAt = time(parsed.checkedAt);
    if (checkedAt !== undefined && typeof parsed.latest === 'string' && parseSemver(parsed.latest)) {
      state.checkedAt = checkedAt;
      state.latest = parsed.latest;
    }
    const failedAt = time(parsed.failedAt);
    if (failedAt !== undefined) state.failedAt = failedAt;
    return state;
  } catch {
    return {};
  }
}

/** 임시 파일(0600)에 쓰고 이름을 바꾼다. 쓰지 못하면 false(그 결과는 다음 실행에 다시 확인한다) */
export function writeUpdateState(file: string, state: UpdateState): boolean {
  const temp = `${file}.${process.pid}.${randomBytes(4).toString('hex')}.tmp`;
  try {
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(temp, `${JSON.stringify(state)}\n`, { mode: 0o600, flag: 'wx' });
    renameSync(temp, file);
    return true;
  } catch {
    try {
      rmSync(temp, { force: true });
    } catch {
      // 임시 파일이 만들어지지 않은 경우(폴더가 없음·폴더 자리에 파일)도 쓰기 실패일 뿐이다
    }
    return false;
  }
}

export type UpdateResult =
  | { status: 'newer'; current: string; latest: string; fromCache: boolean }
  | { status: 'current'; current: string; latest: string; fromCache: boolean }
  | { status: 'unknown'; current: string | undefined; reason: string };

export interface CheckDeps {
  /** 지금 판(`cliVersion`). 읽지 못했으면 undefined */
  current: string | undefined;
  stateFile: string;
  now: () => number;
  fetchLatest: () => Promise<LatestResult>;
}

function judge(current: string, latest: string, fromCache: boolean): UpdateResult {
  const a = parseSemver(latest);
  const b = parseSemver(current);
  if (!a || !b) return { status: 'unknown', current, reason: `판 번호를 비교하지 못함(${current}, ${latest})` };
  return { status: compareSemver(a, b) > 0 ? 'newer' : 'current', current, latest, fromCache };
}

/** 네트워크 없이, 기록에 남은 최신 판이 지금보다 새로운지만 본다 */
export function cachedUpdate(deps: Pick<CheckDeps, 'current' | 'stateFile'>): UpdateResult | undefined {
  const { latest } = readUpdateState(deps.stateFile);
  if (!deps.current || !latest) return undefined;
  const result = judge(deps.current, latest, true);
  return result.status === 'newer' ? result : undefined;
}

/**
 * 새 판이 있는지. 기록이 24시간 안이면 네트워크를 쓰지 않는다(`force`면 늘 확인). 실패하면 "모름"이다 —
 * 단, 이전 성공 기록이 새 판을 가리키고 있으면 그 사실(새 판 있음)은 그대로 알린다(`force`가 아닐 때)
 */
export async function checkUpdate(deps: CheckDeps, options: { force?: boolean } = {}): Promise<UpdateResult> {
  const { current } = deps;
  if (!current) return { status: 'unknown', current, reason: '지금 판 번호를 읽지 못함' };
  if (parseSemver(current) === undefined) return { status: 'unknown', current, reason: `지금 판 번호가 semver가 아님: ${current}` };
  const state = readUpdateState(deps.stateFile);
  const now = deps.now();
  // 시계가 뒤로 간 기록(checkedAt이 미래)은 신선하지 않은 것으로 본다
  const age = state.checkedAt === undefined ? undefined : now - state.checkedAt;
  if (!options.force && state.latest !== undefined && age !== undefined && age >= 0 && age < CHECK_INTERVAL_MS) return judge(current, state.latest, true);
  const failedAge = state.failedAt === undefined ? undefined : now - state.failedAt;
  if (!options.force && failedAge !== undefined && failedAge >= 0 && failedAge < FAILURE_BACKOFF_MS) {
    return cachedUpdate(deps) ?? { status: 'unknown', current, reason: '조금 전에 확인하지 못해 잠시 쉬는 중' };
  }
  const latest = await deps.fetchLatest();
  if (!latest.ok) {
    writeUpdateState(deps.stateFile, { ...state, failedAt: now });
    return (!options.force ? cachedUpdate(deps) : undefined) ?? { status: 'unknown', current, reason: latest.reason };
  }
  writeUpdateState(deps.stateFile, { checkedAt: now, latest: latest.version });
  return judge(current, latest.version, false);
}

/** 끄는 환경 변수. 새 이름과 옛 이름(ADR-302)을 모두 받는다. 비어 있거나 0·false·no·off가 아니면 끈다 */
export const UPDATE_CHECK_ENV = ['JANGSEUNG_NO_UPDATE_CHECK', 'B_STUDIO_NO_UPDATE_CHECK'] as const;

function truthy(value: string | undefined): boolean {
  const text = value?.trim().toLowerCase();
  return text !== undefined && text !== '' && !['0', 'false', 'no', 'off'].includes(text);
}

/**
 * 하루 한 번의 자동 확인을 할지. 환경 변수로 끄면 어떤 설정보다 앞서고, 설정(desk.json의 updateCheck)이 그다음이다.
 * 설정이 없으면 설치본에서만 켠다 — 저장소 체크아웃(개발 모드)은 새 판을 brew로 받는 상태가 아니고, 시험·개발 중에 네트워크를 부르지 않게 한다.
 * (`jangseung update --check`는 사람이 직접 부르므로 이 판정과 무관하게 확인한다)
 */
export function updateCheckEnabled(input: { env: NodeJS.ProcessEnv; configured: boolean | undefined; installed: boolean }): boolean {
  if (UPDATE_CHECK_ENV.some((name) => truthy(input.env[name]))) return false;
  return input.configured ?? input.installed;
}

/** 알림 한 줄. 알릴 것이 없으면 undefined */
export function updateNoticeLine(result: UpdateResult | undefined): string | undefined {
  if (result?.status !== 'newer') return undefined;
  return `새 판 ${result.latest}이 나왔습니다(지금 ${result.current}). 받으려면 jangseung update`;
}
