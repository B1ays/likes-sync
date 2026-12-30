//! Pictures like the chosen one or like a description: the library shows only them until the
//! way back is taken.

use std::collections::HashSet;

use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{FolderKind, MediaRecord, Platform, SimilarFacets, TagCount, TagRef};
use likes_core::t;

use super::search::search;
use super::{Host, KINDS, Library, Thumb, file_name};
use crate::fmt;
use crate::palette::Palette;
use crate::ui::{self, Extra, Kind, TabStop as _, on};

/// What the shown pictures are like.
#[expect(clippy::large_enum_variant, reason = "there are only a few of them")]
#[derive(Clone)]
pub(crate) enum Source {
    Picture(MediaRecord),
    /// A description in the user's words.
    Words(String),
}

impl Source {
    fn picture(&self) -> Option<&MediaRecord> {
        match self {
            Self::Picture(m) => Some(m),
            Self::Words(_) => None,
        }
    }

    pub fn picture_mut(&mut self) -> Option<&mut MediaRecord> {
        match self {
            Self::Picture(m) => Some(m),
            Self::Words(_) => None,
        }
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Picture(a), Self::Picture(b)) => a.id == b.id,
            (Self::Words(a), Self::Words(b)) => a == b,
            _ => false,
        }
    }
}

/// The library is searched among the pictures like this one.
pub(crate) struct Similar {
    pub source: Source,
    /// What was looked for before this, to come back to it.
    trail: Vec<Source>,
    /// Tags that mean the same as the description.
    suggested: Vec<TagCount>,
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

    pub fn found(&mut self, facets: SimilarFacets, suggested: Vec<TagCount>) {
        self.suggested = suggested;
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
        let source = self.similar.as_ref().and_then(|s| s.source.picture());
        self.items.iter().chain(source).find(|m| m.id == id)
    }

    /// Tags to choose from: characters, fandoms, content tags.
    pub(super) fn tags(&self) -> &[Vec<TagCount>; 3] {
        self.similar.as_ref().map_or(&self.facets, |s| &s.facets)
    }

    /// The file that similar pictures are shown for.
    pub fn similar_to(&self) -> Option<i64> {
        self.similar.as_ref()?.source.picture().map(|m| m.id)
    }

    /// The description that pictures are shown for.
    pub fn described(&self) -> Option<&str> {
        match &self.similar.as_ref()?.source {
            Source::Words(words) => Some(words),
            Source::Picture(_) => None,
        }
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
    let lib = s.lib();
    let mut trail = lib.similar.iter().flat_map(|x| &x.trail).rev().filter_map(Source::picture);
    let Some(source) = lib.file(id).or_else(|| trail.find(|m| m.id == id)).cloned() else {
        return;
    };
    show(s, Source::Picture(source));
}

/// Shows pictures that look like these words in place of the library.
pub fn show_described<H: Host>(s: &mut H, words: &str) {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if !words.is_empty() {
        show(s, Source::Words(words));
    }
}

fn show<H: Host>(s: &mut H, source: Source) {
    let scroll = s.scroll();
    let lib = s.lib_mut();
    if lib.similar.as_ref().is_some_and(|x| x.source.same(&source)) {
        return;
    }
    let (before, trail) = match lib.similar.take() {
        Some(mut old) => {
            old.trail.retain(|x| !x.same(&old.source) && !x.same(&source));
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
    lib.selected = source.picture().map(|m| m.id);
    lib.viewer = None;
    lib.sheet = None;
    lib.similar = Some(Similar {
        source,
        trail,
        suggested: Vec::new(),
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
    let (sign, name) = match &s.lib().similar.as_ref()?.source {
        Source::Words(words) => {
            let icon = ui::extra_icon(Extra::Look, 14., p.muted);
            (div().flex_none().p(px(4.)).child(icon), format!("«{words}»"))
        }
        Source::Picture(source) => {
            let preview = s.preview(source, Thumb::Small, cx);
            let sign = div()
                .size(px(22.))
                .flex_none()
                .rounded(px(4.))
                .overflow_hidden()
                .bg(p.thumbs[0])
                .when_some(preview, |d, x| {
                    d.child(img(x).size_full().object_fit(ObjectFit::Cover))
                });
            (sign, t!(library.similar_to, name = file_name(source)))
        }
    };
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
            .child(sign)
            .child(div().min_w_0().truncate().child(name))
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
    let found = if lib.described().is_some() {
        t!(library.described_found)
    } else {
        t!(library.similar_found)
    };
    let line = div()
        .flex()
        .justify_between()
        .gap(px(12.))
        .text_size(px(13.))
        .child(div().flex().gap(px(4.)).text_color(p.muted).when(known, |d| {
            d.child(found).child(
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
        );
    div().flex().flex_col().gap(px(8.)).child(line).children(suggested(s, p, cx))
}

/// Tags that mean the same as the description: they find all such pictures, and exactly.
fn suggested<H: Host>(s: &H, p: &Palette, cx: &mut Context<H>) -> Option<Div> {
    let tags = &s.lib().similar.as_ref()?.suggested;
    (!tags.is_empty()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.5))
            .text_color(p.muted)
            .child(t!(library.suggested_tags))
            .children(tags.iter().enumerate().map(|(i, t)| {
                let tag = TagRef { kind: t.kind, name: t.name.clone() };
                ui::tag_chip(p, t.kind, t.name.clone())
                    .id(("suggested", i))
                    .flex()
                    .gap(px(5.))
                    .py(px(2.))
                    .tab_to(p, p.surf)
                    .cursor_pointer()
                    .hover(|d| d.text_color(p.text))
                    .child(
                        div()
                            .opacity(0.75)
                            .font_weight(FontWeight::NORMAL)
                            .child(fmt::num(t.files)),
                    )
                    .on_click(on(cx, move |s: &mut H, _, cx| show_tag(s, tag.clone(), cx)))
            }))
    })
}

/// Everything in the library with this tag, in place of the described pictures.
fn show_tag<H: Host>(s: &mut H, tag: TagRef, cx: &mut Context<H>) {
    let lib = s.lib_mut();
    lib.forget_similar();
    lib.filters = vec![tag];
    lib.texts.clear();
    lib.platforms.clear();
    lib.folder = None;
    search(s, false, cx);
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
pub(super) fn none_found<H: Host>(s: &H, p: &Palette, cx: &mut Context<H>) -> Div {
    let (icon, title, note) = if s.lib().described().is_some() {
        (Extra::Look, t!(library.described_none), t!(library.described_none_note))
    } else {
        (Extra::Pictures, t!(library.similar_none), t!(library.similar_none_note))
    };
    ui::card(p)
        .px(px(24.))
        .py(px(56.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .child(ui::extra_icon(icon, 32., p.muted))
        .child(ui::h2(title).mt(px(6.)))
        .child(ui::sub(p, note).max_w(px(300.)).text_center().line_height(px(20.)))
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
