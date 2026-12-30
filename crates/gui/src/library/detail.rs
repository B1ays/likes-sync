//! The selected file: its data, tags and copies.

use crate::ui::TabStop as _;
use gpui_kit::component::IconName;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{MediaRecord, Platform, TagKind};
use likes_core::t;

use super::search::{refresh_facets, reload};
use super::{Host, PictureText, Thumb, similar_button};
use crate::fmt;
use crate::palette::Palette;
use crate::ui::{self, Kind, on};

/// The chosen file, for the panel beside the grid.
pub(super) fn detail<H: Host>(s: &H, p: &Palette, cx: &mut Context<H>) -> Div {
    let panel = div().p(px(14.)).flex().flex_col().gap(px(10.));
    let lib = s.lib();
    if lib.detail_of.replace(lib.selected) != lib.selected {
        lib.detail_scroll.set_offset(Point::default());
    }
    lib.picture_text.shown.set(false);
    let Some(m) = lib.selected.and_then(|id| lib.file(id)).cloned() else {
        return panel.child(ui::sub(p, t!(library.pick_file)));
    };
    let preview = s.preview(&m, Thumb::Detail, cx);
    let actions = crate::viewer::page_actions(s, &m, cx);
    let similar = similar_button(s, p, "lib-similar", &m, cx);
    // two buttons share a row; with more of them the similar pictures get their own
    let share_row = actions.len() == 1;
    panel
        .child(
            div()
                .h(px(170.))
                .rounded(px(6.))
                .overflow_hidden()
                .bg(p.side)
                // panel 270 minus padding; exact sizes so the whole picture fits (see file_page)
                .when_some(preview, |d, x| {
                    d.child(
                        img(x)
                            .w(px(242.))
                            .h(px(170.))
                            .aspect_ratio(242. / 170.)
                            .object_fit(ObjectFit::Contain),
                    )
                }),
        )
        .children(file_info(s, p, &m, 14., cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .pt(px(6.))
                .children(similar.map(|b| {
                    let b = if share_row { b.flex_grow(1.) } else { b.w_full() };
                    b.justify_center()
                }))
                .children(actions.into_iter().map(|a| {
                    ui::button(a.id, p, Kind::Normal, Some(a.icon), a.label, a.run)
                        .flex_grow(1.)
                        .justify_center()
                })),
        )
}

pub(crate) fn file_name(m: &MediaRecord) -> String {
    let path = m.path.as_deref().unwrap_or_default();
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

/// Name, where the file came from, and its tags (the detail panel).
fn file_info<H: Host>(
    s: &H,
    p: &Palette,
    m: &MediaRecord,
    title_size: f32,
    cx: &mut Context<H>,
) -> Vec<Div> {
    let name = file_name(m);
    let date = m.downloaded_at.map(|t| fmt::short_date(t.with_timezone(&chrono::Local)));
    let facts = date.into_iter().chain(m.size.map(fmt::bytes)).collect::<Vec<_>>().join(", ");
    let group =
        |title: &str, kind: TagKind, limit: usize| {
            let list: Vec<_> = m.tags.iter().filter(|t| t.kind == kind).take(limit).collect();
            (!list.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.to_string()),
                    )
                    .child(div().flex().flex_wrap().gap(px(5.)).children(
                        list.into_iter().map(|t| ui::tag_chip(p, t.kind, t.name.clone())),
                    ))
            })
        };
    let mut out = vec![
        div()
            .text_size(px(title_size))
            .font_weight(FontWeight::SEMIBOLD)
            .overflow_hidden()
            .child(name),
    ];
    let copies = copies(p, m, false, cx);
    let mut own = None;
    if copies.is_none() {
        if m.platform == Platform::LOCAL {
            own = Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!(local.origin)),
                    )
                    .child(origin(p, m, false, cx)),
            );
        } else {
            out.push(origin(p, m, false, cx));
        }
    }
    let kind = ui::folder_label(s.folders(), m.category.as_deref());
    // the user's own files are not sorted into folders
    let sorted = match m.platform {
        Platform::LOCAL => m.category.is_some().then(|| t!(local.kind, kind = kind)),
        _ => Some(t!(library.folder, folder = kind)),
    };
    let facts = div().text_size(px(12.)).text_color(p.muted).child(facts);
    out.push(facts.children(sorted.map(|text| div().child(text))));
    out.extend(own);
    out.extend(copies);
    out.extend(picture_text(s, p, m, false, cx));
    out.extend(group(t!(library.characters), TagKind::Character, 12));
    out.extend(group(t!(library.fandom), TagKind::Fandom, 4));
    out.extend(group(t!(library.tags), TagKind::General, 16));
    out
}

/// The text read from the picture, folded until asked for or found by the search.
pub(crate) fn picture_text<H: Host>(
    s: &H,
    p: &Palette,
    m: &MediaRecord,
    compact: bool,
    cx: &mut Context<H>,
) -> Option<Div> {
    let view = &s.lib().picture_text;
    if view.id.replace(Some(m.id)) != Some(m.id) {
        view.open.set(None);
        view.revealed.set(None);
        view.scroll.set_offset(Point::default());
    }
    let text = m.text.clone()?;
    let mut marks: Vec<_> =
        s.lib().texts.iter().filter_map(|q| likes_core::text::find(&text, q)).collect();
    marks.sort_by_key(|r| r.start);
    // marks may not overlap
    let mut end = 0;
    marks.retain(|r| {
        let apart = r.start >= end;
        end = end.max(r.end);
        apart
    });
    let open = view.open.get().unwrap_or(!marks.is_empty());
    let toggle = div()
        .id("picture-text-toggle")
        .flex()
        .items_center()
        .gap(px(4.))
        .ml(px(-4.))
        .when(compact, |d| d.py(px(6.)))
        .text_size(px(if compact { 12. } else { 13. }))
        .font_weight(FontWeight::SEMIBOLD)
        .when(compact, |d| d.text_color(p.muted))
        .tab_to(p, p.surf)
        .cursor_pointer()
        .child(ui::icon(
            if open { IconName::ChevronDown } else { IconName::ChevronRight },
            15.,
            p.muted,
        ))
        .child(t!(library.picture_text))
        .on_click(on(cx, move |s: &mut H, _, cx| {
            s.lib_mut().picture_text.open.set(Some(!open));
            cx.notify();
        }));
    let copied = text.clone();
    let copy = div()
        .id("copy-text")
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(if compact { 13. } else { 12. }))
        .text_color(p.accent_text)
        .tab_to(p, p.surf)
        .cursor_pointer()
        .hover(|d| d.underline())
        .child(ui::icon(IconName::Copy, 13., p.accent_text))
        .child(t!(library.copy_text))
        .on_click(on(cx, move |s: &mut H, _, cx| s.copy_picture_text(&copied, cx)));
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().flex().items_center().justify_between().child(toggle).child(copy))
            .when(open, |d| d.child(text_box(p, view, text, marks, compact))),
    )
}

/// On the side panel a long text scrolls inside the box; on a phone the whole sheet does.
fn text_box(
    p: &Palette,
    view: &PictureText,
    text: String,
    marks: Vec<std::ops::Range<usize>>,
    compact: bool,
) -> Div {
    let found = marks.first().map(|r| r.start);
    let text = ui::marked(p, text, marks);
    let frame = div()
        .relative()
        .border_1()
        .border_color(p.border)
        .rounded(px(8.))
        .overflow_hidden()
        .line_height(relative(1.5));
    if compact {
        return frame.px(px(10.)).py(px(8.)).text_size(px(14.)).child(text);
    }
    view.shown.set(true);
    let scroll = &view.scroll;
    // the page under the box stays where it is while the box itself moves
    let (handle, before) = (scroll.clone(), scroll.offset());
    frame
        .text_size(px(12.5))
        .on_scroll(move |_, _, cx| {
            if handle.offset() != before {
                cx.stop_propagation();
            }
        })
        .child(
            div()
                .id("picture-text")
                .max_h(px(200.))
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(
                    div()
                        .relative()
                        .pl(px(10.))
                        .pr(px(16.))
                        .py(px(8.))
                        .children(found.map(|at| reveal_found(view, text.layout().clone(), at)))
                        .child(text),
                ),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .child(Scrollbar::vertical(scroll)),
        )
}

/// Scrolls the box once to the found place if it is below the visible part.
fn reveal_found(view: &PictureText, layout: TextLayout, at: usize) -> impl IntoElement + use<> {
    let (scroll, revealed) = (view.scroll.clone(), view.revealed.clone());
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            if revealed.get() == Some(at) {
                return;
            }
            // the text is laid out by now, and the box has its size
            window.on_next_frame(move |window, _| {
                let Some(place) = layout.position_for_index(at) else { return };
                revealed.set(Some(at));
                let (area, offset) = (scroll.bounds(), scroll.offset());
                if place.y + layout.line_height() > area.bottom() {
                    let y = offset.y - (place.y - area.top() - area.size.height / 3.);
                    scroll.set_offset(point(offset.x, y.max(-scroll.max_offset().y)));
                    window.refresh();
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Every post a picture came from, with a choice of the one to show.
pub(crate) fn copies<H: Host>(
    p: &Palette,
    m: &MediaRecord,
    compact: bool,
    cx: &mut Context<H>,
) -> Option<Div> {
    if m.copies.len() < 2 {
        return None;
    }
    let (text, line, pad) = if compact { (14., 20., 10.) } else { (12., 17., 8.) };
    let shown = m.id;
    let rows: Vec<Div> = m
        .copies
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let id = c.id;
            let state = if c.shown {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_color(p.muted)
                    .child(ui::icon(IconName::Check, text + 1., p.muted))
                    .child(t!(library.shown))
                    .into_any_element()
            } else if c.exact {
                div().text_color(p.muted).child(t!(library.exact_copy)).into_any_element()
            } else {
                let click = on(cx, move |s: &mut H, _, cx| {
                    // the row around the link opens the post
                    cx.stop_propagation();
                    s.show_copy(
                        id,
                        cx,
                        Box::new(move |s, new, cx| {
                            let Some(new) = new else { return };
                            // the card keeps its place, only the file behind it changes
                            let lib = s.lib_mut();
                            let source = lib.similar.as_mut().and_then(|s| s.source.picture_mut());
                            if let Some(old) =
                                lib.items.iter_mut().chain(source).find(|m| m.id == shown)
                            {
                                let variants = std::mem::take(&mut old.variants);
                                *old = MediaRecord { variants, ..new };
                            }
                            if let Some(similar) = &mut lib.similar {
                                similar.shows_instead(shown, id);
                            }
                            if lib.selected == Some(shown) {
                                lib.selected = Some(id);
                            }
                            if let Some(v) = lib.viewer.as_mut().filter(|v| v.id == shown) {
                                v.show_file(id);
                            }
                            cx.notify();
                        }),
                    );
                });
                div()
                    .flex()
                    .child(
                        ui::link(
                            SharedString::from(format!("copy-show-{id}")),
                            p,
                            t!(library.show_this),
                            click,
                        )
                        .text_size(px(text))
                        .font_weight(FontWeight::MEDIUM),
                    )
                    .into_any_element()
            };
            let size = dimensions(c.width, c.height, c.size);
            let from =
                if c.platform == Platform::LOCAL { c.author.as_str() } else { c.source.title() };
            let facts = format!("{from} · {size}");
            let place = place_of(c.platform, c.community.as_deref(), &c.author);
            let link = link_of(c.platform, c.permalink.as_deref());
            let who = (id, c.platform);
            let row = post_row(p, who, place, facts, link, compact, Some(state), cx);
            div()
                .py(px(pad - ROW_PAD))
                .when(i > 0, |d| d.border_t_1().border_color(p.divider))
                .child(row)
        })
        .collect();
    // exact copies are one file: there is nothing to put on another card
    let separate = (m.copies.iter().filter(|c| !c.exact).count() > 1).then(|| {
        let click = on(cx, move |s: &mut H, _, cx| {
            s.separate_copies(
                shown,
                cx,
                Box::new(|s, done, cx| {
                    if done.is_some() {
                        reload(s, cx);
                        refresh_facets(s, cx);
                    }
                }),
            );
        });
        div().flex().pt(px(pad)).border_t_1().border_color(p.divider).line_height(px(line)).child(
            ui::link("copies-separate", p, t!(library.show_separately), click)
                .text_size(px(text))
                .font_weight(FontWeight::MEDIUM),
        )
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .mb(px(4.))
                    .child(t!(library.copies)),
            )
            .children(rows)
            .children(separate),
    )
}

/// Space around a post's row, seen when the pointer is over it.
const ROW_PAD: f32 = 4.;

/// The post a picture came from, when it is the only one.
pub(crate) fn origin<H: Host>(
    p: &Palette,
    m: &MediaRecord,
    compact: bool,
    cx: &mut Context<H>,
) -> Div {
    let place = place_of(m.platform, m.community.as_deref(), &m.author);
    let facts = if m.platform == Platform::LOCAL {
        format!("{}\n{}", folder_of(m), dimensions(m.width, m.height, m.size))
    } else {
        m.source.title().to_string()
    };
    div().child(post_row(p, (m.id, m.platform), place, facts, post_url(m), compact, None, cx))
}

/// A service with the place and feed a picture came from; a click opens the post.
#[allow(clippy::too_many_arguments)]
fn post_row<H: Host>(
    p: &Palette,
    (id, platform): (i64, Platform),
    place: String,
    facts: String,
    link: Option<String>,
    compact: bool,
    state: Option<AnyElement>,
    cx: &mut Context<H>,
) -> Stateful<Div> {
    let (tile, corner, text, line, glyph) =
        if compact { (28., 8., 14., 20., 18.) } else { (24., 6., 12., 17., 15.) };
    let row = div()
        .id(SharedString::from(format!("post-{id}")))
        .flex()
        .items_start()
        .gap(px(10.))
        .mx(px(-6.))
        .px(px(6.))
        .py(px(ROW_PAD))
        .rounded(px(8.))
        .child(crate::pages::brand::badge(platform, tile).rounded(px(corner)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(text))
                .line_height(px(line))
                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(place))
                .child(div().text_color(p.muted).child(facts))
                .children(state),
        );
    let Some(url) = link else { return row };
    row.tab_to(p, p.surf)
        .cursor_pointer()
        .hover(|d| d.bg(p.side))
        .child(
            div().h(px(tile)).flex_none().flex().items_center().justify_center().child(ui::icon(
                IconName::ExternalLink,
                glyph,
                p.muted,
            )),
        )
        .on_click(on(cx, move |s: &mut H, _, _| s.open_url(&url)))
}

/// "Reddit · r/pictures", "X · @artist_name"
pub(crate) fn place_of(platform: Platform, community: Option<&str>, author: &str) -> String {
    if platform == Platform::LOCAL {
        return t!(local.one).to_string();
    }
    let service = platform.title();
    match community {
        Some(c) => format!("{service} · {}{c}", platform.service().community_prefix),
        None if author.is_empty() => service.to_string(),
        None => format!("{service} · {}", platform.account_name(author)),
    }
}

/// "3750×5000, 8,7 МБ"
fn dimensions(width: Option<u32>, height: Option<u32>, size: Option<u64>) -> String {
    let pixels = width.zip(height).map(|(w, h)| format!("{w}×{h}"));
    pixels.into_iter().chain(size.map(fmt::bytes)).collect::<Vec<_>>().join(", ")
}

/// The folder of a file: whole on the computer with the program, elsewhere from the one
/// that was added.
fn folder_of(m: &MediaRecord) -> &str {
    let path = m.path.as_deref().unwrap_or_default();
    path.rsplit_once(['/', '\\']).map_or(m.author.as_str(), |(dir, _)| dir)
}

/// Link to the post a file came from.
pub fn post_url(m: &MediaRecord) -> Option<String> {
    link_of(m.platform, m.permalink.as_deref())
}

/// A stored link to a post, made whole where the service keeps it without a host.
fn link_of(platform: Platform, permalink: Option<&str>) -> Option<String> {
    permalink.map(|l| {
        if l.starts_with('/') {
            format!("{}{l}", platform.service().link_base)
        } else {
            l.to_string()
        }
    })
}
