use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::Settings;
use likes_core::model::{AuthMode, Platform, Source};
use likes_ipc::Request;

use super::accounts::{Conn, badge, connection, last_download_text, status_line};
use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Kind};

/// Loopback address the daemon listens on during OAuth sign-in.
const REDIRECT_URI: &str = "http://127.0.0.1:65010/callback";

/// Client ID inputs, one per platform; saved on Enter or when focus leaves.
pub struct ServiceInputs {
    client_id: Vec<(Platform, Entity<InputState>)>,
    /// Reddit one-time sign-in link from an email.
    magic_link: Entity<InputState>,
    link_error: Option<&'static str>,
    _subs: Vec<Subscription>,
}

impl ServiceInputs {
    pub fn new(st: &Settings, window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let mut client_id = Vec::new();
        let mut subs = Vec::new();
        for &pl in Platform::ALL.iter() {
            let value = st.platform(pl).client_id.clone();
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Client ID").default_value(value));
            subs.push(cx.subscribe(&input, move |shell: &mut Shell, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let v = input.read(cx).value().trim().to_string();
                    if v != shell.settings.platform(pl).client_id {
                        let mut st = shell.settings.clone();
                        st.platform_mut(pl).client_id = v;
                        shell.save_settings(st, cx);
                    }
                }
            }));
            client_id.push((pl, input));
        }
        let magic_link = cx.new(|cx| InputState::new(window, cx).placeholder("https://www.reddit.com/magic_link/…"));
        subs.push(cx.subscribe(&magic_link, |shell: &mut Shell, _, ev: &InputEvent, cx| match ev {
            InputEvent::PressEnter { .. } => {
                shell.pending_link_login = true;
                cx.notify();
            }
            InputEvent::Change => {
                shell.service_inputs.link_error = None;
                cx.notify();
            }
            _ => {}
        }));
        Self { client_id, magic_link, link_error: None, _subs: subs }
    }

    pub fn sync(&mut self, _st: &Settings, _cx: &mut Context<Shell>) {}

    fn input(&self, pl: Platform) -> Entity<InputState> {
        self.client_id.iter().find(|(p, _)| *p == pl).map(|(_, i)| i.clone()).expect("input for every platform")
    }
}

/// Sends the pasted Reddit sign-in link to the daemon, which opens it in the login window.
pub fn login_with_link(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let input = s.service_inputs.magic_link.clone();
    let raw = input.read(cx).value().to_string();
    match likes_core::links::reddit_magic_link(&raw) {
        Some(link) => {
            s.service_inputs.link_error = None;
            input.update(cx, |i, cx| i.set_value("", window, cx));
            s.send(Request::StartLogin { platform: Platform::Reddit, link: Some(link) }, cx);
        }
        None => s.service_inputs.link_error = Some("Нужна ссылка из письма Reddit вида https://www.reddit.com/magic_link/…"),
    }
    cx.notify();
}

fn feeds_phrase(pl: Platform) -> &'static str {
    match pl {
        Platform::Reddit => "голосов и сохранённых постов",
        Platform::X => "лайков и закладок",
    }
}

fn nsfw_note(pl: Platform) -> &'static str {
    match pl {
        Platform::Reddit => "Посты с отметкой NSFW",
        Platform::X => "Твиты, отмеченные как чувствительный контент",
    }
}

fn mode_note(pl: Platform, mode: AuthMode) -> &'static str {
    match (pl, mode) {
        (Platform::Reddit, AuthMode::Cookie) => "Вход в окне Reddit, как в браузере. Подходит для большинства пользователей.",
        (Platform::X, AuthMode::Cookie) => "Вход в окне X, как в браузере. Подходит для большинства пользователей.",
        (Platform::Reddit, AuthMode::OAuth) => "Нужно ваше приложение Reddit с типом «installed app». Вход откроется в браузере.",
        (Platform::X, AuthMode::OAuth) => "Нужен ваш аккаунт разработчика X с платным тарифом. Вход откроется в браузере.",
    }
}

fn section(p: &Palette, title: &str) -> Div {
    ui::card(p).px(px(18.)).py(px(16.)).flex().flex_col().gap(px(14.)).child(ui::h2(title.to_string()))
}

fn switch_row(id: SharedString, checked: bool, title: String, note: String, p: &Palette, on: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(Switch::new(id).checked(checked).on_click(on))
        .child(
            div()
                .flex_1()
                .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(title))
                .child(div().text_size(px(12.)).text_color(p.muted).child(note)),
        )
}

pub fn render(s: &mut Shell, pl: Platform, p: &Palette, _window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let conn = connection(s, pl);
    let ps = s.settings.platform(pl).clone();
    let login = move |cx: &mut Context<Shell>| Shell::on(cx, move |s, _, cx| s.send(Request::StartLogin { platform: pl, link: None }, cx));

    let actions: Vec<AnyElement> = match conn {
        Conn::Disconnected => vec![ui::button("login", p, Kind::Primary, None, "Войти", login(cx)).into_any_element()],
        _ => vec![
            ui::button(
                "sync-one",
                p,
                Kind::Normal,
                Some(IconName::RefreshCw),
                "Синхронизировать",
                Shell::on(cx, move |s, _, cx| s.send(Request::SyncPlatform { platform: pl }, cx)),
            )
            .into_any_element(),
            ui::button("logout", p, Kind::Danger, None, "Выйти", Shell::on(cx, move |s, _, cx| s.send(Request::Logout { platform: pl }, cx)))
                .into_any_element(),
        ],
    };

    let header = div()
        .flex()
        .items_center()
        .gap(px(16.))
        .mt(px(-8.))
        .child(badge(pl, 52.))
        .child(div().flex_1().child(ui::h1(pl.title())).child(status_line(s, pl, p)))
        .child(div().flex().gap(px(8.)).children(actions));

    let banner = matches!(conn, Conn::NeedsLogin).then(|| {
        ui::card(p)
            .bg(p.warn_bg)
            .border_color(p.warn_border)
            .px(px(16.))
            .py(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(ui::icon(IconName::TriangleAlert, 18., p.warn))
            .child(div().flex_1().text_size(px(13.)).child(format!(
                "Срок доступа к {} истёк. Войдите снова, чтобы продолжить загрузку {}.",
                pl.title(),
                feeds_phrase(pl)
            )))
            .child(ui::button("relogin", p, Kind::Primary, None, "Войти снова", login(cx)))
    });

    let set_mode = move |mode: AuthMode, cx: &mut Context<Shell>| {
        Shell::on(cx, move |s, _, cx| {
            if s.settings.platform(pl).mode != mode {
                let mut st = s.settings.clone();
                st.platform_mut(pl).mode = mode;
                s.settings.platform_mut(pl).mode = mode;
                s.save_settings(st, cx);
            }
        })
    };
    let mut conn_card = section(p, "Подключение")
        .gap(px(12.))
        .child(
            div().w(px(320.)).child(ui::segmented(
                p,
                &format!("mode-{}", pl.as_str()),
                vec![
                    ("Вход через сайт".into(), ps.mode == AuthMode::Cookie, set_mode(AuthMode::Cookie, cx)),
                    ("Официальный API".into(), ps.mode == AuthMode::OAuth, set_mode(AuthMode::OAuth, cx)),
                ],
            )),
        )
        .child(div().text_size(px(12.)).text_color(p.muted).line_height(relative(1.5)).child(mode_note(pl, ps.mode)));
    if pl == Platform::Reddit && ps.mode == AuthMode::Cookie {
        let input = s.service_inputs.magic_link.clone();
        let err = s.service_inputs.link_error;
        conn_card = conn_card.child(
            ui::row_divider(p)
                .pt(px(12.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(ui::lbl(p, "Вход по ссылке из письма"))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(Input::new(&input)))
                        .child(ui::button("link-login", p, Kind::Normal, None, "Войти по ссылке", Shell::on(cx, login_with_link))),
                )
                .child(div().text_size(px(12.)).text_color(if err.is_some() { p.danger } else { p.muted }).child(
                    err.unwrap_or("Если Reddit прислал на почту ссылку для входа, вставьте её сюда. Ссылка одноразовая."),
                )),
        );
    }
    if ps.mode == AuthMode::OAuth {
        let input = s.service_inputs.input(pl);
        conn_card = conn_card
            .child(div().flex().flex_col().gap(px(6.)).child(ui::lbl(p, "Client ID приложения")).child(Input::new(&input)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(ui::lbl(p, format!("Адрес возврата — укажите его в настройках приложения {}", pl.title())))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(34.))
                                    .px(px(10.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(p.border)
                                    .bg(p.read_only)
                                    .text_size(px(13.))
                                    .child(REDIRECT_URI),
                            )
                            .child(ui::button(
                                "copy-redirect",
                                p,
                                Kind::Normal,
                                Some(IconName::Copy),
                                "Копировать",
                                Shell::on(cx, |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(REDIRECT_URI.to_string()))),
                            )),
                    ),
            );
    }

    let by_source = s.stats.as_ref().map(|st| st.by_source.clone()).unwrap_or_default();
    let feeds = section(p, "Ленты").children(Source::ALL.iter().filter(|src| src.platform() == pl).map(|&src| {
        let files = by_source.iter().find(|r| r.key == src.as_str()).map(|r| r.files).unwrap_or(0);
        let checked = s.settings.sources.enabled(src);
        let shell = cx.entity().downgrade();
        switch_row(
            SharedString::from(format!("feed-{}", src.as_str())),
            checked,
            src.title().to_string(),
            fmt::files(files),
            p,
            move |v, _, cx| {
                let v = *v;
                let _ = shell.update(cx, |s, cx| {
                    let mut st = s.settings.clone();
                    st.sources.set(src, v);
                    s.settings.sources.set(src, v);
                    s.save_settings(st, cx);
                    cx.notify();
                });
            },
        )
    }));

    let shell = cx.entity().downgrade();
    let params = section(p, "Параметры").child(switch_row(
        SharedString::from(format!("nsfw-{}", pl.as_str())),
        ps.download_nsfw,
        "Загружать посты 18+".into(),
        nsfw_note(pl).into(),
        p,
        move |v, _, cx| {
            let v = *v;
            let _ = shell.update(cx, |s, cx| {
                let mut st = s.settings.clone();
                st.platform_mut(pl).download_nsfw = v;
                s.settings.platform_mut(pl).download_nsfw = v;
                s.save_settings(st, cx);
                cx.notify();
            });
        },
    ));

    let summary = s.stats.as_ref().and_then(|st| st.by_platform.iter().find(|x| x.platform == pl).cloned());
    let stat = |label: &str, value: String| {
        div()
            .flex_1()
            .child(ui::lbl(p, label.to_string()))
            .child(div().mt(px(2.)).text_size(px(20.)).font_weight(FontWeight::BOLD).child(value))
    };
    let stats = section(p, "Статистика")
        .gap(px(10.))
        .child(
            div()
                .flex()
                .gap(px(12.))
                .child(stat("Файлов", fmt::num(summary.as_ref().map(|x| x.files).unwrap_or(0))))
                .child(stat("Объём", fmt::bytes(summary.as_ref().map(|x| x.bytes).unwrap_or(0)))),
        )
        .child(ui::row_divider(p).pt(px(10.)).text_size(px(13.)).text_color(p.muted).child(last_download_text(s, pl)));

    super::frame()
        .child(
            div()
                .id("back")
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(13.))
                .text_color(p.accent_text)
                .cursor_pointer()
                .hover(|d| d.underline())
                .child(ui::icon(IconName::ArrowLeft, 14., p.accent_text))
                .child("Аккаунты")
                .on_click(Shell::go(cx, Page::Accounts)),
        )
        .child(header)
        .when_some(banner, |d, b| d.child(b))
        .child(
            div()
                .flex()
                .gap(px(16.))
                .items_start()
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(16.)).child(conn_card).child(feeds))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(16.)).child(params).child(stats)),
        )
}
