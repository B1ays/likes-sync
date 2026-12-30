//! Library: search stored files by characters, fandoms, tags and folder. The state is
//! here; the other files draw it or change it.

mod compact;
mod detail;
mod facets;
mod grid;
mod keys;
mod search;
mod similar;

use crate::ui::TabStop as _;
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::{IconName, IndexPath};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::FolderNames;
use likes_core::i18n::Msg;
use likes_core::model::{
    FolderKind, MediaQuery, MediaRecord, Platform, SearchResult, TagCount, TagKind, TagRef,
};
use likes_core::{msg, t};

use crate::page::{PADDING_Y, pinned, scrolling};
use crate::palette::Palette;
use crate::ui::{self, Extra, on};

use compact::compact_page;
use detail::detail;
use facets::facets;
use grid::{columns, grid};
#[cfg(test)]
mod keyboard_tests;
pub(crate) use keys::keys;
use search::{
    Suggestion, add_tags, close_suggestions, count_text, enter, pick, pick_text, remove_text,
    step_suggestion, suggestions, take_suggestion, text_suggestion, words_suggestion,
};

pub use compact::overlay;
pub use detail::post_url;
pub(crate) use detail::{copies, file_name, origin, picture_text, place_of};
pub(crate) use grid::reveal;
pub use search::{refresh_facets, search, show_service, toggle};
pub(crate) use similar::similar_button;
pub use similar::{leave_similar, show_described, show_similar};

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
    /// The services to choose from, also those that only files are left from.
    fn platforms(&self) -> Vec<Platform>;
    fn platform_files(&self, platform: Platform) -> Option<u64>;
    /// Runs the search; `then` gets None when it failed.
    fn search(&mut self, query: MediaQuery, cx: &mut Context<Self>, then: Then<Self, SearchResult>);
    fn top_tags(
        &mut self,
        kind: TagKind,
        limit: usize,
        cx: &mut Context<Self>,
        then: Then<Self, Vec<TagCount>>,
    );
    /// The picture to draw for a file, or None while it is not ready.
    fn preview(&self, m: &MediaRecord, size: Thumb, cx: &mut Context<Self>) -> Option<ImageSource>;
    /// Buttons under the file details (open, show in folder, post).
    fn actions(&self, m: &MediaRecord) -> Vec<Action>;
    fn open_url(&self, url: &str);
    /// Copies the original picture and says so.
    fn copy_picture(&mut self, m: &MediaRecord, cx: &mut Context<Self>);
    /// Copies the address of the post the picture came from.
    fn copy_link(&mut self, m: &MediaRecord, cx: &mut Context<Self>);
    /// The text read from the picture.
    fn copy_picture_text(&mut self, text: &str, cx: &mut Context<Self>);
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
    /// Scrolls the cards; on a phone the whole page.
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
    /// Pictures like a given one can be looked for.
    fn finds_similar(&self) -> bool {
        false
    }
    /// Pictures can be looked for by a description.
    fn finds_described(&self) -> bool {
        false
    }
    /// Pictures that can be found as similar and all of them, while the rest are prepared.
    fn preparing(&self) -> Option<(u64, u64)> {
        None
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

/// Space between the grid and the panels beside it.
const PANEL_GAP: f32 = 14.;

pub fn is_compact<H: Host>(s: &H, window: &Window) -> bool {
    s.compact_ok()
        && (f32::from(window.viewport_size().width) < COMPACT_BELOW
            || (s.touch() && phone_landscape(window)))
}

pub(crate) fn phone_landscape(window: &Window) -> bool {
    let viewport = window.viewport_size();
    let (w, h) = (f32::from(viewport.width), f32::from(viewport.height));
    w > h && h <= 500. && w <= 1024.
}

const KINDS: [TagKind; 3] = [TagKind::Character, TagKind::Fandom, TagKind::General];

const FACET_TITLES: [Msg; 4] =
    [msg!(library.services), msg!(library.characters), msg!(library.fandoms), msg!(library.tags)];

const NEWEST: Msg = msg!(library.newest_first);
const OLDEST: Msg = msg!(library.oldest_first);

/// What is on the page: the list of orders depends on it.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Library,
    Similar,
    Described,
}

impl Shown {
    /// The order of likeness, where there is one.
    fn closest(self) -> Option<Msg> {
        match self {
            Self::Library => None,
            Self::Similar => Some(msg!(library.similar_first)),
            Self::Described => Some(msg!(library.described_first)),
        }
    }
}

/// The block with the text of the selected picture.
#[derive(Default)]
pub(crate) struct PictureText {
    /// The picture the rest is about: another one starts folded again.
    id: Cell<Option<i64>>,
    /// Folded or unfolded by the user; until then it is open for a found text only.
    open: Cell<Option<bool>>,
    /// The found place already scrolled to.
    revealed: Rc<Cell<Option<usize>>>,
    /// The unfolded block is on the side panel.
    shown: Cell<bool>,
    scroll: ScrollHandle,
}

pub struct Library {
    pub filters: Vec<TagRef>,
    /// Phrases looked for in the text on pictures.
    pub texts: Vec<String>,
    /// How many pictures have the phrase being typed.
    text_hits: Option<(String, u64)>,
    pub folder: Option<FolderKind>,
    pub oldest_first: bool,
    /// Similar pictures by date, not by likeness.
    by_date: bool,
    /// Pictures like one of them are shown, not the whole library.
    pub(crate) similar: Option<similar::Similar>,
    pub(crate) platforms: Vec<Platform>,
    pub items: Vec<MediaRecord>,
    pub total: u64,
    pub selected: Option<i64>,
    /// Characters, fandoms, content tags: most used first.
    pub facets: [Vec<TagCount>; 3],
    pub expanded: [bool; 3],
    /// Search results and facets need reloading.
    pub stale: bool,
    /// Only the results need reloading, with the place in the list kept.
    search_again: bool,
    /// Phone layout: the filters sheet is open on this tab.
    pub sheet: Option<usize>,
    /// Tags recognised in the search field after Enter, and the text left over;
    /// applied in render, which has the window.
    pending: Option<(Vec<TagRef>, String)>,
    /// A suggestion clicked in the search field; applied in render.
    pub pick: Option<TagRef>,
    /// The same for the typed phrase itself.
    pick_text: Option<String>,
    /// The same for everything typed as a description.
    pick_words: Option<String>,
    /// Enter was pressed before it was known whether pictures have the typed text.
    entered: bool,
    /// The suggestion the arrows have reached in the search field: Enter takes it.
    reached: Option<Suggestion>,
    /// Escape or a click elsewhere has closed the list of suggestions; typing, an arrow or
    /// a click on the field opens it again.
    list_closed: bool,
    /// Where the search field was on the last frame: a click there is not one elsewhere.
    field_box: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) loading: bool,
    /// The picture open in the library's own viewer.
    pub viewer: Option<crate::viewer::Viewer>,
    /// Bumped by every new search; answers to older ones are dropped, so a
    /// slow reply for one tag cannot overwrite the results for two.
    generation: u64,
    facets_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    /// The file the panel showed on the last frame: another one is shown from its top.
    detail_of: Cell<Option<i64>>,
    pub(crate) picture_text: PictureText,
    /// Measured on the last frame: top of the cards in the scrolled content and their
    /// height. Cards far from the view are drawn without their picture, so the
    /// window does not keep every picture of a long list decoded.
    cards_box: Rc<Cell<[f32; 2]>>,
    /// Columns of the grid on the last frame, for moving up and down with the arrows.
    cols: Cell<u16>,
    /// The page itself: arrows and Enter work while it has the focus (not the search field).
    pub(crate) focus: FocusHandle,
    /// The cards as one stop for Tab; the arrows choose among them.
    pub(crate) grid_focus: FocusHandle,
    /// Tab has just brought the keyboard to the grid: the whole grid shows the frame
    /// until a key or a click does something there.
    pub(crate) grid_ring: Cell<bool>,
    /// The grid had the focus on the last frame, to tell when it arrives.
    grid_had_focus: Cell<bool>,
    /// The viewer holds the focus while it is open, so Tab cannot leave it.
    pub(crate) viewer_focus: FocusHandle,
    input: Entity<InputState>,
    sort: Entity<SelectState<SearchableVec<SharedString>>>,
    /// What the list of orders is for.
    sorts_for: Shown,
    _subs: Vec<Subscription>,
}

fn sort_labels(shown: Shown) -> Vec<SharedString> {
    shown.closest().into_iter().chain([NEWEST, OLDEST]).map(|s| s.get().into()).collect()
}

impl Library {
    /// After the language has changed: the texts kept in the search field and the list.
    pub(crate) fn relabel<H: Host>(&mut self, window: &mut Window, cx: &mut Context<H>) {
        let Self { input, sort, _subs, .. } = Self::new(window, cx);
        (self.input, self.sort, self._subs) = (input, sort, _subs);
        self.show_order(window, cx);
    }

    fn shown(&self) -> Shown {
        match &self.similar {
            None => Shown::Library,
            Some(_) if self.described().is_some() => Shown::Described,
            Some(_) => Shown::Similar,
        }
    }

    /// The hint in the search field and the list of orders for what is shown.
    fn show_order(&mut self, window: &mut Window, cx: &mut App) {
        self.sorts_for = self.shown();
        let closest = self.sorts_for.closest();
        // beside the sign of similar pictures there is no room for the hint
        let hint = if closest.is_some() { "" } else { t!(library.search_hint) };
        self.input.update(cx, |i, cx| i.set_placeholder(hint, window, cx));
        let labels = sort_labels(self.sorts_for);
        let order = match closest {
            _ if self.oldest_first => OLDEST,
            Some(closest) if !self.by_date => closest,
            _ => NEWEST,
        };
        let i = labels.iter().position(|l| l.as_ref() == order.get()).unwrap_or(0);
        self.sort.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(labels), window, cx);
            s.set_selected_index(Some(IndexPath::new(i)), window, cx);
        });
    }

    pub fn new<H: Host>(window: &mut Window, cx: &mut Context<H>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!(library.search_hint)));
        let sort = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(sort_labels(Shown::Library)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let subs = vec![
            cx.subscribe(&input, |s: &mut H, _, ev: &InputEvent, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    let text = s.lib().input.read(cx).value().to_string();
                    enter(s, &text);
                    cx.notify();
                }
                InputEvent::Change => {
                    s.lib_mut().reached = None;
                    s.lib_mut().list_closed = false;
                    s.lib_mut().entered = false;
                    count_text(s, cx);
                    cx.notify();
                }
                InputEvent::Blur => {
                    s.lib_mut().reached = None;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe(
                &sort,
                |s: &mut H, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                    let SelectEvent::Confirm(Some(v)) = ev else { return };
                    let lib = s.lib_mut();
                    lib.oldest_first = v.as_ref() == OLDEST.get();
                    let by_date = lib.oldest_first || v.as_ref() == NEWEST.get();
                    lib.by_date = lib.similar.is_some() && by_date;
                    search(s, false, cx);
                },
            ),
        ];
        Self {
            filters: Vec::new(),
            texts: Vec::new(),
            text_hits: None,
            folder: None,
            oldest_first: false,
            by_date: false,
            similar: None,
            platforms: Vec::new(),
            items: Vec::new(),
            total: 0,
            selected: None,
            facets: Default::default(),
            expanded: [false; 3],
            stale: true,
            search_again: false,
            sheet: None,
            pending: None,
            pick: None,
            pick_text: None,
            pick_words: None,
            entered: false,
            reached: None,
            list_closed: false,
            field_box: Rc::default(),
            loading: false,
            viewer: None,
            generation: 0,
            facets_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            detail_of: Cell::new(None),
            picture_text: PictureText::default(),
            cards_box: Default::default(),
            cols: Cell::new(1),
            focus: cx.focus_handle(),
            viewer_focus: cx.focus_handle(),
            grid_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            grid_ring: Cell::new(false),
            grid_had_focus: Cell::new(false),
            input,
            sort,
            sorts_for: Shown::Library,
            _subs: subs,
        }
    }

    /// Parts of the page that scroll on their own, beside the page itself.
    pub fn scroll_areas(&self) -> impl Iterator<Item = &ScrollHandle> {
        let text = &self.picture_text;
        [&self.facets_scroll, &self.detail_scroll]
            .into_iter()
            .chain(text.shown.get().then_some(&text.scroll))
    }

    pub fn has(&self, t: &TagRef) -> bool {
        self.filters.iter().any(|f| f.kind == t.kind && f.name.eq_ignore_ascii_case(&t.name))
    }
}

/// A line of the list under the search field about the typed text itself.
fn phrase_line(
    p: &Palette,
    id: &'static str,
    here: bool,
    icon: impl IntoElement,
    phrase: &str,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.))
        .py(px(6.))
        .flex()
        .items_center()
        .gap(px(8.))
        .tab_to(p, p.surf)
        .cursor_pointer()
        .hover(|d| d.bg(p.seg))
        .when(here, |d| d.bg(p.seg))
        .child(icon)
        .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).child(format!("«{phrase}»")))
}

fn phrase_note(p: &Palette, text: impl Into<SharedString>) -> Div {
    div().flex_none().text_size(px(12.)).text_color(p.muted).child(text.into())
}

pub fn render<H: Host>(
    s: &mut H,
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<H>,
) -> AnyElement {
    if let Some(t) = s.lib_mut().pick.take() {
        pick(s, t, window, cx);
    }
    if let Some(t) = s.lib_mut().pick_text.take() {
        pick_text(s, t, window, cx);
    }
    if let Some(words) = s.lib_mut().pick_words.take() {
        let input = s.lib().input.clone();
        input.update(cx, |i, cx| i.set_value("", window, cx));
        show_described(s, &words);
    }
    if let Some((tags, rest)) = s.lib_mut().pending.take() {
        add_tags(s, tags, rest, window, cx);
    }
    if s.lib().stale && !s.lib().loading {
        if let Some(similar) = &mut s.lib_mut().similar {
            similar.library_changed();
        }
        search(s, false, cx);
        refresh_facets(s, cx);
    }
    // more pictures can be found by now; not while one of them is open, for it may go
    let lib = s.lib();
    if let Some(similar) = &lib.similar
        && let Some((ready, _)) = s.preparing()
        && ready >= similar.searched_at + if lib.items.is_empty() { 1 } else { 50 }
        && lib.viewer.is_none()
        && !lib.loading
    {
        s.lib_mut().search_again = true;
    }
    if std::mem::take(&mut s.lib_mut().search_again) {
        search::reload(s, cx);
    }
    if s.lib().sorts_for != s.lib().shown() {
        s.lib_mut().show_order(window, cx);
    }
    // the list is drawn over everything, the open picture included
    let (sugg, text_sugg, words_sugg) = if s.lib().viewer.is_some() || s.lib().list_closed {
        Default::default()
    } else {
        (suggestions(s, cx), text_suggestion(s, cx), words_suggestion(s, cx))
    };
    let compact = is_compact(s, window);

    let chips: Vec<_> = s
        .lib()
        .filters
        .iter()
        .map(|f| {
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
                        .tab_to(p, p.surf)
                        .cursor_pointer()
                        .child(ui::icon(IconName::Close, 11., p.muted))
                        .on_click(on(cx, move |s, _, cx| toggle(s, t.clone(), cx))),
                )
        })
        .collect();
    let texts: Vec<_> = s
        .lib()
        .texts
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let t = t.clone();
            ui::text_chip(p, format!("«{t}»"))
                .self_center()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .id(("rm-text", i))
                        .tab_to(p, p.surf)
                        .cursor_pointer()
                        .child(ui::icon(IconName::Close, 11., p.muted))
                        .on_click(on(cx, move |s, _, cx| remove_text(s, &t, cx))),
                )
        })
        .collect();
    let reached = s.lib().reached.clone();
    let search_box = div()
        .relative()
        // before the field itself, which has its own use for these keys
        .capture_action(cx.listener(|s: &mut H, _: &MoveDown, _, cx| step_suggestion(s, true, cx)))
        .capture_action(cx.listener(|s: &mut H, _: &MoveUp, _, cx| step_suggestion(s, false, cx)))
        .capture_action(cx.listener(|s: &mut H, _: &Enter, _, cx| take_suggestion(s, cx)))
        .capture_action(cx.listener(|s: &mut H, _: &Escape, _, cx| close_suggestions(s, cx)))
        .flex_1()
        .min_w_0()
        .child({
            let field_box = s.lib().field_box.clone();
            canvas(move |b, _, _| field_box.set(b), |_, _, _, _| {}).absolute().size_full()
        })
        .child(
            ui::card(p)
                .capture_any_mouse_down(cx.listener(|s: &mut H, _: &MouseDownEvent, _, cx| {
                    s.lib_mut().list_closed = false;
                    cx.notify();
                }))
                .min_h(px(38.))
                .px(px(10.))
                .py(px(4.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(ui::icon(IconName::Search, 15., p.muted))
                .children(similar::token(s, p, cx))
                .children(chips)
                .children(texts)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(if s.lib().similar.is_some() {
                            40.
                        } else if compact {
                            80.
                        } else {
                            120.
                        }))
                        .child(Input::new(&s.lib().input).appearance(false)),
                ),
        )
        .when(!sugg.is_empty() || text_sugg.is_some() || words_sugg.is_some(), |d| {
            let phrases = text_sugg.is_some() || words_sugg.is_some();
            d.child(deferred(
                ui::card(p)
                    .absolute()
                    .top(px(42.))
                    .left_0()
                    .right_0()
                    // or the click also reaches what is under the list
                    .occlude()
                    .on_mouse_down_out(cx.listener(|s: &mut H, e: &MouseDownEvent, _, cx| {
                        let lib = s.lib_mut();
                        if !lib.field_box.get().contains(&e.position) {
                            lib.list_closed = true;
                            lib.reached = None;
                            cx.notify();
                        }
                    }))
                    .py(px(4.))
                    .shadow_md()
                    .children(words_sugg.map(|words| {
                        let here = reached == Some(Suggestion::Words(words.clone()));
                        let icon = ui::extra_icon(Extra::Look, 14., p.muted);
                        phrase_line(p, "sugg-words", here, icon.flex_none(), &words)
                            .child(phrase_note(p, t!(library.kind_description)))
                            .on_click(on(cx, move |s: &mut H, _, _| {
                                s.lib_mut().pick_words = Some(words.clone())
                            }))
                    }))
                    .children(text_sugg.map(|(phrase, n)| {
                        let here = reached == Some(Suggestion::Text(phrase.clone()));
                        phrase_line(p, "sugg-text", here, ui::text_icon(p, 14.), &phrase)
                            .child(phrase_note(p, t!(library.kind_text)))
                            .child(phrase_note(p, crate::fmt::num(n)))
                            .on_click(on(cx, move |s: &mut H, _, _| {
                                s.lib_mut().pick_text = Some(phrase.clone())
                            }))
                    }))
                    .when(phrases && !sugg.is_empty(), |d| d.child(ui::row_divider(p).my(px(4.))))
                    .children(sugg.into_iter().enumerate().map(|(i, t)| {
                        let kind = match t.kind {
                            TagKind::Character => t!(library.kind_character),
                            TagKind::Fandom => t!(library.kind_fandom),
                            TagKind::General => t!(library.kind_tag),
                        };
                        let tt = t.clone();
                        let here = reached == Some(Suggestion::Tag(t.clone()));
                        div()
                            .id(SharedString::from(format!("sugg-{i}")))
                            .px(px(12.))
                            .py(px(6.))
                            .flex()
                            .justify_between()
                            .tab_to(p, p.surf)
                            .cursor_pointer()
                            .hover(|d| d.bg(p.seg))
                            .when(here, |d| d.bg(p.seg))
                            .child(div().text_size(px(13.)).child(t.name.clone()))
                            .child(div().text_size(px(12.)).text_color(p.muted).child(kind))
                            .on_click(on(cx, move |s: &mut H, _, _| {
                                s.lib_mut().pick = Some(tt.clone())
                            }))
                    })),
            ))
        });

    // every folder the sorting may put a file into
    let folder_items = std::iter::once(None)
        .chain(FolderKind::ALL.map(Some))
        .map(|f| {
            let label: SharedString = match f {
                None => t!(library.all_folders).into(),
                Some(k) => s.folders().get(k).to_string().into(),
            };
            let h = on(cx, move |s: &mut H, _, cx| {
                s.lib_mut().folder = f;
                search(s, false, cx);
            });
            (label, s.lib().folder == f, h)
        })
        .collect();

    // keys work as soon as the page opens, unless something else has the focus;
    // and again once the viewer, which held it, is closed
    let lib = s.lib();
    if window.focused(cx).is_none()
        || (lib.viewer.is_none() && lib.sheet.is_none() && lib.viewer_focus.is_focused(window))
    {
        s.lib().focus.focus(window, cx);
    }
    let lib = s.lib();
    let on_grid = lib.grid_focus.is_focused(window);
    let was_on_grid = lib.grid_had_focus.replace(on_grid);
    if !on_grid {
        lib.grid_ring.set(false);
    } else if !was_on_grid && window.last_input_was_keyboard() {
        lib.grid_ring.set(true);
        // the card chosen before, if any, may be far down the page
        grid::reveal_selected(s);
    }
    if compact {
        let page = compact_page(s, p, search_box, folder_items, window, cx);
        let page = takes_keys(s, page, cx);
        return keys(s, page, cx).into_any_element();
    }

    // the folders are as wide as their names; in a narrow window they go under the search
    let toolbar = div()
        .flex()
        .flex_wrap()
        .gap(px(12.))
        .items_center()
        .child(search_box.min_w(px(200.)))
        .child(
            div()
                .max_w_full()
                .flex()
                .gap(px(12.))
                .items_center()
                .child(div().min_w_0().child(ui::segmented_wrap(p, "lib-folder", folder_items)))
                .child(
                    div()
                        .w(px(if s.lib().similar.is_some() { 180. } else { 160. }))
                        .flex_none()
                        .child(Select::new(&s.lib().sort)),
                ),
        );

    // the grid alone scrolls; its area takes the gaps beside it too, for the frame round
    // the cards and the scrollbar
    let cards = div().px(px(PANEL_GAP)).pb(px(PADDING_Y)).child(grid(
        s,
        p,
        columns(window, s.reserved_width()),
        false,
        cx,
    ));
    let middle =
        div().flex_1().min_w_0().mx(px(-PANEL_GAP)).flex().flex_col().child(match s.scroll() {
            Some(scroll) => scrolling(&scroll, px(0.), cards),
            None => cards,
        });
    let lib = s.lib();
    let body = div()
        .flex_1()
        .min_h_0()
        .px(px(32.))
        .pt(px(20.))
        .flex()
        .gap(px(PANEL_GAP))
        .when(!lib.none_similar(), |d| {
            let tags = facets(s, p, cx);
            d.child(side_panel(p, "library-facets", 210., &lib.facets_scroll, tags))
        })
        .child(middle)
        .child(side_panel(p, "library-detail", 270., &lib.detail_scroll, detail(s, p, cx)));

    let head = div()
        .child(crate::page::header(p, t!(nav.library), t!(library.subtitle), Vec::new()))
        .child(toolbar);
    let page = div()
        .size_full()
        .flex()
        .flex_col()
        .child(pinned(head, crate::frame::shown(window)))
        .child(body);
    let page = takes_keys(s, page, cx);
    keys(s, page, cx).into_any_element()
}

/// A click on the page gives it the keys, also a click on a folder or a filter, which
/// do not take the focus themselves: the arrows then move over the grid, not in the
/// search field.
fn takes_keys<H: Host>(s: &H, page: Div, cx: &mut Context<H>) -> Div {
    page.track_focus(&s.lib().focus)
        // forgets a press outside the page
        .capture_any_mouse_down(|_, _, _| {
            ui::stop_pressed();
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|s: &mut H, _: &MouseDownEvent, window, cx| {
                if ui::stop_pressed() && !s.lib().grid_focus.is_focused(window) {
                    s.lib().focus.clone().focus(window, cx);
                }
            }),
        )
}

/// A panel beside the grid: as tall as what is in it, and scrolling on its own when the
/// window is lower than that.
fn side_panel(
    p: &Palette,
    id: &'static str,
    width: f32,
    scroll: &ScrollHandle,
    content: impl IntoElement,
) -> Div {
    let area =
        div().id(id).min_h_0().overflow_y_scroll().track_scroll(scroll).child(content).map(|d| {
            Scrollbar::bind_scroll_parent(d, Rc::new(scroll.clone()), ScrollbarAxis::Vertical)
        });
    let bar =
        div().absolute().top_0().left_0().right_0().bottom_0().child(Scrollbar::vertical(scroll));
    div()
        .flex_none()
        .pb(px(PADDING_Y))
        .flex()
        .flex_col()
        .child(ui::card(p).w(px(width)).min_h_0().flex().flex_col().child(area).child(bar))
}
