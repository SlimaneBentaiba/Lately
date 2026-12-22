use crate::db;
use crate::feeds;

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
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReaderData {
    pub loading: bool,
    pub article: Option<ReaderArticle>,
    pub note: Option<String>,
}

impl ReaderData {
    pub fn empty() -> Self {
        ReaderData {
            loading: false,
            article: None,
            note: None,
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

pub fn split_paragraphs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for block in text.split('\n') {
        let p = block.split_whitespace().collect::<Vec<_>>().join(" ");
        if !p.is_empty() {
            out.push(p);
        }
    }
    out
}

fn base_data(full: &db::ArticleFull, paragraphs: Vec<String>) -> ReaderArticle {
    let image = full
        .image_path
        .as_ref()
        .and_then(|p| {
            std::fs::read(crate::refresh::data_dir().join("images").join(p)).ok()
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
            }
        }
    };
    let paragraphs = full
        .content
        .as_deref()
        .map(split_paragraphs)
        .unwrap_or_default();
    let has_content = !paragraphs.is_empty();
    ReaderData {
        loading: !has_content,
        article: Some(base_data(&full, paragraphs)),
        note: None,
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
    #[cfg(target_os = "android")]
    {
        android_open_url(url);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = open::that(url);
    }
}

#[cfg(target_os = "android")]
fn android_open_url(url: &str) {
    use jni::objects::{JObject, JValue};

    let run = |env: &mut jni::JNIEnv, context: &JObject| -> Option<()> {
        let uri_class = env.find_class("android/net/Uri").ok()?;
        let jurl = env.new_string(url).ok()?;
        let uri = env
            .call_static_method(
                &uri_class,
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&JObject::from(jurl))],
            )
            .ok()?
            .l()
            .ok()?;
        let action = env.new_string("android.intent.action.VIEW").ok()?;
        let intent = env
            .new_object(
                "android/content/Intent",
                "(Ljava/lang/String;Landroid/net/Uri;)V",
                &[
                    JValue::Object(&JObject::from(action)),
                    JValue::Object(&uri),
                ],
            )
            .ok()?;
        // FLAG_ACTIVITY_NEW_TASK = 0x10000000
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(0x1000_0000)],
        )
        .ok()?;
        env.call_method(
            context,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )
        .ok()?;
        Some(())
    };

    let ctx = ndk_context::android_context();
    if let Ok(vm) = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) } {
        if let Ok(mut env) = vm.attach_current_thread() {
            let context = unsafe { JObject::from_raw(ctx.context() as jni::sys::jobject) };
            let _ = run(&mut env, &context);
        }
    }
}
