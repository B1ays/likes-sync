use chrono::{Duration, Local, Utc};
use gpui_kit::component::IconName;
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use likes_core::model::{MediaStatus, SyncPhase};
use likes_core::protocol::{LogLevel, Request};

use crate::fmt;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::ui::{self, Kind};

pub fn render(s: &mut Shell, p: &Palette, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let busy = s.is_busy();
    let mut actions = Vec::new();
    if s.caps.local {
        actions.push(
            ui::button("open-folder", p, Kind::Normal, Some(IconName::FolderOpen), "Открыть папку", Shell::on(cx, |s, _, _| s.open_storage()))
                .into_any_element(),
        );
    }
    actions.push(
        ui::button(
            "sync-now",
            p,
            Kind::Primary,
            Some(IconName::RefreshCw),
            if busy { "Идёт синхронизация…" } else { "Синхронизировать сейчас" },
            Shell::on(cx, move |s, _, cx| {
                if !s.is_busy() {
                    s.send(Request::SyncNow, cx);
                }
            }),
        )
        .into_any_element(),
    );

    super::frame_for(s.compact)
        .child(super::header(p, "Обзор", "Состояние синхронизации и последние загрузки", actions))
        .children(s.status.as_ref().and_then(|st| st.components.as_ref()).and_then(|state| {
            let block = crate::components::progress(p, state).or_else(|| {
                state.error.as_ref().map(|message| ui::sub(p, message.clone()).text_color(p.danger))
            })?;
            Some(ui::card(p).p(px(16.)).flex().flex_col().gap(px(8.)).child(block)
                .child(div().flex().child(ui::link("components-settings", p, "Компоненты в настройках", Shell::go(cx, Page::Settings)))))
        }))
        .child(status_card(s, p))
        .child(kpis(s, p, cx))
        .child(
            super::columns(s.compact)
                .items_stretch()
                .flex_1()
                .child(recent(s, p, cx).flex_grow(1.25).flex_shrink(1.).flex_basis(relative(0.)).min_w_0())
                .child(journal(s, p).flex_1().min_w_0()),
        )
}

fn status_card(s: &Shell, p: &Palette) -> Div {
    let st = s.status.clone();
    let (tag, line, frac) = match &st {
        None => ("Нет связи", "Подключаемся к фоновой службе…".to_string(), None),
        Some(st) => match st.phase {
            SyncPhase::Idle => ("Ожидание", "Всё загружено".to_string(), None),
            SyncPhase::Fetching => (
                "Получение постов",
                match st.current_source {
                    Some(src) => format!("{} · {}: просмотрено {} постов", src.platform().title(), src.title(), fmt::num(st.progress_done)),
                    None => "Получаем список постов…".into(),
                },
                None,
            ),
            SyncPhase::Downloading => (
                "Загрузка",
                format!("{} из {} файлов", fmt::num(st.progress_done), fmt::num(st.progress_total)),
                Some(st.progress_done as f32 / st.progress_total.max(1) as f32),
            ),
            SyncPhase::Classifying => (
                "Сортировка",
                format!("{} из {} файлов", fmt::num(st.progress_done), fmt::num(st.progress_total)),
                Some(st.progress_done as f32 / st.progress_total.max(1) as f32),
            ),
        },
    };
    let last = st.as_ref().and_then(|s| s.last_sync).map(fmt::when).unwrap_or_else(|| "Ещё не было".into());
    let interval = s.settings.sync_interval_minutes;
    let next = match st.as_ref().and_then(|s| s.next_sync) {
        Some(t) => format!("{} · {}", fmt::when(t), fmt::interval(interval).to_lowercase()),
        None => "По кнопке".into(),
    };
    let cls = &s.settings.classifier;
    let (ok, sort_text) = if !cls.enabled {
        (false, "Выключена".to_string())
    } else if let Some(msg) = st.as_ref().filter(|s| !s.classifier_ready).and_then(|s| s.classifier_message.clone()) {
        (false, msg)
    } else {
        let device = st.as_ref().and_then(|s| s.classifier_device.clone()).filter(|_| cls.gpu);
        let mut t = "Включена · теги и 6 папок".to_string();
        if let Some(sorting) = st.as_ref().filter(|s| s.sorting_total > 0) {
            t = format!("Разбор файлов: {} из {}", fmt::num(sorting.sorting_done), fmt::num(sorting.sorting_total));
        } else if let Some(d) = device.filter(|d| d != "Процессор") {
            t.push_str(if s.compact { "\n" } else { " · " });
            t.push_str(&d);
        }
        (true, t)
    };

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
                        .child(div().min_w_0().max_w_full().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(line)),
                )
                .when_some(frac, |d, f| d.child(ui::sub(p, format!("{}%", (f * 100.).round() as u32)))),
        )
        .child(ui::progress(p, frac.unwrap_or(if st.as_ref().is_some_and(|s| s.phase == SyncPhase::Idle) { 1.0 } else { 0.0 })))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(32.))
                .gap_y(px(12.))
                .text_size(px(13.))
                .child(fact(p, "Последняя синхронизация", div().child(last)))
                .child(fact(p, "Следующая", div().child(next)))
                .child(fact(
                    p,
                    "Автосортировка",
                    div()
                        .flex()
                        .items_start()
                        .min_w_0()
                        .max_w_full()
                        .gap(px(6.))
                        .when(ok, |d| d.child(div().flex_none().mt(px(2.)).child(ui::icon(IconName::Check, 14., p.ok))))
                        .child(div().min_w_0().whitespace_normal().child(sort_text)),
                )),
        )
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
    // the daemon's path may be Windows-style while the browser is not
    let folder = st
        .storage_root
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or("загрузок")
        .to_string();
    let note = |t: String| div().text_size(px(12.)).text_color(p.muted).child(t);
    div()
        .flex()
        .flex_wrap()
        .gap(px(14.))
        .child(ui::kpi(p, "Всего файлов", fmt::num(st.total_files), note(format!("+{} за 7 дней", fmt::num(week)))))
        .child(ui::kpi(p, "Объём", fmt::bytes(st.total_bytes), note(format!("в папке {folder}"))))
        .child(ui::kpi(p, "Повторы", fmt::num(st.duplicates), note("не сохранялись второй раз".into())))
        .child(ui::kpi(
            p,
            "Не загрузились",
            fmt::num(st.failed),
            if st.failed > 0 {
                ui::link("retry", p, "Повторить", Shell::on(cx, |s, _, cx| s.send(Request::RetryFailed, cx)))
                    .text_size(px(12.))
                    .into_any_element()
            } else {
                note("всё загружено".into()).into_any_element()
            },
        ))
}

fn recent(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Div {
    let items: Vec<_> = s.recent.iter().filter(|m| m.status == MediaStatus::Done || m.status == MediaStatus::Failed).take(6).cloned().collect();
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
                .child(ui::h2("Последние загрузки"))
                .child(ui::link("all-files", p, "Открыть библиотеку", Shell::go(cx, Page::Library))),
        )
        .when(empty, |d| d.child(ui::sub(p, "Пока ничего не загружено. Подключите аккаунт и запустите синхронизацию.")))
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
            let preview = m.path.as_deref().filter(|_| m.status == MediaStatus::Done).and_then(|_| s.backend.clone().preview(&m, crate::library::Thumb::Small, cx));
            let thumb = div()
                .size(px(40.))
                .flex_none()
                .rounded(px(6.))
                .bg(thumb_bg)
                .overflow_hidden()
                .when_some(preview, |d, path| d.child(img(path).size_full().object_fit(ObjectFit::Cover)));
            let badge = if m.status == MediaStatus::Failed {
                ui::tag("ошибка", p.danger, p.warn_bg)
            } else {
                ui::folder_pill(p, ui::folder_label(&s.settings.classifier.folders, m.category.as_deref()))
            };
            let place = match &m.community {
                Some(c) => format!("r/{c}"),
                None => m.platform.title().to_string(),
            };
            let mut meta = format!("{place} · {}", m.source.title());
            if !when.is_empty() {
                meta.push_str(&format!(" · {when}"));
            }
            let chips: Vec<_> = m
                .tags
                .iter()
                .filter(|t| t.kind == likes_core::model::TagKind::Character)
                .take(2)
                .chain(m.tags.iter().filter(|t| t.kind == likes_core::model::TagKind::General).take(2))
                .map(|t| ui::wrapping_tag_chip(p, t.kind, t.name.clone()))
                .collect();
            ui::row_divider(p)
                .flex()
                .items_start()
                .gap(px(12.))
                .pt(px(10.))
                .child(thumb)
                .child(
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
                                .child(div().min_w_0().max_w_full().text_size(px(12.)).text_color(p.muted).child(meta)),
                        )
                        .when(!chips.is_empty(), |d| d.child(div().flex().flex_wrap().gap(px(4.)).children(chips))),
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
        .child(ui::h2("Журнал"))
        .when(s.journal.is_empty(), |d| d.child(ui::sub(p, "Записей пока нет")))
        .children(s.journal.iter().take(9).map(|l| {
            let (mark, color) = match l.level {
                LogLevel::Info => ("ок", p.ok),
                LogLevel::Warn => ("!", p.warn),
                LogLevel::Error => ("×", p.danger),
            };
            let local = l.at.with_timezone(&Local);
            let time = if local.date_naive() == today { fmt::clock(l.at) } else { fmt::short_date(local) };
            let _ = Utc::now();
            ui::row_divider(p)
                .flex()
                .gap(px(10.))
                .text_size(px(13.))
                .py(px(6.))
                .child(div().w(px(44.)).flex_none().text_color(p.muted).child(time))
                .child(div().w(px(18.)).flex_none().font_weight(FontWeight::BOLD).text_color(color).child(mark))
                .child(div().flex_1().min_w_0().child(l.text.clone()))
        }))
}
