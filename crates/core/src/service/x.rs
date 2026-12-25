use super::*;
use crate::msg;

pub(super) static SERVICE: Service = Service {
    key: "x",
    title: "X",
    site: "x.com",
    name_prefix: "@",
    community_prefix: "",
    link_base: "",
    feeds: &[
        Feed { source: Source::X_LIKES, title: msg!(feeds.likes) },
        Feed { source: Source::X_BOOKMARKS, title: msg!(feeds.bookmarks) },
    ],
    sign_in: &[
        SignIn::Site(SiteLogin {
            note: msg!(brand.x_site),
            login_url: "https://x.com/i/flow/login",
            cookie_url: "https://x.com/",
            // twid carries the account number that the likes request needs
            cookies: &["auth_token", "ct0", "twid"],
            optional_cookies: &[],
            account_cookie: None,
            mail_link: None,
        }),
        SignIn::OAuth(OAuthLogin {
            note: msg!(brand.x_api),
            authorize_url: "https://x.com/i/oauth2/authorize",
            redirect_uri: LOOPBACK,
            with_secret: false,
            on_server: false,
        }),
    ],
    look: Look {
        logo: include_bytes!("../../assets/brands/x.svg"),
        color: 0x000000,
        scale: 0.5,
        sign: 11.,
    },
    feeds_of: msg!(brand.x_feeds),
    feeds_line: msg!(onboarding.x),
    nsfw: msg!(brand.x_nsfw),
    skipped: None,
};
