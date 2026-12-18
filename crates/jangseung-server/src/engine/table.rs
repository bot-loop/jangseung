//! 세션 표(`sessions.ts`의 `store.sessions`와 `archived`): 살아 있는 세션과 이전 프로세스가 남긴 보관 세션(ADR-254).
//!
//! 두 표는 `Map`처럼 넣은 순서를 지킨다(목록은 살아 있는 세션 다음에 보관 세션이고, 같은 `updatedAt`이면 이 순서가 남는다).

use jangseung_guard::js_json::{JsObject, JsValue};
use jangseung_session::store::{build_session_bytes, session_file};
use jangseung_session::SessionRecord;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

use super::boot_run::LiveBoot;
use super::json_out;
use super::snapshot::SnapshotView;

/// 표의 세션 하나
pub struct Entry {
    id: String,
    /// 보관 세션을 읽어 온 폴더(`<root>/<항목 이름>`). 살아 있는 세션은 없다
    home: Option<PathBuf>,
    snapshot: JsValue,
    /// 살아 있는 세션은 `session.updatedAt`(글자), 보관 세션은 저장 파일의 `savedAt`(읽은 그대로. 글자가 아닐 수 있고, 없을 수 있다)
    updated_at: Option<JsValue>,
    record: SessionRecord,
    /// 보관 세션이 읽은 저장 상태에서 `history`를 뺀 것(`entry.data`). 뒤 조각(이어받기·지우기·저장)이 쓴다
    data: Option<JsValue>,
    /// 이벤트를 듣는 쪽(`listeners`). 되감기 뒤에 생기는 이벤트를 `JSON.stringify(event)` 글자로 받는다
    listeners: Vec<UnboundedSender<String>>,
    /// 세션별 잠금(ADR-257). 저장 파일을 쓰는 쪽(정리의 늦은 저장)과 세션을 지우는 쪽(표에서 빼기 + 폴더 지우기)이 같은 잠금을 잡는다.
    /// 표 전체의 잠금과 다르다: 이 잠금은 파일 작업을 하는 동안 들고 있을 수 있고, 표를 읽는 다른 요청을 막지 않는다
    session_lock: Arc<tokio::sync::Mutex<()>>,
    /// 이 프로세스가 만든 살아 있는 세션만 있다(ADR-263). 종료 정리가 쓴다
    live: Option<LiveMeta>,
}

/// 이 프로세스가 만든 세션의 정리·켜기에 필요한 값
#[derive(Debug, Clone)]
pub struct LiveMeta {
    /// 샌드박스 id(`studio-<프로젝트>-<6자>`)
    pub sandbox_id: String,
    /// 켜기에 쓰는 값(만든 샌드박스·읽은 프로젝트·서비스 선택·상태 핸들·취소 신호, ADR-265). 만들기가 끝날 때 붙는다. `Debug`는 이름과 상태만 찍는다
    pub boot: Option<Arc<LiveBoot>>,
}

impl Entry {
    /// 살아 있는 세션. 스냅샷은 객체이고 `id`가 글자여야 한다
    pub fn live(snapshot: JsValue, record: SessionRecord, updated_at: String) -> Option<Self> {
        let id = SnapshotView::new(&snapshot)?.id()?.to_owned();
        Some(Self { id, home: None, snapshot, updated_at: Some(JsValue::Str(updated_at)), record, data: None, listeners: Vec::new(), session_lock: Arc::default(), live: None })
    }

    /// 이 프로세스가 만든 세션(`createSession`이 맵에 넣는 것). 샌드박스 id를 쥔다
    pub fn created(snapshot: JsValue, record: SessionRecord, updated_at: String, sandbox_id: String) -> Option<Self> {
        let mut entry = Self::live(snapshot, record, updated_at)?;
        entry.live = Some(LiveMeta { sandbox_id, boot: None });
        Some(entry)
    }

    /// 이 프로세스가 만든 세션인가(보관 세션이 아니다). 바꾸는 라우트는 이 세션을 옮기지 않았다
    pub fn is_created_here(&self) -> bool {
        self.live.is_some()
    }

    pub fn live_meta(&self) -> Option<&LiveMeta> {
        self.live.as_ref()
    }

    /// 켜기에 쓰는 값(이 프로세스가 만든 세션이고 만들기가 끝났을 때만 있다)
    pub fn live_boot(&self) -> Option<Arc<LiveBoot>> {
        self.live.as_ref()?.boot.clone()
    }

    /// 만들기가 끝날 때 켜기에 쓰는 값을 붙인다. 이 프로세스가 만든 세션이 아니면 붙이지 않고 `false`
    pub(super) fn set_boot(&mut self, boot: Arc<LiveBoot>) -> bool {
        match &mut self.live {
            Some(meta) => {
                meta.boot = Some(boot);
                true
            }
            None => false,
        }
    }

    /// 다시 켜기(`resumeSession`, ADR-347·371): 같은 id의 새 세션으로 바꿔 끼운다. 스냅샷·기록·샌드박스 id·켜기 값을 갈고 `updatedAt`을 지금으로 한다.
    /// 듣는 쪽(`listeners`)과 세션별 잠금은 그대로 넘겨받는다(Node도 열려 있는 화면의 구독을 넘겨받는다).
    /// **보관 세션(이전 서버가 남긴 세션)도 바꿔 끼운다**: 읽어 온 폴더와 저장 상태(`home`·`data`)를 비우고 이 프로세스가 만든 세션이 된다(Node의 `archived.delete(id)` + `store.sessions.set`).
    /// 저장·지우기·터미널은 그 뒤부터 만든 세션과 같은 길로 간다
    pub(super) fn resume_swap(&mut self, snapshot: JsValue, record: SessionRecord, sandbox_id: String, boot: Arc<LiveBoot>, at: String) -> bool {
        match &mut self.live {
            Some(meta) => {
                meta.sandbox_id = sandbox_id;
                meta.boot = Some(boot);
            }
            None => {
                self.live = Some(LiveMeta { sandbox_id, boot: Some(boot) });
                self.home = None;
                self.data = None;
            }
        }
        self.snapshot = snapshot;
        self.record = record;
        self.updated_at = Some(JsValue::Str(at));
        true
    }

    /// 듣는 쪽 모두에게 되감기 열(`replay`)을 보낸다(다시 켜기가 바꿔 끼운 뒤 `for (const listener of session.listeners) replay(session, listener)`). 끊긴 쪽은 뺀다
    pub(super) fn send_replay(&mut self, events: &[String]) {
        self.listeners.retain(|listener| events.iter().all(|event| listener.send(event.clone()).is_ok()));
        super::agents_pulse::notify();
    }

    /// 스냅샷 거울을 고친다(`session.snapshot.x = …`). 켜기 흐름이 쓴다
    pub(super) fn snapshot_mut(&mut self) -> &mut JsValue {
        &mut self.snapshot
    }

    /// `emit(session, event)`: 기록에 쌓고 `updatedAt`을 바꾸고 듣는 쪽에 보낸다. `event`는 `JSON.stringify(event)` 글자다. 기록에 쌓지 못하면(JSON이 아님) 알린다
    pub fn emit_event(&mut self, event: &JsValue, at: String) -> Result<(), String> {
        let text = json_out::stringify(event);
        let outcome = self.record.push(text.clone())?;
        if outcome.schedule {
            self.updated_at = Some(JsValue::Str(at));
        }
        self.listeners.retain(|listener| listener.send(text.clone()).is_ok());
        // desk의 목록 통로가 다시 계산하게 알린다. 로그 줄은 너무 잦고 목록에 보이지 않으므로 뺀다(`emit`의 `notifyAgentsChanged`)
        if event.prop("type").and_then(JsValue::as_str) != Some("log") {
            super::agents_pulse::notify();
        }
        Ok(())
    }

    pub(super) fn archived(id: String, home: PathBuf, snapshot: JsValue, data: JsValue, updated_at: Option<JsValue>, record: SessionRecord) -> Self {
        Self { id, home: Some(home), snapshot, updated_at, record, data: Some(data), listeners: Vec::new(), session_lock: Arc::default(), live: None }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// 세션별 잠금을 건네받는다(표의 잠금을 놓은 뒤에 `lock_owned`로 기다린다)
    pub fn session_lock(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.session_lock.clone()
    }

    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    pub fn snapshot(&self) -> &JsValue {
        &self.snapshot
    }

    /// 스냅샷의 보기. 표에 넣을 때 객체임을 확인했으므로 늘 있다
    pub fn view(&self) -> Option<SnapshotView<'_>> {
        SnapshotView::new(&self.snapshot)
    }

    pub fn updated_at(&self) -> Option<&JsValue> {
        self.updated_at.as_ref()
    }

    /// `session.updatedAt = new Date().toISOString()`(이름 바꾸기가 쓴다)
    pub(super) fn set_updated_at(&mut self, at: String) {
        self.updated_at = Some(JsValue::Str(at));
    }

    pub fn record(&self) -> &SessionRecord {
        &self.record
    }

    pub fn data(&self) -> Option<&JsValue> {
        self.data.as_ref()
    }

    /// 이벤트를 듣는 쪽을 더한다(`listeners.add`). 되감기 열을 읽은 같은 잠금 안에서 불러야 사이의 이벤트를 놓치지 않는다
    pub fn add_listener(&mut self, listener: UnboundedSender<String>) {
        self.listeners.push(listener);
    }

    /// 듣는 쪽 모두에게 이벤트를 보낸다. 끊긴 쪽은 뺀다
    fn emit(&mut self, event: &JsValue) {
        let text = json_out::stringify(event);
        self.listeners.retain(|listener| listener.send(text.clone()).is_ok());
        super::agents_pulse::notify();
    }

    /// 샌드박스 정리가 끝났을 때의 표 갱신(`cleanupSandbox`의 끝): 스냅샷의 `error`를 바꾸고 듣는 쪽에 `status` 이벤트를 보낸다.
    /// `saved`가 있으면(정리가 성공했을 때만 준다) 저장 상태(`entry.data`)의 `savedAt`·`owner`·`snapshot`도 바꾼다(목록의 `updatedAt`이 `savedAt`이다)
    pub(super) fn finish_sandbox_cleanup(&mut self, error: &str, saved: Option<(&str, f64)>) {
        if let JsValue::Obj(object) = &mut self.snapshot {
            object.set("error", JsValue::str(error));
        }
        let mut event = JsObject::new();
        event.set("type", JsValue::str("status"));
        event.set("status", JsValue::str("stopped"));
        event.set("error", JsValue::str(error));
        self.emit(&JsValue::Obj(event));
        let Some((saved_at, pid)) = saved else { return };
        if let Some(JsValue::Obj(data)) = &mut self.data {
            data.set("savedAt", JsValue::str(saved_at));
            let mut owner = JsObject::new();
            owner.set("pid", JsValue::Num(pid));
            data.set("owner", JsValue::Obj(owner));
            data.set("snapshot", self.snapshot.clone());
        }
        self.updated_at = Some(JsValue::str(saved_at));
    }

    /// 저장 파일의 자리와 바이트(`writeStoredSession`): 쓰는 곳은 저장 파일의 경로 글자가 아니라 이 세션을 읽어 온 폴더다. 바이트는 이 호출 안에서 만든다(같은 순간의 기록).
    /// `splitPersisted`처럼 `version`·`savedAt`·`owner`·`snapshot`이 앞(head)에 그 순서로 오고(없는 키는 빠진다) 나머지는 history 뒤(tail)에 JS 객체의 순서로 온다. history는 전체를 쓴다
    pub fn stored_file(&self) -> Result<(PathBuf, Vec<u8>), String> {
        let home = self.home.as_ref().ok_or("읽어 온 폴더가 없어 저장할 자리를 모릅니다")?;
        let Some(JsValue::Obj(data)) = &self.data else { return Err("저장 상태가 객체가 아닙니다".to_owned()) };
        let mut head = JsObject::new();
        let mut tail = JsObject::new();
        for (key, value) in data.entries_js_order() {
            match key {
                "version" | "savedAt" | "owner" | "snapshot" => {}
                _ => tail.set(key, value.clone()),
            }
        }
        for key in ["version", "savedAt", "owner", "snapshot"] {
            if let Some(value) = data.get(key) {
                head.set(key, value.clone());
            }
        }
        let bytes = build_session_bytes(&self.record, &json_out::stringify(&JsValue::Obj(head)), &json_out::stringify(&JsValue::Obj(tail)), false)?;
        Ok((session_file(home), bytes))
    }
}

/// 세션 표(ADR-254). 복구가 올린 보관 세션과 이 프로세스가 만든 세션(ADR-263)이 든다
#[derive(Default)]
pub struct Engine {
    live: Vec<Entry>,
    archived: Vec<Entry>,
    /// 세션마다 기억하는 바뀐 파일 수(`pendingFilesCache`, ADR-341). 표마다(서버마다) 하나다. 작업 복사본의 기준을 바꾸는 쪽이 표만 쥐고도 기억을 버릴 수 있게 여기 둔다(#1895)
    pending_files: std::sync::Arc<super::agents_pending::PendingFiles>,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    /// 바뀐 파일 수의 기억(`agents_pending::of`가 꺼낸다)
    pub fn pending_files(&self) -> &std::sync::Arc<super::agents_pending::PendingFiles> {
        &self.pending_files
    }

    /// 살아 있는 세션을 넣는다. 같은 id가 이미 있으면 넣지 않고 `false`다(`createSession`의 "세션 id가 이미 쓰이고 있어" 검사)
    pub fn insert_live(&mut self, entry: Entry) -> bool {
        if self.contains(entry.id()) {
            return false;
        }
        self.live.push(entry);
        true
    }

    pub(super) fn insert_archived(&mut self, entry: Entry) {
        self.archived.push(entry);
    }

    /// `store.sessions.has(id) || archived.has(id)`
    pub fn contains(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    /// `store.sessions.get(id) ?? archived.get(id)`: 살아 있는 세션이 먼저다
    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.live.iter().find(|entry| entry.id() == id).or_else(|| self.archived.iter().find(|entry| entry.id() == id))
    }

    /// 살아 있는 세션 다음에 보관 세션, 각각 넣은 순서
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.live.iter().chain(self.archived.iter())
    }

    pub fn len(&self) -> usize {
        self.live.len() + self.archived.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 표의 세션 하나를 바꿀 수 있게 꺼낸다(`get`과 같은 순서)
    pub fn entry_mut(&mut self, id: &str) -> Option<&mut Entry> {
        if let Some(at) = self.live.iter().position(|entry| entry.id() == id) {
            return self.live.get_mut(at);
        }
        self.archived.iter_mut().find(|entry| entry.id() == id)
    }

    /// 표에서 세션 하나를 뺀다(`store.sessions.delete(id)`·`archived.delete(id)`). 빠진 세션을 돌려준다
    pub fn remove(&mut self, id: &str) -> Option<Entry> {
        if let Some(at) = self.live.iter().position(|entry| entry.id() == id) {
            return Some(self.live.remove(at));
        }
        let at = self.archived.iter().position(|entry| entry.id() == id)?;
        Some(self.archived.remove(at))
    }
}
