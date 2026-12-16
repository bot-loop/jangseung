//! `--engine rust`의 세션 만들기 성공 길(`POST /api/sessions`, ⑤d-4c, ADR-263, #1541)을 실제 소켓으로 본다.
//! 좁은 대상(작업 복사본 방식 + 기본 계정 + claude-code, 라우트는 늘 지연 기동)만 만들고, 그 밖은 아무것도 만들기 전에 501이다(`engine_create.rs`).
//! 모든 폴더(홈·세션 저장소·프로젝트·임시 폴더)는 임시 폴더다. 진짜 docker·모델·CLI·Node는 쓰지 않는다: `claude`·`docker`는 PATH 맨 앞의 가짜 스크립트다.
//! Node와 같은 답인지는 기준 사진(`apps/studio/server/baseline/create-success-baseline.test.ts`)이 견주고, 여기는 Rust 쪽 구조(되돌리기, 요청이 끊겨도 끝까지, 종료 정리, 읽기 라우트)를 본다.
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jangseung_server::auth::Env;
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use common::{raw_request, RawResponse};
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";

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
        // 가짜 docker: 부르면 기록을 남기고, `compose config`에는 서비스 하나를 답한다. `docker-config.hook`이 있으면 그 셸 조각을 먼저 실행한다(시험이 만드는 도중에 끼어든다)
        let docker = bin.join("docker");
        common::write_executable(&docker, &format!(
                "#!/bin/sh\necho \"$@\" >> '{0}/docker-calls.log'\ncase \"$*\" in *\" config --format json\"*)\n  [ -f '{0}/docker-config.hook' ] && . '{0}/docker-config.hook'\n  [ -f '{0}/docker-config.fail' ] && {{ echo 'config 실패' >&2; exit 1; }}\n  echo '{{\"name\":\"x\",\"services\":{{\"app\":{{}}}}}}';;\nesac\nexit 0\n",
                root.display()
            ));
        // 가짜 claude: 기록을 남기고 `auth status`에 답한다. `claude-logged-out`: 로그인 안 됨, `claude-sleep`: 그 초만큼 기다림, `claude-huge`: 너무 긴 출력
        let claude = bin.join("claude");
        common::write_executable(&claude, &format!(
                "#!/bin/sh\necho \"$(pwd -P) $@\" >> '{0}/claude-calls.log'\n[ -f '{0}/claude-sleep' ] && sleep \"$(cat '{0}/claude-sleep')\"\nif [ -f '{0}/claude-huge' ]; then head -c 70000 /dev/zero | tr '\\0' 'x'; exit 0; fi\nif [ -f '{0}/claude-logged-out' ]; then echo '{{\"loggedIn\":false}}'; else echo '{{\"loggedIn\":true}}'; fi\nexit 0\n",
                root.display()
            ));
        let world = World { _temp: temp, root, sessions, home, projects, docker };
        world.project(&world.projects.join("demo"), STUDIO_YAML);
        world
    }

    fn project(&self, dir: &Path, studio_yaml: &str) {
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), studio_yaml).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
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

    /// 자식 프로세스가 보는 프로세스 환경. **안전장치**: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다 — 진짜 `~/.claude.json`·`~/.cache/b-studio`를 건드리지 않게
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

    /// 세션 저장소의 항목 이름들
    fn session_dirs(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.sessions).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// 임시 폴더(`TMPDIR`)에 남은 샌드박스 작업 폴더(`b-studio-<6자>`)
    fn sandbox_work_dirs(&self) -> Vec<String> {
        std::fs::read_dir(self.root.join("tmp")).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with("b-studio-")).collect()
    }

    /// 세계 전체의 파일 지문(경로 → 내용): 로컬 토큰·가짜 bin·호출 기록·표시 파일은 뺀다
    fn tree(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            let Ok(read) = std::fs::read_dir(dir) else { return };
            for entry in read {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                if ["local-token", "bin", "docker-calls.log", "claude-calls.log", "claude-logged-out", "claude-huge", "claude-sleep", "docker-config.hook", "docker-config.fail"].contains(&relative.as_str()) {
                    continue;
                }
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
        walk(&self.root, &self.root, &mut out);
        out.sort();
        out
    }
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

async fn start(world: &World, extra_env: &[(&str, &str)]) -> Engine {
    start_with_git(world, extra_env, None).await
}

async fn start_with_git(world: &World, extra_env: &[(&str, &str)], git_bin: Option<&Path>) -> Engine {
    start_full(world, extra_env, git_bin, &[]).await
}

async fn start_full(world: &World, extra_env: &[(&str, &str)], git_bin: Option<&Path>, session_ids: &[&str]) -> Engine {
    start_custom(world, extra_env, git_bin, session_ids, None).await
}

async fn start_custom(world: &World, extra_env: &[(&str, &str)], git_bin: Option<&Path>, session_ids: &[&str], panic_at: Option<&'static str>) -> Engine {
    // 샌드박스 작업 폴더는 `os.tmpdir()`처럼 이 프로세스의 `TMPDIR` 아래에 만든다(시험은 한 번에 하나씩 돈다): 이 시험의 임시 폴더로 돌린다
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env(extra_env);
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let mut app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.docker.to_str().unwrap()).with_process_env(world.process_env());
    if let Some(git_bin) = git_bin {
        app = app.with_git_bin(git_bin.to_str().unwrap());
    }
    if let Some(step) = panic_at {
        app = app.with_step_panic(step);
    }
    let app = Arc::new(app.with_session_ids(session_ids));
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

/// 세션 id의 끝(`<프로젝트>-<id>`의 id)
fn session_id(snapshot: &Value) -> String {
    snapshot["id"].as_str().unwrap().to_owned()
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `claude-trust` 파일을 쓴다: 원본 폴더를 믿은 기록
fn write_trust_file(world: &World, extra: &str) -> PathBuf {
    let file = world.home.join(".claude.json");
    let source = world.projects.join("demo");
    let text = format!("{{\n  \"projects\": {{\n    \"{}\": {{\n      \"hasTrustDialogAccepted\": true{extra}\n    }}\n  }}\n}}\n", source.display());
    std::fs::write(&file, text).unwrap();
    file
}

// ───────────────────────── 성공 ─────────────────────────

#[tokio::test]
async fn 좁은_대상은_201로_답하고_세션_폴더_저장_파일_샌드박스_값을_만든다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let response = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(response.status(), 201, "{}", String::from_utf8_lossy(&response.body));
    let snapshot = json(&response);
    let id = session_id(&snapshot);
    assert!(is_hex(&id, 8), "{id}");
    assert_eq!(snapshot["status"], "idle");
    assert_eq!(snapshot["backend"], "claude-code");
    assert_eq!(snapshot["workspace"], "copy");
    assert_eq!(snapshot["projectId"], "demo");
    assert_eq!(snapshot["owner"], "local");
    assert_eq!(snapshot["running"], false);
    let home = world.sessions.join(format!("demo-{id}"));
    assert_eq!(snapshot["workDir"], home.to_str().unwrap());
    assert!(snapshot.get("stateDir").is_none() && snapshot.get("accountId").is_none());
    assert_eq!(snapshot["services"][0]["state"], "stopped");
    assert_eq!(snapshot["checkpoints"].as_array().unwrap().len(), 1);

    // 작업 복사본과 체크포인트 저장소
    assert_eq!(std::fs::read_to_string(home.join("app/readme.txt")).unwrap(), "데모\n");
    assert!(home.join(".git").is_dir());
    // 저장 파일: 응답의 스냅샷과 같고 샌드박스 id·제공자·미리보기 토큰·git 기억이 있다
    let stored: Value = serde_json::from_slice(&std::fs::read(home.join(".git/b-studio/session.json")).unwrap()).unwrap();
    assert_eq!(stored["version"], 1);
    assert_eq!(stored["snapshot"], snapshot);
    assert_eq!(stored["owner"]["pid"], std::process::id());
    assert_eq!(stored["history"], serde_json::json!([]));
    assert_eq!(stored["demoIndex"], 0);
    assert_eq!(stored["sandbox"]["provider"], "local-docker");
    let sandbox_id = stored["sandbox"]["id"].as_str().unwrap();
    assert!(sandbox_id.starts_with("studio-demo-") && is_hex(&sandbox_id["studio-demo-".len()..], 6), "{sandbox_id}");
    assert_eq!(stored["previewToken"].as_str().unwrap().len(), 32);
    // 원본이 git 저장소가 아니라 복사본에서 `init`한다: 브랜치 이름은 이 기계의 git 설정에 달려 있어 있는지만 본다
    assert!(stored["git"]["branch"].as_str().is_some_and(|branch| !branch.is_empty()));
    assert_eq!(stored["git"]["lastCheckpoint"], snapshot["checkpoints"][0]["sha"]);
    // 샌드박스 값: 작업 폴더에 override 파일만 있고 컨테이너는 켜지 않았다(지연 기동): docker는 `compose config` 읽기 하나뿐이다
    let work_dirs = world.sandbox_work_dirs();
    assert_eq!(work_dirs.len(), 1, "{work_dirs:?}");
    assert!(world.root.join("tmp").join(&work_dirs[0]).join("compose.override.yaml").is_file());
    let calls = world.docker_calls();
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(calls.contains(&format!("--project-name {sandbox_id}")) && calls.contains("config --format json"), "{calls}");
    // 로그인 확인은 한 번, 작업 복사본의 프로젝트 폴더가 아니라 `TMPDIR` 아래에 새로 만든 빈 폴더에서 돌고 끝나면 그 폴더를 지운다(#1845)
    let claude = world.claude_calls();
    assert_eq!(claude.lines().count(), 1, "{claude}");
    let ran_in = claude.trim_end().strip_suffix(" auth status").unwrap_or_else(|| panic!("{claude}"));
    assert!(!ran_in.starts_with(home.to_str().unwrap()), "{claude}");
    let scratch_parent = std::fs::canonicalize(world.root.join("tmp")).unwrap();
    assert!(Path::new(ran_in).parent() == Some(scratch_parent.as_path()) && ran_in.rsplit('/').next().unwrap().starts_with("jangseung-auth-"), "{claude}");
    assert!(!Path::new(ran_in).exists(), "{claude}");
    assert_eq!(engine.app.recover_runs(), 1, "Node처럼 만들기 전에 복구를 한다");
}

#[tokio::test]
async fn 만든_세션은_목록_상세_이벤트에_node와_같은_모양으로_보인다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let created = json(&create(&engine, r#"{"projectId":"demo"}"#).await);
    let id = session_id(&created);

    let detail = send(&engine, "GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!((detail.status(), json(&detail)), (200, created.clone()));

    let list = json(&send(&engine, "GET", "/api/sessions", None).await);
    let rows = list.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!((row["id"].as_str(), row["status"].as_str(), row["workspace"].as_str(), row["backend"].as_str()), (Some(id.as_str()), Some("idle"), Some("copy"), Some("claude-code")));
    assert_eq!(row["checkpoints"], 1);
    assert_eq!(row["projectName"], "demo");
    assert!(row["updatedAt"].as_str().unwrap().ends_with('Z'));
    assert!(row.get("lastRequest").is_none() && row.get("label").is_none());
    // 같은 프로젝트의 최근 세션
    assert_eq!(json(&send(&engine, "GET", "/api/sessions?projectId=demo&limit=1", None).await).as_array().unwrap().len(), 1);
    assert_eq!(json(&send(&engine, "GET", "/api/sessions?projectId=other", None).await).as_array().unwrap().len(), 0);

    // 이벤트: 되감기 열의 첫 조각은 스냅샷이고 끝은 `snapshot_sync`다
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    stream.write_all(format!("GET /api/sessions/{id}/events HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n\r\n", engine.token).as_bytes()).await.unwrap();
    let mut got = Vec::new();
    let mut chunk = [0u8; 8192];
    use tokio::io::AsyncReadExt;
    let text = loop {
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await.unwrap().unwrap();
        got.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&got).into_owned();
        if text.contains("snapshot_sync") {
            break text;
        }
    };
    // 본문은 조각으로 나뉘어 온다: `data: ` 줄만 모은다
    let frames: Vec<Value> = text.lines().filter_map(|line| line.strip_prefix("data: ")).map(|data| serde_json::from_str(data).unwrap()).collect();
    assert_eq!(frames.first().unwrap()["type"], "snapshot");
    assert_eq!(frames.first().unwrap()["snapshot"], created);
    assert_eq!(frames.last().unwrap()["type"], "snapshot_sync");
}

#[tokio::test]
async fn 두_요청을_동시에_받아도_둘_다_만들고_id가_다르다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let (a, b) = tokio::join!(create(&engine, r#"{"projectId":"demo"}"#), create(&engine, r#"{"projectId":"demo"}"#));
    assert_eq!((a.status(), b.status()), (201, 201));
    assert_ne!(session_id(&json(&a)), session_id(&json(&b)));
    assert_eq!(world.session_dirs().len(), 2);
    assert_eq!(json(&send(&engine, "GET", "/api/sessions", None).await).as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn 기억한_모델과_노력_단계를_이어받고_요청의_모델이_앞선다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    std::fs::write(world.root.join("model-defaults.json"), r#"{"demo:claude-code":"remembered-model","demo:claude-code:effort":"high"}"#).unwrap();
    let engine = start(&world, &[]).await;
    let first = json(&create(&engine, r#"{"projectId":"demo"}"#).await);
    assert_eq!((first["modelId"].as_str(), first["effort"].as_str()), (Some("remembered-model"), Some("high")));
    let second = json(&create(&engine, r#"{"projectId":"demo","model":"asked-model"}"#).await);
    assert_eq!((second["modelId"].as_str(), second["effort"].as_str()), (Some("asked-model"), Some("high")));
}

// ───────────────────────── 폴더 신뢰 ─────────────────────────

#[tokio::test]
async fn 원본을_믿은_기록이_있으면_세션_폴더를_적고_없으면_설정_파일을_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    // 설정 파일이 없다: 아무것도 만들지 않는다
    let created = json(&create(&engine, r#"{"projectId":"demo"}"#).await);
    assert!(!world.home.join(".claude.json").exists());
    let first = session_id(&created);

    // 원본을 믿은 기록이 있다: 세션 폴더(작업 폴더와 프로젝트 폴더가 같다)가 적힌다
    let file = write_trust_file(&world, "");
    let before = std::fs::read_to_string(&file).unwrap();
    let created = json(&create(&engine, r#"{"projectId":"demo"}"#).await);
    let id = session_id(&created);
    let home = world.sessions.join(format!("demo-{id}"));
    let after = std::fs::read_to_string(&file).unwrap();
    assert_ne!(before, after);
    let parsed: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(parsed["projects"][home.to_str().unwrap()]["hasTrustDialogAccepted"], true);
    assert_eq!(parsed["projects"][world.projects.join("demo").to_str().unwrap()]["hasTrustDialogAccepted"], true);
    // 앞 세션(설정 파일이 없던 때 만든 것)은 적히지 않았다
    assert!(parsed["projects"].get(world.sessions.join(format!("demo-{first}")).to_str().unwrap()).is_none());
    // 저장 파일의 history에는 알림이 없다(적었다)
    let stored: Value = serde_json::from_slice(&std::fs::read(home.join(".git/b-studio/session.json")).unwrap()).unwrap();
    assert_eq!(stored["history"], serde_json::json!([]));
}

// ───────────────────────── 만들기 전에 닫는 입력 ─────────────────────────

#[tokio::test]
async fn 이_엔진이_읽지_않는_값이_필요한_프로젝트와_설정은_아무것도_만들기_전에_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 시크릿·평가 자산을 선언한 프로젝트
    world.project(&world.projects.join("with-secret"), &format!("{STUDIO_YAML}secrets:\n  API_TOKEN:\n    services: [app]\n"));
    world.project(&world.projects.join("with-assets"), &format!("{STUDIO_YAML}").replace("workflow:\n", "workflow:\n  evaluationAssets: [app/readme.txt]\n"));
    let engine = start(&world, &[]).await;
    let before = world.tree();
    for project in ["with-secret", "with-assets"] {
        let r = create(&engine, &format!(r#"{{"projectId":"{project}"}}"#)).await;
        assert_eq!(r.status(), 501, "{project}: {}", String::from_utf8_lossy(&r.body));
        assert_eq!(world.tree(), before, "{project}: 디스크가 바뀌었다");
    }
    // 미리보기 관문을 켜는 설정, 틀린 토큰 한도(이 엔진이 읽지 않는 2^53 초과)
    for (name, extra) in [("미리보기", ("JANGSEUNG_PREVIEW_DOMAIN", "preview.example.com")), ("토큰 한도가 2^53보다 큼", ("JANGSEUNG_SESSION_TOKEN_LIMIT", "99999999999999999999"))] {
        let engine = start(&world, &[extra]).await;
        let r = create(&engine, r#"{"projectId":"demo"}"#).await;
        assert_eq!(r.status(), 501, "{name}: {}", String::from_utf8_lossy(&r.body));
        assert_eq!(world.tree(), before, "{name}: 디스크가 바뀌었다");
    }
    // 저장된 서비스 선택이 있어 Node가 파일을 다시 쓰는 갈래
    let state = world.root.join("state/demo");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("services.json"), r#"{"selected":["app"],"known":[]}"#).unwrap();
    let before = world.tree();
    let engine = start(&world, &[("JANGSEUNG_PROJECTS_STATE_DIR", world.root.join("state").to_str().unwrap())]).await;
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 501, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(world.tree(), before, "서비스 선택: 디스크가 바뀌었다");
    assert_eq!(world.docker_calls(), "");
    assert_eq!(world.claude_calls(), "");
    assert!(world.sandbox_work_dirs().is_empty());
}

/// 계약(contract) 선언이 있는 managed 서비스는 만들 때 거절한다(사용자 결정 F1, #1300): 계약 기준을 잡는 길(`captureBaselines`)이 이 엔진에 없다.
/// 상태 코드·글은 시크릿·평가 자산 선언을 거절할 때와 같고(501), 아무것도 만들기 전이다
#[tokio::test]
async fn 계약을_선언한_서비스가_있는_프로젝트는_아무것도_만들기_전에_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let with_contract = format!("{STUDIO_YAML}    contract: {{ extract: /openapi.json }}\n");
    let with_checks = format!("{STUDIO_YAML}    contract:\n      extract: /openapi.json\n      propertyChecks: {{ enabled: true }}\n");
    world.project(&world.projects.join("with-contract"), &with_contract);
    world.project(&world.projects.join("with-checks"), &with_checks);
    let engine = start(&world, &[]).await;
    let before = world.tree();
    for project in ["with-contract", "with-checks"] {
        let r = create(&engine, &format!(r#"{{"projectId":"{project}"}}"#)).await;
        assert_eq!(r.status(), 501, "{project}: {}", String::from_utf8_lossy(&r.body));
        assert!(error_of(&r).contains("확신하지 못해 아무것도 만들지 않았습니다"), "{project}: {}", error_of(&r));
        assert_eq!(world.tree(), before, "{project}: 디스크가 바뀌었다");
    }
    assert_eq!(world.docker_calls(), "");
    assert!(world.sandbox_work_dirs().is_empty());
    // 선언이 없는 프로젝트는 그대로 만든다(거절이 모든 프로젝트로 퍼지지 않았다)
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 201, "{}", String::from_utf8_lossy(&r.body));
}

// ───────────────────────── 만들다 실패하면 되돌린다 ─────────────────────────

/// 만든 것이 하나도 남지 않았는가: 세션 저장소·임시 폴더(샌드박스 작업 폴더)·표
async fn assert_nothing_left(world: &World, engine: &Engine, what: &str) {
    assert!(world.session_dirs().is_empty(), "{what}: 세션 폴더가 남았다 {:?}", world.session_dirs());
    assert!(world.sandbox_work_dirs().is_empty(), "{what}: 샌드박스 작업 폴더가 남았다 {:?}", world.sandbox_work_dirs());
    assert_eq!(json(&send(engine, "GET", "/api/sessions", None).await), serde_json::json!([]), "{what}: 표에 세션이 남았다");
}

#[tokio::test]
async fn 로그인이_안_됐으면_409이고_만든_세션_폴더를_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.flag("claude-logged-out", "");
    let engine = start(&world, &[]).await;
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 409, "{}", String::from_utf8_lossy(&r.body));
    assert!(error_of(&r).starts_with("로컬 Claude Code를 쓸 수 없습니다: "), "{}", error_of(&r));
    assert_nothing_left(&world, &engine, "로그인 안 됨").await;
    // 샌드박스를 만들기 전에 닫혔다: docker를 부르지 않았다
    assert_eq!(world.docker_calls(), "");
}

#[tokio::test]
async fn 만든_뒤_모름이_나오면_만든_것을_되돌리고_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 로그인 확인 출력이 너무 길다: 작업 복사본까지 만든 뒤에 나오는 "모름"
    world.flag("claude-huge", "");
    let engine = start(&world, &[]).await;
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 501, "{}", String::from_utf8_lossy(&r.body));
    assert!(error_of(&r).contains("만든 것은 모두 되돌렸습니다"), "{}", error_of(&r));
    assert_nothing_left(&world, &engine, "로그인 확인이 모름").await;
    assert_eq!(world.docker_calls(), "");
}

#[tokio::test]
async fn compose_설정을_못_읽으면_500이고_샌드박스_작업_폴더와_세션_폴더를_지운다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.flag("docker-config.fail", "");
    let engine = start(&world, &[]).await;
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 500, "{}", String::from_utf8_lossy(&r.body));
    assert!(error_of(&r).starts_with("compose 설정을 읽지 못해 서비스 컨테이너의 .git 보호를 정할 수 없습니다"), "{}", error_of(&r));
    assert_nothing_left(&world, &engine, "compose config 실패").await;
}

#[tokio::test]
async fn 틀린_샌드박스_제공자_설정은_복사본을_만든_뒤_500이고_되돌린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[("JANGSEUNG_SANDBOX_PROVIDER", "k8s")]).await;
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 500, "{}", String::from_utf8_lossy(&r.body));
    assert!(error_of(&r).contains("JANGSEUNG_SANDBOX_PROVIDER는 docker여야 합니다"), "{}", error_of(&r));
    assert_nothing_left(&world, &engine, "제공자 설정").await;
    assert_eq!(world.docker_calls(), "");
}

#[tokio::test]
async fn 폴더_신뢰를_모르면_샌드박스까지_만든_뒤_되돌리고_설정_파일을_그대로_둔다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 원본을 믿은 기록이 있으나 UTF-8이 아닌 바이트가 있어 Node와 같은 글자로 다시 쓴다고 확신할 수 없다
    let file = write_trust_file(&world, "");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.truncate(bytes.len() - 2);
    bytes.extend_from_slice(b",\n  \"note\": \"\xff\xfe\"\n}\n");
    std::fs::write(&file, &bytes).unwrap();
    let engine = start(&world, &[]).await;
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 501, "{}", String::from_utf8_lossy(&r.body));
    assert!(error_of(&r).contains("만든 것은 모두 되돌렸습니다"), "{}", error_of(&r));
    assert_nothing_left(&world, &engine, "폴더 신뢰 모름").await;
    assert_eq!(std::fs::read(&file).unwrap(), bytes, "설정 파일이 바뀌었다");
    // 샌드박스 값까지 만들었다가 되돌렸다: `compose config`(읽기)와 `compose down`(되돌리기)
    let calls = world.docker_calls();
    assert!(calls.contains("config --format json") && calls.contains(" down "), "{calls}");
}

#[tokio::test]
async fn 마지막_저장에서_실패하면_적은_폴더_신뢰도_거두고_모든_것을_되돌린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let file = write_trust_file(&world, "");
    let before = std::fs::read(&file).unwrap();
    // 샌드박스를 만든 뒤 git을 부를 때(`remember_git`) 저장 폴더 자리를 파일로 바꿔 마지막 저장을 실패시킨다
    let git = world.root.join("bin/git-wrapper");
    common::write_executable(&git, &format!(
            "#!/bin/sh\nif ls '{tmp}'/b-studio-*/compose.override.yaml >/dev/null 2>&1; then for d in '{sessions}'/demo-*; do if [ -d \"$d/.git/b-studio\" ]; then rm -rf \"$d/.git/b-studio\"; echo x > \"$d/.git/b-studio\"; fi; done; fi\nexec /usr/bin/git \"$@\"\n",
            tmp = world.root.join("tmp").display(),
            sessions = world.sessions.display()
        ));
    let engine = start_with_git(&world, &[], Some(&git)).await;
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 501, "{}", String::from_utf8_lossy(&r.body));
    assert_nothing_left(&world, &engine, "저장 실패").await;
    assert_eq!(std::fs::read(&file).unwrap(), before, "적은 폴더 신뢰를 거두지 못했다");
    assert!(world.docker_calls().contains(" down "), "{}", world.docker_calls());
}

#[tokio::test]
async fn 세션_id가_겹치면_500이고_먼저_만든_세션과_폴더는_그대로이며_아무것도_늘지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start_full(&world, &[], None, &["abcdef12", "abcdef12", "abcdef34"]).await;
    let first = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!((first.status(), session_id(&json(&first))), (201, "abcdef12".to_owned()));
    let before = world.tree();
    let calls = (world.docker_calls(), world.claude_calls());
    // 같은 id: Node처럼 아무것도 만들기 전에 500(`세션 id가 이미 쓰이고 있어 만들지 않았습니다`)이다
    let second = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(second.status(), 500, "{}", String::from_utf8_lossy(&second.body));
    assert_eq!(error_of(&second), "세션 id가 이미 쓰이고 있어 만들지 않았습니다: abcdef12");
    assert_eq!(world.tree(), before, "먼저 만든 세션의 폴더가 바뀌었다");
    assert_eq!((world.docker_calls(), world.claude_calls()), calls, "겹친 요청이 docker나 claude를 불렀다");
    assert_eq!(json(&send(&engine, "GET", "/api/sessions", None).await).as_array().unwrap().len(), 1);
    assert_eq!(send(&engine, "GET", "/api/sessions/abcdef12", None).await.status(), 200);
    // 다음 id는 정상으로 만든다
    assert_eq!(create(&engine, r#"{"projectId":"demo"}"#).await.status(), 201);
}

// ───────────────────────── 요청이 끊겨도 끝까지 ─────────────────────────

async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("기다리다 시간이 지났습니다: {what}");
}

/// 요청을 보낸다. 연결은 돌려주고, 끊는 것(`drop`)은 부르는 쪽이 정한다
async fn create_without_waiting(engine: &Engine, body: &str) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    let head = format!("POST /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", engine.token, body.len());
    stream.write_all(head.as_bytes()).await.unwrap();
    stream
}

#[tokio::test]
async fn 요청이_끊겨도_만들기는_끝까지_돌아_완성한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.flag("claude-sleep", "1");
    let engine = start(&world, &[]).await;
    let stream = create_without_waiting(&engine, r#"{"projectId":"demo"}"#).await;
    // 만들기가 시작되어(로그인 확인을 부름) 로그인 확인이 도는 동안(1초) 연결을 끊는다
    wait_until("로그인 확인을 부름", || world.claude_calls().lines().count() == 1).await;
    drop(stream);
    // 끊긴 뒤에도 로그인 확인과 나머지 단계가 끝나 세션이 표에 오른다
    wait_until("세션이 만들어짐", || world.session_dirs().len() == 1 && world.sessions.join(world.session_dirs()[0].as_str()).join(".git/b-studio/session.json").is_file()).await;
    let list = json(&send(&engine, "GET", "/api/sessions", None).await);
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["status"], "idle");
    assert_eq!(world.sandbox_work_dirs().len(), 1);
}

#[tokio::test]
async fn 요청이_끊겨도_실패하면_반쯤_만든_것이_남지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    world.flag("claude-sleep", "1");
    world.flag("claude-logged-out", "");
    let engine = start(&world, &[]).await;
    let stream = create_without_waiting(&engine, r#"{"projectId":"demo"}"#).await;
    // 로그인 확인이 도는 동안(세션 폴더는 이미 만들어졌다) 끊고, 되돌림이 끝나기를 기다린다: 폴더가 생겼다가 사라진다
    wait_until("로그인 확인을 부름", || world.claude_calls().lines().count() == 1).await;
    assert_eq!(world.session_dirs().len(), 1, "끊기 전에 세션 폴더가 만들어져 있어야 이 시험이 뜻이 있다");
    drop(stream);
    tokio::time::sleep(Duration::from_millis(1800)).await;
    assert_nothing_left(&world, &engine, "끊긴 요청의 실패").await;
}

// ───────────────────────── 살아 있는 세션을 바꾸는 요청 ─────────────────────────
// 이 프로세스가 만든 세션의 이름 바꾸기·멈추기·지우기는 `engine_stop.rs`가 본다(ADR-266: 전에는 501이었다).

// ───────────────────────── 종료 정리 ─────────────────────────

async fn wait_docker_calls(world: &World, count: usize) -> Vec<String> {
    wait_until("종료 때 띄운 docker 호출", || world.docker_calls().lines().count() >= count).await;
    // 더 오는 호출이 없는지 조금 기다린다
    tokio::time::sleep(Duration::from_millis(400)).await;
    let mut lines: Vec<String> = world.docker_calls().lines().map(str::to_owned).collect();
    lines.sort();
    lines
}

#[tokio::test]
async fn 종료_신호에는_켜지_않은_세션에도_compose_down과_터미널_컨테이너_지우기를_부른다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    let snapshot = json(&create(&engine, r#"{"projectId":"demo"}"#).await);
    let id = session_id(&snapshot);
    let stored: Value = serde_json::from_slice(&std::fs::read(world.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))).unwrap()).unwrap();
    let sandbox = stored["sandbox"]["id"].as_str().unwrap().to_owned();
    let created_calls = world.docker_calls().lines().count();
    let saved = std::fs::read(world.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))).unwrap();

    engine.app.shutdown();
    let lines = wait_docker_calls(&world, created_calls + 2).await;
    let shutdown_lines: Vec<&String> = lines.iter().filter(|line| !line.contains("config --format json")).collect();
    assert_eq!(shutdown_lines.len(), 2, "{lines:?}");
    assert!(shutdown_lines.iter().any(|line| **line == format!("compose --project-name {sandbox} down --volumes --remove-orphans --rmi local")), "{lines:?}");
    assert!(shutdown_lines.iter().any(|line| **line == format!("rm --force {sandbox}-agent")), "{lines:?}");
    // 두 번째 신호는 아무것도 하지 않는다
    engine.app.shutdown();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(world.docker_calls().lines().count(), created_calls + 2);
    // 저장 파일은 그대로다
    assert_eq!(std::fs::read(world.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))).unwrap(), saved);
}

#[tokio::test]
async fn 세션_터미널을_열_수_없는_서버는_터미널_컨테이너를_지우지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 컨테이너 방식은 실험 기능이 꺼져 있으면 터미널을 열 수 없다
    let engine = start(&world, &[("JANGSEUNG_TERMINAL", "container")]).await;
    let snapshot = json(&create(&engine, r#"{"projectId":"demo"}"#).await);
    assert_eq!(snapshot["terminal"], false);
    let created_calls = world.docker_calls().lines().count();
    engine.app.shutdown();
    let lines = wait_docker_calls(&world, created_calls + 1).await;
    let shutdown_lines: Vec<&String> = lines.iter().filter(|line| !line.contains("config --format json")).collect();
    assert_eq!(shutdown_lines.len(), 1, "{lines:?}");
    assert!(shutdown_lines[0].contains(" down "), "{lines:?}");
}

#[tokio::test]
async fn 만들지_않은_서버의_종료는_아무것도_부르지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world, &[]).await;
    // 읽기만 했다(복구가 돌았다)
    assert_eq!(send(&engine, "GET", "/api/sessions", None).await.status(), 200);
    engine.app.shutdown();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(world.docker_calls(), "");
}

// ── 독립 보안 검토의 지적(트러블슈팅 394) ───────────────────────────

/// 단계가 패닉해도 만든 것을 되돌린다: 폴더 신뢰까지 적은 뒤(`remember_git`)에 패닉시킨다
#[tokio::test]
async fn 단계가_패닉해도_적은_폴더_신뢰를_거두고_만든_것을_모두_되돌린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let file = write_trust_file(&world, "");
    let before = std::fs::read(&file).unwrap();
    let engine = start_custom(&world, &[], None, &[], Some("remember_git")).await;
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 501, "{}", String::from_utf8_lossy(&r.body));
    assert!(error_of(&r).contains("만든 것은 모두 되돌렸습니다"), "{}", error_of(&r));
    assert_nothing_left(&world, &engine, "단계 패닉").await;
    assert_eq!(std::fs::read(&file).unwrap(), before, "적은 폴더 신뢰를 거두지 못했다");
    assert!(world.docker_calls().contains(" down "), "{}", world.docker_calls());
    // 서버는 살아 있고 다음 만들기는 된다(잠금이 망가지지 않았다)
    let engine2 = start(&world, &[]).await;
    assert_eq!(create(&engine2, r#"{"projectId":"demo"}"#).await.status(), 201);
}

/// 되돌리는 단계가 패닉해도 나머지 되돌리기는 계속한다
#[tokio::test]
async fn 되돌리기가_패닉해도_나머지를_되돌린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 폴더 신뢰를 모르는 설정 파일: 등록 단계가 스스로 실패해 `unregister_session`(패닉) → `destroy_sandbox` → 세션 폴더 순서로 되돌린다
    let file = write_trust_file(&world, "");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.truncate(bytes.len() - 2);
    bytes.extend_from_slice(b",\n  \"note\": \"\xff\xfe\"\n}\n");
    std::fs::write(&file, &bytes).unwrap();
    let engine = start_custom(&world, &[], None, &[], Some("unregister_session")).await;
    let r = create(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(r.status(), 501, "{}", String::from_utf8_lossy(&r.body));
    assert!(error_of(&r).contains("모두 되돌리지는 못했습니다"), "{}", error_of(&r));
    assert!(world.docker_calls().contains(" down "), "{}", world.docker_calls());
    assert!(world.session_dirs().is_empty(), "{:?}", world.session_dirs());
    assert!(world.sandbox_work_dirs().is_empty(), "{:?}", world.sandbox_work_dirs());
}
