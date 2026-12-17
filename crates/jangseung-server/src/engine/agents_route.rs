//! `GET /api/agents`·`GET /api/agents/stream`(`apps/studio/app/api/agents/route.ts`·`stream/route.ts`, ADR-341).
//! 작업 화면(/work)·홈 진행 중 목록·헤더 배지의 원자료와 그 통로. 목록은 `agents_overview::compute`가 만들고 두 라우트가 같은 함수를 쓴다(Node도 `listAgentOverview` 하나다).
//!
//! 이 모듈의 판정마다 막는 쪽/여는 쪽:
//! - 세션을 여는 조건은 `serve::open_for` 한 자리다(**여는 쪽**): 인증 판단이 사용자를 확인한 요청만. Node의 `requireUser`와 같다. 세션은 로그인한 모두에게 같은 집합이다(`/api/sessions`와 같다).
//!   계획·플릿만 주인으로 거르는데 이 엔진은 계획·플릿을 읽지 않으므로(기록이 있으면 501) 거를 것이 없다.
//! - 통로 수 상한(**막는 쪽**): 동시에 8개를 넘으면 429. 연결이 끊기면(본문을 버리면) 자리를 돌려준다.
//! - 계산이 모르면(`Err`): 처음이면 501로 닫고, 통로가 열린 뒤면 통로를 끊는다(앞 목록을 그대로 두면 낡은 값을 맞는 것처럼 보이므로 끊어 다시 연결하게 한다. 연결 뒤 상태 코드는 바꿀 수 없다).
//!
//! 통로는 처음에 전체(`full`)를 보내고, 신호(`agents_pulse`)가 오면 150ms 모아 다시 계산하고, 신호가 없어도 5초마다 다시 본다. 바뀐 항목만 조각(`delta`)으로 보낸다. 15초마다 `: ping` 줄을 보낸다.

use std::collections::HashMap;
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::response::Response;
use hyper::body::{Body as HttpBody, Bytes, Frame};
use jangseung_guard::js_json::{object, JsValue};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::{interval_at, sleep_until, Instant, Interval, MissedTickBehavior};

use super::agents_overview::{compute, Overview, Ports};
use super::json_out::stringify;
use super::serve::{error_json, json_body, not_implemented, sse_response, EngineApp, Shared};

/// 한 서버가 동시에 여는 목록 통로 수(`MAX_AGENT_STREAMS`)
pub const MAX_AGENT_STREAMS: usize = 8;
/// 신호가 몰려 오면 이만큼 모아 한 번 계산한다
const DEBOUNCE: Duration = Duration::from_millis(150);
/// 신호를 놓쳐도 이 간격마다 다시 본다
const REFRESH: Duration = Duration::from_secs(5);

fn overview_of(app: &Arc<EngineApp>, shared: &Shared) -> Result<Overview, String> {
    let pending = super::agents_pending::of(shared);
    compute(&Ports { shared, terminals: app.terminals(), env: app.env(), pending: &pending })
}

/// 시험용: `GET /api/agents`가 계산하는 목록을 계산하되, 세션 표 잠금을 쥔 동안 세션마다 `gap`을 부른다(`compute_gap`, #1849)
#[doc(hidden)]
pub fn overview_gap(app: &Arc<EngineApp>, shared: &Shared, gap: &dyn Fn()) -> Result<Overview, String> {
    let pending = super::agents_pending::of(shared);
    super::agents_overview::compute_gap(&Ports { shared, terminals: app.terminals(), env: app.env(), pending: &pending }, gap)
}

fn refuse(reason: &str) -> Response {
    not_implemented(&format!("Node와 같은 답을 확신할 수 없어 답하지 않습니다: {reason}"))
}

fn items_value(overview: &Overview) -> JsValue {
    JsValue::Arr(overview.items.iter().map(|(_, item)| item.clone()).collect())
}

/// `GET /api/agents`: `{ items, totals }`
pub(super) fn list(app: &Arc<EngineApp>, shared: &Shared) -> Response {
    match overview_of(app, shared) {
        Ok(overview) => json_body(200, stringify(&object(vec![("items", Some(items_value(&overview))), ("totals", Some(overview.totals.clone()))]))),
        Err(reason) => refuse(&reason),
    }
}

/// 통로 하나가 쥔 자리. 놓으면(통로가 끝나면) 돌려준다
pub(super) struct StreamSlot {
    app: Arc<EngineApp>,
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        self.app.agent_streams().fetch_sub(1, Ordering::SeqCst);
    }
}

fn open_slot(app: &Arc<EngineApp>) -> Option<StreamSlot> {
    let streams = app.agent_streams();
    // 세고 올리는 것이 한 번이다: 동시에 와도 상한을 넘지 않는다(`fetch_update`는 이 도구 모음에서 deprecated라 같은 반복을 직접 쓴다)
    let mut open = streams.load(Ordering::SeqCst);
    loop {
        if open >= MAX_AGENT_STREAMS {
            return None;
        }
        match streams.compare_exchange(open, open + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return Some(StreamSlot { app: app.clone() }),
            Err(now) => open = now,
        }
    }
}

/// `GET /api/agents/stream`
pub(super) fn stream(app: &Arc<EngineApp>, shared: &Shared) -> Response {
    let Some(slot) = open_slot(app) else { return error_json(429, "열린 목록 통로가 너무 많습니다. 쓰지 않는 desk를 닫아 주세요") };
    // 신호는 첫 계산보다 먼저 듣는다: 계산하는 사이에 온 신호를 놓치지 않는다
    let pulse = super::agents_pulse::subscribe();
    let first = match overview_of(app, shared) {
        Ok(first) => first,
        Err(reason) => return refuse(&reason),
    };
    let (sender, receiver) = unbounded_channel::<Bytes>();
    let (app, shared) = (app.clone(), shared.clone());
    tokio::spawn(feed(app, shared, sender, pulse, first, slot));
    let mut ping = interval_at(Instant::now() + super::serve::PING_EVERY, super::serve::PING_EVERY);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    sse_response(Body::new(FeedBody { rx: receiver, ping }))
}

fn frame(message: &JsValue) -> Bytes {
    Bytes::from(format!("data: {}\n\n", stringify(message)))
}

fn full_message(overview: &Overview) -> JsValue {
    object(vec![("type", Some(JsValue::str("full"))), ("items", Some(items_value(overview))), ("totals", Some(overview.totals.clone()))])
}

/// `diffOverview`: 바뀐 것이 없으면 없다
fn diff(prev: &Overview, next: &Overview) -> Option<JsValue> {
    let before: HashMap<&str, String> = prev.items.iter().map(|(id, item)| (id.as_str(), stringify(item))).collect();
    let changed: Vec<JsValue> = next.items.iter().filter(|(id, item)| before.get(id.as_str()) != Some(&stringify(item))).map(|(_, item)| item.clone()).collect();
    let removed: Vec<JsValue> = prev.items.iter().filter(|(id, _)| !next.items.iter().any(|(next_id, _)| next_id == id)).map(|(id, _)| JsValue::str(id)).collect();
    let order: Vec<JsValue> = next.items.iter().map(|(id, _)| JsValue::str(id)).collect();
    let same_order = next.items.len() == prev.items.len() && next.items.iter().zip(&prev.items).all(|((a, _), (b, _))| a == b);
    let totals_changed = stringify(&prev.totals) != stringify(&next.totals);
    if changed.is_empty() && removed.is_empty() && same_order && !totals_changed {
        return None;
    }
    Some(object(vec![
        ("type", Some(JsValue::str("delta"))),
        ("items", Some(JsValue::Arr(changed))),
        ("removed", Some(JsValue::Arr(removed))),
        ("order", Some(JsValue::Arr(order))),
        ("totals", totals_changed.then(|| next.totals.clone())),
    ]))
}

/// 한 연결의 통로(`createAgentsFeed`). 계산은 한 번에 하나만 돈다: 도는 중에 온 신호는 끝난 뒤 한 번 더 돈다
async fn feed(app: Arc<EngineApp>, shared: Shared, sender: UnboundedSender<Bytes>, mut pulse: tokio::sync::watch::Receiver<u64>, first: Overview, _slot: StreamSlot) {
    if sender.send(frame(&full_message(&first))).is_err() {
        return;
    }
    let mut last = first;
    let mut refresh = interval_at(Instant::now() + REFRESH, REFRESH);
    refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut deadline: Option<Instant> = None;
    loop {
        let due = tokio::select! {
            () = sender.closed() => return,
            changed = pulse.changed() => {
                if changed.is_err() {
                    return;
                }
                deadline.get_or_insert_with(|| Instant::now() + DEBOUNCE);
                false
            }
            _ = refresh.tick() => true,
            () = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                deadline = None;
                true
            }
        };
        if !due {
            continue;
        }
        match overview_of(&app, &shared) {
            Ok(next) => {
                if let Some(delta) = diff(&last, &next) {
                    if sender.send(frame(&delta)).is_err() {
                        return;
                    }
                }
                last = next;
            }
            // 모르는 채로 낡은 목록을 두지 않는다: 통로를 끊어 다시 연결하게 한다
            Err(reason) => {
                eprintln!("[b-studio] 에이전트 목록 통로를 닫습니다(Node와 같은 목록을 만들 수 없습니다): {reason}");
                return;
            }
        }
    }
}

/// 통로의 본문: 계산 태스크가 보낸 조각을 내보내고, 15초마다 주석 줄을 보낸다. 태스크가 끝나면(보낸 쪽이 사라지면) 본문도 끝난다. 손님이 끊으면 이 본문이 버려진다
struct FeedBody {
    rx: UnboundedReceiver<Bytes>,
    ping: Interval,
}

impl HttpBody for FeedBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(bytes)) => return Poll::Ready(Some(Ok(Frame::data(bytes)))),
            Poll::Ready(None) => return Poll::Ready(None),
            Poll::Pending => {}
        }
        match self.ping.poll_tick(cx) {
            Poll::Ready(_) => Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(b": ping\n\n"))))),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jangseung_guard::js_json::parse;

    fn overview(text: &str) -> Overview {
        let value = parse(text).unwrap();
        let JsValue::Arr(items) = value.prop("items").unwrap().clone() else { panic!() };
        Overview { items: items.into_iter().map(|item| (item.prop("id").and_then(JsValue::as_str).unwrap().to_owned(), item)).collect(), totals: value.prop("totals").unwrap().clone() }
    }

    #[test]
    fn 바뀐_것이_없으면_조각이_없고_바뀐_항목만_보낸다() {
        let a = overview(r#"{"items":[{"id":"a","n":1},{"id":"b","n":1}],"totals":{"total":2}}"#);
        assert!(diff(&a, &overview(r#"{"items":[{"id":"a","n":1},{"id":"b","n":1}],"totals":{"total":2}}"#)).is_none());
        let changed = diff(&a, &overview(r#"{"items":[{"id":"a","n":1},{"id":"b","n":2}],"totals":{"total":2}}"#)).unwrap();
        assert_eq!(stringify(&changed), r#"{"type":"delta","items":[{"id":"b","n":2}],"removed":[],"order":["a","b"]}"#);
    }

    #[test]
    fn 빠진_세션은_removed로_순서가_바뀌면_order로_합계가_바뀌면_totals로_알린다() {
        let a = overview(r#"{"items":[{"id":"a"},{"id":"b"},{"id":"c"}],"totals":{"total":3}}"#);
        let removed = diff(&a, &overview(r#"{"items":[{"id":"a"},{"id":"c"}],"totals":{"total":2}}"#)).unwrap();
        assert_eq!(stringify(&removed), r#"{"type":"delta","items":[],"removed":["b"],"order":["a","c"],"totals":{"total":2}}"#);
        let reordered = diff(&a, &overview(r#"{"items":[{"id":"c"},{"id":"a"},{"id":"b"}],"totals":{"total":3}}"#)).unwrap();
        assert_eq!(stringify(&reordered), r#"{"type":"delta","items":[],"removed":[],"order":["c","a","b"]}"#);
    }
}
