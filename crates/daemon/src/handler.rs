use likes_core::t;
use std::sync::Arc;

use likes_core::db::Db;
use likes_core::model::{AiLevel, Platform};
use likes_ipc::{Event, Handler, LogLevel, Request, Response};

use crate::app::App;
use crate::{accounts, autostart, library, plugins};

pub struct IpcHandler(pub Arc<App>);

#[async_trait::async_trait]
impl Handler for IpcHandler {
    async fn handle(&self, req: Request) -> Response {
        let app = &self.0;
        // the API takes any well-formed name: only the services the program has go on
        if let Request::SyncPlatform { platform: Platform::LOCAL } = &req {
            app.request_platform_sync(Platform::LOCAL);
            return Response::Ok;
        }
        if let Request::SyncPlatform { platform }
        | Request::StartLogin { platform, .. }
        | Request::StartOAuthLogin { platform, .. }
        | Request::BrowserOAuth { platform, .. }
        | Request::CancelBrowserOAuth { platform }
        | Request::Logout { platform }
        | Request::SignInWithCookies { platform, .. }
        | Request::SignInWithAppPassword { platform, .. }
        | Request::PlanFolder { platform: Some(platform), .. }
        | Request::SetFolder { platform: Some(platform), .. }
        | Request::MoveFiles { platform: Some(platform) } = &req
            && !platform.is_known()
        {
            return Response::error(t!(error.unknown_service, service = platform.as_str()));
        }
        match req {
            Request::Ping => Response::Pong { version: env!("CARGO_PKG_VERSION").into() },
            Request::Status => Response::Status(crate::components::status(app)),
            Request::DownloadComponents { component } => crate::components::start(app, component),
            Request::SyncNow => {
                app.request_sync();
                Response::Ok
            }
            Request::SyncPlatform { platform } => {
                app.request_platform_sync(platform);
                Response::Ok
            }
            Request::CancelSync => {
                app.cancel_sync();
                Response::Ok
            }
            Request::Sources => Response::Sources(app.sources()),
            Request::StartLogin { platform, link, expected_mode } => {
                match accounts::start_login(app, platform, link, None, expected_mode) {
                    Ok(()) => Response::Ok,
                    Err(e) => {
                        accounts::go_back(app, platform);
                        Response::error(e)
                    }
                }
            }
            Request::StartOAuthLogin { platform, client_id, client_secret } => {
                match accounts::start_login(
                    app,
                    platform,
                    None,
                    Some((client_id, client_secret)),
                    Some(likes_core::model::AuthMode::OAuth),
                ) {
                    Ok(()) => Response::Ok,
                    Err(e) => {
                        accounts::go_back(app, platform);
                        Response::error(e)
                    }
                }
            }
            Request::Browsers => match tokio::task::spawn_blocking(crate::browsers::list).await {
                Ok(list) => Response::Browsers(list),
                Err(e) => Response::error(anyhow::Error::from(e)),
            },
            Request::BrowserOAuth { platform, client_secret, open } => {
                match accounts::browser_oauth(app, platform, client_secret, open) {
                    Ok(Some(url)) => Response::BrowserOAuth { url },
                    Ok(None) => Response::Ok,
                    Err(e) => {
                        accounts::go_back(app, platform);
                        Response::error(e)
                    }
                }
            }
            Request::CancelBrowserOAuth { platform } => {
                match accounts::cancel_browser_oauth(app, platform) {
                    Ok(()) => Response::Ok,
                    Err(e) => Response::error(e),
                }
            }
            Request::Logout { platform } => match accounts::logout(app, platform) {
                Ok(()) => Response::Ok,
                Err(e) => Response::error(e),
            },
            Request::SignInWithCookies { platform, cookies } => {
                match accounts::sign_in_with_cookies(app, platform, cookies).await {
                    Ok(_) => Response::Ok,
                    Err(e) => {
                        accounts::go_back(app, platform);
                        Response::error(format!("{e:#}"))
                    }
                }
            }
            Request::SignInWithAppPassword { platform, identifier, password } => {
                match accounts::sign_in_with_app_password(app, platform, &identifier, &password)
                    .await
                {
                    Ok(()) => Response::Ok,
                    Err(e) => Response::error(format!("{e:#}")),
                }
            }
            Request::Stats => {
                let homes = app.settings().homes();
                match app.read_db(move |db| db.stats(&homes)).await {
                    Ok(mut s) => {
                        crate::folders::look(app, &mut s.folders).await;
                        Response::Stats(s)
                    }
                    Err(e) => Response::error(e),
                }
            }
            Request::RecentMedia { limit } => {
                match app.read_db(move |db| db.recent_media(limit.min(500))).await {
                    Ok(m) => Response::Media(m),
                    Err(e) => Response::error(e),
                }
            }
            Request::RecentRuns { limit } => {
                match app.read_db(move |db| db.recent_runs(limit.min(200))).await {
                    Ok(r) => Response::Runs(r),
                    Err(e) => Response::error(e),
                }
            }
            Request::GetSettings => Response::Settings(app.settings()),
            Request::SetSettings { settings } => set_settings(app, settings).await,
            Request::RetryFailed => match app.with_db(|db| db.reset_failed()).await {
                Ok(n) => {
                    app.log(LogLevel::Info, t!(log.retrying, n = n));
                    app.request_sync();
                    Response::Ok
                }
                Err(e) => Response::error(e),
            },
            Request::Reclassify => {
                library::spawn(app, library::Pass::All);
                Response::Ok
            }
            Request::CancelSorting => {
                app.cancel_sorting();
                Response::Ok
            }
            Request::Search { query } => {
                let found = if let Some(text) = crate::words::asked(&query) {
                    crate::words::search(app, query, text).await
                } else if let Some(id) = query.similar_to {
                    crate::looking::wanted_first(app, id);
                    app.with_db(move |db| db.search(&query)).await
                } else {
                    app.read_db(move |db| db.search(&query)).await
                };
                match found {
                    Ok(r) => Response::Search(r),
                    Err(e) => Response::error(e),
                }
            }
            Request::ShowCopy { id } => {
                let copy = move |db: &mut Db| {
                    if db.show_copy(id)? { db.media_by_id(id) } else { Ok(None) }
                };
                match app.with_db(copy).await {
                    Ok(Some(m)) => Response::Media(vec![m]),
                    Ok(None) => Response::error(t!(error.no_such_file)),
                    Err(e) => Response::error(e),
                }
            }
            Request::SeparateCopies { id } => {
                match app.with_db(move |db| db.separate_copies(id)).await {
                    Ok(true) => Response::Ok,
                    Ok(false) => Response::error(t!(error.no_such_file)),
                    Err(e) => Response::error(e),
                }
            }
            Request::TopTags { kind, limit } => {
                match app.read_db(move |db| db.top_tags(kind, limit.min(20_000))).await {
                    Ok(t) => Response::Tags(t),
                    Err(e) => Response::error(e),
                }
            }
            Request::SetWebPassword { password } => match crate::web::set_password(app, password) {
                Ok(()) => Response::Ok,
                Err(e) => Response::error(format!("{e:#}")),
            },
            Request::ApiTokens => match crate::web::list_tokens(app) {
                Ok(t) => Response::ApiTokens(t),
                Err(e) => Response::error(format!("{e:#}")),
            },
            Request::CreateApiToken { name, read_only } => {
                match crate::web::create_token(app, &name, read_only) {
                    Ok((token, info)) => Response::ApiTokenCreated { token, info },
                    Err(e) => Response::error(format!("{e:#}")),
                }
            }
            Request::RevokeApiToken { id } => match crate::web::revoke_token(app, &id) {
                Ok(()) => Response::Ok,
                Err(e) => Response::error(format!("{e:#}")),
            },
            Request::MoveFolder { old, new } => move_folder(app, old, new).await,
            Request::PlanFolder { platform, path } => {
                match crate::moving::plan(app, platform, path).await {
                    Ok(plan) => Response::FolderPlan(plan),
                    Err(e) => Response::error(format!("{e:#}")),
                }
            }
            Request::SetFolder { platform, path, move_files } => {
                set_folder(app, platform, path, move_files).await
            }
            Request::MoveFiles { platform } => {
                crate::moving::spawn(app, platform);
                Response::Ok
            }
            Request::CancelMoving => {
                crate::moving::cancel(app);
                Response::Ok
            }
            Request::LocalFolders => match crate::local::list(app).await {
                Ok(all) => Response::LocalFolders(all),
                Err(e) => Response::error(format!("{e:#}")),
            },
            Request::PlanLocalFolder { path } => match crate::local::plan(app, path).await {
                Ok(plan) => Response::LocalPlan(plan),
                Err(e) => Response::error(format!("{e:#}")),
            },
            Request::AddLocalFolder { path, skipped } => {
                done(crate::local::add(app, path, skipped).await)
            }
            Request::SetLocalSkipped { id, skipped } => {
                done(crate::local::skip(app, id, skipped).await)
            }
            Request::MoveLocalFolder { id, path } => {
                done(crate::local::relocate(app, id, path).await)
            }
            Request::RemoveLocalFolder { id } => done(crate::local::remove(app, id).await),
            Request::Plugins => Response::Plugins(likes_core::plugins::list()),
            Request::CheckPlugin { package } => {
                Response::PluginCheck(plugins::check(package).await)
            }
            Request::InstallPlugin { package } => done(plugins::install(app, package).await),
            Request::SetPluginEnabled { name, enabled } => {
                done(plugins::set_enabled(app, &name, enabled).await)
            }
            Request::RemovePlugin { name } => done(plugins::remove(app, &name).await),
            Request::HideRemovedPlugin { platform } => done(plugins::hide(app, platform).await),
            Request::CheckUpdates => {
                let app = app.clone();
                tokio::spawn(async move { crate::updates::check(&app).await });
                Response::Ok
            }
            Request::InstallUpdate => {
                tokio::spawn(crate::updates::install(app.clone()));
                Response::Ok
            }
            Request::CancelUpdate => {
                app.updates.cancel.notify_one();
                Response::Ok
            }
            Request::ReleaseNotes => Response::ReleaseNotes(crate::updates::release_notes(app)),
            Request::HideUpdate => {
                crate::updates::hide(app);
                Response::Ok
            }
            Request::Subscribe => Response::error("subscribe is handled by the transport"),
            Request::Shutdown => {
                app.quit_all();
                Response::Ok
            }
        }
    }
}

fn done(r: anyhow::Result<()>) -> Response {
    match r {
        Ok(()) => Response::Ok,
        Err(e) => Response::error(format!("{e:#}")),
    }
}

async fn move_folder(app: &Arc<App>, old: String, new: String) -> Response {
    // Explorer copies a path in quotes
    let new = std::path::PathBuf::from(new.trim().trim_matches('"'));
    let mut settings = app.settings();
    // new files go on to the same library
    let current = settings.folder_moved(std::path::Path::new(&old), &new);
    if let Err(e) = crate::moving::check(app, &settings.clone().normalized(), None) {
        return Response::error(format!("{e:#}"));
    }
    // both change or neither: the settings are saved before the database keeps its change
    let saved = settings.clone();
    let save = move || if current { saved.save() } else { Ok(()) };
    if let Err(e) = app.with_db(move |db| db.move_root(&old, &new, save)).await {
        return Response::error(format!("{e:#}"));
    }
    if current {
        return set_settings(app, settings).await;
    }
    app.emit(Event::SettingsChanged);
    Response::Ok
}

async fn set_folder(
    app: &Arc<App>,
    platform: Option<Platform>,
    path: Option<String>,
    move_files: bool,
) -> Response {
    let settings = match crate::moving::choose(app, platform, path).await {
        Ok(settings) => settings,
        Err(e) => return Response::error(format!("{e:#}")),
    };
    let saved = set_settings(app, settings).await;
    if move_files && matches!(saved, Response::Ok) {
        crate::moving::spawn(app, platform);
    }
    saved
}

async fn set_settings(app: &Arc<App>, new: likes_core::config::Settings) -> Response {
    let new = new.normalized();
    let old = app.settings();
    if let Err(e) = crate::moving::check(app, &new, None) {
        return Response::error(format!("{e:#}"));
    }
    if let Err(e) = new.save() {
        return Response::error(format!("save settings: {e:#}"));
    }
    *app.settings.lock().unwrap() = new.clone();
    likes_core::i18n::apply(new.language);
    accounts::drop_outdated(app, &old, &new).await;

    if new.autostart != old.autostart
        && !app.is_server()
        && let Err(e) = autostart::set(new.autostart)
    {
        app.log(LogLevel::Error, format!("Autostart: {e:#}"));
    }
    if new.homes() != old.homes()
        && let Err(e) = app.db.lock().unwrap().set_homes(&new.homes())
    {
        app.log(LogLevel::Error, format!("{e:#}"));
    }
    if (new.updates != old.updates) || (new.onboarding != old.onboarding) {
        app.updates.wake.notify_one();
    }
    if new.sync_interval_minutes != old.sync_interval_minutes {
        app.update_status(|s| s.next_sync = None);
        app.wake.notify_one();
    }
    let (nc, oc) = (&new.classifier, &old.classifier);
    if nc.tag_threshold != oc.tag_threshold {
        app.set_tag_threshold(nc.tag_threshold);
    }
    if nc.nsfw_from_image != oc.nsfw_from_image {
        let db = app.db.lock().unwrap();
        for p in likes_core::model::Platform::all() {
            let _ = db.set_nsfw_allowed(p, new.platform(p).download_nsfw, nc.nsfw_from_image);
        }
    }
    if new.ai() != old.ai() || nc.gpu != oc.gpu {
        crate::components::refresh(app);
        let missing: Vec<_> = crate::components::inventory(&new).missing().collect();
        // the page says that saving downloads what is missing
        if !missing.is_empty() {
            crate::components::start(app, None);
        }
        // Without DirectML a reload would only drop working CPU models; the
        // installer reloads them once it is in place.
        if new.ai() != old.ai() || !missing.contains(&likes_core::model::Component::DirectMl) {
            let app = app.clone();
            tokio::spawn(async move {
                crate::sync::reload_classifier(&app).await;
                // files that missed it, or have only a folder so far
                library::spawn(&app, library::Pass::Missing);
                crate::looking::spawn(&app);
            });
        }
    }
    if old.onboarding && !new.onboarding {
        // starts the schedule, with the services signed in to during the first steps
        if app.sources().iter().any(|a| a.connected) {
            app.request_sync();
        } else {
            app.wake.notify_one();
        }
    }
    if new.ai() == AiLevel::Full && nc.read_text && (!oc.read_text || old.ai() != AiLevel::Full) {
        crate::reading::spawn(app);
    }
    // files move or their tags change
    if nc.enabled != oc.enabled
        || nc.folders != oc.folders
        || (nc.write_tags && (!oc.write_tags || nc.tag_threshold != oc.tag_threshold))
    {
        library::spawn(app, library::Pass::Place);
    }
    if new.web != old.web && !app.is_server() {
        crate::web::apply(app);
    }
    if likes_core::model::Platform::all().any(|p| new.platform(p).mode != old.platform(p).mode) {
        app.emit(Event::SourcesChanged);
    }
    app.emit(Event::SettingsChanged);
    Response::Ok
}
