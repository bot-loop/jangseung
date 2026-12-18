//! 터미널 세션의 사용량 장부(에이전트 내역, `apps/studio/lib/server/terminal-agents.ts`의 `noteAgentUsage`·`serializeAgentLedger`, #843·#849·#1816).
//! 세션 합계에 더한 모델 요청을 **누가 썼는지**(메인·Claude 서브에이전트 종류·대화)로 나눠 모델별로 쌓고, 세션 저장 파일의 `agentLedger`에 싣는다.
//!
//! **화면용 기록이다. 막는 쪽도 여는 쪽도 아니다.** 한도·게이트·실행 판정은 이 장부를 읽지 않는다(한도는 세션 합계와 사람 몫 파일이 센다).
//! 틀려도 한도가 늦게 닿거나 일찍 닿는 일은 없다. 다만 장부의 합은 세션 합계와 맞아야 한다(같은 요청만 넣는다).
//!
//! 옮기지 않은 것: 서브에이전트 신호(`noteAgentSignal`: Claude `subagent_completed`의 `doneAt`·`toolUses`, Codex 자식 대화의 `children`·`pendingNames`).
//! 신호를 읽는 `agentSignalsFromOtlp`가 이 엔진에 없고 Codex는 이 엔진이 열지 않는다. 그래서 `children`·`pendingNames`는 늘 빈 배열이고 `claude`의 장부에는 `doneAt`·`toolUses`가 없다.
//! 저장 파일에서 장부를 되살리는 `restoreAgentLedger`도 옮기지 않았다: 이 엔진은 만든 프로세스의 세션만 텔레메트리를 받으므로(`session()`이 `is_created_here`를 본다) 되살릴 장부가 없다.

use jangseung_guard::js_json::{object, JsValue};
use jangseung_session::terminal::telemetry::ModelCall;

use super::terminal_telemetry::Tokens;

/// 서브에이전트 종류의 상한(`AGENT_LEDGER_LIMIT`). 넘는 종류는 `other` 한 칸에 합친다
const AGENT_LEDGER_LIMIT: usize = 30;
/// 대화 장부의 상한(`CONVERSATION_LIMIT`). 넘으면 더 기억하지 않고 메인에 합친다(합은 그대로)
const CONVERSATION_LIMIT: usize = 200;

/// 장부 한 칸(`Bucket`). 모델 이름은 처음 나온 순서를 지킨다
#[derive(Debug, Clone, Default, PartialEq)]
struct Bucket {
    usage_by_model: Vec<(String, Tokens)>,
    /// CLI가 보고한 비용의 합. 하나도 받지 않았으면 없다(0을 보고받았으면 있다)
    cli_cost_usd: Option<f64>,
    calls: f64,
    last_usage_at: f64,
}

impl Bucket {
    /// `addTo(bucket, request)`
    fn add(&mut self, call: &ModelCall) {
        let usage = Tokens::of(call);
        match self.usage_by_model.iter_mut().find(|(model, _)| *model == call.model) {
            Some((_, have)) => *have = have.plus(&usage),
            None => self.usage_by_model.push((call.model.clone(), Tokens::default().plus(&usage))),
        }
        if let Some(cost) = call.cost_usd {
            self.cli_cost_usd = Some(self.cli_cost_usd.unwrap_or(0.0) + cost);
        }
        self.calls += 1.0;
        // `Math.max(bucket.lastUsageAt, request.at)`
        self.last_usage_at = self.last_usage_at.max(call.at_ms as f64);
    }

    /// 저장 모양: `usageByModel`, `calls`, `lastUsageAt` 다음에 비용이 붙는다(비용은 처음 받을 때 더해지는 키라 맨 뒤다)
    fn to_value(&self) -> JsValue {
        let by_model = JsValue::Obj({
            let mut models = jangseung_guard::js_json::JsObject::new();
            for (model, usage) in &self.usage_by_model {
                models.set(model, usage.to_js());
            }
            models
        });
        object(vec![
            ("usageByModel", Some(by_model)),
            ("calls", Some(JsValue::Num(self.calls))),
            ("lastUsageAt", Some(JsValue::Num(self.last_usage_at))),
            ("cliCostUsd", self.cli_cost_usd.map(JsValue::Num)),
        ])
    }
}

impl Bucket {
    /// `totalOf(bucket)`: 모델별 사용량의 합(들어간 순서대로 더한다)
    fn total(&self) -> Tokens {
        self.usage_by_model.iter().fold(Tokens::default(), |sum, (_, usage)| sum.plus(usage))
    }

    /// `mergeBuckets(buckets)`
    fn merged(parts: &[&Bucket]) -> Bucket {
        let mut merged = Bucket::default();
        for part in parts {
            for (model, usage) in &part.usage_by_model {
                match merged.usage_by_model.iter_mut().find(|(name, _)| name == model) {
                    Some((_, have)) => *have = have.plus(usage),
                    None => merged.usage_by_model.push((model.clone(), Tokens::default().plus(usage))),
                }
            }
            if let Some(cost) = part.cli_cost_usd {
                merged.cli_cost_usd = Some(merged.cli_cost_usd.unwrap_or(0.0) + cost);
            }
            merged.calls += part.calls;
            merged.last_usage_at = merged.last_usage_at.max(part.last_usage_at);
        }
        merged
    }

    /// `row(...)`: 단가를 정하지 않은 환경의 `costOf`(= CLI가 보고한 비용)다. 단가를 정한 환경은 부르는 쪽이 이 값을 쓰지 않는다
    fn row(&self, id: &str, name: &str, kind: &str, state: &str, activity: Option<String>) -> JsValue {
        object(vec![
            ("id", Some(JsValue::str(id))),
            ("name", Some(JsValue::str(name))),
            ("kind", Some(JsValue::str(kind))),
            ("state", Some(JsValue::str(state))),
            ("activity", activity.map(JsValue::Str)),
            ("tokens", Some(self.total().to_js())),
            ("costUsd", self.cli_cost_usd.map(JsValue::Num)),
        ])
    }
}

/// 한 세션의 장부(`TerminalAgentLedger`). 세션 합계에 더한 요청마다 [`AgentLedger::note_usage`]가 한 칸에 넣는다
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentLedger {
    main: Bucket,
    /// Claude 서브에이전트 종류 → 장부. 넣은 순서가 화면 순서다
    claude: Vec<(String, Bucket)>,
    /// 대화 id → 장부
    conversations: Vec<(String, Bucket)>,
    /// 상한을 넘은 서브에이전트
    other: Option<Bucket>,
}

impl AgentLedger {
    /// `noteAgentUsage(ledger, request)`. 서브에이전트 요청이 먼저, 대화 요청이 그다음, 나머지는 메인이다
    pub fn note_usage(&mut self, call: &ModelCall) {
        if let Some(agent) = call.agent.as_deref().filter(|agent| !agent.is_empty()) {
            if let Some((_, bucket)) = self.claude.iter_mut().find(|(name, _)| name == agent) {
                bucket.add(call);
                return;
            }
            // 서브에이전트 수 = Claude 종류 + Codex 자식(이 엔진은 자식을 만들지 않는다)
            if self.claude.len() >= AGENT_LEDGER_LIMIT {
                self.other.get_or_insert_with(Bucket::default).add(call);
                return;
            }
            let mut bucket = Bucket::default();
            bucket.add(call);
            self.claude.push((agent.to_owned(), bucket));
            return;
        }
        if let Some(conversation) = call.conversation_id.as_deref().filter(|id| !id.is_empty()) {
            if let Some((_, bucket)) = self.conversations.iter_mut().find(|(id, _)| id == conversation) {
                bucket.add(call);
                return;
            }
            // 대화가 너무 많으면 더 기억하지 않고 메인에 합친다(합은 그대로)
            if self.conversations.len() >= CONVERSATION_LIMIT {
                self.main.add(call);
                return;
            }
            let mut bucket = Bucket::default();
            bucket.add(call);
            self.conversations.push((conversation.to_owned(), bucket));
            return;
        }
        self.main.add(call);
    }

    /// 화면에 보일 행(`agentRows`): 메인이 먼저, 서브에이전트는 처음 본 순서다. `main_working`은 메인 행의 상태(`working`/`idle`)다 — 장부는 실행 상태를 모르므로 부르는 쪽이 정한다(`agentsOf`).
    /// **단가를 정하지 않은 환경에서만** Node와 같다(비용 칸이 CLI가 보고한 비용이다). 단가를 정한 환경은 부르는 쪽이 이 길을 타지 않는다.
    /// 이 엔진은 서브에이전트 신호(`doneAt`)와 Codex 자식을 받지 않으므로 Claude 서브에이전트는 늘 `working`이다(옮기지 않은 것은 모듈 머리말)
    pub fn rows(&self, main_working: bool) -> Vec<JsValue> {
        let mut parts: Vec<&Bucket> = vec![&self.main];
        parts.extend(self.conversations.iter().map(|(_, bucket)| bucket));
        let main = Bucket::merged(&parts);
        let has_subagents = !self.claude.is_empty() || self.other.is_some();
        let mut rows = Vec::new();
        if main.calls > 0.0 || has_subagents {
            rows.push(main.row("main", "메인", "main", if main_working { "working" } else { "idle" }, None));
        }
        for (name, agent) in &self.claude {
            let activity = format!("모델 요청 {}회", jangseung_guard::js_json::stringify(&JsValue::Num(agent.calls)));
            rows.push(agent.row(&format!("claude:{name}"), name, "subagent", "working", Some(activity)));
        }
        if let Some(other) = &self.other {
            rows.push(other.row("other", "그 밖의 서브에이전트", "subagent", "idle", None));
        }
        rows
    }

    /// 받은 사용량이 하나라도 있는가(장부가 비어 있지 않다)
    pub fn is_empty(&self) -> bool {
        self.rows(false).is_empty()
    }

    /// `serializeAgentLedger(ledger)`(`PersistedAgentLedger`): 키 순서는 `version`, `main`, `claude`, `conversations`, `children`, `pendingNames`, 있으면 `other`
    pub fn to_value(&self) -> JsValue {
        let pairs = |buckets: &[(String, Bucket)]| JsValue::Arr(buckets.iter().map(|(key, bucket)| JsValue::Arr(vec![JsValue::str(key), bucket.to_value()])).collect());
        object(vec![
            ("version", Some(JsValue::Num(1.0))),
            ("main", Some(self.main.to_value())),
            ("claude", Some(pairs(&self.claude))),
            ("conversations", Some(pairs(&self.conversations))),
            ("children", Some(JsValue::Arr(Vec::new()))),
            ("pendingNames", Some(JsValue::Arr(Vec::new()))),
            ("other", self.other.as_ref().map(Bucket::to_value)),
        ])
    }
}

impl Bucket {
    /// `to_value`의 역(저장 파일에서). 꼴이 맞지 않으면 `None`
    fn from_value(value: &JsValue) -> Option<Bucket> {
        let JsValue::Obj(object) = value else { return None };
        let JsValue::Obj(models) = object.get("usageByModel")? else { return None };
        let mut usage_by_model = Vec::new();
        for (model, usage) in models.entries() {
            let JsValue::Obj(tokens) = usage else { return None };
            let number = |key: &str| match tokens.get(key) {
                Some(JsValue::Num(count)) => Some(*count),
                _ => None,
            };
            usage_by_model.push((model.clone(), Tokens { input_tokens: number("inputTokens")?, output_tokens: number("outputTokens")?, cache_read_tokens: number("cacheReadTokens")?, cache_write_tokens: number("cacheWriteTokens")? }));
        }
        let number = |key: &str| match object.get(key) {
            Some(JsValue::Num(count)) => Some(*count),
            _ => None,
        };
        let cli_cost_usd = match object.get("cliCostUsd") {
            None => None,
            Some(JsValue::Num(cost)) => Some(*cost),
            Some(_) => return None,
        };
        Some(Bucket { usage_by_model, cli_cost_usd, calls: number("calls")?, last_usage_at: number("lastUsageAt")? })
    }
}

impl AgentLedger {
    /// 저장 파일의 `agentLedger`를 되살린다(`restoreAgentLedger`의 이 엔진 몫). **이 엔진이 쓴 꼴만** 받는다: 읽은 값을 다시 저장 꼴(`to_value`)로 써서 글자까지 같을 때만 `Some`이다.
    /// Node가 쓴 장부(서브에이전트 신호 `doneAt`·`toolUses`, Codex 자식 `children`·`pendingNames`)나 손상된 값은 이 엔진이 같게 이어 간다고 확신할 수 없어 `None`이다(조용히 버리지 않고 부르는 쪽이 모른다고 답한다)
    pub fn restore(value: &JsValue) -> Option<AgentLedger> {
        let JsValue::Obj(object) = value else { return None };
        let pairs = |key: &str| -> Option<Vec<(String, Bucket)>> {
            let JsValue::Arr(items) = object.get(key)? else { return None };
            items
                .iter()
                .map(|item| match item {
                    JsValue::Arr(pair) if pair.len() == 2 => Some((pair[0].as_str()?.to_owned(), Bucket::from_value(&pair[1])?)),
                    _ => None,
                })
                .collect()
        };
        let other = match object.get("other") {
            None => None,
            Some(bucket) => Some(Bucket::from_value(bucket)?),
        };
        let ledger = AgentLedger { main: Bucket::from_value(object.get("main")?)?, claude: pairs("claude")?, conversations: pairs("conversations")?, other };
        // 우리가 쓴 꼴과 글자까지 같아야 한다: 모르는 키·`children`·`pendingNames`가 비어 있지 않음·`doneAt`이 든 칸·상한을 넘는 칸은 여기서 걸린다
        (jangseung_guard::js_json::stringify(&ledger.to_value()) == jangseung_guard::js_json::stringify(value)).then_some(ledger)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jangseung_session::terminal::telemetry::TimeSource;

    fn call(model: &str, input: f64, at: i64, cost: Option<f64>, agent: Option<&str>, conversation: Option<&str>) -> ModelCall {
        ModelCall {
            at_ms: at,
            time_source: TimeSource::Received,
            model: model.to_owned(),
            input_tokens: input,
            output_tokens: 1.0,
            cache_read_tokens: 0.0,
            cache_write_tokens: 0.0,
            tokens_complete: true,
            request_id: None,
            prompt_id: None,
            session_id: None,
            cost_usd: cost,
            duration_ms: None,
            agent: agent.map(str::to_owned),
            conversation_id: conversation.map(str::to_owned),
        }
    }

    #[test]
    fn 서브에이전트_상한을_넘은_종류는_other에_합치고_대화_상한을_넘으면_메인에_합친다() {
        let mut ledger = AgentLedger::default();
        for n in 0..AGENT_LEDGER_LIMIT {
            ledger.note_usage(&call("m", 1.0, 1, None, Some(&format!("a{n}")), None));
        }
        ledger.note_usage(&call("m", 5.0, 2, None, Some("넘는 종류"), None));
        ledger.note_usage(&call("m", 6.0, 3, None, Some("a0"), None));
        assert_eq!(ledger.claude.len(), AGENT_LEDGER_LIMIT);
        assert_eq!(ledger.other.as_ref().map(|other| other.calls), Some(1.0));
        assert_eq!(ledger.claude[0].1.calls, 2.0, "이미 있는 종류는 상한과 상관없이 쌓인다");
        for n in 0..CONVERSATION_LIMIT {
            ledger.note_usage(&call("m", 1.0, 1, None, None, Some(&format!("c{n}"))));
        }
        ledger.note_usage(&call("m", 9.0, 4, None, None, Some("넘는 대화")));
        assert_eq!(ledger.conversations.len(), CONVERSATION_LIMIT);
        assert_eq!(ledger.main.calls, 1.0);
        assert_eq!(ledger.main.usage_by_model[0].1.input_tokens, 9.0);
    }

    #[test]
    fn 비용은_받은_적이_있을_때만_서고_마지막_시각은_가장_큰_값이다() {
        let mut bucket = Bucket::default();
        bucket.add(&call("m", 1.0, 50, None, None, None));
        assert_eq!(bucket.cli_cost_usd, None);
        bucket.add(&call("m", 1.0, 20, Some(0.0), None, None));
        assert_eq!((bucket.cli_cost_usd, bucket.last_usage_at, bucket.calls), (Some(0.0), 50.0, 2.0));
    }

    #[test]
    fn 장부는_저장_꼴로_other가_없으면_other_키를_적지_않는다() {
        let mut ledger = AgentLedger::default();
        ledger.note_usage(&call("m", 1.0, 1, Some(0.5), None, None));
        let text = jangseung_guard::js_json::stringify(&ledger.to_value());
        assert_eq!(text, r#"{"version":1,"main":{"usageByModel":{"m":{"inputTokens":1,"outputTokens":1,"cacheReadTokens":0,"cacheWriteTokens":0}},"calls":1,"lastUsageAt":1,"cliCostUsd":0.5},"claude":[],"conversations":[],"children":[],"pendingNames":[]}"#);
    }

    #[test]
    fn 저장_파일의_장부는_이_엔진이_쓴_꼴만_되살린다() {
        let mut ledger = AgentLedger::default();
        ledger.note_usage(&call("m", 1.0, 1, Some(0.5), None, None));
        ledger.note_usage(&call("m", 2.0, 2, None, Some("서브"), None));
        ledger.note_usage(&call("m", 3.0, 3, None, None, Some("대화")));
        let value = ledger.to_value();
        assert_eq!(AgentLedger::restore(&value), Some(ledger));
        let text = jangseung_guard::js_json::stringify(&value);
        let parse = |text: &str| jangseung_guard::js_json::parse(text).unwrap();
        // Node가 쓴 칸(`doneAt`)·Codex 자식·모르는 키·모르는 꼴은 되살리지 않는다
        for broken in [
            text.replace("\"children\":[]", "\"children\":[{\"spawnedAt\":1}]"),
            text.replace("\"pendingNames\":[]", "\"pendingNames\":[[\"a\"]]"),
            text.replacen("\"calls\":1", "\"calls\":1,\"doneAt\":9", 1),
            text.replacen("{\"version\":1", "{\"extra\":1,\"version\":1", 1),
            text.replace("\"version\":1", "\"version\":2"),
            text.replacen("\"inputTokens\":1", "\"inputTokens\":\"1\"", 1),
        ] {
            assert_eq!(AgentLedger::restore(&parse(&broken)), None, "{broken}");
        }
        assert_eq!(AgentLedger::restore(&parse("[]")), None);
    }
}
