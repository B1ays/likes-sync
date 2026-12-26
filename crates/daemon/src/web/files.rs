//! Pictures by their id in the database: previews and originals.

use likes_core::t;
use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use likes_core::i18n;
use likes_core::preview;

use super::{Ctx, error};

async fn stored_path(ctx: &Ctx, id: i64) -> Option<PathBuf> {
    let m = ctx.app.read_db(move |db| db.media_by_id(id)).await.ok().flatten()?;
    let p = PathBuf::from(m.path?);
    p.is_file().then_some(p)
}

pub(super) async fn preview_file(
    State(ctx): State<Ctx>,
    Path((id, size)): Path<(i64, String)>,
) -> Response {
    let (Some(src), Some(size)) = (stored_path(&ctx, id).await, preview::Size::parse(&size)) else {
        return error(StatusCode::NOT_FOUND, t!(error.no_such_file));
    };
    let made = tokio::task::spawn_blocking(move || {
        preview::make(&src, size).or_else(|_| Ok::<_, anyhow::Error>(src))
    })
    .await;
    match made {
        Ok(Ok(p)) => send_file(p, true).await,
        _ => error(StatusCode::NOT_FOUND, t!(error.no_such_file)),
    }
}

pub(super) async fn original_file(State(ctx): State<Ctx>, Path(id): Path<i64>) -> Response {
    match stored_path(&ctx, id).await {
        Some(p) => send_file(p, false).await,
        None => error(StatusCode::NOT_FOUND, t!(error.no_such_file)),
    }
}

/// An HTML page of the browser client with the texts in the language of the browser.
pub(super) async fn page(ctx: Ctx, name: &'static str) -> Response {
    let Ok(html) = tokio::fs::read_to_string(ctx.files.join(name)).await else {
        return error(StatusCode::NOT_FOUND, t!(error.no_such_file));
    };
    let headers = [(header::CACHE_CONTROL, "no-cache"), (header::VARY, "accept-language")];
    (headers, Html(i18n::fill_page(&html))).into_response()
}

async fn send_file(p: PathBuf, cache: bool) -> Response {
    let Ok(bytes) = tokio::fs::read(&p).await else {
        return error(StatusCode::NOT_FOUND, t!(error.no_such_file));
    };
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
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if cache {
            "private, max-age=86400"
        } else {
            "private, no-store"
        }),
    );
    res
}
