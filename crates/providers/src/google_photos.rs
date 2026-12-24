//! Read-only Google Photos website integration. Protocol based on xob0t's
//! google_photos_web_client (MIT); no browser process is needed for sync.
use std::time::Duration;

use async_trait::async_trait;
use likes_core::model::*;
use likes_core::secrets::Credential;
use reqwest::header::{COOKIE, HeaderValue, REFERER};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use url::Url;

use crate::{Page, Provider, ProviderError, Result};

const SITE: &str = "https://photos.google.com";
const PAGE: usize = 200;

pub struct GooglePhotos {
    http: reqwest::Client,
    cookies: HeaderValue,
    context: OnceCell<Context>,
}

struct Context {
    sid: String,
    build: String,
    csrf: String,
    endpoint: Url,
    name: String,
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    token: String,
    timestamp: Option<i64>,
}

fn parse_error(message: &str) -> ProviderError {
    ProviderError::Parse(format!("Google Photos: {message}"))
}

fn text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

fn integer(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}

fn photos_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("photos.google.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

fn download_host(url: &Url) -> bool {
    photos_host(url)
        || (url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().is_some_and(|h| h.ends_with(".googleusercontent.com")))
}

fn validated_download(url: &str) -> Result<Url> {
    let url = Url::parse(url)
        .or_else(|_| Url::parse(SITE).and_then(|b| b.join(url)))
        .map_err(|_| parse_error("invalid download address"))?;
    if !download_host(&url) {
        return Err(parse_error("unexpected download host"));
    }
    Ok(url)
}

impl GooglePhotos {
    pub fn new(cred: Credential) -> anyhow::Result<Self> {
        let site = Platform::GooglePhotos.site_login().unwrap();
        anyhow::ensure!(
            site.signed_in(&cred.cookies),
            ProviderError::Auth("Google Photos session missing".into())
        );
        // Never attach Google account cookies to a CDN or follow a redirect with them.
        let mut cookies = HeaderValue::from_str(&crate::http::cookie_header(
            cred.cookies.iter().filter(|(k, _)| {
                site.cookies.contains(&k.as_str()) || site.optional_cookies.contains(&k.as_str())
            }),
        ))
        .map_err(|_| anyhow::anyhow!("invalid Google Photos cookies"))?;
        cookies.set_sensitive(true);
        let http = reqwest::Client::builder()
            .user_agent(crate::BROWSER_UA)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(180))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { http, cookies, context: OnceCell::new() })
    }

    async fn context(&self) -> Result<&Context> {
        self.context
            .get_or_try_init(|| async {
                let mut url = Url::parse(SITE).unwrap();
                for _ in 0..5 {
                    let resp = self
                        .http
                        .get(url.clone())
                        .header(COOKIE, self.cookies.clone())
                        .send()
                        .await
                        .map_err(|e| e.without_url())?;
                    if resp.status().is_redirection() {
                        let location = resp
                            .headers()
                            .get(reqwest::header::LOCATION)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| url.join(v).ok())
                            .ok_or_else(|| parse_error("redirect without address"))?;
                        if !photos_host(&location) {
                            return Err(ProviderError::Auth(
                                "sign in again to Google Photos".into(),
                            ));
                        }
                        url = location;
                        continue;
                    }
                    let resp = status(resp)?;
                    let page = resp.text().await.map_err(|e| e.without_url())?;
                    return parse_context(&page);
                }
                Err(parse_error("too many redirects"))
            })
            .await
    }

    async fn rpc(&self, rpc: &str, data: Value) -> Result<Value> {
        let c = self.context().await?;
        let payload = json!([[[rpc, data.to_string(), null, "generic"]]]).to_string();
        let response = self
            .http
            .post(c.endpoint.clone())
            .header(COOKIE, self.cookies.clone())
            .header(REFERER, format!("{SITE}/"))
            .query(&[
                ("rpcids", rpc),
                ("source-path", "/"),
                ("f.sid", &c.sid),
                ("bl", &c.build),
                ("rt", "c"),
            ])
            .form(&[("f.req", &payload), ("at", &c.csrf)])
            .send()
            .await
            .map_err(|e| e.without_url())?;
        let body = status(response)?.text().await.map_err(|e| e.without_url())?;
        parse_rpc(&body, rpc)
    }

    /// Resolve on every attempt: signed media addresses expire and must not be stored in SQLite.
    /// A redirect to a CDN does not receive session cookies.
    pub async fn download_original(&self, key: &str) -> Result<Vec<u8>> {
        if !valid_key(key) {
            return Err(parse_error("invalid media identifier"));
        }
        let data = self.rpc("VrseUb", json!([key, null, null, null, null])).await?;
        let mut url = original_address(&data)?;
        for _ in 0..6 {
            let mut req = self.http.get(url.clone()).header(REFERER, format!("{SITE}/"));
            if photos_host(&url) {
                req = req.header(COOKIE, self.cookies.clone());
            }
            let resp = req.send().await.map_err(|e| e.without_url())?;
            if resp.status().is_redirection() {
                let next = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| url.join(v).ok())
                    .ok_or_else(|| parse_error("invalid original redirect"))?;
                if !download_host(&next) {
                    return Err(parse_error("unexpected original redirect host"));
                }
                url = next;
                continue;
            }
            let resp = status(resp)?;
            return resp.bytes().await.map(|b| b.to_vec()).map_err(|e| e.without_url().into());
        }
        Err(parse_error("too many original redirects"))
    }
}

fn original_address(data: &Value) -> Result<Url> {
    if let Some(path) = text(&data[7]).or_else(|| text(&data[1])) {
        return validated_download(path);
    }
    // The full-size download suffix is used by the website when the original link is absent.
    let base =
        text(&data[0][1][0]).ok_or_else(|| parse_error("original download not available"))?;
    validated_download(&format!("{base}=d"))
}

fn status(resp: reqwest::Response) -> Result<reqwest::Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    // Never log a private URL or a response body from Google.
    if status.as_u16() == 429 {
        let wait = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
            .unwrap_or(60);
        return Err(ProviderError::RateLimited(Duration::from_secs(wait.clamp(1, 3600))));
    }
    if matches!(status.as_u16(), 401 | 403) || status.is_redirection() {
        return Err(ProviderError::Auth(format!("Google Photos session rejected (HTTP {status})")));
    }
    Err(ProviderError::Other(anyhow::anyhow!("Google Photos HTTP {status}")))
}

fn parse_context(page: &str) -> Result<Context> {
    let start = page
        .find("window.WIZ_global_data")
        .ok_or_else(|| parse_error("sign-in page or changed website"))?;
    let rest = &page[start..];
    let (_, after) = rest.split_once('=').ok_or_else(|| parse_error("missing site data"))?;
    let mut de = serde_json::Deserializer::from_str(after.trim_start());
    let value = Value::deserialize(&mut de).map_err(|_| parse_error("invalid site data"))?;
    let field = |key| {
        text(&value[key])
            .map(str::to_owned)
            .ok_or_else(|| parse_error("required site data missing"))
    };
    let prefix = field("Im6cmf")?;
    let endpoint = Url::parse(SITE)
        .unwrap()
        .join(&format!("{}/data/batchexecute", prefix.trim_end_matches('/')))
        .map_err(|_| parse_error("invalid RPC address"))?;
    if !photos_host(&endpoint) {
        return Err(parse_error("unexpected RPC host"));
    }
    Ok(Context {
        sid: field("FdrFJe")?,
        build: field("cfb2h")?,
        csrf: field("SNlM0e")?,
        endpoint,
        name: field("oPEP7c")?,
    })
}

fn parse_rpc(body: &str, rpc: &str) -> Result<Value> {
    for line in body.lines().filter(|l| l.contains("wrb.fr")) {
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        if let Some(rows) = value.as_array() {
            for row in rows {
                if row[0] == "wrb.fr" && row[1] == rpc {
                    let inner = text(&row[2]).ok_or_else(|| parse_error("RPC rejected"))?;
                    return serde_json::from_str(inner)
                        .map_err(|_| parse_error("invalid RPC data"));
                }
            }
        }
    }
    Err(parse_error("missing RPC response"))
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 512
        && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn parse_page(data: &Value) -> Result<Page> {
    let rows = match data[0].as_array() {
        Some(rows) => rows,
        None if data.as_array().is_some_and(|a| !a.is_empty())
            && data[0].is_null()
            && data[1].is_null() =>
        {
            return Ok(Page::default());
        }
        None => return Err(parse_error("missing media list")),
    };
    let mut posts = Vec::with_capacity(rows.len());
    for row in rows {
        let key = text(&row[0])
            .filter(|k| valid_key(k))
            .ok_or_else(|| parse_error("invalid library media key"))?;
        let meta = row.as_array().and_then(|r| r.last()).unwrap_or(&Value::Null);
        let kind = if !meta["76647426"][0].is_null() { MediaKind::Video } else { MediaKind::Image };
        let url = format!("{SITE}/photo/{key}");
        let description = text(&meta["396644657"][0]).unwrap_or_default();
        posts.push(Post {
            platform: Platform::GooglePhotos,
            id: key.into(),
            author: "Google Photos".into(),
            title: description.into(),
            permalink: url.clone(),
            created_at: integer(&row[2]).and_then(chrono::DateTime::from_timestamp_millis),
            community: None,
            nsfw: false,
            media: vec![MediaRef { url, kind }],
        });
    }
    let next = text(&data[1]).map(|token| {
        serde_json::to_string(&Cursor { token: token.to_owned(), timestamp: integer(&data[2]) })
            .expect("cursor")
    });
    if rows.is_empty() && next.is_some() {
        return Err(parse_error("empty page with continuation"));
    }
    Ok(Page { posts, next })
}

#[async_trait]
impl Provider for GooglePhotos {
    fn platform(&self) -> Platform {
        Platform::GooglePhotos
    }
    async fn whoami(&self) -> Result<String> {
        let name = self.context().await?.name.clone();
        self.fetch_page(Source::GooglePhotosLibrary, None).await?;
        Ok(name)
    }
    async fn fetch_page(&self, source: Source, cursor: Option<String>) -> Result<Page> {
        if source != Source::GooglePhotosLibrary {
            return Err(parse_error("unsupported source"));
        }
        let cursor = cursor
            .map(|c| serde_json::from_str::<Cursor>(&c))
            .transpose()
            .map_err(|_| parse_error("invalid cursor"))?;
        let data = self
            .rpc(
                "lcxiM",
                json!([
                    cursor.as_ref().map(|c| &c.token),
                    cursor.as_ref().and_then(|c| c.timestamp),
                    PAGE,
                    null,
                    1,
                    3
                ]),
            )
            .await?;
        parse_page(&data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_page_uses_stable_ids_and_cursor() {
        let data = json!([[ ["abc_123", ["https://lh3.googleusercontent.com/secret", 100, 100], 1700000000000i64, "hash", 0, 0, {"396644657":["text"]}], ["video-2", null, 1700000000001i64, null, null, null, {"76647426":[1000]}] ], "next", "1700000000000"]);
        let p = parse_page(&data).unwrap();
        assert_eq!(p.posts[0].media[0].url, "https://photos.google.com/photo/abc_123");
        assert_eq!(p.posts[1].media[0].kind, MediaKind::Video);
        assert_eq!(p.posts[0].title, "text");
        let c: Cursor = serde_json::from_str(&p.next.unwrap()).unwrap();
        assert_eq!(c.token, "next");
        assert_eq!(c.timestamp, Some(1700000000000));
    }
    #[test]
    fn rpc_framing_and_malformed_pages() {
        let body =
            format!(")]}}'\n\n123\n{}", json!([["wrb.fr", "lcxiM", "[[],null,null]"], ["di", 1]]));
        assert!(parse_page(&parse_rpc(&body, "lcxiM").unwrap()).unwrap().posts.is_empty());
        assert!(parse_page(&json!([[], "loop"])).is_err());
        assert!(parse_page(&json!(null)).is_err());
        assert!(parse_page(&json!([null, null])).unwrap().posts.is_empty());
        assert!(parse_rpc(&body, "another").is_err());
    }
    #[test]
    fn download_domains_are_restricted() {
        assert_eq!(
            original_address(&json!([["id", ["https://lh3.googleusercontent.com/abc"]]]))
                .unwrap()
                .as_str(),
            "https://lh3.googleusercontent.com/abc=d"
        );
        assert!(validated_download("https://lh3.googleusercontent.com/a").is_ok());
        assert!(validated_download("/a").is_ok());
        for url in [
            "https://photos.google.com.evil.example/a",
            "https://a.googleusercontent.com.evil.example/a",
            "http://photos.google.com/a",
            "https://x@photos.google.com/a",
            "https://photos.google.com:444/a",
        ] {
            assert!(validated_download(url).is_err());
        }
    }
    #[test]
    fn context_is_parsed_without_evaluating_script() {
        let html = "<script>window.WIZ_global_data = {\"FdrFJe\":\"sid\",\"cfb2h\":\"build\",\"SNlM0e\":\"csrf\",\"Im6cmf\":\"/u/0/_\",\"oPEP7c\":\"name\"};</script>";
        let c = parse_context(html).unwrap();
        assert_eq!(c.name, "name");
        assert_eq!(c.endpoint.as_str(), "https://photos.google.com/u/0/_/data/batchexecute");
        assert!(parse_context("<html>login</html>").is_err());
        assert!(parse_context(&html.replace("/u/0/_", "//malicious.example")).is_err());
    }
}
