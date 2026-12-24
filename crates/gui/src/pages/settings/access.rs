//! The web password and API tokens.

use gpui_kit::component::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use likes_core::protocol::{Request, Response};
use likes_core::t;

use super::{SettingsPage, section};
use crate::palette::Palette;
use crate::ui::{self, Kind};

impl SettingsPage {
    pub(super) fn load_tokens(&mut self, cx: &mut Context<Self>) {
        self.call(Request::ApiTokens, cx, |p, r, _| {
            if let Ok(Response::ApiTokens(t)) = r {
                p.tokens = t;
            }
        });
    }

    fn create_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.token_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.token_error = Some(t!(access.enter_token_name).into());
            cx.notify();
            return;
        }
        self.token_name.update(cx, |s, cx| s.set_value("", window, cx));
        self.token_error = None;
        self.call(
            Request::CreateApiToken { name, read_only: self.token_read_only },
            cx,
            |p, r, cx| match r {
                Ok(Response::ApiTokenCreated { token, .. }) => {
                    p.new_token = Some(token);
                    p.load_tokens(cx);
                }
                Ok(_) => p.load_tokens(cx),
                Err(e) => p.token_error = Some(e),
            },
        );
    }

    fn revoke_token(&mut self, id: String, cx: &mut Context<Self>) {
        self.call(Request::RevokeApiToken { id }, cx, |p, r, cx| {
            if let Err(e) = r {
                p.token_error = Some(e);
            }
            p.load_tokens(cx);
        });
    }

    /// Browser: checks the current password and sets a new one; the server then
    /// ends every session, so the page goes back to sign-in.
    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_password.read(cx).value().to_string();
        let new = self.web_password.read(cx).value().to_string();
        if current.is_empty() {
            self.web_password_result = Some(Err(t!(access.enter_current).into()));
            cx.notify();
            return;
        }
        if new.chars().count() < 8 {
            self.web_password_result = Some(Err(t!(access.new_short).into()));
            cx.notify();
            return;
        }
        self.current_password.update(cx, |s, cx| s.set_value("", window, cx));
        self.web_password.update(cx, |s, cx| s.set_value("", window, cx));
        let task = self.backend.change_password(current, new, cx);
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |p, cx| {
                p.web_password_result = Some(r);
                cx.notify();
            });
        })
        .detach();
    }

    /// Sends the typed password to the daemon right away (it is not part of
    /// settings.toml and never stays in the window after it is set).
    pub(super) fn set_web_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let password = self.web_password.read(cx).value().to_string();
        if password.chars().count() < 8 {
            self.web_password_result = Some(Err(t!(error.password_short).into()));
            cx.notify();
            return;
        }
        self.web_password.update(cx, |s, cx| s.set_value("", window, cx));
        self.call(Request::SetWebPassword { password: Some(password) }, cx, |p, r, _| {
            p.web_password_result = Some(r.map(|_| ()));
        });
    }

    /// Browser: the password this page was opened with.
    pub(super) fn password_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let (note, color) = match &self.web_password_result {
            Some(Err(e)) => (e.clone(), p.danger),
            Some(Ok(())) => (t!(access.password_changed).to_string(), p.ok),
            None => (t!(access.password_note).to_string(), p.muted),
        };
        section(p, t!(access.password_title))
            .gap(px(10.))
            .child(Input::new(&self.current_password).mask_toggle())
            .child(Input::new(&self.web_password).mask_toggle())
            .child(div().text_size(px(12.)).text_color(color).child(note))
            .child(div().flex().child(ui::button(
                "change-password",
                p,
                Kind::Normal,
                None,
                t!(access.change_password),
                Self::on(cx, |this, window, cx| this.change_password(window, cx)),
            )))
    }

    /// Tokens for scripts and other programs that use the web API.
    pub(super) fn tokens_section(&self, p: &Palette, compact: bool, cx: &mut Context<Self>) -> Div {
        let mut card = section(p, t!(access.tokens)).gap(px(10.)).child(
            div()
                .text_size(px(12.))
                .text_color(p.muted)
                .line_height(relative(1.5))
                .child(t!(access.tokens_note)),
        );
        if let Some(token) = &self.new_token {
            let t = token.clone();
            card = card.child(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.read_only)
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div().text_size(px(12.)).text_color(p.ok).child(t!(access.token_created)),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_family("monospace")
                            .whitespace_normal()
                            .child(token.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(ui::button(
                                "token-copy",
                                p,
                                Kind::Normal,
                                Some(IconName::Copy),
                                t!(common.copy),
                                Self::on(cx, move |this, _, cx| {
                                    let _ = this.shell.update(cx, |s, cx| {
                                        s.copy_text(&t, t!(access.token_copied), cx)
                                    });
                                }),
                            ))
                            .child(ui::button(
                                "token-done",
                                p,
                                Kind::Normal,
                                None,
                                t!(common.done),
                                Self::on(cx, |this, _, cx| {
                                    this.new_token = None;
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }
        card = card.children(self.tokens.iter().map(|t| {
            let id = t.id.clone();
            let used = match t.last_used {
                Some(at) => t!(access.token_used, when = crate::fmt::ago(at)),
                None => t!(access.token_unused).to_string(),
            };
            ui::row_divider(p)
                .pt(px(10.))
                .flex()
                .when(compact, |d| d.flex_col())
                .when(!compact, |d| d.items_center())
                .gap(px(10.))
                .child(
                    div()
                        .when(!compact, |d| d.flex_1())
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .max_w_full()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(t.name.clone()),
                                )
                                .when(t.read_only, |d| {
                                    d.child(ui::tag(t!(access.read_only_tag), p.muted, p.read_only))
                                }),
                        )
                        .child(div().text_size(px(12.)).text_color(p.muted).child(t!(
                            access.token_line,
                            created = crate::fmt::when(t.created),
                            used = used
                        ))),
                )
                .child(
                    ui::button(
                        SharedString::from(format!("token-revoke-{}", t.id)),
                        p,
                        Kind::Danger,
                        None,
                        t!(access.revoke),
                        Self::on(cx, move |this, _, cx| this.revoke_token(id.clone(), cx)),
                    )
                    .when(compact, |d| d.self_start()),
                )
        }));
        card.child(
            ui::row_divider(p)
                .pt(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .when(compact, |d| d.flex_col())
                        .gap(px(8.))
                        .child(
                            div()
                                .when(!compact, |d| d.flex_1())
                                .min_w_0()
                                .child(Input::new(&self.token_name)),
                        )
                        .child(ui::button(
                            "token-create",
                            p,
                            Kind::Normal,
                            Some(IconName::Plus),
                            t!(access.create),
                            Self::on(cx, |this, window, cx| this.create_token(window, cx)),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(Switch::new("token-ro").checked(self.token_read_only).on_click(
                            cx.listener(|this, v: &bool, _, cx| {
                                this.token_read_only = *v;
                                cx.notify();
                            }),
                        ))
                        .child(div().text_size(px(13.)).child(t!(access.read_only))),
                )
                .when_some(self.token_error.clone(), |d, e| {
                    d.child(div().text_size(px(12.)).text_color(p.danger).child(e))
                }),
        )
    }
}
