use crate::db::{self, ArticleRow, NewArticle, SourceRow};
use crate::feeds;
use crate::images;
use crate::scoring;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use reqwest::blocking::Client;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::platform;

#[derive(Clone, PartialEq, Debug)]
pub struct Card {
    pub id: i64,
    pub title: String,
    pub excerpt: String,
    pub source: String,
    pub section: String,
    pub time_label: String,
    pub image: Option<String>,
    /// Short topic labels that explain why this story is shown, e.g. "Russia".
    pub why: Option<String>,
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

fn is_tracking_param(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.starts_with("utm_")
        || matches!(
            k.as_str(),
            "fbclid"
                | "gclid"
                | "dclid"
                | "msclkid"
                | "yclid"
                | "mc_cid"
                | "mc_eid"
                | "igshid"
                | "ref"
                | "ref_src"
                | "cmp"
                | "guccounter"
                | "guce_referrer"
                | "guce_referrer_sig"
                | "at_medium"
                | "at_campaign"
                | "_hsenc"
                | "_hsmi"
                | "si"
        )
}

/// Stable canonical URL: no fragment, no tracking query parameters, no
/// trailing slash. Used together with the title key to deduplicate stories.
pub fn canonical_url(raw: &str) -> String {
    let raw = raw.trim();
    let Ok(mut u) = reqwest::Url::parse(raw) else {
        return raw.trim_end_matches('/').to_string();
    };
    u.set_fragment(None);
    let pairs: Vec<String> = u
        .query_pairs()
        .filter(|(k, _)| !is_tracking_param(k))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    if pairs.is_empty() {
        u.set_query(None);
    } else {
        u.set_query(Some(&pairs.join("&")));
    }
    let path = u.path().trim_end_matches('/').to_string();
    if !path.is_empty() && path != "/" {
        u.set_path(&path);
    }
    u.to_string()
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
        format!("url:{}", canonical_url(url))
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

fn sort_rank(items: &mut Vec<ArticleRow>, now: i64) {
    items.sort_by(|a, b| {
        let ra = scoring::combined_rank_score(
            a.score,
            a.source_count,
            a.published_at,
            now,
            &a.source_name,
        );
        let rb = scoring::combined_rank_score(
            b.score,
            b.source_count,
            b.published_at,
            now,
            &b.source_name,
        );
        rb.partial_cmp(&ra)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.source_count.cmp(&a.source_count))
            .then_with(|| b.published_at.cmp(&a.published_at))
    });
}

/// Top `limit` articles by relevance, recency decay, source count, source
/// reliability and corroboration. Every section gets at least one story when
/// it has one.
pub fn rank_home(
    mut items: Vec<ArticleRow>,
    section_ids: &[i64],
    limit: usize,
    now: i64,
) -> Vec<ArticleRow> {
    sort_rank(&mut items, now);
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
    sort_rank(&mut selected, now);
    selected
}

fn why_label(a: &ArticleRow, interests: &[scoring::Interest]) -> Option<String> {
    let labels = scoring::topic_labels(&a.title, &a.excerpt, &a.section_name, interests);
    if labels.is_empty() {
        None
    } else {
        Some(labels.join(" · "))
    }
}

/// Build a card. Only the lead card reads the cached image from disk.
/// List cards never carry image data.
fn to_card(
    a: &ArticleRow,
    images_dir: &Path,
    now: i64,
    with_image: bool,
    why: Option<String>,
) -> Card {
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
        why,
    }
}

/// Download the best image for an article and cache it when it passes the
/// quality gate (natural width >= `images::MIN_WIDTH`). Small thumbnails are
/// rejected, so the hero frame is never stretched.
pub fn ensure_image(id: i64, page_url: &str) {
    let Ok(Some((_, hint, needs_image, _))) = db::with_conn(|c| db::page_job(c, id)) else {
        return;
    };
    if !needs_image {
        return;
    }
    let images_dir = platform::image_cache_dir();
    let _ = std::fs::create_dir_all(&images_dir);
    let Ok(client) = feeds::build_client() else {
        return;
    };
    process_page(&client, &images_dir, id, page_url, hint.as_deref(), true);
}

/// Fetch the article page once for its real publication date and, when
/// allowed, for its image. An old page date updates `published_at` so the
/// story drops out of Home and New counts.
fn process_page(
    client: &Client,
    images_dir: &Path,
    id: i64,
    page_url: &str,
    hint: Option<&str>,
    allow_image: bool,
) {
    let meta = feeds::fetch_page_meta(client, page_url);
    if let Some(m) = &meta {
        match m.published_at {
            Some(ts) => {
                let _ = db::with_conn(|c| db::set_published_verified(c, id, ts));
            }
            None => {
                let _ = db::with_conn(|c| db::set_date_checked(c, id));
            }
        }
    }
    if !allow_image {
        return;
    }
    let Some(meta) = meta else {
        let _ = db::with_conn(|c| db::set_image_tried(c, id));
        return;
    };
    let mut candidates: Vec<String> = Vec::new();
    if let Some(og) = meta.image_url {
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
    let dir = platform::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Err(e) = db::init(&dir.join("lately.db")) {
        platform::diag(&format!("startup: stage=db_open error_category=open_failed detail={e}"));
    }
}

/// Fetch all feeds with a bounded worker pool. Never one thread per feed.
pub fn fetch_all(
    client: &Client,
    sources: Vec<SourceRow>,
) -> Vec<(SourceRow, Result<Vec<feeds::FetchedEntry>, String>)> {
    if sources.is_empty() {
        return Vec::new();
    }
    let workers = sources.len().min(4);
    let queue = Arc::new(Mutex::new(VecDeque::from(sources)));
    let results: Arc<Mutex<Vec<(SourceRow, Result<Vec<feeds::FetchedEntry>, String>)>>> =
        Arc::new(Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..workers {
            let queue = Arc::clone(&queue);
            let results = Arc::clone(&results);
            let client = client.clone();
            s.spawn(move || loop {
                let next = match queue.lock() {
                    Ok(mut q) => q.pop_front(),
                    Err(_) => None,
                };
                let Some(src) = next else { break };
                let res = feeds::fetch_feed(&client, &src);
                if let Ok(mut out) = results.lock() {
                    out.push((src, res));
                }
            });
        }
    });
    Arc::try_unwrap(results)
        .map(|m| m.into_inner().unwrap_or_default())
        .unwrap_or_default()
}

fn build_note(
    any_ok: bool,
    any_failed: bool,
    failed_sources: usize,
    total_sources: usize,
    has_cached_story: bool,
    last_success: Option<i64>,
) -> Option<String> {
    if !any_ok {
        let updated = last_updated_label(last_success);
        if has_cached_story {
            Some(format!("Offline - showing saved stories. {updated}").trim().to_string())
        } else {
            Some("Cannot reach the news. Check your connection.".to_string())
        }
    } else if any_failed {
        Some(format!(
            "Some feeds did not load ({} of {}). Showing cached stories.",
            failed_sources, total_sources
        ))
    } else {
        None
    }
}

fn last_updated_label(ts: Option<i64>) -> String {
    let Some(t) = ts else {
        return String::new();
    };
    match chrono::DateTime::from_timestamp(t, 0) {
        Some(dt) => format!(
            "Last updated {}.",
            dt.with_timezone(&chrono::Local)
                .format("%b %-d, %H:%M")
        ),
        None => String::new(),
    }
}

/// Fetch all feeds, store new articles, rank the top 10 and build the Home data.
pub fn run() -> HomeData {
    let dir = platform::data_dir();
    let images_dir = dir.join("images");
    let _ = std::fs::create_dir_all(&images_dir);
    if let Err(e) = db::init(&dir.join("lately.db")) {
        platform::diag("startup: stage=db_open error_category=open_failed");
        return HomeData::message(&format!("Storage error: {e}"));
    }

    let now = db::now();
    let prev = db::with_conn(|c| db::meta_get(c, "last_opened"))
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok());
    let last_success = db::with_conn(|c| db::meta_get(c, "last_fetch_success"))
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok());
    let _ = db::with_conn(|c| db::cleanup(c, now));

    let sections = db::with_conn(|c| db::sections(c)).unwrap_or_default();
    let sources = db::with_conn(|c| db::sources(c)).unwrap_or_default();
    let client = match feeds::build_client() {
        Ok(c) => c,
        Err(e) => {
            platform::diag("refresh: stage=client error_category=network_init");
            let mut data = from_db_with_note(&format!(
                "Offline - showing saved stories. {}",
                last_updated_label(last_success)
            ))
            .unwrap_or_else(|| HomeData::message(&format!("Network error: {e}")));
            data.loading = false;
            return data;
        }
    };

    // Fetch feeds with bounded concurrency.
    let fetch_start = Instant::now();
    let results = fetch_all(&client, sources);
    platform::diag(&format!(
        "timing: feed_fetch_ms={}",
        fetch_start.elapsed().as_millis()
    ));

    let mut any_ok = false;
    let mut any_failed = false;
    let mut ok_sources = 0usize;
    let mut failed_sources = 0usize;
    let write_start = Instant::now();
    let min_published = now - feeds::RETENTION_SECONDS;
    let _ = db::with_conn(|c| db::meta_set(c, "last_fetch_attempt", &now.to_string()));
    for (src, res) in &results {
        match res {
            Ok(entries) => {
                any_ok = true;
                ok_sources += 1;
                let _ = db::with_conn(|c| {
                    db::source_status_set(c, src.id, true, "", now)?;
                    for e in entries {
                        // Strict 7-day window. Undated entries are stored as
                        // unverified and stay hidden from Home/New.
                        if !e.date_unverified && e.published_at < min_published {
                            continue;
                        }
                        let a = NewArticle {
                            url: e.url.clone(),
                            canonical_url: canonical_url(&e.url),
                            dedupe_key: dedupe_key(&e.title, &e.url),
                            title: e.title.clone(),
                            excerpt: e.excerpt.clone(),
                            source_id: src.id,
                            source_name: src.name.clone(),
                            section_id: src.section_id,
                            published_at: e.published_at,
                            image_url: e.image_url.clone(),
                            date_unverified: e.date_unverified,
                        };
                        let _ = db::insert_article(c, &a);
                    }
                    Ok(())
                });
            }
            Err(e) => {
                any_failed = true;
                failed_sources += 1;
                let category = if e.contains("parse") {
                    "parse_failed"
                } else {
                    "download_failed"
                };
                let _ = db::with_conn(|c| db::source_status_set(c, src.id, false, category, now));
            }
        }
    }
    if any_ok {
        let _ = db::with_conn(|c| db::meta_set(c, "last_fetch_success", &now.to_string()));
    }
    platform::diag(&format!(
        "timing: db_write_ms={} sources_ok={} sources_failed={}",
        write_start.elapsed().as_millis(),
        ok_sources,
        failed_sources
    ));

    // Fast deterministic keyword scoring only. AI refinement runs in the
    // background so it never delays the news list or the Brief button.
    let score_start = Instant::now();
    scoring::score_pending_fast();
    platform::diag(&format!(
        "timing: rank_keyword_ms={}",
        score_start.elapsed().as_millis()
    ));
    scoring::spawn_ai_refine();

    let section_ids: Vec<i64> = sections.iter().map(|(id, _)| *id).collect();

    let mut items = db::with_conn(|c| db::unread_articles(c, min_published)).unwrap_or_default();
    with_section_names(&mut items, &sections);
    let ranked = rank_home(items, &section_ids, 10, now);

    // One-time reset when the image pipeline changes (old cache was grayscale
    // and upscaled to 800px; now images stay full color at 800px max).
    if db::with_conn(|c| db::meta_get(c, "image_pipeline"))
        .ok()
        .flatten()
        .as_deref()
        != Some("3")
    {
        let _ = db::with_conn(|c| db::reset_images(c));
        if let Ok(rd) = std::fs::read_dir(&images_dir) {
            for e in rd.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let _ = db::with_conn(|c| db::meta_set(c, "image_pipeline", "3"));
    }

    // Check page dates for the top stories, and download images for those
    // that have none yet. Each page is fetched once per job.
    let mut jobs: Vec<(i64, String, Option<String>, bool)> = Vec::new();
    for (idx, a) in ranked.iter().take(10).enumerate() {
        if let Ok(Some((url, hint, needs_image, needs_date))) =
            db::with_conn(|c| db::page_job(c, a.id))
        {
            let allow_image = needs_image && idx < platform::IMAGE_DOWNLOADS;
            if !needs_date && !allow_image {
                continue;
            }
            jobs.push((a.id, url, hint, allow_image));
        }
    }
    if !jobs.is_empty() {
        let chunk = (jobs.len() + 3) / 4;
        std::thread::scope(|s| {
            for group in jobs.chunks(chunk) {
                let client = client.clone();
                let images_dir = images_dir.clone();
                s.spawn(move || {
                    for (id, url, hint, allow_image) in group {
                        process_page(
                            &client,
                            &images_dir,
                            *id,
                            url,
                            hint.as_deref(),
                            *allow_image,
                        );
                    }
                });
            }
        });
    }

    let mut items = db::with_conn(|c| db::unread_articles(c, min_published)).unwrap_or_default();
    with_section_names(&mut items, &sections);
    let ranked = rank_home(items, &section_ids, 10, now);
    let interests = scoring::load_interests();
    let cards: Vec<Card> = ranked
        .iter()
        .enumerate()
        .map(|(i, a)| {
            to_card(
                a,
                &images_dir,
                now,
                i < platform::HOME_IMAGES,
                why_label(a, &interests),
            )
        })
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

    let note = build_note(
        any_ok,
        any_failed,
        failed_sources,
        failed_sources + ok_sources,
        lead.is_some(),
        last_success,
    );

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
    from_db_with_note("")
}

fn from_db_with_note(note: &str) -> Option<HomeData> {
    let images_dir = platform::image_cache_dir();
    let now = db::now();
    let min_published = now - 7 * 86400;
    let sections = db::with_conn(|c| db::sections(c)).ok()?;
    let mut items = db::with_conn(|c| db::unread_articles(c, min_published)).ok()?;
    with_section_names(&mut items, &sections);
    let section_ids: Vec<i64> = sections.iter().map(|(id, _)| *id).collect();
    let ranked = rank_home(items, &section_ids, 10, now);
    let interests = scoring::load_interests();
    let cards: Vec<Card> = ranked
        .iter()
        .enumerate()
        .map(|(i, a)| {
            to_card(
                a,
                &images_dir,
                now,
                i < platform::HOME_IMAGES,
                why_label(a, &interests),
            )
        })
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
        note: if note.is_empty() {
            None
        } else {
            Some(note.to_string())
        },
    })
}

/// All unread articles of one section, newest first, with images.
pub fn section_data(section_id: i64) -> SectionData {
    if section_id < 0 {
        return saved_data(section_id);
    }
    let images_dir = platform::image_cache_dir();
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
    let interests = scoring::load_interests();
    let cards: Vec<Card> = items
        .iter()
        .map(|a| to_card(a, &images_dir, now, false, why_label(a, &interests)))
        .collect();
    SectionData {
        loading: false,
        section_id,
        name,
        cards,
    }
}

/// Related stories for the Reader side column: same section first, then other
/// sections, with cached thumbnail images where available.
pub fn related_cards(article_id: i64, section_id: i64, limit: usize) -> Vec<Card> {
    ensure_db();
    let now = db::now();
    let min_published = now - 30 * 86400;
    let images_dir = platform::image_cache_dir();
    let items = db::with_conn(|c| {
        db::related_articles(c, article_id, section_id, min_published, limit as i64)
    })
    .unwrap_or_default();
    items
        .iter()
        .map(|a| to_card(a, &images_dir, now, true, None))
        .collect()
}

/// Desktop Saved page: every saved article, newest first.
fn saved_data(section_id: i64) -> SectionData {
    let images_dir = platform::image_cache_dir();
    let now = db::now();
    let sections = db::with_conn(|c| db::sections(c)).unwrap_or_default();
    let mut items = db::with_conn(|c| db::saved_articles(c)).unwrap_or_default();
    with_section_names(&mut items, &sections);
    let interests = scoring::load_interests();
    SectionData {
        loading: false,
        section_id,
        name: "Saved".to_string(),
        cards: items
            .iter()
            .map(|a| to_card(a, &images_dir, now, false, why_label(a, &interests)))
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
        let now = 100_000;
        let items = vec![
            row(1, 1, 5.0, 1, 90_000),
            row(2, 1, 9.0, 1, 99_000),
            row(3, 1, 9.0, 3, 98_000),
            row(4, 1, 9.0, 3, 99_500),
        ];
        let ranked = rank_home(items, &[1], 10, now);
        let ids: Vec<i64> = ranked.iter().map(|a| a.id).collect();
        assert_eq!(ids, vec![4, 3, 2, 1]);
    }

    #[test]
    fn ranking_keeps_every_section() {
        let now = 100_000;
        let mut items = Vec::new();
        for i in 0..10 {
            items.push(row(i, 1, 10.0, 1, 99_900 - i));
        }
        items.push(row(99, 2, 0.0, 1, 99_000));
        items.push(row(98, 3, 0.0, 1, 99_000));
        let ranked = rank_home(items, &[1, 2, 3], 10, now);
        assert_eq!(ranked.len(), 10);
        assert!(ranked.iter().any(|a| a.section_id == 2));
        assert!(ranked.iter().any(|a| a.section_id == 3));
        assert_eq!(ranked.iter().filter(|a| a.section_id == 1).count(), 8);
    }

    #[test]
    fn partial_source_failure_keeps_cached_stories_and_shows_note() {
        let note = build_note(true, true, 1, 4, true, Some(1000));
        assert!(note.unwrap().contains("Some feeds did not load"));
        let offline = build_note(false, true, 4, 4, true, Some(1000));
        assert!(offline.unwrap().contains("Offline"));
        assert!(build_note(true, false, 0, 4, true, Some(1000)).is_none());
    }

    #[test]
    fn canonical_url_ignores_tracking_parameters() {
        let a = canonical_url("https://site.test/story?utm_source=rss&utm_medium=feed&id=7#top");
        let b = canonical_url("https://site.test/story/?id=7&fbclid=abc");
        assert_eq!(a, b);
        assert!(!a.contains("utm_source"));
        assert!(!a.contains("#top"));
    }

    #[test]
    fn duplicate_entries_merge_into_one_article() {
        let conn = db::memory_conn();
        let base = NewArticle {
            url: "https://site.test/story?utm_source=rss".to_string(),
            canonical_url: canonical_url("https://site.test/story?utm_source=rss"),
            dedupe_key: dedupe_key("Leaders meet for peace talks", "https://site.test/story"),
            title: "Leaders meet for peace talks".to_string(),
            excerpt: "First copy".to_string(),
            source_id: 1,
            source_name: "BBC World".to_string(),
            section_id: 2,
            published_at: 1000,
            image_url: None,
            date_unverified: false,
        };
        let id1 = db::insert_article(&conn, &base).unwrap();
        let dup = NewArticle {
            url: "https://site.test/story?utm_source=other&fbclid=1".to_string(),
            canonical_url: canonical_url("https://site.test/story?utm_source=other&fbclid=1"),
            ..base
        };
        let id2 = db::insert_article(&conn, &dup).unwrap();
        assert_eq!(id1, id2);
    }

    #[test]
    fn old_2014_article_with_missing_or_misleading_seendate_is_not_home_new() {
        let conn = db::memory_conn();
        let now = db::now();
        let min_published = now - feeds::RETENTION_SECONDS;
        let url = "https://respiratory-therapy.com/disorders-diseases/infectious-diseases/coronavirus/algeria-confirms-first-mers-cases/";

        // Missing/unparseable seendate: stored unverified at `now`, hidden.
        let missing_date = NewArticle {
            url: url.to_string(),
            canonical_url: canonical_url(url),
            dedupe_key: dedupe_key("Algeria confirms first MERS cases", url),
            title: "Algeria confirms first MERS cases".to_string(),
            excerpt: String::new(),
            source_id: 1,
            source_name: "Feed".to_string(),
            section_id: 1,
            published_at: now,
            image_url: None,
            date_unverified: true,
        };
        db::insert_article(&conn, &missing_date).unwrap();

        // Misleading seendate claims now, but the page exposes 2014-06-04.
        let misleading_url = "https://respiratory-therapy.com/other-old-story/";
        let misleading = NewArticle {
            url: misleading_url.to_string(),
            canonical_url: canonical_url(misleading_url),
            dedupe_key: dedupe_key("Another old story", misleading_url),
            title: "Another old story".to_string(),
            excerpt: String::new(),
            source_id: 1,
            source_name: "Feed".to_string(),
            section_id: 1,
            published_at: now,
            image_url: None,
            date_unverified: false,
        };
        let old_id = db::insert_article(&conn, &misleading).unwrap();
        let real_2014 = feeds::parse_published_date("2014-06-04T12:30:00+00:00").unwrap();
        db::set_published_verified(&conn, old_id, real_2014).unwrap();

        // A genuinely fresh story still shows.
        let fresh = NewArticle {
            url: "https://site.test/fresh-story/".to_string(),
            canonical_url: "https://site.test/fresh-story/".to_string(),
            dedupe_key: "fresh verified story".to_string(),
            title: "Fresh verified story".to_string(),
            excerpt: String::new(),
            source_id: 1,
            source_name: "Feed".to_string(),
            section_id: 1,
            published_at: now - 3600,
            image_url: None,
            date_unverified: false,
        };
        db::insert_article(&conn, &fresh).unwrap();

        let home = db::unread_articles(&conn, min_published).unwrap();
        let titles: Vec<&str> = home.iter().map(|a| a.title.as_str()).collect();
        assert!(!titles.contains(&"Algeria confirms first MERS cases"));
        assert!(!titles.contains(&"Another old story"));
        assert!(titles.contains(&"Fresh verified story"));
        assert_eq!(db::count_new(&conn, now - 86400).unwrap(), 1);
    }
}
