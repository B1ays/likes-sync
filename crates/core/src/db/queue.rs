//! Posts from the feeds and the queue of files to download.

use anyhow::Result;
use chrono::Utc;
use rusqlite::{OptionalExtension, params};

use super::{Db, ts};
use crate::model::*;

pub const NSFW_SKIP: &str = "nsfw";
/// Skipped because the image itself looks 18+ (the post was not marked).
pub const NSFW_IMAGE_SKIP: &str = "nsfw_image";
pub const MAX_ATTEMPTS: i64 = 3;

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

impl Db {
    /// Records the post and its media. Returns true when the post is new for this source.
    /// `feed_order`: place in the library, larger is newer. `reorder` also moves files
    /// this source already has: a first sync that was cut short starts over from the top.
    pub fn upsert_post(
        &mut self,
        post: &Post,
        source: Source,
        feed_order: i64,
        reorder: bool,
    ) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let new = insert_post(&tx, post, source, feed_order, reorder, &ts(Utc::now()))?;
        tx.commit()?;
        Ok(new)
    }

    /// Google Photos has exactly one stable media URL per library entry.
    /// Keep a full timeline scan (including old-dated new images), but avoid
    /// writing rows already present and commit new entries one page at a time.
    /// Pending rows stay in the queue, and first-scan reordering is preserved.
    pub fn upsert_google_page(
        &mut self,
        posts: &[Post],
        first_order: i64,
        reorder: bool,
        cancelled: impl Fn() -> bool,
    ) -> Result<u64> {
        let tx = self.conn.transaction()?;
        let source = Source::GooglePhotosLibrary;
        let now = ts(Utc::now());
        let mut new_posts = 0;
        {
            // url has a unique index. Require the exact matching source,
            // post and media (rather than assuming every known post has a file).
            let mut exists = tx.prepare_cached(
                "SELECT 1 FROM media m
                 JOIN post_sources ps ON ps.platform = m.platform AND ps.post_id = m.post_id AND ps.source = m.source
                 JOIN posts p ON p.platform = m.platform AND p.post_id = m.post_id
                 WHERE m.url = ?1 AND m.platform = ?2 AND m.post_id = ?3 AND m.source = ?4 AND m.idx = 0",
            )?;
            for (i, post) in posts.iter().enumerate() {
                if cancelled() {
                    break;
                }
                anyhow::ensure!(
                    post.platform == Platform::GooglePhotos,
                    "not a Google Photos entry"
                );
                if !reorder
                    && post.media.len() == 1
                    && exists
                        .query_row(
                            params![
                                post.media[0].url,
                                post.platform.as_str(),
                                post.id,
                                source.as_str()
                            ],
                            |_| Ok(()),
                        )
                        .optional()?
                        .is_some()
                {
                    continue;
                }
                if insert_post(&tx, post, source, first_order - i as i64, reorder, &now)? {
                    new_posts += 1;
                }
            }
        }
        tx.commit()?;
        Ok(new_posts)
    }

    pub fn has_post_source(
        &self,
        platform: Platform,
        post_id: &str,
        source: Source,
    ) -> Result<bool> {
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
    pub fn set_nsfw_allowed(
        &self,
        platform: Platform,
        allowed: bool,
        image_check: bool,
    ) -> Result<u64> {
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
        Ok(self.conn.execute(
            "UPDATE media SET status = 'pending', attempts = 0 WHERE status = 'failed'",
            [],
        )? as u64)
    }
}

fn insert_post(
    conn: &rusqlite::Connection,
    post: &Post,
    source: Source,
    feed_order: i64,
    reorder: bool,
    now: &str,
) -> Result<bool> {
    conn.execute(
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
    let new = conn.execute(
            "INSERT OR IGNORE INTO post_sources (platform, post_id, source, seen_at) VALUES (?1, ?2, ?3, ?4)",
            params![post.platform.as_str(), post.id, source.as_str(), now],
        )? > 0;
    for (i, m) in post.media.iter().enumerate() {
        let added = conn.execute(
                "INSERT OR IGNORE INTO media (platform, post_id, source, idx, url, kind, feed_order) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![post.platform.as_str(), post.id, source.as_str(), i as i64, m.url, kind_str(m.kind), feed_order],
            )?;
        if added == 0 && reorder {
            conn.execute(
                "UPDATE media SET feed_order = ?1 WHERE url = ?2 AND source = ?3",
                params![feed_order, m.url, source.as_str()],
            )?;
        }
    }
    Ok(new)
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
