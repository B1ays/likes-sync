//! The window's side of the shared interface: the daemon on this computer over IPC.

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::component::IconName;
use gpui_kit::*;
use likes_core::model::MediaRecord;
use likes_core::protocol::Request;
use likes_core::t;
use likes_gui::backend::{Backend, Caps, Msg, Reply};
use likes_gui::library::{Action, Thumb};
use likes_gui::shell::Shell;

use crate::{bridge, clipboard, thumbs, ui};

#[derive(Default)]
pub struct Desktop {
    thumbs: thumbs::Thumbs,
    #[cfg(windows)]
    caption: std::cell::Cell<Option<likes_core::window_theme::ChromePalette>>,
    #[cfg(windows)]
    applied_caption: std::cell::Cell<Option<likes_core::window_theme::CaptionStyle>>,
}

#[cfg(windows)]
impl Desktop {
    pub(crate) fn refresh_caption(&self, window: &Window, force: bool) {
        use likes_core::window_theme::windows::{apply, high_contrast};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Some(palette) = self.caption.get() else { return };
        let style = palette.caption(window.is_window_active(), high_contrast());
        if !force && self.applied_caption.get() == Some(style) {
            return;
        }
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
        apply(handle.hwnd.get(), style);
        self.applied_caption.set(Some(style));
    }
}

/// Exists while the sidebar is collapsed.
fn sidebar_flag() -> anyhow::Result<std::path::PathBuf> {
    Ok(likes_core::paths::data_dir()?.join("sidebar-collapsed"))
}

impl Backend for Desktop {
    fn caps(&self) -> Caps {
        Caps {
            local: true,
            server: false,
            windows: cfg!(windows),
            font: crate::FONT,
            compact_ok: false,
            touch: false,
        }
    }

    #[cfg(windows)]
    fn set_window_caption(
        &self,
        window: &Window,
        palette: likes_core::window_theme::ChromePalette,
    ) {
        self.caption.set(Some(palette));
        self.refresh_caption(window, true);
    }

    fn call(&self, req: Request, cx: &mut App) -> Reply {
        cx.background_executor()
            .spawn(async move { bridge::call(req).map_err(|e| format!("{e:#}")) })
    }

    fn listen(&self, tx: UnboundedSender<Msg>, _: &mut App) {
        bridge::spawn_event_thread(tx);
    }

    fn preview(
        &self,
        m: &MediaRecord,
        size: Thumb,
        cx: &mut Context<Shell>,
    ) -> Option<ImageSource> {
        let size = match size {
            Thumb::Original => {
                return Some(ImageSource::from(std::path::PathBuf::from(m.path.as_deref()?)));
            }
            Thumb::Small => thumbs::Size::Small,
            Thumb::Grid => thumbs::Size::Grid,
            Thumb::Detail => thumbs::Size::Detail,
        };
        thumbs::get(&self.thumbs, m.path.as_deref()?, size, cx).map(ImageSource::from)
    }

    fn actions(&self, m: &MediaRecord) -> Vec<Action> {
        let path = m.path.clone().unwrap_or_default();
        let (p1, p2) = (path.clone(), path);
        let mut out = vec![
            Action {
                id: "lib-open",
                icon: IconName::File,
                label: t!(common.open),
                run: Box::new(move |_, _, _| ui::open_file(&p1)),
            },
            Action {
                id: "lib-folder",
                icon: IconName::Folder,
                label: t!(library.in_folder),
                run: Box::new(move |_, _, _| ui::show_in_folder(&p2)),
            },
        ];
        if let Some(link) = likes_gui::library::post_url(m) {
            out.push(Action {
                id: "lib-post",
                icon: IconName::ExternalLink,
                label: t!(library.post),
                run: Box::new(move |_, _, _| ui::open_file(&link)),
            });
        }
        out
    }

    fn open_url(&self, url: &str) {
        ui::open_file(url);
    }

    fn copy_picture(&self, m: &MediaRecord, cx: &mut App) -> Task<Result<(), String>> {
        let Some(path) = m.path.clone() else {
            return Task::ready(Err(t!(library.not_downloaded).into()));
        };
        let ticket = clipboard::next();
        cx.background_executor().spawn(async move { clipboard::copy_picture(&path, ticket) })
    }

    fn copy_text(&self, text: &str, cx: &mut App) -> Result<(), String> {
        clipboard::next();
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        Ok(())
    }

    fn sidebar_collapsed(&self) -> bool {
        sidebar_flag().is_ok_and(|f| f.exists())
    }

    fn set_sidebar_collapsed(&self, collapsed: bool) {
        let saved = sidebar_flag().and_then(|f| {
            if collapsed {
                std::fs::write(&f, "")?;
            } else if f.exists() {
                std::fs::remove_file(&f)?;
            }
            Ok(())
        });
        if let Err(e) = saved {
            tracing::warn!("sidebar state: {e:#}");
        }
    }

    fn open_folder(&self, path: &str) {
        let _ = std::fs::create_dir_all(path);
        ui::open_file(path);
    }
}
