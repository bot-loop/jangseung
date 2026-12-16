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
}

/// 창 하나를 읽은 결과. state: ok(사용률·여유를 안다) · no_margin(사용률만 안다: 초기화 시각이 없거나 창 길이보다 멀다) ·
/// reset_passed(초기화가 지나 옛 값이다, 쓰지 않는다) · invalid(사용률이 0~100이 아니다)
struct WindowView {
    kind: &'static str,
    used: Option<f64>,
    margin: Option<f64>,
    state: &'static str,
}

/// 소수 넷째 자리로 반올림한다. 0.65 − 0.5가 0.15000000000000002가 되는 것처럼 경계에서 떠돌이 소수가 판정을 가르지 않게 한다
fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn read_window(kind: &'static str, input: &QuotaWindowInput, now_ms: f64) -> WindowView {
    let length = if kind == "five_hour" { FIVE_HOUR_MS } else { WEEK_MS };
    let used = match input.used_percent {
        Some(used) if used.is_finite() && (0.0..=100.0).contains(&used) => used,
        _ => return WindowView { kind, used: None, margin: None, state: "invalid" },
    };
    let Some(resets_at) = input.resets_at_ms.filter(|value| value.is_finite()) else {
        return WindowView { kind, used: Some(used), margin: None, state: "no_margin" };
    };
    let left = resets_at - now_ms;
    if left <= 0.0 {
        return WindowView { kind, used: Some(used), margin: None, state: "reset_passed" };
    }
    if left > length {
        return WindowView { kind, used: Some(used), margin: None, state: "no_margin" };
    }
    // 여유 = 남은 사용률 − 남은 시간 비율. 양수면 페이스보다 덜 쓴 것이다
    let margin = round4((1.0 - used / 100.0) - left / length);
    WindowView { kind, used: Some(used), margin: Some(margin), state: "ok" }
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

/// `routeCliTierWithQuota`. 한도 값(`quota_json`, 없으면 모름)과 지금 시각을 받아 ADR-091 규칙표 위에 한도 규칙을 얹는다.
/// 결과는 `{tier, reason, complexity, risk, stuckTo, base, adjustment, quota:{known, unknownReason?, pressure, severe, windows}}` JSON.
/// 한도를 모르면 단계·이유·stuckTo가 `route_cli_tier`와 같다(fable 없음)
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
    let quota: Option<QuotaInput> = match quota_json.filter(|text| !text.is_empty() && *text != "null") {
        Some(text) => Some(serde_json::from_str(text).map_err(|error| format!("한도 값을 읽지 못했습니다: {error}"))?),
        None => None,
    };

    // 5시간·주간 창만 본다. 같은 종류가 둘이면 앞의 것
    let mut windows: Vec<WindowView> = Vec::new();
    let mut unknown_reason: Option<&str> = None;
    match &quota {
        None => unknown_reason = Some("한도 값이 없습니다"),
        Some(input) => {
            if !now_ms.is_finite() {
                unknown_reason = Some("지금 시각을 모릅니다");
            } else {
                for kind in ["five_hour", "weekly"] {
                    if let Some(window) = input.windows.iter().find(|window| window.kind == kind) {
                        windows.push(read_window(kind, window, now_ms));
                    }
                }
                match input.fetched_at_ms.filter(|value| value.is_finite()) {
                    None => unknown_reason = Some("한도를 읽은 시각을 모릅니다"),
                    Some(fetched) if now_ms - fetched > QUOTA_MAX_AGE_MS => unknown_reason = Some("한도 값을 읽은 지 30분이 넘었습니다"),
                    Some(_) if !windows.iter().any(|window| live_used(window).is_some()) => unknown_reason = Some("쓸 수 있는 한도 창이 없습니다"),
                    Some(_) => {}
                }
            }
        }
    }
    let known = unknown_reason.is_none();
    let pressure = known
        && windows.iter().any(|window| {
            live_used(window).is_some_and(|used| used >= PRESSURE_USED) || window.margin.is_some_and(|margin| margin < DOWNGRADE_MARGIN)
        });
    let severe = known && windows.iter().any(|window| live_used(window).is_some_and(|used| used >= SEVERE_USED));
    let roomy = known
        && !pressure
        && ["five_hour", "weekly"].iter().all(|kind| {
            windows
                .iter()
                .any(|window| window.kind == *kind && window.margin.is_some_and(|margin| margin >= UPGRADE_MARGIN))
        });

    let summary = windows.iter().map(window_summary).collect::<Vec<_>>().join(", ");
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
            let worst = if severe { "한도가 거의 찼어(95% 이상) 만들기도 Sonnet 5까지만 씁니다" } else { "한도를 페이스보다 빨리 쓰고 있어 한 단계 내립니다" };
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
}
