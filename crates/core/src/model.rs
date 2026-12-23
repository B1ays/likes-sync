use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Reddit,
    X,
    Tumblr,
    Bluesky,
    Pixiv,
}

impl Platform {
    /// Must match the registered URI exactly, including the loopback host.
    pub fn oauth_redirect_uri(self) -> &'static str {
        match self {
            Platform::Tumblr => "http://localhost:65010/callback",
            Platform::Reddit | Platform::X | Platform::Bluesky | Platform::Pixiv => "http://127.0.0.1:65010/callback",
        }
    }

    pub const ALL: [Platform; 5] = [Platform::Reddit, Platform::X, Platform::Tumblr, Platform::Bluesky, Platform::Pixiv];

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Reddit => "reddit",
            Platform::X => "x",
            Platform::Tumblr => "tumblr",
            Platform::Bluesky => "bluesky",
            Platform::Pixiv => "pixiv",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "reddit" => Some(Platform::Reddit),
            "x" => Some(Platform::X),
            "tumblr" => Some(Platform::Tumblr),
            "bluesky" => Some(Platform::Bluesky),
            "pixiv" => Some(Platform::Pixiv),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Platform::Reddit => "Reddit",
            Platform::X => "X",
            Platform::Tumblr => "Tumblr",
            Platform::Bluesky => "Bluesky",
            Platform::Pixiv => "Pixiv",
        }
    }

    pub fn sources(self) -> &'static [Source] {
        match self {
            Platform::Reddit => &[Source::RedditUpvoted, Source::RedditSaved],
            Platform::X => &[Source::XLikes, Source::XBookmarks],
            Platform::Tumblr => &[Source::TumblrLikes],
            Platform::Bluesky => &[Source::BlueskyLikes, Source::BlueskyBookmarks],
            Platform::Pixiv => &[Source::PixivBookmarks, Source::PixivPrivateBookmarks],
        }
    }

    /// Cookies of the site that make up a signed-in session: the login window waits
    /// for them, the paste form and the API ask for them. Empty: no cookie sign-in.
    pub fn required_cookies(self) -> &'static [&'static str] {
        match self {
            Platform::Reddit => &["reddit_session"],
            // twid carries the account number that the likes request needs
            Platform::X => &["auth_token", "ct0", "twid"],
            Platform::Pixiv => &["PHPSESSID"],
            Platform::Tumblr | Platform::Bluesky => &[],
        }
    }
}

/// A feed of "liked" posts on a platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    RedditUpvoted,
    RedditSaved,
    XLikes,
    XBookmarks,
    TumblrLikes,
    BlueskyLikes,
    BlueskyBookmarks,
    PixivBookmarks,
    PixivPrivateBookmarks,
}

impl Source {
    pub const ALL: [Source; 9] = [
        Source::RedditUpvoted,
        Source::RedditSaved,
        Source::XLikes,
        Source::XBookmarks,
        Source::TumblrLikes,
        Source::BlueskyLikes,
        Source::BlueskyBookmarks,
        Source::PixivBookmarks,
        Source::PixivPrivateBookmarks,
    ];

    pub fn platform(self) -> Platform {
        match self {
            Source::RedditUpvoted | Source::RedditSaved => Platform::Reddit,
            Source::XLikes | Source::XBookmarks => Platform::X,
            Source::TumblrLikes => Platform::Tumblr,
            Source::BlueskyLikes | Source::BlueskyBookmarks => Platform::Bluesky,
            Source::PixivBookmarks | Source::PixivPrivateBookmarks => Platform::Pixiv,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Source::RedditUpvoted => "reddit_upvoted",
            Source::RedditSaved => "reddit_saved",
            Source::XLikes => "x_likes",
            Source::XBookmarks => "x_bookmarks",
            Source::TumblrLikes => "tumblr_likes",
            Source::BlueskyLikes => "bluesky_likes",
            Source::BlueskyBookmarks => "bluesky_bookmarks",
            Source::PixivBookmarks => "pixiv_bookmarks",
            Source::PixivPrivateBookmarks => "pixiv_private_bookmarks",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Source::ALL.into_iter().find(|x| x.as_str() == s)
    }

    pub fn title(self) -> &'static str {
        match self {
            Source::RedditUpvoted => "Upvoted",
            Source::RedditSaved => "Saved",
            Source::XLikes => "Likes",
            Source::XBookmarks => "Bookmarks",
            Source::TumblrLikes => "Likes",
            Source::BlueskyLikes => "Likes",
            Source::BlueskyBookmarks => "Bookmarks",
            Source::PixivBookmarks => "Открытые закладки",
            Source::PixivPrivateBookmarks => "Скрытые закладки",
        }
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
pub struct AccountStatus {
    pub platform: Platform,
    pub mode: AuthMode,
    pub connected: bool,
    pub username: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncPhase {
    Idle,
    Fetching,
    Downloading,
    Classifying,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Component {
    Clip,
    Tagger,
    Runtime,
    DirectMl,
}

impl Component {
    pub const ALL: [Self; 4] = [Self::Clip, Self::Tagger, Self::Runtime, Self::DirectMl];
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ComponentStatus {
    pub installed: Vec<Component>,
    pub gpu_required: bool,
    pub download: Option<ComponentDownload>,
    pub error: Option<String>,
}

impl ComponentStatus {
    pub fn missing(&self) -> impl Iterator<Item = Component> + '_ {
        Component::ALL.into_iter().filter(|c| (*c != Component::DirectMl || self.gpu_required) && !self.installed.contains(c))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentDownload {
    pub component: Component,
    pub file: String,
    pub done: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatus {
    #[serde(default)]
    pub components: Option<ComponentStatus>,
    pub version: String,
    pub phase: SyncPhase,
    pub current_source: Option<Source>,
    pub progress_done: u64,
    pub progress_total: u64,
    pub last_sync: Option<DateTime<Utc>>,
    pub next_sync: Option<DateTime<Utc>>,
    pub classifier_ready: bool,
    pub classifier_message: Option<String>,
    /// What the models run on, e.g. the name of the graphics card or "Процессор".
    #[serde(default)]
    pub classifier_device: Option<String>,
    /// Progress of a pass over stored files (analysis, re-sort), separate from the sync.
    #[serde(default)]
    pub sorting_done: u64,
    #[serde(default)]
    pub sorting_total: u64,
    /// The library in a browser (experimental).
    #[serde(default)]
    pub web: WebStatus,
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
    pub message: Option<String>,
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
    pub by_platform: Vec<PlatformSummary>,
    /// Distinct characters and fandoms among stored files.
    #[serde(default)]
    pub characters: u64,
    #[serde(default)]
    pub fandoms: u64,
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

/// Where a tag came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagSource {
    /// Recognized in the image.
    Model,
    /// Found in the post title or hashtags.
    Text,
}

impl TagSource {
    pub fn as_str(self) -> &'static str {
        match self {
            TagSource::Model => "model",
            TagSource::Text => "text",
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
    pub source: TagSource,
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
    pub folder: Option<FolderKind>,
    /// Single-service filter used by older clients.
    pub platform: Option<Platform>,
    /// Match any selected service. An empty list leaves the service unrestricted.
    pub platforms: Vec<Platform>,
    pub oldest_first: bool,
    pub limit: usize,
    pub offset: usize,
}

impl Default for MediaQuery {
    fn default() -> Self {
        Self {
            tags: Vec::new(), folder: None, platform: None, platforms: Vec::new(),
            oldest_first: false, limit: 60, offset: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    pub total: u64,
    pub items: Vec<MediaRecord>,
}
