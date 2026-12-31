//! The daemon's events over Server-Sent Events (/api/v1/events).

use std::cell::RefCell;

use futures::channel::mpsc::UnboundedSender;
use likes_core::protocol::Event;
use likes_gui::backend::Msg;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use web_sys::{EventSource, MessageEvent};

use crate::http;

/// Every event is named after its kind (see sse_event in the daemon).
const KINDS: [&str; 7] = [
    "status",
    "media_saved",
    "sync_finished",
    "sources_changed",
    "plugins_changed",
    "settings_changed",
    "log",
];

struct Open {
    source: EventSource,
    _messages: Vec<Closure<dyn FnMut(MessageEvent)>>,
    _open: Closure<dyn FnMut(web_sys::Event)>,
    _error: Closure<dyn FnMut(web_sys::Event)>,
}

thread_local! {
    /// The open stream; its callbacks must live as long as it does.
    static CURRENT: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// The program was updated while the page was open: the page is of the old version.
async fn reload_if_updated() {
    const DONE: &str = "reloaded-for";
    let Ok(info) = http::get::<http::Info>("/api/v1/info").await else { return };
    // once for a version: the page may come from a cache in between
    if info.version != env!("CARGO_PKG_VERSION")
        && http::stored(DONE).as_ref() != Some(&info.version)
    {
        http::store(DONE, Some(&info.version));
        if let Some(window) = web_sys::window() {
            let _ = window.location().reload();
        }
    }
}

fn parse(kind: &str, data: &str) -> Option<Event> {
    let json = if data.is_empty() || data == "null" {
        format!(r#"{{"type":"{kind}"}}"#)
    } else {
        format!(r#"{{"type":"{kind}","data":{data}}}"#)
    };
    serde_json::from_str(&json).ok()
}

pub fn listen(tx: UnboundedSender<Msg>) {
    let Ok(source) = EventSource::new("/api/v1/events") else {
        let _ = tx.unbounded_send(Msg::Disconnected);
        return;
    };
    let messages: Vec<Closure<dyn FnMut(MessageEvent)>> = KINDS
        .iter()
        .map(|&kind| {
            let tx = tx.clone();
            let f = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
                if let Some(ev) = e.data().as_string().and_then(|d| parse(kind, &d)) {
                    let _ = tx.unbounded_send(Msg::Event(Box::new(ev)));
                }
            });
            let _ = source.add_event_listener_with_callback(kind, f.as_ref().unchecked_ref());
            f
        })
        .collect();
    let on_open = {
        let tx = tx.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            let _ = tx.unbounded_send(Msg::Connected);
            wasm_bindgen_futures::spawn_local(reload_if_updated());
        })
    };
    source.set_onopen(Some(on_open.as_ref().unchecked_ref()));
    let on_error = {
        let tx = tx.clone();
        let src = source.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            let _ = tx.unbounded_send(Msg::Disconnected);
            // CONNECTING: the browser retries by itself. CLOSED: it gave up (the
            // server answered with an error, e.g. the session ended).
            if src.ready_state() == EventSource::CLOSED {
                let tx = tx.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    http::sleep(3000).await;
                    match http::fetch("GET", "/api/v1/auth/session", None).await {
                        Ok((401, _)) => http::to_login(),
                        _ => listen(tx),
                    }
                });
            }
        })
    };
    source.set_onerror(Some(on_error.as_ref().unchecked_ref()));
    let previous = CURRENT.with(|c| {
        c.borrow_mut().replace(Open {
            source,
            _messages: messages,
            _open: on_open,
            _error: on_error,
        })
    });
    if let Some(old) = previous {
        old.source.close();
    }
}
