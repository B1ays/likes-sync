//! Where the files are. A file under a storage folder is kept as that folder's number and
//! the path inside it, so a library that was moved is found again by changing one row. A
//! file outside every known folder keeps its full path.

use std::path::{Component, Path, PathBuf};

use anyhow::{Result, bail};
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, params};

use super::Db;
use crate::config::Homes;
use crate::model::StorageFolder;
use crate::t;

/// Files looked at to tell whether a folder is the one that was moved.
const SAMPLE: usize = 100;

/// The path inside a folder as it is kept, with `/` on every system.
fn inside(root: &Path, full: &Path) -> Option<String> {
    let parts = full.strip_prefix(root).ok()?.components().map(|c| match c {
        Component::Normal(part) => part.to_str(),
        _ => None,
    });
    let parts: Option<Vec<_>> = parts.collect();
    parts.filter(|p| !p.is_empty()).map(|p| p.join("/"))
}

fn join(root: &str, inside: &str) -> String {
    let mut full = PathBuf::from(root);
    full.extend(inside.split('/'));
    full.to_string_lossy().into_owned()
}

/// SQL `full_path(folder, path)`: the path on this computer. No folder: it is full already.
pub(super) fn register(conn: &Connection) -> Result<()> {
    conn.create_scalar_function(
        "full_path",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |c| {
            let root: Option<String> = c.get(0)?;
            let path: Option<String> = c.get(1)?;
            Ok(match (root, path) {
                (Some(root), Some(path)) => Some(join(&root, &path)),
                (_, path) => path,
            })
        },
    )?;
    Ok(())
}

/// Whether any of the files is in the folder. A sync makes the folder anew when it is
/// gone, so its being there says little.
pub fn folder_in_place(root: &str, files: &[String]) -> bool {
    Path::new(root).is_dir()
        && (files.is_empty() || files.iter().any(|p| Path::new(&join(root, p)).is_file()))
}

impl Db {
    /// The folders new files go to. Files stored under them with their full path, as all
    /// were before, or as a part of a larger folder are kept relative to them from now on.
    pub fn set_homes(&mut self, homes: &Homes) -> Result<()> {
        let before = std::mem::replace(&mut self.homes, homes.clone());
        let before: Vec<&str> = before.all().into_iter().filter_map(Path::to_str).collect();
        let tx = self.conn.unchecked_transaction()?;
        // a sync that runs now may go on filling the folder it started with
        for path in &before {
            tx.execute("INSERT OR IGNORE INTO roots (path) VALUES (?1)", [path])?;
        }
        let around: Vec<i64> = tx
            .prepare("SELECT id, path FROM roots")?
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|(_, root)| {
                let root = Path::new(root);
                homes.all().into_iter().any(|home| home != root && home.starts_with(root))
            })
            .map(|(id, _)| id)
            .collect();
        let full: Vec<(i64, Option<i64>, String)> = tx
            .prepare(
                "SELECT id, root_id, full_path((SELECT path FROM roots WHERE id = root_id), path)
                 FROM media WHERE path IS NOT NULL AND platform <> 'local'
                   AND (root_id IS NULL OR root_id IN (SELECT value FROM json_each(?1)))",
            )?
            .query_map([serde_json::to_string(&around)?], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<Result<_, _>>()?;
        for (id, root, path) in full {
            if let (Some(root_id), path) = self.split(&path)?
                && root != Some(root_id)
            {
                tx.execute(
                    "UPDATE media SET root_id = ?2, path = ?3 WHERE id = ?1",
                    params![id, root_id, path],
                )?;
            }
        }
        tx.execute(
            "DELETE FROM roots WHERE path NOT IN (SELECT value FROM json_each(?1))
             AND id NOT IN (SELECT root_id FROM media WHERE root_id IS NOT NULL)
             AND id NOT IN (SELECT root_id FROM local_folders)",
            [serde_json::to_string(&before)?],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// A full path as it is to be stored: folder and path inside it.
    pub(super) fn split(&self, full: &str) -> Result<(Option<i64>, String)> {
        let file = Path::new(full);
        let current =
            self.homes.at(file).and_then(|root| Some((root.to_str()?, inside(root, file)?)));
        if let Some((root, path)) = current {
            self.conn.execute("INSERT OR IGNORE INTO roots (path) VALUES (?1)", [root])?;
            let id = self
                .conn
                .query_row("SELECT id FROM roots WHERE path = ?1", [root], |r| r.get(0))?;
            return Ok((Some(id), path));
        }
        // an earlier folder, the innermost one
        // one of the user's own folders only if files of the services were left in it: the
        // others are not sorted
        let mut st = self.conn.prepare_cached(
            "SELECT id, path FROM roots WHERE id NOT IN (SELECT root_id FROM local_folders)
             OR EXISTS (SELECT 1 FROM media WHERE root_id = roots.id AND platform <> 'local')",
        )?;
        let known = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<(i64, String)>, _>>()?;
        let found = known
            .into_iter()
            .filter_map(|(id, root)| {
                Some((root.len(), id, inside(Path::new(&root), Path::new(full))?))
            })
            .max_by_key(|(len, ..)| *len);
        Ok(match found {
            Some((_, id, path)) => (Some(id), path),
            None => (None, full.to_string()),
        })
    }

    /// The folders that have files, and whether they are in place. Asks the disk.
    pub fn roots(&self) -> Result<Vec<StorageFolder>> {
        let mut all = self.folders()?;
        for f in &mut all {
            f.present = folder_in_place(&f.path, &self.folder_files(&f.path)?);
        }
        Ok(all)
    }

    /// The folders that have files. The disk is not asked: all count as present.
    pub(super) fn folders(&self) -> Result<Vec<StorageFolder>> {
        let mut st = self.conn.prepare(
            "SELECT r.path, COUNT(*) FROM roots r JOIN media m ON m.root_id = r.id
             WHERE m.status = 'done' AND m.platform <> 'local' GROUP BY r.id ORDER BY r.id",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok(StorageFolder {
                    path: r.get(0)?,
                    files: r.get::<_, i64>(1)? as u64,
                    present: true,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// The files stored in a folder, as paths inside it.
    pub fn folder_files(&self, root: &str) -> Result<Vec<String>> {
        let mut st = self.conn.prepare(
            "SELECT m.path FROM media m JOIN roots r ON r.id = m.root_id
             WHERE r.path = ?1 AND m.status = 'done' ORDER BY m.id",
        )?;
        let paths = st.query_map([root], |r| r.get(0))?;
        Ok(paths.collect::<Result<_, _>>()?)
    }

    /// The folder `old` is at `new` now. Nothing is changed when its files are not there
    /// or `save`, which keeps the change elsewhere too, fails.
    pub fn move_root(
        &self,
        old: &str,
        new: &Path,
        save: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        // as paths, so that either slash and a trailing one name the same folder
        let known: Vec<(i64, String)> = self
            .conn
            .prepare("SELECT id, path FROM roots")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let Some((id, old)) = known.into_iter().find(|(_, p)| Path::new(p) == Path::new(old))
        else {
            bail!("{}", t!(storage.folder_unknown, path = old))
        };
        let new: PathBuf = new.components().collect();
        let Some(new) = new.to_str().filter(|_| new.is_absolute() && new.is_dir()) else {
            bail!("{}", t!(storage.folder_not_there, path = new.display()));
        };
        // from all over the folder: the oldest files alone may have been cleaned out
        let all = self.folder_files(&old)?;
        let sample: Vec<&String> = all.iter().step_by(all.len().div_ceil(SAMPLE).max(1)).collect();
        let found = sample.iter().filter(|p| Path::new(&join(new, p)).is_file()).count();
        // some may have been deleted by hand, but not most
        if found * 2 < sample.len() {
            bail!("{}", t!(storage.folder_wrong, path = new, found = found, count = sample.len()));
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("INSERT OR IGNORE INTO roots (path) VALUES (?1)", [new])?;
        let to: i64 = tx.query_row("SELECT id FROM roots WHERE path = ?1", [new], |r| r.get(0))?;
        if to == id {
            return save();
        }
        // what a sync has put in the old place since the move is still there
        if Path::new(&old).is_dir() {
            let all: Vec<(i64, String)> = tx
                .prepare("SELECT id, path FROM media WHERE root_id = ?1 AND platform <> 'local' AND path IS NOT NULL")?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            for (media, path) in all {
                if Path::new(&join(new, &path)).is_file()
                    || !Path::new(&join(&old, &path)).is_file()
                {
                    tx.execute("UPDATE media SET root_id = ?2 WHERE id = ?1", [media, to])?;
                }
            }
        } else {
            tx.execute(
                "UPDATE media SET root_id = ?2 WHERE root_id = ?1 AND platform <> 'local'",
                [id, to],
            )?;
        }
        Self::drop_root(&tx, id)?;
        save()?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MediaKind, MediaRef, Platform, Post, Source};

    fn shared(path: &Path) -> Homes {
        Homes { shared: path.to_path_buf(), ..Default::default() }
    }

    fn files(db: &Db) -> Vec<String> {
        let mut st = db
            .conn
            .prepare(
                "SELECT full_path((SELECT path FROM roots WHERE id = root_id), path)
                 FROM media WHERE path IS NOT NULL ORDER BY id",
            )
            .unwrap();
        st.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    }

    /// Posts of one picture each, waiting to be downloaded.
    fn queue(db: &mut Db, count: usize) -> Vec<i64> {
        for i in 0..count {
            let post = Post {
                platform: Platform::X,
                id: i.to_string(),
                author: "a".into(),
                title: "t".into(),
                permalink: format!("https://example.com/{i}"),
                created_at: None,
                community: None,
                nsfw: false,
                media: vec![MediaRef { url: format!("u{i}"), kind: MediaKind::Image }],
            };
            db.upsert_post(&post, Source::X_LIKES, 0, false).unwrap();
        }
        db.pending_media(count).unwrap().iter().map(|m| m.id).collect()
    }

    #[::std::prelude::v1::test]
    fn a_sync_goes_on_filling_the_folder_it_started_with() {
        let dir = std::env::temp_dir().join(format!("likes-roots-sync-{}", std::process::id()));
        let (old, new) = (dir.join("old"), dir.join("new"));
        let mut db = Db::open_in_memory().unwrap();
        let ids = queue(&mut db, 2);
        db.set_homes(&shared(&old)).unwrap();
        // nothing was stored there yet
        db.set_homes(&shared(&new)).unwrap();
        let file = |root: &Path, name: &str| root.join(name).to_string_lossy().into_owned();
        db.mark_done(ids[0], "h0", &file(&old, "a.png"), 1, None, None).unwrap();
        db.mark_done(ids[1], "h1", &file(&new, "b.png"), 1, None, None).unwrap();
        let paths: Vec<_> = db.folders().unwrap().into_iter().map(|f| f.path).collect();
        assert_eq!(paths, [&old, &new].map(|p| p.to_string_lossy().into_owned()));
        assert_eq!(files(&db), [file(&old, "a.png"), file(&new, "b.png")]);
    }

    #[::std::prelude::v1::test]
    fn a_library_without_its_oldest_files_is_in_place() {
        let dir = std::env::temp_dir().join(format!("likes-roots-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = Db::open_in_memory().unwrap();
        db.set_homes(&shared(&dir)).unwrap();
        for (i, id) in queue(&mut db, 300).into_iter().enumerate() {
            let path = dir.join(format!("{i}.png"));
            // the first 120 were deleted by hand
            if i >= 120 {
                std::fs::write(&path, "x").unwrap();
            }
            db.mark_done(id, &format!("h{i}"), &path.to_string_lossy(), 1, None, None).unwrap();
        }
        assert!(db.roots().unwrap()[0].present);
        db.move_root(&dir.to_string_lossy(), &dir, || Ok(())).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[::std::prelude::v1::test]
    fn a_moved_library_is_found_again() {
        let dir = std::env::temp_dir().join(format!("likes-roots-test-{}", std::process::id()));
        let (old, new) = (dir.join("old"), dir.join("new"));
        std::fs::create_dir_all(old.join("art")).unwrap();
        let file =
            |root: &Path, name: &str| root.join("art").join(name).to_string_lossy().into_owned();
        let outside = dir.join("elsewhere.png").to_string_lossy().into_owned();

        let mut db = Db::open_in_memory().unwrap();
        let post = Post {
            platform: Platform::X,
            id: "1".into(),
            author: "a".into(),
            title: "t".into(),
            permalink: "https://example.com/1".into(),
            created_at: None,
            community: None,
            nsfw: false,
            media: ["u0", "u1", "u2", "u3"]
                .map(|u| MediaRef { url: u.into(), kind: MediaKind::Image })
                .to_vec(),
        };
        db.upsert_post(&post, Source::X_LIKES, 0, false).unwrap();
        let ids: Vec<i64> = db.pending_media(10).unwrap().iter().map(|m| m.id).collect();

        // as the earlier versions stored them: full paths, with no folder known
        db.mark_done(ids[0], "h0", &file(&old, "a.png"), 1, None, None).unwrap();
        db.mark_done(ids[1], "h1", &outside, 1, None, None).unwrap();
        db.set_homes(&shared(&old)).unwrap();
        db.mark_done(ids[2], "h2", &file(&old, "c.png"), 1, None, None).unwrap();
        let kept: String = db
            .conn
            .query_row("SELECT path FROM media WHERE id = ?1", [ids[0]], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "art/a.png");
        assert_eq!(files(&db), [file(&old, "a.png"), outside.clone(), file(&old, "c.png")]);
        assert_eq!(db.find_by_hash("h2", Platform::X).unwrap().unwrap().1, file(&old, "c.png"));
        let root = old.to_string_lossy().into_owned();
        std::fs::write(file(&old, "a.png"), "a").unwrap();
        std::fs::write(file(&old, "c.png"), "c").unwrap();
        let folder =
            |path: &str, files, present| StorageFolder { path: path.into(), files, present };
        assert_eq!(db.roots().unwrap(), [folder(&root, 2, true)]);
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        assert!(
            db.move_root(&root, &dir.join("empty"), || Ok(())).is_err(),
            "the files are not there"
        );
        std::fs::rename(&old, &new).unwrap();
        assert_eq!(db.roots().unwrap(), [folder(&root, 2, false)]);
        // a sync before the move is noticed makes the folder anew
        std::fs::create_dir_all(old.join("art")).unwrap();
        std::fs::write(file(&old, "d.png"), "d").unwrap();
        db.mark_done(ids[3], "h3", &file(&old, "d.png"), 1, None, None).unwrap();
        let before = files(&db);
        assert!(db.move_root(&root, &new, || bail!("settings not saved")).is_err());
        assert_eq!(files(&db), before, "both change or neither");
        db.move_root(&format!("{root}/"), &new, || Ok(())).unwrap();
        let moved = [file(&new, "a.png"), outside, file(&new, "c.png"), file(&old, "d.png")];
        assert_eq!(files(&db), moved);
        let new_root = new.to_string_lossy();
        assert_eq!(db.roots().unwrap(), [folder(&root, 1, true), folder(&new_root, 2, true)]);
        assert_eq!(db.media_by_id(ids[0]).unwrap().unwrap().path, Some(file(&new, "a.png")));
        std::fs::remove_dir_all(&dir).ok();
    }
}
