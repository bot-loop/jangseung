//! `--engine rust`의 내 폴더 방식 세션 켜기와 켠 뒤 폴더 변경 알림(`relayChanges`, #1883 조각 3)을 실제 소켓으로 본다.
//! 내 폴더 방식은 사용자 폴더에서 바로 일한다. 켠 뒤 파일 감시가 사용자 폴더에서 만들거나 지운 경로를 서비스 컨테이너 안 명령으로 개발 서버에 알리고 `log` 이벤트를 낸다
//! (Node `watchFiles`·`relayChanges`, `apps/studio/lib/server/sessions.ts`, 컨테이너 쪽은 `packages/sandbox/src/docker/compose-provider.ts`의 `relayChanges`).
//! 모든 폴더(홈·세션 저장소·사용자 폴더·임시 폴더)는 임시 폴더다. 진짜 docker·모델·CLI는 쓰지 않는다: `docker`·`claude`는 가짜 스크립트다.
//! 가짜 docker는 켜기 벡터의 것(`vectors/boot-fake-docker.sh`)이고, 알림 명령(`exec -T app sh -c <알림 스크립트> sh <인자…>`)에는 받은 `m:`·`n:` 인자를 그대로 "알렸다"고 출력한다.
mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{raw_request, RawResponse};
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{BootOptions, ReadinessOverride};
use jangseung_server::engine::serve::EngineApp;
use jangseung_server::proxy::{engine_router, serve, AuthGate};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const BASE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");

const STUDIO_YAML: &str = "version: 1\nname: demo\nworkflow:\n  required: [implement, checkpoint]\nservices:\n  app:\n    source: managed\n    template: nextjs\n    path: app\n    port: 3000\n    preview: browser\n    ready: { path: /, timeoutSeconds: 20 }\n";
const COMPOSE_YAML: &str = "services:\n  app:\n    image: busybox:1.37\n    command: [\"sleep\", \"3600\"]\n";
const INSPECT: &str = "[{\"Id\":\"c1\",\"Name\":\"/c1\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"app\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]},{\"Id\":\"c2\",\"Name\":\"/c2\",\"Config\":{\"Labels\":{\"com.docker.compose.service\":\"b-studio-edge\"}},\"HostConfig\":{\"NetworkMode\":\"@ID@_b-studio-sandbox\",\"Memory\":0,\"NanoCpus\":0},\"NetworkSettings\":{\"Networks\":{\"@ID@_b-studio-sandbox\":{}}},\"State\":{\"Status\":\"running\",\"ExitCode\":0,\"OOMKilled\":false,\"StartedAt\":\"2026-12-01T00:00:00Z\"},\"RestartCount\":0,\"Mounts\":[]}]";
const CONFIG: &str = "{\"name\":\"x\",\"services\":{\"app\":{}}}";
const LOCAL: &str = r#"{"projectId":"demo","workspace":"local"}"#;
const COPY: &str = r#"{"projectId":"demo"}"#;
const LOG_HEAD: &str = "[jangseung] 폴더에서 만들거나 지운 경로를 개발 서버에 알렸습니다: ";

/// 알림 명령을 흉내 내는 셸 조각(가짜 docker가 `exec.app` 호출 안에서 읽는다). 알림 스크립트가 든 호출만 받는다:
/// `relay.hang`이 있으면 끝나지 않고 멈춰 있고(번호를 `relay.pid`에 남긴다), 아니면 받은 `m:`·`n:` 인자를 한 줄씩 "알렸다"고 출력한다.
/// 켜기의 프로세스 읽기(`exec -T app …`)는 그대로 지나간다
const RELAY_FRAGMENT: &str = "case \"$*\" in
  *b-studio-relay-*)
    if [ -f \"$D/relay.hang\" ]; then echo $$ > \"$D/relay.pid\"; exec sleep 600; fi
    for a do case \"$a\" in m:*|n:*) printf '%s\\n' \"$a\" ;; esac; done
    exit 0
    ;;
esac
";

fn success_answers() -> Vec<(String, String)> {
    let pairs: [(&str, &str); 9] = [
        ("config.out", CONFIG),
        ("list.out", "c1\nc2\n"),
        ("inspect.out", INSPECT),
        ("statslist.out", "c1\nc2\n"),
        ("stats.out", "{\"Name\":\"c1\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"1kB / 2kB\"}\n{\"Name\":\"c2\",\"CPUPerc\":\"0.50%\",\"MemUsage\":\"10MiB / 1GiB\",\"NetIO\":\"2.5kB / 3kB\"}\n"),
        ("state.app.out", "{\"Service\":\"app\",\"State\":\"running\"}\n"),
        ("port.20000.out", "0.0.0.0:@HTTP@\n"),
        ("exec.app.out", "20 500 sleep 100\n3 40 sh\n"),
        ("exec.app.sh", RELAY_FRAGMENT),
    ];
    pairs.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())).collect()
}

fn with(mut answers: Vec<(String, String)>, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    for (name, text) in extra {
        answers.retain(|(existing, _)| existing != name);
        answers.push(((*name).to_owned(), (*text).to_owned()));
    }
    answers
}

/// 켠 뒤 알림이 읽는 compose 설정: `app`이 사용자 폴더를 `/project`에 바인드 마운트한다(Node가 `compose config --format json`으로 읽는 모양)
fn relay_config(user_dir: &Path) -> String {
    json!({ "name": "x", "services": { "app": { "volumes": [{ "type": "bind", "source": user_dir, "target": "/project" }] } } }).to_string()
}

struct World {
    _temp: tempfile::TempDir,
    _outside: tempfile::TempDir,
    root: PathBuf,
    sessions: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    bin: PathBuf,
    /// 사용자 폴더 밖의 폴더(링크가 가리킨다)
    outside: PathBuf,
    http_port: u16,
}

impl World {
    async fn new() -> Self {
        let temp = common::short_dir();
        let outside_temp = common::short_dir();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let outside = std::fs::canonicalize(outside_temp.path()).unwrap();
        let (sessions, home, projects, bin) = (root.join("sessions"), root.join("home"), root.join("projects"), root.join("bin"));
        for dir in [&sessions, &home, &projects, &bin.join("ans"), &root.join("tmp"), &root.join("gateway")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        common::write_executable(&bin.join("docker"), BASE_DOCKER);
        common::write_executable(&bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = listener.local_addr().unwrap().port();
        let status = Arc::new(AtomicU16::new(200));
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let status = status.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buffer = [0u8; 1024];
                    let _ = stream.read(&mut buffer).await;
                    let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").as_bytes()).await;
                });
            }
        });
        let world = World { _temp: temp, _outside: outside_temp, root, sessions, home, projects, bin, outside, http_port };
        let dir = world.user_dir();
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::write(dir.join("studio.yaml"), STUDIO_YAML).unwrap();
        std::fs::write(dir.join("compose.yaml"), COMPOSE_YAML).unwrap();
        std::fs::write(dir.join("app/readme.txt"), "데모\n").unwrap();
        std::fs::write(world.outside.join("o.txt"), "밖\n").unwrap();
        world.reset_docker();
        world
    }

    /// 사용자의 프로젝트 폴더(내 폴더 방식의 작업 폴더)
    fn user_dir(&self) -> PathBuf {
        self.projects.join("demo")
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
            // 내 폴더 방식은 인증을 끈 개인 PC에서만 쓴다
            ("JANGSEUNG_AUTH".to_owned(), "none".to_owned()),
        ]
    }

    /// 자식 프로세스가 보는 프로세스 환경. **안전장치**: 설정 위치가 이 시험의 임시 폴더(`/tmp` 아래) 밖이면 멈춘다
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
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        ]
    }

    /// 호출 기록·번호표·멈춘 호출의 흔적을 지운다(답은 그대로)
    fn reset_docker(&self) {
        let _ = std::fs::remove_file(self.bin.join("calls.log"));
        let _ = std::fs::remove_file(self.bin.join("hang.pid"));
        for entry in std::fs::read_dir(&self.bin).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("n.") {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(self.bin.join("http.port"), self.http_port.to_string()).unwrap();
    }

    fn answers(&self, answers: &[(String, String)]) {
        let dir = self.bin.join("ans");
        for entry in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, text) in answers {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    /// 지금까지의 docker 호출(인자 배열)
    fn calls(&self) -> Vec<Vec<String>> {
        let text = std::fs::read_to_string(self.bin.join("calls.log")).unwrap_or_default();
        text.lines()
            .filter(|line| !line.is_empty())
            .map(|line| {
                let (args, _) = line.split_once('\x1d').unwrap_or((line, ""));
                let mut items: Vec<String> = args.split('\x1f').map(|item| item.replace('\x1e', "\n")).collect();
                items.pop();
                items
            })
            .collect()
    }

    /// 알림 명령(`exec … sh -c <알림 스크립트> sh <인자…>`)마다 (서비스, 위치 인자들)
    fn relay_calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls()
            .into_iter()
            .filter(|call| call.iter().any(|arg| arg.contains("b-studio-relay-")))
            .map(|call| {
                let exec = call.iter().position(|arg| arg == "exec").expect("exec");
                assert_eq!(&call[exec..exec + 2], ["exec", "-T"], "{call:?}");
                let service = call[exec + 2].clone();
                assert_eq!(&call[exec + 3..exec + 5], ["sh", "-c"], "{call:?}");
                assert!(call[exec + 5].starts_with("status=0\nfor arg do\n"), "{call:?}");
                assert_eq!(call[exec + 6], "sh", "{call:?}");
                (service, call[exec + 7..].to_vec())
            })
            .collect()
    }

    /// 알림 명령으로 넘긴 위치 인자 전부(정렬)
    fn relayed_args(&self) -> Vec<String> {
        let mut args: Vec<String> = self.relay_calls().into_iter().flat_map(|(_, args)| args).collect();
        args.sort();
        args
    }

    /// `compose … config --format json` 호출 수
    fn config_calls(&self) -> usize {
        self.calls().iter().filter(|call| call.iter().any(|arg| arg == "config")).count()
    }

    fn stored(&self, id: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.sessions.join(format!("demo-{id}/.git/b-studio/session.json"))).unwrap()).unwrap()
    }

    fn flag(&self, name: &str) {
        std::fs::write(self.bin.join(name), "").unwrap();
    }

    fn pid_of(&self, name: &str) -> Option<u32> {
        std::fs::read_to_string(self.bin.join(name)).ok().and_then(|text| text.trim().parse().ok())
    }
}

/// 폴더의 지문(경로 → 종류와 내용): 링크는 링크 글자, 폴더는 빈 값. 바뀌지 않았는지 견준다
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

fn pid_alive(pid: u32) -> bool {
    std::process::Command::new("kill").arg("-0").arg(pid.to_string()).stderr(std::process::Stdio::null()).status().map(|status| status.success()).unwrap_or(false)
}

struct Engine {
    port: u16,
    token: String,
    app: Arc<EngineApp>,
    _stop: oneshot::Sender<()>,
}

#[derive(Default)]
struct Opts {
    /// 파일 감시가 변경을 묶는 시간(비면 시험용 150밀리초)
    file_debounce: Option<Duration>,
    relay_panic: bool,
}

async fn start(world: &World) -> Engine {
    start_with(world, Opts::default()).await
}

async fn start_with(world: &World, opts: Opts) -> Engine {
    std::env::set_var("TMPDIR", world.root.join("tmp"));
    let pairs = world.env();
    let env = Env::from_pairs(pairs.clone());
    let token_file = jangseung_server::engine::local_token::create(&env).unwrap();
    let token = std::fs::read_to_string(token_file).unwrap().trim_end().to_string();
    let options = BootOptions {
        dependency_poll_ms: 20,
        usage_interval: Duration::from_millis(200),
        file_poll: Duration::from_millis(50),
        file_debounce: opts.file_debounce.unwrap_or(Duration::from_millis(150)),
        readiness: ReadinessOverride { interval_ms: Some(50.0), ..ReadinessOverride::default() },
        ..BootOptions::default()
    };
    let mut app = EngineApp::new(world.sessions.clone(), env).with_docker_bin(world.bin.join("docker").to_str().unwrap()).with_process_env(world.process_env()).with_boot_options(options);
    if opts.relay_panic {
        app = app.with_relay_panic();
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

fn json_of(response: &RawResponse) -> Value {
    serde_json::from_slice(&response.body).unwrap_or_else(|error| panic!("JSON이 아닙니다({error}): {}", String::from_utf8_lossy(&response.body)))
}

fn text(response: &RawResponse) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

async fn snapshot(engine: &Engine, id: &str) -> Value {
    let response = send(engine, "GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(response.status(), 200, "{}", text(&response));
    json_of(&response)
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..800 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("기다리던 일이 일어나지 않았습니다: {what}");
}

/// 세션을 만들고(만들 때의 docker 호출은 지운다) 켜기용 답을 놓는다
async fn make_session(world: &World, engine: &Engine, body: &str) -> String {
    world.answers(&success_answers());
    let response = send(engine, "POST", "/api/sessions", Some(body)).await;
    assert_eq!(response.status(), 201, "{}", text(&response));
    let id = json_of(&response)["id"].as_str().unwrap().to_owned();
    let sandbox = world.stored(&id)["sandbox"]["id"].as_str().unwrap().to_owned();
    std::fs::write(world.bin.join("sandbox.id"), &sandbox).unwrap();
    world.reset_docker();
    id
}

struct EventTap {
    got: Arc<Mutex<Vec<u8>>>,
    task: tokio::task::JoinHandle<()>,
}

impl EventTap {
    async fn open(engine: &Engine, id: &str) -> EventTap {
        let mut stream = TcpStream::connect(("127.0.0.1", engine.port)).await.unwrap();
        stream.write_all(format!("GET /api/sessions/{id}/events HTTP/1.1\r\nHost: localhost:3000\r\nCookie: b_studio_local={}\r\n\r\n", engine.token).as_bytes()).await.unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let sink = got.clone();
        let task = tokio::spawn(async move {
            let mut chunk = [0u8; 8192];
            loop {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => sink.lock().unwrap().extend_from_slice(&chunk[..n]),
                }
            }
        });
        let tap = EventTap { got, task };
        wait_until("되감기 열의 끝", || tap.frames().iter().any(|frame| frame["type"] == "snapshot_sync")).await;
        tap
    }

    fn frames(&self) -> Vec<Value> {
        let text = String::from_utf8_lossy(&self.got.lock().unwrap()).into_owned();
        text.lines().filter_map(|line| line.strip_prefix("data: ")).filter_map(|data| serde_json::from_str(data).ok()).collect()
    }

    fn after_sync(&self) -> Vec<Value> {
        let frames = self.frames();
        let at = frames.iter().position(|frame| frame["type"] == "snapshot_sync").expect("snapshot_sync");
        frames[at + 1..].to_vec()
    }

    /// 알림 `log` 이벤트(서비스 로그 줄은 가짜 docker가 내지 않는다)
    fn relay_logs(&self) -> Vec<Value> {
        self.after_sync().into_iter().filter(|frame| frame["type"] == "log" && frame["text"].as_str().is_some_and(|text| text.starts_with(LOG_HEAD))).collect()
    }

    fn files_changed(&self) -> usize {
        self.after_sync().iter().filter(|frame| frame["type"] == "files_changed").count()
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// 켜고 202·ready와 켠 뒤 감시의 첫 docker 호출까지 기다린다(그 뒤의 docker 호출 수를 견줄 수 있게)
async fn boot_ready(world: &World, engine: &Engine, id: &str) {
    let response = send(engine, "POST", &format!("/api/sessions/{id}/boot"), None).await;
    assert_eq!(response.status(), 202, "{}", text(&response));
    for _ in 0..800 {
        let follow = world.calls().iter().any(|call| call.iter().any(|arg| arg == "logs") && call.iter().any(|arg| arg == "--follow"));
        if follow && snapshot(engine, id).await["usage"].is_object() {
            assert_eq!(engine.app.file_watch_running(id), Some(true));
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("켠 뒤 감시의 첫 docker 호출을 기다리다 시간이 지났습니다: {:?}", world.calls());
}

/// 켠 뒤 알림이 읽을 compose 설정을 놓는다(켜기의 `.git` 가림 확인이 이 마운트를 보지 않게 켠 다음에 놓는다)
fn relay_answers(world: &World, extra: &[(&str, &str)]) {
    let config = relay_config(&world.user_dir());
    let mut pairs: Vec<(&str, &str)> = vec![("config.out", config.as_str())];
    pairs.extend_from_slice(extra);
    world.answers(&with(success_answers(), &pairs));
}

fn log_text(paths: &[&str]) -> String {
    format!("{LOG_HEAD}{}", paths.join(", "))
}

// ───────────────────────── 켜기 ─────────────────────────

#[tokio::test]
async fn 내_폴더_세션을_켜면_ready가_되고_사용자_폴더와_사용자_git은_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let dir = world.user_dir();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "사용자 커밋"]);
    std::fs::write(dir.join("app/untracked.txt"), "추적 안 됨\n").unwrap();
    let engine = start(&world).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let before = tree_of(&dir);
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;

    let shot = snapshot(&engine, &id).await;
    assert_eq!(shot["status"], "ready");
    assert_eq!(shot["workspace"], "local");
    assert_eq!(shot["workDir"], dir.to_str().unwrap());
    assert!(tap.after_sync().iter().any(|frame| frame["type"] == "status" && frame["status"] == "ready"), "{:?}", tap.after_sync());
    // 켜기는 사용자 폴더(추적 안 된 파일·사용자 `.git` 포함)를 바이트까지 건드리지 않는다
    assert_eq!(tree_of(&dir), before);
    // 사용자 폴더에 아무것도 만들지 않았으면 알림도 없다(켜기 직전 모습을 감시가 먼저 잡는다)
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(tap.files_changed(), 0, "{:?}", tap.after_sync());
    assert!(world.relay_calls().is_empty());
}

// ───────────────────────── 폴더 변경 알림 ─────────────────────────

#[tokio::test]
async fn 사용자_폴더에서_만든_파일은_부모_폴더를_알리고_log_이벤트를_낸다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    relay_answers(&world, &[]);
    // 내용만 바꾼 파일(같은 파일, Node의 `change` 알림)은 파일 변경만 알리고 개발 서버에는 알리지 않는다
    std::fs::write(world.user_dir().join("app/readme.txt"), "내용만 바뀐 데모\n").unwrap();
    wait_until("내용 변경 알림", || tap.files_changed() >= 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(world.relay_calls().is_empty(), "{:?}", world.relay_calls());
    let configs_before = world.config_calls();
    let calls_before = world.calls().len();

    std::fs::write(world.user_dir().join("app/new file.txt"), "새 파일\n").unwrap();
    wait_until("알림 log 이벤트", || !tap.relay_logs().is_empty()).await;

    // 컨테이너 안 명령: 서비스 `app`에서 마운트 안 경로의 부모 폴더를 위치 인자 하나로 넘긴다(셸 문자열에 끼워 넣지 않는다)
    assert_eq!(world.relay_calls(), vec![("app".to_owned(), vec!["n:/project/app".to_owned()])]);
    let relay = world.calls().into_iter().find(|call| call.iter().any(|arg| arg.contains("b-studio-relay-"))).unwrap();
    let sandbox = std::fs::read_to_string(world.bin.join("sandbox.id")).unwrap();
    assert_eq!(&relay[..3], ["compose", "--project-name", sandbox.as_str()], "{relay:?}");
    // compose 설정은 알림을 처음 할 때 한 번 읽는다(Node는 `compose … config --format json`, 덮어쓰기 파일 포함)
    assert_eq!(world.config_calls(), configs_before + 1);
    let config = world.calls()[calls_before..].iter().find(|call| call.iter().any(|arg| arg == "config")).cloned().unwrap();
    assert_eq!(&config[config.len() - 3..], ["config", "--format", "json"], "{config:?}");
    assert_eq!(config.iter().filter(|arg| *arg == "--file").count(), 2, "{config:?}");
    // `log` 이벤트: Node의 `{ type: 'log', service, text, at }`(키 순서까지)
    let logs = tap.relay_logs();
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert_eq!(logs[0]["service"], "app");
    assert_eq!(logs[0]["text"], log_text(&["app/new file.txt"]));
    assert_eq!(logs[0].as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(), ["type", "service", "text", "at"]);
    // 파일 변경 알림이 먼저다(Node: `files_changed`를 낸 뒤 알린다)
    let events = tap.after_sync();
    let changed = events.iter().position(|frame| frame["type"] == "files_changed").unwrap();
    let logged = events.iter().position(|frame| frame["type"] == "log" && frame["text"].as_str().is_some_and(|text| text.starts_with(LOG_HEAD))).unwrap();
    assert!(changed < logged, "{events:?}");

    // 두 번째 알림은 설정을 다시 읽지 않는다
    std::fs::remove_file(world.user_dir().join("app/readme.txt")).unwrap();
    wait_until("두 번째 알림", || tap.relay_logs().len() >= 2).await;
    assert_eq!(tap.relay_logs()[1]["text"], log_text(&["app/readme.txt"]));
    assert_eq!(world.config_calls(), configs_before + 1);
    // 알림 log 이벤트는 기록에 쌓인다(되감기 열에 남는다)
    let replay = EventTap::open(&engine, &id).await;
    assert_eq!(replay.frames().iter().filter(|frame| frame["type"] == "log" && frame["text"].as_str().is_some_and(|text| text.starts_with(LOG_HEAD))).count(), 2);
}

#[tokio::test]
async fn 새_폴더는_옮기기로_알리고_이상한_이름도_인자_하나로_넘긴다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    // 묶는 시간을 길게 두어 아래 폴더들이 한 창에 든다(나뉘어도 아래 확인은 모든 알림을 합쳐 본다)
    let engine = start_with(&world, Opts { file_debounce: Some(Duration::from_millis(600)), ..Opts::default() }).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    relay_answers(&world, &[]);
    let names = ["a b", "q\"'$(x)`y`", "-dash", "nl\nname", "세미;콜론"];
    for name in names {
        std::fs::create_dir(world.user_dir().join("app").join(name)).unwrap();
    }
    wait_until("알림 다섯", || world.relayed_args().len() >= names.len()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut expected: Vec<String> = names.iter().map(|name| format!("m:/project/app/{name}")).collect();
    expected.sort();
    assert_eq!(world.relayed_args(), expected);
    // 줄바꿈이 든 경로는 출력 줄이 쪼개져 알린 것으로 세지 않는다(Node와 같은 판정). 나머지는 log에 실린다
    let logged: Vec<String> = tap.relay_logs().iter().flat_map(|log| log["text"].as_str().unwrap().strip_prefix(LOG_HEAD).unwrap().split(", ").map(str::to_owned).collect::<Vec<_>>()).collect();
    let mut logged_sorted = logged.clone();
    logged_sorted.sort();
    let mut want: Vec<String> = names.iter().filter(|name| !name.contains('\n')).map(|name| format!("app/{name}")).collect();
    want.sort();
    assert_eq!(logged_sorted, want, "{:?}", tap.relay_logs());
    // 사용자 폴더 안의 이름이 그대로다(알림이 사용자 폴더를 바꾸지 않는다)
    for name in names {
        assert!(world.user_dir().join("app").join(name).is_dir(), "{name:?}");
    }
}

#[tokio::test]
async fn 숨기는_경로와_링크_너머는_알리지_않고_새_링크는_링크_자체만_알린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let dir = world.user_dir();
    // 사용자 폴더 안에서 밖을 가리키는 링크(만들기 전부터 있다)
    std::os::unix::fs::symlink(&world.outside, dir.join("app/out")).unwrap();
    let engine = start(&world).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    relay_answers(&world, &[]);
    let outside_before = tree_of(&world.outside);

    // 링크 너머(사용자 폴더 밖)의 변경, 숨기는 경로의 변경은 알리지도 감시하지도 않는다
    std::fs::write(world.outside.join("new-outside.txt"), "밖의 새 파일\n").unwrap();
    std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
    std::fs::write(dir.join("node_modules/pkg/index.js"), "x").unwrap();
    std::fs::write(dir.join(".env"), "SECRET=1\n").unwrap();
    std::fs::create_dir_all(dir.join("app/.next")).unwrap();
    std::fs::write(dir.join("app/.next/x"), "x").unwrap();
    // 사용자 저장소의 `.git` 안(사용자가 IDE에서 커밋하면 바뀌는 곳)도 감시하지도 알리지도 않는다
    std::fs::create_dir_all(dir.join(".git/objects/ab")).unwrap();
    std::fs::write(dir.join(".git/objects/ab/cdef"), "x").unwrap();
    std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(tap.files_changed(), 0, "{:?}", tap.after_sync());
    assert!(world.relay_calls().is_empty(), "{:?}", world.relay_calls());

    // 새 링크(폴더를 가리킨다)는 링크 자체만 본다: 너머를 따라가 폴더로 보지 않고 부모 폴더를 알린다
    std::os::unix::fs::symlink(&world.outside, dir.join("app/link2")).unwrap();
    wait_until("새 링크 알림", || !tap.relay_logs().is_empty()).await;
    assert_eq!(world.relayed_args(), ["n:/project/app"]);
    assert_eq!(tap.relay_logs()[0]["text"], log_text(&["app/link2"]));
    // 링크 너머는 그대로다(우리가 쓴 파일 말고)
    let mut outside_now = tree_of(&world.outside);
    outside_now.retain(|(name, _)| name != "new-outside.txt");
    assert_eq!(outside_now, outside_before);
}

#[tokio::test]
async fn 같은_폴더를_다시_바꾸면_5초_안에는_다시_알리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    relay_answers(&world, &[]);
    let echo = world.user_dir().join("app/echo");
    std::fs::create_dir(&echo).unwrap();
    wait_until("첫 알림", || !tap.relay_logs().is_empty()).await;
    assert_eq!(world.relayed_args(), ["m:/project/app/echo"]);
    // 옮긴 폴더가 되돌아오는 알림을 다시 옮기지 않는다(Node `RELAY_ECHO_MS`): 같은 경로는 지우거나 다시 만들어도 5초 안에는 건너뛴다
    std::fs::remove_dir(&echo).unwrap();
    wait_until("두 번째 파일 변경", || tap.files_changed() >= 2).await;
    std::fs::create_dir(&echo).unwrap();
    wait_until("세 번째 파일 변경", || tap.files_changed() >= 3).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(world.relay_calls().len(), 1, "{:?}", world.relay_calls());
    // 다른 경로는 알린다
    std::fs::write(world.user_dir().join("app/other.txt"), "x").unwrap();
    wait_until("다른 경로 알림", || tap.relay_logs().len() >= 2).await;
    assert_eq!(tap.relay_logs()[1]["text"], log_text(&["app/other.txt"]));
}

#[tokio::test]
async fn 요청을_처리하는_동안에는_알리지_않고_파일_변경만_알린다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    relay_answers(&world, &[]);
    // 점유(열린 실행)가 있는 동안: Node `session.life.claims.busy`면 건너뛴다(게이트가 서비스를 다시 띄워 반영한다)
    let ticket = engine.app.begin_terminal_run_for_test(&id, "run-1").unwrap();
    std::fs::write(world.user_dir().join("app/busy.txt"), "x").unwrap();
    wait_until("파일 변경", || tap.files_changed() >= 1).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(world.relay_calls().is_empty(), "{:?}", world.relay_calls());
    assert!(tap.relay_logs().is_empty());
    assert!(engine.app.close_terminal_run_for_test(&id, ticket));
    assert!(engine.app.release_claim_for_test(&id, ticket));
    // 점유가 풀린 뒤의 변경은 알린다(건너뛴 경로를 모아 두지 않는다: Node와 같다)
    std::fs::write(world.user_dir().join("app/free.txt"), "x").unwrap();
    wait_until("알림", || !tap.relay_logs().is_empty()).await;
    assert_eq!(tap.relay_logs()[0]["text"], log_text(&["app/free.txt"]));
}

#[tokio::test]
async fn compose_설정을_읽지_못하면_알리지_않고_다음_변경에서_다시_읽는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    relay_answers(&world, &[("config.code", "1"), ("config.err", "config 실패\n")]);
    let configs = world.config_calls();
    std::fs::write(world.user_dir().join("app/one.txt"), "x").unwrap();
    wait_until("설정 읽기", || world.config_calls() > configs).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(world.relay_calls().is_empty());
    assert!(tap.relay_logs().is_empty());
    assert_eq!(snapshot(&engine, &id).await["status"], "ready");
    // 실패한 설정은 기억하지 않는다: 고친 뒤의 변경에서 다시 읽고 알린다
    relay_answers(&world, &[]);
    std::fs::write(world.user_dir().join("app/two.txt"), "x").unwrap();
    wait_until("알림", || !tap.relay_logs().is_empty()).await;
    assert_eq!(world.config_calls(), configs + 2);
    assert_eq!(tap.relay_logs()[0]["text"], log_text(&["app/two.txt"]));
}

#[tokio::test]
async fn 작업_복사본_세션은_알리지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world).await;
    let id = make_session(&world, &engine, COPY).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    let work = std::path::PathBuf::from(snapshot(&engine, &id).await["workDir"].as_str().unwrap());
    relay_answers(&world, &[]);
    let configs = world.config_calls();
    std::fs::write(work.join("app/new.txt"), "x").unwrap();
    std::fs::create_dir(work.join("app/newdir")).unwrap();
    wait_until("파일 변경", || tap.files_changed() >= 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(world.relay_calls().is_empty(), "{:?}", world.relay_calls());
    assert_eq!(world.config_calls(), configs);
    assert!(tap.relay_logs().is_empty());
}

#[tokio::test]
async fn 멈추면_알리지_않고_도는_알림의_docker_자식도_끝나며_사용자_폴더는_그대로다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    relay_answers(&world, &[]);
    world.flag("relay.hang");
    std::fs::write(world.user_dir().join("app/hang.txt"), "x").unwrap();
    wait_until("멈춰 있는 알림", || world.pid_of("relay.pid").is_some()).await;
    let pid = world.pid_of("relay.pid").unwrap();
    assert!(pid_alive(pid));
    let before = tree_of(&world.user_dir());

    let stopped = send(&engine, "DELETE", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(stopped.status(), 200, "{}", text(&stopped));
    assert_eq!(engine.app.file_watch_running(&id), Some(false));
    wait_until("알림 docker 자식이 끝남", || !pid_alive(pid)).await;
    std::fs::write(world.user_dir().join("app/after-stop.txt"), "x").unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(tap.relay_logs().is_empty(), "{:?}", tap.relay_logs());
    assert_eq!(world.relay_calls().len(), 1);
    // 사용자 폴더는 우리가 쓴 파일 말고 그대로다
    let mut now = tree_of(&world.user_dir());
    now.retain(|(name, _)| name != "app/after-stop.txt");
    assert_eq!(now, before);
}

#[tokio::test]
async fn 서버가_종료_신호를_받으면_도는_알림이_끝나고_log를_내지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    relay_answers(&world, &[]);
    world.flag("relay.hang");
    std::fs::write(world.user_dir().join("app/hang.txt"), "x").unwrap();
    wait_until("멈춰 있는 알림", || world.pid_of("relay.pid").is_some()).await;
    let pid = world.pid_of("relay.pid").unwrap();

    engine.app.shutdown();
    wait_until("파일 감시가 끝남", || engine.app.file_watch_running(&id) != Some(true)).await;
    wait_until("알림 docker 자식이 끝남", || !pid_alive(pid)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(tap.relay_logs().is_empty(), "{:?}", tap.relay_logs());
}

#[tokio::test]
async fn 알림이_패닉해도_파일_변경_알림과_세션은_그대로이고_멈추기도_된다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start_with(&world, Opts { relay_panic: true, ..Opts::default() }).await;
    let id = make_session(&world, &engine, LOCAL).await;
    let tap = EventTap::open(&engine, &id).await;
    boot_ready(&world, &engine, &id).await;
    relay_answers(&world, &[]);
    std::fs::write(world.user_dir().join("app/one.txt"), "x").unwrap();
    wait_until("첫 파일 변경", || tap.files_changed() >= 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // 첫 알림만 패닉한다: docker를 부르기 전이라 알린 것이 없다
    assert!(world.relay_calls().is_empty());
    assert_eq!(snapshot(&engine, &id).await["status"], "ready");
    assert_eq!(engine.app.file_watch_running(&id), Some(true));
    // 감시와 알림은 이어 간다
    std::fs::write(world.user_dir().join("app/two.txt"), "x").unwrap();
    wait_until("알림", || !tap.relay_logs().is_empty()).await;
    assert_eq!(tap.relay_logs()[0]["text"], log_text(&["app/two.txt"]));
    let stopped = send(&engine, "DELETE", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(stopped.status(), 200, "{}", text(&stopped));
}

// ───────────────────────── 터미널 열기(ADR-360부터 연다. 성공 길은 engine_terminal_local_open.rs) ─────────────────────────

#[tokio::test]
async fn 켠_내_폴더_세션의_터미널_열기는_내_폴더라서_거절하지_않고_준비에서_멈춰도_아무것도_바꾸지_않는다() {
    let _serial = SERIAL.lock().await;
    let world = World::new().await;
    let engine = start(&world).await;
    let id = make_session(&world, &engine, LOCAL).await;
    boot_ready(&world, &engine, &id).await;
    let before = tree_of(&world.user_dir());
    let calls = world.calls().len();
    let open = send(&engine, "POST", &format!("/api/sessions/{id}/terminal"), Some(r#"{"action":"open","cols":80,"rows":24}"#)).await;
    // 이 세계에는 훅을 돌릴 node가 없어 준비(`host_backend`)에서 501이다. 내 폴더 방식이라서 거절하지는 않는다
    assert_eq!(open.status(), 501, "{}", text(&open));
    assert!(!text(&open).contains("내 폴더"), "{}", text(&open));
    assert_eq!(tree_of(&world.user_dir()), before);
    // 터미널 열기 거절은 docker를 부르지 않는다(켠 뒤 감시의 배경 호출은 사용량 읽기뿐이다)
    let extra: Vec<Vec<String>> = world.calls()[calls..].iter().filter(|call| !call.iter().any(|arg| arg == "stats" || arg == "inspect" || arg == "ps")).cloned().collect();
    assert!(extra.is_empty(), "{extra:?}");
}
