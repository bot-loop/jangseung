//! 규칙으로 고르기의 Node·Rust 차등 벡터(#1806). 기대값은 Node 시험(`apps/studio/lib/server/backend-rules-vectors.test.ts`)이 진짜 Node 함수로 만든다.
//! - `parse`: 규칙 파일 글 → `parse_rules_text`. 고른 규칙은 `JSON.stringify`와 같은 글이어야 하고, 형식 오류는 Node가 던진 글과 같아야 하며,
//!   쓸 수 없는 글이면 거절 글(`refusal`, #1866)이 Node `rulesRefusal`과 같아야 한다
//! - 쓸 수 없는 규칙 파일로 고르면 로그인 확인 전에 그 거절 글로 409다(`check_rules`와 같은 순서)
//! - `choose`: 같은 규칙 글·허용 목록·서버 기본·가짜 로그인 확인으로 `Chooser`를 돌려 `routing`(또는 409 글)과 로그인 확인을 부른 순서가 같아야 한다
//! - `rustUnknown`인 사례는 이 엔진이 "모름"으로 닫아야 하고, 그 밖의 사례는 모르면 안 된다
use jangseung_guard::backend_rules::{match_candidates, parse_rules_text, rules_to_js, Broken, BackendRules, Chooser, Intent, Kind, Next, RulesText};
use jangseung_guard::js_json::{self, JsValue};
use jangseung_guard::model_router::classify_task;
use serde_json::Value;

const VECTORS: &str = include_str!("vectors/backend-rules-vectors.json");

fn strings(value: &Value) -> Vec<&str> {
    value.as_array().unwrap().iter().map(|item| item.as_str().unwrap()).collect()
}

fn parse_case(case: &Value) -> Result<(), String> {
    let text = case["text"].as_str().unwrap();
    let allowed = strings(&case["allowed"]);
    let expect = &case["expect"];
    let unknown_expected = case["rustUnknown"].as_bool().unwrap_or(false);
    match parse_rules_text(text, Ok(&allowed)) {
        RulesText::Unknown(reason) => {
            if unknown_expected {
                Ok(())
            } else {
                Err(format!("모른다고 닫았다: {reason}"))
            }
        }
        _ if unknown_expected => Err("모른다고 닫아야 한다".into()),
        RulesText::Rules(rules) => {
            let got = js_json::stringify(&rules_to_js(&rules));
            if expect["rules"].as_str() == Some(got.as_str()) && expect["refusal"].is_null() {
                Ok(())
            } else {
                Err(format!("규칙이 다르다: {got} ≠ {}", expect["rules"]))
            }
        }
        RulesText::Broken(broken) => {
            let same = match &broken {
                Broken::NotJson => expect["jsonError"].as_bool() == Some(true),
                Broken::Format(message) => expect["jsonError"].as_bool() == Some(false) && expect["error"].as_str() == Some(message.as_str()),
                Broken::Config(_) => false,
            };
            if !same {
                return Err(format!("오류가 다르다: {broken:?} ≠ {} {}", expect["jsonError"], expect["error"]));
            }
            let refusal = broken.refusal();
            if expect["refusal"].as_str() != refusal.as_deref() {
                return Err(format!("거절 글이 다르다: {refusal:?} ≠ {}", expect["refusal"]));
            }
            Ok(())
        }
    }
}

/// 결과: (201·409, routing 글 또는 409 글, 확인한 후보들). `Err`는 이 엔진이 모른다고 닫은 것
fn choose(case: &Value) -> Result<(u16, String, Vec<String>), String> {
    let allowed = strings(&case["allowed"]);
    let rules = match case["text"].as_str() {
        None => BackendRules::default(),
        Some(text) => match parse_rules_text(text, Ok(&allowed)) {
            RulesText::Rules(rules) => rules,
            RulesText::Broken(broken) => return Ok((409, broken.refusal().ok_or("거절 글이 없다")?, Vec::new())),
            RulesText::Unknown(reason) => return Err(reason),
        },
    };
    let request = case["request"].as_str().unwrap();
    let intent = if case["intent"] == "ask" { Intent::Ask } else { Intent::Build };
    let kind = js_json::parse(&classify_task(request)).unwrap();
    let complexity = kind.prop("complexity").and_then(JsValue::as_str).unwrap().to_owned();
    let risk = kind.prop("risk").and_then(JsValue::as_str).unwrap().to_owned();
    let matched = match_candidates(&rules, request, intent, Kind { complexity: &complexity, risk: &risk })?;
    let default = case["defaultBackend"].as_str().unwrap().to_owned();
    let mut chooser = Chooser::new(&rules, matched, || Ok::<_, ()>(default), allowed.iter().map(|item| (*item).to_owned()).collect()).unwrap();
    let only = |backend: &str| case["only"].get(backend).and_then(Value::as_str).map(str::to_owned);
    let mut checked = Vec::new();
    loop {
        match chooser.next(&only) {
            Next::Check { backend, account_id } => {
                let key = format!("{backend}|{}", account_id.unwrap_or_default());
                let result = match case["notReady"].get(&key).and_then(Value::as_str) {
                    Some(reason) => Err(reason.to_owned()),
                    None => Ok(()),
                };
                checked.push(key);
                chooser.answer(result);
            }
            Next::Chosen(decision) => return Ok((201, js_json::stringify(&decision.to_js(Some(kind))), checked)),
            Next::Exhausted(message) => return Ok((409, message, checked)),
        }
    }
}

fn choose_case(case: &Value) -> Result<(), String> {
    let unknown_expected = case["rustUnknown"].as_bool().unwrap_or(false);
    let expect = &case["expect"];
    match choose(case) {
        Err(reason) if unknown_expected => {
            let _ = reason;
            Ok(())
        }
        Err(reason) => Err(format!("모른다고 닫았다: {reason}")),
        Ok(_) if unknown_expected => Err("모른다고 닫아야 한다".into()),
        Ok((status, text, checked)) => {
            let want_text = if status == 201 { &expect["routing"] } else { &expect["error"] };
            let want_checked = strings(&expect["checked"]);
            if expect["status"].as_u64() != Some(u64::from(status)) || want_text.as_str() != Some(text.as_str()) || want_checked != checked {
                return Err(format!("다르다: {status} {text} {checked:?} ≠ {} {want_text} {want_checked:?}", expect["status"]));
            }
            Ok(())
        }
    }
}

#[test]
fn 벡터가_node와_같은_답을_낸다() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    let (parse, choose): (Vec<&Value>, Vec<&Value>) = cases.iter().partition(|case| case["op"] == "parse");
    assert!(parse.len() >= 50 && choose.len() >= 20, "사례가 줄었다: {} / {}", parse.len(), choose.len());
    let mut failures = Vec::new();
    for case in parse {
        if let Err(problem) = parse_case(case) {
            failures.push(format!("[parse] {}: {problem}", case["name"]));
        }
    }
    for case in choose {
        if let Err(problem) = choose_case(case) {
            failures.push(format!("[choose] {}: {problem}", case["name"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
