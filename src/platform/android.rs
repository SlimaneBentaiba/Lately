//! Android-only platform implementation.
//!
//! All JNI and Android system-bar logic belongs in this file.

use super::{env_data_dir, BackEvent};
use dioxus::prelude::*;
use std::path::PathBuf;

#[cfg(target_os = "android")]
#[link(name = "log")]
extern "C" {
    fn __android_log_write(prio: i32, tag: *const std::os::raw::c_char, text: *const std::os::raw::c_char) -> i32;
}

/// How many Home stories show a photo on Android.
pub const HOME_IMAGES: usize = 1;
/// How many article images Android downloads per refresh.
pub const IMAGE_DOWNLOADS: usize = 3;

/// Folder for the database and image cache: the app's private files directory.
pub fn data_dir() -> PathBuf {
    android_files_dir().unwrap_or_else(env_data_dir)
}

/// Secret-safe logcat writer for startup diagnostics.
pub(crate) fn logcat(msg: &str) {
    use std::ffi::CString;
    use std::os::raw::c_char;
    if let Ok(c) = CString::new(msg.replace('\n', " ")) {
        let tag = b"Lately\0";
        unsafe {
            __android_log_write(4, tag.as_ptr() as *const c_char, c.as_ptr());
        }
    }
}

fn android_files_dir() -> Option<PathBuf> {
    use jni::objects::{JObject, JString};
    use jni::JavaVM;

    let ctx = match std::panic::catch_unwind(|| ndk_context::android_context()) {
        Ok(c) => c,
        Err(_) => return None,
    };
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let context = unsafe { JObject::from_raw(ctx.context() as jni::sys::jobject) };
    let files_dir = match env
        .call_method(&context, "getFilesDir", "()Ljava/io/File;", &[])
        .and_then(|v| v.l())
    {
        Ok(v) if !v.is_null() => v,
        _ => {
            let _ = env.exception_clear();
            return None;
        }
    };
    let path = match env
        .call_method(&files_dir, "getAbsolutePath", "()Ljava/lang/String;", &[])
        .and_then(|v| v.l())
    {
        Ok(v) if !v.is_null() => v,
        _ => {
            let _ = env.exception_clear();
            return None;
        }
    };
    let jpath = JString::from(path);
    let s: String = match env.get_string(&jpath) {
        Ok(s) => s.into(),
        Err(_) => {
            let _ = env.exception_clear();
            return None;
        }
    };
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

/// Open a web page in the system browser with an Android VIEW intent.
/// A JNI or context panic is logged and ignored so it never aborts the app.
pub fn open_url(url: &str) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| open_url_inner(url)));
    if result.is_err() {
        logcat("panic category=jni_panic location=open_url");
    }
}

fn open_url_inner(url: &str) {
    use jni::objects::{JObject, JValue};

    let run = |env: &mut jni::JNIEnv, context: &JObject| -> Option<()> {
        let uri_class = env.find_class("android/net/Uri").ok()?;
        let jurl = env.new_string(url).ok()?;
        let uri = env
            .call_static_method(
                &uri_class,
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&JObject::from(jurl))],
            )
            .ok()?
            .l()
            .ok()?;
        let action = env.new_string("android.intent.action.VIEW").ok()?;
        let intent = env
            .new_object(
                "android/content/Intent",
                "(Ljava/lang/String;Landroid/net/Uri;)V",
                &[
                    JValue::Object(&JObject::from(action)),
                    JValue::Object(&uri),
                ],
            )
            .ok()?;
        // FLAG_ACTIVITY_NEW_TASK = 0x10000000
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(0x1000_0000)],
        )
        .ok()?;
        env.call_method(
            context,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )
        .ok()?;
        Some(())
    };

    let ctx = ndk_context::android_context();
    if let Ok(vm) = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) } {
        if let Ok(mut env) = vm.attach_current_thread() {
            let context = unsafe { JObject::from_raw(ctx.context() as jni::sys::jobject) };
            let _ = run(&mut env, &context);
            let _ = env.exception_clear();
        }
    }
}

/// Match the Android status and navigation bars to the active theme.
/// `paper = true` means the Paper theme; `false` means Night.
/// A JNI or Window panic is logged and ignored so it never aborts the app.
pub fn apply_system_bars(paper: bool) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        apply_system_bars_inner(paper)
    }));
    if result.is_err() {
        logcat("panic category=jni_panic location=apply_system_bars");
    }
}

fn apply_system_bars_inner(paper: bool) {
    use jni::objects::{JObject, JValue};

    let (bg, light_icons): (i32, bool) = if paper {
        (0xFFE3D1A9u32 as i32, false)
    } else {
        (0xFF000000u32 as i32, true)
    };
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }) else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let activity = unsafe { JObject::from_raw(ctx.context() as jni::sys::jobject) };
    let window = match env
        .call_method(&activity, "getWindow", "()Landroid/view/Window;", &[])
        .and_then(|v| v.l())
    {
        Ok(w) if !w.is_null() => w,
        _ => {
            let _ = env.exception_clear();
            return;
        }
    };
    let _ = env.call_method(
        &window,
        "setStatusBarColor",
        "(I)V",
        &[JValue::Int(bg)],
    );
    let _ = env.exception_clear();
    let _ = env.call_method(
        &window,
        "setNavigationBarColor",
        "(I)V",
        &[JValue::Int(bg)],
    );
    let _ = env.exception_clear();
    // Dark icons on Paper, light icons on Night.
    // View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR = 0x2000 (API 23)
    // View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR = 0x10 (API 26)
    if let Ok(decor) = env
        .call_method(&window, "getDecorView", "()Landroid/view/View;", &[])
        .and_then(|v| v.l())
    {
        let mask: i32 = 0x2000 | 0x10;
        if let Ok(vis) = env
            .call_method(&decor, "getSystemUiVisibility", "()I", &[])
            .and_then(|v| v.i())
        {
            let new_vis = if light_icons { vis & !mask } else { vis | mask };
            let _ = env.call_method(
                &decor,
                "setSystemUiVisibility",
                "(I)V",
                &[JValue::Int(new_vis)],
            );
            let _ = env.exception_clear();
        } else {
            let _ = env.exception_clear();
        }
    } else {
        let _ = env.exception_clear();
    }
}

/// Android keeps a browser history entry for each screen so the system back
/// button moves through the app.
pub fn navigate_hook(depth: usize) {
    let _ = document::eval(&format!(
        "try {{ history.pushState({{ lately: {depth} }}, ''); }} catch (e) {{}}"
    ));
}

/// Ask the WebView history to go back. Returns true when Android handled it.
pub fn request_back() -> bool {
    let _ = document::eval(
        "if (history.state && typeof history.state.lately === 'number') { history.back(); }",
    );
    true
}

const BACK_LISTENER_JS: &str = r#"window.addEventListener('popstate', function (e) {
  var s = e.state;
  dioxus.send((s && typeof s.lately === 'number') ? s.lately : 0);
});
await new Promise(function () {});
"#;

/// JavaScript that listens for Android back-button events.
pub fn back_listener_js() -> &'static str {
    BACK_LISTENER_JS
}

/// Convert a back-listener message into a shared back event.
pub fn back_event(value: serde_json::Value) -> Option<BackEvent> {
    value
        .as_u64()
        .map(|depth| BackEvent::HistoryDepth(depth as usize))
}

/// Measure visible article blocks fresh at tap time. It returns only the keys;
/// the text itself comes from Rust state, not from the WebView DOM.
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

/// Android measures visible text block keys directly at the moment of the tap.
pub fn visible_blocks_js() -> &'static str {
    VISIBLE_JS
}

/// Android has no desktop stylesheet to inject.
pub fn desktop_css() -> &'static str {
    ""
}

/// Android needs no desktop webview focus call.
pub fn focus_webview() {}

/// Notifications are not available in this version.
pub fn notifications_available() -> bool {
    false
}

/// Android WorkManager notification scheduling stub.
/// No-op until background notifications are implemented.
#[allow(dead_code)]
pub fn schedule_news_notification_stub() {}
