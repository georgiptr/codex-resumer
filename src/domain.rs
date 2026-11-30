//! Clock-explicit parsing and monitoring decisions. No Windows dependencies.
use chrono::{DateTime, Days, Duration, Local, NaiveTime, TimeZone, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Target {
    pub hwnd: isize,
    pub pid: u32,
    pub process_started: u64,
    pub window_title: String,
    pub document_title: String,
    /// Session-local UIA identity. Never reacquire a chat using its title alone.
    pub runtime_id: Vec<i32>,
}

impl Target {
    pub fn label(&self) -> &str {
        &self.document_title
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reset {
    pub at: DateTime<Utc>,
    pub matched: String,
}

fn reset_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(?:(?:your\s+)?rate\s+limit\s+resets\s+(?:on|at)|try\s+again\s+at)\s+(\d{1,2}:\d{2}(?:\s*[ap]\.?\s*m\.?)?)").unwrap())
}

/// Parse one active warning, resolving local times without guessing through DST.
pub fn parse_reset(text: &str, now: DateTime<Local>) -> Result<Option<Reset>, String> {
    parse_reset_in(text, now, &Local)
}

fn parse_reset_in<Tz: TimeZone>(
    text: &str,
    now: DateTime<Tz>,
    zone: &Tz,
) -> Result<Option<Reset>, String> {
    let mut found: Option<Reset> = None;
    for caps in reset_regex().captures_iter(text) {
        let token = caps[1].replace('.', "").to_uppercase();
        let token: String = token.chars().filter(|c| !c.is_whitespace()).collect();
        let (digits, suffix) = if token.ends_with("AM") || token.ends_with("PM") {
            (&token[..token.len() - 2], Some(&token[token.len() - 2..]))
        } else {
            (token.as_str(), None)
        };
        let (h, m) = digits.split_once(':').ok_or("Invalid reset time")?;
        let mut hour: u32 = h.parse().map_err(|_| "Invalid reset hour")?;
        let minute: u32 = m.parse().map_err(|_| "Invalid reset minute")?;
        if let Some(suffix) = suffix {
            if !(1..=12).contains(&hour) {
                return Err("Invalid 12-hour reset time".into());
            }
            hour %= 12;
            if suffix == "PM" {
                hour += 12;
            }
        }
        let time = NaiveTime::from_hms_opt(hour, minute, 0).ok_or("Invalid reset time")?;
        let mut date = now.date_naive();
        let local = date.and_time(time);
        let mut candidate = zone
            .from_local_datetime(&local)
            .single()
            .ok_or("Reset time is ambiguous or nonexistent because of a daylight-saving change")?;
        if candidate < now && now.clone().signed_duration_since(&candidate) > Duration::hours(18) {
            date = date
                .checked_add_days(Days::new(1))
                .ok_or("Invalid reset date")?;
            candidate = zone
                .from_local_datetime(&date.and_time(time))
                .single()
                .ok_or(
                    "Reset time is ambiguous or nonexistent because of a daylight-saving change",
                )?;
        }
        if candidate < now.clone() - Duration::minutes(2) {
            return Err("The displayed reset time is stale; refusing to guess tomorrow".into());
        }
        if candidate > now.clone() + Duration::hours(6) {
            return Err("Reset is more than six hours away; this may be a different quota".into());
        }
        let result = Reset {
            at: candidate.with_timezone(&Utc),
            matched: caps[0].to_string(),
        };
        if found.as_ref().is_some_and(|r| r.at != result.at) {
            return Err("Conflicting reset times are visible; refusing to guess".into());
        }
        found = Some(result);
    }
    Ok(found)
}

pub fn supported_warning(text: &str) -> bool {
    let lower = text.to_lowercase();
    (lower.contains("usage limit") || lower.contains("rate limit")) && reset_regex().is_match(text)
}

pub fn has_reset_time(text: &str) -> bool {
    reset_regex().is_match(text)
}

pub fn composer_is_empty(value: &str, name: &str) -> bool {
    let value = value.trim();
    value.is_empty()
        || (value == name.trim()
            && matches!(
                name.trim().to_lowercase().as_str(),
                "do anything"
                    | "message codex"
                    | "ask codex"
                    | "send a message"
                    | "work with codex"
            ))
}

/// Characters Chromium/ProseMirror may expose in a rich-text value without
/// being visible text: embedded-object markers, zero-width spaces and joiners.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{FFFC}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}'
    )
}

/// Visible composer text: invisible markers removed, whitespace collapsed and
/// a line equal to the composer's placeholder name ignored.
pub fn visible_composer_text(value: &str, name: &str) -> String {
    let name = name.trim();
    value
        .chars()
        .filter(|c| !invisible(*c))
        .collect::<String>()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && (name.is_empty() || *line != name))
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Privacy-preserving description of a composer value for diagnostics: its
/// shape relative to `expected`, never the text itself.
pub fn describe_composer_value(value: &str, name: &str, expected: &str) -> String {
    let visible = visible_composer_text(value, name);
    let mut special: Vec<String> = value
        .chars()
        .filter(|c| invisible(*c) || (c.is_control() && !matches!(c, '\n' | '\r' | '\t')))
        .map(|c| format!("U+{:04X}", c as u32))
        .collect();
    special.sort();
    special.dedup();
    let relation = if visible == expected {
        "matches"
    } else if visible.is_empty() {
        "empty/placeholder only"
    } else if visible.starts_with(expected) {
        "starts with expected text, then more"
    } else if visible.contains(expected) {
        "contains expected text among other text"
    } else {
        "different text"
    };
    format!(
        "raw {} chars / {} lines, visible {} chars, {relation}, placeholder shown: {}, invisible/control: [{}]",
        value.chars().count(),
        value.lines().count(),
        visible.chars().count(),
        !name.trim().is_empty() && value.lines().any(|l| l.trim() == name.trim()),
        special.join(" ")
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Monitoring,
    Waiting,
    Submitting,
}

#[derive(Clone, Debug)]
pub struct View {
    pub phase: Phase,
    pub target: Option<Target>,
    pub status: String,
    pub last_check: Option<DateTime<Utc>>,
    pub reset: Option<Reset>,
    pub resume_at: Option<DateTime<Utc>>,
    pub result: String,
    pub candidates: Vec<Target>,
    pub scanning: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            target: None,
            status: "Unarmed".into(),
            last_check: None,
            reset: None,
            resume_at: None,
            result: "No resume attempted".into(),
            candidates: vec![],
            scanning: false,
        }
    }
}

impl View {
    pub fn armed(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn arm(&mut self, target: Target) {
        self.phase = Phase::Monitoring;
        self.target = Some(target);
        self.status = "Monitoring for a usage limit".into();
        self.reset = None;
        self.resume_at = None;
        self.last_check = None;
        self.result = "Armed; no submission attempted".into();
    }

    pub fn observe(&mut self, reset: Reset, grace_minutes: u32) {
        self.resume_at = Some(reset.at + Duration::minutes(i64::from(grace_minutes)));
        self.reset = Some(reset);
        self.phase = Phase::Waiting;
        self.status = "Waiting for reset".into();
    }

    pub fn due(&self, now: DateTime<Utc>) -> bool {
        self.phase == Phase::Waiting && self.resume_at.is_some_and(|at| now >= at)
    }

    pub fn finish(&mut self, result: String) {
        self.phase = Phase::Idle;
        self.status = "Unarmed".into();
        self.result = result;
    }
}

pub fn format_time(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S %:z")
        .to_string()
}

#[cfg(test)]
#[path = "tests/domain.rs"]
mod tests;
