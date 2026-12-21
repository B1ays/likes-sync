//! Touch gestures on the picture only. Buttons and sheets keep GPUI's normal input.
use super::{Geo, Host, Viewer, current, go, transform};
use gpui_kit::{Context, Point, Window, point};

#[derive(Clone, Copy, PartialEq)]
pub enum FingerEvent {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Default)]
pub(super) struct Gesture {
    fingers: Vec<(i32, Point<f32>)>,
    // Only an uninterrupted single finger can trigger a tap or a swipe.
    start: Option<Point<f32>>,
    moved: bool,
    last_tap: Option<(f64, Point<f32>)>,
}

fn distance(d: Point<f32>) -> f32 {
    d.x.hypot(d.y)
}

pub fn handle_touch<H: Host>(
    s: &mut H, phase: FingerEvent, id: i32, pos: Point<f32>, ms: f64,
    window: &Window, cx: &mut Context<H>,
) -> bool {
    let Some(v) = &s.lib().viewer else { return false };
    if v.info || !crate::library::is_compact(s, window) {
        return false;
    }
    if phase != FingerEvent::Down && !v.touch.fingers.iter().any(|f| f.0 == id) {
        return false;
    }
    let Some(g) = current(s, window, cx) else { return false };
    if phase == FingerEvent::Down && (pos.y < g.top || pos.y >= g.top + g.h) {
        return false;
    }
    let Some(v) = &mut s.lib_mut().viewer else { return false };
    if let Some(delta) = gesture(v, &g, phase, id, pos, ms) {
        go(s, delta, cx);
    }
    cx.notify();
    true
}

fn gesture(v: &mut Viewer, g: &Geo, phase: FingerEvent, id: i32, pos: Point<f32>, ms: f64) -> Option<isize> {
    let centre = point(g.w / 2., g.top + g.h / 2.);
    let t = &mut v.touch;
    if phase == FingerEvent::Down {
        if t.fingers.is_empty() {
            t.start = Some(pos);
            t.moved = false;
        } else {
            t.start = None;
            t.last_tap = None;
        }
        t.fingers.push((id, pos));
        return None;
    }
    let i = t.fingers.iter().position(|f| f.0 == id)?;
    let prev = t.fingers[i].1;
    if phase == FingerEvent::Cancel {
        *t = Gesture::default();
        return None;
    }
    if phase == FingerEvent::Move {
        t.fingers[i].1 = pos;
        if t.fingers.len() == 2 {
            let other = t.fingers[1 - i].1;
            let span = distance(prev - other).max(1.);
            let factor = distance(pos - other).max(1.) / span;
            let from = (prev + other) * 0.5 - centre;
            let to = (pos + other) * 0.5 - centre;
            transform(v, Some(factor), from, to, g);
        } else if t.fingers.len() == 1 {
            if t.start.is_some_and(|p| distance(pos - p) >= 8.) {
                t.moved = true;
                t.last_tap = None;
            }
            if let Some(z) = v.zoom {
                v.pan = g.clamp(v.pan + (pos - prev), z);
            }
        }
        return None;
    }
    t.fingers.remove(i);
    let delta = pos - t.start.take()?;
    if !t.moved && distance(delta) < 8. {
        v.bare = !v.bare;
        if t.last_tap.take().is_some_and(|(time, p)| ms - time <= 320. && distance(pos - p) < 32.) {
            // The first tap toggled the bars. Zoom using the restored stage.
            let (top, bottom) = super::bars(true, v.bare);
            let old_bottom = super::bars(true, !v.bare).1;
            let restored = Geo { top, h: g.h + g.top + old_bottom - top - bottom, ..*g };
            let at = pos - point(g.w / 2., top + restored.h / 2.);
            let factor = v.zoom.is_none().then(|| restored.double_tap_zoom() / restored.fit());
            transform(v, factor, at, at, &restored);
        } else {
            t.last_tap = Some((ms, pos));
        }
    } else if v.zoom.is_none() && delta.x.abs() >= 48. && delta.x.abs() > delta.y.abs() * 1.5 {
        return Some(if delta.x < 0. { 1 } else { -1 });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use FingerEvent::*;
    use gpui_kit::size;

    fn stage() -> Geo {
        Geo { w: 360., h: 532., top: 56., natural: Some(size(328., 500.)), pixels: None }
    }

    #[test]
    fn swipe_only_when_horizontal_and_fitted() {
        let mut v = Viewer::new(1);
        for (x, y, expected) in [(60., 310., Some(1)), (300., 310., Some(-1)), (100., 480., None), (155., 310., None)] {
            gesture(&mut v, &stage(), Down, 1, point(180., 300.), 0.);
            assert_eq!(gesture(&mut v, &stage(), Up, 1, point(x, y), 150.), expected);
        }
        v.zoom = Some(2.);
        gesture(&mut v, &stage(), Down, 1, point(180., 300.), 0.);
        gesture(&mut v, &stage(), Move, 1, point(80., 300.), 80.);
        assert_eq!(v.pan.x, -100.);
        assert_eq!(gesture(&mut v, &stage(), Up, 1, point(80., 300.), 100.), None);
    }

    #[test]
    fn pinch_anchors_stationary_finger_and_never_swipes_after_release() {
        let mut v = Viewer::new(1);
        let g = stage();
        let left = point(130., 322.);
        let right = point(230., 322.);
        gesture(&mut v, &g, Down, 5, left, 0.);
        gesture(&mut v, &g, Down, 7, right, 10.);
        gesture(&mut v, &g, Move, 7, point(330., 322.), 20.);
        assert_eq!(v.zoom, Some(2.));
        assert_eq!(v.pan, point(50., 0.));
        gesture(&mut v, &g, Move, 7, right, 30.);
        assert_eq!(v.zoom, None);
        assert_eq!(v.pan, point(0., 0.));
        assert_eq!(gesture(&mut v, &g, Up, 7, right, 40.), None);
        assert_eq!(gesture(&mut v, &g, Up, 5, point(20., 322.), 50.), None);
        assert!(!v.bare);
    }

    #[test]
    fn cancel_clears_contacts_and_double_tap_restores_bars() {
        let mut v = Viewer::new(1);
        let at = point(180., 322.);
        gesture(&mut v, &stage(), Down, 1, at, 0.);
        gesture(&mut v, &stage(), Cancel, 1, at, 30.);
        assert!(v.touch.fingers.is_empty());
        for (time, g) in [(100., stage()), (250., Geo { top: 0., h: 656., ..stage() })] {
            gesture(&mut v, &g, Down, 2, at, time);
            gesture(&mut v, &g, Up, 2, at, time + 30.);
        }
        assert!(!v.bare);
        assert_eq!(v.zoom, Some(2.));
    }
}
