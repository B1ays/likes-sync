//! The user's own folders. Changing them takes a session, not a token: they decide which
//! files of this computer can be seen.

use axum::extract::{Extension, Path, State};
use axum::response::Response;
use axum::routing::{delete, post, put};
use axum::{Json, Router};
use likes_ipc::Request as IpcRequest;
use serde::Deserialize;

use super::call;
use crate::web::Ctx;
use crate::web::auth::{Access, session_only};

pub(super) fn routes() -> Router<Ctx> {
    Router::new()
        .route("/local/folders", post(add).get(list))
        .route("/local/folders/plan", post(plan))
        .route("/local/folders/{id}", delete(remove))
        .route("/local/folders/{id}/skipped", put(skip))
        .route("/local/folders/{id}/path", put(relocate))
}

async fn list(State(ctx): State<Ctx>) -> Response {
    call(&ctx, IpcRequest::LocalFolders).await
}

/// Carries out the request of a signed-in browser.
async fn change(ctx: &Ctx, access: &Access, req: IpcRequest) -> Response {
    match session_only(access) {
        Some(refused) => refused,
        None => call(ctx, req).await,
    }
}

#[derive(Deserialize)]
struct Folder {
    path: String,
    #[serde(default)]
    skipped: Vec<String>,
}

async fn plan(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(Folder { path, .. }): Json<Folder>,
) -> Response {
    change(&ctx, &access, IpcRequest::PlanLocalFolder { path }).await
}

async fn add(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(Folder { path, skipped }): Json<Folder>,
) -> Response {
    change(&ctx, &access, IpcRequest::AddLocalFolder { path, skipped }).await
}

#[derive(Deserialize)]
struct Skipped {
    skipped: Vec<String>,
}

async fn skip(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    Json(Skipped { skipped }): Json<Skipped>,
) -> Response {
    change(&ctx, &access, IpcRequest::SetLocalSkipped { id, skipped }).await
}

async fn relocate(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    Json(Folder { path, .. }): Json<Folder>,
) -> Response {
    change(&ctx, &access, IpcRequest::MoveLocalFolder { id, path }).await
}

async fn remove(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> Response {
    change(&ctx, &access, IpcRequest::RemoveLocalFolder { id }).await
}
