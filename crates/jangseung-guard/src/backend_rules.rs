//! 내가 정한 규칙으로 AI(백엔드)를 고르는 판정(#822)을 Node와 같게 옮겼다(`--engine rust`의 `route: rules`, #1806).
//! Node: 형식 검사·매칭·조건 글은 `apps/studio/lib/backend-rules.ts`, 후보 순서·건너뛰기·고르기는 `apps/studio/lib/server/backend-rules.ts`의 `chooseBackend`.
//! 파일 읽기·캐시·로그인 확인(CLI 실행)은 서버(`jangseung-server`의 `engine/backend_rules.rs`·`engine/create.rs`)가 한다. 이 모듈은 읽지도 실행하지도 않는다.
//! 같은 벡터(`tests/vectors/backend-rules-vectors.json`, Node가 만든 기대값)를 Node 시험과 Rust 시험이 함께 읽는다.
//!
//! 막는 검사인가: 고르기는 **여는 쪽**이다(고른 AI로 세션을 만들고 그 CLI를 띄운다). 그래서
//! - 규칙 파일의 글이 JS와 다르게 읽힐 수 있으면(짝 없는 서로게이트·잘못된 UTF-8을 바꾼 글자·너무 깊은 JSON) 규칙 없이 고르지 않고 모른다(`RulesText::Unknown`).
//! - 키워드 매칭의 소문자 바꾸기(`toLowerCase`)가 Unicode 판에 따라 갈릴 수 있는 글자(ASCII 밖의 대소문자가 있는 글자, U+FFFD)를 만나면 모른다(`Unknown`).
//! - 로그인 확인은 부르는 쪽이 한다. 이 모듈은 확인할 후보를 알려 주고(`Next::Check`) 답(`answer`)을 받아 다음으로 간다. 끝까지 확인하지 못한 후보로 고르지 않는다.
//!
//! 규칙 파일을 쓸 수 없으면(깨진 JSON·형식 오류·이제 허용하지 않는 백엔드) 규칙 없이 고르지 않고 요청을 거절한다(#1866, ADR-349 덧붙임). 거절 글은 `refusal`이 만든다(Node `rulesRefusal`과 같은 글, 벡터로 묶었다).
//! 서버 설정(허용 목록)이 틀린 것은 규칙 파일 탓이 아니라 거절 글이 없다(`Broken::Config`, 고르기가 500으로 끝난다).
use crate::js;
use crate::js_json::{object, JsValue};

/// 규칙 수 상한(`MAX_RULES`)
pub const MAX_RULES: usize = 50;
const MAX_KEYWORDS: usize = 20;
/// 글 길이 상한(UTF-16 단위, `MAX_TEXT`)
const MAX_TEXT: usize = 100;
const COMPLEXITIES: [&str; 3] = ["simple", "normal", "complex"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Build,
    Ask,
}

impl Intent {
    fn as_str(self) -> &'static str {
        match self {
            Intent::Build => "build",
            Intent::Ask => "ask",
        }
    }
}

/// `RuleWhen`. 칸 순서는 Node의 `parseWhen`이 넣는 순서다
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct When {
    pub intent: Option<Intent>,
    /// 이 중 하나면 맞는다(정해진 순서: simple·normal·complex)
    pub complexity: Option<Vec<&'static str>>,
    pub risk: Option<&'static str>,
    /// 요청 글에 이 중 하나라도 들어 있으면 맞는다(대소문자 무시)
    pub keywords: Option<Vec<String>>,
}

/// `BackendTarget`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub backend: String,
    pub model: Option<String>,
    pub account_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub when: When,
    pub target: Target,
}

/// `BackendRules`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackendRules {
    pub rules: Vec<Rule>,
    pub fallback: Option<Target>,
}

/// 후보가 온 자리: 규칙의 순서(0부터), 기본값(`fallback`), 서버 기본(`default`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleRef {
    Index(usize),
    Fallback,
    Default,
}

impl RuleRef {
    fn to_js(self) -> JsValue {
        match self {
            RuleRef::Index(index) => JsValue::Num(index as f64),
            RuleRef::Fallback => JsValue::str("fallback"),
            RuleRef::Default => JsValue::str("default"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub rule: RuleRef,
    pub target: Target,
}

// ───────────────────────── 형식 검사(`parseBackendRules`) ─────────────────────────

fn record(value: &JsValue) -> bool {
    matches!(value, JsValue::Obj(_))
}

/// `text(value, name, where)`: 없으면 없음, 글이 아니거나 100자(UTF-16)를 넘으면 던진다. 앞뒤 공백을 걷어 비면 없음
fn text(value: Option<&JsValue>, name: &str, place: &str) -> Result<Option<String>, String> {
    let Some(value) = value else { return Ok(None) };
    match value {
        JsValue::Str(raw) if js::utf16_len(raw) <= MAX_TEXT => {
            let trimmed = js::trim(raw);
            Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
        }
        _ => Err(format!("{place}: {name}은 {MAX_TEXT}자 이하의 글이어야 합니다")),
    }
}

/// 계정 id의 꼴 `/^[a-z0-9][a-z0-9-]{0,39}$/`
fn account_id_shape(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 40
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..].iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// 허용하지 않는 백엔드의 글(`NOT_ALLOWED`)
const NOT_ALLOWED: &str = "이 스튜디오가 허용하지 않는 백엔드입니다";
/// 거절 글에 그대로 실어도 되는 백엔드 이름(`KNOWN_BACKENDS`). 그 밖의 이름은 규칙 파일에 적힌 글이라 싣지 않는다
const KNOWN_BACKENDS: [&str; 7] = ["api", "claude-code", "codex", "commandcode", "opencode", "gemini", "demo"];

fn parse_target(value: &JsValue, allowed: &[&str], place: &str) -> Result<Target, String> {
    let Some(backend) = text(value.prop("backend"), "backend", place)? else { return Err(format!("{place}: backend가 필요합니다")) };
    if !allowed.contains(&backend.as_str()) {
        return Err(format!("{place}: {NOT_ALLOWED}: {backend}"));
    }
    let model = text(value.prop("model"), "model", place)?;
    let account_id = text(value.prop("accountId"), "accountId", place)?;
    if account_id.as_deref().is_some_and(|id| !account_id_shape(id)) {
        return Err(format!("{place}: accountId는 계정 목록의 id여야 합니다"));
    }
    Ok(Target { backend, model, account_id })
}

fn parse_when(value: Option<&JsValue>, place: &str) -> Result<When, String> {
    let Some(value) = value else { return Ok(When::default()) };
    if !record(value) {
        return Err(format!("{place}: when은 객체여야 합니다"));
    }
    let mut when = When::default();
    if let Some(intent) = value.prop("intent") {
        when.intent = Some(match intent.as_str() {
            Some("build") => Intent::Build,
            Some("ask") => Intent::Ask,
            _ => return Err(format!("{place}: intent는 build나 ask여야 합니다")),
        });
    }
    if let Some(complexity) = value.prop("complexity") {
        let JsValue::Arr(items) = complexity else { return Err(format!("{place}: complexity는 simple, normal, complex 중에서 고릅니다")) };
        if items.iter().any(|item| !item.as_str().is_some_and(|text| COMPLEXITIES.contains(&text))) {
            return Err(format!("{place}: complexity는 simple, normal, complex 중에서 고릅니다"));
        }
        let picked: Vec<&'static str> = COMPLEXITIES.iter().copied().filter(|known| items.iter().any(|item| item.as_str() == Some(known))).collect();
        if !picked.is_empty() {
            when.complexity = Some(picked);
        }
    }
    if let Some(risk) = value.prop("risk") {
        when.risk = Some(match risk.as_str() {
            Some("high") => "high",
            Some("normal") => "normal",
            _ => return Err(format!("{place}: risk는 high나 normal이어야 합니다")),
        });
    }
    if let Some(keywords) = value.prop("keywords") {
        let JsValue::Arr(items) = keywords else { return Err(format!("{place}: keywords는 {MAX_KEYWORDS}개 이하의 글 목록이어야 합니다")) };
        if items.len() > MAX_KEYWORDS {
            return Err(format!("{place}: keywords는 {MAX_KEYWORDS}개 이하의 글 목록이어야 합니다"));
        }
        let mut kept = Vec::new();
        for item in items {
            if let Some(keyword) = text(Some(item), "keywords", place)? {
                kept.push(keyword);
            }
        }
        if !kept.is_empty() {
            when.keywords = Some(kept);
        }
    }
    Ok(when)
}

/// `parseBackendRules(value, allowed)`. 틀리면 몇 번째 규칙인지 적은 글을 돌려준다(Node가 던지는 글과 같다)
pub fn parse_backend_rules(value: &JsValue, allowed: &[&str]) -> Result<BackendRules, String> {
    if !record(value) {
        return Err("규칙은 { rules, fallback } 객체여야 합니다".to_owned());
    }
    let empty = JsValue::Arr(Vec::new());
    // `value.rules ?? []`
    let list = match value.prop("rules") {
        None | Some(JsValue::Null) => &empty,
        Some(list) => list,
    };
    let JsValue::Arr(items) = list else { return Err("rules는 목록이어야 합니다".to_owned()) };
    if items.len() > MAX_RULES {
        return Err(format!("규칙은 {MAX_RULES}개까지입니다"));
    }
    let mut rules = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let place = format!("규칙 {}", index + 1);
        if !record(item) {
            return Err(format!("{place}: 객체여야 합니다"));
        }
        // `{ when: parseWhen(...), ...parseTarget(...) }`: when을 먼저 본다
        let when = parse_when(item.prop("when"), &place)?;
        let target = parse_target(item, allowed, &place)?;
        rules.push(Rule { when, target });
    }
    let fallback = match value.prop("fallback") {
        None | Some(JsValue::Null) => None,
        Some(fallback) if record(fallback) => Some(parse_target(fallback, allowed, "기본값")?),
        Some(_) => return Err("기본값: 객체여야 합니다".to_owned()),
    };
    Ok(BackendRules { rules, fallback })
}

fn target_pairs(target: &Target) -> Vec<(&'static str, Option<JsValue>)> {
    vec![
        ("backend", Some(JsValue::str(target.backend.clone()))),
        ("model", target.model.clone().map(JsValue::Str)),
        ("accountId", target.account_id.clone().map(JsValue::Str)),
    ]
}

fn when_to_js(when: &When) -> JsValue {
    object(vec![
        ("intent", when.intent.map(|intent| JsValue::str(intent.as_str()))),
        ("complexity", when.complexity.as_ref().map(|items| JsValue::Arr(items.iter().map(|item| JsValue::str(*item)).collect()))),
        ("risk", when.risk.map(JsValue::str)),
        ("keywords", when.keywords.as_ref().map(|items| JsValue::Arr(items.iter().cloned().map(JsValue::Str).collect()))),
    ])
}

/// 검사를 지난 규칙의 모양(Node `parseBackendRules`가 돌려주는 객체와 같은 키 순서). 벡터 시험이 견준다
pub fn rules_to_js(rules: &BackendRules) -> JsValue {
    let list = rules
        .rules
        .iter()
        .map(|rule| {
            let mut pairs = vec![("when", Some(when_to_js(&rule.when)))];
            pairs.extend(target_pairs(&rule.target));
            object(pairs)
        })
        .collect();
    object(vec![("rules", Some(JsValue::Arr(list))), ("fallback", rules.fallback.as_ref().map(|target| object(target_pairs(target))))])
}

// ───────────────────────── 규칙 파일의 글 ─────────────────────────

/// 규칙 파일 글을 읽은 결과(`readBackendRules`의 `JSON.parse` + `parseBackendRules` 갈래)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesText {
    Rules(BackendRules),
    /// Node가 빈 규칙과 까닭을 남기는 글(깨진 JSON·형식 오류·허용 목록을 읽지 못함)
    Broken(Broken),
    /// JS와 다르게 읽을 수 있다
    Unknown(String),
}

/// 규칙 파일을 쓰지 못한 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Broken {
    /// `JSON.parse`가 던졌다(V8의 글은 같게 낼 수 없어 싣지 않는다)
    NotJson,
    /// 허용 목록(`allowedBackends()`)을 읽지 못했다: 서버 설정이 틀렸다. 규칙 파일 탓이 아니라 거절하지 않는다(Node: 고르기가 500으로 끝난다)
    Config(String),
    /// `parseBackendRules`가 던진 글(Node가 던지는 글과 같다)
    Format(String),
}

impl Broken {
    /// 규칙으로 고르는 요청을 거절하는 글(`readBackendRules().refusal`). 서버 설정 오류는 없음
    pub fn refusal(&self) -> Option<String> {
        match self {
            Broken::NotJson => Some(refusal(Problem::NotJson)),
            Broken::Config(_) => None,
            Broken::Format(message) => Some(refusal(Problem::Format(message))),
        }
    }

    /// 서버 로그에 남길 글
    pub fn log_text(&self) -> &str {
        match self {
            Broken::NotJson => "JSON이 아닙니다",
            Broken::Config(message) | Broken::Format(message) => message,
        }
    }
}

/// 저장한 규칙을 쓸 수 없는 까닭(Node `RulesProblem`)
#[derive(Debug, Clone, Copy)]
pub enum Problem<'a> {
    /// 파일을 읽지 못했다(폴더·권한)
    Read,
    NotJson,
    /// 형식 검사가 던진 글
    Format(&'a str),
}

/// `rulesRefusal(problem)`(#1866): 사람이 고칠 수 있게 무엇이 틀렸는지 싣되 서버 경로·파일 내용은 싣지 않는다.
/// 형식 검사의 글 가운데 파일에서 온 값이 드는 것은 "허용하지 않는 백엔드"의 이름뿐이라, 정해 둔 이름이 아니면 뺀다
pub fn refusal(problem: Problem<'_>) -> String {
    let detail = match problem {
        Problem::Read => "규칙 파일을 읽지 못했습니다".to_owned(),
        Problem::NotJson => "규칙 파일이 JSON이 아닙니다".to_owned(),
        Problem::Format(message) => {
            let marker = format!(": {NOT_ALLOWED}: ");
            // `indexOf`처럼 처음 나온 자리. 앞은 자리 이름(`규칙 N`·`기본값`)이라 표시를 담지 않는다
            match message.find(&marker) {
                None => message.to_owned(),
                Some(at) => {
                    let (place, backend) = (&message[..at], &message[at + marker.len()..]);
                    if KNOWN_BACKENDS.contains(&backend) {
                        format!("{place}: {NOT_ALLOWED}: {backend}")
                    } else {
                        format!("{place}: {NOT_ALLOWED}(알 수 없는 백엔드 이름)")
                    }
                }
            }
        }
    };
    format!("저장한 규칙을 쓸 수 없어 요청을 보내지 않았습니다. {detail}. 규칙을 고쳐 저장한 뒤 다시 보내세요")
}

/// 읽는 방식이 갈릴 수 있는 글자: U+FFFD(잘못된 UTF-8을 바꾼 글자)와 짝 없는 서로게이트를 담는 예약 글자(U+E000..U+E01F)
fn ambiguous(text: &str) -> bool {
    text.chars().any(|c| c == '\u{FFFD}' || ('\u{E000}'..='\u{E01F}').contains(&c))
}

fn value_ambiguous(value: &JsValue) -> bool {
    match value {
        JsValue::Str(text) => ambiguous(text),
        JsValue::Arr(items) => items.iter().any(value_ambiguous),
        JsValue::Obj(object) => object.entries().iter().any(|(key, item)| ambiguous(key) || value_ambiguous(item)),
        JsValue::Null | JsValue::Bool(_) | JsValue::Num(_) => false,
    }
}

/// 규칙 파일의 글(UTF-8로 읽은 것, BOM은 남긴다)을 읽는다. `allowed`는 `allowedBackends()`이고 서버 설정이 틀려 던지면 `Err(글)`이다(`Broken::Config`).
/// Node는 `JSON.parse`를 먼저, 허용 목록을 그 뒤에 읽는다: 둘 다 틀리면 깨진 JSON이다
pub fn parse_rules_text(text: &str, allowed: Result<&[&str], String>) -> RulesText {
    let value = match crate::js_json::parse_lone_encoded(text) {
        Ok(value) => value,
        Err(crate::js_json::LoneParseError::Invalid) => return RulesText::Broken(Broken::NotJson),
        Err(crate::js_json::LoneParseError::TooDeep) => return RulesText::Unknown("규칙 파일의 JSON이 이 읽기가 지원하는 깊이를 넘었습니다".to_owned()),
    };
    if value_ambiguous(&value) {
        return RulesText::Unknown("규칙 파일에 읽는 방식이 갈릴 수 있는 글자가 있습니다".to_owned());
    }
    let allowed = match allowed {
        Ok(allowed) => allowed,
        Err(message) => return RulesText::Broken(Broken::Config(message)),
    };
    match parse_backend_rules(&value, allowed) {
        Ok(rules) => RulesText::Rules(rules),
        Err(message) => RulesText::Broken(Broken::Format(message)),
    }
}

// ───────────────────────── 매칭(`matchCandidates`)·조건 글(`describeWhen`) ─────────────────────────

/// 요청의 작업 종류(`classifyTask`)
#[derive(Debug, Clone, Copy)]
pub struct Kind<'a> {
    pub complexity: &'a str,
    pub risk: &'a str,
}

/// `toLowerCase`를 이 엔진이 JS와 같게 한다고 확신할 수 없는 글자가 있는가: ASCII 밖의 대소문자가 있는 글자(Unicode 판·문맥 규칙이 갈릴 수 있다)와 U+FFFD(짝 없는 서로게이트를 바꾼 글자)
fn case_uncertain(text: &str) -> bool {
    text.chars().any(|c| c == '\u{FFFD}' || (!c.is_ascii() && (c.is_lowercase() || c.is_uppercase() || !c.to_lowercase().eq(std::iter::once(c)))))
}

/// `matches(when, input)`. 키워드를 견주다 모르는 글자를 만나면 `Err`
fn matches(when: &When, request: &str, intent: Intent, kind: Kind<'_>) -> Result<bool, String> {
    if when.intent.is_some_and(|wanted| wanted != intent) {
        return Ok(false);
    }
    if when.complexity.as_ref().is_some_and(|items| !items.contains(&kind.complexity)) {
        return Ok(false);
    }
    if when.risk.is_some_and(|risk| risk != kind.risk) {
        return Ok(false);
    }
    if let Some(keywords) = &when.keywords {
        if case_uncertain(request) || keywords.iter().any(|keyword| case_uncertain(keyword)) {
            return Err("키워드를 견줄 글에 대소문자를 JS와 같게 바꾼다고 확신할 수 없는 글자가 있습니다".to_owned());
        }
        let lower = request.to_lowercase();
        if !keywords.iter().any(|keyword| lower.contains(&keyword.to_lowercase())) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `matchCandidates`: 맞는 규칙을 위에서부터, 맨 끝에 기본값. 허용·로그인은 보지 않는다
pub fn match_candidates(rules: &BackendRules, request: &str, intent: Intent, kind: Kind<'_>) -> Result<Vec<Candidate>, String> {
    let mut candidates = Vec::new();
    for (index, rule) in rules.rules.iter().enumerate() {
        if matches(&rule.when, request, intent, kind)? {
            candidates.push(Candidate { rule: RuleRef::Index(index), target: rule.target.clone() });
        }
    }
    if let Some(fallback) = &rules.fallback {
        candidates.push(Candidate { rule: RuleRef::Fallback, target: fallback.clone() });
    }
    Ok(candidates)
}

/// `describeWhen`
pub fn describe_when(when: &When) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(intent) = when.intent {
        parts.push(if intent == Intent::Ask { "질문" } else { "만들기" }.to_owned());
    }
    if let Some(items) = &when.complexity {
        let label = |item: &&str| match *item {
            "simple" => "단순",
            "normal" => "보통",
            _ => "복잡",
        };
        parts.push(items.iter().map(label).collect::<Vec<_>>().join("·"));
    }
    if let Some(risk) = when.risk {
        parts.push(if risk == "high" { "위험" } else { "위험 아님" }.to_owned());
    }
    if let Some(keywords) = &when.keywords {
        parts.push(format!("{} 포함", keywords.iter().map(|keyword| format!("\"{keyword}\"")).collect::<Vec<_>>().join(", ")));
    }
    if parts.is_empty() {
        "모든 요청".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// `matchedText(rules, rule)`
fn matched_text(rules: &BackendRules, rule: RuleRef) -> String {
    match rule {
        RuleRef::Fallback => "기본값".to_owned(),
        RuleRef::Default => "맞는 규칙 없음".to_owned(),
        RuleRef::Index(index) => describe_when(&rules.rules[index].when),
    }
}

// ───────────────────────── 고르기(`chooseBackend`) ─────────────────────────

/// 맞았지만 쓰지 못하고 건너뛴 후보(`RoutingSkip`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skip {
    pub rule: RuleRef,
    pub backend: String,
    pub account_id: Option<String>,
    pub reason: String,
}

/// 고른 결과(`RoutingDecision`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub target: Target,
    pub rule: RuleRef,
    pub matched: String,
    pub skipped: Vec<Skip>,
}

impl Decision {
    /// 응답의 `routing`(`{backend, model?, accountId?, rule, matched, kind, skipped}`). `kind`는 `classifyTask`의 값
    pub fn to_js(&self, kind: Option<JsValue>) -> JsValue {
        let mut pairs = target_pairs(&self.target);
        pairs.extend([
            ("rule", Some(self.rule.to_js())),
            ("matched", Some(JsValue::str(self.matched.clone()))),
            ("kind", kind),
            (
                "skipped",
                Some(JsValue::Arr(
                    self.skipped
                        .iter()
                        .map(|skip| {
                            object(vec![
                                ("rule", Some(skip.rule.to_js())),
                                ("backend", Some(JsValue::str(skip.backend.clone()))),
                                ("accountId", skip.account_id.clone().map(JsValue::Str)),
                                ("reason", Some(JsValue::str(skip.reason.clone()))),
                            ])
                        })
                        .collect(),
                )),
            ),
        ]);
        object(pairs)
    }
}

/// 고르기의 다음 걸음
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// 이 후보의 로그인을 확인해 `answer`로 알려 달라(Node `deps.ready(backend, cwd, accountId)`)
    Check { backend: String, account_id: Option<String> },
    Chosen(Decision),
    /// 쓸 수 있는 후보가 없다: Node는 이 글로 409다
    Exhausted(String),
}

/// `chooseBackend`의 후보 훑기. 로그인 확인은 부르는 쪽이 한다(`Next::Check` → `answer`). 확인하지 않은 후보로는 고르지 않는다
pub struct Chooser<'a> {
    rules: &'a BackendRules,
    candidates: Vec<Candidate>,
    allowed: Vec<String>,
    at: usize,
    /// `Next::Check`로 물은 후보(답을 기다린다)
    asked: Option<usize>,
    chosen: bool,
    skipped: Vec<Skip>,
    /// 같은 CLI·같은 계정은 한 번만 확인한다(실패한 까닭을 기억한다)
    failed: Vec<((String, Option<String>), String)>,
}

impl<'a> Chooser<'a> {
    /// `candidatesFor`: 맞은 후보 뒤에, 기본값이 없으면 서버 기본(`default_backend`, Node `defaultBackend()`)을 붙인다.
    /// `default_backend`는 기본값이 없을 때만 읽는다(Node도 그때만 부른다: 서버 설정이 틀리면 그 자리에서 던진다)
    pub fn new<E>(rules: &'a BackendRules, matched: Vec<Candidate>, default_backend: impl FnOnce() -> Result<String, E>, allowed: Vec<String>) -> Result<Self, E> {
        let mut candidates = matched;
        if rules.fallback.is_none() {
            candidates.push(Candidate { rule: RuleRef::Default, target: Target { backend: default_backend()?, model: None, account_id: None } });
        }
        Ok(Chooser { rules, candidates, allowed, at: 0, asked: None, chosen: false, skipped: Vec::new(), failed: Vec::new() })
    }

    /// 다음 걸음. `only`는 이번 요청에 쓸 수 없는 까닭(터미널로 띄울 수 없는 AI 등, Node `input.only`)
    pub fn next(&mut self, only: &dyn Fn(&str) -> Option<String>) -> Next {
        assert!(self.asked.is_none(), "물은 후보의 답을 받기 전에 다음 걸음을 물었습니다");
        while self.at < self.candidates.len() {
            let candidate = &self.candidates[self.at];
            let skip = |reason: String| Skip { rule: candidate.rule, backend: candidate.target.backend.clone(), account_id: candidate.target.account_id.clone(), reason };
            if self.chosen {
                let decision = Decision {
                    target: candidate.target.clone(),
                    rule: candidate.rule,
                    matched: matched_text(self.rules, candidate.rule),
                    skipped: std::mem::take(&mut self.skipped),
                };
                self.at = self.candidates.len();
                return Next::Chosen(decision);
            }
            if !self.allowed.iter().any(|backend| *backend == candidate.target.backend) {
                let skipped = skip("이 스튜디오가 허용하지 않는 백엔드입니다(JANGSEUNG_BACKENDS)".to_owned());
                self.skipped.push(skipped);
                self.at += 1;
                continue;
            }
            if let Some(reason) = only(&candidate.target.backend) {
                let skipped = skip(reason);
                self.skipped.push(skipped);
                self.at += 1;
                continue;
            }
            let key = (candidate.target.backend.clone(), candidate.target.account_id.clone());
            if let Some((_, reason)) = self.failed.iter().find(|(known, _)| *known == key) {
                let skipped = skip(reason.clone());
                self.skipped.push(skipped);
                self.at += 1;
                continue;
            }
            self.asked = Some(self.at);
            return Next::Check { backend: key.0, account_id: key.1 };
        }
        let reasons: Vec<String> = self
            .skipped
            .iter()
            .map(|skip| format!("{}{}: {}", skip.backend, skip.account_id.as_ref().map(|id| format!("({id})")).unwrap_or_default(), skip.reason))
            .collect();
        Next::Exhausted(format!("규칙에 맞는 AI를 쓸 수 없어 요청을 보내지 않았습니다. {}", reasons.join(" / ")))
    }

    /// 물은 후보의 로그인 확인 결과. `Err(글)`은 Node의 `StudioError` 글(그 후보를 건너뛴다)
    pub fn answer(&mut self, result: Result<(), String>) {
        let at = self.asked.take().expect("묻지 않은 후보에 답했습니다");
        match result {
            Ok(()) => self.chosen = true,
            Err(reason) => {
                let candidate = &self.candidates[at];
                self.failed.push(((candidate.target.backend.clone(), candidate.target.account_id.clone()), reason.clone()));
                self.skipped.push(Skip { rule: candidate.rule, backend: candidate.target.backend.clone(), account_id: candidate.target.account_id.clone(), reason });
                self.at += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js_json;

    fn parse(text: &str) -> BackendRules {
        match parse_rules_text(text, Ok(&["claude-code", "codex"])) {
            RulesText::Rules(rules) => rules,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn 짝_없는_서로게이트나_바꾼_글자가_든_규칙_파일은_모른다() {
        assert!(matches!(parse_rules_text(r#"{"rules":[{"backend":"claude-code","model":"\ud800"}]}"#, Ok(&["claude-code"])), RulesText::Unknown(_)));
        assert!(matches!(parse_rules_text("{\"rules\":[],\"x\":\"\u{FFFD}\"}", Ok(&["claude-code"])), RulesText::Unknown(_)));
        // JSON 밖의 바꾼 글자는 JS도 읽지 못한다
        assert!(matches!(parse_rules_text("\u{FFFD}{}", Ok(&["claude-code"])), RulesText::Broken(_)));
    }

    #[test]
    fn 허용_목록을_읽지_못하면_거절_글이_없고_깨진_json이_먼저다() {
        let config = parse_rules_text(r#"{"rules":[]}"#, Err("틀린 설정".to_owned()));
        assert_eq!(config, RulesText::Broken(Broken::Config("틀린 설정".to_owned())));
        let RulesText::Broken(broken) = config else { unreachable!() };
        assert_eq!(broken.refusal(), None);
        assert_eq!(parse_rules_text("{", Err("틀린 설정".to_owned())), RulesText::Broken(Broken::NotJson));
    }

    #[test]
    fn 거절_글은_정해_둔_백엔드_이름만_싣는다() {
        let text = |detail: &str| format!("저장한 규칙을 쓸 수 없어 요청을 보내지 않았습니다. {detail}. 규칙을 고쳐 저장한 뒤 다시 보내세요");
        assert_eq!(refusal(Problem::Read), text("규칙 파일을 읽지 못했습니다"));
        assert_eq!(refusal(Problem::NotJson), text("규칙 파일이 JSON이 아닙니다"));
        assert_eq!(refusal(Problem::Format("규칙 3: 이 스튜디오가 허용하지 않는 백엔드입니다: codex")), text("규칙 3: 이 스튜디오가 허용하지 않는 백엔드입니다: codex"));
        assert_eq!(refusal(Problem::Format("기본값: 이 스튜디오가 허용하지 않는 백엔드입니다: Codex")), text("기본값: 이 스튜디오가 허용하지 않는 백엔드입니다(알 수 없는 백엔드 이름)"));
        // 이름에 표시 글이 또 들어 있어도 처음 자리에서 자른다
        assert_eq!(
            refusal(Problem::Format("규칙 1: 이 스튜디오가 허용하지 않는 백엔드입니다: x: 이 스튜디오가 허용하지 않는 백엔드입니다: codex")),
            text("규칙 1: 이 스튜디오가 허용하지 않는 백엔드입니다(알 수 없는 백엔드 이름)")
        );
        assert_eq!(refusal(Problem::Format("규칙 2: risk는 high나 normal이어야 합니다")), text("규칙 2: risk는 high나 normal이어야 합니다"));
    }

    #[test]
    fn 키워드를_견줄_때_ascii_밖의_대소문자_글자는_모른다() {
        let rules = parse(r#"{"rules":[{"when":{"keywords":["db"]},"backend":"codex"}]}"#);
        let kind = Kind { complexity: "simple", risk: "normal" };
        assert!(match_candidates(&rules, "DB를 고쳐 주세요", Intent::Build, kind).unwrap().len() == 1);
        assert!(match_candidates(&rules, "Ärger DB", Intent::Build, kind).is_err());
        assert!(match_candidates(&rules, "ΣDB", Intent::Build, kind).is_err());
        // 키워드가 없는 규칙은 요청 글을 소문자로 바꾸지 않는다
        let plain = parse(r#"{"rules":[{"backend":"codex"}]}"#);
        assert_eq!(match_candidates(&plain, "Ärger", Intent::Build, kind).unwrap().len(), 1);
        // 키워드 앞의 조건에서 떨어지면 키워드를 보지 않는다(Node의 순서)
        let ask_only = parse(r#"{"rules":[{"when":{"intent":"ask","keywords":["db"]},"backend":"codex"}]}"#);
        assert_eq!(match_candidates(&ask_only, "Ärger", Intent::Build, kind).unwrap().len(), 0);
    }

    #[test]
    fn 같은_cli_같은_계정은_한_번만_확인한다() {
        let rules = parse(r#"{"rules":[{"backend":"codex"},{"backend":"codex","model":"o3"}]}"#);
        let matched = match_candidates(&rules, "x", Intent::Build, Kind { complexity: "simple", risk: "normal" }).unwrap();
        let mut chooser = Chooser::new(&rules, matched, || Ok::<_, ()>("claude-code".to_owned()), vec!["claude-code".to_owned(), "codex".to_owned()]).unwrap();
        let none = |_: &str| None;
        assert_eq!(chooser.next(&none), Next::Check { backend: "codex".into(), account_id: None });
        chooser.answer(Err("로그인 전".into()));
        assert_eq!(chooser.next(&none), Next::Check { backend: "claude-code".into(), account_id: None });
        chooser.answer(Ok(()));
        let Next::Chosen(decision) = chooser.next(&none) else { panic!() };
        assert_eq!(decision.skipped.len(), 2);
        assert_eq!(decision.rule, RuleRef::Default);
        assert_eq!(js_json::stringify(&decision.to_js(None)), r#"{"backend":"claude-code","rule":"default","matched":"맞는 규칙 없음","skipped":[{"rule":0,"backend":"codex","reason":"로그인 전"},{"rule":1,"backend":"codex","reason":"로그인 전"}]}"#);
    }
}
