//! The selected file: its data, tags and copies.

use gpui_kit::component::IconName;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{MediaCopy, MediaRecord, TagKind};
use likes_core::t;

use super::search::{refresh_facets, reload};
use super::{Host, PictureText, Thumb};
use crate::fmt;
use crate::palette::Palette;
use crate::ui::{self, Kind, on};

pub(super) fn detail<H: Host>(s: &H, p: &Palette, cx: &mut Context<H>) -> Div {
    let panel = ui::card(p).w(px(270.)).flex_none().p(px(14.)).flex().flex_col().gap(px(10.));
    let lib = s.lib();
    lib.picture_text.shown.set(false);
    let Some(m) = lib.items.iter().find(|m| Some(m.id) == lib.selected).cloned() else {
        return panel.child(ui::sub(p, t!(library.pick_file)));
    };
    let preview = s.preview(&m, Thumb::Detail, cx);
    let actions = crate::viewer::page_actions(s, &m, cx);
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
            div().flex().flex_wrap().gap(px(8.)).pt(px(6.)).children(
                actions
                    .into_iter()
                    .map(|a| ui::button(a.id, p, Kind::Normal, Some(a.icon), a.label, a.run)),
            ),
        )
}

/// Name, where the file came from, and its tags (the detail panel).
fn file_info<H: Host>(
    s: &H,
    p: &Palette,
    m: &MediaRecord,
    title_size: f32,
    cx: &mut Context<H>,
) -> Vec<Div> {
    let name = m
        .path
        .as_deref()
        .map(|x| x.rsplit(['/', '\\']).next().unwrap_or(x).to_string())
        .unwrap_or_default();
    let place = match (&m.community, m.platform) {
        (Some(c), _) => format!("r/{c}"),
        (None, likes_core::model::Platform::X) => format!("@{}", m.author),
        (None, _) => m.platform.title().to_string(),
    };
    let mut meta = format!("{place} · {}", m.source.title());
    if let Some(t) = m.downloaded_at {
        meta += &format!(" · {}", fmt::short_date(t.with_timezone(&chrono::Local)));
    }
    if let Some(b) = m.size {
        meta += &format!(", {}", fmt::bytes(b));
    }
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
        div().text_size(px(12.)).text_color(p.muted).child(meta).child(div().child(t!(
            library.folder,
            folder = ui::folder_label(s.folders(), m.category.as_deref())
        ))),
    ];
    out.extend(copies(p, m, false, cx));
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
    let (tile, corner, text, line, hit, glyph, pad) = if compact {
        (28., 8., 14., 20., 40., 18., 10.)
    } else {
        (24., 6., 12., 17., 28., 15., 8.)
    };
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
                    s.show_copy(
                        id,
                        cx,
                        Box::new(move |s, new, cx| {
                            let Some(new) = new else { return };
                            // the card keeps its place, only the file behind it changes
                            let lib = s.lib_mut();
                            if let Some(old) = lib.items.iter_mut().find(|m| m.id == shown) {
                                *old = new;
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
            let post = link_of(c.permalink.as_deref()).map(|url| {
                div()
                    .id(SharedString::from(format!("copy-post-{id}")))
                    .size(px(hit))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(corner))
                    .cursor_pointer()
                    .hover(|d| d.bg(p.side))
                    .child(ui::icon(IconName::ExternalLink, glyph, p.muted))
                    .on_click(on(cx, move |s: &mut H, _, _| s.open_url(&url)))
            });
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .py(px(pad))
                .when(i > 0, |d| d.border_t_1().border_color(p.divider))
                .child(crate::pages::brand::badge(c.platform, tile).rounded(px(corner)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(text))
                        .line_height(px(line))
                        .child(
                            div().font_weight(FontWeight::SEMIBOLD).truncate().child(place_of(c)),
                        )
                        .child(div().text_color(p.muted).child(dimensions(c)))
                        .child(state),
                )
                .children(post)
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

fn place_of(c: &MediaCopy) -> String {
    match &c.community {
        Some(r) => format!("r/{r}"),
        None => c.platform.account_name(&c.author),
    }
}

/// "3750×5000, 8,7 МБ"
fn dimensions(c: &MediaCopy) -> String {
    let pixels = c.width.zip(c.height).map(|(w, h)| format!("{w}×{h}"));
    pixels.into_iter().chain(c.size.map(fmt::bytes)).collect::<Vec<_>>().join(", ")
}

/// Link to the post a file came from.
pub fn post_url(m: &MediaRecord) -> Option<String> {
    link_of(m.permalink.as_deref())
}

fn link_of(permalink: Option<&str>) -> Option<String> {
    permalink.map(|l| {
        if l.starts_with('/') { format!("https://www.reddit.com{l}") } else { l.to_string() }
    })
}
