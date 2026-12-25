//! Real plugins, built here and run on a network that is not there.
//! Needs the target: rustup target add wasm32-wasip2.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use likes_core::model::{AuthMode, Source};
use likes_core::secrets::Credential;
use likes_core::service::manifest::{Described, Manifest};
use likes_plugins::{Allowed, HttpError, Net, Response, Service};
use likes_providers::ProviderError;
use likes_providers::connector::Connector;
use serde_json::{Value, json};

/// Builds the plugin in `dir`; None without the target, which CI must have.
fn build(dir: &str, name: &str) -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let out = Command::new(env!("CARGO"))
        .args(["build", "--release", "--locked", "--target", "wasm32-wasip2", "--target-dir"])
        .arg(&target)
        .current_dir(&dir)
        .output()
        .unwrap();
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        let missing = text.contains("can't find crate for `core`")
            || text.contains("target may not be installed");
        assert!(missing && std::env::var_os("CI").is_none(), "{text}");
        eprintln!("skipped: rustup target add wasm32-wasip2");
        return None;
    }
    Some(target.join("wasm32-wasip2/release").join(format!("{name}.wasm")))
}

fn manifest(toml: &str) -> Arc<Manifest> {
    Arc::new(toml::from_str(toml).unwrap())
}

type Answer = fn(&Allowed) -> (u16, Value);

/// Answers itself and remembers what it was asked.
struct Fake {
    answer: Answer,
    asked: Mutex<Vec<String>>,
}

impl Fake {
    fn new(answer: Answer) -> Arc<Self> {
        Arc::new(Self { answer, asked: Default::default() })
    }
}

#[async_trait]
impl Net for Fake {
    async fn send(&self, r: Allowed) -> Result<Response, HttpError> {
        self.asked.lock().unwrap().push(format!("{} {}", r.method, r.url));
        let (status, body) = (self.answer)(&r);
        Ok(Response { status, headers: Vec::new(), body: body.to_string().into_bytes() })
    }
}

fn bluesky(r: &Allowed) -> (u16, Value) {
    let signed_in = r.headers.get("authorization").is_some_and(|v| v == "Bearer new");
    let post = |n: u32| {
        json!({ "post": {
            "uri": format!("at://did:plc:abc/app.bsky.feed.post/{n}"),
            "author": { "did": "did:plc:abc", "handle": "artist.bsky.social" },
            "record": { "text": "hello", "createdAt": "2026-12-18T18:27:26.546Z" },
            "labels": [{ "val": "porn" }],
            "embed": { "$type": "app.bsky.embed.images#view", "images": [
                { "fullsize": "https://cdn.bsky.app/img/feed_fullsize/plain/did:plc:abc/bafk1" }
            ] }
        } })
    };
    let session = json!({
        "accessJwt": "new", "refreshJwt": "r2", "did": "did:plc:abc", "handle": "me.bsky.social",
        "didDoc": { "service": [
            { "id": "#atproto_pds", "serviceEndpoint": "https://morel.us-east.host.bsky.network" }
        ] }
    });
    match r.url.path().rsplit('.').next().unwrap() {
        "createSession" => {
            let sent: Value = serde_json::from_slice(r.body.as_deref().unwrap()).unwrap();
            assert_eq!(sent["identifier"], "me.bsky.social");
            (200, session)
        }
        "refreshSession" => (200, session),
        "getSession" if signed_in => (200, json!({ "handle": "me.bsky.social" })),
        "getActorLikes" if signed_in => {
            let next = r.url.query_pairs().any(|(k, v)| k == "cursor" && v == "a b&c");
            if next {
                (200, json!({ "feed": [post(2)] }))
            } else {
                (200, json!({ "feed": [post(1)], "cursor": "a b&c" }))
            }
        }
        _ => (400, json!({ "error": "ExpiredToken", "message": "old" })),
    }
}

#[tokio::test]
async fn the_example_reads_likes() {
    let Some(wasm) = build("../../plugins/bluesky", "bluesky_plugin") else { return };
    let toml = include_str!("../../../plugins/bluesky/plugin.toml");
    let logo = include_str!("../../../plugins/bluesky/logo.svg").to_owned();
    let manifest = manifest(toml);
    let described = Described { manifest: (*manifest).clone(), logo };
    likes_core::service::add(vec![described.service().unwrap()]);

    let net = Fake::new(bluesky);
    let service = Service::new(manifest, &wasm, net.clone());
    let refused = service.sign_in_with_app_password("me", "main password").await;
    assert!(refused.is_err() && net.asked.lock().unwrap().is_empty(), "it never left the form");
    let cred = service
        .sign_in_with_app_password("@Me.bsky.social", " abcd-efgh-ijkl-mnop ")
        .await
        .unwrap();
    assert_eq!(cred.username.as_deref(), Some("me.bsky.social"));
    assert_eq!(cred.data["server"], "https://morel.us-east.host.bsky.network");
    let cred = service.refresh("", &cred).await.unwrap();

    let reader = service.build(AuthMode::OAuth, cred.clone()).unwrap().unwrap();
    assert_eq!(reader.whoami().await.unwrap(), "me.bsky.social");
    let likes = Source::parse("bluesky_plugin_likes").unwrap();
    let first = reader.fetch_page(likes, None).await.unwrap();
    let post = &first.posts[0];
    assert_eq!((post.platform.as_str(), post.id.as_str()), ("bluesky_plugin", "1-abc"));
    assert!(post.nsfw && post.created_at.is_some() && post.media.len() == 1);
    assert_eq!(first.next.as_deref(), Some("a b&c"));
    let second = reader.fetch_page(likes, first.next).await.unwrap();
    assert_eq!((second.posts[0].id.as_str(), second.next), ("2-abc", None));

    let files = service.file_requests(&post.media[0].url).await;
    assert_eq!(files.len(), 2);
    assert!(files[0].optional && files[0].url.contains("getBlob"));

    let dead = Credential { access_token: Some("old".into()), ..cred };
    let reader = service.build(AuthMode::OAuth, dead).unwrap().unwrap();
    assert!(matches!(reader.whoami().await, Err(ProviderError::Auth(_))));
    assert!(service.build(AuthMode::Cookie, Credential::default()).unwrap().is_none());
}

#[tokio::test]
async fn a_hostile_plugin_gets_nowhere() {
    let Some(wasm) = build("tests/hostile", "hostile_plugin") else { return };
    let net = Fake::new(|_| (200, json!({})));
    let service = Service::new(manifest(include_str!("hostile/plugin.toml")), &wasm, net.clone());
    let cookies = [("session", "s"), ("other", "o")].map(|(k, v)| (k.into(), v.into()));
    let cred = Credential {
        refresh_token: Some("refresh".into()),
        client_secret: Some("secret".into()),
        cookies: BTreeMap::from(cookies),
        ..Default::default()
    };
    let reader = service.build(AuthMode::Cookie, cred).unwrap().unwrap();
    assert_eq!(reader.whoami().await.unwrap(), "None None [(\"session\", \"s\")] []");

    let feed = |name: &str| Source::stored(&format!("hostile_{name}")).unwrap();
    let said = async |name: &str, cursor: Option<&str>| {
        let page = reader.fetch_page(feed(name), cursor.map(str::to_owned)).await;
        page.unwrap_err().to_string()
    };
    let good = "https://good.example/a https://x.cdn.example/";
    let bad = "http://good.example/ https://evil.example/ https://good.example.evil.example/ \
        https://good.example:8443/ https://user@good.example/ https://good.example@evil.example/ \
        https://127.0.0.1/ https://localhost/ https://[::1]/ https://2130706433/ \
        https://cdn.example/ https://good.example\\@evil.example/x file:///etc/passwd";
    let through = said("addresses", Some(&format!("{good} {bad}"))).await;
    let asked = std::mem::take(&mut *net.asked.lock().unwrap());
    assert!(through.starts_with(good), "{through}");
    // a browser reads a backslash as a slash, and so does the check: it is the good host
    assert!(
        asked.iter().all(|a| a.starts_with("GET https://good.example/")
            || a.starts_with("GET https://x.cdn.example/")),
        "{asked:?}"
    );
    assert_eq!(asked.len(), through.split(' ').count());
    assert!(asked.len() <= 3, "{asked:?}");

    assert_eq!(said("headers", None).await, "false");
    assert_eq!(said("requests", None).await, "100");
    let computer = said("computer", None).await;
    assert_eq!(computer, "false false 0 false");
    for name in ["spin", "memory"] {
        let error = said(name, None).await;
        assert!(error.contains("broke off"), "{name}: {error}");
    }
    // and the next call works as if nothing had happened
    let page = reader.fetch_page(feed("posts"), Some("here".into())).await.unwrap();
    assert_eq!(page.posts.len(), 2);
    assert_eq!((page.posts[0].permalink.as_str(), page.posts[0].author.as_str()), ("", "a b"));
    assert!(page.posts[0].created_at.is_none() && page.posts[1].media.is_empty());
    assert_eq!(page.next, None, "the same place again would never end");

    let files = service.file_requests("https://good.example/a.jpg").await;
    let files: Vec<&str> = files.iter().map(|f| f.url.as_str()).collect();
    assert_eq!(files, ["https://good.example/a.jpg"]);
}
