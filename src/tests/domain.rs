use super::*;
use chrono::{FixedOffset, Timelike};

fn now() -> DateTime<FixedOffset> {
    FixedOffset::east_opt(10800)
        .unwrap()
        .with_ymd_and_hms(2026, 11, 7, 13, 33, 0)
        .unwrap()
}
fn parse(text: &str) -> Result<Option<Reset>, String> {
    parse_reset_in(text, now(), now().offset())
}
pub fn target() -> Target {
    Target {
        hwnd: 1,
        pid: 2,
        process_started: 3,
        window_title: "Codex".into(),
        document_title: "Synthetic chat".into(),
        runtime_id: vec![1, 2],
    }
}

#[test]
fn parses_supported_variants_and_duplicate_times() {
    for text in [
        "try again at 2:11 PM.",
        "Your rate limit resets on 14:11",
        "rate limit resets at 2:11 p. m.",
        "try again at 2:11PM; rate limit resets on 14:11",
    ] {
        let reset = parse(text).unwrap().unwrap();
        assert_eq!(reset.at.hour(), 11);
        assert_eq!(reset.at.minute(), 11);
    }
}
#[test]
fn rejects_stale_long_invalid_and_conflicting_times() {
    for text in [
        "try again at 12:00 PM",
        "try again at 11:00 PM",
        "try again at 14:99",
        "try again at 13:01 PM",
        "try again at 2:00 PM; try again at 3:00 PM",
    ] {
        assert!(parse(text).is_err(), "{text}");
    }
}
#[test]
fn midnight_rollover_and_twelve_hour_edges() {
    let zone = FixedOffset::east_opt(10800).unwrap();
    let late = zone.with_ymd_and_hms(2026, 11, 7, 23, 55, 0).unwrap();
    let result = parse_reset_in("try again at 12:05 AM", late, &zone)
        .unwrap()
        .unwrap();
    assert_eq!(
        result.at.with_timezone(&zone).date_naive().to_string(),
        "2026-11-08"
    );
    let morning = zone.with_ymd_and_hms(2026, 11, 7, 11, 55, 0).unwrap();
    assert_eq!(
        parse_reset_in("try again at 12:05 PM", morning, &zone)
            .unwrap()
            .unwrap()
            .at
            .hour(),
        9
    );
}
#[test]
fn only_recognizes_supported_limit_warnings() {
    assert!(!supported_warning("A tutorial says try again at 14:00"));
    assert!(!supported_warning("You've hit your weekly usage limit"));
    assert!(supported_warning(
        "You've hit your usage limit. Try again at 14:00"
    ));
    assert_eq!(parse("Ordinary response").unwrap(), None);
}
#[test]
fn preserves_drafts_including_literal_continue() {
    assert!(composer_is_empty("\nDo anything", "Do anything"));
    assert!(composer_is_empty(" \n", "Prompt"));
    assert!(!composer_is_empty("continue", "Prompt"));
    assert!(!composer_is_empty("my prompt", "my prompt"));
    assert!(!composer_is_empty(
        "message about work",
        "message about work"
    ));
}
#[test]
fn visible_text_ignores_markers_whitespace_and_placeholder() {
    let name = "Work with Codex";
    assert_eq!(visible_composer_text("continue", name), "continue");
    assert_eq!(visible_composer_text("continue\n", name), "continue");
    assert_eq!(
        visible_composer_text("continue\u{FFFC}\u{200B}", name),
        "continue"
    );
    assert_eq!(
        visible_composer_text("Work with Codex\ncontinue", name),
        "continue"
    );
    assert_eq!(visible_composer_text("Work with Codex\n", name), "");
    assert_eq!(
        visible_composer_text("continue\nmore", name),
        "continue more"
    );
    assert_ne!(visible_composer_text("my draft", name), "continue");
}
#[test]
fn value_description_never_contains_the_text() {
    let name = "Do anything";
    let d = describe_composer_value("secret draft\u{FFFC}", name, "continue");
    assert!(!d.contains("secret"));
    assert!(d.contains("different text"));
    assert!(d.contains("U+FFFC"));
    assert!(describe_composer_value("Do anything\n", name, "continue").contains("empty"));
    assert!(
        describe_composer_value("continue please", name, "continue")
            .contains("starts with expected")
    );
    assert!(describe_composer_value("continue", name, "continue").contains("matches"));
}
#[test]
fn one_shot_wait_obeys_grace_and_returns_to_idle() {
    let mut view = View::default();
    view.arm(target());
    assert_eq!(view.phase, Phase::Monitoring);
    let reset = parse("try again at 14:11").unwrap().unwrap();
    view.observe(reset.clone(), 2);
    assert!(!view.due(reset.at + Duration::seconds(119)));
    assert!(view.due(reset.at + Duration::minutes(2)));
    view.finish("Resumed".into());
    assert!(!view.armed());
    assert!(!view.due(reset.at + Duration::hours(1)));
    view.arm(target());
    assert!(view.reset.is_none());
    assert!(view.resume_at.is_none());
}
#[test]
fn target_label_and_reset_presence_use_only_public_text() {
    assert_eq!(
        crate::automation::Simulator::target().label(),
        "Synthetic Codex chat"
    );
    assert!(has_reset_time("try again at 4:05 PM"));
    assert!(!has_reset_time("usage limit reached"));
    assert!(
        describe_composer_value("please continue now", "", "continue")
            .contains("contains expected text among other text")
    );
}
