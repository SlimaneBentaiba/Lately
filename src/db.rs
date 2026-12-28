use rusqlite::{params, Connection};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Default feeds. Every URL was tested and returned a valid feed.
/// (name, [(source name, feed URL)])
pub const DEFAULT_SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "Algeria",
        &[
            (
                "AllAfrica Algeria",
                "https://allafrica.com/tools/headlines/rdf/algeria/headlines.rdf",
            ),
            (
                "Google News Algeria",
                "https://news.google.com/rss/search?q=Algeria&hl=en-US&gl=US&ceid=US:en",
            ),
        ],
    ),
    (
        "World",
        &[
            ("BBC World", "https://feeds.bbci.co.uk/news/world/rss.xml"),
            ("Al Jazeera", "https://www.aljazeera.com/xml/rss/all.xml"),
            ("The Guardian World", "https://www.theguardian.com/world/rss"),
        ],
    ),
    (
        "Technology",
        &[
            (
                "BBC Technology",
                "https://feeds.bbci.co.uk/news/technology/rss.xml",
            ),
            ("TechCrunch", "https://techcrunch.com/feed/"),
            ("The Verge", "https://www.theverge.com/rss/index.xml"),
            (
                "Ars Technica",
                "https://feeds.arstechnica.com/arstechnica/index",
            ),
        ],
    ),
];

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sections (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    position INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS sources (
    id INTEGER PRIMARY KEY,
    section_id INTEGER NOT NULL REFERENCES sections(id),
    name TEXT NOT NULL,
    url TEXT NOT NULL UNIQUE,
    enabled INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS articles (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL,
    dedupe_key TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    excerpt TEXT NOT NULL DEFAULT '',
    source_name TEXT NOT NULL,
    section_id INTEGER NOT NULL REFERENCES sections(id),
    published_at INTEGER NOT NULL,
    fetched_at INTEGER NOT NULL,
    image_url TEXT,
    image_path TEXT,
    image_tried INTEGER NOT NULL DEFAULT 0,
    score REAL NOT NULL DEFAULT 0,
    read INTEGER NOT NULL DEFAULT 0,
    saved INTEGER NOT NULL DEFAULT 0,
    date_unverified INTEGER NOT NULL DEFAULT 0,
    date_checked INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_articles_published ON articles(published_at);
CREATE INDEX IF NOT EXISTS idx_articles_url ON articles(url);
CREATE TABLE IF NOT EXISTS article_sources (
    article_id INTEGER NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
    source_id INTEGER NOT NULL,
    PRIMARY KEY (article_id, source_id)
);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS translations (
    block_key TEXT NOT NULL,
    lang TEXT NOT NULL,
    target TEXT NOT NULL,
    PRIMARY KEY (block_key, lang)
);
CREATE TABLE IF NOT EXISTS summaries (
    key TEXT PRIMARY KEY,
    text TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS source_status (
    source_id INTEGER PRIMARY KEY,
    last_attempt INTEGER NOT NULL DEFAULT 0,
    last_success INTEGER NOT NULL DEFAULT 0,
    last_error TEXT NOT NULL DEFAULT ''
);
";

static DB: OnceLock<Mutex<Connection>> = OnceLock::new();

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn es(e: rusqlite::Error) -> String {
    e.to_string()
}

fn apply_migrations(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("PRAGMA foreign_keys = ON;").map_err(es)?;
    conn.execute_batch(SCHEMA).map_err(es)?;
    // Migrations for databases created by older versions. Ignore "duplicate column".
    let _ = conn.execute("ALTER TABLE articles ADD COLUMN content TEXT", []);
    let _ = conn.execute("ALTER TABLE articles ADD COLUMN byline TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE articles ADD COLUMN score_source TEXT NOT NULL DEFAULT ''",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE articles ADD COLUMN canonical_url TEXT NOT NULL DEFAULT ''",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE articles ADD COLUMN date_unverified INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE articles ADD COLUMN date_checked INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_articles_canonical ON articles(canonical_url)",
        [],
    );
    migrate_settings(conn);
    Ok(())
}

pub fn init(db_path: &Path) -> Result<(), String> {
    if DB.get().is_some() {
        return Ok(());
    }
    if let Some(parent) = db_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(db_path).map_err(es)?;
    apply_migrations(&conn)?;
    seed(&conn)?;
    let _ = DB.set(Mutex::new(conn));
    Ok(())
}

/// One-time, backward-compatible move of the single legacy API key to the
/// provider that was selected when the old settings were saved. Legacy rows
/// are never deleted. If the old provider cannot be determined, the key stays
/// as an unassigned legacy credential and the user is asked to assign it.
pub(crate) fn migrate_settings(conn: &Connection) {
    if meta_get(conn, "settings_schema_version")
        .ok()
        .flatten()
        .as_deref()
        == Some("2")
    {
        return;
    }
    let legacy_key = setting_get(conn, "ai_api_key")
        .ok()
        .flatten()
        .unwrap_or_default()
        .trim()
        .to_string();
    if !legacy_key.is_empty() {
        let preset = setting_get(conn, "ai_preset")
            .ok()
            .flatten()
            .unwrap_or_default()
            .trim()
            .to_string();
        let known = crate::ai::PRESETS.iter().any(|p| p.id == preset);
        if known {
            let key_name = format!("ai_provider.{preset}.api_key");
            let existing = setting_get(conn, &key_name)
                .ok()
                .flatten()
                .unwrap_or_default();
            if existing.trim().is_empty() {
                let _ = setting_set(conn, &key_name, &legacy_key);
            }
            if let Ok(Some(base)) = setting_get(conn, "ai_base_url") {
                let base = base.trim();
                let base_name = format!("ai_provider.{preset}.base_url");
                let existing = setting_get(conn, &base_name)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                if !base.is_empty() && existing.trim().is_empty() {
                    let _ = setting_set(conn, &base_name, base);
                }
            }
            if let Ok(Some(model)) = setting_get(conn, "ai_model") {
                let model = model.trim();
                let model_name = format!("ai_provider.{preset}.model");
                let existing = setting_get(conn, &model_name)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                if !model.is_empty() && existing.trim().is_empty() {
                    let _ = setting_set(conn, &model_name, model);
                }
            }
        } else {
            // Provider is not known: keep the key as unassigned, never drop it.
            let _ = meta_set(conn, "legacy_key_unassigned", "1");
        }
    }
    let _ = meta_set(conn, "settings_schema_version", "2");
}

#[cfg(test)]
/// In-memory database with the full schema for unit tests.
pub fn memory_conn() -> Connection {
    let conn = Connection::open_in_memory().expect("open memory database");
    apply_migrations(&conn).expect("migrate memory database");
    seed(&conn).expect("seed memory database");
    conn
}

pub fn with_conn<T>(f: impl FnOnce(&mut Connection) -> Result<T, String>) -> Result<T, String> {
    let m = DB.get().ok_or_else(|| "database is not open".to_string())?;
    let mut conn = m
        .lock()
        .map_err(|_| "database lock failed".to_string())?;
    f(&mut conn)
}

fn seed(conn: &Connection) -> Result<(), String> {
    for (pos, (name, _)) in DEFAULT_SECTIONS.iter().enumerate() {
        conn.execute(
            "INSERT OR IGNORE INTO sections (name, position) VALUES (?1, ?2)",
            params![*name, pos as i64],
        )
        .map_err(es)?;
    }
    for (name, feeds) in DEFAULT_SECTIONS.iter() {
        let mut stmt = conn
            .prepare("SELECT id FROM sections WHERE name = ?1")
            .map_err(es)?;
        let mut rows = stmt.query(params![*name]).map_err(es)?;
        let section_id: i64 = match rows.next().map_err(es)? {
            Some(row) => row.get(0).map_err(es)?,
            None => continue,
        };
        for (sname, url) in feeds.iter() {
            conn.execute(
                "INSERT OR IGNORE INTO sources (section_id, name, url) VALUES (?1, ?2, ?3)",
                params![section_id, *sname, *url],
            )
            .map_err(es)?;
        }
    }
    Ok(())
}

pub struct SourceRow {
    pub id: i64,
    pub section_id: i64,
    pub name: String,
    pub url: String,
}

pub fn sections(conn: &Connection) -> Result<Vec<(i64, String)>, String> {
    let mut stmt = conn
        .prepare("SELECT id, name FROM sections ORDER BY position, id")
        .map_err(es)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(es)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(es)?);
    }
    Ok(out)
}

pub fn sources(conn: &Connection) -> Result<Vec<SourceRow>, String> {
    let mut stmt = conn
        .prepare("SELECT id, section_id, name, url FROM sources WHERE enabled = 1 ORDER BY id")
        .map_err(es)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SourceRow {
                id: r.get(0)?,
                section_id: r.get(1)?,
                name: r.get(2)?,
                url: r.get(3)?,
            })
        })
        .map_err(es)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(es)?);
    }
    Ok(out)
}

pub fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    let mut stmt = conn
        .prepare("SELECT value FROM meta WHERE key = ?1")
        .map_err(es)?;
    let mut rows = stmt.query(params![key]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(row) => Ok(Some(row.get(0).map_err(es)?)),
        None => Ok(None),
    }
}

pub fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(es)?;
    Ok(())
}

pub struct NewArticle {
    pub url: String,
    pub canonical_url: String,
    pub dedupe_key: String,
    pub title: String,
    pub excerpt: String,
    pub source_id: i64,
    pub source_name: String,
    pub section_id: i64,
    pub published_at: i64,
    pub image_url: Option<String>,
    /// True when the feed date is missing. The article stays hidden from
    /// Home and New counts until a page date verifies it.
    pub date_unverified: bool,
}

fn find_id(conn: &Connection, column: &str, value: &str) -> Result<Option<i64>, String> {
    let sql = format!("SELECT id FROM articles WHERE {column} = ?1 LIMIT 1");
    let mut stmt = conn.prepare(&sql).map_err(es)?;
    let mut rows = stmt.query(params![value]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(row) => Ok(Some(row.get(0).map_err(es)?)),
        None => Ok(None),
    }
}

/// Insert an article, or merge it into an existing copy of the same story.
pub fn insert_article(conn: &Connection, a: &NewArticle) -> Result<i64, String> {
    let mut existing = find_id(conn, "url", &a.url)?;
    if existing.is_none() && !a.canonical_url.is_empty() {
        existing = find_id(conn, "canonical_url", &a.canonical_url)?;
    }
    if existing.is_none() {
        existing = find_id(conn, "dedupe_key", &a.dedupe_key)?;
    }
    if let Some(id) = existing {
        let _ = conn.execute(
            "INSERT OR IGNORE INTO article_sources (article_id, source_id) VALUES (?1, ?2)",
            params![id, a.source_id],
        );
        if !a.canonical_url.is_empty() {
            let _ = conn.execute(
                "UPDATE articles SET canonical_url = ?1 WHERE id = ?2 AND canonical_url = ''",
                params![a.canonical_url, id],
            );
        }
        if let Some(img) = &a.image_url {
            let _ = conn.execute(
                "UPDATE articles SET image_url = ?1 WHERE id = ?2 AND (image_url IS NULL OR image_url = '')",
                params![img, id],
            );
        }
        if !a.excerpt.is_empty() {
            let _ = conn.execute(
                "UPDATE articles SET excerpt = ?1 WHERE id = ?2 AND excerpt = ''",
                params![a.excerpt, id],
            );
        }
        if !a.date_unverified {
            let _ = conn.execute(
                "UPDATE articles SET published_at = ?1, date_unverified = 0 WHERE id = ?2 AND date_unverified = 1",
                params![a.published_at, id],
            );
        }
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO articles (url, canonical_url, dedupe_key, title, excerpt, source_name, section_id, published_at, fetched_at, image_url, date_unverified)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            a.url,
            a.canonical_url,
            a.dedupe_key,
            a.title,
            a.excerpt,
            a.source_name,
            a.section_id,
            a.published_at,
            now(),
            a.image_url,
            if a.date_unverified { 1i64 } else { 0i64 }
        ],
    )
    .map_err(es)?;
    let id = conn.last_insert_rowid();
    conn.execute(
        "INSERT OR IGNORE INTO article_sources (article_id, source_id) VALUES (?1, ?2)",
        params![id, a.source_id],
    )
    .map_err(es)?;
    Ok(id)
}

/// Record the result of fetching one source, so a failed source never looks fresh.
pub fn source_status_set(
    conn: &Connection,
    source_id: i64,
    ok: bool,
    error_category: &str,
    ts: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO source_status (source_id, last_attempt, last_success, last_error)
         VALUES (?1, ?2, CASE WHEN ?3 THEN ?2 ELSE 0 END, ?4)
         ON CONFLICT(source_id) DO UPDATE SET
           last_attempt = excluded.last_attempt,
           last_success = CASE WHEN ?3 THEN excluded.last_attempt ELSE source_status.last_success END,
           last_error = excluded.last_error",
        params![source_id, ts, if ok { 1i64 } else { 0i64 }, error_category],
    )
    .map_err(es)?;
    Ok(())
}

pub struct ArticleRow {
    pub id: i64,
    pub title: String,
    pub excerpt: String,
    pub source_name: String,
    pub section_id: i64,
    pub section_name: String,
    pub published_at: i64,
    pub image_path: Option<String>,
    pub score: f64,
    pub source_count: i64,
}

impl Clone for ArticleRow {
    fn clone(&self) -> Self {
        ArticleRow {
            id: self.id,
            title: self.title.clone(),
            excerpt: self.excerpt.clone(),
            source_name: self.source_name.clone(),
            section_id: self.section_id,
            section_name: self.section_name.clone(),
            published_at: self.published_at,
            image_path: self.image_path.clone(),
            score: self.score,
            source_count: self.source_count,
        }
    }
}

/// Unread articles published since `min_published`.
pub fn unread_articles(conn: &Connection, min_published: i64) -> Result<Vec<ArticleRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.title, a.excerpt, a.source_name, a.section_id, a.published_at, a.image_path, a.score,
                    (SELECT COUNT(*) FROM article_sources x WHERE x.article_id = a.id)
             FROM articles a
             WHERE a.read = 0 AND a.date_unverified = 0 AND a.published_at >= ?1
             ORDER BY a.published_at DESC",
        )
        .map_err(es)?;
    let rows = stmt
        .query_map(params![min_published], |r| {
            Ok(ArticleRow {
                id: r.get(0)?,
                title: r.get(1)?,
                excerpt: r.get(2)?,
                source_name: r.get(3)?,
                section_id: r.get(4)?,
                section_name: String::new(),
                published_at: r.get(5)?,
                image_path: r.get(6)?,
                score: r.get(7)?,
                source_count: r.get(8)?,
            })
        })
        .map_err(es)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(es)?);
    }
    Ok(out)
}

pub fn count_new(conn: &Connection, since: i64) -> Result<i64, String> {
    let mut stmt = conn
        .prepare("SELECT COUNT(*) FROM articles WHERE published_at > ?1 AND date_unverified = 0")
        .map_err(es)?;
    let mut rows = stmt.query(params![since]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(row) => row.get(0).map_err(es),
        None => Ok(0),
    }
}

pub fn unread_counts(conn: &Connection, min_published: i64) -> Result<Vec<(i64, String, i64)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.name, COUNT(a.id)
             FROM sections s
             LEFT JOIN articles a
               ON a.section_id = s.id AND a.read = 0 AND a.date_unverified = 0 AND a.published_at >= ?1
             GROUP BY s.id
             ORDER BY s.position, s.id",
        )
        .map_err(es)?;
    let rows = stmt
        .query_map(params![min_published], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(es)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(es)?);
    }
    Ok(out)
}

/// Unread articles of one section, newest first.
pub fn section_articles(
    conn: &Connection,
    section_id: i64,
    min_published: i64,
) -> Result<Vec<ArticleRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.title, a.excerpt, a.source_name, a.section_id, a.published_at, a.image_path, a.score,
                    (SELECT COUNT(*) FROM article_sources x WHERE x.article_id = a.id)
             FROM articles a
             WHERE a.read = 0 AND a.date_unverified = 0 AND a.published_at >= ?1 AND a.section_id = ?2
             ORDER BY a.published_at DESC",
        )
        .map_err(es)?;
    let rows = stmt
        .query_map(params![min_published, section_id], |r| {
            Ok(ArticleRow {
                id: r.get(0)?,
                title: r.get(1)?,
                excerpt: r.get(2)?,
                source_name: r.get(3)?,
                section_id: r.get(4)?,
                section_name: String::new(),
                published_at: r.get(5)?,
                image_path: r.get(6)?,
                score: r.get(7)?,
                source_count: r.get(8)?,
            })
        })
        .map_err(es)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(es)?);
    }
    Ok(out)
}

/// Related stories for an article: same section first, then other sections,
/// by relevance and recency. The article itself is excluded.
pub fn related_articles(
    conn: &Connection,
    article_id: i64,
    section_id: i64,
    min_published: i64,
    limit: i64,
) -> Result<Vec<ArticleRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.title, a.excerpt, a.source_name, a.section_id, a.published_at, a.image_path, a.score,
                    (SELECT COUNT(*) FROM article_sources x WHERE x.article_id = a.id), s.name
             FROM articles a JOIN sections s ON s.id = a.section_id
             WHERE a.id != ?1 AND a.date_unverified = 0 AND a.published_at >= ?2
             ORDER BY CASE WHEN a.section_id = ?3 THEN 0 ELSE 1 END, a.score DESC, a.published_at DESC
             LIMIT ?4",
        )
        .map_err(es)?;
    let rows = stmt
        .query_map(params![article_id, min_published, section_id, limit], |r| {
            Ok(ArticleRow {
                id: r.get(0)?,
                title: r.get(1)?,
                excerpt: r.get(2)?,
                source_name: r.get(3)?,
                section_id: r.get(4)?,
                published_at: r.get(5)?,
                image_path: r.get(6)?,
                score: r.get(7)?,
                source_count: r.get(8)?,
                section_name: r.get(9)?,
            })
        })
        .map_err(es)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(es)
}

/// Saved articles, newest first (desktop Saved page).
pub fn saved_articles(conn: &Connection) -> Result<Vec<ArticleRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, title, excerpt, source_name, section_id, published_at
             FROM articles WHERE saved = 1 ORDER BY published_at DESC",
        )
        .map_err(es)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(ArticleRow {
                id: r.get(0)?,
                title: r.get(1)?,
                excerpt: r.get(2)?,
                source_name: r.get(3)?,
                section_id: r.get(4)?,
                section_name: String::new(),
                published_at: r.get(5)?,
                image_path: None,
                score: 0.0,
                source_count: 1,
            })
        })
        .map_err(es)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(es)
}

pub struct ArticleFull {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub excerpt: String,
    pub source_name: String,
    pub section_id: i64,
    pub section_name: String,
    pub published_at: i64,
    pub content: Option<String>,
    pub byline: Option<String>,
    pub saved: bool,
    pub image_path: Option<String>,
}

pub fn article_full(conn: &Connection, id: i64) -> Result<Option<ArticleFull>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.url, a.title, a.excerpt, a.source_name, a.section_id, s.name, a.published_at, a.content, a.byline, a.saved, a.image_path
             FROM articles a JOIN sections s ON s.id = a.section_id
             WHERE a.id = ?1",
        )
        .map_err(es)?;
    let mut rows = stmt.query(params![id]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(r) => Ok(Some(ArticleFull {
            id: r.get(0).map_err(es)?,
            url: r.get(1).map_err(es)?,
            title: r.get(2).map_err(es)?,
            excerpt: r.get(3).map_err(es)?,
            source_name: r.get(4).map_err(es)?,
            section_id: r.get(5).map_err(es)?,
            section_name: r.get(6).map_err(es)?,
            published_at: r.get(7).map_err(es)?,
            content: r.get(8).map_err(es)?,
            byline: r.get(9).map_err(es)?,
            saved: r.get::<_, i64>(10).map_err(es)? != 0,
            image_path: r.get(11).map_err(es)?,
        })),
        None => Ok(None),
    }
}

pub fn mark_read(conn: &Connection, id: i64) -> Result<(), String> {
    conn.execute("UPDATE articles SET read = 1 WHERE id = ?1", params![id])
        .map_err(es)?;
    Ok(())
}

pub fn set_saved(conn: &Connection, id: i64, saved: bool) -> Result<(), String> {
    conn.execute(
        "UPDATE articles SET saved = ?1 WHERE id = ?2",
        params![if saved { 1i64 } else { 0i64 }, id],
    )
    .map_err(es)?;
    Ok(())
}

pub fn save_content(
    conn: &Connection,
    id: i64,
    text: &str,
    byline: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "UPDATE articles SET content = ?1, byline = ?2 WHERE id = ?3",
        params![text, byline, id],
    )
    .map_err(es)?;
    Ok(())
}

/// (url, feed image hint, needs_image, needs_date_check) for a page job.
/// A job runs when the article still needs an image or its page date was
/// never checked.
pub fn page_job(
    conn: &Connection,
    id: i64,
) -> Result<Option<(String, Option<String>, bool, bool)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT url, image_url,
                    CASE WHEN image_path IS NULL AND image_tried = 0 THEN 1 ELSE 0 END,
                    CASE WHEN date_checked = 0 THEN 1 ELSE 0 END
             FROM articles WHERE id = ?1",
        )
        .map_err(es)?;
    let mut rows = stmt.query(params![id]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(row) => {
            let url: String = row.get(0).map_err(es)?;
            let hint: Option<String> = row.get(1).map_err(es)?;
            let needs_image = row.get::<_, i64>(2).map_err(es)? != 0;
            let needs_date = row.get::<_, i64>(3).map_err(es)? != 0;
            if !needs_image && !needs_date {
                return Ok(None);
            }
            Ok(Some((url, hint, needs_image, needs_date)))
        }
        None => Ok(None),
    }
}

/// Store a real page publication date. This always marks the article as
/// verified and checked, so an old date hides it from Home and New.
pub fn set_published_verified(conn: &Connection, id: i64, published_at: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE articles SET published_at = ?1, date_unverified = 0, date_checked = 1 WHERE id = ?2",
        params![published_at, id],
    )
    .map_err(es)?;
    Ok(())
}

pub fn set_date_checked(conn: &Connection, id: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE articles SET date_checked = 1 WHERE id = ?1",
        params![id],
    )
    .map_err(es)?;
    Ok(())
}

pub fn set_image(conn: &Connection, id: i64, filename: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE articles SET image_path = ?1, image_tried = 1 WHERE id = ?2",
        params![filename, id],
    )
    .map_err(es)?;
    Ok(())
}

pub fn set_image_tried(conn: &Connection, id: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE articles SET image_tried = 1 WHERE id = ?1",
        params![id],
    )
    .map_err(es)?;
    Ok(())
}

/// Forget all cached images so they are downloaded again with the current rules.
pub fn reset_images(conn: &Connection) -> Result<(), String> {
    conn.execute("UPDATE articles SET image_path = NULL, image_tried = 0", [])
        .map_err(es)?;
    Ok(())
}

pub fn setting_get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    let mut stmt = conn
        .prepare("SELECT value FROM settings WHERE key = ?1")
        .map_err(es)?;
    let mut rows = stmt.query(params![key]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(row) => Ok(Some(row.get(0).map_err(es)?)),
        None => Ok(None),
    }
}

pub fn setting_set(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(es)?;
    Ok(())
}

pub fn translation_get(
    conn: &Connection,
    block_key: &str,
    lang: &str,
) -> Result<Option<String>, String> {
    let mut stmt = conn
        .prepare("SELECT target FROM translations WHERE block_key = ?1 AND lang = ?2")
        .map_err(es)?;
    let mut rows = stmt.query(params![block_key, lang]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(row) => Ok(Some(row.get(0).map_err(es)?)),
        None => Ok(None),
    }
}

pub fn translation_set(
    conn: &Connection,
    block_key: &str,
    lang: &str,
    target: &str,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO translations (block_key, lang, target) VALUES (?1, ?2, ?3)
         ON CONFLICT(block_key, lang) DO UPDATE SET target = excluded.target",
        params![block_key, lang, target],
    )
    .map_err(es)?;
    Ok(())
}

pub fn summary_get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    let mut stmt = conn
        .prepare("SELECT text FROM summaries WHERE key = ?1")
        .map_err(es)?;
    let mut rows = stmt.query(params![key]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(row) => Ok(Some(row.get(0).map_err(es)?)),
        None => Ok(None),
    }
}

pub fn summary_set(conn: &Connection, key: &str, text: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO summaries (key, text) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET text = excluded.text",
        params![key, text],
    )
    .map_err(es)?;
    Ok(())
}

pub struct ScoreRow {
    pub id: i64,
    pub title: String,
    pub excerpt: String,
    pub section_name: String,
}

/// Unread articles that have no relevance score yet (newest first, at most `limit`).
pub fn pending_score_articles(
    conn: &Connection,
    min_published: i64,
    limit: i64,
) -> Result<Vec<ScoreRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.title, a.excerpt, s.name
             FROM articles a JOIN sections s ON s.id = a.section_id
             WHERE a.read = 0 AND a.date_unverified = 0 AND a.published_at >= ?1 AND a.score_source = ''
             ORDER BY a.published_at DESC
             LIMIT ?2",
        )
        .map_err(es)?;
    let rows = stmt
        .query_map(params![min_published, limit], |r| {
            Ok(ScoreRow {
                id: r.get(0)?,
                title: r.get(1)?,
                excerpt: r.get(2)?,
                section_name: r.get(3)?,
            })
        })
        .map_err(es)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(es)?);
    }
    Ok(out)
}

/// Unread articles whose score can still be refined by AI.
pub fn ai_score_candidates(
    conn: &Connection,
    min_published: i64,
    limit: i64,
) -> Result<Vec<ScoreRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.title, a.excerpt, s.name
             FROM articles a JOIN sections s ON s.id = a.section_id
             WHERE a.read = 0 AND a.date_unverified = 0 AND a.published_at >= ?1 AND a.score_source != 'ai'
             ORDER BY a.published_at DESC
             LIMIT ?2",
        )
        .map_err(es)?;
    let rows = stmt
        .query_map(params![min_published, limit], |r| {
            Ok(ScoreRow {
                id: r.get(0)?,
                title: r.get(1)?,
                excerpt: r.get(2)?,
                section_name: r.get(3)?,
            })
        })
        .map_err(es)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(es)?);
    }
    Ok(out)
}

pub fn set_score(conn: &Connection, id: i64, score: f64, source: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE articles SET score = ?1, score_source = ?2 WHERE id = ?3",
        params![score, source, id],
    )
    .map_err(es)?;
    Ok(())
}

/// Clear stored scores so the next refresh scores unread articles again.
pub fn reset_scores(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "UPDATE articles SET score = 0, score_source = '' WHERE read = 0",
        [],
    )
    .map_err(es)?;
    Ok(())
}

/// (title, excerpt) of unread articles published after `since`.
pub fn new_articles_since(
    conn: &Connection,
    since: i64,
    section_id: Option<i64>,
    limit: i64,
) -> Result<Vec<(String, String)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT title, excerpt FROM articles
             WHERE date_unverified = 0 AND published_at > ?1 AND read = 0 AND saved = 0
               AND (?2 IS NULL OR section_id = ?2)
             ORDER BY published_at DESC
             LIMIT ?3",
        )
        .map_err(es)?;
    let rows = stmt
        .query_map(params![since, section_id, limit], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(es)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(es)?);
    }
    Ok(out)
}

/// Drop read articles and unread articles older than 7 days. Saved articles stay.
pub fn cleanup(conn: &Connection, now: i64) -> Result<(), String> {
    let cutoff = now - 7 * 86400;
    conn.execute(
        "DELETE FROM article_sources WHERE article_id IN
           (SELECT id FROM articles WHERE saved = 0 AND (read = 1 OR published_at < ?1))",
        params![cutoff],
    )
    .map_err(es)?;
    conn.execute(
        "DELETE FROM articles WHERE saved = 0 AND (read = 1 OR published_at < ?1)",
        params![cutoff],
    )
    .map_err(es)?;
    Ok(())
}
