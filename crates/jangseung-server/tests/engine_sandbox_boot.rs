//! 샌드박스 켜기(ADR-264, #1544). 두 가지를 본다.
//!  1. **벡터 차등 시험**: 진짜 TS(`LocalDockerProvider.create` → `LocalDockerSandbox.start`)가 같은 사례를 같은 가짜 docker로 돌려 적어 둔 것
//!     (`vectors/sandbox-boot-vectors.json`, 생성기 `vectors/gen-sandbox-boot-vectors.ts`)과 Rust가 부른 docker 호출 열·서비스 상태 알림 열·결과·오류 글·플랫폼 표시·부팅 네트워크를 견준다.
//!  2. Node와 견줄 수 없는 것: 켜기 전 거름(docker를 한 번도 부르지 않는다), 호출이 버려질 때 자식이 남지 않는 것, 알림을 받는 쪽이 패닉할 때.
//!
//! 정규화(생성기와 같은 규칙, Node 코드를 읽어 정했다): 서비스 이름이 붙는 호출(`port`·`ps --format`·`logs`·`exec -T`)이 이어진 구간은 (구간 종류, 서비스 순서)로 안정 정렬한다
//! (서비스 사이의 준비 확인·기준선은 동시에 도는 `Promise.all`이라 순서가 정해져 있지 않다). 알림은 처음의 `starting`·`off` 묶음 뒤를 서비스 순서로 안정 정렬하고 확인 시각(`at`)을 뺀다.
//! 진짜 docker를 부르지 않는다: `vectors/boot-fake-docker.sh`를 임시 폴더에 둔다. 프로세스 환경을 바꾸는 시험이라 한 번에 하나씩 돈다(`SERIAL`).
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jangseung_guard::js_json::JsValue;
use jangseung_io::container_verify::Cancel;
use jangseung_server::auth::Env;
use jangseung_server::engine::sandbox_boot::{boot_sandbox, is_docker_unreachable, restart_sandbox_service, screen_project, BootError, BootErrorKind, BootEvent, BootOptions, BootRequest, ReadinessOverride, ServicePhase};
use jangseung_server::engine::sandbox_create::{create_sandbox, process_env, CreatedSandbox, SandboxConfig};
use regex::Regex;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const VECTORS: &str = include_str!("vectors/sandbox-boot-vectors.json");
const FAKE_DOCKER: &str = include_str!("vectors/boot-fake-docker.sh");
const EDGE: &str = "b-studio-edge";

struct Lab {
    _temp: tempfile::TempDir,
    root: PathBuf,
    bin: PathBuf,
    base_env: serde_json::Map<String, Value>,
    http_port: u16,
    http_status: Arc<AtomicU16>,
}

impl Lab {
    async fn new(base_env: &serde_json::Map<String, Value>) -> Lab {
        let temp = tempfile::Builder::new().prefix("boot").tempdir_in("/tmp").unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let bin = root.join("bin");
        for dir in ["bin/ans", "tmp", "home", "assets"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let docker = bin.join("docker");
        std::fs::write(&docker, FAKE_DOCKER).unwrap();
        std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
        // 방금 쓴 스크립트를 실행하면 다른 스레드가 띄운 자식이 쓰기 fd를 쥔 채일 때 ETXTBSY가 날 수 있다. 실행될 때까지 기다린 뒤 흔적을 지운다
        for _ in 0..500 {
            match std::process::Command::new(&docker).arg("__probe__").env_clear().output() {
                Err(error) if error.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                Err(error) => panic!("가짜 docker를 실행하지 못했습니다: {error}"),
                Ok(_) => break,
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = listener.local_addr().unwrap().port();
        let http_status = Arc::new(AtomicU16::new(200));
        let status = http_status.clone();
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
        let lab = Lab { _temp: temp, root, bin, base_env: base_env.clone(), http_port, http_status };
        lab.reset_state();
        lab.set_process_env();
        lab
    }

    fn reset_state(&self) {
        let _ = std::fs::remove_file(self.bin.join("calls.log"));
        for entry in std::fs::read_dir(&self.bin).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("n.") {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(self.bin.join("http.port"), self.http_port.to_string()).unwrap();
    }

    fn set_process_env(&self) {
        for (key, _) in std::env::vars_os().collect::<Vec<_>>() {
            std::env::remove_var(key);
        }
        std::env::set_var("PATH", format!("{}:/usr/bin:/bin", self.bin.display()));
        std::env::set_var("HOME", self.root.join("home"));
        std::env::set_var("TMPDIR", self.root.join("tmp"));
        for (key, value) in &self.base_env {
            std::env::set_var(key, value.as_str().unwrap());
        }
    }

    fn config(&self) -> SandboxConfig {
        let pairs = vec![("HOME".to_owned(), self.root.join("home").to_string_lossy().into_owned()), ("TMPDIR".to_owned(), self.root.join("tmp").to_string_lossy().into_owned())];
        SandboxConfig::from_env(&Env::from_pairs(pairs), process_env())
            .unwrap()
            .with_docker_bin(&self.bin.join("docker").to_string_lossy())
            .with_asset_root(&self.root.join("assets").to_string_lossy())
    }

    fn proj(&self) -> PathBuf {
        self.root.join("proj")
    }

    fn write_project(&self, files: &serde_json::Map<String, Value>) {
        for sub in ["tmp", "assets"] {
            clear_dir(&self.root.join(sub));
        }
        let _ = std::fs::remove_dir_all(self.proj());
        std::fs::create_dir_all(self.proj()).unwrap();
        for (name, text) in files {
            std::fs::write(self.proj().join(name), text.as_str().unwrap()).unwrap();
        }
    }

    fn write_answers(&self, answers: &serde_json::Map<String, Value>) {
        let dir = self.bin.join("ans");
        clear_dir(&dir);
        for (name, text) in answers {
            std::fs::write(dir.join(name), text.as_str().unwrap()).unwrap();
        }
    }

    fn raw_calls(&self) -> Vec<(Vec<String>, Vec<String>)> {
        let text = std::fs::read_to_string(self.bin.join("calls.log")).unwrap_or_default();
        text.lines()
            .filter(|line| !line.is_empty())
            .map(|line| {
                let (args, env) = line.split_once('\x1d').unwrap_or((line, ""));
                let split = |part: &str, replace: bool| -> Vec<String> {
                    let mut items: Vec<String> = part.split('\x1f').map(|item| if replace { item.replace('\x1e', "\n") } else { item.to_owned() }).collect();
                    items.pop();
                    items
                };
                (split(args, true), split(env, false))
            })
            .collect()
    }

    fn normalize(&self, text: &str) -> String {
        let cwd = std::env::current_dir().unwrap();
        let mut out = text.replace(self.root.to_str().unwrap(), "<ROOT>").replace(cwd.to_str().unwrap(), "<CWD>");
        out = Regex::new(r"b-studio-[a-z0-9]{6}([^a-z0-9-]|$)").unwrap().replace_all(&out, "<WD>$1").into_owned();
        out = Regex::new(r"studio-[a-z][a-z0-9-]*-[0-9a-f]{6}").unwrap().replace_all(&out, "<ID>").into_owned();
        out.replace(&format!("127.0.0.1:{}", self.http_port), "127.0.0.1:<HTTP>")
    }
}

fn clear_dir(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if std::fs::symlink_metadata(&path).unwrap().is_dir() {
            std::fs::remove_dir_all(path).unwrap();
        } else {
            std::fs::remove_file(path).unwrap();
        }
    }
}

async fn load(lab: &Lab) -> JsValue {
    jangseung_io::spec_load::load_project(lab.proj().to_str().unwrap()).await.unwrap_or_else(|failure| panic!("프로젝트를 읽지 못했습니다: {}", failure.message))
}

fn managed_names(project: &JsValue) -> Vec<String> {
    match project.prop("managed") {
        Some(JsValue::Arr(items)) => items
            .iter()
            .filter_map(|item| match item {
                JsValue::Arr(parts) => parts.first().and_then(JsValue::as_str).map(str::to_owned),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

// ── 정규화(생성기와 같다) ────────────────────────────────────────────────

/// 서비스 이름이 붙는 호출의 (구간 종류, 서비스 순서)
fn tag_of(args: &[String], managed: &[String]) -> Option<(u8, usize)> {
    if args.first().map(String::as_str) != Some("compose") {
        return None;
    }
    let mut i = 1;
    while i < args.len() && ["--project-name", "--project-directory", "--file", "--profile"].contains(&args[i].as_str()) {
        i += 2;
    }
    let rest = &args[i.min(args.len())..];
    let (verb, tail) = rest.split_first()?;
    let last = tail.last().map(String::as_str).unwrap_or("");
    let position = |name: &str| managed.iter().position(|m| m == name).map(|p| p as i64).unwrap_or(-1);
    let index = |value: i64| if value < 0 { 0 } else { value as usize };
    match verb.as_str() {
        "port" => Some((1, last.parse::<i64>().map(|p| index(p - 20000)).unwrap_or(0))),
        "ps" if tail.iter().any(|a| a == "--format") => Some((1, index(position(last)))),
        "logs" => Some((1, if last == EDGE { managed.len() } else { index(position(last)) })),
        "exec" => {
            let at = tail.iter().position(|a| a == "-T").map(|p| p + 1);
            Some((2, index(at.and_then(|p| tail.get(p)).map(|name| position(name)).unwrap_or(-1))))
        }
        _ => None,
    }
}

fn normalize_calls(lab: &Lab, calls: Vec<Vec<String>>, managed: &[String]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut run: Vec<((u8, usize), Vec<String>)> = Vec::new();
    for call in calls {
        let call: Vec<String> = call.iter().map(|arg| lab.normalize(arg)).collect();
        match tag_of(&call, managed) {
            Some(tag) => run.push((tag, call)),
            None => {
                run.sort_by_key(|(tag, _)| *tag);
                out.extend(run.drain(..).map(|(_, call)| call));
                out.push(call);
            }
        }
    }
    run.sort_by_key(|(tag, _)| *tag);
    out.extend(run.into_iter().map(|(_, call)| call));
    out
}

fn event_value(lab: &Lab, event: &BootEvent) -> Value {
    let value = match event {
        BootEvent::Status { service, phase } => match phase {
            ServicePhase::Starting => json!({"kind": "status", "service": service, "phase": "starting"}),
            ServicePhase::Off => json!({"kind": "status", "service": service, "phase": "off"}),
            ServicePhase::Probing { probe_json } => {
                let mut probe: Value = serde_json::from_str(probe_json).unwrap();
                probe.as_object_mut().unwrap().remove("at");
                json!({"kind": "status", "service": service, "phase": "probing", "probe": probe})
            }
            ServicePhase::Ready { container_port, url } => json!({"kind": "status", "service": service, "phase": "ready", "endpoint": {"service": service, "containerPort": *container_port as u64, "url": url}}),
            ServicePhase::Failed { reason } => json!({"kind": "status", "service": service, "phase": "failed", "reason": reason}),
        },
        BootEvent::TransientRetry { service, reason } => json!({"kind": "retry", "service": service, "reason": reason}),
        BootEvent::BootNetwork { json } => json!({"kind": "bootNetwork", "network": serde_json::from_str::<Value>(json).unwrap()}),
    };
    serde_json::from_str(&lab.normalize(&value.to_string())).unwrap()
}

fn normalize_events(events: Vec<Value>, managed: &[String]) -> Vec<Value> {
    let is_head = |event: &Value| event["kind"] == "status" && (event["phase"] == "starting" || event["phase"] == "off");
    let head = if events.len() >= managed.len() && events[..managed.len()].iter().all(is_head) { managed.len() } else { 0 };
    let index = |event: &Value| event["service"].as_str().and_then(|s| managed.iter().position(|m| m == s)).unwrap_or(managed.len());
    let (network, others): (Vec<Value>, Vec<Value>) = events[head..].iter().cloned().partition(|event| event["kind"] == "bootNetwork");
    let mut others = others;
    others.sort_by_key(|event| index(event));
    events[..head].iter().cloned().chain(others).chain(network).collect()
}

// ── 사례 한 번의 실행 ────────────────────────────────────────────────────

struct Run {
    result: Result<Vec<Value>, BootError>,
    events: Vec<Value>,
    calls: Vec<Vec<String>>,
    env: Vec<String>,
    work_dir_kept: bool,
    override_rewritten: bool,
}

async fn run_case(lab: &Lab, case: &Value) -> Run {
    lab.write_project(case["files"].as_object().unwrap());
    lab.http_status.store(case["httpStatus"].as_u64().unwrap() as u16, Ordering::SeqCst);
    lab.reset_state();
    let answers = case["allAnswers"].as_object().unwrap();
    lab.write_answers(&[("config.out".to_owned(), answers["config.out"].clone())].into_iter().collect());
    let project = load(lab).await;
    let managed = managed_names(&project);
    let config = lab.config();
    let mut created = create_sandbox(&config, &project, &[], &[]).await.unwrap_or_else(|error| panic!("만들기 실패: {}", error.message));
    std::fs::write(lab.bin.join("sandbox.id"), &created.id).unwrap();
    lab.reset_state();
    lab.write_answers(answers);
    let override_before = std::fs::read_to_string(&created.override_path).unwrap();

    let cancel = Arc::new(Cancel::default());
    let events: Arc<Mutex<Vec<BootEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let cancel_spec = &case["cancel"];
    if cancel_spec.get("before").is_some() {
        cancel.cancel();
    }
    let watcher = cancel_spec.get("call").map(|call| {
        let (cancel, bin, word) = (cancel.clone(), lab.bin.clone(), call.as_str().unwrap().to_owned());
        tokio::spawn(async move {
            for _ in 0..500 {
                let text = std::fs::read_to_string(bin.join("calls.log")).unwrap_or_default();
                if text.lines().any(|line| line.split('\x1f').any(|arg| arg == word)) {
                    cancel.cancel();
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
    });
    let on_event = cancel_spec.get("service").map(|service| (service.as_str().unwrap().to_owned(), cancel_spec["phase"].as_str().unwrap().to_owned()));

    let request = BootRequest { services: case["services"].as_array().map(|list| list.iter().map(|s| s.as_str().unwrap().to_owned()).collect()) };
    let mut options = BootOptions { dependency_poll_ms: 20, ..BootOptions::default() };
    if let Some(interval) = case["readiness"]["intervalMs"].as_f64() {
        options.readiness = ReadinessOverride { interval_ms: Some(interval), ..ReadinessOverride::default() };
    }
    let (sink_events, sink_cancel) = (events.clone(), cancel.clone());
    let sink = move |event: BootEvent| {
        if let (Some((service, phase)), BootEvent::Status { service: s, phase: p }) = (&on_event, &event) {
            let name = match p {
                ServicePhase::Starting => "starting",
                ServicePhase::Probing { .. } => "probing",
                ServicePhase::Ready { .. } => "ready",
                ServicePhase::Failed { .. } => "failed",
                ServicePhase::Off => "off",
            };
            if s == service && name == phase {
                sink_cancel.cancel();
            }
        }
        sink_events.lock().unwrap().push(event);
    };
    let outcome = boot_sandbox(&config, &mut created, &project, &request, &options, &cancel, &sink).await;
    if let Some(watcher) = watcher {
        let _ = watcher.await;
    }

    let calls = lab.raw_calls();
    let mut env_sets: Vec<Vec<String>> = calls.iter().map(|(_, env)| env.clone()).collect();
    env_sets.dedup();
    let override_after = std::fs::read_to_string(&created.override_path).unwrap_or_default();
    let work_dirs = std::fs::read_dir(lab.root.join("tmp")).unwrap().count();
    let event_values: Vec<Value> = events.lock().unwrap().iter().map(|event| event_value(lab, event)).collect();
    Run {
        result: outcome.map(|success| success.endpoints.iter().map(|e| json!({"service": e.service, "containerPort": e.container_port as u64, "url": lab.normalize(&e.url)})).collect()),
        events: normalize_events(event_values, &managed),
        calls: normalize_calls(lab, calls.into_iter().map(|(args, _)| args).collect(), &managed),
        env: env_sets.into_iter().next().unwrap_or_default(),
        work_dir_kept: work_dirs == 1,
        override_rewritten: override_after != override_before,
    }
}

#[tokio::test]
async fn 진짜_ts와_같은_호출_알림_결과를_낸다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = file["cases"].as_array().unwrap();
    assert!(cases.len() >= 18, "벡터의 사례가 줄었습니다: {}", cases.len());
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let mut failures: Vec<String> = Vec::new();
    let (mut ok_count, mut err_count) = (0, 0);

    for case in cases {
        let name = case["name"].as_str().unwrap();
        let expected = &case["expected"];
        let run = run_case(&lab, case).await;
        let mut fail = |what: String| failures.push(format!("[{name}] {what}"));

        match (expected.get("ok"), &run.result) {
            (Some(want), Ok(have)) => {
                ok_count += 1;
                if want != &Value::Array(have.clone()) {
                    fail(format!("엔드포인트가 다릅니다\n  Node: {want}\n  Rust: {have:?}"));
                }
            }
            (None, Err(error)) => {
                err_count += 1;
                let want = &expected["error"];
                let message = lab.normalize(&error.message);
                if want["message"] != message.as_str() {
                    fail(format!("오류 글이 다릅니다\n  Node: {:?}\n  Rust: {message:?}", want["message"]));
                }
                if want["platform"] != error.platform {
                    fail(format!("플랫폼 표시가 다릅니다: Node {} Rust {}", want["platform"], error.platform));
                }
                // 취소는 Node에서 AbortError(이름이 AbortError)로 나온다
                if (want["name"] == "AbortError") != (error.kind == BootErrorKind::Cancelled) {
                    fail(format!("취소 표시가 다릅니다: Node {} Rust {:?}", want["name"], error.kind));
                }
                if error.kind == BootErrorKind::Unsupported {
                    fail("거름에 걸렸습니다(켜는 길이 있어야 하는 사례)".to_owned());
                }
            }
            (Some(_), Err(error)) => fail(format!("Node는 켰는데 Rust가 실패했습니다: {error:?}")),
            (None, Ok(_)) => fail(format!("Node는 실패했는데({}) Rust가 켰습니다", expected["error"])),
        }
        let want_events: Vec<Value> = expected["events"].as_array().unwrap().clone();
        if want_events != run.events {
            fail(format!("서비스 알림 열이 다릅니다\n  Node: {}\n  Rust: {}", Value::Array(want_events), Value::Array(run.events.clone())));
        }
        if case["ignoreCalls"] != true {
            let want_calls: Vec<Vec<String>> = serde_json::from_value(expected["calls"].clone()).unwrap();
            if want_calls != run.calls {
                let show = |calls: &[Vec<String>]| calls.iter().map(|c| c.join(" ").replace('\n', "|")).collect::<Vec<_>>().join("\n    ");
                fail(format!("docker 호출 열이 다릅니다\n  Node:\n    {}\n  Rust:\n    {}", show(&want_calls), show(&run.calls)));
            }
            let want_env: Vec<String> = serde_json::from_value(expected["env"].clone()).unwrap();
            if want_env != run.env {
                fail(format!("docker에 넘긴 환경이 다릅니다\n  Node: {want_env:?}\n  Rust: {:?}", run.env));
            }
            if run.calls.iter().any(|call| call.iter().any(|arg| arg == "down")) {
                fail("down을 불렀습니다(실패·취소해도 샌드박스를 내리지 않는다)".to_owned());
            }
        }
        if expected["workDirKept"] != run.work_dir_kept {
            fail(format!("작업 폴더가 남았는지 다릅니다: Node {} Rust {}", expected["workDirKept"], run.work_dir_kept));
        }
        if expected["overrideRewritten"] != run.override_rewritten {
            fail(format!("override를 다시 썼는지 다릅니다: Node {} Rust {}", expected["overrideRewritten"], run.override_rewritten));
        }
    }
    assert!(ok_count >= 6 && err_count >= 10, "사례 수가 어긋났습니다: 성공 {ok_count}, 실패 {err_count}");
    assert!(failures.is_empty(), "Node와 다릅니다:\n{}", failures.join("\n"));
}

// ── 켜기 전 거름 ─────────────────────────────────────────────────────────

const WEB: &str = "  web:\n    source: managed\n    template: nextjs\n    path: web\n    port: 3000\n    preview: browser\n";

fn project_files(studio_extra: &str, web_extra: &str, compose: &str) -> serde_json::Map<String, Value> {
    let studio = format!("version: 1\nname: shop\nservices:\n{WEB}{web_extra}{studio_extra}");
    let mut files = serde_json::Map::new();
    files.insert("studio.yaml".into(), Value::String(studio));
    files.insert("compose.yaml".into(), Value::String(compose.to_owned()));
    files
}

const PLAIN_COMPOSE: &str = "services:\n  web:\n    image: busybox:1.37\n";

#[tokio::test]
async fn 켜는_길이_없는_프로젝트_모양은_docker를_부르기_전에_거른다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let shapes: Vec<(&str, serde_json::Map<String, Value>)> = vec![
        (
            "스냅샷",
            project_files("", "    snapshots:\n      - { volume: nm, key: [pnpm-lock.yaml] }\n", "services:\n  web:\n    image: busybox:1.37\n    volumes:\n      - nm:/app/node_modules\nvolumes:\n  nm:\n"),
        ),
        ("공유 볼륨", project_files("", "", "services:\n  web:\n    image: busybox:1.37\n    volumes:\n      - cache:/cache\nvolumes:\n  cache: { external: true, name: b-studio-cache-pnpm }\n")),
        ("databases 선언", project_files("databases:\n  db: { engine: postgres, database: app, user: app }\n", "", "services:\n  web:\n    image: busybox:1.37\n  db:\n    image: postgres:17-alpine\n")),
        ("시크릿 선언", project_files("secrets:\n  API_KEY:\n    services: [web]\n", "", "services:\n  web:\n    image: busybox:1.37\n    environment:\n      API_KEY: \"${API_KEY}\"\n")),
        ("평가 자산 선언", project_files("workflow:\n  evaluationAssets: [seed.json]\n", "", PLAIN_COMPOSE)),
        ("계약 선언", project_files("", "    contract: { extract: /openapi.json }\n", PLAIN_COMPOSE)),
        // 외부 API 선언(사용자 결정 ①, H7b): `call_external_api`를 옮기지 않으므로 켜지 않는다
        ("외부 API 선언", project_files("  pay:\n    source: external\n    baseUrl: https://pay.example.com\n", "", PLAIN_COMPOSE)),
    ];
    for (name, files) in shapes {
        lab.write_project(&files);
        lab.reset_state();
        let project = load(&lab).await;
        let reasons = screen_project(&project, &BootRequest::default()).expect_err(name);
        assert!(!reasons.is_empty(), "{name}");
        // 켜기 본체도 같은 거름을 먼저 지나고, docker를 한 번도 부르지 않는다
        let config = lab.config();
        lab.write_answers(&[("config.out".to_owned(), Value::String("{\"services\":{}}".into()))].into_iter().collect());
        let mut created = match create_sandbox(&config, &project, &[], &[]).await {
            Ok(created) => created,
            Err(error) => {
                // 시크릿·평가 자산은 만들기가 값을 요구해 만들지 못할 수 있다. 그 경우 켜기 본체는 같은 모양의 직접 만든 값으로 시험한다
                panic!("{name}: 만들기 실패 {}", error.message);
            }
        };
        std::fs::write(lab.bin.join("sandbox.id"), &created.id).unwrap();
        lab.reset_state();
        let events = Arc::new(Mutex::new(0usize));
        let counter = events.clone();
        let sink = move |_: BootEvent| *counter.lock().unwrap() += 1;
        let error = boot_sandbox(&config, &mut created, &project, &BootRequest::default(), &BootOptions::default(), &Cancel::default(), &sink).await.unwrap_err();
        assert_eq!(error.kind, BootErrorKind::Unsupported, "{name}: {error:?}");
        assert_eq!(*events.lock().unwrap(), 0, "{name}: 거름에 걸린 켜기가 알림을 냈습니다");
        assert!(lab.raw_calls().is_empty(), "{name}: docker를 불렀습니다: {:?}", lab.raw_calls());
    }
}

#[tokio::test]
async fn 모르는_서비스를_고른_요청은_거르고_알려진_모양은_거르지_않는다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    lab.write_project(&project_files("", "", PLAIN_COMPOSE));
    let project = load(&lab).await;
    assert!(screen_project(&project, &BootRequest::default()).is_ok());
    assert!(screen_project(&project, &BootRequest { services: Some(vec!["web".into()]) }).is_ok());
    assert!(screen_project(&project, &BootRequest { services: Some(vec![]) }).is_ok());
    assert!(screen_project(&project, &BootRequest { services: Some(vec!["ghost".into()]) }).is_err());
    // 모양을 모르는 값은 닫는 쪽이다
    assert!(screen_project(&JsValue::Null, &BootRequest::default()).is_err());
    let odd = jangseung_guard::js_json::parse(r#"{"managed":"x","composeServices":[]}"#).unwrap();
    assert!(screen_project(&odd, &BootRequest::default()).is_err());
    let no_snapshots_field = jangseung_guard::js_json::parse(r#"{"managed":[["web",{"port":3000,"snapshots":"x"}]],"composeServices":["web"],"sharedVolumes":[],"databases":[],"secrets":[],"spec":{"name":"x"}}"#).unwrap();
    assert!(screen_project(&no_snapshots_field, &BootRequest::default()).is_err(), "배열이 아닌 snapshots는 닫는다");
}

#[test]
fn 도커에_닿지_못한_글을_node와_같이_알아본다() {
    for text in [
        "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?",
        "error during connect: Get http://x",
        "the Docker daemon is not running",
        "dial unix /var/run/docker.sock: connect: no such file or directory",
        "x\ndial unix /Users/a/.colima/docker.sock: connect: connection refused",
        "CANNOT CONNECT TO THE DOCKER DAEMON",
    ] {
        assert!(is_docker_unreachable(text), "{text}");
    }
    for text in ["", "pull access denied", "dial unix /tmp/x: connection refused", "dial unix /a/docker.sock: timeout", "dial unix \n/docker.sock: no such file", "docker.sock: no such file dial unix "] {
        assert!(!is_docker_unreachable(text), "{text}");
    }
}

// ── 버려지면·패닉하면 ────────────────────────────────────────────────────

async fn simple_case(lab: &Lab, answers_extra: &[(&str, &str)], ready: bool) -> (CreatedSandbox, JsValue, SandboxConfig) {
    let ready_block = if ready { "    ready:\n      path: /health\n      expectStatus: 201\n" } else { "" };
    lab.write_project(&project_files("", ready_block, PLAIN_COMPOSE));
    lab.reset_state();
    let project = load(lab).await;
    let config = lab.config();
    let mut answers: serde_json::Map<String, Value> = serde_json::Map::new();
    answers.insert("config.out".into(), Value::String("{\"name\":\"x\",\"services\":{\"web\":{}}}".into()));
    lab.write_answers(&answers);
    let created = create_sandbox(&config, &project, &[], &[]).await.unwrap();
    std::fs::write(lab.bin.join("sandbox.id"), &created.id).unwrap();
    lab.reset_state();
    let container = |id: &str, service: &str| {
        json!({"Id": id, "Name": format!("/{id}"), "Config": {"Labels": {"com.docker.compose.service": service}},
            "HostConfig": {"NetworkMode": "@ID@_b-studio-sandbox", "Memory": 0, "NanoCpus": 0}, "NetworkSettings": {"Networks": {"@ID@_b-studio-sandbox": {}}},
            "State": {"Status": "running", "ExitCode": 0, "OOMKilled": false, "StartedAt": "2026-12-01T00:00:00Z"}, "RestartCount": 0, "Mounts": []})
    };
    answers.insert("list.out".into(), Value::String("c1\nc2\n".into()));
    answers.insert("inspect.out".into(), Value::String(json!([container("c1", "web"), container("c2", EDGE)]).to_string()));
    answers.insert("state.web.out".into(), Value::String("{\"Service\":\"web\",\"State\":\"running\"}\n".into()));
    answers.insert("port.20000.out".into(), Value::String("0.0.0.0:@HTTP@\n".into()));
    for (name, text) in answers_extra {
        answers.insert((*name).to_owned(), Value::String((*text).to_owned()));
    }
    lab.write_answers(&answers);
    (created, project, config)
}

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill").args(["-0", pid.trim()]).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

#[tokio::test]
async fn 호출이_버려지면_자식_프로세스가_남지_않고_샌드박스도_내리지_않는다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let (mut created, project, config) = simple_case(&lab, &[("build.hang", "")], false).await;
    let request = BootRequest { services: Some(vec!["web".into()]) };
    let sink = |_: BootEvent| {};
    let (options, cancel) = (BootOptions::default(), Cancel::default());
    {
        let boot = boot_sandbox(&config, &mut created, &project, &request, &options, &cancel, &sink);
        // build가 멈춘 채로 호출을 버린다(제한 시간이 지나 Future가 떨어진다)
        assert!(tokio::time::timeout(Duration::from_millis(1500), boot).await.is_err());
    }
    let pid = std::fs::read_to_string(lab.bin.join("hang.pid")).expect("build가 불려야 한다");
    let mut gone = false;
    for _ in 0..100 {
        if !alive(&pid) {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "버려진 뒤에도 build 자식 프로세스({pid})가 남았습니다");
    assert!(!lab.raw_calls().iter().any(|(args, _)| args.iter().any(|arg| arg == "down")), "버려졌는데 down을 불렀습니다");
    assert!(Path::new(&created.work_dir).exists(), "작업 폴더가 지워졌습니다");
}

#[tokio::test]
async fn 알림을_받는_쪽이_패닉해도_켜기가_실패로_돌려주고_나머지를_멈춘다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let (mut created, project, config) = simple_case(&lab, &[], true).await;
    let request = BootRequest { services: Some(vec!["web".into()]) };
    let options = BootOptions { dependency_poll_ms: 20, ..BootOptions::default() };
    let sink = |event: BootEvent| {
        if matches!(event, BootEvent::Status { phase: ServicePhase::Probing { .. }, .. }) {
            panic!("알림을 받는 쪽의 패닉");
        }
    };
    let error = boot_sandbox(&config, &mut created, &project, &request, &options, &Cancel::default(), &sink).await.unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Failed, "{error:?}");
    assert!(error.message.contains("내부 오류"), "{error:?}");
    // 패닉은 샌드박스·도커 쪽 실패가 아니다(게이트가 에이전트 탓이 아니라고 읽으면 안 된다)
    assert!(!error.platform, "{error:?}");
    assert!(!lab.raw_calls().iter().any(|(args, _)| args.iter().any(|arg| arg == "down")));
}

// ── 독립 검토 뒤에 더한 것(트러블슈팅 398) ───────────────────────────────

#[tokio::test]
async fn 기준선을_읽지_못한_서비스는_빠지지_않고_읽지_못했다고_돌려준다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let request = BootRequest { services: Some(vec!["web".into()]) };
    let sink = |_: BootEvent| {};
    // 읽은 경우: 목록에 있다
    let (mut created, project, config) = simple_case(&lab, &[], false).await;
    let done = boot_sandbox(&config, &mut created, &project, &request, &BootOptions::default(), &Cancel::default(), &sink).await.unwrap();
    assert_eq!(done.baselines.len(), 1, "{:?}", done.baselines);
    assert!(done.baselines[0].1.is_some(), "읽은 기준선이 없다고 돌려줬습니다");
    // 읽지 못한 경우(exec 실패): 호출자가 옛 기준선을 지울 수 있게 서비스 이름이 남아야 한다
    let (mut created, project, config) = simple_case(&lab, &[("exec.web.code", "1"), ("exec.web.err", "sh: not found")], false).await;
    let done = boot_sandbox(&config, &mut created, &project, &request, &BootOptions::default(), &Cancel::default(), &sink).await.unwrap();
    assert_eq!(done.baselines.len(), 1, "읽지 못한 서비스가 목록에서 빠졌습니다: {:?}", done.baselines);
    assert_eq!(done.baselines[0].0, "web");
    assert!(done.baselines[0].1.is_none(), "읽지 못한 기준선을 읽었다고 돌려줬습니다");
}

#[tokio::test]
async fn 시크릿_값을_넣어_만든_샌드박스는_선언이_없어도_켜지_않는다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    lab.write_project(&project_files("", "", PLAIN_COMPOSE));
    lab.reset_state();
    let project = load(&lab).await;
    assert!(screen_project(&project, &BootRequest::default()).is_ok(), "선언이 없으면 프로젝트 거름은 지난다");
    let config = lab.config();
    lab.write_answers(&[("config.out".to_owned(), Value::String("{\"services\":{}}".into()))].into_iter().collect());
    let secrets = vec![("API_KEY".to_owned(), "s3cr3t-value-398".to_owned())];
    let mut created = create_sandbox(&config, &project, &secrets, &[]).await.unwrap();
    assert!(!format!("{created:?}").contains("s3cr3t-value-398"), "디버그 출력에 시크릿 값이 있습니다");
    std::fs::write(lab.bin.join("sandbox.id"), &created.id).unwrap();
    lab.reset_state();
    let sink = |_: BootEvent| {};
    let error = boot_sandbox(&config, &mut created, &project, &BootRequest::default(), &BootOptions::default(), &Cancel::default(), &sink).await.unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Unsupported, "{error:?}");
    assert!(lab.raw_calls().is_empty(), "docker를 불렀습니다: {:?}", lab.raw_calls());
}

#[test]
fn 옵션처럼_읽힐_서비스_이름을_고른_요청은_거른다() {
    let project = jangseung_guard::js_json::parse(r#"{"managed":[["web",{"port":3000}]],"composeServices":["web","--push","a b","ok.name_1-x"],"sharedVolumes":[],"databases":[],"secrets":[],"spec":{"name":"x"}}"#).unwrap();
    assert!(screen_project(&project, &BootRequest { services: Some(vec!["web".into()]) }).is_ok());
    assert!(screen_project(&project, &BootRequest { services: Some(vec!["ok.name_1-x".into()]) }).is_ok());
    for name in ["--push", "a b", ""] {
        assert!(screen_project(&project, &BootRequest { services: Some(vec![name.into()]) }).is_err(), "{name:?}");
    }
}

#[tokio::test]
async fn 켜기가_중간에_버려진_샌드박스는_다시_켜지_않는다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let (mut created, project, config) = simple_case(&lab, &[("build.hang", "")], false).await;
    let request = BootRequest { services: Some(vec!["web".into()]) };
    let sink = |_: BootEvent| {};
    let (options, cancel) = (BootOptions::default(), Cancel::default());
    {
        let boot = boot_sandbox(&config, &mut created, &project, &request, &options, &cancel, &sink);
        assert!(tokio::time::timeout(Duration::from_millis(1500), boot).await.is_err());
    }
    // 버려진 켜기는 override에 쓴 포트·마스크를 돌려주지 못했을 수 있다. 그 값으로 다시 켜지 않는다(모름)
    lab.reset_state();
    let again = boot_sandbox(&config, &mut created, &project, &request, &options, &cancel, &sink);
    let error = tokio::time::timeout(Duration::from_secs(5), again).await.expect("다시 켠 호출이 멈춘 build를 또 불렀습니다").unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Unsupported, "{error:?}");
    assert!(lab.raw_calls().is_empty(), "docker를 불렀습니다: {:?}", lab.raw_calls());
}

/// 계약 선언의 판정(사용자 결정 F1). Node가 계약 기준을 잡는 조건은 `Boolean(service.contract)`(packages/agent/src/verify.ts의 `hasContract`)다.
/// 여기는 거름이라 **넓게** 잡는다: 값이 무엇이든(`null`·빈 객체·거짓 값) 키가 있으면 선언이고, 모양을 모르면 닫는다
#[test]
fn 계약_선언은_값이_무엇이든_키가_있으면_거르고_모양을_모르면_닫는다() {
    let base = |service: &str, spec_service: &str| {
        format!(r#"{{"managed":[["web",{service}]],"composeServices":["web"],"sharedVolumes":[],"databases":[],"secrets":[],"spec":{{"name":"x","services":{{"web":{spec_service}}}}}}}"#)
    };
    let screen = |text: String| screen_project(&jangseung_guard::js_json::parse(&text).unwrap(), &BootRequest::default());
    assert!(screen(base(r#"{"port":3000}"#, r#"{"source":"managed"}"#)).is_ok(), "선언이 없으면 지난다");
    for (name, service, spec_service) in [
        ("객체", r#"{"port":3000,"contract":{"extract":"/o"}}"#, r#"{"source":"managed"}"#),
        ("빈 객체", r#"{"port":3000,"contract":{}}"#, r#"{"source":"managed"}"#),
        ("null", r#"{"port":3000,"contract":null}"#, r#"{"source":"managed"}"#),
        ("false", r#"{"port":3000,"contract":false}"#, r#"{"source":"managed"}"#),
        ("빈 문자열", r#"{"port":3000,"contract":""}"#, r#"{"source":"managed"}"#),
        ("배열", r#"{"port":3000,"contract":[]}"#, r#"{"source":"managed"}"#),
        ("원문 spec에만 있다", r#"{"port":3000}"#, r#"{"source":"managed","contract":{"extract":"/o"}}"#),
        ("원문 spec의 source를 모른다", r#"{"port":3000}"#, r#"{"contract":{"extract":"/o"}}"#),
    ] {
        let reasons = screen(base(service, spec_service)).expect_err(name);
        assert!(reasons.iter().any(|reason| reason.contains("계약")), "{name}: {reasons:?}");
    }
    // 모양을 모르면 닫는다: 서비스가 객체가 아님, spec.services가 객체가 아님, 원문 서비스가 객체가 아님(spec.services 자체가 없는 값은 managed만 본다: 읽은 프로젝트에는 늘 있다)
    for (name, text) in [
        ("서비스가 객체가 아님", r#"{"managed":[["web",5]],"composeServices":["web"],"sharedVolumes":[],"databases":[],"secrets":[],"spec":{"name":"x","services":{"web":{"source":"managed"}}}}"#.to_owned()),
        ("spec.services가 배열", r#"{"managed":[["web",{"port":3000}]],"composeServices":["web"],"sharedVolumes":[],"databases":[],"secrets":[],"spec":{"name":"x","services":[]}}"#.to_owned()),
        ("원문 서비스가 객체가 아님", r#"{"managed":[["web",{"port":3000}]],"composeServices":["web"],"sharedVolumes":[],"databases":[],"secrets":[],"spec":{"name":"x","services":{"web":3}}}"#.to_owned()),
    ] {
        let reasons = screen(text).expect_err(name);
        assert!(reasons.iter().any(|reason| reason.contains("계약")), "{name}: {reasons:?}");
    }
    // 외부 서비스(source: external)의 `contract.url`은 Node의 게이트가 읽지 않는다(기준을 잡지 않는다): 계약 선언으로는 세지 않는다. 다만 외부 API 선언이라서 켜기가 거른다(H7b, 사용자 결정 ①)
    let reasons = screen(base(r#"{"port":3000}"#, r#"{"source":"managed"}"#).replace(r#""services":{"web""#, r#""services":{"pay":{"source":"external","contract":{"url":"https://x.example/o"}},"web""#)).expect_err("외부 API");
    assert!(reasons.iter().any(|reason| reason.contains("외부 API")) && !reasons.iter().any(|reason| reason.contains("계약")), "{reasons:?}");
}

/// 외부 API 선언의 판정(사용자 결정 ①, H7b). **막는 쪽**이라 넓게 잡는다: 읽은 프로젝트의 `external`이나 원문 `spec.services`의 `source: external` 어느 쪽이든 선언이고, 모양을 모르면 닫는다
#[test]
fn 외부_api_선언은_어느_쪽에_있어도_거르고_모양을_모르면_닫는다() {
    let base = |external: &str, spec_services: &str| {
        format!(r#"{{"managed":[["web",{{"port":3000}}]],{external}"composeServices":["web"],"sharedVolumes":[],"databases":[],"secrets":[],"spec":{{"name":"x","services":{spec_services}}}}}"#)
    };
    let screen = |text: String| screen_project(&jangseung_guard::js_json::parse(&text).unwrap(), &BootRequest::default());
    let managed_only = r#"{"web":{"source":"managed"}}"#;
    assert!(screen(base("", managed_only)).is_ok(), "선언이 없으면 지난다");
    assert!(screen(base(r#""external":null,"#, managed_only)).is_ok());
    assert!(screen(base(r#""external":[],"#, managed_only)).is_ok(), "빈 배열은 선언이 아니다");
    for (name, text) in [
        ("읽은 프로젝트에만 있다", base(r#""external":[["pay",{"baseUrl":"https://x.example"}]],"#, managed_only)),
        ("원문 spec에만 있다", base("", r#"{"web":{"source":"managed"},"pay":{"source":"external"}}"#)),
        ("둘 다 있다", base(r#""external":[["pay",{}]],"#, r#"{"web":{"source":"managed"},"pay":{"source":"external"}}"#)),
        ("external이 배열이 아님", base(r#""external":{},"#, managed_only)),
        ("external 항목이 쌍이 아님", base(r#""external":[null],"#, managed_only)),
        ("external 항목의 이름이 글이 아님", base(r#""external":[[5,{}]],"#, managed_only)),
    ] {
        let reasons = screen(text).expect_err(name);
        assert!(reasons.iter().any(|reason| reason.contains("외부 API")), "{name}: {reasons:?}");
    }
}

// ── 서비스 하나 다시 띄우기(`restart_sandbox_service`, H7b-6, ADR-296) ───────────────────

/// 다시 띄우기는 켜기와 같은 줄(`up`)·같은 준비 확인을 지나 엔드포인트와 프로세스 기준선을 돌려주고, 알림은 `starting`으로 시작해 `ready`로 끝난다
#[tokio::test]
async fn 서비스_하나를_다시_띄우면_다시_만들기_준비_확인_기준선_순서로_돌려준다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let (mut created, project, config) = simple_case(&lab, &[], false).await;
    let events = Mutex::new(Vec::<String>::new());
    let sink = |event: BootEvent| {
        if let BootEvent::Status { service, phase } = event {
            events.lock().unwrap().push(format!("{service}:{}", match phase { ServicePhase::Starting => "starting", ServicePhase::Probing { .. } => "probing", ServicePhase::Ready { .. } => "ready", ServicePhase::Failed { .. } => "failed", ServicePhase::Off => "off" }));
        }
    };
    let done = restart_sandbox_service(&config, &mut created, &project, "web", &BootOptions { dependency_poll_ms: 20, ..BootOptions::default() }, &Cancel::default(), &sink).await.unwrap();
    assert_eq!(done.endpoint.url, format!("http://127.0.0.1:{}", lab.http_port));
    assert!(done.baseline.is_some(), "기준선을 읽었다");
    let events = events.lock().unwrap().clone();
    assert_eq!(events.first().map(String::as_str), Some("web:starting"), "{events:?}");
    assert_eq!(events.last().map(String::as_str), Some("web:ready"), "{events:?}");
    // 순서: 다시 만들기(`up … --force-recreate web`) → 엔드포인트(`port`) → 준비 확인(`ps`) → 기준선(`exec`). 빌드·내리기는 부르지 않는다
    let kinds: Vec<String> = lab.raw_calls().iter().filter_map(|(args, _)| args.iter().find(|arg| ["up", "port", "ps", "exec", "build", "down", "config"].contains(&arg.as_str())).cloned()).collect();
    let first = |word: &str| kinds.iter().position(|kind| kind == word).unwrap_or_else(|| panic!("{word} 호출이 없다: {kinds:?}"));
    assert!(first("up") < first("port") && first("port") < first("exec"), "{kinds:?}");
    assert!(!kinds.iter().any(|kind| kind == "build" || kind == "down"), "{kinds:?}");
    assert!(lab.raw_calls().iter().any(|(args, _)| args.iter().any(|arg| arg == "--force-recreate") && args.last().map(String::as_str) == Some("web")));
    // 표시가 지워졌다: 다시 띄울 수 있다
    restart_sandbox_service(&config, &mut created, &project, "web", &BootOptions { dependency_poll_ms: 20, ..BootOptions::default() }, &Cancel::default(), &sink).await.unwrap();
}

#[tokio::test]
async fn 다시_띄우기는_managed가_아닌_이름과_이미_취소된_호출과_시크릿_샌드박스에서_docker를_부르지_않는다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let (mut created, project, config) = simple_case(&lab, &[], false).await;
    let sink = |_: BootEvent| {};
    let options = BootOptions { dependency_poll_ms: 20, ..BootOptions::default() };
    // managed가 아닌 이름
    lab.reset_state();
    let error = restart_sandbox_service(&config, &mut created, &project, "db", &options, &Cancel::default(), &sink).await.unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Failed, "{error:?}");
    assert!(lab.raw_calls().is_empty(), "docker를 불렀습니다: {:?}", lab.raw_calls());
    // 이미 취소됨: 다시 만들기 호출을 시작하지 않는다
    let cancelled = Cancel::default();
    cancelled.cancel();
    let error = restart_sandbox_service(&config, &mut created, &project, "web", &options, &cancelled, &sink).await.unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Cancelled, "{error:?}");
    assert!(!lab.raw_calls().iter().any(|(args, _)| args.iter().any(|arg| arg == "up")), "취소됐는데 up을 불렀습니다: {:?}", lab.raw_calls());
    // 시크릿을 넣어 만든 샌드박스
    lab.write_project(&project_files("", "", PLAIN_COMPOSE));
    lab.reset_state();
    let project = load(&lab).await;
    lab.write_answers(&[("config.out".to_owned(), Value::String("{\"services\":{}}".into()))].into_iter().collect());
    let mut secret = create_sandbox(&config, &project, &[("API_KEY".to_owned(), "s3cr3t-value-1647".to_owned())], &[]).await.unwrap();
    std::fs::write(lab.bin.join("sandbox.id"), &secret.id).unwrap();
    lab.reset_state();
    let error = restart_sandbox_service(&config, &mut secret, &project, "web", &options, &Cancel::default(), &sink).await.unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Unsupported, "{error:?}");
    assert!(lab.raw_calls().is_empty(), "{:?}", lab.raw_calls());
}

/// 다시 띄우기가 중간에 버려지면 override에 쓴 포트·마스크를 돌려받지 못했을 수 있어 그 샌드박스로는 다시 띄우지도 켜지도 않는다
#[tokio::test]
async fn 다시_띄우기가_중간에_버려진_샌드박스는_다시_띄우지도_켜지도_않는다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let (mut created, project, config) = simple_case(&lab, &[("up.hang", "")], false).await;
    let sink = |_: BootEvent| {};
    let (options, cancel) = (BootOptions { dependency_poll_ms: 20, ..BootOptions::default() }, Cancel::default());
    {
        let work = restart_sandbox_service(&config, &mut created, &project, "web", &options, &cancel, &sink);
        assert!(tokio::time::timeout(Duration::from_millis(1500), work).await.is_err());
    }
    let pid = std::fs::read_to_string(lab.bin.join("hang.pid")).expect("up이 불려야 한다");
    let mut gone = false;
    for _ in 0..100 {
        if !alive(&pid) {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "버려진 뒤에도 up 자식({pid})이 남았습니다");
    lab.reset_state();
    let error = restart_sandbox_service(&config, &mut created, &project, "web", &options, &cancel, &sink).await.unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Unsupported, "{error:?}");
    let request = BootRequest { services: Some(vec!["web".into()]) };
    let error = boot_sandbox(&config, &mut created, &project, &request, &options, &cancel, &sink).await.unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Unsupported, "켜기도 닫혀야 한다: {error:?}");
    assert!(lab.raw_calls().is_empty(), "docker를 불렀습니다: {:?}", lab.raw_calls());
}

/// 알림을 받는 쪽이 패닉하면 실패로 돌려주고 표시를 지우지 않는다(어디까지 했는지 모른다)
#[tokio::test]
async fn 다시_띄우다_알림을_받는_쪽이_패닉하면_실패로_돌려주고_다시_띄우지_않는다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let (mut created, project, config) = simple_case(&lab, &[], true).await;
    let options = BootOptions { dependency_poll_ms: 20, ..BootOptions::default() };
    let sink = |event: BootEvent| {
        if matches!(event, BootEvent::Status { phase: ServicePhase::Probing { .. }, .. }) {
            panic!("알림을 받는 쪽의 패닉");
        }
    };
    let error = restart_sandbox_service(&config, &mut created, &project, "web", &options, &Cancel::default(), &sink).await.unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Failed, "{error:?}");
    assert!(error.message.contains("내부 오류") && !error.platform, "{error:?}");
    lab.reset_state();
    let error = restart_sandbox_service(&config, &mut created, &project, "web", &options, &Cancel::default(), &|_: BootEvent| {}).await.unwrap_err();
    assert_eq!(error.kind, BootErrorKind::Unsupported, "{error:?}");
    assert!(lab.raw_calls().is_empty(), "{:?}", lab.raw_calls());
}

/// 사용자의 취소가 서면 멈춘 `up` 자식을 죽이고 취소로 돌려준다. 이때는 포트·마스크를 돌려받았으므로 표시를 지운다(다시 띄울 수 있다)
#[tokio::test]
async fn 다시_띄우다_취소되면_자식을_죽이고_표시를_지운다() {
    let _guard = SERIAL.lock().await;
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let lab = Lab::new(file["baseEnv"].as_object().unwrap()).await;
    let (mut created, project, config) = simple_case(&lab, &[("up.hang", "")], false).await;
    let options = BootOptions { dependency_poll_ms: 20, ..BootOptions::default() };
    let cancel = Arc::new(Cancel::default());
    let stopper = {
        let (cancel, bin) = (cancel.clone(), lab.bin.clone());
        tokio::spawn(async move {
            while !bin.join("hang.pid").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            cancel.cancel();
        })
    };
    let error = tokio::time::timeout(Duration::from_secs(20), restart_sandbox_service(&config, &mut created, &project, "web", &options, &cancel, &|_: BootEvent| {})).await.expect("취소했는데 끝나지 않았다").unwrap_err();
    stopper.await.unwrap();
    assert!(matches!(error.kind, BootErrorKind::Cancelled | BootErrorKind::Failed), "{error:?}");
    let pid = std::fs::read_to_string(lab.bin.join("hang.pid")).unwrap();
    assert!(!alive(&pid), "취소했는데 up 자식({pid})이 남았습니다");
    // 표시가 지워졌다: 안 멈추는 답을 치우고 다시 띄우면 된다
    lab.write_answers(&[
        ("list.out", "c1\nc2\n"),
        ("state.web.out", "{\"Service\":\"web\",\"State\":\"running\"}\n"),
        ("port.20000.out", "0.0.0.0:@HTTP@\n"),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_owned(), Value::String(text.to_owned())))
    .collect());
    let again = restart_sandbox_service(&config, &mut created, &project, "web", &options, &Cancel::default(), &|_: BootEvent| {}).await;
    assert!(!matches!(&again, Err(error) if error.kind == BootErrorKind::Unsupported), "취소는 표시를 남기면 안 된다: {again:?}");
}
