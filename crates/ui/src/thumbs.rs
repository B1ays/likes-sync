//! Previews for the window, made in the background (see likes_core::preview).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::*;
pub use likes_core::preview::Size;
use likes_core::preview::make;

use crate::shell::Shell;

enum State {
    Pending,
    Ready(PathBuf),
    Failed,
}

#[derive(Default, Clone)]
pub struct Thumbs(Rc<RefCell<HashMap<(PathBuf, Size), State>>>);

/// The preview to draw for `path`, or None while it is being made.
/// Falls back to the original file if a preview cannot be made.
pub fn get(s: &Shell, path: &str, size: Size, cx: &mut Context<Shell>) -> Option<PathBuf> {
    let key = (PathBuf::from(path), size);
    let mut map = s.thumbs.0.borrow_mut();
    match map.get(&key) {
        Some(State::Ready(p)) => return Some(p.clone()),
        Some(State::Failed) => return Some(key.0),
        Some(State::Pending) => return None,
        None => {}
    }
    map.insert(key.clone(), State::Pending);
    drop(map);
    let src = key.0.clone();
    let task = cx.background_executor().spawn(async move { make(&src, size) });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            let state = match result {
                Ok(p) => State::Ready(p),
                Err(_) => State::Failed,
            };
            s.thumbs.0.borrow_mut().insert(key, state);
            cx.notify();
        });
    })
    .detach();
    None
}

