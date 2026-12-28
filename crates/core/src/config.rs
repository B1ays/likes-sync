#[cfg(feature = "native")]
use std::path::Path;
use std::path::PathBuf;

#[cfg(feature = "native")]
use anyhow::{Context, Result};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

use crate::i18n::{self, Lang, Msg};
use crate::model::{AiLevel, AuthMode, FolderKind, Platform, Source};
use crate::msg;
#[cfg(feature = "native")]
use crate::paths;
use crate::service::SignIn;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Minutes between automatic syncs; 0 disables the schedule.
    pub sync_interval_minutes: u32,
    pub storage_root: PathBuf,
    pub max_parallel_downloads: u32,
    /// Pause in milliseconds between the starts of two file downloads (0 = none).
    pub download_delay_ms: u32,
    /// Max posts fetched per source on the very first sync (0 = everything).
    pub initial_limit: u32,
    pub sources: SourceToggles,
    /// A table per service, named by it.
    #[serde(flatten)]
    pub services: ServiceSettings,
    pub classifier: ClassifierSettings,
    pub theme: ThemeChoice,
    pub language: LanguageChoice,
    /// How the library opens a picture: its own viewer or the system's program
    /// (in a browser: a new tab with the original).
    pub viewer: ViewerChoice,
    pub autostart: bool,
    /// Experimental: the library in a browser.
    pub web: WebSettings,
    /// The first-run steps are still to be shown. Until then nothing is analyzed,
    /// installed or synced on schedule. Off in files written before it existed.
    pub onboarding: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebSettings {
    pub enabled: bool,
    /// Listen on the home network too, not only on this computer.
    pub lan: bool,
    pub port: u16,
}

impl Default for WebSettings {
    fn default() -> Self {
        Self { enabled: false, lan: false, port: 8790 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    #[default]
    System,
    Dark,
    Light,
    /// Ember follows the operating system, just like the original LuCI Ember.
    Ember,
    EmberDark,
    EmberLight,
}

impl ThemeChoice {
    /// Keep a single setting on disk while letting the user change each part independently.
    pub const fn from_parts(ember: bool, dark: Option<bool>) -> Self {
        match (ember, dark) {
            (false, None) => Self::System,
            (false, Some(true)) => Self::Dark,
            (false, Some(false)) => Self::Light,
            (true, None) => Self::Ember,
            (true, Some(true)) => Self::EmberDark,
            (true, Some(false)) => Self::EmberLight,
        }
    }

    pub const fn is_ember(self) -> bool {
        matches!(self, Self::Ember | Self::EmberDark | Self::EmberLight)
    }

    pub const fn forced_dark(self) -> Option<bool> {
        match self {
            Self::System | Self::Ember => None,
            Self::Dark | Self::EmberDark => Some(true),
            Self::Light | Self::EmberLight => Some(false),
        }
    }
}

/// The language of the texts: as in the system (or the browser), or always this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguageChoice {
    #[default]
    System,
    Ru,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewerChoice {
    #[default]
    Builtin,
    System,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sync_interval_minutes: 60,
            #[cfg(feature = "native")]
            storage_root: paths::default_storage_root(),
            #[cfg(not(feature = "native"))]
            storage_root: PathBuf::new(),
            max_parallel_downloads: 4,
            download_delay_ms: 0,
            initial_limit: 500,
            sources: SourceToggles::default(),
            services: ServiceSettings::default(),
            classifier: ClassifierSettings::default(),
            theme: ThemeChoice::System,
            language: LanguageChoice::System,
            viewer: ViewerChoice::Builtin,
            autostart: false,
            web: WebSettings::default(),
            onboarding: false,
        }
    }
}

/// Which feeds are read. Every feed of a service is on until it is switched off.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct SourceToggles(BTreeMap<Source, bool>);

impl Default for SourceToggles {
    fn default() -> Self {
        Self(Source::all().map(|s| (s, true)).collect())
    }
}

impl<'de> Deserialize<'de> for SourceToggles {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut toggles = Self::default();
        for (name, on) in BTreeMap::<String, bool>::deserialize(d)? {
            if let Some(source) = Source::stored(&name) {
                toggles.0.insert(source, on);
            }
        }
        Ok(toggles)
    }
}

impl SourceToggles {
    pub fn enabled(&self, s: Source) -> bool {
        self.0.get(&s).copied().unwrap_or(true)
    }

    pub fn set(&mut self, s: Source, v: bool) {
        self.0.insert(s, v);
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

impl PlatformSettings {
    /// What a service starts with: its usual way to sign in.
    fn new(p: Platform) -> Self {
        let mode = p.service().sign_in.first().map(SignIn::mode).unwrap_or_default();
        Self { mode, ..Default::default() }
    }
}

/// The settings of each service. Those of a service the program no longer has are kept.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ServiceSettings(BTreeMap<Platform, PlatformSettings>);

impl Default for ServiceSettings {
    fn default() -> Self {
        Self(Platform::all().map(|p| (p, PlatformSettings::new(p))).collect())
    }
}

impl<'de> Deserialize<'de> for ServiceSettings {
    /// Takes what is left of the settings after the fields of [`Settings`]: the tables
    /// of services, and whatever an older or newer version wrote, which is ignored.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Table {
            mode: Option<AuthMode>,
            client_id: Option<String>,
            download_nsfw: Option<bool>,
        }
        impl Table {
            fn over(self, mut base: PlatformSettings) -> PlatformSettings {
                base.mode = self.mode.unwrap_or(base.mode);
                base.client_id = self.client_id.unwrap_or(base.client_id);
                base.download_nsfw = self.download_nsfw.unwrap_or(base.download_nsfw);
                base
            }
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Other {
            Table(Table),
            Something(serde::de::IgnoredAny),
        }
        struct Services;
        impl<'de> Visitor<'de> for Services {
            type Value = ServiceSettings;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("the settings of the services")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = ServiceSettings::default();
                while let Some(name) = map.next_key::<String>()? {
                    match Platform::stored(&name) {
                        Some(p) if p.is_known() => {
                            let table: Table = map.next_value()?;
                            out.0.insert(p, table.over(PlatformSettings::new(p)));
                        }
                        other => {
                            // only a table that looks like a service's is worth keeping
                            if let (Other::Table(t), Some(p)) = (map.next_value()?, other)
                                && t.mode.is_some()
                            {
                                out.0.insert(p, t.over(PlatformSettings::default()));
                            }
                        }
                    }
                }
                Ok(out)
            }
        }
        d.deserialize_map(Services)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClassifierSettings {
    /// Which models are used at all; everything below works within it.
    pub ai: AiLevel,
    /// Sort files into folders by type; when off every file goes to the storage root.
    pub enabled: bool,
    /// Folder names on disk, per folder kind.
    pub folders: FolderNames,
    /// Minimum score for a content tag to be shown and written into files.
    pub tag_threshold: f32,
    /// Write characters, fandom and tags into the file (XMP keywords).
    pub write_tags: bool,
    /// Treat images the tagger rates questionable/explicit as 18+ even when the post isn't marked.
    pub nsfw_from_image: bool,
    /// Characters to look for in the post text, for those the tagger does not know.
    pub characters: Vec<CustomCharacter>,
    /// Run the models on the graphics card (DirectML).
    pub gpu: bool,
    /// Read the text on pictures, so they can be found by it.
    pub read_text: bool,
}

impl Default for ClassifierSettings {
    fn default() -> Self {
        Self {
            ai: AiLevel::Full,
            enabled: true,
            folders: FolderNames::default(),
            tag_threshold: 0.5,
            write_tags: true,
            nsfw_from_image: false,
            characters: Vec::new(),
            gpu: false,
            read_text: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderNames {
    pub art: String,
    pub comics: String,
    pub memes: String,
    pub photos: String,
    pub screenshots: String,
    pub other: String,
}

/// Names missing in a settings file. Always Russian: files written before the program
/// had other languages mean these folders, whatever the language is now.
impl Default for FolderNames {
    fn default() -> Self {
        Self::in_lang(Lang::Ru)
    }
}

impl FolderNames {
    /// The names a new installation starts with.
    pub fn in_lang(lang: Lang) -> Self {
        let name = |text: Msg| text.in_lang(lang).to_string();
        Self {
            art: name(msg!(folders.art)),
            comics: name(msg!(folders.comics)),
            memes: name(msg!(folders.memes)),
            photos: name(msg!(folders.photos)),
            screenshots: name(msg!(folders.screenshots)),
            other: name(msg!(folders.other)),
        }
    }

    pub fn get(&self, kind: FolderKind) -> &str {
        match kind {
            FolderKind::Art => &self.art,
            FolderKind::Comics => &self.comics,
            FolderKind::Memes => &self.memes,
            FolderKind::Photos => &self.photos,
            FolderKind::Screenshots => &self.screenshots,
            FolderKind::Other => &self.other,
        }
    }

    pub fn get_mut(&mut self, kind: FolderKind) -> &mut String {
        match kind {
            FolderKind::Art => &mut self.art,
            FolderKind::Comics => &mut self.comics,
            FolderKind::Memes => &mut self.memes,
            FolderKind::Photos => &mut self.photos,
            FolderKind::Screenshots => &mut self.screenshots,
            FolderKind::Other => &mut self.other,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomCharacter {
    pub name: String,
    pub fandom: String,
    /// Other spellings to look for, e.g. the name in Japanese.
    pub aliases: Vec<String>,
}

impl Settings {
    /// The way to sign in that is chosen for the service; None for a service the
    /// program no longer has.
    pub fn sign_in(&self, p: Platform) -> Option<&'static SignIn> {
        let ways = p.service().sign_in;
        ways.iter().find(|w| w.mode() == self.platform(p).mode).or_else(|| ways.first())
    }

    /// The AI features in effect: none until the first-run steps are done.
    pub fn ai(&self) -> AiLevel {
        if self.onboarding { AiLevel::None } else { self.classifier.ai }
    }

    pub fn platform(&self, p: Platform) -> &PlatformSettings {
        static NONE: PlatformSettings = PlatformSettings {
            mode: AuthMode::Cookie,
            client_id: String::new(),
            download_nsfw: false,
        };
        self.services.0.get(&p).unwrap_or(&NONE)
    }

    pub fn platform_mut(&mut self, p: Platform) -> &mut PlatformSettings {
        self.services.0.entry(p).or_insert_with(|| PlatformSettings::new(p))
    }

    /// Drops everything about a service and its feeds.
    pub fn forget(&mut self, p: Platform, feeds: &[Source]) {
        self.services.0.remove(&p);
        self.sources.0.retain(|s, _| !feeds.contains(s));
    }

    #[cfg(feature = "native")]
    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            let mut fresh = Self::default();
            fresh.classifier.folders = FolderNames::in_lang(i18n::system());
            fresh.onboarding = true;
            return Ok(fresh);
        }
        let text =
            std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parse {}", path.display()))
    }

    #[cfg(feature = "native")]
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

    #[cfg(feature = "native")]
    pub fn load() -> Result<Self> {
        Self::load_from(&paths::config_file()?)
    }

    #[cfg(feature = "native")]
    pub fn save(&self) -> Result<()> {
        self.save_to(&paths::config_file()?)
    }

    /// Sanitize values coming from the UI.
    pub fn normalized(mut self) -> Self {
        for p in Platform::all() {
            // a service that has just appeared starts with its usual settings
            self.platform_mut(p);
            // a mode the service doesn't have becomes its usual one
            if let Some(way) = self.sign_in(p) {
                self.platform_mut(p).mode = way.mode();
            }
        }
        self.max_parallel_downloads = self.max_parallel_downloads.clamp(1, 16);
        self.download_delay_ms = self.download_delay_ms.min(60_000);
        let c = &mut self.classifier;
        c.tag_threshold =
            if c.tag_threshold.is_finite() { c.tag_threshold.clamp(0.2, 0.95) } else { 0.5 };
        let defaults = FolderNames::in_lang(i18n::resolve(self.language));
        for kind in FolderKind::ALL {
            let name = c.folders.get_mut(kind);
            *name = if name.trim().is_empty() {
                defaults.get(kind).to_string()
            } else {
                sanitize_component(name.trim())
            };
        }
        if self.web.port < 1024 {
            self.web.port = WebSettings::default().port;
        }
        let c = &mut self.classifier;
        c.characters.retain(|ch| !ch.name.trim().is_empty());
        for ch in &mut c.characters {
            ch.name = ch.name.trim().to_string();
            ch.fandom = ch.fandom.trim().to_string();
            ch.aliases =
                ch.aliases.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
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

    /// The file keeps the shape it had: a table per service, a switch per feed.
    #[cfg(feature = "native")]
    #[test]
    fn the_file_keeps_its_shape() {
        let text = "sync_interval_minutes = 15\nold_option = true\n[sources]\nx_likes = false\n\
                    [reddit]\nmode = \"o_auth\"\nclient_id = \"abc\"\n[tumblr]\ndownload_nsfw = true\n\
                    [gone]\nmode = \"cookie\"\nclient_id = \"kept\"\n[old_section]\nvalue = 1\n";
        let settings: Settings = toml::from_str(text).unwrap();
        assert_eq!(settings.platform(Platform::REDDIT).mode, AuthMode::OAuth);
        assert_eq!(settings.platform(Platform::REDDIT).client_id, "abc");
        // a table without a mode keeps the service's usual one
        assert_eq!(settings.platform(Platform::TUMBLR).mode, AuthMode::OAuth);
        assert!(settings.platform(Platform::TUMBLR).download_nsfw);
        assert!(!settings.sources.enabled(Source::X_LIKES));
        let saved = toml::to_string_pretty(&settings).unwrap();
        for line in
            ["[reddit]", "[x]", "[pixiv]", "[gone]", "x_likes = false", "x_bookmarks = true"]
        {
            assert!(saved.contains(line), "{line}\n{saved}");
        }
        assert!(!saved.contains("old_"), "{saved}");
        assert_eq!(toml::from_str::<Settings>(&saved).unwrap(), settings);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["reddit"]["client_id"], "abc");
        assert_eq!(json["sources"]["x_likes"], false);
        assert_eq!(serde_json::from_value::<Settings>(json).unwrap(), settings);
    }

    #[test]
    fn existing_settings_gain_new_services_without_changing_other_feeds() {
        let mut settings: Settings = toml::from_str("[sources]\nx_likes = false").unwrap();
        assert_eq!(settings.platform(Platform::TUMBLR).mode, AuthMode::OAuth);
        assert!(settings.sources.enabled(Source::TUMBLR_LIKES));
        assert_eq!(settings.platform(Platform::BLUESKY).mode, AuthMode::OAuth);
        assert!(
            settings.sources.enabled(Source::BLUESKY_LIKES)
                && settings.sources.enabled(Source::BLUESKY_BOOKMARKS)
        );
        assert_eq!(settings.platform(Platform::PIXIV).mode, AuthMode::Cookie);
        assert!(
            settings.sources.enabled(Source::PIXIV_BOOKMARKS)
                && settings.sources.enabled(Source::PIXIV_PRIVATE_BOOKMARKS)
        );
        assert!(!settings.sources.enabled(Source::X_LIKES));
        for (p, odd) in [
            (Platform::TUMBLR, AuthMode::Cookie),
            (Platform::BLUESKY, AuthMode::Cookie),
            (Platform::PIXIV, AuthMode::OAuth),
            (Platform::X, AuthMode::OAuth),
        ] {
            settings.platform_mut(p).mode = odd;
        }
        let modes = settings.clone().normalized();
        assert_eq!(modes.platform(Platform::TUMBLR).mode, AuthMode::OAuth);
        assert_eq!(modes.platform(Platform::BLUESKY).mode, AuthMode::OAuth);
        assert_eq!(modes.platform(Platform::PIXIV).mode, AuthMode::Cookie);
        assert_eq!(
            modes.platform(Platform::X).mode,
            AuthMode::OAuth,
            "both ways exist: the choice stays"
        );
        settings.sources.set(Source::TUMBLR_LIKES, false);
        assert!(!settings.sources.enabled(Source::TUMBLR_LIKES));
    }

    #[test]
    fn roundtrip() {
        let dir = std::env::temp_dir().join(format!("likes-sync-test-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let mut s = Settings { sync_interval_minutes: 15, ..Default::default() };
        s.platform_mut(Platform::X).mode = AuthMode::OAuth;
        s.platform_mut(Platform::REDDIT).download_nsfw = true;
        s.theme = ThemeChoice::Dark;
        s.language = LanguageChoice::En;
        s.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), s);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn only_a_new_installation_gets_the_first_run_steps() {
        let missing =
            std::env::temp_dir().join(format!("likes-sync-none-{}.toml", std::process::id()));
        let mut fresh = Settings::load_from(&missing).unwrap();
        assert!(fresh.onboarding);
        assert_eq!(fresh.ai(), AiLevel::None, "nothing is needed before the choice");
        fresh.onboarding = false;
        assert_eq!(fresh.ai(), AiLevel::Full);
        // an older version's file: every feature stays on, no steps
        let old: Settings = toml::from_str("[classifier]\nenabled = true\ngpu = true").unwrap();
        assert!(!old.onboarding && old.classifier.gpu);
        assert_eq!(old.ai(), AiLevel::Full);
        let basic: Settings = toml::from_str("[classifier]\nai = \"basic\"").unwrap();
        assert_eq!(basic.ai(), AiLevel::Basic);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let s: Settings = toml::from_str("sync_interval_minutes = 5").unwrap();
        assert_eq!(s.sync_interval_minutes, 5);
        assert!(s.sources.enabled(Source::X_LIKES));
    }

    #[test]
    fn old_classifier_settings_are_ignored() {
        // settings written by the CLIP-category version still load
        let s: Settings = toml::from_str(
            "[classifier]\nenabled = true\nthreshold = 0.35\n[[classifier.categories]]\nname = \"photo\"\nprompts = [\"a photo\"]\n",
        )
        .unwrap();
        assert!(s.classifier.enabled);
        assert_eq!(s.classifier.folders, FolderNames::default());
        let n = Settings {
            classifier: ClassifierSettings { tag_threshold: 2.0, ..Default::default() },
            ..Default::default()
        }
        .normalized();
        assert_eq!(n.classifier.tag_threshold, 0.95);
    }

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_component("a/b:c?"), "a_b_c_");
        assert_eq!(sanitize_component("con"), "_con");
        assert_eq!(sanitize_component("x. "), "x");
    }
}

#[cfg(test)]
mod ember_theme_tests {
    use super::{Settings, ThemeChoice};
    #[test]
    fn theme_names_and_independent_palette_and_mode_round_trip() {
        for (choice, name) in [
            (ThemeChoice::Ember, "ember"),
            (ThemeChoice::EmberDark, "ember_dark"),
            (ThemeChoice::EmberLight, "ember_light"),
            (ThemeChoice::Dark, "dark"),
            (ThemeChoice::Light, "light"),
            (ThemeChoice::System, "system"),
        ] {
            let settings: Settings = toml::from_str(&format!("theme = \"{name}\"\n")).unwrap();
            assert_eq!(settings.theme, choice);
            assert_eq!(choice.is_ember(), name.starts_with("ember"));
            assert_eq!(ThemeChoice::from_parts(choice.is_ember(), choice.forced_dark()), choice);
            let other = ThemeChoice::from_parts(!choice.is_ember(), choice.forced_dark());
            assert_ne!(other.is_ember(), choice.is_ember());
            assert_eq!(other.forced_dark(), choice.forced_dark());
            assert_eq!(serde_json::to_value(choice).unwrap(), name);
            let encoded = toml::to_string(&settings).unwrap();
            assert_eq!(toml::from_str::<Settings>(&encoded).unwrap().theme, choice);
        }
    }
}
