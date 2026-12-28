//! Platform-specific glue for Lately.
//!
//! Shared app code lives outside this module. Each platform module exposes
//! the same small interface, so shared code needs no OS `#[cfg]` blocks.

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::*;

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(not(target_os = "android"))]
pub use desktop::*;

/// True for the Android build.
pub const IS_ANDROID: bool = cfg!(target_os = "android");
/// True for Windows and other desktop builds.
pub const IS_DESKTOP: bool = !IS_ANDROID;

/// Event from the platform back handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackEvent {
    /// Android browser history moved to this depth.
    HistoryDepth(usize),
    /// Desktop back key or mouse button.
    Back,
}

/// Shared environment fallback for the app data folder.
pub(crate) fn env_data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("LATELY_DATA_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Ok(d) = std::env::var("APPDATA") {
        if !d.is_empty() {
            return PathBuf::from(d).join("Lately");
        }
    }
    if let Ok(d) = std::env::var("XDG_DATA_HOME") {
        if !d.is_empty() {
            return PathBuf::from(d).join("lately");
        }
    }
    if let Ok(d) = std::env::var("HOME") {
        if !d.is_empty() {
            return PathBuf::from(d).join(".local").join("share").join("lately");
        }
    }
    PathBuf::from("lately-data")
}

/// Folder for cached article images.
pub fn image_cache_dir() -> PathBuf {
    data_dir().join("images")
}

/// Secret-safe diagnostic line. Writes to stderr, to the Android logcat buffer
/// on Android, and appends to `diagnostics.log` in the app data folder.
/// Never pass API keys, headers, or article text to this function.
pub fn diag(msg: &str) {
    eprintln!("[lately] {msg}");
    #[cfg(target_os = "android")]
    android::logcat(msg);
    #[cfg(not(target_os = "android"))]
    {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let dir = data_dir();
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("diagnostics.log"))
        {
            let _ = writeln!(f, "{ts} {msg}");
        }
    }
}
