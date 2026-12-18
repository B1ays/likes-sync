//! Only the library: what other devices on a desktop's home network may open
//! (the daemon answers everything else with 403 there).

use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::FolderNames;
use likes_core::model::{MediaQuery, MediaRecord, SearchResult, TagCount, TagKind};
use likes_gui::library::{self, Action, Host, Library, Then, Thumb};
use likes_gui::palette::Palette;
use likes_gui::ui::{self, Kind};
use serde::de::DeserializeOwned;

use crate::{backend, http};

pub struct LibraryOnly {
    lib: Library,
    folders: FolderNames,
    scroll: ScrollHandle,
}

impl LibraryOnly {
    pub fn new(folders: FolderNames, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { lib: Library::new(window, cx), folders, scroll: ScrollHandle::new() }
    }

    fn call<T: DeserializeOwned + 'static>(
        &mut self,
        method: &'static str,
        path: String,
        body: Option<String>,
        cx: &mut Context<Self>,
        then: Then<Self, T>,
    ) {
        cx.spawn(async move |this, cx| {
            let r = http::send(method, &path, body).await.ok().and_then(|t| serde_json::from_str(&t).ok());
            let _ = this.update(cx, |s, cx| then(s, r, cx));
        })
        .detach();
    }
}

impl Host for LibraryOnly {
    fn lib(&self) -> &Library {
        &self.lib
    }

    fn lib_mut(&mut self) -> &mut Library {
        &mut self.lib
    }

    fn folders(&self) -> &FolderNames {
        &self.folders
    }

    fn search(&mut self, query: MediaQuery, cx: &mut Context<Self>, then: Then<Self, SearchResult>) {
        let body = serde_json::to_string(&query).ok();
        self.call("POST", "/api/v1/search".into(), body, cx, then);
    }

    fn top_tags(&mut self, kind: TagKind, limit: usize, cx: &mut Context<Self>, then: Then<Self, Vec<TagCount>>) {
        self.call("GET", format!("/api/v1/tags?kind={}&limit={limit}", kind.as_str()), None, cx, then);
    }

    fn preview(&self, m: &MediaRecord, size: Thumb, _: &mut Context<Self>) -> Option<ImageSource> {
        backend::preview_url(m, size)
    }

    fn actions(&self, m: &MediaRecord) -> Vec<Action> {
        backend::file_actions(m)
    }

    fn scroll(&self) -> Option<ScrollHandle> {
        Some(self.scroll.clone())
    }

    fn reserved_width(&self) -> f32 {
        0.
    }

    fn compact_ok(&self) -> bool {
        true
    }
}

impl Render for LibraryOnly {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_dark(cx.theme().is_dark());
        let compact = library::is_compact(self, window);
        let page = library::render(self, &p, window, cx);
        let overlay = library::overlay(self, &p, window, cx);
        let sign_out_click: ui::Handler = Box::new(|_, _, cx| cx.spawn(async |_| http::sign_out().await).detach());
        let sign_out_btn = if compact {
            div()
                .id("sign-out")
                .size(px(40.))
                .rounded(px(8.))
                .border_1()
                .border_color(p.border)
                .bg(p.surf)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(ui::icon(IconName::ArrowLeft, 18., p.text))
                .on_click(sign_out_click)
        } else {
            ui::button("sign-out", &p, Kind::Normal, Some(IconName::ArrowLeft), "Выйти", sign_out_click)
        };
        let bar = div()
            .h(px(56.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(if compact { 10. } else { 12. }))
            .px(px(if compact { 16. } else { 32. }))
            .bg(p.side)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .size(px(28.))
                    .rounded(px(8.))
                    .bg(rgb(0xD64045))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui::icon(IconName::Heart, 16., white())),
            )
            .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child("Likes Sync"))
            .when(!compact, |d| d.child(ui::tag("библиотека", p.accent_text, p.accent_soft)))
            .child(div().flex_1())
            .child(sign_out_btn);
        div()
            .size_full()
            .font_family("Inter")
            .bg(p.bg)
            .text_color(p.text)
            .relative()
            .flex()
            .flex_col()
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(div().id("main").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(page))
                    .child(div().absolute().top_0().left_0().right_0().bottom_0().child(Scrollbar::vertical(&self.scroll))),
            )
            .children(overlay)
            // icons the phone panels use: the browser fetches each one the first
            // time it is drawn and does not redraw when it arrives, so draw them early
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(px(1.))
                    .overflow_hidden()
                    .opacity(0.01)
                    .children(likes_gui::shell::PRELOAD_ICONS.into_iter().map(|i| ui::icon(i, 1., p.text))),
            )
    }
}

