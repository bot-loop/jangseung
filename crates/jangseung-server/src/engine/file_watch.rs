//! 켠 세션의 작업 폴더 파일 감시(`watchFiles`·`watchProjectFiles`, `apps/studio/lib/server/sessions.ts`·`lib/server/file-watch.ts`, ADR-346, #1854).
//! 서비스 안에서 명령이 만든 파일처럼 에이전트 도구를 거치지 않은 변경도 코드 화면이 다시 불러오게 하는 **알림**이다. 판정·게이트·허용은 이 값을 읽지 않는다.
//!
//! Node와 같은 것
//! - 시작: 켜기가 `ready`로 끝나 거울에 옮긴 직후(`applyStatus`의 ready 갈래). 이미 감시가 살아 있으면 새로 만들지 않는다(`if (session.fileWatcher) return`).
//! - 대상: 세션 프로젝트의 루트(`session.project.root`) 아래 전부. 구간 하나라도 `isDeniedPath`(생성물 폴더·`.env` 계열·작업 공간이 숨기는 이름·릴레이 임시 이름)면 뺀다
//!   (`agents_pending::is_denied_path`, 같은 규칙).
//! - 묶기: 첫 변경을 본 때부터 0.5초(`debounceMs = 500`) 안의 변경을 한 번으로 묶는다. 알릴 때 스냅샷 `fileRevision`을 `(?? 0) + 1`로 올리고 `{type:'files_changed', revision}`을 낸다.
//!   `files_changed`는 기록에 쌓지 않는 이벤트라 저장을 예약하지 않는다(올린 값은 다음 저장에 실린다).
//! - 멈추기·지우기·종료 뒤에는 알리지 않는다(`if (session.stop.signal.aborted) return`). 멈추기의 `close_file_watcher`가 감시를 닫고 묶던 알림은 버린다(`clearTimeout`).
//! - 감시를 시작하지 못하면(루트를 읽지 못함) 서버 로그만 남기고 세션은 그대로다.
//!
//! Node와 다른 것
//! - **알아채는 방법**: Node는 OS 알림(`fs.watch` 재귀)이고 이 엔진은 `notify` 의존성을 더하지 않고 **훑어보기(폴링)**다(터미널 감시 ADR-277과 같은 선택).
//!   `poll`(기본 0.2초)마다 루트 아래를 `lstat`으로 훑어 경로마다 종류·크기·수정 시각·변경 시각·권한·inode를 견준다. 다르면 변경이다.
//!   그래서 Node보다 첫 변경을 최대 `poll`만큼 늦게 알아채고, 묶는 창도 그만큼 늦게 열린다(Node가 둘로 나눌 변경을 최대 `poll`만큼 더 묶을 수 있다).
//!   훑는 사이에 생겼다 지워진 파일은 보지 못한다(Node는 본다). 창이 닫힐 때 한 번 더 훑어 창 안의 변경을 같은 알림에 넣는다.
//! - 디렉터리는 있는지와 종류만 본다(수정 시각은 보지 않는다): 숨기는 이름(`.env`)을 만들고 지우면 부모 디렉터리의 시각이 바뀌는데, Node는 그 파일의 알림만 받아 거른다.
//! - 숨기는 폴더(`node_modules`·`.git` 등)는 내려가지 않는다(Node는 알림을 받은 뒤 거른다. 결과는 같다). 링크는 따라가지 않는다. 읽지 못한 하위 폴더는 그 안을 비어 있는 것으로 본다.
//! - 훑기가 오래 걸리면(큰 폴더) 다음 훑기까지 걸린 시간의 `SCAN_SHARE - 1`배를 쉰다(훑기가 시간의 1/`SCAN_SHARE`를 넘지 않게).
//! - 감시가 끝났다가(멈춘 뒤) 다시 `ready`가 되면 새로 시작한다(Node는 닫은 감시를 들고 있어 다시 만들지 않는다. 이 엔진에는 다시 켜기 라우트가 없어 닿는 길은 `failed` 뒤 다시 켜기뿐이다).
//! - 내 폴더(local) 방식이면 알린 직후 그 창에서 **만들거나 지운 경로**(`renamed`)를 개발 서버에 알린다(`relayChanges`, `local_relay`, ADR-355).
//!   Node는 OS 알림의 `rename` 종류로 모은다. 이 엔진은 훑기끼리 견주어 모은다: 앞 훑기에 없던 경로·사라진 경로·종류가 바뀐 경로·디렉터리가 아니면서 inode가 바뀐 경로(이름 바꾸기로 저장).
//!   창 안의 훑기마다 모아 창이 닫힐 때 한 번에 넘기고 비운다. 알림은 이 작업 안의 일꾼이 차례로 한다(훑기는 기다리지 않는다).
//!
//! 이 Future가 버려지면: 감시는 따로 띄운 작업이다. 취소하면 작업이 끝난다. 돌던 훑기(`spawn_blocking`)는 취소되지 않고 끝까지 돈 뒤 결과가 버려진다(짧다).
//! 알림 일꾼은 같은 작업 안에서 돌아 함께 끝난다(도는 docker 자식은 버려지면서 죽는다).
//! 시작 쪽(`boot_run`의 `finish`)이 처음 훑기를 기다리는 중에 버려지면 감시는 시작되지 않는다(켜기 작업은 따로 띄운 작업이라 버려지지 않는다).
//! 패닉하면: 작업의 패닉을 잡아 서버 로그에만 남기고 이 감시만 끝난다(세션 상태·다른 감시는 그대로). 처음 훑기가 패닉하면 감시를 시작하지 않는다.
//! 종료 신호가 오면: `LiveBoot::cancel`이 `Watchers::cancel_all`로 이 감시의 취소 신호도 올린다. 묶던 알림은 버린다.

use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jangseung_guard::js_json::{object, JsValue};
use jangseung_io::container_verify::Cancel;
use tokio::time::Instant;

use super::agents_pending::is_denied_path;
use super::boot_run::LiveBoot;
use super::cleanup::iso_now;
use super::serve::{locked, Shared};

/// 훑는 주기의 기본값
pub const FILE_POLL: Duration = Duration::from_millis(200);
/// 첫 변경부터 이 시간 안의 변경을 한 번으로 묶는다(`debounceMs = 500`)
pub const FILE_DEBOUNCE: Duration = Duration::from_millis(500);
/// 훑기가 감시 시간의 1/이 값을 넘지 않게 쉰다
const SCAN_SHARE: u32 = 10;

/// 경로 하나의 모습. 디렉터리는 종류만 본다(`kind`만 쓰고 나머지는 0)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    kind: Kind,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    mode: u32,
    ino: u64,
    dev: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Dir,
    Link,
    Other,
}

/// 루트 아래 경로(루트에서 본 `/` 구분 상대 경로) → 모습
pub type Tree = HashMap<String, Stamp>;

fn stamp(meta: &std::fs::Metadata) -> Stamp {
    let file_type = meta.file_type();
    let kind = if file_type.is_symlink() {
        Kind::Link
    } else if file_type.is_dir() {
        Kind::Dir
    } else if file_type.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    if kind == Kind::Dir {
        // 디렉터리의 시각은 숨기는 이름의 자식이 생기고 지워져도 바뀐다. 있는지와 종류만 본다
        return Stamp { kind, len: 0, mtime: (0, 0), ctime: (0, 0), mode: 0, ino: 0, dev: 0 };
    }
    Stamp { kind, len: meta.len(), mtime: (meta.mtime(), meta.mtime_nsec()), ctime: (meta.ctime(), meta.ctime_nsec()), mode: meta.mode(), ino: meta.ino(), dev: meta.dev() }
}

/// 루트 아래를 훑는다. 루트를 읽지 못하면 `Err`다. 숨기는 경로는 넣지 않고 그 아래로 내려가지 않는다. 링크는 따라가지 않는다.
/// 하위 폴더를 읽지 못하면 그 폴더만 넣고 안은 비어 있는 것으로 본다(사라지는 중인 폴더가 감시를 멈추지 않게)
pub fn scan(root: &Path) -> Result<Tree, String> {
    let mut tree = Tree::new();
    let mut stack: Vec<(PathBuf, String)> = Vec::new();
    let first = std::fs::read_dir(root).map_err(|error| format!("작업 폴더를 읽지 못했습니다: {error}"))?;
    visit(first, root, "", &mut tree, &mut stack);
    while let Some((dir, prefix)) = stack.pop() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            visit(entries, &dir, &prefix, &mut tree, &mut stack);
        }
    }
    Ok(tree)
}

fn visit(entries: std::fs::ReadDir, dir: &Path, prefix: &str, tree: &mut Tree, stack: &mut Vec<(PathBuf, String)>) {
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // 부모 구간은 이미 걸러졌으므로 새 이름만 본다(`isDeniedPath`는 구간마다 보므로 결과가 같다. 이름 안의 `\`도 같은 함수가 구간으로 나눈다)
        if is_denied_path(&name) {
            continue;
        }
        let relative = if prefix.is_empty() { name.into_owned() } else { format!("{prefix}/{name}") };
        let path = dir.join(entry.file_name());
        // 링크를 따라가지 않는다(`lstat`). 그 사이 사라진 항목은 없는 것이다
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        let stamp = stamp(&meta);
        if stamp.kind == Kind::Dir {
            stack.push((path, relative.clone()));
        }
        tree.insert(relative, stamp);
    }
}

/// 감시가 쓰는 값(켜기가 끝날 때 한 번 모은다)
pub(super) struct FileWatchCtx {
    pub shared: Shared,
    pub id: String,
    pub boot: Arc<LiveBoot>,
    pub root: PathBuf,
    pub poll: Duration,
    pub debounce: Duration,
    /// 시험용: 첫 걸음에서 패닉한다
    pub panic: bool,
    /// 내 폴더 방식이면 폴더 변경 알림의 값(`relayChanges`, ADR-355). 작업 복사본 방식은 없다
    pub relay: Option<super::local_relay::RelayCtx>,
}

impl FileWatchCtx {
    pub(super) fn silent(&self, cancel: &Cancel) -> bool {
        self.boot.is_cancelled() || cancel.is_cancelled()
    }

    /// `fileRevision`을 올리고 `files_changed`를 낸다. 취소 신호를 표 잠금 안에서 본다(멈추기의 `mark_services_stopped`는 신호를 올린 뒤 이 잠금을 잡는다).
    /// 냈으면 그때 스냅샷 상태가 `ready`였는가다(`relayChanges`의 `snapshot.status !== 'ready'` 거름). 내지 않았으면 `None`이다
    fn bump(&self, cancel: &Cancel) -> Option<bool> {
        let mut table = locked(&self.shared);
        if self.silent(cancel) {
            return None;
        }
        let entry = table.entry_mut(&self.id)?;
        let ready = entry.snapshot().prop("status").and_then(JsValue::as_str) == Some("ready");
        let JsValue::Obj(snapshot) = entry.snapshot_mut() else { return None };
        // `(session.snapshot.fileRevision ?? 0) + 1`: 이 감시만 쓰는 값이라 늘 수다
        let revision = match snapshot.get("fileRevision") {
            Some(JsValue::Num(number)) => number + 1.0,
            _ => 1.0,
        };
        snapshot.set("fileRevision", JsValue::Num(revision));
        let event = object(vec![("type", Some(JsValue::str("files_changed"))), ("revision", Some(JsValue::Num(revision)))]);
        if let Err(reason) = entry.emit_event(&event, iso_now()) {
            eprintln!("[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다 {}: {reason}", self.id);
        }
        Some(ready)
    }
}

/// 두 훑기 사이에 **만들거나 지운 경로**(Node `fs.watch`의 `rename`에 해당)를 `out`에 더한다: 한쪽에만 있는 경로, 종류가 바뀐 경로,
/// 디렉터리가 아니면서 같은 이름의 다른 파일이 된 경로(inode·장치가 바뀜, 이름 바꾸기로 저장). 내용만 바뀐 파일은 넣지 않는다
pub(super) fn renamed_between(old: &Tree, new: &Tree, out: &mut BTreeSet<String>) {
    for (path, stamp) in new {
        let renamed = match old.get(path) {
            None => true,
            Some(before) => before.kind != stamp.kind || (stamp.kind != Kind::Dir && (before.ino, before.dev) != (stamp.ino, stamp.dev)),
        };
        if renamed {
            out.insert(path.clone());
        }
    }
    for path in old.keys() {
        if !new.contains_key(path) {
            out.insert(path.clone());
        }
    }
}

/// 루트를 다른 스레드에서 훑는다. 취소되면 기다리지 않는다(`None`). 훑기가 패닉하면 `Err`다
async fn scan_off_thread(root: &Path, cancel: &Cancel) -> Option<Result<Result<Tree, String>, String>> {
    let root = root.to_path_buf();
    let job = tokio::task::spawn_blocking(move || scan(&root));
    tokio::select! {
        joined = job => Some(joined.map_err(|error| format!("파일 감시의 훑기가 비정상으로 끝났습니다: {error}"))),
        _ = cancel.cancelled() => None,
    }
}

/// 처음 훑기(감시를 시작하기 전에 지금 모습을 잡는다). 루트를 읽지 못했거나 훑기가 패닉하면 까닭이다
pub(super) async fn first_scan(root: &Path) -> Result<Tree, String> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || scan(&root)).await.map_err(|error| format!("파일 감시의 처음 훑기가 비정상으로 끝났습니다: {error}"))?
}

/// 감시 본체. 취소될 때까지 돈다. 내 폴더 방식이면 알림 일꾼(`local_relay::relay_worker`)을 같은 작업 안에서 함께 돌린다(작업이 끝나면 함께 끝난다)
pub(super) async fn watch_files(ctx: Arc<FileWatchCtx>, cancel: Arc<Cancel>, seen: Tree) {
    if ctx.panic {
        panic!("시험이 시킨 패닉: 파일 감시");
    }
    let (sender, batches) = tokio::sync::mpsc::unbounded_channel();
    let worker = super::local_relay::relay_worker(ctx.clone(), cancel.clone(), batches);
    tokio::join!(scan_loop(ctx, cancel, seen, sender), worker);
}

/// 훑기 고리. 끝나면 보내는 쪽이 사라져 알림 일꾼도 끝난다
async fn scan_loop(ctx: Arc<FileWatchCtx>, cancel: Arc<Cancel>, mut seen: Tree, relay: tokio::sync::mpsc::UnboundedSender<Vec<jangseung_guard::relay::FileChange>>) {
    // 이번 창에서 만들거나 지운 경로(내 폴더 방식만 모은다)와 다시 옮기지 않을 폴더의 기억(`session.relayed`)
    let mut renamed: BTreeSet<String> = BTreeSet::new();
    let mut echo = super::local_relay::Echo::default();
    // 묶는 창이 닫히는 때(첫 변경을 본 때 + debounce). 없으면 묶는 중인 변경이 없다
    let mut due: Option<Instant> = None;
    let mut rest = ctx.poll;
    // 같은 실패를 되풀이해 로그에 남기지 않는다
    let mut failing = false;
    loop {
        let next = Instant::now() + rest;
        let wake = due.map_or(next, |due| due.min(next));
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep_until(wake) => {}
        }
        if ctx.silent(&cancel) {
            return;
        }
        let started = Instant::now();
        let Some(result) = scan_off_thread(&ctx.root, &cancel).await else { return };
        rest = ctx.poll.max(started.elapsed().saturating_mul(SCAN_SHARE - 1));
        match result {
            Ok(Ok(tree)) => {
                failing = false;
                if tree != seen {
                    if ctx.relay.is_some() {
                        renamed_between(&seen, &tree, &mut renamed);
                    }
                    seen = tree;
                    due.get_or_insert_with(|| Instant::now() + ctx.debounce);
                }
            }
            Ok(Err(reason)) | Err(reason) => {
                // 루트가 사라졌거나 읽지 못했다: 알리지 않고 다음 주기에 다시 본다(Node는 감시가 끊겨도 서버가 계속 돈다)
                if !failing {
                    eprintln!("[b-studio] 세션 {}의 파일 변경을 훑지 못했습니다: {reason}", ctx.id);
                }
                failing = true;
            }
        }
        if due.is_some_and(|due| Instant::now() >= due) {
            due = None;
            let bumped = ctx.bump(&cancel);
            let batch = std::mem::take(&mut renamed);
            // `relayChanges`: 내 폴더 방식이고, 알렸고(멈추지 않았다), 스냅샷이 ready이고, 점유(요청·되돌리기·가져오기)가 없고, 만들거나 지운 경로가 있을 때만
            if ctx.relay.is_some() && bumped == Some(true) && !batch.is_empty() && !ctx.boot.state().busy() {
                let changes = super::local_relay::classify(&ctx.root, &batch, &mut echo, Instant::now());
                if !changes.is_empty() {
                    // 일꾼이 이미 끝났으면(취소) 버린다
                    let _ = relay.send(changes);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn 숨기는_경로는_넣지_않고_그_아래로_내려가지_않는다() {
        let temp = dir();
        let root = temp.path();
        for path in ["app", "node_modules/pkg", ".git/objects", "app/build", "app/.next"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        for file in ["app/a.txt", "node_modules/pkg/index.js", ".git/HEAD", ".env", "app/.env.local", "app/build/out.js", "app/x.b-studio-relay-1-y", "app/.env.example"] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        let tree = scan(root).unwrap();
        let mut keys: Vec<&str> = tree.keys().map(String::as_str).collect();
        keys.sort_unstable();
        // `.env.example`도 뺀다(`/^\.env(\..*)?$/`, Node와 같다)
        assert_eq!(keys, ["app", "app/a.txt"]);
    }

    #[test]
    fn 내용_크기_새_파일_지운_파일_새_폴더_권한이_바뀌면_다르다() {
        let temp = dir();
        let root = temp.path();
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::fs::write(root.join("app/a.txt"), "하나").unwrap();
        let base = scan(root).unwrap();
        assert_eq!(scan(root).unwrap(), base, "아무것도 바꾸지 않으면 같다");

        // 크기가 같은 내용으로 바꿔도 수정 시각이 바뀐다(시각을 뒤로 돌려 기계의 시각 해상도에 기대지 않는다)
        std::fs::write(root.join("app/a.txt"), "두울").unwrap();
        let file = std::fs::File::options().write(true).open(root.join("app/a.txt")).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000)).unwrap();
        drop(file);
        assert_ne!(scan(root).unwrap(), base);

        let base = scan(root).unwrap();
        std::fs::write(root.join("app/b.txt"), "").unwrap();
        assert_ne!(scan(root).unwrap(), base, "새 파일");
        let base = scan(root).unwrap();
        std::fs::remove_file(root.join("app/b.txt")).unwrap();
        assert_ne!(scan(root).unwrap(), base, "지운 파일");
        let base = scan(root).unwrap();
        std::fs::create_dir(root.join("app/empty")).unwrap();
        assert_ne!(scan(root).unwrap(), base, "새 빈 폴더");
        let base = scan(root).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.join("app/a.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_ne!(scan(root).unwrap(), base, "권한");
    }

    #[test]
    fn 숨기는_이름을_만들고_지워도_부모_폴더는_같다() {
        let temp = dir();
        let root = temp.path();
        std::fs::create_dir_all(root.join("app")).unwrap();
        let base = scan(root).unwrap();
        std::fs::write(root.join("app/.env"), "SECRET=1").unwrap();
        std::fs::create_dir_all(root.join("app/node_modules/x")).unwrap();
        assert_eq!(scan(root).unwrap(), base);
        std::fs::remove_file(root.join("app/.env")).unwrap();
        assert_eq!(scan(root).unwrap(), base);
    }

    #[test]
    fn 링크는_따라가지_않고_링크_자체만_본다() {
        let temp = dir();
        let outside = dir();
        std::fs::write(outside.path().join("o.txt"), "밖").unwrap();
        std::os::unix::fs::symlink(outside.path(), temp.path().join("out")).unwrap();
        let tree = scan(temp.path()).unwrap();
        assert_eq!(tree.keys().map(String::as_str).collect::<Vec<_>>(), ["out"]);
        assert_eq!(tree["out"].kind, Kind::Link);
        // 링크 너머의 변경은 보지 않는다
        std::fs::write(outside.path().join("o.txt"), "밖이 바뀜").unwrap();
        std::fs::write(outside.path().join("p.txt"), "").unwrap();
        assert_eq!(scan(temp.path()).unwrap(), tree);
    }

    #[test]
    fn 루트를_읽지_못하면_오류다() {
        let temp = dir();
        assert!(scan(&temp.path().join("없는 폴더")).is_err());
    }
}
