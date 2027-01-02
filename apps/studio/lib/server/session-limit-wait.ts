/**
 * 사용 한도에 걸린 Claude Code 실행을 닫지 않고, CLI가 스스로 이어 갈 때까지 기다린다(ADR-385). 기본은 꺼짐이고 `JANGSEUNG_TERMINAL_LIMIT_WAIT=1`로 켠다.
 *
 * 기다림은 "아직 닫지 않음"일 뿐이다. 게이트를 돌리지 않고, 통과로 남기지 않고, 시도를 세지 않는다. 키를 보내거나 CLI의 설정을 바꾸지 않는다.
 * 끝나는 길은 둘이다: 이어졌다(같은 실행으로 계속한다), 닫는다(끈 때와 같이 실패로 닫고 되돌린다).
 *
 * 기다림은 기억에만 있다. 세션 기록에 적지 않으므로 스튜디오를 다시 띄우면 남지 않고, 열려 있던 실행은 지금처럼 복구가 닫는다.
 *
 * 부르는 자리마다 막는 쪽인지 여는 쪽인지:
 * - `startLimitWait`: 닫기를 미룬다(여는 쪽). 상한이 있고, 실행 하나가 기다린 시간을 모두 더해 센다 — 한도에 거듭 걸려도 늘어나지 않는다
 * - `checkLimitWait`: 막는 쪽이다. 상한이 지났거나 CLI가 사라졌으면 닫는다
 * - `limitWaitResumed`: 기다림을 푼다. 푼 뒤의 실행은 여느 열린 실행과 같다(턴 끝에서 게이트가 돈다)
 */
import { readEnv } from '@jangseung/spec/env';
import { StudioError } from './errors';
import { classifyPrompt } from './session-terminal-classify';
import type { TerminalGatewayHandlers } from './terminal-gateway';

const DEFAULT_MAX_HOURS = 6;
/** Claude Code는 초기화까지 24시간 넘게 남으면 스스로 이어 가지 않는다. 그보다 오래 기다릴 까닭이 없다 */
const MAX_HOURS_LIMIT = 24;
const HOUR_MS = 60 * 60_000;
/** 상한과 CLI를 보는 주기. 한 번짜리 타이머로 두면 컴퓨터가 잠든 시간만큼 늦게 울린다 */
const CHECK_MS = 10_000;
/** 지켜보기 훅은 따로(async) 와서 한도 앞의 것이 늦게 닿을 수 있다. 기다림이 시작되고 이만큼은 이어진 것으로 보지 않는다 */
const SETTLE_MS = 1_500;

/**
 * 한 실행이 한도를 기다릴 수 있는 시간(ms). 0이면 꺼짐이다. 모르는 값은 던진다(오타가 조용히 켜지거나 꺼지지 않게)
 */
export function terminalLimitWaitMs(env: Record<string, string | undefined> = process.env): number {
  const on = readEnv(env, 'JANGSEUNG_TERMINAL_LIMIT_WAIT')?.trim();
  if (!on || on === '0') return 0;
  if (on !== '1') throw new StudioError(500, `JANGSEUNG_TERMINAL_LIMIT_WAIT는 1(켬) 또는 0(끔)이어야 합니다 (지금 값: ${on})`);
  const hours = readEnv(env, 'JANGSEUNG_TERMINAL_LIMIT_WAIT_HOURS')?.trim();
  if (!hours) return DEFAULT_MAX_HOURS * HOUR_MS;
  if (!/^\d+$/.test(hours) || Number(hours) <= 0 || Number(hours) > MAX_HOURS_LIMIT) {
    throw new StudioError(500, `JANGSEUNG_TERMINAL_LIMIT_WAIT_HOURS는 1 이상 ${MAX_HOURS_LIMIT} 이하의 정수여야 합니다 (지금 값: ${hours})`);
  }
  return Number(hours) * HOUR_MS;
}

export interface LimitWaitRun {
  runId: string;
  maxMs: number;
  /** 실행이 닫히기 시작하면 끊기는 신호. 끊기면 기다림도 지운다(취소·세션 멈춤·위반으로 닫히는 길) */
  signal: AbortSignal;
  cliAlive: () => boolean;
  /** 실행 기록에 한 줄 남긴다 */
  notify: (message: string) => void;
  resumed: () => void;
  /** 실패로 닫고 되돌린다. why는 사유 글의 앞부분이다 */
  close: (why: string) => Promise<unknown>;
}

interface LimitWait extends LimitWaitRun {
  /** 이 실행이 앞서 기다린 시간의 합 */
  waitedMs: number;
  /** 기다리기 시작한 시각. 기다리는 중일 때만 있다 */
  sinceMs?: number;
  /** 시작할 때 CLI가 떠 있는 것을 봤다. 보지 못했으면 나중에 없다고 해서 사라진 것으로 보지 않는다 */
  sawCli: boolean;
  timer?: NodeJS.Timeout;
}

// 개발 서버의 HMR로 모듈이 다시 로드돼도 기다림을 잃지 않도록 전역에 둔다(터미널과 같은 이유)
const globalStore = globalThis as typeof globalThis & { __bStudioLimitWaits?: Map<string, LimitWait> };
const waits = (globalStore.__bStudioLimitWaits ??= new Map());

function waiting(sessionId: string): (LimitWait & { sinceMs: number }) | undefined {
  const wait = waits.get(sessionId);
  return wait?.sinceMs === undefined ? undefined : (wait as LimitWait & { sinceMs: number });
}

/** 기다림을 멈추고 기다린 시간을 더해 둔다 */
function pause(wait: LimitWait & { sinceMs: number }, now: number): void {
  wait.waitedMs += Math.max(0, now - wait.sinceMs);
  (wait as LimitWait).sinceMs = undefined;
  clearInterval(wait.timer);
  wait.timer = undefined;
}

/**
 * 기다리기 시작한다. 거짓이면 기다리지 않는다(꺼졌거나 이 실행의 상한을 다 썼다) — 부른 쪽이 지금처럼 닫는다.
 * 이미 기다리는 실행에 또 오면 그대로 둔다(시작 시각을 옮기면 상한이 늘어난다)
 */
export function startLimitWait(sessionId: string, run: LimitWaitRun, now: number = Date.now()): boolean {
  const before = waits.get(sessionId);
  // 같은 실행이 다시 걸렸으면 더해 둔 시간은 지키고 닫는 글(앞선 검증 결과)만 지금 것으로 바꾼다
  const wait: LimitWait = before?.runId === run.runId ? Object.assign(before, run) : { ...run, waitedMs: 0, sawCli: run.cliAlive() };
  if (wait.sinceMs !== undefined) return true;
  if (run.signal.aborted || wait.waitedMs >= wait.maxMs) return false;
  if (before !== wait) {
    waits.set(sessionId, wait);
    run.signal.addEventListener(
      'abort',
      () => {
        clearInterval(wait.timer);
        if (waits.get(sessionId) === wait) waits.delete(sessionId);
      },
      { once: true },
    );
  }
  wait.sinceMs = now;
  wait.timer = setInterval(() => checkLimitWait(sessionId), CHECK_MS);
  // 이 타이머가 프로세스를 붙잡지 않게 한다
  wait.timer.unref?.();
  wait.notify(`사용 한도(rate_limit)로 턴이 멈췄습니다. 바꾼 파일을 그대로 두고 CLI가 이어 가기를 기다립니다(늦어도 ${clock(now + wait.maxMs - wait.waitedMs)}까지).`);
  return true;
}

const clock = (ms: number): string => new Date(ms).toISOString();

/** 화면에 보일 기다림. 기다리는 중이 아니면 없다 */
export interface LimitWaitView {
  since: string;
  /** 늦어도 이때 닫는다. 한도가 풀리는 시각이 아니다(CLI가 알려 주지 않는다) */
  until: string;
}

export function limitWaitView(sessionId: string): LimitWaitView | undefined {
  const wait = waiting(sessionId);
  return wait ? { since: clock(wait.sinceMs), until: clock(wait.sinceMs + wait.maxMs - wait.waitedMs) } : undefined;
}

/** CLI가 이어 갔다. 같은 실행으로 계속한다 */
export function limitWaitResumed(sessionId: string, { settled = false }: { settled?: boolean } = {}, now: number = Date.now()): void {
  const wait = waiting(sessionId);
  if (!wait || (settled && now - wait.sinceMs < SETTLE_MS)) return;
  pause(wait, now);
  wait.resumed();
  wait.notify('CLI가 다시 움직입니다. 같은 요청으로 이어 갑니다.');
}

/** 기다리던 실행을 닫는다. 기다리는 중이 아니면 아무 일도 하지 않는다 */
export async function closeLimitWait(sessionId: string, why: string, now: number = Date.now()): Promise<void> {
  const wait = waiting(sessionId);
  if (!wait) return;
  pause(wait, now);
  await wait.close(`사용 한도(rate_limit)로 멈춘 턴이 이어지지 않아 요청을 닫았습니다: ${why}`);
}

/** 기다려도 되는지 다시 본다. 상한이 지났거나 CLI가 끝 신호 없이 사라졌으면 닫는다 */
export function checkLimitWait(sessionId: string, now: number = Date.now()): void {
  const wait = waiting(sessionId);
  if (!wait) return;
  const why = wait.sawCli && !wait.cliAlive() ? 'CLI가 떠 있지 않습니다.' : wait.waitedMs + now - wait.sinceMs >= wait.maxMs ? `기다리는 상한(${wait.maxMs / HOUR_MS}시간)이 지났습니다.` : undefined;
  if (why) void closeLimitWait(sessionId, why, now).catch((error: unknown) => console.error('[b-studio] 한도를 기다리던 실행을 닫지 못했습니다', error));
}

/** 이 알림이 오면 CLI는 더 기다리지 않는다(Claude Code 훅 문서의 Notification) */
const GIVEN_UP: Readonly<Record<string, string>> = {
  quota_auto_resume_disabled: 'CLI가 스스로 이어 가지 않기로 했습니다.',
  quota_auto_resume_stale: '컴퓨터가 잠든 사이 한도가 풀려 CLI가 사람의 Enter를 기다립니다.',
  // 한도를 기다리는 동안에는 오지 않는 알림이다. 왔으면 기다리는 것이 아니라 입력창에서 쉬는 것이다(이어 가기를 껐거나 사람이 그만두게 했다)
  idle_prompt: 'CLI가 한도를 기다리지 않고 입력창에서 쉽니다.',
};

const fromMain = (input: { agent_id?: unknown }): boolean => !(typeof input.agent_id === 'string' && input.agent_id);
const TOOL_EVENTS = new Set<unknown>(['PreToolUse', 'PostToolUse', 'PostToolUseFailure']);

/**
 * 관문의 처리 앞에서 기다림을 풀거나 닫는다. 기다리는 실행이 없으면 아무것도 바꾸지 않는다.
 * 한도가 풀린 뒤 어떤 훅이 먼저 오는지는 문서에 없어, 메인 에이전트가 움직였다는 훅이면 무엇이든 이어진 것으로 본다.
 * 서브에이전트의 훅, 상태 줄, 텔레메트리는 메인이 멈춘 채로도 와서 세지 않는다
 */
export function withLimitWait(sessionId: string, handlers: TerminalGatewayHandlers): TerminalGatewayHandlers {
  return {
    ...handlers,
    prompt: (input) => {
      // `/model`처럼 CLI 안에서 끝나는 명령은 일을 이어 간 것이 아니다. 일을 시키는 명령이면 뒤따르는 도구나 턴 끝이 알린다
      if (!(typeof input.prompt === 'string' && classifyPrompt(input.prompt).slashCommand)) limitWaitResumed(sessionId);
      return handlers.prompt(input);
    },
    preTool: (input) => {
      if (fromMain(input)) limitWaitResumed(sessionId);
      return handlers.preTool(input);
    },
    stop: (input) => {
      limitWaitResumed(sessionId);
      return handlers.stop(input);
    },
    runTool: (name, args) => {
      limitWaitResumed(sessionId);
      return handlers.runTool(name, args);
    },
    activity: async (input) => {
      if (fromMain(input) && TOOL_EVENTS.has(input.hook_event_name)) limitWaitResumed(sessionId, { settled: true });
      await handlers.activity?.(input);
    },
    notification: async (input) => {
      const kind = typeof input.notification_type === 'string' ? input.notification_type : '';
      if (kind === 'quota_auto_resume_fired') limitWaitResumed(sessionId);
      const why = Object.hasOwn(GIVEN_UP, kind) ? GIVEN_UP[kind] : undefined;
      if (why) await closeLimitWait(sessionId, why);
      await handlers.notification(input);
    },
    sessionEnd: async (input) => {
      // 닫기를 먼저 시작한다. 뒤의 처리가 같은 실행을 취소로 닫으려 해도 먼저 시작한 닫기(실패)가 이긴다
      const closing = closeLimitWait(sessionId, 'CLI가 끝났습니다.');
      await handlers.sessionEnd(input);
      await closing;
    },
  };
}
