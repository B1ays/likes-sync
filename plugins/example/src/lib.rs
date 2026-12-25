//! An example plugin of Likes Sync, to start from. The service is made up: its API is
//! plain JSON at api.example.com, and an app password is traded for a session.

wit_bindgen::generate!({ path: "../wit", world: "plugin" });

use serde_json::{Value, json};

use exports::likes_sync::plugin::service::Guest;
use likes_sync::plugin::host::{self, Request, Response};
use likes_sync::plugin::types::*;

const API: &str = "https://api.example.com";

struct Example;

impl Guest for Example {
    fn whoami(session: Session) -> Result<String, Error> {
        text(&get(&session, "/me")?, "name")
    }

    fn fetch_page(session: Session, feed: String, cursor: Option<String>) -> Result<Page, Error> {
        // the account's number was put into the session when signing in
        let account = session.data.iter().find(|(k, _)| k == "account").map(|(_, v)| v.as_str());
        let mut path = format!("/users/{}/{feed}?limit=100", account.unwrap_or_default());
        if let Some(c) = cursor {
            path += &format!("&cursor={}", encoded(&c));
        }
        let answer = get(&session, &path)?;
        let posts = answer["posts"].as_array().ok_or_else(|| Error::Other("no posts".into()))?;
        Ok(Page {
            posts: posts.iter().filter_map(parse_post).collect(),
            next: answer["next"].as_str().map(str::to_owned),
        })
    }

    fn sign_in(name: String, password: String) -> Result<Session, Error> {
        let answer = send(Request {
            method: "POST".into(),
            url: format!("{API}/session"),
            headers: vec![("content-type".into(), "application/json".into())],
            body: Some(json!({ "name": name.trim(), "password": password }).to_string().into()),
        })?;
        if answer.status == 401 {
            // error texts are shown to the user as they are
            return Err(Error::Other(match host::language().as_str() {
                "ru" => "Имя или пароль приложения не подошли".into(),
                _ => "The name or the app password was not accepted".into(),
            }));
        }
        new_session(&read(answer)?)
    }

    fn refresh(session: Session) -> Result<Session, Error> {
        let token = session.refresh_token.as_deref().unwrap_or_default();
        new_session(&read(send(Request {
            method: "POST".into(),
            url: format!("{API}/session/renew"),
            headers: vec![bearer(token)],
            body: None,
        })?)?)
    }

    /// The feed links to scaled-down pictures: try the uploaded file first.
    fn file_requests(_: Option<Session>, url: String) -> Result<Vec<FileRequest>, Error> {
        let file = |url, optional| FileRequest { url, referer: None, headers: vec![], optional };
        let mut files = Vec::new();
        if url.contains("/small/") {
            files.push(file(url.replacen("/small/", "/original/", 1), true));
        }
        files.push(file(url, false));
        Ok(files)
    }
}

export!(Example);

// ---------------------------------------------------------------- requests

fn bearer(token: &str) -> (String, String) {
    ("authorization".into(), format!("Bearer {token}"))
}

fn get(session: &Session, path: &str) -> Result<Value, Error> {
    let token = session.access_token.as_deref().unwrap_or_default();
    read(send(Request {
        method: "GET".into(),
        url: format!("{API}{path}"),
        headers: vec![bearer(token)],
        body: None,
    })?)
}

fn send(request: Request) -> Result<Response, Error> {
    host::http(&request).map_err(|e| {
        Error::Other(match e {
            host::HttpError::NotAllowed => "the address is not allowed".into(),
            host::HttpError::TooLarge => "the answer is too large".into(),
            host::HttpError::Failed(why) => why,
        })
    })
}

/// Every status is an answer: say which ones end the session and which ask to wait.
fn read(answer: Response) -> Result<Value, Error> {
    match answer.status {
        200..=299 => serde_json::from_slice(&answer.body).map_err(|e| Error::Other(e.to_string())),
        401 | 403 => Err(Error::Auth(format!("HTTP {}", answer.status))),
        429 => {
            let wait = answer.headers.iter().find(|(k, _)| k == "retry-after");
            Err(Error::RateLimited(wait.and_then(|(_, v)| v.parse().ok()).unwrap_or(60)))
        }
        other => Err(Error::Other(format!("HTTP {other}"))),
    }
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

// ---------------------------------------------------------------- answers

fn text(v: &Value, name: &str) -> Result<String, Error> {
    v[name].as_str().map(str::to_owned).ok_or_else(|| Error::Other(format!("no {name}")))
}

fn new_session(v: &Value) -> Result<Session, Error> {
    Ok(Session {
        username: Some(text(v, "name")?),
        access_token: Some(text(v, "token")?),
        refresh_token: Some(text(v, "renew")?),
        // the program calls `refresh` shortly before this
        expires_at: v["expires_at"].as_i64(),
        cookies: Vec::new(),
        data: vec![("account".into(), text(v, "account")?)],
    })
}

/// None for a post that is gone: there is nothing to show of it.
fn parse_post(p: &Value) -> Option<Post> {
    let id = p["id"].as_str()?;
    let pictures = p["pictures"].as_array().into_iter().flatten();
    Some(Post {
        id: id.to_owned(),
        author: p["author"].as_str()?.to_owned(),
        title: p["text"].as_str().unwrap_or_default().to_owned(),
        link: format!("https://example.com/posts/{id}"),
        created_at: p["created_at"].as_i64(),
        community: None,
        nsfw: p["adult"] == true,
        media: pictures
            .filter_map(|u| u.as_str())
            .map(|u| Media { url: u.to_owned(), kind: MediaKind::Image })
            .collect(),
    })
}
