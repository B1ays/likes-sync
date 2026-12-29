//! Every service's forms, drawn in the real interface and worked with a stand-in for
//! the daemon that writes down what it is asked.

use std::cell::RefCell;
use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{AppContext as _, Entity, ImageSource, Task, TestAppContext, VisualTestContext};
use likes_core::config::{LanguageChoice, Settings};
use likes_core::model::{AccountStatus, AuthMode, MediaRecord, Platform};
use likes_core::protocol::{Request, Response};

use super::{login_with_link, password_sign_in, sign_in_with_cookies, ways};
use crate::backend::{Backend, Caps, Msg, Reply};
use crate::library::{Action, Thumb};
use crate::shell::{Page, Shell};

pub(crate) type Asked = Rc<RefCell<Vec<Request>>>;

struct Recorder {
    local: bool,
    server: bool,
    asked: Asked,
}

impl Backend for Recorder {
    fn caps(&self) -> Caps {
        Caps {
            local: self.local,
            server: self.server,
            windows: true,
            font: "Arial",
            compact_ok: false,
            touch: false,
        }
    }
    fn call(&self, request: Request, _: &mut gpui_kit::App) -> Reply {
        self.asked.borrow_mut().push(request);
        Task::ready(Ok(Response::Error { message: "no daemon".into() }))
    }
    fn listen(&self, _: UnboundedSender<Msg>, _: &mut gpui_kit::App) {}
    fn preview(
        &self,
        _: &MediaRecord,
        _: Thumb,
        _: &mut gpui_kit::Context<Shell>,
    ) -> Option<ImageSource> {
        None
    }
    fn actions(&self, _: &MediaRecord) -> Vec<Action> {
        Vec::new()
    }
    fn open_url(&self, _: &str) {}
    fn copy_picture(&self, _: &MediaRecord, _: &mut gpui_kit::App) -> Task<Result<(), String>> {
        Task::ready(Ok(()))
    }
    fn copy_text(&self, _: &str, _: &mut gpui_kit::App) -> Result<(), String> {
        Ok(())
    }
}

/// Held for writing by a test that changes the services, which all tests share.
pub(crate) static SERVICES: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// The program's window, a browser of a desktop, a browser of a server.
pub(crate) const PLACES: [(bool, bool); 3] = [(true, false), (false, false), (false, true)];

pub(crate) fn open(
    cx: &mut TestAppContext,
    (local, server): (bool, bool),
) -> (Entity<Shell>, Asked, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let asked = Asked::default();
    let backend = Rc::new(Recorder { local, server, asked: asked.clone() });
    let mut shell = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let settings =
                Settings { onboarding: false, language: LanguageChoice::Ru, ..Default::default() };
            Shell::new(backend, settings, window, cx)
        });
        shell = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    cx.run_until_parked();
    asked.borrow_mut().clear();
    (shell.unwrap(), asked, cx)
}

pub(crate) fn draw(
    shell: &Entity<Shell>,
    cx: &mut VisualTestContext,
    change: impl FnOnce(&mut Shell),
) {
    cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            change(s);
            cx.notify();
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn every_service_page_draws(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    for place in PLACES {
        let (shell, _, cx) = open(cx, place);
        for pl in Platform::all() {
            for way in pl.service().sign_in {
                // signed out, signed in, and with a session that has run out
                for account in [None, Some(None), Some(Some("expired".to_string()))] {
                    draw(&shell, cx, |s| {
                        s.page = Page::Service(pl);
                        s.settings.platform_mut(pl).mode = way.mode();
                        s.accounts = account
                            .into_iter()
                            .map(|last_error| AccountStatus {
                                platform: pl,
                                mode: way.mode(),
                                connected: true,
                                username: Some("name".into()),
                                last_error,
                            })
                            .collect();
                    });
                }
            }
        }
        draw(&shell, cx, |s| s.page = Page::Accounts);
        draw(&shell, cx, |s| s.page = Page::Storage);
    }
}

#[gpui_kit::test]
fn every_way_of_the_first_steps_draws(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    for place in PLACES {
        let (shell, _, cx) = open(cx, place);
        for pl in Platform::all() {
            let (local, server) = place;
            for way in ways(pl, local, server) {
                draw(&shell, cx, |s| {
                    s.settings.onboarding = true;
                    s.onboarding.show_service(pl, way);
                });
            }
        }
    }
}

#[gpui_kit::test]
fn the_accounts_main_password_does_not_leave_the_form(cx: &mut TestAppContext) {
    let (shell, asked, cx) = open(cx, (true, false));
    let pl = Platform::BLUESKY;
    for (password, sent) in [("hunter2", false), ("abcd-efgh-ijkl-mnop", true)] {
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                let form = s.service_inputs.password(pl).unwrap();
                let (name, secret) = (form.name.clone(), form.password.clone());
                name.update(cx, |i, cx| i.set_value("name.bsky.social", window, cx));
                secret.update(cx, |i, cx| i.set_value(password, window, cx));
                password_sign_in(s, pl, window, cx);
            });
        });
        cx.run_until_parked();
        let went = asked.borrow().iter().any(
            |r| matches!(r, Request::SignInWithAppPassword { platform, .. } if *platform == pl),
        );
        assert_eq!(went, sent, "{password}");
    }
}

#[gpui_kit::test]
fn a_mailed_link_and_pasted_cookies_reach_the_daemon(cx: &mut TestAppContext) {
    let (shell, asked, cx) = open(cx, (true, false));
    let link = "https://reddit.com/magic_link/mlt:AAAA/t2_abc";
    cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            let input = s.service_inputs.mail(Platform::REDDIT).unwrap().input.clone();
            input.update(cx, |i, cx| i.set_value(link, window, cx));
            login_with_link(s, Platform::REDDIT, window, cx);

            s.settings.platform_mut(Platform::X).mode = AuthMode::Cookie;
            for (platform, name, input) in s.service_inputs.cookies.clone() {
                if platform == Platform::X {
                    input.update(cx, |i, cx| i.set_value(format!("{name}-value"), window, cx));
                }
            }
            sign_in_with_cookies(s, Platform::X, window, cx);
        });
    });
    cx.run_until_parked();
    let asked = asked.borrow();
    assert!(asked.iter().any(|r| matches!(r, Request::StartLogin { link: Some(l), .. }
        if l == "https://www.reddit.com/magic_link/mlt:AAAA/t2_abc")));
    let cookies = asked.iter().find_map(|r| match r {
        Request::SignInWithCookies { platform, cookies } if *platform == Platform::X => {
            Some(cookies.keys().map(String::as_str).collect::<Vec<_>>())
        }
        _ => None,
    });
    assert_eq!(cookies, Some(vec!["auth_token", "ct0", "twid"]));
}

#[gpui_kit::test]
fn web_site_buttons_request_the_desktop_window_without_pasted_cookies(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let (shell, asked, cx) = open(cx, (false, false));
    for pl in [Platform::X, Platform::REDDIT, Platform::PIXIV] {
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.settings.platform_mut(pl).mode = AuthMode::Cookie;
                super::sign_in(s, pl, window, cx);
                super::copy_browser_link(s, pl, window, cx);
            });
        });
        cx.run_until_parked();
        assert!(asked.borrow().contains(&Request::StartLogin {
            platform: pl,
            link: None,
            expected_mode: Some(AuthMode::Cookie)
        }));
        assert!(!asked.borrow().iter().any(|r| matches!(
            r,
            Request::BrowserOAuth { .. } | Request::SignInWithCookies { .. }
        )));
    }
}

#[gpui_kit::test]
fn alternate_browser_uses_only_desktop_oauth(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let (shell, asked, cx) = open(cx, (true, false));
    for pl in [Platform::X, Platform::REDDIT, Platform::PIXIV] {
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.settings.platform_mut(pl).mode = AuthMode::OAuth;
                super::copy_browser_link(s, pl, window, cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(
            asked.borrow().contains(&Request::BrowserOAuth { platform: pl, client_secret: None }),
            pl != Platform::PIXIV
        );
    }
}

#[gpui_kit::test]
fn separate_account_marker_is_offered_in_the_server_form(cx: &mut TestAppContext) {
    use likes_core::service::{manifest::Described, set_added};
    let _alone = SERVICES.write().unwrap();
    let service = Described {
        manifest: toml::from_str(
            r#"
api = "0.1"
id = "testsession"
version = "1"
site = "example.com"
title = "Account"
hosts = ["example.com","login.example.com"]
[[feeds]]
key = "posts"
title = "Posts"
[sign_in.site]
note = "Sign in"
login_url = "https://login.example.com/"
cookie_url = "https://example.com/"
cookies = ["session"]
optional_cookies = ["ui"]
account_cookie = {name = "login.example.com/account", pattern = "^user_", hint = "Use an account"}
"#,
        )
        .unwrap(),
        logo: include_str!("../../../../plugins/example/logo.svg").into(),
    }
    .service()
    .unwrap();
    set_added(vec![service], vec![], vec![]);
    let pl = Platform::parse("testsession").unwrap();
    let (shell, asked, cx) = open(cx, (false, true));
    cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            for (p, name, input) in s.service_inputs.cookies.clone() {
                if p == pl {
                    let value = if name == "session" { "id" } else { "user_1" };
                    input.update(cx, |i, cx| i.set_value(value, window, cx));
                }
            }
            sign_in_with_cookies(s, pl, window, cx);
        });
    });
    cx.run_until_parked();
    set_added(vec![], vec![], vec![]);
    let keys = asked
        .borrow()
        .iter()
        .find_map(|r| match r {
            Request::SignInWithCookies { platform, cookies } if *platform == pl => {
                Some(cookies.keys().cloned().collect::<Vec<_>>())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(keys, ["login.example.com/account", "session"]);
}
