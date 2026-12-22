use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};

use crate::fingerprint::{self, Fingerprint};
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
    // v3: tags from image analysis and post text
    r"
    CREATE TABLE tags (
        id      INTEGER PRIMARY KEY,
        kind    TEXT NOT NULL,
        key     TEXT NOT NULL,
        name    TEXT NOT NULL,
        fandom  TEXT,
        UNIQUE (kind, key)
    );
    CREATE TABLE media_tags (
        media_id INTEGER NOT NULL,
        tag_id   INTEGER NOT NULL,
        score    REAL NOT NULL,
        source   TEXT NOT NULL,
        PRIMARY KEY (media_id, tag_id)
    );
    CREATE INDEX media_tags_tag ON media_tags(tag_id, score);
    ALTER TABLE media ADD COLUMN analyzed_at TEXT;
    ALTER TABLE media ADD COLUMN rating TEXT;
    ",
    // v4: the library follows the feeds: a file's place is the start of the sync that
    // found it (µs) minus its position in the feed. Files used to be listed by download
    // time, and feeds come newest first, so each sync showed up backwards. Ids already
    // grow along the feed.
    r"
    ALTER TABLE media ADD COLUMN feed_order INTEGER NOT NULL DEFAULT 0;
    UPDATE media SET feed_order = COALESCE((
        SELECT CAST(strftime('%s', COALESCE(
            (SELECT MAX(r.started_at) FROM sync_runs r WHERE r.started_at <= p.first_seen), p.first_seen)) AS INTEGER)
        FROM posts p WHERE p.platform = media.platform AND p.post_id = media.post_id), 0) * 1000000 - id;
    ",
    // v5: copies of one picture (group_id) are one card. pdq: NULL = not computed yet,
    // empty = nothing to compare. An exact copy (duplicate) belongs to its original's group.
    r"
    ALTER TABLE media ADD COLUMN pdq BLOB;
    ALTER TABLE media ADD COLUMN width INTEGER;
    ALTER TABLE media ADD COLUMN height INTEGER;
    ALTER TABLE media ADD COLUMN group_id INTEGER;
    ALTER TABLE media ADD COLUMN chosen INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE media ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
    UPDATE media SET group_id = id WHERE status = 'done';
    UPDATE media SET group_id = (SELECT MIN(o.id) FROM media o WHERE o.hash = media.hash AND o.status = 'done')
        WHERE status = 'duplicate';
    CREATE INDEX media_group ON media(group_id, feed_order);
    CREATE TABLE media_apart (
        a INTEGER NOT NULL,
        b INTEGER NOT NULL,
        PRIMARY KEY (a, b)
    ) WITHOUT ROWID;
    ",
];

pub const NSFW_SKIP: &str = "nsfw";
/// Skipped because the image itself looks 18+ (the post was not marked).
pub const NSFW_IMAGE_SKIP: &str = "nsfw_image";
/// Characters are shown only from this score up, whatever the tag threshold.
pub const CHARACTER_MIN_SCORE: f32 = 0.75;
pub const MAX_ATTEMPTS: i64 = 3;

pub struct Db {
    conn: Connection,
    /// Display threshold for content tags (settings.classifier.tag_threshold).
    tag_min: f32,
}

/// A stored file to (re)analyze, with its post context.
#[derive(Debug, Clone)]
pub struct AnalysisTarget {
    pub id: i64,
    pub platform: Platform,
    pub path: String,
    pub category: Option<String>,
    pub title: String,
    pub community: Option<String>,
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
    pub title: String,
    pub community: Option<String>,
}

const MEDIA_SELECT: &str = "SELECT m.id, m.platform, m.source, m.post_id, p.author, p.title, m.url, m.path,
    m.category, m.score, m.size, m.status, m.error, m.downloaded_at, p.community, p.permalink, m.width, m.height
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
        tags: Vec::new(),
        community: r.get(14)?,
        permalink: r.get(15)?,
        width: r.get(16)?,
        height: r.get(17)?,
        copies: Vec::new(),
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
        Ok(Self { conn, tag_min: 0.5 })
    }

    /// Records the post and its media. Returns true when the post is new for this source.
    /// `feed_order`: place in the library, larger is newer. `reorder` also moves files
    /// this source already has: a first sync that was cut short starts over from the top.
    pub fn upsert_post(&mut self, post: &Post, source: Source, feed_order: i64, reorder: bool) -> Result<bool> {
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
            let added = tx.execute(
                "INSERT OR IGNORE INTO media (platform, post_id, source, idx, url, kind, feed_order) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![post.platform.as_str(), post.id, source.as_str(), i as i64, m.url, kind_str(m.kind), feed_order],
            )?;
            if added == 0 && reorder {
                tx.execute(
                    "UPDATE media SET feed_order = ?1 WHERE url = ?2 AND source = ?3",
                    params![feed_order, m.url, source.as_str()],
                )?;
            }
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
            "SELECT m.id, m.platform, m.source, m.post_id, m.idx, m.url, m.kind, p.author, p.title, p.community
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
                title: r.get(8)?,
                community: r.get(9)?,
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

    /// Id and path of an already stored file with the same content hash.
    pub fn find_by_hash(&self, hash: &str) -> Result<Option<(i64, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, path FROM media WHERE hash = ?1 AND status = 'done' AND path IS NOT NULL ORDER BY id LIMIT 1",
                [hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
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
             error = NULL, downloaded_at = ?7, group_id = COALESCE(group_id, id) WHERE id = ?1",
            params![id, hash, path, size as i64, category, score, ts(Utc::now())],
        )?;
        Ok(())
    }

    /// The same file as `original`: another post of a stored picture.
    pub fn mark_duplicate(&self, id: i64, hash: &str, original: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET status = 'duplicate', hash = ?2, downloaded_at = ?4,
             path = (SELECT path FROM media WHERE id = ?3), group_id = (SELECT group_id FROM media WHERE id = ?3)
             WHERE id = ?1",
            params![id, hash, original, ts(Utc::now())],
        )?;
        Ok(())
    }

    /// Stored files not compared with the others yet: id and path.
    pub fn without_fingerprint(&self) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare(
            "SELECT id, path FROM media WHERE status = 'done' AND path IS NOT NULL AND pdq IS NULL ORDER BY id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Keeps a file's fingerprint and joins it with the copies already stored. `None`:
    /// the file cannot be decoded. Returns true when it joined a card.
    pub fn set_fingerprint(&self, id: i64, f: Option<&Fingerprint>) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let hash = f.and_then(|f| f.hash);
        tx.execute(
            "UPDATE media SET pdq = ?2, width = ?3, height = ?4, group_id = COALESCE(group_id, id) WHERE id = ?1",
            params![id, hash.as_ref().map_or(&[][..], |h| &h[..]), f.map(|f| f.width), f.map(|f| f.height)],
        )?;
        let mut joined = false;
        if let Some(hash) = hash {
            let mut near: Vec<(u32, i64)> = Vec::new();
            {
                let mut st = tx.prepare("SELECT id, pdq FROM media WHERE status = 'done' AND length(pdq) = 32 AND id <> ?1")?;
                let mut rows = st.query([id])?;
                while let Some(r) = rows.next()? {
                    let Ok(other) = r.get_ref(1)?.as_blob()?.try_into() else { continue };
                    let d = fingerprint::distance(&hash, other);
                    if d <= fingerprint::SAME {
                        near.push((d, r.get(0)?));
                    }
                }
            }
            near.sort_unstable();
            for (_, other) in near {
                joined |= Self::join(&tx, id, other)?;
            }
        }
        Self::pick_shown(&tx, id)?;
        tx.commit()?;
        Ok(joined)
    }

    fn group_of(tx: &Connection, id: i64) -> Result<Option<i64>> {
        Ok(tx.query_row("SELECT group_id FROM media WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten())
    }

    /// Puts two files' groups together unless the user has separated any two of their files.
    fn join(tx: &Connection, id: i64, other: i64) -> Result<bool> {
        let (Some(a), Some(b)) = (Self::group_of(tx, id)?, Self::group_of(tx, other)?) else { return Ok(false) };
        if a == b {
            return Ok(false);
        }
        let apart: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM media_apart x JOIN media m ON m.id = x.a JOIN media n ON n.id = x.b
             WHERE (m.group_id = ?1 AND n.group_id = ?2) OR (m.group_id = ?2 AND n.group_id = ?1))",
            [a, b],
            |r| r.get(0),
        )?;
        if apart {
            return Ok(false);
        }
        tx.execute("UPDATE media SET group_id = ?2 WHERE group_id = ?1", [a, b])?;
        Ok(true)
    }

    /// The shown file of a group: the one the user chose, else the largest.
    fn pick_shown(tx: &Connection, id: i64) -> Result<()> {
        tx.execute(
            "UPDATE media SET hidden = id <> (
                SELECT g.id FROM media g WHERE g.group_id = media.group_id AND g.status = 'done'
                ORDER BY g.chosen DESC, COALESCE(g.width, 0) * COALESCE(g.height, 0) DESC, g.size DESC, g.id LIMIT 1)
             WHERE status = 'done' AND group_id = (SELECT group_id FROM media WHERE id = ?1)",
            [id],
        )?;
        Ok(())
    }

    /// Shows this copy of a picture in the library. False when there is no such file.
    pub fn show_copy(&self, id: i64) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let stored = tx.query_row("SELECT group_id FROM media WHERE id = ?1 AND status = 'done'", [id], |r| r.get::<_, i64>(0)).optional()?;
        let Some(group) = stored else { return Ok(false) };
        tx.execute("UPDATE media SET chosen = (id = ?1) WHERE group_id = ?2", [id, group])?;
        Self::pick_shown(&tx, id)?;
        tx.commit()?;
        Ok(true)
    }

    /// Gives every stored copy of a picture its own card; they are never joined again.
    /// Exact copies stay with their original. False when there is no such file.
    pub fn separate_copies(&self, id: i64) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let Some(group) = Self::group_of(&tx, id)? else { return Ok(false) };
        tx.execute(
            "INSERT OR IGNORE INTO media_apart (a, b) SELECT m.id, n.id FROM media m JOIN media n ON n.id > m.id
             WHERE m.group_id = ?1 AND n.group_id = ?1 AND m.status = 'done' AND n.status = 'done'",
            [group],
        )?;
        tx.execute(
            "UPDATE media SET group_id = COALESCE((SELECT MIN(o.id) FROM media o WHERE o.hash = media.hash AND o.status = 'done'), group_id)
             WHERE group_id = ?1 AND status = 'duplicate'",
            [group],
        )?;
        tx.execute("UPDATE media SET group_id = id, chosen = 0, hidden = 0 WHERE group_id = ?1 AND status = 'done'", [group])?;
        tx.commit()?;
        Ok(true)
    }

    /// Every post a file's picture came from, the shown file first; empty when there is one.
    fn copies(&self, id: i64) -> Result<Vec<MediaCopy>> {
        let mut st = self.conn.prepare_cached(
            "SELECT m.id, m.platform, m.source, p.author, p.community, p.permalink,
                    COALESCE(m.width, o.width), COALESCE(m.height, o.height), COALESCE(m.size, o.size),
                    m.status = 'done' AND m.hidden = 0, m.status = 'duplicate'
             FROM media m JOIN posts p ON p.platform = m.platform AND p.post_id = m.post_id
             LEFT JOIN media o ON m.status = 'duplicate'
                  AND o.id = (SELECT MIN(x.id) FROM media x WHERE x.hash = m.hash AND x.status = 'done')
             WHERE m.group_id = (SELECT group_id FROM media WHERE id = ?1) AND m.status IN ('done', 'duplicate')
             ORDER BY 10 DESC, 11, m.id",
        )?;
        let rows = st.query_map([id], |r| {
            Ok(MediaCopy {
                id: r.get(0)?,
                platform: Platform::parse(&r.get::<_, String>(1)?).unwrap_or(Platform::Reddit),
                source: Source::parse(&r.get::<_, String>(2)?).unwrap_or(Source::RedditUpvoted),
                author: r.get(3)?,
                community: r.get(4)?,
                permalink: r.get(5)?,
                width: r.get(6)?,
                height: r.get(7)?,
                size: r.get::<_, Option<i64>>(8)?.map(|v| v as u64),
                shown: r.get(9)?,
                exact: r.get(10)?,
            })
        })?;
        let mut out: Vec<MediaCopy> = rows.collect::<Result<_, _>>()?;
        if out.len() < 2 {
            out.clear();
        }
        Ok(out)
    }

    pub fn mark_skipped(&self, id: i64, reason: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET status = 'skipped', error = ?2 WHERE id = ?1",
            params![id, reason],
        )?;
        Ok(())
    }

    /// Parks pending 18+ media as skipped, or puts it back in the queue when allowed.
    /// Files skipped because the image looked 18+ come back when 18+ is allowed or
    /// when that check is turned off (`image_check`).
    pub fn set_nsfw_allowed(&self, platform: Platform, allowed: bool, image_check: bool) -> Result<u64> {
        let p = platform.as_str();
        let mut n = 0;
        if allowed {
            n += self.conn.execute(
                "UPDATE media SET status = 'pending', error = NULL, attempts = 0
                 WHERE status = 'skipped' AND platform = ?1 AND error IN (?2, ?3)",
                params![p, NSFW_SKIP, NSFW_IMAGE_SKIP],
            )?;
        } else {
            n += self.conn.execute(
                "UPDATE media SET status = 'skipped', error = ?2
                 WHERE status = 'pending' AND platform = ?1
                   AND post_id IN (SELECT post_id FROM posts WHERE platform = ?1 AND nsfw = 1)",
                params![p, NSFW_SKIP],
            )?;
            if !image_check {
                n += self.conn.execute(
                    "UPDATE media SET status = 'pending', error = NULL, attempts = 0
                     WHERE status = 'skipped' AND platform = ?1 AND error = ?2",
                    params![p, NSFW_IMAGE_SKIP],
                )?;
            }
        }
        Ok(n as u64)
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

    /// New location and folder of a stored file.
    pub fn update_file(&self, id: i64, path: &str, category: &str) -> Result<()> {
        self.conn.execute("UPDATE media SET path = ?2, category = ?3 WHERE id = ?1", params![id, path, category])?;
        Ok(())
    }

    pub fn update_size(&self, id: i64, size: u64) -> Result<()> {
        self.conn.execute("UPDATE media SET size = ?2 WHERE id = ?1", params![id, size as i64])?;
        Ok(())
    }

    /// Fandom keys of a file that came from characters recognized in the image.
    pub fn model_fandoms(&self, id: i64) -> Result<Vec<String>> {
        let mut st = self.conn.prepare(
            "SELECT t.key FROM media_tags mt JOIN tags t ON t.id = mt.tag_id
             WHERE mt.media_id = ?1 AND t.kind = 'fandom' AND mt.source = 'model'",
        )?;
        let rows = st.query_map([id], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn insert_tags(tx: &Connection, id: i64, tags: &[NewTag]) -> Result<()> {
        for t in tags {
            tx.execute(
                "INSERT INTO tags (kind, key, name, fandom) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (kind, key) DO UPDATE SET name = excluded.name, fandom = excluded.fandom",
                params![t.kind.as_str(), t.key, t.name, t.fandom],
            )?;
            let tag_id: i64 = tx.query_row(
                "SELECT id FROM tags WHERE kind = ?1 AND key = ?2",
                params![t.kind.as_str(), t.key],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO media_tags (media_id, tag_id, score, source) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (media_id, tag_id) DO UPDATE SET score = MAX(score, excluded.score)",
                params![id, tag_id, t.score, t.source.as_str()],
            )?;
        }
        Ok(())
    }

    /// Replaces only the tags found in the post text (after the custom character list changed).
    pub fn replace_text_tags(&self, id: i64, tags: &[NewTag]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM media_tags WHERE media_id = ?1 AND source = 'text'", [id])?;
        Self::insert_tags(&tx, id, tags)?;
        tx.commit()?;
        Ok(())
    }

    /// Stored files, all of them or only those never analyzed.
    pub fn analysis_targets(&self, only_missing: bool) -> Result<Vec<AnalysisTarget>> {
        let mut st = self.conn.prepare(
            "SELECT m.id, m.platform, m.path, m.category, p.title, p.community
             FROM media m JOIN posts p ON p.platform = m.platform AND p.post_id = m.post_id
             WHERE m.status = 'done' AND m.path IS NOT NULL AND (?1 = 0 OR m.analyzed_at IS NULL)
             ORDER BY m.id",
        )?;
        let rows = st.query_map([only_missing as i64], |r| {
            Ok(AnalysisTarget {
                id: r.get(0)?,
                platform: Platform::parse(&r.get::<_, String>(1)?).unwrap_or(Platform::Reddit),
                path: r.get(2)?,
                category: r.get(3)?,
                title: r.get(4)?,
                community: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_tag_threshold(&mut self, min: f32) {
        self.tag_min = min;
    }

    /// Replaces a file's tags and rating with a new analysis.
    pub fn set_analysis(&self, id: i64, tags: &[NewTag], rating: Option<&str>) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM media_tags WHERE media_id = ?1", [id])?;
        Self::insert_tags(&tx, id, tags)?;
        tx.execute("UPDATE media SET analyzed_at = ?2, rating = ?3 WHERE id = ?1", params![id, ts(Utc::now()), rating])?;
        tx.commit()?;
        Ok(())
    }

    /// SQL condition on a media_tags row `mt` joined to its tag `t`: shown to the user.
    fn visible(&self) -> String {
        format!(
            "((t.kind = 'character' AND mt.score >= {c}) OR (t.kind = 'fandom') OR (t.kind = 'general' AND mt.score >= {g}))",
            c = CHARACTER_MIN_SCORE.max(self.tag_min),
            g = self.tag_min
        )
    }

    /// Visible tags of a file: characters, fandoms, then content tags, best first.
    pub fn media_tags(&self, id: i64) -> Result<Vec<MediaTag>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT t.kind, t.name, mt.score FROM media_tags mt JOIN tags t ON t.id = mt.tag_id
             WHERE mt.media_id = ?1 AND {}
             ORDER BY CASE t.kind WHEN 'character' THEN 0 WHEN 'fandom' THEN 1 ELSE 2 END, mt.score DESC",
            self.visible()
        ))?;
        let rows = st.query_map([id], |r| {
            Ok(MediaTag {
                kind: TagKind::parse(&r.get::<_, String>(0)?).unwrap_or(TagKind::General),
                name: r.get(1)?,
                score: r.get::<_, f64>(2)? as f32,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn with_details(&self, mut items: Vec<MediaRecord>) -> Result<Vec<MediaRecord>> {
        for m in &mut items {
            m.tags = self.media_tags(m.id)?;
            m.copies = self.copies(m.id)?;
        }
        Ok(items)
    }

    /// Most used tags among stored files; copies of a picture count once.
    pub fn top_tags(&self, kind: Option<TagKind>, limit: usize) -> Result<Vec<TagCount>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT t.kind, t.name, COUNT(DISTINCT m.group_id) FROM media_tags mt
             JOIN tags t ON t.id = mt.tag_id JOIN media m ON m.id = mt.media_id
             WHERE m.status = 'done' AND {} AND (?1 IS NULL OR t.kind = ?1)
             GROUP BY t.kind, t.name ORDER BY 3 DESC, t.name LIMIT ?2",
            self.visible()
        ))?;
        let rows = st.query_map(params![kind.map(|k| k.as_str()), limit as i64], |r| {
            Ok(TagCount {
                kind: TagKind::parse(&r.get::<_, String>(0)?).unwrap_or(TagKind::General),
                name: r.get(1)?,
                files: r.get::<_, i64>(2)? as u64,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stored files matching every tag of the query, copies of a picture as one: it is
    /// found by the tags, folder and service of any copy and stands where the newest is.
    pub fn search(&self, q: &MediaQuery) -> Result<SearchResult> {
        let mut cond = String::from("m.status = 'done' AND m.hidden = 0");
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        for t in &q.tags {
            args.push(t.kind.as_str().to_string().into());
            args.push(t.name.clone().into());
            cond += &format!(
                " AND m.group_id IN (SELECT g.group_id FROM media_tags mt JOIN tags t ON t.id = mt.tag_id
                   JOIN media g ON g.id = mt.media_id
                   WHERE g.status = 'done' AND t.kind = ?{} AND t.name = ?{} COLLATE NOCASE AND {})",
                args.len() - 1,
                args.len(),
                self.visible()
            );
        }
        if let Some(f) = q.folder {
            args.push(f.key().to_string().into());
            cond += &format!(" AND m.group_id IN (SELECT group_id FROM media WHERE status = 'done' AND category = ?{})", args.len());
        }
        let platforms = if q.platforms.is_empty() { q.platform.as_slice() } else { &q.platforms };
        if !platforms.is_empty() {
            let params = vec!["?"; platforms.len()].join(", ");
            cond += &format!(" AND m.group_id IN (SELECT group_id FROM media WHERE status IN ('done', 'duplicate') AND platform IN ({params}))");
            args.extend(platforms.iter().map(|p| rusqlite::types::Value::from(p.as_str().to_owned())));
        }
        let total: i64 = self.conn.query_row(
            &format!("SELECT COUNT(*) FROM media m WHERE {cond}"),
            rusqlite::params_from_iter(args.iter()),
            |r| r.get(0),
        )?;
        let order = if q.oldest_first { "ASC" } else { "DESC" };
        args.push((q.limit.clamp(1, 500) as i64).into());
        args.push((q.offset as i64).into());
        let mut st = self.conn.prepare(&format!(
            "{MEDIA_SELECT} WHERE {cond} ORDER BY (SELECT MAX(g.feed_order) FROM media g WHERE g.group_id = m.group_id) {order}, m.group_id LIMIT ?{} OFFSET ?{}",
            args.len() - 1,
            args.len()
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(args.iter()), media_row)?;
        let items = self.with_details(rows.collect::<Result<_, _>>()?)?;
        Ok(SearchResult { total: total as u64, items })
    }

    pub fn recent_media(&self, limit: usize) -> Result<Vec<MediaRecord>> {
        let mut st = self.conn.prepare(&format!(
            "{MEDIA_SELECT} WHERE m.status IN ('done', 'failed')
             ORDER BY COALESCE(m.downloaded_at, '') DESC, m.id DESC LIMIT ?1"
        ))?;
        let rows = st.query_map([limit as i64], media_row)?;
        self.with_details(rows.collect::<Result<_, _>>()?)
    }

    pub fn media_by_id(&self, id: i64) -> Result<Option<MediaRecord>> {
        let m = self.conn.query_row(&format!("{MEDIA_SELECT} WHERE m.id = ?1"), [id], media_row).optional()?;
        Ok(match m {
            Some(m) => self.with_details(vec![m])?.pop(),
            None => None,
        })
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
            characters: self.distinct_tags(TagKind::Character)?,
            fandoms: self.distinct_tags(TagKind::Fandom)?,
            by_platform: Platform::ALL
                .iter()
                .map(|p| {
                    self.conn.query_row(
                        "SELECT COUNT(*), COALESCE(SUM(size), 0), MAX(downloaded_at),
                             (SELECT COUNT(DISTINCT group_id) FROM media WHERE status IN ('done', 'duplicate') AND platform = ?1)
                         FROM media WHERE status = 'done' AND platform = ?1",
                        [p.as_str()],
                        |r| {
                            Ok(PlatformSummary {
                                platform: *p,
                                files: r.get::<_, i64>(0)? as u64,
                                bytes: r.get::<_, i64>(1)? as u64,
                                last_download: parse_ts(r.get(2)?),
                                pictures: r.get::<_, i64>(3)? as u64,
                            })
                        },
                    )
                })
                .collect::<Result<_, _>>()?,
        })
    }

    fn distinct_tags(&self, kind: TagKind) -> Result<u64> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT COUNT(DISTINCT t.id) FROM media_tags mt JOIN tags t ON t.id = mt.tag_id
                 JOIN media m ON m.id = mt.media_id WHERE m.status = 'done' AND t.kind = ?1 AND {}",
                self.visible()
            ),
            [kind.as_str()],
            |r| r.get::<_, i64>(0),
        )? as u64)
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
        assert!(db.upsert_post(&post("a", &["u1", "u2"]), Source::RedditUpvoted, 0, false).unwrap());
        assert!(!db.upsert_post(&post("a", &["u1", "u2"]), Source::RedditUpvoted, 0, false).unwrap());
        // same post seen in another feed is new for that feed, but media is not duplicated
        assert!(db.upsert_post(&post("a", &["u1", "u2"]), Source::RedditSaved, 0, false).unwrap());
        assert!(db.has_post_source(Platform::Reddit, "a", Source::RedditSaved).unwrap());
        let pending = db.pending_media(10).unwrap();
        assert_eq!(pending.len(), 2);

        db.mark_done(pending[0].id, "h1", "C:/x/1.jpg", 100, Some("photo"), Some(0.9)).unwrap();
        assert_eq!(db.find_by_hash("h1").unwrap(), Some((pending[0].id, "C:/x/1.jpg".into())));
        db.mark_duplicate(pending[1].id, "h1", pending[0].id).unwrap();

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

    /// Stores a file of a post in `platform` with its fingerprint; returns its id.
    fn stored(db: &mut Db, platform: Platform, name: &str, order: i64, side: u32, hash: [u8; 32]) -> i64 {
        let mut p = post(name, &[name]);
        p.platform = platform;
        let source = if platform == Platform::X { Source::XLikes } else { Source::RedditUpvoted };
        db.upsert_post(&p, source, order, false).unwrap();
        let id = db.pending_media(10).unwrap().iter().find(|m| m.post_id == name).unwrap().id;
        db.mark_done(id, name, &format!("C:/x/{name}.jpg"), 100, Some("art"), None).unwrap();
        db.set_fingerprint(id, Some(&Fingerprint { width: side, height: side, hash: Some(hash) })).unwrap();
        id
    }

    fn found(db: &Db, q: MediaQuery) -> Vec<i64> {
        let r = db.search(&q).unwrap();
        assert_eq!(r.total as usize, r.items.len());
        r.items.iter().map(|m| m.id).collect()
    }

    #[test]
    fn copies_are_one_card() {
        let mut db = Db::open_in_memory().unwrap();
        let h = [0b1010_1010u8; 32];
        let mut close = h;
        close[0] ^= 0b11_1111; // 6 bits
        let mut far = h;
        far[1] ^= 0b111_1111; // 7 bits
        let a = stored(&mut db, Platform::Reddit, "a", 10, 500, h);
        let other = stored(&mut db, Platform::Reddit, "other", 20, 900, far);
        let b = stored(&mut db, Platform::X, "b", 30, 1000, close);

        // the larger copy is shown, at the place of the newest one
        assert_eq!(found(&db, MediaQuery::default()), [b, other]);
        assert_eq!(found(&db, MediaQuery { oldest_first: true, ..Default::default() }), [other, b]);
        // both services find it
        assert_eq!(found(&db, MediaQuery { platforms: vec![Platform::Reddit], ..Default::default() }), [b, other]);
        assert_eq!(found(&db, MediaQuery { platforms: vec![Platform::X], ..Default::default() }), [b]);
        // and the tags of every copy, counted once
        let tag = NewTag { kind: TagKind::General, key: "rain".into(), name: "rain".into(), fandom: None, score: 0.9, source: TagSource::Model };
        db.set_analysis(a, std::slice::from_ref(&tag), None).unwrap();
        let rain = MediaQuery { tags: vec![TagRef { kind: TagKind::General, name: "rain".into() }], ..Default::default() };
        assert_eq!(found(&db, rain), [b]);
        db.set_analysis(b, &[tag], None).unwrap();
        assert_eq!(db.top_tags(None, 10).unwrap()[0].files, 1);

        let copies = db.media_by_id(b).unwrap().unwrap().copies;
        assert_eq!(copies.iter().map(|c| (c.id, c.shown, c.exact)).collect::<Vec<_>>(), [(b, true, false), (a, false, false)]);
        assert!(db.media_by_id(other).unwrap().unwrap().copies.is_empty());

        // the user prefers the smaller one; a new, even larger copy does not change that
        assert!(db.show_copy(a).unwrap());
        let c = stored(&mut db, Platform::X, "c", 5, 2000, h);
        assert_eq!(found(&db, MediaQuery::default()), [a, other]);

        // separated for good, also when the fingerprints are computed again
        assert!(db.separate_copies(a).unwrap());
        assert_eq!(found(&db, MediaQuery::default()), [b, other, a, c]);
        let again = Fingerprint { width: 500, height: 500, hash: Some(h) };
        assert!(!db.set_fingerprint(a, Some(&again)).unwrap());
        assert_eq!(found(&db, MediaQuery::default()), [b, other, a, c]);
        assert!(!db.show_copy(999).unwrap());
    }

    #[test]
    fn exact_copies_are_listed() {
        let mut db = Db::open_in_memory().unwrap();
        let a = stored(&mut db, Platform::Reddit, "a", 10, 500, [7; 32]);
        let mut p = post("twin", &["twin"]);
        p.platform = Platform::X;
        db.upsert_post(&p, Source::XLikes, 20, false).unwrap();
        let twin = db.pending_media(10).unwrap()[0].id;
        db.mark_duplicate(twin, "a", a).unwrap();

        assert_eq!(found(&db, MediaQuery { platforms: vec![Platform::X], ..Default::default() }), [a]);
        let copies = db.media_by_id(a).unwrap().unwrap().copies;
        assert_eq!(copies.len(), 2);
        assert_eq!((copies[1].id, copies[1].exact, copies[1].width, copies[1].size), (twin, true, Some(500), Some(100)));
        let x = db.stats("").unwrap().by_platform.into_iter().find(|p| p.platform == Platform::X).unwrap();
        assert_eq!((x.files, x.pictures), (0, 1));
        // nothing to separate: the same file cannot be two cards
        db.separate_copies(a).unwrap();
        assert_eq!(db.media_by_id(a).unwrap().unwrap().copies.len(), 2);
    }

    #[test]
    fn nsfw_parked_and_requeued() {
        let mut db = Db::open_in_memory().unwrap();
        let mut p = post("n", &["u9"]);
        p.nsfw = true;
        db.upsert_post(&p, Source::RedditSaved, 0, false).unwrap();
        db.upsert_post(&post("s", &["u10"]), Source::RedditSaved, 0, false).unwrap();
        assert_eq!(db.set_nsfw_allowed(Platform::Reddit, false, true).unwrap(), 1);
        assert_eq!(db.pending_count().unwrap(), 1);
        assert_eq!(db.set_nsfw_allowed(Platform::Reddit, true, true).unwrap(), 1);
        assert_eq!(db.pending_count().unwrap(), 2);

        // skipped because the image looked 18+: back when the image check is turned off
        let id = db.pending_media(10).unwrap().into_iter().find(|m| m.post_id == "s").unwrap().id;
        db.mark_skipped(id, NSFW_IMAGE_SKIP).unwrap();
        assert_eq!(db.set_nsfw_allowed(Platform::Reddit, false, true).unwrap(), 1); // parks "n" only
        assert_eq!(db.pending_count().unwrap(), 0);
        db.set_nsfw_allowed(Platform::Reddit, false, false).unwrap();
        assert_eq!(db.pending_count().unwrap(), 1);
    }

    fn tag(kind: TagKind, key: &str, name: &str, score: f32) -> NewTag {
        NewTag { kind, key: key.into(), name: name.into(), fandom: None, score, source: TagSource::Model }
    }

    #[test]
    fn library_follows_the_feed() {
        let mut db = Db::open_in_memory().unwrap();
        let order = |db: &Db| -> Vec<String> { db.search(&MediaQuery::default()).unwrap().items.into_iter().map(|m| m.url).collect() };
        let finish = |db: &Db| {
            for m in db.pending_media(10).unwrap() {
                db.mark_done(m.id, &m.url, &format!("C:/x/{}.jpg", m.url), 1, None, None).unwrap();
            }
        };
        // a first sync gets the newest like and breaks off
        db.upsert_post(&post("3", &["3a", "3b"]), Source::RedditSaved, 1000, true).unwrap();
        finish(&db);
        // the next one starts over; the older like is found later but stays below
        db.upsert_post(&post("3", &["3a", "3b"]), Source::RedditSaved, 2000, true).unwrap();
        db.upsert_post(&post("2", &["2"]), Source::RedditSaved, 1999, true).unwrap();
        finish(&db);
        assert_eq!(order(&db), ["3a", "3b", "2"]);
        // a later sync goes on top; known posts stay where they are
        db.upsert_post(&post("4", &["4"]), Source::RedditSaved, 3000, false).unwrap();
        db.upsert_post(&post("2", &["2"]), Source::RedditSaved, 2999, false).unwrap();
        finish(&db);
        assert_eq!(order(&db), ["4", "3a", "3b", "2"]);
    }

    #[test]
    fn migration_orders_existing_files_by_feed() {
        let conn = Connection::open_in_memory().unwrap();
        for sql in &SCHEMA[..3] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch(
            "PRAGMA user_version = 3;
             INSERT INTO sync_runs (started_at, trigger) VALUES
                ('2026-12-01T10:00:00.123456789+00:00', 'manual'), ('2026-12-02T10:00:00+00:00', 'manual');
             INSERT INTO posts (platform, post_id, author, title, permalink, first_seen) VALUES
                ('reddit', 'b', '', '', '', '2026-12-01T10:00:01.5+00:00'),
                ('reddit', 'a', '', '', '', '2026-12-01T10:00:02.5+00:00'),
                ('reddit', 'c', '', '', '', '2026-12-02T10:00:01.5+00:00');
             INSERT INTO media (platform, post_id, source, idx, url, kind, status, downloaded_at) VALUES
                ('reddit', 'b', 'reddit_saved', 0, 'b', 'image', 'done', '2026-12-01T10:01:00+00:00'),
                ('reddit', 'a', 'reddit_saved', 0, 'a', 'image', 'done', '2026-12-01T10:02:00+00:00'),
                ('reddit', 'c', 'reddit_saved', 0, 'c', 'image', 'done', '2026-12-02T10:01:00+00:00');",
        )
        .unwrap();
        let db = Db::init(conn).unwrap();
        let ids: Vec<String> = db.search(&MediaQuery::default()).unwrap().items.into_iter().map(|m| m.post_id).collect();
        assert_eq!(ids, ["c", "b", "a"]);
    }

    #[test]
    fn filter_by_platform_preserves_date_order() {
        let mut db = Db::open_in_memory().unwrap();
        for (order, (name, source)) in [("a", Source::RedditSaved), ("b", Source::RedditUpvoted), ("c", Source::XLikes)].into_iter().enumerate() {
            let mut p = post(name, &[name]);
            p.platform = source.platform();
            db.upsert_post(&p, source, order as i64, false).unwrap();
            let id = db.pending_media(1).unwrap()[0].id;
            db.mark_done(id, name, &format!("C:/x/{name}.jpg"), 10, Some("art"), None).unwrap();
            if name == "b" {
                db.update_file(id, "C:/x/m/b.jpg", "memes").unwrap();
            }
        }
        let mut q = MediaQuery { platforms: vec![Platform::Reddit], ..Default::default() };
        let reddit = db.search(&q).unwrap();
        assert_eq!(reddit.total, 2);
        assert_eq!(reddit.items.iter().map(|m| m.post_id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        q.oldest_first = true;
        assert_eq!(db.search(&q).unwrap().items[0].post_id, "a");
        q.platforms = vec![Platform::X];
        let x = db.search(&q).unwrap();
        assert_eq!(x.total, 1);
        assert_eq!(x.items[0].post_id, "c");
        q.platforms.push(Platform::Reddit);
        q.limit = 1;
        q.offset = 2;
        let both = db.search(&q).unwrap();
        assert_eq!(both.total, 3);
        assert_eq!(both.items[0].post_id, "c");
        q.offset = 0;
        q.folder = Some(FolderKind::Art);
        assert_eq!(db.search(&q).unwrap().total, 2);
        q.folder = None;
        q.platforms.clear();
        assert_eq!(db.search(&q).unwrap().total, 3);
        q.platform = Some(Platform::Reddit);
        assert_eq!(db.search(&q).unwrap().total, 2);
    }

    #[test]
    fn tags_and_search() {
        let mut db = Db::open_in_memory().unwrap();
        db.upsert_post(&post("p", &["a", "b", "c"]), Source::RedditUpvoted, 0, false).unwrap();
        let ids: Vec<i64> = db.pending_media(10).unwrap().iter().map(|m| m.id).collect();
        for (i, id) in ids.iter().enumerate() {
            db.mark_done(*id, &format!("h{i}"), &format!("C:/x/{i}.jpg"), 10, Some("art"), None).unwrap();
        }
        let rabbit = tag(TagKind::Character, "white_rabbit_(looking_glass)", "White Rabbit", 0.98);
        let glass = tag(TagKind::Fandom, "lookingglass", "Looking Glass", 1.0);
        db.set_analysis(ids[0], &[rabbit.clone(), glass.clone(), tag(TagKind::General, "rain", "rain", 0.8)], Some("general")).unwrap();
        db.set_analysis(ids[1], &[rabbit.clone(), glass.clone(), tag(TagKind::General, "rain", "rain", 0.3)], None).unwrap();
        // a weak character guess is not shown
        db.set_analysis(ids[2], &[tag(TagKind::Character, "white_rabbit_(looking_glass)", "White Rabbit", 0.6)], None).unwrap();
        db.update_file(ids[2], "C:/x/m/2.jpg", "memes").unwrap();

        let q = |tags: Vec<(TagKind, &str)>| MediaQuery {
            tags: tags.into_iter().map(|(kind, n)| TagRef { kind, name: n.into() }).collect(),
            ..Default::default()
        };
        assert_eq!(db.search(&q(vec![(TagKind::Character, "white rabbit")])).unwrap().total, 2);
        let both = db.search(&q(vec![(TagKind::Character, "White Rabbit"), (TagKind::General, "rain")])).unwrap();
        assert_eq!(both.total, 1);
        assert_eq!(both.items[0].id, ids[0]);
        assert_eq!(both.items[0].tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["White Rabbit", "Looking Glass", "rain"]);
        db.set_tag_threshold(0.25);
        assert_eq!(db.search(&q(vec![(TagKind::General, "rain")])).unwrap().total, 2);
        let memes = MediaQuery { folder: Some(FolderKind::Memes), ..Default::default() };
        assert_eq!(db.search(&memes).unwrap().total, 1);

        let top = db.top_tags(Some(TagKind::Character), 5).unwrap();
        assert_eq!((top[0].name.as_str(), top[0].files), ("White Rabbit", 2));
        let s = db.stats("").unwrap();
        assert_eq!((s.characters, s.fandoms), (1, 1));
        assert!(db.analysis_targets(true).unwrap().is_empty());
        assert_eq!(db.analysis_targets(false).unwrap().len(), 3);
        // re-analysis replaces the old tags
        db.set_analysis(ids[0], &[glass], None).unwrap();
        assert_eq!(db.media_tags(ids[0]).unwrap().len(), 1);
    }

    #[test]
    fn retries_then_fails() {
        let mut db = Db::open_in_memory().unwrap();
        db.upsert_post(&post("b", &["u"]), Source::RedditSaved, 0, false).unwrap();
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
