//! A real plugin from its .zip to a working service, in a temporary data directory.
//! Needs the target: rustup target add wasm32-wasip2.

use std::io::{Cursor, Write};
use std::path::Path;
use std::process::Command;

use likes_core::model::{AuthMode, Platform};
use likes_core::plugins::Store;
use likes_core::protocol::{PluginCheck, PluginState};
use likes_core::secrets::Credential;
use likes_plugins::Unpacked;

const TOML: &str = include_str!("../../../plugins/example/plugin.toml");

fn zip(toml: &str, wasm: &[u8]) -> Vec<u8> {
    let logo = include_bytes!("../../../plugins/example/logo.svg");
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in
        [("plugin.toml", toml.as_bytes()), ("logo.svg", logo.as_slice()), ("plugin.wasm", wasm)]
    {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// None without the target, which CI must have.
fn wasm() -> Option<Vec<u8>> {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("installed_plugin");
    let out = Command::new(env!("CARGO"))
        .args(["build", "--release", "--locked", "--target", "wasm32-wasip2", "--target-dir"])
        .arg(&target)
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/example"))
        .output()
        .unwrap();
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        assert!(text.contains("wasm32-wasip2") && std::env::var_os("CI").is_none(), "{text}");
        eprintln!("skipped: rustup target add wasm32-wasip2");
        return None;
    }
    Some(std::fs::read(target.join("wasm32-wasip2/release/example_plugin.wasm")).unwrap())
}

#[tokio::test]
async fn from_the_file_to_a_service() {
    let Some(wasm) = wasm() else { return };
    let dir = std::env::temp_dir().join(format!("likes-install-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: set before anything reads it, in the only test of this binary
    unsafe { std::env::set_var(likes_core::paths::ENV_DATA_DIR, &dir) };
    likes_plugins::start();
    let it = Platform::stored("example").unwrap();
    let works =
        || likes_providers::build(it, AuthMode::OAuth, Credential::default()).map(|_| ()).is_ok();

    // looking changes nothing
    let first = zip(TOML, &wasm);
    let PluginCheck::Good { described, installed } = likes_plugins::look(&first).await else {
        panic!("refused")
    };
    assert_eq!((described.manifest.id.as_str(), installed), ("example", None));
    assert!(!it.is_known() && !works() && !dir.join("plugins").exists());

    Unpacked::checked(&first).await.unwrap().install().unwrap();
    likes_plugins::reload(Some("example"));
    assert!(it.is_known() && works());

    // a newer version that asks for one more host
    let newer = TOML.replace("\"api.example.com\", ", "\"api.example.com\", \"new.example.com\", ");
    let newer = zip(&newer, &wasm);
    let PluginCheck::Good { described, installed } = likes_plugins::look(&newer).await else {
        panic!("refused")
    };
    let (_, hosts) = installed.unwrap();
    let new: Vec<_> = described.manifest.hosts.iter().filter(|h| !hosts.contains(h)).collect();
    assert_eq!(new, ["new.example.com"]);
    Unpacked::checked(&newer).await.unwrap().install().unwrap();
    likes_plugins::reload(Some("example"));
    let list = likes_core::plugins::list();
    assert_eq!((list.plugins.len(), list.plugins[0].hosts.len()), (1, hosts.len() + 1));

    // code that is not a plugin does not get in, whatever the description says
    let PluginCheck::Bad(why) = likes_plugins::look(&zip(TOML, b"not wasm")).await else {
        panic!("accepted")
    };
    assert!(why.contains("plugin.wasm"), "{why}");

    let store = Store::open().unwrap();
    store.set_enabled("example", false).unwrap();
    likes_plugins::reload(None);
    assert!(!it.is_known() && !works());
    assert_eq!(it.title(), "Example", "its files are still named after it");
    let list = likes_core::plugins::list();
    assert_eq!(list.plugins[0].state, PluginState::Off);

    store.remove(&list.plugins[0]).unwrap();
    likes_plugins::reload(None);
    assert!(likes_core::plugins::list().plugins.is_empty() && !works());
    assert_eq!(it.title(), "Example");
    let _ = std::fs::remove_dir_all(&dir);
}
