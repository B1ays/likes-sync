use gpui_kit::*;

use crate::palette::Palette;

pub(crate) const FRAME_PADDING_Y: f32 = 26.;

/// Page frame: padding and vertical rhythm from the mockups.
pub fn frame(framed: bool) -> Div {
    frame_for(false, framed)
}

/// The frame with less padding on a phone, and at the top under the window's own buttons.
pub fn frame_for(compact: bool, framed: bool) -> Div {
    let (x, y, gap) = if compact { (16., 16., 16.) } else { (32., FRAME_PADDING_Y, 20.) };
    let top = if framed { 8. } else { y };
    div().px(px(x)).pt(px(top)).pb(px(y)).flex().flex_col().gap(px(gap)).min_h_full()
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
