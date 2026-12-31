//! Messages between the daemon and its clients (the window over IPC, the browser
//! over the web API, which maps its routes onto them).

use crate::config::Settings;
use crate::model::*;
use crate::service::manifest::{Described, kept_title};
use crate::service::set_added;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

/// A browser of this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Browser {
    /// Stands for the browser in [`OpenIn`].
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// Where a sign-in through the official API goes on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenIn {
    /// The id of a [`Browser`].
    Browser(String),
    /// Nowhere: the user gets the link.
    Link,
}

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
    Sources,
    /// Start interactive login: the daemon opens a browser window (cookie mode)
    /// or the system browser (OAuth mode).
    /// `link`: a Reddit one-time sign-in link to open instead of the login page.
    StartLogin {
        platform: Platform,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
        /// Fail closed if settings have not caught up with a mode switch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_mode: Option<AuthMode>,
    },
    /// The keys of an app that has a secret. Desktop IPC only. Never include the secret
    /// in Settings.
    StartOAuthLogin {
        platform: Platform,
        client_id: String,
        client_secret: String,
    },
    /// The browsers of this computer. Desktop IPC only.
    Browsers,
    /// Desktop IPC only. Sign in through the official API in a place the user picked.
    BrowserOAuth {
        platform: Platform,
        client_secret: Option<String>,
        open: OpenIn,
    },
    CancelBrowserOAuth {
        platform: Platform,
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
    /// The files of the storage folder `old` are in `new` now. Moves no files, and changes
    /// nothing when they are not there.
    MoveFolder {
        old: String,
        new: String,
    },
    /// What it would take to give a service this folder. `platform`: None for the folder
    /// of all services; `path`: None to use that one.
    PlanFolder {
        platform: Option<Platform>,
        path: Option<String>,
    },
    /// Give a service a folder of its own, take it away, or change the one of all
    /// services. `move_files`: bring the files there, too.
    SetFolder {
        platform: Option<Platform>,
        path: Option<String>,
        move_files: bool,
    },
    /// Bring files to the folder they belong in: of one service or all.
    MoveFiles {
        platform: Option<Platform>,
    },
    /// Stop that after the file in progress.
    CancelMoving,
    /// The folders of the user whose pictures are in the library.
    LocalFolders,
    /// What a folder has. Changes nothing.
    PlanLocalFolder {
        path: String,
    },
    /// Add the pictures of a folder. They stay where they are. `skipped`: what to leave
    /// out, as in [`LocalFolder`].
    AddLocalFolder {
        path: String,
        #[serde(default)]
        skipped: Vec<String>,
    },
    /// Leave out other subfolders.
    SetLocalSkipped {
        id: i64,
        skipped: Vec<String>,
    },
    /// The folder is at another place now.
    MoveLocalFolder {
        id: i64,
        path: String,
    },
    /// Take the folder out of the library. Its files stay on the disk.
    RemoveLocalFolder {
        id: i64,
    },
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
    /// The plugins, and the services left of removed ones.
    Plugins,
    /// Looks at a plugin's file without installing it. Answers with a [`PluginCheck`].
    CheckPlugin {
        package: Package,
    },
    /// Installs a plugin, or puts it in place of the one with the same id.
    InstallPlugin {
        package: Package,
    },
    /// `name`: the one in [`PluginInfo`].
    SetPluginEnabled {
        name: String,
        enabled: bool,
    },
    /// Removes a plugin with the sign-in and the settings of its service. Files stay.
    RemovePlugin {
        name: String,
    },
    /// Do not list a service that is left without its plugin.
    HideRemovedPlugin {
        platform: Platform,
    },
    /// Look for a new version of the program now. The result is in the status.
    CheckUpdates,
    /// Download the new version and restart with it, once nothing else is being done.
    InstallUpdate,
    /// Until the program starts to restart.
    CancelUpdate,
    /// What is new in the versions after this one; right after an update, in this one.
    ReleaseNotes,
    /// Put away the message about the new version, or about the update that was made.
    HideUpdate,
    Subscribe,
    Shutdown,
}

/// A plugin's .zip; base64 in JSON.
#[derive(Clone, PartialEq, Eq)]
pub struct Package(pub Vec<u8>);

impl Package {
    /// Most bytes in the file.
    pub const MAX: usize = 32 << 20;
}

impl std::fmt::Debug for Package {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Package({} bytes)", self.0.len())
    }
}

impl Serialize for Package {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Package {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = std::borrow::Cow::<str>::deserialize(d)?;
        STANDARD.decode(text.as_bytes()).map(Self).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginList {
    pub plugins: Vec<PluginInfo>,
    pub removed: Vec<RemovedPlugin>,
}

/// An installed plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginInfo {
    /// Its folder; usually the same as `id`.
    pub name: String,
    /// None when the id is not usable or another plugin has it.
    pub id: Option<Platform>,
    pub title: String,
    pub version: String,
    pub hosts: Vec<String>,
    pub state: PluginState,
    /// Everything to show its service with; None when the plugin cannot work.
    pub described: Option<Described>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", content = "reason", rename_all = "snake_case")]
pub enum PluginState {
    On,
    Off,
    /// Made for another version of the contract.
    OtherVersion,
    /// For the author of the plugin.
    Broken(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemovedPlugin {
    pub id: Platform,
    pub title: String,
    /// The user does not want to see it among the accounts.
    #[serde(default)]
    pub hidden: bool,
}

/// What a plugin's file has in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCheck {
    Good {
        described: Box<Described>,
        /// The version and the hosts of the plugin it would replace.
        installed: Option<(String, Vec<String>)>,
    },
    /// What is wrong, for the author of the plugin.
    Bad(String),
}

impl PluginList {
    /// Makes these the services of the program, besides the built-in ones.
    pub fn apply(&self) {
        let services = |state: PluginState| {
            self.plugins
                .iter()
                .filter(|p| p.state == state)
                .filter_map(|p| p.described.as_ref()?.service().ok())
                .collect()
        };
        let broken = self.plugins.iter().filter_map(|p| Some((p.id?, p.title.as_str())));
        let gone = self
            .removed
            .iter()
            .map(|r| (r.id, r.title.as_str()))
            .chain(broken)
            .map(|(id, title)| (id, kept_title(title)))
            .collect();
        set_added(services(PluginState::On), services(PluginState::Off), gone);
    }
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
    Sources(Vec<SourceStatus>),
    Browsers(Vec<Browser>),
    /// The answer to [`OpenIn::Link`]. Read by the desktop window only. Never publish in
    /// the event stream.
    BrowserOAuth {
        url: String,
    },
    Stats(StorageStats),
    FolderPlan(FolderPlan),
    LocalFolders(Vec<LocalFolder>),
    LocalPlan(LocalPlan),
    Media(Vec<MediaRecord>),
    Runs(Vec<SyncRun>),
    Settings(Settings),
    Search(SearchResult),
    Tags(Vec<TagCount>),
    Plugins(PluginList),
    PluginCheck(PluginCheck),
    /// The newest first.
    ReleaseNotes(Vec<ReleaseNotes>),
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
#[allow(clippy::large_enum_variant)] // as in `Request`
pub enum Event {
    Status(DaemonStatus),
    MediaSaved(MediaRecord),
    SyncFinished(SyncRun),
    SourcesChanged,
    /// A plugin was installed, removed, switched on or off.
    PluginsChanged,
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
