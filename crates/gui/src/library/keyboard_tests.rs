//! Keys pressed in the real interface, with a stand-in for the daemon.

use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{
    AppContext as _, Entity, Focusable as _, ImageSource, KeyUpEvent, Keystroke, Modifiers, Task,
    TestAppContext, VisualTestContext, point, px, size,
};
use likes_core::config::{LanguageChoice, Settings};
use likes_core::model::{DaemonStatus, MediaRecord, TagCount, TagKind};
use likes_core::protocol::{Request, Response};

use super::{Action, Suggestion, Thumb};
use crate::backend::{Backend, Caps, Msg, Reply};
use crate::shell::{Page, Shell};
use crate::viewer::Viewer;

struct Still;

impl Backend for Still {
    fn caps(&self) -> Caps {
        Caps {
            local: true,
            server: false,
            windows: true,
            font: "Arial",
            compact_ok: false,
            touch: false,
        }
    }
    fn call(&self, _: Request, _: &mut gpui_kit::App) -> Reply {
        Task::ready(Ok(Response::Error { message: "no daemon".into() }))
    }
    fn listen(&self, _: UnboundedSender<Msg>, _: &mut gpui_kit::App) {}
    fn preview(
        &self,
        _: &MediaRecord,
        _: Thumb,
        _: &mut gpui_kit::Context<Shell>,
    ) -> Option<ImageSource> {
        None
    }
    fn actions(&self, _: &MediaRecord) -> Vec<Action> {
        Vec::new()
    }
    fn open_url(&self, _: &str) {}
    fn copy_picture(&self, _: &MediaRecord, _: &mut gpui_kit::App) -> Task<Result<(), String>> {
        Task::ready(Ok(()))
    }
    fn copy_text(&self, _: &str, _: &mut gpui_kit::App) -> Result<(), String> {
        Ok(())
    }
}

fn file(id: i64) -> MediaRecord {
    serde_json::from_value(serde_json::json!({
        "id": id, "platform": "reddit", "source": "reddit_saved", "post_id": id.to_string(),
        "author": "author", "title": "title", "url": "https://example.com/a.png",
        "path": null, "category": null, "score": null, "size": null,
        "status": "done", "error": null, "downloaded_at": null,
    }))
    .unwrap()
}

/// The library page with two files.
fn library(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let mut shell = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            // the other tests expect the default language: keep it
            let settings =
                Settings { onboarding: false, language: LanguageChoice::Ru, ..Default::default() };
            let mut s = Shell::new(Rc::new(Still), settings, window, cx);
            s.page = Page::Library;
            s.lib.stale = false;
            s.lib.items = vec![file(1), file(2)];
            s.lib.total = 2;
            s
        });
        shell = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    cx.run_until_parked();
    (shell.unwrap(), cx)
}

fn open_viewer(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        shell.update(cx, |s, cx| crate::viewer::open(s, 1, window, cx));
    });
    cx.run_until_parked();
}

fn shown(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<i64> {
    shell.read_with(cx, |s, _| s.lib.viewer.as_ref().map(|v: &Viewer| v.id))
}

fn selected(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<i64> {
    shell.read_with(cx, |s, _| s.lib.selected)
}

#[gpui_kit::test]
fn tab_stays_in_the_viewer(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    open_viewer(&shell, cx);
    for keys in ["tab", "tab tab tab", "shift-tab"] {
        cx.simulate_keystrokes(keys);
        cx.update(|window, cx| {
            assert!(shell.read(cx).lib.viewer_focus.contains_focused(window, cx), "after {keys}");
        });
    }
    cx.simulate_keystrokes("right");
    assert_eq!(shown(&shell, cx), Some(2));
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(&shell, cx), None);
    // the grid has the keys again
    cx.simulate_keystrokes("left");
    assert_eq!(selected(&shell, cx), Some(1));
}

#[gpui_kit::test]
fn escape_goes_back_from_similar_pictures(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    shell.update(cx, |s, cx| {
        s.lib.texts = vec!["hello".into()];
        s.lib.selected = Some(2);
        super::show_similar(s, 2);
        cx.notify();
    });
    cx.run_until_parked();
    shell.update(cx, |s, cx| {
        assert_eq!(s.lib.similar_to(), Some(2));
        assert!(s.lib.texts.is_empty() && s.lib.items.is_empty());
        // the picture itself stays in the panel
        assert_eq!(s.lib.selected, Some(2));
        s.lib.items = vec![MediaRecord { variants: vec![file(6), file(7)], ..file(5) }, file(8)];
        s.lib.total = 2;
        super::similar::toggle_versions(&mut s.lib, 5);
        cx.notify();
    });
    let ids = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, _| s.lib.items.iter().map(|m| m.id).collect::<Vec<_>>())
    };
    assert_eq!(ids(cx), [5, 6, 7, 8]);
    cx.simulate_keystrokes("right right");
    assert_eq!(selected(&shell, cx), Some(6));
    shell.update(cx, |s, _| super::similar::toggle_versions(&mut s.lib, 5));
    assert_eq!((ids(cx), selected(&shell, cx)), (vec![5, 8], Some(5)));

    // pictures like one of these, then straight back to the library as it was
    shell.update(cx, |s, _| super::show_similar(s, 8));
    cx.simulate_keystrokes("escape");
    assert_eq!((ids(cx), selected(&shell, cx)), (vec![1, 2], Some(2)));
    shell.read_with(cx, |s, _| assert_eq!((s.lib.similar_to(), s.lib.texts.len()), (None, 1)));
}

#[gpui_kit::test]
fn escape_leaves_the_search_field(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    cx.update(|window, cx| {
        shell.read(cx).lib.input.clone().focus_handle(cx).focus(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("right");
    assert_eq!(selected(&shell, cx), None);
    cx.simulate_keystrokes("escape right");
    assert_eq!(selected(&shell, cx), Some(1));
}

#[gpui_kit::test]
fn arrows_choose_a_suggestion(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    cx.update(|window, cx| {
        shell.update(cx, |s, _| {
            s.lib.facets[2] = [("rain", 9), ("rainbow", 5), ("raincoat", 2)]
                .map(|(name, files)| TagCount { kind: TagKind::General, name: name.into(), files })
                .into();
        });
        shell.read(cx).lib.input.clone().focus_handle(cx).focus(window, cx);
    });
    let filters = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, _| s.lib.filters.iter().map(|t| t.name.clone()).collect::<Vec<_>>())
    };
    let reached = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, _| match &s.lib.reached {
            Some(Suggestion::Tag(t)) => t.name.clone(),
            Some(Suggestion::Text(t)) => format!("«{t}»"),
            Some(Suggestion::Words(t)) => format!("like {t}"),
            None => String::new(),
        })
    };
    cx.simulate_input("rai");
    // through the list and out at either end
    for (key, name) in [
        ("down", "rain"),
        ("down", "rainbow"),
        ("down", "raincoat"),
        ("down", ""),
        ("up", "raincoat"),
        ("up", "rainbow"),
    ] {
        cx.simulate_keystrokes(key);
        assert_eq!(reached(cx), name, "after {key}");
    }
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(filters(cx), ["rainbow"]);
    shell.read_with(cx, |s, cx| assert_eq!(s.lib.input.read(cx).value().as_ref(), ""));

    // the phrase found on pictures is the first line
    cx.simulate_input("rai");
    shell.update(cx, |s, cx| {
        s.lib.text_hits = Some(("rai".into(), 3));
        cx.notify();
    });
    cx.simulate_keystrokes("down");
    assert_eq!(reached(cx), "«rai»");
    // more typing forgets the choice, and Enter works on the text as before
    cx.simulate_input("n");
    assert_eq!(reached(cx), "");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(filters(cx), ["rainbow", "rain"]);
    // no card was chosen by these keys
    assert_eq!(selected(&shell, cx), None);
}

/// The model that finds pictures by a description is there.
fn with_words(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    let status: DaemonStatus = serde_json::from_value(serde_json::json!({
        "version": "0", "phase": "idle", "progress_done": 0, "progress_total": 0,
        "classifier_ready": true,
        "components": { "installed": ["siglip_text"], "gpu_required": false },
    }))
    .unwrap();
    cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.status = Some(status);
            cx.notify();
        });
        shell.read(cx).lib.input.clone().focus_handle(cx).focus(window, cx);
    });
    cx.run_until_parked();
}

fn described(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<String> {
    shell.read_with(cx, |s, _| s.lib.described().map(String::from))
}

#[gpui_kit::test]
fn a_description_is_chosen_from_the_list(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    with_words(&shell, cx);
    cx.simulate_input("cat, at the window");
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(described(&shell, cx).as_deref(), Some("cat, at the window"));
    shell.read_with(cx, |s, cx| assert_eq!(s.lib.input.read(cx).value().as_ref(), ""));

    // another one replaces it, and there is one way back to the library
    cx.simulate_input("a dog");
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(described(&shell, cx).as_deref(), Some("a dog"));
    cx.simulate_keystrokes("escape escape");
    cx.run_until_parked();
    assert_eq!(described(&shell, cx), None);
    shell.read_with(cx, |s, _| assert_eq!(s.lib.items.len(), 2));
}

#[gpui_kit::test]
fn enter_describes_when_there_is_nothing_else(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    with_words(&shell, cx);
    let hits = |n, cx: &mut VisualTestContext| {
        shell.update(cx, |s, cx| {
            let typed = s.lib.input.read(cx).value().to_string();
            s.lib.text_hits = Some((typed, n));
        });
    };
    // some pictures have this text
    cx.simulate_input("hello");
    hits(3, cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(described(&shell, cx), None);
    shell.read_with(cx, |s, _| assert_eq!(s.lib.texts, ["hello"]));
    // none has
    cx.simulate_input("sleeping cat");
    hits(0, cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(described(&shell, cx).as_deref(), Some("sleeping cat"));
}

#[gpui_kit::test]
fn escape_closes_the_suggestions_first(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    let input = shell.read_with(cx, |s, cx| s.lib.input.focus_handle(cx));
    cx.update(|window, cx| {
        shell.update(cx, |s, _| {
            s.lib.facets[2] =
                vec![TagCount { kind: TagKind::General, name: "rain".into(), files: 9 }];
        });
        input.focus(window, cx);
    });
    let state = |cx: &mut VisualTestContext| {
        let (closed, reached) =
            shell.read_with(cx, |s, _| (s.lib.list_closed, s.lib.reached.is_some()));
        (closed, reached, cx.update(|window, _| input.is_focused(window)))
    };
    cx.simulate_input("ra");
    cx.simulate_keystrokes("down");
    assert_eq!(state(cx), (false, true, true));
    // the list goes, the field keeps the focus and the text
    cx.simulate_keystrokes("escape");
    assert_eq!(state(cx), (true, false, true));
    shell.read_with(cx, |s, cx| assert_eq!(s.lib.input.read(cx).value().as_ref(), "ra"));
    // an arrow or typing brings it back
    cx.simulate_keystrokes("down");
    assert_eq!(state(cx), (false, true, true));
    cx.simulate_keystrokes("escape");
    cx.simulate_input("i");
    assert_eq!(state(cx), (false, false, true));
    // the second press leaves the field
    cx.simulate_keystrokes("escape escape");
    assert_eq!(state(cx), (true, false, false));
}

#[gpui_kit::test]
fn a_click_elsewhere_closes_the_suggestions(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    cx.update(|window, cx| {
        shell.update(cx, |s, _| {
            s.lib.facets[2] =
                vec![TagCount { kind: TagKind::General, name: "rain".into(), files: 9 }];
        });
        shell.read(cx).lib.input.clone().focus_handle(cx).focus(window, cx);
    });
    cx.simulate_input("ra");
    let field = shell.read_with(cx, |s, _| s.lib.field_box.get());
    let click = |cx: &mut VisualTestContext, x: f32, y: f32| {
        cx.simulate_click(field.origin + point(px(x), px(y)), Modifiers::default());
        cx.run_until_parked();
        shell.read_with(cx, |s, _| s.lib.list_closed)
    };
    // the field itself keeps the list, the page under it and the sidebar do not
    assert!(!click(cx, 60., 19.));
    assert!(click(cx, 60., 300.));
    assert!(!click(cx, 60., 19.));
    assert!(click(cx, -100., 300.));
    // a click on a suggestion still takes it
    assert!(!click(cx, 60., 19.));
    click(cx, 60., 58.);
    shell.read_with(cx, |s, _| {
        assert_eq!(s.lib.filters.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["rain"])
    });
}

/// Presses Tab until the grid has the focus; how many presses that took.
fn tab_to_grid(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> usize {
    for presses in 1..60 {
        cx.simulate_keystrokes("tab");
        if cx.update(|window, cx| shell.read(cx).lib.grid_focus.is_focused(window)) {
            return presses;
        }
    }
    panic!("Tab never reaches the grid");
}

#[gpui_kit::test]
fn tab_goes_from_the_sidebar_to_the_grid(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    // five pages of the sidebar and its toggle, the search, the folders, the sort list
    assert!(tab_to_grid(&shell, cx) >= 9);
    // the whole grid is framed, no card is chosen yet
    let framed = |cx: &mut VisualTestContext| shell.read_with(cx, |s, _| s.lib.grid_ring.get());
    assert!(framed(cx));
    assert_eq!(selected(&shell, cx), None);
    // the first arrow takes the frame away and chooses the first card
    cx.simulate_keystrokes("right");
    assert!(!framed(cx));
    assert_eq!(selected(&shell, cx), Some(1));
    cx.simulate_keystrokes("right");
    assert_eq!(selected(&shell, cx), Some(2));
    cx.simulate_keystrokes("enter");
    assert_eq!(shown(&shell, cx), Some(2));
}

#[gpui_kit::test]
fn the_folders_are_one_stop_with_arrows_inside(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    let folder = |cx: &mut VisualTestContext| shell.read_with(cx, |s, _| s.lib.folder);
    // Tab until the arrows move the folders
    let mut stops = 0;
    while folder(cx).is_none() {
        stops += 1;
        assert!(stops < 30, "Tab never reaches the folders");
        cx.simulate_keystrokes("tab right");
    }
    let first = folder(cx);
    // the focus went along with the choice
    cx.simulate_keystrokes("right");
    assert_ne!(folder(cx), first);
    cx.simulate_keystrokes("left left");
    assert_eq!(folder(cx), None);
}

#[gpui_kit::test]
fn a_long_page_scrolls_to_the_focus(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    cx.simulate_resize(size(px(1100.), px(360.)));
    shell.update(cx, |s, cx| {
        s.page = Page::Settings;
        cx.notify();
    });
    cx.run_until_parked();
    let scrolled = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, _| f32::from(s.main_scroll.offset().y))
    };
    assert_eq!(scrolled(cx), 0.);
    for _ in 0..20 {
        cx.simulate_keystrokes("tab");
    }
    assert!(scrolled(cx) < 0., "the page stayed at the top");
}

#[gpui_kit::test]
fn only_the_cards_scroll(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    cx.simulate_resize(size(px(1100.), px(700.)));
    shell.update(cx, |s, cx| {
        s.lib.items = (1..=60).map(file).collect();
        s.lib.total = 60;
        cx.notify();
    });
    cx.run_until_parked();
    let area = shell.read_with(cx, |s, _| s.main_scroll.bounds());
    // under the title and the search, between the two panels, down to the window's edge
    assert!(area.top() > px(120.) && area.bottom() == px(700.), "{area:?}");
    assert!(area.left() > px(400.) && area.right() < px(820.), "{area:?}");
    let offset = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, _| f32::from(s.main_scroll.offset().y))
    };
    let wheel = |cx: &mut VisualTestContext, x: f32, y: f32| {
        cx.simulate_event(gpui_kit::ScrollEvent {
            position: point(px(x), px(y)),
            delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-100.))),
            ..Default::default()
        });
        cx.run_until_parked();
    };
    wheel(cx, 600., 40.);
    assert_eq!(offset(cx), 0.);
    wheel(cx, 600., 500.);
    assert!(offset(cx) < 0.);
    // the last card can be brought into view
    shell.update(cx, |s, _| super::grid::reveal(s, 59));
    let max = shell.read_with(cx, |s, _| f32::from(s.main_scroll.max_offset().y));
    assert!(max + offset(cx) < 40., "{max} {}", offset(cx));
}

/// Enter as a person presses it: a button clicks when the key comes up.
fn press_enter(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("enter");
    cx.simulate_event(KeyUpEvent { keystroke: Keystroke::parse("enter").unwrap() });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn enter_presses_what_tab_has_reached(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    // back from the library page: the last page of the sidebar
    cx.simulate_keystrokes("shift-tab");
    press_enter(cx);
    assert!(shell.read_with(cx, |s, _| s.page == Page::Settings));
}

/// Clicks along the row of the search field and the folders, each time with the focus
/// on `start`, until `hit` tells that the click did something. False: it never did.
fn click_along_toolbar(
    shell: &Entity<Shell>,
    cx: &mut VisualTestContext,
    start: &gpui_kit::FocusHandle,
    hit: impl Fn(&Entity<Shell>, &mut VisualTestContext) -> bool,
) -> bool {
    for y in [124., 140., 108.] {
        for x in (250..1900).step_by(40) {
            cx.update(|window, cx| start.focus(window, cx));
            cx.run_until_parked();
            cx.simulate_click(point(px(x as f32), px(y)), Modifiers::default());
            cx.run_until_parked();
            if hit(shell, cx) {
                return true;
            }
        }
    }
    false
}

#[gpui_kit::test]
fn a_click_on_a_folder_gives_the_grid_the_keys(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    let search = shell.read_with(cx, |s, cx| s.lib.input.focus_handle(cx));
    let folder = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, _| s.lib.folder.is_some())
    };
    assert!(click_along_toolbar(&shell, cx, &search, folder), "no folder was clicked");
    // the search field had the focus; the folder itself does not take it
    cx.update(|window, cx| assert!(shell.read(cx).lib.focus.is_focused(window)));
}

#[gpui_kit::test]
fn a_click_on_the_search_field_stays_there(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    let page = shell.read_with(cx, |s, _| s.lib.focus.clone());
    let in_search = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
        cx.update(|window, cx| shell.read(cx).lib.input.focus_handle(cx).is_focused(window))
    };
    assert!(click_along_toolbar(&shell, cx, &page, in_search), "the field never got the focus");
}
