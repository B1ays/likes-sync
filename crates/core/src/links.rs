//! Sign-in links and passwords the user pastes into the app.

use crate::i18n::Msg;
use crate::msg;

/// Validates a Reddit one-time sign-in link ("magic link") from a Reddit email
/// and returns it normalized to www.reddit.com. Anything that is not an https
/// link to reddit.com/magic_link/<token> is rejected, so the login window can
/// never be pointed at another site.
pub fn reddit_magic_link(input: &str) -> Option<String> {
    let s = input.trim();
    if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let rest = s.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")).map(|_| &s[8..])?;
    let (host, path) = rest.split_once('/')?;
    if !matches!(host.to_ascii_lowercase().as_str(), "www.reddit.com" | "reddit.com") {
        return None;
    }
    let token = path.strip_prefix("magic_link/")?;
    if token.is_empty() || token.starts_with(['?', '#', '/']) {
        return None;
    }
    Some(format!("https://www.reddit.com/{path}"))
}

/// Bluesky app passwords look like abcd-efgh-ijkl-mnop. Anything else is most
/// likely the account's main password, which this program must not take.
pub fn is_bluesky_app_password(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            p.len() == 4 && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// What to say when it is not one.
pub const NOT_APP_PASSWORD: Msg = msg!(error.not_app_password);

/// The account's number from Pixiv's PHPSESSID cookie ("12345_…"). Pixiv sets the
/// cookie for visitors too, without the number: None = not signed in.
pub fn pixiv_user_id(session: &str) -> Option<&str> {
    let (id, rest) = session.split_once('_')?;
    (!id.is_empty() && !rest.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::{is_bluesky_app_password, pixiv_user_id, reddit_magic_link};

    #[test]
    fn pixiv_sessions() {
        assert_eq!(pixiv_user_id("12345_AbC_d"), Some("12345"));
        for guest in ["", "abcdef0123", "_abc", "12345_", "12345", "12a_bc"] {
            assert_eq!(pixiv_user_id(guest), None, "{guest}");
        }
    }

    #[test]
    fn app_passwords() {
        assert!(is_bluesky_app_password("abcd-ef12-ijkl-mnop"));
        for bad in ["", "hunter2", "abcd-efgh-ijkl", "ABCD-efgh-ijkl-mnop", "abcd-efgh-ijkl-mnopq"]
        {
            assert!(!is_bluesky_app_password(bad), "{bad}");
        }
    }

    #[test]
    fn accepts_reddit_links_only() {
        let ok = "https://www.reddit.com/magic_link/mlt:AAAA/t2_abc?$deep_link=true&otp=false";
        assert_eq!(reddit_magic_link(ok).as_deref(), Some(ok));
        assert_eq!(
            reddit_magic_link("  https://reddit.com/magic_link/mlt:AAAA/t2_abc \n").as_deref(),
            Some("https://www.reddit.com/magic_link/mlt:AAAA/t2_abc")
        );
        for bad in [
            "http://www.reddit.com/magic_link/mlt:AAAA/t2_abc",
            "https://www.reddit.com.evil.example/magic_link/x",
            "https://www.reddit.com@evil.example/magic_link/x",
            "https://evil.example/www.reddit.com/magic_link/x",
            "https://www.reddit.com/login/",
            "https://www.reddit.com/magic_link/",
            "https://www.reddit.com/magic_link/a b",
            "",
        ] {
            assert_eq!(reddit_magic_link(bad), None, "{bad}");
        }
    }
}
