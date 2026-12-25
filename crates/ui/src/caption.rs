//! The window buttons up to the very top edge. GPUI gives the upper eight pixels of a
//! window without the system title bar to resizing, the buttons there included; this
//! answers the system before that.

use gpui_kit::Window;
use likes_gui::frame;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP, HTTOPRIGHT, WM_NCDESTROY, WM_NCHITTEST,
};

const ID: usize = 1;

pub fn keep_buttons(window: &Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    // SAFETY: the window is alive while GPUI lends it, and this is its thread
    let done = unsafe { SetWindowSubclass(HWND(handle.hwnd.get() as *mut _), Some(answer), ID, 0) };
    if !done.as_bool() {
        tracing::warn!("window buttons: the top edge stays with resizing");
    }
}

/// The button at a point counted from the top right corner, in unscaled pixels.
fn button_at(from_right: f32, y: f32) -> Option<u32> {
    if !(0. ..frame::BAR).contains(&y) || from_right <= 0. {
        return None;
    }
    [HTCLOSE, HTMAXBUTTON, HTMINBUTTON].get((from_right / (frame::BUTTONS / 3.)) as usize).copied()
}

unsafe extern "system" fn answer(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: called by the system with its own arguments; the structures are ours
    unsafe {
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(answer), ID);
        }
        let result = DefSubclassProc(hwnd, msg, w, l);
        if msg != WM_NCHITTEST || ![HTTOP, HTTOPRIGHT].contains(&(result.0 as u32)) {
            return result;
        }
        let mut at = POINT { x: l.0 as i16 as i32, y: (l.0 >> 16) as i16 as i32 };
        let mut client = RECT::default();
        if !ScreenToClient(hwnd, &mut at).as_bool() || GetClientRect(hwnd, &mut client).is_err() {
            return result;
        }
        let scale = GetDpiForWindow(hwnd) as f32 / 96.;
        let button = button_at((client.right - at.x) as f32 / scale, at.y as f32 / scale);
        button.map_or(result, |b| LRESULT(b as isize))
    }
}

#[cfg(test)]
mod tests {
    use super::{HTCLOSE, HTMAXBUTTON, HTMINBUTTON, button_at};

    #[test]
    fn buttons_reach_the_top_edge() {
        assert_eq!(button_at(1., 0.), Some(HTCLOSE));
        assert_eq!(button_at(60., 3.), Some(HTMAXBUTTON));
        assert_eq!(button_at(130., 7.), Some(HTMINBUTTON));
    }

    #[test]
    fn the_rest_of_the_edge_resizes() {
        assert_eq!(button_at(200., 3.), None);
        assert_eq!(button_at(0., 3.), None);
        assert_eq!(button_at(20., -1.), None);
        assert_eq!(button_at(20., 40.), None);
    }
}
