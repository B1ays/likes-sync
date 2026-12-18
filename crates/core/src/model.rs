use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Reddit,
    X,
}

impl Platform {
    pub const ALL: [Platform; 2] = [Platform::Reddit, Platform::X];

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Reddit => "reddit",
            Platform::X => "x",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "reddit" => Some(Platform::Reddit),
            "x" => Some(Platform::X),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Platform::Reddit => "Reddit",
            Platform::X => "X",
        }
    }

    pub fn sources(self) -> &'static [Source] {
        match self {
            Platform::Reddit => &[Source::RedditUpvoted, Source::RedditSaved],
            Platform::X => &[Source::XLikes, Source::XBookmarks],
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
}

impl Source {
    pub const ALL: [Source; 4] = [
        Source::RedditUpvoted,
        Source::RedditSaved,
        Source::XLikes,
        Source::XBookmarks,
    ];

    pub fn platform(self) -> Platform {
        match self {
            Source::RedditUpvoted | Source::RedditSaved => Platform::Reddit,
            Source::XLikes | Source::XBookmarks => Platform::X,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Source::RedditUpvoted => "reddit_upvoted",
            Source::RedditSaved => "reddit_saved",
            Source::XLikes => "x_likes",
            Source::XBookmarks => "x_bookmarks",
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
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    /// Official API with an OAuth token.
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub version: String,
    pub phase: SyncPhase,
    pub current_source: Option<Source>,
    pub progress_done: u64,
    pub progress_total: u64,
    pub last_sync: Option<DateTime<Utc>>,
    pub next_sync: Option<DateTime<Utc>>,
    pub classifier_ready: bool,
    pub classifier_message: Option<String>,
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlatformSummary {
    pub platform: Platform,
    pub files: u64,
    pub bytes: u64,
    pub last_download: Option<DateTime<Utc>>,
}
