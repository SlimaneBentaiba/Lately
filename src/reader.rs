use crate::db;
use crate::feeds;
use crate::refresh;
use crate::refresh::Card;

/// Extracted text shorter than this is treated as "no full text" (paywall, video page, etc.).
pub const MIN_CONTENT_CHARS: usize = 300;

#[derive(Clone, PartialEq, Debug)]
pub struct ReaderArticle {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub excerpt: String,
    pub source: String,
    pub section: String,
    pub date_label: String,
    pub byline: Option<String>,
    pub paragraphs: Vec<String>,
    pub saved: bool,
    pub image: Option<String>,
    pub min_read: usize,
}

/// Estimated reading time in minutes at about 200 words per minute, never less than 1.
pub fn min_read(text: &str) -> usize {
    let words = text.split_whitespace().count();
    (words.div_ceil(200)).max(1)
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReaderData {
    pub loading: bool,
    pub article: Option<ReaderArticle>,
    pub note: Option<String>,
    pub related: Vec<Card>,
}

impl ReaderData {
    pub fn empty() -> Self {
        ReaderData {
            loading: false,
            article: None,
            note: None,
            related: Vec::new(),
        }
    }
}

fn date_label(published: i64) -> String {
    match chrono::DateTime::from_timestamp(published, 0) {
        Some(dt) => dt
            .with_timezone(&chrono::Local)
            .format("%B %-d, %Y")
            .to_string(),
        None => String::new(),
    }
}

/// Add the missing space when the extractor merges two sentences, as in
/// `found.Researchers`. Only a lowercase letter before the period and an
/// uppercase letter after it are changed, so `U.S.` and `3.5` stay intact.
fn fix_merged_sentences(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    for (i, &ch) in chars.iter().enumerate() {
        out.push(ch);
        if ch == '.' {
            let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
            let next = chars.get(i + 1).copied();
            if let (Some(p), Some(n)) = (prev, next) {
                if p.is_ascii_lowercase() && n.is_ascii_uppercase() {
                    out.push(' ');
                }
            }
        }
    }
    out
}

pub fn split_paragraphs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for block in text.split('\n') {
        let p = block.split_whitespace().collect::<Vec<_>>().join(" ");
        if !p.is_empty() {
            out.push(fix_merged_sentences(&p));
        }
    }
    out
}

fn base_data(full: &db::ArticleFull, paragraphs: Vec<String>) -> ReaderArticle {
    let reading_source = if paragraphs.is_empty() {
        full.excerpt.clone()
    } else {
        paragraphs.join(" ")
    };
    let image = full
        .image_path
        .as_ref()
        .and_then(|p| {
            std::fs::read(crate::platform::image_cache_dir().join(p)).ok()
        })
        .map(|b| {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            format!("data:image/jpeg;base64,{}", STANDARD.encode(b))
        });
    ReaderArticle {
        id: full.id,
        url: full.url.clone(),
        title: full.title.clone(),
        excerpt: full.excerpt.clone(),
        source: full.source_name.clone(),
        section: full.section_name.clone(),
        date_label: date_label(full.published_at),
        byline: full.byline.clone(),
        paragraphs,
        saved: full.saved,
        image,
        min_read: min_read(&reading_source),
    }
}

/// Load what the database has about an article. `loading` is true when the full text is still missing.
pub fn preview(id: i64) -> ReaderData {
    let full = match db::with_conn(|c| db::article_full(c, id)) {
        Ok(Some(f)) => f,
        _ => {
            return ReaderData {
                loading: false,
                article: None,
                note: Some("Article not found.".to_string()),
                related: Vec::new(),
            }
        }
    };
    let paragraphs = full
        .content
        .as_deref()
        .map(split_paragraphs)
        .unwrap_or_default();
    let has_content = !paragraphs.is_empty();
    let related = refresh::related_cards(full.id, full.section_id, 5);
    ReaderData {
        loading: !has_content,
        article: Some(base_data(&full, paragraphs)),
        note: None,
        related,
    }
}

/// Fetch the page, extract the main text with Readability, and store the clean text.
/// If the stored text is missing, returns it without network access.
pub fn fetch_and_store(id: i64) -> Result<(Vec<String>, Option<String>), String> {
    let full = db::with_conn(|c| db::article_full(c, id))
        .map_err(|e| e)?
        .ok_or_else(|| "Article not found.".to_string())?;
    if let Some(content) = full.content.as_deref() {
        let p = split_paragraphs(content);
        if !p.is_empty() {
            return Ok((p, full.byline.clone()));
        }
    }
    let client = feeds::build_client()?;
    let bytes = feeds::download_bytes(&client, &full.url, feeds::MAX_PAGE_BYTES)
        .ok_or_else(|| "Could not load the page.".to_string())?;
    let html = String::from_utf8_lossy(&bytes).to_string();
    // A real page date is authoritative: update the stored date so an old
    // story is hidden from Home and New counts.
    if let Some(ts) = feeds::extract_published_at(&html) {
        let _ = db::with_conn(|c| db::set_published_verified(c, id, ts));
    }
    let mut readability =
        dom_smoothie::Readability::new(html, Some(full.url.as_str()), None).map_err(|e| e.to_string())?;
    let article = readability.parse().map_err(|e| e.to_string())?;
    let paragraphs = split_paragraphs(&article.text_content);
    let total: usize = paragraphs.iter().map(|p| p.chars().count()).sum();
    if total < MIN_CONTENT_CHARS {
        return Err("Full text is not available for this article.".to_string());
    }
    let text = paragraphs.join("\n");
    let byline = article
        .byline
        .as_ref()
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty());
    let _ = db::with_conn(|c| db::save_content(c, id, &text, byline.as_deref()));
    crate::refresh::ensure_image(id, &full.url);
    Ok((paragraphs, byline))
}

/// Open a web page in the system browser.
pub fn open_url(url: &str) {
    crate::platform::open_url(url);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_read_uses_200_words_per_minute_with_a_floor_of_one() {
        assert_eq!(min_read(""), 1);
        assert_eq!(min_read("short text"), 1);
        let exactly_200 = "word ".repeat(200);
        assert_eq!(min_read(&exactly_200), 1);
        let one_more = "word ".repeat(201);
        assert_eq!(min_read(&one_more), 2);
        let long = "word ".repeat(1000);
        assert_eq!(min_read(&long), 5);
        let longer = "word ".repeat(1001);
        assert_eq!(min_read(&longer), 6);
    }

    #[test]
    fn merged_sentences_get_a_space_after_the_period() {
        let paras = split_paragraphs("found.Researchers say so.\nU.S. policy and 3.5 percent.");
        assert_eq!(paras[0], "found. Researchers say so.");
        assert_eq!(paras[1], "U.S. policy and 3.5 percent.");
    }
}
