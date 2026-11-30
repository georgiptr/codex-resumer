use super::*;
use crate::automation::Inspection;
use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
static ID: AtomicUsize = AtomicUsize::new(0);
struct Fake {
    inspection: Result<Inspection, String>,
    sends: usize,
    uncertain: bool,
}
impl Adapter for Fake {
    fn scan(&mut self) -> Result<Vec<Target>, String> {
        Ok(vec![])
    }
    fn inspect(&mut self, _: &Target) -> Result<Inspection, String> {
        self.inspection.clone()
    }
    fn submit(&mut self, _: &Target, _: &str, _: &AtomicU64, _: u64) -> Result<String, String> {
        self.sends += 1;
        if self.uncertain {
            Err("Uncertain".into())
        } else {
            Ok("Resumed".into())
        }
    }
}
fn setup() -> (Monitor, Fake, AtomicU64, DateTime<Utc>) {
    let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-data")
        .join(format!(
            "codexresumer-engine-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&home).unwrap();
    let now = Utc::now();
    let warning = format!(
        "You've hit your usage limit. Try again at {}",
        (now + ChronoDuration::minutes(1))
            .with_timezone(&Local)
            .format("%H:%M")
    );
    let mut monitor = Monitor::new(
        home.clone(),
        Config::default(),
        Journal::default(),
        false,
        Logger::new(&home),
    );
    monitor.view.arm(Simulator::target());
    let adapter = Fake {
        inspection: Ok(Inspection {
            warning: Some(warning),
            draft: false,
            busy: false,
        }),
        sends: 0,
        uncertain: false,
    };
    (monitor, adapter, AtomicU64::new(0), now)
}
#[test]
fn waits_then_sends_once_and_records_before_sending() {
    let (mut m, mut a, cancel, now) = setup();
    m.check(&mut a, &cancel, now, &|_| {});
    assert_eq!(m.view.phase, Phase::Waiting);
    assert_eq!(a.sends, 0);
    let due = m.view.resume_at.unwrap();
    m.check(&mut a, &cancel, due, &|_| {});
    assert_eq!(a.sends, 1);
    assert_eq!(m.view.phase, Phase::Idle);
    assert_eq!(
        Journal::load(&m.home).unwrap().records[0].outcome,
        "Resumed"
    );
    let mut restarted = Journal::load(&m.home).unwrap();
    assert!(restarted.attempted(
        m.view.target.as_ref().unwrap(),
        m.view.reset.as_ref().unwrap().at
    ));
    restarted.last_result = "test".into();
    fs::remove_dir_all(m.home).unwrap();
}
#[test]
fn uncertain_submission_is_not_retried_when_rearmed() {
    let (mut m, mut a, cancel, now) = setup();
    a.uncertain = true;
    m.check(&mut a, &cancel, now, &|_| {});
    m.check(&mut a, &cancel, m.view.resume_at.unwrap(), &|_| {});
    assert_eq!(a.sends, 1);
    m.view.arm(Simulator::target());
    m.check(&mut a, &cancel, now, &|_| {});
    assert_eq!(m.view.phase, Phase::Idle);
    assert_eq!(a.sends, 1);
    fs::remove_dir_all(m.home).unwrap();
}
#[test]
fn draft_and_running_chat_block_send_until_timeout() {
    for busy in [false, true] {
        let (mut m, mut a, cancel, now) = setup();
        m.check(&mut a, &cancel, now, &|_| {});
        let due = m.view.resume_at.unwrap();
        a.inspection.as_mut().unwrap().draft = !busy;
        a.inspection.as_mut().unwrap().busy = busy;
        m.check(&mut a, &cancel, due, &|_| {});
        assert!(m.view.armed());
        m.check(&mut a, &cancel, due + ChronoDuration::minutes(11), &|_| {});
        assert!(!m.view.armed());
        assert_eq!(a.sends, 0);
        fs::remove_dir_all(m.home).unwrap();
    }
}
#[test]
fn cancellation_and_disappearing_warning_do_not_send() {
    let (mut m, mut a, cancel, now) = setup();
    m.check(&mut a, &cancel, now, &|_| {});
    let due = m.view.resume_at.unwrap();
    cancel.store(1, Ordering::SeqCst);
    m.check(&mut a, &cancel, due, &|_| {});
    assert_eq!(a.sends, 0);
    cancel.store(0, Ordering::SeqCst);
    a.inspection.as_mut().unwrap().warning = None;
    m.check(&mut a, &cancel, due, &|_| {});
    assert!(!m.view.armed());
    assert_eq!(a.sends, 0);
    fs::remove_dir_all(m.home).unwrap();
}
#[test]
fn no_detection_timeout_and_missing_target_is_never_replaced() {
    let (mut m, mut a, cancel, now) = setup();
    a.inspection.as_mut().unwrap().warning = None;
    m.check(&mut a, &cancel, now + ChronoDuration::hours(24), &|_| {});
    assert_eq!(m.view.phase, Phase::Monitoring);
    a.inspection = Err("Target changed".into());
    m.check(&mut a, &cancel, now + ChronoDuration::hours(48), &|_| {});
    assert!(m.view.armed());
    assert_eq!(a.sends, 0);
    fs::remove_dir_all(m.home).unwrap();
}
#[test]
fn journal_write_failure_prevents_editing() {
    let (mut m, mut a, cancel, now) = setup();
    m.check(&mut a, &cancel, now, &|_| {});
    fs::create_dir(m.home.join("state.json")).unwrap();
    m.check(&mut a, &cancel, m.view.resume_at.unwrap(), &|_| {});
    assert_eq!(a.sends, 0);
    assert!(!m.view.armed());
    fs::remove_dir_all(m.home).unwrap();
}

// Controller worker tests use a scripted adapter and shortened waits, so they
// drive the real command loop quickly with synthetic data only.

#[derive(Default)]
struct Script {
    scans: VecDeque<Result<Vec<Target>, String>>,
    inspection: Option<Result<Inspection, String>>,
    sends: usize,
    scenarios: usize,
}
struct Scripted(Arc<Mutex<Script>>);
impl Adapter for Scripted {
    fn scan(&mut self) -> Result<Vec<Target>, String> {
        let mut script = self.0.lock().unwrap();
        script.scans.pop_front().unwrap_or(Ok(vec![]))
    }
    fn inspect(&mut self, _: &Target) -> Result<Inspection, String> {
        let script = self.0.lock().unwrap();
        script.inspection.clone().unwrap_or(Ok(Inspection {
            warning: None,
            draft: false,
            busy: false,
        }))
    }
    fn submit(&mut self, _: &Target, _: &str, _: &AtomicU64, _: u64) -> Result<String, String> {
        self.0.lock().unwrap().sends += 1;
        Ok("Resumed".into())
    }
    fn scenario(&mut self, _: Scenario) {
        self.0.lock().unwrap().scenarios += 1;
    }
    fn take_diagnostics(&mut self) -> Vec<String> {
        vec!["synthetic diagnostic".into()]
    }
}

const FAST: Timing = Timing {
    poll: Duration::from_millis(5),
    scan_retry: Duration::from_millis(10),
    ready_retry: Duration::from_millis(20),
};

fn test_home(label: &str) -> PathBuf {
    let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-data")
        .join(format!(
            "codexresumer-{label}-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&home).unwrap();
    home
}

fn scripted(config: Config, timing: Timing) -> (Controller, Arc<Mutex<Script>>, PathBuf) {
    let home = test_home("controller");
    let script = Arc::new(Mutex::new(Script::default()));
    let shared = script.clone();
    let controller = Controller::start_with(
        home.clone(),
        config,
        Journal::default(),
        false,
        Box::new(move || Ok(Box::new(Scripted(shared)) as Box<dyn Adapter>)),
        timing,
    );
    (controller, script, home)
}

fn wait_for(controller: &Controller, condition: impl Fn(&View) -> bool) -> View {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let view = controller.snapshot();
        if condition(&view) {
            return view;
        }
        assert!(Instant::now() < deadline, "timed out; last view: {view:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn log_text(home: &Path) -> String {
    fs::read_to_string(home.join("codexresumer.log")).unwrap_or_default()
}

fn warning_at(at: DateTime<Utc>) -> Option<Result<Inspection, String>> {
    Some(Ok(Inspection {
        warning: Some(format!(
            "You've hit your usage limit. Try again at {}",
            at.with_timezone(&Local).format("%H:%M")
        )),
        draft: false,
        busy: false,
    }))
}

#[test]
fn scan_retries_while_warming_up_then_logs_the_failure() {
    let (mut c, script, home) = scripted(Config::default(), FAST);
    script.lock().unwrap().scans = [Err("cold tree".into())].into();
    c.send(Command::Scan);
    let view = wait_for(&c, |v| {
        !v.scanning && v.result.starts_with("No eligible chat")
    });
    assert!(view.candidates.is_empty());
    let log = log_text(&home);
    assert!(log.contains("Window scan failed: No eligible chat found"));
    assert!(log.contains("synthetic diagnostic"));
    // An error on the final attempt is what the owner sees.
    let mut scans: VecDeque<Result<Vec<Target>, String>> = (0..5).map(|_| Ok(vec![])).collect();
    scans.push_back(Err("still cold".into()));
    script.lock().unwrap().scans = scans;
    c.send(Command::Scan);
    wait_for(&c, |v| v.result == "Could not inspect Codex: still cold");
    script.lock().unwrap().scans = [Ok(vec![]), Ok(vec![Simulator::target()])].into();
    c.send(Command::Scan);
    let view = wait_for(&c, |v| !v.candidates.is_empty());
    assert_eq!(view.candidates, vec![Simulator::target()]);
    c.shutdown();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn commands_during_a_scan_wait_cancel_stop_or_exit_it() {
    let slow = Timing {
        scan_retry: Duration::from_secs(30),
        ..FAST
    };
    let (mut c, _script, home) = scripted(Config::default(), slow);
    c.send(Command::Scan);
    wait_for(&c, |v| v.scanning);
    c.send(Command::Cancel);
    wait_for(&c, |v| !v.scanning && v.result == "Cancelled");
    c.send(Command::Scan);
    wait_for(&c, |v| v.scanning);
    c.send(Command::Check);
    wait_for(&c, |v| !v.scanning);
    c.send(Command::Scan);
    wait_for(&c, |v| v.scanning);
    let started = Instant::now();
    c.shutdown();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(c.worker.is_none());
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn arming_requires_the_current_epoch_and_cancel_disarms() {
    let (c, script, home) = scripted(Config::default(), FAST);
    c.send(Command::Arm(Simulator::target(), 99));
    c.send(Command::Scenario(Scenario::NoLimit));
    wait_for(&c, |_| script.lock().unwrap().scenarios == 1);
    assert!(!c.snapshot().armed(), "a stale arm request is ignored");
    c.arm(Simulator::target());
    let view = wait_for(&c, |v| v.last_check.is_some());
    assert_eq!(view.phase, Phase::Monitoring);
    assert_eq!(view.status, "Monitoring for a usage limit");
    c.send(Command::Check);
    c.cancel();
    let view = wait_for(&c, |v| !v.armed());
    assert_eq!(view.result, "Monitoring cancelled");
    assert!(log_text(&home).contains("Armed the explicitly selected chat"));
    drop(c);
    assert!(log_text(&home).contains("Exited; armed monitoring is not restored"));
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn detected_reset_waits_without_sending() {
    let (mut c, script, home) = scripted(Config::default(), FAST);
    script.lock().unwrap().inspection = warning_at(Utc::now() + ChronoDuration::minutes(90));
    c.arm(Simulator::target());
    let view = wait_for(&c, |v| v.phase == Phase::Waiting);
    assert!(view.resume_at.is_some());
    assert_eq!(script.lock().unwrap().sends, 0);
    c.shutdown();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn due_draft_is_retried_then_sent_once_when_clear() {
    let config = Config {
        grace_minutes: 0,
        ..Config::default()
    };
    let (mut c, script, home) = scripted(config, FAST);
    let mut due = warning_at(Utc::now());
    if let Some(Ok(inspection)) = due.as_mut() {
        inspection.draft = true;
    }
    script.lock().unwrap().inspection = due.clone();
    c.arm(Simulator::target());
    wait_for(&c, |v| {
        v.status
            .contains("your draft was preserved. Retrying until")
    });
    if let Some(Ok(inspection)) = due.as_mut() {
        inspection.draft = false;
    }
    script.lock().unwrap().inspection = due;
    let view = wait_for(&c, |v| v.result == "Resumed");
    assert!(!view.armed());
    assert_eq!(script.lock().unwrap().sends, 1);
    assert_eq!(Journal::load(&home).unwrap().records[0].outcome, "Resumed");
    c.shutdown();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn unavailable_automation_is_reported_instead_of_monitoring() {
    let home = test_home("unavailable");
    let mut c = Controller::start_with(
        home.clone(),
        Config::default(),
        Journal::default(),
        false,
        Box::new(|| Err("no automation".into())),
        FAST,
    );
    let view = wait_for(&c, |v| v.result.starts_with("Automation unavailable"));
    assert_eq!(view.result, "Automation unavailable: no automation");
    assert!(log_text(&home).contains("Started unarmed"));
    c.shutdown();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn development_controller_uses_only_the_simulator() {
    let home = test_home("development");
    let journal = Journal {
        last_result: "Previous result".into(),
        ..Journal::default()
    };
    let mut c = Controller::start(home.clone(), Config::default(), journal, true);
    assert_eq!(c.snapshot().result, "Previous result");
    c.send(Command::Scan);
    let view = wait_for(&c, |v| !v.candidates.is_empty());
    assert_eq!(view.candidates, vec![Simulator::target()]);
    c.arm(Simulator::target());
    let view = wait_for(&c, |v| v.phase == Phase::Waiting);
    // Development replaces the displayed reset with a short synthetic wait.
    assert!(view.resume_at.unwrap() - Utc::now() <= ChronoDuration::seconds(8));
    c.shutdown();
    assert!(log_text(&home).contains("Started development simulator"));
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn unarmed_monitor_and_unparseable_warnings_never_send() {
    let (mut m, mut a, cancel, now) = setup();
    m.view = View::default();
    m.check(&mut a, &cancel, now, &|_| {});
    assert!(m.view.last_check.is_none());
    m.view.arm(Simulator::target());
    // A limit message without a supported reset time is not acted upon.
    a.inspection.as_mut().unwrap().warning = Some("You've hit your usage limit.".into());
    m.check(&mut a, &cancel, now, &|_| {});
    assert_eq!(m.view.phase, Phase::Monitoring);
    // A stale reset time needs attention instead of a guess; it is logged once.
    a.inspection.as_mut().unwrap().warning = Some(format!(
        "You've hit your usage limit. Try again at {}",
        (now - ChronoDuration::hours(1))
            .with_timezone(&Local)
            .format("%H:%M")
    ));
    m.check(&mut a, &cancel, now, &|_| {});
    m.check(&mut a, &cancel, now, &|_| {});
    assert!(m.view.status.starts_with("Needs attention"));
    let log = fs::read_to_string(m.home.join("codexresumer.log")).unwrap();
    assert_eq!(log.matches("Problem: Needs attention").count(), 1);
    assert_eq!(a.sends, 0);
    fs::remove_dir_all(m.home).unwrap();
}
#[test]
fn chat_unavailable_after_reset_stops_after_the_readiness_timeout() {
    let (mut m, mut a, cancel, now) = setup();
    m.check(&mut a, &cancel, now, &|_| {});
    let due = m.view.resume_at.unwrap();
    a.inspection = Err("Window closed".into());
    m.check(&mut a, &cancel, due, &|_| {});
    assert!(
        m.view
            .status
            .contains("did not become available. Retrying until")
    );
    m.check(&mut a, &cancel, due + ChronoDuration::minutes(11), &|_| {});
    assert!(!m.view.armed());
    assert!(
        m.view
            .result
            .contains("readiness timeout; nothing was sent")
    );
    assert_eq!(a.sends, 0);
    fs::remove_dir_all(m.home).unwrap();
}
/// Cancels while the chat is being inspected, just before the send boundary.
struct CancelDuringInspect<'a>(&'a AtomicU64, Fake);
impl Adapter for CancelDuringInspect<'_> {
    fn scan(&mut self) -> Result<Vec<Target>, String> {
        self.1.scan()
    }
    fn inspect(&mut self, target: &Target) -> Result<Inspection, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        self.1.inspect(target)
    }
    fn submit(&mut self, t: &Target, w: &str, e: &AtomicU64, x: u64) -> Result<String, String> {
        self.1.submit(t, w, e, x)
    }
}
#[test]
fn cancellation_during_the_last_inspection_prevents_the_send() {
    let (mut m, a, cancel, now) = setup();
    let mut first = a;
    m.check(&mut first, &cancel, now, &|_| {});
    let due = m.view.resume_at.unwrap();
    let mut adapter = CancelDuringInspect(&cancel, first);
    m.check(&mut adapter, &cancel, due, &|_| {});
    assert_eq!(adapter.1.sends, 0);
    assert!(Journal::load(&m.home).unwrap().records.is_empty());
    fs::remove_dir_all(m.home).unwrap();
}
