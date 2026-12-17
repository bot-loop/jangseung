/**
 * 내가 정한 규칙(#822)을 스튜디오 상태 폴더에 두고, 요청마다 쓸 백엔드를 고른다.
 *
 * 파일은 `~/.cache/jangseung/backend-rules.json`(새 자리가 없고 옛 `~/.cache/b-studio/backend-rules.json`이 있으면 그것)(바꿀 때 `JANGSEUNG_BACKEND_RULES_FILE`)이고, model-defaults.ts와 같이
 * 임시 파일에 쓴 뒤 이름을 바꾸며 0600으로 둔다. 사용자의 저장소에는 아무것도 남기지 않는다.
 *
 * 고르기: 맞는 규칙을 위에서부터 보고, 지금 서버가 허용하고 로그인돼 있는 첫 후보를 쓴다. 맞는 규칙이 로그인 전이면 까닭을 남기고
 * 다음으로 간다. 규칙도 기본값도 없으면 서버의 기본 백엔드(JANGSEUNG_MODE)다. 파일이 없으면 규칙이 없는 것이다.
 * 파일을 쓸 수 없으면(읽지 못함, 깨진 JSON, 형식 오류, 이제 허용하지 않는 백엔드) 규칙 없이 고르지 않고 요청을 409로 거절한다(#1866).
 */
import { lstatSync, mkdirSync, readFileSync, renameSync, statSync, writeFileSync, type BigIntStats } from 'node:fs';
import { homedir } from 'node:os';
import path from 'node:path';
import { classifyTask } from '@jangseung/agent';
import { describeWhen, matchCandidates, parseBackendRules, rulesRefusal, type BackendRules, type RuleCandidate, type RuleIntent } from '../backend-rules';
import type { TaskKind } from '../routing-types';
import type { SessionMode } from '../studio-events';
import { accountProcessEnv, resolveSessionAccount } from './ai-accounts';
import { StudioError } from './errors';
import { allowedBackends, assertBackendReady, resolveSessionBackend } from './sessions';
import { readEnv } from '@jangseung/spec/env';
import { pickCachePath } from '@jangseung/spec/data-dirs';

export interface RoutingDeps {
  /** 지금 서버가 허용하는 백엔드(JANGSEUNG_MODE + JANGSEUNG_BACKENDS) */
  allowed(): readonly string[];
  /** 규칙이 없을 때 쓰는 서버의 기본 백엔드 */
  defaultBackend(): string;
  /** 로그인돼 있지 않으면 StudioError를 던진다. accountId가 있으면 그 계정으로 확인한다(#885) */
  ready(backend: string, cwd: string, accountId?: string): Promise<void>;
}

export interface RoutingSkip {
  rule: RuleCandidate['rule'] | 'default';
  backend: string;
  accountId?: string;
  reason: string;
}

export interface RoutingDecision {
  backend: string;
  model?: string;
  /** 고른 계정(#885). 없으면 그 CLI의 기본 계정 */
  accountId?: string;
  /** 고른 규칙의 순서(0부터), 기본값(fallback), 서버 기본(default), 사람이 이번 요청만 직접 고름(direct) */
  rule: RuleCandidate['rule'] | 'default' | 'direct';
  /** 고른 규칙의 조건을 사람이 읽는 말로 */
  matched: string;
  kind: TaskKind;
  /** 맞았지만 쓰지 못하고 건너뛴 후보 */
  skipped: RoutingSkip[];
}

/** 규칙 파일을 읽은 결과. error는 규칙 화면이 보이는 까닭, refusal은 규칙으로 고르는 요청을 거절하는 글(#1866) */
export interface BackendRulesRead {
  rules: BackendRules;
  error?: string;
  refusal?: string;
}

/** 읽은 결과와 그때 파일의 지문. 지문이 같을 때만 다시 쓴다 */
let cache: { print: string; read: BackendRulesRead } | undefined;

function filePath(): string {
  return path.resolve(readEnv(process.env, 'JANGSEUNG_BACKEND_RULES_FILE') ?? pickCachePath(homedir(), 'backend-rules.json'));
}

/**
 * 파일의 지문(#1866): 자리와, 링크 자체(lstat)·가리키는 파일(stat)의 장치·inode·종류와 권한·크기·수정 시각·바뀐 시각(나노초).
 * 없으면 `absent`. 그 밖의 오류로 지문을 얻지 못하면 undefined이고 그 결과는 캐시하지 않는다(다음 요청이 다시 읽는다).
 * Rust 엔진(`engine/backend_rules.rs`)이 같은 값으로 같은 때 다시 읽는다
 */
function fingerprint(file: string): string | undefined {
  const part = (read: () => BigIntStats): string | undefined => {
    try {
      const stat = read();
      return `${stat.dev}:${stat.ino}:${stat.mode}:${stat.size}:${stat.mtimeNs}:${stat.ctimeNs}`;
    } catch (error) {
      return (error as NodeJS.ErrnoException).code === 'ENOENT' ? 'absent' : undefined;
    }
  };
  const link = part(() => lstatSync(file, { bigint: true }));
  const target = part(() => statSync(file, { bigint: true }));
  if (link === undefined || target === undefined) return undefined;
  return `${file}\u0000${link}\u0000${target}`;
}

/**
 * 저장한 규칙. 파일이 없으면 빈 규칙이다. 파일을 쓸 수 없으면 빈 규칙에 까닭(error, 규칙 화면이 알린다)과 거절 글(refusal)을 붙인다:
 * 규칙으로 고르는 요청(chooseBackend)은 그 글로 409다. 서버 설정(허용 목록)이 틀린 것은 규칙 파일 탓이 아니라 거절 글을 붙이지 않는다(고르기가 500으로 끝난다).
 * 결과는 파일의 지문과 함께 캐시하고, 지문이 바뀌면(사람이 파일을 고침) 다시 읽는다. 지문을 먼저 잰 뒤 읽는다: 그 사이에 바뀌면 다음 요청의 지문이 달라 다시 읽는다
 */
export function readBackendRules(deps: RoutingDeps = defaultDeps()): BackendRulesRead {
  const file = filePath();
  const print = fingerprint(file);
  if (cache && print !== undefined && cache.print === print) return cache.read;
  cache = undefined;
  const remember = (read: BackendRulesRead): BackendRulesRead => {
    if (print !== undefined) cache = { print, read };
    return read;
  };
  const empty = (): BackendRules => ({ rules: [] });
  const broken = (message: string) => `저장한 규칙을 쓰지 못했습니다. 고칠 때까지 규칙으로 보내는 요청은 거절합니다: ${message}`;
  let raw: string;
  try {
    raw = readFileSync(file, 'utf8');
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return remember({ rules: empty() });
    // 폴더·권한 같은 읽기 오류는 캐시하지 않는다(다음 요청이 다시 읽는다)
    return { rules: empty(), error: `규칙 파일을 읽지 못했습니다: ${(error as Error).message}`, refusal: rulesRefusal({ kind: 'read' }) };
  }
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch (error) {
    return remember({ rules: empty(), error: broken((error as Error).message), refusal: rulesRefusal({ kind: 'json' }) });
  }
  let allowed: readonly string[];
  try {
    allowed = deps.allowed();
  } catch (error) {
    return remember({ rules: empty(), error: broken((error as Error).message) });
  }
  try {
    return remember({ rules: parseBackendRules(value, allowed) });
  } catch (error) {
    const message = (error as Error).message;
    return remember({ rules: empty(), error: broken(message), refusal: rulesRefusal({ kind: 'format', message }) });
  }
}

/** 화면에서 고친 규칙을 검사해 저장한다. 틀리면 400이고 파일을 바꾸지 않는다 */
export function saveBackendRules(value: unknown, deps: RoutingDeps = defaultDeps()): BackendRules {
  let rules: BackendRules;
  try {
    rules = parseBackendRules(value, deps.allowed());
  } catch (error) {
    throw new StudioError(400, (error as Error).message);
  }
  const file = filePath();
  mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  const temp = `${file}.${process.pid}.tmp`;
  writeFileSync(temp, JSON.stringify(rules, null, 2), { mode: 0o600 });
  renameSync(temp, file);
  // 다음 읽기가 새 파일의 지문으로 다시 읽는다
  cache = undefined;
  return rules;
}

function candidatesFor(input: { request: string; intent: RuleIntent }, deps: RoutingDeps, rules: BackendRules): { kind: TaskKind; rules: BackendRules; candidates: Array<RuleCandidate | (Omit<RuleCandidate, 'rule'> & { rule: 'default' })> } {
  const kind = classifyTask(input.request);
  const matched = matchCandidates(rules, { request: input.request, intent: input.intent, kind });
  const candidates: Array<RuleCandidate | (Omit<RuleCandidate, 'rule'> & { rule: 'default' })> = [...matched];
  if (!rules.fallback) candidates.push({ rule: 'default', backend: deps.defaultBackend() });
  return { kind, rules, candidates };
}

function matchedText(rules: BackendRules, rule: RoutingDecision['rule']): string {
  if (rule === 'fallback') return '기본값';
  if (rule === 'default') return '맞는 규칙 없음';
  if (rule === 'direct') return '직접 고름';
  return describeWhen(rules.rules[rule]!.when);
}

/** 보내기 전 미리보기. 로그인은 확인하지 않는다(CLI를 띄우는 데 몇 초 걸린다). 보낼 때 chooseBackend가 확인한다 */
export function previewBackend(input: { request: string; intent: RuleIntent }, deps: RoutingDeps = defaultDeps()): Omit<RoutingDecision, 'skipped'> {
  // 미리보기는 거절하지 않는다: 보낼 때(chooseBackend) 거절하고, 규칙 화면이 까닭을 알린다
  const { kind, rules, candidates } = candidatesFor(input, deps, readBackendRules(deps).rules);
  const allowed = new Set(deps.allowed());
  const first = candidates.find((candidate) => allowed.has(candidate.backend)) ?? candidates[candidates.length - 1]!;
  return {
    backend: first.backend,
    ...(first.model ? { model: first.model } : {}),
    ...(first.accountId ? { accountId: first.accountId } : {}),
    rule: first.rule,
    matched: matchedText(rules, first.rule),
    kind,
  };
}

/**
 * 고르는 쪽이 따로 거르는 조건(#836). 그 백엔드를 이번 요청에 쓸 수 없으면 까닭을, 쓸 수 있으면 undefined를 돌려준다.
 * 터미널로 보낼 때 터미널에서 띄울 수 없는 AI를 거른다
 */
export type BackendFilter = (backend: string) => string | undefined;

/** 요청을 보낼 때. 허용하고 로그인된 첫 후보를 고른다. 모두 쓸 수 없으면 409로 각 까닭을 알린다. 규칙 파일을 쓸 수 없어도 409다(#1866) */
export async function chooseBackend(input: { request: string; intent: RuleIntent; cwd: string; only?: BackendFilter }, deps: RoutingDeps = defaultDeps()): Promise<RoutingDecision> {
  // 규칙 파일을 쓸 수 없으면 규칙 없이 고르지 않는다(#1866): 사람이 정한 규칙이 조용히 무시되지 않게, 로그인 확인 전에 거절한다
  const read = readBackendRules(deps);
  if (read.refusal !== undefined) throw new StudioError(409, read.refusal);
  const { kind, rules, candidates } = candidatesFor(input, deps, read.rules);
  const allowed = new Set(deps.allowed());
  const skipped: RoutingSkip[] = [];
  const failed = new Map<string, string>();
  for (const candidate of candidates) {
    const account = candidate.accountId ? { accountId: candidate.accountId } : {};
    if (!allowed.has(candidate.backend)) {
      skipped.push({ rule: candidate.rule, backend: candidate.backend, ...account, reason: `이 스튜디오가 허용하지 않는 백엔드입니다(JANGSEUNG_BACKENDS)` });
      continue;
    }
    const unusable = input.only?.(candidate.backend);
    if (unusable !== undefined) {
      skipped.push({ rule: candidate.rule, backend: candidate.backend, ...account, reason: unusable });
      continue;
    }
    // 로그인은 계정마다 다르다(#885). 같은 CLI·같은 계정은 한 번만 확인한다
    const key = `${candidate.backend}\u0000${candidate.accountId ?? ''}`;
    let reason = failed.get(key);
    if (reason === undefined) {
      try {
        await deps.ready(candidate.backend, input.cwd, candidate.accountId);
      } catch (error) {
        if (!(error instanceof StudioError)) throw error;
        reason = error.message;
        failed.set(key, reason);
      }
    }
    if (reason !== undefined) {
      skipped.push({ rule: candidate.rule, backend: candidate.backend, ...account, reason });
      continue;
    }
    return { backend: candidate.backend, ...(candidate.model ? { model: candidate.model } : {}), ...account, rule: candidate.rule, matched: matchedText(rules, candidate.rule), kind, skipped };
  }
  throw new StudioError(409, `규칙에 맞는 AI를 쓸 수 없어 요청을 보내지 않았습니다. ${skipped.map((skip) => `${skip.backend}${skip.accountId ? `(${skip.accountId})` : ''}: ${skip.reason}`).join(' / ')}`);
}

/**
 * 이번 요청만 사람이 고른 AI로 보낸다(#827). 규칙은 보지 않는다. 허용과 로그인은 chooseBackend와 같이 확인하지만,
 * 사람이 고른 것이므로 안 되면 다른 AI로 넘어가지 않고 거절한다(허용 밖 400, 로그인 전 409)
 */
export async function chooseDirect(
  input: { backend: string; model?: string; accountId?: string; request: string; intent: RuleIntent; cwd: string; only?: BackendFilter },
  deps: RoutingDeps = defaultDeps(),
): Promise<RoutingDecision> {
  if (!deps.allowed().includes(input.backend)) throw new StudioError(400, `이 스튜디오가 허용하지 않는 백엔드입니다(JANGSEUNG_BACKENDS): ${input.backend}`);
  const unusable = input.only?.(input.backend);
  if (unusable !== undefined) throw new StudioError(400, `${input.backend}: ${unusable}`);
  try {
    await deps.ready(input.backend, input.cwd, input.accountId);
  } catch (error) {
    if (!(error instanceof StudioError)) throw error;
    throw new StudioError(409, `고른 AI를 쓸 수 없어 요청을 보내지 않았습니다. ${input.backend}: ${error.message}`);
  }
  const model = input.model?.trim();
  return { backend: input.backend, ...(model ? { model } : {}), ...(input.accountId ? { accountId: input.accountId } : {}), rule: 'direct', matched: matchedText({ rules: [] }, 'direct'), kind: classifyTask(input.request), skipped: [] };
}

function defaultDeps(): RoutingDeps {
  return {
    allowed: () => [...allowedBackends()],
    defaultBackend: () => resolveSessionBackend(undefined),
    ready: async (backend, cwd, accountId) => {
      // 계정이 목록에 없거나 다른 CLI의 것이면 그 후보를 쓰지 않는다(#885). 기본 계정이면 지금처럼 process.env다
      let account: Awaited<ReturnType<typeof resolveSessionAccount>>;
      try {
        account = await resolveSessionAccount(accountId, backend);
      } catch (error) {
        throw new StudioError(409, (error as Error).message);
      }
      await assertBackendReady(backend as SessionMode, cwd, {}, accountProcessEnv(account));
    },
  };
}

/** 테스트 전용: 캐시를 비워 다음 호출이 파일을 다시 읽게 한다 */
export function resetBackendRulesCache(): void {
  cache = undefined;
}
