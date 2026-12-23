//! How each service looks and what its page says. The facts (feeds, cookies, ways
//! to sign in) are in `likes_core::service`.

use gpui_kit::*;
use likes_core::model::{AuthMode, Platform};
use std::collections::HashMap;
use std::sync::Arc;

pub struct Brand {
    /// Simple Icons, white on transparent.
    logo: &'static [u8],
    color: u32,
    /// The logo's share of the badge.
    scale: f32,
    /// "Download of …"
    pub feeds: &'static str,
    /// What counts as 18+ here.
    pub nsfw: &'static str,
    /// What is skipped, under the feeds.
    pub skipped: Option<&'static str>,
    /// How to sign in: through the site, through the official API.
    site_note: &'static str,
    api_note: &'static str,
}

impl Brand {
    pub fn sign_in_note(&self, mode: AuthMode) -> &'static str {
        match mode {
            AuthMode::Cookie => self.site_note,
            AuthMode::OAuth => self.api_note,
        }
    }
}

static REDDIT: Brand = Brand {
    logo: include_bytes!("../../assets/brands/reddit.svg"),
    color: 0xFF4500,
    scale: 0.62,
    feeds: "голосов и сохранённых постов",
    nsfw: "Посты с отметкой NSFW",
    skipped: None,
    site_note: "Вход в окне Reddit, как в браузере. Подходит для большинства пользователей.",
    api_note: "Нужно ваше приложение Reddit с типом «installed app». Вход откроется в браузере.",
};

static X: Brand = Brand {
    logo: include_bytes!("../../assets/brands/x.svg"),
    color: 0x000000,
    scale: 0.5,
    feeds: "лайков и закладок",
    nsfw: "Твиты, отмеченные как чувствительный контент",
    skipped: None,
    site_note: "Вход в окне X, как в браузере. Подходит для большинства пользователей.",
    api_note: "Нужен ваш аккаунт разработчика X с платным тарифом. Вход откроется в браузере.",
};

static TUMBLR: Brand = Brand {
    logo: include_bytes!("../../assets/brands/tumblr.svg"),
    color: 0x36465D,
    scale: 0.56,
    feeds: "лайков",
    nsfw: "Посты с отметкой для взрослых",
    skipped: None,
    site_note: "",
    api_note: "Зарегистрируйте приложение на www.tumblr.com/oauth/apps и укажите адрес возврата OAuth 2. Введите ключи и нажмите «Войти».",
};

static BLUESKY: Brand = Brand {
    logo: include_bytes!("../../assets/brands/bluesky.svg"),
    color: 0x1185FE,
    scale: 0.58,
    feeds: "лайков и закладок",
    nsfw: "Посты с меткой для взрослых",
    skipped: None,
    site_note: "",
    api_note: "Вход по имени пользователя и паролю приложения. Основной пароль от аккаунта не нужен, а доступ можно отозвать в любой момент.",
};

static PIXIV: Brand = Brand {
    logo: include_bytes!("../../assets/brands/pixiv.svg"),
    color: 0x0096FA,
    scale: 0.77,
    feeds: "закладок",
    nsfw: "Работы с отметкой R-18 и R-18G",
    skipped: Some("Скачиваются иллюстрации, все страницы. Манга и анимации пропускаются."),
    site_note: "Вход в окне Pixiv, как в браузере. Официального API для программ у Pixiv нет.",
    api_note: "",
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
