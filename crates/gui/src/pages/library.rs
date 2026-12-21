//! Library page: the shared view (crate::library) on top of the daemon connection.

use gpui_kit::*;
use likes_core::config::FolderNames;
use likes_core::model::{MediaQuery, MediaRecord, Platform, SearchResult, TagCount, TagKind, TagRef};
use likes_core::protocol::{Request, Response};

use crate::library::{Action, Host, Then, Thumb};
pub use crate::library::{Library, render};
use crate::shell::Shell;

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

    fn platform_files(&self, platform: Platform) -> Option<u64> {
        self.stats.as_ref()?.by_platform.iter().find(|row| row.platform == platform).map(|row| row.files)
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
        self.backend.clone().preview(m, size, cx)
    }

    fn actions(&self, m: &MediaRecord) -> Vec<Action> {
        self.backend.actions(m)
    }

    fn scroll(&self) -> Option<ScrollHandle> {
        Some(self.main_scroll.clone())
    }

    fn reserved_width(&self) -> f32 {
        // the sidebar
        if self.compact { 0. } else { 220. }
    }

    fn compact_ok(&self) -> bool {
        self.caps.compact_ok
    }

    fn builtin_viewer(&self) -> bool {
        self.settings.viewer == likes_core::config::ViewerChoice::Builtin
    }

    fn image_size(&self, src: &ImageSource, cx: &App) -> Option<Size<DevicePixels>> {
        let ImageSource::Resource(r) = src else { return None };
        self.images.read(cx).size_of(r)
    }
}

/// Shows files with exactly this tag (from Storage or a chip elsewhere).
pub fn show_tag(s: &mut Shell, kind: TagKind, name: String, cx: &mut Context<Shell>) {
    s.lib.filters = vec![TagRef { kind, name }];
    s.lib.folder = None;
    s.page = crate::shell::Page::Library;
    crate::library::search(s, false, cx);
}
