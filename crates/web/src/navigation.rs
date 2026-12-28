//! Browser navigation is driven by the rendered shell, including keyboard actions.
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, IconNamed as _};
use gpui_kit::{App, AsyncWindowContext, Entity, Hsla, Rgba, Window};
use likes_core::config::ThemeChoice;
use likes_core::i18n::{self, Lang};
use likes_core::model::Platform;
use likes_core::t;
use likes_gui::palette::Palette;
use likes_gui::shell::{NAV, Page, Shell, TabBar};
use likes_gui::viewer::Viewer;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = window, js_name = installNavigation)]
    fn install_navigation(change: &js_sys::Function, open: &js_sys::Function);
    #[wasm_bindgen(js_namespace = window, js_name = navigationFrame)]
    fn frame(page: &str, layer: &str, value: &str, y: f32, max: f32);
    #[wasm_bindgen(js_namespace = window, js_name = libraryAreas)]
    fn library_areas(areas: &[f32]);
    #[wasm_bindgen(js_namespace = window, js_name = showTabs)]
    fn show_tabs(spec: &str);
}

fn route(page: &Page) -> &str {
    match page {
        Page::Overview => "overview",
        Page::Library => "library",
        Page::Accounts => "accounts",
        Page::Service(platform) => platform.as_str(),
        Page::Plugins => "plugins",
        Page::Storage => "storage",
        Page::Settings => "settings",
    }
}

/// Similar pictures are a page of their own for the browser: Back leaves them.
const SIMILAR: &str = "similar-";

fn publish(s: &Shell, y: f32, max: f32) {
    let similar = s.lib.similar_to().filter(|_| s.page == Page::Library);
    let similar = similar.map(|id| format!("{SIMILAR}{id}"));
    let page = similar.as_deref().unwrap_or(route(&s.page));
    if s.component_dialog {
        return frame(page, "components", "", y, max);
    }
    if s.plugins.dialog.is_some() {
        return frame(page, "plugin", "", y, max);
    }
    if s.page == Page::Library {
        if let Some(v) = &s.lib.viewer {
            return frame(
                page,
                if v.info && s.compact { "info" } else { "viewer" },
                &v.id.to_string(),
                y,
                max,
            );
        }
        if s.compact
            && let Some(tab) = s.lib.sheet
        {
            return frame(page, "filters", &tab.to_string(), y, max);
        }
        // place, size, offset and range of each
        let areas: Vec<f32> = s
            .lib
            .scroll_areas()
            .filter(|_| !s.compact)
            .flat_map(|a| {
                let b = a.bounds();
                [
                    b.origin.x,
                    b.origin.y,
                    b.size.width,
                    b.size.height,
                    -a.offset().y,
                    a.max_offset().y,
                ]
            })
            .map(f32::from)
            .collect();
        library_areas(&areas);
    }
    frame(page, "", "", y, max);
}

/// What the page's own tabs look like.
#[derive(Clone, Copy, PartialEq)]
struct Tabs {
    bar: TabBar,
    current: Page,
    dark: bool,
    choice: ThemeChoice,
    lang: Lang,
}

fn css(color: Hsla) -> String {
    let c = Rgba::from(color);
    let byte = |v: f32| (v * 255.).round() as u8;
    format!("rgb({} {} {})", byte(c.r), byte(c.g), byte(c.b))
}

/// The tabs as JSON for navigation.js; empty where there are none.
fn tabs_spec(tabs: Option<Tabs>) -> String {
    let Some(Tabs { bar, current, dark, choice, .. }) = tabs else { return String::new() };
    let p = Palette::for_choice(choice, dark);
    let items: Vec<_> = NAV
        .into_iter()
        .map(|(page, icon, label)| serde_json::json!({ "label": label.get(), "icon": format!("/assets/{}", icon.path()), "current": page == current }))
        .collect();
    serde_json::json!({
        "label": t!(nav.sections),
        "height": bar.height,
        "horizontal": bar.horizontal,
        "labelSize": bar.label_size,
        "background": css(p.side),
        "border": css(p.border),
        "color": css(p.muted),
        "active": css(p.accent_text),
        "items": items,
    })
    .to_string()
}

fn restore(s: &mut Shell, page: &str, layer: &str, value: &str) {
    s.component_dialog = layer == "components"
        && s.status
            .as_ref()
            .and_then(|st| st.components.as_ref())
            .is_some_and(|c| c.missing().next().is_some());
    if layer != "plugin" {
        s.plugins.close();
    }
    let similar = page.strip_prefix(SIMILAR).and_then(|id| id.parse().ok());
    match similar {
        Some(id) => likes_gui::library::show_similar(s, id),
        None if page == "library" => likes_gui::library::leave_similar(s),
        None => {}
    }
    s.page = match page {
        _ if similar.is_some() => Page::Library,
        "library" => Page::Library,
        "accounts" => Page::Accounts,
        "plugins" => Page::Plugins,
        "storage" => Page::Storage,
        "settings" => Page::Settings,
        // also a service whose plugin is off or gone, as long as its name is known
        _ => Platform::stored(page)
            .filter(|p| p.is_known() || p.title() != p.as_str())
            .map_or(Page::Overview, Page::Service),
    };
    s.lib.sheet = None;
    if s.page == Page::Library {
        if layer == "filters" && s.compact {
            s.lib.sheet = value.parse().ok().filter(|&i| i < 4);
        }
        if matches!(layer, "viewer" | "info")
            && let Ok(id) = value.parse()
            && s.lib.file(id).is_some()
        {
            s.lib.selected = Some(id);
            if s.lib.viewer.as_ref().is_none_or(|v| v.id != id) {
                s.lib.viewer = Some(Viewer::new(id));
            }
            if let Some(v) = &mut s.lib.viewer {
                v.info = layer == "info" && s.compact;
            }
            return;
        }
    }
    s.lib.viewer = None;
}

/// The title of the browser tab and the language of the document.
fn name_page() {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else { return };
    document.set_title(t!(page.title));
    if let Some(root) = document.document_element() {
        let _ = root.set_attribute("lang", i18n::current().code());
    }
}

pub fn install(entity: &Entity<Shell>, mut window: AsyncWindowContext, cx: &mut App) {
    let shown = Cell::new(None::<Tabs>);
    let named = Cell::new(None::<Lang>);
    let shown_theme = Cell::new(None::<(ThemeChoice, bool)>);
    let frame = move |s: &Shell, y: f32, max: f32, window: &Window, cx: &App| {
        let dark = cx.theme().is_dark();
        let choice = s.settings.theme;
        if shown_theme.replace(Some((choice, dark))) != Some((choice, dark))
            && let Some(root) =
                web_sys::window().and_then(|w| w.document()).and_then(|d| d.document_element())
        {
            let scheme = match (choice.is_ember(), dark) {
                (true, true) => "ember-dark",
                (true, false) => "ember-light",
                (false, true) => "dark",
                (false, false) => "light",
            };
            let _ = root.set_attribute("data-likes-theme", scheme);
        }
        let tabs = (s.compact && !s.first_run()).then(|| Tabs {
            bar: TabBar::new(window),
            current: s.nav_page(),
            dark,
            choice,
            lang: i18n::current(),
        });
        if named.replace(Some(i18n::current())) != Some(i18n::current()) {
            name_page();
        }
        if shown.replace(tabs) != tabs {
            show_tabs(&tabs_spec(tabs));
        }
        publish(s, y, max);
    };
    entity.update(cx, |s, _| s.browser_frame = Some(Rc::new(frame)));
    let shell = entity.downgrade();
    let mut open_window = window.clone();
    let open = Closure::<dyn FnMut(usize)>::new(move |tab: usize| {
        let _ = shell.update_in(&mut open_window, |s, _, cx| {
            if let Some((page, ..)) = NAV.get(tab) {
                s.page = *page;
                cx.notify();
            }
        });
    });
    let shell = entity.downgrade();
    let change = Closure::<dyn FnMut(String, String, String, f32)>::new(
        move |page: String, layer: String, value: String, y: f32| {
            let _ = shell.update_in(&mut window, |s, _, cx| {
                if !page.is_empty() {
                    restore(s, &page, &layer, &value);
                }
                s.browser_scroll(y);
                cx.notify();
            });
        },
    );
    install_navigation(change.as_ref().unchecked_ref(), open.as_ref().unchecked_ref());
    change.forget();
    open.forget();
}
