//! Fetching liked/saved posts from social networks.

pub mod bluesky;
pub mod connector;
mod error;
pub mod http;
pub mod oauth;
pub mod pixiv;
pub mod reddit;
mod tumblr;
mod x;
pub mod x_api;
pub mod x_graphql;

use std::borrow::Cow;
use std::sync::Arc;

use async_trait::async_trait;
use likes_core::model::{AuthMode, Platform, Post, Source};
use likes_core::secrets::Credential;
use reqwest::header::HeaderMap;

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
}

/// Builds the provider for a platform/mode from a stored credential.
pub fn build(
    platform: Platform,
    mode: AuthMode,
    cred: Credential,
) -> anyhow::Result<Arc<dyn Provider>> {
    match connector::known(platform)?.build(mode, cred)? {
        Some(provider) => Ok(provider),
        None => anyhow::bail!("{} has no such sign-in", platform.title()),
    }
}

/// Exchanges a password made for this program for a session. The password is not kept.
pub async fn sign_in_with_app_password(
    platform: Platform,
    name: &str,
    password: &str,
) -> anyhow::Result<Credential> {
    connector::known(platform)?.sign_in_with_app_password(name, password).await
}

/// One address to try for a file. When the server doesn't have it (404), the next one is tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRequest {
    pub url: String,
    pub referer: Option<Cow<'static, str>>,
    pub headers: HeaderMap,
    /// Better than the next one but not vital: any failure, or an answer that is
    /// not a picture, moves on too.
    pub optional: bool,
}

impl FileRequest {
    pub fn plain(url: impl Into<String>) -> Self {
        Self { url: url.into(), referer: None, headers: HeaderMap::new(), optional: false }
    }
}

/// What a service's files are got with, when it is not the program's usual client.
pub fn file_client(platform: Platform) -> Option<reqwest::Client> {
    connector::of(platform)?.file_client()
}

/// Where to get the file behind a stored link, best first. `login`: the current sign-in,
/// for the services whose files need it.
pub async fn file_requests(
    platform: Platform,
    login: Option<(AuthMode, Credential)>,
    url: &str,
) -> anyhow::Result<Vec<FileRequest>> {
    match connector::of(platform) {
        Some(service) => service.file_requests(login, url).await,
        None => Ok(vec![FileRequest::plain(url)]),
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
        for (p, site) in Platform::all().filter_map(|p| Some((p, p.site_login()?))) {
            let value = |name: &str| if name == "twid" { "u%3D12345" } else { "12345_value" };
            let cookies =
                site.cookies.iter().map(|n| (n.to_string(), value(n).to_string())).collect();
            let built = build(p, AuthMode::Cookie, Credential { cookies, ..Default::default() });
            assert!(built.is_ok(), "{}: {:#}", p.title(), built.err().unwrap());
        }
    }

    /// The table in likes-core and the matches here agree on who signs in how.
    #[test]
    fn every_way_to_sign_in_is_served() {
        use likes_core::service::SignIn;
        for p in Platform::all() {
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
    fn every_service_has_a_connector() {
        for p in Platform::all() {
            assert!(connector::of(p).is_some(), "{}", p.title());
        }
    }

    #[tokio::test]
    async fn file_requests_per_service() {
        let link = "https://i.redd.it/a.jpg";
        for p in Platform::all() {
            let r = file_requests(p, None, link).await.unwrap();
            assert_eq!(
                r.last().map(|r| (r.url.as_str(), r.optional)),
                Some((link, false)),
                "{}",
                p.title()
            );
        }
    }
}
