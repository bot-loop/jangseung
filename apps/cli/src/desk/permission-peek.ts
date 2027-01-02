/**
 * 권한을 묻는 도구가 하려는 일을 카드와 `jangseung status`에 보인다(ADR-386). 보이기만 한다: 허락과 거절은 그 세션의 터미널에서 한다.
 * 내용은 목록이 아니라 활동 기록 통로(보기 권한을 확인한다)에서 받고, 권한 표시의 시각이 같을 때만 쓴다
 */
import { cleanText, stringWidth } from './screen';
import { fg, RESET, type Theme } from './theme';
import type { ActivityWithheldView, DeskItem, PermissionPeekView } from './types';
import { wrapWords } from './widgets';

/** 서버가 더 줘도 다루는 줄 수와 줄 길이 */
const MAX_LINES = 12;
const MAX_LINE_CHARS = 400;

const WITHHELD: Record<ActivityWithheldView, string> = {
  secret: '비밀 값이 들 수 있어 내용을 보이지 않습니다',
  unknown: '내용을 확인하지 못했습니다',
  large: '내용이 너무 커서 보이지 않습니다',
};
const STRIPPED = '보이지 않는 글자가 섞여 있어 지우고 보입니다';
const MORE = '… 더 있습니다';

/** 지금 권한을 묻는 세션인가. 이때만 내용을 받는다 */
export function asksPermission(item: DeskItem): item is DeskItem & { permissionAt: string } {
  return item.terminal?.waiting === 'permission' && typeof item.permissionAt === 'string';
}

/** 받은 내용을 다룰 만한 꼴로 거른다. 지금 묻는 권한의 것이 아니거나 모르는 꼴이면 undefined */
export function peekFor(item: DeskItem, raw: unknown): PermissionPeekView | undefined {
  if (!asksPermission(item) || typeof raw !== 'object' || raw === null) return undefined;
  const { at, lines, truncated, stripped, withheld } = raw as Partial<PermissionPeekView>;
  if (at !== item.permissionAt || !Array.isArray(lines)) return undefined;
  const kept = lines.filter((line) => typeof line === 'string').slice(0, MAX_LINES);
  const clean = kept.map((line) => cleanText(line.slice(0, MAX_LINE_CHARS)).replace(/\n/g, ' '));
  const cut = truncated === true || kept.length < lines.length || kept.some((line) => line.length > MAX_LINE_CHARS);
  const why = typeof withheld === 'string' ? (Object.hasOwn(WITHHELD, withheld) ? withheld : 'unknown') : undefined;
  return { at, lines: why ? [] : clean, ...(cut ? { truncated: true } : {}), ...(stripped === true ? { stripped: true } : {}), ...(why ? { withheld: why } : {}) };
}

/** 내용 뒤에 붙이는 알림: 싣지 않은 까닭, 지운 글자, 잘림 */
export function peekNotes(peek: PermissionPeekView): string[] {
  return [...(peek.withheld ? [WITHHELD[peek.withheld]] : []), ...(peek.stripped ? [STRIPPED] : []), ...(peek.truncated ? [MORE] : [])];
}

/** 카드에 넣는 줄들(폭 width 안). 내용은 max줄까지이고 넘치면 더 있다고 적는다. 지금 줄에 이미 다 보이면 빈 배열 */
export function peekRows(item: DeskItem, raw: PermissionPeekView | undefined, width: number, theme: Theme, max: number): string[] {
  const peek = peekFor(item, raw);
  if (!peek || width <= 0) return [];
  const message = cleanText(item.terminal?.message ?? '');
  // 도구가 거절·실패했으면 지금 줄은 그 까닭을 보인다. 무엇을 묻는지부터 적는다
  const hidden = Boolean(item.now?.error);
  const alone = peek.lines.length === 1 && peekNotes(peek).length === 0;
  if (alone && !hidden && !item.turnDenied && message.endsWith(peek.lines[0]!) && stringWidth(message) + 2 <= width) return [];
  const change = peek.lines.length > 0 && peek.lines.every((line) => /^[-+] /.test(line));
  const rows = peek.lines.flatMap((line) => (change ? [clip(line, width)] : wrapWords(line, width)));
  const shown = rows.slice(0, max);
  const notes = peekNotes({ ...peek, ...(rows.length > max ? { truncated: true } : {}) });
  const color = (line: string) => (change ? `${fg(theme, line.startsWith('-') ? 'red' : 'green')}${line}${RESET}` : line);
  return [...(hidden && message ? [clip(message, width)] : []), ...shown.map(color), ...notes.map((note) => `${fg(theme, note === MORE ? 'muted' : 'yellow')}${clip(note, width)}${RESET}`)];
}

/** 폭을 넘으면 글자 사이에서 자르고 …를 붙인다(코드는 낱말 사이에서 자르면 앞부분이 너무 많이 사라진다) */
function clip(text: string, width: number): string {
  if (stringWidth(text) <= width) return text;
  let cut = '';
  for (const char of text) {
    if (stringWidth(cut + char) > width - 1) break;
    cut += char;
  }
  return `${cut}…`;
}
