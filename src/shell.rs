use dioxus::prelude::*;

const FONT_MASTHEAD: Asset = asset!("/assets/fonts/UnifrakturMaguntia-Book.ttf");
const FONT_HEADLINE: Asset = asset!("/assets/fonts/playfair-display.ttf");
const FONT_TEXT: Asset = asset!("/assets/fonts/STIXTwoText-Regular.ttf");
const FONT_TEXT_SEMIBOLD: Asset = asset!("/assets/fonts/STIXTwoText-SemiBold.ttf");

const INDEX_TEMPLATE: &str = include_str!("../assets/index.html");
const MAIN_CSS: &str = include_str!("../assets/main.css");
const FIXES_CSS: &str = include_str!("../assets/fixes.css");

#[cfg(feature = "mobile")]
pub fn platform_config(index: String) -> dioxus::mobile::Config {
    dioxus::mobile::Config::new()
        .with_custom_index(index)
        .with_background_color((0, 0, 0, 255))
}

#[cfg(all(feature = "desktop", not(feature = "mobile")))]
pub fn platform_config(index: String) -> dioxus::desktop::Config {
    dioxus::desktop::Config::new()
        .with_custom_index(index)
        .with_background_color((0, 0, 0, 255))
}

/// Build the first HTML document with the stylesheet and fonts already inside it.
pub fn index_html() -> String {
    let fonts = format!(
        r#"<link rel="preload" href="{FONT_MASTHEAD}" as="font" type="font/ttf" crossorigin>
<link rel="preload" href="{FONT_HEADLINE}" as="font" type="font/ttf" crossorigin>
<style id="lately-fonts">
@font-face {{ font-family: 'UnifrakturMaguntia'; src: url('{FONT_MASTHEAD}') format('truetype'); font-weight: 400; font-style: normal; font-display: block; }}
@font-face {{ font-family: 'Playfair Display'; src: url('{FONT_HEADLINE}') format('truetype'); font-weight: 400 900; font-style: normal; font-display: block; }}
@font-face {{ font-family: 'STIX Two Text'; src: url('{FONT_TEXT}') format('truetype'); font-weight: 400; font-style: normal; font-display: block; }}
@font-face {{ font-family: 'STIX Two Text'; src: url('{FONT_TEXT_SEMIBOLD}') format('truetype'); font-weight: 600; font-style: normal; font-display: block; }}
</style>"#
    );
    let css = format!("{MAIN_CSS}\n{FIXES_CSS}");
    INDEX_TEMPLATE
        .replace("__LATELY_CSS__", &css)
        .replace("__LATELY_FONTS__", &fonts)
}
