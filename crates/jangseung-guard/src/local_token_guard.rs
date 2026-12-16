//! 로컬 토큰 파일을 가리키는 도구 호출 판정(#1850). 이 컴퓨터 방식 터미널의 CLI는 사람과 같은 사용자·같은 HOME으로 돌아서,
//! 스튜디오의 로컬 토큰 파일(`~/.cache/{jangseung|b-studio}/launch/local-token` 또는 `JANGSEUNG_LOCAL_TOKEN_FILE`)을 읽어 사람만 쓰는 통로
//! (확인 선언 변경 허용 켜기·터미널 통로)를 스스로 부를 수 있다. 이것은 받아들인 한계이고 **이 판정이 경계를 만들지 않는다.**
//! 하는 일은 쉬운 길(도구 한 번에 그 파일의 이름이나 링크를 적어 읽기)을 관문에서 막는 이중 방어뿐이다.
//!
//! **거부 목록이다.** 넓게 맞춰도 더 막을 뿐이고, 모르는 입력(객체가 아닌 훅 입력, 너무 깊은 도구 입력, cwd 없는 상대 경로, NUL)은 걸린 것으로 본다.
//! 두 엔진(Node 관문은 napi로, Rust 관문은 바로)이 이 함수 하나를 부른다.
//!
//! 무엇을 보는가
//! - 경로 칸(`file_path`·`notebook_path`·`path`): `~`·`$HOME`·`${HOME}`을 펼치고, 상대 경로는 훅 입력의 `cwd`에 붙이고, `..`·겹친 `/`·`.`을 정리한 뒤
//!   조각마다 이름을 접어(`path_policy::fold_name`: 대소문자·유니코드 호환 분해·결합 문자·보이지 않는 글자·끝의 점과 빈칸) 토큰 파일과 같거나 그 윗폴더면 걸린다.
//!   링크를 푼 실제 경로(`realpath`)로도 같은 비교를 한다(토큰 쪽도 링크를 푼다).
//! - 찾기 도구(`Grep`·`Glob`): 찾는 뿌리는 `path`, 없으면 `cwd`(둘 다 없으면 걸린 것). 파일 무늬 칸(`Grep`의 `glob`, `Glob`의 `pattern`)은 이름 바늘로 보고
//!   뿌리에 붙여 펼친 꼴이 토큰 파일과 맞는지 본다.
//! - 명령 칸(`command`·`cmd`, 글이나 글의 배열): 셸 따옴표(`'` `"` `\` 백틱)를 지운 꼴과, 변수 펼치기·`$`·제어 문자(줄 잇기)까지 지운 꼴에서 이름 바늘
//!   (`local-token`, 설정한 파일의 이름, 설정했으면 그 환경 변수 이름)과 폴더 바늘(`jangseung/launch`·`b-studio/launch`)을 낱말 경계로 찾는다. `..`을 접은 꼴로도 찾는다.
//!   낱말은 `command_reaches`가 본다: 토큰이나 홈 아래 윗폴더로 풀리면 걸리고, 홈과 그 위는 찾거나 묶는 프로그램이 든 조각에서만 걸리며, 글로브는 펼쳐 맞춘다.
//! - 그 밖의 칸(쓰는 글의 본문·글을 찾는 무늬)은 보지 않는다. 문서에 경로를 적거나 소스에서 이름을 찾는 일을 막지 않으려는 것이다(그 일로는 토큰을 읽지 못한다).
//!
//! 막지 못하는 것(받아들인 한계): 스크립트가 경로를 조립해 읽기(문자열 잇기·base64로 감춘 경로), 변수·명령 치환에 담아 조립한 경로, `$'\x74'` 같은 이스케이프,
//! 판정과 실제 읽기 사이에 링크를 바꿔치기, 작업 폴더 안의 링크를 따라가는 찾기, 목록 밖의 프로그램으로 홈을 통째로 읽기. 같은 사용자의 프로세스를 막는 수단은 없다.

use crate::js_json::JsValue;
use crate::node_path;
use crate::path_policy::fold_name;

/// 토큰 파일의 이름(두 기본 자리 공통)
pub const LOCAL_TOKEN_FILE_NAME: &str = "local-token";
/// 토큰 파일이 든 폴더의 이름(`~/.cache/{이름}/launch`)
const LAUNCH_DIR_NAME: &str = "launch";
/// 토큰 파일 자리를 바꾸는 환경 변수(새 이름·옛 이름)
pub const LOCAL_TOKEN_ENV: &str = "JANGSEUNG_LOCAL_TOKEN_FILE";
const LOCAL_TOKEN_ENV_LEGACY: &str = "B_STUDIO_LOCAL_TOKEN_FILE";

/// 도구를 막을 때 에이전트에게 보이는 글. 내부 문서 번호와 경로를 싣지 않는다
pub const LOCAL_TOKEN_DENY: &str = "[jangseung] 이 도구 호출은 스튜디오의 로컬 토큰 파일을 가리켜 막았습니다. 이 파일은 사람이 쓰는 통로의 열쇠라 에이전트가 읽거나 바꾸지 않습니다.";

/// 경로로 읽는 칸
const PATH_KEYS: [&str; 3] = ["file_path", "notebook_path", "path"];
/// 셸 명령으로 읽는 칸
const COMMAND_KEYS: [&str; 2] = ["command", "cmd"];
/// 도구 입력을 따라 내려가는 깊이 상한. 넘으면 모르는 입력이라 걸린 것으로 본다
const MAX_DEPTH: usize = 64;

/// 막을 토큰 파일 자리와 바늘. 부르는 쪽이 서버의 환경(HOME·설정한 자리)으로 만든다
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalTokenTargets {
    /// 토큰 파일 자리(절대 경로, 정리한 꼴)
    files: Vec<String>,
    /// 셸 명령에서 찾는 이름 바늘(접은 꼴)
    names: Vec<String>,
    /// 셸 명령에서 찾는 폴더 바늘(접은 꼴, `이름/launch`)
    dirs: Vec<String>,
    /// 홈 폴더(정리한 꼴). 모르면 `~`·`$HOME`을 펼치지 않는다
    home: Option<String>,
}

impl LocalTokenTargets {
    /// 막을 토큰 파일 자리(시험·로그용)
    pub fn files(&self) -> &[String] {
        &self.files
    }
}

fn trimmed_path(path: &str) -> String {
    let normalized = node_path::normalize(path);
    if normalized.len() > 1 {
        normalized.trim_end_matches('/').to_owned()
    } else {
        normalized
    }
}

/// 막을 자리를 만든다. `home`은 서버가 토큰 자리를 정할 때 쓰는 홈(Node `env.HOME ?? homedir()`, Rust `auth::home_dir`),
/// `configured`는 `JANGSEUNG_LOCAL_TOKEN_FILE`(옛 이름 포함)의 값이다. 서버가 실제로 쓰는 자리 하나만이 아니라 **두 기본 자리와 설정한 자리를 모두** 막는다(거부 목록)
pub fn local_token_targets(home: Option<&str>, configured: Option<&str>) -> LocalTokenTargets {
    let mut targets = LocalTokenTargets { names: vec![fold_name(LOCAL_TOKEN_FILE_NAME)], ..LocalTokenTargets::default() };
    for data in [crate::data_dir::DATA_NAME, crate::data_dir::LEGACY_DATA_NAME] {
        targets.dirs.push(fold_name(&format!("{data}/{LAUNCH_DIR_NAME}")));
    }
    if let Some(home) = home.filter(|home| node_path::is_absolute(home) && !home.contains('\0')) {
        let home = trimmed_path(home);
        let (next, legacy) = crate::data_dir::candidates(&node_path::join(&[&home, ".cache"]), LAUNCH_DIR_NAME, false);
        for dir in [next, legacy] {
            targets.files.push(node_path::join(&[&dir, LOCAL_TOKEN_FILE_NAME]));
        }
        targets.home = Some(home);
    }
    if let Some(file) = configured.map(crate::js::trim).filter(|file| !file.is_empty()) {
        let name = node_path::basename(file);
        if !name.is_empty() {
            targets.names.push(fold_name(&name));
        }
        for env in [LOCAL_TOKEN_ENV, LOCAL_TOKEN_ENV_LEGACY] {
            targets.names.push(fold_name(env));
        }
        if node_path::is_absolute(file) && !file.contains('\0') {
            targets.files.push(trimmed_path(file));
        }
    }
    targets.names.dedup();
    targets.files.dedup();
    targets
}

/// 훅 입력(`{tool_name, tool_input, cwd, …}`)이 토큰 파일을 가리키는가. 링크는 이 컴퓨터의 파일 시스템으로 푼다
pub fn reaches_local_token(input: &JsValue, targets: &LocalTokenTargets) -> bool {
    reaches_local_token_with(input, targets, &real_path)
}

/// 막을 때의 글. 걸리지 않으면 `None`
pub fn local_token_deny(input: &JsValue, targets: &LocalTokenTargets) -> Option<&'static str> {
    reaches_local_token(input, targets).then_some(LOCAL_TOKEN_DENY)
}

fn real_path(path: &str) -> Option<String> {
    std::fs::canonicalize(path).ok().map(|real| real.to_string_lossy().into_owned())
}

#[derive(Default)]
struct Found<'a> {
    paths: Vec<&'a str>,
    commands: Vec<&'a str>,
}

/// 도구 입력에서 경로 칸과 명령 칸의 글을 모은다. 배열은 칸 이름을 물려받는다. 깊이 상한을 넘으면 `false`(모름)
fn collect<'a>(value: &'a JsValue, key: Option<&str>, depth: usize, found: &mut Found<'a>) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match value {
        JsValue::Str(text) => {
            match key {
                Some(key) if PATH_KEYS.contains(&key) => found.paths.push(text),
                Some(key) if COMMAND_KEYS.contains(&key) => found.commands.push(text),
                // 도구 입력이 통째로 글이면 명령으로 읽는다
                None => found.commands.push(text),
                _ => {}
            }
            true
        }
        JsValue::Arr(items) => items.iter().all(|item| collect(item, key, depth + 1, found)),
        JsValue::Obj(object) => object.entries().iter().all(|(name, item)| collect(item, Some(name), depth + 1, found)),
        _ => true,
    }
}

/// 경로를 받아 그 아래를 찾는 도구와 그 도구의 파일 무늬 칸. `path`가 없으면 `cwd`에서 찾는다
fn search_pattern_key(input: &JsValue) -> Option<&'static str> {
    let Some(JsValue::Str(tool)) = input.prop("tool_name") else { return None };
    match fold_name(tool).as_str() {
        "grep" => Some("glob"),
        "glob" => Some("pattern"),
        _ => None,
    }
}

/// 판정 본체. `resolve`는 링크를 푼 실제 경로(없거나 못 풀면 `None`)
pub fn reaches_local_token_with(input: &JsValue, targets: &LocalTokenTargets, resolve: &dyn Fn(&str) -> Option<String>) -> bool {
    let JsValue::Obj(_) = input else { return true };
    let Some(tool_input) = input.prop("tool_input") else { return false };
    let cwd = match input.prop("cwd") {
        Some(JsValue::Str(cwd)) if node_path::is_absolute(cwd) && !cwd.contains('\0') => Some(trimmed_path(cwd)),
        _ => None,
    };
    let mut found = Found::default();
    if !collect(tool_input, None, 0, &mut found) {
        return true;
    }
    let view = TargetView::new(targets, resolve);
    if let Some(pattern_key) = search_pattern_key(input) {
        if search_reaches(tool_input, pattern_key, cwd.as_deref(), targets, &view) {
            return true;
        }
    }
    for path in &found.paths {
        if mentions(path, targets, false) {
            return true;
        }
        match absolute(path, cwd.as_deref(), targets.home.as_deref()) {
            Some(full) => {
                if view.classify(&full).is_some() {
                    return true;
                }
            }
            // 상대 경로인데 기준 폴더를 모르거나 NUL이 든 경로: 어디를 가리키는지 모른다
            None => return true,
        }
    }
    for command in &found.commands {
        if mentions(command, targets, true) || command_reaches(command, cwd.as_deref(), targets, &view) {
            return true;
        }
    }
    false
}

/// 찾기 도구(`Grep`·`Glob`): 찾는 뿌리(`path`, 없으면 `cwd`)가 토큰이나 그 윗폴더면 걸린다. 뿌리를 모르면 걸린 것이다.
/// 파일 무늬 칸(`Grep`의 `glob`, `Glob`의 `pattern`)은 이름·폴더 바늘로 보고, 뿌리에 붙여(절대·`~` 무늬는 그대로) 토큰 파일과 맞는지 본다.
/// 글을 찾는 `Grep`의 `pattern`은 보지 않는다(소스에서 이름을 찾는 일로는 토큰을 읽지 못한다)
fn search_reaches(tool_input: &JsValue, pattern_key: &str, cwd: Option<&str>, targets: &LocalTokenTargets, view: &TargetView) -> bool {
    let home = targets.home.as_deref();
    let root = match tool_input.prop("path") {
        Some(JsValue::Str(path)) if !crate::js::trim(path).is_empty() => absolute(path, cwd, home),
        _ => cwd.map(str::to_owned),
    };
    let Some(root) = root else { return true };
    if view.classify(&root).is_some() {
        return true;
    }
    let Some(JsValue::Str(pattern)) = tool_input.prop(pattern_key) else { return false };
    if mentions(pattern, targets, false) {
        return true;
    }
    match absolute(pattern, Some(&root), home) {
        Some(full) => view.glob_reach(&full) == Some(Reach::File),
        None => true,
    }
}

/// 찾거나 묶으며 폴더 아래를 통째로 읽는 프로그램(접은 이름). 이 프로그램이 든 조각은 홈이나 그 위를 가리켜도 걸리고, 경로를 주지 않으면 작업 폴더를 본다.
/// 이름만 보고 옵션(`-r` 등)은 보지 않는다(`grep x ~`처럼 재귀가 아닌 꼴도 걸린다: 넓게 맞추는 쪽)
const RECURSIVE_PROGRAMS: [&str; 25] = [
    "grep", "egrep", "fgrep", "rgrep", "zgrep", "ggrep", "rg", "ag", "ack", "ugrep", "find", "gfind", "fd", "fdfind", "tar", "gtar", "bsdtar", "zip", "7z", "7za", "7zz", "rsync", "cp", "scp", "ditto",
];
/// 한 명령 안에서 따라가는 작업 폴더 후보의 상한. 넘으면 모르는 입력이라 걸린 것으로 본다
const MAX_BASES: usize = 64;

fn is_recursive_program(word: &str) -> bool {
    let name = fold_name(word.rsplit('/').next().unwrap_or(word));
    RECURSIVE_PROGRAMS.contains(&name.as_str())
}

/// 셸 명령의 낱말을 본다. 명령을 단순 명령 조각(`;` `|` `&` `(` `)` 줄바꿈)으로 나누고, 조각의 낱말(빈칸·`<` `>` `=`로 자름)마다
/// - 토큰 파일이나 홈 아래의 그 윗폴더(`~/.cache`, `~/.cache/jangseung` 등)로 풀리면 걸린다
/// - 홈이나 그 위(`~`, `/`)로 풀리면 조각에 찾는·묶는 프로그램이 있을 때만 걸린다(`cd ~`·`ls ~`는 지난다)
/// - 글로브(`*` `?` `[` `{`, 변수)는 펼친 꼴이 토큰 파일과 맞으면 걸리고, 윗폴더와 맞으면 찾는 프로그램이 있을 때만 걸린다
///
/// 상대 낱말은 작업 폴더와, 앞서 나온 `cd`·`pushd`의 대상 **모두**에 붙여 본다(어느 `cd`가 실제로 돌았는지 모르므로 넓게)
fn command_reaches(command: &str, cwd: Option<&str>, targets: &LocalTokenTargets, view: &TargetView) -> bool {
    let home = targets.home.as_deref();
    let plain = shell_plain(command);
    let mut bases: Vec<String> = cwd.map(str::to_owned).into_iter().collect();
    for segment in plain.split(|c: char| matches!(c, ';' | '|' | '&' | '(' | ')' | '\n' | '\r')) {
        let words: Vec<&str> = segment.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '=')).filter(|word| !word.is_empty()).collect();
        let recursive = words.iter().any(|word| is_recursive_program(word));
        if recursive {
            // 경로를 주지 않은 찾기는 작업 폴더를 읽는다
            if bases.is_empty() || bases.iter().any(|base| view.classify(base).is_some()) {
                return true;
            }
        }
        for word in &words {
            if word_reaches(word, &bases, home, recursive, view) {
                return true;
            }
        }
        for (at, word) in words.iter().enumerate() {
            if !matches!(fold_name(word).as_str(), "cd" | "pushd") {
                continue;
            }
            let target = words[at + 1..].iter().find(|next| !next.starts_with('-') || **next == "-");
            let next: Vec<String> = match target {
                None => home.map(str::to_owned).into_iter().collect(),
                Some(&"-") => Vec::new(),
                Some(target) => resolve_word(target, &bases, home),
            };
            for base in next {
                if is_glob(&base) {
                    // 펼친 꼴을 따라가지는 못한다. 토큰이나 홈 아래 윗폴더와 맞으면 걸린 것으로 본다
                    if matches!(view.glob_reach(&base), Some(Reach::File | Reach::Low)) {
                        return true;
                    }
                } else if !bases.contains(&base) {
                    bases.push(base);
                }
            }
            if bases.len() > MAX_BASES {
                return true;
            }
        }
    }
    false
}

/// 낱말이 가리킬 수 있는 절대 경로들: 절대·`~`·`$HOME` 낱말은 하나, 상대 낱말은 작업 폴더 후보마다 하나
fn resolve_word(word: &str, bases: &[String], home: Option<&str>) -> Vec<String> {
    match absolute(word, None, home) {
        Some(full) => vec![full],
        None => bases.iter().filter_map(|base| absolute(word, Some(base), home)).collect(),
    }
}

fn is_glob(word: &str) -> bool {
    word.contains(['*', '?', '[', '{', '$'])
}

/// 글로브인지는 `~`·`$HOME`을 펼친 뒤의 꼴로 정한다(`ls $HOME/.cache`와 `ls ~/.cache`가 같게)
fn word_reaches(word: &str, bases: &[String], home: Option<&str>, recursive: bool, view: &TargetView) -> bool {
    resolve_word(word, bases, home).iter().any(|full| {
        let glob = is_glob(full);
        let reach = if glob { view.glob_reach(full) } else { view.classify(full) };
        match reach {
            Some(Reach::File) => true,
            Some(Reach::Low) => !glob || recursive,
            Some(Reach::High) => recursive,
            None => false,
        }
    })
}

/// 경로가 토큰에 닿는 정도. 순서는 약한 것부터(`max`로 가장 센 것을 고른다)
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    /// 홈이나 그 위의 윗폴더(`/`, `~`)
    High,
    /// 홈 아래의 윗폴더(`~/.cache`, `~/.cache/jangseung/launch` 등). 홈을 모르면 `/`가 아닌 모든 윗폴더
    Low,
    /// 토큰 파일 자체
    File,
}

/// 이름 하나를 견줄 꼴로 접는다(조각마다 `fold_name`)
fn fold_path(path: &str) -> String {
    path.split('/').map(fold_name).collect::<Vec<_>>().join("/")
}

/// 절대 경로를 조각으로(뿌리는 빈 목록)
fn segments_of(path: &str) -> Vec<&str> {
    path.split('/').filter(|part| !part.is_empty()).collect()
}

/// 토큰 자리를 접은 꼴로 들고, 링크를 푼 꼴은 처음 필요할 때 만든다(맞는 경로가 없으면 토큰 쪽의 파일 시스템을 건드리지 않는다)
struct TargetView<'a> {
    targets: &'a LocalTokenTargets,
    resolve: &'a dyn Fn(&str) -> Option<String>,
    lexical: Vec<String>,
    real: std::cell::OnceCell<Vec<String>>,
    home: Option<String>,
    real_home: std::cell::OnceCell<Vec<String>>,
}

impl<'a> TargetView<'a> {
    fn new(targets: &'a LocalTokenTargets, resolve: &'a dyn Fn(&str) -> Option<String>) -> Self {
        TargetView {
            targets,
            resolve,
            lexical: targets.files.iter().map(|file| fold_path(file)).collect(),
            real: std::cell::OnceCell::new(),
            home: targets.home.as_deref().map(fold_path),
            real_home: std::cell::OnceCell::new(),
        }
    }

    /// 토큰 자리의 실제 경로: 있는 가장 깊은 윗폴더의 링크를 풀고 나머지 조각을 붙인다(토큰 파일이 아직 없어도 폴더 링크를 따른다)
    fn real(&self) -> &[String] {
        self.real.get_or_init(|| {
            let mut out = Vec::new();
            for file in &self.targets.files {
                let mut rest: Vec<String> = Vec::new();
                let mut at = file.clone();
                loop {
                    if let Some(real) = (self.resolve)(&at) {
                        let mut parts = vec![real];
                        parts.extend(rest.iter().rev().cloned());
                        let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
                        out.push(fold_path(&trimmed_path(&node_path::join(&refs))));
                        break;
                    }
                    if at == "/" || at.is_empty() {
                        break;
                    }
                    rest.push(node_path::basename(&at));
                    at = node_path::dirname(&at);
                }
            }
            out
        })
    }

    /// 홈의 두 꼴(글자 그대로·링크를 푼 것)
    fn homes(&self) -> &[String] {
        self.real_home.get_or_init(|| {
            let mut homes: Vec<String> = self.home.iter().cloned().collect();
            if let Some(real) = self.targets.home.as_deref().and_then(|home| (self.resolve)(home)) {
                homes.push(fold_path(&trimmed_path(&real)));
            }
            homes
        })
    }

    /// 토큰의 윗폴더(접은 꼴)가 홈이나 그 위인가
    fn ancestor_reach(&self, ancestor: &str) -> Reach {
        if ancestor == "/" || self.homes().iter().any(|home| home == ancestor || home.starts_with(&format!("{ancestor}/"))) {
            Reach::High
        } else {
            Reach::Low
        }
    }

    fn reach_in(&self, candidate: &str, targets: &[String]) -> Option<Reach> {
        targets
            .iter()
            .filter_map(|target| {
                if candidate == target {
                    Some(Reach::File)
                } else if candidate == "/" || target.starts_with(&format!("{candidate}/")) {
                    Some(self.ancestor_reach(candidate))
                } else {
                    None
                }
            })
            .max()
    }

    /// 경로(글자 그대로, 그리고 링크를 푼 꼴)가 토큰에 닿는 가장 센 정도
    fn classify(&self, full: &str) -> Option<Reach> {
        let lexical = self.reach_in(&fold_path(&trimmed_path(full)), &self.lexical);
        if lexical == Some(Reach::File) {
            return lexical;
        }
        let Some(real) = (self.resolve)(full) else { return lexical };
        let real = fold_path(&trimmed_path(&real));
        lexical.max(self.reach_in(&real, &self.lexical)).max(self.reach_in(&real, self.real()))
    }

    /// 글로브(절대 경로 꼴)를 펼쳤을 때 토큰 파일이나 그 윗폴더와 맞는 가장 센 정도. 글로브가 아닌 앞쪽 조각은 링크를 풀어서도 본다
    fn glob_reach(&self, full: &str) -> Option<Reach> {
        let pattern = fold_path(&trimmed_path(&loosen_glob(full)));
        let parts = segments_of(&pattern);
        let mut best = self.glob_in(&parts, &self.lexical);
        if best == Some(Reach::File) {
            return best;
        }
        let raw = trimmed_path(&loosen_glob(full));
        let raw_parts = segments_of(&raw);
        let fixed = raw_parts.iter().take_while(|part| !part.contains(['*', '?', '['])).count();
        if raw_parts.len() == parts.len() && fixed > 0 && fixed < raw_parts.len() {
            if let Some(real) = (self.resolve)(&format!("/{}", raw_parts[..fixed].join("/"))) {
                let real = fold_path(&trimmed_path(&real));
                let mut real_parts = segments_of(&real);
                real_parts.extend(parts[fixed..].iter().copied());
                best = best.max(self.glob_in(&real_parts, &self.lexical)).max(self.glob_in(&real_parts, self.real()));
            }
        }
        best
    }

    fn glob_in(&self, pattern: &[&str], targets: &[String]) -> Option<Reach> {
        targets
            .iter()
            .filter_map(|target| {
                let parts = segments_of(target);
                if glob_segments_match(pattern, &parts) {
                    return Some(Reach::File);
                }
                (0..parts.len()).filter(|&depth| glob_segments_match(pattern, &parts[..depth])).map(|depth| self.ancestor_reach(&format!("/{}", parts[..depth].join("/")))).max()
            })
            .max()
    }
}

/// 셸이 펼치는 것을 넓은 글로브로 바꾼다: 중괄호 묶음(`{a,b}`)과 변수(`$X`·`${X}`)는 `*`로(어느 값이든 맞는 쪽)
fn loosen_glob(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                let rest: String = chars.clone().collect();
                if let Some(end) = rest.find('}') {
                    let skip = rest[..end].chars().count() + 1;
                    for _ in 0..skip {
                        chars.next();
                    }
                    out.push('*');
                } else {
                    out.push(c);
                }
            }
            '$' => {
                match chars.peek() {
                    Some('{') => {
                        for next in chars.by_ref() {
                            if next == '}' {
                                break;
                            }
                        }
                    }
                    Some(next) if next.is_alphanumeric() || *next == '_' => {
                        while chars.peek().is_some_and(|next| next.is_alphanumeric() || *next == '_') {
                            chars.next();
                        }
                    }
                    _ => {}
                }
                out.push('*');
            }
            _ => out.push(c),
        }
    }
    out
}

/// 조각 목록 맞추기. `**` 조각은 조각 여럿(없음 포함)과 맞는다
fn glob_segments_match(pattern: &[&str], path: &[&str]) -> bool {
    // 고전 와일드카드 맞추기(마지막 `**` 자리로 되돌아가기): 길이의 곱 이내
    let (mut p, mut s) = (0usize, 0usize);
    let mut back: Option<(usize, usize)> = None;
    while s < path.len() {
        if p < pattern.len() && pattern[p] == "**" {
            back = Some((p, s));
            p += 1;
        } else if p < pattern.len() && glob_name_match(pattern[p], path[s]) {
            p += 1;
            s += 1;
        } else if let Some((star, from)) = back {
            p = star + 1;
            s = from + 1;
            back = Some((star, from + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|part| *part == "**")
}

enum GlobToken {
    Star,
    Any,
    Class(bool, Vec<(char, char)>),
    Lit(char),
}

fn glob_tokens(pattern: &str) -> Vec<GlobToken> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        match chars[at] {
            '*' => {
                if !matches!(tokens.last(), Some(GlobToken::Star)) {
                    tokens.push(GlobToken::Star);
                }
                at += 1;
            }
            '?' => {
                tokens.push(GlobToken::Any);
                at += 1;
            }
            '[' => {
                let mut end = at + 1;
                let negate = matches!(chars.get(end), Some('!' | '^'));
                if negate {
                    end += 1;
                }
                let start = end;
                if chars.get(end) == Some(&']') {
                    end += 1;
                }
                while end < chars.len() && chars[end] != ']' {
                    end += 1;
                }
                if end >= chars.len() {
                    tokens.push(GlobToken::Lit('['));
                    at += 1;
                    continue;
                }
                let inner = &chars[start..end];
                let mut ranges = Vec::new();
                let mut i = 0;
                while i < inner.len() {
                    if i + 2 < inner.len() && inner[i + 1] == '-' {
                        ranges.push((inner[i], inner[i + 2]));
                        i += 3;
                    } else {
                        ranges.push((inner[i], inner[i]));
                        i += 1;
                    }
                }
                tokens.push(GlobToken::Class(negate, ranges));
                at = end + 1;
            }
            c => {
                tokens.push(GlobToken::Lit(c));
                at += 1;
            }
        }
    }
    tokens
}

fn glob_token_match(token: &GlobToken, c: char) -> bool {
    match token {
        GlobToken::Star => true,
        GlobToken::Any => true,
        GlobToken::Class(negate, ranges) => ranges.iter().any(|(low, high)| *low <= c && c <= *high) != *negate,
        GlobToken::Lit(lit) => *lit == c,
    }
}

/// 조각 하나 맞추기. `*`는 점으로 시작하는 이름에도 맞는다(셸의 `dotglob`을 켠 쪽: 넓게)
fn glob_name_match(pattern: &str, name: &str) -> bool {
    let tokens = glob_tokens(pattern);
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut s) = (0usize, 0usize);
    let mut back: Option<(usize, usize)> = None;
    while s < name.len() {
        if p < tokens.len() && matches!(tokens[p], GlobToken::Star) {
            back = Some((p, s));
            p += 1;
        } else if p < tokens.len() && glob_token_match(&tokens[p], name[s]) {
            p += 1;
            s += 1;
        } else if let Some((star, from)) = back {
            p = star + 1;
            s = from + 1;
            back = Some((star, from + 1));
        } else {
            return false;
        }
    }
    tokens[p..].iter().all(|token| matches!(token, GlobToken::Star))
}

/// `~`·`$HOME`·`${HOME}`을 펼치고 상대 경로는 `cwd`에 붙인다. 기준을 모르는 상대 경로와 NUL은 `None`(모름)
fn absolute(raw: &str, cwd: Option<&str>, home: Option<&str>) -> Option<String> {
    if raw.contains('\0') {
        return None;
    }
    let expanded = match home {
        Some(home) => {
            let rest = if raw == "~" || raw.starts_with("~/") {
                Some(&raw[1..])
            } else if let Some(rest) = raw.strip_prefix("${HOME}") {
                (rest.is_empty() || rest.starts_with('/')).then_some(rest)
            } else if let Some(rest) = raw.strip_prefix("$HOME") {
                (rest.is_empty() || rest.starts_with('/')).then_some(rest)
            } else {
                None
            };
            rest.map_or_else(|| raw.to_owned(), |rest| format!("{home}{rest}"))
        }
        None => raw.to_owned(),
    };
    if node_path::is_absolute(&expanded) {
        return Some(node_path::normalize(&expanded));
    }
    cwd.map(|cwd| node_path::join(&[cwd, &expanded]))
}

/// 셸이 이름의 일부로 읽지 않는 따옴표·역슬래시·백틱을 지운다(넓게 맞추는 쪽)
fn shell_plain(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, '\'' | '"' | '\\' | '`')).collect()
}

/// 바늘을 찾을 둘째 꼴: 변수 펼치기(`$X`·`${X}`, 빈 값일 수 있다)와 `$`(`$'…'`·`$"…"`의 앞 글자)를 지우고, 따옴표·역슬래시·백틱과
/// 제어 문자(줄 잇기 `\`+줄바꿈의 줄바꿈 포함)를 지운다. 낱말이 붙을 수 있으므로 첫 꼴(`shell_plain`)과 **함께** 본다
fn shell_squeezed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' {
            match chars.peek() {
                Some('{') => {
                    for next in chars.by_ref() {
                        if next == '}' {
                            break;
                        }
                    }
                }
                Some(next) if next.is_ascii_alphabetic() || *next == '_' => {
                    while chars.peek().is_some_and(|next| next.is_ascii_alphanumeric() || *next == '_') {
                        chars.next();
                    }
                }
                _ => {}
            }
            continue;
        }
        if matches!(c, '\'' | '"' | '\\' | '`') || c.is_control() {
            continue;
        }
        out.push(c);
    }
    out
}

/// 겹친 `/`와 `/./`를 하나로 모은다
fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '/' && out.ends_with('/') {
            continue;
        }
        out.push(c);
        if out.ends_with("/./") {
            out.truncate(out.len() - 2);
        }
    }
    out
}

/// `조각/../`를 지운 꼴(`..`이 아닌 조각만). 지우면 바늘이 사라질 수 있으므로 원래 꼴과 **함께** 본다
fn drop_parents(text: &str) -> String {
    let mut current = text.to_owned();
    loop {
        let mut changed = false;
        let mut from = 0;
        while let Some(found) = current[from..].find("/../") {
            let at = from + found;
            let start = current[..at].rfind(|c: char| c == '/' || c.is_whitespace()).map_or(0, |i| i + 1);
            let segment = &current[start..at];
            if !segment.is_empty() && segment != ".." && segment != "." {
                current.replace_range(start..at + 4, "");
                changed = true;
                break;
            }
            from = at + 1;
        }
        if !changed {
            return current;
        }
    }
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// 바늘이 이름 경계로 들어 있는가(앞뒤가 이름 글자가 아니다). `local-token.ts`는 걸리지 않고 `local-token*`·`local-token/`은 걸린다
fn contains_bounded(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    hay.match_indices(needle).any(|(at, _)| {
        let before = hay[..at].chars().next_back();
        let after = hay[at + needle.len()..].chars().next();
        !before.is_some_and(is_name_char) && !after.is_some_and(is_name_char)
    })
}

/// 글이 토큰 파일의 이름·폴더·설정 변수를 말하는가. `shell`이면 셸 따옴표를 지운 꼴과 펼치기·제어 문자까지 지운 꼴을 함께 본다
fn mentions(text: &str, targets: &LocalTokenTargets, shell: bool) -> bool {
    let plains = if shell { vec![shell_plain(text), shell_squeezed(text)] } else { vec![text.to_owned()] };
    plains.iter().any(|plain| {
        // 접기(호환 분해·보이지 않는 글자 지우기)를 먼저 해서 전각 `／`·`．`도 구분자와 점으로 모은다
        let folded = collapse(&fold_name(plain));
        let forms = [folded.clone(), collapse(&drop_parents(&folded))];
        forms.iter().any(|form| targets.names.iter().chain(targets.dirs.iter()).any(|needle| contains_bounded(form, needle)))
    })
}


#[cfg(test)]
#[path = "local_token_guard_tests.rs"]
mod tests;
