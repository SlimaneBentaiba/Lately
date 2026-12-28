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

/// Public GitHub Releases page with all releases.
pub const RELEASES_URL: &str = "https://github.com/SlimaneBentaiba/lately/releases";

/// Max lines of release summary kept for the UI.
pub const SUMMARY_MAX_LINES: usize = 3;

/// Max characters in one summary line.
const SUMMARY_LINE_MAX: usize = 120;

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
    pub body: String,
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
    /// Display version, for example `v0.12`.
    pub version: String,
    /// Direct asset URL, or the release page when no asset matches.
    pub url: String,
    /// Up to three short, plain-text highlights from the release notes.
    pub summary: Vec<String>,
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
    let body = v
        .get("body")
        .and_then(|x| x.as_str())
        .unwrap_or("")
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
        body,
        assets,
    })
}

// ---------- Release summary ----------

fn heading_text(line: &str) -> Option<&str> {
    let t = line.trim();
    for prefix in ["### ", "## ", "# "] {
        if let Some(rest) = t.strip_prefix(prefix) {
            return Some(rest.trim().trim_end_matches('#').trim());
        }
    }
    None
}

fn notes_heading(h: &str) -> bool {
    let h = h.to_lowercase();
    h.contains("what's new")
        || h.contains("whats new")
        || h.contains("highlights")
        || h.contains("changes")
}

fn stop_heading(h: &str) -> bool {
    let h = h.to_lowercase();
    h.contains("download")
        || h.contains("sha-256")
        || h.contains("sha256")
        || h.contains("checksum")
        || h.contains("install")
}

/// Pick up to `max_lines` short, plain-text highlights from a release body.
/// Markdown syntax is removed. Headings, tables, code blocks, images, HTML
/// and checksum lines are skipped. When the body has a "What's New" (or
/// "Highlights"/"Changes") section, only that section is used.
pub fn summary_lines(body: &str, max_lines: usize) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    let lines: Vec<&str> = body.lines().collect();
    // First look for a notes section. The scan must pass earlier headings
    // such as "Downloads" to find it.
    let mut section: Option<(usize, usize)> = None;
    for (i, line) in lines.iter().enumerate() {
        let Some(h) = heading_text(line) else {
            continue;
        };
        if !notes_heading(h) {
            continue;
        }
        let stop = lines
            .iter()
            .enumerate()
            .skip(i + 1)
            .find(|(_, l)| heading_text(l).is_some())
            .map(|(j, _)| j)
            .unwrap_or(lines.len());
        section = Some((i + 1, stop));
        break;
    }
    // No notes section: keep the top of the body, up to a non-notes heading.
    let (start, end) = match section {
        Some((s, e)) => (s, e),
        None => {
            let stop = lines
                .iter()
                .enumerate()
                .find(|(_, l)| heading_text(l).map(stop_heading).unwrap_or(false))
                .map(|(i, _)| i)
                .unwrap_or(lines.len());
            (0, stop)
        }
    };
    let mut out: Vec<String> = Vec::new();
    let mut in_code = false;
    for line in &lines[start..end] {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code || t.is_empty() {
            continue;
        }
        if t.starts_with('#') || t.starts_with('|') || t.starts_with("![") || t.starts_with('<') {
            continue;
        }
        if t.chars().all(|c| matches!(c, '-' | '*' | '_' | '=' | ' ')) {
            continue;
        }
        let clean = clean_markdown_line(t);
        if clean.is_empty() || is_checksum_line(&clean) {
            continue;
        }
        if out.iter().any(|x| x.eq_ignore_ascii_case(&clean)) {
            continue;
        }
        out.push(clean);
        if out.len() >= max_lines {
            break;
        }
    }
    out
}

/// Summary for the UI: at most three concise lines.
pub fn release_summary(body: &str) -> Vec<String> {
    summary_lines(body, SUMMARY_MAX_LINES)
}

/// One-line summary for the update banner.
pub fn banner_line(summary: &[String]) -> String {
    summary
        .first()
        .cloned()
        .unwrap_or_else(|| "A new edition of Lately is ready to download.".to_string())
}

fn clean_markdown_line(line: &str) -> String {
    let mut s = line.trim();
    for prefix in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ ", "• "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
            break;
        }
    }
    if let Some(rest) = strip_numbered_item(s) {
        s = rest;
    }
    let s = strip_links(s);
    let s = s
        .replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "")
        .replace('*', "");
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > SUMMARY_LINE_MAX {
        let cut: String = collapsed.chars().take(SUMMARY_LINE_MAX - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        collapsed
    }
}

fn strip_numbered_item(s: &str) -> Option<&str> {
    let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let rest = &s[digits..];
    let rest = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')'))?;
    if let Some(text) = rest.strip_prefix(' ') {
        Some(text.trim_start())
    } else {
        None
    }
}

/// Replace `[text](url)` with `text`.
fn strip_links(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '[' {
            out.push(c);
            continue;
        }
        let mut text = String::new();
        let mut closed = false;
        for n in chars.by_ref() {
            if n == ']' {
                closed = true;
                break;
            }
            text.push(n);
        }
        if closed && chars.peek() == Some(&'(') {
            chars.next();
            let mut depth = 1usize;
            for n in chars.by_ref() {
                if n == '(' {
                    depth += 1;
                } else if n == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            out.push_str(&text);
        } else if closed {
            out.push('[');
            out.push_str(&text);
            out.push(']');
        } else {
            out.push('[');
            out.push_str(&text);
        }
    }
    out
}

fn is_checksum_line(s: &str) -> bool {
    let token = s.split_whitespace().next().unwrap_or("");
    token.len() >= 32 && token.chars().all(|c| c.is_ascii_hexdigit())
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
        summary: release_summary(&release.body),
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
        summary: release_summary(&release.body),
    }))
}

// ---------- Last checked time ----------

fn last_check_time(conn: &Connection) -> Option<i64> {
    db::setting_get(conn, KEY_LAST_CHECK)
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse::<i64>().ok())
}

/// Human-readable time of the last update check, for example
/// `Today at 14:32` or `Yesterday at 09:05`.
pub fn last_checked_label(conn: &Connection) -> Option<String> {
    let ts = last_check_time(conn)?;
    let when = chrono::DateTime::from_timestamp(ts, 0)?
        .with_timezone(&chrono::Local)
        .naive_local();
    Some(describe_check_time(when, chrono::Local::now().naive_local()))
}

/// Format a check time relative to `now`, without a time zone.
pub fn describe_check_time(when: chrono::NaiveDateTime, now: chrono::NaiveDateTime) -> String {
    use chrono::{Datelike, Timelike};
    let clock = format!("{:02}:{:02}", when.hour(), when.minute());
    let day = when.date();
    let today = now.date();
    if day == today {
        format!("Today at {clock}")
    } else if Some(day) == today.pred_opt() {
        format!("Yesterday at {clock}")
    } else if day.year() == today.year() {
        format!("{} at {clock}", when.format("%b %-d"))
    } else {
        when.format("%b %-d, %Y at %H:%M").to_string()
    }
}

/// Read the last checked time from the database for UI code.
pub fn last_checked_in_db() -> Option<String> {
    crate::refresh::ensure_db();
    db::with_conn(|c| Ok(last_checked_label(c)))
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_release() -> Release {
        Release {
            tag: "v0.1.3".to_string(),
            html_url: "https://github.com/SlimaneBentaiba/lately/releases/tag/v0.1.3".to_string(),
            body: "## What's New\n\n- Faster refresh.\n".to_string(),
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
            body: String::new(),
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
            body: String::new(),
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

    #[test]
    fn release_summary_uses_whats_new_section_without_markdown() {
        let body = "\
## Downloads

| Platform | File |
| --- | --- |
| Android | `Lately-v0.12-android.apk` |

## What's New

- **Special Edition** banner for new releases.
- [Settings](https://example.test/releases) now shows the **last checked** time.
- Fixed `SHA` checksums and other small details.
- A fourth line that must not appear.

## SHA-256

`deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef`
";
        let lines = summary_lines(body, 3);
        assert_eq!(
            lines,
            vec![
                "Special Edition banner for new releases.".to_string(),
                "Settings now shows the last checked time.".to_string(),
                "Fixed SHA checksums and other small details.".to_string(),
            ]
        );
        // The preview helper keeps at most three lines.
        assert_eq!(release_summary(body), lines);
        assert_eq!(banner_line(&lines), "Special Edition banner for new releases.");
        assert_eq!(
            banner_line(&[]),
            "A new edition of Lately is ready to download."
        );
    }

    #[test]
    fn release_summary_falls_back_to_plain_body_lines() {
        let body = "Faster first launch.\n\n1. Cleaner settings.\n\n## Downloads\n\nWindows zip only.\n";
        assert_eq!(
            summary_lines(body, 3),
            vec!["Faster first launch.".to_string(), "Cleaner settings.".to_string()]
        );
        // Checksum lines, images and code blocks are skipped.
        let noisy = "![badge](https://example.test/b.png)\n```\ncode line\n```\n0123456789abcdef0123456789abcdef\nReal change here.\n";
        assert_eq!(summary_lines(noisy, 3), vec!["Real change here.".to_string()]);
        assert!(summary_lines("", 3).is_empty());
        assert!(summary_lines("Something", 0).is_empty());
        // Long lines are cut to a short length.
        let long = "x".repeat(200);
        let cut = summary_lines(&long, 1);
        assert_eq!(cut.len(), 1);
        assert!(cut[0].chars().count() <= SUMMARY_LINE_MAX);
        assert!(cut[0].ends_with('…'));
    }

    #[test]
    fn parse_release_reads_body_and_summary() {
        let body = r###"{
            "tag_name": "v0.12",
            "html_url": "https://github.com/SlimaneBentaiba/lately/releases/tag/v0.12",
            "body": "## What's New\n\n- A cleaner updates screen.\n",
            "assets": []
        }"###;
        let r = parse_release(body).unwrap();
        assert!(r.body.contains("cleaner updates screen"));
        assert_eq!(
            release_summary(&r.body),
            vec!["A cleaner updates screen.".to_string()]
        );
        let no_body = r#"{"tag_name":"v0.12","html_url":"https://example.test/r","assets":[]}"#;
        assert_eq!(parse_release(no_body).unwrap().body, "");
    }

    #[test]
    fn last_checked_label_is_human_readable() {
        use chrono::NaiveDate;
        let now = NaiveDate::from_ymd_opt(2026, 12, 28)
            .unwrap()
            .and_hms_opt(15, 30, 0)
            .unwrap();
        let today = now - chrono::Duration::hours(3);
        assert_eq!(describe_check_time(today, now), "Today at 12:30");
        let yesterday = now - chrono::Duration::days(1);
        assert_eq!(describe_check_time(yesterday, now), "Yesterday at 15:30");
        let older = NaiveDate::from_ymd_opt(2026, 11, 5)
            .unwrap()
            .and_hms_opt(9, 5, 0)
            .unwrap();
        assert_eq!(describe_check_time(older, now), "Nov 5 at 09:05");
        let last_year = NaiveDate::from_ymd_opt(2025, 12, 31)
            .unwrap()
            .and_hms_opt(23, 59, 0)
            .unwrap();
        assert_eq!(
            describe_check_time(last_year, now),
            "Dec 31, 2025 at 23:59"
        );
        // The stored check time is read back and formatted.
        let conn = db::memory_conn();
        assert_eq!(last_checked_label(&conn), None);
        record_check(&conn, 1_700_000_000).unwrap();
        let label = last_checked_label(&conn).unwrap();
        assert!(label.contains(" at "), "unexpected label: {label}");
    }
}
