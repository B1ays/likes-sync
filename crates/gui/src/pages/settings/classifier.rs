//! Tags, folders and the user's own characters.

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

const FOLDER_HINTS: [(FolderKind, &str); 6] = [
    (FolderKind::Art, "Рисунки и иллюстрации"),
    (FolderKind::Comics, "Есть теги comic, 4koma и похожие"),
    (FolderKind::Memes, "Есть тег meme или подпись поверх картинки"),
    (FolderKind::Photos, "Фотографии без рисованных персонажей"),
    (FolderKind::Screenshots, "Снимки экрана, текст"),
    (FolderKind::Other, "Не удалось определить"),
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
            (Some(dev), true) if dev != "Процессор" => format!("Сейчас: {dev} — разбор примерно в 8 раз быстрее"),
            (_, true) => "Видеокарта сейчас не используется, разбор идёт на процессоре".to_string(),
            (_, false) => "Для ускорения нужен DirectML. Его можно скачать в разделе «Компоненты»".to_string(),
        };
        section(p, "Теги")
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(ui::lbl(p, "Уверенность"))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(format!("{:.2}", cls.tag_threshold).replace('.', ","))),
                    )
                    .child(Slider::new(&self.threshold))
                    .child(div().text_size(px(12.)).text_color(p.muted).child("Ниже — больше тегов, выше — меньше, но точнее. Персонажи всегда с уверенностью от 0,75")),
            )
            .child(toggle(
                "write-tags",
                cls.write_tags,
                "Записывать теги в файлы",
                if self.caps.windows {
                    "Персонажи, фэндом и теги видны в Проводнике в поле «Теги» и находятся поиском".into()
                } else {
                    "Персонажи, фэндом и теги записываются в метаданные XMP: их видят digiKam, Shotwell и другие программы для фото".into()
                },
                |s, v| s.classifier.write_tags = v,
                cx,
            ))
            .child(toggle(
                "nsfw-image",
                cls.nsfw_from_image,
                "Определять 18+ по картинке",
                "Считать 18+ и откровенные картинки из постов без отметки автора. Работает вместе с переключателем 18+ на странице сервиса".into(),
                |s, v| s.classifier.nsfw_from_image = v,
                cx,
            ))
            // DirectML is Windows only; on Linux the models run on the processor
            .when(self.caps.windows, |d| d.child(toggle("gpu", cls.gpu, "Ускорять на видеокарте", gpu_note, |s, v| s.classifier.gpu = v, cx)))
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
                    .child(ui::h2("Сортировка по папкам"))
                    .child(Switch::new("cls-enabled").checked(cls.enabled).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.classifier.enabled = *v;
                        cx.notify();
                    }))),
            )
            .child(div().text_size(px(12.)).text_color(p.muted).child("Папку выбирает программа по тегам. Названия папок можно поменять"))
            .children(self.folders.iter().map(|(k, input)| {
                let hint = FOLDER_HINTS.iter().find(|h| h.0 == *k).map(|h| h.1).unwrap_or("");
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
                "Пересортировать все файлы",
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
                .child(char_field("Имя", &r.name))
                .child(char_field("Фэндом", &r.fandom))
                .child(char_field("Другие написания", &r.aliases))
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
                    .child(ui::h2("Персонажи по тексту поста"))
                    .child(ui::button(
                        "char-add",
                        p,
                        Kind::Normal,
                        Some(IconName::Plus),
                        "Добавить",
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
                    .child("Для новых персонажей, которых программа не узнаёт по картинке. Если имя есть в названии поста или хэштегах, персонаж добавится в теги"),
            )
            .when(!compact && !self.chars.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(col_head("Имя"))
                        .child(col_head("Фэндом"))
                        .child(col_head("Другие написания"))
                        .child(div().w(px(21.))),
                )
            })
            .children(char_rows)
            .child(div().text_size(px(12.)).text_color(p.muted).child(
                "Персонажей, которых программа уже знает (около 2 750), можно не добавлять: их имена тоже ищутся в тексте поста",
            ))
    }

    fn char_row(&mut self, c: &CustomCharacter, window: &mut Window, cx: &mut Context<Self>) {
        let mk = |v: String, ph: &str, window: &mut Window, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph).default_value(v))
        };
        let row = CharRow {
            name: mk(c.name.clone(), "Имя", window, cx),
            fandom: mk(c.fandom.clone(), "Фэндом", window, cx),
            aliases: mk(c.aliases.join(", "), "Через запятую", window, cx),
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
