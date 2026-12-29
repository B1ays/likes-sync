//! The plugins in the data directory: a folder each, with `plugin.toml`, `logo.svg` and
//! `plugin.wasm`. Every process of the program reads the first two at its start and adds
//! the services; only the background service runs the third (crate likes-plugins), and
//! only it changes anything here. The others hear of a change and ask it for the list.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::model::Platform;
use crate::protocol::{PluginInfo, PluginList, PluginState, RemovedPlugin};
use crate::service::Service;
use crate::service::manifest::{API, Described, Manifest};

/// A plugin that is on.
#[derive(Debug, Clone)]
pub struct Plugin {
    pub described: Described,
    pub wasm: PathBuf,
}

static LIST: Mutex<Option<PluginList>> = Mutex::new(None);

/// Reads the plugins and makes their services those of the program; returns the ones that
/// are on. Call it before the settings are read, and again after a change.
pub fn load() -> Vec<Plugin> {
    let Ok(store) = Store::open() else { return Vec::new() };
    let (list, plugins) = store.read_all();
    list.apply();
    *LIST.lock().unwrap_or_else(PoisonError::into_inner) = Some(list);
    plugins
}

/// The plugins as they were last read.
pub fn list() -> PluginList {
    LIST.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_default()
}

/// What is remembered besides the folders.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// Folders of the plugins that are switched off.
    off: BTreeSet<String>,
    removed: Vec<RemovedPlugin>,
}

/// Where the plugins are.
pub struct Store {
    folder: PathBuf,
    state: PathBuf,
    spare: PathBuf,
}

/// What can be told of a plugin that cannot work.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Outline {
    api: String,
    id: String,
    version: String,
    title: String,
    hosts: Vec<String>,
}

impl Store {
    pub fn open() -> Result<Self> {
        Ok(Self {
            folder: crate::paths::plugins_dir()?,
            state: crate::paths::plugins_state_file()?,
            spare: crate::paths::plugins_spare_dir()?,
        })
    }

    fn state(&self) -> State {
        let Ok(text) = std::fs::read_to_string(&self.state) else { return State::default() };
        toml::from_str(&text).unwrap_or_default()
    }

    fn save(&self, state: &State) -> Result<()> {
        let new = self.state.with_extension("toml.tmp");
        std::fs::write(&new, toml::to_string_pretty(state)?)?;
        std::fs::rename(&new, &self.state)?;
        Ok(())
    }

    fn read_all(&self) -> (PluginList, Vec<Plugin>) {
        let state = self.state();
        let mut folders: Vec<PathBuf> = std::fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.is_dir())
            .collect();
        folders.sort();
        let mut plugins = Vec::new();
        let mut infos: Vec<PluginInfo> = Vec::new();
        let mut taken: Vec<String> = Vec::new();
        for folder in folders {
            let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let read = read(&folder).and_then(|(plugin, service)| {
                let feeds = service.feeds.iter().map(|f| f.source.as_str().to_owned());
                let names: Vec<String> = feeds.chain([service.key.to_owned()]).collect();
                if let Some(name) = names.iter().find(|n| taken.contains(n)) {
                    bail!("another plugin has the name {name}");
                }
                taken.extend(names);
                Ok(plugin)
            });
            infos.push(match read {
                Ok(plugin) => {
                    let m = &plugin.described.manifest;
                    let on = !state.off.contains(&name);
                    let info = PluginInfo {
                        name,
                        id: Platform::stored(&m.id),
                        title: m.title.clone(),
                        version: m.version.clone(),
                        hosts: m.hosts.clone(),
                        state: if on { PluginState::On } else { PluginState::Off },
                        described: Some(plugin.described.clone()),
                    };
                    if on {
                        plugins.push(plugin);
                    }
                    info
                }
                Err(e) => self.unusable(&folder, name, &e),
            });
        }
        // an id belongs to the plugin that works, else to the first that names it
        for i in 0..infos.len() {
            let first = infos.iter().position(|p| p.id == infos[i].id && p.described.is_some());
            let first = first.or_else(|| infos.iter().position(|p| p.id == infos[i].id));
            if first != Some(i) {
                infos[i].id = None;
            }
        }
        let mut removed = state.removed;
        removed.retain(|r| r.id.is_plugin() && !infos.iter().any(|p| p.id == Some(r.id)));
        (PluginList { plugins: infos, removed }, plugins)
    }

    fn unusable(&self, folder: &Path, name: String, e: &anyhow::Error) -> PluginInfo {
        let about: Outline = std::fs::read_to_string(folder.join("plugin.toml"))
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default();
        let short = |s: &str| s.chars().filter(|c| !c.is_control()).take(80).collect::<String>();
        let other = !about.api.is_empty() && about.api != API;
        PluginInfo {
            id: Platform::stored(&about.id).filter(Platform::is_plugin),
            title: if about.title.trim().is_empty() { name.clone() } else { short(&about.title) },
            version: short(&about.version),
            hosts: about.hosts.iter().take(50).map(|h| short(h)).collect(),
            state: if other {
                PluginState::OtherVersion
            } else {
                PluginState::Broken(format!("{e:#}"))
            },
            described: None,
            name,
        }
    }

    /// An empty folder to unpack a plugin into; it is gone with the value.
    pub fn stage(&self) -> Result<Stage> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let stage = Stage(self.spare.join(format!("new-{}-{n}", std::process::id())));
        let _ = std::fs::remove_dir_all(&stage.0);
        std::fs::create_dir_all(&stage.0)?;
        Ok(stage)
    }

    /// Moves the checked plugin into its place; the one with the same id goes. If that
    /// fails, everything stays as it was.
    pub fn install(&self, stage: Stage, id: &str) -> Result<()> {
        let (list, _) = self.read_all();
        let known = list.plugins.iter().find(|p| p.id.is_some_and(|p| p.as_str() == id));
        let name = known.map_or(id, |p| p.name.as_str());
        let place = self.folder.join(name);
        let old = self.spare.join("old");
        std::fs::create_dir_all(&self.folder)?;
        let _ = std::fs::remove_dir_all(&old);
        let replaces = place.exists();
        if replaces {
            std::fs::rename(&place, &old).context("the installed version is in use")?;
        }
        if let Err(e) = std::fs::rename(&stage.0, &place) {
            if replaces {
                std::fs::rename(&old, &place).context("the previous version is not back")?;
            }
            return Err(e).context("move the plugin into its place");
        }
        let _ = std::fs::remove_dir_all(&old);
        let mut state = self.state();
        state.removed.retain(|r| r.id.as_str() != id);
        self.save(&state)
    }

    pub fn set_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        let mut state = self.state();
        if enabled {
            state.off.remove(name);
        } else {
            state.off.insert(name.to_owned());
        }
        self.save(&state)
    }

    /// `plugin`: from the list, so its name is that of a folder here.
    pub fn remove(&self, plugin: &PluginInfo) -> Result<()> {
        let old = self.spare.join("old");
        std::fs::create_dir_all(&self.spare)?;
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(self.folder.join(&plugin.name), &old).context("the plugin is in use")?;
        let _ = std::fs::remove_dir_all(&old);
        let mut state = self.state();
        state.off.remove(&plugin.name);
        if let Some(id) = plugin.id {
            state.removed.retain(|r| r.id != id);
            state.removed.push(RemovedPlugin { id, title: plugin.title.clone(), hidden: false });
        }
        self.save(&state)
    }

    /// Also for a service whose plugin was taken away by hand.
    pub fn hide(&self, id: Platform) -> Result<()> {
        let mut state = self.state();
        match state.removed.iter_mut().find(|r| r.id == id) {
            Some(r) => r.hidden = true,
            None => {
                let title = id.title().to_owned();
                state.removed.push(RemovedPlugin { id, title, hidden: true });
            }
        }
        self.save(&state)
    }
}

/// A folder in the making.
pub struct Stage(PathBuf);

impl Stage {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Reads and checks one folder. The code is not opened yet.
pub fn read(folder: &Path) -> Result<(Plugin, &'static Service)> {
    let text = |name: &str| {
        std::fs::read_to_string(folder.join(name)).with_context(|| format!("cannot read {name}"))
    };
    let manifest: Manifest = toml::from_str(&text("plugin.toml")?).context("plugin.toml")?;
    // a table or a field of settings.toml has this name
    let settings = serde_json::to_value(crate::Settings::default())?;
    let is_service = Platform::stored(&manifest.id).is_some_and(|p| p.is_known());
    if settings.get(&manifest.id).is_some() && !is_service {
        bail!("id {:?} is taken", manifest.id);
    }
    let described = Described { manifest, logo: text("logo.svg")? };
    let service = described.service().map_err(anyhow::Error::msg)?;
    let wasm = folder.join("plugin.wasm");
    if !wasm.is_file() {
        bail!("no plugin.wasm");
    }
    Ok((Plugin { described, wasm }, service))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;
    use crate::service;

    const TOML: &str = include_str!("../../../plugins/example/plugin.toml");
    const ID: &str = "id = \"example\"";
    const LOGO: &str = include_str!("../../../plugins/example/logo.svg");

    fn service(toml: &str) -> Result<&'static Service> {
        let manifest: Manifest = toml::from_str(toml)?;
        Described { manifest, logo: LOGO.into() }.service().map_err(anyhow::Error::msg)
    }

    #[test]
    fn the_example_is_a_service() {
        let s = service(TOML).unwrap();
        assert_eq!((s.key, s.title), ("example", "Example"));
        let feeds: Vec<&str> = s.feeds.iter().map(|f| f.source.as_str()).collect();
        assert_eq!(feeds, ["example_likes", "example_bookmarks"]);
        assert_eq!(s.feeds_line.in_lang(Lang::En), "Likes, Bookmarks");
        assert_eq!(s.feeds[0].title.in_lang(Lang::Ru), "Лайки");
        let service::SignIn::AppPassword(a) = &s.sign_in[0] else { panic!("another way") };
        assert!(a.looks_right.passes("abcd-ef12-ijkl-mnop") && !a.looks_right.passes("hunter2"));
    }

    #[test]
    fn hosts() {
        let m: Manifest = toml::from_str(TOML).unwrap();
        for good in ["api.example.com", "a.cdn.example.com", "a.b.cdn.example.com"] {
            assert!(m.allows(good), "{good}");
        }
        for bad in [
            "cdn.example.com",
            "evilcdn.example.com",
            "x.api.example.com",
            "api.example.com.",
            "example.com",
            "127.0.0.1",
            "",
        ] {
            assert!(!m.allows(bad), "{bad}");
        }
    }

    #[test]
    fn what_is_refused() {
        let id = ID;
        let hosts = "\"api.example.com\", ";
        for (from, to) in [
            (id, "id = \"x\""),
            (id, "id = \"library\""),
            (id, "id = \"../up\""),
            (id, "id = \"a_name_that_is_far_too_long\""),
            // together they make the name of a built-in feed
            (id, "id = \"bluesky\""),
            ("api = \"0.1\"", "api = \"9.0\""),
            ("api = \"0.1\"", "api = \"0.1\"\nany_host = true"),
            (hosts, "\"localhost\", "),
            (hosts, "\"192.168.0.1\", "),
            (hosts, "\"nas.local\", "),
            (hosts, "\"*.com\", "),
            (hosts, "\"https://api.example.com\", "),
            ("key = \"bookmarks\"", "key = \"likes\""),
            ("en = \"Likes\", ", ""),
            ("create_url = \"https://", "create_url = \"javascript:"),
            ("#0F766E", "blue"),
            ("[sign_in.app_password]", "[sign_in.oauth]"),
        ] {
            assert!(TOML.contains(from), "{from}");
            assert!(service(&TOML.replacen(from, to, 1)).is_err(), "{to}");
        }
    }

    #[test]
    fn logos() {
        let manifest: Manifest = toml::from_str(TOML).unwrap();
        for bad in ["", "<svg><image href=\"file:///etc/passwd\"/></svg>", "<!DOCTYPE x><svg/>"] {
            let d = Described { manifest: manifest.clone(), logo: bad.into() };
            assert!(d.service().is_err(), "{bad}");
        }
    }

    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn store(name: &str) -> (Dir, Store) {
        let dir = std::env::temp_dir().join(format!("likes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins")).unwrap();
        let store = Store {
            folder: dir.join("plugins"),
            state: dir.join("plugins.toml"),
            spare: dir.join("spare"),
        };
        (Dir(dir), store)
    }

    fn fill(to: &Path, toml: &str) {
        std::fs::create_dir_all(to).unwrap();
        std::fs::write(to.join("plugin.toml"), toml).unwrap();
        std::fs::write(to.join("logo.svg"), LOGO).unwrap();
        std::fs::write(to.join("plugin.wasm"), "").unwrap();
    }

    fn stage(store: &Store, toml: &str) -> Stage {
        let stage = store.stage().unwrap();
        fill(stage.path(), toml);
        stage
    }

    #[test]
    fn folders() {
        let (_dir, store) = store("plugins");
        assert!(store.read_all().0.plugins.is_empty());
        fill(&store.folder.join("a"), TOML);
        fill(&store.folder.join("b"), TOML);
        fill(&store.folder.join("c"), &TOML.replace(ID, "id = \"theme\""));
        fill(&store.folder.join("d"), "nonsense");
        fill(&store.folder.join("e"), &TOML.replace(ID, "id = \"another\""));
        fill(&store.folder.join("f"), &TOML.replace("api = \"0.1\"", "api = \"9.0\"\nnew = 1"));
        // a plugin that cannot work must not pass for a service of the program
        fill(&store.folder.join("g"), "id = \"reddit\"\ntitle = \"Reddit\"");
        let (list, on) = store.read_all();
        let ids: Vec<&str> = on.iter().map(|p| p.described.manifest.id.as_str()).collect();
        assert_eq!(ids, ["example", "another"]);
        let id = |p: &PluginInfo| p.id.map(|id| id.as_str().to_owned()).unwrap_or_default();
        let shown: Vec<String> =
            list.plugins.iter().map(|p| format!("{} {} {}", p.name, id(p), p.title)).collect();
        assert_eq!(
            shown,
            [
                "a example Example",
                "b  Example",
                "c theme Example",
                "d  d",
                "e another Example",
                "f  Example",
                "g  Reddit"
            ]
        );
        assert_eq!(list.plugins[5].state, PluginState::OtherVersion);
        assert!(matches!(&list.plugins[3].state, PluginState::Broken(_)));
    }

    #[test]
    fn a_plugin_comes_changes_and_goes() {
        let (_dir, store) = store("store");
        let id = "example";
        let one = |store: &Store| -> PluginInfo {
            let (list, _) = store.read_all();
            assert!(list.plugins.len() == 1 && list.removed.is_empty(), "{list:?}");
            list.plugins.into_iter().next().unwrap()
        };
        store.install(stage(&store, TOML), id).unwrap();
        assert_eq!((one(&store).name.as_str(), one(&store).state), (id, PluginState::On));

        // off stays off through an update, which goes to the folder the plugin is in
        store.set_enabled(id, false).unwrap();
        let version = format!("version = {:?}", one(&store).version);
        let newer = TOML.replace(&version, "version = \"9.9.9\"");
        store.install(stage(&store, &newer), id).unwrap();
        assert_eq!((one(&store).version.as_str(), one(&store).state), ("9.9.9", PluginState::Off));
        assert!(store.read_all().1.is_empty());
        store.set_enabled(id, true).unwrap();
        assert_eq!(store.read_all().1.len(), 1);

        store.remove(&one(&store)).unwrap();
        let (list, on) = store.read_all();
        assert!(list.plugins.is_empty() && on.is_empty());
        let gone = &list.removed[0];
        assert_eq!((gone.id.as_str(), gone.title.as_str()), (id, "Example"));
        assert!(!gone.hidden);
        store.hide(gone.id).unwrap();
        assert!(store.read_all().0.removed[0].hidden);

        // back again: nothing is left of the removal
        store.install(stage(&store, TOML), id).unwrap();
        one(&store);
        assert_eq!(std::fs::read_dir(&store.spare).unwrap().count(), 0, "nothing left behind");
    }

    #[test]
    fn a_failed_install_changes_nothing() {
        let (_dir, store) = store("failed");
        store.install(stage(&store, TOML), "example").unwrap();
        let stage = stage(&store, TOML);
        std::fs::remove_dir_all(stage.path()).unwrap();
        assert!(store.install(stage, "example").is_err());
        assert_eq!(store.read_all().1.len(), 1);
    }
    #[test]
    fn site_session_is_scoped_to_the_plugin_and_waits_for_every_origin() {
        let sample = TOML.split_once("\n[sign_in.app_password]").unwrap().0;
        let spec = format!(
            r#"{sample}
[sign_in.site]
note = "Sign in"
login_url = "https://api.example.com/login"
cookie_url = "https://api.example.com/"
cookies = ["session","media.cdn.example.com/session"]
optional_cookies = ["ui"]
account_cookie = {{name = "session", pattern = "^user_", hint = "Use an account"}}
"#
        );
        let service = service(&spec).unwrap();
        let service::SignIn::Site(site) = &service.sign_in[0] else { panic!("no site login") };
        let mut jar = std::collections::BTreeMap::from([
            ("unrelated".to_owned(), "x".to_owned()),
            ("session".to_owned(), "guest".to_owned()),
            ("ui".to_owned(), "en".to_owned()),
            ("other.cdn.example.com/session".to_owned(), "not declared".to_owned()),
        ]);
        assert_eq!(site.waiting_host(&jar), None);
        assert!(!site.signed_in(&jar));
        jar.insert("session".into(), "user_test".into());
        assert_eq!(site.waiting_host(&jar), Some("media.cdn.example.com"));
        assert!(!site.signed_in(&jar));
        jar.insert("media.cdn.example.com/session".into(), "second".into());
        site.restrict_session(&mut jar);
        assert_eq!(jar.len(), 3);
        assert!(site.signed_in(&jar) && jar.contains_key("ui"));
        assert_eq!(site.waiting_host(&jar), None);
        jar.remove("session");
        assert!(!site.signed_in(&jar));
    }
}
