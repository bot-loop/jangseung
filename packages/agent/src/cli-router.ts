/**
 * CLI 백엔드(claude-code) 자동 모델 선택(ADR-091). ADR-047의 라우터(model-router.ts)는 가격·컨텍스트·실측 통계를 아는
 * 후보 여러 개의 점수를 매겨 고르지만, 이 프로젝트에서 로컬 Claude Code 구독에는 그런 후보 목록이 없다 — 로그인한
 * 계정의 별칭(haiku·sonnet·opus) 중 하나를 이름으로 고를 뿐이다. 그래서 이 모듈은 점수 계산이 아니라
 * "세 단계 중 하나를 고르는 규칙표"다. fable은 단가를 몰라 규칙표(`routeCliTier`)의 후보에 넣지 않는다. 구독 한도를 함께 보는
 * `routeCliTierWithQuota`(#1842)만 5시간·주간 한도 모두 여유가 넉넉할 때 복잡·위험 요청을 fable로 올린다.
 *
 * 복잡도·위험도 분류는 ADR-047이 쓰는 classifyComplexity·classifyRisk(model-router.ts)를 그대로 재사용한다 —
 * "복잡하다/위험하다"의 뜻을 두 라우터가 따로 정의하지 않는다.
 *
 * E8(계획-실행 분리, docs/experiments.md#2026-09-30-e8-계획-실행-분리)과 E9(2026-10-01)는 세션 안에서 모델을
 * 바꿀 때마다(계획 모델 ↔ 실행 모델) 프롬프트 캐시가 다시 만들어져 비용이 크게 뛰는 것을 쟀다
 * (E8-split은 단일 모델보다 성공 1건당 비용이 538% 많았다). 이 라우터는 그 결과를 반영해 매 요청 다시 계산하지 않고
 * "그대로 두는 쪽"에 기운다 — 세션 안에서 어떤 단계가 검증 게이트를 통과했으면, 읽기 전용 질문이 아닌 한
 * 뒤이은 만들기 요청에서 그 단계 아래로 내리지 않는다(stickiness).
 *
 * 단계 선택의 판정은 Rust(crates/jangseung-guard/src/cli_router.rs, ADR-191 3단계 3f)가 한다. 이 파일은 타입과 같은 이름·시그니처의 껍데기다.
 */
import { native } from '@jangseung/sandbox';
import type { RouteIntent, RoutingDecision } from './model-router';

/** 자동 선택이 고를 수 있는 단계. 낮은 인덱스가 더 싸고 빠르다. fable은 단가를 몰라 여기 없다(명시적으로 고를 때만 쓴다) */
export const CLI_TIERS = ['haiku', 'sonnet', 'opus'] as const;
export type CliTier = (typeof CLI_TIERS)[number];

export interface CliRouteRequest {
  prompt: string;
  /** 'ask' = 읽기만 하는 질문(파일을 바꾸지 않음). 'build'만 만들기 요청으로 본다 */
  intent: RouteIntent;
  /** 이 세션에서 지금까지 성공적으로 쓴 가장 높은 단계(stickiness). 없으면 이번이 첫 자동 선택이다 */
  stickyTier?: CliTier;
}

export interface CliRouteDecision {
  tier: CliTier;
  reason: string;
  /** ADR-047과 같은 분류값을 그대로 실어 대화 이벤트·관측에 남긴다 */
  complexity: RoutingDecision['complexity'];
  risk: RoutingDecision['risk'];
  /** stickiness가 이번 선택을 끌어올렸는지(화면·기록에 왜 이 단계인지 설명할 때 쓴다) */
  stuckTo: boolean;
}

/**
 * claude-code 'auto' 모델 선택(phase 1, 같은 세션 안에서만 — 백엔드를 넘나드는 전환은 phase 2).
 * 규칙:
 *  - 읽기만 하는 질문(intent === 'ask')은 항상 haiku. 구현 품질의 증거가 아니라 stickiness도 적용하지 않는다(ADR-047과 같은 원칙 — 질문 완료는 정답을 뜻하지 않는다).
 *  - 만들기 요청은 단순/보통이면 sonnet, 복잡하거나(ADR-047 COMPLEX) 위험하면(ADR-047 HIGH_RISK: 인증·결제·마이그레이션 등) opus.
 *    E9에서 Sonnet 단독이 가장 쌌고(성공 1건당 $0.233) Haiku 단독은 성공률이 떨어졌으므로(로딩에서 멈춘 화면을 못 고침),
 *    자동 선택은 만들기 요청에 haiku를 쓰지 않는다.
 *  - stickiness: 세션에서 이미 성공적으로 쓴 단계(stickyTier)가 이번에 계산한 단계보다 높으면 내리지 않는다
 *    (모델을 바꾸면 프롬프트 캐시가 새로 생겨 비용이 뛴다 — E8/E9).
 */
export function routeCliTier(request: CliRouteRequest): CliRouteDecision {
  return JSON.parse(native.routeCliTier(request.prompt, request.intent, request.stickyTier)) as CliRouteDecision;
}

/** 한도를 볼 때 자동 고르기가 쓸 수 있는 단계(#1842). fable은 한도 여유가 넉넉할 때만 고른다. 넘기는 이름은 Claude Code의 `--model` 별칭 그대로다 */
export const AUTO_TIERS = ['haiku', 'sonnet', 'opus', 'fable'] as const;
export type AutoTier = (typeof AUTO_TIERS)[number];

/** 구독 한도 창 하나(usage-limits.ts의 LimitWindow와 같은 모양). 5시간·주간만 본다 */
export interface QuotaWindowInput {
  kind: string;
  /** 0~100 */
  usedPercent: number;
  /** 초기화 시각(ISO). 없으면 여유를 모른다 */
  resetsAt?: string;
}

/** 한도를 읽는 데 성공한 때의 5시간 창 하나(#1864). 소모 속도를 재는 표본이다 */
export interface QuotaSample {
  /** 읽은 시각(ISO) */
  at: string;
  /** 0~100 */
  usedPercent: number;
  /** 그때의 초기화 시각(ISO) */
  resetsAt: string;
}

/** 고르는 순간에 새로 묻지 않고 캐시에서 꺼낸 한도. 없으면(undefined) 모름이다 */
export interface QuotaInput {
  windows: readonly QuotaWindowInput[];
  /** 읽은 시각(ISO). 없거나 30분보다 오래됐으면 모름으로 본다 */
  fetchedAt?: string;
  /**
   * 5시간 창의 표본(오래된 것부터, #1864). 마지막 표본은 windows·fetchedAt과 같은 읽기여야 한다. 없으면 소모 속도를 보지 않는다(결과에 burn 없음).
   * Rust는 마지막 `QUOTA_SAMPLE_LIMIT`개만 읽는다
   */
  fiveHourSamples?: readonly QuotaSample[];
}

/** 소모 속도 표본의 개수 상한. Rust 판정(cli_router.rs의 BURN_MAX_SAMPLES)과 같은 수다 */
export const QUOTA_SAMPLE_LIMIT = 24;

/**
 * 최근 소모 속도로 본 5시간 창(#1864). unknown 모름 · not_exhausting 속도 0(바닥나지 않음) · after_reset 초기화 뒤에 바닥(이 창에서는 바닥나지 않음) ·
 * near_reset 초기화 전 10분 안쪽에 바닥 · before_reset 초기화보다 10분 넘게 일찍 바닥(모델 고르기가 한 단계 내린다)
 */
export interface QuotaBurn {
  state: 'unknown' | 'not_exhausting' | 'after_reset' | 'near_reset' | 'before_reset';
  unknownReason?: string;
  /** 시간당 사용률(%, 소수 넷째 자리) */
  ratePerHour?: number;
  /** 이 속도면 바닥나는 시각(epoch ms) */
  exhaustsAtMs?: number;
  resetsAtMs?: number;
}

export interface QuotaRouteRequest {
  prompt: string;
  intent: RouteIntent;
  /** 이 세션에서 지금까지 성공적으로 쓴 가장 높은 단계(fable 포함) */
  stickyTier?: AutoTier;
}

export interface QuotaWindowView {
  kind: 'five_hour' | 'weekly';
  usedPercent?: number;
  /** 여유 = 남은 사용률 − 남은 시간 비율(소수 넷째 자리). 양수면 페이스보다 덜 쓴 것이다. 모르면 없다 */
  margin?: number;
  /** ok 사용률·여유를 안다, no_margin 사용률만 안다, reset_passed 초기화가 지나 쓰지 않는다, invalid 값이 틀렸다 */
  state: 'ok' | 'no_margin' | 'reset_passed' | 'invalid';
}

export interface QuotaRouteDecision {
  tier: AutoTier;
  /** 고른 까닭. 한도를 알면 창별 사용률·여유를 함께 적는다 */
  reason: string;
  complexity: RoutingDecision['complexity'];
  risk: RoutingDecision['risk'];
  stuckTo: boolean;
  /** 한도를 보지 않은 규칙표(ADR-091)의 단계 */
  base: CliTier;
  /** 한도 때문에 올렸는지 내렸는지(stickiness를 넣은 단계와 견준다) */
  adjustment: 'up' | 'down' | 'none';
  /** pressure는 지금의 압박(여유·사용률)과 바닥 예상(burn.state가 before_reset)을 합친 것이다. burn은 표본을 넘겼을 때만 있다 */
  quota: { known: boolean; unknownReason?: string; pressure: boolean; severe: boolean; windows: QuotaWindowView[]; burn?: QuotaBurn };
}

function epochMs(iso: string | undefined): number | undefined {
  if (iso === undefined) return undefined;
  const value = Date.parse(iso);
  return Number.isFinite(value) ? value : undefined;
}

/**
 * 구독 한도를 보는 자동 모델 고르기(#1842). 판정은 Rust(cli_router.rs)가 한다. 한도 값과 지금 시각을 인자로 받는 순수 함수다 —
 * 사용량 API를 부르지 않는다(부르는 쪽이 캐시된 값을 넘긴다).
 *  - 기본 단계는 `routeCliTier`(ADR-091) 그대로.
 *  - 올리기: 복잡·위험 요청이고 5시간·주간 두 창의 여유가 모두 +0.15 이상이면 fable.
 *  - 내리기: 어느 창이든 여유가 −0.10 미만이거나 사용률 85% 이상이면 한 단계(opus→sonnet, fable→opus). 95% 이상이면 만들기도 sonnet까지.
 *    압박일 때만 stickiness를 깬다. 만들기는 sonnet 아래로 가지 않고, 질문은 언제나 haiku.
 *  - 모름(값 없음·읽은 시각 없음·30분 넘음·쓸 수 있는 창 없음)이면 `routeCliTier`와 같은 단계·이유다(fable 없음).
 *  - 초기화 시각이 지난 창은 옛 값이라 쓰지 않는다.
 *  - 바닥 예상(#1864): `quota.fiveHourSamples`가 있으면 최근 소모 속도로 5시간 창이 바닥나는 때를 예상한다(`estimateFiveHourBurn`과 같은 계산).
 *    초기화보다 10분 넘게 일찍 바닥나면 압박으로 보고 한 단계 내린다(지금의 압박과 합쳐도 한 번만, 그때는 fable로 올리지 않는다).
 *    모름이면 판정·이유가 표본 없이 고른 것과 같다. "바닥나지 않음"은 지금의 내리기를 풀지 않는다.
 */
export function routeCliTierWithQuota(request: QuotaRouteRequest, quota: QuotaInput | undefined, nowMs: number): QuotaRouteDecision {
  const quotaJson = quota === undefined ? undefined : quotaToJson(quota);
  return JSON.parse(native.routeCliTierWithQuota(request.prompt, request.intent, request.stickyTier, quotaJson, nowMs)) as QuotaRouteDecision;
}

/** 한도 값을 Rust 입력으로. 읽지 못하는 시각은 null(Rust가 모름으로 본다) */
function quotaToJson(quota: QuotaInput): string {
  return JSON.stringify({
    windows: quota.windows.map((window) => ({ kind: window.kind, usedPercent: window.usedPercent, resetsAtMs: epochMs(window.resetsAt) ?? null })),
    fetchedAtMs: epochMs(quota.fetchedAt) ?? null,
    ...(quota.fiveHourSamples !== undefined
      ? { fiveHourSamples: quota.fiveHourSamples.map((sample) => ({ atMs: epochMs(sample.at) ?? null, usedPercent: sample.usedPercent, resetsAtMs: epochMs(sample.resetsAt) ?? null })) }
      : {}),
  });
}

/**
 * 5시간 창이 최근 소모 속도로 바닥나는 때(#1864). 사용량 카드가 쓴다. 모델 고르기(`routeCliTierWithQuota`)의 `quota.burn`과 같은 Rust 계산·같은 입력이다.
 *  - 같은 주기의 표본만 쓴다(초기화 시각이 1분 넘게 달라졌거나 사용률이 줄었으면 그 앞은 버린다). 시각이 같거나 거꾸로 간 표본에서도 끊는다.
 *  - 속도 = 최근 60분 안의 가장 이른 표본과 마지막 표본의 사용률 차이 / 시간. 표본 둘 미만·간격 15분 미만·틀린 값·한도 모름이면 모름.
 *  - 바닥 예상 = 마지막 표본 시각 + 남은 사용률 / 속도. 속도가 0이면 바닥나지 않음.
 */
export function estimateFiveHourBurn(quota: QuotaInput, nowMs: number): QuotaBurn {
  return JSON.parse(native.estimateFiveHourBurn(quotaToJson(quota), nowMs)) as QuotaBurn;
}
