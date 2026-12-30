//! The user's own folders: adding one, choosing its subfolders, taking it out.

use std::collections::BTreeSet;

use gpui_kit::component::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{AddingFiles, LocalFolder, LocalPlan, OWN_FILES, Platform, Source};
use likes_core::protocol::{Request, Response};
use likes_core::t;

use super::home::place;
use super::sources::dot_line;
use crate::fmt;
use crate::pages::brand::badge;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Kind, TabStop as _};

#[derive(Default)]
pub struct Local {
    /// None until the program has answered.
    pub(crate) list: Option<Vec<LocalFolder>>,
    /// A folder whose subfolders are being chosen.
    chosen: Option<Chosen>,
    /// The folder that is about to be taken out.
    removing: Option<i64>,
    /// An answer is awaited.
    busy: bool,
    /// Why something did not work; with the folder it is about, if it is an added one.
    error: Option<(Option<i64>, String)>,
    /// In a browser paths are typed: of a new folder (None) and of those not found.
    fields: Vec<Field>,
}

struct Chosen {
    /// An added folder; None for a new one.
    id: Option<i64>,
    plan: LocalPlan,
    skipped: BTreeSet<String>,
}

struct Field {
    of: Option<i64>,
    input: Entity<InputState>,
    _sub: Subscription,
}

fn folders(s: &Shell) -> &[LocalFolder] {
    s.local.list.as_deref().unwrap_or_default()
}

pub(crate) fn refresh(s: &mut Shell, cx: &mut Context<Shell>) {
    s.request(Request::LocalFolders, cx, |s, r, _| {
        if let Response::LocalFolders(list) = r {
            s.local.list = Some(list);
        }
    });
}

/// Makes the fields the page needs; only render has the window for that.
pub(crate) fn prepare(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    if s.page != Page::Service(Platform::LOCAL) {
        // a question that was not answered is not asked again later
        s.local = Local { list: s.local.list.take(), busy: s.local.busy, ..Default::default() };
        return;
    }
    if s.caps.local {
        return;
    }
    let lost = folders(s).iter().filter(|f| !f.present).map(|f| Some(f.id));
    let wanted: Vec<Option<i64>> = [None].into_iter().chain(lost).collect();
    s.local.fields.retain(|f| wanted.contains(&f.of));
    for of in wanted {
        if s.local.fields.iter().any(|f| f.of == of) {
            continue;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!(local.path_example)));
        let _sub = cx.subscribe(&input, move |s: &mut Shell, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                typed(s, of, cx);
            }
        });
        s.local.fields.push(Field { of, input, _sub });
    }
}

fn field(s: &Shell, of: Option<i64>) -> Option<&Entity<InputState>> {
    s.local.fields.iter().find(|f| f.of == of).map(|f| &f.input)
}

fn typed(s: &mut Shell, of: Option<i64>, cx: &mut Context<Shell>) {
    let Some(path) = field(s, of).map(|i| i.read(cx).value().trim().to_string()) else { return };
    if !path.is_empty() {
        given(s, of, path, cx);
    }
}

/// Asks for a folder: a new one, or the new place of an added one.
fn pick(s: &mut Shell, of: Option<i64>, cx: &mut Context<Shell>) {
    if !s.caps.local {
        return typed(s, of, cx);
    }
    let chosen = s.backend.clone().pick_folder(cx);
    cx.spawn(async move |this, cx| {
        if let Some(path) = chosen.await {
            let _ = this.update(cx, |s, cx| given(s, of, path, cx));
        }
    })
    .detach();
}

fn given(s: &mut Shell, of: Option<i64>, path: String, cx: &mut Context<Shell>) {
    match of {
        Some(id) => change(s, of, Request::MoveLocalFolder { id, path }, cx),
        None => ask(s, None, path, cx),
    }
}

/// Looks what the folder has, for the choice of its subfolders.
fn ask(s: &mut Shell, of: Option<i64>, path: String, cx: &mut Context<Shell>) {
    if s.local.busy {
        return;
    }
    (s.local.busy, s.local.error, s.local.removing) = (true, None, None);
    cx.notify();
    s.try_request(Request::PlanLocalFolder { path }, cx, move |s, r, _| {
        s.local.busy = false;
        match r {
            Ok(Response::LocalPlan(plan)) => {
                // one that is added already is only changed
                let added = folders(s).iter().find(|f| f.path == plan.path);
                let skipped = added.map(|f| f.skipped.iter().cloned().collect());
                s.local.chosen = Some(Chosen {
                    id: added.map(|f| f.id),
                    skipped: skipped.unwrap_or_default(),
                    plan,
                });
            }
            Ok(_) => {}
            Err(e) => s.local.error = Some((of, e)),
        }
    });
}

/// Carries out a change; an error is shown at the folder it is about.
fn change(s: &mut Shell, of: Option<i64>, request: Request, cx: &mut Context<Shell>) {
    if s.local.busy {
        return;
    }
    (s.local.busy, s.local.error) = (true, None);
    s.try_request(request, cx, move |s, r, cx| {
        s.local.busy = false;
        match r {
            Ok(_) => {
                s.local.chosen = None;
                s.local.removing = None;
                s.local.fields.clear(); // empty ones are made for the next paths
                refresh(s, cx);
                s.refresh_stats(cx);
            }
            Err(e) => s.local.error = Some((of, e)),
        }
    });
}

fn confirm(s: &mut Shell, cx: &mut Context<Shell>) {
    let Some(c) = &s.local.chosen else { return };
    let skipped = c.skipped.iter().cloned().collect();
    let request = match c.id {
        Some(id) => Request::SetLocalSkipped { id, skipped },
        None => Request::AddLocalFolder { path: c.plan.path.clone(), skipped },
    };
    change(s, c.id, request, cx);
}

fn forget(s: &mut Shell) {
    s.local.chosen = None;
    s.local.removing = None;
    s.local.error = None;
}

fn adding(s: &Shell) -> Option<&AddingFiles> {
    s.status.as_ref()?.adding.as_ref()
}

fn checking(s: &Shell) -> bool {
    s.status.as_ref().is_some_and(|st| st.current_source == Some(Source::LOCAL_FOLDERS))
}

fn status(s: &Shell, p: &Palette) -> Div {
    let all = folders(s);
    let lost = all.iter().filter(|f| !f.present).count();
    if adding(s).is_some() {
        dot_line(p.ok_dot, p.ok, t!(local.adding).into())
    } else if lost > 0 {
        dot_line(p.warn, p.warn, t!(local.lost, n = lost as u64))
    } else if all.is_empty() {
        dot_line(p.switch_off, p.muted, t!(local.none).into())
    } else {
        dot_line(p.ok_dot, p.ok, t!(local.folders, n = all.len() as u64))
    }
}

fn checked(s: &Shell) -> String {
    if checking(s) {
        return t!(local.checking).into();
    }
    match folders(s).iter().filter_map(|f| f.checked_at).min() {
        Some(at) => t!(local.checked, when = fmt::when_inside(at)),
        None => t!(local.not_checked).into(),
    }
}

/// Files and bytes of all the folders.
fn sum(s: &Shell) -> (u64, u64) {
    folders(s).iter().fold((0, 0), |(n, b), f| (n + f.files, b + f.bytes))
}

/// The card among the sources.
pub(super) fn on_sources(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> AnyElement {
    let (count, note) = if folders(s).is_empty() {
        (t!(local.about).to_string(), None)
    } else {
        (fmt::files(sum(s).0), Some(checked(s)))
    };
    super::sources::card_of(Platform::LOCAL, Page::Service(Platform::LOCAL), status(s, p), p, cx)
        .child(super::sources::facts(p).child(count).children(note))
        .into_any_element()
}

fn card(p: &Palette) -> Div {
    ui::card(p).px(px(18.)).py(px(16.)).flex().flex_col().gap(px(12.))
}

fn note(p: &Palette, text: impl Into<SharedString>) -> Div {
    ui::sub(p, text).text_size(px(12.)).line_height(relative(1.5))
}

fn title(text: impl Into<SharedString>) -> Div {
    div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(text.into())
}

fn row() -> Div {
    div().flex().flex_wrap().gap(px(8.))
}

fn failed(s: &Shell, p: &Palette, of: Option<i64>) -> Option<Div> {
    let (_, message) = s.local.error.as_ref().filter(|(at, _)| *at == of)?;
    Some(ui::sub(p, message.clone()).text_color(p.danger))
}

/// A button that is off while an answer is awaited.
fn button(
    s: &Shell,
    id: impl Into<ElementId>,
    p: &Palette,
    kind: Kind,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    click: ui::Handler,
) -> Stateful<Div> {
    if s.local.busy {
        ui::button_off(id, p, kind, label)
    } else {
        ui::button(id, p, kind, icon, label, click)
    }
}

fn add_button(s: &Shell, p: &Palette, kind: Kind, cx: &mut Context<Shell>) -> Stateful<Div> {
    let click = Shell::on(cx, |s, _, cx| pick(s, None, cx));
    button(s, "local-add", p, kind, Some(IconName::Plus), t!(local.add_folder), click)
}

/// In a browser: the path of a new folder is typed.
fn path_form(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Option<Div> {
    let input = field(s, None)?;
    let click = Shell::on(cx, |s, _, cx| typed(s, None, cx));
    let choose = button(s, "local-choose", p, Kind::Normal, None, t!(local.choose_parts), click);
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(ui::lbl(p, t!(local.path_label)))
            .child(Input::new(input).disabled(s.local.busy))
            .when(s.caps.server, |d| d.child(note(p, t!(local.docker))))
            .child(row().pt(px(6.)).child(choose.when(s.compact, |d| d.w_full().justify_center())))
            .children(failed(s, p, None)),
    )
}

/// No folder is added yet.
fn empty(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let card = card(p)
        .child(ui::h2(t!(local.empty_title)))
        .child(ui::sub(p, t!(local.about)))
        .child(ui::sub(p, t!(local.untouched)));
    if s.caps.local {
        card.child(row().child(add_button(s, p, Kind::Primary, cx))).children(failed(s, p, None))
    } else {
        card.children(path_form(s, p, cx))
    }
}

/// Which subfolders to take.
fn choice(s: &Shell, c: &Chosen, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let taken = c.plan.parts.iter().filter(|part| !c.skipped.contains(&part.key));
    let (files, bytes) = taken.fold((0, 0), |(n, b), part| (n + part.files, b + part.bytes));
    let all = c.plan.parts.iter().fold((0, 0), |(n, b), x| (n + x.files, b + x.bytes));
    let shown = if c.id.is_some() { (files, bytes) } else { all };
    let size =
        t!(local.found, pictures = t!(local.pictures, n = shown.0), size = fmt::bytes(shown.1));
    let heading = if c.id.is_some() { t!(local.parts_of) } else { t!(home.new) };
    let card = card(p).child(ui::h2(heading)).child(place(p, c.plan.path.clone(), size, p.muted));
    let cancel = Shell::on(cx, |s, _, _| forget(s));
    let cancel = ui::button("local-no", p, Kind::Normal, None, t!(common.cancel), cancel);
    if c.plan.parts.is_empty() {
        return card.child(ui::sub(p, t!(local.no_pictures))).child(row().child(cancel));
    }
    let parts = c.plan.parts.iter().map(|part| {
        let on = !c.skipped.contains(&part.key);
        let name = if part.key == OWN_FILES { t!(local.own_files) } else { &part.key };
        let key = part.key.clone();
        div()
            .id(SharedString::from(format!("part-{}", part.key)))
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(if s.compact { 44. } else { 34. }))
            .tab_to(p, p.surf)
            .cursor_pointer()
            .child(ui::check_box(p, on))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(14.))
                    .when(!on, |d| d.text_color(p.muted))
                    .child(name.to_string()),
            )
            .child(ui::sub(p, fmt::num(part.files)).flex_none())
            .on_click(Shell::on(cx, move |s, _, _| {
                if let Some(c) = &mut s.local.chosen
                    && !c.skipped.remove(&key)
                {
                    c.skipped.insert(key.clone());
                }
            }))
    });
    let parts: Vec<_> = parts.collect();
    let label = match c.id {
        Some(_) => t!(settings.save).to_string(),
        None => t!(local.add_pictures, n = files),
    };
    let yes = if files == 0 {
        ui::button_off("local-yes", p, Kind::Primary, label)
    } else {
        let click = Shell::on(cx, |s, _, cx| confirm(s, cx));
        button(s, "local-yes", p, Kind::Primary, None, label, click)
    };
    card.child(
        ui::row_divider(p)
            .pt(px(12.))
            .flex()
            .flex_col()
            .child(title(t!(local.which_parts)))
            .children(parts)
            .child(note(p, t!(local.new_parts))),
    )
    .child(ui::row_divider(p).pt(px(12.)).child(row().child(yes).child(cancel)))
    .children(failed(s, p, c.id))
    .child(note(p, t!(local.untouched)))
}

/// "400 файлов · без подпапки Drafts"
fn facts(f: &LocalFolder) -> String {
    let mut out = vec![fmt::files(f.files)];
    let parts: Vec<&str> =
        f.skipped.iter().map(String::as_str).filter(|part| *part != OWN_FILES).collect();
    match parts[..] {
        [] => {}
        [part] => out.push(t!(local.without, part = part)),
        _ => out.push(t!(local.without_many, parts = parts.join(", "))),
    }
    if parts.len() < f.skipped.len() {
        out.push(t!(local.without_own).into());
    }
    out.join(" · ")
}

fn folder(s: &Shell, f: &LocalFolder, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let id = f.id;
    let line = ui::row_divider(p).pt(px(12.)).flex().flex_col().gap(px(10.));
    let named = |name: &str| SharedString::from(format!("local-{name}-{id}"));
    if let Some(a) = adding(s).filter(|a| a.folder == id) {
        let count = t!(local.progress, done = fmt::num(a.done), total = fmt::num(a.total));
        let stop = if s.status.as_ref().is_some_and(|st| st.sync_cancelling) {
            ui::button_off(named("stop"), p, Kind::Normal, t!(common.stopping))
        } else {
            let click = Shell::on(cx, |s, _, cx| s.send(Request::CancelSync, cx));
            ui::button(named("stop"), p, Kind::Normal, None, t!(home.stop), click)
        };
        return line
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(place(p, f.path.clone(), count, p.muted).flex_1().min_w_0())
                    .child(stop.flex_none()),
            )
            .child(ui::progress(p, a.done as f32 / a.total.max(1) as f32).h(px(6.)))
            .child(note(p, t!(local.adding_note)));
    }
    let place = if f.present {
        place(p, f.path.clone(), facts(f), p.muted)
    } else {
        let text = t!(local.lost_files, files = fmt::files(f.files));
        place(p, f.path.clone(), div().text_color(p.warn).child(text), p.warn)
    };
    if s.local.removing == Some(id) {
        let yes = Shell::on(cx, move |s, _, cx| {
            change(s, Some(id), Request::RemoveLocalFolder { id }, cx)
        });
        let no = Shell::on(cx, |s, _, _| forget(s));
        return line
            .child(place)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(title(t!(local.remove_question)))
                    .child(note(p, t!(local.remove_note))),
            )
            .child(
                row()
                    .child(button(s, named("yes"), p, Kind::Danger, None, t!(local.remove), yes))
                    .child(ui::button(named("no"), p, Kind::Normal, None, t!(common.cancel), no)),
            )
            .children(failed(s, p, Some(id)));
    }
    let remove = Shell::on(cx, move |s, _, _| {
        forget(s);
        s.local.removing = Some(id);
    });
    let remove = button(s, named("remove"), p, Kind::Normal, None, t!(local.remove), remove);
    let buttons = if f.present {
        let (path, shown) = (f.path.clone(), f.path.clone());
        let parts = Shell::on(cx, move |s, _, cx| ask(s, Some(id), path.clone(), cx));
        row().child(button(s, named("parts"), p, Kind::Normal, None, t!(local.parts), parts)).when(
            s.caps.local,
            |d| {
                let open = Shell::on(cx, move |s, _, _| s.backend.open_folder(&shown));
                d.child(ui::button(named("open"), p, Kind::Normal, None, t!(common.open), open))
            },
        )
    } else {
        let label = if s.caps.local { t!(storage.folder_pick) } else { t!(storage.folder_set) };
        let point = Shell::on(cx, move |s, _, cx| pick(s, Some(id), cx));
        row().child(button(s, named("point"), p, Kind::Normal, None, label, point))
    };
    let buttons = buttons.child(remove);
    let input = field(s, Some(id)).filter(|_| !f.present);
    let line = if s.compact || input.is_some() {
        line.child(place)
            .children(input.map(|i| Input::new(i).disabled(s.local.busy)))
            .child(buttons)
    } else {
        line.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(place.flex_1().min_w_0())
                .child(buttons.flex_none()),
        )
    };
    line.when(!f.present, |d| d.child(note(p, t!(local.lost_note)))).children(failed(
        s,
        p,
        Some(id),
    ))
}

fn list(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let rows: Vec<Div> = folders(s).iter().map(|f| folder(s, f, p, cx)).collect();
    let about = format!("{} {}", t!(local.untouched), t!(local.new_files));
    card(p)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(ui::h2(t!(local.list)))
                .when(s.caps.local, |d| d.child(add_button(s, p, Kind::Normal, cx))),
        )
        .child(note(p, about))
        .when(s.caps.local, |d| d.children(failed(s, p, None)))
        .children(rows)
}

pub fn render(s: &mut Shell, p: &Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let known = s.local.list.is_some();
    let any = !folders(s).is_empty();
    let check = (any && !checking(s)).then(|| {
        let sync = Request::SyncPlatform { platform: Platform::LOCAL };
        ui::button(
            "local-check",
            p,
            Kind::Normal,
            Some(IconName::RefreshCw),
            t!(local.check_now),
            Shell::on(cx, move |s, _, cx| s.send(sync.clone(), cx)),
        )
        .when(s.compact, |d| d.w_full().justify_center())
    });
    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(16.))
        .mt(px(-8.))
        .child(badge(Platform::LOCAL, 52.))
        .child(
            div()
                .flex_1()
                .min_w(px(160.))
                .child(ui::h1(Platform::LOCAL.title().to_string()))
                .when(known, |d| d.child(status(s, p))),
        )
        .children(check);
    let head = div().child(super::service::back(p, cx)).child(header);
    let body = if let Some(c) = &s.local.chosen {
        div().child(choice(s, c, p, cx))
    } else if !known {
        div()
    } else if !any {
        div().child(empty(s, p, cx))
    } else {
        let form =
            path_form(s, p, cx).map(|form| card(p).child(ui::h2(t!(local.add_title))).child(form));
        let stats = super::service::numbers(p, sum(s), checked(s));
        let column = || div().min_w_0().flex().flex_col().gap(px(16.));
        div().child(
            super::columns(s.compact)
                .gap(px(16.))
                .child(
                    column()
                        .when(!s.compact, |d| d.flex_grow(1.7).flex_shrink(1.).flex_basis(px(0.)))
                        .child(list(s, p, cx))
                        .children(form),
                )
                .child(
                    column()
                        .when(!s.compact, |d| d.flex_grow(1.).flex_shrink(1.).flex_basis(px(0.)))
                        .child(stats),
                ),
        )
    };
    super::screen(s.compact, s.framed, &s.main_scroll, head, body)
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
