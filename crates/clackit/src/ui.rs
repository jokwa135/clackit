//! Native Direct2D + HyperGlass responsive UI for CLACKit.
//! Supports 60%, 65%, 75%, TKL, and Full layouts, resizable window geometry,
//! crisp vector Backspace icon, dark-stem contrast lifting, real stereo oscilloscope,
//! clickable 3D hero keycap, and clean Settings overlay.

use hc_audio::mixer::WAVE_SLOTS;
use hc_audio::pack::{PackEntry, SwitchCategory};
use hc_audio::settings::{BoardMod, KeyboardLayout, MouseClickMode, Settings};
use hc_glass::d2d::{Canvas, Color, FontWeight, TextAlign};

use crate::motion::MotionState;
use crate::theme::{FONT_DISPLAY, FONT_MONO, Palette};

pub const WIN_RADIUS: f32 = 14.0;
pub const MAX_WIN_W: f32 = 1100.0;
pub const MAX_WIN_H: f32 = 760.0;

/// `(x, y, w, h)` in DIPs. Hit testing, hover effects and drawing all share the rectangles below.
pub type UiRect = (f32, f32, f32, f32);
pub const HERO_RECT: UiRect = (16.0, 46.0, 44.0, 44.0);
pub const PICKER_RECT: UiRect = (68.0, 46.0, 204.0, 44.0);
pub const DROPDOWN_ROW_H: f32 = 30.0;
/// Closing to the tray only works where there is a tray icon.
const HAS_TRAY: bool = cfg!(windows);
/// Only the Windows renderer can draw what is behind the window.
pub const HAS_GLASS: bool = cfg!(windows);

const ICON_BASE_BGRA: &[u8] = include_bytes!("../assets/icon-base-128.bgra");
const ICON_FRAME_BGRA: &[u8] = include_bytes!("../assets/icon-frame-128.bgra");
const ICON_CAP_BGRA: &[u8] = include_bytes!("../assets/icon-cap-128.bgra");
const ICON_GLOW_MASK: &[u8] = include_bytes!("../assets/icon-glow-128.alpha");
const ICON_DIM: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterTab {
    All,
    Category(SwitchCategory),
}

impl FilterTab {
    pub const TABS: &'static [Self] = &[
        Self::All,
        Self::Category(SwitchCategory::Linear),
        Self::Category(SwitchCategory::Tactile),
        Self::Category(SwitchCategory::Clicky),
        Self::Category(SwitchCategory::Topre),
        Self::Category(SwitchCategory::Custom),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Category(c) => c.label(),
        }
    }

    pub fn matches(self, cat: SwitchCategory) -> bool {
        match self {
            Self::All => true,
            Self::Category(c) => c == cat,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderId {
    Volume,
    Stereo,
    Release,
    Pitch,
}

impl SliderId {
    pub const ALL: &'static [Self] = &[Self::Volume, Self::Stereo, Self::Release, Self::Pitch];

    pub fn index(self) -> usize {
        match self {
            Self::Volume => 0,
            Self::Stereo => 1,
            Self::Release => 2,
            Self::Pitch => 3,
        }
    }

    pub fn default_frac(self) -> f32 {
        match self {
            Self::Volume => 0.55,
            Self::Stereo => 0.60,
            Self::Release => 0.75,
            Self::Pitch => 0.50,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRole {
    Alpha,
    Modifier,
    Accent,
}

#[derive(Clone, Copy, Debug)]
pub struct KeySpec {
    pub code: &'static str,
    pub label: &'static str,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub nx: f32,
    pub ny: f32,
    pub role: KeyRole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    Settings,
    About,
}

impl SettingsTab {
    pub const ALL: &'static [Self] = &[Self::Settings, Self::About];

    pub fn label(self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::About => "About",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HitTarget {
    TitlebarDrag,
    SettingsToggle,
    PowerToggle,
    Minimize,
    Close,
    HeroKeycap,
    SwitchPicker,
    Keycap(&'static str, f32, f32),
    Slider(SliderId),
    TestButton,
    TrayToggle,
    DropdownTab(usize),
    DropdownPack(String),
    DropdownBackdrop,
    SettingsTab(SettingsTab),
    SettingsLayout(KeyboardLayout),
    SettingsBoardMod(BoardMod),
    SettingsStabilizer,
    SettingsMouse(MouseClickMode),
    SettingsImportSound,
    SettingsOpenPacks,
    SettingsStartup,
    SettingsAutoPause,
    SettingsShowWpm,
    SettingsGlass,
    SettingsStarGithub,
    SettingsBuyCoffee,
    SettingsBackdrop,
    None,
}

pub struct ClackUi {
    pub win_w: f32,
    pub win_h: f32,
    pub layout: KeyboardLayout,
    pub filter: FilterTab,
    pub dropdown_open: bool,
    pub settings_open: bool,
    pub settings_tab: SettingsTab,
    pub fullscreen_paused: bool,
    pub dropdown_scroll: f32,
    pub dropdown_focus: Option<usize>,
    pub hover_x: f32,
    pub hover_y: f32,
    pub pressed_btn: Option<HitTarget>,
    pub packs: Vec<PackEntry>,
    pub keys: Vec<KeySpec>,
    pub well_rect: UiRect,
}

impl ClackUi {
    pub fn new(layout: KeyboardLayout, w: f32, h: f32, packs: Vec<PackEntry>) -> Self {
        let mut ui = Self {
            win_w: w,
            win_h: h,
            layout,
            filter: FilterTab::All,
            dropdown_open: false,
            settings_open: false,
            settings_tab: SettingsTab::Settings,
            fullscreen_paused: false,
            dropdown_scroll: 0.0,
            dropdown_focus: None,
            hover_x: -100.0,
            hover_y: -100.0,
            pressed_btn: None,
            packs,
            keys: Vec::new(),
            well_rect: (20.0, 106.0, w - 40.0, h - 252.0),
        };
        ui.rebuild_keyboard();
        ui
    }

    pub fn set_layout_and_size(&mut self, layout: KeyboardLayout, w: f32, h: f32) {
        self.layout = layout;
        self.win_w = w;
        self.win_h = h;
        self.rebuild_keyboard();
    }

    fn rebuild_keyboard(&mut self) {
        let (case_x, case_y, case_w, case_h) = self.case_rect();
        let well_x = case_x + 6.0;
        let well_y = case_y + 6.0;
        let well_w = case_w - 12.0;
        let well_h = case_h - 14.0;
        self.well_rect = (well_x, well_y, well_w, well_h);
        self.keys = build_keyboard_layout(self.layout, well_x, well_y, well_w, well_h);
    }

    pub fn find_pack(&self, id: &str) -> Option<&PackEntry> {
        self.packs.iter().find(|p| p.id == id)
    }

    fn titlebar_btn_rect(&self, from_right: f32) -> UiRect {
        (self.win_w - 32.0 - from_right * 26.0, 7.0, 24.0, 24.0)
    }

    pub fn close_rect(&self) -> UiRect {
        self.titlebar_btn_rect(0.0)
    }

    pub fn minimize_rect(&self) -> UiRect {
        self.titlebar_btn_rect(1.0)
    }

    pub fn gear_rect(&self) -> UiRect {
        self.titlebar_btn_rect(2.0)
    }

    pub fn test_rect(&self) -> UiRect {
        (16.0, self.win_h - 30.0, 82.0, 24.0)
    }

    fn tray_rect(&self) -> UiRect {
        (self.win_w - 154.0, self.win_h - 30.0, 62.0, 24.0)
    }

    /// Outer keyboard case.
    fn case_rect(&self) -> UiRect {
        (14.0, 100.0, (self.win_w - 28.0).max(200.0), (self.win_h - 238.0).max(110.0))
    }

    /// The stabilizer choice `step` places away. `None` means matching the main pack, and sits
    /// before the first and after the last pack.
    pub fn step_stabilizer(&self, current: Option<&str>, step: isize) -> Option<String> {
        let slots = self.packs.len() as isize + 1;
        let slot = current
            .and_then(|id| self.packs.iter().position(|p| p.id == id))
            .map_or(0, |i| i as isize + 1);
        let next = (slot + step).rem_euclid(slots);
        (next > 0).then(|| self.packs[next as usize - 1].id.clone())
    }

    pub fn power_center(&self) -> (f32, f32) {
        (self.win_w - 34.0, 68.0)
    }

    pub fn win_diag(&self) -> f32 {
        self.win_w.hypot(self.win_h)
    }

    pub fn key_plate_pos(&self, code: &str) -> Option<(f32, f32)> {
        self.keys
            .iter()
            .find(|k| k.code == code)
            .map(|k| (k.nx, k.ny))
            .or(Some((0.5, 0.5)))
    }

    pub fn dropdown_rect(&self) -> UiRect {
        let dw = (self.win_w - 32.0).min(420.0);
        let dh = (self.win_h - 130.0).clamp(180.0, 256.0);
        (16.0, 98.0, dw, dh)
    }

    pub fn tab_rect_in(&self, idx: usize) -> UiRect {
        let (dx, dy, dw, _) = self.dropdown_rect();
        let pad = 8.0;
        let inner_w = dw - pad * 2.0;
        let slot_w = inner_w / FilterTab::TABS.len() as f32;
        (dx + pad + idx as f32 * slot_w, dy + 6.0, slot_w - 3.0, 22.0)
    }

    pub fn settings_rect(&self) -> UiRect {
        let sw = (self.win_w - 32.0).min(410.0);
        let sh = 310.0;
        let sx = ((self.win_w - sw) * 0.5).max(16.0);
        (sx, 42.0, sw, sh)
    }

    /// Segmented `Settings | About` pill in the overlay header.
    pub fn settings_tab_rect(&self, idx: usize) -> UiRect {
        let (sx, sy, sw, _) = self.settings_rect();
        let tab_w = 60.0;
        let gap = 3.0;
        let total = tab_w * 2.0 + gap;
        let x0 = sx + sw - 14.0 - total;
        (x0 + idx as f32 * (tab_w + gap), sy + 8.0, tab_w, 22.0)
    }

    /// The part of a settings row right of its label, split into `count` equal buttons.
    fn settings_row_rect(&self, row_y: f32, h: f32, count: usize, gap: f32, idx: usize) -> UiRect {
        let (sx, sy, sw, _) = self.settings_rect();
        let w = (sw - 110.0 - gap * (count - 1) as f32) / count as f32;
        (sx + 96.0 + idx as f32 * (w + gap), sy + row_y, w, h)
    }

    pub fn layout_seg_rect(&self, idx: usize) -> UiRect {
        self.settings_row_rect(50.0, 26.0, KeyboardLayout::ALL.len(), 4.0, idx)
    }

    pub fn mod_seg_rect(&self, idx: usize) -> UiRect {
        self.settings_row_rect(88.0, 26.0, BoardMod::ALL.len(), 4.0, idx)
    }

    fn stabilizer_rect(&self) -> UiRect {
        self.settings_row_rect(126.0, 26.0, 1, 0.0, 0)
    }

    pub fn mouse_seg_rect(&self, idx: usize) -> UiRect {
        self.settings_row_rect(164.0, 26.0, MouseClickMode::ALL.len(), 4.0, idx)
    }

    /// 0 = import a sound, 1 = open the packs folder.
    fn custom_btn_rect(&self, idx: usize) -> UiRect {
        self.settings_row_rect(202.0, 26.0, 2, 6.0, idx)
    }

    /// 0 = startup, 1 = fullscreen pause, 2 = WPM, 3 = glass (where there is one).
    fn toggle_rect(&self, idx: usize) -> UiRect {
        let (sx, sy, sw, _) = self.settings_rect();
        let w = (sw - 28.0) / if HAS_GLASS { 4.0 } else { 3.0 };
        (sx + 14.0 + idx as f32 * w, sy + 258.0, w, 26.0)
    }

    /// 0 = Star on GitHub, 1 = Buy Me a Coffee (full-width side-by-side pills on About tab).
    fn about_btn_rect(&self, idx: usize) -> UiRect {
        let (sx, sy, sw, _) = self.settings_rect();
        let gap = 10.0;
        let bw = (sw - 28.0 - gap) * 0.5;
        (sx + 14.0 + idx as f32 * (bw + gap), sy + 260.0, bw, 36.0)
    }

    /// Center `(cx, cy)` and hit radius of each of the 4 rotary knobs in the console row.
    pub fn knob_center(&self, id: SliderId) -> (f32, f32, f32) {
        let slot_w = (self.win_w - 28.0) / 4.0;
        let cx = 14.0 + slot_w * (id.index() as f32 + 0.5);
        let cy = self.win_h - 90.0;
        (cx, cy, 26.0)
    }

    pub fn filtered_packs(&self) -> Vec<&PackEntry> {
        self.packs
            .iter()
            .filter(|p| self.filter.matches(p.category))
            .collect()
    }

    /// Index of the dropdown row at a point, with the list scrolled by `scroll`.
    pub fn dropdown_row_at(&self, x: f32, y: f32, scroll: f32) -> Option<usize> {
        let (dx, dy, dw, dh) = self.dropdown_rect();
        let list = (dx, dy + 35.0, dw, dh - 39.0);
        let local_y = y - list.1 + scroll - 5.0;
        if !self.dropdown_open || !in_rect(x, y, list) || local_y < 0.0 {
            return None;
        }
        let row = (local_y / DROPDOWN_ROW_H) as usize;
        (row < self.filtered_packs().len()).then_some(row)
    }

    pub fn scroll_dropdown(&mut self, delta: f32) {
        let (_, _, _, dh) = self.dropdown_rect();
        let list_h = (dh - 39.0).max(40.0);
        let count = self.filtered_packs().len();
        let content_h = count as f32 * DROPDOWN_ROW_H + 10.0;
        let max_scroll = (content_h - list_h).max(0.0);
        self.dropdown_scroll = (self.dropdown_scroll - delta * 32.0).clamp(0.0, max_scroll);
    }

    pub fn hit_resize(&self, x: f32, y: f32) -> Option<ResizeEdge> {
        if self.dropdown_open || self.settings_open {
            return None;
        }
        let e = 6.0;
        let c = 14.0;
        let w = self.win_w;
        let h = self.win_h;
        let left = x <= e;
        let right = x >= w - e;
        let top = y <= e;
        let bottom = y >= h - e;

        if x <= c && y <= c && (left || top) {
            return Some(ResizeEdge::TopLeft);
        }
        if x >= w - c && y <= c && (right || top) {
            return Some(ResizeEdge::TopRight);
        }
        if x <= c && y >= h - c && (left || bottom) {
            return Some(ResizeEdge::BottomLeft);
        }
        if x >= w - c && y >= h - c && (right || bottom) {
            return Some(ResizeEdge::BottomRight);
        }
        if left {
            return Some(ResizeEdge::Left);
        }
        if right {
            return Some(ResizeEdge::Right);
        }
        if top {
            return Some(ResizeEdge::Top);
        }
        if bottom {
            return Some(ResizeEdge::Bottom);
        }
        None
    }

    pub fn hit_test(&self, x: f32, y: f32) -> HitTarget {
        // Titlebar controls (Gear, Minimize, Close)
        if in_rect(x, y, self.close_rect()) {
            return HitTarget::Close;
        }
        if in_rect(x, y, self.minimize_rect()) {
            return HitTarget::Minimize;
        }
        if in_rect(x, y, self.gear_rect()) {
            return HitTarget::SettingsToggle;
        }
        if y <= 38.0 {
            return HitTarget::TitlebarDrag;
        }

        if self.settings_open {
            if in_rect(x, y, self.settings_rect()) {
                return self.hit_settings(x, y);
            }
            return HitTarget::SettingsBackdrop;
        }

        if self.dropdown_open {
            if in_rect(x, y, self.dropdown_rect()) {
                if let Some(i) = (0..FilterTab::TABS.len()).find(|&i| in_rect(x, y, self.tab_rect_in(i))) {
                    return HitTarget::DropdownTab(i);
                }
                return match self.dropdown_row_at(x, y, self.dropdown_scroll) {
                    Some(row) => HitTarget::DropdownPack(self.filtered_packs()[row].id.clone()),
                    None => HitTarget::None,
                };
            }
            if in_rect(x, y, PICKER_RECT) {
                return HitTarget::SwitchPicker;
            }
            return HitTarget::DropdownBackdrop;
        }

        // Circular Hardware Power button in Hero Stage (right side)
        let (pcx, pcy) = self.power_center();
        if (x - pcx).hypot(y - pcy) <= 19.0 {
            return HitTarget::PowerToggle;
        }

        // Clickable 3D Hero Keycap
        if in_rect(x, y, HERO_RECT) {
            return HitTarget::HeroKeycap;
        }

        // Switch Picker trigger
        if in_rect(x, y, PICKER_RECT) {
            return HitTarget::SwitchPicker;
        }

        // Mechanical keyboard keys
        for k in &self.keys {
            if in_rect(x, y, (k.x, k.y, k.w, k.h)) {
                return HitTarget::Keycap(k.code, k.nx, k.ny);
            }
        }

        // 4 Rotary Knobs (Volume, Stereo, Key-Up, Pitch)
        for &id in SliderId::ALL {
            let (cx, cy, r) = self.knob_center(id);
            if (x - cx).hypot(y - cy) <= r + 8.0 {
                return HitTarget::Slider(id);
            }
        }

        // Footer: Test CTA (left) and Tray Checkbox (right)
        if in_rect(x, y, self.test_rect()) {
            return HitTarget::TestButton;
        }
        if HAS_TRAY && in_rect(x, y, self.tray_rect()) {
            return HitTarget::TrayToggle;
        }

        HitTarget::None
    }

    fn hit_settings(&self, x: f32, y: f32) -> HitTarget {
        let hit = |r: UiRect| in_rect(x, y, r);
        if let Some(i) = (0..SettingsTab::ALL.len()).find(|&i| hit(self.settings_tab_rect(i))) {
            return HitTarget::SettingsTab(SettingsTab::ALL[i]);
        }
        if self.settings_tab == SettingsTab::About {
            return [
                (self.about_btn_rect(0), HitTarget::SettingsStarGithub),
                (self.about_btn_rect(1), HitTarget::SettingsBuyCoffee),
            ]
            .into_iter()
            .find_map(|(r, target)| hit(r).then_some(target))
            .unwrap_or(HitTarget::None);
        }
        if let Some(i) = (0..KeyboardLayout::ALL.len()).find(|&i| hit(self.layout_seg_rect(i))) {
            return HitTarget::SettingsLayout(KeyboardLayout::ALL[i]);
        }
        if let Some(i) = (0..BoardMod::ALL.len()).find(|&i| hit(self.mod_seg_rect(i))) {
            return HitTarget::SettingsBoardMod(BoardMod::ALL[i]);
        }
        if hit(self.stabilizer_rect()) {
            return HitTarget::SettingsStabilizer;
        }
        if let Some(i) = (0..MouseClickMode::ALL.len()).find(|&i| hit(self.mouse_seg_rect(i))) {
            return HitTarget::SettingsMouse(MouseClickMode::ALL[i]);
        }
        if HAS_GLASS && hit(self.toggle_rect(3)) {
            return HitTarget::SettingsGlass;
        }
        [
            (self.custom_btn_rect(0), HitTarget::SettingsImportSound),
            (self.custom_btn_rect(1), HitTarget::SettingsOpenPacks),
            (self.toggle_rect(0), HitTarget::SettingsStartup),
            (self.toggle_rect(1), HitTarget::SettingsAutoPause),
            (self.toggle_rect(2), HitTarget::SettingsShowWpm),
        ]
        .into_iter()
        .find_map(|(r, target)| hit(r).then_some(target))
        .unwrap_or(HitTarget::None)
    }

    fn draw_animated_keycap_hero(
        c: &mut Canvas<'_>,
        x: f32,
        y: f32,
        size: f32,
        press: f32,
        hover_t: f32,
        accent: Color,
        pwr: f32,
        surge: f32,
    ) {
        c.draw_bgra_bitmap("hc-icon-frame", ICON_FRAME_BGRA, ICON_DIM, ICON_DIM, x, y, size, size, 1.0);
        if hover_t > 0.02 {
            c.stroke_round_rect(x + 0.5, y + 0.5, size - 1.0, size - 1.0, 9.0, 1.1, accent.with_alpha(0.45 * hover_t));
        }

        let cap_scale = 1.0 - press * 0.085;
        let cap_drop = press * 2.2;
        c.set_scale_around(x + size * 0.5, y + size * 0.5, cap_scale, cap_scale);
        c.draw_bgra_bitmap("hc-icon-cap", ICON_CAP_BGRA, ICON_DIM, ICON_DIM, x, y + cap_drop, size, size, 1.0);
        if pwr > 0.01 {
            let lit = lerp_color(accent, Color::rgb(1.0, 1.0, 1.0), surge * 0.55);
            c.draw_tinted_mask(
                "hc-icon-glow",
                ICON_GLOW_MASK,
                ICON_DIM,
                ICON_DIM,
                x,
                y + cap_drop,
                size,
                size,
                lit.with_alpha((pwr * (0.92 + press * 0.08 + surge * 0.08)).clamp(0.0, 1.0)),
            );
        }
        c.reset_transform();
    }

    fn draw_live_icon(
        c: &mut Canvas<'_>,
        x: f32,
        y: f32,
        size: f32,
        accent: Color,
        glow_boost: f32,
        pwr: f32,
        surge: f32,
    ) {
        c.draw_bgra_bitmap("hc-icon-base", ICON_BASE_BGRA, ICON_DIM, ICON_DIM, x, y, size, size, 1.0);
        if pwr > 0.01 {
            let lit = lerp_color(accent, Color::rgb(1.0, 1.0, 1.0), surge * 0.55);
            c.draw_tinted_mask(
                "hc-icon-glow",
                ICON_GLOW_MASK,
                ICON_DIM,
                ICON_DIM,
                x,
                y,
                size,
                size,
                lit.with_alpha((pwr * (0.92 + glow_boost * 0.08 + surge * 0.08)).clamp(0.0, 1.0)),
            );
        }
    }

    fn draw_seam_current(&self, c: &mut Canvas<'_>, y: f32, motion: &MotionState, accent: Color) {
        if !motion.power_on || motion.power_wave <= 0.001 || motion.power_wave >= 1.28 {
            return;
        }
        let (pcx, pcy) = self.power_center();
        let diag = self.win_diag();
        let segs = 36;
        let step = self.win_w / segs as f32;
        for i in 0..segs {
            let x0 = i as f32 * step;
            let x1 = x0 + step;
            let s = motion.surge_at(x0 + step * 0.5, y, pcx, pcy, diag);
            if s > 0.02 {
                let col = lerp_color(accent, Color::rgb(1.0, 1.0, 1.0), s * 0.65);
                c.draw_line(x0, y, x1, y, 1.0 + s * 1.6, col.with_alpha((s * 0.95).clamp(0.0, 1.0)));
            }
        }
    }

    pub fn draw(
        &self,
        c: &mut Canvas<'_>,
        settings: &Settings,
        motion: &MotionState,
        demo_playing: bool,
    ) {
        let p = Palette::from_settings(settings);
        let raw_stem = motion.current_stem();
        let accent = display_accent(raw_stem);
        let active_pack = self.find_pack(&settings.pack_id);
        let active_name = active_pack.map(|pk| pk.name.as_str()).unwrap_or("C-MX Black ABS");
        let active_cat = active_pack
            .map(|pk| pk.category.label())
            .unwrap_or("Linear");

        let (pcx, pcy) = self.power_center();
        let diag = self.win_diag();
        let w = self.win_w;
        let h = self.win_h;
        let console_y = h - 130.0;
        let footer_y = h - 36.0;

        c.set_font(FONT_DISPLAY);
        c.push_clip_round_rect(0.0, 0.0, w, h, WIN_RADIUS);

        // Translucent washes over the glass, or over a solid background when it is off
        let solid = 1.0 - motion.glass();
        c.fill_rect(0.0, 0.0, w, h, p.base.with_alpha(solid));
        c.fill_rect(0.0, 0.0, w, 38.0, p.header_wash);
        c.fill_rect(0.0, 38.0, w, console_y - 38.0, p.glass_wash);
        c.fill_rect(0.0, console_y, w, footer_y - console_y, p.console_wash);
        c.fill_rect(0.0, footer_y, w, 36.0, p.header_wash);

        c.draw_line(0.0, 38.0, w, 38.0, 1.0, p.hairline);
        c.draw_line(0.0, console_y, w, console_y, 1.0, p.hairline);
        c.draw_line(0.0, footer_y, w, footer_y, 1.0, p.hairline);

        self.draw_seam_current(c, 38.0, motion, accent);
        self.draw_seam_current(c, console_y, motion, accent);
        self.draw_seam_current(c, footer_y, motion, accent);

        // 1. Compact Titlebar (38px: icon + CLACKit + gear/min/close)
        let tb_icon_p = motion.power_at(22.0, 19.0, pcx, pcy, diag);
        let tb_icon_s = motion.surge_at(22.0, 19.0, pcx, pcy, diag);
        Self::draw_live_icon(c, 12.0, 9.0, 20.0, accent, motion.hero_press.value, tb_icon_p, tb_icon_s);
        let brand_p = motion.power_at(95.0, 19.0, pcx, pcy, diag);
        let brand_s = motion.surge_at(95.0, 19.0, pcx, pcy, diag);
        c.draw_text("CLACK", 38.0, 9.0, 60.0, 20.0, 12.0, FontWeight::Bold, p.ink, TextAlign::Left);
        c.draw_text(
            "it",
            82.5,
            9.0,
            28.0,
            20.0,
            12.0,
            FontWeight::Bold,
            energize(p.ink_muted, accent, brand_p, brand_s),
            TextAlign::Left,
        );

        // Gear (Settings) button (rotates smoothly as Settings opens)
        let gear_x = self.gear_rect().0;
        let gear_hov = motion.btn_hover[0].value;
        let gear_prs = motion.btn_press[0].value;
        self.draw_icon_btn_anim(c, gear_x, 7.0, 24.0, gear_hov.max(if self.settings_open { 0.8 } else { 0.0 }), gear_prs, false, &p);
        let g_col = lerp_color(p.ink_secondary, if self.settings_open { accent } else { p.ink }, gear_hov.max(if self.settings_open { 1.0 } else { 0.0 }));
        draw_gear_glyph(c, gear_x + 12.0, 19.0 + gear_prs * 0.8, motion.settings_open.value * 1.047, g_col);

        let min_x = self.minimize_rect().0;
        let min_hov = motion.btn_hover[1].value;
        let min_prs = motion.btn_press[1].value;
        self.draw_icon_btn_anim(c, min_x, 7.0, 24.0, min_hov, min_prs, false, &p);
        let my_off = min_prs * 0.8;
        c.draw_line(
            min_x + 7.5,
            19.0 + my_off,
            min_x + 16.5,
            19.0 + my_off,
            1.4,
            lerp_color(p.ink_secondary, p.ink, min_hov),
        );

        let cls_x = self.close_rect().0;
        let cls_hov = motion.btn_hover[2].value;
        let cls_prs = motion.btn_press[2].value;
        self.draw_icon_btn_anim(c, cls_x, 7.0, 24.0, cls_hov, cls_prs, true, &p);
        let cy_off = cls_prs * 0.8;
        let cls_col = lerp_color(p.ink_secondary, Color::rgb(1.0, 1.0, 1.0), cls_hov);
        c.draw_line(cls_x + 8.0, 15.0 + cy_off, cls_x + 16.0, 23.0 + cy_off, 1.4, cls_col);
        c.draw_line(cls_x + 16.0, 15.0 + cy_off, cls_x + 8.0, 23.0 + cy_off, 1.4, cls_col);

        // 2. Hero Stage (38..98)
        let press = motion.hero_press.value.clamp(-0.08, 1.05);
        let hero_p = motion.power_at(38.0, 68.0, pcx, pcy, diag);
        let hero_s = motion.surge_at(38.0, 68.0, pcx, pcy, diag);
        let hero_hov = motion.btn_hover[4].value;
        Self::draw_animated_keycap_hero(c, HERO_RECT.0, HERO_RECT.1, HERO_RECT.2, press, hero_hov, accent, hero_p, hero_s);

        // Switch Picker Combobox
        let (pick_x, pick_y, pick_w, pick_h) = PICKER_RECT;
        let pick_hov = motion.btn_hover[3].value.max(if self.dropdown_open { 0.85 } else { 0.0 });
        let pick_prs = motion.btn_press[3].value;
        let pick_p = motion.power_at(pick_x + pick_w * 0.5, pick_y + pick_h * 0.5, pcx, pcy, diag);
        let pick_s = motion.surge_at(pick_x + pick_w * 0.5, pick_y + pick_h * 0.5, pcx, pcy, diag);
        let pick_border = if pick_s > 0.05 {
            Some(energize(p.border, accent, pick_p, pick_s).with_alpha(0.35 + pick_s * 0.6))
        } else if self.dropdown_open {
            Some(energize(p.border, accent.with_alpha(0.65), pick_p, 0.0))
        } else {
            None
        };
        self.draw_glass_button_shell_anim(
            c,
            pick_x,
            pick_y,
            pick_w,
            pick_h,
            9.0,
            pick_hov,
            pick_prs,
            pick_border,
            &p,
        );
        let rev = ease_out_cubic(motion.switch_reveal);
        let slide_y = (1.0 - rev) * 6.0 + pick_prs * 0.8;
        c.draw_text(
            active_name,
            pick_x + 10.0,
            pick_y + 4.0 + slide_y,
            166.0,
            21.0,
            15.0,
            FontWeight::Bold,
            p.ink.with_alpha(rev),
            TextAlign::Left,
        );
        c.draw_text_font(
            FONT_MONO,
            &active_cat.to_uppercase(),
            pick_x + 10.0,
            pick_y + 25.0 + slide_y * 0.6,
            110.0,
            13.0,
            8.8,
            FontWeight::Medium,
            energize(p.ink_muted, accent, pick_p, pick_s).with_alpha(rev),
            TextAlign::Left,
        );
        let chev_x = pick_x + pick_w - 14.0;
        let chev_y = pick_y + pick_h * 0.5 + pick_prs * 0.8;
        let flip = 1.0 - motion.dropdown_open.value * 2.0;
        c.draw_line(chev_x - 3.8, chev_y - 1.7 * flip, chev_x, chev_y + 2.1 * flip, 1.4, p.ink_secondary);
        c.draw_line(chev_x, chev_y + 2.1 * flip, chev_x + 3.8, chev_y - 1.7 * flip, 1.4, p.ink_secondary);

        // Living Stereo Oscilloscope (expands cleanly when window is wider)
        let osc_x = pick_x + pick_w + 10.0;
        let osc_w = (w - 60.0 - osc_x).max(40.0);
        self.draw_oscilloscope(c, osc_x, 50.0, osc_w, 36.0, motion, accent, &p);

        // Machined Circular Hardware Power Push-Button
        let p_hov = !self.settings_open && (self.hover_x - pcx).hypot(self.hover_y - pcy) <= 19.0;
        let p_prs = self.pressed_btn == Some(HitTarget::PowerToggle);
        let pt = motion.power_at(pcx, pcy, pcx, pcy, diag);
        let ps = motion.surge_at(pcx, pcy, pcx, pcy, diag);
        if motion.power_on && motion.power_wave > 0.001 && motion.power_wave < 0.28 {
            let k = (motion.power_wave / 0.28).clamp(0.0, 1.0);
            let ring_col = lerp_color(accent, Color::rgb(1.0, 1.0, 1.0), (1.0 - k) * 0.6);
            c.stroke_circle(pcx, pcy, 17.5 + k * 14.0, 1.6 * (1.0 - k), ring_col.with_alpha((1.0 - k) * 0.85));
        }
        c.fill_circle(pcx, pcy, 17.5, Color::rgba(0.03, 0.03, 0.035, 0.92));
        let off_ring = if p_hov { Color::rgba(1.0, 1.0, 1.0, 0.24) } else { p.border };
        let breath = 0.72 + 0.14 * (motion.time * 2.2).sin() as f32;
        let on_ring = accent.with_alpha((breath + if p_hov { 0.22 } else { 0.0 }).clamp(0.0, 1.0));
        c.stroke_circle(pcx, pcy, 17.5, 1.3 + ps * 0.8, energize(off_ring, on_ring, pt, ps));

        let cap_r = 14.0 - motion.power_knob.value.clamp(0.0, 1.0) * 0.6 - if p_prs { 0.7 } else { 0.0 };
        let cap_y = pcy + if p_prs { 0.8 } else { 0.0 };
        c.fill_circle(pcx, cap_y + 1.2, cap_r, Color::rgba(0.0, 0.0, 0.0, 0.45));
        c.fill_circle(
            pcx,
            cap_y,
            cap_r,
            if p_hov { Color::rgb(0.20, 0.20, 0.215) } else { Color::rgb(0.16, 0.16, 0.172) },
        );
        c.draw_arc(pcx, cap_y, cap_r - 0.5, 200.0, 140.0, 0.9, Color::rgba(1.0, 1.0, 1.0, 0.16));
        let pwr_col = energize(p.ink_muted.with_alpha(0.65), accent, pt, ps);
        c.draw_arc(pcx, cap_y + 0.5, 5.4, -50.0, 280.0, 1.8, pwr_col);
        c.draw_line(pcx, cap_y - 6.0, pcx, cap_y - 1.0, 1.8, pwr_col);

        // 3. Mechanical Keyboard (responsive layout)
        self.draw_keyboard(c, settings.dark_mode, motion, accent, &p);

        // 4. Rotary Knob Console
        let vol_pct = (settings.volume * 100.0).round() as i32;
        let stereo_pct = (settings.stereo * 100.0).round() as i32;
        let release_pct = (settings.release_gain * 100.0).round() as i32;
        let pitch_pct = (settings.pitch * 100.0).round() as i32;
        let pitch_str = if pitch_pct > 0 { format!("+{pitch_pct}%") } else { format!("{pitch_pct}%") };

        self.draw_knob(c, SliderId::Volume, "Volume", motion.knob_vol.value, &format!("{vol_pct}%"), false, motion.knob_active[0].value, motion, accent, &p);
        self.draw_knob(c, SliderId::Stereo, "Stereo", motion.knob_stereo.value, &format!("{stereo_pct}%"), false, motion.knob_active[1].value, motion, accent, &p);
        self.draw_knob(c, SliderId::Release, "Key-Up", motion.knob_release.value, &format!("{release_pct}%"), false, motion.knob_active[2].value, motion, accent, &p);
        self.draw_knob(c, SliderId::Pitch, "Pitch", motion.knob_pitch.value, &pitch_str, true, motion.knob_active[3].value, motion, accent, &p);

        // 5. Compact Footer
        let (tst_x, ty, tst_w, _) = self.test_rect();
        let test_hov = motion.btn_hover[5].value;
        let test_prs = motion.btn_press[5].value;
        let t_off = test_prs * 0.8;
        let tst_p = motion.power_at(tst_x + tst_w * 0.5, ty + 12.0, pcx, pcy, diag);
        let tst_s = motion.surge_at(tst_x + tst_w * 0.5, ty + 12.0, pcx, pcy, diag);
        let off_fill = lerp_color(
            Color::rgb(0.18, 0.18, 0.195),
            Color::rgb(0.24, 0.24, 0.26),
            test_hov,
        );
        let on_fill = if demo_playing {
            Color::rgb(0.92, 0.30, 0.34).with_alpha(0.90 + test_hov * 0.10)
        } else {
            raw_stem.with_alpha((0.90 + test_hov * 0.10 - test_prs * 0.10).clamp(0.0, 1.0))
        };
        let solid_fill = energize(off_fill, on_fill, tst_p, tst_s);
        let on_fg = if demo_playing {
            Color::rgb(0.98, 0.98, 0.98)
        } else {
            contrast_fg(raw_stem)
        };
        let solid_fg = lerp_color(p.ink_secondary, on_fg, tst_p);
        let tst_scale = 1.0 - test_prs * 0.035;
        c.set_scale_around(tst_x + tst_w * 0.5, ty + 12.0, tst_scale, tst_scale);
        c.fill_round_rect(tst_x, ty + t_off, tst_w, 24.0, 7.0, solid_fill);
        if test_prs < 0.3 {
            c.draw_line(
                tst_x + 5.0,
                ty + t_off + 0.8,
                tst_x + tst_w - 5.0,
                ty + t_off + 0.8,
                0.8,
                Color::rgba(1.0, 1.0, 1.0, 0.14 + tst_p * 0.14 + tst_s * 0.4),
            );
        }
        if demo_playing {
            c.fill_round_rect(tst_x + 13.0, ty + t_off + 7.5, 8.5, 8.5, 2.0, solid_fg);
            c.draw_text("Stop", tst_x + 24.0, ty + t_off, 48.0, 24.0, 10.8, FontWeight::Bold, solid_fg, TextAlign::Center);
        } else {
            c.fill_triangle(
                (tst_x + 14.0, ty + t_off + 7.2),
                (tst_x + 14.0, ty + t_off + 16.8),
                (tst_x + 22.0, ty + t_off + 12.0),
                solid_fg,
            );
            c.draw_text("Test", tst_x + 24.0, ty + t_off, 48.0, 24.0, 10.8, FontWeight::Bold, solid_fg, TextAlign::Center);
        }
        c.reset_transform();

        // Subtle Live WPM badge (fades in while typing) or PAUSED badge
        let mut badge_x = tst_x + tst_w + 10.0;
        if self.fullscreen_paused && settings.enabled {
            c.draw_text_font(
                FONT_MONO,
                "PAUSED",
                badge_x,
                ty,
                60.0,
                24.0,
                9.0,
                FontWeight::SemiBold,
                accent.with_alpha(0.88),
                TextAlign::Left,
            );
            badge_x += 58.0;
        }
        if settings.show_wpm && motion.wpm_alpha.value > 0.02 {
            let wpm_n = motion.wpm_display.value.round() as u32;
            c.draw_text_font(
                FONT_MONO,
                &format!("{wpm_n} WPM"),
                badge_x,
                ty,
                68.0,
                24.0,
                9.2,
                FontWeight::Medium,
                p.ink_secondary.with_alpha(motion.wpm_alpha.value * 0.85),
                TextAlign::Left,
            );
        }

        // Minimize-to-Tray Checkbox
        if HAS_TRAY {
            let cb_x = self.tray_rect().0;
            let cb_y = ty + 5.0;
            let cb_hov = !self.settings_open && in_rect(self.hover_x, self.hover_y, self.tray_rect());
            let checked = settings.minimize_to_tray;
            let cb_p = motion.power_at(cb_x + 7.0, cb_y + 7.0, pcx, pcy, diag);
            let cb_s = motion.surge_at(cb_x + 7.0, cb_y + 7.0, pcx, pcy, diag);
            draw_checkbox_anim(c, cb_x, cb_y, motion.cb_anim[0].value, cb_hov, accent, cb_p, cb_s, &p);
            c.draw_text(
                "Tray",
                cb_x + 19.0,
                ty,
                40.0,
                24.0,
                10.5,
                FontWeight::Medium,
                if checked || cb_hov { p.ink_secondary } else { p.ink_muted },
                TextAlign::Left,
            );
        }

        c.draw_text_font(
            FONT_MONO,
            if cfg!(target_os = "macos") { "Opt+Shift+K" } else { "Alt+Shift+K" },
            w - 92.0,
            ty,
            72.0,
            24.0,
            9.0,
            FontWeight::Normal,
            p.ink_muted,
            TextAlign::Right,
        );

        // Subtle bottom-right resize grip
        let gx = w - 10.0;
        let gy = h - 10.0;
        c.draw_line(gx - 3.0, gy + 3.0, gx + 3.0, gy - 3.0, 1.0, p.ink_muted.with_alpha(0.35));
        c.draw_line(gx + 0.5, gy + 3.0, gx + 3.0, gy + 0.5, 1.0, p.ink_muted.with_alpha(0.35));

        // 6. Animated Switch Dropdown Overlay
        let dd = motion.dropdown_open.value.clamp(0.0, 1.08);
        let dd_alpha = dd.clamp(0.0, 1.0);
        if dd > 0.01 {
            c.fill_rect(0.0, 94.0, w, h - 94.0, Color::rgba(0.0, 0.0, 0.0, 0.44 * dd_alpha));

            let (dx, dy0, dw, dh_full) = self.dropdown_rect();
            let dy = dy0 - (1.0 - dd) * 10.0;
            let dh = (dh_full * dd.clamp(0.0, 1.0)).max(2.0);

            c.push_clip_round_rect(dx, dy, dw, dh, 10.0);
            c.fill_round_rect(dx, dy, dw, dh, 10.0, p.dropdown_bg.with_alpha(0.96 * dd_alpha));

            let dd_p = motion.power_at(dx + dw * 0.5, dy + 16.0, pcx, pcy, diag);
            let dd_accent = lerp_color(p.ink_secondary, accent, dd_p);
            c.fill_round_rect(
                motion.tab_pill_x.value,
                dy + 6.0,
                motion.tab_pill_w.value,
                22.0,
                5.0,
                dd_accent.with_alpha(0.18 * dd_alpha),
            );
            for (i, &tab) in FilterTab::TABS.iter().enumerate() {
                let (tx, _, tw, th) = self.tab_rect_in(i);
                let sel = self.filter == tab;
                c.draw_text(
                    tab.label(),
                    tx,
                    dy + 6.0,
                    tw,
                    th,
                    9.6,
                    if sel { FontWeight::SemiBold } else { FontWeight::Normal },
                    if sel { dd_accent.with_alpha(dd_alpha) } else { p.ink_muted.with_alpha(dd_alpha) },
                    TextAlign::Center,
                );
            }
            c.draw_line(dx, dy + 33.0, dx + dw, dy + 33.0, 1.0, scale_alpha(p.hairline, dd_alpha));

            let list_y = dy + 35.0;
            let list_h = (dh - 39.0).max(0.0);
            let packs = self.filtered_packs();
            let content_h = packs.len() as f32 * DROPDOWN_ROW_H + 10.0;
            let scroll_y = motion.dropdown_scroll_anim.value;
            c.push_clip_round_rect(dx, list_y, dw, list_h, 0.0);

            if motion.dropdown_hover_alpha.value > 0.02 {
                let hy = list_y + 5.0 + motion.dropdown_hover_y.value - scroll_y;
                c.fill_round_rect(
                    dx + 6.0,
                    hy,
                    dw - 18.0,
                    27.0,
                    6.0,
                    p.row_hover.with_alpha(0.11 * motion.dropdown_hover_alpha.value * dd_alpha),
                );
            }

            for (idx, pack) in packs.iter().enumerate() {
                let ry = list_y + 5.0 + idx as f32 * DROPDOWN_ROW_H - scroll_y;
                if ry + DROPDOWN_ROW_H < list_y || ry > list_y + list_h {
                    continue;
                }
                let is_active = settings.pack_id == pack.id;
                let is_focused = self.dropdown_focus == Some(idx);
                let row_stem = display_accent(Color::from_rgba_u32(pack.stem_rgba));
                if is_active {
                    c.fill_round_rect(dx + 6.0, ry, dw - 18.0, 27.0, 6.0, row_stem.with_alpha(0.18 * dd_alpha));
                } else if is_focused {
                    c.fill_round_rect(dx + 6.0, ry, dw - 18.0, 27.0, 6.0, p.row_hover.with_alpha(0.10 * dd_alpha));
                }

                let bar_h = if is_active { 12.0 } else { 8.0 };
                c.fill_round_rect(
                    dx + 15.0,
                    ry + (27.0 - bar_h) * 0.5,
                    if is_active { 3.5 } else { 2.5 },
                    bar_h,
                    1.5,
                    row_stem.with_alpha((if is_active { 1.0 } else { 0.72 }) * dd_alpha),
                );
                c.draw_text(
                    &pack.name,
                    dx + 27.0,
                    ry,
                    dw - 120.0,
                    27.0,
                    11.5,
                    if is_active { FontWeight::SemiBold } else { FontWeight::Normal },
                    if is_active { p.ink.with_alpha(dd_alpha) } else { p.ink_secondary.with_alpha(dd_alpha) },
                    TextAlign::Left,
                );
                c.draw_text_font(
                    FONT_MONO,
                    &pack.category.label().to_uppercase(),
                    dx + dw - 94.0,
                    ry,
                    70.0,
                    27.0,
                    8.8,
                    FontWeight::Normal,
                    p.ink_muted.with_alpha(dd_alpha),
                    TextAlign::Right,
                );
            }
            if content_h > list_h + 2.0 && list_h > 20.0 {
                let sb_x = dx + dw - 8.0;
                let sb_h = list_h - 10.0;
                let ratio = (list_h / content_h).clamp(0.15, 1.0);
                let thumb_h = (sb_h * ratio).max(20.0);
                let max_scroll = (content_h - list_h).max(1.0);
                let scroll_t = (scroll_y / max_scroll).clamp(0.0, 1.0);
                let thumb_y = list_y + 5.0 + scroll_t * (sb_h - thumb_h);
                c.fill_round_rect(sb_x, thumb_y, 3.0, thumb_h, 1.5, p.ink_muted.with_alpha(0.45 * dd_alpha));
            }
            c.pop_clip();
            c.pop_clip();
            c.stroke_round_rect(dx, dy, dw, dh, 10.0, 1.0, scale_alpha(p.border, dd_alpha));
        }

        // 7. Animated Settings Overlay
        let st = motion.settings_open.value.clamp(0.0, 1.06);
        if st > 0.01 {
            self.draw_settings_overlay(c, settings, motion, accent, st, &p);
        }

        c.stroke_round_rect(0.5, 0.5, w - 1.0, h - 1.0, WIN_RADIUS, 1.0, p.border);
        c.pop_clip();
    }

    fn draw_settings_overlay(
        &self,
        c: &mut Canvas<'_>,
        settings: &Settings,
        motion: &MotionState,
        accent: Color,
        st: f32,
        p: &Palette,
    ) {
        let st_a = st.clamp(0.0, 1.0);
        c.fill_rect(0.0, 38.0, self.win_w, self.win_h - 38.0, Color::rgba(0.0, 0.0, 0.0, 0.62 * st_a));

        let (sx, sy0, sw, sh_full) = self.settings_rect();
        let sy = sy0 - (1.0 - st) * 10.0;
        let sh = (sh_full * st_a).max(2.0);
        let (pcx, pcy) = self.power_center();
        let diag = self.win_diag();
        let pwr = motion.power_at(sx + sw * 0.5, sy + sh * 0.5, pcx, pcy, diag);

        let pop_s = 0.96 + 0.04 * st;
        c.set_scale_around(sx + sw * 0.5, sy0, pop_s, pop_s);
        c.push_clip_round_rect(sx, sy, sw, sh, 10.0);
        c.fill_round_rect(sx, sy, sw, sh, 10.0, p.dropdown_bg.with_alpha(0.99 * st_a));

        let lbl_x = sx + 14.0;
        let ctrl_x = sx + 96.0;
        let ctrl_w = sw - 110.0;
        let row_a = |idx: usize| -> f32 { ((st_a - idx as f32 * 0.045) / 0.65).clamp(0.0, 1.0) };

        // Overlay header: bold GoldmanUI section heading + gliding Settings/About switcher
        c.draw_text(
            self.settings_tab.label(),
            lbl_x,
            sy + 6.0,
            140.0,
            26.0,
            15.5,
            FontWeight::Bold,
            p.ink.with_alpha(st_a),
            TextAlign::Left,
        );
        let tab0 = self.settings_tab_rect(0);
        let tab1 = self.settings_tab_rect(1);
        let tabs_x = tab0.0 - 2.0;
        let tabs_w = (tab1.0 + tab1.2) - tab0.0 + 4.0;
        let tab_y = sy + 8.0;
        c.fill_round_rect(tabs_x, tab_y - 2.0, tabs_w, 26.0, 8.0, Color::rgba(1.0, 1.0, 1.0, 0.04 * st_a));
        c.fill_round_rect(
            motion.settings_tab_pill_x.value,
            tab_y,
            motion.settings_tab_pill_w.value,
            22.0,
            6.0,
            lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.16), accent.with_alpha(0.28), pwr).with_alpha(0.28 * st_a),
        );
        c.stroke_round_rect(
            motion.settings_tab_pill_x.value,
            tab_y,
            motion.settings_tab_pill_w.value,
            22.0,
            6.0,
            1.0,
            lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.30), accent.with_alpha(0.75), pwr).with_alpha(0.75 * st_a),
        );
        for (i, &tab) in SettingsTab::ALL.iter().enumerate() {
            let (tx, _, tw, _) = self.settings_tab_rect(i);
            let sel = self.settings_tab == tab;
            let hov = in_rect(self.hover_x, self.hover_y, (tx, tab_y, tw, 22.0));
            draw_seg_text(c, tx, tab_y, tw, 22.0, tab.label(), sel, hov, st_a, p);
        }
        c.draw_line(sx + 14.0, sy + 38.0, sx + sw - 14.0, sy + 38.0, 1.0, scale_alpha(p.hairline, st_a));

        if self.settings_tab == SettingsTab::About {
            self.draw_about_tab(c, motion, accent, pwr, sx, sy, sw, st_a, p);
        } else {
            let draw_row_lbl = |c: &mut Canvas<'_>, y: f32, text: &str, ra: f32| {
                c.draw_text(text, lbl_x, y, 78.0, 26.0, 10.5, FontWeight::Medium, p.ink_secondary.with_alpha(ra), TextAlign::Left);
            };

            let r0 = sy + 50.0;
            let a0 = row_a(0);
            draw_row_lbl(c, r0, "Layout", a0);
            c.fill_round_rect(ctrl_x, r0, ctrl_w, 26.0, 6.0, Color::rgba(1.0, 1.0, 1.0, 0.03 * a0));
            c.fill_round_rect(
                motion.layout_pill_x.value,
                r0,
                motion.layout_pill_w.value,
                26.0,
                6.0,
                lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.16), accent.with_alpha(0.28), pwr).with_alpha(0.28 * a0),
            );
            c.stroke_round_rect(
                motion.layout_pill_x.value,
                r0,
                motion.layout_pill_w.value,
                26.0,
                6.0,
                1.0,
                lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.30), accent.with_alpha(0.75), pwr).with_alpha(0.75 * a0),
            );
            for (i, &lay) in KeyboardLayout::ALL.iter().enumerate() {
                let (bx, _, bw, _) = self.layout_seg_rect(i);
                let sel = settings.layout == lay;
                let hov = in_rect(self.hover_x, self.hover_y, (bx, r0, bw, 26.0));
                draw_seg_text(c, bx, r0, bw, 26.0, lay.label(), sel, hov, a0, p);
            }

            let r1 = sy + 88.0;
            let a1 = row_a(1);
            draw_row_lbl(c, r1, "Board Mod", a1);
            c.fill_round_rect(ctrl_x, r1, ctrl_w, 26.0, 6.0, Color::rgba(1.0, 1.0, 1.0, 0.03 * a1));
            c.fill_round_rect(
                motion.mod_pill_x.value,
                r1,
                motion.mod_pill_w.value,
                26.0,
                6.0,
                lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.16), accent.with_alpha(0.28), pwr).with_alpha(0.28 * a1),
            );
            c.stroke_round_rect(
                motion.mod_pill_x.value,
                r1,
                motion.mod_pill_w.value,
                26.0,
                6.0,
                1.0,
                lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.30), accent.with_alpha(0.75), pwr).with_alpha(0.75 * a1),
            );
            for (i, &bm) in BoardMod::ALL.iter().enumerate() {
                let (bx, _, bw, _) = self.mod_seg_rect(i);
                let sel = settings.board_mod == bm;
                let hov = in_rect(self.hover_x, self.hover_y, (bx, r1, bw, 26.0));
                draw_seg_text(c, bx, r1, bw, 26.0, bm.label(), sel, hov, a1, p);
            }

            let r2 = sy + 126.0;
            let a2 = row_a(2);
            draw_row_lbl(c, r2, "Stabilizers", a2);
            let stab_name = settings
                .stabilizer_pack
                .as_deref()
                .and_then(|id| self.find_pack(id))
                .map(|pk| pk.name.as_str())
                .unwrap_or("Match");
            let stab_sel = settings.stabilizer_pack.is_some();
            let stab_hov = in_rect(self.hover_x, self.hover_y, (ctrl_x, r2, ctrl_w, 26.0));
            draw_seg_btn(c, ctrl_x, r2, ctrl_w, 26.0, stab_name, stab_sel, stab_hov, accent, pwr, a2, p);

            let r3 = sy + 164.0;
            let a3 = row_a(3);
            draw_row_lbl(c, r3, "Mouse", a3);
            c.fill_round_rect(ctrl_x, r3, ctrl_w, 26.0, 6.0, Color::rgba(1.0, 1.0, 1.0, 0.03 * a3));
            c.fill_round_rect(
                motion.mouse_pill_x.value,
                r3,
                motion.mouse_pill_w.value,
                26.0,
                6.0,
                lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.16), accent.with_alpha(0.28), pwr).with_alpha(0.28 * a3),
            );
            c.stroke_round_rect(
                motion.mouse_pill_x.value,
                r3,
                motion.mouse_pill_w.value,
                26.0,
                6.0,
                1.0,
                lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.30), accent.with_alpha(0.75), pwr).with_alpha(0.75 * a3),
            );
            for (i, &mc) in MouseClickMode::ALL.iter().enumerate() {
                let (bx, _, bw, _) = self.mouse_seg_rect(i);
                let sel = settings.mouse_clicks == mc;
                let hov = in_rect(self.hover_x, self.hover_y, (bx, r3, bw, 26.0));
                draw_seg_text(c, bx, r3, bw, 26.0, mc.label(), sel, hov, a3, p);
            }

            let r4 = sy + 202.0;
            let a4 = row_a(4);
            draw_row_lbl(c, r4, "Custom", a4);
            let (import_x, _, half, _) = self.custom_btn_rect(0);
            let folder_x = self.custom_btn_rect(1).0;
            let imp_hov = in_rect(self.hover_x, self.hover_y, (import_x, r4, half, 26.0));
            let dir_hov = in_rect(self.hover_x, self.hover_y, (folder_x, r4, half, 26.0));
            draw_seg_btn(c, import_x, r4, half, 26.0, "+ Sound", false, imp_hov, accent, pwr, a4, p);
            draw_seg_btn(c, folder_x, r4, half, 26.0, "Packs Folder", false, dir_hov, accent, pwr, a4, p);

            c.draw_line(sx + 14.0, sy + 242.0, sx + sw - 14.0, sy + 242.0, 1.0, scale_alpha(p.hairline, st_a));

            let r5 = sy + 258.0;
            let a5 = row_a(5);
            let toggles = [
                (settings.launch_at_startup, motion.cb_anim[1].value, "Startup"),
                (settings.auto_pause_fullscreen, motion.cb_anim[2].value, "Fullscreen"),
                (settings.show_wpm, motion.cb_anim[3].value, "WPM"),
                (settings.glass, motion.cb_anim[4].value, "Glass"),
            ];
            for (i, &(val, anim_t, label)) in toggles.iter().take(if HAS_GLASS { 4 } else { 3 }).enumerate() {
                let (tx, _, col_w, _) = self.toggle_rect(i);
                let hov = in_rect(self.hover_x, self.hover_y, (tx, r5, col_w, 26.0));
                draw_checkbox_anim(c, tx, r5 + 6.0, anim_t, hov, accent, pwr * a5, 0.0, p);
                c.draw_text(
                    label,
                    tx + 20.0,
                    r5,
                    col_w - 22.0,
                    26.0,
                    10.5,
                    FontWeight::Medium,
                    if val || hov { p.ink.with_alpha(a5) } else { p.ink_secondary.with_alpha(a5) },
                    TextAlign::Left,
                );
            }
        }

        c.pop_clip();
        c.stroke_round_rect(sx, sy, sw, sh, 10.0, 1.0, scale_alpha(p.border, st_a));
        c.reset_transform();
    }

    /// ISLEit-structured About view: Hero card, 4 hairline metadata rows, and side-by-side pill CTAs.
    fn draw_about_tab(
        &self,
        c: &mut Canvas<'_>,
        motion: &MotionState,
        accent: Color,
        pwr: f32,
        sx: f32,
        sy: f32,
        sw: f32,
        alpha: f32,
        p: &Palette,
    ) {
        let pad = 14.0;
        let x = sx + pad;
        let w = sw - pad * 2.0;

        // Hero card: CLACKit icon + CLACKit + vX.Y.Z
        let hero_y = sy + 48.0;
        let hero_h = 68.0;
        c.fill_round_rect(x, hero_y, w, hero_h, 10.0, Color::rgba(1.0, 1.0, 1.0, 0.055 * alpha));
        c.stroke_round_rect(x, hero_y, w, hero_h, 10.0, 1.0, scale_alpha(p.hairline, alpha));

        Self::draw_live_icon(
            c,
            x + 14.0,
            hero_y + 12.0,
            44.0,
            accent,
            motion.hero_press.value,
            pwr.max(0.75) * alpha,
            0.0,
        );
        c.draw_text(
            "CLACKit",
            x + 72.0,
            hero_y + 12.0,
            w - 86.0,
            26.0,
            18.5,
            FontWeight::Bold,
            p.ink.with_alpha(alpha),
            TextAlign::Left,
        );
        c.draw_text_font(
            FONT_MONO,
            concat!("v", env!("CARGO_PKG_VERSION")),
            x + 73.0,
            hero_y + 39.0,
            w - 86.0,
            16.0,
            10.8,
            FontWeight::Medium,
            p.ink_secondary.with_alpha(alpha),
            TextAlign::Left,
        );

        // Hairline metadata rows
        let rows: [(&str, &str); 4] = [
            ("Version", concat!("v", env!("CARGO_PKG_VERSION"))),
            ("Author", "jokwa135"),
            ("License", "MIT"),
            ("Source", "github.com/jokwa135/clackit"),
        ];
        let mut ry = sy + 126.0;
        let row_h = 28.0;
        for (idx, &(label, value)) in rows.iter().enumerate() {
            c.draw_text(
                label,
                x,
                ry,
                84.0,
                row_h,
                11.0,
                FontWeight::Medium,
                p.ink_secondary.with_alpha(alpha),
                TextAlign::Left,
            );
            c.draw_text(
                value,
                x + 90.0,
                ry,
                w - 90.0,
                row_h,
                11.0,
                FontWeight::SemiBold,
                p.ink.with_alpha(alpha),
                TextAlign::Right,
            );
            if idx + 1 < rows.len() {
                c.draw_line(x, ry + row_h, x + w, ry + row_h, 1.0, scale_alpha(p.hairline, 0.85 * alpha));
            }
            ry += row_h;
        }

        // Bottom hairline divider
        c.draw_line(x, sy + 247.0, x + w, sy + 247.0, 1.0, scale_alpha(p.hairline, alpha));

        // Side-by-side full-pill action buttons
        let (star_x, _, bw, bh) = self.about_btn_rect(0);
        let coffee_x = self.about_btn_rect(1).0;
        let by = sy + 260.0;
        let star_hov = in_rect(self.hover_x, self.hover_y, (star_x, by, bw, bh));
        let coffee_hov = in_rect(self.hover_x, self.hover_y, (coffee_x, by, bw, bh));
        let star_prs = self.pressed_btn == Some(HitTarget::SettingsStarGithub);
        let coffee_prs = self.pressed_btn == Some(HitTarget::SettingsBuyCoffee);

        let gold = Color::rgb(0.96, 0.65, 0.14);
        draw_about_pill_btn(
            c,
            star_x,
            by,
            bw,
            bh,
            "Star on GitHub",
            AboutGlyph::Star,
            star_hov,
            star_prs,
            accent,
            lerp_color(p.ink_secondary, accent, pwr.max(0.75)),
            pwr,
            alpha,
            p,
        );
        draw_about_pill_btn(
            c,
            coffee_x,
            by,
            bw,
            bh,
            "Buy Me a Coffee",
            AboutGlyph::Coffee,
            coffee_hov,
            coffee_prs,
            accent,
            gold,
            pwr,
            alpha,
            p,
        );
    }

    fn draw_glass_button_shell_anim(
        &self,
        c: &mut Canvas<'_>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        hover_t: f32,
        press_t: f32,
        border_override: Option<Color>,
        p: &Palette,
    ) {
        let dy = press_t * 0.8;
        let fill_a = (0.05 + hover_t * 0.04 - press_t * 0.03).clamp(0.02, 0.12);
        let fill = Color::rgba(1.0, 1.0, 1.0, fill_a);
        let border = border_override.unwrap_or_else(|| lerp_color(p.border, Color::rgba(1.0, 1.0, 1.0, 0.24), hover_t));
        c.fill_round_rect(x, y + dy, w, h, r, fill);
        c.stroke_round_rect(x, y + dy, w, h, r, 1.0, border);
        if press_t < 0.4 {
            c.draw_line(
                x + r * 0.6,
                y + dy + 0.8,
                x + w - r * 0.6,
                y + dy + 0.8,
                0.75,
                Color::rgba(1.0, 1.0, 1.0, 0.10 + hover_t * 0.06),
            );
        }
    }

    fn draw_icon_btn_anim(
        &self,
        c: &mut Canvas<'_>,
        x: f32,
        y: f32,
        size: f32,
        hover_t: f32,
        press_t: f32,
        danger: bool,
        p: &Palette,
    ) {
        let dy = press_t * 0.8;
        let fill = if danger {
            lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.04), Color::rgba(0.86, 0.24, 0.28, 0.85 + press_t * 0.1), hover_t)
        } else {
            Color::rgba(1.0, 1.0, 1.0, (0.04 + hover_t * 0.08 - press_t * 0.04).clamp(0.02, 0.14))
        };
        let border = if danger {
            lerp_color(p.hairline, Color::rgba(0.95, 0.35, 0.38, 0.9), hover_t)
        } else {
            lerp_color(p.hairline, Color::rgba(1.0, 1.0, 1.0, 0.22), hover_t)
        };
        c.fill_round_rect(x, y + dy, size, size, 6.0, fill);
        c.stroke_round_rect(x, y + dy, size, size, 6.0, 1.0, border);
    }

    fn draw_keyboard(
        &self,
        c: &mut Canvas<'_>,
        dark: bool,
        motion: &MotionState,
        accent: Color,
        p: &Palette,
    ) {
        let (case_x, case_y, case_w, case_h) = self.case_rect();
        let (well_x, well_y, well_w, well_h) = self.well_rect;
        let (pcx, pcy) = self.power_center();
        let diag = self.win_diag();

        let case_body = if dark {
            Color::rgba(0.13, 0.13, 0.14, 0.94)
        } else {
            Color::rgba(0.76, 0.76, 0.78, 0.94)
        };
        let case_rim_top = if dark {
            Color::rgba(1.0, 1.0, 1.0, 0.16)
        } else {
            Color::rgba(1.0, 1.0, 1.0, 0.65)
        };

        c.fill_round_rect(case_x + 2.0, case_y + 3.0, case_w - 4.0, case_h, 11.0, Color::rgba(0.0, 0.0, 0.0, 0.42));
        c.fill_round_rect(case_x, case_y, case_w, case_h, 10.0, case_body);
        c.stroke_round_rect(case_x + 0.5, case_y + 0.5, case_w - 1.0, case_h - 1.0, 10.0, 1.0, case_rim_top);

        c.fill_round_rect(well_x, well_y, well_w, well_h, 6.0, Color::rgba(0.02, 0.02, 0.025, 0.96));
        c.stroke_round_rect(well_x, well_y, well_w, well_h, 6.0, 1.0, Color::rgba(0.0, 0.0, 0.0, 0.6));

        // Front chin LED bar
        let chin_p = motion.power_at(case_x + case_w * 0.5, case_y + case_h - 4.5, pcx, pcy, diag);
        let chin_s = motion.surge_at(case_x + case_w * 0.5, case_y + case_h - 4.5, pcx, pcy, diag);
        c.fill_round_rect(
            case_x + case_w * 0.5 - 18.0,
            case_y + case_h - 4.5,
            36.0,
            2.0,
            1.0,
            Color::rgba(0.05, 0.05, 0.055, 0.90),
        );
        if chin_p > 0.01 {
            let led_w = 36.0 * chin_p;
            let led_col = energize(Color::rgba(0.15, 0.15, 0.16, 0.5), accent, chin_p, chin_s);
            c.fill_round_rect(
                case_x + case_w * 0.5 - led_w * 0.5,
                case_y + case_h - 4.5,
                led_w,
                2.0,
                1.0,
                led_col.with_alpha((chin_p * (0.55 + motion.hero_press.value * 0.45 + chin_s * 0.3)).clamp(0.0, 1.0)),
            );
        }

        c.push_clip_round_rect(well_x, well_y, well_w, well_h, 6.0);
        for r in &motion.ripples {
            let rx = well_x + r.nx * well_w;
            let ry = well_y + r.ny * well_h;
            let rp = motion.power_at(rx, ry, pcx, pcy, diag);
            if rp > 0.02 {
                let rad = 7.0 + r.progress * 62.0;
                c.stroke_circle(rx, ry, rad, 1.2 * r.intensity + 0.4, accent.with_alpha(r.intensity * 0.42 * rp));
            }
        }

        for k in &self.keys {
            let wave_t = if motion.layout_wave < 1.55 {
                ease_out_cubic(((motion.layout_wave - k.nx * 0.45) / 0.45).clamp(0.0, 1.0))
            } else {
                1.0
            };
            if wave_t <= 0.02 {
                continue;
            }
            let tr = motion.travel(k.code).clamp(-0.08, 1.05);
            let kcx = k.x + k.w * 0.5;
            let kcy = k.y + k.h * 0.5;
            if wave_t < 0.995 {
                let ks = 0.82 + 0.18 * wave_t;
                c.set_scale_around(kcx, kcy, ks, ks);
            }
            let kp = motion.power_at(kcx, kcy, pcx, pcy, diag);
            let ks = motion.surge_at(kcx, kcy, pcx, pcy, diag);
            let gl = motion.glow(k.code).clamp(0.0, 1.0) * kp;
            let hovered = !self.dropdown_open && !self.settings_open && in_rect(self.hover_x, self.hover_y, (k.x, k.y, k.w, k.h));
            let sink = tr * 2.0 + (1.0 - wave_t) * 3.0;

            if tr < 0.85 {
                c.fill_round_rect(
                    k.x + 0.5,
                    k.y + 1.5,
                    k.w - 1.0,
                    k.h - 0.5,
                    4.0,
                    Color::rgba(0.0, 0.0, 0.0, 0.56 * (1.0 - tr)),
                );
            }

            let (skirt_col, dish_col, leg_col) = match k.role {
                KeyRole::Accent => {
                    let off_sk = Color::rgb(0.095, 0.095, 0.102);
                    let off_ds = if tr > 0.3 {
                        Color::rgb(0.125, 0.125, 0.135)
                    } else if hovered {
                        Color::rgb(0.185, 0.185, 0.195)
                    } else {
                        Color::rgb(0.155, 0.155, 0.165)
                    };
                    let on_sk = Color::rgb(accent.r * 0.56, accent.g * 0.56, accent.b * 0.56);
                    let on_ds = Color::rgb(
                        (accent.r * (0.86 - tr * 0.12)).clamp(0.0, 1.0),
                        (accent.g * (0.86 - tr * 0.12)).clamp(0.0, 1.0),
                        (accent.b * (0.86 - tr * 0.12)).clamp(0.0, 1.0),
                    );
                    let sk = energize(off_sk, on_sk, kp, ks * 0.7);
                    let ds = energize(off_ds, on_ds, kp, ks);
                    let lg = lerp_color(Color::rgba(0.68, 0.68, 0.72, 0.85), contrast_fg(on_ds), kp);
                    (sk, ds, lg)
                }
                KeyRole::Modifier => {
                    let sk = Color::rgb(0.085, 0.085, 0.092);
                    let ds = if tr > 0.3 {
                        Color::rgb(0.115, 0.115, 0.125)
                    } else if hovered {
                        Color::rgb(0.165, 0.165, 0.175)
                    } else {
                        Color::rgb(0.140, 0.140, 0.150)
                    };
                    let base_lg = Color::rgba(0.68, 0.68, 0.72, 0.85);
                    let lg = if gl > 0.12 {
                        accent
                    } else if ks > 0.05 {
                        energize(base_lg, accent, ks, ks * 0.6)
                    } else {
                        base_lg
                    };
                    (sk, ds, lg)
                }
                KeyRole::Alpha => {
                    let sk = Color::rgb(0.11, 0.11, 0.118);
                    let ds = if tr > 0.3 {
                        Color::rgb(0.145, 0.145, 0.155)
                    } else if hovered {
                        Color::rgb(0.225, 0.225, 0.238)
                    } else {
                        Color::rgb(0.192, 0.192, 0.204)
                    };
                    let base_lg = Color::rgba(0.88, 0.88, 0.90, 0.92);
                    let lg = if gl > 0.12 {
                        accent
                    } else if ks > 0.05 {
                        energize(base_lg, accent, ks, ks * 0.6)
                    } else {
                        base_lg
                    };
                    (sk, ds, lg)
                }
            };

            c.fill_round_rect(k.x, k.y + sink * 0.4, k.w, k.h - sink * 0.4, 4.0, skirt_col);

            let inset_x = 1.6;
            let dish_y = k.y + 0.8 + sink;
            let dish_h = (k.h - 4.0 - sink * 0.35).max(7.0);
            c.fill_round_rect(k.x + inset_x, dish_y, k.w - inset_x * 2.0, dish_h, 2.8, dish_col);

            let rim_col = if ks > 0.04 {
                lerp_color(accent, Color::rgb(1.0, 1.0, 1.0), ks * 0.6).with_alpha((ks * 0.92).clamp(0.0, 1.0))
            } else if gl > 0.12 {
                accent.with_alpha(gl * 0.75)
            } else {
                Color::rgba(1.0, 1.0, 1.0, if k.role == KeyRole::Accent { 0.13 + kp * 0.15 } else { 0.13 })
            };
            c.draw_line(
                k.x + inset_x + 2.0,
                dish_y + 0.5,
                k.x + k.w - inset_x - 2.0,
                dish_y + 0.5,
                if ks > 0.04 { 0.7 + ks * 0.8 } else { 0.7 },
                rim_col,
            );

            if k.code == "Backspace" {
                draw_backspace_glyph(c, kcx, dish_y + dish_h * 0.5, dish_h, leg_col);
            } else if !k.label.is_empty() {
                let scale_k = (dish_h / 20.0).clamp(0.8, 1.2);
                let sz = (if k.label.len() > 2 { 6.3 } else if k.label.len() == 2 { 7.0 } else { 8.0 }) * scale_k;
                c.draw_text_font(
                    FONT_MONO,
                    k.label,
                    k.x + inset_x,
                    dish_y,
                    k.w - inset_x * 2.0,
                    dish_h,
                    sz,
                    FontWeight::SemiBold,
                    leg_col,
                    TextAlign::Center,
                );
            }

            if k.code == "KeyF" || k.code == "KeyJ" {
                c.fill_round_rect(
                    k.x + k.w * 0.5 - 3.0,
                    dish_y + dish_h - 2.6,
                    6.0,
                    1.0,
                    0.5,
                    p.ink_muted.with_alpha(0.65),
                );
            }
            if wave_t < 0.995 {
                c.reset_transform();
            }
        }
        c.pop_clip();
    }

    fn draw_oscilloscope(
        &self,
        c: &mut Canvas<'_>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        motion: &MotionState,
        accent: Color,
        p: &Palette,
    ) {
        let mid_y = y + h * 0.5;
        c.draw_line(x, mid_y, x + w, mid_y, 1.0, p.hairline);

        let (pcx, pcy) = self.power_center();
        let diag = self.win_diag();
        let off_col = p.ink_muted.with_alpha(0.35);
        let wobble = |speed: f64, phase: f32| (motion.time * speed + f64::from(phase)).sin() as f32;

        let mut prev_l = (x, mid_y);
        let mut prev_r = (x, mid_y);
        for i in 0..WAVE_SLOTS {
            let t = i as f32 / (WAVE_SLOTS - 1) as f32;
            let px_x = x + t * w;
            let seg_p = motion.power_at(px_x, mid_y, pcx, pcy, diag);
            let seg_s = motion.surge_at(px_x, mid_y, pcx, pcy, diag);
            let env = (t * std::f32::consts::PI).sin().powf(0.45);

            // Real stereo mixer samples + tiny living idle breath + electric surge crackle
            let sl = motion.wave_l[i].clamp(-1.0, 1.0);
            let sr = motion.wave_r[i].clamp(-1.0, 1.0);
            let breath_l = 0.032 * seg_p * wobble(4.2, i as f32 * 0.38);
            let breath_r = 0.025 * seg_p * wobble(3.1, std::f32::consts::FRAC_PI_2 - i as f32 * 0.31);
            let crackle = seg_s * 0.52 * wobble(42.0, i as f32 * 2.7);

            let amp_l = (sl * 1.45 * seg_p + breath_l).clamp(-0.95, 0.95);
            let amp_r = (sr * 1.45 * seg_p + breath_r).clamp(-0.95, 0.95);

            let yl = mid_y - amp_l * env * (h * 0.48) + crackle * (h * 0.42);
            let yr = mid_y - amp_r * env * (h * 0.44) - crackle * (h * 0.24);

            if i > 0 {
                let primary = energize(off_col, accent, seg_p, seg_s);
                let echo = primary.with_alpha(0.32 * seg_p + seg_s * 0.35);
                if seg_p > 0.02 || seg_s > 0.02 {
                    c.draw_line(prev_r.0, prev_r.1, px_x, yr, 1.1, echo);
                }
                c.draw_line(prev_l.0, prev_l.1, px_x, yl, 1.4 + seg_p * 0.3 + seg_s * 0.9, primary);
            }
            prev_l = (px_x, yl);
            prev_r = (px_x, yr);
        }
    }

    fn draw_knob(
        &self,
        c: &mut Canvas<'_>,
        id: SliderId,
        label: &str,
        frac: f32,
        readout: &str,
        bipolar: bool,
        active_t: f32,
        motion: &MotionState,
        accent: Color,
        p: &Palette,
    ) {
        let (cx, cy, _) = self.knob_center(id);
        let (pcx, pcy) = self.power_center();
        let diag = self.win_diag();
        let kp = motion.power_at(cx, cy, pcx, pcy, diag);
        let ks = motion.surge_at(cx, cy, pcx, pcy, diag);
        let off_arc = Color::rgba(0.32, 0.32, 0.34, 0.55);
        let lit_arc = energize(off_arc, accent, kp, ks);

        let f = frac.clamp(0.0, 1.0);
        let arc_r = 22.0;
        let body_r = 15.8;
        let start_deg = 135.0;
        let total_sweep = 270.0;

        c.draw_arc(cx, cy, arc_r, start_deg, total_sweep, 3.0, p.track);

        let arc_w = 3.2 + ks * 0.9;
        if bipolar {
            let dev = (f - 0.5) * total_sweep;
            if dev.abs() > 1.0 {
                if dev > 0.0 {
                    c.draw_arc(cx, cy, arc_r, 270.0, dev, arc_w, lit_arc);
                } else {
                    c.draw_arc(cx, cy, arc_r, 270.0 + dev, -dev, arc_w, lit_arc);
                }
            }
            c.draw_line(
                cx,
                cy - arc_r - 3.5,
                cx,
                cy - arc_r - 0.5,
                1.3,
                if ks > 0.05 { lit_arc } else { p.ink_muted },
            );
        } else if f > 0.008 {
            c.draw_arc(cx, cy, arc_r, start_deg, f * total_sweep, arc_w, lit_arc);
        }

        let scale = 1.0 + active_t * 0.04;
        c.set_scale_around(cx, cy, scale, scale);

        c.fill_circle(cx, cy + 2.0, body_r, Color::rgba(0.0, 0.0, 0.0, 0.52));
        c.fill_circle(cx, cy, body_r, Color::rgb(0.11, 0.11, 0.12));
        let bezel_col = if ks > 0.04 {
            lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.16), lit_arc, ks)
        } else if active_t > 0.1 {
            lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.24), lit_arc, active_t * kp).with_alpha(0.85)
        } else {
            Color::rgba(1.0, 1.0, 1.0, 0.16)
        };
        c.stroke_circle(cx, cy, body_r, 1.1 + ks * 0.6, bezel_col);
        c.fill_circle(cx, cy, body_r - 2.6, Color::rgb(0.175, 0.175, 0.188));
        c.draw_arc(cx, cy, body_r - 2.6, 200.0, 140.0, 0.9, Color::rgba(1.0, 1.0, 1.0, 0.15));

        let angle_rad = (start_deg + f * total_sweep).to_radians();
        let nx0 = cx + (body_r - 8.5) * angle_rad.cos();
        let ny0 = cy + (body_r - 8.5) * angle_rad.sin();
        let nx1 = cx + (body_r - 3.2) * angle_rad.cos();
        let ny1 = cy + (body_r - 3.2) * angle_rad.sin();
        let notch_col = if ks > 0.05 || (active_t > 0.1 && kp > 0.05) {
            lit_arc
        } else {
            Color::rgb(0.95, 0.95, 0.95)
        };
        c.draw_line(nx0, ny0, nx1, ny1, 2.2, notch_col);
        c.reset_transform();

        c.draw_text_font(
            FONT_MONO,
            readout,
            cx - 34.0,
            cy + 22.0,
            68.0,
            14.0,
            10.0,
            FontWeight::SemiBold,
            if active_t > 0.2 && kp > 0.05 { lit_arc } else { p.ink },
            TextAlign::Center,
        );
        c.draw_text(
            label,
            cx - 36.0,
            cy + 36.0,
            72.0,
            13.0,
            9.2,
            FontWeight::Medium,
            p.ink_muted,
            TextAlign::Center,
        );
    }
}

fn draw_backspace_glyph(c: &mut Canvas<'_>, cx: f32, cy: f32, dish_h: f32, col: Color) {
    let s = (dish_h / 20.0).clamp(0.72, 1.25);
    let w = 13.0 * s;
    let h = 8.4 * s;
    let left = cx - w * 0.5;
    let right = cx + w * 0.5;
    let tip = left;
    let shoulder = left + 3.8 * s;
    let top = cy - h * 0.5;
    let bot = cy + h * 0.5;
    let sw = (1.15 * s).clamp(0.9, 1.6);

    // Pentagon outline
    c.draw_line(tip, cy, shoulder, top, sw, col);
    c.draw_line(shoulder, top, right, top, sw, col);
    c.draw_line(right, top, right, bot, sw, col);
    c.draw_line(right, bot, shoulder, bot, sw, col);
    c.draw_line(shoulder, bot, tip, cy, sw, col);

    // Inner × mark
    let x_cx = cx + 1.5 * s;
    let r = 2.0 * s;
    c.draw_line(x_cx - r, cy - r, x_cx + r, cy + r, sw, col);
    c.draw_line(x_cx + r, cy - r, x_cx - r, cy + r, sw, col);
}

fn draw_gear_glyph(c: &mut Canvas<'_>, cx: f32, cy: f32, angle_rad: f32, col: Color) {
    c.stroke_circle(cx, cy, 3.6, 1.35, col);
    for i in 0..8 {
        let a = angle_rad + (i as f32) * std::f32::consts::FRAC_PI_4;
        let x0 = cx + 4.3 * a.cos();
        let y0 = cy + 4.3 * a.sin();
        let x1 = cx + 6.1 * a.cos();
        let y1 = cy + 6.1 * a.sin();
        c.draw_line(x0, y0, x1, y1, 1.35, col);
    }
}

fn draw_star_glyph(c: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, col: Color) {
    let ri = r * 0.42;
    for i in 0..5 {
        let a_outer = (-90.0_f32 + i as f32 * 72.0).to_radians();
        let a_prev = (-90.0_f32 + i as f32 * 72.0 - 36.0).to_radians();
        let a_next = (-90.0_f32 + i as f32 * 72.0 + 36.0).to_radians();
        let ox = cx + r * a_outer.cos();
        let oy = cy + r * a_outer.sin();
        let px = cx + ri * a_prev.cos();
        let py = cy + ri * a_prev.sin();
        let nx = cx + ri * a_next.cos();
        let ny = cy + ri * a_next.sin();
        c.fill_triangle((cx, cy), (px, py), (ox, oy), col);
        c.fill_triangle((cx, cy), (ox, oy), (nx, ny), col);
    }
}

fn draw_coffee_glyph(c: &mut Canvas<'_>, cx: f32, cy: f32, col: Color) {
    c.stroke_round_rect(cx - 4.6, cy - 2.4, 7.2, 5.8, 1.6, 1.25, col);
    c.draw_arc(cx + 2.6, cy + 0.3, 1.9, -75.0, 150.0, 1.2, col);
    c.draw_line(cx - 5.2, cy + 4.7, cx + 3.4, cy + 4.7, 1.25, col);
    c.draw_line(cx - 2.0, cy - 4.0, cx - 1.5, cy - 5.4, 1.1, col);
    c.draw_line(cx + 0.4, cy - 4.0, cx + 0.9, cy - 5.4, 1.1, col);
}

#[derive(Clone, Copy)]
enum AboutGlyph {
    Star,
    Coffee,
}

fn draw_about_pill_btn(
    c: &mut Canvas<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    glyph: AboutGlyph,
    hovered: bool,
    pressed: bool,
    accent: Color,
    glyph_color: Color,
    pwr: f32,
    alpha: f32,
    p: &Palette,
) {
    let active = hovered || pressed;
    let r = h * 0.5;
    let fill = if pressed {
        lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.16), accent.with_alpha(0.28), pwr)
    } else if hovered {
        lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.12), accent.with_alpha(0.20), pwr)
    } else {
        Color::rgba(1.0, 1.0, 1.0, 0.06)
    };
    let border = if active {
        lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.28), accent.with_alpha(0.75), pwr)
    } else {
        p.border
    };
    c.fill_round_rect(x, y, w, h, r, fill.with_alpha(fill.a * alpha));
    c.stroke_round_rect(x, y, w, h, r, 1.0, border.with_alpha(border.a * alpha));

    let font_sz = 10.5;
    let label_w = c.measure_text_width(label, font_sz, FontWeight::SemiBold);
    let icon_span = 12.0;
    let gap = 7.0;
    let start_x = x + (w - (icon_span + gap + label_w)).max(10.0) * 0.5;
    let cy = y + h * 0.5;
    let fg = p.ink.with_alpha(alpha);
    let ic_col = glyph_color.with_alpha(alpha);
    match glyph {
        AboutGlyph::Star => draw_star_glyph(c, start_x + 5.5, cy, 5.2, ic_col),
        AboutGlyph::Coffee => draw_coffee_glyph(c, start_x + 6.0, cy + 0.4, ic_col),
    }
    c.draw_text(
        label,
        start_x + icon_span + gap,
        y,
        (w - (start_x - x) - icon_span - gap - 6.0).max(20.0),
        h,
        font_sz,
        FontWeight::SemiBold,
        fg,
        TextAlign::Left,
    );
}

fn draw_seg_text(
    c: &mut Canvas<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    selected: bool,
    hovered: bool,
    alpha: f32,
    p: &Palette,
) {
    let fg = if selected || hovered { p.ink } else { p.ink_secondary };
    c.draw_text(
        label,
        x + 4.0,
        y,
        w - 8.0,
        h,
        9.8,
        if selected { FontWeight::SemiBold } else { FontWeight::Medium },
        fg.with_alpha(alpha),
        TextAlign::Center,
    );
}

fn draw_seg_btn(
    c: &mut Canvas<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    selected: bool,
    hovered: bool,
    accent: Color,
    pwr: f32,
    alpha: f32,
    p: &Palette,
) {
    let fill = if selected {
        lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.16), accent.with_alpha(0.26), pwr)
    } else if hovered {
        Color::rgba(1.0, 1.0, 1.0, 0.10)
    } else {
        Color::rgba(1.0, 1.0, 1.0, 0.04)
    };
    let border = if selected {
        lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.30), accent.with_alpha(0.75), pwr)
    } else if hovered {
        Color::rgba(1.0, 1.0, 1.0, 0.22)
    } else {
        p.border
    };
    c.fill_round_rect(x, y, w, h, 6.0, fill.with_alpha(fill.a * alpha));
    c.stroke_round_rect(x, y, w, h, 6.0, 1.0, border.with_alpha(border.a * alpha));
    let fg = if selected || hovered { p.ink } else { p.ink_secondary };
    c.draw_text(
        label,
        x + 4.0,
        y,
        w - 8.0,
        h,
        9.8,
        if selected { FontWeight::SemiBold } else { FontWeight::Medium },
        fg.with_alpha(alpha),
        TextAlign::Center,
    );
}

fn draw_checkbox_anim(
    c: &mut Canvas<'_>,
    x: f32,
    y: f32,
    anim_t: f32,
    hovered: bool,
    accent: Color,
    pwr: f32,
    surge: f32,
    p: &Palette,
) {
    let t = anim_t.clamp(0.0, 1.0);
    let base_fill = if hovered {
        Color::rgba(1.0, 1.0, 1.0, 0.10)
    } else {
        Color::rgba(1.0, 1.0, 1.0, 0.04)
    };
    let on_fill = energize(Color::rgb(0.24, 0.24, 0.26), accent, pwr, surge);
    c.fill_round_rect(x, y, 14.0, 14.0, 3.5, lerp_color(base_fill, on_fill, t));
    let off_border = if hovered { Color::rgba(1.0, 1.0, 1.0, 0.30) } else { p.border };
    let on_border = energize(off_border, accent, pwr, surge);
    c.stroke_round_rect(x, y, 14.0, 14.0, 3.5, 1.0, lerp_color(off_border, on_border, t));
    if t > 0.05 {
        let chk = lerp_color(p.ink_secondary, contrast_fg(accent), pwr).with_alpha((t * 1.4).clamp(0.0, 1.0));
        let leg1 = (t / 0.45).clamp(0.0, 1.0);
        c.draw_line(x + 3.2, y + 7.2, x + 3.2 + 2.6 * leg1, y + 7.2 + 2.8 * leg1, 1.6, chk);
        if t > 0.45 {
            let leg2 = ((t - 0.45) / 0.55).clamp(0.0, 1.0);
            c.draw_line(x + 5.8, y + 10.0, x + 5.8 + 5.0 * leg2, y + 10.0 - 5.8 * leg2, 1.6, chk);
        }
    }
}

fn relative_luminance(c: Color) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

/// Ensures dark charcoal switch stems (`C-MX Black`, `Gat Ink Black`) stay visibly lit when ON.
fn display_accent(stem: Color) -> Color {
    let lum = relative_luminance(stem);
    if lum < 0.24 {
        let lift = ((0.30 - lum) * 1.45).clamp(0.0, 0.45);
        Color::rgba(
            (stem.r + lift).clamp(0.0, 1.0),
            (stem.g + lift).clamp(0.0, 1.0),
            (stem.b + lift + 0.02).clamp(0.0, 1.0),
            stem.a,
        )
    } else {
        stem
    }
}

fn contrast_fg(bg: Color) -> Color {
    if relative_luminance(bg) < 0.36 {
        Color::rgb(0.96, 0.96, 0.98)
    } else {
        Color::rgb(0.06, 0.06, 0.07)
    }
}

fn scale_alpha(c: Color, factor: f32) -> Color {
    c.with_alpha(c.a * factor)
}

fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn energize(off: Color, lit: Color, pwr: f32, surge: f32) -> Color {
    let base = lerp_color(off, lit, pwr);
    if surge > 0.005 {
        lerp_color(base, Color::rgb(1.0, 1.0, 1.0), (surge * 0.52).clamp(0.0, 0.85))
    } else {
        base
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

pub fn in_rect(px: f32, py: f32, (x, y, w, h): UiRect) -> bool {
    px >= x && px <= x + w && py >= y && py <= y + h
}

/// Procedural keyboard layout builder for `60%`, `65%`, `75%`, `TKL`, and `Full`.
fn build_keyboard_layout(
    layout: KeyboardLayout,
    well_x: f32,
    well_y: f32,
    well_w: f32,
    well_h: f32,
) -> Vec<KeySpec> {
    let total_u: f32 = match layout {
        KeyboardLayout::Sixty => 15.0,
        KeyboardLayout::SixtyFive => 16.0,
        KeyboardLayout::SeventyFive => 16.0,
        KeyboardLayout::Tkl => 18.25,
        KeyboardLayout::Full => 22.5,
    };
    let has_f_row = matches!(
        layout,
        KeyboardLayout::SeventyFive | KeyboardLayout::Tkl | KeyboardLayout::Full
    );
    let f_gap_rows = match layout {
        KeyboardLayout::Tkl | KeyboardLayout::Full => 0.25,
        KeyboardLayout::SeventyFive => 0.12,
        _ => 0.0,
    };
    let row_units = if has_f_row { 6.0 + f_gap_rows } else { 5.0 };

    let pad_x = 4.0;
    let pad_y = 4.0;
    let gap = 2.2;
    let unit = (well_w - pad_x * 2.0 + gap) / total_u;
    let row_h = (well_h - pad_y * 2.0 - gap * (if has_f_row { 5.0 } else { 4.0 })) / row_units;

    let mut out = Vec::with_capacity(108);
    let mut push_key = |code: &'static str, label: &'static str, ux: f32, uy: f32, uw: f32, uh_mult: f32, role: KeyRole| {
        let x = well_x + pad_x + ux * unit;
        let y = well_y + pad_y + uy * (row_h + gap);
        let w = (uw * unit - gap).max(4.0);
        let h = (uh_mult * row_h + (uh_mult - 1.0) * gap).max(6.0);
        let nx = ((x + w * 0.5) - well_x) / well_w;
        let ny = ((y + h * 0.5) - well_y) / well_h;
        out.push(KeySpec { code, label, x, y, w, h, nx, ny, role });
    };

    use KeyRole::{Accent, Alpha, Modifier};

    // Optional F-row
    let main_y0 = if has_f_row {
        match layout {
            KeyboardLayout::SeventyFive => {
                let f_row: &[(&str, &str, KeyRole)] = &[
                    ("Escape", "ESC", Accent),
                    ("F1", "F1", Alpha), ("F2", "F2", Alpha), ("F3", "F3", Alpha), ("F4", "F4", Alpha),
                    ("F5", "F5", Modifier), ("F6", "F6", Modifier), ("F7", "F7", Modifier), ("F8", "F8", Modifier),
                    ("F9", "F9", Alpha), ("F10", "F10", Alpha), ("F11", "F11", Alpha), ("F12", "F12", Alpha),
                    ("PrintScreen", "PR", Modifier), ("Pause", "PS", Modifier), ("Delete", "DEL", Modifier),
                ];
                for (i, &(c, l, r)) in f_row.iter().enumerate() {
                    push_key(c, l, i as f32, 0.0, 1.0, 1.0, r);
                }
            }
            KeyboardLayout::Tkl | KeyboardLayout::Full => {
                push_key("Escape", "ESC", 0.0, 0.0, 1.0, 1.0, Accent);
                for (i, (c, l)) in [("F1", "F1"), ("F2", "F2"), ("F3", "F3"), ("F4", "F4")].iter().enumerate() {
                    push_key(c, l, 2.0 + i as f32, 0.0, 1.0, 1.0, Alpha);
                }
                for (i, (c, l)) in [("F5", "F5"), ("F6", "F6"), ("F7", "F7"), ("F8", "F8")].iter().enumerate() {
                    push_key(c, l, 6.5 + i as f32, 0.0, 1.0, 1.0, Modifier);
                }
                for (i, (c, l)) in [("F9", "F9"), ("F10", "F10"), ("F11", "F11"), ("F12", "F12")].iter().enumerate() {
                    push_key(c, l, 11.0 + i as f32, 0.0, 1.0, 1.0, Alpha);
                }
                push_key("PrintScreen", "PR", 15.25, 0.0, 1.0, 1.0, Modifier);
                push_key("ScrollLock", "SL", 16.25, 0.0, 1.0, 1.0, Modifier);
                push_key("Pause", "PB", 17.25, 0.0, 1.0, 1.0, Modifier);
            }
            _ => {}
        }
        1.0 + f_gap_rows
    } else {
        0.0
    };

    // Row 0: Number row
    let r0_first = if has_f_row { ("Backquote", "`", 1.0, Alpha) } else { ("Escape", "ESC", 1.0, Accent) };
    let r0: &[(&str, &str, f32, KeyRole)] = &[
        r0_first,
        ("Digit1", "1", 1.0, Alpha), ("Digit2", "2", 1.0, Alpha), ("Digit3", "3", 1.0, Alpha),
        ("Digit4", "4", 1.0, Alpha), ("Digit5", "5", 1.0, Alpha), ("Digit6", "6", 1.0, Alpha),
        ("Digit7", "7", 1.0, Alpha), ("Digit8", "8", 1.0, Alpha), ("Digit9", "9", 1.0, Alpha),
        ("Digit0", "0", 1.0, Alpha), ("Minus", "-", 1.0, Alpha), ("Equal", "=", 1.0, Alpha),
        ("Backspace", "", 2.0, Modifier),
    ];
    let mut cx = 0.0;
    for &(c, l, w, r) in r0 {
        let rw = if c == r0_first.0 { 1.0 } else { w };
        push_key(c, l, cx, main_y0, rw, 1.0, r);
        cx += rw;
    }

    // Row 1: QWERTY
    let r1: &[(&str, &str, f32, KeyRole)] = &[
        ("Tab", "TAB", 1.5, Modifier),
        ("KeyQ", "Q", 1.0, Alpha), ("KeyW", "W", 1.0, Alpha), ("KeyE", "E", 1.0, Alpha),
        ("KeyR", "R", 1.0, Alpha), ("KeyT", "T", 1.0, Alpha), ("KeyY", "Y", 1.0, Alpha),
        ("KeyU", "U", 1.0, Alpha), ("KeyI", "I", 1.0, Alpha), ("KeyO", "O", 1.0, Alpha),
        ("KeyP", "P", 1.0, Alpha), ("BracketLeft", "[", 1.0, Alpha), ("BracketRight", "]", 1.0, Alpha),
        ("Backslash", "\\", 1.5, Modifier),
    ];
    cx = 0.0;
    for &(c, l, w, r) in r1 {
        push_key(c, l, cx, main_y0 + 1.0, w, 1.0, r);
        cx += w;
    }

    // Row 2: Home
    let r2: &[(&str, &str, f32, KeyRole)] = &[
        ("CapsLock", "CAPS", 1.75, Modifier),
        ("KeyA", "A", 1.0, Alpha), ("KeyS", "S", 1.0, Alpha), ("KeyD", "D", 1.0, Alpha),
        ("KeyF", "F", 1.0, Alpha), ("KeyG", "G", 1.0, Alpha), ("KeyH", "H", 1.0, Alpha),
        ("KeyJ", "J", 1.0, Alpha), ("KeyK", "K", 1.0, Alpha), ("KeyL", "L", 1.0, Alpha),
        ("Semicolon", ";", 1.0, Alpha), ("Quote", "'", 1.0, Alpha),
        ("Enter", "ENTER", 2.25, Accent),
    ];
    cx = 0.0;
    for &(c, l, w, r) in r2 {
        push_key(c, l, cx, main_y0 + 2.0, w, 1.0, r);
        cx += w;
    }

    // Row 3: Shift row
    let rshift_w = match layout {
        KeyboardLayout::Sixty | KeyboardLayout::Tkl | KeyboardLayout::Full => 2.75,
        KeyboardLayout::SixtyFive | KeyboardLayout::SeventyFive => 1.75,
    };
    let r3: &[(&str, &str, f32, KeyRole)] = &[
        ("ShiftLeft", "SHIFT", 2.25, Modifier),
        ("KeyZ", "Z", 1.0, Alpha), ("KeyX", "X", 1.0, Alpha), ("KeyC", "C", 1.0, Alpha),
        ("KeyV", "V", 1.0, Alpha), ("KeyB", "B", 1.0, Alpha), ("KeyN", "N", 1.0, Alpha),
        ("KeyM", "M", 1.0, Alpha), ("Comma", ",", 1.0, Alpha), ("Period", ".", 1.0, Alpha),
        ("Slash", "/", 1.0, Alpha),
        ("ShiftRight", "SHIFT", rshift_w, Modifier),
    ];
    cx = 0.0;
    for &(c, l, w, r) in r3 {
        push_key(c, l, cx, main_y0 + 3.0, w, 1.0, r);
        cx += w;
    }

    // Row 4: Bottom row
    let meta_lbl = if cfg!(target_os = "macos") { "CMD" } else { "WIN" };
    match layout {
        KeyboardLayout::Sixty | KeyboardLayout::Tkl | KeyboardLayout::Full => {
            let r4: &[(&str, &str, f32, KeyRole)] = &[
                ("ControlLeft", "CTRL", 1.25, Modifier),
                ("MetaLeft", meta_lbl, 1.25, Modifier),
                ("AltLeft", "ALT", 1.25, Modifier),
                ("Space", "", 6.25, Alpha),
                ("AltRight", "ALT", 1.25, Modifier),
                ("Fn", "FN", 1.25, Modifier),
                ("Menu", "MENU", 1.25, Modifier),
                ("ControlRight", "CTRL", 1.25, Modifier),
            ];
            cx = 0.0;
            for &(c, l, w, r) in r4 {
                push_key(c, l, cx, main_y0 + 4.0, w, 1.0, r);
                cx += w;
            }
        }
        KeyboardLayout::SixtyFive | KeyboardLayout::SeventyFive => {
            let r4: &[(&str, &str, f32, KeyRole)] = &[
                ("ControlLeft", "CTRL", 1.25, Modifier),
                ("MetaLeft", meta_lbl, 1.25, Modifier),
                ("AltLeft", "ALT", 1.25, Modifier),
                ("Space", "", 6.25, Alpha),
                ("AltRight", "ALT", 1.0, Modifier),
                ("Fn", "FN", 1.0, Modifier),
                ("ControlRight", "CTRL", 1.0, Modifier),
            ];
            cx = 0.0;
            for &(c, l, w, r) in r4 {
                push_key(c, l, cx, main_y0 + 4.0, w, 1.0, r);
                cx += w;
            }
            push_key("ArrowLeft", "<", 13.0, main_y0 + 4.0, 1.0, 1.0, Modifier);
            push_key("ArrowDown", "v", 14.0, main_y0 + 4.0, 1.0, 1.0, Modifier);
            push_key("ArrowRight", ">", 15.0, main_y0 + 4.0, 1.0, 1.0, Modifier);
            push_key("ArrowUp", "^", 14.0, main_y0 + 3.0, 1.0, 1.0, Modifier);
            // Right nav column (x = 15.0)
            if layout == KeyboardLayout::SixtyFive {
                push_key("Delete", "DEL", 15.0, main_y0, 1.0, 1.0, Modifier);
            } else {
                push_key("Home", "HM", 15.0, main_y0, 1.0, 1.0, Modifier);
            }
            push_key("PageUp", "PU", 15.0, main_y0 + 1.0, 1.0, 1.0, Modifier);
            push_key("PageDown", "PD", 15.0, main_y0 + 2.0, 1.0, 1.0, Modifier);
            push_key("End", "END", 15.0, main_y0 + 3.0, 1.0, 1.0, Modifier);
        }
    }

    // TKL / Full Navigation cluster + Arrow block
    if matches!(layout, KeyboardLayout::Tkl | KeyboardLayout::Full) {
        let nx = 15.25;
        push_key("Insert", "INS", nx, main_y0, 1.0, 1.0, Modifier);
        push_key("Home", "HM", nx + 1.0, main_y0, 1.0, 1.0, Modifier);
        push_key("PageUp", "PU", nx + 2.0, main_y0, 1.0, 1.0, Modifier);
        push_key("Delete", "DEL", nx, main_y0 + 1.0, 1.0, 1.0, Modifier);
        push_key("End", "END", nx + 1.0, main_y0 + 1.0, 1.0, 1.0, Modifier);
        push_key("PageDown", "PD", nx + 2.0, main_y0 + 1.0, 1.0, 1.0, Modifier);

        push_key("ArrowUp", "^", nx + 1.0, main_y0 + 3.0, 1.0, 1.0, Modifier);
        push_key("ArrowLeft", "<", nx, main_y0 + 4.0, 1.0, 1.0, Modifier);
        push_key("ArrowDown", "v", nx + 1.0, main_y0 + 4.0, 1.0, 1.0, Modifier);
        push_key("ArrowRight", ">", nx + 2.0, main_y0 + 4.0, 1.0, 1.0, Modifier);
    }

    // Full Numpad
    if layout == KeyboardLayout::Full {
        let px = 18.5;
        push_key("NumLock", "NL", px, main_y0, 1.0, 1.0, Modifier);
        push_key("NumpadDivide", "/", px + 1.0, main_y0, 1.0, 1.0, Modifier);
        push_key("NumpadMultiply", "*", px + 2.0, main_y0, 1.0, 1.0, Modifier);
        push_key("NumpadSubtract", "-", px + 3.0, main_y0, 1.0, 1.0, Modifier);

        push_key("Numpad7", "7", px, main_y0 + 1.0, 1.0, 1.0, Alpha);
        push_key("Numpad8", "8", px + 1.0, main_y0 + 1.0, 1.0, 1.0, Alpha);
        push_key("Numpad9", "9", px + 2.0, main_y0 + 1.0, 1.0, 1.0, Alpha);
        push_key("NumpadAdd", "+", px + 3.0, main_y0 + 1.0, 1.0, 2.0, Modifier);

        push_key("Numpad4", "4", px, main_y0 + 2.0, 1.0, 1.0, Alpha);
        push_key("Numpad5", "5", px + 1.0, main_y0 + 2.0, 1.0, 1.0, Alpha);
        push_key("Numpad6", "6", px + 2.0, main_y0 + 2.0, 1.0, 1.0, Alpha);

        push_key("Numpad1", "1", px, main_y0 + 3.0, 1.0, 1.0, Alpha);
        push_key("Numpad2", "2", px + 1.0, main_y0 + 3.0, 1.0, 1.0, Alpha);
        push_key("Numpad3", "3", px + 2.0, main_y0 + 3.0, 1.0, 1.0, Alpha);
        push_key("NumpadEnter", "ENT", px + 3.0, main_y0 + 3.0, 1.0, 2.0, Accent);

        push_key("Numpad0", "0", px, main_y0 + 4.0, 2.0, 1.0, Alpha);
        push_key("NumpadDecimal", ".", px + 2.0, main_y0 + 4.0, 1.0, 1.0, Alpha);
    }

    out
}
