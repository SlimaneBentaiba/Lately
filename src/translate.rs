use crate::ai;
use crate::db;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub const TARGET_LANG: &str = "ar";

pub struct RawBlock {
    pub key: String,
    pub text: String,
}

/// Parse the block list sent by the page script: [{key, text}].
pub fn blocks_from_json(v: &Value) -> Vec<RawBlock> {
    let mut out = Vec::new();
    if let Some(arr) = v.as_array() {
        for it in arr {
            let key = it
                .get("key")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let text = it
                .get("text")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !key.is_empty() && !text.is_empty() {
                out.push(RawBlock { key, text });
            }
        }
    }
    out
}

/// Translations already stored on the device.
pub fn cached(blocks: &[RawBlock]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for b in blocks {
        if let Ok(Some(t)) = db::with_conn(|c| db::translation_get(c, &b.key, TARGET_LANG)) {
            if !t.trim().is_empty() {
                out.insert(b.key.clone(), t);
            }
        }
    }
    out
}

/// Translate blocks into Modern Standard Arabic in one request and cache each block.
pub fn translate_blocks(blocks: &[RawBlock]) -> Result<HashMap<String, String>, String> {
    if blocks.is_empty() {
        return Ok(HashMap::new());
    }
    let cfg = ai::load_translate_config().map_err(|e| e.user_message())?;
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
