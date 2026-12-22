//! Smooth 60fps UI motion engine: critically-damped springs for tactile keycap/hero bounce,
//! cubic-eased dropdown unfurl, switch-selection crossfade/slide, sliding category filter pill,
//! smooth RGB accent morphing, and expanding plate acoustic ripples.

use std::collections::HashMap;
use hc_glass::d2d::Color;

#[derive(Clone, Copy, Debug)]
pub struct SmoothVal {
    pub value: f32,
    pub target: f32,
    pub speed: f32,
}

impl SmoothVal {
    pub fn new(initial: f32, speed: f32) -> Self {
        Self { value: initial, target: initial, speed }
    }

    pub fn set(&mut self, target: f32) {
        self.target = target;
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let alpha = 1.0 - (-self.speed * dt.min(0.05)).exp();
        self.value += (self.target - self.value) * alpha;
        if (self.target - self.value).abs() < 0.0015 {
            self.value = self.target;
            false
        } else {
            true
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AcousticRipple {
    pub nx: f32,
    pub ny: f32,
    pub progress: f32,
    pub intensity: f32,
}

pub struct MotionState {
    /// 3D keycap hero press scale/bounce (0.0 resting .. 1.0 pressed)
    pub hero_press: SmoothVal,
    /// Switch-change reveal transition (0.0 -> 1.0 slide-up & fade-in on every switch pick)
    pub switch_reveal: f32,
    /// Dropdown open/close animation (0.0 closed .. 1.0 fully open)
    pub dropdown_open: SmoothVal,
    /// Sliding category filter pill horizontal position & width
    pub tab_pill_x: SmoothVal,
    pub tab_pill_w: SmoothVal,
    /// Power toggle knob glide (0.0 .. 1.0)
    pub power_knob: SmoothVal,
    /// Power state for electric current propagation
    pub power_on: bool,
    /// Electric power wave front (0.0 = fully off .. 1.35 = fully energized & settled)
    pub power_wave: f32,
    /// Smoothly morphing RGB accent color when switching packs
    pub stem_r: SmoothVal,
    pub stem_g: SmoothVal,
    pub stem_b: SmoothVal,
    /// Per-keycap smooth vertical travel (0.0 .. 1.0)
    pub key_travel: HashMap<&'static str, SmoothVal>,
    /// Per-keycap phosphor afterglow decay (0.0 .. 1.0)
    pub key_glow: HashMap<&'static str, f32>,
    /// Expanding acoustic shockwave ripples on the switch plate
    pub ripples: Vec<AcousticRipple>,
    /// Clock phase for living oscilloscope breath
    pub time: f32,
    /// Smoothly animated rotary knob display fractions (0.0 ..= 1.0)
    pub knob_vol: SmoothVal,
    pub knob_stereo: SmoothVal,
    pub knob_release: SmoothVal,
    pub knob_pitch: SmoothVal,
    /// Per-knob subtle hover/grip scale (0.0 resting .. 1.0 active)
    pub knob_active: [SmoothVal; 4],
    /// Rolling 40-sample waveform history
    pub wave_history: [f32; 40],
}

impl MotionState {
    pub fn new(
        initial_stem: Color,
        enabled: bool,
        vol: f32,
        stereo: f32,
        release: f32,
        pitch: f32,
    ) -> Self {
        Self {
            hero_press: SmoothVal::new(0.0, 26.0),
            switch_reveal: 1.0,
            dropdown_open: SmoothVal::new(0.0, 18.0),
            tab_pill_x: SmoothVal::new(10.0, 20.0),
            tab_pill_w: SmoothVal::new(42.0, 20.0),
            power_knob: SmoothVal::new(if enabled { 1.0 } else { 0.0 }, 20.0),
            power_on: enabled,
            power_wave: if enabled { 1.35 } else { 0.0 },
            stem_r: SmoothVal::new(initial_stem.r, 10.0),
            stem_g: SmoothVal::new(initial_stem.g, 10.0),
            stem_b: SmoothVal::new(initial_stem.b, 10.0),
            key_travel: HashMap::new(),
            key_glow: HashMap::new(),
            ripples: Vec::with_capacity(14),
            time: 0.0,
            knob_vol: SmoothVal::new(vol.clamp(0.0, 1.0), 22.0),
            knob_stereo: SmoothVal::new(stereo.clamp(0.0, 1.0), 22.0),
            knob_release: SmoothVal::new(release.clamp(0.0, 1.0), 22.0),
            knob_pitch: SmoothVal::new(((pitch / 0.30) + 0.5).clamp(0.0, 1.0), 22.0),
            knob_active: [
                SmoothVal::new(0.0, 18.0),
                SmoothVal::new(0.0, 18.0),
                SmoothVal::new(0.0, 18.0),
                SmoothVal::new(0.0, 18.0),
            ],
            wave_history: [0.0; 40],
        }
    }

    pub fn set_power(&mut self, on: bool) {
        self.power_on = on;
        self.power_knob.set(if on { 1.0 } else { 0.0 });
        if on {
            if self.power_wave < 0.05 {
                self.power_wave = 0.0;
            }
        } else {
            self.power_wave = self.power_wave.min(1.0);
        }
    }

    /// Normalized distance `[0.0 .. 1.0]` from the circular Power button center `(402, 68)`.
    #[inline]
    fn power_dist(x: f32, y: f32) -> f32 {
        ((x - 402.0).hypot(y - 68.0) / 465.0).clamp(0.0, 1.0)
    }

    /// Energized level `[0.0 .. 1.0]` at screen point `(x, y)` as current flows from the Power button.
    pub fn power_at(&self, x: f32, y: f32) -> f32 {
        let d = Self::power_dist(x, y);
        if self.power_on {
            let t = ((self.power_wave - d) / 0.16).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        } else {
            // Smooth capacitor discharge draining back toward the power button
            let t = ((self.power_wave - (1.0 - d) * 0.22) / 0.78).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }
    }

    /// Leading-edge electric current inrush flash `[0.0 .. 1.0]` right as the wavefront crosses `(x, y)`.
    pub fn surge_at(&self, x: f32, y: f32) -> f32 {
        if !self.power_on || self.power_wave <= 0.001 || self.power_wave >= 1.28 {
            return 0.0;
        }
        let d = Self::power_dist(x, y);
        let delta = (self.power_wave - d).abs();
        if delta < 0.085 {
            let s = 1.0 - delta / 0.085;
            s * s
        } else {
            0.0
        }
    }

    pub fn set_stem_target(&mut self, c: Color) {
        self.stem_r.set(c.r);
        self.stem_g.set(c.g);
        self.stem_b.set(c.b);
        self.switch_reveal = 0.0;
        self.hero_press.value = 1.0;
        self.hero_press.set(0.0);
    }

    pub fn current_stem(&self) -> Color {
        Color::rgb(
            self.stem_r.value.clamp(0.0, 1.0),
            self.stem_g.value.clamp(0.0, 1.0),
            self.stem_b.value.clamp(0.0, 1.0),
        )
    }

    pub fn on_key(&mut self, code: &'static str, down: bool, plate_pos: Option<(f32, f32)>) {
        let tr = self
            .key_travel
            .entry(code)
            .or_insert_with(|| SmoothVal::new(0.0, 32.0));
        if down {
            tr.set(1.0);
            self.key_glow.insert(code, 1.0);
            self.hero_press.value = 1.0;
            self.hero_press.set(0.0);
            if let Some((nx, ny)) = plate_pos {
                if self.ripples.len() >= 12 {
                    self.ripples.remove(0);
                }
                self.ripples.push(AcousticRipple {
                    nx,
                    ny,
                    progress: 0.0,
                    intensity: 1.0,
                });
            }
        } else {
            tr.set(0.0);
        }
    }

    pub fn travel(&self, code: &str) -> f32 {
        self.key_travel.get(code).map(|s| s.value).unwrap_or(0.0)
    }

    pub fn glow(&self, code: &str) -> f32 {
        self.key_glow.get(code).copied().unwrap_or(0.0)
    }

    pub fn tick(&mut self, dt: f32, peak: f32) {
        let dt = dt.min(0.05);
        self.time += dt;
        self.hero_press.step(dt);
        self.dropdown_open.step(dt);
        self.tab_pill_x.step(dt);
        self.tab_pill_w.step(dt);
        self.power_knob.step(dt);
        if self.power_on {
            if self.power_wave < 1.35 {
                self.power_wave = (self.power_wave + dt * 1.75).min(1.35);
            }
        } else if self.power_wave > 0.0 {
            self.power_wave = (self.power_wave - dt * 2.4).max(0.0);
        }
        self.stem_r.step(dt);
        self.stem_g.step(dt);
        self.stem_b.step(dt);
        self.knob_vol.step(dt);
        self.knob_stereo.step(dt);
        self.knob_release.step(dt);
        self.knob_pitch.step(dt);
        for ka in &mut self.knob_active {
            ka.step(dt);
        }

        if self.switch_reveal < 1.0 {
            self.switch_reveal = (self.switch_reveal + dt * 5.2).min(1.0);
        }

        for tr in self.key_travel.values_mut() {
            tr.step(dt);
        }
        self.key_glow.retain(|_, g| {
            *g *= (1.0 - dt * 5.5).max(0.0);
            *g > 0.015
        });
        for r in &mut self.ripples {
            r.progress += dt * 2.5;
            r.intensity = (1.0 - r.progress).max(0.0);
        }
        self.ripples.retain(|r| r.progress < 1.0);

        self.wave_history.rotate_left(1);
        let last = self.wave_history.len() - 1;
        self.wave_history[last] = peak;
    }
}
