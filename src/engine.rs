use crate::automation::{Adapter, Scenario, Simulator, Uia};
use crate::domain::{Phase, Target, View, format_time, parse_reset};
use crate::storage::{Config, Journal, Logger, Record};
use chrono::{DateTime, Duration as ChronoDuration, Local, Utc};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub enum Command {
    Scan,
    Arm(Target, u64),
    Cancel,
    Check,
    Scenario(Scenario),
    Exit,
}

pub struct Controller {
    sender: mpsc::Sender<Command>,
    pub view: Arc<Mutex<View>>,
    pub epoch: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

/// Creates the automation adapter on the worker thread, which owns its COM objects.
type AdapterFactory = Box<dyn FnOnce() -> Result<Box<dyn Adapter>, String> + Send>;

/// Worker wait times. Tests shorten them; the decisions are otherwise identical.
#[derive(Clone, Copy)]
struct Timing {
    /// How often the worker wakes to poll commands and due checks.
    poll: Duration,
    /// Delay between window scans while a cold accessibility tree warms up.
    scan_retry: Duration,
    /// Delay between checks while waiting for a draft, busy or missing chat.
    ready_retry: Duration,
}

impl Timing {
    const LIVE: Self = Self {
        poll: Duration::from_millis(250),
        scan_retry: Duration::from_secs(5),
        ready_retry: Duration::from_secs(10),
    };
}

impl Controller {
    pub fn start(home: PathBuf, config: Config, journal: Journal, development: bool) -> Self {
        let factory: AdapterFactory = if development {
            Box::new(|| Ok(Box::new(Simulator::default()) as Box<dyn Adapter>))
        } else {
            Box::new(|| Uia::new().map(|a| Box::new(a) as Box<dyn Adapter>))
        };
        Self::start_with(home, config, journal, development, factory, Timing::LIVE)
    }

    fn start_with(
        home: PathBuf,
        config: Config,
        journal: Journal,
        development: bool,
        factory: AdapterFactory,
        timing: Timing,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let mut initial = View::default();
        if !journal.last_result.is_empty() {
            initial.result = journal.last_result.clone();
        }
        let view = Arc::new(Mutex::new(initial));
        let epoch = Arc::new(AtomicU64::new(0));
        let shared = view.clone();
        let cancellation = epoch.clone();
        let worker = thread::spawn(move || {
            let log = Logger::new(&home);
            log.write(if development {
                "Started development simulator; real automation disabled"
            } else {
                "Started unarmed"
            });
            let mut adapter = match factory() {
                Ok(adapter) => adapter,
                Err(e) => {
                    shared
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .finish(format!("Automation unavailable: {e}"));
                    return;
                }
            };
            let mut monitor = Monitor::new(home, config, journal, development, log);
            let publish = |view: &View| {
                *shared.lock().unwrap_or_else(|e| e.into_inner()) = view.clone();
            };
            let mut next = Instant::now();
            loop {
                match receiver.recv_timeout(timing.poll) {
                    Ok(Command::Exit) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Ok(Command::Scan) => {
                        monitor.view.scanning = true;
                        publish(&monitor.view);
                        monitor.view.candidates.clear();
                        // Cold Chromium accessibility trees may need a warm-up.
                        for attempt in 0..6 {
                            match adapter.scan() {
                                Ok(targets) if !targets.is_empty() => {
                                    monitor.view.candidates = targets;
                                    break;
                                }
                                Ok(_) => {
                                    monitor.view.result =
                                        "No eligible chat found. Open a Codex chat and refresh."
                                            .into()
                                }
                                Err(e) => {
                                    monitor.view.result = format!("Could not inspect Codex: {e}")
                                }
                            }
                            if attempt == 5 {
                                break;
                            }
                            match receiver.recv_timeout(timing.scan_retry) {
                                Ok(Command::Exit) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                                    return;
                                }
                                Ok(Command::Cancel) => {
                                    monitor.view.finish("Cancelled".into());
                                    break;
                                }
                                Err(mpsc::RecvTimeoutError::Timeout) => {}
                                // UI disables arm/check while scanning. Extra scans are redundant.
                                Ok(_) => break,
                            }
                        }
                        monitor.view.scanning = false;
                        if monitor.view.candidates.is_empty() {
                            let result = monitor.view.result.clone();
                            monitor.log.write(&format!("Window scan failed: {result}"));
                            for line in adapter.take_diagnostics() {
                                monitor.log.write(&format!("  {line}"));
                            }
                        }
                    }
                    Ok(Command::Arm(target, epoch)) => {
                        if cancellation.load(Ordering::SeqCst) == epoch {
                            monitor.view.arm(target);
                            monitor.epoch = epoch;
                            monitor.ready_deadline = None;
                            monitor.log.write("Armed the explicitly selected chat");
                            next = Instant::now();
                        }
                    }
                    Ok(Command::Cancel) => {
                        monitor.view.finish("Monitoring cancelled".into());
                        monitor.log.write("Monitoring cancelled");
                    }
                    Ok(Command::Check) => next = Instant::now(),
                    Ok(Command::Scenario(scenario)) => {
                        adapter.scenario(scenario);
                        next = Instant::now();
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if monitor.view.armed() && Instant::now() >= next {
                    // Publishing Submitting happens immediately before the journaled attempt.
                    monitor.check(adapter.as_mut(), &cancellation, Utc::now(), &publish);
                    let now = Utc::now();
                    let wait = match monitor.view.phase {
                        Phase::Waiting => monitor
                            .view
                            .resume_at
                            .map(|at| (at - now).num_seconds().clamp(1, 30) as u64)
                            .unwrap_or(30),
                        _ => monitor.config.detection_interval_seconds,
                    };
                    next = Instant::now()
                        + if monitor.ready_deadline.is_some() {
                            timing.ready_retry
                        } else {
                            Duration::from_secs(wait)
                        };
                }
                publish(&monitor.view);
            }
            monitor
                .log
                .write("Exited; armed monitoring is not restored on next launch");
        });
        Self {
            sender,
            view,
            epoch,
            worker: Some(worker),
        }
    }
    pub fn snapshot(&self) -> View {
        self.view.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn send(&self, command: Command) {
        let _ = self.sender.send(command);
    }
    pub fn arm(&self, target: Target) {
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.send(Command::Arm(target, epoch));
    }
    pub fn cancel(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.send(Command::Cancel);
    }
    pub fn shutdown(&mut self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.send(Command::Exit);
        if let Some(worker) = self.worker.take() {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !worker.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(25));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Monitor {
    home: PathBuf,
    config: Config,
    journal: Journal,
    development: bool,
    log: Logger,
    view: View,
    epoch: u64,
    ready_deadline: Option<DateTime<Utc>>,
    warning: Option<String>,
    /// Last problem written to the log, so repeated checks do not flood it.
    last_problem: String,
}

impl Monitor {
    fn new(
        home: PathBuf,
        config: Config,
        journal: Journal,
        development: bool,
        log: Logger,
    ) -> Self {
        let mut view = View::default();
        if !journal.last_result.is_empty() {
            view.result = journal.last_result.clone();
        }
        Self {
            home,
            config,
            journal,
            development,
            log,
            view,
            epoch: 0,
            ready_deadline: None,
            warning: None,
            last_problem: String::new(),
        }
    }
    /// Show a problem in the status and log it once per distinct message.
    fn problem(&mut self, status: String) {
        if status != self.last_problem {
            self.log.write(&format!("Problem: {status}"));
            self.last_problem = status.clone();
        }
        self.view.status = status;
    }
    fn finish(&mut self, message: String) {
        self.last_problem.clear();
        self.log.write(&message);
        self.view.finish(message.clone());
        self.journal.last_result = message;
        if let Err(e) = self.journal.save(&self.home) {
            self.view
                .result
                .push_str(&format!(" (Could not save result: {e})"));
        }
    }
    fn check(
        &mut self,
        adapter: &mut dyn Adapter,
        cancellation: &AtomicU64,
        now: DateTime<Utc>,
        publish: &dyn Fn(&View),
    ) {
        if cancellation.load(Ordering::SeqCst) != self.epoch {
            return;
        }
        let Some(target) = self.view.target.clone() else {
            return;
        };
        self.view.last_check = Some(now);
        let inspection = match adapter.inspect(&target) {
            Ok(inspection) => inspection,
            Err(e) => {
                self.problem(format!("Selected chat unavailable: {e}"));
                if self.view.due(now) {
                    self.retry_or_finish(now, "The selected chat did not become available");
                }
                return;
            }
        };
        let Some(warning) = inspection.warning else {
            if self.view.reset.is_some() {
                self.finish("The limit warning is no longer active. No message was sent".into());
            } else {
                self.view.status = "Monitoring for a usage limit".into();
            }
            return;
        };
        if self.warning.as_deref() != Some(warning.as_str()) || self.view.reset.is_none() {
            match parse_reset(&warning, now.with_timezone(&Local)) {
                Ok(Some(reset)) => {
                    if self.journal.attempted(&target, reset.at) && !self.development {
                        self.finish("A resume was already attempted for this chat and reset. No duplicate was sent".into());
                        return;
                    }
                    self.view.observe(reset, self.config.grace_minutes);
                    if self.development {
                        self.view.resume_at = Some(now + ChronoDuration::seconds(8));
                    }
                    self.warning = Some(warning.clone());
                    self.ready_deadline = None;
                    self.log.write(&format!(
                        "Detected supported active limit; resume planned for {}",
                        format_time(self.view.resume_at.unwrap())
                    ));
                }
                Ok(None) => return,
                Err(e) => {
                    self.problem(format!("Needs attention: {e}"));
                    return;
                }
            }
        }
        self.view.status = "Waiting for reset".into();
        if !self.view.due(now) {
            return;
        }
        if inspection.draft || inspection.busy {
            self.retry_or_finish(
                now,
                if inspection.busy {
                    "Chat is still running"
                } else {
                    "Composer contains a draft or is unavailable; your draft was preserved"
                },
            );
            return;
        }
        if cancellation.load(Ordering::SeqCst) != self.epoch {
            return;
        }
        self.view.phase = Phase::Submitting;
        self.view.status = "Submitting once; verifying acceptance".into();
        publish(&self.view);
        self.journal.records.push(Record {
            target: target.clone(),
            reset_at: self.view.reset.as_ref().unwrap().at,
            attempted_at: now,
            outcome: "Attempt started; outcome unknown until verified".into(),
        });
        if let Err(e) = self.journal.save(&self.home) {
            self.finish(format!(
                "Could not record submission intent; nothing was sent: {e}"
            ));
            return;
        }
        self.log.write("Submitting 'continue' to the selected chat");
        let result = adapter
            .submit(&target, &warning, cancellation, self.epoch)
            .unwrap_or_else(|e| e);
        for line in adapter.take_diagnostics() {
            self.log.write(&format!("  {line}"));
        }
        if let Some(record) = self.journal.records.last_mut() {
            record.outcome = result.clone();
        }
        self.finish(result);
    }
    fn retry_or_finish(&mut self, now: DateTime<Utc>, reason: &str) {
        let deadline = *self.ready_deadline.get_or_insert(
            now + ChronoDuration::minutes(i64::from(self.config.composer_retry_minutes)),
        );
        if now >= deadline {
            self.finish(format!(
                "{reason}. Monitoring stopped after the readiness timeout; nothing was sent"
            ));
        } else {
            self.problem(format!(
                "{reason}. Retrying until {}",
                deadline.with_timezone(&Local).format("%H:%M")
            ));
        }
    }
}

#[cfg(test)]
#[path = "tests/engine.rs"]
mod tests;
