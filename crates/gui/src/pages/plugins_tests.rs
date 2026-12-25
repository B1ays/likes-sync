//! The pages about plugins, drawn in the real interface, and what its buttons ask the
//! daemon for.

use gpui_kit::TestAppContext;
use likes_core::model::{MediaQuery, Platform, PlatformSummary, StorageStats};
use likes_core::protocol::{Package, PluginInfo, PluginList, PluginState, RemovedPlugin, Request};
use likes_core::service::manifest::Described;

use super::{PluginDialog, finish};
use crate::pages::service::form_tests::{PLACES, SERVICES, draw, open};
use crate::shell::Page;

fn example(id: &str) -> Described {
    let toml = include_str!("../../../../plugins/example/plugin.toml");
    let mut manifest: likes_core::service::manifest::Manifest = toml::from_str(toml).unwrap();
    manifest.id = id.into();
    let logo = include_str!("../../../../plugins/example/logo.svg").into();
    Described { manifest, logo }
}

fn info(id: &str, state: PluginState) -> PluginInfo {
    let described = example(id);
    PluginInfo {
        name: id.into(),
        id: Platform::stored(id),
        title: described.manifest.title.clone(),
        version: described.manifest.version.clone(),
        hosts: described.manifest.hosts.clone(),
        described: matches!(state, PluginState::On | PluginState::Off).then_some(described),
        state,
    }
}

fn list() -> PluginList {
    PluginList {
        plugins: vec![
            info("shown_on", PluginState::On),
            info("shown_off", PluginState::Off),
            info("shown_old", PluginState::OtherVersion),
            info("shown_broken", PluginState::Broken("no plugin.wasm".into())),
        ],
        removed: vec![RemovedPlugin {
            id: Platform::stored("shown_gone").unwrap(),
            title: "Gone".into(),
            hidden: false,
        }],
    }
}

fn stats() -> StorageStats {
    let of = |id: &str| PlatformSummary {
        platform: Platform::stored(id).unwrap(),
        files: 40,
        pictures: 40,
        bytes: 1 << 20,
        last_download: None,
    };
    StorageStats { by_platform: vec![of("shown_on"), of("shown_gone")], ..Default::default() }
}

#[gpui_kit::test]
fn everything_about_plugins_draws(cx: &mut TestAppContext) {
    let _alone = SERVICES.write().unwrap();
    let gone = Platform::stored("shown_gone").unwrap();
    for place in PLACES {
        let (shell, _, cx) = open(cx, place);
        draw(&shell, cx, |s| s.page = Page::Plugins);
        draw(&shell, cx, |s| {
            s.plugins.list = list();
            s.plugins.list.apply();
            s.services_changed = true;
            s.stats = Some(stats());
        });
        draw(&shell, cx, |s| s.page = Page::Accounts);
        draw(&shell, cx, |s| s.page = Page::Library);
        draw(&shell, cx, |s| s.page = Page::Service(gone));
        cx.update(|_, cx| assert!(shell.read(cx).page == Page::Service(gone)));
        // a service that is off has nothing to set up
        draw(&shell, cx, |s| s.page = Page::Service(Platform::stored("shown_off").unwrap()));
        cx.update(|_, cx| assert!(shell.read(cx).page == Page::Plugins));

        let old = Some(("0.9".to_string(), vec!["api.example.com".to_string()]));
        for installed in [None, old] {
            draw(&shell, cx, |s| {
                s.plugins.open(PluginDialog::Install {
                    package: Package(vec![1]),
                    described: Box::new(example("shown_new")),
                    installed,
                })
            });
        }
        draw(&shell, cx, |s| {
            let (file, reason) = ("plugin.zip".into(), "id is taken".into());
            s.plugins.open(PluginDialog::Bad { file, reason })
        });
        for plugin in list().plugins {
            draw(&shell, cx, |s| s.plugins.open(PluginDialog::Remove(Box::new(plugin))));
        }
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(shell.read(cx).plugins.dialog.is_none()));
        PluginList::default().apply();
    }
}

#[gpui_kit::test]
fn a_refused_change_stays_on_the_screen(cx: &mut TestAppContext) {
    let (shell, asked, cx) = open(cx, (true, false));
    draw(&shell, cx, |s| {
        s.page = Page::Plugins;
        s.plugins.open(PluginDialog::Remove(Box::new(info("shown_on", PluginState::On))));
    });
    cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            finish(s, Request::RemovePlugin { name: "shown_on".into() }, cx);
            // pressed twice, asked once; and the dialog cannot be left meanwhile
            finish(s, Request::RemovePlugin { name: "shown_on".into() }, cx);
            s.plugins.close();
            assert!(s.plugins.dialog.is_some());
        });
    });
    cx.run_until_parked();
    let removals =
        asked.borrow().iter().filter(|r| matches!(r, Request::RemovePlugin { .. })).count();
    assert_eq!(removals, 1);
    cx.update(|_, cx| {
        let plugins = &shell.read(cx).plugins;
        assert!(plugins.dialog.is_some() && !plugins.busy);
        assert_eq!(plugins.error.as_deref(), Some("no daemon"));
    });
}

#[gpui_kit::test]
fn files_of_a_removed_service_are_shown_alone(cx: &mut TestAppContext) {
    let (shell, asked, cx) = open(cx, (true, false));
    let gone = Platform::stored("shown_gone").unwrap();
    cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            s.lib.texts = vec!["old search".into()];
            crate::library::show_service(s, gone, cx);
        })
    });
    let asked = asked.borrow();
    let Some(Request::Search { query: MediaQuery { platforms, text, .. } }) = asked.last() else {
        panic!("no search")
    };
    assert!(platforms == &[gone] && text.is_empty());
}
