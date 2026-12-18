//! Library page: the shared view (likes_gui::library) on top of the daemon connection.

use gpui_kit::component::IconName;
use gpui_kit::*;
use likes_core::config::FolderNames;
use likes_core::model::{MediaQuery, MediaRecord, SearchResult, TagCount, TagKind, TagRef};
use likes_gui::library::{Host, Then, Thumb};
pub use likes_gui::library::{Library, render};
use likes_ipc::{Request, Response};

use crate::palette::Palette;
use crate::shell::Shell;
use crate::thumbs;
use crate::ui::{self, Kind};

impl Host for Shell {
    fn lib(&self) -> &Library {
        &self.lib
    }

    fn lib_mut(&mut self) -> &mut Library {
        &mut self.lib
    }

    fn folders(&self) -> &FolderNames {
        &self.settings.classifier.folders
    }

    fn search(&mut self, query: MediaQuery, cx: &mut Context<Self>, then: Then<Self, SearchResult>) {
        self.request(Request::Search { query }, cx, move |s, r, cx| {
            then(s, if let Response::Search(x) = r { Some(x) } else { None }, cx)
        });
    }

    fn top_tags(&mut self, kind: TagKind, limit: usize, cx: &mut Context<Self>, then: Then<Self, Vec<TagCount>>) {
        self.request(Request::TopTags { kind: Some(kind), limit }, cx, move |s, r, cx| {
            then(s, if let Response::Tags(x) = r { Some(x) } else { None }, cx)
        });
    }

    fn preview(&self, m: &MediaRecord, size: Thumb, cx: &mut Context<Self>) -> Option<ImageSource> {
        let size = match size {
            Thumb::Grid => thumbs::Size::Grid,
            Thumb::Detail => thumbs::Size::Detail,
        };
        thumbs::get(self, m.path.as_deref()?, size, cx).map(ImageSource::from)
    }

    fn actions(&self, m: &MediaRecord, p: &Palette) -> Vec<AnyElement> {
        let path = m.path.clone().unwrap_or_default();
        let (p1, p2) = (path.clone(), path);
        let mut out = vec![
            ui::button("lib-open", p, Kind::Normal, Some(IconName::File), "Открыть", Box::new(move |_, _, _| ui::open_file(&p1))).into_any_element(),
            ui::button("lib-folder", p, Kind::Normal, Some(IconName::Folder), "В папке", Box::new(move |_, _, _| ui::show_in_folder(&p2))).into_any_element(),
        ];
        if let Some(link) = likes_gui::library::post_url(m) {
            out.push(ui::button("lib-post", p, Kind::Normal, Some(IconName::ExternalLink), "Пост", Box::new(move |_, _, _| ui::open_file(&link))).into_any_element());
        }
        out
    }

    fn reserved_width(&self) -> f32 {
        // the sidebar
        220.
    }
}

/// Shows files with exactly this tag (from Storage or a chip elsewhere).
pub fn show_tag(s: &mut Shell, kind: TagKind, name: String, cx: &mut Context<Shell>) {
    s.lib.filters = vec![TagRef { kind, name }];
    s.lib.folder = None;
    s.page = crate::shell::Page::Library;
    likes_gui::library::search(s, false, cx);
}
