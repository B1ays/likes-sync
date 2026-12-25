//! X through its site ([`crate::x_graphql`]) or the official API ([`crate::x_api`]).

use std::sync::Arc;

use likes_core::model::{AuthMode, Platform};
use likes_core::secrets::Credential;

use crate::connector::{ClientAuth, Connector, OAuthFlow};
use crate::{Provider, x_api, x_graphql};

pub(crate) struct Connect;

static OAUTH: OAuthFlow = OAuthFlow {
    token_url: "https://api.x.com/2/oauth2/token",
    client: ClientAuth::Id,
    scope: "tweet.read users.read like.read bookmark.read offline.access",
    extra: &[],
    pkce: true,
    refusal_signs_out: false,
};

impl Connector for Connect {
    fn platform(&self) -> Platform {
        Platform::X
    }

    fn build(&self, mode: AuthMode, cred: Credential) -> anyhow::Result<Option<Arc<dyn Provider>>> {
        Ok(Some(match mode {
            AuthMode::Cookie => Arc::new(x_graphql::XGraphql::new(cred)?),
            AuthMode::OAuth => Arc::new(x_api::XApi::new(cred)?),
        }))
    }

    fn oauth(&self) -> Option<&'static OAuthFlow> {
        Some(&OAUTH)
    }
}
