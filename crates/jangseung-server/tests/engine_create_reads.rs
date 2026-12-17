//! 세션 만들기의 읽기 단계(`engine::create_reads`·`engine::backend_ready`·`engine::projects::find`의 값, ADR-261, #1536) 시험.
//! - 벡터 차등: 진짜 TS(`newSessionModel`·`serviceSelectionFor`·`describeRepository`·`initialGitMemory`·스냅샷 조립·`persistedBody`·`assertBackendReady`)가 만든 결과
//!   (`vectors/create-reads-vectors.json`, 생성기 `vectors/gen-create-reads-vectors.ts`)와 같은 입력에서 Rust가 같은 결과를 내는지 견준다.
//!   **Rust가 "모름"을 돌려주는 사례는 벡터가 `rustUnknown`으로 미리 정한 것뿐이다.** 그 밖의 사례에서 "모름"이 나오면 시험이 실패한다(조용히 빠지는 길 금지).
//! - 벡터에 담을 수 없는 것: 읽기만 하는가(디스크가 그대로인가), 실행하는 프로그램은 git뿐인가, 종료 신호의 순서, 프로젝트 값 돌려주기.
//! 임시 폴더만 쓴다. HOME·git 전역 설정은 임시 폴더로 바꾼다(`common::workdir_shape::world_home`). 실제 `claude`·`gh`·docker·모델·GitHub를 쓰지 않는다(`claude`는 임시 폴더의 가짜 스크립트).
mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jangseung_guard::js_json::{self, JsValue};
use jangseung_io::spec_load::load_project;
use jangseung_server::auth::Env;
use jangseung_server::engine::backend_ready::{assert_backend_ready, preflight_claude_code, Preflight, PreflightRequest};
use jangseung_server::engine::create_reads::{
    describe_repository, initial_git_memory, new_preview_token, new_session_model, new_session_snapshot, persisted_session_bytes, repository_view, resolve_service_selection, token_limit, GitMemory,
    ModelDefaults, PersistedInput, ReadFailure, RepoPlace, SnapshotInput,
};
use jangseung_server::engine::json_out;
use jangseung_server::engine::projects::{find, Find};
use jangseung_server::engine::workdir::{prepare_workdir, WorkdirRequest, Workspace};
use common::workdir_shape::{build_source, walk, world_home, Normalizer};
use serde_json::{json, Value};

const VECTORS: &str = include_str!("vectors/create-reads-vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_else(|| panic!("{key}가 글자가 아닙니다: {value}"))
}

fn rust_unknown(case: &Value) -> bool {
    case.get("rustUnknown").and_then(Value::as_bool).unwrap_or(false)
}

fn is_unknown<T>(result: &Result<T, ReadFailure>) -> bool {
    matches!(result, Err(ReadFailure::Unknown(_)))
}

fn to_serde(value: &JsValue) -> Value {
    serde_json::from_str(&json_out::stringify(value)).unwrap()
}

fn from_serde(value: &Value) -> JsValue {
    js_json::parse(&value.to_string()).unwrap()
}

/// 벡터의 환경(`env` 객체)에 HOME을 더한 `Env`
fn env_of(case_env: Option<&Value>, extra: &[(&str, String)]) -> Env {
    let mut pairs: Vec<(String, String)> = Vec::new();
    if let Some(Value::Object(map)) = case_env {
        for (key, value) in map {
            pairs.push((key.clone(), value.as_str().unwrap().to_owned()));
        }
    }
    for (key, value) in extra {
        pairs.push(((*key).to_owned(), value.clone()));
    }
    Env::from_pairs(pairs)
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap()
}

fn write_files(root: &Path, files: &Value) {
    for (name, content) in files.as_object().unwrap() {
        let target = root.join(name);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, content.as_str().unwrap()).unwrap();
    }
}

async fn load(dir: &Path) -> JsValue {
    load_project(dir.to_str().unwrap()).await.unwrap_or_else(|failure| panic!("프로젝트를 읽지 못했습니다: {}", failure.message))
}

// ───────────────────────── 모델·노력 기본값 ─────────────────────────

#[tokio::test]
async fn 모델_기본값이_진짜_ts와_같다() {
    let vectors = vectors();
    let cases = vectors["modelDefaults"].as_array().unwrap();
    assert!(cases.len() >= 20, "사례 수 하한: {}", cases.len());
    let mut unknown = 0;
    for (index, case) in cases.iter().enumerate() {
        let name = text(case, "name");
        let temp = tempfile::tempdir().unwrap();
        let root = real(temp.path());
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let file = if text(case, "place") == "home" { home.join(".cache/b-studio/model-defaults.json") } else { root.join("model-defaults.json") };
        let spec = &case["file"];
        match text(spec, "kind") {
            "text" => {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, text(spec, "text")).unwrap();
            }
            "bytes" => {
                use base64::Engine as _;
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, base64::engine::general_purpose::STANDARD.decode(text(spec, "base64")).unwrap()).unwrap();
            }
            "dir" => std::fs::create_dir_all(&file).unwrap(),
            _ => {}
        }
        let mut extra = vec![("HOME", home.to_str().unwrap().to_owned())];
        if text(case, "place") == "env" {
            extra.push(("JANGSEUNG_MODEL_DEFAULTS_FILE", file.to_str().unwrap().to_owned()));
        }
        let before = walk(&root, &[]);
        let result = new_session_model(&env_of(None, &extra), text(case, "projectId"), text(case, "backend"), case["request"].as_str()).await;
        assert_eq!(walk(&root, &[]), before, "{index} {name}: 읽기만 한다(디스크가 그대로여야 한다)");
        if rust_unknown(case) {
            assert!(is_unknown(&result), "{index} {name}: 모름이어야 한다: {result:?}");
            unknown += 1;
            continue;
        }
        let actual = result.unwrap_or_else(|failure| panic!("{index} {name}: 모름이 나왔습니다: {failure:?}"));
        let mut expected = ModelDefaults::default();
        expected.model_id = case["expected"]["modelId"].as_str().map(str::to_owned);
        expected.effort = case["expected"]["effort"].as_str().map(str::to_owned);
        assert_eq!(actual, expected, "{index} {name}");
    }
    assert_eq!(unknown, 3, "모름으로 정한 사례 수");
}

#[tokio::test]
async fn 모델_기본값_파일의_자리를_모르면_모른다() {
    // 상대 경로(빈 글자 포함)는 Node의 작업 폴더에 달려 있다
    for value in ["", "rel.json", "./x.json"] {
        let env = Env::from_pairs([("JANGSEUNG_MODEL_DEFAULTS_FILE", value), ("HOME", "/tmp/x")]);
        assert!(is_unknown(&new_session_model(&env, "demo", "claude-code", None).await), "{value:?}");
    }
    // HOME도 환경 변수도 상대 경로: 모른다
    let env = Env::from_pairs([("HOME", "rel")]);
    assert!(is_unknown(&new_session_model(&env, "demo", "claude-code", None).await));
    // 4MiB를 넘는 파일은 읽지 않고 모른다
    let temp = tempfile::tempdir().unwrap();
    let file = real(temp.path()).join("big.json");
    std::fs::write(&file, vec![b' '; 4 * 1024 * 1024 + 2]).unwrap();
    let env = Env::from_pairs([("JANGSEUNG_MODEL_DEFAULTS_FILE", file.to_str().unwrap())]);
    assert!(is_unknown(&new_session_model(&env, "demo", "claude-code", None).await));
    // 너무 깊은 JSON은 JS와 같게 읽는다고 확신할 수 없다
    let deep = format!("{}{}", "[".repeat(3000), "]".repeat(3000));
    std::fs::write(&file, deep).unwrap();
    assert!(is_unknown(&new_session_model(&env, "demo", "claude-code", None).await));
}

// ───────────────────────── 서비스 선택 ─────────────────────────

#[tokio::test]
async fn 서비스_선택의_읽기_갈래가_진짜_ts와_같다() {
    let vectors = vectors();
    let cases = vectors["serviceSelection"].as_array().unwrap();
    assert!(cases.len() >= 15, "사례 수 하한: {}", cases.len());
    for (index, case) in cases.iter().enumerate() {
        let name = text(case, "name");
        let temp = tempfile::tempdir().unwrap();
        let root = real(temp.path());
        let project_dir = root.join("project");
        write_files(&project_dir, &vectors["projectFiles"]);
        let state = root.join("state");
        let file = state.join("demo/services.json");
        let spec = &case["saved"];
        match text(spec, "kind") {
            "text" => {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, text(spec, "text")).unwrap();
            }
            "dir" => std::fs::create_dir_all(&file).unwrap(),
            _ => {}
        }
        let project = load(&project_dir).await;
        let env = Env::from_pairs([("JANGSEUNG_PROJECTS_STATE_DIR", state.to_str().unwrap()), ("HOME", root.to_str().unwrap())]);
        let before = walk(&root, &[]);
        let result = resolve_service_selection(&env, &project, "demo").await;
        assert_eq!(walk(&root, &[]), before, "{index} {name}: 파일을 쓰지 않는다");
        if rust_unknown(case) {
            assert!(is_unknown(&result), "{index} {name}: 모름이어야 한다: {result:?}");
            continue;
        }
        let actual = result.unwrap_or_else(|failure| panic!("{index} {name}: 모름이 나왔습니다: {failure:?}"));
        let expected = &case["expected"];
        assert_eq!(json!(actual.selected), expected["selected"], "{index} {name}");
        assert_eq!(json!(actual.off_services), expected["off"], "{index} {name}");
    }
}

#[tokio::test]
async fn 서비스_선택의_자리를_모르거나_프로젝트_값이_이상하면_모른다() {
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    write_files(&root.join("project"), &vectors()["projectFiles"]);
    let project = load(&root.join("project")).await;
    // 상태 폴더가 상대 경로
    let env = Env::from_pairs([("JANGSEUNG_PROJECTS_STATE_DIR", "rel"), ("HOME", "/tmp/x")]);
    assert!(is_unknown(&resolve_service_selection(&env, &project, "demo").await));
    // 프로젝트 id가 폴더 이름으로 쓸 수 있는 꼴이 아니다(`..`로 상태 폴더 밖을 읽지 못한다)
    let env = Env::from_pairs([("JANGSEUNG_PROJECTS_STATE_DIR", root.to_str().unwrap())]);
    for id in ["..", "a/b", "A", ""] {
        assert!(is_unknown(&resolve_service_selection(&env, &project, id).await), "{id:?}");
    }
    // 프로젝트 값에서 읽을 것이 없다
    assert!(is_unknown(&resolve_service_selection(&env, &JsValue::Null, "demo").await));
}

// ───────────────────────── 저장소 설명 ─────────────────────────

#[test]
fn 저장소_설명이_진짜_ts와_같다() {
    let vectors = vectors();
    let cases = vectors["repository"].as_array().unwrap();
    assert!(cases.len() >= 35, "사례 수 하한: {}", cases.len());
    let mut unknown = 0;
    for case in cases {
        let name = text(case, "name");
        let env = env_of(case.get("env"), &[]);
        let dirty = case.get("dirty").and_then(Value::as_u64).unwrap_or(0) as usize;
        let result = repository_view(&env, &case["info"], dirty);
        if rust_unknown(case) {
            assert!(is_unknown(&result), "{name}: 모름이어야 한다: {result:?}");
            unknown += 1;
            continue;
        }
        let actual = result.unwrap_or_else(|failure| panic!("{name}: 모름이 나왔습니다: {failure:?}"));
        assert_eq!(to_serde(&actual), case["expected"], "{name}");
    }
    assert_eq!(unknown, 6, "모름으로 정한 사례 수");
}

#[test]
fn 퍼센트_오류가_있는_원격은_모르고_gh는_부르지_않는다() {
    // 개인 PC에서 github 토큰이 환경 변수에 없으면 Node는 `gh auth token`을 실행한다. 이 모듈은 실행하지 않고 모른다
    let env = Env::from_pairs([("JANGSEUNG_AUTH", "none")]);
    let info = json!({ "remoteUrl": "https://github.com/a/b.git", "base": "main", "branch": "b" });
    assert!(is_unknown(&repository_view(&env, &info, 0)));
    // 환경 변수 토큰이 있으면 gh 없이 정해진다
    let env = Env::from_pairs([("JANGSEUNG_AUTH", "none"), ("JANGSEUNG_GITHUB_TOKEN", "t")]);
    assert_eq!(to_serde(&repository_view(&env, &info, 0).unwrap())["canCreatePullRequest"], json!(true));
    // 정보가 모자라면 모른다
    for bad in [json!({}), json!({ "remoteUrl": "x", "base": "m" }), json!({ "remoteUrl": 5, "base": "m", "branch": "b" })] {
        assert!(is_unknown(&repository_view(&env, &bad, 0)), "{bad}");
    }
    // 읽는 방식이 갈릴 수 있는 글자(U+FFFD)가 든 주소는 응답에 싣지 않는다
    let info = json!({ "remoteUrl": "https://github.com/a/\u{FFFD}.git", "base": "main", "branch": "b" });
    assert!(is_unknown(&repository_view(&env, &info, 0)));
}

// ───────────────────────── 진짜 작업 복사본의 저장소 설명·git 기억 ─────────────────────────

/// 지금 복사본을 만드는 Rust 코드(`prepare_workdir`)로 만든 작업 복사본에서 읽는다. 읽기 전후로 디스크가 같다
#[tokio::test]
async fn 작업_복사본의_저장소_설명과_git_기억이_진짜_ts와_같다() {
    let home = world_home();
    let vectors = vectors();
    let cases = vectors["git"].as_array().unwrap();
    assert!(cases.len() >= 8, "사례 수 하한: {}", cases.len());
    for case in cases {
        let fixture = &case["fixture"];
        let name = text(fixture, "name");
        let temp = tempfile::tempdir().unwrap();
        let root = real(temp.path());
        // 생성기의 `dirty`(원본을 만든 뒤 고친 파일)는 이 시험 도구의 `late`다
        let mut shaped = json!({ "name": name, "workspace": "copy", "entries": fixture["entries"], "git": fixture.get("git").cloned().unwrap_or(Value::Null) });
        if shaped["git"].is_null() {
            shaped.as_object_mut().unwrap().remove("git");
        }
        for entry in fixture.get("dirty").and_then(Value::as_array).into_iter().flatten() {
            let mut late = entry.clone();
            late["late"] = json!(true);
            shaped["entries"].as_array_mut().unwrap().push(late);
        }
        let (source, _) = build_source(&shaped, &root.join("srcs"));
        let sessions = root.join("sessions");
        let request = WorkdirRequest {
            sessions_root: sessions.to_str().unwrap(),
            project_id: "demo",
            session_id: "abc12345",
            source_root: source.to_str().unwrap(),
            workspace: Workspace::Copy,
            allow_subfolder: false,
            git_bin: "git",
            author: None,
        };
        let prepared = prepare_workdir(request).await.unwrap_or_else(|failure| panic!("{name}: 작업 복사본을 만들지 못했습니다: {failure:?}"));
        let env = env_of(fixture.get("env"), &[("HOME", home.to_str().unwrap().to_owned())]);
        let place = RepoPlace { root: prepared.work_dir.clone(), git_bin: "git".to_owned(), git_dir: None };
        let before = walk(Path::new(&prepared.work_dir), &[]);
        let repository = describe_repository(&env, &place, prepared.source_dirty_files).await.unwrap_or_else(|failure| panic!("{name}: 저장소 설명이 모름: {failure:?}"));
        let memory = initial_git_memory(&place).await.unwrap_or_else(|failure| panic!("{name}: git 기억이 모름: {failure:?}"));
        assert_eq!(walk(Path::new(&prepared.work_dir), &[]), before, "{name}: 읽기만 한다");
        let shown = json!({
            "repository": repository.as_ref().map(to_serde).unwrap_or(Value::Null),
            "memory": memory.as_ref().map(|m| to_serde(&m.to_value())).unwrap_or(Value::Null),
        });
        // 임시 경로와 40자리 sha는 자리표시자로(생성기의 `normalizer`와 같다)
        let norm = Normalizer::new(&[], &[], &[source.to_str().unwrap().to_owned(), real(&source).to_str().unwrap().to_owned(), real(&root).to_str().unwrap().to_owned(), root.to_str().unwrap().to_owned()]);
        let actual: Value = serde_json::from_str(&norm.apply(&shown.to_string())).unwrap();
        assert_eq!(actual, case["expected"], "{name}");
    }
}

#[tokio::test]
async fn git이_없거나_저장소가_아니면_git_기억과_저장소_설명은_없다() {
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let env = Env::from_pairs([("JANGSEUNG_AUTH", "none")]);
    // 실행 파일이 없다: HEAD를 읽지 못해 기억이 없다(Node의 `headState` 실패와 같다). 저장소 정보도 코어(Node가 부르는 같은 함수)가 읽기 실패를 "없음"으로 본다
    let place = RepoPlace { root: root.to_str().unwrap().to_owned(), git_bin: root.join("no-such-git").to_str().unwrap().to_owned(), git_dir: None };
    assert_eq!(initial_git_memory(&place).await, Ok(None));
    assert_eq!(describe_repository(&env, &place, 0).await, Ok(None));
    // 저장소가 아닌 폴더도 같다
    let place = RepoPlace { root: root.to_str().unwrap().to_owned(), git_bin: "git".to_owned(), git_dir: None };
    assert_eq!(describe_repository(&env, &place, 0).await, Ok(None));
    assert_eq!(initial_git_memory(&place).await, Ok(None));
}

#[tokio::test]
async fn git은_읽는_명령만_부른다() {
    let home = world_home();
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let fixture = json!({ "name": "p", "workspace": "copy", "entries": [{ "path": "a.txt", "content": "a\n" }], "git": { "commit": true, "origin": "https://github.com/a/b.git" } });
    let (source, _) = build_source(&fixture, &root.join("srcs"));
    let sessions = root.join("sessions");
    let prepared = prepare_workdir(WorkdirRequest {
        sessions_root: sessions.to_str().unwrap(),
        project_id: "demo",
        session_id: "abc12345",
        source_root: source.to_str().unwrap(),
        workspace: Workspace::Copy,
        allow_subfolder: false,
        git_bin: "git",
        author: None,
    })
    .await
    .unwrap();
    // 진짜 git을 부르는 껍데기 스크립트: 부른 인자를 기록한다
    let log = root.join("git-calls.log");
    let wrapper = root.join("git-wrapper");
    common::write_executable(&wrapper, &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec git \"$@\"\n", log.display()));
    let env = Env::from_pairs([("JANGSEUNG_AUTH", "proxy"), ("JANGSEUNG_AUTH_PROXY_SECRET", "P".repeat(32).as_str()), ("HOME", home.to_str().unwrap())]);
    let place = RepoPlace { root: prepared.work_dir.clone(), git_bin: wrapper.to_str().unwrap().to_owned(), git_dir: None };
    describe_repository(&env, &place, 0).await.unwrap();
    initial_git_memory(&place).await.unwrap();
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(!calls.is_empty());
    for line in calls.lines() {
        // 하드닝 `-c`를 지나 하위 명령을 본다
        let words: Vec<&str> = line.split_whitespace().collect();
        let sub = words.iter().position(|w| !w.starts_with('-') && !w.contains('=') && !w.starts_with('/')).map(|at| words[at]).unwrap_or("");
        assert!(["config", "rev-parse", "symbolic-ref", "remote"].contains(&sub), "읽는 명령이 아닌 git 호출: {line}");
        assert!(!words.iter().any(|w| ["fetch", "push", "commit", "ls-remote", "clone", "add", "checkout", "reset"].contains(w)), "{line}");
    }
}

/// 분리된 HEAD(브랜치가 없다)면 기억하지 않는다. 벡터는 분리된 원본을 만들지 못해(Node가 거절한다) 만든 뒤 복사본의 HEAD를 분리한다
#[tokio::test]
async fn 분리된_head는_git_기억이_없다() {
    world_home();
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let fixture = json!({ "name": "p", "workspace": "copy", "entries": [{ "path": "a.txt", "content": "a\n" }], "git": { "commit": true } });
    let (source, _) = build_source(&fixture, &root.join("srcs"));
    let prepared = prepare_workdir(WorkdirRequest {
        sessions_root: root.join("sessions").to_str().unwrap(),
        project_id: "demo",
        session_id: "abc12345",
        source_root: source.to_str().unwrap(),
        workspace: Workspace::Copy,
        allow_subfolder: false,
        git_bin: "git",
        author: None,
    })
    .await
    .unwrap();
    let place = RepoPlace { root: prepared.work_dir.clone(), git_bin: "git".to_owned(), git_dir: None };
    assert!(initial_git_memory(&place).await.unwrap().is_some());
    common::workdir_shape::git(Path::new(&prepared.work_dir), &["checkout", "-q", "--detach"]).unwrap();
    assert_eq!(initial_git_memory(&place).await, Ok(None));
}

// ───────────────────────── 스냅샷 조립과 저장 파일 본문 ─────────────────────────

fn js_keys(value: &JsValue) -> Vec<String> {
    match value {
        JsValue::Obj(object) => object.entries().iter().map(|(key, _)| key.clone()).collect(),
        other => panic!("객체가 아닙니다: {other:?}"),
    }
}

#[tokio::test]
async fn 스냅샷과_저장_파일_본문이_진짜_ts와_같다() {
    let vectors = vectors();
    let cases = vectors["snapshot"].as_array().unwrap();
    assert!(cases.len() >= 12, "사례 수 하한: {}", cases.len());
    let fixed = &vectors["fixed"];
    let checkpoint = &vectors["checkpoint"];
    for (index, case) in cases.iter().enumerate() {
        let name = text(case, "name");
        let temp = tempfile::tempdir().unwrap();
        let root = real(temp.path());
        write_files(&root, if case["loadedFiles"].is_null() { &vectors["projectFiles"] } else { &case["loadedFiles"] });
        let project = load(&root).await;
        let env = env_of(Some(&case["env"]), &[("HOME", root.to_str().unwrap().to_owned())]);
        let model = ModelDefaults { model_id: case["model"]["modelId"].as_str().map(str::to_owned), effort: case["model"]["effort"].as_str().map(str::to_owned) };
        let off: Vec<String> = case["off"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
        let repository = case.get("repository").map(from_serde);
        let input = SnapshotInput {
            id: text(fixed, "id"),
            project_id: text(fixed, "projectId"),
            project: &project,
            work_dir: text(fixed, "workDir"),
            state_dir: None,
            mode: text(case, "mode"),
            backend: text(case, "backend"),
            model: &model,
            token_limit: case["tokenLimit"].as_f64(),
            owner: text(case, "owner"),
            off_services: &off,
            first_checkpoint: checkpoint,
            repository: repository.as_ref(),
        };
        let snapshot = new_session_snapshot(&env, &input).unwrap_or_else(|failure| panic!("{index} {name}: 모름이 나왔습니다: {failure:?}"));
        let expected = &case["expected"];
        assert_eq!(to_serde(&snapshot), expected["snapshot"], "{index} {name}");
        // 키 순서와 `undefined`인 필드가 빠졌는가(맨 위 키만 견준다)
        assert_eq!(json!(js_keys(&snapshot)), expected["snapshotKeys"], "{index} {name}: 스냅샷의 키 순서");

        let git = case.get("git").map(|git| GitMemory {
            branch: text(git, "branch").to_owned(),
            last_checkpoint: text(git, "lastCheckpoint").to_owned(),
            origin_url: git.get("originUrl").and_then(Value::as_str).map(str::to_owned),
        });
        let gated: Vec<String> = case["gated"].as_array().map(|list| list.iter().map(|sha| sha.as_str().unwrap().to_owned()).collect()).unwrap_or_default();
        let bytes = persisted_session_bytes(&PersistedInput {
            agent_ledger: None,
            terminal_conversation: None,
            snapshot: &snapshot,
            saved_at: text(fixed, "savedAt"),
            pid: fixed["pid"].as_u64().unwrap() as u32,
            source_dirty_files: fixed["sourceDirtyFiles"].as_u64().unwrap() as usize,
            sandbox_id: text(fixed, "sandboxId"),
            provider: text(fixed, "provider"),
            preview_token: text(fixed, "previewToken"),
            git: git.as_ref(),
            kept_agent_changes: &[],
            gated_checkpoints: &gated,
        })
        .unwrap();
        let file_text = String::from_utf8(bytes).unwrap();
        let parsed = js_json::parse(&file_text).unwrap();
        assert_eq!(to_serde(&parsed), expected["file"], "{index} {name}: 저장 파일");
        assert_eq!(json!(js_keys(&parsed)), expected["fileKeys"], "{index} {name}: 저장 파일의 키 순서");
    }
}

#[tokio::test]
async fn 스냅샷_조립은_좁은_대상만_받고_모르면_모른다() {
    let vectors = vectors();
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    write_files(&root, &vectors["projectFiles"]);
    let project = load(&root).await;
    let env = Env::from_pairs([("JANGSEUNG_AUTH", "none")]);
    let model = ModelDefaults::default();
    let first = &vectors["checkpoint"];
    let make = |mode: &'static str, backend: &'static str, project: &JsValue| {
        new_session_snapshot(
            &env,
            &SnapshotInput { id: "abc12345", project_id: "demo", project, work_dir: "/w", state_dir: None, mode, backend, model: &model, token_limit: None, owner: "local", off_services: &[], first_checkpoint: first, repository: None },
        )
    };
    assert!(make("claude-code", "claude-code", &project).is_ok());
    // 다른 백엔드와 데모는 옮기지 않았다
    for (mode, backend) in [("claude-code", "codex"), ("claude-code", "api"), ("demo", "claude-code"), ("claude-code", "demo")] {
        assert!(is_unknown(&make(mode, backend, &project)), "{mode} {backend}");
    }
    // 프로젝트 값이 이상하다
    assert!(is_unknown(&make("claude-code", "claude-code", &JsValue::Null)));
    // 읽는 방식이 갈릴 수 있는 글자가 든 프로젝트 값
    let mut tainted = to_serde(&project);
    tainted["spec"]["name"] = json!("a\u{FFFD}b");
    assert!(is_unknown(&make("claude-code", "claude-code", &from_serde(&tainted))));
    // 토큰 한도
    let limit = |value: &str| token_limit(&Env::from_pairs([("JANGSEUNG_SESSION_TOKEN_LIMIT", value)]));
    assert_eq!(limit("1_000").unwrap(), Some(1000.0));
    assert!(is_unknown(&limit("0")));
}

#[test]
fn 미리보기_토큰은_16진수_32자이고_매번_다르다() {
    let a = new_preview_token().unwrap();
    let b = new_preview_token().unwrap();
    for token in [&a, &b] {
        assert_eq!(token.len(), 32);
        assert!(token.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)), "{token}");
    }
    assert_ne!(a, b);
}

// ───────────────────────── 프로젝트 값 돌려주기 ─────────────────────────

#[tokio::test]
async fn 프로젝트를_찾으면_읽은_폴더와_값을_돌려준다() {
    let vectors = vectors();
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let projects = root.join("projects");
    write_files(&projects.join("demo"), &vectors["projectFiles"]);
    let env = Env::from_pairs([("JANGSEUNG_PROJECTS_DIR", projects.to_str().unwrap()), ("JANGSEUNG_PROJECT_REGISTRY", root.join("none.json").to_str().unwrap()), ("HOME", root.to_str().unwrap())]);
    let Find::Found(found) = find(&env, "demo").await else { panic!("찾아야 합니다") };
    assert_eq!(found.dir, projects.join("demo").to_str().unwrap());
    assert_eq!(found.project.prop("root").and_then(JsValue::as_str), Some(found.dir.as_str()));
    assert_eq!(found.project.prop("spec").and_then(|spec| spec.prop("name")).and_then(JsValue::as_str), Some("demo"));
    assert!(matches!(found.project.prop("managed"), Some(JsValue::Arr(items)) if items.len() == 2));
    assert!(matches!(find(&env, "nope").await, Find::NotFound));
}

// ───────────────────────── CLI 로그인 확인 ─────────────────────────

fn real_bin_path(path: &Path) -> String {
    real(path).to_str().unwrap().to_owned()
}

async fn run_preflight_case(case: &Value) -> (Result<Result<(), (u16, String)>, ReadFailure>, Option<Result<Preflight, ReadFailure>>, String) {
    let temp = tempfile::tempdir().unwrap();
    let world = real(temp.path());
    let (bin, proj) = (world.join("bin"), world.join("proj"));
    std::fs::create_dir_all(&bin).unwrap();
    // 생성기와 같게 프로젝트 루트에 저장소 설정을 둔다(#1845: 로그인 확인이 이것을 읽는 폴더에서 돌면 안 된다)
    std::fs::create_dir_all(proj.join(".claude")).unwrap();
    std::fs::write(proj.join(".claude/settings.json"), r#"{"apiKeyHelper":"echo planted"}"#).unwrap();
    // 로그인 확인이 띄울 빈 폴더를 만드는 곳. 사례가 끝나면 비어 있어야 한다
    let scratch_root = world.join("tmp");
    std::fs::create_dir_all(&scratch_root).unwrap();
    let in_project = proj.join("bin");
    let project_entry = case.get("pathEntryInProject").and_then(Value::as_bool).unwrap_or(false);
    if project_entry {
        std::fs::create_dir_all(&in_project).unwrap();
    }
    if let Some(script) = case.get("script").and_then(Value::as_str) {
        let script = script.replace("<PROJ>", in_project.to_str().unwrap());
        let mode = if case.get("notExecutable").and_then(Value::as_bool).unwrap_or(false) { 0o644 } else { 0o755 };
        // 방금 쓴 가짜 claude를 제품 코드가 곧바로 실행하므로 ETXTBSY가 사라질 때까지 기다린다(#1573, #1590).
        // 인터프리터가 없는 스크립트는 실행이 일부러 실패하므로 ETXTBSY만 기다린다
        if mode == 0o755 && script.starts_with("#!/nonexistent") {
            common::write_failing_executable(&bin.join("claude"), &script);
        } else {
            common::write_with_mode(&bin.join("claude"), &script, mode);
        }
    }
    let bin_text = bin.to_str().unwrap().to_owned();
    let mut path_value = format!("{bin_text}:/usr/bin:/bin");
    if let Some(entry) = case.get("relativePathEntry").and_then(Value::as_str) {
        path_value = format!("{entry}:{path_value}");
    }
    if project_entry {
        path_value = format!("{}:{path_value}", in_project.display());
    }
    let mut env = vec![("PATH".to_owned(), path_value), ("HOME".to_owned(), world.to_str().unwrap().to_owned()), ("LC_ALL".to_owned(), "C".to_owned())];
    if let Some(Value::Object(extra)) = case.get("env") {
        for (key, value) in extra {
            env.push((key.clone(), value.as_str().unwrap().to_owned()));
        }
    }
    let via_assert = text(case, "via") == "assert";
    let command = case.get("command").and_then(Value::as_str).unwrap_or("claude").replace("<BIN>", &bin_text);
    let timeout = Duration::from_millis(case.get("timeoutMs").and_then(Value::as_u64).unwrap_or(60_000));
    let cwd = if case.get("projectIsBin").and_then(Value::as_bool).unwrap_or(false) { bin.clone() } else { proj.clone() };
    let request = PreflightRequest { command, command_args: Vec::new(), project_root: cwd.to_str().unwrap().to_owned(), temp_root: scratch_root.clone(), env, timeout };
    let normalize = |text: String| text.replace(&real_bin_path(&bin), "<BIN>").replace(world.to_str().unwrap(), "<WORLD>");
    let outcome = if via_assert {
        let result = match assert_backend_ready("claude-code", &request).await {
            Ok(()) => Ok(Ok(())),
            Err(ReadFailure::Failed { status, message }) => Ok(Err((status, normalize(message)))),
            Err(other) => Err(other),
        };
        (result, None, String::new())
    } else {
        let result = preflight_claude_code(&request).await;
        let reason = match &result {
            Ok(Preflight::NotReady(reason)) => normalize(reason.clone()),
            _ => String::new(),
        };
        (Ok(Ok(())), Some(result), reason)
    };
    // 성공·실패·제한 시간·모름 어느 길로 끝나도 띄운 폴더를 남기지 않는다(#1845)
    let left: Vec<_> = std::fs::read_dir(&scratch_root).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert!(left.is_empty(), "{}: 로그인 확인 폴더가 남았다: {left:?}", text(case, "name"));
    outcome
}

#[tokio::test]
async fn cli_로그인_확인이_진짜_ts와_같다() {
    let vectors = vectors();
    let cases = vectors["preflight"].as_array().unwrap();
    assert!(cases.len() >= 30, "사례 수 하한: {}", cases.len());
    let mut unknown = 0;
    for case in cases {
        let name = text(case, "name");
        let expected = &case["expected"];
        let (assert_result, direct, reason) = run_preflight_case(case).await;
        if rust_unknown(case) {
            let unknown_found = match (&assert_result, &direct) {
                (Err(ReadFailure::Unknown(_)), _) => true,
                (_, Some(Err(ReadFailure::Unknown(_)))) => true,
                _ => false,
            };
            assert!(unknown_found, "{name}: 모름이어야 한다: {assert_result:?} {direct:?}");
            unknown += 1;
            continue;
        }
        match direct {
            None => {
                let actual = assert_result.unwrap_or_else(|failure| panic!("{name}: 모름이 나왔습니다: {failure:?}"));
                match actual {
                    Ok(()) => assert_eq!(expected, &json!({ "ok": true }), "{name}"),
                    Err((status, message)) => assert_eq!(expected, &json!({ "ok": false, "status": status, "message": message }), "{name}"),
                }
            }
            Some(result) => match result.unwrap_or_else(|failure| panic!("{name}: 모름이 나왔습니다: {failure:?}")) {
                Preflight::Ready => assert_eq!(expected, &json!({ "ok": true }), "{name}"),
                Preflight::NotReady(_) => assert_eq!(expected, &json!({ "ok": false, "reason": reason }), "{name}"),
            },
        }
    }
    assert_eq!(unknown, 2, "모름으로 정한 사례 수");
}

#[tokio::test]
async fn api와_데모는_확인하지_않고_다른_cli는_모른다() {
    // 존재하지 않는 실행 파일·폴더를 줘도 api·데모는 아무것도 부르지 않는다
    let request = PreflightRequest { command: "claude".to_owned(), command_args: Vec::new(), project_root: "/nonexistent".to_owned(), temp_root: PathBuf::from("/nonexistent"), env: Vec::new(), timeout: Duration::from_secs(1) };
    assert!(assert_backend_ready("api", &request).await.is_ok());
    assert!(assert_backend_ready("demo", &request).await.is_ok());
    for backend in ["codex", "commandcode", "opencode", "gemini", "other"] {
        assert!(is_unknown(&assert_backend_ready(backend, &request).await), "{backend}");
    }
}

fn pid_alive(pid: i32) -> bool {
    // SAFETY: 신호 0은 보내지 않고 존재만 확인한다
    unsafe { libc::kill(pid, 0) == 0 }
}

async fn wait_for(file: &Path, limit: Duration) -> Option<String> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if let Ok(text) = std::fs::read_to_string(file) {
            if !text.trim().is_empty() {
                return Some(text.trim().to_owned());
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    None
}

/// 시험마다 로그인 확인 폴더를 만드는 곳(`<root>/tmp`)
fn scratch_root(root: &Path) -> PathBuf {
    let dir = root.join("tmp");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn scratch_left(root: &Path) -> Vec<std::ffi::OsString> {
    std::fs::read_dir(root.join("tmp")).unwrap().map(|entry| entry.unwrap().file_name()).collect()
}

fn signal_request(root: &Path, script: &str, timeout_ms: u64) -> PreflightRequest {
    let (bin, proj) = (root.join("bin"), root.join("proj"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&proj).unwrap();
    common::write_executable(&bin.join("claude"), script);
    PreflightRequest {
        command: "claude".to_owned(),
        command_args: Vec::new(),
        project_root: proj.to_str().unwrap().to_owned(),
        temp_root: scratch_root(root),
        env: vec![("PATH".to_owned(), format!("{}:/usr/bin:/bin", bin.display()))],
        timeout: Duration::from_millis(timeout_ms),
    }
}

/// 로그인 확인은 원본 프로젝트가 아니라 만들고 지우는 빈 고유 폴더에서 띄운다(#1845). `claude auth status`는 띄운 폴더의
/// `.claude/settings.json`(apiKeyHelper·env)을 읽어 로그인 방식이 바뀐다(2026-12-11 실측). 가짜 claude가 띄워진 폴더와 그 안의 항목 수를 남긴다
#[tokio::test]
async fn 로그인_확인은_프로젝트가_아닌_빈_임시_폴더에서_돌고_지운다() {
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let marker = root.join("where");
    let script = format!("#!/bin/sh\npwd -P > '{m}'\nls -A | wc -l | tr -d ' ' >> '{m}'\nprintf '%s' '{{\"loggedIn\":true}}'\n", m = marker.display());
    let request = signal_request(&root, &script, 10_000);
    let proj = root.join("proj");
    std::fs::create_dir_all(proj.join(".claude")).unwrap();
    std::fs::write(proj.join(".claude/settings.json"), r#"{"apiKeyHelper":"echo planted","env":{"ANTHROPIC_API_KEY":"planted"}}"#).unwrap();
    assert_eq!(preflight_claude_code(&request).await.unwrap(), Preflight::Ready);
    let text = std::fs::read_to_string(&marker).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let ran_in = Path::new(lines[0]);
    assert_ne!(ran_in, proj.as_path(), "프로젝트 폴더에서 띄웠다");
    assert!(!ran_in.starts_with(&proj), "프로젝트 안에서 띄웠다: {ran_in:?}");
    assert_eq!(lines[1], "0", "띄운 폴더가 비어 있지 않았다");
    assert_eq!(ran_in.parent(), Some(real(&request.temp_root).as_path()), "넘긴 임시 폴더 아래에 만든 새 폴더여야 한다");
    assert!(ran_in.file_name().unwrap().to_str().unwrap().starts_with("jangseung-auth-"), "{ran_in:?}");
    assert!(!ran_in.exists(), "띄운 폴더가 남았다: {ran_in:?}");
    assert!(scratch_left(&root).is_empty(), "{:?}", scratch_left(&root));
    // 띄운 폴더의 권한은 0700(Node의 mkdtemp와 같다): 자식이 자기 폴더의 권한을 남긴다
    let mode_script = format!("#!/bin/sh\nstat -c %a . 2>/dev/null > '{m}' || stat -f %Lp . > '{m}'\nprintf '%s' '{{\"loggedIn\":true}}'\n", m = marker.display());
    common::write_executable(&root.join("bin/claude"), &mode_script);
    assert_eq!(preflight_claude_code(&request).await.unwrap(), Preflight::Ready);
    assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "700");
}

/// 제한 시간·실행 파일 없음으로 실패해도 띄운 폴더를 남기지 않는다(#1845)
#[tokio::test]
async fn 로그인_확인이_실패해도_폴더를_남기지_않는다() {
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let marker = root.join("where");
    let script = format!("#!/bin/sh\npwd -P > '{}'\nexec sleep 5\n", marker.display());
    let request = signal_request(&root, &script, 1_500);
    let result = preflight_claude_code(&request).await.unwrap();
    assert!(matches!(&result, Preflight::NotReady(reason) if reason.contains("초 안에 응답하지 않았습니다")), "{result:?}");
    let ran_in = std::fs::read_to_string(&marker).unwrap();
    assert!(!Path::new(ran_in.trim()).exists(), "{ran_in}");
    assert!(scratch_left(&root).is_empty(), "{:?}", scratch_left(&root));
    let missing = PreflightRequest { command: root.join("bin/missing").to_str().unwrap().to_owned(), ..request.clone() };
    let result = preflight_claude_code(&missing).await.unwrap();
    assert!(matches!(&result, Preflight::NotReady(reason) if reason.contains("ENOENT")), "{result:?}");
    assert!(scratch_left(&root).is_empty(), "{:?}", scratch_left(&root));
}

/// 띄울 폴더를 만들지 못하면 Node와 같은 까닭 글을 만들지 않으므로 모른다(열지 않는다)
#[tokio::test]
async fn 로그인_확인_폴더를_만들지_못하면_모른다() {
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let request = PreflightRequest { temp_root: root.join("no-such-dir"), ..signal_request(&root, "#!/bin/sh\nprintf '%s' '{\"loggedIn\":true}'\n", 10_000) };
    assert!(matches!(preflight_claude_code(&request).await, Err(ReadFailure::Unknown(_))));
}

/// 자식의 표준 입력은 비어 있다: 이 프로세스의 표준 입력에 글자가 있어도 자식은 읽지 못한다(Node는 `stdio: ['ignore', …]`)
#[tokio::test]
async fn 자식의_표준_입력은_상속하지_않는다() {
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let script = "#!/bin/sh\nif read -r line; then printf '%s' '{\"loggedIn\":false}'; else printf '%s' '{\"loggedIn\":true}'; fi\n";
    let request = signal_request(&root, script, 10_000);
    // SAFETY: 이 시험만 표준 입력(0번)을 바꾼다. 다른 시험은 표준 입력을 읽지 않는다. 끝나면 되돌린다
    let saved = unsafe { libc::dup(0) };
    let mut fds = [0i32; 2];
    unsafe {
        assert_eq!(libc::pipe(fds.as_mut_ptr()), 0);
        assert_eq!(libc::write(fds[1], b"x\n".as_ptr().cast(), 2), 2);
        libc::dup2(fds[0], 0);
    }
    let result = preflight_claude_code(&request).await;
    unsafe {
        libc::dup2(saved, 0);
        libc::close(saved);
        libc::close(fds[0]);
        libc::close(fds[1]);
    }
    assert_eq!(result.unwrap(), Preflight::Ready);
}

#[tokio::test]
async fn 제한_시간을_넘기면_먼저_sigterm을_보낸다() {
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let (marker, ready) = (root.join("got-term"), root.join("ready"));
    // SIGTERM을 받으면 표시를 남기고 끝낸다. SIGKILL이었다면 표시가 남지 않는다. 덫을 건 뒤에 준비 표시를 남긴다(부하가 커서 덫을 걸기 전에 제한 시간이 오는 일이 없게 제한 시간은 넉넉하다)
    let script = format!("#!/bin/sh\ntrap 'echo term > \"{}\"; exit 0' TERM\necho ready > '{}'\nwhile :; do sleep 0.05; done\n", marker.display(), ready.display());
    // 가짜 claude를 쓰고 ETXTBSY가 사라지기를 기다리는 시간은 재지 않는다(#1590)
    let request = signal_request(&root, &script, 2500);
    let started = Instant::now();
    let result = preflight_claude_code(&request).await.unwrap();
    assert_eq!(result, Preflight::NotReady("로컬 Claude Code를 실행하지 못했습니다: 2.5초 안에 응답하지 않았습니다".to_owned()));
    assert!(ready.exists(), "스크립트가 덫을 걸기 전에 제한 시간이 왔습니다(시험 환경이 너무 느립니다)");
    // 기다리지 않고 바로 실패를 알린다(2초 뒤의 SIGKILL을 기다리지 않는다)
    assert!(started.elapsed() < Duration::from_millis(4000), "{:?}", started.elapsed());
    assert_eq!(wait_for(&marker, Duration::from_secs(3)).await.as_deref(), Some("term"));
}

#[tokio::test]
async fn sigterm을_무시하면_2초_뒤에_sigkill로_끝낸다() {
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let pidfile = root.join("pid");
    // 덫을 건 뒤에 pid를 적는다: pid 파일이 있으면 SIGTERM을 무시하는 중이다
    let script = format!("#!/bin/sh\ntrap '' TERM\necho $$ > '{}'\nwhile :; do sleep 0.05; done\n", pidfile.display());
    let result = preflight_claude_code(&signal_request(&root, &script, 2500)).await.unwrap();
    assert!(matches!(result, Preflight::NotReady(_)));
    let returned = Instant::now();
    let pid: i32 = wait_for(&pidfile, Duration::from_secs(3)).await.expect("스크립트가 덫을 걸기 전에 제한 시간이 왔습니다").parse().unwrap();
    // 1초 뒤에도 살아 있다(SIGTERM만으로는 끝나지 않는다)
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(pid_alive(pid), "SIGTERM을 보낸 직후에 SIGKILL까지 보냈습니다");
    // 2초 뒤 SIGKILL로 끝난다
    let mut dead = false;
    for _ in 0..80 {
        if !pid_alive(pid) {
            dead = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(dead, "SIGKILL이 오지 않았습니다");
    assert!(returned.elapsed() >= Duration::from_millis(1800), "{:?}", returned.elapsed());
}

// ── 독립 보안 검토의 지적(트러블슈팅 386) ───────────────────────────

/// 확인을 기다리던 쪽이 그만두면(요청이 끊겨 핸들러가 버려짐) 자식도 끝난다. 제한 시간은 버려진 쪽 안에 있어 더는 오지 않는다
#[tokio::test]
async fn 확인을_기다리던_쪽이_그만두면_자식도_끝난다() {
    let temp = tempfile::tempdir().unwrap();
    let root = real(temp.path());
    let pid_file = root.join("pid");
    let script = format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n", pid_file.display());
    let request = signal_request(&root, &script, 60_000);
    let task = tokio::spawn(async move { preflight_claude_code(&request).await });
    let pid: i32 = wait_for(&pid_file, Duration::from_secs(10)).await.expect("가짜 CLI가 뜨지 않았습니다").parse().unwrap();
    assert!(pid_alive(pid));
    task.abort();
    let _ = task.await;
    let start = Instant::now();
    while pid_alive(pid) && start.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let alive = pid_alive(pid);
    if alive {
        // 시험이 남긴 자식을 치운다(이 시험이 띄운 pid 하나)
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(!alive, "기다리던 쪽이 그만둔 뒤에도 자식이 살아 있습니다");
}

#[test]
fn 요청의_디버그_출력은_환경_값을_찍지_않는다() {
    let temp = tempfile::tempdir().unwrap();
    let mut request = signal_request(&real(temp.path()), "#!/bin/sh\n", 1_000);
    request.env.push(("JANGSEUNG_GITHUB_TOKEN".to_owned(), "ghp_secret_value".to_owned()));
    let shown = format!("{request:?}");
    assert!(shown.contains("JANGSEUNG_GITHUB_TOKEN"), "{shown}");
    assert!(!shown.contains("ghp_secret_value"), "{shown}");
}
