//! The macOS and Linux app: `winit` window, software-rendered with `SkiaRenderer`.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use hc_audio::custom::{all_pack_entries, import_single_sound};
use hc_audio::hook::{HookEvent, start_keyboard_hook, start_mouse_hook};
use hc_audio::ipc::{IpcCommand, start_rpc_server};
use hc_audio::mixer::{AudioEngine, WAVE_SLOTS};
use hc_audio::pack::{PACKS, PackEntry, SwitchCategory, load_pack};
use hc_audio::settings::{
    KeyboardLayout, MouseClickMode, Settings, TRAY_ARG, custom_packs_dir, default_data_dir,
    is_launch_at_startup, set_launch_at_startup,
};
use hc_glass::d2d::{Color, SkiaRenderer};
use parking_lot::RwLock;
use serde_json::json;
use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{ResizeDirection, Window, WindowAttributes, WindowId};

use crate::motion::MotionState;
use crate::ui::{
    ClackUi, FilterTab, HitTarget, MAX_WIN_H, MAX_WIN_W, ResizeEdge, SettingsTab, SliderId,
};
use crate::unix_platform::{
    FullscreenProbe, open_target, pick_audio_file, show_error, show_error_blocking,
};

const ACTIVE_FRAME: Duration = Duration::from_millis(16);
const IDLE_FRAME: Duration = Duration::from_millis(33);
const HIDDEN_FRAME: Duration = Duration::from_millis(100);
/// Dragging a knob changes settings on every mouse move, so those are saved after a short pause.
const SAVE_DELAY: Duration = Duration::from_millis(400);

#[cfg(target_os = "macos")]
const PERMISSION_HELP: &str = "CLACKit can't hear your keyboard yet.\n\nOpen System Settings > Privacy & Security > Input Monitoring and turn on CLACKit. If it stays silent, quit and reopen the app.";
#[cfg(not(target_os = "macos"))]
const PERMISSION_HELP: &str = "Wayland doesn't let CLACKit hear keys typed in other apps.\n\nTo allow it, run this in a terminal, then log out and back in:\nsudo usermod -aG input $USER";

static IMPORT_BUSY: AtomicBool = AtomicBool::new(false);

enum AppEvent {
    Hook(HookEvent),
    Ipc(IpcCommand),
    DemoKey { code: &'static str, down: bool },
    CustomImported(PackEntry),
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
    mouse_active: Arc<AtomicBool>,
    fullscreen: FullscreenProbe,
    last_fullscreen_check: Instant,
    save_due: Option<Instant>,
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
    last_isleit_wpm: Option<u32>,
    last_isleit_wpm_push: Instant,
}

impl MacApp {
    fn new() -> anyhow::Result<Self> {
        let data_dir = parse_data_dir();
        let mut initial_settings = Settings::load(&data_dir);
        initial_settings.launch_at_startup = is_launch_at_startup();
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
        )?;
        // The saved packs may have been deleted since the last run
        initial_settings.pack_id = engine.active_pack_id();
        initial_settings.stabilizer_pack = engine.stabilizer_pack_id();
        let settings = Arc::new(RwLock::new(initial_settings.clone()));

        let (events_tx, events_rx) = unbounded::<AppEvent>();

        let (hook_tx, hook_rx) = unbounded::<HookEvent>();
        start_keyboard_hook(engine.clone(), hook_tx);
        let mouse_active = Arc::new(AtomicBool::new(initial_settings.mouse_clicks != MouseClickMode::Off));
        start_mouse_hook(engine.clone(), mouse_active.clone());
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
        let w = initial_settings.window_w.unwrap_or(def_w).clamp(min_w, MAX_WIN_W);
        let h = initial_settings.window_h.unwrap_or(def_h).clamp(min_h, MAX_WIN_H);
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
        let open_about = std::env::args().any(|a| a == "--about");
        let open_settings = open_about || std::env::args().any(|a| a == "--settings");
        let mut ui = ClackUi::new(initial_settings.layout, w, h, packs);
        if open_settings {
            ui.settings_open = true;
            if open_about {
                ui.settings_tab = SettingsTab::About;
            }
            motion.settings_open.snap(1.0);
        }
        let (tx0, _, tw0, _) = ui.tab_rect_in(0);
        motion.tab_pill_x.snap(tx0);
        motion.tab_pill_w.snap(tw0);
        motion.snap_checkboxes(&initial_settings);
        motion.move_settings_pills(&ui, &initial_settings, true);

        hc_audio::isleit::register();

        let app = Self {
            data_dir,
            settings,
            engine,
            mouse_active,
            fullscreen: FullscreenProbe::new(),
            last_fullscreen_check: Instant::now(),
            save_due: None,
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
            last_isleit_wpm: None,
            last_isleit_wpm_push: Instant::now(),
        };
        app.push_isleit(None, true);
        Ok(app)
    }

    fn push_isleit(&self, toast: Option<String>, urgent: bool) {
        let s = self.settings.read();
        let meta = self.ui.find_pack(&s.pack_id);
        let state = hc_audio::isleit::IsleState {
            pack_name: meta.map_or_else(|| "Custom".to_string(), |m| m.name.clone()),
            category: meta.map(|m| m.category.label()).unwrap_or("Custom"),
            board_mod: s.board_mod.label(),
            enabled: s.enabled,
            volume: s.volume,
            wpm: self.motion.active_wpm(),
            stem_rgba: meta.map(|m| m.stem_rgba).unwrap_or(0xF2D08FFF),
        };
        hc_audio::isleit::push_state(state, toast, urgent);
    }

    fn save_settings(&mut self) {
        self.save_due = None;
        let s = self.settings.read().clone();
        if let Err(e) = s.save(&self.data_dir) {
            log::error!("could not save settings: {e:#}");
        }
    }

    fn move_settings_pills(&mut self, snap: bool) {
        self.motion.move_settings_pills(&self.ui, &self.settings.read(), snap);
    }

    fn audition_space(&mut self) {
        self.motion.on_key("Space", true, Some((0.5, 0.86)));
        self.engine.trigger_internal("Space", true);
        let tx = self.events_tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            let _ = tx.send(AppEvent::DemoKey { code: "Space", down: false });
        });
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
        let name = {
            let s = self.settings.read();
            self.ui
                .find_pack(&s.pack_id)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "CLACKit".into())
        };
        let msg = if next { format!("{name} · ON") } else { "Muted".to_string() };
        self.push_isleit(Some(msg), true);
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.settings.write().enabled = enabled;
        self.engine.set_enabled(enabled);
        self.motion.set_power(enabled);
        self.save_settings();
        self.push_isleit(None, true);
    }

    fn select_pack(&mut self, id: &str, audition: bool) {
        if let Err(e) = self.engine.set_pack(id) {
            if audition {
                show_error(format!("Could not load this sound pack.\n\n{e:#}"));
            } else {
                log::warn!("could not load pack {id}: {e:#}");
            }
            return;
        }
        self.settings.write().pack_id = id.to_string();
        self.save_settings();
        if let Some(meta) = self.ui.find_pack(id).cloned() {
            self.motion.set_stem_target(Color::from_rgba_u32(meta.stem_rgba));
            self.push_isleit(Some(meta.name), true);
        }
        if audition {
            self.audition_space();
        }
    }

    fn set_stabilizer_pack(&mut self, next: Option<String>) {
        if self.engine.set_stabilizer_pack(next.as_deref()).is_ok() {
            self.settings.write().stabilizer_pack = next;
            self.save_settings();
            self.audition_space();
        }
    }

    fn step_stabilizer(&mut self, step: isize) {
        let next = self.ui.step_stabilizer(self.settings.read().stabilizer_pack.as_deref(), step);
        self.set_stabilizer_pack(next);
    }

    fn set_mouse_mode(&mut self, mode: MouseClickMode) {
        self.settings.write().mouse_clicks = mode;
        self.engine.set_mouse_mode(mode);
        self.mouse_active.store(mode != MouseClickMode::Off, Ordering::Relaxed);
        self.move_settings_pills(false);
        self.save_settings();
        if mode != MouseClickMode::Off {
            self.engine.play_mouse_click(false, true);
        }
    }

    fn toggle_startup(&mut self) {
        let next = !self.settings.read().launch_at_startup;
        match set_launch_at_startup(next) {
            Ok(()) => {
                self.settings.write().launch_at_startup = next;
                self.save_settings();
            }
            Err(e) => show_error(format!("Could not change the startup setting.\n\n{e:#}")),
        }
    }

    fn toggle_auto_pause(&mut self) {
        let on = {
            let mut s = self.settings.write();
            s.auto_pause_fullscreen = !s.auto_pause_fullscreen;
            s.auto_pause_fullscreen
        };
        if !on {
            self.set_fullscreen_paused(false);
        }
        self.save_settings();
    }

    fn set_fullscreen_paused(&mut self, paused: bool) {
        self.engine.set_fullscreen_paused(paused);
        self.ui.fullscreen_paused = paused;
    }

    fn import_sound(&self) {
        if IMPORT_BUSY.swap(true, Ordering::Relaxed) {
            return;
        }
        let data_dir = self.data_dir.clone();
        let tx = self.events_tx.clone();
        std::thread::spawn(move || {
            let imported = pick_audio_file().and_then(|path| match path {
                Some(path) => import_single_sound(&path, &data_dir).map(Some),
                None => Ok(None),
            });
            match imported {
                Ok(Some(entry)) => drop(tx.send(AppEvent::CustomImported(entry))),
                Ok(None) => {}
                Err(e) => show_error(format!("Could not import that sound.\n\n{e:#}")),
            }
            IMPORT_BUSY.store(false, Ordering::Relaxed);
        });
    }

    fn open_packs_folder(&mut self) {
        let dir = custom_packs_dir(&self.data_dir);
        let _ = std::fs::create_dir_all(&dir);
        open_target(&dir);
        self.ui.packs = all_pack_entries(&self.data_dir);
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
        self.move_settings_pills(false);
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
        self.save_due = Some(Instant::now() + SAVE_DELAY);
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
                AppEvent::Hook(HookEvent::PermissionNeeded) => show_error(PERMISSION_HELP.into()),
                AppEvent::CustomImported(entry) => {
                    self.ui.packs = all_pack_entries(&self.data_dir);
                    self.ui.filter = FilterTab::Category(SwitchCategory::Custom);
                    self.ui.settings_open = false;
                    self.motion.settings_open.set(0.0);
                    self.select_pack(&entry.id, true);
                }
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
                        event_loop.exit();
                    }
                },
            }
        }
    }

    fn render(&mut self) {
        if self.window.is_none() || self.surface.is_none() {
            return;
        }

        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
        let mut wl = [0.0f32; WAVE_SLOTS];
        let mut wr = [0.0f32; WAVE_SLOTS];
        self.engine.copy_wave(&mut wl, &mut wr);
        let dragging = self.dragging_knob.map(|(id, ..)| id);
        self.motion.follow_ui(&self.ui, &self.settings.read(), dragging);
        self.motion.tick(dt, &wl, &wr);

        let cur_wpm = self.motion.active_wpm();
        if cur_wpm != self.last_isleit_wpm
            && (cur_wpm.is_none()
                || self.last_isleit_wpm_push.elapsed() >= Duration::from_millis(1200))
        {
            self.last_isleit_wpm = cur_wpm;
            self.last_isleit_wpm_push = now;
            self.push_isleit(None, cur_wpm.is_none());
        }

        let Some(window) = self.window.as_ref() else {
            return;
        };
        let Some(surface) = self.surface.as_mut() else {
            return;
        };

        let scale = window.scale_factor() as f32;
        let sz = window.inner_size();
        let pw = sz.width.max(1);
        let ph = sz.height.max(1);
        self.renderer.resize(pw, ph, scale);

        let snap = self.settings.read().clone();
        let demo = self.engine.is_demo_playing();
        {
            let mut canvas = self.renderer.begin();
            self.ui.draw(&mut canvas, &snap, &self.motion, demo);
        }

        if let (Some(nw), Some(nh)) = (NonZeroU32::new(pw), NonZeroU32::new(ph)) {
            let _ = surface.resize(nw, nh);
            if let Ok(mut buf) = surface.buffer_mut() {
                let src = self.renderer.pixmap.data();
                for (dst, px) in buf.iter_mut().zip(src.as_chunks::<4>().0) {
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
        if std::env::args().any(|a| a == TRAY_ARG) {
            window.set_minimized(true);
        }
        self.window = Some(window);
        self.surface = Some(surface);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.drain_events(event_loop);
        let now = Instant::now();
        if self.save_due.is_some_and(|t| now >= t) {
            self.save_settings();
        }
        if now.duration_since(self.last_fullscreen_check) >= Duration::from_millis(500) {
            self.last_fullscreen_check = now;
            if self.settings.read().auto_pause_fullscreen {
                let paused = self.fullscreen.is_active();
                self.set_fullscreen_paused(paused);
            }
        }

        let shown = self.window.as_ref().filter(|w| {
            !w.is_minimized().unwrap_or(false) && w.is_visible().unwrap_or(true)
        });
        let frame = match shown {
            None => HIDDEN_FRAME,
            Some(_) if self.motion.active || self.engine.is_demo_playing() => ACTIVE_FRAME,
            Some(_) => IDLE_FRAME,
        };
        let mut due = self.last_frame + frame;
        if now >= due {
            due = now + frame;
            if let Some(w) = shown {
                w.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(due));
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if self.save_due.is_some() {
            self.save_settings();
        }
        self.engine.shutdown();
        hc_audio::isleit::remove_widget();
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
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Right, .. } => {
                let (x, y) = self.last_cursor;
                match self.ui.hit_test(x, y) {
                    HitTarget::Slider(id) => self.set_knob_frac(id, id.default_frac()),
                    HitTarget::SettingsStabilizer => self.set_stabilizer_pack(None),
                    _ => {}
                }
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                let (x, y) = self.last_cursor;
                match state {
                    ElementState::Pressed => {
                        // macOS resizes borderless windows by itself and reports an error here
                        if let (Some(edge), Some(w)) = (self.ui.hit_resize(x, y), &self.window)
                            && w.drag_resize_window(resize_direction(edge)).is_ok()
                        {
                            return;
                        }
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
                                self.move_settings_pills(true);
                            }
                            HitTarget::SettingsBackdrop => {
                                self.ui.settings_open = false;
                                self.motion.settings_open.set(0.0);
                            }
                            HitTarget::SettingsTab(tab) => {
                                self.ui.settings_tab = tab;
                                self.move_settings_pills(false);
                            }
                            HitTarget::SettingsLayout(lay) => self.set_layout(lay),
                            HitTarget::SettingsBoardMod(bm) => {
                                self.settings.write().board_mod = bm;
                                self.engine.set_board_mod(bm);
                                self.move_settings_pills(false);
                                self.save_settings();
                                self.push_isleit(None, true);
                            }
                            HitTarget::SettingsStabilizer => self.step_stabilizer(1),
                            HitTarget::SettingsMouse(mode) => self.set_mouse_mode(mode),
                            HitTarget::SettingsImportSound => self.import_sound(),
                            HitTarget::SettingsOpenPacks => self.open_packs_folder(),
                            HitTarget::SettingsStartup => self.toggle_startup(),
                            HitTarget::SettingsAutoPause => self.toggle_auto_pause(),
                            HitTarget::SettingsShowWpm => {
                                {
                                    let mut s = self.settings.write();
                                    s.show_wpm = !s.show_wpm;
                                }
                                self.save_settings();
                            }
                            HitTarget::SettingsStarGithub => open_target("https://github.com/jokwa135/clackit"),
                            HitTarget::SettingsBuyCoffee => open_target("https://buymeacoffee.com/jokwa135"),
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
                            // There is no tray icon and no glass on these platforms
                            HitTarget::TrayToggle | HitTarget::SettingsGlass | HitTarget::None => {}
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
                    if self.ui.hit_test(x, y) == HitTarget::SettingsStabilizer {
                        self.step_stabilizer(if dy > 0.0 { -1 } else { 1 });
                    }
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

fn resize_direction(edge: ResizeEdge) -> ResizeDirection {
    match edge {
        ResizeEdge::Left => ResizeDirection::West,
        ResizeEdge::Right => ResizeDirection::East,
        ResizeEdge::Top => ResizeDirection::North,
        ResizeEdge::Bottom => ResizeDirection::South,
        ResizeEdge::TopLeft => ResizeDirection::NorthWest,
        ResizeEdge::TopRight => ResizeDirection::NorthEast,
        ResizeEdge::BottomLeft => ResizeDirection::SouthWest,
        ResizeEdge::BottomRight => ResizeDirection::SouthEast,
    }
}

pub fn run() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).try_init();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("CLACKit {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--check") {
        let mut ok = 0usize;
        for pack in PACKS {
            match load_pack(pack.id) {
                Ok(loaded) => {
                    ok += 1;
                    let _ = loaded.total_frames();
                }
                Err(e) => {
                    eprintln!("FAIL {}: {e}", pack.id);
                    std::process::exit(1);
                }
            }
        }
        println!("CLACKit {} OK | packs={ok}/{}", env!("CARGO_PKG_VERSION"), PACKS.len());
        return;
    }
    let result = EventLoop::new().map_err(anyhow::Error::from).and_then(|event_loop| {
        let mut app = MacApp::new()?;
        Ok(event_loop.run_app(&mut app)?)
    });
    if let Err(e) = result {
        show_error_blocking(&format!("CLACKit could not start.\n\n{e:#}"));
    }
}
