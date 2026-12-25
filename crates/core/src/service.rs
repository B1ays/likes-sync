//! What the program knows about each service, in one place. A new service needs an
//! entry here, a provider (`likes-providers`) and a look (`likes-gui`, brand.rs);
//! the compiler points at the matches that lack it.

use crate::msg;
use std::collections::BTreeMap;

use crate::i18n::Msg;
use crate::links;
use crate::model::{AuthMode, Platform, Source};

#[derive(Debug)]
pub struct Service {
    /// Name in the database, settings files, the API and file names: never change it.
    pub key: &'static str,
    pub title: &'static str,
    pub site: &'static str,
    /// What stands before an account name; empty when the service gives a display name.
    pub name_prefix: &'static str,
    pub feeds: &'static [Source],
    /// Ways to sign in, the usual one first. Their [`SignIn::mode`]s differ.
    pub sign_in: &'static [SignIn],
}

#[derive(Debug)]
pub enum SignIn {
    /// The site's own session: from the sign-in window, or cookies pasted from a browser.
    Site(SiteLogin),
    /// The official API with an app the user registers.
    OAuth(OAuthLogin),
    /// The official API with a password made for this program.
    AppPassword,
}

#[derive(Debug)]
pub struct SiteLogin {
    /// The page the sign-in window opens.
    pub login_url: &'static str,
    /// The address whose cookies make up the session.
    pub cookie_url: &'static str,
    /// The window waits for these cookies, the paste form and the API ask for them.
    pub cookies: &'static [&'static str],
    pub optional_cookies: &'static [&'static str],
    /// Set when the site gives the session cookie to visitors too.
    pub account_cookie: Option<AccountCookie>,
    /// Checks a one-time sign-in link from the service's email and returns it normalized.
    pub mail_link: Option<fn(&str) -> Option<String>>,
}

#[derive(Debug)]
pub struct AccountCookie {
    pub name: &'static str,
    /// Tells a signed-in account's value from a visitor's.
    pub is_account: fn(&str) -> bool,
    /// How to recognize the right value, for the user.
    pub hint: Msg,
}

#[derive(Debug)]
pub struct OAuthLogin {
    /// Must match the registered address exactly, including the loopback host.
    pub redirect_uri: &'static str,
    /// The app has a secret besides its id; it is typed at each sign-in.
    pub with_secret: bool,
    /// Works on a server too: the user pastes the address the browser ended up at.
    pub on_server: bool,
}

impl SignIn {
    /// How the settings, the stored credentials and the API name it. An app password
    /// counts as the official API there.
    pub fn mode(&self) -> AuthMode {
        match self {
            SignIn::Site(_) => AuthMode::Cookie,
            SignIn::OAuth(_) | SignIn::AppPassword => AuthMode::OAuth,
        }
    }
}

impl SiteLogin {
    /// The cookies belong to a signed-in account.
    pub fn signed_in(&self, jar: &BTreeMap<String, String>) -> bool {
        let required = if self.cookie_url == "https://photos.google.com/" {
            // Wait for a real account session, not the visitor's cookies.
            ["SID", "OSID", "__Secure-OSID"]
                .iter()
                .any(|k| jar.get(*k).is_some_and(|v| !v.is_empty()))
        } else {
            self.cookies.iter().all(|k| jar.get(*k).is_some_and(|v| !v.is_empty()))
        };
        required && self.visitor(jar).is_none()
    }

    /// The cookie that shows a visitor's session, if it is one.
    pub fn visitor(&self, jar: &BTreeMap<String, String>) -> Option<&AccountCookie> {
        self.account_cookie.as_ref().filter(|c| jar.get(c.name).is_some_and(|v| !(c.is_account)(v)))
    }
}

const LOOPBACK: &str = "http://127.0.0.1:65010/callback";

static REDDIT: Service = Service {
    key: "reddit",
    title: "Reddit",
    site: "reddit.com",
    name_prefix: "u/",
    feeds: &[Source::RedditUpvoted, Source::RedditSaved],
    sign_in: &[
        SignIn::Site(SiteLogin {
            login_url: "https://www.reddit.com/login/",
            cookie_url: "https://www.reddit.com/",
            cookies: &["reddit_session"],
            optional_cookies: &[],
            account_cookie: None,
            mail_link: Some(links::reddit_magic_link),
        }),
        SignIn::OAuth(OAuthLogin { redirect_uri: LOOPBACK, with_secret: false, on_server: false }),
    ],
};

static X: Service = Service {
    key: "x",
    title: "X",
    site: "x.com",
    name_prefix: "@",
    feeds: &[Source::XLikes, Source::XBookmarks],
    sign_in: &[
        SignIn::Site(SiteLogin {
            login_url: "https://x.com/i/flow/login",
            cookie_url: "https://x.com/",
            // twid carries the account number that the likes request needs
            cookies: &["auth_token", "ct0", "twid"],
            optional_cookies: &[],
            account_cookie: None,
            mail_link: None,
        }),
        SignIn::OAuth(OAuthLogin { redirect_uri: LOOPBACK, with_secret: false, on_server: false }),
    ],
};

static TUMBLR: Service = Service {
    key: "tumblr",
    title: "Tumblr",
    site: "tumblr.com",
    name_prefix: "@",
    feeds: &[Source::TumblrLikes],
    sign_in: &[SignIn::OAuth(OAuthLogin {
        redirect_uri: "http://localhost:65010/callback",
        with_secret: true,
        on_server: true,
    })],
};

static BLUESKY: Service = Service {
    key: "bluesky",
    title: "Bluesky",
    site: "bsky.app",
    name_prefix: "@",
    feeds: &[Source::BlueskyLikes, Source::BlueskyBookmarks],
    sign_in: &[SignIn::AppPassword],
};

static PIXIV: Service = Service {
    key: "pixiv",
    title: "Pixiv",
    site: "pixiv.net",
    name_prefix: "",
    feeds: &[Source::PixivBookmarks, Source::PixivPrivateBookmarks],
    sign_in: &[SignIn::Site(SiteLogin {
        login_url: "https://accounts.pixiv.net/login?return_to=https%3A%2F%2Fwww.pixiv.net%2F",
        cookie_url: "https://www.pixiv.net/",
        cookies: &["PHPSESSID"],
        optional_cookies: &[],
        account_cookie: Some(AccountCookie {
            name: "PHPSESSID",
            is_account: |v| links::pixiv_user_id(v).is_some(),
            hint: msg!(service.pixiv_cookie_hint),
        }),
        mail_link: None,
    })],
};

static GOOGLE_PHOTOS: Service = Service {
    key: "google_photos",
    title: "Google Photos",
    site: "photos.google.com",
    name_prefix: "",
    feeds: &[Source::GooglePhotosLibrary],
    sign_in: &[SignIn::Site(SiteLogin {
        login_url: "https://photos.google.com/",
        cookie_url: "https://photos.google.com/",
        // A session captured from photos.google.com needs service-specific cookies
        // as well as the general Google ones. Do not prescribe a list to the user.
        cookies: &[],
        optional_cookies: &[],
        account_cookie: None,
        mail_link: None,
    })],
};

impl Platform {
    pub const ALL: [Platform; 6] = [
        Platform::Reddit,
        Platform::X,
        Platform::Tumblr,
        Platform::Bluesky,
        Platform::Pixiv,
        Platform::GooglePhotos,
    ];

    pub fn service(self) -> &'static Service {
        match self {
            Platform::Reddit => &REDDIT,
            Platform::X => &X,
            Platform::Tumblr => &TUMBLR,
            Platform::Bluesky => &BLUESKY,
            Platform::Pixiv => &PIXIV,
            Platform::GooglePhotos => &GOOGLE_PHOTOS,
        }
    }

    pub fn as_str(self) -> &'static str {
        self.service().key
    }

    pub fn parse(s: &str) -> Option<Self> {
        Platform::ALL.into_iter().find(|p| p.as_str() == s)
    }

    pub fn title(self) -> &'static str {
        self.service().title
    }

    pub fn sources(self) -> &'static [Source] {
        self.service().feeds
    }

    /// Sign-in with the site's session, if the service has it.
    pub fn site_login(self) -> Option<&'static SiteLogin> {
        self.service()
            .sign_in
            .iter()
            .find_map(|m| if let SignIn::Site(s) = m { Some(s) } else { None })
    }

    /// Sign-in with the user's own registered app, if the service has it.
    pub fn oauth_login(self) -> Option<&'static OAuthLogin> {
        self.service()
            .sign_in
            .iter()
            .find_map(|m| if let SignIn::OAuth(o) = m { Some(o) } else { None })
    }

    /// The account name as the service writes it.
    pub fn account_name(self, name: &str) -> String {
        format!("{}{name}", self.service().name_prefix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_consistent() {
        for p in Platform::ALL {
            let s = p.service();
            assert_eq!(Platform::parse(s.key), Some(p));
            assert_eq!(
                serde_json::to_value(p).unwrap(),
                s.key,
                "the API and the database use one name"
            );
            let feeds: Vec<Source> =
                Source::ALL.into_iter().filter(|f| f.platform() == p).collect();
            assert_eq!(s.feeds, feeds, "{}", s.title);
            assert!(!s.sign_in.is_empty());
            for (i, m) in s.sign_in.iter().enumerate() {
                assert!(
                    s.sign_in[..i].iter().all(|other| other.mode() != m.mode()),
                    "{}: two ways share a mode",
                    s.title
                );
            }
        }
        for f in Source::ALL {
            assert_eq!(serde_json::to_value(f).unwrap(), f.as_str());
        }
    }

    #[test]
    fn a_visitor_is_not_signed_in() {
        let site = Platform::Pixiv.site_login().unwrap();
        let jar = |v: &str| BTreeMap::from([("PHPSESSID".to_string(), v.to_string())]);
        assert!(site.signed_in(&jar("12345_abc")));
        assert!(!site.signed_in(&jar("abcdef")) && site.visitor(&jar("abcdef")).is_some());
        assert!(!site.signed_in(&BTreeMap::new()) && site.visitor(&BTreeMap::new()).is_none());
    }
}
