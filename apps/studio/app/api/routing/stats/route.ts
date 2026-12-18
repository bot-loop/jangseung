import { requireUser } from '@/lib/server/access';
import { errorResponse, StudioError } from '@/lib/server/errors';
import { routingStats } from '@/lib/server/routing-stats';

/**
 * AI별 결과표(#821). `?projectId=`를 주면 그 프로젝트의 세션만 모은다. `?from=`(ISO 시각)을 주면 그 시각부터 받은 실행만 센다.
 * 보기는 로그인한 누구나 할 수 있다(프로젝트 토큰 보고서와 같다, ADR-040). 세션 기록을 바꾸지 않는다.
 */
export async function GET(request: Request) {
  try {
    requireUser(request.headers);
    const url = new URL(request.url);
    const projectId = url.searchParams.get('projectId')?.trim() || undefined;
    const from = url.searchParams.get('from') ?? undefined;
    if (from !== undefined && !Number.isFinite(Date.parse(from))) throw new StudioError(400, 'from은 ISO 시각이어야 합니다');
    return Response.json(await routingStats({ projectId, ...(from !== undefined ? { from } : {}) }));
  } catch (error) {
    return errorResponse(error);
  }
}
