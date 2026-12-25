//! What a service's module tells the program how to do. What the service *is* (its
//! feeds, cookies, ways to sign in) is in `likes_core::service`.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use likes_core::model::{AuthMode, Platform};
use likes_core::secrets::Credential;
use likes_core::t;

use crate::{FileRequest, Provider};

#[async_trait]
pub trait Connector: Send + Sync {
    fn platform(&self) -> Platform;

    /// The client for a stored credential; None when the service has no such sign-in.
    fn build(&self, mode: AuthMode, cred: Credential) -> anyhow::Result<Option<Arc<dyn Provider>>>;

    /// How its official API hands out tokens, when the user registers an app for it.
    fn oauth(&self) -> Option<&'static OAuthFlow> {
        None
    }

    async fn sign_in_with_app_password(
        &self,
        _name: &str,
        _password: &str,
    ) -> anyhow::Result<Credential> {
        anyhow::bail!(t!(error.no_app_password, platform = self.platform().title()))
    }

    /// A new access token in place of one that is running out. `client_id`: the one
    /// in the settings, used when the credential doesn't keep its own.
    async fn refresh(&self, client_id: &str, cred: &Credential) -> anyhow::Result<Credential> {
        crate::oauth::refresh_token(self.platform(), client_id, cred).await
    }

    /// Where to get the file behind a stored link, best first.
    async fn file_requests(
        &self,
        _login: Option<(AuthMode, Credential)>,
        url: &str,
    ) -> anyhow::Result<Vec<FileRequest>> {
        Ok(vec![FileRequest::plain(url)])
    }

    /// What its files are got with, when not every address will do.
    fn file_client(&self) -> Option<reqwest::Client> {
        None
    }
}

/// The parts of the OAuth 2 authorization-code flow that differ between services.
pub struct OAuthFlow {
    pub token_url: &'static str,
    pub client: ClientAuth,
    pub scope: &'static str,
    /// Further parameters of the page that asks to allow access.
    pub extra: &'static [(&'static str, &'static str)],
    /// The code is bound to the attempt with a verifier (PKCE, S256).
    pub pkce: bool,
    /// The token endpoint refusing means the user has to sign in again.
    pub refusal_signs_out: bool,
}

/// How the app says who it is at the token endpoint.
pub enum ClientAuth {
    /// The id as the user name, without a password (an "installed app").
    Basic,
    /// The id in the form (a public client).
    Id,
    /// The id and the secret in the form.
    IdAndSecret,
}

/// The built-in services' connectors.
static BUILT_IN: &[&dyn Connector] = &[
    &crate::reddit::Connect,
    &crate::x::Connect,
    &crate::tumblr::Connect,
    &crate::bluesky::Connect,
    &crate::pixiv::Connect,
];

/// Those of plugins. Set once, at the start.
static ADDED: OnceLock<Vec<Box<dyn Connector>>> = OnceLock::new();

/// Adds the connectors of plugins. Only the first call counts.
pub fn add(connectors: Vec<Box<dyn Connector>>) {
    let _ = ADDED.set(connectors);
}

pub(crate) fn of(platform: Platform) -> Option<&'static dyn Connector> {
    let added = ADDED.get().into_iter().flatten().map(Box::as_ref);
    BUILT_IN.iter().copied().chain(added).find(|c| c.platform() == platform)
}

/// As [`of`], where a service the program doesn't have is an error.
pub(crate) fn known(platform: Platform) -> anyhow::Result<&'static dyn Connector> {
    of(platform)
        .ok_or_else(|| anyhow::anyhow!(t!(error.unknown_service, service = platform.as_str())))
}
