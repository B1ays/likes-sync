//! The folder a service keeps its files in, and moving the files there.

use gpui_kit::component::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{FolderPlan, Misplaced, Platform};
use likes_core::protocol::{Request, Response};
use likes_core::t;

use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Handler, Kind};

/// Whose folder: a service's, or the one of all.
type Whose = Option<Platform>;

#[derive(Default)]
pub struct Homes {
    /// A folder that is chosen but not confirmed: `None` in it is the one of all services.
    chosen: Option<Chosen>,
    /// An answer is awaited.
    busy: bool,
    /// Why a folder did not do.
    error: Option<(Whose, String)>,
    /// In a browser the path is typed: the field on the page of this service.
    field: Option<(Platform, Entity<InputState>, Subscription)>,
}

struct Chosen {
    whose: Whose,
    path: Option<String>,
    plan: FolderPlan,
}

/// Makes the field the page needs; only render has the window for that.
pub(crate) fn prepare(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let Page::Service(pl) = s.page.of_service() else {
        // a question that was not answered is not asked again later
        if s.homes.chosen.as_ref().is_some_and(|c| c.whose.is_some()) {
            s.homes.chosen = None;
        }
        s.homes.field = None;
        return;
    };
    if s.homes.chosen.as_ref().is_some_and(|c| c.whose != Some(pl)) {
        s.homes.chosen = None;
    }
    if s.caps.local || s.homes.field.as_ref().is_some_and(|(of, ..)| *of == pl) {
        return;
    }
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!(home.path_example)));
    let sub = cx.subscribe(&input, move |s: &mut Shell, _, ev: &InputEvent, cx| {
        if matches!(ev, InputEvent::PressEnter { .. }) {
            typed(s, pl, cx);
        }
    });
    s.homes.field = Some((pl, input, sub));
}

fn typed(s: &mut Shell, pl: Platform, cx: &mut Context<Shell>) {
    let Some((_, input, _)) = &s.homes.field else { return };
    let path = input.read(cx).value().trim().to_string();
    if !path.is_empty() {
        ask(s, Some(pl), Some(path), cx);
    }
}

fn pick(s: &mut Shell, pl: Platform, cx: &mut Context<Shell>) {
    let chosen = s.backend.clone().pick_folder(cx);
    cx.spawn(async move |this, cx| {
        if let Some(path) = chosen.await {
            let _ = this.update(cx, |s, cx| ask(s, Some(pl), Some(path), cx));
        }
    })
    .detach();
}

/// Asks what the folder would move, and the user whether to go on.
fn ask(s: &mut Shell, whose: Whose, path: Option<String>, cx: &mut Context<Shell>) {
    if s.homes.busy {
        return;
    }
    s.homes.busy = true;
    s.homes.error = None;
    cx.notify();
    s.try_request(
        Request::PlanFolder { platform: whose, path: path.clone() },
        cx,
        move |s, r, cx| {
            s.homes.busy = false;
            match r {
                Ok(Response::FolderPlan(plan)) => {
                    // the folder of all services is saved with the other settings
                    let nothing = plan.files == 0;
                    if !(whose.is_none() && nothing) {
                        s.homes.chosen = Some(Chosen { whose, path, plan });
                    }
                    if whose.is_some() && nothing {
                        confirm(s, cx);
                    }
                }
                Ok(_) => {}
                Err(e) => s.homes.error = Some((whose, e)),
            }
        },
    );
}

/// The folder of all services was saved: offers to move the files there.
pub(crate) fn offer_common(s: &mut Shell, cx: &mut Context<Shell>) {
    ask(s, None, None, cx);
}

/// The settings with another folder of all services were not accepted.
pub(crate) fn refused(s: &mut Shell, why: String) {
    s.homes.error = Some((None, why));
}

fn confirm(s: &mut Shell, cx: &mut Context<Shell>) {
    let Some(Chosen { whose, path, .. }) = s.homes.chosen.take() else { return };
    let request = match whose {
        None => Request::MoveFiles { platform: None },
        Some(_) => Request::SetFolder { platform: whose, path, move_files: true },
    };
    s.homes.busy = true;
    s.try_request(request, cx, move |s, r, cx| {
        s.homes.busy = false;
        match r {
            Ok(_) => {
                s.homes.field = None; // an empty one is made for the next path
                s.refresh_settings(cx);
                s.refresh_stats(cx);
            }
            Err(e) => s.homes.error = Some((whose, e)),
        }
    });
}

fn forget(s: &mut Shell) {
    s.homes.chosen = None;
    s.homes.error = None;
}

fn move_rest(s: &mut Shell, whose: Whose, cx: &mut Context<Shell>) {
    s.homes.error = None;
    s.try_request(Request::MoveFiles { platform: whose }, cx, move |s, r, _| {
        if let Err(e) = r {
            s.homes.error = Some((whose, e));
        }
    });
}

/// Files of a service that are not in its folder; with `None`, all such files.
fn rest(s: &Shell, whose: Whose) -> Option<&Misplaced> {
    s.stats.as_ref()?.misplaced.iter().find(|m| m.platform == whose)
}

fn title(text: String) -> Div {
    div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(text)
}

fn row() -> Div {
    div().flex().flex_wrap().gap(px(8.))
}

/// A folder's path with a note under it.
pub(crate) fn place(p: &Palette, path: String, note: impl IntoElement, color: Hsla) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(ui::icon(IconName::Folder, 16., color).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(path))
                .child(div().text_size(px(12.)).text_color(p.muted).child(note)),
        )
}

fn question(p: &Palette, plan: &FolderPlan, common: bool, buttons: [Handler; 2]) -> Div {
    let [yes, no] = buttons;
    let mut notes = Vec::new();
    if plan.copies > 0 {
        notes.push(t!(home.copies, n = plan.copies));
    }
    if let Some(free) = plan.free.filter(|_| common) {
        notes.push(t!(home.free, size = fmt::bytes(free)));
    }
    if !common {
        notes.push(t!(home.new_files).to_string());
    }
    let (files, size) = (fmt::files(plan.files), fmt::bytes(plan.bytes));
    let text = if common {
        t!(home.earlier_files, files = files, size = size)
    } else {
        t!(home.move_question, files = files, size = size)
    };
    let label = if common { t!(home.leave) } else { t!(common.cancel) };
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div().flex().flex_col().gap(px(4.)).child(title(text)).when(!notes.is_empty(), |d| {
                d.child(ui::sub(p, notes.join(" ")).text_size(px(12.)))
            }),
        )
        .child(
            row()
                .child(ui::button("home-yes", p, Kind::Primary, None, t!(home.move_files), yes))
                .child(ui::button("home-no", p, Kind::Normal, None, label, no)),
        )
}

/// The files on their way, if they are moved for this folder.
fn progress(s: &Shell, p: &Palette, whose: Whose, stop: Handler) -> Option<Div> {
    let m = s.status.as_ref()?.moving.as_ref()?;
    if whose.is_some() && m.platform.is_some() && m.platform != whose {
        return None;
    }
    let part = if m.total == 0 { 0. } else { m.done as f32 / m.total as f32 };
    let count = t!(home.progress, done = fmt::num(m.done), total = fmt::num(m.total));
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap(px(8.))
                    .child(title(t!(home.moving).into()))
                    .when(m.total > 0, |d| d.child(ui::sub(p, count))),
            )
            .child(ui::progress(p, part).h(px(6.)))
            .child(row().child(if m.cancelling {
                ui::button_off("home-stop", p, Kind::Normal, t!(common.stopping))
            } else {
                ui::button("home-stop", p, Kind::Normal, None, t!(home.stop), stop)
            })),
    )
}

fn failed(s: &Shell, p: &Palette, whose: Whose) -> Option<Div> {
    let (_, message) = s.homes.error.as_ref().filter(|(of, _)| *of == whose)?;
    Some(ui::sub(p, message.clone()).text_color(p.danger))
}

/// Under the field with the folder of all services in the settings.
pub(crate) fn common(shell: &WeakEntity<Shell>, p: &Palette, cx: &App) -> Vec<Div> {
    let Some(entity) = shell.upgrade() else { return Vec::new() };
    let s = entity.read(cx);
    let on = |f: fn(&mut Shell, &mut Context<Shell>)| -> Handler {
        let shell = shell.clone();
        Box::new(move |_, _, cx| {
            let _ = shell.update(cx, |s, cx| {
                f(s, cx);
                cx.notify();
            });
        })
    };
    let moving = progress(s, p, None, on(|s, cx| s.send(Request::CancelMoving, cx)));
    let chosen = s.homes.chosen.as_ref().filter(|c| c.whose.is_none() && moving.is_none());
    let asked = chosen.map(|c| question(p, &c.plan, true, [on(confirm), on(|s, _| forget(s))]));
    moving.into_iter().chain(asked).chain(failed(s, p, None)).collect()
}

/// The card on the page of a service.
pub(crate) fn card(s: &Shell, pl: Platform, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let own = s.settings.platform(pl).folder.as_ref().map(|f| f.to_string_lossy().into_owned());
    let whose = Some(pl);
    let lost = own.as_ref().is_some_and(|own| {
        let folders = s.stats.iter().flat_map(|st| &st.folders);
        folders.into_iter().any(|f| same(&f.path, own) && !f.present)
    });
    let chosen = s.homes.chosen.as_ref().filter(|c| c.whose == whose);
    let common = s.settings.storage_root.to_string_lossy().into_owned();
    let place = match (chosen, &own) {
        (Some(c), _) => {
            let free = c.plan.free.map(|free| t!(home.free_inside, size = fmt::bytes(free)));
            let which = if c.path.is_some() { t!(home.new) } else { t!(home.common) };
            let note = [Some(which.to_string()), free].into_iter().flatten();
            place(p, c.plan.path.clone(), note.collect::<Vec<_>>().join(" · "), p.muted)
        }
        (None, Some(own)) if lost => {
            let note = div().text_color(p.warn).child(t!(home.not_there));
            place(p, own.clone(), note, p.warn)
        }
        (None, Some(own)) => {
            place(p, own.clone(), t!(home.only_for, service = pl.title()), p.muted)
        }
        (None, None) => place(p, common, t!(home.common), p.muted),
    };
    let card = ui::card(p)
        .px(px(18.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(ui::h2(t!(home.title)))
        .child(place);
    let line = |d: Div| ui::row_divider(p).pt(px(12.)).child(d);
    let error = failed(s, p, whose);
    if let Some(c) = chosen {
        let yes = Shell::on(cx, |s, _, cx| confirm(s, cx));
        let no = Shell::on(cx, |s, _, _| forget(s));
        return card.child(line(question(p, &c.plan, false, [yes, no]))).children(error);
    }
    let stop = Shell::on(cx, |s, _, cx| s.send(Request::CancelMoving, cx));
    if let Some(moving) = progress(s, p, whose, stop) {
        return card.child(line(moving)).children(error);
    }
    // one that is lost is pointed at its new place, not chosen anew
    if let Some(own) = own.as_ref().filter(|_| lost) {
        let note = t!(home.not_there_note, service = pl.title());
        return card
            .child(ui::sub(p, note).text_size(px(12.)))
            .children(super::folders::point_at(s, p, own, cx));
    }
    let rest = rest(s, whose).filter(|_| own.is_some());
    let card = card.when_some(rest, |d, m| {
        d.child(line(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(title(t!(home.rest, n = m.files)).text_color(p.warn))
                .child(ui::sub(p, t!(home.rest_note)).text_size(px(12.))),
        ))
    });
    let choose = |label: &'static str, cx: &mut Context<Shell>| {
        if s.homes.busy {
            return ui::button_off("home-choose", p, Kind::Normal, label);
        }
        let on = Shell::on(
            cx,
            move |s, _, cx| {
                if s.caps.local { pick(s, pl, cx) } else { typed(s, pl, cx) }
            },
        );
        ui::button("home-choose", p, Kind::Normal, None, label, on)
    };
    let field = s.homes.field.as_ref().filter(|(of, ..)| *of == pl).map(|(_, input, _)| {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(ui::lbl(p, t!(home.path_label).to_string()))
            .child(Input::new(input).disabled(s.homes.busy))
            .when(s.caps.server, |d| d.child(ui::sub(p, t!(home.docker)).text_size(px(12.))))
    });
    let open = own.clone().filter(|_| s.caps.local);
    let buttons = row()
        .when(rest.is_some(), |d| {
            let on = Shell::on(cx, move |s, _, cx| move_rest(s, whose, cx));
            d.child(ui::button("home-rest", p, Kind::Primary, None, t!(home.go_on), on))
        })
        .when_some(open, |d, path| {
            let on = Shell::on(cx, move |s, _, _| s.backend.open_folder(&path));
            d.child(ui::button("home-open", p, Kind::Normal, None, t!(common.open), on))
        })
        .child(match (s.caps.local, own.is_some()) {
            (true, false) => choose(t!(home.choose), cx),
            (true, true) => choose(t!(home.change), cx),
            (false, _) => choose(t!(storage.folder_set), cx),
        })
        .when(own.is_some() && !s.homes.busy, |d| {
            let on = Shell::on(cx, move |s, _, cx| ask(s, whose, None, cx));
            d.child(ui::button("home-back", p, Kind::Normal, None, t!(home.back), on))
        });
    card.children(field).child(buttons).children(error)
}

/// A browser on another system compares paths of Windows, too, where both slashes are used.
fn same(a: &str, b: &str) -> bool {
    a == b || a.replace('\\', "/") == b.replace('\\', "/")
}

/// Whose files are kept in a folder, for the list of folders.
pub(crate) fn owners(s: &Shell, path: &str) -> String {
    let homes = s.settings.homes();
    let of = |home: &std::path::Path| {
        let own = Platform::all().filter(|p| homes.of(*p) == home);
        own.map(|p| p.title().to_string()).collect::<Vec<_>>().join(", ")
    };
    if same(&homes.shared.to_string_lossy(), path) {
        return t!(home.of_all, services = of(&homes.shared));
    }
    match homes.own.values().find(|own| same(&own.to_string_lossy(), path)) {
        Some(own) => of(own),
        None => t!(home.earlier).to_string(),
    }
}

/// Under the list of folders: the files that are not in the right one.
pub(crate) fn misplaced(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Option<Div> {
    let stop = Shell::on(cx, |s, _, cx| s.send(Request::CancelMoving, cx));
    let line = |d: Div| ui::row_divider(p).pt(px(12.)).mt(px(6.)).child(d);
    if let Some(moving) = progress(s, p, None, stop) {
        return Some(line(moving));
    }
    let m = rest(s, None)?;
    let on = Shell::on(cx, |s, _, cx| move_rest(s, None, cx));
    let text = t!(home.misplaced, files = fmt::files(m.files), size = fmt::bytes(m.bytes));
    Some(
        line(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(div().min_w_0().child(text))
                .child(ui::button("home-all", p, Kind::Normal, None, t!(home.move_files), on)),
        )
        .children(failed(s, p, None)),
    )
}

#[cfg(test)]
#[path = "home_tests.rs"]
mod tests;
