//! Starting a sync and the download of the models.

use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use likes_core::model::Platform;
use likes_ipc::Request as IpcRequest;
use serde::Deserialize;

use super::{body_or_default, call};
use crate::web::Ctx;

#[derive(Deserialize, Default)]
struct SyncBody {
    platform: Option<Platform>,
}

pub(super) async fn sync_now(State(ctx): State<Ctx>, body: Bytes) -> Response {
    match body_or_default::<SyncBody>(&body) {
        Ok(SyncBody { platform: Some(platform) }) => {
            call(&ctx, IpcRequest::SyncPlatform { platform }).await
        }
        Ok(SyncBody { platform: None }) => call(&ctx, IpcRequest::SyncNow).await,
        Err(r) => r,
    }
}

#[derive(Deserialize, Default)]
struct DownloadBody {
    component: Option<likes_core::model::Component>,
}

pub(super) async fn download_components(State(ctx): State<Ctx>, body: Bytes) -> Response {
    match body_or_default::<DownloadBody>(&body) {
        Ok(DownloadBody { component }) => {
            call(&ctx, IpcRequest::DownloadComponents { component }).await
        }
        Err(r) => r,
    }
}
