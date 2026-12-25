//! Touch gestures on the picture only. Buttons and sheets keep GPUI's normal input.
use super::{Geo, Host, Viewer, current, go, transform};
use gpui_kit::{Context, Point, Window, point};
use web_time::Instant;

/// Displacement in viewport widths. On release the remaining distance eases to zero.
#[derive(Default)]
pub(super) struct Slide {
    offset: f32,
    origin: f32,
    released: Option<Instant>,
    last_move_ms: Option<f64>,
    // Viewport widths per second, positive to the right. None for button presses.
    velocity: Option<f32>,
}

impl Slide {
    fn grab(&mut self, now: Instant, ms: f64) {
        let (offset, _) = self.frame(now);
        *self = Self {
            origin: offset,
            offset,
            last_move_ms: Some(ms),
            velocity: Some(0.),
            ..Self::default()
        };
    }

    fn drag(&mut self, dx: f32, width: f32, has_neighbor: bool, ms: f64) {
        let fraction = dx / width.max(1.);
        let travel = if has_neighbor { fraction } else { fraction * 0.18 };
        let previous = self.offset;
        self.offset = (self.origin + travel).clamp(-1., 1.);
        if let Some(last) = self.last_move_ms.replace(ms) {
            let dt = (ms - last) as f32;
            if dt > 0. {
                let speed = (self.offset - previous) * 1000. / dt;
                let velocity = self.velocity.get_or_insert(0.);
                *velocity += (speed - *velocity) * (1. - (-dt / 35.).exp());
            }
        }
    }

    // Buttons start a full width away. A swipe or a reversal already covered
    // part of that distance, so keep both pictures at their current positions.
    pub(super) fn transition(&mut self, step: isize, now: Instant) -> Self {
        let (shift, _) = self.frame(now);
        let offset = (shift + step as f32).clamp(-1., 1.);
        let velocity = self.last_move_ms.and(self.velocity);
        Self { offset, velocity, released: Some(now), ..Self::default() }
    }

    fn settle(&mut self, ms: f64) {
        if let (Some(last), Some(speed)) = (self.last_move_ms, &mut self.velocity) {
            *speed *= (-((ms - last).max(0.) as f32) / 45.).exp();
        }
        self.released = Some(Instant::now());
    }

    pub(super) fn moving(&self) -> bool {
        self.offset != 0.
    }

    pub(super) fn frame(&mut self, now: Instant) -> (f32, bool) {
        let Some(start) = self.released else { return (self.offset, false) };
        let duration = 0.18 + 0.16 * self.offset.abs();
        let t = now.duration_since(start).as_secs_f32() / duration;
        if t >= 1. || self.offset == 0. {
            *self = Self::default();
            return (0., false);
        }
        // A Hermite tangent of 1.5 starts with zero acceleration and then
        // decelerates. Even a held swipe moves immediately. Buttons start at rest.
        let slope =
            self.velocity.map_or(0., |speed| (-speed * duration / self.offset).clamp(1.5, 2.5));
        let position = self.offset * (1. - t).powi(2) * (1. + (2. - slope) * t);
        (position, true)
    }
}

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
    s: &mut H,
    phase: FingerEvent,
    id: i32,
    pos: Point<f32>,
    ms: f64,
    window: &Window,
    cx: &mut Context<H>,
) -> bool {
    let handled = track(s, phase, id, pos, ms, window, cx);
    // A lifted finger is forgotten even when the gesture was ignored (the
    // layout changed or the file left the list), or later taps act as pinches.
    if !handled
        && matches!(phase, FingerEvent::Up | FingerEvent::Cancel)
        && let Some(v) = &mut s.lib_mut().viewer
        && v.touch.fingers.iter().any(|f| f.0 == id)
    {
        v.touch = Gesture::default();
    }
    handled
}

fn track<H: Host>(
    s: &mut H,
    phase: FingerEvent,
    id: i32,
    pos: Point<f32>,
    ms: f64,
    window: &Window,
    cx: &mut Context<H>,
) -> bool {
    let Some(v) = &s.lib().viewer else { return false };
    if v.info || !crate::library::is_compact(s, window) {
        return false;
    }
    if phase != FingerEvent::Down && !v.touch.fingers.iter().any(|f| f.0 == id) {
        return false;
    }
    let active_id = v.id;
    let Some(g) = current(s, window, cx) else { return false };
    if phase == FingerEvent::Down && (pos.y < g.top || pos.y >= g.top + g.h) {
        return false;
    }
    let lib = s.lib();
    let Some(i) = lib.items.iter().position(|m| m.id == active_id) else { return false };
    let has_next = i + 1 < lib.items.len();
    let fetch_more = !has_next
        && (lib.items.len() as u64) < lib.total
        && !lib.loading
        && !lib.viewer.as_ref().is_some_and(|v| v.requested_page);
    let Some(v) = &mut s.lib_mut().viewer else { return false };
    let delta = gesture(v, &g, phase, id, pos, ms);
    if phase == FingerEvent::Down {
        v.waiting_for_next = false;
        if v.touch.fingers.len() == 1 {
            v.slide.grab(Instant::now(), ms);
        } else {
            v.slide = Slide::default();
        }
    } else if phase == FingerEvent::Move
        && v.zoom.is_none()
        && v.touch.moved
        && let Some(start) = v.touch.start
    {
        let d = pos - start;
        let dx = if d.x.abs() > d.y.abs() || v.slide.offset != 0. { d.x } else { 0. };
        v.slide.drag(dx, g.w, if dx < 0. { has_next } else { i > 0 }, ms);
        if dx < 0. && fetch_more {
            v.requested_page = true;
            crate::library::search(s, true, cx);
        }
    } else if matches!(phase, FingerEvent::Up | FingerEvent::Cancel) {
        let offset = v.slide.offset;
        v.slide.settle(ms);
        if let Some(step) = delta.filter(|&d| offset * d as f32 <= 0.) {
            go(s, step, cx);
        }
    }
    cx.notify();
    true
}

fn gesture(
    v: &mut Viewer,
    g: &Geo,
    phase: FingerEvent,
    id: i32,
    pos: Point<f32>,
    ms: f64,
) -> Option<isize> {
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
        Geo {
            at: point(0., 0.),
            w: 360.,
            h: 532.,
            top: 56.,
            natural: Some(size(328., 500.)),
            pixels: None,
            upscale: true,
        }
    }

    #[test]
    fn swipe_keeps_both_frames_in_place_on_release_and_eases_to_rest() {
        let mut slide = Slide::default();
        slide.grab(Instant::now(), 0.);
        slide.drag(-90., 360., true, 100.);
        slide.settle(100.);
        assert_eq!(slide.offset, -0.25);
        let start = slide.released.unwrap();
        slide = slide.transition(1, start);
        assert_eq!(slide.frame(start), (0.75, true));
        let halfway = start + std::time::Duration::from_millis(150);
        let (offset, running) = slide.frame(halfway);
        assert!(running && offset > 0. && offset < 0.375);
        slide.grab(halfway, 250.);
        slide.drag(-36., 360., true, 275.);
        assert!((slide.offset - (offset - 0.1)).abs() < 0.001);
        slide.settle(275.);
        let end = slide.released.unwrap() + std::time::Duration::from_millis(300);
        assert_eq!(slide.frame(end), (0., false));
    }

    #[test]
    fn buttons_slide_in_both_directions_and_reverse_without_jumping() {
        let start = Instant::now();
        for step in [-1, 1] {
            let mut slide = Slide::default().transition(step, start);
            assert_eq!(slide.frame(start), (step as f32, true));
            let mid = start + std::time::Duration::from_millis(170);
            let (shift, running) = slide.frame(mid);
            assert!(running && (shift - step as f32 * 0.5).abs() < 0.001);
            let mut reverse = slide.transition(-step, mid);
            assert_eq!(reverse.frame(mid), (shift - step as f32, true));
            assert_eq!(slide.frame(start + std::time::Duration::from_millis(350)), (0., false));
        }
    }

    #[test]
    fn held_swipes_move_immediately_and_only_slow_down() {
        for (dx, step) in [(-120., 1), (120., -1), (-36., 0), (36., 0)] {
            let mut slide = Slide::default();
            slide.grab(Instant::now(), 0.);
            slide.drag(dx, 360., true, 80.);
            slide.settle(600.);
            let start = slide.released.unwrap();
            if step != 0 {
                slide = slide.transition(step, start);
            }
            let mut previous = slide.offset.abs();
            let mut last_distance = f32::INFINITY;
            for frame in 1..=22 {
                let time = start + std::time::Duration::from_millis(frame * 16);
                let x = slide.frame(time).0.abs();
                let distance = previous - x;
                if frame == 1 {
                    assert!(distance > previous * 0.06);
                }
                assert!(distance >= 0. && distance <= last_distance + 0.00001);
                last_distance = distance;
                previous = x;
            }
            assert_eq!(previous, 0.);
        }
    }

    #[test]
    fn release_velocity_is_continuous_and_fast_flicks_never_overshoot() {
        let start = Instant::now();
        for speed in [-5.0_f32, -40., 5., 40.] {
            let mut slide = Slide {
                offset: -0.75 * speed.signum(),
                velocity: Some(speed),
                released: Some(start),
                ..Default::default()
            };
            let mut prev = slide.offset;
            for ms in 1..=310 {
                let x = slide.frame(start + std::time::Duration::from_millis(ms)).0;
                if ms == 1 && speed.abs() == 5. {
                    assert!(((x - prev) * 1000. - speed).abs() < 0.03);
                }
                assert!(x.abs() <= prev.abs() && x * prev >= 0.);
                prev = x;
            }
            assert_eq!(prev, 0.);
        }
    }

    #[test]
    fn gallery_edge_resists_drag_and_returns_to_center() {
        let mut slide = Slide::default();
        slide.drag(180., 360., false, 100.);
        assert!(slide.offset > 0. && slide.offset < 0.1);
        slide.settle(100.);
        let end = slide.released.unwrap() + std::time::Duration::from_millis(300);
        assert_eq!(slide.frame(end), (0., false));
    }

    #[test]
    fn swipe_only_when_horizontal_and_fitted() {
        let mut v = Viewer::new(1);
        for (x, y, expected) in
            [(60., 310., Some(1)), (300., 310., Some(-1)), (100., 480., None), (155., 310., None)]
        {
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
