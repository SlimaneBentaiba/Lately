//! In-app update checker using GitHub Releases.
//!
//! Automatic checks run on a background thread at most once every 24 hours.
//! The last check time and the dismissed version are saved in SQLite.

use crate::db;
use crate::platform;
use reqwest::blocking::Client;
use rusqlite::Connection;
use serde_json::Value;
use std::time::Duration;

/// Public GitHub Releases API endpoint for the latest release.
pub const LATEST_URL: &str =
    "https://api.github.com/repos/SlimaneBentaiba/lately/releases/latest";

/// Version of the running app, from `Cargo.toml`.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Minimum time between automatic checks: 24 hours in seconds.
pub const CHECK_INTERVAL_SECS: i64 = 24 * 60 * 60;

const KEY_LAST_CHECK: &str = "update_last_check";
const KEY_DISMISSED: &str = "update_dismissed_version";

/// A release asset from the GitHub API.
#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
}

/// The fields of a GitHub release that the updater uses.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub html_url: String,
    pub assets: Vec<ReleaseAsset>,
}

/// Target platform used to pick the right release asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateTarget {
    Android,
    Desktop,
}

/// A newer version that the user can download.
#[derive(Clone, Debug, PartialEq)]
pub struct UpdateInfo {
    /// Display version, for example `v0.1.2`.
    pub version: String,
    /// Direct asset URL, or the release page when no asset matches.
    pub url: String,
}

/// UI state shared between the app shell and Settings.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct UpdateUi {
    pub available: Option<UpdateInfo>,
    pub checking: bool,
    pub status: Option<String>,
}

/// Reason a manual check failed, with a short plain-English message.
#[derive(Clone, Debug, PartialEq)]
pub enum CheckError {
    Network,
    RateLimited,
    Http(u16),
    BadBody,
}

impl CheckError {
    pub fn user_message(&self) -> String {
        match self {
            CheckError::Network => {
                "Could not reach GitHub. Check your internet connection and try again.".to_string()
            }
            CheckError::RateLimited => {
                "GitHub is busy right now. Try again in a few minutes.".to_string()
            }
            CheckError::Http(_) | CheckError::BadBody => {
                "Could not check for updates right now. Try again later.".to_string()
            }
        }
    }
}

// ---------- Semver ----------

/// Numeric semver: major, minor, patch, and a pre-release flag.
/// A release (no pre-release suffix) is newer than a pre-release of the same core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Semver {
    major: u64,
    minor: u64,
    patch: u64,
    stable: bool,
}

impl Semver {
    fn key(self) -> (u64, u64, u64, bool) {
        (self.major, self.minor, self.patch, self.stable)
    }
}

/// Parse a version tag such as `v0.11`, `v0.1.2`, `0.1`, or `1.2.3-beta.1`.
/// A missing patch number counts as `.0`, so `v0.11` is `(0, 11, 0)`.
/// Returns `None` when the text is not a valid numeric version.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    parse_semver(text).map(|v| (v.major, v.minor, v.patch))
}

fn parse_semver(text: &str) -> Option<Semver> {
    let t = text.trim();
    let t = t.strip_prefix('v').or_else(|| t.strip_prefix('V')).unwrap_or(t);
    if t.is_empty() {
        return None;
    }
    // Split off build metadata and pre-release suffix.
    let without_build = t.split('+').next().unwrap_or(t);
    let (core, pre) = match without_build.find('-') {
        Some(i) => (&without_build[..i], &without_build[i + 1..]),
        None => (without_build, ""),
    };
    let mut parts = core.split('.');
    let major = parse_num(parts.next()?)?;
    let minor = match parts.next() {
        Some(p) => parse_num(p)?,
        None => 0,
    };
    let patch = match parts.next() {
        Some(p) => parse_num(p)?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(Semver {
        major,
        minor,
        patch,
        stable: pre.is_empty(),
    })
}

fn parse_num(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u64>().ok()
}

/// True when `latest` is a newer numeric semver than `current`.
/// Unparseable versions are never treated as newer.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(a), Some(b)) => a.key() > b.key(),
        _ => false,
    }
}

/// True when two version strings are the same numeric version (for example
/// `v0.1.2` and `0.1.2`).
pub fn same_version(a: &str, b: &str) -> bool {
    match (parse_semver(a), parse_semver(b)) {
        (Some(x), Some(y)) => x.key() == y.key(),
        _ => normalize_tag(a) == normalize_tag(b),
    }
}

/// Normalize a tag for display and storage, for example `0.1.2` -> `v0.1.2`.
pub fn normalize_tag(tag: &str) -> String {
    let t = tag.trim();
    let stripped = t.strip_prefix('v').or_else(|| t.strip_prefix('V')).unwrap_or(t);
    format!("v{stripped}")
}

/// Label for the running app version, for example `v0.1.0`.
pub fn current_version_label() -> String {
    format!("v{CURRENT_VERSION}")
}

// ---------- Release parsing and asset selection ----------

/// Parse the JSON body of the GitHub "latest release" endpoint.
pub fn parse_release(body: &str) -> Result<Release, CheckError> {
    let v: Value = serde_json::from_str(body).map_err(|_| CheckError::BadBody)?;
    let tag = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if tag.is_empty() {
        return Err(CheckError::BadBody);
    }
    let html_url = v
        .get("html_url")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let mut assets = Vec::new();
    if let Some(arr) = v.get("assets").and_then(|x| x.as_array()) {
        for a in arr {
            let name = a
                .get("name")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let url = a
                .get("browser_download_url")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !name.is_empty() && !url.is_empty() {
                assets.push(ReleaseAsset { name, url });
            }
        }
    }
    if html_url.is_empty() && assets.is_empty() {
        return Err(CheckError::BadBody);
    }
    Ok(Release {
        tag,
        html_url,
        assets,
    })
}

/// Pick the download URL for the target platform:
/// `.apk` on Android, `.zip` on desktop. Falls back to the release page.
pub fn select_asset_url(release: &Release, target: UpdateTarget) -> String {
    let ext = match target {
        UpdateTarget::Android => ".apk",
        UpdateTarget::Desktop => ".zip",
    };
    for asset in &release.assets {
        if asset.name.to_lowercase().ends_with(ext) {
            return asset.url.clone();
        }
    }
    release.html_url.clone()
}

/// Target platform of the running build.
pub fn current_target() -> UpdateTarget {
    if platform::IS_ANDROID {
        UpdateTarget::Android
    } else {
        UpdateTarget::Desktop
    }
}

// ---------- Persistence: throttle and dismissed version ----------

/// True when an automatic check is allowed at time `now` (unix seconds).
pub fn should_check(conn: &Connection, now: i64) -> bool {
    match db::setting_get(conn, KEY_LAST_CHECK)
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse::<i64>().ok())
    {
        Some(last) => now.saturating_sub(last) >= CHECK_INTERVAL_SECS && now >= last,
        None => true,
    }
}

/// Save the time of the last automatic check attempt.
pub fn record_check(conn: &Connection, now: i64) -> Result<(), String> {
    db::setting_set(conn, KEY_LAST_CHECK, &now.to_string())
}

/// The version the user dismissed, if any.
pub fn dismissed_version(conn: &Connection) -> Result<Option<String>, String> {
    db::setting_get(conn, KEY_DISMISSED)
}

/// Remember a dismissed version so the banner stays quiet until a newer one.
pub fn dismiss(conn: &Connection, tag: &str) -> Result<(), String> {
    db::setting_set(conn, KEY_DISMISSED, &normalize_tag(tag))
}

/// True when `tag` matches the saved dismissed version.
pub fn is_dismissed(conn: &Connection, tag: &str) -> bool {
    matches!(
        dismissed_version(conn),
        Ok(Some(d)) if same_version(&d, tag)
    )
}

/// Save the dismissed version from UI code (ensures the database is open).
pub fn dismiss_in_db(tag: &str) {
    crate::refresh::ensure_db();
    let _ = db::with_conn(|c| dismiss(c, tag));
}

// ---------- Network ----------

fn fetch_latest() -> Result<Release, CheckError> {
    let client = Client::builder()
        .timeout(Duration::from_secs(12))
        .connect_timeout(Duration::from_secs(6))
        .user_agent(format!("Lately/{CURRENT_VERSION}"))
        .build()
        .map_err(|_| CheckError::Network)?;
    let resp = client
        .get(LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|_| CheckError::Network)?;
    let status = resp.status().as_u16();
    if status == 429 || status == 403 {
        return Err(CheckError::RateLimited);
    }
    if !(200..300).contains(&status) {
        return Err(CheckError::Http(status));
    }
    let body = resp.text().map_err(|_| CheckError::Network)?;
    parse_release(&body)
}

/// Automatic check for app startup. Throttled to once every 24 hours.
/// Returns `None` on no update, a dismissed version, or any error.
/// All errors are silent during automatic checks.
pub fn startup_check() -> Option<UpdateInfo> {
    let allowed = db::with_conn(|c| Ok(should_check(c, db::now()))).unwrap_or(false);
    if !allowed {
        return None;
    }
    // Record the attempt before the request so errors do not cause a retry loop.
    let _ = db::with_conn(|c| record_check(c, db::now()));
    let release = match fetch_latest() {
        Ok(r) => r,
        Err(e) => {
            platform::diag(&format!("updater: auto_check_failed reason={e:?}"));
            return None;
        }
    };
    if !is_newer(&release.tag, CURRENT_VERSION) {
        return None;
    }
    let dismissed = db::with_conn(|c| Ok(is_dismissed(c, &release.tag))).unwrap_or(false);
    if dismissed {
        return None;
    }
    Some(UpdateInfo {
        version: normalize_tag(&release.tag),
        url: select_asset_url(&release, current_target()),
    })
}

/// Manual check from Settings. Saves the check time and returns a plain
/// English error on failure. Ignores the dismissed version.
pub fn manual_check() -> Result<Option<UpdateInfo>, String> {
    let _ = db::with_conn(|c| record_check(c, db::now()));
    let release = fetch_latest().map_err(|e| e.user_message())?;
    if !is_newer(&release.tag, CURRENT_VERSION) {
        return Ok(None);
    }
    Ok(Some(UpdateInfo {
        version: normalize_tag(&release.tag),
        url: select_asset_url(&release, current_target()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_release() -> Release {
        Release {
            tag: "v0.1.3".to_string(),
            html_url: "https://github.com/SlimaneBentaiba/lately/releases/tag/v0.1.3".to_string(),
            assets: vec![
                ReleaseAsset {
                    name: "lately-v0.1.3-android.apk".to_string(),
                    url: "https://example.test/lately-v0.1.3-android.apk".to_string(),
                },
                ReleaseAsset {
                    name: "lately-v0.1.3-android.apk.sha256".to_string(),
                    url: "https://example.test/lately-v0.1.3-android.apk.sha256".to_string(),
                },
                ReleaseAsset {
                    name: "lately-v0.1.3-windows-x64.zip".to_string(),
                    url: "https://example.test/lately-v0.1.3-windows-x64.zip".to_string(),
                },
            ],
        }
    }

    #[test]
    fn semver_compares_numerically() {
        assert!(is_newer("v0.1.2", "0.1.0"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("v0.2.0", "0.1.99"));
        assert!(is_newer("v1.0.0", "0.99.99"));
        assert!(is_newer("0.2", "0.1.9"));
        assert!(is_newer("v0.1.0", "0.1.0-beta"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.2.0", "0.2"));
        assert!(!is_newer("v0.1.0-beta", "0.1.0"));
        assert!(!is_newer("v0.1.9", "0.1.10"));
        assert!(!is_newer("not-a-version", "0.1.0"));
        assert!(!is_newer("v0.1.2", "not-a-version"));
        assert_eq!(parse_version("v0.1.2"), Some((0, 1, 2)));
        assert_eq!(parse_version("1.2.3+abc"), Some((1, 2, 3)));
        assert_eq!(parse_version("v1.2.3-rc.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("v1.x.3"), None);
    }

    #[test]
    fn two_part_release_tags_compare_with_three_part_versions() {
        // Two-part tags like v0.11 mean 0.11.0. Cargo.toml has three parts.
        assert_eq!(parse_version("v0.11"), Some((0, 11, 0)));
        assert_eq!(parse_version("v0.12"), Some((0, 12, 0)));
        assert_eq!(parse_version("v0.22"), Some((0, 22, 0)));
        assert_eq!(parse_version("v1.0"), Some((1, 0, 0)));
        assert_eq!(parse_version("v1.00"), Some((1, 0, 0)));
        // Same version, different spelling.
        assert!(same_version("v0.11", "0.11.0"));
        assert!(same_version("v0.11", "v0.11.0"));
        assert!(same_version("v1.0", "1.0.0"));
        assert!(same_version("v1.00", "1.0.0"));
        // Upgrade chain: v0.11 -> v0.12 -> v0.22 -> v1.0.
        assert!(is_newer("v0.12", "0.11.0"));
        assert!(!is_newer("v0.12", "0.12.0"));
        assert!(is_newer("v0.22", "0.12.0"));
        assert!(!is_newer("v0.22", "0.22.0"));
        assert!(is_newer("v1.0", "0.22.0"));
        assert!(is_newer("v1.00", "0.22.0"));
        assert!(!is_newer("v1.0", "1.0.0"));
        // An older tag is never an update.
        assert!(!is_newer("v0.11", "0.11.0"));
        assert!(!is_newer("v0.11", "0.12.0"));
        assert!(!is_newer("v0.12", "0.22.0"));
        assert!(!is_newer("v0.22", "1.0.0"));
        assert_eq!(normalize_tag("v0.11"), "v0.11");
        assert_eq!(normalize_tag("0.12"), "v0.12");
    }

    #[test]
    fn two_part_tag_release_is_detected_and_keeps_its_spelling() {
        let body = r#"{
            "tag_name": "v0.12",
            "html_url": "https://github.com/SlimaneBentaiba/lately/releases/tag/v0.12",
            "assets": [
                {"name": "lately-v0.12-android.apk", "browser_download_url": "https://example.test/a.apk"},
                {"name": "lately-v0.12-windows-x64.zip", "browser_download_url": "https://example.test/w.zip"}
            ]
        }"#;
        let r = parse_release(body).unwrap();
        assert!(is_newer(&r.tag, "0.11.0"));
        assert_eq!(normalize_tag(&r.tag), "v0.12");
        assert_eq!(
            select_asset_url(&r, UpdateTarget::Android),
            "https://example.test/a.apk"
        );
        assert_eq!(
            select_asset_url(&r, UpdateTarget::Desktop),
            "https://example.test/w.zip"
        );
        // The same release tag as the running version is not an update.
        let same = r#"{
            "tag_name": "v0.11",
            "html_url": "https://github.com/SlimaneBentaiba/lately/releases/tag/v0.11",
            "assets": []
        }"#;
        let r = parse_release(same).unwrap();
        assert!(!is_newer(&r.tag, "0.11.0"));
        assert!(same_version(&r.tag, "0.11.0"));
    }

    #[test]
    fn asset_selection_per_platform() {
        let r = sample_release();
        assert_eq!(
            select_asset_url(&r, UpdateTarget::Android),
            "https://example.test/lately-v0.1.3-android.apk"
        );
        assert_eq!(
            select_asset_url(&r, UpdateTarget::Desktop),
            "https://example.test/lately-v0.1.3-windows-x64.zip"
        );
    }

    #[test]
    fn asset_selection_falls_back_to_release_page() {
        let r = Release {
            tag: "v0.1.3".to_string(),
            html_url: "https://github.com/SlimaneBentaiba/lately/releases/tag/v0.1.3".to_string(),
            assets: vec![ReleaseAsset {
                name: "lately-v0.1.3-android.apk".to_string(),
                url: "https://example.test/lately-v0.1.3-android.apk".to_string(),
            }],
        };
        // No zip asset on desktop: use the release page.
        assert_eq!(select_asset_url(&r, UpdateTarget::Desktop), r.html_url);
        let empty = Release {
            tag: "v0.1.3".to_string(),
            html_url: "https://example.test/release".to_string(),
            assets: Vec::new(),
        };
        assert_eq!(
            select_asset_url(&empty, UpdateTarget::Android),
            "https://example.test/release"
        );
    }

    #[test]
    fn parses_github_release_json() {
        let body = r#"{
            "tag_name": "v0.1.3",
            "html_url": "https://github.com/SlimaneBentaiba/lately/releases/tag/v0.1.3",
            "assets": [
                {"name": "lately-v0.1.3-android.apk", "browser_download_url": "https://example.test/a.apk"},
                {"name": "lately-v0.1.3-windows-x64.zip", "browser_download_url": "https://example.test/w.zip"},
                {"name": "lately-v0.1.3-android.apk.sha256", "browser_download_url": "https://example.test/a.sha256"}
            ]
        }"#;
        let r = parse_release(body).unwrap();
        assert_eq!(r.tag, "v0.1.3");
        assert_eq!(r.assets.len(), 3);
        assert_eq!(
            select_asset_url(&r, UpdateTarget::Android),
            "https://example.test/a.apk"
        );
        assert_eq!(
            select_asset_url(&r, UpdateTarget::Desktop),
            "https://example.test/w.zip"
        );
        assert_eq!(parse_release("not json"), Err(CheckError::BadBody));
        assert_eq!(parse_release("{}"), Err(CheckError::BadBody));
    }

    #[test]
    fn automatic_check_is_throttled_to_24_hours() {
        let conn = db::memory_conn();
        let t = 1_700_000_000i64;
        // Never checked: due.
        assert!(should_check(&conn, t));
        record_check(&conn, t).unwrap();
        // Just under 24 hours: not due.
        assert!(!should_check(&conn, t + CHECK_INTERVAL_SECS - 1));
        // Exactly 24 hours: due.
        assert!(should_check(&conn, t + CHECK_INTERVAL_SECS));
        // Clock moved backwards: do not check again.
        record_check(&conn, t).unwrap();
        assert!(!should_check(&conn, t - 60));
    }

    #[test]
    fn dismissed_version_persists() {
        let conn = db::memory_conn();
        assert!(!is_dismissed(&conn, "v0.1.3"));
        dismiss(&conn, "0.1.3").unwrap();
        assert_eq!(
            dismissed_version(&conn).unwrap().as_deref(),
            Some("v0.1.3")
        );
        assert!(is_dismissed(&conn, "v0.1.3"));
        assert!(is_dismissed(&conn, "0.1.3"));
        // A newer version is not dismissed.
        assert!(!is_dismissed(&conn, "v0.1.4"));
        // Newer dismiss replaces the old one.
        dismiss(&conn, "v0.1.4").unwrap();
        assert!(is_dismissed(&conn, "v0.1.4"));
        assert!(!is_dismissed(&conn, "v0.1.3"));
        assert_eq!(normalize_tag(" 0.2.0 "), "v0.2.0");
        assert_eq!(normalize_tag("v0.2.0"), "v0.2.0");
        // A dismissed two-part tag also matches the three-part version.
        dismiss(&conn, "v0.11").unwrap();
        assert!(is_dismissed(&conn, "v0.11"));
        assert!(is_dismissed(&conn, "0.11.0"));
        assert!(!is_dismissed(&conn, "v0.12"));
    }
}
