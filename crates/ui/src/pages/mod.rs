pub mod accounts;
pub mod library;
pub mod overview;
pub mod service;
pub mod settings;
pub mod storage;

use gpui_kit::*;

/// Page frame: padding and vertical rhythm from the mockups.
pub fn frame() -> Div {
    div().px(px(32.)).py(px(26.)).flex().flex_col().gap(px(20.)).min_h_full()
}

/// Header with title, subtitle and actions on the right.
pub fn header(p: &crate::palette::Palette, title: &str, subtitle: impl Into<SharedString>, actions: Vec<AnyElement>) -> Div {
    div()
        .flex()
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
        .child(div().flex().gap(px(8.)).children(actions))
}
