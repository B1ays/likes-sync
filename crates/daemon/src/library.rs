//! Passes over stored files: analysis of files that missed it, full re-analysis,
//! moving files after folder settings change, and rewriting tags in files.

use likes_core::t;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result};
use likes_classifier::PostText;
use likes_core::config::Settings;
use likes_core::db::{AnalysisTarget, Targets};
use likes_core::model::{AiLevel, FolderKind};
use likes_ipc::LogLevel;

use crate::app::App;
use crate::sync::{ensure_classifier_ready, unique_path};

/// Folders of the CLIP version, removed once empty.
const LEGACY_DIRS: &[&str] =
    &["photo", "art", "anime", "meme", "screenshot", "nature", "animals", "unsorted"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// Analyze files never analyzed (after a sync, at startup).
    Missing,
    /// Analyze every file again.
    All,
    /// Find characters in post texts again (custom character list changed).
    Text,
    /// Move files to the current folders and rewrite tags in files; no analysis.
    Place,
}

pub fn folder_dir(settings: &Settings, folder: FolderKind) -> PathBuf {
    if settings.classifier.enabled && settings.ai() != AiLevel::None {
        settings.storage_root.join(settings.classifier.folders.get(folder))
    } else {
        settings.storage_root.clone()
    }
}

/// Runs a pass in the background. A pass asked for while another runs waits for it.
pub fn spawn(app: &Arc<App>, pass: Pass) {
    let app = app.clone();
    tokio::spawn(async move {
        while app.resort_running.swap(true, Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        let r = run(&app, pass).await;
        if let Err(e) = r {
            let message = t!(log.sorting_failed, e = format_args!("{e:#}"));
            app.update_status(|s| {
                s.sorting_done = 0;
                s.sorting_total = 0;
                if pass == Pass::All {
                    s.sorting_result = Some(message.clone());
                }
            });
            app.log(LogLevel::Error, message);
        }
        app.resort_running.store(false, Ordering::SeqCst);
    });
}

async fn run(app: &Arc<App>, pass: Pass) -> Result<()> {
    let settings = app.settings();
    let ai = settings.ai();
    // without AI features stored files stay as they are; names are looked up by the tagger
    if pass == Pass::All {
        app.update_status(|s| s.sorting_result = None);
    }
    if ai == AiLevel::None || (pass == Pass::Text && ai != AiLevel::Full) {
        if pass == Pass::All {
            app.update_status(|s| s.sorting_result = Some(t!(overview.sorting_off).into()));
        }
        return Ok(());
    }
    let which = match (pass, ai) {
        (Pass::Missing, AiLevel::Full) => Targets::Untagged,
        (Pass::Missing, _) => Targets::New,
        _ => Targets::All,
    };
    let targets = app.db.lock().unwrap().analysis_targets(which)?;
    if targets.is_empty() {
        if pass == Pass::All {
            app.update_status(|s| s.sorting_result = Some(t!(log.sorted, total = 0, moved = 0)));
        }
        return Ok(());
    }
    let total = targets.len() as u64;
    app.update_status(|s| {
        s.sorting_done = 0;
        s.sorting_total = total;
    });
    // the models are loaded only when there is something to analyze
    if matches!(pass, Pass::Missing | Pass::All | Pass::Text) {
        ensure_classifier_ready(app, &settings).await;
        if app.classifier.lock().unwrap().is_none() {
            app.update_status(|s| {
                s.sorting_done = 0;
                s.sorting_total = 0;
                if pass == Pass::All {
                    s.sorting_result = Some(
                        s.classifier_message
                            .clone()
                            .unwrap_or_else(|| t!(sorting.models_unavailable).into()),
                    );
                }
            });
            return Ok(());
        }
    }
    if pass != Pass::Place || total > 50 {
        app.log(
            LogLevel::Info,
            match pass {
                Pass::Missing => t!(log.sorting_new, total = total),
                Pass::All => t!(log.sorting_all, total = total),
                Pass::Text => t!(log.sorting_text, total = total),
                Pass::Place => t!(log.sorting_place, total = total),
            },
        );
    }
    let mut left_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let (mut processed, mut moved, mut failed) = (0u64, 0u64, 0u64);
    for t in targets {
        // the settings may change during a long pass
        let settings = app.settings();
        if settings.ai() == AiLevel::None {
            break;
        }
        match one(app, &settings, pass, &t).await {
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
        processed += 1;
        app.update_status(|s| s.sorting_done += 1);
    }
    let settings = app.settings();
    for name in LEGACY_DIRS {
        left_dirs.insert(settings.storage_root.join(name));
    }
    for dir in left_dirs {
        if dir != settings.storage_root && dir.starts_with(&settings.storage_root) {
            let _ = std::fs::remove_dir(&dir); // only succeeds when empty
        }
    }
    let mut msg = t!(log.sorted, total = processed, moved = moved);
    if failed > 0 {
        msg += &t!(log.sorted_failed, failed = failed);
    }
    app.update_status(|s| {
        s.sorting_done = 0;
        s.sorting_total = 0;
        if pass == Pass::All {
            s.sorting_result = Some(msg.clone());
        }
    });
    app.log(LogLevel::Info, msg);
    app.emit(likes_ipc::Event::SettingsChanged); // UI refreshes lists and stats
    Ok(())
}

/// Compares the files stored before copies were joined, once. In the background, a few at a time.
pub async fn find_copies(app: Arc<App>) {
    use futures::StreamExt;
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
        Some(rating) => db.set_analysis(id, &a.tags, Some(rating)),
        None => db.set_sorted(id),
    }
}

/// Returns the folder the file was moved out of.
async fn one(
    app: &Arc<App>,
    settings: &Settings,
    pass: Pass,
    t: &AnalysisTarget,
) -> Result<Option<PathBuf>> {
    let path = PathBuf::from(&t.path);
    let bytes = tokio::fs::read(&path).await.with_context(|| format!("read {}", path.display()))?;
    let mut folder = t.category.as_deref().and_then(FolderKind::parse);
    let mut tagged = t.tagged;
    // the basic features know less than what was found before: it stays
    let pass = if pass == Pass::All && t.tagged && settings.ai() == AiLevel::Basic {
        Pass::Place
    } else {
        pass
    };
    match pass {
        Pass::Missing | Pass::All => {
            app.touch_classifier();
            let clf = app.classifier.clone();
            let (title, community) = (t.title.clone(), t.community.clone());
            let data = bytes.clone();
            let a = tokio::task::spawn_blocking(move || {
                clf.lock().unwrap().as_mut().map(|c| {
                    c.analyze(&data, &PostText { title: &title, community: community.as_deref() })
                })
            })
            .await?
            .context("model unloaded")?;
            let a = match a {
                Ok(a) => a,
                Err(e) => {
                    // don't retry an undecodable file after every sync
                    if pass == Pass::Missing {
                        app.db.lock().unwrap().set_analysis(t.id, &[], None)?;
                    }
                    return Err(e);
                }
            };
            store_analysis(&app.db.lock().unwrap(), t.id, &a)?;
            tagged = a.tagged();
            folder = Some(a.folder);
        }
        Pass::Text => {
            let fandoms: HashSet<String> =
                app.db.lock().unwrap().model_fandoms(t.id)?.into_iter().collect();
            let tags = match app.classifier.lock().unwrap().as_ref() {
                Some(c) => c.text_tags(
                    &PostText { title: &t.title, community: t.community.as_deref() },
                    &fandoms,
                ),
                None => return Ok(None),
            };
            app.db.lock().unwrap().replace_text_tags(t.id, &tags)?;
        }
        Pass::Place => {}
    }
    let folder = folder.unwrap_or(FolderKind::Other);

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

    let dir = folder_dir(settings, folder);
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
