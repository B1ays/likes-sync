//! Theme, language, viewer, download folder and autostart.

use gpui_kit::component::input::Input;
use gpui_kit::component::select::Select;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::{LanguageChoice, ThemeChoice, ViewerChoice};
use likes_core::i18n::Msg;
use likes_core::{msg, t};

use super::{SettingsPage, field, section};
use crate::palette::Palette;
use crate::ui::{self, Kind};

pub(super) const LANGUAGES: [(LanguageChoice, Msg); 3] = [
    (LanguageChoice::System, msg!(settings.language_system)),
    (LanguageChoice::Ru, msg!(settings.language_ru)),
    (LanguageChoice::En, msg!(settings.language_en)),
];

pub(super) fn language_index(choice: LanguageChoice) -> usize {
    LANGUAGES.iter().position(|x| x.0 == choice).unwrap_or(0)
}

impl SettingsPage {
    pub(super) fn appearance_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let current = self.draft.theme;
        let theme_item = |label: &str,
                          choice: ThemeChoice,
                          cx: &mut Context<Self>|
         -> (SharedString, bool, ui::Handler) {
            let shell = self.shell.clone();
            (
                label.to_string().into(),
                current == choice,
                Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.draft.theme = choice;
                    this.server.theme = choice;
                    let _ = shell.update(cx, |s, cx| s.set_theme(choice, window, cx));
                    cx.notify();
                })),
            )
        };
        let palette = |ember| ThemeChoice::from_parts(ember, current.forced_dark());
        let mode = |dark| ThemeChoice::from_parts(current.is_ember(), dark);
        let palette_items = vec![
            theme_item(t!(settings.palette_standard), palette(false), cx),
            theme_item(t!(settings.palette_ember), palette(true), cx),
        ];
        let theme_items = vec![
            theme_item(t!(settings.theme_system), mode(None), cx),
            theme_item(t!(settings.theme_dark), mode(Some(true)), cx),
            theme_item(t!(settings.theme_light), mode(Some(false)), cx),
        ];
        section(p, t!(settings.appearance))
            .gap(px(12.))
            .child(field(
                p,
                t!(settings.palette),
                div().w_full().max_w(px(330.)).child(ui::segmented(p, "palette", palette_items)),
            ))
            .child(field(
                p,
                t!(settings.theme),
                div().w_full().max_w(px(330.)).child(ui::segmented(p, "theme", theme_items)),
            ))
            .child(field(
                p,
                t!(settings.language),
                div().w_full().max_w(px(330.)).child(Select::new(&self.language)),
            ))
    }

    pub(super) fn viewing_section(
        &self,
        p: &Palette,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let viewer_item = |label: &str,
                           choice: ViewerChoice,
                           cx: &mut Context<Self>|
         -> (SharedString, bool, ui::Handler) {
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
            viewer_item(
                if compact {
                    t!(settings.viewer_builtin_short)
                } else {
                    t!(settings.viewer_builtin)
                },
                ViewerChoice::Builtin,
                cx,
            ),
            viewer_item(
                if compact && !self.caps.local {
                    t!(settings.viewer_tab)
                } else if compact {
                    t!(settings.viewer_system_short)
                } else {
                    t!(settings.viewer_system)
                },
                ViewerChoice::System,
                cx,
            ),
        ];
        section(p, t!(settings.viewing)).gap(px(12.)).child(
            field(
                p,
                t!(settings.open_pictures),
                div().w_full().max_w(px(420.)).child(ui::segmented(p, "viewer", viewer_items)),
            )
            .child(div().text_size(px(12.)).text_color(p.muted).child(t!(settings.viewer_note))),
        )
    }

    pub(super) fn general_section(
        &self,
        p: &Palette,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let root_path = self.root.read(cx).value();
        section(p, t!(settings.general))
            .child(
                field(
                    p,
                    t!(settings.download_folder),
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(Input::new(&self.root)))
                        .when(self.caps.local, |d| {
                            d.child(ui::button(
                                "browse",
                                p,
                                Kind::Normal,
                                None,
                                t!(settings.browse),
                                Self::on(cx, |this, window, cx| this.browse(window, cx)),
                            ))
                        }),
                )
                .when(compact && root_path.chars().count() > 22, |field| {
                    field.child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .whitespace_normal()
                            .child(root_path.to_string()),
                    )
                }),
            )
            .when(self.caps.local, |g| {
                g.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(Switch::new("autostart").checked(self.draft.autostart).on_click(
                            cx.listener(|this, v: &bool, _, cx| {
                                this.draft.autostart = *v;
                                cx.notify();
                            }),
                        ))
                        .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(
                            if cfg!(windows) {
                                t!(settings.autostart_windows)
                            } else {
                                t!(settings.autostart_other)
                            },
                        )),
                )
            })
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!(settings.choose).into()),
        });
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
