//! 내 폴더 방식(`workspace: "local"`) 세션의 터미널 열기·실행(#1883, ADR-360)을 진짜 세션·진짜 git·진짜 PTY(가짜 claude)로 본다.
//! 열기는 사용자 폴더에서 CLI를 띄우고, 실행 앞의 직접 수정 저장은 세션 폴더의 저장소로만 남고, 턴 끝 체크포인트 커밋·게이트 읽기·요구사항 읽기·발행 기록 읽기는
//! 작업 트리를 **사용자 폴더**로 읽는다(세션 폴더가 아니다). 사용자 폴더 자리가 만들 때와 달라졌으면 열지도, 커밋하지도, 읽지도 않는다.
//! 진짜 docker·모델·CLI·GitHub·3000번 포트를 쓰지 않는다(가짜 docker·가짜 claude, node 자리에는 `true`). 모든 폴더는 임시 폴더다. 기계에 달린 값은 기대값에 넣지 않는다.
#![allow(dead_code, unused_imports)]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{raw_request, RawResponse};
use jangseung_guard::js_json::JsValue;
use jangseung_server::auth::Env;
use jangseung_server::engine::close_revert::{revert_run, EngineRevertEffects, RevertOptions};
use jangseung_server::engine::local_edits::{keep_agent_changes, kept_on_stop, save_local_edits, LOCAL_EDITS_SECRETS_REFUSED, LOCAL_FOLDER_MOVED};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use serde_json::{json, Value};
use jangseung_guard::js_json;
use jangseung_server::engine::terminal_gateway::GatewayHandlers;
use jangseung_server::engine::terminal_verification::VerificationDeps;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const LOCAL: &str = r#"{"projectId":"demo","workspace":"local"}"#;
/// 지어낸 시크릿 값(8자 이상). 어느 커밋에도 들어가면 안 된다
const FAKE_SECRET: &str = "pk_test_fake_1883_asdfgh";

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
        let docker = bin.join("docker");
        common::write_executable(&docker, &format!(
            "#!/bin/sh\necho \"$@\" >> '{0}/docker-calls.log'\ncase \"$*\" in *\" config --format json\"*)\n  echo '{{\"name\":\"x\",\"services\":{{\"app\":{{}}}}}}';;\nesac\nexit 0\n",
            root.display()
        ));
        // 가짜 claude: `auth status`에는 로그인된 척하고, 그 밖에는 띄워진 폴더(`pwd -P`)를 적고 오래 잠든다(PTY가 닫히면 SIGHUP으로 끝난다)
        let mark = root.join("claude.log");
        common::write_executable(&bin.join("claude"), &format!("#!/bin/sh\nif [ \"$1\" = auth ]; then echo '{{\"loggedIn\":true}}'; exit 0; fi\necho \"$(pwd -P)\" >> '{}'\nexec sleep 300\n", mark.display()));
        // 훅 스크립트를 돌릴 node 자리: 기계의 실행 파일 `true`(ping은 통과한다)
        let node = bin.join("node");
        std::fs::copy("/usr/bin/true", &node).unwrap();
        std::fs::set_permissions(&node, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let world = World { _temp: temp, root, sessions, home, projects, docker };
        let dir = world.project_dir();
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        world
    }

    fn project_dir(&self) -> PathBuf {
        self.projects.join("demo")
    }

    fn session_dir(&self, id: &str) -> PathBuf {
        self.sessions.join(format!("demo-{id}"))
    }

    fn env(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_DIR".to_owned(), self.projects.to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECT_REGISTRY".to_owned(), self.root.join("registry.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODEL_DEFAULTS_FILE".to_owned(), self.root.join("model-defaults.json").to_string_lossy().into_owned()),
            ("JANGSEUNG_MODE".to_owned(), "claude-code".to_owned()),
            ("JANGSEUNG_AUTH".to_owned(), "none".to_owned()),
        ]
    }

    /// 자식 프로세스의 환경. **안전장치**: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다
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

    /// 가짜 claude가 뜬 폴더(떴을 때마다 한 줄)
    fn launched(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("claude.log")).map(|text| text.lines().map(str::to_owned).collect()).unwrap_or_default()
    }

    fn stored(&self, id: &str) -> (Value, String) {
        let text = std::fs::read_to_string(self.session_dir(id).join(".git/b-studio/session.json")).unwrap();
        (serde_json::from_str(&text).unwrap(), text)
    }
}

/// 폴더의 지문(경로 → 종류와 내용). 링크는 링크 글자, 폴더는 빈 값. 따라가지 않는다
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

async fn start(world: &World) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env();
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = Arc::new(EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.docker.to_str().unwrap()).with_process_env(world.process_env()));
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

async fn create(engine: &Engine, body: &str) -> String {
    let response = send(engine, "POST", "/api/sessions", Some(body)).await;
    assert_eq!(response.status(), 201, "{}", String::from_utf8_lossy(&response.body));
    let snapshot: Value = serde_json::from_slice(&response.body).unwrap();
    snapshot["id"].as_str().unwrap().to_owned()
}

/// 사용자 설정을 읽지 않는 git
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

/// 세션 폴더의 체크포인트 저장소를 사용자 폴더를 작업 트리로 읽는다
fn checkpoint_git(world: &World, id: &str, args: &[&str]) -> String {
    let git_dir = world.session_dir(id).join(".git");
    let work = world.project_dir();
    let mut full: Vec<&str> = vec!["--git-dir", git_dir.to_str().unwrap(), "--work-tree", work.to_str().unwrap()];
    full.extend_from_slice(args);
    let out = std::process::Command::new("git")
        .args(&full)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// 사용자 폴더를 사용자의 git 저장소로 만든다: 커밋 하나, 무시 규칙, 커밋하지 않은 수정 하나, 추적하지 않는 파일 하나
fn user_repository(world: &World) {
    let dir = world.project_dir();
    write(&dir.join(".gitignore"), "*.log\n");
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "사용자 커밋"]);
    write(&dir.join("app/readme.txt"), "데모(사용자가 고치는 중)\n");
    write(&dir.join("notes.txt"), "사용자 메모\n");
}

/// 세션 저장소의 HEAD
fn session_head(world: &World, id: &str) -> String {
    checkpoint_git(world, id, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn snapshot_shas(engine: &Engine, id: &str) -> Vec<String> {
    let (_, shared) = engine.app.live_session(id).expect("세션");
    let table = shared.lock().unwrap();
    match table.get(id).unwrap().snapshot().prop("checkpoints") {
        Some(JsValue::Arr(list)) => list.iter().map(|item| item.prop("sha").and_then(JsValue::as_str).unwrap().to_owned()).collect(),
        other => panic!("checkpoints가 없습니다: {other:?}"),
    }
}

fn memory_head(engine: &Engine, id: &str) -> Option<String> {
    let (boot, _) = engine.app.live_session(id).expect("세션");
    boot.git_memory().map(|memory| memory.last_checkpoint)
}

async fn local_session(world: &World) -> (Engine, String) {
    let engine = start(world).await;
    let id = create(&engine, LOCAL).await;
    (engine, id)
}

async fn revert(engine: &Engine, id: &str) -> Result<jangseung_server::engine::close_revert::Reverted, String> {
    let (boot, shared) = engine.app.live_session(id).expect("세션");
    revert_run(&EngineRevertEffects::new(boot, shared, id), &RevertOptions { host_only: true, ..RevertOptions::default() }).await
}

async fn save(engine: &Engine, id: &str) -> Result<Option<JsValue>, String> {
    let (boot, shared) = engine.app.live_session(id).expect("세션");
    save_local_edits(&boot, &shared, id).await
}

const OPEN: &str = r#"{"action":"open","cols":80,"rows":24}"#;

async fn open(engine: &Engine, id: &str) -> RawResponse {
    send(engine, "POST", &format!("/api/sessions/{id}/terminal"), Some(OPEN)).await
}

fn body_text(response: &RawResponse) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..600 {
        if condition() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

fn real(path: &Path) -> String {
    std::fs::canonicalize(path).unwrap().to_string_lossy().into_owned()
}

/// 사용자 폴더 자리를 다른 폴더를 가리키는 링크로 바꾼다(원래 폴더는 옆으로 옮긴다). 링크 너머 폴더를 돌려준다
fn swap_user_folder_for_link(world: &World) -> PathBuf {
    let user = world.project_dir();
    let other = world.root.join("other");
    write(&other.join("app/readme.txt"), "다른 폴더\n");
    write(&other.join("intruder.txt"), "다른 폴더의 파일\n");
    std::fs::rename(&user, world.root.join("moved-demo")).unwrap();
    std::os::unix::fs::symlink(&other, &user).unwrap();
    other
}

async fn prompt(engine: &Engine, id: &str, text: &str) -> Result<jangseung_server::engine::terminal_gateway::PromptOutcome, String> {
    let hooks = engine.app.terminal_handlers(id).await.unwrap();
    let body = js_json::parse(&json!({ "prompt": text, "session_id": "x" }).to_string()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(60), hooks.prompt(&body)).await.expect("요청 시작이 60초 안에 끝나지 않았습니다")
}

fn commit_facts() -> jangseung_server::engine::checkpoint_commit::CommitFacts {
    jangseung_server::engine::checkpoint_commit::CommitFacts { checks_json: "[]".to_owned(), summary: "고쳤습니다".to_owned(), passed_stages: vec!["implement".to_owned()], ..Default::default() }
}

// ═════════════════════════ 열기 ═════════════════════════

#[tokio::test]
async fn 열기는_사용자_폴더에서_cli를_띄우고_사용자_폴더와_사용자_git은_한_바이트도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    user_repository(&world);
    let (engine, id) = local_session(&world).await;
    let user = world.project_dir();
    let (tree, user_git) = (tree_of(&user), tree_of(&user.join(".git")));
    let refs_before = tree_of(&world.session_dir(&id).join(".git/refs"));
    let response = open(&engine, &id).await;
    assert_eq!((response.status(), body_text(&response)), (200, r#"{"ok":true}"#.to_owned()), "내 폴더 세션의 터미널 열기가 열리지 않았다");
    wait_until("가짜 claude가 뜸", || !world.launched().is_empty()).await;
    // CLI는 사용자 폴더에서 뜬다(세션 폴더가 아니다)
    assert_eq!(world.launched(), vec![real(&user)]);
    assert_ne!(world.launched()[0], real(&world.session_dir(&id)));
    // 사용자 폴더(.git 포함)는 그대로다. 세션 폴더도 열기만으로는 바뀌지 않는다(저장 파일은 터미널 쪽 기억이 예약할 수 있어 저장소만 본다)
    assert_eq!(tree_of(&user), tree);
    assert_eq!(tree_of(&user.join(".git")), user_git);
    assert_eq!(tree_of(&world.session_dir(&id).join(".git/refs")), refs_before, "열기만으로 세션 저장소의 refs가 바뀌었다");
    let stopped = send(&engine, "DELETE", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(stopped.status(), 200, "{}", body_text(&stopped));
}

#[tokio::test]
async fn 사용자_폴더_자리가_바뀌었으면_열지_않고_아무것도_만들지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let other = swap_user_folder_for_link(&world);
    let before = tree_of(&other);
    let response = open(&engine, &id).await;
    assert_eq!(response.status(), 409, "{}", body_text(&response));
    assert!(body_text(&response).contains(LOCAL_FOLDER_MOVED), "{}", body_text(&response));
    assert!(world.launched().is_empty(), "claude가 떴다");
    assert!(engine.app.gateways().is_empty(), "관문이 남았다");
    assert_eq!(std::fs::read_dir(world.root.join("gateway")).unwrap().count(), 0, "관문 폴더에 파일이 남았다");
    assert_eq!(tree_of(&other), before, "링크 너머 폴더가 바뀌었다");
}

// ═════════════════════════ 실행 앞 ═════════════════════════

#[tokio::test]
async fn 요청을_시작하면_사람이_고친_파일을_세션_저장소의_직접_수정으로_남기고_실행이_열린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    user_repository(&world);
    let (engine, id) = local_session(&world).await;
    let user = world.project_dir();
    // 세션을 만든 뒤 사람이 스튜디오 밖에서 고친다(고친 파일 하나, 새 파일 하나)
    write(&user.join("app/readme.txt"), "데모(만든 뒤 사람이 고침)\n");
    write(&user.join("later.txt"), "만든 뒤 사람이 더함\n");
    let user_git = tree_of(&user.join(".git"));
    let first = session_head(&world, &id);
    let outcome = prompt(&engine, &id, "readme를 고쳐 주세요").await.expect("요청 시작");
    assert_eq!(outcome, Default::default());
    let now = session_head(&world, &id);
    assert_ne!(now, first, "직접 수정이 체크포인트로 남지 않았다");
    assert!(checkpoint_git(&world, &id, &["log", "-1", "--format=%s"]).contains("직접 수정: 파일 2개"), "{}", checkpoint_git(&world, &id, &["log", "-1", "--format=%s"]));
    assert_eq!(tree_of(&user.join(".git")), user_git, "사용자 git이 바뀌었다");
    let host = engine.app.terminal_run_host(&id).await.unwrap();
    assert_eq!(jangseung_server::engine::terminal_run::RunHost::runs(&host).started(), 1, "실행이 열리지 않았다");
}

// ═════════════════════════ 턴 끝 ═════════════════════════

#[tokio::test]
async fn 턴_끝_체크포인트_커밋은_사용자_폴더의_바뀐_파일을_세션_저장소에_남긴다() {
    use jangseung_server::engine::checkpoint_commit::{commit_session_checkpoint, CommitOutcome};
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let (boot, shared) = engine.app.live_session(&id).expect("세션");
    write(&world.project_dir().join("app/readme.txt"), "에이전트가 고침\n");
    let before = session_head(&world, &id);
    // 게이트가 본 지문: 진짜 실행과 같은 읽기(도구 밖 변경 읽기의 지문)로 잰다. 비워 넘기면 바뀐 파일을 게이트가 보지 않은 것으로 읽어 커밋하지 않는다(staged_mismatch)
    let deps = engine.app.terminal_verification_deps(&id).await.map_err(|error| error.message).expect("값");
    let project = deps.project().await.unwrap();
    let (_, fingerprint) = deps.outside_readers(&project).await.expect("읽기");
    let tracked = fingerprint(vec!["app/readme.txt".to_owned()]).await.expect("지문");
    assert_eq!(tracked.keys().cloned().collect::<Vec<_>>(), vec!["app/readme.txt".to_owned()]);
    let outcome = commit_session_checkpoint(&boot, &shared, &id, "readme를 고쳐 주세요", false, &commit_facts(), &|| tracked.clone(), None).await.expect("커밋");
    assert!(matches!(outcome, CommitOutcome::Committed { .. }), "커밋되지 않았다");
    assert_ne!(session_head(&world, &id), before);
    assert!(checkpoint_git(&world, &id, &["show", "HEAD:app/readme.txt"]).contains("에이전트가 고침"));
}

#[tokio::test]
async fn 턴_끝_체크포인트_커밋은_사용자_폴더_자리가_바뀌었으면_git을_부르지_않고_링크_너머를_커밋하지_않는다() {
    use jangseung_server::engine::checkpoint_commit::commit_session_checkpoint;
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let (boot, shared) = engine.app.live_session(&id).expect("세션");
    let before = session_head(&world, &id);
    let other = swap_user_folder_for_link(&world);
    let other_tree = tree_of(&other);
    let tracked = std::collections::BTreeMap::new();
    let error = commit_session_checkpoint(&boot, &shared, &id, "readme를 고쳐 주세요", false, &commit_facts(), &|| tracked.clone(), None).await.expect_err("거절");
    assert!(format!("{error:?}").contains(LOCAL_FOLDER_MOVED) || format!("{error:?}").contains("자리에 없습니다"), "{error:?}");
    assert_eq!(session_head(&world, &id), before, "링크 너머 폴더의 파일이 체크포인트로 남았다");
    assert_eq!(tree_of(&other), other_tree);
}

// ═════════════════════════ 작업 트리를 읽는 자리 ═════════════════════════

#[tokio::test]
async fn 게이트의_도구_밖_변경_읽기는_사용자_폴더를_읽고_자리가_바뀌면_거절한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let deps = engine.app.terminal_verification_deps(&id).await.map_err(|error| error.message).expect("값");
    let project = deps.project().await.unwrap();
    write(&world.project_dir().join("app/readme.txt"), "에이전트가 고침\n");
    let (pending, _fingerprint) = deps.outside_readers(&project).await.expect("같은 폴더 확인이 내 폴더 세션을 거절했다");
    assert_eq!(pending().await.unwrap(), vec!["app/readme.txt".to_owned()]);
    // 자리가 바뀌면: 읽기를 만들 때도, 만든 읽기를 부를 때도 거절한다(확인하는 쪽과 읽는 쪽이 같은 규칙)
    let other = swap_user_folder_for_link(&world);
    assert!(deps.outside_readers(&project).await.is_err(), "자리가 바뀌었는데 읽기를 만들어 주었다");
    let late = pending().await;
    assert!(late.is_err(), "자리가 바뀐 뒤에 만든 읽기가 링크 너머를 읽었다: {late:?}");
    assert!(tree_of(&other).iter().any(|(path, _)| path == "intruder.txt"));
}

#[tokio::test]
async fn 요구사항_문서는_세션_저장소의_체크포인트에서_읽고_사용자의_git은_읽지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 사용자 폴더는 자기 git 저장소다(다른 기록)
    write(&world.project_dir().join("docs/requirements.md"), "사용자 저장소의 문서\n");
    user_repository(&world);
    let (engine, id) = local_session(&world).await;
    let deps = engine.app.terminal_verification_deps(&id).await.map_err(|error| error.message).expect("값");
    let sha = deps.last_checkpoint().await.unwrap().expect("첫 체크포인트");
    // 세션 저장소의 첫 체크포인트에는 사용자 폴더의 문서가 들어 있다
    assert_eq!(deps.requirements_at(&sha).await, Ok(Some("사용자 저장소의 문서\n".to_owned())));
}

#[tokio::test]
async fn 발행_기록은_사용자_폴더의_docs에서_읽는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let (boot, shared) = engine.app.live_session(&id).expect("세션");
    write(&world.project_dir().join("docs/requirements.issues.json"), r#"{"byId":{"R1":{"number":1}}}"#);
    jangseung_server::engine::issue_sync_skip::notify_if_published(&boot, &shared, &id);
    let notices = notice_texts(&engine, &id).await;
    assert!(notices.iter().any(|text| text.contains("요구사항 이슈")), "발행 기록이 있는데 알리지 않았다: {notices:?}");
}

#[tokio::test]
async fn 발행_기록_읽기는_사용자_폴더_자리가_바뀌었으면_알림으로_기울인다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let (boot, shared) = engine.app.live_session(&id).expect("세션");
    swap_user_folder_for_link(&world);
    jangseung_server::engine::issue_sync_skip::notify_if_published(&boot, &shared, &id);
    let notices = notice_texts(&engine, &id).await;
    assert!(notices.iter().any(|text| text.contains("읽지 못해 있는 것으로 봅니다")), "자리가 바뀌었는데 없음으로 접었다: {notices:?}");
}

/// 이벤트 되감기에서 알림(`notice`) 글을 모은다
async fn notice_texts(engine: &Engine, id: &str) -> Vec<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    stream.write_all(format!("GET /api/sessions/{id}/events HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n\r\n", engine.token).as_bytes()).await.unwrap();
    let mut got = Vec::new();
    let mut chunk = [0u8; 8192];
    for _ in 0..200 {
        match tokio::time::timeout(std::time::Duration::from_millis(50), stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(n)) => got.extend_from_slice(&chunk[..n]),
            Err(_) => {}
        }
        if String::from_utf8_lossy(&got).contains("snapshot_sync") {
            break;
        }
    }
    String::from_utf8_lossy(&got).lines().filter_map(|line| line.strip_prefix("data: ")).filter_map(|data| serde_json::from_str::<Value>(data).ok()).filter(|frame| frame["type"] == "notice").filter_map(|frame| frame["text"].as_str().map(str::to_owned)).collect()
}

#[tokio::test]
async fn 게이트의_프로젝트_파일_읽기는_사용자_폴더를_읽고_자리가_바뀌면_거절한다() {
    use jangseung_io::gate_host::{AutoNode, GateEffects};
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let effects = engine.app.live_gate_effects(&id, "run-1").expect("게이트 효과");
    // 프로젝트 루트(사용자 폴더)와 작업 트리가 같다: 사용자 폴더의 파일을 읽는다
    assert_eq!(effects.auto_lstat("app/readme.txt".to_owned()).await.map_err(|failure| format!("{failure:?}")), Ok(AutoNode::File));
    // 자리가 링크로 바뀌면 루트와 작업 트리가 같은 너머로 풀려도 읽지 않는다
    let other = swap_user_folder_for_link(&world);
    let before = tree_of(&other);
    assert!(effects.auto_lstat("intruder.txt".to_owned()).await.is_err(), "자리가 바뀌었는데 링크 너머 파일을 읽었다");
    assert!(effects.test_changes().await.is_err(), "자리가 바뀌었는데 링크 너머의 바뀐 파일을 읽었다");
    assert_eq!(tree_of(&other), before);
}

#[tokio::test]
async fn 턴_끝_앞쪽의_지문과_제외_파일_읽기는_자리가_바뀌면_git을_부르지_않는다() {
    use jangseung_server::engine::turn_front::FrontHost;
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let front = engine.app.terminal_front_host(&id, None).await.expect("앞쪽 호스트");
    assert!(front.pending_fingerprint().await.is_ok());
    swap_user_folder_for_link(&world);
    let error = front.pending_fingerprint().await.expect_err("자리가 바뀌었는데 지문을 읽었다");
    assert!(error.contains(LOCAL_FOLDER_MOVED), "{error}");
}

#[tokio::test]
async fn desk의_바뀐_파일_수는_자리가_바뀌면_링크_너머를_세지_않고_모름이다() {
    use jangseung_server::engine::agents_pending;
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let (_, shared) = engine.app.live_session(&id).expect("세션");
    let pending = agents_pending::of(&shared);
    write(&world.project_dir().join("app/readme.txt"), "고침\n");
    pending.refresh(&id, &shared).await;
    let _ = pending.get(&id, &shared);
    pending.refresh(&id, &shared).await;
    assert_eq!(pending.get(&id, &shared), Some(1), "사용자 폴더의 바뀐 파일 하나를 세지 못했다");
    swap_user_folder_for_link(&world);
    pending.refresh(&id, &shared).await;
    assert_eq!(pending.get(&id, &shared), None, "자리가 바뀌었는데 링크 너머를 셌다");
}
