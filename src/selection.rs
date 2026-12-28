//! Instant selection translation helpers.
//!
//! The WebView only reports the selected text, its bounding rect and the
//! viewport size. Normalization, cache keys, AI requests and placement all
//! stay in Rust.

use crate::ai;
use crate::db;
use crate::settings;
use crate::translate::TARGET_LANG;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Longest selection sent to the AI service.
pub const MAX_SELECTION_CHARS: usize = 300;
/// Quick Google lookups apply only to a word or a short phrase.
pub const SHORT_LOOKUP_MAX_WORDS: usize = 5;
pub const SHORT_LOOKUP_MAX_CHARS: usize = 80;
/// Source language for quick lookups. Google detects it when set to "auto".
pub const SOURCE_LANG: &str = "auto";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslateEngine {
    Google,
    Gemini,
}

impl TranslateEngine {
    pub fn id(self) -> &'static str {
        match self {
            TranslateEngine::Google => settings::TRANSLATE_ENGINE_GOOGLE,
            TranslateEngine::Gemini => settings::TRANSLATE_ENGINE_GEMINI,
        }
    }

    pub fn from_id(value: &str) -> Self {
        if value.trim().eq_ignore_ascii_case(settings::TRANSLATE_ENGINE_GEMINI) {
            TranslateEngine::Gemini
        } else {
            TranslateEngine::Google
        }
    }
}

/// Collapse whitespace, trim, and drop invisible join characters.
pub fn normalize_selection(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| !matches!(c, '\u{200B}' | '\u{FEFF}' | '\u{00AD}'))
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Cut a selection to `max_chars` characters without splitting a character.
/// It tries to cut at a word boundary when that keeps at least half the text.
pub fn truncate_selection(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    if let Some(idx) = out.rfind(' ') {
        if idx >= max_chars / 2 {
            out.truncate(idx);
        }
    }
    out.trim_end().to_string()
}

/// A single word or a short phrase. Google Translate handles these fast.
pub fn is_short_lookup(text: &str) -> bool {
    !text.is_empty()
        && text.split_whitespace().count() <= SHORT_LOOKUP_MAX_WORDS
        && text.chars().count() <= SHORT_LOOKUP_MAX_CHARS
}

/// Choose the engine for a lookup. A short selection with the Google engine
/// goes to Google only. Everything else, and every longer selection, uses
/// the article-level Gemini model.
pub fn route_engine(text: &str, configured: TranslateEngine) -> TranslateEngine {
    if configured == TranslateEngine::Google && is_short_lookup(text) {
        TranslateEngine::Google
    } else {
        TranslateEngine::Gemini
    }
}

/// Cache key: engine + source language + target language + normalized text.
pub fn selection_cache_key(
    engine: &str,
    source_lang: &str,
    target_lang: &str,
    normalized: &str,
) -> String {
    format!("sel:{engine}:{source_lang}:{target_lang}:{normalized}")
}

pub fn cache_key_for(engine: TranslateEngine, normalized: &str) -> String {
    selection_cache_key(engine.id(), SOURCE_LANG, TARGET_LANG, normalized)
}

/// Normalize, cap and key a selection in one step.
pub fn selection_key(text: &str, engine: TranslateEngine) -> String {
    let normalized = normalize_selection(text);
    let capped = truncate_selection(&normalized, MAX_SELECTION_CHARS);
    cache_key_for(engine, &capped)
}

static MEMORY_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn memory_cache() -> &'static Mutex<HashMap<String, String>> {
    MEMORY_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn memory_get(key: &str) -> Option<String> {
    memory_cache()
        .lock()
        .ok()
        .and_then(|m| m.get(key).cloned())
        .filter(|t| !t.trim().is_empty())
}

pub fn memory_put(key: &str, value: &str) {
    if let Ok(mut m) = memory_cache().lock() {
        m.insert(key.to_string(), value.to_string());
    }
}

#[cfg(test)]
pub fn clear_memory_cache() {
    if let Ok(mut m) = memory_cache().lock() {
        m.clear();
    }
}

/// The configured quick Translate engine from Settings.
pub fn configured_engine() -> TranslateEngine {
    let id = db::with_conn(|c| Ok(settings::translate_engine(c)))
        .unwrap_or_else(|_| settings::TRANSLATE_ENGINE_GOOGLE.to_string());
    TranslateEngine::from_id(&id)
}

/// Engine used for this selection, after applying the routing rules.
pub fn engine_for_text(text: &str) -> TranslateEngine {
    route_engine(text, configured_engine())
}

/// Return a stored translation for this selection, if one exists. The memory
/// cache answers repeated lookups in 0 ms; SQLite is the local fallback.
pub fn cached_translation(text: &str) -> Option<String> {
    let normalized = normalize_selection(text);
    let capped = truncate_selection(&normalized, MAX_SELECTION_CHARS);
    if capped.is_empty() {
        return None;
    }
    let engine = engine_for_text(&capped);
    let key = cache_key_for(engine, &capped);
    if let Some(t) = memory_get(&key) {
        return Some(t);
    }
    match db::with_conn(|c| db::translation_get(c, &key, TARGET_LANG)) {
        Ok(Some(t)) if !t.trim().is_empty() => {
            memory_put(&key, &t);
            Some(t)
        }
        _ => None,
    }
}

/// Remove surrounding quotes and whitespace from a Google reply.
pub fn clean_selection_translation(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c| {
            matches!(
                c,
                '"' | '\'' | '`' | '“' | '”' | '‘' | '’' | '«' | '»'
            )
        })
        .trim()
        .to_string()
}

/// Clean a Google Translate reply into plain target text only.
pub fn clean_google_reply(raw: &str) -> String {
    let decoded = raw
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    decoded.trim().to_string()
}

/// Call Google Cloud Translation v2 and return plain target text only.
fn translate_with_google(cfg: &settings::GoogleTranslateConfig, text: &str) -> Result<String, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(8))
        .user_agent("Mozilla/5.0 (Linux; Android 14) Lately/0.1")
        .build()
        .map_err(|_| "The translation service did not answer. Try again.".to_string())?;
    let body = json!({
        "q": text,
        "target": TARGET_LANG,
        "format": "text"
    })
    .to_string();
    let resp = client
        .post(&cfg.endpoint)
        .header("X-Goog-Api-Key", &cfg.api_key)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .map_err(|_| "The translation service did not answer. Try again.".to_string())?;
    let status = resp.status().as_u16();
    if status == 429 {
        return Err("Translation limit reached. Try again later.".to_string());
    }
    if status == 400 || status == 401 || status == 403 {
        return Err("Check the Google Translate API key and endpoint in Settings.".to_string());
    }
    if !(200..300).contains(&status) {
        return Err("The translation service did not answer. Try again.".to_string());
    }
    let raw = resp
        .text()
        .map_err(|_| "The translation service did not answer. Try again.".to_string())?;
    let v: Value = serde_json::from_str(&raw)
        .map_err(|_| "The translation service gave an unexpected answer.".to_string())?;
    let translated = v["data"]["translations"][0]["translatedText"]
        .as_str()
        .ok_or_else(|| "The translation service gave an unexpected answer.".to_string())?;
    let out = clean_google_reply(translated);
    if out.is_empty() {
        return Err("The translation service gave an unexpected answer.".to_string());
    }
    Ok(out)
}

/// Translate with Gemini for quick lookups when Gemini is the selected engine
/// or when the selection is longer than a short phrase.
fn translate_with_gemini(text: &str) -> Result<String, String> {
    let cfg = ai::load_gemini_translate_config()?;
    let system = "You translate selected words or short phrases from English news articles \
                  into Modern Standard Arabic. Use the context to choose the correct meaning. \
                  Reply with only the Arabic translation, with no quotes, notes or extra text.";
    let user = format!("Translate this selected text into Modern Standard Arabic:\n\n{text}");
    let raw = ai::chat(&cfg, system, &user, 300).map_err(|e| e.user_message())?;
    let out = clean_selection_translation(&raw);
    if out.is_empty() {
        return Err("The AI service gave an unexpected answer.".to_string());
    }
    Ok(out)
}

/// Translate one selected word or short phrase into Modern Standard Arabic.
/// Short lookups with the Google engine never call Gemini. Repeated lookups
/// come from the in-memory cache with no network request.
pub fn translate_selection(text: &str) -> Result<String, String> {
    let normalized = normalize_selection(text);
    let capped = truncate_selection(&normalized, MAX_SELECTION_CHARS);
    if capped.is_empty() {
        return Err("Nothing to translate.".to_string());
    }
    let engine = engine_for_text(&capped);
    let key = cache_key_for(engine, &capped);
    if let Some(t) = memory_get(&key) {
        return Ok(t);
    }
    if let Ok(Some(t)) = db::with_conn(|c| db::translation_get(c, &key, TARGET_LANG)) {
        if !t.trim().is_empty() {
            memory_put(&key, &t);
            return Ok(t);
        }
    }
    let out = match engine {
        TranslateEngine::Google => {
            let cfg = db::with_conn(|c| Ok(settings::resolve_google_translate_config(c)))
                .map_err(|_| "Could not load translation settings.".to_string())??;
            translate_with_google(&cfg, &capped)?
        }
        TranslateEngine::Gemini => translate_with_gemini(&capped)?,
    };
    memory_put(&key, &out);
    let _ = db::with_conn(|c| db::translation_set(c, &key, TARGET_LANG, &out));
    Ok(out)
}

/// A selection result is applied only if no newer selection or dismissal has
/// happened since the request started.
pub fn selection_result_is_current(
    current_generation: u64,
    request_generation: u64,
) -> bool {
    current_generation == request_generation
}

/// Viewport-space rectangle of the selected text and the viewport size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionRect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub vw: f64,
    pub vh: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BubbleSide {
    Above,
    Below,
}

/// Placement for the bubble in fixed viewport coordinates.
/// `edge` is the `bottom` value for Above and the `top` value for Below.
#[derive(Clone, Debug, PartialEq)]
pub struct BubblePlacement {
    pub left: f64,
    pub side: BubbleSide,
    pub edge: f64,
    pub arrow_x: f64,
    pub max_width: f64,
}

/// Place the bubble above the selection, flip below if there is no room near
/// the top, and clamp it inside the viewport.
pub fn bubble_placement(rect: &SelectionRect, text_chars: usize) -> BubblePlacement {
    let margin = 12.0_f64;
    let gap = 12.0_f64;
    let vw = rect.vw.max(1.0);
    let vh = rect.vh.max(1.0);
    let max_width = (vw - margin * 2.0).max(1.0).min(320.0);
    // Conservative width estimate so the clamped bubble does not overflow.
    let estimate = (text_chars as f64 * 10.0 + 32.0).min(max_width);
    let center = (rect.left + rect.right) / 2.0;
    let max_left = (vw - margin - estimate).max(margin);
    let left = (center - estimate / 2.0).clamp(margin, max_left);
    let arrow_max = (estimate - 16.0).max(16.0);
    let arrow_x = (center - left).clamp(16.0, arrow_max);
    let chars_per_line = (estimate / 9.0).max(6.0);
    let lines = ((text_chars as f64) / chars_per_line).ceil().max(1.0);
    let height = lines * 22.0 + 24.0;
    let side = if rect.top - gap - height >= margin {
        BubbleSide::Above
    } else {
        BubbleSide::Below
    };
    let edge = match side {
        BubbleSide::Above => (vh - rect.top + gap).max(0.0),
        BubbleSide::Below => rect.bottom + gap,
    };
    BubblePlacement {
        left,
        side,
        edge,
        arrow_x,
        max_width,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_normalized() {
        assert_eq!(
            normalize_selection("  the\tquick\n  brown   fox \u{200B}"),
            "the quick brown fox"
        );
        assert_eq!(normalize_selection(" \n\t "), "");
    }

    #[test]
    fn cache_key_uses_engine_languages_and_normalized_text() {
        let a = selection_key("  the\tquick\n brown fox ", TranslateEngine::Google);
        let b = selection_key("the quick brown fox", TranslateEngine::Google);
        assert_eq!(a, b);
        assert_eq!(a, "sel:google:auto:ar:the quick brown fox");
        // Engine, source and target are all part of the key.
        assert_ne!(a, selection_key("the quick brown fox", TranslateEngine::Gemini));
        assert_ne!(
            selection_cache_key("google", "auto", "ar", "hello"),
            selection_cache_key("google", "en", "ar", "hello")
        );
        assert_ne!(
            selection_cache_key("google", "auto", "ar", "hello"),
            selection_cache_key("google", "auto", "fr", "hello")
        );
        // Two different phrases keep two different keys.
        assert_ne!(
            selection_key("ceasefire", TranslateEngine::Google),
            selection_key("cease fire", TranslateEngine::Google)
        );
    }

    #[test]
    fn short_lookup_routing_uses_google_only_for_short_text() {
        assert!(is_short_lookup("ceasefire"));
        assert!(is_short_lookup("the quick brown fox jumps")); // 5 words
        assert!(is_short_lookup(&"a".repeat(80))); // 80 chars
        assert!(!is_short_lookup("one two three four five six")); // 6 words
        assert!(!is_short_lookup(&"a".repeat(81))); // 81 chars
        assert!(!is_short_lookup(""));

        // Short text with Google selected calls Google only.
        assert_eq!(
            route_engine("ceasefire", TranslateEngine::Google),
            TranslateEngine::Google
        );
        // Explicit Gemini uses Gemini, even for a word.
        assert_eq!(
            route_engine("ceasefire", TranslateEngine::Gemini),
            TranslateEngine::Gemini
        );
        // A longer selection is an article-level task: always Gemini.
        assert_eq!(
            route_engine("one two three four five six", TranslateEngine::Google),
            TranslateEngine::Gemini
        );
        assert_eq!(
            route_engine(&"word ".repeat(20), TranslateEngine::Google),
            TranslateEngine::Gemini
        );
    }

    #[test]
    fn memory_cache_returns_repeated_lookup_immediately() {
        let key = "sel:google:auto:ar:memory cache test phrase";
        assert_eq!(memory_get(key), None);
        memory_put(key, "ذاكرة");
        assert_eq!(memory_get(key).as_deref(), Some("ذاكرة"));
        clear_memory_cache();
        assert_eq!(memory_get(key), None);
    }

    #[test]
    fn google_reply_is_plain_text_only() {
        assert_eq!(clean_google_reply("  مرحباً  "), "مرحباً");
        assert_eq!(clean_google_reply("He said &quot;yes&quot; &amp; left"), "He said \"yes\" & left");
    }

    #[test]
    fn long_selection_is_capped_without_splitting_characters() {
        let short = "short selection";
        assert_eq!(truncate_selection(short, MAX_SELECTION_CHARS), short);

        let long = "word ".repeat(120);
        let capped = truncate_selection(&long, MAX_SELECTION_CHARS);
        assert!(capped.chars().count() <= MAX_SELECTION_CHARS);
        assert!(!capped.is_empty());
        assert!(!capped.ends_with(' '));

        let arabic = "كلمة ".repeat(100);
        let capped_ar = truncate_selection(&arabic, MAX_SELECTION_CHARS);
        assert!(capped_ar.chars().count() <= MAX_SELECTION_CHARS);
        assert!(capped_ar.chars().all(|c| c == ' ' || c == 'ك' || c == 'ل' || c == 'م' || c == 'ة'));

        assert_eq!(truncate_selection("abc", 0), "");
    }

    #[test]
    fn stale_selection_results_are_rejected() {
        assert!(selection_result_is_current(5, 5));
        // A new selection or a dismissal increments the generation.
        assert!(!selection_result_is_current(6, 5));
        assert!(!selection_result_is_current(4, 5));
    }

    #[test]
    fn model_reply_is_cleaned() {
        assert_eq!(clean_selection_translation("  \"وقف إطلاق النار\"  "), "وقف إطلاق النار");
        assert_eq!(clean_selection_translation("`ترجمة`"), "ترجمة");
    }

    #[test]
    fn bubble_flips_below_near_the_top_and_flips_above_in_the_body() {
        let near_top = SelectionRect {
            left: 40.0,
            top: 20.0,
            right: 180.0,
            bottom: 44.0,
            vw: 390.0,
            vh: 844.0,
        };
        let p = bubble_placement(&near_top, 8);
        assert_eq!(p.side, BubbleSide::Below);
        assert_eq!(p.edge, 44.0 + 12.0);

        let body = SelectionRect {
            left: 40.0,
            top: 400.0,
            right: 180.0,
            bottom: 424.0,
            vw: 390.0,
            vh: 844.0,
        };
        let p = bubble_placement(&body, 8);
        assert_eq!(p.side, BubbleSide::Above);
        assert_eq!(p.edge, 844.0 - 400.0 + 12.0);
    }

    #[test]
    fn bubble_is_clamped_inside_the_viewport() {
        let left_edge = SelectionRect {
            left: 0.0,
            top: 400.0,
            right: 20.0,
            bottom: 420.0,
            vw: 360.0,
            vh: 800.0,
        };
        let p = bubble_placement(&left_edge, 150);
        assert!(p.left >= 12.0);
        assert!(p.left + p.max_width <= 360.0 - 12.0 + 0.001);
        assert!(p.arrow_x >= 16.0);

        let right_edge = SelectionRect {
            left: 340.0,
            top: 400.0,
            right: 358.0,
            bottom: 420.0,
            vw: 360.0,
            vh: 800.0,
        };
        let p = bubble_placement(&right_edge, 150);
        assert!(p.left + p.max_width <= 360.0 - 12.0 + 0.001);
        assert!(p.left >= 12.0);
        assert!(p.arrow_x <= p.max_width);
    }
}
