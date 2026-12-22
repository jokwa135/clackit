//! Persistent settings and live RustyFiles theme + font sync.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default)]
pub struct SyncedTheme {
    pub window_bg: Option<u32>,
    pub sidebar_bg: Option<u32>,
    pub tile_bg: Option<u32>,
    pub tile_hover: Option<u32>,
    pub border: Option<u32>,
    pub divider: Option<u32>,
    pub text: Option<u32>,
    pub text_secondary: Option<u32>,
    pub text_tertiary: Option<u32>,
    pub accent: Option<u32>,
    pub accent_text: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum KeyboardLayout {
    #[default]
    Sixty,
    SixtyFive,
    SeventyFive,
    Tkl,
    Full,
}

impl KeyboardLayout {
    pub const ALL: &'static [Self] = &[
        Self::Sixty,
        Self::SixtyFive,
        Self::SeventyFive,
        Self::Tkl,
        Self::Full,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sixty => "60%",
            Self::SixtyFive => "65%",
            Self::SeventyFive => "75%",
            Self::Tkl => "TKL",
            Self::Full => "Full",
        }
    }

    pub fn default_size(self) -> (f32, f32) {
        match self {
            Self::Sixty => (436.0, 386.0),
            Self::SixtyFive => (466.0, 386.0),
            Self::SeventyFive => (480.0, 418.0),
            Self::Tkl => (554.0, 424.0),
            Self::Full => (668.0, 424.0),
        }
    }

    pub fn min_size(self) -> (f32, f32) {
        match self {
            Self::Sixty => (410.0, 360.0),
            Self::SixtyFive => (436.0, 360.0),
            Self::SeventyFive => (450.0, 390.0),
            Self::Tkl => (510.0, 396.0),
            Self::Full => (600.0, 396.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BoardMod {
    #[default]
    Stock,
    Foam,
    Tape,
    Hollow,
}

impl BoardMod {
    pub const ALL: &'static [Self] = &[Self::Stock, Self::Foam, Self::Tape, Self::Hollow];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stock => "Stock",
            Self::Foam => "Foam",
            Self::Tape => "Tape",
            Self::Hollow => "Hollow",
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Stock => 0,
            Self::Foam => 1,
            Self::Tape => 2,
            Self::Hollow => 3,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Foam,
            2 => Self::Tape,
            3 => Self::Hollow,
            _ => Self::Stock,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MouseClickMode {
    #[default]
    Off,
    Micro,
    Tactile,
    Crisp,
}

impl MouseClickMode {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Micro, Self::Tactile, Self::Crisp];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Micro => "MX Master",
            Self::Tactile => "Rival 3",
            Self::Crisp => "ASUS",
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Micro => 1,
            Self::Tactile => 2,
            Self::Crisp => 3,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Micro,
            2 => Self::Tactile,
            3 => Self::Crisp,
            _ => Self::Off,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub pack_id: String,
    /// Master volume (0.0 ..= 1.0, default 0.55; maps internally to 0..2.0x gain)
    pub volume: f32,
    /// Spatial stereo width (0.0 ..= 1.0, default 0.60)
    pub stereo: f32,
    /// Key-up release level relative to key-down (0.0 ..= 1.0, default 0.75)
    pub release_gain: f32,
    /// Global pitch tune (-0.15 ..= +0.15, default 0.0)
    pub pitch: f32,
    pub minimize_to_tray: bool,
    pub dark_mode: bool,
    pub layout: KeyboardLayout,
    pub board_mod: BoardMod,
    pub stabilizer_pack: Option<String>,
    pub mouse_clicks: MouseClickMode,
    pub auto_pause_fullscreen: bool,
    pub show_wpm: bool,
    pub launch_at_startup: bool,
    pub window_w: Option<f32>,
    pub window_h: Option<f32>,

    #[serde(skip)]
    pub synced_font: Option<String>,
    #[serde(skip)]
    pub synced_theme: Option<SyncedTheme>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            pack_id: "c-mx-black-abs".into(),
            volume: 0.55,
            stereo: 0.60,
            release_gain: 0.75,
            pitch: 0.0,
            minimize_to_tray: true,
            dark_mode: true,
            layout: KeyboardLayout::Sixty,
            board_mod: BoardMod::Stock,
            stabilizer_pack: None,
            mouse_clicks: MouseClickMode::Off,
            auto_pause_fullscreen: false,
            show_wpm: true,
            launch_at_startup: false,
            window_w: None,
            window_h: None,
            synced_font: None,
            synced_theme: None,
        }
    }
}

pub fn custom_packs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("packs")
}

#[cfg(windows)]
pub fn set_launch_at_startup(enabled: bool) -> Result<()> {
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    };
    use windows_core::w;

    unsafe {
        let mut hkey = Default::default();
        let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let st = RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_SET_VALUE, &mut hkey);
        if st.is_err() {
            anyhow::bail!("RegOpenKeyExW failed: {:?}", st);
        }
        let val_name = w!("CLACKit");
        let res = if enabled {
            let exe = std::env::current_exe()?;
            let quoted = format!("\"{}\"", exe.to_string_lossy());
            let wide: Vec<u16> = quoted.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, val_name, Some(REG_OPTION_NON_VOLATILE.0), REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(hkey, val_name)
        };
        let _ = RegCloseKey(hkey);
        if enabled && res.is_err() {
            anyhow::bail!("RegSetValueExW failed: {:?}", res);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn set_launch_at_startup(_enabled: bool) -> Result<()> {
    Ok(())
}

#[cfg(windows)]
pub fn is_launch_at_startup() -> bool {
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows_core::w;

    unsafe {
        let mut hkey = Default::default();
        let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_QUERY_VALUE, &mut hkey).is_err() {
            return false;
        }
        let ok = RegQueryValueExW(hkey, w!("CLACKit"), None, None, None, None).is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}

#[cfg(not(windows))]
pub fn is_launch_at_startup() -> bool {
    false
}

pub fn default_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("clackit")
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library").join("Application Support").join("CLACKit"))
            .unwrap_or_else(|| PathBuf::from("."))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("clackit")
    }
}

fn rustyfiles_config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        let rf = base.join("rustyfiles");
        rf.is_dir().then_some(rf)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

impl Settings {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("settings.json");
        let mut s: Self = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        s.volume = s.volume.clamp(0.0, 1.0);
        s.apply_rustyfiles_theme_sync();
        s
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let bytes = serde_json::to_vec_pretty(self)?;
        std::fs::write(data_dir.join("settings.json"), bytes)?;
        Ok(())
    }

    pub fn apply_rustyfiles_theme_sync(&mut self) {
        let Some(rf_dir) = rustyfiles_config_dir() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(rf_dir.join("settings.toml")) else {
            return;
        };
        let mut theme_folder = String::new();
        let mut accent_override: Option<u32> = None;

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
                continue;
            }
            let Some((k, raw_v)) = line.split_once('=') else {
                continue;
            };
            let v = raw_v.trim().trim_matches('"').trim_matches('\'');
            match k.trim() {
                "theme_mode" | "appearance" => {
                    if v.eq_ignore_ascii_case("light") {
                        self.dark_mode = false;
                    } else if v.eq_ignore_ascii_case("dark") {
                        self.dark_mode = true;
                    }
                }
                "theme" if !v.is_empty() => theme_folder = v.to_string(),
                "font_family" | "ui_font" if !v.is_empty() => {
                    self.synced_font = Some(v.to_string());
                }
                "accent_color" if !v.is_empty() => {
                    accent_override = parse_rgba_hex(v);
                }
                _ => {}
            }
        }

        if !theme_folder.is_empty() {
            let tpath = rf_dir.join("themes").join(&theme_folder).join("theme.toml");
            if let Ok(ttext) = std::fs::read_to_string(tpath) {
                let mut st = parse_theme_toml(&ttext, self.dark_mode);
                if accent_override.is_some() {
                    st.accent = accent_override;
                }
                self.synced_theme = Some(st);
            }
        } else if let Some(ac) = accent_override {
            let st = self.synced_theme.get_or_insert_with(SyncedTheme::default);
            st.accent = Some(ac);
        }
    }
}

fn parse_rgba_hex(s: &str) -> Option<u32> {
    let hex = s.trim().trim_start_matches('#');
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok().map(|rgb| (rgb << 8) | 0xFF),
        8 => u32::from_str_radix(hex, 16).ok(),
        _ => None,
    }
}

fn parse_theme_toml(text: &str, dark: bool) -> SyncedTheme {
    let want = if dark { "[dark]" } else { "[light]" };
    let mut in_section = false;
    let mut out = SyncedTheme::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_section = line.eq_ignore_ascii_case(want);
            continue;
        }
        if !in_section {
            continue;
        }
        let Some((k, raw_v)) = line.split_once('=') else {
            continue;
        };
        let v = raw_v.trim().trim_matches('"').trim_matches('\'');
        let Some(c) = parse_rgba_hex(v) else {
            continue;
        };
        match k.trim() {
            "window_bg" => out.window_bg = Some(c),
            "sidebar_bg" => out.sidebar_bg = Some(c),
            "tile_bg" => out.tile_bg = Some(c),
            "tile_hover" => out.tile_hover = Some(c),
            "border" => out.border = Some(c),
            "divider" => out.divider = Some(c),
            "text" => out.text = Some(c),
            "text_secondary" => out.text_secondary = Some(c),
            "text_tertiary" => out.text_tertiary = Some(c),
            "accent" => out.accent = Some(c),
            "accent_text" => out.accent_text = Some(c),
            _ => {}
        }
    }
    out
}
