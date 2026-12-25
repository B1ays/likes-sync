//! `plugin.toml`: what the service of a plugin is, as [`Service`] says it of a built-in
//! one. Read without running the plugin; the browser client gets it as JSON.
//! plugins/example/plugin.toml explains every field.

use std::collections::BTreeMap;
use std::sync::Mutex;

use regex_lite::Regex;
use serde::{Deserialize, Serialize};

use super::*;
use crate::i18n::Lang;

/// The version of plugins/wit/plugin.wit that this program speaks.
pub const API: &str = "0.1";

/// Longest `id` and longest `key` of a feed: together they fit an [`Id`](crate::id::Id).
const NAME: usize = 23;
/// Characters in a text.
const TEXT: usize = 400;
/// An `id` that would be mistaken for a page of the program.
const PAGES: [&str; 6] = ["overview", "library", "accounts", "plugins", "storage", "settings"];

/// Unknown fields are refused: a newer one may ask for something this program would not
/// show to the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub api: String,
    pub id: String,
    pub version: String,
    pub title: String,
    pub site: String,
    #[serde(default)]
    pub name_prefix: String,
    #[serde(default)]
    pub community_prefix: String,
    pub hosts: Vec<String>,
    #[serde(default)]
    pub text: Texts,
    #[serde(default)]
    pub look: LookSpec,
    pub feeds: Vec<FeedSpec>,
    pub sign_in: SignInSpec,
}

/// A manifest with its logo: all that is needed to show the service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Described {
    pub manifest: Manifest,
    pub logo: String,
}

/// One string for every language, or one per language.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Text {
    One(String),
    Each(BTreeMap<String, String>),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Texts {
    /// What counts as 18+ here.
    pub nsfw: Option<Text>,
    /// What is skipped, under the feeds.
    pub skipped: Option<Text>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LookSpec {
    pub color: String,
    pub scale: f32,
    pub sign: f32,
}

impl Default for LookSpec {
    fn default() -> Self {
        Self { color: "#6B7280".into(), scale: 0.56, sign: 12. }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedSpec {
    pub key: String,
    pub title: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInSpec {
    pub site: Option<SiteSpec>,
    pub oauth: Option<OAuthSpec>,
    pub app_password: Option<AppPasswordSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteSpec {
    pub note: Text,
    pub login_url: String,
    pub cookie_url: String,
    pub cookies: Vec<String>,
    #[serde(default)]
    pub optional_cookies: Vec<String>,
    pub account_cookie: Option<AccountCookieSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountCookieSpec {
    pub name: String,
    pub pattern: String,
    pub hint: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthSpec {
    pub note: Text,
    pub authorize_url: String,
    pub token_url: String,
    pub scope: String,
    pub client: Client,
    #[serde(default)]
    pub pkce: bool,
    #[serde(default)]
    pub refusal_signs_out: bool,
    #[serde(default)]
    pub extra: BTreeMap<String, String>,
}

/// How the user's app says who it is at the token endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Client {
    Basic,
    Id,
    IdAndSecret,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppPasswordSpec {
    pub note: Text,
    pub steps: Text,
    pub create_url: String,
    pub create_label: Text,
    #[serde(default)]
    pub name_placeholder: String,
    #[serde(default)]
    pub password_placeholder: String,
    pub pattern: String,
    pub wrong: Text,
}

type Checked<T = ()> = Result<T, String>;

/// For the life of the program, as everything about a service.
fn keep(s: &str) -> &'static str {
    s.to_owned().leak()
}

fn line(name: &str, s: &str, max: usize) -> Checked {
    if s.chars().count() > max {
        return Err(format!("{name}: longer than {max} characters"));
    }
    if s.chars().any(char::is_control) {
        return Err(format!("{name}: control characters"));
    }
    Ok(())
}

fn needed(name: &str, s: &str, max: usize) -> Checked {
    if s.trim().is_empty() {
        return Err(format!("{name}: empty"));
    }
    line(name, s, max)
}

fn pattern(name: &str, p: &str) -> Checked<Regex> {
    line(name, p, TEXT)?;
    Regex::new(p).map_err(|e| format!("{name}: {e}"))
}

impl Text {
    fn msg(&self, name: &str) -> Checked<Msg> {
        let mut texts = [""; Lang::ALL.len()];
        for (lang, text) in Lang::ALL.into_iter().zip(&mut texts) {
            let own = match self {
                Text::One(s) => s,
                Text::Each(all) => all
                    .get(lang.code())
                    .or_else(|| all.get("en"))
                    .ok_or_else(|| format!("{name}: no text in English (en)"))?,
            };
            needed(name, own, TEXT)?;
            *text = keep(own);
        }
        Ok(Msg::Given(texts))
    }
}

/// A public domain name in lower case: no address, no name of a local network.
fn is_domain(s: &str) -> bool {
    let local = [".local", ".localhost", ".internal", ".lan", ".home.arpa"];
    let label = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
    };
    s.len() <= 253
        && s.contains('.')
        && s.split('.').all(label)
        // an address in any notation ends in a number
        && s.rsplit('.').next().is_some_and(|l| l.starts_with(|c: char| c.is_ascii_lowercase()))
        && !local.iter().any(|l| s.ends_with(l))
}

/// The host of an https address without a user or a port; None for anything else.
fn host_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (is_domain(host) && !url.chars().any(|c| c.is_control() || c.is_whitespace())).then_some(host)
}

impl Manifest {
    /// The plugin may go to this host (in lower case).
    pub fn allows(&self, host: &str) -> bool {
        is_domain(host)
            && self.hosts.iter().any(|h| match h.strip_prefix("*.") {
                Some(base) => host.strip_suffix(base).is_some_and(|sub| sub.ends_with('.')),
                None => host == h,
            })
    }

    /// The name of a feed in the database and the settings.
    pub fn feed_name(&self, key: &str) -> String {
        format!("{}_{key}", self.id)
    }

    /// The key of a feed by its name in the database.
    pub fn feed_key<'a>(&self, name: &'a str) -> Option<&'a str> {
        let key = name.strip_prefix(&self.id)?.strip_prefix('_')?;
        self.feeds.iter().any(|f| f.key == key).then_some(key)
    }

    fn own_url(&self, name: &str, url: &str) -> Checked<&'static str> {
        match host_of(url) {
            Some(host) if self.allows(host) => Ok(keep(url)),
            Some(host) => Err(format!("{name}: {host} is not among the hosts")),
            None => Err(format!("{name}: not an https address of a site")),
        }
    }

    fn check_names(&self) -> Checked {
        if self.api != API {
            return Err(format!("made for version {} of plugins, this is {API}", self.api));
        }
        let name = |what: &str, s: &str| match Platform::stored(s) {
            Some(_) if s.len() <= NAME => Ok(()),
            _ => Err(format!("{what} {s:?}: needs 1 to {NAME} of a-z, 0-9 and _")),
        };
        name("id", &self.id)?;
        if PAGES.contains(&self.id.as_str()) || is_built_in(&self.id) {
            return Err(format!("id {:?} is taken", self.id));
        }
        needed("version", &self.version, 40)?;
        needed("title", &self.title, 40)?;
        needed("site", &self.site, 80)?;
        line("name_prefix", &self.name_prefix, 8)?;
        line("community_prefix", &self.community_prefix, 8)?;
        if self.hosts.is_empty() || self.hosts.len() > 50 {
            return Err("hosts: needs 1 to 50".into());
        }
        if let Some(bad) =
            self.hosts.iter().find(|h| !is_domain(h.strip_prefix("*.").unwrap_or(h.as_str())))
        {
            return Err(format!("hosts: {bad:?} is not a public domain name"));
        }
        if self.feeds.is_empty() || self.feeds.len() > 20 {
            return Err("feeds: needs 1 to 20".into());
        }
        for (i, f) in self.feeds.iter().enumerate() {
            name("key of a feed", &f.key)?;
            if self.feeds[..i].iter().any(|other| other.key == f.key)
                || BUILT_IN
                    .iter()
                    .flat_map(|s| s.feeds)
                    .any(|b| b.source.as_str() == self.feed_name(&f.key))
            {
                return Err(format!("feed {:?} is taken", f.key));
            }
        }
        Ok(())
    }

    fn sign_in(&self) -> Checked<Vec<SignIn>> {
        let mut ways = Vec::new();
        if let Some(s) = &self.sign_in.site {
            if s.cookies.is_empty() {
                return Err("sign_in.site.cookies: empty".into());
            }
            let named = s.cookies.iter().chain(&s.optional_cookies);
            for c in named.chain(s.account_cookie.as_ref().map(|c| &c.name)) {
                let ok = |b| matches!(b, b'!'..=b'~') && !b"=;,\"\\/".contains(&b);
                let name = match c.split_once('/') {
                    Some((host, _)) if !self.allows(host) => {
                        return Err(format!("sign_in.site: {host:?} is not among the hosts"));
                    }
                    Some((_, name)) => name,
                    None => c,
                };
                if name.is_empty() || name.len() > 100 || !name.bytes().all(ok) {
                    return Err(format!("sign_in.site: {c:?} is not the name of a cookie"));
                }
            }
            let account_cookie = match &s.account_cookie {
                None => None,
                Some(c) => Some(AccountCookie {
                    name: keep(&c.name),
                    is_account: Check::Pattern(pattern("account_cookie.pattern", &c.pattern)?),
                    hint: c.hint.msg("account_cookie.hint")?,
                }),
            };
            let all = |names: &[String]| -> &'static [&'static str] {
                names.iter().map(|c| keep(c)).collect::<Vec<_>>().leak()
            };
            ways.push(SignIn::Site(SiteLogin {
                note: s.note.msg("sign_in.site.note")?,
                login_url: self.own_url("login_url", &s.login_url)?,
                cookie_url: self.own_url("cookie_url", &s.cookie_url)?,
                cookies: all(&s.cookies),
                optional_cookies: all(&s.optional_cookies),
                account_cookie,
                mail_link: None,
            }));
        }
        if let Some(o) = &self.sign_in.oauth {
            self.own_url("token_url", &o.token_url)?;
            line("scope", &o.scope, TEXT)?;
            ways.push(SignIn::OAuth(OAuthLogin {
                note: o.note.msg("sign_in.oauth.note")?,
                authorize_url: self.own_url("authorize_url", &o.authorize_url)?,
                redirect_uri: LOOPBACK,
                with_secret: o.client == Client::IdAndSecret,
                on_server: true,
            }));
        }
        if let Some(a) = &self.sign_in.app_password {
            if self.sign_in.oauth.is_some() {
                return Err("sign_in: oauth and app_password do not go together".into());
            }
            if host_of(&a.create_url).is_none() {
                return Err("create_url: not an https address of a site".into());
            }
            line("name_placeholder", &a.name_placeholder, 60)?;
            line("password_placeholder", &a.password_placeholder, 60)?;
            ways.push(SignIn::AppPassword(AppPasswordLogin {
                note: a.note.msg("sign_in.app_password.note")?,
                steps: a.steps.msg("sign_in.app_password.steps")?,
                create_url: keep(&a.create_url),
                create_label: a.create_label.msg("sign_in.app_password.create_label")?,
                name_placeholder: keep(&a.name_placeholder),
                password_placeholder: keep(&a.password_placeholder),
                looks_right: Check::Pattern(pattern("sign_in.app_password.pattern", &a.pattern)?),
                wrong: a.wrong.msg("sign_in.app_password.wrong")?,
            }));
        }
        if ways.is_empty() {
            return Err("sign_in: needs site, oauth or app_password".into());
        }
        Ok(ways)
    }

    fn look(&self, logo: &str) -> Checked<Look> {
        let color = self
            .look
            .color
            .strip_prefix('#')
            .filter(|c| c.len() == 6)
            .and_then(|c| u32::from_str_radix(c, 16).ok())
            .ok_or("look.color: needs #RRGGBB")?;
        if !(0.2..=1.0).contains(&self.look.scale) || !(8.0..=16.0).contains(&self.look.sign) {
            return Err("look: scale is 0.2 to 1, sign is 8 to 16".into());
        }
        // it is drawn, never run; still nothing in it may point outside
        let low = logo.to_ascii_lowercase();
        if !low.contains("<svg")
            || logo.len() > 64 * 1024
            || low.contains("href")
            || low.contains("<!doctype")
            || low.contains("<!entity")
        {
            return Err("logo.svg: needs a plain SVG up to 64 KB, without links".into());
        }
        Ok(Look {
            logo: keep(logo).as_bytes(),
            color,
            scale: self.look.scale,
            sign: self.look.sign,
        })
    }
}

/// Texts and services stay in memory for good: the same one is made only once.
static KEPT: Mutex<Vec<(Described, &'static Service)>> = Mutex::new(Vec::new());
static TITLES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

pub(crate) fn kept_title(title: &str) -> &'static str {
    let mut titles = TITLES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = titles.iter().copied().find(|t| *t == title) {
        return known;
    }
    let new = keep(title);
    titles.push(new);
    new
}

impl Described {
    /// Checks everything and gives the service.
    pub fn service(&self) -> Checked<&'static Service> {
        let known = |all: &[(Described, &'static Service)]| {
            all.iter().find(|(d, _)| d == self).map(|(_, service)| *service)
        };
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(service) = known(&kept) {
            return Ok(service);
        }
        let new: &'static Service = Box::leak(Box::new(self.make()?));
        kept.push((self.clone(), new));
        Ok(new)
    }

    fn make(&self) -> Checked<Service> {
        let m = &self.manifest;
        m.check_names()?;
        let mut feeds = Vec::new();
        for f in &m.feeds {
            let source = Source::stored(&m.feed_name(&f.key)).expect("both parts are checked");
            feeds.push(Feed { source, title: f.title.msg("title of a feed")? });
        }
        let feeds_line = Lang::ALL.map(|lang| {
            let titles: Vec<&str> = feeds.iter().map(|f| f.title.in_lang(lang)).collect();
            keep(&titles.join(", "))
        });
        Ok(Service {
            key: keep(&m.id),
            title: keep(&m.title),
            site: keep(&m.site),
            name_prefix: keep(&m.name_prefix),
            community_prefix: keep(&m.community_prefix),
            link_base: "",
            feeds: feeds.leak(),
            sign_in: m.sign_in()?.leak(),
            look: m.look(&self.logo)?,
            feeds_of: msg!(brand.other_feeds),
            feeds_line: Msg::Given(feeds_line),
            nsfw: match &m.text.nsfw {
                Some(t) => t.msg("text.nsfw")?,
                None => msg!(brand.other_nsfw),
            },
            skipped: m.text.skipped.as_ref().map(|t| t.msg("text.skipped")).transpose()?,
        })
    }
}
