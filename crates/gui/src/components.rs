//! Component controls shared by the desktop and browser.
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::i18n::retell;
use likes_core::model::{AiLevel, Card, Component, ComponentStatus, DaemonStatus};
use likes_core::protocol::{Request, Response};
use likes_core::t;

use crate::fmt;
use crate::palette::Palette;
use crate::shell::Shell;
use crate::ui::{self, Kind};

pub(crate) fn title(c: Component) -> &'static str {
    match c {
        Component::Siglip => "SigLIP 2 B/16",
        Component::Folders => t!(components.folders_name),
        Component::SiglipText => t!(components.siglip_text_name),
        Component::Tagger => "WD ViT Tagger v3",
        Component::Ocr => "PP-OCRv6",
        Component::Runtime => "ONNX Runtime",
        Component::DirectMl => "DirectML",
        Component::TensorRt => "NVIDIA TensorRT RTX",
        Component::Pixai => "PixAI Tagger v1.0",
    }
}

fn description(c: Component, level: AiLevel) -> &'static str {
    match c {
        // similar pictures are found by the tagger's features too
        Component::Siglip if level == AiLevel::Basic => t!(components.siglip_basic),
        Component::Siglip => t!(components.siglip),
        Component::Folders => t!(components.folders),
        Component::SiglipText => t!(components.siglip_text),
        Component::Tagger => t!(components.tagger),
        Component::Ocr => t!(components.ocr),
        Component::Runtime => t!(components.runtime),
        Component::DirectMl => t!(components.directml),
        Component::TensorRt => t!(components.tensorrt),
        Component::Pixai => t!(components.pixai),
    }
}

// Approximate transfer for a complete group. Partial installations download less.
pub(crate) fn size_mb(c: Component) -> u32 {
    match c {
        Component::Siglip => 64,
        // comes with the program
        Component::Folders => 0,
        Component::SiglipText => 480,
        Component::Tagger => 379,
        Component::Ocr => 147,
        Component::Runtime => 10,
        Component::DirectMl => 403,
        Component::TensorRt => 105,
        Component::Pixai => 983,
    }
}

/// Used only on the graphics card.
fn for_card(c: Component) -> bool {
    matches!(c, Component::DirectMl | Component::TensorRt | Component::Pixai)
}

impl Shell {
    /// What the graphics card is good for.
    pub(crate) fn graphics_card(&self) -> Card {
        let components = self.status.as_ref().and_then(|s| s.components.as_ref());
        components.map(ComponentStatus::card).unwrap_or_default()
    }

    pub(crate) fn set_status(&mut self, status: DaemonStatus, cx: &mut Context<Self>) {
        let old = self.status.as_ref().and_then(|s| s.components.as_ref());
        if let Some(state) = &status.components {
            let needs_files = state.missing().next().is_some();
            // asks at the start only: a change of the settings downloads by itself
            if old.is_none() {
                self.component_dialog = needs_files;
            } else if !needs_files && state.download.is_none() && state.error.is_none() {
                self.component_dialog = false;
            }
        }
        if old != status.components.as_ref()
            && let Some(page) = &self.settings_page
        {
            page.update(cx, |_, cx| cx.notify());
        }
        self.eta.observe(&status, web_time::Instant::now());
        self.status = Some(status);
    }

    fn install(&mut self, component: Option<Component>, cx: &mut Context<Self>) {
        self.try_request(Request::DownloadComponents { component }, cx, |s, result, cx| {
            if let Err(message) = result {
                if let Some(state) = s.status.as_mut().and_then(|st| st.components.as_mut()) {
                    state.error = Some(message);
                }
                if let Some(page) = &s.settings_page {
                    page.update(cx, |_, cx| cx.notify());
                }
            } else {
                s.refresh_components(cx);
            }
        });
    }

    pub(crate) fn refresh_components(&mut self, cx: &mut Context<Self>) {
        self.request(Request::Status, cx, |s, response, cx| {
            if let Response::Status(status) = response {
                s.set_status(status, cx);
            }
        });
    }
}

fn action(shell: WeakEntity<Shell>, component: Option<Component>) -> ui::Handler {
    Box::new(move |_, _, cx| {
        let _ = shell.update(cx, |s, cx| s.install(component, cx));
    })
}

pub fn progress(p: &Palette, state: &ComponentStatus) -> Option<Div> {
    let d = state.download.as_ref()?;
    let mut block = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .min_w_0()
        .child(ui::h2(t!(components.downloading, name = title(d.component))))
        .child(ui::sub(p, d.file.clone()));
    if let Some(total) = d.total.filter(|&n| n > 0) {
        let fraction = d.done as f32 / total as f32;
        block = block.child(ui::progress(p, fraction)).child(ui::lbl(
            p,
            t!(
                components.progress,
                done = fmt::bytes(d.done),
                total = fmt::bytes(total),
                percent = format_args!("{:.0}", fraction * 100.)
            ),
        ));
    } else if d.done > 0 {
        block = block.child(ui::lbl(p, t!(components.received, size = fmt::bytes(d.done))));
    }
    Some(block)
}

/// A row of the list: the name, what it takes on the disk, its state and what it is for.
fn entry(p: &Palette, name: &str, size: u64, state: &str, color: Hsla, note: &str) -> Div {
    let small = || div().text_size(px(12.));
    ui::row_divider(p)
        .pt(px(10.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap(px(6.))
                .child(div().font_weight(FontWeight::MEDIUM).child(name.to_string()))
                .child(
                    div()
                        .flex()
                        .when(size > 0, |d| {
                            let size = format!("{} ·\u{a0}", fmt::bytes(size));
                            d.child(small().text_color(p.muted).child(size))
                        })
                        .child(small().text_color(color).child(state.to_string())),
                ),
        )
        .child(ui::sub(p, note.to_string()))
}

/// The components the chosen AI features use; the graphics card's ones are optional.
pub fn settings(
    p: &Palette,
    shell: WeakEntity<Shell>,
    level: AiLevel,
    windows: bool,
    cx: &App,
) -> Div {
    let mut card = ui::card(p).px(px(18.)).py(px(16.)).flex().flex_col().gap(px(12.));
    let Some(state) = shell.upgrade().and_then(|s| s.read(cx).status.as_ref()?.components.clone())
    else {
        return card.child(ui::h2(t!(components.title))).child(ui::sub(p, t!(components.no_data)));
    };
    let total = state.total_size();
    card = card.child(
        div()
            .flex()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap(px(6.))
            .child(ui::h2(t!(components.title)))
            .when(total > 0, |d| {
                let text = t!(components.total_size, size = fmt::bytes(total));
                d.child(div().text_size(px(12.)).text_color(p.muted).child(text))
            }),
    );
    let busy = state.download.is_some();
    let mut shown = level.components(windows.then(|| state.card()));
    if level == AiLevel::Full {
        shown.push(Component::SiglipText);
    }
    let row = |c: Component| {
        let installed = state.installed.contains(&c);
        let active = state.download.as_ref().is_some_and(|d| d.component == c);
        let lost = c == Component::Folders && !installed;
        let (label, color) = if installed {
            (t!(components.installed), p.ok)
        } else if lost {
            (t!(components.file_lost), p.danger)
        } else if active {
            (t!(components.loading), p.accent_text)
        } else if c == Component::SiglipText || for_card(c) && !state.gpu_required {
            (t!(components.optional), p.muted)
        } else {
            (t!(components.not_installed), p.warn)
        };
        let size = state.sizes.get(&c).copied().unwrap_or_default();
        let note = if lost { t!(components.folders_lost) } else { description(c, level) };
        entry(p, title(c), size, label, color, note).when(!installed && !lost && !busy, |row| {
            row.child(div().flex().child(ui::link(
                ("component", c as usize),
                p,
                t!(components.download_size, size = size_mb(c)),
                action(shell.clone(), Some(c)),
            )))
        })
    };
    // nothing to download here, so there is a row only when they are made
    let mut prepared =
        (state.prepared_size > 0 && shown.contains(&Component::TensorRt)).then(|| {
            let (name, note) = (t!(components.prepared), t!(components.prepared_note));
            entry(p, name, state.prepared_size, t!(components.ready), p.ok, note)
        });
    for (title, runtime) in [(t!(components.models), false), (t!(components.runtimes), true)] {
        let mut rows = Component::ALL
            .into_iter()
            .filter(|c| shown.contains(c) && c.is_runtime() == runtime)
            .flat_map(|c| {
                let made = if c == Component::Pixai { prepared.take() } else { None };
                std::iter::once(row(c)).chain(made)
            })
            .peekable();
        if rows.peek().is_some() {
            card = card.child(
                div()
                    .when(runtime, |d| d.mt(px(10.)))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(ui::lbl(p, title))
                    .children(rows),
            );
        }
    }
    card.children(progress(p, &state))
        .when_some(state.error.clone(), |d, error| {
            d.child(ui::sub(p, retell(&error)).text_color(p.danger))
        })
        .when(!busy && state.missing().count() > 1, |d| {
            d.child(div().flex().child(ui::button(
                "install-required",
                p,
                Kind::Primary,
                None,
                t!(components.download_needed),
                action(shell, None),
            )))
        })
}

pub fn dialog(s: &Shell, p: &Palette, cx: &mut Context<Shell>) -> Option<Div> {
    if !s.component_dialog {
        return None;
    }
    let state = s.status.as_ref()?.components.as_ref()?;
    let busy = state.download.is_some();
    let names = state.missing().map(title).collect::<Vec<_>>().join(", ");
    let purpose = if state.missing().all(for_card) {
        t!(components.for_gpu)
    } else {
        t!(components.for_analysis)
    };
    let size_mb: u32 = state.missing().map(size_mb).sum();
    let mut card = ui::card(p)
        .w_full()
        .max_w(px(460.))
        .max_h_full()
        .p(px(18.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(ui::h2(if busy { t!(components.installing) } else { t!(components.needed) }));
    if let Some(block) = progress(p, state) {
        card = card.child(block);
    } else {
        card = card.child(
            div()
                .id("component-details")
                .min_h_0()
                .overflow_y_scroll()
                .child(ui::sub(
                    p,
                    t!(components.explain, purpose = purpose, names = names, size_mb = size_mb),
                ))
                .child(ui::sub(p, t!(components.later_hint)).mt(px(6.)))
                .when_some(state.error.clone(), |d, e| {
                    d.child(ui::sub(p, retell(&e)).text_color(p.danger).mt(px(6.)))
                }),
        );
    }
    let hide = Shell::on(cx, |s, _, _| s.component_dialog = false);
    let actions = div()
        .flex_none()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(8.))
        .child(ui::button(
            "components-later",
            p,
            Kind::Normal,
            None,
            if busy { t!(components.in_background) } else { t!(components.later) },
            hide,
        ))
        .when(!busy, |d| {
            d.child(ui::button(
                "components-start",
                p,
                Kind::Primary,
                None,
                if state.error.is_some() { t!(common.retry) } else { t!(common.download) },
                action(cx.entity().downgrade(), None),
            ))
        });
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .bg(hsla(0., 0., 0., 0.55))
            .p(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .child(card.child(actions)),
    )
}
