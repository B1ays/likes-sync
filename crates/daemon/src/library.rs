//! Passes over stored files: analysis of files that missed it, full re-analysis,
//! moving files after folder settings change, and rewriting tags in files.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result};
use likes_classifier::PostText;
use likes_core::config::Settings;
use likes_core::db::AnalysisTarget;
use likes_core::model::FolderKind;
use likes_ipc::LogLevel;

use crate::app::App;
use crate::sync::{ensure_classifier_ready, unique_path};

/// Folders of the CLIP version, removed once empty.
const LEGACY_DIRS: &[&str] = &["photo", "art", "anime", "meme", "screenshot", "nature", "animals", "unsorted"];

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
    if settings.classifier.enabled {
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
        app.resort_running.store(false, Ordering::SeqCst);
        if let Err(e) = r {
            app.log(LogLevel::Error, format!("Сортировка файлов: {e:#}"));
        }
    });
}

async fn run(app: &Arc<App>, pass: Pass) -> Result<()> {
    let settings = app.settings();
    let targets = app.db.lock().unwrap().analysis_targets(pass == Pass::Missing)?;
    if targets.is_empty() {
        return Ok(());
    }
    // the models are loaded only when there is something to analyze
    if matches!(pass, Pass::Missing | Pass::All | Pass::Text) {
        ensure_classifier_ready(app, &settings).await;
        if app.classifier.lock().unwrap().is_none() {
            return Ok(());
        }
    }
    let total = targets.len() as u64;
    if pass != Pass::Place || total > 50 {
        app.log(LogLevel::Info, match pass {
            Pass::Missing => format!("Разбор новых файлов: {total}"),
            Pass::All => format!("Пересортировка всех файлов: {total}"),
            Pass::Text => format!("Поиск персонажей в текстах постов: {total}"),
            Pass::Place => format!("Перекладка файлов по папкам: {total}"),
        });
    }
    app.update_status(|s| {
        s.sorting_done = 0;
        s.sorting_total = total;
    });
    let mut left_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let (mut moved, mut failed) = (0u64, 0u64);
    for t in targets {
        // the settings may change during a long pass
        let settings = app.settings();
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
    app.update_status(|s| {
        s.sorting_done = 0;
        s.sorting_total = 0;
    });
    let mut msg = format!("Сортировка завершена: обработано {total}, перемещено {moved}");
    if failed > 0 {
        msg += &format!(", не удалось {failed}");
    }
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
            let f = tokio::task::spawn_blocking(move || likes_core::fingerprint::of_bytes(&bytes)).await.ok()?;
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
        app.log(LogLevel::Info, format!("Поиск копий завершён: проверено файлов {done}, объединено копий {joined}"));
        app.emit(likes_ipc::Event::SettingsChanged); // UI refreshes lists and stats
    }
}

/// Returns the folder the file was moved out of.
async fn one(app: &Arc<App>, settings: &Settings, pass: Pass, t: &AnalysisTarget) -> Result<Option<PathBuf>> {
    let path = PathBuf::from(&t.path);
    let bytes = tokio::fs::read(&path).await.with_context(|| format!("read {}", path.display()))?;
    let mut folder = t.category.as_deref().and_then(FolderKind::parse);
    match pass {
        Pass::Missing | Pass::All => {
            app.touch_classifier();
            let clf = app.classifier.clone();
            let (title, community) = (t.title.clone(), t.community.clone());
            let data = bytes.clone();
            let a = tokio::task::spawn_blocking(move || {
                clf.lock().unwrap().as_mut().map(|c| c.analyze(&data, &PostText { title: &title, community: community.as_deref() }))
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
            app.db.lock().unwrap().set_analysis(t.id, &a.tags, Some(&a.rating))?;
            folder = Some(a.folder);
        }
        Pass::Text => {
            let fandoms: HashSet<String> = app.db.lock().unwrap().model_fandoms(t.id)?.into_iter().collect();
            let tags = match app.classifier.lock().unwrap().as_ref() {
                Some(c) => c.text_tags(&PostText { title: &t.title, community: t.community.as_deref() }, &fandoms),
                None => return Ok(None),
            };
            app.db.lock().unwrap().replace_text_tags(t.id, &tags)?;
        }
        Pass::Place => {}
    }
    let folder = folder.unwrap_or(FolderKind::Other);

    // tags into the file: keep the file's modification time
    if settings.classifier.write_tags {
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
