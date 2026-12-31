//! New versions of the program: what is known and how often to look.

use gpui_kit::component::select::Select;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::i18n::Msg;
use likes_core::{msg, t};

use super::{SettingsPage, field};
use crate::palette::Palette;
use crate::ui;

pub(super) const PERIODS: [(u32, Msg); 4] = [
    (12, msg!(updates.half_day)),
    (24, msg!(updates.day)),
    (72, msg!(updates.three_days)),
    (168, msg!(updates.week)),
];

/// Closest listed period, for one typed into settings.toml.
pub(super) fn period_index(hours: u32) -> usize {
    (0..PERIODS.len()).min_by_key(|i| PERIODS[*i].0.abs_diff(hours)).unwrap_or(0)
}

impl SettingsPage {
    pub(super) fn updates_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let shell = self.shell.upgrade();
        let status = shell.as_ref().and_then(|s| s.read(cx).status.as_ref());
        let version = status.map(|st| t!(updates.version, version = st.version));
        let checks = self.draft.updates.check;
        ui::card(p)
            .px(px(18.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::h2(t!(updates.title)))
                    .children(version.map(|v| ui::sub(p, v).text_size(px(12.)))),
            )
            .children(
                // what is saved decides, not what is being edited
                status.map(|st| {
                    let checks = self.server.updates.check;
                    crate::updates::state(p, &st.updates, &st.version, checks, &self.shell)
                }),
            )
            .child(
                ui::row_divider(p)
                    .pt(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(Switch::new("updates").checked(checks).on_click(cx.listener(
                                |this, v: &bool, _, cx| {
                                    this.draft.updates.check = *v;
                                    cx.notify();
                                },
                            )))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t!(updates.check_by_itself)),
                            ),
                    )
                    .when(checks, |d| {
                        d.child(field(
                            p,
                            t!(updates.period),
                            div().w_full().max_w(px(200.)).child(Select::new(&self.period)),
                        ))
                    }),
            )
    }
}
