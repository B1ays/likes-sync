//! Settings page: the draft, saving it, and the order of the sections. Each section is
//! drawn in the file named after it.

mod access;
mod classifier;
mod general;
mod sync;
mod updates;
mod web;

use likes_core::t;
use std::rc::Rc;

use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SearchableVec, SelectEvent, SelectState};
use gpui_kit::component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::Settings;
use likes_core::model::{AiLevel, ApiTokenInfo, FolderKind};
use likes_core::protocol::{Request, Response};

use crate::backend::{Backend, Caps};
use crate::palette::Palette;
use crate::shell::Shell;
use crate::ui::{self, Kind};

use general::{LANGUAGES, language_index};
use sync::{DELAYS, INITIAL, INTERVALS, PARALLEL, delay_index};
use updates::{PERIODS, period_index};

type TextSelect = Entity<SelectState<SearchableVec<SharedString>>>;

pub struct SettingsPage {
    shell: WeakEntity<Shell>,
    backend: Rc<dyn Backend>,
    caps: Caps,
    server: Settings,
    draft: Settings,
    needs_reset: bool,
    language: TextSelect,
    interval: TextSelect,
    initial: TextSelect,
    parallel: TextSelect,
    delay: TextSelect,
    /// How often to look for a new version of the program.
    period: TextSelect,
    root: Entity<InputState>,
    threshold: Entity<SliderState>,
    folders: Vec<(FolderKind, Entity<InputState>)>,
    web_password: Entity<InputState>,
    /// Result of the last "Задать пароль": Ok(()) or the daemon's error.
    web_password_result: Option<Result<(), String>>,
    /// Browser: the current password, needed to set a new one.
    current_password: Entity<InputState>,
    tokens: Vec<ApiTokenInfo>,
    token_name: Entity<InputState>,
    token_read_only: bool,
    /// A token just created: shown once.
    new_token: Option<String>,
    token_error: Option<String>,
    _subs: Vec<Subscription>,
}

fn index_of<T: PartialEq>(items: &[T], v: &T, fallback: usize) -> usize {
    items.iter().position(|x| x == v).unwrap_or(fallback)
}

fn text_select(
    labels: Vec<SharedString>,
    selected: usize,
    window: &mut Window,
    cx: &mut Context<SettingsPage>,
) -> TextSelect {
    cx.new(|cx| {
        SelectState::new(SearchableVec::new(labels), Some(IndexPath::new(selected)), window, cx)
    })
}

impl SettingsPage {
    pub fn new(
        st: Settings,
        shell: WeakEntity<Shell>,
        backend: Rc<dyn Backend>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let language = text_select(
            LANGUAGES.iter().map(|x| SharedString::from(x.1.get())).collect(),
            language_index(st.language),
            window,
            cx,
        );
        let ivals: Vec<u32> = INTERVALS.iter().map(|x| x.0).collect();
        let inits: Vec<u32> = INITIAL.iter().map(|x| x.0).collect();
        let interval = text_select(
            INTERVALS.iter().map(|x| SharedString::from(x.1.get())).collect(),
            index_of(&ivals, &st.sync_interval_minutes, 1),
            window,
            cx,
        );
        let initial = text_select(
            INITIAL.iter().map(|x| SharedString::from(x.1.get())).collect(),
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
        let delay = text_select(
            DELAYS.iter().map(|x| SharedString::from(x.1.get())).collect(),
            delay_index(st.download_delay_ms),
            window,
            cx,
        );
        let period = text_select(
            PERIODS.iter().map(|x| SharedString::from(x.1.get())).collect(),
            period_index(st.updates.every_hours),
            window,
            cx,
        );
        let root_value = st.storage_root.to_string_lossy().into_owned();
        let root = cx.new(|cx| InputState::new(window, cx).default_value(root_value));
        let threshold = cx.new(|_| {
            SliderState::new()
                .min(0.2)
                .max(0.95)
                .step(0.05)
                .default_value(st.classifier.tag_threshold)
        });
        let folders: Vec<(FolderKind, Entity<InputState>)> = FolderKind::ALL
            .iter()
            .map(|&k| {
                let v = st.classifier.folders.get(k).to_string();
                (k, cx.new(|cx| InputState::new(window, cx).default_value(v)))
            })
            .collect();

        let mut subs = vec![
            // like the theme, the language applies at once, without "Save"
            cx.subscribe(
                &language,
                |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                    let SelectEvent::Confirm(Some(v)) = ev else { return };
                    if let Some(&(choice, _)) = LANGUAGES.iter().find(|x| x.1.get() == v.as_ref()) {
                        this.draft.language = choice;
                        this.server.language = choice;
                        let _ = this.shell.update(cx, |s, cx| s.set_language(choice, cx));
                        cx.notify();
                    }
                },
            ),
            cx.subscribe(
                &interval,
                |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                    let SelectEvent::Confirm(Some(v)) = ev else { return };
                    if let Some((m, _)) = INTERVALS.iter().find(|x| x.1.get() == v.as_ref()) {
                        this.draft.sync_interval_minutes = *m;
                        cx.notify();
                    }
                },
            ),
            cx.subscribe(&initial, |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(v)) = ev else { return };
                if let Some((n, _)) = INITIAL.iter().find(|x| x.1.get() == v.as_ref()) {
                    this.draft.initial_limit = *n;
                    cx.notify();
                }
            }),
            cx.subscribe(
                &parallel,
                |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                    let SelectEvent::Confirm(Some(v)) = ev else { return };
                    if let Ok(n) = v.parse::<usize>() {
                        this.draft.max_parallel_downloads = n as _;
                        cx.notify();
                    }
                },
            ),
            cx.subscribe(&delay, |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(v)) = ev else { return };
                if let Some((ms, _)) = DELAYS.iter().find(|x| x.1.get() == v.as_ref()) {
                    this.draft.download_delay_ms = *ms;
                    cx.notify();
                }
            }),
            cx.subscribe(&period, |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(v)) = ev else { return };
                if let Some((hours, _)) = PERIODS.iter().find(|x| x.1.get() == v.as_ref()) {
                    this.draft.updates.every_hours = *hours;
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
                this.draft.classifier.tag_threshold = (x * 100.).round() / 100.;
                cx.notify();
            }),
        ];
        for (k, input) in &folders {
            let k = *k;
            subs.push(cx.subscribe(input, move |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    *this.draft.classifier.folders.get_mut(k) = input.read(cx).value().to_string();
                    cx.notify();
                }
            }));
        }

        let web_password = cx.new(|cx| {
            InputState::new(window, cx).masked(true).placeholder(t!(settings.new_password_hint))
        });
        subs.push(cx.subscribe(&web_password, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) && this.web_password_result.is_some() {
                this.web_password_result = None;
                cx.notify();
            }
        }));

        let current_password = cx.new(|cx| {
            InputState::new(window, cx).masked(true).placeholder(t!(settings.current_password_hint))
        });
        subs.push(cx.subscribe(&current_password, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) && this.web_password_result.is_some() {
                this.web_password_result = None;
                cx.notify();
            }
        }));
        let token_name =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!(settings.token_name_hint)));
        let caps = backend.caps();

        let mut page = Self {
            shell,
            backend,
            caps,
            current_password,
            tokens: Vec::new(),
            token_name,
            token_read_only: true,
            new_token: None,
            token_error: None,
            server: st.clone(),
            draft: st,
            needs_reset: false,
            language,
            interval,
            initial,
            parallel,
            delay,
            period,
            root,
            threshold,
            folders,
            web_password,
            web_password_result: None,
            _subs: subs,
        };
        page.load_tokens(cx);
        page
    }

    /// Sends a request straight to the daemon; `then` gets its answer or error message.
    fn call(
        &self,
        req: Request,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<Response, String>, &mut Context<Self>) + 'static,
    ) {
        let task = self.backend.call(req, cx);
        cx.spawn(async move |this, cx| {
            let r = match task.await {
                Ok(Response::Error { message }) => Err(message),
                r => r,
            };
            let _ = this.update(cx, |p, cx| {
                then(p, r, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn on(
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> ui::Handler {
        Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| f(this, window, cx)))
    }

    fn dirty(&self) -> bool {
        with_page_fields(&self.server, &self.draft) != self.server
    }

    /// New settings arrived from the daemon (after a save or from elsewhere).
    pub fn server_changed(&mut self, st: Settings, cx: &mut Context<Self>) {
        let was_dirty = self.dirty();
        let mut pending = self.draft.clone();
        let moved = self.server.storage_root != st.storage_root;
        follow_move(&mut pending, &self.server, &st);
        let language_changed = self.server.language != st.language;
        self.server = st;
        // Fields owned by other pages always follow the daemon; unsaved edits made
        // here survive unless the daemon now holds exactly those values.
        self.draft =
            if was_dirty { with_page_fields(&self.server, &pending) } else { self.server.clone() };
        if !self.dirty() || language_changed || moved {
            self.needs_reset = true;
        }
        cx.notify();
    }

    /// Puts the widgets back in step with `draft`.
    fn reset_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = self.draft.clone();
        let i = language_index(d.language);
        self.language.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
        let ivals: Vec<u32> = INTERVALS.iter().map(|x| x.0).collect();
        let inits: Vec<u32> = INITIAL.iter().map(|x| x.0).collect();
        let i = index_of(&ivals, &d.sync_interval_minutes, 1);
        self.interval.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
        let i = index_of(&inits, &d.initial_limit, 1);
        self.initial.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
        let i = index_of(&PARALLEL, &{ d.max_parallel_downloads }, 3);
        self.parallel.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
        let i = delay_index(d.download_delay_ms);
        self.delay.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
        let i = period_index(d.updates.every_hours);
        self.period.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
        let root = d.storage_root.to_string_lossy().into_owned();
        if self.root.read(cx).value().as_ref() != root {
            self.root.update(cx, |s, cx| s.set_value(root, window, cx));
        }
        self.threshold.update(cx, |s, cx| s.set_value(d.classifier.tag_threshold, window, cx));
        for (k, input) in &self.folders {
            let v = d.classifier.folders.get(*k).to_string();
            if input.read(cx).value().as_ref() != v {
                input.update(cx, |s, cx| s.set_value(v, window, cx));
            }
        }
    }

    /// This page replaces `old`, made in another language.
    pub(crate) fn take_over(&mut self, old: &mut Self) {
        self.draft = old.draft.clone();
        self.new_token = old.new_token.take();
        self.needs_reset = true;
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
        self.needs_reset = true;
        cx.notify();
    }
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_reset {
            self.needs_reset = false;
            self.reset_widgets(window, cx);
        }
        let p = Shell::palette(cx);
        let dirty = self.dirty();
        let ai = self.draft.classifier.ai;
        let (compact, scroll) = match self.shell.upgrade() {
            Some(s) => (s.read(cx).compact, s.read(cx).main_scroll.clone()),
            None => (false, ScrollHandle::new()),
        };

        let header_actions = vec![
            ui::button(
                "cancel",
                &p,
                Kind::Normal,
                None,
                t!(settings.cancel),
                Self::on(cx, |this, _, cx| this.cancel(cx)),
            )
            .when(!dirty, |b| b.opacity(0.5))
            .into_any_element(),
            ui::button(
                "save",
                &p,
                Kind::Primary,
                None,
                t!(settings.save),
                Self::on(cx, |this, _, cx| this.save(cx)),
            )
            .when(!dirty, |b| b.opacity(0.5))
            .into_any_element(),
        ];
        let subtitle = if dirty { t!(settings.unsaved) } else { t!(settings.subtitle) };

        let head = div().child(super::header(&p, t!(nav.settings), subtitle, header_actions));
        let body = div().child(
            super::columns(compact)
                .gap(px(16.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .child(self.appearance_section(&p, cx))
                        .child(self.viewing_section(&p, compact, cx))
                        .child(self.sync_section(&p, compact))
                        .child(self.general_section(&p, compact, cx))
                        .child(self.updates_section(&p, cx))
                        .child(self.ai_section(&p, cx))
                        .when(ai != AiLevel::None, |d| d.child(self.tags_section(&p, cx))),
                )
                .child(
                    div()
                        .flex_grow(1.15)
                        .flex_shrink(1.)
                        .flex_basis(relative(0.))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .when(ai != AiLevel::None, |d| {
                            d.child(crate::components::settings(
                                &p,
                                self.shell.clone(),
                                ai,
                                self.caps.windows,
                                cx,
                            ))
                            .child(self.sorting_section(&p, compact, cx))
                        })
                        .child(self.web_card(&p, cx))
                        .child(self.tokens_section(&p, compact, cx)),
                ),
        );
        super::screen(compact, crate::frame::shown(window), &scroll, head, body)
    }
}

/// The library can be moved from another page: a path that was not edited is the new one.
fn follow_move(draft: &mut Settings, before: &Settings, now: &Settings) {
    if draft.storage_root == before.storage_root {
        draft.storage_root = now.storage_root.clone();
    }
}

/// The daemon's settings with the fields this page edits taken from `draft`.
/// Theme, feeds, sign-in mode, Client ID and 18+ are saved by their own controls,
/// so a stale draft must never overwrite them.
pub fn with_page_fields(server: &Settings, draft: &Settings) -> Settings {
    Settings {
        sync_interval_minutes: draft.sync_interval_minutes,
        max_parallel_downloads: draft.max_parallel_downloads,
        download_delay_ms: draft.download_delay_ms,
        initial_limit: draft.initial_limit,
        storage_root: draft.storage_root.clone(),
        autostart: draft.autostart,
        viewer: draft.viewer,
        classifier: draft.classifier.clone(),
        web: draft.web.clone(),
        updates: draft.updates.clone(),
        ..server.clone()
    }
}

fn section(p: &Palette, title: &str) -> Div {
    ui::card(p)
        .px(px(18.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(ui::h2(title.to_string()))
}

fn field(p: &Palette, label: &str, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(6.)).child(ui::lbl(p, label.to_string())).child(control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use likes_core::config::{LanguageChoice, ThemeChoice};
    use likes_core::model::Platform;

    #[::std::prelude::v1::test]
    fn an_unsaved_edit_does_not_bring_back_a_moved_folder() {
        let at = |path: &str| Settings { storage_root: path.into(), ..Default::default() };
        let mut draft = Settings { sync_interval_minutes: 360, ..at("/old") };
        follow_move(&mut draft, &at("/old"), &at("/new"));
        assert_eq!(draft.storage_root, std::path::Path::new("/new"));
        let mut draft = at("/typed");
        follow_move(&mut draft, &at("/old"), &at("/new"));
        assert_eq!(draft.storage_root, std::path::Path::new("/typed"));
    }

    // plain std test: `gpui_kit::*` brings GPUI's own #[test] macro into scope
    #[::std::prelude::v1::test]
    fn save_keeps_changes_from_other_pages() {
        let mut draft = Settings { sync_interval_minutes: 360, ..Default::default() };
        draft.classifier.tag_threshold = 0.6;
        // meanwhile the service page turned on 18+ and the theme changed
        let mut server = Settings::default();
        server.platform_mut(Platform::REDDIT).download_nsfw = true;
        server.theme = ThemeChoice::Dark;
        server.language = LanguageChoice::En;
        let merged = with_page_fields(&server, &draft);
        assert_eq!(merged.sync_interval_minutes, 360);
        assert_eq!(merged.classifier.tag_threshold, 0.6);
        assert!(merged.platform(Platform::REDDIT).download_nsfw);
        assert_eq!(merged.theme, ThemeChoice::Dark);
        assert_eq!(merged.language, LanguageChoice::En);
    }
}
