//! The database: posts, files, tags, copies and sync history. One type, `Db`; its
//! methods are grouped by file.

mod copies;
mod homes;
mod library;
mod local;
mod prints;
mod queue;
mod roots;
mod runs;
mod schema;
mod similar;
mod tags;
#[cfg(test)]
mod tests;
mod text;

use std::cell::RefCell;
use std::path::Path;

use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};

use crate::config::Homes;
use crate::t;

pub use homes::{Member, Placed, Settled, Stored, settle};
pub use local::{FoundFile, KnownFile};
pub use queue::{MAX_ATTEMPTS, NSFW_IMAGE_SKIP, NSFW_SKIP, PendingMedia};
pub use roots::folder_in_place;
pub use runs::Scan;
pub use tags::{AnalysisTarget, CHARACTER_MIN_SCORE, Targets};

pub struct Db {
    conn: Connection,
    /// Display threshold for content tags (settings.classifier.tag_threshold).
    tag_min: f32,
    /// Read from the database when the first file is compared.
    prints: RefCell<Option<prints::Prints>>,
    /// Read from the database when similar pictures are looked for the first time.
    looks: RefCell<Option<[similar::Looks; 2]>>,
    /// Where new files go: they are stored relative to these folders.
    homes: Homes,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        // without a copy the program still has to work: a full disk must not lock the library
        if let Err(e) = schema::back_up(&conn, &path.with_file_name("backup")) {
            tracing::warn!("no copy of the database before its update: {e:#}");
        }
        Self::init(conn)
    }

    /// Whether a newer version of the program has changed the database, so that this one
    /// will not open it.
    pub fn is_newer(path: &Path) -> bool {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .is_ok_and(|conn| schema::is_newer(&conn).unwrap_or(false))
    }

    /// After a newer version of the program did not work: puts back the copy made before it
    /// changed the database. What it left stays next to the copy.
    pub fn go_back(path: &Path) -> Result<()> {
        if !Self::is_newer(path) {
            return Ok(());
        }
        schema::go_back(path)
    }

    /// A second connection to a database that is open already, only for reading: it does
    /// not wait for a write in progress. Similar pictures are not for it: what is kept in
    /// memory for them follows the changes made through the main one.
    pub fn open_reader(path: &Path) -> Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Self::with(conn)
    }

    /// Runs several queries on one state of the database, whatever is written meanwhile.
    pub fn snapshot<T>(&self, read: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        let _tx = self.conn.unchecked_transaction()?;
        read(self)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        if schema::is_newer(&conn)? {
            bail!(t!(error.newer_library));
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        schema::migrate(&conn)?;
        Self::with(conn)
    }

    fn with(conn: Connection) -> Result<Self> {
        roots::register(&conn)?;
        Ok(Self {
            conn,
            tag_min: 0.5,
            prints: RefCell::default(),
            looks: RefCell::default(),
            homes: Homes::default(),
        })
    }
}

fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

fn parse_ts(s: Option<String>) -> Option<DateTime<Utc>> {
    s.and_then(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|t| t.with_timezone(&Utc))
}
