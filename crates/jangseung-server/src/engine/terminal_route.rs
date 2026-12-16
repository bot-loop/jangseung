//! 세션 터미널 라우트(ADR-278, #1601, T5): `GET /api/sessions/:id/terminal`, `GET /api/terminals/stream`, `POST /api/sessions/:id/terminal`.
//! Node(`app/api/sessions/[id]/terminal/route.ts`, `app/api/terminals/stream/route.ts`, `lib/server/terminal-access.ts`, `sessionTerminalTarget`)의 거절 갈래·구독·입력·크기·닫기를 잇는다.
//! **`action:'open'`의 성공 길은 잇지 않았다**: 거절 갈래를 모두 지난 뒤 열기가 시작될 자리에서 501이고 아무것도 만들지 않는다(ADR-258 방식). 열기는 관문의 훅 처리기를 옮긴 뒤(T6)에 켠다.
//! 그래서 이 엔진에서 열린 PTY는 없다(시험이 `EngineApp::terminals()`로 가짜 터미널을 여는 때뿐). 구독은 늘 "닫힘" 상태를 받고, 입력은 409, 크기·닫기는 Node처럼 조용히 200이다.
//!
//! 막는 검사다. 판정마다 "막는 쪽인지 여는 쪽인지"를 적는다.
//! - 이 컴퓨터 주소 판정(`create::assert_local_request`): **막는 쪽**. 주소를 모르면 이 컴퓨터가 아니다.
//! - 로컬 토큰 쿠키(`assert_local_token`): **막는 쪽(허용 목록)**. 인증을 끈 모드에서 쿠키가 서버의 토큰 파일과 정확히 같을 때만 지난다. 파일을 읽지 못하면 거절이다.
//!   앞단(`auth::decide`)이 먼저 보지만 이 엔진은 앞단이 읽지 못한 것을 Node에 넘길 수 없으므로 여기서 한 번 더 본다(Node도 터미널 통로에서 한 번 더 본다).
//! - 세션을 바꿀 권한(`manage_refusal`)과 터미널을 움직일 권한(`owner_refusal`): **여는 쪽(허용 목록)**. 이름이 정확히 같을 때만 연다(닫기는 만든 사람 검사를 하지 않는다: 관리자도 닫는다).
//!   모르는 입력(글자가 아닌 만든 사람, 인증 설정을 읽지 못함)은 연다고 하지 않고 501이다.
//! - 세션을 터미널로 쓸 수 있는가(`target_refusal`): **막는 쪽**. 쓸 수 없는 서버·없는 세션·보관 세션·실험 백엔드의 까닭·멈춘 세션이면 거절하고, 만드는 중이거나 읽지 못하면 501이다.
//! - **권한을 확인한 id와 PTY에 쓰는 id는 같다**: 이 모듈은 요청 경로에서 읽은 id 하나(`plain_id`를 지난 글자)를 권한 확인·세션 확인·`TerminalCore`에 그대로 넘긴다. 다시 만들거나 정규화하지 않는다.
//!   묶음 통로의 id는 사용자가 적은 글자라 `plain_id`가 아닐 수 있다: 표에 같은 글자의 세션이 있으면 모르고(501) 없으면 Node처럼 "찾을 수 없음"이다.
//! - 본문 읽기: 선언한 길이는 읽기 전에 보고(`mutate::read_body`, 10MB), 읽은 뒤에도 파싱 상한(`MAX_BODY_BYTES`)을 넘으면 파싱하지 않고 501이다. 깨진 글은 Node처럼 "읽지 못한 본문"이다.
//!
//! 느린 구독자: 연결마다 상한 있는 대기열(`STREAM_QUEUE`)을 두고 넘치면 그 연결만 끊는다(다른 구독자와 PTY는 그대로다). Node에는 상한이 없다. 끊긴 화면이 다시 붙으면 재생 버퍼를 받는다.
//! 구독 콜백은 `TerminalCore`의 잠금 안에서 불리므로 대기열에 넣기만 한다(코어를 다시 부르지 않는다).
use std::collections::VecDeque;
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use axum::body::Body;
use axum::http::header::HeaderMap;
use axum::http::Uri;
use axum::response::Response;
use jangseung_guard::js_json::{self, JsValue, LoneParseError};
use hyper::body::{Body as HttpBody, Bytes, Frame};
use tokio::time::{interval_at, Instant, Interval, MissedTickBehavior};

use super::create::{self, TerminalMode};
use super::mutate::{manage_refusal, Refusal, STOPPED};
use super::serve::{error_json, json_body, locked, not_implemented, plain_id, sse_response, EngineApp, Shared, State, NOT_FOUND};
use super::table::Engine;
use super::terminal_core::{SizeRequest, StatusState, Subscription, TerminalMessage, MAX_TERMINAL_INPUT};
use crate::auth::{self, ManagePolicy};

/// 구독 연결마다 쌓아 둘 수 있는 조각 수. 넘으면 그 연결을 끊는다.
/// 근거: PTY는 64KiB씩 읽으므로(`jangseung_io::pty`) 조각 하나가 raw 최대 64KiB다. 256조각은 소비자가 raw 16MiB 뒤처진 때다 — 재생 버퍼(512KiB)의 서른 배이고,
/// 이만큼 밀린 화면은 따라잡는 것보다 끊고 다시 붙어 재생 버퍼를 받는 편이 싸다. 연결당 메모리의 최악은 raw 16MiB(base64로 약 22MiB)에 재생 한 덩어리(약 0.8MiB)다.
/// 잰 값이 아니다(어림이다): 실제 desk의 소비 속도·xterm의 처리 속도는 재지 않았다
pub const STREAM_QUEUE: usize = 256;

/// 요청 본문을 **파싱하는** 상한: 4MiB. 입력은 262144글자까지 받는다. 모두 `\uXXXX`로 적으면 BMP 글자는 6바이트, 서로게이트 쌍(이모지)은 12바이트라 최악이 3MiB(262144 × 12)이므로 정상 요청은 이 안이다.
/// 10MB 상한의 413(`mutate::MAX_BODY_BYTES`)은 이보다 앞이다. 이 상한을 넘는 본문은 Node는 읽지만(대개 400) 이 엔진은 모른다(501)로 닫는다.
/// 파서가 키를 해시 색인으로 읽으므로(`JsObject`, #1522) 이 크기의 본문도 선형 시간이다
pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// zod의 입력 길이 상한. **글자(코드 포인트) 수**다: 이 zod(4.6.7)의 `string().max()`는 서로게이트 쌍을 한 글자로 센다(이모지 131073개는 지나고 262145개는 거절, 기준 사진 `terminal-route-body`).
/// UTF-8 바이트 상한(413)은 `TerminalCore::write`가 따로 본다
const MAX_INPUT_CHARS: usize = MAX_TERMINAL_INPUT;

/// 로컬 토큰이 없을 때(`assertLocalToken`)
const NO_TOKEN: &str = "터미널은 `pnpm studio launch`가 연 창에서 씁니다. 다른 창이면 launch가 찍은 주소로 여세요";
/// 멈춘 세션(`sessionTerminalTarget`의 `alive` 검사)
const STOPPED_LIVE: &str = "멈춘 세션에서는 터미널을 열 수 없습니다. 이어서 작업(Ctrl-b r)한 뒤 다시 여세요";
/// 이 프로세스가 만드는 중인 세션: 멈췄는지 아직 모른다
const CREATING: &str = "이 프로세스가 만드는 중인 세션의 터미널은 이 엔진이 아직 옮기지 않아 답하지 않습니다";

// ───────────────────────── 공통 앞부분 ─────────────────────────

/// 터미널 통로 앞부분의 검사(`assertTerminalAccess`): 이 컴퓨터 주소 → 로컬 토큰 → (사용자는 앞단이 확인했다) → 세션 복구. 복구가 끝난 표와 권한 정책을 돌려준다.
/// Node와 같은 순서다: 주소·토큰 거절은 복구(치우기, docker를 부를 수 있다)보다 앞이다
pub(super) async fn prelude(app: &EngineApp, headers: &HeaderMap) -> Result<(Shared, ManagePolicy), Response> {
    let env = app.env();
    create::assert_local_request(env, headers)?;
    assert_local_token(env, headers)?;
    let state = app.state().await;
    let shared = match &*state {
        State::Ready(shared) => shared.clone(),
        State::Refused(reason) => return Err(not_implemented(reason)),
    };
    // 설정을 읽지 못하면 누가 바꿀 수 있는지 모른다: 닫는다
    let Some(policy) = auth::manage_policy(env) else { return Err(not_implemented("인증 설정을 읽지 못해 이 요청의 권한을 판정할 수 없어 답하지 않습니다")) };
    Ok((shared, policy))
}

/// `assertLocalToken`: 인증을 끈 개인 PC 모드의 터미널 통로는 로컬 토큰 쿠키가 있어야 쓴다. 인증을 켠 서버(token·proxy)는 로그인으로 충분하다.
/// **막는 쪽**: 모드를 모르면(인증 설정을 읽지 못함) 지나가지 않는다
fn assert_local_token(env: &auth::Env, headers: &HeaderMap) -> Result<(), Response> {
    match auth::auth_mode_name(env) {
        Some("none") => {}
        Some(_) => return Ok(()),
        None => return Err(not_implemented("인증 설정을 읽지 못해 터미널 접근을 판정할 수 없어 답하지 않습니다")),
    }
    let cookies: Vec<(String, String)> = headers.get_all("cookie").iter().map(|value| ("cookie".to_owned(), auth::latin1(value.as_bytes()))).collect();
    if auth::has_local_token(env, &cookies) {
        Ok(())
    } else {
        Err(error_json(403, NO_TOKEN))
    }
}

/// `sessionTerminalTarget(id)`가 던지는 거절
fn target_refusal(app: &EngineApp, engine: &Engine, id: &str) -> Result<(), Refusal> {
    let env = app.env();
    // 1) 쓸 수 있는 서버인가(`sessionTerminalAllowed`): 세션이 없어도 먼저 본다
    let terminal = create::resolve_terminal(env);
    if !terminal.allowed {
        return Err(Refusal::Deny(403, create::terminal_closed_message(env)));
    }
    let mode = terminal.mode.unwrap_or(TerminalMode::Host);
    // 2) `requireSession`: 없으면 404, 보관 세션은 409
    let Some(entry) = engine.get(id) else { return Err(Refusal::Deny(404, NOT_FOUND.to_owned())) };
    if !plain_id(id) {
        // 이 글자의 세션이 표에 있다: 같은 id를 PTY에까지 쓴다고 확신할 수 없다
        return Err(Refusal::Unknown("세션 id의 글자를 Node와 같게 읽는다고 확신할 수 없어 답하지 않습니다".to_owned()));
    }
    if !entry.is_created_here() {
        return Err(Refusal::Deny(409, STOPPED.to_owned()));
    }
    let Some(view) = entry.view() else { return Err(Refusal::Unknown("세션 스냅샷을 읽지 못해 답하지 않습니다".to_owned())) };
    // 3) 실험 백엔드(Command Code·OpenCode·Gemini)는 이 컴퓨터 방식 + 실험 스위치에서만 띄운다. 아니면 Node는 claude를 대신 띄우지 않고 까닭을 알린다(409)
    let backend = view.backend().and_then(JsValue::as_str).unwrap_or("").to_owned();
    if matches!(backend.as_str(), "commandcode" | "opencode" | "gemini") {
        if let Some(reason) = create::terminal_backend_reason(env, mode, &backend) {
            return Err(Refusal::Deny(409, reason));
        }
    }
    // 4) 서버가 작업 폴더에 쓰는 중(`serverApplying`)은 이 엔진에 없다(서버가 쓰고 판정하는 길을 옮기지 않았다). 5) 멈춘 세션
    let Some(boot) = entry.live_boot() else { return Err(Refusal::Unknown(CREATING.to_owned())) };
    if boot.is_cancelled() || view.status_text() == "stopped" {
        return Err(Refusal::Deny(409, STOPPED_LIVE.to_owned()));
    }
    Ok(())
}

/// `authorizeSessionOwner`: 터미널을 움직이는 요청(열기·입력·크기)은 세션을 만든 사람만. 인증을 끈 개인 PC는 늘 통과한다.
/// **여는 쪽(허용 목록)**: 이름은 저장된 값과 정확히 같아야 하고, 없는 세션·만든 사람이 없는 세션은 통과하지 않는다. 관리자도 안 된다(#1353)
pub(super) fn owner_refusal(app: &EngineApp, engine: &Engine, id: &str, user: &str) -> Result<(), Refusal> {
    match auth::auth_mode_name(app.env()) {
        Some("none") => return Ok(()),
        Some(_) => {}
        None => return Err(Refusal::Unknown("인증 설정을 읽지 못해 이 요청의 권한을 판정할 수 없어 답하지 않습니다".to_owned())),
    }
    let Some(entry) = engine.get(id) else { return Err(Refusal::Deny(404, NOT_FOUND.to_owned())) };
    let owner = entry.view().and_then(|view| view.owner());
    if owner.and_then(JsValue::as_str) == Some(user) {
        return Ok(());
    }
    let message = match owner {
        // `snapshot.owner ? ... : ...`: 빈 글자·null·없음은 "기록되지 않음"
        Some(value) if value.truthy() => match value.as_str() {
            Some(name) => format!("이 세션의 터미널은 {name}님만 움직일 수 있습니다. 관리자는 보고 닫을 수만 있습니다"),
            None => return Err(Refusal::Unknown("만든 사람이 글자가 아닌 세션이라 Node와 같은 답을 확신할 수 없어 답하지 않습니다".to_owned())),
        },
        _ => "만든 사람이 기록되지 않은 세션이라 터미널을 움직일 수 없습니다".to_owned(),
    };
    Err(Refusal::Deny(403, message))
}

// ───────────────────────── 구독(SSE) ─────────────────────────

/// 연결 하나의 나가는 대기열. 구독 콜백(코어의 잠금 안)이 넣고 응답 본문이 꺼낸다. 상한을 넘으면 그 연결은 끝난다
struct Outbox {
    state: Mutex<OutboxState>,
    limit: usize,
}

struct OutboxState {
    frames: VecDeque<Bytes>,
    waker: Option<Waker>,
    /// 상한을 넘어 끊는다. 이미 쌓인 조각은 다 보낸 뒤 연결을 닫는다
    overflowed: bool,
    /// 연결이 끝났다(본문이 버려졌다). 더는 받지 않는다
    closed: bool,
}

impl Outbox {
    fn new(limit: usize) -> Arc<Self> {
        Arc::new(Outbox { state: Mutex::new(OutboxState { frames: VecDeque::new(), waker: None, overflowed: false, closed: false }), limit })
    }

    fn lock(&self) -> MutexGuard<'_, OutboxState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 조각 하나를 넣는다. 돌려주는 값은 "계속 받는가"다: 끝난 연결이거나 상한을 넘으면 거짓이고, 구독이 이 콜백을 치운다
    fn push(&self, frame: String) -> bool {
        let (waker, keep) = {
            let mut state = self.lock();
            if state.closed || state.overflowed {
                return false;
            }
            if state.frames.len() >= self.limit {
                state.overflowed = true;
                (state.waker.take(), false)
            } else {
                state.frames.push_back(Bytes::from(frame));
                (state.waker.take(), true)
            }
        };
        if !keep {
            eprintln!("[b-studio] 터미널 구독이 너무 느려(대기 {}조각) 그 연결을 끊습니다. 다시 붙으면 재생 버퍼를 받습니다", self.limit);
        }
        if let Some(waker) = waker {
            waker.wake();
        }
        keep
    }

    fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.frames.clear();
        state.waker = None;
    }
}

/// 구독 응답의 본문. 버려지면(손님이 끊김·서버 종료) 대기열을 닫고 구독을 모두 푼다(`subscriptions`가 떨어진다)
struct TerminalStream {
    outbox: Arc<Outbox>,
    /// 필드 순서가 곧 떨어지는 순서다: 대기열을 먼저 닫은 뒤(`Drop`) 구독을 푼다
    #[allow(dead_code)]
    subscriptions: Vec<Subscription>,
    ping: Interval,
}

impl Drop for TerminalStream {
    fn drop(&mut self) {
        self.outbox.close();
    }
}

impl HttpBody for TerminalStream {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let this = self.get_mut();
        {
            let mut state = this.outbox.lock();
            if let Some(frame) = state.frames.pop_front() {
                return Poll::Ready(Some(Ok(Frame::data(frame))));
            }
            if state.overflowed {
                return Poll::Ready(None);
            }
            state.waker = Some(cx.waker().clone());
        }
        match this.ping.poll_tick(cx) {
            Poll::Ready(_) => Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(b": ping\n\n"))))),
            Poll::Pending => Poll::Pending,
        }
    }
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).expect("문자열은 늘 JSON이 된다")
}

/// 메시지를 SSE 조각 하나로. 묶음 통로는 `{id,message}`로 싼다(`createTerminalStream`), 한 세션 통로는 메시지만(`createTerminalSse`)
fn frame_of(bundle: Option<&str>, message_json: &str) -> String {
    match bundle {
        Some(id) => format!("data: {{\"id\":{},\"message\":{message_json}}}\n\n", json_string(id)),
        None => format!("data: {message_json}\n\n"),
    }
}

fn subscribe(app: &EngineApp, outbox: &Arc<Outbox>, id: &str, bundle: bool) -> Subscription {
    let outbox = outbox.clone();
    let key = bundle.then(|| id.to_owned());
    // 콜백은 코어의 잠금 안에서 불린다: 대기열에 넣기만 하고 코어를 다시 부르지 않는다
    app.terminals().subscribe(id, move |message: &TerminalMessage| outbox.push(frame_of(key.as_deref(), &message.to_json())))
}

fn stream_response(app: &EngineApp, outbox: Arc<Outbox>, subscriptions: Vec<Subscription>) -> Response {
    let every = app.ping_every();
    let mut ping = interval_at(Instant::now() + every, every);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    sse_response(Body::new(TerminalStream { outbox, subscriptions, ping }))
}

/// `GET /api/sessions/:id/terminal`: 접근 검사 → 세션을 바꿀 권한 → 터미널로 쓸 수 있는 세션 → 구독. 거절은 JSON 오류로 답한다
pub(super) async fn read_one(app: &Arc<EngineApp>, user: &str, id: &str, headers: &HeaderMap) -> Response {
    let (shared, policy) = match prelude(app, headers).await {
        Ok(ready) => ready,
        Err(response) => return response,
    };
    {
        let engine = locked(&shared);
        if let Err(refusal) = manage_refusal(&engine, id, user, &policy).and_then(|()| target_refusal(app, &engine, id).map(|_| ())) {
            return refusal.into_response();
        }
    }
    let outbox = Outbox::new(app.terminal_queue());
    let subscription = subscribe(app, &outbox, id, false);
    stream_response(app, outbox, vec![subscription])
}

/// `parseSplitIds(url.searchParams.get('ids'))`: 같은 이름의 첫 값, 쉼표로 나눠 앞뒤 공백을 떼고 빈 값·중복을 빼고 네 개까지
fn split_ids(uri: &Uri) -> Vec<String> {
    const MAX_SPLIT: usize = 4;
    let first = url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).find(|(key, _)| key == "ids").map(|(_, value)| value.into_owned());
    let mut ids: Vec<String> = Vec::new();
    for part in first.as_deref().unwrap_or("").split(',') {
        let id = auth::js_trim(part);
        if id.is_empty() || ids.iter().any(|known| known == id) {
            continue;
        }
        ids.push(id.to_owned());
        if ids.len() >= MAX_SPLIT {
            break;
        }
    }
    ids
}

/// `GET /api/terminals/stream?ids=a,b`: 한 연결에 칸 여럿. id 하나가 거절돼도 통로 전체를 닫지 않고 그 id만 닫힘과 까닭으로 알린다
pub(super) async fn read_many(app: &Arc<EngineApp>, user: &str, uri: &Uri, headers: &HeaderMap) -> Response {
    let (shared, policy) = match prelude(app, headers).await {
        Ok(ready) => ready,
        Err(response) => return response,
    };
    let outbox = Outbox::new(app.terminal_queue());
    let mut subscriptions = Vec::new();
    for id in split_ids(uri) {
        let refusal = {
            let engine = locked(&shared);
            manage_refusal(&engine, &id, user, &policy).and_then(|()| target_refusal(app, &engine, &id).map(|_| ()))
        };
        match refusal {
            Ok(()) => subscriptions.push(subscribe(app, &outbox, &id, true)),
            Err(refusal) => {
                let closed = TerminalMessage::Status { state: StatusState::Closed, message: Some(refusal.message().to_owned()), size: None };
                outbox.push(frame_of(Some(&id), &closed.to_json()));
            }
        }
    }
    stream_response(app, outbox, subscriptions)
}

// ───────────────────────── 쓰기 ─────────────────────────

/// 검사를 지난 요청(zod의 `requestSchema`)
#[derive(Debug, Clone, PartialEq)]
enum Request {
    Open(SizeRequest),
    Input(String),
    Resize(SizeRequest),
    Close,
}

#[derive(Debug, PartialEq)]
enum Parsed {
    Ok(Request),
    /// zod가 거절했다: 첫 문제의 글(`error.issues[0].message`)
    Invalid(String),
    /// Node와 같게 읽는다고 확신할 수 없다
    Unknown(&'static str),
}

const DISCRIMINATOR: &str = "Invalid discriminator value. Expected 'open' | 'input' | 'resize' | 'close'";

/// zod가 값의 모양을 말할 때의 이름(`received ...`)
fn received(value: Option<&JsValue>) -> &'static str {
    match value {
        None => "undefined",
        Some(JsValue::Null) => "null",
        Some(JsValue::Bool(_)) => "boolean",
        Some(JsValue::Num(_)) => "number",
        Some(JsValue::Str(_)) => "string",
        Some(JsValue::Arr(_)) => "array",
        Some(JsValue::Obj(_)) => "object",
    }
}

/// `z.number().int().min(1).max(1000)`가 값 하나에 내는 첫 문제의 글. 문제가 없으면 값
fn dimension(value: Option<&JsValue>) -> Result<f64, String> {
    const SAFE: f64 = 9_007_199_254_740_991.0;
    let Some(JsValue::Num(number)) = value else { return Err(format!("Invalid input: expected number, received {}", received(value))) };
    let number = *number;
    // 무한대(`1e400`): 서버에서 잰 글은 `received number`다(zod를 직접 부르면 `received Infinity`라고 쓰지만 서버의 답은 그렇지 않았다, 기준 사진 `terminal-route-body`)
    if number.is_infinite() {
        return Err("Invalid input: expected number, received number".to_owned());
    }
    // zod 4의 `int()`는 정수 검사와 안전한 정수 범위 검사를 `min`·`max`보다 먼저 한다
    if number.fract() != 0.0 {
        return Err("Invalid input: expected int, received number".to_owned());
    }
    if number > SAFE {
        return Err("Too big: expected int to be <=9007199254740991".to_owned());
    }
    if number < -SAFE {
        return Err("Too small: expected int to be >=-9007199254740991".to_owned());
    }
    if number < 1.0 {
        return Err("Too small: expected number to be >=1".to_owned());
    }
    if number > 1000.0 {
        return Err("Too big: expected number to be <=1000".to_owned());
    }
    Ok(number)
}

fn size_of(object: &js_json::JsObject) -> Result<SizeRequest, String> {
    // 객체의 키 순서대로 검사한다: cols가 먼저다
    let cols = dimension(object.get("cols"))?;
    let rows = dimension(object.get("rows"))?;
    Ok(SizeRequest { cols: Some(cols), rows: Some(rows) })
}

/// zod의 `requestSchema.safeParse(value)`. `value`가 `None`이면 `undefined`(읽지 못한 본문)
fn validate(value: Option<&JsValue>) -> Result<Request, String> {
    let Some(JsValue::Obj(object)) = value else { return Err(format!("Invalid input: expected object, received {}", received(value))) };
    let action = match object.get("action") {
        Some(JsValue::Str(action)) => action.as_str(),
        _ => return Err(DISCRIMINATOR.to_owned()),
    };
    match action {
        "open" => size_of(object).map(Request::Open),
        "resize" => size_of(object).map(Request::Resize),
        "input" => match object.get("data") {
            Some(JsValue::Str(data)) => match data.chars().count() {
                0 => Err("Too small: expected string to have >=1 characters".to_owned()),
                chars if chars > MAX_INPUT_CHARS => Err(format!("Too big: expected string to have <={MAX_INPUT_CHARS} characters")),
                _ => Ok(Request::Input(data.clone())),
            },
            other => Err(format!("Invalid input: expected string, received {}", received(other))),
        },
        "close" => Ok(Request::Close),
        _ => Err(DISCRIMINATOR.to_owned()),
    }
}

/// `requestSchema.safeParse(await request.json().catch(() => undefined))`. `request.json()`은 UTF-8 BOM을 떼고 잘못된 UTF-8은 U+FFFD로 읽는다.
/// JSON이 아닌 글은 `undefined`다. 짝 없는 서로게이트·깊이 상한을 넘은 글은 이 읽기가 Node와 같다고 확신할 수 없어 모른다(501)
fn parse_body(raw: &[u8]) -> Parsed {
    let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let text = String::from_utf8_lossy(raw);
    let value = match js_json::parse(&text) {
        Ok(value) => Some(value),
        Err(_) => match js_json::parse_lone_encoded(&text) {
            // JS도 읽지 못하는 글(깨진 JSON·빈 본문)
            Err(LoneParseError::Invalid) => None,
            Err(LoneParseError::TooDeep) | Ok(_) => return Parsed::Unknown("요청 본문을 Node와 같게 읽는다고 확신할 수 없습니다(짝 없는 서로게이트·너무 깊은 중첩)"),
        },
    };
    match validate(value.as_ref()) {
        Ok(request) => Parsed::Ok(request),
        Err(message) => Parsed::Invalid(message),
    }
}

async fn parse_request(raw: Bytes) -> Parsed {
    if raw.len() > MAX_BODY_BYTES {
        return Parsed::Unknown("요청 본문이 커서 읽지 않았습니다");
    }
    // 큰 본문(터미널 입력 덩어리)이 실행 스레드를 막지 않게 따로 돌린다
    tokio::task::spawn_blocking(move || parse_body(&raw)).await.unwrap_or(Parsed::Unknown("요청 본문을 읽다 오류가 났습니다"))
}

/// `POST /api/sessions/:id/terminal`. 순서(Node `route.ts`): 접근 검사 → 세션을 바꿀 권한(403) → 터미널로 쓸 수 있는 세션(403·404·409) → 본문 검사(400) → 만든 사람 검사(닫기만 건너뜀, 403) → 동작
pub(super) async fn write(app: &Arc<EngineApp>, user: &str, id: &str, headers: &HeaderMap, raw: Bytes) -> Response {
    let (shared, policy) = match prelude(app, headers).await {
        Ok(ready) => ready,
        Err(response) => return response,
    };
    {
        let engine = locked(&shared);
        if let Err(refusal) = manage_refusal(&engine, id, user, &policy).and_then(|()| target_refusal(app, &engine, id)) {
            return refusal.into_response();
        }
    }
    let request = match parse_request(raw).await {
        Parsed::Ok(request) => request,
        Parsed::Invalid(message) => return error_json(400, &format!("터미널 요청이 올바르지 않습니다: {message}")),
        Parsed::Unknown(reason) => return not_implemented(&format!("Node와 같은 답을 확신할 수 없어 답하지 않습니다: {reason}")),
    };
    // 닫기만 예외다(닫기가 아닌 동작의 기본은 "움직임"이다). 관리자도 남의 터미널을 닫을 수는 있다
    if request != Request::Close {
        let engine = locked(&shared);
        if let Err(refusal) = owner_refusal(app, &engine, id, user) {
            return refusal.into_response();
        }
    }
    // 여기부터 `id`는 위에서 권한을 확인한 그 글자다
    let core = app.terminals().clone();
    let id = id.to_owned();
    match request {
        Request::Open(size) => match app.open_terminal(&id, size).await {
            Ok(()) => json_body(200, "{\"ok\":true}".to_owned()),
            // 준비의 거절(범위 밖·node 없음)은 501, 열 수 없는 세션은 409, 열다 실패하면 502다(코어가 정한다)
            Err(failure) if failure.status == 501 => not_implemented(&failure.message),
            Err(failure) => error_json(failure.status, &failure.message),
        },
        Request::Input(data) => done(tokio::task::spawn_blocking(move || core.write(&id, &data)).await),
        Request::Resize(size) => done(tokio::task::spawn_blocking(move || core.resize(&id, size)).await),
        Request::Close => done(tokio::task::spawn_blocking(move || {
            core.close(&id);
            Ok(())
        })
        .await),
    }
}

type Done = Result<Result<(), super::terminal_core::TerminalError>, tokio::task::JoinError>;

/// 동작의 결과를 응답으로. 실패(패닉)는 삼키지 않고 500이다
fn done(result: Done) -> Response {
    match result {
        Ok(Ok(())) => json_body(200, "{\"ok\":true}".to_owned()),
        Ok(Err(error)) => error_json(error.status, &error.message),
        Err(_) => error_json(500, "터미널 요청을 처리하다 오류가 났습니다"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Env;
    use jangseung_guard::js_json::JsValue;
    use jangseung_session::SessionRecord;

    fn parsed(text: &str) -> Parsed {
        parse_body(text.as_bytes())
    }

    fn invalid(text: &str) -> String {
        match parsed(text) {
            Parsed::Invalid(message) => message,
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn 정상_요청은_모양대로_읽는다() {
        assert_eq!(parsed(r#"{"action":"open","cols":80,"rows":24}"#), Parsed::Ok(Request::Open(SizeRequest { cols: Some(80.0), rows: Some(24.0) })));
        assert_eq!(parsed(r#"{"action":"resize","rows":1000,"cols":1}"#), Parsed::Ok(Request::Resize(SizeRequest { cols: Some(1.0), rows: Some(1000.0) })));
        assert_eq!(parsed(r#"{"action":"input","data":"ls\n"}"#), Parsed::Ok(Request::Input("ls\n".to_owned())));
        assert_eq!(parsed(r#"{"action":"close","cols":"무시"}"#), Parsed::Ok(Request::Close));
        // 같은 키가 둘이면 뒤가 이긴다(JSON.parse)
        assert_eq!(parsed(r#"{"action":"open","cols":80,"rows":24,"action":"close"}"#), Parsed::Ok(Request::Close));
        // 1000.0·1.0e2는 정수다
        assert_eq!(parsed(r#"{"action":"open","cols":1.0e2,"rows":1000.0}"#), Parsed::Ok(Request::Open(SizeRequest { cols: Some(100.0), rows: Some(1000.0) })));
        // UTF-8 BOM은 뗀다
        assert!(matches!(parse_body(b"\xEF\xBB\xBF{\"action\":\"close\"}"), Parsed::Ok(Request::Close)));
    }

    /// 기대값은 Node에서 zod를 직접 돌려 얻었다(`apps/studio`의 zod 4.6.7, 첫 문제의 글)
    #[test]
    fn zod_글은_node가_낸_글과_같다() {
        let object = "Invalid input: expected object, received";
        assert_eq!(invalid(""), format!("{object} undefined"));
        assert_eq!(invalid("{"), format!("{object} undefined"));
        assert_eq!(invalid("null"), format!("{object} null"));
        assert_eq!(invalid("1"), format!("{object} number"));
        assert_eq!(invalid("\"x\""), format!("{object} string"));
        assert_eq!(invalid("false"), format!("{object} boolean"));
        assert_eq!(invalid("[]"), format!("{object} array"));
        for text in [r#"{}"#, r#"{"action":1}"#, r#"{"action":null}"#, r#"{"action":"nope"}"#, r#"{"action":"Open"}"#, r#"{"__proto__":{"action":"close"}}"#] {
            assert_eq!(invalid(text), DISCRIMINATOR, "{text}");
        }
        let number = "Invalid input: expected number, received";
        let table: [(&str, String); 22] = [
            (r#"{"action":"open"}"#, format!("{number} undefined")),
            (r#"{"action":"open","cols":80}"#, format!("{number} undefined")),
            (r#"{"action":"open","rows":24}"#, format!("{number} undefined")),
            (r#"{"action":"open","cols":0,"rows":24}"#, "Too small: expected number to be >=1".into()),
            (r#"{"action":"open","cols":-0,"rows":24}"#, "Too small: expected number to be >=1".into()),
            (r#"{"action":"open","cols":1001,"rows":24}"#, "Too big: expected number to be <=1000".into()),
            (r#"{"action":"open","cols":80,"rows":-1}"#, "Too small: expected number to be >=1".into()),
            (r#"{"action":"open","cols":0,"rows":0}"#, "Too small: expected number to be >=1".into()),
            (r#"{"action":"open","cols":0.5,"rows":24}"#, "Invalid input: expected int, received number".into()),
            (r#"{"action":"open","cols":-1.5,"rows":24}"#, "Invalid input: expected int, received number".into()),
            (r#"{"action":"open","cols":2000.5,"rows":24}"#, "Invalid input: expected int, received number".into()),
            (r#"{"action":"open","cols":5e-324,"rows":24}"#, "Invalid input: expected int, received number".into()),
            (r#"{"action":"open","cols":1e21,"rows":24}"#, "Too big: expected int to be <=9007199254740991".into()),
            (r#"{"action":"open","cols":-1e21,"rows":24}"#, "Too small: expected int to be >=-9007199254740991".into()),
            (r#"{"action":"open","cols":9007199254740992,"rows":24}"#, "Too big: expected int to be <=9007199254740991".into()),
            (r#"{"action":"open","cols":-9007199254740992,"rows":24}"#, "Too small: expected int to be >=-9007199254740991".into()),
            (r#"{"action":"open","cols":9007199254740991,"rows":24}"#, "Too big: expected number to be <=1000".into()),
            (r#"{"action":"open","cols":-9007199254740991,"rows":24}"#, "Too small: expected number to be >=1".into()),
            (r#"{"action":"open","cols":1e400,"rows":24}"#, format!("{number} number")),
            (r#"{"action":"open","cols":-1e400,"rows":24}"#, format!("{number} number")),
            (r#"{"action":"open","cols":"x","rows":"y"}"#, format!("{number} string")),
            (r#"{"action":"resize","cols":80,"rows":[]}"#, format!("{number} array")),
        ];
        for (text, expected) in table {
            assert_eq!(invalid(text), expected, "{text}");
        }
        for (text, kind) in [(r#"{"action":"open","cols":null,"rows":24}"#, "null"), (r#"{"action":"open","cols":true,"rows":24}"#, "boolean"), (r#"{"action":"open","cols":{},"rows":24}"#, "object")] {
            assert_eq!(invalid(text), format!("{number} {kind}"), "{text}");
        }
        let string = "Invalid input: expected string, received";
        assert_eq!(invalid(r#"{"action":"input"}"#), format!("{string} undefined"));
        assert_eq!(invalid(r#"{"action":"input","data":5}"#), format!("{string} number"));
        assert_eq!(invalid(r#"{"action":"input","data":null}"#), format!("{string} null"));
        assert_eq!(invalid(r#"{"action":"input","data":""}"#), "Too small: expected string to have >=1 characters");
    }

    #[test]
    fn 입력_길이는_글자_수로_센다_서로게이트_쌍은_한_글자다() {
        let json = |data: &str| format!("{{\"action\":\"input\",\"data\":{}}}", json_string(data));
        // 이모지(UTF-16으로는 2단위) 하나는 한 글자다: 262144개까지 지나고 262145개는 거절
        assert!(matches!(parsed(&json(&"😀".repeat(262_144))), Parsed::Ok(Request::Input(_))));
        assert_eq!(invalid(&json(&"😀".repeat(262_145))), "Too big: expected string to have <=262144 characters");
        assert!(matches!(parsed(&json(&"a".repeat(262_144))), Parsed::Ok(_)));
        assert_eq!(invalid(&json(&"a".repeat(262_145))), "Too big: expected string to have <=262144 characters");
    }

    #[test]
    fn 짝_없는_서로게이트는_node가_쓰는_그_글자로_읽고_읽는_방식이_갈리는_글은_모른다고_답한다() {
        // 짝 없는 서로게이트: JS는 그대로 받고 PTY에는 UTF-8로 쓸 때 U+FFFD가 된다(길이도 UTF-16 한 단위, UTF-8 세 바이트로 같다). 이 읽기는 처음부터 U+FFFD다
        assert_eq!(parsed(r#"{"action":"input","data":"\ud800"}"#), Parsed::Ok(Request::Input("\u{FFFD}".to_owned())));
        assert_eq!(parsed(r#"{"action":"input","data":"a\udc00b"}"#), Parsed::Ok(Request::Input("a\u{FFFD}b".to_owned())));
        // 서로게이트 쌍은 한 글자다
        assert_eq!(parsed(r#"{"action":"input","data":"\ud83d\ude00"}"#), Parsed::Ok(Request::Input("😀".to_owned())));
        // NUL로 시작하는 키는 JS는 받고 이 읽기(`parse`)는 못 읽는다: 모른다
        assert!(matches!(parsed("{\"\\u0000a\":1,\"action\":\"close\"}"), Parsed::Unknown(_)));
        // 깊이 상한을 넘은 글도 JS는 읽는다: 모른다
        assert!(matches!(parsed(&format!("{}{}", "[".repeat(5000), "]".repeat(5000))), Parsed::Unknown(_)));
    }

    #[test]
    fn 묶음_통로의_id는_node와_같게_정리한다() {
        let ids = |query: &str| split_ids(&format!("/api/terminals/stream{query}").parse::<Uri>().unwrap());
        assert_eq!(ids("?ids=a,b"), ["a", "b"]);
        assert_eq!(ids("?ids=a,,b,%20a%20,c,d,e"), ["a", "b", "c", "d"]);
        assert_eq!(ids("?ids=a+b,c"), ["a b", "c"]);
        assert_eq!(ids("?ids=&ids=x"), Vec::<String>::new(), "첫 값만 쓴다");
        assert_eq!(ids("?ids=%E3%80%80a%E3%80%80"), ["a"], "JS trim은 전각 공백도 뗀다");
        assert!(ids("").is_empty());
        assert!(ids("?other=a").is_empty());
    }

    #[test]
    fn 대기열은_상한에서_그_연결만_끊고_끝난_뒤에는_받지_않는다() {
        let outbox = Outbox::new(3);
        assert!(outbox.push("a".into()) && outbox.push("b".into()) && outbox.push("c".into()));
        assert!(!outbox.push("d".into()), "넷째는 상한을 넘는다");
        {
            let state = outbox.lock();
            assert!(state.overflowed);
            assert_eq!(state.frames.len(), 3, "넘친 조각은 쌓지 않고 쌓인 조각은 지키다");
        }
        assert!(!outbox.push("e".into()), "한 번 넘치면 더 받지 않는다");
        let other = Outbox::new(3);
        other.close();
        assert!(!other.push("x".into()));
        assert!(other.lock().frames.is_empty());
    }

    fn app(extra: &[(&str, &str)]) -> EngineApp {
        let mut pairs = vec![("HOME".to_owned(), "/nonexistent-home".to_owned())];
        pairs.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        EngineApp::new(std::path::PathBuf::from("/nonexistent-sessions"), Env::from_pairs(pairs))
    }

    fn with_session(id: &str, backend: &str, created_here: bool) -> Engine {
        let snapshot = jangseung_guard::js_json::object(vec![
            ("id", Some(JsValue::str(id))),
            ("status", Some(JsValue::str("idle"))),
            ("mode", Some(JsValue::str("claude-code"))),
            ("backend", Some(JsValue::str(backend))),
            ("owner", Some(JsValue::str("local"))),
        ]);
        let mut engine = Engine::new();
        let entry = if created_here { super::super::table::Entry::created(snapshot, SessionRecord::new(true), "2026-12-02T00:00:00.000Z".to_owned(), "studio-demo-abc123".to_owned()) } else { super::super::table::Entry::live(snapshot, SessionRecord::new(true), "2026-12-02T00:00:00.000Z".to_owned()) };
        assert!(engine.insert_live(entry.unwrap()));
        engine
    }

    #[test]
    fn 세션을_터미널로_쓸_수_있는지는_node의_순서로_거절한다() {
        // 개인 PC(이 컴퓨터 방식): 실험 스위치가 없으면 실험 백엔드의 까닭이 먼저, 있으면 다음 판정으로 간다
        let personal = app(&[]);
        assert_eq!(target_refusal(&personal, &Engine::new(), "x"), Err(Refusal::Deny(404, NOT_FOUND.to_owned())));
        assert_eq!(target_refusal(&personal, &with_session("x", "claude-code", false), "x"), Err(Refusal::Deny(409, STOPPED.to_owned())), "보관 세션");
        assert_eq!(target_refusal(&personal, &with_session("x", "claude-code", true), "x"), Err(Refusal::Unknown(CREATING.to_owned())), "만드는 중(켜기 값 없음)");
        for (backend, label) in [("commandcode", "Command Code"), ("opencode", "OpenCode"), ("gemini", "Gemini")] {
            let engine = with_session("x", backend, true);
            assert_eq!(target_refusal(&personal, &engine, "x"), Err(Refusal::Deny(409, format!("{label} 세션 터미널은 실험 기능이라 JANGSEUNG_EXPERIMENTAL=1이 필요합니다"))), "{backend}");
            // 실험 스위치를 켜면 이 판정을 지나 다음(만드는 중)으로 간다
            assert_eq!(target_refusal(&app(&[("JANGSEUNG_EXPERIMENTAL", "1")]), &engine, "x"), Err(Refusal::Unknown(CREATING.to_owned())), "{backend}");
        }
        // 컨테이너 방식(실험)에서는 이 CLI들이 컨테이너 방식 거절이다
        let container = app(&[("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")]);
        assert_eq!(
            target_refusal(&container, &with_session("x", "gemini", true), "x"),
            Err(Refusal::Deny(409, "Gemini 세션은 이 컴퓨터 방식 터미널(JANGSEUNG_TERMINAL=host)에서만 띄웁니다. 컨테이너 방식은 지원하지 않습니다".to_owned()))
        );
        // 쓸 수 없는 서버는 세션이 없어도 403이다(없는 세션 404보다 앞)
        let typo = app(&[("JANGSEUNG_TERMINAL", "kontainer")]);
        assert_eq!(target_refusal(&typo, &Engine::new(), "x"), Err(Refusal::Deny(403, create::terminal_closed_message(typo.env()))));
        // 표에 있는 id가 `plain_id`가 아니면(같은 id를 PTY에 쓴다고 확신할 수 없다) 모른다
        assert!(matches!(target_refusal(&personal, &with_session("a/b", "claude-code", true), "a/b"), Err(Refusal::Unknown(_))));
        assert_eq!(target_refusal(&personal, &with_session("x", "claude-code", true), "a/b"), Err(Refusal::Deny(404, NOT_FOUND.to_owned())), "표에 없는 이상한 id는 Node처럼 없는 세션이다");
    }

    #[test]
    fn 만든_사람_검사는_이름이_정확히_같을_때만_연다() {
        let none = app(&[]);
        let proxy = app(&[("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", "0123456789abcdef0123456789abcdef-secret"), ("JANGSEUNG_AUTH_ADMINS", "root")]);
        let engine = with_session("x", "claude-code", true);
        // 인증을 끈 모드는 늘 통과(세션 존재 여부도 보지 않는다)
        assert_eq!(owner_refusal(&none, &Engine::new(), "x", "누구든"), Ok(()));
        // 서버 방식: 만든 사람(local)과 이름이 정확히 같을 때만. 관리자·대소문자·공백·정규화가 다른 이름은 안 된다
        assert_eq!(owner_refusal(&proxy, &engine, "x", "local"), Ok(()));
        let only = Err(Refusal::Deny(403, "이 세션의 터미널은 local님만 움직일 수 있습니다. 관리자는 보고 닫을 수만 있습니다".to_owned()));
        for user in ["root", "Local", "local ", " local", "locaI", "local\u{200b}"] {
            assert_eq!(owner_refusal(&proxy, &engine, "x", user), only, "{user:?}");
        }
        assert_eq!(owner_refusal(&proxy, &Engine::new(), "x", "local"), Err(Refusal::Deny(404, NOT_FOUND.to_owned())), "없는 세션은 통과하지 않는다");
        // 만든 사람이 없거나 빈 글자인 세션은 아무도 못 움직인다
        for owner in [None, Some(JsValue::str(""))] {
            let mut pairs = vec![("id", Some(JsValue::str("y"))), ("status", Some(JsValue::str("idle"))), ("backend", Some(JsValue::str("claude-code")))];
            pairs.push(("owner", owner));
            let mut table = Engine::new();
            table.insert_live(super::super::table::Entry::created(jangseung_guard::js_json::object(pairs), SessionRecord::new(true), "2026-12-02T00:00:00.000Z".to_owned(), "studio-demo-abc123".to_owned()).unwrap());
            assert_eq!(owner_refusal(&proxy, &table, "y", "local"), Err(Refusal::Deny(403, "만든 사람이 기록되지 않은 세션이라 터미널을 움직일 수 없습니다".to_owned())));
        }
        // 글자가 아닌 만든 사람은 이름과 같을 수 없고 글을 확신할 수 없어 501이다
        let mut odd = Engine::new();
        odd.insert_live(
            super::super::table::Entry::created(
                jangseung_guard::js_json::object(vec![("id", Some(JsValue::str("z"))), ("status", Some(JsValue::str("idle"))), ("owner", Some(JsValue::Num(5.0)))]),
                SessionRecord::new(true),
                "2026-12-02T00:00:00.000Z".to_owned(),
                "studio-demo-abc123".to_owned(),
            )
            .unwrap(),
        );
        assert!(matches!(owner_refusal(&proxy, &odd, "z", "5"), Err(Refusal::Unknown(_))));
        // 인증 설정을 읽지 못하면(모르는 모드) 연다고 하지 않는다
        let broken = app(&[("JANGSEUNG_AUTH", "nope")]);
        assert!(matches!(owner_refusal(&broken, &engine, "x", "local"), Err(Refusal::Unknown(_))));
    }
}
