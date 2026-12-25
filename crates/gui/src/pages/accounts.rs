use crate::ui::TabStop as _;
use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::Platform;
use likes_core::t;

use crate::fmt;
use crate::pages::brand::badge;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui;

pub enum Conn {
    Connected(String),
    NeedsLogin,
    Disconnected,
}

pub fn connection(s: &Shell, pl: Platform) -> Conn {
    match s.account(pl) {
        Some(a) if a.connected && a.last_error.is_some() => Conn::NeedsLogin,
        Some(a) if a.connected => {
            Conn::Connected(a.username.as_deref().map(|u| pl.account_name(u)).unwrap_or_default())
        }
        _ => Conn::Disconnected,
    }
}

pub fn status_line(s: &Shell, pl: Platform, p: &Palette) -> Div {
    let (dot, color, text) = match connection(s, pl) {
        Conn::Connected(u) if u.is_empty() => (p.ok_dot, p.ok, t!(accounts.connected).to_string()),
        Conn::Connected(u) => (p.ok_dot, p.ok, t!(accounts.connected_as, name = u)),
        Conn::NeedsLogin => (p.warn, p.warn, t!(accounts.needs_login).to_string()),
        Conn::Disconnected => (p.switch_off, p.muted, t!(accounts.disconnected).to_string()),
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(13.))
        .text_color(color)
        .min_w_0()
        .max_w_full()
        .child(div().size(px(8.)).flex_none().rounded_full().bg(dot))
        .child(div().flex_1().min_w_0().whitespace_normal().child(text))
}

pub fn last_download_text(s: &Shell, pl: Platform) -> String {
    match s
        .stats
        .as_ref()
        .and_then(|st| st.by_platform.iter().find(|x| x.platform == pl))
        .and_then(|x| x.last_download)
    {
        Some(t) => t!(accounts.last_download, when = fmt::when_inside(t)),
        None => t!(accounts.no_downloads).into(),
    }
}

pub fn render(s: &mut Shell, p: &Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let cards: Vec<AnyElement> = Platform::ALL
        .iter()
        .map(|&pl| {
            let files = s
                .stats
                .as_ref()
                .and_then(|st| st.by_platform.iter().find(|x| x.platform == pl))
                .map(|x| x.files)
                .unwrap_or(0);
            ui::card(p)
                .id(SharedString::from(format!("svc-{}", pl.as_str())))
                .flex_1()
                .min_w_0()
                .p(px(18.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .tab_to(p, p.bg)
                .cursor_pointer()
                .hover(|d| d.border_color(p.muted))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(badge(pl, 44.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(pl.title()),
                                )
                                .child(status_line(s, pl, p)),
                        )
                        .child(ui::icon(IconName::ChevronRight, 18., p.muted)),
                )
                .child(
                    ui::row_divider(p)
                        .pt(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .text_size(px(13.))
                        .text_color(p.muted)
                        .child(fmt::files(files))
                        .child(last_download_text(s, pl)),
                )
                .on_click(Shell::go(cx, Page::Service(pl)))
                .into_any_element()
        })
        .collect();

    // two columns, one on a phone
    let per_row = if s.compact { 1 } else { 2 };
    let mut rows = Vec::new();
    let mut it = cards.into_iter().peekable();
    while it.peek().is_some() {
        let mut row: Vec<AnyElement> = it.by_ref().take(per_row).collect();
        while row.len() < per_row {
            // as wide as a card with nothing in it: its padding and border
            row.push(div().flex_1().min_w_0().px(px(19.)).into_any_element());
        }
        rows.push(div().flex().gap(px(16.)).children(row));
    }

    super::frame_for(s.compact, s.framed)
        .child(super::header(p, t!(nav.accounts), t!(accounts.subtitle), vec![]))
        .child(div().flex().flex_col().gap(px(16.)).children(rows))
        .when(false, |d| d)
}
