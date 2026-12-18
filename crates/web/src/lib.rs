//! The program in a browser: the window's pages (likes_gui) on top of the
//! daemon's web API. Other devices on a desktop's home network get the library only.

#![cfg(target_family = "wasm")]

mod backend;
mod events;
mod http;
mod library_only;

use std::borrow::Cow;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::*;
use likes_core::config::Settings;
use likes_gui::backend::Caps;
use likes_gui::palette::Palette;
use likes_gui::shell::Shell;
use wasm_bindgen::prelude::*;

use backend::WebBackend;
use library_only::LibraryOnly;

enum View {
    Loading,
    Full(Entity<Shell>),
    Library(Entity<LibraryOnly>),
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
            // the settings come first: pages must never save over them with defaults.
            // 403: another device on a desktop's home network, the library only
            let probe = http::fetch("GET", "/api/v1/settings", None).await;
            let _ = this.update_in(cx, |root, window, cx| {
                root.view = match (info, probe) {
                    (_, Ok((401, _))) => {
                        http::to_login();
                        View::Loading
                    }
                    (Ok(info), Ok((403, _))) => View::Library(cx.new(|cx| LibraryOnly::new(info.folders, window, cx))),
                    (Ok(info), Ok((s, body))) if (200..300).contains(&s) => match serde_json::from_str::<Settings>(&body) {
                        Ok(settings) => {
                            let caps = Caps { local: false, server: info.mode == "server", windows: info.os == "windows", font: "Inter", compact_ok: true };
                            let backend = Rc::new(WebBackend { caps });
                            View::Full(cx.new(|cx| Shell::new(backend, settings, window, cx)))
                        }
                        Err(_) => View::Failed("Программа ответила непонятно. Обновите страницу"),
                    },
                    _ => View::Failed("Нет связи с программой. Обновите страницу"),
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
            View::Library(v) => v.clone().into_any_element(),
            // icons start loading while the daemon is asked what to show
            View::Loading => div()
                .size_full()
                .bg(p.bg)
                .child(
                    div()
                        .size(px(1.))
                        .overflow_hidden()
                        .opacity(0.01)
                        .children(likes_gui::shell::PRELOAD_ICONS.into_iter().map(|i| likes_gui::ui::icon(i, 1., p.text))),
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

#[wasm_bindgen(start)]
pub fn start() {
    gpui_kit::platform::web_init();
    let platform = std::rc::Rc::new(gpui_platform_web::WebPlatform::new(false));
    let http = std::sync::Arc::new(platform.fetch_http_client());
    let assets = gpui_kit::assets::Assets::new(http::origin());
    Application::with_platform(platform).with_http_client(http).with_assets(assets).run(|cx| {
        // the browser has no system fonts: Inter for the text, DejaVu Sans as
        // the fallback GPUI looks for
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(include_bytes!("../fonts/Inter-Regular.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../fonts/Inter-Medium.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../fonts/Inter-SemiBold.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../fonts/Inter-Bold.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../fonts/DejaVuSans.ttf").as_slice()),
            ])
            .expect("embedded fonts");
        gpui_kit::init(cx);
        let mode = if http::prefers_dark() { ThemeMode::Dark } else { ThemeMode::Light };
        Theme::change(mode, None, cx);
        Theme::update(cx, |t| {
            likes_gui::palette::paint_theme(t, "Inter");
            t.mono_font_family = "Inter".into();
        });
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| cx.new(|cx| Root::new(window, cx))).detach_and_log_err(cx);
    });
}

