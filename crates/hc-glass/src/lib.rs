//! `hi-glass`: HyperGlass optical liquid-glass backdrop engine & frameless island windowing.
//!
//! Renders a real-time refracted, frosted, specular-rimmed liquid glass surface behind
//! a transparent GPUI window using Direct3D 11 + DirectComposition + DXGI capture.

#[cfg(windows)]
pub mod d2d;
#[cfg(windows)]
pub mod gpu;
#[cfg(windows)]
pub mod island_win;

#[cfg(not(windows))]
#[path = "skia_canvas.rs"]
pub mod d2d;

#[cfg(windows)]
mod win_engine {
use super::*;

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, unbounded};
use parking_lot::RwLock;

/// Current state of HyperGlass for an attached window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlassState {
    Off,
    Starting,
    Running,
    Failed(String),
}

/// Outer drop shadow parameters in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub opacity: f32,
    pub offset_y_css: f32,
    pub spread_css: f32,
}

impl Shadow {
    pub const SOFT: Self = Self {
        opacity: 0.34,
        offset_y_css: 8.0,
        spread_css: 18.0,
    };
}

/// Visual optics parameters (0.0..=1.0), synced with Rustyfiles' HyperGlass settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookParams {
    pub frost: f32,
    pub tint: f32,
    pub refraction: f32,
    pub saturation: f32,
}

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

/// Per-window geometry and appearance options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassOptions {
    pub dark: bool,
    pub scale: f32,
    /// Corner radius in CSS px.
    pub radius_css: f32,
    /// Island glass rectangle `[x, y, w, h]` inside the window, in device px.
    pub shape: [f32; 4],
    /// `0.0` = floating pill (all corners rounded), `1.0` = top-docked notch (flat top edge).
    pub notch_factor: f32,
    /// Overall glass opacity (0.0..=1.0).
    pub opacity: f32,
    /// Optional soft outer drop shadow.
    pub shadow: Option<Shadow>,
    /// Optional luminous colored silhouette rim `[r, g, b, intensity]` (`0.0..=1.0`).
    pub silhouette_glow: Option<[f32; 4]>,
    /// Optional custom glass background tint color `[r, g, b]` (`0.0..=1.0`).
    pub bg_color: Option<[f32; 3]>,
}

impl Default for GlassOptions {
    fn default() -> Self {
        Self {
            dark: true,
            scale: 1.0,
            radius_css: 20.0,
            shape: [0.0; 4],
            notch_factor: 1.0,
            opacity: 1.0,
            shadow: Some(Shadow::SOFT),
            silhouette_glow: None,
            bg_color: None,
        }
    }
}

enum Cmd {
    Attach(isize, GlassOptions),
    Update(isize, GlassOptions),
    SetLook(LookParams),
    Detach(isize),
    RevealWake,
}

struct SharedState {
    states: HashMap<isize, GlassState>,
    lumas: HashMap<isize, f32>,
    look: LookParams,
}

static SHARED: LazyLock<RwLock<SharedState>> = LazyLock::new(|| {
    RwLock::new(SharedState {
        states: HashMap::new(),
        lumas: HashMap::new(),
        look: LookParams::default(),
    })
});

static ENGINE_TX: LazyLock<Mutex<Option<Sender<Cmd>>>> = LazyLock::new(|| Mutex::new(None));

fn ensure_engine() -> Sender<Cmd> {
    let mut guard = ENGINE_TX.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(tx) = guard.as_ref() {
        return tx.clone();
    }
    let (tx, rx) = unbounded::<Cmd>();
    *guard = Some(tx.clone());

    let wake_tx = tx.clone();
    std::thread::Builder::new()
        .name("hi-glass".into())
        .spawn(move || engine_loop(rx, wake_tx))
        .expect("failed to spawn hi-glass thread");

    tx
}

fn engine_loop(rx: crossbeam_channel::Receiver<Cmd>, wake_tx: Sender<Cmd>) {
    let mut renderer: Option<gpu::GpuRenderer> = None;
    let mut surfaces: HashMap<isize, (gpu::WindowSurface, GlassOptions)> = HashMap::new();
    let mut look = SHARED.read().look;
    let mut revealed = false;
    let mut reveal_hold_until: Option<Instant> = None;
    let cross_reveal = island_win::AffinityReveal::start(move || {
        let _ = wake_tx.send(Cmd::RevealWake);
    });

    loop {
        let timeout = if surfaces.is_empty() {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(10) // High-refresh smooth tracking
        };

        match rx.recv_timeout(timeout) {
            Ok(cmd) => handle_cmd(cmd, &mut renderer, &mut surfaces, &mut look),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
        // Drain any queued commands before rendering
        while let Ok(cmd) = rx.try_recv() {
            handle_cmd(cmd, &mut renderer, &mut surfaces, &mut look);
        }

        if surfaces.is_empty() {
            continue;
        }
        let Some(ref mut gpu) = renderer else {
            continue;
        };

        // 1. Cross-process freeze-and-reveal handshake (Rustyfiles snip: Win+Shift+S / Dock / --snip).
        if let Some(ref rev) = cross_reveal
            && rev.is_requested()
        {
            let manage_affinity = !revealed;
            if manage_affinity {
                for &hwnd in surfaces.keys() {
                    island_win::set_exclude_from_capture(hwnd, false);
                }
            }
            rev.set_acknowledged(true);
            let started = Instant::now();
            while rev.is_requested() {
                if started.elapsed() >= Duration::from_millis(1500) {
                    log::warn!("hi-glass: cross-process reveal timed out; restoring exclusion");
                    rev.force_clear_request();
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            rev.set_acknowledged(false);
            if manage_affinity {
                for &hwnd in surfaces.keys() {
                    island_win::set_exclude_from_capture(hwnd, true);
                }
                island_win::dwm_flush_twice();
                gpu.reset_duplication();
            }
            rev.notify_resumed();
            continue;
        }

        // 2. External screenshot-tool freeze & reveal (Snipping Tool / Win+Shift+S / PrintScreen / ShareX).
        let now = Instant::now();
        let snip_now = island_win::is_screenshot_tool_active();
        let want_reveal = if snip_now {
            reveal_hold_until = Some(now + Duration::from_millis(900));
            true
        } else if revealed && reveal_hold_until.is_some_and(|t| now < t) {
            true
        } else {
            reveal_hold_until = None;
            false
        };
        if want_reveal != revealed {
            revealed = want_reveal;
            for &hwnd in surfaces.keys() {
                island_win::set_exclude_from_capture(hwnd, !revealed);
            }
            if !revealed {
                island_win::dwm_flush_twice();
                gpu.reset_duplication();
            }
        }
        if revealed {
            continue;
        }

        gpu.capture_desktop();
        let mut failed = Vec::new();
        for (&hwnd, (surf, opts)) in surfaces.iter_mut() {
            match gpu.render(surf, opts, &look) {
                Ok(true) => {
                    let mut st = SHARED.write();
                    st.states.insert(hwnd, GlassState::Running);
                    st.lumas.insert(hwnd, surf.luma);
                }
                Ok(false) => {}
                Err(e) => {
                    log::warn!("hi-glass render failed for {hwnd:#x}: {e}");
                    failed.push((hwnd, e.to_string()));
                }
            }
        }
        for (hwnd, reason) in failed {
            surfaces.remove(&hwnd);
            island_win::mark_glass_window(hwnd, false);
            island_win::set_exclude_from_capture(hwnd, false);
            SHARED.write().states.insert(hwnd, GlassState::Failed(reason));
        }
    }
}

fn handle_cmd(
    cmd: Cmd,
    renderer: &mut Option<gpu::GpuRenderer>,
    surfaces: &mut HashMap<isize, (gpu::WindowSurface, GlassOptions)>,
    look: &mut LookParams,
) {
    match cmd {
        Cmd::Attach(hwnd, opts) => {
            SHARED.write().states.insert(hwnd, GlassState::Starting);
            island_win::mark_glass_window(hwnd, true);
            island_win::set_exclude_from_capture(hwnd, true);
            if renderer.is_none() {
                match gpu::GpuRenderer::new() {
                    Ok(r) => *renderer = Some(r),
                    Err(e) => {
                        log::error!("hi-glass init failed: {e}");
                        island_win::mark_glass_window(hwnd, false);
                        island_win::set_exclude_from_capture(hwnd, false);
                        SHARED
                            .write()
                            .states
                            .insert(hwnd, GlassState::Failed(e.to_string()));
                        return;
                    }
                }
            }
            if let Some(gpu) = renderer.as_ref() {
                let w = opts.shape[2].max(200.0) as u32;
                let h = opts.shape[3].max(60.0) as u32;
                match gpu.create_surface(hwnd, w, h) {
                    Ok(surf) => {
                        surfaces.insert(hwnd, (surf, opts));
                    }
                    Err(e) => {
                        log::error!("hi-glass surface failed for {hwnd:#x}: {e}");
                        island_win::mark_glass_window(hwnd, false);
                        island_win::set_exclude_from_capture(hwnd, false);
                        SHARED
                            .write()
                            .states
                            .insert(hwnd, GlassState::Failed(e.to_string()));
                    }
                }
            }
        }
        Cmd::Update(hwnd, opts) => {
            if let Some((_, existing)) = surfaces.get_mut(&hwnd) {
                *existing = opts;
            }
        }
        Cmd::SetLook(new_look) => {
            *look = new_look;
            SHARED.write().look = new_look;
        }
        Cmd::Detach(hwnd) => {
            surfaces.remove(&hwnd);
            island_win::mark_glass_window(hwnd, false);
            island_win::set_exclude_from_capture(hwnd, false);
            let mut st = SHARED.write();
            st.states.remove(&hwnd);
            st.lumas.remove(&hwnd);
        }
        Cmd::RevealWake => {}
    }
}

/// Attaches the HyperGlass engine to a transparent GPUI window.
pub fn attach(hwnd: isize, opts: GlassOptions) {
    if hwnd == 0 {
        return;
    }
    let tx = ensure_engine();
    let _ = tx.send(Cmd::Attach(hwnd, opts));
}

/// Updates the glass shape, radius, notch morph, or tint for an attached window.
pub fn set_options(hwnd: isize, opts: GlassOptions) {
    if hwnd == 0 {
        return;
    }
    let tx = ensure_engine();
    let _ = tx.send(Cmd::Update(hwnd, opts));
}

/// Updates global HyperGlass look parameters (frost, tint, refraction, saturation).
pub fn set_look(look: LookParams) {
    let tx = ensure_engine();
    let _ = tx.send(Cmd::SetLook(look));
}

/// Detaches HyperGlass from the window and restores screen capture visibility.
pub fn detach(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let tx = ensure_engine();
    let _ = tx.send(Cmd::Detach(hwnd));
}

/// Returns current HyperGlass state for `hwnd`.
pub fn state(hwnd: isize) -> GlassState {
    SHARED
        .read()
        .states
        .get(&hwnd)
        .cloned()
        .unwrap_or(GlassState::Off)
}

/// Returns the average luminance (0.0..=1.0) of the desktop behind `hwnd`.
pub fn backdrop_luma(hwnd: isize) -> f32 {
    SHARED.read().lumas.get(&hwnd).copied().unwrap_or(0.25)
}
}

#[cfg(windows)]
pub use win_engine::*;
