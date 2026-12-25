//! Tags, folders and the user's own characters.

use gpui_kit::component::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::{CustomCharacter, Settings};
use likes_core::i18n::Msg;
use likes_core::model::{AiLevel, FolderKind};
use likes_core::protocol::Request;
use likes_core::{msg, t};

use super::{SettingsPage, field, section};
use crate::palette::Palette;
use crate::ui::{self, Kind};

/// One editable row of "Персонажи по тексту поста".
pub(super) struct CharRow {
    name: Entity<InputState>,
    fandom: Entity<InputState>,
    aliases: Entity<InputState>,
}

const FOLDER_HINTS: [(FolderKind, Msg); 6] = [
    (FolderKind::Art, msg!(sorting.art)),
    (FolderKind::Comics, msg!(sorting.comics)),
    (FolderKind::Memes, msg!(sorting.memes)),
    (FolderKind::Photos, msg!(sorting.photos)),
    (FolderKind::Screenshots, msg!(sorting.screenshots)),
    (FolderKind::Other, msg!(sorting.other)),
];

fn split_aliases(s: &str) -> Vec<String> {
    s.split([',', '·', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

impl SettingsPage {
    /// Which models are used, and where they run.
    pub(super) fn ai_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let cls = &self.draft.classifier;
        let status = self.shell.upgrade().and_then(|s| s.read(cx).status.clone());
        let device = status.as_ref().and_then(|st| st.classifier_device.clone());
        let gpu_note = match (&device, cls.gpu) {
            (Some(dev), true) if dev != "CPU" => t!(sorting.gpu_on, dev = dev),
            (_, true) => t!(sorting.gpu_unused).to_string(),
            (_, false) => t!(sorting.gpu_needs).to_string(),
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
                    .components(self.caps.windows && cls.gpu)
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
        let status = self.shell.upgrade().and_then(|shell| shell.read(cx).status.clone());
        let busy = status.as_ref().is_some_and(|st| st.sorting_active || st.sorting_total > 0);
        let can_cancel = status.as_ref().is_some_and(|st| st.sorting_cancellable);
        let cancelling = status.as_ref().is_some_and(|st| st.sorting_cancelling);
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
            .when(self.dirty(), |d| d.child(ui::sub(p, t!(sorting.save_before_resort))))
            .when_some(
                self.shell.upgrade().and_then(|shell| {
                    shell
                        .read(cx)
                        .status
                        .as_ref()
                        .and_then(|st| crate::pages::storage::sorting_feedback(st, p))
                }),
                |d, feedback| d.child(feedback),
            )
            .child(
                div().pt(px(4.)).flex().child(
                    ui::button(
                        "reclassify-all",
                        p,
                        if can_cancel { Kind::Danger } else { Kind::Normal },
                        if can_cancel { None } else { Some(IconName::RefreshCw) },
                        if cancelling {
                            t!(sorting.cancelling_sort)
                        } else if can_cancel {
                            t!(sorting.cancel_sort)
                        } else {
                            t!(sorting.resort_all)
                        },
                        {
                            let shell = self.shell.clone();
                            let blocked = cancelling || (!can_cancel && (self.dirty() || busy));
                            Box::new(move |_, _, cx| {
                                if !blocked {
                                    let _ = shell.update(cx, |s, cx| {
                                        if can_cancel {
                                            if s.status.as_ref().is_some_and(|st| {
                                                st.sorting_cancellable && !st.sorting_cancelling
                                            }) {
                                                s.send(Request::CancelSort, cx);
                                            }
                                        } else {
                                            s.send(Request::Reclassify, cx);
                                        }
                                    });
                                }
                            })
                        },
                    )
                    .when(cancelling || (!can_cancel && (self.dirty() || busy)), |b| {
                        b.opacity(0.5)
                    }),
                ),
            )
    }

    pub(super) fn characters_section(
        &self,
        p: &Palette,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let char_field = |title: &str, input: &Entity<InputState>| {
            if compact {
                field(p, title, Input::new(input))
            } else {
                div().flex_1().min_w_0().child(Input::new(input))
            }
        };
        let char_rows = self.chars.iter().enumerate().map(|(i, r)| {
            div()
                .flex()
                .when(compact, |d| d.flex_col().border_t_1().border_color(p.divider).pt(px(8.)))
                .when(!compact, |d| d.items_center())
                .gap(px(8.))
                .child(char_field(t!(sorting.name), &r.name))
                .child(char_field(t!(library.fandom), &r.fandom))
                .child(char_field(t!(sorting.aliases), &r.aliases))
                .child(
                    div()
                        .id(SharedString::from(format!("char-rm-{i}")))
                        .when(compact, |d| d.self_end())
                        .cursor_pointer()
                        .p(px(4.))
                        .child(ui::icon(IconName::Close, 13., p.muted))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if i < this.chars.len() {
                                this.chars.remove(i);
                                this.collect_chars(cx);
                            }
                        })),
                )
        });
        let char_rows: Vec<Div> = char_rows.collect();
        let col_head = |t: &str| {
            div().flex_1().min_w_0().text_size(px(12.)).text_color(p.muted).child(t.to_string())
        };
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
                    .flex_wrap()
                    .gap(px(8.))
                    .justify_between()
                    .child(ui::h2(t!(sorting.characters_title)))
                    .child(ui::button(
                        "char-add",
                        p,
                        Kind::Normal,
                        Some(IconName::Plus),
                        t!(common.add),
                        Self::on(cx, |this, window, cx| {
                            this.char_row(&CustomCharacter::default(), window, cx);
                            cx.notify();
                        }),
                    )),
            )
            .child(div().text_size(px(12.)).text_color(p.muted).child(t!(sorting.characters_note)))
            .when(!compact && !self.chars.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(col_head(t!(sorting.name)))
                        .child(col_head(t!(library.fandom)))
                        .child(col_head(t!(sorting.aliases)))
                        .child(div().w(px(21.))),
                )
            })
            .children(char_rows)
            .child(div().text_size(px(12.)).text_color(p.muted).child(t!(sorting.characters_known)))
    }

    fn char_row(&mut self, c: &CustomCharacter, window: &mut Window, cx: &mut Context<Self>) {
        let mk = |v: String, ph: &str, window: &mut Window, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph).default_value(v))
        };
        let row = CharRow {
            name: mk(c.name.clone(), t!(sorting.name), window, cx),
            fandom: mk(c.fandom.clone(), t!(library.fandom), window, cx),
            aliases: mk(c.aliases.join(", "), t!(sorting.comma_separated), window, cx),
        };
        for input in [&row.name, &row.fandom, &row.aliases] {
            self.char_subs.push(cx.subscribe(input, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.collect_chars(cx);
                }
            }));
        }
        self.chars.push(row);
    }

    pub(super) fn rebuild_chars(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chars.clear();
        self.char_subs.clear();
        for c in self.draft.classifier.characters.clone() {
            self.char_row(&c, window, cx);
        }
    }

    /// Copies the rows into `draft`.
    fn collect_chars(&mut self, cx: &mut Context<Self>) {
        self.draft.classifier.characters = self
            .chars
            .iter()
            .map(|r| CustomCharacter {
                name: r.name.read(cx).value().trim().to_string(),
                fandom: r.fandom.read(cx).value().trim().to_string(),
                aliases: split_aliases(&r.aliases.read(cx).value()),
            })
            .collect();
        cx.notify();
    }
}
