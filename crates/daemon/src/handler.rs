use likes_core::t;
use std::sync::Arc;

use likes_core::model::AiLevel;
use likes_ipc::{Event, Handler, LogLevel, Request, Response};

use crate::app::App;
use crate::{accounts, autostart, library};

pub struct IpcHandler(pub Arc<App>);

// SQLite queries and waits on the database mutex must not occupy the async
// executor's four workers. Otherwise a burst of Stats/TopTags requests can
// prevent the named-pipe accept loop and even CancelSync from being polled.
async fn read_db(
    app: &Arc<App>,
    f: impl FnOnce(&likes_core::db::Db) -> Response + Send + 'static,
) -> Response {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let tag_min = app.settings().classifier.tag_threshold;
        let mut db = app.db_reader.lock().unwrap();
        db.set_tag_threshold(tag_min);
        db.read_snapshot(f).unwrap_or_else(Response::error)
    })
    .await
    .unwrap_or_else(|e| Response::error(format!("database query task: {e}")))
}

#[async_trait::async_trait]
impl Handler for IpcHandler {
    async fn handle(&self, req: Request) -> Response {
        let app = &self.0;
        match req {
            Request::Ping => Response::Pong { version: env!("CARGO_PKG_VERSION").into() },
            Request::Status => Response::Status(crate::components::status(app)),
            Request::DownloadComponents { component } => crate::components::start(app, component),
            Request::SyncNow => {
                if app.request_sync() {
                    Response::Ok
                } else {
                    Response::error(t!(error.sync_busy))
                }
            }
            Request::SyncPlatform { platform } => {
                if app.request_platform_sync(platform) {
                    Response::Ok
                } else {
                    Response::error(t!(error.sync_busy))
                }
            }
            Request::CancelSync => {
                app.cancel_sync();
                Response::Ok
            }
            Request::SyncGooglePhotosSample => {
                if !app.idle() {
                    return Response::error(t!(error.google_sample_busy));
                }
                if app.request_google_sample() {
                    Response::Ok
                } else {
                    Response::error(t!(error.google_sample_busy))
                }
            }
            Request::Accounts => Response::Accounts(app.accounts()),
            Request::StartLogin { platform, link } => {
                match accounts::start_login(app, platform, link, None) {
                    Ok(()) => Response::Ok,
                    Err(e) => Response::error(e),
                }
            }
            Request::StartTumblrLogin { client_id, client_secret } => match accounts::start_login(
                app,
                likes_core::model::Platform::Tumblr,
                None,
                Some((client_id, client_secret)),
            ) {
                Ok(()) => Response::Ok,
                Err(e) => Response::error(e),
            },
            Request::Logout { platform } => match accounts::logout(app, platform) {
                Ok(()) => Response::Ok,
                Err(e) => Response::error(e),
            },
            Request::SignInWithCookies { platform, cookies } => {
                match accounts::sign_in_with_cookies(app, platform, cookies).await {
                    Ok(_) => Response::Ok,
                    Err(e) => Response::error(format!("{e:#}")),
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
                let root = app.settings().storage_root.to_string_lossy().to_string();
                read_db(app, move |db| match db.stats(&root) {
                    Ok(s) => Response::Stats(s),
                    Err(e) => Response::error(e),
                })
                .await
            }
            Request::RecentMedia { limit } => {
                read_db(app, move |db| match db.recent_media(limit.min(500)) {
                    Ok(m) => Response::Media(m),
                    Err(e) => Response::error(e),
                })
                .await
            }
            Request::RecentRuns { limit } => {
                read_db(app, move |db| match db.recent_runs(limit.min(200)) {
                    Ok(r) => Response::Runs(r),
                    Err(e) => Response::error(e),
                })
                .await
            }
            Request::GetSettings => Response::Settings(app.settings()),
            Request::SetSettings { settings } => set_settings(app, settings).await,
            Request::RetryFailed => {
                let result = app.db.lock().unwrap().reset_failed();
                match result {
                    Ok(n) => {
                        app.log(LogLevel::Info, t!(log.retrying, n = n));
                        app.request_sync();
                        Response::Ok
                    }
                    Err(e) => Response::error(e),
                }
            }
            Request::Reclassify => {
                if library::spawn(app, library::Pass::All) {
                    Response::Ok
                } else {
                    Response::error(t!(error.sorting_busy))
                }
            }
            Request::CancelSort => {
                library::cancel(app);
                Response::Ok
            }
            Request::Search { query } => {
                read_db(app, move |db| match db.search(&query) {
                    Ok(r) => Response::Search(r),
                    Err(e) => Response::error(e),
                })
                .await
            }
            Request::ShowCopy { id } => {
                let db = app.db.lock().unwrap();
                match db
                    .show_copy(id)
                    .and_then(|found| if found { db.media_by_id(id) } else { Ok(None) })
                {
                    Ok(Some(m)) => Response::Media(vec![m]),
                    Ok(None) => Response::error(t!(error.no_such_file)),
                    Err(e) => Response::error(e),
                }
            }
            Request::SeparateCopies { id } => match app.db.lock().unwrap().separate_copies(id) {
                Ok(true) => Response::Ok,
                Ok(false) => Response::error(t!(error.no_such_file)),
                Err(e) => Response::error(e),
            },
            Request::TopTags { kind, limit } => {
                read_db(app, move |db| match db.top_tags(kind, limit.min(20_000)) {
                    Ok(t) => Response::Tags(t),
                    Err(e) => Response::error(e),
                })
                .await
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
            Request::Subscribe => Response::error("subscribe is handled by the transport"),
            Request::Shutdown => {
                app.quit_all();
                Response::Ok
            }
        }
    }
}

async fn set_settings(app: &Arc<App>, new: likes_core::config::Settings) -> Response {
    let new = new.normalized();
    let old = app.settings();
    if let Err(e) = new.save() {
        return Response::error(format!("save settings: {e:#}"));
    }
    *app.settings.lock().unwrap() = new.clone();
    likes_core::i18n::apply(new.language);

    if new.autostart != old.autostart
        && !app.is_server()
        && let Err(e) = autostart::set(new.autostart)
    {
        app.log(LogLevel::Error, format!("Autostart: {e:#}"));
    }
    if new.sync_interval_minutes != old.sync_interval_minutes {
        app.update_status(|s| s.next_sync = None);
        app.wake.notify_one();
    }
    let (nc, oc) = (&new.classifier, &old.classifier);
    if nc.tag_threshold != oc.tag_threshold {
        app.db.lock().unwrap().set_tag_threshold(nc.tag_threshold);
    }
    if nc.nsfw_from_image != oc.nsfw_from_image {
        let db = app.db.lock().unwrap();
        for p in likes_core::model::Platform::ALL {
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
            });
        }
    }
    if old.onboarding && !new.onboarding {
        // starts the schedule, with the services signed in to during the first steps
        if app.accounts().iter().any(|a| a.connected) {
            app.request_sync();
        } else {
            app.wake.notify_one();
        }
    }
    if new.ai() == AiLevel::Full && nc.read_text && (!oc.read_text || old.ai() != AiLevel::Full) {
        crate::reading::spawn(app);
    }
    if nc.characters != oc.characters {
        let clf = app.classifier.clone();
        let custom = nc.characters.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(c) = clf.lock().unwrap().as_mut() {
                c.set_custom_characters(&custom);
            }
        })
        .await;
        library::spawn(app, library::Pass::Text);
    }
    // files move or their tags change: the text pass places and rewrites them too
    if nc.characters == oc.characters
        && (nc.enabled != oc.enabled
            || nc.folders != oc.folders
            || (nc.write_tags && (!oc.write_tags || nc.tag_threshold != oc.tag_threshold)))
    {
        library::spawn(app, library::Pass::Place);
    }
    if new.web != old.web && !app.is_server() {
        crate::web::apply(app);
    }
    if likes_core::model::Platform::ALL
        .iter()
        .any(|&p| new.platform(p).mode != old.platform(p).mode)
    {
        app.emit(Event::AccountsChanged);
    }
    app.emit(Event::SettingsChanged);
    Response::Ok
}
