//! Pixiv bookmarks through the site's own JSON API, with the browser session.
//!
//! The listing shows only a preview of the first page of a work. The address of
//! every original follows from it, except the file type, so the download tries
//! them in turn (`file_requests`).

use likes_core::t;
use std::sync::LazyLock;

use async_trait::async_trait;
use likes_core::model::*;
use likes_core::secrets::Credential;
use likes_core::service::pixiv_user_id;
use reqwest::header::{ACCEPT, CONTENT_TYPE, COOKIE, REFERER};
use serde_json::Value;

use crate::error::{ProviderError, Result};
use crate::http::{check, client, truncate};
use crate::{FileRequest, Page, Provider};

const SITE: &str = "https://www.pixiv.net";
/// The picture server answers 403 without it.
const FILE_REFERER: &str = "https://www.pixiv.net/";
/// The site's own page size.
const PAGE: u64 = 48;

pub struct Pixiv {
    http: reqwest::Client,
    session: String,
    user: String,
}

impl Pixiv {
    pub fn new(cred: Credential) -> anyhow::Result<Self> {
        let session = cred.cookies.get("PHPSESSID").cloned().unwrap_or_default();
        let user = pixiv_user_id(&session)
            .ok_or_else(|| ProviderError::Auth(t!(error.pixiv_visitor).into()))?
            .to_owned();
        Ok(Self { http: client()?, session, user })
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let resp = self
            .http
            .get(format!("{SITE}{path}"))
            .header(COOKIE, format!("PHPSESSID={}", self.session))
            .header(REFERER, FILE_REFERER)
            .header(ACCEPT, "application/json")
            .send()
            .await?;
        let status = resp.status();
        let json = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.contains("json"));
        if status.as_u16() == 429 || status.is_server_error() {
            check(resp).await?;
            return Err(ProviderError::Parse(format!("HTTP {status}")));
        }
        if !json {
            // a bot check, not a rejected session: the sign-in stays
            return Err(ProviderError::Other(anyhow::anyhow!(t!(
                error.pixiv_page,
                status = status
            ))));
        }
        body(resp.json().await?)
    }

    async fn bookmarks(&self, rest: &str, offset: u64, limit: u64) -> Result<Value> {
        let path = format!(
            "/ajax/user/{}/illusts/bookmarks?tag=&offset={offset}&limit={limit}&rest={rest}",
            self.user
        );
        match self.get(&path).await {
            // the same "invalid request" for an ended session and for a real error:
            // this address works for any signed-in account
            Err(ProviderError::Parse(msg)) => match self.get("/ajax/user/extra").await {
                Err(ProviderError::Parse(_)) => Err(ProviderError::Auth(msg)),
                _ => Err(ProviderError::Parse(msg)),
            },
            other => other,
        }
    }
}

#[async_trait]
impl Provider for Pixiv {
    fn platform(&self) -> Platform {
        Platform::PIXIV
    }

    async fn whoami(&self) -> Result<String> {
        // the profile is public; only the bookmarks prove the session works
        self.bookmarks("show", 0, 1).await?;
        let v = self.get(&format!("/ajax/user/{}", self.user)).await?;
        v["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| ProviderError::Parse("missing Pixiv name".into()))
    }

    async fn fetch_page(&self, source: Source, cursor: Option<String>) -> Result<Page> {
        let rest = match source {
            Source::PIXIV_BOOKMARKS => "show",
            Source::PIXIV_PRIVATE_BOOKMARKS => "hide",
            _ => return Err(ProviderError::Other(anyhow::anyhow!("unsupported Pixiv feed"))),
        };
        let offset = cursor.and_then(|c| c.parse().ok()).unwrap_or(0);
        parse_page(&self.bookmarks(rest, offset, PAGE).await?, offset)
    }
}

/// The API wraps every answer as {error, message, body}.
fn body(mut v: Value) -> Result<Value> {
    if v["error"].as_bool() != Some(false) {
        return Err(ProviderError::Parse(truncate(
            v["message"].as_str().unwrap_or("no message"),
            300,
        )));
    }
    Ok(v["body"].take())
}

fn parse_page(v: &Value, offset: u64) -> Result<Page> {
    let works =
        v["works"].as_array().ok_or_else(|| ProviderError::Parse("missing works".into()))?;
    let total = v["total"].as_u64().ok_or_else(|| ProviderError::Parse("missing total".into()))?;
    let next = offset + PAGE;
    Ok(Page {
        posts: works.iter().filter_map(parse_work).collect(),
        next: (!works.is_empty() && next < total).then(|| next.to_string()),
    })
}

fn parse_work(w: &Value) -> Option<Post> {
    // deleted works come with a number instead of a string
    let id =
        w["id"].as_str().map(str::to_owned).or_else(|| w["id"].as_u64().map(|n| n.to_string()))?;
    let preview = w["url"].as_str().unwrap_or_default();
    let media = |n: u64, kind| page_url(preview, n).map(|url| MediaRef { url, kind });
    let media = match w["illustType"].as_u64() {
        // deleted and hidden ones have no usable preview
        _ if w["isMasked"].as_bool() == Some(true) => vec![],
        Some(0) => (0..w["pageCount"].as_u64().unwrap_or(1).clamp(1, 500))
            .filter_map(|n| media(n, MediaKind::Image))
            .collect(),
        // an animation: a zip of frames, skipped like videos
        Some(2) => media(0, MediaKind::Video).into_iter().collect(),
        // manga is not downloaded
        _ => vec![],
    };
    Some(Post {
        platform: Platform::PIXIV,
        permalink: format!("{SITE}/artworks/{id}"),
        id,
        author: w["userName"].as_str().unwrap_or_default().to_owned(),
        title: w["title"].as_str().unwrap_or_default().to_owned(),
        created_at: w["createDate"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.to_utc()),
        community: None,
        nsfw: w["xRestrict"].as_u64().unwrap_or(0) > 0,
        media,
    })
}

/// The original of page `n`, as a JPEG until the download finds out better.
fn page_url(preview: &str, n: u64) -> Option<String> {
    static PREVIEW: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^https://i\.pximg\.net/.*/img/(\d{4}(?:/\d\d){5})/(\d+(?:-[0-9a-f]+)?)_(?:p0|ugoira0|square|master|custom)").unwrap()
    });
    let c = PREVIEW.captures(preview)?;
    Some(format!("https://i.pximg.net/img-original/img/{}/{}_p{n}.jpg", &c[1], &c[2]))
}

/// Where the file of a stored link may be, best first: the original in each type
/// Pixiv accepts, then its 1200-pixel copy.
fn original_urls(url: &str) -> Vec<String> {
    let Some(stem) =
        url.strip_prefix("https://i.pximg.net/img-original/").and_then(|r| r.strip_suffix(".jpg"))
    else {
        return vec![url.to_owned()];
    };
    ["jpg", "png", "gif"]
        .iter()
        .map(|ext| format!("https://i.pximg.net/img-original/{stem}.{ext}"))
        .chain([format!("https://i.pximg.net/img-master/{stem}_master1200.jpg")])
        .collect()
}

pub(crate) fn file_requests(url: &str) -> Vec<FileRequest> {
    original_urls(url)
        .into_iter()
        .map(|u| FileRequest { referer: Some(FILE_REFERER.into()), ..FileRequest::plain(u) })
        .collect()
}

pub(crate) struct Connect;

#[async_trait]
impl crate::connector::Connector for Connect {
    fn platform(&self) -> Platform {
        Platform::PIXIV
    }

    fn build(
        &self,
        mode: likes_core::model::AuthMode,
        cred: Credential,
    ) -> anyhow::Result<Option<std::sync::Arc<dyn Provider>>> {
        Ok(match mode {
            likes_core::model::AuthMode::Cookie => Some(std::sync::Arc::new(Pixiv::new(cred)?)),
            likes_core::model::AuthMode::OAuth => None,
        })
    }

    async fn file_requests(
        &self,
        _login: Option<(AuthMode, Credential)>,
        url: &str,
    ) -> anyhow::Result<Vec<FileRequest>> {
        Ok(file_requests(url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SQUARE: &str = "https://i.pximg.net/c/250x250_80_a2/img-master/img/2026/12/21/05/18/17/153498190_p0_square1200.jpg";
    const CUSTOM: &str = "https://i.pximg.net/c/250x250_80_a2/custom-thumb/img/2026/12/21/05/18/17/153498190_p0_custom1200.jpg";
    const ORIGINAL: &str = "https://i.pximg.net/img-original/img/2026/12/21/05/18/17/153498190";

    fn work(id: &str, kind: u64, pages: u64, url: &str) -> Value {
        json!({
            "id": id, "title": "散歩", "illustType": kind, "xRestrict": 0, "url": url, "userId": "743604",
            "userName": "幸永", "pageCount": pages, "createDate": "2026-12-21T05:18:17+09:00", "isMasked": false
        })
    }

    #[test]
    fn bookmarks() {
        let mut adult = work("5", 0, 1, CUSTOM);
        adult["xRestrict"] = json!(1);
        let gone = json!({
            "id": 6, "title": "-----", "illustType": 0, "xRestrict": 0, "userId": "0", "userName": "-----", "pageCount": 1,
            "url": "https://s.pximg.net/common/images/limit_unknown_360.png", "createDate": "2020-01-01T00:00:00+09:00", "isMasked": true
        });
        let works = json!([
            work("1", 0, 3, SQUARE),
            work("2", 1, 20, SQUARE),
            work("3", 2, 1, SQUARE),
            adult,
            gone
        ]);
        let page = parse_page(&json!({"works": works, "total": 100}), 0).unwrap();
        assert_eq!(page.next.as_deref(), Some("48"));
        assert_eq!(page.posts.iter().map(|p| p.media.len()).collect::<Vec<_>>(), [3, 0, 1, 1, 0]);
        assert_eq!(page.posts[2].media[0].kind, MediaKind::Video);
        assert_eq!(
            page.posts.iter().map(|p| p.nsfw).collect::<Vec<_>>(),
            [false, false, false, true, false]
        );
        let p = &page.posts[0];
        assert_eq!((p.id.as_str(), p.author.as_str(), p.title.as_str()), ("1", "幸永", "散歩"));
        assert_eq!(p.permalink, "https://www.pixiv.net/artworks/1");
        assert_eq!(p.created_at.unwrap().to_rfc3339(), "2026-12-20T20:18:17+00:00");
        assert_eq!(p.media[2].url, format!("{ORIGINAL}_p2.jpg"));
        assert_eq!(page.posts[3].media[0].url, format!("{ORIGINAL}_p0.jpg"));
        assert_eq!(page.posts[4].id, "6");
    }

    #[test]
    fn last_page_and_bad_answers() {
        let one = json!([work("1", 0, 1, SQUARE)]);
        assert_eq!(parse_page(&json!({"works": one, "total": 96}), 48).unwrap().next, None);
        assert_eq!(
            parse_page(&json!({"works": one, "total": 97}), 48).unwrap().next.as_deref(),
            Some("96")
        );
        assert!(parse_page(&json!({"works": [], "total": 97}), 0).unwrap().next.is_none());
        assert!(parse_page(&json!([]), 0).is_err());
        let refused = body(json!({"error": true, "message": "Invalid request.", "body": []}));
        assert!(matches!(refused, Err(ProviderError::Parse(m)) if m == "Invalid request."));
        assert!(body(json!({"unexpected": 1})).is_err());
    }

    #[test]
    fn file_addresses() {
        assert_eq!(
            original_urls(&format!("{ORIGINAL}_p1.jpg")),
            [
                format!("{ORIGINAL}_p1.jpg"),
                format!("{ORIGINAL}_p1.png"),
                format!("{ORIGINAL}_p1.gif"),
                "https://i.pximg.net/img-master/img/2026/12/21/05/18/17/153498190_p1_master1200.jpg".to_string(),
            ]
        );
        assert!(
            file_requests(&format!("{ORIGINAL}_p1.jpg"))
                .iter()
                .all(|r| r.referer.as_deref() == Some(FILE_REFERER) && !r.optional)
        );
        let limited = "https://i.pximg.net/c/250x250_80_a2/img-master/img/2026/12/21/05/18/17/153498190-0a1b2c_p0_square1200.jpg";
        assert_eq!(
            page_url(limited, 1).unwrap(),
            "https://i.pximg.net/img-original/img/2026/12/21/05/18/17/153498190-0a1b2c_p1.jpg"
        );
        assert_eq!(
            page_url("https://example.com/img/2026/12/21/05/18/17/1_p0_square1200.jpg", 0),
            None
        );
        assert_eq!(original_urls("https://i.redd.it/a.jpg"), ["https://i.redd.it/a.jpg"]);
    }

    #[test]
    fn a_visitor_cookie_is_not_a_session() {
        let cred = |v: &str| Credential {
            cookies: [("PHPSESSID".to_string(), v.to_string())].into(),
            ..Default::default()
        };
        assert!(Pixiv::new(cred("12345_secret")).is_ok());
        let e = Pixiv::new(cred("guestsecret")).err().unwrap();
        assert!(
            matches!(e.downcast_ref(), Some(ProviderError::Auth(_)))
                && !e.to_string().contains("guestsecret")
        );
    }

    /// Public works only; no account.
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn live_public_works() {
        let http = client().unwrap();
        let get =
            async |url: &str| http.get(url).header(REFERER, FILE_REFERER).send().await.unwrap();
        let ranking: Value =
            get(&format!("{SITE}/ranking.php?mode=daily&content=illust&format=json"))
                .await
                .json()
                .await
                .unwrap();
        let mut types = std::collections::BTreeSet::new();
        for row in ranking["contents"].as_array().unwrap().iter().take(12) {
            let id = row["illust_id"].as_u64().unwrap().to_string();
            let user = row["user_id"].as_u64().unwrap();
            let top = body(
                get(&format!("{SITE}/ajax/user/{user}/profile/top")).await.json().await.unwrap(),
            )
            .unwrap();
            let Some(w) = top["illusts"].get(&id) else { continue };
            let post = parse_work(w).unwrap();
            let pages =
                body(get(&format!("{SITE}/ajax/illust/{id}/pages")).await.json().await.unwrap())
                    .unwrap();
            let real: Vec<&str> = pages
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["urls"]["original"].as_str().unwrap())
                .collect();
            assert_eq!(post.media.len(), real.len(), "{id}");
            for (m, real) in post.media.iter().zip(&real) {
                assert!(original_urls(&m.url).iter().any(|u| u == real), "{} / {real}", m.url);
                types.insert(real.rsplit('.').next().unwrap().to_owned());
            }
        }
        println!("types seen: {types:?}");
        assert!(!types.is_empty());
    }
}
