//! Tumblr user likes, including images in reblog trails.
use crate::{Page, Provider, ProviderError, Result, http};
use async_trait::async_trait;
use likes_core::model::{MediaKind, MediaRef, Platform, Post, Source};
use likes_core::secrets::Credential;
use serde_json::Value;

pub struct Tumblr {
    http: reqwest::Client,
    token: String,
}

impl Tumblr {
    pub fn new(cred: Credential) -> anyhow::Result<Self> {
        Ok(Self {
            http: http::client()?,
            token: cred
                .access_token
                .ok_or_else(|| anyhow::anyhow!("missing Tumblr access token"))?,
        })
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let response = self
            .http
            .get(format!("https://api.tumblr.com/v2/user/{path}"))
            .bearer_auth(&self.token)
            .query(query)
            .send()
            .await?;
        let mut data: Value = http::check(response).await?.json().await?;
        Ok(data["response"].take())
    }
}

#[async_trait]
impl Provider for Tumblr {
    fn platform(&self) -> Platform {
        Platform::TUMBLR
    }

    async fn whoami(&self) -> Result<String> {
        let response = self.get("info", &[]).await?;
        response["user"]["name"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| ProviderError::Parse("missing Tumblr username".into()))
    }

    async fn fetch_page(&self, source: Source, cursor: Option<String>) -> Result<Page> {
        if source != Source::TUMBLR_LIKES {
            return Err(ProviderError::Other(anyhow::anyhow!("unsupported Tumblr feed")));
        }
        // Start in timestamp mode so Tumblr returns a "before" link even on page one.
        let before = cursor.unwrap_or_else(|| (chrono::Utc::now().timestamp() + 1).to_string());
        let query = [("npf", "true"), ("limit", "20"), ("before", before.as_str())];
        let data = self.get("likes", &query).await?;
        parse_page(&data, Some(&before))
    }
}

fn parse_page(data: &Value, before: Option<&str>) -> Result<Page> {
    let rows = data["liked_posts"]
        .as_array()
        .ok_or_else(|| ProviderError::Parse("missing liked_posts".into()))?;
    let posts = rows.iter().map(parse_post).collect::<Result<Vec<_>>>()?;
    let next = data
        .pointer("/_links/next/query_params/before")
        .and_then(number)
        .or_else(|| if rows.len() == 20 { number(&rows.last()?["liked_timestamp"]) } else { None });
    if rows.len() == 20 && next.is_none() {
        return Err(ProviderError::Parse("missing Tumblr likes cursor".into()));
    }
    if let Some(prev) = before.and_then(|v| v.parse::<u64>().ok())
        && next.is_some_and(|n| n >= prev)
    {
        return Err(ProviderError::Parse("Tumblr likes cursor did not advance".into()));
    }
    Ok(Page { posts, next: next.map(|n| n.to_string()) })
}

fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

fn image(v: &Value) -> Option<MediaRef> {
    let raw = v["url"].as_str()?;
    let url = url::Url::parse(raw).ok()?;
    let host = url.host_str()?;
    if url.scheme() != "https"
        || !(host == "media.tumblr.com" || host.ends_with(".media.tumblr.com"))
    {
        return None;
    }
    let kind = if v["type"] == "image/gif" || url.path().to_ascii_lowercase().ends_with(".gif") {
        MediaKind::Gif
    } else {
        MediaKind::Image
    };
    Some(MediaRef { url: raw.into(), kind })
}

fn parse_post(p: &Value) -> Result<Post> {
    let id = number(&p["id_string"])
        .or_else(|| number(&p["id"]))
        .ok_or_else(|| ProviderError::Parse("missing Tumblr post ID".into()))?
        .to_string();
    let author = p["blog_name"]
        .as_str()
        .or_else(|| p["blog"]["name"].as_str())
        .unwrap_or_default()
        .to_owned();
    let mut media = Vec::new();
    let mut add = |item: MediaRef| {
        if !media.contains(&item) {
            media.push(item);
        }
    };
    for part in p["trail"].as_array().into_iter().flatten().chain(std::iter::once(p)) {
        for block in
            part["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "image")
        {
            if let Some((_, item)) = block["media"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    Some((
                        (m["has_original_dimensions"] == true, m["width"].as_u64().unwrap_or(0)),
                        image(m)?,
                    ))
                })
                .max_by_key(|(key, _)| *key)
            {
                add(item);
            }
        }
    }
    if media.is_empty() {
        media.extend(
            p["photos"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|photo| image(&photo["original_size"])),
        );
    }
    Ok(Post {
        platform: Platform::TUMBLR,
        permalink: p["post_url"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("https://www.tumblr.com/{author}/{id}")),
        id,
        author,
        media,
        title: p["summary"].as_str().or_else(|| p["title"].as_str()).unwrap_or_default().into(),
        created_at: p["timestamp"].as_i64().and_then(|s| chrono::DateTime::from_timestamp(s, 0)),
        community: None,
        nsfw: p["is_nsfw"] == true
            || p["blog"]["is_nsfw"] == true
            || p["is_adult"] == true
            || p["community_labels"].as_array().is_some_and(|v| !v.is_empty()),
    })
}

pub(crate) struct Connect;

static OAUTH: crate::connector::OAuthFlow = crate::connector::OAuthFlow {
    token_url: "https://api.tumblr.com/v2/oauth2/token",
    client: crate::connector::ClientAuth::IdAndSecret,
    scope: "basic offline_access",
    extra: &[],
    pkce: false,
    refusal_signs_out: true,
};

impl crate::connector::Connector for Connect {
    fn platform(&self) -> Platform {
        Platform::TUMBLR
    }

    fn build(
        &self,
        mode: likes_core::model::AuthMode,
        cred: Credential,
    ) -> anyhow::Result<Option<std::sync::Arc<dyn Provider>>> {
        Ok(match mode {
            likes_core::model::AuthMode::OAuth => Some(std::sync::Arc::new(Tumblr::new(cred)?)),
            likes_core::model::AuthMode::Cookie => None,
        })
    }

    fn oauth(&self) -> Option<&'static crate::connector::OAuthFlow> {
        Some(&OAUTH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gallery_includes_trail_and_best_image_once() {
        let photo = json!({"type":"image","media":[
            {"url":"https://64.media.tumblr.com/a.jpg","width":1200},
            {"url":"https://64.media.tumblr.com/small.jpg","width":200},
            {"url":"https://media.tumblr.com.example.org/b.jpg","width":2000}
        ]});
        let data = json!({
            "liked_posts":[{"id_string":"987654321012345678","blog_name":"artist","is_nsfw":true,
                "trail":[{"content":[photo]}],
                "content":[photo,{"type":"image","media":[{"url":"https://media.tumblr.com/b.gif"}]}]},
                {"id":22,"content":[{"type":"text","text":"hello"}]}],
            "_links":{"next":{"query_params":{"before":"101"}}}
        });
        let page = parse_page(&data, Some("102")).unwrap();
        assert_eq!(page.next.as_deref(), Some("101"));
        assert!(parse_page(&data, Some("101")).is_err());
        assert_eq!(page.posts.len(), 2);
        let post = &page.posts[0];
        assert_eq!(post.id, "987654321012345678");
        assert_eq!(post.author, "artist");
        assert!(post.nsfw);
        assert_eq!(post.media.len(), 2);
        assert_eq!(post.media[0].url, "https://64.media.tumblr.com/a.jpg");
        assert_eq!(post.media[1].kind, MediaKind::Gif);
        assert!(page.posts[1].media.is_empty());
    }

    #[test]
    fn legacy_likes_paginate_by_like_time() {
        let rows = vec![
            json!({"id":4,"timestamp":30,"liked_timestamp":99,
            "photos":[{"original_size":{"url":"https://66.media.tumblr.com/p.png"}}]});
            20
        ];
        let page = parse_page(&json!({"liked_posts":rows}), None).unwrap();
        assert_eq!(page.next.as_deref(), Some("99"));
        assert_eq!(page.posts[0].media.len(), 1);
        assert_eq!(parse_page(&json!({"liked_posts":[]}), Some("99")).unwrap().next, None);
        assert!(parse_page(&json!({}), None).is_err());
    }
}
