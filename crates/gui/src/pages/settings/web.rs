//! The web server.

use gpui_kit::component::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::config::Settings;
use likes_core::model::WebStatus;

use crate::palette::Palette;
use crate::ui::{self, Kind};
use super::SettingsPage;

impl SettingsPage {
    /// What this page offers for the web server, depending on where it is open.
    pub(super) fn web_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let web_status = self.shell.upgrade().and_then(|s| s.read(cx).status.as_ref().map(|st| st.web.clone())).unwrap_or_default();
        if self.caps.local {
            self.web_section(p, &self.draft, &web_status, cx)
        } else if self.caps.server {
            div().flex().flex_col().gap(px(16.)).child(self.server_web_section(p, &web_status)).child(self.password_section(p, cx))
        } else {
            // a desktop's web server opened in a browser: it is not switched off from there
            self.password_section(p, cx)
        }
    }

    fn web_section(&self, p: &Palette, d: &Settings, st: &WebStatus, cx: &mut Context<Self>) -> Div {
        let (pw_note, pw_color) = match &self.web_password_result {
            Some(Err(e)) => (e.clone(), p.danger),
            Some(Ok(())) => ("Пароль задан. Все входы в браузере сброшены".to_string(), p.ok),
            None if st.password_set => ("Пароль задан. Если поменять его, все входы сбросятся".to_string(), p.ok),
            None => ("Пароль не задан. Без него веб-сервер не откроется".to_string(), p.muted),
        };
        let address: AnyElement = if st.running {
            let first = st.urls.first().cloned().unwrap_or_default();
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_none().child(ui::lbl(p, "Адрес")))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).children(st.urls.iter().enumerate().map(|(i, u)| {
                    let u2 = u.clone();
                    let b = self.backend.clone();
                    ui::link(SharedString::from(format!("web-url-{i}")), p, u.clone(), Box::new(move |_, _, _| b.open_url(&u2)))
                })))
                .child({
                    let b = self.backend.clone();
                    ui::button("web-open", p, Kind::Normal, Some(IconName::ExternalLink), "Открыть", Box::new(move |_, _, _| b.open_url(&first)))
                })
                .into_any_element()
        } else {
            let text = match (&st.error, d.web.enabled) {
                (Some(e), _) => e.clone(),
                (None, true) if self.server.web.enabled => "Запускается…".to_string(),
                (None, true) => "Включится после сохранения".to_string(),
                (None, false) => "Выключено".to_string(),
            };
            let color = if st.error.is_some() { p.danger } else { p.muted };
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_none().child(ui::lbl(p, "Адрес")))
                .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(color).child(text))
                .into_any_element()
        };
        ui::card(p)
            .px(px(18.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(ui::h2("Веб-сервер"))
                    .child(Switch::new("web-enabled").checked(d.web.enabled).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.web.enabled = *v;
                        cx.notify();
                    }))),
            )
            .child(div().text_size(px(12.)).text_color(p.muted).child("Вся программа в браузере по паролю: библиотека, аккаунты, настройки. Работает, пока запущена программа"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(ui::lbl(p, "Пароль"))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(Input::new(&self.web_password).mask_toggle()))
                            .child(ui::button("web-password", p, Kind::Normal, None, "Задать пароль", Self::on(cx, |this, window, cx| this.set_web_password(window, cx)))),
                    )
                    .child(div().text_size(px(12.)).text_color(pw_color).child(pw_note)),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .child(div().pt(px(2.)).child(Switch::new("web-lan").checked(d.web.lan).on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.draft.web.lan = *v;
                        cx.notify();
                    }))))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child("Доступ из домашней сети"))
                            .child(div().text_size(px(12.)).text_color(p.muted).child(
                                if self.caps.windows {
                                    "Можно открыть с телефона или другого компьютера. Windows спросит разрешение для брандмауэра"
                                } else {
                                    "Можно открыть с телефона или другого компьютера. Если включён брандмауэр, откройте в нём порт 8790"
                                },
                            )),
                    ),
            )
            .when(d.web.lan, |c| {
                c.child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.warn_border)
                        .bg(p.warn_bg)
                        .flex()
                        .items_start()
                        .gap(px(10.))
                        .child(div().pt(px(1.)).child(ui::icon(IconName::TriangleAlert, 15., p.warn)))
                        .child(div().flex_1().min_w_0().text_size(px(12.)).line_height(relative(1.5)).text_color(p.warn).child(
                            "Соединение не шифруется: пароль, cookie аккаунтов и настройки идут по сети открытым текстом. Включайте только дома, не в общественной Wi-Fi",
                        )),
                )
            })
            .child(ui::row_divider(p).pt(px(12.)).child(address))
    }

    /// The server's web server: always on, its address set when it was started.
    fn server_web_section(&self, p: &Palette, st: &WebStatus) -> Div {
        let url = st.urls.first().cloned();
        ui::card(p)
            .px(px(18.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().flex().items_center().gap(px(8.)).child(ui::h2("Веб-сервер")).child(ui::tag("режим сервера", p.accent_text, p.accent_soft)))
            .child(div().text_size(px(12.)).text_color(p.muted).line_height(relative(1.5)).child(
                "Работает всегда: в режиме сервера через него управляется программа. Адрес и порт задаются при запуске, см. docs/SERVER.md",
            ))
            .when_some(url, |c, u| {
                c.child(
                    ui::row_divider(p)
                        .pt(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().flex_none().child(ui::lbl(p, "Адрес")))
                        .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(p.accent_text).child(u)),
                )
            })
    }
}
