//! Tags, folders and the user's own characters.

use likes_core::i18n::Msg;
use likes_core::{msg, t};
use gpui_kit::component::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::{CustomCharacter, Settings};
use likes_core::model::FolderKind;
use likes_core::protocol::Request;

use crate::palette::Palette;
use crate::ui::{self, Kind};
use super::{SettingsPage, field, section};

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
    pub(super) fn tags_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let cls = &self.draft.classifier;
        let device = self.shell.upgrade().and_then(|s| s.read(cx).status.as_ref().and_then(|st| st.classifier_device.clone()));
        let toggle = |id: &'static str, on: bool, title: &str, note: String, f: fn(&mut Settings, bool), cx: &mut Context<Self>| {
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .child(div().pt(px(2.)).child(Switch::new(id).checked(on).on_click(cx.listener(move |this, v: &bool, _, cx| {
                    f(&mut this.draft, *v);
                    cx.notify();
                }))))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(title.to_string()))
                        .child(div().text_size(px(12.)).text_color(p.muted).child(note)),
                )
        };
        let gpu_note = match (&device, cls.gpu) {
            (Some(dev), true) if dev != "CPU" => t!(sorting.gpu_on, dev = dev),
            (_, true) => t!(sorting.gpu_unused).to_string(),
            (_, false) => t!(sorting.gpu_needs).to_string(),
        };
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
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(format!("{:.2}", cls.tag_threshold).replace('.', ","))),
                    )
                    .child(Slider::new(&self.threshold))
                    .child(div().text_size(px(12.)).text_color(p.muted).child(t!(sorting.confidence_note))),
            )
            .child(toggle(
                "write-tags",
                cls.write_tags,
                t!(sorting.write_tags),
                if self.caps.windows {
                    t!(sorting.write_tags_windows).into()
                } else {
                    t!(sorting.write_tags_other).into()
                },
                |s, v| s.classifier.write_tags = v,
                cx,
            ))
            .child(toggle(
                "nsfw-image",
                cls.nsfw_from_image,
                t!(sorting.detect_nsfw),
                t!(sorting.detect_nsfw_note).into(),
                |s, v| s.classifier.nsfw_from_image = v,
                cx,
            ))
            .child(toggle(
                "read-text",
                cls.read_text,
                t!(sorting.read_text),
                t!(sorting.read_text_note).into(),
                |s, v| s.classifier.read_text = v,
                cx,
            ))
            // DirectML is Windows only; on Linux the models run on the processor
            .when(self.caps.windows, |d| d.child(toggle("gpu", cls.gpu, t!(sorting.use_gpu), gpu_note, |s, v| s.classifier.gpu = v, cx)))
    }

    pub(super) fn sorting_section(&self, p: &Palette, compact: bool, cx: &mut Context<Self>) -> Div {
        let cls = &self.draft.classifier;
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
                    .child(Switch::new("cls-enabled").checked(cls.enabled).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.classifier.enabled = *v;
                        cx.notify();
                    }))),
            )
            .child(div().text_size(px(12.)).text_color(p.muted).child(t!(sorting.folders_note)))
            .children(self.folders.iter().map(|(k, input)| {
                let hint = FOLDER_HINTS.iter().find(|h| h.0 == *k).map_or("", |h| h.1.get());
                ui::row_divider(p)
                    .flex()
                    .when(compact, |d| d.flex_col().gap(px(4.)))
                    .when(!compact, |d| d.items_center().gap(px(12.)))
                    .pt(px(8.))
                    .child(div().when(!compact, |d| d.w(px(130.))).flex_none().child(Input::new(input)))
                    .child(div().when(!compact, |d| d.flex_1()).min_w_0().text_size(px(12.)).text_color(p.muted).child(hint))
            }))
            .child(div().pt(px(4.)).flex().child(ui::button(
                "reclassify-all",
                p,
                Kind::Normal,
                Some(IconName::RefreshCw),
                t!(sorting.resort_all),
                {
                    let shell = self.shell.clone();
                    Box::new(move |_, _, cx| {
                        let _ = shell.update(cx, |s, cx| s.send(Request::Reclassify, cx));
                    })
                },
            )))
    }

    pub(super) fn characters_section(&self, p: &Palette, compact: bool, cx: &mut Context<Self>) -> Div {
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
        let col_head = |t: &str| div().flex_1().min_w_0().text_size(px(12.)).text_color(p.muted).child(t.to_string());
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
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(t!(sorting.characters_note)),
            )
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
            .child(div().text_size(px(12.)).text_color(p.muted).child(
                t!(sorting.characters_known),
            ))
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
