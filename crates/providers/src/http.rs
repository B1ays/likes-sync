use std::time::Duration;

use reqwest::header::{HeaderMap, RETRY_AFTER};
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
        StatusCode::TOO_MANY_REQUESTS => Err(ProviderError::RateLimited(wait(resp.headers()))),
        _ => {
            let body = resp.text().await.unwrap_or_default();
            Err(ProviderError::Other(anyhow::anyhow!("HTTP {status}: {}", truncate(&body, 300))))
        }
    }
}

/// How long to leave the service alone, if that is what the answer asks for.
pub fn asked_to_wait(resp: &Response) -> Option<Duration> {
    let asks = match resp.status() {
        StatusCode::TOO_MANY_REQUESTS => true,
        StatusCode::SERVICE_UNAVAILABLE => resp.headers().contains_key(RETRY_AFTER),
        _ => false,
    };
    asks.then(|| wait(resp.headers()))
}

fn wait(h: &HeaderMap) -> Duration {
    let text = |name: &str| h.get(name)?.to_str().ok();
    let now = chrono::Utc::now().timestamp();
    let until = |time: i64| (time - now).max(1) as u64;
    let secs = text("retry-after")
        .and_then(|v| {
            // seconds or a date
            let date = || chrono::DateTime::parse_from_rfc2822(v).ok();
            v.parse().ok().or_else(|| date().map(|d| until(d.timestamp())))
        })
        .or_else(|| {
            // X, Bluesky: absolute unix time; Reddit: seconds remaining (float)
            let reset = text("x-rate-limit-reset").or_else(|| text("ratelimit-reset"))?;
            reset.parse().ok().map(until)
        })
        .or_else(|| text("x-ratelimit-reset")?.parse::<f64>().ok().map(|s| s as u64))
        .unwrap_or(60);
    Duration::from_secs(secs.clamp(1, 3600))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_to_wait() {
        let secs = |name: &'static str, value: String| {
            let mut h = HeaderMap::new();
            h.insert(name, value.parse().unwrap());
            wait(&h).as_secs()
        };
        assert_eq!(wait(&HeaderMap::new()).as_secs(), 60);
        assert_eq!(secs("retry-after", "7".into()), 7);
        assert_eq!(secs("retry-after", "0".into()), 1);
        assert_eq!(secs("retry-after", "999999".into()), 3600);
        assert_eq!(secs("retry-after", "soon".into()), 60);
        assert_eq!(secs("x-ratelimit-reset", "12.5".into()), 12);
        let at = chrono::Utc::now() + chrono::Duration::seconds(120);
        let date = at.format("%a, %d %b %Y %H:%M:%S GMT").to_string();
        assert!((115..=121).contains(&secs("retry-after", date)));
        assert_eq!(secs("retry-after", "Thu, 01 Jan 2015 00:00:00 GMT".into()), 1);
        assert!((115..=121).contains(&secs("x-rate-limit-reset", at.timestamp().to_string())));
    }
}
