use super::*;
use crate::msg;

pub(super) static SERVICE: Service = Service {
    key: "tumblr",
    title: "Tumblr",
    site: "tumblr.com",
    name_prefix: "@",
    community_prefix: "",
    link_base: "",
    feeds: &[Feed { source: Source::TUMBLR_LIKES, title: msg!(feeds.likes) }],
    sign_in: &[SignIn::OAuth(OAuthLogin {
        note: msg!(brand.tumblr_api),
        authorize_url: "https://www.tumblr.com/oauth2/authorize",
        redirect_uri: "http://localhost:65010/callback",
        with_secret: true,
        on_server: true,
    })],
    look: Look {
        logo: include_bytes!("../../assets/brands/tumblr.svg"),
        color: 0x36465D,
        scale: 0.56,
        sign: 12.,
    },
    feeds_of: msg!(brand.tumblr_feeds),
    feeds_line: msg!(onboarding.tumblr),
    nsfw: msg!(brand.tumblr_nsfw),
    skipped: None,
};
