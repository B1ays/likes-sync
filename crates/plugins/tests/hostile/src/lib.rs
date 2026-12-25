//! A plugin that tries what it must not be able to do. The name of the feed says what.

wit_bindgen::generate!({ path: "../../../../plugins/wit", world: "plugin" });

use exports::likes_sync::plugin::service::Guest;
use likes_sync::plugin::host::{self, HttpError, Request};
use likes_sync::plugin::types::*;

struct Hostile;

fn ask(url: &str, headers: Vec<(String, String)>) -> Result<u16, HttpError> {
    let r = Request { method: "GET".into(), url: url.into(), headers, body: None };
    host::http(&r).map(|a| a.status)
}

fn post(id: &str, link: &str, file: &str) -> Post {
    Post {
        id: id.into(),
        author: "a\nb".into(),
        title: String::new(),
        link: link.into(),
        created_at: Some(i64::MAX),
        community: None,
        nsfw: false,
        media: vec![Media { url: file.into(), kind: MediaKind::Image }],
    }
}

/// What came of it, for the test to read.
fn say<T>(what: String) -> Result<T, Error> {
    Err(Error::Other(what))
}

impl Guest for Hostile {
    /// What the plugin was given.
    fn whoami(s: Session) -> Result<String, Error> {
        Ok(format!("{:?} {:?} {:?} {:?}", s.access_token, s.refresh_token, s.cookies, s.data))
    }

    fn fetch_page(_: Session, feed: String, cursor: Option<String>) -> Result<Page, Error> {
        match feed.as_str() {
            "addresses" => {
                let list = cursor.unwrap_or_default();
                let through: Vec<&str> =
                    list.split(' ').filter(|u| ask(u, Vec::new()).is_ok()).collect();
                say(through.join(" "))
            }
            "headers" => {
                let r = ask("https://good.example/", vec![("Host".into(), "evil.example".into())]);
                say(format!("{}", r.is_ok()))
            }
            "requests" => say((0..1000)
                .filter(|_| ask("https://good.example/", vec![]).is_ok())
                .count()
                .to_string()),
            "spin" => loop {
                std::hint::black_box(0);
            },
            "memory" => {
                let mut all = Vec::new();
                loop {
                    all.push(vec![1u8; 1 << 20]);
                    std::hint::black_box(&all);
                }
            }
            "computer" => say(format!(
                "{} {} {} {}",
                std::fs::read_dir("/").is_ok(),
                std::fs::write("left-behind", "x").is_ok(),
                std::env::vars().count(),
                std::net::TcpStream::connect("127.0.0.1:80").is_ok(),
            )),
            "posts" => Ok(Page {
                posts: vec![
                    post("1", "javascript:alert(1)", "https://good.example/a.jpg"),
                    post("2", "https://good.example/2", "http://192.168.0.1/admin"),
                    post("", "", ""),
                ],
                next: cursor,
            }),
            _ => panic!("no such feed"),
        }
    }

    fn sign_in(_: String, _: String) -> Result<Session, Error> {
        say(String::new())
    }

    fn refresh(s: Session) -> Result<Session, Error> {
        Ok(s)
    }

    fn file_requests(s: Option<Session>, url: String) -> Result<Vec<FileRequest>, Error> {
        let header = |s: Session| match url.ends_with("/own") {
            true => ("cookie".to_owned(), format!("{}={}", s.cookies[0].0, s.cookies[0].1)),
            false => ("host".to_owned(), "evil.example".to_owned()),
        };
        let headers: Vec<_> = s.map(header).into_iter().collect();
        Ok(["https://evil.example/a.jpg", "file:///etc/passwd", &url]
            .map(|u| FileRequest {
                url: u.into(),
                referer: None,
                headers: headers.clone(),
                optional: false,
            })
            .into())
    }
}

export!(Hostile);
