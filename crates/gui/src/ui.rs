//! Small building blocks styled after the mockups.

use std::rc::Rc;

use gpui_kit::base::A11yDisabledExt as _;
use gpui_kit::component::{Icon, IconName, IconNamed as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use likes_core::model::DaemonStatus;
use likes_core::protocol::Request;
use likes_core::t;

use crate::palette::Palette;

pub type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// The frame of the element the keyboard is on: the accent colour round it, past a
/// gap in `under`, the colour around the element.
pub fn focus_ring(p: &Palette, under: Hsla) -> Vec<BoxShadow> {
    [(p.accent_text, 4.), (under, 2.)]
        .map(|(color, spread)| BoxShadow {
            color,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(spread),
            inset: false,
        })
        .to_vec()
}

/// Lets the keyboard reach something drawn here: Tab stops on it, Enter and Space
/// click it. A click with the mouse leaves the focus where it was.
pub trait TabStop: InteractiveElement + ParentElement + Sized {
    fn tab_to(self, p: &Palette, under: Hsla) -> Self {
        let ring = focus_ring(p, under);
        self.child(reveal_marker())
            .tab_index(0)
            .focus_visible(move |s| s.shadow(ring))
            .on_mouse_down(MouseButton::Left, |_, window, _| press_stop(window))
    }
}

thread_local! {
    static PRESSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The mouse went down on a stop, which does not take the focus.
fn press_stop(window: &mut Window) {
    window.prevent_default();
    PRESSED.set(true);
}

/// Whether the mouse went down on a stop since the last call. Something around the
/// stops asks this to take the focus itself.
pub fn stop_pressed() -> bool {
    PRESSED.take()
}

impl<T: InteractiveElement + ParentElement> TabStop for T {}

/// Tells the scrolling areas around where the element it is put in lies, so that
/// Tab brings it into view, as it does the components' own controls.
fn reveal_marker() -> impl IntoElement {
    div().id("reveal").absolute().top_0().left_0().size_full().a11y_disabled(false)
}

pub fn card(p: &Palette) -> Div {
    div().bg(p.surf).border_1().border_color(p.border).rounded(px(10.))
}

pub fn lbl(p: &Palette, text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).text_color(p.muted).font_weight(FontWeight::MEDIUM).child(text.into())
}

pub fn h1(text: impl Into<SharedString>) -> Div {
    div().text_size(px(22.)).font_weight(FontWeight::BOLD).child(text.into())
}

pub fn h2(text: impl Into<SharedString>) -> Div {
    div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn sub(p: &Palette, text: impl Into<SharedString>) -> Div {
    div().text_size(px(13.)).text_color(p.muted).child(text.into())
}

pub fn tag(text: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex_none()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .child(text.into())
}

/// The application icon.
pub fn app_logo(size: f32) -> Img {
    thread_local! {
        static LOGO: std::sync::Arc<Image> =
            std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, include_bytes!("../assets/app/icon-small.svg").to_vec()));
    }
    img(LOGO.with(|l| l.clone())).size(px(size)).flex_none()
}

pub fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

/// Icons of the same set that the components do not bring along.
#[derive(Clone, Copy)]
pub enum Extra {
    Plug,
    Puzzle,
    Shield,
    Key,
    Picture,
    Pictures,
    /// A picture looked for.
    Look,
}

pub fn extra_icon(name: Extra, size: f32, color: Hsla) -> Icon {
    let svg: &[u8] = match name {
        Extra::Plug => include_bytes!("../assets/icons/plug.svg"),
        Extra::Puzzle => include_bytes!("../assets/icons/puzzle.svg"),
        Extra::Shield => include_bytes!("../assets/icons/shield.svg"),
        Extra::Key => include_bytes!("../assets/icons/key.svg"),
        Extra::Picture => include_bytes!("../assets/icons/image.svg"),
        Extra::Pictures => include_bytes!("../assets/icons/images.svg"),
        Extra::Look => include_bytes!("../assets/icons/image-search.svg"),
    };
    Icon::default().data(svg).size(px(size)).text_color(color)
}

/// An icon of the menu.
pub enum NavIcon {
    Kit(IconName),
    /// The name of its file, for the browser client: it draws the phone's tabs itself.
    Extra(Extra, &'static str),
}

impl NavIcon {
    pub fn draw(self, size: f32, color: Hsla) -> Icon {
        match self {
            Self::Kit(name) => icon(name, size, color),
            Self::Extra(name, _) => extra_icon(name, size, color),
        }
    }

    pub fn path(self) -> SharedString {
        match self {
            Self::Kit(name) => name.path(),
            Self::Extra(_, path) => path.into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Normal,
    Primary,
    Danger,
    /// Stops what is going on.
    Cancel,
    /// The last step before something is gone.
    Delete,
}

pub fn button(
    id: impl Into<ElementId>,
    p: &Palette,
    kind: Kind,
    ic: Option<IconName>,
    label: impl Into<SharedString>,
    on_click: Handler,
) -> Stateful<Div> {
    pressable(button_face(id, p, kind, ic, label), p, on_click)
}

/// The narrow right part of a primary button, for the other ways to do the same.
pub fn arrow_button(id: impl Into<ElementId>, p: &Palette, on_click: Handler) -> Stateful<Div> {
    pressable(arrow_face(id, p), p, on_click)
}

/// The same part of a button that cannot be pressed now.
pub fn arrow_button_off(id: impl Into<ElementId>, p: &Palette) -> Stateful<Div> {
    arrow_face(id, p).opacity(0.55)
}

fn arrow_face(id: impl Into<ElementId>, p: &Palette) -> Stateful<Div> {
    let line = p.on_accent.opacity(0.35);
    div()
        .id(id.into())
        .flex_none()
        .h(px(34.))
        .px(px(9.))
        .rounded_r(px(7.))
        .bg(p.accent)
        .border_l_1()
        .border_color(line)
        .flex()
        .items_center()
        .child(icon(IconName::ChevronDown, 16., p.on_accent))
}

/// A button with one of the [`Extra`] icons.
pub fn extra_button(
    id: impl Into<ElementId>,
    p: &Palette,
    ic: Extra,
    label: impl Into<SharedString>,
    on_click: Handler,
) -> Stateful<Div> {
    let icon = extra_icon(ic, 16., p.text);
    pressable(button_with(id, p, Kind::Normal, |_| Some(icon), label), p, on_click)
}

/// A button that cannot be pressed now.
pub fn button_off(
    id: impl Into<ElementId>,
    p: &Palette,
    kind: Kind,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    button_face(id, p, kind, None, label).opacity(0.55)
}

fn pressable(face: Stateful<Div>, p: &Palette, on_click: Handler) -> Stateful<Div> {
    face.tab_to(p, p.surf).cursor_pointer().hover(|s| s.opacity(0.88)).on_click(on_click)
}

/// Stops work in progress; `stopping`: it was pressed already.
pub fn cancel_button(
    id: impl Into<ElementId>,
    p: &Palette,
    label: impl Into<SharedString>,
    stopping: bool,
    on_click: Handler,
) -> Stateful<Div> {
    if stopping {
        button_face(id, p, Kind::Cancel, None, t!(common.stopping)).opacity(0.55)
    } else {
        button(id, p, Kind::Cancel, Some(IconName::Close), label, on_click)
    }
}

/// Sorts every file again, or stops the sorting in progress.
pub fn resort_button(
    id: impl Into<ElementId>,
    p: &Palette,
    status: Option<&DaemonStatus>,
    label: impl Into<SharedString>,
    send: impl FnOnce(Request) -> Handler,
) -> Stateful<Div> {
    match status.filter(|s| s.sorting_total > 0 && s.sorting_cancellable) {
        Some(s) => {
            let send = send(Request::CancelSorting);
            cancel_button(id, p, t!(sorting.cancel), s.sorting_cancelling, send)
        }
        None => {
            let send = send(Request::Reclassify);
            button(id, p, Kind::Normal, Some(IconName::RefreshCw), label, send)
        }
    }
}

fn button_face(
    id: impl Into<ElementId>,
    p: &Palette,
    kind: Kind,
    ic: Option<IconName>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    button_with(id, p, kind, |fg| ic.map(|i| icon(i, 16., fg)), label)
}

fn button_with(
    id: impl Into<ElementId>,
    p: &Palette,
    kind: Kind,
    ic: impl FnOnce(Hsla) -> Option<Icon>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let (bg, border, fg) = match kind {
        Kind::Normal => (p.surf, p.border, p.text),
        Kind::Primary => (p.accent, p.accent, p.on_accent),
        Kind::Danger => (p.surf, p.border, p.danger),
        Kind::Cancel => (p.danger_bg, p.danger_border, p.danger),
        Kind::Delete => (p.delete, p.delete, p.on_accent),
    };
    div()
        .id(id.into())
        .flex_none()
        .h(px(34.))
        .px(px(14.))
        .rounded(px(7.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .children(ic(fg))
        .child(label.into())
}

pub fn link(
    id: impl Into<ElementId>,
    p: &Palette,
    label: impl Into<SharedString>,
    on_click: Handler,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .tab_to(p, p.surf)
        .rounded(px(4.))
        .text_size(px(13.))
        .text_color(p.accent_text)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(label.into())
        .on_click(on_click)
}

pub fn progress(p: &Palette, frac: f32) -> Div {
    progress_ahead(p, frac, 0.)
}

/// `ahead`: how far an earlier step of the same work has got, in a lighter color.
pub fn progress_ahead(p: &Palette, frac: f32, ahead: f32) -> Div {
    let part = |frac: f32, color| {
        div()
            .absolute()
            .left_0()
            .top_0()
            .h_full()
            .w(relative(frac.clamp(0., 1.)))
            .rounded_full()
            .bg(color)
    };
    div()
        .relative()
        .h(px(8.))
        .w_full()
        .rounded_full()
        .bg(p.track)
        .overflow_hidden()
        .when(ahead > frac, |d| d.child(part(ahead, p.accent.opacity(0.4))))
        .child(part(frac, p.accent))
}

/// Segmented control: one handler per option.
pub fn segmented(p: &Palette, id: &str, items: Vec<(SharedString, bool, Handler)>) -> Segmented {
    segmented_grid(p, id, items, 0)
}

/// Segmented control; `cols` > 0 lays the segments out in a grid of that many
/// columns. The highlight slides to the chosen segment.
pub fn segmented_grid(
    p: &Palette,
    id: &str,
    items: Vec<(SharedString, bool, Handler)>,
    cols: usize,
) -> Segmented {
    Segmented { p: *p, id: id.to_string(), items, shape: Shape::Grid(cols) }
}

/// Segmented control whose segments are as wide as their labels need and wrap to the
/// next line on a narrow phone. The highlight is painted from the places the segments
/// got in the same frame, so it also slides between lines and between widths.
pub fn segmented_wrap(
    p: &Palette,
    id: &str,
    items: Vec<(SharedString, bool, Handler)>,
) -> Segmented {
    Segmented { p: *p, id: id.to_string(), items, shape: Shape::Wrap }
}

#[derive(Clone, Copy)]
enum Shape {
    Grid(usize),
    Wrap,
}

#[derive(IntoElement)]
pub struct Segmented {
    p: Palette,
    id: String,
    items: Vec<(SharedString, bool, Handler)>,
    shape: Shape,
}

/// What the keyboard needs on one segment.
struct Keys {
    handlers: Rc<Vec<Handler>>,
    /// The control's one stop, carried by the chosen segment, so the focus
    /// goes along when the arrows choose another one.
    stop: FocusHandle,
    chosen: usize,
}

impl Keys {
    fn attach(&self, p: &Palette, i: usize, segment: Stateful<Div>) -> Stateful<Div> {
        let handlers = self.handlers.clone();
        let segment = segment
            .rounded(px(6.))
            .on_mouse_down(MouseButton::Left, |_, window, _| press_stop(window))
            .on_click(move |e, window, cx| handlers[i](e, window, cx));
        if i != self.chosen {
            return segment;
        }
        let handlers = self.handlers.clone();
        // the gap is of the highlight's colour, which the segment covers
        let ring = focus_ring(p, p.surf);
        segment
            .child(reveal_marker())
            .track_focus(&self.stop)
            .focus_visible(move |s| s.shadow(ring))
            .on_key_down(move |e, window, cx| {
                let next = match e.keystroke.key.as_str() {
                    "left" | "up" => i.checked_sub(1),
                    "right" | "down" => Some(i + 1).filter(|n| *n < handlers.len()),
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(n) = next {
                    handlers[n](&ClickEvent::default(), window, cx);
                }
            })
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("{}-focus", self.id));
        let stop = window.use_keyed_state(key, cx, |_, cx| cx.focus_handle().tab_stop(true));
        let chosen = self.items.iter().position(|(_, on, _)| *on).unwrap_or(0);
        let mut handlers = Vec::new();
        let items: Vec<(SharedString, bool)> = self
            .items
            .into_iter()
            .map(|(label, on, h)| {
                handlers.push(h);
                (label, on)
            })
            .collect();
        let keys = Keys { handlers: Rc::new(handlers), stop: stop.read(cx).clone(), chosen };
        match self.shape {
            Shape::Grid(cols) => draw_grid(&self.p, &self.id, items, cols, keys),
            Shape::Wrap => draw_wrap(&self.p, &self.id, items, keys),
        }
    }
}

/// Last and previous selection of each segmented control, for the sliding pill.
struct Slide {
    current: usize,
    previous: usize,
    /// Bumped on every change: a new animation id restarts the slide.
    epoch: usize,
}

thread_local! {
    static SLIDES: std::cell::RefCell<std::collections::HashMap<String, Slide>> = Default::default();
}

fn slide(id: &str, selected: usize) -> (usize, usize, usize) {
    SLIDES.with(|m| {
        let mut m = m.borrow_mut();
        let s = m.entry(id.to_string()).or_insert(Slide {
            current: selected,
            previous: selected,
            epoch: 0,
        });
        if s.current != selected {
            s.previous = s.current;
            s.current = selected;
            s.epoch += 1;
        }
        (s.previous, s.current, s.epoch)
    })
}

/// The slide is over: a control that is drawn anew later must not replay it.
fn settle(id: &str) {
    SLIDES.with(|m| {
        if let Some(s) = m.borrow_mut().get_mut(id) {
            s.previous = s.current;
        }
    });
}

fn slide_animation() -> Animation {
    Animation::new(std::time::Duration::from_millis(220)).with_easing(ease_out_quint())
}

fn draw_grid(
    p: &Palette,
    id: &str,
    items: Vec<(SharedString, bool)>,
    cols: usize,
    keys: Keys,
) -> Div {
    let n = items.len().max(1);
    let cols = if cols == 0 { n } else { cols.min(n) };
    let rows = n.div_ceil(cols);
    let selected = items.iter().position(|(_, on)| *on);
    let place = |i: usize| ((i % cols) as f32 / cols as f32, (i / cols) as f32 / rows as f32);
    let pill = selected.map(|to| {
        let (from, to, epoch) = slide(id, to);
        let (a, b) = (place(from), place(to));
        let key = id.to_string();
        div()
            .absolute()
            .w(relative(1. / cols as f32))
            .h(relative(1. / rows as f32))
            .rounded(px(6.))
            .bg(p.surf)
            .border_1()
            .border_color(p.border)
            .with_animation(
                ElementId::NamedInteger(SharedString::from(format!("{id}-pill")), epoch as u64),
                slide_animation(),
                move |d, t| {
                    if t >= 1. {
                        settle(&key);
                    }
                    d.left(relative(a.0 + (b.0 - a.0) * t)).top(relative(a.1 + (b.1 - a.1) * t))
                },
            )
    });
    let segments = items.into_iter().enumerate().map(|(i, (label, on))| {
        let segment = div()
            .id(SharedString::from(format!("{id}-{i}")))
            .when(cols == n, |d| d.flex_1())
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .text_color(if on { p.text } else { p.muted })
            .child(label);
        keys.attach(p, i, segment)
    });
    let inner = div().relative().w_full().children(pill);
    let inner = if cols == n {
        inner.flex().children(segments)
    } else {
        inner.grid().grid_cols(cols as u16).children(segments)
    };
    div().p(px(3.)).rounded(px(8.)).bg(p.seg).child(inner)
}

fn draw_wrap(p: &Palette, id: &str, items: Vec<(SharedString, bool)>, keys: Keys) -> Div {
    let places: std::rc::Rc<std::cell::RefCell<Vec<Bounds<Pixels>>>> = Default::default();
    let selected = keys.chosen;
    let (from, to, epoch) = slide(id, selected);
    let (key, seen, bg, border) = (id.to_string(), places.clone(), p.surf, p.border);
    let pill = div().absolute().top_0().left_0().size_full().with_animation(
        ElementId::NamedInteger(SharedString::from(format!("{id}-pill")), epoch as u64),
        slide_animation(),
        move |d, t| {
            if t >= 1. {
                settle(&key);
            }
            let seen = seen.clone();
            d.child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let seen = seen.borrow();
                        let (Some(a), Some(b)) = (seen.get(from), seen.get(to)) else { return };
                        let mix = |a: Pixels, b: Pixels| a + (b - a) * t;
                        let at = Bounds::new(
                            point(mix(a.origin.x, b.origin.x), mix(a.origin.y, b.origin.y)),
                            size(
                                mix(a.size.width, b.size.width),
                                mix(a.size.height, b.size.height),
                            ),
                        );
                        window.paint_quad(quad(at, px(6.), bg, px(1.), border, BorderStyle::Solid));
                    },
                )
                .size_full(),
            )
        },
    );
    let segments = items.into_iter().enumerate().map(|(i, (label, on))| {
        let segment = div()
            .id(SharedString::from(format!("{id}-{i}")))
            .flex_grow(1.)
            .min_w_0()
            .max_w_full()
            .min_h(px(32.))
            .px(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .text_color(if on { p.text } else { p.muted })
            .child(label);
        keys.attach(p, i, segment)
    });
    div().flex_none().w_full().rounded(px(8.)).bg(p.seg).child(
        div()
            .relative()
            .flex()
            .flex_wrap()
            .p(px(3.))
            .gap(px(2.))
            // the first child is the highlight itself
            .on_children_prepainted(move |b, _, _| {
                *places.borrow_mut() = b.into_iter().skip(1).collect()
            })
            .child(pill)
            .children(segments),
    )
}

pub fn row_divider(p: &Palette) -> Div {
    div().border_t_1().border_color(p.divider)
}

pub fn kpi(p: &Palette, label: &str, value: String, note: impl IntoElement) -> Div {
    card(p)
        .flex_1()
        .min_w(px(140.))
        .px(px(16.))
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(lbl(p, label.to_string()))
        .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(value))
        .child(note)
}

/// Small rounded label used for characters, fandoms and tags.
pub fn chip(text: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    chip_body(text, fg, bg).truncate()
}

fn chip_body(text: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex_none()
        .self_start()
        .max_w_full()
        .text_size(px(11.5))
        // a chip is exactly 20 px high: rows of chips have a fixed height in places
        .line_height(px(18.))
        .font_weight(FontWeight::MEDIUM)
        .px(px(7.))
        .py(px(1.))
        .rounded(px(9.))
        .bg(bg)
        .text_color(fg)
        .child(text.into())
}

/// Chip colored by what the tag is.
pub fn tag_chip(
    p: &Palette,
    kind: likes_core::model::TagKind,
    name: impl Into<SharedString>,
) -> Div {
    wrapping_tag_chip(p, kind, name).truncate()
}

pub fn wrapping_tag_chip(
    p: &Palette,
    kind: likes_core::model::TagKind,
    name: impl Into<SharedString>,
) -> Div {
    use likes_core::model::TagKind;
    match kind {
        TagKind::Character => chip_body(name, p.accent_text, p.accent_soft),
        TagKind::Fandom => chip_body(name, p.warn, p.warn_bg),
        TagKind::General => chip_body(name, p.muted, p.seg),
    }
}

/// A phrase looked for on the pictures: outlined, so it is not taken for a tag.
pub fn text_chip(p: &Palette, phrase: impl Into<SharedString>) -> Div {
    div()
        .max_w_full()
        .text_size(px(11.5))
        .line_height(px(18.))
        .font_weight(FontWeight::MEDIUM)
        .px(px(7.))
        .rounded(px(10.))
        .border_1()
        .border_color(p.border)
        .text_color(p.text)
        .child(text_icon(p, 11.).flex_none())
        .child(div().min_w_0().truncate().child(phrase.into()))
}

/// The sign of text on a picture.
pub fn text_icon(p: &Palette, size: f32) -> Div {
    // a "T" of plain bars: the shipped set of icons has none
    let line = (size / 9.).max(1.);
    let bar = || div().absolute().bg(p.muted).rounded(px(line / 2.));
    let (edge, inner) = (size * 0.14, size * 0.72);
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(bar().left(px(edge)).top(px(edge)).w(px(inner)).h(px(line)))
        .child(bar().left(px(edge)).top(px(edge)).w(px(line)).h(px(size * 0.22)))
        .child(bar().left(px(edge + inner - line)).top(px(edge)).w(px(line)).h(px(size * 0.22)))
        .child(bar().left(px((size - line) / 2.)).top(px(edge)).w(px(line)).h(px(inner)))
}

/// Text with parts of it marked, as with a highlighter.
pub fn marked(
    p: &Palette,
    text: impl Into<SharedString>,
    parts: Vec<std::ops::Range<usize>>,
) -> StyledText {
    let style = HighlightStyle {
        background_color: Some(p.mark_bg),
        color: Some(p.mark),
        ..Default::default()
    };
    StyledText::new(text).with_highlights(parts.into_iter().map(|r| (r, style)))
}

/// Folder name shown to the user for a stored category key.
pub fn folder_label(folders: &likes_core::config::FolderNames, key: Option<&str>) -> String {
    match key.and_then(likes_core::model::FolderKind::parse) {
        Some(f) => folders.get(f).to_string(),
        // downloaded without AI features; "unsorted" is how the statistics call it
        None => key
            .filter(|k| *k != "unsorted")
            .unwrap_or(likes_core::t!(library.no_folder))
            .to_string(),
    }
}

/// Folder name as a small grey pill.
pub fn folder_pill(p: &Palette, name: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(p.seg)
        .text_color(p.text)
        .child(name.into())
}

/// A small checkbox drawn like the mockups.
pub fn check_box(p: &Palette, on: bool) -> Div {
    div()
        .size(px(15.))
        .flex_none()
        .rounded(px(4.))
        .border_1()
        .border_color(if on { p.accent } else { p.switch_off })
        .when(on, |d| {
            d.bg(p.accent).flex().items_center().justify_center().child(icon(
                IconName::Check,
                11.,
                p.on_accent,
            ))
        })
}

/// A click handler that runs `f` on the view and redraws it.
pub fn on<V: 'static>(
    cx: &mut Context<V>,
    f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Handler {
    Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
        f(this, window, cx);
        cx.notify();
    }))
}
