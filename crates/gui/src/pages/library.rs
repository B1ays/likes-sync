//! Library page: the shared view (crate::library) on top of the daemon connection.

use gpui_kit::*;
use likes_core::config::FolderNames;
use likes_core::model::{
    AiLevel, MediaQuery, MediaRecord, Platform, SearchResult, TagCount, TagKind, TagRef,
};
use likes_core::protocol::{Request, Response};
use likes_core::t;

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

    fn platforms(&self) -> Vec<Platform> {
        let files = self.stats.iter().flat_map(|st| &st.by_platform).map(|row| row.platform);
        Platform::all().chain(files.filter(|p| !p.is_known())).collect()
    }

    fn platform_files(&self, platform: Platform) -> Option<u64> {
        self.stats
            .as_ref()?
            .by_platform
            .iter()
            .find(|row| row.platform == platform)
            .map(|row| row.pictures)
    }

    fn search(
        &mut self,
        query: MediaQuery,
        cx: &mut Context<Self>,
        then: Then<Self, SearchResult>,
    ) {
        self.request(Request::Search { query }, cx, move |s, r, cx| {
            then(s, if let Response::Search(x) = r { Some(x) } else { None }, cx)
        });
    }

    fn top_tags(
        &mut self,
        kind: TagKind,
        limit: usize,
        cx: &mut Context<Self>,
        then: Then<Self, Vec<TagCount>>,
    ) {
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

    fn open_url(&self, url: &str) {
        self.backend.open_url(url);
    }

    fn copy_picture(&mut self, m: &MediaRecord, cx: &mut Context<Self>) {
        let task = self.backend.clone().copy_picture(m, cx);
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| s.notify_copied(r, t!(library.picture_copied), cx));
        })
        .detach();
    }

    fn copy_link(&mut self, m: &MediaRecord, cx: &mut Context<Self>) {
        match crate::library::post_url(m) {
            Some(url) => self.copy_text(&url, t!(library.link_copied), cx),
            None => self.notify_copied(Err(t!(library.no_link).into()), "", cx),
        }
    }

    fn copy_picture_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.copy_text(text, t!(library.text_copied), cx);
    }

    fn show_copy(&mut self, id: i64, cx: &mut Context<Self>, then: Then<Self, MediaRecord>) {
        self.request(Request::ShowCopy { id }, cx, move |s, r, cx| {
            then(s, if let Response::Media(mut m) = r { m.pop() } else { None }, cx)
        });
    }

    fn separate_copies(&mut self, id: i64, cx: &mut Context<Self>, then: Then<Self, ()>) {
        self.request(Request::SeparateCopies { id }, cx, move |s, r, cx| {
            // the numbers next to the services change
            s.refresh_stats(cx);
            then(s, matches!(r, Response::Ok).then_some(()), cx)
        });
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

    fn touch(&self) -> bool {
        self.caps.touch
    }

    fn finds_similar(&self) -> bool {
        self.settings.ai() == AiLevel::Full
    }

    fn preparing(&self) -> Option<(u64, u64)> {
        let st = self.status.as_ref().filter(|st| st.looking_total > 0)?;
        Some((st.looking_done, st.looking_total))
    }

    fn builtin_viewer(&self) -> bool {
        self.settings.viewer == likes_core::config::ViewerChoice::Builtin
    }

    fn image_size(&self, src: &ImageSource, cx: &App) -> Option<Size<DevicePixels>> {
        let ImageSource::Resource(r) = src else { return None };
        self.images.read(cx).size_of(r)
    }
}

/// Start the visible file first. The next and previous files reuse the same cache.
fn viewer_indices(index: usize, len: usize) -> impl Iterator<Item = usize> {
    [0, 1, -1]
        .into_iter()
        .filter_map(move |step| index.checked_add_signed(step).filter(|&j| j < len))
}

pub(crate) fn preload_viewer(s: &Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let active =
        s.lib.viewer.as_ref().filter(|_| s.compact && s.page == crate::shell::Page::Library);
    let index = active.and_then(|v| s.lib.items.iter().position(|m| m.id == v.id));
    if index.is_none() && !s.images.read(cx).has_viewer_images() {
        return;
    }
    let sources: Vec<_> = index
        .into_iter()
        .flat_map(|i| viewer_indices(i, s.lib.items.len()))
        .filter_map(|j| match s.preview(&s.lib.items[j], Thumb::Original, cx)? {
            ImageSource::Resource(r) => Some(r),
            _ => None,
        })
        .collect();
    s.images.update(cx, |images, cx| images.preload_viewer(&sources, window, cx));
}

/// Shows files with exactly this tag (from Storage or a chip elsewhere).
pub fn show_tag(s: &mut Shell, kind: TagKind, name: String, cx: &mut Context<Shell>) {
    s.lib.forget_similar();
    s.lib.filters = vec![TagRef { kind, name }];
    s.lib.platforms.clear();
    s.lib.folder = None;
    s.page = crate::shell::Page::Library;
    crate::library::search(s, false, cx);
}

#[cfg(test)]
mod tests {
    use super::viewer_indices;

    #[test]
    fn preload_only_immediate_neighbors_without_wrapping() {
        let indices = |i, n| viewer_indices(i, n).collect::<Vec<_>>();
        assert_eq!(indices(0, 1), [0]);
        assert_eq!(indices(0, 60), [0, 1]);
        assert_eq!(indices(15, 60), [15, 16, 14]);
        assert_eq!(indices(59, 60), [59, 58]);
        assert_eq!(indices(59, 120), [59, 60, 58]);
    }
}
