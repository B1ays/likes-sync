//! Small building blocks styled after the mockups.

use gpui_kit::component::{Icon, IconName};
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;

use crate::palette::Palette;

pub type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

pub fn card(p: &Palette) -> Div {
    div().bg(p.surf).border_1().border_color(p.border).rounded(px(10.))
}

pub fn lbl(p: &Palette, text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).text_color(p.muted).font_weight(FontWeight::MEDIUM).child(text.into())
}

pub fn h1(text: impl Into<SharedString>) -> Div {
    div().text_size(px(22.)).font_weight(FontWeight::BOLD).child(text.into())
}

pub fn h2(text: impl Into<SharedString>) -> Div {
    div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn sub(p: &Palette, text: impl Into<SharedString>) -> Div {
    div().text_size(px(13.)).text_color(p.muted).child(text.into())
}

pub fn tag(text: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex_none()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .child(text.into())
}

pub fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Normal,
    Primary,
    Danger,
}

pub fn button(
    id: impl Into<ElementId>,
    p: &Palette,
    kind: Kind,
    ic: Option<IconName>,
    label: impl Into<SharedString>,
    on_click: Handler,
) -> Stateful<Div> {
    let (bg, border, fg) = match kind {
        Kind::Normal => (p.surf, p.border, p.text),
        Kind::Primary => (p.accent, p.accent, p.on_accent),
        Kind::Danger => (p.surf, p.border, p.danger),
    };
    div()
        .id(id.into())
        .flex_none()
        .h(px(34.))
        .px(px(14.))
        .rounded(px(7.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.opacity(0.88))
        .when_some(ic, |d, i| d.child(icon(i, 16., fg)))
        .child(label.into())
        .on_click(on_click)
}

pub fn link(id: impl Into<ElementId>, p: &Palette, label: impl Into<SharedString>, on_click: Handler) -> Stateful<Div> {
    div()
        .id(id.into())
        .text_size(px(13.))
        .text_color(p.accent_text)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(label.into())
        .on_click(on_click)
}

pub fn progress(p: &Palette, frac: f32) -> Div {
    div()
        .h(px(8.))
        .w_full()
        .rounded_full()
        .bg(p.track)
        .overflow_hidden()
        .child(div().h_full().w(relative(frac.clamp(0., 1.))).rounded_full().bg(p.accent))
}

/// Segmented control: one handler per option.
pub fn segmented(p: &Palette, id: &str, items: Vec<(SharedString, bool, Handler)>) -> Div {
    div()
        .flex()
        .p(px(3.))
        .gap(px(2.))
        .rounded(px(8.))
        .bg(p.seg)
        .children(items.into_iter().enumerate().map(|(i, (label, on, h))| {
            div()
                .id(SharedString::from(format!("{id}-{i}")))
                .flex_1()
                .h(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .when(on, |d| d.bg(p.surf).text_color(p.text).border_1().border_color(p.border))
                .when(!on, |d| d.text_color(p.muted))
                .child(label)
                .on_click(h)
        }))
}

pub fn row_divider(p: &Palette) -> Div {
    div().border_t_1().border_color(p.divider)
}

pub fn kpi(p: &Palette, label: &str, value: String, note: impl IntoElement) -> Div {
    card(p)
        .flex_1()
        .min_w(px(140.))
        .px(px(16.))
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(lbl(p, label.to_string()))
        .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(value))
        .child(note)
}

/// Small rounded label used for characters, fandoms and tags.
pub fn chip(text: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    chip_body(text, fg, bg).truncate()
}

fn chip_body(text: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex_none()
        .self_start()
        .max_w_full()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .px(px(7.))
        .py(px(1.))
        .rounded(px(9.))
        .bg(bg)
        .text_color(fg)
        .child(text.into())
}

/// Chip colored by what the tag is.
pub fn tag_chip(p: &Palette, kind: likes_core::model::TagKind, name: impl Into<SharedString>) -> Div {
    wrapping_tag_chip(p, kind, name).truncate()
}

pub fn wrapping_tag_chip(p: &Palette, kind: likes_core::model::TagKind, name: impl Into<SharedString>) -> Div {
    use likes_core::model::TagKind;
    match kind {
        TagKind::Character => chip_body(name, p.accent_text, p.accent_soft),
        TagKind::Fandom => chip_body(name, p.warn, p.warn_bg),
        TagKind::General => chip_body(name, p.muted, p.seg),
    }
}

/// Folder name shown to the user for a stored category key.
pub fn folder_label(folders: &likes_core::config::FolderNames, key: Option<&str>) -> String {
    match key.and_then(likes_core::model::FolderKind::parse) {
        Some(f) => folders.get(f).to_string(),
        None => key.unwrap_or("—").to_string(),
    }
}

/// Folder name as a small grey pill.
pub fn folder_pill(p: &Palette, name: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(p.seg)
        .text_color(p.text)
        .child(name.into())
}

/// A small checkbox drawn like the mockups.
pub fn check_box(p: &Palette, on: bool) -> Div {
    div()
        .size(px(15.))
        .flex_none()
        .rounded(px(4.))
        .border_1()
        .border_color(if on { p.accent } else { p.switch_off })
        .when(on, |d| d.bg(p.accent).flex().items_center().justify_center().child(icon(IconName::Check, 11., p.on_accent)))
}

/// A click handler that runs `f` on the view and redraws it.
pub fn on<V: 'static>(cx: &mut Context<V>, f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Handler {
    Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
        f(this, window, cx);
        cx.notify();
    }))
}
