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
//! - 명령 칸(`command`·`cmd`, 글이나 글의 배열): 셸 따옴표(`'` `"` `\` 백틱)를 지운 꼴과, 변수 펼치기·`$`·제어 문자까지 지운 꼴에서 이름 바늘
//!   (`local-token`, 설정한 파일의 이름, 설정했으면 그 환경 변수 이름)과 폴더 바늘(`jangseung/launch`·`b-studio/launch`)을 낱말 경계로 찾는다. `..`을 접은 꼴로도 찾는다.
//!   `$'…'`는 이스케이프를 푼 꼴로도 본다. `CDPATH`(zsh의 `cdpath`·`auto_cd`·`cdable_vars`)를 말하면 `cd`를 따라갈 수 없어 걸린다.
//!   낱말은 `command_reaches`가 bash로 읽은 꼴과 zsh로 읽은 꼴 둘 다로 본다: 줄 잇기를 먼저 잇고, `~`·`~이름`·`~+`·`$HOME`·`$PWD`와 이 명령에서 대입한 변수를 펼치고
//!   (모르는 변수로 시작하면 `/**/꼬리`), 토큰이나 홈 아래 윗폴더로 풀리면 걸리고, 홈과 그 위는 찾거나 묶는 프로그램이 든 조각에서만 걸리며, 글로브는 펼쳐 맞춘다.
//! - 그 밖의 칸(쓰는 글의 본문·글을 찾는 무늬)은 보지 않는다. 문서에 경로를 적거나 소스에서 이름을 찾는 일을 막지 않으려는 것이다(그 일로는 토큰을 읽지 못한다).
//! - 판정 한 번의 일의 양에 상한(`WORK_BUDGET`)이 있고, 다 쓰면 걸린 것으로 본다(훅이 시간 상한을 넘기면 CLI가 도구를 그대로 돌리므로).
//!
//! 막지 못하는 것(받아들인 한계): 스크립트가 경로를 조립해 읽기(문자열 잇기·base64로 감춘 경로), 명령 치환의 출력과 물려받은 변수로 만든 경로(변수만 있는 낱말은 보지 않는다),
//! `read`·`IFS`·`eval`의 출력, `source`한 파일·별칭, 셸 옵션(`setopt`·`shopt`)에 달린 동작, 판정과 실제 읽기 사이의 링크 바꿔치기, 작업 폴더 안의 링크를 따라가는 찾기,
//! 목록 밖의 프로그램으로 홈을 통째로 읽기. 같은 사용자의 프로세스를 막는 수단은 없다.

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

/// 관문 폴더 뿌리의 이름(`~/.cache/{이름}/agent-gateway`, #1887). 세션마다 그 아래에 폴더를 두고 훅 토큰이 든 주소 파일과 CLI 설정을 쓴다
const GATEWAY_DIR_NAME: &str = "agent-gateway";
/// 관문 폴더 뿌리를 바꾸는 환경 변수(새 이름·옛 이름)
pub const GATEWAY_DIR_ENV: &str = "JANGSEUNG_AGENT_GATEWAY_DIR";
const GATEWAY_DIR_ENV_LEGACY: &str = "B_STUDIO_AGENT_GATEWAY_DIR";
/// 훅 스크립트가 관문 주소와 훅 토큰을 읽는 파일의 이름(셸 명령에서 이름 바늘로 찾는다)
const GATEWAY_ADDRESS_FILE_NAME: &str = "b-studio-gateway.json";
/// 관문 폴더를 가리켜 막을 때의 글(#1887). 내부 문서 번호와 경로를 싣지 않는다
pub const GATEWAY_DIR_DENY: &str = "[jangseung] 이 도구 호출은 에이전트 관문의 설정 폴더를 가리켜 막았습니다. 이 폴더의 파일에는 관문을 부르는 열쇠가 있어 에이전트가 읽거나 바꾸지 않습니다.";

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
    /// 아래를 통째로 막는 폴더(관문 폴더 뿌리, #1887, 절대 경로, 정리한 꼴). 이 폴더와 그 아래 모두, 그리고 그 윗폴더는 토큰 파일의 윗폴더와 같게 본다
    trees: Vec<String>,
    /// 관문 폴더의 이름 바늘(접은 꼴: 주소 파일 이름, 설정했으면 그 환경 변수 이름)
    tree_names: Vec<String>,
    /// 관문 폴더의 폴더 바늘(접은 꼴, `이름/agent-gateway`)
    tree_dirs: Vec<String>,
}

impl LocalTokenTargets {
    /// 막을 토큰 파일 자리(시험·로그용)
    pub fn files(&self) -> &[String] {
        &self.files
    }

    /// 아래를 통째로 막는 폴더(시험·로그용)
    pub fn trees(&self) -> &[String] {
        &self.trees
    }

    /// 관문 폴더도 막는다(#1887): 두 기본 뿌리(`~/.cache/{jangseung|b-studio}/agent-gateway`)와, 설정했으면 `JANGSEUNG_AGENT_GATEWAY_DIR`의 뿌리.
    /// 세션의 관문 폴더는 뿌리 아래에 있으므로 뿌리를 막으면 함께 막힌다. 홈은 `local_token_targets`에 준 값을 쓴다(서버가 관문 뿌리를 정하는 홈과 같다).
    /// 상대 경로로 설정한 뿌리는 어디인지 모르므로 자리로는 넣지 않고 바늘(환경 변수 이름)만 넣는다(서버도 상대 경로의 뿌리를 쓰지 않는다)
    pub fn with_gateway_dirs(mut self, configured: Option<&str>) -> Self {
        for data in [crate::data_dir::DATA_NAME, crate::data_dir::LEGACY_DATA_NAME] {
            self.tree_dirs.push(fold_name(&format!("{data}/{GATEWAY_DIR_NAME}")));
        }
        self.tree_names.push(fold_name(GATEWAY_ADDRESS_FILE_NAME));
        if let Some(home) = self.home.clone() {
            let (next, legacy) = crate::data_dir::candidates(&node_path::join(&[&home, ".cache"]), GATEWAY_DIR_NAME, false);
            self.trees.push(next);
            self.trees.push(legacy);
        }
        if let Some(root) = configured.map(crate::js::trim).filter(|root| !root.is_empty()) {
            for env in [GATEWAY_DIR_ENV, GATEWAY_DIR_ENV_LEGACY] {
                self.tree_names.push(fold_name(env));
            }
            if node_path::is_absolute(root) && !root.contains('\0') {
                self.trees.push(trimmed_path(root));
            }
        }
        self.trees.dedup();
        self.tree_names.dedup();
        self
    }

    /// 관문 폴더를 뺀 꼴(막는 글을 고를 때 쓴다)
    fn token_only(&self) -> Self {
        LocalTokenTargets { trees: Vec::new(), tree_names: Vec::new(), tree_dirs: Vec::new(), ..self.clone() }
    }

    /// 셸 명령·경로 칸에서 찾는 이름 바늘(토큰과 관문 폴더)
    fn all_names(&self) -> impl Iterator<Item = &String> {
        self.names.iter().chain(self.tree_names.iter())
    }

    /// 셸 명령·경로 칸에서 찾는 폴더 바늘(토큰과 관문 폴더)
    fn all_dirs(&self) -> impl Iterator<Item = &String> {
        self.dirs.iter().chain(self.tree_dirs.iter())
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

/// 훅 입력(`{tool_name, tool_input, cwd, …}`)이 토큰 파일이나 관문 폴더를 가리키는가. 링크는 이 컴퓨터의 파일 시스템으로 풀고,
/// 있는 경로는 장치·아이노드 번호로도 견준다(링크를 풀어도 이름이 다른 별칭: macOS의 `/System/Volumes/Data/…` 같은 것)
pub fn reaches_local_token(input: &JsValue, targets: &LocalTokenTargets) -> bool {
    reaches_local_token_identified(input, targets, &real_path, &file_identity)
}

/// 막을 때의 글. 걸리지 않으면 `None`. 토큰 파일에 걸리면 토큰의 글, 관문 폴더에만 걸리면 관문의 글이다
pub fn local_token_deny(input: &JsValue, targets: &LocalTokenTargets) -> Option<&'static str> {
    if !reaches_local_token(input, targets) {
        return None;
    }
    if targets.trees.is_empty() && targets.tree_names.is_empty() && targets.tree_dirs.is_empty() {
        return Some(LOCAL_TOKEN_DENY);
    }
    // 막는 것은 정해졌다. 글만 고른다(토큰만 본 판정이 걸리면 토큰의 글)
    Some(if reaches_local_token(input, &targets.token_only()) { LOCAL_TOKEN_DENY } else { GATEWAY_DIR_DENY })
}

fn real_path(path: &str) -> Option<String> {
    std::fs::canonicalize(path).ok().map(|real| real.to_string_lossy().into_owned())
}

/// 경로가 가리키는 파일의 (장치, 아이노드). 링크를 따라간다. 없거나 못 읽으면 `None`
fn file_identity(path: &str) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn no_identity(_: &str) -> Option<(u64, u64)> {
    None
}

/// 판정 한 번이 쓰는 일의 양 상한(대략 글자 수·비교 횟수·링크 풀기). 본문은 4MiB 상한 뒤에 오지만, 그 안에서도 글로브 되돌아가기·`cd` 후보 × 낱말 곱이
/// 커질 수 있다. 다 쓰면 끝까지 보지 못한 것이라 **걸린 것으로 본다**(훅이 시간 상한을 넘기면 CLI가 도구를 그대로 돌리므로, 느려지는 쪽이 열린 쪽이다)
pub const WORK_BUDGET: u64 = 48_000_000;
/// 링크 풀기(`realpath`) 한 번의 값(시스템 호출)
const RESOLVE_COST: u64 = 256;

/// 남은 일의 양
struct Budget(std::cell::Cell<u64>);

impl Budget {
    fn new(units: u64) -> Self {
        Budget(std::cell::Cell::new(units))
    }
    /// 쓴다. 모자라면 다 쓴 것으로 두고 `false`
    fn spend(&self, units: u64) -> bool {
        let left = self.0.get();
        if left < units {
            self.0.set(0);
            false
        } else {
            self.0.set(left - units);
            true
        }
    }
    fn exhausted(&self) -> bool {
        self.0.get() == 0
    }
}

fn cost(text: &str) -> u64 {
    text.len() as u64 + 1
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

/// 판정 본체. `resolve`는 링크를 푼 실제 경로(없거나 못 풀면 `None`). 장치·아이노드로는 견주지 않는다
pub fn reaches_local_token_with(input: &JsValue, targets: &LocalTokenTargets, resolve: &dyn Fn(&str) -> Option<String>) -> bool {
    reaches_local_token_identified(input, targets, resolve, &no_identity)
}

/// 판정 본체. `identify`는 경로가 가리키는 파일의 (장치, 아이노드)(없으면 `None`)다. 있는 경로가 막을 자리와 같은 파일이거나 관문 폴더 아래면 걸린다
pub fn reaches_local_token_identified(input: &JsValue, targets: &LocalTokenTargets, resolve: &dyn Fn(&str) -> Option<String>, identify: &dyn Fn(&str) -> Option<(u64, u64)>) -> bool {
    let budget = Budget::new(WORK_BUDGET);
    judge(input, targets, resolve, identify, &budget) || budget.exhausted()
}

fn judge(input: &JsValue, targets: &LocalTokenTargets, resolve: &dyn Fn(&str) -> Option<String>, identify: &dyn Fn(&str) -> Option<(u64, u64)>, budget: &Budget) -> bool {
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
    let view = TargetView::new(targets, resolve, identify, budget);
    if let Some(pattern_key) = search_pattern_key(input) {
        if search_reaches(tool_input, pattern_key, cwd.as_deref(), targets, &view) {
            return true;
        }
    }
    for path in &found.paths {
        if mentions(path, targets, false, budget) {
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
        if budget.exhausted() {
            return true;
        }
    }
    for command in &found.commands {
        // `$'…'`(ANSI-C 따옴표)의 이스케이프를 푼 꼴도 본다
        let decoded = ansi_c_decoded(command);
        for command in std::iter::once(*command).chain(decoded.as_deref()) {
            if mentions(command, targets, true, budget) || changes_cd_rules(command) {
                return true;
            }
            // bash로 읽은 꼴과 zsh로 읽은 꼴(낱말 안의 `(a|b)`·`<1-9>`·`(#i)`는 글로브) 둘 다 본다
            let plain = shell_plain(command);
            if command_reaches(&plain, cwd.as_deref(), targets, &view, false) || command_reaches(&zsh_view(&plain), cwd.as_deref(), targets, &view, true) {
                return true;
            }
        }
    }
    false
}

/// `$'…'`(ANSI-C 따옴표)의 이스케이프(`\xHH`·`\NNN`·`\uHHHH`·`\UHHHHHHHH`·`\n` 등)를 풀고 따옴표를 지운 꼴. `$'`가 없으면 `None`
fn ansi_c_decoded(text: &str) -> Option<String> {
    if !text.contains("$'") {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    // `radix` 진법 숫자를 `most`개까지 읽는다
    let digits = |at: &mut usize, radix: u32, most: usize| -> Option<char> {
        let mut value = 0u32;
        let mut read = 0;
        while read < most && *at < chars.len() {
            let Some(digit) = chars[*at].to_digit(radix) else { break };
            value = value.saturating_mul(radix).saturating_add(digit);
            *at += 1;
            read += 1;
        }
        if read == 0 {
            None
        } else {
            char::from_u32(value)
        }
    };
    while at < chars.len() {
        if chars[at] != '$' || chars.get(at + 1) != Some(&'\'') {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        at += 2;
        while at < chars.len() && chars[at] != '\'' {
            if chars[at] != '\\' || at + 1 >= chars.len() {
                out.push(chars[at]);
                at += 1;
                continue;
            }
            let escape = chars[at + 1];
            at += 2;
            let decoded = match escape {
                'x' => digits(&mut at, 16, 2),
                'u' => digits(&mut at, 16, 4),
                'U' => digits(&mut at, 16, 8),
                '0'..='7' => {
                    at -= 1;
                    digits(&mut at, 8, 3)
                }
                'n' => Some('\n'),
                't' => Some('\t'),
                'r' => Some('\r'),
                'c' => {
                    // 제어 글자(`\cX`): 다음 글자를 먹는다
                    at += 1;
                    None
                }
                other => Some(other),
            };
            out.extend(decoded);
        }
        at += 1;
    }
    Some(out)
}

/// `cd`가 상대 대상을 다른 뿌리에서 풀게 하는 설정(`CDPATH`, zsh의 `cdpath`·`auto_cd`·`cdable_vars`)을 말하는가. 말하면 `cd`를 따라갈 수 없어 걸린 것으로 본다
fn changes_cd_rules(command: &str) -> bool {
    let folded: String = fold_name(&shell_plain(command)).chars().filter(|c| *c != '_').collect();
    ["cdpath", "autocd", "cdablevars"].iter().any(|name| contains_bounded(&folded, name))
}

/// zsh로 읽은 꼴: 낱말 **안에서** 열린 묶음(`a(b|c)`, `(#i)`, 한정자 `(.)`)의 `( ) |`는 낱말 글자로 두고, 낱말 머리의 `(`(하위 셸)와
/// 묶음 밖의 `|`·`)`는 구분자(줄바꿈)로 바꾼다. `a | b`·`(cd x && y)`·`$(…)`는 bash와 같게 나뉜다
fn zsh_view(plain: &str) -> String {
    let mut out = String::with_capacity(plain.len());
    let mut depth = 0usize;
    let mut previous: Option<char> = None;
    for c in plain.chars() {
        let word_start = previous.is_none_or(|p| p.is_whitespace() || matches!(p, ';' | '&'));
        let mapped = match c {
            '(' if !word_start => {
                depth += 1;
                '('
            }
            ')' | '|' if depth > 0 => {
                if c == ')' {
                    depth -= 1;
                }
                c
            }
            '(' | ')' | '|' => '\n',
            c if c.is_whitespace() => {
                depth = 0;
                c
            }
            c => c,
        };
        out.push(mapped);
        previous = Some(mapped);
    }
    out
}

/// 찾기 도구(`Grep`·`Glob`): 찾는 뿌리(`path`, 없으면 `cwd`)가 토큰이나 그 윗폴더면 걸린다. 뿌리를 모르면 걸린 것이다.
/// 파일 무늬 칸(`Grep`의 `glob`, `Glob`의 `pattern`)은 이름·폴더 바늘로 보고, 뿌리에 붙여(절대·`~` 무늬는 그대로) 토큰 파일과 맞는지 본다.
/// 무늬의 역슬래시 이스케이프(`laun\ch`)는 역슬래시를 지운 꼴로도 본다. 글을 찾는 `Grep`의 `pattern`은 보지 않는다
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
    let unescaped: String = pattern.chars().filter(|c| *c != '\\').collect();
    [pattern.as_str(), unescaped.as_str()].iter().any(|pattern| {
        if mentions(pattern, targets, false, view.budget) {
            return true;
        }
        match absolute(pattern, Some(&root), home) {
            Some(full) => view.glob_reach(&full, false) == Some(Reach::File),
            None => true,
        }
    })
}

/// 찾거나 묶으며 폴더 아래를 통째로 읽는 프로그램(접은 이름). 이 프로그램이 든 조각은 홈이나 그 위를 가리켜도 걸리고, 경로를 주지 않으면 작업 폴더를 본다.
/// 이름만 보고 옵션(`-r` 등)은 보지 않는다(`grep x ~`처럼 재귀가 아닌 꼴도 걸린다: 넓게 맞추는 쪽)
const RECURSIVE_PROGRAMS: [&str; 25] = [
    "grep", "egrep", "fgrep", "rgrep", "zgrep", "ggrep", "rg", "ag", "ack", "ugrep", "find", "gfind", "fd", "fdfind", "tar", "gtar", "bsdtar", "zip", "7z", "7za", "7zz", "rsync", "cp", "scp", "ditto",
];
/// 한 명령 안에서 따라가는 작업 폴더 후보의 상한. 상대 `cd`는 후보마다 풀어 늘어나므로(어느 `cd`가 실제로 돌았는지 모른다) 상한을 넘으면 모르는 입력이라 걸린 것으로 본다
const MAX_BASES: usize = 256;
/// 한 명령 안에서 기억하는 변수 대입 값의 상한. 넘으면 걸린 것으로 본다
const MAX_ASSIGNMENTS: usize = 256;

fn is_recursive_program(word: &str) -> bool {
    let name = fold_name(word.rsplit('/').next().unwrap_or(word));
    RECURSIVE_PROGRAMS.contains(&name.as_str())
}

fn is_identifier(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 한 낱말의 대입 변수를 풀어 들어가는 깊이 상한. 넘으면(서로 가리키는 대입 등) 걸린 것으로 본다
const MAX_VAR_DEPTH: usize = 4;
/// 한 변수의 값 후보, 한 낱말의 펼친 꼴 수의 상한. 넘으면 만들지 않고 걸린 것으로 본다
const MAX_VALUES: usize = 256;
/// 셸이 따로 아는 변수. 명령 안에서 대입해도 원래 뜻의 후보를 함께 둔다
const SPECIAL_VARS: [&str; 4] = ["HOME", "PWD", "OLDPWD", "XDG_CACHE_HOME"];

/// 한 명령을 읽는 동안의 셸 상태: 작업 폴더 후보와 이 명령에서 대입한 변수(값 후보. 비었으면 값을 모르는 대입)
struct Shell<'a> {
    home: Option<&'a str>,
    bases: Vec<String>,
    base_set: std::collections::HashSet<String>,
    vars: std::collections::HashMap<String, Vec<String>>,
    assignments: usize,
    zsh: bool,
    /// 앞서 `cd`가 어디로 갔는지 모른다(물려받은 변수만, 또는 근거 없이 넓힌 후보로만 풀린 대상). 그 뒤의 상대 낱말은 넓힌 후보(`/**/낱말`)도 본다
    unknown_base: bool,
}

impl Shell<'_> {
    /// 이 명령에서 `name`에 값을 정한다(`None`: `read`·명령 치환처럼 값을 모르는 대입). 앞 값을 버리지 않고 후보를 더한다(조건·반복 안의 대입).
    /// `NAME+=값`은 앞 값마다 덧붙인 꼴과 값만(물려받은 값이 비었을 때), 자기를 가리키는 값(`PATH=$PATH:x`)은 앞 값으로 푼 꼴을 더한다.
    /// 상한을 넘거나 일의 양이 모자라면 `false`(걸린 것으로 본다)
    fn assign(&mut self, name: &str, value: Option<&str>, append: bool, budget: &Budget) -> bool {
        self.assignments += 1;
        if self.assignments > MAX_ASSIGNMENTS {
            return false;
        }
        let old = self.vars.get(name).cloned().unwrap_or_default();
        let mut added: Vec<String> = Vec::new();
        // 명령 치환의 출력은 모른다(받아들인 한계)
        if let Some(value) = value.filter(|value| !value.contains("$(") && !value.contains('`')) {
            let self_refs = var_refs(value).filter(|var| var.name == name).count();
            if append {
                for previous in &old {
                    if !budget.spend(cost(previous) + cost(value)) {
                        return false;
                    }
                    added.push(format!("{previous}{value}"));
                }
                added.push(value.to_owned());
            } else if self_refs > 0 {
                // 물려받은 값만 가리키면 값을 모른다
                for previous in &old {
                    if !budget.spend(cost(value) + self_refs as u64 * cost(previous)) {
                        return false;
                    }
                    added.push(replace_var(value, name, previous));
                }
            } else {
                added.push(value.to_owned());
            }
        }
        let values = self.vars.entry(name.to_owned()).or_default();
        for value in added {
            if !budget.spend(cost(&value) + 64) {
                return false;
            }
            if !values.contains(&value) {
                values.push(value);
            }
        }
        values.len() <= MAX_VALUES
    }

    /// 조각의 낱말에서 대입을 읽는다: `NAME=값`·`NAME+=값`(`export`·`declare`·`local` 뒤도), `for NAME in 목록`(목록 낱말이 값 후보),
    /// `read NAME…`·`mapfile`·`readarray`·`printf -v NAME`(값을 모름). 상한을 넘으면 `false`
    fn read_assignments(&mut self, tokens: &[&str], budget: &Budget) -> bool {
        let folded: Vec<String> = tokens.iter().map(|token| fold_name(token)).collect();
        if let (Some(keyword), Some(name)) = (folded.first(), tokens.get(1)) {
            if matches!(keyword.as_str(), "for" | "select") && is_identifier(name) {
                if tokens.get(2) == Some(&"in") {
                    for value in &tokens[3..] {
                        if !self.assign(name, Some(value), false, budget) {
                            return false;
                        }
                    }
                } else if !self.assign(name, None, false, budget) {
                    return false;
                }
            }
        }
        for (at, token) in tokens.iter().enumerate() {
            if let Some((name, value)) = token.split_once('=') {
                let (name, append) = match name.strip_suffix('+') {
                    Some(name) => (name, true),
                    None => (name, false),
                };
                if is_identifier(name) && !self.assign(name, Some(value), append, budget) {
                    return false;
                }
            }
            let unknown: Vec<&str> = match folded[at].as_str() {
                "read" | "mapfile" | "readarray" | "vared" => tokens[at + 1..].iter().copied().filter(|name| is_identifier(name)).collect(),
                "printf" => tokens[at + 1..].windows(2).filter(|pair| pair[0] == "-v").map(|pair| pair[1]).collect(),
                _ => Vec::new(),
            };
            for name in unknown {
                if !self.assign(name, None, false, budget) {
                    return false;
                }
            }
        }
        true
    }
}

/// 낱말 안의 변수 자리(`$NAME`, `${NAME}`, `${NAME<연산자>값}`)
struct VarRef<'t> {
    start: usize,
    end: usize,
    /// 이름(`${!X}`·`${#X}`처럼 이름 앞에 연산자가 오면 빈 이름)
    name: &'t str,
    /// `${NAME<연산자>값}`의 연산자 뒤 글(`:-` `-` `:=` `=` `:+` `+` `:?` `?` `#` `%` `/` `^` `,` `@` `!`를 지운 것). 연산자가 없으면 `None`
    operand: Option<&'t str>,
}

/// `${` 뒤에서 짝이 맞는 `}`의 자리(안에 든 `${…}`·`{…}`를 센다). 닫히지 않으면 `None`
fn brace_close(inner: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (at, c) in inner.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => return Some(at),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// 낱말 안의 변수 자리들. 닫히지 않은 `${`는 낱말 끝까지다
fn var_refs(text: &str) -> impl Iterator<Item = VarRef<'_>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        while let Some(offset) = text[at..].find('$') {
            let start = at + offset;
            let after = &text[start + 1..];
            if let Some(inner_all) = after.strip_prefix('{') {
                let close = brace_close(inner_all);
                let inner = &inner_all[..close.unwrap_or(inner_all.len())];
                let end = start + 2 + close.map_or(inner_all.len(), |close| close + 1);
                let name_end = inner.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(inner.len());
                let rest = &inner[name_end..];
                at = end;
                return Some(VarRef { start, end, name: &inner[..name_end], operand: (!rest.is_empty()).then(|| rest.trim_start_matches([':', '-', '=', '+', '?', '#', '%', '/', '^', ',', '@', '!'])) });
            }
            let name_end = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len());
            if name_end > 0 {
                at = start + 1 + name_end;
                return Some(VarRef { start, end: at, name: &after[..name_end], operand: None });
            }
            at = start + 1;
        }
        None
    })
}

/// `text` 안의 `name` 자리를 모두 `with`로 바꾼 꼴
fn replace_var(text: &str, name: &str, with: &str) -> String {
    let mut out = String::with_capacity(text.len() + with.len());
    let mut at = 0;
    for var in var_refs(text).filter(|var| var.name == name) {
        out.push_str(&text[at..var.start]);
        out.push_str(with);
        at = var.end;
    }
    out.push_str(&text[at..]);
    out
}

/// 낱말을 `=`·`:`에서 자른 조각(`PATH=~/a:~/b`의 `~`도 bash가 펼친다). `${…}` 안에서는 자르지 않고, 닫히지 않은 `${` 뒤로는 자르지 않는다
fn split_pieces(word: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut depth = 0usize;
    let mut from = 0;
    let mut previous = '\0';
    for (at, c) in word.char_indices() {
        match c {
            '{' if previous == '$' || depth > 0 => depth += 1,
            '}' if depth > 0 => depth -= 1,
            '=' | ':' if depth == 0 => {
                pieces.push(&word[from..at]);
                from = at + 1;
            }
            _ => {}
        }
        previous = c;
    }
    pieces.push(&word[from..]);
    pieces.retain(|piece| !piece.is_empty());
    pieces
}

/// 셸 명령의 낱말을 본다. 명령을 단순 명령 조각으로 나누고(bash: `;` `|` `&` `(` `)` 줄바꿈, zsh: 낱말 안의 `( ) | < >`는 글로브라 `;` `&` 줄바꿈만),
/// 조각의 낱말(빈칸, bash는 `<` `>`도)과 그 낱말을 `=`·`:`에서 자른 조각(추가 후보) 모두에서
/// - 토큰 파일이나 홈 아래의 그 윗폴더(`~/.cache`, `~/.cache/jangseung` 등)로 풀리면 걸린다
/// - 홈이나 그 위(`~`, `/`)로 풀리면 조각에 찾는·묶는 프로그램이 있을 때만 걸린다(`cd ~`·`ls ~`는 지난다)
/// - 글로브(`*` `?` `[` `{`, 변수, zsh의 묶음)는 펼친 꼴이 토큰 파일과 맞으면 걸리고, 윗폴더와 맞으면 찾는 프로그램이 있을 때만 걸린다
///
/// 상대 낱말은 작업 폴더와, 앞서 나온 `cd`·`pushd`의 대상 **모두**에 붙여 본다(어느 `cd`가 실제로 돌았는지 모르므로 넓게).
/// 후보는 만들기 전에 일의 양에서 치르고, 상한(`MAX_BASES`·`MAX_VALUES`)을 넘으면 만들지 않고 걸린 것으로 본다
fn command_reaches(plain: &str, cwd: Option<&str>, targets: &LocalTokenTargets, view: &TargetView, zsh: bool) -> bool {
    let bases: Vec<String> = cwd.map(str::to_owned).into_iter().collect();
    let mut shell = Shell { home: targets.home.as_deref(), base_set: bases.iter().cloned().collect(), bases, vars: std::collections::HashMap::new(), assignments: 0, zsh, unknown_base: false };
    // 같은 낱말을 같은 셸 상태에서 두 번 보지 않는다(긴 heredoc의 같은 낱말)
    let mut seen: std::collections::HashSet<(&str, bool)> = std::collections::HashSet::new();
    let segment_split = |c: char| if zsh { matches!(c, ';' | '&' | '\n' | '\r') } else { matches!(c, ';' | '|' | '&' | '(' | ')' | '\n' | '\r') };
    let word_split = |c: char| c.is_whitespace() || (!zsh && matches!(c, '<' | '>'));
    for segment in plain.split(segment_split) {
        if !view.budget.spend(cost(segment)) {
            return true;
        }
        // 변수 대입. 값은 뒤의 낱말에서 `$NAME`을 풀 때 쓴다
        let tokens: Vec<&str> = segment.split_whitespace().collect();
        let assigned = shell.assignments;
        if !shell.read_assignments(&tokens, view.budget) {
            return true;
        }
        if shell.assignments != assigned {
            seen.clear();
        }
        let words: Vec<&str> = segment.split(word_split).filter(|word| !word.is_empty()).collect();
        // 자르지 않은 낱말과 자른 조각을 모두 본다(센 쪽을 쓴다)
        let mut all: Vec<&str> = words.clone();
        for word in &words {
            if word.contains(['=', ':']) {
                all.extend(split_pieces(word).into_iter().filter(|piece| piece.len() < word.len()));
            }
        }
        let recursive = all.iter().any(|word| is_recursive_program(word));
        if recursive {
            // 경로를 주지 않은 찾기는 작업 폴더를 읽는다
            if shell.bases.is_empty() || shell.bases.iter().any(|base| view.classify(base).is_some()) {
                return true;
            }
        }
        for word in &all {
            if !seen.insert((word, recursive)) {
                continue;
            }
            if word_reaches(word, &shell, recursive, view) || view.budget.exhausted() {
                return true;
            }
        }
        for (at, word) in words.iter().enumerate() {
            if !matches!(fold_name(word).as_str(), "cd" | "pushd") {
                continue;
            }
            let target = words[at + 1..].iter().find(|next| !next.starts_with('-') || **next == "-");
            let moved = target.is_some_and(|target| *target != "-");
            let next: Vec<(String, bool)> = match target {
                // `cd`만 쓰면 `$HOME`으로 간다(명령 안에서 바꾼 `HOME`도)
                None => match resolve_word("~", &shell, view) {
                    Some(next) => next,
                    None => return true,
                },
                Some(&"-") => Vec::new(),
                Some(target) => match resolve_word(target, &shell, view) {
                    Some(next) => next,
                    None => return true,
                },
            };
            // 작업 폴더 후보에 넣지 못하는 후보(글로브, 넓힌 후보: 근거와 상관없이)가 하나라도 있거나 후보가 없으면(변수만) 그 뒤 작업 폴더를 모른다
            if moved && (next.is_empty() || next.iter().any(|(base, widened)| *widened || is_glob(base, zsh))) && !shell.unknown_base {
                shell.unknown_base = true;
                seen.clear();
            }
            for (base, widened) in next {
                if !view.budget.spend(cost(&base) + 64) {
                    return true;
                }
                if widened && !view.tail_evidence(&base, zsh) {
                    continue;
                }
                if is_glob(&base, zsh) {
                    // 펼친 꼴을 따라가지는 못한다. 토큰이나 홈 아래 윗폴더와 맞으면 걸린 것으로 본다
                    if matches!(view.glob_reach(&base, zsh), Some(Reach::File | Reach::Low)) {
                        return true;
                    }
                } else if shell.base_set.insert(base.clone()) {
                    shell.bases.push(base);
                    if shell.bases.len() > MAX_BASES {
                        return true;
                    }
                    seen.clear();
                }
            }
        }
    }
    false
}

/// 낱말의 앞머리
enum Lead<'w> {
    /// 앞머리를 펼치지 않는 낱말(`~`·`~/…`은 `absolute`가 펼친다)
    Plain,
    /// `~+`: 작업 폴더
    Pwd(&'w str),
    /// `~이름`: 그 계정의 홈(자기 계정이면 홈), zsh의 이름 붙은 폴더
    Named(&'w str),
    /// `$NAME`·`${NAME…}`: 이름, `${NAME<연산자>값}`의 값, 나머지
    Var(&'w str, Option<&'w str>, &'w str),
}

fn leading(word: &str) -> Lead<'_> {
    if let Some(rest) = word.strip_prefix("~+") {
        if rest.is_empty() || rest.starts_with('/') {
            return Lead::Pwd(rest);
        }
    }
    if let Some(rest) = word.strip_prefix("~-") {
        if rest.is_empty() || rest.starts_with('/') {
            return Lead::Var("OLDPWD", None, rest);
        }
    }
    if let Some(after) = word.strip_prefix('~') {
        let end = after.find('/').unwrap_or(after.len());
        return if end == 0 { Lead::Plain } else { Lead::Named(&after[end..]) };
    }
    match var_refs(word).next() {
        Some(var) if var.start == 0 && (!var.name.is_empty() || var.operand.is_some()) => Lead::Var(var.name, var.operand, &word[var.end..]),
        _ => Lead::Plain,
    }
}

/// 모르는 뿌리 뒤의 나머지: 어느 폴더 아래든(`/**`) 그 꼬리가 오는 꼴
fn anywhere(rest: &str) -> Vec<String> {
    if rest.trim_matches('/').is_empty() {
        return Vec::new();
    }
    vec![if rest.starts_with('/') { format!("/**{rest}") } else { format!("/**/*{rest}") }]
}

/// 이 명령에서 대입한 변수를 낱말 어디에 있든 값 후보로 바꾼 꼴들. 값으로 바꾼 꼴을 다시 풀어(고정점) 깊이 상한까지 들어가고,
/// 바꾼 자리마다 어느 폴더 아래든 그 꼬리(`/**/꼬리`)도 둔다(조건·함수·하위 셸 안의 대입처럼 읽지 못한 값이 있을 수 있다).
/// `${NAME<연산자>값}`의 값도 후보다. 깊이·개수 상한을 넘거나 일의 양이 모자라면 `None`(걸린 것으로 본다)
fn expand_assigned(word: &str, shell: &Shell, budget: &Budget) -> Option<Vec<(String, bool)>> {
    // 명령 안에서 바꾼 `HOME`은 `~`도 바꾼다
    let start = match word.strip_prefix('~') {
        Some(rest) if shell.vars.contains_key("HOME") && (rest.is_empty() || rest.starts_with('/')) => format!("$HOME{rest}"),
        _ => word.to_owned(),
    };
    if shell.vars.is_empty() || !start.contains('$') {
        return Some(vec![(start, false)]);
    }
    let mut done: Vec<(String, bool)> = Vec::new();
    let mut todo: Vec<(String, usize)> = vec![(start, 0)];
    while let Some((form, depth)) = todo.pop() {
        let Some(var) = var_refs(&form).find(|var| shell.vars.contains_key(var.name)) else {
            done.push((form, false));
            continue;
        };
        if depth >= MAX_VAR_DEPTH {
            return None;
        }
        let values = &shell.vars[var.name];
        if !budget.spend((values.len() as u64 + 2) * (cost(&form) + 64)) {
            return None;
        }
        let (prefix, suffix) = (&form[..var.start], &form[var.end..]);
        for value in values {
            todo.push((format!("{prefix}{value}{suffix}"), depth + 1));
        }
        if let Some(operand) = var.operand.filter(|operand| !operand.is_empty()) {
            todo.push((format!("{prefix}{operand}{suffix}"), depth + 1));
        }
        done.extend(anywhere(suffix).into_iter().map(|wide| (wide, true)));
        if SPECIAL_VARS.contains(&var.name) {
            // 셸이 아는 원래 뜻(`$HOME`은 홈)도 후보다. 이 꼴은 더 풀지 않는다
            done.push((form.clone(), false));
        }
        if done.len() + todo.len() > MAX_VALUES {
            return None;
        }
    }
    Some(done)
}

/// 낱말이 가리킬 수 있는 절대 경로들(글로브일 수 있다). `None`은 상한을 넘었거나 끝까지 풀지 못한 것(걸린 것으로 본다)
/// - 이 명령에서 대입한 변수는 먼저 값 후보로 바꾼다(`expand_assigned`)
/// - 절대·`~`·`$HOME` 낱말은 하나, 상대 낱말은 작업 폴더 후보마다 하나. `~+`·`$PWD`·`$OLDPWD`·`~-`도 후보마다
/// - `~이름`은 홈 아래와, 어느 폴더 아래든 그 꼬리(`/**/꼬리`)
/// - `$XDG_CACHE_HOME`은 `~/.cache`로, 물려받은 변수로 시작하면 어느 폴더 아래든 그 꼬리. 변수만 있는 낱말은 보지 않는다(`cd $PWD`·`grep -r x $SRC_DIR`)
/// - `${NAME<연산자>값}`은 그 값과 나머지를 이은 꼴도 본다(`${X:-~/.cache}/…`)
///
/// 후보 수(펼친 꼴 수 × 작업 폴더 후보 수)가 상한을 넘으면 만들지 않는다. 후보의 둘째 값은 모르는 앞머리를 `/**`로 넓힌 후보인가다
/// (넓힌 후보는 꼬리에 토큰을 가리키는 근거가 있을 때만 쓴다, `TargetView::tail_evidence`)
fn resolve_word(word: &str, shell: &Shell, view: &TargetView) -> Option<Vec<(String, bool)>> {
    let forms = expand_assigned(word, shell, view.budget)?;
    if forms.len().saturating_mul(shell.bases.len().max(1)) > MAX_BASES {
        return None;
    }
    let mut out = Vec::new();
    for (form, widened) in &forms {
        if !view.budget.spend((shell.bases.len() as u64 + 2) * (cost(form) + 64)) {
            return None;
        }
        if *widened {
            out.push((form.clone(), true));
        } else {
            resolve_form(form, shell, 0, &mut out)?;
        }
    }
    Some(out)
}

/// 대입 변수를 풀어 낸 한 꼴의 후보들. `${…}`의 값 안의 `${…}`를 따라 깊이 상한까지 들어간다
fn resolve_form(word: &str, shell: &Shell, depth: usize, out: &mut Vec<(String, bool)>) -> Option<()> {
    if depth > MAX_VAR_DEPTH {
        return None;
    }
    let home = shell.home;
    // 작업 폴더를 모르면 어느 폴더 아래든 그 낱말(넓힌 후보, 꼬리에 근거가 있을 때만 쓴다)
    let unknown = |rest: &str, out: &mut Vec<(String, bool)>| {
        if shell.unknown_base {
            out.extend(anywhere(&node_path::normalize(&format!("/{rest}"))).into_iter().map(|wide| (wide, true)));
        }
    };
    let on_bases = |rest: &str, out: &mut Vec<(String, bool)>| {
        out.extend(shell.bases.iter().map(|base| (node_path::normalize(&format!("{base}{rest}")), false)));
        unknown(rest, out);
    };
    let wide = |rest: &str| anywhere(rest).into_iter().map(|wide| (wide, true));
    match leading(word) {
        Lead::Plain => match absolute(word, None, home) {
            Some(full) => out.push((full, false)),
            None => {
                out.extend(shell.bases.iter().filter_map(|base| absolute(word, Some(base), home)).map(|full| (full, false)));
                unknown(word, out);
            }
        },
        Lead::Pwd(rest) => on_bases(rest, out),
        Lead::Named(rest) => {
            out.extend(home.map(|home| (node_path::normalize(&format!("{home}{rest}")), false)));
            out.extend(wide(rest));
        }
        Lead::Var(name, operand, rest) => {
            match name {
                "HOME" => out.extend(home.map(|home| (node_path::normalize(&format!("{home}{rest}")), false))),
                "PWD" | "OLDPWD" => on_bases(rest, out),
                "XDG_CACHE_HOME" => out.extend(home.map(|home| (node_path::normalize(&format!("{home}/.cache{rest}")), false))),
                _ => out.extend(wide(rest)),
            }
            if let Some(operand) = operand.filter(|operand| !operand.is_empty()) {
                resolve_form(&format!("{operand}{rest}"), shell, depth + 1, out)?;
            }
        }
    }
    Some(())
}

/// 글로브인가(펼친 뒤의 꼴로 본다). zsh로 읽을 때는 `( ) | < > ^ # ~`도 글로브 글자다
fn is_glob(full: &str, zsh: bool) -> bool {
    full.contains(['*', '?', '[', '{', '$']) || (zsh && full.contains(['(', ')', '|', '<', '>', '^', '#', '~']))
}

/// 글로브인지는 `~`·`$HOME`을 펼친 뒤의 꼴로 정한다(`ls $HOME/.cache`와 `ls ~/.cache`가 같게)
fn word_reaches(word: &str, shell: &Shell, recursive: bool, view: &TargetView) -> bool {
    let Some(candidates) = resolve_word(word, shell, view) else { return true };
    candidates.iter().any(|(full, widened)| {
        if !view.budget.spend(cost(full) + 64) {
            return true;
        }
        if *widened && !view.tail_evidence(full, shell.zsh) {
            return false;
        }
        let glob = is_glob(full, shell.zsh);
        let reach = if glob { view.glob_reach(full, shell.zsh) } else { view.classify(full) };
        match reach {
            Some(Reach::File) => true,
            Some(Reach::Low) => !glob || recursive,
            Some(Reach::High) => recursive,
            None => false,
        }
    })
}

/// 장치·아이노드로 견줄 막을 자리의 종류
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdentityKind {
    /// 토큰 파일 자체
    File,
    /// 관문 폴더 뿌리(그 아래도 막는다)
    Tree,
    /// 막을 자리의 윗폴더와 그 정도
    Ancestor(Reach),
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
    identify: &'a dyn Fn(&str) -> Option<(u64, u64)>,
    budget: &'a Budget,
    lexical: Vec<String>,
    real: std::cell::OnceCell<Vec<String>>,
    /// 아래를 통째로 막는 폴더(접은 꼴)와 그 링크를 푼 꼴
    lexical_trees: Vec<String>,
    real_trees: std::cell::OnceCell<Vec<String>>,
    /// 막을 자리와 그 윗폴더의 (장치, 아이노드)와 닿는 정도. 처음 필요할 때 만든다
    identities: std::cell::OnceCell<Vec<((u64, u64), IdentityKind, String)>>,
    home: Option<String>,
    real_home: std::cell::OnceCell<Vec<String>>,
    names: std::cell::OnceCell<Vec<String>>,
}

impl<'a> TargetView<'a> {
    fn new(targets: &'a LocalTokenTargets, resolve: &'a dyn Fn(&str) -> Option<String>, identify: &'a dyn Fn(&str) -> Option<(u64, u64)>, budget: &'a Budget) -> Self {
        TargetView {
            targets,
            resolve,
            identify,
            budget,
            lexical: targets.files.iter().map(|file| fold_path(file)).collect(),
            real: std::cell::OnceCell::new(),
            lexical_trees: targets.trees.iter().map(|tree| fold_path(tree)).collect(),
            real_trees: std::cell::OnceCell::new(),
            identities: std::cell::OnceCell::new(),
            home: targets.home.as_deref().map(fold_path),
            real_home: std::cell::OnceCell::new(),
            names: std::cell::OnceCell::new(),
        }
    }

    /// 링크 풀기. 일의 양이 모자라면 풀지 않는다(그때는 판정 전체가 걸린 것이 된다)
    fn resolve(&self, path: &str) -> Option<String> {
        if !self.budget.spend(RESOLVE_COST + cost(path)) {
            return None;
        }
        (self.resolve)(path)
    }

    /// 토큰 자리의 실제 경로: 있는 가장 깊은 윗폴더의 링크를 풀고 나머지 조각을 붙인다(토큰 파일이 아직 없어도 폴더 링크를 따른다)
    fn real(&self) -> &[String] {
        self.real.get_or_init(|| self.resolve_all(&self.targets.files))
    }

    /// 관문 폴더 뿌리의 실제 경로(토큰 자리와 같은 규칙)
    fn real_trees(&self) -> &[String] {
        self.real_trees.get_or_init(|| self.resolve_all(&self.targets.trees))
    }

    fn resolve_all(&self, list: &[String]) -> Vec<String> {
        {
            let mut out = Vec::new();
            for file in list {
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
        }
    }

    /// 막을 자리(토큰 파일·관문 폴더 뿌리)와 그 윗폴더의 (장치, 아이노드). 링크를 따라가 읽는다. 없는 자리는 빠진다
    /// 막을 자리와 그 윗폴더의 (장치, 아이노드), 종류, 접은 경로
    fn identities(&self) -> &[((u64, u64), IdentityKind, String)] {
        self.identities.get_or_init(|| {
            let mut out = Vec::new();
            let mut note = |path: &str, kind: IdentityKind| {
                // 값은 치르되 모자라도 읽는다(그때는 판정 전체가 걸린 것이 된다). 자리 수는 막을 자리의 깊이만큼이라 작다
                let _ = self.budget.spend(RESOLVE_COST + cost(path));
                if let Some(id) = (self.identify)(path) {
                    out.push((id, kind, fold_path(&trimmed_path(path))));
                }
            };
            for (list, kind) in [(&self.targets.files, IdentityKind::File), (&self.targets.trees, IdentityKind::Tree)] {
                for target in list.iter() {
                    note(target, kind);
                    let mut at = node_path::dirname(target);
                    loop {
                        note(&at, IdentityKind::Ancestor(self.ancestor_reach(&fold_path(&at))));
                        if at == "/" || at.is_empty() {
                            break;
                        }
                        at = node_path::dirname(&at);
                    }
                }
            }
            out
        })
    }

    /// 있는 경로를 (장치, 아이노드)로 견준 닿는 정도(#1887). 토큰 파일과 같은 파일, 관문 폴더 뿌리와 같은 폴더나 그 아래면 `File`,
    /// 막을 자리의 윗폴더와 같은 폴더면 그 윗폴더의 정도다. 링크를 풀어도 이름이 다른 별칭(macOS의 펌링크 등)을 잡는다
    fn identity_reach(&self, full: &str) -> Option<Reach> {
        // 견줄 자리가 하나도 없으면(막을 자리가 아직 없다) 시스템 호출을 하지 않는다
        let ids = self.identities();
        if ids.is_empty() {
            return None;
        }
        let mut at = trimmed_path(full);
        // 일의 양이 모자라면 견주지 않는다(그때는 판정 전체가 걸린 것이 된다)
        if !self.budget.spend(RESOLVE_COST + cost(&at)) {
            return None;
        }
        let own = (self.identify)(&at)?;
        let mut best = ids
            .iter()
            .filter(|(id, _, _)| *id == own)
            .map(|(_, kind, _)| match kind {
                IdentityKind::File | IdentityKind::Tree => Reach::File,
                IdentityKind::Ancestor(reach) => *reach,
            })
            .max();
        if best == Some(Reach::File) {
            return best;
        }
        // 윗폴더 가운데 관문 폴더 뿌리와 같은 폴더가 있으면 그 아래다
        while at != "/" && !at.is_empty() {
            at = node_path::dirname(&at);
            if !self.budget.spend(RESOLVE_COST + cost(&at)) {
                return best;
            }
            if let Some(id) = (self.identify)(&at) {
                if ids.iter().any(|(tree, kind, _)| *kind == IdentityKind::Tree && *tree == id) {
                    best = Some(Reach::File);
                    break;
                }
            }
        }
        best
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

    /// 토큰 경로의 조각 이름(접은 꼴, 글자 그대로와 링크를 푼 꼴). 홈 아래의 토큰은 홈 아래 조각만(`.cache`·`jangseung`·`launch`·`local-token`)
    fn names(&self) -> &[String] {
        self.names.get_or_init(|| {
            let mut names: Vec<String> = Vec::new();
            for target in self.lexical.iter().chain(self.real().iter()).chain(self.lexical_trees.iter()).chain(self.real_trees().iter()) {
                let below = self.homes().iter().find_map(|home| target.strip_prefix(&format!("{home}/"))).unwrap_or(target);
                for part in segments_of(below) {
                    if !names.iter().any(|name| name == part) {
                        names.push(part.to_owned());
                    }
                }
            }
            names
        })
    }

    /// 모르는 앞머리를 `/**`로 넓힌 후보의 꼬리에 토큰을 가리키는 근거가 있는가: 와일드카드가 아닌 글자를 가진 꼬리 조각 하나가
    /// 토큰 경로의 조각과 글로브로 맞는다. 근거가 없으면(`$X/*`·`$X/*.log`·`$X/**`) 넓힌 후보로는 걸지 않는다(아는 값의 후보는 따로 본다).
    /// 일의 양이 모자라면 근거가 있다고 답한다(그때는 판정 전체가 걸린 것이 된다)
    fn tail_evidence(&self, widened: &str, zsh: bool) -> bool {
        if !self.budget.spend(cost(widened) * 4) {
            return true;
        }
        let tail = widened.strip_prefix("/**").unwrap_or(widened);
        let loose = fold_path(&loosen_glob(tail, zsh));
        segments_of(&loose).iter().filter(|part| has_literal(part)).any(|part| {
            let tokens = glob_tokens(part);
            self.names().iter().any(|name| glob_name_match(&tokens, name, self.budget))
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

    /// 후보가 토큰 파일(`files`)이나 관문 폴더(`trees`)에 닿는 가장 센 정도. 관문 폴더는 그 자신과 그 아래가 모두 `File`이다
    fn reach_in(&self, candidate: &str, targets: &[String], trees: &[String]) -> Option<Reach> {
        let files = targets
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
            .max();
        let trees = trees
            .iter()
            .filter_map(|tree| {
                if candidate == tree || tree == "/" || candidate.starts_with(&format!("{tree}/")) {
                    Some(Reach::File)
                } else if candidate == "/" || tree.starts_with(&format!("{candidate}/")) {
                    Some(self.ancestor_reach(candidate))
                } else {
                    None
                }
            })
            .max();
        files.max(trees)
    }

    /// 경로(글자 그대로, 링크를 푼 꼴, 있으면 장치·아이노드)가 토큰이나 관문 폴더에 닿는 가장 센 정도
    fn classify(&self, full: &str) -> Option<Reach> {
        if !self.budget.spend(cost(full)) {
            return None;
        }
        let lexical = self.reach_in(&fold_path(&trimmed_path(full)), &self.lexical, &self.lexical_trees);
        if lexical == Some(Reach::File) {
            return lexical;
        }
        let identity = self.identity_reach(full);
        if identity == Some(Reach::File) {
            return identity;
        }
        let Some(real) = self.resolve(full) else { return lexical.max(identity) };
        let real = fold_path(&trimmed_path(&real));
        lexical.max(identity).max(self.reach_in(&real, &self.lexical, &self.lexical_trees)).max(self.reach_in(&real, self.real(), self.real_trees()))
    }

    /// 글로브(절대 경로 꼴)를 펼쳤을 때 토큰 파일이나 그 윗폴더와 맞는 가장 센 정도. 글로브가 아닌 앞쪽 조각은 링크를 풀어서도 본다
    fn glob_reach(&self, full: &str, zsh: bool) -> Option<Reach> {
        if !self.budget.spend(cost(full) * 4) {
            return None;
        }
        let loose = trimmed_path(&loosen_glob(full, zsh));
        let folded = fold_path(&loose);
        let parts = segments_of(&folded);
        let compiled: Vec<GlobSeg> = parts.iter().map(|part| GlobSeg::compile(part)).collect();
        let mut best = self.glob_in(&compiled, &self.lexical).max(self.glob_tree(&compiled, &self.lexical_trees));
        if best == Some(Reach::File) {
            return best;
        }
        let raw_parts = segments_of(&loose);
        let fixed = raw_parts.iter().take_while(|part| !part.contains(['*', '?', '['])).count();
        if raw_parts.len() == parts.len() && fixed > 0 && fixed < raw_parts.len() {
            if let Some(real) = self.resolve(&format!("/{}", raw_parts[..fixed].join("/"))) {
                let real = fold_path(&trimmed_path(&real));
                let mut real_compiled: Vec<GlobSeg> = segments_of(&real).iter().map(|part| GlobSeg::compile(part)).collect();
                real_compiled.extend(parts[fixed..].iter().map(|part| GlobSeg::compile(part)));
                best = best
                    .max(self.glob_in(&real_compiled, &self.lexical))
                    .max(self.glob_in(&real_compiled, self.real()))
                    .max(self.glob_tree(&real_compiled, &self.lexical_trees))
                    .max(self.glob_tree(&real_compiled, self.real_trees()));
            }
            // 앞쪽 조각이 링크를 풀어도 이름이 다른 별칭(macOS의 /System/Volumes/Data/…)이면 이름으로는 맞지 않는다(#1887).
            // 그 폴더가 막을 자리나 그 윗폴더와 (장치, 아이노드)가 같으면 그 자리의 이름으로 바꿔 무늬를 다시 맞춘다
            if best != Some(Reach::File) {
                best = best.max(self.glob_alias_reach(&format!("/{}", raw_parts[..fixed].join("/")), &parts[fixed..]));
            }
        }
        best
    }

    /// 글로브의 고정 앞쪽 `prefix`와 (장치, 아이노드)가 같은 막을 자리·윗폴더마다, 앞쪽을 그 이름으로 바꾼 무늬(`rest`를 잇는다)의 닿는 정도
    fn glob_alias_reach(&self, prefix: &str, rest: &[&str]) -> Option<Reach> {
        let ids = self.identities();
        if ids.is_empty() || !self.budget.spend(RESOLVE_COST + cost(prefix)) {
            return None;
        }
        let own = (self.identify)(prefix)?;
        ids.iter()
            .filter(|(id, _, _)| *id == own)
            .filter_map(|(_, _, same)| {
                let mut pattern: Vec<GlobSeg> = segments_of(same).iter().map(|part| GlobSeg::compile(part)).collect();
                pattern.extend(rest.iter().map(|part| GlobSeg::compile(part)));
                self.glob_in(&pattern, &self.lexical).max(self.glob_tree(&pattern, &self.lexical_trees))
            })
            .max()
    }

    /// 글로브가 관문 폴더 뿌리나 그 아래 어딘가와 맞을 수 있으면 `File`, 뿌리의 윗폴더와만 맞으면 그 정도.
    /// 무늬가 뿌리 아래의 경로와 맞는 것은 무늬의 앞 몇 조각이 뿌리와 꼭 맞는 것과 같다(`**`가 경계를 넘는 꼴도 그 `**`까지 잘라 맞는다).
    /// 뿌리 아래 파일의 이름은 모르므로 나머지 조각은 무엇에든 맞는다고 본다(넓게 맞추는 쪽)
    fn glob_tree(&self, pattern: &[GlobSeg], trees: &[String]) -> Option<Reach> {
        trees
            .iter()
            .filter_map(|tree| {
                let parts = segments_of(tree);
                if (0..=pattern.len()).any(|k| glob_segments_match(&pattern[..k], &parts, self.budget)) {
                    return Some(Reach::File);
                }
                (0..parts.len()).filter(|&depth| glob_segments_match(pattern, &parts[..depth], self.budget)).map(|depth| self.ancestor_reach(&format!("/{}", parts[..depth].join("/")))).max()
            })
            .max()
    }

    fn glob_in(&self, pattern: &[GlobSeg], targets: &[String]) -> Option<Reach> {
        targets
            .iter()
            .filter_map(|target| {
                let parts = segments_of(target);
                if glob_segments_match(pattern, &parts, self.budget) {
                    return Some(Reach::File);
                }
                (0..parts.len()).filter(|&depth| glob_segments_match(pattern, &parts[..depth], self.budget)).map(|depth| self.ancestor_reach(&format!("/{}", parts[..depth].join("/")))).max()
            })
            .max()
    }
}

/// 글로브 조각에 와일드카드(`*` `?` `[…]`)가 아닌 글자가 있는가
fn has_literal(part: &str) -> bool {
    let mut in_class = false;
    part.chars().any(|c| match c {
        '[' if !in_class => {
            in_class = true;
            false
        }
        ']' if in_class => {
            in_class = false;
            false
        }
        _ => !in_class && !matches!(c, '*' | '?'),
    })
}

/// 셸이 펼치는 것을 넓은 글로브로 바꾼다: 중괄호 묶음(`{a,b}`)과 변수(`$X`·`${X}`)는 `*`로(어느 값이든 맞는 쪽).
/// zsh로 읽을 때는 묶음(`(a|b)`·`(#i)`·한정자 `(.)`)·숫자 범위(`<1-9>`)와 확장 글로브 글자(`|` `^` `#` `~`)도 `*`로. 짝 글자는 미리 셈해 두어 길이에 비례한다
fn loosen_glob(word: &str, zsh: bool) -> String {
    let chars: Vec<char> = word.chars().collect();
    let count = chars.len();
    // 자리마다 그 자리나 뒤에서 처음 나오는 닫는 글자의 자리(없으면 `count`)
    let next = |close: char| -> Vec<usize> {
        let mut at = vec![count; count + 1];
        for index in (0..count).rev() {
            at[index] = if chars[index] == close { index } else { at[index + 1] };
        }
        at
    };
    let brace = next('}');
    let (paren, angle) = if zsh { (next(')'), next('>')) } else { (Vec::new(), Vec::new()) };
    let mut out = String::with_capacity(word.len());
    let mut index = 0;
    while index < count {
        let c = chars[index];
        match c {
            '{' if brace[index + 1] < count => {
                out.push('*');
                index = brace[index + 1] + 1;
            }
            '$' => {
                index += 1;
                if index < count && chars[index] == '{' {
                    index = if brace[index] < count { brace[index] + 1 } else { count };
                } else {
                    while index < count && (chars[index].is_alphanumeric() || chars[index] == '_') {
                        index += 1;
                    }
                }
                out.push('*');
            }
            '(' if zsh && paren[index + 1] < count => {
                // bash 확장 글로브(`@(…)` `!(…)` `+(…)` `?(…)` `*(…)`)의 앞 글자도 묶음에 넣는다
                if out.ends_with(['@', '!', '+', '?', '*']) {
                    out.pop();
                }
                out.push('*');
                index = paren[index + 1] + 1;
            }
            '<' if zsh && angle[index + 1] < count => {
                out.push('*');
                index = angle[index + 1] + 1;
            }
            '(' | ')' | '|' | '<' | '>' | '^' | '#' if zsh => {
                out.push('*');
                index += 1;
            }
            // zsh 확장 글로브의 빼기(`a~b`). 낱말 머리의 `~`는 홈이라 그대로 둔다
            '~' if zsh && index > 0 => {
                out.push('*');
                index += 1;
            }
            _ => {
                out.push(c);
                index += 1;
            }
        }
    }
    out
}

/// 미리 나눈 글로브 조각
enum GlobSeg {
    /// `**`: 조각 여럿(없음 포함)
    Any,
    Name(Vec<GlobToken>),
}

impl GlobSeg {
    fn compile(part: &str) -> GlobSeg {
        // zsh의 `***`(링크를 따라가는 `**`)도 조각 여럿
        if part.len() >= 2 && part.chars().all(|c| c == '*') {
            GlobSeg::Any
        } else {
            GlobSeg::Name(glob_tokens(part))
        }
    }
}

/// 조각 목록 맞추기(고전 와일드카드 맞추기: 마지막 `**` 자리로 되돌아가기). 되돌아가기의 최악 비용(두 길이의 곱)을 먼저 쓴다.
/// 일의 양이 모자라면 맞은 것으로 답해 멈춘다(그때는 판정 전체가 걸린 것이 된다)
fn glob_segments_match(pattern: &[GlobSeg], path: &[&str], budget: &Budget) -> bool {
    if !budget.spend((pattern.len() as u64 + 1) * (path.len() as u64 + 1)) {
        return true;
    }
    let (mut p, mut s) = (0usize, 0usize);
    let mut back: Option<(usize, usize)> = None;
    while s < path.len() {
        match pattern.get(p) {
            Some(GlobSeg::Any) => {
                back = Some((p, s));
                p += 1;
            }
            Some(GlobSeg::Name(tokens)) if glob_name_match(tokens, path[s], budget) => {
                p += 1;
                s += 1;
            }
            _ => match back {
                Some((star, from)) => {
                    p = star + 1;
                    s = from + 1;
                    back = Some((star, from + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|part| matches!(part, GlobSeg::Any))
}

enum GlobToken {
    Star,
    Any,
    Class(bool, Vec<(char, char)>),
    Lit(char),
}

fn glob_tokens(pattern: &str) -> Vec<GlobToken> {
    let chars: Vec<char> = pattern.chars().collect();
    // 자리마다 그 자리나 뒤에서 처음 나오는 `]`(없으면 길이): `[`마다 끝까지 찾지 않게
    let mut close = vec![chars.len(); chars.len() + 1];
    for index in (0..chars.len()).rev() {
        close[index] = if chars[index] == ']' { index } else { close[index + 1] };
    }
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
                let mut start = at + 1;
                let negate = matches!(chars.get(start), Some('!' | '^'));
                if negate {
                    start += 1;
                }
                // 첫 글자가 `]`이면 글자 그대로
                let from = if chars.get(start) == Some(&']') { start + 1 } else { start };
                let end = close[from.min(chars.len())];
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

/// 조각 하나 맞추기. `*`는 점으로 시작하는 이름에도 맞는다(셸의 `dotglob`을 켠 쪽: 넓게). 문자 묶음 하나는 길이만큼 쓴다
fn glob_name_match(tokens: &[GlobToken], name: &str, budget: &Budget) -> bool {
    let name: Vec<char> = name.chars().collect();
    let class_cost: u64 = tokens.iter().map(|token| if let GlobToken::Class(_, ranges) = token { ranges.len() as u64 } else { 1 }).sum();
    if !budget.spend((class_cost + 1) * (name.len() as u64 + 1)) {
        return true;
    }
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

/// 줄 잇기(`\`+줄바꿈, `\`+CR+줄바꿈)를 지운다. bash처럼 앞뒤 낱말이 이어진다
fn join_continued_lines(text: &str) -> String {
    text.replace("\\\r\n", "").replace("\\\n", "")
}

/// 줄 잇기를 먼저 잇고, 셸이 이름의 일부로 읽지 않는 따옴표·역슬래시·백틱을 지운다(넓게 맞추는 쪽)
fn shell_plain(text: &str) -> String {
    join_continued_lines(text).chars().filter(|c| !matches!(c, '\'' | '"' | '\\' | '`')).collect()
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

/// `조각/../`를 지운 꼴(`..`이 아닌 조각만). 지우면 바늘이 사라질 수 있으므로 원래 꼴과 **함께** 본다.
/// 빈칸으로 나뉜 덩어리마다 쌓아 두기로 한 번에 지운다(길이에 비례)
fn drop_parents(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    for c in text.chars() {
        if c.is_whitespace() {
            out.push_str(&drop_parents_in(&run));
            run.clear();
            out.push(c);
        } else {
            run.push(c);
        }
    }
    out.push_str(&drop_parents_in(&run));
    out
}

fn drop_parents_in(run: &str) -> String {
    let parts: Vec<&str> = run.split('/').collect();
    let last = parts.len() - 1;
    let mut kept: Vec<&str> = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        // `조각/../`만 지운다(뒤에 `/`가 있는 `..`)
        if *part == ".." && index < last && kept.last().is_some_and(|top| !top.is_empty() && *top != ".." && *top != ".") {
            kept.pop();
            continue;
        }
        kept.push(part);
    }
    kept.join("/")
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
fn mentions(text: &str, targets: &LocalTokenTargets, shell: bool, budget: &Budget) -> bool {
    // 꼴 둘 × (접기·모으기·되돌아오기 지우기·바늘 찾기)
    if !budget.spend(cost(text) * 16) {
        return true;
    }
    let plains = if shell { vec![shell_plain(text), shell_squeezed(text)] } else { vec![text.to_owned()] };
    plains.iter().any(|plain| {
        // 접기(호환 분해·보이지 않는 글자 지우기)를 먼저 해서 전각 `／`·`．`도 구분자와 점으로 모은다
        let folded = collapse(&fold_name(plain));
        let forms = [folded.clone(), collapse(&drop_parents(&folded))];
        forms.iter().any(|form| targets.all_names().chain(targets.all_dirs()).any(|needle| contains_bounded(form, needle)))
    })
}

#[cfg(test)]
#[path = "local_token_guard_tests.rs"]
mod tests;
