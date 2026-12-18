use likes_core::config::Settings;
use likes_core::model::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // one message per call; boxing buys nothing
pub enum Request {
    Ping,
    Status,
    SyncNow,
    /// Sync a single platform.
    SyncPlatform { platform: Platform },
    Accounts,
    /// Start interactive login: the daemon opens a browser window (cookie mode)
    /// or the system browser (OAuth mode).
    /// `link`: a Reddit one-time sign-in link to open instead of the login page.
    StartLogin {
        platform: Platform,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
    },
    Logout { platform: Platform },
    Stats,
    RecentMedia { limit: usize },
    RecentRuns { limit: usize },
    GetSettings,
    SetSettings { settings: Settings },
    RetryFailed,
    /// Re-analyze every stored file and sort it again.
    Reclassify,
    /// Stored files matching tags / folder.
    Search { query: MediaQuery },
    /// Most used characters, fandoms or content tags.
    TopTags {
        #[serde(default)]
        kind: Option<TagKind>,
        limit: usize,
    },
    /// Password for the library in a browser; None removes it (and signs everyone out).
    SetWebPassword { password: Option<String> },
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
    Search(SearchResult),
    Tags(Vec<TagCount>),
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
