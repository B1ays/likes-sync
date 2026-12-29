//! Describes stored pictures in the background, so that similar ones can be found. New
//! files get it from their analysis; this is for those analyzed before that, or by a version
//! with another model instead of SigLIP.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use likes_classifier::assets;
use likes_core::model::{AiLevel, Component};
use likes_core::t;
use likes_ipc::LogLevel;

use crate::app::App;

#[derive(Default)]
pub(crate) struct State {
    running: AtomicBool,
    /// There may be pictures to describe that the pass has not seen.
    asked: AtomicBool,
    /// Somebody is looking for pictures like this one: it goes first.
    first: AtomicI64,
}

/// Describes what is not described yet. May be called at any time: one pass runs at once,
/// and it looks again when asked meanwhile.
pub fn spawn(app: &Arc<App>) {
    app.looking.asked.store(true, Ordering::SeqCst);
    if app.looking.running.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        loop {
            while app.looking.asked.swap(false, Ordering::SeqCst) {
                let r = run(&app).await;
                app.update_status(|s| (s.looking_done, s.looking_total) = (0, 0));
                if let Err(e) = r {
                    app.log(LogLevel::Error, t!(log.looking_failed, e = format_args!("{e:#}")));
                }
            }
            app.looking.running.store(false, Ordering::SeqCst);
            // asked between the last look and the line above
            if !app.looking.asked.load(Ordering::SeqCst)
                || app.looking.running.swap(true, Ordering::SeqCst)
            {
                break;
            }
        }
    });
}

/// Pictures like this one are being looked for.
pub fn wanted_first(app: &App, id: i64) {
    app.looking.first.store(id, Ordering::SeqCst);
}

/// Pictures the model may fail on in a row before the pass gives up.
const GIVE_UP: u32 = 3;

async fn run(app: &Arc<App>) -> Result<()> {
    let dir = likes_core::paths::models_dir()?;
    let wanted = |app: &App| app.settings().ai() == AiLevel::Full;
    let installed = [Component::Tagger, Component::Siglip, Component::Runtime]
        .map(|c| assets::installed(&dir, c));
    if installed.contains(&false) || !wanted(app) {
        return Ok(());
    }
    // the analysis describes files too
    wait_for_others(app).await;
    let (mut targets, ready) = {
        let db = app.db.lock().unwrap();
        (db.without_look()?, db.with_look()?)
    };
    if targets.is_empty() {
        return Ok(());
    }
    let total = ready + targets.len() as u64;
    app.update_status(|s| (s.looking_done, s.looking_total) = (ready, total));
    targets.reverse(); // taken from the end
    let (mut described, mut failed_in_a_row) = (0u64, 0u32);
    while !targets.is_empty() {
        wait_for_others(app).await;
        if !wanted(app) {
            break;
        }
        let first = app.looking.first.swap(0, Ordering::SeqCst);
        let id = match targets.iter().position(|id| *id == first) {
            Some(i) => targets.remove(i),
            None => targets.pop().unwrap(),
        };
        match one(app, id).await {
            Ok(true) => {
                described += 1;
                failed_in_a_row = 0;
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!("description of file {id}: {e:#}");
                failed_in_a_row += 1;
                if failed_in_a_row == GIVE_UP {
                    return Err(e);
                }
            }
        }
        app.update_status(|s| s.looking_done += 1);
    }
    if described > 0 {
        app.log(LogLevel::Info, t!(log.looking_done, done = described));
        app.emit(likes_ipc::Event::SettingsChanged); // UI refreshes lists
    }
    Ok(())
}

async fn wait_for_others(app: &App) {
    while !app.idle() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// False when the file is not there now or the model did not load: it is tried again in
/// the next pass.
async fn one(app: &Arc<App>, id: i64) -> Result<bool> {
    // the file may have moved since the list was made
    let (path, only_siglip) = {
        let db = app.db.lock().unwrap();
        (db.media_by_id(id)?.and_then(|m| m.path), db.lacks_only_siglip(id)?)
    };
    let Some(path) = path else { return Ok(false) };
    let Ok(bytes) = tokio::fs::read(&path).await else { return Ok(false) };
    // only now: with nothing left but missing files the models would be loaded in vain
    crate::sync::ensure_classifier_ready(app, &app.settings()).await;
    let pixai = crate::sync::wants_pixai(&app.settings());
    let clf = app.classifier.clone();
    let features = tokio::task::spawn_blocking(move || {
        // SigLIP takes the same as with the basic features
        let level = if only_siglip { AiLevel::Basic } else { AiLevel::Full };
        let picture = match likes_classifier::Picture::new(&bytes, level, pixai) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("file {id} cannot be decoded: {e:#}");
                return Some(Ok(Vec::new()));
            }
        };
        clf.lock()
            .unwrap()
            .as_mut()
            .filter(|c| c.finds_tags())
            .map(|c| if only_siglip { c.siglip_features(picture) } else { c.features(picture) })
    })
    .await
    .context("describing stopped")?;
    let Some(features) = features else { return Ok(false) };
    let (db, features) = (app.db.lock().unwrap(), features?);
    if only_siglip {
        db.add_siglip_look(id, &features)?;
    } else {
        db.set_look(id, &features)?;
    }
    Ok(true)
}
