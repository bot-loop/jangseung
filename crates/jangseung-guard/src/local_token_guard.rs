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
//! - 명령 칸(`command`·`cmd`, 글이나 글의 배열): 셸 따옴표(`'` `"` `\` 백틱)를 지우고 접은 글에서 이름 바늘(`local-token`, 설정한 파일의 이름,
//!   설정했으면 그 환경 변수 이름)과 폴더 바늘(`jangseung/launch`·`b-studio/launch`)을 낱말 경계로 찾는다. `..`을 접은 꼴로도 한 번 더 찾는다.
//!   명령의 낱말마다 링크를 푼 실제 경로가 토큰 파일이나 그 폴더면 걸린다(`cat tok-link`, `grep -r . launch-link`).
//! - 그 밖의 칸(쓰는 글의 본문·찾는 무늬)은 보지 않는다. 문서에 경로를 적거나 소스에서 이름을 찾는 일을 막지 않으려는 것이다(그 일로는 토큰을 읽지 못한다).
//!
//! 막지 못하는 것(받아들인 한계): 스크립트가 경로를 조립해 읽기(문자열 잇기·base64로 감춘 경로·환경 변수 조립), `cd`를 나눠 이름 없이 와일드카드로 읽기,
//! 셸 확장(중괄호·명령 치환)으로 만든 이름, 판정과 실제 읽기 사이에 링크를 바꿔치기, 작업 폴더 안의 링크를 따라가는 찾기. 같은 사용자의 프로세스를 막는 수단은 없다.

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
    if found.paths.is_empty() && found.commands.is_empty() {
        return false;
    }
    let view = TargetView::new(targets, resolve);
    for path in &found.paths {
        if mentions(path, targets, false) {
            return true;
        }
        match absolute(path, cwd.as_deref(), targets.home.as_deref()) {
            Some(full) => {
                if view.path_hits(&full, true) {
                    return true;
                }
            }
            // 상대 경로인데 기준 폴더를 모르거나 NUL이 든 경로: 어디를 가리키는지 모른다
            None => return true,
        }
    }
    for command in &found.commands {
        if mentions(command, targets, true) {
            return true;
        }
        for word in words(command) {
            if let Some(full) = absolute(&word, cwd.as_deref(), targets.home.as_deref()) {
                if view.path_hits(&full, false) {
                    return true;
                }
            }
        }
    }
    false
}

/// 이름 하나를 견줄 꼴로 접는다(조각마다 `fold_name`)
fn fold_path(path: &str) -> String {
    path.split('/').map(fold_name).collect::<Vec<_>>().join("/")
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

    /// `ancestor`: 경로 칸은 토큰의 윗폴더도 걸린다(찾기 도구가 그 아래를 읽는다). 명령 낱말은 토큰 파일과 그 폴더만 걸린다
    /// (명령의 `~`·`/` 같은 낱말까지 막으면 평범한 명령이 막힌다). 폴더가 홈이나 그 위면 폴더로는 걸지 않는다
    fn path_hits(&self, full: &str, ancestor: bool) -> bool {
        let lexical = fold_path(&trimmed_path(full));
        if self.matches(&lexical, &self.lexical, ancestor) {
            return true;
        }
        let Some(real) = (self.resolve)(full) else { return false };
        let real = fold_path(&trimmed_path(&real));
        self.matches(&real, &self.lexical, ancestor) || self.matches(&real, self.real(), ancestor)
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

    fn matches(&self, candidate: &str, targets: &[String], ancestor: bool) -> bool {
        targets.iter().any(|target| {
            if candidate == target {
                return true;
            }
            if ancestor {
                return candidate == "/" || target.starts_with(&format!("{candidate}/"));
            }
            let parent = node_path::dirname(target);
            if candidate != parent || parent == "/" {
                return false;
            }
            !self.homes().iter().any(|home| *home == parent || home.starts_with(&format!("{parent}/")))
        })
    }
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

/// 글이 토큰 파일의 이름·폴더·설정 변수를 말하는가. `shell`이면 셸 따옴표를 먼저 지운다
fn mentions(text: &str, targets: &LocalTokenTargets, shell: bool) -> bool {
    let plain = if shell { shell_plain(text) } else { text.to_owned() };
    // 접기(호환 분해·보이지 않는 글자 지우기)를 먼저 해서 전각 `／`·`．`도 구분자와 점으로 모은다
    let folded = collapse(&fold_name(&plain));
    let forms = [folded.clone(), collapse(&drop_parents(&folded))];
    forms.iter().any(|form| targets.names.iter().chain(targets.dirs.iter()).any(|needle| contains_bounded(form, needle)))
}

/// 명령을 낱말로 자른다: 셸 따옴표를 지우고 빈칸과 셸 기호(`;|&<>()=`)에서 자른다
fn words(command: &str) -> Vec<String> {
    let plain = shell_plain(command);
    let mut out: Vec<String> = plain.split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '=')).filter(|word| !word.is_empty()).map(str::to_owned).collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
#[path = "local_token_guard_tests.rs"]
mod tests;
