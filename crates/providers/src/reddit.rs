//! Reddit: upvoted and saved listings.
//!
//! * Cookie mode: `https://www.reddit.com/user/{name}/{upvoted|saved}.json` with the
//!   browser session cookies.
//! * OAuth mode: `https://oauth.reddit.com/user/{name}/...` with a bearer token from
//!   the user's own installed app (scopes `identity history read`).

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use likes_core::model::*;
use likes_core::secrets::Credential;
use serde_json::Value;
use tokio::sync::OnceCell;

use crate::error::{ProviderError, Result};
use crate::http::{check, client, cookie_header};
use crate::{Page, Provider};

enum Auth {
    Cookie(String),
    Bearer(String),
}

pub struct RedditClient {
    http: reqwest::Client,
    auth: Auth,
    username: OnceCell<String>,
}

impl RedditClient {
    pub fn cookie(cred: Credential) -> anyhow::Result<Self> {
        if !cred.cookies.contains_key("reddit_session") {
            anyhow::bail!("reddit_session cookie is missing; log in again");
        }
        Ok(Self::with(Auth::Cookie(cookie_header(&cred.cookies)), cred.username)?)
    }

    pub fn oauth(cred: Credential) -> anyhow::Result<Self> {
        let token = cred.access_token.clone().ok_or_else(|| anyhow::anyhow!("no access token"))?;
        Ok(Self::with(Auth::Bearer(token), cred.username)?)
    }

    fn with(auth: Auth, username: Option<String>) -> reqwest::Result<Self> {
        let username = match username {
            Some(u) => OnceCell::new_with(Some(u)),
            None => OnceCell::new(),
        };
        Ok(Self { http: client()?, auth, username })
    }

    fn base(&self) -> &'static str {
        match self.auth {
            Auth::Cookie(_) => "https://www.reddit.com",
            Auth::Bearer(_) => "https://oauth.reddit.com",
        }
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let mut req = self.http.get(format!("{}{}", self.base(), path)).query(query);
        req = match &self.auth {
            Auth::Cookie(c) => req.header("cookie", c),
            Auth::Bearer(t) => req.bearer_auth(t),
        };
        let resp = check(req.send().await?).await?;
        // A logged-out session gets redirected to the login page.
        if resp.url().path().starts_with("/login") {
            return Err(ProviderError::Auth("session expired".into()));
        }
        let text = resp.text().await?;
        serde_json::from_str(&text)
            .map_err(|_| ProviderError::Parse(crate::http::truncate(&text, 200)))
    }

    async fn name(&self) -> Result<&String> {
        self.username
            .get_or_try_init(|| async {
                let me = match self.auth {
                    Auth::Cookie(_) => self.get("/api/me.json", &[]).await?,
                    Auth::Bearer(_) => self.get("/api/v1/me", &[]).await?,
                };
                let name =
                    me.pointer("/data/name").or_else(|| me.get("name")).and_then(Value::as_str);
                name.map(str::to_string).ok_or_else(|| ProviderError::Auth("not logged in".into()))
            })
            .await
    }
}

#[async_trait]
impl Provider for RedditClient {
    fn platform(&self) -> Platform {
        Platform::REDDIT
    }

    async fn whoami(&self) -> Result<String> {
        Ok(self.name().await?.clone())
    }

    async fn fetch_page(&self, source: Source, cursor: Option<String>) -> Result<Page> {
        let feed = match source {
            Source::REDDIT_UPVOTED => "upvoted",
            Source::REDDIT_SAVED => "saved",
            _ => return Err(ProviderError::Parse(format!("{source:?} is not a Reddit feed"))),
        };
        let name = self.name().await?.clone();
        let suffix = if matches!(self.auth, Auth::Cookie(_)) { ".json" } else { "" };
        let path = format!("/user/{name}/{feed}{suffix}");
        let after = cursor.unwrap_or_default();
        let mut query = vec![("limit", "100"), ("raw_json", "1")];
        if matches!(source, Source::REDDIT_SAVED) {
            query.push(("type", "links"));
        }
        if !after.is_empty() {
            query.push(("after", after.as_str()));
        }
        let listing = self.get(&path, &query).await?;
        // be gentle with the unofficial endpoint
        if matches!(self.auth, Auth::Cookie(_)) {
            tokio::time::sleep(Duration::from_millis(1200)).await;
        }
        parse_listing(&listing)
    }
}

pub fn parse_listing(listing: &Value) -> Result<Page> {
    let data = listing.get("data").ok_or_else(|| ProviderError::Parse("no listing data".into()))?;
    let children = data.get("children").and_then(Value::as_array).cloned().unwrap_or_default();
    let posts = children
        .iter()
        .filter(|c| c.get("kind").and_then(Value::as_str) == Some("t3"))
        .filter_map(|c| c.get("data"))
        .map(parse_post)
        .collect();
    let next = data.get("after").and_then(Value::as_str).map(str::to_string);
    Ok(Page { posts, next })
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn parse_post(d: &Value) -> Post {
    let created_at = d
        .get("created_utc")
        .and_then(Value::as_f64)
        .and_then(|t| DateTime::<Utc>::from_timestamp(t as i64, 0));
    // crossposts carry the media on the original post
    let media_src = d
        .get("crosspost_parent_list")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .unwrap_or(d);
    Post {
        platform: Platform::REDDIT,
        id: s(d, "id"),
        author: s(d, "author"),
        title: s(d, "title"),
        permalink: format!("https://www.reddit.com{}", s(d, "permalink")),
        created_at,
        community: d.get("subreddit").and_then(Value::as_str).map(str::to_string),
        nsfw: d.get("over_18").and_then(Value::as_bool).unwrap_or(false),
        media: extract_media(media_src),
    }
}

/// File extension of a gallery image on i.redd.it. Taken from the source preview
/// URL (`preview.redd.it/<id>.<ext>?…`) when present, otherwise from the MIME type
/// as is: Reddit stores image/jpeg files as .jpeg, and .jpg answers 404.
fn gallery_ext<'a>(id: &str, mime: &'a str, source_url: Option<&'a str>) -> &'a str {
    let from_url = source_url.and_then(|u| {
        let path = u.split(['?', '#']).next()?;
        let name = path.rsplit('/').next()?;
        let ext = name.strip_prefix(id)?.strip_prefix('.')?;
        (!ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())).then_some(ext)
    });
    from_url.unwrap_or_else(|| mime.rsplit('/').next().unwrap_or("jpeg"))
}

fn is_image_url(u: &str) -> bool {
    let path = u.split(['?', '#']).next().unwrap_or(u).to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".webp", ".gif"].iter().any(|e| path.ends_with(e))
}

pub fn extract_media(d: &Value) -> Vec<MediaRef> {
    // Galleries: ordered by gallery_data, details in media_metadata.
    if d.get("is_gallery").and_then(Value::as_bool) == Some(true) {
        let meta = d.get("media_metadata");
        let items = d.pointer("/gallery_data/items").and_then(Value::as_array);
        if let (Some(meta), Some(items)) = (meta, items) {
            return items
                .iter()
                .filter_map(|it| {
                    let id = it.get("media_id")?.as_str()?;
                    let m = meta.get(id)?;
                    if m.get("status").and_then(Value::as_str) != Some("valid") {
                        return None;
                    }
                    let kind = match m.get("e").and_then(Value::as_str) {
                        Some("AnimatedImage") => MediaKind::Gif,
                        Some("Image") => MediaKind::Image,
                        _ => return None,
                    };
                    let url = match kind {
                        MediaKind::Gif => m.pointer("/s/gif").and_then(Value::as_str)?.to_string(),
                        _ => {
                            let ext = gallery_ext(
                                id,
                                m.get("m").and_then(Value::as_str).unwrap_or("image/jpeg"),
                                m.pointer("/s/u").and_then(Value::as_str),
                            );
                            format!("https://i.redd.it/{id}.{ext}")
                        }
                    };
                    Some(MediaRef { url, kind })
                })
                .collect();
        }
    }

    if d.get("is_video").and_then(Value::as_bool) == Some(true) {
        let url = d.pointer("/media/reddit_video/fallback_url").and_then(Value::as_str);
        return url
            .map(|u| vec![MediaRef { url: u.to_string(), kind: MediaKind::Video }])
            .unwrap_or_default();
    }

    let url = d
        .get("url_overridden_by_dest")
        .or_else(|| d.get("url"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let hint = d.get("post_hint").and_then(Value::as_str);
    if is_image_url(url) {
        let kind = if url.to_ascii_lowercase().contains(".gif") {
            MediaKind::Gif
        } else {
            MediaKind::Image
        };
        return vec![MediaRef { url: url.to_string(), kind }];
    }
    if hint == Some("image")
        && let Some(src) = d.pointer("/preview/images/0/source/url").and_then(Value::as_str)
    {
        return vec![MediaRef { url: src.to_string(), kind: MediaKind::Image }];
    }
    Vec::new()
}

pub(crate) struct Connect;

static OAUTH: crate::connector::OAuthFlow = crate::connector::OAuthFlow {
    token_url: "https://www.reddit.com/api/v1/access_token",
    client: crate::connector::ClientAuth::Basic,
    scope: "identity history read",
    // for a refresh token
    extra: &[("duration", "permanent")],
    pkce: false,
    refusal_signs_out: false,
};

impl crate::connector::Connector for Connect {
    fn platform(&self) -> Platform {
        Platform::REDDIT
    }

    fn build(
        &self,
        mode: likes_core::model::AuthMode,
        cred: Credential,
    ) -> anyhow::Result<Option<std::sync::Arc<dyn Provider>>> {
        use likes_core::model::AuthMode;
        Ok(Some(match mode {
            AuthMode::Cookie => std::sync::Arc::new(RedditClient::cookie(cred)?),
            AuthMode::OAuth => std::sync::Arc::new(RedditClient::oauth(cred)?),
        }))
    }

    fn oauth(&self) -> Option<&'static crate::connector::OAuthFlow> {
        Some(&OAUTH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_extension() {
        assert_eq!(
            gallery_ext("abc", "image/jpeg", Some("https://preview.redd.it/abc.jpeg?width=1&s=x")),
            "jpeg"
        );
        assert_eq!(gallery_ext("abc", "image/jpeg", None), "jpeg");
        assert_eq!(
            gallery_ext("abc", "image/png", Some("https://preview.redd.it/other.png")),
            "png"
        );
    }

    #[test]
    fn parses_listing_fixture() {
        let v: Value =
            serde_json::from_str(include_str!("../tests/fixtures/reddit_upvoted.json")).unwrap();
        let page = parse_listing(&v).unwrap();
        assert_eq!(page.next.as_deref(), Some("t3_ccc"));
        assert_eq!(page.posts.len(), 4, "comment (t1) entries are skipped");

        let img = &page.posts[0];
        assert_eq!(img.id, "aaa");
        assert_eq!(img.community.as_deref(), Some("EarthPorn"));
        assert_eq!(
            img.media,
            vec![MediaRef { url: "https://i.redd.it/abc.jpeg".into(), kind: MediaKind::Image }]
        );

        let gallery = &page.posts[1];
        assert_eq!(gallery.media.len(), 2);
        assert_eq!(gallery.media[0].url, "https://i.redd.it/m2.png");
        assert_eq!(gallery.media[1].url, "https://i.redd.it/m1.jpg");

        let text = &page.posts[2];
        assert!(text.media.is_empty());

        let xpost = &page.posts[3];
        assert_eq!(xpost.media[0].url, "https://i.redd.it/orig.png");
        assert!(xpost.nsfw);
    }
}
