//! AI features, tags and folders.

use gpui_kit::component::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::{ClassifierSettings, Settings};
use likes_core::i18n::Msg;
use likes_core::model::{AiLevel, Component, ComponentStatus, FolderKind};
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

/// Whether a feature that this level has works.
#[derive(Clone, Copy, PartialEq)]
enum Ready {
    Yes,
    SwitchedOff,
    /// Its model is downloaded only on request.
    NoModel,
    /// The classifier of folders is lost, and nothing is analyzed without it.
    NoClassifier,
}

impl From<bool> for Ready {
    fn from(on: bool) -> Self {
        if on { Self::Yes } else { Self::SwitchedOff }
    }
}

/// What the AI features setting changes: the name, whether this level has it, and whether
/// nothing else stops it. `reads`: the model for descriptions is there; `lost`: the classifier
/// of folders is not.
fn feature_list(cls: &ClassifierSettings, reads: bool, lost: bool) -> [(Msg, bool, Ready); 6] {
    let (sorts, full) = (cls.ai != AiLevel::None, cls.ai == AiLevel::Full);
    let analyzed = |on: bool| if on && lost { Ready::NoClassifier } else { on.into() };
    [
        (msg!(ai.folders), sorts, analyzed(cls.enabled)),
        (msg!(ai.tags), full, analyzed(true)),
        (msg!(ai.similar), full, Ready::Yes),
        (msg!(ai.text), full, cls.read_text.into()),
        (msg!(ai.description), full, if reads { Ready::Yes } else { Ready::NoModel }),
        (msg!(ai.nsfw), full, analyzed(cls.nsfw_from_image)),
    ]
}

fn features(p: &Palette, cls: &ClassifierSettings, reads: bool, lost: bool) -> Div {
    let rows = feature_list(cls, reads, lost).into_iter().map(|(name, possible, ready)| {
        let works = possible && ready == Ready::Yes;
        let (icon, color) =
            if works { (IconName::Check, p.ok) } else { (IconName::Close, p.muted) };
        let name = name.get();
        let text = match ready {
            Ready::SwitchedOff if possible => t!(ai.switched_off, name = name),
            Ready::NoModel if possible => t!(ai.no_model, name = name),
            Ready::NoClassifier if possible => t!(ai.no_classifier, name = name),
            _ => name.into(),
        };
        div()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(div().flex_none().mt(px(3.)).child(ui::icon(icon, 15., color)))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(13.5))
                    .line_height(px(21.))
                    .when(!works, |d| d.text_color(p.muted))
                    .child(text),
            )
    });
    div().flex().flex_col().gap(px(6.)).children(rows)
}

/// What will run the models on the graphics card once they are loaded; None without DirectML.
fn runtime_for(level: AiLevel, c: &ComponentStatus) -> Option<Component> {
    let used = level.components(Some(c.card()));
    [Component::TensorRt, Component::DirectMl].into_iter().find(|x| {
        used.contains(x) && c.installed.contains(x) && c.installed.contains(&Component::DirectMl)
    })
}

fn gpu_note(runtime: Option<Component>) -> String {
    match runtime {
        Some(Component::Runtime) => t!(sorting.gpu_unused).into(),
        Some(c) => t!(sorting.gpu_on, runtime = crate::components::title(c)),
        None => t!(sorting.gpu_needs).into(),
    }
}

impl SettingsPage {
    /// Which models are used, and where they run.
    pub(super) fn ai_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let cls = &self.draft.classifier;
        let status = self.shell.upgrade().and_then(|s| s.read(cx).status.clone());
        let changed = cls.ai != self.server.classifier.ai || cls.gpu != self.server.classifier.gpu;
        let components = status.as_ref().and_then(|st| st.components.as_ref());
        // the loaded models follow the saved settings, not the ones being changed
        let loaded = status.as_ref().and_then(|st| st.classifier_runtime).filter(|_| !changed);
        let gpu_note = if cls.gpu {
            gpu_note(loaded.or_else(|| components.and_then(|c| runtime_for(cls.ai, c))))
        } else {
            String::new()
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
        let small =
            |text: &str| div().text_size(px(12.)).text_color(p.muted).child(text.to_string());
        // only what this choice adds: files missing from before have their own buttons
        let missing = changed
            && components.is_some_and(|c| {
                cls.ai
                    .components((self.caps.windows && cls.gpu).then(|| c.card()))
                    .iter()
                    .any(|x| *x != Component::Folders && !c.installed.contains(x))
            });
        let reads = components.is_some_and(|c| c.installed.contains(&Component::SiglipText));
        section(p, t!(ai.title))
            .gap(px(12.))
            .child(ui::segmented(p, "ai-level", items))
            .child(features(p, cls, reads, components.is_some_and(ComponentStatus::folders_lost)))
            .child(small(t!(ai.copies_note)))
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
                    .when(!note.is_empty(), |d| {
                        d.child(div().text_size(px(12.)).text_color(p.muted).child(note))
                    }),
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
        let status = self.shell.upgrade().and_then(|s| s.read(cx).status.clone());
        let components = status.as_ref().and_then(|st| st.components.as_ref());
        let lost = components.is_some_and(ComponentStatus::folders_lost);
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
            .child(if lost {
                let other = cls.folders.get(FolderKind::Other);
                let text = t!(sorting.folders_lost, other = other);
                div().text_size(px(12.)).text_color(p.danger).child(text)
            } else {
                div().text_size(px(12.)).text_color(p.muted).child(t!(sorting.folders_by_look))
            })
            .children(self.folders.iter().map(|(k, input)| {
                let hint = FOLDER_HINTS.iter().find(|h| h.0 == *k).map_or("", |h| h.1.get());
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

#[cfg(test)]
mod tests {
    use super::{AiLevel, ClassifierSettings, Component, ComponentStatus};
    use super::{Ready, feature_list, runtime_for};

    #[test]
    fn features_follow_the_level_and_their_switches() {
        let works = |ai, on| {
            let cls = ClassifierSettings {
                ai,
                enabled: on,
                read_text: on,
                nsfw_from_image: on,
                ..Default::default()
            };
            feature_list(&cls, on, false)
                .map(|(_, possible, ready)| possible && ready == Ready::Yes)
        };
        assert_eq!(works(AiLevel::None, true), [false; 6]);
        assert_eq!(works(AiLevel::Basic, true), [true, false, false, false, false, false]);
        assert_eq!(works(AiLevel::Full, true), [true; 6]);
        assert_eq!(works(AiLevel::Full, false), [false, true, true, false, false, false]);
        let lost = feature_list(&ClassifierSettings::default(), true, true);
        let works = lost.map(|(.., ready)| ready == Ready::Yes);
        assert_eq!(works, [false, false, true, true, true, false]);
    }

    #[test]
    fn names_what_runs_on_the_card() {
        let with = |installed: &[Component]| ComponentStatus {
            installed: installed.to_vec(),
            tensor_rt_fits: true,
            ..Default::default()
        };
        let both = with(&[Component::DirectMl, Component::TensorRt]);
        assert_eq!(runtime_for(AiLevel::Full, &both), Some(Component::TensorRt));
        assert_eq!(runtime_for(AiLevel::Basic, &both), Some(Component::DirectMl));
        let one = with(&[Component::DirectMl]);
        assert_eq!(runtime_for(AiLevel::Full, &one), Some(Component::DirectMl));
        // it works only together with DirectML
        assert_eq!(runtime_for(AiLevel::Full, &with(&[Component::TensorRt])), None);
    }
}
