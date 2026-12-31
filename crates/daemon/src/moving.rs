//! Bringing files to the folder of their service: a folder of its own, or the one of all
//! services. Every file is either where it was or where it is to be, whenever this stops.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result, bail};
use likes_core::config::Homes;
use likes_core::db::{Db, Member, Placed, Stored, settle};
use likes_core::model::{FolderKind, FolderPlan, MovingFiles, Platform};
use likes_core::{Settings, t};
use likes_ipc::LogLevel;

use crate::app::App;
use crate::cancel::Cancel;
use crate::library::folder_dir;
use crate::sync::unique_path;

/// Files that may fail in a row before the rest is left for another time.
const GIVE_UP: u32 = 20;

/// Whether the service's own folder is not there: its drive is not connected, or it was
/// moved. The folder of all services is made anew instead.
pub(crate) fn away(settings: &Settings, p: Platform) -> bool {
    settings.homes().own.get(&p).is_some_and(|home| !home.is_dir())
}

/// The settings with another folder for a service, or for all.
fn with_folder(app: &App, platform: Option<Platform>, path: Option<&str>) -> Result<Settings> {
    let mut settings = app.settings();
    let path = match path {
        // Explorer copies a path in quotes
        Some(path) => {
            let path: PathBuf = Path::new(path.trim().trim_matches('"')).components().collect();
            if !path.is_absolute() || !path.is_dir() {
                bail!("{}", t!(storage.folder_not_there, path = path.display()));
            }
            Some(path)
        }
        None => None,
    };
    match (platform, path) {
        (Some(p), path) => settings.platform_mut(p).folder = path,
        (None, Some(path)) => settings.storage_root = path,
        (None, None) => {}
    }
    let settings = settings.normalized();
    check(app, &settings, platform)?;
    Ok(settings)
}

/// Whether the folders of these settings can be told apart.
pub(crate) fn check(app: &App, new: &Settings, platform: Option<Platform>) -> Result<()> {
    let now = app.settings().homes();
    check_folders(&app.db.lock().unwrap(), &now, new, platform)
}

/// The same for a program that does not run. `now`: the folders in use.
pub fn check_folders(
    db: &Db,
    now: &Homes,
    new: &Settings,
    platform: Option<Platform>,
) -> Result<()> {
    let homes = new.homes();
    if homes == *now {
        return Ok(());
    }
    if let Some(p) = platform
        && let Some(home) = homes.own.get(&p)
        && let Some((other, _)) = homes.own.iter().find(|(q, at)| **q != p && *at == home)
    {
        bail!("{}", t!(storage.folder_taken, service = other.title()));
    }
    let added = db.local_folders()?;
    for home in homes.all() {
        crate::local::check_home(home, &added)?;
        // one of the folders that pictures are sorted into
        let inside_sorted = homes.all().into_iter().any(|h| {
            let first = home.strip_prefix(h).ok().and_then(|rest| rest.components().next());
            FolderKind::ALL.iter().any(|kind| {
                let name = new.classifier.folders.get(*kind);
                first.is_some_and(|part| part.as_os_str() == name)
            })
        });
        if inside_sorted || db.others_inside(home, &homes)? {
            bail!("{}", t!(storage.folder_of_others, path = home.display()));
        }
    }
    Ok(())
}

pub(crate) async fn plan(
    app: &Arc<App>,
    platform: Option<Platform>,
    path: Option<String>,
) -> Result<FolderPlan> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let homes = with_folder(&app, platform, path.as_deref())?.homes();
        let home = platform.map_or(homes.shared.as_path(), |p| homes.of(p));
        let (files, bytes, copies) = app.db.lock().unwrap().plan(&homes, platform)?;
        let path = home.to_string_lossy().into_owned();
        // the folder of all services is made when the first file comes
        let free = home.ancestors().find(|dir| dir.is_dir()).and_then(free_space);
        Ok(FolderPlan { files, bytes, copies, free, path })
    })
    .await?
}

/// The settings to save for another folder.
pub(crate) async fn choose(
    app: &Arc<App>,
    platform: Option<Platform>,
    path: Option<String>,
) -> Result<Settings> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let settings = with_folder(&app, platform, path.as_deref())?;
        if path.is_some() {
            let homes = settings.homes();
            can_write(platform.map_or(homes.shared.as_path(), |p| homes.of(p)))?;
        }
        Ok(settings)
    })
    .await?
}

fn can_write(dir: &Path) -> Result<()> {
    let probe = dir.join(format!(".likes-sync-{}", std::process::id()));
    std::fs::write(&probe, "")
        .map_err(|e| anyhow::anyhow!(t!(storage.folder_closed, path = dir.display(), e = e)))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::HSTRING;
    let mut free = 0;
    // SAFETY: the path and the number outlive the call
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(unix)]
fn free_space(dir: &Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(dir).ok()?;
    Some(disk.f_bavail * disk.f_frsize)
}

/// Starts moving; what is under way goes on, with these files after it.
pub fn spawn(app: &Arc<App>, platform: Option<Platform>) {
    let cancel = {
        let mut running = app.moving.lock().unwrap();
        if let Some((_, next)) = &mut *running {
            // all of them, when two different ones are asked for
            *next = Some(if *next == Some(platform) || next.is_none() { platform } else { None });
            return;
        }
        let cancel = Cancel::default();
        *running = Some((cancel.clone(), None));
        begin(app, platform);
        cancel
    };
    let app = app.clone();
    tokio::spawn(async move {
        let mut platform = platform;
        loop {
            let mut waited = false;
            while !cancel.is_cancelled() && !waited {
                // sorting moves files too
                waited = !app.resort_running.swap(true, Ordering::SeqCst);
                if !waited {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
            if waited {
                let result = run(&app, platform, &cancel).await;
                app.resort_running.store(false, Ordering::SeqCst);
                if let Err(e) = result {
                    app.log(LogLevel::Error, t!(log.moving_failed, e = format_args!("{e:#}")));
                }
            }
            let mut running = app.moving.lock().unwrap();
            match running.as_mut().and_then(|(_, next)| next.take()) {
                Some(next) if !cancel.is_cancelled() => {
                    platform = next;
                    begin(&app, platform);
                }
                _ => {
                    *running = None;
                    app.update_status(|s| s.moving = None);
                    break;
                }
            }
        }
        app.emit(likes_ipc::Event::SettingsChanged); // UI refreshes lists and stats
    });
}

fn begin(app: &App, platform: Option<Platform>) {
    let moving = MovingFiles { platform, done: 0, total: 0, cancelling: false };
    app.update_status(|s| s.moving = Some(moving));
}

pub fn cancel(app: &App) {
    if let Some((cancel, _)) = &*app.moving.lock().unwrap() {
        cancel.cancel();
        app.update_status(|s| {
            if let Some(m) = &mut s.moving {
                m.cancelling = true;
            }
        });
    }
}

async fn run(app: &Arc<App>, platform: Option<Platform>, cancel: &Cancel) -> Result<()> {
    let (mut moved, mut failed, mut in_a_row) = (0u64, 0u64, 0u32);
    let mut tried = std::collections::HashSet::new();
    let mut last_error = None;
    'all: loop {
        // a sync may have added more meanwhile
        let mut hashes = app.with_db(move |db| db.unplaced(platform)).await?;
        hashes.retain(|h| tried.insert(h.clone()));
        if hashes.is_empty() {
            break;
        }
        app.update_status(|s| {
            if let Some(m) = &mut s.moving {
                m.total = tried.len() as u64;
            }
        });
        for hash in hashes {
            if cancel.is_cancelled() {
                break 'all;
            }
            let worker = app.clone();
            match tokio::task::spawn_blocking(move || one(&worker, &hash, platform)).await? {
                Ok(()) => (moved, in_a_row) = (moved + 1, 0),
                Err(e) => {
                    tracing::warn!("a file not moved: {e:#}");
                    failed += 1;
                    // other files may be on another drive
                    in_a_row += u32::from(!e.is::<Away>());
                    last_error = Some(e);
                }
            }
            app.update_status(|s| {
                if let Some(m) = &mut s.moving {
                    m.done = moved + failed;
                }
            });
            if in_a_row == GIVE_UP {
                break 'all;
            }
        }
    }
    match last_error {
        None if cancel.is_cancelled() => {
            app.log(LogLevel::Info, t!(log.moving_stopped, done = moved, total = tried.len()));
        }
        None if moved > 0 => app.log(LogLevel::Info, t!(log.moving_done, done = moved)),
        None => {}
        Some(e) => {
            let e = format!("{e:#}");
            app.log(LogLevel::Error, t!(log.moving_partly, done = moved, failed = failed, e = e));
        }
    }
    Ok(())
}

/// Puts the files of one content where they belong.
fn one(app: &App, hash: &str, only: Option<Platform>) -> Result<()> {
    // a sync that adds a post of the same picture meanwhile makes it start anew
    for _ in 0..5 {
        let settings = app.settings();
        let homes = settings.homes();
        let before = app.db.lock().unwrap().members(hash)?;
        if before.is_empty() {
            // its service has gone with the plugin
            return Ok(());
        }
        let on_disk = |path: &String| Path::new(path).is_file();
        let away = |f: &Stored| f.root.as_ref().is_some_and(|root| !Path::new(root).is_dir());
        let plan = settle(&before, &homes, only, &|f| on_disk(&f.path) || away(f));
        // a file that cannot be removed now would be left for good
        let mut leaving = before.iter().filter_map(|m| m.file.as_ref());
        if leaving.any(|f| plan.gone.contains(&f.path) && away(f)) {
            return Err(Away.into());
        }
        // nor is one removed for the sake of a file that cannot be seen
        if plan.gone.iter().any(on_disk) && !plan.keep.iter().all(|(_, path)| on_disk(path)) {
            return Err(Away.into());
        }
        let mut copied = Vec::new();
        let result = plan.copy.iter().try_for_each(|id| {
            copied.push(put(app, &settings, &before, *id, &plan.gone)?);
            anyhow::Ok(())
        });
        let done =
            result.and_then(|()| app.db.lock().unwrap().settled(hash, &before, &plan, &copied));
        if matches!(done, Ok(true)) {
            for path in &plan.gone {
                remove(Path::new(path), &homes);
            }
            return Ok(());
        }
        // nothing was recorded: the files are where they were
        for c in &copied {
            let _ = std::fs::remove_file(&c.path);
        }
        done?;
    }
    bail!("the file keeps changing")
}

/// The file is on a drive that is not connected.
#[derive(Debug)]
struct Away;

impl std::fmt::Display for Away {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(t!(storage.file_away))
    }
}

impl std::error::Error for Away {}

/// Stores a file for a member in the folder of its service.
fn put(app: &App, settings: &Settings, all: &[Member], id: i64, gone: &[String]) -> Result<Placed> {
    let m = all.iter().find(|m| m.id == id).context("no such file")?;
    if away(settings, m.platform) {
        let home = settings.homes().of(m.platform).to_path_buf();
        bail!("{}", t!(storage.folder_not_there, path = home.display()));
    }
    // its own file first
    let own = m.file.iter();
    let others = all.iter().filter(|o| o.id != id).filter_map(|o| o.file.as_ref());
    let from = own.chain(others).find(|f| Path::new(&f.path).is_file());
    let there = from.is_some();
    let known = m.file.iter().chain(all.iter().filter_map(|o| o.file.as_ref()));
    // deleted by hand: only the record moves, unless it is the whole drive that is gone
    let from = from.or_else(|| {
        known.into_iter().find(|f| f.root.as_deref().is_some_and(|root| Path::new(root).is_dir()))
    });
    let from = from.ok_or(Away)?;
    let source = all.iter().find(|o| o.file.as_ref() == Some(from)).context("no such file")?;
    let (category, size, name) = {
        let db = app.db.lock().unwrap();
        let stored = db.media_by_id(source.id)?.context("no such file")?;
        let (category, size) = (stored.category, stored.size.unwrap_or(0));
        let record = db.media_by_id(id)?.context("no such file")?;
        let name = if source.id == id { None } else { Some((record, db.index_of(id)?)) };
        (category, size, name)
    };
    let from = Path::new(&from.path);
    let name = match name {
        None => from.file_name().context("no file name")?.to_owned(),
        Some((r, index)) => {
            let ext = from.extension().unwrap_or_default().to_string_lossy();
            crate::sync::file_name(r.platform, &r.author, &r.post_id, index, &ext).into()
        }
    };
    let dir = match category.as_deref().and_then(FolderKind::parse) {
        Some(kind) => folder_dir(settings, m.platform, kind),
        None => settings.homes().of(m.platform).to_path_buf(),
    };
    let to = unique_path(dir.join(name));
    if !there {
        return Ok(Placed { id, path: to.to_string_lossy().into_owned(), size });
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let size = if gone.iter().any(|g| Path::new(g) == from) && std::fs::hard_link(from, &to).is_ok()
    {
        // on the same drive: a second name until the first one is removed
        std::fs::metadata(&to)?.len()
    } else {
        copy(from, &to)?
    };
    Ok(Placed { id, path: to.to_string_lossy().into_owned(), size })
}

/// Copies a file and makes sure that the copy is the same.
fn copy(from: &Path, to: &Path) -> Result<u64> {
    let part = to.with_extension("part");
    let write = || -> Result<u64> {
        let bytes = std::fs::read(from).with_context(|| format!("read {}", from.display()))?;
        std::fs::write(&part, &bytes)?;
        let file = std::fs::File::options().write(true).open(&part)?;
        if let Ok(time) = std::fs::metadata(from).and_then(|m| m.modified()) {
            let _ = file.set_modified(time);
        }
        file.sync_all()?;
        drop(file);
        anyhow::ensure!(std::fs::read(&part)? == bytes, "the copy differs from the file");
        std::fs::rename(&part, to)?;
        Ok(bytes.len() as u64)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

/// Removes a file nobody needs, and the folder it leaves empty.
fn remove(path: &Path, homes: &Homes) {
    if let Err(e) = std::fs::remove_file(path) {
        return tracing::warn!("remove {}: {e}", path.display());
    }
    if let Some(dir) = path.parent().filter(|dir| !homes.all().contains(dir)) {
        let _ = std::fs::remove_dir(dir); // only succeeds when empty
    }
}
