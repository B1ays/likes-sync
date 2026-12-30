use crate::ui::TabStop as _;
use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::Platform;
use likes_core::protocol::PluginState;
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
    if super::service::waiting(s, pl).is_some() {
        return dot_line(p.switch_off, p.muted, t!(sources.waiting_browser).to_string());
    }
    let (dot, color, text) = match connection(s, pl) {
        Conn::Connected(u) if u.is_empty() => (p.ok_dot, p.ok, t!(sources.connected).to_string()),
        Conn::Connected(u) => (p.ok_dot, p.ok, t!(sources.connected_as, name = u)),
        Conn::NeedsLogin => (p.warn, p.warn, t!(sources.needs_login).to_string()),
        Conn::Disconnected => (p.switch_off, p.muted, t!(sources.disconnected).to_string()),
    };
    dot_line(dot, color, text)
}

/// A state: a dot and a few words.
pub(super) fn dot_line(dot: Hsla, color: Hsla, text: String) -> Div {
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

pub(super) fn files_of(s: &Shell, pl: Platform) -> u64 {
    let of = |st: &likes_core::model::StorageStats| {
        st.by_platform.iter().find(|x| x.platform == pl).map(|x| x.files)
    };
    s.stats.as_ref().and_then(of).unwrap_or(0)
}

/// Services the program cannot update now: their plugin is off or broken, then those
/// that only files are left from.
fn stopped(s: &Shell) -> Vec<Platform> {
    let plugins = &s.plugins.list;
    let mut out: Vec<Platform> =
        plugins.plugins.iter().filter_map(|p| p.id).filter(|id| !id.is_known()).collect();
    let hidden = |id| plugins.removed.iter().any(|r| r.id == id && r.hidden);
    for row in s.stats.iter().flat_map(|st| &st.by_platform) {
        let id = row.platform;
        if row.files > 0
            && id != Platform::LOCAL
            && !id.is_known()
            && !out.contains(&id)
            && !hidden(id)
        {
            out.push(id);
        }
    }
    out
}

pub fn last_download_text(s: &Shell, pl: Platform) -> String {
    match s
        .stats
        .as_ref()
        .and_then(|st| st.by_platform.iter().find(|x| x.platform == pl))
        .and_then(|x| x.last_download)
    {
        Some(t) => t!(sources.last_download, when = fmt::when_inside(t)),
        None => t!(sources.no_downloads).into(),
    }
}

fn card(s: &Shell, pl: Platform, p: &Palette, cx: &mut Context<Shell>) -> AnyElement {
    let files = files_of(s, pl);
    let mut count = fmt::files(files);
    let mut page = Page::Service(pl);
    let status = if pl.is_known() {
        status_line(s, pl, p)
    } else if let Some(plugin) = s.plugins.of(pl) {
        page = Page::Plugins;
        match plugin.state {
            PluginState::Off | PluginState::On => {
                dot_line(p.switch_off, p.muted, t!(plugins.is_off).into())
            }
            _ => dot_line(p.warn, p.warn, t!(plugins.is_broken).into()),
        }
    } else {
        count = t!(plugins.files_left, n = files);
        dot_line(p.switch_off, p.muted, t!(plugins.is_removed).into())
    };
    card_of(pl, page, status, p, cx)
        .child(facts(p).child(count).child(last_download_text(s, pl)))
        .into_any_element()
}

/// The lines under the name.
pub(super) fn facts(p: &Palette) -> Div {
    ui::row_divider(p)
        .pt(px(12.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .text_size(px(13.))
        .text_color(p.muted)
}

/// The card of a source with its name and state; a click opens its page.
pub(super) fn card_of(
    pl: Platform,
    page: Page,
    status: Div,
    p: &Palette,
    cx: &mut Context<Shell>,
) -> Stateful<Div> {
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
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(pl.title().to_string()),
                                )
                                .when(pl.is_plugin(), |d| {
                                    d.child(ui::tag(t!(plugins.chip), p.muted, p.seg))
                                }),
                        )
                        .child(status),
                )
                .child(ui::icon(IconName::ChevronRight, 18., p.muted)),
        )
        .on_click(Shell::go(cx, page))
}

pub fn render(s: &mut Shell, p: &Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let mut cards: Vec<AnyElement> =
        Platform::all().chain(stopped(s)).map(|pl| card(s, pl, p, cx)).collect();
    cards.push(super::local::on_sources(s, p, cx));
    let plugins = ui::extra_button(
        "plugins",
        p,
        ui::Extra::Puzzle,
        t!(plugins.title),
        Shell::go(cx, Page::Plugins),
    );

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

    let head =
        super::header(p, t!(nav.sources), t!(sources.subtitle), vec![plugins.into_any_element()]);
    super::screen(
        s.compact,
        s.framed,
        &s.main_scroll,
        div().child(head),
        div().child(div().flex().flex_col().gap(px(16.)).children(rows)),
    )
}
