//! The window's own frame in place of the system title bar (approved mockup «Окно
//! программы»): the pages reach the top edge, the window buttons sit in the corner.
//!
//! On Windows the shadow, the corners, snapping and the snap layouts stay the system's:
//! the areas below tell it what the cursor is over. On Linux gpui-component draws the
//! shadow and the resize border, and only when the window manager leaves the frame to us.

use std::cell::Cell;

use gpui_kit::component::{Icon, IconName, window_corner_radii, window_paddings};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::palette::Palette;

/// Height of the strip with the buttons; it stays put while a page scrolls.
pub const BAR: f32 = 32.;
const BUTTON: f32 = 46.;
pub const BUTTONS: f32 = 3. * BUTTON;
/// Corners of the frame on Linux.
pub const RADIUS: f32 = 8.;

/// Whether the window draws its own frame. Never in a browser.
pub fn shown(window: &Window) -> bool {
    let ours = cfg!(windows)
        || cfg!(target_os = "linux")
            && matches!(window.window_decorations(), Decorations::Client { .. });
    ours && !window.is_fullscreen()
}

/// The part of the window the pages get: without the shadow drawn around it on Linux.
pub fn area(window: &Window) -> Bounds<Pixels> {
    let mut around = window_paddings(window);
    for side in [&mut around.top, &mut around.right, &mut around.bottom, &mut around.left] {
        if *side > px(0.) {
            // the frame's own line
            *side += px(1.);
        }
    }
    let all = window.viewport_size();
    bounds(
        point(around.left, around.top),
        size(all.width - around.left - around.right, all.height - around.top - around.bottom),
    )
}

/// Rounding of what touches the window's corners; zero where the system rounds them.
pub fn radii(window: &Window, cx: &App) -> Corners<Pixels> {
    window_corner_radii(window, cx)
}

thread_local! {
    /// A press on the title area that has not moved yet.
    static PRESSED: Cell<bool> = const { Cell::new(false) };
}

/// Makes an area move the window, as a title bar does. Controls inside it need
/// `occlude`, or the system takes their clicks for the title bar's.
pub fn draggable(area: Div) -> Div {
    let area = area.window_control_area(WindowControlArea::Drag);
    if !cfg!(target_os = "linux") {
        return area;
    }
    area.on_mouse_down(MouseButton::Left, |e, window, _| {
        PRESSED.set(e.click_count == 1);
        if e.click_count == 2 {
            window.zoom_window();
        }
    })
    .on_mouse_up(MouseButton::Left, |_, _, _| PRESSED.set(false))
    .on_mouse_move(|e, window, _| {
        if PRESSED.take() && e.pressed_button == Some(MouseButton::Left) {
            window.start_window_move();
        }
    })
    .on_mouse_down(MouseButton::Right, |e, window, _| window.show_window_menu(e.position))
}

/// The empty strip along the top edge.
pub fn strip() -> Div {
    draggable(div().absolute().top_0().left_0().right_0().h(px(BAR)))
}

/// Minimize, maximize and close, over everything else.
pub fn buttons(p: &Palette, window: &Window, cx: &App) -> Div {
    let p = *p;
    let can = window.window_controls();
    let corner = radii(window, cx).top_right;
    let button = |id: &'static str, icon: IconName, area: WindowControlArea| {
        let close = area == WindowControlArea::Close;
        let (over, pressed, sign) = if close {
            (rgb(0xC42B1C).into(), rgb(0xB3271A).into(), white())
        } else {
            (p.seg, p.border, p.text)
        };
        div()
            .id(id)
            .occlude()
            .w(px(BUTTON))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(p.text)
            .when(close, |d| d.rounded_tr(corner))
            .hover(|d| d.bg(over).text_color(sign))
            .active(|d| d.bg(pressed).text_color(sign))
            .window_control_area(area)
            // Windows acts on the area itself
            .when(cfg!(target_os = "linux"), |d| {
                d.on_click(move |_, window, _| match area {
                    WindowControlArea::Min => window.minimize_window(),
                    WindowControlArea::Max => window.zoom_window(),
                    _ => window.remove_window(),
                })
            })
            .child(Icon::new(icon).size(px(16.)))
    };
    let (max_id, max_icon) = if window.is_maximized() {
        ("window-restore", IconName::WindowRestore)
    } else {
        ("window-maximize", IconName::WindowMaximize)
    };
    div()
        .absolute()
        .top_0()
        .right_0()
        .h(px(BAR))
        .flex()
        .when(!window.is_window_active(), |d| d.opacity(0.45))
        .when(can.minimize, |d| {
            d.child(button("window-minimize", IconName::WindowMinimize, WindowControlArea::Min))
        })
        .when(can.maximize, |d| d.child(button(max_id, max_icon, WindowControlArea::Max)))
        .child(button("window-close", IconName::WindowClose, WindowControlArea::Close))
}
