//! Passes over stored files: analysis of files that missed it, full re-analysis,
//! moving files after folder settings change, and rewriting tags in files.

use likes_core::t;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result};
use futures::StreamExt;
use likes_classifier::Picture;
use likes_core::config::Settings;
use likes_core::db::{AnalysisTarget, Targets};
use likes_core::model::{AiLevel, FolderKind, Platform};
use likes_ipc::LogLevel;

use crate::app::App;
use crate::cancel::Cancel;
use crate::sync::{ensure_classifier_ready, unique_path};

/// Folders of the CLIP version, removed once empty.
const LEGACY_DIRS: &[&str] =
    &["photo", "art", "anime", "meme", "screenshot", "nature", "animals", "unsorted"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// Analyze files never analyzed (after a sync, at startup), and with PixAI those that
    /// only WD Tagger has seen.
    Missing,
    /// Analyze every file again.
    All,
    /// Move files to the current folders and rewrite tags in files; no analysis.
    Place,
}

/// Where a new file of the service goes.
pub fn folder_dir(settings: &Settings, p: Platform, folder: FolderKind) -> PathBuf {
    folder_in(settings, settings.homes().of(p), folder)
}

fn folder_in(settings: &Settings, home: &Path, folder: FolderKind) -> PathBuf {
    if settings.classifier.enabled && settings.ai() != AiLevel::None {
        home.join(settings.classifier.folders.get(folder))
    } else {
        home.to_path_buf()
    }
}

/// Runs a pass in the background. A pass asked for while another runs waits for it;
/// a second analysis of every file is not queued.
pub fn spawn(app: &Arc<App>, pass: Pass) {
    if pass == Pass::All && app.resort_all.swap(true, Ordering::SeqCst) {
        return;
    }
    if pass == Pass::Place {
        app.placing.fetch_add(1, Ordering::SeqCst);
    }
    let app = app.clone();
    tokio::spawn(async move {
        while app.resort_running.swap(true, Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        // the passes that apply changed settings must reach every file
        let cancel = if matches!(pass, Pass::Missing | Pass::All) {
            app.begin_sorting()
        } else {
            Cancel::default()
        };
        let r = run(&app, pass, &cancel).await;
        app.end_sorting();
        if pass == Pass::All {
            app.resort_all.store(false, Ordering::SeqCst);
        }
        if pass == Pass::Place {
            app.placing.fetch_sub(1, Ordering::SeqCst);
        }
        app.resort_running.store(false, Ordering::SeqCst);
        if let Err(e) = r {
            app.log(LogLevel::Error, t!(log.sorting_failed, e = format_args!("{e:#}")));
        }
    });
}

async fn run(app: &Arc<App>, pass: Pass, cancel: &Cancel) -> Result<()> {
    let settings = app.settings();
    let ai = settings.ai();
    // without AI features stored files stay as they are
    if ai == AiLevel::None {
        return Ok(());
    }
    let which = match (pass, ai) {
        (Pass::Missing, AiLevel::Full) if crate::sync::wants_pixai(&settings) => Targets::NotPixai,
        (Pass::Missing, AiLevel::Full) => Targets::Untagged,
        (Pass::Missing, _) => Targets::New,
        _ => Targets::All,
    };
    let mut targets = app.db.lock().unwrap().analysis_targets(which)?;
    if pass == Pass::Place {
        // the user's own files stay where they are and as they are
        targets.retain(|t| t.platform != Platform::LOCAL);
    }
    if which == Targets::NotPixai {
        // files that are gone would load the models after every sync
        targets = tokio::task::spawn_blocking(move || {
            targets.retain(|t| !t.tagged || Path::new(&t.path).is_file());
            targets
        })
        .await?;
    }
    if targets.is_empty() {
        return Ok(());
    }
    // the models are loaded only when there is something to analyze
    if matches!(pass, Pass::Missing | Pass::All) {
        ensure_classifier_ready(app, &settings).await;
        let pixai = app.classifier.lock().unwrap().as_ref().map(|c| c.uses_pixai());
        let Some(pixai) = pixai else { return Ok(()) };
        if which == Targets::NotPixai && !pixai {
            // it did not start: WD has nothing to add to its own tags
            targets.retain(|t| !t.tagged);
            if targets.is_empty() {
                return Ok(());
            }
        }
    }
    let total = targets.len() as u64;
    if pass != Pass::Place || total > 50 {
        app.log(
            LogLevel::Info,
            match pass {
                Pass::Missing if targets.iter().any(|t| t.tagged) => {
                    t!(log.sorting_pixai, total = total)
                }
                Pass::Missing => t!(log.sorting_new, total = total),
                Pass::All => t!(log.sorting_all, total = total),
                Pass::Place => t!(log.sorting_place, total = total),
            },
        );
    }
    app.update_status(|s| {
        s.sorting_done = 0;
        s.sorting_total = total;
    });
    let roots: BTreeSet<PathBuf> =
        targets.iter().filter_map(|t| t.root.as_ref()).map(PathBuf::from).collect();
    let mut left_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let (mut done, mut moved, mut failed) = (0u64, 0u64, 0u64);
    // the next files are prepared while the models work on this one
    let mut files = futures::stream::iter(targets)
        .map(|t| {
            let ready = tokio::spawn(prepare(app.clone(), pass, t.clone()));
            async move { (t, ready.await.ok().flatten()) }
        })
        .buffered(crate::sync::prepared_at_once());
    while let Some((t, ready)) = files.next().await {
        if cancel.is_cancelled() {
            break;
        }
        // the settings may change during a long pass
        let settings = app.settings();
        if settings.ai() == AiLevel::None {
            break;
        }
        if which == Targets::NotPixai && t.tagged && !app.status().classifier_pixai {
            // PixAI stopped: the tags of WD are there already
            done += 1;
            continue;
        }
        match one(app, &settings, pass, &t, ready).await {
            Ok(Some(old_dir)) => {
                moved += 1;
                left_dirs.insert(old_dir);
            }
            Ok(None) => {}
            Err(e) => {
                failed += 1;
                tracing::warn!("file {}: {e:#}", t.id);
            }
        }
        done += 1;
        app.update_status(|s| s.sorting_done = done);
    }
    let settings = app.settings();
    for name in LEGACY_DIRS {
        left_dirs.insert(settings.storage_root.join(name));
    }
    for dir in left_dirs {
        let homes = settings.homes();
        let homes: Vec<&Path> =
            homes.all().into_iter().chain(roots.iter().map(PathBuf::as_path)).collect();
        if !homes.contains(&dir.as_path()) && homes.iter().any(|home| dir.starts_with(home)) {
            let _ = std::fs::remove_dir(&dir); // only succeeds when empty
        }
    }
    app.update_status(|s| {
        s.sorting_done = 0;
        s.sorting_total = 0;
    });
    let mut msg = if cancel.is_cancelled() && done < total {
        t!(log.sorting_cancelled, done = done, total = total, moved = moved)
    } else {
        t!(log.sorted, total = total, moved = moved)
    };
    if failed > 0 {
        msg += &t!(log.sorted_failed, failed = failed);
    }
    app.log(LogLevel::Info, msg);
    app.emit(likes_ipc::Event::SettingsChanged); // UI refreshes lists and stats
    Ok(())
}

/// Compares the files stored before copies were joined, once. In the background, a few at a time.
pub async fn find_copies(app: Arc<App>) {
    let files = match app.db.lock().unwrap().without_fingerprint() {
        Ok(f) => f,
        Err(e) => return tracing::error!("files to compare: {e:#}"),
    };
    let parallel = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 6);
    let mut results = futures::stream::iter(files)
        .map(|(id, path)| async move {
            // a file that is missing now is tried again on the next start
            let bytes = tokio::fs::read(&path).await.ok()?;
            let f = tokio::task::spawn_blocking(move || likes_core::fingerprint::of_bytes(&bytes))
                .await
                .ok()?;
            Some((id, f))
        })
        .buffer_unordered(parallel);
    let (mut done, mut joined) = (0u64, 0u64);
    while let Some(r) = results.next().await {
        let Some((id, f)) = r else { continue };
        if let Err(e) = &f {
            tracing::warn!("fingerprint of file {id}: {e:#}");
        }
        done += 1;
        match app.db.lock().unwrap().set_fingerprint(id, f.as_ref().ok()) {
            Ok(j) => joined += j as u64,
            Err(e) => tracing::warn!("fingerprint of file {id}: {e:#}"),
        }
    }
    if done > 0 {
        app.log(LogLevel::Info, t!(log.copies_done, done = done, joined = joined));
        app.emit(likes_ipc::Event::SettingsChanged); // UI refreshes lists and stats
    }
}

/// Remembers the tags, or that only the folder is known.
pub(crate) fn store_analysis(
    db: &likes_core::db::Db,
    id: i64,
    a: &likes_classifier::Analysis,
) -> Result<()> {
    match &a.rating {
        Some(rating) => {
            db.set_analysis(id, &a.tags, Some(rating))?;
            db.set_look(id, &a.features)
        }
        None => db.set_sorted(id),
    }
}

/// What a pass does with a file. The basic features know less than what was found before:
/// it stays.
fn pass_for(pass: Pass, t: &AnalysisTarget, ai: AiLevel) -> Pass {
    if pass == Pass::All && t.tagged && ai == AiLevel::Basic { Pass::Place } else { pass }
}

/// The file made ready for the models; None when they are not needed or it can't be read.
async fn prepare(app: Arc<App>, pass: Pass, t: AnalysisTarget) -> Option<Result<Picture>> {
    let settings = app.settings();
    let ai = settings.ai();
    if ai == AiLevel::None || !matches!(pass_for(pass, &t, ai), Pass::Missing | Pass::All) {
        return None;
    }
    let bytes = tokio::fs::read(&t.path).await.ok()?;
    crate::sync::picture(bytes.into(), &settings).await.ok()
}

/// Returns the folder the file was moved out of.
async fn one(
    app: &Arc<App>,
    settings: &Settings,
    pass: Pass,
    t: &AnalysisTarget,
    ready: Option<Result<Picture>>,
) -> Result<Option<PathBuf>> {
    let path = PathBuf::from(&t.path);
    let bytes = tokio::fs::read(&path).await.with_context(|| format!("read {}", path.display()))?;
    let mut folder = t.category.as_deref().and_then(FolderKind::parse);
    let mut tagged = t.tagged;
    let pass = pass_for(pass, t, settings.ai());
    match pass {
        Pass::Missing | Pass::All => {
            let picture = match ready {
                Some(p) => p,
                None => crate::sync::picture(bytes.clone().into(), settings).await?,
            };
            let picture = match picture {
                Ok(p) => p,
                Err(e) => {
                    // don't retry an undecodable file after every sync
                    if pass == Pass::Missing && !t.tagged {
                        app.db.lock().unwrap().set_analysis(t.id, &[], None)?;
                    }
                    return Err(e);
                }
            };
            // when the models fail, the file keeps what is known of it until the next pass
            let a = crate::sync::analyze(app, picture).await?.context("model unloaded")??;
            if pass == Pass::Missing && t.tagged && !a.pixai {
                // PixAI stopped meanwhile: the tags are from WD already
                return Ok(None);
            }
            store_analysis(&app.db.lock().unwrap(), t.id, &a)?;
            tagged = a.tagged();
            folder = Some(a.folder);
        }
        Pass::Place => {}
    }
    let folder = folder.unwrap_or(FolderKind::Other);
    if t.platform == Platform::LOCAL {
        // only read: neither written to nor moved
        app.db.lock().unwrap().set_category(t.id, folder.key())?;
        return Ok(None);
    }

    // tags into the file: keep the file's modification time
    if settings.classifier.write_tags && tagged {
        let kw = keywords(app.db.lock().unwrap().media_tags(t.id)?);
        if let Some(out) = likes_core::xmp::embed(&bytes, &kw)
            && out != bytes
        {
            replace_keep_mtime(&path, &out)?;
            app.db.lock().unwrap().update_size(t.id, out.len() as u64)?;
        }
    }

    // sorted within the folder it is in: only the user moves files to another one
    let Some(root) = &t.root else {
        if t.category.as_deref() != Some(folder.key()) {
            app.db.lock().unwrap().update_file(t.id, &t.path, folder.key())?;
        }
        return Ok(None);
    };
    let dir = folder_in(settings, Path::new(root), folder);
    let old_dir = path.parent().map(Path::to_path_buf);
    if old_dir.as_deref() == Some(dir.as_path()) {
        if t.category.as_deref() != Some(folder.key()) {
            app.db.lock().unwrap().update_file(t.id, &t.path, folder.key())?;
        }
        return Ok(None);
    }
    std::fs::create_dir_all(&dir)?;
    let dest = unique_path(dir.join(path.file_name().context("no file name")?));
    std::fs::rename(&path, &dest).with_context(|| format!("move to {}", dest.display()))?;
    app.db.lock().unwrap().update_file(t.id, &dest.to_string_lossy(), folder.key())?;
    Ok(old_dir)
}

/// The same keywords as for a new download (see likes_classifier::keywords):
/// characters, fandoms, then at most 40 content tags.
fn keywords(tags: Vec<likes_core::model::MediaTag>) -> Vec<String> {
    use likes_core::model::TagKind;
    let mut out: Vec<String> = Vec::new();
    let mut general = 0;
    for t in tags {
        if t.kind == TagKind::General {
            if general >= 40 {
                continue;
            }
            general += 1;
        }
        if !out.contains(&t.name) {
            out.push(t.name);
        }
    }
    out
}

/// Writes through a temporary file and a rename, then restores the old modification time.
fn replace_keep_mtime(path: &Path, data: &[u8]) -> Result<()> {
    let mtime = std::fs::metadata(path)?.modified()?;
    let tmp = path.with_extension("tags.part");
    let r = std::fs::write(&tmp, data).and_then(|_| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r?;
    std::fs::File::options().write(true).open(path)?.set_modified(mtime)?;
    Ok(())
}
