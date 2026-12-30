//! Searching the library and showing its files.

use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use likes_core::model::{MediaQuery, Platform, TagKind};
use likes_core::t;
use likes_ipc::{Handler, Request as IpcRequest, Response as IpcResponse};
use serde::Deserialize;

use super::{call, for_client, reply};
use crate::handler::IpcHandler;
use crate::web::auth::{Access, session_only};
use crate::web::{Ctx, error};

pub(super) async fn search(State(ctx): State<Ctx>, Json(mut q): Json<MediaQuery>) -> Response {
    q.limit = q.limit.clamp(1, 200);
    call(&ctx, IpcRequest::Search { query: q }).await
}

#[derive(Deserialize)]
pub(super) struct MoveFolder {
    old: String,
    new: String,
}

/// Not with a token: it decides which files of this computer the library shows.
pub(super) async fn move_folder(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(MoveFolder { old, new }): Json<MoveFolder>,
) -> Response {
    if let Some(refused) = session_only(&access) {
        return refused;
    }
    call(&ctx, IpcRequest::MoveFolder { old, new }).await
}

#[derive(Deserialize)]
pub(super) struct ServiceFolder {
    platform: Option<Platform>,
    path: Option<String>,
    #[serde(default)]
    move_files: bool,
}

/// Not with a token, like the other two below: they decide where files of this computer go.
pub(super) async fn plan_folder(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(ServiceFolder { platform, path, .. }): Json<ServiceFolder>,
) -> Response {
    if let Some(refused) = session_only(&access) {
        return refused;
    }
    call(&ctx, IpcRequest::PlanFolder { platform, path }).await
}

pub(super) async fn set_folder(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(ServiceFolder { platform, path, move_files }): Json<ServiceFolder>,
) -> Response {
    if let Some(refused) = session_only(&access) {
        return refused;
    }
    call(&ctx, IpcRequest::SetFolder { platform, path, move_files }).await
}

#[derive(Deserialize)]
pub(super) struct MoveFiles {
    platform: Option<Platform>,
}

pub(super) async fn move_files(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(MoveFiles { platform }): Json<MoveFiles>,
) -> Response {
    if let Some(refused) = session_only(&access) {
        return refused;
    }
    call(&ctx, IpcRequest::MoveFiles { platform }).await
}

#[derive(Deserialize)]
pub(super) struct TagsQuery {
    kind: Option<TagKind>,
    limit: Option<usize>,
}

pub(super) async fn tags(State(ctx): State<Ctx>, Query(q): Query<TagsQuery>) -> Response {
    call(&ctx, IpcRequest::TopTags { kind: q.kind, limit: q.limit.unwrap_or(100) }).await
}

pub(super) async fn media_one(State(ctx): State<Ctx>, Path(id): Path<i64>) -> Response {
    match ctx.app.read_db(move |db| db.media_by_id(id)).await {
        Ok(Some(m)) => Json(for_client(m)).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, t!(error.no_such_file)),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
    }
}

pub(super) async fn show_copy(State(ctx): State<Ctx>, Path(id): Path<i64>) -> Response {
    match IpcHandler(ctx.app.clone()).handle(IpcRequest::ShowCopy { id }).await {
        IpcResponse::Media(mut m) if m.len() == 1 => Json(for_client(m.remove(0))).into_response(),
        r => reply(r),
    }
}
