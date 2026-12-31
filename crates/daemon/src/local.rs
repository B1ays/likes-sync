//! The user's own folders: their pictures are in the library and stay where they are.
//! Nothing here writes to such a folder.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail};
use futures::StreamExt;
use likes_core::db::{FoundFile, KnownFile};
use likes_core::model::*;
use likes_core::{Settings, t};
use likes_ipc::LogLevel;

use crate::app::App;
use crate::cancel::Cancel;
use crate::sync::{MAX_FILE, sniff_ext};

/// What a picture's file ends with.
const ENDINGS: [&str; 8] = ["jpg", "jpeg", "jpe", "jfif", "png", "gif", "webp", "bmp"];

/// What a walk through a folder has found.
#[derive(Default)]
struct Walk {
    files: Vec<FoundFile>,
    /// Kept in a cloud: reading them would download them. They are not added, and those
    /// added before stay.
    away: HashSet<String>,
    /// Folders that could not be read, inside the walked one: nothing is known of them.
    unread: Vec<String>,
}

/// Folders and files the walk goes past, as paths inside the walked folder with `/`.
#[derive(Default)]
struct Pass {
    /// The program's own folders.
    dirs: HashSet<String>,
    /// Files of the services.
    files: HashSet<String>,
    skipped: Vec<String>,
}

#[cfg(windows)]
fn in_cloud(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    meta.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

#[cfg(not(windows))]
fn in_cloud(_: &std::fs::Metadata) -> bool {
    false
}

/// Hidden folders and those the system and storages keep for themselves.
fn hidden(name: &str) -> bool {
    name.starts_with(['.', '$', '@']) || name == "System Volume Information"
}

/// Lists the pictures of a folder. An error only when the folder itself cannot be read.
fn walk(root: &Path, pass: &Pass) -> Result<Walk> {
    let mut out = Walk::default();
    let mut dirs = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, inside)) = dirs.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if inside.is_empty() => {
                return Err(e).with_context(|| dir.display().to_string());
            }
            Err(e) => {
                tracing::warn!("folder {}: {e}", dir.display());
                out.unread.push(inside);
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                out.unread.push(inside.clone());
                break;
            };
            // a name that is not text cannot be kept in the database
            let Ok(name) = entry.file_name().into_string() else { continue };
            // links are not followed: they may lead round in a circle
            let Ok(kind) = entry.file_type() else { continue };
            if hidden(&name) {
                continue;
            }
            let path = if inside.is_empty() { name } else { format!("{inside}/{name}") };
            let full = entry.path();
            if kind.is_dir() {
                if !pass.skipped.contains(&path) && !pass.dirs.contains(&path) {
                    dirs.push((full, path));
                }
                continue;
            }
            let ending = full.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
            if !kind.is_file()
                || !ending.is_some_and(|e| ENDINGS.contains(&e.as_str()))
                || left_out(&pass.skipped, &path)
                || pass.files.contains(&path)
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                out.unread.push(path);
                continue;
            };
            if in_cloud(&meta) {
                out.away.insert(path);
                continue;
            }
            let modified = meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok());
            let modified = modified.map_or(0, |d| d.as_millis() as i64);
            out.files.push(FoundFile { path, size: meta.len(), modified });
        }
    }
    out.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// What is not taken from a folder: what the program itself keeps in it.
async fn own_files(app: &App, root: &Path, skipped: Vec<String>) -> Result<Pass> {
    let mut dirs: Vec<PathBuf> =
        app.settings().homes().all().into_iter().map(Path::to_path_buf).collect();
    dirs.extend(likes_core::paths::data_dir());
    let root = root.to_path_buf();
    let stored = app.read_db(|db| db.stored_files()).await?;
    let work = move || {
        // the same folder may have been given under another name
        let root = real(&root);
        let dirs = dirs.iter().filter_map(|dir| inside(&root, &real(dir))).collect();
        let mut known: HashMap<&Path, PathBuf> = HashMap::new();
        let mut files = HashSet::new();
        for file in &stored {
            let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else { continue };
            let dir = known.entry(dir).or_insert_with(|| real(dir));
            if dir.starts_with(&root) {
                files.extend(inside(&root, &dir.join(name)));
            }
        }
        Pass { dirs, files, skipped }
    };
    Ok(tokio::task::spawn_blocking(work).await?)
}

/// The path inside a folder, with `/`.
fn inside(root: &Path, path: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> =
        path.strip_prefix(root).ok()?.iter().map(|part| part.to_str()).collect();
    parts.map(|p| p.join("/"))
}

/// The same place under one name, for comparing.
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A folder the user gave.
fn given(path: &str) -> Result<PathBuf> {
    // Explorer copies a path in quotes
    let path: PathBuf = Path::new(path.trim().trim_matches('"')).components().collect();
    if !path.is_absolute() || !path.is_dir() {
        bail!("{}", t!(storage.folder_not_there, path = path.display()));
    }
    Ok(path)
}

/// Whether the folder can be told from the program's and from the other added ones.
/// `but`: the one it takes the place of.
fn check(path: &Path, settings: &Settings, added: &[LocalFolder], but: Option<i64>) -> Result<()> {
    let at = real(path);
    if settings.homes().all().into_iter().any(|home| at.starts_with(real(home))) {
        bail!("{}", t!(local.of_program, path = path.display()));
    }
    for f in added.iter().filter(|f| Some(f.id) != but) {
        let other = real(Path::new(&f.path));
        if at.starts_with(&other) {
            bail!("{}", t!(local.added_already, path = f.path));
        }
        if other.starts_with(&at) {
            bail!("{}", t!(local.added_inside, path = f.path));
        }
    }
    Ok(())
}

/// A folder for downloaded files may not hold a local one: its files would be taken for
/// the program's.
pub(crate) fn check_home(home: &Path, added: &[LocalFolder]) -> Result<()> {
    let home = real(home);
    match added.iter().find(|f| real(Path::new(&f.path)).starts_with(&home)) {
        Some(f) => bail!("{}", t!(local.home_around, path = f.path)),
        None => Ok(()),
    }
}

/// The folders, with those that are not there marked.
pub(crate) async fn list(app: &Arc<App>) -> Result<Vec<LocalFolder>> {
    let mut all = app.read_db(|db| db.local_folders()).await?;
    let mut seen: Vec<StorageFolder> = all
        .iter()
        .map(|f| StorageFolder { path: f.path.clone(), files: f.files, present: true })
        .collect();
    crate::folders::look(app, &mut seen).await;
    for (f, seen) in all.iter_mut().zip(seen) {
        f.present = seen.present;
    }
    Ok(all)
}

pub(crate) async fn plan(app: &Arc<App>, path: String) -> Result<LocalPlan> {
    let (path, settings) = (given(&path)?, app.settings());
    let added = app.read_db(|db| db.local_folders()).await?;
    // one that is added already: its other subfolders can be chosen
    let same = added.iter().find(|f| Path::new(&f.path) == path).map(|f| f.id);
    let pass = own_files(app, &path, Vec::new()).await?;
    tokio::task::spawn_blocking(move || {
        check(&path, &settings, &added, same)?;
        let mut parts = BTreeMap::new();
        for f in walk(&path, &pass)?.files {
            let part = f.path.split_once('/').map_or(OWN_FILES, |(dir, _)| dir).to_string();
            let part: &mut (u64, u64) = parts.entry(part).or_default();
            *part = (part.0 + 1, part.1 + f.size);
        }
        let part = |(key, (files, bytes))| CountBytes { key, files, bytes };
        Ok(LocalPlan {
            path: path.to_string_lossy().into_owned(),
            parts: parts.into_iter().map(part).collect(),
        })
    })
    .await?
}

/// As they are kept: with `/` and without a slash at the ends.
fn tidy(skipped: Vec<String>) -> Vec<String> {
    let mut all: Vec<String> = skipped
        .iter()
        .map(|s| s.replace('\\', "/").trim_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .collect();
    all.sort();
    all.dedup();
    all
}

pub(crate) async fn add(app: &Arc<App>, path: String, skipped: Vec<String>) -> Result<()> {
    let (path, settings) = (given(&path)?, app.settings());
    let skipped = tidy(skipped);
    app.with_db(move |db| {
        check(&path, &settings, &db.local_folders()?, None)?;
        db.add_local_folder(&path, &skipped)
    })
    .await?;
    changed(app);
    Ok(())
}

pub(crate) async fn skip(app: &Arc<App>, id: i64, skipped: Vec<String>) -> Result<()> {
    let skipped = tidy(skipped);
    app.with_db(move |db| db.set_local_skipped(id, &skipped)).await?;
    changed(app);
    Ok(())
}

pub(crate) async fn relocate(app: &Arc<App>, id: i64, path: String) -> Result<()> {
    let (path, settings) = (given(&path)?, app.settings());
    app.with_db(move |db| {
        check(&path, &settings, &db.local_folders()?, Some(id))?;
        db.move_local_folder(id, &path)
    })
    .await?;
    changed(app);
    Ok(())
}

pub(crate) async fn remove(app: &Arc<App>, id: i64) -> Result<()> {
    app.with_db(move |db| db.remove_local_folder(id)).await?;
    app.emit(likes_ipc::Event::SettingsChanged);
    Ok(())
}

/// The files are looked through right away.
fn changed(app: &App) {
    app.request_platform_sync(Platform::LOCAL);
    app.emit(likes_ipc::Event::SettingsChanged);
}

/// A file to add, or to compare with those that are missing.
struct New {
    folder: i64,
    root: Arc<PathBuf>,
    file: FoundFile,
    /// What was at this place before it changed.
    known: Option<KnownFile>,
}

/// Compares the folders with the library: adds new files, finds the moved ones, forgets
/// the deleted ones. Returns the added files and the errors.
pub(crate) async fn check_all(app: &Arc<App>, cancel: &Cancel) -> Result<(u64, u64)> {
    let folders = app.with_db(|db| db.local_folders()).await?;
    let mut new: Vec<New> = Vec::new();
    // by content: the files that are not at their places
    let mut missing: HashMap<Option<String>, Vec<i64>> = HashMap::new();
    let mut checked = Vec::new();
    for folder in &folders {
        if cancel.is_cancelled() {
            return Ok((0, 0));
        }
        app.update_status(|s| {
            s.phase = SyncPhase::Fetching;
            s.current_source = Some(Source::LOCAL_FOLDERS);
            (s.progress_done, s.progress_total) = (0, 0);
        });
        let root = Arc::new(PathBuf::from(&folder.path));
        let pass = own_files(app, &root, folder.skipped.clone()).await?;
        let at = root.clone();
        let found = tokio::task::spawn_blocking(move || walk(&at, &pass)).await?;
        let id = folder.id;
        let mut known = app.with_db(move |db| db.local_files(id)).await?;
        let found = match found {
            // an empty place where a disk was connected looks like this, too
            Ok(w) if !w.files.is_empty() || !w.away.is_empty() || known.is_empty() => w,
            _ => {
                app.log(LogLevel::Warn, t!(local.log_away, path = folder.path));
                continue;
            }
        };
        for file in found.files {
            let known = known.remove(&file.path);
            if known.as_ref().is_none_or(|k| (k.size, k.modified) != (file.size, file.modified)) {
                new.push(New { folder: id, root: root.clone(), file, known });
            }
        }
        let unread = |path: &str| {
            found.unread.iter().any(|dir| {
                let rest = path.strip_prefix(dir.as_str());
                dir.is_empty() || rest.is_some_and(|r| r.is_empty() || r.starts_with('/'))
            })
        };
        known.retain(|path, _| !found.away.contains(path) && !unread(path));
        for k in known.into_values() {
            missing.entry(k.hash).or_default().push(k.id);
        }
        checked.push(id);
    }

    let missing = &Mutex::new(missing);
    let totals = new.iter().fold(HashMap::<i64, u64>::new(), |mut all, n| {
        *all.entry(n.folder).or_default() += 1;
        all
    });
    let total = new.len() as u64;
    let parallel = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 6);
    let mut work = std::pin::pin!(
        futures::stream::iter(new)
            .take_while(|_| std::future::ready(!cancel.is_cancelled()))
            .map(|n| async move {
                let (folder, path) = (n.folder, n.root.join(&n.file.path));
                (folder, path, one(app, n, missing).await)
            })
            .buffer_unordered(parallel)
    );
    let (mut added, mut errors, mut done) = (0, 0, 0);
    let mut done_in: HashMap<i64, u64> = HashMap::new();
    while let Some((folder, path, result)) = work.next().await {
        match result {
            Ok(new) => added += u64::from(new),
            Err(e) => {
                errors += 1;
                tracing::warn!("local file {}: {e:#}", path.display());
            }
        }
        done += 1;
        let here = done_in.entry(folder).or_default();
        *here += 1;
        let adding = AddingFiles { folder, done: *here, total: totals[&folder] };
        app.update_status(|s| {
            (s.progress_done, s.progress_total) = (done, total);
            s.adding = Some(adding);
        });
    }
    app.update_status(|s| s.adding = None);
    if !cancel.is_cancelled() {
        let gone: Vec<i64> = missing.lock().unwrap().drain().flat_map(|(_, ids)| ids).collect();
        app.with_db(move |db| {
            db.drop_local(&gone)?;
            checked.iter().try_for_each(|id| db.local_checked(*id))
        })
        .await?;
    }
    if added > 0 {
        app.log(LogLevel::Info, t!(local.log_added, n = added));
    }
    app.emit(likes_ipc::Event::SettingsChanged); // UI refreshes lists and stats
    Ok((added, errors))
}

/// Returns true when the file is new in the library.
async fn one(
    app: &Arc<App>,
    New { folder, root, file, known }: New,
    missing: &Mutex<HashMap<Option<String>, Vec<i64>>>,
) -> Result<bool> {
    let path = root.join(&file.path);
    let read = move || -> Result<_> {
        // far above any picture; what is larger would only fill the memory
        if file.size > MAX_FILE as u64 {
            return Ok((file, None));
        }
        let bytes = std::fs::read(&path)?;
        let picture = sniff_ext(&bytes).is_some();
        Ok((file, picture.then(|| (blake3::hash(&bytes).to_hex().to_string(), bytes))))
    };
    let (file, content) = tokio::task::spawn_blocking(read).await??;
    let hash = content.as_ref().map(|(hash, _)| hash.clone());
    let same = known.filter(|k| k.hash == hash).map(|k| k.id);
    let moved = same.or_else(|| {
        hash.as_ref()?;
        missing.lock().unwrap().get_mut(&hash)?.pop()
    });
    let category = (app.settings().ai() != AiLevel::None).then(|| FolderKind::Other.key());
    let id = {
        let hash = hash.clone();
        app.with_db(move |db| {
            // what was here before gives its place up
            let before = db.local_files_at(folder, &file.path)?;
            db.drop_local(&before.into_iter().filter(|id| Some(*id) != moved).collect::<Vec<_>>())?;
            if let Some(id) = moved {
                if !db.moved_local(id, folder, &file)? {
                    db.drop_local(&[id])?;
                }
                return Ok(None);
            }
            let twin = match &hash {
                Some(hash) => db.analyzed_twin(hash)?,
                None => None,
            };
            let Some(id) = db.add_local(folder, &file, hash.as_deref(), category)? else {
                return Ok(None);
            };
            if let Some(twin) = twin {
                db.describe_local(id, twin)?;
            }
            Ok(Some((id, twin.is_some())))
        })
        .await?
    };
    let (Some((id, described)), Some((_, bytes))) = (id, content) else { return Ok(false) };
    if !described {
        let print = move || likes_core::fingerprint::of_bytes(&bytes);
        let print = tokio::task::spawn_blocking(print).await?;
        if let Err(e) = &print {
            tracing::warn!("fingerprint of file {id}: {e:#}");
        }
        app.with_db(move |db| db.set_fingerprint(id, print.as_ref().ok())).await?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_takes_pictures_only() {
        let root = std::env::temp_dir().join(format!("likes-walk-{}", std::process::id()));
        for (path, data) in [
            ("b.PNG", "12"),
            ("note.txt", ""),
            ("Trips/a.jpg", "1"),
            ("Trips/2024/c.webp", ""),
            ("Drafts/d.jpg", ""),
            ("Own/e.jpg", ""),
            (".hidden/f.jpg", ""),
            ("Trips/x.jpg", ""),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
        let pass = Pass {
            dirs: ["Own".to_string()].into(),
            files: ["Trips/x.jpg".to_string()].into(),
            skipped: vec!["Drafts".into()],
        };
        let paths = |pass: &Pass| -> Vec<String> {
            walk(&root, pass).unwrap().files.into_iter().map(|f| f.path).collect()
        };
        assert_eq!(paths(&pass), ["Trips/2024/c.webp", "Trips/a.jpg", "b.PNG"]);
        let own = Pass { skipped: vec![OWN_FILES.into(), "Trips/2024".into()], ..pass };
        assert_eq!(paths(&own), ["Drafts/d.jpg", "Trips/a.jpg"]);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(walk(&root, &own).is_err());
    }

    #[test]
    fn subfolders_are_kept_one_way() {
        let given = ["Trips\\2024\\", "/a", "", "a"].map(String::from).to_vec();
        assert_eq!(tidy(given), ["Trips/2024", "a"]);
    }
}
