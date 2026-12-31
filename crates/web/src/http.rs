//! The daemon's web API, and the browser pieces the client needs.

use likes_core::t;
use std::collections::BTreeMap;

use likes_core::model::Platform;
use likes_core::protocol::{Request, Response};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

pub fn browser() -> web_sys::Window {
    web_sys::window().expect("window")
}

pub fn origin() -> String {
    browser().location().origin().unwrap_or_default()
}

pub fn prefers_dark() -> bool {
    browser()
        .match_media("(prefers-color-scheme: dark)")
        .ok()
        .flatten()
        .is_some_and(|m| m.matches())
}

/// A phone or tablet: the main pointer is a finger.
pub fn coarse_pointer() -> bool {
    browser().match_media("(pointer: coarse)").ok().flatten().is_some_and(|m| m.matches())
}

/// A value this browser keeps for the page; None also when storage is blocked.
pub fn stored(key: &str) -> Option<String> {
    browser().local_storage().ok()??.get_item(key).ok()?
}

pub fn store(key: &str, value: Option<&str>) {
    if let Ok(Some(storage)) = browser().local_storage() {
        let _ = match value {
            Some(v) => storage.set_item(key, v),
            None => storage.remove_item(key),
        };
    }
}

pub fn open_tab(url: &str) {
    let _ = browser().open_with_url_and_target_and_features(url, "_blank", "noopener,noreferrer");
}

/// The session ended (signed out elsewhere, password changed): back to the sign-in page.
pub fn to_login() {
    let _ = browser().location().replace("/login/");
}

/// Waits in the browser's event loop.
pub async fn sleep(ms: i32) {
    let p = js_sys::Promise::new(&mut |resolve, _| {
        let _ = browser().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
    });
    let _ = JsFuture::from(p).await;
}

/// Ends the session on the server, then goes to the sign-in page either way.
pub async fn sign_out() {
    let _ = fetch("POST", "/api/v1/auth/logout", None).await;
    to_login();
}

#[derive(Deserialize)]
pub struct Info {
    pub version: String,
    pub mode: String,
    #[serde(default)]
    pub os: String,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

/// What a request carries.
enum Body {
    None,
    Json(String),
    Bytes(Vec<u8>),
}

/// One request: the status and the body text; Err only when nothing came back.
pub async fn fetch(
    method: &str,
    path: &str,
    body: Option<String>,
) -> Result<(u16, String), String> {
    exchange(method, path, body.map_or(Body::None, Body::Json)).await
}

async fn exchange(method: &str, path: &str, body: Body) -> Result<(u16, String), String> {
    let inner = async {
        let init = web_sys::RequestInit::new();
        init.set_method(method);
        init.set_credentials(web_sys::RequestCredentials::SameOrigin);
        let kind = match &body {
            Body::None => None,
            Body::Json(text) => {
                init.set_body(&JsValue::from_str(text));
                Some("application/json")
            }
            Body::Bytes(bytes) => {
                init.set_body(&js_sys::Uint8Array::from(bytes.as_slice()));
                Some("application/zip")
            }
        };
        if let Some(kind) = kind {
            let headers = web_sys::Headers::new()?;
            headers.set("content-type", kind)?;
            init.set_headers(&headers);
        }
        let req = web_sys::Request::new_with_str_and_init(path, &init)?;
        let res: web_sys::Response =
            JsFuture::from(browser().fetch_with_request(&req)).await?.dyn_into()?;
        let text = JsFuture::from(res.text()?).await?.as_string().unwrap_or_default();
        Ok::<_, JsValue>((res.status(), text))
    };
    inner.await.map_err(|_| t!(error.no_link_to_program).to_string())
}

/// A request whose answer must be a success; a lost session goes to sign-in.
pub async fn send(method: &str, path: &str, body: Option<String>) -> Result<String, String> {
    succeeded(fetch(method, path, body).await?)
}

async fn send_file(path: &str, bytes: Vec<u8>) -> Result<String, String> {
    succeeded(exchange("POST", path, Body::Bytes(bytes)).await?)
}

fn succeeded((status, text): (u16, String)) -> Result<String, String> {
    if status == 401 {
        to_login();
        return Err(t!(error.sign_in_needed_again).into());
    }
    if !(200..300).contains(&status) {
        return Err(serde_json::from_str::<ErrorBody>(&text)
            .map(|e| e.error)
            .unwrap_or_else(|_| t!(error.program_error, status = status)));
    }
    Ok(text)
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|e| t!(error.bad_answer, e = e))
}

pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    parse(&send("GET", path, None).await?)
}

async fn post_ok(path: &str, body: Option<serde_json::Value>) -> Result<Response, String> {
    send("POST", path, body.map(|b| b.to_string())).await.map(|_| Response::Ok)
}

fn account(p: Platform, rest: &str) -> String {
    format!("/api/v1/sources/{}{rest}", p.as_str())
}

/// `name`: a folder, which may have any characters in it.
fn plugin(name: &str) -> String {
    format!("/api/v1/plugins/{}", String::from(js_sys::encode_uri_component(name)))
}

#[derive(Deserialize)]
struct Created {
    token: String,
    info: likes_core::model::ApiTokenInfo,
}

/// The window's requests, sent to the matching web API routes.
pub async fn call(req: Request) -> Result<Response, String> {
    Ok(match req {
        Request::Ping => {
            #[derive(Deserialize)]
            struct V {
                version: String,
            }
            Response::Pong { version: get::<V>("/api/v1/info").await?.version }
        }
        Request::Status => Response::Status(get("/api/v1/status").await?),
        Request::SyncNow => post_ok("/api/v1/sync", None).await?,
        Request::SyncPlatform { platform } => {
            post_ok("/api/v1/sync", Some(json!({ "platform": platform }))).await?
        }
        Request::CancelSync => post_ok("/api/v1/sync/cancel", None).await?,
        Request::Sources => Response::Sources(get("/api/v1/sources").await?),
        Request::StartLogin { platform, link, expected_mode } => {
            post_ok(
                &account(platform, "/login"),
                Some(json!({ "link":link, "expected_mode":expected_mode })),
            )
            .await?
        }
        Request::Logout { platform } => {
            send("DELETE", &account(platform, ""), None).await?;
            Response::Ok
        }
        Request::SignInWithCookies { platform, cookies } => {
            let cookies: BTreeMap<String, String> = cookies;
            send(
                "PUT",
                &account(platform, "/cookies"),
                Some(json!({ "cookies": cookies }).to_string()),
            )
            .await?;
            Response::Ok
        }
        Request::SignInWithAppPassword { platform, identifier, password } => {
            let body = json!({ "identifier": identifier, "password": password });
            send("PUT", &account(platform, "/app-password"), Some(body.to_string())).await?;
            Response::Ok
        }
        Request::Stats => Response::Stats(get("/api/v1/stats").await?),
        Request::RecentMedia { limit } => {
            Response::Media(get(&format!("/api/v1/media/recent?limit={limit}")).await?)
        }
        Request::RecentRuns { limit } => {
            Response::Runs(get(&format!("/api/v1/runs?limit={limit}")).await?)
        }
        Request::GetSettings => Response::Settings(get("/api/v1/settings").await?),
        Request::SetSettings { settings } => {
            let body = serde_json::to_string(&settings).map_err(|e| e.to_string())?;
            send("PUT", "/api/v1/settings", Some(body)).await?;
            Response::Ok
        }
        Request::RetryFailed => post_ok("/api/v1/media/retry-failed", None).await?,
        Request::MoveFolder { old, new } => {
            let body = json!({ "old": old, "new": new });
            post_ok("/api/v1/library/folders/move", Some(body)).await?
        }
        Request::PlanFolder { platform, path } => {
            let body = json!({ "platform": platform, "path": path }).to_string();
            let plan = send("POST", "/api/v1/library/folders/plan", Some(body)).await?;
            Response::FolderPlan(parse(&plan)?)
        }
        Request::SetFolder { platform, path, move_files } => {
            let body = json!({ "platform": platform, "path": path, "move_files": move_files });
            post_ok("/api/v1/library/folders/set", Some(body)).await?
        }
        Request::MoveFiles { platform } => {
            post_ok("/api/v1/library/files/move", Some(json!({ "platform": platform }))).await?
        }
        Request::LocalFolders => Response::LocalFolders(get("/api/v1/local/folders").await?),
        Request::PlanLocalFolder { path } => {
            let body = json!({ "path": path }).to_string();
            let plan = send("POST", "/api/v1/local/folders/plan", Some(body)).await?;
            Response::LocalPlan(parse(&plan)?)
        }
        Request::AddLocalFolder { path, skipped } => {
            let body = json!({ "path": path, "skipped": skipped });
            post_ok("/api/v1/local/folders", Some(body)).await?
        }
        Request::SetLocalSkipped { id, skipped } => {
            let body = json!({ "skipped": skipped }).to_string();
            send("PUT", &format!("/api/v1/local/folders/{id}/skipped"), Some(body)).await?;
            Response::Ok
        }
        Request::MoveLocalFolder { id, path } => {
            let body = json!({ "path": path }).to_string();
            send("PUT", &format!("/api/v1/local/folders/{id}/path"), Some(body)).await?;
            Response::Ok
        }
        Request::RemoveLocalFolder { id } => {
            send("DELETE", &format!("/api/v1/local/folders/{id}"), None).await?;
            Response::Ok
        }
        Request::CancelMoving => post_ok("/api/v1/library/files/move/cancel", None).await?,
        Request::DownloadComponents { component } => {
            post_ok("/api/v1/components/download", Some(json!({ "component": component }))).await?
        }
        Request::Reclassify => post_ok("/api/v1/library/reclassify", None).await?,
        Request::CancelSorting => post_ok("/api/v1/library/reclassify/cancel", None).await?,
        Request::Search { query } => {
            let body = serde_json::to_string(&query).map_err(|e| e.to_string())?;
            Response::Search(parse(&send("POST", "/api/v1/search", Some(body)).await?)?)
        }
        Request::ShowCopy { id } => Response::Media(vec![parse(
            &send("POST", &format!("/api/v1/media/{id}/show"), None).await?,
        )?]),
        Request::SeparateCopies { id } => {
            post_ok(&format!("/api/v1/media/{id}/separate"), None).await?
        }
        Request::TopTags { kind, limit } => {
            let kind = kind.map(|k| format!("&kind={}", k.as_str())).unwrap_or_default();
            Response::Tags(get(&format!("/api/v1/tags?limit={limit}{kind}")).await?)
        }
        Request::ApiTokens => Response::ApiTokens(get("/api/v1/tokens").await?),
        Request::CreateApiToken { name, read_only } => {
            let c: Created = parse(
                &send(
                    "POST",
                    "/api/v1/tokens",
                    Some(json!({ "name": name, "read_only": read_only }).to_string()),
                )
                .await?,
            )?;
            Response::ApiTokenCreated { token: c.token, info: c.info }
        }
        Request::RevokeApiToken { id } => {
            let id: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
            send("DELETE", &format!("/api/v1/tokens/{id}"), None).await?;
            Response::Ok
        }
        Request::Plugins => Response::Plugins(get("/api/v1/plugins").await?),
        Request::CheckPlugin { package } => {
            Response::PluginCheck(parse(&send_file("/api/v1/plugins/check", package.0).await?)?)
        }
        Request::InstallPlugin { package } => {
            send_file("/api/v1/plugins", package.0).await?;
            Response::Ok
        }
        Request::SetPluginEnabled { name, enabled } => {
            let body = json!({ "enabled": enabled }).to_string();
            send("PATCH", &plugin(&name), Some(body)).await?;
            Response::Ok
        }
        Request::RemovePlugin { name } => {
            send("DELETE", &plugin(&name), None).await?;
            Response::Ok
        }
        Request::HideRemovedPlugin { platform } => {
            post_ok(&format!("/api/v1/plugins/removed/{}/hide", platform.as_str()), None).await?
        }
        Request::CheckUpdates => post_ok("/api/v1/updates/check", None).await?,
        Request::InstallUpdate => post_ok("/api/v1/updates/install", None).await?,
        Request::CancelUpdate => post_ok("/api/v1/updates/cancel", None).await?,
        Request::ReleaseNotes => Response::ReleaseNotes(get("/api/v1/updates/notes").await?),
        Request::HideUpdate => post_ok("/api/v1/updates/hide", None).await?,
        Request::StartOAuthLogin { .. }
        | Request::Browsers
        | Request::BrowserOAuth { .. }
        | Request::CancelBrowserOAuth { .. }
        | Request::SetWebPassword { .. }
        | Request::Subscribe
        | Request::Shutdown => {
            return Err(t!(error.not_in_browser).into());
        }
    })
}

pub async fn oauth_start(platform: Platform, client_id: String) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Link {
        url: String,
    }
    let body = json!({ "client_id": client_id });
    let path = account(platform, "/oauth/start");
    let link: Link = parse(&send("POST", &path, Some(body.to_string())).await?)?;
    // the page to open is the service's own, whatever the server says
    let own = platform
        .oauth_login()
        .is_some_and(|o| link.url.starts_with(&format!("{}?", o.authorize_url)));
    if !own {
        return Err(t!(error.bad_oauth_link, service = platform.title()));
    }
    Ok(link.url)
}

pub async fn oauth_finish(
    platform: Platform,
    callback: String,
    secret: Option<String>,
) -> Result<(), String> {
    let body = json!({ "callback_url": callback, "client_secret": secret });
    let path = account(platform, "/oauth/finish");
    send("POST", &path, Some(body.to_string())).await.map(|_| ())
}

/// Sets a new password; every session ends, this one too.
pub async fn change_password(current: String, new: String) -> Result<(), String> {
    send(
        "POST",
        "/api/v1/auth/password",
        Some(json!({ "current": current, "new": new }).to_string()),
    )
    .await
    .map(|_| ())
}
