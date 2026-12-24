//! The daemon's events as Server-Sent Events.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Extension, State};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures::Stream;
use likes_ipc::Event;
use serde_json::Value;

use super::Ctx;
use super::api::for_client;
use super::auth::{Access, still_valid};
use crate::app::App;

pub(super) async fn events(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
) -> Response {
    let rx = ctx.app.events.subscribe();
    let first = Event::Status(ctx.app.status());
    let stream = event_stream(ctx.app.clone(), access, rx, first);
    // nginx: pass events on at once instead of buffering them
    ([("x-accel-buffering", "no")], Sse::new(stream).keep_alive(KeepAlive::default()))
        .into_response()
}

fn event_stream(
    app: Arc<App>,
    access: Access,
    rx: tokio::sync::broadcast::Receiver<Event>,
    first: Event,
) -> impl Stream<Item = Result<SseEvent, Infallible>> + Send {
    use tokio::sync::broadcast::error::RecvError;
    futures::stream::unfold(
        (rx, Some(first), app, access),
        |(mut rx, mut first, app, access)| async move {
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
        },
    )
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
