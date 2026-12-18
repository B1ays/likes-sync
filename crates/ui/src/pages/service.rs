use gpui_kit::*;
use likes_core::config::Settings;
use likes_core::model::Platform;

use crate::palette::Palette;
use crate::shell::Shell;

pub struct ServiceInputs {}

impl ServiceInputs {
    pub fn new(_st: &Settings, _window: &mut Window, _cx: &mut Context<Shell>) -> Self {
        Self {}
    }
    pub fn sync(&mut self, _st: &Settings, _cx: &mut Context<Shell>) {}
}

pub fn render(_s: &mut Shell, pl: Platform, p: &Palette, _window: &mut Window, _cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    super::frame().child(super::header(p, pl.title(), "", vec![]))
}
