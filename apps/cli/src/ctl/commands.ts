/**
 * 스크립트 제어 명령의 몸. 모두 스튜디오 API를 부르기만 한다: 게이트·권한·소유자 검사는 서버가 하고, 새 판정은 여기에 없다.
 * 터미널 입력은 desk가 쓰는 같은 입력 길(StudioClient.input → POST /api/sessions/:id/terminal)로 보낸다
 */
import { StudioRequestError, type StudioClient } from '../desk/client';
import { concurrentUsage, concurrentUsageOf, concurrentUsageText, type ConcurrentUsage } from '../desk/concurrent-usage';
import { asksPermission, peekFor, peekNotes } from '../desk/permission-peek';
import { cleanText } from '../desk/screen';
import { markOf, pasteText, PASTE_START, PASTE_END, reacted, typeBlock, type Mark } from '@jangseung/phone-client/shared';
import type { DeskAccountLimits, DeskItem, DeskProject } from '../desk/types';
import { CtlError } from './connect';
import { keyBytes, KEY_HELP } from './keys';
import { EXIT, gateOf, GATE_LABEL, judgeWait, matchSession, PHASE_LABEL, phaseOf, type Phase, type WaitTarget } from './phase';
import { pickLines, readScreen } from './screen-read';
import { watchSessions, type WatchOptions } from './watch';

export interface Timing {
  /** send: 글을 붙여 넣고 Enter를 보내기 전 간격(CLI가 붙여넣기를 다 받게) */
  enterGapMs: number;
  /** send: 상태가 바뀌었는지 보는 간격과, Enter 한 번당 기다리는 상한 */
  confirmPollMs: number;
  confirmMs: number;
  /** wait: 쉬는 상태가 이만큼 그대로일 때 확정한다 */
  settleMs: number;
  /** keys: 키 사이 간격 */
  keyGapMs: number;
  /** read */
  readSettleMs: number;
  /** plan run·resume: 계획을 다시 읽는 간격 */
  planPollMs: number;
  watch: WatchOptions;
}

export const DEFAULT_TIMING: Timing = { enterGapMs: 150, confirmPollMs: 250, confirmMs: 5_000, settleMs: 1_500, keyGapMs: 80, readSettleMs: 200, planPollMs: 1_000, watch: {} };

export interface Ctx {
  client: StudioClient;
  json: boolean;
  out: (line: string) => void;
  err: (line: string) => void;
  timing: Timing;
  /** 이 컴퓨터의 Docker가 답하는가. 다른 컴퓨터의 스튜디오에 붙었으면 없다 */
  dockerReady?: () => Promise<boolean>;
  /** events가 끝나는 신호(SIGINT 등) */
  signal?: AbortSignal;
}

const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

function emitJson(ctx: Ctx, value: unknown): void {
  ctx.out(JSON.stringify(value));
}

/** 사람에게 보이는 글에서 제어 문자를 지운다(세션 제목·메시지는 AI가 쓴 글이다) */
const clean = (text: string | undefined): string => cleanText(text ?? '').replace(/\s+/g, ' ').trim();

async function sessionsOf(ctx: Ctx): Promise<DeskItem[]> {
  return (await ctx.client.agents()).items;
}

async function findSession(ctx: Ctx, ref: string): Promise<DeskItem> {
  const found = matchSession(await sessionsOf(ctx), ref);
  if ('error' in found) throw new CtlError(found.error, EXIT.notFound);
  return found.item;
}

function ago(iso: string | undefined, now = Date.now()): string {
  const at = iso ? Date.parse(iso) : NaN;
  if (!Number.isFinite(at)) return '-';
  const seconds = Math.max(0, Math.round((now - at) / 1000));
  if (seconds < 60) return `${seconds}초 전`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}분 전`;
  if (seconds < 86_400) return `${Math.floor(seconds / 3600)}시간 전`;
  return `${Math.floor(seconds / 86_400)}일 전`;
}

/** 목록·상태에 싣는 세션 요약(--json의 한 항목과 같은 꼴) */
export function summaryOf(item: DeskItem): Record<string, unknown> {
  const phase = phaseOf(item);
  return {
    id: item.id,
    title: item.title,
    project: item.projectName,
    ...(item.backend ? { backend: item.backend } : {}),
    ...(item.model ? { model: item.model } : {}),
    state: item.state,
    phase,
    ...(item.terminal ? { cli: item.terminal.cli } : {}),
    ...(item.terminal?.waiting ? { waiting: item.terminal.waiting } : {}),
    ...(item.terminal?.inferred ? { inferred: true } : {}),
    ...(item.terminal?.limitWait ? { limitWait: item.terminal.limitWait } : {}),
    gate: gateOf(item),
    ...(item.attention ? { attention: item.attention } : {}),
    // 세션이 일하는 Git 브랜치(서버가 아는 때만). 서버 글이라 거른다
    ...(item.branch && clean(item.branch) ? { branch: clean(item.branch) } : {}),
    lastActivityAt: item.lastActivityAt,
  };
}

/** 같은 게이트 실패가 되풀이되는 중이라는 한 줄(#1568). 서버가 거른 글이어도 한 번 더 거른다(원격 서버·옛 서버) */
function repeatLine(repeat: NonNullable<DeskItem['gateRepeat']>): string {
  const checks = clean(repeat.checks);
  return `같은 게이트 실패 ${repeat.count}번 연속${checks ? `: ${checks}` : ''}`;
}

/** 최근 체크포인트의 변경이 크다는 한 줄(ADR-269). 서버가 거른 글이어도 한 번 더 거른다(원격 서버·옛 서버) */
function sizeLine(size: NonNullable<DeskItem['changeSize']>): string {
  const top = size.top ? clean(size.top) : '';
  return `최근 체크포인트의 변경이 큽니다: 파일 ${size.files}개, ${size.lines}줄${top ? `(가장 많이 바뀐 파일: ${top})` : ''}`;
}

/** 계정마다의 사용량. 읽지 못하면(옛 스튜디오·오류) undefined — 모름이고 알림이 없다(#1579) */
async function limitAccountsOf(client: StudioClient): Promise<DeskAccountLimits[] | undefined> {
  try {
    return (await client.limits()).accounts;
  } catch {
    return undefined;
  }
}

// ─── ls ───

export async function ls(ctx: Ctx, options: { project?: string }): Promise<number> {
  let items = (await sessionsOf(ctx)).filter((item) => item.kind === 'session' && !item.id.startsWith('plan:'));
  if (options.project) {
    const wanted = options.project;
    // 프로젝트는 id나 이름으로 줄 수 있다. 목록을 읽지 못해도 이름으로는 거른다
    const projects = await ctx.client.projects().catch(() => []);
    const names = new Set([wanted, ...projects.filter((project) => project.id === wanted).map((project) => project.name)]);
    items = items.filter((item) => names.has(item.projectName));
  }
  if (ctx.json) {
    emitJson(ctx, items.map(summaryOf));
    return EXIT.ok;
  }
  if (items.length === 0) {
    ctx.err('세션이 없습니다');
    return EXIT.ok;
  }
  for (const item of items) {
    const gate = gateOf(item);
    ctx.out([item.id, PHASE_LABEL[phaseOf(item)], gate === 'none' ? '-' : `게이트 ${GATE_LABEL[gate]}`, item.projectName, item.backend ?? '-', clean(item.title) || '(제목 없음)', ago(item.lastActivityAt)].join('\t'));
  }
  return EXIT.ok;
}

/** 붙은 스튜디오의 주소와 세션 수. 포트를 몰라도 쓰게 하려고 평소 안내에는 적지 않으므로 여기서 본다 */
export async function studioStatus(ctx: Ctx): Promise<number> {
  const sessions = (await sessionsOf(ctx)).filter((item) => item.kind === 'session').length;
  const { address } = ctx.client;
  if (ctx.json) emitJson(ctx, { address, sessions });
  else ctx.out(`스튜디오 ${address} · 세션 ${sessions}개`);
  return EXIT.ok;
}

// ─── new ───

/** 프로젝트 id나 이름(하나에만 맞을 때)으로 고른다 */
export async function findProject(ctx: Ctx, ref: string): Promise<DeskProject> {
  const projects = await ctx.client.projects();
  const byId = projects.find((project) => project.id === ref);
  const byName = projects.filter((project) => project.name === ref);
  const project = byId ?? (byName.length === 1 ? byName[0] : undefined);
  if (!project) {
    const reason = byName.length > 1 ? `프로젝트 이름 ${ref}이(가) 여럿입니다. id로 주세요` : `프로젝트 ${ref}을(를) 찾을 수 없습니다`;
    throw new CtlError(`${reason}${projects.length ? ` (있는 프로젝트: ${projects.map((entry) => `${entry.id}(${entry.name})`).join(', ')})` : ''}`, EXIT.notFound);
  }
  return project;
}

export async function newSession(ctx: Ctx, options: { project: string; request: string; backend?: string; account?: string; model?: string }): Promise<number> {
  const project = await findProject(ctx, options.project);
  if (project.error) throw new CtlError(`프로젝트 ${project.name}을(를) 쓸 수 없습니다: ${project.error}`, EXIT.failed);
  if ((options.account || options.model) && !options.backend) throw new CtlError('--account·--model은 --backend와 함께 줍니다(규칙으로 고를 때는 스튜디오가 AI·모델을 정합니다)', EXIT.usage);
  const choice = options.backend ? (options.account ? `${options.backend}@${options.account}` : options.backend) : 'rules';
  const result = await ctx.client.start({ projectId: project.id, request: options.request, choice, ...(options.model ? { model: options.model } : {}) });
  const id = result.session.id;
  const routing = result.routing;
  // 요청을 CLI 실행 인자로 넘겼는데 CLI가 시작 창(폴더 신뢰 등)에서 기다리면, 세션은 정상이고 사람이 답할 차례다
  const waitingForDialog = result.terminal?.pasted === true && result.terminal.pasteError !== undefined;
  const notDelivered = result.sendError !== undefined || (result.terminal !== undefined && !result.terminal.pasted);
  const problem = result.sendError ?? (notDelivered ? result.terminal?.pasteError : undefined);
  const note = waitingForDialog ? result.terminal?.pasteError : undefined;
  if (ctx.json) {
    emitJson(ctx, {
      ok: !notDelivered,
      id,
      ...(routing ? { backend: routing.backend, ...(routing.model ? { model: routing.model } : {}), ...(routing.matched ? { matched: routing.matched } : {}) } : {}),
      ...(result.terminal ? { terminal: result.terminal } : {}),
      ...(problem ? { error: problem } : {}),
      ...(note ? { warning: note } : {}),
    });
  } else {
    ctx.out(id);
    if (routing?.backend) ctx.err(`AI: ${routing.backend}${routing.model ? ` (${routing.model})` : ''}${routing.matched ? ` · ${routing.matched}` : ''}`);
    if (problem) ctx.err(`세션은 만들었지만 첫 요청을 CLI에 넣지 못했습니다: ${problem}`);
    if (note) ctx.err(note);
  }
  return notDelivered ? EXIT.failed : EXIT.ok;
}

// ─── send·keys ───

/** 터미널에 글이나 키를 보내도 되는 세션인가. 안 되면 까닭과 함께 던진다(규칙은 휴대폰 앱과 공유: phone-client의 typeBlock) */
function typeBlockError(block: NonNullable<ReturnType<typeof typeBlock>>): CtlError {
  switch (block) {
    case 'ended':
      return new CtlError('세션이 끝났습니다(멈춘 세션에는 보낼 수 없습니다)', EXIT.ended);
    case 'no-cli':
      // CLI가 아니라 셸이 떠 있으면 글이 명령으로 실행된다. 모르면 보내지 않는다(서버가 붙여 넣기 전에 CLI를 확인하는 것과 같은 이유)
      return new CtlError('이 세션의 터미널에 CLI가 떠 있지 않습니다. 글이나 키가 셸에 들어가 명령으로 실행될 수 있어 보내지 않습니다', EXIT.failed);
    case 'permission':
      // 권한·질문 창에서 글 뒤의 Enter는 그 창의 기본 선택이 된다. 사람(또는 keys를 부르는 스크립트)이 고르게 한다
      return new CtlError('권한 확인 창이 떠 있습니다. 글 대신 jangseung keys로 답하세요(예: jangseung keys <세션> 1)', EXIT.permission);
    case 'input':
      return new CtlError('CLI가 질문이나 입력 요구로 기다립니다. 글 대신 jangseung keys로 답하거나 jangseung read로 화면을 보세요', EXIT.input);
  }
}

function assertTypable(item: DeskItem, what: 'text' | 'keys'): void {
  const block = typeBlock(item, what);
  if (block) throw typeBlockError(block);
}

export { pasteText, PASTE_START, PASTE_END };

export { reacted, markOf, type Mark };

async function confirmSubmitted(ctx: Ctx, id: string, before: Mark): Promise<boolean> {
  const started = Date.now();
  for (;;) {
    const now = matchSession(await sessionsOf(ctx), id);
    if ('item' in now && reacted(before, now.item)) return true;
    if (Date.now() - started >= ctx.timing.confirmMs) return false;
    await sleep(ctx.timing.confirmPollMs);
  }
}

/**
 * echoScreen이 거짓이면(글을 표준 입력·파일로 받았으면) 못 받았을 때의 화면 끝 줄을 출력에 싣지 않는다:
 * 입력줄에 남은 글이 그대로 보이기 때문이다. 인자로 준 글은 이미 명령줄에 있으므로 기존대로 싣는다
 */
export async function send(ctx: Ctx, ref: string, rawText: string, options: { echoScreen?: boolean } = {}): Promise<number> {
  const echoScreen = options.echoScreen ?? true;
  const text = pasteText(rawText);
  if (!text.trim()) throw new CtlError('보낼 글이 비어 있습니다', EXIT.usage);
  const item = await findSession(ctx, ref);
  assertTypable(item, 'text');
  const before = markOf(item);
  // 서버가 CLI에 요청을 넣을 때와 같다: 붙여넣기 표지로 감싼 글, 그리고 따로 Enter
  await ctx.client.input(item.id, `${PASTE_START}${text}${PASTE_END}`);
  await sleep(ctx.timing.enterGapMs);
  await ctx.client.input(item.id, '\r');
  let retried = false;
  let confirmed = await confirmSubmitted(ctx, item.id, before);
  if (!confirmed) {
    // 기다리는 사이 세션이 권한·질문 창으로 넘어갔거나 끝났을 수 있다. 그 창에서 Enter는 기본 선택이 되므로 다시 보내지 않는다
    const again = matchSession(await sessionsOf(ctx), item.id);
    const block = 'item' in again ? typeBlock(again.item, 'text') : 'ended';
    if (block) {
      const error = typeBlockError(block);
      const message = `첫 Enter 뒤 세션이 바뀌어 Enter를 다시 보내지 않았습니다: ${error.message}`;
      if (ctx.json) emitJson(ctx, { ok: false, session: item.id, confirmed: false, retried: false, error: message });
      else ctx.err(message);
      return error.code;
    }
    // Enter가 먹지 않는 일이 있다(붙여넣기 직후 등). 한 번만 더 보낸다 — 빈 입력줄의 Enter는 CLI가 무시한다
    retried = true;
    await ctx.client.input(item.id, '\r');
    confirmed = await confirmSubmitted(ctx, item.id, before);
  }
  if (!confirmed) {
    const screen = echoScreen ? await readScreen(ctx.client, item.id, { settleMs: ctx.timing.readSettleMs }).catch(() => undefined) : undefined;
    const tail = screen ? pickLines(screen, { lines: 8 }) : [];
    const message = 'Enter를 두 번 보냈지만 CLI가 요청을 받았다는 흔적(작업 시작·활동 시각 갱신)이 없습니다. jangseung read로 입력줄을 확인하세요';
    if (ctx.json) emitJson(ctx, { ok: false, session: item.id, confirmed: false, retried: true, error: message, screen: tail });
    else {
      ctx.err(message);
      for (const line of tail) ctx.err(`  | ${line}`);
    }
    return EXIT.unconfirmed;
  }
  if (ctx.json) emitJson(ctx, { ok: true, session: item.id, confirmed: true, retried });
  else ctx.err(retried ? '보냈습니다(Enter를 한 번 더 보냈습니다)' : '보냈습니다');
  return EXIT.ok;
}

export async function keys(ctx: Ctx, ref: string, names: readonly string[]): Promise<number> {
  const bytes: string[] = [];
  for (const name of names) {
    const value = keyBytes(name);
    if (value === undefined) throw new CtlError(`모르는 키 이름: ${name} (쓸 수 있는 것: ${KEY_HELP})`, EXIT.usage);
    bytes.push(value);
  }
  if (bytes.length === 0) throw new CtlError('보낼 키가 없습니다', EXIT.usage);
  const item = await findSession(ctx, ref);
  // CLI가 떠 있지 않은 터미널(no-cli)은 원래 거절한다. 상태가 시작 창을 알린 때에만 스튜디오에 물어 보낸다(#1873)
  if (typeBlock(item, 'keys') === 'no-cli' && startScreenShown(item)) return startScreenKeys(ctx, item, names, bytes);
  assertTypable(item, 'keys');
  for (let at = 0; at < bytes.length; at++) {
    if (at > 0) await sleep(ctx.timing.keyGapMs);
    await ctx.client.input(item.id, bytes[at]!);
  }
  if (ctx.json) emitJson(ctx, { ok: true, session: item.id, keys: names });
  return EXIT.ok;
}

/**
 * 상태가 "CLI 시작 창(폴더 신뢰 등)에서 입력을 기다린다"고 알린 세션인가(#1873). 스튜디오(두 엔진)는 CLI가 떠 있지 않을 때 시작 창 판정이 참일 때만
 * terminal.waiting을 싣는다(waiting: input, cli: down). 이것은 스튜디오에 물어볼지만 정한다 — **막는 쪽도 여는 쪽도 아니다**.
 * 보내도 되는지는 스튜디오가 키마다 확인한다(같은 시작 창 판정 + 앞 프로세스가 우리 CLI인지 + 키 묶음). 모르면 스튜디오가 거절한다
 */
export function startScreenShown(item: DeskItem): boolean {
  return item.terminal?.cli === 'down' && item.terminal.waiting === 'input';
}

/** 시작 창 키를 스튜디오의 시작 창 길로 보낸다. 거절되면 그 까닭을 그대로 알린다(보통 터미널 입력으로 돌아가지 않는다) */
async function startScreenKeys(ctx: Ctx, item: DeskItem, names: readonly string[], bytes: readonly string[]): Promise<number> {
  try {
    await ctx.client.startKeys(item.id, bytes);
  } catch (error) {
    if (!(error instanceof StudioRequestError)) throw error;
    if (error.status === 404 || error.status === 501) {
      throw new CtlError('이 스튜디오는 CLI 시작 창에 키를 보내는 길이 없습니다. 그 칸에서 직접 답하세요', EXIT.failed);
    }
    if (error.status === 400) throw new CtlError(`CLI 시작 창에 키를 보내지 않았습니다: ${clean(error.message)}`, EXIT.usage);
    if (error.status === 409) throw new CtlError(`CLI 시작 창에 키를 보내지 않았습니다: ${clean(error.message)}`, EXIT.failed);
    throw error;
  }
  if (ctx.json) emitJson(ctx, { ok: true, session: item.id, keys: names, startScreen: true });
  return EXIT.ok;
}

// ─── wait ───

export interface WaitResult {
  code: number;
  reason: string;
  item?: DeskItem;
  waitedMs: number;
  /** 끝난 것이 아니라 사람이 끊은 듯하다는 추정으로 끝났다(ADR-304). --json의 inferred와 같다 */
  inferred?: true;
}

/**
 * --changed가 비교하는 상태. 읽지 못하면(state가 문자열이 아님) undefined다: 모르는 상태는 "바뀌었다"의 근거가 되지 못한다
 */
export function waitStateKey(item: DeskItem): string | undefined {
  if (typeof item.state !== 'string') return undefined;
  return `${phaseOf(item)}:${gateOf(item)}`;
}

/**
 * changed가 참이면 기다리기 시작한 순간의 상태는 무시한다: 그 상태와 다른 상태가 한 번 관측된 뒤에야 조건을 본다(그 전의 판정은 권한·오류 같은 즉시 알림도 미룬다).
 * 시작 상태를 읽지 못했으면 바뀐 것으로 칠 근거가 없어 시간 초과(또는 세션이 사라짐)로만 끝난다
 */
export async function waitFor(ctx: Ctx, ref: string, target: WaitTarget, timeoutMs: number | undefined, changed = false): Promise<WaitResult> {
  const first = await findSession(ctx, ref);
  const id = first.id;
  const started = Date.now();
  const controller = new AbortController();
  let last: DeskItem | undefined = first;
  let settleTimer: ReturnType<typeof setTimeout> | undefined;
  let settleKey = '';
  const initialKey = waitStateKey(first);
  let seenChange = !changed;

  return new Promise<WaitResult>((resolve, reject) => {
    let finished = false;
    const finish = (result: Omit<WaitResult, 'waitedMs'>): void => {
      if (finished) return;
      finished = true;
      clearTimeout(settleTimer);
      clearTimeout(deadline);
      controller.abort();
      resolve({ ...result, waitedMs: Date.now() - started });
    };
    const deadline = timeoutMs === undefined ? undefined : setTimeout(() => finish({ code: EXIT.timeout, reason: `${Math.round(timeoutMs / 1000)}초 안에 조건이 되지 않았습니다`, ...(last ? { item: last } : {}) }), timeoutMs);
    const onItems = (items: DeskItem[]): void => {
      if (finished) return;
      const item = items.find((entry) => entry.id === id);
      if (!item) return finish({ code: EXIT.notFound, reason: '세션이 목록에서 사라졌습니다(지워졌을 수 있습니다)' });
      last = item;
      if (!seenChange) {
        const key = waitStateKey(item);
        if (initialKey !== undefined && key !== undefined && key !== initialKey) seenChange = true;
      }
      const verdict = seenChange ? judgeWait(item, target) : undefined;
      if (!verdict) {
        clearTimeout(settleTimer);
        settleKey = '';
        return;
      }
      if (!verdict.settle) return finish({ code: verdict.code, reason: verdict.reason, item, ...(verdict.inferred ? { inferred: true as const } : {}) });
      // 쉬는 상태는 잠깐 그대로일 때만 확정한다(게이트가 막 시작하거나 다음 작업이 막 시작하는 사이를 건너뛰지 않게)
      const key = `${phaseOf(item)}:${gateOf(item)}:${verdict.code}`;
      if (key === settleKey) return;
      clearTimeout(settleTimer);
      settleKey = key;
      settleTimer = setTimeout(() => finish({ code: verdict.code, reason: verdict.reason, item: last ?? item, ...(verdict.inferred ? { inferred: true as const } : {}) }), ctx.timing.settleMs);
    };
    onItems([first]);
    watchSessions(ctx.client, onItems, controller.signal, ctx.timing.watch).catch((error: unknown) => {
      if (finished) return;
      finished = true;
      clearTimeout(settleTimer);
      clearTimeout(deadline);
      controller.abort();
      reject(error);
    });
  });
}

export async function wait(ctx: Ctx, ref: string, target: WaitTarget, timeoutSeconds: number, changed = false): Promise<number> {
  const result = await waitFor(ctx, ref, target, timeoutSeconds > 0 ? timeoutSeconds * 1000 : undefined, changed);
  const item = result.item;
  const phase = item ? phaseOf(item) : undefined;
  const gate = item ? gateOf(item) : undefined;
  if (ctx.json) {
    emitJson(ctx, { ok: result.code === EXIT.ok, code: result.code, reason: result.reason, session: item?.id ?? ref, ...(phase ? { phase } : {}), ...(gate ? { gate } : {}), ...(result.inferred ? { inferred: true } : {}), waitedMs: result.waitedMs });
  } else {
    ctx.out(`${result.reason}${phase ? ` · ${PHASE_LABEL[phase]}` : ''}${gate && gate !== 'none' ? ` · 게이트 ${GATE_LABEL[gate]}` : ''}`);
  }
  return result.code;
}

// ─── read ───

export async function read(ctx: Ctx, ref: string, options: { lines?: number; raw: boolean }): Promise<number> {
  const item = await findSession(ctx, ref);
  const screen = await readScreen(ctx.client, item.id, { settleMs: ctx.timing.readSettleMs });
  if (!screen.open && screen.lines.length === 0) {
    throw new CtlError(screen.closedReason ?? '이 세션의 터미널이 열려 있지 않습니다', EXIT.failed);
  }
  const lines = pickLines(screen, options);
  if (ctx.json) {
    emitJson(ctx, { session: item.id, cols: screen.cols, rows: screen.rows, raw: options.raw, ...(screen.cli === undefined ? {} : { cli: screen.cli }), lines });
  } else {
    for (const line of lines) ctx.out(line);
  }
  return EXIT.ok;
}

// ─── status ───

export async function status(ctx: Ctx, ref: string): Promise<number> {
  const item = await findSession(ctx, ref);
  // 체크포인트·지금 변경은 세션 기록이 있을 때만 있다. 못 읽은 것은 "없음"이 아니라 "모름"으로 적는다
  const [detail, live, everyone, accounts, permission] = await Promise.all([
    ctx.client.session(item.id).then(
      (value) => ({ value }),
      (error: unknown) => ({ error: error instanceof Error ? error.message : String(error) }),
    ),
    ctx.client.liveChanges(item.id).then(
      (value) => ({ value }),
      (error: unknown) => ({ error: error instanceof Error ? error.message : String(error) }),
    ),
    // 동시 실행 알림(#1579)에만 쓴다. 못 읽으면 알림을 싣지 않는다
    sessionsOf(ctx).catch(() => undefined),
    limitAccountsOf(ctx.client),
    // 권한을 묻는 내용(ADR-386). 옛 스튜디오거나 볼 권한이 없으면 무엇을 묻는지 한 줄만 보인다
    asksPermission(item) ? ctx.client.agentActivity(item.id).then((log) => peekFor(item, log.permission), () => undefined) : undefined,
  ]);
  const concurrent = everyone && accounts ? concurrentUsageOf(item, concurrentUsage(everyone, accounts, Date.now())) : undefined;
  const checkpoints = 'value' in detail ? detail.value.checkpoints : undefined;
  const changed = 'value' in live ? live.value.files : undefined;
  const needs: string[] = [];
  if (item.attention) needs.push(`${item.attention}${item.reason ? `: ${clean(item.reason)}` : ''}`);
  if (item.terminal?.waiting && item.terminal.waiting !== 'idle') needs.push(`${item.terminal.waiting}${item.terminal.message ? `: ${clean(item.terminal.message)}` : ''}`);
  if (gateOf(item) === 'failed' && !item.attention) needs.push(`gate_failed${item.reason ? `: ${clean(item.reason)}` : ''}`);
  if (item.gateRepeat) needs.push(repeatLine(item.gateRepeat));
  if (item.changeSize) needs.push(sizeLine(item.changeSize));
  if (item.turnDenied) needs.push(`관문이 쓰기 ${item.turnDenied}건을 거절했습니다`);
  // 병합 미리 재생(알림만, 게이트·종료 코드에 영향 없음). 충돌만 확인 필요에 넣는다. 확인 못 함은 영구히 모르는 쌍이 늘 확인 필요를 채우므로 넣지 않고
  // `mergePreview` 필드와 아래 사람용 줄에만 남긴다(충돌 없음이 아니다)
  for (const conflict of item.mergePreview?.conflicts ?? []) needs.push(`세션 ${clean(conflict.peerLabel) || conflict.peer}와 합치면 충돌하는 것으로 보입니다(${conflict.total}개: ${conflict.files.map(clean).join(', ')}${conflict.total > conflict.files.length ? ' …' : ''})`);
  if (item.terminal?.draft) needs.push('입력창에 되살리지 못한 쓰다 만 글이 있습니다');
  for (const checkpoint of checkpoints ?? []) if (checkpoint.incomplete) needs.push(`체크포인트 ${checkpoint.shortSha}: ${clean(checkpoint.incomplete)}`);
  if (ctx.json) {
    emitJson(ctx, {
      ...summaryOf(item),
      ...(item.reason ? { reason: clean(item.reason) } : {}),
      gateDetail: { state: gateOf(item), checkpoints: item.gate?.checkpoints ?? 0 },
      ...(item.gateRepeat ? { gateRepeat: { count: item.gateRepeat.count, checks: clean(item.gateRepeat.checks) } } : {}),
      ...(item.changeSize ? { changeSize: { files: item.changeSize.files, lines: item.changeSize.lines, ...(item.changeSize.top ? { top: clean(item.changeSize.top) } : {}) } } : {}),
      ...(concurrent ? { concurrentUsage: { account: concurrent.accountId, running: concurrent.running.length, usedPercent: concurrent.usedPercent, ...(concurrent.resetsAt ? { resetsAt: concurrent.resetsAt } : {}), ...(concurrent.window === 'weekly' ? { window: concurrent.window } : {}) } } : {}),
      checkpoints: checkpoints === undefined ? { unknown: 'error' in detail ? detail.error : true } : checkpoints.map((entry) => ({ sha: entry.sha, shortSha: entry.shortSha, message: clean(entry.message), createdAt: entry.createdAt, files: entry.files, ...(entry.verify ? { verify: entry.verify } : {}), ...(entry.incomplete ? { incomplete: clean(entry.incomplete) } : {}) })),
      changedFiles: changed === undefined ? { unknown: 'error' in live ? live.error : true } : changed.map((entry) => ({ file: entry.file, change: entry.change, added: entry.added, removed: entry.removed })),
      ...(item.tokens ? { tokens: item.tokens } : {}),
      ...(item.costUsd === undefined ? {} : { costUsd: item.costUsd }),
      ...(item.mergePreview ? { mergePreview: item.mergePreview } : {}),
      ...(permission ? { permission } : {}),
      needsAttention: needs,
    });
    return EXIT.ok;
  }
  const phase = phaseOf(item);
  ctx.out(`세션   ${item.id} · ${clean(item.title) || '(제목 없음)'}`);
  ctx.out(`프로젝트 ${item.projectName} · ${item.backend ?? '-'}${item.model ? ` (${item.model})` : ''}`);
  if (item.branch && clean(item.branch)) ctx.out(`브랜치 ${clean(item.branch)}`);
  ctx.out(`상태   ${PHASE_LABEL[phase]} · 마지막 활동 ${ago(item.lastActivityAt)}`);
  if (item.terminal?.limitWait) ctx.out(`한도   사용 한도에 걸려 CLI가 이어 가기를 기다립니다(늦어도 ${clean(item.terminal.limitWait.until)}에 닫습니다)`);
  ctx.out(`게이트 ${GATE_LABEL[gateOf(item)]} · 체크포인트 ${item.gate?.checkpoints ?? 0}개`);
  if (checkpoints === undefined) ctx.out(`체크포인트 목록을 읽지 못했습니다(${'error' in detail ? detail.error : '모름'})`);
  else for (const entry of checkpoints.slice(-5)) ctx.out(`  ${entry.shortSha} ${clean(entry.message)}${entry.incomplete ? ` [미완: ${clean(entry.incomplete)}]` : ''}`);
  if (changed === undefined) ctx.out(`지금 변경을 읽지 못했습니다(${'error' in live ? live.error : '모름'})`);
  else {
    ctx.out(`바뀐 파일 ${changed.length}개`);
    for (const entry of changed.slice(0, 30)) ctx.out(`  ${entry.change === 'added' ? 'A' : entry.change === 'deleted' ? 'D' : 'M'} ${clean(entry.file)} (+${entry.added} -${entry.removed})`);
    if (changed.length > 30) ctx.out(`  … 외 ${changed.length - 30}개`);
  }
  if (item.tokens) ctx.out(`토큰   입력 ${item.tokens.inputTokens} · 출력 ${item.tokens.outputTokens} · 캐시 읽기 ${item.tokens.cacheReadTokens}${item.costUsd === undefined ? '' : ` · $${item.costUsd.toFixed(2)}`}`);
  if (concurrent) ctx.out(`사용량 알림: ${concurrentUsageText({ running: concurrent.running.length, usedPercent: concurrent.usedPercent, window: concurrent.window })}`);
  ctx.out(needs.length === 0 ? '확인 필요 없음' : `확인 필요 ${needs.length}건`);
  for (const line of needs) ctx.out(`  - ${line}`);
  if (permission) {
    ctx.out('허락을 기다리는 내용(답은 그 세션의 터미널에서 합니다)');
    for (const line of [...permission.lines, ...peekNotes(permission).map((note) => `(${note})`)]) ctx.out(`    ${line}`);
  }
  for (const unknown of item.mergePreview?.unknown ?? []) ctx.out(`병합 확인 못 함: 세션 ${clean(unknown.peerLabel) || unknown.peer}(${clean(unknown.reason)}) — 충돌 없음이 아닙니다`);
  return EXIT.ok;
}

// ─── stop(세션) ───

export async function stopSession(ctx: Ctx, ref: string): Promise<number> {
  const item = await findSession(ctx, ref);
  await ctx.client.stop(item.id);
  if (ctx.json) emitJson(ctx, { ok: true, session: item.id, stopped: true });
  else ctx.err('세션을 멈췄습니다(기록과 작업 복사본은 남습니다)');
  return EXIT.ok;
}

// ─── events ───

interface Seen {
  phase: Phase;
  gate: string;
  /** 같은 게이트 실패가 되풀이되는 중이었는가(#1568) */
  repeating: boolean;
  /** 크다고 알린 체크포인트의 sha(없으면 빈 글). 바뀌면 `change_size` 이벤트를 낸다(ADR-269) */
  sizeSha: string;
  /** 병합 미리 재생 요약의 지문(충돌·모름 상대와 파일 수). 바뀌면 `merge` 이벤트를 낸다 */
  merge: string;
}

/** 병합 미리 재생 요약을 이벤트 비교용 글로. 충돌도 모름도 없으면 빈 글 */
function mergeSignature(item: DeskItem): string {
  const preview = item.mergePreview;
  if (!preview) return '';
  return [...preview.conflicts.map((entry) => `c:${entry.peer}:${entry.total}`), ...preview.unknown.map((entry) => `u:${entry.peer}`)].sort().join(',');
}

export interface SessionEventLine {
  at: string;
  type: 'snapshot' | 'added' | 'phase' | 'gate' | 'gate_repeat' | 'change_size' | 'merge' | 'removed' | 'concurrent_usage';
  session: string;
  project?: string;
  title?: string;
  phase?: Phase;
  prevPhase?: Phase;
  gate?: string;
  prevGate?: string;
  /** 같은 게이트 실패가 연속으로 되풀이되어 알린 상태(#1568). 연속 하나에 한 줄이다 */
  gateRepeat?: { count: number; checks: string };
  /** 최근 체크포인트의 변경이 커서 알린 크기(ADR-269). 체크포인트 하나에 한 줄이다 */
  changeSize?: { files: number; lines: number; top?: string };
  /** concurrent_usage 이벤트의 계정(세션 하나의 일이 아니라 session은 '-'이다)과 그 내용(#1579). 문턱을 넘을 때 한 줄이다 */
  account?: string;
  concurrent?: { running: number; usedPercent: number; resetsAt?: string; window?: 'five_hour' | 'weekly' };
  /** merge 이벤트: 지금 합치면 충돌하는 상대 세션과, 확인하지 못한 상대 세션. 둘 다 비면 풀렸다 */
  conflicts?: string[];
  unknown?: string[];
}

/** 목록 두 개의 차이를 이벤트 줄로. first면 지금 있는 세션을 snapshot으로 알린다 */
export function diffEvents(previous: ReadonlyMap<string, Seen> | undefined, items: readonly DeskItem[], now: string, only?: string): { events: SessionEventLine[]; next: Map<string, Seen> } {
  const next = new Map<string, Seen>();
  const events: SessionEventLine[] = [];
  for (const item of items) {
    if (item.id.startsWith('plan:') || item.kind !== 'session') continue;
    if (only !== undefined && item.id !== only) continue;
    const phase = phaseOf(item);
    const gate = gateOf(item);
    const repeat = item.gateRepeat ? { count: item.gateRepeat.count, checks: clean(item.gateRepeat.checks) } : undefined;
    const merge = mergeSignature(item);
    const size = item.changeSize ? { files: item.changeSize.files, lines: item.changeSize.lines, ...(item.changeSize.top ? { top: clean(item.changeSize.top) } : {}) } : undefined;
    const sizeSha = size ? item.changeSize?.sha ?? `${size.files}:${size.lines}` : '';
    next.set(item.id, { phase, gate, repeating: repeat !== undefined, sizeSha, merge });
    const base = { at: now, session: item.id, project: item.projectName, title: clean(item.title) };
    const before = previous?.get(item.id);
    if (!previous) events.push({ ...base, type: 'snapshot', phase, gate });
    else if (!before) events.push({ ...base, type: 'added', phase, gate });
    else {
      if (before.phase !== phase) events.push({ ...base, type: 'phase', phase, prevPhase: before.phase, gate });
      if (before.gate !== gate) events.push({ ...base, type: 'gate', phase, gate, prevGate: before.gate });
      // 연속이 새로 시작해 알린 때 한 줄. 횟수가 늘어나는 것은 줄을 더하지 않는다
      if (repeat && !before.repeating) events.push({ ...base, type: 'gate_repeat', phase, gate, gateRepeat: repeat });
      // 새 체크포인트가 크다고 알려진 때 한 줄. 작아져 표시가 사라지는 것은 줄을 더하지 않는다
      if (size && before.sizeSha !== sizeSha) events.push({ ...base, type: 'change_size', phase, gate, changeSize: size });
      if (before.merge !== merge) events.push({ ...base, type: 'merge', phase, conflicts: (item.mergePreview?.conflicts ?? []).map((entry) => entry.peer), unknown: (item.mergePreview?.unknown ?? []).map((entry) => entry.peer) });
    }
  }
  if (previous) for (const id of previous.keys()) if (!next.has(id)) events.push({ at: now, type: 'removed', session: id });
  return { events, next };
}

/**
 * 같은 계정의 동시 실행 알림 이벤트(#1579). 계정이 새로 알릴 상태가 된 때 한 줄이다: 이미 알린 계정은 다시 내지 않고,
 * 알릴 상태에서 벗어난 계정(문턱 아래, 동시 하나, 사용량 모름·낡음)은 기억에서 빼서 다시 넘으면 다시 낸다.
 * only가 있으면 그 세션의 계정만 본다(다른 계정은 기억에도 넣지 않는다)
 */
export function concurrentEvents(previous: ReadonlySet<string>, notices: ReadonlyMap<string, ConcurrentUsage>, now: string, only: string | undefined, items: readonly DeskItem[]): { events: SessionEventLine[]; next: Set<string> } {
  const onlyItem = only === undefined ? undefined : items.find((entry) => entry.id === only);
  const wanted = only === undefined ? undefined : onlyItem ? (onlyItem.accountId ?? onlyItem.backend) : '';
  const next = new Set<string>();
  const events: SessionEventLine[] = [];
  for (const notice of notices.values()) {
    if (wanted !== undefined && notice.accountId !== wanted) continue;
    next.add(notice.accountId);
    if (previous.has(notice.accountId)) continue;
    events.push({ at: now, type: 'concurrent_usage', session: '-', account: notice.accountId, concurrent: { running: notice.running.length, usedPercent: notice.usedPercent, ...(notice.resetsAt ? { resetsAt: notice.resetsAt } : {}), ...(notice.window === 'weekly' ? { window: notice.window } : {}) } });
  }
  return { events, next };
}

export async function events(ctx: Ctx, options: { session?: string }): Promise<number> {
  const only = options.session === undefined ? undefined : (await findSession(ctx, options.session)).id;
  const controller = new AbortController();
  ctx.signal?.addEventListener('abort', () => controller.abort(), { once: true });
  if (ctx.signal?.aborted) return EXIT.ok;
  let seen: Map<string, Seen> | undefined;
  let notified = new Set<string>();
  // 사용량은 1분에 한 번만 묻는다(스튜디오가 계정마다 최소 간격을 지킨다). 못 읽으면 모름이라 알림이 없다
  let accounts: DeskAccountLimits[] | undefined;
  let accountsAt = 0;
  let asking = false;
  const refreshAccounts = (): void => {
    if (asking || Date.now() - accountsAt < 60_000) return;
    asking = true;
    void limitAccountsOf(ctx.client).then((value) => {
      accounts = value;
      accountsAt = Date.now();
      asking = false;
    });
  };
  const print = (line: SessionEventLine): void => {
    if (ctx.json) return emitJson(ctx, line);
    const label = line.phase ? PHASE_LABEL[line.phase] : '';
    const change = line.type === 'merge' ? (line.conflicts?.length ? `병합 충돌: ${line.conflicts.join(', ')}` : line.unknown?.length ? `병합 확인 못 함: ${line.unknown.join(', ')}` : '병합 충돌 없음') : line.type === 'phase' && line.prevPhase ? `${PHASE_LABEL[line.prevPhase]} → ${label}` : line.type === 'gate' ? `게이트 ${GATE_LABEL[(line.prevGate ?? 'none') as keyof typeof GATE_LABEL]} → ${GATE_LABEL[(line.gate ?? 'none') as keyof typeof GATE_LABEL]}` : line.type === 'removed' ? '목록에서 사라짐' : line.type === 'concurrent_usage' && line.concurrent ? concurrentUsageText(line.concurrent) : line.type === 'change_size' && line.changeSize ? sizeLine(line.changeSize) : line.type === 'gate_repeat' && line.gateRepeat ? `같은 게이트 실패 ${line.gateRepeat.count}번 연속${line.gateRepeat.checks ? `: ${line.gateRepeat.checks}` : ''}` : label;
    ctx.out(`${line.at}\t${line.type}\t${line.session}\t${change}${line.title ? `\t${line.title}` : ''}`);
  };
  await watchSessions(
    ctx.client,
    (items) => {
      const result = diffEvents(seen, items, new Date().toISOString(), only);
      seen = result.next;
      for (const line of result.events) print(line);
      refreshAccounts();
      const alerts = concurrentEvents(notified, accounts ? concurrentUsage(items, accounts, Date.now()) : new Map(), new Date().toISOString(), only, items);
      notified = alerts.next;
      for (const line of alerts.events) print(line);
    },
    controller.signal,
    ctx.timing.watch,
  );
  return EXIT.ok;
}

/** 오류를 종료 코드로 옮긴다. 스튜디오의 거절 메시지는 그대로 보여 준다 */
export function exitFor(error: unknown): { code: number; message: string } {
  if (error instanceof CtlError) return { code: error.code, message: error.message };
  if (error instanceof StudioRequestError) {
    if (error.status === 401) return { code: EXIT.unreachable, message: `인증이 거절됐습니다: ${error.message}` };
    if (error.status === 404) return { code: EXIT.notFound, message: error.message };
    return { code: EXIT.failed, message: error.message };
  }
  // fetch가 연결하지 못했다(스튜디오가 꺼져 있다)
  if (error instanceof TypeError) return { code: EXIT.unreachable, message: `스튜디오에 붙지 못했습니다: ${error.cause instanceof Error ? error.cause.message : error.message}. 켭니다: jangseung` };
  return { code: EXIT.failed, message: error instanceof Error ? error.message : String(error) };
}
