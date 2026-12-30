//! The filters: services, characters, fandoms, tags.

use crate::ui::TabStop as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{Platform, TagRef};
use likes_core::t;

use super::search::{search, toggle};
use super::{FACET_TITLES, Host, KINDS};
use crate::fmt;
use crate::palette::Palette;
use crate::ui::{self, on};

pub(super) fn facets<H: Host>(s: &H, p: &Palette, cx: &mut Context<H>) -> Div {
    let rows = platform_rows(s, p, false, cx);
    let services = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(ui::lbl(p, FACET_TITLES[0].get()).mb(px(4.)))
        .when(rows.is_empty(), |d| d.child(ui::sub(p, t!(library.none_yet)).text_size(px(12.))))
        .children(rows);
    let tags = s.lib().tags().iter().enumerate().map(|(i, list)| {
        let lib = s.lib();
        let shown = if lib.expanded[i] { 50 } else { 6 };
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .mt(px(10.))
            .child(ui::lbl(p, FACET_TITLES[i + 1].get()).mb(px(4.)))
            .when(list.is_empty(), |d| d.child(ui::sub(p, t!(library.none_yet)).text_size(px(12.))))
            .children(tag_rows(s, p, i, shown, false, cx))
            .when(list.len() > 6, |d| {
                let label =
                    if lib.expanded[i] { t!(library.collapse) } else { t!(library.show_all) };
                d.child(
                    div().pt(px(2.)).child(
                        ui::link(
                            SharedString::from(format!("more-{i}")),
                            p,
                            label,
                            on(cx, move |s: &mut H, _, _| {
                                s.lib_mut().expanded[i] = !s.lib().expanded[i]
                            }),
                        )
                        .text_size(px(12.))
                        .underline(),
                    ),
                )
            })
    });
    div()
        .w_full()
        .flex_none()
        .px(px(16.))
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(services)
        .children(tags)
}

fn facet_row(
    p: &Palette,
    compact: bool,
    id: String,
    label: String,
    checked: bool,
    files: Option<u64>,
    click: ui::Handler,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .tab_to(p, p.surf)
        .cursor_pointer()
        .when(compact, |d| d.min_h(px(44.)).py(px(6.)).flex_none().gap(px(12.)).text_size(px(15.)))
        .when(!compact, |d| d.py(px(3.)).gap(px(8.)).text_size(px(13.)))
        .child(ui::check_box(p, checked).when(compact, |d| d.size(px(20.)).rounded(px(5.))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(!compact, |d| d.truncate())
                .when(checked, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(label),
        )
        .when_some(files, |d, n| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(if compact { 13. } else { 12. }))
                    .text_color(p.muted)
                    .child(fmt::num(n)),
            )
        })
        .on_click(click)
}

fn files_of<H: Host>(s: &H, platform: Platform) -> Option<u64> {
    match &s.lib().similar {
        Some(similar) => Some(similar.platform_files(platform)),
        None => s.platform_files(platform),
    }
}

pub(super) fn platform_rows<H: Host>(
    s: &H,
    p: &Palette,
    compact: bool,
    cx: &mut Context<H>,
) -> Vec<Stateful<Div>> {
    // A service with no files filters nothing; a ticked one stays so it can be unticked.
    s.platforms()
        .into_iter()
        .filter(|&platform| {
            s.lib().platforms.contains(&platform) || files_of(s, platform) != Some(0)
        })
        .map(|platform| {
            let checked = s.lib().platforms.contains(&platform);
            let click = on(cx, move |s: &mut H, _, cx| {
                let selected = &mut s.lib_mut().platforms;
                if let Some(i) = selected.iter().position(|&item| item == platform) {
                    selected.remove(i);
                } else {
                    selected.push(platform);
                }
                search(s, false, cx);
            });
            facet_row(
                p,
                compact,
                format!("facet-platform-{}", platform.as_str()),
                match platform {
                    Platform::LOCAL => t!(local.filter).into(), // the whole name does not fit
                    _ => platform.title().into(),
                },
                checked,
                files_of(s, platform),
                click,
            )
        })
        .collect()
}

pub(super) fn tag_rows<H: Host>(
    s: &H,
    p: &Palette,
    i: usize,
    limit: usize,
    compact: bool,
    cx: &mut Context<H>,
) -> Vec<Stateful<Div>> {
    let kind = KINDS[i];
    s.lib().tags()[i]
        .iter()
        .take(limit)
        .map(|t| {
            let r = TagRef { kind, name: t.name.clone() };
            let checked = s.lib().has(&r);
            let click = on(cx, move |s: &mut H, _, cx| toggle(s, r.clone(), cx));
            facet_row(
                p,
                compact,
                format!("facet-{}-{}", kind.as_str(), t.name),
                t.name.clone(),
                checked,
                Some(t.files),
                click,
            )
        })
        .collect()
}
