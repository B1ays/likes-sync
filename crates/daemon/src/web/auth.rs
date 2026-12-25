//! Who a request comes from: the password, sessions, API tokens and the wait after
//! wrong passwords.

use likes_core::t;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, bail, ensure};
use argon2::Argon2;
use argon2::password_hash::{
    PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng,
};
use axum::Json;
use axum::extract::{ConnectInfo, Extension, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Utc};
use likes_core::model::ApiTokenInfo;
use likes_core::secrets::{ApiToken, WebAuth, WebSession};
use likes_ipc::Request as IpcRequest;
use serde::Deserialize;
use serde_json::json;

use super::api::{accounts, call};
use super::guard::{client_ip, origin_ok, secure};
use super::{Ctx, apply, error};
use crate::app::App;

const COOKIE: &str = "ls_session";

const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 3600);

/// Failed sign-ins from one address before it has to wait.
const MAX_FAILURES: u32 = 5;

const LOCKOUT: Duration = Duration::from_secs(60);

pub const TOKEN_PREFIX: &str = "lsk_";

static FAILURES: LazyLock<Mutex<HashMap<IpAddr, (u32, Instant)>>> = LazyLock::new(Default::default);

static LAST_USED: LazyLock<Mutex<HashMap<String, DateTime<Utc>>>> = LazyLock::new(Default::default);

type Stamp = Option<(u64, Option<std::time::SystemTime>)>;

/// The password hash, tokens and sessions, read again when secrets.bin changes (also when
/// likes-server's commands change it from another process).
static AUTH: Mutex<Option<(Stamp, Arc<WebAuth>)>> = Mutex::new(None);

pub(super) fn auth_of(app: &App) -> Arc<WebAuth> {
    let stamp: Stamp =
        std::fs::metadata(app.secrets.path()).ok().map(|m| (m.len(), m.modified().ok()));
    let mut cache = AUTH.lock().unwrap();
    if let Some((s, a)) = cache.as_ref()
        && *s == stamp
    {
        return a.clone();
    }
    match app.secrets.web_auth() {
        Ok(a) => {
            let a = Arc::new(a);
            *cache = Some((stamp, a.clone()));
            a
        }
        Err(e) => {
            tracing::error!("web: secrets unreadable: {e:#}");
            Arc::default()
        }
    }
}

fn forget_auth() {
    *AUTH.lock().unwrap() = None;
}

/// Argon2 hash of a new password for the web.
pub fn hash_password(password: &str) -> Result<String> {
    ensure!(password.chars().count() >= 8, t!(error.password_short));
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("hash: {e}"))?
        .to_string())
}

fn verify_password(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash)
        .is_ok_and(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
}

/// Sets or removes the password. Everyone signed in has to sign in again.
pub fn set_password(app: &Arc<App>, password: Option<String>) -> Result<()> {
    let hash = password.as_deref().map(hash_password).transpose()?;
    app.secrets.set_web_password_hash(hash)?;
    forget_auth();
    apply(app);
    Ok(())
}

/// A new token and what is stored of it. The token is shown once and not kept.
pub fn new_token(name: &str, read_only: bool) -> Result<(String, ApiToken)> {
    let name = name.trim();
    ensure!(!name.is_empty(), t!(error.token_name_empty));
    ensure!(name.chars().count() <= 64, t!(error.token_name_long));
    let hex =
        |n: usize| -> String { (0..n).map(|_| format!("{:02x}", rand::random::<u8>())).collect() };
    let token = format!("{TOKEN_PREFIX}{}", hex(24));
    let t = ApiToken {
        id: hex(4),
        name: name.to_string(),
        hash: blake3::hash(token.as_bytes()).to_hex().to_string(),
        read_only,
        created: Utc::now(),
    };
    Ok((token, t))
}

pub fn token_info(t: &ApiToken) -> ApiTokenInfo {
    ApiTokenInfo {
        id: t.id.clone(),
        name: t.name.clone(),
        read_only: t.read_only,
        created: t.created,
        last_used: LAST_USED.lock().unwrap().get(&t.id).copied(),
    }
}

pub fn list_tokens(app: &App) -> Result<Vec<ApiTokenInfo>> {
    Ok(app.secrets.api_tokens()?.iter().map(token_info).collect())
}

pub fn create_token(app: &App, name: &str, read_only: bool) -> Result<(String, ApiTokenInfo)> {
    let (token, t) = new_token(name, read_only)?;
    app.secrets.add_api_token(t.clone())?;
    forget_auth();
    Ok((token, token_info(&t)))
}

pub fn revoke_token(app: &App, id: &str) -> Result<()> {
    if !app.secrets.remove_api_token(id)? {
        bail!(t!(error.no_token, id = id));
    }
    forget_auth();
    LAST_USED.lock().unwrap().remove(id);
    Ok(())
}

#[derive(Debug, Clone)]
pub(super) enum Access {
    /// Signed in with the password; holds the hash of the session's cookie.
    Session(String),
    Token {
        id: String,
        read_only: bool,
    },
}

fn session_hash(cookie: &str) -> String {
    blake3::hash(cookie.as_bytes()).to_hex().to_string()
}

/// The hash of the session cookie.
fn session_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| session_hash(v))
}

pub(super) fn session_valid(app: &App, id: &str) -> bool {
    let auth = auth_of(app);
    let now = Utc::now();
    auth.password_hash.is_some() && auth.sessions.iter().any(|s| s.hash == id && s.until > now)
}

fn token_access(app: &App, token: &str) -> Option<Access> {
    if !token.starts_with(TOKEN_PREFIX) {
        return None;
    }
    let hash = blake3::hash(token.as_bytes()).to_hex();
    let auth = auth_of(app);
    let t = auth.tokens.iter().find(|t| t.hash == hash.as_str())?;
    LAST_USED.lock().unwrap().insert(t.id.clone(), Utc::now());
    Some(Access::Token { id: t.id.clone(), read_only: t.read_only })
}

pub(super) fn still_valid(app: &App, access: &Access) -> bool {
    match access {
        Access::Session(id) => session_valid(app, id),
        Access::Token { id, .. } => auth_of(app).tokens.iter().any(|t| &t.id == id),
    }
}

fn access_of(ctx: &Ctx, headers: &HeaderMap) -> Option<Access> {
    if let Some(v) = headers.get(header::AUTHORIZATION) {
        // a wrong token is not tried as a session
        let token = v.to_str().ok()?.strip_prefix("Bearer ")?.trim();
        return token_access(&ctx.app, token);
    }
    let id = session_of(headers)?;
    session_valid(&ctx.app, &id).then_some(Access::Session(id))
}

pub(super) async fn require_auth(State(ctx): State<Ctx>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let Some(access) = access_of(&ctx, req.headers()) else {
        return if path.starts_with("/api/") {
            error(StatusCode::UNAUTHORIZED, t!(error.sign_in_needed))
        } else {
            Redirect::to("/login/").into_response()
        };
    };
    let changes = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    match &access {
        // a search is a POST, but only reads
        Access::Token { read_only: true, .. } if changes && path != "/api/v1/search" => {
            return error(StatusCode::FORBIDDEN, t!(error.token_read_only));
        }
        Access::Session(_) if changes && !origin_ok(&ctx.listen, req.headers()) => {
            return error(StatusCode::FORBIDDEN, t!(error.foreign_site));
        }
        _ => {}
    }
    req.extensions_mut().insert(access);
    next.run(req).await
}

pub(super) fn session_only(access: &Access) -> Option<Response> {
    (!matches!(access, Access::Session(_)))
        .then(|| error(StatusCode::FORBIDDEN, t!(error.not_by_token)))
}

#[derive(Deserialize)]
pub(super) struct LoginForm {
    password: String,
}

/// Counts a failed password from `ip`; Some when it has to wait.
fn locked_out(ip: IpAddr) -> Option<Response> {
    let f = FAILURES.lock().unwrap();
    match f.get(&ip) {
        Some((n, at)) if *n >= MAX_FAILURES && at.elapsed() < LOCKOUT => {
            let mut res = error(StatusCode::TOO_MANY_REQUESTS, t!(error.too_many_attempts));
            let left = LOCKOUT.saturating_sub(at.elapsed()).as_secs() + 1;
            res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(left));
            Some(res)
        }
        _ => None,
    }
}

fn count_failure(ip: IpAddr) {
    let mut f = FAILURES.lock().unwrap();
    let e = f.entry(ip).or_insert((0, Instant::now()));
    if e.1.elapsed() >= LOCKOUT {
        *e = (0, Instant::now());
    }
    e.0 += 1;
    e.1 = Instant::now();
    tracing::warn!("web: wrong password from {ip}");
}

async fn check_password(ctx: &Ctx, password: String) -> bool {
    let hash = auth_of(&ctx.app).password_hash.clone();
    tokio::task::spawn_blocking(move || hash.is_some_and(|h| verify_password(&h, &password)))
        .await
        .unwrap_or(false)
}

pub(super) async fn login(
    State(ctx): State<Ctx>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(form): Json<LoginForm>,
) -> Response {
    if !origin_ok(&ctx.listen, &headers) {
        return error(StatusCode::FORBIDDEN, t!(error.foreign_site));
    }
    let ip = client_ip(&ctx.listen, peer.ip(), &headers);
    if let Some(r) = locked_out(ip) {
        return r;
    }
    let Some(hash) = auth_of(&ctx.app).password_hash.clone() else {
        return error(StatusCode::UNAUTHORIZED, t!(error.wrong_password));
    };
    if !check_password(&ctx, form.password).await {
        count_failure(ip);
        // the last allowed attempt says at once how long to wait
        return locked_out(ip)
            .unwrap_or_else(|| error(StatusCode::UNAUTHORIZED, t!(error.wrong_password)));
    }
    FAILURES.lock().unwrap().remove(&ip);
    let id: String = (0..32).map(|_| format!("{:02x}", rand::random::<u8>())).collect();
    let session = WebSession { hash: session_hash(&id), until: Utc::now() + SESSION_TTL };
    match ctx.app.secrets.add_web_session(session, &hash) {
        Ok(true) => forget_auth(),
        // the password was changed meanwhile
        Ok(false) => return error(StatusCode::UNAUTHORIZED, t!(error.wrong_password)),
        Err(e) => {
            tracing::error!("web: cannot save the session: {e:#}");
            return error(StatusCode::INTERNAL_SERVER_ERROR, t!(error.session_not_saved));
        }
    }
    let secure = if secure(&ctx.listen, peer.ip(), &headers) { "; Secure" } else { "" };
    let cookie = format!(
        "{COOKIE}={id}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}{secure}",
        SESSION_TTL.as_secs()
    );
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).expect("ascii"));
    res
}

pub(super) async fn logout(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
) -> Response {
    if let Access::Session(id) = access {
        accounts::forget_oauth(&id);
        if let Err(e) = ctx.app.secrets.remove_web_session(&id) {
            tracing::error!("web: cannot end the session: {e:#}");
            return error(StatusCode::INTERNAL_SERVER_ERROR, t!(error.sign_out_failed));
        }
        forget_auth();
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static("ls_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"),
    );
    res
}

pub(super) async fn session_info(Extension(access): Extension<Access>) -> Response {
    match access {
        Access::Session(_) => Json(json!({ "kind": "session", "read_only": false })),
        Access::Token { id, read_only } => {
            Json(json!({ "kind": "token", "token_id": id, "read_only": read_only }))
        }
    }
    .into_response()
}

#[derive(Deserialize)]
pub(super) struct PasswordForm {
    current: String,
    new: String,
}

pub(super) async fn change_password(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(form): Json<PasswordForm>,
) -> Response {
    if let Some(r) = session_only(&access) {
        return r;
    }
    let ip = client_ip(&ctx.listen, peer.ip(), &headers);
    if let Some(r) = locked_out(ip) {
        return r;
    }
    if !check_password(&ctx, form.current).await {
        count_failure(ip);
        return error(StatusCode::FORBIDDEN, t!(error.current_password_wrong));
    }
    match set_password(&ctx.app, Some(form.new)) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

pub(super) async fn tokens(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
) -> Response {
    if let Some(r) = session_only(&access) {
        return r;
    }
    call(&ctx, IpcRequest::ApiTokens).await
}

#[derive(Deserialize)]
pub(super) struct TokenForm {
    name: String,
    #[serde(default)]
    read_only: bool,
}

pub(super) async fn add_token(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(form): Json<TokenForm>,
) -> Response {
    if let Some(r) = session_only(&access) {
        return r;
    }
    call(&ctx, IpcRequest::CreateApiToken { name: form.name, read_only: form.read_only }).await
}

pub(super) async fn remove_token(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> Response {
    if let Some(r) = session_only(&access) {
        return r;
    }
    match revoke_token(&ctx.app, &id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(StatusCode::NOT_FOUND, &format!("{e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_cookie() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("a=1; ls_session=abc; b=2"));
        assert_eq!(session_of(&h), Some(session_hash("abc")));
    }

    #[test]
    fn tokens_are_random_and_hashed() {
        let (a, ta) = new_token(" script ", true).unwrap();
        let (b, _) = new_token("other", false).unwrap();
        assert!(a.starts_with(TOKEN_PREFIX) && a != b && a.len() == TOKEN_PREFIX.len() + 48);
        assert_eq!(ta.name, "script");
        assert_eq!(ta.hash, blake3::hash(a.as_bytes()).to_hex().as_str());
        assert!(!ta.hash.contains(&a[TOKEN_PREFIX.len()..]));
        assert!(new_token("  ", false).is_err());
    }
}
