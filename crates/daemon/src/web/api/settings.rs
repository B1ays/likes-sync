//! Changing the settings, whole or in part.

use axum::Json;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::Response;
use likes_core::config::Settings;
use likes_core::model::Platform;
use likes_core::t;
use likes_ipc::Request as IpcRequest;
use serde_json::Value;

use super::call;
use crate::web::auth::Access;
use crate::web::{Ctx, error};

/// Keeps what only this computer may change, web access and autostart, and the folders of
/// services: those have a request of their own. A token changes no folder at all.
fn keep_local(ctx: &Ctx, access: &Access, mut s: Settings) -> Settings {
    let cur = ctx.app.settings();
    s.autostart = cur.autostart;
    if !matches!(access, Access::Session(_)) {
        s.storage_root = cur.storage_root.clone();
    }
    // those of plugins that are off, too
    let own = [s.homes(), cur.homes()].into_iter().flat_map(|h| h.own.into_keys());
    for p in own.chain(Platform::all()).collect::<Vec<_>>() {
        let folder = cur.platform(p).folder.clone();
        if s.platform(p).folder != folder {
            s.platform_mut(p).folder = folder;
        }
    }
    s.web = cur.web;
    s
}

pub(super) async fn put_settings(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(s): Json<Settings>,
) -> Response {
    let settings = keep_local(&ctx, &access, s);
    call(&ctx, IpcRequest::SetSettings { settings }).await
}

/// JSON Merge Patch (RFC 7396): objects merge, null removes, anything else replaces.
fn merge(target: &mut Value, patch: &Value) {
    let Value::Object(p) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Default::default());
    }
    let t = target.as_object_mut().expect("object");
    for (k, v) in p {
        if v.is_null() {
            t.remove(k);
        } else {
            merge(t.entry(k.clone()).or_insert(Value::Null), v);
        }
    }
}

pub(super) async fn patch_settings(
    State(ctx): State<Ctx>,
    Extension(access): Extension<Access>,
    Json(patch): Json<Value>,
) -> Response {
    let mut cur = serde_json::to_value(ctx.app.settings()).unwrap_or_default();
    merge(&mut cur, &patch);
    match serde_json::from_value::<Settings>(cur) {
        Ok(s) => {
            let settings = keep_local(&ctx, &access, s);
            call(&ctx, IpcRequest::SetSettings { settings }).await
        }
        Err(e) => error(StatusCode::BAD_REQUEST, &t!(error.bad_settings, e = e)),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn merge_patch() {
        let mut v = json!({ "a": 1, "b": { "c": 2, "d": 3 } });
        merge(&mut v, &json!({ "b": { "c": null, "e": 4 }, "f": [1] }));
        assert_eq!(v, json!({ "a": 1, "b": { "d": 3, "e": 4 }, "f": [1] }));
    }
}
