//! Draws a service's badge and sign from its [`likes_core::service::Look`].

use gpui_kit::*;
use likes_core::model::Platform;
use likes_core::service::Look;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// The logo as a vector image, made once: the renderer caches it by identity.
fn logo(look: &Look) -> Arc<Image> {
    thread_local! {
        static LOGOS: RefCell<HashMap<*const u8, Arc<Image>>> = RefCell::default();
    }
    LOGOS.with_borrow_mut(|logos| {
        let new = || Arc::new(Image::from_bytes(ImageFormat::Svg, look.logo.to_vec()));
        // by the bytes, not the service: a new version of a plugin may have another logo
        logos.entry(look.logo.as_ptr()).or_insert_with(new).clone()
    })
}

/// The logo in one quiet color, for the cards of the library.
pub fn sign(pl: Platform, color: Hsla) -> Img {
    thread_local! {
        static SIGNS: RefCell<HashMap<(*const u8, u32), Arc<Image>>> = RefCell::default();
    }
    let look = &pl.service().look;
    let size = look.sign;
    let color = u32::from(Rgba::from(color)) >> 8;
    let image = SIGNS.with_borrow_mut(|signs| {
        let new = || {
            // drawn at its own size: a large image scaled down this much gets ragged
            let svg = String::from_utf8_lossy(look.logo)
                .replace("#fff", &format!("#{color:06x}"))
                .replace("\"256\"", &format!("\"{size}\""));
            Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
        };
        signs.entry((look.logo.as_ptr(), color)).or_insert_with(new).clone()
    });
    img(image).size(px(size)).flex_none()
}

/// The service's logo on its color.
pub fn badge(pl: Platform, size: f32) -> Div {
    badge_of(&pl.service().look, size)
}

pub fn badge_of(look: &Look, size: f32) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(10.))
        .bg(rgb(look.color))
        .border_1()
        .border_color(hsla(0., 0., 1., 0.12))
        .flex()
        .items_center()
        .justify_center()
        .child(img(logo(look)).size(px(size * look.scale)).flex_none())
}
