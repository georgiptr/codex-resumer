use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
fn home() -> PathBuf {
    static ID: AtomicUsize = AtomicUsize::new(0);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-data")
        .join(format!(
            "codexresumer-test-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&path).unwrap();
    path
}
#[test]
fn defaults_create_portable_config_and_invalid_config_is_not_enabled() {
    let home = home();
    assert_eq!(Config::load(&home).unwrap().grace_minutes, 2);
    fs::write(home.join("codexresumer.toml"), "grace_minutes = 99").unwrap();
    assert!(Config::load(&home).is_err());
    fs::remove_dir_all(home).unwrap();
}
#[test]
fn journal_survives_replacement_and_rejects_corruption() {
    let home = home();
    let mut journal = Journal::load(&home).unwrap();
    journal.last_result = "first".into();
    journal.save(&home).unwrap();
    journal.last_result = "second".into();
    journal.save(&home).unwrap();
    assert_eq!(Journal::load(&home).unwrap().last_result, "second");
    fs::write(home.join("state.json"), "corrupt").unwrap();
    assert!(Journal::load(&home).is_err());
    fs::remove_dir_all(home).unwrap();
}
#[test]
fn unreadable_or_unwritable_settings_and_journal_are_errors() {
    let home = home();
    // Missing folder: the default settings cannot be written.
    assert!(Config::load(&home.join("missing")).is_err());
    fs::create_dir(home.join("codexresumer.toml")).unwrap();
    assert!(Config::load(&home).is_err());
    fs::create_dir(home.join("state.json")).unwrap();
    assert!(Journal::load(&home).is_err());
    let other = self::home();
    fs::write(other.join("codexresumer.toml"), "not toml = [").unwrap();
    assert!(
        Config::load(&other)
            .unwrap_err()
            .starts_with("Invalid settings")
    );
    for text in [
        "detection_interval_seconds = 4",
        "composer_retry_minutes = 0",
        "unknown = 1",
    ] {
        fs::write(other.join("codexresumer.toml"), text).unwrap();
        assert!(Config::load(&other).is_err(), "{text}");
    }
    fs::remove_dir_all(home).unwrap();
    fs::remove_dir_all(other).unwrap();
}
#[test]
fn log_rotates_after_one_mebibyte_and_flattens_lines() {
    let home = home();
    let log = Logger::new(&home);
    fs::write(home.join("codexresumer.log"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    log.write("first\r\nsecond");
    assert!(home.join("codexresumer.log.1").exists());
    let text = fs::read_to_string(home.join("codexresumer.log")).unwrap();
    assert!(text.trim_end().ends_with("first  second"));
    assert_eq!(text.lines().count(), 1);
    // An unwritable log never interrupts the app.
    Logger::new(&home.join("missing")).write("ignored");
    fs::remove_dir_all(home).unwrap();
}
