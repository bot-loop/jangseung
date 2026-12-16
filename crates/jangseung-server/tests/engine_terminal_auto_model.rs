//! 모델 "자동" 세션의 터미널을 띄울 때 CLI에 넘길 모델(#1842). Rust 엔진은 한도를 읽지 않으므로 한도는 모름으로 보고 기본 규칙으로 고른다.
//! `claude --model auto`는 unrecognized_model로 끝나므로(트러블슈팅 880) `auto`가 그대로 나가면 안 된다

use jangseung_server::engine::terminal_open::terminal_launch_model;

const NOW: f64 = 1_800_000_000_000.0;

#[test]
fn auto_is_never_passed_through() {
    for model in ["auto", " auto ", "Auto"] {
        let picked = terminal_launch_model(Some(model), None, NOW);
        assert_ne!(picked.as_deref().map(str::to_ascii_lowercase).as_deref(), Some("auto"), "{model}");
        assert_eq!(picked.as_deref(), Some("sonnet"), "{model}: 첫 요청이 없으면 보통 만들기");
    }
}

#[test]
fn auto_uses_the_first_build_request_with_unknown_quota() {
    // 위험한 만들기 → opus(한도를 모르므로 fable로 올리지 않는다)
    assert_eq!(terminal_launch_model(Some("auto"), Some("결제 승인 로직을 고쳐줘"), NOW).as_deref(), Some("opus"));
    assert_eq!(terminal_launch_model(Some("auto"), Some("버튼 문구를 바꿔줘"), NOW).as_deref(), Some("sonnet"));
    // 읽기만 하는 첫 요청은 만들기 요청이 아니므로 첫 요청이 없는 것처럼 고른다
    assert_eq!(terminal_launch_model(Some("auto"), Some("[읽기만] 결제 승인 로직이 어떻게 동작하는지 설명해줘"), NOW).as_deref(), Some("sonnet"));
    assert_eq!(terminal_launch_model(Some("auto"), Some("결제 승인 로직이 어떻게 동작하는지 설명해줘"), NOW).as_deref(), Some("opus"));
}

#[test]
fn other_models_keep_todays_override() {
    assert_eq!(terminal_launch_model(Some("opus"), Some("결제"), NOW).as_deref(), Some("opus"));
    assert_eq!(terminal_launch_model(Some(" sonnet "), None, NOW).as_deref(), Some("sonnet"));
    assert_eq!(terminal_launch_model(Some(""), None, NOW), None);
    assert_eq!(terminal_launch_model(Some("local-cli:claude-code:sonnet"), None, NOW), None);
    assert_eq!(terminal_launch_model(None, Some("결제"), NOW), None);
}
