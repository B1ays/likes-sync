//! Text read from the pictures.

use anyhow::Result;
use rusqlite::params;

use super::Db;
use crate::text;

impl Db {
    /// Stored files whose text has not been read yet, then those to read again; the newest
    /// in the feeds first.
    pub fn without_text(&self) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT id FROM media WHERE status = 'done' AND path IS NOT NULL AND (text IS NULL OR text_old = 1)
             ORDER BY text IS NOT NULL, feed_order DESC, id",
        )?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Keeps what was read; empty when the picture has no text.
    pub fn set_text(&self, id: i64, text: &str) -> Result<()> {
        self.conn
            .execute("UPDATE media SET text = ?2, text_old = 0 WHERE id = ?1", params![id, text])?;
        Ok(())
    }

    /// Groups of copies in which some copy has every phrase, as a JSON list. The reader's
    /// mistakes are forgiven, so this is not a job for SQL.
    pub(super) fn groups_with_text(&self, phrases: &[String]) -> Result<String> {
        let mut st = self.conn.prepare_cached(
            "SELECT group_id, text FROM media WHERE status = 'done' AND text <> ''",
        )?;
        let mut rows = st.query([])?;
        let mut out: Vec<i64> = Vec::new();
        while let Some(r) = rows.next()? {
            let stored = r.get_ref(1)?.as_str()?;
            if phrases.iter().all(|q| text::find(stored, q).is_some())
                && let Some(group) = r.get(0)?
            {
                out.push(group);
            }
        }
        Ok(serde_json::to_string(&out)?)
    }
}
