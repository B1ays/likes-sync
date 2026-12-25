//! The list of plugins, and the dialogs that install and remove them.

use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, FocusTrapElement as _, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::i18n::{self, Lang};
use likes_core::model::Platform;
use likes_core::protocol::{
    Package, PluginCheck, PluginInfo, PluginList, PluginState, Request, Response,
};
use likes_core::service::manifest::Described;
use likes_core::t;

use super::accounts::{dot_line, files_of};
use super::brand::{badge, badge_of};
use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Extra, Kind};

const GUIDE: &str = "https://github.com/B1ays/likes-sync/blob/master/docs/";

pub enum PluginDialog {
    /// The file is good: what it will be able to do.
    Install {
        package: Package,
        described: Box<Described>,
        /// The version and the hosts of the one it replaces.
        installed: Option<(String, Vec<String>)>,
    },
    /// The file is not a plugin that works; the reason is for its author.
    Bad {
        file: String,
        reason: String,
    },
    Remove(Box<PluginInfo>),
}

#[derive(Default)]
pub struct Plugins {
    pub list: PluginList,
    pub dialog: Option<PluginDialog>,
    /// The dialog's button was pressed: waiting for the answer.
    busy: bool,
    /// Why that did not work.
    error: Option<String>,
    /// A chosen file is being looked at.
    checking: bool,
    /// A switch just pressed, by the plugin's name, until the list comes.
    switching: Option<(String, bool)>,
}

impl Plugins {
    pub fn open(&mut self, dialog: PluginDialog) {
        self.dialog = Some(dialog);
        self.busy = false;
        self.error = None;
    }

    /// Closes the dialog, unless it waits for an answer.
    pub fn close(&mut self) {
        if !self.busy {
            self.dialog = None;
        }
    }

    /// The plugin of a service; also one that is off or does not work.
    pub fn of(&self, pl: Platform) -> Option<&PluginInfo> {
        self.list.plugins.iter().find(|p| p.id == Some(pl))
    }
}

impl Shell {
    /// The services change with the plugins: so do the forms, the settings and the counts.
    pub(crate) fn refresh_plugins(&mut self, cx: &mut Context<Self>) {
        self.request(Request::Plugins, cx, |s, r, cx| {
            let Response::Plugins(list) = r else { return };
            s.plugins.switching = None;
            if s.plugins.list == list {
                return;
            }
            list.apply();
            s.plugins.list = list;
            s.services_changed = true;
            s.lib.stale = true;
            s.refresh_accounts(cx);
            s.refresh_stats(cx);
            s.refresh_settings(cx);
        });
    }

    fn show_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.notify_copied(Err(message), "", cx);
    }
}

/// Lets the user pick a plugin's file and shows what is in it.
fn choose(s: &mut Shell, cx: &mut Context<Shell>) {
    if s.plugins.checking || s.plugins.busy {
        return;
    }
    let picked = s.backend.clone().pick_plugin(cx);
    cx.spawn(async move |this, cx| {
        let picked = picked.await;
        let _ = this.update(cx, |s, cx| match picked {
            Ok(None) => {}
            Ok(Some((file, bytes))) => check(s, file, Package(bytes), cx),
            Err(e) => s.show_error(e, cx),
        });
    })
    .detach();
}

fn check(s: &mut Shell, file: String, package: Package, cx: &mut Context<Shell>) {
    s.plugins.checking = true;
    s.plugins.close();
    cx.notify();
    s.try_request(Request::CheckPlugin { package: package.clone() }, cx, |s, r, cx| {
        s.plugins.checking = false;
        match r {
            Ok(Response::PluginCheck(PluginCheck::Good { described, installed })) => {
                s.plugins.open(PluginDialog::Install { package, described, installed })
            }
            Ok(Response::PluginCheck(PluginCheck::Bad(reason))) => {
                s.plugins.open(PluginDialog::Bad { file, reason })
            }
            Ok(_) => {}
            Err(e) => s.show_error(e, cx),
        }
    });
}

/// Sends what the dialog asks for; it closes when that is done.
fn finish(s: &mut Shell, request: Request, cx: &mut Context<Shell>) {
    if s.plugins.busy {
        return;
    }
    s.plugins.busy = true;
    s.plugins.error = None;
    s.try_request(request, cx, |s, r, _| {
        s.plugins.busy = false;
        match r {
            Ok(_) => s.plugins.dialog = None,
            Err(e) => s.plugins.error = Some(e),
        }
    });
}

fn switch(s: &mut Shell, name: String, enabled: bool, cx: &mut Context<Shell>) {
    s.plugins.switching = Some((name.clone(), enabled));
    s.try_request(Request::SetPluginEnabled { name, enabled }, cx, |s, r, cx| {
        if let Err(e) = r {
            s.plugins.switching = None;
            s.show_error(e, cx);
        }
    });
}

/// The button that asks for a plugin's file.
pub(super) fn choose_button(
    s: &Shell,
    id: &'static str,
    p: &Palette,
    kind: Kind,
    label: &'static str,
    cx: &mut Context<Shell>,
) -> Stateful<Div> {
    if s.plugins.checking {
        return ui::button_off(id, p, kind, t!(plugins.checking));
    }
    // the dialog has only words on its buttons
    let plus = (id == "plugin-install").then_some(IconName::Plus);
    ui::button(id, p, kind, plus, label, Shell::on(cx, |s, _, cx| choose(s, cx)))
}

fn guide() -> String {
    let file = if i18n::current() == Lang::Ru { "PLUGINS.ru.md" } else { "PLUGINS.md" };
    format!("{GUIDE}{file}")
}

pub fn render(s: &mut Shell, p: &Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let list = s.plugins.list.plugins.clone();
    let install = |cx: &mut Context<Shell>| {
        choose_button(s, "plugin-install", p, Kind::Primary, t!(plugins.install_from_file), cx)
    };
    let actions =
        if list.is_empty() || s.compact { vec![] } else { vec![install(cx).into_any_element()] };
    let content = if list.is_empty() {
        ui::card(p)
            .px(px(24.))
            .py(px(56.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .child(ui::extra_icon(Extra::Puzzle, 32., p.muted))
            .child(ui::h2(t!(plugins.none)).mt(px(6.)))
            .child(
                ui::sub(p, t!(plugins.none_note))
                    .max_w(px(440.))
                    .text_center()
                    .line_height(relative(1.5)),
            )
            .child(install(cx).mt(px(8.)))
            .child(
                ui::link(
                    "plugin-guide",
                    p,
                    t!(plugins.guide),
                    Shell::on(cx, |s, _, _| s.backend.open_url(&guide())),
                )
                .mt(px(4.)),
            )
    } else if s.compact {
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(install(cx).h(px(44.)).justify_center())
            .children(list.iter().map(|info| narrow_row(s, info, p, cx)))
    } else {
        ui::card(p).children(list.iter().enumerate().map(|(i, info)| {
            wide_row(s, info, p, cx).when(i > 0, |d| d.border_t_1().border_color(p.divider))
        }))
    };
    super::frame_for(s.compact, s.framed)
        .child(super::service::back(p, cx))
        .child(super::header(p, t!(plugins.title), t!(plugins.subtitle), actions).mt(px(-8.)))
        .child(content)
        .child(
            div()
                .max_w(px(700.))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(ui::extra_icon(Extra::Shield, 16., p.muted).flex_none().mt(px(1.)))
                .child(small(p, t!(plugins.safety)).flex_1().min_w_0()),
        )
}

fn small(p: &Palette, text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).line_height(px(18.)).text_color(p.muted).child(text.into())
}

fn plugin_badge(info: &PluginInfo, size: f32) -> Div {
    match (info.described.as_ref().and_then(|d| d.service().ok()), info.id) {
        (Some(service), _) => badge_of(&service.look, size),
        (None, Some(id)) => badge(id, size),
        (None, None) => badge_of(&likes_core::service::unknown().look, size),
    }
}

fn name_line(info: &PluginInfo, p: &Palette) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .gap(px(8.))
        .child(
            div()
                .min_w_0()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(info.title.clone()),
        )
        .child(div().text_size(px(12.)).text_color(p.muted).child(info.version.clone()))
}

/// `short`: without the reason, which stands elsewhere.
fn state_line(s: &Shell, info: &PluginInfo, short: bool, p: &Palette) -> Div {
    let files = fmt::files(info.id.map_or(0, |id| files_of(s, id)));
    match &info.state {
        PluginState::On => dot_line(p.ok_dot, p.ok, t!(plugins.works, files = files)),
        PluginState::Off => dot_line(p.switch_off, p.muted, t!(plugins.off, files = files)),
        _ if short => dot_line(p.warn, p.warn, t!(plugins.not_started).into()),
        PluginState::OtherVersion => dot_line(p.warn, p.warn, t!(plugins.other_version).into()),
        PluginState::Broken(e) => dot_line(p.warn, p.warn, t!(plugins.broken, reason = e)),
    }
}

fn controls(
    s: &Shell,
    info: &PluginInfo,
    p: &Palette,
    cx: &mut Context<Shell>,
) -> (Stateful<Div>, Option<Switch>) {
    let asked = info.clone();
    let remove = ui::button(
        SharedString::from(format!("plugin-remove-{}", info.name)),
        p,
        Kind::Danger,
        None,
        t!(plugins.remove),
        Shell::on(cx, move |s, _, _| s.plugins.open(PluginDialog::Remove(Box::new(asked.clone())))),
    );
    let works = matches!(info.state, PluginState::On | PluginState::Off);
    let toggle = works.then(|| {
        let pressed = s.plugins.switching.as_ref().filter(|(name, _)| *name == info.name);
        let on = pressed.map_or(info.state == PluginState::On, |(_, on)| *on);
        let (shell, name) = (cx.entity().downgrade(), info.name.clone());
        Switch::new(SharedString::from(format!("plugin-on-{}", info.name)))
            .checked(on)
            .disabled(pressed.is_some())
            .on_click(move |on, _, cx| {
                let (on, name) = (*on, name.clone());
                let _ = shell.update(cx, |s, cx| {
                    switch(s, name, on, cx);
                    cx.notify();
                });
            })
    });
    (remove, toggle)
}

fn wide_row(s: &Shell, info: &PluginInfo, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let mut hosts = String::new();
    if !info.hosts.is_empty() {
        hosts = t!(plugins.hosts, hosts = info.hosts.join(", "));
    }
    if info.described.is_none() {
        let dot = if hosts.is_empty() { "" } else { ". " };
        hosts = format!("{hosts}{dot}{}", t!(plugins.install_newer));
    }
    let (remove, toggle) = controls(s, info, p, cx);
    div()
        .px(px(18.))
        .py(px(16.))
        .flex()
        .items_start()
        .gap(px(14.))
        .child(plugin_badge(info, 44.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(name_line(info, p))
                .child(state_line(s, info, false, p))
                .child(small(p, hosts).mt(px(2.))),
        )
        .child(
            div()
                .flex_none()
                .mt(px(5.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(remove)
                .children(toggle),
        )
}

fn narrow_row(s: &Shell, info: &PluginInfo, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let note = match &info.state {
        PluginState::On | PluginState::Off => info.hosts.join(", "),
        PluginState::OtherVersion => t!(plugins.other_version_short).into(),
        PluginState::Broken(reason) => reason.clone(),
    };
    let (remove, toggle) = controls(s, info, p, cx);
    ui::card(p)
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(plugin_badge(info, 40.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(name_line(info, p))
                        .child(state_line(s, info, true, p)),
                )
                .children(toggle),
        )
        .child(
            ui::row_divider(p)
                .pt(px(10.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(small(p, note).flex_1().min_w_0())
                .child(remove),
        )
}

// ---- dialogs ---------------------------------------------------------------

fn heading(badge: Div, title: String, note: String, p: &Palette) -> Div {
    div().flex_none().flex().items_center().gap(px(14.)).child(badge).child(
        div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .child(ui::sub(p, note)),
    )
}

/// An icon with a title and what follows under it.
fn point_about(icon: impl IntoElement, title: impl Into<SharedString>) -> (Div, Div) {
    let body = div()
        .flex_1()
        .min_w_0()
        .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(title.into()));
    (div().flex().items_start().gap(px(12.)).child(div().flex_none().mt(px(2.)).child(icon)), body)
}

/// What signing in looks like from here.
fn sign_in_note(s: &Shell, d: &Described) -> &'static str {
    let ways = &d.manifest.sign_in;
    if ways.site.is_some() {
        if s.caps.local { t!(plugins.login_window) } else { t!(plugins.login_cookies) }
    } else if ways.oauth.is_some() {
        t!(plugins.login_api)
    } else {
        t!(plugins.login_password)
    }
}

fn about(s: &Shell, d: &Described, installed: Option<&(String, Vec<String>)>, p: &Palette) -> Div {
    let m = &d.manifest;
    let is_new = |h: &String| installed.is_some_and(|(_, old)| !old.contains(h));
    let new = m.hosts.iter().filter(|h| is_new(h)).count();
    let title: String = match new {
        0 => t!(plugins.only_hosts).into(),
        1 => t!(plugins.one_more_host).into(),
        n => t!(plugins.more_hosts, n = n as u64),
    };
    let (row, body) = point_about(ui::icon(IconName::Globe, 18., p.muted), title);
    let hosts = row.child(body.children(m.hosts.iter().map(|h| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .line_height(px(24.))
            .child(div().min_w_0().child(h.clone()))
            .when(is_new(h), |d| {
                d.child(ui::tag(t!(plugins.new_host), p.warn, p.warn_bg).line_height(px(16.)))
            })
    })));
    let block = div().flex().flex_col().gap(px(16.)).child(hosts);
    let warning = div()
        .rounded(px(8.))
        .bg(p.warn_bg)
        .text_color(p.warn)
        .px(px(12.))
        .py(px(10.))
        .text_size(px(12.))
        .line_height(px(18.))
        .child(t!(plugins.warning));
    if installed.is_some() {
        return block
            .child(ui::sub(p, t!(plugins.update_keeps)))
            .when(new > 0, |d| d.child(warning));
    }
    let key = ui::extra_icon(Extra::Key, 18., p.muted);
    let (row, body) = point_about(key, t!(plugins.sees_login, title = m.title));
    let login = row.child(body.child(small(p, sign_in_note(s, d))));
    let picture = ui::extra_icon(Extra::Picture, 18., p.muted);
    let (row, body) = point_about(picture, t!(plugins.adds_feeds));
    let feeds = d.service().map(|s| s.feeds).unwrap_or_default();
    let feeds = feeds.iter().map(|f| f.title.get()).collect::<Vec<_>>().join(", ");
    block.child(login).child(row.child(body.child(small(p, feeds)))).child(warning)
}

pub fn dialog(
    s: &mut Shell,
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    let open = s.plugins.dialog.as_ref()?;
    let busy = s.plugins.busy;
    let close = |id: &'static str, label: SharedString, cx: &mut Context<Shell>| {
        if busy {
            ui::button_off(id, p, Kind::Normal, label)
        } else {
            ui::button(id, p, Kind::Normal, None, label, Shell::on(cx, |s, _, _| s.plugins.close()))
        }
    };
    let (head, body, buttons): (Div, Div, Vec<Stateful<Div>>) = match open {
        PluginDialog::Install { package, described, installed } => {
            let m = &described.manifest;
            let service = described.service().ok()?;
            let (title, note) = match installed {
                Some((old, _)) => (
                    t!(plugins.update_title, title = m.title),
                    t!(plugins.version_change, old = old, new = m.version),
                ),
                None => (
                    t!(plugins.install_title, title = m.title),
                    t!(plugins.version_site, version = m.version, site = m.site),
                ),
            };
            let (keep, go, going) = match installed {
                Some((old, _)) => {
                    (t!(plugins.keep, version = old), t!(plugins.update), t!(plugins.updating))
                }
                None => {
                    (t!(plugins.cancel).to_string(), t!(plugins.install), t!(plugins.installing))
                }
            };
            let package = package.clone();
            let install = if busy {
                ui::button_off("plugin-go", p, Kind::Primary, going)
            } else {
                ui::button(
                    "plugin-go",
                    p,
                    Kind::Primary,
                    None,
                    go,
                    Shell::on(cx, move |s, _, cx| {
                        finish(s, Request::InstallPlugin { package: package.clone() }, cx)
                    }),
                )
            };
            (
                heading(badge_of(&service.look, 44.), title, note, p),
                about(s, described, installed.as_ref(), p),
                vec![close("plugin-close", keep.into(), cx), install],
            )
        }
        PluginDialog::Bad { file, reason } => {
            let sign = div().child(ui::icon(IconName::TriangleAlert, 20., p.danger));
            let head =
                heading(sign, t!(plugins.bad_title).into(), t!(plugins.bad_note, file = file), p)
                    .items_start();
            let text = reason.clone();
            let body = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(p.border)
                        .bg(p.read_only)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .child(reason.clone()),
                )
                .child(ui::button(
                    "plugin-copy",
                    p,
                    Kind::Normal,
                    None,
                    t!(plugins.copy),
                    Shell::on(cx, move |s, _, cx| s.copy_text(&text, t!(plugins.copied), cx)),
                ));
            let another =
                choose_button(s, "plugin-another", p, Kind::Primary, t!(plugins.another), cx);
            (head, body, vec![close("plugin-close", t!(plugins.close).into(), cx), another])
        }
        PluginDialog::Remove(info) => {
            let files = info.id.map_or(0, |id| files_of(s, id));
            let line = |text: String| div().text_size(px(14.)).line_height(px(20.)).child(text);
            let name = info.name.clone();
            let body = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .when(files > 0, |d| d.child(line(t!(plugins.files_stay, n = files))))
                .child(line(t!(plugins.login_goes).into()))
                .when(info.state == PluginState::On && !busy, |d| {
                    let words = |text: &'static str| {
                        text.split(' ').map(|w| ui::sub(p, w.to_string())).collect::<Vec<_>>()
                    };
                    let (before, after) =
                        t!(plugins.or_switch_off).split_once('@').unwrap_or_default();
                    // the mark after the link stands next to it
                    let (mark, after) = after.trim().split_once(' ').unwrap_or_default();
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_x(px(4.))
                            .line_height(px(20.))
                            .children(words(before.trim()))
                            .child(
                                div()
                                    .flex()
                                    .child(ui::link(
                                        "plugin-off",
                                        p,
                                        t!(plugins.switch_off),
                                        Shell::on(cx, move |s, _, cx| {
                                            s.plugins.close();
                                            switch(s, name.clone(), false, cx);
                                        }),
                                    ))
                                    .child(ui::sub(p, mark)),
                            )
                            .children(words(after)),
                    )
                });
            let name = info.name.clone();
            let remove = if busy {
                ui::button_off("plugin-go", p, Kind::Delete, t!(plugins.removing))
            } else {
                ui::button(
                    "plugin-go",
                    p,
                    Kind::Delete,
                    None,
                    t!(plugins.remove_plugin),
                    Shell::on(cx, move |s, _, cx| {
                        finish(s, Request::RemovePlugin { name: name.clone() }, cx)
                    }),
                )
            };
            (
                heading(
                    plugin_badge(info, 44.),
                    t!(plugins.remove_title, title = info.title),
                    t!(plugins.version, version = info.version),
                    p,
                ),
                body,
                vec![close("plugin-close", t!(plugins.cancel).into(), cx), remove],
            )
        }
    };
    let error = s.plugins.error.clone();
    let focus = s.plugin_focus.clone();
    if !focus.contains_focused(window, cx) {
        focus.focus(window, cx);
    }
    let card = ui::card(p)
        .w_full()
        .max_w(px(520.))
        .max_h_full()
        .p(px(24.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .shadow_lg()
        .child(head)
        .child(div().id("plugin-details").min_h_0().overflow_y_scroll().child(body))
        .when_some(error, |d, e| d.child(ui::sub(p, e).flex_none().text_color(p.danger)))
        .child(div().flex_none().flex().flex_wrap().justify_end().gap(px(8.)).children(buttons));
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .bg(hsla(0., 0., 0., 0.55))
            .p(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    s.plugins.close();
                    cx.notify();
                }
            }))
            .child(card)
            .focus_trap("plugin-dialog", &focus)
            .into_any_element(),
    )
}

// ---- a service left without its plugin -------------------------------------

/// Its page: what has become of it, and its files.
pub fn removed(s: &mut Shell, pl: Platform, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let card = |title: &'static str, text: &'static str| {
        ui::card(p)
            .px(px(18.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(ui::h2(title))
            .child(ui::sub(p, text).line_height(relative(1.6)))
    };
    let files = files_of(s, pl) > 0;
    let what = card(t!(plugins.stopped_title), t!(plugins.stopped_note)).child(
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .when(files, |d| {
                d.child(ui::button(
                    "removed-files",
                    p,
                    Kind::Primary,
                    None,
                    t!(plugins.show_files),
                    Shell::on(cx, move |s, _, cx| {
                        crate::library::show_service(s, pl, cx);
                        s.page = Page::Library;
                    }),
                ))
            })
            .child(choose_button(s, "removed-return", p, Kind::Normal, t!(plugins.bring_back), cx)),
    );
    let hide =
        card(t!(plugins.hide_title), t!(plugins.hide_note)).child(div().flex().child(ui::button(
            "removed-hide",
            p,
            Kind::Normal,
            None,
            t!(plugins.hide),
            Shell::on(cx, move |s, _, cx| {
                s.try_request(Request::HideRemovedPlugin { platform: pl }, cx, |s, r, cx| match r {
                    Ok(_) => s.page = Page::Accounts,
                    Err(e) => s.show_error(e, cx),
                })
            }),
        )));
    let head = div().flex().items_center().gap(px(16.)).mt(px(-8.)).child(badge(pl, 52.)).child(
        div().flex_1().min_w_0().child(ui::h1(pl.title().to_string())).child(dot_line(
            p.switch_off,
            p.muted,
            t!(plugins.is_removed).into(),
        )),
    );
    let column = || div().flex_1().min_w_0().flex().flex_col().gap(px(16.));
    super::frame_for(s.compact, s.framed).child(super::service::back(p, cx)).child(head).child(
        super::columns(s.compact)
            .gap(px(16.))
            .child(column().child(what).child(hide))
            .child(column().child(super::service::statistics(s, pl, p))),
    )
}

#[cfg(test)]
#[path = "plugins_tests.rs"]
mod tests;
