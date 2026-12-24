//! Checks on where a request comes from: host name, origin, the client's address.

use std::net::IpAddr;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use likes_core::i18n::{self, Lang};

use super::Ctx;
use super::config::{Listen, norm_authority};

/// The language a browser asks for, unless one is chosen in the settings.
pub(crate) fn language_of(headers: &HeaderMap) -> Option<Lang> {
    i18n::for_browser(headers.get(header::ACCEPT_LANGUAGE).and_then(|h| h.to_str().ok()))
}

/// Answers in the language of the browser.
pub(super) async fn language(req: Request, next: Next) -> Response {
    let lang = language_of(req.headers());
    i18n::scope(lang, next.run(req)).await
}

/// Rejects requests for other host names (DNS rebinding) and adds safety headers.
pub(super) async fn guard(State(ctx): State<Ctx>, req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if !host_allowed(host, &ctx.listen) {
        return (StatusCode::MISDIRECTED_REQUEST, "unknown host").into_response();
    }
    let path = req.uri().path();
    let api = path.starts_with("/api/");
    let versioned = path.strip_prefix("/pkg/").is_some_and(|name| {
        let Some((stem, ext)) = name.rsplit_once('.') else { return false };
        let Some((base, hash)) = stem.rsplit_once('.') else { return false };
        matches!(ext, "wasm" | "js" | "ttf")
            && !base.contains('/')
            && hash.len() == 16
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
    });
    let mut res = next.run(req).await;
    let immutable = versioned
        && matches!(
            res.status(),
            StatusCode::OK | StatusCode::NOT_MODIFIED | StatusCode::PARTIAL_CONTENT
        );
    let h = res.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; frame-ancestors 'none'; form-action 'self'"),
    );
    // Never cache redirects to login or private API responses as application assets.
    if immutable {
        h.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    if !h.contains_key(header::CACHE_CONTROL) {
        let policy = if api {
            "no-store"
        } else if immutable {
            "private, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    }
    res
}

fn host_allowed(host: &str, l: &Listen) -> bool {
    if let Some(p) = &l.public
        && norm_authority(host, p.https) == p.authority
    {
        return true;
    }
    let (port, lan) = (l.addr.port(), !l.addr.ip().is_loopback());
    let (name, p) = match host.rsplit_once(':') {
        Some((n, p)) if !n.ends_with(':') => (n, p),
        _ => return false,
    };
    if p.parse::<u16>().ok() != Some(port) {
        return false;
    }
    let name = name.trim_start_matches('[').trim_end_matches(']');
    if name.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match name.parse::<IpAddr>() {
        Ok(ip) => lan || ip.is_loopback(),
        Err(_) => lan && std::env::var("COMPUTERNAME").is_ok_and(|c| name.eq_ignore_ascii_case(&c)),
    }
}

/// A browser's request comes from this site, not from another one (CSRF).
/// Programs that send no Origin pass; browsers always send it with POST, PUT,
/// PATCH and DELETE.
pub(super) fn origin_ok(l: &Listen, headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    let Ok(origin) = origin.to_str() else { return false };
    let (https, rest) = if let Some(r) = origin.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = origin.strip_prefix("http://") {
        (false, r)
    } else {
        return false;
    };
    let o = norm_authority(rest, https);
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    (!host.is_empty() && o == norm_authority(host, https))
        || l.public.as_ref().is_some_and(|p| o == p.authority)
}

fn trusted(l: &Listen, ip: IpAddr) -> bool {
    l.proxies.iter().any(|n| n.contains(ip))
}

/// The client's address: the peer, or what a trusted proxy says it is.
pub(super) fn client_ip(l: &Listen, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    let peer = peer.to_canonical();
    if !trusted(l, peer) {
        return peer;
    }
    let forwarded: Vec<IpAddr> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|s| s.trim().parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical())
        .collect();
    // the rightmost address a trusted proxy did not add itself
    if let Some(ip) = forwarded.iter().rev().find(|ip| !trusted(l, **ip)) {
        return *ip;
    }
    if let Some(ip) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
    {
        return ip.to_canonical();
    }
    forwarded.first().copied().unwrap_or(peer)
}

/// Whether the browser reached us over HTTPS (the cookie gets Secure).
pub(super) fn secure(l: &Listen, peer: IpAddr, headers: &HeaderMap) -> bool {
    l.public.as_ref().is_some_and(|p| p.https)
        || (trusted(l, peer.to_canonical())
            && headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|p| p.trim().eq_ignore_ascii_case("https")))
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;
    use crate::web::{IpNet, PublicUrl};

    fn local(lan: bool) -> Listen {
        let ip: IpAddr = if lan { [0, 0, 0, 0].into() } else { [127, 0, 0, 1].into() };
        Listen { addr: SocketAddr::new(ip, 8790), public: None, proxies: Vec::new() }
    }

    fn proxied() -> Listen {
        Listen {
            addr: ([127, 0, 0, 1], 8790).into(),
            public: Some(PublicUrl::parse("https://Likes.Example.com/").unwrap()),
            proxies: vec![IpNet::parse("127.0.0.0/8").unwrap(), IpNet::parse("::1").unwrap()],
        }
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn hosts() {
        assert!(host_allowed("127.0.0.1:8790", &local(false)));
        assert!(host_allowed("localhost:8790", &local(false)));
        assert!(host_allowed("[::1]:8790", &local(false)));
        assert!(!host_allowed("127.0.0.1:80", &local(false)));
        assert!(!host_allowed("evil.example:8790", &local(false)));
        assert!(!host_allowed("evil.example:8790", &local(true)));
        assert!(!host_allowed("192.168.1.5:8790", &local(false)));
        assert!(host_allowed("192.168.1.5:8790", &local(true)));
        assert!(!host_allowed("127.0.0.1", &local(false)));
        // behind a proxy: the public name, with or without the default port
        assert!(host_allowed("likes.example.com", &proxied()));
        assert!(host_allowed("likes.example.com:443", &proxied()));
        assert!(!host_allowed("other.example.com", &proxied()));
    }

    #[test]
    fn client_address() {
        let l = proxied();
        let proxy: IpAddr = "127.0.0.1".parse().unwrap();
        let stranger: IpAddr = "203.0.113.9".parse().unwrap();
        // from the proxy: the address it saw; a forged first entry is ignored
        let h = headers(&[("x-forwarded-for", "1.1.1.1, 198.51.100.7")]);
        assert_eq!(client_ip(&l, proxy, &h), "198.51.100.7".parse::<IpAddr>().unwrap());
        assert_eq!(
            client_ip(&l, proxy, &headers(&[("x-real-ip", "198.51.100.8")])),
            "198.51.100.8".parse::<IpAddr>().unwrap()
        );
        // not from a trusted proxy: the header is not believed
        assert_eq!(client_ip(&l, stranger, &h), stranger);
        assert!(secure(&l, stranger, &HeaderMap::new()));
        let plain = local(false);
        assert!(!secure(&plain, proxy, &headers(&[("x-forwarded-proto", "https")])));
    }

    #[test]
    fn origins() {
        let l = proxied();
        assert!(origin_ok(&l, &HeaderMap::new()));
        assert!(origin_ok(
            &l,
            &headers(&[("origin", "https://likes.example.com"), ("host", "likes.example.com")])
        ));
        assert!(origin_ok(
            &l,
            &headers(&[("origin", "http://127.0.0.1:8790"), ("host", "127.0.0.1:8790")])
        ));
        assert!(!origin_ok(
            &l,
            &headers(&[("origin", "https://evil.example"), ("host", "likes.example.com")])
        ));
        assert!(!origin_ok(&l, &headers(&[("origin", "null"), ("host", "likes.example.com")])));
    }
}
