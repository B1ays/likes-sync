use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::Settings;
use likes_core::links::{NOT_APP_PASSWORD, is_bluesky_app_password};
use likes_core::model::{AuthMode, Platform};
use likes_core::protocol::Request;
use likes_core::service::{OAuthLogin, SignIn, SiteLogin};

use super::accounts::{Conn, connection, last_download_text, status_line};
use super::brand::{badge, brand};
use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Kind};

/// Client ID inputs, one per platform; saved on Enter or when focus leaves.
pub struct ServiceInputs {
    tumblr_secret: Entity<InputState>,
    tumblr_callback: Entity<InputState>,
    tumblr_link: Option<String>,
    tumblr_busy: bool,
    tumblr_error: Option<String>,
    bluesky_name: Entity<InputState>,
    bluesky_password: Entity<InputState>,
    bluesky_busy: bool,
    bluesky_error: Option<String>,
    client_id: Vec<(Platform, Entity<InputState>)>,
    /// Reddit one-time sign-in link from an email.
    magic_link: Entity<InputState>,
    link_error: Option<&'static str>,
    /// Cookie values copied from a browser, per platform and cookie name.
    cookies: Vec<(Platform, &'static str, Entity<InputState>)>,
    /// The cookie form is open (always on a server).
    cookies_open: bool,
    /// Result of the last cookie sign-in: Ok or the message to show.
    cookie_result: Option<(Platform, Result<(), String>)>,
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
        let mut cookies = Vec::new();
        for &pl in Platform::ALL.iter() {
            for &name in pl.site_login().map_or(&[][..], |s| s.cookies) {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("Значение cookie").masked(true));
                subs.push(cx.subscribe(&input, move |shell: &mut Shell, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) && shell.service_inputs.cookie_result.as_ref().is_some_and(|r| r.0 == pl && r.1.is_err()) {
                        shell.service_inputs.cookie_result = None;
                        cx.notify();
                    }
                }));
                cookies.push((pl, name, input));
            }
        }
        let tumblr_secret = cx.new(|cx| InputState::new(window, cx).placeholder("Secret Key").masked(true));
        let tumblr_callback = cx.new(|cx| InputState::new(window, cx).placeholder("http://localhost:65010/callback?…").masked(true));
        let bluesky_name = cx.new(|cx| InputState::new(window, cx).placeholder("name.bsky.social"));
        let bluesky_password = cx.new(|cx| InputState::new(window, cx).placeholder("xxxx-xxxx-xxxx-xxxx").masked(true));
        for input in [&bluesky_name, &bluesky_password] {
            subs.push(cx.subscribe_in(input, window, |shell: &mut Shell, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    bluesky_sign_in(shell, window, cx);
                    cx.notify();
                }
                InputEvent::Change if shell.service_inputs.bluesky_error.take().is_some() => cx.notify(),
                _ => {}
            }));
        }
        Self { bluesky_name, bluesky_password, bluesky_busy: false, bluesky_error: None, tumblr_callback, tumblr_link: None, tumblr_busy: false, tumblr_error: None,
            tumblr_secret, client_id, magic_link, link_error: None, cookies, cookies_open: false, cookie_result: None, _subs: subs }
    }

    pub fn sync(&mut self, _st: &Settings, _cx: &mut Context<Shell>) {}

    fn input(&self, pl: Platform) -> Entity<InputState> {
        self.client_id.iter().find(|(p, _)| *p == pl).map(|(_, i)| i.clone()).expect("input for every platform")
    }
}

/// Signs in with the cookies pasted for `pl`; the daemon checks them with the service first.
fn sign_in_with_cookies(s: &mut Shell, pl: Platform, window: &mut Window, cx: &mut Context<Shell>) {
    let inputs: Vec<(&'static str, Entity<InputState>)> =
        s.service_inputs.cookies.iter().filter(|c| c.0 == pl).map(|c| (c.1, c.2.clone())).collect();
    let mut cookies = std::collections::BTreeMap::new();
    for (name, input) in &inputs {
        let v = input.read(cx).value().trim().to_string();
        if v.is_empty() {
            s.service_inputs.cookie_result = Some((pl, Err(format!("Вставьте значение {name}"))));
            return;
        }
        cookies.insert(name.to_string(), v);
    }
    for (_, input) in &inputs {
        input.update(cx, |i, cx| i.set_value("", window, cx));
    }
    s.service_inputs.cookie_result = None;
    s.try_request(Request::SignInWithCookies { platform: pl, cookies }, cx, move |s, r, _| {
        s.service_inputs.cookie_result = Some((pl, r.map(|_| ())));
        if s.service_inputs.cookie_result.as_ref().is_some_and(|r| r.1.is_ok()) {
            s.service_inputs.cookies_open = false;
        }
    });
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
    let connected = matches!(conn, Conn::Connected(_));
    let ps = s.settings.platform(pl).clone();
    let brand = brand(pl);
    let ways = pl.service().sign_in;
    let way = s.settings.sign_in(pl);
    let login = move |cx: &mut Context<Shell>| Shell::on(cx, move |s, window, cx| {
        if matches!(way, SignIn::OAuth(o) if o.with_secret) {
            let client_id = s.service_inputs.input(pl).read(cx).value().trim().to_string();
            let input = s.service_inputs.tumblr_secret.clone();
            let client_secret = input.read(cx).value().trim().to_string();
            if !client_id.is_empty() && !client_secret.is_empty() {
                input.update(cx, |i, cx| i.set_value("", window, cx));
            }
            s.send(Request::StartTumblrLogin { client_id, client_secret }, cx);
        } else {
            s.send(Request::StartLogin { platform: pl, link: None }, cx);
        }
    });
    // the sign-in window opens on the computer that runs the program: only from its own window
    let window_login = s.caps.local;
    // an app password is typed into the form below, here and in a browser alike
    let login_button = window_login && !matches!(way, SignIn::AppPassword);

    let actions: Vec<AnyElement> = match conn {
        Conn::Disconnected if !login_button => vec![],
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
        .flex_wrap()
        .items_center()
        .gap(px(16.))
        .mt(px(-8.))
        .child(badge(pl, 52.))
        .child(div().flex_1().min_w(px(160.)).child(ui::h1(pl.title())).child(status_line(s, pl, p)))
        .child(div().flex().flex_wrap().gap(px(8.)).children(actions));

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
            .child(div().flex_1().min_w_0().text_size(px(13.)).child(match way {
                SignIn::AppPassword => format!("Срок доступа к {} истёк. Введите пароль приложения в разделе «Подключение», чтобы продолжить загрузку.", pl.title()),
                _ if window_login => format!("Срок доступа к {} истёк. Войдите снова, чтобы продолжить загрузку {}.", pl.title(), brand.feeds),
                _ if pl.site_login().is_some() => format!("Срок доступа к {} истёк. Вставьте новые cookie, чтобы продолжить загрузку {}.", pl.title(), brand.feeds),
                _ if s.caps.server => format!("Срок доступа истёк. Подключите {} снова в разделе «Подключение».", pl.title()),
                _ => format!("Войдите в {} снова в приложении на компьютере.", pl.title()),
            }))
            .when(login_button, |d| d.child(ui::button("relogin", p, Kind::Primary, None, "Войти снова", login(cx))))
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
        .when(ways.len() > 1, |d| d.child(
            div().w_full().max_w(px(320.)).child(ui::segmented(
                p,
                &format!("mode-{}", pl.as_str()),
                ways.iter()
                    .map(|w| {
                        let label = match w {
                            SignIn::Site(_) => "Вход через сайт",
                            SignIn::OAuth(_) => "Официальный API",
                            SignIn::AppPassword => "Пароль приложения",
                        };
                        (label.into(), ps.mode == w.mode(), set_mode(w.mode(), cx))
                    })
                    .collect(),
            )),
        ))
        .child(div().text_size(px(12.)).text_color(p.muted).line_height(relative(1.5)).child(connection_note(pl, way, connected, window_login, s.caps.server)));
    match way {
        SignIn::AppPassword if !connected => conn_card = conn_card.child(bluesky_form(s, p, cx)),
        SignIn::AppPassword => {}
        SignIn::Site(site) => {
            conn_card = conn_card.child(cookie_form(s, pl, site, p, cx));
            if site.mail_link.is_some() && window_login {
                conn_card = conn_card.child(mail_link_form(s, p, cx));
            }
        }
        SignIn::OAuth(app) => {
            if app.on_server && s.caps.server && !connected {
                conn_card = conn_card.child(tumblr_form(s, p, cx));
            }
            // an id is kept in the settings; a secret is typed for each sign-in
            if !app.with_secret || window_login && !connected {
                conn_card = conn_card.children(oauth_app_fields(s, pl, app, p, cx));
            }
        }
    }
    let by_source = s.stats.as_ref().map(|st| st.by_source.clone()).unwrap_or_default();
    let feeds = section(p, "Ленты").children(pl.sources().iter().map(|&src| {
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
    }))
    .when_some(brand.skipped, |d, text| {
        d.child(div().text_size(px(12.)).line_height(relative(1.5)).text_color(p.muted).child(text))
    });

    let shell = cx.entity().downgrade();
    let params = section(p, "Параметры").child(switch_row(
        SharedString::from(format!("nsfw-{}", pl.as_str())),
        ps.download_nsfw,
        "Загружать посты 18+".into(),
        brand.nsfw.into(),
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

    super::frame_for(s.compact)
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
            super::columns(s.compact)
                .gap(px(16.))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(16.)).child(conn_card).child(feeds))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(16.)).child(params).child(stats)),
        )
}

/// How the service is connected, or how to connect it from here.
fn connection_note(pl: Platform, way: &SignIn, connected: bool, window_login: bool, server: bool) -> SharedString {
    let title = pl.title();
    // with a choice of ways the text explains the chosen one, connected or not
    if connected && pl.service().sign_in.len() == 1 {
        return match way {
            SignIn::Site(_) => format!("{title} подключён через сайт. Когда срок входа истечёт, программа попросит войти снова."),
            SignIn::OAuth(_) | SignIn::AppPassword => format!("{title} подключён через официальный API. Доступ обновляется автоматически."),
        }
        .into();
    }
    match way {
        SignIn::OAuth(app) if app.on_server && server => format!(
            "В настройках приложения {title} укажите адрес возврата OAuth 2 {}. Входите через HTTPS или локальное подключение.",
            app.redirect_uri
        )
        .into(),
        SignIn::Site(_) if !window_login => "Отсюда окно для входа не открыть: вставьте cookie из браузера, в котором вы вошли в аккаунт.".into(),
        SignIn::OAuth(_) if !window_login && pl.site_login().is_none() => format!("Подключите {title} через OAuth в окне приложения на компьютере.").into(),
        SignIn::OAuth(_) if !window_login && server => "На сервере вход через официальный API недоступен: войти можно только в программе на компьютере. Выберите вход через сайт и вставьте cookie.".into(),
        SignIn::OAuth(_) if !window_login => "Вход через официальный API открывается только в окне программы на компьютере. Здесь выберите вход через сайт и вставьте cookie.".into(),
        _ => brand(pl).sign_in_note(way.mode()).into(),
    }
}

/// Reddit's one-time sign-in link from an email.
fn mail_link_form(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let err = s.service_inputs.link_error;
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
                .child(div().flex_1().min_w_0().child(Input::new(&s.service_inputs.magic_link)))
                .child(ui::button("link-login", p, Kind::Normal, None, "Войти по ссылке", Shell::on(cx, login_with_link))),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(if err.is_some() { p.danger } else { p.muted })
                .child(err.unwrap_or("Если Reddit прислал на почту ссылку для входа, вставьте её сюда. Ссылка одноразовая.")),
        )
}

/// The keys of the user's registered app and the address to register it with.
fn oauth_app_fields(s: &Shell, pl: Platform, app: &'static OAuthLogin, p: &Palette, cx: &mut Context<Shell>) -> Vec<Div> {
    let id = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::lbl(p, if app.with_secret { "OAuth Consumer Key" } else { "Client ID приложения" }))
        .child(Input::new(&s.service_inputs.input(pl)));
    let address = div()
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
        .child(app.redirect_uri);
    let redirect = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::lbl(p, format!("Адрес возврата — укажите его в настройках приложения {}", pl.title())))
        .child(div().flex().gap(px(8.)).child(address).child(ui::button(
            "copy-redirect",
            p,
            Kind::Normal,
            Some(IconName::Copy),
            "Копировать",
            Shell::on(cx, move |s, _, cx| s.copy_text(app.redirect_uri, "Адрес скопирован", cx)),
        )));
    let mut out = vec![id];
    if app.with_secret {
        out.push(ui::lbl(p, "Secret Key"));
        out.push(div().child(Input::new(&s.service_inputs.tumblr_secret)));
    }
    out.push(redirect);
    out
}

/// Checks the input here, so an account's main password never leaves this form.
fn bluesky_sign_in(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let form = &mut s.service_inputs;
    if form.bluesky_busy {
        return;
    }
    let identifier = form.bluesky_name.read(cx).value().trim().to_string();
    let password = form.bluesky_password.read(cx).value().trim().to_string();
    if identifier.is_empty() {
        form.bluesky_error = Some("Введите имя пользователя, например name.bsky.social".into());
        return;
    }
    if !is_bluesky_app_password(&password) {
        form.bluesky_error = Some(if password.is_empty() { "Введите пароль приложения".into() } else { NOT_APP_PASSWORD.into() });
        return;
    }
    form.bluesky_password.update(cx, |i, cx| i.set_value("", window, cx));
    form.bluesky_busy = true;
    form.bluesky_error = None;
    s.try_request(Request::SignInWithAppPassword { platform: Platform::Bluesky, identifier, password }, cx, |s, r, cx| {
        s.service_inputs.bluesky_busy = false;
        s.service_inputs.bluesky_error = r.err();
        s.refresh_accounts(cx);
    });
}

fn bluesky_form(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let form = &s.service_inputs;
    let block = div().flex().flex_col().min_w_0().gap(px(12.));
    if form.bluesky_busy {
        return block.child(ui::sub(p, "Подключение к Bluesky…"));
    }
    let (note, color) = match &form.bluesky_error {
        Some(e) => (e.clone(), p.danger),
        None => (
            "Создайте пароль в Bluesky: Настройки → Конфиденциальность и безопасность → Пароли приложений. Likes Sync его не сохраняет.".into(),
            p.muted,
        ),
    };
    let field = |label: &str, input: Input| div().flex().flex_col().gap(px(6.)).child(ui::lbl(p, label.to_string())).child(input);
    block
        .child(field("Имя пользователя", Input::new(&form.bluesky_name)))
        .child(field("Пароль приложения", Input::new(&form.bluesky_password).mask_toggle()))
        .child(div().text_size(px(12.)).line_height(relative(1.5)).text_color(color).child(note))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(ui::button("bluesky-login", p, Kind::Primary, None, "Войти", Shell::on(cx, bluesky_sign_in)))
                .child(ui::button(
                    "bluesky-create",
                    p,
                    Kind::Normal,
                    None,
                    "Создать пароль в Bluesky",
                    Shell::on(cx, |s, _, _| s.backend.open_url("https://bsky.app/settings/app-passwords")),
                )),
        )
}

fn tumblr_start(s: &mut Shell, _: &mut Window, cx: &mut Context<Shell>) {
    if s.service_inputs.tumblr_busy { return; }
    let key = s.service_inputs.input(Platform::Tumblr).read(cx).value().trim().to_string();
    if key.is_empty() {
        s.service_inputs.tumblr_error = Some("Введите OAuth Consumer Key".into());
        return;
    }
    s.service_inputs.tumblr_busy = true;
    s.service_inputs.tumblr_error = None;
    let task = s.backend.tumblr_start(key, cx);
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            s.service_inputs.tumblr_busy = false;
            match result {
                Ok(url) => s.service_inputs.tumblr_link = Some(url),
                Err(message) => s.service_inputs.tumblr_error = Some(message),
            }
            cx.notify();
        });
    }).detach();
}

fn tumblr_finish(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let form = &mut s.service_inputs;
    if form.tumblr_busy { return; }
    let callback = form.tumblr_callback.read(cx).value().trim().to_string();
    let secret = form.tumblr_secret.read(cx).value().trim().to_string();
    if callback.is_empty() || secret.is_empty() {
        form.tumblr_error = Some("Вставьте полный URL возврата и Secret Key".into());
        return;
    }
    form.tumblr_busy = true;
    form.tumblr_error = None;
    for input in [&form.tumblr_callback, &form.tumblr_secret] {
        input.update(cx, |i, cx| i.set_value("", window, cx));
    }
    let task = s.backend.tumblr_finish(callback, secret, cx);
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            s.service_inputs.tumblr_busy = false;
            match result {
                Ok(()) => {
                    s.service_inputs.tumblr_link = None;
                    s.refresh_accounts(cx);
                }
                Err(message) => s.service_inputs.tumblr_error = Some(message),
            }
            cx.notify();
        });
    }).detach();
}

fn tumblr_form(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let form = &s.service_inputs;
    let block = div().flex().flex_col().min_w_0().gap(px(8.));
    if form.tumblr_busy {
        return block.child(ui::sub(p, "Подключение к Tumblr…"));
    }
    let block = if let Some(url) = form.tumblr_link.clone() {
        block
            .child(ui::button("tumblr-open", p, Kind::Normal, Some(IconName::ExternalLink), "Открыть Tumblr",
                Shell::on(cx, move |s, _, _| s.backend.open_url(&url))))
            .child(ui::sub(p, "Разрешите доступ в новой вкладке. Даже если localhost не откроется, скопируйте весь URL из адресной строки и вставьте ниже. Ссылка действует 10 минут."))
            .child(ui::lbl(p, "URL возврата"))
            .child(Input::new(&form.tumblr_callback))
            .child(ui::lbl(p, "Secret Key"))
            .child(Input::new(&form.tumblr_secret))
            .child(ui::button("tumblr-finish", p, Kind::Primary, None, "Подключить Tumblr", Shell::on(cx, tumblr_finish)))
            .child(ui::link("tumblr-reset", p, "Начать заново", Shell::on(cx, |s, window, cx| {
                let form = &mut s.service_inputs;
                form.tumblr_link = None;
                form.tumblr_error = None;
                for input in [&form.tumblr_callback, &form.tumblr_secret] {
                    input.update(cx, |i, cx| i.set_value("", window, cx));
                }
            })))
    } else {
        block
            .child(ui::lbl(p, "OAuth Consumer Key"))
            .child(Input::new(&form.input(Platform::Tumblr)))
            .child(ui::button("tumblr-start", p, Kind::Primary, None, "Получить ссылку", Shell::on(cx, tumblr_start)))
    };
    block.when_some(form.tumblr_error.clone(), |d, msg| d.child(div().text_size(px(13.)).text_color(p.danger).child(msg)))
}

/// Sign-in with cookies copied from a browser: the only way on a server, a
/// fallback behind a link in the window.
fn cookie_form(s: &Shell, pl: Platform, site: &SiteLogin, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let open = !s.caps.local || s.service_inputs.cookies_open;
    let result = s.service_inputs.cookie_result.as_ref().filter(|r| r.0 == pl).map(|r| r.1.clone());
    let block = ui::row_divider(p).pt(px(12.)).flex().flex_col().gap(px(8.));
    if !open {
        return block
            .child(ui::link(
                SharedString::from(format!("cookies-open-{}", pl.as_str())),
                p,
                "Вставить cookie из браузера вручную",
                Shell::on(cx, |s, _, _| s.service_inputs.cookies_open = true),
            ))
            .when_some(result.filter(|r| r.is_ok()), |d, _| d.child(div().text_size(px(12.)).text_color(p.ok).child("Вход выполнен")));
    }
    let names = match site.cookies {
        [first @ .., last] if !first.is_empty() => format!("{} и {last}", first.join(", ")),
        one => one.concat(),
    };
    let inputs = s.service_inputs.cookies.iter().filter(|c| c.0 == pl).map(|(_, name, input)| {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(ui::lbl(p, name.to_string()))
            .child(Input::new(input).mask_toggle())
    });
    let (note, color) = match &result {
        Some(Err(e)) => (e.clone(), p.danger),
        Some(Ok(())) => ("Вход выполнен".to_string(), p.ok),
        None => (
            format!(
                "Откройте {} в браузере, где вы уже вошли в аккаунт. В инструментах разработчика (F12) на вкладке Application → Cookies скопируйте {}. Cookie дают полный доступ к аккаунту: не показывайте их никому.",
                pl.service().site,
                names
            ),
            p.muted,
        ),
    };
    block
        .child(ui::lbl(p, "Вход с cookie из браузера"))
        .children(inputs)
        .child(div().text_size(px(12.)).line_height(relative(1.5)).text_color(color).child(note))
        .child(
            div().flex().gap(px(8.)).child(ui::button(
                SharedString::from(format!("cookies-save-{}", pl.as_str())),
                p,
                Kind::Primary,
                None,
                "Войти с cookie",
                Shell::on(cx, move |s, window, cx| sign_in_with_cookies(s, pl, window, cx)),
            )),
        )
}

#[cfg(test)]
mod tests {
    use super::connection_note;
    use likes_core::config::Settings;
    use likes_core::model::{AuthMode, Platform};

    #[test]
    fn notes_fit_the_place_and_the_way() {
        let note = |p: Platform, mode: AuthMode, connected: bool, window: bool, server: bool| {
            let mut st = Settings::default();
            st.platform_mut(p).mode = mode;
            connection_note(p, st.sign_in(p), connected, window, server).to_string()
        };
        use AuthMode::{Cookie, OAuth};
        let cases = [
            // the program's window
            (note(Platform::Reddit, Cookie, false, true, false), "Вход в окне Reddit"),
            (note(Platform::Reddit, Cookie, true, true, false), "Вход в окне Reddit"),
            (note(Platform::X, OAuth, false, true, false), "Нужен ваш аккаунт разработчика X"),
            (note(Platform::Tumblr, OAuth, false, true, false), "Зарегистрируйте приложение"),
            (note(Platform::Tumblr, OAuth, true, true, false), "Tumblr подключён через официальный API"),
            (note(Platform::Bluesky, OAuth, true, true, false), "Bluesky подключён через официальный API"),
            (note(Platform::Pixiv, Cookie, true, true, false), "Pixiv подключён через сайт"),
            // a browser: the desktop program, then a server
            (note(Platform::X, Cookie, false, false, false), "Отсюда окно для входа не открыть"),
            (note(Platform::Pixiv, Cookie, false, false, true), "Отсюда окно для входа не открыть"),
            (note(Platform::Reddit, OAuth, false, false, false), "Вход через официальный API открывается только в окне"),
            (note(Platform::Reddit, OAuth, false, false, true), "На сервере вход через официальный API недоступен"),
            (note(Platform::Tumblr, OAuth, false, false, false), "Подключите Tumblr через OAuth в окне"),
            (note(Platform::Tumblr, OAuth, false, false, true), "В настройках приложения Tumblr укажите адрес возврата OAuth 2 http://localhost:65010/callback."),
            (note(Platform::Bluesky, OAuth, false, false, true), "Вход по имени пользователя и паролю приложения"),
        ];
        for (got, want) in cases {
            assert!(got.starts_with(want), "{got:?} / {want:?}");
        }
    }
}
