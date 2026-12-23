//! Fetching liked/saved posts from social networks.

pub mod bluesky;
mod error;
mod http;
pub mod oauth;
pub mod pixiv;
pub mod reddit;
mod tumblr;
pub mod x_api;
pub mod x_graphql;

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
}

/// Builds the provider for a platform/mode from a stored credential.
pub fn build(platform: Platform, mode: AuthMode, cred: Credential) -> anyhow::Result<Arc<dyn Provider>> {
    Ok(match (platform, mode) {
        (Platform::Bluesky, AuthMode::OAuth) => Arc::new(bluesky::Bluesky::new(cred)?),
        (Platform::Bluesky, AuthMode::Cookie) => anyhow::bail!("Bluesky requires an app password"),
        (Platform::Pixiv, AuthMode::Cookie) => Arc::new(pixiv::Pixiv::new(cred)?),
        (Platform::Pixiv, AuthMode::OAuth) => anyhow::bail!("Pixiv has no official API"),
        (Platform::Tumblr, AuthMode::OAuth) => Arc::new(tumblr::Tumblr::new(cred)?),
        (Platform::Tumblr, AuthMode::Cookie) => anyhow::bail!("Tumblr requires OAuth"),
        (Platform::Reddit, AuthMode::Cookie) => Arc::new(reddit::RedditClient::cookie(cred)?),
        (Platform::Reddit, AuthMode::OAuth) => Arc::new(reddit::RedditClient::oauth(cred)?),
        (Platform::X, AuthMode::Cookie) => Arc::new(x_graphql::XGraphql::new(cred)?),
        (Platform::X, AuthMode::OAuth) => Arc::new(x_api::XApi::new(cred)?),
    })
}

/// Headers/UA that look like the desktop browser the session cookies came from.
pub const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0";

#[cfg(test)]
mod tests {
    use super::*;

    /// What the paste form asks for must be enough to build the provider.
    #[test]
    fn required_cookies_are_enough() {
        for p in Platform::ALL.into_iter().filter(|p| !p.required_cookies().is_empty()) {
            let value = |name: &str| if name == "twid" { "u%3D12345" } else { "12345_value" };
            let cookies = p.required_cookies().iter().map(|n| (n.to_string(), value(n).to_string())).collect();
            let built = build(p, AuthMode::Cookie, Credential { cookies, ..Default::default() });
            assert!(built.is_ok(), "{}: {:#}", p.title(), built.err().unwrap());
        }
    }
}
