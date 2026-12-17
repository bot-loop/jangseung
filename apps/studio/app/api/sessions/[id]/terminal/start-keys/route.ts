import { z } from 'zod';
import { authorizeSession, authorizeSessionOwner } from '@/lib/server/access';
import { errorResponse, StudioError } from '@/lib/server/errors';
import { writeStartScreenKeys } from '@/lib/server/session-terminal';
import { sessionTerminalTarget } from '@/lib/server/sessions';
import { MAX_START_KEYS } from '@/lib/server/start-screen';
import { assertTerminalAccess } from '@/lib/server/terminal-access';

const requestSchema = z.object({ keys: z.array(z.string().min(1).max(8)).min(1).max(MAX_START_KEYS) });

/**
 * CLI 시작 창(폴더 신뢰 등)에 키를 보낸다(#1873, 스크립트 제어의 `jangseung keys`). 터미널 입력(../route.ts)과 같은 검사(이 컴퓨터 주소·로컬 토큰·
 * 세션을 만든 사람)를 거친 뒤, 시작 창인지와 키 묶음은 writeStartScreenKeys가 키마다 확인한다. 확인하지 못하면 409로 거절하고 아무것도 쓰지 않는다.
 * desk·휴대폰의 터미널 입력은 이 길을 쓰지 않는다(사람은 화면을 보고 친다)
 */
export async function POST(request: Request, context: RouteContext<'/api/sessions/[id]/terminal/start-keys'>) {
  try {
    const user = await assertTerminalAccess(request.headers);
    const { id } = await context.params;
    await authorizeSession(id, user);
    sessionTerminalTarget(id);
    const parsed = requestSchema.safeParse(await request.json().catch(() => undefined));
    if (!parsed.success) throw new StudioError(400, `시작 창 키 요청이 올바르지 않습니다: ${parsed.error.issues[0]?.message ?? '형식 오류'}`);
    await authorizeSessionOwner(id, user);
    const result = await writeStartScreenKeys(id, parsed.data.keys);
    return Response.json({ ok: true, sent: result.sent });
  } catch (error) {
    return errorResponse(error);
  }
}
