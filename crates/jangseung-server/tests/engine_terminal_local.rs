//! 내 폴더 방식(`workspace: "local"`) 세션의 터미널 실행이 쓰는 저장소 효과(#1883, ADR-353)를 진짜 git으로 본다:
//! 실행 전 직접 수정 저장(`saveLocalEdits`), 남긴 에이전트 변경의 기억(`keepAgentChanges`·`keptAgentChanges`), 실행을 닫을 때의 되돌리기(`revertRunDetailed`의 Git 쪽).
//! 시험은 만들기 라우트로 진짜 세션을 만들고 그 세션의 켜기 값에 함수를 직접 부른다(터미널 열기·작업 트리 자리는 `engine_terminal_local_open.rs`, ADR-360).
//!
//! 가장 조심하는 것: 사용자 폴더는 사용자의 것이다. 체크포인트 저장소는 **세션 폴더의 `.git`**뿐이고 사용자 폴더의 `.git`은 읽지도 쓰지도 않는다.
//! 되돌리기가 지우는 범위(추적 안 된 파일·무시된 파일·링크·폴더 자리가 링크·파일·없는 경로로 바뀐 경우)를 고정한다.
//! 모든 폴더는 임시 폴더다. 진짜 docker·모델·CLI는 쓰지 않는다(`docker`·`claude`는 PATH 맨 앞의 가짜 스크립트다).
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
use serde_json::Value;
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
        common::write_executable(&bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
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

fn backups_under(dir: &Path) -> usize {
    std::fs::read_dir(dir.join(".git/b-studio/discarded")).map(|read| read.count()).unwrap_or(0)
}

// ═════════════════════════ 되돌리기 ═════════════════════════

#[tokio::test]
async fn 되돌리기는_세션_폴더의_저장소로만_하고_사용자의_git은_한_바이트도_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    user_repository(&world);
    let (engine, id) = local_session(&world).await;
    let user = world.project_dir();
    let user_git = tree_of(&user.join(".git"));
    let first = session_head(&world, &id);
    // 실행이 바꾼 것: 추적하는 파일 수정, 새 파일, 무시되는 파일
    write(&user.join("app/readme.txt"), "에이전트가 고침\n");
    write(&user.join("app/new.txt"), "에이전트가 만듦\n");
    write(&user.join("debug.log"), "무시되는 파일\n");

    let done = revert(&engine, &id).await.expect("되돌리기");

    assert_eq!(tree_of(&user.join(".git")), user_git, "사용자의 .git이 바뀌었다");
    assert_eq!(std::fs::read_to_string(user.join("app/readme.txt")).unwrap(), "데모(사용자가 고치는 중)\n", "만들 때(첫 체크포인트)의 내용으로 돌아간다");
    assert!(!user.join("app/new.txt").exists(), "실행이 만든 파일은 보관본을 남기고 지운다");
    assert_eq!(std::fs::read_to_string(user.join("notes.txt")).unwrap(), "사용자 메모\n", "만들기 전부터 있던 추적 안 된 파일은 첫 체크포인트에 들어 있어 남는다");
    assert_eq!(std::fs::read_to_string(user.join("debug.log")).unwrap(), "무시되는 파일\n", "무시된 파일은 지우지 않는다(Node와 같다)");
    assert_eq!(done.files, ["app/new.txt", "app/readme.txt"]);
    assert!(done.backup.is_some(), "보관본");
    assert_eq!(backups_under(&world.session_dir(&id)), 1, "보관본은 세션 폴더의 저장소에 있다");
    assert!(!user.join(".git/b-studio").exists(), "사용자의 .git에 보관본을 쓰지 않는다");
    assert_eq!(session_head(&world, &id), first);
    // 사용자 저장소: 커밋하지 않은 수정·추적 안 된 파일이 그대로다
    assert_eq!(git(&user, &["status", "--porcelain"]), " M app/readme.txt\n?? notes.txt\n");
}

#[tokio::test]
async fn 되돌리기는_폴더_안의_링크_너머를_지우거나_쓰지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let user = world.project_dir();
    let outside = world.root.join("outside");
    write(&outside.join("readme.txt"), "밖의 파일\n");
    write(&outside.join("keep.txt"), "밖에 있는 것\n");
    let outside_before = tree_of(&outside);
    // 실행이 바꾼 것: 밖을 가리키는 새 링크, 추적하는 폴더(app)를 밖을 가리키는 링크로 바꿔치기
    std::os::unix::fs::symlink(&outside, user.join("link")).unwrap();
    std::fs::rename(user.join("app"), world.root.join("app-moved")).unwrap();
    std::os::unix::fs::symlink(&outside, user.join("app")).unwrap();

    revert(&engine, &id).await.expect("되돌리기");

    assert_eq!(tree_of(&outside), outside_before, "링크 너머가 바뀌었다");
    assert!(std::fs::symlink_metadata(user.join("link")).is_err(), "새 링크는 링크 자체만 지운다");
    let app = std::fs::symlink_metadata(user.join("app")).unwrap();
    assert!(app.is_dir() && !app.file_type().is_symlink(), "추적하는 폴더는 링크가 아니라 폴더로 돌아온다");
    assert_eq!(std::fs::read_to_string(user.join("app/readme.txt")).unwrap(), "데모\n");
}

#[tokio::test]
async fn 사용자_폴더_자리가_링크_파일_없는_경로로_바뀌면_되돌리지_않고_아무것도_지우지_않는다() {
    let _serial = SERIAL.lock().await;
    for case in ["link", "file", "missing"] {
        let world = World::new();
        let (engine, id) = local_session(&world).await;
        let user = world.project_dir();
        write(&user.join("app/readme.txt"), "에이전트가 고침\n");
        let first = session_head(&world, &id);
        // 다른 폴더(추적 안 된 파일이 있다)
        let other = world.root.join("other");
        write(&other.join("app/readme.txt"), "다른 폴더\n");
        write(&other.join("only-here.txt"), "지우면 안 된다\n");
        let other_before = tree_of(&other);
        let moved = world.root.join("moved-demo");
        std::fs::rename(&user, &moved).unwrap();
        match case {
            "link" => std::os::unix::fs::symlink(&other, &user).unwrap(),
            "file" => std::fs::write(&user, "폴더가 아니다\n").unwrap(),
            _ => {}
        }
        let moved_before = tree_of(&moved);

        let error = revert(&engine, &id).await.expect_err(case);

        assert!(error.contains(LOCAL_FOLDER_MOVED), "{case}: {error}");
        assert_eq!(tree_of(&other), other_before, "{case}: 링크 너머의 폴더가 바뀌었다");
        assert_eq!(tree_of(&moved), moved_before, "{case}: 옮겨 둔 사용자 폴더가 바뀌었다");
        if case == "file" {
            assert_eq!(std::fs::read_to_string(&user).unwrap(), "폴더가 아니다\n");
        }
        assert_eq!(backups_under(&world.session_dir(&id)), 0, "{case}: 보관본도 남기지 않았다(버린 것이 없다)");
        assert_eq!(session_head(&world, &id), first);
    }
}

// ═════════════════════════ 직접 수정 저장 ═════════════════════════

#[tokio::test]
async fn 직접_수정은_세션_폴더의_저장소에만_검증_없음_체크포인트로_남고_사용자의_git은_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    user_repository(&world);
    let (engine, id) = local_session(&world).await;
    let user = world.project_dir();
    let first = session_head(&world, &id);
    write(&user.join("app/readme.txt"), "사람이 IDE에서 고침\n");
    write(&user.join("app/human.txt"), "사람이 만듦\n");
    let user_git = tree_of(&user.join(".git"));

    let checkpoint = save(&engine, &id).await.expect("저장").expect("체크포인트");

    let sha = checkpoint.prop("sha").and_then(JsValue::as_str).unwrap().to_owned();
    assert_eq!(checkpoint.prop("message").and_then(JsValue::as_str), Some("직접 수정: 파일 2개"));
    assert_ne!(sha, first);
    assert_eq!(session_head(&world, &id), sha);
    assert_eq!(checkpoint_git(&world, &id, &["rev-parse", "HEAD~1"]).trim(), first, "부모는 기억한 체크포인트다");
    let body = checkpoint_git(&world, &id, &["log", "-1", "--format=%B"]);
    assert!(body.contains("스튜디오 밖(IDE 등)에서 바꾼 파일입니다. 검증 게이트를 거치지 않았습니다."), "{body}");
    assert!(body.contains("Workflow-Verify: unverified"), "{body}");
    assert_eq!(checkpoint_git(&world, &id, &["status", "--porcelain"]), "");
    assert_eq!(snapshot_shas(&engine, &id), [sha.clone(), first.clone()], "스냅샷 맨 앞에 더한다");
    assert_eq!(memory_head(&engine, &id).as_deref(), Some(sha.as_str()), "기억한 Git이 새 체크포인트로 옮겨 간다");
    assert_eq!(tree_of(&user.join(".git")), user_git, "사용자의 .git이 바뀌었다");
    // 바뀐 것이 없으면 체크포인트를 만들지 않는다
    assert!(save(&engine, &id).await.expect("두 번째").is_none());
    assert_eq!(session_head(&world, &id), sha);
}

#[tokio::test]
async fn 남긴_에이전트_변경은_직접_수정으로_커밋하지_않고_변경으로_남긴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let user = world.project_dir();
    let (boot, shared) = engine.app.live_session(&id).unwrap();
    // 실행이 되돌리지 못하고 남긴 변경(목록을 읽어 기억한다)
    write(&user.join("app/agent.txt"), "에이전트가 남김\n");
    keep_agent_changes(&boot, &shared, &id, None).await;
    assert_eq!(boot.kept_agent_changes(), ["app/agent.txt"]);
    // 그 뒤 사람이 고친 파일
    write(&user.join("app/human.txt"), "사람이 고침\n");

    let checkpoint = save(&engine, &id).await.expect("저장").expect("체크포인트");

    assert_eq!(checkpoint.prop("message").and_then(JsValue::as_str), Some("직접 수정: 파일 1개"));
    assert_eq!(checkpoint_git(&world, &id, &["show", "--name-only", "--format=", "HEAD"]).trim(), "app/human.txt");
    assert_eq!(checkpoint_git(&world, &id, &["status", "--porcelain"]), "?? app/agent.txt\n", "에이전트 변경은 변경으로 남아 다음 게이트가 본다");
    assert_eq!(boot.kept_agent_changes(), ["app/agent.txt"], "지금도 바뀌어 있는 기억은 남는다");
    // 저장 파일: `git` 다음, `gatedCheckpoints` 앞(키가 없으면 그 자리)
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    let (stored, raw) = world.stored(&id);
    assert_eq!(stored["keptAgentChanges"], serde_json::json!(["app/agent.txt"]));
    assert!(raw.find("\"git\":").unwrap() < raw.find("\"keptAgentChanges\":").unwrap(), "{raw}");
    // 에이전트 변경을 사람이 되돌리면 기억에서 빠진다
    std::fs::remove_file(user.join("app/agent.txt")).unwrap();
    assert!(save(&engine, &id).await.expect("세 번째").is_none());
    assert!(boot.kept_agent_changes().is_empty());
}

#[tokio::test]
async fn 남긴_에이전트_변경의_목록을_읽지_못하면_모든_파일로_기억한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let (boot, shared) = engine.app.live_session(&id).unwrap();
    // 세션 저장소를 읽을 수 없게 한다(HEAD를 망가뜨린다)
    let head = world.session_dir(&id).join(".git/HEAD");
    let saved = std::fs::read(&head).unwrap();
    std::fs::write(&head, "망가짐\n").unwrap();
    keep_agent_changes(&boot, &shared, &id, None).await;
    std::fs::write(&head, saved).unwrap();
    assert_eq!(boot.kept_agent_changes(), [".."], "모든 파일과 맞는 항목(닫는 쪽)");
    // 그러면 사람이 고친 파일도 직접 수정으로 커밋하지 않는다
    write(&world.project_dir().join("app/human.txt"), "사람\n");
    assert!(save(&engine, &id).await.expect("저장").is_none());
}

#[tokio::test]
async fn 시크릿을_선언했거나_확인하지_못하면_직접_수정을_커밋하지_않고_실행을_시작하지_않는다() {
    let _serial = SERIAL.lock().await;
    for case in ["declared", "link"] {
        let world = World::new();
        let (engine, id) = local_session(&world).await;
        let user = world.project_dir();
        let first = session_head(&world, &id);
        match case {
            // 세션 중에 사용자 폴더의 studio.yaml이 시크릿을 선언한다(이 엔진은 값을 쥐지 않아 찾을 수 없다)
            "declared" => write(&user.join("studio.yaml"), &format!("{STUDIO_YAML}secrets:\n  PAYMENT_KEY:\n    services: [app]\n")),
            // studio.yaml이 밖을 가리키는 링크: 선언을 확인하지 못한다(모르는 것은 선언한 것으로 본다)
            _ => {
                let outside = world.root.join("outside-studio.yaml");
                std::fs::write(&outside, STUDIO_YAML).unwrap();
                std::fs::remove_file(user.join("studio.yaml")).unwrap();
                std::os::unix::fs::symlink(&outside, user.join("studio.yaml")).unwrap();
            }
        }
        write(&user.join("app/human.txt"), &format!("결제 키: {FAKE_SECRET}\n"));
        let before = tree_of(&user);

        let error = save(&engine, &id).await.expect_err(case);

        assert_eq!(error, LOCAL_EDITS_SECRETS_REFUSED, "{case}");
        assert!(!error.contains(&world.root.display().to_string()), "거절 글에 서버 경로를 싣지 않는다");
        assert_eq!(session_head(&world, &id), first, "{case}: 체크포인트를 만들지 않았다");
        assert!(!checkpoint_git(&world, &id, &["log", "--all", "-p"]).contains(FAKE_SECRET), "{case}");
        assert_eq!(tree_of(&user), before, "{case}: 사용자 폴더를 되돌리거나 지우지 않았다");
        assert_eq!(snapshot_shas(&engine, &id), [first]);
    }
}

/// #1879: 선언을 읽기 전에 잡은 studio.yaml의 지문이 커밋 직전에 달라졌으면(내용이 같아도 다시 쓰였으면) 직접 수정을 커밋하지 않는다. 그대로면 커밋한다
#[tokio::test]
async fn 선언을_읽기_전에_잡은_지문이_달라졌으면_직접_수정을_커밋하지_않는다() {
    use jangseung_io::checkpoint_local::BASIS_CHANGED_REFUSED;
    use jangseung_server::engine::local_edits::save_local_edits_with_basis;
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let user = world.project_dir();
    let first = session_head(&world, &id);
    let (boot, shared) = engine.app.live_session(&id).expect("세션");
    let effects = EngineRevertEffects::new(boot.clone(), shared.clone(), &id);
    write(&user.join("app/human.txt"), "사람\n");
    let (print, stamp) = effects.spec_basis().await.expect("지문");
    std::fs::write(user.join("studio.yaml"), std::fs::read(user.join("studio.yaml")).unwrap()).unwrap();
    let error = save_local_edits_with_basis(&boot, &shared, &id, &effects, print, stamp).await.expect_err("지문이 달라졌다");
    assert_eq!(error, BASIS_CHANGED_REFUSED);
    assert_eq!(session_head(&world, &id), first, "체크포인트를 만들지 않았다");
    assert_eq!(snapshot_shas(&engine, &id), [first.clone()]);
    // 지문을 새로 잡으면(그대로면) 같은 저장이 커밋된다
    let (print, stamp) = effects.spec_basis().await.expect("지문");
    let done = save_local_edits_with_basis(&boot, &shared, &id, &effects, print, stamp).await.expect("저장");
    assert!(done.is_some());
    assert_ne!(session_head(&world, &id), first);
}

#[tokio::test]
async fn 사용자_폴더_자리가_바뀌면_직접_수정을_커밋하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let (engine, id) = local_session(&world).await;
    let user = world.project_dir();
    let first = session_head(&world, &id);
    let other = world.root.join("other");
    write(&other.join("app/readme.txt"), "다른 폴더\n");
    std::fs::rename(&user, world.root.join("moved-demo")).unwrap();
    std::os::unix::fs::symlink(&other, &user).unwrap();
    let error = save(&engine, &id).await.expect_err("거절");
    assert!(error.contains(LOCAL_FOLDER_MOVED), "{error}");
    assert_eq!(session_head(&world, &id), first);
}

#[tokio::test]
async fn 작업_복사본_세션에서는_아무것도_하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world).await;
    let id = create(&engine, r#"{"projectId":"demo"}"#).await;
    let work = world.session_dir(&id);
    write(&work.join("app/human.txt"), "바뀜\n");
    let head = git(&work, &["rev-parse", "HEAD"]);
    assert!(save(&engine, &id).await.expect("저장").is_none());
    let (boot, shared) = engine.app.live_session(&id).unwrap();
    keep_agent_changes(&boot, &shared, &id, None).await;
    assert!(boot.kept_agent_changes().is_empty());
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), head);
}

// ═════════════════════════ 멈추기 ═════════════════════════

#[test]
fn 멈출_때_열린_실행이_있는_내_폴더_세션만_모든_파일을_기억한다() {
    let existing = vec!["app/a.txt".to_owned()];
    assert_eq!(kept_on_stop(true, true, &existing), Some(vec!["..".to_owned(), "app/a.txt".to_owned()]));
    assert_eq!(kept_on_stop(true, false, &existing), None, "열린 실행이 없으면 그대로");
    assert_eq!(kept_on_stop(false, true, &existing), None, "작업 복사본 방식은 기억하지 않는다");
}

// ═════════════════════════ desk 목록의 바뀐 파일 수(#1895) ═════════════════════════

#[tokio::test]
async fn 직접_수정을_체크포인트로_남긴_직후_목록의_바뀐_파일_수는_새로_읽은_0이다() {
    use jangseung_server::engine::agents_pending;
    let _serial = SERIAL.lock().await;
    let world = World::new();
    user_repository(&world);
    let (engine, id) = local_session(&world).await;
    let user = world.project_dir();
    write(&user.join("app/readme.txt"), "사람이 IDE에서 고침\n");
    write(&user.join("app/human.txt"), "사람이 만듦\n");
    let (_, shared) = engine.app.live_session(&id).expect("세션");
    let cache = agents_pending::of(&shared);
    // 기다림 상한은 단위 시험이 본다: 기계가 바빠 읽기가 2초를 넘겨도 흔들리지 않게 넉넉히 둔다
    cache.set_refresh_timeout(std::time::Duration::from_secs(60));
    // 목록이 읽어 2를 기억했다(5초 동안 다시 읽지 않는다)
    let mut seen = None;
    for _ in 0..400 {
        seen = cache.get(&id, &shared);
        if seen == Some(2) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(seen, Some(2), "목록이 바뀐 파일 수를 기억하지 못했다");
    save(&engine, &id).await.expect("저장").expect("체크포인트");
    assert_eq!(cache.get(&id, &shared), Some(0), "직접 수정을 남긴 뒤에도 남기기 전에 기억한 바뀐 파일 수가 남았다");
}
