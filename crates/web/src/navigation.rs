//! Browser navigation is driven by the rendered shell, including keyboard actions.
use std::rc::Rc;

use gpui_kit::{App, AsyncWindowContext, Entity};
use likes_core::model::Platform;
use likes_gui::shell::{Page, Shell};
use likes_gui::viewer::Viewer;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = window, js_name = installNavigation)]
    fn install_navigation(change: &js_sys::Function);
    #[wasm_bindgen(js_namespace = window, js_name = navigationFrame)]
    fn frame(page: &str, layer: &str, value: &str, y: f32, max: f32);
    #[wasm_bindgen(js_namespace = window, js_name = libraryFacets)]
    fn library_facets(x: f32, y: f32, width: f32, height: f32, offset: f32, max: f32);
}

fn route(page: Page) -> &'static str {
    match page {
        Page::Overview => "overview",
        Page::Library => "library",
        Page::Accounts => "accounts",
        Page::Service(platform) => platform.as_str(),
        Page::Storage => "storage",
        Page::Settings => "settings",
    }
}

fn publish(s: &Shell, y: f32, max: f32) {
    let page = route(s.page);
    if s.component_dialog {
        return frame(page, "components", "", y, max);
    }
    if s.page == Page::Library {
        if let Some(v) = &s.lib.viewer {
            return frame(page, if v.info && s.compact { "info" } else { "viewer" }, &v.id.to_string(), y, max);
        }
        if s.compact && let Some(tab) = s.lib.sheet {
            return frame(page, "filters", &tab.to_string(), y, max);
        }
        let tags = &s.lib.facets_scroll;
        let b = tags.bounds();
        library_facets(
            b.origin.x.into(), b.origin.y.into(), b.size.width.into(), b.size.height.into(),
            -f32::from(tags.offset().y), if s.compact { 0. } else { tags.max_offset().y.into() },
        );
    }
    frame(page, "", "", y, max);
}

fn restore(s: &mut Shell, page: &str, layer: &str, value: &str) {
    s.component_dialog = layer == "components" && s.status.as_ref().and_then(|st| st.components.as_ref())
        .is_some_and(|c| c.missing().next().is_some());
    s.page = match page {
        "library" => Page::Library,
        "accounts" => Page::Accounts,
        "storage" => Page::Storage,
        "settings" => Page::Settings,
        _ => Platform::parse(page).map(Page::Service).unwrap_or(Page::Overview),
    };
    s.lib.sheet = None;
    if s.page == Page::Library {
        if layer == "filters" && s.compact {
            s.lib.sheet = value.parse().ok().filter(|&i| i < 4);
        }
        if matches!(layer, "viewer" | "info")
            && let Ok(id) = value.parse()
            && s.lib.items.iter().any(|m| m.id == id)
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

pub fn install(entity: &Entity<Shell>, mut window: AsyncWindowContext, cx: &mut App) {
    entity.update(cx, |s, _| s.browser_frame = Some(Rc::new(publish)));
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
    install_navigation(change.as_ref().unchecked_ref());
    change.forget();
}
