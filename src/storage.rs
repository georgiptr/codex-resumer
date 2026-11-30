use crate::domain::{Target, format_time};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::PCWSTR;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub detection_interval_seconds: u64,
    pub grace_minutes: u32,
    pub composer_retry_minutes: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            detection_interval_seconds: 300,
            grace_minutes: 2,
            composer_retry_minutes: 10,
        }
    }
}

impl Config {
    pub fn load(home: &Path) -> Result<Self, String> {
        let path = home.join("codexresumer.toml");
        if !path.exists() {
            atomic_write(
                &path,
                toml::to_string_pretty(&Self::default())
                    .map_err(|e| e.to_string())?
                    .as_bytes(),
            )?;
        }
        let cfg: Self = toml::from_str(&fs::read_to_string(path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Invalid settings: {e}"))?;
        if !(5..=3600).contains(&cfg.detection_interval_seconds)
            || cfg.grace_minutes > 30
            || !(1..=60).contains(&cfg.composer_retry_minutes)
        {
            return Err("Settings out of range: detection 5–3600 seconds, grace 0–30 minutes, composer retry 1–60 minutes".into());
        }
        Ok(cfg)
    }
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| e.to_string())?;
    drop(file);
    let source = crate::wide(tmp.as_os_str().to_string_lossy().as_ref());
    let destination = crate::wide(path.as_os_str().to_string_lossy().as_ref());
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| e.to_string())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub target: Target,
    pub reset_at: DateTime<Utc>,
    pub attempted_at: DateTime<Utc>,
    pub outcome: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub records: Vec<Record>,
    pub last_result: String,
}

impl Journal {
    pub fn load(home: &Path) -> Result<Self, String> {
        let path = home.join("state.json");
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                format!("Cannot read submission journal: {e}. Inspect state.json before arming.")
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn save(&self, home: &Path) -> Result<(), String> {
        atomic_write(
            &home.join("state.json"),
            &serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
    }
    pub fn attempted(&self, target: &Target, reset_at: DateTime<Utc>) -> bool {
        self.records
            .iter()
            .any(|r| r.reset_at == reset_at && r.target.document_title == target.document_title)
    }
}

pub struct Logger {
    path: PathBuf,
}
static LOG_LOCK: Mutex<()> = Mutex::new(());
impl Logger {
    pub fn new(home: &Path) -> Self {
        Self {
            path: home.join("codexresumer.log"),
        }
    }
    pub fn write(&self, text: &str) {
        let _lock = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if fs::metadata(&self.path).is_ok_and(|m| m.len() > 1024 * 1024) {
            let backup = self.path.with_extension("log.1");
            // MoveFileEx replaces the previous rotated log without a delete/rename gap.
            let from = crate::wide(&self.path.to_string_lossy());
            let to = crate::wide(&backup.to_string_lossy());
            let _ = unsafe {
                MoveFileExW(
                    PCWSTR(from.as_ptr()),
                    PCWSTR(to.as_ptr()),
                    MOVEFILE_REPLACE_EXISTING,
                )
            };
        }
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(
                file,
                "{} {}",
                format_time(Utc::now()),
                text.replace(['\r', '\n'], " ")
            );
        }
    }
}

#[cfg(test)]
#[path = "tests/storage.rs"]
mod tests;
