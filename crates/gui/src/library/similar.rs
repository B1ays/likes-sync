//! Pictures like the chosen one: the library shows only them until the way back is taken.

use std::collections::HashSet;

use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{FolderKind, MediaRecord, Platform, SimilarFacets, TagCount, TagRef};
use likes_core::t;

use super::{Host, KINDS, Library, Thumb, file_name};
use crate::fmt;
use crate::palette::Palette;
use crate::ui::{self, Extra, Kind, TabStop as _, on};

/// The library is searched among the pictures like this one.
pub(crate) struct Similar {
    pub source: MediaRecord,
    /// The pictures looked for before this one, to come back to them.
    trail: Vec<MediaRecord>,
    pub facets: [Vec<TagCount>; 3],
    platforms: Vec<(Platform, u64)>,
    /// Cards that show the other versions of the picture next to them.
    expanded: HashSet<i64>,
    /// How many pictures were ready for it at the last search.
    pub searched_at: u64,
    before: Before,
}

/// The library as it was left.
struct Before {
    filters: Vec<TagRef>,
    texts: Vec<String>,
    folder: Option<FolderKind>,
    platforms: Vec<Platform>,
    oldest_first: bool,
    items: Vec<MediaRecord>,
    total: u64,
    selected: Option<i64>,
    scroll: Point<Pixels>,
    /// Files have come or changed since.
    stale: bool,
}

impl Similar {
    pub fn platform_files(&self, platform: Platform) -> u64 {
        self.platforms.iter().find(|(p, _)| *p == platform).map_or(0, |(_, n)| *n)
    }

    /// Another copy of a card's picture is shown on it.
    pub fn shows_instead(&mut self, old: i64, new: i64) {
        if self.expanded.remove(&old) {
            self.expanded.insert(new);
        }
    }

    pub fn library_changed(&mut self) {
        self.before.stale = true;
    }

    pub fn found(&mut self, facets: SimilarFacets) {
        self.facets = KINDS.map(|k| facets.tags.iter().filter(|t| t.kind == k).cloned().collect());
        self.platforms = facets.platforms.into_iter().map(|p| (p.platform, p.files)).collect();
    }

    /// The cards with the versions the user has unfolded after them.
    pub fn unfold(&self, items: Vec<MediaRecord>) -> Vec<MediaRecord> {
        items
            .into_iter()
            .flat_map(|m| {
                let versions =
                    if self.expanded.contains(&m.id) { m.variants.clone() } else { Vec::new() };
                std::iter::once(m).chain(versions)
            })
            .collect()
    }
}

impl Library {
    /// A shown file, or the one that similar pictures are looked for.
    pub fn file(&self, id: i64) -> Option<&MediaRecord> {
        self.items.iter().chain(self.similar.as_ref().map(|s| &s.source)).find(|m| m.id == id)
    }

    /// Tags to choose from: characters, fandoms, content tags.
    pub(super) fn tags(&self) -> &[Vec<TagCount>; 3] {
        self.similar.as_ref().map_or(&self.facets, |s| &s.facets)
    }

    /// The file that similar pictures are shown for.
    pub fn similar_to(&self) -> Option<i64> {
        self.similar.as_ref().map(|s| s.source.id)
    }

    fn filtered(&self) -> bool {
        self.folder.is_some()
            || !(self.filters.is_empty() && self.texts.is_empty() && self.platforms.is_empty())
    }

    /// Nothing is like the picture, whatever the filters.
    pub(super) fn none_similar(&self) -> bool {
        self.similar.is_some() && self.items.is_empty() && !self.loading && !self.filtered()
    }

    /// The whole library is to be searched from now on.
    pub fn forget_similar(&mut self) {
        self.similar = None;
        self.by_date = false;
    }
}

/// Shows pictures like this file in place of the library.
pub fn show_similar<H: Host>(s: &mut H, id: i64) {
    let scroll = s.scroll();
    let lib = s.lib_mut();
    if lib.similar_to() == Some(id) {
        return;
    }
    let trail = lib.similar.iter().flat_map(|x| &x.trail);
    let Some(source) = lib.file(id).or_else(|| trail.rev().find(|m| m.id == id)).cloned() else {
        return;
    };
    let (before, trail) = match lib.similar.take() {
        Some(mut old) => {
            old.trail.retain(|m| m.id != old.source.id && m.id != id);
            old.trail.push(old.source);
            (old.before, old.trail)
        }
        None => {
            let before = Before {
                filters: std::mem::take(&mut lib.filters),
                texts: std::mem::take(&mut lib.texts),
                folder: lib.folder,
                platforms: std::mem::take(&mut lib.platforms),
                oldest_first: lib.oldest_first,
                items: std::mem::take(&mut lib.items),
                total: lib.total,
                selected: lib.selected,
                scroll: scroll.as_ref().map(|h| h.offset()).unwrap_or_default(),
                stale: false,
            };
            (before, Vec::new())
        }
    };
    lib.filters.clear();
    lib.texts.clear();
    lib.platforms.clear();
    lib.folder = None;
    lib.oldest_first = false;
    lib.by_date = false;
    lib.items.clear();
    lib.total = 0;
    lib.selected = Some(id);
    lib.viewer = None;
    lib.sheet = None;
    lib.similar = Some(Similar {
        source,
        trail,
        facets: Default::default(),
        platforms: Vec::new(),
        expanded: HashSet::new(),
        searched_at: 0,
        before,
    });
    lib.search_again = true;
    // nothing is drawn as missing before the search begins
    lib.loading = true;
    if let Some(h) = scroll {
        h.set_offset(Point::default());
    }
}

/// Back to the library as it was.
pub fn leave_similar<H: Host>(s: &mut H) {
    let scroll = s.scroll();
    let lib = s.lib_mut();
    let Some(Similar { before, .. }) = lib.similar.take() else { return };
    lib.filters = before.filters;
    lib.texts = before.texts;
    lib.folder = before.folder;
    lib.platforms = before.platforms;
    lib.oldest_first = before.oldest_first;
    lib.by_date = false;
    lib.items = before.items;
    lib.total = before.total;
    lib.selected = before.selected;
    lib.viewer = None;
    lib.sheet = None;
    // an answer still on its way is about the similar ones
    lib.generation += 1;
    lib.loading = false;
    lib.search_again = before.stale;
    if let Some(h) = scroll {
        h.set_offset(before.scroll);
    }
}

/// Shows or hides the other versions of a card's picture after it.
pub(super) fn toggle_versions(lib: &mut Library, id: i64) {
    let Some(similar) = &mut lib.similar else { return };
    let Some(i) = lib.items.iter().position(|m| m.id == id) else { return };
    let versions = lib.items[i].variants.clone();
    if similar.expanded.remove(&id) {
        lib.items.retain(|m| !versions.iter().any(|v| v.id == m.id));
        lib.total -= versions.len() as u64;
        if versions.iter().any(|v| Some(v.id) == lib.selected) {
            lib.selected = Some(id);
        }
    } else {
        similar.expanded.insert(id);
        lib.total += versions.len() as u64;
        lib.items.splice(i + 1..i + 1, versions);
    }
}

/// The button that looks for pictures like this one; not on the picture they are shown for.
pub(crate) fn similar_button<H: Host>(
    s: &H,
    p: &Palette,
    id: &'static str,
    m: &MediaRecord,
    cx: &mut Context<H>,
) -> Option<Stateful<Div>> {
    let file = m.id;
    (s.finds_similar() && s.lib().similar_to() != Some(file)).then(|| {
        let click = on(cx, move |s: &mut H, _, _| show_similar(s, file));
        ui::extra_button(id, p, Extra::Pictures, t!(library.similar), click)
    })
}

/// What is looked for, in the search field.
pub(super) fn token<H: Host>(s: &H, p: &Palette, cx: &mut Context<H>) -> Option<Div> {
    let source = &s.lib().similar.as_ref()?.source;
    let preview = s.preview(source, Thumb::Small, cx);
    Some(
        div()
            .min_w_0()
            .max_w(relative(0.65))
            .flex()
            .items_center()
            .gap(px(6.))
            .p(px(2.))
            .pr(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.border)
            .text_size(px(13.))
            .child(
                div()
                    .size(px(22.))
                    .flex_none()
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(p.thumbs[0])
                    .when_some(preview, |d, x| {
                        d.child(img(x).size_full().object_fit(ObjectFit::Cover))
                    }),
            )
            .child(
                div().min_w_0().truncate().child(t!(library.similar_to, name = file_name(source))),
            )
            .child(
                div()
                    .id("rm-similar")
                    .flex_none()
                    .tab_to(p, p.surf)
                    .cursor_pointer()
                    .child(ui::icon(IconName::Close, 11., p.muted))
                    .on_click(on(cx, |s: &mut H, _, _| leave_similar(s))),
            ),
    )
}

/// The line over the grid: how many there are, and the way back.
pub(super) fn heading<H: Host>(s: &H, p: &Palette, cx: &mut Context<H>) -> Div {
    let lib = s.lib();
    let known = !(lib.loading && lib.items.is_empty());
    div()
        .flex()
        .justify_between()
        .gap(px(12.))
        .text_size(px(13.))
        .child(div().flex().gap(px(4.)).text_color(p.muted).when(known, |d| {
            d.child(t!(library.similar_found)).child(
                div().font_weight(FontWeight::BOLD).text_color(p.text).child(fmt::files(lib.total)),
            )
        }))
        .child(
            ui::link(
                "whole-library",
                p,
                t!(library.whole),
                on(cx, |s: &mut H, _, _| leave_similar(s)),
            )
            .font_weight(FontWeight::MEDIUM),
        )
}

/// Some pictures cannot be found yet.
pub(super) fn preparing<H: Host>(s: &H, p: &Palette) -> Option<Div> {
    s.lib().similar.as_ref()?;
    let (done, total) = s.preparing()?;
    Some(
        ui::card(p)
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().child(t!(library.similar_preparing)))
                    .child(div().flex_none().text_size(px(12.)).text_color(p.muted).child(t!(
                        library.similar_ready,
                        done = fmt::num(done),
                        total = fmt::num(total)
                    ))),
            )
            .child(ui::progress(p, done as f32 / total.max(1) as f32).h(px(4.))),
    )
}

/// Nothing in the library is close enough.
pub(super) fn none_found<H: Host>(p: &Palette, cx: &mut Context<H>) -> Div {
    ui::card(p)
        .px(px(24.))
        .py(px(56.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .child(ui::extra_icon(Extra::Pictures, 32., p.muted))
        .child(ui::h2(t!(library.similar_none)).mt(px(6.)))
        .child(
            ui::sub(p, t!(library.similar_none_note))
                .max_w(px(300.))
                .text_center()
                .line_height(px(20.)),
        )
        .child(
            ui::button(
                "whole-library-button",
                p,
                Kind::Normal,
                None,
                t!(library.whole),
                on(cx, |s: &mut H, _, _| leave_similar(s)),
            )
            .mt(px(8.)),
        )
}

/// On a card that stands for several versions of a picture.
pub(super) fn versions<H: Host>(
    s: &H,
    p: &Palette,
    m: &MediaRecord,
    cx: &mut Context<H>,
) -> Option<Stateful<Div>> {
    let similar = s.lib().similar.as_ref().filter(|_| !m.variants.is_empty())?;
    let label = if similar.expanded.contains(&m.id) {
        t!(library.hide_versions).to_string()
    } else {
        t!(library.more_versions, n = m.variants.len() as u64)
    };
    let id = m.id;
    Some(
        div()
            .id(("versions", id as u64))
            .absolute()
            .left(px(6.))
            .bottom(px(6.))
            .px(px(7.))
            .py(px(1.))
            .rounded_full()
            .bg(p.surf)
            .text_color(p.text)
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|d| d.bg(p.seg))
            .child(label)
            .on_click(cx.listener(move |s: &mut H, _: &ClickEvent, _, cx| {
                // the card under it would open the picture
                cx.stop_propagation();
                toggle_versions(s.lib_mut(), id);
                cx.notify();
            })),
    )
}
