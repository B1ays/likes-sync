//! The folders with the library's files: pointing one that was moved at its new place.

use gpui_kit::component::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::StorageFolder;
use likes_core::protocol::Request;
use likes_core::t;

use crate::fmt;
use crate::palette::Palette;
use crate::shell::Shell;
use crate::ui::{self, Kind};

#[derive(Default)]
pub struct Folders {
    /// In a browser the new place is typed: a field for each missing folder.
    fields: Vec<Field>,
    /// The folder whose new place is being checked.
    moving: Option<String>,
    /// Why the new place of a folder did not do.
    error: Option<(String, String)>,
}

struct Field {
    folder: String,
    input: Entity<InputState>,
    _sub: Subscription,
}

fn missing(s: &Shell) -> impl Iterator<Item = &StorageFolder> {
    s.stats.iter().flat_map(|st| &st.folders).filter(|f| !f.present)
}

/// Makes the fields the page needs; only render has the window for that.
pub(crate) fn prepare(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    if s.caps.local || missing(s).map(|f| &f.path).eq(s.folders.fields.iter().map(|f| &f.folder)) {
        return;
    }
    let paths: Vec<String> = missing(s).map(|f| f.path.clone()).collect();
    let mut old = std::mem::take(&mut s.folders.fields);
    s.folders.fields = paths
        .into_iter()
        .map(|folder| match old.iter().position(|f| f.folder == folder) {
            Some(i) => old.swap_remove(i),
            None => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(folder.clone()));
                let of = folder.clone();
                let _sub = cx.subscribe(&input, move |s: &mut Shell, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        typed(s, &of, cx);
                    }
                });
                Field { folder, input, _sub }
            }
        })
        .collect();
}

/// Sends the path in the folder's field.
fn typed(s: &mut Shell, folder: &str, cx: &mut Context<Shell>) {
    let Some(field) = s.folders.fields.iter().find(|f| f.folder == folder) else { return };
    let new = field.input.read(cx).value().trim().to_string();
    if !new.is_empty() {
        point(s, folder.to_string(), new, cx);
    }
}

fn pick(s: &mut Shell, folder: String, cx: &mut Context<Shell>) {
    if s.folders.moving.is_some() {
        return;
    }
    let chosen = s.backend.clone().pick_folder(cx);
    cx.spawn(async move |this, cx| {
        if let Some(new) = chosen.await {
            let _ = this.update(cx, |s, cx| point(s, folder, new, cx));
        }
    })
    .detach();
}

fn point(s: &mut Shell, folder: String, new: String, cx: &mut Context<Shell>) {
    if s.folders.moving.is_some() {
        return;
    }
    s.folders.moving = Some(folder.clone());
    s.folders.error = None;
    cx.notify();
    s.try_request(Request::MoveFolder { old: folder.clone(), new }, cx, |s, r, cx| {
        s.folders.moving = None;
        match r {
            Ok(_) => s.refresh_stats(cx),
            Err(e) => s.folders.error = Some((folder, e)),
        }
    });
}

/// The button that asks for the folder or, in a browser, sends the typed path.
fn button(
    s: &Shell,
    p: &Palette,
    folder: &str,
    kind: Kind,
    cx: &mut Context<Shell>,
) -> Stateful<Div> {
    let id = SharedString::from(format!("folder-{folder}"));
    let label = if s.caps.local { t!(storage.folder_pick) } else { t!(storage.folder_set) };
    if s.folders.moving.is_some() {
        return ui::button_off(id, p, kind, label);
    }
    let folder = folder.to_string();
    ui::button(
        id,
        p,
        kind,
        None,
        label,
        Shell::on(cx, move |s, _, cx| {
            if s.caps.local {
                pick(s, folder.clone(), cx);
            } else {
                typed(s, &folder, cx);
            }
        }),
    )
}

/// The field and its button (browser only).
fn field(s: &Shell, p: &Palette, folder: &str, kind: Kind, cx: &mut Context<Shell>) -> Option<Div> {
    let input = &s.folders.fields.iter().find(|f| f.folder == folder)?.input;
    let row = if s.compact { div().flex().flex_col() } else { div().flex() };
    Some(
        row.gap(px(8.))
            .child(
                div()
                    .when(!s.compact, |d| d.flex_1())
                    .min_w_0()
                    .child(Input::new(input).disabled(s.folders.moving.is_some())),
            )
            .child(button(s, p, folder, kind, cx).justify_center()),
    )
}

/// Everything to point a missing folder at its new place.
pub(crate) fn point_at(s: &Shell, p: &Palette, folder: &str, cx: &mut Context<Shell>) -> Vec<Div> {
    let local = s.caps.local.then(|| div().flex().child(button(s, p, folder, Kind::Primary, cx)));
    let typed = field(s, p, folder, Kind::Primary, cx);
    local.into_iter().chain(typed).chain(error(s, p, folder)).collect()
}

fn error(s: &Shell, p: &Palette, folder: &str) -> Option<Div> {
    let (_, message) = s.folders.error.as_ref().filter(|(of, _)| of == folder)?;
    Some(ui::sub(p, message.clone()).text_color(p.danger))
}

/// A warning for every folder that is not found.
pub(crate) fn warnings(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Vec<Div> {
    let missing: Vec<_> = missing(s).cloned().collect();
    missing.iter().map(|f| warning(s, p, f, cx)).collect()
}

fn warning(s: &Shell, p: &Palette, f: &StorageFolder, cx: &mut Context<Shell>) -> Div {
    ui::card(p)
        .bg(p.warn_bg)
        .border_color(p.warn_border)
        .px(px(16.))
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .when(!s.compact, |d| d.items_center())
                .gap(px(12.))
                .child(ui::icon(IconName::TriangleAlert, 20., p.warn).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t!(storage.folder_missing)),
                        )
                        .child(ui::sub(p, format!("{} · {}", f.path, fmt::files(f.files))))
                        .child(ui::sub(p, t!(storage.folder_missing_note)).text_size(px(12.))),
                )
                .when(s.caps.local, |d| d.child(button(s, p, &f.path, Kind::Primary, cx))),
        )
        .children(field(s, p, &f.path, Kind::Primary, cx))
        .children(error(s, p, &f.path))
}

/// What the storage page shows of the folders: nothing while there is only one and it is
/// in its place.
pub(crate) fn on_storage(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Vec<Div> {
    let folders = s.stats.as_ref().map(|st| st.folders.clone()).unwrap_or_default();
    let misplaced = super::home::misplaced(s, p, cx);
    if folders.len() < 2 && s.settings.homes().own.is_empty() && misplaced.is_none() {
        return warnings(s, p, cx);
    }
    let rows: Vec<_> = folders.iter().map(|f| row(s, p, f, cx)).collect();
    let list = ui::card(p)
        .px(px(18.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::h2(t!(storage.folders)))
        .child(ui::sub(p, t!(storage.folders_note)))
        .children(rows)
        .children(misplaced);
    vec![list]
}

fn row(s: &Shell, p: &Palette, f: &StorageFolder, cx: &mut Context<Shell>) -> Div {
    let color = if f.present { p.muted } else { p.warn };
    let small = |text: String, color| div().text_size(px(12.)).text_color(color).child(text);
    ui::row_divider(p)
        .min_h(px(44.))
        .py(px(6.))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(ui::icon(IconName::Folder, 16., color).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(f.path.clone())
                        .child(small(super::home::owners(s, &f.path), p.muted))
                        .when(!f.present, |d| {
                            d.child(small(t!(storage.folder_lost).into(), p.warn))
                        }),
                )
                .child(ui::sub(p, fmt::files(f.files)).flex_none())
                .when(!s.compact && s.caps.local, |d| {
                    d.child(
                        div()
                            .w(px(150.))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .when(f.present, |d| {
                                let path = f.path.clone();
                                d.child(ui::button(
                                    SharedString::from(format!("open-{path}")),
                                    p,
                                    Kind::Normal,
                                    None,
                                    t!(common.open),
                                    Shell::on(cx, move |s, _, _| s.backend.open_folder(&path)),
                                ))
                            })
                            .when(!f.present, |d| d.child(button(s, p, &f.path, Kind::Normal, cx))),
                    )
                }),
        )
        .children(field(s, p, &f.path, Kind::Normal, cx))
        .children(error(s, p, &f.path))
}

#[cfg(test)]
#[path = "folders_tests.rs"]
mod tests;
