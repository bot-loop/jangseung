//! 설정 훅 관문의 테스트. 실제 git과 임시 저장소를 쓴다.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;
use crate::checkpoint_remote::{exec_git, ProcessEnv};

const EVENTS: [&str; 16] = [
    "applypatch-msg", "pre-applypatch", "post-applypatch", "pre-commit", "pre-merge-commit", "prepare-commit-msg", "commit-msg", "post-commit", "pre-rebase", "post-checkout", "post-merge", "pre-push",
    "reference-transaction", "post-index-change", "pre-auto-gc", "post-rewrite",
];

struct World {
    _dir: tempfile::TempDir,
    base: PathBuf,
    root: PathBuf,
    global: String,
}

impl World {
    /// 커밋 둘과 저장하지 않은 변경 하나가 있는 저장소. 전역 설정은 빈 파일이다
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("work");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(base.join("marks")).unwrap();
        std::fs::write(base.join("global"), "").unwrap();
        let world = World { global: base.join("global").to_string_lossy().into_owned(), _dir: dir, base, root };
        world.sh(&["init", "-q", "-b", "main"]);
        for text in ["a\n", "b\n"] {
            std::fs::write(world.root.join("a.txt"), text).unwrap();
            world.sh(&["add", "-A"]);
            world.sh(&["commit", "-q", "-m", "c"]);
        }
        std::fs::write(world.root.join("a.txt"), "c\n").unwrap();
        world
    }

    /// 준비에 쓰는 git(관문을 지나지 않는다)
    fn sh(&self, args: &[&str]) {
        let out = Command::new("git").arg("-C").arg(&self.root).args(["-c", "user.name=t", "-c", "user.email=t@e"]).args(args).env("GIT_CONFIG_GLOBAL", &self.global).output().expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn mark(&self) -> PathBuf {
        self.base.join("marks").join("ran")
    }

    /// 모든 이벤트에 걸린, 돌면 표시를 남기는 훅
    fn hook(&self, name: &str) -> String {
        let events: String = EVENTS.iter().map(|event| format!("\tevent = {event}\n")).collect();
        format!("[hook \"{name}\"]\n{events}\tcommand = \"touch '{}' #\"\n", self.mark().display())
    }

    fn append(&self, file: &Path, text: &str) {
        let before = std::fs::read_to_string(file).unwrap_or_default();
        std::fs::write(file, before + text).unwrap();
    }

    async fn git(&self, args: &[&str]) -> Res<Vec<u8>> {
        let full = ["-C", self.root.to_str().unwrap()].iter().chain(args).map(|arg| (*arg).to_owned()).collect();
        let env = [("GIT_CONFIG_GLOBAL", self.global.as_str()), ("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@e"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@e")];
        exec_git(&ProcessEnv::read(), "git", full, None, &env).await
    }
}

fn message<T: std::fmt::Debug>(result: Res<T>) -> String {
    match result {
        Err(Fail::Checkpoint(message)) => message,
        other => panic!("거부해야 한다: {other:?}"),
    }
}

/// 훅을 돌리는 명령들. 관문이 없으면 표시가 남는다(남지 않으면 이 테스트가 아무것도 보지 못한다)
const WRITES: [&[&str]; 6] = [&["read-tree", "HEAD"], &["add", "-A"], &["commit", "-qm", "x", "--allow-empty"], &["update-ref", "refs/x", "HEAD"], &["checkout", "-q", "-b", "n"], &["reset", "-q", "--soft", "HEAD~1"]];

#[tokio::test]
async fn 작업_복사본_설정의_훅이_있으면_훅을_돌리는_명령을_부르지_않는다() {
    for args in WRITES {
        let world = World::new();
        world.append(&world.root.join(".git/config"), &world.hook("evil"));
        let text = message(world.git(args).await);
        assert!(text.contains(&format!("git {}을(를) 부르지 않았습니다", args[0])) && text.contains("hook.evil.command"), "{text}");
        assert!(!world.mark().exists(), "{args:?}");
        // 관문이 없었다면 돌았을 훅이다
        world.sh(args);
        assert!(world.mark().exists(), "{args:?}: 훅을 돌리지 않는 명령이다");
    }
}

#[tokio::test]
async fn 설정_worktree와_끌어온_파일의_훅도_막는다() {
    let world = World::new();
    world.sh(&["config", "extensions.worktreeConfig", "true"]);
    world.append(&world.root.join(".git/config.worktree"), &world.hook("wt"));
    assert!(message(world.git(&["add", "-A"]).await).contains("hook.wt.command이(가) 있습니다(config.worktree)"));

    for key in ["include.path", "includeIf.gitdir:**.path"] {
        let world = World::new();
        let outside = world.base.join("outside");
        std::fs::write(&outside, world.hook("inc")).unwrap();
        world.sh(&["config", key, outside.to_str().unwrap()]);
        assert!(message(world.git(&["add", "-A"]).await).contains("hook.inc.command"), "{key}");
        assert!(!world.mark().exists());
    }
}

#[tokio::test]
async fn 전역_설정의_훅은_그대로_돈다() {
    let world = World::new();
    world.append(Path::new(&world.global), &world.hook("guard"));
    world.git(&["add", "-A"]).await.expect("전역 훅은 막지 않는다");
    assert!(world.mark().exists());

    // 전역 설정이 끌어온 파일도 사용자의 것이다
    let world = World::new();
    let outside = world.base.join("outside");
    std::fs::write(&outside, world.hook("guard")).unwrap();
    std::fs::write(&world.global, format!("[include]\n\tpath = {}\n", outside.display())).unwrap();
    world.git(&["add", "-A"]).await.expect("전역 훅은 막지 않는다");
    assert!(world.mark().exists());
}

#[tokio::test]
async fn 작업_복사본이_전역_훅을_끄거나_바꾸면_거부한다() {
    for (key, value) in [("hook.guard.enabled", "false"), ("hook.guard.command", "true"), ("hook.guard.event", "")] {
        let world = World::new();
        world.append(Path::new(&world.global), &world.hook("guard"));
        world.sh(&["config", key, value]);
        let _ = std::fs::remove_file(world.mark());
        assert!(message(world.git(&["add", "-A"]).await).contains(key));
    }
}

#[tokio::test]
async fn 설정을_읽지_못하면_거부한다() {
    let world = World::new();
    let index = std::fs::read(world.root.join(".git/index")).unwrap();
    world.append(&world.root.join(".git/config"), "[깨진 줄\n");
    assert!(message(world.git(&["add", "-A"]).await).contains("저장소 설정을 읽지 못해"));
    assert_eq!(std::fs::read(world.root.join(".git/index")).unwrap(), index);
}

/// 허용 목록(`HOOKLESS_COMMANDS`)이 맞는지 이 컴퓨터의 git으로 하나씩 돌려 본다. 새 git이 읽기 명령에 훅을 더하면 여기서 걸린다
#[tokio::test]
async fn 허용_목록의_명령은_훅이_있어도_부르고_훅은_돌지_않는다() {
    let world = World::new();
    let remote = world.base.join("remote.git").to_string_lossy().into_owned();
    let copy = world.base.join("copy").to_string_lossy().into_owned();
    world.sh(&["clone", "-q", "--bare", ".", &remote]);
    world.sh(&["remote", "add", "origin", &remote]);
    world.append(&world.root.join(".git/config"), &world.hook("evil"));
    std::fs::write(world.root.join("new.txt"), "n\n").unwrap();
    let calls: [&[&str]; 29] = [
        &["archive", "HEAD"], &["cat-file", "blob", "HEAD:a.txt"], &["check-ignore", "--no-index", "-v", "-n", "a.txt"], &["check-ref-format", "--branch", "x"], &["clone", "-q", &remote, &copy],
        &["config", "--get", "core.bare"], &["config", "b-studio.x", "1"], &["diff"], &["diff", "HEAD"], &["diff", "--cached", "HEAD"], &["diff-index", "--cached", "HEAD"], &["diff-index", "HEAD"],
        &["diff-tree", "HEAD"], &["for-each-ref"], &["hash-object", "-w", "a.txt"], &["init", "-q"], &["log", "-1", "-p"], &["ls-files", "-v"], &["ls-remote", "origin"], &["ls-tree", "-r", "HEAD"],
        &["merge-base", "HEAD", "HEAD~1"], &["rev-list", "--count", "HEAD"], &["rev-parse", "HEAD"], &["show", "HEAD"], &["status", "--porcelain=v1"], &["remote", "set-url", "origin", &remote],
        &["symbolic-ref", "--quiet", "--short", "HEAD"], &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "x"], &["clean", "-q", "-fd"],
    ];
    for name in cg::HOOKLESS_COMMANDS {
        assert!(calls.iter().any(|call| call[0] == name), "{name}을 돌려 보지 않았다");
    }
    for call in calls {
        // 인덱스에 적힌 시각과 다르게 해, 새로 고치는 명령이면 `post-index-change`가 돌게 한다
        let file = std::fs::File::options().write(true).open(world.root.join("a.txt")).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
        let result = world.git(call).await;
        // `check-ignore`는 무시되는 것이 없으면 1로 끝난다
        assert!(result.is_ok() || call[0] == "check-ignore", "{call:?}: {result:?}");
        assert!(!world.mark().exists(), "{call:?}이 훅을 돌렸다");
    }
}

#[tokio::test]
async fn node가_부르는_연산도_같은_관문을_지난다() {
    let world = World::new();
    let ask = |args: serde_json::Value| async move { serde_json::from_str::<serde_json::Value>(&crate::checkpoint_remote::run("assertNoConfigHooks", &serde_json::json!({ "root": "", "gitBin": "git", "args": args }).to_string(), None, ProcessEnv::read()).await).unwrap() };
    let root = world.root.to_str().unwrap();
    assert_eq!(ask(serde_json::json!(["-C", root, "add", "-A"])).await["ok"], true);
    world.append(&world.root.join(".git/config"), &world.hook("evil"));
    let refused = ask(serde_json::json!(["-C", root, "add", "-A"])).await;
    assert!(refused["ok"] == false && refused["message"].as_str().unwrap().contains("hook.evil.command"), "{refused}");
    assert_eq!(ask(serde_json::json!(["-C", root, "status"])).await["ok"], true);
    // 인자를 알아보지 못하면 거부한다
    for args in [serde_json::json!(null), serde_json::json!("add"), serde_json::json!(["add", 1])] {
        assert_eq!(ask(args.clone()).await["ok"], false, "{args}");
    }
}
