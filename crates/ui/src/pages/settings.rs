use gpui_kit::*;
use likes_core::config::Settings;

use crate::shell::Shell;

pub struct SettingsPage {
    _shell: WeakEntity<Shell>,
}

impl SettingsPage {
    pub fn new(_st: Settings, shell: WeakEntity<Shell>, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { _shell: shell }
    }
    pub fn server_changed(&mut self, _st: Settings, _cx: &mut Context<Self>) {}
}

impl Render for SettingsPage {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child("Настройки")
    }
}
