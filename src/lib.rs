pub mod automation;
pub mod cli;
pub mod domain;
pub mod engine;
pub mod storage;
pub mod ui;

pub fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

pub const VERSION: &str = concat!("CodexResumer ", env!("CARGO_PKG_VERSION"));
