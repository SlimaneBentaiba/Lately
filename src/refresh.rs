use crate::db::{self, ArticleRow, NewArticle, SourceRow};
use crate::feeds;
use crate::images;
use crate::scoring;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use reqwest::blocking::Client;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Debug)]
pub struct Card {
    pub id: i64,
    pub title: String,
    pub excerpt: String,
    pub source: String,
    pub section: String,
    pub time_label: String,
    pub image: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SectionCount {
    pub id: i64,
    pub name: String,
    pub count: i64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SectionData {
    pub loading: bool,
    pub section_id: i64,
    pub name: String,
    pub cards: Vec<Card>,
}

impl SectionData {
    pub fn loading(section_id: i64, name: String) -> Self {
        SectionData {
            loading: true,
            section_id,
            name,
            cards: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct HomeData {
    pub loading: bool,
    pub lead: Option<Card>,
    pub briefs: Vec<Card>,
    pub counts: Vec<SectionCount>,
    pub new_since_visit: i64,
    pub note: Option<String>,
}

pub fn default_counts() -> Vec<SectionCount> {
    db::DEFAULT_SECTIONS
        .iter()
        .map(|(name, _)| SectionCount {
            id: 0,
            name: name.to_string(),
            count: 0,
        })
        .collect()
}

impl HomeData {
    pub fn loading() -> Self {
        HomeData {
            loading: true,
            lead: None,
            briefs: Vec::new(),
            counts: default_counts(),
            new_since_visit: 0,
            note: None,
        }
    }

    pub fn message(text: &str) -> Self {
        HomeData {
            loading: false,
            lead: None,
            briefs: Vec::new(),
            counts: default_counts(),
            new_since_visit: 0,
            note: Some(text.to_string()),
        }
    }
}

/// Folder for the database and the image cache.
pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        if let Some(dir) = android_files_dir() {
            return dir;
        }
    }
    if let Ok(d) = std::env::var("LATELY_DATA_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Ok(d) = std::env::var("APPDATA") {
        if !d.is_empty() {
            return PathBuf::from(d).join("Lately");
        }
    }
    if let Ok(d) = std::env::var("XDG_DATA_HOME") {
        if !d.is_empty() {
            return PathBuf::from(d).join("lately");
        }
    }
    if let Ok(d) = std::env::var("HOME") {
        if !d.is_empty() {
            return PathBuf::from(d).join(".local").join("share").join("lately");
        }
    }
    PathBuf::from("lately-data")
}

#[cfg(target_os = "android")]
fn android_files_dir() -> Option<PathBuf> {
    use jni::objects::{JObject, JString};
    use jni::JavaVM;

    let ctx = ndk_context::android_context();
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let context = unsafe { JObject::from_raw(ctx.context() as jni::sys::jobject) };
    let files_dir = env
        .call_method(&context, "getFilesDir", "()Ljava/io/File;", &[])
        .ok()?
        .l()
        .ok()?;
    let path = env
        .call_method(&files_dir, "getAbsolutePath", "()Ljava/lang/String;", &[])
        .ok()?
        .l()
        .ok()?;
    let jpath = JString::from(path);
    let s: String = env.get_string(&jpath).ok()?.into();
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

pub fn dedupe_key(title: &str, url: &str) -> String {
    const STOP: &[&str] = &[
        "the", "a", "an", "of", "in", "on", "to", "for", "and", "or", "at", "by", "with", "from",
        "is", "are", "as", "its", "it", "that", "this", "after", "over", "into", "new", "says",
        "say", "will", "has", "have", "was", "were", "be", "been", "but", "not",
    ];
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in title.to_lowercase().chars() {
        if ch.is_alphanumeric() {
            cur.push(ch);
        } else if !cur.is_empty() {
            let w = std::mem::take(&mut cur);
            if !STOP.contains(&w.as_str()) {
                words.push(w);
            }
        }
    }
    if !cur.is_empty() && !STOP.contains(&cur.as_str()) {
        words.push(cur);
    }
    let joined = words.join(" ");
    if joined.is_empty() {
        format!("url:{}", url.trim_end_matches('/'))
    } else {
        joined.chars().take(160).collect()
    }
}

pub fn time_label(published: i64, now: i64) -> String {
    let d = (now - published).max(0);
    if d < 60 {
        "just now".to_string()
    } else if d < 3600 {
        format!("{}m ago", d / 60)
    } else if d < 86400 {
        format!("{}h ago", d / 3600)
    } else {
        format!("{}d ago", d / 86400)
    }
}

fn sort_rank(items: &mut Vec<ArticleRow>) {
    items.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.source_count.cmp(&a.source_count))
            .then_with(|| b.published_at.cmp(&a.published_at))
    });
}

/// Top `limit` articles by relevance, source count and recency.
/// Every section gets at least one story when it has one.
pub fn rank_home(mut items: Vec<ArticleRow>, section_ids: &[i64], limit: usize) -> Vec<ArticleRow> {
    sort_rank(&mut items);
    if items.len() <= limit {
        return items;
    }
    let mut selected: Vec<ArticleRow> = items[..limit].to_vec();
    for &sid in section_ids {
        if selected.iter().any(|a| a.section_id == sid) {
            continue;
        }
        let candidate = match items.iter().find(|a| a.section_id == sid) {
            Some(c) => c.clone(),
            None => continue,
        };
        let removable = selected.iter().rposition(|a| {
            selected.iter().filter(|b| b.section_id == a.section_id).count() > 1
        });
        if let Some(pos) = removable {
            selected[pos] = candidate;
        }
    }
    sort_rank(&mut selected);
    selected
}

/// Build a card. Only the lead card reads the cached image from disk.
/// List cards never carry image data.
fn to_card(a: &ArticleRow, images_dir: &Path, now: i64, with_image: bool) -> Card {
    let image = if with_image {
        a.image_path
            .as_ref()
            .and_then(|p| std::fs::read(images_dir.join(p)).ok())
            .map(|b| format!("data:image/jpeg;base64,{}", STANDARD.encode(b)))
    } else {
        None
    };
    Card {
        id: a.id,
        title: a.title.clone(),
        excerpt: a.excerpt.clone(),
        source: a.source_name.clone(),
        section: a.section_name.clone(),
        time_label: time_label(a.published_at, now),
        image,
    }
}

/// Download the best image for an article and cache it when it passes the
/// quality gate (natural width >= `images::MIN_WIDTH`). Small thumbnails are
/// rejected, so the hero frame is never stretched.
pub fn ensure_image(id: i64, page_url: &str) {
    let Ok(Some((_, hint))) = db::with_conn(|c| db::image_job(c, id)) else {
        return;
    };
    let images_dir = data_dir().join("images");
    let _ = std::fs::create_dir_all(&images_dir);
    let Ok(client) = feeds::build_client() else {
        return;
    };
    process_image(&client, &images_dir, id, page_url, hint.as_deref());
}

fn process_image(client: &Client, images_dir: &Path, id: i64, page_url: &str, hint: Option<&str>) {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(og) = feeds::fetch_og_image(client, page_url) {
        candidates.push(og);
    }
    if let Some(h) = hint {
        if !candidates.iter().any(|u| u == h) {
            candidates.push(h.to_string());
        }
    }
    let mut done = false;
    for iu in candidates {
        let Some(bytes) = feeds::download_bytes(client, &iu, feeds::MAX_IMAGE_BYTES) else {
            continue;
        };
        match images::prepare_jpeg(&bytes) {
            Ok(Some(jpeg)) => {
                let name = format!("img_{id}.jpg");
                if std::fs::write(images_dir.join(&name), &jpeg).is_ok() {
                    let _ = db::with_conn(|c| db::set_image(c, id, &name));
                    done = true;
                    break;
                }
            }
            Ok(None) => continue,
            Err(_) => continue,
        }
    }
    if !done {
        let _ = db::with_conn(|c| db::set_image_tried(c, id));
    }
}

fn with_section_names(items: &mut [ArticleRow], sections: &[(i64, String)]) {
    let names: HashMap<i64, String> = sections.iter().cloned().collect();
    for it in items.iter_mut() {
        it.section_name = names.get(&it.section_id).cloned().unwrap_or_default();
    }
}

/// Open the database if it is not open yet.
pub fn ensure_db() {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = db::init(&dir.join("lately.db"));
}

/// How many Home stories show a photo, and how many get one downloaded.
#[cfg(not(target_os = "android"))]
const HOME_IMAGES: usize = 10;
#[cfg(not(target_os = "android"))]
const IMAGE_DOWNLOADS: usize = 10;
#[cfg(target_os = "android")]
const HOME_IMAGES: usize = 1;
#[cfg(target_os = "android")]
const IMAGE_DOWNLOADS: usize = 3;

/// Fetch all feeds, store new articles, rank the top 10 and build the Home data.
pub fn run() -> HomeData {
    let dir = data_dir();
    let images_dir = dir.join("images");
    let _ = std::fs::create_dir_all(&images_dir);
    if let Err(e) = db::init(&dir.join("lately.db")) {
        return HomeData::message(&format!("Storage error: {e}"));
    }

    let now = db::now();
    let prev = db::with_conn(|c| db::meta_get(c, "last_opened"))
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok());
    let _ = db::with_conn(|c| db::cleanup(c, now));

    let sections = db::with_conn(|c| db::sections(c)).unwrap_or_default();
    let sources = db::with_conn(|c| db::sources(c)).unwrap_or_default();
    let client = match feeds::build_client() {
        Ok(c) => c,
        Err(e) => return HomeData::message(&format!("Network error: {e}")),
    };

    // Fetch every feed at the same time.
    let mut results: Vec<(SourceRow, Result<Vec<feeds::FetchedEntry>, String>)> = Vec::new();
    if !sources.is_empty() {
        std::thread::scope(|s| {
            let handles: Vec<_> = sources
                .into_iter()
                .map(|src| {
                    let client = client.clone();
                    s.spawn(move || {
                        let res = feeds::fetch_feed(&client, &src);
                        (src, res)
                    })
                })
                .collect();
            for h in handles {
                if let Ok(r) = h.join() {
                    results.push(r);
                }
            }
        });
    }

    let mut any_ok = false;
    let mut any_failed = false;
    for (src, res) in &results {
        match res {
            Ok(entries) => {
                any_ok = true;
                let _ = db::with_conn(|c| {
                    for e in entries {
                        let a = NewArticle {
                            url: e.url.clone(),
                            dedupe_key: dedupe_key(&e.title, &e.url),
                            title: e.title.clone(),
                            excerpt: e.excerpt.clone(),
                            source_id: src.id,
                            source_name: src.name.clone(),
                            section_id: src.section_id,
                            published_at: e.published_at,
                            image_url: e.image_url.clone(),
                        };
                        let _ = db::insert_article(c, &a);
                    }
                    Ok(())
                });
            }
            Err(_) => any_failed = true,
        }
    }

    // Score unread articles (one AI request when configured, else keyword matching).
    scoring::score_pending();

    let min_published = now - 7 * 86400;
    let section_ids: Vec<i64> = sections.iter().map(|(id, _)| *id).collect();

    let mut items = db::with_conn(|c| db::unread_articles(c, min_published)).unwrap_or_default();
    with_section_names(&mut items, &sections);
    let ranked = rank_home(items, &section_ids, 10);

    // One-time reset when the image pipeline changes (old cache was grayscale
    // and upscaled to 800px).
    if db::with_conn(|c| db::meta_get(c, "image_pipeline"))
        .ok()
        .flatten()
        .as_deref()
        != Some("2")
    {
        let _ = db::with_conn(|c| db::reset_images(c));
        if let Ok(rd) = std::fs::read_dir(&images_dir) {
            for e in rd.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let _ = db::with_conn(|c| db::meta_set(c, "image_pipeline", "2"));
    }

    // Download images for the top stories that have none yet, limited to keep
    // refresh fast.
    let mut jobs: Vec<(i64, String, Option<String>)> = Vec::new();
    for a in ranked.iter().take(IMAGE_DOWNLOADS) {
        if a.image_path.is_some() {
            continue;
        }
        if let Ok(Some((url, hint))) = db::with_conn(|c| db::image_job(c, a.id)) {
            jobs.push((a.id, url, hint));
        }
    }
    if !jobs.is_empty() {
        let chunk = (jobs.len() + 3) / 4;
        std::thread::scope(|s| {
            for group in jobs.chunks(chunk) {
                let client = client.clone();
                let images_dir = images_dir.clone();
                s.spawn(move || {
                    for (id, url, hint) in group {
                        process_image(&client, &images_dir, *id, url, hint.as_deref());
                    }
                });
            }
        });
    }

    let mut items = db::with_conn(|c| db::unread_articles(c, min_published)).unwrap_or_default();
    with_section_names(&mut items, &sections);
    let ranked = rank_home(items, &section_ids, 10);
    let cards: Vec<Card> = ranked
        .iter()
        .enumerate()
        .map(|(i, a)| to_card(a, &images_dir, now, i < HOME_IMAGES))
        .collect();
    let lead = cards.first().cloned();
    let briefs: Vec<Card> = cards.iter().skip(1).cloned().collect();

    let since = prev.unwrap_or(now - 86400);
    // Update last_opened only after a successful fetch.
    if any_ok {
        let _ = db::with_conn(|c| db::meta_set(c, "prev_visit", &since.to_string()));
        let _ = db::with_conn(|c| db::meta_set(c, "last_opened", &now.to_string()));
    }
    let new_since_visit = db::with_conn(|c| db::count_new(c, since)).unwrap_or(0);
    let counts = match db::with_conn(|c| db::unread_counts(c, min_published)) {
        Ok(rows) => rows
            .into_iter()
            .map(|(id, name, count)| SectionCount { id, name, count })
            .collect(),
        Err(_) => default_counts(),
    };

    let note = if !any_ok {
        if lead.is_some() {
            Some("Offline - showing saved stories".to_string())
        } else {
            Some("Cannot reach the news. Check your connection.".to_string())
        }
    } else if any_failed {
        Some("Some feeds did not load.".to_string())
    } else {
        None
    };

    HomeData {
        loading: false,
        lead,
        briefs,
        counts,
        new_since_visit,
        note,
    }
}

/// Rebuild the Home data from the database only (no network).
pub fn from_db() -> Option<HomeData> {
    let images_dir = data_dir().join("images");
    let now = db::now();
    let min_published = now - 7 * 86400;
    let sections = db::with_conn(|c| db::sections(c)).ok()?;
    let mut items = db::with_conn(|c| db::unread_articles(c, min_published)).ok()?;
    with_section_names(&mut items, &sections);
    let section_ids: Vec<i64> = sections.iter().map(|(id, _)| *id).collect();
    let ranked = rank_home(items, &section_ids, 10);
    let cards: Vec<Card> = ranked
        .iter()
        .enumerate()
        .map(|(i, a)| to_card(a, &images_dir, now, i < HOME_IMAGES))
        .collect();
    let lead = cards.first().cloned();
    let briefs: Vec<Card> = cards.iter().skip(1).cloned().collect();
    let since = db::with_conn(|c| db::meta_get(c, "prev_visit"))
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(now - 86400);
    let new_since_visit = db::with_conn(|c| db::count_new(c, since)).unwrap_or(0);
    let counts = match db::with_conn(|c| db::unread_counts(c, min_published)) {
        Ok(rows) => rows
            .into_iter()
            .map(|(id, name, count)| SectionCount { id, name, count })
            .collect(),
        Err(_) => default_counts(),
    };
    Some(HomeData {
        loading: false,
        lead,
        briefs,
        counts,
        new_since_visit,
        note: None,
    })
}

/// All unread articles of one section, newest first, with images.
pub fn section_data(section_id: i64) -> SectionData {
    #[cfg(not(target_os = "android"))]
    if section_id < 0 {
        return saved_data(section_id);
    }
    let images_dir = data_dir().join("images");
    let now = db::now();
    let min_published = now - 7 * 86400;
    let sections = db::with_conn(|c| db::sections(c)).unwrap_or_default();
    let name = sections
        .iter()
        .find(|(id, _)| *id == section_id)
        .map(|(_, n)| n.clone())
        .unwrap_or_default();
    let mut items = db::with_conn(|c| db::section_articles(c, section_id, min_published))
        .unwrap_or_default();
    for it in items.iter_mut() {
        it.section_name = name.clone();
    }
    let cards: Vec<Card> = items
        .iter()
        .map(|a| to_card(a, &images_dir, now, false))
        .collect();
    SectionData {
        loading: false,
        section_id,
        name,
        cards,
    }
}

/// Desktop Saved page: every saved article, newest first.
#[cfg(not(target_os = "android"))]
fn saved_data(section_id: i64) -> SectionData {
    let images_dir = data_dir().join("images");
    let now = db::now();
    let sections = db::with_conn(|c| db::sections(c)).unwrap_or_default();
    let mut items = db::with_conn(|c| db::saved_articles(c)).unwrap_or_default();
    with_section_names(&mut items, &sections);
    SectionData {
        loading: false,
        section_id,
        name: "Saved".to_string(),
        cards: items
            .iter()
            .map(|a| to_card(a, &images_dir, now, false))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, section: i64, score: f64, sources: i64, published: i64) -> ArticleRow {
        ArticleRow {
            id,
            title: format!("Story {id}"),
            excerpt: String::new(),
            source_name: "S".to_string(),
            section_id: section,
            section_name: format!("S{section}"),
            published_at: published,
            image_path: None,
            score,
            source_count: sources,
        }
    }

    #[test]
    fn ranking_uses_score_sources_recency() {
        let items = vec![
            row(1, 1, 5.0, 1, 100),
            row(2, 1, 9.0, 1, 50),
            row(3, 1, 9.0, 3, 40),
            row(4, 1, 9.0, 3, 90),
        ];
        let ranked = rank_home(items, &[1], 10);
        let ids: Vec<i64> = ranked.iter().map(|a| a.id).collect();
        assert_eq!(ids, vec![4, 3, 2, 1]);
    }

    #[test]
    fn ranking_keeps_every_section() {
        let mut items = Vec::new();
        for i in 0..10 {
            items.push(row(i, 1, 10.0, 1, 1000 - i));
        }
        items.push(row(99, 2, 0.0, 1, 1));
        items.push(row(98, 3, 0.0, 1, 1));
        let ranked = rank_home(items, &[1, 2, 3], 10);
        assert_eq!(ranked.len(), 10);
        assert!(ranked.iter().any(|a| a.section_id == 2));
        assert!(ranked.iter().any(|a| a.section_id == 3));
        assert_eq!(ranked.iter().filter(|a| a.section_id == 1).count(), 8);
    }
}
