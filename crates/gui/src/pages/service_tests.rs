//! Every service's forms, drawn in the real interface and worked with a stand-in for
//! the daemon that writes down what it is asked.

use std::cell::RefCell;
use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{AppContext as _, Entity, ImageSource, Task, TestAppContext, VisualTestContext};
use likes_core::config::{LanguageChoice, Settings};
use likes_core::model::{AccountStatus, AuthMode, BrowserLogin, MediaRecord, Platform};
use likes_core::protocol::{Browser, OpenIn, Request, Response};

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
        let saved = matches!(request, Request::SetSettings { .. });
        self.asked.borrow_mut().push(request);
        if saved {
            return Task::ready(Ok(Response::Ok));
        }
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
                                signed_in: vec![way.mode()],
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
fn a_browser_client_never_gets_a_sign_in_link(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    for place in [(false, false), (false, true)] {
        let (shell, asked, cx) = open(cx, place);
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| super::open_in(s, Platform::X, OpenIn::Link, window, cx));
        });
        cx.run_until_parked();
        assert!(asked.borrow().is_empty());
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
                super::open_in(s, pl, OpenIn::Link, window, cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(
            asked.borrow().contains(&Request::BrowserOAuth {
                platform: pl,
                client_secret: None,
                open: OpenIn::Link
            }),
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

#[gpui_kit::test]
fn a_browser_is_picked_from_the_list_with_the_keys(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let (shell, asked, cx) = open(cx, (true, false));
    draw(&shell, cx, |s| {
        s.page = Page::Service(Platform::X);
        s.settings.platform_mut(Platform::X).mode = AuthMode::OAuth;
    });
    cx.update(|window, cx| {
        let id =
            shell.update(cx, |s, _| s.service_inputs.app(Platform::X).unwrap().client_id.clone());
        id.update(cx, |i, cx| i.set_value("id", window, cx));
    });
    cx.run_until_parked();
    let browser = |id: &str, default| Browser { id: id.into(), name: id.into(), default };
    let show = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                let found = vec![browser("first", true), browser("second", false)];
                super::show_browsers(s, Platform::X, found, window, cx);
            });
        });
        cx.run_until_parked();
    };
    let opened =
        |cx: &mut VisualTestContext| cx.update(|_, cx| shell.read(cx).browser_menu.open.is_some());
    let requests = || {
        let asked = asked.borrow();
        let open = asked.iter().filter_map(|r| match r {
            Request::BrowserOAuth { open, .. } => Some(open.clone()),
            _ => None,
        });
        open.collect::<Vec<_>>()
    };
    show(cx);
    assert!(opened(cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!opened(cx) && requests().is_empty());

    show(cx);
    cx.simulate_keystrokes("down down enter");
    cx.run_until_parked();
    assert!(!opened(cx));
    assert_eq!(requests(), [OpenIn::Browser("second".into())]);

    show(cx);
    cx.simulate_keystrokes("down down down enter");
    cx.run_until_parked();
    assert_eq!(requests().last(), Some(&OpenIn::Link));
}

#[gpui_kit::test]
fn the_list_of_browsers_stays_with_its_service(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let (shell, _, cx) = open(cx, (true, false));
    let on = |s: &mut Shell, pl: Platform| {
        s.page = Page::Service(pl);
        s.settings.platform_mut(pl).mode = AuthMode::OAuth;
    };
    draw(&shell, cx, |s| on(s, Platform::X));
    cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            assert!(super::has_api_button(s, Platform::X));
            super::show_browsers(s, Platform::X, Vec::new(), window, cx);
        });
    });
    cx.run_until_parked();
    draw(&shell, cx, |s| on(s, Platform::REDDIT));
    cx.update(|_, cx| {
        let s = shell.read(cx);
        assert!(s.browser_menu.open.is_none());
        assert!(!super::has_api_button(s, Platform::X), "a late answer opens nothing");
    });
}

#[gpui_kit::test]
fn a_way_only_looked_at_is_not_chosen(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let (shell, asked, cx) = open(cx, (true, false));
    let x = Platform::X;
    let account = |signed_in: Vec<AuthMode>| AccountStatus {
        platform: x,
        mode: AuthMode::Cookie,
        connected: true,
        username: None,
        last_error: None,
        signed_in,
    };
    let shown = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, _| (super::way_of(s, x).mode(), s.settings.platform(x).mode))
    };
    let press = |cx: &mut VisualTestContext, mode| {
        shell.update(cx, |s, cx| {
            super::show_way(s, x, mode, cx);
            cx.notify();
        });
        cx.run_until_parked();
    };
    use AuthMode::{Cookie, OAuth};
    draw(&shell, cx, |s| {
        s.page = Page::Service(x);
        s.accounts = vec![account(vec![Cookie])];
    });
    press(cx, OAuth);
    assert_eq!(shown(cx), (OAuth, Cookie));
    assert!(asked.borrow().iter().all(|r| !matches!(r, Request::SetSettings { .. })));
    // another page and back
    draw(&shell, cx, |s| s.page = Page::Accounts);
    draw(&shell, cx, |s| s.page = Page::Service(x));
    assert_eq!(shown(cx), (Cookie, Cookie));

    // a sign-in chooses the way; when it fails the daemon brings the old one back,
    // and the form stays
    press(cx, OAuth);
    cx.update(|window, cx| shell.update(cx, |s, cx| super::sign_in(s, x, window, cx)));
    cx.run_until_parked();
    assert_eq!(shown(cx), (OAuth, OAuth));
    draw(&shell, cx, |s| s.settings.platform_mut(x).mode = Cookie);
    assert_eq!(shown(cx), (OAuth, Cookie));

    // signed in both ways: a press is enough
    draw(&shell, cx, |s| s.accounts = vec![account(vec![Cookie, OAuth])]);
    press(cx, OAuth);
    assert_eq!(shown(cx), (OAuth, OAuth));
}

#[gpui_kit::test]
fn the_api_button_waits_for_the_keys_of_the_app(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let (shell, _, cx) = open(cx, (true, false));
    for pl in [Platform::X, Platform::TUMBLR] {
        draw(&shell, cx, |s| {
            s.page = Page::Service(pl);
            s.settings.platform_mut(pl).mode = AuthMode::OAuth;
        });
        let filled = |cx: &mut VisualTestContext| {
            shell.read_with(cx, |s, cx| s.service_inputs.app_filled(pl, cx))
        };
        let fields = shell.update(cx, |s, _| {
            let form = s.service_inputs.app(pl).unwrap();
            [Some(form.client_id.clone()), form.secret.clone()]
        });
        for field in fields.into_iter().flatten() {
            assert!(!filled(cx), "{pl:?}");
            for typed in ["  ", "key"] {
                cx.update(|window, cx| field.update(cx, |i, cx| i.set_value(typed, window, cx)));
                cx.run_until_parked();
                assert!(typed == "key" || !filled(cx), "{pl:?}");
            }
        }
        assert!(filled(cx), "{pl:?}");
    }
}

#[gpui_kit::test]
fn a_sign_in_with_a_secret_saves_the_client_id_first(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    let (shell, asked, cx) = open(cx, (true, false));
    draw(&shell, cx, |s| s.page = Page::Service(Platform::TUMBLR));
    cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            let form = s.service_inputs.app(Platform::TUMBLR).unwrap();
            let (id, secret) = (form.client_id.clone(), form.secret.clone().unwrap());
            id.update(cx, |i, cx| i.set_value("new-id", window, cx));
            secret.update(cx, |i, cx| i.set_value("secret", window, cx));
            super::sign_in(s, Platform::TUMBLR, window, cx);
        });
    });
    cx.run_until_parked();
    let asked = asked.borrow();
    let saved = asked.iter().position(|r| {
        matches!(r, Request::SetSettings { settings } if settings.platform(Platform::TUMBLR).client_id == "new-id")
    });
    let started = asked.iter().position(|r| matches!(r, Request::StartOAuthLogin { .. }));
    assert!(saved.unwrap() < started.unwrap());
}

#[gpui_kit::test]
fn a_waiting_sign_in_draws_everywhere(cx: &mut TestAppContext) {
    let _same = SERVICES.read().unwrap();
    for place in PLACES {
        let (shell, _, cx) = open(cx, place);
        for (browser, link) in [(None, false), (Some("Browser".to_string()), false), (None, true)] {
            for page in [Page::Service(Platform::X), Page::Accounts] {
                draw(&shell, cx, |s| {
                    s.page = page;
                    s.settings.platform_mut(Platform::X).mode = AuthMode::OAuth;
                    s.status = Some(likes_core::model::DaemonStatus {
                        browser_login: Some(BrowserLogin {
                            platform: Platform::X,
                            browser: browser.clone(),
                            link,
                        }),
                        ..crate::eta::tests::status(likes_core::model::SyncPhase::Idle, 0)
                    });
                });
            }
        }
    }
}
