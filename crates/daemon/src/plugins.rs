//! Installing, switching and removing plugins while the program runs.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use likes_core::model::{Platform, Source};
use likes_core::plugins::Store;
use likes_core::protocol::{Package, PluginCheck, PluginInfo, PluginState};
use likes_core::t;
use likes_ipc::{Event, LogLevel};
use tokio::sync::MutexGuard;

use crate::accounts;
use crate::app::App;

/// Held while plugins change: no sync runs, and no other change does.
struct Quiet<'a> {
    app: &'a App,
    /// A sync was stopped for this: it goes on afterwards.
    resume: bool,
    _alone: MutexGuard<'a, ()>,
    _no_sync: MutexGuard<'a, ()>,
}

impl<'a> Quiet<'a> {
    async fn wait(app: &'a App) -> Result<Self> {
        let alone = app.changing_plugins.lock().await;
        let (no_sync, resume) = match app.syncing.try_lock() {
            Ok(free) => (free, false),
            Err(_) => {
                app.cancel_sync();
                let free = tokio::time::timeout(Duration::from_secs(60), app.syncing.lock());
                (free.await.context(t!(error.sync_not_stopping))?, true)
            }
        };
        Ok(Self { app, resume, _alone: alone, _no_sync: no_sync })
    }
}

impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        if self.resume {
            self.app.request_sync();
        }
    }
}

fn find(name: &str) -> Result<PluginInfo> {
    let list = likes_core::plugins::list().plugins;
    list.into_iter().find(|p| p.name == name).context(t!(error.no_such_plugin))
}

fn not_signing_in(app: &App, id: Option<Platform>) -> Result<()> {
    if id.is_some() && *app.login_running.lock().unwrap() == id {
        bail!(t!(error.window_open));
    }
    Ok(())
}

/// The services have changed: gives new ones their settings and tells the windows.
fn changed(app: &App) {
    {
        let mut settings = app.settings.lock().unwrap();
        let new = settings.clone().normalized();
        if let Err(e) = new.save() {
            tracing::error!("settings not saved: {e:#}");
        }
        *settings = new;
    }
    app.emit(Event::PluginsChanged);
}

pub async fn check(package: Package) -> PluginCheck {
    likes_plugins::look(&package.0).await
}

// Between waiting for quiet and the end nothing is awaited: a client that goes away
// cannot leave a change half made.

pub async fn install(app: &Arc<App>, package: Package) -> Result<()> {
    let new = likes_plugins::Unpacked::checked(&package.0).await?;
    let quiet = Quiet::wait(app).await?;
    let m = new.described.manifest.clone();
    not_signing_in(app, Platform::stored(&m.id))?;
    new.install()?;
    likes_plugins::reload(Some(&m.id));
    changed(app);
    drop(quiet);
    app.log(LogLevel::Info, t!(log.plugin_installed, title = m.title, version = m.version));
    Ok(())
}

pub async fn set_enabled(app: &Arc<App>, name: &str, enabled: bool) -> Result<()> {
    let _quiet = Quiet::wait(app).await?;
    let plugin = find(name)?;
    if !matches!(plugin.state, PluginState::On | PluginState::Off) {
        bail!(t!(error.plugin_not_working));
    }
    not_signing_in(app, plugin.id)?;
    Store::open()?.set_enabled(name, enabled)?;
    likes_plugins::reload(None);
    changed(app);
    Ok(())
}

pub async fn remove(app: &Arc<App>, name: &str) -> Result<()> {
    let _quiet = Quiet::wait(app).await?;
    let plugin = find(name)?;
    not_signing_in(app, plugin.id)?;
    if let Some(id) = plugin.id {
        // first: a failure here leaves the plugin, not a sign-in without one
        accounts::forget(app, id).context(t!(error.sign_in_not_erased))?;
    }
    Store::open()?.remove(&plugin)?;
    if let Some(id) = plugin.id {
        let feeds: Vec<Source> = plugin
            .described
            .iter()
            .flat_map(|d| d.manifest.feeds.iter().map(|f| d.manifest.feed_name(&f.key)))
            .filter_map(|name| Source::stored(&name))
            .collect();
        let homes = {
            let mut settings = app.settings.lock().unwrap();
            settings.forget(id, &feeds);
            settings.homes()
        };
        app.db.lock().unwrap().set_homes(&homes)?;
    }
    likes_plugins::reload(None);
    changed(app);
    app.log(LogLevel::Info, t!(log.plugin_removed, title = plugin.title));
    Ok(())
}

pub async fn hide(app: &Arc<App>, id: Platform) -> Result<()> {
    let _alone = app.changing_plugins.lock().await;
    let installed = likes_core::plugins::list().plugins.iter().any(|p| p.id == Some(id));
    if installed || !id.is_plugin() {
        bail!(t!(error.no_such_plugin));
    }
    Store::open()?.hide(id)?;
    likes_plugins::reload(None);
    app.emit(Event::PluginsChanged);
    Ok(())
}
