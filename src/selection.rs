//! Instant selection translation helpers.
//!
//! The WebView only reports the selected text, its bounding rect and the
//! viewport size. Normalization, cache keys, AI requests and placement all
//! stay in Rust.

use crate::ai;
use crate::db;
use crate::translate::TARGET_LANG;

/// Longest selection sent to the AI service.
pub const MAX_SELECTION_CHARS: usize = 300;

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

/// Cache key for a normalized selection and target language.
pub fn selection_cache_key(normalized: &str, lang: &str) -> String {
    format!("sel:{lang}:{normalized}")
}

/// Normalize, cap and key a selection in one step.
pub fn selection_key(text: &str) -> String {
    let normalized = normalize_selection(text);
    let capped = truncate_selection(&normalized, MAX_SELECTION_CHARS);
    selection_cache_key(&capped, TARGET_LANG)
}

/// Return a stored translation for this selection, if one exists.
pub fn cached_translation(text: &str) -> Option<String> {
    let normalized = normalize_selection(text);
    let capped = truncate_selection(&normalized, MAX_SELECTION_CHARS);
    if capped.is_empty() {
        return None;
    }
    let key = selection_cache_key(&capped, TARGET_LANG);
    match db::with_conn(|c| db::translation_get(c, &key, TARGET_LANG)) {
        Ok(Some(t)) if !t.trim().is_empty() => Some(t),
        _ => None,
    }
}

/// Remove surrounding quotes and whitespace from a model reply.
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

/// Translate one selected word or short phrase into Modern Standard Arabic,
/// using the cache first and the configured translation model on a miss.
pub fn translate_selection(text: &str) -> Result<String, String> {
    let normalized = normalize_selection(text);
    let capped = truncate_selection(&normalized, MAX_SELECTION_CHARS);
    if capped.is_empty() {
        return Err("Nothing to translate.".to_string());
    }
    let key = selection_cache_key(&capped, TARGET_LANG);
    if let Ok(Some(t)) = db::with_conn(|c| db::translation_get(c, &key, TARGET_LANG)) {
        if !t.trim().is_empty() {
            return Ok(t);
        }
    }
    let cfg = ai::load_translate_config().map_err(|e| e.user_message())?;
    let system = "You translate selected words or short phrases from English news articles \
                  into Modern Standard Arabic. Use the context to choose the correct meaning. \
                  Reply with only the Arabic translation, with no quotes, notes or extra text.";
    let user = format!(
        "Translate this selected text into Modern Standard Arabic:\n\n{capped}"
    );
    let raw = ai::chat(&cfg, system, &user, 300).map_err(|e| e.user_message())?;
    let out = clean_selection_translation(&raw);
    if out.is_empty() {
        return Err("The AI service gave an unexpected answer.".to_string());
    }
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
    fn cache_key_uses_normalized_text_and_language() {
        let a = selection_key("  the\tquick\n brown fox ");
        let b = selection_key("the quick brown fox");
        assert_eq!(a, b);
        assert_eq!(a, "sel:ar:the quick brown fox");
        assert_ne!(selection_cache_key("the quick brown fox", "ar"),
                   selection_cache_key("the quick brown fox", "fr"));
        // Two different phrases keep two different keys.
        assert_ne!(selection_key("ceasefire"), selection_key("cease fire"));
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
