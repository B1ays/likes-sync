//! The plugins in the data directory: a folder each, with `plugin.toml`, `logo.svg` and
//! `plugin.wasm`. Every process of the program reads the first two at its start and adds
//! the services; only the background service runs the third (crate likes-plugins).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};

use crate::service::manifest::{Described, Manifest};
use crate::service::{self, Service};

#[derive(Debug, Clone)]
pub struct Plugin {
    pub described: Described,
    pub wasm: PathBuf,
}

#[derive(Debug, Default)]
pub struct Loaded {
    pub plugins: Vec<Plugin>,
    /// Folders that were left out, and why.
    pub refused: Vec<String>,
}

static LOADED: OnceLock<Loaded> = OnceLock::new();

/// Reads the plugins and adds their services, the first time it is called. Call it
/// before the settings are read.
pub fn load() -> &'static Loaded {
    LOADED.get_or_init(|| {
        let (loaded, services) = match crate::paths::plugins_dir() {
            Ok(dir) => read_all(&dir),
            Err(_) => Default::default(),
        };
        service::add(services);
        loaded
    })
}

fn read_all(dir: &Path) -> (Loaded, Vec<Service>) {
    let mut folders: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.is_dir())
        .collect();
    folders.sort();
    let mut loaded = Loaded::default();
    let mut services: Vec<Service> = Vec::new();
    for folder in folders {
        let read = read(&folder).and_then(|(plugin, service)| {
            let names = |s: &Service| {
                let feeds = s.feeds.iter().map(|f| f.source.as_str().to_owned());
                feeds.chain([s.key.to_owned()]).collect::<Vec<_>>()
            };
            let taken: Vec<String> = services.iter().flat_map(names).collect();
            if let Some(name) = names(&service).into_iter().find(|n| taken.contains(n)) {
                bail!("another plugin has the name {name}");
            }
            Ok((plugin, service))
        });
        match read {
            Ok((plugin, service)) => {
                loaded.plugins.push(plugin);
                services.push(service);
            }
            Err(e) => {
                let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
                loaded.refused.push(format!("{name}: {e:#}"));
            }
        }
    }
    (loaded, services)
}

/// Reads and checks one folder. The code is not opened yet.
pub fn read(folder: &Path) -> Result<(Plugin, Service)> {
    let text = |name: &str| {
        std::fs::read_to_string(folder.join(name)).with_context(|| format!("cannot read {name}"))
    };
    let manifest: Manifest = toml::from_str(&text("plugin.toml")?).context("plugin.toml")?;
    // a table or a field of settings.toml has this name
    let settings = serde_json::to_value(crate::Settings::default())?;
    if settings.get(&manifest.id).is_some() {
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

    const TOML: &str = include_str!("../../../plugins/bluesky/plugin.toml");
    const LOGO: &str = include_str!("../assets/brands/bluesky.svg");

    fn service(toml: &str) -> Result<Service> {
        let manifest: Manifest = toml::from_str(toml)?;
        Described { manifest, logo: LOGO.into() }.service().map_err(anyhow::Error::msg)
    }

    #[test]
    fn the_example_is_a_service() {
        let s = service(TOML).unwrap();
        assert_eq!((s.key, s.title), ("bluesky_plugin", "Bluesky (plugin)"));
        let feeds: Vec<&str> = s.feeds.iter().map(|f| f.source.as_str()).collect();
        assert_eq!(feeds, ["bluesky_plugin_likes", "bluesky_plugin_bookmarks"]);
        assert_eq!(s.feeds_line.in_lang(Lang::En), "Likes, Bookmarks");
        assert_eq!(s.feeds[0].title.in_lang(Lang::Ru), "Лайки");
        let service::SignIn::AppPassword(a) = &s.sign_in[0] else { panic!("another way") };
        assert!(a.looks_right.passes("abcd-ef12-ijkl-mnop") && !a.looks_right.passes("hunter2"));
    }

    #[test]
    fn hosts() {
        let m: Manifest = toml::from_str(TOML).unwrap();
        for good in ["bsky.social", "a.host.bsky.network", "a.b.host.bsky.network"] {
            assert!(m.allows(good), "{good}");
        }
        for bad in [
            "host.bsky.network",
            "evilhost.bsky.network",
            "x.bsky.social",
            "bsky.social.",
            "example.com",
            "127.0.0.1",
            "",
        ] {
            assert!(!m.allows(bad), "{bad}");
        }
    }

    #[test]
    fn what_is_refused() {
        let id = "id = \"bluesky_plugin\"";
        let hosts = "\"bsky.social\", ";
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
            (hosts, "\"https://bsky.social\", "),
            ("key = \"bookmarks\"", "key = \"likes\""),
            ("en = \"Likes\", ", ""),
            ("create_url = \"https://", "create_url = \"javascript:"),
            ("#1185FE", "blue"),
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

    #[test]
    fn folders() {
        let dir = std::env::temp_dir().join(format!("likes-plugins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let add = |folder: &str, toml: &str| {
            let to = dir.join(folder);
            std::fs::create_dir_all(&to).unwrap();
            std::fs::write(to.join("plugin.toml"), toml).unwrap();
            std::fs::write(to.join("logo.svg"), LOGO).unwrap();
            std::fs::write(to.join("plugin.wasm"), "").unwrap();
        };
        add("a", TOML);
        add("b", TOML);
        add("c", &TOML.replace("bluesky_plugin", "theme"));
        add("d", "nonsense");
        add("e", &TOML.replace("bluesky_plugin", "another"));
        let (loaded, services) = read_all(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            services.iter().map(|s| s.key).collect::<Vec<_>>(),
            ["bluesky_plugin", "another"]
        );
        let refused: Vec<&str> = loaded.refused.iter().map(|r| &r[..1]).collect();
        assert_eq!(refused, ["b", "c", "d"], "{:?}", loaded.refused);
        assert!(read_all(&dir).1.is_empty(), "no folder: no plugins");
    }
}
