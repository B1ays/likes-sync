//! Root view: sidebar, page routing, daemon data and actions.

use std::collections::VecDeque;
use std::rc::Rc;

use chrono::{DateTime, Utc};
use futures::StreamExt;
use gpui_kit::component::{ActiveTheme, IconName, Theme, ThemeMode};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use likes_core::config::{Settings, ThemeChoice};
use likes_core::model::{AccountStatus, DaemonStatus, MediaRecord, Platform, StorageStats, SyncPhase, TagCount, TagKind};
use likes_core::protocol::{Event, LogLevel, Request, Response};

use crate::backend::{Backend, Caps, Msg};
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

/// Publishes the page, layer and scroll position to the browser's history.
#[cfg(target_family = "wasm")]
pub type BrowserFrame = Rc<dyn Fn(&Shell, f32, f32)>;

pub struct Shell {
    pub page: Page,
    pub connected: bool,
    pub status: Option<DaemonStatus>,
    pub component_dialog: bool,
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
    pub top_characters: Vec<TagCount>,
    pub top_tags: Vec<TagCount>,
    /// Talks to the daemon: IPC in the window, HTTP in the browser.
    pub backend: Rc<dyn Backend>,
    pub caps: Caps,
    /// Phone layout this frame (browser only).
    pub compact: bool,
    pub(crate) main_scroll: ScrollHandle,
    #[cfg(target_family = "wasm")]
    pub browser_frame: Option<BrowserFrame>,
    /// Decoded pictures, with a size limit.
    pub(crate) images: Entity<crate::images::Images>,
    /// Page shown in the last frame: a new page starts at the top.
    shown_page: Option<Page>,
    _subs: Vec<Subscription>,
}

impl Shell {
    pub fn new(backend: Rc<dyn Backend>, settings: Settings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let caps = backend.caps();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Msg>();
        backend.listen(tx, cx);
        cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.next().await {
                if this.update(cx, |s, cx| s.on_msg(msg, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let font = caps.font;
        let subs = vec![cx.observe_window_appearance(window, move |this, window, cx| {
            if this.settings.theme == ThemeChoice::System {
                apply_theme(ThemeChoice::System, font, window, cx);
            }
        })];
        apply_theme(settings.theme, font, window, cx);
        let service_inputs = crate::pages::service::ServiceInputs::new(&settings, window, cx);
        let lib = crate::pages::library::Library::new(window, cx);
        if !caps.local {
            // the browser fetches icons on first use and does not redraw when they arrive
            cx.spawn(async move |this, cx| {
                for ms in [700, 1500, 3000, 6000] {
                    cx.background_executor().timer(std::time::Duration::from_millis(ms)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }

        Self {
            page: Page::Overview,
            connected: false,
            status: None,
            component_dialog: false,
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
            top_characters: Vec::new(),
            top_tags: Vec::new(),
            backend,
            caps,
            compact: false,
            main_scroll: ScrollHandle::new(),
            #[cfg(target_family = "wasm")]
            browser_frame: None,
            images: crate::images::Images::new(cx),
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
        self.try_request(req, cx, move |s, r, cx| match r {
            Ok(resp) => then(s, resp, cx),
            Err(e) => s.push_log(LogLevel::Error, e),
        });
    }

    /// Like `request`, but the caller gets the daemon's error message too.
    pub fn try_request(
        &mut self,
        req: Request,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<Response, String>, &mut Context<Self>) + 'static,
    ) {
        let task = self.backend.call(req, cx);
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |s, cx| {
                let r = match r {
                    Ok(Response::Error { message }) => Err(message),
                    r => r,
                };
                then(s, r, cx);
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
        self.refresh_components(cx);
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
            Event::Status(st) => self.set_status(st, cx),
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
            // the program was quit from the tray: the window on this computer closes too;
            // a browser stays on the page and shows the service as stopped
            Event::Quitting => {
                if self.caps.local {
                    cx.quit();
                }
            }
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
            let font = self.caps.font;
            // window-free path; appearance observer keeps System in sync afterwards
            cx.defer(move |cx| {
                if let Some(w) = cx.active_window() {
                    let _ = w.update(cx, |_, window, cx| apply_theme(theme, font, window, cx));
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
        apply_theme(theme, self.caps.font, window, cx);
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

    #[cfg(target_family = "wasm")]
    pub fn browser_scroll(&mut self, y: f32) {
        // A history traversal already supplied the new page's initial offset.
        self.shown_page = Some(self.page);
        self.main_scroll.set_offset(point(px(0.), px(-y)));
    }

    pub fn open_storage(&self) {
        let root = self
            .stats
            .as_ref()
            .map(|s| s.storage_root.clone())
            .unwrap_or_else(|| self.settings.storage_root.to_string_lossy().into_owned());
        self.backend.open_folder(&root);
    }

    // ---- sidebar ------------------------------------------------------------

    fn sidebar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = NAV;
        let current = self.nav_page();
        let (dot, title, note) = if !self.connected {
            let note = if self.caps.local { "Запускаем фоновую службу" } else { "Ждём ответа программы" };
            (p.warn, "Подключение…".to_string(), note.to_string())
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
            .when(!self.caps.local, |d| {
                d.child(
                    div()
                        .id("sign-out")
                        .h(px(34.))
                        .px(px(10.))
                        .mt(px(4.))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(13.))
                        .text_color(p.muted)
                        .cursor_pointer()
                        .hover(|s| s.text_color(p.text))
                        .child(ui::icon(IconName::ArrowLeft, 16., p.muted))
                        .child("Выйти")
                        .on_click(Self::on(cx, |s, _, cx| s.backend.clone().sign_out(cx))),
                )
            })
    }

    /// The section highlighted in the navigation.
    fn nav_page(&self) -> Page {
        match self.page {
            Page::Service(_) => Page::Accounts,
            other => other,
        }
    }

    /// Phone layout: the page title on top (with sign-out in the browser).
    fn top_bar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let title = NAV.iter().find(|n| n.0 == self.nav_page()).map(|n| n.2).unwrap_or("Likes Sync");
        div()
            .h(px(52.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(16.))
            .bg(p.side)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .size(px(28.))
                    .rounded(px(8.))
                    .bg(rgb(0xD64045))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui::icon(IconName::Heart, 16., white())),
            )
            .child(div().flex_1().min_w_0().text_size(px(16.)).font_weight(FontWeight::BOLD).child(title))
            .when(!self.caps.local, |d| {
                d.child(
                    div()
                        .id("sign-out-c")
                        .h(px(36.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.border)
                        .bg(p.surf)
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(13.))
                        .cursor_pointer()
                        .child(ui::icon(IconName::ArrowLeft, 15., p.text))
                        .child("Выйти")
                        .on_click(Self::on(cx, |s, _, cx| s.backend.clone().sign_out(cx))),
                )
            })
    }

    /// Phone layout: the sections as tabs at the bottom.
    fn tab_bar(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.nav_page();
        let label_size = (f32::from(window.viewport_size().width) / 33.).clamp(9., 11.);
        let horizontal = crate::library::phone_landscape(window) && f32::from(window.viewport_size().width) >= 520.;
        div()
            .h(px(if horizontal { 44. } else { 60. }))
            .flex_none()
            .flex()
            .bg(p.side)
            .border_t_1()
            .border_color(p.border)
            .children(NAV.into_iter().map(|(page, ic, label)| {
                let fg = if page == current { p.accent_text } else { p.muted };
                div()
                    .id(SharedString::from(format!("tab-{label}")))
                    .flex_grow(1.)
                    .flex()
                    .when(!horizontal, |d| d.flex_col())
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .cursor_pointer()
                    .text_size(px(label_size))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(ui::icon(ic, 20., fg))
                    .child(label)
                    .on_click(Self::go(cx, page))
            }))
    }
}

const NAV: [(Page, IconName, &str); 5] = [
    (Page::Overview, IconName::LayoutDashboard, "Обзор"),
    (Page::Library, IconName::Search, "Библиотека"),
    (Page::Accounts, IconName::User, "Аккаунты"),
    (Page::Storage, IconName::HardDrive, "Хранилище"),
    (Page::Settings, IconName::Settings, "Настройки"),
];

/// Icons the browser should fetch before they are needed: it does not redraw
/// an icon that arrives after the frame that first asked for it.
pub const PRELOAD_ICONS: [IconName; 26] = [
    IconName::LayoutDashboard,
    IconName::Search,
    IconName::User,
    IconName::HardDrive,
    IconName::Settings,
    IconName::Heart,
    IconName::ArrowLeft,
    IconName::ChevronRight,
    IconName::ChevronLeft,
    IconName::ChevronDown,
    IconName::RefreshCw,
    IconName::TriangleAlert,
    IconName::Copy,
    IconName::Plus,
    IconName::Close,
    IconName::Check,
    IconName::File,
    IconName::Folder,
    IconName::FolderOpen,
    IconName::ExternalLink,
    IconName::Settings2,
    IconName::Eye,
    IconName::EyeOff,
    IconName::Minus,
    IconName::Maximize,
    IconName::Info,
];

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.pending_link_login) {
            crate::pages::service::login_with_link(self, window, cx);
        }
        if self.shown_page != Some(self.page) {
            if self.page == Page::Settings {
                self.refresh_components(cx);
            }
            self.shown_page = Some(self.page);
            self.main_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.compact = crate::library::is_compact(self, window);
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
                    let backend = self.backend.clone();
                    cx.new(|cx| crate::pages::settings::SettingsPage::new(st, shell, backend, window, cx))
                });
                page.clone().into_any_element()
            }
        };
        crate::pages::library::preload_viewer(self, window, cx);
        let overlay = if self.page == Page::Library { crate::library::overlay(self, &p, window, cx) } else { None };
        // the scrollbar is a sibling of the scrolled area, so it stays in place
        let main = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(div().id("main").size_full()
                .when(cfg!(target_family = "wasm"), |d| d.overflow_hidden())
                .when(!cfg!(target_family = "wasm"), |d| d.overflow_y_scroll())
                .track_scroll(&self.main_scroll).child(page))
            .when(!cfg!(target_family = "wasm"), |d| {
                d.child(div().absolute().top_0().left_0().right_0().bottom_0().child(Scrollbar::vertical(&self.main_scroll)))
            });
        #[cfg(target_family = "wasm")]
        let main = {
            let shell = cx.entity().downgrade();
            // Read the final scroll range after layout, including asynchronous images.
            main.child(canvas(|_, _, _| (), move |_, _, _, cx| {
                if let Some(entity) = shell.upgrade() {
                    let s = entity.read(cx);
                    if let Some(frame) = &s.browser_frame {
                        frame(s, -f32::from(s.main_scroll.offset().y), f32::from(s.main_scroll.max_offset().y));
                    }
                }
            }).absolute().size_full())
        };
        let root = div()
            .image_cache(self.images.clone())
            .size_full()
            .relative()
            .flex()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(14.))
            .font_family(self.caps.font);
        let root = if self.compact {
            root.flex_col().child(self.top_bar(&p, cx)).child(main).child(self.tab_bar(&p, window, cx))
        } else {
            root.child(self.sidebar(&p, cx)).child(main)
        };
        root.children(overlay).children(crate::components::dialog(self, &p, cx)).when(!self.caps.local, |d| {
            d.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(px(1.))
                    .overflow_hidden()
                    .opacity(0.01)
                    .children(PRELOAD_ICONS.into_iter().map(|i| ui::icon(i, 1., p.text))),
            )
        })
    }
}

/// Switches the component theme and paints it with the mockup palette.
pub fn apply_theme(choice: ThemeChoice, font: &str, window: &mut Window, cx: &mut App) {
    match choice {
        ThemeChoice::System => Theme::sync_system_appearance(Some(window), cx),
        ThemeChoice::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        ThemeChoice::Light => Theme::change(ThemeMode::Light, Some(window), cx),
    }
    Theme::update(cx, |t| crate::palette::paint_theme(t, font));
    window.refresh();
}
