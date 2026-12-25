//! OAuth 2.0 authorization-code flows with a loopback redirect.
//!
//! The user registers their own app and sets its redirect URI to [`likes_core::service::OAuthLogin::redirect_uri`].
//! * Reddit: "installed app" (no secret), `duration=permanent` for a refresh token.
//! * X: public client with PKCE (S256).

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use likes_core::model::Platform;
use likes_core::secrets::Credential;
use likes_core::t;
use serde::Deserialize;
use sha2::{Digest, Sha256};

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

pub fn begin_tumblr_server(client_id: &str) -> Result<PendingLogin> {
    build_login(Platform::Tumblr, client_id, format!("server-{}", random_token(16)))
}

fn build_login(platform: Platform, client_id: &str, state: String) -> Result<PendingLogin> {
    let app = platform
        .oauth_login()
        .with_context(|| format!("{} has no OAuth sign-in", platform.title()))?;
    if client_id.trim().is_empty() {
        bail!(t!(error.enter_client_id, service = platform.title()));
    }
    let verifier = random_token(48);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = match platform {
        Platform::Reddit => url::Url::parse_with_params(
            "https://www.reddit.com/api/v1/authorize",
            &[
                ("client_id", client_id),
                ("response_type", "code"),
                ("state", &state),
                ("redirect_uri", app.redirect_uri),
                ("duration", "permanent"),
                ("scope", "identity history read"),
            ],
        )?,
        Platform::Tumblr => url::Url::parse_with_params(
            "https://www.tumblr.com/oauth2/authorize",
            &[
                ("client_id", client_id),
                ("response_type", "code"),
                ("redirect_uri", app.redirect_uri),
                ("scope", "basic offline_access"),
                ("state", &state),
            ],
        )?,
        Platform::Bluesky | Platform::Pixiv | Platform::GooglePhotos => {
            bail!("{} has no OAuth sign-in", platform.title())
        }
        Platform::X => url::Url::parse_with_params(
            "https://x.com/i/oauth2/authorize",
            &[
                ("response_type", "code"),
                ("client_id", client_id),
                ("redirect_uri", app.redirect_uri),
                ("scope", "tweet.read users.read like.read bookmark.read offline.access"),
                ("state", &state),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
            ],
        )?,
    };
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
pub fn tumblr_callback(login: &PendingLogin, raw: &str) -> Result<String, &'static str> {
    let invalid = t!(error.copy_whole_address);
    let raw = raw.trim();
    if raw.len() > 8192
        || raw.split_once('?').map(|(base, _)| base)
            != Platform::Tumblr.oauth_login().map(|o| o.redirect_uri)
    {
        return Err(invalid);
    }
    let url = url::Url::parse(raw).map_err(|_| invalid)?;
    let mut code = None;
    let mut state = None;
    let mut denied = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" if code.is_none() => code = Some(value.into_owned()),
            "state" if state.is_none() => state = Some(value.into_owned()),
            "code" | "state" => return Err(invalid),
            "error" => denied = true,
            _ => {}
        }
    }
    if denied {
        return Err(t!(error.tumblr_denied));
    }
    if login.platform != Platform::Tumblr || state.as_deref() != Some(&login.state) {
        return Err(t!(error.other_attempt));
    }
    code.filter(|v| !v.trim().is_empty()).ok_or(invalid)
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
    let http = crate::http::client()?;
    let req = match platform {
        Platform::Reddit => http
            .post("https://www.reddit.com/api/v1/access_token")
            .basic_auth(client_id, Some(""))
            .form(form),
        Platform::Tumblr => {
            let mut f = form.to_vec();
            f.push(("client_id", client_id));
            f.push(("client_secret", secret.context("Tumblr Secret Key required")?));
            http.post("https://api.tumblr.com/v2/oauth2/token").form(&f)
        }
        Platform::Bluesky | Platform::Pixiv | Platform::GooglePhotos => {
            bail!("{} has no OAuth sign-in", platform.title())
        }
        Platform::X => {
            let mut f = form.to_vec();
            f.push(("client_id", client_id));
            http.post("https://api.x.com/2/oauth2/token").form(&f)
        }
    };
    let resp = req.send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        if platform == Platform::Tumblr && matches!(status.as_u16(), 400 | 401 | 403) {
            return Err(crate::ProviderError::Auth(format!("Tumblr OAuth: {status}")).into());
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
    let app = login.platform.oauth_login().context("no OAuth sign-in")?;
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", app.redirect_uri),
    ];
    if login.platform == Platform::X {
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

pub async fn refresh(platform: Platform, client_id: &str, c: &Credential) -> Result<Credential> {
    if platform == Platform::Bluesky {
        return crate::bluesky::refresh(c).await;
    }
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
        let t = begin(Platform::Tumblr, "cid").unwrap();
        assert!(t.url.starts_with("https://www.tumblr.com/oauth2/authorize?"));
        assert!(t.url.contains("scope=basic+offline_access"));
        assert!(t.url.contains(&t.state));
        let r = begin(Platform::Reddit, "cid").unwrap();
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
        let login = begin(Platform::Tumblr, "cid").unwrap();
        let base = Platform::Tumblr.oauth_login().unwrap().redirect_uri;
        let raw = format!("{base}?state={}&code=a%2Bb%3D#_=_", login.state);
        assert_eq!(tumblr_callback(&login, &raw).unwrap(), "a+b=");
        for bad in [
            raw.replace("localhost", "localhost.example.org"),
            raw.replace("/callback?", "/other?"),
            raw.replace(&login.state, "wrong"),
            raw.replace("code=", "code=duplicate&code="),
            raw.replace("state=", "state=second&state="),
            raw.replace("code=", "error="),
            format!("{base}?state={}&code=", login.state),
        ] {
            assert!(tumblr_callback(&login, &bad).is_err());
        }
    }
}
