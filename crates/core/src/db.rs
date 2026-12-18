use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};

use crate::model::*;

const SCHEMA: &[&str] = &[
    // v1
    r#"
    CREATE TABLE posts (
        platform    TEXT NOT NULL,
        post_id     TEXT NOT NULL,
        author      TEXT NOT NULL,
        title       TEXT NOT NULL,
        permalink   TEXT NOT NULL,
        community   TEXT,
        nsfw        INTEGER NOT NULL DEFAULT 0,
        created_at  TEXT,
        first_seen  TEXT NOT NULL,
        PRIMARY KEY (platform, post_id)
    );
    CREATE TABLE post_sources (
        platform    TEXT NOT NULL,
        post_id     TEXT NOT NULL,
        source      TEXT NOT NULL,
        seen_at     TEXT NOT NULL,
        PRIMARY KEY (platform, post_id, source)
    );
    CREATE TABLE media (
        id            INTEGER PRIMARY KEY,
        platform      TEXT NOT NULL,
        post_id       TEXT NOT NULL,
        source        TEXT NOT NULL,
        idx           INTEGER NOT NULL,
        url           TEXT NOT NULL UNIQUE,
        kind          TEXT NOT NULL,
        status        TEXT NOT NULL DEFAULT 'pending',
        hash          TEXT,
        path          TEXT,
        size          INTEGER,
        category      TEXT,
        score         REAL,
        error         TEXT,
        attempts      INTEGER NOT NULL DEFAULT 0,
        downloaded_at TEXT
    );
    CREATE INDEX media_status ON media(status);
    CREATE INDEX media_hash ON media(hash);
    CREATE TABLE sync_runs (
        id          INTEGER PRIMARY KEY,
        started_at  TEXT NOT NULL,
        finished_at TEXT,
        trigger     TEXT NOT NULL,
        new_posts   INTEGER NOT NULL DEFAULT 0,
        new_files   INTEGER NOT NULL DEFAULT 0,
        errors      INTEGER NOT NULL DEFAULT 0,
        message     TEXT
    );
    CREATE TABLE source_state (
        source       TEXT PRIMARY KEY,
        initial_done INTEGER NOT NULL DEFAULT 0,
        last_sync    TEXT
    );
    "#,
    // v2: gallery images were requested as .jpg while Reddit serves them as .jpeg;
    // point those links at .jpeg and queue them again.
    r"
    UPDATE OR IGNORE media
       SET url = substr(url, 1, length(url) - 4) || '.jpeg', status = 'pending', attempts = 0, error = NULL
     WHERE platform = 'reddit' AND status IN ('pending', 'failed')
       AND url LIKE 'https://i.redd.it/%.jpg' AND error LIKE '%404%';
    ",
];

pub const NSFW_SKIP: &str = "nsfw";
pub const MAX_ATTEMPTS: i64 = 3;

pub struct Db {
    conn: Connection,
}

/// A media row waiting to be downloaded, with its post context.
#[derive(Debug, Clone)]
pub struct PendingMedia {
    pub id: i64,
    pub platform: Platform,
    pub source: Source,
    pub post_id: String,
    pub idx: i64,
    pub url: String,
    pub kind: MediaKind,
    pub author: String,
}

const MEDIA_SELECT: &str = "SELECT m.id, m.platform, m.source, m.post_id, p.author, p.title, m.url, m.path,
    m.category, m.score, m.size, m.status, m.error, m.downloaded_at
    FROM media m JOIN posts p ON p.platform = m.platform AND p.post_id = m.post_id";

fn media_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MediaRecord> {
    Ok(MediaRecord {
        id: r.get(0)?,
        platform: Platform::parse(&r.get::<_, String>(1)?).unwrap_or(Platform::Reddit),
        source: Source::parse(&r.get::<_, String>(2)?).unwrap_or(Source::RedditUpvoted),
        post_id: r.get(3)?,
        author: r.get(4)?,
        title: r.get(5)?,
        url: r.get(6)?,
        path: r.get(7)?,
        category: r.get(8)?,
        score: r.get::<_, Option<f64>>(9)?.map(|v| v as f32),
        size: r.get::<_, Option<i64>>(10)?.map(|v| v as u64),
        status: MediaStatus::parse(&r.get::<_, String>(11)?),
        error: r.get(12)?,
        downloaded_at: parse_ts(r.get(13)?),
    })
}

fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

fn parse_ts(s: Option<String>) -> Option<DateTime<Utc>> {
    s.and_then(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|t| t.with_timezone(&Utc))
}

fn kind_str(k: MediaKind) -> &'static str {
    match k {
        MediaKind::Image => "image",
        MediaKind::Gif => "gif",
        MediaKind::Video => "video",
    }
}

fn parse_kind(s: &str) -> MediaKind {
    match s {
        "gif" => MediaKind::Gif,
        "video" => MediaKind::Video,
        _ => MediaKind::Image,
    }
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        for (i, sql) in SCHEMA.iter().enumerate().skip(version as usize) {
            conn.execute_batch(&format!("BEGIN; {sql} PRAGMA user_version = {}; COMMIT;", i + 1))?;
        }
        Ok(Self { conn })
    }

    /// Records the post and its media. Returns true when the post is new for this source.
    pub fn upsert_post(&mut self, post: &Post, source: Source) -> Result<bool> {
        let now = ts(Utc::now());
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO posts (platform, post_id, author, title, permalink, community, nsfw, created_at, first_seen)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                post.platform.as_str(),
                post.id,
                post.author,
                post.title,
                post.permalink,
                post.community,
                post.nsfw,
                post.created_at.map(ts),
                now
            ],
        )?;
        let new = tx.execute(
            "INSERT OR IGNORE INTO post_sources (platform, post_id, source, seen_at) VALUES (?1, ?2, ?3, ?4)",
            params![post.platform.as_str(), post.id, source.as_str(), now],
        )? > 0;
        for (i, m) in post.media.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO media (platform, post_id, source, idx, url, kind) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![post.platform.as_str(), post.id, source.as_str(), i as i64, m.url, kind_str(m.kind)],
            )?;
        }
        tx.commit()?;
        Ok(new)
    }

    pub fn has_post_source(&self, platform: Platform, post_id: &str, source: Source) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM post_sources WHERE platform = ?1 AND post_id = ?2 AND source = ?3",
                params![platform.as_str(), post_id, source.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn pending_media(&self, limit: usize) -> Result<Vec<PendingMedia>> {
        let mut st = self.conn.prepare(
            "SELECT m.id, m.platform, m.source, m.post_id, m.idx, m.url, m.kind, p.author
             FROM media m JOIN posts p ON p.platform = m.platform AND p.post_id = m.post_id
             WHERE m.status = 'pending' AND m.attempts < ?1
             ORDER BY m.id LIMIT ?2",
        )?;
        let rows = st.query_map(params![MAX_ATTEMPTS, limit as i64], |r| {
            Ok(PendingMedia {
                id: r.get(0)?,
                platform: Platform::parse(&r.get::<_, String>(1)?).unwrap_or(Platform::Reddit),
                source: Source::parse(&r.get::<_, String>(2)?).unwrap_or(Source::RedditUpvoted),
                post_id: r.get(3)?,
                idx: r.get(4)?,
                url: r.get(5)?,
                kind: parse_kind(&r.get::<_, String>(6)?),
                author: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn pending_count(&self) -> Result<u64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM media WHERE status = 'pending' AND attempts < ?1",
            [MAX_ATTEMPTS],
            |r| r.get::<_, i64>(0),
        )? as u64)
    }

    /// Path of an already stored file with the same content hash.
    pub fn find_by_hash(&self, hash: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT path FROM media WHERE hash = ?1 AND status = 'done' LIMIT 1",
                [hash],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn mark_done(
        &self,
        id: i64,
        hash: &str,
        path: &str,
        size: u64,
        category: Option<&str>,
        score: Option<f32>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET status = 'done', hash = ?2, path = ?3, size = ?4, category = ?5, score = ?6,
             error = NULL, downloaded_at = ?7 WHERE id = ?1",
            params![id, hash, path, size as i64, category, score, ts(Utc::now())],
        )?;
        Ok(())
    }

    pub fn mark_duplicate(&self, id: i64, hash: &str, original_path: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET status = 'duplicate', hash = ?2, path = ?3, downloaded_at = ?4 WHERE id = ?1",
            params![id, hash, original_path, ts(Utc::now())],
        )?;
        Ok(())
    }

    pub fn mark_skipped(&self, id: i64, reason: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET status = 'skipped', error = ?2 WHERE id = ?1",
            params![id, reason],
        )?;
        Ok(())
    }

    /// Parks pending 18+ media as skipped, or puts it back in the queue when allowed.
    pub fn set_nsfw_allowed(&self, platform: Platform, allowed: bool) -> Result<u64> {
        let (from, to, err) = if allowed {
            ("skipped", "pending", None)
        } else {
            ("pending", "skipped", Some(NSFW_SKIP))
        };
        Ok(self.conn.execute(
            "UPDATE media SET status = ?1, error = ?2
             WHERE status = ?3 AND platform = ?4
               AND (?3 = 'pending' OR error = ?5)
               AND post_id IN (SELECT post_id FROM posts WHERE platform = ?4 AND nsfw = 1)",
            params![to, err, from, platform.as_str(), NSFW_SKIP],
        )? as u64)
    }

    /// Records a failed attempt; after MAX_ATTEMPTS the row becomes 'failed'.
    pub fn mark_attempt_failed(&self, id: i64, error: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET attempts = attempts + 1, error = ?2,
             status = CASE WHEN attempts + 1 >= ?3 THEN 'failed' ELSE status END WHERE id = ?1",
            params![id, error, MAX_ATTEMPTS],
        )?;
        Ok(())
    }

    /// Retry failed downloads (UI action).
    pub fn reset_failed(&self) -> Result<u64> {
        Ok(self
            .conn
            .execute("UPDATE media SET status = 'pending', attempts = 0 WHERE status = 'failed'", [])?
            as u64)
    }

    pub fn update_classification(&self, id: i64, path: &str, category: &str, score: f32) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET path = ?2, category = ?3, score = ?4 WHERE id = ?1",
            params![id, path, category, score],
        )?;
        Ok(())
    }

    /// (id, path, category) of every stored file.
    pub fn stored_files(&self) -> Result<Vec<(i64, String, Option<String>)>> {
        let mut st = self
            .conn
            .prepare("SELECT id, path, category FROM media WHERE status = 'done' AND path IS NOT NULL")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn recent_media(&self, limit: usize) -> Result<Vec<MediaRecord>> {
        let mut st = self.conn.prepare(&format!(
            "{MEDIA_SELECT} WHERE m.status IN ('done', 'failed')
             ORDER BY COALESCE(m.downloaded_at, '') DESC, m.id DESC LIMIT ?1"
        ))?;
        let rows = st.query_map([limit as i64], media_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn media_by_id(&self, id: i64) -> Result<Option<MediaRecord>> {
        Ok(self.conn.query_row(&format!("{MEDIA_SELECT} WHERE m.id = ?1"), [id], media_row).optional()?)
    }

    fn grouped(&self, sql: &str) -> Result<Vec<CountBytes>> {
        let mut st = self.conn.prepare(sql)?;
        let rows = st.query_map([], |r| {
            Ok(CountBytes {
                key: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                files: r.get::<_, i64>(1)? as u64,
                bytes: r.get::<_, Option<i64>>(2)?.unwrap_or(0) as u64,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn stats(&self, storage_root: &str) -> Result<StorageStats> {
        let (total_files, total_bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM media WHERE status = 'done'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let count = |status: &str| -> Result<u64> {
            Ok(self
                .conn
                .query_row("SELECT COUNT(*) FROM media WHERE status = ?1", [status], |r| r.get::<_, i64>(0))?
                as u64)
        };
        Ok(StorageStats {
            total_files: total_files as u64,
            total_bytes: total_bytes as u64,
            duplicates: count("duplicate")?,
            failed: count("failed")?,
            pending: count("pending")?,
            by_category: self.grouped(
                "SELECT COALESCE(category, 'unsorted'), COUNT(*), SUM(size) FROM media WHERE status = 'done'
                 GROUP BY 1 ORDER BY 2 DESC",
            )?,
            by_source: self.grouped(
                "SELECT source, COUNT(*), SUM(size) FROM media WHERE status = 'done' GROUP BY 1 ORDER BY 2 DESC",
            )?,
            by_day: self.grouped(
                "SELECT substr(downloaded_at, 1, 10), COUNT(*), SUM(size) FROM media
                 WHERE status = 'done' AND downloaded_at >= date('now', '-30 days')
                 GROUP BY 1 ORDER BY 1",
            )?,
            storage_root: storage_root.to_string(),
            by_platform: Platform::ALL
                .iter()
                .map(|p| {
                    self.conn.query_row(
                        "SELECT COUNT(*), COALESCE(SUM(size), 0), MAX(downloaded_at) FROM media
                         WHERE status = 'done' AND platform = ?1",
                        [p.as_str()],
                        |r| {
                            Ok(PlatformSummary {
                                platform: *p,
                                files: r.get::<_, i64>(0)? as u64,
                                bytes: r.get::<_, i64>(1)? as u64,
                                last_download: parse_ts(r.get(2)?),
                            })
                        },
                    )
                })
                .collect::<Result<_, _>>()?,
        })
    }

    pub fn start_run(&self, trigger: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO sync_runs (started_at, trigger) VALUES (?1, ?2)",
            params![ts(Utc::now()), trigger],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn finish_run(&self, id: i64, new_posts: u64, new_files: u64, errors: u64, message: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_runs SET finished_at = ?2, new_posts = ?3, new_files = ?4, errors = ?5, message = ?6 WHERE id = ?1",
            params![id, ts(Utc::now()), new_posts as i64, new_files as i64, errors as i64, message],
        )?;
        Ok(())
    }

    pub fn recent_runs(&self, limit: usize) -> Result<Vec<SyncRun>> {
        let mut st = self.conn.prepare(
            "SELECT id, started_at, finished_at, trigger, new_posts, new_files, errors, message
             FROM sync_runs ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(SyncRun {
                id: r.get(0)?,
                started_at: parse_ts(r.get(1)?).unwrap_or_default(),
                finished_at: parse_ts(r.get(2)?),
                trigger: r.get(3)?,
                new_posts: r.get::<_, i64>(4)? as u64,
                new_files: r.get::<_, i64>(5)? as u64,
                errors: r.get::<_, i64>(6)? as u64,
                message: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn last_finished_run(&self) -> Result<Option<DateTime<Utc>>> {
        Ok(self
            .conn
            .query_row("SELECT MAX(finished_at) FROM sync_runs", [], |r| r.get::<_, Option<String>>(0))
            .map(parse_ts)?)
    }

    pub fn initial_done(&self, source: Source) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT initial_done FROM source_state WHERE source = ?1",
                [source.as_str()],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn set_source_synced(&self, source: Source) -> Result<()> {
        self.conn.execute(
            "INSERT INTO source_state (source, initial_done, last_sync) VALUES (?1, 1, ?2)
             ON CONFLICT(source) DO UPDATE SET initial_done = 1, last_sync = excluded.last_sync",
            params![source.as_str(), ts(Utc::now())],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(id: &str, urls: &[&str]) -> Post {
        Post {
            platform: Platform::Reddit,
            id: id.into(),
            author: "alice".into(),
            title: "t".into(),
            permalink: "https://reddit.com/x".into(),
            created_at: None,
            community: Some("pics".into()),
            nsfw: false,
            media: urls.iter().map(|u| MediaRef { url: u.to_string(), kind: MediaKind::Image }).collect(),
        }
    }

    #[test]
    fn post_dedup_and_pipeline() {
        let mut db = Db::open_in_memory().unwrap();
        assert!(db.upsert_post(&post("a", &["u1", "u2"]), Source::RedditUpvoted).unwrap());
        assert!(!db.upsert_post(&post("a", &["u1", "u2"]), Source::RedditUpvoted).unwrap());
        // same post seen in another feed is new for that feed, but media is not duplicated
        assert!(db.upsert_post(&post("a", &["u1", "u2"]), Source::RedditSaved).unwrap());
        assert!(db.has_post_source(Platform::Reddit, "a", Source::RedditSaved).unwrap());
        let pending = db.pending_media(10).unwrap();
        assert_eq!(pending.len(), 2);

        db.mark_done(pending[0].id, "h1", "C:/x/1.jpg", 100, Some("photo"), Some(0.9)).unwrap();
        assert_eq!(db.find_by_hash("h1").unwrap().as_deref(), Some("C:/x/1.jpg"));
        db.mark_duplicate(pending[1].id, "h1", "C:/x/1.jpg").unwrap();

        let s = db.stats("C:/x").unwrap();
        assert_eq!(s.total_files, 1);
        assert_eq!(s.total_bytes, 100);
        assert_eq!(s.duplicates, 1);
        assert_eq!(s.by_category[0].key, "photo");
        assert_eq!(db.recent_media(10).unwrap().len(), 1);
        let reddit = s.by_platform.iter().find(|p| p.platform == Platform::Reddit).unwrap();
        assert_eq!((reddit.files, reddit.bytes), (1, 100));
        assert!(reddit.last_download.is_some());
        let x = s.by_platform.iter().find(|p| p.platform == Platform::X).unwrap();
        assert_eq!(x.files, 0);
    }

    #[test]
    fn nsfw_parked_and_requeued() {
        let mut db = Db::open_in_memory().unwrap();
        let mut p = post("n", &["u9"]);
        p.nsfw = true;
        db.upsert_post(&p, Source::RedditSaved).unwrap();
        db.upsert_post(&post("s", &["u10"]), Source::RedditSaved).unwrap();
        assert_eq!(db.set_nsfw_allowed(Platform::Reddit, false).unwrap(), 1);
        assert_eq!(db.pending_count().unwrap(), 1);
        assert_eq!(db.set_nsfw_allowed(Platform::Reddit, true).unwrap(), 1);
        assert_eq!(db.pending_count().unwrap(), 2);
    }

    #[test]
    fn retries_then_fails() {
        let mut db = Db::open_in_memory().unwrap();
        db.upsert_post(&post("b", &["u"]), Source::RedditSaved).unwrap();
        let id = db.pending_media(1).unwrap()[0].id;
        for _ in 0..MAX_ATTEMPTS {
            db.mark_attempt_failed(id, "boom").unwrap();
        }
        assert_eq!(db.pending_count().unwrap(), 0);
        assert_eq!(db.stats("").unwrap().failed, 1);
        assert_eq!(db.reset_failed().unwrap(), 1);
        assert_eq!(db.pending_count().unwrap(), 1);
    }

    #[test]
    fn runs_and_state() {
        let db = Db::open_in_memory().unwrap();
        let id = db.start_run("manual").unwrap();
        db.finish_run(id, 3, 5, 0, None).unwrap();
        assert_eq!(db.recent_runs(5).unwrap()[0].new_files, 5);
        assert!(db.last_finished_run().unwrap().is_some());
        assert!(!db.initial_done(Source::XLikes).unwrap());
        db.set_source_synced(Source::XLikes).unwrap();
        assert!(db.initial_done(Source::XLikes).unwrap());
    }
}
