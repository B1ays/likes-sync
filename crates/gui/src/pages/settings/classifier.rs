//! AI features, tags and folders.

use gpui_kit::component::input::Input;
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::Settings;
use likes_core::i18n::Msg;
use likes_core::model::{AiLevel, Component, FolderKind};
use likes_core::{msg, t};

use super::{SettingsPage, section};
use crate::palette::Palette;
use crate::ui;

const FOLDER_HINTS: [(FolderKind, Msg); 6] = [
    (FolderKind::Art, msg!(sorting.art)),
    (FolderKind::Comics, msg!(sorting.comics)),
    (FolderKind::Memes, msg!(sorting.memes)),
    (FolderKind::Photos, msg!(sorting.photos)),
    (FolderKind::Screenshots, msg!(sorting.screenshots)),
    (FolderKind::Other, msg!(sorting.other)),
];

impl SettingsPage {
    /// Which models are used, and where they run.
    pub(super) fn ai_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let cls = &self.draft.classifier;
        let status = self.shell.upgrade().and_then(|s| s.read(cx).status.clone());
        let device = status.as_ref().and_then(|st| st.classifier_device.clone());
        let pixai = status.as_ref().is_some_and(|st| st.classifier_pixai);
        let directml = status
            .as_ref()
            .and_then(|st| st.components.as_ref())
            .is_some_and(|c| c.installed.contains(&Component::DirectMl));
        let gpu_note = match (&device, cls.gpu) {
            (Some(dev), true) if pixai => t!(sorting.gpu_pixai, dev = dev),
            (Some(dev), true) if dev != "CPU" => t!(sorting.gpu_on, dev = dev),
            (Some(_), true) => t!(sorting.gpu_unused).to_string(),
            // the models are loaded with the first picture
            (None, true) if directml => t!(sorting.gpu_waits).to_string(),
            _ => t!(sorting.gpu_needs).to_string(),
        };
        let item = |label: &str,
                    level: AiLevel,
                    cx: &mut Context<Self>|
         -> (SharedString, bool, ui::Handler) {
            (
                label.to_string().into(),
                cls.ai == level,
                Self::on(cx, move |this, _, cx| {
                    this.draft.classifier.ai = level;
                    cx.notify();
                }),
            )
        };
        let items = vec![
            item(t!(ai.none), AiLevel::None, cx),
            item(t!(ai.basic), AiLevel::Basic, cx),
            item(t!(ai.full), AiLevel::Full, cx),
        ];
        let note = match cls.ai {
            AiLevel::None => t!(ai.none_note),
            AiLevel::Basic => t!(ai.basic_note),
            AiLevel::Full => t!(ai.full_note),
        };
        let small =
            |text: &str| div().text_size(px(12.)).text_color(p.muted).child(text.to_string());
        // only what this choice adds: files missing from before have their own buttons
        let changed = cls.ai != self.server.classifier.ai || cls.gpu != self.server.classifier.gpu;
        let missing = changed
            && status.and_then(|st| st.components).is_some_and(|c| {
                cls.ai
                    .components((self.caps.windows && cls.gpu).then(|| c.card()))
                    .iter()
                    .any(|x| !c.installed.contains(x))
            });
        section(p, t!(ai.title))
            .gap(px(12.))
            .child(ui::segmented(p, "ai-level", items))
            .child(small(note))
            // DirectML is Windows only; on Linux the models run on the processor
            .when(self.caps.windows && cls.ai != AiLevel::None, |d| {
                d.child(self.toggle(
                    p,
                    "gpu",
                    cls.gpu,
                    (t!(sorting.use_gpu), gpu_note),
                    |s, v| s.classifier.gpu = v,
                    cx,
                ))
            })
            .when(missing, |d| d.child(small(t!(ai.will_download))))
    }

    /// A switch with its explanation.
    fn toggle(
        &self,
        p: &Palette,
        id: &'static str,
        on: bool,
        (title, note): (&str, String),
        f: fn(&mut Settings, bool),
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .child(div().pt(px(2.)).child(Switch::new(id).checked(on).on_click(cx.listener(
                move |this, v: &bool, _, cx| {
                    f(&mut this.draft, *v);
                    cx.notify();
                },
            ))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title.to_string()),
                    )
                    .child(div().text_size(px(12.)).text_color(p.muted).child(note)),
            )
    }

    pub(super) fn tags_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let cls = &self.draft.classifier;
        if cls.ai != AiLevel::Full {
            return section(p, t!(sorting.tags_and_text))
                .child(div().text_size(px(12.)).text_color(p.muted).child(t!(ai.only_full)));
        }
        section(p, t!(sorting.tags_and_text))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(ui::lbl(p, t!(sorting.confidence)))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("{:.2}", cls.tag_threshold).replace('.', ",")),
                            ),
                    )
                    .child(Slider::new(&self.threshold))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(t!(sorting.confidence_note)),
                    ),
            )
            .child(self.toggle(
                p,
                "write-tags",
                cls.write_tags,
                (
                    t!(sorting.write_tags),
                    if self.caps.windows {
                        t!(sorting.write_tags_windows).into()
                    } else {
                        t!(sorting.write_tags_other).into()
                    },
                ),
                |s, v| s.classifier.write_tags = v,
                cx,
            ))
            .child(self.toggle(
                p,
                "nsfw-image",
                cls.nsfw_from_image,
                (t!(sorting.detect_nsfw), t!(sorting.detect_nsfw_note).into()),
                |s, v| s.classifier.nsfw_from_image = v,
                cx,
            ))
            .child(self.toggle(
                p,
                "read-text",
                cls.read_text,
                (t!(sorting.read_text), t!(sorting.read_text_note).into()),
                |s, v| s.classifier.read_text = v,
                cx,
            ))
    }

    pub(super) fn sorting_section(
        &self,
        p: &Palette,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let cls = &self.draft.classifier;
        let basic = cls.ai == AiLevel::Basic;
        let status = self.shell.upgrade().and_then(|s| s.read(cx).status.clone());
        ui::card(p)
            .px(px(18.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::h2(t!(sorting.folders)))
                    .child(Switch::new("cls-enabled").checked(cls.enabled).on_click(cx.listener(
                        |this, v: &bool, _, cx| {
                            this.draft.classifier.enabled = *v;
                            cx.notify();
                        },
                    ))),
            )
            .child(div().text_size(px(12.)).text_color(p.muted).child(if basic {
                t!(sorting.folders_by_look)
            } else {
                t!(sorting.folders_note)
            }))
            .children(self.folders.iter().map(|(k, input)| {
                let hint = match k {
                    FolderKind::Comics if basic => t!(sorting.comics_full),
                    FolderKind::Memes if basic => t!(sorting.memes_look),
                    _ => FOLDER_HINTS.iter().find(|h| h.0 == *k).map_or("", |h| h.1.get()),
                };
                ui::row_divider(p)
                    .flex()
                    .when(compact, |d| d.flex_col().gap(px(4.)))
                    .when(!compact, |d| d.items_center().gap(px(12.)))
                    .pt(px(8.))
                    .child(
                        div()
                            .when(!compact, |d| d.w(px(130.)))
                            .flex_none()
                            .child(Input::new(input)),
                    )
                    .child(
                        div()
                            .when(!compact, |d| d.flex_1())
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(hint),
                    )
            }))
            .child(div().pt(px(4.)).flex().child(ui::resort_button(
                "reclassify-all",
                p,
                status.as_ref(),
                t!(sorting.resort_all),
                |r| {
                    let shell = self.shell.clone();
                    Box::new(move |_, _, cx| {
                        let _ = shell.update(cx, |s, cx| s.send(r.clone(), cx));
                    })
                },
            )))
    }
}
