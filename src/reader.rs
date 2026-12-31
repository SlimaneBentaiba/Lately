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
    /// Stored text came from an old extractor that glued blocks together.
    /// The article is shown, and a fresh copy is fetched in the background.
    pub stale: bool,
    pub article: Option<ReaderArticle>,
    pub note: Option<String>,
    pub related: Vec<Card>,
}

impl ReaderData {
    pub fn empty() -> Self {
        ReaderData {
            loading: false,
            stale: false,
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
/// `found.Researchers` or `(HAI).The`. Only a lowercase letter (or closing
/// bracket/quote) before the period and an uppercase letter after it are
/// changed, so `U.S.` and `3.5` stay intact.
fn fix_merged_sentences(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    for (i, &ch) in chars.iter().enumerate() {
        out.push(ch);
        if ch == '.' {
            let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
            let next = chars.get(i + 1).copied();
            if let (Some(p), Some(n)) = (prev, next) {
                let ends_word = p.is_ascii_lowercase() || matches!(p, ')' | ']' | '"' | '\u{201D}');
                if ends_word && n.is_ascii_uppercase() {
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

/// Tags that start or end one text block. A block boundary flushes the text
/// collected so far, so two blocks can never glue together.
fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "section"
            | "article"
            | "main"
            | "header"
            | "footer"
            | "aside"
            | "blockquote"
            | "pre"
            | "figure"
            | "figcaption"
            | "li"
            | "ul"
            | "ol"
            | "dl"
            | "dt"
            | "dd"
            | "table"
            | "thead"
            | "tbody"
            | "tr"
            | "td"
            | "th"
            | "br"
            | "hr"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
    )
}

/// Tags whose inner text is not article prose.
fn is_skip_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "noscript" | "svg" | "iframe" | "video" | "audio" | "figure" | "figcaption"
    )
}

fn flush_block(buf: &mut String, out: &mut Vec<String>) {
    if buf.trim().is_empty() {
        buf.clear();
        return;
    }
    let decoded = crate::feeds::decode_entities(buf);
    let text = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text.is_empty() {
        out.push(fix_merged_sentences(&text));
    }
    buf.clear();
}

/// Turn cleaned article HTML into separate paragraphs. Each `<p>`, `<h2>`,
/// `<h3>`, `<blockquote>`, `<li>` and other block tag starts a new block.
/// Inline markup (`<em>`, `<a>`, ...) stays inside the current block.
pub fn html_to_paragraphs(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut skip_tag: Option<String> = None;
    let mut skip_depth = 0usize;
    let mut i = 0usize;
    while i < html.len() {
        let ch = html[i..].chars().next().unwrap();
        if ch == '<' {
            if html[i..].starts_with("<!--") {
                match html[i + 4..].find("-->") {
                    Some(end) => i += 4 + end + 3,
                    None => break,
                }
                continue;
            }
            let Some(rel_end) = html[i..].find('>') else {
                break;
            };
            let raw = &html[i + 1..i + rel_end];
            let closing = raw.starts_with('/');
            let name: String = raw
                .trim_start_matches('/')
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            let self_closing = raw.trim_end().ends_with('/');
            if !name.is_empty() && is_block_tag(&name) {
                flush_block(&mut buf, &mut out);
            }
            if let Some(skip) = skip_tag.clone() {
                if name == skip {
                    if closing {
                        skip_depth = skip_depth.saturating_sub(1);
                    } else if !self_closing {
                        skip_depth += 1;
                    }
                    if skip_depth == 0 {
                        skip_tag = None;
                    }
                }
            } else if !name.is_empty() && is_skip_tag(&name) && !closing && !self_closing {
                skip_tag = Some(name);
                skip_depth = 1;
            }
            i += rel_end + 1;
            continue;
        }
        if skip_depth == 0 {
            buf.push(ch);
        }
        i += ch.len_utf8();
    }
    flush_block(&mut buf, &mut out);
    out
}

/// True when stored text is one long line with two sentences glued together,
/// as saved by older builds. Such text is shown but fetched again.
fn looks_glued(content: &str) -> bool {
    if content.chars().count() < MIN_CONTENT_CHARS || content.contains('\n') {
        return false;
    }
    let chars: Vec<char> = content.chars().collect();
    chars.windows(3).any(|w| {
        w[1] == '.'
            && (w[0].is_ascii_lowercase() || matches!(w[0], ')' | ']' | '"' | '\u{201D}'))
            && w[2].is_ascii_uppercase()
    })
}

/// Index where the desktop right column starts. Both columns get about the
/// same amount of text. A hero image at the top of the right column counts
/// as extra weight on that side.
pub fn column_split(paragraphs: &[String], with_image: bool) -> usize {
    let n = paragraphs.len();
    if n <= 1 {
        return n;
    }
    let weights: Vec<usize> = paragraphs
        .iter()
        .map(|p| p.split_whitespace().count().max(1))
        .collect();
    let total: usize = weights.iter().sum();
    // A 16:9 image in a half-width column is about 11 lines of body text.
    let image_weight = if with_image { 140 } else { 0 };
    let mut best = 1usize;
    let mut best_diff = usize::MAX;
    let mut left = 0usize;
    for k in 1..n {
        left += weights[k - 1];
        let right = total - left + image_weight;
        let diff = left.abs_diff(right);
        if diff < best_diff {
            best_diff = diff;
            best = k;
        }
    }
    best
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
                stale: false,
                article: None,
                note: Some("Article not found.".to_string()),
                related: Vec::new(),
            }
        }
    };
    let stale = full.content.as_deref().map(looks_glued).unwrap_or(false);
    let paragraphs = full
        .content
        .as_deref()
        .map(split_paragraphs)
        .unwrap_or_default();
    let has_content = !paragraphs.is_empty();
    let related = refresh::related_cards(full.id, full.section_id, 5);
    ReaderData {
        loading: !has_content,
        stale: has_content && stale,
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
        if !looks_glued(content) {
            let p = split_paragraphs(content);
            if !p.is_empty() {
                return Ok((p, full.byline.clone()));
            }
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
    // Parse the block tags of the cleaned HTML, not text_content: dom_smoothie
    // joins adjacent blocks without spaces in text_content.
    let mut paragraphs = html_to_paragraphs(&article.content);
    if paragraphs.is_empty() {
        paragraphs = split_paragraphs(&article.text_content);
    }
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

    #[test]
    fn merged_sentences_after_brackets_get_a_space() {
        let paras = split_paragraphs("venture (HAI).The most common forecasts are wrong.");
        assert_eq!(paras[0], "venture (HAI). The most common forecasts are wrong.");
    }

    #[test]
    fn adjacent_paragraphs_stay_separate() {
        let paras = html_to_paragraphs("<p>Ends in 2026.</p><p>So what comes next?</p>");
        assert_eq!(paras, vec!["Ends in 2026.", "So what comes next?"]);
    }

    #[test]
    fn heading_and_body_stay_separate_blocks() {
        let html = "<div><h3>More spending by Big Tech</h3><p>US investment bank Goldman Sachs said.</p></div>";
        let paras = html_to_paragraphs(html);
        assert_eq!(
            paras,
            vec![
                "More spending by Big Tech",
                "US investment bank Goldman Sachs said."
            ]
        );
    }

    #[test]
    fn inline_tags_entities_and_skipped_tags() {
        let html = "<p>Hello <em>bold</em> &amp; world.</p><figure><img src=\"x\"><figcaption>Photo: X</figcaption></figure><blockquote><p>Quoted words.</p></blockquote>";
        let paras = html_to_paragraphs(html);
        assert_eq!(
            paras,
            vec!["Hello bold & world.", "Quoted words."]
        );
    }

    #[test]
    fn min_read_counts_all_paragraphs() {
        let paras: Vec<String> = (0..3).map(|_| "word ".repeat(100)).collect();
        let joined = paras.join(" ");
        assert_eq!(min_read(&joined), 2);
    }

    #[test]
    fn glued_legacy_content_is_detected() {
        let glued = format!("{} (HAI).The rest of the story.", "word ".repeat(80));
        assert!(looks_glued(&glued));
        let clean = format!("{} (HAI). The rest of the story.", "word ".repeat(80));
        assert!(!looks_glued(&clean));
        assert!(!looks_glued("short.Tail"));
    }

    #[test]
    fn column_split_balances_both_columns() {
        let paras = vec![
            "word ".repeat(100),
            "word ".repeat(50),
            "word ".repeat(50),
        ];
        assert_eq!(column_split(&paras, false), 1);
        let even = vec!["word ".repeat(60), "word ".repeat(60)];
        assert_eq!(column_split(&even, false), 1);
        assert_eq!(column_split(&paras[..1], true), 1);
    }
}
