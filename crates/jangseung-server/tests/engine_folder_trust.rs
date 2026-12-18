//! claude 폴더 신뢰 기록 쓰기(`engine::trust_write`, ADR-262, #1537) 시험.
//! - 벡터 차등: 진짜 TS(`claude-trust.ts`의 `trustSessionFolder`·`sourceFolderTrusted`·`untrustSessionFolders`, `sessions.ts`의 `recordFolderTrust`가 부르는 순서)가
//!   같은 세계에서 만든 **설정 파일의 글자 그대로**와 결과 값(`vectors/folder-trust-vectors.json`, 생성기 `vectors/gen-folder-trust-vectors.ts`)을 Rust와 견준다.
//! - 링크(설정 파일·설정 폴더·임시 파일 자리), 동시 호출, 동시 변경 확인(내용·mtime·inode), 확신 못 하는 입력(쓰지 않고 "모름"), 이 호출이 적은 것만 거두기, 터미널 판정.
//!
//! 임시 폴더만 쓴다. **사용자의 `~/.claude.json`·`~/.claude/`는 읽지도 쓰지도 않는다**: 모든 호출에 임시 폴더 안의 설정 파일을 넘기고,
//! `Fx::new`와 `inside`가 설정 위치가 임시 폴더 밖이면 시험을 멈춘다(`설정_위치가_임시_폴더_밖이면_시작하지_않는다`). 실제 CLI·docker·GitHub를 쓰지 않는다.
//! 동시 변경 시험은 inode·mtime의 재사용에 기대지 않는다: "지우고 다시 만들기"가 아니라 내용 변경·`set_modified`·옮기고 새로 만들기로 쓴다(리눅스는 지운 inode를 다시 준다, 트러블슈팅 382).
use std::cell::Cell;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jangseung_server::auth::Env;
use jangseung_server::engine::trust::{claude_config_file_in, forget_for_delete, Trust};
use jangseung_server::engine::trust_write::{exec_surface_change, forget_folder_trust, record_folder_trust, source_folder_trusted, terminal_gate, trust_session_folder, untrust_recorded, untrust_session_folders, Account, ExecSurface, FolderTrustState, Options, RecordRequest, SourceTrust, TerminalGate, TrustWrite, Undo};
use serde_json::{json, Value};

const VECTORS: &str = include_str!("vectors/folder-trust-vectors.json");

/// 임시 세계. `base`는 실제 경로(`/var`→`/private/var` 같은 링크를 푼 것)다
struct Fx {
    _tmp: tempfile::TempDir,
    base: PathBuf,
}

impl Fx {
    fn new() -> Fx {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        for dir in ["home", "sessions", "src"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        let fx = Fx { _tmp: tmp, base };
        fx.inside(&fx.config());
        fx
    }
    /// 안전장치: 설정 위치가 임시 폴더 밖이면 시험을 멈춘다
    fn inside(&self, path: &Path) {
        assert!(path.starts_with(&self.base), "설정 위치가 임시 폴더 밖입니다: {}", path.display());
    }
    fn config(&self) -> PathBuf {
        self.base.join("home/.claude.json")
    }
    fn sessions(&self) -> String {
        self.base.join("sessions").to_str().unwrap().to_owned()
    }
    fn write_config(&self, text: &str) {
        self.inside(&self.config());
        std::fs::write(self.config(), text).unwrap();
    }
    fn text(&self) -> String {
        std::fs::read_to_string(self.config()).unwrap()
    }
    fn dir(&self, rel: &str) -> String {
        std::fs::create_dir_all(self.base.join(rel)).unwrap();
        self.abs(rel)
    }
    fn abs(&self, rel: &str) -> String {
        self.base.join(rel).to_str().unwrap().to_owned()
    }
    fn home_files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.base.join("home")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }
    fn trust(&self, folder: &str) -> TrustWrite {
        trust_session_folder(&self.config(), folder, &self.sessions(), &Options::default())
    }
}

fn trust_json(key: &str) -> String {
    format!("{{\n  \"projects\": {{\n    \"{key}\": {{\n      \"hasTrustDialogAccepted\": true\n    }}\n  }}\n}}\n")
}

fn done(result: &TrustWrite) -> (bool, Vec<Undo>) {
    match result {
        TrustWrite::Done { changed, undo } => (*changed, undo.clone()),
        other => panic!("썼어야 합니다: {other:?}"),
    }
}

fn refused(result: &TrustWrite) -> (&str, bool) {
    match result {
        TrustWrite::Refused { reason, missing } => (reason, *missing),
        other => panic!("거절해야 합니다: {other:?}"),
    }
}

fn unknown(result: &TrustWrite) -> &str {
    match result {
        TrustWrite::Unknown { reason } => reason,
        other => panic!("모른다고 답해야 합니다: {other:?}"),
    }
}

// ── 벡터 차등 ───────────────────────────────────────────────────────

fn head(text: &str) -> String {
    text.split(": ").next().unwrap().to_owned()
}

fn build(fx: &Fx, layout: &Value, config: Option<&str>) {
    let base = fx.base.to_str().unwrap();
    let sub = |text: &str| text.replace("<BASE>", base);
    let list = |key: &str| layout[key].as_array().cloned().unwrap_or_default();
    for dir in list("dirs") {
        std::fs::create_dir_all(fx.base.join(dir.as_str().unwrap())).unwrap();
    }
    for dir in list("git") {
        std::fs::create_dir_all(fx.base.join(dir.as_str().unwrap()).join(".git")).unwrap();
    }
    if let Some(files) = layout["files"].as_object() {
        for (rel, content) in files {
            let path = fx.base.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content.as_str().unwrap()).unwrap();
        }
    }
    if let Some(links) = layout["links"].as_object() {
        for (rel, target) in links {
            let path = fx.base.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(sub(target.as_str().unwrap()), path).unwrap();
        }
    }
    if let Some(config) = config {
        fx.write_config(&sub(config));
    }
}

fn snapshot(fx: &Fx, step: &mut Value) {
    let text = std::fs::read(fx.config()).ok().map(|bytes| String::from_utf8(bytes).unwrap().replace(fx.base.to_str().unwrap(), "<BASE>"));
    step["file"] = json!(text);
    step["files"] = json!(fx.home_files());
}

fn run_case(case: &Value) -> Vec<Value> {
    let fx = Fx::new();
    let base = fx.base.to_str().unwrap().to_owned();
    build(&fx, &case["layout"], case["config"].as_str());
    // 기본 세계: Node 생성기가 만든 `config: null`이면 파일이 없다. 위 `Fx::new`는 파일을 만들지 않는다
    let unsub = |text: &str| text.replace(&base, "<BASE>");
    let abs = |rel: &str| if rel.is_empty() { String::new() } else { format!("{base}/{rel}") };
    let home = fx.abs("home");
    let env = Env::from_pairs([("HOME", fx.abs("fake-home"))]);
    let mut recorded: Vec<(String, Vec<Undo>)> = Vec::new();
    let mut out = Vec::new();
    for step in case["steps"].as_array().unwrap() {
        let op = step["op"].as_str().unwrap();
        let mut result = match op {
            "trust" => {
                let folder = abs(step["folder"].as_str().unwrap());
                match fx.trust(&folder) {
                    TrustWrite::Done { changed, undo } => {
                        recorded.push((step["folder"].as_str().unwrap().to_owned(), undo));
                        json!({ "op": "trust", "ok": true, "changed": changed })
                    }
                    TrustWrite::Refused { reason, missing } => json!({ "op": "trust", "ok": false, "reason": head(&unsub(&reason)), "missing": missing }),
                    TrustWrite::Unknown { reason } => panic!("{}: 모른다고 답했습니다(벡터 사례는 모두 답해야 합니다): {reason}", case["name"]),
                }
            }
            "untrust" => {
                let folder = step["folder"].as_str().unwrap();
                let undo: Vec<Undo> = recorded.iter().filter(|(name, _)| name == folder).flat_map(|(_, undo)| undo.clone()).collect();
                match untrust_recorded(&fx.config(), &undo, &Options::default()) {
                    TrustWrite::Done { changed, .. } => json!({ "op": "untrust", "ok": true, "changed": changed }),
                    TrustWrite::Refused { reason, missing } => json!({ "op": "untrust", "ok": false, "reason": head(&unsub(&reason)), "missing": missing }),
                    TrustWrite::Unknown { reason } => panic!("{}: 모른다고 답했습니다: {reason}", case["name"]),
                }
            }
            "untrust-folders" => match untrust_session_folders(&fx.config(), &abs(step["folder"].as_str().unwrap()), &fx.sessions(), &Options::default()) {
                TrustWrite::Done { changed, .. } => json!({ "op": "untrust-folders", "ok": true, "changed": changed }),
                TrustWrite::Refused { reason, missing } => json!({ "op": "untrust-folders", "ok": false, "reason": head(&unsub(&reason)), "missing": missing }),
                TrustWrite::Unknown { reason } => panic!("{}: 모른다고 답했습니다: {reason}", case["name"]),
            },
            "source" => match source_folder_trusted(&fx.config(), &abs(step["path"].as_str().unwrap())) {
                SourceTrust::Trusted => json!({ "op": "source", "trusted": true }),
                SourceTrust::NotTrusted { reason, missing, not_trusted } => json!({ "op": "source", "trusted": false, "reason": head(&unsub(&reason)), "missing": missing, "notTrusted": not_trusted }),
                SourceTrust::Unknown { reason } => panic!("{}: 모른다고 답했습니다: {reason}", case["name"]),
            },
            "record" => {
                let pairs: Vec<(String, String)> = step["pairs"].as_array().unwrap().iter().map(|p| (abs(p[0].as_str().unwrap()), abs(p[1].as_str().unwrap()))).collect();
                let sessions = fx.sessions();
                let request = RecordRequest { env: &env, sessions_root: &sessions, gate: all_open(), seeded: step["seeded"].as_bool().unwrap_or(false), account: Account::ConfigDir(home.clone()), pairs: &pairs };
                let outcome = record_folder_trust(&request, &Options::default());
                if let Some(reason) = &outcome.unknown {
                    panic!("{}: 모른다고 답했습니다: {reason}", case["name"]);
                }
                let folder_trust = match &outcome.folder_trust {
                    None => Value::Null,
                    Some(FolderTrustState::Recorded) => json!({ "recorded": true }),
                    Some(FolderTrustState::NotRecorded { reason }) => json!({ "recorded": false, "reason": head(&unsub(reason)) }),
                };
                json!({ "op": "record", "folderTrust": folder_trust, "notices": outcome.notice.iter().map(|n| head(&unsub(n))).collect::<Vec<_>>() })
            }
            other => panic!("모르는 단계 {other}"),
        };
        snapshot(&fx, &mut result);
        out.push(result);
    }
    out
}

fn all_open() -> TerminalGate {
    TerminalGate { terminal_allowed: true, mode_host: true, cli_is_claude: true, self_agent: false }
}

#[test]
fn 벡터는_진짜_ts와_같은_파일_글자와_결과를_낸다() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    // 사례 수 하한: 줄어들면 비교가 조용히 약해진 것이다
    assert!(cases.len() >= 130, "사례가 {}개입니다", cases.len());
    let steps: usize = cases.iter().map(|c| c["steps"].as_array().unwrap().len()).sum();
    assert!(steps >= 145, "단계가 {steps}개입니다");
    let writes = cases.iter().flat_map(|c| c["expected"].as_array().unwrap()).filter(|s| s["op"] == "trust" && s["ok"] == true && s["changed"] == true).count();
    let refusals = cases.iter().flat_map(|c| c["expected"].as_array().unwrap()).filter(|s| s["op"] == "trust" && s["ok"] == false).count();
    assert!(writes >= 40 && refusals >= 35, "쓴 것 {writes}, 거절한 것 {refusals}");
    let mut failures = Vec::new();
    for case in cases {
        let actual = run_case(case);
        let expected = case["expected"].as_array().unwrap();
        if &actual != expected {
            failures.push(format!("{}\n  Node:  {}\n  Rust:  {}", case["name"], Value::Array(expected.clone()), Value::Array(actual)));
        }
    }
    assert!(failures.is_empty(), "{}개 사례가 다릅니다:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn utf8이_아닌_설정_파일은_node도_쓰지_않고_바이트를_그대로_둔다() {
    // Node도 UTF-8이 아닌 바이트가 든 설정 파일을 쓰지 않는다(#1539). 예전에는 U+FFFD로 바꿔 읽고 그대로 다시 써서 원래 바이트를 잃었다.
    // Rust는 모른다고 답하고 쓰지 않는다: `utf8이_아닌_설정_파일은_모른다고_답하고_바이트를_그대로_둔다`
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let gap = &vectors["gaps"]["invalidUtf8Refused"];
    assert_eq!(gap["ok"], false);
    assert_eq!(gap["containsOriginalBytes"], true);
    assert_eq!(gap["containsReplacementChar"], false);
}

// ── 설정 위치 ───────────────────────────────────────────────────────

#[test]
fn 설정_위치가_임시_폴더_밖이면_시작하지_않는다() {
    let fx = Fx::new();
    // 시험의 안전장치 자체를 시험한다: 임시 폴더 밖의 경로(사용자의 홈 같은)를 주면 멈춘다
    let outside = Path::new("/definitely/not/in/the/temp/world/.claude.json");
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fx.inside(outside)));
    assert!(stopped.is_err(), "임시 폴더 밖을 막지 못했습니다");
    // 설정 위치 결정: 이 시험의 모든 호출이 쓰는 것은 `Fx::config`(임시 폴더 안)뿐이다
    assert!(fx.config().starts_with(&fx.base));
    let env = Env::from_pairs([("HOME", fx.abs("fake-home"))]);
    let file = claude_config_file_in(Some(&fx.abs("home")), &env).unwrap();
    fx.inside(&file);
    assert_eq!(file, fx.config());
}

#[test]
fn 설정_위치는_계정_폴더가_먼저이고_빈_계정_값은_없는_것이다() {
    let env = Env::from_pairs([("HOME", "/h"), ("JANGSEUNG_CLAUDE_CONFIG_DIR", "/c")]);
    assert_eq!(claude_config_file_in(Some("/acct"), &env).unwrap(), Path::new("/acct/.claude.json"));
    assert_eq!(claude_config_file_in(Some(""), &env).unwrap(), Path::new("/c/.claude.json"));
    assert_eq!(claude_config_file_in(None, &env).unwrap(), Path::new("/c/.claude.json"));
    // 계정 값은 `trim`하지 않는다(Node는 그대로 쓴다): 공백이 든 값은 상대 경로라 모른다
    assert!(claude_config_file_in(Some(" /acct"), &env).is_err());
    assert!(claude_config_file_in(Some("rel"), &env).is_err());
}

// ── 링크 ───────────────────────────────────────────────────────────

#[test]
fn 설정_파일이_링크면_링크를_지키고_가리키는_파일을_바꾼다() {
    let fx = Fx::new();
    std::fs::create_dir_all(fx.base.join("dotfiles")).unwrap();
    let target = fx.base.join("dotfiles/claude.json");
    std::fs::write(&target, "{\"a\":1}").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
    symlink(&target, fx.config()).unwrap();
    let folder = fx.dir("sessions/a-1");
    done(&fx.trust(&folder));
    assert!(std::fs::symlink_metadata(fx.config()).unwrap().file_type().is_symlink(), "링크가 바뀌었습니다");
    assert_eq!(std::fs::read_link(fx.config()).unwrap(), target);
    assert!(std::fs::read_to_string(&target).unwrap().contains("hasTrustDialogAccepted"));
    assert_eq!(std::fs::metadata(&target).unwrap().mode() & 0o7777, 0o640, "권한 비트가 지켜져야 합니다");
    // 임시 파일이 어느 폴더에도 남지 않는다
    assert_eq!(fx.home_files(), vec![".claude.json"]);
    let mut dotfiles: Vec<_> = std::fs::read_dir(fx.base.join("dotfiles")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    dotfiles.sort();
    assert_eq!(dotfiles, vec!["claude.json"]);
}

#[test]
fn 설정_폴더가_링크여도_실제_폴더의_파일을_바꾼다() {
    let fx = Fx::new();
    std::fs::create_dir_all(fx.base.join("real-home")).unwrap();
    std::fs::write(fx.base.join("real-home/.claude.json"), "{}").unwrap();
    symlink(fx.base.join("real-home"), fx.base.join("home-link")).unwrap();
    let file = fx.base.join("home-link/.claude.json");
    fx.inside(&file);
    let folder = fx.dir("sessions/a-1");
    done(&trust_session_folder(&file, &folder, &fx.sessions(), &Options::default()));
    assert!(std::fs::symlink_metadata(fx.base.join("home-link")).unwrap().file_type().is_symlink());
    assert!(std::fs::read_to_string(fx.base.join("real-home/.claude.json")).unwrap().contains(&folder));
    let names: Vec<_> = std::fs::read_dir(fx.base.join("real-home")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 1, "임시 파일이 남았습니다: {names:?}");
}

#[test]
fn 끊어진_링크와_폴더와_파이프인_설정_파일은_쓰지_않는다() {
    let fx = Fx::new();
    let folder = fx.dir("sessions/a-1");
    // 끊어진 링크: 없는 것과 같다(없으면 만들지 않는다)
    symlink(fx.base.join("nowhere.json"), fx.config()).unwrap();
    let result = fx.trust(&folder);
    let (_, missing) = refused(&result);
    assert!(missing, "끊어진 링크는 파일이 없는 것이다");
    assert!(!fx.base.join("nowhere.json").exists(), "링크 너머에 파일을 만들었습니다");
    std::fs::remove_file(fx.config()).unwrap();
    // 폴더
    std::fs::create_dir(fx.config()).unwrap();
    let result = fx.trust(&folder);
    let (reason, missing) = refused(&result);
    assert!(!missing && reason.contains("일반 파일이 아닙니다"), "{reason}");
    std::fs::remove_dir(fx.config()).unwrap();
    // 파이프(열면 멈춘다): 열지 않고 거절한다
    let fifo = std::ffi::CString::new(fx.config().to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let result = fx.trust(&folder);
    let (reason, _) = refused(&result);
    assert!(reason.contains("일반 파일이 아닙니다"), "{reason}");
    let source = source_folder_trusted(&fx.config(), &fx.abs("src"));
    assert!(matches!(source, SourceTrust::NotTrusted { missing: false, not_trusted: false, .. }), "{source:?}");
}

#[test]
fn 임시_파일_자리가_이미_있으면_쓰지_않고_있던_것을_지우지_않는다() {
    let fx = Fx::new();
    fx.write_config("{}");
    let folder = fx.dir("sessions/a-1");
    let temp = fx.base.join(format!("home/.claude.json.b-studio-{}-fixedslot.tmp", std::process::id()));
    let options = Options { temp_suffix: Some("fixedslot"), ..Options::default() };
    // 자리에 다른 파일이 이미 있다
    std::fs::write(&temp, "keep me").unwrap();
    let result = trust_session_folder(&fx.config(), &folder, &fx.sessions(), &options);
    let (reason, _) = refused(&result);
    assert!(reason.contains("쓰지 못했습니다"), "{reason}");
    assert_eq!(std::fs::read_to_string(&temp).unwrap(), "keep me", "있던 파일을 지웠습니다");
    assert_eq!(fx.text(), "{}", "설정 파일이 바뀌었습니다");
    std::fs::remove_file(&temp).unwrap();
    // 자리에 링크가 이미 있다: 링크 너머를 열지 않는다
    let victim = fx.base.join("victim.txt");
    std::fs::write(&victim, "victim").unwrap();
    symlink(&victim, &temp).unwrap();
    let result = trust_session_folder(&fx.config(), &folder, &fx.sessions(), &options);
    refused(&result);
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "victim", "링크 너머를 덮어썼습니다");
    assert!(std::fs::symlink_metadata(&temp).unwrap().file_type().is_symlink(), "링크를 지웠습니다");
    assert_eq!(fx.text(), "{}");
    // 끊어진 링크가 있어도 그 너머에 만들지 않는다
    std::fs::remove_file(&temp).unwrap();
    symlink(fx.base.join("not-created.txt"), &temp).unwrap();
    refused(&trust_session_folder(&fx.config(), &folder, &fx.sessions(), &options));
    assert!(!fx.base.join("not-created.txt").exists(), "끊어진 링크 너머에 파일을 만들었습니다");
}

#[test]
fn 권한_비트를_지킨다() {
    // 0o664·0o666은 umask(보통 022)가 그룹·기타의 쓰기를 깎는 모양이라, 만든 뒤 권한을 다시 적지 않으면 달라진다
    for mode in [0o600, 0o640, 0o644, 0o664, 0o666] {
        let fx = Fx::new();
        fx.write_config("{}");
        std::fs::set_permissions(fx.config(), std::fs::Permissions::from_mode(mode)).unwrap();
        let folder = fx.dir("sessions/a-1");
        done(&fx.trust(&folder));
        assert_eq!(std::fs::metadata(fx.config()).unwrap().mode() & 0o7777, mode);
    }
}

// ── 동시 호출 ───────────────────────────────────────────────────────

#[test]
fn 서로_다른_폴더를_동시에_적어도_하나도_잃지_않는다() {
    let fx = Arc::new(Fx::new());
    fx.write_config(&trust_json("/x"));
    let folders: Vec<String> = (0..12).map(|n| fx.dir(&format!("sessions/p-{n}"))).collect();
    let handles: Vec<_> = folders
        .iter()
        .cloned()
        .map(|folder| {
            let fx = Arc::clone(&fx);
            std::thread::spawn(move || fx.trust(&folder))
        })
        .collect();
    for handle in handles {
        let (changed, undo) = done(&handle.join().unwrap());
        assert!(changed && undo.len() == 1);
    }
    let value: Value = serde_json::from_str(&fx.text()).unwrap();
    for folder in &folders {
        assert_eq!(value["projects"][folder]["hasTrustDialogAccepted"], true, "{folder}를 잃었습니다");
    }
    assert_eq!(value["projects"]["/x"]["hasTrustDialogAccepted"], true, "원래 항목을 잃었습니다");
    assert_eq!(fx.home_files(), vec![".claude.json"], "임시 파일이 남았습니다");
}

#[test]
fn 같은_폴더를_동시에_적으면_하나만_바꾸고_나머지는_바꾼_것이_없다() {
    let fx = Arc::new(Fx::new());
    fx.write_config("{}");
    let folder = fx.dir("sessions/same");
    let handles: Vec<_> = (0..10)
        .map(|_| {
            let (fx, folder) = (Arc::clone(&fx), folder.clone());
            std::thread::spawn(move || fx.trust(&folder))
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| done(&h.join().unwrap())).collect();
    assert_eq!(results.iter().filter(|(changed, _)| *changed).count(), 1);
    // 바꾸지 않은 호출은 거둘 것이 없다(남이 적은 것을 거두지 않는다)
    assert!(results.iter().filter(|(changed, _)| !*changed).all(|(_, undo)| undo.is_empty()));
    let value: Value = serde_json::from_str(&fx.text()).unwrap();
    assert_eq!(value["projects"].as_object().unwrap().len(), 1);
}

#[test]
fn 거두기는_여러_번_동시에_불려도_같은_결과다() {
    let fx = Arc::new(Fx::new());
    fx.write_config("{\n  \"keep\": 1\n}\n");
    let before = fx.text();
    let folders: Vec<String> = (0..6).map(|n| fx.dir(&format!("sessions/p-{n}"))).collect();
    let undos: Vec<Vec<Undo>> = folders.iter().map(|f| done(&fx.trust(f)).1).collect();
    let handles: Vec<_> = undos
        .iter()
        .cloned()
        .flat_map(|undo| (0..3).map(move |_| undo.clone()))
        .map(|undo| {
            let fx = Arc::clone(&fx);
            std::thread::spawn(move || untrust_recorded(&fx.config(), &undo, &Options::default()))
        })
        .collect();
    for handle in handles {
        assert!(matches!(handle.join().unwrap(), TrustWrite::Done { .. }));
    }
    let value: Value = serde_json::from_str(&fx.text()).unwrap();
    assert!(value["projects"].as_object().unwrap().is_empty(), "{value}");
    assert_eq!(value["keep"], 1);
    // 처음 상태와 다른 것은 `projects: {}`가 생긴 것뿐이다
    assert_eq!(fx.text(), "{\n  \"keep\": 1,\n  \"projects\": {}\n}\n");
    assert_ne!(fx.text(), before);
    // 한 번 더 불러도 같다
    for undo in &undos {
        assert!(matches!(untrust_recorded(&fx.config(), undo, &Options::default()), TrustWrite::Done { changed: false, .. }));
    }
    assert_eq!(fx.home_files(), vec![".claude.json"]);
}

// ── 동시 변경 확인 ──────────────────────────────────────────────────

fn replace_content(file: &Path, text: &str) {
    // 옮기고 새로 만든다: 같은 inode를 다시 받지 않게 새 파일을 먼저 만든 뒤 덮어 옮긴다
    let side = file.with_extension("other");
    std::fs::write(&side, text).unwrap();
    std::fs::rename(&side, file).unwrap();
}

#[test]
fn 쓰는_사이에_다른_쪽이_내용을_바꾸면_다시_읽고_그_변경을_잃지_않는다() {
    let fx = Fx::new();
    fx.write_config("{\n  \"a\": 1\n}\n");
    let folder = fx.dir("sessions/a-1");
    let calls = Cell::new(0);
    let file = fx.config();
    let hook = || {
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            replace_content(&file, "{\n  \"a\": 1,\n  \"claudeWrote\": true\n}\n");
        }
    };
    let options = Options { before_commit: Some(&hook), ..Options::default() };
    let result = trust_session_folder(&fx.config(), &folder, &fx.sessions(), &options);
    assert!(done(&result).0);
    assert_eq!(calls.get(), 2, "한 번 다시 읽어야 합니다");
    let value: Value = serde_json::from_str(&fx.text()).unwrap();
    assert_eq!(value["claudeWrote"], true, "다른 쪽의 변경을 잃었습니다");
    assert_eq!(value["projects"][&folder]["hasTrustDialogAccepted"], true);
    assert_eq!(fx.home_files(), vec![".claude.json", ], "임시 파일이 남았습니다");
}

#[test]
fn 내용은_같고_inode만_바뀌어도_다시_읽는다() {
    let fx = Fx::new();
    fx.write_config("{\"a\":1}");
    let folder = fx.dir("sessions/a-1");
    let calls = Cell::new(0);
    let file = fx.config();
    let hook = || {
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            replace_content(&file, "{\"a\":1}");
        }
    };
    let options = Options { before_commit: Some(&hook), ..Options::default() };
    done(&trust_session_folder(&fx.config(), &folder, &fx.sessions(), &options));
    assert_eq!(calls.get(), 2);
}

#[test]
fn 내용은_같고_mtime만_바뀌어도_다시_읽는다() {
    let fx = Fx::new();
    fx.write_config("{\"a\":1}");
    let folder = fx.dir("sessions/a-1");
    let calls = Cell::new(0);
    let file = fx.config();
    let hook = || {
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            let opened = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
            opened.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(3600)).unwrap();
        }
    };
    let options = Options { before_commit: Some(&hook), ..Options::default() };
    done(&trust_session_folder(&fx.config(), &folder, &fx.sessions(), &options));
    assert_eq!(calls.get(), 2);
}

#[test]
fn 계속_바뀌면_상한에서_쓰지_않고_알리며_임시_파일을_남기지_않는다() {
    let fx = Fx::new();
    fx.write_config("{}");
    let folder = fx.dir("sessions/a-1");
    let calls = Cell::new(0usize);
    let file = fx.config();
    let hook = || {
        calls.set(calls.get() + 1);
        replace_content(&file, &format!("{{\"n\":{}}}", calls.get()));
    };
    let options = Options { max_attempts: 3, before_commit: Some(&hook), ..Options::default() };
    let result = trust_session_folder(&fx.config(), &folder, &fx.sessions(), &options);
    let (reason, missing) = refused(&result);
    assert!(reason.contains("계속 바뀌어(3번 다시 읽음) 쓰지 않았습니다") && !missing, "{reason}");
    assert_eq!(calls.get(), 3);
    assert_eq!(fx.text(), "{\"n\":3}", "마지막으로 쓴 쪽의 내용이 그대로여야 합니다");
    assert_eq!(fx.home_files(), vec![".claude.json"]);
}

#[test]
fn 쓰는_사이에_파일이_지워지면_다시_읽고_없으면_만들지_않는다() {
    let fx = Fx::new();
    fx.write_config("{}");
    let folder = fx.dir("sessions/a-1");
    let file = fx.config();
    let hook = || {
        let _ = std::fs::remove_file(&file);
    };
    let options = Options { before_commit: Some(&hook), ..Options::default() };
    let result = trust_session_folder(&fx.config(), &folder, &fx.sessions(), &options);
    let (_, missing) = refused(&result);
    assert!(missing);
    assert!(!fx.config().exists(), "지워진 파일을 다시 만들었습니다");
    assert_eq!(fx.home_files(), Vec::<String>::new());
}

// ── 확신하지 못하면 쓰지 않는다 ─────────────────────────────────────

#[test]
fn utf8이_아닌_설정_파일은_모른다고_답하고_바이트를_그대로_둔다() {
    let fx = Fx::new();
    let bytes: Vec<u8> = [b"{\"projects\":{},\"note\":\"".as_slice(), &[0xff, 0xfe], b"\"}"].concat();
    std::fs::write(fx.config(), &bytes).unwrap();
    let folder = fx.dir("sessions/a-1");
    let result = fx.trust(&folder);
    assert!(unknown(&result).contains("UTF-8"), "{result:?}");
    assert_eq!(std::fs::read(fx.config()).unwrap(), bytes, "바이트가 바뀌었습니다");
    assert_eq!(fx.home_files(), vec![".claude.json"]);
    // 읽기 쪽도 모른다고 답한다(믿은 기록인지 확신하지 못한다)
    assert!(matches!(source_folder_trusted(&fx.config(), &fx.abs("src")), SourceTrust::Unknown { .. }));
    // 거두기도 쓰지 않는다
    let undo = vec![Undo { key: folder, before: None, after: jangseung_guard::js_json::JsValue::Null }];
    assert!(matches!(untrust_recorded(&fx.config(), &undo, &Options::default()), TrustWrite::Unknown { .. }));
    assert_eq!(std::fs::read(fx.config()).unwrap(), bytes);
}

#[test]
fn 상한을_넘는_설정_파일은_읽기_전에_모른다고_답한다() {
    let fx = Fx::new();
    let file = std::fs::File::create(fx.config()).unwrap();
    file.set_len(65 * 1024 * 1024).unwrap();
    drop(file);
    let folder = fx.dir("sessions/a-1");
    let result = fx.trust(&folder);
    assert!(unknown(&result).contains("너무 커서"), "{result:?}");
    assert_eq!(std::fs::metadata(fx.config()).unwrap().len(), 65 * 1024 * 1024, "파일이 바뀌었습니다");
    assert!(matches!(source_folder_trusted(&fx.config(), &fx.abs("src")), SourceTrust::Unknown { .. }));
}

#[test]
fn 너무_깊은_json은_모른다고_답한다() {
    let fx = Fx::new();
    let deep = format!("{{\"projects\":{{}},\"d\":{}{}}}", "[".repeat(2500), "]".repeat(2500));
    fx.write_config(&deep);
    let folder = fx.dir("sessions/a-1");
    assert!(matches!(fx.trust(&folder), TrustWrite::Unknown { .. }));
    assert_eq!(fx.text(), deep);
}

#[test]
fn 상대_경로는_모른다() {
    let fx = Fx::new();
    fx.write_config("{}");
    assert!(matches!(trust_session_folder(&fx.config(), "sessions/a-1", &fx.sessions(), &Options::default()), TrustWrite::Unknown { .. }));
    assert!(matches!(trust_session_folder(&fx.config(), &fx.abs("sessions/a-1"), "sessions", &Options::default()), TrustWrite::Unknown { .. }));
    assert_eq!(fx.text(), "{}");
}

#[test]
fn 실제_경로가_utf8이_아니면_모른다() {
    use std::os::unix::ffi::OsStrExt;
    let fx = Fx::new();
    fx.write_config("{}");
    // 세션 폴더 루트의 실제 경로에 UTF-8이 아닌 이름이 든 경우: 글자 경로는 `&str`로 줄 수 없으니 UTF-8 이름의 링크 아래로 간접 확인하지 않고,
    // 루트 자체가 UTF-8이 아닌 폴더 아래 UTF-8 이름의 폴더로 확인한다
    let odd_root = fx.base.join(std::ffi::OsStr::from_bytes(b"odd-\xff-root"));
    if std::fs::create_dir_all(odd_root.join("a-1")).is_err() {
        // macOS의 APFS는 UTF-8이 아닌 이름을 만들지 못한다(Illegal byte sequence). 이 시험은 리눅스(CI)에서 돈다
        eprintln!("이 파일 시스템은 UTF-8이 아닌 이름을 만들 수 없어 건너뜁니다");
        return;
    }
    symlink(&odd_root, fx.base.join("root-link")).unwrap();
    // 루트로 링크를 주면 글자 경로는 UTF-8이고 실제 경로는 아니다
    let root = fx.abs("root-link");
    let folder = format!("{root}/a-1");
    let result = trust_session_folder(&fx.config(), &folder, &root, &Options::default());
    assert!(matches!(result, TrustWrite::Unknown { .. }), "{result:?}");
    assert_eq!(fx.text(), "{}");
}

// ── 이 호출이 적은 것만 거둔다 ──────────────────────────────────────

#[test]
fn 거두면_적기_전_글자_그대로_돌아간다() {
    let originals = [
        "{\n  \"numStartups\": 1\n}\n",
        "{\n  \"projects\": {\n    \"/x\": {\n      \"hasTrustDialogAccepted\": true\n    }\n  }\n}\n",
        "{\"projects\":{}}",
        "{\n\t\"projects\": {}\n}",
        "{}",
    ];
    for original in originals {
        let fx = Fx::new();
        fx.write_config(original);
        let folder = fx.dir("sessions/a-1");
        let (_, undo) = done(&fx.trust(&folder));
        assert_ne!(fx.text(), original);
        done(&untrust_recorded(&fx.config(), &undo, &Options::default()));
        let value: Value = serde_json::from_str(&fx.text()).unwrap();
        let expected: Value = serde_json::from_str(original).unwrap();
        // `projects`가 없던 파일에는 빈 `projects`가 남는다(Node의 거두기도 같다). 그 밖은 같다
        let mut actual = value.clone();
        if expected.get("projects").is_none() {
            assert_eq!(actual["projects"], json!({}));
            actual.as_object_mut().unwrap().remove("projects");
        }
        assert_eq!(actual, expected, "{original}");
        if expected.get("projects").is_some() {
            assert_eq!(fx.text(), original, "글자까지 같아야 합니다");
        }
    }
}

#[test]
fn 거두기는_이_호출이_적은_키만_지운다() {
    let fx = Fx::new();
    let folder = fx.dir("sessions/a-1");
    let child = fx.dir("sessions/a-1/work");
    let sibling = fx.dir("sessions/a-12");
    // 이 호출이 적은 것 말고도 그 폴더 아래에 키가 있다(사람이 믿은 것, 다른 호출이 적은 것): 거두면 안 된다
    fx.write_config(&format!("{{\n  \"projects\": {{\n    \"{child}\": {{\n      \"hasTrustDialogAccepted\": true\n    }},\n    \"{sibling}\": {{\n      \"hasTrustDialogAccepted\": true\n    }}\n  }}\n}}\n"));
    let (_, undo) = done(&fx.trust(&folder));
    assert_eq!(undo.len(), 1);
    assert_eq!(undo[0].key, folder);
    done(&untrust_recorded(&fx.config(), &undo, &Options::default()));
    let value: Value = serde_json::from_str(&fx.text()).unwrap();
    let projects = value["projects"].as_object().unwrap();
    assert!(!projects.contains_key(&folder));
    assert!(projects.contains_key(&child), "이 호출이 적지 않은 아래 키를 지웠습니다");
    assert!(projects.contains_key(&sibling), "이름이 앞부분만 같은 폴더를 지웠습니다");
}

#[test]
fn 이미_믿어진_폴더는_거둘_것이_없고_옛_항목을_지우지_않는다() {
    let fx = Fx::new();
    let folder = fx.dir("sessions/a-1");
    let original = trust_json(&folder);
    fx.write_config(&original);
    let (changed, undo) = done(&fx.trust(&folder));
    assert!(!changed && undo.is_empty());
    assert!(matches!(untrust_recorded(&fx.config(), &undo, &Options::default()), TrustWrite::Done { changed: false, .. }));
    assert_eq!(fx.text(), original);
}

#[test]
fn 거두기는_이미_있던_항목은_원래_값으로_되돌린다() {
    let fx = Fx::new();
    let folder = fx.dir("sessions/a-1");
    let original = format!("{{\n  \"projects\": {{\n    \"{folder}\": {{\n      \"allowedTools\": [\n        \"x\"\n      ],\n      \"hasTrustDialogAccepted\": false\n    }}\n  }}\n}}\n");
    fx.write_config(&original);
    let (_, undo) = done(&fx.trust(&folder));
    assert!(fx.text().contains("true"));
    done(&untrust_recorded(&fx.config(), &undo, &Options::default()));
    assert_eq!(fx.text(), original);
}

#[test]
fn 거두는_사이_다른_쪽이_항목을_고쳤으면_그_폴더의_믿음만_거둔다() {
    let fx = Fx::new();
    let folder = fx.dir("sessions/a-1");
    fx.write_config("{}");
    let (_, undo) = done(&fx.trust(&folder));
    // claude가 같은 항목에 다른 값을 더했다
    let mut value: Value = serde_json::from_str(&fx.text()).unwrap();
    value["projects"][&folder]["history"] = json!(["h"]);
    std::fs::write(fx.config(), serde_json::to_string_pretty(&value).unwrap() + "\n").unwrap();
    done(&untrust_recorded(&fx.config(), &undo, &Options::default()));
    let after: Value = serde_json::from_str(&fx.text()).unwrap();
    assert_eq!(after["projects"][&folder]["history"], json!(["h"]), "남의 값을 지웠습니다");
    assert!(after["projects"][&folder].get("hasTrustDialogAccepted").is_none(), "믿음을 거두지 않았습니다");
    // 다른 쪽이 믿음을 이미 거뒀거나 키를 지웠으면 아무것도 하지 않는다
    let before = fx.text();
    assert!(matches!(untrust_recorded(&fx.config(), &undo, &Options::default()), TrustWrite::Done { changed: false, .. }));
    assert_eq!(fx.text(), before);
}

#[test]
fn 거둘_설정_파일이_없거나_깨졌으면_쓰지_않는다() {
    let fx = Fx::new();
    let folder = fx.dir("sessions/a-1");
    let undo = vec![Undo { key: folder, before: None, after: jangseung_guard::js_json::JsValue::Null }];
    let result = untrust_recorded(&fx.config(), &undo, &Options::default());
    assert!(refused(&result).1);
    assert!(!fx.config().exists(), "없는 파일을 만들었습니다");
    fx.write_config("{\"projects\": ");
    refused(&untrust_recorded(&fx.config(), &undo, &Options::default()));
    assert_eq!(fx.text(), "{\"projects\": ");
}

// ── 쓰기 흐름 ───────────────────────────────────────────────────────

fn trusted_world() -> (Fx, Env, String) {
    let fx = Fx::new();
    std::fs::create_dir_all(fx.base.join("src/.git")).unwrap();
    fx.write_config(&trust_json(&fx.abs("src")));
    let env = Env::from_pairs([("HOME", fx.abs("fake-home"))]);
    let home = fx.abs("home");
    (fx, env, home)
}

fn record(fx: &Fx, env: &Env, account: Account, gate: TerminalGate, seeded: bool, pairs: &[(String, String)]) -> jangseung_server::engine::trust_write::RecordOutcome {
    let sessions = fx.sessions();
    record_folder_trust(&RecordRequest { env, sessions_root: &sessions, gate, seeded, account, pairs }, &Options::default())
}

#[test]
fn 터미널_판정이_맞지_않으면_아무것도_하지_않고_설정_파일도_열지_않는다() {
    let (fx, env, home) = trusted_world();
    let folder = fx.dir("sessions/a-1");
    let pairs = vec![(folder, fx.abs("src"))];
    let before = fx.text();
    for gate in [
        TerminalGate { terminal_allowed: false, ..all_open() },
        TerminalGate { mode_host: false, ..all_open() },
        TerminalGate { cli_is_claude: false, ..all_open() },
        TerminalGate { self_agent: true, ..all_open() },
    ] {
        let outcome = record(&fx, &env, Account::ConfigDir(home.clone()), gate, false, &pairs);
        assert_eq!(outcome.folder_trust, None, "{gate:?}");
        assert!(outcome.notice.is_none() && outcome.undo.is_empty() && outcome.unknown.is_none());
        assert_eq!(fx.text(), before);
    }
    // 판정이 맞으면 적는다
    let outcome = record(&fx, &env, Account::ConfigDir(home), all_open(), false, &pairs);
    assert_eq!(outcome.folder_trust, Some(FolderTrustState::Recorded));
    assert_eq!(outcome.undo.len(), 1);
    assert_ne!(fx.text(), before);
}

#[test]
fn 터미널_판정은_node의_terminal_cli_kind와_self_agent_terminal을_따른다() {
    // (허용, 이 컴퓨터 방식, 백엔드, 실험, 모델 프록시)
    let gate = |allowed, host, backend, experimental, proxy| terminal_gate(allowed, host, backend, experimental, proxy);
    assert_eq!(gate(true, true, "claude-code", false, false), all_open());
    // codex는 claude가 아니다
    assert!(!gate(true, true, "codex", false, false).cli_is_claude);
    // 실험 백엔드는 실험 스위치가 켜졌을 때만 다른 CLI다(꺼져 있으면 claude로 떨어진다: 거기서 세션 터미널이 열기 전에 거절한다)
    for backend in ["commandcode", "opencode", "gemini"] {
        assert!(!gate(true, true, backend, true, false).cli_is_claude, "{backend}");
        assert!(gate(true, true, backend, false, false).cli_is_claude, "{backend}");
    }
    // API 모드는 이 컴퓨터 방식에서 자체 CLI다
    assert!(gate(true, true, "api", false, false).self_agent);
    assert!(!gate(true, true, "claude-code", false, true).self_agent);
    // 컨테이너 방식은 모델 프록시가 준비됐을 때만 api가 자체 CLI다
    assert!(!gate(true, false, "api", false, false).self_agent);
    assert!(gate(true, false, "api", false, true).self_agent);
    // 컨테이너 방식은 이 기록이 닿지 않는다
    assert!(!gate(true, false, "claude-code", false, false).mode_host);
    assert!(!gate(false, true, "claude-code", false, false).terminal_allowed);
}

#[test]
fn 이어받은_세션과_원본을_믿지_않은_세션과_설정_파일이_없는_세션은_쓰지_않는다() {
    let (fx, env, home) = trusted_world();
    let folder = fx.dir("sessions/a-1");
    let pairs = vec![(folder.clone(), fx.abs("src"))];
    let before = fx.text();
    let seeded = record(&fx, &env, Account::ConfigDir(home.clone()), all_open(), true, &pairs);
    assert!(matches!(seeded.folder_trust, Some(FolderTrustState::NotRecorded { .. })) && seeded.notice.is_none());
    assert_eq!(fx.text(), before);
    // 원본을 믿은 기록이 없다: 알림 없이 쓰지 않는다
    fx.write_config("{\"projects\":{}}");
    let untrusted = record(&fx, &env, Account::ConfigDir(home.clone()), all_open(), false, &pairs);
    assert!(matches!(untrusted.folder_trust, Some(FolderTrustState::NotRecorded { .. })) && untrusted.notice.is_none() && untrusted.undo.is_empty());
    assert_eq!(fx.text(), "{\"projects\":{}}");
    // 설정 파일이 없다: 알림 없이, 파일을 만들지 않는다
    std::fs::remove_file(fx.config()).unwrap();
    let missing = record(&fx, &env, Account::ConfigDir(home), all_open(), false, &pairs);
    assert!(matches!(missing.folder_trust, Some(FolderTrustState::NotRecorded { .. })) && missing.notice.is_none());
    assert!(!fx.config().exists());
}

#[test]
fn 계정을_찾지_못하면_노드처럼_사유와_알림을_남기고_쓰지_않는다() {
    let (fx, env, _) = trusted_world();
    let folder = fx.dir("sessions/a-1");
    let before = fx.text();
    let outcome = record(&fx, &env, Account::Failed("이 세션의 AI 계정(x)이 계정 목록에 없습니다".into()), all_open(), false, &[(folder, fx.abs("src"))]);
    assert_eq!(outcome.folder_trust, Some(FolderTrustState::NotRecorded { reason: "이 세션의 AI 계정(x)이 계정 목록에 없습니다".into() }));
    assert_eq!(outcome.notice.as_deref(), Some("claude의 폴더 신뢰를 적지 못했습니다. 터미널에서 claude가 폴더 신뢰를 물으면 직접 고르세요 (이 세션의 AI 계정(x)이 계정 목록에 없습니다)"));
    assert_eq!(fx.text(), before);
}

#[test]
fn 짝이_없거나_설정_위치를_모르면_모른다고_답한다() {
    let (fx, env, home) = trusted_world();
    let empty = record(&fx, &env, Account::ConfigDir(home), all_open(), false, &[]);
    assert!(empty.unknown.is_some() && empty.folder_trust.is_none());
    // 홈을 모르고 계정도 없다: 어느 파일인지 모른다
    let no_home = Env::from_pairs([("HOME", "")]);
    let folder = fx.dir("sessions/a-1");
    let outcome = record(&fx, &no_home, Account::Default, all_open(), false, &[(folder, fx.abs("src"))]);
    assert!(outcome.unknown.is_some(), "{outcome:?}");
}

#[test]
fn 첫_짝을_쓴_뒤_둘째에서_모르면_모른다고_답하고_되돌리지_못한_것은_거둘_목록으로_남긴다() {
    let (fx, env, home) = trusted_world();
    let (first, second) = (fx.dir("sessions/a-1"), fx.dir("sessions/a-2"));
    let pairs = vec![(first.clone(), fx.abs("src")), (second, fx.abs("src"))];
    let file = fx.config();
    let calls = Cell::new(0);
    // 둘째 짝을 쓰는 중에 다른 쪽이 UTF-8이 아닌 바이트를 넣었다: 더 읽을 수도 되돌릴 수도 없다
    let hook = || {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            replace_content(&file, "{\"projects\":{\"k\":\"\u{0}\"}}");
            let mut bytes = std::fs::read(&file).unwrap();
            bytes.extend_from_slice(&[0xff]);
            std::fs::write(&file, bytes).unwrap();
        }
    };
    let options = Options { before_commit: Some(&hook), ..Options::default() };
    let sessions = fx.sessions();
    let outcome = record_folder_trust(&RecordRequest { env: &env, sessions_root: &sessions, gate: all_open(), seeded: false, account: Account::ConfigDir(home), pairs: &pairs }, &options);
    assert!(outcome.unknown.is_some(), "{outcome:?}");
    assert!(outcome.folder_trust.is_none() && outcome.notice.is_none());
    // 첫 짝은 이미 적었고 그 파일은 이제 읽을 수 없어 되돌리지 못했다: 거둘 목록이 남아 부르는 쪽이 나중에 거둘 수 있다
    assert_eq!(outcome.undo.len(), 1);
    assert_eq!(outcome.undo[0].key, first);
}

#[test]
fn 거두기_판단은_내_폴더와_계정_실패와_없는_파일을_노드처럼_다룬다() {
    let (fx, env, home) = trusted_world();
    let folder = fx.dir("sessions/a-1");
    let outcome = record(&fx, &env, Account::ConfigDir(home.clone()), all_open(), false, &[(folder.clone(), fx.abs("src"))]);
    let undo = outcome.undo.clone();
    assert_eq!(undo.len(), 1);
    let written = fx.text();
    // 내 폴더 세션은 아무것도 하지 않는다
    let local = forget_folder_trust(&env, &Account::ConfigDir(home.clone()), true, &undo, &Options::default());
    assert!(local.logs.is_empty() && local.unknown.is_none());
    assert_eq!(fx.text(), written);
    // 계정을 찾지 못하면 기록을 지우지 못했다고 로그만 남긴다
    let failed = forget_folder_trust(&env, &Account::Failed("계정 없음".into()), false, &undo, &Options::default());
    assert_eq!(failed.logs, vec!["[jangseung] 폴더 신뢰 기록을 지우지 못했습니다: 계정 없음".to_owned()]);
    assert_eq!(fx.text(), written);
    // 거둘 것이 없으면 설정 파일을 열지 않는다
    std::fs::write(fx.config(), "깨진 글").unwrap();
    let nothing = forget_folder_trust(&env, &Account::ConfigDir(home.clone()), false, &[], &Options::default());
    assert!(nothing.logs.is_empty());
    assert_eq!(fx.text(), "깨진 글");
    // 깨진 파일은 로그를 남기고 쓰지 않는다
    let broken = forget_folder_trust(&env, &Account::ConfigDir(home.clone()), false, &undo, &Options::default());
    assert_eq!(broken.logs.len(), 1);
    assert!(broken.logs[0].starts_with("[jangseung] 폴더 신뢰 기록을 지우지 못했습니다: "), "{:?}", broken.logs);
    // 파일이 없으면 지울 것이 없다: 로그가 없다
    std::fs::remove_file(fx.config()).unwrap();
    let missing = forget_folder_trust(&env, &Account::ConfigDir(home.clone()), false, &undo, &Options::default());
    assert!(missing.logs.is_empty());
    // 정상: 적은 것을 거둔다
    fx.write_config(&written);
    let ok = forget_folder_trust(&env, &Account::ConfigDir(home), false, &undo, &Options::default());
    assert!(ok.logs.is_empty());
    assert!(!fx.text().contains(&folder));
}

// ── 실행 설정 파일 비교 ─────────────────────────────────────────────

#[test]
fn 실행_설정_파일_비교는_node와_같고_읽지_못하는_쪽은_다른_것으로_본다() {
    let fx = Fx::new();
    let (work, source) = (fx.dir("work"), fx.dir("source"));
    let (work, source) = (Path::new(&work), Path::new(&source));
    assert_eq!(exec_surface_change(work, source), ExecSurface::Same);
    std::fs::write(source.join(".mcp.json"), "{}").unwrap();
    assert_eq!(exec_surface_change(work, source), ExecSurface::Same, "원본에만 있는 파일은 괜찮다");
    std::fs::write(work.join(".mcp.json"), "{}").unwrap();
    assert_eq!(exec_surface_change(work, source), ExecSurface::Same);
    std::fs::write(work.join(".mcp.json"), "{ }").unwrap();
    assert_eq!(exec_surface_change(work, source), ExecSurface::Changed(".mcp.json".into()));
    // 순서: settings.json이 먼저다
    std::fs::create_dir_all(work.join(".claude")).unwrap();
    std::fs::write(work.join(".claude/settings.json"), "x").unwrap();
    assert_eq!(exec_surface_change(work, source), ExecSurface::Changed(".claude/settings.json".into()));
    // 링크·폴더는 달라진 것이다
    std::fs::remove_file(work.join(".claude/settings.json")).unwrap();
    std::fs::create_dir(work.join(".claude/settings.json")).unwrap();
    assert_eq!(exec_surface_change(work, source), ExecSurface::Changed(".claude/settings.json".into()));
}

#[test]
fn 실행_설정_파일을_조회하지_못하면_없는_것이_아니라_다른_것으로_본다() {
    // Node는 `lstat`의 모든 오류를 "없음"으로 센다(권한 오류도). 막는 쪽으로 다르게 한다: 확인하지 못했으면 달라진 것이다
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let fx = Fx::new();
    let (work, source) = (fx.dir("work"), fx.dir("source"));
    std::fs::create_dir_all(Path::new(&work).join(".claude")).unwrap();
    std::fs::set_permissions(Path::new(&work).join(".claude"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = exec_surface_change(Path::new(&work), Path::new(&source));
    std::fs::set_permissions(Path::new(&work).join(".claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result, ExecSurface::Changed(".claude/settings.json".into()));
}

#[test]
fn 실행_설정_파일을_읽지_못하면_읽지_못했다고_알린다() {
    let fx = Fx::new();
    let (work, source) = (fx.dir("work"), fx.dir("source"));
    // 원본 자리가 폴더다(읽기 오류): 같은 바이트라고 할 수 없으니 다른 것이다(Node도 `theirs`가 없어 달라진 것으로 본다)
    std::fs::write(Path::new(&work).join(".mcp.json"), "{}").unwrap();
    std::fs::create_dir(Path::new(&source).join(".mcp.json")).unwrap();
    assert_eq!(exec_surface_change(Path::new(&work), Path::new(&source)), ExecSurface::Changed(".mcp.json".into()));
}

// ── 원본을 믿었는가(좁게) ───────────────────────────────────────────

#[test]
fn 원본이_믿어진_기록은_정확히_일치할_때만이다() {
    let fx = Fx::new();
    std::fs::create_dir_all(fx.base.join("repo/pkg")).unwrap();
    std::fs::create_dir_all(fx.base.join("repo/.git")).unwrap();
    let repo = fx.abs("repo");
    // 대소문자·유니코드 정규화·끝 슬래시는 같은 키가 아니다(허용 목록이라 좁게)
    let cases: [(String, bool); 5] = [
        (repo.clone(), true),
        (repo.to_uppercase(), false),
        (format!("{repo}/"), false),
        (format!("{repo}/pkg/../"), false),
        (format!("{repo}/pkg"), true),
    ];
    for (key, expected) in cases {
        fx.write_config(&format!("{{\"projects\":{{{key:?}:{{\"hasTrustDialogAccepted\":true}}}}}}"));
        let trusted = matches!(source_folder_trusted(&fx.config(), &fx.abs("repo/pkg")), SourceTrust::Trusted);
        assert_eq!(trusted, expected, "{key}");
    }
    // 원본이 저장소 루트이고 키가 그 아래 폴더면 믿은 것이 아니다(아래 폴더의 신뢰는 위로 올라가지 않는다)
    fx.write_config(&format!("{{\"projects\":{{{:?}:{{\"hasTrustDialogAccepted\":true}}}}}}", format!("{repo}/pkg")));
    assert!(!matches!(source_folder_trusted(&fx.config(), &repo), SourceTrust::Trusted));
    let nfd = repo.replace("repo", "re\u{301}po");
    fx.write_config(&format!("{{\"projects\":{{{nfd:?}:{{\"hasTrustDialogAccepted\":true}}}}}}"));
    assert!(!matches!(source_folder_trusted(&fx.config(), &fx.abs("repo")), SourceTrust::Trusted));
}

#[test]
fn 원본의_실제_경로를_풀_수_없으면_믿은_것이_아니다() {
    // 이 시험은 `.git` 조회 오류의 갈래(Node는 위로 올라가고 이쪽은 모른다)에 닿지 못한다: 권한으로는 그 줄 앞의 실제 경로 풀기에서 먼저 막힌다(ADR-262 "다르게 남긴 것" 5).
    // 여기서는 풀 수 없는 원본이 바깥 저장소의 신뢰를 받지 않는다는 것만 고정한다. 권한 오류를 만들 수 없는 환경(root)에서는 건너뛴다
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let fx = Fx::new();
    std::fs::create_dir_all(fx.base.join("outer/.git")).unwrap();
    std::fs::create_dir_all(fx.base.join("outer/mid/inner")).unwrap();
    fx.write_config(&trust_json(&fx.abs("outer")));
    // 정상일 때: inner → mid → outer(저장소)에서 멈추고 outer가 믿어졌으므로 믿은 것이다
    assert!(matches!(source_folder_trusted(&fx.config(), &fx.abs("outer/mid/inner")), SourceTrust::Trusted));
    // mid의 검색 권한을 없애면 inner의 실제 경로를 풀 수 없다(믿지 않은 것이다)
    std::fs::set_permissions(fx.base.join("outer/mid"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = source_folder_trusted(&fx.config(), &fx.abs("outer/mid/inner"));
    std::fs::set_permissions(fx.base.join("outer/mid"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!matches!(result, SourceTrust::Trusted), "{result:?}");
}

// ── 독립 보안 검토의 지적(트러블슈팅 390) ───────────────────────────

#[test]
fn 실행_설정_폴더가_링크면_달라진_것으로_본다() {
    let fx = Fx::new();
    let (work, source, elsewhere) = (fx.dir("work"), fx.dir("source"), fx.dir("elsewhere"));
    let (work, source, elsewhere) = (Path::new(&work), Path::new(&source), Path::new(&elsewhere));
    std::fs::create_dir_all(source.join(".claude")).unwrap();
    std::fs::write(source.join(".claude/settings.json"), "{}").unwrap();
    // 작업 폴더의 `.claude`가 다른 폴더를 가리키는 링크다. 지금은 원본과 같은 바이트지만 링크 너머는 나중에 바뀔 수 있다
    std::fs::write(elsewhere.join("settings.json"), "{}").unwrap();
    std::os::unix::fs::symlink(elsewhere, work.join(".claude")).unwrap();
    assert_eq!(exec_surface_change(work, source), ExecSurface::Changed(".claude/settings.json".into()));
}

#[test]
fn 원본의_실행_설정_파일이_파이프여도_멈추지_않고_달라진_것으로_본다() {
    let fx = Fx::new();
    let (work, source) = (fx.dir("work"), fx.dir("source"));
    std::fs::write(Path::new(&work).join(".mcp.json"), "{}").unwrap();
    let fifo = std::ffi::CString::new(format!("{source}/.mcp.json")).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let (send, receive) = std::sync::mpsc::channel();
    let (work_dir, source_dir) = (PathBuf::from(&work), PathBuf::from(&source));
    std::thread::spawn(move || {
        let _ = send.send(exec_surface_change(&work_dir, &source_dir));
    });
    let result = receive.recv_timeout(std::time::Duration::from_secs(5));
    if result.is_err() {
        // 멈춘 스레드를 풀어 준다(파이프의 쓰는 쪽을 열었다 닫는다)
        let _ = std::fs::OpenOptions::new().write(true).open(Path::new(&source).join(".mcp.json"));
    }
    assert_eq!(result.expect("파이프를 열다 멈췄습니다"), ExecSurface::Changed(".mcp.json".into()));
}

#[test]
fn 원본이_세션_저장소_안이면_모른다고_답하고_쓰지_않는다() {
    let (fx, env, home) = trusted_world();
    // 앞선 세션의 작업 폴더가 이미 믿어져 있고(이 모듈이 적은 것), 그 폴더를 원본으로 새 세션을 만든다: 사람이 믿은 원본이 아니다
    let earlier = fx.dir("sessions/demo-aaaa1111");
    std::fs::create_dir_all(Path::new(&earlier).join(".git")).unwrap();
    fx.write_config(&trust_json(&earlier));
    let before = fx.text();
    let work = fx.dir("sessions/demo-bbbb2222");
    let outcome = record(&fx, &env, Account::ConfigDir(home), all_open(), false, &[(work, earlier)]);
    assert!(outcome.unknown.is_some(), "{outcome:?}");
    assert_eq!(outcome.folder_trust, None);
    assert!(outcome.undo.is_empty());
    assert_eq!(fx.text(), before);
}

/// 벡터의 세계는 세션 폴더 루트가 늘 실제 폴더라 닿지 않는 갈래(#1936): 루트가 링크이고 세션 폴더가 이미 없으면 루트의 실제 경로 아래 같은 이름의 키도 지운다
/// (Node: `realpathNative(lexical)`이 실패하면 `path.join(realRoot, path.relative(lexicalRoot, lexical))`를 더한다). 루트 밖 키와 다른 이름은 그대로다
#[test]
fn 루트가_링크이고_폴더가_없으면_루트의_실제_경로_아래_같은_이름도_지운다() {
    let fx = Fx::new();
    let link_root = fx.base.join("link-sessions");
    symlink(fx.base.join("sessions"), &link_root).unwrap();
    let (real_key, lexical_key, other) = (fx.abs("sessions/gone"), fx.abs("link-sessions/gone"), fx.abs("sessions/kept"));
    let text = serde_json::to_string_pretty(&json!({ "projects": { real_key.clone(): { "hasTrustDialogAccepted": true }, lexical_key.clone(): {}, other.clone(): { "hasTrustDialogAccepted": true } } })).unwrap();
    fx.write_config(&text);
    let (changed, _) = done(&untrust_session_folders(&fx.config(), &fx.abs("link-sessions/gone"), link_root.to_str().unwrap(), &Options::default()));
    assert!(changed);
    let after: Value = serde_json::from_str(&std::fs::read_to_string(fx.config()).unwrap()).unwrap();
    assert_eq!(after["projects"].as_object().unwrap().keys().cloned().collect::<Vec<_>>(), vec![other], "글자 경로와 실제 경로의 키만 빠진다");
}

/// 상대 경로는 Node가 작업 폴더에 따라 읽으므로 모른다. 빈 경로는 Node처럼 거절한다
#[test]
fn 상대_경로는_모르고_빈_경로는_거절한다() {
    let fx = Fx::new();
    fx.write_config("{}");
    assert!(matches!(untrust_session_folders(&fx.config(), "sessions/a-1", &fx.sessions(), &Options::default()), TrustWrite::Unknown { .. }));
    assert!(matches!(untrust_session_folders(&fx.config(), &fx.abs("sessions/a-1"), "sessions", &Options::default()), TrustWrite::Unknown { .. }));
    assert_eq!(refused(&untrust_session_folders(&fx.config(), "", &fx.sessions(), &Options::default())).0, "폴더 경로가 비어 있습니다");
    assert_eq!(std::fs::read_to_string(fx.config()).unwrap(), "{}");
}

/// 지우기 전 거두기(#1936)가 거두기 함수의 "모른다"를 통과로 읽지 않는다: 상대 경로 폴더는 맞는 키가 보여도 쓰지 않고 막는다
#[test]
fn 거두기가_모른다고_하면_지우기를_막고_파일을_쓰지_않는다() {
    let fx = Fx::new();
    let env = Env::from_pairs([("HOME", fx.abs("home"))]);
    // 상대 경로 `sessions/a-1`은 확인 쪽에서 `/sessions/a-1`로 읽혀 이 키에 맞는다
    let text = serde_json::to_string_pretty(&json!({ "projects": { "/sessions/a-1": { "hasTrustDialogAccepted": true } } })).unwrap();
    fx.write_config(&text);
    let result = forget_for_delete(&env, Path::new("sessions"), Path::new("sessions/a-1"), false, false);
    assert!(matches!(result, Trust::Blocked { .. }), "{result:?}");
    assert_eq!(std::fs::read_to_string(fx.config()).unwrap(), text);
    // 같은 세계에서 절대 경로면 거두고 연다
    let key = fx.abs("sessions/a-1");
    std::fs::create_dir_all(&key).unwrap();
    fx.write_config(&serde_json::to_string_pretty(&json!({ "projects": { key.clone(): { "hasTrustDialogAccepted": true }, "/elsewhere": {} } })).unwrap());
    assert_eq!(forget_for_delete(&env, Path::new(&fx.sessions()), Path::new(&key), false, false), Trust::Clear);
    let after: Value = serde_json::from_str(&std::fs::read_to_string(fx.config()).unwrap()).unwrap();
    assert_eq!(after["projects"], json!({ "/elsewhere": {} }));
}
