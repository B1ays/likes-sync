use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::Platform;

use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui;

/// Visual identity of a service; new networks only need an entry here.
pub fn badge(pl: Platform, size: f32) -> Div {
    let (bg, letter) = match pl {
        Platform::Reddit => (rgb(0xD4501E), "R"),
        Platform::X => (rgb(0x16181C), "X"),
    };
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(10.))
        .bg(bg)
        .border_1()
        .border_color(hsla(0., 0., 1., 0.12))
        .flex()
        .items_center()
        .justify_center()
        .text_color(white())
        .text_size(px(size * 0.44))
        .font_weight(FontWeight::BOLD)
        .child(letter)
}

pub enum Conn {
    Connected(String),
    NeedsLogin,
    Disconnected,
}

pub fn connection(s: &Shell, pl: Platform) -> Conn {
    match s.account(pl) {
        Some(a) if a.connected && a.last_error.is_some() => Conn::NeedsLogin,
        Some(a) if a.connected => Conn::Connected(match (&a.username, pl) {
            (Some(u), Platform::Reddit) => format!("u/{u}"),
            (Some(u), Platform::X) => format!("@{u}"),
            (None, _) => String::new(),
        }),
        _ => Conn::Disconnected,
    }
}

pub fn status_line(s: &Shell, pl: Platform, p: &Palette) -> Div {
    let (dot, color, text) = match connection(s, pl) {
        Conn::Connected(u) if u.is_empty() => (p.ok_dot, p.ok, "Подключён".to_string()),
        Conn::Connected(u) => (p.ok_dot, p.ok, format!("Подключён · {u}")),
        Conn::NeedsLogin => (p.warn, p.warn, "Нужен повторный вход".to_string()),
        Conn::Disconnected => (p.switch_off, p.muted, "Не подключён".to_string()),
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
    match s.stats.as_ref().and_then(|st| st.by_platform.iter().find(|x| x.platform == pl)).and_then(|x| x.last_download) {
        Some(t) => format!("Последняя загрузка {}", lower_first(&fmt::when(t))),
        None => "Загрузок ещё не было".into(),
    }
}

pub fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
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
                                .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(pl.title()))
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
        .chain(std::iter::once(
            div()
                .flex_1()
                .min_w_0()
                .min_h(px(150.))
                .p(px(18.))
                .rounded(px(10.))
                .border_2()
                .border_dashed()
                .border_color(p.border)
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(6.))
                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(p.muted).child("Другие сервисы"))
                .child(ui::sub(p, "Появятся в следующих версиях"))
                .into_any_element(),
        ))
        .collect();

    // 3 columns grid, one on a phone
    let per_row = if s.compact { 1 } else { 3 };
    let mut rows = Vec::new();
    let mut it = cards.into_iter().peekable();
    while it.peek().is_some() {
        let mut row: Vec<AnyElement> = it.by_ref().take(per_row).collect();
        while row.len() < per_row {
            row.push(div().flex_1().into_any_element());
        }
        rows.push(div().flex().gap(px(16.)).children(row));
    }

    super::frame_for(s.compact)
        .child(super::header(p, "Аккаунты", "Подключённые сервисы. Нажмите на карточку, чтобы открыть настройки сервиса", vec![]))
        .child(div().flex().flex_col().gap(px(16.)).children(rows))
        .when(false, |d| d)
}
