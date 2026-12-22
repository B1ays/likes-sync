//! Component controls shared by the desktop and browser.
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::model::{Component, ComponentStatus, DaemonStatus};
use likes_core::protocol::{Request, Response};

use crate::fmt;
use crate::palette::Palette;
use crate::shell::Shell;
use crate::ui::{self, Kind};

fn title(c: Component) -> &'static str {
    match c {
        Component::Clip => "CLIP ViT-B/32",
        Component::Tagger => "WD ViT Tagger v3",
        Component::Runtime => "ONNX Runtime",
        Component::DirectMl => "DirectML",
    }
}

fn description(c: Component) -> &'static str {
    match c {
        Component::Clip => "Модели текста и изображений, токенизатор",
        Component::Tagger => "Распознавание тегов и персонажей, словарь",
        Component::Runtime => "Запуск моделей на процессоре",
        Component::DirectMl => "Ускорение на видеокарте в Windows: DirectML и CLIP fp16",
    }
}

// Approximate transfer for a complete group. Partial installations download less.
fn size_mb(c: Component) -> u32 {
    match c {
        Component::Clip => 156,
        Component::Tagger => 379,
        Component::Runtime => 10,
        Component::DirectMl => 520,
    }
}

impl Shell {
    pub(crate) fn set_status(&mut self, status: DaemonStatus, cx: &mut Context<Self>) {
        let old = self.status.as_ref().and_then(|s| s.components.as_ref());
        if let Some(state) = &status.components {
            let needs_files = state.missing().next().is_some();
            if old.is_none() || state.gpu_required && old.is_some_and(|o| !o.gpu_required) {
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
        .child(ui::h2(format!("Загрузка · {}", title(d.component))))
        .child(ui::sub(p, d.file.clone()));
    if let Some(total) = d.total.filter(|&n| n > 0) {
        let fraction = d.done as f32 / total as f32;
        block = block.child(ui::progress(p, fraction)).child(ui::lbl(
            p,
            format!("{} из {} · {:.0}%", fmt::bytes(d.done), fmt::bytes(total), fraction * 100.),
        ));
    } else if d.done > 0 {
        block = block.child(ui::lbl(p, format!("Получено {}", fmt::bytes(d.done))));
    }
    Some(block)
}

pub fn settings(p: &Palette, shell: WeakEntity<Shell>, windows: bool, cx: &App) -> Div {
    let mut card = ui::card(p)
        .px(px(18.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(ui::h2("Компоненты"));
    let Some(state) = shell.upgrade().and_then(|s| s.read(cx).status.as_ref()?.components.clone()) else {
        return card.child(ui::sub(p, "Нет данных от службы"));
    };
    let busy = state.download.is_some();
    for c in Component::ALL {
        if c == Component::DirectMl && !windows {
            continue;
        }
        let installed = state.installed.contains(&c);
        let active = state.download.as_ref().is_some_and(|d| d.component == c);
        let (label, color) = if installed {
            ("Установлено", p.ok)
        } else if active {
            ("Загрузка…", p.accent_text)
        } else if c == Component::DirectMl && !state.gpu_required {
            ("Не установлено · по желанию", p.muted)
        } else {
            ("Не установлено", p.warn)
        };
        let row = ui::row_divider(p)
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
                    .child(div().font_weight(FontWeight::MEDIUM).child(title(c)))
                    .child(div().text_size(px(12.)).text_color(color).child(label)),
            )
            .child(ui::sub(p, description(c)))
            .when(!installed && !busy, |row| {
                row.child(div().flex().child(ui::link(
                    ("component", c as usize),
                    p,
                    format!("Скачать · ≈ {} МБ", size_mb(c)),
                    action(shell.clone(), Some(c)),
                )))
            });
        card = card.child(row);
    }
    card.children(progress(p, &state))
        .when_some(state.error.clone(), |d, error| d.child(ui::sub(p, error).text_color(p.danger)))
        .when(!busy && state.missing().count() > 1, |d| {
            d.child(div().flex().child(ui::button(
                "install-required",
                p,
                Kind::Primary,
                None,
                "Скачать необходимые",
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
    let purpose = if state.missing().all(|c| c == Component::DirectMl) {
        "Для ускорения на видеокарте"
    } else {
        "Для анализа изображений"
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
        .child(ui::h2(if busy {
            "Установка компонентов"
        } else {
            "Нужны компоненты"
        }));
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
                    format!("{purpose} нужно скачать {names}. Полный комплект — около {size_mb} МБ. Уже имеющиеся файлы будут пропущены."),
                ))
                .child(ui::sub(p, "Скачать позже можно в разделе «Настройки → Компоненты».").mt(px(6.)))
                .when_some(state.error.clone(), |d, e| d.child(ui::sub(p, e).text_color(p.danger).mt(px(6.)))),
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
            if busy { "В фоне" } else { "Позже" },
            hide,
        ))
        .when(!busy, |d| {
            d.child(ui::button(
                "components-start",
                p,
                Kind::Primary,
                None,
                if state.error.is_some() { "Повторить" } else { "Скачать" },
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
