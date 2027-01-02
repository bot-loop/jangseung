//! `--engine rust`의 프로젝트·폴더 라우트(#1300 ①)를 실제 소켓으로 본다. 모든 자리(홈·예제·등록 파일·상태 폴더)는 임시 폴더다. docker·Node·CLI는 쓰지 않는다.
//! Node와 같은 답은 기준 사진(`apps/studio/server/baseline/project-baseline.test.ts`)이 맡는다. 여기는 Rust 쪽만 따로 볼 것을 본다:
//! 만들 파일의 자리, 확신할 수 없는 입력의 501, 동시 요청, 끊긴 연결, 정렬 벡터.
mod common;

use std::collections::BTreeMap;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{raw_request, RawResponse};
use jangseung_server::auth::Env;
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

const NEXT_PACKAGE: &str = r#"{"dependencies":{"next":"16.0.0"}}"#;

struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        for dir in ["home", "projects", "sessions", "work"] {
            std::fs::create_dir(root.join(dir)).unwrap();
        }
        World { _temp: temp, root }
    }

    fn path(&self, relative: &str) -> String {
        self.root.join(relative).to_str().unwrap().to_owned()
    }

    fn put(&self, relative: &str, text: &str) {
        let file = self.root.join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn next_app(&self, name: &str) -> String {
        self.put(&format!("work/{name}/package.json"), NEXT_PACKAGE);
        self.path(&format!("work/{name}"))
    }

    fn registry(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.root.join("registry.json")).unwrap()).unwrap()
    }

    /// 세계의 파일과 링크(경로 → 내용)
    fn tree(&self) -> BTreeMap<String, String> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
                if kind.is_dir() {
                    walk(root, &path, out);
                } else if kind.is_symlink() {
                    out.insert(relative, format!("링크 → {}", std::fs::read_link(&path).unwrap().display()));
                } else if kind.is_file() {
                    out.insert(relative, String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned());
                } else {
                    out.insert(relative, "특수 파일".to_owned());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.root, &self.root, &mut out);
        out
    }

    async fn start(&self) -> Engine {
        self.start_with(&[]).await
    }

    /// `extra`의 값이 빈 글자면 그 변수를 뺀다
    async fn start_with(&self, extra: &[(&str, &str)]) -> Engine {
        let mut pairs: BTreeMap<String, String> = [("HOME", "home"), ("JANGSEUNG_PROJECTS_DIR", "projects"), ("JANGSEUNG_PROJECT_REGISTRY", "registry.json"), ("JANGSEUNG_PROJECTS_STATE_DIR", "state"), ("JANGSEUNG_LOCAL_TOKEN_FILE", "token/local")]
            .into_iter()
            .map(|(key, place)| (key.to_owned(), self.path(place)))
            .collect();
        let token_file = jangseung_server::engine::local_token::create(&Env::from_pairs(pairs.clone())).unwrap();
        for (key, value) in extra {
            if value.is_empty() {
                pairs.remove(*key);
            } else {
                pairs.insert((*key).to_owned(), (*value).to_owned());
            }
        }
        let app = Arc::new(EngineApp::new(self.root.join("sessions"), Env::from_pairs(pairs.clone())));
        // 인증 판단은 늘 원래 설정으로 한다: 라우트의 검사만 본다
        let mut gate = pairs;
        gate.remove("JANGSEUNG_AUTH");
        let router = engine_router(app, AuthGate::with_env(Env::from_pairs(gate)));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (stop, stopped) = oneshot::channel::<()>();
        tokio::spawn(async move {
            serve(listener, router, async {
                let _ = stopped.await;
            })
            .await;
        });
        Engine { port, token: std::fs::read_to_string(token_file).unwrap().trim_end().to_owned(), _stop: stop }
    }
}

struct Engine {
    port: u16,
    token: String,
    _stop: oneshot::Sender<()>,
}

impl Engine {
    fn text(&self, method: &str, target: &str, body: Option<&str>) -> String {
        let body = body.map(|body| format!("Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())).unwrap_or_else(|| "\r\n".to_owned());
        format!("{method} {target} HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\nConnection: close\r\n{body}", self.token)
    }

    async fn send(&self, method: &str, target: &str, body: Option<&str>) -> (u16, Value) {
        let response: RawResponse = raw_request(self.port, &self.text(method, target, body)).await;
        (response.status(), serde_json::from_slice(&response.body).unwrap_or(Value::Null))
    }

    async fn get(&self, target: &str) -> (u16, Value) {
        self.send("GET", target, None).await
    }

    async fn open(&self, folder: &str) -> (u16, Value) {
        self.send("POST", "/api/projects/open", Some(&json!({ "path": folder, "apply": true }).to_string())).await
    }

    async fn relink(&self, id: &str, folder: &str) -> (u16, Value) {
        self.send("POST", &format!("/api/projects/{id}/relink"), Some(&json!({ "path": folder }).to_string())).await
    }
}

fn error(answer: &(u16, Value)) -> &str {
    answer.1["error"].as_str().unwrap_or_default()
}

// ───────────────────────── 만들 파일의 자리 ─────────────────────────

#[tokio::test]
async fn 만들_파일의_자리가_링크면_아무것도_쓰지_않고_거절한다() {
    // (링크의 이름, 가리키는 곳이 있는가). 끊긴 studio.yaml 링크는 "아직 없는 파일"로 보인다
    for (name, exists) in [("compose.b-studio.yaml", true), ("compose.b-studio.yaml", false), ("Dockerfile.b-studio", true), ("Dockerfile.b-studio", false), ("studio.yaml", false)] {
        let world = World::new();
        let folder = world.next_app("shop");
        if exists {
            world.put("other", "다른 파일");
        }
        symlink(world.root.join("other"), world.root.join("work/shop").join(name)).unwrap();
        let engine = world.start().await;
        let before = world.tree();
        let answer = engine.open(&folder).await;
        assert_eq!((answer.0, error(&answer).starts_with(&format!("{name}이(가) 링크이거나"))), (400, true), "{name} {answer:?}");
        assert!(!error(&answer).contains(world.root.to_str().unwrap()), "{answer:?}");
        assert_eq!(world.tree(), before, "{name}: 디스크가 바뀌었다");
    }
}

/// 하위 폴더가 링크면 서비스로 보지 않으므로 그 안에 `Dockerfile.b-studio`를 쓰지 않는다
#[tokio::test]
async fn 링크로_된_하위_폴더에는_쓰지_않는다() {
    for (link, real) in [("web", None), ("apps/web", None), ("web", Some("api"))] {
        let world = World::new();
        world.next_app("other");
        std::fs::create_dir_all(world.root.join("work/shop/apps")).unwrap();
        symlink(world.root.join("work/other"), world.root.join("work/shop").join(link)).unwrap();
        if let Some(real) = real {
            world.next_app(&format!("shop/{real}"));
        }
        let engine = world.start().await;
        let answer = engine.open(&world.path("work/shop")).await;
        assert_eq!(answer.0, if real.is_some() { 201 } else { 400 }, "{link} {answer:?}");
        assert!(!world.root.join("work/other/Dockerfile.b-studio").exists(), "{link}: 링크 안에 썼다");
        if let Some(real) = real {
            assert!(world.root.join("work/shop").join(real).join("Dockerfile.b-studio").exists());
        }
    }
}

/// 압축 파일로 받은 폴더에는 `.git`도 들어올 수 있다. 무시 목록의 자리가 링크면 사용자의 다른 파일에 줄을 더하게 된다
#[tokio::test]
async fn 무시_목록의_자리가_링크면_쓰지_않고_등록한다() {
    for (place, target, listed) in [(".git/info/exclude", "rc", false), (".git/info/exclude", "none", false), (".git/info", "", false), (".git", "", false), (".git/info/exclude", "done", true)] {
        let world = World::new();
        let folder = world.next_app("shop");
        world.put("outside/rc", "사용자의 다른 파일\n");
        world.put("outside/done", "/studio.yaml\n/compose.b-studio.yaml\nDockerfile.b-studio\n");
        let link = world.root.join("work/shop").join(place);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(world.root.join("outside").join(target), &link).unwrap();
        let engine = world.start().await;
        let outside = |world: &World| world.tree().into_iter().filter(|(name, _)| name.contains("outside")).collect::<Vec<_>>();
        let before = outside(&world);
        assert_eq!(before.len(), 2, "{before:?}");
        let answer = engine.open(&folder).await;
        assert_eq!((answer.0, &answer.1["created"], &answer.1["excluded"]), (201, &json!(true), &json!(listed)), "{place} → {target}: {answer:?}");
        assert_eq!(outside(&world), before, "{place} → {target}: 링크 너머가 바뀌었다");
    }
}

#[tokio::test]
async fn 만들_파일의_자리가_파이프면_멈추지_않고_거절한다() {
    let world = World::new();
    let folder = world.next_app("shop");
    let pipe = std::ffi::CString::new(world.path("work/shop/Dockerfile.b-studio")).unwrap();
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let engine = world.start().await;
    let before = world.tree();
    assert_eq!(engine.open(&folder).await.0, 400);
    assert_eq!(world.tree(), before);
}

#[tokio::test]
async fn 만들_파일의_자리가_폴더면_앞의_파일도_쓰지_않는다() {
    let world = World::new();
    let folder = world.next_app("shop");
    std::fs::create_dir(world.root.join("work/shop/Dockerfile.b-studio")).unwrap();
    let engine = world.start().await;
    let before = world.tree();
    let answer = engine.open(&folder).await;
    assert_eq!((answer.0, error(&answer).starts_with("EISDIR: ")), (400, true), "{answer:?}");
    assert_eq!(world.tree(), before);
}

#[tokio::test]
async fn 다시_잇기도_자리가_링크면_쓰지_않고_등록을_그대로_둔다() {
    let world = World::new();
    let folder = world.next_app("shop");
    world.put("other", "다른 파일");
    symlink(world.root.join("other"), world.root.join("work/shop/compose.b-studio.yaml")).unwrap();
    world.put("registry.json", &json!({ "version": 1, "projects": [{ "id": "shop", "path": world.path("work/old") }] }).to_string());
    let engine = world.start().await;
    let before = world.tree();
    assert_eq!(engine.relink("shop", &folder).await.0, 400);
    assert_eq!(world.tree(), before);
}

// ───────────────────────── 확신할 수 없는 입력은 501이고 아무것도 바꾸지 않는다 ─────────────────────────

#[tokio::test]
async fn 인증_설정을_읽지_못하면_폴더_라우트를_열지_않는다() {
    let world = World::new();
    let folder = world.next_app("shop");
    let engine = world.start_with(&[("JANGSEUNG_AUTH", "nonsense")]).await;
    let before = world.tree();
    assert_eq!(engine.get("/api/folders").await.0, 501);
    assert_eq!(engine.open(&folder).await.0, 501);
    assert_eq!(engine.relink("shop", &folder).await.0, 501);
    assert_eq!(engine.send("DELETE", "/api/projects/shop", None).await.0, 501);
    assert_eq!(world.tree(), before);
}

#[tokio::test]
async fn 자리를_정할_수_없으면_추측하지_않는다() {
    let world = World::new();
    let folder = world.next_app("shop");
    // (바꿀 환경 변수, 폴더 목록·제안의 답). 폴더 목록과 제안은 예제 폴더를 읽지 않는다
    for (extra, folders, propose) in [
        (vec![("JANGSEUNG_PROJECTS_DIR", "")], 200, 200),
        (vec![("JANGSEUNG_PROJECTS_DIR", "projects")], 200, 200),
        (vec![("JANGSEUNG_PROJECT_REGISTRY", "registry.json")], 501, 501),
    ] {
        let engine = world.start_with(&extra).await;
        let before = world.tree();
        assert_eq!(engine.get("/api/projects").await.0, 501, "{extra:?}");
        assert_eq!(engine.get("/api/folders").await.0, folders, "{extra:?}");
        assert_eq!(engine.send("POST", "/api/projects/open", Some(&json!({ "path": folder }).to_string())).await.0, propose, "{extra:?}");
        assert_eq!(engine.open(&folder).await.0, 501, "{extra:?}");
        assert_eq!(world.tree(), before, "{extra:?}");
    }
    // 홈이 상대 경로거나 JS `replace`에서 뜻이 있는 글자가 들면 `~`를 펴지 않는다
    for home in ["home", "/tmp/$&"] {
        let engine = world.start_with(&[("HOME", home)]).await;
        assert_eq!(engine.open("~/shop").await.0, 501, "{home}");
    }
    let engine = world.start_with(&[("HOME", "home")]).await;
    assert_eq!(engine.get("/api/folders").await.0, 501);
}

#[tokio::test]
async fn 읽는_방식이_갈릴_수_있는_요청은_받지_않는다() {
    let world = World::new();
    let folder = world.next_app("shop");
    let engine = world.start().await;
    let before = world.tree();
    let bodies = [
        "null".to_owned(),
        // 짝 없는 서로게이트와 U+FFFD는 같은 글자로 읽힌다: 다른 폴더를 가리킬 수 있다
        format!(r#"{{"path":"{folder}\ud800","apply":true}}"#),
        format!(r#"{{"path":"{folder}","apply":true,"workspace":{{"test":["\ud800"]}}}}"#),
        // 본문 상한(64KiB)을 넘으면 파싱하지 않는다
        format!(r#"{{"path":"{folder}","apply":true,"pad":"{}"}}"#, "x".repeat(64 * 1024)),
    ];
    for body in &bodies {
        let answer = engine.send("POST", "/api/projects/open", Some(body)).await;
        assert_eq!(answer.0, 501, "{}", &body[..body.len().min(80)]);
    }
    assert_eq!(world.tree(), before);
    // 경로는 원문이 정확히 맞을 때만 받는다. 아직 옮기지 않은 라우트도 501이다
    for (method, target) in [
        ("GET", "/api/projects/"),
        ("GET", "/api/folders/"),
        ("GET", "/api/projects/shop"),
        ("DELETE", "/api/projects/%73hop"),
        ("DELETE", "/api/projects/open"),
        ("DELETE", "/api/projects/"),
        ("PUT", "/api/projects/open"),
        ("POST", "/api/projects/open/"),
        ("POST", "/api/projects/../projects/open"),
        ("POST", "/api/projects//relink"),
        ("POST", "/api/folders"),
        ("GET", "/api/projects/shop/token-report"),
        ("GET", "/api/projects/shop/repository/issues"),
        ("GET", "/api/projects/shop/repository/pulls"),
        ("GET", "/api/health/routes"),
    ] {
        assert_eq!(engine.send(method, target, None).await.0, 501, "{method} {target}");
    }
    // 본문이 있는 GET은 Node가 연결을 다르게 다룬다
    assert_eq!(engine.send("GET", "/api/folders", Some("{}")).await.0, 501);
    assert_eq!(engine.send("GET", "/api/projects", Some("{}")).await.0, 501);
}

#[tokio::test]
async fn 폴더_안의_읽을_수_없는_것은_없는_것으로_보지_않는다() {
    let world = World::new();
    let folder = world.next_app("shop");
    let engine = world.start().await;
    // 파이프를 열어 멈추지 않는다
    let pipe = std::ffi::CString::new(world.path("work/shop/requirements.txt")).unwrap();
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let before = world.tree();
    let listed = tokio::time::timeout(Duration::from_secs(10), engine.get(&format!("/api/folders?path={}", world.path("work")))).await.expect("파이프를 열다 멈췄다");
    assert_eq!(listed.0, 501, "{listed:?}");
    std::fs::remove_file(world.root.join("work/shop/requirements.txt")).unwrap();
    // 너무 큰 파일, 예약 글자가 든 폴더 이름
    world.put("work/big/package.json", &" ".repeat(4 * 1024 * 1024 + 1));
    assert_eq!(engine.open(&world.path("work/big")).await.0, 501);
    let odd = world.next_app("a\u{E010}b");
    assert_eq!(engine.open(&odd).await.0, 501);
    assert!(!world.root.join("registry.json").exists());
    assert!(!world.root.join("work/shop/studio.yaml").exists() && before.len() > 1);
    assert_eq!(engine.open(&folder).await.0, 201, "치운 뒤에는 등록한다");
}

#[tokio::test]
async fn 등록_파일을_온전히_읽지_못하면_덮어쓰지_않는다() {
    let world = World::new();
    let folder = world.next_app("shop");
    let engine = world.start().await;
    let nested = format!(r#"{{"projects":[],"x":{}{}}}"#, "[".repeat(5000), "]".repeat(5000));
    let big = format!(r#"{{"projects":[],"x":"{}"}}"#, "x".repeat(4 * 1024 * 1024));
    for text in [&nested, &big] {
        world.put("registry.json", text);
        assert_eq!(engine.open(&folder).await.0, 501);
        assert_eq!(engine.send("DELETE", "/api/projects/shop", None).await.0, 501);
        assert_eq!(&std::fs::read_to_string(world.root.join("registry.json")).unwrap(), text, "등록 파일을 덮어썼다");
        assert!(!world.root.join("work/shop/studio.yaml").exists());
    }
    // 상대 경로로 적은 등록은 Node의 작업 폴더 기준이고, 짝 없는 서로게이트로 적은 경로는 이 읽기가 다른 글자로 읽는다
    for path in ["work/shop", r"/y\udfff"] {
        let text = format!(r#"{{"projects":[{{"id":"odd","path":"{path}"}}]}}"#);
        world.put("registry.json", &text);
        assert_eq!(engine.get("/api/projects").await.0, 501, "{path}");
        assert_eq!(engine.get("/api/folders").await.0, 501, "{path}");
        assert_eq!(engine.open(&folder).await.0, 501, "{path}");
        assert_eq!(engine.send("DELETE", "/api/projects/odd", None).await.0, 501, "{path}");
        assert_eq!(std::fs::read_to_string(world.root.join("registry.json")).unwrap(), text, "{path}");
    }
}

// ───────────────────────── 동시 요청과 끊긴 연결 ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 한꺼번에_열어도_등록이_사라지지_않는다() {
    let world = World::new();
    let engine = Arc::new(world.start().await);
    let folders: Vec<String> = (0..24).map(|at| world.next_app(&format!("p{at}/shop"))).collect();
    let tasks: Vec<_> = folders.iter().cloned().map(|folder| (engine.clone(), folder)).map(|(engine, folder)| tokio::spawn(async move { engine.open(&folder).await })).collect();
    let mut ids = std::collections::BTreeSet::new();
    for task in tasks {
        let answer = task.await.unwrap();
        assert_eq!(answer.0, 201, "{answer:?}");
        ids.insert(answer.1["id"].as_str().unwrap().to_owned());
    }
    assert_eq!(ids.len(), folders.len(), "id가 겹쳤다: {ids:?}");
    let registry = world.registry();
    let entries = registry["projects"].as_array().unwrap();
    assert_eq!(entries.len(), folders.len());
    assert!(entries.iter().all(|entry| entry["generatedHashes"].as_object().is_some_and(|hashes| hashes.len() == 3)), "{registry}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn 한꺼번에_같은_폴더로_다시_이으면_하나만_된다() {
    for round in 0..5 {
        let world = World::new();
        world.put("work/target/studio.yaml", "version: 1\nname: target\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: .\n    port: 3000\n    preview: browser\n");
        world.put("work/target/compose.yaml", "services:\n  app:\n    image: busybox\n");
        let entries: Vec<Value> = (0..16).map(|at| json!({ "id": format!("p{at}"), "path": world.path(&format!("work/gone{at}")) })).collect();
        world.put("registry.json", &json!({ "version": 1, "projects": entries }).to_string());
        let engine = Arc::new(world.start().await);
        let target = world.path("work/target");
        let tasks: Vec<_> = (0..16).map(|at| (engine.clone(), target.clone(), at)).map(|(engine, target, at)| tokio::spawn(async move { engine.relink(&format!("p{at}"), &target).await })).collect();
        let mut done = 0;
        for task in tasks {
            let answer = task.await.unwrap();
            assert!(matches!(answer.0, 200 | 409), "{answer:?}");
            done += usize::from(answer.0 == 200);
        }
        let owners = world.registry()["projects"].as_array().unwrap().iter().filter(|entry| entry["path"] == target.as_str()).count();
        assert_eq!((done, owners), (1, 1), "{round}번째: 한 폴더를 여러 프로젝트가 가졌다");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn 손님이_연결을_끊어도_등록을_끝까지_한다() {
    let world = World::new();
    let engine = world.start().await;
    let folders: Vec<String> = (0..20).map(|at| world.next_app(&format!("cut{at}"))).collect();
    for folder in &folders {
        let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
        stream.write_all(engine.text("POST", "/api/projects/open", Some(&json!({ "path": folder, "apply": true }).to_string())).as_bytes()).await.unwrap();
        // 폴더에 쓰기 시작한 것을 보고 끊는다
        let spec = Path::new(folder).join("studio.yaml");
        while !spec.exists() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        drop(stream);
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let done = world.root.join("registry.json").exists() && world.registry()["projects"].as_array().unwrap().iter().filter(|entry| entry["generatedHashes"].is_object()).count() == folders.len();
        if done {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "파일만 쓰고 등록하지 않은 폴더가 있다");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ───────────────────────── 정렬 ─────────────────────────

#[test]
fn 폴더_이름의_순서는_node의_한국어_정렬과_같다() {
    let vectors: Value = serde_json::from_str(include_str!("vectors/folder-order-vectors.json")).unwrap();
    let names = |key: &str| vectors[key].as_array().unwrap().iter().map(|name| name.as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let mut sorted = names("input");
    assert!(sorted.len() >= 600);
    let order = jangseung_server::engine::folders::korean_order().unwrap();
    sorted.sort_by(|a, b| order(a, b));
    assert_eq!(sorted, names("sorted"));
}
