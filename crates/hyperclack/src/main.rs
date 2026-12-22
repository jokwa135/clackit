//! HyperClack — Native Direct3D 11 + Direct2D + DirectComposition HyperGlass
//! mechanical keyboard acoustic synthesizer for Windows and RustyFiles add-on.
//!
//! Zero GPUI overhead: single D3D11/Direct2D swapchain with real-time HyperGlass refraction,
//! smooth 60fps UI motion, native Win32 dragging, 22 embedded `.hcp` packs, and JSON-RPC 2.0.

#![cfg_attr(windows, windows_subsystem = "windows")]
#![allow(unsafe_op_in_unsafe_fn)]

mod motion;
mod theme;
mod ui;

#[cfg(not(windows))]
mod macos_main;

#[cfg(not(windows))]
fn main() {
    macos_main::run();
}

#[cfg(windows)]
fn main() {
    win_main::run();
}

#[cfg(windows)]
mod win_main {
use crate::theme;

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use hc_audio::hook::{HookEvent, start_keyboard_hook};
use hc_audio::ipc::{IpcCommand, RpcInfo, start_rpc_server};
use hc_audio::mixer::AudioEngine;
use hc_audio::pack::{PACKS, find_meta, load_pack};
use hc_audio::settings::{Settings, default_data_dir};
use hc_audio::tray::{TrayAction, start_tray};
use hc_glass::d2d::Color;
use hc_glass::gpu::GpuRenderer;
use hc_glass::{GlassOptions, LookParams, island_win};
use parking_lot::RwLock;
use serde_json::json;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetWindowRect, ICON_BIG,
    ICON_SMALL, IDC_ARROW, LoadCursorW, LoadIconW, MSG, PM_REMOVE, PeekMessageW, PostQuitMessage,
    RegisterClassW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowPos, ShowWindow, TranslateMessage,
    WM_CLOSE, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SETICON,
    WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
};
use windows_core::{PCWSTR, w};

use crate::motion::MotionState;
use crate::ui::{ClackUi, FilterTab, HitTarget, SliderId, WIN_H, WIN_RADIUS, WIN_W};

enum AppEvent {
    Hook(HookEvent),
    Ipc(IpcCommand),
    Tray(TrayAction),
    DemoKey { code: &'static str, down: bool },
}

struct AppState {
    hwnd: isize,
    data_dir: PathBuf,
    settings: Arc<RwLock<Settings>>,
    engine: Arc<AudioEngine>,
    events_tx: Sender<AppEvent>,
    events_rx: Receiver<AppEvent>,
    ui: ClackUi,
    motion: MotionState,
    dragging_window: Option<(i32, i32, i32, i32)>,
    /// Rotary knob drag state: `(knob_id, start_x, start_y, start_frac)`
    dragging_knob: Option<(SliderId, f32, f32, f32)>,
    pressed_key: Option<(&'static str, f32, f32)>,
    quit: bool,
    visible: bool,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut AppState) -> R) -> Option<R> {
    APP.with(|cell| cell.borrow_mut().as_mut().map(f))
}

fn parse_data_dir(args: &[String]) -> PathBuf {
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--data" && i + 1 < args.len() {
            return PathBuf::from(&args[i + 1]);
        }
        if let Some(val) = args[i].strip_prefix("--data=") {
            return PathBuf::from(val);
        }
        i += 1;
    }
    default_data_dir()
}

fn try_focus_existing(data_dir: &Path) -> bool {
    let Ok(bytes) = std::fs::read(data_dir.join("rpc.json")) else {
        return false;
    };
    let Ok(info): Result<RpcInfo, _> = serde_json::from_slice(&bytes) else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(
        &format!("127.0.0.1:{}", info.port).parse().unwrap(),
        Duration::from_millis(250),
    ) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "hyperclack.show",
        "params": { "token": info.token },
    })
    .to_string();
    let req = format!(
        "POST /jsonrpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    resp.contains("\"ok\":true")
}

impl AppState {
    fn save_settings(&self) {
        let snap = self.settings.read().clone();
        let _ = snap.save(&self.data_dir);
    }

    fn push_hyperisle(&self, toast: Option<String>) {
        let s = self.settings.read();
        let meta = find_meta(&s.pack_id).unwrap_or(&PACKS[0]);
        hc_audio::hyperisle::push_state(
            meta.name,
            meta.category.label(),
            s.enabled,
            s.volume,
            meta.stem_rgba,
            toast,
        );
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
        let meta = find_meta(&self.settings.read().pack_id).unwrap_or(&PACKS[0]);
        let msg = if next {
            format!("{} · ON", meta.name)
        } else {
            "Muted".to_string()
        };
        self.push_hyperisle(Some(msg));
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.settings.write().enabled = enabled;
        self.engine.set_enabled(enabled);
        self.motion.set_power(enabled);
        self.save_settings();
        self.push_hyperisle(None);
    }

    fn select_pack(&mut self, id: &str, audition: bool) {
        if self.engine.set_pack(id).is_ok() {
            self.settings.write().pack_id = id.to_string();
            self.save_settings();
            if let Some(meta) = find_meta(id) {
                self.motion.set_stem_target(Color::from_rgba_u32(meta.stem_rgba));
                self.push_hyperisle(Some(meta.name.to_string()));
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

    fn show_window(&mut self) {
        self.visible = true;
        unsafe {
            let h = HWND(self.hwnd as *mut _);
            let _ = ShowWindow(h, SW_SHOW);
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
    }

    fn hide_window(&mut self) {
        self.visible = false;
        unsafe {
            let _ = ShowWindow(HWND(self.hwnd as *mut _), SW_HIDE);
        }
    }
}

fn client_dip(hwnd: HWND, lp: LPARAM) -> (f32, f32) {
    let scale = island_win::dpi_scale(hwnd.0 as isize);
    let x = (lp.0 & 0xFFFF) as i16 as f32 / scale;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
    (x, y)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            let (x, y) = client_dip(hwnd, lp);
            with_app(|app| {
                let hit = app.ui.hit_test(x, y);
                app.ui.pressed_btn = Some(hit);
                match hit {
                    HitTarget::TitlebarDrag => {
                        let mut pt = POINT::default();
                        let mut rect = RECT::default();
                        if GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut rect).is_ok() {
                            app.dragging_window = Some((pt.x, pt.y, rect.left, rect.top));
                            SetCapture(hwnd);
                        }
                    }
                    HitTarget::PowerToggle => app.toggle_enabled(),
                    HitTarget::Minimize => {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    }
                    HitTarget::Close => {
                        if app.settings.read().minimize_to_tray {
                            app.hide_window();
                        } else {
                            hc_audio::hyperisle::remove_widget();
                            app.quit = true;
                        }
                    }
                    HitTarget::SwitchPicker => {
                        app.ui.dropdown_open = !app.ui.dropdown_open;
                        app.motion.dropdown_open.set(if app.ui.dropdown_open { 1.0 } else { 0.0 });
                    }
                    HitTarget::DropdownBackdrop => {
                        app.ui.dropdown_open = false;
                        app.motion.dropdown_open.set(0.0);
                    }
                    HitTarget::DropdownTab(i) => {
                        app.ui.filter = FilterTab::TABS[i];
                        app.ui.dropdown_scroll = 0.0;
                        let (tx, _, tw, _) = ClackUi::tab_rect(i);
                        app.motion.tab_pill_x.set(tx);
                        app.motion.tab_pill_w.set(tw);
                    }
                    HitTarget::DropdownPack(id) => {
                        app.select_pack(id, true);
                        app.ui.dropdown_open = false;
                        app.motion.dropdown_open.set(0.0);
                    }
                    HitTarget::Keycap(code, nx, ny) => {
                        app.pressed_key = Some((code, nx, ny));
                        app.motion.on_key(code, true, Some((nx, ny)));
                        app.engine.trigger_internal(code, true);
                        SetCapture(hwnd);
                    }
                    HitTarget::Slider(id) => {
                        let start_f = app.knob_frac(id);
                        app.dragging_knob = Some((id, x, y, start_f));
                        SetCapture(hwnd);
                    }
                    HitTarget::TestButton => {
                        if app.engine.is_demo_playing() {
                            app.engine.stop_demo();
                        } else {
                            app.start_demo();
                        }
                    }
                    HitTarget::TrayToggle => {
                        {
                            let mut s = app.settings.write();
                            s.minimize_to_tray = !s.minimize_to_tray;
                        }
                        app.save_settings();
                    }
                    HitTarget::None => {}
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = client_dip(hwnd, lp);
            with_app(|app| {
                app.ui.hover_x = x;
                app.ui.hover_y = y;
                if let Some((cx0, cy0, wx0, wy0)) = app.dragging_window {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            wx0 + (pt.x - cx0),
                            wy0 + (pt.y - cy0),
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                } else if let Some((id, sx, sy, sf)) = app.dragging_knob {
                    // Pro-audio DAW rotary drag: drag up or right to turn clockwise
                    let delta = ((sy - y) + (x - sx) * 0.6) / 135.0;
                    app.set_knob_frac(id, sf + delta);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            with_app(|app| {
                app.ui.pressed_btn = None;
                let was_drag_win = app.dragging_window.take().is_some();
                let dragged_knob = app.dragging_knob.take();
                if was_drag_win || dragged_knob.is_some() {
                    let _ = ReleaseCapture();
                }
                if matches!(dragged_knob, Some((SliderId::Volume, _, _, _))) {
                    app.push_hyperisle(None);
                }
                if let Some((code, nx, ny)) = app.pressed_key.take() {
                    app.motion.on_key(code, false, Some((nx, ny)));
                    app.engine.trigger_internal(code, false);
                    let _ = ReleaseCapture();
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) as i16) as f32 / 120.0;
            with_app(|app| {
                if app.ui.dropdown_open {
                    app.ui.scroll_dropdown(delta);
                } else if let HitTarget::Slider(id) = app.ui.hit_test(app.ui.hover_x, app.ui.hover_y) {
                    let cur = app.knob_frac(id);
                    app.set_knob_frac(id, cur + delta * 0.05);
                    if id == SliderId::Volume {
                        app.push_hyperisle(None);
                    }
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            with_app(|app| {
                if app.settings.read().minimize_to_tray {
                    app.hide_window();
                } else {
                    app.quit = true;
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            with_app(|app| app.quit = true);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn create_glass_window() -> anyhow::Result<HWND> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(None)?;
        let cls = w!("HyperClackGlassWindow");
        let icon = LoadIconW(Some(hinst.into()), PCWSTR(1 as *const u16)).ok();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon.unwrap_or_default(),
            lpszClassName: cls,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let (mon_l, mon_t, mon_w, mon_h) = island_win::primary_monitor_rect();
        let scale = island_win::dpi_scale(0);
        let phys_w = (WIN_W * scale).round() as i32;
        let phys_h = (WIN_H * scale).round() as i32;
        let x = mon_l + (mon_w - phys_w) / 2;
        let y = mon_t + (mon_h - phys_h) / 2;

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            cls,
            w!("HyperClack"),
            WS_POPUP,
            x,
            y,
            phys_w,
            phys_h,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;

        if let Some(ic) = icon {
            SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(ic.0 as isize)));
            SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(ic.0 as isize)));
        }

        // Refresh exact monitor DPI size
        let exact_scale = island_win::dpi_scale(hwnd.0 as isize);
        let ew = (WIN_W * exact_scale).round() as i32;
        let eh = (WIN_H * exact_scale).round() as i32;
        let ex = mon_l + (mon_w - ew) / 2;
        let ey = mon_t + (mon_h - eh) / 2;
        let _ = SetWindowPos(hwnd, None, ex, ey, ew, eh, SWP_NOZORDER);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        Ok(hwnd)
    }
}

pub fn run() {
    env_logger::init();
    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("HyperClack {}", env!("CARGO_PKG_VERSION"));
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
        println!("HyperClack {} OK | packs={ok}/{}", env!("CARGO_PKG_VERSION"), PACKS.len());
        return;
    }

    let data_dir = parse_data_dir(&args);
    let panic_dir = data_dir.clone();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::create_dir_all(&panic_dir);
        let msg = format!("PANIC: {info}\n{:?}\n", std::backtrace::Backtrace::force_capture());
        let _ = std::fs::write(panic_dir.join("panic.log"), msg);
    }));

    if try_focus_existing(&data_dir) {
        return;
    }

    let initial = Settings::load(&data_dir);
    let settings = Arc::new(RwLock::new(initial.clone()));
    let engine = match AudioEngine::start(
        &initial.pack_id,
        initial.enabled,
        initial.volume,
        initial.stereo,
        initial.release_gain,
        initial.pitch,
    ) {
        Ok(e) => e,
        Err(e) => {
            log::error!("Audio engine failed: {e}");
            return;
        }
    };

    let (ev_tx, ev_rx) = unbounded::<AppEvent>();

    // Global Windows keyboard hook
    let (hook_tx, hook_rx) = unbounded();
    start_keyboard_hook(engine.clone(), hook_tx);
    let tx_h = ev_tx.clone();
    let _ = std::thread::Builder::new().name("hc-hook-bridge".into()).spawn(move || {
        while let Ok(ev) = hook_rx.recv() {
            let _ = tx_h.send(AppEvent::Hook(ev));
        }
    });

    // System tray
    let (tray_tx, tray_rx) = unbounded();
    start_tray(tray_tx);
    let tx_t = ev_tx.clone();
    let _ = std::thread::Builder::new().name("hc-tray-bridge".into()).spawn(move || {
        while let Ok(act) = tray_rx.recv() {
            let _ = tx_t.send(AppEvent::Tray(act));
        }
    });

    // Local JSON-RPC 2.0 server
    let tx_r = ev_tx.clone();
    let st_r = settings.clone();
    let eng_r = engine.clone();
    let _ = start_rpc_server(
        &data_dir,
        move |cmd| {
            let _ = tx_r.send(AppEvent::Ipc(cmd));
        },
        move || {
            let s = st_r.read();
            json!({
                "enabled": s.enabled,
                "pack": s.pack_id,
                "volume": s.volume,
                "stereo": s.stereo,
                "release_gain": s.release_gain,
                "pitch": s.pitch,
                "peak": eng_r.peak_level(),
                "demo_playing": eng_r.is_demo_playing(),
            })
        },
    );

    let Ok(hwnd) = create_glass_window() else {
        return;
    };
    let scale = island_win::dpi_scale(hwnd.0 as isize);
    let phys_w = (WIN_W * scale).round() as u32;
    let phys_h = (WIN_H * scale).round() as u32;

    let Ok(mut gpu) = GpuRenderer::new() else {
        return;
    };
    let Ok(mut surface) = gpu.create_surface(hwnd.0 as isize, phys_w, phys_h) else {
        return;
    };

    let init_meta = find_meta(&initial.pack_id).unwrap_or(&PACKS[0]);
    let mut motion = MotionState::new(
        Color::from_rgba_u32(init_meta.stem_rgba),
        initial.enabled,
        initial.volume,
        initial.stereo,
        initial.release_gain,
        initial.pitch,
    );
    let (tx0, _, tw0, _) = ClackUi::tab_rect(0);
    motion.tab_pill_x = crate::motion::SmoothVal::new(tx0, 20.0);
    motion.tab_pill_w = crate::motion::SmoothVal::new(tw0, 20.0);

    APP.with(|cell| {
        *cell.borrow_mut() = Some(AppState {
            hwnd: hwnd.0 as isize,
            data_dir,
            settings,
            engine,
            events_tx: ev_tx,
            events_rx: ev_rx,
            ui: ClackUi::new(),
            motion,
            dragging_window: None,
            dragging_knob: None,
            pressed_key: None,
            quit: false,
            visible: true,
        });
    });

    // Register with HyperIsle Dynamic Island companion if running
    with_app(|app| {
        let s = app.settings.read();
        let meta = find_meta(&s.pack_id).unwrap_or(&PACKS[0]);
        hc_audio::hyperisle::register_and_push(
            meta.name,
            meta.category.label(),
            s.enabled,
            s.volume,
            meta.stem_rgba,
        );
    });

    let mut look = LookParams::default();
    let mut last_frame = Instant::now();
    let mut last_capture = Instant::now() - Duration::from_secs(1);

    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        let now = Instant::now();
        let dt = now.duration_since(last_frame).as_secs_f32().clamp(0.001, 0.05);
        last_frame = now;

        let mut should_quit = false;
        let mut is_visible = true;
        let mut dark_mode = true;

        with_app(|app| {
            while let Ok(ev) = app.events_rx.try_recv() {
                match ev {
                    AppEvent::Hook(HookEvent::ToggleHotkey) => app.toggle_enabled(),
                    AppEvent::Hook(HookEvent::Key { code, down })
                    | AppEvent::DemoKey { code, down } => {
                        let norm = if code == "NumpadEnter" { "Enter" } else { code };
                        let pos = app.ui.key_plate_pos(norm);
                        app.motion.on_key(norm, down, pos);
                    }
                    AppEvent::Tray(TrayAction::Show) | AppEvent::Ipc(IpcCommand::Show) => {
                        app.show_window();
                    }
                    AppEvent::Ipc(IpcCommand::Hide) => app.hide_window(),
                    AppEvent::Tray(TrayAction::ToggleEnabled)
                    | AppEvent::Ipc(IpcCommand::ToggleEnabled) => app.toggle_enabled(),
                    AppEvent::Ipc(IpcCommand::SetEnabled(b)) => app.set_enabled(b),
                    AppEvent::Ipc(IpcCommand::SetPack(id)) => app.select_pack(&id, false),
                    AppEvent::Ipc(IpcCommand::SetVolume(v)) => {
                        app.set_knob_frac(SliderId::Volume, v);
                    }
                    AppEvent::Ipc(IpcCommand::SetStereo(v)) => {
                        app.set_knob_frac(SliderId::Stereo, v);
                    }
                    AppEvent::Ipc(IpcCommand::PlayDemo) => app.start_demo(),
                    AppEvent::Ipc(IpcCommand::SyncGlass {
                        frost,
                        tint,
                        refraction,
                        saturation,
                        dark,
                    }) => {
                        if let Some(v) = frost {
                            look.frost = v.clamp(0.0, 1.0);
                        }
                        if let Some(v) = tint {
                            look.tint = v.clamp(0.0, 1.0);
                        }
                        if let Some(v) = refraction {
                            look.refraction = v.clamp(0.0, 1.0);
                        }
                        if let Some(v) = saturation {
                            look.saturation = v.clamp(0.0, 1.0);
                        }
                        if let Some(d) = dark {
                            app.settings.write().dark_mode = d;
                        }
                    }
                    AppEvent::Tray(TrayAction::Quit) | AppEvent::Ipc(IpcCommand::Quit) => {
                        hc_audio::hyperisle::remove_widget();
                        app.quit = true;
                    }
                }
            }

            // Update smooth hover/grip highlight for each rotary knob
            let hover_hit = if app.ui.dropdown_open {
                HitTarget::None
            } else {
                app.ui.hit_test(app.ui.hover_x, app.ui.hover_y)
            };
            for &id in SliderId::ALL {
                let is_drag = app.dragging_knob.map(|(k, _, _, _)| k == id).unwrap_or(false);
                let is_hov = hover_hit == HitTarget::Slider(id);
                let target = if is_drag { 1.0 } else if is_hov { 0.55 } else { 0.0 };
                app.motion.knob_active[id.index()].set(target);
            }

            let peak = app.engine.peak_level();
            app.motion.tick(dt, peak);

            // Sync cursor hover when idle
            unsafe {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool() {
                    let s = island_win::dpi_scale(hwnd.0 as isize);
                    app.ui.hover_x = pt.x as f32 / s;
                    app.ui.hover_y = pt.y as f32 / s;
                }
            }

            should_quit = app.quit;
            is_visible = app.visible;
            dark_mode = app.settings.read().dark_mode;
        });

        if should_quit {
            with_app(|app| app.engine.shutdown());
            break;
        }

        if is_visible {
            if now.duration_since(last_capture) >= Duration::from_millis(66) {
                gpu.capture_desktop();
                last_capture = now;
            }
            let s = island_win::dpi_scale(hwnd.0 as isize);
            let opts = GlassOptions {
                dark: dark_mode,
                scale: s,
                radius_css: WIN_RADIUS,
                shape: [0.0, 0.0, WIN_W * s, WIN_H * s],
                notch_factor: 0.0,
                opacity: 1.0,
                shadow: None,
                silhouette_glow: None,
                bg_color: None,
            };
            with_app(|app| {
                let snap = app.settings.read().clone();
                let demo = app.engine.is_demo_playing();
                let _ = gpu.render_with_ui(&mut surface, &opts, &look, theme::FONT_DISPLAY, true, |canvas| {
                    app.ui.draw(canvas, &snap, &app.motion, demo);
                });
            });
            std::thread::sleep(Duration::from_millis(14));
        } else {
            std::thread::sleep(Duration::from_millis(45));
        }
    }
}
}
