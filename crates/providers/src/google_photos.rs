//! Read-only Google Photos website integration. Protocol based on xob0t's
//! google_photos_web_client (MIT); no browser process is needed for sync.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use likes_core::model::*;
use likes_core::secrets::Credential;
use likes_core::t;
use reqwest::cookie::{CookieStore, Jar};
use reqwest::header::{COOKIE, REFERER};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use url::Url;

use crate::google_traffic::RequestClass;
use crate::{Page, Provider, ProviderError, Result};

const SITE: &str = "https://photos.google.com";
const MEDIA_SITE: &str = "https://photos.fife.usercontent.google.com";
const PAGE: usize = 200;

pub struct GooglePhotos {
    http: reqwest::Client,
    public_http: reqwest::Client,
    jar: Arc<Jar>,
    context: OnceCell<Context>,
    // These private, potentially signed addresses exist only for this run.
    media: RwLock<HashMap<String, ScannedMedia>>,
    rpc_failures: AtomicUsize,
    // 0: primary source path, 1: one root probe in flight, 2: root works, 3: root failed.
    item_source: AtomicU8,
}

#[derive(Clone, Default)]
struct ScannedMedia {
    base: Option<Url>,
    dimensions: Option<(u32, u32)>,
}

struct Context {
    sid: String,
    build: String,
    csrf: String,
    endpoint: Url,
    source_path: String,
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

fn media_session_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("photos.fife.usercontent.google.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

fn download_host(url: &Url) -> bool {
    photos_host(url) || cdn_host(url)
}

fn cdn_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|h| {
            matches!(
                h,
                "photos.fife.usercontent.google.com"
                    | "lh3.google.com"
                    | "lh3.googleusercontent.com"
                    | "lh4.googleusercontent.com"
                    | "lh5.googleusercontent.com"
                    | "lh6.googleusercontent.com"
                    | "photos.googleusercontent.com"
                    | "video-downloads.googleusercontent.com"
            )
        })
}

fn validated_download(url: &str) -> Result<Url> {
    let url = Url::parse(url)
        .or_else(|e| {
            if url.starts_with('/') { Url::parse(SITE).and_then(|b| b.join(url)) } else { Err(e) }
        })
        .map_err(|_| parse_error("invalid download address"))?;
    if !download_host(&url) || url.fragment().is_some() {
        return Err(parse_error("unexpected download host"));
    }
    Ok(url)
}

/// Base URLs in timeline rows are raw media addresses. Only the known CDN
/// full-download suffix is used; do not silently save a resized thumbnail.
fn base_download(base: &Url) -> Result<Url> {
    if !cdn_host(base) || base.fragment().is_some() {
        return Err(parse_error("unexpected media base host"));
    }
    let mut url = base.clone();
    let path = base.path();
    if path == "/" || path.ends_with('/') {
        return Err(parse_error("missing media path"));
    }
    if let Some((stem, suffix)) = path.rsplit_once('=') {
        // A known display-size suffix may be present. Do not append a second
        // image transform or alter an unknown signed file path.
        if suffix == "d" {
            return Ok(url);
        }
        if !matches!(suffix.as_bytes().first(), Some(b'w' | b'h' | b's'))
            || !suffix.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        {
            return Err(parse_error("unknown media size suffix"));
        }
        url.set_path(&format!("{stem}=d"));
    } else {
        url.set_path(&format!("{path}=d"));
    }
    Ok(url)
}

// These are Google-wide account cookies (the browser sends them to .google.com
// services). A raw Photos page header does not prove that host-only cookies
// belong to the media origin: never replay OSID, COMPASS, or arbitrary cookies
// there. The exact Photos image service alone can receive this shared subset.
fn shared_google_cookie(name: &str) -> bool {
    matches!(
        name,
        "SID"
            | "HSID"
            | "SSID"
            | "APISID"
            | "SAPISID"
            | "SIDCC"
            | "__Secure-1PSID"
            | "__Secure-3PSID"
            | "__Secure-1PAPISID"
            | "__Secure-3PAPISID"
            | "__Secure-1PSIDTS"
            | "__Secure-3PSIDTS"
            | "__Secure-1PSIDCC"
            | "__Secure-3PSIDCC"
    )
}

fn photo_cookie_jar(cookies: &std::collections::BTreeMap<String, String>) -> Arc<Jar> {
    let jar = Arc::new(Jar::default());
    let url = Url::parse(SITE).unwrap();
    let media = Url::parse(MEDIA_SITE).unwrap();
    let media_prefix = likes_core::links::GOOGLE_PHOTOS_MEDIA_COOKIE_PREFIX;
    for (name, value) in cookies {
        if name.starts_with(media_prefix) {
            // An explicit media header is applied in a second pass; never send it to the page.
            continue;
        }
        let cookie = format!("{name}={value}; Path=/; Secure");
        // Host-only cookies: page session on Photos; only shared account names on
        // the exact Google Photos media origin. No cookies to ordinary CDNs.
        jar.add_cookie_str(&cookie, &url);
        if shared_google_cookie(name) {
            jar.add_cookie_str(&cookie, &media);
        }
    }
    for (name, value) in cookies {
        if let Some(media_name) = name.strip_prefix(media_prefix) {
            if !media_name.is_empty() {
                jar.add_cookie_str(&format!("{media_name}={value}; Path=/; Secure"), &media);
            }
        }
    }
    jar
}

impl GooglePhotos {
    pub fn new(cred: Credential) -> anyhow::Result<Self> {
        let site = Platform::GooglePhotos.site_login().unwrap();
        anyhow::ensure!(
            site.signed_in(&cred.cookies),
            ProviderError::Auth("Google Photos session missing".into())
        );
        let jar = photo_cookie_jar(&cred.cookies);
        let client = || {
            reqwest::Client::builder()
                .user_agent(crate::BROWSER_UA)
                .connect_timeout(Duration::from_secs(15))
                .timeout(Duration::from_secs(180))
                .redirect(reqwest::redirect::Policy::none())
                // Every retry must pass the shared budget rather than silently
                // starting a second HTTP request inside reqwest.
                .retry(reqwest::retry::never())
        };
        let http = client().cookie_provider(jar.clone()).build()?;
        let public_http = client().build()?;
        Ok(Self {
            http,
            public_http,
            jar,
            context: OnceCell::new(),
            media: RwLock::new(HashMap::new()),
            rpc_failures: AtomicUsize::new(0),
            item_source: AtomicU8::new(0),
        })
    }

    fn photo_request(
        &self,
        request: reqwest::RequestBuilder,
        url: &Url,
    ) -> reqwest::RequestBuilder {
        // Google may set a refreshed OSID/COMPASS while the page is loaded. The jar
        // tracks that response, and the complete header is attached only to Photos.
        debug_assert!(photos_host(url) || media_session_host(url));
        if let Some(mut value) = self.jar.cookies(url) {
            value.set_sensitive(true);
            request.header(COOKIE, value)
        } else {
            request
        }
    }

    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        authenticated: bool,
        class: RequestClass,
    ) -> Result<reqwest::Response> {
        let traffic = crate::google_traffic::shared();
        let epoch = traffic.admit(class).await?;
        let response = request.send().await.map_err(|e| e.without_url())?;
        let (status, retry) = (
            response.status(),
            response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| crate::google_traffic::retry_after(v, chrono::Utc::now())),
        );
        if let Some(minimum) = overload_pause(status, retry) {
            tracing::warn!("Google Photos: pausing HTTP requests after status {status}");
            return Err(ProviderError::RateLimited(traffic.reject(retry, minimum)));
        }
        // An ordinary authenticated 403 is an access refusal, not proof of
        // throttling. Defer this item without retrying it via another route;
        // the download circuit still stops consecutive failures.
        if authenticated && status == reqwest::StatusCode::FORBIDDEN {
            return Err(ProviderError::Deferred("Google Photos HTTP 403 (access refused)".into()));
        }
        if status.is_success() {
            traffic.success(epoch);
        }
        Ok(response)
    }

    async fn context(&self) -> Result<&Context> {
        self.context
            .get_or_try_init(|| async {
                let mut url = Url::parse("https://photos.google.com/u/0/").unwrap();
                for _ in 0..5 {
                    let resp = self
                        .send(
                            self.photo_request(self.http.get(url.clone()), &url),
                            true,
                            RequestClass::Metadata,
                        )
                        .await?;
                    if resp.status().is_redirection() {
                        let location = resp
                            .headers()
                            .get(reqwest::header::LOCATION)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| url.join(v).ok())
                            .ok_or_else(|| parse_error("redirect without address"))?;
                        if !photos_host(&location) {
                            return Err(if sign_in_redirect(&location) {
                                ProviderError::Auth(t!(error.google_photos_session).into())
                            } else {
                                parse_error("unexpected account-page redirect")
                            });
                        }
                        url = location;
                        continue;
                    }
                    let resp = status(resp)?;
                    let page = resp.text().await.map_err(|e| e.without_url())?;
                    return parse_context(&page, url.path());
                }
                Err(parse_error("too many redirects"))
            })
            .await
    }

    async fn rpc(&self, rpc: &str, data: Value) -> Result<Value> {
        self.rpc_at(rpc, data, None).await
    }

    async fn rpc_at(&self, rpc: &str, data: Value, source: Option<&str>) -> Result<Value> {
        let c = self.context().await?;
        let id = if rpc == "VrseUb" {
            format!("{:032x}", rand::random::<u128>())
        } else {
            "generic".into()
        };
        let payload = json!([[[rpc, data.to_string(), null, id]]]).to_string();
        let request = self
            .photo_request(self.http.post(c.endpoint.clone()), &c.endpoint)
            .header(REFERER, format!("{SITE}/"))
            .query(&[
                ("rpcids", rpc),
                ("source-path", source.unwrap_or(c.source_path.as_str())),
                ("f.sid", &c.sid),
                ("bl", &c.build),
                ("rt", "c"),
            ])
            .form(&[("f.req", &payload), ("at", &c.csrf)]);
        let response = self.send(request, true, RequestClass::Metadata).await?;
        if response.status().is_redirection()
            && response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| c.endpoint.join(v).ok())
                .is_some_and(|url| sign_in_redirect(&url))
        {
            return Err(ProviderError::Auth(t!(error.google_photos_session).into()));
        }
        let body = status(response)?.text().await.map_err(|e| e.without_url())?;
        parse_rpc(&body, rpc)
    }

    async fn item_info(&self, key: &str) -> Result<Value> {
        let data = json!([key, null, null, null, null]);
        if self.item_source.load(Ordering::Relaxed) == 2 {
            return self.rpc_at("VrseUb", data, Some("/")).await;
        }
        let result = self.rpc("VrseUb", data.clone()).await;
        // The reference client uses source-path=/ for the primary account. Keep
        // the successful timeline route untouched; try root only once on an
        // item-info rejection and remember it if it actually works.
        if matches!(&result, Err(ProviderError::Parse(msg)) if msg == "Google Photos: RPC rejected")
            && self.context().await?.source_path != "/"
            && self.item_source.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed).is_ok()
        {
            let root = self.rpc_at("VrseUb", data, Some("/")).await;
            self.item_source.store(if root.is_ok() { 2 } else { 3 }, Ordering::Relaxed);
            return root;
        }
        result
    }

    /// Reuse the timeline's validated CDN address instead of making an RPC for
    /// every picture. Never write signed URLs to a database or logs.
    pub async fn download_original(&self, key: &str) -> Result<Vec<u8>> {
        if !valid_key(key) {
            return Err(parse_error("invalid media identifier"));
        }
        let cached = self.media.read().unwrap().get(key).cloned().unwrap_or_default();
        resolve_original(
            cached,
            &self.rpc_failures,
            |url, dimensions| self.get_image(url, dimensions),
            || self.item_info(key),
        )
        .await
    }

    async fn get_image(&self, mut url: Url, dimensions: Option<(u32, u32)>) -> Result<Vec<u8>> {
        for _ in 0..6 {
            if !download_host(&url) || url.fragment().is_some() {
                return Err(parse_error("unexpected original redirect host"));
            }
            let page_host = photos_host(&url);
            let authenticated = page_host || media_session_host(&url);
            let req = if authenticated {
                self.photo_request(self.http.get(url.clone()), &url)
            } else {
                // The CDN client has no cookie jar at all.
                self.public_http.get(url.clone())
            }
            .header(REFERER, format!("{SITE}/"));
            // The account site and its RPCs always use the metadata budget. Only
            // validated image/CDN requests use the download budget; redirects are
            // classified again at each new destination.
            let class = if page_host { RequestClass::Metadata } else { RequestClass::Image };
            let resp = self.send(req, authenticated, class).await?;
            if resp.status().is_redirection() {
                let next = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| url.join(v).ok())
                    .ok_or_else(|| parse_error("invalid original redirect"))?;
                if sign_in_redirect(&next) {
                    if authenticated {
                        return Err(ProviderError::Auth(t!(error.google_photos_session).into()));
                    }
                    return Err(parse_error("CDN address redirected to sign-in"));
                }
                if !download_host(&next) {
                    // Report only a recognized Google host, never its path, query,
                    // private identifiers or any non-Google subdomain.
                    let host = next.host_str().unwrap_or_default();
                    let label = if host == "google.com"
                        || host.ends_with(".google.com")
                        || host == "googleusercontent.com"
                        || host.ends_with(".googleusercontent.com")
                        || host == "googleapis.com"
                        || host.ends_with(".googleapis.com")
                    {
                        host
                    } else {
                        "untrusted host"
                    };
                    return Err(parse_error(&format!(
                        "unexpected original redirect host ({label})"
                    )));
                }
                url = next;
                continue;
            }
            // A rejected CDN signature is not a rejected Google account session.
            if !authenticated && matches!(resp.status().as_u16(), 401 | 403) {
                return Err(parse_error("CDN address rejected"));
            }
            let resp = status(resp)?;
            let bytes = resp.bytes().await.map_err(|e| e.without_url())?;
            validate_image(&bytes, dimensions)?;
            return Ok(bytes.to_vec());
        }
        Err(parse_error("too many original redirects"))
    }
}

/// Transport-independent selection allows fixtures to verify the exact ordered
/// routing and stopping behavior without connecting to a real account or CDN.
async fn resolve_original<F, Fetch, R, Rpc>(
    cached: ScannedMedia,
    rpc_failures: &AtomicUsize,
    mut fetch: F,
    rpc: R,
) -> Result<Vec<u8>>
where
    F: FnMut(Url, Option<(u32, u32)>) -> Fetch,
    Fetch: std::future::Future<Output = Result<Vec<u8>>>,
    R: FnOnce() -> Rpc,
    Rpc: std::future::Future<Output = Result<Value>>,
{
    let direct = cached.base.as_ref().and_then(|base| base_download(base).ok());
    if let Some(url) = direct.clone() {
        match fetch(url, cached.dimensions).await {
            Ok(bytes) => return Ok(bytes),
            Err(e) if stop_fallback(&e) => return Err(e),
            Err(_) => {} // an expired CDN link or non-image: try a safe alternate
        }
    }
    // A changed item-info RPC must not be hammered for the entire archive.
    // Direct CDN downloads are still allowed even after this fallback closes.
    if rpc_failures.load(Ordering::Relaxed) >= 3 {
        return Err(ProviderError::Deferred(
            "Google Photos item-info fallback paused after repeated failures".into(),
        ));
    }
    let data = match rpc().await {
        Ok(data) => data,
        Err(e) => {
            if !stop_fallback(&e) {
                rpc_failures.fetch_add(1, Ordering::Relaxed);
            }
            return Err(e);
        }
    };
    let candidates = original_addresses(&data);
    if candidates.is_empty() {
        rpc_failures.fetch_add(1, Ordering::Relaxed);
        return Err(parse_error("no trusted original address"));
    }
    let mut last = parse_error("original download not available");
    for url in candidates {
        if direct.as_ref() == Some(&url) {
            continue;
        }
        match fetch(url, cached.dimensions).await {
            Ok(bytes) => {
                rpc_failures.store(0, Ordering::Relaxed);
                return Ok(bytes);
            }
            Err(e) if stop_fallback(&e) => return Err(e),
            Err(e) => last = e,
        }
    }
    rpc_failures.fetch_add(1, Ordering::Relaxed);
    Err(last)
}

fn stop_fallback(error: &ProviderError) -> bool {
    matches!(
        error,
        ProviderError::Auth(_)
            | ProviderError::RateLimited(_)
            | ProviderError::UnsupportedMedia
            | ProviderError::Deferred(_)
    )
}

/// The two item-info URL fields are independent; one untrusted/unsupported URL
/// does not discard the other or the CDN base. Do not send unknown hosts requests.
fn original_addresses(data: &Value) -> Vec<Url> {
    let mut urls = Vec::new();
    // Current Photos returns the original file at [1]; [7] may redirect.
    for value in [&data[1], &data[7]] {
        if let Some(url) = text(value).and_then(|s| validated_download(s).ok())
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    let sparse_thumbnail =
        data.as_array().and_then(|v| v.last()).map(|v| &v["13"]).unwrap_or(&Value::Null);
    for value in [&data[0][1][0], &data[12], sparse_thumbnail] {
        if let Some(url) =
            text(value).and_then(|s| Url::parse(s).ok()).and_then(|u| base_download(&u).ok())
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    urls
}

/// Reject HTML and thumbnails without decoding an entire large image in memory.
/// EXIF rotation can swap width and height: compare sorted dimensions, not axes.
fn validate_image(bytes: &[u8], expected: Option<(u32, u32)>) -> Result<()> {
    use image::{ImageFormat, ImageReader};
    let format = match image::guess_format(bytes) {
        Ok(format) => format,
        // Recognize ISO Base Media camera formats that the current app cannot
        // decode, without confusing a login/error HTML response with an image.
        Err(_)
            if bytes.len() >= 12
                && &bytes[4..8] == b"ftyp"
                && [b"heic", b"heix", b"hevc", b"hevx", b"mif1", b"msf1", b"crx "]
                    .iter()
                    .any(|brand| bytes[8..12] == brand[..]) =>
        {
            return Err(ProviderError::UnsupportedMedia);
        }
        Err(_) => return Err(parse_error("original response is not an image")),
    };
    if !matches!(
        format,
        ImageFormat::Jpeg
            | ImageFormat::Png
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
    ) {
        return Err(ProviderError::UnsupportedMedia);
    }
    let (width, height) = ImageReader::with_format(std::io::Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| parse_error("invalid image data"))?;
    if width == 0 || height == 0 {
        return Err(parse_error("invalid image dimensions"));
    }
    if let Some((w, h)) = expected {
        let actual = [width.min(height), width.max(height)];
        if actual[0] < w.min(h) || actual[1] < w.max(h) {
            return Err(parse_error("download is smaller than the library image"));
        }
    }
    Ok(())
}

fn overload_pause(status: reqwest::StatusCode, retry: Option<Duration>) -> Option<Duration> {
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        Some(Duration::from_secs(60))
    } else if status == reqwest::StatusCode::FORBIDDEN && retry.is_some() {
        // Honor an explicit server cooldown, but invent no 15-minute minimum.
        Some(Duration::ZERO)
    } else {
        None
    }
}

fn sign_in_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("accounts.google.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

fn status(resp: reqwest::Response) -> Result<reqwest::Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    if status.as_u16() == 401 {
        return Err(ProviderError::Auth(format!("Google Photos session rejected (HTTP {status})")));
    }
    // Unknown redirects and access refusals never trigger automatic sign-in.
    Err(ProviderError::Other(anyhow::anyhow!("Google Photos HTTP {status}")))
}

/// Shared cooldown, including a server-specified pause saved before a restart.
pub fn request_cooldown() -> Option<Duration> {
    crate::google_traffic::shared().remaining()
}

/// Circuit breaker for repeated file errors, including errors without HTTP status.
pub fn pause_after_errors() -> Duration {
    crate::google_traffic::shared().reject(None, Duration::from_secs(300))
}

fn parse_context(page: &str, source_path: &str) -> Result<Context> {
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
        source_path: source_path.to_owned(),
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

fn parse_page(data: &Value) -> Result<(Page, HashMap<String, ScannedMedia>)> {
    let rows = match data[0].as_array() {
        Some(rows) => rows,
        None if data.as_array().is_some_and(|a| !a.is_empty())
            && data[0].is_null()
            && data[1].is_null() =>
        {
            return Ok((Page::default(), HashMap::new()));
        }
        None => return Err(parse_error("missing media list")),
    };
    let mut posts = Vec::with_capacity(rows.len());
    let mut addresses = HashMap::new();
    for row in rows {
        let key = text(&row[0])
            .filter(|k| valid_key(k))
            .ok_or_else(|| parse_error("invalid library media key"))?;
        let meta = row.as_array().and_then(|r| r.last()).unwrap_or(&Value::Null);
        let kind = if !meta["76647426"][0].is_null() { MediaKind::Video } else { MediaKind::Image };
        if kind != MediaKind::Video {
            let base = text(&row[1][0])
                .and_then(|s| Url::parse(s).ok())
                .filter(|u| base_download(u).is_ok());
            let dimension =
                |v: &Value| integer(v).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
            let dimensions = dimension(&row[1][1]).zip(dimension(&row[1][2]));
            addresses.insert(key.to_owned(), ScannedMedia { base, dimensions });
        }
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
    Ok((Page { posts, next }, addresses))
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
        let (page, addresses) = parse_page(&data)?;
        self.media.write().unwrap().extend(addresses);
        Ok(page)
    }
    async fn download_original(&self, key: &str) -> Result<Vec<u8>> {
        GooglePhotos::download_original(self, key).await
    }
    fn scanned_media(&self, key: &str) -> bool {
        self.media.read().unwrap().contains_key(key)
    }
    fn pause_after_repeated_errors(&self) {
        pause_after_errors();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overload_refusal_is_distinct_from_explicit_sign_in() {
        use reqwest::StatusCode as S;
        assert_eq!(overload_pause(S::TOO_MANY_REQUESTS, None), Some(Duration::from_secs(60)));
        assert_eq!(overload_pause(S::SERVICE_UNAVAILABLE, None), Some(Duration::from_secs(60)));
        assert_eq!(overload_pause(S::FORBIDDEN, None), None);
        assert_eq!(
            overload_pause(S::FORBIDDEN, Some(Duration::from_secs(120))),
            Some(Duration::ZERO)
        );
        assert_eq!(overload_pause(S::UNAUTHORIZED, None), None);
        assert!(sign_in_redirect(&Url::parse("https://accounts.google.com/ServiceLogin").unwrap()));
        assert!(!sign_in_redirect(
            &Url::parse("https://accounts.google.com.example.test/").unwrap()
        ));
        assert!(!sign_in_redirect(&Url::parse("https://photos.google.com/").unwrap()));
    }

    #[test]
    fn library_page_uses_stable_ids_and_cursor() {
        let data = json!([[ ["abc_123", ["https://lh3.googleusercontent.com/secret", 100, 100], 1700000000000i64, "hash", 0, 0, {"396644657":["text"]}], ["video-2", null, 1700000000001i64, null, null, null, {"76647426":[1000]}] ], "next", "1700000000000"]);
        let (p, cache) = parse_page(&data).unwrap();
        assert_eq!(
            cache["abc_123"].base.as_ref().unwrap().as_str(),
            "https://lh3.googleusercontent.com/secret"
        );
        assert_eq!(cache["abc_123"].dimensions, Some((100, 100)));
        assert!(!cache.contains_key("video-2"));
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
        assert!(parse_page(&parse_rpc(&body, "lcxiM").unwrap()).unwrap().0.posts.is_empty());
        assert!(parse_page(&json!([[], "loop"])).is_err());
        assert!(parse_page(&json!(null)).is_err());
        assert!(parse_page(&json!([null, null])).unwrap().0.posts.is_empty());
        assert!(parse_rpc(&body, "another").is_err());
    }
    #[test]
    fn download_domains_are_restricted() {
        assert_eq!(
            original_addresses(&json!([["id", ["https://lh3.googleusercontent.com/abc"]]]))[0]
                .as_str(),
            "https://lh3.googleusercontent.com/abc=d"
        );
        assert!(validated_download("https://lh3.googleusercontent.com/a").is_ok());
        assert!(
            validated_download("https://photos.fife.usercontent.google.com/pw/synthetic").is_ok()
        );
        assert!(validated_download("https://lh3.google.com/test").is_ok());
        assert!(validated_download("/a").is_ok());
        for url in [
            "https://photos.google.com.evil.example/a",
            "https://photos.fife.usercontent.google.com.evil.example/a",
            "https://drive.fife.usercontent.google.com/a",
            "https://mail.google.com/a",
            "https://a.googleusercontent.com.evil.example/a",
            "http://photos.google.com/a",
            "https://x@photos.google.com/a",
            "https://photos.google.com:444/a",
        ] {
            assert!(validated_download(url).is_err());
        }
    }
    #[test]
    fn full_session_is_scoped_and_keeps_photo_cookies() {
        let cookies = [
            ("SID".into(), "test".into()),
            ("OSID".into(), "photo".into()),
            ("COMPASS".into(), "ui".into()),
            ("__Secure-OSID".into(), "secure".into()),
        ]
        .into_iter()
        .collect();
        let jar = photo_cookie_jar(&cookies);
        let header = jar.cookies(&Url::parse("https://photos.google.com/u/0/").unwrap()).unwrap();
        let header = header.to_str().unwrap();
        for pair in ["SID=test", "OSID=photo", "COMPASS=ui", "__Secure-OSID=secure"] {
            assert!(header.contains(pair));
        }
        let media = jar.cookies(&Url::parse(MEDIA_SITE).unwrap()).unwrap();
        assert_eq!(media.to_str().unwrap(), "SID=test");
        assert!(
            jar.cookies(&Url::parse("https://drive.fife.usercontent.google.com/").unwrap())
                .is_none()
        );
        assert!(jar.cookies(&Url::parse("https://lh3.google.com/").unwrap()).is_none());
        assert!(jar.cookies(&Url::parse("https://accounts.google.com/").unwrap()).is_none());
        assert!(jar.cookies(&Url::parse("https://lh3.googleusercontent.com/").unwrap()).is_none());
    }
    #[test]
    fn explicit_media_cookie_header_is_independently_scoped() {
        let cookies = [
            ("SID".into(), "page-sid".into()),
            ("OSID".into(), "page-only".into()),
            ("photos-media:SID".into(), "media-sid".into()),
            ("photos-media:__Secure-OSID".into(), "media-only".into()),
        ]
        .into_iter()
        .collect();
        let jar = photo_cookie_jar(&cookies);
        let page = jar.cookies(&Url::parse(SITE).unwrap()).unwrap();
        let page = page.to_str().unwrap();
        assert!(page.contains("SID=page-sid") && page.contains("OSID=page-only"));
        assert!(!page.contains("media-only") && !page.contains("media-sid"));
        let media = jar.cookies(&Url::parse(MEDIA_SITE).unwrap()).unwrap();
        let media = media.to_str().unwrap();
        assert!(media.contains("SID=media-sid") && media.contains("__Secure-OSID=media-only"));
        assert!(!media.contains("page-only") && !media.contains("page-sid"));
    }

    #[test]
    fn context_is_parsed_without_evaluating_script() {
        let html = "<script>window.WIZ_global_data = {\"FdrFJe\":\"sid\",\"cfb2h\":\"build\",\"SNlM0e\":\"csrf\",\"Im6cmf\":\"/u/0/_\",\"oPEP7c\":\"name\"};</script>";
        let c = parse_context(html, "/u/0/").unwrap();
        assert_eq!(c.name, "name");
        assert_eq!(c.endpoint.as_str(), "https://photos.google.com/u/0/_/data/batchexecute");
        assert!(parse_context("<html>login</html>", "/").is_err());
        assert!(parse_context(&html.replace("/u/0/_", "//malicious.example"), "/").is_err());
    }

    #[test]
    fn full_size_suffix_and_dimensions_are_validated() {
        let url = Url::parse("https://lh3.googleusercontent.com/fixture=w100-h60?dummy=1").unwrap();
        assert_eq!(
            base_download(&url).unwrap().as_str(),
            "https://lh3.googleusercontent.com/fixture=d?dummy=1"
        );
        assert!(
            base_download(&Url::parse("https://example.googleusercontent.com/fixture").unwrap())
                .is_err()
        );
        assert!(
            base_download(
                &Url::parse("https://lh3.googleusercontent.com/fixture=unknown").unwrap()
            )
            .is_err()
        );
        assert!(validated_download("not-an-original-url").is_err());
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(80, 120)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let bytes = bytes.into_inner();
        assert!(validate_image(&bytes, Some((80, 120))).is_ok());
        assert!(validate_image(&bytes, Some((120, 80))).is_ok());
        assert!(validate_image(&bytes, None).is_ok());
        assert!(validate_image(&bytes, Some((160, 120))).is_err());
        assert!(validate_image(b"<html>login</html>", None).is_err());
    }

    #[test]
    fn invalid_explicit_addresses_do_not_discard_safe_alternatives() {
        let data = json!([
            ["id", ["https://lh3.googleusercontent.com/base"]],
            "https://lh4.googleusercontent.com/other",
            null,
            null,
            null,
            null,
            null,
            "https://evil.invalid/secret"
        ]);
        let choices = original_addresses(&data);
        assert_eq!(
            choices.iter().map(Url::as_str).collect::<Vec<_>>(),
            ["https://lh4.googleusercontent.com/other", "https://lh3.googleusercontent.com/base=d"]
        );
    }

    #[test]
    fn current_photos_media_server_and_sparse_item_are_supported() {
        let (page, addresses) = parse_page(&json!([
            [[
                "synthetic",
                ["https://photos.fife.usercontent.google.com/pw/synthetic?authuser=0", 80, 120],
                1700000000000i64,
                null,
                null,
                {}
            ]],
            null,
            null
        ]))
        .unwrap();
        assert_eq!(page.posts.len(), 1);
        let base = addresses["synthetic"].base.as_ref().unwrap();
        assert_eq!(
            base_download(base).unwrap().as_str(),
            "https://photos.fife.usercontent.google.com/pw/synthetic=d?authuser=0"
        );
        let data = json!([
            null,
            "https://photos.fife.usercontent.google.com/pw/original",
            null,
            null,
            null,
            null,
            null,
            "https://lh3.google.com/redirect"
        ]);
        assert_eq!(
            original_addresses(&data)[0].host_str(),
            Some("photos.fife.usercontent.google.com")
        );
        let sparse = json!([null, null, null, null, {"13": "https://photos.fife.usercontent.google.com/pw/sparse"}]);
        assert_eq!(
            original_addresses(&sparse)[0].as_str(),
            "https://photos.fife.usercontent.google.com/pw/sparse=d"
        );
        assert!(media_session_host(base));
        assert!(!media_session_host(
            &Url::parse("https://lh3.googleusercontent.com/synthetic").unwrap()
        ));
    }

    #[tokio::test]
    async fn cached_base_success_never_resolves_item_rpc() {
        let cache = ScannedMedia {
            base: Url::parse("https://lh3.googleusercontent.com/base").ok(),
            dimensions: Some((10, 20)),
        };
        let failures = AtomicUsize::new(0);
        let bytes = resolve_original(
            cache,
            &failures,
            |url, dims| async move {
                assert_eq!(url.as_str(), "https://lh3.googleusercontent.com/base=d");
                assert_eq!(dims, Some((10, 20)));
                Ok(vec![1])
            },
            || async { panic!("RPC must not be used") },
        )
        .await
        .unwrap();
        assert_eq!(bytes, vec![1]);
    }

    #[tokio::test]
    async fn fallback_tries_safe_alternates_and_circuit_spares_direct_downloads() {
        let cache = ScannedMedia {
            base: Url::parse("https://lh3.googleusercontent.com/base").ok(),
            dimensions: None,
        };
        let failures = AtomicUsize::new(0);
        let tried = std::sync::Mutex::new(Vec::new());
        let fetch = |url: Url, _| {
            let result = if url.host_str() == Some("lh4.googleusercontent.com") {
                Ok(vec![2])
            } else {
                Err(parse_error("address rejected"))
            };
            tried.lock().unwrap().push(url.to_string());
            async move { result }
        };
        let bytes = resolve_original(cache.clone(), &failures, fetch, || async {
            Ok(json!([
                ["id", ["https://lh3.googleusercontent.com/base"]],
                "https://lh4.googleusercontent.com/other",
                null,
                null,
                null,
                null,
                null,
                "https://evil.invalid/not-requested"
            ]))
        })
        .await
        .unwrap();
        assert_eq!(bytes, vec![2]);
        assert_eq!(
            *tried.lock().unwrap(),
            ["https://lh3.googleusercontent.com/base=d", "https://lh4.googleusercontent.com/other"]
        );
        for _ in 0..3 {
            assert!(
                resolve_original(
                    cache.clone(),
                    &failures,
                    |_, _| async { Err(parse_error("CDN rejected")) },
                    || async { Err(parse_error("RPC rejected")) }
                )
                .await
                .is_err()
            );
        }
        assert!(
            resolve_original(
                cache.clone(),
                &failures,
                |_, _| async { Err(parse_error("CDN rejected")) },
                || async { panic!("fallback circuit must stay closed") }
            )
            .await
            .is_err()
        );
        assert_eq!(
            resolve_original(
                cache,
                &failures,
                |_, _| async { Ok(vec![3]) },
                || async { panic!("direct route must still work") }
            )
            .await
            .unwrap(),
            vec![3]
        );
    }

    #[tokio::test]
    async fn access_refusal_defers_only_this_item_without_fallback() {
        let cache = ScannedMedia {
            base: Url::parse("https://lh3.googleusercontent.com/base").ok(),
            dimensions: None,
        };
        let failures = AtomicUsize::new(0);
        let result = resolve_original(
            cache.clone(),
            &failures,
            |_, _| async {
                Err(ProviderError::Deferred("Google Photos HTTP 403 (access refused)".into()))
            },
            || async { panic!("no alternate route after access refusal") },
        )
        .await;
        assert!(matches!(result, Err(ProviderError::Deferred(_))));
        assert_eq!(failures.load(Ordering::Relaxed), 0);
        assert_eq!(
            resolve_original(
                cache,
                &failures,
                |_, _| async { Ok(vec![1]) },
                || async { panic!("next available image should be fetched directly") },
            )
            .await
            .unwrap(),
            vec![1]
        );
    }

    #[tokio::test]
    async fn rate_limit_stops_before_fallback() {
        let cache = ScannedMedia {
            base: Url::parse("https://lh3.googleusercontent.com/base").ok(),
            dimensions: None,
        };
        let failures = AtomicUsize::new(0);
        let result = resolve_original(
            cache,
            &failures,
            |_, _| async { Err(ProviderError::RateLimited(Duration::from_secs(60))) },
            || async { panic!("no RPC during rate limit") },
        )
        .await;
        assert!(matches!(result, Err(ProviderError::RateLimited(_))));
        assert_eq!(failures.load(Ordering::Relaxed), 0);
    }
}
