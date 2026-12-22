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
    saved INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_articles_published ON articles(published_at);
CREATE INDEX IF NOT EXISTS idx_articles_url ON articles(url);
CREATE TABLE IF NOT EXISTS article_sources (
    article_id INTEGER NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
    source_id INTEGER NOT NULL,
    PRIMARY KEY (article_id, source_id)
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

pub fn init(db_path: &Path) -> Result<(), String> {
    if DB.get().is_some() {
        return Ok(());
    }
    if let Some(parent) = db_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(db_path).map_err(es)?;
    conn.execute_batch("PRAGMA foreign_keys = ON;").map_err(es)?;
    conn.execute_batch(SCHEMA).map_err(es)?;
    seed(&conn)?;
    let _ = DB.set(Mutex::new(conn));
    Ok(())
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
    pub dedupe_key: String,
    pub title: String,
    pub excerpt: String,
    pub source_id: i64,
    pub source_name: String,
    pub section_id: i64,
    pub published_at: i64,
    pub image_url: Option<String>,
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
    if existing.is_none() {
        existing = find_id(conn, "dedupe_key", &a.dedupe_key)?;
    }
    if let Some(id) = existing {
        let _ = conn.execute(
            "INSERT OR IGNORE INTO article_sources (article_id, source_id) VALUES (?1, ?2)",
            params![id, a.source_id],
        );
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
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO articles (url, dedupe_key, title, excerpt, source_name, section_id, published_at, fetched_at, image_url)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            a.url,
            a.dedupe_key,
            a.title,
            a.excerpt,
            a.source_name,
            a.section_id,
            a.published_at,
            now(),
            a.image_url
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
             WHERE a.read = 0 AND a.published_at >= ?1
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
        .prepare("SELECT COUNT(*) FROM articles WHERE published_at > ?1")
        .map_err(es)?;
    let mut rows = stmt.query(params![since]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(row) => row.get(0).map_err(es),
        None => Ok(0),
    }
}

pub fn unread_counts(conn: &Connection, min_published: i64) -> Result<Vec<(String, i64)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.name, COUNT(a.id)
             FROM sections s
             LEFT JOIN articles a
               ON a.section_id = s.id AND a.read = 0 AND a.published_at >= ?1
             GROUP BY s.id
             ORDER BY s.position, s.id",
        )
        .map_err(es)?;
    let rows = stmt
        .query_map(params![min_published], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(es)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(es)?);
    }
    Ok(out)
}

/// (article url, image url from the feed) when the article still needs an image.
pub fn image_job(conn: &Connection, id: i64) -> Result<Option<(String, Option<String>)>, String> {
    let mut stmt = conn
        .prepare("SELECT url, image_url FROM articles WHERE id = ?1 AND image_path IS NULL AND image_tried = 0")
        .map_err(es)?;
    let mut rows = stmt.query(params![id]).map_err(es)?;
    match rows.next().map_err(es)? {
        Some(row) => Ok(Some((row.get(0).map_err(es)?, row.get(1).map_err(es)?))),
        None => Ok(None),
    }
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
