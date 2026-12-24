//! Schedule and downloads.

use gpui_kit::component::select::Select;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::i18n::Msg;
use likes_core::{msg, t};

use super::{SettingsPage, field, section};
use crate::palette::Palette;

pub(super) const INTERVALS: [(u32, Msg); 7] = [
    (30, msg!(schedule.every_30_min)),
    (60, msg!(schedule.every_hour)),
    (180, msg!(schedule.every_3_h)),
    (360, msg!(schedule.every_6_h)),
    (720, msg!(schedule.every_12_h)),
    (1440, msg!(schedule.daily)),
    (0, msg!(schedule.by_hand)),
];
pub(super) const INITIAL: [(u32, Msg); 5] = [
    (100, msg!(schedule.last_100)),
    (500, msg!(schedule.last_500)),
    (2000, msg!(schedule.last_2000)),
    (5000, msg!(schedule.last_5000)),
    (0, msg!(schedule.all_posts)),
];
pub(super) const PARALLEL: [u32; 8] = [1, 2, 3, 4, 6, 8, 12, 16];
pub(super) const DELAYS: [(u32, Msg); 6] = [
    (0, msg!(schedule.no_pause)),
    (500, msg!(schedule.pause_half)),
    (1000, msg!(schedule.pause_1)),
    (2000, msg!(schedule.pause_2)),
    (5000, msg!(schedule.pause_5)),
    (10_000, msg!(schedule.pause_10)),
];

/// Closest listed pause, so a value typed into settings.toml still shows something sensible.
pub(super) fn delay_index(ms: u32) -> usize {
    DELAYS.iter().enumerate().min_by_key(|(_, d)| d.0.abs_diff(ms)).map(|(i, _)| i).unwrap_or(0)
}

impl SettingsPage {
    pub(super) fn sync_section(&self, p: &Palette, compact: bool) -> Div {
        section(p, t!(schedule.title))
            .child(
                div()
                    .flex()
                    .when(compact, |d| d.flex_col())
                    .gap(px(12.))
                    .child(
                        field(p, t!(schedule.how_often), Select::new(&self.interval))
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(
                        field(p, t!(schedule.parallel), Select::new(&self.parallel))
                            .flex_1()
                            .min_w_0(),
                    ),
            )
            .child(
                field(p, t!(schedule.pause), Select::new(&self.delay)).child(
                    div().text_size(px(12.)).text_color(p.muted).child(t!(schedule.pause_note)),
                ),
            )
            .child(field(p, t!(schedule.first_sync), Select::new(&self.initial)))
    }
}
