//! X official API v2 (OAuth 2.0 user context, requires a paid API tier).

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use likes_core::model::*;
use likes_core::secrets::Credential;
use serde_json::Value;
use tokio::sync::OnceCell;

use crate::error::{ProviderError, Result};
use crate::http::{check, client};
use crate::x_graphql::photo_orig_url;
use crate::{Page, Provider};

const API: &str = "https://api.x.com/2";

pub struct XApi {
    http: reqwest::Client,
    token: String,
    me: OnceCell<(String, String)>,
}

impl XApi {
    pub fn new(cred: Credential) -> anyhow::Result<Self> {
        let token = cred.access_token.ok_or_else(|| anyhow::anyhow!("no access token"))?;
        Ok(Self { http: client()?, token, me: OnceCell::new() })
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let resp = self
            .http
            .get(format!("{API}{path}"))
            .bearer_auth(&self.token)
            .query(query)
            .send()
            .await?;
        Ok(check(resp).await?.json().await?)
    }

    /// (id, username)
    async fn me(&self) -> Result<&(String, String)> {
        self.me
            .get_or_try_init(|| async {
                let v = self.get("/users/me", &[]).await?;
                let id = v.pointer("/data/id").and_then(Value::as_str);
                let name = v.pointer("/data/username").and_then(Value::as_str);
                match (id, name) {
                    (Some(i), Some(n)) => Ok((i.to_string(), n.to_string())),
                    _ => Err(ProviderError::Auth("cannot resolve current user".into())),
                }
            })
            .await
    }
}

#[async_trait]
impl Provider for XApi {
    fn platform(&self) -> Platform {
        Platform::X
    }

    async fn whoami(&self) -> Result<String> {
        Ok(self.me().await?.1.clone())
    }

    async fn fetch_page(&self, source: Source, cursor: Option<String>) -> Result<Page> {
        let (id, _) = self.me().await?.clone();
        let path = match source {
            Source::X_LIKES => format!("/users/{id}/liked_tweets"),
            Source::X_BOOKMARKS => format!("/users/{id}/bookmarks"),
            _ => return Err(ProviderError::Parse(format!("{source:?} is not an X feed"))),
        };
        let mut q = vec![
            ("max_results", "100"),
            ("expansions", "attachments.media_keys,author_id"),
            ("media.fields", "url,type,variants"),
            ("tweet.fields", "created_at,possibly_sensitive,attachments"),
            ("user.fields", "username"),
        ];
        let c = cursor.unwrap_or_default();
        if !c.is_empty() {
            q.push(("pagination_token", c.as_str()));
        }
        parse_response(&self.get(&path, &q).await?)
    }
}

pub fn parse_response(v: &Value) -> Result<Page> {
    let empty = Vec::new();
    let arr = |p: &str| v.pointer(p).and_then(Value::as_array).unwrap_or(&empty);
    let media: HashMap<&str, &Value> = arr("/includes/media")
        .iter()
        .filter_map(|m| Some((m.get("media_key")?.as_str()?, m)))
        .collect();
    let users: HashMap<&str, &str> = arr("/includes/users")
        .iter()
        .filter_map(|u| Some((u.get("id")?.as_str()?, u.get("username")?.as_str()?)))
        .collect();

    let posts = arr("/data")
        .iter()
        .filter_map(|t| {
            let id = t.get("id")?.as_str()?.to_string();
            let author = t
                .get("author_id")
                .and_then(Value::as_str)
                .and_then(|a| users.get(a))
                .unwrap_or(&"unknown");
            let refs = t
                .pointer("/attachments/media_keys")
                .and_then(Value::as_array)
                .map(|keys| {
                    keys.iter()
                        .filter_map(|k| media.get(k.as_str()?))
                        .filter_map(|m| media_ref(m))
                        .collect()
                })
                .unwrap_or_default();
            Some(Post {
                platform: Platform::X,
                permalink: format!("https://x.com/{author}/status/{id}"),
                id,
                author: author.to_string(),
                title: t.get("text").and_then(Value::as_str).unwrap_or_default().to_string(),
                created_at: t
                    .get("created_at")
                    .and_then(Value::as_str)
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.with_timezone(&Utc)),
                community: None,
                nsfw: t.get("possibly_sensitive").and_then(Value::as_bool).unwrap_or(false),
                media: refs,
            })
        })
        .collect();
    let next = v.pointer("/meta/next_token").and_then(Value::as_str).map(str::to_string);
    Ok(Page { posts, next })
}

fn media_ref(m: &Value) -> Option<MediaRef> {
    match m.get("type")?.as_str()? {
        "photo" => {
            Some(MediaRef { url: photo_orig_url(m.get("url")?.as_str()?), kind: MediaKind::Image })
        }
        kind @ ("animated_gif" | "video") => {
            let best = m
                .get("variants")?
                .as_array()?
                .iter()
                .filter(|v| v.get("content_type").and_then(Value::as_str) == Some("video/mp4"))
                .max_by_key(|v| v.get("bit_rate").and_then(Value::as_u64).unwrap_or(0))?;
            Some(MediaRef {
                url: best.get("url")?.as_str()?.to_string(),
                kind: if kind == "video" { MediaKind::Video } else { MediaKind::Gif },
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_v2_response() {
        let v = json!({
            "data": [
                {"id": "1", "text": "hi", "author_id": "u1", "created_at": "2024-01-01T00:00:00.000Z",
                 "attachments": {"media_keys": ["3_1", "3_2"]}},
                {"id": "2", "text": "no media", "author_id": "u2"}
            ],
            "includes": {
                "media": [
                    {"media_key": "3_1", "type": "photo", "url": "https://pbs.twimg.com/media/X1.jpg"},
                    {"media_key": "3_2", "type": "video", "variants": [
                        {"content_type": "application/x-mpegURL", "url": "m3u8"},
                        {"content_type": "video/mp4", "bit_rate": 100, "url": "low.mp4"},
                        {"content_type": "video/mp4", "bit_rate": 900, "url": "high.mp4"}]}
                ],
                "users": [{"id": "u1", "username": "alice"}]
            },
            "meta": {"next_token": "N"}
        });
        let page = parse_response(&v).unwrap();
        assert_eq!(page.next.as_deref(), Some("N"));
        assert_eq!(page.posts[0].author, "alice");
        assert_eq!(
            page.posts[0].media[0].url,
            "https://pbs.twimg.com/media/X1?format=jpg&name=orig"
        );
        assert_eq!(page.posts[0].media[1].url, "high.mp4");
        assert_eq!(page.posts[1].author, "unknown");
    }
}
