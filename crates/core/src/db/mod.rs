//! The database: posts, files, tags, copies and sync history. One type, `Db`; its
//! methods are grouped by file.

mod copies;
mod library;
mod prints;
mod queue;
mod runs;
mod schema;
mod similar;
mod tags;
#[cfg(test)]
mod tests;
mod text;

use std::cell::RefCell;
use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::Connection;

pub use queue::{MAX_ATTEMPTS, NSFW_IMAGE_SKIP, NSFW_SKIP, PendingMedia};
pub use runs::Scan;
pub use tags::{AnalysisTarget, CHARACTER_MIN_SCORE, Targets};

pub struct Db {
    conn: Connection,
    /// Display threshold for content tags (settings.classifier.tag_threshold).
    tag_min: f32,
    /// Read from the database when the first file is compared.
    prints: RefCell<Option<prints::Prints>>,
    /// Read from the database when similar pictures are looked for the first time.
    looks: RefCell<Option<similar::Looks>>,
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
        schema::migrate(&conn)?;
        Ok(Self { conn, tag_min: 0.5, prints: RefCell::default(), looks: RefCell::default() })
    }
}

fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

fn parse_ts(s: Option<String>) -> Option<DateTime<Utc>> {
    s.and_then(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|t| t.with_timezone(&Utc))
}
