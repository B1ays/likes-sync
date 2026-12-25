//! Shared native caption colors. Palette tokens match the application sidebar,
//! title text and border, regardless of which desktop window is open.
use crate::config::ThemeChoice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChromePalette {
    pub dark: bool,
    pub side: u32,
    pub text: u32,
    pub muted: u32,
    pub border: u32,
    pub divider: u32,
}

impl ChromePalette {
    pub const fn for_choice(choice: ThemeChoice, system_dark: bool) -> Self {
        let dark = match choice.forced_dark() {
            Some(dark) => dark,
            None => system_dark,
        };
        match (choice.is_ember(), dark) {
            (false, false) => Self {
                dark,
                side: 0xF6F7F9,
                text: 0x1B1E24,
                muted: 0x5B6170,
                border: 0xE3E5EA,
                divider: 0xEFF0F3,
            },
            (false, true) => Self {
                dark,
                side: 0x111317,
                text: 0xE7E9EE,
                muted: 0x9AA1AE,
                border: 0x2A2E37,
                divider: 0x252831,
            },
            (true, false) => Self {
                dark,
                side: 0xEFE9E2,
                text: 0x1F1C1A,
                muted: 0x5E544C,
                border: 0xD6CABE,
                divider: 0xE7DFD5,
            },
            (true, true) => Self {
                dark,
                side: 0x1B1816,
                text: 0xFAF6F2,
                muted: 0xB0A499,
                border: 0x47403A,
                divider: 0x352F2B,
            },
        }
    }

    pub const fn caption(self, focused: bool, high_contrast: bool) -> CaptionStyle {
        if high_contrast {
            // Let the operating system choose all three colors in high-contrast mode.
            CaptionStyle { dark: false, colors: None }
        } else {
            CaptionStyle {
                dark: self.dark,
                colors: Some(CaptionColors {
                    background: self.side,
                    foreground: if focused { self.text } else { self.muted },
                    border: if focused { self.border } else { self.divider },
                }),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptionStyle {
    pub dark: bool,
    pub colors: Option<CaptionColors>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptionColors {
    /// Packed RGB, not Windows COLORREF.
    pub background: u32,
    pub foreground: u32,
    pub border: u32,
}

#[cfg(any(test, all(windows, feature = "native")))]
fn colorref(rgb: u32) -> u32 {
    // Native COLORREF is 0x00BBGGRR, unlike the UI's 0xRRGGBB.
    (rgb >> 16 & 0xFF) | (rgb & 0x00FF00) | ((rgb & 0xFF) << 16)
}

/// The Windows implementation is shared by the GPUI window and the small sign-in
/// helper. No style changes, hooks or window-procedure replacements are necessary.
#[cfg(all(windows, feature = "native"))]
pub mod windows {
    use super::{CaptionStyle, colorref};
    use ::windows::UI::ViewManagement::AccessibilitySettings;
    use ::windows::Win32::Foundation::{HWND, RPC_E_CHANGED_MODE};
    use ::windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_TEXT_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
    };
    use ::windows::Win32::System::WinRT::{
        RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
    };

    struct Runtime;
    impl Drop for Runtime {
        fn drop(&mut self) {
            // SAFETY: this guard exists only after a successful initialization
            // on this same thread and outlives its WinRT object.
            unsafe { RoUninitialize() };
        }
    }

    struct Accessibility {
        // Fields drop in declaration order: release the COM object before the apartment.
        settings: AccessibilitySettings,
        _runtime: Runtime,
    }

    impl Accessibility {
        fn new() -> ::windows::core::Result<Self> {
            // SAFETY: keep one balanced reference for the lifetime of this thread.
            // Respect an existing MTA rather than changing the UI apartment.
            unsafe {
                match RoInitialize(RO_INIT_SINGLETHREADED) {
                    Ok(()) => {}
                    Err(e) if e.code() == RPC_E_CHANGED_MODE => {
                        RoInitialize(RO_INIT_MULTITHREADED)?
                    }
                    Err(e) => return Err(e),
                }
            }
            let runtime = Runtime;
            let settings = AccessibilitySettings::new()?;
            Ok(Self { settings, _runtime: runtime })
        }
    }

    // Keep both the WinRT instance and its apartment alive across checks.
    // Reinitializing/uninitializing the apartment per query can invalidate
    // WinRT's activation-factory cache on a previously uninitialized thread.
    thread_local! {
        static ACCESSIBILITY: Option<Accessibility> = Accessibility::new().ok();
    }

    /// Read the managed, boolean WinRT property instead of SPI_GETHIGHCONTRAST's
    /// raw scheme string. On some Windows builds the latter's reported pointer
    /// must not be passed to LocalFree (reproduced as STATUS_HEAP_CORRUPTION).
    pub(super) fn query_high_contrast() -> Option<bool> {
        ACCESSIBILITY.try_with(|a| a.as_ref()?.settings.HighContrast().ok()).ok().flatten()
    }

    /// Preserve the user's native system colors if the setting cannot be read.
    pub fn high_contrast() -> bool {
        query_high_contrast().unwrap_or(true)
    }

    fn set(hwnd: HWND, attr: DWMWINDOWATTRIBUTE, value: u32) -> bool {
        // SAFETY: names below all take a four-byte BOOL or COLORREF. The pointer
        // is valid for this synchronous DWM call; invalid/unsupported HWNDs fail safely.
        unsafe { DwmSetWindowAttribute(hwnd, attr, (&value as *const u32).cast(), 4) }.is_ok()
    }

    /// Set documented DWM attributes only on the caller's own live native window.
    /// Exact RGB caption colors are supported on Windows 11; older builds retain
    /// their native frame (including dark mode where the attribute is supported).
    pub fn apply(hwnd: isize, style: CaptionStyle) -> bool {
        let hwnd = HWND(hwnd as *mut _);
        let _ = set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(style.dark));
        if let Some(colors) = style.colors {
            if set(hwnd, DWMWA_CAPTION_COLOR, colorref(colors.background))
                && set(hwnd, DWMWA_TEXT_COLOR, colorref(colors.foreground))
            {
                return set(hwnd, DWMWA_BORDER_COLOR, colorref(colors.border));
            }
        }
        // Avoid partial color overrides (e.g. unsupported attributes on Win10)
        // or overwriting the user's system high-contrast scheme.
        for attr in [DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_BORDER_COLOR] {
            let _ = set(hwnd, attr, DWMWA_COLOR_DEFAULT);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: u32) -> f64 {
        let linear = |v: u32| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(c >> 16 & 255) + 0.7152 * linear(c >> 8 & 255) + 0.0722 * linear(c & 255)
    }

    #[test]
    fn colors_follow_every_theme_and_focus_with_readable_text() {
        for theme in [
            ThemeChoice::System,
            ThemeChoice::Light,
            ThemeChoice::Dark,
            ThemeChoice::Ember,
            ThemeChoice::EmberLight,
            ThemeChoice::EmberDark,
        ] {
            for system_dark in [false, true] {
                let p = ChromePalette::for_choice(theme, system_dark);
                assert_eq!(p.dark, theme.forced_dark().unwrap_or(system_dark));
                for focused in [false, true] {
                    let style = p.caption(focused, false);
                    let colors = style.colors.unwrap();
                    let bg = luminance(colors.background);
                    let fg = luminance(colors.foreground);
                    let contrast = (bg.max(fg) + 0.05) / (bg.min(fg) + 0.05);
                    assert!(contrast >= 4.5, "{theme:?}, {system_dark}, {focused}: {contrast}");
                    assert_eq!(colors.background, p.side);
                    assert_eq!(colors.foreground, if focused { p.text } else { p.muted });
                }
                assert_eq!(p.caption(true, true), CaptionStyle { dark: false, colors: None });
            }
        }
        assert_eq!(ChromePalette::for_choice(ThemeChoice::EmberDark, false).side, 0x1B1816);
        assert_eq!(ChromePalette::for_choice(ThemeChoice::EmberLight, true).side, 0xEFE9E2);
    }

    #[test]
    fn rgb_is_converted_without_alpha_or_swapping_green() {
        assert_eq!(colorref(0x123456), 0x563412);
        assert_eq!(colorref(0xFF0000), 0x0000FF);
        assert_eq!(colorref(0x1B1816), 0x16181B);
    }

    #[cfg(all(windows, feature = "native"))]
    #[test]
    fn native_caption_on_disposable_hidden_window_keeps_controls() {
        use ::windows::{
            Win32::{
                Foundation::HWND,
                Graphics::Dwm::{
                    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_TEXT_COLOR,
                    DWMWINDOWATTRIBUTE, DwmGetWindowAttribute,
                },
                UI::WindowsAndMessaging::{
                    CreateWindowExW, DestroyWindow, GWL_STYLE, GetWindowLongPtrW, WINDOW_EX_STYLE,
                    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
                },
            },
            core::w,
        };
        struct Fixture(HWND);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }
        // A window created by this test, deliberately never shown or activated.
        let Ok(hwnd) = (unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Title bar fixture"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                200,
                None,
                None,
                None,
                None,
            )
        }) else {
            eprintln!("Native hidden-window fixture unavailable on this window station");
            return;
        };
        let _owned = Fixture(hwnd);
        let before = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) };
        assert_eq!(before & WS_VISIBLE.0 as isize, 0);
        let get = |attr: DWMWINDOWATTRIBUTE| {
            let mut value = 0u32;
            unsafe { DwmGetWindowAttribute(hwnd, attr, (&mut value as *mut u32).cast(), 4) }
                .ok()
                .map(|_| value)
        };
        let mut supported = true;
        // The real accessibility query, not just DWM, must survive repeated calls.
        let available = super::windows::query_high_contrast().is_some();
        eprintln!("Managed accessibility boolean available: {available}");
        for _ in 0..250 {
            let hc = super::windows::high_contrast();
            super::windows::apply(
                hwnd.0 as isize,
                ChromePalette::for_choice(ThemeChoice::EmberDark, true).caption(true, hc),
            );
        }
        for (choice, focused) in [
            (ThemeChoice::EmberDark, true),
            (ThemeChoice::EmberLight, true),
            (ThemeChoice::Dark, false),
            (ThemeChoice::Light, true),
        ] {
            let style = ChromePalette::for_choice(choice, false).caption(focused, false);
            let exact = super::windows::apply(hwnd.0 as isize, style);
            supported &= exact;
            if exact {
                let c = style.colors.unwrap();
                for (attr, expected) in [
                    (DWMWA_CAPTION_COLOR, c.background),
                    (DWMWA_TEXT_COLOR, c.foreground),
                    (DWMWA_BORDER_COLOR, c.border),
                ] {
                    // Some DWM versions support setting colors but do not expose a getter.
                    if let Some(value) = get(attr) {
                        assert_eq!(value, colorref(expected));
                    }
                }
            }
            assert_eq!(unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) }, before);
        }
        super::windows::apply(
            hwnd.0 as isize,
            ChromePalette::for_choice(ThemeChoice::Dark, false).caption(true, true),
        );
        for attr in [DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_BORDER_COLOR] {
            if let Some(value) = get(attr) {
                assert_eq!(value, DWMWA_COLOR_DEFAULT);
            }
        }
        assert_eq!(unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) }, before);
        eprintln!("Exact DWM colors accepted: {supported}; native frame styles unchanged");
    }
}
