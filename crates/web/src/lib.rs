//! The library in a browser. The page itself is likes_gui::library, the same
//! view the window shows; this crate only talks to the daemon over HTTP.

#![cfg(target_family = "wasm")]

use std::borrow::Cow;

use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, IconName, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::FolderNames;
use likes_core::model::{MediaQuery, MediaRecord, SearchResult, TagCount, TagKind};
use likes_gui::library::{self, Action, Host, Library, Then, Thumb};
use likes_gui::palette::Palette;
use likes_gui::ui::{self, Kind};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

struct Web {
    lib: Library,
    folders: FolderNames,
    scroll: ScrollHandle,
}

#[derive(Deserialize)]
struct Info {
    folders: FolderNames,
}

impl Web {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            if let Ok(info) = get::<Info>("/api/v1/info").await {
                let _ = this.update(cx, |s, cx| {
                    s.folders = info.folders;
                    cx.notify();
                });
            }
        })
        .detach();
        Self { lib: Library::new(window, cx), folders: FolderNames::default(), scroll: ScrollHandle::new() }
    }

    fn call<T: DeserializeOwned + 'static>(
        &mut self,
        method: &'static str,
        path: String,
        body: Option<String>,
        cx: &mut Context<Self>,
        then: Then<Self, T>,
    ) {
        cx.spawn(async move |this, cx| {
            let r = fetch_json::<T>(method, &path, body).await.ok();
            let _ = this.update(cx, |s, cx| then(s, r, cx));
        })
        .detach();
    }
}

impl Host for Web {
    fn lib(&self) -> &Library {
        &self.lib
    }

    fn lib_mut(&mut self) -> &mut Library {
        &mut self.lib
    }

    fn folders(&self) -> &FolderNames {
        &self.folders
    }

    fn search(&mut self, query: MediaQuery, cx: &mut Context<Self>, then: Then<Self, SearchResult>) {
        let body = serde_json::to_string(&query).ok();
        self.call("POST", "/api/v1/search".into(), body, cx, then);
    }

    fn top_tags(&mut self, kind: TagKind, limit: usize, cx: &mut Context<Self>, then: Then<Self, Vec<TagCount>>) {
        self.call("GET", format!("/api/v1/tags?kind={}&limit={limit}", kind.as_str()), None, cx, then);
    }

    fn preview(&self, m: &MediaRecord, size: Thumb, _: &mut Context<Self>) -> Option<ImageSource> {
        m.path.as_ref()?;
        let size = match size {
            Thumb::Grid => "grid",
            Thumb::Detail => "detail",
        };
        Some(SharedString::from(format!("{}/api/v1/media/{}/preview/{size}", origin(), m.id)).into())
    }

    fn actions(&self, m: &MediaRecord) -> Vec<Action> {
        let file = format!("/api/v1/media/{}/file", m.id);
        let mut out = vec![Action { id: "lib-open", icon: IconName::File, label: "Открыть", run: Box::new(move |_, _, _| open_tab(&file)) }];
        if let Some(link) = library::post_url(m) {
            out.push(Action { id: "lib-post", icon: IconName::ExternalLink, label: "Пост", run: Box::new(move |_, _, _| open_tab(&link)) });
        }
        out
    }

    fn scroll(&self) -> Option<ScrollHandle> {
        Some(self.scroll.clone())
    }
    fn reserved_width(&self) -> f32 {
        0.
    }

    fn compact_ok(&self) -> bool {
        true
    }
}

impl Render for Web {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_dark(cx.theme().is_dark());
        let compact = library::is_compact(self, window);
        let page = library::render(self, &p, window, cx);
        let overlay = library::overlay(self, &p, window, cx);
        let sign_out_click: ui::Handler = Box::new(|_, _, cx| cx.spawn(async |_| sign_out().await).detach());
        let sign_out_btn = if compact {
            div()
                .id("sign-out")
                .size(px(40.))
                .rounded(px(8.))
                .border_1()
                .border_color(p.border)
                .bg(p.surf)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(ui::icon(IconName::ArrowLeft, 18., p.text))
                .on_click(sign_out_click)
        } else {
            ui::button("sign-out", &p, Kind::Normal, Some(IconName::ArrowLeft), "Выйти", sign_out_click)
        };
        let bar = div()
            .h(px(56.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(if compact { 10. } else { 12. }))
            .px(px(if compact { 16. } else { 32. }))
            .bg(p.side)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .size(px(28.))
                    .rounded(px(8.))
                    .bg(rgb(0xD64045))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui::icon(IconName::Heart, 16., white())),
            )
            .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child("Likes Sync"))
            .when(!compact, |d| d.child(ui::tag("в браузере", p.accent_text, p.accent_soft)))
            .child(div().flex_1())
            .child(sign_out_btn);
        div()
            .size_full()
            .font_family("Inter")
            .bg(p.bg)
            .text_color(p.text)
            .relative()
            .flex()
            .flex_col()
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(div().id("main").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(page))
                    .child(div().absolute().top_0().left_0().right_0().bottom_0().child(Scrollbar::vertical(&self.scroll))),
            )
            .children(overlay)
            // icons the phone panels use: the browser fetches each one the first
            // time it is drawn and does not redraw when it arrives, so draw them early
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(px(1.))
                    .overflow_hidden()
                    .opacity(0.01)
                    .children(
                        [IconName::Close, IconName::ChevronLeft, IconName::File, IconName::ExternalLink, IconName::Settings2, IconName::Check, IconName::ChevronDown]
                            .into_iter()
                            .map(|i| ui::icon(i, 1., p.text)),
                    ),
            )
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    gpui_kit::platform::web_init();
    let platform = std::rc::Rc::new(gpui_platform_web::WebPlatform::new(false));
    let http = std::sync::Arc::new(platform.fetch_http_client());
    let assets = gpui_kit::assets::Assets::new(origin());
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
        let mode = if prefers_dark() { ThemeMode::Dark } else { ThemeMode::Light };
        Theme::change(mode, None, cx);
        Theme::update(cx, |t| {
            likes_gui::palette::paint_theme(t, "Inter");
            t.mono_font_family = "Inter".into();
        });
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| cx.new(|cx| Web::new(window, cx))).detach_and_log_err(cx);
    });
}

fn browser() -> web_sys::Window {
    web_sys::window().expect("window")
}

fn origin() -> String {
    browser().location().origin().unwrap_or_default()
}

fn prefers_dark() -> bool {
    browser().match_media("(prefers-color-scheme: dark)").ok().flatten().is_some_and(|m| m.matches())
}

fn open_tab(url: &str) {
    let _ = browser().open_with_url_and_target_and_features(url, "_blank", "noopener,noreferrer");
}

/// The session ended (signed out elsewhere, daemon restarted): back to the sign-in page.
fn to_login() {
    let _ = browser().location().replace("/login/");
}

/// Ends the session on the server, then goes to the sign-in page either way.
async fn sign_out() {
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    if let Ok(req) = web_sys::Request::new_with_str_and_init("/api/v1/auth/logout", &init) {
        let _ = JsFuture::from(browser().fetch_with_request(&req)).await;
    }
    to_login();
}

async fn get<T: DeserializeOwned>(path: &str) -> Result<T, JsValue> {
    fetch_json("GET", path, None).await
}

async fn fetch_json<T: DeserializeOwned>(method: &str, path: &str, body: Option<String>) -> Result<T, JsValue> {
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    if let Some(b) = body {
        let headers = web_sys::Headers::new()?;
        headers.set("content-type", "application/json")?;
        init.set_headers(&headers);
        init.set_body(&JsValue::from_str(&b));
    }
    let req = web_sys::Request::new_with_str_and_init(path, &init)?;
    let res: web_sys::Response = JsFuture::from(browser().fetch_with_request(&req)).await?.dyn_into()?;
    if res.status() == 401 {
        to_login();
        return Err(JsValue::from_str("signed out"));
    }
    if !res.ok() {
        return Err(JsValue::from_str(&format!("HTTP {}", res.status())));
    }
    let text = JsFuture::from(res.text()?).await?.as_string().unwrap_or_default();
    serde_json::from_str(&text).map_err(|e| JsValue::from_str(&e.to_string()))
}
