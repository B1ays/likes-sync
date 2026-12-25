//! Passes over stored files: analysis of files that missed it, full re-analysis,
//! moving files after folder settings change, and rewriting tags in files.

use likes_core::t;
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result};
use likes_classifier::PostText;
use likes_core::config::Settings;
use likes_core::db::{AnalysisTarget, Targets};
use likes_core::model::{AiLevel, FolderKind};
use likes_ipc::LogLevel;

use crate::app::{App, SyncCancel};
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

impl Pass {
    fn cancellable(self) -> bool {
        matches!(self, Self::All | Self::Missing)
    }
}

#[derive(Clone)]
struct SortRun {
    pass: Pass,
    cancel: SyncCancel,
}

#[derive(Default)]
pub(crate) struct SortControl {
    active: Option<SortRun>,
    pending: VecDeque<Pass>,
}

impl SortControl {
    fn begin(&mut self, pass: Pass) -> SortRun {
        let run = SortRun { pass, cancel: SyncCancel::default() };
        self.active = Some(run.clone());
        run
    }

    fn cancel_active(&mut self) -> bool {
        let Some(run) = &self.active else { return false };
        if !run.pass.cancellable() {
            return false;
        }
        run.cancel.cancel();
        // Do not immediately restart the very same kind of analysis already queued.
        self.pending.retain(|p| *p != run.pass);
        true
    }
}

fn publish_start(app: &App, pass: Pass) {
    app.update_status(|s| {
        s.sorting_active = true;
        s.sorting_cancellable = pass.cancellable();
        s.sorting_cancelling = false;
        s.sorting_total = 0;
        s.sorting_done = 0;
        s.sorting_result = None;
    });
}

/// One worker owns the queue. An explicit re-sort is never queued behind another pass.
/// Automatic passes that apply new settings still run in order.
pub fn spawn(app: &Arc<App>, pass: Pass) -> bool {
    let run = {
        let mut control = app.sorting_control.lock().unwrap();
        if control.active.is_some() {
            if pass == Pass::All {
                return false;
            }
            if control.active.as_ref().is_some_and(|run| run.pass == pass && run.cancel.cancelled())
            {
                return true;
            }
            if !control.pending.contains(&pass) {
                control.pending.push_back(pass);
            }
            return true;
        }
        let run = control.begin(pass);
        app.resort_running.store(true, Ordering::SeqCst);
        publish_start(app, pass);
        run
    };
    let app = app.clone();
    tokio::spawn(async move {
        let mut next = Some(run);
        while let Some(active) = next {
            let pass = active.pass;
            if let Err(e) = run_pass(&app, pass, &active.cancel).await {
                let message = t!(log.sorting_failed, e = format_args!("{e:#}"));
                app.update_status(|s| s.sorting_result = Some(message.clone()));
                app.log(LogLevel::Error, message);
            }
            let mut control = app.sorting_control.lock().unwrap();
            control.active = None;
            next = control.pending.pop_front().map(|pass| control.begin(pass));
            if let Some(run) = &next {
                publish_start(&app, run.pass);
            } else {
                app.update_status(|s| {
                    s.sorting_active = false;
                    s.sorting_cancellable = false;
                    s.sorting_cancelling = false;
                    s.sorting_done = 0;
                    s.sorting_total = 0;
                });
                app.resort_running.store(false, Ordering::SeqCst);
            }
        }
    });
    true
}

pub fn cancel(app: &App) -> bool {
    let mut control = app.sorting_control.lock().unwrap();
    if !control.cancel_active() {
        return false;
    }
    app.update_status(|s| s.sorting_cancelling = true);
    true
}

fn finish_cancelled(app: &App, processed: u64, moved: u64, failed: u64) {
    let mut message = t!(log.sorting_cancelled, total = processed, moved = moved);
    if failed > 0 {
        message += &t!(log.sorted_failed, failed = failed);
    }
    app.update_status(|s| s.sorting_result = Some(message.clone()));
    app.log(LogLevel::Cancelled, message);
    app.emit(likes_ipc::Event::SettingsChanged);
}

/// Cancellation is checked between files, never by dropping an in-flight future.
fn next_file<T>(targets: &mut impl Iterator<Item = T>, cancel: &SyncCancel) -> Option<T> {
    if cancel.cancelled() { None } else { targets.next() }
}

async fn run_pass(app: &Arc<App>, pass: Pass, cancel: &SyncCancel) -> Result<()> {
    if cancel.cancelled() {
        finish_cancelled(app, 0, 0, 0);
        return Ok(());
    }
    let settings = app.settings();
    let ai = settings.ai();
    // without AI features stored files stay as they are; names are looked up by the tagger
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
    if cancel.cancelled() {
        finish_cancelled(app, 0, 0, 0);
        return Ok(());
    }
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
        if cancel.cancelled() {
            finish_cancelled(app, 0, 0, 0);
            return Ok(());
        }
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
    let mut targets = targets.into_iter();
    while let Some(t) = next_file(&mut targets, cancel) {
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
    if cancel.cancelled() && processed < total {
        finish_cancelled(app, processed, moved, failed);
        return Ok(());
    }
    let mut msg = t!(log.sorted, total = processed, moved = moved);
    if failed > 0 {
        msg += &t!(log.sorted_failed, failed = failed);
    }
    app.update_status(|s| {
        s.sorting_result = Some(msg.clone());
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

#[cfg(test)]
mod cancellation_tests {
    use super::*;

    #[test]
    fn cancel_does_not_leak_into_next_pass_or_discard_settings_changes() {
        let mut control = SortControl::default();
        let first = control.begin(Pass::Missing);
        control.pending.extend([Pass::Missing, Pass::Text, Pass::Place]);
        assert!(control.cancel_active());
        assert!(first.cancel.cancelled());
        assert_eq!(control.pending, VecDeque::from([Pass::Text, Pass::Place]));
        let next = control.begin(Pass::Text);
        assert!(!control.cancel_active());
        assert!(!next.cancel.cancelled());
        let next = control.begin(Pass::All);
        assert!(!next.cancel.cancelled());
        assert!(control.cancel_active());
    }

    #[tokio::test]
    async fn cancellation_waits_for_current_file_and_never_starts_the_next() {
        let cancel = SyncCancel::default();
        let started = tokio::sync::Notify::new();
        let release = tokio::sync::Notify::new();
        let mut done = Vec::new();
        let mut files = [1, 2, 3].into_iter();
        tokio::join!(
            async {
                while let Some(file) = next_file(&mut files, &cancel) {
                    started.notify_one();
                    release.notified().await;
                    done.push(file);
                }
            },
            async {
                started.notified().await;
                cancel.cancel();
                release.notify_one();
            }
        );
        assert_eq!(done, [1]);
        let next = SyncCancel::default();
        while let Some(file) = next_file(&mut files, &next) {
            done.push(file);
        }
        assert_eq!(done, [1, 2, 3]);
    }
}
