mod images;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use dioxus::prelude::*;

const MAIN_CSS: Asset = asset!("/assets/main.css");

const FONT_MASTHEAD: Asset = asset!("/assets/fonts/UnifrakturMaguntia-Book.ttf");
const FONT_HEADLINE: Asset = asset!("/assets/fonts/playfair-display.ttf");
const FONT_BODY: Asset = asset!("/assets/fonts/old-standard-regular.ttf");
const FONT_BODY_ITALIC: Asset = asset!("/assets/fonts/old-standard-italic.ttf");
const FONT_BODY_BOLD: Asset = asset!("/assets/fonts/old-standard-bold.ttf");

// Preview images only. Phase 2 replaces these with images from feeds.
const LEAD_IMG: &[u8] = include_bytes!("../assets/preview/lead.jpg");
const BRIEF_IMG: &[u8] = include_bytes!("../assets/preview/brief.jpg");

#[derive(Clone, Copy, PartialEq)]
enum Theme {
    Paper,
    Night,
}

fn main() {
    dioxus::launch(App);
}

fn to_data_url(bytes: &[u8]) -> String {
    match images::to_bw_jpeg(bytes) {
        Ok(jpeg) => format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg)),
        Err(_) => String::new(),
    }
}

#[component]
fn App() -> Element {
    let mut theme = use_signal(|| Theme::Paper);
    let img_urls = use_hook(|| (to_data_url(LEAD_IMG), to_data_url(BRIEF_IMG)));

    let font_css = format!(
        "@font-face {{ font-family: 'UnifrakturMaguntia'; src: url('{FONT_MASTHEAD}') format('truetype'); font-weight: 400; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Playfair Display'; src: url('{FONT_HEADLINE}') format('truetype'); font-weight: 400 900; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Old Standard TT'; src: url('{FONT_BODY}') format('truetype'); font-weight: 400; font-style: normal; font-display: swap; }}\n\
         @font-face {{ font-family: 'Old Standard TT'; src: url('{FONT_BODY_ITALIC}') format('truetype'); font-weight: 400; font-style: italic; font-display: swap; }}\n\
         @font-face {{ font-family: 'Old Standard TT'; src: url('{FONT_BODY_BOLD}') format('truetype'); font-weight: 700; font-style: normal; font-display: swap; }}"
    );

    let (lead_url, brief_url) = img_urls.clone();
    let current = theme();
    let theme_attr = match current {
        Theme::Paper => "paper",
        Theme::Night => "night",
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
                span { class: "date", "Monday, December 21, 2026" }
                span { class: "since", "Since your last visit: 5 new" }
            }

            div { class: "preview-note", "Design preview — sample content" }

            div { class: "front",
                main { class: "front-main",
                    article { class: "lead",
                        div { class: "kicker", "Algeria" }
                        h2 { class: "lead-headline",
                            "Lead story headline appears here in Playfair Display bold"
                        }
                        p { class: "deck",
                            "The deck under the headline is set in italic. It carries the short excerpt of the story."
                        }
                        figure { class: "lead-figure",
                            img {
                                class: "bw",
                                src: "{lead_url}",
                                alt: "Sample black and white photograph",
                            }
                            figcaption { "Sample photograph — processed to black and white in Rust · Sample Source" }
                        }
                        div { class: "meta", "Sample Source · 2h ago" }
                    }

                    div { class: "rule-double" }

                    div { class: "briefs",
                        article { class: "brief",
                            img {
                                class: "bw brief-img",
                                src: "{brief_url}",
                                alt: "Sample black and white photograph",
                            }
                            div { class: "brief-text",
                                div { class: "kicker", "Technology" }
                                h3 { class: "brief-headline",
                                    "Compact list stories use a small image beside the text"
                                }
                                p { class: "deck",
                                    "Small italic deck for the brief."
                                }
                                div { class: "meta", "Sample Source · 3h ago" }
                            }
                        }
                        article { class: "brief no-image",
                            div { class: "brief-text",
                                div { class: "kicker", "World" }
                                h3 { class: "brief-headline",
                                    "Stories without an image keep the layout tidy"
                                }
                                p { class: "deck",
                                    "Thin rules separate the stories on the page."
                                }
                                div { class: "meta", "Sample Source · 5h ago" }
                            }
                        }
                        article { class: "brief no-image",
                            div { class: "brief-text",
                                div { class: "kicker", "Algeria" }
                                h3 { class: "brief-headline",
                                    "Section labels sit in small caps with wide letter spacing"
                                }
                                p { class: "deck",
                                    "Headlines are bold serif. Body text uses Old Standard TT."
                                }
                                div { class: "meta", "Sample Source · 6h ago" }
                            }
                        }
                    }
                }

                aside { class: "inside",
                    h2 { class: "inside-title", "Inside" }
                    div { class: "rule-double" }
                    ul { class: "inside-list",
                        li {
                            a { class: "inside-row",
                                span { "Algeria" }
                                span { class: "leaders" }
                                span { class: "count", "2" }
                            }
                        }
                        li {
                            a { class: "inside-row",
                                span { "World" }
                                span { class: "leaders" }
                                span { class: "count", "2" }
                            }
                        }
                        li {
                            a { class: "inside-row",
                                span { "Technology" }
                                span { class: "leaders" }
                                span { class: "count", "1" }
                            }
                        }
                    }
                    div { class: "rule-thin" }
                    ul { class: "inside-list",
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
