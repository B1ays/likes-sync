use crate::ui::TabStop as _;
use gpui_kit::component::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::Settings;
use likes_core::model::{AuthMode, BrowserLogin, Platform};
use likes_core::protocol::{Browser, LogLevel, OpenIn, Request, Response};
use likes_core::service::{AppPasswordLogin, MailLink, OAuthLogin, SignIn, SiteLogin};
use likes_core::t;

use super::accounts::{Conn, connection, last_download_text, status_line};
use super::brand::badge;
use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Handler, Kind};

/// What is typed into the services' sign-in forms.
pub struct ServiceInputs {
    forms: Vec<(Platform, Forms)>,
    /// Cookie values copied from a browser, per platform and cookie name.
    cookies: Vec<(Platform, &'static str, Entity<InputState>)>,
    /// The cookie form is open (always on a server).
    cookies_open: bool,
    /// Result of the last cookie sign-in: Ok or the message to show.
    cookie_result: Option<(Platform, Result<(), String>)>,
    _subs: Vec<Subscription>,
}

/// The forms of one service: those its ways to sign in need.
#[derive(Default)]
struct Forms {
    app: Option<AppForm>,
    password: Option<PasswordForm>,
    mail: Option<MailForm>,
}

/// The keys of the user's registered app.
struct AppForm {
    /// Kept in the settings: saved on Enter or when focus leaves.
    client_id: Entity<InputState>,
    /// Typed at each sign-in, never kept.
    secret: Option<Entity<InputState>>,
    /// On a server: the address the browser ended up at, and the link that leads there.
    callback: Option<Entity<InputState>>,
    link: Option<String>,
    busy: bool,
    error: Option<String>,
}

struct PasswordForm {
    name: Entity<InputState>,
    password: Entity<InputState>,
    busy: bool,
    error: Option<String>,
}

/// A one-time sign-in link from an email.
struct MailForm {
    input: Entity<InputState>,
    error: Option<&'static str>,
}

fn masked(placeholder: String, window: &mut Window, cx: &mut Context<Shell>) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(true))
}

fn plain(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

fn app_form(
    pl: Platform,
    app: &OAuthLogin,
    client_id: String,
    subs: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> AppForm {
    let input =
        cx.new(|cx| InputState::new(window, cx).placeholder("Client ID").default_value(client_id));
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
    let secret = app.with_secret.then(|| masked("Secret Key".into(), window, cx));
    // the button to sign in follows what is typed
    for field in [Some(&input), secret.as_ref()].into_iter().flatten() {
        subs.push(cx.subscribe(field, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
    }
    AppForm {
        client_id: input,
        secret,
        callback: app.on_server.then(|| masked(format!("{}?…", app.redirect_uri), window, cx)),
        link: None,
        busy: false,
        error: None,
    }
}

fn password_form(
    pl: Platform,
    login: &AppPasswordLogin,
    subs: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> PasswordForm {
    let name = plain(login.name_placeholder, window, cx);
    let password = masked(login.password_placeholder.into(), window, cx);
    for input in [&name, &password] {
        subs.push(cx.subscribe_in(
            input,
            window,
            move |shell: &mut Shell, _, ev: &InputEvent, window, cx| {
                match ev {
                    InputEvent::PressEnter { .. } => {
                        password_sign_in(shell, pl, window, cx);
                        cx.notify();
                    }
                    InputEvent::Change
                        if shell
                            .service_inputs
                            .password(pl)
                            .is_some_and(|f| f.error.take().is_some()) =>
                    {
                        cx.notify()
                    }
                    _ => {}
                }
            },
        ));
    }
    PasswordForm { name, password, busy: false, error: None }
}

fn mail_form(
    pl: Platform,
    mail: &MailLink,
    subs: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> MailForm {
    let input = plain(mail.placeholder, window, cx);
    subs.push(cx.subscribe(&input, move |shell: &mut Shell, _, ev: &InputEvent, cx| match ev {
        InputEvent::PressEnter { .. } => {
            shell.pending_link_login = Some(pl);
            cx.notify();
        }
        InputEvent::Change => {
            if let Some(f) = shell.service_inputs.mail(pl) {
                f.error = None;
            }
            cx.notify();
        }
        _ => {}
    }));
    MailForm { input, error: None }
}

impl ServiceInputs {
    pub fn new(st: &Settings, window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let mut subs = Vec::new();
        let mut forms = Vec::new();
        let mut cookies = Vec::new();
        for pl in Platform::all() {
            let client_id = st.platform(pl).client_id.clone();
            let mail = pl.site_login().and_then(|s| s.mail_link.as_ref());
            forms.push((
                pl,
                Forms {
                    app: pl
                        .oauth_login()
                        .map(|a| app_form(pl, a, client_id, &mut subs, window, cx)),
                    password: pl
                        .app_password_login()
                        .map(|l| password_form(pl, l, &mut subs, window, cx)),
                    mail: mail.map(|m| mail_form(pl, m, &mut subs, window, cx)),
                },
            ));
            for name in pl.site_login().into_iter().flat_map(SiteLogin::required) {
                let input = masked(t!(service.cookie_value).into(), window, cx);
                subs.push(cx.subscribe(
                    &input,
                    move |shell: &mut Shell, _, ev: &InputEvent, cx| {
                        if matches!(ev, InputEvent::Change)
                            && shell
                                .service_inputs
                                .cookie_result
                                .as_ref()
                                .is_some_and(|r| r.0 == pl && r.1.is_err())
                        {
                            shell.service_inputs.cookie_result = None;
                            cx.notify();
                        }
                    },
                ));
                cookies.push((pl, name, input));
            }
        }
        Self { forms, cookies, cookies_open: false, cookie_result: None, _subs: subs }
    }

    pub fn sync(&mut self, _st: &Settings, _cx: &mut Context<Shell>) {}

    fn forms(&self, pl: Platform) -> Option<&Forms> {
        self.forms.iter().find(|f| f.0 == pl).map(|f| &f.1)
    }

    fn forms_mut(&mut self, pl: Platform) -> Option<&mut Forms> {
        self.forms.iter_mut().find(|f| f.0 == pl).map(|f| &mut f.1)
    }

    fn app(&mut self, pl: Platform) -> Option<&mut AppForm> {
        self.forms_mut(pl)?.app.as_mut()
    }

    fn password(&mut self, pl: Platform) -> Option<&mut PasswordForm> {
        self.forms_mut(pl)?.password.as_mut()
    }

    fn mail(&mut self, pl: Platform) -> Option<&mut MailForm> {
        self.forms_mut(pl)?.mail.as_mut()
    }

    /// The client id as typed, which may not be saved yet.
    fn client_id(&self, pl: Platform, cx: &App) -> Option<String> {
        let input = &self.forms(pl)?.app.as_ref()?.client_id;
        Some(input.read(cx).value().trim().to_string())
    }

    /// Everything the official API needs from the user's app is typed.
    fn app_filled(&self, pl: Platform, cx: &App) -> bool {
        let Some(form) = self.forms(pl).and_then(|f| f.app.as_ref()) else { return false };
        [Some(&form.client_id), form.secret.as_ref()]
            .into_iter()
            .flatten()
            .all(|field| !field.read(cx).value().trim().is_empty())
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
            s.service_inputs.cookie_result = Some((pl, Err(t!(service.paste_value, name = name))));
            return;
        }
        cookies.insert(name.to_string(), v);
    }
    for (_, input) in &inputs {
        input.update(cx, |i, cx| i.set_value("", window, cx));
    }
    s.service_inputs.cookie_result = None;
    with_way(s, pl, AuthMode::Cookie, cx, move |s, cx| {
        s.try_request(Request::SignInWithCookies { platform: pl, cookies }, cx, move |s, r, _| {
            s.service_inputs.cookie_result = Some((pl, r.map(|_| ())));
            if s.service_inputs.cookie_result.as_ref().is_some_and(|r| r.1.is_ok()) {
                s.service_inputs.cookies_open = false;
            }
        });
    });
}

/// Sends the pasted sign-in link to the daemon, which opens it in the login window.
pub fn login_with_link(s: &mut Shell, pl: Platform, window: &mut Window, cx: &mut Context<Shell>) {
    let Some(mail) = pl.site_login().and_then(|site| site.mail_link.as_ref()) else { return };
    let Some(input) = s.service_inputs.mail(pl).map(|f| f.input.clone()) else { return };
    let link = (mail.check)(&input.read(cx).value());
    if let Some(f) = s.service_inputs.mail(pl) {
        f.error = link.is_none().then(|| mail.needed.get());
    }
    if let Some(link) = link {
        input.update(cx, |i, cx| i.set_value("", window, cx));
        with_way(s, pl, AuthMode::Cookie, cx, move |s, cx| {
            s.send(
                Request::StartLogin {
                    platform: pl,
                    link: Some(link),
                    expected_mode: Some(AuthMode::Cookie),
                },
                cx,
            );
        });
    }
    cx.notify();
}

/// Runs `then` with `mode` as the chosen way to sign in and the typed client id saved:
/// the daemon goes by its settings.
fn with_way(
    s: &mut Shell,
    pl: Platform,
    mode: AuthMode,
    cx: &mut Context<Shell>,
    then: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static,
) {
    let mut st = s.settings.clone();
    st.platform_mut(pl).mode = mode;
    if mode == AuthMode::OAuth
        && let Some(client_id) = s.service_inputs.client_id(pl, cx)
    {
        st.platform_mut(pl).client_id = client_id;
    }
    // the forms stay where they are if it fails and the way that works comes back
    s.way_shown = Some((pl, mode));
    if st == s.settings {
        return then(s, cx);
    }
    s.settings = st.clone();
    s.try_request(Request::SetSettings { settings: st }, cx, move |s, r, cx| match r {
        Ok(_) => then(s, cx),
        Err(message) => s.push_log(LogLevel::Error, message),
    });
}

/// The way to sign in that the page shows: the chosen one, or another one looked at.
fn shown_way(s: &Shell, pl: Platform) -> Option<&'static SignIn> {
    let looked_at = s.way_shown.filter(|w| w.0 == pl).map(|w| w.1);
    let other = pl.service().sign_in.iter().find(|w| Some(w.mode()) == looked_at);
    other.or_else(|| s.settings.sign_in(pl))
}

/// The same: forms and pages are only for services the program has.
fn way_of(s: &Shell, pl: Platform) -> &'static SignIn {
    shown_way(s, pl).expect("a service the program has")
}

/// The page shows a way that is not signed in to, while the chosen one still works.
fn looks_elsewhere(s: &Shell, pl: Platform) -> bool {
    shown_way(s, pl).map(SignIn::mode) != s.settings.sign_in(pl).map(SignIn::mode)
}

/// A press on one of the ways. The chosen one stays until a sign-in, if it works.
fn show_way(s: &mut Shell, pl: Platform, mode: AuthMode, cx: &mut Context<Shell>) {
    let works = s.account(pl).is_some_and(|a| a.connected && !a.signed_in.contains(&mode));
    if works && s.settings.platform(pl).mode != mode {
        s.way_shown = Some((pl, mode));
        return;
    }
    s.way_shown = None;
    if s.settings.platform(pl).mode != mode {
        s.settings.platform_mut(pl).mode = mode;
        s.save_settings(s.settings.clone(), cx);
    }
}

/// Opens the service's sign-in window on this computer.
fn sign_in(s: &mut Shell, pl: Platform, window: &mut Window, cx: &mut Context<Shell>) {
    if matches!(shown_way(s, pl), Some(SignIn::OAuth(o)) if o.with_secret) {
        let client_id = s.service_inputs.client_id(pl, cx).unwrap_or_default();
        let Some(input) = s.service_inputs.app(pl).and_then(|f| f.secret.clone()) else { return };
        let client_secret = input.read(cx).value().trim().to_string();
        if !client_id.is_empty() && !client_secret.is_empty() {
            input.update(cx, |i, cx| i.set_value("", window, cx));
        }
        with_way(s, pl, AuthMode::OAuth, cx, move |s, cx| {
            s.send(Request::StartOAuthLogin { platform: pl, client_id, client_secret }, cx)
        });
    } else {
        let Some(mode) = shown_way(s, pl).map(SignIn::mode) else { return };
        with_way(s, pl, mode, cx, move |s, cx| {
            s.send(Request::StartLogin { platform: pl, link: None, expected_mode: Some(mode) }, cx)
        });
    }
}

/// The browsers to open a sign-in in, while their list is open.
#[derive(Default)]
pub(crate) struct BrowserMenu {
    open: Option<(Platform, Entity<PopupMenu>, Subscription)>,
    /// The mouse is over the button that opens the list.
    over_arrow: bool,
    /// The press that closed the list was on that button: its click opens nothing.
    pressed_shut: bool,
}

/// Signs in through the official API in a browser the user picked, or gives them the
/// link. Only the link goes to the clipboard; the app's secret stays in the program.
fn open_in(
    s: &mut Shell,
    pl: Platform,
    open: OpenIn,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    if !s.caps.local || pl.oauth_login().is_none() {
        return;
    }
    let secret = s.service_inputs.app(pl).and_then(|f| f.secret.clone()).map(|field| {
        let text = field.read(cx).value().trim().to_owned();
        if !text.is_empty() {
            field.update(cx, |f, cx| f.set_value("", window, cx));
        }
        text
    });
    with_way(s, pl, AuthMode::OAuth, cx, move |s, cx| {
        let req = Request::BrowserOAuth { platform: pl, client_secret: secret, open };
        s.try_request(req, cx, move |s, result, cx| match result {
            Ok(Response::BrowserOAuth { url }) => {
                let copied = s.backend.copy_text(&url, cx);
                if copied.is_err() {
                    s.send(Request::CancelBrowserOAuth { platform: pl }, cx);
                }
                s.notify_copied(copied, t!(service.browser_copied), cx);
            }
            Ok(_) => {}
            Err(message) => s.push_log(LogLevel::Error, message),
        });
    });
}

/// Asks for the browsers of this computer and lists them.
fn list_browsers(s: &mut Shell, pl: Platform, window: &mut Window, cx: &mut Context<Shell>) {
    if std::mem::take(&mut s.browser_menu.pressed_shut) {
        return;
    }
    let task = s.backend.call(Request::Browsers, cx);
    cx.spawn_in(window, async move |this, cx| {
        let found = match task.await {
            Ok(Response::Browsers(found)) => found,
            // the link needs no browser
            _ => Vec::new(),
        };
        let _ = this.update_in(cx, |s, window, cx| {
            // the user may have left the page meanwhile
            if has_api_button(s, pl) {
                show_browsers(s, pl, found, window, cx);
            }
        });
    })
    .detach();
}

/// Whether the button with the list is on the screen for this service.
fn has_api_button(s: &Shell, pl: Platform) -> bool {
    if s.first_run() {
        return s.onboarding.shows(pl) && s.onboarding.way == Some(Way::Api);
    }
    s.page == Page::Service(pl) && matches!(shown_way(s, pl), Some(SignIn::OAuth(_)))
}

fn show_browsers(
    s: &mut Shell,
    pl: Platform,
    found: Vec<Browser>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    let before = window.focused(cx);
    let shell = cx.entity().downgrade();
    let pick = move |open: OpenIn| {
        let shell = shell.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let _ = shell.update(cx, |s, cx| open_in(s, pl, open.clone(), window, cx));
        }
    };
    let menu = PopupMenu::build(window, cx, |menu, _, _| {
        let mut menu = menu.min_w(px(288.)).max_w(px(288.)).label(t!(service.browser_where));
        for browser in found {
            let name = SharedString::from(browser.name);
            let label = name.clone();
            let row = PopupMenuItem::element(move |_, cx| {
                let p = Shell::palette(cx);
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .when(browser.default, |d| {
                        d.child(
                            ui::sub(&p, t!(service.browser_default)).flex_none().text_size(px(12.)),
                        )
                    })
            });
            let open = pick(OpenIn::Browser(browser.id));
            menu = menu.item(row.accessibility_label(label).on_click(open));
        }
        let copy = PopupMenuItem::element(|_, cx| {
            let p = Shell::palette(cx);
            div()
                .flex_1()
                .min_w_0()
                .py(px(6.))
                .flex()
                .gap(px(10.))
                .text_size(px(13.))
                .child(ui::icon(IconName::Copy, 15., p.muted).mt(px(2.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(t!(service.browser_copy))
                        .child(ui::sub(&p, t!(service.browser_copy_note)).text_size(px(12.))),
                )
        });
        menu.separator()
            .item(copy.accessibility_label(t!(service.browser_copy)).on_click(pick(OpenIn::Link)))
    });
    let closed = cx.subscribe_in(&menu, window, move |s, _, _: &DismissEvent, window, cx| {
        s.browser_menu.open = None;
        s.browser_menu.pressed_shut =
            s.browser_menu.over_arrow && !window.last_input_was_keyboard();
        if let Some(before) = &before {
            before.focus(window, cx);
        }
        cx.notify();
    });
    menu.focus_handle(cx).focus(window, cx);
    s.browser_menu.open = Some((pl, menu, closed));
    cx.notify();
}

/// The sign-in that waits for a browser, if it is this service's.
pub(super) fn waiting(s: &Shell, pl: Platform) -> Option<&BrowserLogin> {
    s.status.as_ref()?.browser_login.as_ref().filter(|b| b.platform == pl)
}

/// The button of the official API in the program's window: it opens the default browser,
/// the arrow lists the others. While a browser is open, it stops waiting for it. Until
/// the keys of the app are typed, neither can be pressed.
fn api_button(
    s: &Shell,
    pl: Platform,
    id: &'static str,
    label: &'static str,
    p: &Palette,
    login: Handler,
    cx: &mut Context<Shell>,
) -> AnyElement {
    // the first steps have their button at the left edge
    let left = id == "way-api";
    if waiting(s, pl).is_some() {
        let stop =
            Shell::on(cx, move |s, _, cx| s.send(Request::CancelBrowserOAuth { platform: pl }, cx));
        return ui::button(id, p, Kind::Cancel, None, t!(service.browser_cancel), stop)
            .into_any_element();
    }
    if !s.service_inputs.app_filled(pl, cx) {
        return div()
            .flex_none()
            .flex()
            .child(ui::button_off(id, p, Kind::Primary, label).rounded_r(px(0.)))
            .child(ui::arrow_button_off("browser-list", p))
            .into_any_element();
    }
    let list = Shell::on(cx, move |s, window, cx| list_browsers(s, pl, window, cx));
    let over = cx.listener(|s: &mut Shell, over: &bool, _, _| {
        s.browser_menu.over_arrow = *over;
        s.browser_menu.pressed_shut &= *over;
    });
    let menu = s.browser_menu.open.as_ref().filter(|m| m.0 == pl).map(|m| m.1.clone());
    div()
        .relative()
        .flex_none()
        .flex()
        .child(ui::button(id, p, Kind::Primary, None, label, login).rounded_r(px(0.)))
        .child(
            ui::arrow_button("browser-list", p, list)
                .aria_label(t!(service.browser_pick))
                .on_hover(over),
        )
        .children(menu.map(|menu| {
            // over the button there: it is near the bottom of the window
            let (corner, spot) = if left {
                (Anchor::BottomLeft, div().top(px(-6.)).left_0())
            } else {
                (Anchor::TopRight, div().top(px(40.)).right_0())
            };
            spot.absolute().child(deferred(
                anchored().anchor(corner).snap_to_window_with_margin(px(8.)).child(menu),
            ))
        }))
        .into_any_element()
}

/// What to do in the browser, while the program waits for it.
fn waiting_note(s: &Shell, pl: Platform, p: &Palette) -> Option<Div> {
    let login = waiting(s, pl)?;
    let (title, note): (SharedString, SharedString) = if login.link {
        (t!(service.browser_copied).into(), t!(service.browser_copied_note).into())
    } else {
        let title = match &login.browser {
            Some(name) => t!(service.browser_open_in, browser = name).into(),
            None => t!(service.browser_open).into(),
        };
        (title, t!(service.browser_open_note, service = pl.title()).into())
    };
    Some(
        div()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(8.))
            .bg(p.seg)
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(title))
            .child(ui::sub(p, note).text_size(px(12.))),
    )
}

/// A way to sign in as the first-run steps list it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Way {
    /// The site in the program's own window.
    Window,
    /// A one-time link from the service's email.
    Link,
    /// Cookies copied from a browser.
    Cookies,
    /// The official API with the user's own app.
    Api,
    AppPassword,
}

/// The ways that work from here: a browser cannot open the program's windows.
pub(super) fn ways(pl: Platform, local: bool, server: bool) -> Vec<Way> {
    let mut out = Vec::new();
    for way in pl.service().sign_in {
        match way {
            SignIn::Site(site) => {
                if local {
                    out.push(Way::Window);
                    out.extend(site.mail_link.as_ref().map(|_| Way::Link));
                }
                out.push(Way::Cookies);
            }
            SignIn::OAuth(app) if local || server && app.on_server => out.push(Way::Api),
            SignIn::OAuth(_) => {}
            SignIn::AppPassword(_) => out.push(Way::AppPassword),
        }
    }
    out
}

/// All the ways to sign in to `pl` for the first-run steps. The window opens at once,
/// the forms of the others unfold in place; the only one is open from the start.
pub(super) fn first_run_ways(s: &Shell, pl: Platform, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let ways = ways(pl, s.caps.local, s.caps.server);
    let small = |text: SharedString| {
        div().text_size(px(12.)).line_height(px(18.)).text_color(p.muted).child(text)
    };
    let block = div().flex().flex_col();
    let elsewhere = !s.caps.local && !s.caps.server;
    if let [only] = ways[..] {
        return block.child(
            ui::row_divider(p)
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(way_form(s, pl, only, p, cx))
                .when(elsewhere && only == Way::Cookies, |d| {
                    d.child(small(t!(onboarding.other_ways).into()))
                }),
        );
    }
    if ways.is_empty() {
        return block.child(
            ui::row_divider(p)
                .p(px(16.))
                .child(small(t!(service.oauth_in_window, title = pl.title()).into())),
        );
    }
    let title = pl.title();
    block.children(ways.into_iter().map(|way| {
        let (name, note): (&'static str, String) = match way {
            Way::Window => {
                (t!(onboarding.way_window), t!(onboarding.way_window_note, service = title))
            }
            Way::Link => (t!(onboarding.way_link), t!(onboarding.way_link_note, service = title)),
            Way::Cookies => {
                (t!(onboarding.way_cookies), t!(onboarding.way_cookies_note, service = title))
            }
            Way::Api => (t!(service.way_api), t!(onboarding.way_api_note, service = title)),
            Way::AppPassword => (t!(service.way_app_password), String::new()),
        };
        let open = s.onboarding.way == Some(way);
        let head = div()
            .id(SharedString::from(format!("way-{way:?}")))
            .px(px(16.))
            .py(px(11.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(name))
                    .child(small(note.into())),
            );
        let head = if way == Way::Window {
            head.child(ui::button(
                "way-window",
                p,
                Kind::Primary,
                None,
                t!(common.sign_in),
                Shell::on(cx, move |s, _, cx| {
                    with_way(s, pl, AuthMode::Cookie, cx, move |s, cx| {
                        s.send(
                            Request::StartLogin {
                                platform: pl,
                                link: None,
                                expected_mode: Some(AuthMode::Cookie),
                            },
                            cx,
                        )
                    });
                }),
            ))
        } else {
            let hover = p.bg;
            head.tab_to(p, p.surf)
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .child(ui::icon(
                    if open { IconName::ChevronUp } else { IconName::ChevronDown },
                    18.,
                    p.muted,
                ))
                .on_click(Shell::on(cx, move |s, _, _| {
                    s.onboarding.way = if s.onboarding.way == Some(way) { None } else { Some(way) };
                }))
        };
        ui::row_divider(p).child(head).when(open, |d| {
            d.child(div().px(px(16.)).pb(px(16.)).pt(px(6.)).child(way_form(s, pl, way, p, cx)))
        })
    }))
}

fn way_form(s: &Shell, pl: Platform, way: Way, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let block = div().flex().flex_col().min_w_0().gap(px(12.));
    let across = !s.compact;
    match way {
        Way::Window => block,
        Way::Link => mail_link_fields(s, pl, t!(onboarding.link_once), p, Kind::Primary, cx),
        Way::Cookies => match pl.site_login() {
            Some(site) => cookie_fields(s, pl, site, across, p, cx),
            None => block,
        },
        Way::AppPassword => app_password_form(s, pl, p, true, cx),
        Way::Api => {
            let Some(app) = pl.oauth_login() else {
                return block;
            };
            // the list above already says that an app is needed; a service with only
            // this way has no such list
            let note =
                app.with_secret.then(|| {
                    div().text_size(px(12.)).line_height(relative(1.5)).text_color(p.muted).child(
                        connection_note(pl, way_of(s, pl), false, s.caps.local, s.caps.server),
                    )
                });
            let block = block.children(note);
            if app.on_server && s.caps.server {
                return block.child(server_oauth_form(s, pl, app, p, cx));
            }
            let login = Shell::on(cx, move |s, window, cx| {
                // the only way there is, with the secret typed above
                if app.with_secret {
                    return sign_in(s, pl, window, cx);
                }
                with_way(s, pl, AuthMode::OAuth, cx, move |s, cx| {
                    s.send(
                        Request::StartLogin {
                            platform: pl,
                            link: None,
                            expected_mode: Some(AuthMode::OAuth),
                        },
                        cx,
                    )
                });
            });
            block
                .children(oauth_app_fields(s, pl, app, across, p, cx))
                .children(waiting_note(s, pl, p))
                .child(div().flex().child(if s.caps.local {
                    api_button(s, pl, "way-api", t!(common.sign_in), p, login, cx)
                } else if !s.service_inputs.app_filled(pl, cx) {
                    ui::button_off("way-api", p, Kind::Primary, t!(common.sign_in))
                        .into_any_element()
                } else {
                    ui::button("way-api", p, Kind::Primary, None, t!(common.sign_in), login)
                        .into_any_element()
                }))
        }
    }
}

fn section(p: &Palette, title: &str) -> Div {
    ui::card(p)
        .px(px(18.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(ui::h2(title.to_string()))
}

fn switch_row(
    id: SharedString,
    checked: bool,
    title: String,
    note: String,
    p: &Palette,
    on: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Div {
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

pub fn render(
    s: &mut Shell,
    pl: Platform,
    p: &Palette,
    _window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement + use<> {
    // the buttons and the forms are for the way shown; the line under the name tells
    // how the service is connected
    let conn = if looks_elsewhere(s, pl) { Conn::Disconnected } else { connection(s, pl) };
    let connected = matches!(conn, Conn::Connected(_));
    let ps = s.settings.platform(pl).clone();
    let service = pl.service();
    let ways = pl.service().sign_in;
    let way = way_of(s, pl);
    let login = move |cx: &mut Context<Shell>| {
        Shell::on(cx, move |s, window, cx| sign_in(s, pl, window, cx))
    };
    // the sign-in window opens on the computer that runs the program: only from its own window
    let window_login = s.caps.local;
    // an app password is typed into the form below, here and in a browser alike
    let login_button = window_login && !matches!(way, SignIn::AppPassword(_));

    // other browsers can be picked only on this computer
    let api = s.caps.local && matches!(way, SignIn::OAuth(_));

    let actions: Vec<AnyElement> = match conn {
        Conn::Disconnected if !login_button => vec![],
        Conn::Disconnected if api => {
            vec![api_button(s, pl, "login", t!(common.sign_in), p, login(cx), cx)]
        }
        Conn::Disconnected => vec![
            ui::button("login", p, Kind::Primary, None, t!(common.sign_in), login(cx))
                .into_any_element(),
        ],
        _ => vec![
            ui::button(
                "sync-one",
                p,
                Kind::Normal,
                Some(IconName::RefreshCw),
                t!(service.sync),
                Shell::on(cx, move |s, _, cx| s.send(Request::SyncPlatform { platform: pl }, cx)),
            )
            .into_any_element(),
            ui::button(
                "logout",
                p,
                Kind::Danger,
                None,
                t!(common.sign_out),
                Shell::on(cx, move |s, _, cx| s.send(Request::Logout { platform: pl }, cx)),
            )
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
        .child(
            div().flex_1().min_w(px(160.)).child(ui::h1(pl.title())).child(status_line(s, pl, p)),
        )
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
                SignIn::AppPassword(_) => t!(service.expired_app_password, service = pl.title()),
                _ if window_login => {
                    t!(service.expired_window, service = pl.title(), feeds = service.feeds_of.get())
                }
                _ if pl.site_login().is_some() => {
                    t!(
                        service.expired_cookies,
                        service = pl.title(),
                        feeds = service.feeds_of.get()
                    )
                }
                _ if s.caps.server => t!(service.expired_server, service = pl.title()),
                _ => t!(service.expired_elsewhere, service = pl.title()),
            }))
            .when(login_button, |d| {
                let label = t!(service.sign_in_again);
                d.child(if api {
                    api_button(s, pl, "relogin", label, p, login(cx), cx)
                } else {
                    ui::button("relogin", p, Kind::Primary, None, label, login(cx))
                        .into_any_element()
                })
            })
    });

    let set_mode = move |mode: AuthMode, cx: &mut Context<Shell>| {
        Shell::on(cx, move |s, _, cx| show_way(s, pl, mode, cx))
    };
    let mut conn_card = section(p, t!(service.connection))
        .gap(px(12.))
        .when(ways.len() > 1, |d| {
            d.child(
                div().w_full().max_w(px(320.)).child(ui::segmented(
                    p,
                    &format!("mode-{}", pl.as_str()),
                    ways.iter()
                        .map(|w| {
                            let label = match w {
                                SignIn::Site(_) => t!(service.way_site),
                                SignIn::OAuth(_) => t!(service.way_api),
                                SignIn::AppPassword(_) => t!(service.way_app_password),
                            };
                            (label.into(), way.mode() == w.mode(), set_mode(w.mode(), cx))
                        })
                        .collect(),
                )),
            )
        })
        .child(
            div()
                .text_size(px(12.))
                .text_color(p.muted)
                .line_height(relative(1.5))
                .child(connection_note(pl, way, connected, window_login, s.caps.server)),
        );
    match way {
        SignIn::AppPassword(_) if !connected => {
            conn_card = conn_card.child(app_password_form(s, pl, p, false, cx))
        }
        SignIn::AppPassword(_) => {}
        SignIn::Site(site) => {
            conn_card = conn_card.child(cookie_form(s, pl, site, p, cx));
            if let Some(mail) = &site.mail_link
                && window_login
            {
                conn_card = conn_card.child(mail_link_form(s, pl, mail, p, cx));
            }
        }
        SignIn::OAuth(app) => {
            conn_card = conn_card.children(waiting_note(s, pl, p).filter(|_| s.caps.local));
            if app.on_server && s.caps.server && !connected {
                conn_card = conn_card.child(server_oauth_form(s, pl, app, p, cx));
            }
            // an id is kept in the settings; a secret is typed for each sign-in
            if !app.with_secret || window_login && !connected {
                conn_card = conn_card.children(oauth_app_fields(s, pl, app, false, p, cx));
            }
        }
    }
    let by_source = s.stats.as_ref().map(|st| st.by_source.clone()).unwrap_or_default();
    let feeds = section(p, t!(service.feeds))
        .children(pl.sources().map(|src| {
            let files =
                by_source.iter().find(|r| r.key == src.as_str()).map(|r| r.files).unwrap_or(0);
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
        .when_some(service.skipped, |d, text| {
            d.child(
                div()
                    .text_size(px(12.))
                    .line_height(relative(1.5))
                    .text_color(p.muted)
                    .child(text.get()),
            )
        });

    let shell = cx.entity().downgrade();
    let params = section(p, t!(service.options)).child(switch_row(
        SharedString::from(format!("nsfw-{}", pl.as_str())),
        ps.download_nsfw,
        t!(service.nsfw).into(),
        service.nsfw.get().into(),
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

    let head = div().child(back(p, cx)).child(header);
    let body = div().children(banner).child(
        super::columns(s.compact)
            .gap(px(16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(conn_card)
                    .child(feeds),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(params)
                    .child(super::home::card(s, pl, p, cx))
                    .child(statistics(s, pl, p)),
            ),
    );
    super::screen(s.compact, s.framed, &s.main_scroll, head, body)
}

/// The link to the page all services are on.
pub(super) fn back(p: &Palette, cx: &mut Context<Shell>) -> Stateful<Div> {
    div()
        .id("back")
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(13.))
        .text_color(p.accent_text)
        .tab_to(p, p.bg)
        .cursor_pointer()
        .hover(|d| d.underline())
        .child(ui::icon(IconName::ArrowLeft, 14., p.accent_text))
        .child(t!(nav.accounts))
        .on_click(Shell::go(cx, Page::Accounts))
}

/// How much has been downloaded from the service.
pub(super) fn statistics(s: &Shell, pl: Platform, p: &Palette) -> Div {
    let summary =
        s.stats.as_ref().and_then(|st| st.by_platform.iter().find(|x| x.platform == pl).cloned());
    let stat = |label: &str, value: String| {
        div()
            .flex_1()
            .child(ui::lbl(p, label.to_string()))
            .child(div().mt(px(2.)).text_size(px(20.)).font_weight(FontWeight::BOLD).child(value))
    };
    section(p, t!(service.stats))
        .gap(px(10.))
        .child(
            div()
                .flex()
                .gap(px(12.))
                .child(stat(
                    t!(common.files_label),
                    fmt::num(summary.as_ref().map(|x| x.files).unwrap_or(0)),
                ))
                .child(stat(
                    t!(common.size),
                    fmt::bytes(summary.as_ref().map(|x| x.bytes).unwrap_or(0)),
                )),
        )
        .child(
            ui::row_divider(p)
                .pt(px(10.))
                .text_size(px(13.))
                .text_color(p.muted)
                .child(last_download_text(s, pl)),
        )
}

/// How the service is connected, or how to connect it from here.
fn connection_note(
    pl: Platform,
    way: &SignIn,
    connected: bool,
    window_login: bool,
    server: bool,
) -> SharedString {
    let title = pl.title();
    // with a choice of ways the text explains the chosen one, connected or not
    if connected && pl.service().sign_in.len() == 1 {
        return match way {
            SignIn::Site(_) => t!(service.connected_site, title = title),
            SignIn::OAuth(_) | SignIn::AppPassword(_) => t!(service.connected_api, title = title),
        }
        .into();
    }
    match way {
        SignIn::OAuth(app) if app.on_server && server => {
            t!(service.set_redirect, title = title, url = app.redirect_uri).into()
        }
        SignIn::Site(_) if !window_login => t!(service.no_window_here).into(),
        SignIn::OAuth(_) if !window_login && pl.site_login().is_none() => {
            t!(service.oauth_in_window, title = title).into()
        }
        SignIn::OAuth(_) if !window_login && server => t!(service.no_api_on_server).into(),
        SignIn::OAuth(_) if !window_login => t!(service.api_only_in_window).into(),
        _ => way.note().get().into(),
    }
}

/// The one-time sign-in link from an email.
fn mail_link_form(
    s: &Shell,
    pl: Platform,
    mail: &MailLink,
    p: &Palette,
    cx: &mut Context<Shell>,
) -> Div {
    ui::row_divider(p)
        .pt(px(12.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::lbl(p, t!(service.mail_link)))
        .child(mail_link_fields(s, pl, mail.note.get(), p, Kind::Normal, cx))
}

fn mail_link_fields(
    s: &Shell,
    pl: Platform,
    note: &'static str,
    p: &Palette,
    kind: Kind,
    cx: &mut Context<Shell>,
) -> Div {
    let Some(form) = s.service_inputs.forms(pl).and_then(|f| f.mail.as_ref()) else {
        return div();
    };
    let err = form.error;
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(Input::new(&form.input)))
                .child(ui::button(
                    "link-login",
                    p,
                    kind,
                    None,
                    t!(service.mail_link_button),
                    Shell::on(cx, move |s, window, cx| login_with_link(s, pl, window, cx)),
                )),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(if err.is_some() { p.danger } else { p.muted })
                .child(err.unwrap_or(note)),
        )
}

/// The keys of the user's registered app and the address to register it with.
/// `across`: with the id and the secret side by side.
fn oauth_app_fields(
    s: &Shell,
    pl: Platform,
    app: &'static OAuthLogin,
    across: bool,
    p: &Palette,
    cx: &mut Context<Shell>,
) -> Vec<Div> {
    let Some(form) = s.service_inputs.forms(pl).and_then(|f| f.app.as_ref()) else {
        return Vec::new();
    };
    let id = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::lbl(
            p,
            if app.with_secret { "OAuth Consumer Key" } else { t!(service.app_client_id) },
        ))
        .child(Input::new(&form.client_id));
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
        .child(ui::lbl(p, t!(service.redirect_label, service = pl.title())))
        .child(div().flex().gap(px(8.)).child(address).child(ui::button(
            "copy-redirect",
            p,
            Kind::Normal,
            Some(IconName::Copy),
            t!(common.copy),
            Shell::on(cx, move |s, _, cx| {
                s.copy_text(app.redirect_uri, t!(service.address_copied), cx)
            }),
        )));
    let Some(secret) = &form.secret else {
        return vec![id, redirect];
    };
    let secret = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::lbl(p, "Secret Key"))
        .child(Input::new(secret).mask_toggle());
    if across {
        vec![
            div().flex().gap(px(12.)).child(id.flex_1().min_w_0()).child(secret.flex_1().min_w_0()),
            redirect,
        ]
    } else {
        vec![id, secret, redirect]
    }
}

/// Checks the input here, so an account's main password never leaves this form.
fn password_sign_in(s: &mut Shell, pl: Platform, window: &mut Window, cx: &mut Context<Shell>) {
    let Some(login) = pl.app_password_login() else { return };
    let Some(form) = s.service_inputs.password(pl) else { return };
    if form.busy {
        return;
    }
    let identifier = form.name.read(cx).value().trim().to_string();
    let password = form.password.read(cx).value().trim().to_string();
    if identifier.is_empty() {
        form.error = Some(t!(service.enter_handle).into());
        return;
    }
    if !login.looks_right.passes(&password) {
        form.error = Some(if password.is_empty() {
            t!(service.enter_app_password).into()
        } else {
            login.wrong.get().into()
        });
        return;
    }
    form.password.update(cx, |i, cx| i.set_value("", window, cx));
    form.busy = true;
    form.error = None;
    s.try_request(
        Request::SignInWithAppPassword { platform: pl, identifier, password },
        cx,
        move |s, r, cx| {
            if let Some(form) = s.service_inputs.password(pl) {
                form.busy = false;
                form.error = r.err();
            }
            s.refresh_accounts(cx);
        },
    );
}

/// `short`: among other services, with the fields side by side.
fn app_password_form(
    s: &Shell,
    pl: Platform,
    p: &Palette,
    short: bool,
    cx: &mut Context<Shell>,
) -> Div {
    let block = div().flex().flex_col().min_w_0().gap(px(12.));
    let form = s.service_inputs.forms(pl).and_then(|f| f.password.as_ref());
    let (Some(login), Some(form)) = (pl.app_password_login(), form) else { return block };
    if form.busy {
        return block.child(ui::sub(p, t!(service.connecting, service = pl.title())));
    }
    let (note, color) = match &form.error {
        Some(e) => (e.clone(), p.danger),
        None => (
            if short { t!(onboarding.app_password_note) } else { login.steps.get() }.into(),
            p.muted,
        ),
    };
    let field = |label: &str, input: Input| {
        div().flex().flex_col().gap(px(6.)).child(ui::lbl(p, label.to_string())).child(input)
    };
    let name = field(t!(service.handle), Input::new(&form.name));
    let password = field(t!(service.way_app_password), Input::new(&form.password).mask_toggle());
    let block = if short && !s.compact {
        block.child(
            div()
                .flex()
                .gap(px(12.))
                .child(name.flex_1().min_w_0())
                .child(password.flex_1().min_w_0()),
        )
    } else {
        block.child(name).child(password)
    };
    let create_url = login.create_url;
    block
        .child(div().text_size(px(12.)).line_height(relative(1.5)).text_color(color).child(note))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(ui::button(
                    "app-password-login",
                    p,
                    Kind::Primary,
                    None,
                    t!(common.sign_in),
                    Shell::on(cx, move |s, window, cx| password_sign_in(s, pl, window, cx)),
                ))
                .child(ui::button(
                    "app-password-create",
                    p,
                    Kind::Normal,
                    None,
                    login.create_label.get(),
                    Shell::on(cx, move |s, _, _| s.backend.open_url(create_url)),
                )),
        )
}

/// On a server: asks for the link that leads to the service.
fn oauth_start(s: &mut Shell, pl: Platform, cx: &mut Context<Shell>) {
    let key = s.service_inputs.client_id(pl, cx).unwrap_or_default();
    let Some(form) = s.service_inputs.app(pl) else { return };
    if form.busy {
        return;
    }
    if key.is_empty() {
        form.error = Some(t!(error.enter_consumer_key).into());
        return;
    }
    form.busy = true;
    form.error = None;
    let task = s.backend.oauth_start(pl, key, cx);
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            if let Some(form) = s.service_inputs.app(pl) {
                form.busy = false;
                match result {
                    Ok(url) => form.link = Some(url),
                    Err(message) => form.error = Some(message),
                }
            }
            cx.notify();
        });
    })
    .detach();
}

/// On a server: sends the address the browser ended up at.
fn oauth_finish(s: &mut Shell, pl: Platform, window: &mut Window, cx: &mut Context<Shell>) {
    let Some(form) = s.service_inputs.app(pl) else { return };
    let Some(callback_input) = form.callback.clone() else { return };
    // only an app that has a secret asks for it
    let secret_input = form.secret.clone();
    if form.busy {
        return;
    }
    let callback = callback_input.read(cx).value().trim().to_string();
    let secret = secret_input.as_ref().map(|i| i.read(cx).value().trim().to_string());
    if callback.is_empty() || secret.as_ref().is_some_and(String::is_empty) {
        form.error = Some(
            if secret.is_some() {
                t!(service.enter_return_url)
            } else {
                t!(error.copy_whole_address)
            }
            .into(),
        );
        return;
    }
    form.busy = true;
    form.error = None;
    for input in [Some(callback_input), secret_input].into_iter().flatten() {
        input.update(cx, |i, cx| i.set_value("", window, cx));
    }
    let task = s.backend.oauth_finish(pl, callback, secret, cx);
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            if let Some(form) = s.service_inputs.app(pl) {
                form.busy = false;
                match result {
                    Ok(()) => {
                        form.link = None;
                        s.refresh_accounts(cx);
                    }
                    Err(message) => form.error = Some(message),
                }
            }
            cx.notify();
        });
    })
    .detach();
}

fn server_oauth_form(
    s: &Shell,
    pl: Platform,
    app: &'static OAuthLogin,
    p: &Palette,
    cx: &mut Context<Shell>,
) -> Div {
    let block = div().flex().flex_col().min_w_0().gap(px(8.));
    let Some(form) = s.service_inputs.forms(pl).and_then(|f| f.app.as_ref()) else {
        return block;
    };
    if form.busy {
        return block.child(ui::sub(p, t!(service.connecting, service = pl.title())));
    }
    let block = if let Some(url) = form.link.clone() {
        block
            .child(div().flex().child(ui::button(
                "oauth-open",
                p,
                Kind::Normal,
                Some(IconName::ExternalLink),
                t!(service.open_service, service = pl.title()),
                Shell::on(cx, move |s, _, _| s.backend.open_url(&url)),
            )))
            .child(ui::sub(p, t!(service.oauth_steps)))
            .child(ui::lbl(p, t!(service.return_url)))
            .children(form.callback.as_ref().map(Input::new))
            .when(app.with_secret, |d| {
                d.child(ui::lbl(p, "Secret Key")).children(form.secret.as_ref().map(Input::new))
            })
            .child(div().flex().child(ui::button(
                "oauth-finish",
                p,
                Kind::Primary,
                None,
                t!(service.connect_service, service = pl.title()),
                Shell::on(cx, move |s, window, cx| oauth_finish(s, pl, window, cx)),
            )))
            .child(ui::link(
                "oauth-reset",
                p,
                t!(service.start_again),
                Shell::on(cx, move |s, window, cx| {
                    let Some(form) = s.service_inputs.app(pl) else { return };
                    form.link = None;
                    form.error = None;
                    for input in [form.callback.clone(), form.secret.clone()].into_iter().flatten()
                    {
                        input.update(cx, |i, cx| i.set_value("", window, cx));
                    }
                }),
            ))
    } else {
        block.child(ui::lbl(p, "OAuth Consumer Key")).child(Input::new(&form.client_id)).child(
            div().flex().child(ui::button(
                "oauth-start",
                p,
                Kind::Primary,
                None,
                t!(service.get_link),
                Shell::on(cx, move |s, _, cx| oauth_start(s, pl, cx)),
            )),
        )
    };
    block.when_some(form.error.clone(), |d, msg| {
        d.child(div().text_size(px(13.)).text_color(p.danger).child(msg))
    })
}

/// Sign-in with cookies copied from a browser: the only way on a server, a
/// fallback behind a link in the window.
fn cookie_form(
    s: &Shell,
    pl: Platform,
    site: &SiteLogin,
    p: &Palette,
    cx: &mut Context<Shell>,
) -> Div {
    let open = !s.caps.local || s.service_inputs.cookies_open;
    let result = s.service_inputs.cookie_result.as_ref().filter(|r| r.0 == pl).map(|r| r.1.clone());
    let block = ui::row_divider(p).pt(px(12.)).flex().flex_col().gap(px(8.));
    if !open {
        return block
            .child(ui::link(
                SharedString::from(format!("cookies-open-{}", pl.as_str())),
                p,
                t!(service.paste_cookies),
                Shell::on(cx, |s, _, _| s.service_inputs.cookies_open = true),
            ))
            .when_some(result.filter(|r| r.is_ok()), |d, _| {
                d.child(div().text_size(px(12.)).text_color(p.ok).child(t!(service.signed_in)))
            });
    }
    block
        .child(ui::lbl(p, t!(service.cookie_title)))
        .child(cookie_fields(s, pl, site, false, p, cx))
}

/// `across`: with the cookies side by side.
fn cookie_fields(
    s: &Shell,
    pl: Platform,
    site: &SiteLogin,
    across: bool,
    p: &Palette,
    cx: &mut Context<Shell>,
) -> Div {
    let result = s.service_inputs.cookie_result.as_ref().filter(|r| r.0 == pl).map(|r| r.1.clone());
    let required = site.required().collect::<Vec<_>>();
    let names = match required.as_slice() {
        [first @ .., last] if !first.is_empty() => {
            t!(service.and, list = first.join(", "), last = last)
        }
        one => one.concat(),
    };
    let inputs = s.service_inputs.cookies.iter().filter(|c| c.0 == pl).map(|(_, name, input)| {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .when(across, |d| d.flex_1().min_w_0())
            .child(ui::lbl(p, name.to_string()))
            .child(Input::new(input).mask_toggle())
    });
    let (note, color) = match &result {
        Some(Err(e)) => (e.clone(), p.danger),
        Some(Ok(())) => (t!(service.signed_in).to_string(), p.ok),
        None => (t!(service.cookie_steps, site = pl.service().site, names = names), p.muted),
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .map(|d| if across { d.gap(px(12.)) } else { d.flex_col().gap(px(8.)) })
                .children(inputs),
        )
        .child(div().text_size(px(12.)).line_height(relative(1.5)).text_color(color).child(note))
        .child(div().flex().gap(px(8.)).child(ui::button(
            SharedString::from(format!("cookies-save-{}", pl.as_str())),
            p,
            Kind::Primary,
            None,
            t!(service.cookie_button),
            Shell::on(cx, move |s, window, cx| sign_in_with_cookies(s, pl, window, cx)),
        )))
}

#[cfg(test)]
#[path = "service_tests.rs"]
pub(crate) mod form_tests;

#[cfg(test)]
mod tests {
    use super::{Way, connection_note, ways};
    use likes_core::config::Settings;
    use likes_core::model::{AuthMode, Platform};

    #[test]
    fn first_steps_offer_every_way_that_works_from_here() {
        use Way::*;
        let cases = [
            // the program's window
            (Platform::REDDIT, true, false, vec![Window, Link, Cookies, Api]),
            (Platform::X, true, false, vec![Window, Cookies, Api]),
            (Platform::PIXIV, true, false, vec![Window, Cookies]),
            (Platform::BLUESKY, true, false, vec![AppPassword]),
            (Platform::TUMBLR, true, false, vec![Api]),
            // a browser: the desktop program, then a server
            (Platform::REDDIT, false, false, vec![Cookies]),
            (Platform::X, false, false, vec![Cookies]),
            (Platform::TUMBLR, false, false, vec![]),
            (Platform::X, false, true, vec![Cookies]),
            (Platform::TUMBLR, false, true, vec![Api]),
            (Platform::BLUESKY, false, true, vec![AppPassword]),
        ];
        for (pl, local, server, want) in cases {
            assert_eq!(ways(pl, local, server), want, "{} {local} {server}", pl.title());
        }
    }

    #[test]
    fn notes_fit_the_place_and_the_way() {
        let note = |p: Platform, mode: AuthMode, connected: bool, window: bool, server: bool| {
            let mut st = Settings::default();
            st.platform_mut(p).mode = mode;
            connection_note(p, st.sign_in(p).unwrap(), connected, window, server).to_string()
        };
        use AuthMode::{Cookie, OAuth};
        let cases = [
            // the program's window
            (note(Platform::REDDIT, Cookie, false, true, false), "Вход в окне Reddit"),
            (note(Platform::REDDIT, Cookie, true, true, false), "Вход в окне Reddit"),
            (note(Platform::X, OAuth, false, true, false), "Нужен ваш аккаунт разработчика X"),
            (note(Platform::TUMBLR, OAuth, false, true, false), "Зарегистрируйте приложение"),
            (
                note(Platform::TUMBLR, OAuth, true, true, false),
                "Tumblr подключён через официальный API",
            ),
            (
                note(Platform::BLUESKY, OAuth, true, true, false),
                "Bluesky подключён через официальный API",
            ),
            (note(Platform::PIXIV, Cookie, true, true, false), "Pixiv подключён через сайт"),
            // a browser: the desktop program, then a server
            (note(Platform::X, Cookie, false, false, false), "Отсюда окно для входа не открыть"),
            (note(Platform::PIXIV, Cookie, false, false, true), "Отсюда окно для входа не открыть"),
            (
                note(Platform::REDDIT, OAuth, false, false, false),
                "Вход через официальный API открывается только в окне",
            ),
            (
                note(Platform::REDDIT, OAuth, false, false, true),
                "На сервере вход через официальный API недоступен",
            ),
            (
                note(Platform::TUMBLR, OAuth, false, false, false),
                "Подключите Tumblr через OAuth в окне",
            ),
            (
                note(Platform::TUMBLR, OAuth, false, false, true),
                "В настройках приложения Tumblr укажите адрес возврата OAuth 2 http://localhost:65010/callback.",
            ),
            (
                note(Platform::BLUESKY, OAuth, false, false, true),
                "Вход по имени пользователя и паролю приложения",
            ),
        ];
        for (got, want) in cases {
            assert!(got.starts_with(want), "{got:?} / {want:?}");
        }
    }
}
