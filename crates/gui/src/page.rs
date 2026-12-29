use std::rc::Rc;

use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::palette::Palette;

const PADDING_X: f32 = 32.;
pub(crate) const PADDING_Y: f32 = 26.;
const GAP: f32 = 20.;

/// What stays in place at the top of a page: padding and vertical rhythm from the
/// mockups, with less space under the window's own buttons.
pub(crate) fn pinned(head: Div, framed: bool) -> Div {
    let top = if framed { 8. } else { PADDING_Y };
    head.flex_none().px(px(PADDING_X)).pt(px(top)).flex().flex_col().gap(px(GAP))
}

/// A page: only the body scrolls, under the head. On a phone, where the bar with the
/// section's name is already pinned, the shell scrolls the two together.
pub fn screen(compact: bool, framed: bool, scroll: &ScrollHandle, head: Div, body: Div) -> Div {
    let body = body.flex().flex_col();
    if compact {
        let part = |d: Div| d.flex().flex_col().gap(px(16.));
        return part(div())
            .p(px(16.))
            .min_h_full()
            .child(part(head))
            .child(part(body).flex_grow(1.));
    }
    // half of the gap scrolls, so that a frame round the first control is not cut
    let half = px(GAP / 2.);
    let body = body.px(px(PADDING_X)).pt(half).pb(px(PADDING_Y)).gap(px(GAP)).min_h_full();
    div().size_full().flex().flex_col().child(pinned(head, framed).pb(half)).child(scrolling(
        scroll,
        px(0.),
        body,
    ))
}

/// The part of the window that scrolls; `below` is the space left under its end.
pub(crate) fn scrolling(scroll: &ScrollHandle, below: Pixels, content: impl IntoElement) -> Div {
    // a browser scrolls the document instead and tells the offset
    let native = !cfg!(target_family = "wasm");
    // the scrollbar is a sibling of the scrolled area, so it stays in place
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(Scrollbar::bind_scroll_parent(
            div()
                .id("main")
                .size_full()
                .map(|d| if native { d.overflow_y_scroll() } else { d.overflow_hidden() })
                .track_scroll(scroll)
                // As padding it also shortens the least height of a page: one that
                // fits above the address bar does not scroll.
                .pb(below)
                .child(content),
            // Tab brings what it stops on into view
            Rc::new(scroll.clone()),
            ScrollbarAxis::Vertical,
        ))
        .when(native, |d| {
            d.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .child(Scrollbar::vertical(scroll)),
            )
        })
}

/// Columns side by side; on a phone they go one under another.
pub fn columns(compact: bool) -> Div {
    let d = div().flex().gap(px(14.));
    if compact { d.flex_col() } else { d.items_start() }
}

/// Header with title, subtitle and actions on the right (below on a narrow page).
pub fn header(
    p: &Palette,
    title: &str,
    subtitle: impl Into<SharedString>,
    actions: Vec<AnyElement>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(crate::ui::h1(title.to_string()))
                .child(crate::ui::sub(p, subtitle)),
        )
        .child(div().flex().flex_wrap().gap(px(8.)).children(actions))
}
