use likes_core::config::Settings;
use likes_core::model::*;
use likes_core::secrets::Credential;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Status,
    SyncNow,
    Accounts,
    /// Start interactive login: the daemon opens a browser window (cookie mode)
    /// or the system browser (OAuth mode).
    StartLogin { platform: Platform },
    /// Sent by the login helper after a successful login.
    SaveCredential { platform: Platform, mode: AuthMode, credential: Credential },
    Logout { platform: Platform },
    Stats,
    RecentMedia { limit: usize },
    RecentRuns { limit: usize },
    GetSettings,
    SetSettings { settings: Settings },
    RetryFailed,
    Reclassify,
    Subscribe,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Response {
    Ok,
    Pong { version: String },
    Error { message: String },
    Status(DaemonStatus),
    Accounts(Vec<AccountStatus>),
    Stats(StorageStats),
    Media(Vec<MediaRecord>),
    Runs(Vec<SyncRun>),
    Settings(Settings),
    Event(Event),
}

impl Response {
    pub fn error(e: impl std::fmt::Display) -> Self {
        Response::Error { message: e.to_string() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Event {
    Status(DaemonStatus),
    MediaSaved(MediaRecord),
    SyncFinished(SyncRun),
    AccountsChanged,
    SettingsChanged,
    Log { level: LogLevel, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}
