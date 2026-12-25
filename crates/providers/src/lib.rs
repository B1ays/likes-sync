//! Fetching liked/saved posts from social networks.

pub mod bluesky;
mod error;
pub mod google_photos;
mod google_traffic;
mod http;
pub mod oauth;
pub mod pixiv;
pub mod reddit;
mod tumblr;
pub mod x_api;
pub mod x_graphql;

use likes_core::t;
use std::sync::Arc;

use async_trait::async_trait;
use likes_core::model::{AuthMode, Platform, Post, Source};
use likes_core::secrets::Credential;

pub use error::{ProviderError, Result};

/// One page of a feed.
#[derive(Debug, Clone, Default)]
pub struct Page {
    /// Posts in feed order (newest first). Posts without media are included
    /// with an empty `media` list so callers can detect already seen posts.
    pub posts: Vec<Post>,
    pub next: Option<String>,
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn platform(&self) -> Platform;
    /// Verifies the credential and returns the account name.
    async fn whoami(&self) -> Result<String>;
    async fn fetch_page(&self, source: Source, cursor: Option<String>) -> Result<Page>;
    /// A source with short-lived addresses resolves them against its current scan.
    async fn download_original(&self, _key: &str) -> Result<Vec<u8>> {
        Err(ProviderError::Other(anyhow::anyhow!("original download unavailable")))
    }
    fn scanned_media(&self, _key: &str) -> bool {
        false
    }
    /// A provider may impose an extra service-level pause after repeated failures.
    fn pause_after_repeated_errors(&self) {}
}

/// Builds the provider for a platform/mode from a stored credential.
pub fn build(
    platform: Platform,
    mode: AuthMode,
    cred: Credential,
) -> anyhow::Result<Arc<dyn Provider>> {
    Ok(match (platform, mode) {
        (Platform::Reddit, AuthMode::Cookie) => Arc::new(reddit::RedditClient::cookie(cred)?),
        (Platform::Reddit, AuthMode::OAuth) => Arc::new(reddit::RedditClient::oauth(cred)?),
        (Platform::X, AuthMode::Cookie) => Arc::new(x_graphql::XGraphql::new(cred)?),
        (Platform::X, AuthMode::OAuth) => Arc::new(x_api::XApi::new(cred)?),
        (Platform::Tumblr, AuthMode::OAuth) => Arc::new(tumblr::Tumblr::new(cred)?),
        (Platform::Bluesky, AuthMode::OAuth) => Arc::new(bluesky::Bluesky::new(cred)?),
        (Platform::Pixiv, AuthMode::Cookie) => Arc::new(pixiv::Pixiv::new(cred)?),
        (Platform::GooglePhotos, AuthMode::Cookie) => {
            Arc::new(google_photos::GooglePhotos::new(cred)?)
        }
        (Platform::Tumblr | Platform::Bluesky, AuthMode::Cookie)
        | (Platform::Pixiv | Platform::GooglePhotos, AuthMode::OAuth) => {
            anyhow::bail!("{} has no such sign-in", platform.title())
        }
    })
}

/// Exchanges a password made for this program for a session. The password is not kept.
pub async fn sign_in_with_app_password(
    platform: Platform,
    name: &str,
    password: &str,
) -> anyhow::Result<Credential> {
    match platform {
        Platform::Bluesky => bluesky::sign_in(name, password).await,
        Platform::Reddit
        | Platform::X
        | Platform::Tumblr
        | Platform::Pixiv
        | Platform::GooglePhotos => {
            anyhow::bail!(t!(error.no_app_password, platform = platform.title()))
        }
    }
}

/// One address to try for a file. When the server doesn't have it (404), the next one is tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRequest {
    pub url: String,
    pub referer: Option<&'static str>,
    /// Better than the next one but not vital: any failure, or an answer that is
    /// not a picture, moves on too.
    pub optional: bool,
}

impl FileRequest {
    fn plain(url: impl Into<String>) -> Self {
        Self { url: url.into(), referer: None, optional: false }
    }
}

/// Where to get the file behind a stored link, best first; never empty.
pub fn file_requests(platform: Platform, url: &str) -> Vec<FileRequest> {
    match platform {
        Platform::Bluesky => bluesky::file_requests(url),
        Platform::Pixiv => pixiv::file_requests(url),
        Platform::Reddit | Platform::X | Platform::Tumblr | Platform::GooglePhotos => {
            vec![FileRequest::plain(url)]
        }
    }
}

/// Headers/UA that look like the desktop browser the session cookies came from.
pub const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0";

#[cfg(test)]
mod tests {
    use super::*;

    /// What the paste form asks for must be enough to build the provider.
    #[test]
    fn required_cookies_are_enough() {
        for (p, site) in Platform::ALL.into_iter().filter_map(|p| Some((p, p.site_login()?))) {
            let value = |name: &str| if name == "twid" { "u%3D12345" } else { "12345_value" };
            let cookies = if p == Platform::GooglePhotos {
                [("SID".to_string(), "synthetic-session".to_string())].into_iter().collect()
            } else {
                site.cookies.iter().map(|n| (n.to_string(), value(n).to_string())).collect()
            };
            let built = build(p, AuthMode::Cookie, Credential { cookies, ..Default::default() });
            assert!(built.is_ok(), "{}: {:#}", p.title(), built.err().unwrap());
        }
    }

    /// The table in likes-core and the matches here agree on who signs in how.
    #[test]
    fn every_way_to_sign_in_is_served() {
        use likes_core::service::SignIn;
        for p in Platform::ALL {
            let ways = p.service().sign_in;
            for mode in [AuthMode::Cookie, AuthMode::OAuth] {
                let refused = build(p, mode, Credential::default())
                    .err()
                    .is_some_and(|e| e.to_string().contains("no such sign-in"));
                assert_eq!(
                    refused,
                    !ways.iter().any(|w| w.mode() == mode),
                    "{} {mode:?}",
                    p.title()
                );
            }
            assert_eq!(
                oauth::begin(p, "cid").is_ok(),
                ways.iter().any(|w| matches!(w, SignIn::OAuth(_))),
                "{}",
                p.title()
            );
        }
    }

    #[test]
    fn file_requests_per_service() {
        let link = "https://i.redd.it/a.jpg";
        for p in Platform::ALL {
            let r = file_requests(p, link);
            assert_eq!(
                r.last().map(|r| (r.url.as_str(), r.optional)),
                Some((link, false)),
                "{}",
                p.title()
            );
        }
    }
}
