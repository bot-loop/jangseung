//! `--engine rust`의 보관 세션 이름 바꾸기·멈추기·지우기(ADR-257, #1520)를 실제 소켓으로 본다.
//! 세션 저장 폴더·홈·프로젝트 폴더는 모두 임시 폴더다(`HOME`도 임시 폴더라 사용자의 `~/.claude.json`을 읽지도 쓰지도 않는다). 진짜 docker·모델·Node는 쓰지 않는다(가짜 docker 스크립트만).
//! 사진(Node와 같은 답)은 `apps/studio/server/baseline/mutate-baseline.test.ts`가 맡고, 여기는 Node와 견줄 수 없는 것(501, 잠금, 413)과 Rust 쪽 구조를 본다.
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{raw_request, RawResponse};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECRET: &str = "0123456789abcdef0123456789abcdef-secret";
const SAVED_AT: &str = "2026-11-01T00:00:00.000Z";

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    docker: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, bin) = (root.join("sessions"), root.join("home"), root.join("bin"));
        for dir in [&sessions, &home, &bin, &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docker = bin.join("docker");
        // 부를 때마다 아무것도 하지 않고 성공한다. `slow` 파일이 있으면 `down`이 1초 걸린다
        let script = format!("#!/bin/sh\ncase \"$*\" in\n  *' down '*) [ -f '{root}/slow' ] && sleep 1;;\nesac\nexit 0\n", root = root.display());
        common::write_executable(&docker, &script);
        World { _temp: temp, root, sessions, home, docker }
    }

    fn env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
        ];
        pairs.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        pairs
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.sessions.join(name)
    }

    /// 세션 하나를 쓴다. `name`은 폴더 이름(`<프로젝트>-<id>`), `snapshot_extra`는 스냅샷에 더할 필드(JSON 조각, 앞에 쉼표 없이)
    fn session(&self, name: &str, status: &str, pid: u32, snapshot_extra: &str) -> PathBuf {
        let id = name.rsplit('-').next().unwrap();
        let home = self.dir(name);
        let extra = if snapshot_extra.is_empty() { String::new() } else { format!(",{snapshot_extra}") };
        let text = format!(
            r#"{{"version":1,"savedAt":"{SAVED_AT}","owner":{{"pid":{pid}}},"snapshot":{{"id":"{id}","projectId":"p1","projectName":"p1","status":"{status}","mode":"claude-code","running":false,"services":[],"checkpoints":[]{work}{extra}}},"history":[],"sandbox":{{"id":"studio-p1-abc123","provider":"local-docker"}}}}"#,
            work = if extra.contains("\"workDir\"") { String::new() } else { format!(r#","workDir":{}"#, serde_json::to_string(&home.to_string_lossy()).unwrap()) },
        );
        let file = home.join(".git/b-studio/session.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        home
    }
}

fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

struct Engine {
    port: u16,
    /// 로컬 토큰(인증을 끈 모드는 상태 확인 말고는 모든 요청에 쿠키로 요구한다)
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

async fn start_with(world: &World, extra_env: &[(&str, &str)], gate: Option<AuthGate>) -> Engine {
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    // 엔진이 시작할 때 만드는 것과 같은 코드로 토큰 파일을 만든다
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = Arc::new(EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.docker.to_str().unwrap()));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel::<()>();
    let router = engine_router(app.clone(), gate.unwrap_or_else(|| AuthGate::with_env(Env::from_pairs(pairs))));
    tokio::spawn(async move {
        serve(listener, router, async {
            let _ = stopped.await;
        })
        .await;
    });
    Engine { port, token, app, _stop: stop }
}

async fn start(world: &World) -> Engine {
    start_with(world, &[], None).await
}

/// 인증을 프록시 방식으로 켠 엔진. 관리자는 `root`
async fn start_proxy(world: &World) -> Engine {
    start_with(world, &[("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET), ("JANGSEUNG_AUTH_ADMINS", "root, boss")], None).await
}

async fn send(engine: &Engine, method: &str, target: &str, headers: &[(&str, &str)], body: Option<&str>) -> RawResponse {
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(body) = body {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    if let Some(body) = body {
        head.push_str(body);
    }
    raw_request(engine.port, &head).await
}

async fn get(engine: &Engine, target: &str) -> RawResponse {
    send(engine, "GET", target, &[], None).await
}

fn as_user<'a>(user: &'a str) -> Vec<(&'static str, &'a str)> {
    vec![("x-b-studio-proxy-secret", SECRET), ("x-forwarded-user", user)]
}

fn json(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}

fn error_of(response: &RawResponse) -> String {
    json(response)["error"].as_str().unwrap_or_default().to_owned()
}

const STOPPED: &str = "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다";
const NOT_FOUND: &str = "세션을 찾을 수 없습니다";

fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(read) = std::fs::read_dir(dir) else { return };
        for entry in read {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.push((path.strip_prefix(root).unwrap().to_string_lossy().into_owned(), std::fs::read(&path).unwrap_or_default()));
            }
        }
    }
    walk(dir, dir, &mut out);
    out.sort();
    out
}

// ───────────────────────── 이름 바꾸기·멈추기 ─────────────────────────

#[tokio::test]
async fn 멈춘_세션의_이름_바꾸기와_멈추기는_409_없는_세션은_404이고_디스크는_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-a", "stopped", dead_pid(), "");
    let before = tree(&world.sessions);
    let engine = start(&world).await;
    let patch = |target: &'static str, body: Option<&'static str>| {
        let engine = &engine;
        async move { send(engine, "PATCH", target, &[], body).await }
    };
    let r = patch("/api/sessions/a", Some(r#"{"label":"새 이름"}"#)).await;
    assert_eq!((r.status(), error_of(&r).as_str()), (409, STOPPED));
    assert!(r.head.to_ascii_lowercase().contains("content-type: application/json\r\n"));
    // 본문이 틀리면 400(세션 찾기보다 앞이다): 글자 아님, 깨진 JSON, 빈 본문, 객체 아님, label 없음
    for body in [Some(r#"{"label":5}"#), Some("{"), None, Some("[]"), Some("null"), Some("{}")] {
        let r = patch("/api/sessions/a", body).await;
        assert_eq!((r.status(), error_of(&r).as_str()), (400, "label은 문자열이어야 합니다"), "{body:?}");
    }
    // 너무 긴 label(1000글자(코드 포인트) 초과)도 같은 400. 61자는 보관 세션이라 409다(길이 검사보다 `requireSession`이 앞)
    let long = format!(r#"{{"label":"{}"}}"#, "가".repeat(1001));
    assert_eq!(send(&engine, "PATCH", "/api/sessions/a", &[], Some(&long)).await.status(), 400);
    let sixty_one = format!(r#"{{"label":"{}"}}"#, "가".repeat(61));
    assert_eq!(send(&engine, "PATCH", "/api/sessions/a", &[], Some(&sixty_one)).await.status(), 409);
    // 없는 id: 올바른 본문이면 404, 틀린 본문이면 400
    let r = patch("/api/sessions/zzz", Some(r#"{"label":"x"}"#)).await;
    assert_eq!((r.status(), error_of(&r).as_str()), (404, NOT_FOUND));
    assert_eq!(patch("/api/sessions/zzz", Some("{")).await.status(), 400);
    // 멈추기
    let r = send(&engine, "DELETE", "/api/sessions/a", &[], None).await;
    assert_eq!((r.status(), error_of(&r).as_str()), (409, STOPPED));
    let r = send(&engine, "DELETE", "/api/sessions/zzz", &[], None).await;
    assert_eq!((r.status(), error_of(&r).as_str()), (404, NOT_FOUND));
    // 세션은 그대로이고 디스크도 그대로다
    assert_eq!(get(&engine, "/api/sessions/a").await.status(), 200);
    assert_eq!(tree(&world.sessions), before);
}

#[tokio::test]
async fn 안전하지_않은_id와_모르는_메서드는_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-a", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    for (method, target) in [
        ("PATCH", "/api/sessions/%61"),
        ("PATCH", "/api/sessions/%2e"),
        ("DELETE", "/api/sessions/a%2Fb"),
        ("POST", "/api/sessions/%61/delete"),
        ("POST", "/api/sessions/a/delete/"),
        ("POST", "/api/sessions/./delete"),
        ("POST", "/api/sessions/a"),
        ("PUT", "/api/sessions/a"),
        ("GET", "/api/sessions/a/delete"),
        ("DELETE", "/api/sessions/a/delete"),
    ] {
        let r = send(&engine, method, target, &[], Some("{}")).await;
        assert_eq!(r.status(), 501, "{method} {target}");
    }
    assert!(world.dir("p1-a").exists());
}

// ───────────────────────── 권한 ─────────────────────────

#[tokio::test]
async fn 만든_사람과_관리자만_바꾼다_남은_403이고_owner가_없거나_빈_글자면_관리자만이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let pid = dead_pid();
    world.session("p1-aaaa", "stopped", pid, r#""owner":"dev""#);
    world.session("p1-bbbb", "stopped", pid, "");
    world.session("p1-cccc", "stopped", pid, r#""owner":"""#);
    let engine = start_proxy(&world).await;
    let patch = r#"{"label":"x"}"#;
    // 만든 사람: 권한을 지나 409. 남: 403
    let r = send(&engine, "PATCH", "/api/sessions/aaaa", &as_user("dev"), Some(patch)).await;
    assert_eq!(r.status(), 409);
    let r = send(&engine, "PATCH", "/api/sessions/aaaa", &as_user("eve"), Some(patch)).await;
    assert_eq!((r.status(), error_of(&r).as_str()), (403, "이 세션은 dev님이 만들었습니다. 만든 사람이나 관리자만 바꿀 수 있습니다"));
    // 이름은 정확히 같아야 한다(대소문자·앞뒤 공백)
    assert_eq!(send(&engine, "DELETE", "/api/sessions/aaaa", &as_user("DEV"), None).await.status(), 403);
    // 관리자(목록은 쉼표·공백으로 구분)
    assert_eq!(send(&engine, "DELETE", "/api/sessions/aaaa", &as_user("boss"), None).await.status(), 409);
    // 만든 사람이 없는 세션과 빈 글자: 관리자만
    for id in ["bbbb", "cccc"] {
        let r = send(&engine, "DELETE", &format!("/api/sessions/{id}"), &as_user("dev"), None).await;
        assert_eq!((r.status(), error_of(&r).as_str()), (403, "만든 사람이 기록되지 않은 세션이라 관리자만 바꿀 수 있습니다"), "{id}");
        assert_eq!(send(&engine, "DELETE", &format!("/api/sessions/{id}"), &as_user("root"), None).await.status(), 409, "{id}");
    }
    // 남의 세션은 지울 수도 없다. 폴더는 그대로다
    let r = send(&engine, "POST", "/api/sessions/aaaa/delete", &as_user("eve"), None).await;
    assert_eq!(r.status(), 403);
    assert!(world.dir("p1-aaaa").exists());
    // 없는 세션은 권한을 지나 404
    assert_eq!(send(&engine, "DELETE", "/api/sessions/nope", &as_user("eve"), None).await.status(), 404);
    // 관리자가 지운다
    let r = send(&engine, "POST", "/api/sessions/aaaa/delete", &as_user("root"), None).await;
    assert_eq!((r.status(), json(&r)), (200, serde_json::json!({ "ok": true })));
    assert!(!world.dir("p1-aaaa").exists());
}

#[tokio::test]
async fn 인증을_끄면_누구나_바꾼다_사용자를_확인하지_못한_요청은_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), r#""owner":"dev""#);
    let open = start(&world).await;
    assert_eq!(send(&open, "DELETE", "/api/sessions/aaaa", &[], None).await.status(), 409);
    // 판단을 끈 게이트: 사용자를 모른다 → 닫는다
    let blind = start_with(&world, &[], Some(AuthGate::disabled())).await;
    for (method, target) in [("DELETE", "/api/sessions/aaaa"), ("PATCH", "/api/sessions/aaaa"), ("POST", "/api/sessions/aaaa/delete")] {
        assert_eq!(send(&blind, method, target, &[], Some(r#"{"label":"x"}"#)).await.status(), 501, "{method}");
    }
    assert!(world.dir("p1-aaaa").exists());
    assert_eq!(blind.app.recover_runs(), 0, "사용자를 확인하지 못한 요청은 세션 폴더를 읽지도 않는다");
}

// ───────────────────────── 지우기 ─────────────────────────

#[tokio::test]
async fn 복사_방식_세션을_지우면_폴더가_사라지고_다시_지우면_404다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let keep = world.session("p1-bbbb", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    let r = send(&engine, "POST", "/api/sessions/aaaa/delete", &[], None).await;
    assert_eq!((r.status(), json(&r)), (200, serde_json::json!({ "ok": true })));
    assert!(!world.dir("p1-aaaa").exists());
    assert_eq!(get(&engine, "/api/sessions/aaaa").await.status(), 404);
    let listed = json(&get(&engine, "/api/sessions").await);
    assert_eq!(listed.as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect::<Vec<_>>(), ["bbbb"]);
    let r = send(&engine, "POST", "/api/sessions/aaaa/delete", &[], None).await;
    assert_eq!((r.status(), error_of(&r).as_str()), (404, NOT_FOUND));
    assert!(keep.exists(), "다른 세션은 그대로");
}

#[tokio::test]
async fn 내_폴더_세션은_상태_폴더만_지우고_사용자_폴더는_남긴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let project = world.root.join("my-project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/main.rs"), "fn main() {}").unwrap();
    let home = world.dir("p1-aaaa");
    let extra = format!(r#""workspace":"local","workDir":{},"stateDir":{}"#, serde_json::to_string(&project.to_string_lossy()).unwrap(), serde_json::to_string(&home.to_string_lossy()).unwrap());
    world.session("p1-aaaa", "stopped", dead_pid(), &extra);
    // 내 폴더 세션은 신뢰 기록을 건드리지 않는다: 키가 있어도 지운다
    std::fs::write(world.home.join(".claude.json"), serde_json::json!({ "projects": { home.to_string_lossy(): { "hasTrustDialogAccepted": true } } }).to_string()).unwrap();
    let engine = start(&world).await;
    assert_eq!(send(&engine, "POST", "/api/sessions/aaaa/delete", &[], None).await.status(), 200);
    assert!(!home.exists());
    assert_eq!(std::fs::read_to_string(project.join("src/main.rs")).unwrap(), "fn main() {}");
}

#[tokio::test]
async fn 지울_수_없는_세션은_500이고_폴더는_그대로이며_표에서는_빠진다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let outside = world.root.join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), "남의 파일").unwrap();
    // 저장된 폴더가 이 세션의 폴더가 아니다
    let extra = format!(r#""workDir":{}"#, serde_json::to_string(&outside.to_string_lossy()).unwrap());
    world.session("p1-aaaa", "stopped", dead_pid(), &extra);
    let engine = start(&world).await;
    let r = send(&engine, "POST", "/api/sessions/aaaa/delete", &[], None).await;
    assert_eq!(r.status(), 500);
    assert!(error_of(&r).starts_with("삭제할 폴더가 세션 저장소 밖에 있거나 이 세션의 폴더가 아닙니다: "), "{}", error_of(&r));
    assert!(world.dir("p1-aaaa").exists());
    assert_eq!(std::fs::read_to_string(outside.join("keep.txt")).unwrap(), "남의 파일");
    // `delete_check`가 거절하면 표에서 빼지 않는다
    assert_eq!(get(&engine, "/api/sessions/aaaa").await.status(), 200);
}

#[tokio::test]
async fn 폴더가_링크로_바뀌었으면_판정이_거절해_500이고_링크_너머는_지우지_않으며_표에_남는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let home = world.session("p1-aaaa", "stopped", dead_pid(), "");
    let target = world.root.join("target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("keep.txt"), "링크 너머").unwrap();
    let engine = start(&world).await;
    assert_eq!(get(&engine, "/api/sessions/aaaa").await.status(), 200);
    // 판정(`delete_check`)을 지난 뒤 지우기 직전의 확인에서 걸리게: 판정은 읽기 시점의 폴더를, 지우기는 지금의 폴더를 본다.
    // 복구 뒤에 폴더를 링크로 바꾼다(판정이 이미 링크를 거절한다 → 500, 표에서는 빠지지 않는다)
    std::fs::remove_dir_all(&home).unwrap();
    std::os::unix::fs::symlink(&target, &home).unwrap();
    let r = send(&engine, "POST", "/api/sessions/aaaa/delete", &[], None).await;
    assert_eq!(r.status(), 500);
    assert!(error_of(&r).contains("세션 폴더가 링크입니다"), "{}", error_of(&r));
    assert_eq!(std::fs::read_to_string(target.join("keep.txt")).unwrap(), "링크 너머");
    assert!(std::fs::symlink_metadata(&home).unwrap().file_type().is_symlink());
    // 판정에서 거절했으므로 표에는 남는다
    assert_eq!(get(&engine, "/api/sessions/aaaa").await.status(), 200);
}

// ───────────────────────── 신뢰 기록 ─────────────────────────

fn config(world: &World, projects: Value) {
    std::fs::write(world.home.join(".claude.json"), serde_json::to_string_pretty(&serde_json::json!({ "numStartups": 3, "projects": projects })).unwrap()).unwrap();
}

#[tokio::test]
async fn 신뢰_기록이_있으면_node와_같은_키만_거두고_지우며_남거나_모르면_501이고_아무것도_지우지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let pid = dead_pid();
    let file = world.home.join(".claude.json");
    let ids = ["aaaa", "bbbb", "cccc", "dddd", "eeee", "ffff", "gggg"];
    let homes: Vec<PathBuf> = ids.iter().map(|id| world.session(&format!("p1-{id}"), "stopped", pid, "")).collect();
    let engine = start(&world).await;
    let key = |i: usize| homes[i].to_string_lossy().into_owned();
    let no_paths = |label: &str, r: &RawResponse| {
        let text = String::from_utf8_lossy(&r.body);
        assert!(!text.contains(world.root.to_str().unwrap()) && !text.contains(".claude.json"), "{label}: 응답에 서버의 절대 경로가 들어 있다: {text}");
    };

    // Node가 지우는 키(같음·대소문자·하위)는 거두고 지운다. 다른 키·이름이 앞부분만 같은 폴더·설정 파일의 꼴은 그대로다
    for (i, label, doomed) in [(0, "같음", key(0)), (1, "대소문자", key(1).to_uppercase()), (2, "하위", format!("{}/sub/dir", key(2)))] {
        let sibling = format!("{}-other", key(i));
        config(&world, serde_json::json!({ "/other/place": { "hasTrustDialogAccepted": true }, doomed.clone(): { "hasTrustDialogAccepted": true }, sibling.clone(): {} }));
        let r = send(&engine, "POST", &format!("/api/sessions/{}/delete", ids[i]), &[], None).await;
        assert_eq!(r.status(), 200, "{label}: {}", String::from_utf8_lossy(&r.body));
        assert!(!homes[i].exists(), "{label}: 폴더가 사라진다");
        let want = serde_json::to_string_pretty(&serde_json::json!({ "numStartups": 3, "projects": { "/other/place": { "hasTrustDialogAccepted": true }, sibling: {} } })).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), want, "{label}: 그 키만 빠지고 나머지 글자는 같다");
        assert_eq!(get(&engine, &format!("/api/sessions/{}", ids[i])).await.status(), 404, "{label}");
    }

    // 넓게만 맞는 키(전각 글자, NFKD로 접어야 같다): Node는 지우지 않으므로 남고, 다시 본 확인이 걸려 501이다. 설정 파일도 세션도 그대로다
    let wide = key(3).replace("dddd", "ｄｄｄｄ");
    config(&world, serde_json::json!({ wide: { "hasTrustDialogAccepted": true } }));
    let before = std::fs::read(&file).unwrap();
    let r = send(&engine, "POST", "/api/sessions/dddd/delete", &[], None).await;
    assert_eq!(r.status(), 501, "넓게만 맞는 키: {}", String::from_utf8_lossy(&r.body));
    assert!(error_of(&r).contains("신뢰 기록"));
    no_paths("넓게만 맞는 키", &r);
    assert!(homes[3].exists());
    assert_eq!(std::fs::read(&file).unwrap(), before, "Node가 지우지 않는 키는 쓰지 않는다");
    assert_eq!(get(&engine, "/api/sessions/dddd").await.status(), 200, "표에서도 빠지지 않는다");

    // 같은 글자로 다시 쓸 수 없는 파일(숫자 정밀도)에 맞는 키: 쓰지 않고 501이다
    let text = format!("{{\n  \"n\": 1.0,\n  \"projects\": {{\n    {}: {{}}\n  }}\n}}\n", serde_json::to_string(&key(4)).unwrap());
    std::fs::write(&file, &text).unwrap();
    let r = send(&engine, "POST", "/api/sessions/eeee/delete", &[], None).await;
    assert_eq!(r.status(), 501, "다시 쓸 수 없는 파일: {}", String::from_utf8_lossy(&r.body));
    no_paths("다시 쓸 수 없는 파일", &r);
    assert!(homes[4].exists());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);

    // 읽을 수 없는 설정 파일(일반 파일이 아님)은 모른다 → 501
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let r = send(&engine, "POST", "/api/sessions/ffff/delete", &[], None).await;
    assert_eq!(r.status(), 501);
    no_paths("읽을 수 없는 파일", &r);
    assert!(homes[5].exists());
    std::fs::remove_dir(&file).unwrap();

    // 걸리지 않는 키(이름이 앞부분만 같은 다른 폴더)만 있으면 파일을 쓰지 않고 지운다
    config(&world, serde_json::json!({ format!("{}-other", key(6)): {}, "/other/place": {} }));
    let before = std::fs::read(&file).unwrap();
    assert_eq!(send(&engine, "POST", "/api/sessions/gggg/delete", &[], None).await.status(), 200);
    assert!(!homes[6].exists());
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[tokio::test]
async fn 설정_파일이_없거나_깨졌거나_모양이_다르면_node도_쓰지_않으므로_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let pid = dead_pid();
    let cases: [(&str, Option<&str>); 5] = [("aaaa", None), ("bbbb", Some("{ 깨짐")), ("cccc", Some("[1,2]")), ("dddd", Some(r#"{"projects":[1]}"#)), ("eeee", Some(r#"{"numStartups":1}"#))];
    for (id, _) in cases {
        world.session(&format!("p1-{id}"), "stopped", pid, "");
    }
    let engine = start(&world).await;
    for (id, content) in cases {
        let file = world.home.join(".claude.json");
        let _ = std::fs::remove_file(&file);
        if let Some(content) = content {
            std::fs::write(&file, content).unwrap();
        }
        let r = send(&engine, "POST", &format!("/api/sessions/{id}/delete"), &[], None).await;
        assert_eq!(r.status(), 200, "{id}: {}", String::from_utf8_lossy(&r.body));
        assert!(!world.dir(&format!("p1-{id}")).exists());
        if let Some(content) = content {
            assert_eq!(std::fs::read_to_string(&file).unwrap(), content, "설정 파일은 그대로");
        }
    }
}

#[tokio::test]
async fn ai_계정_세션이거나_설정_폴더가_상대_경로면_모르므로_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let pid = dead_pid();
    world.session("p1-aaaa", "stopped", pid, r#""accountId":"acct-1""#);
    world.session("p1-bbbb", "stopped", pid, "");
    // 계정 id가 거짓(빈 글자)이면 계정이 없다
    world.session("p1-cccc", "stopped", pid, r#""accountId":"""#);
    let engine = start(&world).await;
    let r = send(&engine, "POST", "/api/sessions/aaaa/delete", &[], None).await;
    assert_eq!(r.status(), 501);
    assert!(!String::from_utf8_lossy(&r.body).contains(world.root.to_str().unwrap()));
    assert!(world.dir("p1-aaaa").exists());
    assert_eq!(send(&engine, "POST", "/api/sessions/cccc/delete", &[], None).await.status(), 200);
    drop(engine);
    let relative = start_with(&world, &[("JANGSEUNG_CLAUDE_CONFIG_DIR", "relative/dir")], None).await;
    let r = send(&relative, "POST", "/api/sessions/bbbb/delete", &[], None).await;
    assert_eq!(r.status(), 501);
    assert!(!String::from_utf8_lossy(&r.body).contains("relative/dir"), "{}", String::from_utf8_lossy(&r.body));
    assert!(world.dir("p1-bbbb").exists());
}

// ───────────────────────── 잠금 ─────────────────────────

#[tokio::test]
async fn 정리가_도는_중에_지워도_늦은_저장이_폴더를_되살리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    std::fs::write(world.root.join("slow"), "").unwrap();
    // 끼어든(ready) 세션: 복구가 샌드박스 정리를 걸고, 가짜 docker의 내리기가 1초 걸린다
    world.session("p1-aaaa", "ready", dead_pid(), "");
    let engine = start(&world).await;
    assert_eq!(get(&engine, "/api/sessions/aaaa").await.status(), 200);
    // 정리가 끝나기를 기다리지 않고 지운다
    let started = std::time::Instant::now();
    let r = send(&engine, "POST", "/api/sessions/aaaa/delete", &[], None).await;
    assert_eq!(r.status(), 200, "{}", String::from_utf8_lossy(&r.body));
    assert!(started.elapsed() < Duration::from_millis(900), "지우기가 정리를 기다렸다: {:?}", started.elapsed());
    engine.app.wait_cleanups().await;
    assert!(!world.dir("p1-aaaa").exists(), "정리의 늦은 저장이 지운 폴더를 되살렸다");
    assert_eq!(get(&engine, "/api/sessions/aaaa").await.status(), 404);
}

#[tokio::test]
async fn 지우는_동안에도_다른_읽기_요청이_막히지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let pid = dead_pid();
    world.session("p1-keep", "stopped", pid, "");
    // 파일이 아주 많은 폴더: 지우는 데 수백 밀리초가 걸린다
    let home = world.session("p1-aaaa", "stopped", pid, "");
    for dir_no in 0..200 {
        let dir = home.join(format!("d{dir_no}"));
        std::fs::create_dir_all(&dir).unwrap();
        for n in 0..100 {
            std::fs::write(dir.join(format!("f{n}")), "x").unwrap();
        }
    }
    let engine = start(&world).await;
    assert_eq!(get(&engine, "/api/sessions").await.status(), 200);
    let (port, token) = (engine.port, engine.token.clone());
    let started = std::time::Instant::now();
    let deleting = tokio::spawn(async move {
        let r = raw_request(port, &format!("POST /api/sessions/aaaa/delete HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={token}\r\nConnection: close\r\n\r\n")).await;
        assert_eq!(r.status(), 200);
    });
    // 표를 읽는 요청(목록)이 지우는 동안에도 바로 답해야 한다. 표 잠금을 든 채 지우면 지우기가 끝날 때까지 기다린다
    let mut slowest = Duration::ZERO;
    let mut during = 0;
    while !deleting.is_finished() {
        let one = std::time::Instant::now();
        assert_eq!(get(&engine, "/api/sessions").await.status(), 200);
        slowest = slowest.max(one.elapsed());
        during += 1;
    }
    deleting.await.unwrap();
    eprintln!("지우기 {:?}, 그 사이 읽기 {during}번, 가장 느린 읽기 {slowest:?}", started.elapsed());
    assert!(slowest < Duration::from_millis(150), "읽기 요청이 지우기에 막혔다: {slowest:?}");
}

// ───────────────────────── 본문 상한 ─────────────────────────

#[tokio::test]
async fn 큰_길이를_선언하면_본문을_읽기_전에_413이고_세션_폴더도_읽지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    for (method, target) in [("PATCH", "/api/sessions/aaaa"), ("DELETE", "/api/sessions/aaaa"), ("POST", "/api/sessions/aaaa/delete")] {
        // 본문은 보내지 않는다: 선언한 길이만으로 답해야 한다
        let r = raw_request(engine.port, &format!("{method} {target} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nContent-Length: 10485761\r\nConnection: close\r\n\r\n", engine.token)).await;
        assert_eq!((r.status(), error_of(&r).as_str()), (413, "요청 본문이 너무 큽니다"), "{method}");
    }
    assert_eq!(engine.app.recover_runs(), 0, "413은 라우트보다 앞이다");
    assert!(world.dir("p1-aaaa").exists());
    // 선언은 상한 안인데 읽다가 넘는 것(chunked)도 413이다
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    stream.write_all(format!("PATCH /api/sessions/aaaa HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n", engine.token).as_bytes()).await.unwrap();
    let chunk = vec![b'a'; 1024 * 1024];
    let write_all = async {
        for _ in 0..11 {
            if stream.write_all(format!("{:x}\r\n", chunk.len()).as_bytes()).await.is_err() || stream.write_all(&chunk).await.is_err() || stream.write_all(b"\r\n").await.is_err() {
                return;
            }
        }
        let _ = stream.write_all(b"0\r\n\r\n").await;
    };
    // 엔진은 한도를 넘는 순간 413으로 답한다(응답은 소켓 버퍼에 남는다). 쓰기가 끊겨도 괜찮다
    let _ = tokio::time::timeout(Duration::from_secs(10), write_all).await;
    let mut head = Vec::new();
    let mut buf = [0u8; 4096];
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => head.extend_from_slice(&buf[..n]),
            }
            if head.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
    })
    .await;
    assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 413"), "{}", String::from_utf8_lossy(&head));
}

#[tokio::test]
async fn 로컬_토큰_쿠키가_없는_변경_요청은_앞단이_403으로_거절하고_세션을_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    for (method, target) in [("PATCH", "/api/sessions/aaaa"), ("DELETE", "/api/sessions/aaaa"), ("POST", "/api/sessions/aaaa/delete")] {
        for cookie in ["", "Cookie: b_studio_local=wrong\r\n"] {
            let r = raw_request(engine.port, &format!("{method} {target} HTTP/1.1\r\nHost: localhost:3000\r\n{cookie}Content-Length: 0\r\nConnection: close\r\n\r\n")).await;
            assert_eq!(r.status(), 403, "{method} {cookie:?}");
        }
    }
    assert!(world.dir("p1-aaaa").exists());
    assert_eq!(engine.app.recover_runs(), 0);
}

// ───────────────────────── 보안 검토 지적(#1521) ─────────────────────────

/// 서로 다른 키가 아주 많은 JSON 본문(`JsObject::set`이 키마다 훑어 O(n²)이 되는 입력)
fn many_keys(bytes: usize) -> String {
    let mut body = String::from("{\"label\":\"a\"");
    let mut n = 0u64;
    while body.len() < bytes {
        body.push_str(&format!(",\"k{n}\":0"));
        n += 1;
    }
    body.push('}');
    body
}

#[tokio::test]
async fn 큰_이름_바꾸기_본문은_파싱하지_않고_빨리_501이며_그_동안_다른_읽기가_막히지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    assert_eq!(get(&engine, "/api/sessions").await.status(), 200);
    let body = many_keys(2 * 1024 * 1024);
    let (port, token) = (engine.port, engine.token.clone());
    let started = std::time::Instant::now();
    // 없는 id(권한은 지나고 본문을 읽는 길)와 있는 id 둘 다
    let patching = tokio::spawn(async move {
        for id in ["nope", "aaaa"] {
            let request = format!("PATCH /api/sessions/{id} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let r = raw_request(port, &request).await;
            assert_eq!(r.status(), 501, "{id}: {}", String::from_utf8_lossy(&r.body));
        }
    });
    let mut slowest = Duration::ZERO;
    while !patching.is_finished() {
        let one = std::time::Instant::now();
        assert_eq!(get(&engine, "/api/sessions").await.status(), 200);
        slowest = slowest.max(one.elapsed());
    }
    patching.await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(2), "큰 본문을 파싱했다: {:?}", started.elapsed());
    assert!(slowest < Duration::from_millis(150), "읽기 요청이 이름 바꾸기에 막혔다: {slowest:?}");
}

#[tokio::test]
async fn 이름_바꾸기_본문_상한_바로_아래의_올바른_본문은_전과_같이_답하고_넘으면_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.session("p1-aaaa", "stopped", dead_pid(), "");
    let engine = start(&world).await;
    let sized = |total: usize| {
        let base = r#"{"label":"a","pad":""#.len() + 2;
        format!(r#"{{"label":"a","pad":"{}"}}"#, "x".repeat(total - base))
    };
    for (len, want) in [(64 * 1024, 409), (64 * 1024 + 1, 501)] {
        let body = sized(len);
        assert_eq!(body.len(), len);
        assert_eq!(send(&engine, "PATCH", "/api/sessions/aaaa", &[], Some(&body)).await.status(), want, "{len}");
    }
    // 같은 길이라도 label이 틀리면 상한 안에서는 400이다
    let bad = format!(r#"{{"label":5,"pad":"{}"}}"#, "x".repeat(60_000));
    assert_eq!(send(&engine, "PATCH", "/api/sessions/aaaa", &[], Some(&bad)).await.status(), 400);
    // 1000글자 label을 모두 `\uXXXX`로 적어도(6000바이트) 상한 안이다. 이모지를 서로게이트 쌍으로 적어도(1000글자 × 12바이트)
    let escaped: String = (0..1000).map(|_| "\\ud83d\\ude00").collect();
    assert_eq!(send(&engine, "PATCH", "/api/sessions/aaaa", &[], Some(&format!(r#"{{"label":"{escaped}"}}"#))).await.status(), 409);
}
