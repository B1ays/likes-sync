//! Pictures in the user's own folders. A file has a row while it is there; the program
//! writes only to the database.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};

use super::{Db, parse_ts, ts};
use crate::model::*;
use crate::t;

/// Files looked at to tell whether a folder is the one that was moved.
const SAMPLE: usize = 100;

/// What is remembered about a file to see whether it has changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownFile {
    pub id: i64,
    pub size: u64,
    /// Milliseconds since 1970.
    pub modified: i64,
    /// None: it is not a picture.
    pub hash: Option<String>,
}

/// A file found in a local folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    /// Inside the folder, with `/`.
    pub path: String,
    pub size: u64,
    /// Milliseconds since 1970.
    pub modified: i64,
}

/// The name of the folder a file lies in, from the one that was added.
fn place(root: &str, path: &str) -> String {
    let name = Path::new(root).file_name().map_or(root.into(), |n| n.to_string_lossy());
    match path.rsplit_once('/') {
        Some((dir, _)) => format!("{name}/{dir}"),
        None => name.into_owned(),
    }
}

fn url(root: i64, path: &str) -> String {
    format!("local://{root}/{path}")
}

fn date(modified: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(modified).unwrap_or_default()
}

impl Db {
    /// The user's folders. The disk is not asked: all count as present.
    pub fn local_folders(&self) -> Result<Vec<LocalFolder>> {
        let mut st = self.conn.prepare(
            "SELECT r.id, r.path, l.skipped, l.checked_at, COUNT(m.id), COALESCE(SUM(m.size), 0)
             FROM local_folders l JOIN roots r ON r.id = l.root_id
             LEFT JOIN media m ON m.root_id = r.id AND m.platform = 'local' AND m.status = 'done'
             GROUP BY r.id ORDER BY r.id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(LocalFolder {
                id: r.get(0)?,
                path: r.get(1)?,
                skipped: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                checked_at: parse_ts(r.get(3)?),
                files: r.get::<_, i64>(4)? as u64,
                bytes: r.get::<_, i64>(5)? as u64,
                present: true,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn local_folder(&self, id: i64) -> Result<LocalFolder> {
        match self.local_folders()?.into_iter().find(|f| f.id == id) {
            Some(f) => Ok(f),
            None => bail!("{}", t!(local.unknown)),
        }
    }

    pub fn add_local_folder(&self, path: &Path, skipped: &[String]) -> Result<i64> {
        let Some(path) = path.to_str() else {
            bail!("{}", t!(storage.folder_not_there, path = path.display()))
        };
        let tx = self.conn.unchecked_transaction()?;
        // files of the services may be left in it from the time it was their folder
        tx.execute("INSERT OR IGNORE INTO roots (path) VALUES (?1)", [path])?;
        let id = tx.query_row("SELECT id FROM roots WHERE path = ?1", [path], |r| r.get(0))?;
        tx.execute(
            "INSERT INTO local_folders (root_id, skipped) VALUES (?1, ?2)",
            params![id, serde_json::to_string(skipped)?],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Leaves out other subfolders; the files of those leave the library.
    pub fn set_local_skipped(&self, id: i64, skipped: &[String]) -> Result<()> {
        self.local_folder(id)?;
        self.conn.execute(
            "UPDATE local_folders SET skipped = ?2 WHERE root_id = ?1",
            params![id, serde_json::to_string(skipped)?],
        )?;
        let gone: Vec<i64> = self
            .local_files(id)?
            .into_iter()
            .filter(|(path, _)| left_out(skipped, path))
            .map(|(_, f)| f.id)
            .collect();
        self.drop_local(&gone)
    }

    /// The folder is at another place now. Nothing is changed when its files are not there.
    pub fn move_local_folder(&self, id: i64, new: &Path) -> Result<()> {
        self.local_folder(id)?;
        let Some(new) = new.to_str() else {
            bail!("{}", t!(storage.folder_not_there, path = new.display()))
        };
        let files: Vec<(String, KnownFile)> = self.local_files(id)?.into_iter().collect();
        let sample: Vec<_> = files.iter().step_by(files.len().div_ceil(SAMPLE).max(1)).collect();
        let found = sample.iter().filter(|(p, _)| Path::new(new).join(p).is_file()).count();
        if found * 2 < sample.len() {
            bail!("{}", t!(storage.folder_wrong, path = new, found = found, count = sample.len()));
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("INSERT OR IGNORE INTO roots (path) VALUES (?1)", [new])?;
        let to: i64 = tx.query_row("SELECT id FROM roots WHERE path = ?1", [new], |r| r.get(0))?;
        if to != id {
            tx.execute("UPDATE local_folders SET root_id = ?2 WHERE root_id = ?1", [id, to])?;
            tx.execute(
                "UPDATE media SET root_id = ?2 WHERE root_id = ?1 AND platform = 'local'",
                [id, to],
            )?;
            for (path, f) in &files {
                tx.execute(
                    "UPDATE media SET url = ?2 WHERE id = ?1",
                    params![f.id, url(to, path)],
                )?;
                tx.execute(
                    "UPDATE posts SET author = ?2 WHERE platform = 'local' AND post_id = ?1",
                    params![f.id.to_string(), place(new, path)],
                )?;
            }
            Self::drop_root(&tx, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Takes the folder out of the library. Its files stay on the disk.
    pub fn remove_local_folder(&self, id: i64) -> Result<()> {
        self.local_folder(id)?;
        let all: Vec<i64> = self.local_files(id)?.into_values().map(|f| f.id).collect();
        self.conn.execute("DELETE FROM local_folders WHERE root_id = ?1", [id])?;
        self.drop_local(&all)?;
        Self::drop_root(&self.conn, id)
    }

    /// Forgets a folder nothing refers to.
    pub(super) fn drop_root(tx: &Connection, id: i64) -> Result<()> {
        tx.execute(
            "DELETE FROM roots WHERE id = ?1
             AND id NOT IN (SELECT root_id FROM media WHERE root_id IS NOT NULL)
             AND id NOT IN (SELECT root_id FROM local_folders)",
            [id],
        )?;
        Ok(())
    }

    /// What is known of a folder's files, by the path inside it.
    pub fn local_files(&self, folder: i64) -> Result<HashMap<String, KnownFile>> {
        let mut st = self.conn.prepare_cached(
            "SELECT path, id, size, modified, hash FROM media
             WHERE root_id = ?1 AND platform = 'local' AND path IS NOT NULL",
        )?;
        let rows = st.query_map([folder], |r| {
            let known = KnownFile {
                id: r.get(1)?,
                size: r.get::<_, Option<i64>>(2)?.unwrap_or(0) as u64,
                modified: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                hash: r.get(4)?,
            };
            Ok((r.get(0)?, known))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The rows of one place, at most one.
    pub fn local_files_at(&self, folder: i64, path: &str) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare_cached("SELECT id FROM media WHERE url = ?1")?;
        let rows = st.query_map([url(folder, path)], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The files of the services that lie in this folder: they are in the library already.
    pub fn stored_inside(&self, folder: &Path) -> Result<HashSet<PathBuf>> {
        let mut st = self.conn.prepare(
            "SELECT full_path((SELECT path FROM roots WHERE id = media.root_id), path) FROM media
             WHERE status = 'done' AND platform <> 'local' AND path IS NOT NULL",
        )?;
        let mut rows = st.query([])?;
        let mut out = HashSet::new();
        while let Some(r) = rows.next()? {
            let path = PathBuf::from(r.get::<_, String>(0)?);
            if path.starts_with(folder) {
                out.insert(path);
            }
        }
        Ok(out)
    }

    /// Whether a new file is still wanted: the folder may have been removed, or a
    /// subfolder left out, since the files were listed.
    fn wanted(&self, folder: i64, path: &str) -> Result<Option<String>> {
        let row = self
            .conn
            .prepare_cached(
                "SELECT r.path, l.skipped FROM local_folders l JOIN roots r ON r.id = l.root_id WHERE r.id = ?1",
            )?
            .query_row([folder], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .optional()?;
        Ok(row.and_then(|(root, skipped)| {
            let skipped: Vec<String> = serde_json::from_str(&skipped).unwrap_or_default();
            (!left_out(&skipped, path)).then_some(root)
        }))
    }

    /// Adds a file. `hash`: None when it is not a picture, which is only remembered.
    /// Returns the id, or None when it is not wanted any more.
    pub fn add_local(
        &self,
        folder: i64,
        f: &FoundFile,
        hash: Option<&str>,
        category: Option<&str>,
    ) -> Result<Option<i64>> {
        let Some(root) = self.wanted(folder, &f.path)? else { return Ok(None) };
        let tx = self.conn.unchecked_transaction()?;
        let date = date(f.modified);
        tx.execute(
            "INSERT INTO media (platform, post_id, source, idx, url, kind, status, error, hash, path, root_id, size,
                 modified, category, downloaded_at, feed_order)
             VALUES ('local', '', ?1, 0, ?2, 'image', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                Source::LOCAL_FOLDERS.as_str(),
                url(folder, &f.path),
                if hash.is_some() { "done" } else { "skipped" },
                hash.is_none().then_some("not a picture"),
                hash,
                f.path,
                folder,
                f.size as i64,
                f.modified,
                category,
                ts(date),
                date.timestamp_micros(),
            ],
        )?;
        let id = tx.last_insert_rowid();
        // the same file elsewhere is on the same card
        tx.execute(
            "UPDATE media SET post_id = ?2, group_id = COALESCE((SELECT o.group_id FROM media o
                 WHERE o.hash = media.hash AND o.status = 'done' AND o.id <> ?1 ORDER BY o.id LIMIT 1), id)
             WHERE id = ?1",
            params![id, id.to_string()],
        )?;
        tx.execute(
            "INSERT INTO posts (platform, post_id, author, title, permalink, nsfw, created_at, first_seen)
             VALUES ('local', ?1, ?2, '', '', 0, ?3, ?4)",
            params![id.to_string(), place(&root, &f.path), ts(date), ts(Utc::now())],
        )?;
        tx.commit()?;
        Ok(Some(id))
    }

    /// A stored file with the same content that was looked through already.
    pub fn analyzed_twin(&self, hash: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT id FROM media WHERE hash = ?1 AND status = 'done' AND analyzed_at IS NOT NULL
                 AND pdq IS NOT NULL ORDER BY id LIMIT 1",
            )?
            .query_row([hash], |r| r.get(0))
            .optional()?)
    }

    /// Everything known about `twin` is true for the file with the same content, too.
    pub fn describe_local(&self, id: i64, twin: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let size: i64 = tx.query_row("SELECT size FROM media WHERE id = ?1", [id], |r| r.get(0))?;
        self.describe_as(id, twin)?;
        // tags may have been written into the other one
        tx.execute("UPDATE media SET size = ?2 WHERE id = ?1", [id, size])?;
        Self::pick_shown(&tx, id)?;
        tx.commit()?;
        self.remember(id)
    }

    /// A known file is at another place, or was only saved again. False when it is not
    /// wanted there any more.
    pub fn moved_local(&self, id: i64, folder: i64, f: &FoundFile) -> Result<bool> {
        let Some(root) = self.wanted(folder, &f.path)? else { return Ok(false) };
        let tx = self.conn.unchecked_transaction()?;
        let date = date(f.modified);
        tx.execute(
            "UPDATE media SET root_id = ?2, path = ?3, url = ?4, size = ?5, modified = ?6, downloaded_at = ?7,
                 feed_order = ?8 WHERE id = ?1",
            params![
                id,
                folder,
                f.path,
                url(folder, &f.path),
                f.size as i64,
                f.modified,
                ts(date),
                date.timestamp_micros()
            ],
        )?;
        tx.execute(
            "UPDATE posts SET author = ?2 WHERE platform = 'local' AND post_id = ?1",
            params![id.to_string(), place(&root, &f.path)],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Takes files out of the library: only rows of the database, and only of local folders.
    pub fn drop_local(&self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        let list = serde_json::to_string(ids)?;
        let ids: Vec<i64> = tx
            .prepare(
                "SELECT id FROM media WHERE platform = 'local' AND id IN (SELECT value FROM json_each(?1))",
            )?
            .query_map([&list], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let list = serde_json::to_string(&ids)?;
        let of = "IN (SELECT value FROM json_each(?1))";
        let groups: BTreeSet<i64> = tx
            .prepare(&format!("SELECT group_id FROM media WHERE id {of} AND group_id IS NOT NULL"))?
            .query_map([&list], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for table in ["media_tags", "media_looks"] {
            tx.execute(&format!("DELETE FROM {table} WHERE media_id {of}"), [&list])?;
        }
        tx.execute(&format!("DELETE FROM media_apart WHERE a {of} OR b {of}"), [&list])?;
        tx.execute(
            "DELETE FROM posts WHERE platform = 'local' AND post_id IN
             (SELECT CAST(value AS TEXT) FROM json_each(?1))",
            [&list],
        )?;
        // SQLite would give the largest id again, and what is kept about it elsewhere (the
        // groups, the pictures in a window) would go to another file: that row stays, empty
        tx.execute(
            &format!(
                "UPDATE media SET status = 'gone', url = 'gone:' || id, path = NULL, root_id = NULL, hash = NULL,
                 group_id = NULL, pdq = NULL, text = NULL, size = NULL WHERE id {of}"
            ),
            [&list],
        )?;
        tx.execute(
            "DELETE FROM media WHERE status = 'gone' AND id < (SELECT MAX(id) FROM media)",
            [],
        )?;
        for group in groups {
            let left: Option<i64> = tx
                .query_row(
                    "SELECT id FROM media WHERE group_id = ?1 AND status = 'done' LIMIT 1",
                    [group],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = left {
                Self::pick_shown(&tx, id)?;
            }
        }
        tx.commit()?;
        // read again by the next who needs them
        *self.prints.borrow_mut() = None;
        for id in ids {
            self.forget_look(id);
        }
        Ok(())
    }

    pub fn local_checked(&self, folder: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE local_folders SET checked_at = ?2 WHERE root_id = ?1",
            params![folder, ts(Utc::now())],
        )?;
        Ok(())
    }

    /// The folder a file is sorted into, for a file that is not moved there.
    pub fn set_category(&self, id: i64, category: &str) -> Result<()> {
        self.conn.execute("UPDATE media SET category = ?2 WHERE id = ?1", params![id, category])?;
        Ok(())
    }
}
