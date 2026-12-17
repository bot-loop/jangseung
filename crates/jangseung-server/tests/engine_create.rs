//! `--engine rust`의 세션 만들기 앞부분(`POST /api/sessions`, ADR-258, #1525)을 실제 소켓으로 본다.
//! 세션 저장 폴더·홈·프로젝트 폴더·등록부는 모두 임시 폴더다(`HOME`도 임시 폴더). 진짜 docker·모델·CLI·Node는 쓰지 않는다(docker는 부르면 기록을 남기는 가짜 스크립트).
//! 사진(Node와 같은 답)은 `apps/studio/server/baseline/create-baseline.test.ts`가 맡고, 여기는 Node와 견줄 수 없는 것(성공 길의 501과 디스크·docker 불변, 큰 본문, 설정이 틀린 서버, 판정 순서의 짝)과 Rust 쪽 구조를 본다.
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
    /// 프로젝트 `demo`가 든 세계. docker는 부르면 `docker-calls.log`에 남기는 가짜다
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin, &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docker = bin.join("docker");
        // 부르면 기록을 남기고, `compose config`에는 마운트 없는 서비스 하나를 답하는 가짜(진짜 docker는 부르지 않는다)
        common::write_executable(&docker, &format!("#!/bin/sh\necho \"$@\" >> '{}/docker-calls.log'\ncase \"$*\" in *\" config --format json\"*) echo '{{\"name\":\"x\",\"services\":{{\"app\":{{}}}}}}';; esac\nexit 0\n", root.display()),);
        // 가짜 `claude`: 부르면 기록을 남기고 `auth status`에 로그인 여부를 답한다(`claude-logged-out` 파일이 있으면 로그인 안 됨). 진짜 claude는 부르지 않는다
        let claude = bin.join("claude");
        common::write_executable(&claude, &format!(
                "#!/bin/sh\necho \"$(pwd -P) $@\" >> '{0}/claude-calls.log'\nif [ -f '{0}/claude-logged-out' ]; then echo '{{\"loggedIn\":false}}'; else echo '{{\"loggedIn\":true}}'; fi\nexit 0\n",
                root.display()
            ));
        let world = World { _temp: temp, root, sessions, home, projects, docker };
        world.project(&world.projects.join("demo"));
        world
    }

    /// 프로젝트 폴더 하나를 쓴다
    fn project(&self, dir: &Path) {
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
    }

    fn registry(&self) -> PathBuf {
        self.root.join("registry.json")
    }

    fn env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("HOME".to_owned(), self.home.to_string_lossy().into_owned()),
            ("JANGSEUNG_AGENT_GATEWAY_DIR".to_owned(), self.root.join("gateway").to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned()),
            ("JANGSEUNG_LOCAL_TOKEN_FILE".to_owned(), self.root.join("local-token/token").to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECTS_DIR".to_owned(), self.projects.to_string_lossy().into_owned()),
            ("JANGSEUNG_PROJECT_REGISTRY".to_owned(), self.registry().to_string_lossy().into_owned()),
            ("JANGSEUNG_MODE".to_owned(), "claude-code".to_owned()),
        ];
        for (key, value) in extra {
            pairs.retain(|(existing, _)| existing != key);
            pairs.push(((*key).to_owned(), (*value).to_owned()));
        }
        pairs
    }

    /// 세계 전체의 파일 지문(경로 → 내용). 서버가 시작할 때 만드는 로컬 토큰·가짜 docker 스크립트 자신은 뺀다
    fn tree(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            let Ok(read) = std::fs::read_dir(dir) else { return };
            for entry in read {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                if relative == "local-token" || relative == "bin" {
                    continue;
                }
                let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
                if kind.is_symlink() {
                    out.push((relative, format!("link:{}", std::fs::read_link(&path).unwrap().display()).into_bytes()));
                } else if kind.is_dir() {
                    // 빈 폴더도 지문에 든다(폴더를 만들었는지 본다)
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

    /// 자식 프로세스(claude·docker)가 보는 프로세스 환경. `PATH`는 가짜 bin이 맨 앞이라 진짜 `claude`·docker에 닿지 않는다.
    /// 안전장치: 설정 위치(홈·세션 저장소·프로젝트 폴더·임시 폴더)가 이 시험의 임시 폴더 안이 아니면 멈춘다(진짜 `~/.claude.json`·`~/.cache/b-studio`를 건드리지 않게)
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

    /// 가짜 claude가 불린 기록
    fn claude_calls(&self) -> String {
        std::fs::read_to_string(self.root.join("claude-calls.log")).unwrap_or_default()
    }

    /// 가짜 docker가 불린 기록(없으면 한 번도 안 불렸다)
    fn docker_calls(&self) -> String {
        std::fs::read_to_string(self.root.join("docker-calls.log")).unwrap_or_default()
    }
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

async fn start_with(world: &World, extra_env: &[(&str, &str)], gate: Option<AuthGate>) -> Engine {
    start_env(world, world.env(extra_env), gate).await
}

async fn start_env(world: &World, pairs: Vec<(String, String)>, gate: Option<AuthGate>) -> Engine {
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let app = Arc::new(EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.docker.to_str().unwrap()).with_process_env(world.process_env()));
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

/// 날것의 `POST /api/sessions`. `headers`는 기본 머리(Host·Cookie)에 더한다. Host를 주면 기본 Host를 바꾼다
async fn post_raw(engine: &Engine, headers: &[(&str, &str)], body: Option<&str>) -> RawResponse {
    let host = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("host")).map_or("localhost:3000", |(_, value)| *value);
    let mut head = format!("POST /api/sessions HTTP/1.1\r\nHost: {host}\r\nCookie: b_studio_local={}\r\nConnection: close\r\n", engine.token);
    for (name, value) in headers.iter().filter(|(name, _)| !name.eq_ignore_ascii_case("host")) {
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

async fn post(engine: &Engine, body: &str) -> RawResponse {
    post_raw(engine, &[], Some(body)).await
}

fn json(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}

fn error_of(response: &RawResponse) -> String {
    json(response)["error"].as_str().unwrap_or_default().to_owned()
}

/// (상태, 글)
fn answer(response: &RawResponse) -> (u16, String) {
    (response.status(), error_of(response))
}

const NOT_FOUND_PROJECT: &str = "프로젝트를 찾을 수 없습니다";

/// 프로젝트를 찾았는지 가르는 요청: 직접 고름 + 허용하지 않는 백엔드(찾았으면 400, 못 찾았으면 404)
async fn probe(engine: &Engine, project_id: &str) -> u16 {
    let body = serde_json::json!({ "projectId": project_id, "route": "direct", "backend": "gemini", "request": "확인", "terminal": true }).to_string();
    let response = post(engine, &body).await;
    let status = response.status();
    assert!(status == 400 || status == 404 || status == 501, "{status} {}", String::from_utf8_lossy(&response.body));
    status
}

// ───────────────────────── 좁은 대상이 아닌 요청: 아무것도 만들기 전에 501 ─────────────────────────
// 좁은 대상(작업 복사본 방식·계정을 고르지 않음·claude-code)의 성공 길은 `engine_create_run.rs`가 본다(ADR-263)

#[tokio::test]
async fn 좁은_대상이_아닌_요청은_501이고_디스크와_docker와_claude에_아무것도_없다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    std::fs::write(world.registry(), "{}").unwrap();
    let engine = start_with(&world, &[("JANGSEUNG_BACKENDS", "codex,commandcode,opencode"), ("JANGSEUNG_EXPERIMENTAL", "1")], None).await;
    let before = world.tree();
    let cases: [(&str, &str, &str); 9] = [
        // 내 폴더 방식의 일반 만들기는 옮겼다(ADR-351, `engine_create_local.rs`). 계정을 고른 내 폴더 방식은 여전히 좁은 대상이 아니다
        ("내 폴더 방식 + 기본 계정 고름(인증을 끈 개인 PC)", r#"{"projectId":"demo","workspace":"local","accountId":"claude-code"}"#, "세션을 만드는 단계"),
        ("백엔드·모델 지정(claude-code가 아닌 AI)", r#"{"projectId":"demo","backend":"codex","model":"gpt","workspace":"copy"}"#, "세션을 만드는 단계"),
        ("기본 계정을 고르면 좁은 대상이 아니다", r#"{"projectId":"demo","accountId":"claude-code"}"#, "세션을 만드는 단계"),
        ("Command Code는 모델 목록을 읽어야 해서(CLI 실행) 판정하지 않는다", r#"{"projectId":"no-such","backend":"commandcode"}"#, "모델 목록"),
        ("OpenCode도 같다", r#"{"projectId":"no-such","backend":"opencode"}"#, "모델 목록"),
        ("직접 고름: 터미널을 열 node가 없으면 만들기 전에 501(성공 길은 engine_create_first_request.rs)", r#"{"projectId":"demo","route":"direct","backend":"claude-code","request":"x","terminal":true}"#, "node를 찾지 못했습니다"),
        ("규칙: 터미널을 열 node가 없으면 로그인 확인 전에 501(성공 길은 engine_create_rules.rs)", r#"{"projectId":"demo","route":"rules","request":"x","terminal":true,"intent":"ask","allowCheckChanges":true}"#, "node를 찾지 못했습니다"),
        ("직접 고름 + codex(허용 목록 안)", r#"{"projectId":"demo","route":"direct","backend":"codex","model":"gpt","request":"x","terminal":true,"workspace":"local"}"#, "claude-code만"),
        ("codex 백엔드의 복사 방식", r#"{"projectId":"demo","backend":"codex"}"#, "세션을 만드는 단계"),
    ];
    for (name, body, marker) in cases {
        let response = post(&engine, body).await;
        let (status, message) = answer(&response);
        assert_eq!(status, 501, "{name}: {message}");
        assert!(message.contains(marker), "{name}: {message}");
        assert!(!message.contains(world.root.to_str().unwrap()), "{name}: 응답에 서버 경로가 있다: {message}");
        assert_eq!(world.tree(), before, "{name}: 디스크가 바뀌었다");
        assert_eq!(world.docker_calls(), "", "{name}: docker를 불렀다");
        assert_eq!(world.claude_calls(), "", "{name}: claude를 불렀다");
        assert!(std::fs::read_dir(&world.sessions).unwrap().next().is_none(), "{name}: 세션 폴더에 무언가 생겼다");
    }
    // 만들지 않는 요청은 복구도 하지 않는다(터미널 요청 포함): 복구는 치우기(docker)를 일으킬 수 있다
    assert_eq!(engine.app.recover_runs(), 0);
}

#[tokio::test]
async fn 만들지_않는_요청은_터미널_요청도_복구를_하지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world).await;
    for _ in 0..3 {
        assert_eq!(post(&engine, r#"{"projectId":"demo","workspace":"local","accountId":"claude-code"}"#).await.status(), 501);
        assert_eq!(post(&engine, r#"{"projectId":"no-such"}"#).await.status(), 404);
        assert_eq!(post(&engine, r#"{"projectId":"demo","terminal":true}"#).await.status(), 400);
        assert_eq!(post(&engine, r#"{"projectId":"demo","route":"direct","backend":"claude-code","request":"x","terminal":true}"#).await.status(), 501);
    }
    assert_eq!(engine.app.recover_runs(), 0, "복구는 치우기(docker)를 일으킬 수 있어 만들지 않는 요청은 하지 않는다");
}

// ───────────────────────── 거절 갈래 전부 ─────────────────────────

#[tokio::test]
async fn 거절_갈래는_node와_같은_상태와_글로_답한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start_with(&world, &[("JANGSEUNG_BACKENDS", "codex")], None).await;
    let before = world.tree();
    let routed = |extra: &str| format!(r#"{{"projectId":"demo","route":"direct","backend":"claude-code","request":"x","terminal":true{extra}}}"#);
    let table: Vec<(String, u16, &str)> = vec![
        // 본문
        (String::new(), 400, "projectId가 필요합니다"),
        ("{".into(), 400, "projectId가 필요합니다"),
        ("[]".into(), 400, "projectId가 필요합니다"),
        ("5".into(), 400, "projectId가 필요합니다"),
        ("\"demo\"".into(), 400, "projectId가 필요합니다"),
        (r#"{"projectId":5}"#.into(), 400, "projectId가 필요합니다"),
        (r#"{"projectId":null}"#.into(), 400, "projectId가 필요합니다"),
        (r#"{"projectId":"demo","accountId":5}"#.into(), 400, "accountId는 문자열이어야 합니다"),
        (r#"{"projectId":"demo","accountId":null}"#.into(), 400, "accountId는 문자열이어야 합니다"),
        (r#"{"projectId":"demo","workspace":"remote"}"#.into(), 400, "workspace는 copy나 local이어야 합니다"),
        (r#"{"projectId":"demo","workspace":false}"#.into(), 400, "workspace는 copy나 local이어야 합니다"),
        // route 없이
        (r#"{"projectId":"demo","terminal":false}"#.into(), 400, "terminal은 route(rules·direct)와 함께만 받습니다"),
        (r#"{"projectId":"demo","terminal":null}"#.into(), 400, "terminal은 route(rules·direct)와 함께만 받습니다"),
        (r#"{"projectId":"demo","model":5}"#.into(), 400, "model은 문자열이어야 합니다"),
        (r#"{"projectId":"demo","model":null,"modelId":null}"#.into(), 400, "model은 문자열이어야 합니다"),
        (r#"{"projectId":"demo","backend":5}"#.into(), 400, "backend는 문자열이어야 합니다"),
        (r#"{"projectId":"demo","backend":"gemini"}"#.into(), 400, "이 서버에서 쓸 수 없는 백엔드입니다: gemini (쓸 수 있는 백엔드: claude-code, codex)"),
        (r#"{"projectId":"no-such","backend":""}"#.into(), 404, NOT_FOUND_PROJECT),
        (r#"{"projectId":"demo","accountId":"nope"}"#.into(), 400, "계정이 목록에 없습니다: nope"),
        (r#"{"projectId":"demo","accountId":"codex"}"#.into(), 400, "기본 계정은 codex의 계정입니다(고른 AI: claude-code)"),
        (r#"{"projectId":"no-such"}"#.into(), 404, NOT_FOUND_PROJECT),
        // route
        (r#"{"projectId":"demo","route":"x"}"#.into(), 400, "route는 rules나 direct여야 합니다"),
        (r#"{"projectId":"demo","route":null}"#.into(), 400, "route는 rules나 direct여야 합니다"),
        (r#"{"projectId":"demo","route":"rules","backend":"codex"}"#.into(), 400, "규칙으로 고를 때는 backend·model·accountId를 함께 보내지 않습니다"),
        (r#"{"projectId":"demo","route":"rules","accountId":"codex"}"#.into(), 400, "규칙으로 고를 때는 backend·model·accountId를 함께 보내지 않습니다"),
        (r#"{"projectId":"demo","route":"direct"}"#.into(), 400, "직접 고를 때는 backend가 필요합니다"),
        (r#"{"projectId":"demo","route":"direct","backend":"codex","modelId":"x"}"#.into(), 400, "직접 고를 때는 modelId 대신 model을 씁니다"),
        (r#"{"projectId":"demo","route":"direct","backend":"codex","model":1}"#.into(), 400, "model은 문자열이어야 합니다"),
        (r#"{"projectId":"demo","route":"direct","backend":"codex","request":" "}"#.into(), 400, "규칙이나 직접 고름으로 보낼 때는 request(첫 요청)가 필요합니다"),
        (r#"{"projectId":"demo","route":"direct","backend":"codex","request":"x","intent":"plan"}"#.into(), 400, "intent는 build나 ask여야 합니다"),
        (r#"{"projectId":"demo","route":"direct","backend":"codex","request":"x","terminal":false}"#.into(), 400, "terminal은 true만 받습니다"),
        (r#"{"projectId":"demo","route":"direct","backend":"codex","request":"x","terminal":true,"allowCheckChanges":"y"}"#.into(), 400, "allowCheckChanges는 true나 false여야 합니다"),
        (r#"{"projectId":"demo","route":"direct","backend":"codex","request":"x"}"#.into(), 400, "첫 요청은 세션 터미널로만 보냅니다(terminal: true를 함께 보내세요). 채팅식 실행은 지원하지 않습니다"),
        (routed(r#","projectId":"no-such""#), 404, NOT_FOUND_PROJECT),
        (r#"{"projectId":"demo","route":"direct","backend":"gemini","request":"x","terminal":true}"#.into(), 400, "이 스튜디오가 허용하지 않는 백엔드입니다(JANGSEUNG_BACKENDS): gemini"),
    ];
    for (body, status, message) in &table {
        let response = post(&engine, body).await;
        assert_eq!(answer(&response), (*status, (*message).to_owned()), "{body}");
    }
    assert_eq!(world.tree(), before);
    assert_eq!(world.docker_calls(), "");
}

#[tokio::test]
async fn 두_가지가_동시에_틀리면_node가_먼저_보는_쪽의_답이_나온다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start_with(&world, &[("JANGSEUNG_BACKENDS", "codex"), ("JANGSEUNG_SESSION_TOKEN_LIMIT", "x"), ("JANGSEUNG_PREVIEW_DOMAIN", "bad")], None).await;
    // (앞서는 판정의 답, 뒤따르는 판정까지 함께 틀린 본문). 각 줄은 한 쌍이 순서대로 읽힌다는 것을 고정한다
    let pairs: [(&str, &str, &str); 16] = [
        ("projectId가 accountId보다 앞", r#"{"accountId":5,"workspace":"x"}"#, "projectId가 필요합니다"),
        ("accountId 형식이 workspace보다 앞", r#"{"projectId":"p","accountId":5,"workspace":"x"}"#, "accountId는 문자열이어야 합니다"),
        ("workspace가 route보다 앞", r#"{"projectId":"p","workspace":"x","route":"y"}"#, "workspace는 copy나 local이어야 합니다"),
        ("route가 규칙 충돌보다 앞", r#"{"projectId":"p","route":"y","backend":"codex"}"#, "route는 rules나 direct여야 합니다"),
        ("규칙 충돌이 request보다 앞", r#"{"projectId":"p","route":"rules","backend":"codex"}"#, "규칙으로 고를 때는 backend·model·accountId를 함께 보내지 않습니다"),
        ("request가 intent보다 앞", r#"{"projectId":"p","route":"direct","backend":"codex","intent":"z"}"#, "규칙이나 직접 고름으로 보낼 때는 request(첫 요청)가 필요합니다"),
        ("intent가 terminal보다 앞", r#"{"projectId":"p","route":"direct","backend":"codex","request":"x","intent":"z","terminal":false}"#, "intent는 build나 ask여야 합니다"),
        ("형식(allowCheckChanges)이 terminal 없음보다 앞", r#"{"projectId":"p","route":"direct","backend":"codex","request":"x","allowCheckChanges":1}"#, "allowCheckChanges는 true나 false여야 합니다"),
        ("route 없는 terminal 거절이 model보다 앞", r#"{"projectId":"p","terminal":false,"model":5}"#, "terminal은 route(rules·direct)와 함께만 받습니다"),
        ("model이 backend보다 앞", r#"{"projectId":"p","model":5,"backend":5}"#, "model은 문자열이어야 합니다"),
        ("backend 형식이 허용 목록보다 앞", r#"{"projectId":"p","backend":5}"#, "backend는 문자열이어야 합니다"),
        ("허용 목록이 계정보다 앞", r#"{"projectId":"p","backend":"gemini","accountId":"nope"}"#, "이 서버에서 쓸 수 없는 백엔드입니다: gemini (쓸 수 있는 백엔드: claude-code, codex)"),
        ("계정이 토큰 한도 설정보다 앞", r#"{"projectId":"p","accountId":"nope"}"#, "계정이 목록에 없습니다: nope"),
        ("토큰 한도 설정이 미리보기 설정보다 앞", r#"{"projectId":"p","workspace":"local"}"#, "JANGSEUNG_SESSION_TOKEN_LIMIT는 양의 정수여야 합니다 (지금 값: x)"),
        ("계정이 프로젝트 찾기보다 앞(프로젝트도 없다)", r#"{"projectId":"no-such","accountId":"nope"}"#, "계정이 목록에 없습니다: nope"),
        ("허용 목록이 프로젝트 찾기보다 앞(프로젝트도 없다)", r#"{"projectId":"no-such","backend":"gemini"}"#, "이 서버에서 쓸 수 없는 백엔드입니다: gemini (쓸 수 있는 백엔드: claude-code, codex)"),
    ];
    for (name, body, message) in pairs {
        let response = post(&engine, body).await;
        assert_eq!(error_of(&response), message, "{name}: {body}");
    }
    // 토큰 한도가 맞으면 미리보기 설정이 내 폴더(403)·프로젝트(404)보다 앞이다
    let world2 = World::new();
    let engine2 = start_with(&world2, &[("JANGSEUNG_PREVIEW_DOMAIN", "bad")], None).await;
    let r = post(&engine2, r#"{"projectId":"no-such","workspace":"local"}"#).await;
    assert_eq!(r.status(), 500);
    assert!(error_of(&r).starts_with("JANGSEUNG_PREVIEW_DOMAIN은 점이 들어간 호스트 이름"), "{}", error_of(&r));
}

#[tokio::test]
async fn 터미널_접근은_본문_검사보다_앞이고_route_검사는_프로젝트_찾기보다_앞이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start_with(&world, &[("JANGSEUNG_ALLOWED_HOSTS", "remote.test")], None).await;
    // 앞단이 허용한 다른 이름으로 온 터미널 요청은 403이다(본문이 틀려도)
    for body in ["{\"terminal\":true}", r#"{"projectId":"demo","route":"direct","backend":"claude-code","request":"x","terminal":true}"#] {
        let r = post_raw(&engine, &[("Host", "remote.test")], Some(body)).await;
        assert_eq!(answer(&r), (403, "세션 터미널은 이 컴퓨터의 주소(127.0.0.1 · localhost)로 연 화면에서만 씁니다".to_owned()), "{body}");
    }
    // 터미널 요청이 아니면 주소를 보지 않는다
    let r = post_raw(&engine, &[("Host", "remote.test")], Some("{}")).await;
    assert_eq!(answer(&r), (400, "projectId가 필요합니다".to_owned()));
    // 이 컴퓨터 주소: IPv6와 대소문자도 같다
    for host in ["127.0.0.1:3000", "LOCALHOST", "[::1]:3000"] {
        let r = post_raw(&engine, &[("Host", host)], Some("{\"terminal\":true}")).await;
        assert_eq!(answer(&r), (400, "projectId가 필요합니다".to_owned()), "{host}");
    }
    assert_eq!(engine.app.recover_runs(), 0);
}

#[tokio::test]
async fn 터미널을_쓸_수_없는_서버는_route_검사_뒤_프로젝트_찾기_전에_400이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start_with(&world, &[("JANGSEUNG_TERMINAL", "container")], None).await;
    let body = |project: &str| format!(r#"{{"projectId":"{project}","route":"direct","backend":"claude-code","request":"x","terminal":true}}"#);
    let closed = "터미널로 보낼 수 없는 서버입니다. 세션 터미널은 개인 PC 모드에서만 씁니다(컨테이너 방식은 JANGSEUNG_EXPERIMENTAL=1도 필요합니다)";
    assert_eq!(answer(&post(&engine, &body("demo")).await), (400, closed.to_owned()));
    assert_eq!(answer(&post(&engine, &body("no-such")).await), (400, closed.to_owned()), "터미널을 쓸 수 있는지가 프로젝트 찾기보다 앞이다");
    // 형식이 틀리면 그 답이 앞이다
    let r = post(&engine, r#"{"projectId":"demo","route":"direct","backend":"claude-code","request":"","terminal":true}"#).await;
    assert_eq!(error_of(&r), "규칙이나 직접 고름으로 보낼 때는 request(첫 요청)가 필요합니다");
}

#[tokio::test]
async fn 직접_고른_ai를_터미널로_띄울_수_없으면_프로젝트를_찾은_뒤_400이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 실험 기능이 꺼진 이 컴퓨터 방식: 실험 CLI는 까닭과 함께 400, 지원하는 CLI는 이 엔진이 만들 수 있는지 보는 자리(501)
    let engine = start_with(&world, &[("JANGSEUNG_BACKENDS", "gemini,opencode,commandcode,codex,api")], None).await;
    for (backend, label) in [("gemini", "Gemini"), ("opencode", "OpenCode"), ("commandcode", "Command Code")] {
        let r = post(&engine, &format!(r#"{{"projectId":"demo","route":"direct","backend":"{backend}","request":"x","terminal":true}}"#)).await;
        assert_eq!(answer(&r), (400, format!("{backend}: {label} 세션 터미널은 실험 기능이라 JANGSEUNG_EXPERIMENTAL=1이 필요합니다")));
    }
    for backend in ["codex", "api", "claude-code"] {
        let r = post(&engine, &format!(r#"{{"projectId":"demo","route":"direct","backend":"{backend}","request":"x","terminal":true}}"#)).await;
        assert_eq!(r.status(), 501, "{backend}");
    }
    // 컨테이너 방식(실험 기능 켬): API와 실험 CLI는 이 컴퓨터 방식만
    let world = World::new();
    let engine = start_with(&world, &[("JANGSEUNG_BACKENDS", "gemini,api,codex"), ("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")], None).await;
    let r = post(&engine, r#"{"projectId":"demo","route":"direct","backend":"api","request":"x","terminal":true}"#).await;
    assert_eq!(answer(&r), (400, "api: 컨테이너 방식 터미널은 API 모드(자체 CLI)를 띄우지 않습니다. Claude Code나 Codex를 고르세요".to_owned()));
    let r = post(&engine, r#"{"projectId":"demo","route":"direct","backend":"gemini","request":"x","terminal":true}"#).await;
    assert_eq!(answer(&r), (400, "gemini: Gemini 세션은 이 컴퓨터 방식 터미널(JANGSEUNG_TERMINAL=host)에서만 띄웁니다. 컨테이너 방식은 지원하지 않습니다".to_owned()));
    let r = post(&engine, r#"{"projectId":"demo","route":"direct","backend":"codex","request":"x","terminal":true}"#).await;
    assert_eq!(r.status(), 501);
}

#[tokio::test]
async fn 인증을_켠_서버는_내_폴더를_403으로_막고_서버_방식_터미널을_켜야_다른_주소를_받는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let proxy = [("x-b-studio-proxy-secret", SECRET), ("x-forwarded-user", "dev")];
    let auth = [("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", SECRET)];
    let engine = start_with(&world, &auth, None).await;
    let r = post_raw(&engine, &proxy, Some(r#"{"projectId":"no-such","workspace":"local"}"#)).await;
    assert_eq!(answer(&r), (403, "내 폴더에서 바로 작업하기는 인증을 끈 개인 PC(JANGSEUNG_AUTH=none)에서만 쓸 수 있습니다. 여러 사람이 쓰는 서버에서는 복사본으로 시작하세요".to_owned()));
    // 서버 방식 터미널이 꺼져 있으면 다른 주소의 터미널 요청은 까닭과 함께 403
    let remote = [("x-b-studio-proxy-secret", SECRET), ("x-forwarded-user", "dev"), ("Host", "cloud.example")];
    let r = post_raw(&engine, &remote, Some("{\"terminal\":true}")).await;
    assert_eq!(r.status(), 403);
    assert!(error_of(&r).contains("JANGSEUNG_SERVER_TERMINAL=1"), "{}", error_of(&r));
    // 서버 방식 터미널을 켜면(컨테이너 + 실험 기능) 다른 주소도 받고 로그인을 근거로 삼는다
    let world = World::new();
    let mut on: Vec<(&str, &str)> = auth.to_vec();
    on.extend([("JANGSEUNG_SERVER_TERMINAL", "1"), ("JANGSEUNG_TERMINAL", "container"), ("JANGSEUNG_EXPERIMENTAL", "1")]);
    let engine = start_with(&world, &on, None).await;
    let r = post_raw(&engine, &remote, Some("{\"terminal\":true}")).await;
    assert_eq!(answer(&r), (400, "projectId가 필요합니다".to_owned()));
    let r = post_raw(&engine, &remote, Some(r#"{"projectId":"demo","route":"direct","backend":"claude-code","request":"x","terminal":true}"#)).await;
    assert_eq!(r.status(), 501);
    // 이 컴퓨터 방식(host)은 서버 방식에서 어떤 경우에도 닫는다: 켜져 있어도 다른 주소는 403
    let world = World::new();
    let mut host: Vec<(&str, &str)> = auth.to_vec();
    host.extend([("JANGSEUNG_SERVER_TERMINAL", "1"), ("JANGSEUNG_TERMINAL", "host"), ("JANGSEUNG_EXPERIMENTAL", "1")]);
    let engine = start_with(&world, &host, None).await;
    let r = post_raw(&engine, &remote, Some("{\"terminal\":true}")).await;
    assert_eq!(r.status(), 403);
    assert!(error_of(&r).contains("컨테이너"), "{}", error_of(&r));
}

// ───────────────────────── 허용 판정 ─────────────────────────

#[tokio::test]
async fn 허용_판정_없이는_본문도_프로젝트도_읽지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let before = world.tree();
    // 인증 판단을 끈 게이트: 사용자를 모르므로 어떤 본문이든 같은 501이다(400·404·501 중 본문에 따라 달라지지 않는다)
    let engine = start_with(&world, &[], Some(AuthGate::disabled())).await;
    let mut answers = Vec::new();
    for body in ["{}", r#"{"projectId":"demo"}"#, r#"{"projectId":"no-such"}"#, r#"{"projectId":"demo","route":"direct","backend":"claude-code","request":"x","terminal":true}"#] {
        let response = post(&engine, body).await;
        answers.push(answer(&response));
    }
    assert!(answers.iter().all(|(status, _)| *status == 501), "{answers:?}");
    assert!(answers.windows(2).all(|pair| pair[0] == pair[1]), "본문에 따라 답이 갈린다: {answers:?}");
    assert!(answers[0].1.contains("사용자를 확인한 요청에만"));
    assert_eq!(engine.app.recover_runs(), 0);
    assert_eq!(world.tree(), before);
}

#[tokio::test]
async fn 로컬_토큰_쿠키가_없으면_앞단이_403으로_거절하고_엔진은_아무것도_읽지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world).await;
    for cookie in ["", "Cookie: b_studio_local=wrong\r\n"] {
        let r = raw_request(engine.port, &format!("POST /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\n{cookie}Content-Length: 18\r\nConnection: close\r\n\r\n{{\"projectId\":\"demo\"}}")).await;
        assert_eq!(r.status(), 403, "{cookie:?}");
    }
    // 터미널 요청도 같다(접근 검사의 토큰 확인은 앞단이 이미 했다)
    let r = raw_request(engine.port, "POST /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nContent-Length: 14\r\nConnection: close\r\n\r\n{\"terminal\":1}").await;
    assert_eq!(r.status(), 403);
    assert_eq!(engine.app.recover_runs(), 0);
}

// ───────────────────────── 프로젝트 찾기 ─────────────────────────

#[tokio::test]
async fn 프로젝트_id로_프로젝트_폴더_밖을_가리킬_수_없다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 프로젝트 폴더 밖의 읽히는 프로젝트(`../secret`이 열리면 안 된다)와 그것을 가리키는 링크
    world.project(&world.root.join("secret"));
    std::os::unix::fs::symlink(world.root.join("secret"), world.projects.join("linked")).unwrap();
    std::os::unix::fs::symlink("../secret", world.projects.join("relative-link")).unwrap();
    let engine = start(&world).await;
    assert_eq!(probe(&engine, "demo").await, 400, "기준: 찾은 프로젝트는 400(백엔드 허용 판정까지 갔다)");
    let secret_path = world.root.join("secret").to_string_lossy().into_owned();
    let ids = [
        "../secret",
        "../projects/demo",
        "demo/../demo",
        "demo/../../secret",
        "./demo",
        "demo/",
        "/demo",
        &secret_path,
        "..",
        ".",
        "",
        "%2e%2e/secret",
        "%2e%2e%2fsecret",
        "demo%2f..%2f..%2fsecret",
        "demo\\..\\..\\secret",
        "secret",
        "linked",
        "relative-link",
        "DEMO",
        "Demo",
        "demo\u{0}",
        "demo\n",
        "demo ",
        "\u{ff44}emo",
        "demo\u{200b}",
        "d\u{0435}mo",
    ];
    for id in ids {
        assert_eq!(probe(&engine, id).await, 404, "{id:?}");
    }
    // 일반 세션 만들기도 같다
    for id in ["../secret", "linked", &secret_path] {
        let r = post(&engine, &serde_json::json!({ "projectId": id }).to_string()).await;
        assert_eq!(answer(&r), (404, NOT_FOUND_PROJECT.to_owned()), "{id:?}");
    }
    assert_eq!(world.docker_calls(), "");
}

#[tokio::test]
async fn 폴더_이름은_read_dir의_이름과_정확히_같을_때만_프로젝트다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 대소문자가 다른 이름(`Mixed`)은 소문자 id `mixed`로 열리지 않는다(대소문자를 구분하지 않는 볼륨에서도 같다)
    world.project(&world.projects.join("Mixed"));
    // 폴더가 아닌 항목, 프로젝트가 아닌 폴더, 읽히지 않는 설정
    std::fs::write(world.projects.join("afile"), "x").unwrap();
    std::fs::create_dir_all(world.projects.join("noyaml")).unwrap();
    world.project(&world.projects.join("broken"));
    std::fs::write(world.projects.join("broken/studio.yaml"), "version: 1\nname: [\n").unwrap();
    world.project(&world.projects.join("nocompose"));
    std::fs::remove_file(world.projects.join("nocompose/compose.yaml")).unwrap();
    let engine = start(&world).await;
    for id in ["mixed", "Mixed", "afile", "noyaml", "broken", "nocompose"] {
        assert_eq!(probe(&engine, id).await, 404, "{id}");
    }
    assert_eq!(probe(&engine, "demo").await, 400);
}

#[tokio::test]
async fn 프로젝트_폴더_설정이_없거나_상대_경로면_프로젝트를_찾는_자리에서_501이고_앞_판정은_그대로다() {
    let _serial = SERIAL.lock().await;
    for pairs in [vec![("JANGSEUNG_PROJECTS_DIR", "relative/projects")], vec![("JANGSEUNG_PROJECTS_DIR", "")], vec![("JANGSEUNG_PROJECT_REGISTRY", "rel.json")]] {
        let world = World::new();
        let engine = start_with(&world, &pairs, None).await;
        // 앞 판정(본문·백엔드·계정)은 프로젝트를 몰라도 판정한다
        assert_eq!(post(&engine, "{}").await.status(), 400);
        assert_eq!(post(&engine, r#"{"projectId":"demo","backend":"gemini"}"#).await.status(), 400);
        assert_eq!(post(&engine, r#"{"projectId":"demo","accountId":"nope"}"#).await.status(), 400);
        // id의 꼴이 틀리면 폴더를 보지 않아도 404다
        assert_eq!(post(&engine, r#"{"projectId":"../x"}"#).await.status(), 404);
        // 폴더를 정할 수 없으면 찾았는지 모른다: 404가 아니라 501
        for body in [r#"{"projectId":"demo"}"#, r#"{"projectId":"no-such"}"#] {
            let r = post(&engine, body).await;
            assert_eq!(r.status(), 501, "{pairs:?} {body}");
            assert!(!error_of(&r).contains(world.root.to_str().unwrap()));
        }
    }
    // 기본 폴더는 Node의 작업 폴더 기준이라 JANGSEUNG_PROJECTS_DIR가 없으면 모른다
    let world = World::new();
    let pairs: Vec<(String, String)> = world.env(&[]).into_iter().filter(|(key, _)| key != "JANGSEUNG_PROJECTS_DIR").collect();
    let engine = start_env(&world, pairs, None).await;
    assert_eq!(post(&engine, r#"{"projectId":"demo"}"#).await.status(), 501);
    assert_eq!(post(&engine, "{}").await.status(), 400);
}

fn registry(world: &World, content: &str) {
    std::fs::write(world.registry(), content).unwrap();
}

#[tokio::test]
async fn 등록부의_폴더는_등록한_경로로_읽고_모양이_다르거나_깨진_등록부는_빈_목록이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let outside = world.root.join("registered/good");
    world.project(&outside);
    let path = outside.to_string_lossy().into_owned();
    let entry = |id: &str| serde_json::json!({ "id": id, "path": path });
    let engine = start(&world).await;
    // 등록부 파일이 없다
    assert_eq!(probe(&engine, "reg-good").await, 404);
    // 등록부가 읽히는 모양이면 등록한 경로의 프로젝트가 찾아진다(프로젝트 폴더 밖이어도 사용자가 등록한 경로다)
    registry(&world, &serde_json::json!({ "projects": [entry("reg-good")] }).to_string());
    assert_eq!(probe(&engine, "reg-good").await, 400);
    // 빈 목록으로 읽는 것들: 깨진 JSON, 빈 파일, BOM, null, 배열·글자·숫자 최상위, projects가 배열이 아님
    let good = serde_json::json!({ "projects": [entry("reg-good")] }).to_string();
    for (name, content) in [
        ("깨진 JSON", "{".to_owned()),
        ("빈 파일", String::new()),
        ("BOM이 앞에 있다(JSON.parse가 거절한다)", format!("\u{feff}{good}")),
        ("null", "null".to_owned()),
        ("배열", format!("[{good}]")),
        ("글자", "\"x\"".to_owned()),
        ("숫자", "5".to_owned()),
        ("projects가 객체", r#"{"projects":{"0":{"id":"reg-good","path":"/x"}}}"#.to_owned()),
        ("projects가 글자", r#"{"projects":"reg-good"}"#.to_owned()),
        ("projects가 null", r#"{"projects":null}"#.to_owned()),
    ] {
        registry(&world, &content);
        assert_eq!(probe(&engine, "reg-good").await, 404, "{name}");
    }
    // 항목의 모양이 틀리면 그 항목만 버린다
    registry(
        &world,
        &serde_json::json!({ "projects": [null, 5, "reg-good", [], { "id": "reg-good" }, { "path": path }, { "id": 5, "path": path }, { "id": "Reg-Good", "path": path }, { "id": "reg-good", "path": 5 }, entry("reg-good")] }).to_string(),
    );
    assert_eq!(probe(&engine, "reg-good").await, 400);
    assert_eq!(probe(&engine, "Reg-Good").await, 404);
    // 상한(4MiB)을 넘는 등록부는 읽지 않고 모른다(501). 상한 안의 같은 모양은 읽는다
    let padded = |bytes: usize| format!("{{\"projects\":[{}],\"pad\":\"{}\"}}", entry("reg-good"), "x".repeat(bytes));
    registry(&world, &padded(4 * 1024 * 1024 + 1));
    assert_eq!(probe(&engine, "reg-good").await, 501);
    registry(&world, &padded(4 * 1024 * 1024 - 1000));
    assert_eq!(probe(&engine, "reg-good").await, 400);
    // 파일 자리가 폴더면 읽지 못한 것이다(빈 목록)
    std::fs::remove_file(world.registry()).unwrap();
    std::fs::create_dir(world.registry()).unwrap();
    assert_eq!(probe(&engine, "reg-good").await, 404);
    assert_eq!(world.docker_calls(), "");
}

#[tokio::test]
async fn 등록부의_같은_id_예제_폴더와의_겹침_상대_경로는_node와_같이_따르거나_모르면_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let good = world.root.join("registered/good");
    let bad = world.root.join("registered/bad");
    world.project(&good);
    world.project(&bad);
    std::fs::write(bad.join("studio.yaml"), "version: 1\nname: [\n").unwrap();
    let (good, bad) = (good.to_string_lossy().into_owned(), bad.to_string_lossy().into_owned());
    let engine = start(&world).await;
    // 같은 id가 둘이면 첫 항목이 쓰인다
    registry(&world, &serde_json::json!({ "projects": [{ "id": "dup-a", "path": bad }, { "id": "dup-a", "path": good }, { "id": "dup-b", "path": good }, { "id": "dup-b", "path": bad }] }).to_string());
    assert_eq!(probe(&engine, "dup-a").await, 404);
    assert_eq!(probe(&engine, "dup-b").await, 400);
    // 예제 폴더가 읽히고 같은 id가 등록부에도 있으면 Node는 등록한 폴더를 다시 읽는다: 어느 폴더인지 따라가지 않고 501
    registry(&world, &serde_json::json!({ "projects": [{ "id": "demo", "path": good }] }).to_string());
    assert_eq!(probe(&engine, "demo").await, 501);
    // 예제 폴더가 프로젝트가 아니면(studio.yaml 없음) 같은 id의 등록부 항목이 쓰이고, 폴더가 아닌 링크도 마찬가지다
    std::fs::create_dir_all(world.projects.join("noyaml")).unwrap();
    std::os::unix::fs::symlink(&good, world.projects.join("linked")).unwrap();
    registry(&world, &serde_json::json!({ "projects": [{ "id": "noyaml", "path": good }, { "id": "linked", "path": good }] }).to_string());
    assert_eq!(probe(&engine, "noyaml").await, 400);
    assert_eq!(probe(&engine, "linked").await, 400);
    // 예제 폴더에 읽히지 않는 설정이 있으면 등록부 항목은 건너뛴다(404)
    world.project(&world.projects.join("broken"));
    std::fs::write(world.projects.join("broken/studio.yaml"), "version: 1\nname: [\n").unwrap();
    registry(&world, &serde_json::json!({ "projects": [{ "id": "broken", "path": good }] }).to_string());
    assert_eq!(probe(&engine, "broken").await, 404);
    // 상대 경로와 읽을 수 없는 글자가 든 경로: Node의 작업 폴더 기준이라 모른다
    registry(&world, r#"{"projects":[{"id":"rel","path":"registered/good"},{"id":"surrogate","path":"/x\ud800"}]}"#);
    assert_eq!(probe(&engine, "rel").await, 501);
    assert_eq!(probe(&engine, "surrogate").await, 501);
    assert_eq!(world.docker_calls(), "");
}

// ───────────────────────── 계정 ─────────────────────────

#[tokio::test]
async fn 계정_목록을_읽지_못하면_501이고_꼴이_틀린_id는_파일을_읽지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let file = world.home.join(".config/b-studio/accounts.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let engine = start(&world).await;
    let body = |id: &str| serde_json::json!({ "projectId": "demo", "accountId": id }).to_string();
    // 파일이 없으면 빈 목록이다(기본 계정만 있다)
    assert_eq!(answer(&post(&engine, &body("acct-aaaaaaaa")).await), (400, "계정이 목록에 없습니다: acct-aaaaaaaa".to_owned()));
    assert_eq!(post(&engine, &body("claude-code")).await.status(), 501);
    // 파일이 깨졌거나 꼴이 틀리면 Node는 500이다(오류 글에 JS 오류 문구가 든다): 모른다
    for content in ["{", "[]", r#"{"accounts":{}}"#, r#"{"accounts":[1]}"#, r#"{"accounts":[{"id":"A","name":"x","backend":"codex"}]}"#] {
        std::fs::write(&file, content).unwrap();
        assert_eq!(post(&engine, &body("acct-aaaaaaaa")).await.status(), 501, "{content}");
        // 꼴이 틀린 id는 파일을 읽기 전에 거절한다(Node도 그렇다)
        assert_eq!(answer(&post(&engine, &body("Bad ID")).await), (400, "계정이 목록에 없습니다: Bad ID".to_owned()), "{content}");
    }
    // 파일 자리가 폴더이거나 너무 크다(꼴이 맞는 파일이라도 상한을 넘으면 읽은 것을 쓰지 않는다: 만들기에 닿은 501과 글이 다르다)
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let r = post(&engine, &body("claude-code")).await;
    assert_eq!(r.status(), 501);
    assert!(error_of(&r).contains("계정 목록 파일"), "{}", error_of(&r));
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, format!("{{\"accounts\":[],\"pad\":\"{}\"}}", "x".repeat(1024 * 1024 + 1))).unwrap();
    let r = post(&engine, &body("claude-code")).await;
    assert_eq!(r.status(), 501);
    assert!(error_of(&r).contains("계정 목록 파일"), "{}", error_of(&r));
    // 상한 안의 같은 모양은 읽는다
    std::fs::write(&file, format!("{{\"accounts\":[],\"pad\":\"{}\"}}", "x".repeat(1024 * 1024 - 100))).unwrap();
    let r = post(&engine, &body("claude-code")).await;
    assert!(error_of(&r).contains("세션을 만드는 단계"), "{}", error_of(&r));
    // 응답에 계정 파일의 경로를 싣지 않는다
    assert!(!error_of(&post(&engine, &body("claude-code")).await).contains(world.root.to_str().unwrap()));
}

#[tokio::test]
async fn 거절_글에_싣는_글자가_이_읽기와_갈릴_수_있으면_싣지_않고_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world).await;
    // 짝 없는 서로게이트(`\ud800`)로 적은 글은 JS가 그대로 싣지만 이 읽기는 U+FFFD로 읽는다
    for body in [r#"{"projectId":"demo","accountId":"a\ud800"}"#, r#"{"projectId":"demo","backend":"a\ud800"}"#, "{\"projectId\":\"demo\",\"accountId\":\"a\u{fffd}\"}"] {
        assert_eq!(post(&engine, body).await.status(), 501, "{body}");
    }
    // 짝이 있는 서로게이트(이모지)와 글자 그대로의 한글은 싣는다
    let r = post(&engine, r#"{"projectId":"demo","accountId":"\ud83d\ude00계정"}"#).await;
    assert_eq!(answer(&r), (400, "계정이 목록에 없습니다: 😀계정".to_owned()));
}

// ───────────────────────── 서버 설정이 틀린 경우(Node가 500) ─────────────────────────

#[tokio::test]
async fn 서버_설정이_틀리면_node와_같은_500과_글이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start_with(&world, &[("JANGSEUNG_MODE", " Codex ")], None).await;
    let r = post(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(answer(&r), (500, "JANGSEUNG_MODE는 api, claude-code, codex, commandcode, opencode, gemini, demo 중 하나여야 합니다 (지금 값: Codex)".to_owned()));
    // 본문 형식 검사는 서버 설정보다 앞이다
    assert_eq!(post(&engine, "{}").await.status(), 400);
    let world = World::new();
    let engine = start_with(&world, &[("JANGSEUNG_BACKENDS", "codex, nope")], None).await;
    let r = post(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(answer(&r), (500, "JANGSEUNG_BACKENDS에 알 수 없는 백엔드가 있습니다: nope (api, claude-code, codex, commandcode, opencode, gemini)".to_owned()));
    // 데모 모드는 JANGSEUNG_BACKENDS를 읽지 않고 백엔드를 고를 수 없다
    let world = World::new();
    let engine = start_with(&world, &[("JANGSEUNG_MODE", "demo"), ("JANGSEUNG_BACKENDS", "nope")], None).await;
    assert_eq!(answer(&post(&engine, r#"{"projectId":"demo","backend":"codex"}"#).await), (400, "데모 모드에서는 백엔드를 고를 수 없습니다".to_owned()));
    assert_eq!(post(&engine, r#"{"projectId":"demo","backend":"demo"}"#).await.status(), 501);
    assert_eq!(post(&engine, r#"{"projectId":"demo","backend":""}"#).await.status(), 501);
}

// ───────────────────────── 본문 ─────────────────────────

#[tokio::test]
async fn node가_500으로_답하는_null_본문과_읽는_방식이_갈릴_수_있는_본문은_501이다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world).await;
    // JSON `null`: Node는 `body.terminal`에서 TypeError(500, V8의 오류 글)
    assert_eq!(post(&engine, "null").await.status(), 501);
    assert_eq!(post(&engine, "\u{feff}null").await.status(), 501);
    // 깊이 상한을 넘는 중첩: 이 읽기는 못 읽지만 JS는 읽는다
    let deep = format!("{}1{}", "[".repeat(5000), "]".repeat(5000));
    assert_eq!(post(&engine, &deep).await.status(), 501);
    // NUL로 시작하는 키: 이 읽기는 못 읽지만 JS는 읽는다
    assert_eq!(post(&engine, "{\"\\u0000a\":1,\"projectId\":\"demo\"}").await.status(), 501);
    // JS도 못 읽는 글은 `{}`다
    for body in ["{", "{'a':1}", "{\"a\":1,}", "undefined", "NaN", "\u{0}", "{\"projectId\":\"demo\"} x"] {
        assert_eq!(answer(&post(&engine, body).await), (400, "projectId가 필요합니다".to_owned()), "{body:?}");
    }
    // UTF-8이 아닌 바이트는 U+FFFD가 되어 읽힌다(JS의 `request.json()`도 같다). 잘못된 바이트가 든 본문의 나머지는 그대로 읽는다
    let payload: &[u8] = b"{\"projectId\":\"no-such\",\"x\":\"\xff\"}";
    let mut head = format!("POST /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", engine.token, payload.len()).into_bytes();
    head.extend_from_slice(payload);
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    stream.write_all(&head).await.unwrap();
    let r = common::read_response(&mut stream).await;
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn 본문은_상한_안에서만_파싱한다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world).await;
    let padded = |bytes: usize| format!("{{\"pad\":\"{}\"}}", "x".repeat(bytes));
    // 64KiB 이하는 읽는다
    let at_limit = padded(64 * 1024 - 10);
    assert_eq!(at_limit.len(), 64 * 1024 - 10 + 10);
    assert_eq!(answer(&post(&engine, &at_limit).await), (400, "projectId가 필요합니다".to_owned()));
    // 넘으면 파싱하지 않고 모른다(501): 본문이 올바르든 틀리든 같다
    let over = padded(64 * 1024 + 1);
    assert_eq!(post(&engine, &over).await.status(), 501);
    assert_eq!(post(&engine, &format!("{{\"projectId\":\"demo\",\"request\":\"{}\"}}", "x".repeat(200_000))).await.status(), 501);
    assert_eq!(post(&engine, &"{".repeat(100_000)).await.status(), 501);
    // 서로 다른 키가 아주 많은 본문은 파싱하지 않아 O(n²)이 되지 않는다
    let mut many = String::from("{");
    for n in 0..170_000u64 {
        many.push_str(&format!("\"k{n}\":1,"));
    }
    many.push_str("\"z\":1}");
    assert!(many.len() > 1_000_000 && many.len() < 10 * 1024 * 1024);
    let started = std::time::Instant::now();
    // 파싱하면 O(n²)이라 오래 걸린다: 응답이 오지 않는 것을 시험 실패로 센다
    let answered = tokio::time::timeout(Duration::from_secs(20), post(&engine, &many)).await.expect("파싱 상한이 없어 응답이 오지 않는다");
    assert_eq!(answered.status(), 501);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    // 상한 바로 아래의 많은 키도 느리지 않다
    let mut near = String::from("{");
    let mut n = 0u64;
    while near.len() < 64 * 1024 - 20 {
        near.push_str(&format!("\"k{n}\":1,"));
        n += 1;
    }
    near.push_str("\"z\":1}");
    assert!(near.len() <= 64 * 1024);
    let started = std::time::Instant::now();
    assert_eq!(post(&engine, &near).await.status(), 400);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

#[tokio::test]
async fn 큰_길이를_선언하거나_읽다가_넘으면_413이고_복구도_프로젝트도_읽지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    let engine = start(&world).await;
    // 본문은 보내지 않는다: 선언한 길이만으로 답해야 한다
    let r = raw_request(engine.port, &format!("POST /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nContent-Length: 10485761\r\nConnection: close\r\n\r\n", engine.token)).await;
    assert_eq!(answer(&r), (413, "요청 본문이 너무 큽니다".to_owned()));
    assert_eq!(engine.app.recover_runs(), 0);
    // 선언은 상한 안인데 읽다가 넘는 것(chunked)도 413이다
    let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
    stream.write_all(format!("POST /api/sessions HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n", engine.token).as_bytes()).await.unwrap();
    let chunk = vec![b'a'; 1024 * 1024];
    let write_all = async {
        for _ in 0..11 {
            if stream.write_all(format!("{:x}\r\n", chunk.len()).as_bytes()).await.is_err() || stream.write_all(&chunk).await.is_err() || stream.write_all(b"\r\n").await.is_err() {
                return;
            }
        }
        let _ = stream.write_all(b"0\r\n\r\n").await;
    };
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
    assert_eq!(engine.app.recover_runs(), 0);
}

#[tokio::test]
async fn 복구를_못_하는_엔진도_만들기_거절은_그대로_답하고_저장_폴더를_건드리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new();
    // 치울 것이 있는 세션 + 정리가 읽는 설정이 상대 경로라 정리를 실행하지 못한다 → 세션 읽기 라우트는 501(ADR-256)
    let dir = world.sessions.join("demo-aaaa/.git/b-studio");
    std::fs::create_dir_all(&dir).unwrap();
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    std::fs::write(
        dir.join("session.json"),
        format!(
            r#"{{"version":1,"savedAt":"2026-11-01T00:00:00.000Z","owner":{{"pid":{pid}}},"snapshot":{{"id":"aaaa","projectId":"demo","projectName":"demo","status":"ready","mode":"claude-code","running":false,"services":[],"checkpoints":[],"workDir":"{}"}},"history":[],"sandbox":{{"id":"studio-demo-abc123","provider":"local-docker"}}}}"#,
            world.sessions.join("demo-aaaa").display()
        ),
    )
    .unwrap();
    let before = world.tree();
    let engine = start_with(&world, &[("JANGSEUNG_AGENT_GATEWAY_DIR", "relative/gateway")], None).await;
    assert_eq!(answer(&post(&engine, r#"{"projectId":"demo","terminal":true}"#).await), (400, "terminal은 route(rules·direct)와 함께만 받습니다".to_owned()));
    assert_eq!(answer(&post(&engine, "{}").await), (400, "projectId가 필요합니다".to_owned()));
    assert_eq!(answer(&post(&engine, r#"{"projectId":"no-such"}"#).await), (404, NOT_FOUND_PROJECT.to_owned()));
    // 만들 수 있는 요청도 샌드박스 설정(관문 폴더)이 상대 경로라 Node와 같은 자리인지 확신할 수 없다: 복구도 하지 않고 만들기 전에 501이다(아무것도 쓰지 않는다)
    let refused = post(&engine, r#"{"projectId":"demo"}"#).await;
    assert_eq!(refused.status(), 501);
    assert!(error_of(&refused).contains("확신하지 못해 아무것도 만들지 않았습니다"), "{}", error_of(&refused));
    assert_eq!(engine.app.recover_runs(), 0);
    assert_eq!(world.tree(), before, "저장 폴더(치울 것이 있는 세션)를 건드리지 않았다");
    assert_eq!(world.docker_calls(), "", "정리를 실행하지 않았다");
    assert_eq!(world.claude_calls(), "", "claude를 부르지 않았다");
}
