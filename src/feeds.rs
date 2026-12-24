use crate::db::SourceRow;
use feed_rs::model::Entry;
use reqwest::blocking::Client;
use reqwest::Url;
use std::time::Duration;

pub const MAX_FEED_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;

pub fn build_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(10))
        .user_agent("Mozilla/5.0 (Linux; Android 14) Lately/0.1")
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()
        .map_err(|e| e.to_string())
}

pub struct FetchedEntry {
    pub title: String,
    pub url: String,
    pub excerpt: String,
    pub image_url: Option<String>,
    pub published_at: i64,
}

pub fn download_bytes(client: &Client, url: &str, max: usize) -> Option<Vec<u8>> {
    let resp = client.get(url).send().ok()?.error_for_status().ok()?;
    if let Some(len) = resp.content_length() {
        if len as usize > max {
            return None;
        }
    }
    let bytes = resp.bytes().ok()?;
    if bytes.len() > max {
        return None;
    }
    Some(bytes.to_vec())
}

pub fn fetch_feed(client: &Client, src: &SourceRow) -> Result<Vec<FetchedEntry>, String> {
    let bytes =
        download_bytes(client, &src.url, MAX_FEED_BYTES).ok_or_else(|| "download failed".to_string())?;
    let feed = feed_rs::parser::parse(&bytes[..]).map_err(|e| e.to_string())?;
    let now = crate::db::now();
    let mut out = Vec::new();
    for e in feed.entries {
        let title = e
            .title
            .as_ref()
            .map(|t| clean_text(&t.content))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let url = match pick_link(&e) {
            Some(u) => u,
            None => continue,
        };
        let excerpt = excerpt_from(&e);
        let image_url = pick_image(&e);
        let published_at = resolve_timestamp(
            e.published.or(e.updated).map(|d| d.timestamp()),
            now,
        );
        out.push(FetchedEntry {
            title,
            url,
            excerpt,
            image_url,
            published_at,
        });
    }
    Ok(out)
}

/// Normalize an entry timestamp to UTC seconds. Missing or malformed
/// timestamps fall back to now; far-future timestamps are clamped.
pub fn resolve_timestamp(published: Option<i64>, now: i64) -> i64 {
    published.unwrap_or(now).min(now + 3600)
}

fn pick_link(e: &Entry) -> Option<String> {
    let mut fallback = None;
    for l in &e.links {
        if !(l.href.starts_with("http://") || l.href.starts_with("https://")) {
            continue;
        }
        let rel = l.rel.as_deref().unwrap_or("alternate");
        if rel == "alternate" {
            return Some(l.href.clone());
        }
        if fallback.is_none() && rel != "enclosure" && rel != "self" {
            fallback = Some(l.href.clone());
        }
    }
    fallback
}

fn looks_image(url: &str) -> bool {
    let u = url.split('?').next().unwrap_or(url).to_lowercase();
    u.ends_with(".jpg")
        || u.ends_with(".jpeg")
        || u.ends_with(".png")
        || u.ends_with(".webp")
        || u.ends_with(".gif")
}

fn is_image_type(t: &str) -> bool {
    t.to_ascii_lowercase().starts_with("image/")
}

/// Pick the largest image candidate declared in the feed entry.
/// media:content and thumbnails with a width are compared by width;
/// srcset candidates are compared by their width descriptor.
fn pick_image(e: &Entry) -> Option<String> {
    let mut best: Option<(u32, String)> = None;
    let mut offer = |url: String, width: u32| {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        let better = match &best {
            Some((w, _)) => width > *w,
            None => true,
        };
        if better {
            best = Some((width, url));
        }
    };
    for m in &e.media {
        for c in &m.content {
            let url = match &c.url {
                Some(u) => u.as_str().to_string(),
                None => continue,
            };
            let by_type = c
                .content_type
                .as_ref()
                .map(|t| is_image_type(&t.to_string()))
                .unwrap_or(false);
            if by_type || looks_image(&url) {
                offer(url, c.width.unwrap_or(0));
            }
        }
        for th in &m.thumbnails {
            offer(th.image.uri.trim().to_string(), th.image.width.unwrap_or(0));
        }
    }
    for l in &e.links {
        if l.rel.as_deref() == Some("enclosure") {
            let by_type = l
                .media_type
                .as_deref()
                .map(is_image_type)
                .unwrap_or(false);
            if by_type || looks_image(&l.href) {
                offer(l.href.clone(), 0);
            }
        }
    }
    if let Some(body) = e.content.as_ref().and_then(|c| c.body.as_deref()) {
        if let Some((url, width)) = first_img_src(body) {
            offer(url, width);
        }
    }
    for l in &e.links {
        if l.rel.as_deref() == Some("enclosure") {
            continue;
        }
        if looks_image(&l.href) {
            offer(l.href.clone(), 0);
        }
    }
    best.map(|(_, url)| url)
}

/// Read the first <img> in HTML. Prefer the largest srcset candidate.
fn first_img_src(html: &str) -> Option<(String, u32)> {
    let lower = html.to_ascii_lowercase();
    let mut search = 0;
    while let Some(rel) = lower[search..].find("<img") {
        let start = search + rel;
        let end = match html[start..].find('>') {
            Some(e) => start + e,
            None => break,
        };
        let attrs = parse_attrs(&html[start..end]);
        let mut best: Option<(u32, String)> = None;
        if let Some((_, v)) = attrs.iter().find(|(k, _)| k == "srcset") {
            for part in decode_entities(v).split(',') {
                let mut it = part.split_whitespace();
                let url = match it.next() {
                    Some(u) if !u.is_empty() => u.to_string(),
                    _ => continue,
                };
                let width = it
                    .next()
                    .and_then(|d| d.trim_end_matches(['w', 'W']).parse::<u32>().ok())
                    .unwrap_or(0);
                if best.as_ref().map(|(w, _)| width > *w).unwrap_or(true) {
                    best = Some((width, url));
                }
            }
        }
        if best.is_none() {
            if let Some((_, v)) = attrs.iter().find(|(k, _)| k == "src") {
                let url = decode_entities(v.trim());
                let width = attrs
                    .iter()
                    .find(|(k, _)| k == "width")
                    .and_then(|(_, w)| w.parse::<u32>().ok())
                    .unwrap_or(0);
                best = Some((width, url));
            }
        }
        if let Some((width, url)) = best {
            if url.starts_with("http://") || url.starts_with("https://") {
                return Some((url, width));
            }
        }
        search = end + 1;
    }
    None
}

fn excerpt_from(e: &Entry) -> String {
    let raw = e
        .summary
        .as_ref()
        .map(|t| t.content.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| e.content.as_ref().and_then(|c| c.body.clone()))
        .unwrap_or_default();
    let text = clean_text(&raw);
    truncate_chars(&text, 240)
}

pub fn clean_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = decode_entities(&out);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        let semi = after.find(';').filter(|&j| j <= 10);
        let mut consumed = 0;
        if let Some(j) = semi {
            let ent = &after[1..j];
            let rep: Option<char> = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "rsquo" => Some('’'),
                "lsquo" => Some('‘'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "hellip" => Some('…'),
                _ => {
                    if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                    } else if let Some(dec) = ent.strip_prefix('#') {
                        dec.parse::<u32>().ok().and_then(char::from_u32)
                    } else {
                        None
                    }
                }
            };
            if let Some(c) = rep {
                out.push(c);
                consumed = j + 1;
            }
        }
        if consumed == 0 {
            out.push('&');
            rest = &after[1..];
        } else {
            rest = &after[consumed..];
        }
    }
    out.push_str(rest);
    out
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut cut: String = s.chars().take(max).collect();
    if let Some(pos) = cut.rfind(' ') {
        if pos > max / 2 {
            cut.truncate(pos);
        }
    }
    cut.push('…');
    cut
}

/// Fetch the article page and read its og:image meta tag.
pub fn fetch_og_image(client: &Client, page_url: &str) -> Option<String> {
    let resp = client.get(page_url).send().ok()?.error_for_status().ok()?;
    let final_url = resp.url().clone();
    if let Some(len) = resp.content_length() {
        if len as usize > MAX_PAGE_BYTES {
            return None;
        }
    }
    let bytes = resp.bytes().ok()?;
    if bytes.len() > MAX_PAGE_BYTES {
        return None;
    }
    let html = String::from_utf8_lossy(&bytes);
    let raw = find_meta_image(&html)?;
    let resolved = Url::parse(final_url.as_str()).ok()?.join(&raw).ok()?;
    if resolved.scheme() == "http" || resolved.scheme() == "https" {
        Some(resolved.to_string())
    } else {
        None
    }
}

fn find_meta_image(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut search = 0;
    while let Some(rel) = lower[search..].find("<meta") {
        let start = search + rel;
        let end = match html[start..].find('>') {
            Some(e) => start + e,
            None => break,
        };
        let attrs = parse_attrs(&html[start..end]);
        let key = attrs
            .iter()
            .find(|(k, _)| k == "property" || k == "name")
            .map(|(_, v)| v.to_ascii_lowercase());
        if let Some(k) = key {
            if k == "og:image"
                || k == "og:image:url"
                || k == "og:image:secure_url"
                || k == "twitter:image"
            {
                if let Some((_, v)) = attrs.iter().find(|(k, _)| k == "content") {
                    let v = v.trim().to_string();
                    if !v.is_empty() {
                        return Some(v);
                    }
                }
            }
        }
        search = end + 1;
    }
    None
}

fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = tag.as_bytes();
    let mut i = 0;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
        i += 1;
    }
    while i < bytes.len() {
        let loop_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let ks = i;
        while i < bytes.len()
            && bytes[i] != b'='
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'/'
            && bytes[i] != b'>'
        {
            i += 1;
        }
        let key = tag[ks..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            if i == loop_start {
                i += 1;
            }
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            let vs = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let val = tag[vs..i].to_string();
            if i < bytes.len() {
                i += 1;
            }
            if !key.is_empty() {
                attrs.push((key, val));
            }
        } else {
            let vs = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            if !key.is_empty() {
                attrs.push((key, tag[vs..i].to_string()));
            }
        }
    }
    attrs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_html_and_entities() {
        assert_eq!(
            clean_text("<p>Hello&nbsp;<b>world</b> &amp; &#8217;friends&#x2019;</p>"),
            "Hello world & ’friends’"
        );
    }

    #[test]
    fn finds_og_image() {
        let html = r#"<html><head><meta content="/img/a.jpg" property="og:image"></head></html>"#;
        assert_eq!(find_meta_image(html).as_deref(), Some("/img/a.jpg"));
    }

    #[test]
    fn truncates_at_word() {
        assert_eq!(truncate_chars("one two three four", 10), "one two…");
        assert_eq!(truncate_chars("short", 10), "short");
    }

    #[test]
    fn dedupes_title() {
        let k = crate::refresh::dedupe_key("The President Says: New Plan Is Ready", "https://x.test/a");
        assert_eq!(k, "president plan ready");
    }

    #[test]
    fn missing_timestamp_falls_back_to_now_and_future_is_clamped() {
        assert_eq!(resolve_timestamp(None, 10_000), 10_000);
        assert_eq!(resolve_timestamp(Some(9_000), 10_000), 9_000);
        assert_eq!(resolve_timestamp(Some(20_000), 10_000), 13_600);
    }
}
