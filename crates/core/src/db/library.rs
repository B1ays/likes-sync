//! What the library shows: search, popular tags, single files and statistics.

use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use super::{Db, parse_ts};
use crate::config::Homes;
use crate::model::*;

pub(super) const MEDIA_SELECT: &str = "SELECT m.id, m.platform, m.source, m.post_id, p.author, p.title, m.url,
    full_path((SELECT path FROM roots WHERE id = m.root_id), m.path),
    m.category, m.score, m.size, m.status, m.error, m.downloaded_at, p.community, p.permalink, m.width, m.height, m.text
    FROM media m JOIN posts p ON p.platform = m.platform AND p.post_id = m.post_id";

pub(super) fn media_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MediaRecord> {
    Ok(MediaRecord {
        id: r.get(0)?,
        platform: r.get(1)?,
        source: r.get(2)?,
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
        permalink: r.get::<_, Option<String>>(15)?.filter(|p| !p.is_empty()),
        width: r.get(16)?,
        height: r.get(17)?,
        copies: Vec::new(),
        text: r.get::<_, Option<String>>(18)?.filter(|t| !t.is_empty()),
        variants: Vec::new(),
    })
}

impl Db {
    /// SQL condition on a media row `m`: a stored file matching every tag and phrase of the
    /// query, copies of a picture as one. It is found by the tags, folder and service of any copy.
    pub(super) fn conditions(
        &self,
        q: &MediaQuery,
    ) -> Result<(String, Vec<rusqlite::types::Value>)> {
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
        let phrases: Vec<String> =
            q.text.iter().filter(|t| crate::text::searchable(t)).cloned().collect();
        if !phrases.is_empty() {
            args.push(self.groups_with_text(&phrases)?.into());
            cond += &format!(" AND m.group_id IN (SELECT value FROM json_each(?{}))", args.len());
        }
        if let Some(f) = q.folder {
            args.push(f.key().to_string().into());
            cond += &format!(
                " AND m.group_id IN (SELECT group_id FROM media WHERE status = 'done' AND category = ?{})",
                args.len()
            );
        }
        let platforms = if q.platforms.is_empty() { q.platform.as_slice() } else { &q.platforms };
        if !platforms.is_empty() {
            let params = vec!["?"; platforms.len()].join(", ");
            cond += &format!(
                " AND m.group_id IN (SELECT group_id FROM media WHERE status IN ('done', 'duplicate') AND platform IN ({params}))"
            );
            args.extend(
                platforms.iter().map(|p| rusqlite::types::Value::from(p.as_str().to_owned())),
            );
        }
        Ok((cond, args))
    }

    /// Stored files the query finds, copies of a picture where the newest of them is.
    pub fn search(&self, q: &MediaQuery) -> Result<SearchResult> {
        if let Some(id) = q.similar_to {
            return self.search_similar(q, id);
        }
        let (cond, mut args) = self.conditions(q)?;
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
        Ok(SearchResult { total: total as u64, items, similar: None, suggested: Vec::new() })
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
        let m = self
            .conn
            .query_row(&format!("{MEDIA_SELECT} WHERE m.id = ?1"), [id], media_row)
            .optional()?;
        Ok(match m {
            Some(m) => self.with_details(vec![m])?.pop(),
            None => None,
        })
    }

    pub(super) fn with_details(&self, mut items: Vec<MediaRecord>) -> Result<Vec<MediaRecord>> {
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

    pub fn stats(&self, homes: &Homes) -> Result<StorageStats> {
        let (total_files, total_bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM media WHERE status = 'done'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let count = |status: &str| -> Result<u64> {
            Ok(self.conn.query_row(
                "SELECT COUNT(*) FROM media WHERE status = ?1",
                [status],
                |r| r.get::<_, i64>(0),
            )? as u64)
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
                 WHERE status = 'done' AND platform <> 'local' AND downloaded_at >= date('now', '-30 days')
                 GROUP BY 1 ORDER BY 1",
            )?,
            storage_root: homes.shared.to_string_lossy().into_owned(),
            folders: self.folders()?,
            misplaced: self.misplaced(homes)?,
            characters: self.distinct_tags(TagKind::Character)?,
            fandoms: self.distinct_tags(TagKind::Fandom)?,
            by_platform: self
                .platforms()?
                .into_iter()
                .map(|p| {
                    self.conn.query_row(
                        "SELECT COUNT(*), COALESCE(SUM(size), 0), MAX(downloaded_at),
                             (SELECT COUNT(DISTINCT group_id) FROM media WHERE status IN ('done', 'duplicate') AND platform = ?1)
                         FROM media WHERE status = 'done' AND platform = ?1",
                        [p.as_str()],
                        |r| {
                            Ok(PlatformSummary {
                                platform: p,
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

    /// The services the program has, then the others that files are left from.
    fn platforms(&self) -> Result<Vec<Platform>> {
        let mut all: Vec<Platform> = Platform::all().collect();
        let mut st = self
            .conn
            .prepare("SELECT DISTINCT platform FROM media WHERE status = 'done' ORDER BY 1")?;
        for p in st.query_map([], |r| r.get::<_, Platform>(0))? {
            let p = p?;
            if !all.contains(&p) {
                all.push(p);
            }
        }
        Ok(all)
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

    /// New location and folder of a stored file.
    pub fn update_file(&self, id: i64, path: &str, category: &str) -> Result<()> {
        let (root, path) = self.split(path)?;
        self.conn.execute(
            "UPDATE media SET path = ?2, category = ?3, root_id = ?4 WHERE id = ?1",
            params![id, path, category, root],
        )?;
        Ok(())
    }

    pub fn update_size(&self, id: i64, size: u64) -> Result<()> {
        self.conn.execute("UPDATE media SET size = ?2 WHERE id = ?1", params![id, size as i64])?;
        Ok(())
    }
}
