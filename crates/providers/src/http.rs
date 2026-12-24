use std::time::Duration;

use reqwest::{Response, StatusCode};

use crate::error::{ProviderError, Result};

pub fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(crate::BROWSER_UA)
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(15))
        .gzip(true)
        .build()
}

/// Maps HTTP status codes to provider errors.
pub async fn check(resp: Response) -> Result<Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            let body = resp.text().await.unwrap_or_default();
            Err(ProviderError::Auth(format!("{status}: {}", truncate(&body, 300))))
        }
        StatusCode::TOO_MANY_REQUESTS => {
            let h = resp.headers();
            let now = chrono::Utc::now().timestamp();
            let wait = h
                .get("retry-after")
                .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                .or_else(|| {
                    // X, Bluesky: absolute unix time; Reddit: seconds remaining (float)
                    let reset = h
                        .get("x-rate-limit-reset")
                        .or_else(|| h.get("ratelimit-reset"))?
                        .to_str()
                        .ok()?
                        .parse::<i64>()
                        .ok()?;
                    Some((reset - now).max(1) as u64)
                })
                .or_else(|| {
                    h.get("x-ratelimit-reset")?.to_str().ok()?.parse::<f64>().ok().map(|s| s as u64)
                })
                .unwrap_or(60);
            Err(ProviderError::RateLimited(Duration::from_secs(wait.clamp(1, 3600))))
        }
        _ => {
            let body = resp.text().await.unwrap_or_default();
            Err(ProviderError::Other(anyhow::anyhow!("HTTP {status}: {}", truncate(&body, 300))))
        }
    }
}

pub fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

pub fn cookie_header<'a>(cookies: impl IntoIterator<Item = (&'a String, &'a String)>) -> String {
    cookies.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
}
