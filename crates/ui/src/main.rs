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
    let Some(_instance) = SingleInstance::acquire() else {
        SingleInstance::focus_existing();
        return;
    };
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| {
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

struct SingleInstance(windows::Win32::Foundation::HANDLE);

impl SingleInstance {
    fn acquire() -> Option<Self> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;
        use windows::core::w;
        unsafe {
            let h = CreateMutexW(None, true, w!("Local\\likes-sync-ui")).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return None;
            }
            Some(Self(h))
        }
    }

    /// Brings the already open window to the front.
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
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
