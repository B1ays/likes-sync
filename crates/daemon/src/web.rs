//! Experimental: the library in a browser.
//!
//! Off by default. Listens on 127.0.0.1, or on every interface when the home
//! network option is on. Everything but the sign-in page needs a session,
//! given for the password set in the window (an Argon2 hash in secrets.bin).
//! Only read-only library calls are exposed; files are looked up by id in the
//! database, never by a path from the browser.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng};
use argon2::Argon2;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use likes_core::config::{FolderNames, WebSettings};
use likes_core::model::{MediaQuery, MediaRecord, SearchResult, TagKind};
use likes_core::preview;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::app::App;

const COOKIE: &str = "ls_session";
const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 3600);
/// Failed sign-ins from one address before it has to wait.
const MAX_FAILURES: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(60);

struct Running {
    settings: WebSettings,
    stop: oneshot::Sender<()>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

#[derive(Clone)]
struct Ctx {
    app: Arc<App>,
    port: u16,
    lan: bool,
    sessions: Arc<Mutex<HashMap<String, Instant>>>,
    failures: Arc<Mutex<HashMap<IpAddr, (u32, Instant)>>>,
    files: PathBuf,
}

/// Starts, restarts or stops the server to match the settings.
pub fn apply(app: &Arc<App>) {
    let want = app.settings().web;
    let password_set = app.secrets.web_password_hash().ok().flatten().is_some();
    let mut running = RUNNING.lock().unwrap();
    let should_run = want.enabled && password_set;
    if let Some(r) = running.as_ref()
        && should_run
        && r.settings == want
    {
        return;
    }
    if let Some(r) = running.take() {
        let _ = r.stop.send(());
    }
    let mut status = likes_core::model::WebStatus { password_set, ..Default::default() };
    if want.enabled && !password_set {
        status.error = Some("Задайте пароль".into());
    }
    if should_run {
        let ip: IpAddr = if want.lan { [0, 0, 0, 0].into() } else { [127, 0, 0, 1].into() };
        let addr = SocketAddr::new(ip, want.port);
        match std::net::TcpListener::bind(addr).and_then(|l| {
            l.set_nonblocking(true)?;
            tokio::net::TcpListener::from_std(l)
        }) {
            Ok(listener) => {
                let (stop, stopped) = oneshot::channel();
                let ctx = Ctx {
                    app: app.clone(),
                    port: want.port,
                    lan: want.lan,
                    sessions: Default::default(),
                    failures: Default::default(),
                    files: web_dir(),
                };
                tokio::spawn(async move {
                    let router = router(ctx).into_make_service_with_connect_info::<SocketAddr>();
                    let served = axum::serve(listener, router).with_graceful_shutdown(async {
                        let _ = stopped.await;
                    });
                    if let Err(e) = served.await {
                        tracing::error!("web server stopped: {e}");
                    }
                });
                status.running = true;
                status.urls = urls(&want);
                tracing::info!("library in a browser: {}", status.urls.join(", "));
                *running = Some(Running { settings: want, stop });
            }
            Err(e) => {
                tracing::error!("web server: bind {addr}: {e}");
                status.error = Some(format!("Порт {} занят или недоступен", want.port));
            }
        }
    }
    drop(running);
    app.update_status(|s| s.web = status);
}

/// Sets or removes the password. Everyone signed in has to sign in again.
pub fn set_password(app: &Arc<App>, password: Option<String>) -> anyhow::Result<()> {
    let hash = match password {
        Some(p) => {
            anyhow::ensure!(p.chars().count() >= 8, "Пароль должен быть не короче 8 символов");
            let salt = SaltString::generate(&mut OsRng);
            Some(Argon2::default().hash_password(p.as_bytes(), &salt).map_err(|e| anyhow::anyhow!("hash: {e}"))?.to_string())
        }
        None => None,
    };
    app.secrets.set_web_password_hash(hash)?;
    // a running server keeps its sessions in memory: restart it
    if let Some(r) = RUNNING.lock().unwrap().take() {
        let _ = r.stop.send(());
    }
    apply(app);
    Ok(())
}

/// The browser client, next to the daemon executable.
fn web_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("web"))).unwrap_or_else(|| PathBuf::from("web"))
}

fn urls(w: &WebSettings) -> Vec<String> {
    let mut out = vec![format!("http://127.0.0.1:{}", w.port)];
    if w.lan
        && let Some(ip) = lan_ip()
    {
        out.push(format!("http://{ip}:{}", w.port));
    }
    out
}

/// The address other devices on the home network reach this computer at.
/// (Connecting a UDP socket sends nothing; it only picks the outgoing interface.)
fn lan_ip() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.168.0.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

fn router(ctx: Ctx) -> Router {
    let files = tower_http::services::ServeDir::new(&ctx.files).append_index_html_on_directories(true);
    // the sign-in page is plain HTML (crates/web/static/login), open to everyone
    let login_page = tower_http::services::ServeDir::new(ctx.files.join("login")).append_index_html_on_directories(true);
    let api = Router::new()
        .route("/api/session", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/logout", post(logout))
        .route("/api/info", get(info))
        .route("/api/search", post(search))
        .route("/api/tags", get(tags))
        .route("/api/preview/{id}/{size}", get(preview_file))
        .route("/api/file/{id}", get(original_file))
        .fallback_service(files)
        .layer(middleware::from_fn_with_state(ctx.clone(), require_session));
    Router::new()
        .nest_service("/login", login_page)
        .route("/api/login", post(login))
        .merge(api)
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(middleware::from_fn_with_state(ctx.clone(), guard))
        .with_state(ctx)
}

/// Rejects requests for other host names (DNS rebinding) and adds safety headers.
async fn guard(State(ctx): State<Ctx>, req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if !host_allowed(host, ctx.port, ctx.lan) {
        return (StatusCode::MISDIRECTED_REQUEST, "unknown host").into_response();
    }
    let api = req.uri().path().starts_with("/api/");
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; frame-ancestors 'none'; form-action 'self'"),
    );
    if api {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

fn host_allowed(host: &str, port: u16, lan: bool) -> bool {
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

fn session_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.to_string())
}

fn signed_in(ctx: &Ctx, headers: &HeaderMap) -> bool {
    let Some(token) = session_of(headers) else { return false };
    let mut sessions = ctx.sessions.lock().unwrap();
    let now = Instant::now();
    sessions.retain(|_, until| *until > now);
    sessions.contains_key(&token)
}

async fn require_session(State(ctx): State<Ctx>, req: Request, next: Next) -> Response {
    if signed_in(&ctx, req.headers()) {
        return next.run(req).await;
    }
    if req.uri().path().starts_with("/api/") {
        StatusCode::UNAUTHORIZED.into_response()
    } else {
        Redirect::to("/login/").into_response()
    }
}

#[derive(Deserialize)]
struct LoginForm {
    password: String,
}

async fn login(State(ctx): State<Ctx>, ConnectInfo(peer): ConnectInfo<SocketAddr>, Json(form): Json<LoginForm>) -> Response {
    let ip = peer.ip();
    {
        let f = ctx.failures.lock().unwrap();
        if let Some((n, at)) = f.get(&ip)
            && *n >= MAX_FAILURES
            && at.elapsed() < LOCKOUT
        {
            return (StatusCode::TOO_MANY_REQUESTS, "Слишком много попыток. Подождите минуту.").into_response();
        }
    }
    let hash = ctx.app.secrets.web_password_hash().ok().flatten();
    let ok = tokio::task::spawn_blocking(move || {
        let Some(hash) = hash else { return false };
        let Ok(parsed) = PasswordHash::new(&hash) else { return false };
        Argon2::default().verify_password(form.password.as_bytes(), &parsed).is_ok()
    })
    .await
    .unwrap_or(false);
    if !ok {
        let mut f = ctx.failures.lock().unwrap();
        let e = f.entry(ip).or_insert((0, Instant::now()));
        if e.1.elapsed() >= LOCKOUT {
            *e = (0, Instant::now());
        }
        e.0 += 1;
        e.1 = Instant::now();
        tracing::warn!("web: wrong password from {ip}");
        return (StatusCode::UNAUTHORIZED, "Неверный пароль").into_response();
    }
    ctx.failures.lock().unwrap().remove(&ip);
    let token: String = (0..32).map(|_| format!("{:02x}", rand::random::<u8>())).collect();
    ctx.sessions.lock().unwrap().insert(token.clone(), Instant::now() + SESSION_TTL);
    let cookie = format!("{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}", SESSION_TTL.as_secs());
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).expect("ascii"));
    res
}

async fn logout(State(ctx): State<Ctx>, headers: HeaderMap) -> Response {
    if let Some(t) = session_of(&headers) {
        ctx.sessions.lock().unwrap().remove(&t);
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_static("ls_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"));
    res
}

#[derive(Serialize)]
struct Info {
    folders: FolderNames,
}

async fn info(State(ctx): State<Ctx>) -> Json<Info> {
    Json(Info { folders: ctx.app.settings().classifier.folders })
}

/// What the browser sees of a file: no paths on this computer.
fn for_browser(mut m: MediaRecord) -> MediaRecord {
    m.path = m.path.as_deref().map(|p| p.rsplit(['/', '\\']).next().unwrap_or("").to_string());
    m
}

async fn search(State(ctx): State<Ctx>, Json(mut q): Json<MediaQuery>) -> Response {
    q.limit = q.limit.clamp(1, 200);
    let r = ctx.app.db.lock().unwrap().search(&q);
    match r {
        Ok(r) => Json(SearchResult { total: r.total, items: r.items.into_iter().map(for_browser).collect() }).into_response(),
        Err(e) => {
            tracing::error!("web search: {e:#}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[derive(Deserialize)]
struct TagsQuery {
    kind: TagKind,
    limit: usize,
}

async fn tags(State(ctx): State<Ctx>, Query(q): Query<TagsQuery>) -> Response {
    let r = ctx.app.db.lock().unwrap().top_tags(Some(q.kind), q.limit.min(20_000));
    match r {
        Ok(t) => Json(t).into_response(),
        Err(e) => {
            tracing::error!("web tags: {e:#}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn stored_path(ctx: &Ctx, id: i64) -> Option<PathBuf> {
    let m = ctx.app.db.lock().unwrap().media_by_id(id).ok().flatten()?;
    let p = PathBuf::from(m.path?);
    p.is_file().then_some(p)
}

async fn preview_file(State(ctx): State<Ctx>, Path((id, size)): Path<(i64, String)>) -> Response {
    let (Some(src), Some(size)) = (stored_path(&ctx, id), preview::Size::parse(&size)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let made = tokio::task::spawn_blocking(move || preview::make(&src, size).or_else(|_| Ok::<_, anyhow::Error>(src))).await;
    match made {
        Ok(Ok(p)) => send_file(p, true).await,
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn original_file(State(ctx): State<Ctx>, Path(id): Path<i64>) -> Response {
    match stored_path(&ctx, id) {
        Some(p) => send_file(p, false).await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn send_file(p: PathBuf, cache: bool) -> Response {
    let Ok(bytes) = tokio::fs::read(&p).await else { return StatusCode::NOT_FOUND.into_response() };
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
    fn hosts() {
        assert!(host_allowed("127.0.0.1:8790", 8790, false));
        assert!(host_allowed("localhost:8790", 8790, false));
        assert!(host_allowed("[::1]:8790", 8790, false));
        assert!(!host_allowed("127.0.0.1:80", 8790, false));
        assert!(!host_allowed("evil.example:8790", 8790, false));
        assert!(!host_allowed("evil.example:8790", 8790, true));
        assert!(!host_allowed("192.168.1.5:8790", 8790, false));
        assert!(host_allowed("192.168.1.5:8790", 8790, true));
        assert!(!host_allowed("127.0.0.1", 8790, false));
    }

    #[test]
    fn cookie() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("a=1; ls_session=abc; b=2"));
        assert_eq!(session_of(&h).as_deref(), Some("abc"));
    }
}
