//! Tags of a file and what the analysis found in it.

use anyhow::Result;
use chrono::Utc;
use rusqlite::{Connection, params};

use super::{Db, ts};
use crate::model::*;

/// Characters are shown only from this score up, whatever the tag threshold.
pub const CHARACTER_MIN_SCORE: f32 = 0.75;

/// A stored file to (re)analyze.
#[derive(Debug, Clone)]
pub struct AnalysisTarget {
    pub id: i64,
    pub platform: Platform,
    pub path: String,
    /// The storage folder it is in, if any.
    pub root: Option<String>,
    pub category: Option<String>,
    /// Went through the full analysis: its tags and folder are the best there are.
    pub tagged: bool,
}

/// Which stored files to go over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Targets {
    All,
    /// Never analyzed.
    New,
    /// Never analyzed, or only sorted into folders without tags.
    Untagged,
    /// The same and what WD Tagger analyzed: PixAI is to do it again.
    NotPixai,
}

impl Db {
    pub fn set_tag_threshold(&mut self, min: f32) {
        self.tag_min = min;
    }

    /// SQL condition on a media_tags row `mt` joined to its tag `t`: shown to the user.
    pub(super) fn visible(&self) -> String {
        format!(
            "((t.kind = 'character' AND mt.score >= {c}) OR (t.kind = 'fandom') OR (t.kind = 'general' AND mt.score >= {g}))",
            c = CHARACTER_MIN_SCORE.max(self.tag_min),
            g = self.tag_min
        )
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
                "INSERT INTO media_tags (media_id, tag_id, score, source) VALUES (?1, ?2, ?3, 'model')
                 ON CONFLICT (media_id, tag_id) DO UPDATE SET score = MAX(score, excluded.score)",
                params![id, tag_id, t.score],
            )?;
        }
        Ok(())
    }

    /// Stored files to analyze.
    pub fn analysis_targets(&self, which: Targets) -> Result<Vec<AnalysisTarget>> {
        let mut st = self.conn.prepare(
            "SELECT m.id, m.platform, full_path((SELECT path FROM roots WHERE id = m.root_id), m.path), m.category, m.analyzed_at IS NOT NULL AND m.untagged = 0,
                 (SELECT path FROM roots WHERE id = m.root_id)
             FROM media m
             WHERE m.status = 'done' AND m.path IS NOT NULL
               AND (?1 = 0 OR m.analyzed_at IS NULL OR (?1 >= 2 AND m.untagged = 1)
                 -- empty: the file cannot be decoded
                 OR (?1 = 3 AND COALESCE((SELECT length(look) FROM media_looks WHERE media_id = m.id), -1) NOT IN (0, ?2, ?3)))
             ORDER BY m.id",
        )?;
        let which = match which {
            Targets::All => 0,
            Targets::New => 1,
            Targets::Untagged => 2,
            Targets::NotPixai => 3,
        };
        let pixai = &super::similar::PIXAI;
        let args = params![which, pixai.numbers() as i64, pixai.tagger as i64];
        let rows = st.query_map(args, |r| {
            Ok(AnalysisTarget {
                id: r.get(0)?,
                platform: r.get(1)?,
                path: r.get(2)?,
                category: r.get(3)?,
                tagged: r.get(4)?,
                root: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Replaces a file's tags and rating with a new analysis.
    pub fn set_analysis(&self, id: i64, tags: &[NewTag], rating: Option<&str>) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM media_tags WHERE media_id = ?1", [id])?;
        Self::insert_tags(&tx, id, tags)?;
        tx.execute(
            "UPDATE media SET analyzed_at = ?2, rating = ?3, untagged = 0 WHERE id = ?1",
            params![id, ts(Utc::now()), rating],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The folder of a file was determined without looking for tags.
    pub fn set_sorted(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET analyzed_at = ?2, untagged = 1 WHERE id = ?1",
            params![id, ts(Utc::now())],
        )?;
        Ok(())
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
}
