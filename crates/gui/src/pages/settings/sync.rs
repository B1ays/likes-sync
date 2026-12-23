//! Schedule and downloads.

use gpui_kit::component::select::Select;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::palette::Palette;
use super::{SettingsPage, field, section};

pub(super) const INTERVALS: [(u32, &str); 7] = [
    (30, "Каждые 30 мин"),
    (60, "Каждый час"),
    (180, "Каждые 3 ч"),
    (360, "Каждые 6 ч"),
    (720, "Каждые 12 ч"),
    (1440, "Раз в день"),
    (0, "Только вручную"),
];
pub(super) const INITIAL: [(u32, &str); 5] = [
    (100, "Последние 100 постов"),
    (500, "Последние 500 постов"),
    (2000, "Последние 2000 постов"),
    (5000, "Последние 5000 постов"),
    (0, "Все посты"),
];
pub(super) const PARALLEL: [u32; 8] = [1, 2, 3, 4, 6, 8, 12, 16];
pub(super) const DELAYS: [(u32, &str); 6] = [(0, "Без паузы"), (500, "0,5 с"), (1000, "1 с"), (2000, "2 с"), (5000, "5 с"), (10_000, "10 с")];

/// Closest listed pause, so a value typed into settings.toml still shows something sensible.
pub(super) fn delay_index(ms: u32) -> usize {
    DELAYS.iter().enumerate().min_by_key(|(_, d)| d.0.abs_diff(ms)).map(|(i, _)| i).unwrap_or(0)
}

impl SettingsPage {
    pub(super) fn sync_section(&self, p: &Palette, compact: bool) -> Div {
        section(p, "Синхронизация")
            .child(
                div()
                    .flex()
                    .when(compact, |d| d.flex_col())
                    .gap(px(12.))
                    .child(field(p, "Как часто", Select::new(&self.interval)).flex_1().min_w_0())
                    .child(field(p, "Одновременных загрузок", Select::new(&self.parallel)).flex_1().min_w_0()),
            )
            .child(
                field(p, "Пауза между загрузками", Select::new(&self.delay))
                    .child(div().text_size(px(12.)).text_color(p.muted).child("Ждать перед каждым файлом. Помогает, если сервис ограничивает частоту запросов")),
            )
            .child(field(p, "При первой синхронизации из каждой ленты", Select::new(&self.initial)))
    }
}
