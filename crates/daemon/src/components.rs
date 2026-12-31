//! Installation is owned by the daemon, shared by IPC and browser clients.
use likes_core::t;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use likes_classifier::assets;
use likes_core::config::Settings;
use likes_core::model::{Card, Component, ComponentDownload, ComponentStatus, DaemonStatus};
use likes_ipc::{LogLevel, Response};

use crate::{App, library, looking, reading, sync};

pub fn inventory(settings: &Settings) -> ComponentStatus {
    let card = Card {
        pixai: likes_classifier::gpu::fits_pixai(),
        tensor_rt: likes_classifier::fits_tensorrt(),
    };
    let on_card = cfg!(windows) && settings.classifier.gpu;
    let required = settings.ai().components(on_card.then_some(card));
    let mut state = ComponentStatus {
        gpu_required: required.contains(&Component::DirectMl),
        required,
        pixai_fits: card.pixai,
        tensor_rt_fits: card.tensor_rt,
        ..Default::default()
    };
    match likes_core::paths::models_dir() {
        Ok(dir) => {
            state.installed = Component::ALL
                .into_iter()
                .filter(|&c| (cfg!(windows) || !for_card(c)) && assets::installed(&dir, c))
                .collect();
            state.sizes = state.installed.iter().map(|&c| (c, assets::size(&dir, c))).collect();
            if cfg!(windows) {
                state.prepared_size = assets::prepared_size(&dir);
            }
        }
        Err(e) => state.error = Some(e.to_string()),
    }
    state
}

/// Used only on the graphics card.
fn for_card(c: Component) -> bool {
    matches!(c, Component::DirectMl | Component::TensorRt | Component::Pixai)
}

/// Everything for sorting is there; reading text and the graphics card are apart.
/// Never without AI features: there is nothing to sort by.
fn base_ready(state: &ComponentStatus) -> bool {
    !state.required.is_empty()
        && !state.folders_lost()
        && !state.missing().any(|c| !for_card(c) && c != Component::Ocr)
}

pub fn refresh(app: &App) {
    let mut state = inventory(&app.settings());
    app.update_status(|s| {
        if let Some(old) = &s.components {
            if old.download.is_some() {
                return;
            }
            if old.installed == state.installed && old.required == state.required {
                state.error = old.error.clone().or(state.error);
            }
        }
        if base_ready(&state) && s.components.as_ref().is_some_and(|old| !base_ready(old)) {
            s.classifier_ready = true;
            s.classifier_message = None;
        } else if !base_ready(&state) {
            s.classifier_ready = false;
            s.classifier_message = if state.folders_lost() {
                Some(t!(components.folders_lost).into())
            } else {
                (!state.required.is_empty()).then(|| t!(components.needed_for_analysis).into())
            };
        }
        s.components = Some(state);
    });
}

pub fn status(app: &App) -> DaemonStatus {
    let mut s = app.status();
    if let Some(state) = &s.components
        && state.download.is_none()
    {
        let fresh = inventory(&app.settings());
        if state.installed != fresh.installed
            || state.required != fresh.required
            || state.sizes != fresh.sizes
            || state.prepared_size != fresh.prepared_size
        {
            refresh(app);
            s = app.status();
        }
    }
    s
}

pub fn initialize(app: &Arc<App>) {
    refresh(app);
    let state = app.status().components.unwrap();
    if app.is_server() && state.missing().next().is_some() {
        start(app, None);
    } else if base_ready(&state) {
        app.update_status(|s| s.classifier_ready = true);
        library::spawn(app, library::Pass::Missing);
    }
    looking::spawn(app);
    reading::spawn(app);
}

fn pending(component: Component) -> ComponentDownload {
    ComponentDownload { component, file: t!(components.connecting).into(), done: 0, total: None }
}

pub fn start(app: &Arc<App>, requested: Option<Component>) -> Response {
    if !cfg!(windows) && requested.is_some_and(for_card) {
        return Response::error(t!(components.windows_only));
    }
    if requested == Some(Component::Folders) {
        return Response::error(t!(components.folders_lost));
    }
    let mut state = inventory(&app.settings());
    let queue: Vec<_> = match requested {
        Some(c) if state.installed.contains(&c) => Vec::new(),
        Some(c) => vec![c],
        None => state.missing().collect(),
    };
    let Some(&first) = queue.first() else {
        refresh(app);
        return Response::Ok;
    };
    let everything = requested.is_none();
    // Reserve the entire queue before spawning, even for simultaneous clients.
    let mut claimed = false;
    app.update_status(|s| {
        if s.components.as_ref().is_some_and(|c| c.download.is_some()) {
            // the choice changed during a download: what is missing follows it
            if everything {
                app.install_more.store(true, Ordering::SeqCst);
            }
            return;
        }
        state.download = Some(pending(first));
        s.components = Some(state);
        claimed = true;
    });
    if claimed {
        let app = app.clone();
        let task = tokio::spawn({
            let app = app.clone();
            async move { install(&app, queue, everything).await }
        });
        // A panic must not leave the download reserved until restart.
        tokio::spawn(async move {
            if task.await.is_err() {
                let mut state = inventory(&app.settings());
                state.error = Some(t!(components.interrupted).into());
                app.update_status(|s| s.components = Some(state));
            }
        });
        Response::Ok
    } else {
        Response::error(t!(components.already_running))
    }
}

// Files are published by an atomic rename and the loader checks that a whole
// set is present, so the transfer runs without blocking sync or sorting.
async fn install(app: &Arc<App>, queue: Vec<Component>, everything: bool) {
    let was_ready = base_ready(&inventory(&app.settings()));
    let mut error = None;
    for &component in &queue {
        let mut state = inventory(&app.settings());
        // no longer needed: fewer features were chosen meanwhile
        if everything && !state.required.contains(&component) {
            continue;
        }
        state.download = Some(pending(component));
        app.update_status(|s| s.components = Some(state));
        let result = match likes_core::paths::models_dir() {
            Ok(dir) => {
                assets::ensure_component(&dir, component, |progress| {
                    app.update_status(|s| {
                        if let Some(state) = &mut s.components {
                            state.download = Some(progress);
                        }
                    });
                })
                .await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            app.log(LogLevel::Error, t!(log.components_failed, e = format_args!("{e:#}")));
            error = Some(t!(components.failed).into());
            break;
        }
    }
    let failed = error.is_some();
    let mut state = inventory(&app.settings());
    state.error = error.or(state.error);
    let ready = base_ready(&state);
    let activate_gpu =
        state.gpu_required && queue.iter().any(|c| for_card(*c) && state.installed.contains(c));
    app.update_status(|s| {
        s.components = Some(state);
        // Only a change in the installed set changes readiness: a model load
        // error stays until the models load.
        if !ready {
            s.classifier_ready = false;
        } else if !was_ready {
            s.classifier_ready = true;
            s.classifier_message = None;
        }
    });
    if ready {
        // A running sync keeps its models; the next load picks up the GPU.
        if activate_gpu && likes_classifier::loaded_runtime().is_some() && app.idle() {
            sync::reload_classifier(app).await;
        }
        library::spawn(app, library::Pass::Missing);
    }
    looking::spawn(app);
    reading::spawn(app);
    if app.install_more.swap(false, Ordering::SeqCst) && !failed {
        start(app, None);
    }
}
