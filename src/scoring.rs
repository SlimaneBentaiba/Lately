use crate::ai;
use crate::db;
use crate::feeds;
use rusqlite::Connection;
use serde_json::{json, Value};

#[derive(Clone, PartialEq, Debug)]
pub struct Interest {
    pub topic: String,
    pub weight: f64,
}

/// Default interest profile. New installs get these weights. Existing users
/// keep their saved interests unchanged.
pub fn default_interests() -> Vec<Interest> {
    vec![
        Interest {
            topic: "US Politics".to_string(),
            weight: 1.5,
        },
        Interest {
            topic: "Middle East".to_string(),
            weight: 1.4,
        },
        Interest {
            topic: "Russia".to_string(),
            weight: 1.3,
        },
        Interest {
            topic: "China".to_string(),
            weight: 1.3,
        },
        Interest {
            topic: "Major World Events".to_string(),
            weight: 1.0,
        },
        Interest {
            topic: "Algeria".to_string(),
            weight: 1.0,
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

fn parse_interests(raw: &str) -> Vec<Interest> {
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
    out
}

pub fn load_interests_from(conn: &Connection) -> Vec<Interest> {
    let raw = db::setting_get(conn, "interests")
        .ok()
        .flatten()
        .unwrap_or_default();
    let out = parse_interests(&raw);
    if out.is_empty() {
        default_interests()
    } else {
        out
    }
}

pub fn load_interests() -> Vec<Interest> {
    db::with_conn(|c| Ok(load_interests_from(c))).unwrap_or_else(|_| default_interests())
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

/// Stable fingerprint of the selected interests, used to invalidate Briefs
/// when the reader changes interests.
pub fn interests_fingerprint() -> String {
    let list = load_interests();
    let mut parts: Vec<String> = list
        .iter()
        .map(|i| format!("{}={:.2}", i.topic.to_lowercase(), i.weight))
        .collect();
    parts.sort();
    parts.join("|")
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

/// Neutral keyword aliases for the default priority topics. Users can still
/// edit interests freely; this only makes multi-word topics match well.
fn topic_aliases(topic_lower: &str) -> &'static [&'static str] {
    match topic_lower {
        "us politics" | "united states politics" => &[
            "congress",
            "senate",
            "white house",
            "supreme court",
            "election",
            "democrat",
            "republican",
            "federal policy",
            "washington",
            "biden",
            "trump",
            "governor",
            "capitol",
            "legislation",
        ],
        "middle east" => &[
            "gaza",
            "israel",
            "palestine",
            "palestinian",
            "iran",
            "syria",
            "lebanon",
            "hezbollah",
            "hamas",
            "ceasefire",
            "yemen",
            "iraq",
            "saudi",
            "jordan",
            "egypt",
            "red sea",
        ],
        "russia" => &[
            "kremlin",
            "putin",
            "moscow",
            "ukraine",
            "russian",
            "sanctions",
        ],
        "china" => &[
            "beijing",
            "xi jinping",
            "chinese",
            "taiwan",
            "hong kong",
            "ccp",
            "shenzhen",
            "shanghai",
        ],
        "major world events" => &[
            "summit",
            "treaty",
            "earthquake",
            "tsunami",
            "famine",
            "pandemic",
            "united nations",
            "peace deal",
            "nuclear",
            "crisis",
        ],
        "artificial intelligence" => &[
            "artificial intelligence",
            " ai ",
            "openai",
            "chatbot",
            "machine learning",
            "llm",
        ],
        "technology" => &[
            "software",
            "chip",
            "semiconductor",
            "cybersecurity",
            "startup",
            "platform",
            "internet",
        ],
        "world" => &["international", "global", "foreign"],
        "algeria" => &["algerian", "algiers"],
        _ => &[],
    }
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
    for alias in topic_aliases(&topic) {
        if text_lower.contains(alias) {
            return true;
        }
    }
    let toks = topic_tokens(&topic);
    if toks.len() >= 2 && toks.iter().all(|t| text_lower.contains(t.as_str())) {
        return true;
    }
    false
}

/// Low-value content words. They lower the score but never hide a story.
fn low_value_penalty(text_lower: &str) -> f64 {
    const LOW_VALUE: &[&str] = &[
        "celebrity",
        "gossip",
        "kardashian",
        "royal family",
        "horoscope",
        "recipe",
        "tiktok",
        "viral",
        "red carpet",
        "best deals",
        "shopping",
        "fashion week",
        "reality tv",
        "photos of",
        "watch:",
        "opinion:",
        "column:",
    ];
    let hits = LOW_VALUE.iter().filter(|w| text_lower.contains(**w)).count();
    (hits as f64 * 1.5).min(4.5)
}

/// Relevance score (0 to 10) from keyword matching against interests.
pub fn keyword_score(title: &str, excerpt: &str, section: &str, interests: &[Interest]) -> f64 {
    let text = format!("{} {} {}", title, excerpt, section).to_lowercase();
    let mut sum = 0.0;
    for i in interests {
        if matches(i, &text, section) {
            sum += i.weight.max(0.1);
        }
    }
    let raw = (sum * 2.5).min(10.0) - low_value_penalty(&text);
    ((raw.max(0.0)) * 10.0).round() / 10.0
}

/// Simple topic labels for a story, used to show why it ranks where it does.
pub fn topic_labels(
    title: &str,
    excerpt: &str,
    section: &str,
    interests: &[Interest],
) -> Vec<String> {
    let text = format!("{} {} {}", title, excerpt, section).to_lowercase();
    let mut out = Vec::new();
    for i in interests {
        if matches(i, &text, section) {
            out.push(i.topic.clone());
            if out.len() == 2 {
                break;
            }
        }
    }
    out
}

/// Source reliability weight in 0.5..1.0. Known original reporting sources
/// rank higher than aggregators and unknown sources.
pub fn source_quality(source: &str) -> f64 {
    let s = source.to_lowercase();
    const HIGH: &[&str] = &[
        "bbc",
        "reuters",
        "associated press",
        "ap news",
        "al jazeera",
        "guardian",
        "new york times",
        "washington post",
        "wall street journal",
        "financial times",
        "npr",
        "politico",
        "ars technica",
        "nature",
        "science",
        "allafrica",
    ];
    const MID: &[&str] = &["techcrunch", "the verge", "verge", "economist", "bloomberg"];
    const AGGREGATOR: &[&str] = &["google news", "yahoo", "msn", "flipboard"];
    if HIGH.iter().any(|k| s.contains(k)) {
        1.0
    } else if MID.iter().any(|k| s.contains(k)) {
        0.85
    } else if AGGREGATOR.iter().any(|k| s.contains(k)) {
        0.65
    } else {
        0.7
    }
}

/// Recency multiplier. Fresh stories keep full weight; older stories decay
/// toward a floor so major but slightly older events still appear.
pub fn recency_factor(published_at: i64, now: i64) -> f64 {
    let age = (now - published_at).max(0) as f64;
    let hours = age / 3600.0;
    if hours <= 12.0 {
        1.0
    } else if hours >= 72.0 {
        0.5
    } else {
        1.0 - 0.5 * ((hours - 12.0) / 60.0)
    }
}

/// Transparent combined ranking score used for Home. It combines relevance,
/// recency decay, corroboration (independent sources) and source reliability.
pub fn combined_rank_score(
    relevance: f64,
    source_count: i64,
    published_at: i64,
    now: i64,
    source_name: &str,
) -> f64 {
    let rel = relevance.clamp(0.0, 10.0);
    let recency = recency_factor(published_at, now);
    let corroboration = 0.4 * ((source_count.max(1) - 1).min(4) as f64);
    let quality = 0.75 + 0.25 * source_quality(source_name);
    (rel * recency + corroboration) * quality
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

/// Fast, deterministic keyword scoring. Runs on a worker thread during refresh
/// and never touches the network.
pub fn score_pending_fast() {
    let min_published = db::now() - 7 * 86400;
    let rows = db::with_conn(|c| db::pending_score_articles(c, min_published, 200))
        .unwrap_or_default();
    if rows.is_empty() {
        return;
    }
    let interests = load_interests();
    for r in &rows {
        let s = keyword_score(&r.title, &r.excerpt, &r.section_name, &interests);
        let _ = db::with_conn(|c| db::set_score(c, r.id, s, "keyword"));
    }
}

/// Optional AI refinement. Runs in the background after the feed is already
/// visible, and only refines scores. If AI is unavailable, keyword scores stay.
pub fn spawn_ai_refine() {
    if ai::load_config().is_err() {
        return;
    }
    std::thread::spawn(|| {
        let min_published = db::now() - 7 * 86400;
        let rows = db::with_conn(|c| db::ai_score_candidates(c, min_published, 50))
            .unwrap_or_default();
        if rows.is_empty() {
            return;
        }
        let interests = load_interests();
        let Ok(cfg) = ai::load_config() else {
            return;
        };
        if let Some(scores) = ai_score(&cfg, &rows, &interests) {
            for (id, score) in scores {
                let _ = db::with_conn(|c| db::set_score(c, id, score, "ai"));
            }
        }
    });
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

    fn ints() -> Vec<Interest> {
        vec![
            Interest {
                topic: "US Politics".to_string(),
                weight: 1.5,
            },
            Interest {
                topic: "Middle East".to_string(),
                weight: 1.4,
            },
            Interest {
                topic: "Russia".to_string(),
                weight: 1.3,
            },
            Interest {
                topic: "China".to_string(),
                weight: 1.3,
            },
            Interest {
                topic: "Major World Events".to_string(),
                weight: 1.0,
            },
        ]
    }

    fn rank(title: &str, excerpt: &str, section: &str, interests: &[Interest]) -> f64 {
        let base = keyword_score(title, excerpt, section, interests);
        let now = 1_000_000;
        combined_rank_score(base, 1, now, now, "BBC World")
    }

    #[test]
    fn keyword_score_matches_topic_and_section() {
        let d = default_interests();
        let s = keyword_score("New AI chip is faster", "A new chip", "Technology", &d);
        assert!(s > 0.0);
        let s0 = keyword_score("Weather is mild today", "Nothing else", "Health", &d);
        assert_eq!(s0, 0.0);
    }

    #[test]
    fn high_priority_topics_outrank_low_value_stories() {
        let d = ints();
        let us = rank(
            "Senate passes major federal policy bill",
            "Congress vote on election rules",
            "World",
            &d,
        );
        let me = rank(
            "Ceasefire talks continue as Gaza aid arrives",
            "Middle East diplomacy",
            "World",
            &d,
        );
        let ru = rank(
            "Kremlin announces new Ukraine sanctions response",
            "Moscow security policy",
            "World",
            &d,
        );
        let cn = rank(
            "Beijing announces Taiwan trade policy",
            "China technology security",
            "World",
            &d,
        );
        let low = rank(
            "Celebrity gossip: viral red carpet fashion photos",
            "Watch: best deals and recipes",
            "World",
            &d,
        );
        assert!(us > low && me > low && ru > low && cn > low);
    }

    #[test]
    fn major_world_event_still_appears() {
        let d = ints();
        let quake = keyword_score(
            "Major earthquake triggers international rescue summit",
            "United Nations emergency response",
            "World",
            &d,
        );
        assert!(quake > 2.0);
    }

    #[test]
    fn recency_decays_and_corroboration_boosts() {
        let now = 100_000;
        assert_eq!(recency_factor(now, now), 1.0);
        assert!(recency_factor(now - 3600 * 48, now) < 1.0);
        assert_eq!(recency_factor(now - 3600 * 100, now), 0.5);
        let single = combined_rank_score(6.0, 1, now, now, "Unknown");
        let corroborated = combined_rank_score(6.0, 3, now, now, "Unknown");
        let reputable = combined_rank_score(6.0, 1, now, now, "BBC World");
        assert!(corroborated > single);
        assert!(reputable > single);
    }

    #[test]
    fn topic_labels_are_explainable() {
        let d = ints();
        let labels = topic_labels("Kremlin critic arrested in Moscow", "", "World", &d);
        assert!(labels.iter().any(|l| l == "Russia"));
    }
}
