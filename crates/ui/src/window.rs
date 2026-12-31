//! The window: started by `likes-sync` without arguments.

use std::rc::Rc;

use gpui_kit::*;

use crate::{desktop, placement};

const TITLE: &str = "Likes Sync";

/// Says why there is no window.
fn tell(text: &str) {
    eprintln!("{text}");
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MessageBoxW};
        use windows::core::HSTRING;
        // SAFETY: both strings live until the call returns
        unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(TITLE), MB_ICONWARNING) };
    }
}

pub fn main() -> i32 {
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("{}", likes_core::t!(cli.no_display));
        return 1;
    }
    let Some(_instance) = likes_core::instance::SingleInstance::acquire("likes-sync-ui") else {
        focus_existing();
        return 0;
    };
    // the background service will not start, so the window would have nothing to show
    if likes_core::paths::db_file().is_ok_and(|f| likes_core::db::Db::is_newer(&f)) {
        tell(likes_core::t!(error.newer_library));
        return 1;
    }
    #[cfg(target_os = "linux")]
    use_x11_without_wayland();
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| {
        load_fonts(cx);
        gpui_kit::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let (bounds, display_id) = placement::restore(cx);
        let options = WindowOptions {
            window_bounds: Some(bounds),
            display_id,
            window_min_size: Some(size(px(placement::MIN_SIZE.0), px(placement::MIN_SIZE.1))),
            // the title is still what the taskbar shows; the pages draw the frame
            titlebar: Some(TitlebarOptions {
                title: Some(TITLE.into()),
                appears_transparent: true,
                ..Default::default()
            }),
            window_decorations: Some(WindowDecorations::Client),
            // Linux desktops find the icon by this name (likes-sync.desktop)
            app_id: Some("likes-sync".into()),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            #[cfg(windows)]
            crate::caption::keep_buttons(window);
            let settings = likes_core::config::Settings::load().unwrap_or_default();
            cx.new(|cx| {
                placement::remember(window, cx);
                likes_gui::shell::Shell::new(
                    Rc::new(desktop::Desktop::default()),
                    settings,
                    window,
                    cx,
                )
            })
        })
        .detach_and_log_err(cx);
    });
    0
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

/// GPUI picks Wayland whenever WAYLAND_DISPLAY is set and panics when the
/// compositor's socket is not there (seen under WSL with systemd); fall back to X11 then.
#[cfg(target_os = "linux")]
fn use_x11_without_wayland() {
    let Some(name) = std::env::var_os("WAYLAND_DISPLAY") else { return };
    let socket = std::path::PathBuf::from(&name);
    let socket = if socket.is_absolute() {
        socket
    } else {
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_default()
            .join(socket)
    };
    if !socket.exists() && std::env::var_os("DISPLAY").is_some() {
        // SAFETY: called first thing in main, before any other thread exists
        unsafe { std::env::remove_var("WAYLAND_DISPLAY") };
    }
}

/// Brings the already open window to the front.
#[cfg(windows)]
fn focus_existing() {
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    use windows::core::w;
    unsafe {
        if let Ok(hwnd) = FindWindowW(None, w!("Likes Sync")) {
            // a maximized window would shrink from it
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// Window managers on Linux do not let another process raise a window.
#[cfg(not(windows))]
fn focus_existing() {}
