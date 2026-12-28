//! The window's side of the shared interface: the daemon on this computer over IPC.

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::component::IconName;
use gpui_kit::*;
use likes_core::model::MediaRecord;
use likes_core::protocol::{Package, Request};
use likes_core::t;
use likes_gui::backend::{Backend, Caps, Msg, PickedFile, Reply};
use likes_gui::library::{Action, Thumb};
use likes_gui::shell::Shell;

use crate::{bridge, clipboard, thumbs, ui};

#[derive(Default)]
pub struct Desktop {
    thumbs: thumbs::Thumbs,
}

/// Exists while the sidebar is collapsed.
fn sidebar_flag() -> anyhow::Result<std::path::PathBuf> {
    Ok(likes_core::paths::data_dir()?.join("sidebar-collapsed"))
}

fn read_plugin(path: &std::path::Path) -> Result<(String, Vec<u8>), String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > Package::MAX as u64 {
        return Err(t!(error.plugin_too_large, mb = Package::MAX >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Ok((name, bytes))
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
        vec![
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
        ]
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

    fn pick_plugin(&self, cx: &mut App) -> Task<Result<Option<PickedFile>, String>> {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!(plugins.install).into()),
        });
        cx.spawn(async move |cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return Ok(None) };
            let Some(path) = paths.into_iter().next() else { return Ok(None) };
            cx.background_executor().spawn(async move { read_plugin(&path).map(Some) }).await
        })
    }

    fn pick_folder(&self, cx: &mut App) -> Task<Option<String>> {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!(storage.folder_set).into()),
        });
        cx.spawn(async move |_| {
            let path = chosen.await.ok()?.ok()??.into_iter().next()?;
            Some(path.to_string_lossy().into_owned())
        })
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
