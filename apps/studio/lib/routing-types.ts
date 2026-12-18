/**
 * AI별 결과표(#821)의 형식과 화면 문구. 계산은 lib/server/routing-stats.ts가 하고, 화면은 이 파일만 가져다 쓴다.
 */

/** 요청의 작업 종류. 라우터의 복잡도·위험도 분류(classifyTask)와 같은 값이다 */
export interface TaskKind {
  complexity: 'simple' | 'normal' | 'complex';
  risk: 'normal' | 'high';
}

/** 작업 종류를 남기기 전의 옛 기록 */
export const UNKNOWN_KIND = 'unknown';
export type TaskKindKey = TaskKind | typeof UNKNOWN_KIND;

/** 시작 모델을 알 수 없는 실행(대본 실행, 모델별 사용량을 남기지 않는 러너) */
export const UNKNOWN_MODEL_LABEL = '(모름)';

export interface RoutingStatsRow {
  backend: string;
  /** 실행을 시작한 모델. 실행 중 승격했어도 시작한 모델로 묶는다 */
  model: string;
  kind: TaskKindKey;
  /** 끝까지 간 만들기 요청 수(통과·실패·오류·플랫폼 실패·바꾼 것 없음·확인 필요의 합) */
  runs: number;
  /** 게이트를 통과해 체크포인트로 남았다 */
  passed: number;
  /** 게이트가 실패로 판정했다 */
  failed: number;
  /** 실행이 오류로 끝났다(턴 상한, 러너 오류 등) */
  errors: number;
  /** b-studio 쪽(샌드박스·도커) 문제로 판정하지 못했다. AI의 성적에 넣지 않는다 */
  platformFailures: number;
  /** 바꾼 파일 없이 끝났다. 판정할 변경이 없어 통과율에 넣지 않는다 */
  noChange: number;
  /** 게이트는 통과했지만 에이전트가 요청과 확인의 어긋남을 알렸다(#666). 맞았는지 사람이 봐야 해 통과율에 넣지 않는다 */
  needsReview: number;
  /** 통과 ÷ (통과 + 실패 + 오류). 판정한 실행이 없으면 없다 */
  passRate?: number;
  /** 단가를 찾은 실행의 환산 비용 중앙값 */
  medianCostUsd?: number;
  medianDurationMs?: number;
}

/**
 * 모델별 한 줄(#1439): 터미널·대화 창을 가리지 않고 백엔드 × 모델 × 노력 단계로 묶는다. 읽기만 하는 표다.
 * 모델·노력을 모르는 실행은 모델 "(모름)"·노력 없음으로 묶는다(세션에 정해 둔 값으로 채우지 않는다)
 */
export interface RoutingModelRow {
  backend: string;
  model: string;
  /** 노력 단계. 알리지 않은 실행(터미널 CLI 포함)은 없다 */
  effort?: string;
  /** 끝까지 간 만들기 요청 수(질문·취소·진행 중은 뺀다). 플랫폼 실패·바꾼 것 없음도 들어간다 */
  runs: number;
  /** 게이트를 한 번도 실패하지 않고 통과했고 되돌려지지 않은 실행 */
  oneShot: number;
  /** 게이트를 통과해 체크포인트로 남은 실행 */
  passed: number;
  /** 게이트 실패 또는 오류로 끝난 실행(플랫폼 실패는 넣지 않는다) */
  failed: number;
  /** 변경이 되돌려진 실행 */
  reverted: number;
  /** 평균 재시도의 분모: 게이트를 거친 실행(통과·실패·오류·확인 필요) */
  judged: number;
  /** 게이트 실패 회차의 합(플랫폼 실패는 넣지 않는다) */
  retries: number;
  /** retries ÷ judged. 거친 실행이 없으면 없다 */
  averageRetries?: number;
}

/** AI × 계정 한 줄(#891, 터미널 기록 화면). 계정이 없는 세션은 그 CLI의 기본 계정이라 accountId가 없다 */
export interface RoutingAccountRow {
  backend: string;
  accountId?: string;
  runs: number;
  passed: number;
  failed: number;
  errors: number;
  /** 통과 ÷ (통과 + 실패 + 오류). 판정한 실행이 없으면 없다 */
  passRate?: number;
  /** 토큰을 아는 실행의 평균 토큰(입력·출력·캐시 합) */
  averageTokens?: number;
  /** 단가를 찾은 실행의 평균 환산 비용 */
  averageCostUsd?: number;
}

/** 게이트가 실패로 판정했거나 오류로 끝난 실행 하나(#891). 플랫폼 실패는 넣지 않는다 */
export interface RoutingFailure {
  sessionId: string;
  backend: string;
  accountId?: string;
  request: string;
  at?: string;
  outcome: 'failed' | 'errors';
}

export interface RoutingStats {
  rows: RoutingStatsRow[];
  /**
   * 표에 넣지 않은 실행. asks: 질문, unfinished: 취소·되묻기·진행 중.
   * undated: 기간을 골랐을 때 받은 시각이 없어(옛 기록) 기간 안인지 몰라 뺀 실행. 기간을 고르지 않았으면 없다
   */
  excluded: { asks: number; unfinished: number; undated?: number };
  /** 모델별 묶음(#1439). 옛 서버는 주지 않는다 */
  byModel?: RoutingModelRow[];
  /** AI × 계정별 묶음(#891). 옛 서버는 주지 않는다 */
  byAccount?: RoutingAccountRow[];
  /** 최근 실패 다섯 개, 새것부터(#891) */
  recentFailures?: RoutingFailure[];
}

/** 미리보기 옆에 보일 만큼 판정이 난 실행 수. 이보다 적으면 우연과 구별되지 않아 보이지 않는다(#827) */
export const MIN_JUDGED_FOR_HINT = 3;

/** 한 작업 종류에서 한 AI(백엔드)가 낸 결과. judged는 통과 + 실패 + 오류다 */
export interface KindRecord {
  backend: string;
  passed: number;
  judged: number;
}

function sameKind(a: TaskKindKey, b: TaskKind): boolean {
  return a !== UNKNOWN_KIND && a.complexity === b.complexity && a.risk === b.risk;
}

/**
 * 같은 작업 종류의 결과를 AI(백엔드)별로 모은다(#827). 모델이 달라도 같은 AI로 묶는다. 판정 난 실행이
 * MIN_JUDGED_FOR_HINT 이상인 AI만, 통과율이 높은 순(같으면 판정 수가 많은 순)으로 돌려준다. 고르는 데 쓰지 않고 보이기만 한다
 */
export function kindRecords(rows: readonly RoutingStatsRow[], kind: TaskKind, minJudged = MIN_JUDGED_FOR_HINT): KindRecord[] {
  const byBackend = new Map<string, KindRecord>();
  for (const row of rows) {
    if (!sameKind(row.kind, kind)) continue;
    const record = byBackend.get(row.backend) ?? { backend: row.backend, passed: 0, judged: 0 };
    record.passed += row.passed;
    record.judged += row.passed + row.failed + row.errors;
    byBackend.set(row.backend, record);
  }
  return [...byBackend.values()]
    .filter((record) => record.judged >= minJudged)
    .sort((a, b) => b.passed / b.judged - a.passed / a.judged || b.judged - a.judged || a.backend.localeCompare(b.backend));
}
