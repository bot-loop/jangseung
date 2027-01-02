/**
 * 스페이스 화면(#887, #934). 맨 위에 확인 필요 줄(권한·질문·입력을 기다리거나 검증에 실패한 세션과 안 본 통과, 스페이스와 상관없이 번호),
 * 그 아래 고른 세션이 든 스페이스(프로젝트)의 세션마다 카드 하나. 카드는 왼쪽에 픽셀 그림, 오른쪽에 짧은 줄 몇 개다:
 * 머리(이름·AI·상태·"23분째"), 지금(도구와 대상 · "13초 전", 도는 도구는 "6분째", 조용하면 "⚠ 4분째 소식 없음"),
 * 할 일 막대와 남은 시간(추정)·문맥 창, 서브에이전트(각자 "4분째"), 마지막 답, 계정 한도가 80%를 넘었을 때만 경고 한 줄.
 * 고른 카드는 테두리를 강조색으로 그리고 마지막 답·나머지 서브에이전트·검증과 토큰·범위를 펼친다.
 * 화면 폭에 따라 1~2열이고, 높이가 모자라면 마지막 답, 할 일·문맥, 한도 경고 차례로 줄을 뺀다
 */
import type { DeskState } from './keys';
import { cleanText, fit, fitAnsi, stringWidth, type Rect } from './screen';
import { agentStatus, attentionKind, backendLabel, compactTokens, deniedWrites, deskSessions, deskSpaces, detailLines, gateStatus, headStatus, lastSignal, STALE_FAILURE_MS, subagentName, titleTails, toolLabel, toolLineLabel, totalTokens, type StatusBadge } from './sidebar';
import type { KittyImages } from './kitty';
import { peekRows } from './permission-peek';
import { defaultSprite, frameAt, spriteLines, subagentSprite, type Sprite } from './sprite';
import { BOLD, DEFAULT_THEME, fg, RESET, type ColorToken, type Theme } from './theme';
import type { DeskAgent, DeskItem, DeskLimits, DeskLimitWindow, PermissionPeekView } from './types';
import { badge, bar, box, contextColor, spread, statusColor, statusText, TONE_COLOR, wrapWords } from './widgets';

/** 카드 두 열을 놓는 카드 폭의 하한 */
const CARD_MIN = 52;
/** 카드 폭의 상한(넓은 화면에서 한 열일 때 막대와 글이 너무 벌어지지 않게) */
const CARD_MAX = 84;
/** 그림 자리(칸 × 줄). 카드가 넓으면 크게, 좁으면 작게 둔다. 그림은 카드 높이를 채운다(#902) */
export const ART_WIDE = { cols: 14, rows: 7 } as const;
export const ART_NARROW = { cols: 12, rows: 5 } as const;
/** 큰 그림 자리를 쓰는 카드 폭의 하한 */
const ART_WIDE_MIN = 64;

export function artSize(cardWidth: number): { cols: number; rows: number } {
  return cardWidth >= ART_WIDE_MIN ? ART_WIDE : ART_NARROW;
}
/** 고른 카드에 펼치는 줄의 상한 */
const DETAIL_MAX = 8;
/** 고른 카드에 마지막 답을 이어 펼치는 줄의 상한 */
const LAST_MORE = 2;
const WEEKDAY = ['일', '월', '화', '수', '목', '금', '토'];

/** 카드의 그림: 세션 id, AI 이름, default 차례로 찾고, 없으면 desk의 기본 그림 */
export function spriteFor(item: DeskItem, sprites: Readonly<Record<string, Sprite>> = {}): Sprite {
  return sprites[item.id] ?? (item.backend ? sprites[item.backend] : undefined) ?? sprites.default ?? defaultSprite(item.backend);
}

/** 서브에이전트 카드의 그림: 그림 폴더의 `subagent` 그림, 없으면 종류마다 색이 다른 도우미 로봇. 메인의 그림과 늘 다르다 */
export function subagentSpriteFor(type: string | undefined, sprites: Readonly<Record<string, Sprite>> = {}): Sprite {
  return sprites.subagent ?? subagentSprite(type);
}

/** 다시 차는 때: 하루 안이면 "1시간 50분 뒤", 아니면 "10/26(월) 02:00"(이 컴퓨터 시각) */
export function resetText(iso: string | undefined, now: number): string {
  if (!iso) return '';
  const at = Date.parse(iso);
  if (!Number.isFinite(at)) return '';
  const left = at - now;
  if (left <= 60_000) return '곧 다시 참';
  if (left < 86_400_000) {
    const hours = Math.floor(left / 3_600_000);
    const minutes = Math.floor((left % 3_600_000) / 60_000);
    return `${hours ? `${hours}시간 ` : ''}${minutes}분 뒤`;
  }
  const date = new Date(at);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${date.getMonth() + 1}/${date.getDate()}(${WEEKDAY[date.getDay()]}) ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** 지난 때를 "13초 전", "3분 전", "2시간 전", "4일 전"으로 */
export function agoText(iso: string | undefined, now: number): string {
  const gone = goneMs(iso, now);
  if (gone === undefined) return '';
  if (gone < 60_000) return `${Math.floor(gone / 1000)}초 전`;
  if (gone < 3_600_000) return `${Math.floor(gone / 60_000)}분 전`;
  if (gone < 86_400_000) return `${Math.floor(gone / 3_600_000)}시간 전`;
  return `${Math.floor(gone / 86_400_000)}일 전`;
}

/** 이어진 시간을 "20초째", "23분째", "1시간 4분째"로 */
export function forText(iso: string | undefined, now: number): string {
  const gone = goneMs(iso, now);
  if (gone === undefined) return '';
  return `${spanText(gone)}째`;
}

/** 띄우는 중 줄(#961). 처음 띄우면 이미지를 받느라 몇 분 걸려, 멈춘 것이 아님을 알게 경과 시간과 까닭을 적는다 */
function bootingLine(item: DeskItem, width: number, theme: Theme, now: number): string {
  const gone = goneMs(item.bootingSince, now);
  const when: Seg[] = gone === undefined ? [] : [SEP, { text: forText(item.bootingSince, now), color: 'accent' }];
  const note = '처음이면 이미지를 받느라 몇 분 걸립니다';
  // 안내는 다 들어갈 때만 붙인다. 잘린 안내는 무슨 말인지 알 수 없다
  const slow = `› 띄우는 중 · ${forText(item.bootingSince, now)} · ${note}`;
  if (gone !== undefined && gone >= 60_000 && stringWidth(slow) <= width) {
    return compose([{ text: '› 띄우는 중', color: 'muted' }, ...when, SEP, { text: note, color: 'muted', flex: true }], width, theme);
  }
  return compose([{ text: '› 샌드박스와 서비스를 띄우는 중', color: 'muted', flex: true }, ...when], width, theme);
}

export function spanText(ms: number): string {
  if (ms < 60_000) return `${Math.floor(ms / 1000)}초`;
  if (ms < 3_600_000) return `${Math.floor(ms / 60_000)}분`;
  const hours = Math.floor(ms / 3_600_000);
  const minutes = Math.floor((ms % 3_600_000) / 60_000);
  return minutes ? `${hours}시간 ${minutes}분` : `${hours}시간`;
}

export function goneMs(iso: string | undefined, now: number): number | undefined {
  if (!iso) return undefined;
  const at = Date.parse(iso);
  return Number.isFinite(at) ? Math.max(0, now - at) : undefined;
}

/** 작업 중인데 이만큼 소식이 없으면 멈춘 듯으로 본다(도구가 도는 동안은 제외) */
export const STALE_MS = 3 * 60_000;

export { toolLabel, toolLineLabel };

/**
 * 넘치는 글을 낱말 사이에서 자르고 …를 붙인다. 보이는 폭(넓은 글자는 두 칸)이 width를 넘지 않는다.
 * 자를 자리 가까이(뒤쪽 40% 안)에 빈칸이 없으면 글자 단위로 자른다
 */
export function clipWords(text: string, width: number): string {
  if (stringWidth(text) <= width) return text;
  if (width <= 1) return width === 1 ? '…' : '';
  let cut = '';
  for (const char of text) {
    if (stringWidth(cut + char) > width - 1) break;
    cut += char;
  }
  const space = cut.lastIndexOf(' ');
  if (space > 0 && stringWidth(cut.slice(0, space)) >= (width - 1) * 0.6) cut = cut.slice(0, space);
  return `${cut.trimEnd()}…`;
}

/** 한 줄의 조각. flex인 조각은 넘칠 때 뒤에서부터 낱말 경계로 줄인다 */
export interface Seg {
  text: string;
  color?: ColorToken;
  bold?: boolean;
  flex?: boolean;
}

/** 조각을 width칸 한 줄로. 넘치면 flex 조각을 뒤에서부터 줄이고, 그래도 넘치면 끝을 자른다 */
export function compose(segs: readonly Seg[], width: number, theme: Theme): string {
  const parts = segs.filter((seg) => seg.text).map((seg) => ({ ...seg }));
  let over = parts.reduce((sum, seg) => sum + stringWidth(seg.text), 0) - width;
  for (let at = parts.length - 1; at >= 0 && over > 0; at--) {
    const seg = parts[at]!;
    if (!seg.flex) continue;
    const before = stringWidth(seg.text);
    seg.text = clipWords(seg.text, Math.max(1, before - over));
    over -= before - stringWidth(seg.text);
  }
  const line = parts.map((seg) => `${seg.bold ? BOLD : ''}${seg.color ? fg(theme, seg.color) : ''}${seg.text}${seg.bold || seg.color ? RESET : ''}`).join('');
  return fitAnsi(line, width);
}

export const SEP: Seg = { text: ' · ', color: 'muted' };

// 카드 머리의 상태는 칸 머리도 같이 쓴다(#959). sidebar.ts의 headStatus
export { headStatus };

/** 끝난 요청을 게이트가 판정하지 않았다(#956). 마지막 답이 있는데 판정이 없으면 "검증하지 않음"으로 적는다. 옛 서버(gate 없음)는 모른다 */
function unverified(item: DeskItem): boolean {
  return item.gate?.state === 'none' && Boolean(item.lastMessage) && item.state !== 'working' && agentStatus(item).tone !== 'busy';
}

/** 같은 프로젝트의 다른 세션과 합치면 충돌하면 카드 줄 끝에 적는다(알림만, 상태·게이트와 무관). 확인하지 못한 것은 충돌 없음과 다르게 적는다 */
export function mergeSegs(item: DeskItem): Seg[] {
  const preview = item.mergePreview;
  if (!preview) return [];
  if (preview.conflicts.length > 0) return [SEP, { text: `병합 충돌 ${preview.conflicts.length}`, color: 'yellow' }];
  if (preview.unknown.length > 0) return [SEP, { text: `병합 확인 못 함 ${preview.unknown.length}`, color: 'muted' }];
  return [];
}

/** 사람을 기다리는 동안 이 요청에서 이미 거절된 쓰기(#959). 끝난 요청의 거절은 머리가 보인다(deniedWrites) */
function waitingDenied(item: DeskItem): Seg[] {
  const denied = item.turnDenied ?? 0;
  return denied > 0 && item.terminal?.waiting && item.terminal.waiting !== 'idle' ? [SEP, { text: `쓰기 ${denied}번 거절`, color: 'red' }] : [];
}

/** 이 세션이 지금 사람을 기다리거나 실패해 손댈 것인가(확인 필요 줄에 올린다) */
function needsAttention(item: DeskItem): boolean {
  const status = headStatus(item);
  return status.tone === 'warn' || status.tone === 'fail';
}

/** 확인 필요·다음 확인(j)에서 접는 실패의 나이: 마지막 소식이 이보다 오래된 실패·오류 */
export { STALE_FAILURE_MS };

/**
 * 오래 지나 확인 필요에서 접는 실패인가: 실패·오류이고 마지막 소식이 7일보다 오래됐다. 사람을 기다리는 것(권한·질문·입력)은
 * 접지 않고, 시각을 모르면 접지 않는다(모르면 보인다). 사이드바(지난 세션 묶음)·빠른 전환에는 그대로 있다
 */
export function staleFailure(item: DeskItem, now: number): boolean {
  if (headStatus(item).tone !== 'fail') return false;
  const last = lastSignal(item);
  return last !== undefined && now - last > STALE_FAILURE_MS;
}

/**
 * 지금 줄(#934). 기다리면 그 까닭, 검증에 실패했으면 그 까닭, 도구가 돌면 "실행 pnpm test · 6분째",
 * 끝난 도구면 "편집 a.ts · 13초 전". 작업 중인데 도구도 돌지 않고 3분 넘게 조용하면 "⚠ 4분째 소식 없음"
 */
export function nowLine(item: DeskItem, width: number, theme: Theme, now: number): string {
  const head = headStatus(item);
  const waiting = item.terminal?.waiting;
  // 기다림·실패는 머리에 이미 상태가 있으니 여기에는 까닭만 그 색으로 적는다
  if (head.tone === 'warn' && waiting && waiting !== 'idle') {
    // 기다리는 동안 도구가 거절·실패했으면 그것을 먼저 적는다(#953). 묻는 것은 확인 필요 줄에 있다
    if (item.now?.error) return errorLine(item.now, width, theme);
    // 이 요청에서 이미 쓰기가 거절됐으면 묻는 것과 함께 적는다(#959). 모르고 허락하면 막힌 쓰기가 또 막힌다
    return compose([{ text: '› ', color: statusColor(head) }, { text: item.terminal?.message ? oneLine(item.terminal.message) : '그 칸에서 답하면 이어서 합니다', color: statusColor(head), flex: true }, ...waitingDenied(item)], width, theme);
  }
  const noCheck: Seg[] = unverified(item) ? [SEP, { text: '검증하지 않음', color: 'muted' }] : [];
  if (deniedWrites(item) > 0) {
    // 쓰기가 거절된 채 끝났다(#956): 거절 까닭과, 검증하지 않았으면 그 사실
    const why = item.now?.error ?? item.reason;
    return compose([{ text: '› ', color: 'red' }, { text: why ? oneLine(why) : '쓰기가 막혀 바뀐 것이 없을 수 있습니다', color: 'red', flex: true }, ...noCheck], width, theme);
  }
  if (head.tone === 'fail' || head.label === '확인 필요') {
    return compose([{ text: '› ', color: statusColor(head) }, { text: item.reason ? oneLine(item.reason) : '세션 자세히(i)에서 까닭을 봅니다', color: statusColor(head), flex: true }], width, theme);
  }
  // 입력창에 되살리지 못한 글이 있으면 알린다. 전체 글은 세션 자세히에서 복사한다
  if (item.terminal?.draft && item.state !== 'working') {
    return compose([{ text: '› ', color: 'yellow' }, { text: `쓰다 만 글: ${oneLine(cleanText(item.terminal.draft))}`, flex: true }, SEP, { text: 'i → C 복사', color: 'muted' }], width, theme);
  }
  if (item.state === 'booting') return bootingLine(item, width, theme, now);
  const quiet = lastSignal(item);
  const stale = isStale(item, now);
  const staleSeg: Seg = { text: `⚠ ${spanText(now - (quiet ?? now))}째 소식 없음`, color: 'yellow' };
  // 검증을 통과했어도 거절된 쓰기가 있었으면 남긴다(#956). 끝난 카드의 결과 줄에 붙인다
  const settled = item.state !== 'working' && agentStatus(item).tone !== 'busy';
  const deniedSeg: Seg[] = settled && (item.turnDenied ?? 0) > 0 ? [SEP, { text: `쓰기 ${item.turnDenied}번 거절`, color: 'yellow' }] : [];
  const tail = [...deniedSeg, ...noCheck, ...mergeSegs(item)];
  // 거절·실패한 도구는 정상 진행처럼 "· 17초 전"을 붙이지 않고 까닭을 빨강으로(#953)
  if (item.now?.error) return errorLine(item.now, width, theme);
  if (item.now) {
    const what: Seg[] = [{ text: toolLabel(item.now.tool) }, ...(item.now.target ? [{ text: ` ${oneLine(item.now.target)}`, flex: true }] : [])];
    const when: Seg = item.now.running ? { text: forText(item.now.at, now), color: 'accent' } : stale ? staleSeg : { text: agoText(item.now.at, now), color: 'muted' };
    return compose([...what, SEP, when, ...tail], width, theme);
  }
  const main = item.agents?.find((agent) => agent.kind === 'main');
  if (main?.activity) return compose([{ text: oneLine(main.activity), flex: true }, ...(stale ? [SEP, staleSeg] : []), ...tail], width, theme);
  if (stale) return compose([staleSeg], width, theme);
  const since = agoText(item.lastActivityAt, now);
  return compose([{ text: since ? `마지막 활동 ${since}` : '기록 없음', color: 'muted', flex: true }, ...tail], width, theme);
}

/** 작업 중인데 도구도 돌지 않고 3분 넘게 소식이 없다(멈춘 듯) */
function isStale(item: DeskItem, now: number): boolean {
  const quiet = lastSignal(item);
  return item.state === 'working' && !item.now?.running && quiet !== undefined && now - quiet > STALE_MS;
}

/** 거절·실패한 도구 줄: "실행 pnpm test · 거절됨: …"(까닭은 빨강). 넘치면 까닭보다 대상을 먼저 줄이고, 대상을 다 줄여도 넘치면 대상을 뺀다 */
function errorLine(now: NonNullable<DeskItem['now']>, width: number, theme: Theme): string {
  const why: Seg = { text: oneLine(now.error ?? ''), color: 'red', flex: true };
  const label = toolLabel(now.tool);
  const room = width - stringWidth(label) - stringWidth(SEP.text) - stringWidth(why.text) - 1;
  const target: Seg[] = now.target && room >= 6 ? [{ text: ` ${clipWords(oneLine(now.target), room)}` }] : [];
  return compose([{ text: label }, ...target, SEP, why], width, theme);
}

/** 남은 시간을 추정하기 전에 지나야 하는 시간. 시작 몇십 초 만의 속도로 셈하면 크게 틀린다(#944) */
const REMAIN_AFTER_MS = 2 * 60_000;

/**
 * 남은 시간 추정: 작업 중(사람을 기다리거나 오류가 아님)이고, 소식이 이어지고, 요청을 시작한 지 2분이 지났고, 끝낸 할 일이 둘 이상일 때만.
 * 지금까지의 한 항목 평균 × 남은 수
 */
export function remainingText(item: DeskItem, now: number): string {
  const todos = item.todos;
  const spent = goneMs(item.workingSince, now);
  if (!todos || spent === undefined || todos.done < 2 || todos.done >= todos.total) return '';
  if (spent < REMAIN_AFTER_MS || agentStatus(item).label !== '작업 중') return '';
  // 소식이 끊겼으면 속도를 알 수 없다(#956). 그대로 셈하면 남은 시간이 계속 늘어난다
  if (isStale(item, now)) return '';
  const left = (spent / todos.done) * (todos.total - todos.done);
  if (left < 60_000) return '1분 안에 끝남(추정)';
  return `약 ${spanText(Math.round(left / 60_000) * 60_000)} 남음(추정)`;
}

/** 지금 항목을 이보다 좁게만 보일 수 있으면 빼다 */
const CURRENT_MIN = 8;

/**
 * 할 일 막대·진행·남은 시간·지금 항목, 오른쪽에 문맥 창. 좁으면 문맥은 막대 없이 %만, 지금 항목은 자리가 남을 때만 둔다.
 * 남은 시간은 지금 항목보다 먼저 자리를 받는다
 */
function progressLine(item: DeskItem, width: number, theme: Theme, now: number): string {
  let context = '';
  let contextWidth = 0;
  if (item.context) {
    const pct = Math.round(Math.max(0, Math.min(100, item.context.usedPct)));
    const barWidth = width >= 56 ? 6 : 0;
    context = `${fg(theme, 'muted')}문맥${RESET} ${barWidth ? `${bar(pct, barWidth, theme, contextColor)} ` : ''}${fg(theme, contextColor(pct))}${pct}%${RESET}`;
    contextWidth = stringWidth('문맥 ') + (barWidth ? barWidth + 1 : 0) + String(pct).length + 1;
  }
  const todos = item.todos && item.todos.total > 0 ? item.todos : undefined;
  if (!todos) return context ? fitAnsi(' '.repeat(Math.max(0, width - contextWidth)) + context, width) : '';
  const room = context ? width - contextWidth - 2 : width;
  const barWidth = room >= 36 ? 8 : 5;
  const count = `${todos.done}/${todos.total}`;
  const remain = remainingText(item, now);
  let left = room - barWidth - 1 - count.length;
  const segs: Seg[] = [];
  if (remain && left >= 3 + stringWidth(remain)) {
    segs.push(SEP, { text: remain, color: 'muted' });
    left -= 3 + stringWidth(remain);
  }
  if (todos.current && left >= CURRENT_MIN + 1) segs.unshift({ text: ` ${oneLine(todos.current)}`, flex: true });
  const line = `${bar((todos.done / todos.total) * 100, barWidth, theme, () => 'accent')} ${BOLD}${count}${RESET}${compose(segs, Math.max(0, room - barWidth - 1 - count.length), theme)}`;
  if (!context) return fitAnsi(line, width);
  return spread(line, context, width, contextWidth);
}

/** 마지막 답 한 줄. 고른 카드는 다음 줄에 이어 펼치므로 낱말 사이에서 줄을 나눈다(#944: "이 / 제"처럼 낱말을 가르지 않는다) */
function lastLine(item: DeskItem, width: number, theme: Theme, continued = false): string {
  if (!item.lastMessage) return '';
  if (continued) return `${fg(theme, 'muted')}답${RESET}${fitAnsi(lastWrapped(item, width)[0]!.slice(1), width - 1)}`;
  return compose([{ text: '답 ', color: 'muted' }, { text: oneLine(item.lastMessage), flex: true }], width, theme);
}

export function oneLine(text: string): string {
  return text.replace(/\s+/g, ' ').trim();
}

/** 고른 카드의 마지막 답을 낱말 사이에서 나눈 줄들("답 "으로 시작). 첫 줄과 이어 펼치는 두 줄까지, 넘치면 끝에 … */
function lastWrapped(item: DeskItem, width: number): string[] {
  return wrapWords(`답 ${oneLine(item.lastMessage ?? '')}`, width, 1 + LAST_MORE);
}

/** 고른 카드에 이어 펼치는 마지막 답: 첫 줄(카드 몸에 보인 것) 다음부터 두 줄까지 */
function lastMore(item: DeskItem, width: number): string[] {
  if (!item.lastMessage) return [];
  return lastWrapped(item, width).slice(1);
}

/**
 * 카드 몸에 한 줄씩 보이는 작업 중 서브에이전트의 수. 셋이면 그림이 큰 카드(7줄)에 머리·지금·서브에이전트 셋·할 일·답이 들어가고,
 * 넷부터는 고른 카드의 펼침(detailLines)이 이어 받는다. 나머지는 "외 N개"다
 */
const SUBAGENT_SHOWN = 3;

/** 작업 중인 서브에이전트가 STALE_MS보다 오래 소식이 없으면 그 시간(ms). 아니면 없다. 카드와 나무 목록이 같은 규칙을 쓴다 */
export function agentQuiet(agent: DeskAgent, now: number): number | undefined {
  if (agent.state !== 'working') return undefined;
  const quiet = goneMs(agent.lastAt, now);
  return quiet !== undefined && quiet > STALE_MS ? quiet : undefined;
}

export function subagentsOf(item: DeskItem): DeskAgent[] {
  return (item.agents ?? []).filter((agent) => agent.kind === 'subagent');
}

/** 서브에이전트 줄: 작업 중인 것을 셋까지 "↳ 종류 맡긴 일 · 도구 · 4분째"(멈춘 듯이면 그것), 나머지는 "외 N개", 다 끝났으면 한 줄 */
function subagentLines(item: DeskItem, width: number, theme: Theme, now: number, selected = false): string[] {
  const subagents = subagentsOf(item);
  if (subagents.length === 0) return [];
  const working = subagents.filter((agent) => agent.state === 'working');
  // 고른 카드는 끝난 서브에이전트를 하나씩 펼치므로 묶음 줄을 두지 않는다(같은 것을 두 번 그리지 않는다, #944)
  if (working.length === 0 && selected) return [];
  if (working.length === 0) return [compose([{ text: `↳ 서브에이전트 ${subagents.length}개 끝남`, color: 'muted' }], width, theme)];
  const lines = working.slice(0, SUBAGENT_SHOWN).map((agent) => {
    const quiet = agentQuiet(agent, now);
    const when: Seg | undefined =
      quiet !== undefined
        ? { text: `⚠ ${spanText(quiet)}째 소식 없음`, color: 'yellow' }
        : agent.startedAt
          ? { text: forText(agent.startedAt, now), color: 'muted' }
          : undefined;
    const doing = agent.tool ? toolLineLabel(agent.tool) : agent.activity;
    return compose(
      [{ text: '↳ ', color: 'accent' }, { text: subagentName(agent), flex: true }, ...(doing ? [SEP, { text: oneLine(doing), flex: true }] : []), ...(when ? [SEP, when] : [])],
      width,
      theme,
    );
  });
  // 고른 카드는 넷째부터를 펼친 줄로 하나씩 보이므로 묶음 줄을 두지 않는다(같은 것을 두 번 세지 않는다)
  if (working.length > SUBAGENT_SHOWN && !selected) lines.push(compose([{ text: `↳ 외 ${working.length - SUBAGENT_SHOWN}개 작업 중`, color: 'muted' }], width, theme));
  return lines;
}

/** 세션·개인 토큰 한도 이름. 한도를 넘으면 쓰기를 막는 한도다(구독 5시간·주간 한도와 다르다) */
const TOKEN_LIMIT_LABEL = { session: '세션', user: '개인' } as const;

/** 토큰 한도 사용 %(0~100으로 자른 정수). 사용량을 읽지 못했으면(모름) undefined */
function tokenLimitPercent(item: DeskItem): number | undefined {
  const percent = item.tokenLimit?.percent;
  return percent === undefined || !Number.isFinite(percent) ? undefined : Math.round(Math.max(0, Math.min(100, percent)));
}

/** 토큰 한도가 80%를 넘었을 때의 한 줄 경고. 구독 한도 경고와 같은 모양이다. 모르는 값(percent 없음)은 경고로 세지 않는다 */
function tokenLimitWarning(item: DeskItem, width: number, theme: Theme): string {
  const percent = tokenLimitPercent(item);
  if (!item.tokenLimit || percent === undefined || percent < 80) return '';
  const note = percent >= 100 ? '한도에 닿음' : '넘으면 쓰기를 막음';
  return compose([{ text: `⚠ ${TOKEN_LIMIT_LABEL[item.tokenLimit.kind]} 토큰 한도 ${percent}%`, color: percent >= 95 ? 'red' : 'yellow' }, SEP, { text: note, color: 'muted' as const, flex: true }], width, theme);
}

/**
 * 같은 게이트 실패가 연속으로 되풀이될 때의 한 줄(#1568). 알림만이다: 게이트는 그대로 돌고 시도 상한에 닿으면 멈춘다.
 * 검사 이름은 서버가 거른 글이어도 여기서 한 번 더 제어 문자를 거른다
 */
function gateRepeatWarning(item: DeskItem, width: number, theme: Theme): string {
  const repeat = item.gateRepeat;
  if (!repeat) return '';
  const checks = cleanText(repeat.checks).replace(/\s+/g, ' ').trim();
  return compose([{ text: `⚠ 같은 게이트 실패 ${repeat.count}번 연속`, color: 'yellow' }, SEP, { text: checks || '에이전트가 고치지 못하는 문제일 수 있음', color: 'muted' as const, flex: true }], width, theme);
}

/** 최근 체크포인트의 변경이 클 때의 한 줄(ADR-269). 알림만이다: 게이트·체크포인트는 그대로다. 파일 이름은 서버가 거른 글이어도 여기서 한 번 더 거른다 */
function changeSizeWarning(item: DeskItem, width: number, theme: Theme): string {
  const size = item.changeSize;
  if (!size) return '';
  const top = size.top ? cleanText(size.top).replace(/\s+/g, ' ').trim() : '';
  return compose([{ text: '⚠ 최근 체크포인트의 변경이 큼', color: 'yellow' }, SEP, { text: `파일 ${size.files}개 · ${size.lines}줄${top ? ` · ${top}` : ''}`, color: 'muted' as const, flex: true }], width, theme);
}

/**
 * 같은 세션에서 모델이 바뀐 것을 보았을 때의 한 줄(#1439). 바뀐 뒤 캐시를 처음부터 다시 계산한다는 사실만 적는다 —
 * 한도에 얼마나 영향을 주는지는 재지 않았으므로 말하지 않는다
 */
function modelChangeNotice(item: DeskItem, width: number, theme: Theme): string {
  if (!item.modelChange) return '';
  return compose([{ text: '모델이 바뀌어 캐시를 처음부터 다시 계산합니다', color: 'yellow', flex: true }], width, theme);
}

/**
 * 이 계정의 한도가 80%를 넘었을 때만 한 줄 경고(#934). 막대는 사용량 화면에 둔다. 구독 한도 경고가 없으면 토큰 한도 경고를 같은 자리에 보이고(#1427),
 * 그것도 없으면 모델이 바뀐 알림을 보인다(#1439). 멈춘 세션은 한도를 쓰지 않으니 구독 한도 경고(동시 실행 포함)를 붙이지 않는다(#1980)
 */
function limitWarning(limits: DeskLimits | undefined, item: DeskItem, width: number, theme: Theme, now: number): string {
  const account = item.state === 'stopped' ? undefined : limits;
  return concurrentWarning(account, width, theme, now) || subscriptionWarning(account, width, theme, now) || gateRepeatWarning(item, width, theme) || tokenLimitWarning(item, width, theme) || changeSizeWarning(item, width, theme) || modelChangeNotice(item, width, theme);
}

/**
 * 같은 계정으로 여럿이 동시에 돌고 5시간·주간 창이 문턱을 넘었을 때의 한 줄(#1579). 알림만이다: 세션 만들기·실행·게이트는 그대로다.
 * 값은 `sessionLimits`가 판정해 `concurrent`로 실어 준다(없으면 알릴 것이 없거나 사용량을 모르는 것)
 */
function concurrentWarning(limits: DeskLimits | undefined, width: number, theme: Theme, now: number): string {
  const weekly = limits?.concurrentWindow === 'weekly';
  const window = weekly ? limits?.weekly : limits?.fiveHour;
  if (!limits?.concurrent || !window) return '';
  const pct = Math.round(Math.min(100, window.usedPercent));
  const reset = resetText(window.resetsAt, now);
  const resetNote = reset === '곧 다시 참' ? '곧 초기화' : `${reset} 초기화`;
  return compose([{ text: `⚠ 같은 계정 ${limits.concurrent}개 동시 실행 · ${weekly ? '주간' : '5시간'} ${pct}%`, color: pct >= 95 ? 'red' : 'yellow' }, ...(reset ? [SEP, { text: resetNote, color: 'muted' as const, flex: true }] : [])], width, theme);
}

/** 이 계정의 구독 한도(5시간·주간)가 80%를 넘었을 때만 한 줄 경고(#934) */
function subscriptionWarning(limits: DeskLimits | undefined, width: number, theme: Theme, now: number): string {
  const windows: Array<[string, DeskLimitWindow]> = [];
  if (limits?.fiveHour) windows.push(['5시간', limits.fiveHour]);
  if (limits?.weekly) windows.push(['주간', limits.weekly]);
  const tight = windows.filter(([, window]) => window.usedPercent >= 80).sort((a, b) => b[1].usedPercent - a[1].usedPercent)[0];
  if (!tight) return '';
  const [label, window] = tight;
  const pct = Math.round(Math.min(100, window.usedPercent));
  const reset = resetText(window.resetsAt, now);
  // "다시 참"으로 끝내면 다음 줄 맨 앞의 "답"과 이어 읽혔다("다시 참 / 답 …"). 명사로 끝낸다
  const resetNote = reset === '곧 다시 참' ? '곧 초기화' : `${reset} 초기화`;
  return compose([{ text: `⚠ 이 계정 ${label} ${pct}%`, color: pct >= 95 ? 'red' : 'yellow' }, ...(reset ? [SEP, { text: resetNote, color: 'muted' as const, flex: true }] : [])], width, theme);
}

/**
 * 캐시 적중률(0~1). 상태 줄이 알린 값(메인 대화)이 있으면 그것, 없으면 세션 토큰으로 cache read / (입력 + cache read + cache write)를 계산한다.
 * 분모가 0이면 모른다(undefined) — 0%로 보이지 않는다
 */
function cacheHitRatio(item: DeskItem): number | undefined {
  const reported = item.usage?.cacheHitRatio;
  if (reported !== undefined && reported >= 0 && reported <= 1) return reported;
  const tokens = item.tokens;
  if (!tokens) return undefined;
  const denominator = tokens.inputTokens + tokens.cacheReadTokens + tokens.cacheWriteTokens;
  return denominator > 0 ? tokens.cacheReadTokens / denominator : undefined;
}

/** 한도 %의 색: 80 넘으면 노랑, 95 넘으면 빨강, 그 밑은 칠하지 않는다(글이 같은 뜻을 말한다) */
function limitColor(pct: number): ColorToken | undefined {
  return pct >= 95 ? 'red' : pct >= 80 ? 'yellow' : undefined;
}

/** 세션 사용량 한 줄에 놓을 한도 창: 초기화 시각이 지났거나 읽을 수 없으면 없다 */
function liveWindow(window: { usedPct: number; resetsAt: string } | undefined, now: number): { pct: number; reset: string } | undefined {
  if (!window || !(window.usedPct >= 0)) return undefined;
  const at = Date.parse(window.resetsAt);
  if (!Number.isFinite(at) || at <= now) return undefined;
  const reset = resetText(window.resetsAt, now);
  return { pct: Math.round(Math.min(100, window.usedPct)), reset: reset === '곧 다시 참' ? '곧' : reset };
}

/**
 * 세션 사용량 한 줄(5시간·주간 한도와 초기화까지, 캐시 적중률, 비용, 세션 시간, effort). 상태 줄이 알린 것만 보이고 없는 값은 생략한다(빈칸·0 없음).
 * 보이기만 한다 — 이 값으로 아무것도 막지 않는다. 좁으면 먼저 주간, 다음 5시간의 초기화 시각을 빼고, 그래도 넘치면 뒤에서부터 통째로 뺀다
 * (effort, 시간, 비용, 캐시, 주간 순). 5시간 한도가 마지막까지 남는다. withCost가 false면 비용을 적지 않는다(이미 다른 줄에 있다)
 */
export function usageLine(item: DeskItem, width: number, theme: Theme, now: number, options: { withCost?: boolean } = {}): string {
  const usage = item.usage;
  const five = liveWindow(usage?.fiveHour, now);
  const week = liveWindow(usage?.sevenDay, now);
  const cache = cacheHitRatio(item);
  const make = (resets: { five: boolean; week: boolean }): Seg[][] => {
    const parts: Seg[][] = [];
    const windowPart = (label: string, value: { pct: number; reset: string } | undefined, withReset: boolean) => {
      if (!value) return;
      const color = limitColor(value.pct);
      parts.push([{ text: `${label} ${value.pct}%`, ...(color ? { color } : {}) }, ...(withReset && value.reset ? [{ text: ` (${value.reset})`, color: 'muted' as const }] : [])]);
    };
    windowPart('5시간', five, resets.five);
    windowPart('주간', week, resets.week);
    if (cache !== undefined) parts.push([{ text: `캐시 ${Math.round(cache * 100)}%` }]);
    if (options.withCost !== false && usage?.costUsd !== undefined && usage.costUsd > 0) parts.push([{ text: `$${usage.costUsd.toFixed(2)}` }]);
    if (usage?.durationMs !== undefined && usage.durationMs >= 60_000) parts.push([{ text: `세션 ${Math.floor(usage.durationMs / 60_000)}분` }]);
    if (usage?.effort) parts.push([{ text: `추론 강도 ${usage.effort}` }]);
    return parts;
  };
  const widthOf = (parts: Seg[][]) => parts.flat().reduce((sum, seg) => sum + stringWidth(seg.text), 0) + 3 * Math.max(0, parts.length - 1);
  let parts = make({ five: true, week: true });
  if (parts.length === 0) return '';
  for (const resets of [{ five: true, week: false }, { five: false, week: false }]) {
    if (widthOf(parts) <= width) break;
    parts = make(resets);
  }
  while (parts.length > 1 && widthOf(parts) > width) parts.pop();
  return compose(parts.flatMap((segs, index) => (index ? [SEP, ...segs] : segs)), width, theme);
}

/** 고른 카드에 펼치는 사실: 검증·체크포인트·토큰·비용 */
function factsLine(item: DeskItem, width: number, theme: Theme): string {
  const parts: Seg[][] = [];
  const gate = gateStatus(item);
  // 통과했으면 지난 단계 수를 붙인다(#1983). 남긴 체크포인트가 없어 모르면 붙이지 않는다
  const stages = gate?.label === '통과' && item.gate?.passedStages ? ` ${item.gate.passedStages}단계` : '';
  if (gate) parts.push([{ text: '검증 ', color: 'muted' }, { text: `${gate.label}${stages}`, color: TONE_COLOR[gate.tone] }]);
  if (item.tokens && totalTokens(item.tokens) > 0) parts.push([{ text: `토큰 ${compactTokens(totalTokens(item.tokens))}` }]);
  if (item.tokenLimit) {
    // 한도 사용 %. 읽지 못했으면 0%가 아니라 "한도 ?"(모름)로 보인다
    const percent = tokenLimitPercent(item);
    const name = TOKEN_LIMIT_LABEL[item.tokenLimit.kind];
    parts.push([{ text: percent === undefined ? `${name} 한도 ?` : `${name} 한도 ${percent}%`, ...(percent === undefined ? { color: 'muted' as const } : percent >= 95 ? { color: 'red' as const } : percent >= 80 ? { color: 'yellow' as const } : {}) }]);
  }
  if (item.costUsd !== undefined && item.costUsd > 0) parts.push([{ text: `$${item.costUsd.toFixed(2)}` }]);
  if (item.gate && item.gate.checkpoints > 0) parts.push([{ text: `체크포인트 ${item.gate.checkpoints}` }]);
  // 넘치면 뒤의 것부터 통째로 뺀다(숫자를 반쯤 자르지 않는다)
  const width_ = (segs: Seg[][]) => segs.flat().reduce((sum, seg) => sum + stringWidth(seg.text), 0) + 3 * Math.max(0, segs.length - 1);
  while (parts.length > 1 && width_(parts) > width) parts.pop();
  return parts.length ? compose(parts.flatMap((segs, at) => (at ? [SEP, ...segs] : segs)), width, theme) : '';
}

/** 권한을 묻는 내용을 카드에 보이는 줄 수. 고른 카드는 서버가 준 것을 다 보인다 */
const PEEK_SHOWN = 3;
const PEEK_SELECTED = 6;

export interface CardInput {
  item: DeskItem;
  selected: boolean;
  flagged: boolean;
  /** 끝났지만 아직 보지 않은 세션(#922). 쉬는 CLI를 초록 "끝남"으로 보인다 */
  unseen?: boolean;
  slot?: number;
  /** 같은 프로젝트에 제목이 같은 세션이 있을 때 제목 뒤에 붙이는 날짜나 id(`titleTails`, #1931). 제목이 넘치면 제목을 줄이고 꼬리는 남긴다 */
  tail?: string;
  limits?: DeskLimits;
  /** 권한을 묻는 도구의 내용(ADR-386). 지금 묻는 권한의 것이 아니면 그리지 않는다 */
  permission?: PermissionPeekView;
  /** 한도 경고 줄 자리. 이 화면의 카드 하나라도 경고가 있으면 모든 카드에 둔다(#934) */
  withLimits: boolean;
  /** 할 일·문맥 줄 자리. 없으면 이 카드에 그 값이 있을 때만 둔다(#921) */
  withProgress?: boolean;
  /** 마지막 답 줄 자리. 없으면 이 카드에 마지막 답이 있을 때만 둔다 */
  withLast?: boolean;
  /** 안쪽 줄 수의 하한. 같은 줄(grid row)의 카드 높이를 맞출 때 쓴다 */
  minRows?: number;
  sprite: Sprite;
  /** 움짤의 보일 프레임 번호(없으면 첫 프레임) */
  frame?: number;
  /** 있으면 그림을 Kitty 그래픽으로 그린다(없으면 반칸 블록) */
  kitty?: KittyImages;
}

/** 카드 한 장의 줄(테두리 포함). 줄마다 정확히 width칸이다 */
export function cardLines(card: CardInput, width: number, theme: Theme = DEFAULT_THEME, now = Date.now()): string[] {
  const { item } = card;
  const art = artSize(width);
  const withProgress = card.withProgress ?? Boolean((item.todos && item.todos.total > 0) || item.context);
  const withLast = card.withLast ?? Boolean(item.lastMessage);
  const text = Math.max(1, width - 4 - art.cols - 2);
  const head = headStatus(item, card.unseen ?? false);
  // 작업 중이고 시작 시각을 알면 "작업 23분째"로 줄여 제목에 자리를 남긴다
  const running = item.state === 'working' && head.label === '작업 중' ? forText(item.workingSince, now) : '';
  const status = running ? { ...head, label: `작업 ${running}` } : head;
  const right = statusText(status, theme);
  const rightWidth = stringWidth(status.label) + 2;
  const left = compose(
    [{ text: item.title, color: 'text', bold: true, flex: true }, ...(card.tail ? [{ text: ` ${card.tail}`, color: 'muted' as const }] : []), { text: ' ' }],
    Math.max(1, text - rightWidth - 1 - stringWidth(backendLabel(item.backend)) - 2 - (card.slot ? 4 : 0) - (card.flagged ? 2 : 0)),
    theme,
  ).trimEnd();
  const title = `${left} ${badge(backendLabel(item.backend), theme)}${card.slot ? `${fg(theme, 'accent')} 칸${card.slot}${RESET}` : ''}${card.flagged ? ` ${fg(theme, 'yellow')}!${RESET}` : ''}`;
  const body = [spread(title, right, text, rightWidth), nowLine(item, text, theme, now), ...peekRows(item, card.permission, text, theme, card.selected ? PEEK_SELECTED : PEEK_SHOWN)];
  if (withProgress) body.push(progressLine(item, text, theme, now));
  const subagents = subagentLines(item, text, theme, now, card.selected);
  body.push(...subagents);
  if (card.withLimits) body.push(limitWarning(card.limits, item, text, theme, now));
  // 마지막 답은 맨 끝: 고른 카드에서 펼친 답이 바로 이어진다
  if (withLast) body.push(lastLine(item, text, theme, card.selected));
  if (card.selected) {
    // 펼친 줄은 몸 바로 뒤에 잇는다. 그림 높이까지 빈 줄로 채운 뒤에 붙이면 마지막 답이 빈 줄을 건너 이어진다(#944)
    if (withLast) body.push(...lastMore(item, text));
    // 카드 몸에 이미 보인 서브에이전트(작업 중인 앞의 둘)는 다시 그리지 않는다
    const shown = new Set(subagentsOf(item).filter((agent) => agent.state === 'working').slice(0, SUBAGENT_SHOWN).map((agent) => agent.id));
    for (const detail of detailLines({ ...item, agents: (item.agents ?? []).filter((agent) => !shown.has(agent.id)) }).slice(0, DETAIL_MAX)) {
      // 넘치면 낱말 사이에서 자른다("턴 끝 게"처럼 다음 낱말의 앞 글자를 남기지 않는다)
      let line = clipWords(detail.text, text);
      for (const tone of detail.tones) line = line.replace(tone.text, `${fg(theme, TONE_COLOR[tone.tone])}${tone.text}${RESET}`);
      body.push(line);
    }
    const facts = factsLine(item, text, theme);
    if (facts) body.push(facts);
    // 비용은 위 사실 줄에 이미 있으면 다시 적지 않는다(둘은 출처가 달라 값이 다를 수 있다)
    const usage = usageLine(item, text, theme, now, { withCost: !(item.costUsd !== undefined && item.costUsd > 0) });
    if (usage) body.push(usage);
  }
  const rows = Math.max(body.length, art.rows, card.minRows ?? 0);
  while (body.length < rows) body.push('');
  const frame = card.frame ?? 0;
  const picture = card.kitty ? card.kitty.art(card.sprite, frame, art.cols, art.rows) : spriteLines(card.sprite, art.cols, art.rows, theme, frame);
  const inner = body.map((line, row) => `${picture[row] ?? ' '.repeat(art.cols)}  ${fitAnsi(line, text)}`);
  return box(inner, width, theme, { focused: card.selected });
}

/** 확인 필요 줄에 올리는 세션 하나(#934) */
export interface NeedsYouEntry {
  item: DeskItem;
  /** deskSessions 순서의 자리(state.selected 값) */
  index: number;
  status: StatusBadge;
}

/** 숫자키로 고를 수 있는 확인 필요 항목의 상한 */
export const NEEDS_YOU_MAX = 9;

/**
 * 확인 필요(#934): 권한·질문·입력을 기다리거나 오류·검증 실패·확인 필요인 세션과, 검증을 통과했지만 아직 안 본 세션(#1980)을
 * 스페이스와 상관없이 모은다. 차례는 답 대기 → 실패 → 안 본 통과이고, 같은 정도면 받은 차례다. 스페이스 화면 맨 위에 번호를 달아 보이고 숫자키로 고른다
 */
export function needsYou(state: Pick<DeskState, 'items' | 'unseenDone'>, now: number): NeedsYouEntry[] {
  const unseen = new Set(state.unseenDone ?? []);
  return deskSessions(state.items)
    .map((item, index) => ({ item, index, status: headStatus(item) }))
    .filter((entry) => (needsAttention(entry.item) && !staleFailure(entry.item, now)) || (unseen.has(entry.item.id) && passed(entry.item)))
    .map((entry, order) => ({ entry, order, rank: entry.status.tone === 'ok' ? 2 : entry.status.tone === 'warn' && attentionKind(entry.item) ? 0 : 1 }))
    .sort((a, b) => a.rank - b.rank || a.order - b.order)
    .map(({ entry }) => entry)
    .slice(0, NEEDS_YOU_MAX);
}

/** 검증을 통과하고 끝난 세션인가 */
export function passed(item: DeskItem): boolean {
  return item.gate?.state === 'passed' && headStatus(item).tone === 'ok';
}

/** 확인 필요 줄에 한 번에 보이는 항목 수. 넘치면 "외 N개" */
const NEEDS_YOU_SHOWN = 3;

/** 스페이스 화면 맨 위의 확인 필요 줄. 없으면 빈 배열 */
function needsYouLines(state: DeskState, width: number, theme: Theme, now: number): string[] {
  const list = needsYou(state, now);
  // 사이드바와 같은 목록으로 꼬리를 만들어 같은 세션에 같은 꼬리를 붙인다(#1931)
  const tails = titleTails(deskSessions(state.items));
  const folded = deskSessions(state.items).filter((item) => needsAttention(item) && staleFailure(item, now)).length;
  const foldNote = folded > 0 ? [compose([{ text: `  7일 넘게 지난 실패 ${folded}개는 접었습니다(사이드바에 있습니다)`, color: 'muted' }], width, theme)] : [];
  if (list.length === 0) return foldNote;
  const lines = [compose([{ text: `  확인 필요 ${list.length}`, color: 'yellow', bold: true }, { text: '  숫자로 고르고 Enter로 그 칸에 열기', color: 'muted' }], width, theme)];
  for (const [at, entry] of list.slice(0, NEEDS_YOU_SHOWN).entries()) {
    const picked = entry.index === state.selected;
    // 쓰기가 거절된 채 끝난 세션은 거절 까닭을 적는다(#956)
    // 안 본 통과는 기다리는 글 대신 마지막 답을 적는다(#1980)
    const why = entry.status.tone === 'ok' ? entry.item.lastMessage : (entry.item.terminal?.message ?? entry.item.reason ?? (deniedWrites(entry.item) > 0 ? entry.item.now?.error : undefined));
    lines.push(
      compose(
        [
          { text: picked ? ' › ' : '   ', color: 'accent' },
          { text: `${at + 1}  `, color: 'accent', bold: true },
          { text: entry.item.title, bold: picked, flex: true },
          ...(tails.has(entry.item.id) ? [{ text: ` ${tails.get(entry.item.id)}`, color: 'muted' as const }] : []),
          { text: ` · ${entry.item.projectName}  `, color: 'muted' },
          { text: entry.status.label, color: statusColor(entry.status) },
          ...(entry.status.tone === 'warn' ? waitingDenied(entry.item) : []),
          ...(why ? [SEP, { text: oneLine(why), flex: true }] : []),
        ],
        width,
        theme,
      ),
    );
  }
  if (list.length > NEEDS_YOU_SHOWN) lines.push(compose([{ text: `   외 ${list.length - NEEDS_YOU_SHOWN}개 · 숫자 ${list.length === NEEDS_YOU_SHOWN + 1 ? list.length : `${NEEDS_YOU_SHOWN + 1}~${list.length}`}로 고르기`, color: 'muted' }], width, theme));
  return [...lines, ...foldNote];
}

/** 스페이스 화면에 놓일 세션들(고른 세션이 든 스페이스). 스페이스 화면이 아니어도 돌려준다 */
export function spaceItems(state: DeskState): DeskItem[] {
  const sessions = deskSessions(state.items);
  const space = deskSpaces(state.items).find((entry) => entry.sessions.includes(state.selected));
  return space ? space.sessions.map((index) => sessions[index]!) : [];
}

/** 카드에서 뺄 수 있는 줄 자리 */
interface LineSlots {
  limits: boolean;
  progress: boolean;
  last: boolean;
  peek: boolean;
}
/** 높이가 모자랄 때 줄을 빼는 차례: 마지막 답, 할 일·문맥, 한도 경고, 권한을 묻는 내용 */
const DROP_ORDER: ReadonlyArray<keyof LineSlots> = ['last', 'progress', 'limits', 'peek'];

export interface SpaceScreen {
  /** 본문 자리에 놓을 줄. 줄마다 정확히 본문 폭이다 */
  lines: string[];
  /** 화면에 보이는 카드와 그 자리(화면 좌표). 마우스로 누른 카드를 가릴 때 쓴다 */
  cards: Array<{ index: number; rect: Rect }>;
}

/** 스페이스 화면. rect는 본문 자리(칸들이 놓이던 곳)다 */
export function spaceScreen(state: DeskState, rect: Rect, now = Date.now()): SpaceScreen {
  const theme = state.theme ?? DEFAULT_THEME;
  const muted = fg(theme, 'muted');
  const sessions = deskSessions(state.items);
  const tails = titleTails(sessions);
  const lines: string[] = [];
  const cards: SpaceScreen['cards'] = [];
  const blank = ' '.repeat(rect.w);
  const space = deskSpaces(state.items).find((entry) => entry.sessions.includes(state.selected));
  if (!space) {
    lines.push(
      fit('', rect.w),
      fit('  세션이 없습니다.', rect.w),
      fit('', rect.w),
      fit('  처음이면 a 를 눌러 내 폴더를 프로젝트로 등록합니다(경로를 쓰고 Tab으로 채우고 Enter).', rect.w),
      fit('  등록한 프로젝트가 있으면 n 으로 새 요청을 보냅니다. AI의 터미널이 칸에 열리고 여기 카드가 생깁니다.', rect.w),
    );
    while (lines.length < rect.h) lines.push(blank);
    return { lines, cards };
  }
  // 확인 필요 줄(#934): 손댈 세션이 있으면 스페이스와 상관없이 맨 위에
  const needs = needsYouLines(state, rect.w, theme, now);
  if (needs.length) lines.push(...needs, blank);
  lines.push(fitAnsi(`  ${BOLD}${fg(theme, 'text')}${space.name}${RESET}  ${muted}에이전트 ${space.sessions.length}${RESET}`, rect.w), blank);

  const slotOf = new Map<string, number>();
  state.slots.forEach((id, slot) => {
    if (id && slot < state.layout) slotOf.set(id, slot + 1);
  });
  const flagged = new Set(state.flagged ?? []);
  const unseen = new Set(state.unseenDone ?? []);
  const spaceSessions = space.sessions.map((index) => sessions[index]!);
  const columns = rect.w - 2 >= CARD_MIN * 2 + 1 ? 2 : 1;
  const cardWidth = Math.min(CARD_MAX, Math.max(ART_NARROW.cols + 8, Math.floor((rect.w - 2 - (columns - 1)) / columns)));
  // 줄 자리는 스페이스의 카드 하나라도 그 값이 있으면 모든 카드에 둔다(높이를 맞춘다)
  let slots: LineSlots = {
    limits: spaceSessions.some((item) => limitWarning(state.limits?.[item.id], item, 80, theme, now) !== ''),
    progress: spaceSessions.some((item) => Boolean((item.todos && item.todos.total > 0) || item.context)),
    last: spaceSessions.some((item) => Boolean(item.lastMessage)),
    peek: spaceSessions.some((item) => state.permissions?.[item.id] !== undefined),
  };
  const draw = (with_: LineSlots, minRows: (at: number) => number, folded = false) =>
    space.sessions.map((index, at) => {
      const item = sessions[index]!;
      const slot = slotOf.get(item.id);
      const limits = state.limits?.[item.id];
      const permission = with_.peek ? state.permissions?.[item.id] : undefined;
      const sprite = spriteFor(item, state.sprites);
      const art = { frame: frameAt(sprite, state.spriteClock ?? 0), ...(state.kitty ? { kitty: state.kitty } : {}) };
      return {
        index,
        lines: cardLines(
          {
            item,
            selected: !folded && index === state.selected,
            flagged: flagged.has(item.id),
            unseen: unseen.has(item.id),
            withLimits: with_.limits,
            withProgress: with_.progress,
            withLast: with_.last,
            minRows: minRows(at),
            sprite,
            ...art,
            ...(slot ? { slot } : {}),
            ...(tails.has(item.id) ? { tail: tails.get(item.id) } : {}),
            ...(limits ? { limits } : {}),
            ...(permission ? { permission } : {}),
          },
          cardWidth,
          theme,
          now,
        ),
      };
    });
  // 같은 줄(grid row)의 카드는 높이를 맞춘다: 서브에이전트 줄 수가 카드마다 다르다
  const render = (with_: LineSlots) => {
    // 몸 줄 수는 펼치지 않은 꼴로 잰다(고른 카드의 펼친 줄로 옆 카드를 늘리지 않는다)
    const natural = draw(with_, () => 0, true).map((card) => card.lines.length - 2);
    const rowMax = (at: number) => Math.max(...natural.slice(at - (at % columns), at - (at % columns) + columns));
    return draw(with_, rowMax);
  };
  // 고른 카드가 든 줄(grid row)의 높이가 남은 자리보다 크면 낮은 순위 줄부터 뺀다. 뺀 뒤에도 높이가 그대로인 줄(그림이 더 높다)은 되살린다
  const room = rect.h - lines.length;
  const rowHeight = (with_: LineSlots) => {
    const cardsOf = render(with_);
    const at = cardsOf.findIndex((card) => card.index === state.selected);
    const start = at < 0 ? 0 : at - (at % columns);
    return Math.max(...cardsOf.slice(start, start + columns).map((card) => card.lines.length));
  };
  if (rowHeight(slots) > room) {
    const dropped: Array<keyof LineSlots> = [];
    for (const key of DROP_ORDER) {
      if (!slots[key]) continue;
      slots = { ...slots, [key]: false };
      dropped.push(key);
      if (rowHeight(slots) <= room) break;
    }
    for (const key of dropped.reverse()) {
      const back = { ...slots, [key]: true };
      if (rowHeight(back) <= Math.max(room, rowHeight(slots))) slots = back;
    }
  }
  const rendered = render(slots);
  // 카드를 줄(grid row)로 묶는다. 한 줄의 높이는 그 줄에서 가장 긴 카드다
  const gridRows: Array<typeof rendered> = [];
  for (let at = 0; at < rendered.length; at += columns) gridRows.push(rendered.slice(at, at + columns));
  const heights = gridRows.map((row) => Math.max(...row.map((card) => card.lines.length)));
  // 고른 카드가 든 줄이 보이게 위 줄을 건너뛴다
  const target = gridRows.findIndex((row) => row.some((card) => card.index === state.selected));
  let first = 0;
  const span = (from: number, to: number) => heights.slice(from, to + 1).reduce((sum, height) => sum + height, 0);
  // 카드가 다 들어가지 않으면 맨 아래 한 줄에 몇 장이 더 있는지 알린다(#944). 좁은 화면에서 한 장만 보이면 나머지가 있는지 몰랐다
  const overflow = span(0, heights.length - 1) > room;
  const limit = rect.h - (overflow ? 1 : 0);
  while (target >= 0 && first < target && span(first, target) > room - (overflow ? 1 : 0)) first++;
  for (let row = first; row < gridRows.length && lines.length < limit; row++) {
    const top = lines.length;
    for (let y = 0; y < heights[row]!; y++) {
      const parts = gridRows[row]!.map((card) => card.lines[y] ?? ' '.repeat(cardWidth));
      lines.push(fitAnsi(` ${parts.join(' ')}`, rect.w));
    }
    gridRows[row]!.forEach((card, column) => {
      cards.push({ index: card.index, rect: { x: rect.x + 1 + column * (cardWidth + 1), y: rect.y + top, w: cardWidth, h: card.lines.length } });
    });
  }
  const shown = lines.slice(0, limit);
  while (shown.length < limit) shown.push(blank);
  if (overflow) {
    const above = gridRows.slice(0, first).reduce((sum, row) => sum + row.length, 0);
    const whole = cards.filter((card) => card.rect.y + card.rect.h <= rect.y + limit).length;
    const below = rendered.length - above - whole;
    const parts = [...(above ? [`↑ 위에 카드 ${above}장`] : []), ...(below ? [`↓ 카드 ${below}장 더`] : []), '←→ 고르기'];
    shown.push(fitAnsi(`  ${muted}${parts.join(' · ')}${RESET}`, rect.w));
  }
  return { lines: shown, cards: cards.filter((card) => card.rect.y < rect.y + limit) };
}
