use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use likes_classifier::Analyzer;
use likes_core::config::Settings;
use likes_core::db::Db;
use likes_core::model::*;
use likes_core::secrets::SecretStore;
use likes_ipc::{Event, LogLevel};
use tokio::sync::{Notify, broadcast};

/// Desktop (tray, window, IPC for the window) or a server without a screen.
pub enum Mode {
    Desktop,
    Server(crate::web::ServerConfig),
}

/// Run-scoped signal: waiting for cancellation is race-free even if it was sent first.
#[derive(Clone)]
pub struct SyncCancel(tokio::sync::watch::Sender<bool>);
impl Default for SyncCancel {
    fn default() -> Self {
        Self(tokio::sync::watch::channel(false).0)
    }
}
impl SyncCancel {
    pub fn cancelled(&self) -> bool {
        *self.0.borrow()
    }
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
    pub async fn wait(&self) {
        let mut rx = self.0.subscribe();
        let _ = rx.wait_for(|v| *v).await;
    }
}

#[derive(Default)]
pub(crate) struct SyncControl {
    pending: Option<(Option<Platform>, bool)>,
    running: Option<SyncCancel>,
    paused: bool,
}

/// Shared daemon state.
pub struct App {
    pub mode: Mode,
    pub settings: Mutex<Settings>,
    pub db: Mutex<Db>,
    pub(crate) db_reader: Mutex<Db>,
    pub secrets: SecretStore,
    pub events: broadcast::Sender<Event>,
    pub status: Mutex<DaemonStatus>,
    /// Wakes the scheduler: manual sync or changed interval.
    pub wake: Notify,
    pub(crate) sync_control: Mutex<SyncControl>,
    /// A Google rate-limit cooldown is shared across scheduled/manual runs.
    pub google_retry_at: Mutex<Option<tokio::time::Instant>>,
    /// Independent throttle for automatic interactive reconnect attempts.
    pub google_reconnect_at: Mutex<Option<tokio::time::Instant>>,
    pub classifier: Arc<Mutex<Option<Analyzer>>>,
    /// Last time the models were needed: they are unloaded after a while without work.
    pub classifier_used: Mutex<std::time::Instant>,
    /// A re-analysis / re-sort pass is running.
    pub resort_running: std::sync::atomic::AtomicBool,
    pub(crate) sorting_control: Mutex<crate::library::SortControl>,
    /// More components are needed than the download in progress brings.
    pub(crate) install_more: std::sync::atomic::AtomicBool,
    pub(crate) reading: crate::reading::State,
    pub account_errors: Mutex<HashMap<Platform, String>>,
    pub(crate) callback: crate::callback::Receiver,
    pub login_running: Mutex<Option<Platform>>,
    /// Signals the main thread to quit (tray / IPC shutdown).
    pub quit: Box<dyn Fn() + Send + Sync>,
    /// Starts the process again (to load another onnxruntime).
    pub restart: Box<dyn Fn() + Send + Sync>,
}

impl App {
    pub fn new(
        mode: Mode,
        quit: Box<dyn Fn() + Send + Sync>,
        restart: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Arc<Self>> {
        let mut settings = Settings::load().unwrap_or_else(|e| {
            tracing::error!("settings unreadable, using defaults: {e:#}");
            Settings::default()
        });
        likes_core::i18n::apply(settings.language);
        let db_path = likes_core::paths::db_file()?;
        let mut db = Db::open(&db_path)?;
        let db_reader = Db::open_read_only(&db_path)?;
        db.set_tag_threshold(settings.classifier.tag_threshold);
        let secrets = SecretStore::default_location()?;
        if settings.onboarding && !likes_core::paths::config_file()?.exists() {
            // no settings were ever saved: a new installation, or one used as it was
            let signed_in = Platform::ALL
                .iter()
                .any(|&p| secrets.get(p, settings.platform(p).mode).ok().flatten().is_some());
            if signed_in || db.stats("").is_ok_and(|s| s.total_files > 0) {
                settings.onboarding = false;
            } else if let Err(e) = settings.save() {
                // remembered from the start: signing in must not end the first-run steps
                tracing::warn!("settings not saved: {e:#}");
            }
        }
        let last_sync = db.last_finished_run().ok().flatten();
        let (events, _) = broadcast::channel(256);
        let components = crate::components::inventory(&settings);
        Ok(Arc::new(Self {
            mode,
            settings: Mutex::new(settings),
            db: Mutex::new(db),
            db_reader: Mutex::new(db_reader),
            secrets,
            events,
            status: Mutex::new(DaemonStatus {
                version: env!("CARGO_PKG_VERSION").to_string(),
                phase: SyncPhase::Idle,
                sync_cancelling: false,
                sync_cancelled: false,
                current_source: None,
                progress_done: 0,
                progress_total: 0,
                progress_attempted: 0,
                progress_saved: 0,
                progress_failed: 0,
                progress_skipped: 0,
                progress_deferred: 0,
                last_sync,
                next_sync: None,
                components: Some(components),
                classifier_ready: false,
                classifier_message: None,
                classifier_device: None,
                sorting_done: 0,
                sorting_total: 0,
                sorting_active: false,
                sorting_cancellable: false,
                sorting_cancelling: false,
                sorting_result: None,
                reading_done: 0,
                reading_total: 0,
                web: Default::default(),
            }),
            wake: Notify::new(),
            sync_control: Default::default(),
            google_retry_at: Mutex::new(None),
            google_reconnect_at: Mutex::new(None),
            classifier: Arc::new(Mutex::new(None)),
            classifier_used: Mutex::new(std::time::Instant::now()),
            resort_running: Default::default(),
            sorting_control: Default::default(),
            install_more: Default::default(),
            reading: Default::default(),
            account_errors: Mutex::new(HashMap::new()),
            callback: Default::default(),
            login_running: Mutex::new(None),
            quit,
            restart,
        }))
    }

    /// The models are in use: keeps them loaded a while longer.
    pub fn touch_classifier(&self) {
        *self.classifier_used.lock().unwrap() = std::time::Instant::now();
    }

    /// No sync, sorting or re-sorting in progress.
    pub fn idle(&self) -> bool {
        let st = self.status.lock().unwrap();
        st.phase == likes_core::model::SyncPhase::Idle
            && st.sorting_total == 0
            && !self.resort_running.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn is_server(&self) -> bool {
        matches!(self.mode, Mode::Server(_))
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn status(&self) -> DaemonStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn update_status(&self, f: impl FnOnce(&mut DaemonStatus)) {
        let s = {
            let mut st = self.status.lock().unwrap();
            f(&mut st);
            st.clone()
        };
        let _ = self.events.send(Event::Status(s));
    }

    pub fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }

    pub fn log(&self, level: LogLevel, message: impl Into<String>) {
        let message = message.into();
        match level {
            LogLevel::Info | LogLevel::Cancelled => tracing::info!("{message}"),
            LogLevel::Warn => tracing::warn!("{message}"),
            LogLevel::Error => tracing::error!("{message}"),
        }
        self.emit(Event::Log { level, message });
    }

    /// Quits the program at the user's request: tells the windows to close, then
    /// stops this process once the event has had time to reach them.
    pub fn quit_all(self: &Arc<Self>) {
        self.emit(Event::Quitting);
        let app = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            (app.quit)();
        });
    }

    fn queue_sync(&self, target: Option<Platform>, sample: bool) -> bool {
        let mut control = self.sync_control.lock().unwrap();
        if control.running.is_some() || control.pending.is_some() {
            return false;
        }
        control.pending = Some((target, sample));
        control.paused = false;
        self.update_status(|s| {
            s.phase = SyncPhase::Fetching;
            s.sync_cancelled = false;
        });
        self.wake.notify_one();
        true
    }
    pub fn request_sync(&self) -> bool {
        self.queue_sync(None, false)
    }
    pub fn request_platform_sync(&self, p: Platform) -> bool {
        self.queue_sync(Some(p), false)
    }
    pub fn request_google_sample(&self) -> bool {
        self.queue_sync(Some(Platform::GooglePhotos), true)
    }

    pub fn cancel_sync(&self) -> bool {
        let mut control = self.sync_control.lock().unwrap();
        if let Some(token) = &control.running {
            token.cancel();
            control.paused = true;
            self.update_status(|s| {
                s.sync_cancelling = true;
                s.next_sync = None;
            });
            true
        } else if let Some((_, sample)) = control.pending.take() {
            control.paused = true;
            self.update_status(|s| {
                s.phase = SyncPhase::Idle;
                s.sync_cancelled = true;
                s.next_sync = None;
            });
            self.log(
                LogLevel::Cancelled,
                likes_core::protocol::sync_summary(
                    if sample { "google_sample" } else { "manual" },
                    true,
                    0,
                    0,
                    0,
                ),
            );
            self.wake.notify_one();
            true
        } else {
            false
        }
    }
    pub(crate) fn sync_paused(&self) -> bool {
        self.sync_control.lock().unwrap().paused
    }
    pub(crate) fn begin_sync(
        &self,
        scheduled: bool,
    ) -> Option<(Option<Platform>, bool, SyncCancel)> {
        let mut control = self.sync_control.lock().unwrap();
        if control.running.is_some() {
            return None;
        }
        let (target, sample) = match control.pending.take() {
            Some(p) => p,
            None if scheduled && !control.paused => (None, false),
            None => return None,
        };
        let token = SyncCancel::default();
        control.running = Some(token.clone());
        self.update_status(|s| {
            s.phase = SyncPhase::Fetching;
            s.sync_cancelled = false;
            s.sync_cancelling = false;
            s.next_sync = None;
        });
        Some((target, sample, token))
    }
    /// Serialize final status/history with a late cancellation or next start.
    pub(crate) fn finish_sync(&self, finish: impl FnOnce(bool)) {
        let mut control = self.sync_control.lock().unwrap();
        let cancelled = control.running.as_ref().is_some_and(SyncCancel::cancelled);
        finish(cancelled);
        control.running = None;
    }

    pub fn set_account_error(&self, p: Platform, e: Option<String>) {
        let mut m = self.account_errors.lock().unwrap();
        match e {
            Some(e) => m.insert(p, e),
            None => m.remove(&p),
        };
        drop(m);
        self.emit(Event::AccountsChanged);
    }

    pub fn accounts(&self) -> Vec<AccountStatus> {
        let settings = self.settings();
        let errors = self.account_errors.lock().unwrap().clone();
        Platform::ALL
            .iter()
            .map(|&p| {
                let mode = settings.platform(p).mode;
                let cred = self.secrets.get(p, mode).ok().flatten();
                AccountStatus {
                    platform: p,
                    mode,
                    connected: cred.is_some(),
                    username: cred.and_then(|c| c.username),
                    last_error: errors.get(&p).cloned(),
                }
            })
            .collect()
    }
}
