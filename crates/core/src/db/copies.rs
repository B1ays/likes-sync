//! Copies of one picture: which files belong together and which of them is shown.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::Db;
use super::prints::Prints;
use crate::fingerprint::Fingerprint;
use crate::model::*;

impl Db {
    /// Stored files not compared with the others yet: id and path.
    pub fn without_fingerprint(&self) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare(
            "SELECT id, full_path((SELECT path FROM roots WHERE id = media.root_id), media.path) FROM media WHERE status = 'done' AND path IS NOT NULL AND pdq IS NULL ORDER BY id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Keeps a file's fingerprint and joins it with the copies already stored. `None`:
    /// the file cannot be decoded. Returns true when it joined a card.
    pub fn set_fingerprint(&self, id: i64, f: Option<&Fingerprint>) -> Result<bool> {
        let mut prints = self.prints.borrow_mut();
        let prints = match &mut *prints {
            Some(p) => p,
            none => none.insert(Prints::load(&self.conn)?),
        };
        let hash = f.and_then(|f| f.hash);
        let near = hash.map_or_else(Vec::new, |h| prints.near(&h));
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE media SET pdq = ?2, width = ?3, height = ?4, group_id = COALESCE(group_id, id) WHERE id = ?1",
            params![id, hash.as_ref().map_or(&[][..], |h| &h[..]), f.map(|f| f.width), f.map(|f| f.height)],
        )?;
        let mut joined = false;
        for (_, other, print) in &near {
            // it may have another fingerprint by now, or its file may be gone
            let stored: bool = tx
                .prepare_cached("SELECT EXISTS (SELECT 1 FROM media WHERE id = ?1 AND status = 'done' AND pdq = ?2)")?
                .query_row(params![other, &print[..]], |r| r.get(0))?;
            if stored && *other != id {
                joined |= Self::join(&tx, id, *other)?;
            }
        }
        Self::pick_shown(&tx, id)?;
        tx.commit()?;
        if let Some(hash) = hash
            && !near.iter().any(|(_, other, print)| *other == id && *print == hash)
        {
            prints.add(id, hash);
        }
        Ok(joined)
    }

    fn group_of(tx: &Connection, id: i64) -> Result<Option<i64>> {
        Ok(tx
            .query_row("SELECT group_id FROM media WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    /// Puts two files' groups together unless the user has separated any two of their files.
    fn join(tx: &Connection, id: i64, other: i64) -> Result<bool> {
        let (Some(a), Some(b)) = (Self::group_of(tx, id)?, Self::group_of(tx, other)?) else {
            return Ok(false);
        };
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
    pub(super) fn pick_shown(tx: &Connection, id: i64) -> Result<()> {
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
        let stored = tx
            .query_row("SELECT group_id FROM media WHERE id = ?1 AND status = 'done'", [id], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?;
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
        let stored: Vec<i64> = tx
            .prepare("SELECT id FROM media WHERE group_id = ?1 AND status = 'done'")?
            .query_map([group], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        tx.execute(
            "INSERT OR IGNORE INTO media_apart (a, b) SELECT m.id, n.id FROM media m JOIN media n ON n.id > m.id
             WHERE m.group_id = ?1 AND n.group_id = ?1 AND m.status = 'done' AND n.status = 'done' AND m.hash IS NOT n.hash",
            [group],
        )?;
        tx.execute(
            "UPDATE media SET group_id = COALESCE((SELECT MIN(o.id) FROM media o WHERE o.hash = media.hash AND o.status = 'done'), group_id)
             WHERE group_id = ?1 AND status = 'duplicate'",
            [group],
        )?;
        // the same file in the folders of two services stays one card
        tx.execute(
            "UPDATE media SET chosen = 0, group_id = COALESCE((SELECT MIN(o.id) FROM media o WHERE o.hash = media.hash AND o.status = 'done'), id)
             WHERE group_id = ?1 AND status = 'done'",
            [group],
        )?;
        for id in stored {
            Self::pick_shown(&tx, id)?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Every post a file's picture came from, the shown file first; empty when there is one.
    pub(super) fn copies(&self, id: i64) -> Result<Vec<MediaCopy>> {
        let mut st = self.conn.prepare_cached(
            "SELECT m.id, m.platform, m.source, p.author, p.community, p.permalink,
                    COALESCE(m.width, o.width), COALESCE(m.height, o.height), COALESCE(m.size, o.size),
                    m.status = 'done' AND m.hidden = 0,
                    m.status = 'duplicate' OR m.hidden = 1 AND EXISTS (SELECT 1 FROM media x
                        WHERE x.hash = m.hash AND x.group_id = m.group_id AND x.status = 'done' AND x.hidden = 0)
             FROM media m JOIN posts p ON p.platform = m.platform AND p.post_id = m.post_id
             LEFT JOIN media o ON m.status = 'duplicate'
                  AND o.id = (SELECT MIN(x.id) FROM media x WHERE x.hash = m.hash AND x.status = 'done')
             WHERE m.group_id = (SELECT group_id FROM media WHERE id = ?1) AND m.status IN ('done', 'duplicate')
             ORDER BY 10 DESC, 11, m.id",
        )?;
        let rows = st.query_map([id], |r| {
            Ok(MediaCopy {
                id: r.get(0)?,
                platform: r.get(1)?,
                source: r.get(2)?,
                author: r.get(3)?,
                community: r.get(4)?,
                permalink: r.get::<_, Option<String>>(5)?.filter(|p| !p.is_empty()),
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
}
