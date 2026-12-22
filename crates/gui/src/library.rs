//! Library: search stored files by characters, fandoms, tags and folder.

use gpui_kit::component::IconName;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::IndexPath;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;

use likes_core::config::FolderNames;
use likes_core::model::{FolderKind, MediaCopy, MediaQuery, MediaRecord, Platform, SearchResult, TagCount, TagKind, TagRef};

use crate::fmt;
use crate::palette::Palette;
use crate::ui::{self, Kind, on};

/// Preview sizes a host is asked for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Thumb {
    /// Overview rows.
    Small,
    Grid,
    Detail,
    /// The file itself, for the viewer.
    Original,
}

pub type Then<H, T> = Box<dyn FnOnce(&mut H, Option<T>, &mut Context<H>)>;

/// What the page needs from the window or the browser client around it.
pub trait Host: Sized + 'static {
    fn lib(&self) -> &Library;
    fn lib_mut(&mut self) -> &mut Library;
    fn folders(&self) -> &FolderNames;
    fn platform_files(&self, platform: Platform) -> Option<u64>;
    /// Runs the search; `then` gets None when it failed.
    fn search(&mut self, query: MediaQuery, cx: &mut Context<Self>, then: Then<Self, SearchResult>);
    fn top_tags(&mut self, kind: TagKind, limit: usize, cx: &mut Context<Self>, then: Then<Self, Vec<TagCount>>);
    /// The picture to draw for a file, or None while it is not ready.
    fn preview(&self, m: &MediaRecord, size: Thumb, cx: &mut Context<Self>) -> Option<ImageSource>;
    /// Buttons under the file details (open, show in folder, post).
    fn actions(&self, m: &MediaRecord) -> Vec<Action>;
    fn open_url(&self, url: &str);
    /// Copies the original picture and says so.
    fn copy_picture(&mut self, m: &MediaRecord, cx: &mut Context<Self>);
    /// Copies the address of the post the picture came from.
    fn copy_link(&mut self, m: &MediaRecord, cx: &mut Context<Self>);
    /// Shows this copy of a picture instead of the current one; `then` gets its record.
    fn show_copy(&mut self, id: i64, cx: &mut Context<Self>, then: Then<Self, MediaRecord>);
    /// Gives every copy of a picture its own card; `then` gets None when it failed.
    fn separate_copies(&mut self, id: i64, cx: &mut Context<Self>, then: Then<Self, ()>);
    /// Width taken by everything beside the grid: sidebar, padding, panels.
    fn reserved_width(&self) -> f32;
    /// Pictures open in the library's own viewer, not the system's program.
    fn builtin_viewer(&self) -> bool {
        true
    }
    /// Size in pixels of a picture once it has loaded.
    fn image_size(&self, _src: &ImageSource, _cx: &App) -> Option<Size<DevicePixels>> {
        None
    }
    /// The page's scroll area keeps the side panels in view while scrolling.
    fn scroll(&self) -> Option<ScrollHandle> {
        None
    }
    /// Whether a narrow window gets the phone layout (only the browser has one).
    fn compact_ok(&self) -> bool {
        false
    }
    /// A touch screen: a low landscape window is a phone on its side.
    fn touch(&self) -> bool {
        false
    }
}

/// A button under a file (open it, show the post…), laid out by the view.
pub struct Action {
    pub id: &'static str,
    pub icon: IconName,
    pub label: &'static str,
    pub run: ui::Handler,
}

/// Below this width (in CSS px) the browser shows the phone layout.
const COMPACT_BELOW: f32 = 700.;
/// Space between the top of the window and the two pinned panels.
const STICKY_GAP: f32 = 16.;

pub fn is_compact<H: Host>(s: &H, window: &Window) -> bool {
    s.compact_ok() && (f32::from(window.viewport_size().width) < COMPACT_BELOW || (s.touch() && phone_landscape(window)))
}

pub(crate) fn phone_landscape(window: &Window) -> bool {
    let viewport = window.viewport_size();
    let (w, h) = (f32::from(viewport.width), f32::from(viewport.height));
    w > h && h <= 500. && w <= 1024.
}

const KINDS: [TagKind; 3] = [TagKind::Character, TagKind::Fandom, TagKind::General];
const FACET_TITLES: [&str; 4] = ["Сервисы", "Персонажи", "Фэндомы", "Теги"];
const PAGE: usize = 60;
const SORTS: [&str; 2] = ["Сначала новые", "Сначала старые"];
/// Folders offered in the filter, as in the mockup.
const FOLDERS: [Option<FolderKind>; 5] =
    [None, Some(FolderKind::Art), Some(FolderKind::Comics), Some(FolderKind::Memes), Some(FolderKind::Photos)];

pub struct Library {
    pub filters: Vec<TagRef>,
    pub folder: Option<FolderKind>,
    pub oldest_first: bool,
    pub(crate) platforms: Vec<Platform>,
    pub items: Vec<MediaRecord>,
    pub total: u64,
    pub selected: Option<i64>,
    /// Characters, fandoms, content tags: most used first.
    pub facets: [Vec<TagCount>; 3],
    pub expanded: [bool; 3],
    /// Search results and facets need reloading.
    pub stale: bool,
    /// Phone layout: the filters sheet is open on this tab.
    pub sheet: Option<usize>,
    /// Tags recognised in the search field after Enter, and the text left over;
    /// applied in render, which has the window.
    pending: Option<(Vec<TagRef>, String)>,
    /// A suggestion clicked in the search field; applied in render.
    pub pick: Option<TagRef>,
    pub(crate) loading: bool,
    /// The picture open in the library's own viewer.
    pub viewer: Option<crate::viewer::Viewer>,
    /// Bumped by every new search; answers to older ones are dropped, so a
    /// slow reply for one tag cannot overwrite the results for two.
    generation: u64,
    /// Results row top and height in scroll content coordinates.
    sticky_row: std::rc::Rc<std::cell::Cell<[f32; 2]>>,
    facets_height: std::rc::Rc<std::cell::Cell<f32>>,
    detail_height: std::rc::Rc<std::cell::Cell<f32>>,
    pub facets_scroll: ScrollHandle,
    /// Measured on the last frame: top of the cards in the scrolled content and their
    /// height. Cards far from the view are drawn without their picture, so the
    /// window does not keep every picture of a long list decoded.
    cards_box: std::rc::Rc<std::cell::Cell<[f32; 2]>>,
    /// Columns of the grid on the last frame, for moving up and down with the arrows.
    cols: std::cell::Cell<u16>,
    /// The page itself: arrows and Enter work while it has the focus (not the search field).
    pub(crate) focus: FocusHandle,
    input: Entity<InputState>,
    sort: Entity<SelectState<SearchableVec<SharedString>>>,
    _subs: Vec<Subscription>,
}

impl Library {
    pub fn new<H: Host>(window: &mut Window, cx: &mut Context<H>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Персонаж или тег…"));
        let sort = cx.new(|cx| {
            SelectState::new(SearchableVec::new(SORTS.iter().map(|s| SharedString::from(*s)).collect::<Vec<_>>()), Some(IndexPath::new(0)), window, cx)
        });
        let subs = vec![
            cx.subscribe(&input, |s: &mut H, _, ev: &InputEvent, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    let text = s.lib().input.read(cx).value().to_string();
                    let (tags, rest) = parse_query(s, &text);
                    if !tags.is_empty() {
                        s.lib_mut().pending = Some((tags, rest));
                    }
                    cx.notify();
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe(&sort, |s: &mut H, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(v)) = ev else { return };
                s.lib_mut().oldest_first = v.as_ref() == SORTS[1];
                search(s, false, cx);
            }),
        ];
        Self {
            filters: Vec::new(),
            folder: None,
            oldest_first: false,
            platforms: Vec::new(),
            items: Vec::new(),
            total: 0,
            selected: None,
            facets: Default::default(),
            expanded: [false; 3],
            stale: true,
            sheet: None,
            pending: None,
            pick: None,
            loading: false,
            viewer: None,
            generation: 0,
            sticky_row: Default::default(),
            facets_height: Default::default(),
            detail_height: Default::default(),
            facets_scroll: ScrollHandle::new(),
            cards_box: Default::default(),
            cols: std::cell::Cell::new(1),
            focus: cx.focus_handle(),
            input,
            sort,
            _subs: subs,
        }
    }

    pub fn has(&self, t: &TagRef) -> bool {
        self.filters.iter().any(|f| f.kind == t.kind && f.name.eq_ignore_ascii_case(&t.name))
    }
}

pub fn toggle<H: Host>(s: &mut H, t: TagRef, cx: &mut Context<H>) {
    let lib = s.lib_mut();
    if lib.has(&t) {
        lib.filters.retain(|f| !(f.kind == t.kind && f.name.eq_ignore_ascii_case(&t.name)));
    } else {
        lib.filters.push(t);
    }
    search(s, false, cx);
}

/// Loads the first page (or the next one with `more`).
pub fn search<H: Host>(s: &mut H, more: bool, cx: &mut Context<H>) {
    let offset = if more { s.lib().items.len() } else { 0 };
    load(s, offset, PAGE, cx);
}

/// Loads everything shown now again, so the place in the list stays.
fn reload<H: Host>(s: &mut H, cx: &mut Context<H>) {
    // 200 is the most the web API gives at once
    let limit = (s.lib().items.len() + 1).clamp(PAGE, 200);
    load(s, 0, limit, cx);
}

fn load<H: Host>(s: &mut H, offset: usize, limit: usize, cx: &mut Context<H>) {
    let more = offset > 0;
    let lib = s.lib_mut();
    lib.stale = false;
    lib.loading = true;
    lib.generation += 1;
    let generation = lib.generation;
    let query = MediaQuery {
        tags: lib.filters.clone(),
        folder: lib.folder,
        oldest_first: lib.oldest_first,
        // Keep single selections compatible with an already running older daemon.
        platform: match lib.platforms.as_slice() {
            [only] => Some(*only),
            _ => None,
        },
        platforms: lib.platforms.clone(),
        limit,
        offset,
    };
    s.search(
        query,
        cx,
        Box::new(move |s, res, cx| {
            let lib = s.lib_mut();
            if lib.generation != generation {
                return;
            }
            lib.loading = false;
            let advance = lib.viewer.as_mut().is_some_and(|v| std::mem::take(&mut v.waiting_for_next));
            if let Some(res) = res {
                let added = more && !res.items.is_empty();
                if added && let Some(v) = lib.viewer.as_mut() {
                    v.requested_page = false;
                }
                lib.total = res.total;
                if more {
                    lib.items.extend(res.items);
                } else {
                    lib.items = res.items;
                }
                if !lib.items.iter().any(|m| Some(m.id) == lib.selected) {
                    lib.selected = lib.items.first().map(|m| m.id);
                }
                if advance && added {
                    crate::viewer::go(s, 1, cx);
                }
            }
            cx.notify();
        }),
    );
}

pub fn refresh_facets<H: Host>(s: &mut H, cx: &mut Context<H>) {
    for (i, kind) in KINDS.into_iter().enumerate() {
        // every known tag, so the search field can suggest rare ones too
        s.top_tags(
            kind,
            20_000,
            cx,
            Box::new(move |s, t, cx| {
                if let Some(t) = t {
                    s.lib_mut().facets[i] = t;
                }
                cx.notify();
            }),
        );
    }
}

/// Known tags matching what is typed in the search field, best first.
/// Suggestions for the last comma-separated part of the search field.
fn suggestions<H: Host>(s: &H, cx: &App) -> Vec<TagRef> {
    let text = s.lib().input.read(cx).value().to_string();
    matches(s, text.rsplit(',').next().unwrap_or(""), 6)
}

fn norm(x: &str) -> String {
    x.trim().to_lowercase().replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Known tags matching `q`, best first.
fn matches<H: Host>(s: &H, q: &str, limit: usize) -> Vec<TagRef> {
    let q = norm(q);
    if q.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(u8, u64, TagRef)> = Vec::new();
    for (i, list) in s.lib().facets.iter().enumerate() {
        for t in list {
            let name = t.name.to_lowercase();
            let rank = if name == q {
                0
            } else if name.starts_with(&q) {
                1
            } else if name.split([' ', '_', '(', '-']).any(|w| w.starts_with(&q)) {
                2
            } else if q.chars().count() >= 4 && name.contains(&q) {
                3
            } else {
                continue;
            };
            let r = TagRef { kind: KINDS[i], name: t.name.clone() };
            if !s.lib().has(&r) {
                out.push((rank, t.files, r));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    out.into_iter().take(limit).map(|(_, _, r)| r).collect()
}

/// Turns typed text into tags: parts split by commas, and inside a part the
/// longest runs of words that name a known tag ("white rabbit rain" gives
/// White Rabbit and rain). A word that names nothing exactly takes the best
/// match that starts with it; words matching nothing are returned as text.
fn parse_query<H: Host>(s: &H, text: &str) -> (Vec<TagRef>, String) {
    let mut exact: HashMap<String, TagRef> = HashMap::new();
    for (i, list) in s.lib().facets.iter().enumerate() {
        for t in list {
            exact.entry(norm(&t.name)).or_insert_with(|| TagRef { kind: KINDS[i], name: t.name.clone() });
        }
    }
    let (mut tags, rest) = parse_with(text, &exact, |w| matches(s, w, 1).into_iter().next());
    tags.retain(|t| !s.lib().has(t));
    (tags, rest)
}

fn parse_with(text: &str, exact: &HashMap<String, TagRef>, fallback: impl Fn(&str) -> Option<TagRef>) -> (Vec<TagRef>, String) {
    let mut tags: Vec<TagRef> = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    let add = |t: TagRef, tags: &mut Vec<TagRef>| {
        if !tags.iter().any(|x| x.kind == t.kind && x.name == t.name) {
            tags.push(t);
        }
    };
    for part in text.split(',') {
        let part = norm(part);
        if part.is_empty() {
            continue;
        }
        let words: Vec<&str> = part.split(' ').collect();
        let mut i = 0;
        while i < words.len() {
            let found = (i + 1..=words.len().min(i + 6)).rev().find_map(|j| exact.get(&words[i..j].join(" ")).map(|t| (j, t.clone())));
            match found {
                Some((j, t)) => {
                    add(t, &mut tags);
                    i = j;
                }
                None => {
                    match fallback(words[i]).filter(|_| words[i].chars().count() >= 3) {
                        Some(t) => add(t, &mut tags),
                        None => rest.push(words[i].to_string()),
                    }
                    i += 1;
                }
            }
        }
    }
    (tags, rest.join(" "))
}

/// Called from render, which has the window: adds the tag chosen in the search field.
fn pick<H: Host>(s: &mut H, t: TagRef, window: &mut Window, cx: &mut Context<H>) {
    // a suggestion replaces the part being typed; earlier comma-separated parts stay
    let text = s.lib().input.read(cx).value().to_string();
    let keep = text.rsplit_once(',').map(|(a, _)| format!("{}, ", a.trim_end())).unwrap_or_default();
    let (mut tags, rest) = parse_query(s, keep.trim_end_matches([',', ' ']));
    tags.push(t);
    add_tags(s, tags, rest, window, cx);
}

fn add_tags<H: Host>(s: &mut H, tags: Vec<TagRef>, rest: String, window: &mut Window, cx: &mut Context<H>) {
    let input = s.lib().input.clone();
    input.update(cx, |i, cx| i.set_value(rest, window, cx));
    let lib = s.lib_mut();
    for t in tags {
        if !lib.has(&t) {
            lib.filters.push(t);
        }
    }
    search(s, false, cx);
}

pub fn render<H: Host>(s: &mut H, p: &Palette, window: &mut Window, cx: &mut Context<H>) -> AnyElement {
    if let Some(t) = s.lib_mut().pick.take() {
        pick(s, t, window, cx);
    }
    if let Some((tags, rest)) = s.lib_mut().pending.take() {
        add_tags(s, tags, rest, window, cx);
    }
    if s.lib().stale && !s.lib().loading {
        search(s, false, cx);
        refresh_facets(s, cx);
    }
    let sugg = suggestions(s, cx);
    let compact = is_compact(s, window);

    let chips: Vec<_> = s.lib().filters.iter().map(|f| {
        let t = f.clone();
        ui::tag_chip(p, f.kind, f.name.clone())
            .self_center()
            .flex()
            .items_center()
            .gap(px(4.))
            .py(px(2.))
            .child(
                div()
                    .id(SharedString::from(format!("rm-{}-{}", f.kind.as_str(), f.name)))
                    .cursor_pointer()
                    .child(ui::icon(IconName::Close, 11., p.muted))
                    .on_click(on(cx, move |s, _, cx| toggle(s, t.clone(), cx))),
            )
    }).collect();
    let search_box = div()
        .relative()
        .flex_1()
        .min_w_0()
        .child(
            ui::card(p)
                .min_h(px(38.))
                .px(px(10.))
                .py(px(4.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(ui::icon(IconName::Search, 15., p.muted))
                .children(chips)
                .child(div().flex_1().min_w(px(if compact { 80. } else { 120. })).child(Input::new(&s.lib().input).appearance(false))),
        )
        .when(!sugg.is_empty(), |d| {
            d.child(deferred(
                ui::card(p)
                    .absolute()
                    .top(px(42.))
                    .left_0()
                    .when(compact, |d| d.right_0())
                    .when(!compact, |d| d.w(px(320.)))
                    .py(px(4.))
                    .shadow_md()
                    .children(sugg.into_iter().enumerate().map(|(i, t)| {
                        let kind = match t.kind {
                            TagKind::Character => "персонаж",
                            TagKind::Fandom => "фэндом",
                            TagKind::General => "тег",
                        };
                        let tt = t.clone();
                        div()
                            .id(SharedString::from(format!("sugg-{i}")))
                            .px(px(12.))
                            .py(px(6.))
                            .flex()
                            .justify_between()
                            .cursor_pointer()
                            .hover(|d| d.bg(p.seg))
                            .child(div().text_size(px(13.)).child(t.name.clone()))
                            .child(div().text_size(px(12.)).text_color(p.muted).child(kind))
                            .on_click(on(cx, move |s: &mut H, _, _| s.lib_mut().pick = Some(tt.clone())))
                    })),
            ))
        });

    let folder_items = FOLDERS
        .iter()
        .map(|f| {
            let label: SharedString = match f {
                None => "Все".into(),
                Some(k) => s.folders().get(*k).to_string().into(),
            };
            let f = *f;
            let h = on(cx, move |s: &mut H, _, cx| {
                s.lib_mut().folder = f;
                search(s, false, cx);
            });
            (label, s.lib().folder == f, h)
        })
        .collect();

    // keys work as soon as the page opens, unless something else has the focus
    if window.focused(cx).is_none() {
        s.lib().focus.focus(window, cx);
    }
    if compact {
        let page = compact_page(s, p, search_box, window, cx);
        return keys(s, page, cx).into_any_element();
    }

    let toolbar = div()
        .flex()
        .gap(px(12.))
        .items_center()
        .child(search_box)
        .child(div().w(px(340.)).flex_none().child(ui::segmented(p, "lib-folder", folder_items)))
        .child(div().w(px(160.)).flex_none().child(Select::new(&s.lib().sort)));

    // Both panels pin at the same top edge but reach the row bottom independently.
    let sticky = s.lib().sticky_row.clone();
    let scroll = s.scroll();
    let [top, row_h] = sticky.get();
    let shift = scroll.as_ref().map_or(0., |h| {
        // Clamp overscroll before layout to avoid a one-frame jump at the end.
        let scrolled = (-f32::from(h.offset().y)).clamp(0., f32::from(h.max_offset().y).max(0.));
        (scrolled + STICKY_GAP - top).max(0.)
    });
    let measure_row = {
        let sticky = sticky.clone();
        canvas(
            move |b, window, _| {
                let Some(h) = scroll else { return };
                let top = f32::from(b.origin.y) - f32::from(h.bounds().origin.y) - f32::from(h.offset().y);
                let [old_top, old_h] = sticky.get();
                let row_h = f32::from(b.size.height);
                if (old_top - top).abs() > 0.5 || (old_h - row_h).abs() > 0.5 {
                    sticky.set([top, row_h]);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    };
    let tags = &s.lib().facets_scroll;
    // Reserve the page's bottom padding and the two 1px card borders.
    let max_height = (f32::from(window.viewport_size().height) - STICKY_GAP - crate::page::FRAME_PADDING_Y - 2.).max(1.);
    let facets = ui::card(p)
        .w(px(210.))
        .flex_none()
        .child(
            div().id("library-facets")
                .max_h(px(max_height))
                .overflow_y_scroll()
                .track_scroll(tags)
                .child(facets(s, p, cx)),
        )
        .child(div().absolute().top_0().left_0().right_0().bottom_0().child(Scrollbar::vertical(tags)));
    let body = div()
        .relative()
        .flex()
        .gap(px(14.))
        .items_start()
        .child(measure_row)
        .child(sticky_panel(facets, shift, row_h, s.lib().facets_height.clone()))
        .child(grid(s, p, columns(window, s.reserved_width()), false, cx))
        .child(sticky_panel(detail(s, p, cx), shift, row_h, s.lib().detail_height.clone()));

    let page = crate::page::frame()
        .child(crate::page::header(p, "Библиотека", "Поиск по персонажам, фэндомам и тегам", Vec::new()))
        .child(toolbar)
        .child(body);
    keys(s, page, cx).into_any_element()
}

fn sticky_panel(panel: Div, shift: f32, row_h: f32, height: std::rc::Rc<std::cell::Cell<f32>>) -> Div {
    let offset = shift.min((row_h - height.get()).max(0.));
    panel.relative().top(px(offset)).child(
        canvas(
            move |b, window, _| {
                let measured = f32::from(b.size.height);
                if (height.get() - measured).abs() > 0.5 {
                    height.set(measured);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

/// Arrows move the selection, Enter opens the selected file, Ctrl+C copies it and
/// Ctrl+Shift+C the link to its post. Only while the page itself has the focus: in
/// the search field the same keys work on the text.
fn keys<H: Host>(s: &H, page: Div, cx: &mut Context<H>) -> Div {
    let focus = s.lib().focus.clone();
    page.track_focus(&focus).on_key_down(cx.listener(move |s: &mut H, e: &KeyDownEvent, window, cx| {
        if !focus.is_focused(window) {
            return;
        }
        let mods = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        // the browser names the key by its letter in the current layout: Cyrillic "с" too
        if matches!(key, "c" | "с") && mods.secondary(cx) && !mods.alt {
            let lib = s.lib();
            let id = lib.viewer.as_ref().map(|v| v.id).or(lib.selected);
            let Some(m) = lib.items.iter().find(|m| Some(m.id) == id).cloned() else { return };
            if !e.is_held {
                if mods.shift { s.copy_link(&m, cx) } else { s.copy_picture(&m, cx) }
            }
            cx.stop_propagation();
            return;
        }
        if s.lib().viewer.is_some() {
            // shift is part of "+" on many layouts
            if mods.alt || mods.platform || !crate::viewer::key(s, key, window, cx) {
                return;
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if mods.modified() {
            return;
        }
        if key == "enter" {
            let lib = s.lib();
            let Some(id) = lib.selected.filter(|id| lib.items.iter().any(|m| m.id == *id)) else { return };
            crate::viewer::open(s, id, window, cx);
        } else if !step(s, key, cx) {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }))
}

/// Moves the selection by one card (left, right) or one row (up, down) and
/// scrolls it into view. Going down past the loaded cards loads the next page.
fn step<H: Host>(s: &mut H, key: &str, cx: &mut Context<H>) -> bool {
    let lib = s.lib();
    let n = lib.items.len();
    let cols = lib.cols.get().max(1) as usize;
    let delta: isize = match key {
        "left" => -1,
        "right" => 1,
        "up" => -(cols as isize),
        "down" => cols as isize,
        _ => return false,
    };
    if n == 0 {
        return true;
    }
    let next = match lib.items.iter().position(|m| Some(m.id) == lib.selected) {
        None => 0,
        Some(i) => {
            let j = i as isize + delta;
            if j < 0 {
                i
            } else if j as usize >= n {
                // last row is short: down goes to the last card; more to load: load it
                if (n as u64) < lib.total && !lib.loading {
                    search(s, true, cx);
                }
                if delta > 1 { n - 1 } else { i }
            } else {
                j as usize
            }
        }
    };
    let id = s.lib().items[next].id;
    s.lib_mut().selected = Some(id);
    reveal(s, next);
    true
}

/// Scrolls the page so the card's row is fully in view, measured from the last frame.
pub(crate) fn reveal<H: Host>(s: &H, i: usize) {
    let Some(h) = s.scroll() else { return };
    let lib = s.lib();
    let cols = lib.cols.get().max(1) as usize;
    let rows = lib.items.len().div_ceil(cols).max(1);
    let [top, height] = lib.cards_box.get();
    if height <= 0. {
        return;
    }
    let row_h = (height + CARD_GAP) / rows as f32;
    let y0 = top + (i / cols) as f32 * row_h;
    let y1 = y0 + row_h - CARD_GAP;
    let view_h = f32::from(h.bounds().size.height);
    let scrolled = -f32::from(h.offset().y);
    const PAD: f32 = 16.;
    let want = if y0 - PAD < scrolled {
        y0 - PAD
    } else if y1 + PAD > scrolled + view_h {
        y1 + PAD - view_h
    } else {
        return;
    };
    let max = f32::from(h.max_offset().y).max(0.);
    h.set_offset(point(h.offset().x, px(-want.clamp(0., max))));
}

/// The phone layout: search, folders, a filters button, two columns of cards.
fn compact_page<H: Host>(s: &mut H, p: &Palette, search_box: Div, window: &Window, cx: &mut Context<H>) -> Div {
    let folders = std::iter::once(None).chain(FolderKind::ALL.iter().map(|k| Some(*k))).enumerate().map(|(i, f)| {
        let label: SharedString = match f {
            None => "Все".into(),
            Some(k) => s.folders().get(k).to_string().into(),
        };
        let on_now = s.lib().folder == f;
        div()
            .id(SharedString::from(format!("m-folder-{i}")))
            .flex_grow(1.)
            .min_w_0()
            .max_w_full()
            .min_h(px(32.))
            .px(px(8.))
            .justify_center()
            .flex()
            .items_center()
            .rounded(px(6.))
            .text_size(px(13.))
            .font_weight(if on_now { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .cursor_pointer()
            .when(on_now, |d| d.bg(p.surf).text_color(p.text).border_1().border_color(p.border))
            .when(!on_now, |d| d.text_color(p.muted))
            .child(label)
            .on_click(on(cx, move |s: &mut H, _, cx| {
                s.lib_mut().folder = f;
                search(s, false, cx);
            }))
    });
    let strip = div()
        .id("m-folders")
        .flex_none()
        .w_full()
        .rounded(px(8.))
        .bg(p.seg)
        .child(div().flex().flex_wrap().p(px(3.)).gap(px(2.)).children(folders));

    let n = s.lib().filters.len() + s.lib().platforms.len();
    let filters = ui::button(
        "m-filters",
        p,
        Kind::Normal,
        Some(IconName::Settings2),
        "Фильтры",
        on(cx, |s: &mut H, _, _| s.lib_mut().sheet = Some(0)),
    )
    .px(px(9.))
    .gap(px(5.))
    .h(px(40.))
    .justify_center()
    .when(n > 0, |d| {
        d.child(
            div()
                .min_w(px(18.))
                .h(px(18.))
                .px(px(5.))
                .rounded_full()
                .bg(p.accent)
                .text_color(p.on_accent)
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .flex()
                .items_center()
                .justify_center()
                .child(n.to_string()),
        )
    });
    let w = f32::from(window.viewport_size().width) - 32.;
    let cols = ((w + 10.) / 180.).floor().clamp(2., 4.) as u16;
    div()
        .px(px(16.))
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .min_h_full()
        // flex_1 widens it in the desktop toolbar; in this column it would grow tall
        .child(search_box.flex_none())
        .child(strip)
        .child(div().flex().gap(px(8.)).items_center().flex_wrap().child(filters).child(div().flex_1().min_w(px(152.)).child(Select::new(&s.lib().sort))))
        .child(grid(s, p, cols, true, cx))
}

/// Phone layout: the filters sheet or the open file, drawn over the page by the host.
pub fn overlay<H: Host>(s: &mut H, p: &Palette, window: &mut Window, cx: &mut Context<H>) -> Option<AnyElement> {
    if s.lib().viewer.is_some()
        && let Some(v) = crate::viewer::render(s, p, window, cx)
    {
        return Some(v);
    }
    if !is_compact(s, window) {
        return None;
    }
    let tab = s.lib().sheet?;
    Some(sheet(s, p, tab, window, cx).into_any_element())
}

fn sheet<H: Host>(s: &H, p: &Palette, tab: usize, window: &Window, cx: &mut Context<H>) -> Div {
    let landscape = phone_landscape(window);
    let wide = f32::from(window.viewport_size().width) >= 500.;
    let lib = s.lib();
    let tabs = FACET_TITLES
        .into_iter()
        .enumerate()
        .map(|(i, t)| (SharedString::from(t), i == tab, on(cx, move |s: &mut H, _, _| s.lib_mut().sheet = Some(i))))
        .collect();
    let rows = if tab == 0 { platform_rows(s, p, true, cx) } else { tag_rows(s, p, tab - 1, 150, true, cx) };
    let found = format!("Показать ({})", fmt::num(lib.total));
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .occlude()
        .child(
            div()
                .id("m-scrim")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .bg(hsla(0., 0., 0., 0.5))
                .on_click(on(cx, |s: &mut H, _, _| s.lib_mut().sheet = None)),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(relative(if landscape { 1. } else { 0.78 }))
                .occlude()
                .bg(p.surf)
                .rounded_t(px(16.))
                .flex()
                .flex_col()
                .child(div().flex().justify_center().pt(px(8.)).pb(px(2.)).child(div().w(px(36.)).h(px(4.)).rounded_full().bg(p.border)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(px(16.))
                        .pt(px(6.))
                        .pb(px(10.))
                        .child(div().flex_1().min_w_0().text_size(px(17.)).font_weight(FontWeight::BOLD).child("Фильтры"))
                        .child(
                            div()
                                .id("m-sheet-close")
                                .flex_none()
                                .size(px(40.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(ui::icon(IconName::Close, 18., p.text))
                                .on_click(on(cx, |s: &mut H, _, _| s.lib_mut().sheet = None)),
                        ),
                )
                .child(div().id("m-tabs").mx(px(16.)).flex_none().child(ui::segmented_grid(p, "m-tab", tabs, if wide { 4 } else { 2 })))
                .child(
                    div()
                        .id("m-sheet-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(16.))
                        .py(px(6.))
                        .flex()
                        .flex_col()
                        .when(rows.is_empty(), |d| d.child(ui::sub(p, "Пока нет").pt(px(12.))))
                        .children(rows),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .px(px(16.))
                        .pt(px(if landscape { 6. } else { 12. }))
                        .pb(px(if landscape { 6. } else { 20. }))
                        .border_t_1()
                        .border_color(p.border)
                        .child(
                            ui::button("m-reset", p, Kind::Normal, None, "Сбросить", on(cx, |s: &mut H, _, cx| {
                                s.lib_mut().filters.clear();
                                s.lib_mut().platforms.clear();
                                search(s, false, cx);
                            }))
                            .flex_1()
                            .h(px(40.))
                            .justify_center(),
                        )
                        .child(
                            ui::button("m-apply", p, Kind::Primary, None, found, on(cx, |s: &mut H, _, _| s.lib_mut().sheet = None))
                                .flex_grow(2.)
                                .flex_shrink(1.)
                                .flex_basis(relative(0.))
                                .h(px(40.))
                                .justify_center(),
                        ),
                ),
        )
}

/// Name, where the file came from, and its tags (the detail panel).
fn file_info<H: Host>(s: &H, p: &Palette, m: &MediaRecord, title_size: f32, cx: &mut Context<H>) -> Vec<Div> {
    let name = m
        .path
        .as_deref()
        .map(|x| x.rsplit(['/', '\\']).next().unwrap_or(x).to_string())
        .unwrap_or_default();
    let place = match (&m.community, m.platform) {
        (Some(c), _) => format!("r/{c}"),
        (None, likes_core::model::Platform::X) => format!("@{}", m.author),
        (None, _) => m.platform.title().to_string(),
    };
    let mut meta = format!("{place} · {}", m.source.title());
    if let Some(t) = m.downloaded_at {
        meta += &format!(" · {}", fmt::short_date(t.with_timezone(&chrono::Local)));
    }
    if let Some(b) = m.size {
        meta += &format!(", {}", fmt::bytes(b));
    }
    let group = |title: &str, kind: TagKind, limit: usize| {
        let list: Vec<_> = m.tags.iter().filter(|t| t.kind == kind).take(limit).collect();
        (!list.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
                .child(div().flex().flex_wrap().gap(px(5.)).children(list.into_iter().map(|t| ui::tag_chip(p, t.kind, t.name.clone()))))
        })
    };
    let mut out = vec![
        div().text_size(px(title_size)).font_weight(FontWeight::SEMIBOLD).overflow_hidden().child(name),
        div()
            .text_size(px(12.))
            .text_color(p.muted)
            .child(meta)
            .child(div().child(format!("Папка: {}", ui::folder_label(s.folders(), m.category.as_deref())))),
    ];
    out.extend(copies(p, m, false, cx));
    out.extend(group("Персонажи", TagKind::Character, 12));
    out.extend(group("Фэндом", TagKind::Fandom, 4));
    out.extend(group("Теги", TagKind::General, 16));
    out
}

fn place_of(c: &MediaCopy) -> String {
    match &c.community {
        Some(r) => format!("r/{r}"),
        None if c.platform == Platform::Reddit => format!("u/{}", c.author),
        None => format!("@{}", c.author),
    }
}

/// "3750×5000, 8,7 МБ"
fn dimensions(c: &MediaCopy) -> String {
    let pixels = c.width.zip(c.height).map(|(w, h)| format!("{w}×{h}"));
    pixels.into_iter().chain(c.size.map(fmt::bytes)).collect::<Vec<_>>().join(", ")
}

/// Every post a picture came from, with a choice of the one to show.
pub(crate) fn copies<H: Host>(p: &Palette, m: &MediaRecord, compact: bool, cx: &mut Context<H>) -> Option<Div> {
    if m.copies.len() < 2 {
        return None;
    }
    let (tile, corner, text, line, hit, glyph, pad) =
        if compact { (28., 8., 14., 20., 40., 18., 10.) } else { (24., 6., 12., 17., 28., 15., 8.) };
    let shown = m.id;
    let rows: Vec<Div> = m.copies.iter().enumerate().map(|(i, c)| {
        let id = c.id;
        let state = if c.shown {
            div().flex().items_center().gap(px(4.)).text_color(p.muted)
                .child(ui::icon(IconName::Check, text + 1., p.muted))
                .child("В библиотеке")
                .into_any_element()
        } else if c.exact {
            div().text_color(p.muted).child("Точная копия").into_any_element()
        } else {
            let click = on(cx, move |s: &mut H, _, cx| {
                s.show_copy(id, cx, Box::new(move |s, new, cx| {
                    let Some(new) = new else { return };
                    // the card keeps its place, only the file behind it changes
                    let lib = s.lib_mut();
                    if let Some(old) = lib.items.iter_mut().find(|m| m.id == shown) {
                        *old = new;
                    }
                    if lib.selected == Some(shown) {
                        lib.selected = Some(id);
                    }
                    if let Some(v) = lib.viewer.as_mut().filter(|v| v.id == shown) {
                        v.show_file(id);
                    }
                    cx.notify();
                }));
            });
            div().flex().child(ui::link(SharedString::from(format!("copy-show-{id}")), p, "Показывать эту", click)
                .text_size(px(text)).font_weight(FontWeight::MEDIUM)).into_any_element()
        };
        let post = link_of(c.permalink.as_deref()).map(|url| {
            div()
                .id(SharedString::from(format!("copy-post-{id}")))
                .size(px(hit))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corner))
                .cursor_pointer()
                .hover(|d| d.bg(p.side))
                .child(ui::icon(IconName::ExternalLink, glyph, p.muted))
                .on_click(on(cx, move |s: &mut H, _, _| s.open_url(&url)))
        });
        div()
            .flex()
            .items_start()
            .gap(px(10.))
            .py(px(pad))
            .when(i > 0, |d| d.border_t_1().border_color(p.divider))
            .child(crate::pages::accounts::badge(c.platform, tile).rounded(px(corner)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(text))
                    .line_height(px(line))
                    .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(place_of(c)))
                    .child(div().text_color(p.muted).child(dimensions(c)))
                    .child(state),
            )
            .children(post)
    }).collect();
    // exact copies are one file: there is nothing to put on another card
    let separate = (m.copies.iter().filter(|c| !c.exact).count() > 1).then(|| {
        let click = on(cx, move |s: &mut H, _, cx| {
            s.separate_copies(shown, cx, Box::new(|s, done, cx| {
                if done.is_some() {
                    reload(s, cx);
                    refresh_facets(s, cx);
                }
            }));
        });
        div().flex().pt(px(pad)).border_t_1().border_color(p.divider).line_height(px(line)).child(
            ui::link("copies-separate", p, "Показывать отдельно", click).text_size(px(text)).font_weight(FontWeight::MEDIUM),
        )
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).mb(px(4.)).child("Копии"))
            .children(rows)
            .children(separate),
    )
}

fn facet_row(p: &Palette, compact: bool, id: String, label: String, checked: bool, files: Option<u64>, click: ui::Handler) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .cursor_pointer()
        .when(compact, |d| d.min_h(px(44.)).py(px(6.)).flex_none().gap(px(12.)).text_size(px(15.)))
        .when(!compact, |d| d.py(px(3.)).gap(px(8.)).text_size(px(13.)))
        .child(ui::check_box(p, checked).when(compact, |d| d.size(px(20.)).rounded(px(5.))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(!compact, |d| d.truncate())
                .when(checked, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(label),
        )
        .when_some(files, |d, n| {
            d.child(div().flex_none().text_size(px(if compact { 13. } else { 12. })).text_color(p.muted).child(fmt::num(n)))
        })
        .on_click(click)
}

fn platform_rows<H: Host>(s: &H, p: &Palette, compact: bool, cx: &mut Context<H>) -> Vec<Stateful<Div>> {
    // A service with no files filters nothing; a ticked one stays so it can be unticked.
    Platform::ALL.into_iter().filter(|&platform| {
        s.lib().platforms.contains(&platform) || s.platform_files(platform) != Some(0)
    }).map(|platform| {
        let checked = s.lib().platforms.contains(&platform);
        let click = on(cx, move |s: &mut H, _, cx| {
            let selected = &mut s.lib_mut().platforms;
            if let Some(i) = selected.iter().position(|&item| item == platform) {
                selected.remove(i);
            } else {
                selected.push(platform);
            }
            search(s, false, cx);
        });
        facet_row(p, compact, format!("facet-platform-{}", platform.as_str()), platform.title().into(), checked, s.platform_files(platform), click)
    }).collect()
}

fn tag_rows<H: Host>(s: &H, p: &Palette, i: usize, limit: usize, compact: bool, cx: &mut Context<H>) -> Vec<Stateful<Div>> {
    let kind = KINDS[i];
    s.lib().facets[i].iter().take(limit).map(|t| {
        let r = TagRef { kind, name: t.name.clone() };
        let checked = s.lib().has(&r);
        let click = on(cx, move |s: &mut H, _, cx| toggle(s, r.clone(), cx));
        facet_row(p, compact, format!("facet-{}-{}", kind.as_str(), t.name), t.name.clone(), checked, Some(t.files), click)
    }).collect()
}

fn facets<H: Host>(s: &H, p: &Palette, cx: &mut Context<H>) -> Div {
    let rows = platform_rows(s, p, false, cx);
    let services = div().flex().flex_col().gap(px(2.))
        .child(ui::lbl(p, FACET_TITLES[0]).mb(px(4.)))
        .when(rows.is_empty(), |d| d.child(ui::sub(p, "Пока нет").text_size(px(12.))))
        .children(rows);
    let tags = s.lib().facets.iter().enumerate().map(|(i, list)| {
        let lib = s.lib();
        let shown = if lib.expanded[i] { 50 } else { 6 };
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .mt(px(10.))
            .child(ui::lbl(p, FACET_TITLES[i + 1]).mb(px(4.)))
            .when(list.is_empty(), |d| d.child(ui::sub(p, "Пока нет").text_size(px(12.))))
            .children(tag_rows(s, p, i, shown, false, cx))
            .when(list.len() > 6, |d| {
                let label = if lib.expanded[i] { "Свернуть" } else { "Показать все" };
                d.child(
                    div().pt(px(2.)).child(
                        ui::link(SharedString::from(format!("more-{i}")), p, label, on(cx, move |s: &mut H, _, _| s.lib_mut().expanded[i] = !s.lib().expanded[i]))
                            .text_size(px(12.))
                            .underline(),
                    ),
                )
            })
    });
    div().w_full().flex_none().px(px(16.)).py(px(14.)).flex().flex_col().gap(px(4.))
        .child(services)
        .children(tags)
}

/// Cards about 170–230 px wide, however wide the window is.
fn columns(window: &Window, reserved: f32) -> u16 {
    // page padding, facets, detail panel and the gaps between them, plus the host's own
    let side = reserved + 64. + 210. + 270. + 28.;
    let w = f32::from(window.viewport_size().width) - side;
    ((w + 10.) / 210.).floor().clamp(2., 8.) as u16
}

fn grid<H: Host>(s: &H, p: &Palette, cols: u16, compact: bool, cx: &mut Context<H>) -> Div {
    let lib = s.lib();
    let found = format!("{} {}", fmt::num(lib.total), fmt::plural(lib.total, ["файл", "файла", "файлов"]));
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .gap(px(4.))
                .text_size(px(13.))
                .text_color(p.muted)
                .child("Найдено")
                .child(div().font_weight(FontWeight::BOLD).text_color(p.text).child(found)),
        )
        .when(lib.items.is_empty() && !lib.loading, |d| d.child(ui::sub(p, "Ничего не нашлось. Уберите часть фильтров.")))
        .child({
            lib.cols.set(cols);
            let near = near_view(s, cols);
            let cards_box = lib.cards_box.clone();
            let scroll = s.scroll();
            // The opaque viewer covers the entire grid. Keep its scroll extent
            // without rebuilding every card on each animation frame.
            let height = cards_box.get()[1];
            let sliding = height > 0. && lib.viewer.as_ref().is_some_and(|v| v.sliding());
            div()
                .relative()
                .child(if sliding {
                    div().h(px(height))
                } else {
                    div()
                        .grid()
                        .grid_cols(cols)
                        .gap(px(CARD_GAP))
                        .children(lib.items.iter().enumerate().map(|(i, m)| card(s, p, i, m, compact, near(i), cx)))
                })
                .child(
                    canvas(
                        move |b, window, _| {
                            let Some(h) = scroll else { return };
                            let top = f32::from(b.origin.y) - f32::from(h.bounds().origin.y) - f32::from(h.offset().y);
                            let height = f32::from(b.size.height);
                            let [old_top, old_h] = cards_box.get();
                            if (old_top - top).abs() > 0.5 || (old_h - height).abs() > 0.5 {
                                cards_box.set([top, height]);
                                window.refresh();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
        })
        .when((lib.items.len() as u64) < lib.total, |d| {
            d.child(div().flex().justify_center().child(ui::button(
                "lib-more",
                p,
                Kind::Normal,
                None,
                format!("Показать ещё ({})", fmt::num(lib.total - lib.items.len() as u64)),
                on(cx, |s: &mut H, _, cx| search(s, true, cx)),
            )))
        })
}

const CARD_GAP: f32 = 10.;

/// Which cards are within a screen of the view, judged from the last frame's
/// layout; before the first measurement, the first rows.
fn near_view<H: Host>(s: &H, cols: u16) -> impl Fn(usize) -> bool + use<H> {
    let cols = cols.max(1) as usize;
    let n = s.lib().items.len();
    let rows = n.div_ceil(cols).max(1);
    let [top, height] = s.lib().cards_box.get();
    let view = s.scroll().filter(|_| height > 0.).map(|h| {
        let view_h = f32::from(h.bounds().size.height);
        let scrolled = -f32::from(h.offset().y);
        let row_h = (height + CARD_GAP) / rows as f32;
        let first = ((scrolled - view_h - top) / row_h).floor().max(0.) as usize;
        let last = ((scrolled + 2. * view_h - top) / row_h).ceil().max(0.) as usize;
        (first, last)
    });
    move |i| match view {
        Some((first, last)) => (first..=last).contains(&(i / cols)),
        None => i < cols * 6,
    }
}

fn card<H: Host>(s: &H, p: &Palette, i: usize, m: &MediaRecord, compact: bool, near: bool, cx: &mut Context<H>) -> Stateful<Div> {
    let selected = !compact && s.lib().selected == Some(m.id);
    let id = m.id;
    let folder = ui::folder_label(s.folders(), m.category.as_deref());
    let preview = if near { s.preview(m, Thumb::Grid, cx) } else { None };
    let chars: Vec<_> = m.tags.iter().filter(|t| t.kind == TagKind::Character).take(2).collect();
    let general: Vec<_> = m.tags.iter().filter(|t| t.kind == TagKind::General).take(if chars.is_empty() { 3 } else { 2 }).collect();
    // double click opens the file like the "Открыть" button (phone: one tap opens the file page)
    let focus = s.lib().focus.clone();
    div()
        .id(SharedString::from(format!("card-{id}")))
        .min_w_0()
        .p(px(6.))
        .rounded(px(10.))
        .bg(p.surf)
        .border_1()
        .border_color(if selected { p.accent } else { p.border })
        .when(selected, |d| d.border_2().p(px(5.)))
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .relative()
                .w_full()
                .aspect_ratio(0.8)
                .rounded(px(6.))
                .overflow_hidden()
                .bg(p.thumbs[i % p.thumbs.len()])
                .when_some(preview, |d, path| d.child(img(path).size_full().object_fit(ObjectFit::Cover)))
                .when(!compact, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(6.))
                            .left(px(6.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .px(px(7.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(p.surf)
                            .text_color(p.text)
                            .child(folder.clone()),
                    )
                })
                .when(m.copies.len() > 1, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(6.))
                            .right(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .px(px(7.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(p.surf)
                            .text_color(p.text)
                            .child(ui::icon(IconName::Copy, 11., p.text))
                            .child(m.copies.len().to_string()),
                    )
                }),
        )
        .when(compact, |d| d.child(div().px(px(2.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(folder)))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .content_start()
                .gap(px(4.))
                .px(px(2.))
                // two whole rows of chips; what does not fit is not shown
                .when(!compact, |d| d.overflow_hidden().h(px(44.)).mb(px(2.)))
                .children(
                    chars
                        .into_iter()
                        .chain(general)
                        .map(|t| ui::wrapping_tag_chip(p, t.kind, t.name.clone()).when(!compact, |d| d.truncate())),
                ),
        )
        .on_click(cx.listener(move |s: &mut H, e: &ClickEvent, window, cx| {
            s.lib_mut().selected = Some(id);
            // the arrows go on from here, also after typing in the search field
            focus.focus(window, cx);
            // a phone has no selection to look at: a tap opens the file
            if compact || e.click_count() == 2 {
                crate::viewer::open(s, id, window, cx);
            }
            cx.notify();
        }))
}

fn detail<H: Host>(s: &H, p: &Palette, cx: &mut Context<H>) -> Div {
    let panel = ui::card(p).w(px(270.)).flex_none().p(px(14.)).flex().flex_col().gap(px(10.));
    let lib = s.lib();
    let Some(m) = lib.items.iter().find(|m| Some(m.id) == lib.selected).cloned() else {
        return panel.child(ui::sub(p, "Выберите файл, чтобы увидеть подробности"));
    };
    let preview = s.preview(&m, Thumb::Detail, cx);
    let actions = crate::viewer::page_actions(s, &m, cx);
    panel
        .child(
            div()
                .h(px(170.))
                .rounded(px(6.))
                .overflow_hidden()
                .bg(p.side)
                // panel 270 minus padding; exact sizes so the whole picture fits (see file_page)
                .when_some(preview, |d, x| d.child(img(x).w(px(242.)).h(px(170.)).aspect_ratio(242. / 170.).object_fit(ObjectFit::Contain))),
        )
        .children(file_info(s, p, &m, 14., cx))
        .child(div().flex().flex_wrap().gap(px(8.)).pt(px(6.)).children(actions.into_iter().map(|a| ui::button(a.id, p, Kind::Normal, Some(a.icon), a.label, a.run))))
}

/// Link to the post a file came from.
pub fn post_url(m: &MediaRecord) -> Option<String> {
    link_of(m.permalink.as_deref())
}

fn link_of(permalink: Option<&str>) -> Option<String> {
    permalink.map(|l| if l.starts_with('/') { format!("https://www.reddit.com{l}") } else { l.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::std::prelude::v1::test]
    fn several_tags_in_one_line() {
        let tag = |kind, name: &str| TagRef { kind, name: name.into() };
        let mut exact = HashMap::new();
        for t in [tag(TagKind::Character, "White Rabbit"), tag(TagKind::General, "rain"), tag(TagKind::General, "long hair"), tag(TagKind::General, "hair")] {
            exact.insert(norm(&t.name), t);
        }
        let fallback = |w: &str| (w == "umbre").then(|| tag(TagKind::General, "umbrella"));
        let (tags, rest) = parse_with("White rabbit rain long_hair", &exact, fallback);
        let names: Vec<_> = tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["White Rabbit", "rain", "long hair"]);
        assert_eq!(rest, "");
        let (tags, rest) = parse_with("rain, umbre, qwerty", &exact, fallback);
        let names: Vec<_> = tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["rain", "umbrella"]);
        assert_eq!(rest, "qwerty");
    }
}
