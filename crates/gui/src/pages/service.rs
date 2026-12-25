use gpui_kit::component::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::Settings;
use likes_core::links::{NOT_APP_PASSWORD, is_bluesky_app_password};
use likes_core::model::{AuthMode, Platform};
use likes_core::protocol::{LogLevel, Request};
use likes_core::service::{OAuthLogin, SignIn, SiteLogin};
use likes_core::t;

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
    // Google Photos uses the same session authentication for both sign-in methods.
    // This is a presentation choice, never a setting or sign-out action.
    google_cookie_tab: bool,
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
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder("Client ID").default_value(value)
            });
            subs.push(cx.subscribe(
                &input,
                move |shell: &mut Shell, input, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let v = input.read(cx).value().trim().to_string();
                        if v != shell.settings.platform(pl).client_id {
                            let mut st = shell.settings.clone();
                            st.platform_mut(pl).client_id = v;
                            shell.save_settings(st, cx);
                        }
                    }
                },
            ));
            client_id.push((pl, input));
        }
        let magic_link = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://www.reddit.com/magic_link/…")
        });
        subs.push(cx.subscribe(
            &magic_link,
            |shell: &mut Shell, _, ev: &InputEvent, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    shell.pending_link_login = true;
                    cx.notify();
                }
                InputEvent::Change => {
                    shell.service_inputs.link_error = None;
                    cx.notify();
                }
                _ => {}
            },
        ));
        let mut cookies = Vec::new();
        for &pl in Platform::ALL.iter() {
            let names: Vec<&'static str> = if pl == Platform::GooglePhotos {
                vec!["Cookie", "Media Cookie"]
            } else {
                pl.site_login()
                    .into_iter()
                    .flat_map(|s| s.cookies.iter().chain(s.optional_cookies))
                    .copied()
                    .collect()
            };
            for name in names {
                let input = cx.new(|cx| {
                    InputState::new(window, cx).placeholder(t!(service.cookie_value)).masked(true)
                });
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
        let tumblr_secret =
            cx.new(|cx| InputState::new(window, cx).placeholder("Secret Key").masked(true));
        let tumblr_callback = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("http://localhost:65010/callback?…")
                .masked(true)
        });
        let bluesky_name = cx.new(|cx| InputState::new(window, cx).placeholder("name.bsky.social"));
        let bluesky_password = cx
            .new(|cx| InputState::new(window, cx).placeholder("xxxx-xxxx-xxxx-xxxx").masked(true));
        for input in [&bluesky_name, &bluesky_password] {
            subs.push(cx.subscribe_in(
                input,
                window,
                |shell: &mut Shell, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::PressEnter { .. } => {
                        bluesky_sign_in(shell, window, cx);
                        cx.notify();
                    }
                    InputEvent::Change if shell.service_inputs.bluesky_error.take().is_some() => {
                        cx.notify()
                    }
                    _ => {}
                },
            ));
        }
        Self {
            bluesky_name,
            bluesky_password,
            bluesky_busy: false,
            bluesky_error: None,
            tumblr_callback,
            tumblr_link: None,
            tumblr_busy: false,
            tumblr_error: None,
            tumblr_secret,
            client_id,
            magic_link,
            link_error: None,
            cookies,
            cookies_open: false,
            google_cookie_tab: false,
            cookie_result: None,
            _subs: subs,
        }
    }

    pub fn sync(&mut self, _st: &Settings, _cx: &mut Context<Shell>) {}

    fn input(&self, pl: Platform) -> Entity<InputState> {
        self.client_id
            .iter()
            .find(|(p, _)| *p == pl)
            .map(|(_, i)| i.clone())
            .expect("input for every platform")
    }
}

/// Signs in with the cookies pasted for `pl`; the daemon checks them with the service first.
fn sign_in_with_cookies(s: &mut Shell, pl: Platform, window: &mut Window, cx: &mut Context<Shell>) {
    let inputs: Vec<(&'static str, Entity<InputState>)> =
        s.service_inputs.cookies.iter().filter(|c| c.0 == pl).map(|c| (c.1, c.2.clone())).collect();
    let mut cookies = std::collections::BTreeMap::new();
    for (name, input) in &inputs {
        let v = input.read(cx).value().trim().to_string();
        if pl == Platform::GooglePhotos {
            let media = *name == "Media Cookie";
            if media && v.is_empty() {
                continue;
            }
            let Some(parsed) = likes_core::links::google_photos_cookies(&v) else {
                s.service_inputs.cookie_result =
                    Some((pl, Err(t!(service.google_photos_cookie_invalid).into())));
                return;
            };
            if media {
                let prefix = likes_core::links::GOOGLE_PHOTOS_MEDIA_COOKIE_PREFIX;
                cookies.extend(parsed.into_iter().map(|(k, v)| (format!("{prefix}{k}"), v)));
            } else {
                cookies.extend(parsed);
            }
            continue;
        }
        if v.is_empty() && pl.site_login().is_some_and(|site| site.optional_cookies.contains(name))
        {
            continue;
        }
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

/// Sends the pasted Reddit sign-in link to the daemon, which opens it in the login window.
pub fn login_with_link(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let input = s.service_inputs.magic_link.clone();
    let raw = input.read(cx).value().to_string();
    match likes_core::links::reddit_magic_link(&raw) {
        Some(link) => {
            s.service_inputs.link_error = None;
            input.update(cx, |i, cx| i.set_value("", window, cx));
            with_way(s, Platform::Reddit, AuthMode::Cookie, cx, move |s, cx| {
                s.send(Request::StartLogin { platform: Platform::Reddit, link: Some(link) }, cx);
            });
        }
        None => s.service_inputs.link_error = Some(t!(service.mail_link_needed)),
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
    if mode == AuthMode::OAuth {
        st.platform_mut(pl).client_id =
            s.service_inputs.input(pl).read(cx).value().trim().to_string();
    }
    if st == s.settings {
        return then(s, cx);
    }
    s.settings = st.clone();
    s.try_request(Request::SetSettings { settings: st }, cx, move |s, r, cx| match r {
        Ok(_) => then(s, cx),
        Err(message) => s.push_log(LogLevel::Error, message),
    });
}

/// Opens the service's sign-in window on this computer.
fn sign_in(s: &mut Shell, pl: Platform, window: &mut Window, cx: &mut Context<Shell>) {
    if matches!(s.settings.sign_in(pl), SignIn::OAuth(o) if o.with_secret) {
        let client_id = s.service_inputs.input(pl).read(cx).value().trim().to_string();
        let input = s.service_inputs.tumblr_secret.clone();
        let client_secret = input.read(cx).value().trim().to_string();
        if !client_id.is_empty() && !client_secret.is_empty() {
            input.update(cx, |i, cx| i.set_value("", window, cx));
        }
        s.send(Request::StartTumblrLogin { client_id, client_secret }, cx);
    } else {
        let mode = s.settings.sign_in(pl).mode();
        with_way(s, pl, mode, cx, move |s, cx| {
            s.send(Request::StartLogin { platform: pl, link: None }, cx)
        });
    }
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

/// Google Photos can open a sign-in window on the desktop host from its web UI.
fn google_window_login(local: bool, server: bool) -> bool {
    local || !server
}

/// The ways that work from here; a headless server cannot open a window.
pub(super) fn ways(pl: Platform, local: bool, server: bool) -> Vec<Way> {
    let mut out = Vec::new();
    for way in pl.service().sign_in {
        match way {
            SignIn::Site(site) => {
                if local || pl == Platform::GooglePhotos && google_window_login(local, server) {
                    out.push(Way::Window);
                    out.extend(site.mail_link.map(|_| Way::Link));
                }
                out.push(Way::Cookies);
            }
            SignIn::OAuth(app) if local || server && app.on_server => out.push(Way::Api),
            SignIn::OAuth(_) => {}
            SignIn::AppPassword => out.push(Way::AppPassword),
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
                let note = if pl == Platform::GooglePhotos && !s.caps.local {
                    t!(service.google_site_host_note).into()
                } else {
                    t!(onboarding.way_window_note, service = title)
                };
                (t!(onboarding.way_window), note)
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
                        s.send(Request::StartLogin { platform: pl, link: None }, cx)
                    });
                }),
            ))
        } else {
            let hover = p.bg;
            head.cursor_pointer()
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
        Way::Link => mail_link_fields(s, t!(onboarding.link_once), p, Kind::Primary, cx),
        Way::Cookies => match pl.site_login() {
            Some(site) => cookie_fields(s, pl, site, across, p, cx),
            None => block,
        },
        Way::AppPassword => bluesky_form(s, p, true, cx),
        Way::Api => {
            let Some(app) = pl
                .service()
                .sign_in
                .iter()
                .find_map(|w| if let SignIn::OAuth(a) = w { Some(a) } else { None })
            else {
                return block;
            };
            // the list above already says that an app is needed; Tumblr has no such list
            let note = app.with_secret.then(|| {
                div().text_size(px(12.)).line_height(relative(1.5)).text_color(p.muted).child(
                    connection_note(pl, s.settings.sign_in(pl), false, s.caps.local, s.caps.server),
                )
            });
            let block = block.children(note);
            if app.on_server && s.caps.server {
                return block.child(tumblr_form(s, p, cx));
            }
            block.children(oauth_app_fields(s, pl, app, across, p, cx)).child(div().flex().child(
                ui::button(
                    "way-api",
                    p,
                    Kind::Primary,
                    None,
                    t!(common.sign_in),
                    Shell::on(cx, move |s, window, cx| {
                        // the only way there is, with the secret typed above
                        if app.with_secret {
                            return sign_in(s, pl, window, cx);
                        }
                        with_way(s, pl, AuthMode::OAuth, cx, move |s, cx| {
                            s.send(Request::StartLogin { platform: pl, link: None }, cx)
                        });
                    }),
                ),
            ))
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
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().flex_none().child(Switch::new(id).checked(checked).on_click(on)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .w_full()
                        .whitespace_normal()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(
                    div()
                        .w_full()
                        .whitespace_normal()
                        .text_size(px(12.))
                        .line_height(relative(1.4))
                        .text_color(p.muted)
                        .child(note),
                ),
        )
}

pub fn render(
    s: &mut Shell,
    pl: Platform,
    p: &Palette,
    _window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement + use<> {
    let conn = connection(s, pl);
    let connected = matches!(conn, Conn::Connected(_));
    let has_sync_button = !matches!(conn, Conn::Disconnected);
    let ps = s.settings.platform(pl).clone();
    let brand = brand(pl);
    let ways = pl.service().sign_in;
    let way = s.settings.sign_in(pl);
    let login = move |cx: &mut Context<Shell>| {
        Shell::on(cx, move |s, window, cx| sign_in(s, pl, window, cx))
    };
    // the sign-in window opens on the computer that runs the program: only from its own window
    let window_login = s.caps.local;
    // an app password is typed into the form below, here and in a browser alike
    let google_site_tabs =
        pl == Platform::GooglePhotos && google_window_login(window_login, s.caps.server);
    let google_cookie_tab =
        pl == Platform::GooglePhotos && (!google_site_tabs || s.service_inputs.google_cookie_tab);
    // Google Photos puts its login controls inside the connection card.
    let login_button = window_login && !matches!(way, SignIn::AppPassword) && !google_site_tabs;

    let mut actions: Vec<AnyElement> = match conn {
        Conn::Disconnected if !login_button => vec![],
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
                Shell::on(cx, move |s, _, cx| {
                    if !s.is_busy() {
                        s.send(Request::SyncPlatform { platform: pl }, cx);
                    }
                }),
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

    if s.is_busy() {
        if has_sync_button {
            actions.remove(0);
        }
        actions.push(super::overview::cancel_button(s, p, cx));
    }
    if connected && pl == Platform::GooglePhotos && !s.is_busy() {
        actions.push(
            ui::button(
                "google-sample",
                p,
                Kind::Normal,
                None,
                t!(service.google_sample),
                Shell::on(cx, |s, _, cx| s.send(Request::SyncGooglePhotosSample, cx)),
            )
            .into_any_element(),
        );
    }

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
                SignIn::AppPassword => t!(service.expired_app_password, service = pl.title()),
                _ if window_login => {
                    t!(service.expired_window, service = pl.title(), feeds = brand.feeds)
                }
                _ if pl.site_login().is_some() => {
                    t!(service.expired_cookies, service = pl.title(), feeds = brand.feeds)
                }
                _ if s.caps.server => t!(service.expired_server, service = pl.title()),
                _ => t!(service.expired_elsewhere, service = pl.title()),
            }))
            .when(login_button, |d| {
                d.child(ui::button(
                    "relogin",
                    p,
                    Kind::Primary,
                    None,
                    t!(service.sign_in_again),
                    login(cx),
                ))
            })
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
    let mut conn_card = section(p, t!(service.connection))
        .gap(px(12.))
        .when(google_site_tabs, |d| {
            d.child(div().w_full().max_w(px(320.)).child(ui::segmented(
                p,
                "google-photos-login-method",
                vec![
                    (
                        t!(service.way_site).into(),
                        !google_cookie_tab,
                        Shell::on(cx, |s, _, _| s.service_inputs.google_cookie_tab = false),
                    ),
                    (
                        t!(service.google_cookie_tab).into(),
                        google_cookie_tab,
                        Shell::on(cx, |s, _, _| s.service_inputs.google_cookie_tab = true),
                    ),
                ],
            )))
        })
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
                                SignIn::AppPassword => t!(service.way_app_password),
                            };
                            (label.into(), ps.mode == w.mode(), set_mode(w.mode(), cx))
                        })
                        .collect(),
                )),
            )
        })
        .child(div().text_size(px(12.)).text_color(p.muted).line_height(relative(1.5)).child(
            if pl == Platform::GooglePhotos {
                if google_cookie_tab {
                    t!(service.google_cookie_tab_note).into()
                } else if !s.caps.local {
                    t!(service.google_site_host_note).into()
                } else {
                    t!(service.google_site_tab_note).into()
                }
            } else {
                connection_note(pl, way, connected, window_login, s.caps.server)
            },
        ));
    match way {
        SignIn::AppPassword if !connected => {
            conn_card = conn_card.child(bluesky_form(s, p, false, cx))
        }
        SignIn::AppPassword => {}
        SignIn::Site(site) if pl == Platform::GooglePhotos => {
            if google_cookie_tab {
                conn_card = conn_card.child(cookie_fields(s, pl, site, false, p, cx));
            } else {
                conn_card = conn_card.child(div().flex().child(ui::button(
                    "google-photos-site-login",
                    p,
                    Kind::Primary,
                    None,
                    if connected { t!(service.sign_in_again) } else { t!(common.sign_in) },
                    login(cx),
                )));
            }
        }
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
                conn_card = conn_card.children(oauth_app_fields(s, pl, app, false, p, cx));
            }
        }
    }
    let by_source = s.stats.as_ref().map(|st| st.by_source.clone()).unwrap_or_default();
    let feeds = section(p, t!(service.feeds))
        .children(pl.sources().iter().map(|&src| {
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
        .when_some(brand.skipped, |d, text| {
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
        brand.nsfw.get().into(),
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

    let shell = cx.entity().downgrade();
    let params = params.when(pl == Platform::GooglePhotos && google_site_tabs, |d| {
        d.child(switch_row(
            "google-auto-reconnect".into(),
            s.settings.google_photos_auto_reconnect,
            t!(service.google_auto_reconnect).into(),
            t!(service.google_auto_reconnect_note).into(),
            p,
            move |v, _, cx| {
                let v = *v;
                let _ = shell.update(cx, |s, cx| {
                    let mut st = s.settings.clone();
                    st.google_photos_auto_reconnect = v;
                    s.settings.google_photos_auto_reconnect = v;
                    s.save_settings(st, cx);
                    cx.notify();
                });
            },
        ))
    });

    let summary =
        s.stats.as_ref().and_then(|st| st.by_platform.iter().find(|x| x.platform == pl).cloned());
    let stat = |label: &str, value: String| {
        div()
            .flex_1()
            .child(ui::lbl(p, label.to_string()))
            .child(div().mt(px(2.)).text_size(px(20.)).font_weight(FontWeight::BOLD).child(value))
    };
    let stats = section(p, t!(service.stats))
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
        );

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
                .child(t!(nav.accounts))
                .on_click(Shell::go(cx, Page::Accounts)),
        )
        .child(header)
        .when_some(banner, |d, b| d.child(b))
        .child(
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
                        .child(stats),
                ),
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
            SignIn::OAuth(_) | SignIn::AppPassword => t!(service.connected_api, title = title),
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
        _ => brand(pl).sign_in_note(way.mode()).into(),
    }
}

/// Reddit's one-time sign-in link from an email.
fn mail_link_form(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    ui::row_divider(p)
        .pt(px(12.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::lbl(p, t!(service.mail_link)))
        .child(mail_link_fields(s, t!(service.mail_link_note), p, Kind::Normal, cx))
}

fn mail_link_fields(
    s: &Shell,
    note: &'static str,
    p: &Palette,
    kind: Kind,
    cx: &mut Context<Shell>,
) -> Div {
    let err = s.service_inputs.link_error;
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(Input::new(&s.service_inputs.magic_link)))
                .child(ui::button(
                    "link-login",
                    p,
                    kind,
                    None,
                    t!(service.mail_link_button),
                    Shell::on(cx, login_with_link),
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
    let id = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::lbl(
            p,
            if app.with_secret { "OAuth Consumer Key" } else { t!(service.app_client_id) },
        ))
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
    if !app.with_secret {
        return vec![id, redirect];
    }
    let secret = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::lbl(p, "Secret Key"))
        .child(Input::new(&s.service_inputs.tumblr_secret).mask_toggle());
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
fn bluesky_sign_in(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let form = &mut s.service_inputs;
    if form.bluesky_busy {
        return;
    }
    let identifier = form.bluesky_name.read(cx).value().trim().to_string();
    let password = form.bluesky_password.read(cx).value().trim().to_string();
    if identifier.is_empty() {
        form.bluesky_error = Some(t!(service.enter_handle).into());
        return;
    }
    if !is_bluesky_app_password(&password) {
        form.bluesky_error = Some(if password.is_empty() {
            t!(service.enter_app_password).into()
        } else {
            NOT_APP_PASSWORD.get().into()
        });
        return;
    }
    form.bluesky_password.update(cx, |i, cx| i.set_value("", window, cx));
    form.bluesky_busy = true;
    form.bluesky_error = None;
    s.try_request(
        Request::SignInWithAppPassword { platform: Platform::Bluesky, identifier, password },
        cx,
        |s, r, cx| {
            s.service_inputs.bluesky_busy = false;
            s.service_inputs.bluesky_error = r.err();
            s.refresh_accounts(cx);
        },
    );
}

/// `short`: among other services, with the fields side by side.
fn bluesky_form(s: &Shell, p: &Palette, short: bool, cx: &mut Context<Shell>) -> Div {
    let form = &s.service_inputs;
    let block = div().flex().flex_col().min_w_0().gap(px(12.));
    if form.bluesky_busy {
        return block.child(ui::sub(p, t!(service.connecting_bluesky)));
    }
    let (note, color) = match &form.bluesky_error {
        Some(e) => (e.clone(), p.danger),
        None => (
            if short { t!(onboarding.bluesky_note) } else { t!(service.bluesky_steps) }.into(),
            p.muted,
        ),
    };
    let field = |label: &str, input: Input| {
        div().flex().flex_col().gap(px(6.)).child(ui::lbl(p, label.to_string())).child(input)
    };
    let name = field(t!(service.handle), Input::new(&form.bluesky_name));
    let password =
        field(t!(service.way_app_password), Input::new(&form.bluesky_password).mask_toggle());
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
    block
        .child(div().text_size(px(12.)).line_height(relative(1.5)).text_color(color).child(note))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(ui::button(
                    "bluesky-login",
                    p,
                    Kind::Primary,
                    None,
                    t!(common.sign_in),
                    Shell::on(cx, bluesky_sign_in),
                ))
                .child(ui::button(
                    "bluesky-create",
                    p,
                    Kind::Normal,
                    None,
                    t!(service.create_password),
                    Shell::on(cx, |s, _, _| {
                        s.backend.open_url("https://bsky.app/settings/app-passwords")
                    }),
                )),
        )
}

fn tumblr_start(s: &mut Shell, _: &mut Window, cx: &mut Context<Shell>) {
    if s.service_inputs.tumblr_busy {
        return;
    }
    let key = s.service_inputs.input(Platform::Tumblr).read(cx).value().trim().to_string();
    if key.is_empty() {
        s.service_inputs.tumblr_error = Some(t!(error.enter_consumer_key).into());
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
    })
    .detach();
}

fn tumblr_finish(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let form = &mut s.service_inputs;
    if form.tumblr_busy {
        return;
    }
    let callback = form.tumblr_callback.read(cx).value().trim().to_string();
    let secret = form.tumblr_secret.read(cx).value().trim().to_string();
    if callback.is_empty() || secret.is_empty() {
        form.tumblr_error = Some(t!(service.enter_return_url).into());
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
    })
    .detach();
}

fn tumblr_form(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let form = &s.service_inputs;
    let block = div().flex().flex_col().min_w_0().gap(px(8.));
    if form.tumblr_busy {
        return block.child(ui::sub(p, t!(service.connecting_tumblr)));
    }
    let block = if let Some(url) = form.tumblr_link.clone() {
        block
            .child(div().flex().child(ui::button(
                "tumblr-open",
                p,
                Kind::Normal,
                Some(IconName::ExternalLink),
                t!(service.open_tumblr),
                Shell::on(cx, move |s, _, _| s.backend.open_url(&url)),
            )))
            .child(ui::sub(p, t!(service.tumblr_steps)))
            .child(ui::lbl(p, t!(service.return_url)))
            .child(Input::new(&form.tumblr_callback))
            .child(ui::lbl(p, "Secret Key"))
            .child(Input::new(&form.tumblr_secret))
            .child(div().flex().child(ui::button(
                "tumblr-finish",
                p,
                Kind::Primary,
                None,
                t!(service.connect_tumblr),
                Shell::on(cx, tumblr_finish),
            )))
            .child(ui::link(
                "tumblr-reset",
                p,
                t!(service.start_again),
                Shell::on(cx, |s, window, cx| {
                    let form = &mut s.service_inputs;
                    form.tumblr_link = None;
                    form.tumblr_error = None;
                    for input in [&form.tumblr_callback, &form.tumblr_secret] {
                        input.update(cx, |i, cx| i.set_value("", window, cx));
                    }
                }),
            ))
    } else {
        block
            .child(ui::lbl(p, "OAuth Consumer Key"))
            .child(Input::new(&form.input(Platform::Tumblr)))
            .child(div().flex().child(ui::button(
                "tumblr-start",
                p,
                Kind::Primary,
                None,
                t!(service.get_link),
                Shell::on(cx, tumblr_start),
            )))
    };
    block.when_some(form.tumblr_error.clone(), |d, msg| {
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
    let across = across && pl != Platform::GooglePhotos;
    let result = s.service_inputs.cookie_result.as_ref().filter(|r| r.0 == pl).map(|r| r.1.clone());
    let names = match site.cookies {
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
            .child(ui::lbl(
                p,
                if pl == Platform::GooglePhotos && *name == "Media Cookie" {
                    t!(service.google_photos_media_cookie).to_string()
                } else if site.optional_cookies.contains(name) {
                    format!("{} ({})", name, t!(service.cookie_optional))
                } else {
                    name.to_string()
                },
            ))
            .child(Input::new(input).mask_toggle())
    });
    let (note, color) = match &result {
        Some(Err(e)) => (e.clone(), p.danger),
        Some(Ok(())) => (t!(service.signed_in).to_string(), p.ok),
        None if pl == Platform::GooglePhotos => {
            (t!(service.google_photos_cookie_steps).into(), p.muted)
        }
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
        .when(pl == Platform::GooglePhotos && result.is_some(), |d| {
            d.child(
                div()
                    .text_size(px(12.))
                    .line_height(relative(1.5))
                    .text_color(p.muted)
                    .child(t!(service.google_photos_cookie_steps)),
            )
        })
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
mod tests {
    use super::{Way, connection_note, ways};
    use likes_core::config::Settings;
    use likes_core::model::{AuthMode, Platform};

    #[test]
    fn first_steps_offer_every_way_that_works_from_here() {
        use Way::*;
        let cases = [
            // the program's window
            (Platform::Reddit, true, false, vec![Window, Link, Cookies, Api]),
            (Platform::X, true, false, vec![Window, Cookies, Api]),
            (Platform::Pixiv, true, false, vec![Window, Cookies]),
            (Platform::Bluesky, true, false, vec![AppPassword]),
            (Platform::Tumblr, true, false, vec![Api]),
            // a browser: the desktop program, then a server
            (Platform::Reddit, false, false, vec![Cookies]),
            (Platform::Tumblr, false, false, vec![]),
            (Platform::X, false, true, vec![Cookies]),
            (Platform::Tumblr, false, true, vec![Api]),
            (Platform::Bluesky, false, true, vec![AppPassword]),
            (Platform::GooglePhotos, true, false, vec![Window, Cookies]),
            (Platform::GooglePhotos, false, false, vec![Window, Cookies]),
            (Platform::GooglePhotos, false, true, vec![Cookies]),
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
            connection_note(p, st.sign_in(p), connected, window, server).to_string()
        };
        use AuthMode::{Cookie, OAuth};
        let cases = [
            // the program's window
            (note(Platform::Reddit, Cookie, false, true, false), "Вход в окне Reddit"),
            (note(Platform::Reddit, Cookie, true, true, false), "Вход в окне Reddit"),
            (note(Platform::X, OAuth, false, true, false), "Нужен ваш аккаунт разработчика X"),
            (note(Platform::Tumblr, OAuth, false, true, false), "Зарегистрируйте приложение"),
            (
                note(Platform::Tumblr, OAuth, true, true, false),
                "Tumblr подключён через официальный API",
            ),
            (
                note(Platform::Bluesky, OAuth, true, true, false),
                "Bluesky подключён через официальный API",
            ),
            (note(Platform::Pixiv, Cookie, true, true, false), "Pixiv подключён через сайт"),
            // a browser: the desktop program, then a server
            (note(Platform::X, Cookie, false, false, false), "Отсюда окно для входа не открыть"),
            (note(Platform::Pixiv, Cookie, false, false, true), "Отсюда окно для входа не открыть"),
            (
                note(Platform::Reddit, OAuth, false, false, false),
                "Вход через официальный API открывается только в окне",
            ),
            (
                note(Platform::Reddit, OAuth, false, false, true),
                "На сервере вход через официальный API недоступен",
            ),
            (
                note(Platform::Tumblr, OAuth, false, false, false),
                "Подключите Tumblr через OAuth в окне",
            ),
            (
                note(Platform::Tumblr, OAuth, false, false, true),
                "В настройках приложения Tumblr укажите адрес возврата OAuth 2 http://localhost:65010/callback.",
            ),
            (
                note(Platform::Bluesky, OAuth, false, false, true),
                "Вход по имени пользователя и паролю приложения",
            ),
        ];
        for (got, want) in cases {
            assert!(got.starts_with(want), "{got:?} / {want:?}");
        }
    }
}
