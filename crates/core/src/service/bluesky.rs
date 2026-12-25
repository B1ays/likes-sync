use super::*;
use crate::msg;

pub(super) static SERVICE: Service = Service {
    key: "bluesky",
    title: "Bluesky",
    site: "bsky.app",
    name_prefix: "@",
    community_prefix: "",
    link_base: "",
    feeds: &[
        Feed { source: Source::BLUESKY_LIKES, title: msg!(feeds.likes) },
        Feed { source: Source::BLUESKY_BOOKMARKS, title: msg!(feeds.bookmarks) },
    ],
    sign_in: &[SignIn::AppPassword(AppPasswordLogin {
        note: msg!(brand.bluesky_api),
        steps: msg!(service.bluesky_steps),
        create_url: "https://bsky.app/settings/app-passwords",
        create_label: msg!(service.create_password),
        name_placeholder: "name.bsky.social",
        password_placeholder: "xxxx-xxxx-xxxx-xxxx",
        looks_right: Check::Code(is_bluesky_app_password),
        wrong: msg!(error.not_app_password),
    })],
    look: Look {
        logo: include_bytes!("../../assets/brands/bluesky.svg"),
        color: 0x1185FE,
        scale: 0.58,
        sign: 13.,
    },
    feeds_of: msg!(brand.x_feeds),
    feeds_line: msg!(onboarding.x),
    nsfw: msg!(brand.bluesky_nsfw),
    skipped: None,
};

/// Bluesky app passwords look like abcd-efgh-ijkl-mnop. Anything else is most
/// likely the account's main password, which this program must not take.
pub fn is_bluesky_app_password(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            p.len() == 4 && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::is_bluesky_app_password;

    #[test]
    fn app_passwords() {
        assert!(is_bluesky_app_password("abcd-ef12-ijkl-mnop"));
        for bad in ["", "hunter2", "abcd-efgh-ijkl", "ABCD-efgh-ijkl-mnop", "abcd-efgh-ijkl-mnopq"]
        {
            assert!(!is_bluesky_app_password(bad), "{bad}");
        }
    }
}
