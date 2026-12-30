//! Posts from the feeds and the queue of files to download.

use anyhow::Result;
use chrono::Utc;
use rusqlite::{OptionalExtension, params};

use super::{Db, Scan, ts};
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
}

impl Db {
    /// Records a page of a feed. `top`: place in the library of its first post.
    /// Returns the number of new posts and whether the scan has reached the posts
    /// that were known before it.
    pub fn record_page(
        &mut self,
        posts: &[Post],
        source: Source,
        scan: &Scan,
        top: i64,
    ) -> Result<(u64, bool)> {
        let (mut new, mut all_known) = (0, true);
        for (post, i) in posts.iter().zip(0..) {
            // a scan that goes on puts the posts of the broken one in line with the new
            // ones; those known before both keep their places
            let known = self.known_before(post, source, scan)?;
            if self.upsert_post(post, source, top - i, scan.initial || !known)? {
                new += 1;
            }
            all_known &= known;
        }
        Ok((new, all_known && !posts.is_empty() && !scan.initial))
    }

    fn known_before(&self, post: &Post, source: Source, scan: &Scan) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM post_sources
             WHERE platform = ?1 AND post_id = ?2 AND source = ?3 AND seen_at < ?4)",
            params![post.platform.as_str(), post.id, source.as_str(), scan.since],
            |r| r.get(0),
        )?)
    }

    /// Records the post and its media. Returns true when the post is new for this source.
    /// `feed_order`: place in the library, larger is newer. `reorder` also moves files
    /// this source already has: a sync that was cut short starts over from the top.
    pub fn upsert_post(
        &mut self,
        post: &Post,
        source: Source,
        feed_order: i64,
        reorder: bool,
    ) -> Result<bool> {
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
            "SELECT m.id, m.platform, m.source, m.post_id, m.idx, m.url, m.kind, p.author
             FROM media m JOIN posts p ON p.platform = m.platform AND p.post_id = m.post_id
             WHERE m.status = 'pending' AND m.attempts < ?1
             ORDER BY m.id LIMIT ?2",
        )?;
        let rows = st.query_map(params![MAX_ATTEMPTS, limit as i64], |r| {
            Ok(PendingMedia {
                id: r.get(0)?,
                platform: r.get(1)?,
                source: r.get(2)?,
                post_id: r.get(3)?,
                idx: r.get(4)?,
                url: r.get(5)?,
                kind: parse_kind(&r.get::<_, String>(6)?),
                author: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The place of a file in its post.
    pub fn index_of(&self, id: i64) -> Result<i64> {
        Ok(self.conn.query_row("SELECT idx FROM media WHERE id = ?1", [id], |r| r.get(0))?)
    }

    pub fn pending_count(&self) -> Result<u64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM media WHERE status = 'pending' AND attempts < ?1",
            [MAX_ATTEMPTS],
            |r| r.get::<_, i64>(0),
        )? as u64)
    }

    /// Id and path of an already stored file with the same content hash. Only among the
    /// services that share a folder with this one: a folder has every file of its services.
    /// The user's own files do not count: they may be deleted any time.
    pub fn find_by_hash(&self, hash: &str, p: Platform) -> Result<Option<(i64, String)>> {
        let home = self.homes.of(p);
        let mut st = self.conn.prepare_cached(
            "SELECT id, full_path((SELECT path FROM roots WHERE id = media.root_id), media.path), platform
             FROM media WHERE hash = ?1 AND status = 'done' AND path IS NOT NULL AND platform <> 'local' ORDER BY id",
        )?;
        let mut rows = st.query([hash])?;
        while let Some(r) = rows.next()? {
            if self.homes.of(r.get(2)?) == home {
                return Ok(Some((r.get(0)?, r.get(1)?)));
            }
        }
        Ok(None)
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
        let (root, path) = self.split(path)?;
        self.conn.execute(
            "UPDATE media SET status = 'done', hash = ?2, path = ?3, size = ?4, category = ?5, score = ?6,
             error = NULL, downloaded_at = ?7, root_id = ?8, group_id = COALESCE(group_id,
                (SELECT o.group_id FROM media o WHERE o.hash = ?2 AND o.status = 'done' AND o.id != ?1 ORDER BY o.id LIMIT 1), id)
             WHERE id = ?1",
            params![id, hash, path, size as i64, category, score, ts(Utc::now()), root],
        )?;
        Ok(())
    }

    /// The same file as `original`: another post of a stored picture.
    pub fn mark_duplicate(&self, id: i64, hash: &str, original: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET status = 'duplicate', hash = ?2, downloaded_at = ?4,
             path = (SELECT path FROM media WHERE id = ?3),
             root_id = (SELECT root_id FROM media WHERE id = ?3), group_id = (SELECT group_id FROM media WHERE id = ?3)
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
