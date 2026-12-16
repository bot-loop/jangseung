//! claude-code 자동 모델 선택의 규칙표(ADR-191 3단계 3f). 옛 `packages/agent/src/cli-router.ts`의 판정.
//! 복잡도·위험도 분류는 `model_router`의 것을 그대로 쓴다.

use crate::js;
use crate::js_json::{self, JsValue};
use crate::model_router::{classify_complexity, classify_risk, estimate_tokens};

/// 자동 선택이 고를 수 있는 단계. 낮은 인덱스가 더 싸고 빠르다
pub const CLI_TIERS: [&str; 3] = ["haiku", "sonnet", "opus"];

/// `CLI_TIERS.indexOf(tier)`. 모르는 값은 -1
fn tier_index(tier: &str) -> i32 {
    CLI_TIERS
        .iter()
        .position(|t| *t == tier)
        .map_or(-1, |i| i as i32)
}

pub fn tier_label(tier: &str) -> Option<&'static str> {
    match tier {
        "haiku" => Some("Haiku"),
        "sonnet" => Some("Sonnet 5"),
        "opus" => Some("Opus"),
        _ => None,
    }
}

/// ADR-091 규칙표가 고른 단계와 그 까닭
struct BaseRoute {
    tier: &'static str,
    reason: String,
    complexity: &'static str,
    risk: &'static str,
    stuck: bool,
}

fn decide(prompt: &str, intent: &str, sticky_tier: Option<&str>) -> Result<BaseRoute, String> {
    let prompt = js::trim(prompt);
    if prompt.is_empty() {
        return Err("라우팅할 요청을 입력하세요".into());
    }
    let input_tokens = estimate_tokens(prompt);
    let complexity = classify_complexity(prompt, input_tokens);
    let risk = classify_risk(prompt);

    if intent == "ask" {
        return Ok(BaseRoute {
            tier: "haiku",
            reason: "읽기만 하는 질문이라 가장 가벼운 모델로 답합니다".into(),
            complexity,
            risk,
            stuck: false,
        });
    }

    let escalated = risk == "high" || complexity == "complex";
    let natural = if escalated { "opus" } else { "sonnet" };
    let natural_reason = if risk == "high" {
        "인증·결제·마이그레이션 등 위험 신호가 있어"
    } else if complexity == "complex" {
        "요청이 복잡해"
    } else {
        "단순한 만들기 요청이라"
    };
    let label = |t: &str| tier_label(t).unwrap_or("");

    if let Some(sticky) = sticky_tier.filter(|s| !s.is_empty()) {
        if tier_index(sticky) > tier_index(natural) {
            let tier = CLI_TIERS[tier_index(sticky) as usize];
            return Ok(BaseRoute {
                tier,
                reason: format!("이 세션에서 이미 {}로 성공했어 그대로 유지합니다(모델을 바꾸면 캐시가 새로 생겨 비용이 늘어납니다)", label(sticky)),
                complexity,
                risk,
                stuck: true,
            });
        }
    }
    Ok(BaseRoute {
        tier: natural,
        reason: format!("{natural_reason} {}을 선택합니다", label(natural)),
        complexity,
        risk,
        stuck: false,
    })
}

/// `routeCliTier`. 결과는 `{tier, reason, complexity, risk, stuckTo}` JSON
pub fn route_cli_tier(
    prompt: &str,
    intent: &str,
    sticky_tier: Option<&str>,
) -> Result<String, String> {
    let base = decide(prompt, intent, sticky_tier)?;
    Ok(js_json::to_native(&js_json::object(vec![
        ("tier", Some(JsValue::str(base.tier))),
        ("reason", Some(JsValue::str(base.reason))),
        ("complexity", Some(JsValue::str(base.complexity))),
        ("risk", Some(JsValue::str(base.risk))),
        ("stuckTo", Some(JsValue::Bool(base.stuck))),
    ])))
}

// ── 구독 한도를 보는 자동 고르기(#1842, ADR-343)

/// 한도를 볼 때 자동 고르기가 쓸 수 있는 단계. fable은 한도 여유가 넉넉할 때만 고른다
pub const AUTO_TIERS: [&str; 4] = ["haiku", "sonnet", "opus", "fable"];
/// 두 창 모두 여유가 이 값 이상이면(경계 포함) 복잡·위험 요청을 fable로 올린다
pub const UPGRADE_MARGIN: f64 = 0.15;
/// 어느 창이든 여유가 이 값보다 작으면(경계 제외) 한 단계 내린다
pub const DOWNGRADE_MARGIN: f64 = -0.10;
/// 어느 창이든 사용률이 이 값 이상이면 한 단계 내린다
pub const PRESSURE_USED: f64 = 85.0;
/// 어느 창이든 사용률이 이 값 이상이면 만들기도 sonnet까지만 쓴다
pub const SEVERE_USED: f64 = 95.0;
/// 이보다 오래 전에 읽은 한도 값은 모름으로 본다(사용량 캐시가 묻는 간격 10분의 세 배)
pub const QUOTA_MAX_AGE_MS: f64 = 30.0 * 60_000.0;
const FIVE_HOUR_MS: f64 = 5.0 * 60.0 * 60_000.0;
const WEEK_MS: f64 = 7.0 * 24.0 * 60.0 * 60_000.0;
const HOUR_MS: f64 = 60.0 * 60_000.0;

// ── 최근 소모 속도로 5시간 창이 바닥나는 때(#1864). 주간 창은 예상하지 않는다(몇 시간의 속도를 며칠로 늘리면 틀린다)

/// 소모 속도 표본의 개수 상한. 입력 배열이 더 길면 마지막 이만큼만 남기며 읽는다(사용량 캐시도 같은 수만 쌓는다)
pub const BURN_MAX_SAMPLES: usize = 24;
/// 속도를 재는 구간: 지금부터 이만큼 안의 가장 이른 표본과 마지막 표본(경계 포함)
pub const BURN_LOOKBACK_MS: f64 = 60.0 * 60_000.0;
/// 두 표본의 간격이 이보다 짧으면(경계 제외) 속도를 모른다
pub const BURN_MIN_SPAN_MS: f64 = 15.0 * 60_000.0;
/// 바닥 예상이 초기화보다 이만큼 넘게(경계 제외) 이르면 압박이다
pub const BURN_EXHAUST_LEAD_MS: f64 = 10.0 * 60_000.0;
/// 초기화 시각이 이만큼 안에서(경계 포함) 흔들리면 같은 주기로 본다. 주기가 바뀌면 초기화 시각은 시간 단위로 움직인다
pub const BURN_SAME_RESET_MS: f64 = 60_000.0;

/// 한도를 보는 고르기의 규칙표 단계. 요청 글이 비었으면(터미널을 첫 요청 없이 띄움) 오류 대신 보통 만들기로 본다: sonnet(stickiness는 그대로)
fn decide_or_empty(prompt: &str, intent: &str, sticky_tier: Option<&str>) -> Result<BaseRoute, String> {
    if !js::trim(prompt).is_empty() {
        return decide(prompt, intent, sticky_tier);
    }
    if let Some(sticky) = sticky_tier.filter(|s| !s.is_empty()) {
        if tier_index(sticky) > tier_index("sonnet") {
            let tier = CLI_TIERS[tier_index(sticky) as usize];
            return Ok(BaseRoute {
                tier,
                reason: format!("이 세션에서 이미 {}로 성공했어 그대로 유지합니다(모델을 바꾸면 캐시가 새로 생겨 비용이 늘어납니다)", tier_label(tier).unwrap_or("")),
                complexity: "normal",
                risk: "normal",
                stuck: true,
            });
        }
    }
    Ok(BaseRoute { tier: "sonnet", reason: "첫 요청이 없어 보통 만들기로 보고 Sonnet 5을 선택합니다".into(), complexity: "normal", risk: "normal", stuck: false })
}

fn auto_index(tier: &str) -> Option<usize> {
    AUTO_TIERS.iter().position(|t| *t == tier)
}

fn auto_label(tier: &str) -> &'static str {
    match tier {
        "fable" => "Fable",
        other => tier_label(other).unwrap_or(""),
    }
}

#[derive(serde::Deserialize)]
struct QuotaWindowInput {
    kind: String,
    #[serde(rename = "usedPercent")]
    used_percent: Option<f64>,
    #[serde(rename = "resetsAtMs")]
    resets_at_ms: Option<f64>,
}

#[derive(serde::Deserialize)]
struct QuotaInput {
    windows: Vec<QuotaWindowInput>,
    #[serde(rename = "fetchedAtMs")]
    fetched_at_ms: Option<f64>,
    /// 5시간 창의 표본(오래된 것부터). 없으면 소모 속도를 보지 않고 결과에 `burn`도 싣지 않는다
    #[serde(rename = "fiveHourSamples", default, deserialize_with = "capped_samples")]
    five_hour_samples: Option<Vec<SampleInput>>,
}

/// 한도를 읽은 때의 5시간 창 하나. 값이 없거나 틀리면 그 표본 묶음 전체가 모름이다
#[derive(serde::Deserialize)]
struct SampleInput {
    #[serde(rename = "atMs", default)]
    at_ms: Option<f64>,
    #[serde(rename = "usedPercent", default)]
    used_percent: Option<f64>,
    #[serde(rename = "resetsAtMs", default)]
    resets_at_ms: Option<f64>,
}

/// 표본 배열을 읽으며 마지막 `BURN_MAX_SAMPLES`개만 남긴다. 상한을 다 읽은 뒤에 자르지 않는다: 긴 배열도 이만큼보다 많이 쥐지 않는다
fn capped_samples<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<SampleInput>>, D::Error> {
    struct Capped;
    impl<'de> serde::de::Visitor<'de> for Capped {
        type Value = Option<Vec<SampleInput>>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("표본 배열")
        }
        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D2: serde::Deserializer<'de>>(self, deserializer: D2) -> Result<Self::Value, D2::Error> {
            deserializer.deserialize_seq(Capped)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut kept = std::collections::VecDeque::with_capacity(BURN_MAX_SAMPLES);
            while let Some(sample) = seq.next_element::<SampleInput>()? {
                if kept.len() == BURN_MAX_SAMPLES {
                    kept.pop_front();
                }
                kept.push_back(sample);
            }
            Ok(Some(kept.into()))
        }
    }
    deserializer.deserialize_option(Capped)
}

/// 창 하나를 읽은 결과. state: ok(사용률·여유를 안다) · no_margin(사용률만 안다: 초기화 시각이 없거나 창 길이보다 멀다) ·
/// reset_passed(초기화가 지나 옛 값이다, 쓰지 않는다) · invalid(사용률이 0~100이 아니다)
struct WindowView {
    kind: &'static str,
    used: Option<f64>,
    margin: Option<f64>,
    state: &'static str,
    /// 초기화 시각(ms). state가 ok일 때만 있다
    resets_at: Option<f64>,
}

/// 소수 넷째 자리로 반올림한다. 0.65 − 0.5가 0.15000000000000002가 되는 것처럼 경계에서 떠돌이 소수가 판정을 가르지 않게 한다
fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn read_window(kind: &'static str, input: &QuotaWindowInput, now_ms: f64) -> WindowView {
    let length = if kind == "five_hour" { FIVE_HOUR_MS } else { WEEK_MS };
    let used = match input.used_percent {
        Some(used) if used.is_finite() && (0.0..=100.0).contains(&used) => used,
        _ => return WindowView { kind, used: None, margin: None, state: "invalid", resets_at: None },
    };
    let Some(resets_at) = input.resets_at_ms.filter(|value| value.is_finite()) else {
        return WindowView { kind, used: Some(used), margin: None, state: "no_margin", resets_at: None };
    };
    let left = resets_at - now_ms;
    if left <= 0.0 {
        return WindowView { kind, used: Some(used), margin: None, state: "reset_passed", resets_at: None };
    }
    if left > length {
        return WindowView { kind, used: Some(used), margin: None, state: "no_margin", resets_at: None };
    }
    // 여유 = 남은 사용률 − 남은 시간 비율. 양수면 페이스보다 덜 쓴 것이다
    let margin = round4((1.0 - used / 100.0) - left / length);
    WindowView { kind, used: Some(used), margin: Some(margin), state: "ok", resets_at: Some(resets_at) }
}

/// 쓸 수 있는 사용률(초기화가 지나지 않은 창의 것)
fn live_used(window: &WindowView) -> Option<f64> {
    match window.state {
        "ok" | "no_margin" => window.used,
        _ => None,
    }
}

fn format_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    format!("{rounded}")
}

fn window_summary(window: &WindowView) -> String {
    let name = if window.kind == "five_hour" { "5시간" } else { "주간" };
    match window.state {
        "ok" => format!("{name} 사용 {}%·여유 {:+.2}", format_number(window.used.unwrap_or(0.0)), window.margin.unwrap_or(0.0)),
        "no_margin" => format!("{name} 사용 {}%·여유 모름", format_number(window.used.unwrap_or(0.0))),
        "reset_passed" => format!("{name} 초기화 지남"),
        _ => format!("{name} 값 모름"),
    }
}

/// 한도 값을 읽은 결과: 5시간·주간 창(같은 종류가 둘이면 앞의 것)과 모르는 까닭(알면 없음)
struct QuotaView {
    windows: Vec<WindowView>,
    unknown_reason: Option<&'static str>,
}

fn read_quota(quota: Option<&QuotaInput>, now_ms: f64) -> QuotaView {
    let mut windows: Vec<WindowView> = Vec::new();
    let unknown_reason = match quota {
        None => Some("한도 값이 없습니다"),
        Some(_) if !now_ms.is_finite() => Some("지금 시각을 모릅니다"),
        Some(input) => {
            for kind in ["five_hour", "weekly"] {
                if let Some(window) = input.windows.iter().find(|window| window.kind == kind) {
                    windows.push(read_window(kind, window, now_ms));
                }
            }
            match input.fetched_at_ms.filter(|value| value.is_finite()) {
                None => Some("한도를 읽은 시각을 모릅니다"),
                Some(fetched) if now_ms - fetched > QUOTA_MAX_AGE_MS => Some("한도 값을 읽은 지 30분이 넘었습니다"),
                Some(_) if !windows.iter().any(|window| live_used(window).is_some()) => Some("쓸 수 있는 한도 창이 없습니다"),
                Some(_) => None,
            }
        }
    };
    QuotaView { windows, unknown_reason }
}

/// 5시간 창의 소모 속도 판정. state: unknown(모름) · not_exhausting(속도 0, 바닥나지 않음) · after_reset(초기화 뒤에 바닥, 이 창에서는 바닥나지 않음) ·
/// near_reset(초기화 전 10분 안쪽에 바닥) · before_reset(초기화보다 10분 넘게 일찍 바닥, 압박)
struct Burn {
    state: &'static str,
    unknown_reason: Option<&'static str>,
    /// 시간당 사용률(%)
    rate_per_hour: Option<f64>,
    exhausts_at: Option<f64>,
    resets_at: Option<f64>,
}

impl Burn {
    fn unknown(reason: &'static str) -> Burn {
        Burn { state: "unknown", unknown_reason: Some(reason), rate_per_hour: None, exhausts_at: None, resets_at: None }
    }
}

/// 표본 하나를 읽는다. 값이 없거나, 사용률이 0~100이 아니거나, 지금보다 뒤에 읽었거나, 초기화 뒤에 읽었거나, 초기화가 창 길이보다 멀면 틀린 값이다
fn read_sample(sample: &SampleInput, now_ms: f64) -> Option<(f64, f64, f64)> {
    let at = sample.at_ms.filter(|value| value.is_finite())?;
    let used = sample.used_percent.filter(|value| value.is_finite() && (0.0..=100.0).contains(value))?;
    let resets = sample.resets_at_ms.filter(|value| value.is_finite())?;
    if at > now_ms || at >= resets || resets - at > FIVE_HOUR_MS {
        return None;
    }
    Some((at, used, resets))
}

/// 최근 소모 속도로 5시간 창이 바닥나는 때를 예상한다(#1864). 모르는 입력은 모두 모름이다 — 모름은 판정을 바꾸지 않는다.
/// 마지막 표본은 지금 한도 값(같은 읽기)과 같아야 한다: 읽은 시각·사용률·초기화 시각이 하나라도 다르면 모름
fn estimate_burn(samples: &[SampleInput], quota: &QuotaInput, view: &QuotaView, now_ms: f64) -> Burn {
    if let Some(reason) = view.unknown_reason {
        return Burn::unknown(reason);
    }
    let Some(five) = view.windows.iter().find(|window| window.kind == "five_hour" && window.state == "ok") else {
        return Burn::unknown("5시간 창의 사용률·초기화 시각을 쓸 수 없습니다");
    };
    let (Some(five_used), Some(five_resets), Some(fetched)) = (five.used, five.resets_at, quota.fetched_at_ms) else {
        return Burn::unknown("5시간 창의 사용률·초기화 시각을 쓸 수 없습니다");
    };
    let mut read: Vec<(f64, f64, f64)> = Vec::with_capacity(samples.len());
    for sample in samples {
        match read_sample(sample, now_ms) {
            Some(value) => read.push(value),
            None => return Burn::unknown("표본 값이 틀렸습니다"),
        }
    }
    let Some(&(last_at, last_used, last_resets)) = read.last() else {
        return Burn::unknown("표본이 둘보다 적습니다");
    };
    if last_at != fetched || last_used != five_used || last_resets != five_resets {
        return Burn::unknown("마지막 표본이 지금 한도 값과 맞지 않습니다");
    }
    // 같은 주기의 표본만: 마지막에서 거꾸로 가며, 시각이 앞서고(같거나 거꾸로 간 시각에서 끊는다) 사용률이 늘지 않았고 초기화 시각이 같은 동안
    let since = now_ms - BURN_LOOKBACK_MS;
    let mut earliest = (last_at, last_used);
    let mut count = 1;
    let mut next = (last_at, last_used);
    for &(at, used, resets) in read.iter().rev().skip(1) {
        if at >= next.0 || used > next.1 || (resets - last_resets).abs() > BURN_SAME_RESET_MS {
            break;
        }
        next = (at, used);
        if at < since {
            break;
        }
        earliest = (at, used);
        count += 1;
    }
    if count < 2 {
        return Burn::unknown("표본이 둘보다 적습니다");
    }
    let span = last_at - earliest.0;
    if span < BURN_MIN_SPAN_MS {
        return Burn::unknown("표본 간격이 15분보다 짧습니다");
    }
    let delta = last_used - earliest.1;
    if delta <= 0.0 {
        return Burn { state: "not_exhausting", unknown_reason: None, rate_per_hour: Some(0.0), exhausts_at: None, resets_at: Some(five_resets) };
    }
    let rate_per_hour = delta / span * HOUR_MS;
    let exhausts_at = last_at + (100.0 - last_used) * span / delta;
    let lead = five_resets - exhausts_at;
    let state = if lead > BURN_EXHAUST_LEAD_MS {
        "before_reset"
    } else if lead > 0.0 {
        "near_reset"
    } else {
        "after_reset"
    };
    Burn { state, unknown_reason: None, rate_per_hour: Some(rate_per_hour), exhausts_at: Some(exhausts_at), resets_at: Some(five_resets) }
}

/// "1시간 39분", "21분". 분 아래는 버린다
fn duration_text(ms: f64) -> String {
    let minutes = (ms.max(0.0) / 60_000.0).floor() as i64;
    match (minutes / 60, minutes % 60) {
        (0, minute) => format!("{minute}분"),
        (hour, 0) => format!("{hour}시간"),
        (hour, minute) => format!("{hour}시간 {minute}분"),
    }
}

/// 고른 이유에 붙이는 소모 속도. 모름이면 없다(이유 글이 지금 판정과 같게)
fn burn_summary(burn: &Burn, now_ms: f64) -> Option<String> {
    let rate = format_number(burn.rate_per_hour?);
    match (burn.state, burn.exhausts_at, burn.resets_at) {
        ("not_exhausting", _, _) => Some(format!("5시간 소모 시간당 {rate}%·바닥나지 않음")),
        ("after_reset", _, _) => Some(format!("5시간 소모 시간당 {rate}%·초기화 전에 바닥나지 않음")),
        (_, Some(exhausts), Some(resets)) => Some(format!(
            "5시간 소모 시간당 {rate}%·이 속도면 {} 뒤 바닥(초기화 {} 전)",
            duration_text(exhausts - now_ms),
            duration_text(resets - exhausts)
        )),
        _ => None,
    }
}

fn burn_value(burn: &Burn) -> JsValue {
    js_json::object(vec![
        ("state", Some(JsValue::str(burn.state))),
        ("unknownReason", burn.unknown_reason.map(JsValue::str)),
        ("ratePerHour", burn.rate_per_hour.map(|rate| JsValue::Num(round4(rate)))),
        ("exhaustsAtMs", burn.exhausts_at.map(|at| JsValue::Num(at.round()))),
        ("resetsAtMs", burn.resets_at.map(JsValue::Num)),
    ])
}

fn parse_quota(quota_json: Option<&str>) -> Result<Option<QuotaInput>, String> {
    match quota_json.filter(|text| !text.is_empty() && *text != "null") {
        Some(text) => Ok(Some(serde_json::from_str(text).map_err(|error| format!("한도 값을 읽지 못했습니다: {error}"))?)),
        None => Ok(None),
    }
}

/// `estimateFiveHourBurn`. 사용량 카드가 쓰는 5시간 창 바닥 예상. 모델 고르기(`route_cli_tier_with_quota`)와 같은 입력·같은 계산이다.
/// 결과는 `{state, unknownReason?, ratePerHour?, exhaustsAtMs?, resetsAtMs?}` JSON. 표본이 없으면 모름
pub fn estimate_five_hour_burn(quota_json: &str, now_ms: f64) -> Result<String, String> {
    let quota = parse_quota(Some(quota_json))?.ok_or_else(|| "한도 값이 없습니다".to_string())?;
    let view = read_quota(Some(&quota), now_ms);
    let burn = estimate_burn(quota.five_hour_samples.as_deref().unwrap_or(&[]), &quota, &view, now_ms);
    Ok(js_json::to_native(&burn_value(&burn)))
}

/// `routeCliTierWithQuota`. 한도 값(`quota_json`, 없으면 모름)과 지금 시각을 받아 ADR-091 규칙표 위에 한도 규칙을 얹는다.
/// 결과는 `{tier, reason, complexity, risk, stuckTo, base, adjustment, quota:{known, unknownReason?, pressure, severe, windows, burn?}}` JSON.
/// 한도를 모르면 단계·이유·stuckTo가 `route_cli_tier`와 같다(fable 없음). `quota.burn`은 표본(`fiveHourSamples`)을 받았을 때만 있고,
/// 소모 속도가 모름이면 단계·이유가 표본 없이 고른 것과 같다. `pressure`는 지금의 압박과 바닥 예상의 압박을 합친 것이다
pub fn route_cli_tier_with_quota(
    prompt: &str,
    intent: &str,
    sticky_tier: Option<&str>,
    quota_json: Option<&str>,
    now_ms: f64,
) -> Result<String, String> {
    let empty = js::trim(prompt).is_empty();
    // 빈 요청은 만들기로 본다(질문 표시가 없는 첫 요청 없음)
    let intent = if empty { "build" } else { intent };
    let current = decide_or_empty(prompt, intent, sticky_tier)?;
    let quota = parse_quota(quota_json)?;
    let view = read_quota(quota.as_ref(), now_ms);
    // 표본을 받았을 때만 소모 속도를 본다. 모르면 판정·이유를 바꾸지 않는다
    let burn = quota
        .as_ref()
        .and_then(|input| input.five_hour_samples.as_deref().map(|samples| estimate_burn(samples, input, &view, now_ms)));
    let QuotaView { windows, unknown_reason } = view;
    let known = unknown_reason.is_none();
    let burn_pressure = known && burn.as_ref().is_some_and(|burn| burn.state == "before_reset");
    let quota_pressure = known
        && windows.iter().any(|window| {
            live_used(window).is_some_and(|used| used >= PRESSURE_USED) || window.margin.is_some_and(|margin| margin < DOWNGRADE_MARGIN)
        });
    // 바닥 예상의 압박은 지금의 압박과 같은 처리다(합쳐도 한 번만 내린다). "바닥나지 않음"은 지금의 압박을 풀지 않는다
    let pressure = quota_pressure || burn_pressure;
    let severe = known && windows.iter().any(|window| live_used(window).is_some_and(|used| used >= SEVERE_USED));
    let roomy = known
        && !pressure
        && ["five_hour", "weekly"].iter().all(|kind| {
            windows
                .iter()
                .any(|window| window.kind == *kind && window.margin.is_some_and(|margin| margin >= UPGRADE_MARGIN))
        });

    let mut summaries = windows.iter().map(window_summary).collect::<Vec<_>>();
    if let Some(text) = burn.as_ref().and_then(|burn| burn_summary(burn, now_ms)) {
        summaries.push(text);
    }
    let summary = summaries.join(", ");
    let mut tier: &'static str = current.tier;
    let mut reason = current.reason.clone();
    let mut stuck = current.stuck;
    let mut adjustment = "none";

    if known && intent != "ask" {
        let natural = decide_or_empty(prompt, intent, None)?.tier;
        // 이 실행이 한도를 보지 않았다면 쓸 단계: ADR-091 규칙표 + stickiness(fable 기억 포함)
        let sticky_fable = sticky_tier == Some("fable");
        let would: &'static str = if sticky_fable { "fable" } else { current.tier };
        if sticky_fable {
            reason = "이 세션에서 이미 Fable로 성공했어 그대로 유지합니다(모델을 바꾸면 캐시가 새로 생겨 비용이 늘어납니다)".into();
            stuck = true;
        }
        tier = would;
        if pressure {
            // 압박이면 stickiness를 깨고 한 단계 내린다. 만들기는 sonnet 아래로 가지 않는다(E9), 95% 이상이면 sonnet까지
            let index = auto_index(would).unwrap_or(1);
            let mut lowered = AUTO_TIERS[index.saturating_sub(1).max(1)];
            if severe && auto_index(lowered).unwrap_or(1) > 1 {
                lowered = "sonnet";
            }
            tier = lowered;
            stuck = false;
            let worst = if severe {
                "한도가 거의 찼어(95% 이상) 만들기도 Sonnet 5까지만 씁니다"
            } else if quota_pressure {
                "한도를 페이스보다 빨리 쓰고 있어 한 단계 내립니다"
            } else {
                "최근 소모 속도면 5시간 한도가 초기화보다 먼저 바닥나 한 단계 내립니다"
            };
            reason = if tier != would {
                format!("{worst}: {}에서 {}로", auto_label(would), auto_label(tier))
            } else {
                format!("{worst}: {}을 그대로 씁니다", auto_label(tier))
            };
            if sticky_tier.is_some_and(|sticky| auto_index(sticky).is_some_and(|index| Some(index) > auto_index(tier))) {
                reason.push_str("(세션에서 쓰던 단계보다 낮춥니다)");
            }
        } else if roomy && natural == "opus" && would != "fable" {
            tier = "fable";
            reason = format!("{} — 5시간·주간 한도 모두 페이스보다 여유가 있어(+{UPGRADE_MARGIN:.2} 이상) Fable로 올립니다", current.reason);
        }
        adjustment = match (auto_index(tier), auto_index(would)) {
            (Some(after), Some(before)) if after > before => "up",
            (Some(after), Some(before)) if after < before => "down",
            _ => "none",
        };
        reason = format!("{reason} — 한도: {summary}");
    }

    let window_values = windows
        .iter()
        .map(|window| {
            js_json::object(vec![
                ("kind", Some(JsValue::str(window.kind))),
                ("usedPercent", window.used.map(JsValue::Num)),
                ("margin", window.margin.map(JsValue::Num)),
                ("state", Some(JsValue::str(window.state))),
            ])
        })
        .collect::<Vec<_>>();
    Ok(js_json::to_native(&js_json::object(vec![
        ("tier", Some(JsValue::str(tier))),
        ("reason", Some(JsValue::str(reason))),
        ("complexity", Some(JsValue::str(current.complexity))),
        ("risk", Some(JsValue::str(current.risk))),
        ("stuckTo", Some(JsValue::Bool(stuck))),
        ("base", Some(JsValue::str(current.tier))),
        ("adjustment", Some(JsValue::str(adjustment))),
        (
            "quota",
            Some(js_json::object(vec![
                ("known", Some(JsValue::Bool(known))),
                ("unknownReason", unknown_reason.map(JsValue::str)),
                ("pressure", Some(JsValue::Bool(pressure))),
                ("severe", Some(JsValue::Bool(severe))),
                ("windows", Some(JsValue::Arr(window_values))),
                ("burn", burn.as_ref().map(burn_value)),
            ])),
        ),
    ])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        let out = route_cli_tier("로그인 인증 만들기", "build", Some("opus")).unwrap();
        assert!(out.contains(r#""tier":"opus""#) && out.contains(r#""stuckTo":false"#));
        assert!(route_cli_tier("  ", "build", None).is_err());
        let out = route_cli_tier("간단한 버튼", "build", Some("opus")).unwrap();
        assert!(out.contains(r#""stuckTo":true"#));
    }

    const NOW: f64 = 1_800_000_000_000.0;

    fn quota(windows: &[(&str, f64, f64)]) -> String {
        let items = windows
            .iter()
            .map(|(kind, used, left)| {
                let length = if *kind == "five_hour" { FIVE_HOUR_MS } else { WEEK_MS };
                format!(r#"{{"kind":"{kind}","usedPercent":{used},"resetsAtMs":{}}}"#, NOW + left * length)
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(r#"{{"windows":[{items}],"fetchedAtMs":{}}}"#, NOW - 60_000.0)
    }

    fn tier(prompt: &str, sticky: Option<&str>, quota_json: Option<&str>) -> String {
        let out = route_cli_tier_with_quota(prompt, "build", sticky, quota_json, NOW).unwrap();
        let start = out.find(r#""tier":""#).unwrap() + 8;
        out[start..start + out[start..].find('"').unwrap()].to_string()
    }

    /// 터미널을 첫 요청 없이 띄우면 빈 요청이다(#1842). 오류가 아니라 보통 만들기(sonnet)이고, stickiness와 한도 압박은 그대로 쓴다. 규칙표만 쓰는 고르기는 지금처럼 거절한다
    #[test]
    fn empty_prompt_is_a_normal_build() {
        assert_eq!(tier("", None, None), "sonnet");
        assert_eq!(tier(" \n", None, Some(&quota(&[("five_hour", 10.0, 0.5), ("weekly", 10.0, 0.5)]))), "sonnet");
        assert_eq!(tier("", Some("opus"), None), "opus");
        assert_eq!(tier("", Some("opus"), Some(&quota(&[("five_hour", 96.0, 0.5), ("weekly", 10.0, 0.5)]))), "sonnet");
        assert!(route_cli_tier("", "build", None).is_err());
    }

    #[test]
    fn quota_boundaries() {
        let risky = "결제 승인 로직을 고쳐줘";
        // 올리기: 두 창 모두 +0.15(경계 포함)
        assert_eq!(tier(risky, None, Some(&quota(&[("five_hour", 35.0, 0.5), ("weekly", 35.0, 0.5)]))), "fable");
        assert_eq!(tier(risky, None, Some(&quota(&[("five_hour", 35.0, 0.5), ("weekly", 35.01, 0.5)]))), "opus");
        // 내리기: −0.10은 그대로, −0.1001은 내린다
        assert_eq!(tier(risky, None, Some(&quota(&[("five_hour", 60.0, 0.5), ("weekly", 20.0, 0.5)]))), "opus");
        assert_eq!(tier(risky, None, Some(&quota(&[("five_hour", 60.01, 0.5), ("weekly", 20.0, 0.5)]))), "sonnet");
        // 85%·95%
        assert_eq!(tier(risky, None, Some(&quota(&[("five_hour", 85.0, 0.1), ("weekly", 20.0, 0.5)]))), "sonnet");
        assert_eq!(tier(risky, Some("fable"), Some(&quota(&[("five_hour", 90.0, 0.05), ("weekly", 20.0, 0.5)]))), "opus");
        assert_eq!(tier(risky, Some("fable"), Some(&quota(&[("five_hour", 95.0, 0.05), ("weekly", 20.0, 0.5)]))), "sonnet");
        // 모름이면 지금 동작
        assert_eq!(tier(risky, None, None), "opus");
        assert_eq!(tier("간단한 버튼", Some("fable"), None), "sonnet");
        // 초기화가 지난 창은 쓰지 않는다
        assert_eq!(tier(risky, None, Some(&quota(&[("five_hour", 99.0, -0.1), ("weekly", 20.0, 0.5)]))), "opus");
    }

    // ── 최근 소모 속도로 5시간 창이 바닥나는 때(#1864)

    const MIN: f64 = 60_000.0;

    /// 5시간 창은 마지막 표본의 사용률·초기화 시각 그대로, 읽은 시각은 마지막 표본의 시각. 주간 창은 사용 20%·남은 시간 절반(여유 +0.30).
    /// 표본은 (지금부터 몇 분 전, 사용률). 초기화는 지금부터 reset_in분 뒤
    fn burn_input(reset_in: f64, samples: &[(f64, f64)]) -> String {
        burn_input_with(reset_in, &samples.iter().map(|(ago, used)| (*ago, *used, NOW + reset_in * MIN)).collect::<Vec<_>>())
    }

    /// 표본마다 초기화 시각을 따로 준다(ms). 마지막 표본이 지금 창이다
    fn burn_input_with(reset_in: f64, samples: &[(f64, f64, f64)]) -> String {
        let (last_ago, last_used, _) = samples.last().copied().unwrap_or((1.0, 20.0, 0.0));
        let items = samples
            .iter()
            .map(|(ago, used, resets)| format!(r#"{{"atMs":{},"usedPercent":{used},"resetsAtMs":{resets}}}"#, NOW - ago * MIN))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"windows":[{{"kind":"five_hour","usedPercent":{last_used},"resetsAtMs":{}}},{{"kind":"weekly","usedPercent":20,"resetsAtMs":{}}}],"fetchedAtMs":{},"fiveHourSamples":[{items}]}}"#,
            NOW + reset_in * MIN,
            NOW + 0.5 * WEEK_MS,
            NOW - last_ago * MIN
        )
    }

    fn decide_json(prompt: &str, sticky: Option<&str>, quota_json: &str) -> serde_json::Value {
        serde_json::from_str(&route_cli_tier_with_quota(prompt, "build", sticky, Some(quota_json), NOW).unwrap()).unwrap()
    }

    fn burn_state(quota_json: &str) -> String {
        let out = decide_json("결제 승인 로직을 고쳐줘", None, quota_json);
        out["quota"]["burn"]["state"].as_str().unwrap_or("(없음)").to_string()
    }

    /// 표본이 둘보다 적거나, 15분보다 짧거나, 60분보다 오래된 표본만 있으면 모름이다
    #[test]
    fn burn_needs_two_samples_fifteen_minutes_apart_within_an_hour() {
        assert_eq!(burn_state(&burn_input(120.0, &[(1.0, 50.0)])), "unknown");
        assert_eq!(burn_state(&burn_input(120.0, &[])), "unknown");
        // 14분 간격은 모름, 정확히 15분은 쓴다
        assert_eq!(burn_state(&burn_input(120.0, &[(15.0, 30.0), (1.0, 50.0)])), "unknown");
        assert_eq!(burn_state(&burn_input(120.0, &[(16.0, 30.0), (1.0, 50.0)])), "before_reset");
        // 60분보다 오래된 표본은 쓰지 않는다(정확히 60분은 쓴다)
        assert_eq!(burn_state(&burn_input(120.0, &[(60.0001, 0.0), (1.0, 50.0)])), "unknown");
        assert_eq!(burn_state(&burn_input(120.0, &[(60.0, 0.0), (1.0, 50.0)])), "before_reset");
    }

    /// 속도 = (마지막 − 60분 안의 가장 이른 표본) / 시간. 바닥 예상 = 마지막 표본 시각 + 남은 사용률 / 속도
    #[test]
    fn burn_rate_and_exhaust_time() {
        // 40분에 20% → 시간당 30%. 남은 50%는 100분 → 마지막 표본(1분 전) + 100분
        let out = decide_json("결제 승인 로직을 고쳐줘", None, &burn_input(120.0, &[(41.0, 30.0), (21.0, 40.0), (1.0, 50.0)]));
        let burn = &out["quota"]["burn"];
        assert_eq!(burn["state"], "before_reset");
        assert_eq!(burn["ratePerHour"], 30.0);
        assert_eq!(burn["exhaustsAtMs"], NOW + 99.0 * MIN);
        assert_eq!(burn["resetsAtMs"], NOW + 120.0 * MIN);
        let reason = out["reason"].as_str().unwrap();
        assert!(reason.contains("시간당 30%"), "{reason}");
        assert!(reason.contains("1시간 39분 뒤 바닥"), "{reason}");
        assert!(reason.contains("초기화 21분 전"), "{reason}");
    }

    /// 같은 주기의 표본만 쓴다: 초기화 시각이 달라졌거나 사용률이 줄었으면 그 앞은 버린다
    #[test]
    fn burn_drops_samples_of_an_old_cycle() {
        let reset = NOW + 120.0 * MIN;
        // 옛 주기: 10분 전에 초기화된 창
        let old = NOW - 10.0 * MIN;
        // 초기화 시각이 다른 앞 표본은 버린다 → 21분 전과 1분 전만(시간당 30%)
        let out = decide_json("결제 승인 로직을 고쳐줘", None, &burn_input_with(120.0, &[(41.0, 90.0, old), (21.0, 40.0, reset), (1.0, 50.0, reset)]));
        assert_eq!(out["quota"]["burn"]["ratePerHour"], 30.0);
        // 남은 표본이 하나면 모름
        assert_eq!(burn_state(&burn_input_with(120.0, &[(41.0, 10.0, old), (21.0, 20.0, old), (1.0, 50.0, reset)])), "unknown");
        // 사용률이 줄었으면 그 앞은 옛 주기다(41분 전 60% → 21분 전 40%)
        let out = decide_json("결제 승인 로직을 고쳐줘", None, &burn_input(120.0, &[(41.0, 60.0), (21.0, 40.0), (1.0, 50.0)]));
        assert_eq!(out["quota"]["burn"]["ratePerHour"], 30.0);
        assert_eq!(burn_state(&burn_input(120.0, &[(41.0, 60.0), (1.0, 50.0)])), "unknown");
        // 1분 안쪽의 초기화 시각 흔들림은 같은 주기로 본다
        assert_eq!(burn_state(&burn_input_with(120.0, &[(41.0, 30.0, reset + 30_000.0), (1.0, 50.0, reset)])), "before_reset");
        assert_eq!(burn_state(&burn_input_with(120.0, &[(41.0, 30.0, reset + 60_001.0), (1.0, 50.0, reset)])), "unknown");
    }

    /// 속도가 0이면 바닥나지 않음. 초기화보다 10분 넘게 일러야 압박이다(정확히 10분은 압박이 아니다)
    #[test]
    fn burn_boundaries() {
        assert_eq!(burn_state(&burn_input(120.0, &[(41.0, 50.0), (1.0, 50.0)])), "not_exhausting");
        // 바닥 예상은 지금 + 99분. 초기화가 109분 뒤면 정확히 10분 전: 압박 아님
        assert_eq!(burn_state(&burn_input(109.0, &[(41.0, 30.0), (1.0, 50.0)])), "near_reset");
        assert_eq!(burn_state(&burn_input(109.0 + 1.0 / MIN, &[(41.0, 30.0), (1.0, 50.0)])), "before_reset");
        // 초기화 뒤에 바닥나면 이 창에서는 바닥나지 않는다
        assert_eq!(burn_state(&burn_input(99.0, &[(41.0, 30.0), (1.0, 50.0)])), "after_reset");
        let out = decide_json("결제 승인 로직을 고쳐줘", None, &burn_input(109.0, &[(41.0, 30.0), (1.0, 50.0)]));
        assert_eq!(out["tier"], "opus");
        let out = decide_json("결제 승인 로직을 고쳐줘", None, &burn_input(109.0 + 1.0 / MIN, &[(41.0, 30.0), (1.0, 50.0)]));
        assert_eq!(out["tier"], "sonnet");
        assert_eq!(out["quota"]["pressure"], true);
        assert_eq!(out["adjustment"], "down");
    }

    /// 값이 틀린 표본이 하나라도 있으면 모름이다: 범위 밖 사용률, 값 없음, 미래 시각, 초기화 뒤에 읽은 표본, 창 길이보다 먼 초기화, 지금 창과 맞지 않는 마지막 표본
    #[test]
    fn burn_rejects_wrong_samples() {
        let reset = NOW + 120.0 * MIN;
        assert_eq!(burn_state(&burn_input(120.0, &[(41.0, 101.0), (1.0, 50.0)])), "unknown");
        assert_eq!(burn_state(&burn_input(120.0, &[(41.0, -1.0), (1.0, 50.0)])), "unknown");
        assert_eq!(burn_state(&burn_input(120.0, &[(-5.0, 30.0), (1.0, 50.0)])), "unknown");
        // 마지막 표본(= 읽은 시각)이 지금보다 뒤다
        assert_eq!(burn_state(&burn_input(120.0, &[(41.0, 30.0), (-5.0, 50.0)])), "unknown");
        assert_eq!(burn_state(&burn_input_with(120.0, &[(41.0, 30.0, NOW - 42.0 * MIN), (1.0, 50.0, reset)])), "unknown");
        assert_eq!(burn_state(&burn_input_with(120.0, &[(41.0, 30.0, NOW - 41.0 * MIN + 5.0 * 60.0 * MIN + 1.0), (1.0, 50.0, reset)])), "unknown");
        let missing = burn_input(120.0, &[(41.0, 30.0), (1.0, 50.0)]).replacen(r#""usedPercent":30"#, r#""usedPercent":null"#, 1);
        assert_eq!(burn_state(&missing), "unknown");
        // 마지막 표본의 사용률이 지금 창과 다르다
        let mismatch = burn_input(120.0, &[(41.0, 30.0), (1.0, 50.0)]).replacen(r#""kind":"five_hour","usedPercent":50"#, r#""kind":"five_hour","usedPercent":51"#, 1);
        assert_eq!(burn_state(&mismatch), "unknown");
        // 마지막 표본의 시각이 읽은 시각과 다르다
        let late = burn_input(120.0, &[(41.0, 30.0), (1.0, 50.0)]).replacen(&format!(r#""fetchedAtMs":{}"#, NOW - MIN), &format!(r#""fetchedAtMs":{}"#, NOW - 2.0 * MIN), 1);
        assert_eq!(burn_state(&late), "unknown");
    }

    /// 시계가 거꾸로 갔거나 같은 시각인 표본에서 끊는다(0 간격으로 나누지 않는다)
    #[test]
    fn burn_breaks_on_backward_or_equal_time() {
        // 1분 전과 1분 전: 간격 0 → 마지막 하나만 남아 모름
        assert_eq!(burn_state(&burn_input(120.0, &[(41.0, 30.0), (1.0, 45.0), (1.0, 50.0)])), "unknown");
        // 21분 전 다음에 41분 전이 왔다(시계가 거꾸로) → 41분 전부터 쓴다: 40분에 20%
        let out = decide_json("결제 승인 로직을 고쳐줘", None, &burn_input(120.0, &[(21.0, 40.0), (41.0, 30.0), (1.0, 50.0)]));
        assert_eq!(out["quota"]["burn"]["ratePerHour"], 30.0);
        // 41분 전(30%) 다음에 51분 전(45%): 거꾸로 간 표본 앞은 버린다 → 51분 전부터 50분에 5%(시간당 6%)
        let out = decide_json("결제 승인 로직을 고쳐줘", None, &burn_input(120.0, &[(41.0, 30.0), (51.0, 45.0), (1.0, 50.0)]));
        assert_eq!(out["quota"]["burn"]["ratePerHour"], 6.0);
    }

    /// 표본은 마지막 24개만 읽는다. 앞쪽의 틀린 표본은 잘려 나가고, 남은 24개 안의 틀린 표본은 모름이다
    #[test]
    fn burn_reads_only_the_last_samples() {
        let mut samples: Vec<(f64, f64)> = (0..6).map(|i| (300.0 - i as f64, 200.0)).collect();
        samples.extend((0..24).map(|i| (47.0 - 2.0 * i as f64, 30.0 + i as f64)));
        assert_eq!(burn_state(&burn_input(120.0, &samples)), "before_reset");
        let mut bad = samples.clone();
        bad[7].1 = 200.0;
        assert_eq!(burn_state(&burn_input(120.0, &bad)), "unknown");
        // 아주 긴 배열도 끝까지 읽되 마지막 24개만 남긴다
        let long: Vec<(f64, f64)> = (0..5000).map(|i| (299.0 - i as f64 * 0.0596, 0.0 + i as f64 * 0.01)).collect();
        assert_ne!(burn_state(&burn_input(120.0, &long)), "(없음)");
    }

    /// 바닥 예상이 압박이면 한 단계 내리고 fable로 올리지 않는다. 지금의 압박과 겹쳐도 한 번만 내린다
    #[test]
    fn burn_pressure_lowers_once_and_blocks_fable() {
        let risky = "결제 승인 로직을 고쳐줘";
        // 여유는 +0.30(5시간)·+0.30(주간)이라 지금 판정은 fable이다. 15분에 15% → 80분 뒤 바닥(초기화 150분 뒤)
        let roomy = burn_input(150.0, &[(16.0, 5.0), (1.0, 20.0)]);
        let out = decide_json(risky, None, &roomy);
        assert_eq!(out["quota"]["burn"]["state"], "before_reset");
        assert_eq!(out["tier"], "sonnet");
        assert!(out["reason"].as_str().unwrap().contains("소모 속도"));
        // 85% 이상(지금의 압박)과 바닥 예상이 겹쳐도 fable → opus 한 단계
        let both = burn_input(120.0, &[(21.0, 80.0), (1.0, 88.0)]);
        let out = decide_json(risky, Some("fable"), &both);
        assert_eq!(out["quota"]["burn"]["state"], "before_reset");
        assert_eq!(out["tier"], "opus");
    }

    /// "바닥나지 않음"은 지금의 내리기(85% 이상, 여유 −0.10 미만)를 풀지 않는다
    #[test]
    fn not_exhausting_does_not_lift_pressure() {
        let risky = "결제 승인 로직을 고쳐줘";
        let out = decide_json(risky, None, &burn_input(120.0, &[(41.0, 86.0), (1.0, 86.0)]));
        assert_eq!(out["quota"]["burn"]["state"], "not_exhausting");
        assert_eq!(out["tier"], "sonnet");
        // 여유 = 0.3 − 0.6 = −0.3
        let out = decide_json(risky, None, &burn_input(180.0, &[(41.0, 70.0), (1.0, 70.0)]));
        assert_eq!(out["quota"]["burn"]["state"], "not_exhausting");
        assert_eq!(out["tier"], "sonnet");
        // 초기화 뒤에 바닥나는 것도 풀지 않는다
        let out = decide_json(risky, None, &burn_input(30.0, &[(41.0, 80.0), (1.0, 86.0)]));
        assert_eq!(out["quota"]["burn"]["state"], "after_reset");
        assert_eq!(out["tier"], "sonnet");
    }

    /// 예상이 모름이면 결과가 지금 판정과 같다(결과의 `quota.burn`만 더해진다). 표본을 주지 않으면 결과 글자까지 같다
    #[test]
    fn unknown_burn_keeps_the_current_decision() {
        let cases: Vec<(&str, Option<&str>, String)> = vec![
            ("결제 승인 로직을 고쳐줘", None, quota(&[("five_hour", 35.0, 0.5), ("weekly", 35.0, 0.5)])),
            ("결제 승인 로직을 고쳐줘", None, quota(&[("five_hour", 60.01, 0.5), ("weekly", 20.0, 0.5)])),
            ("결제 승인 로직을 고쳐줘", Some("fable"), quota(&[("five_hour", 90.0, 0.05), ("weekly", 20.0, 0.5)])),
            ("결제 승인 로직을 고쳐줘", Some("fable"), quota(&[("five_hour", 95.0, 0.05), ("weekly", 20.0, 0.5)])),
            ("간단한 버튼", Some("opus"), quota(&[("five_hour", 50.0, 0.5), ("weekly", 50.0, 0.5)])),
            ("", None, quota(&[("five_hour", 10.0, 0.5), ("weekly", 10.0, 0.5)])),
            ("결제 승인 로직을 고쳐줘", None, quota(&[("five_hour", 99.0, -0.1), ("weekly", 20.0, 0.5)])),
        ];
        for (prompt, sticky, plain) in cases {
            let before = route_cli_tier_with_quota(prompt, "build", sticky, Some(&plain), NOW).unwrap();
            let before = before.as_str();
            assert!(!before.contains("burn"), "{before}");
            let value: serde_json::Value = serde_json::from_str(&plain).unwrap();
            let five = value["windows"][0].clone();
            // 표본 하나(마지막 표본만) → 모름
            let one = format!(
                r#"{},"fiveHourSamples":[{{"atMs":{},"usedPercent":{},"resetsAtMs":{}}}]}}"#,
                plain.trim_end_matches('}'),
                value["fetchedAtMs"],
                five["usedPercent"],
                five["resetsAtMs"]
            );
            for samples in [one, format!(r#"{},"fiveHourSamples":[]}}"#, plain.trim_end_matches('}'))] {
                let mut with: serde_json::Value = serde_json::from_str(&route_cli_tier_with_quota(prompt, "build", sticky, Some(&samples), NOW).unwrap()).unwrap();
                assert_eq!(with["quota"]["burn"]["state"], "unknown", "{samples}");
                with["quota"].as_object_mut().unwrap().remove("burn");
                let before: serde_json::Value = serde_json::from_str(&before).unwrap();
                assert_eq!(with["reason"].as_str(), before["reason"].as_str());
                assert_eq!(with, before, "{prompt}");
            }
        }
        // 한도를 모르면(값 없음) 표본은 보지 않는다
        assert!(!route_cli_tier_with_quota("결제 승인 로직을 고쳐줘", "build", None, None, NOW).unwrap().contains("burn"));
    }

    /// 사용량 카드의 예상(`estimate_five_hour_burn`)은 모델 고르기 결과의 `quota.burn`과 같은 입력에서 같은 값이다
    #[test]
    fn card_estimate_is_the_decision_burn() {
        let inputs = [
            burn_input(120.0, &[(41.0, 30.0), (21.0, 40.0), (1.0, 50.0)]),
            burn_input(109.0, &[(41.0, 30.0), (1.0, 50.0)]),
            burn_input(99.0, &[(41.0, 30.0), (1.0, 50.0)]),
            burn_input(120.0, &[(41.0, 50.0), (1.0, 50.0)]),
            burn_input(120.0, &[(15.0, 30.0), (1.0, 50.0)]),
            burn_input(120.0, &[(41.0, 101.0), (1.0, 50.0)]),
        ];
        for input in inputs {
            let card: serde_json::Value = serde_json::from_str(&estimate_five_hour_burn(&input, NOW).unwrap()).unwrap();
            assert_eq!(card, decide_json("결제 승인 로직을 고쳐줘", None, &input)["quota"]["burn"], "{input}");
        }
        // 표본이 없거나 한도를 모르면(30분 넘음) 모름
        let plain = quota(&[("five_hour", 50.0, 0.5), ("weekly", 20.0, 0.5)]);
        assert!(estimate_five_hour_burn(&plain, NOW).unwrap().contains(r#""state":"unknown""#));
        let old = burn_input(120.0, &[(41.0, 30.0), (1.0, 50.0)]);
        assert!(estimate_five_hour_burn(&old, NOW + 30.0 * MIN).unwrap().contains(r#""unknownReason":"한도 값을 읽은 지 30분이 넘었습니다""#));
        assert!(estimate_five_hour_burn("{", NOW).is_err());
    }
}
