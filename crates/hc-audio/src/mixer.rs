//! Low-latency Windows WASAPI shared-mode polyphonic acoustic mixer.
//! Implements equal-power QWERTY spatial panning, per-strike pitch jitter,
//! configurable key-up release balance, and soft-clipping overdrive above 100%.

#![allow(unsafe_op_in_unsafe_fn)]

use std::collections::VecDeque;
use std::f32::consts::FRAC_PI_4;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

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

use crate::pack::{LoadedPack, key_pan_position, load_pack};

const MAX_VOICES: usize = 32;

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
        down: bool,
        pitch_offset: f32,
        release_gain: f32,
    },
    Shutdown,
}

struct EngineState {
    active_pack: Option<Arc<LoadedPack>>,
    cache: VecDeque<Arc<LoadedPack>>,
}

pub struct AudioEngine {
    tx: Sender<MixerCmd>,
    state: Mutex<EngineState>,
    enabled: Arc<AtomicBool>,
    volume_bits: Arc<AtomicU32>,
    stereo_bits: Arc<AtomicU32>,
    release_bits: Arc<AtomicU32>,
    pitch_bits: Arc<AtomicU32>,
    peak_bits: Arc<AtomicU32>,
    demo_gen: Arc<AtomicU64>,
    demo_playing: Arc<AtomicBool>,
}

impl AudioEngine {
    pub fn start(
        initial_pack: &str,
        enabled: bool,
        volume: f32,
        stereo: f32,
        release_gain: f32,
        pitch: f32,
    ) -> Result<Arc<Self>> {
        let (tx, rx) = bounded::<MixerCmd>(128);
        let enabled_flag = Arc::new(AtomicBool::new(enabled));
        let volume_bits = Arc::new(AtomicU32::new(volume.clamp(0.0, 1.0).to_bits()));
        let stereo_bits = Arc::new(AtomicU32::new(stereo.clamp(0.0, 1.0).to_bits()));
        let release_bits = Arc::new(AtomicU32::new(release_gain.clamp(0.0, 1.0).to_bits()));
        let pitch_bits = Arc::new(AtomicU32::new(pitch.clamp(-0.15, 0.15).to_bits()));
        let peak_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));

        let v_clone = volume_bits.clone();
        let s_clone = stereo_bits.clone();
        let p_clone = peak_bits.clone();
        std::thread::Builder::new()
            .name("hc-audio".into())
            .spawn(move || {
                #[cfg(windows)]
                run_wasapi_loop(rx, v_clone, s_clone, p_clone);
                #[cfg(not(windows))]
                run_cpal_loop(rx, v_clone, s_clone, p_clone);
            })?;

        let engine = Arc::new(Self {
            tx,
            state: Mutex::new(EngineState {
                active_pack: None,
                cache: VecDeque::new(),
            }),
            enabled: enabled_flag,
            volume_bits,
            stereo_bits,
            release_bits,
            pitch_bits,
            peak_bits,
            demo_gen: Arc::new(AtomicU64::new(0)),
            demo_playing: Arc::new(AtomicBool::new(false)),
        });

        let _ = engine.set_pack(initial_pack);
        Ok(engine)
    }

    pub fn set_pack(&self, id: &str) -> Result<()> {
        {
            let mut st = self.state.lock();
            if let Some(pos) = st.cache.iter().position(|p| p.id == id) {
                let found = st.cache.remove(pos).unwrap();
                st.active_pack = Some(found.clone());
                st.cache.push_back(found);
                return Ok(());
            }
        }
        let loaded = load_pack(id)?;
        let mut st = self.state.lock();
        st.active_pack = Some(loaded.clone());
        st.cache.push_back(loaded);
        while st.cache.len() > 2 {
            st.cache.pop_front();
        }
        Ok(())
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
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

    pub fn peak_level(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }

    pub fn is_demo_playing(&self) -> bool {
        self.demo_playing.load(Ordering::Relaxed)
    }

    pub fn play_key(&self, code: &str, down: bool) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        self.trigger_internal(code, down);
    }

    pub fn trigger_internal(&self, code: &str, down: bool) {
        let pack = {
            let st = self.state.lock();
            st.active_pack.clone()
        };
        let Some(pack) = pack else {
            return;
        };
        let Some(slice) = pack.pick_slice(code, down) else {
            return;
        };
        let pan = key_pan_position(code);
        let pitch_offset = f32::from_bits(self.pitch_bits.load(Ordering::Relaxed));
        let release_gain = f32::from_bits(self.release_bits.load(Ordering::Relaxed));
        let _ = self.tx.try_send(MixerCmd::Trigger {
            pack,
            slice,
            pan,
            down,
            pitch_offset,
            release_gain,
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
                engine.trigger_internal("ShiftLeft", true);
                on_key("ShiftLeft", true);
                std::thread::sleep(Duration::from_millis(75));
                const KEYS: &[&str] = &[
                    "KeyH", "KeyY", "KeyP", "KeyE", "KeyR", "KeyC", "KeyL", "KeyA", "KeyC", "KeyK",
                ];
                for (i, &code) in KEYS.iter().enumerate() {
                    if !alive() {
                        on_key("ShiftLeft", false);
                        return;
                    }
                    engine.trigger_internal(code, true);
                    on_key(code, true);
                    std::thread::sleep(Duration::from_millis(68));
                    if !alive() {
                        on_key(code, false);
                        on_key("ShiftLeft", false);
                        return;
                    }
                    engine.trigger_internal(code, false);
                    on_key(code, false);
                    if i == 0 {
                        std::thread::sleep(Duration::from_millis(28));
                        if !alive() {
                            on_key("ShiftLeft", false);
                            return;
                        }
                        engine.trigger_internal("ShiftLeft", false);
                        on_key("ShiftLeft", false);
                    }
                    std::thread::sleep(Duration::from_millis(48));
                }
                if alive() {
                    engine.demo_playing.store(false, Ordering::SeqCst);
                }
            });
    }

    pub fn play_demo(self: &Arc<Self>) {
        self.play_demo_with(|_, _| {});
    }

    pub fn shutdown(&self) {
        self.stop_demo();
        let _ = self.tx.try_send(MixerCmd::Shutdown);
    }
}

fn soft_clip(x: f32) -> f32 {
    let mag = x.abs();
    if mag <= 0.9 {
        x
    } else {
        x.signum() * (0.9 + 0.1 * ((mag - 0.9) * 10.0).tanh())
    }
}

#[cfg(windows)]
fn run_wasapi_loop(
    rx: Receiver<MixerCmd>,
    volume_bits: Arc<AtomicU32>,
    stereo_bits: Arc<AtomicU32>,
    peak_bits: Arc<AtomicU32>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let mut voices: Vec<Voice> = Vec::with_capacity(MAX_VOICES);

    loop {
        let res = run_wasapi_session(&rx, &mut voices, &volume_bits, &stereo_bits, &peak_bits);
        match res {
            SessionExit::Shutdown => break,
            SessionExit::Retry => {
                // Device changed or temporarily unavailable; retry cleanly.
                std::thread::sleep(Duration::from_millis(300));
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
    peak_bits: &AtomicU32,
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

        // 20ms shared buffer for ultra-low latency with zero underruns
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

        let is_f32 = bits == 32;
        let mut smoothed_peak = 0.0f32;

        loop {
            // Drain incoming keystroke commands
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    MixerCmd::Shutdown => {
                        let _ = client.Stop();
                        return SessionExit::Shutdown;
                    }
                    MixerCmd::Trigger {
                        pack,
                        slice,
                        pan,
                        down,
                        pitch_offset,
                        release_gain,
                    } => {
                        let total = pack.total_frames();
                        let start = (slice[0] as usize).min(total);
                        let end = (start + slice[1] as usize).min(total);
                        if end <= start {
                            continue;
                        }
                        if voices.len() >= MAX_VOICES {
                            voices.remove(0);
                        }
                        let stereo = f32::from_bits(stereo_bits.load(Ordering::Relaxed));
                        let eff_pan = (pan * stereo).clamp(-1.0, 1.0);
                        let angle = (eff_pan + 1.0) * FRAC_PI_4;
                        let base_gain = if down { 1.0 } else { release_gain };
                        let gain_l = angle.cos() * base_gain;
                        let gain_r = angle.sin() * base_gain;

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
            // 0..100% UI slider maps cleanly to 0.0..2.0x soft-clipped acoustic gain
            let volume = raw_vol * 2.0;
            let use_shaper = volume > 1.0;
            let mut block_peak = 0.0f32;

            if is_f32 {
                let out = std::slice::from_raw_parts_mut(
                    buf_ptr as *mut f32,
                    avail as usize * device_channels,
                );
                out.fill(0.0);

                for f in 0..avail as usize {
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

                        // Short 64-frame fade-out at clip tail to prevent clicks
                        let rem = v.end_frame.saturating_sub(idx0);
                        let env = if rem < 64 { rem as f32 / 64.0 } else { 1.0 };

                        sum_l += sl * v.gain_l * env;
                        sum_r += sr * v.gain_r * env;

                        v.pos += v.step;
                        i += 1;
                    }

                    let mut out_l = sum_l * volume;
                    let mut out_r = sum_r * volume;
                    if use_shaper {
                        out_l = soft_clip(out_l);
                        out_r = soft_clip(out_r);
                    } else {
                        out_l = out_l.clamp(-1.0, 1.0);
                        out_r = out_r.clamp(-1.0, 1.0);
                    }

                    block_peak = block_peak.max(out_l.abs().max(out_r.abs()));
                    let base = f * device_channels;
                    out[base] = out_l;
                    if device_channels >= 2 {
                        out[base + 1] = out_r;
                    }
                }
            } else {
                // Fallback silence for non-float32 formats
                let byte_len = avail as usize * device_channels * (bits as usize / 8);
                std::ptr::write_bytes(buf_ptr, 0, byte_len);
            }

            if render.ReleaseBuffer(avail, 0).is_err() {
                let _ = client.Stop();
                return SessionExit::Retry;
            }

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
    peak_bits: Arc<AtomicU32>,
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
    let mut smoothed_peak = 0.0f32;
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_cb = shutdown.clone();

    let stream = device.build_output_stream(
        &stream_cfg,
        move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    MixerCmd::Shutdown => {
                        shutdown_cb.store(true, Ordering::Relaxed);
                        return;
                    }
                    MixerCmd::Trigger {
                        pack,
                        slice,
                        pan,
                        down,
                        pitch_offset,
                        release_gain,
                    } => {
                        let total = pack.total_frames();
                        let start = (slice[0] as usize).min(total);
                        let end = (start + slice[1] as usize).min(total);
                        if end <= start {
                            continue;
                        }
                        if voices.len() >= MAX_VOICES {
                            voices.remove(0);
                        }
                        let stereo = f32::from_bits(stereo_bits.load(Ordering::Relaxed));
                        let eff_pan = (pan * stereo).clamp(-1.0, 1.0);
                        let angle = (eff_pan + 1.0) * FRAC_PI_4;
                        let base_gain = if down { 1.0 } else { release_gain };
                        let gain_l = angle.cos() * base_gain;
                        let gain_r = angle.sin() * base_gain;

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
            }

            let raw_vol = f32::from_bits(volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
            let volume = raw_vol * 2.0;
            let use_shaper = volume > 1.0;
            let mut block_peak = 0.0f32;
            out.fill(0.0);

            let frames = out.len() / device_channels;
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

                let mut out_l = sum_l * volume;
                let mut out_r = sum_r * volume;
                if use_shaper {
                    out_l = soft_clip(out_l);
                    out_r = soft_clip(out_r);
                } else {
                    out_l = out_l.clamp(-1.0, 1.0);
                    out_r = out_r.clamp(-1.0, 1.0);
                }

                block_peak = block_peak.max(out_l.abs().max(out_r.abs()));
                let base = f * device_channels;
                out[base] = out_l;
                if device_channels >= 2 {
                    out[base + 1] = out_r;
                }
            }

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
