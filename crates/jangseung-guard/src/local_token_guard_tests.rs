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

fn name(pattern: &str, name: &str) -> bool {
    glob_name_match(&glob_tokens(pattern), name, &Budget::new(WORK_BUDGET))
}

fn segs(pattern: &[&str], path: &[&str]) -> bool {
    let compiled: Vec<GlobSeg> = pattern.iter().map(|part| GlobSeg::compile(part)).collect();
    glob_segments_match(&compiled, path, &Budget::new(WORK_BUDGET))
}

#[test]
fn 글로브_맞추기() {
    assert!(name("l?c[a-c]l-*", "local-token"));
    assert!(name("*", ".cache"));
    assert!(name("[!x]ocal-token", "local-token"));
    assert!(!name("[!l]ocal-token", "local-token"));
    assert!(name("a[", "a["));
    assert!(name("[]x]", "]"));
    assert!(!name("local-t?ken", "local-tken"));
    assert!(segs(&["u", "**", "local-token"], &["u", "me", ".cache", "jangseung", "launch", "local-token"]));
    assert!(segs(&["**"], &[]));
    assert!(!segs(&["u", "*"], &["u", "me", "x"]));
    assert_eq!(loosen_glob("~/$X/{a,b}/${Y}z", false), "~/*/*/*z");
    assert_eq!(loosen_glob("~/.c(a)che/(x|y)/<1-9>a|b^c#d", true), "~/.c*che/*/*a*b*c*d");
    assert_eq!(loosen_glob("a(b|c)", false), "a(b|c)");
    // 짝이 없는 여는 글자는 글자 그대로(bash) / `*`(zsh)
    assert_eq!(loosen_glob("a{b", false), "a{b");
    assert_eq!(loosen_glob("a(b", true), "a*b");
}

#[test]
fn zsh로_읽은_꼴은_낱말_안의_묶음만_남긴다() {
    assert_eq!(zsh_view("cat ~/.c(a)che/(x|y) | tr / ."), "cat ~/.c(a)che/(x|y) \n tr / .");
    assert_eq!(zsh_view("(cd src && ls)|wc"), "\ncd src && ls\n\nwc");
    assert_eq!(zsh_view("echo $(date)"), "echo $(date)");
}

#[test]
fn 낱말의_앞머리() {
    assert!(matches!(leading("~+/x"), Lead::Pwd("/x")));
    assert!(matches!(leading("~-"), Lead::Var("OLDPWD", None, "")));
    assert!(matches!(leading("~me/.cache"), Lead::Named("/.cache")));
    assert!(matches!(leading("~/x"), Lead::Plain));
    assert!(matches!(leading("${C:-x}/a"), Lead::Var("C", Some("x"), "/a")));
    assert!(matches!(leading("${C:-${D}/y}/a"), Lead::Var("C", Some("${D}/y"), "/a")));
    assert!(matches!(leading("${C}/a"), Lead::Var("C", None, "/a")));
    assert!(matches!(leading("${!C}"), Lead::Var("", Some("C"), "")));
    // 닫히지 않은 `${`는 낱말 끝까지다
    assert!(matches!(leading("${C:-~/x"), Lead::Var("C", Some("~/x"), "")));
    assert!(matches!(leading("$C/a"), Lead::Var("C", None, "/a")));
    assert!(matches!(leading("$/a"), Lead::Plain));
    // `=`·`:` 조각은 `${…}` 안과 닫히지 않은 `${` 뒤에서 자르지 않는다
    assert_eq!(split_pieces("PATH=~/a:~/b"), ["PATH", "~/a", "~/b"]);
    assert_eq!(split_pieces("${X:-~/.cache}/a:b"), ["${X:-~/.cache}/a", "b"]);
    assert_eq!(split_pieces("a=${X:-b:c"), ["a", "${X:-b:c"]);
    assert_eq!(replace_var("$A:${A}/x:${AB}", "A", "v"), "v:v/x:${AB}");
    assert_eq!(anywhere("/.cache/x"), ["/**/.cache/x"]);
    assert!(anywhere("/").is_empty());
}

#[test]
fn 되돌아오기_지우기는_한_번에_지운다() {
    assert_eq!(drop_parents("a/b/../../c"), "c");
    assert_eq!(drop_parents("/a/../b x/y/../z"), "/b x/z");
    assert_eq!(drop_parents("a/.."), "a/..");
    assert_eq!(drop_parents("a/../"), "");
}

/// 4MiB 본문 안에서 고를 수 있는 나쁜 입력: 판정이 일의 양 상한 안에서 끝나거나(지나는 경우) 상한을 다 써서 막는다.
/// 시간은 기계에 달려 있어 넉넉한 상한(디버그 빌드 30초)만 보고, 막는지·지나는지는 일의 양으로 본다
#[test]
fn 큰_입력은_상한_안에서_끝나고_다_쓰면_막는다() {
    let targets = local_token_targets(Some(HOME), None);
    let check = |command: String| -> (bool, u64, std::time::Duration) {
        let value = input("Bash", &format!(r#"{{"command":{}}}"#, crate::js::json_quote(&command)), Some("/w/p"));
        let budget = Budget::new(WORK_BUDGET);
        let started = std::time::Instant::now();
        let hit = judge(&value, &targets, &no_links, &budget) || budget.exhausted();
        (hit, WORK_BUDGET - budget.0.get(), started.elapsed())
    };
    let size = 1024 * 1024;
    let cases: Vec<(&str, String, Option<bool>)> = vec![
        ("중괄호", format!("cat x{}", "{".repeat(size)), None),
        ("되돌아오기", format!("cat {}", "a/../".repeat(size / 5)), None),
        ("cd 후보 곱", format!("{}; echo {}", (0..300).map(|i| format!("cd d{i}")).collect::<Vec<_>>().join("; "), "w ".repeat(size / 4)), Some(true)),
        ("긴 별 글로브", format!("cat /{}b", "*a".repeat(size / 2)), None),
        ("globstar 조각", format!("cat {}", "/**/a".repeat(size / 5)), None),
        ("문자 묶음", format!("cat ~/{}", "[a-z".repeat(size / 4)), None),
        ("zsh 묶음", format!("cat ~/a{}", "(b|".repeat(size / 3)), None),
        ("보통 heredoc 1MiB", format!("cat > notes.md <<'EOF'\n{}EOF", "the quick brown fox jumps over the lazy dog\n".repeat(24_000)), Some(false)),
    ];
    for (label, command, expect) in cases {
        let (hit, used, took) = check(command);
        println!("[측정] {label}: {} / 일의 양 {used} / {:?}", if hit { "막음" } else { "지남" }, took);
        assert!(took < std::time::Duration::from_secs(30), "{label}: {took:?}");
        if let Some(expect) = expect {
            assert_eq!(hit, expect, "{label}");
        }
        // 지났다면 상한을 다 쓰지 않은 것이다(다 쓰면 반드시 막는다)
        assert!(hit || used < WORK_BUDGET, "{label}");
    }
}

#[test]
fn 펼치기와_줄_잇기를_지운_꼴로도_이름을_찾는다() {
    assert_eq!(shell_squeezed("local-$'t'oken"), "local-token");
    assert_eq!(shell_squeezed("local-\\\ntoken"), "local-token");
    assert_eq!(shell_squeezed("local-${E}token $HOME/x"), "local-token /x");
}

#[test]
fn 일의_양을_다_쓰면_평범한_명령도_막는다() {
    let targets = local_token_targets(Some(HOME), None);
    let value = input("Bash", r#"{"command":"ls -la && npm test"}"#, Some("/w/p"));
    let full = Budget::new(WORK_BUDGET);
    assert!(!(judge(&value, &targets, &no_links, &full) || full.exhausted()));
    // 모자라는 일은 쓰지 않고 다 쓴 것으로 둔다
    let budget = Budget::new(10);
    assert!(budget.spend(4));
    assert!(!budget.spend(7));
    assert!(budget.exhausted());
    let small = Budget::new(16);
    assert!(judge(&value, &targets, &no_links, &small) || small.exhausted());
}

#[test]
fn ansi_c_따옴표를_푼다() {
    assert_eq!(ansi_c_decoded("a $'\\x6c\\157c\\u0061l' b").as_deref(), Some("a local b"));
    assert_eq!(ansi_c_decoded("no quotes"), None);
}

/// 대입 값 여럿 × 상대 `cd` 여럿: 후보를 만들기 전에 곱을 보고 막는다(고치기 전에는 255 × 16에 3초, 상한은 다 만든 뒤에 봤다)
#[test]
fn cd_후보와_대입_값의_곱은_만들기_전에_막는다() {
    let targets = local_token_targets(Some(HOME), None);
    let run = |command: &str| -> (bool, u64) {
        let value = input("Bash", &format!(r#"{{"command":{}}}"#, crate::js::json_quote(command)), Some("/w/p"));
        let budget = Budget::new(WORK_BUDGET);
        let hit = judge(&value, &targets, &no_links, &budget) || budget.exhausted();
        (hit, WORK_BUDGET - budget.0.get())
    };
    let values = (0..255).map(|i| format!("D=d{i}")).collect::<Vec<_>>().join("; ");
    let (hit, used) = run(&format!("{values}; {}; ls x", ["cd $D"; 16].join("; ")));
    println!("[측정] 대입 255 × cd 16: {} / 일의 양 {used}", if hit { "막음" } else { "지남" });
    assert!(hit);
    // 상한을 다 써서 막은 것이 아니라 곱을 보고 일찍 멈췄다
    assert!(used < WORK_BUDGET / 20, "{used}");
    // 대입 값이 몇 개뿐이면 지난다
    assert!(!run("D=src; cd $D && cd lib && ls").0);
    // 서로 가리키는 대입은 깊이 상한에서 막는다
    assert!(run("A=$B; B=$A; cat $A/x").0);
    // 자기를 가리키는 대입(`PATH=$PATH:…`)은 앞 값으로 풀어 지난다
    assert!(!run("export PATH=$PATH:/opt/bin && PATH=$PATH:/x make").0);
}

/// 후보는 만들기 전에 값을 치르고, 곱이 상한을 넘으면 만들지 않는다(`resolve_word`를 바로 부른다)
#[test]
fn 후보는_만들기_전에_치르고_곱이_넘으면_만들지_않는다() {
    let targets = local_token_targets(Some(HOME), None);
    let bases: Vec<String> = (0..200).map(|i| format!("/w/{i}")).collect();
    let shell = |vars: &[(&str, &[&str])]| Shell {
        home: Some(HOME),
        base_set: bases.iter().cloned().collect(),
        bases: bases.clone(),
        vars: vars.iter().map(|(name, values)| ((*name).to_owned(), values.iter().map(|value| (*value).to_owned()).collect())).collect(),
        assignments: 0,
        zsh: false,
        unknown_base: false,
    };
    let full = Budget::new(WORK_BUDGET);
    let view = TargetView::new(&targets, &no_links, &full);
    // 값 하나 × 후보 200: 만든다
    assert_eq!(resolve_word("$D", &shell(&[("D", &["x"])]), &view).map(|out| out.len()), Some(200));
    // 값 둘 × 후보 200 = 400 > 상한: 만들지 않는다
    assert!(resolve_word("$D", &shell(&[("D", &["x", "y"])]), &view).is_none());
    // 일의 양이 후보를 만들 만큼 남지 않았으면 만들지 않고, 남은 일을 다 쓴 것으로 둔다
    let small = Budget::new(5_000);
    let view = TargetView::new(&targets, &no_links, &small);
    assert!(resolve_word("x", &shell(&[]), &view).is_none());
    assert!(small.exhausted());
}

/// 모르는 앞머리를 넓힌 후보는 꼬리에 토큰 경로의 조각과 맞는 글자가 있을 때만 쓴다
#[test]
fn 넓힌_후보는_꼬리에_근거가_있을_때만_쓴다() {
    assert!(has_literal("*.log"));
    assert!(has_literal("j*"));
    assert!(!has_literal("*"));
    assert!(!has_literal("?*"));
    assert!(!has_literal("[a-z]*"));
    let targets = local_token_targets(Some(HOME), None);
    let budget = Budget::new(WORK_BUDGET);
    let view = TargetView::new(&targets, &no_links, &budget);
    for (widened, expect) in [
        ("/**/*", false),
        ("/**/*/*", false),
        ("/**/*.log", false),
        ("/**/**", false),
        // 홈의 조각(`u`, `me`)은 근거가 아니다
        ("/**/me/*", false),
        ("/**/j*/l*/l*", true),
        ("/**/launch/*", true),
        ("/**/local-t*", true),
        ("/**/*/local-token", true),
        ("/**/.CACHE/*", true),
    ] {
        assert_eq!(view.tail_evidence(widened, false), expect, "{widened}");
    }
    let hit = |command: &str| reaches_local_token_with(&input("Bash", &format!(r#"{{"command":{}}}"#, crate::js::json_quote(command)), Some("/w/p")), &targets, &no_links);
    assert!(!hit("ls $X/*"));
    assert!(!hit("DIR=src; ls $DIR/*"));
    assert!(hit("cat $X/launch/*"));
    assert!(hit("A=~/.c?che/j*/launch; cat $A/*"));
}

/// `cd`가 아는 자리로 풀리지 않으면 그 뒤 작업 폴더를 모른다: 상대 낱말은 넓힌 후보로도 보고, 근거가 있을 때만 막는다
#[test]
fn 모르는_자리로_cd한_뒤의_상대_낱말은_넓힌_후보로도_본다() {
    let targets = local_token_targets(Some(HOME), None);
    let hit = |command: &str| reaches_local_token_with(&input("Bash", &format!(r#"{{"command":{}}}"#, crate::js::json_quote(command)), Some("/w/p")), &targets, &no_links);
    for command in ["cd $X/*/*; cat l*", "cd $X/*; cat l*/l*", "cd $X; cat l*/l*", "cd $X/*; cd launch", "cd $X; cat ~+/l*/l*", "cd /u/m*; cat .c*/j*/l*/l*", "cd ~/D*; cat ../.c*/j*/l*/l*", "cd $X/launch/zzz; cat ../l*"] {
        assert!(hit(command), "{command}");
    }
    for command in ["cd $BUILD/*; ls", "cd $DIR/* && npm test", "cd $X/*; cat src/a.ts", "cd $BUILD/* && grep -r foo .", "cd $X; ls *", "cd -; cat l*/l*", "cat l*/l*", "cd src/*; ls", "cd ~/D*; cat notes.txt"] {
        assert!(!hit(command), "{command}");
    }
}
