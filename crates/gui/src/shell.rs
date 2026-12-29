//! Root view: sidebar, page routing, daemon data and actions.

use crate::ui::TabStop as _;
use likes_core::config::LanguageChoice;
use likes_core::i18n;
use likes_core::{msg, t};
use std::collections::VecDeque;
use std::rc::Rc;

use chrono::{DateTime, Utc};
use futures::StreamExt;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis};
use gpui_kit::component::{ActiveTheme, IconName, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::{Settings, ThemeChoice};
use likes_core::model::{
    AccountStatus, DaemonStatus, MediaRecord, Platform, StorageStats, SyncPhase, TagCount, TagKind,
};
use likes_core::protocol::{Event, LogLevel, Request, Response};

use crate::backend::{Backend, Caps, Msg};
use crate::frame;
use crate::pages::plugins::Plugins;
use crate::pages::settings::SettingsPage;
use crate::palette::Palette;
use crate::ui::{self, Handler};

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Overview,
    Library,
    Accounts,
    Service(Platform),
    Plugins,
    Storage,
    Settings,
}

pub struct LogLine {
    pub at: DateTime<Utc>,
    pub level: LogLevel,
    pub text: String,
}

struct Notice {
    /// Tells messages apart: each fades in and leaves on its own time.
    id: u64,
    text: SharedString,
    error: bool,
}

/// Publishes the page, layer and scroll position to the browser's history.
#[cfg(target_family = "wasm")]
pub type BrowserFrame = Rc<dyn Fn(&Shell, f32, f32, &Window, &App)>;

pub struct Shell {
    pub page: Page,
    pub connected: bool,
    pub status: Option<DaemonStatus>,
    /// How fast the work on the overview's main bar goes.
    pub(crate) eta: crate::eta::Eta,
    pub component_dialog: bool,
    pub plugins: Plugins,
    /// A dialog about a plugin holds the focus while it is open.
    pub(crate) plugin_focus: FocusHandle,
    /// There are other services now: render, which has the window, makes their forms.
    pub(crate) services_changed: bool,
    pub(crate) folders: crate::pages::folders::Folders,
    pub accounts: Vec<AccountStatus>,
    pub stats: Option<StorageStats>,
    pub recent: Vec<MediaRecord>,
    pub journal: VecDeque<LogLine>,
    pub settings: Settings,
    stats_refresh_queued: bool,
    pub(crate) settings_page: Option<Entity<SettingsPage>>,
    pub(crate) service_inputs: crate::pages::service::ServiceInputs,
    pub(crate) browser_menu: crate::pages::service::BrowserMenu,
    /// Enter pressed in the sign-in link field; handled in render, which has the window.
    pub(crate) pending_link_login: Option<Platform>,
    pub lib: crate::pages::library::Library,
    /// A tag picked in the library search field; added in render, which has the window.
    pub top_characters: Vec<TagCount>,
    pub top_tags: Vec<TagCount>,
    /// Talks to the daemon: IPC in the window, HTTP in the browser.
    pub backend: Rc<dyn Backend>,
    pub caps: Caps,
    pub(crate) onboarding: crate::pages::onboarding::Onboarding,
    /// The settings came from the daemon, not from the file the window read by itself.
    settings_loaded: bool,
    /// Phone layout this frame (browser only).
    pub compact: bool,
    /// The window draws its own frame this frame; never in a browser.
    pub(crate) framed: bool,
    /// The navigation shows only icons; remembered by this window or browser.
    pub(crate) sidebar_collapsed: bool,
    pub(crate) sidebar_hover: Option<crate::sidebar::Spot>,
    /// A short message over the page.
    notice: Option<Notice>,
    notices: u64,
    pub(crate) main_scroll: ScrollHandle,
    #[cfg(target_family = "wasm")]
    pub browser_frame: Option<BrowserFrame>,
    /// Decoded pictures, with a size limit.
    pub(crate) images: Entity<crate::images::Images>,
    /// Page shown in the last frame: a new page starts at the top.
    shown_page: Option<Page>,
    /// The language has changed: render, which has the window, renews the texts kept in widgets.
    relabel: bool,
    _subs: Vec<Subscription>,
}

impl Shell {
    pub fn new(
        backend: Rc<dyn Backend>,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let caps = backend.caps();
        let sidebar_collapsed = backend.sidebar_collapsed();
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
        // Tab cannot go on from something no longer drawn, such as the page just left;
        // the library takes the keys back itself
        let lost = cx.on_focus_lost(window, |s: &mut Self, window, cx| {
            if s.page == Page::Library && s.lib.viewer.is_none() && s.lib.sheet.is_none() {
                s.lib.focus.clone().focus(window, cx);
            } else {
                window.blur(cx);
            }
        });
        let subs = subs.into_iter().chain([lost]).collect();
        apply_language(settings.language);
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
            eta: Default::default(),
            component_dialog: false,
            plugins: Default::default(),
            plugin_focus: cx.focus_handle(),
            services_changed: false,
            folders: Default::default(),
            accounts: Vec::new(),
            stats: None,
            recent: Vec::new(),
            journal: VecDeque::new(),
            settings,
            stats_refresh_queued: false,
            settings_page: None,
            service_inputs,
            browser_menu: Default::default(),
            pending_link_login: None,
            lib,
            top_characters: Vec::new(),
            top_tags: Vec::new(),
            backend,
            caps,
            onboarding: Default::default(),
            settings_loaded: false,
            compact: false,
            framed: false,
            sidebar_collapsed,
            sidebar_hover: None,
            notice: None,
            notices: 0,
            main_scroll: ScrollHandle::new(),
            #[cfg(target_family = "wasm")]
            browser_frame: None,
            images: crate::images::Images::new(cx),
            shown_page: None,
            relabel: false,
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
        self.refresh_plugins(cx);
        self.refresh_settings(cx);
        if self.journal.is_empty() {
            self.request(Request::RecentRuns { limit: 8 }, cx, |s, r, _| {
                if let Response::Runs(runs) = r {
                    for run in runs.into_iter().rev() {
                        let Some(at) = run.finished_at else { continue };
                        let (level, text) = match &run.message {
                            Some(m) if m == likes_core::model::SyncRun::CANCELLED => (
                                LogLevel::Info,
                                t!(
                                    log.sync_cancelled,
                                    posts = run.new_posts,
                                    files = run.new_files
                                ),
                            ),
                            Some(m) if run.errors > 0 => (LogLevel::Warn, m.clone()),
                            _ => (
                                LogLevel::Info,
                                t!(
                                    log.sync_done,
                                    posts = run.new_posts,
                                    files = run.new_files,
                                    errors = run.errors
                                ),
                            ),
                        };
                        s.journal.push_front(LogLine { at, level, text });
                    }
                }
            });
        }
    }

    pub(crate) fn refresh_settings(&mut self, cx: &mut Context<Self>) {
        self.request(Request::GetSettings, cx, |s, r, cx| {
            if let Response::Settings(st) = r {
                s.set_settings(st, cx);
            }
        });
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
        self.request(
            Request::TopTags { kind: Some(TagKind::Character), limit: 8 },
            cx,
            |s, r, _| {
                if let Response::Tags(t) = r {
                    s.top_characters = t;
                }
            },
        );
        self.request(
            Request::TopTags { kind: Some(TagKind::General), limit: 16 },
            cx,
            |s, r, _| {
                if let Response::Tags(t) = r {
                    s.top_tags = t;
                }
            },
        );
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
            Event::PluginsChanged => self.refresh_plugins(cx),
            Event::SettingsChanged => {
                // also sent when a re-sort finishes
                self.lib.stale = true;
                self.refresh_stats(cx);
                self.refresh_recent(cx);
                self.refresh_settings(cx);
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

    /// Copies text and shows `done`, or why it did not work.
    pub fn copy_text(&mut self, text: &str, done: &'static str, cx: &mut Context<Self>) {
        let r = self.backend.clone().copy_text(text, cx);
        self.notify_copied(r, done, cx);
    }

    pub(crate) fn notify_copied(
        &mut self,
        r: Result<(), String>,
        done: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.notices += 1;
        let id = self.notices;
        let error = r.is_err();
        self.notice = Some(Notice { id, text: r.err().map_or(done.into(), Into::into), error });
        cx.spawn(async move |this, cx| {
            let ms = if error { 6000 } else { 2200 };
            cx.background_executor().timer(std::time::Duration::from_millis(ms)).await;
            let _ = this.update(cx, |s, cx| {
                if s.notice.as_ref().is_some_and(|n| n.id == id) {
                    s.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn notice(&self, p: &Palette, window: &Window) -> Option<impl IntoElement + use<>> {
        let n = self.notice.as_ref()?;
        let covered = covered_bottom(window);
        let (icon, color) =
            if n.error { (IconName::TriangleAlert, p.danger) } else { (IconName::Check, p.ok) };
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                // above the phone's tab bar and the viewer's buttons
                .bottom(px(84.) + covered)
                .px(px(16.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .max_w(px(460.))
                        .px(px(14.))
                        .py(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.border)
                        .bg(p.surf)
                        .shadow_md()
                        .text_size(px(13.))
                        .child(ui::icon(icon, 16., color))
                        .child(div().min_w_0().child(n.text.clone())),
                )
                .with_animation(
                    ElementId::NamedInteger("notice".into(), n.id),
                    Animation::new(std::time::Duration::from_millis(140)),
                    |d, t| d.opacity(t),
                ),
        )
    }

    fn set_settings(&mut self, st: Settings, cx: &mut Context<Self>) {
        let theme_changed = st.theme != self.settings.theme;
        self.settings_loaded = true;
        self.settings = st;
        self.relabel |= apply_language(self.settings.language);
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

    /// The texts change with the next frame.
    pub fn set_language(&mut self, language: LanguageChoice, cx: &mut Context<Self>) {
        self.settings.language = language;
        self.relabel |= apply_language(language);
        self.save_settings(self.settings.clone(), cx);
        cx.notify();
    }

    fn new_settings_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SettingsPage> {
        let (st, shell, backend) =
            (self.settings.clone(), cx.entity().downgrade(), self.backend.clone());
        cx.new(|cx| SettingsPage::new(st, shell, backend, window, cx))
    }

    /// Fields and lists keep the texts they were made with: makes them again. What is
    /// typed on the settings page stays.
    fn renew_texts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.service_inputs = crate::pages::service::ServiceInputs::new(&self.settings, window, cx);
        self.lib.relabel(window, cx);
        if let Some(old) = self.settings_page.take() {
            let page = self.new_settings_page(window, cx);
            page.update(cx, |new, cx| old.update(cx, |old, _| new.take_over(old)));
            self.settings_page = Some(page);
        }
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

    /// The first-run steps are shown instead of the pages.
    pub fn first_run(&self) -> bool {
        self.settings.onboarding
    }

    /// The section highlighted in the navigation.
    pub fn nav_page(&self) -> Page {
        match self.page {
            Page::Service(_) | Page::Plugins => Page::Accounts,
            other => other,
        }
    }

    /// Phone layout: the page title on top (with sign-out in the browser).
    fn top_bar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let title = NAV.iter().find(|n| n.0 == self.nav_page()).map_or("Likes Sync", |n| n.2.get());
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
            .child(ui::app_logo(30.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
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
                        .tab_to(p, p.bg)
                        .cursor_pointer()
                        .child(ui::icon(IconName::ArrowLeft, 15., p.text))
                        .child(t!(common.sign_out))
                        .on_click(Self::on(cx, |s, _, cx| s.backend.clone().sign_out(cx))),
                )
            })
    }

    /// Phone layout: the sections as tabs at the bottom. A browser shows its own copy
    /// of these tabs over them (see TabBar), except under a dialog or the viewer.
    fn tab_bar(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.nav_page();
        let TabBar { height, horizontal, label_size } = TabBar::new(window);
        div()
            .h(px(height))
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
                    .tab_to(p, p.surf)
                    .cursor_pointer()
                    .text_size(px(label_size))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(ui::icon(ic, 20., fg))
                    .child(label.get())
                    .on_click(Self::go(cx, page))
            }))
    }
}

/// Height at the bottom of the page under a phone's address bar or keyboard.
fn covered_bottom(window: &Window) -> Pixels {
    (window.viewport_size().height - window.visual_viewport_bounds().bottom()).max(px(0.))
}

/// How the phone's tabs are laid out. The browser client draws the same tabs as a
/// page element, which a phone moves together with its address bar.
#[derive(Clone, Copy, PartialEq)]
pub struct TabBar {
    pub height: f32,
    pub horizontal: bool,
    pub label_size: f32,
}

impl TabBar {
    pub fn new(window: &Window) -> Self {
        let width = f32::from(window.viewport_size().width);
        let horizontal = crate::library::phone_landscape(window) && width >= 520.;
        Self {
            height: if horizontal { 44. } else { 60. },
            horizontal,
            label_size: (width / 33.).clamp(9., 11.),
        }
    }
}

pub const NAV: [(Page, IconName, i18n::Msg); 5] = [
    (Page::Overview, IconName::LayoutDashboard, msg!(nav.overview)),
    (Page::Library, IconName::Search, msg!(nav.library)),
    (Page::Accounts, IconName::User, msg!(nav.accounts)),
    (Page::Storage, IconName::HardDrive, msg!(nav.storage)),
    (Page::Settings, IconName::Settings, msg!(nav.settings)),
];

/// Icons the browser should fetch before they are needed: it does not redraw
/// an icon that arrives after the frame that first asked for it.
pub const PRELOAD_ICONS: [IconName; 30] = [
    IconName::LayoutDashboard,
    IconName::Search,
    IconName::User,
    IconName::HardDrive,
    IconName::Settings,
    IconName::ArrowLeft,
    IconName::ArrowDown,
    IconName::ChevronRight,
    IconName::ChevronLeft,
    IconName::ChevronDown,
    IconName::ChevronUp,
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
    IconName::PanelLeftClose,
    IconName::PanelLeftOpen,
    IconName::Globe,
];

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(pl) = self.pending_link_login.take() {
            crate::pages::service::login_with_link(self, pl, window, cx);
        }
        if std::mem::take(&mut self.relabel) {
            self.renew_texts(window, cx);
        }
        if std::mem::take(&mut self.services_changed) {
            self.service_inputs =
                crate::pages::service::ServiceInputs::new(&self.settings, window, cx);
        }
        crate::pages::folders::prepare(self, window, cx);
        // the service of this page may have come or gone with its plugin
        if let Page::Service(pl) = self.page
            && !pl.is_known()
            && self.plugins.of(pl).is_some()
        {
            self.page = Page::Plugins;
        }
        if self.shown_page != Some(self.page) {
            if self.page == Page::Settings {
                self.refresh_components(cx);
            }
            self.shown_page = Some(self.page);
            self.browser_menu = Default::default();
            self.main_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.compact = crate::library::is_compact(self, window);
        self.framed = frame::shown(window);
        let p = Self::palette(cx);
        let first_run = self.first_run();
        let page: AnyElement = match self.page {
            // a window without saved settings: the daemon knows whether the program is new
            _ if first_run && self.caps.local && !self.settings_loaded => div()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.muted)
                .child(t!(overview.connecting))
                .into_any_element(),
            _ if first_run => crate::pages::onboarding::render(self, &p, cx).into_any_element(),
            Page::Overview => crate::pages::overview::render(self, &p, cx).into_any_element(),
            Page::Library => crate::pages::library::render(self, &p, window, cx).into_any_element(),
            Page::Accounts => crate::pages::accounts::render(self, &p, cx).into_any_element(),
            Page::Service(pl) if !pl.is_known() => {
                crate::pages::plugins::removed(self, pl, &p, cx).into_any_element()
            }
            Page::Plugins => crate::pages::plugins::render(self, &p, cx).into_any_element(),
            Page::Service(pl) => {
                crate::pages::service::render(self, pl, &p, window, cx).into_any_element()
            }
            Page::Storage => crate::pages::storage::render(self, &p, cx).into_any_element(),
            Page::Settings => {
                let page = match &self.settings_page {
                    Some(page) => page.clone(),
                    None => self.new_settings_page(window, cx),
                };
                self.settings_page = Some(page.clone());
                page.into_any_element()
            }
        };
        crate::pages::library::preload_viewer(self, window, cx);
        let overlay = if self.page == Page::Library && !first_run {
            crate::library::overlay(self, &p, window, cx)
        } else {
            None
        };
        // the scrollbar is a sibling of the scrolled area, so it stays in place
        let main = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(Scrollbar::bind_scroll_parent(
                div()
                    .id("main")
                    .size_full()
                    .when(cfg!(target_family = "wasm"), |d| d.overflow_hidden())
                    .when(!cfg!(target_family = "wasm"), |d| d.overflow_y_scroll())
                    .track_scroll(&self.main_scroll)
                    // The end of the page can be scrolled out from under the address bar.
                    // As padding it also shortens the least height of a page: one that
                    // fits above the bar does not scroll.
                    .when(self.compact, |d| d.pb(covered_bottom(window)))
                    .child(page),
                // Tab brings what it stops on into view
                std::rc::Rc::new(self.main_scroll.clone()),
                ScrollbarAxis::Vertical,
            ))
            .when(!cfg!(target_family = "wasm"), |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .child(Scrollbar::vertical(&self.main_scroll)),
                )
            });
        #[cfg(target_family = "wasm")]
        let main = {
            let shell = cx.entity().downgrade();
            // Read the final scroll range after layout, including asynchronous images.
            main.child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, cx| {
                        if let Some(entity) = shell.upgrade() {
                            let s = entity.read(cx);
                            if let Some(frame) = &s.browser_frame {
                                frame(
                                    s,
                                    -f32::from(s.main_scroll.offset().y),
                                    f32::from(s.main_scroll.max_offset().y),
                                    window,
                                    cx,
                                );
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
        };
        // the window's buttons keep their strip while the page scrolls under it
        let main = if self.framed {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .pt(px(frame::BAR))
                .flex()
                .flex_col()
                .child(main)
                .into_any_element()
        } else {
            main.into_any_element()
        };
        let corners = frame::radii(window, cx);
        let dialog = match crate::components::dialog(self, &p, cx) {
            Some(d) => Some(d.into_any_element()),
            None => crate::pages::plugins::dialog(self, &p, window, cx),
        };
        let root = div()
            .image_cache(self.images.clone())
            .size_full()
            .relative()
            .flex()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(14.))
            .font_family(self.caps.font)
            .rounded_tl(corners.top_left)
            .rounded_tr(corners.top_right)
            .rounded_bl(corners.bottom_left)
            .rounded_br(corners.bottom_right)
            .when(self.framed, |d| d.child(frame::strip()));
        let root = if first_run {
            root.children(
                (self.settings_loaded || !self.caps.local)
                    .then(|| crate::pages::onboarding::side(self, &p, window, cx))
                    .flatten(),
            )
            .child(main)
        } else if self.compact {
            // on its side a phone keeps the canvas at the old height while the address bar
            // slides away: tabs drawn here would show next to the browser's own
            let bar = TabBar::new(window);
            let tabs = if cfg!(target_family = "wasm")
                && bar.horizontal
                && overlay.is_none()
                && dialog.is_none()
            {
                div().h(px(bar.height)).flex_none().into_any_element()
            } else {
                self.tab_bar(&p, window, cx).into_any_element()
            };
            root.flex_col().child(self.top_bar(&p, cx)).child(main).child(tabs)
        } else {
            root.child(self.sidebar(&p, corners, cx)).child(main).children(self.sidebar_tip(&p))
        };
        root.children(overlay)
            // the window still moves and closes while a dialog is open
            .children(dialog.map(|d| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(d)
                    .when(self.framed, |d| d.child(frame::strip()))
            }))
            .children(self.notice(&p, window))
            .when(self.framed, |d| d.child(frame::buttons(&p, window, cx)))
            .when(!self.caps.local, |d| {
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

/// Switches the texts of the program and of the components; true when they changed.
pub fn apply_language(choice: LanguageChoice) -> bool {
    let before = i18n::current();
    i18n::apply(choice);
    let now = i18n::current();
    gpui_kit::component::set_locale(now.code());
    now != before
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
