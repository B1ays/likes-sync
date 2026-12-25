//! OAuth 2.0 authorization-code flows with a loopback redirect.
//!
//! The user registers their own app and sets its redirect URI to [`likes_core::service::OAuthLogin::redirect_uri`].
//! What differs between services is in each one's `OAuthFlow`.

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use likes_core::model::Platform;
use likes_core::secrets::Credential;
use likes_core::service::OAuthLogin;
use likes_core::t;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::connector::{self, ClientAuth, OAuthFlow};

pub const REDIRECT_PORT: u16 = 65010;

#[derive(Debug, Clone)]
pub struct PendingLogin {
    pub platform: Platform,
    pub client_id: String,
    pub state: String,
    pub verifier: String,
    pub url: String,
}

fn random_token(bytes: usize) -> String {
    let buf: Vec<u8> = (0..bytes).map(|_| rand::random::<u8>()).collect();
    URL_SAFE_NO_PAD.encode(buf)
}

pub fn begin(platform: Platform, client_id: &str) -> Result<PendingLogin> {
    build_login(platform, client_id, random_token(16))
}

/// For a server without a screen: the user pastes the address the browser ended up at.
pub fn begin_server(platform: Platform, client_id: &str) -> Result<PendingLogin> {
    build_login(platform, client_id, format!("server-{}", random_token(16)))
}

fn flow(platform: Platform) -> Result<(&'static OAuthLogin, &'static OAuthFlow)> {
    platform
        .oauth_login()
        .zip(connector::of(platform).and_then(|c| c.oauth()))
        .with_context(|| format!("{} has no OAuth sign-in", platform.title()))
}

fn build_login(platform: Platform, client_id: &str, state: String) -> Result<PendingLogin> {
    let (app, flow) = flow(platform)?;
    if client_id.trim().is_empty() {
        bail!(t!(error.enter_client_id, service = platform.title()));
    }
    let verifier = random_token(48);
    let mut url = url::Url::parse_with_params(
        app.authorize_url,
        &[
            ("client_id", client_id),
            ("response_type", "code"),
            ("state", &state),
            ("redirect_uri", app.redirect_uri),
            ("scope", flow.scope),
        ],
    )?;
    url.query_pairs_mut().extend_pairs(flow.extra);
    if flow.pkce {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        url.query_pairs_mut()
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
    }
    url.set_fragment(None);
    Ok(PendingLogin {
        platform,
        client_id: client_id.to_string(),
        state,
        verifier,
        url: url.to_string(),
    })
}

/// A server user pastes the browser's final location. Never fetch it or echo its contents.
pub fn pasted_callback(login: &PendingLogin, raw: &str) -> Result<String, String> {
    let invalid = || t!(error.copy_whole_address).to_string();
    let raw = raw.trim();
    if raw.len() > 8192
        || raw.split_once('?').map(|(base, _)| base)
            != login.platform.oauth_login().map(|o| o.redirect_uri)
    {
        return Err(invalid());
    }
    let url = url::Url::parse(raw).map_err(|_| invalid())?;
    let mut code = None;
    let mut state = None;
    let mut denied = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" if code.is_none() => code = Some(value.into_owned()),
            "state" if state.is_none() => state = Some(value.into_owned()),
            "code" | "state" => return Err(invalid()),
            "error" => denied = true,
            _ => {}
        }
    }
    let service = login.platform.title();
    if denied {
        return Err(t!(error.oauth_denied, service = service));
    }
    if state.as_deref() != Some(&login.state) {
        return Err(t!(error.other_attempt, service = service));
    }
    code.filter(|v| !v.trim().is_empty()).ok_or_else(invalid)
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
}

async fn token_request(
    platform: Platform,
    client_id: &str,
    secret: Option<&str>,
    form: &[(&str, &str)],
) -> Result<TokenResponse> {
    let (_, flow) = flow(platform)?;
    let title = platform.title();
    let mut form = form.to_vec();
    let mut req = crate::http::client()?.post(flow.token_url);
    match flow.client {
        ClientAuth::Basic => req = req.basic_auth(client_id, Some("")),
        ClientAuth::Id => form.push(("client_id", client_id)),
        ClientAuth::IdAndSecret => {
            form.push(("client_id", client_id));
            let secret = secret.with_context(|| format!("{title} Secret Key required"))?;
            form.push(("client_secret", secret));
        }
    }
    let resp = req.form(&form).send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        if flow.refusal_signs_out && matches!(status.as_u16(), 400 | 401 | 403) {
            return Err(crate::ProviderError::Auth(format!("{title} OAuth: {status}")).into());
        }
        bail!("token endpoint returned {status}");
    }
    serde_json::from_str(&text).context("invalid token response")
}

fn credential(t: TokenResponse, previous_refresh: Option<String>) -> Credential {
    Credential {
        access_token: Some(t.access_token),
        refresh_token: t.refresh_token.or(previous_refresh),
        expires_at: t.expires_in.map(|s| chrono::Utc::now().timestamp() + s),
        ..Default::default()
    }
}

pub async fn exchange_code(
    login: &PendingLogin,
    code: &str,
    secret: Option<String>,
) -> Result<Credential> {
    let (app, flow) = flow(login.platform)?;
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", app.redirect_uri),
    ];
    if flow.pkce {
        form.push(("code_verifier", &login.verifier));
    }
    let mut cred = credential(
        token_request(login.platform, &login.client_id, secret.as_deref(), &form).await?,
        None,
    );
    cred.client_id = secret.as_ref().map(|_| login.client_id.clone());
    cred.client_secret = secret;
    Ok(cred)
}

/// True when the access token expires within 5 minutes.
pub fn needs_refresh(c: &Credential) -> bool {
    c.expires_at.is_some_and(|t| t - chrono::Utc::now().timestamp() < 300)
}

/// A new access token in place of one that is running out.
pub async fn refresh(platform: Platform, client_id: &str, c: &Credential) -> Result<Credential> {
    connector::known(platform)?.refresh(client_id, c).await
}

/// The usual way: the refresh token is exchanged at the token endpoint.
pub(crate) async fn refresh_token(
    platform: Platform,
    client_id: &str,
    c: &Credential,
) -> Result<Credential> {
    let rt = c.refresh_token.clone().context("no refresh token; log in again")?;
    let t = token_request(
        platform,
        c.client_id.as_deref().unwrap_or(client_id),
        c.client_secret.as_deref(),
        &[("grant_type", "refresh_token"), ("refresh_token", &rt)],
    )
    .await?;
    let mut new = credential(t, Some(rt));
    new.client_id = c.client_id.clone();
    new.client_secret = c.client_secret.clone();
    new.username = c.username.clone();
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_authorize_urls() {
        let t = begin(Platform::TUMBLR, "cid").unwrap();
        assert!(t.url.starts_with("https://www.tumblr.com/oauth2/authorize?"));
        assert!(t.url.contains("scope=basic+offline_access"));
        assert!(t.url.contains(&t.state));
        let r = begin(Platform::REDDIT, "cid").unwrap();
        assert!(r.url.starts_with("https://www.reddit.com/api/v1/authorize?client_id=cid"));
        assert!(r.url.contains("duration=permanent"));
        let x = begin(Platform::X, "xid").unwrap();
        assert!(x.url.contains("code_challenge_method=S256"));
        assert!(x.url.contains("bookmark.read"));
        for (login, expected) in [
            (t, "http://localhost:65010/callback"),
            (r, "http://127.0.0.1:65010/callback"),
            (x, "http://127.0.0.1:65010/callback"),
        ] {
            let url = url::Url::parse(&login.url).unwrap();
            assert!(
                url.query_pairs().any(|(key, value)| key == "redirect_uri" && value == expected)
            );
        }
        assert!(begin(Platform::X, " ").is_err());
    }

    #[test]
    fn manual_tumblr_callback() {
        let login = begin(Platform::TUMBLR, "cid").unwrap();
        let base = Platform::TUMBLR.oauth_login().unwrap().redirect_uri;
        let raw = format!("{base}?state={}&code=a%2Bb%3D#_=_", login.state);
        assert_eq!(pasted_callback(&login, &raw).unwrap(), "a+b=");
        for bad in [
            raw.replace("localhost", "localhost.example.org"),
            raw.replace("/callback?", "/other?"),
            raw.replace(&login.state, "wrong"),
            raw.replace("code=", "code=duplicate&code="),
            raw.replace("state=", "state=second&state="),
            raw.replace("code=", "error="),
            format!("{base}?state={}&code=", login.state),
        ] {
            assert!(pasted_callback(&login, &bad).is_err());
        }
    }
}
