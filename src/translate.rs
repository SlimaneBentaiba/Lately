use crate::ai;
use crate::db;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub const TARGET_LANG: &str = "ar";

#[derive(Clone, Debug)]
pub struct RawBlock {
    pub key: String,
    pub text: String,
}

fn push_block(out: &mut Vec<RawBlock>, key: String, text: &str) {
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        out.push(RawBlock {
            key,
            text: trimmed.to_string(),
        });
    }
}

/// Blocks for one story card (headline and excerpt). Keys match the
/// `data-tblock` attributes rendered in the UI.
pub fn card_blocks(id: i64, title: &str, excerpt: &str) -> Vec<RawBlock> {
    let mut out = Vec::new();
    push_block(&mut out, format!("a{id}:h"), title);
    push_block(&mut out, format!("a{id}:d"), excerpt);
    out
}

/// Blocks for a summary or brief box. The key matches the `data-tblock`
/// attribute rendered by `brief_box`.
pub fn summary_blocks(key: &str, text: &str) -> Vec<RawBlock> {
    let mut out = Vec::new();
    push_block(&mut out, key.to_string(), text);
    out
}

/// Blocks for the Reader, built from the canonical Rust article state.
/// Headline, optional summary and full body paragraphs are used when present;
/// otherwise the excerpt is used.
pub fn reader_blocks(
    id: i64,
    title: &str,
    excerpt: &str,
    paragraphs: &[String],
    summary: Option<&str>,
) -> Vec<RawBlock> {
    let mut out = Vec::new();
    push_block(&mut out, format!("a{id}:h"), title);
    if let Some(s) = summary {
        push_block(&mut out, format!("a{id}:s"), s);
    }
    if paragraphs.is_empty() {
        push_block(&mut out, format!("a{id}:d"), excerpt);
    } else {
        for (i, p) in paragraphs.iter().enumerate() {
            push_block(&mut out, format!("a{id}:p{i}"), p);
        }
    }
    out
}

/// Parse the visible block key list returned by the page measurement script.
pub fn keys_from_json(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(arr) = v.as_array() {
        for it in arr {
            if let Some(s) = it.as_str() {
                let s = s.trim();
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
        }
    }
    out
}

/// Keep only blocks whose keys are currently visible. If the visible set is
/// empty or matches none of the screen's blocks, fall back to all screen
/// blocks so a detection timing issue cannot produce a false "Nothing" state.
pub fn choose_blocks(all: &[RawBlock], visible_keys: &[String]) -> (Vec<RawBlock>, &'static str) {
    if all.is_empty() {
        return (Vec::new(), "empty_screen");
    }
    let set: HashSet<&str> = visible_keys.iter().map(|k| k.as_str()).collect();
    if set.is_empty() {
        return (all.to_vec(), "no_visible_keys_fallback_all");
    }
    let filtered: Vec<RawBlock> = all
        .iter()
        .filter(|b| set.contains(b.key.as_str()))
        .cloned()
        .collect();
    if filtered.is_empty() {
        return (all.to_vec(), "visible_keys_unmatched_fallback_all");
    }
    (filtered, "visible_keys")
}

/// Translations already stored on the device.
pub fn cached(blocks: &[RawBlock]) -> HashMap<String, String> {
    db::with_conn(|c| Ok(cached_with(c, blocks))).unwrap_or_default()
}

pub fn cached_with(conn: &Connection, blocks: &[RawBlock]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for b in blocks {
        if let Ok(Some(t)) = db::translation_get(conn, &b.key, TARGET_LANG) {
            if !t.trim().is_empty() {
                out.insert(b.key.clone(), t);
            }
        }
    }
    out
}

/// A request result is applied only if it belongs to the current screen
/// generation, so navigating to another article cannot apply a stale result.
pub fn result_is_current(current_generation: u64, request_generation: u64) -> bool {
    current_generation == request_generation
}

/// Repeated taps while a request is busy must not start a second request.
pub fn can_start_request(active: bool, busy: bool) -> bool {
    !active && !busy
}

/// Render one block: translated Arabic (RTL) when active and cached, else the
/// exact original English text (LTR).
pub fn render_block(
    active: bool,
    map: &HashMap<String, String>,
    key: &str,
    english: &str,
) -> (String, &'static str) {
    if active {
        if let Some(ar) = map.get(key) {
            return (ar.clone(), "rtl");
        }
    }
    (english.to_string(), "ltr")
}

/// Translate blocks into Modern Standard Arabic in one request and cache each block.
pub fn translate_blocks(blocks: &[RawBlock]) -> Result<HashMap<String, String>, String> {
    if blocks.is_empty() {
        return Ok(HashMap::new());
    }
    // Article/page translation always uses Gemini, never the quick Google engine.
    let cfg = ai::load_gemini_translate_config()?;
    let payload: Vec<Value> = blocks
        .iter()
        .map(|b| serde_json::json!({ "key": b.key, "text": b.text }))
        .collect();
    let user = format!(
        "Translate each block into natural Modern Standard Arabic. Keep names, numbers and quotes accurate. \
         Reply with a JSON array of objects like {{\"key\": \"...\", \"text\": \"...\"}} and nothing else.\n\n{}",
        serde_json::to_string(&payload).unwrap_or_default()
    );
    let out = ai::chat(
        &cfg,
        "You translate news text into natural Modern Standard Arabic. Reply with JSON only.",
        &user,
        2000,
    )
    .map_err(|e| e.user_message())?;
    let arr = ai::extract_json_array(&out)
        .ok_or_else(|| "The AI service gave an unexpected answer.".to_string())?;
    let wanted: HashSet<&str> = blocks.iter().map(|b| b.key.as_str()).collect();
    let mut out_map = HashMap::new();
    for v in arr {
        let key = v
            .get("key")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let text = v
            .get("text")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if !text.is_empty() && wanted.contains(key.as_str()) {
            let _ = db::with_conn(|c| db::translation_set(c, &key, TARGET_LANG, &text));
            out_map.insert(key, text);
        }
    }
    if out_map.is_empty() {
        return Err("The AI service gave an unexpected answer.".to_string());
    }
    Ok(out_map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_body_blocks_use_paragraphs_not_excerpt() {
        let paras = vec!["First paragraph.".to_string(), "Second paragraph.".to_string()];
        let blocks = reader_blocks(7, "Headline", "Short excerpt", &paras, None);
        let keys: Vec<&str> = blocks.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys, vec!["a7:h", "a7:p0", "a7:p1"]);
        assert!(blocks.iter().all(|b| b.text != "Short excerpt"));
    }

    #[test]
    fn reader_summary_is_included_as_a_block() {
        let paras = vec!["First paragraph.".to_string()];
        let blocks = reader_blocks(
            7,
            "Headline",
            "Short excerpt",
            &paras,
            Some("Summary text."),
        );
        let keys: Vec<&str> = blocks.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys, vec!["a7:h", "a7:s", "a7:p0"]);
        assert!(blocks.iter().any(|b| b.key == "a7:s" && b.text == "Summary text."));
        let brief = summary_blocks("brief:home", "Morning brief.");
        assert_eq!(brief.len(), 1);
        assert_eq!(brief[0].key, "brief:home");
    }

    #[test]
    fn excerpt_only_blocks_include_excerpt() {
        let blocks = reader_blocks(7, "Headline", "Short excerpt", &[], None);
        let keys: Vec<&str> = blocks.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys, vec!["a7:h", "a7:d"]);
    }

    #[test]
    fn empty_or_whitespace_content_gives_no_blocks() {
        assert!(reader_blocks(7, "  ", "\n", &[], None).is_empty());
        assert!(card_blocks(1, "", "   ").is_empty());
        let (chosen, reason) = choose_blocks(&[], &[]);
        assert!(chosen.is_empty());
        assert_eq!(reason, "empty_screen");
    }

    #[test]
    fn offline_cached_translation_is_returned() {
        let conn = db::memory_conn();
        db::translation_set(&conn, "a7:p0", TARGET_LANG, "نص مترجم").unwrap();
        let blocks = reader_blocks(7, "Headline", "", &["Some body text.".to_string()], None);
        let cached = cached_with(&conn, &blocks);
        assert_eq!(cached.get("a7:p0").map(String::as_str), Some("نص مترجم"));
        // A cached paragraph shows instantly without a network request.
        let missing = blocks.iter().filter(|b| !cached.contains_key(&b.key)).count();
        assert_eq!(missing, 1);
    }

    #[test]
    fn rapid_taps_and_navigation_are_guarded() {
        assert!(can_start_request(false, false));
        assert!(!can_start_request(false, true));
        assert!(!can_start_request(true, false));
        assert!(result_is_current(3, 3));
        // Navigation resets translation and increments the generation.
        assert!(!result_is_current(4, 3));
    }

    #[test]
    fn arabic_output_is_rtl_and_toggle_restores_original() {
        let mut map = HashMap::new();
        map.insert("a7:p0".to_string(), "نص مترجم".to_string());
        let (text, dir) = render_block(true, &map, "a7:p0", "Original text.");
        assert_eq!(text, "نص مترجم");
        assert_eq!(dir, "rtl");
        let (text, dir) = render_block(false, &map, "a7:p0", "Original text.");
        assert_eq!(text, "Original text.");
        assert_eq!(dir, "ltr");
    }

    #[test]
    fn visible_filter_falls_back_instead_of_reporting_nothing() {
        let blocks = card_blocks(1, "Headline", "Deck");
        let (chosen, reason) = choose_blocks(&blocks, &[]);
        assert_eq!(chosen.len(), 2);
        assert_eq!(reason, "no_visible_keys_fallback_all");
        let keys = vec!["a1:h".to_string()];
        let (chosen, reason) = choose_blocks(&blocks, &keys);
        assert_eq!(chosen.len(), 1);
        assert_eq!(reason, "visible_keys");
    }
}
