//! The library's own picture viewer (approved mockup «встроенный просмотрщик»):
//! the file over the whole window, fitted or zoomed and dragged, with the
//! neighbours one arrow away.

use crate::ui::TabStop as _;
use gpui_kit::component::{FocusTrapElement as _, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{MediaRecord, Platform, TagKind};
use likes_core::t;

use crate::fmt;
use crate::library::{Action, Host, Thumb};
use crate::palette::Palette;
use crate::ui::{self, Kind};

mod touch;
pub use touch::{FingerEvent, handle_touch};

pub struct Viewer {
    pub id: i64,
    /// None: fitted to the window; else 1.0 = one picture pixel per screen pixel.
    zoom: Option<f32>,
    /// Shift of the picture's centre from the stage's centre, in logical pixels.
    pan: Point<f32>,
    /// Mouse position and shift when a drag began.
    drag: Option<(Point<Pixels>, Point<f32>)>,
    /// Where the pointer went down, to tell a tap from a drag.
    press: Option<Point<Pixels>>,
    /// Phone: the bars hidden by a tap on the picture.
    bare: bool,
    /// Phone: the sheet with the file's tags and buttons.
    pub info: bool,
    touch: touch::Gesture,
    slide: touch::Slide,
    pub(crate) waiting_for_next: bool,
    /// A next page was requested for this viewer; cleared when one arrives.
    pub(crate) requested_page: bool,
}

impl Viewer {
    pub(crate) fn sliding(&self) -> bool {
        self.slide.moving()
    }

    pub fn new(id: i64) -> Self {
        Self {
            id,
            zoom: None,
            pan: point(0., 0.),
            drag: None,
            press: None,
            bare: false,
            info: false,
            touch: Default::default(),
            slide: Default::default(),
            waiting_for_next: false,
            requested_page: false,
        }
    }

    /// Another file takes this one's place (a different copy of the picture).
    pub(crate) fn show_file(&mut self, id: i64) {
        self.id = id;
        self.zoom = None;
        self.pan = point(0., 0.);
    }
}

const MAX_ZOOM: f32 = 8.;
const STEP: f32 = 1.25;
/// Space around a fitted picture.
const PAD: f32 = 16.;

/// The stage (between the bars) for the current window, and the picture's size at 100%.
#[derive(Clone, Copy)]
struct Geo {
    /// Where the viewer begins in the window: past the shadow drawn on Linux.
    at: Point<f32>,
    top: f32,
    w: f32,
    h: f32,
    /// Logical pixels at 100%, once the picture has loaded.
    natural: Option<Size<f32>>,
    /// The same in the file's own pixels.
    pixels: Option<Size<DevicePixels>>,
    /// Phone: small pictures fill the screen. On a computer they stay at 100%.
    upscale: bool,
}

impl Geo {
    /// A place in the window, counted from the middle of the stage.
    fn to_center(self, p: Point<Pixels>) -> Point<f32> {
        point(
            f32::from(p.x) - self.at.x - self.w / 2.,
            f32::from(p.y) - self.at.y - self.top - self.h / 2.,
        )
    }

    /// Fit the whole picture inside the padded stage, including on high-DPI screens.
    fn fit(&self) -> f32 {
        self.natural.map_or(1., |n| {
            let w = (self.w - 2. * PAD).max(1.);
            let h = (self.h - 2. * PAD).max(1.);
            let fit = (w / n.width).min(h / n.height);
            if self.upscale { fit } else { fit.min(1.) }
        })
    }

    fn double_tap_zoom(&self) -> f32 {
        let fit = self.fit();
        if fit < 1. { 1. } else { fit * 2. }
    }

    fn clamp(&self, pan: Point<f32>, z: f32) -> Point<f32> {
        let Some(n) = self.natural else { return point(0., 0.) };
        let lx = ((n.width * z - self.w) / 2.).max(0.);
        let ly = ((n.height * z - self.h) / 2.).max(0.);
        point(pan.x.clamp(-lx, lx), pan.y.clamp(-ly, ly))
    }
}

/// Heights of the top and bottom bars; a phone can hide both.
fn bars(compact: bool, bare: bool) -> (f32, f32) {
    match (compact, bare) {
        (true, true) => (0., 0.),
        (true, false) => (56., 68.),
        (false, _) => (60., 84.),
    }
}

fn geo<H: Host>(
    s: &H,
    src: Option<&ImageSource>,
    compact: bool,
    bare: bool,
    window: &Window,
    cx: &App,
) -> Geo {
    let (top, bottom) = bars(compact, bare);
    let area = crate::frame::area(window);
    let pixels = src.and_then(|x| s.image_size(x, cx)).filter(|n| n.width.0 > 0 && n.height.0 > 0);
    let sf = window.scale_factor();
    let natural = pixels.map(|n| size(n.width.0 as f32 / sf, n.height.0 as f32 / sf));
    Geo {
        at: area.origin.map(f32::from),
        top,
        w: f32::from(area.size.width),
        h: (f32::from(area.size.height) - top - bottom).max(80.),
        natural,
        pixels,
        upscale: compact,
    }
}

fn current<H: Host>(s: &mut H, window: &Window, cx: &mut Context<H>) -> Option<Geo> {
    let id = s.lib().viewer.as_ref()?.id;
    let m = s.lib().file(id)?.clone();
    let compact = crate::library::is_compact(s, window);
    let src = s.preview(&m, Thumb::Original, cx);
    let bare = s.lib().viewer.as_ref().is_some_and(|v| v.bare);
    Some(geo(s, src.as_ref(), compact, bare, window, cx))
}

/// Opens a file the way the settings say: here, or in the system's program.
pub fn open<H: Host>(s: &mut H, id: i64, window: &mut Window, cx: &mut Context<H>) {
    if s.builtin_viewer() {
        s.lib_mut().selected = Some(id);
        s.lib_mut().viewer = Some(Viewer::new(id));
        s.lib().viewer_focus.focus(window, cx);
        cx.notify();
        return;
    }
    let Some(m) = s.lib().file(id).cloned() else { return };
    if let Some(a) = s.actions(&m).into_iter().find(|a| a.id == "lib-open") {
        (a.run)(&ClickEvent::default(), window, cx);
    }
}

/// A file's buttons for the library: "Открыть" goes through [open].
pub fn page_actions<H: Host>(s: &H, m: &MediaRecord, cx: &mut Context<H>) -> Vec<Action> {
    let builtin = s.builtin_viewer();
    let id = m.id;
    s.actions(m)
        .into_iter()
        .map(|mut a| {
            if builtin && a.id == "lib-open" {
                a.run = Box::new(cx.listener(move |s: &mut H, _: &ClickEvent, window, cx| {
                    open(s, id, window, cx)
                }));
            }
            a
        })
        .collect()
}

pub fn close<H: Host>(s: &mut H) {
    s.lib_mut().viewer = None;
}

/// The next (1) or previous (-1) file; past the loaded ones, loads the next page.
pub fn go<H: Host>(s: &mut H, delta: isize, cx: &mut Context<H>) {
    let lib = s.lib();
    let Some(v) = &lib.viewer else { return };
    let n = lib.items.len();
    let Some(i) = lib.items.iter().position(|m| m.id == v.id) else { return };
    let j = i as isize + delta;
    if j < 0 {
        return;
    }
    if j as usize >= n {
        if (n as u64) < lib.total {
            let loading = lib.loading;
            if let Some(v) = &mut s.lib_mut().viewer {
                v.waiting_for_next = true;
            }
            if !loading {
                crate::library::search(s, true, cx);
            }
        }
        return;
    }
    let id = lib.items[j as usize].id;
    let lib = s.lib_mut();
    let Some(v) = &mut lib.viewer else { return };
    let slide = v.slide.transition(delta, web_time::Instant::now());
    *v = Viewer { bare: v.bare, slide, ..Viewer::new(id) };
    lib.selected = Some(id);
    crate::library::reveal(s, j as usize);
    cx.notify();
}

/// Zooms by a factor (None: back to fitted) around a point of the stage,
/// given from its centre (None: the centre).
fn zoom_by<H: Host>(s: &mut H, factor: Option<f32>, at: Option<Point<f32>>, g: &Geo) {
    let Some(v) = s.lib_mut().viewer.as_mut() else { return };
    let anchor = at.unwrap_or(point(0., 0.));
    transform(v, factor, anchor, anchor, g);
}

fn transform(v: &mut Viewer, factor: Option<f32>, from: Point<f32>, to: Point<f32>, g: &Geo) {
    if g.natural.is_none() {
        return;
    }
    let fit = g.fit();
    let cur = v.zoom.unwrap_or(fit);
    let Some(f) = factor else {
        v.zoom = None;
        v.pan = point(0., 0.);
        return;
    };
    let new = (cur * f).min(MAX_ZOOM.max(fit * 2.));
    if new <= fit * 1.0001 {
        v.zoom = None;
        v.pan = point(0., 0.);
        return;
    }
    let k = new / cur;
    let pan = to - (from - v.pan) * k;
    v.zoom = Some(new);
    v.pan = g.clamp(pan, new);
}

/// Keys while the viewer is open; false: not a viewer key.
pub fn key<H: Host>(s: &mut H, key: &str, window: &mut Window, cx: &mut Context<H>) -> bool {
    match key {
        "escape" => match s.lib_mut().viewer.as_mut() {
            Some(v) if v.info => v.info = false,
            _ => close(s),
        },
        "left" => go(s, -1, cx),
        "right" => go(s, 1, cx),
        "+" | "=" | "-" | "0" => {
            let Some(g) = current(s, window, cx) else { return true };
            let f = match key {
                "-" => Some(1. / STEP),
                "0" => None,
                _ => Some(STEP),
            };
            zoom_by(s, f, None, &g);
        }
        _ => return false,
    }
    true
}

fn round_button<H: Host>(
    id: &'static str,
    p: &Palette,
    icon: IconName,
    size: f32,
    cx: &mut Context<H>,
    f: impl Fn(&mut H, &mut Window, &mut Context<H>) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if size > 40. { size / 2. } else { 8. }))
        .border_1()
        .border_color(p.border)
        .bg(p.surf)
        .tab_to(p, p.surf)
        .cursor_pointer()
        .hover(|d| d.opacity(0.88))
        .child(ui::icon(icon, if size > 40. { 22. } else { 16. }, p.text))
        .on_click(cx.listener(move |s: &mut H, _: &ClickEvent, window, cx| {
            f(s, window, cx);
            cx.stop_propagation();
            cx.notify();
        }))
}

/// Both slides use identical geometry, including while the original is loading.
#[allow(clippy::too_many_arguments)]
fn picture<H: Host>(
    s: &H,
    m: &MediaRecord,
    src: Option<ImageSource>,
    g: &Geo,
    z: f32,
    pan: Point<f32>,
    x: f32,
    cx: &mut Context<H>,
) -> Vec<AnyElement> {
    let fitted = |src: ImageSource, w: f32, h: f32| {
        img(src).w(px(w)).h(px(h)).aspect_ratio(w / h).object_fit(ObjectFit::Contain)
    };
    let mut layers: Vec<AnyElement> = Vec::new();
    match (src, g.natural) {
        (Some(src), Some(nat)) => {
            let (dw, dh) = (nat.width * z, nat.height * z);
            layers.push(
                img(src)
                    .absolute()
                    .left(px(x + (g.w - dw) / 2. + pan.x))
                    .top(px((g.h - dh) / 2. + pan.y))
                    .w(px(dw))
                    .h(px(dh))
                    .into_any_element(),
            );
        }
        (src, _) => {
            let (w, h) = (g.w - 2. * PAD, g.h - 2. * PAD);
            // A fast swipe can outrun the original. Reuse an already decoded
            // grid image immediately, without requesting another preview.
            let cached = s
                .compact_ok()
                .then(|| s.preview(m, Thumb::Grid, cx))
                .flatten()
                .filter(|grid| s.image_size(grid, cx).is_some());
            if let Some(prev) = cached.or_else(|| s.preview(m, Thumb::Detail, cx)) {
                layers.push(
                    div()
                        .absolute()
                        .left(px(x + PAD))
                        .top(px(PAD))
                        .child(fitted(prev, w, h))
                        .into_any_element(),
                );
            }
            if let Some(src) = src {
                layers.push(
                    div()
                        .absolute()
                        .left(px(x + PAD))
                        .top(px(PAD))
                        .child(fitted(src, w, h))
                        .into_any_element(),
                );
            }
        }
    }
    layers
}

/// The viewer over the whole window, or None when it is closed.
pub fn render<H: Host>(
    s: &mut H,
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<H>,
) -> Option<AnyElement> {
    let id = s.lib().viewer.as_ref()?.id;
    let Some(m) = s.lib().file(id).cloned() else {
        close(s);
        return None;
    };
    // the picture that similar ones are shown for is not among them: nothing to go to
    let place = s.lib().items.iter().position(|m| m.id == id);
    let i = place.unwrap_or(0);
    let compact = crate::library::is_compact(s, window);
    // Fetch the next page of metadata before the last swipe. Do not retry
    // a failed speculative request on every render.
    let lib = s.lib();
    if compact
        && place.is_some()
        && i + 2 >= lib.items.len()
        && (lib.items.len() as u64) < lib.total
        && !lib.loading
        && !lib.viewer.as_ref()?.requested_page
    {
        s.lib_mut().viewer.as_mut()?.requested_page = true;
        crate::library::search(s, true, cx);
    }
    let src = s.preview(&m, Thumb::Original, cx);
    let bare0 = s.lib().viewer.as_ref().is_some_and(|v| v.bare);
    let g = geo(s, src.as_ref(), compact, bare0, window, cx);
    let (shift, animating) = s.lib_mut().viewer.as_mut()?.slide.frame(web_time::Instant::now());
    if animating {
        window.request_animation_frame();
    }
    let lib = s.lib();
    let v = lib.viewer.as_ref()?;
    let (zoom, pan, dragging, bare, info) =
        (v.zoom, v.pan, v.drag.is_some(), v.bare && compact, v.info && compact);
    let fit = g.fit();
    let z = zoom.unwrap_or(fit);
    let zoomed = zoom.is_some();
    let n = lib.items.len();
    let has_prev = i > 0;
    let has_next = place.is_some() && (i + 1 < n || (n as u64) < lib.total);
    let total = lib.total;
    let dark = p.text.l > 0.5;
    let backdrop: Hsla = if dark { rgb(0x0C0D10).into() } else { rgb(0xE6E8EC).into() };
    let bar = if dark { p.bg } else { p.surf };

    let offset = if zoomed { 0. } else { shift * g.w };
    let mut layers = picture(s, &m, src, &g, z, pan, offset, cx);
    if offset != 0. {
        let step = if offset < 0. { 1 } else { -1 };
        let next = place.and_then(|i| i.checked_add_signed(step));
        if let Some(other) = next.and_then(|j| s.lib().items.get(j)) {
            let source = s.preview(other, Thumb::Original, cx);
            let bounds = geo(s, source.as_ref(), compact, bare, window, cx);
            let x = offset + step as f32 * g.w;
            layers.extend(picture(s, other, source, &bounds, bounds.fit(), point(0., 0.), x, cx));
        }
    }

    let stage = div()
        .id("viewer-stage")
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .when(zoomed, |d| {
            d.cursor(if dragging { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
        })
        .children(layers)
        .on_scroll(cx.listener(move |s: &mut H, e: &ScrollEvent, _, cx| {
            let factor = match e.delta {
                ScrollDelta::Lines(l) if l.y != 0. => STEP.powf(l.y.signum()),
                ScrollDelta::Pixels(d) if f32::from(d.y) != 0. => 1.0025f32.powf(f32::from(d.y)),
                _ => return,
            };
            let at = g.to_center(e.position);
            zoom_by(s, Some(factor), Some(at), &g);
            cx.stop_propagation();
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s: &mut H, e: &MouseDownEvent, _, cx| {
                if let Some(v) = s.lib_mut().viewer.as_mut() {
                    v.press = Some(e.position);
                }
                if e.click_count == 2 {
                    // Toggle between fit and actual pixels, or double the fitted size if already enlarged.
                    let at = g.to_center(e.position);
                    let target = g.double_tap_zoom();
                    let f = if s.lib().viewer.as_ref().is_some_and(|v| v.zoom.is_none()) {
                        Some(target / fit)
                    } else {
                        None
                    };
                    zoom_by(s, f, Some(at), &g);
                } else if let Some(v) = s.lib_mut().viewer.as_mut()
                    && v.zoom.is_some()
                {
                    v.drag = Some((e.position, v.pan));
                }
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |s: &mut H, e: &MouseMoveEvent, _, cx| {
            let Some(v) = s.lib_mut().viewer.as_mut() else { return };
            let Some((start, pan0)) = v.drag else { return };
            if e.pressed_button != Some(MouseButton::Left) {
                v.drag = None;
                cx.notify();
                return;
            }
            let d = e.position - start;
            v.pan = g.clamp(
                point(pan0.x + f32::from(d.x), pan0.y + f32::from(d.y)),
                v.zoom.unwrap_or(1.),
            );
            cx.notify();
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |s: &mut H, e: &MouseUpEvent, _, cx| {
                if let Some(v) = s.lib_mut().viewer.as_mut() {
                    v.drag = None;
                    // phone: a tap shows or hides the bars; the second tap of a
                    // double tap undoes the first, so zooming leaves them as they were
                    let tap = v.press.take().is_some_and(|p0| {
                        let d = e.position - p0;
                        f32::from(d.x).abs() < 8. && f32::from(d.y).abs() < 8.
                    });
                    if compact && tap && e.click_count <= 2 {
                        v.bare = !v.bare;
                    }
                }
                cx.notify();
            }),
        )
        .when(!compact && has_prev, |d| {
            d.child(div().absolute().left(px(20.)).top(px(g.h / 2. - 24.)).child(round_button(
                "viewer-prev",
                p,
                IconName::ChevronLeft,
                48.,
                cx,
                |s, _, cx| go(s, -1, cx),
            )))
        })
        .when(!compact && has_next, |d| {
            d.child(div().absolute().right(px(20.)).top(px(g.h / 2. - 24.)).child(round_button(
                "viewer-next",
                p,
                IconName::ChevronRight,
                48.,
                cx,
                |s, _, cx| go(s, 1, cx),
            )))
        })
        .when(zoomed && !compact, |d| {
            d.child(
                div().absolute().top(px(16.)).left_0().right_0().flex().justify_center().child(
                    div()
                        .px(px(12.))
                        .py(px(6.))
                        .rounded_full()
                        .bg(bar)
                        .border_1()
                        .border_color(p.border)
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(t!(viewer.zoom_hint)),
                ),
            )
        })
        .when_some(minimap(s, p, &m, &g, z, pan, bar, compact, cx), |d, mm| d.child(mm));

    let name = crate::library::file_name(&m);
    let counter = place.map(|i| t!(viewer.position, i = i + 1, total = fmt::num(total)));
    let framed = crate::frame::shown(window);
    let corners = crate::frame::radii(window, cx);
    // next to the window's own cross a second one would invite mistakes
    let back = if framed { IconName::ArrowLeft } else { IconName::Close };
    let close_btn = round_button("viewer-close", p, back, 34., cx, |s, _, _| close(s)).occlude();
    let title = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(name))
        .children(counter.map(|c| div().text_size(px(12.)).text_color(p.muted).child(c)));
    let actions = s.actions(&m);

    let top = div()
        .h(px(g.top))
        .flex_none()
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(12.))
        .bg(bar)
        .border_b_1()
        .border_color(p.border)
        .rounded_tl(corners.top_left)
        .rounded_tr(corners.top_right)
        .when(framed, |d| crate::frame::draggable(d).pr(px(16. + crate::frame::BUTTONS)))
        .child(close_btn)
        .child(title);
    let top = if compact {
        top
    } else {
        let zoom_label =
            if zoomed { format!("{}%", (z * 100.).round()) } else { t!(viewer.zoom).to_string() };
        let small = |id: &'static str,
                     icon: IconName,
                     active: bool,
                     cx: &mut Context<H>,
                     f: fn(&mut H, &Geo)| {
            div()
                .id(id)
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .tab_to(p, p.surf)
                .cursor_pointer()
                .when(active, |d| d.bg(p.seg))
                .hover(|d| d.bg(p.seg))
                .child(ui::icon(icon, 16., p.text))
                .on_click(cx.listener(move |s: &mut H, _: &ClickEvent, _, cx| {
                    f(s, &g);
                    cx.notify();
                }))
        };
        let group = div()
            .occlude()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .p(px(3.))
            .rounded(px(10.))
            .border_1()
            .border_color(p.border)
            .bg(p.surf)
            .child(small("viewer-out", IconName::Minus, false, cx, |s, g| {
                zoom_by(s, Some(1. / STEP), None, g)
            }))
            .child(
                div()
                    .min_w(px(64.))
                    .flex()
                    .justify_center()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(zoom_label),
            )
            .child(small("viewer-in", IconName::Plus, false, cx, |s, g| {
                zoom_by(s, Some(STEP), None, g)
            }))
            .child(div().w(px(1.)).h(px(18.)).bg(p.border))
            .child(small("viewer-fit", IconName::Maximize, !zoomed, cx, |s, g| {
                zoom_by(s, None, None, g)
            }));
        let similar = crate::library::similar_button(s, p, "viewer-similar", &m, cx);
        top.child(group)
            .child(div().w(px(1.)).h(px(24.)).bg(p.border))
            .children(similar.map(|b| b.occlude()))
            .children(actions.into_iter().map(|a| {
                ui::button(
                    SharedString::from(format!("viewer-{}", a.id)),
                    p,
                    Kind::Normal,
                    Some(a.icon),
                    a.label,
                    a.run,
                )
                .occlude()
            }))
    };

    // tags and where the file came from
    let mut chips: Vec<_> = Vec::new();
    for kind in [TagKind::Character, TagKind::Fandom, TagKind::General] {
        chips.extend(
            m.tags
                .iter()
                .filter(|t| t.kind == kind)
                .map(|t| ui::tag_chip(p, t.kind, t.name.clone()).self_center()),
        );
    }
    let own = m.platform == Platform::LOCAL;
    let mut meta = if own { m.author.clone() } else { m.source.title().to_string() };
    if let Some(t) = m.downloaded_at {
        meta += &format!(" · {}", fmt::short_date(t.with_timezone(&chrono::Local)));
    }
    if let Some(px_) = g.pixels {
        meta += &format!(" · {} × {}", px_.width.0, px_.height.0);
    }
    if let Some(b) = m.size {
        meta += &format!(" · {}", fmt::bytes(b));
    }
    if !own {
        let folder = ui::folder_label(s.folders(), m.category.as_deref());
        meta += &t!(viewer.folder_part, folder = folder);
    }
    let has_chips = !chips.is_empty();
    let chip_row =
        div().h(px(24.)).flex().flex_wrap().gap(px(6.)).overflow_hidden().children(chips);
    let bottom = div()
        .h(px(bars(false, false).1))
        .flex_none()
        .px(px(if compact { 12. } else { 20. }))
        .py(px(10.))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(10.))
        .bg(bar)
        .border_t_1()
        .border_color(p.border)
        .rounded_bl(corners.bottom_left)
        .rounded_br(corners.bottom_right)
        .when(has_chips, |d| d.child(chip_row));
    let bottom = if compact {
        div()
            .h(px(bars(true, false).1))
            .flex_none()
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .bg(bar)
            .border_t_1()
            .border_color(p.border)
            .child(
                round_button("viewer-prev", p, IconName::ChevronLeft, 40., cx, |s, _, cx| {
                    go(s, -1, cx)
                })
                .when(!has_prev, |d| d.opacity(0.4)),
            )
            .child(
                ui::button(
                    "viewer-info",
                    p,
                    Kind::Normal,
                    Some(IconName::Info),
                    t!(viewer.details),
                    Box::new(cx.listener(|s: &mut H, _: &ClickEvent, _, cx| {
                        if let Some(v) = s.lib_mut().viewer.as_mut() {
                            v.info = true;
                        }
                        cx.notify();
                    })),
                )
                .flex_1()
                .h(px(40.))
                .justify_center(),
            )
            .children(
                crate::library::similar_button(s, p, "viewer-similar", &m, cx)
                    .map(|b| b.flex_1().h(px(40.)).justify_center()),
            )
            .child(
                round_button("viewer-next", p, IconName::ChevronRight, 40., cx, |s, _, cx| {
                    go(s, 1, cx)
                })
                .when(!has_next, |d| d.opacity(0.4)),
            )
    } else {
        bottom.child(
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .text_size(px(12.))
                .text_color(p.muted)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(post_link(p, &m, cx))
                        .child(div().min_w_0().truncate().child(meta)),
                )
                .child(div().flex_none().child(t!(viewer.keys_hint))),
        )
    };

    let sheet = info.then(|| info_sheet(s, p, &m, g.pixels, bar, cx));
    let focus = s.lib().viewer_focus.clone();
    // a button that went away (the first or the last file) took the focus with it
    if !focus.contains_focused(window, cx) {
        focus.focus(window, cx);
    }
    let root = div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .occlude()
        .bg(backdrop)
        .rounded_tl(corners.top_left)
        .rounded_tr(corners.top_right)
        .rounded_bl(corners.bottom_left)
        .rounded_br(corners.bottom_right)
        .flex()
        .flex_col()
        .when(!bare, |d| d.child(top))
        .child(stage)
        .when(!bare, |d| d.child(bottom))
        .when_some(sheet, |d, x| d.child(x))
        // Tab goes round inside the viewer, not into the page under it
        .focus_trap("viewer", &focus);
    Some(crate::library::keys(s, root, cx).into_any_element())
}

/// The service and the place the file came from; a click opens the post.
fn post_link<H: Host>(p: &Palette, m: &MediaRecord, cx: &mut Context<H>) -> Stateful<Div> {
    let place = crate::library::place_of(m.platform, m.community.as_deref(), &m.author);
    let link = div()
        .id("viewer-post")
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(p.text)
        .font_weight(FontWeight::SEMIBOLD)
        .child(crate::pages::brand::badge(m.platform, 18.).rounded(px(5.)))
        .child(place);
    let Some(url) = crate::library::post_url(m) else { return link };
    link.tab_to(p, p.surf)
        .cursor_pointer()
        .hover(|d| d.underline())
        .child(ui::icon(IconName::ExternalLink, 13., p.muted))
        .on_click(cx.listener(move |s: &mut H, _: &ClickEvent, _, _| s.open_url(&url)))
}

/// The whole picture small, with the part in view outlined (zoomed past the stage).
#[allow(clippy::too_many_arguments)]
fn minimap<H: Host>(
    s: &H,
    p: &Palette,
    m: &MediaRecord,
    g: &Geo,
    z: f32,
    pan: Point<f32>,
    bar: Hsla,
    compact: bool,
    cx: &mut Context<H>,
) -> Option<Div> {
    let nat = g.natural?;
    let (dw, dh) = (nat.width * z, nat.height * z);
    if compact || (dw <= g.w && dh <= g.h) {
        return None;
    }
    let src = s.preview(m, Thumb::Detail, cx)?;
    let (mut mw, mut mh) = (108., 108. * nat.height / nat.width);
    if mh > 144. {
        mh = 144.;
        mw = 144. * nat.width / nat.height;
    }
    let vw = (g.w / dw).min(1.) * mw;
    let vh = (g.h / dh).min(1.) * mh;
    let cxf = 0.5 - pan.x / dw;
    let cyf = 0.5 - pan.y / dh;
    Some(
        div()
            .absolute()
            .right(px(24.))
            .bottom(px(16.))
            .p(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .bg(bar)
            .child(
                div()
                    .relative()
                    .w(px(mw))
                    .h(px(mh))
                    .overflow_hidden()
                    .rounded(px(4.))
                    .child(img(src).w(px(mw)).h(px(mh)))
                    .child(
                        div()
                            .absolute()
                            .left(px(cxf * mw - vw / 2.))
                            .top(px(cyf * mh - vh / 2.))
                            .w(px(vw))
                            .h(px(vh))
                            .border_2()
                            .border_color(p.accent)
                            .rounded(px(3.)),
                    ),
            ),
    )
}

/// Phone: the file's tags, where it came from and its buttons, over the picture.
fn info_sheet<H: Host>(
    s: &H,
    p: &Palette,
    m: &MediaRecord,
    pixels: Option<Size<DevicePixels>>,
    bar: Hsla,
    cx: &mut Context<H>,
) -> Div {
    fn hide<H: Host>(cx: &mut Context<H>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(|s: &mut H, _: &ClickEvent, _, cx| {
            if let Some(v) = s.lib_mut().viewer.as_mut() {
                v.info = false;
            }
            cx.stop_propagation();
            cx.notify();
        })
    }
    let name = crate::library::file_name(m);
    let group = |title: &str, kinds: &[TagKind]| {
        let list: Vec<_> = m.tags.iter().filter(|t| kinds.contains(&t.kind)).take(30).collect();
        (!list.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.muted)
                        .child(title.to_string()),
                )
                .child(div().flex().flex_wrap().gap(px(6.)).children(
                    list.into_iter().map(|t| ui::wrapping_tag_chip(p, t.kind, t.name.clone())),
                ))
        })
    };
    let row = |k: &str, v: String| {
        div()
            .flex()
            .gap(px(12.))
            .text_size(px(13.))
            .child(div().w(px(96.)).flex_none().text_color(p.muted).child(k.to_string()))
            .child(div().flex_1().min_w_0().child(v))
    };
    let mut rows = Vec::new();
    if let Some(t) = m.downloaded_at {
        rows.push(row(t!(viewer.downloaded), fmt::short_date(t.with_timezone(&chrono::Local))));
    }
    let mut size_ = Vec::new();
    if let Some(n) = pixels {
        size_.push(format!("{} × {}", n.width.0, n.height.0));
    }
    if let Some(b) = m.size {
        size_.push(fmt::bytes(b));
    }
    if !size_.is_empty() {
        rows.push(row(t!(viewer.size), size_.join(" · ")));
    }
    rows.push(row(
        t!(storage.folder),
        ui::folder_label(s.folders(), m.category.as_deref()).to_string(),
    ));
    let actions = s.actions(m);
    let similar = crate::library::similar_button(s, p, "info-similar", m, cx)
        .map(|b| b.flex_grow(1.).h(px(44.)).justify_center());
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .child(
            div()
                .id("viewer-scrim")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .bg(hsla(0., 0., 0., 0.45))
                .on_click(hide(cx)),
        )
        .child(
            div()
                .id("viewer-sheet")
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .max_h(relative(0.8))
                .overflow_y_scroll()
                .occlude()
                .px(px(16.))
                .pt(px(8.))
                .pb(px(20.))
                .flex()
                .flex_col()
                .gap(px(16.))
                .bg(bar)
                .border_t_1()
                .border_color(p.border)
                .rounded_t(px(16.))
                .child(div().self_center().w(px(40.)).h(px(4.)).rounded(px(2.)).bg(p.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(
                            div()
                                .id("viewer-info-close")
                                .size(px(40.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(10.))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.surf)
                                .tab_to(p, p.surf)
                                .cursor_pointer()
                                .child(ui::icon(IconName::Close, 18., p.text))
                                .on_click(hide(cx)),
                        ),
                )
                .child(
                    crate::library::copies(p, m, true, cx)
                        .unwrap_or_else(|| crate::library::origin(p, m, true, cx)),
                )
                .children(crate::library::picture_text(s, p, m, true, cx))
                .children(group(
                    t!(viewer.characters_fandoms),
                    &[TagKind::Character, TagKind::Fandom],
                ))
                .children(group(t!(library.tags), &[TagKind::General]))
                .child(div().flex().flex_col().gap(px(8.)).children(rows))
                .child(div().flex().flex_wrap().gap(px(8.)).children(similar).children(
                    actions.into_iter().map(|a| {
                        ui::button(
                            SharedString::from(format!("viewer-{}", a.id)),
                            p,
                            Kind::Normal,
                            Some(a.icon),
                            a.label,
                            a.run,
                        )
                        .flex_grow(1.)
                        .h(px(44.))
                        .justify_center()
                    }),
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::{Geo, PAD, Size, point, size};

    fn stage(w: f32, h: f32, image: Size<f32>) -> Geo {
        Geo {
            at: point(0., 0.),
            w,
            h,
            top: 0.,
            natural: Some(image),
            pixels: None,
            upscale: w < 700.,
        }
    }

    #[test]
    fn phone_fits_small_portrait_to_width_and_can_zoom_further() {
        let image = size(466. / 3., 658. / 3.);
        let g = stage(375., 530., image);
        assert!((image.width * g.fit() - 343.).abs() < 0.001);
        assert!(image.height * g.fit() <= g.h - 2. * PAD);
        assert_eq!(g.double_tap_zoom(), 2. * g.fit());
    }

    #[test]
    fn wide_window_keeps_small_files_at_full_size_and_shrinks_large_ones() {
        let g = stage(1200., 832., size(200., 400.));
        assert_eq!(g.fit(), 1.);
        assert_eq!(g.double_tap_zoom(), 2.);
        let large = stage(1200., 832., size(1600., 3200.));
        assert_eq!(large.fit(), 0.25);
        assert_eq!(large.double_tap_zoom(), 1.);
    }
}
