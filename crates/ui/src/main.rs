#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod fmt;
mod pages;
mod palette;
mod shell;
mod thumbs;
mod ui;

use gpui_kit::*;

const TITLE: &str = "Likes Sync";

fn main() {
    let Some(_instance) = likes_core::instance::SingleInstance::acquire("likes-sync-ui") else {
        focus_existing();
        return;
    };
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| {
        load_fonts(cx);
        gpui_kit::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1200.), px(800.)), cx)),
            window_min_size: Some(size(px(980.), px(640.))),
            titlebar: Some(TitlebarOptions { title: Some(TITLE.into()), ..Default::default() }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| shell::Shell::new(window, cx))).detach_and_log_err(cx);
    });
}

/// The interface font: Segoe UI comes with Windows; elsewhere Inter is bundled.
pub const FONT: &str = if cfg!(windows) { "Segoe UI" } else { "Inter" };

#[cfg(windows)]
fn load_fonts(_: &mut App) {}

#[cfg(not(windows))]
fn load_fonts(cx: &mut App) {
    use std::borrow::Cow;
    let fonts = vec![
        Cow::Borrowed(include_bytes!("../../web/fonts/Inter-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../web/fonts/Inter-Medium.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../web/fonts/Inter-SemiBold.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../web/fonts/Inter-Bold.ttf").as_slice()),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("bundled fonts: {e:#}");
    }
}

/// Brings the already open window to the front.
#[cfg(windows)]
fn focus_existing() {
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow};
    use windows::core::w;
    unsafe {
        if let Ok(hwnd) = FindWindowW(None, w!("Likes Sync")) {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// Window managers on Linux do not let another process raise a window.
#[cfg(not(windows))]
fn focus_existing() {}
