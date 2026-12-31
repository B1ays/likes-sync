//! /api/v1: requests go through the same handler as the window's IPC.

pub(super) mod accounts;
mod library;
mod local;
mod plugins;
mod settings;
mod sync;
mod updates;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use likes_core::config::FolderNames;
use likes_core::model::{MediaRecord, Platform, SearchResult};
use likes_core::t;
use likes_ipc::{Handler, Request as IpcRequest, Response as IpcResponse};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, auth, error, events, files};
use crate::handler::IpcHandler;

pub(super) fn routes() -> Router<Ctx> {
    Router::new()
        .merge(plugins::routes())
        .route("/auth/session", get(auth::session_info))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/password", post(auth::change_password))
        .route("/tokens", get(auth::tokens).post(auth::add_token))
        .route("/tokens/{id}", delete(auth::remove_token))
        .route("/info", get(info))
        .route(
            "/status",
            get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::Status).await }),
        )
        .route("/events", get(events::events))
        .route("/sync", post(sync::sync_now))
        .route(
            "/sync/cancel",
            post(|State(c): State<Ctx>| async move { call(&c, IpcRequest::CancelSync).await }),
        )
        .route(
            "/sources",
            get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::Sources).await }),
        )
        .route(
            "/sources/{platform}",
            delete(|State(c): State<Ctx>, Path(platform): Path<Platform>| async move {
                call(&c, IpcRequest::Logout { platform }).await
            }),
        )
        .route("/sources/{platform}/oauth/start", post(accounts::oauth_start))
        .route("/sources/{platform}/oauth/finish", post(accounts::oauth_finish))
        .route("/sources/{platform}/login", post(accounts::start_login))
        .route("/sources/{platform}/cookies", put(accounts::put_cookies))
        .route("/sources/{platform}/app-password", put(accounts::put_app_password))
        .route(
            "/stats",
            get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::Stats).await }),
        )
        .route(
            "/runs",
            get(|State(c): State<Ctx>, Query(q): Query<LimitQuery>| async move {
                call(&c, IpcRequest::RecentRuns { limit: q.limit.unwrap_or(20) }).await
            }),
        )
        .route(
            "/media/recent",
            get(|State(c): State<Ctx>, Query(q): Query<LimitQuery>| async move {
                call(&c, IpcRequest::RecentMedia { limit: q.limit.unwrap_or(50) }).await
            }),
        )
        .route(
            "/media/retry-failed",
            post(|State(c): State<Ctx>| async move { call(&c, IpcRequest::RetryFailed).await }),
        )
        .route("/media/{id}", get(library::media_one))
        .route("/media/{id}/show", post(library::show_copy))
        .route(
            "/media/{id}/separate",
            post(|State(c): State<Ctx>, Path(id): Path<i64>| async move {
                call(&c, IpcRequest::SeparateCopies { id }).await
            }),
        )
        .route("/media/{id}/preview/{size}", get(files::preview_file))
        .route("/media/{id}/file", get(files::original_file))
        .route("/components/download", post(sync::download_components))
        .route(
            "/library/reclassify",
            post(|State(c): State<Ctx>| async move { call(&c, IpcRequest::Reclassify).await }),
        )
        .route(
            "/library/reclassify/cancel",
            post(|State(c): State<Ctx>| async move { call(&c, IpcRequest::CancelSorting).await }),
        )
        .route("/library/folders/move", post(library::move_folder))
        .route("/library/folders/plan", post(library::plan_folder))
        .route("/library/folders/set", post(library::set_folder))
        .route("/library/files/move", post(library::move_files))
        .route(
            "/library/files/move/cancel",
            post(|State(c): State<Ctx>| async move { call(&c, IpcRequest::CancelMoving).await }),
        )
        .merge(local::routes())
        .merge(updates::routes())
        .route("/search", post(library::search))
        .route("/tags", get(library::tags))
        .route(
            "/settings",
            get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::GetSettings).await })
                .put(settings::put_settings)
                .patch(settings::patch_settings),
        )
}

/// Runs a request through the IPC handler, so both offer the same operations.
pub(super) async fn call(ctx: &Ctx, req: IpcRequest) -> Response {
    reply(IpcHandler(ctx.app.clone()).handle(req).await)
}

fn reply(r: IpcResponse) -> Response {
    match r {
        IpcResponse::Ok => StatusCode::NO_CONTENT.into_response(),
        IpcResponse::Error { message } => error(StatusCode::BAD_REQUEST, &message),
        IpcResponse::Pong { version } => Json(json!({ "version": version })).into_response(),
        IpcResponse::Status(s) => Json(s).into_response(),
        IpcResponse::Sources(a) => Json(a).into_response(),
        IpcResponse::Stats(s) => Json(s).into_response(),
        IpcResponse::FolderPlan(p) => Json(p).into_response(),
        IpcResponse::LocalFolders(l) => Json(l).into_response(),
        IpcResponse::LocalPlan(p) => Json(p).into_response(),
        IpcResponse::Media(m) => {
            Json(m.into_iter().map(for_client).collect::<Vec<_>>()).into_response()
        }
        IpcResponse::Runs(r) => Json(r).into_response(),
        IpcResponse::Settings(s) => Json(s).into_response(),
        IpcResponse::Search(r) => Json(SearchResult {
            total: r.total,
            items: r.items.into_iter().map(for_client).collect(),
            similar: r.similar,
            suggested: r.suggested,
        })
        .into_response(),
        IpcResponse::Tags(t) => Json(t).into_response(),
        IpcResponse::ReleaseNotes(n) => Json(n).into_response(),
        IpcResponse::Plugins(p) => Json(p).into_response(),
        IpcResponse::PluginCheck(p) => Json(p).into_response(),
        IpcResponse::ApiTokens(t) => Json(t).into_response(),
        IpcResponse::ApiTokenCreated { token, info } => {
            (StatusCode::CREATED, Json(json!({ "token": token, "info": info }))).into_response()
        }
        IpcResponse::Browsers(_) | IpcResponse::BrowserOAuth { .. } | IpcResponse::Event(_) => {
            error(StatusCode::INTERNAL_SERVER_ERROR, "unexpected answer")
        }
    }
}

/// What a client sees of a file: its name, not where it is on this computer.
pub(super) fn for_client(mut m: MediaRecord) -> MediaRecord {
    m.path = m.path.as_deref().map(|p| p.rsplit(['/', '\\']).next().unwrap_or("").to_string());
    m.variants = m.variants.into_iter().map(for_client).collect();
    m
}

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
    serde_json::from_slice(body)
        .map_err(|e| error(StatusCode::BAD_REQUEST, &t!(error.bad_json, e = e)))
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<usize>,
}
