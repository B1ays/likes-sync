//! Sign-in links the user pastes into the app.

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

#[cfg(test)]
mod tests {
    use super::reddit_magic_link;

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
