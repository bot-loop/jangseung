//! 에이전트 목록의 세션 비용(`agents_overview::session_cli_cost_usd`, #1935) 시험.
//! - 벡터 차등: 진짜 TS(`agents-overview.ts`의 `sessionCostUsd`, 단가 없음)가 같은 기록에서 낸 값(`vectors/session-cost-vectors.json`, 생성기 `vectors/gen-session-cost-vectors.ts`)과
//!   Rust의 값을 JS 숫자 글자까지 견준다(부동소수 합은 더하는 순서에 따라 끝자리가 다르다).
//! - Node가 그대로 더하지 못하는 모양은 `Err`(목록 501)로 닫는 것을 이 파일이 따로 고정한다.
//! 파일·docker·모델을 쓰지 않는다.

use jangseung_guard::js_json::JsValue;
use jangseung_server::engine::agents_overview::session_cli_cost_usd;
use serde_json::Value;

const VECTORS: &str = include_str!("vectors/session-cost-vectors.json");

fn cost_text(history: &[&str]) -> Option<String> {
    session_cli_cost_usd(history).unwrap_or_else(|error| panic!("벡터의 기록은 닫히지 않아야 합니다: {error}")).map(|cost| JsValue::Num(cost).to_js_string())
}

#[test]
fn 단가가_없을_때의_세션_비용이_node와_숫자_글자까지_같다() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    assert!(cases.len() >= 10, "사례가 줄었습니다");
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let history: Vec<&str> = case["history"].as_array().unwrap().iter().map(|line| line.as_str().unwrap()).collect();
        let want = case["costUsd"].as_str().map(str::to_owned);
        assert_eq!(cost_text(&history), want, "{name}");
    }
}

#[test]
fn 더하는_순서가_값을_바꾸는_사례가_벡터에_있다() {
    // 최신 실행부터 더해야 0.6이고, 오래된 것부터 더하면 0.6000000000000001이다. 순서를 바꾸면 위 시험이 실패한다는 것을 사례가 보장한다
    assert_ne!((0.1_f64 + 0.2) + 0.3, (0.3_f64 + 0.2) + 0.1);
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let case = vectors["cases"].as_array().unwrap().iter().find(|case| case["name"] == "여러 실행은 최신 실행부터 더한다").unwrap();
    assert_eq!(case["costUsd"], "0.6");
}

#[test]
fn node가_그대로_더하지_못하는_모양은_닫는다() {
    let start = r#"{"type":"run_started","runId":"r1","request":"요청"}"#;
    let usage = |extra: &str| format!(r#"{{"type":"run_usage","runId":"r1","model":"m","usage":{{"inputTokens":1,"outputTokens":1,"cacheReadTokens":0,"cacheWriteTokens":0}}{extra}}}"#);
    for (what, line) in [
        ("글자 비용", usage(r#","costUsd":"0.1""#)),
        ("null 비용", usage(r#","costUsd":null"#)),
        ("불 비용", usage(r#","costUsd":true"#)),
        ("객체 비용", usage(r#","costUsd":{}"#)),
        ("usage 없음", r#"{"type":"run_usage","runId":"r1","model":"m","costUsd":0.1}"#.to_owned()),
        ("usage가 배열", r#"{"type":"run_usage","runId":"r1","model":"m","usage":[],"costUsd":0.1}"#.to_owned()),
        ("usage가 null", r#"{"type":"run_usage","runId":"r1","model":"m","usage":null,"costUsd":0.1}"#.to_owned()),
    ] {
        assert!(session_cli_cost_usd(&[start, &line]).is_err(), "{what}: {line}");
    }
    // 글자가 아닌 runId
    assert!(session_cli_cost_usd(&[r#"{"type":"run_started","runId":7}"#]).is_err());
    assert!(session_cli_cost_usd(&[start, r#"{"type":"run_usage","runId":null,"usage":{},"costUsd":1}"#]).is_err());
    // JSON이 아닌 기록
    assert!(session_cli_cost_usd(&[r#"{"type":"run_started""#]).is_err());
}

#[test]
fn 모르는_실행의_이상한_사용량과_다른_종류의_이벤트는_닫지_않는다() {
    // 모르는 실행의 사용량은 Node도 보지 않는다(usage·costUsd를 읽지 않는다)
    let odd = r#"{"type":"run_usage","runId":"zz","usage":null,"costUsd":"x"}"#;
    assert_eq!(session_cli_cost_usd(&[odd]).unwrap(), None);
    // 글에 "run_usage"가 들어 있어도 다른 종류의 이벤트는 보지 않는다
    let note = r#"{"type":"notice","text":"\"run_usage\" \"run_started\""}"#;
    assert_eq!(session_cli_cost_usd(&[note]).unwrap(), None);
}
