use std::sync::Arc;

use likes_ipc::{Event, Handler, LogLevel, Request, Response};

use crate::app::App;
use crate::{accounts, autostart, sync};

pub struct IpcHandler(pub Arc<App>);

#[async_trait::async_trait]
impl Handler for IpcHandler {
    async fn handle(&self, req: Request) -> Response {
        let app = &self.0;
        match req {
            Request::Ping => Response::Pong { version: env!("CARGO_PKG_VERSION").into() },
            Request::Status => Response::Status(app.status()),
            Request::SyncNow => {
                app.request_sync();
                Response::Ok
            }
            Request::SyncPlatform { platform } => {
                app.request_platform_sync(platform);
                Response::Ok
            }
            Request::Accounts => Response::Accounts(app.accounts()),
            Request::StartLogin { platform, link } => match accounts::start_login(app, platform, link) {
                Ok(()) => Response::Ok,
                Err(e) => Response::error(e),
            },
            Request::Logout { platform } => match accounts::logout(app, platform) {
                Ok(()) => Response::Ok,
                Err(e) => Response::error(e),
            },
            Request::Stats => {
                let root = app.settings().storage_root.to_string_lossy().to_string();
                match app.db.lock().unwrap().stats(&root) {
                    Ok(s) => Response::Stats(s),
                    Err(e) => Response::error(e),
                }
            }
            Request::RecentMedia { limit } => match app.db.lock().unwrap().recent_media(limit.min(500)) {
                Ok(m) => Response::Media(m),
                Err(e) => Response::error(e),
            },
            Request::RecentRuns { limit } => match app.db.lock().unwrap().recent_runs(limit.min(200)) {
                Ok(r) => Response::Runs(r),
                Err(e) => Response::error(e),
            },
            Request::GetSettings => Response::Settings(app.settings()),
            Request::SetSettings { settings } => set_settings(app, settings).await,
            Request::RetryFailed => match app.db.lock().unwrap().reset_failed() {
                Ok(n) => {
                    app.log(LogLevel::Info, format!("Повторная загрузка: {n} файлов"));
                    app.request_sync();
                    Response::Ok
                }
                Err(e) => Response::error(e),
            },
            Request::Reclassify => {
                let app = app.clone();
                tokio::spawn(async move {
                    if let Err(e) = sync::reclassify(&app).await {
                        app.log(LogLevel::Error, format!("Reclassify: {e:#}"));
                    }
                });
                Response::Ok
            }
            Request::Subscribe => Response::error("subscribe is handled by the transport"),
            Request::Shutdown => {
                (app.quit)();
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

    if new.autostart != old.autostart
        && let Err(e) = autostart::set(new.autostart) {
            app.log(LogLevel::Error, format!("Autostart: {e:#}"));
        }
    if new.sync_interval_minutes != old.sync_interval_minutes {
        app.update_status(|s| s.next_sync = None);
        app.wake.notify_one();
    }
    if new.classifier.categories != old.classifier.categories || new.classifier.threshold != old.classifier.threshold {
        let clf = app.classifier.clone();
        let cats = new.classifier.clone();
        let res = tokio::task::spawn_blocking(move || match clf.lock().unwrap().as_mut() {
            Some(c) => c.set_categories(&cats.categories, cats.threshold),
            None => Ok(()),
        })
        .await;
        if let Ok(Err(e)) = res {
            app.log(LogLevel::Error, format!("Categories: {e:#}"));
        }
    }
    if new.platform(likes_core::model::Platform::Reddit).mode != old.reddit.mode || new.x.mode != old.x.mode {
        app.emit(Event::AccountsChanged);
    }
    app.emit(Event::SettingsChanged);
    Response::Ok
}
