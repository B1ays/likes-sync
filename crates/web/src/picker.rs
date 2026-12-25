//! The browser's own window for choosing a file.

use std::cell::RefCell;

use futures::channel::oneshot;
use likes_core::protocol::Package;
use likes_core::t;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{File, HtmlInputElement};

type Chosen = Option<File>;

struct Open {
    _input: HtmlInputElement,
    _done: Closure<dyn FnMut(web_sys::Event)>,
}

thread_local! {
    /// The last field asked with: it must live until the user has chosen.
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// Opens the window. The browser allows it only inside the click, so this part is not async.
pub fn ask(accept: &str) -> Option<oneshot::Receiver<Chosen>> {
    let document = web_sys::window()?.document()?;
    let input: HtmlInputElement = document.create_element("input").ok()?.dyn_into().ok()?;
    input.set_type("file");
    input.set_accept(accept);
    let (tx, rx) = oneshot::channel();
    let mut tx = Some(tx);
    let field = input.clone();
    let done = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
        if let Some(tx) = tx.take() {
            let _ = tx.send(field.files().and_then(|files| files.get(0)));
        }
    });
    for event in ["change", "cancel"] {
        input.add_event_listener_with_callback(event, done.as_ref().unchecked_ref()).ok()?;
    }
    input.click();
    OPEN.with(|open| open.replace(Some(Open { _input: input, _done: done })));
    Some(rx)
}

/// The name and the bytes of a plugin's file.
pub async fn read_plugin(file: File) -> Result<(String, Vec<u8>), String> {
    if file.size() > Package::MAX as f64 {
        return Err(t!(error.plugin_too_large, mb = Package::MAX >> 20));
    }
    let bytes = JsFuture::from(file.array_buffer())
        .await
        .map_err(|_| t!(error.file_not_read).to_string())?;
    Ok((file.name(), js_sys::Uint8Array::new(&bytes).to_vec()))
}
