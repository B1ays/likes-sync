//! The grid of cards.

use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{MediaRecord, TagKind};
use likes_core::t;

use super::search::search;
use super::similar;
use super::{Host, Thumb};
use crate::fmt;
use crate::palette::Palette;
use crate::ui::{self, Kind, on};

const CARD_GAP: f32 = 10.;

/// Cards about 170–230 px wide, however wide the window is.
pub(super) fn columns(window: &Window, reserved: f32) -> u16 {
    // page padding, facets, detail panel and the gaps between them, plus the host's own
    let side = reserved + 64. + 210. + 270. + 28.;
    let w = f32::from(crate::frame::area(window).size.width) - side;
    ((w + 10.) / 210.).floor().clamp(2., 8.) as u16
}

pub(super) fn grid<H: Host>(
    s: &H,
    p: &Palette,
    cols: u16,
    compact: bool,
    cx: &mut Context<H>,
) -> Div {
    let lib = s.lib();
    if lib.none_similar() && s.preparing().is_none() {
        return div().flex_1().min_w_0().child(similar::none_found(p, cx));
    }
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(10.))
        .map(|d| {
            if lib.similar.is_some() {
                return d.child(similar::heading(s, p, cx));
            }
            d.child(
                div()
                    .flex()
                    .gap(px(4.))
                    .text_size(px(13.))
                    .text_color(p.muted)
                    .child(t!(library.found))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text)
                            .child(fmt::files(lib.total)),
                    ),
            )
        })
        .children(similar::preparing(s, p))
        .when(lib.items.is_empty() && !lib.loading && !lib.none_similar(), |d| {
            d.child(ui::sub(p, t!(library.nothing_found)))
        })
        .child({
            lib.cols.set(cols);
            let near = near_view(s, cols);
            let cards_box = lib.cards_box.clone();
            let scroll = s.scroll();
            // The opaque viewer covers the entire grid. Keep its scroll extent
            // without rebuilding every card on each animation frame.
            let height = cards_box.get()[1];
            let sliding = height > 0. && lib.viewer.as_ref().is_some_and(|v| v.sliding());
            div()
                .relative()
                .track_focus(&lib.grid_focus)
                .when(lib.grid_ring.get(), |d| {
                    // round the whole grid, clear of the cards
                    let ring = [(p.accent_text, 8.), (p.bg, 6.)].map(|(color, spread)| BoxShadow {
                        color,
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(spread),
                        inset: false,
                    });
                    d.rounded(px(p.card_radius())).shadow(ring.to_vec())
                })
                .child(if sliding {
                    div().h(px(height))
                } else {
                    div().grid().grid_cols(cols).gap(px(CARD_GAP)).children(
                        lib.items
                            .iter()
                            .enumerate()
                            .map(|(i, m)| card(s, p, i, m, compact, near(i), cx)),
                    )
                })
                .child(
                    canvas(
                        move |b, window, _| {
                            let Some(h) = scroll else { return };
                            let top = f32::from(b.origin.y)
                                - f32::from(h.bounds().origin.y)
                                - f32::from(h.offset().y);
                            let height = f32::from(b.size.height);
                            let [old_top, old_h] = cards_box.get();
                            if (old_top - top).abs() > 0.5 || (old_h - height).abs() > 0.5 {
                                cards_box.set([top, height]);
                                window.refresh();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
        })
        .when((lib.items.len() as u64) < lib.total, |d| {
            d.child(div().flex().justify_center().child(ui::button(
                "lib-more",
                p,
                Kind::Normal,
                None,
                t!(library.show_more, n = fmt::num(lib.total - lib.items.len() as u64)),
                on(cx, |s: &mut H, _, cx| search(s, true, cx)),
            )))
        })
}

/// Which cards are within a screen of the view, judged from the last frame's
/// layout; before the first measurement, the first rows.
fn near_view<H: Host>(s: &H, cols: u16) -> impl Fn(usize) -> bool + use<H> {
    let cols = cols.max(1) as usize;
    let n = s.lib().items.len();
    let rows = n.div_ceil(cols).max(1);
    let [top, height] = s.lib().cards_box.get();
    let view = s.scroll().filter(|_| height > 0.).map(|h| {
        let view_h = f32::from(h.bounds().size.height);
        let scrolled = -f32::from(h.offset().y);
        let row_h = (height + CARD_GAP) / rows as f32;
        let first = ((scrolled - view_h - top) / row_h).floor().max(0.) as usize;
        let last = ((scrolled + 2. * view_h - top) / row_h).ceil().max(0.) as usize;
        (first, last)
    });
    move |i| match view {
        Some((first, last)) => (first..=last).contains(&(i / cols)),
        None => i < cols * 6,
    }
}

fn card<H: Host>(
    s: &H,
    p: &Palette,
    i: usize,
    m: &MediaRecord,
    compact: bool,
    near: bool,
    cx: &mut Context<H>,
) -> Stateful<Div> {
    let selected = !compact && s.lib().selected == Some(m.id);
    let id = m.id;
    let folder = ui::folder_label(s.folders(), m.category.as_deref());
    let preview = if near { s.preview(m, Thumb::Grid, cx) } else { None };
    let chars: Vec<_> = m.tags.iter().filter(|t| t.kind == TagKind::Character).take(2).collect();
    let general: Vec<_> = m
        .tags
        .iter()
        .filter(|t| t.kind == TagKind::General)
        .take(if chars.is_empty() { 3 } else { 2 })
        .collect();
    let searching = !s.lib().texts.is_empty();
    let found_text = m
        .text
        .as_deref()
        .and_then(|t| s.lib().texts.iter().find_map(|q| likes_core::text::snippet(t, q)));
    // double click opens the file like the "Открыть" button (phone: one tap opens the file page)
    let focus = s.lib().grid_focus.clone();
    div()
        .id(SharedString::from(format!("card-{id}")))
        .min_w_0()
        .p(px(6.))
        .rounded(px(p.card_radius()))
        .bg(p.surf)
        .border_1()
        .border_color(if selected { p.accent } else { p.border })
        .when(selected, |d| d.border_2().p(px(5.)))
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .relative()
                .w_full()
                .aspect_ratio(0.8)
                .rounded(px(6.))
                .overflow_hidden()
                .bg(p.thumbs[i % p.thumbs.len()])
                .when_some(preview, |d, path| {
                    d.child(img(path).size_full().object_fit(ObjectFit::Cover))
                })
                .when(!compact, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(6.))
                            .left(px(6.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .px(px(7.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(p.surf)
                            .text_color(p.text)
                            .child(folder.clone()),
                    )
                })
                .child(services(p, m))
                .children(similar::versions(s, p, m, cx)),
        )
        .when(compact, |d| {
            d.child(
                div().px(px(2.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(folder),
            )
        })
        .when(searching, |d| {
            // the row is there on every card, so the rows of the grid stay even
            d.child(div().h(px(18.)).px(px(2.)).children(found_text.map(|(line, hit)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(ui::text_icon(p, 12.).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(ui::marked(
                        p,
                        line,
                        vec![hit],
                    )))
            })))
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .content_start()
                .gap(px(4.))
                .px(px(2.))
                // two whole rows of chips; what does not fit is not shown
                // (one while searching the text on pictures)
                .when(!compact, |d| {
                    d.overflow_hidden().h(px(if searching { 20. } else { 44. })).mb(px(2.))
                })
                .children(chars.into_iter().chain(general).map(|t| {
                    ui::wrapping_tag_chip(p, t.kind, t.name.clone())
                        .when(!compact, |d| d.truncate())
                })),
        )
        .on_click(cx.listener(move |s: &mut H, e: &ClickEvent, window, cx| {
            s.lib_mut().selected = Some(id);
            // the arrows go on from here, also after typing in the search field
            focus.focus(window, cx);
            // a phone has no selection to look at: a tap opens the file
            if compact || e.click_count() == 2 {
                crate::viewer::open(s, id, window, cx);
            }
            cx.notify();
        }))
}

/// Where the picture came from, and how many copies of it there are.
fn services(p: &Palette, m: &MediaRecord) -> Div {
    let mut from = vec![m.platform];
    for c in &m.copies {
        if !from.contains(&c.platform) {
            from.push(c.platform);
        }
    }
    let copies = m.copies.len();
    div()
        .absolute()
        .top(px(6.))
        .right(px(6.))
        .h(px(20.))
        .flex()
        .items_center()
        .gap(px(5.))
        .px(px(if copies > 1 { 7. } else { 5. }))
        .rounded_full()
        .bg(p.surf)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.muted)
        .children(from.into_iter().map(|pl| crate::pages::brand::sign(pl, p.muted)))
        .when(copies > 1, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .child(ui::icon(IconName::Copy, 11., p.muted))
                    .child(copies.to_string()),
            )
        })
}

/// Brings the chosen card into view.
pub(crate) fn reveal_selected<H: Host>(s: &H) {
    let lib = s.lib();
    if let Some(i) = lib.items.iter().position(|m| Some(m.id) == lib.selected) {
        reveal(s, i);
    }
}

/// Scrolls the page so the card's row is fully in view, measured from the last frame.
pub(crate) fn reveal<H: Host>(s: &H, i: usize) {
    let Some(h) = s.scroll() else { return };
    let lib = s.lib();
    let cols = lib.cols.get().max(1) as usize;
    let rows = lib.items.len().div_ceil(cols).max(1);
    let [top, height] = lib.cards_box.get();
    if height <= 0. {
        return;
    }
    let row_h = (height + CARD_GAP) / rows as f32;
    let y0 = top + (i / cols) as f32 * row_h;
    let y1 = y0 + row_h - CARD_GAP;
    let view_h = f32::from(h.bounds().size.height);
    let scrolled = -f32::from(h.offset().y);
    const PAD: f32 = 16.;
    let want = if y0 - PAD < scrolled {
        y0 - PAD
    } else if y1 + PAD > scrolled + view_h {
        y1 + PAD - view_h
    } else {
        return;
    };
    let max = f32::from(h.max_offset().y).max(0.);
    h.set_offset(point(h.offset().x, px(-want.clamp(0., max))));
}
