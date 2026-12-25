//! What the shared interface needs from where it runs: the window talks to the
//! daemon over IPC on this computer, the browser over the web API.

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::*;
use likes_core::model::MediaRecord;
use likes_core::protocol::{Event, Request, Response};
use likes_core::t;

use crate::library::{Action, Thumb};
use crate::shell::Shell;

pub enum Msg {
    Connected,
    Disconnected,
    Event(Box<Event>),
}

#[derive(Clone, Copy)]
pub struct Caps {
    /// The window on the computer the daemon runs on: folders open in the file
    /// manager, a folder can be picked, web access and autostart can be changed.
    pub local: bool,
    /// A server without a screen: no local sign-in window.
    pub server: bool,
    /// The daemon runs on Windows (video card acceleration, tags in Explorer).
    pub windows: bool,
    /// Interface font.
    pub font: &'static str,
    /// Narrow windows get the phone layout.
    pub compact_ok: bool,
    /// The main pointer is a finger: low landscape windows get the phone layout too.
    pub touch: bool,
}

/// The daemon's answer; `Err` holds a message for the user.
pub type Reply = Task<Result<Response, String>>;

pub trait Backend {
    fn caps(&self) -> Caps;
    /// Color the native frame without replacing its window controls. Web/Linux
    /// keep the browser or window manager's own decorations.
    fn set_window_caption(
        &self,
        _window: &Window,
        _palette: likes_core::window_theme::ChromePalette,
    ) {
    }
    fn call(&self, req: Request, cx: &mut App) -> Reply;
    /// Starts delivering the daemon's events (and connection changes) to `tx`.
    fn listen(&self, tx: UnboundedSender<Msg>, cx: &mut App);
    /// The picture to draw for a file, or None while it is not ready.
    fn preview(&self, m: &MediaRecord, size: Thumb, cx: &mut Context<Shell>)
    -> Option<ImageSource>;
    /// Buttons under a file in the library.
    fn actions(&self, m: &MediaRecord) -> Vec<Action>;
    fn open_url(&self, url: &str);
    /// Puts the original picture on the clipboard.
    fn copy_picture(&self, m: &MediaRecord, cx: &mut App) -> Task<Result<(), String>>;
    fn copy_text(&self, text: &str, cx: &mut App) -> Result<(), String>;
    /// Opens the downloads folder (only where `Caps::local`).
    fn open_folder(&self, _path: &str) {}
    /// Changes the password for the browser, checking the current one; everyone
    /// signed in, this page too, has to sign in again (browser only).
    fn change_password(
        &self,
        _current: String,
        _new: String,
        _cx: &mut App,
    ) -> Task<Result<(), String>> {
        Task::ready(Err(t!(error.unavailable).into()))
    }
    /// Manual OAuth is tied to the signed-in browser, never sent over desktop IPC.
    fn tumblr_start(&self, _client_id: String, _cx: &mut App) -> Task<Result<String, String>> {
        Task::ready(Err(t!(error.unavailable).into()))
    }
    fn tumblr_finish(
        &self,
        _callback: String,
        _secret: String,
        _cx: &mut App,
    ) -> Task<Result<(), String>> {
        Task::ready(Err(t!(error.unavailable).into()))
    }
    /// Whether the sidebar shows only icons. Kept by the window or the browser itself,
    /// not in the settings, which all of them share.
    fn sidebar_collapsed(&self) -> bool {
        false
    }
    fn set_sidebar_collapsed(&self, _collapsed: bool) {}
    /// Ends the browser session (browser only).
    fn sign_out(&self, _cx: &mut App) {}
}
