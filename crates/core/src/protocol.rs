//! Messages between the daemon and its clients (the window over IPC, the browser
//! over the web API, which maps its routes onto them).

use crate::config::Settings;
use crate::model::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // one message per call; boxing buys nothing
pub enum Request {
    Ping,
    Status,
    SyncNow,
    /// Sync a single platform.
    SyncPlatform {
        platform: Platform,
    },
    /// Stop the sync in progress; what is left stays in the queue. Nothing to stop is
    /// not an error, here and in `CancelSorting`.
    CancelSync,
    Accounts,
    /// Start interactive login: the daemon opens a browser window (cookie mode)
    /// or the system browser (OAuth mode).
    /// `link`: a Reddit one-time sign-in link to open instead of the login page.
    StartLogin {
        platform: Platform,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
    },
    /// The keys of an app that has a secret. Desktop IPC only. Never include the secret
    /// in Settings.
    StartOAuthLogin {
        platform: Platform,
        client_id: String,
        client_secret: String,
    },
    Logout {
        platform: Platform,
    },
    /// Sign in with session cookies copied from a browser (servers without a
    /// screen); checked with the service before they are kept.
    SignInWithCookies {
        platform: Platform,
        cookies: std::collections::BTreeMap<String, String>,
    },
    /// Bluesky: exchange an app password for a session. The password is not kept.
    SignInWithAppPassword {
        platform: Platform,
        identifier: String,
        password: String,
    },
    Stats,
    RecentMedia {
        limit: usize,
    },
    RecentRuns {
        limit: usize,
    },
    GetSettings,
    SetSettings {
        settings: Settings,
    },
    RetryFailed,
    /// Re-analyze every stored file and sort it again.
    Reclassify,
    /// Stop the analysis of stored files after the file in progress.
    CancelSorting,
    /// None installs all missing components for the current configuration.
    DownloadComponents {
        component: Option<Component>,
    },
    /// Stored files matching tags / folder.
    Search {
        query: MediaQuery,
    },
    /// Show this copy of a picture in the library instead of the current one.
    /// Answers with its record.
    ShowCopy {
        id: i64,
    },
    /// Give every copy of this picture its own card, for good.
    SeparateCopies {
        id: i64,
    },
    /// Most used characters, fandoms or content tags.
    TopTags {
        #[serde(default)]
        kind: Option<TagKind>,
        limit: usize,
    },
    /// Password for the library in a browser; None removes it (and signs everyone out).
    SetWebPassword {
        password: Option<String>,
    },
    /// Tokens for scripts and other programs (web API).
    ApiTokens,
    CreateApiToken {
        name: String,
        read_only: bool,
    },
    RevokeApiToken {
        id: String,
    },
    Subscribe,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Response {
    Ok,
    Pong {
        version: String,
    },
    Error {
        message: String,
    },
    Status(DaemonStatus),
    Accounts(Vec<AccountStatus>),
    Stats(StorageStats),
    Media(Vec<MediaRecord>),
    Runs(Vec<SyncRun>),
    Settings(Settings),
    Search(SearchResult),
    Tags(Vec<TagCount>),
    ApiTokens(Vec<ApiTokenInfo>),
    /// The token itself is in this answer only.
    ApiTokenCreated {
        token: String,
        info: ApiTokenInfo,
    },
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
    Log {
        level: LogLevel,
        message: String,
    },
    /// The user quit the program (tray, `Shutdown`): the window closes too and does
    /// not start the background service again. Not sent on a restart.
    Quitting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}
