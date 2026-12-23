mod ai;
mod brief;
mod db;
mod feeds;
mod images;
mod reader;
mod refresh;
mod scoring;
mod settings;
mod settings_ui;
mod shell;
mod translate;

use dioxus::prelude::*;
use reader::ReaderData;
use refresh::{Card, HomeData, SectionCount, SectionData};
use settings::SettingsForm;
use std::collections::HashMap;

const MAIN_CSS: Asset = asset!("/assets/main.css");

/// Desktop-only styles. Compiled out of the Android build.
#[cfg(not(target_os = "android"))]
const DESKTOP_CSS: &str = include_str!("../assets/desktop.css");

/// Pseudo section id used by the desktop Saved page.
#[cfg(not(target_os = "android"))]
const SAVED_ID: i64 = -1;

/// Turns Esc, Alt+Left and the mouse back button into "back" messages.
/// Esc inside a text field only leaves the field, so typed settings are not lost.
#[cfg(not(target_os = "android"))]
const DESKTOP_BACK_JS: &str = r#"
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

const FONT_MASTHEAD: Asset = asset!("/assets/fonts/UnifrakturMaguntia-Book.ttf");
const FONT_HEADLINE: Asset = asset!("/assets/fonts/playfair-display.ttf");
const FONT_TEXT: Asset = asset!("/assets/fonts/STIXTwoText-Regular.ttf");
const FONT_TEXT_SEMIBOLD: Asset = asset!("/assets/fonts/STIXTwoText-SemiBold.ttf");

#[derive(Clone, Copy, PartialEq)]
enum Theme {
    Paper,
    Night,
}

impl Theme {
    fn from_setting(v: Option<&str>) -> Option<Theme> {
        match v {
            Some("paper") => Some(Theme::Paper),
            Some("night") => Some(Theme::Night),
            _ => None,
        }
    }

    fn setting_value(self) -> &'static str {
        match self {
            Theme::Paper => "paper",
            Theme::Night => "night",
        }
    }
}

/// Minimum horizontal/vertical size of a tap target.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const TAP_MIN: i32 = 44;

/// Match the Android status and navigation bars to the active theme.
fn apply_system_bars(theme: Theme) {
    #[cfg(target_os = "android")]
    {
        use jni::objects::{JObject, JValue};

        let (bg, light_icons): (i32, bool) = match theme {
            Theme::Paper => (0xFFE3D1A9u32 as i32, false),
            Theme::Night => (0xFF000000u32 as i32, true),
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
        let _ = TAP_MIN;
    }
    // Desktop: match the native window title bar to the theme.
    #[cfg(not(target_os = "android"))]
    {
        dioxus::desktop::window().set_theme(Some(window_theme(theme)));
    }
}

#[cfg(not(target_os = "android"))]
fn window_theme(theme: Theme) -> dioxus::desktop::tao::window::Theme {
    match theme {
        Theme::Paper => dioxus::desktop::tao::window::Theme::Light,
        Theme::Night => dioxus::desktop::tao::window::Theme::Dark,
    }
}

fn load_theme() -> (Theme, bool) {
    refresh::ensure_db();
    let saved = db::with_conn(|c| db::setting_get(c, "theme"))
        .ok()
        .flatten();
    match Theme::from_setting(saved.as_deref()) {
        Some(t) => (t, true),
        None => (Theme::Paper, false),
    }
}

fn save_theme(theme: Theme) {
    let _ = db::with_conn(|c| db::setting_set(c, "theme", theme.setting_value()));
}

fn toggle_theme(mut theme: Signal<Theme>) {
    let next = match theme() {
        Theme::Paper => Theme::Night,
        Theme::Night => Theme::Paper,
    };
    theme.set(next);
    save_theme(next);
}

#[derive(Clone, PartialEq, Debug)]
enum Screen {
    Home,
    Section(i64),
    Reader(i64),
    Settings,
}

#[derive(Clone, PartialEq, Debug, Default)]
struct TranslateUi {
    active: bool,
    busy: bool,
    error: Option<String>,
    map: HashMap<String, String>,
}

#[derive(Clone, PartialEq, Debug, Default)]
struct SummaryUi {
    open: HashMap<String, bool>,
    busy: HashMap<String, bool>,
    text: HashMap<String, String>,
    error: HashMap<String, String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum BriefJob {
    Home,
    Section(i64),
    Reader(i64),
}

fn main() {
    #[cfg(all(feature = "desktop", not(feature = "mobile")))]
    launch_desktop();
    #[cfg(not(all(feature = "desktop", not(feature = "mobile"))))]
    {
        let cfg = shell::platform_config(shell::index_html());
        dioxus::LaunchBuilder::new().with_cfg(cfg).launch(App);
    }
}

#[cfg(all(feature = "desktop", not(feature = "mobile")))]
fn launch_desktop() {
    use dioxus::desktop::{LogicalSize, WindowBuilder};

    let (theme, saved) = load_theme();
    let window = WindowBuilder::new()
        .with_title("Lately")
        .with_inner_size(LogicalSize::new(1200.0, 760.0))
        .with_min_inner_size(LogicalSize::new(480.0, 560.0))
        // With no saved theme, let the title bar follow Windows until the app decides.
        .with_theme(saved.then(|| window_theme(theme)));
    let cfg = shell::platform_config(shell::index_html()).with_window(window);
    // macOS needs the menu for Cmd+C/V, so only drop it elsewhere.
    #[cfg(not(target_os = "macos"))]
    let cfg = cfg.with_menu(None);
    dioxus::LaunchBuilder::new().with_cfg(cfg).launch(App);
}

/// Return to Home from anywhere (desktop: click on the masthead).
#[cfg(not(target_os = "android"))]
fn go_home(mut trail: Signal<Vec<Screen>>, home: Signal<HomeData, SyncStorage>) {
    let _ = document::eval("window.__latelyScroll = []; window.scrollTo(0, 0);");
    if trail.read().len() > 1 {
        trail.write().truncate(1);
        reload_home(home);
    }
}

// ---------- Feed refresh and navigation ----------

/// Run the feed refresh on a worker thread and store the result in `state`.
fn start_worker(mut state: Signal<HomeData, SyncStorage>) {
    std::thread::spawn(move || {
        let data = refresh::run();
        state.set(data);
    });
}

/// Mark `state` as loading and start a feed refresh. Ignore taps while loading.
fn spawn_refresh(mut state: Signal<HomeData, SyncStorage>) {
    let started = {
        let mut s = state.write();
        if s.loading {
            false
        } else {
            s.loading = true;
            true
        }
    };
    if started {
        start_worker(state);
    }
}

/// Rebuild Home from the local database only.
fn reload_home(mut home: Signal<HomeData, SyncStorage>) {
    if home.read().loading {
        return;
    }
    std::thread::spawn(move || {
        if let Some(data) = refresh::from_db() {
            home.set(data);
        }
    });
}

/// Load the article list of one section.
fn load_section(section_id: i64, name: String, mut section: Signal<SectionData, SyncStorage>) {
    let keep = {
        let s = section.read();
        if s.section_id == section_id {
            s.name.clone()
        } else {
            String::new()
        }
    };
    let title = if name.is_empty() { keep } else { name };
    section.set(SectionData::loading(section_id, title));
    std::thread::spawn(move || {
        let data = refresh::section_data(section_id);
        section.set(data);
    });
}

fn open_section(
    id: i64,
    name: String,
    trail: Signal<Vec<Screen>>,
    section: Signal<SectionData, SyncStorage>,
) {
    navigate(trail, Screen::Section(id));
    load_section(id, name, section);
}

/// Add a screen to the trail. On Android also add a browser history entry so the
/// system back button calls `history.back()`, which sends a popstate event.
fn navigate(mut trail: Signal<Vec<Screen>>, target: Screen) {
    if trail.read().last() == Some(&target) {
        return;
    }
    let depth = {
        let mut t = trail.write();
        t.push(target);
        t.len() - 1
    };
    #[cfg(target_os = "android")]
    {
        let _ = document::eval(&format!(
            "try {{ history.pushState({{ lately: {depth} }}, ''); }} catch (e) {{}}"
        ));
    }
    // Desktop: remember the scroll position and start the new screen at the top.
    #[cfg(not(target_os = "android"))]
    {
        let _ = depth;
        let _ = document::eval(
            "(window.__latelyScroll = window.__latelyScroll || []).push(window.scrollY); window.scrollTo(0, 0);",
        );
    }
}

fn back_pressed(
    trail: Signal<Vec<Screen>>,
    home: Signal<HomeData, SyncStorage>,
    section: Signal<SectionData, SyncStorage>,
) {
    #[cfg(target_os = "android")]
    {
        let _ = (trail, home, section);
        let _ = document::eval(
            "if (history.state && typeof history.state.lately === 'number') { history.back(); }",
        );
    }
    #[cfg(not(target_os = "android"))]
    {
        pop_trail(trail, home, section);
    }
}

#[cfg(not(target_os = "android"))]
fn pop_trail(
    mut trail: Signal<Vec<Screen>>,
    home: Signal<HomeData, SyncStorage>,
    section: Signal<SectionData, SyncStorage>,
) {
    if trail.read().len() <= 1 {
        return;
    }
    trail.write().pop();
    let cur = trail.read().last().cloned().unwrap_or(Screen::Home);
    after_shown(cur, home, section);
    // The short delay lets the previous screen render first.
    let _ = document::eval(
        "var y = (window.__latelyScroll || []).pop() || 0; setTimeout(function () { window.scrollTo(0, y); }, 150);",
    );
}

#[cfg(target_os = "android")]
fn on_history_back(
    depth: usize,
    mut trail: Signal<Vec<Screen>>,
    home: Signal<HomeData, SyncStorage>,
    section: Signal<SectionData, SyncStorage>,
) {
    let want = depth + 1;
    if trail.read().len() > want {
        trail.write().truncate(want);
        let cur = trail.read().last().cloned().unwrap_or(Screen::Home);
        after_shown(cur, home, section);
    }
}

fn after_shown(
    cur: Screen,
    home: Signal<HomeData, SyncStorage>,
    section: Signal<SectionData, SyncStorage>,
) {
    match cur {
        Screen::Home => reload_home(home),
        Screen::Section(id) => load_section(id, String::new(), section),
        Screen::Reader(_) => {}
        Screen::Settings => {}
    }
}

/// Listen for Android back button presses (they arrive as browser popstate events).
fn install_back_listener(
    trail: Signal<Vec<Screen>>,
    home: Signal<HomeData, SyncStorage>,
    section: Signal<SectionData, SyncStorage>,
) {
    #[cfg(target_os = "android")]
    {
        spawn(async move {
            let mut eval = document::eval(
                "window.addEventListener('popstate', function (e) {\
                   var s = e.state;\
                   dioxus.send((s && typeof s.lately === 'number') ? s.lately : 0);\
                 });\
                 await new Promise(function () {});",
            );
            while let Ok(depth) = eval.recv::<usize>().await {
                on_history_back(depth, trail, home, section);
            }
        });
    }
    #[cfg(not(target_os = "android"))]
    {
        spawn(async move {
            let mut eval = document::eval(DESKTOP_BACK_JS);
            while eval.recv::<String>().await.is_ok() {
                pop_trail(trail, home, section);
            }
        });
    }
}

// ---------- Reader ----------

fn open_article(
    id: i64,
    trail: Signal<Vec<Screen>>,
    mut reader_sig: Signal<ReaderData, SyncStorage>,
) {
    navigate(trail, Screen::Reader(id));
    let _ = db::with_conn(|c| db::mark_read(c, id));
    let data = reader::preview(id);
    let needs_fetch = data.loading;
    reader_sig.set(data);
    if needs_fetch {
        std::thread::spawn(move || {
            let res = reader::fetch_and_store(id);
            let mut r = reader_sig.write();
            r.loading = false;
            match res {
                Ok((paragraphs, byline)) => {
                    let fresh_image = reader::preview(id).article.and_then(|a| a.image);
                    if let Some(a) = r.article.as_mut() {
                        a.paragraphs = paragraphs;
                        if byline.is_some() {
                            a.byline = byline;
                        }
                        if fresh_image.is_some() {
                            a.image = fresh_image;
                        }
                    }
                    r.note = None;
                }
                Err(_) => {
                    r.note =
                        Some("Full text is not available. Open the original page.".to_string());
                }
            }
        });
    }
}

fn article_text_for_feedback(id: i64) -> String {
    match db::with_conn(|c| db::article_full(c, id)) {
        Ok(Some(f)) => format!(
            "{} {} {} {}",
            f.title,
            f.excerpt,
            f.section_name,
            f.content.unwrap_or_default()
        ),
        _ => String::new(),
    }
}

fn toggle_save(id: i64, mut reader_sig: Signal<ReaderData, SyncStorage>) {
    let new_saved = {
        let r = reader_sig.read();
        match &r.article {
            Some(a) => !a.saved,
            None => return,
        }
    };
    let _ = db::with_conn(|c| db::set_saved(c, id, new_saved));
    if let Some(a) = reader_sig.write().article.as_mut() {
        a.saved = new_saved;
    }
    if new_saved {
        let text = article_text_for_feedback(id);
        if !text.is_empty() {
            scoring::adjust_for_text(&text, 1.0);
        }
    }
}

fn not_interested(
    id: i64,
    trail: Signal<Vec<Screen>>,
    home: Signal<HomeData, SyncStorage>,
    section: Signal<SectionData, SyncStorage>,
) {
    let text = article_text_for_feedback(id);
    if !text.is_empty() {
        scoring::adjust_for_text(&text, -1.0);
    }
    let _ = db::with_conn(|c| db::mark_read(c, id));
    back_pressed(trail, home, section);
}

// ---------- Briefs and summaries ----------

fn summary_view(ui: &SummaryUi, key: &str) -> (bool, bool, Option<String>, Option<String>) {
    (
        ui.open.get(key).copied().unwrap_or(false),
        ui.busy.get(key).copied().unwrap_or(false),
        ui.text.get(key).cloned(),
        ui.error.get(key).cloned(),
    )
}

fn toggle_brief(ui_key: String, mut summaries: Signal<SummaryUi, SyncStorage>, job: BriefJob) {
    let is_busy = summaries.read().busy.get(&ui_key).copied().unwrap_or(false);
    if is_busy {
        return;
    }
    let is_open = summaries.read().open.get(&ui_key).copied().unwrap_or(false);
    if is_open {
        summaries.write().open.insert(ui_key, false);
        return;
    }
    let has_text = summaries.read().text.contains_key(&ui_key);
    {
        let mut s = summaries.write();
        s.open.insert(ui_key.clone(), true);
        s.error.remove(&ui_key);
        if !has_text {
            s.busy.insert(ui_key.clone(), true);
        }
    }
    if has_text {
        return;
    }
    std::thread::spawn(move || {
        let res = match job {
            BriefJob::Home => brief::brief_home(),
            BriefJob::Section(id) => brief::brief_section(id),
            BriefJob::Reader(id) => brief::reader_summary(id),
        };
        let mut s = summaries.write();
        s.busy.insert(ui_key.clone(), false);
        match res {
            Ok(text) => {
                s.text.insert(ui_key.clone(), text);
                s.error.remove(&ui_key);
            }
            Err(e) => {
                s.error.insert(ui_key.clone(), e);
            }
        }
    });
}

fn brief_box(
    open: bool,
    busy: bool,
    text: Option<String>,
    err: Option<String>,
    extra_class: &str,
) -> Element {
    if !open {
        return rsx! {};
    }
    let class = if extra_class.is_empty() {
        "brief-box".to_string()
    } else {
        format!("brief-box {extra_class}")
    };
    if busy {
        return rsx! { div { class: "{class}", "Writing…" } };
    }
    if let Some(e) = err {
        return rsx! { div { class: "{class} brief-err", "{e}" } };
    }
    if let Some(t) = text {
        return rsx! { div { class: "{class}", "{t}" } };
    }
    rsx! { div { class: "{class}", "Writing…" } }
}

// ---------- Translate button ----------

const BRIDGE_JS: &str = r#"
(function () {
  var visible = new Map();
  window.__latelyVisible = visible;
  window.__latelyArm = null;
  var io = new IntersectionObserver(function (entries) {
    entries.forEach(function (e) {
      var k = e.target.getAttribute('data-tblock');
      if (!k) return;
      if (e.isIntersecting) { visible.set(k, e.target); } else { visible.delete(k); }
    });
  }, { threshold: 0.15 });
  var scan = function () {
    document.querySelectorAll('[data-tblock]').forEach(function (el) {
      if (!el.__latelyObs) { el.__latelyObs = true; io.observe(el); }
    });
  };
  new MutationObserver(scan).observe(document.documentElement, { childList: true, subtree: true });
  scan();
  window.addEventListener('scroll', function () {
    if (window.__latelyArm !== null && Math.abs(window.scrollY - window.__latelyArm) > 90) {
      window.__latelyArm = null;
      dioxus.send('scrolled');
    }
  }, { passive: true });
})();
await new Promise(function () {});
"#;

#[cfg(target_os = "android")]
const VISIBLE_JS: &str = r#"
(function () {
  var out = [];
  var vis = window.__latelyVisible;
  if (vis) {
    vis.forEach(function (el, k) {
      var t = (el.textContent || '').trim();
      if (t) out.push({ key: k, text: t });
    });
  }
  window.__latelyArm = window.scrollY;
  return out;
})()
"#;

/// Desktop: measure the grid at the moment of the tap. Elements can be reused
/// between screens and move on resize, so the observer's list may be stale.
#[cfg(not(target_os = "android"))]
const DESKTOP_VISIBLE_JS: &str = r#"
(function () {
  var out = [];
  document.querySelectorAll('[data-tblock]').forEach(function (el) {
    var r = el.getBoundingClientRect();
    var shown = Math.min(r.bottom, window.innerHeight) - Math.max(r.top, 0);
    var t = (el.textContent || '').trim();
    if (t && r.height > 0 && shown / r.height >= 0.15) {
      out.push({ key: el.getAttribute('data-tblock'), text: t });
    }
  });
  window.__latelyArm = window.scrollY;
  return out;
})()
"#;

const DISARM_JS: &str = "window.__latelyArm = null;";

fn reset_translate(mut ui: Signal<TranslateUi, SyncStorage>) {
    {
        let mut u = ui.write();
        u.active = false;
        u.busy = false;
        u.error = None;
    }
    let _ = document::eval(DISARM_JS);
}

/// Listen for scroll-away events from the page script.
fn install_translate_bridge(ui: Signal<TranslateUi, SyncStorage>) {
    spawn(async move {
        let mut eval = document::eval(BRIDGE_JS);
        while let Ok(msg) = eval.recv::<String>().await {
            if msg == "scrolled" {
                reset_translate(ui);
            }
        }
    });
}

fn translate_toggle(mut ui: Signal<TranslateUi, SyncStorage>) {
    let (active, busy) = {
        let u = ui.read();
        (u.active, u.busy)
    };
    if active || busy {
        reset_translate(ui);
        return;
    }
    {
        let mut u = ui.write();
        u.busy = true;
        u.error = None;
    }
    spawn(async move {
        #[cfg(target_os = "android")]
        let script = VISIBLE_JS;
        #[cfg(not(target_os = "android"))]
        let script = DESKTOP_VISIBLE_JS;
        let res = document::eval(script).join::<serde_json::Value>().await;
        let blocks = match res {
            Ok(v) => translate::blocks_from_json(&v),
            Err(_) => Vec::new(),
        };
        if blocks.is_empty() {
            let mut u = ui.write();
            u.busy = false;
            u.error = Some("Nothing to translate here.".to_string());
            let _ = document::eval(DISARM_JS);
            return;
        }
        let cached = translate::cached(&blocks);
        let missing: Vec<translate::RawBlock> = blocks
            .iter()
            .filter(|b| !cached.contains_key(&b.key))
            .map(|b| translate::RawBlock {
                key: b.key.clone(),
                text: b.text.clone(),
            })
            .collect();
        {
            let mut u = ui.write();
            u.map.extend(cached);
            if missing.is_empty() {
                u.busy = false;
                u.active = true;
                u.error = None;
            }
        }
        if missing.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let res = translate::translate_blocks(&missing);
            let mut u = ui.write();
            u.busy = false;
            match res {
                Ok(map) => {
                    u.map.extend(map);
                    u.active = true;
                    u.error = None;
                }
                Err(e) => {
                    u.error = Some(e);
                }
            }
        });
    });
}

fn block_text(key: &str, english: &str, tr: &TranslateUi) -> (String, &'static str) {
    if tr.active {
        if let Some(ar) = tr.map.get(key) {
            return (ar.clone(), "rtl");
        }
    }
    (english.to_string(), "ltr")
}

// ---------- Screens ----------

fn lead_story(
    card: Card,
    trail: Signal<Vec<Screen>>,
    reader_sig: Signal<ReaderData, SyncStorage>,
    tr: TranslateUi,
) -> Element {
    let id = card.id;
    let image = card.image.clone();
    let hk = format!("a{}:h", card.id);
    let dk = format!("a{}:d", card.id);
    let (title, hdir) = block_text(&hk, &card.title, &tr);
    let (deck, ddir) = block_text(&dk, &card.excerpt, &tr);
    rsx! {
        article {
            class: "lead tappable",
            onclick: move |_| open_article(id, trail, reader_sig),
            div { class: "kicker", "{card.section}" }
            h2 {
                class: "lead-headline",
                "data-tblock": "{hk}",
                dir: "{hdir}",
                lang: if hdir == "rtl" { "ar" } else { "en" },
                "{title}"
            }
            if !card.excerpt.is_empty() {
                p {
                    class: "deck clamp",
                    "data-tblock": "{dk}",
                    dir: "{ddir}",
                    lang: if ddir == "rtl" { "ar" } else { "en" },
                    "{deck}"
                }
            }
            if let Some(src) = image {
                figure { class: "hero-figure",
                    div { class: "hero-frame",
                        img { src: "{src}", alt: "{card.title}", decoding: "async" }
                    }
                    figcaption { class: "photo-credit", "Photo: {card.source}" }
                }
            }
            div { class: "meta", "{card.source} · {card.time_label}" }
        }
    }
}

fn brief_story(
    card: Card,
    trail: Signal<Vec<Screen>>,
    reader_sig: Signal<ReaderData, SyncStorage>,
    tr: TranslateUi,
) -> Element {
    let id = card.id;
    // Home cards carry images on desktop only.
    let image = card.image.clone();
    let hk = format!("a{}:h", card.id);
    let dk = format!("a{}:d", card.id);
    let (title, hdir) = block_text(&hk, &card.title, &tr);
    let (deck, ddir) = block_text(&dk, &card.excerpt, &tr);
    rsx! {
        article {
            class: "brief tappable",
            onclick: move |_| open_article(id, trail, reader_sig),
            if let Some(src) = image {
                figure { class: "hero-figure story-photo",
                    div { class: "hero-frame",
                        img { src: "{src}", alt: "{card.title}", decoding: "async" }
                    }
                    figcaption { class: "photo-credit", "Photo: {card.source}" }
                }
            }
            div { class: "kicker", "{card.section}" }
            h3 {
                class: "brief-headline",
                "data-tblock": "{hk}",
                dir: "{hdir}",
                lang: if hdir == "rtl" { "ar" } else { "en" },
                "{title}"
            }
            if !card.excerpt.is_empty() {
                p {
                    class: "deck clamp",
                    "data-tblock": "{dk}",
                    dir: "{ddir}",
                    lang: if ddir == "rtl" { "ar" } else { "en" },
                    "{deck}"
                }
            }
            div { class: "meta", "{card.source} · {card.time_label}" }
        }
    }
}

fn section_row(
    c: SectionCount,
    trail: Signal<Vec<Screen>>,
    section: Signal<SectionData, SyncStorage>,
) -> Element {
    let id = c.id;
    let name = c.name.clone();
    rsx! {
        li {
            button {
                class: "inside-row inside-btn",
                r#type: "button",
                onclick: move |_| {
                    if id > 0 {
                        open_section(id, name.clone(), trail, section);
                    }
                },
                span { "{c.name}" }
                span { class: "count", "{c.count}" }
            }
        }
    }
}

fn section_page(
    sec: SectionData,
    trail: Signal<Vec<Screen>>,
    reader_sig: Signal<ReaderData, SyncStorage>,
    tr: TranslateUi,
    summaries: Signal<SummaryUi, SyncStorage>,
) -> Element {
    let key = format!("section:{}", sec.section_id);
    let (open, busy, text, err) = summary_view(&summaries(), &key);
    let key_btn = key.clone();
    let section_id = sec.section_id;
    // Only the desktop Saved page has a negative id.
    let is_saved = section_id < 0;
    rsx! {
        main { class: "section-page",
            div { class: "section-head",
                div { class: "kicker", if is_saved { "Lately" } else { "Section" } }
                h2 { class: "section-title", "{sec.name}" }
            }
            if !is_saved {
                div { class: "brief-bar",
                    button {
                        class: "action-btn",
                        r#type: "button",
                        disabled: busy,
                        onclick: move |_| toggle_brief(key_btn.clone(), summaries, BriefJob::Section(section_id)),
                        if open { "Hide brief" } else { "Brief" }
                    }
                }
            }
            {brief_box(open, busy, text, err, "")}
            if sec.loading && sec.cards.is_empty() {
                div { class: "loading", "Loading stories…" }
            } else if sec.cards.is_empty() {
                div { class: "empty",
                    if is_saved { "Nothing saved yet." } else { "No new stories in this section." }
                }
            } else {
                div { class: "briefs section-list",
                    for card in sec.cards.clone() {
                        {brief_story(card, trail, reader_sig, tr.clone())}
                    }
                }
            }
        }
    }
}

fn reader_page(
    rd: ReaderData,
    reader_sig: Signal<ReaderData, SyncStorage>,
    tr: TranslateUi,
    summaries: Signal<SummaryUi, SyncStorage>,
    trail: Signal<Vec<Screen>>,
    home: Signal<HomeData, SyncStorage>,
    section: Signal<SectionData, SyncStorage>,
) -> Element {
    let Some(a) = rd.article.clone() else {
        return rsx! { div { class: "empty", "Article not found." } };
    };
    let a_id = a.id;
    let url = a.url.clone();
    let byline_line = match &a.byline {
        Some(b) => format!("{} · By {} · {}", a.source, b, a.date_label),
        None => format!("{} · {}", a.source, a.date_label),
    };
    let has_text = !a.paragraphs.is_empty();
    let note = rd.note.clone().unwrap_or_else(|| {
        "Full text is not available. Open the original page.".to_string()
    });
    let extra_note = rd.note.clone();

    let hk = format!("a{}:h", a.id);
    let dk = format!("a{}:d", a.id);
    let (title, hdir) = block_text(&hk, &a.title, &tr);
    let (excerpt, edir) = block_text(&dk, &a.excerpt, &tr);
    let mut paras: Vec<(String, String, &'static str)> = Vec::new();
    for (i, p) in a.paragraphs.iter().enumerate() {
        let pk = format!("a{}:p{}", a.id, i);
        let (t, d) = block_text(&pk, p, &tr);
        paras.push((pk, t, d));
    }

    let sum_key = format!("reader:{}", a.id);
    let (sum_open, sum_busy, sum_text, sum_err) = summary_view(&summaries(), &sum_key);
    let sum_key_btn = sum_key.clone();

    rsx! {
        main { class: "reader",
            if let Some(img) = a.image.clone() {
                figure { class: "hero-figure",
                    div { class: "hero-frame",
                        img { src: "{img}", alt: "{a.title}", decoding: "async" }
                    }
                    figcaption { class: "photo-credit", "Photo: {a.source}" }
                }
            }
            div { class: "kicker", "{a.section}" }
            h2 {
                class: "reader-headline",
                "data-tblock": "{hk}",
                dir: "{hdir}",
                lang: if hdir == "rtl" { "ar" } else { "en" },
                "{title}"
            }
            div { class: "reader-byline", "{byline_line}" }
            {brief_box(sum_open, sum_busy, sum_text, sum_err, "reader-summary")}
            if rd.loading {
                div { class: "loading", "Opening article…" }
            } else if has_text {
                div { class: "reader-body", lang: "en",
                    for (pk, pt, pd) in paras {
                        p {
                            "data-tblock": "{pk}",
                            dir: "{pd}",
                            lang: if pd == "rtl" { "ar" } else { "en" },
                            "{pt}"
                        }
                    }
                }
                if let Some(n) = extra_note {
                    div { class: "notice reader-note", "{n}" }
                }
            } else {
                if !a.excerpt.is_empty() {
                    p {
                        class: "deck reader-excerpt",
                        "data-tblock": "{dk}",
                        dir: "{edir}",
                        lang: if edir == "rtl" { "ar" } else { "en" },
                        "{excerpt}"
                    }
                }
                div { class: "notice reader-note", "{note}" }
            }
            div { class: "reader-actions",
                button {
                    class: "action-btn",
                    r#type: "button",
                    onclick: move |_| toggle_save(a_id, reader_sig),
                    if a.saved { "Saved" } else { "Save" }
                }
                button {
                    class: "action-btn",
                    r#type: "button",
                    onclick: move |_| not_interested(a_id, trail, home, section),
                    "Not interested"
                }
                button {
                    class: "action-btn",
                    r#type: "button",
                    disabled: sum_busy,
                    onclick: move |_| toggle_brief(sum_key_btn.clone(), summaries, BriefJob::Reader(a_id)),
                    if sum_open { "Hide summary" } else { "Summarize" }
                }
                button {
                    class: "action-btn",
                    r#type: "button",
                    onclick: move |_| reader::open_url(&url),
                    "Open original"
                }
            }
        }
    }
}

// ---------- Settings ----------

fn test_ai(mut form: Signal<SettingsForm, SyncStorage>) {
    let g = form.read().clone();
    if g.test_busy {
        return;
    }
    let base = g.base_url.trim().to_string();
    let model = g.model.trim().to_string();
    let key = g.api_key.trim().to_string();
    if base.is_empty() || model.is_empty() || key.is_empty() {
        form.write().test_status = Some("Fill base URL, model and API key first.".to_string());
        return;
    }
    {
        let mut f = form.write();
        f.test_busy = true;
        f.test_status = None;
    }
    std::thread::spawn(move || {
        let cfg = ai::AiConfig {
            base_url: base,
            model,
            api_key: key,
        };
        let res = ai::test_connection(&cfg);
        let mut f = form.write();
        f.test_busy = false;
        f.test_status = Some(match res {
            Ok(()) => "Connection OK.".to_string(),
            Err(e) => e.user_message(),
        });
    });
}

fn preset_chip(p: &'static ai::Preset, mut form: Signal<SettingsForm, SyncStorage>) -> Element {
    let id = p.id.to_string();
    let label = p.label;
    let selected = form.read().preset == p.id;
    rsx! {
        button {
            class: if selected { "chip chip-on" } else { "chip" },
            r#type: "button",
            onclick: move |_| {
                let mut g = form.write();
                g.preset = id.clone();
                if let Some((base, model)) = settings::preset_defaults(&id) {
                    if !base.is_empty() {
                        g.base_url = base.to_string();
                    }
                    if !model.is_empty() {
                        g.model = model.to_string();
                    }
                }
            },
            "{label}"
        }
    }
}

fn interest_row(
    idx: usize,
    topic: String,
    weight: String,
    mut form: Signal<SettingsForm, SyncStorage>,
) -> Element {
    rsx! {
        div { class: "interest-row",
            input {
                r#type: "text",
                class: "field-input",
                autocomplete: "off",
                spellcheck: "false",
                aria_label: "Topic or keyword",
                value: "{topic}",
                oninput: move |e| {
                    let mut g = form.write();
                    if let Some(r) = g.interests.get_mut(idx) {
                        r.topic = e.value();
                    }
                }
            }
            input {
                r#type: "number",
                class: "field-input",
                inputmode: "decimal",
                min: "0.1",
                max: "5",
                step: "0.1",
                aria_label: "Weight",
                value: "{weight}",
                oninput: move |e| {
                    let mut g = form.write();
                    if let Some(r) = g.interests.get_mut(idx) {
                        r.weight = e.value();
                    }
                }
            }
            button {
                class: "row-btn",
                r#type: "button",
                aria_label: "Remove interest",
                onclick: move |_| {
                    let mut g = form.write();
                    if idx < g.interests.len() {
                        g.interests.remove(idx);
                    }
                },
                "×"
            }
        }
    }
}

#[component]
fn SettingsScreen() -> Element {
    let mut form = use_signal_sync(SettingsForm::load);
    let f = form();
    rsx! {
        main { class: "settings",
            div { class: "section-head",
                div { class: "kicker", "Lately" }
                h2 { class: "section-title", "Settings" }
            }

            h3 { class: "settings-h", "AI provider" }
            p { class: "settings-note",
                "One key works for any OpenAI-compatible provider. The key stays on this device."
            }
            div { class: "preset-row",
                for p in ai::PRESETS.iter() {
                    {preset_chip(p, form)}
                }
            }
            label { class: "field",
                span { class: "field-label", "Base URL" }
                input {
                    r#type: "url",
                    class: "field-input",
                    autocomplete: "off",
                    spellcheck: "false",
                    value: "{f.base_url}",
                    oninput: move |e| form.write().base_url = e.value(),
                }
            }
            label { class: "field",
                span { class: "field-label", "Model" }
                input {
                    r#type: "text",
                    class: "field-input",
                    autocomplete: "off",
                    spellcheck: "false",
                    value: "{f.model}",
                    oninput: move |e| form.write().model = e.value(),
                }
            }
            label { class: "field",
                span { class: "field-label", "API key" }
                input {
                    r#type: "password",
                    class: "field-input",
                    autocomplete: "off",
                    spellcheck: "false",
                    value: "{f.api_key}",
                    oninput: move |e| form.write().api_key = e.value(),
                }
            }
            label { class: "field",
                span { class: "field-label", "Translation model (optional)" }
                input {
                    r#type: "text",
                    class: "field-input",
                    autocomplete: "off",
                    spellcheck: "false",
                    placeholder: "Same as the model above",
                    value: "{f.translate_model}",
                    oninput: move |e| form.write().translate_model = e.value(),
                }
            }
            div { class: "settings-actions",
                button {
                    class: "action-btn",
                    r#type: "button",
                    disabled: f.test_busy,
                    onclick: move |_| test_ai(form),
                    if f.test_busy { "Testing…" } else { "Test" }
                }
                if let Some(t) = f.test_status.clone() {
                    span { class: "status-text", "{t}" }
                }
            }

            h3 { class: "settings-h", "Interests" }
            p { class: "settings-note",
                "Topics and keywords used to score stories. Higher weight means more important."
            }
            for (idx, row) in f.interests.iter().enumerate() {
                {interest_row(idx, row.topic.clone(), row.weight.clone(), form)}
            }
            div { class: "settings-actions",
                button {
                    class: "action-btn",
                    r#type: "button",
                    onclick: move |_| {
                        form.write().interests.push(settings::InterestRow {
                            topic: String::new(),
                            weight: "1.0".to_string(),
                        });
                    },
                    "Add interest"
                }
            }
            label { class: "field",
                span { class: "field-label", "Worth your interest at score (0 to 10)" }
                input {
                    r#type: "number",
                    class: "field-input",
                    inputmode: "decimal",
                    min: "0",
                    max: "10",
                    step: "0.5",
                    value: "{f.threshold}",
                    oninput: move |e| form.write().threshold = e.value(),
                }
            }

            div { class: "settings-actions",
                button {
                    class: "action-btn",
                    r#type: "button",
                    onclick: move |_| {
                        let g = form();
                        settings::save(&g);
                        form.write().save_status = Some("Saved.".to_string());
                    },
                    "Save settings"
                }
                if let Some(s) = f.save_status.clone() {
                    span { class: "status-text", "{s}" }
                }
            }
        }
    }
}

// ---------- App ----------

#[component]
fn App() -> Element {
    let (initial_theme, saved_theme) = load_theme();
    let mut theme = use_signal(move || initial_theme);
    use_context_provider(|| theme);
    let mut theme_saved = use_signal(move || saved_theme);
    let home = use_signal_sync(HomeData::loading);
    let section = use_signal_sync(|| SectionData::loading(0, String::new()));
    let reader_sig = use_signal_sync(ReaderData::empty);
    let translate_ui = use_signal_sync(TranslateUi::default);
    let summaries = use_signal_sync(SummaryUi::default);
    let trail = use_signal(|| vec![Screen::Home]);
    use_hook(move || start_worker(home));
    use_hook(move || install_back_listener(trail, home, section));
    use_hook(move || install_translate_bridge(translate_ui));
    // On first launch (no saved override), follow the system appearance.
    use_hook(move || {
        if !theme_saved() {
            spawn(async move {
                let dark = document::eval(
                    "!!(window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches)",
                )
                .join::<bool>()
                .await
                .unwrap_or(false);
                if !theme_saved() && dark {
                    theme.set(Theme::Night);
                }
            });
        }
    });
    use_effect(move || {
        let t = theme();
        apply_system_bars(t);
        let bg = match t {
            Theme::Paper => "#E3D1A9",
            Theme::Night => "#000000",
        };
        let _ = document::eval(&format!(
            "try {{ var m = document.querySelector('meta[name=\"theme-color\"]'); if (!m) {{ m = document.createElement('meta'); m.name = 'theme-color'; document.head.appendChild(m); }} m.content = '{bg}'; }} catch (e) {{}}"
        ));
    });
    // Turning off translation when the screen changes.
    use_effect(move || {
        let _ = trail.read();
        reset_translate(translate_ui);
    });

    // Desktop: give the web view keyboard focus so scroll keys work at once.
    #[cfg(not(target_os = "android"))]
    use_hook(|| {
        let _ = dioxus::desktop::window().webview.focus();
    });

    #[cfg(not(target_os = "android"))]
    let desktop_css = DESKTOP_CSS;
    #[cfg(target_os = "android")]
    let desktop_css = "";

    let font_css = format!(
        "@font-face {{ font-family: 'UnifrakturMaguntia'; src: url('{FONT_MASTHEAD}') format('truetype'); font-weight: 400; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Playfair Display'; src: url('{FONT_HEADLINE}') format('truetype'); font-weight: 400 900; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'STIX Two Text'; src: url('{FONT_TEXT}') format('truetype'); font-weight: 400; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'STIX Two Text'; src: url('{FONT_TEXT_SEMIBOLD}') format('truetype'); font-weight: 600; font-style: normal; font-display: swap; }}"
    );

    let screen = trail.read().last().cloned().unwrap_or(Screen::Home);
    let is_home = screen == Screen::Home;
    let show_translate = screen != Screen::Settings;
    let home_data = home();
    let sec_data = section();
    let rd = reader_sig();
    let tr = translate_ui();
    let sums = summaries();
    let current_theme = theme();
    let theme_attr = match current_theme {
        Theme::Paper => "paper",
        Theme::Night => "night",
    };
    let toggle_label = match current_theme {
        Theme::Paper => "Switch to Night mode",
        Theme::Night => "Switch to Paper mode",
    };
    let today = chrono::Local::now()
        .format("%A, %B %-d, %Y")
        .to_string();
    let date_line = if home_data.new_since_visit > 0 {
        format!(
            "{today} · Since your last visit: {} new",
            home_data.new_since_visit
        )
    } else {
        today
    };
    let notice = match (
        &home_data.note,
        home_data.loading && home_data.lead.is_some(),
    ) {
        (Some(n), _) => Some(n.clone()),
        (None, true) => Some("Refreshing…".to_string()),
        _ => None,
    };
    let (brief_open, brief_busy, brief_text, brief_err) = summary_view(&sums, "home");
    let tr_on = tr.active;
    let tr_busy = tr.busy;

    rsx! {
        document::Title { "Lately" }
        document::Meta {
            name: "viewport",
            content: "width=device-width, initial-scale=1.0, viewport-fit=cover",
        }
        style { dangerous_inner_html: "{font_css}" }
        if !desktop_css.is_empty() {
            style { dangerous_inner_html: "{desktop_css}" }
        }

        div { class: "app", "data-theme": "{theme_attr}",
            div { class: "page",
                header { class: "masthead-block",
                    div { class: "masthead-row",
                        if !cfg!(target_os = "android") && !is_home {
                            button {
                                class: "desk-back",
                                r#type: "button",
                                aria_label: "Go back",
                                title: "Back (Esc)",
                                onclick: move |_| back_pressed(trail, home, section),
                                svg {
                                    width: "24",
                                    height: "24",
                                    view_box: "0 0 24 24",
                                    "aria-hidden": "true",
                                    fill: "none",
                                    stroke: "currentColor",
                                    stroke_width: "1.5",
                                    path { d: "M20 12H5M11 6l-6 6 6 6" }
                                }
                            }
                        }
                        h1 { class: "masthead",
                            if cfg!(target_os = "android") {
                                "Lately"
                            } else {
                                button {
                                    class: "masthead-home",
                                    r#type: "button",
                                    title: "Home",
                                    onclick: move |_| {
                                        #[cfg(not(target_os = "android"))]
                                        go_home(trail, home);
                                    },
                                    "Lately"
                                }
                            }
                        }
                        button {
                            class: "theme-toggle",
                            r#type: "button",
                            aria_label: "{toggle_label}",
                            onclick: move |_| {
                                theme_saved.set(true);
                                toggle_theme(theme);
                            },
                            svg {
                                width: "24",
                                height: "24",
                                view_box: "0 0 24 24",
                                "aria-hidden": "true",
                                fill: "none",
                                stroke: "currentColor",
                                stroke_width: "1.5",
                                circle { cx: "12", cy: "12", r: "9" }
                                path { d: "M12 3a9 9 0 0 1 0 18z", fill: "currentColor", stroke: "none" }
                            }
                        }
                    }
                    div { class: "date-row",
                        span { class: "date", "{date_line}" }
                    }
                    div { class: "rule-major" }
                }

                match screen {
                    Screen::Home => rsx! {
                        div { class: "front",
                            main { class: "front-main",
                                if let Some(n) = notice {
                                    div { class: "notice", "{n}" }
                                }
                                div { class: "brief-bar",
                                    button {
                                        class: "action-btn",
                                        r#type: "button",
                                        disabled: brief_busy,
                                        onclick: move |_| toggle_brief("home".to_string(), summaries, BriefJob::Home),
                                        if brief_open { "Hide brief" } else { "Brief" }
                                    }
                                }
                                {brief_box(brief_open, brief_busy, brief_text, brief_err, "")}

                                if let Some(lead) = home_data.lead.clone() {
                                    {lead_story(lead, trail, reader_sig, tr.clone())}

                                    if !home_data.briefs.is_empty() {
                                        div { class: "briefs",
                                            for card in home_data.briefs.clone() {
                                                {brief_story(card, trail, reader_sig, tr.clone())}
                                            }
                                        }
                                    }
                                } else if home_data.loading {
                                    div { class: "loading", "Loading today's edition…" }
                                } else {
                                    div { class: "empty", "No stories yet. Tap Refresh to try again." }
                                }
                            }

                            aside { class: "inside",
                                h2 { class: "inside-title", "Inside" }
                                ul { class: "inside-list",
                                    li {
                                        button {
                                            class: "inside-row inside-btn",
                                            r#type: "button",
                                            onclick: move |_| reload_home(home),
                                            span { "Home" }
                                        }
                                    }
                                    for c in home_data.counts.clone() {
                                        {section_row(c, trail, section)}
                                    }
                                }
                                ul { class: "footer-links",
                                    li {
                                        button {
                                            class: "footer-link",
                                            r#type: "button",
                                            disabled: home_data.loading,
                                            onclick: move |_| spawn_refresh(home),
                                            if home_data.loading { "Refreshing…" } else { "Refresh" }
                                        }
                                    }
                                    li {
                                        if cfg!(target_os = "android") {
                                            a { class: "footer-link", span { "Saved" } }
                                        } else {
                                            button {
                                                class: "footer-link",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    #[cfg(not(target_os = "android"))]
                                                    open_section(SAVED_ID, "Saved".to_string(), trail, section);
                                                },
                                                span { "Saved" }
                                            }
                                        }
                                    }
                                    li {
                                        button {
                                            class: "footer-link",
                                            r#type: "button",
                                            onclick: move |_| navigate(trail, Screen::Settings),
                                            span { "Settings" }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    Screen::Section(_) => { section_page(sec_data, trail, reader_sig, tr.clone(), summaries) },
                    Screen::Reader(_) => { reader_page(rd, reader_sig, tr.clone(), summaries, trail, home, section) },
                    Screen::Settings => rsx! { settings_ui::SettingsScreen {} },
                }
            }

            if show_translate {
                div { class: "tr-wrap",
                    if let Some(err) = tr.error.clone() {
                        span { class: "tr-error", "{err}" }
                    }
                    button {
                        class: if tr_on { "tr-btn tr-on" } else { "tr-btn" },
                        r#type: "button",
                        aria_label: "Translate the visible text to Arabic",
                        onclick: move |_| translate_toggle(translate_ui),
                        if tr_busy { "…" } else { "AR" }
                    }
                }
            }
        }
    }
}
