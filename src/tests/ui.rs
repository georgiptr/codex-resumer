use super::*;
#[test]
fn requested_icon_colors_follow_monitoring_phase() {
    let mut view = View::default();
    assert_eq!(icon_index(&view), 0);
    view.phase = Phase::Monitoring;
    assert_eq!(icon_index(&view), 1);
    view.phase = Phase::Waiting;
    assert_eq!(icon_index(&view), 2);
    view.phase = Phase::Idle;
    assert_eq!(icon_index(&view), 0);
}
#[test]
fn menu_labels_escape_native_accelerators_and_line_breaks() {
    assert_eq!(menu_label("A&B\nchat"), "A&&B chat");
}
