/**
 * 지금 변경 화면(#924)의 의견을 세션마다 남긴다. desk 설정 폴더의 desk-comments.json에 둔다(desk-state.json 옆).
 * 의견은 사람이 쓴 메모라 스튜디오로 보내지 않는다. 모양이 틀린 의견은 버리고, 깨진 파일은 저장할 때 옆으로 옮겨 두며, 세션 하나에 너무 많으면 해결한 오래된 의견부터 버린다
 */
import { pickDataPathIn } from '@jangseung/spec/data-dirs';
import { setAsideBroken, writeDurableSync } from '@jangseung/spec/durable-write';
import { mkdirSync, readFileSync } from 'node:fs';
import { dirname } from 'node:path';
import type { DeskComment } from './changes';

const FILE = 'desk-comments.json';
/** 세션 하나에 남기는 의견 수 */
const MAX_PER_SESSION = 200;

function isComment(value: unknown): value is DeskComment {
  if (!value || typeof value !== 'object') return false;
  const entry = value as Record<string, unknown>;
  return (
    typeof entry.id === 'string' &&
    typeof entry.file === 'string' &&
    typeof entry.line === 'number' &&
    (entry.side === 'new' || entry.side === 'old') &&
    typeof entry.code === 'string' &&
    typeof entry.text === 'string' &&
    typeof entry.createdAt === 'string' &&
    (entry.resolved === undefined || typeof entry.resolved === 'boolean') &&
    (entry.sentAt === undefined || typeof entry.sentAt === 'string')
  );
}

/** 파일이 없으면 빈 목록이고, 있는데 읽지 못하면 broken이다 */
function readAll(dir: string): { all: Record<string, DeskComment[]>; broken?: true } {
  let parsed: unknown;
  try {
    parsed = JSON.parse(readFileSync(pickDataPathIn(dir, FILE), 'utf8'));
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === 'ENOENT' ? { all: {} } : { all: {}, broken: true };
  }
  const sessions = parsed && typeof parsed === 'object' ? (parsed as { sessions?: unknown }).sessions : undefined;
  if (!sessions || typeof sessions !== 'object') return { all: {}, broken: true };
  const all: Record<string, DeskComment[]> = {};
  for (const [id, list] of Object.entries(sessions as Record<string, unknown>)) {
    if (Array.isArray(list)) all[id] = list.filter(isComment);
  }
  return { all };
}

export function loadComments(dir: string, sessionId: string): DeskComment[] {
  return readAll(dir).all[sessionId] ?? [];
}

/** 너무 많으면 해결한 의견을 오래된 것부터 버린다. 그래도 많으면 오래된 것부터 */
function trim(comments: readonly DeskComment[]): DeskComment[] {
  let kept = [...comments];
  const drop = (pick: (comment: DeskComment) => boolean) => {
    const order = kept.filter(pick).sort((a, b) => a.createdAt.localeCompare(b.createdAt));
    const gone = new Set(order.slice(0, Math.max(0, kept.length - MAX_PER_SESSION)).map((comment) => comment.id));
    kept = kept.filter((comment) => !gone.has(comment.id));
  };
  if (kept.length > MAX_PER_SESSION) drop((comment) => comment.resolved === true);
  if (kept.length > MAX_PER_SESSION) drop(() => true);
  return kept;
}

/** 이 세션의 의견을 바꿔 쓴다. 실패하면 던진다. 깨진 파일을 옮기고 새로 썼으면 그것을 알리는 글을 준다 */
export function saveComments(dir: string, sessionId: string, comments: readonly DeskComment[]): string | undefined {
  const { all, broken } = readAll(dir);
  if (comments.length === 0) delete all[sessionId];
  else all[sessionId] = trim(comments);
  const file = pickDataPathIn(dir, FILE);
  mkdirSync(dirname(file), { recursive: true });
  const aside = broken ? setAsideBroken(file) : undefined;
  writeDurableSync(file, `${JSON.stringify({ version: 1, sessions: all }, null, 2)}\n`);
  return aside && `전에 쓴 의견 파일이 깨져 ${aside}으로 옮기고 새로 썼습니다`;
}
