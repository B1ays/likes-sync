//! OAuth 2.0 authorization-code flows with a loopback redirect.
//!
//! The user registers their own app and sets its redirect URI to [`REDIRECT_URI`].
//! * Reddit: "installed app" (no secret), `duration=permanent` for a refresh token.
//! * X: public client with PKCE (S256).

use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use likes_core::model::Platform;
use likes_core::secrets::Credential;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

pub const REDIRECT_PORT: u16 = 65010;
pub const REDIRECT_URI: &str = "http://127.0.0.1:65010/callback";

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
    if client_id.trim().is_empty() {
        bail!("set the OAuth client id of your {} app in Settings first", platform.title());
    }
    let state = random_token(16);
    let verifier = random_token(48);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = match platform {
        Platform::Reddit => url::Url::parse_with_params(
            "https://www.reddit.com/api/v1/authorize",
            &[
                ("client_id", client_id),
                ("response_type", "code"),
                ("state", &state),
                ("redirect_uri", REDIRECT_URI),
                ("duration", "permanent"),
                ("scope", "identity history read"),
            ],
        )?,
        Platform::X => url::Url::parse_with_params(
            "https://x.com/i/oauth2/authorize",
            &[
                ("response_type", "code"),
                ("client_id", client_id),
                ("redirect_uri", REDIRECT_URI),
                ("scope", "tweet.read users.read like.read bookmark.read offline.access"),
                ("state", &state),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
            ],
        )?,
    };
    url.set_fragment(None);
    Ok(PendingLogin { platform, client_id: client_id.to_string(), state, verifier, url: url.to_string() })
}

/// Listens on the loopback redirect and returns the authorization code.
pub async fn wait_for_code(login: &PendingLogin, timeout: Duration) -> Result<String> {
    let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT))
        .await
        .with_context(|| format!("port {REDIRECT_PORT} is busy"))?;
    tokio::time::timeout(timeout, async {
        loop {
            let (mut sock, _) = listener.accept().await?;
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await?;
            let req = String::from_utf8_lossy(&buf[..n]);
            let target = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
            if !target.starts_with("/callback") {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await;
                continue;
            }
            let url = url::Url::parse(&format!("http://127.0.0.1{target}"))?;
            let get = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
            let (body, result) = match (get("code"), get("state"), get("error")) {
                (_, _, Some(err)) => ("Authorization was denied. You can close this tab.", Err(anyhow::anyhow!("authorization denied: {err}"))),
                (Some(code), Some(state), _) if state == login.state => ("Likes Sync is connected. You can close this tab.", Ok(code)),
                _ => ("Invalid authorization response.", Err(anyhow::anyhow!("state mismatch"))),
            };
            let html = format!("<!doctype html><meta charset=utf-8><title>Likes Sync</title><p style='font:16px sans-serif;margin:40px'>{body}</p>");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                html.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            return result;
        }
    })
    .await
    .context("timed out waiting for the browser")?
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
}

async fn token_request(platform: Platform, client_id: &str, form: &[(&str, &str)]) -> Result<TokenResponse> {
    let http = crate::http::client()?;
    let req = match platform {
        Platform::Reddit => http
            .post("https://www.reddit.com/api/v1/access_token")
            .basic_auth(client_id, Some(""))
            .form(form),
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
        bail!("token endpoint returned {status}: {}", crate::http::truncate(&text, 300));
    }
    serde_json::from_str(&text).with_context(|| format!("token response: {}", crate::http::truncate(&text, 200)))
}

fn credential(t: TokenResponse, previous_refresh: Option<String>) -> Credential {
    Credential {
        access_token: Some(t.access_token),
        refresh_token: t.refresh_token.or(previous_refresh),
        expires_at: t.expires_in.map(|s| chrono::Utc::now().timestamp() + s),
        ..Default::default()
    }
}

pub async fn exchange_code(login: &PendingLogin, code: &str) -> Result<Credential> {
    let mut form = vec![("grant_type", "authorization_code"), ("code", code), ("redirect_uri", REDIRECT_URI)];
    if login.platform == Platform::X {
        form.push(("code_verifier", &login.verifier));
    }
    Ok(credential(token_request(login.platform, &login.client_id, &form).await?, None))
}

/// True when the access token expires within 5 minutes.
pub fn needs_refresh(c: &Credential) -> bool {
    c.expires_at.is_some_and(|t| t - chrono::Utc::now().timestamp() < 300)
}

pub async fn refresh(platform: Platform, client_id: &str, c: &Credential) -> Result<Credential> {
    let rt = c.refresh_token.clone().context("no refresh token; log in again")?;
    let t = token_request(platform, client_id, &[("grant_type", "refresh_token"), ("refresh_token", &rt)]).await?;
    let mut new = credential(t, Some(rt));
    new.username = c.username.clone();
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_authorize_urls() {
        let r = begin(Platform::Reddit, "cid").unwrap();
        assert!(r.url.starts_with("https://www.reddit.com/api/v1/authorize?client_id=cid"));
        assert!(r.url.contains("duration=permanent"));
        let x = begin(Platform::X, "xid").unwrap();
        assert!(x.url.contains("code_challenge_method=S256"));
        assert!(x.url.contains("bookmark.read"));
        assert!(begin(Platform::X, " ").is_err());
    }

    #[tokio::test]
    async fn loopback_receives_code() {
        let login = begin(Platform::X, "xid").unwrap();
        let state = login.state.clone();
        let waiter = tokio::spawn(async move { wait_for_code(&login, Duration::from_secs(5)).await });
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", REDIRECT_PORT)).await.unwrap();
        s.write_all(format!("GET /callback?code=abc&state={state} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(waiter.await.unwrap().unwrap(), "abc");
    }
}
