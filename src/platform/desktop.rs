//! Desktop (Windows and other non-Android) platform implementation.
//!
//! Windows-only logic and desktop no-op stubs for mobile features live here.

use super::{env_data_dir, BackEvent};
use dioxus::prelude::*;
use std::path::PathBuf;

#[cfg(target_os = "windows")]
#[repr(C)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

#[cfg(target_os = "windows")]
#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: isize,
        attr: u32,
        pv: *const std::ffi::c_void,
        size: u32,
    ) -> i32;
    fn DwmExtendFrameIntoClientArea(hwnd: isize, margins: *const Margins) -> i32;
}

/// How many Home stories show a photo on desktop.
pub const HOME_IMAGES: usize = 10;
/// How many article images desktop downloads per refresh.
pub const IMAGE_DOWNLOADS: usize = 10;

/// Folder for the database and image cache.
pub fn data_dir() -> PathBuf {
    env_data_dir()
}

/// Open a web page in the system browser.
pub fn open_url(url: &str) {
    let _ = open::that(url);
}

/// Match the native window title bar to the active theme.
/// `paper = true` means the Paper theme; `false` means Night.
pub fn apply_system_bars(paper: bool) {
    let window = dioxus::desktop::window();
    window.set_theme(Some(window_theme(paper)));
    #[cfg(target_os = "windows")]
    {
        use dioxus::desktop::tao::platform::windows::WindowExtWindows;
        apply_windows_titlebar(window.hwnd(), paper);
    }
}

/// Set solid Windows caption colors and disable Mica/Acrylic backdrop.
/// Uses DWM attributes directly; unsupported attributes on older Windows
/// versions simply fail and keep the native solid frame.
#[cfg(target_os = "windows")]
fn apply_windows_titlebar(hwnd: isize, paper: bool) {
    use std::ffi::c_void;
    let set_u32 = |attr: u32, value: u32| unsafe {
        DwmSetWindowAttribute(hwnd, attr, &value as *const u32 as *const c_void, 4);
    };
    // COLORREF is 0x00BBGGRR.
    let (caption, text, border) = if paper {
        (0x00A9_D1E3u32, 0x0017_1A1Bu32, 0x0017_1A1Bu32)
    } else {
        (0x0000_0000u32, 0x00DA_E4E8u32, 0x00DA_E4E8u32)
    };
    // Remove any extended glass frame, then request no system backdrop.
    let margins = Margins {
        left: 0,
        right: 0,
        top: 0,
        bottom: 0,
    };
    unsafe {
        DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
    // DWMWA_SYSTEMBACKDROP_TYPE = 38, DWMSBT_NONE = 1 (Windows 11 22H2+).
    set_u32(38, 1);
    // DWMWA_USE_IMMERSIVE_DARK_MODE = 20 (fallback 19 on older builds).
    let dark = if paper { 0u32 } else { 1u32 };
    set_u32(20, dark);
    set_u32(19, dark);
    // DWMWA_BORDER_COLOR = 34, DWMWA_CAPTION_COLOR = 35, DWMWA_TEXT_COLOR = 36.
    set_u32(34, border);
    set_u32(35, caption);
    set_u32(36, text);
}

/// Native window theme for the Paper or Night theme.
pub fn window_theme(paper: bool) -> dioxus::desktop::tao::window::Theme {
    if paper {
        dioxus::desktop::tao::window::Theme::Light
    } else {
        dioxus::desktop::tao::window::Theme::Dark
    }
}

/// Desktop saves the scroll position and starts each new screen at the top.
pub fn navigate_hook(_depth: usize) {
    let _ = document::eval(
        "(window.__latelyScroll = window.__latelyScroll || []).push(window.scrollY); window.scrollTo(0, 0);",
    );
}

/// Desktop back is handled by the shared navigation stack, not by history.
pub fn request_back() -> bool {
    false
}

/// Turns Esc, Alt+Left and the mouse back button into "back" messages.
/// Esc inside a text field only leaves the field, so typed settings are not lost.
const BACK_LISTENER_JS: &str = r#"
window.addEventListener('keydown', function (e) {
  if (e.repeat || e.isComposing) return;
  var el = document.activeElement;
  var typing = el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA');
  if (e.key === 'Escape' && typing) { el.blur(); return; }
  if (e.key === 'Escape' || (e.altKey && e.key === 'ArrowLeft')) {
    e.preventDefault();
    dioxus.send('back');
  }
});
window.addEventListener('mousedown', function (e) { if (e.button === 3) e.preventDefault(); });
window.addEventListener('mouseup', function (e) {
  if (e.button === 3) { e.preventDefault(); dioxus.send('back'); }
});
await new Promise(function () {});
"#;

/// JavaScript that listens for desktop back keys and the mouse back button.
pub fn back_listener_js() -> &'static str {
    BACK_LISTENER_JS
}

/// Convert a back-listener message into a shared back event.
pub fn back_event(value: serde_json::Value) -> Option<BackEvent> {
    if value.is_string() {
        Some(BackEvent::Back)
    } else {
        None
    }
}

/// Desktop measures visible block keys at the moment of the tap. Text comes
/// from Rust state, so a stale DOM observer can never cause an empty result.
const VISIBLE_JS: &str = r#"
(function () {
  var out = [];
  document.querySelectorAll('[data-tblock]').forEach(function (el) {
    var r = el.getBoundingClientRect();
    var shown = Math.min(r.bottom, window.innerHeight) - Math.max(r.top, 0);
    if (r.height > 0 && shown / r.height >= 0.15) {
      out.push(el.getAttribute('data-tblock'));
    }
  });
  window.__latelyArm = window.scrollY;
  return out;
})()
"#;

/// Desktop measures visible text blocks directly at the moment of the tap.
pub fn visible_blocks_js() -> &'static str {
    VISIBLE_JS
}

const DESKTOP_CSS: &str = include_str!("../../assets/desktop.css");

/// Desktop-only stylesheet. Android gets an empty string.
pub fn desktop_css() -> &'static str {
    DESKTOP_CSS
}

/// Give the web view keyboard focus so scroll keys work at once.
pub fn focus_webview() {
    let _ = dioxus::desktop::window().webview.focus();
}

/// Notifications are not available in this version.
pub fn notifications_available() -> bool {
    false
}

/// Desktop no-op for the mobile WorkManager notification hook.
#[allow(dead_code)]
pub fn schedule_news_notification_stub() {}
