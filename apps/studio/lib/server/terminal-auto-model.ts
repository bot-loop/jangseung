/**
 * 모델 "자동"(`auto`) 세션의 터미널 CLI를 띄울 때 넘길 단계를 고른다(#1842, ADR-343). `claude --model auto`는 CLI가 모르는 이름이라
 * (unrecognized_model, 트러블슈팅 880) 띄울 때마다 실제 단계(haiku·sonnet·opus·fable 별칭)로 바꾼다. CLI를 띄우는 것이 새 실행 경계다.
 *
 * - 만들기의 첫 요청 글이 있으면 그 글로 고른다. 없거나 읽기만 하는 첫 요청이면 보통 만들기(sonnet)로 본다 — 한 번 띄운 CLI가 뒤이은
 *   만들기 요청도 받으므로, 질문 글의 낱말로 CLI 전체의 단계를 정하지 않는다(만들기로 보므로 haiku도 고르지 않는다).
 * - 한도는 부르는 쪽이 캐시에서 꺼내 넘긴다(사용량 API를 새로 부르지 않는다). 없으면 모름이다.
 * - 앞서 띄울 때 고른 단계가 stickiness 입력이다. 한도 압박일 때만 그 아래로 내린다.
 * 판정은 `routeCliTierWithQuota`(Rust)가 한다. 여기서는 입력을 맞추고 알림 글을 만든다
 */
import { AUTO_TIERS, routeCliTierWithQuota, type AutoTier, type QuotaInput, type QuotaRouteDecision } from '@jangseung/agent';
import { TERMINAL_READ_ONLY_MARK } from '../terminal';

/** 모델 고르기의 "자동" 값 */
export const AUTO_MODEL_ID = 'auto';

/** 세션 모델 값이 "자동"인가. CLI의 모델 이름은 대소문자를 가리지 않으므로 같은 규칙으로 본다 */
export function isAutoModel(modelId: string | undefined): boolean {
  return modelId?.trim().toLowerCase() === AUTO_MODEL_ID;
}

const TIER_LABEL: Record<AutoTier, string> = { haiku: 'Haiku', sonnet: 'Sonnet 5', opus: 'Opus', fable: 'Fable' };

export interface TerminalAutoChoice {
  tier: AutoTier;
  /** 세션 알림에 남길 글(고른 단계와 이유, 창별 사용률·여유) */
  notice: string;
  decision: QuotaRouteDecision;
}

export function chooseTerminalAutoModel(input: { initialPrompt?: string; stickyTier?: AutoTier; quota?: QuotaInput; nowMs: number }): TerminalAutoChoice {
  const prompt = input.initialPrompt !== undefined && !input.initialPrompt.startsWith(TERMINAL_READ_ONLY_MARK) ? input.initialPrompt : '';
  const decision = routeCliTierWithQuota({ prompt, intent: 'build', ...(input.stickyTier ? { stickyTier: input.stickyTier } : {}) }, input.quota, input.nowMs);
  const unknown = decision.quota.known ? '' : ` (구독 한도를 몰라 기본 규칙으로 골랐습니다: ${decision.quota.unknownReason ?? '모름'})`;
  return { tier: decision.tier, decision, notice: `모델 자동 고르기: ${TIER_LABEL[decision.tier]}로 터미널을 띄웁니다 — ${decision.reason}${unknown}` };
}

/** 저장 파일에서 읽은 "앞서 고른 단계"를 되살린다. 네 단계 이름이 아니면 없는 것으로 본다(손으로 고친 기록, 옛 판) */
export function restoreAutoTier(value: unknown): AutoTier | undefined {
  return typeof value === 'string' && (AUTO_TIERS as readonly string[]).includes(value) ? (value as AutoTier) : undefined;
}
