//! The navigation on the left (approved mockup «Сворачивание боковой панели»): full, or
//! narrow with icons only. The app icon fades into the button that switches them.

use likes_core::t;
use std::time::Duration;

use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::fmt;
use crate::palette::Palette;
use crate::shell::{NAV, Shell};
use crate::ui;

const WIDE: f32 = 220.;
const NARROW: f32 = 64.;
const PAD_Y: f32 = 18.;
const GAP: f32 = 4.;
const HEAD: f32 = 52.;
const LOGO: f32 = 32.;
const ITEM: f32 = 36.;
const SIGN_OUT: f32 = 34.;
/// Taller than the status card ever is.
const STATUS_MAX: f32 = 110.;

/// What the cursor is over.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Spot {
    Logo,
    Nav(usize),
    Status,
    CancelSync,
    SignOut,
}

/// Critically damped, so nothing overshoots: about 200 ms for the width, 150 ms for a fade.
const SLIDE: SpringConfig = SpringConfig::new(841., 58., 1.);
const FADE: SpringConfig = SpringConfig::new(1444., 76., 1.);

fn mix(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

impl Shell {
    fn hover(
        cx: &mut Context<Self>,
        spot: Spot,
    ) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        cx.listener(move |s, over: &bool, _, cx| {
            // a finger leaves no cursor behind
            let next = match *over {
                true if !s.caps.touch => Some(spot),
                false if s.sidebar_hover == Some(spot) => None,
                _ => return,
            };
            s.sidebar_hover = next;
            cx.notify();
        })
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        self.backend.set_sidebar_collapsed(self.sidebar_collapsed);
        cx.notify();
    }

    /// The dot, the title and the note of the background service.
    fn service_state(&self, p: &Palette) -> (Hsla, &'static str, String) {
        if !self.connected {
            let note = if self.caps.local { t!(sidebar.starting) } else { t!(sidebar.waiting) };
            (p.warn, t!(sidebar.connecting), note.into())
        } else if self.status.as_ref().is_some_and(|s| s.sync_cancelling) {
            (p.warn, t!(overview.cancelling), t!(overview.cancelling_note).into())
        } else if self.is_busy() {
            (p.accent, t!(sidebar.syncing), t!(sidebar.in_background).into())
        } else {
            let next = self
                .status
                .as_ref()
                .and_then(|s| s.next_sync)
                .map(|t| t!(sidebar.next_sync, time = fmt::clock(t)))
                .unwrap_or_else(|| t!(sidebar.by_hand).into());
            (p.ok_dot, t!(sidebar.in_background), next)
        }
    }

    pub(crate) fn sidebar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *p;
        let current = self.nav_page();
        let (dot, title, note) = self.service_state(&p);
        let collapsed = self.sidebar_collapsed;

        let on_button = self.sidebar_hover == Some(Spot::Logo);
        let toggle_icon =
            if collapsed { IconName::PanelLeftOpen } else { IconName::PanelLeftClose };
        let layer =
            || div().absolute().top_0().left_0().size_full().flex().items_center().justify_center();
        let logo = div()
            .id("sidebar-toggle")
            .size(px(LOGO))
            .flex_none()
            .cursor_pointer()
            .on_hover(Self::hover(cx, Spot::Logo))
            .on_click(Self::on(cx, |s, _, cx| s.toggle_sidebar(cx)))
            .child(div().relative().size_full().with_spring(
                "sidebar-toggle-fade",
                SpringAnimation::new(FADE).to(if on_button { 1.0f32 } else { 0. }),
                move |d, t| {
                    let t = t.clamp(0., 1.);
                    d.child(layer().opacity(1. - t).child(ui::app_logo(LOGO))).child(
                        layer().opacity(t).rounded(px(8.)).bg(p.seg).child(ui::icon(
                            toggle_icon,
                            18.,
                            p.text,
                        )),
                    )
                },
            ));

        let nav: Vec<_> = NAV
            .into_iter()
            .enumerate()
            .map(|(i, (page, ic, label))| {
                let active = page == current;
                let fg = if active && p.ember {
                    p.accent_text
                } else if active {
                    p.text
                } else {
                    p.muted
                };
                let row = div()
                    .id(SharedString::from(format!("nav-{label}")))
                    .h(px(ITEM))
                    .flex_none()
                    .px(px(10.))
                    .rounded(px(p.nav_radius()))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .overflow_hidden()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .border_1()
                    .border_color(if active { p.border } else { transparent_black() })
                    .when(active, |d| d.bg(if p.ember { p.accent_soft } else { p.surf }))
                    .cursor_pointer()
                    .hover(|s| s.text_color(p.text))
                    .on_hover(Self::hover(cx, Spot::Nav(i)))
                    .on_click(Self::go(cx, page))
                    .child(ui::icon(ic, 18., fg).flex_none());
                (row, label)
            })
            .collect();
        let status_hover = Self::hover(cx, Spot::Status);
        let sign_out = (!self.caps.local).then(|| {
            div()
                .id("sign-out")
                .h(px(SIGN_OUT))
                .flex_none()
                .mt(px(GAP))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(10.))
                .overflow_hidden()
                .text_size(px(13.))
                .text_color(p.muted)
                .cursor_pointer()
                .hover(|s| s.text_color(p.text))
                .on_hover(Self::hover(cx, Spot::SignOut))
                .on_click(Self::on(cx, |s, _, cx| s.backend.clone().sign_out(cx)))
                .child(ui::icon(IconName::ArrowLeft, 16., p.muted).flex_none())
        });

        let cancel = self.is_busy().then(|| {
            let cancelling = self.status.as_ref().is_some_and(|s| s.sync_cancelling);
            let title =
                if cancelling { t!(overview.cancelling) } else { t!(sidebar.cancel_sync_short) };
            (
                div()
                    .id("sidebar-cancel-sync")
                    .flex_none()
                    .h(px(ITEM))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .overflow_hidden()
                    .px(px(10.))
                    .rounded(px(7.))
                    .text_color(p.danger)
                    .cursor_pointer()
                    .on_hover(Self::hover(cx, Spot::CancelSync))
                    .on_click(Self::on(cx, |s, _, cx| {
                        if s.is_busy() && !s.status.as_ref().is_some_and(|st| st.sync_cancelling) {
                            s.send(likes_core::protocol::Request::CancelSync, cx);
                        }
                    }))
                    .child(div().w(px(20.)).flex_none().child("■")),
                title,
            )
        });
        // one spring moves everything; the icons stay where they are
        div().flex_none().h_full().with_spring(
            "sidebar-width",
            SpringAnimation::new(SLIDE).to(if collapsed { 1.0f32 } else { 0. }),
            move |d, t| {
                let t = t.clamp(0., 1.);
                // gone by the middle of the way
                let words = (1. - 2. * t).max(0.);
                let label = |text: &'static str| {
                    div().flex_none().whitespace_nowrap().opacity(words).child(text)
                };
                d.w(px(mix(WIDE, NARROW, t)))
                    .overflow_hidden()
                    .bg(p.side)
                    .border_r_1()
                    .border_color(p.border)
                    .px(px(12.))
                    .py(px(PAD_Y))
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .child(
                        div()
                            .h(px(HEAD))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .pl(px(mix(10., 4., t)))
                            .pt(px(2.))
                            .pb(px(18.))
                            .child(logo)
                            .child(
                                label("Likes Sync")
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD),
                            ),
                    )
                    .children(nav.into_iter().map(|(row, text)| row.child(label(text.get()))))
                    .child(div().flex_1())
                    .children(cancel.map(|(d, title)| d.child(label(title))))
                    .child(
                        ui::card(&p)
                            .id("sidebar-status")
                            .flex_none()
                            .overflow_hidden()
                            .max_h(px(mix(STATUS_MAX, ITEM, t)))
                            .px(px(mix(12., 15., t)))
                            .py(px(mix(12., 6.5, t)))
                            .on_hover(status_hover)
                            .child(
                                div()
                                    .w(px(WIDE - 51.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(
                                                div()
                                                    .size(px(8.))
                                                    .flex_none()
                                                    .rounded_full()
                                                    .bg(dot),
                                            )
                                            .child(label(title)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(p.muted)
                                            .opacity(words)
                                            .child(note),
                                    ),
                            ),
                    )
                    .children(
                        sign_out
                            .map(|d| d.pl(px(mix(10., 11.5, t))).child(label(t!(common.sign_out)))),
                    )
            },
        )
    }

    /// The name of the icon under the cursor, to the right of the narrow sidebar.
    pub(crate) fn sidebar_tip(&self, p: &Palette) -> Option<impl IntoElement + use<>> {
        let spot = self.sidebar_hover.filter(|_| self.sidebar_collapsed)?;
        let lines: Vec<SharedString> = match spot {
            Spot::Logo => vec![t!(sidebar.expand).into()],
            Spot::Nav(i) => vec![NAV.get(i)?.2.get().into()],
            Spot::Status => {
                let (_, title, note) = self.service_state(p);
                vec![title.into(), note.into()]
            }
            Spot::CancelSync => vec![t!(overview.cancel_sync).into()],
            Spot::SignOut => vec![t!(common.sign_out).into()],
        };
        let sign_out = if self.caps.local { 0. } else { SIGN_OUT + 2. * GAP };
        let row = div().absolute().left(px(NARROW + 8.)).flex().items_center();
        let row = match spot {
            Spot::Logo => row.top(px(PAD_Y + 2.)).h(px(LOGO)),
            Spot::Nav(i) => row.top(px(PAD_Y + HEAD + GAP + i as f32 * (ITEM + GAP))).h(px(ITEM)),
            Spot::Status => row.bottom(px(PAD_Y + sign_out)).h(px(ITEM)),
            Spot::CancelSync => row.bottom(px(PAD_Y + sign_out + ITEM + GAP)).h(px(ITEM)),
            Spot::SignOut => row.bottom(px(PAD_Y)).h(px(SIGN_OUT)),
        };
        let tip = div()
            .flex_none()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(7.))
            .bg(p.text)
            .text_color(p.bg)
            .text_size(px(12.))
            .line_height(px(17.))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .children(lines);
        Some(row.child(tip.with_animation(
            SharedString::from(format!("sidebar-tip-{spot:?}")),
            // the sidebar has time to narrow before its own button gets a tip
            Animation::new(Duration::from_millis(350)),
            |d, t| d.opacity(((t - 0.65) / 0.35).max(0.)),
        )))
    }
}
