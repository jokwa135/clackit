//! Native Direct2D + HyperGlass compact pocket UI (`436 × 386`) for HyperClack.

use hc_audio::pack::{PACKS, PackMeta, SwitchCategory, find_meta};
use hc_audio::settings::Settings;
use hc_glass::d2d::{Canvas, Color, FontWeight, TextAlign};

use crate::motion::MotionState;
use crate::theme::{FONT_DISPLAY, FONT_MONO, Palette};

pub const WIN_W: f32 = 436.0;
pub const WIN_H: f32 = 386.0;
pub const WIN_RADIUS: f32 = 14.0;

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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HitTarget {
    TitlebarDrag,
    PowerToggle,
    Minimize,
    Close,
    SwitchPicker,
    Keycap(&'static str, f32, f32),
    Slider(SliderId),
    TestButton,
    TrayToggle,
    DropdownTab(usize),
    DropdownPack(&'static str),
    DropdownBackdrop,
    None,
}

pub struct ClackUi {
    pub filter: FilterTab,
    pub dropdown_open: bool,
    pub dropdown_scroll: f32,
    pub hover_x: f32,
    pub hover_y: f32,
    pub pressed_btn: Option<HitTarget>,
    pub keys: Vec<KeySpec>,
}

impl ClackUi {
    pub fn new() -> Self {
        Self {
            filter: FilterTab::All,
            dropdown_open: false,
            dropdown_scroll: 0.0,
            hover_x: -100.0,
            hover_y: -100.0,
            pressed_btn: None,
            keys: build_60_percent_keyboard(),
        }
    }

    pub fn key_plate_pos(&self, code: &str) -> Option<(f32, f32)> {
        self.keys
            .iter()
            .find(|k| k.code == code)
            .map(|k| (k.nx, k.ny))
            .or(Some((0.5, 0.5)))
    }

    pub fn tab_rect(idx: usize) -> (f32, f32, f32, f32) {
        let drop_x = 16.0;
        let drop_y = 98.0;
        let pad = 8.0;
        let inner_w = (WIN_W - 32.0) - pad * 2.0;
        let slot_w = inner_w / FilterTab::TABS.len() as f32;
        (drop_x + pad + idx as f32 * slot_w, drop_y + 6.0, slot_w - 4.0, 22.0)
    }

    /// Center `(cx, cy)` and hit radius of each of the 4 rotary knobs in the console row.
    pub fn knob_center(id: SliderId) -> (f32, f32, f32) {
        let slot_w = (WIN_W - 28.0) / 4.0; // 102px each across 408px
        let cx = 14.0 + slot_w * (id.index() as f32 + 0.5);
        let cy = 296.0;
        (cx, cy, 26.0)
    }

    pub fn filtered_packs(&self) -> Vec<&'static PackMeta> {
        PACKS
            .iter()
            .filter(|p| self.filter.matches(p.category))
            .collect()
    }

    pub fn scroll_dropdown(&mut self, delta: f32) {
        let count = self.filtered_packs().len();
        let content_h = count as f32 * 30.0 + 10.0;
        let max_scroll = (content_h - 216.0).max(0.0);
        self.dropdown_scroll = (self.dropdown_scroll - delta * 32.0).clamp(0.0, max_scroll);
    }

    pub fn hit_test(&self, x: f32, y: f32) -> HitTarget {
        if self.dropdown_open {
            let dx = 16.0;
            let dy = 98.0;
            let dw = WIN_W - 32.0;
            let dh = 256.0;
            if in_rect(x, y, dx, dy, dw, dh) {
                for i in 0..FilterTab::TABS.len() {
                    let (tx, ty, tw, th) = Self::tab_rect(i);
                    if in_rect(x, y, tx, ty, tw, th) {
                        return HitTarget::DropdownTab(i);
                    }
                }
                let list_y = dy + 35.0;
                if y >= list_y && y <= dy + dh - 4.0 {
                    let local_y = (y - list_y) + self.dropdown_scroll - 5.0;
                    if local_y >= 0.0 {
                        let idx = (local_y / 30.0) as usize;
                        let packs = self.filtered_packs();
                        if let Some(pack) = packs.get(idx) {
                            return HitTarget::DropdownPack(pack.id);
                        }
                    }
                }
                return HitTarget::None;
            }
            if y > 38.0 {
                if in_rect(x, y, 16.0, 44.0, 280.0, 48.0) {
                    return HitTarget::SwitchPicker;
                }
                return HitTarget::DropdownBackdrop;
            }
        }

        // Titlebar controls (clean: only Minimize & Close)
        if in_rect(x, y, WIN_W - 32.0, 7.0, 24.0, 24.0) {
            return HitTarget::Close;
        }
        if in_rect(x, y, WIN_W - 58.0, 7.0, 24.0, 24.0) {
            return HitTarget::Minimize;
        }
        if y <= 38.0 {
            return HitTarget::TitlebarDrag;
        }

        // Circular Hardware Power button in Hero Stage (right side)
        {
            let pdx = x - (WIN_W - 34.0);
            let pdy = y - 68.0;
            if pdx * pdx + pdy * pdy <= 19.0 * 19.0 {
                return HitTarget::PowerToggle;
            }
        }

        // Switch Picker trigger
        if in_rect(x, y, 16.0, 44.0, 260.0, 48.0) {
            return HitTarget::SwitchPicker;
        }

        // 61-key 60% mechanical keyboard
        for k in &self.keys {
            if in_rect(x, y, k.x, k.y, k.w, k.h) {
                return HitTarget::Keycap(k.code, k.nx, k.ny);
            }
        }

        // 4 Rotary Knobs (Volume, Stereo, Key-Up, Pitch)
        for &id in SliderId::ALL {
            let (cx, cy, r) = Self::knob_center(id);
            let dx = x - cx;
            let dy = y - cy;
            if dx * dx + dy * dy <= (r + 8.0) * (r + 8.0) {
                return HitTarget::Slider(id);
            }
        }

        // Footer: Primary Test CTA (left) and Tray Checkbox (right)
        if in_rect(x, y, 16.0, WIN_H - 30.0, 82.0, 24.0) {
            return HitTarget::TestButton;
        }
        if in_rect(x, y, WIN_W - 154.0, WIN_H - 30.0, 62.0, 24.0) {
            return HitTarget::TrayToggle;
        }

        HitTarget::None
    }

    /// Draws the 3D keycap icon with stationary CNC aluminum outer housing and
    /// an independently plunging inner PBT keycap + live color-matched backlit logo.
    fn draw_animated_keycap_hero(
        c: &mut Canvas<'_>,
        x: f32,
        y: f32,
        size: f32,
        press: f32,
        stem: Color,
        pwr: f32,
        surge: f32,
    ) {
        // 1. Stationary CNC anodized aluminum outer bezel + dark recessed switch well
        c.draw_bgra_bitmap("hc-icon-frame", ICON_FRAME_BGRA, ICON_DIM, ICON_DIM, x, y, size, size, 1.0);

        // 2. ONLY the inner PBT keycap + backlit 5-bar logo scales & plunges inside the stationary bezel
        let cap_scale = 1.0 - press * 0.085;
        let cap_drop = press * 2.2;
        c.set_scale_around(x + size * 0.5, y + size * 0.5, cap_scale, cap_scale);
        c.draw_bgra_bitmap("hc-icon-cap", ICON_CAP_BGRA, ICON_DIM, ICON_DIM, x, y + cap_drop, size, size, 1.0);
        if pwr > 0.01 {
            let lit = lerp_color(stem, Color::rgb(1.0, 1.0, 1.0), surge * 0.55);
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
        stem: Color,
        glow_boost: f32,
        pwr: f32,
        surge: f32,
    ) {
        c.draw_bgra_bitmap("hc-icon-base", ICON_BASE_BGRA, ICON_DIM, ICON_DIM, x, y, size, size, 1.0);
        if pwr > 0.01 {
            let lit = lerp_color(stem, Color::rgb(1.0, 1.0, 1.0), surge * 0.55);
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

    /// Draws a fleeting electric current pulse racing right-to-left along a horizontal circuit seam
    /// during power-on propagation; invisible when steady ON or OFF.
    fn draw_seam_current(c: &mut Canvas<'_>, y: f32, motion: &MotionState, stem: Color) {
        if !motion.power_on || motion.power_wave <= 0.001 || motion.power_wave >= 1.28 {
            return;
        }
        let segs = 36;
        let step = WIN_W / segs as f32;
        for i in 0..segs {
            let x0 = i as f32 * step;
            let x1 = x0 + step;
            let s = motion.surge_at(x0 + step * 0.5, y);
            if s > 0.02 {
                let col = lerp_color(stem, Color::rgb(1.0, 1.0, 1.0), s * 0.65);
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
        let stem = motion.current_stem();
        let active_meta = find_meta(&settings.pack_id).unwrap_or(&PACKS[0]);
        c.set_font(FONT_DISPLAY);

        c.push_clip_round_rect(0.0, 0.0, WIN_W, WIN_H, WIN_RADIUS);

        // Translucent HyperGlass washes
        c.fill_rect(0.0, 0.0, WIN_W, 38.0, p.header_wash);
        c.fill_rect(0.0, 38.0, WIN_W, 218.0, p.glass_wash);
        c.fill_rect(0.0, 256.0, WIN_W, WIN_H - 292.0, p.console_wash);
        c.fill_rect(0.0, WIN_H - 36.0, WIN_W, 36.0, p.header_wash);

        c.draw_line(0.0, 38.0, WIN_W, 38.0, 1.0, p.hairline);
        c.draw_line(0.0, 256.0, WIN_W, 256.0, 1.0, p.hairline);
        c.draw_line(0.0, WIN_H - 36.0, WIN_W, WIN_H - 36.0, 1.0, p.hairline);

        // Electric current pulses traveling along circuit seams during power-on
        Self::draw_seam_current(c, 38.0, motion, stem);
        Self::draw_seam_current(c, 256.0, motion, stem);
        Self::draw_seam_current(c, WIN_H - 36.0, motion, stem);

        // 1. Compact Titlebar (38px — pure minimal chrome: icon + brand + min/close)
        let tb_icon_p = motion.power_at(22.0, 19.0);
        let tb_icon_s = motion.surge_at(22.0, 19.0);
        Self::draw_live_icon(c, 12.0, 9.0, 20.0, stem, motion.hero_press.value, tb_icon_p, tb_icon_s);
        let brand_p = motion.power_at(115.0, 19.0);
        let brand_s = motion.surge_at(115.0, 19.0);
        c.draw_text("HYPER", 38.0, 9.0, 56.0, 20.0, 12.0, FontWeight::Bold, p.ink, TextAlign::Left);
        c.draw_text(
            "CLACK",
            90.0,
            9.0,
            62.0,
            20.0,
            12.0,
            FontWeight::Bold,
            energize(p.ink_muted, stem, brand_p, brand_s),
            TextAlign::Left,
        );

        let min_x = WIN_W - 58.0;
        let min_hov = in_rect(self.hover_x, self.hover_y, min_x, 7.0, 24.0, 24.0);
        let min_prs = self.pressed_btn == Some(HitTarget::Minimize);
        self.draw_icon_btn(c, min_x, 7.0, 24.0, min_hov, min_prs, false, &p);
        let my_off = if min_prs { 0.8 } else { 0.0 };
        c.draw_line(
            min_x + 7.5,
            19.0 + my_off,
            min_x + 16.5,
            19.0 + my_off,
            1.4,
            if min_hov { p.ink } else { p.ink_secondary },
        );

        let cls_x = WIN_W - 32.0;
        let cls_hov = in_rect(self.hover_x, self.hover_y, cls_x, 7.0, 24.0, 24.0);
        let cls_prs = self.pressed_btn == Some(HitTarget::Close);
        self.draw_icon_btn(c, cls_x, 7.0, 24.0, cls_hov, cls_prs, true, &p);
        let cy_off = if cls_prs { 0.8 } else { 0.0 };
        let cls_col = if cls_hov { Color::rgb(1.0, 1.0, 1.0) } else { p.ink_secondary };
        c.draw_line(cls_x + 8.0, 15.0 + cy_off, cls_x + 16.0, 23.0 + cy_off, 1.4, cls_col);
        c.draw_line(cls_x + 16.0, 15.0 + cy_off, cls_x + 8.0, 23.0 + cy_off, 1.4, cls_col);

        // 2. Hero Stage (38..98): Stationary-Bezel Keycap Hero + Switch Combobox + Oscilloscope + Circular Hardware Power Button
        let press = motion.hero_press.value.clamp(0.0, 1.0);
        let hero_p = motion.power_at(38.0, 68.0);
        let hero_s = motion.surge_at(38.0, 68.0);
        Self::draw_animated_keycap_hero(c, 16.0, 46.0, 44.0, press, stem, hero_p, hero_s);

        // Switch Picker Combobox
        let pick_x = 68.0;
        let pick_y = 46.0;
        let pick_w = 204.0;
        let pick_h = 44.0;
        let pick_hover = in_rect(self.hover_x, self.hover_y, pick_x, pick_y, pick_w, pick_h);
        let pick_press = self.pressed_btn == Some(HitTarget::SwitchPicker);
        let pick_p = motion.power_at(pick_x + pick_w * 0.5, pick_y + pick_h * 0.5);
        let pick_s = motion.surge_at(pick_x + pick_w * 0.5, pick_y + pick_h * 0.5);
        let pick_border = if pick_s > 0.05 {
            Some(energize(p.border, stem, pick_p, pick_s).with_alpha(0.35 + pick_s * 0.6))
        } else if self.dropdown_open {
            Some(energize(p.border, stem.with_alpha(0.55), pick_p, 0.0))
        } else {
            None
        };
        self.draw_glass_button_shell(
            c,
            pick_x,
            pick_y,
            pick_w,
            pick_h,
            9.0,
            pick_hover || self.dropdown_open,
            pick_press,
            pick_border,
            &p,
        );
        let rev = ease_out_cubic(motion.switch_reveal);
        let slide_y = (1.0 - rev) * 6.0 + if pick_press { 0.8 } else { 0.0 };
        c.draw_text(
            active_meta.name,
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
            &active_meta.category.label().to_uppercase(),
            pick_x + 10.0,
            pick_y + 25.0 + slide_y * 0.6,
            110.0,
            13.0,
            8.8,
            FontWeight::Medium,
            energize(p.ink_muted, stem, pick_p, pick_s).with_alpha(rev),
            TextAlign::Left,
        );
        let chev_x = pick_x + pick_w - 14.0;
        let chev_y = pick_y + pick_h * 0.5 + if pick_press { 0.8 } else { 0.0 };
        let flip = 1.0 - motion.dropdown_open.value * 2.0;
        c.draw_line(chev_x - 3.8, chev_y - 1.7 * flip, chev_x, chev_y + 2.1 * flip, 1.4, p.ink_secondary);
        c.draw_line(chev_x, chev_y + 2.1 * flip, chev_x + 3.8, chev_y - 1.7 * flip, 1.4, p.ink_secondary);

        // Living Oscilloscope (carries the visible electric current surge right-to-left on power-on)
        self.draw_oscilloscope(c, 282.0, 50.0, 94.0, 36.0, motion, stem, &p);

        // Machined Circular Hardware Power Push-Button (recessed aluminum socket + beveled cap + IEC icon)
        let pcx = WIN_W - 34.0;
        let pcy = 68.0;
        let p_hov = (self.hover_x - pcx).hypot(self.hover_y - pcy) <= 19.0;
        let p_prs = self.pressed_btn == Some(HitTarget::PowerToggle);
        let pt = motion.power_at(pcx, pcy);
        let ps = motion.surge_at(pcx, pcy);
        // Expanding ignition ring right when power turns ON
        if motion.power_on && motion.power_wave > 0.001 && motion.power_wave < 0.28 {
            let k = (motion.power_wave / 0.28).clamp(0.0, 1.0);
            let ring_col = lerp_color(stem, Color::rgb(1.0, 1.0, 1.0), (1.0 - k) * 0.6);
            c.stroke_circle(pcx, pcy, 17.5 + k * 14.0, 1.6 * (1.0 - k), ring_col.with_alpha((1.0 - k) * 0.85));
        }
        // Outer recessed metal socket
        c.fill_circle(pcx, pcy, 17.5, Color::rgba(0.03, 0.03, 0.035, 0.92));
        let off_ring = if p_hov { Color::rgba(1.0, 1.0, 1.0, 0.24) } else { p.border };
        let on_ring = stem.with_alpha(0.58 + if p_hov { 0.30 } else { 0.0 });
        c.stroke_circle(pcx, pcy, 17.5, 1.1 + ps * 0.8, energize(off_ring, on_ring, pt, ps));
        // Inner machined circular aluminum push-cap (recesses slightly when ON or pressed)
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
        // Illuminated IEC Power ring + stem
        let pwr_col = energize(p.ink_muted.with_alpha(0.70), stem, pt, ps);
        c.draw_arc(pcx, cap_y + 0.5, 5.4, -50.0, 280.0, 1.7, pwr_col);
        c.draw_line(pcx, cap_y - 6.0, pcx, cap_y - 1.0, 1.7, pwr_col);

        // 3. Compact 61-Key 60% Mechanical Keyboard (100..248)
        self.draw_60_percent_keyboard(c, settings.dark_mode, motion, stem, &p);

        // 4. Rotary Knob Console (256..350) — 4 machined animated dials
        let vol_pct = (settings.volume * 100.0).round() as i32;
        let stereo_pct = (settings.stereo * 100.0).round() as i32;
        let release_pct = (settings.release_gain * 100.0).round() as i32;
        let pitch_pct = (settings.pitch * 100.0).round() as i32;
        let pitch_str = if pitch_pct > 0 { format!("+{pitch_pct}%") } else { format!("{pitch_pct}%") };

        self.draw_knob(c, SliderId::Volume, "Volume", motion.knob_vol.value, &format!("{vol_pct}%"), false, motion.knob_active[0].value, motion, stem, &p);
        self.draw_knob(c, SliderId::Stereo, "Stereo", motion.knob_stereo.value, &format!("{stereo_pct}%"), false, motion.knob_active[1].value, motion, stem, &p);
        self.draw_knob(c, SliderId::Release, "Key-Up", motion.knob_release.value, &format!("{release_pct}%"), false, motion.knob_active[2].value, motion, stem, &p);
        self.draw_knob(c, SliderId::Pitch, "Pitch", motion.knob_pitch.value, &pitch_str, true, motion.knob_active[3].value, motion, stem, &p);

        // 5. Compact Footer (350..386): Distinct Semantic Components
        //    - Left: Solid Primary Action Button (Test / Stop)
        //    - Right: Native Checkbox Preference ([✓] Tray) + Plain Shortcut Text (Alt+Shift+K)
        let ty = WIN_H - 30.0;

        // Primary Solid CTA Button (Test / Stop)
        let tst_x = 16.0;
        let tst_w = 82.0;
        let test_hov = in_rect(self.hover_x, self.hover_y, tst_x, ty, tst_w, 24.0);
        let test_prs = self.pressed_btn == Some(HitTarget::TestButton);
        let t_off = if test_prs { 0.8 } else { 0.0 };
        let tst_p = motion.power_at(tst_x + tst_w * 0.5, ty + 12.0);
        let tst_s = motion.surge_at(tst_x + tst_w * 0.5, ty + 12.0);
        let off_fill = if test_prs {
            Color::rgb(0.14, 0.14, 0.15)
        } else if test_hov {
            Color::rgb(0.24, 0.24, 0.26)
        } else {
            Color::rgb(0.18, 0.18, 0.195)
        };
        let on_fill = if demo_playing {
            Color::rgb(0.92, 0.30, 0.34).with_alpha(if test_hov { 1.0 } else { 0.92 })
        } else {
            stem.with_alpha(if test_prs { 0.80 } else if test_hov { 1.0 } else { 0.90 })
        };
        let solid_fill = energize(off_fill, on_fill, tst_p, tst_s);
        let on_fg = if demo_playing { Color::rgb(0.98, 0.98, 0.98) } else { Color::rgb(0.06, 0.06, 0.06) };
        let solid_fg = lerp_color(p.ink_secondary, on_fg, tst_p);
        c.fill_round_rect(tst_x, ty + t_off, tst_w, 24.0, 7.0, solid_fill);
        if !test_prs {
            c.draw_line(
                tst_x + 5.0,
                ty + t_off + 0.8,
                tst_x + tst_w - 5.0,
                ty + t_off + 0.8,
                0.8,
                Color::rgba(1.0, 1.0, 1.0, 0.12 + tst_p * 0.16 + tst_s * 0.4),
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

        // Proper Native Checkbox Preference for Minimize-to-Tray
        let cb_x = WIN_W - 154.0;
        let cb_y = ty + 5.0;
        let cb_hov = in_rect(self.hover_x, self.hover_y, cb_x, ty, 62.0, 24.0);
        let checked = settings.minimize_to_tray;
        let cb_p = motion.power_at(cb_x + 7.0, cb_y + 7.0);
        let cb_s = motion.surge_at(cb_x + 7.0, cb_y + 7.0);
        let cb_off_fill = if checked {
            Color::rgb(0.24, 0.24, 0.26)
        } else if cb_hov {
            Color::rgba(1.0, 1.0, 1.0, 0.10)
        } else {
            Color::rgba(1.0, 1.0, 1.0, 0.04)
        };
        let cb_on_fill = if checked { stem } else { cb_off_fill };
        c.fill_round_rect(
            cb_x,
            cb_y,
            14.0,
            14.0,
            3.5,
            if checked { energize(cb_off_fill, cb_on_fill, cb_p, cb_s) } else { cb_off_fill },
        );
        let cb_off_border = if cb_hov { Color::rgba(1.0, 1.0, 1.0, 0.30) } else { p.border };
        c.stroke_round_rect(
            cb_x,
            cb_y,
            14.0,
            14.0,
            3.5,
            1.0,
            if checked { energize(cb_off_border, stem, cb_p, cb_s) } else { cb_off_border },
        );
        if checked {
            // Crisp checkmark glyph inside checkbox
            let chk = lerp_color(p.ink_secondary, Color::rgb(0.06, 0.06, 0.06), cb_p);
            c.draw_line(cb_x + 3.2, cb_y + 7.2, cb_x + 5.8, cb_y + 10.0, 1.6, chk);
            c.draw_line(cb_x + 5.8, cb_y + 10.0, cb_x + 10.8, cb_y + 4.2, 1.6, chk);
        }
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

        // Plain muted keyboard shortcut hint (not a fake button)
        c.draw_text_font(
            FONT_MONO,
            "Alt+Shift+K",
            WIN_W - 88.0,
            ty,
            72.0,
            24.0,
            9.0,
            FontWeight::Normal,
            p.ink_muted,
            TextAlign::Right,
        );

        // 6. Animated Floating Switch Dropdown Overlay
        let dd = ease_out_cubic(motion.dropdown_open.value);
        if dd > 0.01 {
            c.fill_rect(0.0, 94.0, WIN_W, WIN_H - 94.0, Color::rgba(0.0, 0.0, 0.0, 0.44 * dd));

            let dx = 16.0;
            let dy = 98.0 - (1.0 - dd) * 8.0;
            let dw = WIN_W - 32.0;
            let dh = (256.0 * dd).max(2.0);

            c.push_clip_round_rect(dx, dy, dw, dh, 10.0);
            c.fill_round_rect(dx, dy, dw, dh, 10.0, p.dropdown_bg.with_alpha(0.96 * dd));

            let dd_p = motion.power_at(dx + dw * 0.5, dy + 16.0);
            let dd_accent = lerp_color(p.ink_secondary, stem, dd_p);
            c.fill_round_rect(
                motion.tab_pill_x.value,
                dy + 6.0,
                motion.tab_pill_w.value,
                22.0,
                5.0,
                dd_accent.with_alpha(0.18 * dd),
            );
            for (i, &tab) in FilterTab::TABS.iter().enumerate() {
                let (tx, _, tw, th) = Self::tab_rect(i);
                let sel = self.filter == tab;
                c.draw_text(
                    tab.label(),
                    tx,
                    dy + 6.0,
                    tw,
                    th,
                    10.0,
                    if sel { FontWeight::SemiBold } else { FontWeight::Normal },
                    if sel { dd_accent.with_alpha(dd) } else { p.ink_muted.with_alpha(dd) },
                    TextAlign::Center,
                );
            }
            c.draw_line(dx, dy + 33.0, dx + dw, dy + 33.0, 1.0, p.hairline.with_alpha(dd));

            let list_y = dy + 35.0;
            let list_h = (dh - 39.0).max(0.0);
            c.push_clip_round_rect(dx, list_y, dw, list_h, 0.0);
            for (idx, pack) in self.filtered_packs().iter().enumerate() {
                let ry = list_y + 5.0 + idx as f32 * 30.0 - self.dropdown_scroll;
                if ry + 30.0 < list_y || ry > list_y + list_h {
                    continue;
                }
                let is_active = settings.pack_id == pack.id;
                let hovered = in_rect(self.hover_x, self.hover_y, dx + 6.0, ry, dw - 12.0, 27.0);
                let row_stem = Color::from_rgba_u32(pack.stem_rgba);
                if is_active {
                    c.fill_round_rect(dx + 6.0, ry, dw - 12.0, 27.0, 6.0, row_stem.with_alpha(0.16 * dd));
                } else if hovered {
                    c.fill_round_rect(dx + 6.0, ry, dw - 12.0, 27.0, 6.0, p.row_hover.with_alpha(0.09 * dd));
                }

                let bar_h = if is_active { 12.0 } else { 8.0 };
                c.fill_round_rect(
                    dx + 15.0,
                    ry + (27.0 - bar_h) * 0.5,
                    if is_active { 3.5 } else { 2.5 },
                    bar_h,
                    1.5,
                    row_stem.with_alpha((if is_active { 1.0 } else { 0.68 }) * dd),
                );
                c.draw_text(
                    pack.name,
                    dx + 27.0,
                    ry,
                    220.0,
                    27.0,
                    11.5,
                    if is_active { FontWeight::SemiBold } else { FontWeight::Normal },
                    if is_active { p.ink.with_alpha(dd) } else { p.ink_secondary.with_alpha(dd) },
                    TextAlign::Left,
                );
                c.draw_text_font(
                    FONT_MONO,
                    &pack.category.label().to_uppercase(),
                    dx + dw - 86.0,
                    ry,
                    70.0,
                    27.0,
                    9.0,
                    FontWeight::Normal,
                    p.ink_muted.with_alpha(dd),
                    TextAlign::Right,
                );
            }
            c.pop_clip();
            c.pop_clip();
            c.stroke_round_rect(dx, dy, dw, dh, 10.0, 1.0, p.border.with_alpha(dd));
        }

        c.stroke_round_rect(0.5, 0.5, WIN_W - 1.0, WIN_H - 1.0, WIN_RADIUS, 1.0, p.border);
        c.pop_clip();
    }

    fn draw_glass_button_shell(
        &self,
        c: &mut Canvas<'_>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        hovered: bool,
        pressed: bool,
        border_override: Option<Color>,
        p: &Palette,
    ) {
        let dy = if pressed { 0.8 } else { 0.0 };
        let fill = if pressed {
            Color::rgba(1.0, 1.0, 1.0, 0.04)
        } else if hovered {
            Color::rgba(1.0, 1.0, 1.0, 0.09)
        } else {
            Color::rgba(1.0, 1.0, 1.0, 0.05)
        };
        let border = border_override.unwrap_or_else(|| {
            if hovered {
                Color::rgba(1.0, 1.0, 1.0, 0.22)
            } else {
                p.border
            }
        });
        c.fill_round_rect(x, y + dy, w, h, r, fill);
        c.stroke_round_rect(x, y + dy, w, h, r, 1.0, border);
        if !pressed {
            c.draw_line(
                x + r * 0.6,
                y + dy + 0.8,
                x + w - r * 0.6,
                y + dy + 0.8,
                0.75,
                Color::rgba(1.0, 1.0, 1.0, if hovered { 0.16 } else { 0.10 }),
            );
        }
    }

    fn draw_icon_btn(
        &self,
        c: &mut Canvas<'_>,
        x: f32,
        y: f32,
        size: f32,
        hovered: bool,
        pressed: bool,
        danger: bool,
        p: &Palette,
    ) {
        let dy = if pressed { 0.8 } else { 0.0 };
        let fill = if hovered {
            if danger {
                Color::rgba(0.86, 0.24, 0.28, if pressed { 0.95 } else { 0.82 })
            } else {
                Color::rgba(1.0, 1.0, 1.0, if pressed { 0.06 } else { 0.12 })
            }
        } else {
            Color::rgba(1.0, 1.0, 1.0, 0.04)
        };
        let border = if hovered && danger {
            Color::rgba(0.95, 0.35, 0.38, 0.9)
        } else if hovered {
            Color::rgba(1.0, 1.0, 1.0, 0.20)
        } else {
            p.hairline
        };
        c.fill_round_rect(x, y + dy, size, size, 6.0, fill);
        c.stroke_round_rect(x, y + dy, size, size, 6.0, 1.0, border);
    }

    fn draw_60_percent_keyboard(
        &self,
        c: &mut Canvas<'_>,
        dark: bool,
        motion: &MotionState,
        stem: Color,
        p: &Palette,
    ) {
        let case_x = 14.0;
        let case_y = 100.0;
        let case_w = WIN_W - 28.0; // 408
        let case_h = 148.0;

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

        let well_x = case_x + 6.0;
        let well_y = case_y + 6.0;
        let well_w = case_w - 12.0; // 396
        let well_h = case_h - 14.0; // 134
        c.fill_round_rect(well_x, well_y, well_w, well_h, 6.0, Color::rgba(0.02, 0.02, 0.025, 0.96));
        c.stroke_round_rect(well_x, well_y, well_w, well_h, 6.0, 1.0, Color::rgba(0.0, 0.0, 0.0, 0.6));

        // Front chin LED bar (dark slit when powered off, energizes as current reaches chin)
        let chin_p = motion.power_at(case_x + case_w * 0.5, case_y + case_h - 4.5);
        let chin_s = motion.surge_at(case_x + case_w * 0.5, case_y + case_h - 4.5);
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
            let led_col = energize(Color::rgba(0.15, 0.15, 0.16, 0.5), stem, chin_p, chin_s);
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
            let rp = motion.power_at(rx, ry);
            if rp > 0.02 {
                let rad = 7.0 + r.progress * 62.0;
                c.stroke_circle(rx, ry, rad, 1.2 * r.intensity + 0.4, stem.with_alpha(r.intensity * 0.42 * rp));
            }
        }

        for k in &self.keys {
            let tr = motion.travel(k.code).clamp(0.0, 1.0);
            let kcx = k.x + k.w * 0.5;
            let kcy = k.y + k.h * 0.5;
            let kp = motion.power_at(kcx, kcy);
            let ks = motion.surge_at(kcx, kcy);
            let gl = motion.glow(k.code).clamp(0.0, 1.0) * kp;
            let hovered = !self.dropdown_open && in_rect(self.hover_x, self.hover_y, k.x, k.y, k.w, k.h);
            let sink = tr * 2.0;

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
                    let on_sk = Color::rgb(stem.r * 0.58, stem.g * 0.58, stem.b * 0.58);
                    let on_ds = Color::rgb(
                        (stem.r * (0.86 - tr * 0.12)).clamp(0.0, 1.0),
                        (stem.g * (0.86 - tr * 0.12)).clamp(0.0, 1.0),
                        (stem.b * (0.86 - tr * 0.12)).clamp(0.0, 1.0),
                    );
                    let sk = energize(off_sk, on_sk, kp, ks * 0.7);
                    let ds = energize(off_ds, on_ds, kp, ks);
                    let lg = lerp_color(Color::rgba(0.68, 0.68, 0.72, 0.85), Color::rgb(0.07, 0.07, 0.07), kp);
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
                        stem
                    } else if ks > 0.05 {
                        energize(base_lg, stem, ks, ks * 0.6)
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
                        stem
                    } else if ks > 0.05 {
                        energize(base_lg, stem, ks, ks * 0.6)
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
                lerp_color(stem, Color::rgb(1.0, 1.0, 1.0), ks * 0.6).with_alpha((ks * 0.92).clamp(0.0, 1.0))
            } else if gl > 0.12 {
                stem.with_alpha(gl * 0.75)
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

            if !k.label.is_empty() {
                let sz = if k.label.len() > 2 { 6.6 } else if k.label.len() == 2 { 7.2 } else { 8.2 };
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
        stem: Color,
        p: &Palette,
    ) {
        let mid_y = y + h * 0.5;
        c.draw_line(x, mid_y, x + w, mid_y, 1.0, p.hairline);

        let n = motion.wave_history.len();
        let off_col = p.ink_muted.with_alpha(0.35);

        let mut prev1 = (x, mid_y);
        let mut prev2 = (x, mid_y);
        for (i, &raw) in motion.wave_history.iter().enumerate() {
            let t = i as f32 / (n - 1) as f32;
            let px_x = x + t * w;
            let seg_p = motion.power_at(px_x, mid_y);
            let seg_s = motion.surge_at(px_x, mid_y);

            let env = (t * std::f32::consts::PI).sin();
            let idle = 0.06 * seg_p;
            let base_amp = (raw.max(0.0).sqrt() * 1.15 * seg_p).clamp(idle, 1.0);
            // High-voltage electric crackle right on the leading surge wavefront
            let crackle = seg_s * 0.52 * (motion.time * 42.0 + i as f32 * 2.7).sin();

            let y1 = mid_y
                + base_amp * env * (motion.time * 7.0 + i as f32 * 0.55).sin() * (h * 0.45)
                + crackle * (h * 0.42);
            let y2 = mid_y
                + base_amp * 0.65 * env * (motion.time * 4.5 - i as f32 * 0.42).cos() * (h * 0.40)
                - crackle * (h * 0.24);
            if i > 0 {
                let primary = energize(off_col, stem, seg_p, seg_s);
                let echo = primary.with_alpha(0.28 * seg_p + seg_s * 0.35);
                if seg_p > 0.02 || seg_s > 0.02 {
                    c.draw_line(prev2.0, prev2.1, px_x, y2, 1.1, echo);
                }
                c.draw_line(prev1.0, prev1.1, px_x, y1, 1.4 + seg_p * 0.3 + seg_s * 0.9, primary);
            }
            prev1 = (px_x, y1);
            prev2 = (px_x, y2);
        }
    }

    /// Precision machined rotary knob with 270° arc track, smooth animated pointer notch,
    /// bipolar center-zero arc for Pitch, and tactile hover/grip elevation.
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
        stem: Color,
        p: &Palette,
    ) {
        let (cx, cy, _) = Self::knob_center(id);
        let kp = motion.power_at(cx, cy);
        let ks = motion.surge_at(cx, cy);
        let off_arc = Color::rgba(0.32, 0.32, 0.34, 0.55);
        let lit_arc = energize(off_arc, stem, kp, ks);

        let f = frac.clamp(0.0, 1.0);
        let arc_r = 22.0;
        let body_r = 15.8;

        // 270° sweep: start at 135° (7:30 o'clock) clockwise to 405° (4:30 o'clock)
        let start_deg = 135.0;
        let total_sweep = 270.0;

        // Outer recessed track arc
        c.draw_arc(cx, cy, arc_r, start_deg, total_sweep, 3.0, p.track);

        // Active value arc (bipolar sweeps from 12 o'clock = 270° for Pitch)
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
            // Crisp 12 o'clock center detent tick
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

        // Machined aluminum rotary dial body (subtle tactile scale when grabbed/hovered)
        let scale = 1.0 + active_t * 0.04;
        c.set_scale_around(cx, cy, scale, scale);

        // Soft drop shadow
        c.fill_circle(cx, cy + 2.0, body_r, Color::rgba(0.0, 0.0, 0.0, 0.52));
        // Outer chamfered bezel
        c.fill_circle(cx, cy, body_r, Color::rgb(0.11, 0.11, 0.12));
        let bezel_col = if ks > 0.04 {
            lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.16), lit_arc, ks)
        } else if active_t > 0.1 {
            lerp_color(Color::rgba(1.0, 1.0, 1.0, 0.24), lit_arc, active_t * kp).with_alpha(0.85)
        } else {
            Color::rgba(1.0, 1.0, 1.0, 0.16)
        };
        c.stroke_circle(cx, cy, body_r, 1.1 + ks * 0.6, bezel_col);
        // Brushed inner cap face
        c.fill_circle(cx, cy, body_r - 2.6, Color::rgb(0.175, 0.175, 0.188));
        // Subtle top-half specular rim arc
        c.draw_arc(cx, cy, body_r - 2.6, 200.0, 140.0, 0.9, Color::rgba(1.0, 1.0, 1.0, 0.15));

        // Rotating indicator notch pointing to exact current angle
        let angle_rad = (start_deg + f * total_sweep).to_radians();
        let nx0 = cx + (body_r - 8.5) * angle_rad.cos();
        let ny0 = cy + (body_r - 8.5) * angle_rad.sin();
        let nx1 = cx + (body_r - 3.2) * angle_rad.cos();
        let ny1 = cy + (body_r - 3.2) * angle_rad.sin();
        let notch_col = if ks > 0.05 {
            lit_arc
        } else if active_t > 0.1 && kp > 0.05 {
            lit_arc
        } else {
            Color::rgb(0.95, 0.95, 0.95)
        };
        c.draw_line(nx0, ny0, nx1, ny1, 2.2, notch_col);
        c.reset_transform();

        // Crisp numeric value readout + quiet label beneath the dial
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

fn in_rect(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32) -> bool {
    px >= x && px <= x + w && py >= y && py <= y + h
}

fn build_60_percent_keyboard() -> Vec<KeySpec> {
    let mut out = Vec::with_capacity(61);
    let well_x = 20.0;
    let well_y = 106.0;
    let well_w = WIN_W - 40.0; // 396.0
    let well_h = 134.0;

    let pad_x = 4.0;
    let pad_y = 4.0;
    let gap = 2.2;
    let unit = (well_w - pad_x * 2.0 + gap) / 15.0;
    let row_h = (well_h - pad_y * 2.0 - gap * 4.0) / 5.0;

    let mut add_row = |row_idx: usize, specs: &[(&'static str, &'static str, f32, KeyRole)]| {
        let y = well_y + pad_y + row_idx as f32 * (row_h + gap);
        let mut cur_u = 0.0f32;
        for &(code, label, u_w, role) in specs {
            let x = well_x + pad_x + cur_u * unit;
            let w = u_w * unit - gap;
            let nx = ((x + w * 0.5) - well_x) / well_w;
            let ny = ((y + row_h * 0.5) - well_y) / well_h;
            out.push(KeySpec { code, label, x, y, w, h: row_h, nx, ny, role });
            cur_u += u_w;
        }
    };

    use KeyRole::{Accent, Alpha, Modifier};

    add_row(0, &[
        ("Escape", "ESC", 1.0, Accent),
        ("Digit1", "1", 1.0, Alpha), ("Digit2", "2", 1.0, Alpha), ("Digit3", "3", 1.0, Alpha),
        ("Digit4", "4", 1.0, Alpha), ("Digit5", "5", 1.0, Alpha), ("Digit6", "6", 1.0, Alpha),
        ("Digit7", "7", 1.0, Alpha), ("Digit8", "8", 1.0, Alpha), ("Digit9", "9", 1.0, Alpha),
        ("Digit0", "0", 1.0, Alpha), ("Minus", "-", 1.0, Alpha), ("Equal", "=", 1.0, Alpha),
        ("Backspace", "BKSP", 2.0, Modifier),
    ]);
    add_row(1, &[
        ("Tab", "TAB", 1.5, Modifier),
        ("KeyQ", "Q", 1.0, Alpha), ("KeyW", "W", 1.0, Alpha), ("KeyE", "E", 1.0, Alpha),
        ("KeyR", "R", 1.0, Alpha), ("KeyT", "T", 1.0, Alpha), ("KeyY", "Y", 1.0, Alpha),
        ("KeyU", "U", 1.0, Alpha), ("KeyI", "I", 1.0, Alpha), ("KeyO", "O", 1.0, Alpha),
        ("KeyP", "P", 1.0, Alpha), ("BracketLeft", "[", 1.0, Alpha), ("BracketRight", "]", 1.0, Alpha),
        ("Backslash", "\\", 1.5, Modifier),
    ]);
    add_row(2, &[
        ("CapsLock", "CAPS", 1.75, Modifier),
        ("KeyA", "A", 1.0, Alpha), ("KeyS", "S", 1.0, Alpha), ("KeyD", "D", 1.0, Alpha),
        ("KeyF", "F", 1.0, Alpha), ("KeyG", "G", 1.0, Alpha), ("KeyH", "H", 1.0, Alpha),
        ("KeyJ", "J", 1.0, Alpha), ("KeyK", "K", 1.0, Alpha), ("KeyL", "L", 1.0, Alpha),
        ("Semicolon", ";", 1.0, Alpha), ("Quote", "'", 1.0, Alpha),
        ("Enter", "ENTER", 2.25, Accent),
    ]);
    add_row(3, &[
        ("ShiftLeft", "SHIFT", 2.25, Modifier),
        ("KeyZ", "Z", 1.0, Alpha), ("KeyX", "X", 1.0, Alpha), ("KeyC", "C", 1.0, Alpha),
        ("KeyV", "V", 1.0, Alpha), ("KeyB", "B", 1.0, Alpha), ("KeyN", "N", 1.0, Alpha),
        ("KeyM", "M", 1.0, Alpha), ("Comma", ",", 1.0, Alpha), ("Period", ".", 1.0, Alpha),
        ("Slash", "/", 1.0, Alpha),
        ("ShiftRight", "SHIFT", 2.75, Modifier),
    ]);
    add_row(4, &[
        ("ControlLeft", "CTRL", 1.25, Modifier),
        ("MetaLeft", "WIN", 1.25, Modifier),
        ("AltLeft", "ALT", 1.25, Modifier),
        ("Space", "", 6.25, Alpha),
        ("AltRight", "ALT", 1.25, Modifier),
        ("Fn", "FN", 1.25, Modifier),
        ("Menu", "MENU", 1.25, Modifier),
        ("ControlRight", "CTRL", 1.25, Modifier),
    ]);
    out
}
