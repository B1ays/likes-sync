//! The phone layout: the page and the sheet that slides over it.

use crate::ui::TabStop as _;
use gpui_kit::component::IconName;
use gpui_kit::component::select::Select;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::t;

use super::facets::{platform_rows, tag_rows};
use super::grid::grid;
use super::search::search;
use super::{FACET_TITLES, Host, is_compact, phone_landscape};
use crate::fmt;
use crate::palette::Palette;
use crate::ui::{self, Kind, on};
use gpui_kit::component::FocusTrapElement as _;

/// The phone layout: search, folders, a filters button, two columns of cards.
pub(super) fn compact_page<H: Host>(
    s: &mut H,
    p: &Palette,
    search_box: Div,
    folder_items: Vec<(SharedString, bool, ui::Handler)>,
    window: &Window,
    cx: &mut Context<H>,
) -> Div {
    let strip = ui::segmented_wrap(p, "m-folder", folder_items);

    let n = s.lib().filters.len() + s.lib().platforms.len();
    let filters = ui::button(
        "m-filters",
        p,
        Kind::Normal,
        Some(IconName::Settings2),
        t!(library.filters),
        on(cx, |s: &mut H, _, _| s.lib_mut().sheet = Some(0)),
    )
    .px(px(9.))
    .gap(px(5.))
    .h(px(40.))
    .justify_center()
    .when(n > 0, |d| {
        d.child(
            div()
                .min_w(px(18.))
                .h(px(18.))
                .px(px(5.))
                .rounded_full()
                .bg(p.accent)
                .text_color(p.on_accent)
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .flex()
                .items_center()
                .justify_center()
                .child(n.to_string()),
        )
    });
    let w = f32::from(window.viewport_size().width) - 32.;
    let cols = ((w + 10.) / 180.).floor().clamp(2., 4.) as u16;
    div()
        .px(px(16.))
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .min_h_full()
        // flex_1 widens it in the desktop toolbar; in this column it would grow tall
        .child(search_box.flex_none())
        .child(strip)
        .child(
            div()
                .flex()
                .gap(px(8.))
                .items_center()
                .flex_wrap()
                .child(filters)
                .child(div().flex_1().min_w(px(152.)).child(Select::new(&s.lib().sort))),
        )
        .child(grid(s, p, cols, true, cx))
}

/// Phone layout: the filters sheet or the open file, drawn over the page by the host.
pub fn overlay<H: Host>(
    s: &mut H,
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<H>,
) -> Option<AnyElement> {
    if s.lib().viewer.is_some()
        && let Some(v) = crate::viewer::render(s, p, window, cx)
    {
        return Some(v);
    }
    if !is_compact(s, window) {
        return None;
    }
    let tab = s.lib().sheet?;
    let focus = s.lib().viewer_focus.clone();
    if !focus.contains_focused(window, cx) {
        focus.focus(window, cx);
    }
    let sheet = sheet(s, p, tab, window, cx).focus_trap("m-sheet", &focus);
    Some(crate::library::keys(s, sheet, cx).into_any_element())
}

fn sheet<H: Host>(s: &H, p: &Palette, tab: usize, window: &Window, cx: &mut Context<H>) -> Div {
    let landscape = phone_landscape(window);
    let wide = f32::from(window.viewport_size().width) >= 500.;
    let lib = s.lib();
    let tabs = FACET_TITLES
        .into_iter()
        .enumerate()
        .map(|(i, t)| {
            (
                SharedString::from(t.get()),
                i == tab,
                on(cx, move |s: &mut H, _, _| s.lib_mut().sheet = Some(i)),
            )
        })
        .collect();
    let rows = if tab == 0 {
        platform_rows(s, p, true, cx)
    } else {
        tag_rows(s, p, tab - 1, 150, true, cx)
    };
    let found = t!(library.show_found, n = fmt::num(lib.total));
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .occlude()
        .child(
            div()
                .id("m-scrim")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .bg(hsla(0., 0., 0., 0.5))
                .on_click(on(cx, |s: &mut H, _, _| s.lib_mut().sheet = None)),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(relative(if landscape { 1. } else { 0.78 }))
                .occlude()
                .bg(p.surf)
                .rounded_t(px(16.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .pt(px(8.))
                        .pb(px(2.))
                        .child(div().w(px(36.)).h(px(4.)).rounded_full().bg(p.border)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(px(16.))
                        .pt(px(6.))
                        .pb(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(17.))
                                .font_weight(FontWeight::BOLD)
                                .child(t!(library.filters)),
                        )
                        .child(
                            div()
                                .id("m-sheet-close")
                                .flex_none()
                                .size(px(40.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tab_to(p, p.surf)
                                .cursor_pointer()
                                .child(ui::icon(IconName::Close, 18., p.text))
                                .on_click(on(cx, |s: &mut H, _, _| s.lib_mut().sheet = None)),
                        ),
                )
                .child(div().id("m-tabs").mx(px(16.)).flex_none().child(ui::segmented_grid(
                    p,
                    "m-tab",
                    tabs,
                    if wide { 4 } else { 2 },
                )))
                .child(
                    div()
                        .id("m-sheet-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(16.))
                        .py(px(6.))
                        .flex()
                        .flex_col()
                        .when(rows.is_empty(), |d| {
                            d.child(ui::sub(p, t!(library.none_yet)).pt(px(12.)))
                        })
                        .children(rows),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .px(px(16.))
                        .pt(px(if landscape { 6. } else { 12. }))
                        .pb(px(if landscape { 6. } else { 20. }))
                        .border_t_1()
                        .border_color(p.border)
                        .child(
                            ui::button(
                                "m-reset",
                                p,
                                Kind::Normal,
                                None,
                                t!(library.reset),
                                on(cx, |s: &mut H, _, cx| {
                                    s.lib_mut().filters.clear();
                                    s.lib_mut().texts.clear();
                                    s.lib_mut().platforms.clear();
                                    search(s, false, cx);
                                }),
                            )
                            .flex_1()
                            .h(px(40.))
                            .justify_center(),
                        )
                        .child(
                            ui::button(
                                "m-apply",
                                p,
                                Kind::Primary,
                                None,
                                found,
                                on(cx, |s: &mut H, _, _| s.lib_mut().sheet = None),
                            )
                            .flex_grow(2.)
                            .flex_shrink(1.)
                            .flex_basis(relative(0.))
                            .h(px(40.))
                            .justify_center(),
                        ),
                ),
        )
}
