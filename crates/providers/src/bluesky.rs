//! Bluesky likes and bookmarks through the AT Protocol.
//!
//! The user signs in with an app password (Settings → Privacy and security →
//! App passwords). It is traded once for a session token pair and never stored;
//! the refresh token then keeps the session alive.

use likes_core::t;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use likes_core::model::{MediaKind, MediaRef, Platform, Post, Source};
use likes_core::secrets::Credential;
use likes_core::service::is_bluesky_app_password;
use reqwest::{Response, StatusCode};
use serde_json::{Value, json};

use crate::{FileRequest, Page, Provider, ProviderError, Result, http};

/// Signs in accounts hosted by Bluesky itself and serves their files.
const ENTRYWAY: &str = "https://bsky.social";
/// Labels that hide a post behind a warning in the official app.
const ADULT_LABELS: [&str; 6] = ["porn", "sexual", "nudity", "graphic-media", "gore", "nsfw"];
/// Pages without a single visible post (deleted, blocked) to skip in one go.
const MAX_EMPTY_PAGES: usize = 20;

pub struct Bluesky {
    http: reqwest::Client,
    service: String,
    token: String,
    did: String,
}

/// No redirects: they could carry a password or a token to another host.
fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(crate::BROWSER_UA)
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .gzip(true)
        .build()
}

/// XRPC reports a dead session as 400 with an error name.
async fn check(resp: Response) -> Result<Response> {
    if resp.status() != StatusCode::BAD_REQUEST {
        return http::check(resp).await;
    }
    let body: Value = resp.json().await.unwrap_or_default();
    let name = body["error"].as_str().unwrap_or("InvalidRequest");
    let text =
        format!("{name}: {}", http::truncate(body["message"].as_str().unwrap_or_default(), 300));
    Err(match name {
        "ExpiredToken" | "InvalidToken" | "AccountTakedown" => ProviderError::Auth(text),
        _ => ProviderError::Other(anyhow::anyhow!("HTTP 400 {text}")),
    })
}

impl Bluesky {
    pub fn new(cred: Credential) -> anyhow::Result<Self> {
        Ok(Self {
            http: client()?,
            token: cred.access_token.context("missing Bluesky access token")?,
            did: cred.account_id.context("missing Bluesky account id")?,
            service: cred.service.unwrap_or_else(|| ENTRYWAY.into()),
        })
    }

    async fn get(&self, method: &str, query: &[(&str, &str)]) -> Result<Value> {
        let resp = self
            .http
            .get(format!("{}/xrpc/{method}", self.service))
            .bearer_auth(&self.token)
            .query(query)
            .send()
            .await?;
        Ok(check(resp).await?.json().await?)
    }
}

#[async_trait]
impl Provider for Bluesky {
    fn platform(&self) -> Platform {
        Platform::BLUESKY
    }

    async fn whoami(&self) -> Result<String> {
        let v = self.get("com.atproto.server.getSession", &[]).await?;
        v["handle"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| ProviderError::Parse("missing Bluesky handle".into()))
    }

    async fn fetch_page(&self, source: Source, mut cursor: Option<String>) -> Result<Page> {
        let (method, list) = match source {
            Source::BLUESKY_LIKES => ("app.bsky.feed.getActorLikes", "feed"),
            Source::BLUESKY_BOOKMARKS => ("app.bsky.bookmark.getBookmarks", "bookmarks"),
            _ => return Err(ProviderError::Other(anyhow::anyhow!("unsupported Bluesky feed"))),
        };
        // An empty page ends a sync, but here it may only mean that every post on it is gone.
        for _ in 0..MAX_EMPTY_PAGES {
            let mut query = vec![("limit", "100")];
            if source == Source::BLUESKY_LIKES {
                query.push(("actor", &self.did));
            }
            if let Some(c) = &cursor {
                query.push(("cursor", c));
            }
            let mut page = parse_page(&self.get(method, &query).await?, list)?;
            if page.next == cursor {
                page.next = None;
            }
            if !page.posts.is_empty() || page.next.is_none() {
                return Ok(page);
            }
            cursor = page.next;
        }
        Err(ProviderError::Parse("too many empty Bluesky pages".into()))
    }
}

fn parse_page(data: &Value, list: &str) -> Result<Page> {
    let rows =
        data[list].as_array().ok_or_else(|| ProviderError::Parse(format!("missing {list}")))?;
    let posts = rows
        .iter()
        // a bookmark of a deleted or blocked post has no author and no record
        .filter_map(|r| parse_post(if list == "bookmarks" { &r["item"] } else { &r["post"] }))
        .collect();
    Ok(Page { posts, next: data["cursor"].as_str().filter(|c| !c.is_empty()).map(str::to_owned) })
}

fn parse_post(p: &Value) -> Option<Post> {
    let did = p["author"]["did"].as_str()?;
    let rkey = p["uri"].as_str()?.rsplit('/').next()?;
    let record = p.get("record")?;
    let handle = p["author"]["handle"].as_str().filter(|h| *h != "handle.invalid").unwrap_or(did);
    Some(Post {
        platform: Platform::BLUESKY,
        // record keys are unique only within one account
        id: format!("{rkey}-{}", did.trim_start_matches("did:plc:")),
        author: handle.to_owned(),
        title: record["text"].as_str().unwrap_or_default().to_owned(),
        // the DID stays valid when the author changes the handle
        permalink: format!("https://bsky.app/profile/{did}/post/{rkey}"),
        created_at: record["createdAt"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.to_utc()),
        community: None,
        nsfw: adult(&p["labels"]) || adult(&p["author"]["labels"]),
        media: media(&p["embed"]),
    })
}

fn adult(labels: &Value) -> bool {
    labels
        .as_array()
        .into_iter()
        .flatten()
        .any(|l| l["neg"] != true && l["val"].as_str().is_some_and(|v| ADULT_LABELS.contains(&v)))
}

/// Pictures of the post itself; those of a quoted post belong to that post.
fn media(embed: &Value) -> Vec<MediaRef> {
    let embed = if embed["$type"] == "app.bsky.embed.recordWithMedia#view" {
        &embed["media"]
    } else {
        embed
    };
    let list = match embed["$type"].as_str() {
        Some("app.bsky.embed.images#view") => &embed["images"],
        Some("app.bsky.embed.gallery#view") => &embed["items"],
        Some("app.bsky.embed.video#view") => {
            return embed["playlist"]
                .as_str()
                .map(|u| MediaRef { url: u.into(), kind: MediaKind::Video })
                .into_iter()
                .collect();
        }
        _ => return Vec::new(),
    };
    let mut out: Vec<MediaRef> = Vec::new();
    for url in list.as_array().into_iter().flatten().filter_map(|i| i["fullsize"].as_str()) {
        if url.starts_with("https://") && !out.iter().any(|m| m.url == url) {
            out.push(MediaRef { url: url.into(), kind: MediaKind::Image });
        }
    }
    out
}

/// The uploaded file behind a CDN picture, which is scaled down and recompressed.
/// Accounts on other hosts may not be served here: fall back to the CDN then.
fn original_url(cdn: &str) -> Option<String> {
    let path = cdn.strip_prefix("https://cdn.bsky.app/img/feed_fullsize/plain/")?;
    let (did, cid) = path.split_once('/')?;
    let cid = cid.split('@').next()?;
    let ok = |s: &str, extra: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    (did.starts_with("did:") && ok(did, ":.-_") && ok(cid, ""))
        .then(|| format!("{ENTRYWAY}/xrpc/com.atproto.sync.getBlob?did={did}&cid={cid}"))
}

/// The feed links to recompressed pictures: take the uploaded file when it is served.
pub(crate) fn file_requests(url: &str) -> Vec<FileRequest> {
    let original =
        original_url(url).map(|u| FileRequest { optional: true, ..FileRequest::plain(u) });
    original.into_iter().chain([FileRequest::plain(url)]).collect()
}

// ---------------------------------------------------------------- sign-in

/// "@Name.bsky.social", a profile link or an email, as the service expects it.
fn identifier(raw: &str) -> String {
    let s = raw.trim();
    let s = s.strip_prefix("https://bsky.app/profile/").unwrap_or(s);
    s.trim_start_matches('@').trim_end_matches('/').to_ascii_lowercase()
}

/// Exchanges an app password for a session. The password is not kept.
pub async fn sign_in(who: &str, password: &str) -> anyhow::Result<Credential> {
    let who = identifier(who);
    let password = password.trim();
    if who.is_empty()
        || who.len() > 256
        || who.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/')
    {
        bail!(t!(error.enter_handle));
    }
    if !is_bluesky_app_password(password) {
        bail!(likes_core::t!(error.not_app_password));
    }
    let http = client()?;
    let host = if who.contains('@') || who.ends_with(".bsky.social") {
        ENTRYWAY.to_string()
    } else {
        find_host(&http, &who).await?
    };
    let resp = http
        .post(format!("{host}/xrpc/com.atproto.server.createSession"))
        .json(&json!({ "identifier": who, "password": password }))
        .send()
        .await?;
    if resp.status() == StatusCode::UNAUTHORIZED {
        bail!(t!(error.bluesky_refused));
    }
    session(&check(resp).await?.json().await?, &host)
}

pub(crate) async fn refresh(c: &Credential) -> anyhow::Result<Credential> {
    let token = c.refresh_token.as_deref().context("no refresh token; log in again")?;
    let host = c.service.as_deref().unwrap_or(ENTRYWAY);
    let resp = client()?
        .post(format!("{host}/xrpc/com.atproto.server.refreshSession"))
        .bearer_auth(token)
        .send()
        .await?;
    session(&check(resp).await?.json().await?, host)
}

fn session(v: &Value, host: &str) -> anyhow::Result<Credential> {
    let text = |k: &str| {
        v[k].as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .with_context(|| format!("no {k} in the Bluesky session"))
    };
    let access = text("accessJwt")?;
    Ok(Credential {
        username: v["handle"].as_str().map(str::to_owned),
        expires_at: Some(
            jwt_expiry(&access).unwrap_or_else(|| chrono::Utc::now().timestamp() + 3600),
        ),
        access_token: Some(access),
        refresh_token: Some(text("refreshJwt")?),
        account_id: Some(text("did")?),
        // like the official client: talk to the account's own server from now on
        service: Some(pds_endpoint(&v["didDoc"]).unwrap_or_else(|| host.to_owned())),
        ..Default::default()
    })
}

fn jwt_expiry(jwt: &str) -> Option<i64> {
    let payload = URL_SAFE_NO_PAD.decode(jwt.split('.').nth(1)?).ok()?;
    serde_json::from_slice::<Value>(&payload).ok()?["exp"].as_i64()
}

/// The server that hosts an account with its own domain as the handle.
async fn find_host(http: &reqwest::Client, handle: &str) -> anyhow::Result<String> {
    let unknown = t!(error.no_such_handle);
    let did = if handle.starts_with("did:") {
        handle.to_owned()
    } else {
        let resp = http
            .get("https://public.api.bsky.app/xrpc/com.atproto.identity.resolveHandle")
            .query(&[("handle", handle)])
            .send()
            .await?;
        if resp.status() == StatusCode::BAD_REQUEST {
            bail!(unknown);
        }
        let v: Value = check(resp).await?.json().await?;
        v["did"].as_str().context(unknown)?.to_owned()
    };
    let url = match did.strip_prefix("did:web:") {
        Some(host) => format!(
            "{}/.well-known/did.json",
            public_origin(&format!("https://{host}")).context(unknown)?
        ),
        None if did.starts_with("did:plc:")
            && did[8..].chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            format!("https://plc.directory/{did}")
        }
        None => bail!(unknown),
    };
    let doc: Value = check(http.get(url).send().await?).await?.json().await?;
    let host = pds_endpoint(&doc).context(t!(error.no_server))?;
    // accounts hosted by Bluesky sign in at the common address
    Ok(if host.ends_with(".host.bsky.network") { ENTRYWAY.into() } else { host })
}

fn pds_endpoint(doc: &Value) -> Option<String> {
    doc["service"]
        .as_array()?
        .iter()
        .find(|s| s["id"].as_str().is_some_and(|id| id.ends_with("#atproto_pds")))
        .and_then(|s| public_origin(s["serviceEndpoint"].as_str()?))
}

/// https and a domain name only: the address comes from the account's public
/// record and must not lead into the local network.
fn public_origin(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    let host = url.domain()?;
    let local = !host.contains('.')
        || [".local", ".internal", ".lan", ".localhost", ".home.arpa"]
            .iter()
            .any(|s| host.ends_with(s));
    (url.scheme() == "https" && !local && url.username().is_empty())
        .then(|| url.origin().ascii_serialization())
}

pub(crate) struct Connect;

#[async_trait::async_trait]
impl crate::connector::Connector for Connect {
    fn platform(&self) -> Platform {
        Platform::BLUESKY
    }

    fn build(
        &self,
        mode: likes_core::model::AuthMode,
        cred: Credential,
    ) -> anyhow::Result<Option<std::sync::Arc<dyn Provider>>> {
        Ok(match mode {
            likes_core::model::AuthMode::OAuth => Some(std::sync::Arc::new(Bluesky::new(cred)?)),
            likes_core::model::AuthMode::Cookie => None,
        })
    }

    async fn sign_in_with_app_password(
        &self,
        name: &str,
        password: &str,
    ) -> anyhow::Result<Credential> {
        sign_in(name, password).await
    }

    /// The session refreshes itself; there is no app to register.
    async fn refresh(&self, _client_id: &str, cred: &Credential) -> anyhow::Result<Credential> {
        refresh(cred).await
    }

    async fn file_requests(
        &self,
        _login: Option<(likes_core::model::AuthMode, Credential)>,
        url: &str,
    ) -> anyhow::Result<Vec<FileRequest>> {
        Ok(file_requests(url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = "https://cdn.bsky.app/img/feed_fullsize/plain/did:plc:abc/bafkrei1";

    fn post(rkey: &str, embed: Value) -> Value {
        json!({
            "$type": "app.bsky.feed.defs#postView",
            "uri": format!("at://did:plc:abc/app.bsky.feed.post/{rkey}"),
            "author": {"did": "did:plc:abc", "handle": "artist.bsky.social", "labels": []},
            "record": {"text": "hello", "createdAt": "2026-12-18T18:27:26.546Z"},
            "embed": embed, "labels": []
        })
    }

    #[test]
    fn likes() {
        let images = json!({"$type": "app.bsky.embed.images#view", "images": [{"fullsize": FULL, "thumb": "https://t/"}, {"fullsize": FULL}]});
        let quote =
            json!({"$type": "app.bsky.embed.recordWithMedia#view", "media": images, "record": {}});
        let gallery = json!({"$type": "app.bsky.embed.gallery#view", "items": [{"fullsize": FULL, "thumbnail": "https://t/"}]});
        let video = json!({"$type": "app.bsky.embed.video#view", "playlist": "https://video.bsky.app/p.m3u8"});
        let quoted_only =
            json!({"$type": "app.bsky.embed.record#view", "record": {"embeds": [images]}});
        let mut adult_post = post("5", images.clone());
        adult_post["labels"] = json!([{"val": "porn"}]);
        let mut cleared = post("6", images.clone());
        cleared["labels"] = json!([{"val": "porn", "neg": true}, {"val": "spam"}]);
        let rows: Vec<Value> = [
            post("0", images),
            post("1", quote),
            post("2", gallery),
            post("3", video),
            post("4", quoted_only),
            adult_post,
            cleared,
        ]
        .into_iter()
        .map(|p| json!({ "post": p }))
        .collect();
        let page = parse_page(&json!({"feed": rows, "cursor": "next"}), "feed").unwrap();
        assert_eq!(page.next.as_deref(), Some("next"));
        assert_eq!(
            page.posts.iter().map(|p| p.media.len()).collect::<Vec<_>>(),
            [1, 1, 1, 1, 0, 1, 1]
        );
        assert_eq!(page.posts[3].media[0].kind, MediaKind::Video);
        assert_eq!(
            page.posts.iter().map(|p| p.nsfw).collect::<Vec<_>>(),
            [false, false, false, false, false, true, false]
        );
        let p = &page.posts[0];
        assert_eq!(
            (p.id.as_str(), p.author.as_str(), p.title.as_str()),
            ("0-abc", "artist.bsky.social", "hello")
        );
        assert_eq!(p.permalink, "https://bsky.app/profile/did:plc:abc/post/0");
        assert!(p.created_at.is_some());
        assert!(parse_page(&json!({}), "feed").is_err());
    }

    /// The public feed has the same post shape as likes; reads only, no account.
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn live_public_feed() {
        let http = client().unwrap();
        let url = "https://public.api.bsky.app/xrpc/app.bsky.feed.getAuthorFeed?actor=bsky.app&limit=50&filter=posts_with_media";
        let page =
            parse_page(&http.get(url).send().await.unwrap().json().await.unwrap(), "feed").unwrap();
        let pictures: Vec<_> = page
            .posts
            .iter()
            .flat_map(|p| &p.media)
            .filter(|m| m.kind == MediaKind::Image)
            .collect();
        assert!(page.posts.len() > 10 && pictures.len() > 5 && page.next.is_some());
        let file = reqwest::get(original_url(&pictures[0].url).unwrap())
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .bytes()
            .await
            .unwrap();
        let cdn = reqwest::get(&pictures[0].url).await.unwrap().bytes().await.unwrap();
        println!(
            "posts {}, pictures {}, original {} bytes, cdn {}",
            page.posts.len(),
            pictures.len(),
            file.len(),
            cdn.len()
        );
        assert!(file.len() > cdn.len());
        // a handle on its own domain, hosted by Bluesky
        assert_eq!(find_host(&http, "bsky.app").await.unwrap(), ENTRYWAY);
        assert!(find_host(&http, "no-such-name.example.com").await.is_err());
    }

    #[test]
    fn bookmarks_skip_posts_that_are_gone() {
        let gone = json!({"$type": "app.bsky.feed.defs#notFoundPost", "uri": "at://did:plc:x/app.bsky.feed.post/9", "notFound": true});
        let blocked = json!({"$type": "app.bsky.feed.defs#blockedPost", "uri": "at://did:plc:x/app.bsky.feed.post/8", "blocked": true, "author": {"did": "did:plc:x"}});
        let page = parse_page(&json!({"bookmarks": [{"item": gone}, {"item": blocked}, {"item": post("1", Value::Null)}]}), "bookmarks").unwrap();
        assert_eq!(page.posts.len(), 1);
        assert_eq!(page.next, None);
    }

    #[test]
    fn original_file() {
        let want = "https://bsky.social/xrpc/com.atproto.sync.getBlob?did=did:plc:abc&cid=bafkrei1";
        assert_eq!(original_url(FULL).as_deref(), Some(want));
        let tries: Vec<_> = file_requests(FULL).into_iter().map(|r| (r.url, r.optional)).collect();
        assert_eq!(tries, [(want.to_string(), true), (FULL.to_string(), false)]);
        assert_eq!(original_url(&format!("{FULL}@jpeg")).as_deref(), Some(want));
        assert_eq!(
            original_url("https://cdn.bsky.app/img/feed_fullsize/plain/did:plc:abc/x&y=1"),
            None
        );
        assert_eq!(original_url("https://i.redd.it/a.jpg"), None);
    }

    #[test]
    fn sign_in_input() {
        assert_eq!(identifier(" @Name.bsky.social "), "name.bsky.social");
        assert_eq!(identifier("https://bsky.app/profile/name.example/"), "name.example");
    }

    #[test]
    fn session_and_hosts() {
        let jwt = format!("h.{}.s", URL_SAFE_NO_PAD.encode(r#"{"exp":1800000000}"#));
        let doc = |url: &str| json!({"service": [{"id": "#atproto_pds", "serviceEndpoint": url}]});
        let c = session(&json!({"accessJwt": jwt, "refreshJwt": "r", "did": "did:plc:abc", "handle": "a.b", "didDoc": doc("https://pds.example.com/")}), ENTRYWAY).unwrap();
        assert_eq!(
            (c.expires_at, c.service.as_deref()),
            (Some(1_800_000_000), Some("https://pds.example.com"))
        );
        assert_eq!(c.account_id.as_deref(), Some("did:plc:abc"));
        for bad in [
            "http://pds.example.com",
            "https://127.0.0.1",
            "https://[::1]",
            "https://localhost",
            "https://nas.local",
            "https://u@pds.example.com",
        ] {
            assert_eq!(pds_endpoint(&doc(bad)), None, "{bad}");
        }
        assert!(session(&json!({"accessJwt": "a"}), ENTRYWAY).is_err());
    }
}
