//! What the program knows about each service: one module per service, in this folder.
//! What the program does with a service (signing in, reading feeds, getting files)
//! is in `likes-providers`, which has a module of the same name. A new service needs
//! both, and an entry in the two lists ([`BUILT_IN`] here, the connectors there).
//! The services of plugins come from their [`manifest`]s.

mod bluesky;
mod local;
pub mod manifest;
mod pixiv;
mod reddit;
mod tumblr;
mod x;

pub use bluesky::is_bluesky_app_password;
pub use pixiv::pixiv_user_id;
pub use reddit::reddit_magic_link;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{PoisonError, RwLock, RwLockReadGuard};

use regex_lite::Regex;

use crate::i18n::Msg;
use crate::model::{AuthMode, Platform, Source};
use crate::msg;

#[derive(Debug)]
pub struct Service {
    /// Name in the database, settings files, the API and file names: never change it.
    pub key: &'static str,
    pub title: &'static str,
    pub site: &'static str,
    /// What stands before an account name; empty when the service gives a display name.
    pub name_prefix: &'static str,
    /// What stands before the name of a community posts come from, e.g. "r/".
    pub community_prefix: &'static str,
    /// What a link to a post that has no host is relative to; empty: links are whole.
    pub link_base: &'static str,
    pub feeds: &'static [Feed],
    /// Ways to sign in, the usual one first. Their [`SignIn::mode`]s differ.
    pub sign_in: &'static [SignIn],
    pub look: Look,
    /// "Download of …"
    pub feeds_of: Msg,
    /// The feeds, as the first-run steps list them.
    pub feeds_line: Msg,
    /// What counts as 18+ here.
    pub nsfw: Msg,
    /// What is skipped, under the feeds.
    pub skipped: Option<Msg>,
}

#[derive(Debug)]
pub struct Feed {
    pub source: Source,
    pub title: Msg,
}

/// The built-in services, in the order they are listed everywhere. Their keys and those
/// of their feeds differ.
static BUILT_IN: &[&Service] =
    &[&reddit::SERVICE, &x::SERVICE, &tumblr::SERVICE, &bluesky::SERVICE, &pixiv::SERVICE];

/// Stands in for a service nothing is known about.
pub fn unknown() -> &'static Service {
    &UNKNOWN
}

/// What plugins add to the built-in services.
#[derive(Default)]
struct Added {
    on: Vec<&'static Service>,
    /// Switched off: only their names and looks are used, for the files they brought.
    off: Vec<&'static Service>,
    /// Names of services that cannot be shown otherwise: removed, or not working.
    gone: Vec<(Platform, &'static str)>,
}

static ADDED: RwLock<Added> =
    RwLock::new(Added { on: Vec::new(), off: Vec::new(), gone: Vec::new() });

fn added() -> RwLockReadGuard<'static, Added> {
    ADDED.read().unwrap_or_else(PoisonError::into_inner)
}

/// Puts these services after the built-in ones, in place of those there were. Call it
/// before the settings are read: they take their defaults from the services.
pub fn set_added(
    on: Vec<&'static Service>,
    off: Vec<&'static Service>,
    gone: Vec<(Platform, &'static str)>,
) {
    *ADDED.write().unwrap_or_else(PoisonError::into_inner) = Added { on, off, gone };
}

fn all() -> impl Iterator<Item = &'static Service> {
    let on = added().on.clone();
    BUILT_IN.iter().copied().chain(on)
}

/// The names the program itself uses.
fn is_built_in(platform: &str) -> bool {
    BUILT_IN.iter().any(|s| s.key == platform) || platform == local::SERVICE.key
}

/// Stands for a service whose files are kept but which the program no longer has.
static UNKNOWN: Service = Service {
    key: "",
    title: "",
    site: "",
    name_prefix: "",
    community_prefix: "",
    link_base: "",
    feeds: &[],
    sign_in: &[],
    look: Look { logo: NO_LOGO, color: 0x6B7280, scale: 0.56, sign: 14. },
    feeds_of: msg!(brand.other_feeds),
    feeds_line: msg!(brand.other_feeds),
    nsfw: msg!(brand.other_feeds),
    skipped: None,
};

/// A piece of a puzzle (Lucide).
const NO_LOGO: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z"/></svg>"##;

/// The badge of a service.
#[derive(Debug)]
pub struct Look {
    /// An SVG, white on transparent, 256 wide.
    pub logo: &'static [u8],
    pub color: u32,
    /// The logo's share of the badge.
    pub scale: f32,
    /// Side of the plain one-colour sign, so that all of them look equally large.
    pub sign: f32,
}

#[derive(Debug)]
pub enum SignIn {
    /// The site's own session: from the sign-in window, or cookies pasted from a browser.
    Site(SiteLogin),
    /// The official API with an app the user registers.
    OAuth(OAuthLogin),
    /// The official API with a password made for this program.
    AppPassword(AppPasswordLogin),
}

#[derive(Debug)]
pub struct SiteLogin {
    /// What the page says about this way.
    pub note: Msg,
    /// The page the sign-in window opens.
    pub login_url: &'static str,
    /// The address whose cookies make up the session.
    pub cookie_url: &'static str,
    /// The window waits for these cookies, the paste form and the API ask for them.
    /// "host/NAME" is a cookie of another host of the service.
    pub cookies: &'static [&'static str],
    /// Taken along when they are there, named the same way.
    pub optional_cookies: &'static [&'static str],
    /// Set when the site gives the session cookie to visitors too.
    pub account_cookie: Option<AccountCookie>,
    /// Set when the service emails one-time sign-in links.
    pub mail_link: Option<MailLink>,
}

/// A one-time sign-in link from the service's email.
#[derive(Debug)]
pub struct MailLink {
    /// Checks the pasted link and returns it normalized.
    pub check: fn(&str) -> Option<String>,
    pub placeholder: &'static str,
    /// What the form says, and what it says when the input is not such a link.
    pub note: Msg,
    pub needed: Msg,
}

#[derive(Debug)]
pub struct AccountCookie {
    pub name: &'static str,
    /// Tells a signed-in account's value from a visitor's.
    pub is_account: Check,
    /// How to recognize the right value, for the user.
    pub hint: Msg,
}

#[derive(Debug)]
pub struct OAuthLogin {
    /// What the page says about this way.
    pub note: Msg,
    /// The page that asks the user to allow access.
    pub authorize_url: &'static str,
    /// Must match the registered address exactly, including the loopback host.
    pub redirect_uri: &'static str,
    /// The app has a secret besides its id; it is typed at each sign-in.
    pub with_secret: bool,
    /// Works on a server too: the user pastes the address the browser ended up at.
    pub on_server: bool,
}

#[derive(Debug)]
pub struct AppPasswordLogin {
    /// What the page says about this way.
    pub note: Msg,
    /// Where to make the password, step by step, and the button that goes there.
    pub steps: Msg,
    pub create_url: &'static str,
    pub create_label: Msg,
    pub name_placeholder: &'static str,
    pub password_placeholder: &'static str,
    /// Tells such a password from the account's main one, which must not leave the form.
    pub looks_right: Check,
    pub wrong: Msg,
}

/// Whether a value has the right form.
#[derive(Debug)]
pub enum Check {
    Code(fn(&str) -> bool),
    Pattern(Regex),
}

impl Check {
    pub fn passes(&self, value: &str) -> bool {
        match self {
            Check::Code(f) => f(value),
            Check::Pattern(p) => p.is_match(value),
        }
    }
}

impl SignIn {
    /// How the settings, the stored credentials and the API name it. An app password
    /// counts as the official API there.
    pub fn mode(&self) -> AuthMode {
        match self {
            SignIn::Site(_) => AuthMode::Cookie,
            SignIn::OAuth(_) | SignIn::AppPassword(_) => AuthMode::OAuth,
        }
    }

    /// What the page says about this way.
    pub fn note(&self) -> Msg {
        match self {
            SignIn::Site(s) => s.note,
            SignIn::OAuth(o) => o.note,
            SignIn::AppPassword(a) => a.note,
        }
    }
}

impl SiteLogin {
    /// The other hosts whose cookies belong to the session.
    pub fn other_hosts(&self) -> BTreeSet<&'static str> {
        self.declared().filter_map(|c| Some(c.split_once('/')?.0)).collect()
    }

    /// The complete allowlist for a plugin's own sign-in window. Nothing from a
    /// browser profile outside Likes Sync participates in sign-in.
    fn declared(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.required().chain(self.optional_cookies.iter().copied())
    }

    /// The window, the manual form and the server must agree about markers
    /// that are declared separately from the other required names.
    pub fn required(&self) -> impl Iterator<Item = &'static str> + Clone + '_ {
        self.cookies.iter().copied().chain(
            self.account_cookie.as_ref().map(|a| a.name).filter(|k| !self.cookies.contains(k)),
        )
    }

    pub fn restrict_session(&self, jar: &mut BTreeMap<String, String>) {
        jar.retain(|name, value| !value.is_empty() && self.declared().any(|k| k == name));
    }

    /// An extra origin can require an action (e.g. opening a picture).
    /// Only show this hint after the main site is ready.
    pub fn waiting_host(&self, jar: &BTreeMap<String, String>) -> Option<&'static str> {
        let needed = self.required();
        let missing = |key: &str| jar.get(key).is_none_or(String::is_empty);
        if self.visitor(jar).is_some()
            || needed.clone().any(|key| !key.contains('/') && missing(key))
        {
            return None;
        }
        needed.filter(|key| missing(key)).find_map(|key| Some(key.split_once('/')?.0))
    }

    /// The cookies belong to a signed-in account.
    pub fn signed_in(&self, jar: &BTreeMap<String, String>) -> bool {
        self.required().all(|k| jar.get(k).is_some_and(|v| !v.is_empty()))
            && self.visitor(jar).is_none()
    }

    /// The cookie that shows a visitor's session, if it is one.
    pub fn visitor(&self, jar: &BTreeMap<String, String>) -> Option<&AccountCookie> {
        self.account_cookie
            .as_ref()
            .filter(|c| jar.get(c.name).is_some_and(|v| !c.is_account.passes(v)))
    }
}

const LOOPBACK: &str = "http://127.0.0.1:65010/callback";

impl Platform {
    /// The services the program has.
    pub fn all() -> impl Iterator<Item = Platform> {
        all().map(|s| Platform::stored(s.key).expect("a service's key is a name"))
    }

    /// The service of this name, if the program has it.
    pub fn parse(s: &str) -> Option<Self> {
        Platform::stored(s).filter(Platform::is_known)
    }

    pub fn is_known(&self) -> bool {
        all().any(|s| s.key == self.as_str())
    }

    /// The service, also when its plugin is switched off.
    fn described(&self) -> Option<&'static Service> {
        if *self == Platform::LOCAL {
            return Some(&local::SERVICE);
        }
        let is_it = |s: &&'static Service| s.key == self.as_str();
        all().find(is_it).or_else(|| added().off.iter().copied().find(is_it))
    }

    pub fn service(self) -> &'static Service {
        self.described().unwrap_or(&UNKNOWN)
    }

    /// Whether it is there because of a plugin.
    pub fn is_plugin(&self) -> bool {
        !is_built_in(self.as_str())
    }

    /// The service's title; its name when nothing better is known.
    pub fn title(&self) -> &str {
        if *self == Platform::LOCAL {
            return crate::t!(local.title);
        }
        let gone = || added().gone.iter().find(|g| g.0 == *self).map(|g| g.1);
        self.described().map(|s| s.title).or_else(gone).unwrap_or(self.as_str())
    }

    pub fn sources(self) -> impl Iterator<Item = Source> {
        self.service().feeds.iter().map(|f| f.source)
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

    /// Sign-in with a password made for this program, if the service has it.
    pub fn app_password_login(self) -> Option<&'static AppPasswordLogin> {
        self.service()
            .sign_in
            .iter()
            .find_map(|m| if let SignIn::AppPassword(a) = m { Some(a) } else { None })
    }

    /// The account name as the service writes it.
    pub fn account_name(self, name: &str) -> String {
        format!("{}{name}", self.service().name_prefix)
    }
}

impl Source {
    /// The feeds of all the services.
    pub fn all() -> impl Iterator<Item = Source> {
        all().flat_map(|s| s.feeds.iter().map(|f| f.source))
    }

    /// The feed of this name, if the program has it.
    pub fn parse(s: &str) -> Option<Self> {
        Source::stored(s).filter(|f| f.feed().is_some())
    }

    /// The service the feed belongs to, if the program has it.
    pub fn platform(&self) -> Option<Platform> {
        Platform::all().find(|p| p.sources().any(|s| s == *self))
    }

    fn feed(&self) -> Option<&'static Feed> {
        all().flat_map(|s| s.feeds).find(|f| f.source == *self)
    }

    /// The feed's title; its name when the program no longer has it.
    pub fn title(&self) -> &str {
        let off = || {
            let off = added().off.clone();
            off.into_iter().flat_map(|s| s.feeds).find(|f| f.source == *self)
        };
        let local = || local::SERVICE.feeds.iter().find(|f| f.source == *self);
        match self.feed().or_else(off).or_else(local) {
            Some(f) => f.title.get(),
            None => self.as_str(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_consistent() {
        let mut names = std::collections::BTreeSet::new();
        for p in Platform::all() {
            let s = p.service();
            assert_eq!(Platform::parse(s.key), Some(p));
            assert_eq!(
                serde_json::to_value(p).unwrap(),
                s.key,
                "the API and the database use one name"
            );
            assert!(names.insert(s.key), "{}", s.title);
            for f in s.feeds {
                assert!(
                    names.insert(f.source.as_str().to_string().leak()),
                    "{}: a name is taken",
                    s.title
                );
                assert_eq!(serde_json::to_value(f.source).unwrap(), f.source.as_str());
                assert!(!f.title.get().is_empty());
            }
            assert!(!s.sign_in.is_empty());
            for (i, m) in s.sign_in.iter().enumerate() {
                assert!(
                    s.sign_in[..i].iter().all(|other| other.mode() != m.mode()),
                    "{}: two ways share a mode",
                    s.title
                );
                assert!(!m.note().get().is_empty(), "{}", s.title);
            }
        }
    }

    /// The names are in databases and settings files: they never change.
    #[test]
    fn the_names_stay() {
        let platforms: Vec<String> = Platform::all().map(|p| p.as_str().into()).collect();
        assert_eq!(platforms, ["reddit", "x", "tumblr", "bluesky", "pixiv"]);
        let feeds: Vec<String> = Source::all().map(|s| s.as_str().into()).collect();
        assert_eq!(
            feeds,
            [
                "reddit_upvoted",
                "reddit_saved",
                "x_likes",
                "x_bookmarks",
                "tumblr_likes",
                "bluesky_likes",
                "bluesky_bookmarks",
                "pixiv_bookmarks",
                "pixiv_private_bookmarks"
            ]
        );
    }

    #[test]
    fn a_removed_service_keeps_its_name() {
        let gone = Platform::stored("somewhere").unwrap();
        assert!(!gone.is_known() && Platform::parse("somewhere").is_none());
        assert_eq!(gone.title(), "somewhere");
        assert_eq!(gone.sources().count(), 0);
        assert_eq!(Source::stored("somewhere_likes").unwrap().title(), "somewhere_likes");
    }

    #[test]
    fn a_visitor_is_not_signed_in() {
        let site = Platform::PIXIV.site_login().unwrap();
        let jar = |v: &str| BTreeMap::from([("PHPSESSID".to_string(), v.to_string())]);
        assert!(site.signed_in(&jar("12345_abc")));
        assert!(!site.signed_in(&jar("abcdef")) && site.visitor(&jar("abcdef")).is_some());
        assert!(!site.signed_in(&BTreeMap::new()) && site.visitor(&BTreeMap::new()).is_none());
    }
}
