use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use likes_classifier::Analyzer;
use likes_core::config::Settings;
use likes_core::db::Db;
use likes_core::model::*;
use likes_core::secrets::SecretStore;
use likes_core::service::SignIn;
use likes_ipc::{Event, LogLevel};
use tokio::sync::{Notify, broadcast};

use crate::cancel::Cancel;

/// Desktop (tray, window, IPC for the window) or a server without a screen.
pub enum Mode {
    Desktop,
    Server(crate::web::ServerConfig),
}

/// Shared daemon state.
pub struct App {
    pub mode: Mode,
    pub settings: Mutex<Settings>,
    pub db: Arc<Mutex<Db>>,
    /// For `read_db`.
    db_reader: Arc<Mutex<Db>>,
    pub secrets: SecretStore,
    pub events: broadcast::Sender<Event>,
    pub status: Mutex<DaemonStatus>,
    /// Wakes the scheduler: manual sync or changed interval.
    pub wake: Notify,
    pub sync_requested: std::sync::atomic::AtomicBool,
    /// Restricts the requested sync to one platform (None = all).
    pub sync_only: Mutex<Option<Platform>>,
    /// Stops the sync in progress.
    pub(crate) sync_cancel: Mutex<Option<Cancel>>,
    pub classifier: Arc<Mutex<Option<Analyzer>>>,
    /// Last time the models were needed: they are unloaded after a while without work.
    pub classifier_used: Mutex<std::time::Instant>,
    /// A re-analysis / re-sort pass is running.
    pub resort_running: std::sync::atomic::AtomicBool,
    /// A re-analysis of every file is running or waiting.
    pub(crate) resort_all: std::sync::atomic::AtomicBool,
    /// Passes that apply changed folders, running or waiting.
    pub(crate) placing: std::sync::atomic::AtomicU32,
    /// Stops the pass in progress, when it may be stopped.
    pub(crate) sorting_cancel: Mutex<Option<Cancel>>,
    /// Stops the moving of files in progress; what is to be moved after it: files of one
    /// service or all.
    pub(crate) moving: Mutex<Option<(Cancel, Option<Option<Platform>>)>>,
    /// More components are needed than the download in progress brings.
    pub(crate) install_more: std::sync::atomic::AtomicBool,
    pub(crate) reading: crate::reading::State,
    pub(crate) looking: crate::looking::State,
    pub(crate) words: crate::words::State,
    pub account_errors: Mutex<HashMap<Platform, String>>,
    pub(crate) callback: crate::callback::Receiver,
    pub login_running: Mutex<Option<Platform>>,
    pub(crate) folders: crate::folders::Folders,
    /// Held by a sync from its start to its end.
    pub(crate) syncing: tokio::sync::Mutex<()>,
    pub(crate) changing_plugins: tokio::sync::Mutex<()>,
    pub(crate) updates: crate::updates::Updates,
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
        // before the settings: they take their defaults from the services
        likes_plugins::start();
        let mut settings = Settings::load().unwrap_or_else(|e| {
            tracing::error!("settings unreadable, using defaults: {e:#}");
            Settings::default()
        });
        likes_core::i18n::apply(settings.language);
        let db_file = likes_core::paths::db_file()?;
        let mut db = Db::open(&db_file)?;
        db.set_tag_threshold(settings.classifier.tag_threshold);
        db.set_homes(&settings.homes())?;
        let mut db_reader = Db::open_reader(&db_file)?;
        db_reader.set_tag_threshold(settings.classifier.tag_threshold);
        let secrets = SecretStore::default_location()?;
        if settings.onboarding && !likes_core::paths::config_file()?.exists() {
            // no settings were ever saved: a new installation, or one used as it was
            let signed_in = Platform::all()
                .any(|p| secrets.get(p, settings.platform(p).mode).ok().flatten().is_some());
            if signed_in || db.stats(&settings.homes()).is_ok_and(|s| s.total_files > 0) {
                settings.onboarding = false;
            } else if let Err(e) = settings.save() {
                // remembered from the start: signing in must not end the first-run steps
                tracing::warn!("settings not saved: {e:#}");
            }
        }
        // the program was closed before a sign-in by another way had ended
        for p in Platform::all() {
            if let Some(way) = crate::accounts::way_back(&settings, &secrets, p) {
                settings.platform_mut(p).mode = way;
                if let Err(e) = settings.save() {
                    tracing::warn!("settings not saved: {e:#}");
                }
            }
        }
        let last_sync = db.last_finished_run().ok().flatten();
        let (events, _) = broadcast::channel(256);
        let components = crate::components::inventory(&settings);
        Ok(Arc::new(Self {
            mode,
            settings: Mutex::new(settings),
            db: Arc::new(Mutex::new(db)),
            db_reader: Arc::new(Mutex::new(db_reader)),
            secrets,
            events,
            status: Mutex::new(DaemonStatus {
                browser_login: None,
                version: env!("CARGO_PKG_VERSION").to_string(),
                phase: SyncPhase::Idle,
                sync_cancelling: false,
                current_source: None,
                progress_done: 0,
                progress_total: 0,
                progress_downloaded: 0,
                last_sync,
                next_sync: None,
                components: Some(components),
                classifier_ready: false,
                classifier_message: None,
                classifier_device: None,
                classifier_pixai: false,
                classifier_runtime: None,
                sorting_done: 0,
                sorting_total: 0,
                sorting_cancellable: false,
                sorting_cancelling: false,
                moving: None,
                adding: None,
                reading_done: 0,
                reading_total: 0,
                looking_done: 0,
                looking_total: 0,
                web: Default::default(),
                updates: Default::default(),
            }),
            wake: Notify::new(),
            sync_requested: Default::default(),
            sync_only: Mutex::new(None),
            sync_cancel: Mutex::new(None),
            resort_all: Default::default(),
            placing: Default::default(),
            sorting_cancel: Mutex::new(None),
            classifier: Arc::new(Mutex::new(None)),
            classifier_used: Mutex::new(std::time::Instant::now()),
            resort_running: Default::default(),
            moving: Mutex::new(None),
            install_more: Default::default(),
            reading: Default::default(),
            looking: Default::default(),
            words: Default::default(),
            account_errors: Mutex::new(HashMap::new()),
            callback: Default::default(),
            login_running: Mutex::new(None),
            folders: Default::default(),
            syncing: Default::default(),
            changing_plugins: Default::default(),
            updates: Default::default(),
            quit,
            restart,
        }))
    }

    /// Works with the database on a thread that may wait: for the lock and for the disk.
    pub async fn with_db<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Db) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || work(&mut db.lock().unwrap())).await?
    }

    /// Reads for the interface, without waiting for what is being written.
    pub async fn read_db<T: Send + 'static>(
        &self,
        read: impl FnOnce(&Db) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = self.db_reader.clone();
        tokio::task::spawn_blocking(move || db.lock().unwrap().snapshot(read)).await?
    }

    pub(crate) fn set_tag_threshold(&self, min: f32) {
        self.db.lock().unwrap().set_tag_threshold(min);
        self.db_reader.lock().unwrap().set_tag_threshold(min);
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
            && st.moving.is_none()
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
            LogLevel::Info => tracing::info!("{message}"),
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

    pub fn request_sync(&self) {
        *self.sync_only.lock().unwrap() = None;
        self.sync_requested.store(true, std::sync::atomic::Ordering::SeqCst);
        self.wake.notify_one();
    }

    pub fn request_platform_sync(&self, p: Platform) {
        {
            // a sync of all that is asked for already covers this one
            let mut only = self.sync_only.lock().unwrap();
            let asked = self.sync_requested.swap(true, std::sync::atomic::Ordering::SeqCst);
            *only = if asked && *only != Some(p) { None } else { Some(p) };
        }
        self.wake.notify_one();
    }

    pub fn set_account_error(&self, p: Platform, e: Option<String>) {
        let mut m = self.account_errors.lock().unwrap();
        match e {
            Some(e) => m.insert(p, e),
            None => m.remove(&p),
        };
        drop(m);
        self.emit(Event::SourcesChanged);
    }

    pub fn sources(&self) -> Vec<SourceStatus> {
        let settings = self.settings();
        let errors = self.account_errors.lock().unwrap().clone();
        Platform::all()
            .map(|p| {
                let mode = settings.platform(p).mode;
                let cred = self.secrets.get(p, mode).ok().flatten();
                let ways = p.service().sign_in.iter().map(SignIn::mode);
                let kept = |way: &_| self.secrets.get(p, *way).is_ok_and(|c| c.is_some());
                SourceStatus {
                    signed_in: ways.filter(kept).collect(),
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
