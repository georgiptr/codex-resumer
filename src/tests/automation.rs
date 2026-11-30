use super::*;
#[test]
fn historical_text_does_not_qualify_as_a_banner() {
    assert!(!active_banner(
        "paragraph",
        "",
        "message-123",
        "assistant-message"
    ));
    assert!(!active_banner("", "live=off", "chat", ""));
    assert!(active_banner("alert", "", "", ""));
    assert!(!active_banner(
        "",
        "live=polite;atomic=true",
        "",
        "conversation"
    ));
    assert!(active_banner("", "live=polite;atomic=true", "", "toast"));
    assert!(active_banner("", "", "usage-limit-banner", ""));
}
