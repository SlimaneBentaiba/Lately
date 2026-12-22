use crate::ai;
use crate::db;
use crate::feeds;
use serde_json::{json, Value};

#[derive(Clone, PartialEq, Debug)]
pub struct Interest {
    pub topic: String,
    pub weight: f64,
}

pub fn default_interests() -> Vec<Interest> {
    vec![
        Interest {
            topic: "Algeria".to_string(),
            weight: 1.0,
        },
        Interest {
            topic: "World".to_string(),
            weight: 0.8,
        },
        Interest {
            topic: "Artificial intelligence".to_string(),
            weight: 1.0,
        },
        Interest {
            topic: "Technology".to_string(),
            weight: 0.8,
        },
    ]
}

pub fn load_interests() -> Vec<Interest> {
    let raw = db::with_conn(|c| db::setting_get(c, "interests"))
        .ok()
        .flatten()
        .unwrap_or_default();
    let mut out = Vec::new();
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw.trim()) {
        for it in items {
            let topic = it
                .get("topic")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let weight = it.get("weight").and_then(|v| v.as_f64()).unwrap_or(1.0);
            if !topic.is_empty() {
                out.push(Interest {
                    topic,
                    weight: weight.clamp(0.1, 5.0),
                });
            }
        }
    }
    if out.is_empty() {
        default_interests()
    } else {
        out
    }
}

pub fn save_interests(list: &[Interest]) {
    let v: Vec<Value> = list
        .iter()
        .map(|i| json!({ "topic": i.topic, "weight": i.weight }))
        .collect();
    if let Ok(s) = serde_json::to_string(&v) {
        let _ = db::with_conn(|c| db::setting_set(c, "interests", &s));
    }
}

/// Score at or above this value means "worth your interest" (used by the notification).
#[allow(dead_code)]
pub fn threshold() -> f64 {
    db::with_conn(|c| db::setting_get(c, "interest_threshold"))
        .ok()
        .flatten()
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| v.clamp(0.0, 10.0))
        .unwrap_or(7.0)
}

fn topic_tokens(topic: &str) -> Vec<String> {
    topic
        .to_lowercase()
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_string()
        })
        .filter(|w| w.chars().count() >= 3)
        .collect()
}

fn matches(interest: &Interest, text_lower: &str, section: &str) -> bool {
    let topic = interest.topic.trim().to_lowercase();
    if topic.is_empty() {
        return false;
    }
    if !section.is_empty() && section.trim().to_lowercase() == topic {
        return true;
    }
    if text_lower.contains(&topic) {
        return true;
    }
    let toks = topic_tokens(&topic);
    if toks.len() >= 2 && toks.iter().all(|t| text_lower.contains(t.as_str())) {
        return true;
    }
    false
}

/// Non-AI relevance score (0 to 10) from keyword matching.
pub fn keyword_score(title: &str, excerpt: &str, section: &str, interests: &[Interest]) -> f64 {
    let text = format!("{} {} {}", title, excerpt, section).to_lowercase();
    let mut sum = 0.0;
    for i in interests {
        if matches(i, &text, section) {
            sum += i.weight.max(0.1);
        }
    }
    (((sum * 2.5).min(10.0)) * 10.0).round() / 10.0
}

fn ai_score(
    cfg: &ai::AiConfig,
    rows: &[db::ScoreRow],
    interests: &[Interest],
) -> Option<Vec<(i64, f64)>> {
    let mut user = String::from("Reader interests (topic: weight):\n");
    for i in interests {
        user.push_str(&format!("- {}: {:.1}\n", i.topic, i.weight));
    }
    user.push_str(
        "\nScore each article from 0 to 10 for how well it fits these interests. \
         Use 7 or more only for stories the reader would really want. \
         Reply with a JSON array like [{\"id\": 12, \"score\": 8}] and nothing else.\n\nArticles:\n",
    );
    for r in rows {
        let excerpt = feeds::truncate_chars(r.excerpt.trim(), 120);
        if excerpt.is_empty() {
            user.push_str(&format!("[{}] {} ({})\n", r.id, r.title, r.section_name));
        } else {
            user.push_str(&format!(
                "[{}] {} ({}) - {}\n",
                r.id, r.title, r.section_name, excerpt
            ));
        }
    }
    let out = ai::chat(
        cfg,
        "You score news articles by relevance to a reader's interests. Reply with JSON only.",
        &user,
        1500,
    )
    .ok()?;
    let arr = ai::extract_json_array(&out)?;
    let mut res: Vec<(i64, f64)> = Vec::new();
    for v in arr {
        let id = match v.get("id").and_then(|x| x.as_i64()) {
            Some(id) if rows.iter().any(|r| r.id == id) => id,
            _ => continue,
        };
        let raw = match v.get("score") {
            Some(x) => x.as_f64().or_else(|| x.as_i64().map(|n| n as f64)),
            None => None,
        };
        let score = match raw {
            Some(s) if s.is_finite() => ((s.clamp(0.0, 10.0)) * 10.0).round() / 10.0,
            _ => continue,
        };
        if res.iter().any(|(existing, _)| *existing == id) {
            continue;
        }
        res.push((id, score));
    }
    if res.is_empty() {
        None
    } else {
        Some(res)
    }
}

/// Score unread articles that have no score yet. One AI request for up to 50 articles.
/// Falls back to keyword matching when AI is missing or fails.
pub fn score_pending() {
    let min_published = db::now() - 7 * 86400;
    let rows = db::with_conn(|c| db::pending_score_articles(c, min_published, 50)).unwrap_or_default();
    if rows.is_empty() {
        return;
    }
    let interests = load_interests();
    let mut done_ai: Vec<i64> = Vec::new();
    if let Ok(cfg) = ai::load_config() {
        if let Some(scores) = ai_score(&cfg, &rows, &interests) {
            for (id, score) in scores {
                if db::with_conn(|c| db::set_score(c, id, score, "ai")).is_ok() {
                    done_ai.push(id);
                }
            }
        }
    }
    for r in &rows {
        if done_ai.contains(&r.id) {
            continue;
        }
        let s = keyword_score(&r.title, &r.excerpt, &r.section_name, &interests);
        let _ = db::with_conn(|c| db::set_score(c, r.id, s, "keyword"));
    }
}

/// Saving an article raises the weight of its topics; "Not interested" lowers them.
pub fn adjust_for_text(text: &str, direction: f64) {
    let lower = text.to_lowercase();
    let mut interests = load_interests();
    let mut changed = false;
    for i in interests.iter_mut() {
        if matches(i, &lower, "") {
            i.weight = ((i.weight + 0.25 * direction) * 100.0).round() / 100.0;
            i.weight = i.weight.clamp(0.1, 5.0);
            changed = true;
        }
    }
    if changed {
        save_interests(&interests);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_score_matches_topic_and_section() {
        let ints = default_interests();
        let s = keyword_score("New AI chip is faster", "A new chip", "Technology", &ints);
        assert!(s > 0.0);
        let s0 = keyword_score("Weather is mild today", "Nothing else", "Health", &ints);
        assert_eq!(s0, 0.0);
    }
}
