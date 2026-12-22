//! Native macOS (and non-Windows) standalone CLACKit runner using
//! `winit` + `softbuffer` + `hc_glass::d2d::SkiaRenderer` + `hc_audio`.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use hc_audio::custom::all_pack_entries;
use hc_audio::hook::{HookEvent, start_keyboard_hook};
use hc_audio::ipc::{IpcCommand, start_rpc_server};
use hc_audio::mixer::{AudioEngine, WAVE_SLOTS};
use hc_audio::pack::{PACKS, SwitchCategory};
use hc_audio::settings::{KeyboardLayout, Settings, default_data_dir};
use hc_glass::d2d::{Color, SkiaRenderer};
use parking_lot::RwLock;
use serde_json::json;
use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::motion::MotionState;
use crate::ui::{ClackUi, FilterTab, HitTarget, SliderId, WIN_RADIUS};

enum AppEvent {
    Hook(HookEvent),
    Ipc(IpcCommand),
    DemoKey { code: &'static str, down: bool },
}

fn parse_data_dir() -> PathBuf {
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        if a == "--data"
            && let Some(p) = args.next()
        {
            return PathBuf::from(p);
        }
    }
    default_data_dir()
}

struct MacApp {
    data_dir: PathBuf,
    settings: Arc<RwLock<Settings>>,
    engine: Arc<AudioEngine>,
    ui: ClackUi,
    motion: MotionState,
    events_tx: Sender<AppEvent>,
    events_rx: Receiver<AppEvent>,
    window: Option<Rc<Window>>,
    surface: Option<Surface<Rc<Window>, Rc<Window>>>,
    renderer: SkiaRenderer,
    dragging_knob: Option<(SliderId, f32, f32, f32)>,
    pressed_key: Option<(&'static str, f32, f32)>,
    last_frame: Instant,
    last_cursor: (f32, f32),
}

impl MacApp {
    fn new() -> Self {
        let data_dir = parse_data_dir();
        let initial_settings = Settings::load(&data_dir);
        let settings = Arc::new(RwLock::new(initial_settings.clone()));
        let packs = all_pack_entries(&data_dir);
        let engine = AudioEngine::start(
            &data_dir,
            &initial_settings.pack_id,
            initial_settings.stabilizer_pack.as_deref(),
            initial_settings.enabled,
            initial_settings.volume,
            initial_settings.stereo,
            initial_settings.release_gain,
            initial_settings.pitch,
            initial_settings.board_mod,
            initial_settings.mouse_clicks,
        )
        .expect("Failed to start audio engine");

        let (events_tx, events_rx) = unbounded::<AppEvent>();

        let (hook_tx, hook_rx) = unbounded::<HookEvent>();
        start_keyboard_hook(engine.clone(), hook_tx);
        let ev_hook = events_tx.clone();
        std::thread::spawn(move || {
            while let Ok(h) = hook_rx.recv() {
                let _ = ev_hook.send(AppEvent::Hook(h));
            }
        });

        let ev_ipc = events_tx.clone();
        let st_status = settings.clone();
        let _ = start_rpc_server(
            &data_dir,
            move |cmd| {
                let _ = ev_ipc.send(AppEvent::Ipc(cmd));
            },
            move || {
                let s = st_status.read();
                json!({
                    "enabled": s.enabled,
                    "pack_id": s.pack_id,
                    "volume": s.volume,
                    "stereo": s.stereo,
                    "release_gain": s.release_gain,
                    "pitch": s.pitch,
                })
            },
        );

        let init_rgba = packs
            .iter()
            .find(|p| p.id == initial_settings.pack_id)
            .map(|p| p.stem_rgba)
            .unwrap_or(PACKS[0].stem_rgba);
        let (def_w, def_h) = initial_settings.layout.default_size();
        let (min_w, min_h) = initial_settings.layout.min_size();
        let w = initial_settings.window_w.unwrap_or(def_w).clamp(min_w, 1100.0);
        let h = initial_settings.window_h.unwrap_or(def_h).clamp(min_h, 760.0);
        let mut motion = MotionState::new(
            Color::from_rgba_u32(init_rgba),
            initial_settings.enabled,
            initial_settings.volume,
            initial_settings.stereo,
            initial_settings.release_gain,
            initial_settings.pitch,
            w,
            h,
        );
        let ui = ClackUi::new(initial_settings.layout, w, h, packs);
        let (tx0, _, tw0, _) = ui.tab_rect_in(0);
        motion.tab_pill_x.snap(tx0);
        motion.tab_pill_w.snap(tw0);

        Self {
            data_dir,
            settings,
            engine,
            ui,
            motion,
            events_tx,
            events_rx,
            window: None,
            surface: None,
            renderer: SkiaRenderer::new(w as u32, h as u32, 1.0),
            dragging_knob: None,
            pressed_key: None,
            last_frame: Instant::now(),
            last_cursor: (-100.0, -100.0),
        }
    }

    fn save_settings(&self) {
        let s = self.settings.read().clone();
        let _ = s.save(&self.data_dir);
    }

    fn toggle_enabled(&mut self) {
        let next = {
            let mut s = self.settings.write();
            s.enabled = !s.enabled;
            s.enabled
        };
        self.engine.set_enabled(next);
        self.motion.set_power(next);
        self.save_settings();
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.settings.write().enabled = enabled;
        self.engine.set_enabled(enabled);
        self.motion.set_power(enabled);
        self.save_settings();
    }

    fn select_pack(&mut self, id: &str, audition: bool) {
        if self.engine.set_pack(id).is_ok() {
            self.settings.write().pack_id = id.to_string();
            self.save_settings();
            if let Some(meta) = self.ui.find_pack(id) {
                self.motion.set_stem_target(Color::from_rgba_u32(meta.stem_rgba));
            }
            if audition {
                self.motion.on_key("Space", true, Some((0.5, 0.86)));
                self.engine.trigger_internal("Space", true);
                let tx = self.events_tx.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(80));
                    let _ = tx.send(AppEvent::DemoKey { code: "Space", down: false });
                });
            }
        }
    }

    fn set_layout(&mut self, layout: KeyboardLayout) {
        let (nw, nh) = layout.default_size();
        {
            let mut s = self.settings.write();
            s.layout = layout;
            s.window_w = Some(nw);
            s.window_h = Some(nh);
        }
        self.ui.set_layout_and_size(layout, nw, nh);
        if let Some(w) = &self.window {
            let _ = w.request_inner_size(LogicalSize::new(nw as f64, nh as f64));
        }
        self.save_settings();
    }

    fn knob_frac(&self, id: SliderId) -> f32 {
        let s = self.settings.read();
        match id {
            SliderId::Volume => s.volume.clamp(0.0, 1.0),
            SliderId::Stereo => s.stereo.clamp(0.0, 1.0),
            SliderId::Release => s.release_gain.clamp(0.0, 1.0),
            SliderId::Pitch => ((s.pitch / 0.30) + 0.5).clamp(0.0, 1.0),
        }
    }

    fn set_knob_frac(&mut self, id: SliderId, frac: f32) {
        let f = frac.clamp(0.0, 1.0);
        match id {
            SliderId::Volume => {
                self.settings.write().volume = f;
                self.engine.set_volume(f);
                self.motion.knob_vol.set(f);
            }
            SliderId::Stereo => {
                self.settings.write().stereo = f;
                self.engine.set_stereo(f);
                self.motion.knob_stereo.set(f);
            }
            SliderId::Release => {
                self.settings.write().release_gain = f;
                self.engine.set_release_gain(f);
                self.motion.knob_release.set(f);
            }
            SliderId::Pitch => {
                let raw = (f - 0.5) * 0.30;
                let snapped = if raw.abs() < 0.015 { 0.0 } else { raw };
                self.settings.write().pitch = snapped;
                self.engine.set_pitch(snapped);
                self.motion.knob_pitch.set((snapped / 0.30) + 0.5);
            }
        }
        self.save_settings();
    }

    fn start_demo(&self) {
        let tx = self.events_tx.clone();
        self.engine.play_demo_with(move |code, down| {
            let _ = tx.send(AppEvent::DemoKey { code, down });
        });
    }

    fn drain_events(&mut self, event_loop: &ActiveEventLoop) {
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                AppEvent::Hook(HookEvent::Key { code, down }) => {
                    let pos = self.ui.key_plate_pos(code);
                    self.motion.on_key(code, down, pos);
                }
                AppEvent::Hook(HookEvent::ToggleHotkey) => self.toggle_enabled(),
                AppEvent::DemoKey { code, down } => {
                    let pos = self.ui.key_plate_pos(code);
                    self.motion.on_key(code, down, pos);
                }
                AppEvent::Ipc(cmd) => match cmd {
                    IpcCommand::Show => {
                        if let Some(w) = &self.window {
                            w.set_visible(true);
                            w.focus_window();
                        }
                    }
                    IpcCommand::Hide => {
                        if let Some(w) = &self.window {
                            w.set_visible(false);
                        }
                    }
                    IpcCommand::ToggleEnabled => self.toggle_enabled(),
                    IpcCommand::SetEnabled(b) => self.set_enabled(b),
                    IpcCommand::SetPack(id) => self.select_pack(&id, false),
                    IpcCommand::SetVolume(v) => self.set_knob_frac(SliderId::Volume, v),
                    IpcCommand::SetStereo(v) => self.set_knob_frac(SliderId::Stereo, v),
                    IpcCommand::PlayDemo => self.start_demo(),
                    IpcCommand::SyncGlass { dark, .. } => {
                        if let Some(d) = dark {
                            self.settings.write().dark_mode = d;
                        }
                    }
                    IpcCommand::Quit => {
                        hc_audio::isleit::remove_widget();
                        event_loop.exit();
                    }
                },
            }
        }
    }

    fn render(&mut self) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let Some(surface) = self.surface.as_mut() else {
            return;
        };

        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
        let mut wl = [0.0f32; WAVE_SLOTS];
        let mut wr = [0.0f32; WAVE_SLOTS];
        self.engine.copy_wave(&mut wl, &mut wr);
        self.motion.tick(dt, &wl, &wr);

        let scale = window.scale_factor() as f32;
        let sz = window.inner_size();
        let pw = sz.width.max(1);
        let ph = sz.height.max(1);
        self.renderer.resize(pw, ph, scale);

        let snap = self.settings.read().clone();
        let demo = self.engine.is_demo_playing();
        {
            let mut canvas = self.renderer.begin();
            canvas.fill_round_rect(
                0.0,
                0.0,
                self.ui.win_w,
                self.ui.win_h,
                WIN_RADIUS,
                Color::rgba(0.055, 0.055, 0.060, 0.98),
            );
            self.ui.draw(&mut canvas, &snap, &self.motion, demo);
        }

        if let (Some(nw), Some(nh)) = (NonZeroU32::new(pw), NonZeroU32::new(ph)) {
            let _ = surface.resize(nw, nh);
            if let Ok(mut buf) = surface.buffer_mut() {
                let src = self.renderer.pixmap.data();
                for (dst, px) in buf.iter_mut().zip(src.chunks_exact(4)) {
                    let r = px[0] as u32;
                    let g = px[1] as u32;
                    let b = px[2] as u32;
                    *dst = (r << 16) | (g << 8) | b;
                }
                let _ = buf.present();
            }
        }
    }
}

impl ApplicationHandler for MacApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = WindowAttributes::default()
            .with_title("CLACKit")
            .with_inner_size(LogicalSize::new(self.ui.win_w as f64, self.ui.win_h as f64))
            .with_resizable(true)
            .with_decorations(false)
            .with_transparent(true);
        let window = Rc::new(event_loop.create_window(attrs).expect("create_window failed"));
        let ctx = Context::new(window.clone()).expect("softbuffer context failed");
        let surface = Surface::new(&ctx, window.clone()).expect("softbuffer surface failed");
        self.window = Some(window);
        self.surface = Some(surface);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.drain_events(event_loop);
        if let Some(w) = &self.window {
            w.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(16)));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => self.render(),
            WindowEvent::Resized(sz) => {
                let scale = self.window.as_ref().map(|w| w.scale_factor() as f32).unwrap_or(1.0);
                let (min_w, min_h) = self.ui.layout.min_size();
                let w = (sz.width as f32 / scale).max(min_w);
                let h = (sz.height as f32 / scale).max(min_h);
                self.ui.set_layout_and_size(self.ui.layout, w, h);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let scale = self.window.as_ref().map(|w| w.scale_factor() as f32).unwrap_or(1.0);
                let x = position.x as f32 / scale;
                let y = position.y as f32 / scale;
                self.last_cursor = (x, y);
                self.ui.hover_x = x;
                self.ui.hover_y = y;

                if let Some((id, sx, sy, start_f)) = self.dragging_knob {
                    let delta = ((sy - y) + (x - sx) * 0.65) / 145.0;
                    self.set_knob_frac(id, start_f + delta);
                }
                for &id in SliderId::ALL {
                    let (cx, cy, r) = self.ui.knob_center(id);
                    let active = self.dragging_knob.map(|d| d.0 == id).unwrap_or(false)
                        || ((x - cx).hypot(y - cy) <= r + 8.0 && !self.ui.dropdown_open && !self.ui.settings_open);
                    self.motion.knob_active[id.index()].set(if active { 1.0 } else { 0.0 });
                }
            }
            WindowEvent::MouseInput { state, button: MouseButton::Right, .. }
                if state == ElementState::Pressed =>
            {
                let (x, y) = self.last_cursor;
                if let HitTarget::Slider(id) = self.ui.hit_test(x, y) {
                    self.set_knob_frac(id, id.default_frac());
                }
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                let (x, y) = self.last_cursor;
                match state {
                    ElementState::Pressed => {
                        let hit = self.ui.hit_test(x, y);
                        self.ui.pressed_btn = Some(hit.clone());
                        match hit {
                            HitTarget::TitlebarDrag => {
                                if let Some(w) = &self.window {
                                    let _ = w.drag_window();
                                }
                            }
                            HitTarget::SettingsToggle => {
                                self.ui.dropdown_open = false;
                                self.motion.dropdown_open.set(0.0);
                                self.ui.settings_open = !self.ui.settings_open;
                                self.motion.settings_open.set(if self.ui.settings_open { 1.0 } else { 0.0 });
                            }
                            HitTarget::SettingsBackdrop => {
                                self.ui.settings_open = false;
                                self.motion.settings_open.set(0.0);
                            }
                            HitTarget::SettingsLayout(lay) => self.set_layout(lay),
                            HitTarget::SettingsBoardMod(bm) => {
                                self.settings.write().board_mod = bm;
                                self.engine.set_board_mod(bm);
                                self.save_settings();
                            }
                            HitTarget::SettingsShowWpm => {
                                {
                                    let mut s = self.settings.write();
                                    s.show_wpm = !s.show_wpm;
                                }
                                self.save_settings();
                            }
                            HitTarget::SettingsStarGithub => open_external_url("https://github.com/jokwa135/clackit"),
                            HitTarget::SettingsBuyCoffee => open_external_url("https://buymeacoffee.com/jokwa135"),
                            HitTarget::PowerToggle => self.toggle_enabled(),
                            HitTarget::Minimize => {
                                if let Some(w) = &self.window {
                                    w.set_minimized(true);
                                }
                            }
                            HitTarget::Close => event_loop.exit(),
                            HitTarget::HeroKeycap => {
                                self.pressed_key = Some(("KeyJ", 0.5, 0.5));
                                self.motion.hero_press.set(1.0);
                                self.engine.trigger_internal("KeyJ", true);
                            }
                            HitTarget::SwitchPicker => {
                                self.ui.dropdown_open = !self.ui.dropdown_open;
                                self.motion.dropdown_open.set(if self.ui.dropdown_open { 1.0 } else { 0.0 });
                            }
                            HitTarget::DropdownBackdrop => {
                                self.ui.dropdown_open = false;
                                self.motion.dropdown_open.set(0.0);
                            }
                            HitTarget::DropdownTab(i) => {
                                self.ui.filter = FilterTab::TABS[i];
                                self.ui.dropdown_scroll = 0.0;
                                if FilterTab::TABS[i] == FilterTab::Category(SwitchCategory::Custom) {
                                    self.ui.packs = all_pack_entries(&self.data_dir);
                                }
                                let (tx, _, tw, _) = self.ui.tab_rect_in(i);
                                self.motion.tab_pill_x.set(tx);
                                self.motion.tab_pill_w.set(tw);
                            }
                            HitTarget::DropdownPack(id) => {
                                self.select_pack(&id, true);
                                self.ui.dropdown_open = false;
                                self.motion.dropdown_open.set(0.0);
                            }
                            HitTarget::Keycap(code, nx, ny) => {
                                self.pressed_key = Some((code, nx, ny));
                                self.motion.on_key(code, true, Some((nx, ny)));
                                self.engine.trigger_internal(code, true);
                            }
                            HitTarget::Slider(id) => {
                                let start_f = self.knob_frac(id);
                                self.dragging_knob = Some((id, x, y, start_f));
                            }
                            HitTarget::TestButton => {
                                if self.engine.is_demo_playing() {
                                    self.engine.stop_demo();
                                } else {
                                    self.start_demo();
                                }
                            }
                            HitTarget::TrayToggle => {
                                {
                                    let mut s = self.settings.write();
                                    s.minimize_to_tray = !s.minimize_to_tray;
                                }
                                self.save_settings();
                            }
                            _ => {}
                        }
                    }
                    ElementState::Released => {
                        self.ui.pressed_btn = None;
                        self.dragging_knob = None;
                        if let Some((code, nx, ny)) = self.pressed_key.take() {
                            self.motion.on_key(code, false, Some((nx, ny)));
                            self.engine.trigger_internal(code, false);
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y as f32) / 24.0,
                };
                if self.ui.dropdown_open {
                    self.ui.scroll_dropdown(dy);
                } else {
                    let (x, y) = self.last_cursor;
                    for &id in SliderId::ALL {
                        let (cx, cy, r) = self.ui.knob_center(id);
                        if (x - cx).hypot(y - cy) <= r + 10.0 {
                            let cur = self.knob_frac(id);
                            self.set_knob_frac(id, cur + dy * 0.04);
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn open_external_url(url: &str) {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(target_os = "macos"))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(url).spawn();
}

pub fn run() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).try_init();
    let event_loop = EventLoop::new().expect("EventLoop::new failed");
    let mut app = MacApp::new();
    let _ = event_loop.run_app(&mut app);
}
