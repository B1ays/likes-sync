//! The web server: the API and the whole program in a browser.
//!
//! * Desktop (`likes-sync --background`): off by default; listens on 127.0.0.1,
//!   or on every interface when the home network option is on (plain HTTP there).
//! * Server (`likes-sync server`): always on, at LIKES_SYNC_LISTEN, meant to sit
//!   behind a reverse proxy (nginx, Caddy) that adds HTTPS.
//!
//! Everything but the sign-in page and /healthz needs a session (password, then
//! an HttpOnly cookie) or an API token (`Authorization: Bearer lsk_…`). The API
//! goes through the same handler as the window's IPC, so both offer the same
//! operations. Files are looked up by id in the database, never by a path from the
//! client, and no absolute paths are sent out. Passwords, tokens and cookies are
//! never logged. See docs/API.md.

use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng};
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Extension, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use futures::Stream;
use likes_core::config::{FolderNames, Settings, WebSettings};
use likes_core::model::{ApiTokenInfo, MediaQuery, MediaRecord, Platform, SearchResult, TagKind};
use likes_core::preview;
use likes_core::secrets::{ApiToken, WebAuth, WebSession};
use likes_ipc::{Event, Handler, Request as IpcRequest, Response as IpcResponse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::app::{App, Mode};
use crate::handler::IpcHandler;

const COOKIE: &str = "ls_session";
const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 3600);
/// Failed sign-ins from one address before it has to wait.
const MAX_FAILURES: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(60);
pub const TOKEN_PREFIX: &str = "lsk_";

// ---------------------------------------------------------------- configuration

/// How likes-server listens; read from the environment.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    pub listen: SocketAddr,
    /// The address people open, e.g. https://likes.example.com: its host name is
    /// accepted, and with https the session cookie is Secure.
    pub public_url: Option<PublicUrl>,
    /// Proxies whose X-Forwarded-For and X-Forwarded-Proto are believed.
    pub trusted_proxies: Vec<IpNet>,
}

pub const ENV_LISTEN: &str = "LIKES_SYNC_LISTEN";
pub const ENV_PUBLIC_URL: &str = "LIKES_SYNC_PUBLIC_URL";
pub const ENV_TRUSTED_PROXIES: &str = "LIKES_SYNC_TRUSTED_PROXIES";

impl ServerConfig {
    pub fn from_env() -> Result<Self> {
        let var = |n: &str| std::env::var(n).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let listen = var(ENV_LISTEN).unwrap_or_else(|| "127.0.0.1:8790".into());
        let listen: SocketAddr = listen.parse().with_context(|| format!("{ENV_LISTEN}: «{listen}» — нужен адрес вида 127.0.0.1:8790"))?;
        let public_url = var(ENV_PUBLIC_URL).map(|u| PublicUrl::parse(&u)).transpose().context(ENV_PUBLIC_URL)?;
        let trusted_proxies = var(ENV_TRUSTED_PROXIES)
            .unwrap_or_else(|| "127.0.0.0/8,::1".into())
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(IpNet::parse)
            .collect::<Result<Vec<_>>>()
            .context(ENV_TRUSTED_PROXIES)?;
        Ok(Self { listen, public_url, trusted_proxies })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PublicUrl {
    pub https: bool,
    /// Lowercase host[:port], without the default port.
    pub authority: String,
    pub url: String,
}

impl PublicUrl {
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        let (https, rest) = if let Some(r) = s.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = s.strip_prefix("http://") {
            (false, r)
        } else {
            bail!("«{s}» — нужен адрес вида https://likes.example.com");
        };
        let authority = norm_authority(rest.split(['/', '?', '#']).next().unwrap_or(""), https);
        ensure!(!authority.is_empty() && !authority.contains('@'), "«{s}» — нет имени сервера");
        Ok(Self { https, url: format!("{}://{authority}", if https { "https" } else { "http" }), authority })
    }
}

/// An address or a network in CIDR form (10.0.0.0/8, ::1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IpNet {
    addr: IpAddr,
    prefix: u8,
}

impl IpNet {
    pub fn parse(s: &str) -> Result<Self> {
        let (a, p) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: IpAddr = a.trim().parse().with_context(|| format!("«{s}» — не IP-адрес"))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match p {
            Some(p) => p.trim().parse::<u8>().with_context(|| format!("«{s}» — неверная маска"))?,
            None => max,
        };
        ensure!(prefix <= max, "«{s}» — неверная маска");
        Ok(Self { addr, prefix })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip.to_canonical()) {
            (IpAddr::V4(n), IpAddr::V4(i)) => {
                let m = u32::MAX.checked_shl(32 - self.prefix as u32).unwrap_or(0);
                u32::from(n) & m == u32::from(i) & m
            }
            (IpAddr::V6(n), IpAddr::V6(i)) => {
                let m = u128::MAX.checked_shl(128 - self.prefix as u32).unwrap_or(0);
                u128::from(n) & m == u128::from(i) & m
            }
            _ => false,
        }
    }
}

/// What the running server was started with.
#[derive(Debug, Clone, PartialEq)]
struct Listen {
    addr: SocketAddr,
    public: Option<PublicUrl>,
    proxies: Vec<IpNet>,
}

/// None: the server should not run (desktop, option off).
fn wanted(app: &App) -> Option<Listen> {
    match &app.mode {
        Mode::Server(c) => Some(Listen { addr: c.listen, public: c.public_url.clone(), proxies: c.trusted_proxies.clone() }),
        Mode::Desktop => {
            let w: WebSettings = app.settings().web;
            let ip: IpAddr = if w.lan { [0, 0, 0, 0].into() } else { [127, 0, 0, 1].into() };
            w.enabled.then(|| Listen { addr: SocketAddr::new(ip, w.port), public: None, proxies: Vec::new() })
        }
    }
}

// ---------------------------------------------------------------- server state

struct Running {
    listen: Listen,
    stop: oneshot::Sender<()>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// Tumblr sign-ins under way: until when, and what the callback must match.
type PendingTumblr = (Instant, likes_providers::oauth::PendingLogin);

/// By session. The sessions themselves are in secrets.bin, to outlive a restart.
static TUMBLR: LazyLock<Mutex<HashMap<String, PendingTumblr>>> = LazyLock::new(Default::default);
static FAILURES: LazyLock<Mutex<HashMap<IpAddr, (u32, Instant)>>> = LazyLock::new(Default::default);
static LAST_USED: LazyLock<Mutex<HashMap<String, DateTime<Utc>>>> = LazyLock::new(Default::default);

type Stamp = Option<(u64, Option<std::time::SystemTime>)>;
/// The password hash, tokens and sessions, read again when secrets.bin changes (also when
/// likes-server's commands change it from another process).
static AUTH: Mutex<Option<(Stamp, Arc<WebAuth>)>> = Mutex::new(None);

fn auth_of(app: &App) -> Arc<WebAuth> {
    let stamp: Stamp = std::fs::metadata(app.secrets.path()).ok().map(|m| (m.len(), m.modified().ok()));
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

#[derive(Clone)]
struct Ctx {
    app: Arc<App>,
    listen: Listen,
    files: PathBuf,
}

/// Starts, restarts or stops the server to match the settings.
pub fn apply(app: &Arc<App>) {
    let want = wanted(app);
    let password_set = auth_of(app).password_hash.is_some();
    let mut running = RUNNING.lock().unwrap();
    let should_run = want.is_some() && password_set;
    if let (Some(r), Some(w)) = (running.as_ref(), want.as_ref())
        && should_run
        && r.listen == *w
    {
        return;
    }
    if let Some(r) = running.take() {
        let _ = r.stop.send(());
    }
    let mut status = likes_core::model::WebStatus { password_set, ..Default::default() };
    if want.is_some() && !password_set {
        status.error = Some("Задайте пароль".into());
    }
    if let Some(listen) = want.filter(|_| should_run) {
        let addr = listen.addr;
        match std::net::TcpListener::bind(addr).and_then(|l| {
            l.set_nonblocking(true)?;
            tokio::net::TcpListener::from_std(l)
        }) {
            Ok(tcp) => {
                let (stop, stopped) = oneshot::channel();
                let ctx = Ctx { app: app.clone(), listen: listen.clone(), files: web_dir() };
                tokio::spawn(async move {
                    let router = make_router(ctx).into_make_service_with_connect_info::<SocketAddr>();
                    let served = axum::serve(tcp, router).with_graceful_shutdown(async {
                        let _ = stopped.await;
                    });
                    if let Err(e) = served.await {
                        tracing::error!("web server stopped: {e}");
                    }
                });
                status.running = true;
                status.urls = urls(&listen);
                tracing::info!("web: listening on {addr}");
                *running = Some(Running { listen, stop });
            }
            Err(e) => {
                tracing::error!("web server: bind {addr}: {e}");
                status.error = Some(format!("Порт {} занят или недоступен", addr.port()));
            }
        }
    }
    drop(running);
    app.update_status(|s| s.web = status);
}

/// Argon2 hash of a new password for the web.
pub fn hash_password(password: &str) -> Result<String> {
    ensure!(password.chars().count() >= 8, "Пароль должен быть не короче 8 символов");
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow::anyhow!("hash: {e}"))?.to_string())
}

fn verify_password(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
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
    ensure!(!name.is_empty(), "Дайте токену название");
    ensure!(name.chars().count() <= 64, "Название токена длиннее 64 символов");
    let hex = |n: usize| -> String { (0..n).map(|_| format!("{:02x}", rand::random::<u8>())).collect() };
    let token = format!("{TOKEN_PREFIX}{}", hex(24));
    let t = ApiToken { id: hex(4), name: name.to_string(), hash: blake3::hash(token.as_bytes()).to_hex().to_string(), read_only, created: Utc::now() };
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
        bail!("Нет токена {id}");
    }
    forget_auth();
    LAST_USED.lock().unwrap().remove(id);
    Ok(())
}

/// The browser client, next to the executable.
fn web_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("web"))).unwrap_or_else(|| PathBuf::from("web"))
}

fn urls(l: &Listen) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(p) = &l.public {
        out.push(p.url.clone());
    }
    let port = l.addr.port();
    let ip = l.addr.ip();
    if ip.is_unspecified() {
        out.push(format!("http://127.0.0.1:{port}"));
        if let Some(lan) = lan_ip() {
            out.push(format!("http://{lan}:{port}"));
        }
    } else {
        out.push(format!("http://{}", l.addr));
    }
    out
}

/// The address other devices on the network reach this computer at.
/// (Connecting a UDP socket sends nothing; it only picks the outgoing interface.)
fn lan_ip() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.168.0.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

// ---------------------------------------------------------------- routes

/// The routes for `app`, as the running server has them (tests).
pub fn router(app: &Arc<App>, files: PathBuf) -> Router {
    let listen = wanted(app).unwrap_or(Listen { addr: ([127, 0, 0, 1], 8790).into(), public: None, proxies: Vec::new() });
    make_router(Ctx { app: app.clone(), listen, files })
}

fn make_router(ctx: Ctx) -> Router {
    let files = tower_http::services::ServeDir::new(&ctx.files)
        .append_index_html_on_directories(true)
        .precompressed_gzip()
        .precompressed_br();
    // the sign-in page is plain HTML (crates/web/static/login), open to everyone
    let login_page = tower_http::services::ServeDir::new(ctx.files.join("login")).append_index_html_on_directories(true);
    let v1 = Router::new()
        .route("/auth/session", get(session_info))
        .route("/auth/logout", post(logout))
        .route("/auth/password", post(change_password))
        .route("/tokens", get(tokens).post(add_token))
        .route("/tokens/{id}", axum::routing::delete(remove_token))
        .route("/info", get(info))
        .route("/status", get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::Status).await }))
        .route("/events", get(events))
        .route("/sync", post(sync_now))
        .route("/accounts", get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::Accounts).await }))
        .route("/accounts/{platform}", axum::routing::delete(|State(c): State<Ctx>, Path(platform): Path<Platform>| async move {
            call(&c, IpcRequest::Logout { platform }).await
        }))
        .route("/accounts/tumblr/oauth/start", post(tumblr_start))
        .route("/accounts/tumblr/oauth/finish", post(tumblr_finish))
        .route("/accounts/{platform}/login", post(start_login))
        .route("/accounts/{platform}/cookies", axum::routing::put(put_cookies))
        .route("/accounts/{platform}/app-password", axum::routing::put(put_app_password))
        .route("/stats", get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::Stats).await }))
        .route("/runs", get(|State(c): State<Ctx>, Query(q): Query<LimitQuery>| async move {
            call(&c, IpcRequest::RecentRuns { limit: q.limit.unwrap_or(20) }).await
        }))
        .route("/media/recent", get(|State(c): State<Ctx>, Query(q): Query<LimitQuery>| async move {
            call(&c, IpcRequest::RecentMedia { limit: q.limit.unwrap_or(50) }).await
        }))
        .route("/media/retry-failed", post(|State(c): State<Ctx>| async move { call(&c, IpcRequest::RetryFailed).await }))
        .route("/media/{id}", get(media_one))
        .route("/media/{id}/show", post(show_copy))
        .route("/media/{id}/separate", post(|State(c): State<Ctx>, Path(id): Path<i64>| async move {
            call(&c, IpcRequest::SeparateCopies { id }).await
        }))
        .route("/media/{id}/preview/{size}", get(preview_file))
        .route("/media/{id}/file", get(original_file))
        .route("/components/download", post(download_components))
        .route("/library/reclassify", post(|State(c): State<Ctx>| async move { call(&c, IpcRequest::Reclassify).await }))
        .route("/search", post(search))
        .route("/tags", get(tags))
        .route("/settings", get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::GetSettings).await }).put(put_settings).patch(patch_settings));
    let protected = Router::new()
        .nest("/api/v1", v1)
        .route("/api/{*rest}", any(|| async { error(StatusCode::NOT_FOUND, "Нет такого адреса API") }))
        .fallback_service(files)
        .layer(middleware::from_fn_with_state(ctx.clone(), require_auth));
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/v1/auth/login", post(login))
        .nest_service("/login", login_page)
        .merge(protected)
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(middleware::from_fn_with_state(ctx.clone(), guard))
        .with_state(ctx)
}

fn error(code: StatusCode, message: &str) -> Response {
    (code, Json(json!({ "error": message }))).into_response()
}

/// Runs a request through the IPC handler, so both offer the same operations.
async fn call(ctx: &Ctx, req: IpcRequest) -> Response {
    reply(IpcHandler(ctx.app.clone()).handle(req).await)
}

fn reply(r: IpcResponse) -> Response {
    match r {
        IpcResponse::Ok => StatusCode::NO_CONTENT.into_response(),
        IpcResponse::Error { message } => error(StatusCode::BAD_REQUEST, &message),
        IpcResponse::Pong { version } => Json(json!({ "version": version })).into_response(),
        IpcResponse::Status(s) => Json(s).into_response(),
        IpcResponse::Accounts(a) => Json(a).into_response(),
        IpcResponse::Stats(s) => Json(s).into_response(),
        IpcResponse::Media(m) => Json(m.into_iter().map(for_client).collect::<Vec<_>>()).into_response(),
        IpcResponse::Runs(r) => Json(r).into_response(),
        IpcResponse::Settings(s) => Json(s).into_response(),
        IpcResponse::Search(r) => Json(SearchResult { total: r.total, items: r.items.into_iter().map(for_client).collect() }).into_response(),
        IpcResponse::Tags(t) => Json(t).into_response(),
        IpcResponse::ApiTokens(t) => Json(t).into_response(),
        IpcResponse::ApiTokenCreated { token, info } => (StatusCode::CREATED, Json(json!({ "token": token, "info": info }))).into_response(),
        IpcResponse::Event(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "unexpected answer"),
    }
}

/// What a client sees of a file: its name, not where it is on this computer.
fn for_client(mut m: MediaRecord) -> MediaRecord {
    m.path = m.path.as_deref().map(|p| p.rsplit(['/', '\\']).next().unwrap_or("").to_string());
    m
}

// ---------------------------------------------------------------- guards

/// Rejects requests for other host names (DNS rebinding) and adds safety headers.
async fn guard(State(ctx): State<Ctx>, req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if !host_allowed(host, &ctx.listen) {
        return (StatusCode::MISDIRECTED_REQUEST, "unknown host").into_response();
    }
    let path = req.uri().path();
    let api = path.starts_with("/api/");
    let versioned = path.strip_prefix("/pkg/").is_some_and(|name| {
        let Some((stem, ext)) = name.rsplit_once('.') else { return false };
        let Some((base, hash)) = stem.rsplit_once('.') else { return false };
        matches!(ext, "wasm" | "js" | "ttf") && !base.contains('/')
            && hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit())
    });
    let mut res = next.run(req).await;
    let immutable = versioned && matches!(res.status(), StatusCode::OK | StatusCode::NOT_MODIFIED | StatusCode::PARTIAL_CONTENT);
    let h = res.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; frame-ancestors 'none'; form-action 'self'"),
    );
    // Never cache redirects to login or private API responses as application assets.
    if immutable {
        h.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    if !h.contains_key(header::CACHE_CONTROL) {
        let policy = if api { "no-store" } else if immutable { "private, max-age=31536000, immutable" } else { "no-cache" };
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    }
    res
}

/// host[:port] in lowercase without the scheme's default port.
fn norm_authority(a: &str, https: bool) -> String {
    let a = a.trim().to_ascii_lowercase();
    let default = if https { ":443" } else { ":80" };
    a.strip_suffix(default).map(str::to_string).unwrap_or(a)
}

fn host_allowed(host: &str, l: &Listen) -> bool {
    if let Some(p) = &l.public
        && norm_authority(host, p.https) == p.authority
    {
        return true;
    }
    let (port, lan) = (l.addr.port(), !l.addr.ip().is_loopback());
    let (name, p) = match host.rsplit_once(':') {
        Some((n, p)) if !n.ends_with(':') => (n, p),
        _ => return false,
    };
    if p.parse::<u16>().ok() != Some(port) {
        return false;
    }
    let name = name.trim_start_matches('[').trim_end_matches(']');
    if name.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match name.parse::<IpAddr>() {
        Ok(ip) => lan || ip.is_loopback(),
        Err(_) => lan && std::env::var("COMPUTERNAME").is_ok_and(|c| name.eq_ignore_ascii_case(&c)),
    }
}

/// A browser's request comes from this site, not from another one (CSRF).
/// Programs that send no Origin pass; browsers always send it with POST, PUT,
/// PATCH and DELETE.
fn origin_ok(l: &Listen, headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    let Ok(origin) = origin.to_str() else { return false };
    let (https, rest) = if let Some(r) = origin.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = origin.strip_prefix("http://") {
        (false, r)
    } else {
        return false;
    };
    let o = norm_authority(rest, https);
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    (!host.is_empty() && o == norm_authority(host, https)) || l.public.as_ref().is_some_and(|p| o == p.authority)
}

fn trusted(l: &Listen, ip: IpAddr) -> bool {
    l.proxies.iter().any(|n| n.contains(ip))
}

/// The client's address: the peer, or what a trusted proxy says it is.
fn client_ip(l: &Listen, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    let peer = peer.to_canonical();
    if !trusted(l, peer) {
        return peer;
    }
    let forwarded: Vec<IpAddr> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|s| s.trim().parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical())
        .collect();
    // the rightmost address a trusted proxy did not add itself
    if let Some(ip) = forwarded.iter().rev().find(|ip| !trusted(l, **ip)) {
        return *ip;
    }
    if let Some(ip) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<IpAddr>().ok()) {
        return ip.to_canonical();
    }
    forwarded.first().copied().unwrap_or(peer)
}

/// Whether the browser reached us over HTTPS (the cookie gets Secure).
fn secure(l: &Listen, peer: IpAddr, headers: &HeaderMap) -> bool {
    l.public.as_ref().is_some_and(|p| p.https)
        || (trusted(l, peer.to_canonical())
            && headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|p| p.trim().eq_ignore_ascii_case("https")))
}

#[derive(Debug, Clone)]
enum Access {
    /// Signed in with the password; holds the hash of the session's cookie.
    Session(String),
    Token { id: String, read_only: bool },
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

fn session_valid(app: &App, id: &str) -> bool {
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

fn still_valid(app: &App, access: &Access) -> bool {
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

async fn require_auth(State(ctx): State<Ctx>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let Some(access) = access_of(&ctx, req.headers()) else {
        return if path.starts_with("/api/") {
            error(StatusCode::UNAUTHORIZED, "Нужен вход: пароль или токен")
        } else {
            Redirect::to("/login/").into_response()
        };
    };
    let changes = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    match &access {
        // a search is a POST, but only reads
        Access::Token { read_only: true, .. } if changes && path != "/api/v1/search" => {
            return error(StatusCode::FORBIDDEN, "Этот токен только для чтения");
        }
        Access::Session(_) if changes && !origin_ok(&ctx.listen, req.headers()) => {
            return error(StatusCode::FORBIDDEN, "Запрос со стороннего сайта");
        }
        _ => {}
    }
    req.extensions_mut().insert(access);
    next.run(req).await
}

fn session_only(access: &Access) -> Option<Response> {
    (!matches!(access, Access::Session(_))).then(|| error(StatusCode::FORBIDDEN, "Только после входа по паролю, не по токену"))
}

// ---------------------------------------------------------------- auth handlers

#[derive(Deserialize)]
struct LoginForm {
    password: String,
}

/// Counts a failed password from `ip`; Some when it has to wait.
fn locked_out(ip: IpAddr) -> Option<Response> {
    let f = FAILURES.lock().unwrap();
    match f.get(&ip) {
        Some((n, at)) if *n >= MAX_FAILURES && at.elapsed() < LOCKOUT => {
            let mut res = error(StatusCode::TOO_MANY_REQUESTS, "Слишком много попыток. Подождите минуту.");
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
    tokio::task::spawn_blocking(move || hash.is_some_and(|h| verify_password(&h, &password))).await.unwrap_or(false)
}

async fn login(State(ctx): State<Ctx>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(form): Json<LoginForm>) -> Response {
    if !origin_ok(&ctx.listen, &headers) {
        return error(StatusCode::FORBIDDEN, "Запрос со стороннего сайта");
    }
    let ip = client_ip(&ctx.listen, peer.ip(), &headers);
    if let Some(r) = locked_out(ip) {
        return r;
    }
    let Some(hash) = auth_of(&ctx.app).password_hash.clone() else {
        return error(StatusCode::UNAUTHORIZED, "Неверный пароль");
    };
    if !check_password(&ctx, form.password).await {
        count_failure(ip);
        // the last allowed attempt says at once how long to wait
        return locked_out(ip).unwrap_or_else(|| error(StatusCode::UNAUTHORIZED, "Неверный пароль"));
    }
    FAILURES.lock().unwrap().remove(&ip);
    let id: String = (0..32).map(|_| format!("{:02x}", rand::random::<u8>())).collect();
    let session = WebSession { hash: session_hash(&id), until: Utc::now() + SESSION_TTL };
    match ctx.app.secrets.add_web_session(session, &hash) {
        Ok(true) => forget_auth(),
        // the password was changed meanwhile
        Ok(false) => return error(StatusCode::UNAUTHORIZED, "Неверный пароль"),
        Err(e) => {
            tracing::error!("web: cannot save the session: {e:#}");
            return error(StatusCode::INTERNAL_SERVER_ERROR, "Не удалось сохранить вход");
        }
    }
    let secure = if secure(&ctx.listen, peer.ip(), &headers) { "; Secure" } else { "" };
    let cookie = format!("{COOKIE}={id}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}{secure}", SESSION_TTL.as_secs());
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).expect("ascii"));
    res
}

async fn logout(State(ctx): State<Ctx>, Extension(access): Extension<Access>) -> Response {
    if let Access::Session(id) = access {
        TUMBLR.lock().unwrap().remove(&id);
        if let Err(e) = ctx.app.secrets.remove_web_session(&id) {
            tracing::error!("web: cannot end the session: {e:#}");
            return error(StatusCode::INTERNAL_SERVER_ERROR, "Не удалось выйти");
        }
        forget_auth();
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_static("ls_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"));
    res
}

async fn session_info(Extension(access): Extension<Access>) -> Response {
    match access {
        Access::Session(_) => Json(json!({ "kind": "session", "read_only": false })),
        Access::Token { id, read_only } => Json(json!({ "kind": "token", "token_id": id, "read_only": read_only })),
    }
    .into_response()
}

#[derive(Deserialize)]
struct PasswordForm {
    current: String,
    new: String,
}

async fn change_password(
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
        return error(StatusCode::FORBIDDEN, "Текущий пароль неверный");
    }
    match set_password(&ctx.app, Some(form.new)) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

async fn tokens(State(ctx): State<Ctx>, Extension(access): Extension<Access>) -> Response {
    if let Some(r) = session_only(&access) {
        return r;
    }
    call(&ctx, IpcRequest::ApiTokens).await
}

#[derive(Deserialize)]
struct TokenForm {
    name: String,
    #[serde(default)]
    read_only: bool,
}

async fn add_token(State(ctx): State<Ctx>, Extension(access): Extension<Access>, Json(form): Json<TokenForm>) -> Response {
    if let Some(r) = session_only(&access) {
        return r;
    }
    call(&ctx, IpcRequest::CreateApiToken { name: form.name, read_only: form.read_only }).await
}

async fn remove_token(State(ctx): State<Ctx>, Extension(access): Extension<Access>, Path(id): Path<String>) -> Response {
    if let Some(r) = session_only(&access) {
        return r;
    }
    match revoke_token(&ctx.app, &id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(StatusCode::NOT_FOUND, &format!("{e:#}")),
    }
}

// ---------------------------------------------------------------- the rest

#[derive(Serialize)]
struct Info {
    version: &'static str,
    /// "desktop" or "server"
    mode: &'static str,
    /// "windows", "linux"…: what the daemon's computer can do (video card, Explorer tags).
    os: &'static str,
    folders: FolderNames,
}

async fn info(State(ctx): State<Ctx>) -> Json<Info> {
    Json(Info {
        version: env!("CARGO_PKG_VERSION"),
        mode: if ctx.app.is_server() { "server" } else { "desktop" },
        os: std::env::consts::OS,
        folders: ctx.app.settings().classifier.folders,
    })
}

/// An optional JSON body: empty is the default.
fn body_or_default<T: serde::de::DeserializeOwned + Default>(body: &Bytes) -> Result<T, Response> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|e| error(StatusCode::BAD_REQUEST, &format!("Неверный JSON: {e}")))
}

#[derive(Deserialize, Default)]
struct SyncBody {
    platform: Option<Platform>,
}

#[derive(Deserialize, Default)]
struct DownloadBody {
    component: Option<likes_core::model::Component>,
}

async fn download_components(State(ctx): State<Ctx>, body: Bytes) -> Response {
    match body_or_default::<DownloadBody>(&body) {
        Ok(DownloadBody { component }) => call(&ctx, IpcRequest::DownloadComponents { component }).await,
        Err(r) => r,
    }
}

async fn sync_now(State(ctx): State<Ctx>, body: Bytes) -> Response {
    match body_or_default::<SyncBody>(&body) {
        Ok(SyncBody { platform: Some(platform) }) => call(&ctx, IpcRequest::SyncPlatform { platform }).await,
        Ok(SyncBody { platform: None }) => call(&ctx, IpcRequest::SyncNow).await,
        Err(r) => r,
    }
}

#[derive(Deserialize, Default)]
struct LoginBody {
    link: Option<String>,
}

#[derive(Deserialize)]
struct TumblrStart {
    client_id: String,
}

#[derive(Deserialize)]
struct TumblrFinish {
    callback_url: String,
    client_secret: String,
}

fn tumblr_session(ctx: &Ctx, access: Access) -> Result<String, Response> {
    match access {
        Access::Session(id) if ctx.app.is_server() => Ok(id),
        _ => Err(error(StatusCode::FORBIDDEN, "Войдите на сервер Likes Sync по паролю")),
    }
}

async fn tumblr_start(
    State(ctx): State<Ctx>, Extension(access): Extension<Access>, Json(body): Json<TumblrStart>,
) -> Result<Response, Response> {
    let id = tumblr_session(&ctx, access)?;
    let key = body.client_id.trim();
    if key.is_empty() || key.len() > 512 {
        return Err(error(StatusCode::BAD_REQUEST, "Введите OAuth Consumer Key"));
    }
    let login = likes_providers::oauth::begin_tumblr_server(key)
        .map_err(|_| error(StatusCode::BAD_REQUEST, "Не удалось создать ссылку Tumblr"))?;
    let result = Json(json!({ "url": login.url })).into_response();
    let now = Instant::now();
    let mut pending = TUMBLR.lock().unwrap();
    pending.retain(|_, (until, _)| *until > now);
    pending.insert(id, (now + Duration::from_secs(600), login));
    Ok(result)
}

/// Consumes a valid callback before any network I/O, even if the exchange fails.
fn take_tumblr(pending: &mut HashMap<String, PendingTumblr>, id: &str, raw: &str) -> Result<(likes_providers::oauth::PendingLogin, String), &'static str> {
    let expired = "Попытка входа завершена или истекла. Начните заново";
    let (until, login) = pending.get(id).ok_or(expired)?;
    if *until <= Instant::now() {
        pending.remove(id);
        return Err(expired);
    }
    let code = likes_providers::oauth::tumblr_callback(login, raw)?;
    let (_, login) = pending.remove(id).ok_or(expired)?;
    Ok((login, code))
}

async fn tumblr_finish(
    State(ctx): State<Ctx>, Extension(access): Extension<Access>, Json(body): Json<TumblrFinish>,
) -> Result<StatusCode, Response> {
    let id = tumblr_session(&ctx, access)?;
    let secret = body.client_secret.trim();
    if secret.is_empty() || secret.len() > 512 {
        return Err(error(StatusCode::BAD_REQUEST, "Введите Secret Key"));
    }
    let (login, code) = take_tumblr(&mut TUMBLR.lock().unwrap(), &id, &body.callback_url).map_err(|msg| error(StatusCode::BAD_REQUEST, msg))?;
    let cred = likes_providers::oauth::exchange_code(&login, &code, Some(secret.to_owned())).await
        .map_err(|_| error(StatusCode::BAD_REQUEST, "Не удалось получить токен Tumblr. Проверьте ключи и начните заново"))?;
    if !session_valid(&ctx.app, &id) {
        return Err(error(StatusCode::UNAUTHORIZED, "Войдите снова"));
    }
    crate::accounts::finish(&ctx.app, Platform::Tumblr, likes_core::model::AuthMode::OAuth, cred).await
        .map_err(|_| error(StatusCode::BAD_GATEWAY, "Не удалось подключить Tumblr. Начните заново"))?;
    ctx.app.set_account_error(Platform::Tumblr, None);
    ctx.app.log(likes_ipc::LogLevel::Info, "Tumblr: вход выполнен".to_string());
    Ok(StatusCode::NO_CONTENT)
}

async fn start_login(State(ctx): State<Ctx>, Path(platform): Path<Platform>, body: Bytes) -> Response {
    match body_or_default::<LoginBody>(&body) {
        Ok(b) => call(&ctx, IpcRequest::StartLogin { platform, link: b.link }).await,
        Err(r) => r,
    }
}

#[derive(Deserialize)]
struct CookieBody {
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

async fn put_cookies(State(ctx): State<Ctx>, Path(platform): Path<Platform>, Json(b): Json<CookieBody>) -> Response {
    let mut cookies = b.cookie_header.as_deref().map(parse_cookie_header).unwrap_or_default();
    cookies.extend(b.cookies);
    call(&ctx, IpcRequest::SignInWithCookies { platform, cookies }).await
}

#[derive(Deserialize)]
struct AppPasswordBody {
    identifier: String,
    password: String,
}

async fn put_app_password(State(ctx): State<Ctx>, Path(platform): Path<Platform>, Json(b): Json<AppPasswordBody>) -> Response {
    call(&ctx, IpcRequest::SignInWithAppPassword { platform, identifier: b.identifier, password: b.password }).await
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<usize>,
}

async fn search(State(ctx): State<Ctx>, Json(mut q): Json<MediaQuery>) -> Response {
    q.limit = q.limit.clamp(1, 200);
    call(&ctx, IpcRequest::Search { query: q }).await
}

#[derive(Deserialize)]
struct TagsQuery {
    kind: Option<TagKind>,
    limit: Option<usize>,
}

async fn tags(State(ctx): State<Ctx>, Query(q): Query<TagsQuery>) -> Response {
    call(&ctx, IpcRequest::TopTags { kind: q.kind, limit: q.limit.unwrap_or(100) }).await
}

/// Keeps what only this computer may change: web access and autostart.
fn keep_local(ctx: &Ctx, mut s: Settings) -> Settings {
    let cur = ctx.app.settings();
    s.web = cur.web;
    s.autostart = cur.autostart;
    s
}

async fn put_settings(State(ctx): State<Ctx>, Json(s): Json<Settings>) -> Response {
    let settings = keep_local(&ctx, s);
    call(&ctx, IpcRequest::SetSettings { settings }).await
}

/// JSON Merge Patch (RFC 7396): objects merge, null removes, anything else replaces.
fn merge(target: &mut Value, patch: &Value) {
    let Value::Object(p) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Default::default());
    }
    let t = target.as_object_mut().expect("object");
    for (k, v) in p {
        if v.is_null() {
            t.remove(k);
        } else {
            merge(t.entry(k.clone()).or_insert(Value::Null), v);
        }
    }
}

async fn patch_settings(State(ctx): State<Ctx>, Json(patch): Json<Value>) -> Response {
    let mut cur = serde_json::to_value(ctx.app.settings()).unwrap_or_default();
    merge(&mut cur, &patch);
    match serde_json::from_value::<Settings>(cur) {
        Ok(s) => {
            let settings = keep_local(&ctx, s);
            call(&ctx, IpcRequest::SetSettings { settings }).await
        }
        Err(e) => error(StatusCode::BAD_REQUEST, &format!("Настройки: {e}")),
    }
}

async fn events(State(ctx): State<Ctx>, Extension(access): Extension<Access>) -> Response {
    let rx = ctx.app.events.subscribe();
    let first = Event::Status(ctx.app.status());
    let stream = event_stream(ctx.app.clone(), access, rx, first);
    // nginx: pass events on at once instead of buffering them
    ([("x-accel-buffering", "no")], Sse::new(stream).keep_alive(KeepAlive::default())).into_response()
}

fn event_stream(
    app: Arc<App>,
    access: Access,
    rx: tokio::sync::broadcast::Receiver<Event>,
    first: Event,
) -> impl Stream<Item = Result<SseEvent, Infallible>> + Send {
    use tokio::sync::broadcast::error::RecvError;
    futures::stream::unfold((rx, Some(first), app, access), |(mut rx, mut first, app, access)| async move {
        if let Some(e) = first.take() {
            return Some((Ok(sse_event(e)), (rx, None, app, access)));
        }
        loop {
            let next = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await;
            // signed out, new password or a revoked token: the stream ends
            if !still_valid(&app, &access) {
                return None;
            }
            match next {
                Ok(Ok(e)) => return Some((Ok(sse_event(e)), (rx, None, app, access))),
                Ok(Err(RecvError::Lagged(_))) | Err(_) => continue,
                Ok(Err(RecvError::Closed)) => return None,
            }
        }
    })
}

fn sse_event(e: Event) -> SseEvent {
    let e = match e {
        Event::MediaSaved(m) => Event::MediaSaved(for_client(m)),
        e => e,
    };
    let v = serde_json::to_value(&e).unwrap_or_default();
    let kind = v.get("type").and_then(Value::as_str).unwrap_or("event").to_string();
    let data = v.get("data").cloned().unwrap_or(Value::Null);
    SseEvent::default().event(kind).data(data.to_string())
}

async fn media_one(State(ctx): State<Ctx>, Path(id): Path<i64>) -> Response {
    let m = ctx.app.db.lock().unwrap().media_by_id(id);
    match m {
        Ok(Some(m)) => Json(for_client(m)).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "Нет такого файла"),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
    }
}

async fn show_copy(State(ctx): State<Ctx>, Path(id): Path<i64>) -> Response {
    match IpcHandler(ctx.app.clone()).handle(IpcRequest::ShowCopy { id }).await {
        IpcResponse::Media(mut m) if m.len() == 1 => Json(for_client(m.remove(0))).into_response(),
        r => reply(r),
    }
}

fn stored_path(ctx: &Ctx, id: i64) -> Option<PathBuf> {
    let m = ctx.app.db.lock().unwrap().media_by_id(id).ok().flatten()?;
    let p = PathBuf::from(m.path?);
    p.is_file().then_some(p)
}

async fn preview_file(State(ctx): State<Ctx>, Path((id, size)): Path<(i64, String)>) -> Response {
    let (Some(src), Some(size)) = (stored_path(&ctx, id), preview::Size::parse(&size)) else {
        return error(StatusCode::NOT_FOUND, "Нет такого файла");
    };
    let made = tokio::task::spawn_blocking(move || preview::make(&src, size).or_else(|_| Ok::<_, anyhow::Error>(src))).await;
    match made {
        Ok(Ok(p)) => send_file(p, true).await,
        _ => error(StatusCode::NOT_FOUND, "Нет такого файла"),
    }
}

async fn original_file(State(ctx): State<Ctx>, Path(id): Path<i64>) -> Response {
    match stored_path(&ctx, id) {
        Some(p) => send_file(p, false).await,
        None => error(StatusCode::NOT_FOUND, "Нет такого файла"),
    }
}

async fn send_file(p: PathBuf, cache: bool) -> Response {
    let Ok(bytes) = tokio::fs::read(&p).await else { return error(StatusCode::NOT_FOUND, "Нет такого файла") };
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    };
    let mut res = Response::new(Body::from(bytes));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(if cache { "private, max-age=86400" } else { "private, no-store" }));
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_tumblr_login_is_scoped_expiring_and_single_use() {
        let now = Instant::now();
        let mut pending = HashMap::new();
        let login = likes_providers::oauth::begin_tumblr_server("cid").unwrap();
        let url = format!("{}?code=ok&state={}", Platform::Tumblr.oauth_login().unwrap().redirect_uri, login.state);
        assert!(take_tumblr(&mut pending, "a", &url).is_err());
        pending.insert("a".to_string(), (now, login.clone()));
        assert!(take_tumblr(&mut pending, "a", &url).is_err());
        pending.insert("a".to_string(), (now + Duration::from_secs(60), login));
        assert!(take_tumblr(&mut pending, "b", &url).is_err());
        assert!(take_tumblr(&mut pending, "a", &format!("{url}wrong")).is_err());
        assert_eq!(take_tumblr(&mut pending, "a", &url).unwrap().1, "ok");
        assert!(take_tumblr(&mut pending, "a", &url).is_err());
    }

    fn local(lan: bool) -> Listen {
        let ip: IpAddr = if lan { [0, 0, 0, 0].into() } else { [127, 0, 0, 1].into() };
        Listen { addr: SocketAddr::new(ip, 8790), public: None, proxies: Vec::new() }
    }

    fn proxied() -> Listen {
        Listen {
            addr: ([127, 0, 0, 1], 8790).into(),
            public: Some(PublicUrl::parse("https://Likes.Example.com/").unwrap()),
            proxies: vec![IpNet::parse("127.0.0.0/8").unwrap(), IpNet::parse("::1").unwrap()],
        }
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn hosts() {
        assert!(host_allowed("127.0.0.1:8790", &local(false)));
        assert!(host_allowed("localhost:8790", &local(false)));
        assert!(host_allowed("[::1]:8790", &local(false)));
        assert!(!host_allowed("127.0.0.1:80", &local(false)));
        assert!(!host_allowed("evil.example:8790", &local(false)));
        assert!(!host_allowed("evil.example:8790", &local(true)));
        assert!(!host_allowed("192.168.1.5:8790", &local(false)));
        assert!(host_allowed("192.168.1.5:8790", &local(true)));
        assert!(!host_allowed("127.0.0.1", &local(false)));
        // behind a proxy: the public name, with or without the default port
        assert!(host_allowed("likes.example.com", &proxied()));
        assert!(host_allowed("likes.example.com:443", &proxied()));
        assert!(!host_allowed("other.example.com", &proxied()));
    }

    #[test]
    fn public_url() {
        let p = PublicUrl::parse("https://Likes.Example.com:443/path").unwrap();
        assert_eq!((p.https, p.authority.as_str(), p.url.as_str()), (true, "likes.example.com", "https://likes.example.com"));
        assert_eq!(PublicUrl::parse("http://10.0.0.2:8080").unwrap().authority, "10.0.0.2:8080");
        assert!(PublicUrl::parse("likes.example.com").is_err());
        assert!(PublicUrl::parse("https://").is_err());
    }

    #[test]
    fn networks() {
        let n = IpNet::parse("172.16.0.0/12").unwrap();
        assert!(n.contains("172.20.1.2".parse().unwrap()));
        assert!(!n.contains("172.32.0.1".parse().unwrap()));
        assert!(IpNet::parse("::1").unwrap().contains("::1".parse().unwrap()));
        assert!(IpNet::parse("127.0.0.0/8").unwrap().contains("::ffff:127.0.0.1".parse().unwrap()));
        assert!(IpNet::parse("0.0.0.0/0").unwrap().contains("8.8.8.8".parse().unwrap()));
        assert!(IpNet::parse("10.0.0.0/33").is_err());
        assert!(IpNet::parse("nope").is_err());
    }

    #[test]
    fn client_address() {
        let l = proxied();
        let proxy: IpAddr = "127.0.0.1".parse().unwrap();
        let stranger: IpAddr = "203.0.113.9".parse().unwrap();
        // from the proxy: the address it saw; a forged first entry is ignored
        let h = headers(&[("x-forwarded-for", "1.1.1.1, 198.51.100.7")]);
        assert_eq!(client_ip(&l, proxy, &h), "198.51.100.7".parse::<IpAddr>().unwrap());
        assert_eq!(client_ip(&l, proxy, &headers(&[("x-real-ip", "198.51.100.8")])), "198.51.100.8".parse::<IpAddr>().unwrap());
        // not from a trusted proxy: the header is not believed
        assert_eq!(client_ip(&l, stranger, &h), stranger);
        assert!(secure(&l, stranger, &HeaderMap::new()));
        let plain = local(false);
        assert!(!secure(&plain, proxy, &headers(&[("x-forwarded-proto", "https")])));
    }

    #[test]
    fn origins() {
        let l = proxied();
        assert!(origin_ok(&l, &HeaderMap::new()));
        assert!(origin_ok(&l, &headers(&[("origin", "https://likes.example.com"), ("host", "likes.example.com")])));
        assert!(origin_ok(&l, &headers(&[("origin", "http://127.0.0.1:8790"), ("host", "127.0.0.1:8790")])));
        assert!(!origin_ok(&l, &headers(&[("origin", "https://evil.example"), ("host", "likes.example.com")])));
        assert!(!origin_ok(&l, &headers(&[("origin", "null"), ("host", "likes.example.com")])));
    }

    #[test]
    fn cookie() {
        let h = headers(&[("cookie", "a=1; ls_session=abc; b=2")]);
        assert_eq!(session_of(&h), Some(session_hash("abc")));
        let c = parse_cookie_header("Cookie: auth_token=abc; ct0=def ; empty=");
        assert_eq!(c.get("auth_token").map(String::as_str), Some("abc"));
        assert_eq!(c.get("ct0").map(String::as_str), Some("def"));
    }

    #[test]
    fn merge_patch() {
        let mut v = json!({ "a": 1, "b": { "c": 2, "d": 3 } });
        merge(&mut v, &json!({ "b": { "c": null, "e": 4 }, "f": [1] }));
        assert_eq!(v, json!({ "a": 1, "b": { "d": 3, "e": 4 }, "f": [1] }));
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
