//! The texts of the program in its languages, from locales/*.toml.
//!
//! `t!(settings.theme)` is the text in the current language, `t!(sync.found, n = 5)`
//! fills in the parameters. `msg!(settings.theme)` names a text without choosing the
//! language yet, for constants. build.rs checks the files; see locales/README.md.

use std::cell::Cell;
use std::fmt::Display;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::task::{Context, Poll};

use crate::config::LanguageChoice;

include!(concat!(env!("OUT_DIR"), "/texts.rs"));

/// The order is the one in build.rs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Lang {
    Ru,
    En,
}

/// Name of a text; `get` gives it in the current language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    /// From locales/*.toml.
    Own(u16),
    /// From a plugin, one per language in the order of [`Lang::ALL`].
    Given([&'static str; 2]),
}

#[macro_export]
macro_rules! t {
    ($section:ident.$key:ident) => { $crate::i18n::keys::$section::$key.get() };
    ($section:ident.$key:ident, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::keys::$section::$key { $($name: &$value),+ }.text()
    };
}

#[macro_export]
macro_rules! msg {
    ($section:ident.$key:ident) => {
        $crate::i18n::keys::$section::$key
    };
}

const UNSET: u8 = u8::MAX;

/// The language of the process: Russian until `apply` is called (tests rely on it).
static CURRENT: AtomicU8 = AtomicU8::new(Lang::Ru as u8);
/// What the browser prefers; other systems are asked directly.
static BROWSER: AtomicU8 = AtomicU8::new(UNSET);

/// No language is chosen in the settings.
static FOLLOW: AtomicBool = AtomicBool::new(true);

thread_local! {
    /// The language of the request being answered on this thread.
    static REQUEST: Cell<Option<Lang>> = const { Cell::new(None) };
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Ru, Lang::En];

    fn from_u8(v: u8) -> Self {
        if v == Lang::Ru as u8 { Lang::Ru } else { Lang::En }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }

    /// From a tag like "ru-RU", "en_US.UTF-8"; None when the program has no such language.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let code = tag.trim().split(['-', '_', '.', ';', '@']).next()?;
        Lang::ALL.into_iter().find(|l| code.eq_ignore_ascii_case(l.code()))
    }

    /// The first language of an Accept-Language header that the program has. Browsers
    /// send the list in order of preference.
    pub fn from_accept(header: &str) -> Option<Self> {
        header.split(',').find_map(Lang::from_tag)
    }

    /// Which form of a text goes with `n`, in the order of build.rs.
    fn plural(self, n: u64) -> usize {
        match self {
            Lang::Ru => match (n % 10, n % 100) {
                (1, tail) if tail != 11 => 0,
                (2..=4, tail) if !(12..=14).contains(&tail) => 1,
                _ => 2,
            },
            Lang::En => usize::from(n != 1),
        }
    }
}

impl Msg {
    pub fn get(self) -> &'static str {
        self.in_lang(current())
    }

    pub fn in_lang(self, lang: Lang) -> &'static str {
        match self {
            Msg::Own(n) => TEXTS[n as usize][lang as usize][0],
            Msg::Given(texts) => texts[lang as usize],
        }
    }

    fn form(self, n: u64) -> &'static str {
        let lang = current();
        let Msg::Own(own) = self else { return self.in_lang(lang) };
        let forms = TEXTS[own as usize][lang as usize];
        forms[lang.plural(n).min(forms.len() - 1)]
    }
}

impl Display for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.get())
    }
}

/// A message the background service composed earlier, perhaps in another language: in
/// the current one, if it is one of the fixed texts.
pub fn retell(message: &str) -> String {
    let known = TEXTS.iter().position(|langs| langs.iter().any(|forms| forms[0] == message));
    known.map_or_else(|| message.to_string(), |i| Msg::Own(i as u16).get().to_string())
}

/// A text by its full name, for pages made outside the program ("login.title").
pub fn by_name(name: &str) -> Option<&'static str> {
    NAMES.iter().position(|n| *n == name).map(|i| Msg::Own(i as u16).get())
}

/// Puts texts into an HTML page: `{{login.title}}`, and `{{lang}}` for the language.
pub fn fill_page(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some((before, tail)) = rest.split_once("{{") {
        out.push_str(before);
        let Some((name, tail)) = tail.split_once("}}") else { break };
        match by_name(name) {
            Some(text) => out
                .push_str(&text.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")),
            None if name == "lang" => out.push_str(current().code()),
            None => {}
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn fill(template: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some((before, tail)) = rest.split_once('{') {
        out.push_str(before);
        let (name, tail) = tail.split_once('}').unwrap_or((tail, ""));
        if let Some((_, v)) = values.iter().find(|(n, _)| *n == name) {
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{v}"));
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// 2481 -> "2 481" or "2,481"
pub fn num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push_str(crate::t!(format.thousands));
        }
        out.push(ch);
    }
    out
}

pub fn current() -> Lang {
    REQUEST.get().unwrap_or_else(|| Lang::from_u8(CURRENT.load(Ordering::Relaxed)))
}

/// Switches the whole process.
pub fn apply(choice: LanguageChoice) {
    FOLLOW.store(choice == LanguageChoice::System, Ordering::Relaxed);
    CURRENT.store(resolve(choice) as u8, Ordering::Relaxed);
}

pub fn resolve(choice: LanguageChoice) -> Lang {
    match choice {
        LanguageChoice::System => system(),
        LanguageChoice::Ru => Lang::Ru,
        LanguageChoice::En => Lang::En,
    }
}

/// The language of the system or the browser; English when the program has no such.
pub fn system() -> Lang {
    match BROWSER.load(Ordering::Relaxed) {
        UNSET => system_tag().and_then(|t| Lang::from_tag(&t)).unwrap_or(Lang::En),
        v => Lang::from_u8(v),
    }
}

/// `tags`: the browser's languages in order of preference, separated by commas.
pub fn set_browser(tags: &str) {
    BROWSER.store(Lang::from_accept(tags).unwrap_or(Lang::En) as u8, Ordering::Relaxed);
}

#[cfg(all(windows, feature = "native"))]
fn system_tag() -> Option<String> {
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    // the low ten bits are the language, the rest the country
    Some(if id & 0x3ff == 0x19 { "ru" } else { "en" }.into())
}

#[cfg(all(unix, feature = "native"))]
fn system_tag() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
}

#[cfg(not(feature = "native"))]
fn system_tag() -> Option<String> {
    None
}

/// The language for a browser with this Accept-Language header: its own, unless one is
/// chosen in the settings.
pub fn for_browser(accept: Option<&str>) -> Option<Lang> {
    accept.filter(|_| FOLLOW.load(Ordering::Relaxed)).and_then(Lang::from_accept)
}

/// Runs `f` in this language; None leaves the language of the process.
pub fn with<R>(lang: Option<Lang>, f: impl FnOnce() -> R) -> R {
    struct Back(Option<Lang>);
    impl Drop for Back {
        fn drop(&mut self) {
            REQUEST.set(self.0);
        }
    }
    let _back = Back(REQUEST.replace(lang));
    f()
}

/// The same for a future.
pub fn scope<F: Future>(lang: Option<Lang>, f: F) -> impl Future<Output = F::Output> {
    Scope { lang, inner: Box::pin(f) }
}

struct Scope<F> {
    lang: Option<Lang>,
    inner: Pin<Box<F>>,
}

impl<F: Future> Future for Scope<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let lang = self.lang;
        with(lang, || self.inner.as_mut().poll(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        assert_eq!(Lang::from_tag("ru-RU"), Some(Lang::Ru));
        assert_eq!(Lang::from_tag("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(Lang::from_tag("C"), None);
        assert_eq!(Lang::from_accept("de-DE,ru;q=0.9,en;q=0.8"), Some(Lang::Ru));
        assert_eq!(Lang::from_accept("*"), None);
    }

    #[test]
    fn plural_forms() {
        assert_eq!(
            [1, 21, 2, 24, 5, 11, 12, 0].map(|n| Lang::Ru.plural(n)),
            [0, 0, 1, 1, 2, 2, 2, 2]
        );
        assert_eq!([1, 0, 2, 21].map(|n| Lang::En.plural(n)), [0, 1, 1, 1]);
    }

    #[test]
    fn a_request_has_its_own_language() {
        let mut f = Box::pin(scope(Some(Lang::En), async { t!(format.files, n = 2481) }));
        let mut cx = Context::from_waker(std::task::Waker::noop());
        assert_eq!(f.as_mut().poll(&mut cx), Poll::Ready("2,481 files".into()));
        assert_eq!(t!(format.files, n = 2481), "2\u{a0}481 файл");
    }

    #[test]
    fn retells_known_messages() {
        with(Some(Lang::En), || {
            assert_eq!(retell("Задайте пароль"), "Set a password");
            assert_eq!(retell("disk full"), "disk full");
        });
    }

    #[test]
    fn by_full_name() {
        assert_eq!(by_name("format.files"), Some("{n} файл"));
        assert_eq!(by_name("format.nothing"), None);
        assert_eq!(
            fill_page("<a lang=\"{{lang}}\">{{login.submit}}</a>"),
            "<a lang=\"ru\">Войти</a>"
        );
    }
}
