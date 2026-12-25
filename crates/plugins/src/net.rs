//! The only way out for a plugin: https, to the hosts of its manifest, never into a
//! local network.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use likes_core::service::manifest::Manifest;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, redirect};
use url::Url;

use crate::host::{HttpError, Request, Response};

/// Most bytes of an answer.
const MAX_ANSWER: usize = 16 << 20;
/// Most bytes of a request.
const MAX_BODY: usize = 1 << 20;

/// Sends a request that was found to be allowed. Tests have their own.
#[async_trait]
pub trait Net: Send + Sync {
    async fn send(&self, request: Allowed) -> Result<Response, HttpError>;
}

/// A request that passed [`check`].
#[derive(Debug)]
pub struct Allowed {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Option<Vec<u8>>,
}

/// The plugin may use this address.
pub(crate) fn allowed(manifest: &Manifest, url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.domain().is_some_and(|host| manifest.allows(host))
}

/// Headers that are the connection's business.
fn reserved(name: &HeaderName) -> bool {
    let name = name.as_str();
    name.starts_with("proxy-")
        || matches!(
            name,
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "upgrade"
                | "te"
                | "trailer"
                | "expect"
                | "accept-encoding"
        )
}

/// The headers of a plugin, without those it may not set.
pub(crate) fn headers(all: &[(String, String)]) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    for (name, value) in all {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| "bad header name")?;
        if reserved(&name) {
            return Err(format!("the header {name} is set by the program"));
        }
        let mut value = HeaderValue::from_str(value).map_err(|_| "bad header value")?;
        // it may be a cookie: out of every debug print
        value.set_sensitive(true);
        headers.append(name, value);
    }
    Ok(headers)
}

pub(crate) fn check(manifest: &Manifest, r: Request) -> Result<Allowed, HttpError> {
    let bad = |what: &str| HttpError::Failed(format!("bad {what}"));
    let url = Url::parse(&r.url).map_err(|_| bad("address"))?;
    if !allowed(manifest, &url) {
        return Err(HttpError::NotAllowed);
    }
    let method = match r.method.as_str() {
        "GET" => Method::GET,
        "HEAD" => Method::HEAD,
        "POST" => Method::POST,
        _ => return Err(bad("method: GET, HEAD or POST")),
    };
    if r.body.as_ref().is_some_and(|b| b.len() > MAX_BODY) {
        return Err(HttpError::TooLarge);
    }
    let headers = headers(&r.headers).map_err(HttpError::Failed)?;
    Ok(Allowed { method, url, headers, body: r.body })
}

/// Not this computer and not its network. 198.18.0.0/15 stays allowed: some VPN programs
/// answer with it for every name.
fn is_public(ip: IpAddr) -> bool {
    fn v4(ip: Ipv4Addr) -> bool {
        let [a, b, c, _] = ip.octets();
        !(ip.is_private()
            || ip.is_loopback()
            || ip.is_link_local()
            || ip.is_multicast()
            || a == 0
            || a >= 240
            || (a == 100 && (64..128).contains(&b))
            || (a == 192 && b == 0 && c == 0))
    }
    match ip.to_canonical() {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => {
            let s = ip.segments();
            let [.., x, y] = s;
            let inner = Ipv4Addr::from((u32::from(x) << 16) | u32::from(y));
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return v4(inner);
            }
            // the public range, without the tunnels that carry other addresses
            s[0] & 0xe000 == 0x2000 && s[0] != 0x2002 && s[..2] != [0x2001, 0]
        }
    }
}

/// Looks names up as the system does, and drops the answers that lead inside.
struct Outside(Arc<Manifest>);

impl Resolve for Outside {
    fn resolve(&self, name: Name) -> Resolving {
        // the name of a proxy from the system's settings may well be inside
        let guarded = self.0.allows(name.as_str());
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|a| !guarded || is_public(a.ip()))
                .collect();
            if found.is_empty() {
                return Err(format!("{} leads into a local network", name.as_str()).into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

fn client(manifest: &Arc<Manifest>) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(likes_providers::BROWSER_UA)
        .connect_timeout(Duration::from_secs(15))
        .https_only(true)
        .gzip(true)
        .dns_resolver(Arc::new(Outside(manifest.clone())))
}

/// For the files of the service: redirects stay among its hosts.
pub(crate) fn file_client(manifest: &Arc<Manifest>) -> reqwest::Result<reqwest::Client> {
    let m = manifest.clone();
    let stay = redirect::Policy::custom(move |next| {
        if next.previous().len() > 5 {
            next.error("too many redirects")
        } else if allowed(&m, next.url()) {
            next.follow()
        } else {
            next.error("a redirect to a host that is not in plugin.toml")
        }
    });
    client(manifest).timeout(Duration::from_secs(120)).redirect(stay).build()
}

/// The real network.
pub(crate) struct Web(reqwest::Client);

impl Web {
    pub fn new(manifest: &Arc<Manifest>) -> reqwest::Result<Self> {
        let none = redirect::Policy::none();
        Ok(Self(client(manifest).timeout(Duration::from_secs(60)).redirect(none).build()?))
    }
}

#[async_trait]
impl Net for Web {
    async fn send(&self, r: Allowed) -> Result<Response, HttpError> {
        // the address may carry a token: it stays out of the message
        let failed = |e: reqwest::Error| {
            HttpError::Failed(if e.is_timeout() {
                "no answer in time".into()
            } else {
                format!("{:#}", anyhow::Error::from(e.without_url()))
            })
        };
        let mut request = self.0.request(r.method, r.url).headers(r.headers);
        if let Some(body) = r.body {
            request = request.body(body);
        }
        let mut answer = request.send().await.map_err(failed)?;
        let status = answer.status().as_u16();
        let headers = answer
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_owned())))
            .collect();
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > MAX_ANSWER {
                return Err(HttpError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Response { status, headers, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_addresses() {
        for bad in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "2002:a00:1::",
            "ff02::1",
        ] {
            assert!(!is_public(bad.parse().unwrap()), "{bad}");
        }
        for good in ["1.1.1.1", "2606:4700::1111", "::ffff:1.1.1.1", "198.18.0.5"] {
            assert!(is_public(good.parse().unwrap()), "{good}");
        }
    }
}
