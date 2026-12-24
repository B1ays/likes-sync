//! Where the window was and whether it was maximized: kept in the data directory of
//! this computer and used at the next start.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::*;
use serde::{Deserialize, Serialize};

pub const MIN_SIZE: (f32, f32) = (980., 640.);
const DEFAULT_SIZE: (f32, f32) = (1200., 800.);
/// Moving and resizing report every step: only the last one is written.
const SETTLE: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    #[default]
    Normal,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Area {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Area {
    fn of(b: Bounds<Pixels>) -> Self {
        Self {
            x: b.origin.x.as_f32(),
            y: b.origin.y.as_f32(),
            width: b.size.width.as_f32(),
            height: b.size.height.as_f32(),
        }
    }

    fn bounds(self) -> Bounds<Pixels> {
        bounds(point(px(self.x), px(self.y)), size(px(self.width), px(self.height)))
    }

    /// This area as a window on a screen with the free area `screen`. A window that can
    /// still be reached stays where it was; the screen may have become smaller, though.
    fn fit(self, screen: Area) -> Self {
        let width = self.width.min(screen.width).max(MIN_SIZE.0);
        let height = self.height.min(screen.height).max(MIN_SIZE.1);
        let (cx, cy) = (self.x + width / 2., self.y + height / 2.);
        let reachable = cx > screen.x
            && cx < screen.x + screen.width
            && self.y >= screen.y
            && cy < screen.y + screen.height;
        if reachable {
            return Self { width, height, ..self };
        }
        Self {
            x: self.x.min(screen.x + screen.width - width).max(screen.x),
            y: self.y.min(screen.y + screen.height - height).max(screen.y),
            width,
            height,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Placement {
    #[serde(default)]
    mode: Mode,
    /// The window itself, or what it returns to from the maximized state.
    area: Area,
    /// The screen; the coordinates only make sense together with it.
    #[serde(default)]
    display: Option<String>,
}

fn file() -> anyhow::Result<std::path::PathBuf> {
    Ok(likes_core::paths::data_dir()?.join("window.json"))
}

fn load() -> Option<Placement> {
    let saved: Placement = serde_json::from_slice(&std::fs::read(file().ok()?).ok()?).ok()?;
    let a = saved.area;
    [a.x, a.y, a.width, a.height].iter().all(|v| v.is_finite()).then_some(saved)
}

fn store(placement: &Placement) -> anyhow::Result<()> {
    let path = file()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(placement)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

fn display_name(display: &dyn PlatformDisplay) -> Option<String> {
    display.uuid().ok().map(|id| id.to_string())
}

/// The bounds and the screen for a new window.
pub fn restore(cx: &App) -> (WindowBounds, Option<DisplayId>) {
    let default_size = size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1));
    let Some(saved) = load() else { return (WindowBounds::centered(None, default_size, cx), None) };
    let display = saved.display.as_ref().and_then(|name| {
        cx.displays().into_iter().find(|d| display_name(d.as_ref()).as_ref() == Some(name))
    });
    let area = match &display {
        Some(d) => saved.area.fit(Area::of(d.visible_bounds())).bounds(),
        // that screen is gone: the same size in the middle of the main one
        None => {
            let mut area = saved.area;
            if let Some(d) = cx.primary_display() {
                area = area.fit(Area::of(d.visible_bounds()));
            }
            Bounds::centered(None, area.bounds().size, cx)
        }
    };
    let bounds = match saved.mode {
        Mode::Normal => WindowBounds::Windowed(area),
        Mode::Maximized => WindowBounds::Maximized(area),
        Mode::Fullscreen => WindowBounds::Fullscreen(area),
    };
    (bounds, display.map(|d| d.id()))
}

/// A window snapped to a side of the screen: the system keeps the size from before that,
/// the user sees this one. `normal` is the kept area.
#[cfg(windows)]
fn snapped(window: &Window, normal: Area) -> Option<Area> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, GetWindowRect, WINDOWPLACEMENT,
    };

    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    let hwnd = HWND(handle.hwnd.get() as *mut _);
    let mut kept =
        WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    let mut shown = RECT::default();
    // SAFETY: the window is alive while GPUI lends it, both structures are ours
    unsafe {
        GetWindowPlacement(hwnd, &mut kept).ok()?;
        GetWindowRect(hwnd, &mut shown).ok()?;
    }
    let kept = kept.rcNormalPosition;
    let (dw, dh) = (
        (shown.right - shown.left) - (kept.right - kept.left),
        (shown.bottom - shown.top) - (kept.bottom - kept.top),
    );
    if dw == 0 && dh == 0 {
        return None;
    }
    // only the difference: both areas are measured with the same borders then
    let px = |v: i32| v as f32 / window.scale_factor();
    Some(Area {
        x: normal.x + px(shown.left - kept.left),
        y: normal.y + px(shown.top - kept.top),
        width: normal.width + px(dw),
        height: normal.height + px(dh),
    })
}

#[cfg(not(windows))]
fn snapped(_: &Window, _: Area) -> Option<Area> {
    None
}

fn current(window: &Window, cx: &App, before: Option<&Placement>) -> Placement {
    let (mode, normal) = match window.window_bounds() {
        WindowBounds::Windowed(b) => (Mode::Normal, b),
        WindowBounds::Maximized(b) => (Mode::Maximized, b),
        WindowBounds::Fullscreen(b) => (Mode::Fullscreen, b),
    };
    let mut placement = Placement {
        mode,
        area: Area::of(normal),
        display: window.display(cx).and_then(|d| display_name(d.as_ref())),
    };
    if window.visibility() == WindowVisibility::Hidden {
        // a minimized window calls itself a normal one: it returns to what it was before
        placement.mode = before.map(|p| p.mode).unwrap_or_default();
    } else if mode == Mode::Normal {
        placement.area = snapped(window, placement.area).unwrap_or(placement.area);
    }
    placement
}

/// Writes the placement after every change and when the window closes.
pub fn remember<T: 'static>(window: &mut Window, cx: &mut Context<T>) {
    let saved = Rc::new(RefCell::new(load()));
    let save = Rc::new(move |window: &Window, cx: &App| {
        let mut saved = saved.borrow_mut();
        let now = current(window, cx, saved.as_ref());
        if saved.as_ref() != Some(&now) {
            if let Err(e) = store(&now) {
                tracing::warn!("window placement: {e:#}");
            }
            *saved = Some(now);
        }
    });
    let on_close = save.clone();
    window.on_window_should_close(cx, move |window, cx| {
        on_close(window, cx);
        true
    });
    let pending: RefCell<Option<Task<()>>> = RefCell::new(None);
    cx.observe_window_bounds(window, move |_, window, cx| {
        let save = save.clone();
        // replacing the task cancels the one before
        pending.replace(Some(window.spawn(cx, async move |cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = cx.update(|window, cx| save(window, cx));
        })));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    // not everything: GPUI has its own `test`
    use super::{Area, MIN_SIZE, Mode, Placement};

    const SCREEN: Area = Area { x: 0., y: 0., width: 1920., height: 1040. };

    fn area(x: f32, y: f32, width: f32, height: f32) -> Area {
        Area { x, y, width, height }
    }

    #[test]
    fn a_reachable_window_stays() {
        let a = area(900., 200., 1200., 800.);
        assert_eq!(a.fit(SCREEN), a);
        // a screen to the left of the main one
        let left = area(-1920., 0., 1920., 1040.);
        let b = area(-1500., 100., 1000., 700.);
        assert_eq!(b.fit(left), b);
    }

    #[test]
    fn a_lost_window_comes_back() {
        assert_eq!(area(5000., 3000., 1200., 800.).fit(SCREEN), area(720., 240., 1200., 800.));
        // the title bar above the screen
        assert_eq!(area(100., -300., 1200., 800.).fit(SCREEN), area(100., 0., 1200., 800.));
    }

    #[test]
    fn the_size_follows_a_smaller_screen() {
        assert_eq!(area(0., 0., 2500., 1400.).fit(SCREEN), area(0., 0., 1920., 1040.));
        let small = area(100., 100., 300., 200.).fit(SCREEN);
        assert_eq!((small.width, small.height), MIN_SIZE);
    }

    #[test]
    fn the_file_reads_back() {
        let p = Placement {
            mode: Mode::Maximized,
            area: area(1., 2., 1200., 800.),
            display: Some("id".into()),
        };
        assert_eq!(
            serde_json::from_str::<Placement>(&serde_json::to_string(&p).unwrap()).unwrap(),
            p
        );
    }
}
