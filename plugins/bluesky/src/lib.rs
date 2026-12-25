//! Bluesky likes and bookmarks through the AT Protocol, as a plugin of Likes Sync.
//!
//! The same service is built into the program; this is an example to start from. The app
//! password is traded once for a session, and the refresh token then keeps it alive.

wit_bindgen::generate!({ path: "../wit", world: "plugin" });

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};

use exports::likes_sync::plugin::service::Guest;
use likes_sync::plugin::host::{self, Request, Response};
use likes_sync::plugin::types::*;

/// Signs in the accounts hosted by Bluesky itself and serves their files.
const ENTRYWAY: &str = "https://bsky.social";
/// Labels that hide a post behind a warning in the official app.
const ADULT_LABELS: [&str; 6] = ["porn", "sexual", "nudity", "graphic-media", "gore", "nsfw"];
/// Pages without a single visible post (deleted, blocked) to skip in one go.
const MAX_EMPTY_PAGES: usize = 20;

struct Bluesky;

impl Guest for Bluesky {
    fn whoami(session: Session) -> Result<String, Error> {
        let v = get(&session, "com.atproto.server.getSession", &[])?;
        text(&v, "handle")
    }

    fn fetch_page(
        session: Session,
        feed: String,
        mut cursor: Option<String>,
    ) -> Result<Page, Error> {
        let (method, list) = match feed.as_str() {
            "likes" => ("app.bsky.feed.getActorLikes", "feed"),
            "bookmarks" => ("app.bsky.bookmark.getBookmarks", "bookmarks"),
            _ => return Err(Error::Other(format!("no feed {feed}"))),
        };
        let did = kept(&session, "did").unwrap_or_default();
        // An empty page ends a sync, but here it may only mean that every post on it is gone.
        for _ in 0..MAX_EMPTY_PAGES {
            let mut query = vec![("limit", "100")];
            if feed == "likes" {
                query.push(("actor", did));
            }
            if let Some(c) = &cursor {
                query.push(("cursor", c));
            }
            let page = parse_page(&get(&session, method, &query)?, list)?;
            if !page.posts.is_empty() || page.next.is_none() || page.next == cursor {
                return Ok(page);
            }
            cursor = page.next;
        }
        Err(Error::Other("too many empty pages".into()))
    }

    fn sign_in(name: String, password: String) -> Result<Session, Error> {
        let name = name.strip_prefix("https://bsky.app/profile/").unwrap_or(&name);
        let name = name.trim_start_matches('@').trim_end_matches('/').to_ascii_lowercase();
        let answer = send(Request {
            method: "POST".into(),
            url: format!("{ENTRYWAY}/xrpc/com.atproto.server.createSession"),
            headers: vec![("content-type".into(), "application/json".into())],
            body: Some(json!({ "identifier": name, "password": password }).to_string().into()),
        })?;
        if answer.status == 401 {
            return Err(Error::Other(match host::language().as_str() {
                "ru" => "Bluesky не принял имя пользователя или пароль приложения".into(),
                _ => "Bluesky did not accept the handle or the app password".into(),
            }));
        }
        new_session(&read(answer)?)
    }

    fn refresh(session: Session) -> Result<Session, Error> {
        let token = session.refresh_token.as_deref().unwrap_or_default();
        let answer = send(Request {
            method: "POST".into(),
            url: format!("{}/xrpc/com.atproto.server.refreshSession", server(&session)),
            headers: vec![("authorization".into(), format!("Bearer {token}"))],
            body: None,
        })?;
        new_session(&read(answer)?)
    }

    /// The feed links to recompressed pictures: take the uploaded file when it is served.
    fn file_requests(url: String) -> Vec<FileRequest> {
        let plain = |url, optional| FileRequest { url, referer: None, optional };
        original(&url).map(|u| plain(u, true)).into_iter().chain([plain(url, false)]).collect()
    }
}

export!(Bluesky);

fn kept<'a>(session: &'a Session, name: &str) -> Option<&'a str> {
    session.data.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// The server that hosts the account.
fn server(session: &Session) -> &str {
    kept(session, "server").unwrap_or(ENTRYWAY)
}

fn text(v: &Value, name: &str) -> Result<String, Error> {
    v[name]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| Error::Other(format!("no {name} in the answer")))
}

// ---------------------------------------------------------------- requests

fn send(request: Request) -> Result<Response, Error> {
    host::http(&request).map_err(|e| {
        Error::Other(match e {
            host::HttpError::NotAllowed => "the address is not allowed".into(),
            host::HttpError::TooLarge => "the answer is too large".into(),
            host::HttpError::Failed(why) => why,
        })
    })
}

fn get(session: &Session, method: &str, query: &[(&str, &str)]) -> Result<Value, Error> {
    let query: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", encoded(v))).collect();
    let token = session.access_token.as_deref().unwrap_or_default();
    read(send(Request {
        method: "GET".into(),
        url: format!("{}/xrpc/{method}?{}", server(session), query.join("&")),
        headers: vec![("authorization".into(), format!("Bearer {token}"))],
        body: None,
    })?)
}

fn encoded(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn read(answer: Response) -> Result<Value, Error> {
    let body: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
    let name = body["error"].as_str().unwrap_or_default();
    let message =
        format!("HTTP {} {name} {}", answer.status, body["message"].as_str().unwrap_or_default());
    match answer.status {
        200..=299 => Ok(body),
        401 | 403 => Err(Error::Auth(message)),
        // a dead session is reported as a bad request with a name
        400 if matches!(name, "ExpiredToken" | "InvalidToken" | "AccountTakedown") => {
            Err(Error::Auth(message))
        }
        429 => {
            let reset = answer
                .headers
                .iter()
                .find(|(k, _)| k == "ratelimit-reset")
                .and_then(|(_, v)| v.parse::<i64>().ok());
            Err(Error::RateLimited(reset.map_or(60, |at| (at - now()).max(1) as u32)))
        }
        _ => Err(Error::Other(message)),
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

// ---------------------------------------------------------------- sign-in

fn new_session(v: &Value) -> Result<Session, Error> {
    let access = text(v, "accessJwt")?;
    // like the official client: talk to the account's own server from now on
    let own = v["didDoc"]["service"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["id"].as_str().is_some_and(|id| id.ends_with("#atproto_pds")))
        .and_then(|s| s["serviceEndpoint"].as_str())
        // the program lets this plugin go only to the servers of Bluesky
        .filter(|s| s.starts_with("https://") && s.ends_with(".host.bsky.network"));
    Ok(Session {
        username: v["handle"].as_str().map(str::to_owned),
        expires_at: Some(expiry(&access).unwrap_or_else(|| now() + 3600)),
        access_token: Some(access),
        refresh_token: Some(text(v, "refreshJwt")?),
        cookies: Vec::new(),
        data: vec![
            ("did".into(), text(v, "did")?),
            ("server".into(), own.unwrap_or(ENTRYWAY).to_owned()),
        ],
    })
}

fn expiry(jwt: &str) -> Option<i64> {
    let payload = URL_SAFE_NO_PAD.decode(jwt.split('.').nth(1)?).ok()?;
    serde_json::from_slice::<Value>(&payload).ok()?["exp"].as_i64()
}

// ---------------------------------------------------------------- posts

fn parse_page(data: &Value, list: &str) -> Result<Page, Error> {
    let rows = data[list].as_array().ok_or_else(|| Error::Other(format!("no {list}")))?;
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
        // record keys are unique only within one account
        id: format!("{rkey}-{}", did.trim_start_matches("did:plc:")),
        author: handle.to_owned(),
        title: record["text"].as_str().unwrap_or_default().to_owned(),
        // the DID stays valid when the author changes the handle
        link: format!("https://bsky.app/profile/{did}/post/{rkey}"),
        created_at: record["createdAt"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.timestamp()),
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

/// Pictures of the post itself; those of a quoted post belong to that post. Videos are
/// left out: the program does not download them.
fn media(embed: &Value) -> Vec<Media> {
    let embed = match embed["$type"].as_str() {
        Some("app.bsky.embed.recordWithMedia#view") => &embed["media"],
        _ => embed,
    };
    let list = match embed["$type"].as_str() {
        Some("app.bsky.embed.images#view") => &embed["images"],
        Some("app.bsky.embed.gallery#view") => &embed["items"],
        _ => return Vec::new(),
    };
    let mut out: Vec<Media> = Vec::new();
    for url in list.as_array().into_iter().flatten().filter_map(|i| i["fullsize"].as_str()) {
        if !out.iter().any(|m| m.url == url) {
            out.push(Media { url: url.into(), kind: MediaKind::Image });
        }
    }
    out
}

/// The uploaded file behind a CDN picture, which is scaled down and recompressed.
fn original(cdn: &str) -> Option<String> {
    let path = cdn.strip_prefix("https://cdn.bsky.app/img/feed_fullsize/plain/")?;
    let (did, cid) = path.split_once('/')?;
    let cid = cid.split('@').next()?;
    let ok = |s: &str, extra: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    (did.starts_with("did:") && ok(did, ":.-_") && ok(cid, ""))
        .then(|| format!("{ENTRYWAY}/xrpc/com.atproto.sync.getBlob?did={did}&cid={cid}"))
}
