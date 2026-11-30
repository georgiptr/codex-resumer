//! All COM objects stay on the owning MTA worker. No global keyboard or clipboard.
use crate::domain::{
    Target, composer_is_empty, describe_composer_value, has_reset_time, supported_warning,
    visible_composer_text,
};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Ole::{
    SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BSTR, Interface, PWSTR};

#[derive(Clone, Debug)]
pub struct Inspection {
    pub warning: Option<String>,
    pub draft: bool,
    pub busy: bool,
}

pub trait Adapter {
    fn scan(&mut self) -> Result<Vec<Target>, String>;
    fn inspect(&mut self, target: &Target) -> Result<Inspection, String>;
    /// Called only after the submission journal has been flushed to disk.
    fn submit(
        &mut self,
        target: &Target,
        warning: &str,
        epoch: &AtomicU64,
        expected: u64,
    ) -> Result<String, String>;
    fn scenario(&mut self, _scenario: Scenario) {}
    /// Step-by-step details of the last scan or submission, for the log. Never
    /// contains draft or conversation text.
    fn take_diagnostics(&mut self) -> Vec<String> {
        vec![]
    }
}

const RESUME_TEXT: &str = "continue";

#[derive(Clone, Copy, Debug)]
pub enum Scenario {
    Limit,
    NoLimit,
    Draft,
    Missing,
    Busy,
    Uncertain,
}

pub struct Simulator {
    pub scenario: Scenario,
    warning: String,
}
impl Default for Simulator {
    fn default() -> Self {
        Self {
            scenario: Scenario::Limit,
            warning: format!(
                "You've hit your usage limit. Try again at {}",
                chrono::Local::now().format("%H:%M")
            ),
        }
    }
}
impl Simulator {
    pub fn target() -> Target {
        Target {
            hwnd: 0,
            pid: 0,
            process_started: 0,
            window_title: "Development — Offline".into(),
            document_title: "Synthetic Codex chat".into(),
            runtime_id: vec![0],
        }
    }
}
impl Adapter for Simulator {
    fn scan(&mut self) -> Result<Vec<Target>, String> {
        Ok(vec![Self::target()])
    }
    fn inspect(&mut self, _target: &Target) -> Result<Inspection, String> {
        if matches!(self.scenario, Scenario::Missing) {
            return Err("Simulated: selected chat is unavailable".into());
        }
        Ok(Inspection {
            warning: if matches!(self.scenario, Scenario::NoLimit) {
                None
            } else {
                Some(self.warning.clone())
            },
            draft: matches!(self.scenario, Scenario::Draft),
            busy: matches!(self.scenario, Scenario::Busy),
        })
    }
    fn submit(
        &mut self,
        _target: &Target,
        _warning: &str,
        _epoch: &AtomicU64,
        _expected: u64,
    ) -> Result<String, String> {
        if matches!(self.scenario, Scenario::Uncertain) {
            Err("Simulated uncertain send; no automatic retry".into())
        } else {
            Ok("Simulated resume succeeded. No real Codex chat was accessed".into())
        }
    }
    fn scenario(&mut self, scenario: Scenario) {
        self.scenario = scenario;
        self.warning = format!(
            "You've hit your usage limit. Try again at {}",
            chrono::Local::now().format("%H:%M")
        );
    }
}

struct Apartment;
impl Apartment {
    fn new() -> Result<Self, String> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| e.to_string())?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub struct Uia {
    client: IUIAutomation,
    anchors: Vec<IUIAutomationElement>,
    scan_notes: Vec<String>,
    diagnostics: Vec<String>,
    started: Instant,
    // Drop COM interfaces before uninitializing COM.
    _apartment: Apartment,
}

struct Snapshot {
    target: Target,
    _document: IUIAutomationElement,
    elements: Vec<IUIAutomationElement>,
    inspection: Inspection,
}

fn err(error: windows::core::Error) -> String {
    error.to_string()
}

fn runtime_id(element: &IUIAutomationElement) -> Result<Vec<i32>, String> {
    unsafe {
        let array = element.GetRuntimeId().map_err(err)?;
        if array.is_null() {
            return Err("Chat has no UI Automation identity".into());
        }
        let result = (|| {
            let lower = SafeArrayGetLBound(array, 1).map_err(err)?;
            let upper = SafeArrayGetUBound(array, 1).map_err(err)?;
            if upper < lower || upper - lower > 128 {
                return Err("Invalid UIA identity".into());
            }
            let mut values = vec![];
            for index in lower..=upper {
                let mut value = 0i32;
                SafeArrayGetElement(array, &index, (&mut value as *mut i32).cast()).map_err(err)?;
                values.push(value);
            }
            Ok(values)
        })();
        let _ = SafeArrayDestroy(array);
        result
    }
}

fn process_identity(hwnd: HWND) -> Result<(u32, u64), String> {
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return Err("Selected window is closed".into());
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(err)?;
        let result = (|| {
            let mut path = vec![0u16; 32768];
            let mut size = path.len() as u32;
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(path.as_mut_ptr()),
                &mut size,
            )
            .map_err(err)?;
            let path = String::from_utf16_lossy(&path[..size as usize]).to_lowercase();
            // Do not treat an unrelated ChatGPT installation as Codex.
            if !path.contains("\\openai.codex_") && !path.ends_with("\\codex.exe") {
                return Err("Window does not belong to the Codex desktop app".into());
            }
            let (mut created, mut exited, mut kernel, mut user) = (
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
            );
            GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user)
                .map_err(err)?;
            Ok((
                pid,
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
            ))
        })();
        let _ = CloseHandle(process);
        result
    }
}

impl Uia {
    pub fn new() -> Result<Self, String> {
        let apartment = Apartment::new()?;
        let client: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }
                .map_err(err)?;
        let timeouts: IUIAutomation2 = client.cast().map_err(err)?;
        unsafe {
            timeouts.SetConnectionTimeout(3000).map_err(err)?;
            timeouts.SetTransactionTimeout(3000).map_err(err)?;
        }
        Ok(Self {
            client,
            anchors: vec![],
            scan_notes: vec![],
            diagnostics: vec![],
            started: Instant::now(),
            _apartment: apartment,
        })
    }

    fn descendants(
        &self,
        root: &IUIAutomationElement,
    ) -> Result<Vec<IUIAutomationElement>, String> {
        unsafe {
            let condition = self.client.CreateTrueCondition().map_err(err)?;
            let found = root
                .FindAll(TreeScope_Descendants, &condition)
                .map_err(err)?;
            let length = found.Length().map_err(err)?;
            if length > 15000 {
                return Err("Accessibility document is unexpectedly large".into());
            }
            (0..length)
                .map(|i| found.GetElement(i).map_err(err))
                .collect()
        }
    }

    fn snapshot(&self, hwnd: HWND) -> Result<Snapshot, String> {
        let (pid, process_started) = process_identity(hwnd)?;
        unsafe {
            let root = self.client.ElementFromHandle(hwnd).map_err(err)?;
            let window_title = root.CurrentName().map_err(err)?.to_string();
            let docs: Vec<_> = self
                .descendants(&root)?
                .into_iter()
                .filter(|e| {
                    e.CurrentControlType().ok() == Some(UIA_DocumentControlTypeId)
                        && e.CurrentIsOffscreen().is_ok_and(|b| !b.as_bool())
                })
                .collect();
            if docs.len() != 1 {
                return Err(format!(
                    "Expected one accessible chat document; found {}. Open the chat and try again after a few seconds.",
                    docs.len()
                ));
            }
            let document = docs.into_iter().next().unwrap();
            let title = document.CurrentName().map_err(err)?.to_string();
            if title.trim().is_empty()
                || matches!(
                    title.trim().to_lowercase().as_str(),
                    "chatgpt" | "codex" | "new chat" | "new task"
                )
            {
                return Err("Open a named chat before selecting it".into());
            }
            let target = Target {
                hwnd: hwnd.0 as isize,
                pid,
                process_started,
                window_title,
                document_title: title,
                runtime_id: runtime_id(&document)?,
            };
            let elements = self.descendants(&document)?;
            let warning = self.active_warning(&document, &elements)?;
            let composers = Self::composers(&elements);
            let draft = if composers.len() == 1 {
                Self::draft(&composers[0]).unwrap_or(true)
            } else {
                true
            };
            let busy = elements.iter().any(|e| {
                let name = e
                    .CurrentName()
                    .map(|s| s.to_string().to_lowercase())
                    .unwrap_or_default();
                e.CurrentControlType().ok() == Some(UIA_ButtonControlTypeId)
                    && e.CurrentIsOffscreen().is_ok_and(|b| !b.as_bool())
                    && matches!(
                        name.trim(),
                        "stop" | "stop generating" | "stop response" | "stop streaming"
                    )
            });
            Ok(Snapshot {
                target,
                _document: document,
                elements,
                inspection: Inspection {
                    warning,
                    draft,
                    busy,
                },
            })
        }
    }

    fn validated(&self, target: &Target) -> Result<Snapshot, String> {
        let snapshot = self.snapshot(HWND(target.hwnd as *mut _))?;
        if snapshot.target != *target {
            return Err("Selected chat identity changed or its accessibility document was rebuilt. Return to the original chat, or cancel and select it again.".into());
        }
        Ok(snapshot)
    }

    /// Only accept leaf text inside a live alert/status or explicitly identified
    /// rate-limit banner. Historical conversation text is not an active warning.
    fn active_warning(
        &self,
        document: &IUIAutomationElement,
        elements: &[IUIAutomationElement],
    ) -> Result<Option<String>, String> {
        let mut warnings = BTreeSet::new();
        unsafe {
            let walker = self.client.ControlViewWalker().map_err(err)?;
            for element in elements {
                if element.CurrentControlType().ok() != Some(UIA_TextControlTypeId)
                    || !element.CurrentIsOffscreen().is_ok_and(|b| !b.as_bool())
                {
                    continue;
                }
                let name = element
                    .CurrentName()
                    .map(|n| n.to_string())
                    .unwrap_or_default();
                if !has_reset_time(&name) {
                    continue;
                }
                let mut current = element.clone();
                for _ in 0..10 {
                    if self
                        .client
                        .CompareElements(&current, document)
                        .map_err(err)?
                        .as_bool()
                    {
                        break;
                    }
                    let role = current
                        .CurrentAriaRole()
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    let properties = current
                        .CurrentAriaProperties()
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    let id = current
                        .CurrentAutomationId()
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    let class = current
                        .CurrentClassName()
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    if active_banner(&role, &properties, &id, &class) {
                        if supported_warning(&name) {
                            warnings.insert(name.clone());
                        } else {
                            let banner = self
                                .descendants(&current)?
                                .iter()
                                .filter_map(|e| {
                                    if e.CurrentControlType().ok() == Some(UIA_TextControlTypeId)
                                        && e.CurrentIsOffscreen().is_ok_and(|b| !b.as_bool())
                                    {
                                        e.CurrentName().ok().map(|s| s.to_string())
                                    } else {
                                        None
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            if supported_warning(&banner) {
                                warnings.insert(banner);
                            }
                        }
                        break;
                    }
                    match walker.GetParentElement(&current) {
                        Ok(parent) => current = parent,
                        Err(_) => break,
                    }
                }
            }
        }
        if warnings.is_empty() {
            Ok(None)
        } else {
            Ok(Some(warnings.into_iter().collect::<Vec<_>>().join("\n")))
        }
    }

    fn composers(elements: &[IUIAutomationElement]) -> Vec<IUIAutomationElement> {
        unsafe {
            elements
                .iter()
                .filter(|e| {
                    if e.CurrentControlType().ok() != Some(UIA_EditControlTypeId)
                        || !e.CurrentIsEnabled().is_ok_and(|b| b.as_bool())
                        || !e.CurrentIsOffscreen().is_ok_and(|b| !b.as_bool())
                    {
                        return false;
                    }
                    let id = e
                        .CurrentAutomationId()
                        .map(|s| s.to_string().to_lowercase())
                        .unwrap_or_default();
                    let name = e
                        .CurrentName()
                        .map(|s| s.to_string().to_lowercase())
                        .unwrap_or_default();
                    id.contains("composer")
                        || id.contains("prompt")
                        || matches!(
                            name.trim(),
                            "do anything"
                                | "message"
                                | "prompt"
                                | "message codex"
                                | "ask codex"
                                | "send a message"
                                | "work with codex"
                        )
                })
                .cloned()
                .collect()
        }
    }

    fn draft(composer: &IUIAutomationElement) -> Result<bool, String> {
        unsafe {
            let pattern: IUIAutomationValuePattern = composer
                .GetCurrentPatternAs(UIA_ValuePatternId)
                .map_err(err)?;
            if pattern.CurrentIsReadOnly().map_err(err)?.as_bool() {
                return Err("Composer is read-only".into());
            }
            let value = pattern.CurrentValue().map_err(err)?.to_string();
            let name = composer.CurrentName().map_err(err)?.to_string();
            Ok(!composer_is_empty(&value, &name))
        }
    }

    fn continue_count(snapshot: &Snapshot) -> usize {
        unsafe {
            snapshot
                .elements
                .iter()
                .filter(|e| {
                    e.CurrentControlType().ok() == Some(UIA_TextControlTypeId)
                        && e.CurrentName().is_ok_and(|s| s == RESUME_TEXT)
                })
                .count()
        }
    }

    pub fn diagnostic(&mut self) -> Result<String, String> {
        let mut targets = self.scan()?;
        for _ in 0..5 {
            if !targets.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_secs(5));
            targets = self.scan()?;
        }
        let mut output = format!(
            "Read-only probe: {} eligible Codex window(s). No drafts or conversation text are exported.\n",
            targets.len()
        );
        for note in &self.scan_notes {
            output.push_str(&format!("{note}\n"));
        }
        for target in targets {
            let snapshot = self.validated(&target)?;
            let inspection = snapshot.inspection;
            output.push_str(&format!("Window {} / PID {}\nChat: {}\nDocument identity: {:?}\nRecognized composers: {}\nDraft or composer unavailable: {}\nGenerating: {}\nActive supported warning: {}\n\n", target.hwnd, target.pid, target.document_title, target.runtime_id, Self::composers(&snapshot.elements).len(), inspection.draft, inspection.busy, inspection.warning.is_some()));
            for element in &snapshot.elements {
                unsafe {
                    if element.CurrentControlType().ok() == Some(UIA_EditControlTypeId) {
                        output.push_str(&format!("Edit metadata: name={:?}, id={:?}, class={:?}, enabled={}, offscreen={}, value_pattern={}\n",
                            element.CurrentName().map(|s| s.to_string()).unwrap_or_default(),
                            element.CurrentAutomationId().map(|s| s.to_string()).unwrap_or_default(),
                            element.CurrentClassName().map(|s| s.to_string()).unwrap_or_default(),
                            element.CurrentIsEnabled().is_ok_and(|b| b.as_bool()),
                            element.CurrentIsOffscreen().is_ok_and(|b| b.as_bool()),
                            element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).is_ok()));
                    }
                }
            }
        }
        Ok(output)
    }
}

pub fn active_banner(role: &str, properties: &str, id: &str, class: &str) -> bool {
    matches!(
        role.to_lowercase().as_str(),
        "alert" | "status" | "alertdialog"
    ) || (class.to_lowercase().contains("toast")
        && properties
            .to_lowercase()
            .split(';')
            .any(|s| matches!(s.trim(), "live=assertive" | "live=polite")))
        || [id, class].iter().any(|s| {
            let s = s.to_lowercase();
            [
                "rate-limit",
                "usage-limit",
                "rate_limit",
                "usage_limit",
                "ratelimit",
                "usagelimit",
            ]
            .iter()
            .any(|needle| s.contains(needle))
        })
}

impl Adapter for Uia {
    fn scan(&mut self) -> Result<Vec<Target>, String> {
        unsafe extern "system" fn enumerate(hwnd: HWND, parameter: LPARAM) -> windows::core::BOOL {
            unsafe {
                if IsWindowVisible(hwnd).as_bool() && process_identity(hwnd).is_ok() {
                    (*(parameter.0 as *mut Vec<HWND>)).push(hwnd);
                }
            }
            true.into()
        }
        let mut handles = vec![];
        unsafe {
            EnumWindows(
                Some(enumerate),
                LPARAM((&mut handles as *mut Vec<HWND>) as isize),
            )
        }
        .map_err(err)?;
        let mut targets = vec![];
        self.anchors.clear();
        self.scan_notes.clear();
        for hwnd in handles {
            match self.snapshot(hwnd) {
                Ok(snapshot) => {
                    self.anchors.push(snapshot._document);
                    targets.push(snapshot.target);
                }
                Err(e) => self
                    .scan_notes
                    .push(format!("Window {}: {e}", hwnd.0 as isize)),
            }
        }
        self.diagnostics = self.scan_notes.clone();
        Ok(targets)
    }
    fn inspect(&mut self, target: &Target) -> Result<Inspection, String> {
        Ok(self.validated(target)?.inspection)
    }

    fn submit(
        &mut self,
        target: &Target,
        warning: &str,
        epoch: &AtomicU64,
        expected: u64,
    ) -> Result<String, String> {
        self.diagnostics.clear();
        self.started = Instant::now();
        let result = self.submit_inner(target, warning, epoch, expected);
        match &result {
            Ok(message) => self.note(format!("Finished: {message}")),
            Err(message) => self.note(format!("Failed: {message}")),
        }
        result
    }
    fn take_diagnostics(&mut self) -> Vec<String> {
        std::mem::take(&mut self.diagnostics)
    }
}

/// What the submission loop saw on one pass, compared between passes so the
/// log records only changes.
#[derive(PartialEq, Eq)]
struct Observed {
    composers: usize,
    value: String,
    buttons: String,
}

impl Uia {
    fn note(&mut self, line: String) {
        if self.diagnostics.len() < 60 {
            self.diagnostics
                .push(format!("+{}ms {line}", self.started.elapsed().as_millis()));
        }
    }

    /// On-screen buttons that look send-related, with their state. Names are UI
    /// labels, never conversation text.
    fn button_inventory(elements: &[IUIAutomationElement]) -> String {
        let names: Vec<String> = elements
            .iter()
            .filter_map(|e| unsafe {
                if e.CurrentControlType().ok() != Some(UIA_ButtonControlTypeId)
                    || !e.CurrentIsOffscreen().is_ok_and(|b| !b.as_bool())
                {
                    return None;
                }
                let name = e.CurrentName().map(|n| n.to_string()).unwrap_or_default();
                let lower = name.to_lowercase();
                ["send", "submit", "steer", "queue", "stop"]
                    .iter()
                    .any(|k| lower.contains(k))
                    .then(|| {
                        let enabled = e.CurrentIsEnabled().is_ok_and(|b| b.as_bool());
                        format!("{name:?}{}", if enabled { "" } else { " (disabled)" })
                    })
            })
            .collect();
        if names.is_empty() {
            "none".into()
        } else {
            names.join(", ")
        }
    }

    fn send_buttons(elements: &[IUIAutomationElement]) -> Vec<IUIAutomationElement> {
        elements
            .iter()
            .filter(|e| unsafe {
                if e.CurrentControlType().ok() != Some(UIA_ButtonControlTypeId)
                    || !e.CurrentIsEnabled().is_ok_and(|b| b.as_bool())
                    || !e.CurrentIsOffscreen().is_ok_and(|b| !b.as_bool())
                {
                    return false;
                }
                let name = e
                    .CurrentName()
                    .map(|n| n.to_string().to_lowercase())
                    .unwrap_or_default();
                matches!(
                    name.trim(),
                    "send" | "submit" | "send message" | "submit prompt"
                )
            })
            .cloned()
            .collect()
    }

    /// (value, accessible name) of a composer.
    fn composer_value(composer: &IUIAutomationElement) -> Result<(String, String), String> {
        unsafe {
            let pattern: IUIAutomationValuePattern = composer
                .GetCurrentPatternAs(UIA_ValuePatternId)
                .map_err(err)?;
            Ok((
                pattern.CurrentValue().map_err(err)?.to_string(),
                composer.CurrentName().map_err(err)?.to_string(),
            ))
        }
    }

    fn submit_inner(
        &mut self,
        target: &Target,
        warning: &str,
        epoch: &AtomicU64,
        expected: u64,
    ) -> Result<String, String> {
        let cancelled = || epoch.load(Ordering::SeqCst) != expected;
        if cancelled() {
            return Err("Cancelled before editing the composer".into());
        }
        let snapshot = self.validated(target)?;
        let composers = Self::composers(&snapshot.elements);
        self.note(format!(
            "Before editing: warning unchanged: {}, generating: {}, draft or composer unavailable: {}, composers: {}, buttons: {}",
            snapshot.inspection.warning.as_deref() == Some(warning),
            snapshot.inspection.busy,
            snapshot.inspection.draft,
            composers.len(),
            Self::button_inventory(&snapshot.elements)
        ));
        if snapshot.inspection.warning.as_deref() != Some(warning)
            || snapshot.inspection.busy
            || snapshot.inspection.draft
        {
            return Err("Chat state changed before submission; nothing was sent".into());
        }
        if composers.len() != 1 {
            return Err("Cannot uniquely identify the chat composer".into());
        }
        let before = Self::continue_count(&snapshot);
        let composer = &composers[0];
        if let Ok((value, name)) = Self::composer_value(composer) {
            self.note(format!(
                "Composer {name:?} before editing: {}",
                describe_composer_value(&value, &name, RESUME_TEXT)
            ));
        }
        unsafe {
            let pattern: IUIAutomationValuePattern = composer
                .GetCurrentPatternAs(UIA_ValuePatternId)
                .map_err(err)?;
            if cancelled() || Self::draft(composer)? {
                return Err("Cancelled or a draft appeared; nothing was sent".into());
            }
            pattern
                .SetValue(&BSTR::from(RESUME_TEXT))
                .map_err(|e| format!("Could not write to the composer ({e}); nothing was sent"))?;
        }
        self.note("Wrote the resume text to the composer".into());
        // Setting text may rebuild controls, and Chromium updates the value
        // asynchronously. Re-read with fresh COM objects until the composer
        // visibly holds exactly the resume text and one Send button is enabled.
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut last: Option<Observed> = None;
        loop {
            if cancelled() {
                return Err("Cancelled. 'continue' may remain as an unsent draft".into());
            }
            let fresh = self.validated(target)?;
            if fresh.inspection.warning.as_deref() != Some(warning) {
                return Err(
                    "Limit warning changed after preparing text; submission stopped".into(),
                );
            }
            if fresh.inspection.busy {
                return Err("Chat started running; submission stopped".into());
            }
            let composers = Self::composers(&fresh.elements);
            let value = match composers.as_slice() {
                [composer] => Self::composer_value(composer),
                _ => Err(format!("{} composers recognized", composers.len())),
            };
            let buttons = Self::send_buttons(&fresh.elements);
            let observed = Observed {
                composers: composers.len(),
                value: match &value {
                    Ok((value, name)) => format!(
                        "{name:?}: {}",
                        describe_composer_value(value, name, RESUME_TEXT)
                    ),
                    Err(e) => format!("unreadable ({e})"),
                },
                buttons: Self::button_inventory(&fresh.elements),
            };
            if last.as_ref() != Some(&observed) {
                self.note(format!(
                    "Composers: {}, value {}, buttons: {}",
                    observed.composers, observed.value, observed.buttons
                ));
                last = Some(observed);
            }
            let ready = matches!(&value, Ok((value, name)) if visible_composer_text(value, name) == RESUME_TEXT);
            if ready && buttons.len() == 1 {
                let invoke: IUIAutomationInvokePattern = unsafe {
                    buttons[0]
                        .GetCurrentPatternAs(UIA_InvokePatternId)
                        .map_err(|e| {
                            format!(
                                "Send button cannot be invoked ({e}); prepared text remains unsent"
                            )
                        })?
                };
                if cancelled() {
                    return Err("Cancelled; prepared text remains unsent".into());
                }
                self.note("Invoking the Send button".into());
                // Once Invoke is called, even an HRESULT failure is ambiguous.
                unsafe { invoke.Invoke() }
                    .map_err(|e| format!("Send outcome uncertain ({e}); no automatic retry"))?;
                break;
            }
            if Instant::now() >= deadline {
                return Err(if ready {
                    "No unique accessible Send button. Prepared text remains unsent; no automatic retry".into()
                } else {
                    "Composer did not hold exactly 'continue' within 15 seconds; nothing was sent. Any prepared text remains unsent; no automatic retry".into()
                });
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut last = String::new();
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(500));
            let (state, outcome) = match self.validated(target) {
                Ok(fresh) => {
                    let count = Self::continue_count(&fresh);
                    let outcome = if count > before {
                        Some("Resumed: 'continue' appeared in the conversation")
                    } else if !fresh.inspection.draft && fresh.inspection.busy {
                        // Empty alone is weak evidence; require the chat to start running.
                        Some("Resumed: composer cleared and chat started running")
                    } else {
                        None
                    };
                    (
                        format!(
                            "After Send: 'continue' messages {before}->{count}, generating: {}, draft or composer unavailable: {}, buttons: {}",
                            fresh.inspection.busy,
                            fresh.inspection.draft,
                            Self::button_inventory(&fresh.elements)
                        ),
                        outcome,
                    )
                }
                Err(e) => (format!("After Send: chat unreadable ({e})"), None),
            };
            if state != last {
                self.note(state.clone());
                last = state;
            }
            if let Some(outcome) = outcome {
                return Ok(outcome.into());
            }
        }
        Err(
            "Submission was triggered but acceptance could not be verified. No automatic retry"
                .into(),
        )
    }
}

#[cfg(test)]
#[path = "tests/automation.rs"]
mod tests;
