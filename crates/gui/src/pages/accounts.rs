use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::Platform;
use std::sync::Arc;

use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui;

/// The service's logo (Simple Icons, white on transparent), as a vector image.
fn logo(pl: Platform) -> Arc<Image> {
    thread_local! {
        static LOGOS: [Arc<Image>; 5] = [
            include_bytes!("../../assets/brands/reddit.svg").as_slice(),
            include_bytes!("../../assets/brands/tumblr.svg").as_slice(),
            include_bytes!("../../assets/brands/x.svg").as_slice(),
            include_bytes!("../../assets/brands/bluesky.svg").as_slice(),
            include_bytes!("../../assets/brands/pixiv.svg").as_slice(),
        ]
        .map(|svg| Arc::new(Image::from_bytes(ImageFormat::Svg, svg.to_vec())));
    }
    let i = match pl {
        Platform::Reddit => 0,
        Platform::Tumblr => 1,
        Platform::X => 2,
        Platform::Bluesky => 3,
        Platform::Pixiv => 4,
    };
    LOGOS.with(|l| l[i].clone())
}

/// Visual identity of a service; new networks only need an entry here.
pub fn badge(pl: Platform, size: f32) -> Div {
    let (bg, scale) = match pl {
        Platform::Reddit => (rgb(0xFF4500), 0.62),
        Platform::Tumblr => (rgb(0x36465D), 0.56),
        Platform::X => (rgb(0x000000), 0.5),
        Platform::Bluesky => (rgb(0x1185FE), 0.58),
        Platform::Pixiv => (rgb(0x0096FA), 0.77),
    };
    let glyph = size * scale;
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
        .child(img(logo(pl)).size(px(glyph)).flex_none())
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
            (Some(u), Platform::X | Platform::Tumblr | Platform::Bluesky) => format!("@{u}"),
            // a display name, not a handle
            (Some(u), Platform::Pixiv) => u.clone(),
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

    super::frame_for(s.compact)
        .child(super::header(p, "Аккаунты", "Подключённые сервисы. Нажмите на карточку, чтобы открыть настройки сервиса", vec![]))
        .child(div().flex().flex_col().gap(px(16.)).children(rows))
        .when(false, |d| d)
}
