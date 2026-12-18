//! Root view: sidebar, page routing, daemon data and actions.

use std::collections::VecDeque;

use chrono::{DateTime, Utc};
use futures::StreamExt;
use gpui_kit::component::{ActiveTheme, IconName, Theme, ThemeMode};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use likes_core::config::{Settings, ThemeChoice};
use likes_core::model::{AccountStatus, DaemonStatus, MediaRecord, Platform, StorageStats, SyncPhase, TagCount, TagKind, TagRef};
use likes_ipc::{Event, LogLevel, Request, Response};

use crate::bridge::{self, Msg};
use crate::fmt;
use crate::palette::Palette;
use crate::ui::{self, Handler};

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Overview,
    Library,
    Accounts,
    Service(Platform),
    Storage,
    Settings,
}

pub struct LogLine {
    pub at: DateTime<Utc>,
    pub level: LogLevel,
    pub text: String,
}

pub struct Shell {
    pub page: Page,
    pub connected: bool,
    pub status: Option<DaemonStatus>,
    pub accounts: Vec<AccountStatus>,
    pub stats: Option<StorageStats>,
    pub recent: Vec<MediaRecord>,
    pub journal: VecDeque<LogLine>,
    pub settings: Settings,
    stats_refresh_queued: bool,
    pub(crate) settings_page: Option<Entity<crate::pages::settings::SettingsPage>>,
    pub(crate) service_inputs: crate::pages::service::ServiceInputs,
    /// Enter pressed in the sign-in link field; handled in render, which has the window.
    pub(crate) pending_link_login: bool,
    pub lib: crate::pages::library::Library,
    /// A tag picked in the library search field; added in render, which has the window.
    pub(crate) pending_library_pick: Option<TagRef>,
    pub top_characters: Vec<TagCount>,
    pub top_tags: Vec<TagCount>,
    pub thumbs: crate::thumbs::Thumbs,
    main_scroll: ScrollHandle,
    /// Page shown in the last frame: a new page starts at the top.
    shown_page: Option<Page>,
    _subs: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load().unwrap_or_default();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Msg>();
        bridge::spawn_event_thread(tx);
        cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.next().await {
                if this.update(cx, |s, cx| s.on_msg(msg, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let subs = vec![cx.observe_window_appearance(window, |this, window, cx| {
            if this.settings.theme == ThemeChoice::System {
                apply_theme(ThemeChoice::System, window, cx);
            }
        })];
        apply_theme(settings.theme, window, cx);
        let service_inputs = crate::pages::service::ServiceInputs::new(&settings, window, cx);
        let lib = crate::pages::library::Library::new(window, cx);

        Self {
            page: Page::Overview,
            connected: false,
            status: None,
            accounts: Vec::new(),
            stats: None,
            recent: Vec::new(),
            journal: VecDeque::new(),
            settings,
            stats_refresh_queued: false,
            settings_page: None,
            service_inputs,
            pending_link_login: false,
            lib,
            pending_library_pick: None,
            top_characters: Vec::new(),
            top_tags: Vec::new(),
            thumbs: Default::default(),
            main_scroll: ScrollHandle::new(),
            shown_page: None,
            _subs: subs,
        }
    }

    pub fn palette(cx: &App) -> Palette {
        Palette::for_dark(cx.theme().is_dark())
    }

    // ---- daemon plumbing -------------------------------------------------

    /// Sends a request on the background executor, then hands the response to `then`.
    pub fn request(
        &mut self,
        req: Request,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Response, &mut Context<Self>) + 'static,
    ) {
        let task = cx.background_executor().spawn(async move { bridge::call(req) });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok(resp) => then(s, resp, cx),
                    Err(e) => s.push_log(LogLevel::Error, format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fire-and-forget request; errors go to the journal.
    pub fn send(&mut self, req: Request, cx: &mut Context<Self>) {
        self.request(req, cx, |_, _, _| {});
    }

    fn on_msg(&mut self, msg: Msg, cx: &mut Context<Self>) {
        match msg {
            Msg::Connected => {
                self.connected = true;
                self.refresh_all(cx);
            }
            Msg::Disconnected => {
                self.connected = false;
            }
            Msg::Event(ev) => self.on_event(*ev, cx),
        }
        cx.notify();
    }

    fn refresh_all(&mut self, cx: &mut Context<Self>) {
        self.request(Request::Status, cx, |s, r, _| {
            if let Response::Status(st) = r {
                s.status = Some(st);
            }
        });
        self.refresh_accounts(cx);
        self.refresh_stats(cx);
        self.refresh_recent(cx);
        self.request(Request::GetSettings, cx, |s, r, cx| {
            if let Response::Settings(st) = r {
                s.set_settings(st, cx);
            }
        });
        if self.journal.is_empty() {
            self.request(Request::RecentRuns { limit: 8 }, cx, |s, r, _| {
                if let Response::Runs(runs) = r {
                    for run in runs.into_iter().rev() {
                        let Some(at) = run.finished_at else { continue };
                        let (level, text) = match &run.message {
                            Some(m) if run.errors > 0 => (LogLevel::Warn, m.clone()),
                            _ => (
                                LogLevel::Info,
                                format!(
                                    "Синхронизация завершена: новых постов {}, файлов {}, ошибок {}",
                                    run.new_posts, run.new_files, run.errors
                                ),
                            ),
                        };
                        s.journal.push_front(LogLine { at, level, text });
                    }
                }
            });
        }
    }

    pub fn refresh_accounts(&mut self, cx: &mut Context<Self>) {
        self.request(Request::Accounts, cx, |s, r, _| {
            if let Response::Accounts(a) = r {
                s.accounts = a;
            }
        });
    }

    pub fn refresh_stats(&mut self, cx: &mut Context<Self>) {
        self.request(Request::Stats, cx, |s, r, _| {
            if let Response::Stats(st) = r {
                s.stats = Some(st);
            }
        });
        self.request(Request::TopTags { kind: Some(TagKind::Character), limit: 8 }, cx, |s, r, _| {
            if let Response::Tags(t) = r {
                s.top_characters = t;
            }
        });
        self.request(Request::TopTags { kind: Some(TagKind::General), limit: 16 }, cx, |s, r, _| {
            if let Response::Tags(t) = r {
                s.top_tags = t;
            }
        });
    }

    fn refresh_recent(&mut self, cx: &mut Context<Self>) {
        self.request(Request::RecentMedia { limit: 8 }, cx, |s, r, _| {
            if let Response::Media(m) = r {
                s.recent = m;
            }
        });
    }

    /// Coalesces bursts of MediaSaved events into one Stats request per second.
    fn queue_stats_refresh(&mut self, cx: &mut Context<Self>) {
        if self.stats_refresh_queued {
            return;
        }
        self.stats_refresh_queued = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            let _ = this.update(cx, |s, cx| {
                s.stats_refresh_queued = false;
                s.refresh_stats(cx);
            });
        })
        .detach();
    }

    fn on_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        match ev {
            Event::Status(st) => self.status = Some(st),
            Event::MediaSaved(m) => {
                self.recent.insert(0, m);
                self.recent.truncate(8);
                self.queue_stats_refresh(cx);
            }
            Event::SyncFinished(_) => {
                self.lib.stale = true;
                self.refresh_stats(cx);
                self.refresh_recent(cx);
                self.refresh_accounts(cx);
            }
            Event::AccountsChanged => self.refresh_accounts(cx),
            Event::SettingsChanged => {
                // also sent when a re-sort finishes
                self.lib.stale = true;
                self.refresh_stats(cx);
                self.refresh_recent(cx);
                self.request(Request::GetSettings, cx, |s, r, cx| {
                    if let Response::Settings(st) = r {
                        s.set_settings(st, cx);
                    }
                });
            }
            Event::Log { level, message } => self.push_log(level, message),
        }
    }

    pub fn push_log(&mut self, level: LogLevel, text: String) {
        self.journal.push_front(LogLine { at: Utc::now(), level, text });
        self.journal.truncate(60);
    }

    fn set_settings(&mut self, st: Settings, cx: &mut Context<Self>) {
        let theme_changed = st.theme != self.settings.theme;
        self.settings = st;
        if theme_changed {
            let theme = self.settings.theme;
            // window-free path; appearance observer keeps System in sync afterwards
            cx.defer(move |cx| {
                if let Some(w) = cx.active_window() {
                    let _ = w.update(cx, |_, window, cx| apply_theme(theme, window, cx));
                }
            });
        }
        if let Some(page) = &self.settings_page {
            let st = self.settings.clone();
            page.update(cx, |p, cx| p.server_changed(st, cx));
        }
        let st = self.settings.clone();
        self.service_inputs.sync(&st, cx);
    }

    /// Saves settings to the daemon (which persists and broadcasts them).
    pub fn save_settings(&mut self, st: Settings, cx: &mut Context<Self>) {
        self.request(Request::SetSettings { settings: st }, cx, |s, r, _| {
            if let Response::Error { message } = r {
                s.push_log(LogLevel::Error, message);
            }
        });
    }

    pub fn set_theme(&mut self, theme: ThemeChoice, window: &mut Window, cx: &mut Context<Self>) {
        apply_theme(theme, window, cx);
        let mut st = self.settings.clone();
        st.theme = theme;
        self.settings.theme = theme;
        self.save_settings(st, cx);
    }

    pub fn account(&self, p: Platform) -> Option<&AccountStatus> {
        self.accounts.iter().find(|a| a.platform == p)
    }

    pub fn is_busy(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.phase != SyncPhase::Idle)
    }

    /// Click handler that runs `f` on this view.
    pub fn on(
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Handler {
        Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
            f(this, window, cx);
            cx.notify();
        }))
    }

    pub fn go(cx: &mut Context<Self>, page: Page) -> Handler {
        Self::on(cx, move |this, _, _| this.page = page)
    }

    pub fn open_storage(&self) {
        let root = self
            .stats
            .as_ref()
            .map(|s| s.storage_root.clone())
            .unwrap_or_else(|| self.settings.storage_root.to_string_lossy().into_owned());
        let _ = std::fs::create_dir_all(&root);
        let _ = open::that_detached(root);
    }

    // ---- sidebar ------------------------------------------------------------

    fn sidebar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = [
            (Page::Overview, IconName::LayoutDashboard, "Обзор"),
            (Page::Library, IconName::Search, "Библиотека"),
            (Page::Accounts, IconName::User, "Аккаунты"),
            (Page::Storage, IconName::HardDrive, "Хранилище"),
            (Page::Settings, IconName::Settings, "Настройки"),
        ];
        let current = match self.page {
            Page::Service(_) => Page::Accounts,
            other => other,
        };
        let (dot, title, note) = if !self.connected {
            (p.warn, "Подключение…".to_string(), "Запускаем фоновую службу".to_string())
        } else if self.is_busy() {
            (p.accent, "Идёт синхронизация".to_string(), "Работает в фоне".to_string())
        } else {
            let next = self
                .status
                .as_ref()
                .and_then(|s| s.next_sync)
                .map(|t| format!("Следующая синхронизация в {}", fmt::clock(t)))
                .unwrap_or_else(|| "Синхронизация вручную".into());
            (p.ok_dot, "Работает в фоне".to_string(), next)
        };
        div()
            .w(px(220.))
            .flex_none()
            .h_full()
            .bg(p.side)
            .border_r_1()
            .border_color(p.border)
            .px(px(12.))
            .py(px(18.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .pt(px(2.))
                    .pb(px(18.))
                    .child(
                        div()
                            .size(px(30.))
                            .rounded(px(8.))
                            .bg(rgb(0xD64045))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui::icon(IconName::Heart, 17., white())),
                    )
                    .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child("Likes Sync")),
            )
            .children(nav.into_iter().map(|(page, ic, label)| {
                let active = page == current;
                let fg = if active { p.text } else { p.muted };
                div()
                    .id(SharedString::from(format!("nav-{label}")))
                    .h(px(36.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .border_1()
                    .border_color(if active { p.border } else { transparent_black() })
                    .when(active, |d| d.bg(p.surf))
                    .cursor_pointer()
                    .hover(|s| s.text_color(p.text))
                    .child(ui::icon(ic, 18., fg))
                    .child(label)
                    .on_click(Self::go(cx, page))
            }))
            .child(div().flex_1())
            .child(
                ui::card(p)
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(div().size(px(8.)).rounded_full().bg(dot))
                            .child(title),
                    )
                    .child(div().text_size(px(12.)).text_color(p.muted).child(note)),
            )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.pending_link_login) {
            crate::pages::service::login_with_link(self, window, cx);
        }
        if self.shown_page != Some(self.page) {
            self.shown_page = Some(self.page);
            self.main_scroll.set_offset(point(px(0.), px(0.)));
        }
        let p = Self::palette(cx);
        let page: AnyElement = match self.page {
            Page::Overview => crate::pages::overview::render(self, &p, cx).into_any_element(),
            Page::Library => crate::pages::library::render(self, &p, window, cx).into_any_element(),
            Page::Accounts => crate::pages::accounts::render(self, &p, cx).into_any_element(),
            Page::Service(pl) => crate::pages::service::render(self, pl, &p, window, cx).into_any_element(),
            Page::Storage => crate::pages::storage::render(self, &p, cx).into_any_element(),
            Page::Settings => {
                let page = self.settings_page.get_or_insert_with(|| {
                    let st = self.settings.clone();
                    let shell = cx.entity().downgrade();
                    cx.new(|cx| crate::pages::settings::SettingsPage::new(st, shell, window, cx))
                });
                page.clone().into_any_element()
            }
        };
        div()
            .size_full()
            .flex()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(14.))
            .font_family("Segoe UI")
            .child(self.sidebar(&p, cx))
            .child(
                // the scrollbar is a sibling of the scrolled area, so it stays in place
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(div().id("main").size_full().overflow_y_scroll().track_scroll(&self.main_scroll).child(page))
                    .child(div().absolute().top_0().left_0().right_0().bottom_0().child(Scrollbar::vertical(&self.main_scroll))),
            )
    }
}

/// Switches the component theme and paints it with the mockup palette.
pub fn apply_theme(choice: ThemeChoice, window: &mut Window, cx: &mut App) {
    match choice {
        ThemeChoice::System => Theme::sync_system_appearance(Some(window), cx),
        ThemeChoice::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        ThemeChoice::Light => Theme::change(ThemeMode::Light, Some(window), cx),
    }
    Theme::update(cx, |t| {
        let p = Palette::for_dark(t.is_dark());
        t.font_family = "Segoe UI".into();
        // a visible scrollbar on long pages such as the library
        t.scrollbar_mode = gpui_kit::component::scroll::ScrollbarMode::Always;
        t.background = p.bg;
        t.foreground = p.text;
        t.border = p.border;
        t.input = p.border;
        t.muted_foreground = p.muted;
        t.primary = p.accent;
        t.primary_hover = p.accent;
        t.primary_foreground = p.on_accent;
        t.ring = p.accent;
        t.switch = p.switch_off;
        t.switch_thumb = p.on_accent;
        t.slider_bar = p.accent;
        t.slider_thumb = p.surf;
        t.popover = p.surf;
        t.popover_foreground = p.text;
        t.list_active = p.accent_soft;
        t.list_hover = p.seg;
        t.accent = p.seg;
        t.accent_foreground = p.text;
    });
    window.refresh();
}
