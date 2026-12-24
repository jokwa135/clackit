//! Persistent settings, launch-at-login, and RustyFiles theme sync.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::pack::DEFAULT_PACK;

/// Starts CLACKit without showing its window. Launch-at-login entries pass this.
pub const TRAY_ARG: &str = "--tray";

#[derive(Clone, Debug, Default)]
pub struct SyncedTheme {
    pub window_bg: Option<u32>,
    pub sidebar_bg: Option<u32>,
    pub border: Option<u32>,
    pub divider: Option<u32>,
    pub text: Option<u32>,
    pub text_secondary: Option<u32>,
    pub text_tertiary: Option<u32>,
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
    /// Blurred see-through window instead of a solid one (Windows only)
    pub glass: bool,
    pub launch_at_startup: bool,
    pub window_w: Option<f32>,
    pub window_h: Option<f32>,

    #[serde(skip)]
    pub synced_theme: Option<SyncedTheme>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            pack_id: DEFAULT_PACK.into(),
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
            glass: false,
            launch_at_startup: false,
            window_w: None,
            window_h: None,
            synced_theme: None,
        }
    }
}

pub fn custom_packs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("packs")
}

#[cfg(windows)]
mod startup {
    use std::path::Path;

    use anyhow::{Result, bail};
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows_core::{PCWSTR, w};

    use super::TRAY_ARG;

    const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const VALUE: PCWSTR = w!("CLACKit");

    fn read() -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut bytes = size_of_val(&buf) as u32;
        // SAFETY: `buf` outlives the call and `bytes` holds its exact size.
        let st = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                VALUE,
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if st.is_err() {
            return None;
        }
        let len = (bytes as usize / 2).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    fn write(exe: &Path) -> Result<()> {
        let cmd = format!("\"{}\" {TRAY_ARG}", exe.display());
        let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a live, NUL-terminated buffer of the size passed.
        let st = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                VALUE,
                REG_SZ.0,
                Some(wide.as_ptr().cast()),
                (wide.len() * 2) as u32,
            )
        };
        if st.is_err() {
            bail!("could not write the startup entry: {st:?}");
        }
        Ok(())
    }

    pub fn set(enabled: bool) -> Result<()> {
        if enabled {
            return write(&std::env::current_exe()?);
        }
        // SAFETY: both names are static NUL-terminated strings.
        let st = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) };
        if st.is_err() && st != ERROR_FILE_NOT_FOUND {
            bail!("could not remove the startup entry: {st:?}");
        }
        Ok(())
    }

    pub fn is_enabled() -> bool {
        read().is_some()
    }

    /// Entries written before `--tray` existed open the window at every login. Update them, but
    /// only when they point at this executable.
    pub fn upgrade_entry() {
        let (Some(cur), Ok(exe)) = (read(), std::env::current_exe()) else {
            return;
        };
        if cur.trim().trim_matches('"').eq_ignore_ascii_case(&exe.to_string_lossy()) {
            let _ = write(&exe);
        }
    }
}

#[cfg(not(windows))]
mod startup {
    use std::path::PathBuf;

    use anyhow::{Context, Result};

    use super::TRAY_ARG;

    #[cfg(target_os = "macos")]
    fn entry() -> Option<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(home.join("Library/LaunchAgents/com.jokwa135.clackit.plist"))
    }

    #[cfg(not(target_os = "macos"))]
    fn entry() -> Option<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
        Some(config.join("autostart/clackit.desktop"))
    }

    #[cfg(target_os = "macos")]
    fn contents(exe: &str) -> String {
        let exe = exe.replace('&', "&amp;").replace('<', "&lt;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.jokwa135.clackit</string>
  <key>ProgramArguments</key><array><string>{exe}</string><string>{TRAY_ARG}</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#
        )
    }

    #[cfg(not(target_os = "macos"))]
    fn contents(exe: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName=CLACKit\nExec=\"{exe}\" {TRAY_ARG}\nTerminal=false\n")
    }

    pub fn set(enabled: bool) -> Result<()> {
        let path = entry().context("no home directory")?;
        if enabled {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let exe = std::env::current_exe()?;
            std::fs::write(&path, contents(&exe.to_string_lossy()))?;
        } else if path.exists() {
            std::fs::remove_file(&path)?;
        }
        Ok(())
    }

    pub fn is_enabled() -> bool {
        entry().is_some_and(|p| p.exists())
    }

    pub fn upgrade_entry() {}
}

pub use startup::{
    is_enabled as is_launch_at_startup, set as set_launch_at_startup,
    upgrade_entry as upgrade_startup_entry,
};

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
        let mut s = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .map(Self::from_json_lenient)
            .unwrap_or_default();
        s.volume = s.volume.clamp(0.0, 1.0);
        s.apply_rustyfiles_theme_sync();
        s
    }

    /// Applies saved fields one at a time, so one unreadable value falls back to its default
    /// instead of resetting everything.
    fn from_json_lenient(saved: serde_json::Map<String, serde_json::Value>) -> Self {
        let mut good = serde_json::Map::new();
        for (key, value) in saved {
            let field = serde_json::Map::from_iter([(key.clone(), value.clone())]);
            match serde_json::from_value::<Self>(field.into()) {
                Ok(_) => {
                    good.insert(key, value);
                }
                Err(e) => log::warn!("ignoring saved setting {key}: {e}"),
            }
        }
        serde_json::from_value(good.into()).unwrap_or_default()
    }

    /// Writes to a temporary file first, so a crash cannot leave a half-written settings file.
    pub fn save(&self, data_dir: &Path) -> Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let tmp = data_dir.join("settings.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, data_dir.join("settings.json"))?;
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
                _ => {}
            }
        }

        if !theme_folder.is_empty() {
            let tpath = rf_dir.join("themes").join(&theme_folder).join("theme.toml");
            if let Ok(ttext) = std::fs::read_to_string(tpath) {
                self.synced_theme = Some(parse_theme_toml(&ttext, self.dark_mode));
            }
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
            "border" => out.border = Some(c),
            "divider" => out.divider = Some(c),
            "text" => out.text = Some(c),
            "text_secondary" => out.text_secondary = Some(c),
            "text_tertiary" => out.text_tertiary = Some(c),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bad_value_keeps_the_other_settings() {
        let saved = serde_json::json!({"volume": 0.2, "pack_id": "holy-panda", "layout": "Ninety"});
        let s = Settings::from_json_lenient(saved.as_object().unwrap().clone());
        assert_eq!(s.volume, 0.2);
        assert_eq!(s.pack_id, "holy-panda");
        assert_eq!(s.layout, KeyboardLayout::default());
    }
}
