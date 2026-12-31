mod ai;
mod brief;
mod db;
mod feeds;
mod images;
mod platform;
mod reader;
mod refresh;
mod scoring;
mod selection;
mod settings;
mod settings_ui;
mod shell;
mod translate;
mod updater;

use dioxus::prelude::*;
use reader::ReaderData;
use refresh::{Card, HomeData, SectionCount, SectionData};
use settings::SettingsForm;
use std::collections::HashMap;

/// Pseudo section id used by the desktop Saved page.
const SAVED_ID: i64 = -1;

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

fn load_theme() -> (Theme, bool) {
    refresh::ensure_db();
    let saved = db::with_conn(|c| db::setting_get(c, "theme"))
        .ok()
        .flatten();
    platform::diag("startup: stage=theme_loaded");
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
    /// Incremented on every reset/navigation so a late response is ignored.
    generation: u64,
}

#[derive(Clone, PartialEq, Debug)]
enum SelBubbleContent {
    Loading,
    Done(String),
    Error(String),
}

#[derive(Clone, PartialEq, Debug)]
struct SelBubble {
    text: String,
    placement: selection::BubblePlacement,
    content: SelBubbleContent,
}

#[derive(Clone, PartialEq, Debug, Default)]
struct SelectionUi {
    /// Incremented on every new selection or dismissal so late replies are ignored.
    generation: u64,
    bubble: Option<SelBubble>,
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

static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn main() {
    let _ = START.set(std::time::Instant::now());
    std::panic::set_hook(Box::new(|info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "unknown".to_string());
        // Secret-safe: log the category and source location only, never payloads.
        platform::diag(&format!("panic category=rust_panic location={loc}"));
    }));
    platform::diag("startup: stage=main");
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
        .with_transparent(false)
        .with_background_color((0, 0, 0, 255))
        // With no saved theme, let the title bar follow Windows until the app decides.
        .with_theme(saved.then(|| platform::window_theme(theme == Theme::Paper)));
    let cfg = shell::platform_config(shell::index_html()).with_window(window);
    // macOS needs the menu for Cmd+C/V, so only drop it elsewhere.
    #[cfg(not(target_os = "macos"))]
    let cfg = cfg.with_menu(None);
    dioxus::LaunchBuilder::new().with_cfg(cfg).launch(App);
}

/// Return to Home from anywhere (desktop: click on the masthead).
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

/// Show cached stories at once, then refresh in the background.
fn bootstrap(mut home: Signal<HomeData, SyncStorage>) {
    refresh::ensure_db();
    if let Some(mut cached) = refresh::from_db() {
        cached.loading = true;
        home.set(cached);
    }
    start_worker(home);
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
        // Ignore a late result if the user already moved to another section.
        let mut s = section.write();
        if s.section_id == section_id {
            *s = data;
        }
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
    platform::navigate_hook(depth);
}

fn back_pressed(
    trail: Signal<Vec<Screen>>,
    home: Signal<HomeData, SyncStorage>,
    section: Signal<SectionData, SyncStorage>,
) {
    if platform::request_back() {
        return;
    }
    pop_trail(trail, home, section);
}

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

/// Listen for platform back events: Android popstate or desktop back keys.
fn install_back_listener(
    trail: Signal<Vec<Screen>>,
    home: Signal<HomeData, SyncStorage>,
    section: Signal<SectionData, SyncStorage>,
) {
    spawn(async move {
        let mut eval = document::eval(platform::back_listener_js());
        while let Ok(value) = eval.recv::<serde_json::Value>().await {
            match platform::back_event(value) {
                Some(platform::BackEvent::HistoryDepth(depth)) => {
                    on_history_back(depth, trail, home, section);
                }
                Some(platform::BackEvent::Back) => {
                    pop_trail(trail, home, section);
                }
                None => {}
            }
        }
    });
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
    let needs_refresh = data.stale;
    reader_sig.set(data);
    if needs_fetch || needs_refresh {
        std::thread::spawn(move || {
            let res = reader::fetch_and_store(id);
            let mut r = reader_sig.write();
            // Never apply a late fetch to a different article.
            if r.article.as_ref().map(|a| a.id) != Some(id) {
                return;
            }
            r.loading = false;
            r.stale = false;
            match res {
                Ok((paragraphs, byline)) => {
                    let fresh_image = reader::preview(id).article.and_then(|a| a.image);
                    if let Some(a) = r.article.as_mut() {
                        a.min_read = reader::min_read(&paragraphs.join(" "));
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
                    let empty = r
                        .article
                        .as_ref()
                        .map(|a| a.paragraphs.is_empty())
                        .unwrap_or(true);
                    if empty {
                        r.note = Some(
                            "Full text is not available. Open the original page.".to_string(),
                        );
                    }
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
    tkey: &str,
    tr: TranslateUi,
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
        let (shown, dir) = block_text(tkey, &t, &tr);
        return rsx! {
            div {
                class: "{class}",
                "data-tblock": "{tkey}",
                dir: "{dir}",
                lang: if dir == "rtl" { "ar" } else { "en" },
                "{shown}"
            }
        };
    }
    rsx! { div { class: "{class}", "Writing…" } }
}

fn open_summary_text<'a>(sums: &'a SummaryUi, ui_key: &str) -> Option<&'a str> {
    if !sums.open.get(ui_key).copied().unwrap_or(false) {
        return None;
    }
    sums.text
        .get(ui_key)
        .map(String::as_str)
        .filter(|t| !t.trim().is_empty())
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

const DISARM_JS: &str = "window.__latelyArm = null;";

fn reset_translate(mut ui: Signal<TranslateUi, SyncStorage>) {
    {
        let mut u = ui.write();
        u.active = false;
        u.busy = false;
        u.error = None;
        u.generation = u.generation.wrapping_add(1);
    }
    let _ = document::eval(DISARM_JS);
}

/// Build translation blocks from the Rust-owned screen state. The WebView DOM
/// only supplies which keys are visible; the text never comes from the DOM.
fn blocks_for_screen(
    screen: &Screen,
    home: &HomeData,
    section: &SectionData,
    rd: &ReaderData,
    sums: &SummaryUi,
) -> Vec<translate::RawBlock> {
    let mut out = Vec::new();
    match screen {
        Screen::Home => {
            if let Some(lead) = &home.lead {
                out.extend(translate::card_blocks(lead.id, &lead.title, &lead.excerpt));
            }
            for c in &home.briefs {
                out.extend(translate::card_blocks(c.id, &c.title, &c.excerpt));
            }
            if let Some(t) = open_summary_text(sums, "home") {
                out.extend(translate::summary_blocks("brief:home", t));
            }
        }
        Screen::Section(id) => {
            for c in &section.cards {
                out.extend(translate::card_blocks(c.id, &c.title, &c.excerpt));
            }
            let ui_key = format!("section:{id}");
            if let Some(t) = open_summary_text(sums, &ui_key) {
                let tkey = format!("brief:section:{id}");
                out.extend(translate::summary_blocks(&tkey, t));
            }
        }
        Screen::Reader(_) => {
            if let Some(a) = &rd.article {
                let ui_key = format!("reader:{}", a.id);
                let summary = open_summary_text(sums, &ui_key);
                if rd.loading {
                    // While loading only the headline is rendered.
                    let t = a.title.trim();
                    if !t.is_empty() {
                        out.push(translate::RawBlock {
                            key: format!("a{}:h", a.id),
                            text: t.to_string(),
                        });
                    }
                    if let Some(s) = summary {
                        out.extend(translate::summary_blocks(
                            &format!("a{}:s", a.id),
                            s,
                        ));
                    }
                } else {
                    out.extend(translate::reader_blocks(
                        a.id,
                        &a.title,
                        &a.excerpt,
                        &a.paragraphs,
                        summary,
                    ));
                }
            }
        }
        Screen::Settings => {}
    }
    out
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

fn translate_toggle(
    mut ui: Signal<TranslateUi, SyncStorage>,
    screen: Screen,
    home: HomeData,
    section: SectionData,
    rd: ReaderData,
    sums: SummaryUi,
) {
    let (active, busy) = {
        let u = ui.read();
        (u.active, u.busy)
    };
    if active {
        reset_translate(ui);
        return;
    }
    if !translate::can_start_request(active, busy) {
        // Ignore repeated taps while a request is in flight.
        return;
    }
    let all_blocks = blocks_for_screen(&screen, &home, &section, &rd, &sums);
    if all_blocks.is_empty() {
        let mut u = ui.write();
        u.error = Some("Nothing to translate here.".to_string());
        platform::diag("translate: reason=no_text_blocks_on_screen");
        return;
    }
    let generation = {
        let mut u = ui.write();
        u.busy = true;
        u.error = None;
        u.generation
    };
    spawn(async move {
        let script = platform::visible_blocks_js();
        let res = document::eval(script).join::<serde_json::Value>().await;
        let visible_keys = res
            .ok()
            .map(|v| translate::keys_from_json(&v))
            .unwrap_or_default();
        let (blocks, reason) = translate::choose_blocks(&all_blocks, &visible_keys);
        platform::diag(&format!("translate: reason={reason} blocks={}", blocks.len()));
        if blocks.is_empty() {
            let mut u = ui.write();
            if translate::result_is_current(u.generation, generation) {
                u.busy = false;
                u.error = Some("Nothing to translate here.".to_string());
            }
            return;
        }
        let cached = translate::cached(&blocks);
        let missing: Vec<translate::RawBlock> = blocks
            .iter()
            .filter(|b| !cached.contains_key(&b.key))
            .cloned()
            .collect();
        {
            let mut u = ui.write();
            if !translate::result_is_current(u.generation, generation) {
                return;
            }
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
            if !translate::result_is_current(u.generation, generation) {
                return;
            }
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
    translate::render_block(tr.active, &tr.map, key, english)
}

// ---------- Selection translation ----------

/// Minimal page interop: read the text selection and its rect, detect a
/// double-tap word on touch screens, and report dismissal triggers. All AI
/// requests, caching and state stay in Rust.
const SELECTION_JS: &str = r#"
(function () {
  var hasBubble = false;
  var selTimer = null;
  var dismissTimer = null;
  var armScrollY = 0;
  var lastTapTime = 0;
  var lastTapX = 0;
  var lastTapY = 0;
  var touchStartX = 0;
  var touchStartY = 0;
  var touchMoved = false;
  var DOUBLE_TAP_MS = 380;
  var WORD_CHAR = /[A-Za-z0-9\u00C0-\u02AF\u0600-\u06FF'\u2019-]/;

  function textElement(node) {
    if (!node) return null;
    if (node.nodeType === 3) return node.parentElement;
    return node;
  }

  function insideText(el) {
    if (!el || !el.closest) return false;
    if (el.closest('input, textarea, select, button, .settings, .tr-wrap, .sel-bubble')) return false;
    return !!(el.closest('[data-tblock]') || el.closest('.reader-body') ||
      el.closest('.front-main') || el.closest('.section-list') || el.closest('.brief-box'));
  }

  function sendDismiss() {
    if (!hasBubble) return;
    hasBubble = false;
    dioxus.send({ type: 'dismiss' });
  }

  function sendSelection() {
    var sel = window.getSelection();
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) return false;
    var text = sel.toString().replace(/\s+/g, ' ').trim();
    if (!text) return false;
    var el = textElement(sel.anchorNode);
    if (!insideText(el)) return false;
    var r = sel.getRangeAt(0).getBoundingClientRect();
    if (!r || (r.width <= 0 && r.height <= 0)) return false;
    hasBubble = true;
    armScrollY = window.scrollY;
    dioxus.send({
      type: 'select',
      text: text,
      left: r.left, top: r.top, right: r.right, bottom: r.bottom,
      vw: window.innerWidth, vh: window.innerHeight
    });
    return true;
  }

  function scheduleSelection(delay) {
    if (selTimer) clearTimeout(selTimer);
    selTimer = setTimeout(function () {
      selTimer = null;
      sendSelection();
    }, delay);
  }

  document.addEventListener('selectionchange', function () {
    var sel = window.getSelection();
    if (!sel || sel.isCollapsed || !sel.toString().trim()) {
      if (dismissTimer) clearTimeout(dismissTimer);
      dismissTimer = setTimeout(function () {
        dismissTimer = null;
        var now = window.getSelection();
        if (!now || now.isCollapsed || !now.toString().trim()) sendDismiss();
      }, 220);
      return;
    }
    var el = textElement(sel.anchorNode);
    if (!insideText(el)) return;
    scheduleSelection(260);
  });

  document.addEventListener('mouseup', function (e) {
    if (e.button !== 0) return;
    var sel = window.getSelection();
    if (sel && !sel.isCollapsed && sel.toString().trim()) {
      scheduleSelection(180);
    }
  });

  // A click made while text is selected must not open a story card.
  document.addEventListener('click', function (e) {
    var sel = window.getSelection();
    if (!sel || sel.isCollapsed || !sel.toString().trim()) return;
    var el = textElement(e.target);
    if (insideText(el)) {
      e.preventDefault();
      e.stopPropagation();
    }
  }, true);

  function selectWordAt(x, y) {
    var range = null;
    try {
      if (document.caretRangeFromPoint) {
        range = document.caretRangeFromPoint(x, y);
      } else if (document.caretPositionFromPoint) {
        var pos = document.caretPositionFromPoint(x, y);
        if (pos) {
          range = document.createRange();
          range.setStart(pos.offsetNode, pos.offset);
          range.collapse(true);
        }
      }
    } catch (err) { range = null; }
    if (!range || !range.startContainer || range.startContainer.nodeType !== 3) return false;
    var node = range.startContainer;
    if (!insideText(node.parentElement)) return false;
    var s = node.nodeValue || '';
    var i = range.startOffset;
    if (i > s.length) i = s.length;
    if (i === s.length && i > 0) i--;
    if (!WORD_CHAR.test(s.charAt(i))) return false;
    var a = i;
    var b = i;
    while (a > 0 && WORD_CHAR.test(s.charAt(a - 1))) a--;
    while (b < s.length && WORD_CHAR.test(s.charAt(b))) b++;
    if (b <= a) return false;
    var r = document.createRange();
    r.setStart(node, a);
    r.setEnd(node, b);
    var sel = window.getSelection();
    if (!sel) return false;
    sel.removeAllRanges();
    sel.addRange(r);
    return true;
  }

  document.addEventListener('touchstart', function (e) {
    if (e.touches.length === 1) {
      touchStartX = e.touches[0].clientX;
      touchStartY = e.touches[0].clientY;
      touchMoved = false;
      var sel = window.getSelection();
      var hasSel = sel && !sel.isCollapsed && sel.toString().trim();
      if (hasBubble && !hasSel) sendDismiss();
    } else if (e.touches.length > 1) {
      // A pinch gesture must not trigger word selection.
      lastTapTime = 0;
      touchMoved = true;
      var cur = window.getSelection();
      if (cur && cur.removeAllRanges) cur.removeAllRanges();
      sendDismiss();
    }
  }, { passive: true });

  document.addEventListener('touchmove', function (e) {
    if (e.touches.length === 1) {
      var dx = e.touches[0].clientX - touchStartX;
      var dy = e.touches[0].clientY - touchStartY;
      if (dx * dx + dy * dy > 144) touchMoved = true;
    } else {
      touchMoved = true;
    }
    if (hasBubble) {
      var sel = window.getSelection();
      if (!sel || sel.isCollapsed || !sel.toString().trim()) sendDismiss();
    }
  }, { passive: true });

  document.addEventListener('touchend', function (e) {
    if (e.changedTouches.length !== 1 || e.touches.length > 0) return;
    if (touchMoved) { lastTapTime = 0; return; }
    var t = e.changedTouches[0];
    var now = Date.now();
    var dx = t.clientX - lastTapX;
    var dy = t.clientY - lastTapY;
    if (lastTapTime && now - lastTapTime < DOUBLE_TAP_MS && dx * dx + dy * dy < 576) {
      lastTapTime = 0;
      var el = textElement(e.target);
      if (insideText(el) && selectWordAt(t.clientX, t.clientY)) {
        scheduleSelection(20);
      }
    } else {
      lastTapTime = now;
      lastTapX = t.clientX;
      lastTapY = t.clientY;
    }
  }, { passive: true });

  document.addEventListener('mousedown', function (e) {
    if (e.button !== 0 || !hasBubble) return;
    var el = textElement(e.target);
    if (!insideText(el)) sendDismiss();
  });

  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape' && hasBubble) sendDismiss();
  });

  window.addEventListener('scroll', function () {
    if (hasBubble && Math.abs(window.scrollY - armScrollY) > 24) {
      sendDismiss();
    }
  }, { passive: true });
})();
await new Promise(function () {});
"#;

fn dismiss_selection(mut ui: Signal<SelectionUi, SyncStorage>) {
    let mut u = ui.write();
    if u.bubble.is_none() {
        return;
    }
    u.generation = u.generation.wrapping_add(1);
    u.bubble = None;
}

fn handle_selection(
    text: String,
    rect: selection::SelectionRect,
    mut ui: Signal<SelectionUi, SyncStorage>,
) {
    let normalized = selection::normalize_selection(&text);
    let capped = selection::truncate_selection(&normalized, selection::MAX_SELECTION_CHARS);
    if capped.is_empty() {
        return;
    }
    {
        let u = ui.read();
        if let Some(b) = &u.bubble {
            if b.text == capped && !matches!(b.content, SelBubbleContent::Error(_)) {
                return;
            }
        }
    }
    let placement = selection::bubble_placement(&rect, capped.chars().count());
    let cached = selection::cached_translation(&capped);
    let is_cached = cached.is_some();
    let generation = {
        let mut u = ui.write();
        u.generation = u.generation.wrapping_add(1);
        let content = match cached {
            Some(t) => SelBubbleContent::Done(t),
            None => SelBubbleContent::Loading,
        };
        u.bubble = Some(SelBubble {
            text: capped.clone(),
            placement,
            content,
        });
        u.generation
    };
    if is_cached {
        return;
    }
    std::thread::spawn(move || {
        let res = selection::translate_selection(&capped);
        let mut u = ui.write();
        if !selection::selection_result_is_current(u.generation, generation) {
            return;
        }
        let Some(b) = u.bubble.as_mut() else {
            return;
        };
        if b.text != capped {
            return;
        }
        b.content = match res {
            Ok(t) => SelBubbleContent::Done(t),
            Err(e) => SelBubbleContent::Error(e),
        };
    });
}

/// Listen for selection and dismissal messages from the page script.
fn install_selection_bridge(ui: Signal<SelectionUi, SyncStorage>) {
    spawn(async move {
        let mut eval = document::eval(SELECTION_JS);
        while let Ok(msg) = eval.recv::<serde_json::Value>().await {
            let kind = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
            match kind {
                "select" => {
                    let text = msg
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let num = |k: &str| msg.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let rect = selection::SelectionRect {
                        left: num("left"),
                        top: num("top"),
                        right: num("right"),
                        bottom: num("bottom"),
                        vw: num("vw"),
                        vh: num("vh"),
                    };
                    handle_selection(text, rect, ui);
                }
                "dismiss" => dismiss_selection(ui),
                _ => {}
            }
        }
    });
}

fn selection_bubble(b: SelBubble) -> Element {
    let p = b.placement;
    let class = match p.side {
        selection::BubbleSide::Above => "sel-bubble sel-above",
        selection::BubbleSide::Below => "sel-bubble sel-below",
    };
    let style = match p.side {
        selection::BubbleSide::Above => format!(
            "left:{}px;bottom:{}px;max-width:{}px;--arrow-x:{}px;",
            p.left, p.edge, p.max_width, p.arrow_x
        ),
        selection::BubbleSide::Below => format!(
            "left:{}px;top:{}px;max-width:{}px;--arrow-x:{}px;",
            p.left, p.edge, p.max_width, p.arrow_x
        ),
    };
    match b.content {
        SelBubbleContent::Loading => rsx! {
            div { class: "{class}", style: "{style}", role: "status", "..." }
        },
        SelBubbleContent::Error(e) => rsx! {
            div { class: "{class} sel-error", style: "{style}", role: "status", "{e}" }
        },
        SelBubbleContent::Done(t) => rsx! {
            div {
                class: "{class}",
                style: "{style}",
                dir: "rtl",
                lang: "ar",
                "{t}"
            }
        },
    }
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
    let why = card.why.clone();
    let hk = format!("a{}:h", card.id);
    let dk = format!("a{}:d", card.id);
    let (title, hdir) = block_text(&hk, &card.title, &tr);
    let (deck, ddir) = block_text(&dk, &card.excerpt, &tr);
    rsx! {
        article {
            class: "lead tappable",
            onclick: move |_| open_article(id, trail, reader_sig),
            div { class: "kicker",
                "{card.section}"
                if let Some(w) = why {
                    span { class: "why", " · {w}" }
                }
            }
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
    let why = card.why.clone();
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
            div { class: "kicker",
                "{card.section}"
                if let Some(w) = why {
                    span { class: "why", " · {w}" }
                }
            }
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
    let brief_tkey = format!("brief:section:{section_id}");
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
            {brief_box(open, busy, text, err, "", &brief_tkey, tr.clone())}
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

fn related_story(
    card: Card,
    trail: Signal<Vec<Screen>>,
    reader_sig: Signal<ReaderData, SyncStorage>,
) -> Element {
    let id = card.id;
    let title = card.title.clone();
    let source = card.source.clone();
    let image = card.image.clone();
    rsx! {
        li { class: "related-item",
            button {
                class: "related-row",
                r#type: "button",
                onclick: move |_| open_article(id, trail, reader_sig),
                if let Some(src) = image {
                    div { class: "related-thumb",
                        img { src: "{src}", alt: "{title}", decoding: "async" }
                    }
                }
                div { class: "related-text",
                    h4 { class: "related-headline", "{title}" }
                    div { class: "related-meta", "{source}" }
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
    let mut meta_parts: Vec<String> = Vec::new();
    if !a.source.trim().is_empty() {
        meta_parts.push(a.source.trim().to_string());
    }
    if let Some(b) = a.byline.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
        meta_parts.push(format!("By {b}"));
    }
    meta_parts.push(format!("{} min read", a.min_read));
    if !a.date_label.trim().is_empty() {
        meta_parts.push(a.date_label.trim().to_string());
    }
    let meta_line = meta_parts.join(" · ");
    let crumb_section = a.section.trim().to_string();
    let crumb_second = if a.source.trim().is_empty() {
        String::new()
    } else {
        a.source.trim().to_string()
    };
    let has_text = !a.paragraphs.is_empty();
    let note = rd.note.clone().unwrap_or_else(|| {
        "Full text is not available. Open the original page.".to_string()
    });
    let extra_note = rd.note.clone();
    let related = rd.related.clone();

    let hk = format!("a{}:h", a.id);
    let dk = format!("a{}:d", a.id);
    let sum_tkey = format!("a{}:s", a.id);
    let (title, hdir) = block_text(&hk, &a.title, &tr);
    let (excerpt, edir) = block_text(&dk, &a.excerpt, &tr);
    let mut paras: Vec<(String, String, &'static str)> = Vec::new();
    for (i, p) in a.paragraphs.iter().enumerate() {
        let pk = format!("a{}:p{}", a.id, i);
        let (t, d) = block_text(&pk, p, &tr);
        paras.push((pk, t, d));
    }
    let split_at = reader::column_split(&a.paragraphs, a.image.is_some());
    let mut left_paras = paras;
    let right_paras = if split_at < left_paras.len() {
        left_paras.split_off(split_at)
    } else {
        Vec::new()
    };
    let figure_in_body = has_text && !rd.loading;
    let body_image = a.image.clone();

    let sum_key = format!("reader:{}", a.id);
    let (sum_open, sum_busy, sum_text, sum_err) = summary_view(&summaries(), &sum_key);
    let sum_key_btn = sum_key.clone();

    let saved_class = if a.saved { "reader-act reader-act-saved" } else { "reader-act" };
    rsx! {
        main { class: "reader",
            div { class: "reader-main",
                nav { class: "reader-crumbs", aria_label: "Section and source",
                    if !crumb_section.is_empty() {
                        span { class: "reader-crumb-primary", "{crumb_section}" }
                    }
                    if !crumb_section.is_empty() && !crumb_second.is_empty() {
                        span { class: "reader-crumb-sep", "/" }
                    }
                    if !crumb_second.is_empty() {
                        span { class: "reader-crumb-secondary", "{crumb_second}" }
                    }
                }
                h2 {
                    class: "reader-headline",
                    "data-tblock": "{hk}",
                    dir: "{hdir}",
                    lang: if hdir == "rtl" { "ar" } else { "en" },
                    "{title}"
                }
                div { class: "reader-meta", "{meta_line}" }
                div { class: "reader-actions", role: "group", aria_label: "Article actions",
                    button {
                        class: "{saved_class}",
                        r#type: "button",
                        aria_label: if a.saved { "Saved" } else { "Save" },
                        "aria-pressed": if a.saved { "true" } else { "false" },
                        onclick: move |_| toggle_save(a_id, reader_sig),
                        svg {
                            class: "reader-act-icon",
                            width: "18",
                            height: "18",
                            view_box: "0 0 24 24",
                            "aria-hidden": "true",
                            fill: if a.saved { "currentColor" } else { "none" },
                            stroke: "currentColor",
                            stroke_width: "1.6",
                            stroke_linecap: "round",
                            stroke_linejoin: "round",
                            path { d: "M6 3h12v18l-6-4.5L6 21z" }
                        }
                        span { if a.saved { "Saved" } else { "Save" } }
                    }
                    button {
                        class: "reader-act",
                        r#type: "button",
                        onclick: move |_| not_interested(a_id, trail, home, section),
                        svg {
                            class: "reader-act-icon",
                            width: "18",
                            height: "18",
                            view_box: "0 0 24 24",
                            "aria-hidden": "true",
                            fill: "none",
                            stroke: "currentColor",
                            stroke_width: "1.6",
                            stroke_linecap: "round",
                            circle { cx: "12", cy: "12", r: "9" }
                            path { d: "M8 12h8" }
                        }
                        span { "Not interested" }
                    }
                    button {
                        class: "reader-act",
                        r#type: "button",
                        disabled: sum_busy,
                        "aria-expanded": if sum_open { "true" } else { "false" },
                        onclick: move |_| toggle_brief(sum_key_btn.clone(), summaries, BriefJob::Reader(a_id)),
                        svg {
                            class: "reader-act-icon",
                            width: "18",
                            height: "18",
                            view_box: "0 0 24 24",
                            "aria-hidden": "true",
                            fill: "none",
                            stroke: "currentColor",
                            stroke_width: "1.6",
                            stroke_linecap: "round",
                            stroke_linejoin: "round",
                            path { d: "M6 3h8l4 4v14H6z" }
                            path { d: "M14 3v4h4" }
                            path { d: "M9 12h6M9 16h6" }
                        }
                        span { if sum_open { "Hide summary" } else { "Summarize" } }
                    }
                    button {
                        class: "reader-act",
                        r#type: "button",
                        onclick: move |_| reader::open_url(&url),
                        svg {
                            class: "reader-act-icon",
                            width: "18",
                            height: "18",
                            view_box: "0 0 24 24",
                            "aria-hidden": "true",
                            fill: "none",
                            stroke: "currentColor",
                            stroke_width: "1.6",
                            stroke_linecap: "round",
                            stroke_linejoin: "round",
                            path { d: "M7 17L17 7M9 7h8v8" }
                        }
                        span { "Open original" }
                    }
                }
                {brief_box(sum_open, sum_busy, sum_text, sum_err, "reader-summary", &sum_tkey, tr.clone())}
                if rd.loading {
                    div { class: "loading", "Opening article…" }
                } else if has_text {
                    div { class: "reader-body reader-cols", lang: "en",
                        div { class: "reader-col reader-col-left",
                            for (pk, pt, pd) in left_paras {
                                p {
                                    "data-tblock": "{pk}",
                                    dir: "{pd}",
                                    lang: if pd == "rtl" { "ar" } else { "en" },
                                    "{pt}"
                                }
                            }
                        }
                        div { class: "reader-col reader-col-right",
                            for (pk, pt, pd) in right_paras {
                                p {
                                    "data-tblock": "{pk}",
                                    dir: "{pd}",
                                    lang: if pd == "rtl" { "ar" } else { "en" },
                                    "{pt}"
                                }
                            }
                            if let Some(img) = body_image.clone() {
                                figure { class: "hero-figure reader-hero",
                                    div { class: "hero-frame",
                                        img { src: "{img}", alt: "{a.title}", decoding: "async" }
                                    }
                                    figcaption { class: "photo-credit", "Photo: {a.source}" }
                                }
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
                if !figure_in_body {
                    if let Some(img) = a.image.clone() {
                        figure { class: "hero-figure reader-hero",
                            div { class: "hero-frame",
                                img { src: "{img}", alt: "{a.title}", decoding: "async" }
                            }
                            figcaption { class: "photo-credit", "Photo: {a.source}" }
                        }
                    }
                }
            }
            if !related.is_empty() {
                aside { class: "reader-side reader-related",
                    h3 { class: "related-title", "Related Stories" }
                    ul { class: "related-list",
                        for card in related {
                            {related_story(card, trail, reader_sig)}
                        }
                    }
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
    let (initial_theme, saved_theme) = use_hook(load_theme);
    let mut theme = use_signal(move || initial_theme);
    use_context_provider(|| theme);
    let mut theme_saved = use_signal(move || saved_theme);
    let home = use_signal_sync(HomeData::loading);
    let section = use_signal_sync(|| SectionData::loading(0, String::new()));
    let reader_sig = use_signal_sync(ReaderData::empty);
    let translate_ui = use_signal_sync(TranslateUi::default);
    let selection_ui = use_signal_sync(SelectionUi::default);
    let summaries = use_signal_sync(SummaryUi::default);
    let trail = use_signal(|| vec![Screen::Home]);
    let mut update_ui = use_signal_sync(updater::UpdateUi::default);
    use_context_provider(|| update_ui);
    use_hook(move || {
        platform::diag("startup: stage=app_mount");
        bootstrap(home);
        // Background update check: never blocks startup.
        std::thread::spawn(move || {
            if let Some(info) = updater::startup_check() {
                update_ui.write().available = Some(info);
            }
        });
        let elapsed = START
            .get()
            .map(|s| s.elapsed().as_millis())
            .unwrap_or(0);
        platform::diag(&format!("timing: first_render_ms={elapsed}"));
    });
    use_hook(move || install_back_listener(trail, home, section));
    use_hook(move || install_translate_bridge(translate_ui));
    use_hook(move || install_selection_bridge(selection_ui));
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
        platform::apply_system_bars(matches!(t, Theme::Paper));
        let bg = match t {
            Theme::Paper => "#ece8df",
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
        dismiss_selection(selection_ui);
    });

    // Desktop: focus the web view; Android: no-op.
    use_hook(|| platform::focus_webview());

    let desktop_css = platform::desktop_css();

    let screen = trail.read().last().cloned().unwrap_or(Screen::Home);
    let is_home = screen == Screen::Home;
    let show_translate = screen != Screen::Settings;
    let home_data = home();
    let sec_data = section();
    let rd = reader_sig();
    let tr = translate_ui();
    let sel_bubble = selection_ui().bubble;
    let sums = summaries();
    let update_banner = update_ui().available.map(|info| {
        let line = updater::banner_line(&info.summary);
        (info.version, info.url, line)
    });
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
    let tr_screen = screen.clone();
    let tr_home = home_data.clone();
    let tr_sec = sec_data.clone();
    let tr_rd = rd.clone();
    let tr_sums = sums.clone();

    rsx! {
        document::Title { "Lately" }
        document::Meta {
            name: "viewport",
            content: "width=device-width, initial-scale=1.0, maximum-scale=1.0, minimum-scale=1.0, user-scalable=no, viewport-fit=cover, interactive-widget=resizes-content",
        }
        if !desktop_css.is_empty() {
            style { dangerous_inner_html: "{desktop_css}" }
        }

        div { class: "app", "data-theme": "{theme_attr}",
            div { class: "page",
                header { class: "masthead-block",
                    div { class: "masthead-row",
                        if !is_home && (platform::IS_DESKTOP || matches!(&screen, Screen::Reader(_))) {
                            button {
                                class: "desk-back back-btn",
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
                            if platform::IS_ANDROID {
                                "Lately"
                            } else {
                                button {
                                    class: "masthead-home",
                                    r#type: "button",
                                    title: "Home",
                                    onclick: move |_| go_home(trail, home),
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

                if let Some((ver, url, line)) = update_banner {
                    div { class: "update-banner", role: "status",
                        span { class: "update-copy",
                            span { class: "update-label",
                                span { class: "update-kicker", "New edition" }
                                " · "
                                span { class: "update-ver", "{ver}" }
                            }
                            span { class: "update-line", "{line}" }
                        }
                        span { class: "update-actions",
                            button {
                                class: "update-btn update-go",
                                r#type: "button",
                                onclick: move |_| reader::open_url(&url),
                                "Update"
                            }
                            button {
                                class: "update-btn update-later",
                                r#type: "button",
                                onclick: move |_| {
                                    updater::dismiss_in_db(&ver);
                                    update_ui.write().available = None;
                                },
                                "Later"
                            }
                        }
                    }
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
                                {brief_box(brief_open, brief_busy, brief_text, brief_err, "", "brief:home", tr.clone())}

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
                                        if platform::IS_ANDROID {
                                            a { class: "footer-link", span { "Saved" } }
                                        } else {
                                            button {
                                                class: "footer-link",
                                                r#type: "button",
                                                onclick: move |_| {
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

            if let Some(b) = sel_bubble {
                {selection_bubble(b)}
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
                        onclick: move |_| {
                            translate_toggle(
                                translate_ui,
                                tr_screen.clone(),
                                tr_home.clone(),
                                tr_sec.clone(),
                                tr_rd.clone(),
                                tr_sums.clone(),
                            )
                        },
                        if tr_busy { "…" } else { "AR" }
                    }
                }
            }
        }
    }
}
