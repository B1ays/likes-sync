use super::*;
use crate::msg;

pub(super) static SERVICE: Service = Service {
    key: "pixiv",
    title: "Pixiv",
    site: "pixiv.net",
    name_prefix: "",
    community_prefix: "",
    link_base: "",
    feeds: &[
        Feed { source: Source::PIXIV_BOOKMARKS, title: msg!(feeds.pixiv_bookmarks) },
        Feed {
            source: Source::PIXIV_PRIVATE_BOOKMARKS,
            title: msg!(feeds.pixiv_private_bookmarks),
        },
    ],
    sign_in: &[SignIn::Site(SiteLogin {
        note: msg!(brand.pixiv_site),
        login_url: "https://accounts.pixiv.net/login?return_to=https%3A%2F%2Fwww.pixiv.net%2F",
        cookie_url: "https://www.pixiv.net/",
        cookies: &["PHPSESSID"],
        optional_cookies: &[],
        account_cookie: Some(AccountCookie {
            name: "PHPSESSID",
            is_account: Check::Code(|v| pixiv_user_id(v).is_some()),
            hint: msg!(service.pixiv_cookie_hint),
        }),
        mail_link: None,
    })],
    look: Look {
        logo: include_bytes!("../../assets/brands/pixiv.svg"),
        color: 0x0096FA,
        scale: 0.436,
        sign: 12.,
    },
    feeds_of: msg!(brand.pixiv_feeds),
    feeds_line: msg!(onboarding.pixiv),
    nsfw: msg!(brand.pixiv_nsfw),
    skipped: Some(msg!(brand.pixiv_skipped)),
};

/// The account's number from Pixiv's PHPSESSID cookie ("12345_…"). Pixiv sets the
/// cookie for visitors too, without the number: None = not signed in.
pub fn pixiv_user_id(session: &str) -> Option<&str> {
    let (id, rest) = session.split_once('_')?;
    (!id.is_empty() && !rest.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::pixiv_user_id;

    #[test]
    fn pixiv_sessions() {
        assert_eq!(pixiv_user_id("12345_AbC_d"), Some("12345"));
        for guest in ["", "abcdef0123", "_abc", "12345_", "12345", "12a_bc"] {
            assert_eq!(pixiv_user_id(guest), None, "{guest}");
        }
    }
}
