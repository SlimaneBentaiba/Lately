mod db;
mod feeds;
mod images;
mod reader;
mod refresh;

use dioxus::prelude::*;
use reader::ReaderData;
use refresh::{Card, HomeData, SectionCount, SectionData};

const MAIN_CSS: Asset = asset!("/assets/main.css");

const FONT_MASTHEAD: Asset = asset!("/assets/fonts/UnifrakturMaguntia-Book.ttf");
const FONT_HEADLINE: Asset = asset!("/assets/fonts/playfair-display.ttf");
const FONT_BODY: Asset = asset!("/assets/fonts/old-standard-regular.ttf");
const FONT_BODY_ITALIC: Asset = asset!("/assets/fonts/old-standard-italic.ttf");
const FONT_BODY_BOLD: Asset = asset!("/assets/fonts/old-standard-bold.ttf");

#[derive(Clone, Copy, PartialEq)]
enum Theme {
    Paper,
    Night,
}

#[derive(Clone, PartialEq, Debug)]
enum Screen {
    Home,
    Section(i64),
    Reader(i64),
}

fn main() {
    dioxus::launch(App);
}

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
    #[cfg(not(target_os = "android"))]
    {
        let _ = depth;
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
        let _ = (trail, home, section);
    }
}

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
                    if let Some(a) = r.article.as_mut() {
                        a.paragraphs = paragraphs;
                        if byline.is_some() {
                            a.byline = byline;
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
}

fn lead_story(
    card: Card,
    trail: Signal<Vec<Screen>>,
    reader_sig: Signal<ReaderData, SyncStorage>,
) -> Element {
    let id = card.id;
    let image = card.image.clone();
    rsx! {
        article {
            class: "lead tappable",
            onclick: move |_| open_article(id, trail, reader_sig),
            div { class: "kicker", "{card.section}" }
            h2 { class: "lead-headline", "{card.title}" }
            if !card.excerpt.is_empty() {
                p { class: "deck", "{card.excerpt}" }
            }
            if let Some(src) = image {
                figure { class: "lead-figure",
                    img { class: "bw", src: "{src}", alt: "{card.title}" }
                    figcaption { "Photo: {card.source}" }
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
) -> Element {
    let id = card.id;
    let image = card.image.clone();
    let class = if image.is_some() {
        "brief tappable"
    } else {
        "brief no-image tappable"
    };
    rsx! {
        article {
            class: "{class}",
            onclick: move |_| open_article(id, trail, reader_sig),
            if let Some(src) = image {
                img { class: "bw brief-img", src: "{src}", alt: "{card.title}" }
            }
            div { class: "brief-text",
                div { class: "kicker", "{card.section}" }
                h3 { class: "brief-headline", "{card.title}" }
                if !card.excerpt.is_empty() {
                    p { class: "deck", "{card.excerpt}" }
                }
                div { class: "meta", "{card.source} · {card.time_label}" }
            }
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
                span { class: "leaders" }
                span { class: "count", "{c.count}" }
            }
        }
    }
}

fn section_page(
    sec: SectionData,
    trail: Signal<Vec<Screen>>,
    reader_sig: Signal<ReaderData, SyncStorage>,
) -> Element {
    rsx! {
        main { class: "section-page",
            div { class: "section-head",
                div { class: "kicker", "Section" }
                h2 { class: "section-title", "{sec.name}" }
            }
            div { class: "rule-double" }
            if sec.loading && sec.cards.is_empty() {
                div { class: "loading", "Loading stories…" }
            } else if sec.cards.is_empty() {
                div { class: "empty", "No new stories in this section." }
            } else {
                div { class: "briefs section-list",
                    for card in sec.cards.clone() {
                        {brief_story(card, trail, reader_sig)}
                    }
                }
            }
        }
    }
}

fn reader_page(
    rd: ReaderData,
    reader_sig: Signal<ReaderData, SyncStorage>,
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
    rsx! {
        main { class: "reader",
            div { class: "kicker", "{a.section}" }
            h2 { class: "reader-headline", "{a.title}" }
            div { class: "reader-byline", "{byline_line}" }
            div { class: "rule-thin" }
            if rd.loading {
                div { class: "loading", "Opening article…" }
            } else if has_text {
                div { class: "reader-body", lang: "en",
                    for p in a.paragraphs.clone() {
                        p { "{p}" }
                    }
                }
                if let Some(n) = extra_note {
                    div { class: "notice reader-note", "{n}" }
                }
            } else {
                if !a.excerpt.is_empty() {
                    p { class: "deck reader-excerpt", "{a.excerpt}" }
                }
                div { class: "notice reader-note", "{note}" }
            }
            div { class: "rule-thin" }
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
                    onclick: move |_| reader::open_url(&url),
                    "Open original"
                }
            }
        }
    }
}

#[component]
fn App() -> Element {
    let mut theme = use_signal(|| Theme::Paper);
    let home = use_signal_sync(HomeData::loading);
    let section = use_signal_sync(|| SectionData::loading(0, String::new()));
    let reader_sig = use_signal_sync(ReaderData::empty);
    let trail = use_signal(|| vec![Screen::Home]);
    use_hook(move || start_worker(home));
    use_hook(move || install_back_listener(trail, home, section));

    let font_css = format!(
        "@font-face {{ font-family: 'UnifrakturMaguntia'; src: url('{FONT_MASTHEAD}') format('truetype'); font-weight: 400; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Playfair Display'; src: url('{FONT_HEADLINE}') format('truetype'); font-weight: 400 900; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Old Standard TT'; src: url('{FONT_BODY}') format('truetype'); font-weight: 400; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Old Standard TT'; src: url('{FONT_BODY_ITALIC}') format('truetype'); font-weight: 400; font-style: italic; font-display: swap; }}\n\
         @font-face {{ font-family: 'Old Standard TT'; src: url('{FONT_BODY_BOLD}') format('truetype'); font-weight: 700; font-style: normal; font-display: swap; }}"
    );

    let screen = trail.read().last().cloned().unwrap_or(Screen::Home);
    let is_home = screen == Screen::Home;
    let home_data = home();
    let sec_data = section();
    let rd = reader_sig();
    let current_theme = theme();
    let theme_attr = match current_theme {
        Theme::Paper => "paper",
        Theme::Night => "night",
    };
    let today = chrono::Local::now()
        .format("%A, %B %-d, %Y")
        .to_string();
    let since_text = if home_data.loading && home_data.lead.is_none() && home_data.note.is_none() {
        "Since your last visit: …".to_string()
    } else {
        format!("Since your last visit: {} new", home_data.new_since_visit)
    };
    let notice = match (
        &home_data.note,
        home_data.loading && home_data.lead.is_some(),
    ) {
        (Some(n), _) => Some(n.clone()),
        (None, true) => Some("Refreshing…".to_string()),
        _ => None,
    };

    rsx! {
        document::Title { "Lately" }
        document::Meta {
            name: "viewport",
            content: "width=device-width, initial-scale=1.0, viewport-fit=cover",
        }
        document::Stylesheet { href: MAIN_CSS }
        style { dangerous_inner_html: "{font_css}" }

        div { class: "app", "data-theme": "{theme_attr}",
            header { class: "masthead-wrap",
                if !is_home {
                    button {
                        class: "nav-back",
                        r#type: "button",
                        aria_label: "Go back",
                        onclick: move |_| back_pressed(trail, home, section),
                        "Back"
                    }
                }
                button {
                    class: "theme-toggle",
                    r#type: "button",
                    aria_label: "Switch theme",
                    onclick: move |_| {
                        theme.set(match theme() {
                            Theme::Paper => Theme::Night,
                            Theme::Night => Theme::Paper,
                        });
                    },
                    match current_theme {
                        Theme::Paper => "Night",
                        Theme::Night => "Paper",
                    }
                }
                h1 { class: "masthead", "Lately" }
                div { class: "rule-double" }
            }

            div { class: "datebar",
                span { class: "date", "{today}" }
                span { class: "since", "{since_text}" }
            }

            match screen {
                Screen::Home => rsx! {
                    if let Some(n) = notice {
                        div { class: "notice", "{n}" }
                    }

                    div { class: "front",
                        main { class: "front-main",
                            if let Some(lead) = home_data.lead.clone() {
                                {lead_story(lead, trail, reader_sig)}

                                if !home_data.briefs.is_empty() {
                                    div { class: "rule-double" }

                                    div { class: "briefs",
                                        for card in home_data.briefs.clone() {
                                            {brief_story(card, trail, reader_sig)}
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
                            div { class: "rule-double" }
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
                            div { class: "rule-thin" }
                            ul { class: "inside-list",
                                li {
                                    button {
                                        class: "inside-row plain inside-btn",
                                        r#type: "button",
                                        disabled: home_data.loading,
                                        onclick: move |_| spawn_refresh(home),
                                        if home_data.loading { "Refreshing…" } else { "Refresh" }
                                    }
                                }
                                li {
                                    a { class: "inside-row plain", span { "Saved" } }
                                }
                                li {
                                    a { class: "inside-row plain", span { "Settings" } }
                                }
                            }
                        }
                    }
                },
                Screen::Section(_) => { section_page(sec_data, trail, reader_sig) },
                Screen::Reader(_) => { reader_page(rd, reader_sig) },
            }
        }
    }
}
