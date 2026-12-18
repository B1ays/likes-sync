use gpui_kit::*;

use crate::palette::Palette;
use crate::shell::Shell;

pub fn render(_s: &mut Shell, p: &Palette, _cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    super::frame().child(super::header(p, "Хранилище", "", vec![]))
}
