//! New versions of the program: the message on the overview, the line in the sidebar,
//! the card in the settings and the dialog with what is new.

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::IconName;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{
    NewRelease, ReleaseNotes, UpdateStatus, UpdateStep, UpdateTrouble, UpdateWay,
};
use likes_core::protocol::{Request, Response};
use likes_core::t;
use likes_core::updates::PAGE;

use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Handler, Kind};

/// The dialog about what is new, while it is open.
pub struct News {
    /// None until the answer arrives; empty when nothing is known.
    notes: Option<Vec<ReleaseNotes>>,
    pub(crate) focus: FocusHandle,
    scroll: ScrollHandle,
}

/// Runs `f` on the shell, from any view.
fn on(shell: &WeakEntity<Shell>, f: fn(&mut Shell, &mut Context<Shell>)) -> Handler {
    let shell = shell.clone();
    Box::new(move |_, _, cx| {
        let _ = shell.update(cx, |s, cx| {
            f(s, cx);
            cx.notify();
        });
    })
}

pub fn open(s: &mut Shell, cx: &mut Context<Shell>) {
    s.news = Some(News { notes: None, focus: cx.focus_handle(), scroll: ScrollHandle::new() });
    s.try_request(Request::ReleaseNotes, cx, |s, r, _| {
        if let Some(news) = &mut s.news {
            news.notes = Some(match r {
                Ok(Response::ReleaseNotes(notes)) => notes,
                _ => Vec::new(),
            });
        }
    });
}

fn updates(s: &Shell) -> Option<&UpdateStatus> {
    s.status.as_ref().map(|st| &st.updates)
}

fn open_page(s: &mut Shell, _: &mut Context<Shell>) {
    let release = updates(s).and_then(|u| u.release.as_ref());
    s.backend.open_url(release.map_or(PAGE, |r| r.url.as_str()));
}

/// "От 15 января · 37 МБ", or how this copy of the program is updated.
fn about(r: &NewRelease, way: UpdateWay) -> String {
    match way {
        UpdateWay::Package => t!(updates.package_note).into(),
        UpdateWay::Image => t!(updates.image_note).into(),
        UpdateWay::Download | UpdateWay::Install => {
            let date = r.published.map(|at| t!(updates.published, date = fmt::day(at)));
            date.into_iter().chain(r.size.map(fmt::bytes)).collect::<Vec<_>>().join(" · ")
        }
    }
}

/// The main button about the new version. None in a container, and while the update is
/// past stopping.
fn main_button(
    id: &'static str,
    p: &Palette,
    u: &UpdateStatus,
    shell: &WeakEntity<Shell>,
) -> Option<Stateful<Div>> {
    let send = |r: fn() -> Request| {
        let shell = shell.clone();
        Box::new(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = shell.update(cx, |s, cx| s.send(r(), cx));
        }) as Handler
    };
    let primary = |label, act| Some(ui::button(id, p, Kind::Primary, None, label, act));
    match (&u.step, u.way) {
        (Some(UpdateStep::Preparing | UpdateStep::Restarting), _) => None,
        (Some(_), _) => {
            let cancel = send(|| Request::CancelUpdate);
            Some(ui::button(id, p, Kind::Normal, None, t!(updates.cancel), cancel))
        }
        (None, UpdateWay::Image) => None,
        (None, UpdateWay::Install) => {
            let label = match u.failure {
                Some(_) => t!(common.retry),
                None => t!(updates.install),
            };
            primary(label, send(|| Request::InstallUpdate))
        }
        (None, _) => primary(t!(updates.open_page), on(shell, open_page)),
    }
}

/// What is said about a version that is out: the title, a line under it, how much of it is
/// downloaded.
fn news(r: &NewRelease, u: &UpdateStatus, this: &str) -> (String, String, Option<f32>) {
    let version = &r.version;
    if let Some(step) = &u.step {
        return match step {
            UpdateStep::Downloading { done, total } => (
                t!(updates.downloading, version = version),
                t!(updates.progress, done = fmt::bytes(*done), total = fmt::bytes(*total)),
                Some(*done as f32 / (*total).max(1) as f32),
            ),
            UpdateStep::Preparing => {
                (t!(updates.preparing, version = version), String::new(), None)
            }
            UpdateStep::Waiting => {
                (t!(updates.ready, version = version), t!(updates.waiting).into(), None)
            }
            UpdateStep::Restarting => {
                (t!(updates.installing, version = version), t!(updates.restarting).into(), None)
            }
        };
    }
    if let Some(f) = &u.failure {
        let why = match f.why {
            UpdateTrouble::Download => t!(updates.why_download).to_string(),
            UpdateTrouble::Signature => t!(updates.why_signature).to_string(),
            UpdateTrouble::Files => t!(updates.why_files, version = this),
            UpdateTrouble::Start => t!(updates.why_start, version = this),
        };
        return (t!(updates.not_updated, version = f.version), why, None);
    }
    (t!(updates.available, version = version), about(r, u.way), None)
}

/// The message on the overview: about a new version, or that the program was updated.
pub fn banner(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Option<Div> {
    let u = updates(s)?;
    let shell = cx.entity().downgrade();
    let this = s.status.as_ref().map_or("", |st| st.version.as_str());
    let failed = u.step.is_none() && u.failure.is_some();
    let (icon, (title, note, done), button) = match &u.release {
        Some(r) if !u.hidden || u.step.is_some() || failed => (
            if failed { IconName::TriangleAlert } else { IconName::ArrowDown },
            news(r, u, this),
            main_button("update-main", p, u, &shell),
        ),
        _ if u.updated => {
            let title = t!(updates.installed, version = this);
            (IconName::Check, (title, String::new(), None), None)
        }
        _ => return None,
    };
    let text = div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .when(!note.is_empty(), |d| d.child(ui::sub(p, note).text_size(px(12.))))
        .children(done.map(|part| ui::progress(p, part).mt(px(6.))));
    let news = ui::link("update-news", p, t!(updates.whats_new), on(&shell, open))
        .flex_none()
        .px(px(6.))
        .font_weight(FontWeight::MEDIUM);
    // an update that is going on is stopped by its own button
    let hide = u.step.is_none().then(|| {
        close_button("update-hide", p, on(&shell, |s, cx| s.send(Request::HideUpdate, cx)))
    });
    let row = || div().flex().items_center().gap(px(12.));
    let first = row()
        .child(ui::icon(icon, 18., if failed { p.danger } else { p.accent_text }).flex_none())
        .child(text);
    let block = div()
        .flex_none()
        .px(px(16.))
        .py(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(p.accent.opacity(0.35))
        .bg(p.accent_soft);
    Some(if s.compact {
        block
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(first.children(hide))
            .child(row().gap(px(8.)).children(button).child(news))
    } else {
        block.child(first.child(news).children(button).children(hide))
    })
}

fn close_button(id: &'static str, p: &Palette, on_click: Handler) -> Stateful<Div> {
    use crate::ui::TabStop as _;
    div()
        .id(id)
        .flex_none()
        .size(px(28.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .tab_to(p, p.surf)
        .cursor_pointer()
        .hover(|d| d.opacity(0.7))
        .child(ui::icon(IconName::Close, 16., p.muted))
        .on_click(on_click)
}

/// The new version for the line in the sidebar. The overview has its own message.
pub(crate) fn in_sidebar(s: &Shell) -> Option<String> {
    let u = updates(s)?;
    let release = u.release.as_ref().filter(|_| s.page != Page::Overview || u.hidden)?;
    Some(t!(updates.short, version = release.version))
}

/// The upper part of the card in the settings. `this`: the version that runs; `checks`: they are on in the settings.
pub(crate) fn state(
    p: &Palette,
    u: &UpdateStatus,
    this: &str,
    checks: bool,
    shell: &WeakEntity<Shell>,
) -> Div {
    let line = |title: String, note: String, color: Hsla| {
        div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color)
                    .child(title),
            )
            .when(!note.is_empty(), |d| d.child(ui::sub(p, note).text_size(px(12.))))
    };
    if let Some(r) = &u.release {
        let failed = u.step.is_none() && u.failure.is_some();
        let color = if failed { p.danger } else { p.accent_text };
        let (title, note, done) = news(r, u, this);
        return div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(line(title, note, color))
            .children(done.map(|part| ui::progress(p, part)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .children(main_button("settings-update", p, u, shell))
                    .child(
                        ui::link("settings-news", p, t!(updates.whats_new), on(shell, open))
                            .px(px(6.))
                            .font_weight(FontWeight::MEDIUM),
                    ),
            );
    }
    let (title, note, color, label) = if u.failed {
        (t!(updates.check_failed), t!(updates.no_answer), p.danger, t!(common.retry))
    } else if !checks {
        (t!(updates.checks_off), "", p.text, t!(updates.check))
    } else if u.checked_at.is_some() {
        (t!(updates.latest), "", p.text, t!(updates.check))
    } else {
        (t!(updates.never_checked), "", p.text, t!(updates.check))
    };
    let button = if u.checking {
        ui::button_off("check-updates", p, Kind::Normal, t!(updates.checking))
    } else {
        let check = on(shell, |s, cx| s.send(Request::CheckUpdates, cx));
        ui::button("check-updates", p, Kind::Normal, None, label, check)
    };
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(line(title.into(), note.into(), color))
        .child(button.flex_none())
}

fn close(s: &mut Shell) {
    s.news = None;
}

fn version_block(
    i: usize,
    n: &ReleaseNotes,
    p: &Palette,
    shell: &WeakEntity<Shell>,
) -> impl IntoElement + use<> {
    let shell = shell.clone();
    let text = TextView::markdown(("release-notes", i), n.text.clone())
        .style(TextViewStyle::default().heading_font_size(|_, _| px(14.)))
        .selectable(true)
        .on_link_click(move |url, _, _, cx| {
            // a description is written by people: nothing but a page may open
            if url.starts_with("https://") {
                let _ = shell.update(cx, |s, _| s.backend.open_url(url));
            }
        });
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .when(i > 0, |d| d.pt(px(16.)).border_t_1().border_color(p.divider))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(10.))
                .child(
                    div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(n.version.clone()),
                )
                .children(n.published.map(|at| ui::sub(p, fmt::day(at)).text_size(px(12.)))),
        )
        .child(text)
}

pub fn dialog(
    s: &Shell,
    p: &Palette,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    let news = s.news.as_ref()?;
    let shell = cx.entity().downgrade();
    if !news.focus.contains_focused(window, cx) {
        news.focus.focus(window, cx);
    }
    let body = match &news.notes {
        None => div().child(ui::sub(p, t!(updates.loading))),
        Some(notes) if notes.is_empty() => div().child(ui::sub(p, t!(updates.no_notes))),
        Some(notes) => div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(notes.iter().enumerate().map(|(i, n)| version_block(i, n, p, &shell))),
    };
    let u = updates(s);
    let button =
        u.filter(|u| u.release.is_some()).and_then(|u| main_button("news-main", p, u, &shell));
    let shut = || on(&shell, |s, _| close(s));
    let card = ui::card(p)
        .w_full()
        .max_w(px(560.))
        .max_h(px(640.).min(window.viewport_size().height - px(24.)))
        .p(px(18.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .shadow_lg()
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .child(ui::h2(t!(updates.whats_new)))
                .child(close_button("news-x", p, shut())),
        )
        .child(
            div()
                .relative()
                .flex()
                .min_h_0()
                .child(
                    div()
                        .id("news")
                        .flex_1()
                        .min_w_0()
                        .pr(px(14.))
                        .overflow_y_scroll()
                        .track_scroll(&news.scroll)
                        .child(body),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .child(gpui_kit::component::scroll::Scrollbar::vertical(&news.scroll)),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().child(div().flex().child(ui::link(
                    "news-github",
                    p,
                    t!(updates.on_github),
                    on(&shell, open_page),
                ))))
                .child(ui::button("news-close", p, Kind::Normal, None, t!(updates.close), shut()))
                .children(button),
        );
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .bg(hsla(0., 0., 0., 0.55))
            .p(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    close(s);
                    cx.notify();
                }
            }))
            .child(card)
            .focus_trap("news-dialog", &news.focus)
            .into_any_element(),
    )
}

#[cfg(test)]
#[path = "updates_tests.rs"]
mod tests;
