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
//!
//! `guard` and `auth` stand in front of every request; `api`, `events` and `files`
//! only see the ones that passed.

mod api;
mod auth;
mod config;
mod events;
mod files;
mod guard;

use likes_core::t;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde_json::json;
use tokio::sync::oneshot;

use crate::app::App;
use config::{Listen, wanted};

pub use auth::{
    TOKEN_PREFIX, create_token, hash_password, list_tokens, new_token, revoke_token, set_password,
    token_info,
};
pub use config::{ENV_LISTEN, ENV_PUBLIC_URL, ENV_TRUSTED_PROXIES, IpNet, PublicUrl, ServerConfig};
pub(crate) use guard::language_of;

struct Running {
    listen: Listen,
    stop: oneshot::Sender<()>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

#[derive(Clone)]
struct Ctx {
    app: Arc<App>,
    listen: Listen,
    files: PathBuf,
}

/// Starts, restarts or stops the server to match the settings.
pub fn apply(app: &Arc<App>) {
    let want = wanted(app);
    let password_set = auth::auth_of(app).password_hash.is_some();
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
        status.error = Some(t!(error.set_password).into());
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
                    let router =
                        make_router(ctx).into_make_service_with_connect_info::<SocketAddr>();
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
                status.error = Some(t!(error.port_unavailable, port = addr.port()));
            }
        }
    }
    drop(running);
    app.update_status(|s| s.web = status);
}

/// The browser client, next to the executable.
fn web_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("web")))
        .unwrap_or_else(|| PathBuf::from("web"))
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

/// The routes for `app`, as the running server has them (tests).
pub fn router(app: &Arc<App>, files: PathBuf) -> Router {
    let listen = wanted(app).unwrap_or(Listen {
        addr: ([127, 0, 0, 1], 8790).into(),
        public: None,
        proxies: Vec::new(),
    });
    make_router(Ctx { app: app.clone(), listen, files })
}

fn make_router(ctx: Ctx) -> Router {
    let files = tower_http::services::ServeDir::new(&ctx.files)
        .append_index_html_on_directories(true)
        .precompressed_gzip()
        .precompressed_br();
    // the sign-in page is plain HTML (crates/web/static/login), open to everyone
    let login_files =
        tower_http::services::ServeDir::new(&ctx.files).append_index_html_on_directories(false);
    let login = || get(|State(ctx): State<Ctx>| files::page(ctx, "login/index.html"));
    let index = || get(|State(ctx): State<Ctx>| files::page(ctx, "index.html"));
    let protected = Router::new()
        .nest("/api/v1", api::routes())
        .route(
            "/api/{*rest}",
            any(|| async { error(StatusCode::NOT_FOUND, t!(error.no_such_api)) }),
        )
        .route("/", index())
        .route("/index.html", index())
        .fallback_service(files)
        .layer(middleware::from_fn_with_state(ctx.clone(), auth::require_auth));
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/v1/auth/login", post(auth::login))
        .route("/login", login())
        .route("/login/", login())
        .route("/login/index.html", login())
        .route_service("/login/{*rest}", login_files)
        .merge(protected)
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(middleware::from_fn(guard::language))
        .layer(middleware::from_fn_with_state(ctx.clone(), guard::guard))
        .with_state(ctx)
}

fn error(code: StatusCode, message: &str) -> Response {
    (code, Json(json!({ "error": message }))).into_response()
}
