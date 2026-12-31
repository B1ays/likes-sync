//! New versions of the program. Installing one needs a sign-in with the password, not a
//! token, like everything that changes what runs on the computer.

use axum::Router;
use axum::extract::{Extension, State};
use axum::routing::{get, post};
use likes_ipc::Request as IpcRequest;

use super::call;
use crate::web::Ctx;
use crate::web::auth::{Access, session_only};

pub(super) fn routes() -> Router<Ctx> {
    let anyone =
        |request: IpcRequest| post(|State(c): State<Ctx>| async move { call(&c, request).await });
    let session = |request: IpcRequest| {
        post(|State(c): State<Ctx>, Extension(access): Extension<Access>| async move {
            match session_only(&access) {
                Some(refused) => refused,
                None => call(&c, request).await,
            }
        })
    };
    Router::new()
        .route(
            "/updates/notes",
            get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::ReleaseNotes).await }),
        )
        .route("/updates/check", anyone(IpcRequest::CheckUpdates))
        .route("/updates/hide", anyone(IpcRequest::HideUpdate))
        .route("/updates/install", session(IpcRequest::InstallUpdate))
        .route("/updates/cancel", session(IpcRequest::CancelUpdate))
}
