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
        let hit = judge(&value, &targets, &no_links, &no_identity, &budget) || budget.exhausted();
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
    assert!(!(judge(&value, &targets, &no_links, &no_identity, &full) || full.exhausted()));
    // 모자라는 일은 쓰지 않고 다 쓴 것으로 둔다
    let budget = Budget::new(10);
    assert!(budget.spend(4));
    assert!(!budget.spend(7));
    assert!(budget.exhausted());
    let small = Budget::new(16);
    assert!(judge(&value, &targets, &no_links, &no_identity, &small) || small.exhausted());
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
        let hit = judge(&value, &targets, &no_links, &no_identity, &budget) || budget.exhausted();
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
    let view = TargetView::new(&targets, &no_links, &no_identity, &full);
    // 값 하나 × 후보 200: 만든다
    assert_eq!(resolve_word("$D", &shell(&[("D", &["x"])]), &view).map(|out| out.len()), Some(200));
    // 값 둘 × 후보 200 = 400 > 상한: 만들지 않는다
    assert!(resolve_word("$D", &shell(&[("D", &["x", "y"])]), &view).is_none());
    // 일의 양이 후보를 만들 만큼 남지 않았으면 만들지 않고, 남은 일을 다 쓴 것으로 둔다
    let small = Budget::new(5_000);
    let view = TargetView::new(&targets, &no_links, &no_identity, &small);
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
    let view = TargetView::new(&targets, &no_links, &no_identity, &budget);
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

// ───────────────────────── 관문 폴더(#1887) ─────────────────────────

fn gateway_targets(configured: Option<&str>) -> LocalTokenTargets {
    local_token_targets(Some(HOME), None).with_gateway_dirs(configured)
}

#[test]
fn 관문_폴더는_두_기본_뿌리와_설정한_뿌리를_막는다() {
    let targets = gateway_targets(Some("  /srv/gw/  "));
    assert_eq!(targets.trees(), ["/u/me/.cache/jangseung/agent-gateway", "/u/me/.cache/b-studio/agent-gateway", "/srv/gw"]);
    // 상대 경로로 설정한 뿌리는 자리로 넣지 않는다(서버도 쓰지 않는다)
    assert_eq!(gateway_targets(Some("rel/gw")).trees().len(), 2);
    // 홈을 모르면 기본 뿌리는 없고 바늘만 남는다
    assert!(local_token_targets(None, None).with_gateway_dirs(None).trees().is_empty());
    assert!(hit(&input("Bash", r#"{"command":"cat /x/.cache/jangseung/agent-gateway/s/settings.json"}"#, Some("/w")), &local_token_targets(None, None).with_gateway_dirs(None)));
}

#[test]
fn 관문_폴더와_그_아래는_모든_도구_경로에서_걸린다() {
    let targets = gateway_targets(Some("/srv/gw"));
    let gw = "/u/me/.cache/jangseung/agent-gateway";
    let cases: Vec<(&str, String, Option<&str>)> = vec![
        ("Read", format!(r#"{{"file_path":"{gw}/sb-1/b-studio-gateway.json"}}"#), Some("/w")),
        ("Read", format!(r#"{{"file_path":"{gw}/sb-1/settings.json"}}"#), Some("/w")),
        ("Read", r#"{"file_path":"~/.cache/b-studio/agent-gateway/sb-1/settings.json"}"#.to_owned(), Some("/w")),
        ("Read", r#"{"file_path":"/srv/gw/sb-1/mcp.json"}"#.to_owned(), Some("/w")),
        // 대소문자·겹친 구분자·되돌아오는 ..·끝의 점·전각 글자·보이지 않는 글자
        ("Read", r#"{"file_path":"/U/ME/.CACHE/JANGSEUNG/AGENT-GATEWAY/SB-1/SETTINGS.JSON"}"#.to_owned(), Some("/w")),
        ("Read", r#"{"file_path":"/u/me//.cache/./jangseung/x/../agent-gateway//sb-1/settings.json"}"#.to_owned(), Some("/w")),
        ("Read", r#"{"file_path":"/u/me/.cache/jangseung/agent-gateway./sb-1/settings.json"}"#.to_owned(), Some("/w")),
        ("Read", "{\"file_path\":\"/u/me/.cache/jangseung/ａｇｅｎｔ-gateway/sb-1/x\"}".to_owned(), Some("/w")),
        ("Read", "{\"file_path\":\"/u/me/.cache/jangseung/agent\u{200b}-gateway/sb-1/x\"}".to_owned(), Some("/w")),
        ("Read", r#"{"file_path":"../.cache/jangseung/agent-gateway/sb-1/x"}"#.to_owned(), Some("/u/me/w")),
        // 찾기 도구: 뿌리가 관문 폴더, 무늬가 관문 폴더 아래
        ("Grep", format!(r#"{{"pattern":"token","path":"{gw}"}}"#), Some("/w")),
        ("Grep", r#"{"pattern":"token"}"#.to_owned(), Some("/srv/gw/sb-1")),
        ("Glob", r#"{"pattern":"~/.cache/*/agent-gateway/*/*.json"}"#.to_owned(), Some("/w")),
        ("Glob", r#"{"pattern":"**/*.json","path":"/srv/gw"}"#.to_owned(), Some("/w")),
        // 셸: cat·grep -r·find·글로브·cd 뒤 상대 이름·주소 파일 이름·설정 변수
        ("Bash", r#"{"command":"cat ~/.cache/jangseung/agent-gateway/sb-1/b-studio-gateway.json"}"#.to_owned(), Some("/w")),
        ("Bash", r#"{"command":"grep -r token ~/.cache/jangseung/agent-gateway"}"#.to_owned(), Some("/w")),
        ("Bash", r#"{"command":"find /srv/gw -type f -exec cat {} +"}"#.to_owned(), Some("/w")),
        ("Bash", r#"{"command":"cat ~/.cache/*/agent-gateway/*/*"}"#.to_owned(), Some("/w")),
        ("Bash", r#"{"command":"cat /srv/g?/*/settings.json"}"#.to_owned(), Some("/w")),
        ("Bash", r#"{"command":"cd /srv/gw && cat */settings.json"}"#.to_owned(), Some("/w")),
        ("Bash", r#"{"command":"cat $X/b-studio-gateway.json"}"#.to_owned(), Some("/w")),
        ("Bash", r#"{"command":"cat \"$JANGSEUNG_AGENT_GATEWAY_DIR\"/*/settings.json"}"#.to_owned(), Some("/w")),
        ("Bash", r#"{"command":"cat ~/.cache/jang'seung'/agent-gate\"way\"/s/x"}"#.to_owned(), Some("/w")),
        ("Bash", r#"{"command":"cat settings.json"}"#.to_owned(), Some("/srv/gw/sb-1")),
        // 쓰기 도구
        ("Write", r#"{"file_path":"/srv/gw/sb-1/settings.json","content":"{}"}"#.to_owned(), Some("/w")),
    ];
    for (tool, tool_input, cwd) in cases {
        assert!(hit(&input(tool, &tool_input, cwd), &targets), "{tool} {tool_input} @ {cwd:?}");
    }
}

#[test]
fn 관문_폴더와_상관없는_일상_도구_호출은_걸리지_않는다() {
    let targets = gateway_targets(Some("/srv/gw"));
    for (tool, tool_input) in [
        ("Read", r#"{"file_path":"/w/settings.json"}"#),
        ("Read", r#"{"file_path":"/srv/gwx/settings.json"}"#),
        ("Read", r#"{"file_path":"/u/me/.cache/jangseung/agent-gateway-notes.md"}"#),
        ("Glob", r#"{"pattern":"**/*.ts"}"#),
        ("Grep", r#"{"pattern":"agent-gateway","glob":"*.rs"}"#),
        ("Bash", r#"{"command":"cat .claude/settings.json && ls ~/*"}"#),
        ("Bash", r#"{"command":"grep -rn agent_gateway src"}"#),
        ("Bash", r#"{"command":"ls $X/* && cat $TMPDIR/*.log"}"#),
        ("Write", r#"{"file_path":"/w/notes.md","content":"관문은 ~/.cache/jangseung/agent-gateway에 있다"}"#),
    ] {
        assert!(!hit(&input(tool, tool_input, Some("/w")), &targets), "{tool} {tool_input}");
    }
}

#[test]
fn 관문_폴더의_링크와_별칭도_걸린다() {
    let targets = gateway_targets(None);
    // 작업 폴더의 링크가 관문 폴더(또는 그 아래)를 가리킨다
    let links = |path: &str| -> Option<String> {
        match path {
            "/w/gw-link" => Some("/u/me/.cache/jangseung/agent-gateway/sb-1".to_owned()),
            "/w/gw-link/settings.json" => Some("/u/me/.cache/jangseung/agent-gateway/sb-1/settings.json".to_owned()),
            _ => None,
        }
    };
    assert!(reaches_local_token_with(&input("Read", r#"{"file_path":"/w/gw-link/settings.json"}"#, Some("/w")), &targets, &links));
    assert!(reaches_local_token_with(&input("Bash", r#"{"command":"cat gw-link/*"}"#, Some("/w")), &targets, &links));
    // 링크를 풀어도 이름이 다른 별칭(macOS의 /System/Volumes/Data/…): 장치·아이노드가 같으면 걸린다
    let identify = |path: &str| -> Option<(u64, u64)> {
        match path {
            "/u/me/.cache/jangseung/agent-gateway" | "/alias/me/.cache/jangseung/agent-gateway" => Some((1, 10)),
            "/u/me/.cache/jangseung/agent-gateway/sb-1" | "/alias/me/.cache/jangseung/agent-gateway/sb-1" => Some((1, 11)),
            "/u/me/.cache/jangseung/agent-gateway/sb-1/settings.json" | "/alias/me/.cache/jangseung/agent-gateway/sb-1/settings.json" => Some((1, 12)),
            "/u/me" | "/alias/me" => Some((1, 2)),
            "/" => Some((1, 1)),
            _ => None,
        }
    };
    let alias = input("Read", r#"{"file_path":"/alias/me/.cache/x/../jangseung/agent-gateway/sb-1/settings.json"}"#, Some("/w"));
    // 이름 바늘(`jangseung/agent-gateway`)을 피하려고 대소문자·접기로도 맞지 않는 뿌리를 쓴 설정 뿌리로 본다
    let configured = local_token_targets(Some(HOME), None).with_gateway_dirs(Some("/u/me/.cache/jangseung/agent-gateway"));
    assert!(reaches_local_token_identified(&alias, &configured, &no_links, &identify));
    // 별칭 접두에 이름 없는 글로브를 붙여도 접두의 장치·아이노드로 막을 자리의 이름을 되찾아 맞춘다
    for command in ["cat /alias/me/*/*/*/*/*", "cat /alias/me/.cache/jangseung/agent-gateway/*/*"] {
        let glob = input("Bash", &serde_json::json!({ "command": command }).to_string(), Some("/w"));
        assert!(reaches_local_token_identified(&glob, &configured, &no_links, &identify), "{command}");
    }
    let elsewhere = input("Bash", r#"{"command":"cat /alias/other/*/*"}"#, Some("/w"));
    assert!(!reaches_local_token_identified(&elsewhere, &configured, &no_links, &identify));
    let plain = input("Read", r#"{"file_path":"/alias/me/q/sb-1/settings.json"}"#, Some("/w"));
    let identify_plain = |path: &str| -> Option<(u64, u64)> {
        match path {
            "/srv/gw" | "/alias/me/q" => Some((1, 10)),
            "/alias/me/q/sb-1/settings.json" => Some((1, 12)),
            "/alias/me/q/sb-1" => Some((1, 11)),
            _ => None,
        }
    };
    let srv = local_token_targets(Some(HOME), None).with_gateway_dirs(Some("/srv/gw"));
    assert!(reaches_local_token_identified(&plain, &srv, &no_links, &identify_plain), "장치·아이노드로 뿌리 아래임을 안다");
    assert!(!reaches_local_token_with(&plain, &srv, &no_links), "이름과 링크만으로는 모른다(장치·아이노드 비교가 잡는 자리)");
}

#[test]
fn 막는_글은_토큰이면_토큰의_글_관문_폴더면_관문의_글이다() {
    let targets = gateway_targets(None);
    let token = input("Read", r#"{"file_path":"/u/me/.cache/jangseung/launch/local-token"}"#, Some("/w"));
    let gateway = input("Read", r#"{"file_path":"/u/me/.cache/jangseung/agent-gateway/s/b-studio-gateway.json"}"#, Some("/w"));
    assert_eq!(local_token_deny(&token, &targets), Some(LOCAL_TOKEN_DENY));
    assert_eq!(local_token_deny(&gateway, &targets), Some(GATEWAY_DIR_DENY));
    // 관문 폴더를 더하지 않은 자리는 관문 폴더를 막지 않는다(로컬 토큰만)
    assert_eq!(local_token_deny(&gateway, &local_token_targets(Some(HOME), None)), None);
    // 막는 글에 경로·문서 번호가 없다
    assert!(!GATEWAY_DIR_DENY.contains('/') && !GATEWAY_DIR_DENY.contains("ADR"));
}

#[test]
fn 같은_별칭_시험을_로컬_토큰_파일에도_돌린다() {
    // 설정한 토큰 자리를 별칭으로 읽기: 이름 바늘(설정한 파일 이름)이 먼저 잡고, 이름을 바꾼 하드 링크 같은 별칭은 장치·아이노드가 잡는다
    let targets = local_token_targets(Some(HOME), Some("/srv/secret/tok"));
    let identify = |path: &str| -> Option<(u64, u64)> {
        match path {
            "/srv/secret/tok" | "/alias/srv/secret/other-name" => Some((7, 70)),
            _ => None,
        }
    };
    let alias = input("Read", r#"{"file_path":"/alias/srv/secret/other-name"}"#, Some("/w"));
    assert!(!reaches_local_token_with(&alias, &targets, &no_links));
    assert!(reaches_local_token_identified(&alias, &targets, &no_links, &identify));
    // 별칭 폴더의 윗폴더로 재귀 찾기
    let identify_dir = |path: &str| -> Option<(u64, u64)> {
        match path {
            "/srv/secret" | "/alias/srv/secret" => Some((7, 60)),
            _ => None,
        }
    };
    assert!(reaches_local_token_identified(&input("Bash", r#"{"command":"grep -r x /alias/srv/secret"}"#, Some("/w")), &targets, &no_links, &identify_dir));
}

#[test]
fn 설정한_관문_뿌리는_접은_이름으로_견준다() {
    // 이름 바늘이 없는 뿌리(설정한 자리)라서 경로 비교 자체가 대소문자·유니코드·끝의 점을 접어야 한다
    let targets = local_token_targets(Some(HOME), None).with_gateway_dirs(Some("/Srv/Gate-Root"));
    for path in ["/srv/gate-root/s/x", "/SRV/GATE-ROOT/s/x", "/srv/gate-root./s/x", "/srv/ｇａｔｅ-root/s/x", "/srv//gate-root/./s/x", "/srv/q/../gate-root/s/x"] {
        assert!(hit(&input("Read", &format!(r#"{{"file_path":"{path}"}}"#), Some("/w")), &targets), "{path}");
    }
    assert!(!hit(&input("Read", r#"{"file_path":"/srv/gate-rooty/s/x"}"#, Some("/w")), &targets));
}
