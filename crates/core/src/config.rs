use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::{AuthMode, Platform, Source};
use crate::paths;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Minutes between automatic syncs; 0 disables the schedule.
    pub sync_interval_minutes: u32,
    pub storage_root: PathBuf,
    pub max_parallel_downloads: u32,
    /// Max posts fetched per source on the very first sync (0 = everything).
    pub initial_limit: u32,
    pub sources: SourceToggles,
    pub reddit: PlatformSettings,
    pub x: PlatformSettings,
    pub classifier: ClassifierSettings,
    pub theme: ThemeChoice,
    pub autostart: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    #[default]
    System,
    Dark,
    Light,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sync_interval_minutes: 60,
            storage_root: paths::default_storage_root(),
            max_parallel_downloads: 4,
            initial_limit: 500,
            sources: SourceToggles::default(),
            reddit: PlatformSettings::default(),
            x: PlatformSettings::default(),
            classifier: ClassifierSettings::default(),
            theme: ThemeChoice::System,
            autostart: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceToggles {
    pub reddit_upvoted: bool,
    pub reddit_saved: bool,
    pub x_likes: bool,
    pub x_bookmarks: bool,
}

impl Default for SourceToggles {
    fn default() -> Self {
        Self { reddit_upvoted: true, reddit_saved: true, x_likes: true, x_bookmarks: true }
    }
}

impl SourceToggles {
    pub fn enabled(&self, s: Source) -> bool {
        match s {
            Source::RedditUpvoted => self.reddit_upvoted,
            Source::RedditSaved => self.reddit_saved,
            Source::XLikes => self.x_likes,
            Source::XBookmarks => self.x_bookmarks,
        }
    }

    pub fn set(&mut self, s: Source, v: bool) {
        match s {
            Source::RedditUpvoted => self.reddit_upvoted = v,
            Source::RedditSaved => self.reddit_saved = v,
            Source::XLikes => self.x_likes = v,
            Source::XBookmarks => self.x_bookmarks = v,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlatformSettings {
    pub mode: AuthMode,
    /// OAuth client id of the user's own registered app (OAuth mode only).
    pub client_id: String,
    /// Download posts marked 18+ / sensitive.
    pub download_nsfw: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClassifierSettings {
    pub enabled: bool,
    /// Minimum softmax probability to accept a category; below it the file goes to `unsorted`.
    pub threshold: f32,
    pub categories: Vec<Category>,
}

impl Default for ClassifierSettings {
    fn default() -> Self {
        let c = |name: &str, prompts: &[&str]| Category {
            name: name.to_string(),
            prompts: prompts.iter().map(|s| s.to_string()).collect(),
        };
        Self {
            enabled: true,
            threshold: 0.35,
            categories: vec![
                c("photo", &["a photo", "a photograph of a real scene"]),
                c("art", &["a digital painting", "an illustration", "concept art"]),
                c("anime", &["an anime drawing", "a manga illustration"]),
                c("meme", &["a meme with text", "a funny image with a caption"]),
                c("screenshot", &["a screenshot of a website or app", "a screenshot of text"]),
                c("nature", &["a landscape photo", "a photo of nature"]),
                c("animals", &["a photo of an animal", "a photo of a cat or dog"]),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Category {
    /// Folder name.
    pub name: String,
    /// Text prompts that describe the category for CLIP.
    pub prompts: Vec<String>,
}

impl Settings {
    pub fn platform(&self, p: Platform) -> &PlatformSettings {
        match p {
            Platform::Reddit => &self.reddit,
            Platform::X => &self.x,
        }
    }

    pub fn platform_mut(&mut self, p: Platform) -> &mut PlatformSettings {
        match p {
            Platform::Reddit => &mut self.reddit,
            Platform::X => &mut self.x,
        }
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parse {}", path.display()))
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn load() -> Result<Self> {
        Self::load_from(&paths::config_file()?)
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&paths::config_file()?)
    }

    /// Sanitize values coming from the UI.
    pub fn normalized(mut self) -> Self {
        self.max_parallel_downloads = self.max_parallel_downloads.clamp(1, 16);
        self.classifier.threshold = self.classifier.threshold.clamp(0.0, 1.0);
        self.classifier.categories.retain(|c| !c.name.trim().is_empty());
        for c in &mut self.classifier.categories {
            c.name = sanitize_component(c.name.trim());
            c.prompts.retain(|p| !p.trim().is_empty());
            if c.prompts.is_empty() {
                c.prompts.push(format!("a picture of {}", c.name));
            }
        }
        self
    }
}

/// Make a string safe to use as a single Windows path component.
pub fn sanitize_component(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if out.is_empty() || RESERVED.contains(&out.to_ascii_uppercase().as_str()) {
        out.insert(0, '_');
    }
    out.chars().take(80).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let dir = std::env::temp_dir().join(format!("likes-sync-test-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let mut s = Settings { sync_interval_minutes: 15, ..Default::default() };
        s.x.mode = AuthMode::OAuth;
        s.reddit.download_nsfw = true;
        s.theme = ThemeChoice::Dark;
        s.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), s);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn missing_fields_use_defaults() {
        let s: Settings = toml::from_str("sync_interval_minutes = 5").unwrap();
        assert_eq!(s.sync_interval_minutes, 5);
        assert!(s.sources.x_likes);
    }

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_component("a/b:c?"), "a_b_c_");
        assert_eq!(sanitize_component("con"), "_con");
        assert_eq!(sanitize_component("x. "), "x");
    }
}
