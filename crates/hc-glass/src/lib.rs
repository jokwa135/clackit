//! HyperGlass: a refracted, frosted glass backdrop rendered with Direct3D 11, and the 2D canvas
//! the UI is drawn on (Direct2D on Windows, `tiny-skia` elsewhere).

#[cfg(windows)]
pub mod d2d;
#[cfg(windows)]
pub mod gpu;
#[cfg(windows)]
pub mod win32;

#[cfg(not(windows))]
#[path = "skia_canvas.rs"]
pub mod d2d;

/// The UI font, embedded because it is not installed on most computers.
const UI_FONT_DATA: &[u8] = include_bytes!("../../../assets/fonts/GoldmanUI-Regular.ttf");
#[cfg(windows)]
const UI_FONT_FAMILY: &str = "GoldmanUI";

/// Glass optics (0.0..=1.0), matching RustyFiles' HyperGlass settings.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookParams {
    pub frost: f32,
    pub tint: f32,
    pub refraction: f32,
    pub saturation: f32,
}

#[cfg(windows)]
impl Default for LookParams {
    fn default() -> Self {
        Self {
            frost: 0.42,
            tint: 0.32,
            refraction: 0.55,
            saturation: 0.60,
        }
    }
}

/// Appearance of the glass, which always fills the whole window.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassOptions {
    /// Whether to draw the glass at all. Without it the UI has to paint its own background.
    pub enabled: bool,
    pub dark: bool,
    /// DPI scale factor.
    pub scale: f32,
    /// Corner radius in DIPs.
    pub radius: f32,
}
