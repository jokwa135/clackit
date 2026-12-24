//! Colors and fonts, following RustyFiles' active `theme.toml` when it is installed.

use hc_audio::settings::Settings;
use hc_glass::d2d::Color;

pub const FONT_DISPLAY: &str = "GoldmanUI";
pub const FONT_MONO: &str = "GoldmanUI";

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// Opaque window background, used when the glass is off.
    pub base: Color,
    pub glass_wash: Color,
    pub header_wash: Color,
    pub console_wash: Color,
    pub dropdown_bg: Color,
    pub row_hover: Color,
    pub border: Color,
    pub hairline: Color,
    pub track: Color,
    pub ink: Color,
    pub ink_secondary: Color,
    pub ink_muted: Color,
}

impl Palette {
    pub fn from_settings(s: &Settings) -> Self {
        let dark = s.dark_mode;
        let mut p = Self::neutral(dark);
        if let Some(st) = &s.synced_theme {
            if let Some(c) = st.window_bg {
                p.base = Color::from_rgba_u32(c).with_alpha(1.0);
                p.glass_wash = Color::from_rgba_u32(c).with_alpha(if dark { 0.44 } else { 0.56 });
            }
            if let Some(c) = st.sidebar_bg {
                p.header_wash = Color::from_rgba_u32(c).with_alpha(if dark { 0.52 } else { 0.62 });
            }
            if let Some(c) = st.border {
                p.border = Color::from_rgba_u32(c);
            }
            if let Some(c) = st.divider {
                p.hairline = Color::from_rgba_u32(c);
            }
            if let Some(c) = st.text {
                p.ink = Color::from_rgba_u32(c);
            }
            if let Some(c) = st.text_secondary {
                p.ink_secondary = Color::from_rgba_u32(c);
            }
            if let Some(c) = st.text_tertiary {
                p.ink_muted = Color::from_rgba_u32(c);
            }
        }
        p
    }

    pub fn neutral(dark: bool) -> Self {
        if dark {
            Self {
                base: Color::rgb(0.055, 0.055, 0.060),
                glass_wash: Color::rgba(0.08, 0.08, 0.08, 0.46),
                header_wash: Color::rgba(0.05, 0.05, 0.05, 0.52),
                console_wash: Color::rgba(0.06, 0.06, 0.06, 0.56),
                dropdown_bg: Color::rgba(0.07, 0.07, 0.07, 0.94),
                row_hover: Color::rgba(1.0, 1.0, 1.0, 0.07),
                border: Color::rgba(1.0, 1.0, 1.0, 0.14),
                hairline: Color::rgba(1.0, 1.0, 1.0, 0.09),
                track: Color::rgba(1.0, 1.0, 1.0, 0.15),
                ink: Color::rgba(0.98, 0.98, 0.98, 0.96),
                ink_secondary: Color::rgba(0.76, 0.76, 0.76, 0.88),
                ink_muted: Color::rgba(0.50, 0.50, 0.50, 0.82),
            }
        } else {
            Self {
                base: Color::rgb(0.95, 0.95, 0.955),
                glass_wash: Color::rgba(0.96, 0.96, 0.96, 0.56),
                header_wash: Color::rgba(0.92, 0.92, 0.92, 0.62),
                console_wash: Color::rgba(0.90, 0.90, 0.90, 0.66),
                dropdown_bg: Color::rgba(0.95, 0.95, 0.95, 0.96),
                row_hover: Color::rgba(0.0, 0.0, 0.0, 0.06),
                border: Color::rgba(0.0, 0.0, 0.0, 0.14),
                hairline: Color::rgba(0.0, 0.0, 0.0, 0.09),
                track: Color::rgba(0.0, 0.0, 0.0, 0.14),
                ink: Color::rgba(0.07, 0.07, 0.07, 0.94),
                ink_secondary: Color::rgba(0.30, 0.30, 0.30, 0.88),
                ink_muted: Color::rgba(0.52, 0.52, 0.52, 0.82),
            }
        }
    }
}
