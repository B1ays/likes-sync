//! Standard palettes and Ember, adapted from B1ays/luci-theme-ember.
//! Ember design tokens from htdocs/luci-static/ember/ember.css (Apache-2.0).

use gpui_kit::{Hsla, px, rgb};
use likes_core::config::ThemeChoice;

#[derive(Clone, Copy)]
pub struct Palette {
    pub ember: bool,
    pub viewer_bg: Hsla,
    pub accent_hover: Hsla,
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
    /// Destructive action under white text, independent of the primary accent.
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
            ember: false,
            viewer_bg: c(0xE6E8EC),
            accent_hover: c(0x1F4FD1),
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
            ember: false,
            viewer_bg: c(0x0C0D10),
            accent_hover: c(0x3B6BEA),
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

    pub fn ember_light() -> Self {
        Self {
            ember: true,
            viewer_bg: c(0xEBE4DC),
            accent_hover: c(0x964E00),
            bg: c(0xF5F0EB),
            side: c(0xEFE9E2),
            surf: c(0xFFFDFB),
            border: c(0xD6CABE),
            divider: c(0xE7DFD5),
            text: c(0x1F1C1A),
            muted: c(0x5E544C),
            track: c(0xE6DDD3),
            accent: c(0xB05E00),
            accent_text: c(0x9E5300),
            accent_soft: c(0xF7ECDC),
            on_accent: c(0xFFFFFF),
            ok: c(0x257A3D),
            ok_dot: c(0x257A3D),
            warn: c(0x9E5300),
            warn_bg: c(0xFDF3DF),
            warn_border: c(0xD6CABE),
            danger: c(0xC62828),
            danger_bg: c(0xFCEAE6),
            danger_border: c(0xEAC4B9),
            delete: c(0xB42318),
            switch_off: c(0x8F8175),
            seg: c(0xF0E9E1),
            read_only: c(0xFAF7F4),
            mark: c(0x1F1C1A),
            mark_bg: c(0xF7D6A9),
            thumbs: [c(0xE6DDD3), c(0xF7ECDC), c(0xE5F4E9), c(0xF0E9E1), c(0xEBE4DC)],
        }
    }

    pub fn ember_dark() -> Self {
        Self {
            ember: true,
            viewer_bg: c(0x161412),
            accent_hover: c(0xFFA51F),
            bg: c(0x1F1C1A),
            side: c(0x1B1816),
            surf: c(0x2A2522),
            border: c(0x47403A),
            divider: c(0x352F2B),
            text: c(0xFAF6F2),
            muted: c(0xB0A499),
            track: c(0x3E3833),
            accent: c(0xEC9109),
            accent_text: c(0xFFA51F),
            accent_soft: c(0x362C22),
            on_accent: c(0x1F1C1A),
            ok: c(0x4CAF50),
            ok_dot: c(0x4CAF50),
            warn: c(0xFFB300),
            warn_bg: c(0x332919),
            warn_border: c(0x54402A),
            danger: c(0xFF8677),
            danger_bg: c(0x422725),
            danger_border: c(0x75423C),
            delete: c(0xB42318),
            switch_off: c(0x47403A),
            seg: c(0x332E2A),
            read_only: c(0x25211E),
            mark: c(0xFFB84D),
            mark_bg: c(0x473522),
            thumbs: [c(0x3E3833), c(0x362C22), c(0x1D2E20), c(0x332E2A), c(0x25211E)],
        }
    }

    pub fn for_choice(choice: ThemeChoice, system_dark: bool) -> Self {
        let dark = choice.forced_dark().unwrap_or(system_dark);
        if choice.is_ember() {
            if dark { Self::ember_dark() } else { Self::ember_light() }
        } else {
            Self::for_dark(dark)
        }
    }

    pub fn card_radius(&self) -> f32 {
        if self.ember { 16. } else { 10. }
    }
    pub fn button_radius(&self) -> f32 {
        if self.ember { 20. } else { 7. }
    }
    pub fn nav_radius(&self) -> f32 {
        if self.ember { 18. } else { 7. }
    }
    pub fn segment_radius(&self) -> f32 {
        if self.ember { 14. } else { 6. }
    }

    pub fn selected_bg(&self) -> Hsla {
        if self.ember { self.accent_soft } else { self.surf }
    }

    pub fn item_text(&self, selected: bool) -> Hsla {
        if !selected {
            self.muted
        } else if self.ember {
            self.accent_text
        } else {
            self.text
        }
    }

    pub fn for_dark(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }
}

/// Paints the component theme (already switched to light or dark) with the mockup palette.
pub fn paint_theme(t: &mut gpui_kit::component::Theme, font: &str, choice: ThemeChoice) {
    let p = Palette::for_choice(choice, t.is_dark());
    t.font_family = font.to_string().into();
    // a visible scrollbar on long pages such as the library
    t.scrollbar_mode = gpui_kit::component::scroll::ScrollbarMode::Always;
    t.background = p.bg;
    // The frame drawn on Linux uses the same border as the page.
    t.window_radius = px(crate::frame::RADIUS);
    t.window_border = p.border;
    t.foreground = p.text;
    t.border = p.border;
    t.input = p.border;
    t.muted_foreground = p.muted;
    t.primary = p.accent;
    t.primary_hover = p.accent_hover;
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
    // GPUI reloads the colours on a switch, but retains the previous corner sizes.
    t.radius = px(if p.ember { 10. } else { 6. });
    t.radius_lg = px(if p.ember { 16. } else { 8. });
    if p.ember {
        let dark = t.is_dark();
        t.primary_active = p.accent_hover;
        t.button_primary = p.accent;
        t.button_primary_active = p.accent_hover;
        t.button_primary_hover = p.accent_hover;
        t.button_primary_foreground = p.on_accent;
        t.button = p.surf;
        t.button_active = p.accent_soft;
        t.button_hover = p.seg;
        t.button_foreground = p.text;
        t.secondary = p.seg;
        t.secondary_hover = p.accent_soft;
        t.secondary_active = p.accent_soft;
        t.secondary_foreground = p.text;
        t.button_secondary = p.seg;
        t.button_secondary_active = p.accent_soft;
        t.button_secondary_hover = p.accent_soft;
        t.button_secondary_foreground = p.text;
        t.input = c(if dark { 0x8C8076 } else { 0x8F8175 });
        t.muted = p.seg;
        t.colors.list = p.surf;
        t.list_even = p.bg;
        t.list_head = p.seg;
        t.list_active_border = p.accent;
        t.list_highlight_foreground = p.accent_text;
        t.link = p.accent_text;
        t.link_active = p.accent_text;
        t.link_hover = p.accent_hover;
        t.caret = p.accent_text;
        t.selection = p.accent_soft;
        t.scrollbar = p.side;
        t.scrollbar_thumb = c(if dark { 0x7E7369 } else { 0x82756B });
        t.scrollbar_thumb_hover = c(if dark { 0xABA096 } else { 0x6E6258 });
        t.danger = p.danger;
        t.success = p.ok;
        t.warning = p.warn;
        t.info = p.accent;
        t.danger_foreground = p.on_accent;
        t.success_foreground = p.on_accent;
        t.warning_foreground = p.on_accent;
        t.info_foreground = p.on_accent;
        t.button_danger = p.danger;
        t.button_success = p.ok;
        t.button_warning = p.warn;
        t.button_info = p.accent;
        t.button_danger_foreground = p.on_accent;
        t.button_success_foreground = p.on_accent;
        t.button_warning_foreground = p.on_accent;
        t.button_info_foreground = p.on_accent;
    }
}

#[cfg(test)]
mod tests {
    use super::{Palette, c};
    use gpui_kit::{Hsla, Rgba};
    use likes_core::config::ThemeChoice;

    fn luminance(color: Hsla) -> f32 {
        let rgb = Rgba::from(color);
        let linear =
            |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn switching_back_restores_component_corners() {
        let mut theme = gpui_kit::component::Theme::default();
        let original = (theme.radius, theme.radius_lg);
        super::paint_theme(&mut theme, "Inter", ThemeChoice::Ember);
        assert_ne!((theme.radius, theme.radius_lg), original);
        super::paint_theme(&mut theme, "Inter", ThemeChoice::System);
        assert_eq!((theme.radius, theme.radius_lg), original);
    }

    #[test]
    fn original_ember_tokens_and_modes_are_distinct() {
        assert_eq!(Palette::for_choice(ThemeChoice::EmberDark, false).accent, c(0xEC9109));
        assert_eq!(Palette::for_choice(ThemeChoice::EmberLight, true).accent, c(0xB05E00));
        assert_eq!(Palette::for_choice(ThemeChoice::Ember, true).bg, c(0x1F1C1A));
        assert_eq!(Palette::for_choice(ThemeChoice::Ember, false).bg, c(0xF5F0EB));
        assert_eq!(Palette::for_choice(ThemeChoice::Dark, false).accent, c(0x3B6BEA));
        assert_eq!(Palette::for_choice(ThemeChoice::Light, true).accent, c(0x1F4FD1));
        assert_eq!(Palette::ember_dark().card_radius(), 16.);
        assert_eq!(Palette::dark().card_radius(), 10.);
    }

    #[test]
    fn ember_text_and_primary_buttons_are_readable() {
        for p in [Palette::ember_light(), Palette::ember_dark()] {
            assert!(contrast(p.text, p.bg) >= 4.5);
            assert!(contrast(p.muted, p.surf) >= 4.5);
            assert!(contrast(p.accent_text, p.accent_soft) >= 4.5);
            assert!(contrast(p.on_accent, p.accent) >= 4.5);
            assert!(contrast(p.on_accent, p.accent_hover) >= 4.5);
            assert!(contrast(p.danger, p.danger_bg) >= 4.5);
            assert!(contrast(c(0xFFFFFF), p.delete) >= 4.5);
            assert!(contrast(p.mark, p.mark_bg) >= 4.5);
        }
    }
}
