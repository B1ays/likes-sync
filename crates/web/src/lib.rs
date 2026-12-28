//! The program in a browser: the window's pages (likes_gui) on top of the
//! daemon's web API.

#![cfg(target_family = "wasm")]

mod backend;
mod clipboard;
mod events;
mod http;
mod navigation;
mod picker;

use likes_core::t;
use std::borrow::Cow;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::*;
use likes_core::config::{LanguageChoice, Settings};
use likes_core::i18n;
use likes_core::protocol::PluginList;
use likes_gui::backend::Caps;
use likes_gui::palette::Palette;
use likes_gui::shell::{Page, Shell};
use likes_gui::viewer::{FingerEvent, handle_touch};
use wasm_bindgen::prelude::*;

use backend::WebBackend;

// GPUI 0.3 translates the first touch into mouse/scroll input and ignores
// additional fingers. Capture viewer pointers before that translation.
fn install_viewer_input(shell: WeakEntity<Shell>, mut cx: AsyncWindowContext) {
    let Some(browser) = web_sys::window() else { return };
    let listener =
        Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |e: web_sys::PointerEvent| {
            if e.pointer_type() != "touch" {
                return;
            }
            let phase = match e.type_().as_str() {
                "pointerdown" => FingerEvent::Down,
                "pointermove" => FingerEvent::Move,
                "pointerup" => FingerEvent::Up,
                _ => FingerEvent::Cancel,
            };
            let pos = point(e.client_x() as f32, e.client_y() as f32);
            let handled = shell.update_in(&mut cx, |s, window, cx| {
                s.page == Page::Library
                    && handle_touch(s, phase, e.pointer_id(), pos, e.time_stamp(), window, cx)
            });
            if handled.unwrap_or(false) {
                e.prevent_default();
                e.stop_propagation();
            }
        });
    for event in ["pointerdown", "pointermove", "pointerup", "pointercancel"] {
        browser
            .add_event_listener_with_callback_and_bool(
                event,
                listener.as_ref().unchecked_ref(),
                true,
            )
            .expect("register viewer touch input");
    }
    // Installed once for the lifetime of the browser page.
    listener.forget();
}

enum View {
    Loading,
    Full(Entity<Shell>),
    Failed(&'static str),
}

/// Asks the daemon what this browser may see, then shows it.
struct Root {
    view: View,
}

impl Root {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn_in(window, async move |this, cx| {
            let info = http::get::<http::Info>("/api/v1/info").await;
            // before the settings, which take their defaults from the services
            http::get::<PluginList>("/api/v1/plugins").await.unwrap_or_default().apply();
            // the settings come first: pages must never save over them with defaults.
            let probe = http::fetch("GET", "/api/v1/settings", None).await;
            let input_cx = cx.clone();
            let _ = this.update_in(cx, |root, window, cx| {
                root.view = match (info, probe) {
                    (_, Ok((401, _))) => {
                        http::to_login();
                        View::Loading
                    }
                    (Ok(info), Ok((s, body))) if (200..300).contains(&s) => {
                        match serde_json::from_str::<Settings>(&body) {
                            Ok(settings) => {
                                let caps = Caps {
                                    local: false,
                                    server: info.mode == "server",
                                    windows: info.os == "windows",
                                    font: "Inter",
                                    compact_ok: true,
                                    touch: http::coarse_pointer(),
                                };
                                let backend = Rc::new(WebBackend { caps });
                                let shell = cx.new(|cx| Shell::new(backend, settings, window, cx));
                                navigation::install(&shell, input_cx.clone(), cx);
                                install_viewer_input(shell.downgrade(), input_cx);
                                View::Full(shell)
                            }
                            Err(_) => View::Failed(t!(error.bad_answer_reload)),
                        }
                    }
                    _ => View::Failed(t!(error.no_connection_reload)),
                };
                cx.notify();
            });
        })
        .detach();
        Self { view: View::Loading }
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_dark(cx.theme().is_dark());
        match &self.view {
            View::Full(v) => v.clone().into_any_element(),
            // icons start loading while the daemon is asked what to show
            View::Loading => div()
                .size_full()
                .bg(p.bg)
                .child(
                    div().size(px(1.)).overflow_hidden().opacity(0.01).children(
                        likes_gui::shell::PRELOAD_ICONS
                            .into_iter()
                            .map(|i| likes_gui::ui::icon(i, 1., p.text)),
                    ),
                )
                .into_any_element(),
            View::Failed(msg) => div()
                .size_full()
                .bg(p.bg)
                .text_color(p.muted)
                .font_family("Inter")
                .flex()
                .items_center()
                .justify_center()
                .child(*msg)
                .into_any_element(),
        }
    }
}

#[wasm_bindgen]
pub fn start(fonts: js_sys::Array) {
    let fonts: Vec<Cow<'static, [u8]>> =
        fonts.iter().map(|buffer| Cow::Owned(js_sys::Uint8Array::new(&buffer).to_vec())).collect();
    let languages =
        web_sys::window().map(|w| w.navigator().languages().join(",")).unwrap_or_default();
    i18n::set_browser(&String::from(languages));
    i18n::apply(LanguageChoice::System);
    gpui_kit::platform::web_init();
    let platform = std::rc::Rc::new(gpui_platform_web::WebPlatform::new(false));
    let http = std::sync::Arc::new(platform.fetch_http_client());
    let assets = gpui_kit::assets::Assets::new(http::origin());
    Application::with_platform(platform).with_http_client(http).with_assets(assets).run(
        move |cx| {
            // the browser has no system fonts: Inter for the text, DejaVu Sans as
            // the fallback GPUI looks for
            cx.text_system().add_fonts(fonts).expect("web fonts");
            gpui_kit::init(cx);
            let mode = if http::prefers_dark() { ThemeMode::Dark } else { ThemeMode::Light };
            Theme::change(mode, None, cx);
            Theme::update(cx, |t| {
                likes_gui::palette::paint_theme(
                    t,
                    "Inter",
                    likes_core::config::ThemeChoice::System,
                );
                t.mono_font_family = "Inter".into();
            });
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Root::new(window, cx))
            })
            .detach_and_log_err(cx);
        },
    );
}
