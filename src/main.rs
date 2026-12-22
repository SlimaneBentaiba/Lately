mod db;
mod feeds;
mod images;
mod refresh;

use dioxus::prelude::*;
use refresh::HomeData;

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

fn main() {
    dioxus::launch(App);
}

/// Run the refresh on a worker thread and store the result in `state`.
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

#[component]
fn App() -> Element {
    let mut theme = use_signal(|| Theme::Paper);
    let state = use_signal_sync(HomeData::loading);
    use_hook(move || start_worker(state));

    let font_css = format!(
        "@font-face {{ font-family: 'UnifrakturMaguntia'; src: url('{FONT_MASTHEAD}') format('truetype'); font-weight: 400; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Playfair Display'; src: url('{FONT_HEADLINE}') format('truetype'); font-weight: 400 900; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Old Standard TT'; src: url('{FONT_BODY}') format('truetype'); font-weight: 400; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Old Standard TT'; src: url('{FONT_BODY_ITALIC}') format('truetype'); font-weight: 400; font-style: italic; font-display: swap; }}\n\
         @font-face {{ font-family: 'Old Standard TT'; src: url('{FONT_BODY_BOLD}') format('truetype'); font-weight: 700; font-style: normal; font-display: swap; }}"
    );

    let data = state();
    let current = theme();
    let theme_attr = match current {
        Theme::Paper => "paper",
        Theme::Night => "night",
    };
    let today = chrono::Local::now()
        .format("%A, %B %-d, %Y")
        .to_string();
    let since_text = if data.loading && data.lead.is_none() && data.note.is_none() {
        "Since your last visit: …".to_string()
    } else {
        format!("Since your last visit: {} new", data.new_since_visit)
    };
    let notice = match (&data.note, data.loading && data.lead.is_some()) {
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
                    match current {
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

            if let Some(n) = notice {
                div { class: "notice", "{n}" }
            }

            div { class: "front",
                main { class: "front-main",
                    if let Some(lead) = data.lead.clone() {
                        article { class: "lead",
                            div { class: "kicker", "{lead.section}" }
                            h2 { class: "lead-headline", "{lead.title}" }
                            if !lead.excerpt.is_empty() {
                                p { class: "deck", "{lead.excerpt}" }
                            }
                            if let Some(src) = lead.image.clone() {
                                figure { class: "lead-figure",
                                    img {
                                        class: "bw",
                                        src: "{src}",
                                        alt: "{lead.title}",
                                    }
                                    figcaption { "Photo: {lead.source}" }
                                }
                            }
                            div { class: "meta", "{lead.source} · {lead.time_label}" }
                        }

                        if !data.briefs.is_empty() {
                            div { class: "rule-double" }

                            div { class: "briefs",
                                for card in data.briefs.iter() {
                                    article {
                                        class: if card.image.is_some() { "brief" } else { "brief no-image" },
                                        if let Some(src) = card.image.clone() {
                                            img {
                                                class: "bw brief-img",
                                                src: "{src}",
                                                alt: "{card.title}",
                                            }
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
                        }
                    } else if data.loading {
                        div { class: "loading", "Loading today's edition…" }
                    } else {
                        div { class: "empty", "No stories yet. Tap Refresh to try again." }
                    }
                }

                aside { class: "inside",
                    h2 { class: "inside-title", "Inside" }
                    div { class: "rule-double" }
                    ul { class: "inside-list",
                        for c in data.counts.iter() {
                            li {
                                a { class: "inside-row",
                                    span { "{c.name}" }
                                    span { class: "leaders" }
                                    span { class: "count", "{c.count}" }
                                }
                            }
                        }
                    }
                    div { class: "rule-thin" }
                    ul { class: "inside-list",
                        li {
                            button {
                                class: "inside-row plain inside-btn",
                                r#type: "button",
                                disabled: data.loading,
                                onclick: move |_| spawn_refresh(state),
                                if data.loading { "Refreshing…" } else { "Refresh" }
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
        }
    }
}
