//! Theme, viewer, download folder and autostart.

use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::{ThemeChoice, ViewerChoice};

use crate::palette::Palette;
use crate::ui::{self, Kind};
use super::{SettingsPage, field, section};

impl SettingsPage {
    pub(super) fn appearance_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let theme_item = |label: &str, choice: ThemeChoice, cx: &mut Context<Self>| -> (SharedString, bool, ui::Handler) {
            let shell = self.shell.clone();
            (
                label.to_string().into(),
                self.draft.theme == choice,
                Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.draft.theme = choice;
                    this.server.theme = choice;
                    let _ = shell.update(cx, |s, cx| s.set_theme(choice, window, cx));
                    cx.notify();
                })),
            )
        };
        let theme_items = vec![
            theme_item("Системная", ThemeChoice::System, cx),
            theme_item("Тёмная", ThemeChoice::Dark, cx),
            theme_item("Светлая", ThemeChoice::Light, cx),
        ];
        section(p, "Оформление")
            .gap(px(12.))
            .child(field(p, "Тема", div().w_full().max_w(px(330.)).child(ui::segmented(p, "theme", theme_items))))
    }

    pub(super) fn viewing_section(&self, p: &Palette, compact: bool, cx: &mut Context<Self>) -> Div {
        let viewer_item = |label: &str, choice: ViewerChoice, cx: &mut Context<Self>| -> (SharedString, bool, ui::Handler) {
            (
                label.to_string().into(),
                self.draft.viewer == choice,
                Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.draft.viewer = choice;
                    cx.notify();
                })),
            )
        };
        let viewer_items = vec![
            viewer_item(if compact { "Встроенный" } else { "Встроенный просмотрщик" }, ViewerChoice::Builtin, cx),
            viewer_item(if compact && !self.caps.local { "Новая вкладка" } else if compact { "Системный" } else { "Системная программа" }, ViewerChoice::System, cx),
        ];
        section(p, "Просмотр").gap(px(12.)).child(
            field(p, "Открывать картинки", div().w_full().max_w(px(420.)).child(ui::segmented(p, "viewer", viewer_items))).child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child("Двойной клик, Enter и кнопка «Открыть» в библиотеке. В браузере вместо системной программы открывается новая вкладка с оригиналом."),
            ),
        )
    }

    pub(super) fn general_section(&self, p: &Palette, compact: bool, cx: &mut Context<Self>) -> Div {
        let root_path = self.root.read(cx).value();
        section(p, "Общие")
            .child(field(
                p,
                "Папка загрузок",
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.root)))
                    .when(self.caps.local, |d| {
                        d.child(ui::button("browse", p, Kind::Normal, None, "Обзор…", Self::on(cx, |this, window, cx| this.browse(window, cx))))
                    }),
            ).when(compact && root_path.chars().count() > 22, |field| {
                field.child(div().text_size(px(12.)).text_color(p.muted).whitespace_normal().child(root_path.to_string()))
            }))
            .when(self.caps.local, |g| g.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(Switch::new("autostart").checked(self.draft.autostart).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.autostart = *v;
                        cx.notify();
                    })))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(if cfg!(windows) { "Запускать вместе с Windows" } else { "Запускать при входе в систему" })),
            ))
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Выбрать".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    let v = dir.to_string_lossy().into_owned();
                    this.root.update(cx, |s, cx| s.set_value(v, window, cx));
                    this.draft.storage_root = dir;
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
