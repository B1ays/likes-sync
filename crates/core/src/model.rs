use crate::id::Id;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A service posts come from. What the program knows about it is in
/// [`crate::service`]; files of a service it no longer knows keep their name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Platform(Id);

/// A feed of "liked" posts on a platform.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Source(Id);

/// The built-in services and feeds, by name: for the code of one service and for tests.
/// Everything else goes through [`Platform::all`] and [`Source::all`].
impl Platform {
    pub const REDDIT: Platform = Platform(Id::literal("reddit"));
    pub const X: Platform = Platform(Id::literal("x"));
    pub const TUMBLR: Platform = Platform(Id::literal("tumblr"));
    pub const BLUESKY: Platform = Platform(Id::literal("bluesky"));
    pub const PIXIV: Platform = Platform(Id::literal("pixiv"));
    /// Folders of this computer. Not a service: it is not in [`Platform::all`], and its
    /// files belong to the user. The program only reads them.
    pub const LOCAL: Platform = Platform(Id::literal("local"));
}

impl Source {
    pub const REDDIT_UPVOTED: Source = Source(Id::literal("reddit_upvoted"));
    pub const REDDIT_SAVED: Source = Source(Id::literal("reddit_saved"));
    pub const X_LIKES: Source = Source(Id::literal("x_likes"));
    pub const X_BOOKMARKS: Source = Source(Id::literal("x_bookmarks"));
    pub const TUMBLR_LIKES: Source = Source(Id::literal("tumblr_likes"));
    pub const BLUESKY_LIKES: Source = Source(Id::literal("bluesky_likes"));
    pub const BLUESKY_BOOKMARKS: Source = Source(Id::literal("bluesky_bookmarks"));
    pub const PIXIV_BOOKMARKS: Source = Source(Id::literal("pixiv_bookmarks"));
    pub const PIXIV_PRIVATE_BOOKMARKS: Source = Source(Id::literal("pixiv_private_bookmarks"));
    pub const LOCAL_FOLDERS: Source = Source(Id::literal("local_folders"));
}

impl Platform {
    /// For the names written in the program: a bad one does not compile.
    pub const fn literal(s: &str) -> Self {
        Platform(Id::literal(s))
    }

    /// A name read from the database or a file: kept as it is, known or not.
    pub fn stored(s: &str) -> Option<Self> {
        Id::new(s).map(Platform)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Source {
    /// For the names written in the program: a bad one does not compile.
    pub const fn literal(s: &str) -> Self {
        Source(Id::literal(s))
    }

    /// A name read from the database or a file: kept as it is, known or not.
    pub fn stored(s: &str) -> Option<Self> {
        Id::new(s).map(Source)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for Platform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

#[cfg(feature = "native")]
impl rusqlite::types::FromSql for Platform {
    fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        Platform::stored(v.as_str()?).ok_or(rusqlite::types::FromSqlError::InvalidType)
    }
}

#[cfg(feature = "native")]
impl rusqlite::types::FromSql for Source {
    fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        Source::stored(v.as_str()?).ok_or(rusqlite::types::FromSqlError::InvalidType)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    /// Official API with a token (OAuth; Bluesky: an app password).
    OAuth,
    /// Browser session cookies captured from a WebView2 login.
    #[default]
    Cookie,
}

/// A post that contains media, as returned by a provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Post {
    pub platform: Platform,
    pub id: String,
    pub author: String,
    pub title: String,
    pub permalink: String,
    pub created_at: Option<DateTime<Utc>>,
    /// Reddit subreddit, X: none.
    pub community: Option<String>,
    pub nsfw: bool,
    pub media: Vec<MediaRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRef {
    pub url: String,
    pub kind: MediaKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Gif,
    Video,
}

/// Account info visible to the UI (no secrets).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceStatus {
    pub platform: Platform,
    pub mode: AuthMode,
    pub connected: bool,
    pub username: Option<String>,
    pub last_error: Option<String>,
    /// Every way with a sign-in kept, the chosen one or not.
    #[serde(default)]
    pub signed_in: Vec<AuthMode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncPhase {
    Idle,
    Fetching,
    Downloading,
    Classifying,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Component {
    Siglip,
    /// Picks the folder by what SigLIP sees. Comes with the program, there is no download.
    Folders,
    /// The other half of SigLIP: finds pictures by words. Only on request.
    SiglipText,
    Tagger,
    Ocr,
    Runtime,
    DirectMl,
    /// Finds tags better than `Tagger`, only on a graphics card with enough memory.
    Pixai,
    /// Runs the taggers in place of DirectML on NVIDIA RTX 30 and newer.
    TensorRt,
}

/// What the graphics card of this computer is good for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Card {
    /// Enough memory for PixAI.
    pub pixai: bool,
    /// TensorRT RTX works on it.
    pub tensor_rt: bool,
}

impl Component {
    /// In the order they are shown: the models, then what runs them.
    pub const ALL: [Self; 9] = [
        Self::Siglip,
        Self::Folders,
        Self::SiglipText,
        Self::Tagger,
        Self::Pixai,
        Self::Ocr,
        Self::Runtime,
        Self::DirectMl,
        Self::TensorRt,
    ];

    /// Runs the models and is not one itself.
    pub fn is_runtime(self) -> bool {
        matches!(self, Self::Runtime | Self::DirectMl | Self::TensorRt)
    }
}

/// How much the program finds out about pictures with its models.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiLevel {
    /// Files are only downloaded: no folders, no tags, no components.
    None,
    /// SigLIP picks the folder by the look of a picture.
    Basic,
    /// Everything: folders, characters, tags and the text on pictures.
    #[default]
    Full,
}

impl AiLevel {
    /// What has to be installed; `card`: also for running on this graphics card.
    pub fn components(self, card: Option<Card>) -> Vec<Component> {
        let mut list = match self {
            Self::None => return Vec::new(),
            Self::Basic => vec![Component::Siglip, Component::Folders, Component::Runtime],
            Self::Full => vec![
                Component::Siglip,
                Component::Folders,
                Component::Tagger,
                Component::Ocr,
                Component::Runtime,
            ],
        };
        if let Some(card) = card {
            list.push(Component::DirectMl);
            // both are for tags
            if card.tensor_rt && self == Self::Full {
                list.push(Component::TensorRt);
            }
            if card.pixai && self == Self::Full {
                list.push(Component::Pixai);
            }
        }
        list
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ComponentStatus {
    pub installed: Vec<Component>,
    /// Bytes on the disk of every installed one.
    #[serde(default)]
    pub sizes: BTreeMap<Component, u64>,
    /// Bytes of the models TensorRT RTX has made for the graphics card, 0 if there are none.
    #[serde(default)]
    pub prepared_size: u64,
    /// What the chosen AI features and the graphics card setting need.
    #[serde(default)]
    pub required: Vec<Component>,
    pub gpu_required: bool,
    /// The graphics card has enough memory for PixAI, whether the settings use it or not.
    #[serde(default)]
    pub pixai_fits: bool,
    /// TensorRT RTX works on the graphics card, whether the settings use it or not.
    #[serde(default)]
    pub tensor_rt_fits: bool,
    pub download: Option<ComponentDownload>,
    pub error: Option<String>,
}

impl ComponentStatus {
    pub fn card(&self) -> Card {
        Card { pixai: self.pixai_fits, tensor_rt: self.tensor_rt_fits }
    }

    /// Bytes on the disk of everything, also of what the settings do not use now.
    pub fn total_size(&self) -> u64 {
        self.sizes.values().sum::<u64>() + self.prepared_size
    }

    /// What is to be downloaded.
    pub fn missing(&self) -> impl Iterator<Item = Component> + '_ {
        let lost = |c: &Component| !self.installed.contains(c) && *c != Component::Folders;
        self.required.iter().copied().filter(lost)
    }

    /// The file of the classifier of folders is not where the program was unpacked, or damaged.
    pub fn folders_lost(&self) -> bool {
        self.required.contains(&Component::Folders) && !self.installed.contains(&Component::Folders)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentDownload {
    pub component: Component,
    pub file: String,
    pub done: u64,
    pub total: Option<u64>,
}

/// A sign-in that goes on in a browser of this computer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserLogin {
    pub platform: Platform,
    /// The browser the user picked; none for the default one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    /// The user took the link to open it themselves.
    #[serde(default)]
    pub link: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatus {
    /// A sign-in waits for the user's browser. No URL or state here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_login: Option<BrowserLogin>,
    #[serde(default)]
    pub components: Option<ComponentStatus>,
    pub version: String,
    pub phase: SyncPhase,
    /// The sync was told to stop and is finishing the files it is sorting.
    #[serde(default)]
    pub sync_cancelling: bool,
    pub current_source: Option<Source>,
    pub progress_done: u64,
    pub progress_total: u64,
    /// Files of the total that are downloaded, sorted or not; `progress_done` are finished.
    #[serde(default)]
    pub progress_downloaded: u64,
    pub last_sync: Option<DateTime<Utc>>,
    pub next_sync: Option<DateTime<Utc>>,
    pub classifier_ready: bool,
    pub classifier_message: Option<String>,
    /// What the models run on, e.g. the name of the graphics card or "CPU".
    #[serde(default)]
    pub classifier_device: Option<String>,
    /// PixAI finds the tags, not WD Tagger.
    #[serde(default)]
    pub classifier_pixai: bool,
    /// What runs the loaded models: TensorRT RTX, if it finds the tags, DirectML or
    /// ONNX Runtime on the processor.
    #[serde(default)]
    pub classifier_runtime: Option<Component>,
    /// Progress of a pass over stored files (analysis, re-sort), separate from the sync.
    #[serde(default)]
    pub sorting_done: u64,
    #[serde(default)]
    pub sorting_total: u64,
    /// The pass may be stopped: it analyses files rather than applies changed settings.
    #[serde(default)]
    pub sorting_cancellable: bool,
    /// The pass was told to stop and is finishing a file.
    #[serde(default)]
    pub sorting_cancelling: bool,
    /// Files are being moved to the folder they belong in.
    #[serde(default)]
    pub moving: Option<MovingFiles>,
    /// New files of a local folder are being added; a part of the sync.
    #[serde(default)]
    pub adding: Option<AddingFiles>,
    /// Progress of reading the text of pictures; the total is 0 when nothing is being read.
    #[serde(default)]
    pub reading_done: u64,
    #[serde(default)]
    pub reading_total: u64,
    /// Pictures that can be found as similar, while the others are being prepared for it;
    /// the total is 0 when nothing is.
    #[serde(default)]
    pub looking_done: u64,
    #[serde(default)]
    pub looking_total: u64,
    /// The library in a browser (experimental).
    #[serde(default)]
    pub web: WebStatus,
    /// New versions of the program.
    #[serde(default)]
    pub updates: UpdateStatus,
}

/// What is known about new versions of the program.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateStatus {
    /// The last time the list of versions was read.
    pub checked_at: Option<DateTime<Utc>>,
    pub checking: bool,
    /// The last attempt gave nothing; `checked_at` is of an earlier one.
    pub failed: bool,
    /// The newest version, when it is newer than this one.
    pub release: Option<NewRelease>,
    /// The user has put the message about `release` away.
    pub hidden: bool,
    /// The program was updated, and the user has not put the message about it away.
    pub updated: bool,
    pub way: UpdateWay,
    /// An update is being installed.
    pub step: Option<UpdateStep>,
    /// The last update did not work out.
    pub failure: Option<UpdateFailure>,
}

/// How far the installation of an update has got.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpdateStep {
    Downloading {
        done: u64,
        total: u64,
    },
    Preparing,
    /// Until the sync and other work end.
    Waiting,
    Restarting,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateFailure {
    pub version: String,
    pub why: UpdateTrouble,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateTrouble {
    Download,
    /// The package is not what the author signed.
    Signature,
    /// The files could not be unpacked or replaced.
    Files,
    /// The new version did not start, and the old one is back.
    Start,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewRelease {
    pub version: String,
    pub published: Option<DateTime<Utc>>,
    /// Bytes of the package for this system.
    pub size: Option<u64>,
    /// Its page.
    pub url: String,
}

/// How this copy of the program is updated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateWay {
    /// The user downloads the new files.
    #[default]
    Download,
    /// The program does it by itself when told to.
    Install,
    /// It was installed from a .deb.
    Package,
    /// It runs in a container.
    Image,
}

/// What is new in a version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReleaseNotes {
    pub version: String,
    pub published: Option<DateTime<Utc>>,
    /// Markdown.
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WebStatus {
    pub running: bool,
    /// Addresses to open, this computer's first.
    pub urls: Vec<String>,
    pub password_set: bool,
    pub error: Option<String>,
}

/// An API token as listed: never the token itself, which is shown once when made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiTokenInfo {
    pub id: String,
    pub name: String,
    /// Can only read: no syncs, sign-ins or settings changes.
    pub read_only: bool,
    pub created: DateTime<Utc>,
    /// Since the program started (not kept across restarts).
    pub last_used: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaRecord {
    pub id: i64,
    pub platform: Platform,
    pub source: Source,
    pub post_id: String,
    pub author: String,
    pub title: String,
    pub url: String,
    pub path: Option<String>,
    pub category: Option<String>,
    pub score: Option<f32>,
    pub size: Option<u64>,
    pub status: MediaStatus,
    pub error: Option<String>,
    pub downloaded_at: Option<DateTime<Utc>>,
    /// Characters, fandoms and content tags above the display threshold, best first.
    #[serde(default)]
    pub tags: Vec<MediaTag>,
    /// Subreddit for Reddit posts.
    #[serde(default)]
    pub community: Option<String>,
    #[serde(default)]
    pub permalink: Option<String>,
    /// Size in pixels; empty until the picture has been compared with the others.
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// Every post this picture came from, this file first. Empty when there is only one.
    #[serde(default)]
    pub copies: Vec<MediaCopy>,
    /// Text read from the picture, a block per line. Empty when there is none or it has
    /// not been read yet.
    #[serde(default)]
    pub text: Option<String>,
    /// Among similar pictures: other versions of this one, almost the same.
    #[serde(default)]
    pub variants: Vec<MediaRecord>,
}

/// One of several copies of a picture shown as one card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaCopy {
    pub id: i64,
    pub platform: Platform,
    pub source: Source,
    pub author: String,
    pub community: Option<String>,
    pub permalink: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size: Option<u64>,
    /// The library shows this one.
    pub shown: bool,
    /// The same file as another copy: it is not stored a second time.
    pub exact: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaStatus {
    Pending,
    Done,
    Duplicate,
    Skipped,
    Failed,
}

impl MediaStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaStatus::Pending => "pending",
            MediaStatus::Done => "done",
            MediaStatus::Duplicate => "duplicate",
            MediaStatus::Skipped => "skipped",
            MediaStatus::Failed => "failed",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "done" => MediaStatus::Done,
            "duplicate" => MediaStatus::Duplicate,
            "skipped" => MediaStatus::Skipped,
            "failed" => MediaStatus::Failed,
            _ => MediaStatus::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncRun {
    pub id: i64,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub trigger: String,
    pub new_posts: u64,
    pub new_files: u64,
    pub errors: u64,
    /// `SyncRun::CANCELLED` when the user stopped it.
    pub message: Option<String>,
}

impl SyncRun {
    pub const CANCELLED: &str = "cancelled";
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CountBytes {
    pub key: String,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StorageStats {
    pub total_files: u64,
    pub total_bytes: u64,
    pub duplicates: u64,
    pub failed: u64,
    pub pending: u64,
    pub by_category: Vec<CountBytes>,
    pub by_source: Vec<CountBytes>,
    /// Files per day for the last 30 days, key = YYYY-MM-DD.
    pub by_day: Vec<CountBytes>,
    pub storage_root: String,
    /// The folders with files: more than one after the storage folder was changed.
    #[serde(default)]
    pub folders: Vec<StorageFolder>,
    /// Files outside the folder they belong in, if there are any.
    #[serde(default)]
    pub misplaced: Vec<Misplaced>,
    pub by_platform: Vec<PlatformSummary>,
    /// Distinct characters and fandoms among stored files.
    #[serde(default)]
    pub characters: u64,
    #[serde(default)]
    pub fandoms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StorageFolder {
    pub path: String,
    /// Stored files in it.
    pub files: u64,
    /// False: its files are not there, moved or on a drive that is not connected.
    pub present: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Misplaced {
    /// A service with a folder of its own; None: all files.
    pub platform: Option<Platform>,
    pub files: u64,
    pub bytes: u64,
}

/// What choosing a folder would move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderPlan {
    pub path: String,
    pub files: u64,
    pub bytes: u64,
    /// Files of these that other folders have too: they are stored in both.
    pub copies: u64,
    /// Free space where the folder is, when it is known.
    pub free: Option<u64>,
}

/// Files on the way to their folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovingFiles {
    /// The service they are moved for; None: all.
    pub platform: Option<Platform>,
    pub done: u64,
    pub total: u64,
    /// Told to stop.
    pub cancelling: bool,
}

/// A folder of the user whose pictures are in the library. They stay where they are and
/// are never changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalFolder {
    pub id: i64,
    pub path: String,
    pub files: u64,
    pub bytes: u64,
    /// What is left out, see [`left_out`].
    pub skipped: Vec<String>,
    /// False: it is not there now, or its drive is not connected.
    pub present: bool,
    pub checked_at: Option<DateTime<Utc>>,
}

/// Stands among the skipped subfolders for the files that lie in the folder itself.
pub const OWN_FILES: &str = ".";

/// Whether a file of a local folder is left out. `path` is inside the folder, with `/`;
/// `skipped` has subfolders written the same way, and [`OWN_FILES`].
pub fn left_out(skipped: &[String], path: &str) -> bool {
    skipped.iter().any(|s| match path.strip_prefix(s.as_str()) {
        Some(rest) => rest.starts_with('/'),
        None => s == OWN_FILES && !path.contains('/'),
    })
}

/// What a folder has, before its pictures are added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalPlan {
    pub path: String,
    /// The folder itself ([`OWN_FILES`]) and its subfolders with pictures, by name.
    pub parts: Vec<CountBytes>,
}

/// Progress of adding the files of a local folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AddingFiles {
    pub folder: i64,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlatformSummary {
    pub platform: Platform,
    pub files: u64,
    pub bytes: u64,
    /// Pictures the library shows for this service: copies count once.
    #[serde(default)]
    pub pictures: u64,
    pub last_download: Option<DateTime<Utc>>,
}

/// Folder a file is sorted into. The key is stored in the database; the folder
/// name on disk comes from the settings and can be renamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderKind {
    Art,
    Comics,
    Memes,
    Photos,
    Screenshots,
    Other,
}

impl FolderKind {
    pub const ALL: [FolderKind; 6] = [
        FolderKind::Art,
        FolderKind::Comics,
        FolderKind::Memes,
        FolderKind::Photos,
        FolderKind::Screenshots,
        FolderKind::Other,
    ];

    pub fn key(self) -> &'static str {
        match self {
            FolderKind::Art => "art",
            FolderKind::Comics => "comics",
            FolderKind::Memes => "memes",
            FolderKind::Photos => "photos",
            FolderKind::Screenshots => "screenshots",
            FolderKind::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        FolderKind::ALL.into_iter().find(|f| f.key() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagKind {
    Character,
    Fandom,
    General,
}

impl TagKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TagKind::Character => "character",
            TagKind::Fandom => "fandom",
            TagKind::General => "general",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "character" => Some(TagKind::Character),
            "fandom" => Some(TagKind::Fandom),
            "general" => Some(TagKind::General),
            _ => None,
        }
    }
}

/// A tag attached to a stored file, as shown to the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaTag {
    pub kind: TagKind,
    /// Display name, e.g. "White Rabbit", "Looking Glass", "rain".
    pub name: String,
    pub score: f32,
}

/// A tag produced by image analysis, ready to be stored.
#[derive(Debug, Clone, PartialEq)]
pub struct NewTag {
    pub kind: TagKind,
    /// Stable key: the tagger's own name ("white_rabbit_(looking_glass)") or a derived one.
    pub key: String,
    pub name: String,
    /// Fandom display name, for characters.
    pub fandom: Option<String>,
    pub score: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagCount {
    pub kind: TagKind,
    pub name: String,
    pub files: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagRef {
    pub kind: TagKind,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaQuery {
    /// Every tag must match.
    pub tags: Vec<TagRef>,
    /// Every phrase must be in the text on the picture.
    pub text: Vec<String>,
    pub folder: Option<FolderKind>,
    /// Single-service filter used by older clients.
    pub platform: Option<Platform>,
    /// Match any selected service. An empty list leaves the service unrestricted.
    pub platforms: Vec<Platform>,
    pub oldest_first: bool,
    /// Only pictures like this file, the closest first.
    pub similar_to: Option<i64>,
    /// Only pictures that look like these words, the closest first. `similar_to` goes before it.
    pub description: Option<String>,
    /// Similar or described pictures by date, as the others.
    pub by_date: bool,
    pub limit: usize,
    pub offset: usize,
}

impl Default for MediaQuery {
    fn default() -> Self {
        Self {
            tags: Vec::new(),
            text: Vec::new(),
            folder: None,
            platform: None,
            platforms: Vec::new(),
            oldest_first: false,
            similar_to: None,
            description: None,
            by_date: false,
            limit: 60,
            offset: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    pub total: u64,
    pub items: Vec<MediaRecord>,
    /// Given when similar or described pictures were asked for.
    #[serde(default)]
    pub similar: Option<SimilarFacets>,
    /// Tags of the library that mean the same as the description, the closest first.
    #[serde(default)]
    pub suggested: Vec<TagCount>,
}

/// What all the similar or described pictures have, whatever filters are chosen among them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SimilarFacets {
    /// Most used first.
    pub tags: Vec<TagCount>,
    pub platforms: Vec<PlatformCount>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlatformCount {
    pub platform: Platform,
    pub files: u64,
}
