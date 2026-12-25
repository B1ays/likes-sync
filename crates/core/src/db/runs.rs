//! History of syncs and how far each feed has got.

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use super::{Db, parse_ts, ts};
use crate::model::*;

/// A walk through a feed from its newest post down to the known ones.
#[derive(Debug, Clone)]
pub struct Scan {
    /// Posts recorded before this moment were there before the scan. A scan that broke
    /// off keeps the moment it began, so the next one does not stop at its posts.
    pub(super) since: String,
    /// The feed has never been read to the end.
    pub initial: bool,
    /// The previous scan broke off: this one goes over its posts again.
    pub resumed: bool,
}

impl Db {
    pub fn start_run(&self, trigger: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO sync_runs (started_at, trigger) VALUES (?1, ?2)",
            params![ts(Utc::now()), trigger],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn finish_run(
        &self,
        id: i64,
        new_posts: u64,
        new_files: u64,
        errors: u64,
        message: Option<&str>,
    ) -> Result<()> {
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

    /// When the last sync that went to the end finished.
    pub fn last_finished_run(&self) -> Result<Option<DateTime<Utc>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT MAX(finished_at) FROM sync_runs WHERE message IS NOT ?1",
                [SyncRun::CANCELLED],
                |r| r.get::<_, Option<String>>(0),
            )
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

    /// Marks the feed as being read, until `set_source_synced`.
    pub fn begin_scan(&self, source: Source) -> Result<Scan> {
        let now = ts(Utc::now());
        let since: String = self.conn.query_row(
            "INSERT INTO source_state (source, scan_since) VALUES (?1, ?2)
             ON CONFLICT(source) DO UPDATE SET scan_since = COALESCE(scan_since, excluded.scan_since)
             RETURNING scan_since",
            params![source.as_str(), now],
            |r| r.get(0),
        )?;
        Ok(Scan { resumed: since != now, since, initial: !self.initial_done(source)? })
    }

    pub fn set_source_synced(&self, source: Source) -> Result<()> {
        self.conn.execute(
            "INSERT INTO source_state (source, initial_done, last_sync) VALUES (?1, 1, ?2)
             ON CONFLICT(source) DO UPDATE SET initial_done = 1, last_sync = excluded.last_sync,
                 scan_since = NULL",
            params![source.as_str(), ts(Utc::now())],
        )?;
        Ok(())
    }
}
