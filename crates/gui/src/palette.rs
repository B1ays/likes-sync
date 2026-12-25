//! Colors from the approved mockups (light and dark).

use gpui_kit::{Hsla, rgb};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub side: Hsla,
    pub surf: Hsla,
    pub border: Hsla,
    pub divider: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub track: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub accent_soft: Hsla,
    pub on_accent: Hsla,
    pub ok: Hsla,
    pub ok_dot: Hsla,
    pub warn: Hsla,
    pub warn_bg: Hsla,
    pub warn_border: Hsla,
    pub danger: Hsla,
    pub danger_bg: Hsla,
    pub danger_border: Hsla,
    /// The button that deletes, under white text in both themes.
    pub delete: Hsla,
    pub switch_off: Hsla,
    pub seg: Hsla,
    pub read_only: Hsla,
    /// Text marked as found.
    pub mark: Hsla,
    pub mark_bg: Hsla,
    pub thumbs: [Hsla; 5],
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

impl Palette {
    pub fn light() -> Self {
        Self {
            bg: c(0xFBFBFC),
            side: c(0xF6F7F9),
            surf: c(0xFFFFFF),
            border: c(0xE3E5EA),
            divider: c(0xEFF0F3),
            text: c(0x1B1E24),
            muted: c(0x5B6170),
            track: c(0xE8EAF0),
            accent: c(0x1F4FD1),
            accent_text: c(0x1F4FD1),
            accent_soft: c(0xEEF2FD),
            on_accent: c(0xFFFFFF),
            ok: c(0x157347),
            ok_dot: c(0x1E8E5A),
            warn: c(0xB54708),
            warn_bg: c(0xFFF6ED),
            warn_border: c(0xF5D3B0),
            danger: c(0xB42318),
            danger_bg: c(0xFDECEA),
            danger_border: c(0xF6CFCA),
            delete: c(0xB42318),
            switch_off: c(0xC9CDD6),
            seg: c(0xEEF0F3),
            read_only: c(0xF6F7F9),
            mark: c(0x1B1E24),
            mark_bg: c(0xFFE9A8),
            thumbs: [c(0xC9D6F2), c(0xE9D3C3), c(0xCFE4D6), c(0xE6D2E8), c(0xD9DCE3)],
        }
    }

    pub fn dark() -> Self {
        Self {
            bg: c(0x15171C),
            side: c(0x111317),
            surf: c(0x1C1F26),
            border: c(0x2A2E37),
            divider: c(0x252831),
            text: c(0xE7E9EE),
            muted: c(0x9AA1AE),
            track: c(0x2A2E37),
            accent: c(0x3B6BEA),
            accent_text: c(0x8DADFF),
            accent_soft: c(0x1E2A4A),
            on_accent: c(0xFFFFFF),
            ok: c(0x4CC38A),
            ok_dot: c(0x3FB27F),
            warn: c(0xF5A35C),
            warn_bg: c(0x2B2118),
            warn_border: c(0x5A3D1F),
            danger: c(0xF97066),
            danger_bg: c(0x3A2023),
            danger_border: c(0x5A2E31),
            delete: c(0xB42318),
            switch_off: c(0x3A3F4A),
            seg: c(0x252831),
            read_only: c(0x181A20),
            mark: c(0xFFE9A8),
            mark_bg: c(0x5C4A16),
            thumbs: [c(0x2C3A5C), c(0x4A3A2F), c(0x2E4536), c(0x45334A), c(0x363A44)],
        }
    }

    pub fn for_dark(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }
}

/// Paints the component theme (already switched to light or dark) with the mockup palette.
pub fn paint_theme(t: &mut gpui_kit::component::Theme, font: &str) {
    let p = Palette::for_dark(t.is_dark());
    t.font_family = font.to_string().into();
    // a visible scrollbar on long pages such as the library
    t.scrollbar_mode = gpui_kit::component::scroll::ScrollbarMode::Always;
    t.background = p.bg;
    // the frame drawn on Linux
    t.window_radius = gpui_kit::px(crate::frame::RADIUS);
    t.window_border = p.border;
    t.foreground = p.text;
    t.border = p.border;
    t.input = p.border;
    t.muted_foreground = p.muted;
    t.primary = p.accent;
    t.primary_hover = p.accent;
    t.primary_foreground = p.on_accent;
    t.ring = p.accent;
    t.switch = p.switch_off;
    t.switch_thumb = p.on_accent;
    t.slider_bar = p.accent;
    t.slider_thumb = p.surf;
    t.popover = p.surf;
    t.popover_foreground = p.text;
    t.list_active = p.accent_soft;
    t.list_hover = p.seg;
    t.accent = p.seg;
    t.accent_foreground = p.text;
}
