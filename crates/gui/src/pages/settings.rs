use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState, SearchableVec};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, IndexPath};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::{CustomCharacter, Settings, ThemeChoice, ViewerChoice};
use std::rc::Rc;

use likes_core::model::{ApiTokenInfo, FolderKind, WebStatus};
use likes_core::protocol::{Request, Response};

use crate::backend::{Backend, Caps};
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
    (100, "Последние 100 постов"),
    (500, "Последние 500 постов"),
    (2000, "Последние 2000 постов"),
    (5000, "Последние 5000 постов"),
    (0, "Все посты"),
];
const PARALLEL: [u32; 8] = [1, 2, 3, 4, 6, 8, 12, 16];
const DELAYS: [(u32, &str); 6] = [(0, "Без паузы"), (500, "0,5 с"), (1000, "1 с"), (2000, "2 с"), (5000, "5 с"), (10_000, "10 с")];

/// Closest listed pause, so a value typed into settings.toml still shows something sensible.
fn delay_index(ms: u32) -> usize {
    DELAYS.iter().enumerate().min_by_key(|(_, d)| d.0.abs_diff(ms)).map(|(i, _)| i).unwrap_or(0)
}

type TextSelect = Entity<SelectState<SearchableVec<SharedString>>>;

pub struct SettingsPage {
    shell: WeakEntity<Shell>,
    backend: Rc<dyn Backend>,
    caps: Caps,
    server: Settings,
    draft: Settings,
    needs_reset: bool,
    interval: TextSelect,
    initial: TextSelect,
    parallel: TextSelect,
    delay: TextSelect,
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
    chars: Vec<CharRow>,
    char_subs: Vec<Subscription>,
    _subs: Vec<Subscription>,
}

/// One editable row of "Персонажи по тексту поста".
struct CharRow {
    name: Entity<InputState>,
    fandom: Entity<InputState>,
    aliases: Entity<InputState>,
}

const FOLDER_HINTS: [(FolderKind, &str); 6] = [
    (FolderKind::Art, "Рисунки и иллюстрации"),
    (FolderKind::Comics, "Есть теги comic, 4koma и похожие"),
    (FolderKind::Memes, "Есть тег meme или подпись поверх картинки"),
    (FolderKind::Photos, "Фотографии без рисованных персонажей"),
    (FolderKind::Screenshots, "Снимки экрана, текст"),
    (FolderKind::Other, "Не удалось определить"),
];

fn split_aliases(s: &str) -> Vec<String> {
    s.split([',', '·', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

fn index_of<T: PartialEq>(items: &[T], v: &T, fallback: usize) -> usize {
    items.iter().position(|x| x == v).unwrap_or(fallback)
}

fn text_select(labels: Vec<SharedString>, selected: usize, window: &mut Window, cx: &mut Context<SettingsPage>) -> TextSelect {
    cx.new(|cx| SelectState::new(SearchableVec::new(labels), Some(IndexPath::new(selected)), window, cx))
}

impl SettingsPage {
    pub fn new(st: Settings, shell: WeakEntity<Shell>, backend: Rc<dyn Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let delay = text_select(DELAYS.iter().map(|x| SharedString::from(x.1)).collect(), delay_index(st.download_delay_ms), window, cx);
        let root_value = st.storage_root.to_string_lossy().into_owned();
        let root = cx.new(|cx| InputState::new(window, cx).default_value(root_value));
        let threshold = cx.new(|_| SliderState::new().min(0.2).max(0.95).step(0.05).default_value(st.classifier.tag_threshold));
        let folders: Vec<(FolderKind, Entity<InputState>)> = FolderKind::ALL
            .iter()
            .map(|&k| {
                let v = st.classifier.folders.get(k).to_string();
                (k, cx.new(|cx| InputState::new(window, cx).default_value(v)))
            })
            .collect();

        let mut subs = vec![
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
            cx.subscribe(&delay, |this, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(v)) = ev else { return };
                if let Some((ms, _)) = DELAYS.iter().find(|x| x.1 == v.as_ref()) {
                    this.draft.download_delay_ms = *ms;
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

        let web_password = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Новый пароль, от 8 символов"));
        subs.push(cx.subscribe(&web_password, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) && this.web_password_result.is_some() {
                this.web_password_result = None;
                cx.notify();
            }
        }));

        let current_password = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Текущий пароль"));
        subs.push(cx.subscribe(&current_password, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) && this.web_password_result.is_some() {
                this.web_password_result = None;
                cx.notify();
            }
        }));
        let token_name = cx.new(|cx| InputState::new(window, cx).placeholder("Название, например «бэкап»"));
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
            interval,
            initial,
            parallel,
            delay,
            root,
            threshold,
            folders,
            web_password,
            web_password_result: None,
            chars: Vec::new(),
            char_subs: Vec::new(),
            _subs: subs,
        };
        page.rebuild_chars(window, cx);
        page.load_tokens(cx);
        page
    }

    /// Sends a request straight to the daemon; `then` gets its answer or error message.
    fn call(&self, req: Request, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, Result<Response, String>, &mut Context<Self>) + 'static) {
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

    fn load_tokens(&mut self, cx: &mut Context<Self>) {
        self.call(Request::ApiTokens, cx, |p, r, _| {
            if let Ok(Response::ApiTokens(t)) = r {
                p.tokens = t;
            }
        });
    }

    fn create_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.token_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.token_error = Some("Введите название токена".into());
            cx.notify();
            return;
        }
        self.token_name.update(cx, |s, cx| s.set_value("", window, cx));
        self.token_error = None;
        self.call(Request::CreateApiToken { name, read_only: self.token_read_only }, cx, |p, r, cx| match r {
            Ok(Response::ApiTokenCreated { token, .. }) => {
                p.new_token = Some(token);
                p.load_tokens(cx);
            }
            Ok(_) => p.load_tokens(cx),
            Err(e) => p.token_error = Some(e),
        });
    }

    fn revoke_token(&mut self, id: String, cx: &mut Context<Self>) {
        self.call(Request::RevokeApiToken { id }, cx, |p, r, cx| {
            if let Err(e) = r {
                p.token_error = Some(e);
            }
            p.load_tokens(cx);
        });
    }

    /// Browser: checks the current password and sets a new one; the server then
    /// ends every session, so the page goes back to sign-in.
    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_password.read(cx).value().to_string();
        let new = self.web_password.read(cx).value().to_string();
        if current.is_empty() {
            self.web_password_result = Some(Err("Введите текущий пароль".into()));
            cx.notify();
            return;
        }
        if new.chars().count() < 8 {
            self.web_password_result = Some(Err("Новый пароль должен быть не короче 8 символов".into()));
            cx.notify();
            return;
        }
        self.current_password.update(cx, |s, cx| s.set_value("", window, cx));
        self.web_password.update(cx, |s, cx| s.set_value("", window, cx));
        let task = self.backend.change_password(current, new, cx);
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |p, cx| {
                p.web_password_result = Some(r);
                cx.notify();
            });
        })
        .detach();
    }

    fn char_row(&mut self, c: &CustomCharacter, window: &mut Window, cx: &mut Context<Self>) {
        let mk = |v: String, ph: &str, window: &mut Window, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph).default_value(v))
        };
        let row = CharRow {
            name: mk(c.name.clone(), "Имя", window, cx),
            fandom: mk(c.fandom.clone(), "Фэндом", window, cx),
            aliases: mk(c.aliases.join(", "), "Через запятую", window, cx),
        };
        for input in [&row.name, &row.fandom, &row.aliases] {
            self.char_subs.push(cx.subscribe(input, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.collect_chars(cx);
                }
            }));
        }
        self.chars.push(row);
    }

    fn rebuild_chars(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chars.clear();
        self.char_subs.clear();
        for c in self.draft.classifier.characters.clone() {
            self.char_row(&c, window, cx);
        }
    }

    /// Copies the rows into `draft`.
    fn collect_chars(&mut self, cx: &mut Context<Self>) {
        self.draft.classifier.characters = self
            .chars
            .iter()
            .map(|r| CustomCharacter {
                name: r.name.read(cx).value().trim().to_string(),
                fandom: r.fandom.read(cx).value().trim().to_string(),
                aliases: split_aliases(&r.aliases.read(cx).value()),
            })
            .collect();
        cx.notify();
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
        let i = delay_index(d.download_delay_ms);
        self.delay.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(i)), window, cx));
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
        self.rebuild_chars(window, cx);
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

    /// Sends the typed password to the daemon right away (it is not part of
    /// settings.toml and never stays in the window after it is set).
    fn set_web_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let password = self.web_password.read(cx).value().to_string();
        if password.chars().count() < 8 {
            self.web_password_result = Some(Err("Пароль должен быть не короче 8 символов".into()));
            cx.notify();
            return;
        }
        self.web_password.update(cx, |s, cx| s.set_value("", window, cx));
        self.call(Request::SetWebPassword { password: Some(password) }, cx, |p, r, _| {
            p.web_password_result = Some(r.map(|_| ()));
        });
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
        download_delay_ms: draft.download_delay_ms,
        initial_limit: draft.initial_limit,
        storage_root: draft.storage_root.clone(),
        autostart: draft.autostart,
        classifier: draft.classifier.clone(),
        web: draft.web.clone(),
        ..server.clone()
    }
}

fn section(p: &Palette, title: &str) -> Div {
    ui::card(p).px(px(18.)).py(px(16.)).flex().flex_col().gap(px(14.)).child(ui::h2(title.to_string()))
}

fn field(p: &Palette, label: &str, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(6.)).child(ui::lbl(p, label.to_string())).child(control)
}

impl SettingsPage {
    /// Browser: the password this page was opened with.
    fn password_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let (note, color) = match &self.web_password_result {
            Some(Err(e)) => (e.clone(), p.danger),
            Some(Ok(())) => ("Пароль изменён. Войдите снова".to_string(), p.ok),
            None => ("После смены пароля нужно будет войти снова на всех устройствах".to_string(), p.muted),
        };
        section(p, "Пароль для входа")
            .gap(px(10.))
            .child(Input::new(&self.current_password).mask_toggle())
            .child(Input::new(&self.web_password).mask_toggle())
            .child(div().text_size(px(12.)).text_color(color).child(note))
            .child(div().flex().child(ui::button("change-password", p, Kind::Normal, None, "Сменить пароль", Self::on(cx, |this, window, cx| this.change_password(window, cx)))))
    }

    /// Tokens for scripts and other programs that use the web API.
    fn tokens_section(&self, p: &Palette, compact: bool, cx: &mut Context<Self>) -> Div {
        let mut card =
            section(p, "Токены для скриптов").gap(px(10.)).child(
                div().text_size(px(12.)).text_color(p.muted).line_height(relative(1.5)).child(
                    "Для программ, которые работают с API программы: заголовок Authorization: Bearer и токен. Токен с правом только на чтение не может запускать синхронизацию и менять настройки",
                ),
            );
        if let Some(token) = &self.new_token {
            let t = token.clone();
            card = card.child(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.read_only)
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(p.ok).child("Токен создан. Скопируйте его сейчас: потом его не показать"))
                    .child(div().text_size(px(13.)).font_family("monospace").whitespace_normal().child(token.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(ui::button(
                                "token-copy",
                                p,
                                Kind::Normal,
                                Some(IconName::Copy),
                                "Копировать",
                                Self::on(cx, move |this, _, cx| {
                                    let _ = this.shell.update(cx, |s, cx| s.copy_text(&t, "Токен скопирован", cx));
                                }),
                            ))
                            .child(ui::button(
                                "token-done",
                                p,
                                Kind::Normal,
                                None,
                                "Готово",
                                Self::on(cx, |this, _, cx| {
                                    this.new_token = None;
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }
        card = card.children(self.tokens.iter().map(|t| {
            let id = t.id.clone();
            let used = match t.last_used {
                Some(at) => format!("использован {}", crate::fmt::ago(at)),
                None => "ещё не использовался".to_string(),
            };
            ui::row_divider(p)
                .pt(px(10.))
                .flex()
                .when(compact, |d| d.flex_col())
                .when(!compact, |d| d.items_center())
                .gap(px(10.))
                .child(
                    div()
                        .when(!compact, |d| d.flex_1())
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(8.))
                                .child(div().max_w_full().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(t.name.clone()))
                                .when(t.read_only, |d| d.child(ui::tag("только чтение", p.muted, p.read_only))),
                        )
                        .child(div().text_size(px(12.)).text_color(p.muted).child(format!("создан {} · {used}", crate::fmt::when(t.created)))),
                )
                .child(
                    ui::button(
                        SharedString::from(format!("token-revoke-{}", t.id)),
                        p,
                        Kind::Danger,
                        None,
                        "Отозвать",
                        Self::on(cx, move |this, _, cx| this.revoke_token(id.clone(), cx)),
                    )
                    .when(compact, |d| d.self_start()),
                )
        }));
        card.child(
            ui::row_divider(p)
                .pt(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .when(compact, |d| d.flex_col())
                        .gap(px(8.))
                        .child(div().when(!compact, |d| d.flex_1()).min_w_0().child(Input::new(&self.token_name)))
                        .child(ui::button(
                            "token-create",
                            p,
                            Kind::Normal,
                            Some(IconName::Plus),
                            "Создать",
                            Self::on(cx, |this, window, cx| this.create_token(window, cx)),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(Switch::new("token-ro").checked(self.token_read_only).on_click(cx.listener(|this, v: &bool, _, cx| {
                            this.token_read_only = *v;
                            cx.notify();
                        })))
                        .child(div().text_size(px(13.)).child("Только чтение")),
                )
                .when_some(self.token_error.clone(), |d, e| d.child(div().text_size(px(12.)).text_color(p.danger).child(e))),
        )
    }

    fn web_section(&self, p: &Palette, d: &Settings, st: &WebStatus, cx: &mut Context<Self>) -> Div {
        let (pw_note, pw_color) = match &self.web_password_result {
            Some(Err(e)) => (e.clone(), p.danger),
            Some(Ok(())) => ("Пароль задан. Все входы в браузере сброшены".to_string(), p.ok),
            None if st.password_set => ("Пароль задан. Если поменять его, все входы сбросятся".to_string(), p.ok),
            None => ("Пароль не задан. Без него веб-сервер не откроется".to_string(), p.muted),
        };
        let address: AnyElement = if st.running {
            let first = st.urls.first().cloned().unwrap_or_default();
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_none().child(ui::lbl(p, "Адрес")))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).children(st.urls.iter().enumerate().map(|(i, u)| {
                    let u2 = u.clone();
                    let b = self.backend.clone();
                    ui::link(SharedString::from(format!("web-url-{i}")), p, u.clone(), Box::new(move |_, _, _| b.open_url(&u2)))
                })))
                .child({
                    let b = self.backend.clone();
                    ui::button("web-open", p, Kind::Normal, Some(IconName::ExternalLink), "Открыть", Box::new(move |_, _, _| b.open_url(&first)))
                })
                .into_any_element()
        } else {
            let text = match (&st.error, d.web.enabled) {
                (Some(e), _) => e.clone(),
                (None, true) if self.server.web.enabled => "Запускается…".to_string(),
                (None, true) => "Включится после сохранения".to_string(),
                (None, false) => "Выключено".to_string(),
            };
            let color = if st.error.is_some() { p.danger } else { p.muted };
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_none().child(ui::lbl(p, "Адрес")))
                .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(color).child(text))
                .into_any_element()
        };
        ui::card(p)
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
                    .gap(px(12.))
                    .child(ui::h2("Веб-сервер"))
                    .child(Switch::new("web-enabled").checked(d.web.enabled).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.web.enabled = *v;
                        cx.notify();
                    }))),
            )
            .child(div().text_size(px(12.)).text_color(p.muted).child("Вся программа в браузере по паролю: библиотека, аккаунты, настройки. Работает, пока запущена программа"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(ui::lbl(p, "Пароль"))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(Input::new(&self.web_password).mask_toggle()))
                            .child(ui::button("web-password", p, Kind::Normal, None, "Задать пароль", Self::on(cx, |this, window, cx| this.set_web_password(window, cx)))),
                    )
                    .child(div().text_size(px(12.)).text_color(pw_color).child(pw_note)),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .child(div().pt(px(2.)).child(Switch::new("web-lan").checked(d.web.lan).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.web.lan = *v;
                        cx.notify();
                    }))))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child("Доступ из домашней сети"))
                            .child(div().text_size(px(12.)).text_color(p.muted).child(
                                if self.caps.windows {
                                    "Можно открыть с телефона или другого компьютера. Windows спросит разрешение для брандмауэра"
                                } else {
                                    "Можно открыть с телефона или другого компьютера. Если включён брандмауэр, откройте в нём порт 8790"
                                },
                            )),
                    ),
            )
            .when(d.web.lan, |c| {
                c.child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.warn_border)
                        .bg(p.warn_bg)
                        .flex()
                        .items_start()
                        .gap(px(10.))
                        .child(div().pt(px(1.)).child(ui::icon(IconName::TriangleAlert, 15., p.warn)))
                        .child(div().flex_1().min_w_0().text_size(px(12.)).line_height(relative(1.5)).text_color(p.warn).child(
                            "Соединение не шифруется: пароль, cookie аккаунтов и настройки идут по сети открытым текстом. Включайте только дома, не в общественной Wi-Fi",
                        )),
                )
            })
            .child(ui::row_divider(p).pt(px(12.)).child(address))
    }

    /// The server's web server: always on, its address set when it was started.
    fn server_web_section(&self, p: &Palette, st: &WebStatus) -> Div {
        let url = st.urls.first().cloned();
        ui::card(p)
            .px(px(18.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().flex().items_center().gap(px(8.)).child(ui::h2("Веб-сервер")).child(ui::tag("режим сервера", p.accent_text, p.accent_soft)))
            .child(div().text_size(px(12.)).text_color(p.muted).line_height(relative(1.5)).child(
                "Работает всегда: в режиме сервера через него управляется программа. Адрес и порт задаются при запуске, см. docs/SERVER.md",
            ))
            .when_some(url, |c, u| {
                c.child(
                    ui::row_divider(p)
                        .pt(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().flex_none().child(ui::lbl(p, "Адрес")))
                        .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(p.accent_text).child(u)),
                )
            })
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

        let viewer_item = |label: &str, choice: ViewerChoice, cx: &mut Context<Self>| -> (SharedString, bool, ui::Handler) {
            (
                label.to_string().into(),
                d.viewer == choice,
                Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.draft.viewer = choice;
                    cx.notify();
                })),
            )
        };
        let compact = self.shell.upgrade().is_some_and(|s| s.read(cx).compact);
        let viewer_items = vec![
            viewer_item(if compact { "Встроенный" } else { "Встроенный просмотрщик" }, ViewerChoice::Builtin, cx),
            viewer_item(if compact && !self.caps.local { "Новая вкладка" } else if compact { "Системный" } else { "Системная программа" }, ViewerChoice::System, cx),
        ];
        let viewing = section(&p, "Просмотр").gap(px(12.)).child(
            field(&p, "Открывать картинки", div().w_full().max_w(px(420.)).child(ui::segmented(&p, "viewer", viewer_items))).child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child("Двойной клик, Enter и кнопка «Открыть» в библиотеке. В браузере вместо системной программы открывается новая вкладка с оригиналом."),
            ),
        );

        let appearance = section(&p, "Оформление")
            .gap(px(12.))
            .child(field(&p, "Тема", div().w_full().max_w(px(330.)).child(ui::segmented(&p, "theme", theme_items))));

        let sync = section(&p, "Синхронизация")
            .child(
                div()
                    .flex()
                    .when(compact, |d| d.flex_col())
                    .gap(px(12.))
                    .child(field(&p, "Как часто", Select::new(&self.interval)).flex_1().min_w_0())
                    .child(field(&p, "Одновременных загрузок", Select::new(&self.parallel)).flex_1().min_w_0()),
            )
            .child(
                field(&p, "Пауза между загрузками", Select::new(&self.delay))
                    .child(div().text_size(px(12.)).text_color(p.muted).child("Ждать перед каждым файлом. Помогает, если сервис ограничивает частоту запросов")),
            )
            .child(field(&p, "При первой синхронизации из каждой ленты", Select::new(&self.initial)));

        let root_path = self.root.read(cx).value();
        let general = section(&p, "Общие")
            .child(field(
                &p,
                "Папка загрузок",
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.root)))
                    .when(self.caps.local, |d| {
                        d.child(ui::button("browse", &p, Kind::Normal, None, "Обзор…", Self::on(cx, |this, window, cx| this.browse(window, cx))))
                    }),
            ).when(compact && root_path.chars().count() > 22, |field| {
                field.child(div().text_size(px(12.)).text_color(p.muted).whitespace_normal().child(root_path.to_string()))
            }))
            .when(self.caps.local, |g| g.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(Switch::new("autostart").checked(d.autostart).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.autostart = *v;
                        cx.notify();
                    })))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(if cfg!(windows) { "Запускать вместе с Windows" } else { "Запускать при входе в систему" })),
            ));

        let cls = &d.classifier;
        let device = self.shell.upgrade().and_then(|s| s.read(cx).status.as_ref().and_then(|st| st.classifier_device.clone()));
        let toggle = |id: &'static str, on: bool, title: &str, note: String, f: fn(&mut Settings, bool), cx: &mut Context<Self>| {
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .child(div().pt(px(2.)).child(Switch::new(id).checked(on).on_click(cx.listener(move |this, v: &bool, _, cx| {
                    f(&mut this.draft, *v);
                    cx.notify();
                }))))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(title.to_string()))
                        .child(div().text_size(px(12.)).text_color(p.muted).child(note)),
                )
        };
        let gpu_note = match (&device, cls.gpu) {
            (Some(dev), true) if dev != "Процессор" => format!("Сейчас: {dev} — разбор примерно в 8 раз быстрее"),
            (_, true) => "Видеокарта сейчас не используется, разбор идёт на процессоре".to_string(),
            (_, false) => "Для ускорения нужен DirectML. Его можно скачать в разделе «Компоненты»".to_string(),
        };
        let tags = section(&p, "Теги")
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
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(format!("{:.2}", cls.tag_threshold).replace('.', ","))),
                    )
                    .child(Slider::new(&self.threshold))
                    .child(div().text_size(px(12.)).text_color(p.muted).child("Ниже — больше тегов, выше — меньше, но точнее. Персонажи всегда с уверенностью от 0,75")),
            )
            .child(toggle(
                "write-tags",
                cls.write_tags,
                "Записывать теги в файлы",
                if self.caps.windows {
                    "Персонажи, фэндом и теги видны в Проводнике в поле «Теги» и находятся поиском".into()
                } else {
                    "Персонажи, фэндом и теги записываются в метаданные XMP: их видят digiKam, Shotwell и другие программы для фото".into()
                },
                |s, v| s.classifier.write_tags = v,
                cx,
            ))
            .child(toggle(
                "nsfw-image",
                cls.nsfw_from_image,
                "Определять 18+ по картинке",
                "Считать 18+ и откровенные картинки из постов без отметки автора. Работает вместе с переключателем 18+ на странице сервиса".into(),
                |s, v| s.classifier.nsfw_from_image = v,
                cx,
            ))
            // DirectML is Windows only; on Linux the models run on the processor
            .when(self.caps.windows, |d| d.child(toggle("gpu", cls.gpu, "Ускорять на видеокарте", gpu_note, |s, v| s.classifier.gpu = v, cx)));

        let sorting = ui::card(&p)
            .px(px(18.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::h2("Сортировка по папкам"))
                    .child(Switch::new("cls-enabled").checked(cls.enabled).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.classifier.enabled = *v;
                        cx.notify();
                    }))),
            )
            .child(div().text_size(px(12.)).text_color(p.muted).child("Папку выбирает программа по тегам. Названия папок можно поменять"))
            .children(self.folders.iter().map(|(k, input)| {
                let hint = FOLDER_HINTS.iter().find(|h| h.0 == *k).map(|h| h.1).unwrap_or("");
                ui::row_divider(&p)
                    .flex()
                    .when(compact, |d| d.flex_col().gap(px(4.)))
                    .when(!compact, |d| d.items_center().gap(px(12.)))
                    .pt(px(8.))
                    .child(div().when(!compact, |d| d.w(px(130.))).flex_none().child(Input::new(input)))
                    .child(div().when(!compact, |d| d.flex_1()).min_w_0().text_size(px(12.)).text_color(p.muted).child(hint))
            }))
            .child(div().pt(px(4.)).flex().child(ui::button(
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

        let char_field = |title: &str, input: &Entity<InputState>| {
            if compact {
                field(&p, title, Input::new(input))
            } else {
                div().flex_1().min_w_0().child(Input::new(input))
            }
        };
        let char_rows = self.chars.iter().enumerate().map(|(i, r)| {
            div()
                .flex()
                .when(compact, |d| d.flex_col().border_t_1().border_color(p.divider).pt(px(8.)))
                .when(!compact, |d| d.items_center())
                .gap(px(8.))
                .child(char_field("Имя", &r.name))
                .child(char_field("Фэндом", &r.fandom))
                .child(char_field("Другие написания", &r.aliases))
                .child(
                    div()
                        .id(SharedString::from(format!("char-rm-{i}")))
                        .when(compact, |d| d.self_end())
                        .cursor_pointer()
                        .p(px(4.))
                        .child(ui::icon(IconName::Close, 13., p.muted))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if i < this.chars.len() {
                                this.chars.remove(i);
                                this.collect_chars(cx);
                            }
                        })),
                )
        });
        let char_rows: Vec<Div> = char_rows.collect();
        let col_head = |t: &str| div().flex_1().min_w_0().text_size(px(12.)).text_color(p.muted).child(t.to_string());
        let characters = ui::card(&p)
            .px(px(18.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .justify_between()
                    .child(ui::h2("Персонажи по тексту поста"))
                    .child(ui::button(
                        "char-add",
                        &p,
                        Kind::Normal,
                        Some(IconName::Plus),
                        "Добавить",
                        Self::on(cx, |this, window, cx| {
                            this.char_row(&CustomCharacter::default(), window, cx);
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child("Для новых персонажей, которых программа не узнаёт по картинке. Если имя есть в названии поста или хэштегах, персонаж добавится в теги"),
            )
            .when(!compact && !self.chars.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(col_head("Имя"))
                        .child(col_head("Фэндом"))
                        .child(col_head("Другие написания"))
                        .child(div().w(px(21.))),
                )
            })
            .children(char_rows)
            .child(div().text_size(px(12.)).text_color(p.muted).child(
                "Персонажей, которых программа уже знает (около 2 750), можно не добавлять: их имена тоже ищутся в тексте поста",
            ));

        let web_status = self.shell.upgrade().and_then(|s| s.read(cx).status.as_ref().map(|st| st.web.clone())).unwrap_or_default();
        let web = if self.caps.local {
            self.web_section(&p, &d, &web_status, cx)
        } else if self.caps.server {
            div().flex().flex_col().gap(px(16.)).child(self.server_web_section(&p, &web_status)).child(self.password_section(&p, cx))
        } else {
            // a desktop's web server opened in a browser: it is not switched off from there
            self.password_section(&p, cx)
        };
        let tokens = self.tokens_section(&p, compact, cx);

        let header_actions = vec![
            ui::button("cancel", &p, Kind::Normal, None, "Отменить", Self::on(cx, |this, _, cx| this.cancel(cx)))
                .when(!dirty, |b| b.opacity(0.5))
                .into_any_element(),
            ui::button("save", &p, Kind::Primary, None, "Сохранить", Self::on(cx, |this, _, cx| this.save(cx)))
                .when(!dirty, |b| b.opacity(0.5))
                .into_any_element(),
        ];
        let subtitle = if dirty { "Есть несохранённые изменения" } else { "Изменения применяются сразу после сохранения" };

        super::frame_for(compact)
            .child(super::header(&p, "Настройки", subtitle, header_actions))
            .child(
                super::columns(compact)
                    .gap(px(16.))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(16.)).child(appearance).child(viewing).child(sync).child(general).child(tags))
                    .child(
                        div()
                            .flex_grow(1.15)
                            .flex_shrink(1.)
                            .flex_basis(relative(0.))
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(16.))
                            .child(crate::components::settings(&p, self.shell.clone(), self.caps.windows, cx))
                            .child(sorting)
                            .child(characters)
                            .child(web)
                            .child(tokens),
                    ),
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
        draft.classifier.tag_threshold = 0.6;
        // meanwhile the service page turned on 18+ and the theme changed
        let mut server = Settings::default();
        server.platform_mut(Platform::Reddit).download_nsfw = true;
        server.theme = ThemeChoice::Dark;
        let merged = with_page_fields(&server, &draft);
        assert_eq!(merged.sync_interval_minutes, 360);
        assert_eq!(merged.classifier.tag_threshold, 0.6);
        assert!(merged.platform(Platform::Reddit).download_nsfw);
        assert_eq!(merged.theme, ThemeChoice::Dark);
    }
}
