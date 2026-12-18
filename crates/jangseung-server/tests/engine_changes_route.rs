//! `--engine rust`의 지금 변경 라우트(`GET /api/sessions/:id/changes`, #1938, ADR-367)를 진짜 세션 표·소켓·가짜 docker로 본다: 상태 코드(401·403·404·409·501·200)와 JSON 모양,
//! 시크릿 선언·원격 저장소가 있는 세션을 닫는 것, 읽는 동안 studio.yaml이 바뀐 것. diff 글자 자체(키 순서·상한·UTF-8)는 `engine_live_changes.rs`의 벡터가 본다.
//! 모든 폴더는 임시 폴더이고 docker·모델·3000번 포트·실제 GitHub는 쓰지 않는다. docker는 가짜 스크립트다.
mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::{raw_request, RawResponse};
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const SECRET: &str = "0123456789abcdef0123456789abcdef-secret";
const STOPPED: &str = "중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다";
const SAVED_AT: &str = "2026-11-01T00:00:00.000Z";

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    bin: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        common::write_executable(&bin.join("docker"), FAKE_DOCKER);
        common::write_executable(&bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
        let world = World { _temp: temp, root, sessions, home, projects, bin };
        let dir = world.projects.join("demo");
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        std::fs::write(world.bin.join("http.port"), "1").unwrap();
        std::fs::write(world.bin.join("ans/config.out"), "{\"name\":\"x\",\"services\":{\"app\":{}}}").unwrap();
        world
    }

    fn env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_DIR".to_owned(), self.projects.to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECT_REGISTRY".to_owned(), self.root.join("registry.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODEL_DEFAULTS_FILE".to_owned(), self.root.join("model-defaults.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODE".to_owned(), "claude-code".to_owned()),
        ];
        for (key, value) in extra {
            pairs.retain(|(existing, _)| existing != key);
            pairs.push(((*key).to_owned(), (*value).to_owned()));
        }
        pairs
    }

    fn process_env(&self) -> Vec<(String, String)> {
        for place in [&self.home, &self.sessions, &self.projects, &self.root.join("tmp")] {
            assert!(place.starts_with(&self.root), "설정 위치가 시험의 임시 폴더 밖입니다: {}", place.display());
        }
        assert!(self.root.starts_with("/tmp") || self.root.starts_with("/private/tmp"), "시험의 임시 폴더가 /tmp 아래가 아닙니다: {}", self.root.display());
        vec![
            ("PATH".to_owned(), format!("{}:/usr/bin:/bin", self.bin.display())),
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_GIT_AUTHOR_NAME".to_owned(), "b-studio".to_owned()),
            ("JANGSEUNG_GIT_AUTHOR_EMAIL".to_owned(), "b-studio@example.invalid".to_owned()),
        ]
    }

    fn stored_path(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))
    }

    fn work_dir(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}"))
    }

    /// 이전 프로세스가 남긴 보관 세션 하나(주인 프로세스가 죽었다)
    fn archived(&self, id: &str, owner: Option<&str>) {
        let home = self.sessions.join(format!("old-{id}"));
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        let owner = owner.map_or(String::new(), |name| format!(r#","owner":"{name}""#));
        let text = format!(
            r#"{{"version":1,"savedAt":"{SAVED_AT}","owner":{{"pid":{pid}}},"snapshot":{{"id":"{id}","projectId":"p1","projectName":"p1","status":"stopped","mode":"claude-code","running":false,"services":[],"checkpoints":[],"workDir":{}{owner}}},"history":[],"sandbox":{{"id":"studio-p1-abc123","provider":"local-docker"}}}}"#,
            serde_json::to_string(&home.to_string_lossy()).unwrap()
        );
        let file = home.join(".git/b-studio/session.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
    }
}

struct Engine {
    port: u16,
    token: String,
    _stop: oneshot::Sender<()>,
}

async fn start(world: &World, extra_env: &[(&str, &str)]) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let boot = BootOptions { dependency_poll_ms: 20, readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() }, ..BootOptions::default() };
    let app = Arc::new(EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(boot));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel::<()>();
    let router = jangseung_server::proxy::engine_router(app, jangseung_server::proxy::AuthGate::with_env(Env::from_pairs(pairs)));
    tokio::spawn(async move {
        jangseung_server::proxy::serve(listener, router, async {
            let _ = stopped.await;
        })
        .await;
    });
    Engine { port, token, _stop: stop }
}

async fn send(engine: &Engine, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> RawResponse {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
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

fn text_of(response: &RawResponse) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

fn json_of(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", text_of(response)))
}

fn error_of(response: &RawResponse) -> String {
    json_of(response)["error"].as_str().unwrap_or_default().to_owned()
}

fn as_user(user: &str) -> Vec<(&'static str, String)> {
    vec![("x-b-studio-proxy-secret", SECRET.to_owned()), ("x-forwarded-user", user.to_owned())]
}

async fn changes(engine: &Engine, id: &str) -> RawResponse {
    send(engine, "GET", &format!("/api/sessions/{id}/changes"), &[], None).await
}

async fn make_session(world: &World, engine: &Engine, headers: &[(&str, &str)]) -> String {
    let made = send(engine, "POST", "/api/sessions", headers, Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", text_of(&made));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(&id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    id
}

async fn stop(engine: &Engine, id: &str, headers: &[(&str, &str)]) {
    let response = tokio::time::timeout(Duration::from_secs(60), send(engine, "DELETE", &format!("/api/sessions/{id}"), headers, None)).await.expect("멈추기가 60초 안에 끝나지 않았습니다");
    assert_eq!(response.status(), 200, "{}", text_of(&response));
}

/// 응답의 파일 목록에서 이름으로 하나 찾는다
fn file<'a>(body: &'a Value, name: &str) -> &'a Value {
    body["files"].as_array().unwrap().iter().find(|entry| entry["file"] == name).unwrap_or_else(|| panic!("{name}이 없다: {body}"))
}

#[tokio::test]
async fn 살아_있는_세션의_지금_변경을_node와_같은_모양으로_답한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let work = world.work_dir(&id);
    // 변경 없음
    let clean = changes(&engine, &id).await;
    assert_eq!(clean.status(), 200, "{}", text_of(&clean));
    let body = json_of(&clean);
    assert_eq!(body["files"], json!([]));
    assert_eq!(body["truncated"], json!(false));
    // 키 순서: files, truncated, head(원격 저장소가 없는 세션)
    let raw = text_of(&clean);
    assert!(raw.starts_with(r#"{"files":[],"truncated":false,"head":""#) && raw.ends_with("\"}"), "{raw}");
    // 수정·새 파일·삭제·보호 경로
    std::fs::write(work.join("app/readme.txt"), "바뀐 데모\n").unwrap();
    std::fs::write(work.join("app/new.txt"), "새 파일\n두 줄\n").unwrap();
    std::fs::write(work.join(".env"), "KEY=VALUE\n").unwrap();
    std::fs::create_dir_all(work.join("node_modules/x")).unwrap();
    std::fs::write(work.join("node_modules/x/i.js"), "m\n").unwrap();
    let response = changes(&engine, &id).await;
    assert_eq!(response.status(), 200, "{}", text_of(&response));
    let content_type = response.header_lines().into_iter().find(|(name, _)| name == "content-type").map(|(_, value)| value);
    assert!(content_type.is_some_and(|value| value.starts_with("application/json")), "{}", response.head);
    let body = json_of(&response);
    let raw = text_of(&response);
    assert!(!raw.contains("KEY=VALUE") && !raw.contains("node_modules"), "보호 경로가 나갔다: {raw}");
    let modified = file(&body, "app/readme.txt");
    assert_eq!(modified["change"], "modified");
    assert_eq!((modified["added"].as_u64(), modified["removed"].as_u64()), (Some(1), Some(1)));
    assert!(modified["patch"].as_str().unwrap().contains("+바뀐 데모"), "{modified}");
    let added = file(&body, "app/new.txt");
    assert_eq!(added["patch"], "--- /dev/null\n+++ b/app/new.txt\n@@ -0,0 +1,2 @@\n+새 파일\n+두 줄\n");
    assert_eq!((added["added"].as_u64(), added["removed"].as_u64()), (Some(2), Some(0)));
    // 파일 하나의 키 순서: file, change, patch, added, removed
    assert!(raw.contains(r#"{"file":"app/new.txt","change":"added","patch":"#) && raw.contains(r#"\n+두 줄\n","added":2,"removed":0}"#), "{raw}");
    stop(&engine, &id, &[]).await;
}

#[tokio::test]
async fn 없는_세션은_404_보관_세션은_409_다른_메서드와_본문이_있는_읽기는_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.archived("aaaa1111", None);
    let engine = start(&world, &[]).await;
    let missing = changes(&engine, "no-such-session").await;
    assert_eq!((missing.status(), error_of(&missing).as_str()), (404, "세션을 찾을 수 없습니다"));
    let archived = changes(&engine, "aaaa1111").await;
    assert_eq!((archived.status(), error_of(&archived).as_str()), (409, STOPPED));
    for method in ["POST", "PUT", "PATCH", "DELETE"] {
        let other = send(&engine, method, "/api/sessions/aaaa1111/changes", &[], None).await;
        assert_eq!(other.status(), 501, "{method}: {}", text_of(&other));
    }
    // 본문이 있는 GET은 Node와 같은 답을 확신할 수 없다
    let with_body = send(&engine, "GET", "/api/sessions/aaaa1111/changes", &[], Some("{}")).await;
    assert_eq!(with_body.status(), 501, "{}", text_of(&with_body));
    // 로컬 토큰이 없는 요청은 앞단이 거절한다
    let mut head = String::from("GET /api/sessions/aaaa1111/changes HTTP/1.1\r\nHost: localhost:3000\r\nConnection: close\r\n\r\n");
    head.push_str("");
    let no_token = raw_request(engine.port, &head).await;
    assert_eq!(no_token.status(), 403, "{}", text_of(&no_token));
}

#[tokio::test]
async fn 인증을_켠_서버에서는_만든_사람이나_관리자만_읽는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.archived("bbbb2222", Some("dev"));
    let engine = start(&world, &[("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET), ("JANGSEUNG_AUTH_ADMINS", "root")]).await;
    let headers = |user: &str| -> Vec<(String, String)> { as_user(user).into_iter().map(|(k, v)| (k.to_owned(), v)).collect() };
    let call = |user: &'static str| {
        let engine = &engine;
        async move {
            let owned = headers(user);
            let refs: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            send(engine, "GET", "/api/sessions/bbbb2222/changes", &refs, None).await
        }
    };
    let other = call("eve").await;
    assert_eq!((other.status(), error_of(&other).as_str()), (403, "이 세션은 dev님이 만들었습니다. 만든 사람이나 관리자만 바꿀 수 있습니다"));
    // 권한을 지나면 보관 세션이라 409다(만든 사람·관리자)
    for user in ["dev", "root"] {
        let allowed = call(user).await;
        assert_eq!((allowed.status(), error_of(&allowed).as_str()), (409, STOPPED), "{user}");
    }
    // 사용자를 확인하지 못한 요청(프록시 비밀 없음)은 이 엔진이 답하지 않는다
    let anonymous = send(&engine, "GET", "/api/sessions/bbbb2222/changes", &[], None).await;
    assert!(matches!(anonymous.status(), 401 | 403 | 501), "{}", anonymous.status());
}

#[tokio::test]
async fn 시크릿을_선언했거나_선언을_확인하지_못한_세션은_내용을_내지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let work = world.work_dir(&id);
    std::fs::write(work.join("app/readme.txt"), "PLAIN-CHANGE\n").unwrap();
    let before = changes(&engine, &id).await;
    assert_eq!(before.status(), 200, "{}", text_of(&before));
    assert!(text_of(&before).contains("PLAIN-CHANGE"));
    // 세션 중에 studio.yaml에 시크릿을 새로 선언했다(#1879): 값을 가릴 수 없으므로 내용을 내지 않는다
    let spec = std::fs::read_to_string(work.join("studio.yaml")).unwrap();
    std::fs::write(work.join("studio.yaml"), format!("{spec}secrets:\n  API_KEY:\n    services: [app]\n")).unwrap();
    let declared = changes(&engine, &id).await;
    assert_eq!(declared.status(), 501, "{}", text_of(&declared));
    assert!(!text_of(&declared).contains("PLAIN-CHANGE") && !text_of(&declared).contains(&*work.to_string_lossy()), "{}", text_of(&declared));
    // 선언을 지우면 다시 읽힌다(상태가 남아 나중의 무관한 읽기를 막지 않는다)
    std::fs::write(work.join("studio.yaml"), &spec).unwrap();
    assert_eq!(changes(&engine, &id).await.status(), 200);
    // 선언을 읽지 못하는 상태(형식이 틀렸다)는 "모른다"다. 파일이 없는 것은 선언이 없는 것이다(게이트·체크포인트와 같은 규칙)
    std::fs::remove_file(work.join("studio.yaml")).unwrap();
    assert_eq!(changes(&engine, &id).await.status(), 200);
    std::fs::write(work.join("studio.yaml"), "version: [unterminated\n").unwrap();
    assert_eq!(changes(&engine, &id).await.status(), 501);
    std::fs::write(work.join("studio.yaml"), &spec).unwrap();
    assert_eq!(changes(&engine, &id).await.status(), 200);
    stop(&engine, &id, &[]).await;
}

#[tokio::test]
async fn 바뀐_파일을_끝까지_읽지_못하면_빈_목록이_아니라_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = make_session(&world, &engine, &[]).await;
    let work = world.work_dir(&id);
    std::fs::write(work.join("app/readme.txt"), "PLAIN-CHANGE\n").unwrap();
    assert_eq!(changes(&engine, &id).await.status(), 200);
    // 중첩 저장소가 생기면 체크포인트의 목록 읽기가 거절한다: 빈 목록(200)으로 접지 않는다
    std::fs::create_dir_all(work.join("app/nested/.git")).unwrap();
    std::fs::write(work.join("app/nested/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let failed = changes(&engine, &id).await;
    assert_eq!(failed.status(), 501, "{}", text_of(&failed));
    assert!(!text_of(&failed).contains("PLAIN-CHANGE") && !text_of(&failed).contains(&*work.to_string_lossy()), "{}", text_of(&failed));
    std::fs::remove_dir_all(work.join("app/nested")).unwrap();
    assert_eq!(changes(&engine, &id).await.status(), 200, "중첩 저장소를 치우면 다시 읽는다");
    stop(&engine, &id, &[]).await;
}

/// 원본 프로젝트를 git 저장소로 만든다(`origin`이 있으면 더한다). 세션 스냅샷에 `repository`가 생긴다
fn git_project(world: &World, origin: Option<&str>) {
    let project = world.projects.join("demo");
    let mut steps: Vec<Vec<&str>> = vec![vec!["init", "-q", "-b", "main"], vec!["add", "-A"], vec!["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "x"]];
    if let Some(origin) = origin {
        steps.push(vec!["remote", "add", "origin", origin]);
    }
    for args in steps {
        let status = std::process::Command::new("git").arg("-C").arg(&project).args(&args).env("HOME", &world.home).env("GIT_CONFIG_NOSYSTEM", "1").status().unwrap();
        assert!(status.success(), "{args:?}");
    }
}

async fn make_repository_session(world: &World, engine: &Engine) -> String {
    let made = send(engine, "POST", "/api/sessions", &[], Some(r#"{"projectId":"demo"}"#)).await;
    assert_eq!(made.status(), 201, "{}", text_of(&made));
    let id = json_of(&made)["id"].as_str().unwrap().to_owned();
    let stored: Value = serde_json::from_slice(&std::fs::read(world.stored_path(&id)).unwrap()).unwrap();
    std::fs::write(world.bin.join("sandbox.id"), stored["sandbox"]["id"].as_str().unwrap()).unwrap();
    let snapshot = json_of(&send(engine, "GET", &format!("/api/sessions/{id}"), &[], None).await);
    assert!(snapshot.get("repository").is_some_and(|value| !value.is_null()), "시험 틀이 어긋났다(repository가 없다): {snapshot}");
    id
}

/// 2026-12-19 실측: git 프로젝트로 만든 세션은 원격이 없어도 `repository`(원본 폴더가 origin, kind local)가 붙어 모두 501이었다.
/// Node `liveChanges`처럼 `branch`를 싣고, 기준 브랜치 상태(`baseStatus`)를 읽으면 `base`·`behind`·`ahead`를 싣는다
#[tokio::test]
async fn 저장소_세션은_node처럼_브랜치와_기준_브랜치_차이를_싣는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    git_project(&world, None);
    let engine = start(&world, &[]).await;
    let id = make_repository_session(&world, &engine).await;
    // 원본(기준 브랜치)에 커밋 하나를 더해 세션이 하나 뒤지게 한다
    let project = world.projects.join("demo");
    std::fs::write(project.join("base-only.txt"), "기준에만\n").unwrap();
    for args in [&["add", "-A"][..], &["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "기준"]] {
        assert!(std::process::Command::new("git").arg("-C").arg(&project).args(args).env("HOME", &world.home).env("GIT_CONFIG_NOSYSTEM", "1").status().unwrap().success());
    }
    std::fs::write(world.work_dir(&id).join("app/readme.txt"), "바뀐 데모\n").unwrap();
    let response = changes(&engine, &id).await;
    assert_eq!(response.status(), 200, "{}", text_of(&response));
    let body = json_of(&response);
    let raw = text_of(&response);
    assert_eq!(file(&body, "app/readme.txt")["change"], "modified");
    let branch = body["branch"].as_str().unwrap_or_default();
    assert!(branch.starts_with("b-studio/"), "{raw}");
    assert_eq!(body["base"], "main", "{raw}");
    assert_eq!(body["behind"], 1, "{raw}");
    assert_eq!(body["ahead"], 0, "{raw}");
    assert!(body.get("lastFetchedAt").is_none(), "{raw}");
    // 키 순서(Node): files, truncated, head, branch, base, behind, ahead
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["files", "truncated", "head", "branch", "base", "behind", "ahead"], "{raw}");
    stop(&engine, &id, &[]).await;
}

/// 기준 브랜치를 가져오지 못하면(원격에 닿지 못함) Node처럼 기준 브랜치 값만 빼고 변경은 그대로 답한다(`baseStatus(...).catch(() => undefined)`)
#[tokio::test]
async fn 기준_브랜치를_읽지_못하면_그_값만_빼고_답한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let missing = world.home.join("없는-원격.git");
    git_project(&world, Some(missing.to_str().unwrap()));
    let engine = start(&world, &[]).await;
    let id = make_repository_session(&world, &engine).await;
    let response = changes(&engine, &id).await;
    assert_eq!(response.status(), 200, "{}", text_of(&response));
    let body = json_of(&response);
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["files", "truncated", "head", "branch"], "{}", text_of(&response));
    stop(&engine, &id, &[]).await;
}
