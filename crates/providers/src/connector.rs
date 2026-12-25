//! What a service's module tells the program how to do. What the service *is* (its
//! feeds, cookies, ways to sign in) is in `likes_core::service`.

use std::ops::Deref;
use std::sync::{Arc, PoisonError, RwLock};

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

/// Those of plugins.
static ADDED: RwLock<Vec<Arc<dyn Connector>>> = RwLock::new(Vec::new());

/// Puts these connectors in place of those of plugins there were.
pub fn set_added(connectors: Vec<Arc<dyn Connector>>) {
    *ADDED.write().unwrap_or_else(PoisonError::into_inner) = connectors;
}

/// A connector in use; that of a plugin lives on until the work with it is done, also
/// when the plugin has just been replaced.
pub(crate) enum InUse {
    BuiltIn(&'static dyn Connector),
    Added(Arc<dyn Connector>),
}

impl Deref for InUse {
    type Target = dyn Connector;

    fn deref(&self) -> &Self::Target {
        match self {
            InUse::BuiltIn(c) => *c,
            InUse::Added(c) => c.as_ref(),
        }
    }
}

pub(crate) fn of(platform: Platform) -> Option<InUse> {
    if let Some(c) = BUILT_IN.iter().find(|c| c.platform() == platform) {
        return Some(InUse::BuiltIn(*c));
    }
    let added = ADDED.read().unwrap_or_else(PoisonError::into_inner);
    added.iter().find(|c| c.platform() == platform).cloned().map(InUse::Added)
}

/// As [`of`], where a service the program doesn't have is an error.
pub(crate) fn known(platform: Platform) -> anyhow::Result<InUse> {
    of(platform)
        .ok_or_else(|| anyhow::anyhow!(t!(error.unknown_service, service = platform.as_str())))
}
