//! Library: search stored files by characters, fandoms, tags and folder.

use gpui_kit::component::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::IndexPath;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{FolderKind, MediaQuery, MediaRecord, TagCount, TagKind, TagRef};
use likes_ipc::{Request, Response};

use crate::fmt;
use crate::palette::Palette;
use crate::shell::Shell;
use crate::thumbs;
use crate::ui::{self, Kind};

const KINDS: [TagKind; 3] = [TagKind::Character, TagKind::Fandom, TagKind::General];
const PAGE: usize = 60;
const SORTS: [&str; 2] = ["Сначала новые", "Сначала старые"];
/// Folders offered in the filter, as in the mockup.
const FOLDERS: [Option<FolderKind>; 5] =
    [None, Some(FolderKind::Art), Some(FolderKind::Comics), Some(FolderKind::Memes), Some(FolderKind::Photos)];

pub struct Library {
    pub filters: Vec<TagRef>,
    pub folder: Option<FolderKind>,
    pub oldest_first: bool,
    pub items: Vec<MediaRecord>,
    pub total: u64,
    pub selected: Option<i64>,
    /// Characters, fandoms, content tags: most used first.
    pub facets: [Vec<TagCount>; 3],
    pub expanded: [bool; 3],
    /// Search results and facets need reloading.
    pub stale: bool,
    loading: bool,
    input: Entity<InputState>,
    sort: Entity<SelectState<SearchableVec<SharedString>>>,
    _subs: Vec<Subscription>,
}

impl Library {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Персонаж или тег…"));
        let sort = cx.new(|cx| {
            SelectState::new(SearchableVec::new(SORTS.iter().map(|s| SharedString::from(*s)).collect::<Vec<_>>()), Some(IndexPath::new(0)), window, cx)
        });
        let subs = vec![
            cx.subscribe(&input, |s: &mut Shell, _, ev: &InputEvent, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    if let Some(t) = suggestions(s, cx).into_iter().next() {
                        s.pending_library_pick = Some(t);
                    }
                    cx.notify();
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe(&sort, |s: &mut Shell, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(v)) = ev else { return };
                s.lib.oldest_first = v.as_ref() == SORTS[1];
                search(s, false, cx);
            }),
        ];
        Self {
            filters: Vec::new(),
            folder: None,
            oldest_first: false,
            items: Vec::new(),
            total: 0,
            selected: None,
            facets: Default::default(),
            expanded: [false; 3],
            stale: true,
            loading: false,
            input,
            sort,
            _subs: subs,
        }
    }

    pub fn has(&self, t: &TagRef) -> bool {
        self.filters.iter().any(|f| f.kind == t.kind && f.name.eq_ignore_ascii_case(&t.name))
    }
}

/// Shows files with exactly this tag (from Storage or a chip elsewhere).
pub fn show_tag(s: &mut Shell, kind: TagKind, name: String, cx: &mut Context<Shell>) {
    s.lib.filters = vec![TagRef { kind, name }];
    s.lib.folder = None;
    s.page = crate::shell::Page::Library;
    search(s, false, cx);
}

pub fn toggle(s: &mut Shell, t: TagRef, cx: &mut Context<Shell>) {
    if s.lib.has(&t) {
        s.lib.filters.retain(|f| !(f.kind == t.kind && f.name.eq_ignore_ascii_case(&t.name)));
    } else {
        s.lib.filters.push(t);
    }
    search(s, false, cx);
}

/// Loads the first page (or the next one with `more`).
pub fn search(s: &mut Shell, more: bool, cx: &mut Context<Shell>) {
    s.lib.stale = false;
    s.lib.loading = true;
    let query = MediaQuery {
        tags: s.lib.filters.clone(),
        folder: s.lib.folder,
        oldest_first: s.lib.oldest_first,
        limit: PAGE,
        offset: if more { s.lib.items.len() } else { 0 },
        ..Default::default()
    };
    s.request(Request::Search { query }, cx, move |s, r, _| {
        s.lib.loading = false;
        if let Response::Search(res) = r {
            s.lib.total = res.total;
            if more {
                s.lib.items.extend(res.items);
            } else {
                s.lib.items = res.items;
            }
            if !s.lib.items.iter().any(|m| Some(m.id) == s.lib.selected) {
                s.lib.selected = s.lib.items.first().map(|m| m.id);
            }
        }
    });
}

pub fn refresh_facets(s: &mut Shell, cx: &mut Context<Shell>) {
    for (i, kind) in KINDS.into_iter().enumerate() {
        // every known tag, so the search field can suggest rare ones too
        s.request(Request::TopTags { kind: Some(kind), limit: 20_000 }, cx, move |s, r, _| {
            if let Response::Tags(t) = r {
                s.lib.facets[i] = t;
            }
        });
    }
}

/// Known tags matching what is typed in the search field, best first.
fn suggestions(s: &Shell, cx: &App) -> Vec<TagRef> {
    let q = s.lib.input.read(cx).value().trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(u8, u64, TagRef)> = Vec::new();
    for (i, list) in s.lib.facets.iter().enumerate() {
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
            if !s.lib.has(&r) {
                out.push((rank, t.files, r));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    out.into_iter().take(6).map(|(_, _, r)| r).collect()
}

/// Called from render, which has the window: adds the tag chosen in the search field.
pub fn pick(s: &mut Shell, t: TagRef, window: &mut Window, cx: &mut Context<Shell>) {
    s.lib.input.update(cx, |i, cx| i.set_value("", window, cx));
    toggle(s, t, cx);
}

pub fn render(s: &mut Shell, p: &Palette, window: &mut Window, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    if let Some(t) = s.pending_library_pick.take() {
        pick(s, t, window, cx);
    }
    if s.lib.stale && !s.lib.loading {
        search(s, false, cx);
        refresh_facets(s, cx);
    }
    let sugg = suggestions(s, cx);

    let chips = s.lib.filters.iter().map(|f| {
        let t = f.clone();
        ui::tag_chip(p, f.kind, f.name.clone())
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .id(SharedString::from(format!("rm-{}-{}", f.kind.as_str(), f.name)))
                    .cursor_pointer()
                    .child(ui::icon(IconName::Close, 11., p.muted))
                    .on_click(Shell::on(cx, move |s, _, cx| toggle(s, t.clone(), cx))),
            )
    });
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
                .child(div().flex_1().min_w(px(120.)).child(Input::new(&s.lib.input).appearance(false))),
        )
        .when(!sugg.is_empty(), |d| {
            d.child(deferred(
                ui::card(p)
                    .absolute()
                    .top(px(42.))
                    .left_0()
                    .w(px(320.))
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
                            .on_click(Shell::on(cx, move |s, _, _| s.pending_library_pick = Some(tt.clone())))
                    })),
            ))
        });

    let folder_items = FOLDERS
        .iter()
        .map(|f| {
            let label: SharedString = match f {
                None => "Все".into(),
                Some(k) => s.settings.classifier.folders.get(*k).to_string().into(),
            };
            let f = *f;
            let h = Shell::on(cx, move |s, _, cx| {
                s.lib.folder = f;
                search(s, false, cx);
            });
            (label, s.lib.folder == f, h)
        })
        .collect();

    let toolbar = div()
        .flex()
        .gap(px(12.))
        .items_center()
        .child(search_box)
        .child(div().w(px(340.)).flex_none().child(ui::segmented(p, "lib-folder", folder_items)))
        .child(div().w(px(160.)).flex_none().child(Select::new(&s.lib.sort)));

    let body = div()
        .flex()
        .gap(px(14.))
        .items_start()
        .child(facets(s, p, cx))
        .child(grid(s, p, columns(window), cx))
        .child(detail(s, p, cx));

    super::frame()
        .child(super::header(p, "Библиотека", "Поиск по персонажам, фэндомам и тегам", Vec::new()))
        .child(toolbar)
        .child(body)
}

fn facets(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let titles = ["Персонажи", "Фэндомы", "Теги"];
    ui::card(p).w(px(210.)).flex_none().px(px(16.)).py(px(14.)).flex().flex_col().gap(px(4.)).children(KINDS.into_iter().enumerate().map(|(i, kind)| {
        let list = &s.lib.facets[i];
        let shown = if s.lib.expanded[i] { 50 } else { 6 };
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .when(i > 0, |d| d.mt(px(10.)))
            .child(ui::lbl(p, titles[i]).mb(px(4.)))
            .when(list.is_empty(), |d| d.child(ui::sub(p, "Пока нет").text_size(px(12.))))
            .children(list.iter().take(shown).map(|t| {
                let r = TagRef { kind, name: t.name.clone() };
                let on = s.lib.has(&r);
                div()
                    .id(SharedString::from(format!("facet-{}-{}", kind.as_str(), t.name)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .py(px(3.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .child(ui::check_box(p, on))
                    .child(div().flex_1().min_w_0().truncate().when(on, |d| d.font_weight(FontWeight::SEMIBOLD)).child(t.name.clone()))
                    .child(div().text_size(px(12.)).text_color(p.muted).child(fmt::num(t.files)))
                    .on_click(Shell::on(cx, move |s, _, cx| toggle(s, r.clone(), cx)))
            }))
            .when(list.len() > 6, |d| {
                let label = if s.lib.expanded[i] { "Свернуть" } else { "Показать все" };
                d.child(
                    div().pt(px(2.)).child(
                        ui::link(SharedString::from(format!("more-{i}")), p, label, Shell::on(cx, move |s, _, _| s.lib.expanded[i] = !s.lib.expanded[i]))
                            .text_size(px(12.))
                            .underline(),
                    ),
                )
            })
    }))
}

/// Cards about 170–230 px wide, however wide the window is.
fn columns(window: &Window) -> u16 {
    // sidebar, page padding, facets, detail panel and the gaps between them
    let side = 220. + 64. + 210. + 270. + 28.;
    let w = f32::from(window.viewport_size().width) - side;
    ((w + 10.) / 210.).floor().clamp(2., 8.) as u16
}

fn grid(s: &Shell, p: &Palette, cols: u16, cx: &mut Context<Shell>) -> Div {
    let lib = &s.lib;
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
        .child(div().grid().grid_cols(cols).gap(px(10.)).children(lib.items.iter().enumerate().map(|(i, m)| card(s, p, i, m, cx))))
        .when((lib.items.len() as u64) < lib.total, |d| {
            d.child(div().flex().justify_center().child(ui::button(
                "lib-more",
                p,
                Kind::Normal,
                None,
                format!("Показать ещё ({})", fmt::num(lib.total - lib.items.len() as u64)),
                Shell::on(cx, |s, _, cx| search(s, true, cx)),
            )))
        })
}

fn card(s: &Shell, p: &Palette, i: usize, m: &MediaRecord, cx: &mut Context<Shell>) -> Stateful<Div> {
    let selected = s.lib.selected == Some(m.id);
    let id = m.id;
    let folder = ui::folder_label(&s.settings, m.category.as_deref());
    let preview = m.path.as_deref().and_then(|x| thumbs::get(s, x, thumbs::Size::Grid, cx));
    let chars: Vec<_> = m.tags.iter().filter(|t| t.kind == TagKind::Character).take(2).collect();
    let general: Vec<_> = m.tags.iter().filter(|t| t.kind == TagKind::General).take(if chars.is_empty() { 3 } else { 2 }).collect();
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
                .child(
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
                        .child(folder),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .content_start()
                .gap(px(4.))
                .px(px(2.))
                .overflow_hidden()
                .h(px(42.))
                .children(chars.into_iter().map(|t| ui::tag_chip(p, t.kind, t.name.clone())))
                .children(general.into_iter().map(|t| ui::tag_chip(p, t.kind, t.name.clone()))),
        )
        .on_click(Shell::on(cx, move |s, _, _| s.lib.selected = Some(id)))
}

fn detail(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let panel = ui::card(p).w(px(270.)).flex_none().p(px(14.)).flex().flex_col().gap(px(10.));
    let Some(m) = s.lib.items.iter().find(|m| Some(m.id) == s.lib.selected).cloned() else {
        return panel.child(ui::sub(p, "Выберите файл, чтобы увидеть подробности"));
    };
    let name = m
        .path
        .as_deref()
        .and_then(|x| std::path::Path::new(x).file_name())
        .map(|n| n.to_string_lossy().into_owned())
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
    let path = m.path.clone().unwrap_or_default();
    let preview = (!path.is_empty()).then(|| thumbs::get(s, &path, thumbs::Size::Detail, cx)).flatten();
    let (p1, p2) = (path.clone(), path.clone());
    let post = m.permalink.clone().map(|l| if l.starts_with('/') { format!("https://www.reddit.com{l}") } else { l });
    panel
        .child(
            div()
                .h(px(170.))
                .rounded(px(6.))
                .overflow_hidden()
                .bg(p.thumbs[0])
                .when_some(preview, |d, x| d.child(img(x).size_full().object_fit(ObjectFit::Contain))),
        )
        .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(name))
        .child(
            div()
                .text_size(px(12.))
                .text_color(p.muted)
                .child(meta)
                .child(div().child(format!("Папка: {}", ui::folder_label(&s.settings, m.category.as_deref())))),
        )
        .children(group("Персонажи", TagKind::Character, 12))
        .children(group("Фэндом", TagKind::Fandom, 4))
        .children(group("Теги", TagKind::General, 16))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .pt(px(6.))
                .child(ui::button("lib-open", p, Kind::Normal, Some(IconName::File), "Открыть", Box::new(move |_, _, _| ui::open_file(&p1))))
                .child(ui::button("lib-folder", p, Kind::Normal, Some(IconName::Folder), "В папке", Box::new(move |_, _, _| ui::show_in_folder(&p2))))
                .when_some(post, |d, link| {
                    d.child(ui::button("lib-post", p, Kind::Normal, Some(IconName::ExternalLink), "Пост", Box::new(move |_, _, _| ui::open_file(&link))))
                }),
        )
}
