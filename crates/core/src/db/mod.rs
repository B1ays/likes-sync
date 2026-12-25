//! The database: posts, files, tags, copies and sync history. One type, `Db`; its
//! methods are grouped by file.

mod copies;
mod library;
mod queue;
mod runs;
mod schema;
mod tags;
#[cfg(test)]
mod tests;
mod text;

use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::Connection;

pub use queue::{MAX_ATTEMPTS, NSFW_IMAGE_SKIP, NSFW_SKIP, PendingMedia};
pub use tags::{AnalysisTarget, CHARACTER_MIN_SCORE, Targets};

pub struct Db {
    conn: Connection,
    /// Display threshold for content tags (settings.classifier.tag_threshold).
    tag_min: f32,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    /// A separate WAL reader never takes the writer's application mutex.
    /// No migrations or settings writes are allowed on this connection.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self { conn, tag_min: 0.5 })
    }

    /// Keep compound queries (e.g. Stats) on one consistent WAL snapshot.
    pub fn read_snapshot<T>(&self, f: impl FnOnce(&Self) -> T) -> Result<T> {
        let tx = self.conn.unchecked_transaction()?;
        let result = f(self);
        tx.commit()?;
        Ok(result)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        schema::migrate(&conn)?;
        Ok(Self { conn, tag_min: 0.5 })
    }
}

fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

fn parse_ts(s: Option<String>) -> Option<DateTime<Utc>> {
    s.and_then(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|t| t.with_timezone(&Utc))
}
