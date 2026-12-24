//! How each service looks and what its page says. The facts (feeds, cookies, ways
//! to sign in) are in `likes_core::service`.

use gpui_kit::*;
use likes_core::i18n::Msg;
use likes_core::model::{AuthMode, Platform};
use likes_core::msg;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

pub struct Brand {
    /// Simple Icons, white on transparent.
    logo: &'static [u8],
    color: u32,
    /// The logo's share of the badge.
    scale: f32,
    /// Side of the plain one-colour sign, so that all of them look equally large.
    sign: f32,
    /// "Download of …"
    pub feeds: Msg,
    /// What counts as 18+ here.
    pub nsfw: Msg,
    /// What is skipped, under the feeds.
    pub skipped: Option<Msg>,
    /// How to sign in: through the site, through the official API.
    site_note: Option<Msg>,
    api_note: Option<Msg>,
}

impl Brand {
    pub fn sign_in_note(&self, mode: AuthMode) -> &'static str {
        let note = match mode {
            AuthMode::Cookie => self.site_note,
            AuthMode::OAuth => self.api_note,
        };
        note.map_or("", Msg::get)
    }
}

static REDDIT: Brand = Brand {
    logo: include_bytes!("../../assets/brands/reddit.svg"),
    color: 0xFF4500,
    scale: 0.62,
    sign: 13.,
    feeds: msg!(brand.reddit_feeds),
    nsfw: msg!(brand.reddit_nsfw),
    skipped: None,
    site_note: Some(msg!(brand.reddit_site)),
    api_note: Some(msg!(brand.reddit_api)),
};

static X: Brand = Brand {
    logo: include_bytes!("../../assets/brands/x.svg"),
    color: 0x000000,
    scale: 0.5,
    sign: 11.,
    feeds: msg!(brand.x_feeds),
    nsfw: msg!(brand.x_nsfw),
    skipped: None,
    site_note: Some(msg!(brand.x_site)),
    api_note: Some(msg!(brand.x_api)),
};

static TUMBLR: Brand = Brand {
    logo: include_bytes!("../../assets/brands/tumblr.svg"),
    color: 0x36465D,
    scale: 0.56,
    sign: 12.,
    feeds: msg!(brand.tumblr_feeds),
    nsfw: msg!(brand.tumblr_nsfw),
    skipped: None,
    site_note: None,
    api_note: Some(msg!(brand.tumblr_api)),
};

static BLUESKY: Brand = Brand {
    logo: include_bytes!("../../assets/brands/bluesky.svg"),
    color: 0x1185FE,
    scale: 0.58,
    sign: 13.,
    feeds: msg!(brand.x_feeds),
    nsfw: msg!(brand.bluesky_nsfw),
    skipped: None,
    site_note: None,
    api_note: Some(msg!(brand.bluesky_api)),
};

static PIXIV: Brand = Brand {
    logo: include_bytes!("../../assets/brands/pixiv.svg"),
    color: 0x0096FA,
    scale: 0.436,
    sign: 12.,
    feeds: msg!(brand.pixiv_feeds),
    nsfw: msg!(brand.pixiv_nsfw),
    skipped: Some(msg!(brand.pixiv_skipped)),
    site_note: Some(msg!(brand.pixiv_site)),
    api_note: None,
};

pub fn brand(pl: Platform) -> &'static Brand {
    match pl {
        Platform::Reddit => &REDDIT,
        Platform::X => &X,
        Platform::Tumblr => &TUMBLR,
        Platform::Bluesky => &BLUESKY,
        Platform::Pixiv => &PIXIV,
    }
}

/// The logo as a vector image, made once: the renderer caches it by identity.
fn logo(pl: Platform) -> Arc<Image> {
    thread_local! {
        static LOGOS: HashMap<Platform, Arc<Image>> =
            Platform::ALL.into_iter().map(|p| (p, Arc::new(Image::from_bytes(ImageFormat::Svg, brand(p).logo.to_vec())))).collect();
    }
    LOGOS.with(|l| l[&pl].clone())
}

/// The logo in one quiet color, for the cards of the library.
pub fn sign(pl: Platform, color: Hsla) -> Img {
    thread_local! {
        static SIGNS: RefCell<HashMap<(Platform, u32), Arc<Image>>> = RefCell::default();
    }
    let size = brand(pl).sign;
    let color = u32::from(Rgba::from(color)) >> 8;
    let image = SIGNS.with_borrow_mut(|signs| {
        let new = || {
            // drawn at its own size: a large image scaled down this much gets ragged
            let svg = String::from_utf8_lossy(brand(pl).logo)
                .replace("#fff", &format!("#{color:06x}"))
                .replace("\"256\"", &format!("\"{size}\""));
            Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
        };
        signs.entry((pl, color)).or_insert_with(new).clone()
    });
    img(image).size(px(size)).flex_none()
}

/// The service's logo on its color.
pub fn badge(pl: Platform, size: f32) -> Div {
    let b = brand(pl);
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(10.))
        .bg(rgb(b.color))
        .border_1()
        .border_color(hsla(0., 0., 1., 0.12))
        .flex()
        .items_center()
        .justify_center()
        .child(img(logo(pl)).size(px(size * b.scale)).flex_none())
}

#[cfg(test)]
mod tests {
    use super::brand;
    use likes_core::model::Platform;

    #[test]
    fn every_way_to_sign_in_is_explained() {
        for p in Platform::ALL {
            for way in p.service().sign_in {
                assert!(!brand(p).sign_in_note(way.mode()).is_empty(), "{}", p.title());
            }
        }
    }
}
