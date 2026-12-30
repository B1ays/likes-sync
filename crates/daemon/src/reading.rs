//! Reads the text of stored pictures in the background, so they can be found by it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use futures::StreamExt;
use likes_classifier::{AssetPaths, OcrPaths, Page, TextReader, assets};
use likes_core::model::{AiLevel, Component};
use likes_core::t;
use likes_ipc::LogLevel;

use crate::app::App;

#[derive(Default)]
pub(crate) struct State {
    running: AtomicBool,
    /// Something new to read may have appeared.
    asked: AtomicBool,
}

/// Reads whatever has not been read yet. May be called at any time: one pass runs at
/// once, and it looks again when asked meanwhile.
pub fn spawn(app: &Arc<App>) {
    app.reading.asked.store(true, Ordering::SeqCst);
    if app.reading.running.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        loop {
            while app.reading.asked.swap(false, Ordering::SeqCst) {
                let r = run(&app).await;
                app.update_status(|s| (s.reading_done, s.reading_total) = (0, 0));
                if let Err(e) = r {
                    app.log(LogLevel::Error, t!(log.reading_failed, e = format_args!("{e:#}")));
                }
            }
            app.reading.running.store(false, Ordering::SeqCst);
            // asked between the last look and the line above
            if !app.reading.asked.load(Ordering::SeqCst)
                || app.reading.running.swap(true, Ordering::SeqCst)
            {
                break;
            }
        }
    });
}

/// The picture being taken and the two after it: preparing one takes almost as long as the
/// models need, more of them would only wait in memory.
const PREPARED: usize = 3;

/// Pictures the models may fail on in a row before the pass gives up.
const GIVE_UP: u32 = 3;

async fn run(app: &Arc<App>) -> Result<()> {
    let dir = likes_core::paths::models_dir()?;
    let wanted = |app: &App| {
        let s = app.settings();
        s.classifier.read_text && s.ai() == AiLevel::Full
    };
    let installed =
        [Component::Ocr, Component::Runtime].into_iter().all(|c| assets::installed(&dir, c));
    if !installed || !wanted(app) {
        return Ok(());
    }
    // downloads and sorting go first; they may also bring more to read
    wait_for_others(app).await;
    let targets = app.db.lock().unwrap().without_text()?;
    if targets.is_empty() {
        return Ok(());
    }
    let accel = crate::sync::accel(&app.settings(), &dir);
    let reader = {
        let _preparing = crate::sync::PREPARING.lock().await;
        tokio::task::spawn_blocking(move || {
            TextReader::load(&OcrPaths::in_dir(&dir), &AssetPaths::in_dir(&dir), &accel)
        })
        .await??
    };
    if let Some(e) = &reader.gpu_error {
        app.log(LogLevel::Warn, t!(log.gpu_unavailable, e = e));
    }
    tracing::info!("reading the text of {} pictures, graphics card: {}", targets.len(), reader.gpu);
    let gpu = reader.gpu;
    let reader = Arc::new(Mutex::new(reader));
    let total = targets.len() as u64;
    app.update_status(|s| (s.reading_done, s.reading_total) = (0, total));
    let (mut read, mut with_text, mut failed_in_a_row) = (0u64, 0u64, 0u32);
    // the next picture is prepared while the models work on this one
    let mut pages = futures::stream::iter(targets)
        .map(|id| {
            let page = tokio::spawn(prepare(app.clone(), id, gpu));
            async move { (id, page.await.context("preparing stopped").flatten()) }
        })
        .buffered(PREPARED);
    while let Some((id, page)) = pages.next().await {
        wait_for_others(app).await;
        if !wanted(app) {
            break;
        }
        match one(app, &reader, id, page).await {
            Ok(Some(has_text)) => {
                read += 1;
                with_text += u64::from(has_text);
                failed_in_a_row = 0;
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!("text of file {id}: {e:#}");
                failed_in_a_row += 1;
                if failed_in_a_row == GIVE_UP {
                    return Err(e);
                }
            }
        }
        app.update_status(|s| s.reading_done += 1);
    }
    if read > 0 {
        app.log(LogLevel::Info, t!(log.reading_done, done = read, found = with_text));
        app.emit(likes_ipc::Event::SettingsChanged); // UI refreshes lists and stats
    }
    Ok(())
}

async fn wait_for_others(app: &App) {
    while !app.idle() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

enum Prepared {
    Page(Page),
    /// Not a picture: there is nothing to read in it.
    Unreadable,
    /// The file is not there now: it is tried again in the next pass.
    Missing,
}

async fn prepare(app: Arc<App>, id: i64, gpu: bool) -> Result<Prepared> {
    // the file may have moved since the list was made
    let path = app.db.lock().unwrap().media_by_id(id)?.and_then(|m| m.path);
    let Some(path) = path else { return Ok(Prepared::Missing) };
    let Ok(bytes) = tokio::fs::read(&path).await else { return Ok(Prepared::Missing) };
    let page = tokio::task::spawn_blocking(move || Page::new(&bytes, gpu)).await?;
    Ok(page.map_or_else(
        |e| {
            tracing::warn!("no text read from file {id}: {e:#}");
            Prepared::Unreadable
        },
        Prepared::Page,
    ))
}

/// Whether the picture has text; None when its file is not there now.
async fn one(
    app: &Arc<App>,
    reader: &Arc<Mutex<TextReader>>,
    id: i64,
    page: Result<Prepared>,
) -> Result<Option<bool>> {
    let text = match page? {
        Prepared::Missing => return Ok(None),
        Prepared::Unreadable => String::new(),
        Prepared::Page(page) => {
            let reader = reader.clone();
            tokio::task::spawn_blocking(move || {
                reader.lock().unwrap_or_else(|e| e.into_inner()).read(page)
            })
            .await
            .context("reading stopped")??
        }
    };
    app.db.lock().unwrap().set_text(id, &text)?;
    Ok(Some(!text.is_empty()))
}
