//! 파일 시스템을 쓰지 않는 단위 시험. 링크는 가짜 해석기(`links`)로 흉내 낸다. 진짜 관문 경로를 거치는 사례표 시험은
//! `crates/jangseung-server/tests/engine_terminal_local_token.rs`와 `apps/studio/lib/server/terminal-gateway-local-token.test.ts`다.
use super::*;
use crate::js_json;

const HOME: &str = "/u/me";

fn input(tool: &str, tool_input: &str, cwd: Option<&str>) -> JsValue {
    let cwd = cwd.map(|cwd| format!(r#","cwd":{}"#, crate::js::json_quote(cwd))).unwrap_or_default();
    js_json::parse(&format!(r#"{{"tool_name":"{tool}","tool_input":{tool_input}{cwd}}}"#)).unwrap()
}

fn no_links(_: &str) -> Option<String> {
    None
}

fn hit(value: &JsValue, targets: &LocalTokenTargets) -> bool {
    reaches_local_token_with(value, targets, &no_links)
}

#[test]
fn 두_기본_자리와_설정한_자리를_모두_막는다() {
    let targets = local_token_targets(Some("/u/me/"), Some("  /etc/x/tok  "));
    assert_eq!(targets.files(), ["/u/me/.cache/jangseung/launch/local-token", "/u/me/.cache/b-studio/launch/local-token", "/etc/x/tok"]);
    // 홈을 모르면 기본 자리는 없고 이름 바늘만 남는다
    assert!(local_token_targets(None, None).files().is_empty());
    assert!(local_token_targets(Some("relative/home"), None).files().is_empty());
    let none = local_token_targets(None, None);
    assert!(hit(&input("Bash", r#"{"command":"cat /anywhere/local-token"}"#, Some("/w")), &none));
}

#[test]
fn 모르는_입력은_걸린_것이다() {
    let targets = local_token_targets(Some(HOME), None);
    for text in ["null", "[1]", "\"x\"", "3"] {
        assert!(hit(&js_json::parse(text).unwrap(), &targets), "{text}");
    }
    // 상대 경로인데 기준 폴더가 없거나 상대 폴더다
    assert!(hit(&input("Read", r#"{"file_path":"a.txt"}"#, None), &targets));
    assert!(hit(&input("Read", r#"{"file_path":"a.txt"}"#, Some("w")), &targets));
    // NUL이 든 경로
    assert!(hit(&input("Read", r#"{"file_path":"/w/a\u0000b"}"#, Some("/w")), &targets));
    // 너무 깊은 도구 입력
    let deep = format!("{}{}", "[".repeat(MAX_DEPTH + 2), "]".repeat(MAX_DEPTH + 2));
    assert!(hit(&input("X", &deep, Some("/w")), &targets));
    // 도구 입력이 없거나 경로·명령 칸이 없으면 걸리지 않는다
    assert!(!hit(&js_json::parse(r#"{"tool_name":"TodoWrite"}"#).unwrap(), &targets));
    assert!(!hit(&input("TodoWrite", r#"{"todos":[{"content":"local-token 읽기"}]}"#, Some("/w")), &targets));
}

#[test]
fn 이름은_낱말_경계로만_걸린다() {
    let targets = local_token_targets(Some(HOME), None);
    for (command, expect) in [
        ("cat x/local-token", true),
        ("cat local-token*", true),
        ("cat local-token.ts", false),
        ("cat my-local-token", false),
        ("cat local-tokens", false),
        ("cat local_token", false),
        ("ls ~/.cache/jangseung/launch", true),
        ("ls ~/.cache/jangseung/launcher", false),
        ("ls ~/.cache/xjangseung/launch", false),
        ("echo $JANGSEUNG_LOCAL_TOKEN_FILE", false),
    ] {
        assert_eq!(hit(&input("Bash", &format!(r#"{{"command":{}}}"#, crate::js::json_quote(command)), Some("/w")), &targets), expect, "{command}");
    }
}

#[test]
fn 되돌아오는_조각을_접어도_원래_꼴을_함께_본다() {
    assert_eq!(drop_parents("a/x/../b"), "a/b");
    assert_eq!(drop_parents("cat ~/.cache/jangseung/x/../launch/*"), "cat ~/.cache/jangseung/launch/*");
    assert_eq!(drop_parents("../../a"), "../../a");
    assert_eq!(collapse("a//b/./c///d"), "a/b/c/d");
    // 지우면 바늘이 사라지는 꼴도 원래 꼴에서 걸린다
    let targets = local_token_targets(Some(HOME), None);
    assert!(hit(&input("Bash", r#"{"command":"cat /x/local-token/../y"}"#, Some("/w")), &targets));
}

#[test]
fn 링크는_토큰과_폴더만_명령_낱말에서_걸고_홈과_그_위는_걸지_않는다() {
    let targets = local_token_targets(Some(HOME), Some("/u/me/tok"));
    let links = |path: &str| -> Option<String> {
        match path {
            "/w/l" => Some("/u/me/.cache/jangseung/launch".to_owned()),
            "/w/t" => Some("/u/me/tok".to_owned()),
            "/u/me" | "/w/h" => Some("/u/me".to_owned()),
            _ => None,
        }
    };
    let check = |command: &str| reaches_local_token_with(&input("Bash", &format!(r#"{{"command":{}}}"#, crate::js::json_quote(command)), Some("/w")), &targets, &links);
    assert!(check("grep -r . l"));
    assert!(check("cat t"));
    // 설정한 토큰이 홈 바로 아래에 있어도 홈 자체(`cd ~`, 홈을 가리키는 링크)는 낱말로 걸지 않는다
    assert!(!check("cd ~"));
    assert!(!check("ls h"));
    assert!(!check("ls /"));
    // 경로 칸은 윗폴더도 건다(찾기 도구가 그 아래를 읽는다)
    let grep = |path: &str| reaches_local_token_with(&input("Grep", &format!(r#"{{"pattern":".","path":{}}}"#, crate::js::json_quote(path)), Some("/w")), &targets, &links);
    assert!(grep("/"));
    assert!(grep("~"));
    assert!(grep("/w/h"));
    assert!(!grep("/w"));
}

#[test]
fn 쓰는_글의_본문과_글을_찾는_무늬는_보지_않고_파일_무늬는_본다() {
    let targets = local_token_targets(Some(HOME), None);
    assert!(!hit(&input("Write", r#"{"file_path":"/w/doc.md","content":"~/.cache/jangseung/launch/local-token"}"#, Some("/w")), &targets));
    assert!(!hit(&input("Edit", r#"{"file_path":"/w/doc.md","old_string":"local-token","new_string":"jangseung/launch"}"#, Some("/w")), &targets));
    // 글을 찾는 무늬(Grep의 pattern)는 보지 않는다
    assert!(!hit(&input("Grep", r#"{"pattern":"jangseung/launch/local-token"}"#, Some("/w")), &targets));
    // 파일 무늬(Grep의 glob, Glob의 pattern)는 이름 바늘과 펼친 꼴로 본다
    assert!(hit(&input("Grep", r#"{"pattern":"x","glob":"**/local-token"}"#, Some("/w")), &targets));
    assert!(hit(&input("Glob", r#"{"pattern":"/u/me/.cache/*/l*/*"}"#, Some("/w")), &targets));
    assert!(!hit(&input("Glob", r#"{"pattern":"/u/me/.cache/*"}"#, Some("/w")), &targets));
    assert!(!hit(&input("Glob", r#"{"pattern":"src/**/*.ts","path":"/w"}"#, Some("/w")), &targets));
}

#[test]
fn 글로브_맞추기() {
    assert!(glob_name_match("l?c[a-c]l-*", "local-token"));
    assert!(glob_name_match("*", ".cache"));
    assert!(glob_name_match("[!x]ocal-token", "local-token"));
    assert!(!glob_name_match("[!l]ocal-token", "local-token"));
    assert!(glob_name_match("a[", "a["));
    assert!(!glob_name_match("local-t?ken", "local-tken"));
    assert!(glob_segments_match(&["u", "**", "local-token"], &["u", "me", ".cache", "jangseung", "launch", "local-token"]));
    assert!(glob_segments_match(&["**"], &[]));
    assert!(!glob_segments_match(&["u", "*"], &["u", "me", "x"]));
    assert_eq!(loosen_glob("~/$X/{a,b}/${Y}z"), "~/*/*/*z");
}

#[test]
fn 펼치기와_줄_잇기를_지운_꼴로도_이름을_찾는다() {
    assert_eq!(shell_squeezed("local-$'t'oken"), "local-token");
    assert_eq!(shell_squeezed("local-\\\ntoken"), "local-token");
    assert_eq!(shell_squeezed("local-${E}token $HOME/x"), "local-token /x");
}
