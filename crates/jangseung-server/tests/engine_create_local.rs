//! `--engine rust`의 내 폴더 방식 만들기(`POST /api/sessions`의 `workspace: "local"`, #1872, ADR-351)를 실제 소켓으로 본다.
//! 내 폴더 방식은 작업 복사본을 만들지 않고 **사용자의 프로젝트 폴더**에서 바로 일한다. 체크포인트 저장소는 세션 폴더의 `.git`에 둔다(사용자 폴더의 `.git`과 섞지 않는다).
//! 모든 폴더(홈·세션 저장소·프로젝트·임시 폴더)는 임시 폴더다. 진짜 docker·모델·CLI·Node는 쓰지 않는다: `claude`·`docker`는 PATH 맨 앞의 가짜 스크립트다.
//! Node와 같은 답인지는 기준 사진(`create-success-local`)이 견주고, 여기는 Rust 쪽 구조(사용자 폴더를 건드리지 않음, 폴더 점유, 되돌리기, 옮기지 않은 뒤 라우트의 501)를 본다.
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{raw_request, RawResponse};
use jangseung_server::auth::Env;
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const LOCAL: &str = r#"{"projectId":"demo","workspace":"local"}"#;

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    docker: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin, &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        // 가짜 docker: 부르면 기록을 남기고, `compose config`에는 서비스 하나를 답한다
        let docker = bin.join("docker");
        common::write_executable(&docker, &format!(
            "#!/bin/sh\necho \"$@\" >> '{0}/docker-calls.log'\ncase \"$*\" in *\" config --format json\"*)\n  [ -f '{0}/docker-config.fail' ] && {{ echo 'config 실패' >&2; exit 1; }}\n  echo '{{\"name\":\"x\",\"services\":{{\"app\":{{}}}}}}';;\nesac\nexit 0\n",
            root.display()
        ));
        // 가짜 claude: 기록을 남기고 `auth status`에 답한다. `claude-logged-out`: 로그인 안 됨, `claude-sleep`: 그 초만큼 기다림
        let claude = bin.join("claude");
        common::write_executable(&claude, &format!(
            "#!/bin/sh\necho \"$(pwd -P) $@\" >> '{0}/claude-calls.log'\n[ -f '{0}/claude-sleep' ] && sleep \"$(cat '{0}/claude-sleep')\"\nif [ -f '{0}/claude-logged-out' ]; then echo '{{\"loggedIn\":false}}'; else echo '{{\"loggedIn\":true}}'; fi\nexit 0\n",
            root.display()
        ));
        let world = World { _temp: temp, root, sessions, home, projects, docker };
        let dir = world.project_dir();
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        world
    }

    /// 사용자의 프로젝트 폴더(내 폴더 방식의 작업 폴더)
    fn project_dir(&self) -> PathBuf {
        self.projects.join("demo")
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
            // 내 폴더 방식은 인증을 끈 개인 PC에서만 쓴다
            ("JANGSEUNG_AUTH".to_owned(), "none".to_owned()),
        ];
        for (key, value) in extra {
            pairs.retain(|(existing, _)| existing != key);
            pairs.push(((*key).to_owned(), (*value).to_owned()));
        }
        pairs
    }

    /// 자식 프로세스가 보는 프로세스 환경. **안전장치**: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다
    fn process_env(&self) -> Vec<(String, String)> {
        for place in [&self.home, &self.sessions, &self.projects, &self.root.join("tmp")] {
            assert!(place.starts_with(&self.root), "설정 위치가 시험의 임시 폴더 밖입니다: {}", place.display());
        }
        assert!(self.root.starts_with("/tmp") || self.root.starts_with("/private/tmp"), "시험의 임시 폴더가 /tmp 아래가 아닙니다: {}", self.root.display());
        vec![
            ("PATH".to_owned(), format!("{}:/usr/bin:/bin", self.root.join("bin").display())),
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_GIT_AUTHOR_NAME".to_owned(), "b-studio".to_owned()),
            ("JANGSEUNG_GIT_AUTHOR_EMAIL".to_owned(), "b-studio@example.invalid".to_owned()),
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        ]
    }

    fn docker_calls(&self) -> String {
        std::fs::read_to_string(self.root.join("docker-calls.log")).unwrap_or_default()
    }

    fn claude_calls(&self) -> String {
        std::fs::read_to_string(self.root.join("claude-calls.log")).unwrap_or_default()
    }

    fn flag(&self, name: &str, text: &str) {
        std::fs::write(self.root.join(name), text).unwrap();
    }

    fn unflag(&self, name: &str) {
        std::fs::remove_file(self.root.join(name)).unwrap();
    }

    fn session_dirs(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.sessions).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    fn sandbox_work_dirs(&self) -> Vec<String> {
        std::fs::read_dir(self.root.join("tmp")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with("b-studio-")).collect()
    }

    /// 사용자 폴더의 지문(경로 → 종류와 내용): 링크는 링크 글자, 폴더는 빈 값. 사용자 폴더가 바뀌지 않았는지 견준다
    fn user_tree(&self) -> Vec<(String, Vec<u8>)> {
        tree_of(&self.project_dir())
    }
}

fn tree_of(base: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(read) = std::fs::read_dir(dir) else { return };
        for entry in read {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
            if kind.is_symlink() {
                out.push((relative, format!("link:{}", std::fs::read_link(&path).unwrap().display()).into_bytes()));
            } else if kind.is_dir() {
                out.push((format!("{relative}/"), Vec::new()));
                walk(root, &path, out);
            } else {
                out.push((relative, std::fs::read(&path).unwrap_or_default()));
            }
        }
    }
    let mut out = Vec::new();
    walk(base, base, &mut out);
    out.sort();
    out
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

async fn start(world: &World, extra_env: &[(&str, &str)]) -> Engine {
    start_custom(world, extra_env, None).await
}

async fn start_custom(world: &World, extra_env: &[(&str, &str)], panic_at: Option<&'static str>) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let mut app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.docker.to_str().unwrap()).with_process_env(world.process_env());
    if let Some(step) = panic_at {
        app = app.with_step_panic(step);
    }
    let app = Arc::new(app);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel::<()>();
    let router = engine_router(app.clone(), AuthGate::with_env(Env::from_pairs(pairs)));
    tokio::spawn(async move {
        serve(listener, router, async {
            let _ = stopped.await;
        })
        .await;
    });
    Engine { port, token, app, _stop: stop }
}

async fn send(engine: &Engine, method: &str, path: &str, body: Option<&str>) -> RawResponse {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
    if let Some(body) = body {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    if let Some(body) = body {
        head.push_str(body);
    }
    raw_request(engine.port, &head).await
}

async fn create(engine: &Engine, body: &str) -> RawResponse {
    send(engine, "POST", "/api/sessions", Some(body)).await
}

fn json(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}

fn error_of(response: &RawResponse) -> String {
    json(response)["error"].as_str().unwrap_or_default().to_owned()
}

fn text(response: &RawResponse) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

fn session_id(snapshot: &Value) -> String {
    snapshot["id"].as_str().unwrap().to_owned()
}

async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("기다리다 시간이 지났습니다: {what}");
}

/// 사용자 설정을 읽지 않는 git(사용자 폴더를 git 저장소로 만들 때)
fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// 세션 폴더의 체크포인트 저장소(`<세션 폴더>/.git`)를 사용자 폴더를 작업 트리로 읽는다
fn checkpoint_git(world: &World, id: &str, args: &[&str]) -> String {
    let git_dir = world.sessions.join(format!("demo-{id}/.git"));
    let mut full = vec!["--git-dir", git_dir.to_str().unwrap(), "--work-tree", world.project_dir().to_str().unwrap().to_owned().leak()];
    full.extend_from_slice(args);
    git(&world.project_dir(), &full)
}

// ───────────────────────── 성공 ─────────────────────────

#[tokio::test]
async fn 내_폴더_방식은_201로_답하고_사용자_폴더에서_일하며_체크포인트_저장소는_세션_폴더에_둔다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 사용자 폴더가 자기 git 저장소를 갖고 있다: 이 저장소는 건드리지 않는다
    git(&world.project_dir(), &["init", "-q"]);
    git(&world.project_dir(), &["add", "-A"]);
    git(&world.project_dir(), &["commit", "-q", "-m", "사용자 커밋"]);
    let user_head = git(&world.project_dir(), &["rev-parse", "HEAD"]);
    // 원본을 믿은 claude 설정이 있어도 내 폴더 방식은 폴더 신뢰를 적지 않는다(Node: `workspace !== 'local'`일 때만 적는다)
    let trust = world.home.join(".claude.json");
    let trust_text = format!("{{\n  \"projects\": {{\n    \"{}\": {{\n      \"hasTrustDialogAccepted\": true\n    }}\n  }}\n}}\n", world.project_dir().display());
    std::fs::write(&trust, &trust_text).unwrap();
    let before = world.user_tree();
    let engine = start(&world, &[]).await;

    let response = create(&engine, LOCAL).await;
    assert_eq!(response.status(), 201, "{}", text(&response));
    let snapshot = json(&response);
    let id = session_id(&snapshot);
    let home = world.sessions.join(format!("demo-{id}"));
    assert_eq!(snapshot["workspace"], "local");
    assert_eq!(snapshot["workDir"], world.project_dir().to_str().unwrap());
    assert_eq!(snapshot["stateDir"], home.to_str().unwrap());
    assert_eq!(snapshot["status"], "idle");
    assert_eq!(snapshot["checkpoints"][0]["message"], "세션 시작 (내 폴더)");
    assert!(snapshot.get("repository").is_none(), "{snapshot}");
    // 키 순서도 Node의 객체와 같다: workDir → workspace → stateDir → status
    let raw = text(&response);
    let at = |key: &str| raw.find(&format!("\"{key}\":")).unwrap_or_else(|| panic!("{key}: {raw}"));
    assert!(at("workDir") < at("workspace") && at("workspace") < at("stateDir") && at("stateDir") < at("status"), "{raw}");

    // 사용자 폴더: 파일 하나 바뀌지 않았고 사용자 저장소의 HEAD·상태도 그대로다
    assert_eq!(world.user_tree(), before, "사용자 폴더가 바뀌었다");
    assert_eq!(git(&world.project_dir(), &["rev-parse", "HEAD"]), user_head);
    assert_eq!(git(&world.project_dir(), &["status", "--porcelain"]), "");
    // 세션 폴더: 체크포인트 저장소(.git)만 있다. 작업 트리는 사용자 폴더다
    let entries: Vec<String> = std::fs::read_dir(&home).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(entries, [".git"]);
    assert_eq!(checkpoint_git(&world, &id, &["rev-parse", "HEAD"]).trim(), snapshot["checkpoints"][0]["sha"].as_str().unwrap());
    assert_eq!(checkpoint_git(&world, &id, &["status", "--porcelain"]), "");
    // 저장 파일은 세션 폴더의 .git 아래에 있다(사용자 폴더의 .git이 아니다)
    let stored: Value = serde_json::from_slice(&std::fs::read(home.join(".git/b-studio/session.json")).unwrap()).unwrap();
    assert_eq!(stored["snapshot"], snapshot);
    assert_eq!(stored["git"]["lastCheckpoint"], snapshot["checkpoints"][0]["sha"]);
    assert!(stored.get("keptAgentChanges").is_none());
    assert!(!world.project_dir().join(".git/b-studio").exists());
    // 폴더 신뢰를 적지 않았다
    assert_eq!(std::fs::read_to_string(&trust).unwrap(), trust_text);
    // 지연 기동: docker는 `compose config` 읽기 하나뿐이다
    assert_eq!(world.docker_calls().lines().count(), 1, "{}", world.docker_calls());
    // 목록·상세
    let detail = send(&engine, "GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!((detail.status(), json(&detail)), (200, snapshot.clone()));
    let list = json(&send(&engine, "GET", "/api/sessions", None).await);
    assert_eq!(list[0]["workspace"], "local");
}

#[tokio::test]
async fn 내_폴더_방식은_claude_설정_파일의_폴더_신뢰를_읽지도_쓰지도_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 같은 글자로 다시 쓸 수 없는 설정 파일(UTF-8이 아닌 바이트): 작업 복사본 방식은 폴더 신뢰를 적으려다 모른다(501)로 닫는다.
    // Node는 내 폴더 방식에서 폴더 신뢰를 적지 않으므로 이 파일을 보지 않고 만든다
    let trust = world.home.join(".claude.json");
    let mut bytes = format!("{{\n  \"projects\": {{\n    \"{}\": {{\n      \"hasTrustDialogAccepted\": true\n    }}\n  }},\n  \"note\": \"", world.project_dir().display()).into_bytes();
    bytes.extend_from_slice(b"\xff\xfe\"\n}\n");
    std::fs::write(&trust, &bytes).unwrap();
    let engine = start(&world, &[]).await;
    let copy = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(copy.status(), 501, "작업 복사본 방식이 이 설정 파일에서 닫히지 않으면 이 시험이 뜻이 없다: {}", text(&copy));
    let local = create(&engine, LOCAL).await;
    assert_eq!(local.status(), 201, "{}", text(&local));
    assert_eq!(std::fs::read(&trust).unwrap(), bytes);
    let id = session_id(&json(&local));
    let stored: Value = serde_json::from_slice(&std::fs::read(world.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))).unwrap()).unwrap();
    assert_eq!(stored["history"], serde_json::json!([]), "알림을 남기지 않는다");
}

#[tokio::test]
async fn 같은_폴더의_두번째_내_폴더_세션은_409이고_멈춘_뒤에는_만든다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let first = create(&engine, LOCAL).await;
    assert_eq!(first.status(), 201, "{}", text(&first));
    let id = session_id(&json(&first));

    let second = create(&engine, LOCAL).await;
    assert_eq!(second.status(), 409, "{}", text(&second));
    assert_eq!(error_of(&second), format!("이 폴더는 세션 {id}에서 작업하고 있습니다. 그 세션의 샌드박스를 중지한 뒤 시작하세요"));
    assert_eq!(world.session_dirs(), [format!("demo-{id}")], "거절한 요청이 세션 폴더를 만들었다");
    // 작업 복사본 방식은 폴더를 점유하지 않는다
    assert_eq!(create(&engine, r#"{"projectId":"demo"}"#).await.status(), 201);

    // 멈춘 세션은 폴더를 막지 않는다
    let stopped = send(&engine, "DELETE", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(stopped.status(), 200, "{}", text(&stopped));
    let third = create(&engine, LOCAL).await;
    assert_eq!(third.status(), 201, "{}", text(&third));
    assert_eq!(engine.app.folder_claims(), 0, "점유가 풀리지 않았다");
}

#[tokio::test]
async fn 같은_폴더로_동시에_두_요청이_오면_하나만_만든다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 로그인 확인을 늦춰 두 만들기가 겹치게 한다
    world.flag("claude-sleep", "1");
    let engine = start(&world, &[]).await;
    let (a, b) = tokio::join!(create(&engine, LOCAL), create(&engine, LOCAL));
    let mut statuses = [a.status(), b.status()];
    statuses.sort();
    assert_eq!(statuses, [201, 409], "{} / {}", text(&a), text(&b));
    let refused = if a.status() == 409 { &a } else { &b };
    assert!(error_of(refused) == "이 폴더로 다른 세션을 시작하는 중입니다. 끝난 뒤 다시 시도하세요" || error_of(refused).starts_with("이 폴더는 세션 "), "{}", error_of(refused));
    assert_eq!(world.session_dirs().len(), 1, "{:?}", world.session_dirs());
    assert_eq!(engine.app.folder_claims(), 0);
}

// ───────────────────────── 되돌리기: 사용자 폴더는 그대로 ─────────────────────────

async fn assert_only_user_folder_left(world: &World, engine: &Engine, before: &[(String, Vec<u8>)], what: &str) {
    assert!(world.session_dirs().is_empty(), "{what}: 세션 폴더가 남았다 {:?}", world.session_dirs());
    assert!(world.sandbox_work_dirs().is_empty(), "{what}: 샌드박스 작업 폴더가 남았다 {:?}", world.sandbox_work_dirs());
    assert_eq!(json(&send(engine, "GET", "/api/sessions", None).await), serde_json::json!([]), "{what}: 표에 세션이 남았다");
    assert_eq!(world.user_tree(), before, "{what}: 사용자 폴더가 바뀌었다");
    assert_eq!(engine.app.folder_claims(), 0, "{what}: 점유가 풀리지 않았다");
}

#[tokio::test]
async fn 로그인이_안_됐으면_409이고_세션_폴더만_지우며_점유를_푼다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.flag("claude-logged-out", "");
    let before = world.user_tree();
    let engine = start(&world, &[]).await;
    let r = create(&engine, LOCAL).await;
    assert_eq!(r.status(), 409, "{}", text(&r));
    assert!(error_of(&r).starts_with("로컬 Claude Code를 쓸 수 없습니다: "), "{}", error_of(&r));
    assert_only_user_folder_left(&world, &engine, &before, "로그인 안 됨").await;
    // 로그인 확인은 사용자 폴더가 아니라 빈 임시 폴더에서 돈다(#1845)
    assert!(!world.claude_calls().starts_with(world.project_dir().to_str().unwrap()), "{}", world.claude_calls());
    world.unflag("claude-logged-out");
    assert_eq!(create(&engine, LOCAL).await.status(), 201, "실패한 만들기가 점유를 남겼다");
}

#[tokio::test]
async fn compose_설정을_못_읽으면_500이고_샌드박스와_세션_폴더만_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.flag("docker-config.fail", "");
    let before = world.user_tree();
    let engine = start(&world, &[]).await;
    let r = create(&engine, LOCAL).await;
    assert_eq!(r.status(), 500, "{}", text(&r));
    assert_only_user_folder_left(&world, &engine, &before, "compose 설정 실패").await;
}

#[tokio::test]
async fn 단계가_패닉해도_세션_폴더만_되돌리고_사용자_폴더는_그대로다() {
    let _serial = SERIAL.lock().await;
    for step in ["prepare_workdir", "register_session", "remember_git", "begin_boot"] {
        let world = World::new();
        std::fs::write(world.project_dir().join("app/mine.txt"), "사용자가 고친 파일\n").unwrap();
        let before = world.user_tree();
        let engine = start_custom(&world, &[], Some(step)).await;
        let r = create(&engine, LOCAL).await;
        assert_eq!(r.status(), 501, "{step}: {}", text(&r));
        assert!(error_of(&r).contains("만든 것은 모두 되돌렸습니다"), "{step}: {}", error_of(&r));
        assert_only_user_folder_left(&world, &engine, &before, step).await;
    }
}

#[tokio::test]
async fn 요청이_끊겨도_실패하면_사용자_폴더는_그대로이고_점유가_풀린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.flag("claude-sleep", "1");
    world.flag("claude-logged-out", "");
    let before = world.user_tree();
    let engine = start(&world, &[]).await;
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    let head = format!("POST /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{LOCAL}", engine.token, LOCAL.len());
    stream.write_all(head.as_bytes()).await.unwrap();
    wait_until("로그인 확인을 부름", || world.claude_calls().lines().count() == 1).await;
    assert_eq!(world.session_dirs().len(), 1, "끊기 전에 세션 폴더가 만들어져 있어야 이 시험이 뜻이 있다");
    drop(stream);
    tokio::time::sleep(Duration::from_millis(1800)).await;
    assert_only_user_folder_left(&world, &engine, &before, "끊긴 요청의 실패").await;
}

// ───────────────────────── 지우기·종료: 세션 폴더만 ─────────────────────────

#[tokio::test]
async fn 지우기는_세션_폴더만_지우고_사용자_폴더와_사용자_저장소는_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    git(&world.project_dir(), &["init", "-q"]);
    git(&world.project_dir(), &["add", "-A"]);
    git(&world.project_dir(), &["commit", "-q", "-m", "사용자 커밋"]);
    let engine = start(&world, &[]).await;
    let id = session_id(&json(&create(&engine, LOCAL).await));
    // 세션 동안 사람이 폴더를 고쳤다
    std::fs::write(world.project_dir().join("app/mine.txt"), "사람이 고침\n").unwrap();
    let before = world.user_tree();
    assert_eq!(send(&engine, "DELETE", &format!("/api/sessions/{id}"), None).await.status(), 200);
    let deleted = send(&engine, "POST", &format!("/api/sessions/{id}/delete"), None).await;
    assert_eq!(deleted.status(), 200, "{}", text(&deleted));
    assert!(world.session_dirs().is_empty(), "{:?}", world.session_dirs());
    assert_eq!(world.user_tree(), before, "지우기가 사용자 폴더를 바꿨다");
    assert_eq!(git(&world.project_dir(), &["status", "--porcelain"]), "?? app/mine.txt\n");
}

#[tokio::test]
async fn 종료_신호에는_compose_down만_부르고_사용자_폴더는_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = session_id(&json(&create(&engine, LOCAL).await));
    let before = world.user_tree();
    let stored_path = world.sessions.join(format!("demo-{id}/.git/b-studio/session.json"));
    let stored: Value = serde_json::from_slice(&std::fs::read(&stored_path).unwrap()).unwrap();
    let sandbox = stored["sandbox"]["id"].as_str().unwrap().to_owned();
    let created_calls = world.docker_calls().lines().count();
    engine.app.shutdown();
    wait_until("종료 정리", || world.docker_calls().lines().count() >= created_calls + 2).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let calls = world.docker_calls();
    assert!(calls.contains(&format!("compose --project-name {sandbox} down --volumes --remove-orphans --rmi local")), "{calls}");
    assert_eq!(world.user_tree(), before);
    assert!(stored_path.is_file());
}

// ───────────────────────── 옮기지 않은 뒤 라우트는 아무것도 바꾸기 전에 501(켜기는 `engine_boot_local.rs`, 터미널 열기의 성공 길은 `engine_terminal_local_open.rs`) ─────────────────────────

#[tokio::test]
async fn 내_폴더_세션의_터미널_열기는_내_폴더라서_거절하지_않고_이어서_작업은_아무것도_바꾸지_않고_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = session_id(&json(&create(&engine, LOCAL).await));
    let before = (world.user_tree(), tree_of(&world.sessions), world.docker_calls());

    // 터미널 열기는 연다(ADR-360). 이 세계에는 훅을 돌릴 node가 없어 준비에서 501이다: 내 폴더라서 거절하지 않고, 아무것도 바꾸지 않는다
    let open = send(&engine, "POST", &format!("/api/sessions/{id}/terminal"), Some(r#"{"action":"open","cols":80,"rows":24}"#)).await;
    assert_eq!(open.status(), 501, "{}", text(&open));
    assert!(!text(&open).contains("내 폴더"), "{}", text(&open));
    // 멈춘 뒤 이어서 작업하기
    assert_eq!(send(&engine, "DELETE", &format!("/api/sessions/{id}"), None).await.status(), 200);
    let after_stop = (world.user_tree(), world.docker_calls());
    let resume = send(&engine, "POST", &format!("/api/sessions/{id}/resume"), None).await;
    assert_eq!(resume.status(), 501, "{}", text(&resume));
    assert_eq!((world.user_tree(), world.docker_calls()), after_stop);
    assert_eq!(before.0, world.user_tree());
    let status = json(&send(&engine, "GET", &format!("/api/sessions/{id}"), None).await)["status"].clone();
    assert_eq!(status, "stopped");
}

#[tokio::test]
async fn 첫_요청과_함께_만드는_내_폴더_방식은_아직_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let r = create(&engine, r#"{"projectId":"demo","workspace":"local","route":"direct","backend":"claude-code","request":"안녕","terminal":true}"#).await;
    assert_eq!(r.status(), 501, "{}", text(&r));
    assert!(world.session_dirs().is_empty());
    assert_eq!(world.claude_calls(), "");
}

// ───────────────────────── 바뀐 파일 수(desk 사이드바) ─────────────────────────

#[tokio::test]
async fn 바뀐_파일_수는_사용자_폴더를_세션의_체크포인트_저장소로_센다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = session_id(&json(&create(&engine, LOCAL).await));
    std::fs::write(world.project_dir().join("app/readme.txt"), "사람이 고침\n").unwrap();
    std::fs::write(world.project_dir().join("app/new.txt"), "새 파일\n").unwrap();
    // 첫 읽기는 모름(읽기를 띄운다), 그 뒤 값이 온다
    let mut count = Value::Null;
    for _ in 0..100 {
        let agents = json(&send(&engine, "GET", "/api/agents", None).await);
        let row = agents["items"].as_array().and_then(|rows| rows.iter().find(|row| row["id"] == id.as_str())).cloned().unwrap_or(Value::Null);
        count = row["pendingFiles"].clone();
        if !count.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(count, 2, "사용자 폴더의 바뀐 파일을 세지 못했다");
}

// ───────────────────────── 만들 때 잰 실제 경로의 기억(#1903, ADR-353 덧붙임) ─────────────────────────
// Node(`apps/studio/lib/server/local-folder-pin.ts`)와 같은 파일·같은 형식이다. 읽기는 막는 쪽이라 모르면 `None`(되돌리기·커밋 거절)이다.

use jangseung_server::engine::boot_run::PersistBase;

const PIN_FILE: &str = ".git/jangseung-local-folder-real";

/// 세션의 저장 값에서 다시 읽는 자리(서버를 껐다 켠 뒤)가 쓰는 `PersistBase`. 사용자 폴더와 세션 폴더만 있으면 된다
fn reloaded(world: &World, id: &str) -> PersistBase {
    PersistBase {
        preview_token: String::new(),
        git: None,
        source_dirty_files: 0,
        state_dir: world.sessions.join(format!("demo-{id}")).to_string_lossy().into_owned(),
        local_work_dir: Some(world.project_dir().to_string_lossy().into_owned()),
        author: jangseung_io::checkpoint_clone::Author::default_author(),
    }
}

fn pin_file(world: &World, id: &str) -> PathBuf {
    world.sessions.join(format!("demo-{id}")).join(PIN_FILE)
}

#[tokio::test]
async fn 만들_때_잰_실제_경로를_세션_저장소_안_파일에_0600으로_줄바꿈_없이_남긴다() {
    let _serial = SERIAL.lock().await;
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let response = create(&engine, LOCAL).await;
    assert_eq!(response.status(), 201, "{}", text(&response));
    let id = session_id(&json(&response));
    let file = pin_file(&world, &id);
    let bytes = std::fs::read(&file).expect("기억 파일");
    assert_eq!(bytes, std::fs::canonicalize(world.project_dir()).unwrap().to_string_lossy().as_bytes(), "줄바꿈 없이 실제 경로 그대로");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    // 임시 파일이 남지 않고, 사용자 폴더에는 아무것도 쓰지 않는다
    let leftovers: Vec<String> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.ends_with(".tmp")).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert!(!world.project_dir().join(".git").exists());
}

#[tokio::test]
async fn 서버를_껐다_켠_뒤_자리가_링크로_바뀌었으면_다시_재지_않고_만들_때의_자리를_쓴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = session_id(&json(&create(&engine, LOCAL).await));
    let real = std::fs::canonicalize(world.project_dir()).unwrap();
    let other = world.root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    // 서버가 꺼진 사이 사용자 폴더 자리가 다른 폴더를 가리키는 링크로 바뀐다
    std::fs::rename(world.project_dir(), world.root.join("moved-demo")).unwrap();
    std::os::unix::fs::symlink(&other, world.project_dir()).unwrap();

    let pinned = reloaded(&world, &id).pinned_local_real();

    assert_eq!(pinned, Some(real), "만들 때의 자리여야 한다(링크 너머 {} 가 아니다)", std::fs::canonicalize(&other).unwrap().display());
    assert_ne!(pinned, std::fs::canonicalize(world.project_dir()).ok(), "지금 자리와 다르므로 `local_folder_unchanged`가 거절한다");
}

#[tokio::test]
async fn 기억_파일이_없는_옛_세션은_지금_자리가_진짜_폴더일_때만_그_실제_경로를_쓴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = session_id(&json(&create(&engine, LOCAL).await));
    std::fs::remove_file(pin_file(&world, &id)).unwrap();
    let real = std::fs::canonicalize(world.project_dir()).unwrap();
    assert_eq!(reloaded(&world, &id).pinned_local_real(), Some(real), "진짜 폴더");
    let other = world.root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let moved = world.root.join("moved-demo");
    std::fs::rename(world.project_dir(), &moved).unwrap();
    std::os::unix::fs::symlink(&other, world.project_dir()).unwrap();
    assert_eq!(reloaded(&world, &id).pinned_local_real(), None, "링크");
    std::fs::remove_file(world.project_dir()).unwrap();
    assert_eq!(reloaded(&world, &id).pinned_local_real(), None, "없음");
    std::fs::write(world.project_dir(), "폴더가 아니다\n").unwrap();
    assert_eq!(reloaded(&world, &id).pinned_local_real(), None, "파일");
}

#[tokio::test]
async fn 기억_파일의_내용이_빈_값_상대_경로_줄바꿈_널이면_기준_없음이고_읽기_오류도_기준_없음이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let id = session_id(&json(&create(&engine, LOCAL).await));
    let file = pin_file(&world, &id);
    for bad in ["", "relative/path", "./app", "/abs/path\n", "/abs/pa\nth", "/abs/pa\0th", "\n"] {
        std::fs::write(&file, bad).unwrap();
        assert_eq!(reloaded(&world, &id).pinned_local_real(), None, "{bad:?}: 지금 자리로 되돌아가면 안 된다");
    }
    // 읽기 오류(ENOENT가 아님): 파일 자리에 폴더가 있다. 옛 세션처럼 지금 자리로 되돌아가면 안 된다
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert_eq!(reloaded(&world, &id).pinned_local_real(), None, "읽기 오류");
    // 올바른 값(Node가 쓴 것과 같은 모양)은 그대로 쓴다. 지금 자리와 달라도 그 값이다
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, "/some/where/else").unwrap();
    assert_eq!(reloaded(&world, &id).pinned_local_real(), Some(PathBuf::from("/some/where/else")));
}
