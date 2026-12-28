//! CLACKit: mechanical keyboard sounds for every key press. This file holds the Windows app;
//! `macos_main` holds the macOS and Linux one.

#![cfg_attr(windows, windows_subsystem = "windows")]
#![allow(unsafe_op_in_unsafe_fn)]

mod motion;
mod theme;
mod ui;

#[cfg(not(windows))]
mod macos_main;
#[cfg(not(windows))]
mod unix_platform;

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
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use hc_audio::custom::{all_pack_entries, import_single_sound};
use hc_audio::hook::{HookEvent, start_keyboard_hook, start_mouse_hook};
use hc_audio::ipc::{IpcCommand, RpcInfo, start_rpc_server};
use hc_audio::mixer::{AudioEngine, WAVE_SLOTS};
use hc_audio::pack::{PACKS, PackEntry, SwitchCategory, load_pack};
use hc_audio::settings::{
    BoardMod, KeyboardLayout, MouseClickMode, Settings, TRAY_ARG, custom_packs_dir,
    default_data_dir, is_launch_at_startup, set_launch_at_startup, upgrade_startup_entry,
};
use hc_audio::tray::{TrayAction, TraySnapshot, remove_tray_icon, start_tray};
use hc_glass::d2d::Color;
use hc_glass::gpu::{GpuRenderer, WindowSurface};
use hc_glass::win32::{CaptureGuard, dpi_scale, primary_monitor_rect, reveal_for_screenshot};
use hc_glass::{GlassOptions, LookParams};
use parking_lot::RwLock;
use serde_json::json;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Gdi::{
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, GWL_STYLE, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_SIZENESW, IDC_SIZENS,
    IDC_SIZENWSE, IDC_SIZEWE, IsIconic, IsZoomed, LoadCursorW, LoadIconW, MB_ICONERROR, MB_OK,
    MSG, MWMO_INPUTAVAILABLE, MessageBoxW, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
    PostMessageW,
    PostQuitMessage, QS_ALLINPUT, RegisterClassW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetCursor, SetForegroundWindow, SetWindowPos,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_RBUTTONDOWN, WM_SETCURSOR, WM_SETICON, WNDCLASSW,
    WS_CAPTION, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP, WS_THICKFRAME,
};
use windows_core::{PCWSTR, PWSTR, w};

use crate::motion::MotionState;
use crate::ui::{
    ClackUi, DROPDOWN_ROW_H, FilterTab, HitTarget, MAX_WIN_H, MAX_WIN_W, ResizeEdge, SettingsTab,
    SliderId, WIN_RADIUS,
};

/// Frame times while something moves, while only the idle shimmer runs, and while hidden.
const ACTIVE_FRAME: Duration = Duration::from_millis(14);
const IDLE_FRAME: Duration = Duration::from_millis(33);
const HIDDEN_FRAME: Duration = Duration::from_millis(200);
/// Dragging a knob changes settings on every mouse move, so those are saved after a short pause.
const SAVE_DELAY: Duration = Duration::from_millis(400);

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static IMPORT_BUSY: AtomicBool = AtomicBool::new(false);

/// Ends an idle wait of the main loop right away. Callable from any thread.
fn wake_main_loop() {
    let hwnd = MAIN_HWND.load(Ordering::Relaxed);
    if hwnd != 0 {
        // SAFETY: posting to a window that is already gone only returns an error.
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_NULL, WPARAM(0), LPARAM(0)) };
    }
}

/// Sends to the main loop and wakes it.
#[derive(Clone)]
struct EventSender(Sender<AppEvent>);

impl EventSender {
    fn send(&self, ev: AppEvent) {
        let _ = self.0.send(ev);
        wake_main_loop();
    }
}

/// Shows an error box from its own thread, so the window keeps running.
fn show_error(text: String) {
    log::error!("{text}");
    std::thread::spawn(move || show_error_blocking(&text));
}

fn show_error_blocking(text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    unsafe {
        MessageBoxW(None, PCWSTR(wide.as_ptr()), w!("CLACKit"), MB_OK | MB_ICONERROR);
    }
}

enum AppEvent {
    Hook(HookEvent),
    Ipc(IpcCommand),
    Tray(TrayAction),
    DemoKey { code: &'static str, down: bool },
    CustomImported(PackEntry),
}

struct ResizeDrag {
    edge: ResizeEdge,
    cx0: i32,
    cy0: i32,
    rect0: RECT,
}

struct AppState {
    hwnd: isize,
    data_dir: PathBuf,
    settings: Arc<RwLock<Settings>>,
    tray_snap: Arc<RwLock<TraySnapshot>>,
    engine: Arc<AudioEngine>,
    mouse_active: Arc<AtomicBool>,
    events_tx: EventSender,
    events_rx: Receiver<AppEvent>,
    ui: ClackUi,
    motion: MotionState,
    dragging_window: Option<(i32, i32, i32, i32)>,
    resizing_window: Option<ResizeDrag>,
    dragging_knob: Option<(SliderId, f32, f32, f32)>,
    pressed_key: Option<(&'static str, f32, f32)>,
    save_due: Option<Instant>,
    last_isleit_wpm: Option<u32>,
    last_isleit_wpm_push: Instant,
    quit: bool,
    visible: bool,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut AppState) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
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

/// Sends a command to the instance already using this data folder. Returns whether it answered.
fn call_running_instance(data_dir: &Path, method: &str) -> bool {
    let Ok(bytes) = std::fs::read(data_dir.join("rpc.json")) else {
        return false;
    };
    let Ok(info): Result<RpcInfo, _> = serde_json::from_slice(&bytes) else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], info.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
    // Windows only lets the running instance come to the front if this new process, which the user
    // just started, hands over that right.
    // SAFETY: no preconditions; it fails harmlessly for an unknown process.
    let _ = unsafe { AllowSetForegroundWindow(info.pid) };
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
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

/// `--quit`, used by the uninstaller: closes the running instance and waits until it is gone.
fn quit_running_instance(data_dir: &Path) {
    call_running_instance(data_dir, "clackit.quit");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && call_running_instance(data_dir, "clackit.ping") {
        std::thread::sleep(Duration::from_millis(100));
    }
}

impl AppState {
    fn save_settings(&mut self) {
        self.save_due = None;
        let snap = self.settings.read().clone();
        if let Err(e) = snap.save(&self.data_dir) {
            log::error!("could not save settings: {e:#}");
        }
        self.sync_tray_snap();
    }

    fn save_settings_soon(&mut self) {
        self.save_due = Some(Instant::now() + SAVE_DELAY);
    }

    /// Releases an auditioned key on screen after `ms`.
    fn release_later(&self, code: &'static str, ms: u64) {
        let tx = self.events_tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            tx.send(AppEvent::DemoKey { code, down: false });
        });
    }

    fn audition_space(&mut self) {
        self.motion.on_key("Space", true, Some((0.5, 0.86)));
        self.engine.trigger_internal("Space", true);
        self.release_later("Space", 80);
    }

    fn sync_tray_snap(&self) {
        let s = self.settings.read();
        let mut ts = self.tray_snap.write();
        ts.pack_id = s.pack_id.clone();
        ts.enabled = s.enabled;
        ts.launch_at_startup = s.launch_at_startup;
        ts.packs = self.ui.packs.clone();
    }

    fn rescan_packs(&mut self) {
        self.ui.packs = all_pack_entries(&self.data_dir);
        self.sync_tray_snap();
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

    fn cycle_pack(&mut self, delta: i32) {
        if self.ui.packs.is_empty() {
            return;
        }
        let cur_id = self.settings.read().pack_id.clone();
        let cur_idx = self.ui.packs.iter().position(|p| p.id == cur_id).unwrap_or(0);
        let len = self.ui.packs.len() as isize;
        let next_idx = ((cur_idx as isize + if delta > 0 { -1 } else { 1 }).rem_euclid(len)) as usize;
        let next_id = self.ui.packs[next_idx].id.clone();
        self.select_pack(&next_id, true);
    }

    fn cycle_stabilizer_pack(&mut self, step: isize) {
        let next = self.ui.step_stabilizer(self.settings.read().stabilizer_pack.as_deref(), step);
        self.set_stabilizer_pack(next);
    }

    fn set_stabilizer_pack(&mut self, next: Option<String>) {
        if self.engine.set_stabilizer_pack(next.as_deref()).is_ok() {
            self.settings.write().stabilizer_pack = next;
            self.save_settings();
            self.audition_space();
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
        self.ui.layout = layout;
        self.motion.win_anim_w.set(nw);
        self.motion.win_anim_h.set(nh);
        self.motion.layout_wave = 0.0;
        self.sync_settings_pills(false);
        self.save_settings();
    }

    fn sync_settings_pills(&mut self, snap: bool) {
        self.motion.move_settings_pills(&self.ui, &self.settings.read(), snap);
    }

    fn set_board_mod(&mut self, m: BoardMod) {
        self.settings.write().board_mod = m;
        self.engine.set_board_mod(m);
        self.sync_settings_pills(false);
        self.save_settings();
        self.push_isleit(None, true);
        self.motion.on_key("KeyJ", true, self.ui.key_plate_pos("KeyJ"));
        self.engine.trigger_internal("KeyJ", true);
        let tx = self.events_tx.clone();
        let eng = self.engine.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(65));
            tx.send(AppEvent::DemoKey { code: "KeyJ", down: false });
            std::thread::sleep(Duration::from_millis(55));
            eng.trigger_internal("Space", true);
            tx.send(AppEvent::DemoKey { code: "Space", down: true });
            std::thread::sleep(Duration::from_millis(75));
            eng.trigger_internal("Space", false);
            tx.send(AppEvent::DemoKey { code: "Space", down: false });
        });
    }

    fn set_mouse_mode(&mut self, mode: MouseClickMode) {
        self.settings.write().mouse_clicks = mode;
        self.engine.set_mouse_mode(mode);
        self.mouse_active.store(mode != MouseClickMode::Off, Ordering::Relaxed);
        self.sync_settings_pills(false);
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

    fn open_single_sound_picker(&mut self) {
        if IMPORT_BUSY.swap(true, Ordering::Relaxed) {
            return;
        }
        let data_dir = self.data_dir.clone();
        let tx = self.events_tx.clone();
        let owner = self.hwnd;
        std::thread::spawn(move || {
            if let Some(path) = pick_audio_file_dialog(owner) {
                match import_single_sound(&path, &data_dir) {
                    Ok(entry) => tx.send(AppEvent::CustomImported(entry)),
                    Err(e) => show_error(format!("Could not import {}.\n\n{e:#}", path.display())),
                }
            }
            IMPORT_BUSY.store(false, Ordering::Relaxed);
        });
    }

    fn open_packs_folder(&mut self) {
        let dir = custom_packs_dir(&self.data_dir);
        let _ = std::fs::create_dir_all(&dir);
        let target = dir.to_string_lossy().into_owned();
        std::thread::spawn(move || open_shell_target(&target));
        self.rescan_packs();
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
        self.save_settings_soon();
    }

    fn start_demo(&self) {
        let tx = self.events_tx.clone();
        self.engine.play_demo_with(move |code, down| {
            tx.send(AppEvent::DemoKey { code, down });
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

fn pick_audio_file_dialog(owner: isize) -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    let filter: Vec<u16> = "Audio Files (*.wav;*.mp3;*.flac;*.ogg)\0*.wav;*.mp3;*.flac;*.ogg\0All Files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "Import Switch Sound\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(owner as *mut _),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            return Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])));
        }
    }
    None
}

fn is_foreground_fullscreen(self_hwnd: isize) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg.0 as isize == self_hwnd {
            return false;
        }
        let mut cls = [0u16; 64];
        let len = GetClassNameW(fg, &mut cls) as usize;
        let cls_name = String::from_utf16_lossy(&cls[..len]);
        if matches!(cls_name.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd") {
            return false;
        }
        // A maximized window also covers the whole monitor when there is no taskbar on it. Only
        // real fullscreen windows drop their frame.
        let style = GetWindowLongPtrW(fg, GWL_STYLE) as u32;
        if IsZoomed(fg).as_bool() && style & (WS_CAPTION.0 | WS_THICKFRAME.0) != 0 {
            return false;
        }
        let mut wr = RECT::default();
        if GetWindowRect(fg, &mut wr).is_err() {
            return false;
        }
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !windows::Win32::Graphics::Gdi::GetMonitorInfoW(mon, &mut mi).as_bool() {
            return false;
        }
        let mr = mi.rcMonitor;
        wr.left <= mr.left && wr.top <= mr.top && wr.right >= mr.right && wr.bottom >= mr.bottom
    }
}

fn cursor_for_edge(edge: Option<ResizeEdge>) -> PCWSTR {
    match edge {
        Some(ResizeEdge::Left | ResizeEdge::Right) => IDC_SIZEWE,
        Some(ResizeEdge::Top | ResizeEdge::Bottom) => IDC_SIZENS,
        Some(ResizeEdge::TopLeft | ResizeEdge::BottomRight) => IDC_SIZENWSE,
        Some(ResizeEdge::TopRight | ResizeEdge::BottomLeft) => IDC_SIZENESW,
        None => IDC_ARROW,
    }
}

fn client_dip(hwnd: HWND, lp: LPARAM) -> (f32, f32) {
    let scale = dpi_scale(hwnd.0 as isize);
    let x = (lp.0 & 0xFFFF) as i16 as f32 / scale;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
    (x, y)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            if (lp.0 & 0xFFFF) as u32 == 1 {
                let mut edge = None;
                with_app(|app| {
                    edge = app
                        .resizing_window
                        .as_ref()
                        .map(|r| r.edge)
                        .or_else(|| app.ui.hit_resize(app.ui.hover_x, app.ui.hover_y));
                });
                if let Ok(cur) = LoadCursorW(None, cursor_for_edge(edge)) {
                    let _ = SetCursor(Some(cur));
                }
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = client_dip(hwnd, lp);
            with_app(|app| {
                if let Some(edge) = app.ui.hit_resize(x, y) {
                    let mut pt = POINT::default();
                    let mut rect = RECT::default();
                    if GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut rect).is_ok() {
                        app.resizing_window = Some(ResizeDrag {
                            edge,
                            cx0: pt.x,
                            cy0: pt.y,
                            rect0: rect,
                        });
                        SetCapture(hwnd);
                    }
                    return;
                }

                let hit = app.ui.hit_test(x, y);
                app.ui.pressed_btn = Some(hit.clone());
                match hit {
                    HitTarget::TitlebarDrag => {
                        let mut pt = POINT::default();
                        let mut rect = RECT::default();
                        if GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut rect).is_ok() {
                            app.dragging_window = Some((pt.x, pt.y, rect.left, rect.top));
                            SetCapture(hwnd);
                        }
                    }
                    HitTarget::SettingsToggle => {
                        app.ui.dropdown_open = false;
                        app.motion.dropdown_open.set(0.0);
                        app.ui.settings_open = !app.ui.settings_open;
                        app.motion.settings_open.set(if app.ui.settings_open { 1.0 } else { 0.0 });
                        if app.ui.settings_open {
                            app.sync_settings_pills(true);
                        }
                    }
                    HitTarget::SettingsBackdrop => {
                        app.ui.settings_open = false;
                        app.motion.settings_open.set(0.0);
                    }
                    HitTarget::SettingsTab(tab) => {
                        app.ui.settings_tab = tab;
                        app.sync_settings_pills(false);
                    }
                    HitTarget::SettingsLayout(lay) => app.set_layout(lay),
                    HitTarget::SettingsBoardMod(bm) => app.set_board_mod(bm),
                    HitTarget::SettingsStabilizer => app.cycle_stabilizer_pack(1),
                    HitTarget::SettingsMouse(mc) => app.set_mouse_mode(mc),
                    HitTarget::SettingsImportSound => app.open_single_sound_picker(),
                    HitTarget::SettingsOpenPacks => app.open_packs_folder(),
                    HitTarget::SettingsStartup => app.toggle_startup(),
                    HitTarget::SettingsAutoPause => {
                        let next = {
                            let mut s = app.settings.write();
                            s.auto_pause_fullscreen = !s.auto_pause_fullscreen;
                            s.auto_pause_fullscreen
                        };
                        if !next {
                            app.engine.set_fullscreen_paused(false);
                            app.ui.fullscreen_paused = false;
                        }
                        app.save_settings();
                    }
                    HitTarget::SettingsShowWpm => {
                        {
                            let mut s = app.settings.write();
                            s.show_wpm = !s.show_wpm;
                        }
                        app.save_settings();
                    }
                    HitTarget::SettingsGlass => {
                        {
                            let mut s = app.settings.write();
                            s.glass = !s.glass;
                        }
                        app.save_settings();
                    }
                    HitTarget::SettingsStarGithub => open_external_url("https://github.com/jokwa135/clackit"),
                    HitTarget::SettingsBuyCoffee => open_external_url("https://buymeacoffee.com/jokwa135"),
                    HitTarget::PowerToggle => app.toggle_enabled(),
                    HitTarget::Minimize => {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    }
                    HitTarget::Close => {
                        if app.settings.read().minimize_to_tray {
                            app.hide_window();
                        } else {
                            app.quit = true;
                        }
                    }
                    HitTarget::HeroKeycap => {
                        app.pressed_key = Some(("KeyJ", 0.5, 0.5));
                        app.motion.hero_press.set(1.0);
                        app.engine.trigger_internal("KeyJ", true);
                        SetCapture(hwnd);
                    }
                    HitTarget::SwitchPicker => {
                        app.ui.dropdown_open = !app.ui.dropdown_open;
                        app.ui.dropdown_focus = None;
                        app.motion.dropdown_open.set(if app.ui.dropdown_open { 1.0 } else { 0.0 });
                    }
                    HitTarget::DropdownBackdrop => {
                        app.ui.dropdown_open = false;
                        app.motion.dropdown_open.set(0.0);
                    }
                    HitTarget::DropdownTab(i) => {
                        app.ui.filter = FilterTab::TABS[i];
                        app.ui.dropdown_scroll = 0.0;
                        app.ui.dropdown_focus = None;
                        if FilterTab::TABS[i] == FilterTab::Category(SwitchCategory::Custom) {
                            app.rescan_packs();
                        }
                        let (tx, _, tw, _) = app.ui.tab_rect_in(i);
                        app.motion.tab_pill_x.set(tx);
                        app.motion.tab_pill_w.set(tw);
                    }
                    HitTarget::DropdownPack(id) => {
                        app.select_pack(&id, true);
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
        WM_RBUTTONDOWN => {
            let (x, y) = client_dip(hwnd, lp);
            with_app(|app| {
                match app.ui.hit_test(x, y) {
                    HitTarget::Slider(id) => {
                        app.set_knob_frac(id, id.default_frac());
                        if id == SliderId::Volume {
                            app.push_isleit(None, true);
                        }
                    }
                    HitTarget::SettingsStabilizer => {
                        app.set_stabilizer_pack(None);
                    }
                    _ => {}
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = client_dip(hwnd, lp);
            with_app(|app| {
                app.ui.hover_x = x;
                app.ui.hover_y = y;
                if let Some(ref rd) = app.resizing_window {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        let scale = dpi_scale(hwnd.0 as isize);
                        let (min_w_dip, min_h_dip) = app.ui.layout.min_size();
                        let min_w = (min_w_dip * scale).round() as i32;
                        let min_h = (min_h_dip * scale).round() as i32;
                        let max_w = (MAX_WIN_W * scale).round() as i32;
                        let max_h = (MAX_WIN_H * scale).round() as i32;
                        let dx = pt.x - rd.cx0;
                        let dy = pt.y - rd.cy0;

                        let mut l = rd.rect0.left;
                        let mut t = rd.rect0.top;
                        let mut r = rd.rect0.right;
                        let mut b = rd.rect0.bottom;

                        match rd.edge {
                            ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft => {
                                l = (rd.rect0.left + dx).clamp(r - max_w, r - min_w);
                            }
                            ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight => {
                                r = (rd.rect0.right + dx).clamp(l + min_w, l + max_w);
                            }
                            _ => {}
                        }
                        match rd.edge {
                            ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight => {
                                t = (rd.rect0.top + dy).clamp(b - max_h, b - min_h);
                            }
                            ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight => {
                                b = (rd.rect0.bottom + dy).clamp(t + min_h, t + max_h);
                            }
                            _ => {}
                        }
                        let nw_px = (r - l).max(min_w);
                        let nh_px = (b - t).max(min_h);
                        let _ = SetWindowPos(hwnd, None, l, t, nw_px, nh_px, SWP_NOZORDER | SWP_NOACTIVATE);
                        let nw_dip = nw_px as f32 / scale;
                        let nh_dip = nh_px as f32 / scale;
                        app.ui.set_layout_and_size(app.ui.layout, nw_dip, nh_dip);
                        app.motion.win_anim_w.snap(nw_dip);
                        app.motion.win_anim_h.snap(nh_dip);
                    }
                } else if let Some((cx0, cy0, wx0, wy0)) = app.dragging_window {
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
                    let fine = (GetAsyncKeyState(0x10) as u16 & 0x8000) != 0;
                    let sens = if fine { 540.0 } else { 135.0 };
                    let delta = ((sy - y) + (x - sx) * 0.6) / sens;
                    app.set_knob_frac(id, sf + delta);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            with_app(|app| {
                app.ui.pressed_btn = None;
                let was_drag_win = app.dragging_window.take().is_some();
                let was_resize = app.resizing_window.take().is_some();
                let dragged_knob = app.dragging_knob.take();
                if was_drag_win || was_resize || dragged_knob.is_some() {
                    let _ = ReleaseCapture();
                }
                if was_resize {
                    let mut s = app.settings.write();
                    s.window_w = Some(app.ui.win_w);
                    s.window_h = Some(app.ui.win_h);
                    drop(s);
                    app.save_settings();
                }
                if matches!(dragged_knob, Some((SliderId::Volume, _, _, _))) {
                    app.push_isleit(None, true);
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
                } else {
                    let hit = app.ui.hit_test(app.ui.hover_x, app.ui.hover_y);
                    match hit {
                        HitTarget::SwitchPicker => app.cycle_pack(if delta > 0.0 { 1 } else { -1 }),
                        HitTarget::SettingsStabilizer => {
                            app.cycle_stabilizer_pack(if delta > 0.0 { -1 } else { 1 });
                        }
                        HitTarget::Slider(id) => {
                            let cur = app.knob_frac(id);
                            app.set_knob_frac(id, cur + delta * 0.05);
                            if id == SliderId::Volume {
                                app.push_isleit(None, true);
                            }
                        }
                        _ => {}
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u32;
            with_app(|app| {
                match vk {
                    0x1B => {
                        // Escape
                        if app.ui.settings_open {
                            app.ui.settings_open = false;
                            app.motion.settings_open.set(0.0);
                        } else if app.ui.dropdown_open {
                            app.ui.dropdown_open = false;
                            app.motion.dropdown_open.set(0.0);
                        }
                    }
                    0x26 | 0x28 if app.ui.dropdown_open => {
                        // Up / Down
                        let count = app.ui.filtered_packs().len();
                        if count > 0 {
                            let cur = app.ui.dropdown_focus.unwrap_or(0);
                            let next = if vk == 0x26 {
                                cur.saturating_sub(1)
                            } else {
                                (cur + 1).min(count - 1)
                            };
                            app.ui.dropdown_focus = Some(next);
                            let (_, _, _, dh) = app.ui.dropdown_rect();
                            let list_h = (dh - 39.0).max(40.0);
                            let item_y = next as f32 * DROPDOWN_ROW_H;
                            if item_y < app.ui.dropdown_scroll {
                                app.ui.dropdown_scroll = item_y;
                            } else if item_y + DROPDOWN_ROW_H > app.ui.dropdown_scroll + list_h {
                                app.ui.dropdown_scroll = item_y + DROPDOWN_ROW_H - list_h;
                            }
                        }
                    }
                    0x0D if app.ui.dropdown_open => {
                        // Enter
                        if let Some(idx) = app.ui.dropdown_focus
                            && let Some(pack) = app.ui.filtered_packs().get(idx).map(|p| p.id.clone())
                        {
                            app.select_pack(&pack, true);
                            app.ui.dropdown_open = false;
                            app.motion.dropdown_open.set(0.0);
                        }
                    }
                    _ => {}
                }
            });
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // Moved to a monitor with another scale. This can arrive while the app state is
            // borrowed, so it must not go through `with_app`; the next frame reads the new scale.
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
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

fn create_glass_window(init_w: f32, init_h: f32, show: bool) -> anyhow::Result<HWND> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(None)?;
        let cls = w!("CLACKitGlassWindow");
        let icon = LoadIconW(Some(hinst.into()), PCWSTR(std::ptr::without_provenance(1))).ok();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon.unwrap_or_default(),
            lpszClassName: cls,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let (mon_l, mon_t, mon_w, mon_h) = primary_monitor_rect();
        let scale = dpi_scale(0);
        let phys_w = (init_w * scale).round() as i32;
        let phys_h = (init_h * scale).round() as i32;
        let x = mon_l + (mon_w - phys_w) / 2;
        let y = mon_t + (mon_h - phys_h) / 2;

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            cls,
            w!("CLACKit"),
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

        let exact_scale = dpi_scale(hwnd.0 as isize);
        let ew = (init_w * exact_scale).round() as i32;
        let eh = (init_h * exact_scale).round() as i32;
        let ex = mon_l + (mon_w - ew) / 2;
        let ey = mon_t + (mon_h - eh) / 2;
        let _ = SetWindowPos(hwnd, None, ex, ey, ew, eh, SWP_NOZORDER);
        if show {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(hwnd)
    }
}

fn open_shell_target(target: &str) {
    let w_target: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        };
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let _ = ShellExecuteW(
            None,
            windows_core::w!("open"),
            windows_core::PCWSTR(w_target.as_ptr()),
            windows_core::PCWSTR::null(),
            windows_core::PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
        if hr.is_ok() {
            CoUninitialize();
        }
    }
}

fn open_external_url(url: &str) {
    let target = url.to_string();
    std::thread::spawn(move || open_shell_target(&target));
}

/// Graphics objects for the window. All of them are lost together when the graphics device resets.
struct Display {
    // Dropped first: a window can only have one composition target at a time
    surface: WindowSurface,
    gpu: GpuRenderer,
}

impl Display {
    fn new(hwnd: HWND) -> anyhow::Result<Self> {
        let gpu = GpuRenderer::new()?;
        Ok(Self { surface: gpu.create_surface(hwnd.0 as isize)?, gpu })
    }
}

/// Waits until the next frame is due. Input and app events end a long wait early, though never
/// sooner than `ACTIVE_FRAME` after the last frame.
fn wait_for_frame(last: Instant, interval: Duration) {
    let left = interval.saturating_sub(last.elapsed());
    if interval > ACTIVE_FRAME && !left.is_zero() {
        // SAFETY: waits on the thread's message queue only.
        let woken = unsafe {
            MsgWaitForMultipleObjectsEx(None, left.as_millis() as u32, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if woken != WAIT_OBJECT_0 {
            return;
        }
    }
    std::thread::sleep(ACTIVE_FRAME.saturating_sub(last.elapsed()));
}

pub fn run() {
    env_logger::init();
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

    let data_dir = parse_data_dir(&args);
    let panic_dir = data_dir.clone();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::create_dir_all(&panic_dir);
        let msg = format!("PANIC: {info}\n{:?}\n", std::backtrace::Backtrace::force_capture());
        let _ = std::fs::write(panic_dir.join("panic.log"), msg);
    }));

    if args.iter().any(|a| a == "--quit") {
        quit_running_instance(&data_dir);
        return;
    }
    let start_hidden = args.iter().any(|a| a == TRAY_ARG);
    if call_running_instance(&data_dir, if start_hidden { "clackit.ping" } else { "clackit.show" }) {
        return;
    }

    upgrade_startup_entry();
    let mut initial = Settings::load(&data_dir);
    initial.launch_at_startup = is_launch_at_startup();
    let packs = all_pack_entries(&data_dir);

    let engine = match AudioEngine::start(
        &data_dir,
        &initial.pack_id,
        initial.stabilizer_pack.as_deref(),
        initial.enabled,
        initial.volume,
        initial.stereo,
        initial.release_gain,
        initial.pitch,
        initial.board_mod,
        initial.mouse_clicks,
    ) {
        Ok(e) => e,
        Err(e) => {
            show_error_blocking(&format!("CLACKit could not start its audio engine.\n\n{e:#}"));
            return;
        }
    };
    // The saved packs may have been deleted since the last run
    initial.pack_id = engine.active_pack_id();
    initial.stabilizer_pack = engine.stabilizer_pack_id();
    let settings = Arc::new(RwLock::new(initial.clone()));

    let (ev_tx, ev_rx) = unbounded::<AppEvent>();
    let ev_tx = EventSender(ev_tx);

    let (hook_tx, hook_rx) = unbounded();
    start_keyboard_hook(engine.clone(), hook_tx, reveal_for_screenshot);
    let tx_h = ev_tx.clone();
    let _ = std::thread::Builder::new().name("hc-hook-bridge".into()).spawn(move || {
        while let Ok(ev) = hook_rx.recv() {
            tx_h.send(AppEvent::Hook(ev));
        }
    });

    let mouse_active = Arc::new(AtomicBool::new(initial.mouse_clicks != MouseClickMode::Off));
    start_mouse_hook(engine.clone(), mouse_active.clone());

    let tray_snap = Arc::new(RwLock::new(TraySnapshot {
        pack_id: initial.pack_id.clone(),
        enabled: initial.enabled,
        launch_at_startup: initial.launch_at_startup,
        packs: packs.clone(),
    }));
    let (tray_tx, tray_rx) = unbounded();
    start_tray(tray_tx, tray_snap.clone());
    let tx_t = ev_tx.clone();
    let _ = std::thread::Builder::new().name("hc-tray-bridge".into()).spawn(move || {
        while let Ok(act) = tray_rx.recv() {
            tx_t.send(AppEvent::Tray(act));
        }
    });

    let tx_r = ev_tx.clone();
    let st_r = settings.clone();
    let eng_r = engine.clone();
    let _ = start_rpc_server(
        &data_dir,
        move |cmd| {
            tx_r.send(AppEvent::Ipc(cmd));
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
                "layout": s.layout.label(),
                "board_mod": s.board_mod.label(),
                "peak": eng_r.peak_level(),
                "demo_playing": eng_r.is_demo_playing(),
            })
        },
    );

    let (def_w, def_h) = initial.layout.default_size();
    let (min_w, min_h) = initial.layout.min_size();
    let init_w = initial.window_w.unwrap_or(def_w).clamp(min_w, MAX_WIN_W);
    let init_h = initial.window_h.unwrap_or(def_h).clamp(min_h, MAX_WIN_H);

    let window = create_glass_window(init_w, init_h, !start_hidden)
        .and_then(|hwnd| Ok((hwnd, Display::new(hwnd)?)));
    let (hwnd, display) = match window {
        Ok(w) => w,
        Err(e) => {
            show_error_blocking(&format!("CLACKit could not open its window. It needs a graphics card with Direct3D 11.\n\n{e:#}"));
            return;
        }
    };
    let mut display = Some(display);
    MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    let mut capture_guard = CaptureGuard::new(hwnd.0 as isize, wake_main_loop);

    let init_rgba = packs
        .iter()
        .find(|p| p.id == initial.pack_id)
        .map(|p| p.stem_rgba)
        .unwrap_or(PACKS[0].stem_rgba);
    let mut motion = MotionState::new(
        Color::from_rgba_u32(init_rgba),
        initial.enabled,
        initial.volume,
        initial.stereo,
        initial.release_gain,
        initial.pitch,
        init_w,
        init_h,
    );
    let open_about = args.iter().any(|a| a == "--about");
    let open_settings = open_about || args.iter().any(|a| a == "--settings");
    let mut ui = ClackUi::new(initial.layout, init_w, init_h, packs);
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
    motion.snap_checkboxes(&initial);

    APP.with(|cell| {
        *cell.borrow_mut() = Some(AppState {
            hwnd: hwnd.0 as isize,
            data_dir,
            settings,
            tray_snap,
            engine,
            mouse_active,
            events_tx: ev_tx,
            events_rx: ev_rx,
            ui,
            motion,
            dragging_window: None,
            resizing_window: None,
            dragging_knob: None,
            pressed_key: None,
            save_due: None,
            last_isleit_wpm: None,
            last_isleit_wpm_push: Instant::now(),
            quit: false,
            visible: !start_hidden,
        });
    });

    hc_audio::isleit::register();
    with_app(|app| {
        app.sync_settings_pills(true);
        app.push_isleit(None, true);
    });

    let mut look = LookParams::default();
    let mut last_frame = Instant::now();
    let mut last_capture: Option<Instant> = None;
    let mut last_display_try = Instant::now();
    let mut frame_time = ACTIVE_FRAME;
    let mut last_fs_check = Instant::now();
    let mut wave_l = [0.0f32; WAVE_SLOTS];
    let mut wave_r = [0.0f32; WAVE_SLOTS];

    loop {
        wait_for_frame(last_frame, frame_time);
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
        let mut glass = false;
        let mut animating = true;

        with_app(|app| {
            while let Ok(ev) = app.events_rx.try_recv() {
                match ev {
                    AppEvent::Hook(HookEvent::ToggleHotkey) => app.toggle_enabled(),
                    AppEvent::Hook(HookEvent::Key { code, down })
                    | AppEvent::DemoKey { code, down } => {
                        let norm = if code == "NumpadEnter" && !app.ui.keys.iter().any(|k| k.code == "NumpadEnter") {
                            "Enter"
                        } else {
                            code
                        };
                        let pos = app.ui.key_plate_pos(norm);
                        app.motion.on_key(norm, down, pos);
                    }
                    AppEvent::Tray(TrayAction::Show) | AppEvent::Ipc(IpcCommand::Show) => {
                        app.show_window();
                    }
                    AppEvent::Ipc(IpcCommand::Hide) => app.hide_window(),
                    AppEvent::Tray(TrayAction::ToggleEnabled)
                    | AppEvent::Ipc(IpcCommand::ToggleEnabled) => app.toggle_enabled(),
                    AppEvent::Tray(TrayAction::SelectPack(id)) => app.select_pack(&id, true),
                    AppEvent::Tray(TrayAction::ToggleStartup) => app.toggle_startup(),
                    AppEvent::Tray(TrayAction::Support) => {
                        open_external_url("https://buymeacoffee.com/jokwa135");
                    }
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
                    AppEvent::CustomImported(entry) => {
                        app.rescan_packs();
                        app.ui.filter = FilterTab::Category(SwitchCategory::Custom);
                        app.ui.settings_open = false;
                        app.motion.settings_open.set(0.0);
                        app.select_pack(&entry.id, true);
                    }
                    AppEvent::Tray(TrayAction::Quit) | AppEvent::Ipc(IpcCommand::Quit) => {
                        app.quit = true;
                    }
                }
            }

            if now.duration_since(last_fs_check) >= Duration::from_millis(500) {
                last_fs_check = now;
                if app.settings.read().auto_pause_fullscreen {
                    let fs = is_foreground_fullscreen(app.hwnd);
                    app.engine.set_fullscreen_paused(fs);
                    app.ui.fullscreen_paused = fs;
                }
            }

            if app.save_due.is_some_and(|t| now >= t) {
                app.save_settings();
            }

            let dragging = app.dragging_knob.map(|(id, ..)| id);
            app.motion.follow_ui(&app.ui, &app.settings.read(), dragging);
            app.engine.copy_wave(&mut wave_l, &mut wave_r);
            app.motion.tick(dt, &wave_l, &wave_r);

            let cur_wpm = app.motion.active_wpm();
            if cur_wpm != app.last_isleit_wpm
                && (cur_wpm.is_none()
                    || app.last_isleit_wpm_push.elapsed() >= Duration::from_millis(1200))
            {
                app.last_isleit_wpm = cur_wpm;
                app.last_isleit_wpm_push = now;
                app.push_isleit(None, cur_wpm.is_none());
            }

            // Smooth window size morph when switching keyboard layouts
            if app.resizing_window.is_none()
                && ((app.motion.win_anim_w.value - app.ui.win_w).abs() > 0.35
                    || (app.motion.win_anim_h.value - app.ui.win_h).abs() > 0.35)
            {
                let nw = app.motion.win_anim_w.value;
                let nh = app.motion.win_anim_h.value;
                app.ui.set_layout_and_size(app.ui.layout, nw, nh);
                app.sync_settings_pills(false);
                unsafe {
                    let scale = dpi_scale(hwnd.0 as isize);
                    let mut rect = RECT::default();
                    if GetWindowRect(hwnd, &mut rect).is_ok() {
                        let cx = (rect.left + rect.right) / 2;
                        let cy = (rect.top + rect.bottom) / 2;
                        let pw = (nw * scale).round() as i32;
                        let ph = (nh * scale).round() as i32;
                        let _ = SetWindowPos(hwnd, None, cx - pw / 2, cy - ph / 2, pw, ph, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                }
            }

            unsafe {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool() {
                    let s = dpi_scale(hwnd.0 as isize);
                    app.ui.hover_x = pt.x as f32 / s;
                    app.ui.hover_y = pt.y as f32 / s;
                }
            }

            should_quit = app.quit;
            // SAFETY: only reads the state of a window this thread owns.
            is_visible = app.visible && !unsafe { IsIconic(hwnd) }.as_bool();
            dark_mode = app.settings.read().dark_mode;
            glass = app.motion.glass() > 0.0;
            animating = app.motion.active || app.engine.is_demo_playing();
        });

        if should_quit {
            break;
        }
        if display.is_none() && last_display_try.elapsed() >= Duration::from_secs(1) {
            last_display_try = now;
            display = Display::new(hwnd).inspect_err(|e| log::warn!("graphics are still unavailable: {e:#}")).ok();
        }
        let Some(Display { gpu, surface }) = display.as_mut() else {
            frame_time = HIDDEN_FRAME;
            continue;
        };
        if !is_visible {
            capture_guard.answer_rustyfiles(gpu);
            frame_time = HIDDEN_FRAME;
            continue;
        }

        let skip_capture = capture_guard.update(gpu, glass);
        if !skip_capture && last_capture.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(66)) {
            gpu.capture_desktop();
            last_capture = Some(now);
        }
        let opts = GlassOptions { enabled: glass, dark: dark_mode, scale: dpi_scale(hwnd.0 as isize), radius: WIN_RADIUS };
        let drawn = with_app(|app| {
            let snap = app.settings.read().clone();
            let demo = app.engine.is_demo_playing();
            gpu.render_with_ui(surface, &opts, &look, theme::FONT_DISPLAY, |canvas| {
                app.ui.draw(canvas, &snap, &app.motion, demo);
            })
        });
        if let Some(Err(e)) = drawn {
            log::warn!("graphics device lost, recreating it: {e:#}");
            display = None;
            last_display_try = now;
        }
        frame_time = if animating { ACTIVE_FRAME } else { IDLE_FRAME };
    }

    MAIN_HWND.store(0, Ordering::Relaxed);
    remove_tray_icon();
    with_app(|app| {
        if app.save_due.is_some() {
            app.save_settings();
        }
        app.engine.shutdown();
    });
    hc_audio::isleit::remove_widget();
}
}
