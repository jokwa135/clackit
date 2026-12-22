//! Smooth 60fps UI motion engine: true spring-damper physics for tactile keycap/hero bounce,
//! overlay unfurls, gliding segmented pills, animated checkboxes, smooth button hover/press,
//! gliding dropdown row highlight, layout wave transitions, live WPM, and stereo audio wave.

use std::collections::{HashMap, VecDeque};

use hc_audio::mixer::WAVE_SLOTS;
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

    pub fn snap(&mut self, val: f32) {
        self.value = val;
        self.target = val;
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let alpha = 1.0 - (-self.speed * dt.min(0.05)).exp();
        self.value += (self.target - self.value) * alpha;
        if (self.target - self.value).abs() < 0.0012 {
            self.value = self.target;
            false
        } else {
            true
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SpringVal {
    pub value: f32,
    pub vel: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl SpringVal {
    pub fn new(initial: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value: initial,
            vel: 0.0,
            target: initial,
            stiffness,
            damping,
        }
    }

    pub fn set(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, val: f32) {
        self.value = val;
        self.target = val;
        self.vel = 0.0;
    }

    pub fn impulse(&mut self, v: f32) {
        self.vel += v;
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let dt = dt.min(0.033);
        let steps = 2;
        let sub_dt = dt / steps as f32;
        for _ in 0..steps {
            let force = (self.target - self.value) * self.stiffness - self.vel * self.damping;
            self.vel += force * sub_dt;
            self.value += self.vel * sub_dt;
        }
        if (self.target - self.value).abs() < 0.0015 && self.vel.abs() < 0.005 {
            self.value = self.target;
            self.vel = 0.0;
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
    pub hero_press: SpringVal,
    pub switch_reveal: f32,
    pub dropdown_open: SpringVal,
    pub settings_open: SpringVal,
    pub tab_pill_x: SpringVal,
    pub tab_pill_w: SpringVal,
    pub layout_pill_x: SpringVal,
    pub layout_pill_w: SpringVal,
    pub mod_pill_x: SpringVal,
    pub mod_pill_w: SpringVal,
    pub mouse_pill_x: SpringVal,
    pub mouse_pill_w: SpringVal,
    pub power_knob: SmoothVal,
    pub power_on: bool,
    pub power_wave: f32,
    pub stem_r: SmoothVal,
    pub stem_g: SmoothVal,
    pub stem_b: SmoothVal,
    pub key_travel: HashMap<&'static str, SpringVal>,
    pub key_glow: HashMap<&'static str, f32>,
    pub ripples: Vec<AcousticRipple>,
    pub time: f32,
    pub knob_vol: SmoothVal,
    pub knob_stereo: SmoothVal,
    pub knob_release: SmoothVal,
    pub knob_pitch: SmoothVal,
    pub knob_active: [SmoothVal; 4],
    /// Smooth hover/press states: 0=Gear, 1=Min, 2=Close, 3=SwitchPicker, 4=HeroKeycap, 5=TestBtn
    pub btn_hover: [SmoothVal; 6],
    pub btn_press: [SmoothVal; 6],
    /// Animated checkboxes: 0=Tray, 1=Startup, 2=Fullscreen, 3=WPM
    pub cb_anim: [SmoothVal; 4],
    pub dropdown_hover_y: SmoothVal,
    pub dropdown_hover_alpha: SmoothVal,
    pub dropdown_scroll_anim: SmoothVal,
    pub layout_wave: f32,
    pub win_anim_w: SmoothVal,
    pub win_anim_h: SmoothVal,
    pub wave_l: [f32; WAVE_SLOTS],
    pub wave_r: [f32; WAVE_SLOTS],
    pub stroke_times: VecDeque<f32>,
    pub wpm_display: SmoothVal,
    pub wpm_alpha: SmoothVal,
}

impl MotionState {
    pub fn new(
        initial_stem: Color,
        enabled: bool,
        vol: f32,
        stereo: f32,
        release: f32,
        pitch: f32,
        init_w: f32,
        init_h: f32,
    ) -> Self {
        Self {
            hero_press: SpringVal::new(0.0, 520.0, 26.0),
            switch_reveal: 1.0,
            dropdown_open: SpringVal::new(0.0, 340.0, 24.0),
            settings_open: SpringVal::new(0.0, 340.0, 24.0),
            tab_pill_x: SpringVal::new(10.0, 420.0, 28.0),
            tab_pill_w: SpringVal::new(42.0, 420.0, 28.0),
            layout_pill_x: SpringVal::new(0.0, 420.0, 28.0),
            layout_pill_w: SpringVal::new(40.0, 420.0, 28.0),
            mod_pill_x: SpringVal::new(0.0, 420.0, 28.0),
            mod_pill_w: SpringVal::new(40.0, 420.0, 28.0),
            mouse_pill_x: SpringVal::new(0.0, 420.0, 28.0),
            mouse_pill_w: SpringVal::new(40.0, 420.0, 28.0),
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
            btn_hover: [SmoothVal::new(0.0, 20.0); 6],
            btn_press: [SmoothVal::new(0.0, 28.0); 6],
            cb_anim: [SmoothVal::new(0.0, 20.0); 4],
            dropdown_hover_y: SmoothVal::new(0.0, 26.0),
            dropdown_hover_alpha: SmoothVal::new(0.0, 22.0),
            dropdown_scroll_anim: SmoothVal::new(0.0, 22.0),
            layout_wave: 2.0,
            win_anim_w: SmoothVal::new(init_w, 18.0),
            win_anim_h: SmoothVal::new(init_h, 18.0),
            wave_l: [0.0; WAVE_SLOTS],
            wave_r: [0.0; WAVE_SLOTS],
            stroke_times: VecDeque::with_capacity(64),
            wpm_display: SmoothVal::new(0.0, 6.0),
            wpm_alpha: SmoothVal::new(0.0, 8.0),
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

    #[inline]
    fn power_dist(x: f32, y: f32, px: f32, py: f32, diag: f32) -> f32 {
        ((x - px).hypot(y - py) / diag.max(120.0)).clamp(0.0, 1.0)
    }

    pub fn power_at(&self, x: f32, y: f32, px: f32, py: f32, diag: f32) -> f32 {
        let d = Self::power_dist(x, y, px, py, diag);
        if self.power_on {
            let t = ((self.power_wave - d) / 0.16).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        } else {
            let t = ((self.power_wave - (1.0 - d) * 0.22) / 0.78).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }
    }

    pub fn surge_at(&self, x: f32, y: f32, px: f32, py: f32, diag: f32) -> f32 {
        if !self.power_on || self.power_wave <= 0.001 || self.power_wave >= 1.28 {
            return 0.0;
        }
        let d = Self::power_dist(x, y, px, py, diag);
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
        self.hero_press.impulse(-2.5);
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
            .or_insert_with(|| SpringVal::new(0.0, 540.0, 28.0));
        if down {
            tr.set(1.0);
            tr.impulse(6.5);
            self.key_glow.insert(code, 1.0);
            self.hero_press.value = 1.0;
            self.hero_press.set(0.0);
            self.hero_press.impulse(-2.0);
            self.stroke_times.push_back(self.time);
            while self.stroke_times.len() > 64 {
                self.stroke_times.pop_front();
            }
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
            tr.impulse(-3.2);
        }
    }

    pub fn travel(&self, code: &str) -> f32 {
        self.key_travel.get(code).map(|s| s.value).unwrap_or(0.0)
    }

    pub fn glow(&self, code: &str) -> f32 {
        self.key_glow.get(code).copied().unwrap_or(0.0)
    }

    pub fn tick(&mut self, dt: f32, wave_l: &[f32; WAVE_SLOTS], wave_r: &[f32; WAVE_SLOTS]) {
        let dt = dt.min(0.05);
        self.time += dt;
        self.hero_press.step(dt);
        self.dropdown_open.step(dt);
        self.settings_open.step(dt);
        self.tab_pill_x.step(dt);
        self.tab_pill_w.step(dt);
        self.layout_pill_x.step(dt);
        self.layout_pill_w.step(dt);
        self.mod_pill_x.step(dt);
        self.mod_pill_w.step(dt);
        self.mouse_pill_x.step(dt);
        self.mouse_pill_w.step(dt);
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
        for bh in &mut self.btn_hover {
            bh.step(dt);
        }
        for bp in &mut self.btn_press {
            bp.step(dt);
        }
        for cb in &mut self.cb_anim {
            cb.step(dt);
        }
        self.dropdown_hover_y.step(dt);
        self.dropdown_hover_alpha.step(dt);
        self.dropdown_scroll_anim.step(dt);
        if self.layout_wave < 1.6 {
            self.layout_wave = (self.layout_wave + dt * 3.8).min(1.6);
        }
        self.win_anim_w.step(dt);
        self.win_anim_h.step(dt);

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

        for i in 0..WAVE_SLOTS {
            self.wave_l[i] += (wave_l[i] - self.wave_l[i]) * 0.55;
            self.wave_r[i] += (wave_r[i] - self.wave_r[i]) * 0.55;
        }

        while let Some(&front) = self.stroke_times.front() {
            if self.time - front > 5.0 {
                self.stroke_times.pop_front();
            } else {
                break;
            }
        }
        let recent = self.stroke_times.len();
        let last_age = self.stroke_times.back().map(|&t| self.time - t).unwrap_or(99.0);
        if recent >= 2 && last_age < 3.5 {
            let span = (self.time - self.stroke_times[0]).max(0.6);
            let wpm = ((recent as f32 / 5.0) * (60.0 / span)).clamp(0.0, 240.0);
            self.wpm_display.set(wpm);
            self.wpm_alpha.set(1.0);
        } else {
            self.wpm_alpha.set(0.0);
        }
        self.wpm_display.step(dt);
        self.wpm_alpha.step(dt);
    }
}
