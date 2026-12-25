//! Keys pressed in the real interface, with a stand-in for the daemon.

use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{
    AppContext as _, Entity, Focusable as _, ImageSource, Task, TestAppContext, VisualTestContext,
};
use likes_core::config::{LanguageChoice, Settings};
use likes_core::model::MediaRecord;
use likes_core::protocol::{Request, Response};

use super::{Action, Thumb};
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
            assert!(shell.read(cx).lib.viewer_focus.is_focused(window), "after {keys}");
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
fn escape_leaves_the_sort_list(cx: &mut TestAppContext) {
    let (shell, cx) = library(cx);
    // the search field, then the sort list
    cx.simulate_keystrokes("tab tab");
    cx.update(|window, cx| {
        assert!(!shell.read(cx).lib.focus.is_focused(window));
    });
    cx.simulate_keystrokes("escape right");
    assert_eq!(selected(&shell, cx), Some(1));
}
