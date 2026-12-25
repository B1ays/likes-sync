//! Plugins. They run in the program, so changing them needs a sign-in with the password,
//! not a token.

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{DefaultBodyLimit, Extension, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use likes_core::model::Platform;
use likes_core::protocol::Package;
use likes_core::t;
use likes_ipc::Request as IpcRequest;
use serde::Deserialize;

use super::call;
use crate::web::auth::{Access, session_only};
use crate::web::{Ctx, error};

pub(super) fn routes() -> Router<Ctx> {
    Router::new()
        .route(
            "/plugins",
            get(|State(c): State<Ctx>| async move { call(&c, IpcRequest::Plugins).await })
                .post(install),
        )
        .route("/plugins/check", post(check))
        .route("/plugins/{name}", patch(switch).delete(remove))
        .route("/plugins/removed/{platform}/hide", post(hide))
        .layer(DefaultBodyLimit::max(Package::MAX))
}

fn package(body: Result<Bytes, BytesRejection>) -> Result<Package, Response> {
    match body {
        Ok(bytes) => Ok(Package(bytes.into())),
        Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            Err(error(e.status(), &t!(error.plugin_too_large, mb = Package::MAX >> 20)))
        }
        Err(e) => Err(error(e.status(), &e.body_text())),
    }
}

async fn check(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(refused) = session_only(&access) {
        return refused;
    }
    match package(body) {
        Ok(package) => call(&ctx, IpcRequest::CheckPlugin { package }).await,
        Err(refused) => refused,
    }
}

async fn install(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    if let Some(refused) = session_only(&access) {
        return refused;
    }
    match package(body) {
        Ok(package) => call(&ctx, IpcRequest::InstallPlugin { package }).await,
        Err(refused) => refused,
    }
}

#[derive(Deserialize)]
struct Switch {
    enabled: bool,
}

async fn switch(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Path(name): Path<String>,
    Json(Switch { enabled }): Json<Switch>,
) -> Response {
    if let Some(refused) = session_only(&access) {
        return refused;
    }
    call(&ctx, IpcRequest::SetPluginEnabled { name, enabled }).await
}

async fn remove(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Path(name): Path<String>,
) -> Response {
    if let Some(refused) = session_only(&access) {
        return refused;
    }
    call(&ctx, IpcRequest::RemovePlugin { name }).await
}

async fn hide(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Path(platform): Path<Platform>,
) -> Response {
    if let Some(refused) = session_only(&access) {
        return refused;
    }
    call(&ctx, IpcRequest::HideRemovedPlugin { platform }).await
}
