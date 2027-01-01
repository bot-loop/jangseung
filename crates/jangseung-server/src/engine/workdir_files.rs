//! 작업 복사본 준비의 파일 쪽(⑤d-2, #1530, ADR-259): 복사본 방식에서 git 저장소가 아닌 프로젝트를 복사하는 일(`cp`), 생성 파일(studio.yaml 등)의 찾기와 덧씌우기.
//! 옛 TS는 `sessions.ts`의 `cp(source.root, workDir, { recursive: true, filter })`와 `project-registry.ts`의 `generatedFilePaths`·`overlayGeneratedFiles`·`excludeFromGit`이다.
//!
//! 이 모듈은 파일을 만든다. 지우지 않는다(되돌리기는 `workdir.rs`가 세션 폴더 하나만 지운다). 쓰는 자리는 부르는 쪽이 정한 폴더 아래뿐이다.
//!
//! Node `fs.cp`와 같게 한 것(Node 22.17에서 일회용 스크립트로 확인): 복사에서 뺄 이름은 **원본의 절대 경로 글자 전체**에 `[/\\](node_modules|\.next|build|\.gradle|\.venv)([/\\]|$)`가 맞는지 본다
//! (원본 폴더 자신의 경로에 `/build/`가 있으면 아무것도 복사하지 않는다). 폴더는 만든 뒤 원본의 권한 비트를 그대로 적고(umask를 무시한다), 파일은 복사한 뒤 같은 비트를 적는다.
//! **상대 링크는 `원본 경로의 폴더 + 대상`의 절대 링크로 바뀐다**(복사본의 링크가 원본 폴더를 가리킨다. Node가 그렇게 한다. 같게 두고 ADR-259에 적었다).
//!
//! Node와 다르게 하는 것(여는 쪽으로 틀리지 않으려고 모르면 `Unknown`): 파이프·소켓·장치 파일이 든 폴더, UTF-8이 아닌 이름, 원본 폴더 자신이 링크,
//! 덧씌울 자리의 부모나 그 자리가 링크(Node는 링크를 따라 쓴다), 복사 도중 읽기·쓰기 오류의 글(Node는 errno 글).

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;

use jangseung_guard::node_path;
use jangseung_io::workspace_io;

use super::project_fs::Halt;
use super::project_registry::exclude_from_git;

pub const SPEC_FILE: &str = "studio.yaml";
pub const GENERATED_COMPOSE: &str = "compose.b-studio.yaml";
pub const GENERATED_DOCKERFILE: &str = "Dockerfile.b-studio";

/// 덧씌울 때 건너뛰는 폴더(서비스 폴더가 아니고 크기만 큰 곳들이다)
const SKIP_DIRS: [&str; 8] = ["node_modules", "build", "dist", "target", ".next", ".gradle", "out", "coverage"];
/// 복사에서 빼는 이름(`sessions.ts`의 `GENERATED`)
const COPY_SKIP: [&str; 5] = ["node_modules", ".next", "build", ".gradle", ".venv"];

#[derive(Debug, PartialEq, Eq)]
pub enum FileFailure {
    /// Node와 같게 한다고 확신할 수 없다. 부르는 쪽이 501로 닫는다
    Unknown(String),
    /// 프로젝트의 내용 때문에 쓰지 않는다(Node의 `StudioError(400)`과 같은 글)
    Refused(String),
    /// 읽기·쓰기 오류(Node도 던진다)
    Failed(String),
}

fn failed(context: &str, error: impl std::fmt::Display) -> FileFailure {
    FileFailure::Failed(format!("{context}: {error}"))
}

fn unknown<T>(reason: impl Into<String>) -> Result<T, FileFailure> {
    Err(FileFailure::Unknown(reason.into()))
}

/// `sessions.ts`의 `GENERATED.test(file)`: `/`나 `\` 바로 뒤에 뺄 이름이 오고 그 뒤가 `/`·`\`·끝이다(어디서든)
pub fn copy_skipped(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.iter().enumerate().any(|(index, byte)| {
        (*byte == b'/' || *byte == b'\\')
            && COPY_SKIP.iter().any(|name| {
                let rest = &bytes[index + 1..];
                rest.starts_with(name.as_bytes()) && matches!(rest.get(name.len()), None | Some(b'/') | Some(b'\\'))
            })
    })
}

fn exists(path: &Path) -> bool {
    fs::metadata(path).is_ok()
}

/// `readdir`의 이름(libuv가 이름 순으로 정렬해 준다: 바이트 순). UTF-8이 아닌 이름이 있으면 모른다
fn sorted_names(dir: &Path) -> Result<Vec<(String, fs::FileType)>, FileFailure> {
    let Ok(entries) = fs::read_dir(dir) else { return Ok(Vec::new()) };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| failed("폴더를 읽지 못했습니다", error))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { return unknown(format!("UTF-8이 아닌 이름이 있습니다: {}", dir.display())) };
        let kind = entry.file_type().map_err(|error| failed("파일 종류를 읽지 못했습니다", error))?;
        names.push((name, kind));
    }
    names.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(names)
}

/// 폴더 아래 두 단계까지의 Dockerfile.b-studio(`generatedDockerfiles`). 폴더인지는 링크를 따라가지 않고 본다(Node의 `Dirent.isDirectory()`)
fn generated_dockerfiles(root: &Path, depth: u32, prefix: &str) -> Result<Vec<String>, FileFailure> {
    let mut found = Vec::new();
    let here = if prefix.is_empty() { root.to_path_buf() } else { root.join(prefix) };
    if exists(&here.join(GENERATED_DOCKERFILE)) {
        found.push(if prefix.is_empty() { GENERATED_DOCKERFILE.to_owned() } else { format!("{prefix}/{GENERATED_DOCKERFILE}") });
    }
    if depth == 0 {
        return Ok(found);
    }
    for (name, kind) in sorted_names(&here)? {
        if !kind.is_dir() || name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        let next = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        found.extend(generated_dockerfiles(root, depth - 1, &next)?);
    }
    Ok(found)
}

fn candidates(root: &Path) -> Result<Vec<String>, FileFailure> {
    let mut all = vec![SPEC_FILE.to_owned(), GENERATED_COMPOSE.to_owned()];
    all.extend(generated_dockerfiles(root, 2, "")?);
    Ok(all)
}

/// 지금 이 프로젝트 폴더에 있는 생성 파일 경로(`generatedFilePaths`). 체크포인트의 `excludedFiles` 콜백이 쓴다
pub fn generated_file_paths(project_root: &str) -> Result<Vec<String>, FileFailure> {
    let root = Path::new(project_root);
    Ok(candidates(root)?.into_iter().filter(|file| exists(&root.join(file))).collect())
}

/// 복사본에 원본의 생성 파일을 넣는다(`overlayGeneratedFiles`). 복사본에 없는 것만 넣고, 복사본 저장소의 무시 목록에도 넣는다. 돌려주는 것은 넣은 파일(원본 기준 상대 경로).
/// 복사본의 내용은 커밋에서 오므로 넣을 자리나 그 상위 폴더가 밖을 가리키는 링크일 수 있다. `git_root`부터 조각마다 링크 없이 내려가 쓰고, 링크면 거절한다
pub fn overlay_generated_files(source_root: &str, project_root: &str, git_root: &str) -> Result<Vec<String>, FileFailure> {
    let (source, project) = (Path::new(source_root), Path::new(project_root));
    let prefix = node_path::relative("/", git_root, project_root).replace(std::path::MAIN_SEPARATOR, "/");
    let in_repo = |relative: &String| if prefix.is_empty() { relative.clone() } else { format!("{prefix}/{relative}") };
    let mut copied = Vec::new();
    for relative in candidates(source)? {
        let from = source.join(&relative);
        if !exists(&from) || exists(&project.join(&relative)) {
            continue;
        }
        let content = fs::read(&from).map_err(|error| failed("생성 파일을 읽지 못했습니다", error))?;
        workspace_io::write_project_file(Path::new(git_root), &in_repo(&relative), &content, true).map_err(|failure| match failure {
            workspace_io::Failure::Link => {
                FileFailure::Refused(format!("{relative}을(를) 세션 폴더에 넣지 않았습니다. 커밋된 내용에서 그 자리나 상위 폴더가 링크입니다. 링크를 지우고 커밋한 뒤 다시 시작하세요"))
            }
            other => FileFailure::Failed(format!("{relative}을(를) 세션 폴더에 넣지 못했습니다({})", other.code())),
        })?;
        copied.push(relative);
    }
    if !copied.is_empty() {
        exclude_from_git(git_root, &copied.iter().map(in_repo).collect::<Vec<_>>()).map_err(|halt| match halt {
            Halt::Unknown(reason) => FileFailure::Unknown(reason),
            Halt::Studio(_, message) | Halt::Thrown(message) => FileFailure::Failed(message),
        })?;
    }
    Ok(copied)
}

/// git 저장소가 아닌 프로젝트를 복사한다(`copy-project.ts`의 `copyProject`). `dest`는 이미 있는 빈 폴더다(세션 폴더).
/// `source`는 부르는 쪽이 준 글자 그대로 쓴다(뺄 이름 판정이 그 글자를 쓴다).
/// 링크는 git으로 복제한 세션과 같게 글자 그대로 옮긴다. 원본 폴더 안을 가리키는 절대 링크만 복사본의 같은 자리로 바꿔, 세션에서 링크에 쓴 것이 원본을 바꾸지 않게 한다
pub fn copy_project(source: &str, dest: &str) -> Result<(), FileFailure> {
    if copy_skipped(source) {
        return Ok(());
    }
    let meta = fs::metadata(source).map_err(|error| failed("원본 폴더를 읽지 못했습니다", error))?;
    if !meta.is_dir() {
        return unknown("원본이 폴더가 아닙니다");
    }
    let real = fs::canonicalize(source).map_err(|error| failed("원본 폴더를 읽지 못했습니다", error))?;
    let Some(real_source) = real.to_str() else { return unknown("원본 폴더의 경로가 UTF-8이 아닙니다") };
    ProjectCopy { source, real_source, dest }.dir(source, Path::new(dest))
}

struct ProjectCopy<'a> {
    source: &'a str,
    real_source: &'a str,
    dest: &'a str,
}

impl ProjectCopy<'_> {
    fn dir(&self, src: &str, dest: &Path) -> Result<(), FileFailure> {
        for (name, kind) in sorted_names(Path::new(src))? {
            let child = node_path::join(&[src, &name]);
            if copy_skipped(&child) {
                continue;
            }
            let target = dest.join(&name);
            if kind.is_dir() {
                fs::create_dir(&target).map_err(|error| failed("폴더를 만들지 못했습니다", error))?;
                self.dir(&child, &target)?;
                set_mode(&child, &target)?;
            } else if kind.is_file() {
                fs::copy(&child, &target).map_err(|error| failed("파일을 복사하지 못했습니다", error))?;
                set_mode(&child, &target)?;
            } else if kind.is_symlink() {
                let link = fs::read_link(&child).map_err(|error| failed("링크를 읽지 못했습니다", error))?;
                let Some(link) = link.to_str() else { return unknown("UTF-8이 아닌 링크 대상이 있습니다") };
                let inside = if node_path::is_absolute(link) { self.inside_source(link) } else { None };
                let text = inside.map_or_else(|| link.to_owned(), |inside| node_path::join(&[self.dest, &inside]));
                symlink(&text, &target).map_err(|error| failed("링크를 만들지 못했습니다", error))?;
            } else {
                return unknown(format!("파이프·소켓·장치 파일은 복사하지 않습니다: {child}"));
            }
        }
        Ok(())
    }

    /// 절대 경로가 원본 폴더 안이면 원본 기준 상대 경로. 원본을 다른 이름(`/tmp`처럼 상위 폴더가 링크)으로 적은 것도 알아보되, 가리키는 마지막 항목이 링크인지는 따라가 보지 않는다
    fn inside_source(&self, target: &str) -> Option<String> {
        if let Some(named) = relative_inside(self.source, target).or_else(|| relative_inside(self.real_source, target)) {
            return Some(named);
        }
        let (mut parent, mut rest) = (node_path::dirname(target), node_path::basename(target));
        loop {
            if let Ok(real) = fs::canonicalize(&parent) {
                return relative_inside(self.real_source, &node_path::join(&[real.to_str()?, &rest]));
            }
            let up = node_path::dirname(&parent);
            if up == parent {
                return None;
            }
            rest = node_path::join(&[&node_path::basename(&parent), &rest]);
            parent = up;
        }
    }
}

fn relative_inside(root: &str, target: &str) -> Option<String> {
    let relative = node_path::relative("/", root, target);
    (relative != ".." && !relative.starts_with("../")).then_some(relative)
}

/// 원본의 권한 비트를 그대로 적는다(Node `setDestMode`)
fn set_mode(src: &str, dest: &Path) -> Result<(), FileFailure> {
    let mode = fs::metadata(src).map_err(|error| failed("권한을 읽지 못했습니다", error))?.permissions().mode() & 0o7777;
    fs::set_permissions(dest, fs::Permissions::from_mode(mode)).map_err(|error| failed("권한을 적지 못했습니다", error))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `src`(app/a.txt, app/deep, node_modules/x)·`dest`(빈 폴더)·`outside/o.txt`. Node의 같은 시험: `copy-project.test.ts`
    fn copy_world() -> (tempfile::TempDir, String) {
        let temp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(temp.path()).unwrap();
        for dir in ["src/app/deep", "src/node_modules/x", "dest", "outside"] {
            fs::create_dir_all(base.join(dir)).unwrap();
        }
        fs::write(base.join("src/app/a.txt"), "원본\n").unwrap();
        fs::write(base.join("outside/o.txt"), "밖\n").unwrap();
        (temp, base.to_str().unwrap().to_owned())
    }

    fn copied(base: &str, name: &str) -> String {
        fs::read_link(format!("{base}/dest/{name}")).unwrap().to_str().unwrap().to_owned()
    }

    #[test]
    fn 상대_링크는_글자_그대로_옮긴다() {
        let (_temp, base) = copy_world();
        let links = [("rel", "app/a.txt"), ("dir", "app"), ("dangling", "nope"), ("out", "../outside/o.txt"), ("lib", "node_modules/x"), ("app/deep/up", "../a.txt")];
        for (name, target) in links {
            symlink(target, format!("{base}/src/{name}")).unwrap();
        }
        copy_project(&format!("{base}/src"), &format!("{base}/dest")).unwrap();
        for (name, target) in links {
            assert_eq!(copied(&base, name), target, "{name}");
        }
        fs::write(format!("{base}/dest/rel"), "세션\n").unwrap();
        assert_eq!(fs::read_to_string(format!("{base}/dest/app/a.txt")).unwrap(), "세션\n");
        assert_eq!(fs::read_to_string(format!("{base}/src/app/a.txt")).unwrap(), "원본\n");
    }

    #[test]
    fn 원본_안을_가리키는_절대_링크만_복사본의_같은_자리로_바꾼다() {
        let (_temp, base) = copy_world();
        symlink(format!("{base}/src"), format!("{base}/alias")).unwrap();
        symlink(format!("{base}/src/app"), format!("{base}/outside/current")).unwrap();
        // (이름, 가리키는 곳, 복사본에서 가리킬 곳). 모두 `base` 뒤의 글자다
        let links = [
            ("abs", "/src/app/a.txt", "/dest/app/a.txt"),
            ("root", "/src", "/dest"),
            ("gone", "/src/nope/x", "/dest/nope/x"),
            ("dots", "/outside/../src/app", "/dest/app"),
            ("by-alias", "/alias/app/a.txt", "/dest/app/a.txt"),
            ("by-alias-gone", "/alias/nope/x", "/dest/nope/x"),
            ("out", "/outside/o.txt", "/outside/o.txt"),
            ("out-gone", "/outside/nope", "/outside/nope"),
            ("through", "/outside/current", "/outside/current"),
            ("sibling", "/src2/a.txt", "/src2/a.txt"),
            ("linked", "/outside", "/outside"),
            ("by-linked", "/src/linked/o.txt", "/dest/linked/o.txt"),
            ("escape", "/src/../outside/o.txt", "/src/../outside/o.txt"),
        ];
        for (name, target, _) in links {
            symlink(format!("{base}{target}"), format!("{base}/src/{name}")).unwrap();
        }
        symlink(&base, format!("{base}/up")).unwrap();
        // 부르는 쪽이 준 원본 경로의 상위 폴더가 링크여도 같다
        for source in ["src", "up/src"] {
            copy_project(&format!("{base}/{source}"), &format!("{base}/dest")).unwrap();
            for (name, _, want) in links {
                assert_eq!(copied(&base, name), format!("{base}{want}"), "{source}: {name}");
            }
            fs::remove_dir_all(format!("{base}/dest")).unwrap();
            fs::create_dir(format!("{base}/dest")).unwrap();
        }
    }

    #[test]
    fn 뺄_이름은_절대_경로_글자_전체에서_찾는다() {
        for yes in ["/a/node_modules", "/a/node_modules/x", "/x/build/p/f", "/a/.next", "/a/.venv/lib", "/a/.gradle", "\\a\\build", "/build"] {
            assert!(copy_skipped(yes), "{yes}");
        }
        for no in ["/a/node_modules2", "/a/xbuild/f", "/a/builds", "/a/b.next", "/a/node_modules.bak/x", "/a/dist", "build/x", "/a/Build"] {
            assert!(!copy_skipped(no), "{no}");
        }
    }
}
