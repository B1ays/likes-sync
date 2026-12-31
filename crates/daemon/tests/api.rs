//! The web API end to end, in-process, on a temporary data directory.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use likes_core::model::Platform;
use likes_daemon::web::{self, IpNet, PublicUrl, ServerConfig};
use likes_daemon::{App, Mode};
use serde_json::{Value, json};
use tower::ServiceExt;

struct Client {
    router: axum::Router,
    host: &'static str,
    peer: SocketAddr,
}

impl Client {
    async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (StatusCode, Option<String>, Value) {
        let mut b = Request::builder().method(method).uri(path).header(header::HOST, self.host);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let body = match body {
            Some(v) => {
                b = b.header(header::CONTENT_TYPE, "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let mut req = b.body(body).unwrap();
        req.extensions_mut().insert(ConnectInfo::<SocketAddr>(self.peer));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let cookie = res.headers().get(header::SET_COOKIE).map(|v| v.to_str().unwrap().to_string());
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
        (status, cookie, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn api_flow() {
    let dir = std::env::temp_dir().join(format!("likes-api-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("config")).unwrap();
    // the messages must not depend on the language of this computer
    std::fs::write(dir.join("config/settings.toml"), "language = \"ru\"").unwrap();
    // SAFETY: set before anything reads them, in the only test of this binary
    unsafe {
        std::env::set_var(likes_core::paths::ENV_CONFIG_DIR, dir.join("config"));
        std::env::set_var(likes_core::paths::ENV_DATA_DIR, dir.join("data"));
        std::env::set_var(likes_core::paths::ENV_STORAGE_DIR, dir.join("pictures"));
        std::env::set_var(likes_core::secrets::ENV_KEY_FILE, dir.join("key"));
    }
    // a plugin and one with a mistake; their code is not opened here
    let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/example");
    for folder in ["good", "bad"] {
        let to = dir.join("data/plugins").join(folder);
        std::fs::create_dir_all(&to).unwrap();
        std::fs::copy(example.join("plugin.toml"), to.join("plugin.toml")).unwrap();
        std::fs::copy(example.join("logo.svg"), to.join("logo.svg")).unwrap();
        std::fs::write(to.join("plugin.wasm"), "").unwrap();
    }
    std::fs::write(dir.join("data/plugins/bad/plugin.toml"), "nonsense").unwrap();
    let cfg = ServerConfig {
        listen: ([127, 0, 0, 1], 18791).into(),
        public_url: Some(PublicUrl::parse("https://likes.example.com").unwrap()),
        trusted_proxies: vec![IpNet::parse("127.0.0.0/8").unwrap()],
    };
    let app: Arc<App> = App::new(Mode::Server(cfg), Box::new(|| {}), Box::new(|| {})).unwrap();
    let c = Client {
        router: web::router(&app, dir.join("web")),
        host: "likes.example.com",
        peer: ([127, 0, 0, 1], 50000).into(),
    };

    // nothing without signing in
    assert_eq!(c.send("GET", "/healthz", &[], None).await.0, StatusCode::OK);
    assert_eq!(c.send("GET", "/api/v1/status", &[], None).await.0, StatusCode::UNAUTHORIZED);
    let wrong_host = {
        let mut req = Request::builder()
            .uri("/healthz")
            .header(header::HOST, "evil.example")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(ConnectInfo::<SocketAddr>(([127, 0, 0, 1], 1).into()));
        c.router.clone().oneshot(req).await.unwrap().status()
    };
    assert_eq!(wrong_host, StatusCode::MISDIRECTED_REQUEST);

    web::set_password(&app, Some("correct horse".into())).unwrap();
    let (s, _, _) = c
        .send("POST", "/api/v1/auth/login", &[], Some(json!({ "password": "wrong password" })))
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, cookie, _) = c
        .send(
            "POST",
            "/api/v1/auth/login",
            &[("x-forwarded-proto", "https")],
            Some(json!({ "password": "correct horse" })),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let cookie = cookie.unwrap();
    assert!(
        cookie.contains("HttpOnly")
            && cookie.contains("SameSite=Strict")
            && cookie.contains("Secure")
    );
    let session = cookie.split(';').next().unwrap().to_string();
    let me = [("cookie", session.as_str())];

    // a chosen language is the same for everyone; without one each browser gets its own
    let english = ("accept-language", "en-US,en;q=0.9");
    let wrong = || Some(json!({ "password": "wrong password" }));
    let (_, _, e) = c.send("POST", "/api/v1/auth/login", &[english], wrong()).await;
    assert_eq!(e["error"], "Неверный пароль");
    assert_eq!(
        c.send("PATCH", "/api/v1/settings", &me, Some(json!({ "language": "system" }))).await.0,
        StatusCode::NO_CONTENT
    );
    for (accept, text) in [("en-US,en;q=0.9", "Wrong password"), ("ru", "Неверный пароль")]
    {
        let from = [("accept-language", accept), ("x-forwarded-for", "198.51.100.7")];
        assert_eq!(c.send("POST", "/api/v1/auth/login", &from, wrong()).await.2["error"], text);
    }
    std::fs::create_dir_all(dir.join("web/login")).unwrap();
    std::fs::write(dir.join("web/login/index.html"), "\"{{lang}} {{login.submit}}\"").unwrap();
    assert_eq!(c.send("GET", "/login/", &[english], None).await.2, "en Sign in");
    assert_eq!(
        c.send("GET", "/login/", &[("accept-language", "ru-RU,ru")], None).await.2,
        "ru Войти"
    );
    assert_eq!(
        c.send("PATCH", "/api/v1/settings", &me, Some(json!({ "language": "ru" }))).await.0,
        StatusCode::NO_CONTENT
    );

    // Only successful versioned assets are immutable. Login redirects and
    // the entry point must be revalidated after deployment.
    let pkg = dir.join("web/pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    let name = "likes_web_bg.0123456789abcdef.wasm";
    let asset = format!("/pkg/{name}");
    for (suffix, bytes) in [("", "original"), (".gz", "gzip"), (".br", "br")] {
        std::fs::write(pkg.join(format!("{name}{suffix}")), bytes).unwrap();
    }
    std::fs::write(dir.join("web/main.js"), "init()").unwrap();
    for (path, signed_in, encoding, expected) in [
        (asset.as_str(), true, "gzip", "gzip"),
        (asset.as_str(), true, "br", "br"),
        (asset.as_str(), true, "identity", "original"),
        (asset.as_str(), false, "gzip", ""),
        ("/main.js", true, "identity", "init()"),
    ] {
        let mut req = Request::builder()
            .uri(path)
            .header(header::HOST, c.host)
            .header(header::ACCEPT_ENCODING, encoding);
        if signed_in {
            req = req.header(header::COOKIE, &session);
        }
        let mut req = req.body(Body::empty()).unwrap();
        req.extensions_mut().insert(ConnectInfo(c.peer));
        let res = c.router.clone().oneshot(req).await.unwrap();
        let headers = res.headers();
        if signed_in && path == asset {
            assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=31536000, immutable");
            assert_eq!(headers[header::CONTENT_TYPE], "application/wasm");
            assert!(
                headers
                    .get_all(header::VARY)
                    .iter()
                    .any(|v| v.as_bytes().eq_ignore_ascii_case(b"accept-encoding"))
            );
            assert_eq!(
                headers
                    .get(header::CONTENT_ENCODING)
                    .map(|h| h.to_str().unwrap())
                    .unwrap_or("identity"),
                encoding
            );
        } else {
            assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
        }
        if signed_in {
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(axum::body::to_bytes(res.into_body(), 100).await.unwrap(), expected);
        } else {
            assert!(res.status().is_redirection());
        }
    }

    let (s, _, status) = c.send("GET", "/api/v1/status", &me, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(status["web"]["running"].is_boolean());
    let (_, _, info) = c.send("GET", "/api/v1/info", &me, None).await;
    assert_eq!(info["mode"], "server");
    let (s, _, accounts) = c.send("GET", "/api/v1/sources", &me, None).await;
    assert_eq!(s, StatusCode::OK);
    let accounts = accounts.as_array().unwrap();
    assert_eq!(accounts.len(), likes_core::model::Platform::all().count());
    let tumblr = accounts.iter().find(|a| a["platform"] == "tumblr").unwrap();
    // a plugin is a service like the others
    assert_eq!(c.send("GET", "/api/v1/plugins", &[], None).await.0, StatusCode::UNAUTHORIZED);
    let (_, _, plugins) = c.send("GET", "/api/v1/plugins", &me, None).await;
    let list: likes_core::protocol::PluginList = serde_json::from_value(plugins).unwrap();
    let states: Vec<_> = list.plugins.iter().map(|p| (p.name.as_str(), &p.state)).collect();
    use likes_core::protocol::PluginState;
    assert!(
        matches!(states[..], [("bad", PluginState::Broken(_)), ("good", PluginState::On)]),
        "{states:?}"
    );
    assert!(accounts.iter().any(|a| a["platform"] == "example" && a["mode"] == "o_auth"));
    let (_, _, settings) = c.send("GET", "/api/v1/settings", &me, None).await;
    assert_eq!(settings["sources"]["example_likes"], true);
    assert_eq!(tumblr["mode"], "o_auth");
    assert_eq!(tumblr["connected"], false);
    assert_eq!(
        c.send("POST", "/api/v1/sources/tumblr/login", &me, None).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(c.send("GET", "/api/v1/nope", &me, None).await.0, StatusCode::NOT_FOUND);

    let start = "/api/v1/sources/tumblr/oauth/start";
    let finish = "/api/v1/sources/tumblr/oauth/finish";
    let keys = Some(json!({"client_id":"test-app"}));
    assert_eq!(c.send("POST", start, &[], keys.clone()).await.0, StatusCode::UNAUTHORIZED);
    let (status, _, link) = c.send("POST", start, &me, keys.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let url = reqwest::Url::parse(link["url"].as_str().unwrap()).unwrap();
    assert_eq!(url.host_str(), Some("www.tumblr.com"));
    let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1.into_owned();
    assert!(state.starts_with("server-"));
    let callback = format!("http://localhost:65010/callback?code=test-code&state={state}");
    let payload = Some(json!({"callback_url":callback,"client_secret":"example-secret"}));
    let (_, second, _) =
        c.send("POST", "/api/v1/auth/login", &[], Some(json!({"password":"correct horse"}))).await;
    let second = second.unwrap();
    let other = [("cookie", second.split(';').next().unwrap())];
    assert_eq!(c.send("POST", finish, &other, payload.clone()).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(c.send("POST", start, &me, keys.clone()).await.0, StatusCode::OK);
    // a wrong state fails before any request to Tumblr
    let wrong = Some(
        json!({"callback_url": callback.replace(&state, "server-other"), "client_secret": "example-secret"}),
    );
    let (s, _, err) = c.send("POST", finish, &me, wrong).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(!err.to_string().contains("example-secret") && !err.to_string().contains("test-code"));

    // settings: a patch merges; web access and autostart stay as they are
    let (s, _, _) = c
        .send(
            "PATCH",
            "/api/v1/settings",
            &me,
            Some(json!({ "sync_interval_minutes": 0, "autostart": true })),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, _, settings) = c.send("GET", "/api/v1/settings", &me, None).await;
    assert_eq!(
        (settings["sync_interval_minutes"].as_u64(), settings["autostart"].as_bool()),
        (Some(0), Some(false))
    );

    assert_eq!(settings["sources"]["tumblr_likes"], true);
    assert!(settings["tumblr"].get("client_secret").is_none());

    // CSRF: another site's page cannot change anything with the cookie
    let evil = [("cookie", session.as_str()), ("origin", "https://evil.example")];
    assert_eq!(c.send("POST", "/api/v1/sync", &evil, None).await.0, StatusCode::FORBIDDEN);
    let same = [("cookie", session.as_str()), ("origin", "https://likes.example.com")];
    assert_eq!(
        c.send("POST", "/api/v1/media/retry-failed", &same, None).await.0,
        StatusCode::NO_CONTENT
    );

    // cookie sign-in: checked before anything is stored
    let (s, _, e) = c
        .send("PUT", "/api/v1/sources/x/cookies", &me, Some(json!({ "cookie_header": "ct0=abc" })))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(e["error"].as_str().unwrap().contains("auth_token"), "{e}");
    // no login window on a server
    let (s, _, e) = c.send("POST", "/api/v1/sources/reddit/login", &me, None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(e["error"].as_str().unwrap().contains("cookie"), "{e}");

    // Bluesky: a wrong kind of password is refused before any request, and never echoed
    let path = "/api/v1/sources/bluesky/app-password";
    let main = Some(json!({ "identifier": "name.bsky.social", "password": "my-main-password" }));
    assert_eq!(c.send("PUT", path, &[], main.clone()).await.0, StatusCode::UNAUTHORIZED);
    let (s, _, e) = c.send("PUT", path, &me, main.clone()).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(
        e["error"].as_str().unwrap().contains("пароль приложения")
            && !e.to_string().contains("my-main"),
        "{e}"
    );
    assert_eq!(
        c.send("PUT", "/api/v1/sources/x/app-password", &me, main).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.send("POST", "/api/v1/sources/bluesky/login", &me, None).await.0,
        StatusCode::BAD_REQUEST
    );
    let (_, _, accounts) = c.send("GET", "/api/v1/sources", &me, None).await;
    let bluesky = accounts.as_array().unwrap().iter().find(|a| a["platform"] == "bluesky").unwrap();
    assert_eq!(
        (bluesky["mode"].as_str(), bluesky["connected"].as_bool()),
        (Some("o_auth"), Some(false))
    );

    // X: without twid the account is unknown; refused before any request, values not echoed
    let no_twid = Some(json!({ "cookies": { "auth_token": "xsecret1", "ct0": "xsecret2" } }));
    let (s, _, e) = c.send("PUT", "/api/v1/sources/x/cookies", &me, no_twid).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(
        e["error"].as_str().unwrap().contains("twid") && !e.to_string().contains("xsecret"),
        "{e}"
    );

    // Pixiv: a visitor's cookie is refused before any request, and never echoed
    let guest = Some(json!({ "cookies": { "PHPSESSID": "guestvalue123" } }));
    let (s, _, e) = c.send("PUT", "/api/v1/sources/pixiv/cookies", &me, guest).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(
        e["error"].as_str().unwrap().contains("PHPSESSID") && !e.to_string().contains("guestvalue"),
        "{e}"
    );

    // tokens: shown once, hashed, read-only ones cannot change anything
    let (s, _, made) = c
        .send("POST", "/api/v1/tokens", &me, Some(json!({ "name": "backup", "read_only": true })))
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let token = made["token"].as_str().unwrap().to_string();
    let secrets = std::fs::read(dir.join("data").join("secrets.bin")).unwrap();
    assert!(!String::from_utf8_lossy(&secrets).contains(&token[4..]));
    let bearer = format!("Bearer {token}");
    let ro = [("authorization", bearer.as_str())];
    assert_eq!(c.send("GET", "/api/v1/stats", &ro, None).await.0, StatusCode::OK);
    assert_eq!(
        c.send("POST", "/api/v1/search", &ro, Some(json!({ "tags": [], "limit": 5 }))).await.0,
        StatusCode::OK
    );
    assert_eq!(c.send("POST", "/api/v1/sync", &ro, None).await.0, StatusCode::FORBIDDEN);
    for path in ["/api/v1/sync/cancel", "/api/v1/library/reclassify/cancel"] {
        assert_eq!(c.send("POST", path, &ro, None).await.0, StatusCode::FORBIDDEN);
        // nothing to stop is not an error
        assert_eq!(c.send("POST", path, &me, None).await.0, StatusCode::NO_CONTENT);
    }
    assert_eq!(c.send("GET", "/api/v1/tokens", &ro, None).await.0, StatusCode::FORBIDDEN);
    let (_, _, list) = c.send("GET", "/api/v1/tokens", &me, None).await;
    assert!(list[0]["last_used"].is_string());
    assert!(list[0].get("hash").is_none());
    let (s, _, full) = c.send("POST", "/api/v1/tokens", &me, Some(json!({ "name": "cron" }))).await;
    assert_eq!(s, StatusCode::CREATED);
    let full_bearer = format!("Bearer {}", full["token"].as_str().unwrap());
    assert_eq!(
        c.send("POST", start, &[("authorization", full_bearer.as_str())], keys).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.send("POST", finish, &[("authorization", full_bearer.as_str())], payload).await.0,
        StatusCode::FORBIDDEN
    );
    // a token is not a browser: no Origin check, and it can change things
    assert_eq!(
        c.send(
            "POST",
            "/api/v1/media/retry-failed",
            &[("authorization", full_bearer.as_str())],
            None
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );

    // plugins: only with a sign-in, not with a token of any kind
    let list = async || c.send("GET", "/api/v1/plugins", &me, None).await.2;
    let full = [("authorization", full_bearer.as_str())];
    for who in [&ro, &full] {
        for (method, path, body) in [
            ("POST", "/api/v1/plugins", None),
            ("POST", "/api/v1/plugins/check", None),
            ("PATCH", "/api/v1/plugins/good", Some(json!({ "enabled": false }))),
            ("DELETE", "/api/v1/plugins/good", None),
            ("POST", "/api/v1/plugins/removed/gone_service/hide", None),
        ] {
            assert_eq!(c.send(method, path, who, body).await.0, StatusCode::FORBIDDEN, "{path}");
        }
    }
    // nor the folder the library's files are in
    let folder = "/api/v1/library/folders/move";
    let to = Some(json!({ "old": "gone", "new": dir.join("pictures") }));
    for who in [&ro, &full] {
        assert_eq!(c.send("POST", folder, who, to.clone()).await.0, StatusCode::FORBIDDEN);
    }
    let (s, _, e) = c.send("POST", folder, &me, to).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(e["error"], "В библиотеке нет папки gone");
    // nor the folder of a service, not even through the settings
    std::fs::create_dir_all(dir.join("pixiv")).unwrap();
    let own = json!({ "platform": "pixiv", "path": dir.join("pixiv") });
    for path in ["library/folders/plan", "library/folders/set", "library/files/move"] {
        let path = format!("/api/v1/{path}");
        for who in [&ro, &full] {
            let (s, ..) = c.send("POST", &path, who, Some(own.clone())).await;
            assert_eq!(s, StatusCode::FORBIDDEN, "{path}");
        }
    }
    let root = app.settings().storage_root;
    let patch = json!({
        "storage_root": dir.join("pixiv"),
        "pixiv": { "folder": dir.join("pixiv") },
    });
    let (s, ..) = c.send("PATCH", "/api/v1/settings", &full, Some(patch)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let folder = || app.settings().platform(Platform::PIXIV).folder.clone();
    assert_eq!((folder(), app.settings().storage_root), (None, root));
    let (s, _, plan) = c.send("POST", "/api/v1/library/folders/plan", &me, Some(own.clone())).await;
    assert_eq!((s, &plan["files"]), (StatusCode::OK, &json!(0)));
    let (s, ..) = c.send("POST", "/api/v1/library/folders/set", &me, Some(own)).await;
    assert_eq!((s, folder()), (StatusCode::NO_CONTENT, Some(dir.join("pixiv"))));
    let (s, ..) = c.send("POST", "/api/v1/library/files/move/cancel", &me, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // the user's own folders: a token may only see which there are
    let mine = dir.join("mine");
    std::fs::create_dir_all(&mine).unwrap();
    let mine = Some(json!({ "path": mine, "skipped": ["Drafts"] }));
    let own = "/api/v1/local/folders";
    for who in [&ro, &full] {
        for (method, path) in [
            ("POST", own.to_string()),
            ("POST", format!("{own}/plan")),
            ("PUT", format!("{own}/1/skipped")),
            ("PUT", format!("{own}/1/path")),
            ("DELETE", format!("{own}/1")),
        ] {
            let (s, ..) = c.send(method, &path, who, mine.clone()).await;
            assert_eq!(s, StatusCode::FORBIDDEN, "{method} {path}");
        }
        assert_eq!(c.send("GET", own, who, None).await.2, json!([]));
    }
    let (s, _, plan) = c.send("POST", &format!("{own}/plan"), &me, mine.clone()).await;
    assert_eq!((s, &plan["parts"]), (StatusCode::OK, &json!([])));
    assert_eq!(c.send("POST", own, &me, mine).await.0, StatusCode::NO_CONTENT);
    let (_, _, added) = c.send("GET", own, &me, None).await;
    assert_eq!(added[0]["skipped"], json!(["Drafts"]));
    let one = format!("{own}/{}", added[0]["id"]);
    assert_eq!(c.send("DELETE", &one, &me, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(c.send("DELETE", &one, &me, None).await.0, StatusCode::BAD_REQUEST);

    // a file that is not a plugin is an answer when looked at, an error when installed
    let (s, _, e) = c.send("POST", "/api/v1/plugins/check", &me, Some(json!("text"))).await;
    assert_eq!(s, StatusCode::OK);
    assert!(e["bad"].as_str().unwrap().starts_with("not a .zip file"), "{e}");
    let (s, _, _) = c.send("POST", "/api/v1/plugins", &me, Some(json!("text"))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let large = Some(json!("x".repeat(33 << 20)));
    let (s, _, e) = c.send("POST", "/api/v1/plugins/check", &me, large).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(e["error"].as_str().unwrap().contains("32"), "{e}");

    // off: the service is not among the others, but its settings wait for it
    let is_there = async || {
        let accounts = c.send("GET", "/api/v1/sources", &me, None).await.2;
        accounts.as_array().unwrap().iter().any(|a| a["platform"] == "example")
    };
    let settings = async || c.send("GET", "/api/v1/settings", &me, None).await.2;
    let feed = Some(json!({ "sources": { "example_likes": false } }));
    assert_eq!(c.send("PATCH", "/api/v1/settings", &me, feed).await.0, StatusCode::NO_CONTENT);
    let good = "/api/v1/plugins/good";
    for enabled in [false, true] {
        let switch = Some(json!({ "enabled": enabled }));
        assert_eq!(c.send("PATCH", good, &me, switch).await.0, StatusCode::NO_CONTENT);
        assert_eq!(is_there().await, enabled);
        assert_eq!(list().await["plugins"][1]["state"]["is"], if enabled { "on" } else { "off" });
        assert_eq!(settings().await["sources"]["example_likes"], false);
    }
    let bad = "/api/v1/plugins/bad";
    let on = Some(json!({ "enabled": true }));
    assert_eq!(c.send("PATCH", bad, &me, on).await.0, StatusCode::BAD_REQUEST);

    // removed: with its settings, and it is remembered by its title
    assert_eq!(c.send("DELETE", good, &me, None).await.0, StatusCode::NO_CONTENT);
    assert!(!is_there().await && !dir.join("data/plugins/good").exists());
    let after = settings().await;
    assert!(after["sources"].get("example_likes").is_none(), "{after}");
    assert!(after.get("example").is_none(), "{after}");
    let removed = list().await["removed"][0].clone();
    assert_eq!((&removed["id"], &removed["hidden"]), (&json!("example"), &json!(false)));
    let hide = "/api/v1/plugins/removed/example/hide";
    assert_eq!(c.send("POST", hide, &me, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(list().await["removed"][0]["hidden"], true);
    let own = "/api/v1/plugins/removed/reddit/hide";
    assert_eq!(c.send("POST", own, &me, None).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(c.send("DELETE", good, &me, None).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(c.send("DELETE", bad, &me, None).await.0, StatusCode::NO_CONTENT);

    let id = made["info"]["id"].as_str().unwrap();
    assert_eq!(
        c.send("DELETE", &format!("/api/v1/tokens/{id}"), &me, None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.send("GET", "/api/v1/stats", &ro, None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        c.send("GET", "/api/v1/stats", &[("authorization", "Bearer lsk_forged")], None).await.0,
        StatusCode::UNAUTHORIZED
    );

    // a new password ends every session
    let (s, _, _) = c
        .send(
            "POST",
            "/api/v1/auth/password",
            &me,
            Some(json!({ "current": "nope nope", "new": "another password" })),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = c
        .send(
            "POST",
            "/api/v1/auth/password",
            &me,
            Some(json!({ "current": "correct horse", "new": "another password" })),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(c.send("GET", "/api/v1/status", &me, None).await.0, StatusCode::UNAUTHORIZED);
    // tokens outlive a new password
    assert_eq!(
        c.send("GET", "/api/v1/status", &[("authorization", full_bearer.as_str())], None).await.0,
        StatusCode::OK
    );

    // too many wrong passwords from one client (behind the proxy: its forwarded address)
    for _ in 0..5 {
        c.send(
            "POST",
            "/api/v1/auth/login",
            &[("x-forwarded-for", "198.51.100.1")],
            Some(json!({ "password": "bad password" })),
        )
        .await;
    }
    let (s, _, _) = c
        .send(
            "POST",
            "/api/v1/auth/login",
            &[("x-forwarded-for", "198.51.100.1")],
            Some(json!({ "password": "another password" })),
        )
        .await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    // another client behind the same proxy is not locked out
    let (s, _, _) = c
        .send(
            "POST",
            "/api/v1/auth/login",
            &[("x-forwarded-for", "198.51.100.2")],
            Some(json!({ "password": "another password" })),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // a desktop: other devices on the home network get everything, after the password
    let desktop: Arc<App> = App::new(Mode::Desktop, Box::new(|| {}), Box::new(|| {})).unwrap();
    let router = web::router(&desktop, dir.join("web"));
    let phone = Client {
        router: router.clone(),
        host: "127.0.0.1:8790",
        peer: ([192, 168, 1, 5], 40000).into(),
    };
    let (s, cookie, _) = phone
        .send("POST", "/api/v1/auth/login", &[], Some(json!({ "password": "another password" })))
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let session = cookie.unwrap().split(';').next().unwrap().to_string();
    let me = [("cookie", session.as_str())];
    assert_eq!(
        phone.send("POST", "/api/v1/search", &me, Some(json!({ "tags": [], "limit": 5 }))).await.0,
        StatusCode::OK
    );
    assert_eq!(phone.send("GET", "/api/v1/tags", &me, None).await.0, StatusCode::OK);
    assert_eq!(phone.send("GET", "/api/v1/settings", &me, None).await.0, StatusCode::OK);
    assert_eq!(phone.send("GET", "/api/v1/stats", &me, None).await.0, StatusCode::OK);
    assert_eq!(
        phone.send("POST", "/api/v1/tokens", &me, Some(json!({ "name": "x" }))).await.0,
        StatusCode::CREATED
    );
    assert_eq!(phone.send("GET", "/api/v1/settings", &[], None).await.0, StatusCode::UNAUTHORIZED);
    let here = Client { router, host: "127.0.0.1:8790", peer: ([127, 0, 0, 1], 40001).into() };
    assert_eq!(here.send("GET", "/api/v1/settings", &me, None).await.0, StatusCode::OK);

    // A desktop waits for approval. A regular file in place of the model
    // directory forces a deterministic failure without contacting the network.
    let models = likes_core::paths::models_dir().unwrap();
    std::fs::write(&models, b"blocked").unwrap();
    likes_daemon::sync::ensure_classifier_ready(&desktop, &desktop.settings()).await;
    let status = phone.send("GET", "/api/v1/status", &me, None).await.2;
    // this one comes with the program
    assert_eq!(status["components"]["installed"], json!(["folders"]));
    assert!(status["components"]["download"].is_null());
    assert!(status["components"]["error"].is_null());
    let download = "/api/v1/components/download";
    assert_eq!(
        phone.send("POST", download, &me, Some(json!({"component":"unknown"}))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        phone.send("POST", download, &me, Some(json!({"component":"siglip"}))).await.0,
        StatusCode::NO_CONTENT
    );
    let initial = desktop.status().components.unwrap().download.unwrap();
    assert_eq!(initial.component, likes_core::model::Component::Siglip);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while desktop.status().components.unwrap().download.is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(desktop.status().components.unwrap().error.is_some());

    // The AI features decide what is needed: nothing during the first-run steps,
    // then what was chosen, which starts to download at once.
    let set = |v: Value| phone.send("PATCH", "/api/v1/settings", &me, Some(v));
    let required = async || {
        phone.send("GET", "/api/v1/status", &me, None).await.2["components"]["required"].clone()
    };
    assert_eq!(set(json!({ "onboarding": true })).await.0, StatusCode::NO_CONTENT);
    assert_eq!(required().await, json!([]));
    assert_eq!(
        set(json!({ "onboarding": false, "classifier": { "ai": "basic" } })).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(required().await, json!(["siglip", "folders", "runtime"]));
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while desktop.status().components.unwrap().error.is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(set(json!({ "classifier": { "ai": "none" } })).await.0, StatusCode::NO_CONTENT);
    assert_eq!(required().await, json!([]));
    assert!(!desktop.status().classifier_ready);
    assert_eq!(
        set(json!({ "classifier": { "ai": "everything" } })).await.0,
        StatusCode::BAD_REQUEST
    );

    // A manual offline installation is detected by the next status request.
    std::fs::remove_file(&models).unwrap();
    std::fs::create_dir(&models).unwrap();
    let paths = likes_classifier::AssetPaths::in_dir(&models);
    std::fs::write(paths.siglip, b"fixture").unwrap();
    let status = phone.send("GET", "/api/v1/status", &me, None).await.2;
    assert_eq!(status["components"]["installed"], json!(["siglip", "folders"]));
    assert!(status["components"]["error"].is_null());
    assert_eq!(
        phone.send("POST", download, &me, Some(json!({"component":"siglip"}))).await.0,
        StatusCode::NO_CONTENT
    );
    assert!(desktop.status().components.unwrap().download.is_none());

    drop((c, phone, here));
    drop(desktop);
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}
