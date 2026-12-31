use chrono::{Duration, Local, Utc};
use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::i18n::retell;
use likes_core::model::{AiLevel, Component, MediaStatus, Platform, Source, SyncPhase};
use likes_core::protocol::{LogLevel, Request};
use likes_core::t;

use crate::eta::{self, Work};
use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Kind};

pub fn render(s: &mut Shell, p: &Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let busy = s.is_busy();
    let mut actions = Vec::new();
    if s.caps.local {
        actions.push(
            ui::button(
                "open-folder",
                p,
                Kind::Normal,
                Some(IconName::FolderOpen),
                t!(common.open_folder),
                Shell::on(cx, |s, _, _| s.open_storage()),
            )
            .into_any_element(),
        );
    }
    actions.push(if busy {
        ui::cancel_button(
            "cancel-sync",
            p,
            t!(common.cancel),
            s.status.as_ref().is_some_and(|st| st.sync_cancelling),
            Shell::on(cx, |s, _, cx| s.send(Request::CancelSync, cx)),
        )
        .into_any_element()
    } else {
        ui::button(
            "sync-now",
            p,
            Kind::Primary,
            Some(IconName::RefreshCw),
            t!(overview.sync_now),
            Shell::on(cx, |s, _, cx| {
                if !s.is_busy() {
                    s.send(Request::SyncNow, cx);
                }
            }),
        )
        .into_any_element()
    });

    let head = div().child(super::header(p, t!(nav.overview), t!(overview.subtitle), actions));
    let body = div()
        .children(crate::updates::banner(s, p, cx))
        .children(super::folders::warnings(s, p, cx))
        .children(s.status.as_ref().and_then(|st| st.components.as_ref()).and_then(|state| {
            let block = crate::components::progress(p, state).or_else(|| {
                state.error.as_ref().map(|message| ui::sub(p, retell(message)).text_color(p.danger))
            })?;
            Some(ui::card(p).p(px(16.)).flex().flex_col().gap(px(8.)).child(block).child(
                div().flex().child(ui::link(
                    "components-settings",
                    p,
                    t!(overview.components_link),
                    Shell::go(cx, Page::Settings),
                )),
            ))
        }))
        .child(status_card(s, p, cx))
        .child(kpis(s, p, cx))
        .child(
            super::columns(s.compact)
                .items_stretch()
                .flex_1()
                .child(
                    recent(s, p, cx)
                        .flex_grow(1.25)
                        .flex_shrink(1.)
                        .flex_basis(relative(0.))
                        .min_w_0(),
                )
                .child(journal(s, p).flex_1().min_w_0()),
        );
    super::screen(s.compact, s.framed, &s.main_scroll, head, body)
}

fn status_card(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let st = s.status.clone();
    // files are sorted while others are still being downloaded
    let sorts = s.settings.classifier.enabled && s.settings.ai() != AiLevel::None;
    let two_steps = st.as_ref().filter(|st| sorts && st.phase == SyncPhase::Downloading);
    let sorted = two_steps.map(|st| t!(overview.sorted_too, n = fmt::num(st.progress_done)));
    let ahead =
        two_steps.map_or(0., |st| st.progress_downloaded as f32 / st.progress_total.max(1) as f32);
    let (tag, line, frac) = match &st {
        None => (t!(overview.no_connection), t!(overview.connecting).to_string(), None),
        Some(st) => match st.phase {
            SyncPhase::Idle => match eta::counted(st) {
                Some(c) => (
                    if c.work == Work::Analysis {
                        t!(overview.analysis)
                    } else {
                        t!(overview.recognition)
                    },
                    t!(overview.files_done, done = fmt::num(c.done), total = fmt::num(c.total)),
                    Some(c.done as f32 / c.total as f32),
                ),
                None => (t!(overview.idle), t!(overview.all_done).to_string(), None),
            },
            SyncPhase::Fetching if let Some(a) = &st.adding => (
                t!(local.title),
                t!(local.progress, done = fmt::num(a.done), total = fmt::num(a.total)),
                Some(a.done as f32 / a.total.max(1) as f32),
            ),
            SyncPhase::Fetching => (
                t!(overview.fetching),
                match st.current_source {
                    Some(Source::LOCAL_FOLDERS) => t!(local.looking).into(),
                    Some(src) => t!(
                        overview.posts_seen,
                        platform = src.platform().map_or("", |p| p.service().title),
                        feed = src.title(),
                        n = fmt::num(st.progress_done)
                    ),
                    None => t!(overview.fetching_note).into(),
                },
                None,
            ),
            SyncPhase::Downloading => (
                t!(overview.downloading),
                if sorts {
                    t!(
                        overview.downloaded_of,
                        done = fmt::num(st.progress_downloaded),
                        total = fmt::num(st.progress_total)
                    )
                } else {
                    t!(
                        overview.files_done,
                        done = fmt::num(st.progress_done),
                        total = fmt::num(st.progress_total)
                    )
                },
                Some(st.progress_done as f32 / st.progress_total.max(1) as f32),
            ),
            SyncPhase::Classifying => (
                t!(overview.sorting),
                t!(
                    overview.files_done,
                    done = fmt::num(st.progress_done),
                    total = fmt::num(st.progress_total)
                ),
                Some(st.progress_done as f32 / st.progress_total.max(1) as f32),
            ),
        },
    };
    // what the main bar counts is not repeated under it
    let shown = st.as_ref().and_then(eta::counted).map(|c| c.work);
    let left = s.eta.left(web_time::Instant::now()).map(fmt::left);
    let last = st
        .as_ref()
        .and_then(|s| s.last_sync)
        .map(fmt::when)
        .unwrap_or_else(|| t!(overview.never).into());
    let interval = s.settings.sync_interval_minutes;
    let next = match st.as_ref().and_then(|s| s.next_sync) {
        Some(t) => format!("{} · {}", fmt::when(t), fmt::interval(interval).to_lowercase()),
        None => t!(overview.by_button).into(),
    };
    let cls = &s.settings.classifier;
    let ai = s.settings.ai();
    let (ok, sort_text) = if !cls.enabled || ai == AiLevel::None {
        (false, t!(overview.sorting_off).to_string())
    } else if let Some(msg) = st
        .as_ref()
        .filter(|s| !s.classifier_ready)
        .and_then(|s| s.classifier_message.as_deref().map(retell))
    {
        (false, msg)
    } else {
        let device = st.as_ref().and_then(|s| s.classifier_device.clone()).filter(|_| cls.gpu);
        let mut t =
            if ai == AiLevel::Basic { t!(overview.sorting_basic) } else { t!(overview.sorting_on) }
                .to_string();
        let under = st.as_ref().filter(|s| s.sorting_total > 0 && shown != Some(Work::Analysis));
        if let Some(sorting) = under {
            t = t!(
                overview.analysing,
                done = fmt::num(sorting.sorting_done),
                total = fmt::num(sorting.sorting_total)
            );
        } else if let Some(d) = device.filter(|d| d != "CPU") {
            t.push_str(if s.compact { "\n" } else { " · " });
            t.push_str(&d);
        }
        (true, t)
    };
    let cancel = st.as_ref().filter(|s| s.sorting_total > 0 && s.sorting_cancellable).map(|s| {
        if s.sorting_cancelling {
            ui::sub(p, t!(common.stopping)).into_any_element()
        } else {
            ui::link(
                "cancel-sorting",
                p,
                t!(common.cancel),
                Shell::on(cx, |s, _, cx| s.send(Request::CancelSorting, cx)),
            )
            .flex_none()
            .into_any_element()
        }
    });
    let missing = |c| {
        st.as_ref().and_then(|s| s.components.as_ref()).is_some_and(|x| !x.installed.contains(&c))
    };
    let (text_ok, text_state) = if !cls.read_text || ai != AiLevel::Full {
        (false, t!(overview.reading_off).to_string())
    } else if missing(Component::Ocr) || missing(Component::Runtime) {
        (false, t!(overview.reading_needs).to_string())
    } else if let Some(s) =
        st.as_ref().filter(|s| s.reading_total > 0 && shown != Some(Work::Reading))
    {
        (
            true,
            t!(
                overview.reading,
                done = fmt::num(s.reading_done),
                total = fmt::num(s.reading_total)
            ),
        )
    } else {
        (true, t!(overview.reading_on).to_string())
    };

    let (cancel_above, cancel_below) =
        if shown == Some(Work::Analysis) { (cancel, None) } else { (None, cancel) };
    // a phone has no room for the time beside the count
    let (left_above, sorted_above, below) = if s.compact {
        (None, None, in_a_row(sorted.into_iter().chain(left)))
    } else {
        (left, sorted, None)
    };
    let share = frac.map(|f| {
        let percent = format!("{}%", (f * 100.).round() as u32);
        match left_above {
            Some(left) => format!("{left} · {percent}"),
            None => percent,
        }
    });

    ui::card(p)
        .px(px(20.))
        .py(px(18.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_y(px(4.))
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w_0()
                        .max_w_full()
                        .items_center()
                        .gap_x(px(10.))
                        .gap_y(px(4.))
                        .child(ui::tag(tag, p.accent_text, p.accent_soft))
                        .child(
                            div()
                                .min_w_0()
                                .max_w_full()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(line),
                        )
                        .children(sorted_above.map(|text| ui::sub(p, format!("· {text}")))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .children(share.map(|text| ui::sub(p, text)))
                        .children(cancel_above),
                ),
        )
        .child(ui::progress_ahead(
            p,
            frac.unwrap_or(if st.as_ref().is_some_and(|s| s.phase == SyncPhase::Idle) {
                1.0
            } else {
                0.0
            }),
            ahead,
        ))
        .children(below.map(|text| ui::sub(p, text)))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(32.))
                .gap_y(px(12.))
                .text_size(px(13.))
                .child(fact(p, t!(overview.last_sync), div().child(last)))
                .child(fact(p, t!(overview.next_sync), div().child(next)))
                .child(fact(
                    p,
                    t!(overview.auto_sorting),
                    checked(p, ok, sort_text).children(cancel_below),
                ))
                .child(fact(p, t!(overview.picture_text), checked(p, text_ok, text_state))),
        )
}

/// "Отсортировано 34 · осталось около 1 мин": the parts as one sentence.
fn in_a_row(parts: impl Iterator<Item = String>) -> Option<String> {
    let text = parts.map(|part| with_first(&part, char::to_lowercase)).collect::<Vec<_>>();
    (!text.is_empty()).then(|| with_first(&text.join(" · "), char::to_uppercase))
}

fn with_first<C: Iterator<Item = char>>(text: &str, change: impl Fn(char) -> C) -> String {
    let mut rest = text.chars();
    rest.next().into_iter().flat_map(change).chain(rest).collect()
}

/// A value with a check mark when all is well.
fn checked(p: &Palette, ok: bool, text: String) -> Div {
    div()
        .flex()
        .items_start()
        .min_w_0()
        .max_w_full()
        .gap(px(6.))
        .when(ok, |d| {
            d.child(div().flex_none().mt(px(2.)).child(ui::icon(IconName::Check, 14., p.ok)))
        })
        .child(div().min_w_0().whitespace_normal().child(text))
}

fn fact(p: &Palette, label: &str, value: Div) -> Div {
    div()
        .max_w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(ui::lbl(p, label.to_string()))
        .child(value.font_weight(FontWeight::MEDIUM))
}

fn kpis(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let st = s.stats.clone().unwrap_or_default();
    let week_start = (Local::now() - Duration::days(6)).format("%Y-%m-%d").to_string();
    let week: u64 = st.by_day.iter().filter(|d| d.key >= week_start).map(|d| d.files).sum();
    let own = st.by_platform.iter().any(|x| x.platform == Platform::LOCAL && x.files > 0);
    // the daemon's path may be Windows-style while the browser is not
    let folder = st
        .storage_root
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(t!(overview.downloads_folder))
        .to_string();
    let note = |t: String| div().text_size(px(12.)).text_color(p.muted).child(t);
    div()
        .flex()
        .flex_wrap()
        .gap(px(14.))
        .child(ui::kpi(
            p,
            t!(overview.total_files),
            fmt::num(st.total_files),
            note(t!(overview.week, n = fmt::num(week))),
        ))
        .child(ui::kpi(
            p,
            t!(common.size),
            fmt::bytes(st.total_bytes),
            note(if own {
                t!(overview.with_own).into()
            } else {
                t!(overview.in_folder, folder = folder)
            }),
        ))
        .child(ui::kpi(
            p,
            t!(overview.repeats),
            fmt::num(st.duplicates),
            note(t!(overview.repeats_note).into()),
        ))
        .child(ui::kpi(
            p,
            t!(common.failed_files),
            fmt::num(st.failed),
            if st.failed > 0 {
                ui::link(
                    "retry",
                    p,
                    t!(common.retry_files),
                    Shell::on(cx, |s, _, cx| s.send(Request::RetryFailed, cx)),
                )
                .text_size(px(12.))
                .into_any_element()
            } else {
                note(t!(common.nothing_failed).into()).into_any_element()
            },
        ))
}

fn recent(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let items: Vec<_> = s
        .recent
        .iter()
        .filter(|m| m.status == MediaStatus::Done || m.status == MediaStatus::Failed)
        .take(6)
        .cloned()
        .collect();
    let empty = items.is_empty();
    ui::card(p)
        .px(px(18.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .justify_between()
                .flex_wrap()
                .gap_x(px(10.))
                .gap_y(px(4.))
                .items_center()
                .child(ui::h2(t!(overview.recent)))
                .child(ui::link(
                    "all-files",
                    p,
                    t!(overview.open_library),
                    Shell::go(cx, Page::Library),
                )),
        )
        .when(empty, |d| d.child(ui::sub(p, t!(overview.empty))))
        .children(items.into_iter().enumerate().map(|(i, m)| {
            let name = m
                .path
                .as_deref()
                .and_then(|x| std::path::Path::new(x).file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("{}_{}_{}", m.platform.as_str(), m.author, m.post_id));
            // Prefer a line break before the post ID, keeping the suffix and extension together.
            let split = name.rfind(&format!("_{}_", m.post_id)).map_or(0, |i| i + 1);
            let (prefix, suffix) = name.split_at(split);
            let filename = div()
                .flex()
                .flex_wrap()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .when(!prefix.is_empty(), |d| d.child(div().max_w_full().child(prefix.to_owned())))
                .child(div().max_w_full().child(suffix.to_owned()));
            let when = m.downloaded_at.map(fmt::ago).unwrap_or_default();
            let thumb_bg = p.thumbs[i % p.thumbs.len()];
            let preview = m
                .path
                .as_deref()
                .filter(|_| m.status == MediaStatus::Done)
                .and_then(|_| s.backend.clone().preview(&m, crate::library::Thumb::Small, cx));
            let thumb = div()
                .size(px(40.))
                .flex_none()
                .rounded(px(6.))
                .bg(thumb_bg)
                .overflow_hidden()
                .when_some(preview, |d, path| {
                    d.child(img(path).size_full().object_fit(ObjectFit::Cover))
                });
            let badge = if m.status == MediaStatus::Failed {
                ui::tag(t!(overview.error_tag), p.danger, p.warn_bg)
            } else {
                ui::folder_pill(
                    p,
                    ui::folder_label(&s.settings.classifier.folders, m.category.as_deref()),
                )
            };
            let place = match &m.community {
                Some(c) => format!("{}{c}", m.platform.service().community_prefix),
                None => m.platform.title().to_string(),
            };
            let mut meta = match m.platform {
                Platform::LOCAL => format!("{place} · {}", m.author),
                _ => format!("{place} · {}", m.source.title()),
            };
            if !when.is_empty() {
                meta.push_str(&format!(" · {when}"));
            }
            let chips: Vec<_> = m
                .tags
                .iter()
                .filter(|t| t.kind == likes_core::model::TagKind::Character)
                .take(2)
                .chain(
                    m.tags.iter().filter(|t| t.kind == likes_core::model::TagKind::General).take(2),
                )
                .map(|t| ui::wrapping_tag_chip(p, t.kind, t.name.clone()))
                .collect();
            ui::row_divider(p).flex().items_start().gap(px(12.)).pt(px(10.)).child(thumb).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(filename)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .items_center()
                            .child(badge.max_w_full())
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w_full()
                                    .text_size(px(12.))
                                    .text_color(p.muted)
                                    .child(meta),
                            ),
                    )
                    .when(!chips.is_empty(), |d| {
                        d.child(div().flex().flex_wrap().gap(px(4.)).children(chips))
                    }),
            )
        }))
}

fn journal(s: &Shell, p: &Palette) -> Div {
    let today = Local::now().date_naive();
    ui::card(p)
        .px(px(18.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(ui::h2(t!(overview.journal)))
        .when(s.journal.is_empty(), |d| d.child(ui::sub(p, t!(overview.journal_empty))))
        .children(s.journal.iter().take(9).map(|l| {
            let (mark, color) = match l.level {
                LogLevel::Info => (t!(overview.level_ok), p.ok),
                LogLevel::Warn => ("!", p.warn),
                LogLevel::Error => ("×", p.danger),
            };
            let local = l.at.with_timezone(&Local);
            let time =
                if local.date_naive() == today { fmt::clock(l.at) } else { fmt::short_date(local) };
            let _ = Utc::now();
            ui::row_divider(p)
                .flex()
                .gap(px(10.))
                .text_size(px(13.))
                .py(px(6.))
                .child(div().w(px(44.)).flex_none().text_color(p.muted).child(time))
                .child(
                    div()
                        .w(px(18.))
                        .flex_none()
                        .font_weight(FontWeight::BOLD)
                        .text_color(color)
                        .child(mark),
                )
                .child(div().flex_1().min_w_0().child(l.text.clone()))
        }))
}
