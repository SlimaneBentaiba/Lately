use crate::ai;
use crate::db;
use crate::feeds;
use crate::scoring;

fn prev_visit() -> i64 {
    db::with_conn(|c| db::meta_get(c, "prev_visit"))
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or_else(|| db::now() - 86400)
}

fn lines(since: i64, section_id: Option<i64>, limit: i64) -> Vec<String> {
    let rows = db::with_conn(|c| db::new_articles_since(c, since, section_id, limit)).unwrap_or_default();
    rows.into_iter()
        .map(|(title, excerpt)| {
            if excerpt.trim().is_empty() {
                format!("- {}", title)
            } else {
                format!("- {}: {}", title, feeds::truncate_chars(excerpt.trim(), 150))
            }
        })
        .collect()
}

fn generate_cached(key: &str, make: impl FnOnce() -> Result<String, String>) -> Result<String, String> {
    if let Ok(Some(text)) = db::with_conn(|c| db::summary_get(c, key)) {
        if !text.trim().is_empty() {
            return Ok(text);
        }
    }
    let text = make()?;
    let _ = db::with_conn(|c| db::summary_set(c, key, &text));
    Ok(text)
}

fn clean_reply(out: String) -> Result<String, String> {
    let text = out.trim().to_string();
    if text.is_empty() {
        Err("The AI service gave an unexpected answer.".to_string())
    } else {
        Ok(text)
    }
}

fn fnv1a64(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in text.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Cache key for a Brief. It contains the explicit date/window, a hash of the
/// input stories and a hash of the selected interests, so a stale Brief is
/// never shown after a date rollover or a material story-set change.
pub fn brief_cache_key_at(
    kind: &str,
    section_id: Option<i64>,
    since: i64,
    items: &[String],
    interests_fingerprint: &str,
    date: &str,
) -> String {
    let stories = items.join("\n");
    let hash = fnv1a64(&format!("{stories}\n{interests_fingerprint}"));
    let section = match section_id {
        Some(id) => format!("s{id}"),
        None => "all".to_string(),
    };
    format!("brief:v2:{kind}:{section}:{date}:{since}:{hash:016x}")
}

pub fn brief_cache_key(kind: &str, section_id: Option<i64>, since: i64, items: &[String]) -> String {
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let interests = scoring::interests_fingerprint();
    brief_cache_key_at(kind, section_id, since, items, &interests, &date)
}

fn brief_with_items(
    kind: &str,
    section_id: Option<i64>,
    since: i64,
    items: Vec<String>,
) -> Result<String, String> {
    if items.is_empty() {
        return Err("No new stories since your last visit.".to_string());
    }
    let key = brief_cache_key(kind, section_id, since, &items);
    generate_cached(&key, || {
        let cfg = ai::load_config().map_err(|e| e.user_message())?;
        let user = format!(
            "Write a short brief of 3 to 5 sentences in English about these new stories. \
             Plain text only, no title, no bullet points.\n\n{}",
            items.join("\n")
        );
        let out = ai::chat(
            &cfg,
            "You are a newspaper editor writing a short brief of the day's news.",
            &user,
            300,
        )
        .map_err(|e| e.user_message())?;
        clean_reply(out)
    })
}

/// "Brief" on Home: short summary of stories new since the last visit.
pub fn brief_home() -> Result<String, String> {
    let since = prev_visit();
    let items = lines(since, None, 20);
    brief_with_items("home", None, since, items)
}

/// "Brief" on a section screen.
pub fn brief_section(section_id: i64) -> Result<String, String> {
    let since = prev_visit();
    let items = lines(since, Some(section_id), 20);
    brief_with_items("section", Some(section_id), since, items)
}

/// "Summarize" in the Reader.
pub fn reader_summary(article_id: i64) -> Result<String, String> {
    let full = db::with_conn(|c| db::article_full(c, article_id))
        .map_err(|e| e)?
        .ok_or_else(|| "Article not found.".to_string())?;
    let body = full
        .content
        .clone()
        .unwrap_or_else(|| full.excerpt.clone());
    let mut text = body.trim().to_string();
    if text.is_empty() {
        return Err("No text to summarize.".to_string());
    }
    // Include the article content hash so an edited or re-fetched body is not
    // summarized from an old cached row.
    let body_hash = fnv1a64(&format!("{}\n{}", full.title, text));
    let key = format!("summary:v2:{article_id}:{body_hash:016x}");
    generate_cached(&key, || {
        if text.chars().count() > 6000 {
            text = text.chars().take(6000).collect();
        }
        let cfg = ai::load_config().map_err(|e| e.user_message())?;
        let user = format!(
            "Summarize this article in 3 to 5 sentences in English. Plain text only, no title.\n\n\
             Title: {}\n\n{}",
            full.title, text
        );
        let out = ai::chat(
            &cfg,
            "You are a newspaper editor writing a short summary.",
            &user,
            300,
        )
        .map_err(|e| e.user_message())?;
        clean_reply(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_key_changes_on_date_rollover_and_story_changes() {
        let items = vec!["- Story A: one".to_string(), "- Story B: two".to_string()];
        let k1 = brief_cache_key_at("home", None, 100, &items, "us=1.5", "2026-12-23");
        let k2 = brief_cache_key_at("home", None, 100, &items, "us=1.5", "2026-12-24");
        assert_ne!(k1, k2);
        let mut changed = items.clone();
        changed.push("- Story C: three".to_string());
        let k3 = brief_cache_key_at("home", None, 100, &changed, "us=1.5", "2026-12-23");
        assert_ne!(k1, k3);
        let k4 = brief_cache_key_at("home", None, 100, &items, "us=2.0", "2026-12-23");
        assert_ne!(k1, k4);
        let k5 = brief_cache_key_at("home", None, 100, &items, "us=1.5", "2026-12-23");
        assert_eq!(k1, k5);
    }

    #[test]
    fn empty_items_do_not_reuse_a_cached_brief() {
        let res = brief_with_items("home", None, 100, Vec::new());
        assert!(res.is_err());
        assert_eq!(res.unwrap_err(), "No new stories since your last visit.");
    }
}
