use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState, SearchableVec};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, IndexPath};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::{Category, Settings, ThemeChoice};
use likes_ipc::Request;

use crate::palette::Palette;
use crate::shell::Shell;
use crate::ui::{self, Kind};

const INTERVALS: [(u32, &str); 7] = [
    (30, "Каждые 30 мин"),
    (60, "Каждый час"),
    (180, "Каждые 3 ч"),
    (360, "Каждые 6 ч"),
    (720, "Каждые 12 ч"),
    (1440, "Раз в день"),
    (0, "Только вручную"),
];
const INITIAL: [(u32, &str); 5] = [
    (100, "Последние 100 постов каждой ленты"),
    (500, "Последние 500 постов каждой ленты"),
    (2000, "Последние 2000 постов каждой ленты"),
    (5000, "Последние 5000 постов каждой ленты"),
    (0, "Все посты"),
];
const PARALLEL: [u32; 8] = [1, 2, 3, 4, 6, 8, 12, 16];

type TextSelect = Entity<SelectState<SearchableVec<SharedString>>>;

pub struct SettingsPage {
    shell: WeakEntity<Shell>,
    server: Settings,
    draft: Settings,
    needs_reset: bool,
    interval: TextSelect,
    initial: TextSelect,
    parallel: TextSelect,
    root: Entity<InputState>,
    threshold: Entity<SliderState>,
    adding: bool,
    new_name: Entity<InputState>,
    new_prompts: Entity<InputState>,
    _subs: Vec<Subscription>,
}

fn index_of<T: PartialEq>(items: &[T], v: &T, fallback: usize) -> usize {
    items.iter().position(|x| x == v).unwrap_or(fallback)
}

fn text_select(labels: Vec<SharedString>, selected: usize, window: &mut Window, cx: &mut Context<SettingsPage>) -> TextSelect {
    cx.new(|cx| SelectState::new(SearchableVec::new(labels), Some(IndexPath::new(selected)), window, cx))
}

impl SettingsPage {
    pub fn new(st: Settings, shell: WeakEntity<Shell>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ivals: Vec<u32> = INTERVALS.iter().map(|x| x.0).collect();
        let inits: Vec<u32> = INITIAL.iter().map(|x| x.0).collect();
        let interval = text_select(
            INTERVALS.iter().map(|x| SharedString::from(x.1)).collect(),
            index_of(&ivals, &st.sync_interval_minutes, 1),
            window,
            cx,
        );
        let initial = text_select(
            INITIAL.iter().map(|x| SharedString::from(x.1)).collect(),
            index_of(&inits, &st.initial_limit, 1),
            window,
            cx,
        );
        let parallel = text_select(
            PARALLEL.iter().map(|x| SharedString::from(x.to_string())).collect(),
            index_of(&PARALLEL, &{ st.max_parallel_downloads }, 3),
            window,
            cx,
        );
        let root_value = st.storage_root.to_string_lossy().into_owned();
        let root = cx.new(|cx| InputState::new(window, cx).default_value(root_value));
        let threshold = cx.new(|_| SliderState::new().min(0.05).max(0.95).step(0.05).default_value(st.classifier.threshold));
        let new_name = cx.new(|cx| InputState::new(window, cx).placeholder("Папка, например cars"));
        let new_prompts = cx.new(|cx| InputState::new(window, cx).placeholder("Описание по-английски: a photo of a car; a sports car"));

        let subs = vec![
            cx.subscribe(&interval, |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(v)) = ev else { return };
                if let Some((m, _)) = INTERVALS.iter().find(|x| x.1 == v.as_ref()) {
                    this.draft.sync_interval_minutes = *m;
                    cx.notify();
                }
            }),
            cx.subscribe(&initial, |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(v)) = ev else { return };
                if let Some((n, _)) = INITIAL.iter().find(|x| x.1 == v.as_ref()) {
                    this.draft.initial_limit = *n;
                    cx.notify();
                }
            }),
            cx.subscribe(&parallel, |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(v)) = ev else { return };
                if let Ok(n) = v.parse::<usize>() {
                    this.draft.max_parallel_downloads = n as _;
                    cx.notify();
                }
            }),
            cx.subscribe(&root, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.draft.storage_root = input.read(cx).value().trim().to_string().into();
                    cx.notify();
                }
            }),
            cx.subscribe(&threshold, |this, _, ev: &SliderEvent, cx| {
                let SliderEvent::Change(v) = ev else { return };
                let x = match *v {
                    SliderValue::Single(x) => x,
                    SliderValue::Range(_, b) => b,
                };
                this.draft.classifier.threshold = (x * 100.).round() / 100.;
                cx.notify();
            }),
        ];

        Self {
            shell,
            server: st.clone(),
            draft: st,
            needs_reset: false,
            interval,
            initial,
            parallel,
            root,
            threshold,
            adding: false,
            new_name,
            new_prompts,
            _subs: subs,
        }
    }

    fn dirty(&self) -> bool {
        with_page_fields(&self.server, &self.draft) != self.server
    }

    /// New settings arrived from the daemon (after a save or from elsewhere).
    pub fn server_changed(&mut self, st: Settings, cx: &mut Context<Self>) {
        let was_dirty = self.dirty();
        let pending = self.draft.clone();
        self.server = st;
        // Fields owned by other pages always follow the daemon; unsaved edits made
        // here survive unless the daemon now holds exactly those values.
        self.draft = if was_dirty { with_page_fields(&self.server, &pending) } else { self.server.clone() };
        if !self.dirty() {
            self.needs_reset = true;
        }
        cx.notify();
    }

    /// Puts the widgets back in step with `draft`.
    fn reset_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = self.draft.clone();
        let ivals: Vec<u32> = INTERVALS.iter().map(|x| x.0).collect();
        let inits: Vec<u32> = INITIAL.iter().map(|x| x.0).collect();
        let i = index_of(&ivals, &d.sync_interval_minutes, 1);
        self.interval.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
        let i = index_of(&inits, &d.initial_limit, 1);
        self.initial.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
        let i = index_of(&PARALLEL, &{ d.max_parallel_downloads }, 3);
        self.parallel.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
        let root = d.storage_root.to_string_lossy().into_owned();
        if self.root.read(cx).value().as_ref() != root {
            self.root.update(cx, |s, cx| s.set_value(root, window, cx));
        }
        self.threshold.update(cx, |s, cx| s.set_value(d.classifier.threshold, window, cx));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let st = with_page_fields(&self.server, &self.draft).normalized();
        self.draft = st.clone();
        self.needs_reset = true;
        let _ = self.shell.update(cx, |s, cx| s.save_settings(st, cx));
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.draft = self.server.clone();
        self.adding = false;
        self.needs_reset = true;
        cx.notify();
    }

    fn add_category(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let prompts: Vec<String> = self
            .new_prompts
            .read(cx)
            .value()
            .split([';', '·', '\n'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        self.draft.classifier.categories.push(Category { name, prompts });
        self.adding = false;
        self.new_name.update(cx, |s, cx| s.set_value("", window, cx));
        self.new_prompts.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Выбрать".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    let v = dir.to_string_lossy().into_owned();
                    this.root.update(cx, |s, cx| s.set_value(v, window, cx));
                    this.draft.storage_root = dir;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn on(cx: &mut Context<Self>, f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> ui::Handler {
        Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| f(this, window, cx)))
    }
}

/// The daemon's settings with the fields this page edits taken from `draft`.
/// Theme, feeds, sign-in mode, Client ID and 18+ are saved by their own controls,
/// so a stale draft must never overwrite them.
pub fn with_page_fields(server: &Settings, draft: &Settings) -> Settings {
    Settings {
        sync_interval_minutes: draft.sync_interval_minutes,
        max_parallel_downloads: draft.max_parallel_downloads,
        initial_limit: draft.initial_limit,
        storage_root: draft.storage_root.clone(),
        autostart: draft.autostart,
        classifier: draft.classifier.clone(),
        ..server.clone()
    }
}

fn section(p: &Palette, title: &str) -> Div {
    ui::card(p).px(px(18.)).py(px(16.)).flex().flex_col().gap(px(14.)).child(ui::h2(title.to_string()))
}

fn field(p: &Palette, label: &str, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(6.)).child(ui::lbl(p, label.to_string())).child(control)
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_reset {
            self.needs_reset = false;
            self.reset_widgets(window, cx);
        }
        let p = Shell::palette(cx);
        let dirty = self.dirty();
        let d = self.draft.clone();

        let theme_item = |label: &str, choice: ThemeChoice, cx: &mut Context<Self>| -> (SharedString, bool, ui::Handler) {
            let shell = self.shell.clone();
            (
                label.to_string().into(),
                d.theme == choice,
                Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.draft.theme = choice;
                    this.server.theme = choice;
                    let _ = shell.update(cx, |s, cx| s.set_theme(choice, window, cx));
                    cx.notify();
                })),
            )
        };
        let theme_items = vec![
            theme_item("Системная", ThemeChoice::System, cx),
            theme_item("Тёмная", ThemeChoice::Dark, cx),
            theme_item("Светлая", ThemeChoice::Light, cx),
        ];

        let appearance = section(&p, "Оформление").gap(px(12.)).child(field(&p, "Тема", div().w(px(330.)).child(ui::segmented(&p, "theme", theme_items))));

        let sync = section(&p, "Синхронизация")
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(field(&p, "Как часто", Select::new(&self.interval)).flex_1().min_w_0())
                    .child(field(&p, "Одновременных загрузок", Select::new(&self.parallel)).flex_1().min_w_0()),
            )
            .child(field(&p, "При первой синхронизации загрузить", Select::new(&self.initial)));

        let general = section(&p, "Общие")
            .child(field(
                &p,
                "Папка загрузок",
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.root)))
                    .child(ui::button("browse", &p, Kind::Normal, None, "Обзор…", Self::on(cx, |this, window, cx| this.browse(window, cx)))),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(Switch::new("autostart").checked(d.autostart).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.autostart = *v;
                        cx.notify();
                    })))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child("Запускать вместе с Windows")),
            );

        let cls = &d.classifier;
        let categories = div().flex().flex_col().children(cls.categories.iter().enumerate().map(|(i, c)| {
            ui::row_divider(&p)
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(7.))
                .child(div().w(px(92.)).flex_none().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(c.name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(p.muted).child(c.prompts.join(" · ")))
                .child(
                    div()
                        .id(SharedString::from(format!("del-cat-{i}")))
                        .p(px(5.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.seg))
                        .child(ui::icon(IconName::Close, 15., p.muted))
                        .on_click(Self::on(cx, move |this, _, cx| {
                            if i < this.draft.classifier.categories.len() {
                                this.draft.classifier.categories.remove(i);
                                cx.notify();
                            }
                        })),
                )
        }));

        let add_form = self.adding.then(|| {
            ui::card(&p)
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(Input::new(&self.new_name))
                .child(Input::new(&self.new_prompts))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(ui::button("add-ok", &p, Kind::Primary, None, "Добавить", Self::on(cx, |this, window, cx| this.add_category(window, cx))))
                        .child(ui::button(
                            "add-cancel",
                            &p,
                            Kind::Normal,
                            None,
                            "Отмена",
                            Self::on(cx, |this, _, cx| {
                                this.adding = false;
                                cx.notify();
                            }),
                        )),
                )
        });

        let sorting = ui::card(&p)
            .px(px(18.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::h2("Автосортировка по папкам"))
                    .child(Switch::new("cls-enabled").checked(cls.enabled).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.classifier.enabled = *v;
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(ui::lbl(&p, "Уверенность"))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(format!("{:.2}", cls.threshold).replace('.', ","))),
                    )
                    .child(Slider::new(&self.threshold))
                    .child(div().text_size(px(12.)).text_color(p.muted).child("Если программа не уверена, файл попадёт в папку «unsorted»")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::lbl(&p, "Категории · папка и описание содержимого"))
                    .child(
                        ui::button(
                            "add-cat",
                            &p,
                            Kind::Normal,
                            Some(IconName::Plus),
                            "Добавить",
                            Self::on(cx, |this, _, cx| {
                                this.adding = true;
                                cx.notify();
                            }),
                        )
                        .h(px(30.)),
                    ),
            )
            .when_some(add_form, |d, f| d.child(f))
            .child(categories)
            .child(div().flex().child(ui::button(
                "reclassify-all",
                &p,
                Kind::Normal,
                Some(IconName::RefreshCw),
                "Пересортировать все файлы",
                {
                    let shell = self.shell.clone();
                    Box::new(move |_, _, cx| {
                        let _ = shell.update(cx, |s, cx| s.send(Request::Reclassify, cx));
                    })
                },
            )));

        let header_actions = vec![
            ui::button("cancel", &p, Kind::Normal, None, "Отменить", Self::on(cx, |this, _, cx| this.cancel(cx)))
                .when(!dirty, |b| b.opacity(0.5))
                .into_any_element(),
            ui::button("save", &p, Kind::Primary, None, "Сохранить", Self::on(cx, |this, _, cx| this.save(cx)))
                .when(!dirty, |b| b.opacity(0.5))
                .into_any_element(),
        ];
        let subtitle = if dirty { "Есть несохранённые изменения" } else { "Изменения применяются сразу после сохранения" };

        super::frame()
            .child(super::header(&p, "Настройки", subtitle, header_actions))
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .items_start()
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(16.)).child(appearance).child(sync).child(general))
                    .child(sorting.flex_grow(1.15).flex_shrink(1.).flex_basis(relative(0.)).min_w_0()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use likes_core::model::Platform;

    // plain std test: `gpui_kit::*` brings GPUI's own #[test] macro into scope
    #[::std::prelude::v1::test]
    fn save_keeps_changes_from_other_pages() {
        let mut draft = Settings { sync_interval_minutes: 360, ..Default::default() };
        draft.classifier.threshold = 0.5;
        // meanwhile the service page turned on 18+ and the theme changed
        let mut server = Settings::default();
        server.platform_mut(Platform::Reddit).download_nsfw = true;
        server.theme = ThemeChoice::Dark;
        let merged = with_page_fields(&server, &draft);
        assert_eq!(merged.sync_interval_minutes, 360);
        assert_eq!(merged.classifier.threshold, 0.5);
        assert!(merged.platform(Platform::Reddit).download_nsfw);
        assert_eq!(merged.theme, ThemeChoice::Dark);
    }
}
