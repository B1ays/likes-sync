use chrono::{Duration, Local, NaiveDate};
use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{AiLevel, Source, TagCount, TagKind};
use likes_core::protocol::Request;
use likes_core::t;

use crate::fmt;
use crate::pages::library;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Kind};

pub fn render(s: &mut Shell, p: &Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let st = s.stats.clone().unwrap_or_default();
    let root = if st.storage_root.is_empty() {
        s.settings.storage_root.to_string_lossy().into_owned()
    } else {
        st.storage_root.clone()
    };
    let mut actions = Vec::new();
    // without AI features there is nothing to sort by
    if s.status.as_ref().is_some_and(|st| st.sorting_cancellable) {
        actions.push(cancel_sort_button(s, p, cx));
    } else if s.settings.ai() != AiLevel::None
        && !s.status.as_ref().is_some_and(|st| st.sorting_active || st.sorting_total > 0)
    {
        actions.push(
            ui::button(
                "reclassify",
                p,
                Kind::Normal,
                Some(IconName::RefreshCw),
                t!(storage.resort),
                Shell::on(cx, |s, _, cx| s.send(Request::Reclassify, cx)),
            )
            .into_any_element(),
        );
    }
    if s.caps.local {
        actions.push(
            ui::button(
                "open-folder-2",
                p,
                Kind::Normal,
                Some(IconName::FolderOpen),
                t!(common.open_folder),
                Shell::on(cx, |s, _, _| s.open_storage()),
            )
            .into_any_element(),
        );
    }
    let note = |t: String| div().text_size(px(12.)).text_color(p.muted).child(t);
    let cats = st.by_category.len() as u64;

    super::frame_for(s.compact)
        .child(super::header(p, t!(nav.storage), root, actions))
        .when_some(s.status.as_ref().and_then(|st| sorting_feedback(st, p)), |d, feedback| {
            d.child(feedback)
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(14.))
                .child(ui::kpi(
                    p,
                    t!(common.files_label),
                    fmt::num(st.total_files),
                    note(t!(storage.in_folders, n = cats)),
                ))
                .child(ui::kpi(
                    p,
                    t!(common.size),
                    fmt::bytes(st.total_bytes),
                    note(t!(storage.all_time).into()),
                ))
                .child(ui::kpi(
                    p,
                    t!(storage.characters_label),
                    fmt::num(st.characters),
                    note(t!(storage.in_fandoms, n = st.fandoms)),
                ))
                .child(ui::kpi(
                    p,
                    t!(common.failed_files),
                    fmt::num(st.failed),
                    if st.failed > 0 {
                        ui::link(
                            "retry-2",
                            p,
                            t!(common.retry_files),
                            Shell::on(cx, |s, _, cx| s.send(Request::RetryFailed, cx)),
                        )
                        .text_size(px(12.))
                        .into_any_element()
                    } else {
                        note(t!(common.nothing_failed).into()).into_any_element()
                    },
                )),
        )
        .child(chart(&st.by_day, p))
        .child(
            super::columns(s.compact)
                .child(
                    categories(&st.by_category, &s.settings.classifier.folders, p, s.compact)
                        .flex_grow(1.2)
                        .flex_shrink(1.)
                        .flex_basis(relative(0.))
                        .min_w_0(),
                )
                .child(sources(&st.by_source, p, s.compact).flex_1().min_w_0()),
        )
        .child(
            super::columns(s.compact)
                .child(
                    characters(&s.top_characters, p, s.compact, cx)
                        .flex_grow(1.2)
                        .flex_shrink(1.)
                        .flex_basis(relative(0.))
                        .min_w_0(),
                )
                .child(cloud(&s.top_tags, p, cx).flex_1().min_w_0()),
        )
}

pub(crate) fn cancel_sort_button(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> AnyElement {
    let cancelling = s.status.as_ref().is_some_and(|st| st.sorting_cancelling);
    ui::button(
        "cancel-sort",
        p,
        Kind::Danger,
        None,
        if cancelling { t!(sorting.cancelling_sort) } else { t!(sorting.cancel_sort) },
        Shell::on(cx, |s, _, cx| {
            if s.status.as_ref().is_some_and(|st| st.sorting_cancellable && !st.sorting_cancelling)
            {
                s.send(Request::CancelSort, cx);
            }
        }),
    )
    .when(cancelling, |b| b.opacity(0.5))
    .into_any_element()
}

pub(crate) fn sorting_feedback(st: &likes_core::model::DaemonStatus, p: &Palette) -> Option<Div> {
    if st.sorting_active || st.sorting_total > 0 {
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .text_size(px(12.))
                .text_color(p.muted)
                .child(if st.sorting_cancelling {
                    t!(sorting.cancelling_sort).into()
                } else if st.sorting_total == 0 {
                    t!(sorting.preparing_sort).into()
                } else {
                    t!(
                        overview.analysing,
                        done = fmt::num(st.sorting_done),
                        total = fmt::num(st.sorting_total)
                    )
                })
                .when(st.sorting_total > 0, |d| {
                    d.child(ui::progress(p, st.sorting_done as f32 / st.sorting_total as f32))
                }),
        )
    } else {
        st.sorting_result.as_ref().map(|message| ui::sub(p, message.clone()))
    }
}

fn characters(list: &[TagCount], p: &Palette, compact: bool, cx: &mut Context<Shell>) -> Div {
    let half = if compact { list.len() } else { list.len().div_ceil(2) };
    let col = |items: &[TagCount], off: usize, cx: &mut Context<Shell>| {
        div().flex_1().min_w_0().flex().flex_col().children(items.iter().enumerate().map(
            |(i, t)| {
                let name = t.name.clone();
                ui::row_divider(p)
                    .id(SharedString::from(format!("top-char-{}", off + i)))
                    .flex()
                    .justify_between()
                    .gap(px(8.))
                    .py(px(6.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .child(
                        div()
                            .min_w_0()
                            .when(!compact, |d| d.truncate())
                            .font_weight(FontWeight::MEDIUM)
                            .child(t.name.clone()),
                    )
                    .child(div().flex_none().text_color(p.muted).child(fmt::num(t.files)))
                    .on_click(Shell::on(cx, move |s, _, cx| {
                        library::show_tag(s, TagKind::Character, name.clone(), cx)
                    }))
            },
        ))
    };
    ui::card(p)
        .px(px(18.))
        .py(px(14.))
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(8.))
                .gap_y(px(4.))
                .justify_between()
                .items_center()
                .mb(px(6.))
                .child(ui::h2(t!(library.characters)))
                .child(
                    ui::link(
                        "chars-all",
                        p,
                        t!(storage.all_in_library),
                        Shell::go(cx, Page::Library),
                    )
                    .text_size(px(12.)),
                ),
        )
        .when(list.is_empty(), |d| d.child(ui::sub(p, t!(storage.none_found)).py(px(6.))))
        .child(
            div()
                .flex()
                .gap(px(20.))
                .child(col(&list[..half], 0, cx))
                .when(!compact, |d| d.child(col(&list[half..], half, cx))),
        )
}

fn cloud(list: &[TagCount], p: &Palette, cx: &mut Context<Shell>) -> Div {
    let max = list.iter().map(|t| t.files).max().unwrap_or(1).max(1) as f32;
    ui::card(p)
        .px(px(18.))
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(8.))
                .gap_y(px(4.))
                .justify_between()
                .items_center()
                .child(ui::h2(t!(storage.frequent_tags)))
                .child(
                    div().text_size(px(12.)).text_color(p.muted).child(t!(storage.click_to_find)),
                ),
        )
        .when(list.is_empty(), |d| d.child(ui::sub(p, t!(storage.no_tags))))
        .child(div().flex().flex_wrap().items_baseline().gap_x(px(10.)).gap_y(px(4.)).children(
            list.iter().enumerate().map(|(i, t)| {
                let share = t.files as f32 / max;
                let (size, weight, color) = if share > 0.5 {
                    (18., FontWeight::SEMIBOLD, p.accent_text)
                } else if share > 0.25 {
                    (15., FontWeight::MEDIUM, p.text)
                } else {
                    (13., FontWeight::NORMAL, p.text)
                };
                let name = t.name.clone();
                div()
                    .id(SharedString::from(format!("cloud-{i}")))
                    .max_w_full()
                    .min_w_0()
                    .text_size(px(size))
                    .font_weight(weight)
                    .text_color(color)
                    .cursor_pointer()
                    .hover(|d| d.underline())
                    .child(t.name.clone())
                    .on_click(Shell::on(cx, move |s, _, cx| {
                        library::show_tag(s, TagKind::General, name.clone(), cx)
                    }))
            }),
        ))
}

fn chart(by_day: &[likes_core::model::CountBytes], p: &Palette) -> Div {
    let today = Local::now().date_naive();
    let days: Vec<NaiveDate> = (0..30).rev().map(|i| today - Duration::days(i)).collect();
    let counts: Vec<u64> = days
        .iter()
        .map(|d| {
            let key = d.format("%Y-%m-%d").to_string();
            by_day.iter().find(|x| x.key == key).map(|x| x.files).unwrap_or(0)
        })
        .collect();
    let total: u64 = counts.iter().sum();
    let max = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
    let label = |d: NaiveDate| {
        fmt::short_date(d.and_hms_opt(12, 0, 0).unwrap().and_local_timezone(Local).unwrap())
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
                .flex_wrap()
                .gap_x(px(8.))
                .gap_y(px(4.))
                .justify_between()
                .items_end()
                .child(ui::h2(t!(storage.chart)))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(t!(storage.per_day, n = fmt::num(total))),
                ),
        )
        .child(
            div()
                .h(px(110.))
                .flex()
                .items_end()
                .gap(px(5.))
                .border_b_1()
                .border_color(p.border)
                .children(counts.iter().map(|&c| {
                    let (h, color) = if c == 0 {
                        (px(2.), p.switch_off)
                    } else {
                        (px(4. + 100. * c as f32 / max), p.accent)
                    };
                    div().flex_1().h(h).bg(color).rounded_t(px(3.))
                })),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .text_size(px(11.))
                .text_color(p.muted)
                .child(label(days[0]))
                .child(label(days[14]))
                .child(label(days[29])),
        )
}

fn table_head(p: &Palette, first: &str, bar: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .py(px(4.))
        .text_size(px(12.))
        .text_color(p.muted)
        .font_weight(FontWeight::MEDIUM)
        .child(div().flex_1().min_w_0().child(first.to_string()))
        .when(bar, |d| d.child(div().w(relative(0.4))))
        .child(div().w(px(64.)).flex().justify_end().child(t!(common.files_label)))
        .child(div().w(px(72.)).flex().justify_end().child(t!(common.size)))
}

fn table_row(
    p: &Palette,
    name: String,
    share: Option<f32>,
    files: u64,
    bytes: u64,
    compact: bool,
) -> Div {
    if compact {
        return ui::row_divider(p)
            .flex()
            .flex_col()
            .gap(px(5.))
            .py(px(8.))
            .text_size(px(13.))
            .child(div().font_weight(FontWeight::MEDIUM).child(name))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .justify_between()
                    .child(fmt::files(files))
                    .child(div().text_color(p.muted).child(fmt::bytes(bytes))),
            )
            .when_some(share, |d, f| d.child(ui::progress(p, f).h(px(6.))));
    }
    ui::row_divider(p)
        .flex()
        .items_center()
        .gap(px(12.))
        .py(px(6.))
        .text_size(px(13.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(!compact, |d| d.truncate())
                .font_weight(FontWeight::MEDIUM)
                .child(name),
        )
        .when_some(share, |d, f| {
            d.child(
                div().w(relative(0.4)).h(px(6.)).rounded_full().bg(p.track).child(
                    div().h_full().w(relative(f.clamp(0.02, 1.))).rounded_full().bg(p.accent),
                ),
            )
        })
        .child(div().w(px(64.)).flex().justify_end().child(fmt::num(files)))
        .child(div().w(px(72.)).flex().justify_end().text_color(p.muted).child(fmt::bytes(bytes)))
}

fn categories(
    rows: &[likes_core::model::CountBytes],
    folders: &likes_core::config::FolderNames,
    p: &Palette,
    compact: bool,
) -> Div {
    let max = rows.iter().map(|r| r.files).max().unwrap_or(1).max(1) as f32;
    ui::card(p)
        .px(px(18.))
        .py(px(14.))
        .flex()
        .flex_col()
        .child(ui::h2(t!(storage.by_folders)).mb(px(6.)))
        .when(!compact, |d| d.child(table_head(p, t!(storage.folder), true)))
        .when(rows.is_empty(), |d| d.child(ui::sub(p, t!(storage.empty)).py(px(6.))))
        .children(rows.iter().map(|r| {
            let name = likes_core::model::FolderKind::parse(&r.key)
                .map(|f| folders.get(f).to_string())
                .unwrap_or_else(|| r.key.clone());
            table_row(p, name, Some(r.files as f32 / max), r.files, r.bytes, compact)
        }))
}

fn sources(rows: &[likes_core::model::CountBytes], p: &Palette, compact: bool) -> Div {
    ui::card(p)
        .px(px(18.))
        .py(px(14.))
        .flex()
        .flex_col()
        .child(ui::h2(t!(storage.by_sources)).mb(px(6.)))
        .when(!compact, |d| d.child(table_head(p, t!(storage.source), false)))
        .children(Source::ALL.iter().map(|src| {
            let r = rows.iter().find(|r| r.key == src.as_str());
            table_row(
                p,
                format!("{} · {}", src.platform().title(), src.title()),
                None,
                r.map(|r| r.files).unwrap_or(0),
                r.map(|r| r.bytes).unwrap_or(0),
                compact,
            )
        }))
}
