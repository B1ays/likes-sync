//! The shared interface's link to the daemon in a browser: the web API.

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::component::IconName;
use gpui_kit::*;
use likes_core::model::MediaRecord;
use likes_core::protocol::Request;
use likes_core::t;
use likes_gui::backend::{Backend, Caps, Msg, Reply};
use likes_gui::library::{self, Action, Thumb};
use likes_gui::shell::Shell;

use crate::{clipboard, events, http};

/// localStorage key, present while the sidebar is collapsed.
const SIDEBAR: &str = "sidebar-collapsed";

pub struct WebBackend {
    pub caps: Caps,
}

pub fn preview_url(m: &MediaRecord, size: Thumb) -> Option<ImageSource> {
    m.path.as_ref()?;
    let size = match size {
        Thumb::Original => {
            return Some(
                SharedString::from(format!("{}/api/v1/media/{}/file", http::origin(), m.id)).into(),
            );
        }
        Thumb::Small => "small",
        Thumb::Grid => "grid",
        Thumb::Detail => "detail",
    };
    Some(
        SharedString::from(format!("{}/api/v1/media/{}/preview/{size}", http::origin(), m.id))
            .into(),
    )
}

pub fn file_actions(m: &MediaRecord) -> Vec<Action> {
    let file = format!("/api/v1/media/{}/file", m.id);
    let mut out = vec![Action {
        id: "lib-open",
        icon: IconName::File,
        label: t!(common.open),
        run: Box::new(move |_, _, _| http::open_tab(&file)),
    }];
    if let Some(link) = library::post_url(m) {
        out.push(Action {
            id: "lib-post",
            icon: IconName::ExternalLink,
            label: t!(library.post),
            run: Box::new(move |_, _, _| http::open_tab(&link)),
        });
    }
    out
}

impl Backend for WebBackend {
    fn caps(&self) -> Caps {
        self.caps
    }

    fn call(&self, req: Request, cx: &mut App) -> Reply {
        cx.spawn(async move |_| http::call(req).await)
    }

    fn listen(&self, tx: UnboundedSender<Msg>, _: &mut App) {
        events::listen(tx);
    }

    fn preview(&self, m: &MediaRecord, size: Thumb, _: &mut Context<Shell>) -> Option<ImageSource> {
        preview_url(m, size)
    }

    fn actions(&self, m: &MediaRecord) -> Vec<Action> {
        file_actions(m)
    }

    fn open_url(&self, url: &str) {
        http::open_tab(url);
    }

    fn copy_picture(&self, m: &MediaRecord, cx: &mut App) -> Task<Result<(), String>> {
        // started before returning: the browser allows it only inside the key press
        match clipboard::copy_picture(format!("/api/v1/media/{}/file", m.id)) {
            Ok(done) => cx.spawn(async move |_| done.await),
            Err(e) => Task::ready(Err(e)),
        }
    }

    fn copy_text(&self, text: &str, _: &mut App) -> Result<(), String> {
        clipboard::copy_text(text)
    }

    fn change_password(
        &self,
        current: String,
        new: String,
        cx: &mut App,
    ) -> Task<Result<(), String>> {
        cx.spawn(async move |_| {
            http::change_password(current, new).await?;
            // the server ended every session; give the page a moment to say so
            wasm_bindgen_futures::spawn_local(async {
                http::sleep(1500).await;
                http::to_login();
            });
            Ok(())
        })
    }

    fn tumblr_start(&self, client_id: String, cx: &mut App) -> Task<Result<String, String>> {
        cx.spawn(async move |_| http::tumblr_start(client_id).await)
    }

    fn tumblr_finish(
        &self,
        callback: String,
        secret: String,
        cx: &mut App,
    ) -> Task<Result<(), String>> {
        cx.spawn(async move |_| http::tumblr_finish(callback, secret).await)
    }

    fn sidebar_collapsed(&self) -> bool {
        http::stored(SIDEBAR).is_some()
    }

    fn set_sidebar_collapsed(&self, collapsed: bool) {
        http::store(SIDEBAR, collapsed.then_some("1"));
    }

    fn sign_out(&self, cx: &mut App) {
        cx.spawn(async |_| http::sign_out().await).detach();
    }
}
