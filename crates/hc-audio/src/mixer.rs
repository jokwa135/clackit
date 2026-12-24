//! Low-latency Windows WASAPI / cross-platform cpal polyphonic acoustic mixer.
//! Implements equal-power QWERTY spatial panning, per-strike pitch jitter,
//! cadence-aware micro-dynamics, Board Mod DSP, stabilizer mix-and-match,
//! mouse microswitch synthesis, real stereo oscilloscope ring, 16-bit & f32 output,
//! and automatic default output device hot-swap.

#![allow(unsafe_op_in_unsafe_fn)]

use std::collections::VecDeque;
use std::f32::consts::FRAC_PI_4;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;
#[cfg(windows)]
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
};
#[cfg(windows)]
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};

use crate::custom::load_any_pack;
use crate::pack::{DEFAULT_PACK, KeySlices, LoadedPack, is_stabilizer_key, key_pan_position};
use crate::settings::{BoardMod, MouseClickMode};

const MAX_VOICES: usize = 32;
pub const WAVE_SLOTS: usize = 48;

struct Voice {
    pack: Arc<LoadedPack>,
    end_frame: usize,
    pos: f64,
    step: f64,
    gain_l: f32,
    gain_r: f32,
}

enum MixerCmd {
    Trigger {
        pack: Arc<LoadedPack>,
        slice: [u32; 2],
        pan: f32,
        gain_mult: f32,
        pitch_offset: f32,
    },
    Shutdown,
}

struct EngineState {
    data_dir: PathBuf,
    active_pack: Option<Arc<LoadedPack>>,
    stab_pack: Option<Arc<LoadedPack>>,
    cache: VecDeque<Arc<LoadedPack>>,
}

struct WaveRing {
    l: [f32; WAVE_SLOTS],
    r: [f32; WAVE_SLOTS],
    cursor: usize,
}

impl WaveRing {
    fn new() -> Self {
        Self {
            l: [0.0; WAVE_SLOTS],
            r: [0.0; WAVE_SLOTS],
            cursor: 0,
        }
    }

    fn push(&mut self, sl: f32, sr: f32) {
        self.l[self.cursor] = sl;
        self.r[self.cursor] = sr;
        self.cursor = (self.cursor + 1) % WAVE_SLOTS;
    }

    fn copy_ordered(&self, out_l: &mut [f32; WAVE_SLOTS], out_r: &mut [f32; WAVE_SLOTS]) {
        for i in 0..WAVE_SLOTS {
            let idx = (self.cursor + i) % WAVE_SLOTS;
            out_l[i] = self.l[idx];
            out_r[i] = self.r[idx];
        }
    }
}

struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1_l: f32,
    z2_l: f32,
    z1_r: f32,
    z2_r: f32,
}

impl Biquad {
    fn from_coeffs(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0: (b0 / a0) as f32,
            b1: (b1 / a0) as f32,
            b2: (b2 / a0) as f32,
            a1: (a1 / a0) as f32,
            a2: (a2 / a0) as f32,
            z1_l: 0.0,
            z2_l: 0.0,
            z1_r: 0.0,
            z2_r: 0.0,
        }
    }

    fn lowpass(sr: f64, freq: f64, q: f64) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * (freq / sr).clamp(0.001, 0.45);
        let alpha = w0.sin() / (2.0 * q);
        let cos_w0 = w0.cos();
        let b1 = 1.0 - cos_w0;
        let b0 = b1 * 0.5;
        Self::from_coeffs(b0, b1, b0, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha)
    }

    fn highpass(sr: f64, freq: f64, q: f64) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * (freq / sr).clamp(0.001, 0.45);
        let alpha = w0.sin() / (2.0 * q);
        let cos_w0 = w0.cos();
        let b0 = (1.0 + cos_w0) * 0.5;
        Self::from_coeffs(b0, -(1.0 + cos_w0), b0, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha)
    }

    fn peaking(sr: f64, freq: f64, q: f64, db: f64) -> Self {
        let a = 10.0f64.powf(db / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * (freq / sr).clamp(0.001, 0.45);
        let alpha = w0.sin() / (2.0 * q);
        let cos_w0 = w0.cos();
        Self::from_coeffs(
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        )
    }

    fn low_shelf(sr: f64, freq: f64, db: f64) -> Self {
        let a = 10.0f64.powf(db / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * (freq / sr).clamp(0.001, 0.45);
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / 0.9 - 1.0) + 2.0).max(0.1).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        Self::from_coeffs(
            a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
            a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
            (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
            -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
            (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
        )
    }

    fn high_shelf(sr: f64, freq: f64, db: f64) -> Self {
        let a = 10.0f64.powf(db / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * (freq / sr).clamp(0.001, 0.45);
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / 0.9 - 1.0) + 2.0).max(0.1).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        Self::from_coeffs(
            a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
            a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
            (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
            2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
            (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
        )
    }

    #[inline]
    fn step(&mut self, xl: f32, xr: f32) -> (f32, f32) {
        let yl = self.b0 * xl + self.z1_l;
        self.z1_l = self.b1 * xl - self.a1 * yl + self.z2_l;
        self.z2_l = self.b2 * xl - self.a2 * yl;

        let yr = self.b0 * xr + self.z1_r;
        self.z1_r = self.b1 * xr - self.a1 * yr + self.z2_r;
        self.z2_r = self.b2 * xr - self.a2 * yr;
        (yl, yr)
    }
}

struct DspState {
    foam_lp: Biquad,
    foam_shelf: Biquad,
    tape_hp: Biquad,
    tape_peak: Biquad,
    tape_hi: Biquad,
    hollow_peak: Biquad,
    comb_l: [f32; 1024],
    comb_r: [f32; 1024],
    comb_pos: usize,
    tap1: usize,
    tap2: usize,
}

impl DspState {
    fn new(sample_rate: u32) -> Self {
        let sr = (sample_rate.max(8000)) as f64;
        let tap1 = ((sr * 0.0051).round() as usize).clamp(16, 1000);
        let tap2 = ((sr * 0.0094).round() as usize).clamp(24, 1020);
        Self {
            foam_lp: Biquad::lowpass(sr, 1150.0, 0.72),
            foam_shelf: Biquad::low_shelf(sr, 230.0, 7.0),
            tape_hp: Biquad::highpass(sr, 170.0, 0.707),
            tape_peak: Biquad::peaking(sr, 2350.0, 1.35, 8.5),
            tape_hi: Biquad::high_shelf(sr, 5200.0, 4.0),
            hollow_peak: Biquad::peaking(sr, 960.0, 2.2, 6.5),
            comb_l: [0.0; 1024],
            comb_r: [0.0; 1024],
            comb_pos: 0,
            tap1,
            tap2,
        }
    }

    #[inline]
    fn process(&mut self, mod_kind: BoardMod, in_l: f32, in_r: f32) -> (f32, f32) {
        match mod_kind {
            BoardMod::Stock => (in_l, in_r),
            BoardMod::Foam => {
                // Deep muted poron-foam thock
                let (l, r) = self.foam_lp.step(in_l, in_r);
                let (l, r) = self.foam_shelf.step(l, r);
                (l * 1.15, r * 1.15)
            }
            BoardMod::Tape => {
                // Crisp, bright, marbly painter's tape pop
                let (l, r) = self.tape_hp.step(in_l, in_r);
                let (l, r) = self.tape_peak.step(l, r);
                self.tape_hi.step(l, r)
            }
            BoardMod::Hollow => {
                // Un-foamed tray-mount case cavity resonance
                let (pl, pr) = self.hollow_peak.step(in_l, in_r);
                let r1 = (self.comb_pos + 1024 - self.tap1) & 1023;
                let r2 = (self.comb_pos + 1024 - self.tap2) & 1023;
                let d1_l = self.comb_l[r1];
                let d1_r = self.comb_r[r1];
                let d2_l = self.comb_l[r2];
                let d2_r = self.comb_r[r2];
                let ol = pl + d1_l * 0.42 + d2_l * 0.26;
                let or = pr + d1_r * 0.42 + d2_r * 0.26;
                self.comb_l[self.comb_pos] = pl + d1_l * 0.28;
                self.comb_r[self.comb_pos] = pr + d1_r * 0.28;
                self.comb_pos = (self.comb_pos + 1) & 1023;
                (ol, or)
            }
        }
    }
}

const MOUSE_MX_MASTER_MP3: &[u8] = include_bytes!("../../../assets/mouse/mx-master-3.mp3");
const MOUSE_RIVAL_3_MP3: &[u8] = include_bytes!("../../../assets/mouse/rival-3.mp3");
const MOUSE_ASUS_MP3: &[u8] = include_bytes!("../../../assets/mouse/asus-mouse.mp3");

struct MouseBank {
    micro: Arc<LoadedPack>,
    tactile: Arc<LoadedPack>,
    crisp: Arc<LoadedPack>,
}

impl MouseBank {
    fn load() -> Self {
        Self {
            micro: Arc::new(decode_real_mouse_pack("mx-master-3", MOUSE_MX_MASTER_MP3, 4)),
            tactile: Arc::new(decode_real_mouse_pack("rival-3", MOUSE_RIVAL_3_MP3, 7)),
            crisp: Arc::new(decode_real_mouse_pack("asus-mouse", MOUSE_ASUS_MP3, 7)),
        }
    }

    fn get(&self, mode: MouseClickMode) -> Option<Arc<LoadedPack>> {
        match mode {
            MouseClickMode::Off => None,
            MouseClickMode::Micro => Some(self.micro.clone()),
            MouseClickMode::Tactile => Some(self.tactile.clone()),
            MouseClickMode::Crisp => Some(self.crisp.clone()),
        }
    }
}

fn trim_onset_slice(
    pcm: &[f32],
    channels: usize,
    sr: u32,
    start_ms: usize,
    end_ms: usize,
) -> Option<[u32; 2]> {
    let total_frames = pcm.len() / channels.max(1);
    let win_start = ((start_ms * sr as usize) / 1000).min(total_frames);
    let win_end = ((end_ms * sr as usize) / 1000).min(total_frames);
    if win_end <= win_start + 32 {
        return None;
    }
    let mut peak = 0.0f32;
    for f in win_start..win_end {
        for c in 0..channels {
            peak = peak.max(pcm[f * channels + c].abs());
        }
    }
    if peak < 1e-4 {
        return None;
    }
    let thresh = peak * 0.03;
    let mut onset = win_start;
    for f in win_start..win_end {
        let mut mag = 0.0f32;
        for c in 0..channels {
            mag = mag.max(pcm[f * channels + c].abs());
        }
        if mag >= thresh {
            onset = f;
            break;
        }
    }
    let pre_roll = (sr as usize) / 1000;
    let s = onset.saturating_sub(pre_roll).max(win_start);
    let max_frames = (sr as usize * 180) / 1000;
    let e = win_end.min(s + max_frames);
    if e <= s {
        return None;
    }
    Some([s as u32, (e - s) as u32])
}

fn decode_real_mouse_pack(id: &str, bytes: &[u8], variations: usize) -> LoadedPack {
    let (sr, ch, pcm) = crate::pack::decode_audio_bytes(bytes, Some("mp3"))
        .unwrap_or_else(|e| panic!("decode mouse pack {id}: {e:#}"));
    let ch = ch.max(1);
    let mut down = Vec::with_capacity(variations);
    let mut up = Vec::with_capacity(variations);
    for v in 1..=variations {
        let base_ms = v * 1000;
        if let Some(s) = trim_onset_slice(&pcm, ch, sr, base_ms, base_ms + 190) {
            down.push(s);
        }
        if let Some(s) = trim_onset_slice(&pcm, ch, sr, base_ms + 200, base_ms + 550) {
            up.push(s);
        }
    }
    let mut keys = std::collections::HashMap::new();
    keys.insert("default".into(), KeySlices { down, up });
    LoadedPack {
        id: id.into(),
        name: id.into(),
        sample_rate: sr,
        channels: ch,
        pcm,
        keys,
    }
}

pub struct AudioEngine {
    tx: Sender<MixerCmd>,
    state: Mutex<EngineState>,
    mouse_bank: MouseBank,
    enabled: Arc<AtomicBool>,
    fullscreen_paused: Arc<AtomicBool>,
    volume_bits: Arc<AtomicU32>,
    stereo_bits: Arc<AtomicU32>,
    release_bits: Arc<AtomicU32>,
    pitch_bits: Arc<AtomicU32>,
    board_mod: Arc<AtomicU8>,
    mouse_mode: Arc<AtomicU8>,
    peak_bits: Arc<AtomicU32>,
    wave_ring: Arc<Mutex<WaveRing>>,
    last_key_time: Mutex<Instant>,
    demo_gen: Arc<AtomicU64>,
    demo_playing: Arc<AtomicBool>,
}

impl AudioEngine {
    pub fn start(
        data_dir: &Path,
        initial_pack: &str,
        stabilizer_pack: Option<&str>,
        enabled: bool,
        volume: f32,
        stereo: f32,
        release_gain: f32,
        pitch: f32,
        board_mod: BoardMod,
        mouse_mode: MouseClickMode,
    ) -> Result<Arc<Self>> {
        let (tx, rx) = bounded::<MixerCmd>(128);
        let enabled_flag = Arc::new(AtomicBool::new(enabled));
        let fullscreen_paused = Arc::new(AtomicBool::new(false));
        let volume_bits = Arc::new(AtomicU32::new(volume.clamp(0.0, 1.0).to_bits()));
        let stereo_bits = Arc::new(AtomicU32::new(stereo.clamp(0.0, 1.0).to_bits()));
        let release_bits = Arc::new(AtomicU32::new(release_gain.clamp(0.0, 1.0).to_bits()));
        let pitch_bits = Arc::new(AtomicU32::new(pitch.clamp(-0.15, 0.15).to_bits()));
        let board_mod_atom = Arc::new(AtomicU8::new(board_mod.as_u8()));
        let mouse_mode_atom = Arc::new(AtomicU8::new(mouse_mode.as_u8()));
        let peak_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let wave_ring = Arc::new(Mutex::new(WaveRing::new()));

        let v_clone = volume_bits.clone();
        let s_clone = stereo_bits.clone();
        let m_clone = board_mod_atom.clone();
        let p_clone = peak_bits.clone();
        let w_clone = wave_ring.clone();
        std::thread::Builder::new()
            .name("hc-audio".into())
            .spawn(move || {
                #[cfg(windows)]
                run_wasapi_loop(rx, v_clone, s_clone, m_clone, p_clone, w_clone);
                #[cfg(not(windows))]
                run_cpal_loop(rx, v_clone, s_clone, m_clone, p_clone, w_clone);
            })?;

        let engine = Arc::new(Self {
            tx,
            state: Mutex::new(EngineState {
                data_dir: data_dir.to_path_buf(),
                active_pack: None,
                stab_pack: None,
                cache: VecDeque::new(),
            }),
            mouse_bank: MouseBank::load(),
            enabled: enabled_flag,
            fullscreen_paused,
            volume_bits,
            stereo_bits,
            release_bits,
            pitch_bits,
            board_mod: board_mod_atom,
            mouse_mode: mouse_mode_atom,
            peak_bits,
            wave_ring,
            last_key_time: Mutex::new(Instant::now() - Duration::from_secs(1)),
            demo_gen: Arc::new(AtomicU64::new(0)),
            demo_playing: Arc::new(AtomicBool::new(false)),
        });

        if let Err(e) = engine.set_pack(initial_pack) {
            log::warn!("saved pack {initial_pack} is unavailable, using {DEFAULT_PACK}: {e:#}");
            engine.set_pack(DEFAULT_PACK)?;
        }
        if let Err(e) = engine.set_stabilizer_pack(stabilizer_pack) {
            log::warn!("saved stabilizer pack is unavailable: {e:#}");
        }
        Ok(engine)
    }

    /// Id of the pack that is actually loaded, which differs from the saved one if that is gone.
    pub fn active_pack_id(&self) -> String {
        self.state.lock().active_pack.as_ref().map_or_else(|| DEFAULT_PACK.into(), |p| p.id.clone())
    }

    pub fn stabilizer_pack_id(&self) -> Option<String> {
        self.state.lock().stab_pack.as_ref().map(|p| p.id.clone())
    }

    fn load_cached(&self, id: &str) -> Result<Arc<LoadedPack>> {
        let data_dir = {
            let mut st = self.state.lock();
            if let Some(pos) = st.cache.iter().position(|p| p.id == id) {
                let found = st.cache.remove(pos).unwrap();
                st.cache.push_back(found.clone());
                return Ok(found);
            }
            st.data_dir.clone()
        };
        let loaded = load_any_pack(id, &data_dir)?;
        let mut st = self.state.lock();
        st.cache.push_back(loaded.clone());
        while st.cache.len() > 4 {
            st.cache.pop_front();
        }
        Ok(loaded)
    }

    pub fn set_pack(&self, id: &str) -> Result<()> {
        let loaded = self.load_cached(id)?;
        self.state.lock().active_pack = Some(loaded);
        Ok(())
    }

    pub fn set_stabilizer_pack(&self, id: Option<&str>) -> Result<()> {
        match id {
            Some(pid) if !pid.is_empty() => {
                let loaded = self.load_cached(pid)?;
                self.state.lock().stab_pack = Some(loaded);
            }
            _ => {
                self.state.lock().stab_pack = None;
            }
        }
        Ok(())
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn set_fullscreen_paused(&self, paused: bool) {
        self.fullscreen_paused.store(paused, Ordering::Relaxed);
    }

    pub fn set_volume(&self, v: f32) {
        self.volume_bits.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_stereo(&self, v: f32) {
        self.stereo_bits.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_release_gain(&self, v: f32) {
        self.release_bits.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_pitch(&self, v: f32) {
        self.pitch_bits.store(v.clamp(-0.15, 0.15).to_bits(), Ordering::Relaxed);
    }

    pub fn set_board_mod(&self, m: BoardMod) {
        self.board_mod.store(m.as_u8(), Ordering::Relaxed);
    }

    pub fn set_mouse_mode(&self, m: MouseClickMode) {
        self.mouse_mode.store(m.as_u8(), Ordering::Relaxed);
    }

    pub fn peak_level(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }

    pub fn copy_wave(&self, out_l: &mut [f32; WAVE_SLOTS], out_r: &mut [f32; WAVE_SLOTS]) {
        self.wave_ring.lock().copy_ordered(out_l, out_r);
    }

    pub fn is_demo_playing(&self) -> bool {
        self.demo_playing.load(Ordering::Relaxed)
    }

    pub fn play_key(&self, code: &str, down: bool) {
        if !self.enabled.load(Ordering::Relaxed) || self.fullscreen_paused.load(Ordering::Relaxed) {
            return;
        }
        self.trigger_internal(code, down);
    }

    pub fn play_mouse_click(&self, right_btn: bool, down: bool) {
        if !self.enabled.load(Ordering::Relaxed) || self.fullscreen_paused.load(Ordering::Relaxed) {
            return;
        }
        let mode = MouseClickMode::from_u8(self.mouse_mode.load(Ordering::Relaxed));
        let Some(pack) = self.mouse_bank.get(mode) else {
            return;
        };
        let Some(slice) = pack.pick_slice("default", down) else {
            return;
        };
        let pitch_offset = f32::from_bits(self.pitch_bits.load(Ordering::Relaxed))
            + if right_btn { -0.025 } else { 0.0 };
        let release_gain = f32::from_bits(self.release_bits.load(Ordering::Relaxed));
        let _ = self.tx.try_send(MixerCmd::Trigger {
            pack,
            slice,
            pan: if right_btn { 0.18 } else { -0.12 },
            gain_mult: if down { 0.95 } else { 0.85 * release_gain },
            pitch_offset,
        });
    }

    pub fn trigger_internal(&self, code: &str, down: bool) {
        let pack = {
            let st = self.state.lock();
            if is_stabilizer_key(code) {
                st.stab_pack.clone().or_else(|| st.active_pack.clone())
            } else {
                st.active_pack.clone()
            }
        };
        let Some(pack) = pack else {
            return;
        };
        let Some(slice) = pack.pick_slice(code, down) else {
            return;
        };

        // Cadence-aware micro-dynamics for organic rapid bursts
        let mut cadence_pitch = 0.0f32;
        let mut cadence_gain = 1.0f32;
        if down {
            let now = Instant::now();
            let mut last = self.last_key_time.lock();
            let dt = now.duration_since(*last).as_secs_f32();
            *last = now;
            if dt < 0.13 {
                cadence_pitch = (fastrand::f32() * 2.0 - 1.0) * 0.006;
                cadence_gain = 0.93 + fastrand::f32() * 0.10;
            }
        }

        let pan = key_pan_position(code);
        let pitch_offset = f32::from_bits(self.pitch_bits.load(Ordering::Relaxed)) + cadence_pitch;
        let release_gain = f32::from_bits(self.release_bits.load(Ordering::Relaxed));
        let _ = self.tx.try_send(MixerCmd::Trigger {
            pack,
            slice,
            pan,
            gain_mult: (if down { 1.0 } else { release_gain }) * cadence_gain,
            pitch_offset,
        });
    }

    pub fn stop_demo(&self) {
        self.demo_gen.fetch_add(1, Ordering::SeqCst);
        self.demo_playing.store(false, Ordering::SeqCst);
    }

    pub fn play_demo_with<F>(self: &Arc<Self>, on_key: F)
    where
        F: Fn(&'static str, bool) + Send + 'static,
    {
        let my_gen = self.demo_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.demo_playing.store(true, Ordering::SeqCst);
        let engine = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("hc-demo".into())
            .spawn(move || {
                let alive = || engine.demo_gen.load(Ordering::SeqCst) == my_gen;
                let mut shift_held = true;
                engine.trigger_internal("ShiftLeft", true);
                on_key("ShiftLeft", true);
                std::thread::sleep(Duration::from_millis(70));

                // Spells "CLACKit " + Enter
                const SEQ: &[(&str, bool)] = &[
                    ("KeyC", true),
                    ("KeyL", true),
                    ("KeyA", true),
                    ("KeyC", true),
                    ("KeyK", true),
                    ("KeyI", false),
                    ("KeyT", false),
                    ("Space", false),
                    ("Enter", false),
                ];

                for &(code, want_shift) in SEQ {
                    if !alive() {
                        if shift_held {
                            on_key("ShiftLeft", false);
                        }
                        return;
                    }
                    if shift_held && !want_shift {
                        engine.trigger_internal("ShiftLeft", false);
                        on_key("ShiftLeft", false);
                        shift_held = false;
                        std::thread::sleep(Duration::from_millis(32));
                    }
                    engine.trigger_internal(code, true);
                    on_key(code, true);
                    std::thread::sleep(Duration::from_millis(66));
                    if !alive() {
                        on_key(code, false);
                        if shift_held {
                            on_key("ShiftLeft", false);
                        }
                        return;
                    }
                    engine.trigger_internal(code, false);
                    on_key(code, false);
                    std::thread::sleep(Duration::from_millis(46));
                }
                if alive() {
                    engine.demo_playing.store(false, Ordering::SeqCst);
                }
            });
    }

    pub fn shutdown(&self) {
        self.stop_demo();
        let _ = self.tx.try_send(MixerCmd::Shutdown);
    }
}

pub fn soft_clip(x: f32) -> f32 {
    let mag = x.abs();
    if mag <= 0.9 {
        x
    } else {
        x.signum() * (0.9 + 0.1 * ((mag - 0.9) * 10.0).tanh())
    }
}

/// Drops queued key sounds. Returns `true` if a shutdown request was among them.
#[cfg(any(windows, test))]
fn discard_pending(rx: &Receiver<MixerCmd>) -> bool {
    rx.try_iter().any(|cmd| matches!(cmd, MixerCmd::Shutdown))
}

fn push_voice_cmd(
    voices: &mut Vec<Voice>,
    cmd: MixerCmd,
    stereo_bits: &AtomicU32,
    device_rate: u32,
) -> bool {
    match cmd {
        MixerCmd::Shutdown => return true,
        MixerCmd::Trigger {
            pack,
            slice,
            pan,
            gain_mult,
            pitch_offset,
        } => {
            let total = pack.total_frames();
            let start = (slice[0] as usize).min(total);
            let end = (start + slice[1] as usize).min(total);
            if end <= start {
                return false;
            }
            if voices.len() >= MAX_VOICES {
                voices.remove(0);
            }
            let stereo = f32::from_bits(stereo_bits.load(Ordering::Relaxed));
            let eff_pan = (pan * stereo).clamp(-1.0, 1.0);
            let angle = (eff_pan + 1.0) * FRAC_PI_4;
            let gain_l = angle.cos() * gain_mult;
            let gain_r = angle.sin() * gain_mult;

            let jitter = (fastrand::f32() * 2.0 - 1.0) * 0.012;
            let rate_ratio = pack.sample_rate as f64 / device_rate as f64;
            let pitch_mult = (1.0 + pitch_offset as f64 + jitter as f64).clamp(0.75, 1.35);

            voices.push(Voice {
                pack,
                end_frame: end,
                pos: start as f64,
                step: rate_ratio * pitch_mult,
                gain_l,
                gain_r,
            });
        }
    }
    false
}

fn mix_block_into(
    voices: &mut Vec<Voice>,
    dsp: &mut DspState,
    mod_kind: BoardMod,
    volume: f32,
    frames: usize,
    device_channels: usize,
    mut write_sample: impl FnMut(usize, f32, f32),
) -> (f32, f32, f32) {
    let use_shaper = volume > 1.0;
    let mut block_peak = 0.0f32;
    let mut signed_l = 0.0f32;
    let mut signed_r = 0.0f32;

    for f in 0..frames {
        let mut sum_l = 0.0f32;
        let mut sum_r = 0.0f32;

        let mut i = 0;
        while i < voices.len() {
            let v = &mut voices[i];
            let idx0 = v.pos as usize;
            if idx0 >= v.end_frame {
                voices.swap_remove(i);
                continue;
            }
            let frac = (v.pos - idx0 as f64) as f32;
            let idx1 = (idx0 + 1).min(v.end_frame - 1);
            let ch = v.pack.channels;
            let pcm = &v.pack.pcm;

            let (sl, sr) = if ch >= 2 {
                let l0 = pcm[idx0 * ch];
                let r0 = pcm[idx0 * ch + 1];
                let l1 = pcm[idx1 * ch];
                let r1 = pcm[idx1 * ch + 1];
                (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac)
            } else {
                let m0 = pcm[idx0];
                let m1 = pcm[idx1];
                let m = m0 + (m1 - m0) * frac;
                (m, m)
            };

            let rem = v.end_frame.saturating_sub(idx0);
            let env = if rem < 64 { rem as f32 / 64.0 } else { 1.0 };

            sum_l += sl * v.gain_l * env;
            sum_r += sr * v.gain_r * env;

            v.pos += v.step;
            i += 1;
        }

        let (dl, dr) = dsp.process(mod_kind, sum_l, sum_r);
        let mut out_l = dl * volume;
        let mut out_r = dr * volume;
        if use_shaper {
            out_l = soft_clip(out_l);
            out_r = soft_clip(out_r);
        } else {
            out_l = out_l.clamp(-1.0, 1.0);
            out_r = out_r.clamp(-1.0, 1.0);
        }

        block_peak = block_peak.max(out_l.abs().max(out_r.abs()));
        if out_l.abs() > signed_l.abs() {
            signed_l = out_l;
        }
        if out_r.abs() > signed_r.abs() {
            signed_r = out_r;
        }
        write_sample(f * device_channels, out_l, out_r);
    }

    (block_peak, signed_l, signed_r)
}

#[cfg(windows)]
fn device_id_string(device: &windows::Win32::Media::Audio::IMMDevice) -> Option<String> {
    unsafe {
        let Ok(pw) = device.GetId() else {
            return None;
        };
        let mut len = 0usize;
        while *pw.0.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(pw.0, len));
        CoTaskMemFree(Some(pw.0 as *const _));
        Some(s)
    }
}

#[cfg(windows)]
fn run_wasapi_loop(
    rx: Receiver<MixerCmd>,
    volume_bits: Arc<AtomicU32>,
    stereo_bits: Arc<AtomicU32>,
    board_mod: Arc<AtomicU8>,
    peak_bits: Arc<AtomicU32>,
    wave_ring: Arc<Mutex<WaveRing>>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let mut voices: Vec<Voice> = Vec::with_capacity(MAX_VOICES);

    loop {
        let res = run_wasapi_session(
            &rx,
            &mut voices,
            &volume_bits,
            &stereo_bits,
            &board_mod,
            &peak_bits,
            &wave_ring,
        );
        match res {
            SessionExit::Shutdown => break,
            SessionExit::Retry => {
                if discard_pending(&rx) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
}

#[cfg(windows)]
enum SessionExit {
    Shutdown,
    Retry,
}

#[cfg(windows)]
fn run_wasapi_session(
    rx: &Receiver<MixerCmd>,
    voices: &mut Vec<Voice>,
    volume_bits: &AtomicU32,
    stereo_bits: &AtomicU32,
    board_mod: &AtomicU8,
    peak_bits: &AtomicU32,
    wave_ring: &Mutex<WaveRing>,
) -> SessionExit {
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return SessionExit::Retry;
        };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
            return SessionExit::Retry;
        };
        let active_dev_id = device_id_string(&device);
        let Ok(client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
            return SessionExit::Retry;
        };
        let Ok(mix_ptr) = client.GetMixFormat() else {
            return SessionExit::Retry;
        };
        let mix_fmt: WAVEFORMATEX = *mix_ptr;
        let device_rate = mix_fmt.nSamplesPerSec.max(8000);
        let device_channels = mix_fmt.nChannels.max(1) as usize;
        let bits = mix_fmt.wBitsPerSample;

        let hns_buffer: i64 = 200_000;
        let init_res = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            hns_buffer,
            0,
            mix_ptr,
            None,
        );
        CoTaskMemFree(Some(mix_ptr as *const _));
        if init_res.is_err() {
            return SessionExit::Retry;
        }

        let Ok(buffer_frames) = client.GetBufferSize() else {
            return SessionExit::Retry;
        };
        let Ok(render) = client.GetService::<IAudioRenderClient>() else {
            return SessionExit::Retry;
        };
        if client.Start().is_err() {
            return SessionExit::Retry;
        }
        // Keys pressed while no device was available must not all play at once now.
        voices.clear();
        if discard_pending(rx) {
            return SessionExit::Shutdown;
        }

        let is_f32 = bits == 32;
        let is_i16 = bits == 16;
        let mut smoothed_peak = 0.0f32;
        let mut dsp = DspState::new(device_rate);
        let mut dev_check_ticks = 0u32;

        loop {
            while let Ok(cmd) = rx.try_recv() {
                if push_voice_cmd(voices, cmd, stereo_bits, device_rate) {
                    let _ = client.Stop();
                    return SessionExit::Shutdown;
                }
            }

            // Detect default audio device hot-swap (headphones / Bluetooth) every ~1.5s
            dev_check_ticks = dev_check_ticks.wrapping_add(1);
            if dev_check_ticks.is_multiple_of(500)
                && let Ok(cur_dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)
                && device_id_string(&cur_dev) != active_dev_id
            {
                let _ = client.Stop();
                return SessionExit::Retry;
            }

            let Ok(padding) = client.GetCurrentPadding() else {
                let _ = client.Stop();
                return SessionExit::Retry;
            };
            let avail = buffer_frames.saturating_sub(padding);
            if avail == 0 {
                std::thread::sleep(Duration::from_millis(3));
                continue;
            }

            let Ok(buf_ptr) = render.GetBuffer(avail) else {
                let _ = client.Stop();
                return SessionExit::Retry;
            };

            let raw_vol = f32::from_bits(volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
            let volume = raw_vol * 2.0;
            let mod_kind = BoardMod::from_u8(board_mod.load(Ordering::Relaxed));

            let (block_peak, signed_l, signed_r) = if is_f32 {
                let out = std::slice::from_raw_parts_mut(
                    buf_ptr as *mut f32,
                    avail as usize * device_channels,
                );
                out.fill(0.0);
                mix_block_into(
                    voices,
                    &mut dsp,
                    mod_kind,
                    volume,
                    avail as usize,
                    device_channels,
                    |base, l, r| {
                        out[base] = l;
                        if device_channels >= 2 {
                            out[base + 1] = r;
                        }
                    },
                )
            } else if is_i16 {
                let out = std::slice::from_raw_parts_mut(
                    buf_ptr as *mut i16,
                    avail as usize * device_channels,
                );
                out.fill(0);
                mix_block_into(
                    voices,
                    &mut dsp,
                    mod_kind,
                    volume,
                    avail as usize,
                    device_channels,
                    |base, l, r| {
                        out[base] = (l.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                        if device_channels >= 2 {
                            out[base + 1] = (r.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                        }
                    },
                )
            } else {
                let byte_len = avail as usize * device_channels * (bits as usize / 8);
                std::ptr::write_bytes(buf_ptr, 0, byte_len);
                (0.0, 0.0, 0.0)
            };

            if render.ReleaseBuffer(avail, 0).is_err() {
                let _ = client.Stop();
                return SessionExit::Retry;
            }

            wave_ring.lock().push(signed_l, signed_r);
            smoothed_peak = if block_peak > smoothed_peak {
                block_peak
            } else {
                smoothed_peak * 0.82
            };
            peak_bits.store(smoothed_peak.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);

            std::thread::sleep(Duration::from_millis(3));
        }
    }
}

#[cfg(not(windows))]
fn run_cpal_loop(
    rx: Receiver<MixerCmd>,
    volume_bits: Arc<AtomicU32>,
    stereo_bits: Arc<AtomicU32>,
    board_mod: Arc<AtomicU8>,
    peak_bits: Arc<AtomicU32>,
    wave_ring: Arc<Mutex<WaveRing>>,
) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        log::error!("No default audio output device");
        return;
    };
    let Ok(cfg) = device.default_output_config() else {
        log::error!("Failed to query default output config");
        return;
    };
    let device_rate = cfg.sample_rate().0.max(8000);
    let device_channels = cfg.channels().max(1) as usize;
    let stream_cfg: cpal::StreamConfig = cfg.into();

    let mut voices: Vec<Voice> = Vec::with_capacity(MAX_VOICES);
    let mut dsp = DspState::new(device_rate);
    let mut smoothed_peak = 0.0f32;
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_cb = shutdown.clone();

    let stream = device.build_output_stream(
        &stream_cfg,
        move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
            while let Ok(cmd) = rx.try_recv() {
                if push_voice_cmd(&mut voices, cmd, &stereo_bits, device_rate) {
                    shutdown_cb.store(true, Ordering::Relaxed);
                    return;
                }
            }

            let raw_vol = f32::from_bits(volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
            let volume = raw_vol * 2.0;
            let mod_kind = BoardMod::from_u8(board_mod.load(Ordering::Relaxed));
            out.fill(0.0);

            let frames = out.len() / device_channels;
            let (block_peak, signed_l, signed_r) = mix_block_into(
                &mut voices,
                &mut dsp,
                mod_kind,
                volume,
                frames,
                device_channels,
                |base, l, r| {
                    out[base] = l;
                    if device_channels >= 2 {
                        out[base + 1] = r;
                    }
                },
            );

            wave_ring.lock().push(signed_l, signed_r);
            smoothed_peak = if block_peak > smoothed_peak {
                block_peak
            } else {
                smoothed_peak * 0.82
            };
            peak_bits.store(smoothed_peak.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        },
        |err| log::error!("cpal output stream error: {err}"),
        None,
    );

    let Ok(stream) = stream else {
        log::error!("Failed to build cpal output stream");
        return;
    };
    if stream.play().is_err() {
        log::error!("Failed to start cpal output stream");
        return;
    }
    while !shutdown.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_mod_dsp_differs_from_stock_and_stays_bounded() {
        let mut stock_dsp = DspState::new(48000);
        let mut stock_out = Vec::with_capacity(256);
        for i in 0..256 {
            let s = if i == 0 { 0.9 } else { ((i as f32) * 0.42).sin() * (-0.02 * i as f32).exp() };
            let (l, _) = stock_dsp.process(BoardMod::Stock, s, s);
            stock_out.push(l);
        }

        for m in [BoardMod::Foam, BoardMod::Tape, BoardMod::Hollow] {
            let mut dsp = DspState::new(48000);
            let mut sq_diff = 0.0f32;
            for (i, stock) in stock_out.iter().enumerate() {
                let s = if i == 0 { 0.9 } else { ((i as f32) * 0.42).sin() * (-0.02 * i as f32).exp() };
                let (l, r) = dsp.process(m, s, -s);
                assert!(l.is_finite() && r.is_finite(), "{m:?} produced non-finite");
                assert!(soft_clip(l).abs() <= 1.0 && soft_clip(r).abs() <= 1.0);
                let d = l - stock;
                sq_diff += d * d;
            }
            let rms_diff = (sq_diff / 256.0).sqrt();
            assert!(rms_diff > 0.05, "{m:?} RMS diff too subtle: {rms_diff}");
        }
    }

    #[test]
    fn real_mouse_packs_decode_with_variations() {
        let bank = MouseBank::load();
        for mode in [MouseClickMode::Micro, MouseClickMode::Tactile, MouseClickMode::Crisp] {
            let pack = bank.get(mode).expect("mouse pack missing");
            let slices = pack.keys.get("default").expect("default slices missing");
            assert!(slices.down.len() >= 4, "{mode:?} down variations < 4");
            assert!(slices.up.len() >= 4, "{mode:?} up variations < 4");
            let peak = pack.pcm.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
            assert!(peak > 0.05, "{mode:?} peak too quiet: {peak}");
        }
    }

    #[test]
    fn keys_queued_without_a_device_are_dropped() {
        let pack = crate::pack::load_pack(DEFAULT_PACK).unwrap();
        let (tx, rx) = bounded::<MixerCmd>(8);
        let slice = pack.pick_slice("KeyA", true).unwrap();
        for _ in 0..3 {
            tx.send(MixerCmd::Trigger { pack: pack.clone(), slice, pan: 0.0, gain_mult: 1.0, pitch_offset: 0.0 }).unwrap();
        }
        assert!(!discard_pending(&rx));
        assert!(rx.is_empty());
        tx.send(MixerCmd::Shutdown).unwrap();
        assert!(discard_pending(&rx));
    }

    #[test]
    fn missing_saved_packs_fall_back() {
        let dir = std::env::temp_dir().join("clackit_test_missing_pack");
        let e = AudioEngine::start(
            &dir, "custom:gone", Some("custom:gone"), true, 0.0, 0.5, 0.5, 0.0, BoardMod::Stock, MouseClickMode::Off,
        )
        .unwrap();
        assert_eq!(e.active_pack_id(), DEFAULT_PACK);
        assert_eq!(e.stabilizer_pack_id(), None);
        e.shutdown();
    }
}
