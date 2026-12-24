//! Signing in to the services: links, pasted cookies, app passwords, Tumblr's OAuth.

use likes_core::t;
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use likes_core::model::Platform;
use likes_ipc::Request as IpcRequest;
use serde::Deserialize;
use serde_json::json;

use super::{body_or_default, call};
use crate::web::auth::{Access, session_valid};
use crate::web::{Ctx, error};

#[derive(Deserialize, Default)]
struct LoginBody {
    link: Option<String>,
}

pub(super) async fn start_login(
    State(ctx): State<Ctx>,
    Path(platform): Path<Platform>,
    body: Bytes,
) -> Response {
    match body_or_default::<LoginBody>(&body) {
        Ok(b) => call(&ctx, IpcRequest::StartLogin { platform, link: b.link }).await,
        Err(r) => r,
    }
}

#[derive(Deserialize)]
pub(super) struct CookieBody {
    #[serde(default)]
    cookies: BTreeMap<String, String>,
    /// A Cookie header as a browser's developer tools show it: "a=1; b=2".
    #[serde(default)]
    cookie_header: Option<String>,
}

fn parse_cookie_header(h: &str) -> BTreeMap<String, String> {
    let h = h.trim();
    let h = h.strip_prefix("Cookie:").or_else(|| h.strip_prefix("cookie:")).unwrap_or(h);
    h.split(';')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

pub(super) async fn put_cookies(
    State(ctx): State<Ctx>,
    Path(platform): Path<Platform>,
    Json(b): Json<CookieBody>,
) -> Response {
    let mut cookies = b.cookie_header.as_deref().map(parse_cookie_header).unwrap_or_default();
    cookies.extend(b.cookies);
    call(&ctx, IpcRequest::SignInWithCookies { platform, cookies }).await
}

#[derive(Deserialize)]
pub(super) struct AppPasswordBody {
    identifier: String,
    password: String,
}

pub(super) async fn put_app_password(
    State(ctx): State<Ctx>,
    Path(platform): Path<Platform>,
    Json(b): Json<AppPasswordBody>,
) -> Response {
    call(
        &ctx,
        IpcRequest::SignInWithAppPassword {
            platform,
            identifier: b.identifier,
            password: b.password,
        },
    )
    .await
}

/// Tumblr sign-ins under way: until when, and what the callback must match.
type PendingTumblr = (Instant, likes_providers::oauth::PendingLogin);

/// By session. The sessions themselves are in secrets.bin, to outlive a restart.
static TUMBLR: LazyLock<Mutex<HashMap<String, PendingTumblr>>> = LazyLock::new(Default::default);

/// Drops the Tumblr sign-in a session has under way (it signed out).
pub(in crate::web) fn forget_tumblr(session: &str) {
    TUMBLR.lock().unwrap().remove(session);
}

#[derive(Deserialize)]
pub(super) struct TumblrStart {
    client_id: String,
}

#[derive(Deserialize)]
pub(super) struct TumblrFinish {
    callback_url: String,
    client_secret: String,
}

fn tumblr_session(ctx: &Ctx, access: Access) -> Result<String, Response> {
    match access {
        Access::Session(id) if ctx.app.is_server() => Ok(id),
        _ => Err(error(StatusCode::FORBIDDEN, t!(error.password_session_needed))),
    }
}

pub(super) async fn tumblr_start(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(body): Json<TumblrStart>,
) -> Result<Response, Response> {
    let id = tumblr_session(&ctx, access)?;
    let key = body.client_id.trim();
    if key.is_empty() || key.len() > 512 {
        return Err(error(StatusCode::BAD_REQUEST, t!(error.enter_consumer_key)));
    }
    let login = likes_providers::oauth::begin_tumblr_server(key)
        .map_err(|_| error(StatusCode::BAD_REQUEST, t!(error.tumblr_link_failed)))?;
    let result = Json(json!({ "url": login.url })).into_response();
    let now = Instant::now();
    let mut pending = TUMBLR.lock().unwrap();
    pending.retain(|_, (until, _)| *until > now);
    pending.insert(id, (now + Duration::from_secs(600), login));
    Ok(result)
}

/// Consumes a valid callback before any network I/O, even if the exchange fails.
fn take_tumblr(
    pending: &mut HashMap<String, PendingTumblr>,
    id: &str,
    raw: &str,
) -> Result<(likes_providers::oauth::PendingLogin, String), &'static str> {
    let expired = t!(error.attempt_expired);
    let (until, login) = pending.get(id).ok_or(expired)?;
    if *until <= Instant::now() {
        pending.remove(id);
        return Err(expired);
    }
    let code = likes_providers::oauth::tumblr_callback(login, raw)?;
    let (_, login) = pending.remove(id).ok_or(expired)?;
    Ok((login, code))
}

pub(super) async fn tumblr_finish(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(body): Json<TumblrFinish>,
) -> Result<StatusCode, Response> {
    let id = tumblr_session(&ctx, access)?;
    let secret = body.client_secret.trim();
    if secret.is_empty() || secret.len() > 512 {
        return Err(error(StatusCode::BAD_REQUEST, t!(error.enter_secret_key)));
    }
    let (login, code) = take_tumblr(&mut TUMBLR.lock().unwrap(), &id, &body.callback_url)
        .map_err(|msg| error(StatusCode::BAD_REQUEST, msg))?;
    let cred = likes_providers::oauth::exchange_code(&login, &code, Some(secret.to_owned()))
        .await
        .map_err(|_| error(StatusCode::BAD_REQUEST, t!(error.tumblr_token_failed)))?;
    if !session_valid(&ctx.app, &id) {
        return Err(error(StatusCode::UNAUTHORIZED, t!(error.sign_in_again)));
    }
    crate::accounts::finish(&ctx.app, Platform::Tumblr, likes_core::model::AuthMode::OAuth, cred)
        .await
        .map_err(|_| error(StatusCode::BAD_GATEWAY, t!(error.tumblr_failed)))?;
    ctx.app.set_account_error(Platform::Tumblr, None);
    ctx.app.log(likes_ipc::LogLevel::Info, t!(log.tumblr_signed_in).to_string());
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_tumblr_login_is_scoped_expiring_and_single_use() {
        let now = Instant::now();
        let mut pending = HashMap::new();
        let login = likes_providers::oauth::begin_tumblr_server("cid").unwrap();
        let url = format!(
            "{}?code=ok&state={}",
            Platform::Tumblr.oauth_login().unwrap().redirect_uri,
            login.state
        );
        assert!(take_tumblr(&mut pending, "a", &url).is_err());
        pending.insert("a".to_string(), (now, login.clone()));
        assert!(take_tumblr(&mut pending, "a", &url).is_err());
        pending.insert("a".to_string(), (now + Duration::from_secs(60), login));
        assert!(take_tumblr(&mut pending, "b", &url).is_err());
        assert!(take_tumblr(&mut pending, "a", &format!("{url}wrong")).is_err());
        assert_eq!(take_tumblr(&mut pending, "a", &url).unwrap().1, "ok");
        assert!(take_tumblr(&mut pending, "a", &url).is_err());
    }

    #[test]
    fn cookie_header() {
        let c = parse_cookie_header("Cookie: auth_token=abc; ct0=def ; empty=");
        assert_eq!(c.get("auth_token").map(String::as_str), Some("abc"));
        assert_eq!(c.get("ct0").map(String::as_str), Some("def"));
    }
}
