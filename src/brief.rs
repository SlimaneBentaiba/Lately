use crate::ai;
use crate::db;
use crate::feeds;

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

/// "Brief" on Home: short summary of stories new since the last visit.
pub fn brief_home() -> Result<String, String> {
    let since = prev_visit();
    let key = format!("brief:home:{since}");
    generate_cached(&key, || {
        let items = lines(since, None, 20);
        if items.is_empty() {
            return Err("No new stories since your last visit.".to_string());
        }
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

/// "Brief" on a section screen.
pub fn brief_section(section_id: i64) -> Result<String, String> {
    let since = prev_visit();
    let key = format!("brief:section:{section_id}:{since}");
    generate_cached(&key, || {
        let items = lines(since, Some(section_id), 20);
        if items.is_empty() {
            return Err("No new stories since your last visit.".to_string());
        }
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

/// "Summarize" in the Reader.
pub fn reader_summary(article_id: i64) -> Result<String, String> {
    let key = format!("summary:{article_id}");
    generate_cached(&key, || {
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
