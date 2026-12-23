//! CLACKit — Native Direct3D 11 + Direct2D + DirectComposition HyperGlass
//! mechanical keyboard acoustic synthesizer for Windows and RustyFiles add-on.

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
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use hc_audio::custom::{all_pack_entries, import_single_sound};
use hc_audio::hook::{HookEvent, start_keyboard_hook, start_mouse_hook};
use hc_audio::ipc::{IpcCommand, RpcInfo, start_rpc_server};
use hc_audio::mixer::{AudioEngine, WAVE_SLOTS};
use hc_audio::pack::{PACKS, PackEntry, SwitchCategory, load_pack};
use hc_audio::settings::{
    BoardMod, KeyboardLayout, MouseClickMode, Settings, custom_packs_dir, default_data_dir,
    is_launch_at_startup, set_launch_at_startup,
};
use hc_audio::tray::{TrayAction, TraySnapshot, start_tray};
use hc_glass::d2d::Color;
use hc_glass::gpu::GpuRenderer;
use hc_glass::{GlassOptions, LookParams, island_win};
use parking_lot::RwLock;
use serde_json::json;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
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
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetWindowRect, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_SIZENESW, IDC_SIZENS,
    IDC_SIZENWSE, IDC_SIZEWE, LoadCursorW, LoadIconW, MSG, PM_REMOVE, PeekMessageW,
    PostQuitMessage, RegisterClassW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetCursor, SetForegroundWindow, SetWindowPos,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_SETCURSOR, WM_SETICON, WNDCLASSW,
    WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
};
use windows_core::{PCWSTR, PWSTR, w};

use crate::motion::MotionState;
use crate::ui::{ClackUi, FilterTab, HitTarget, ResizeEdge, SliderId, WIN_RADIUS};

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
    events_tx: Sender<AppEvent>,
    events_rx: Receiver<AppEvent>,
    ui: ClackUi,
    motion: MotionState,
    dragging_window: Option<(i32, i32, i32, i32)>,
    resizing_window: Option<ResizeDrag>,
    dragging_knob: Option<(SliderId, f32, f32, f32)>,
    pressed_key: Option<(&'static str, f32, f32)>,
    import_busy: bool,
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
        "method": "clackit.show",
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
        self.sync_tray_snap();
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

    fn push_isleit(&self, toast: Option<String>) {
        let s = self.settings.read();
        let meta = self.ui.find_pack(&s.pack_id);
        let name: &'static str = PACKS
            .iter()
            .find(|p| p.id == s.pack_id)
            .map(|p| p.name)
            .unwrap_or("Custom");
        let cat: &'static str = meta.map(|m| m.category.label()).unwrap_or("Custom");
        let rgba = meta.map(|m| m.stem_rgba).unwrap_or(0x38BDF8FF);
        hc_audio::isleit::push_state(name, cat, s.enabled, s.volume, rgba, toast);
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
        self.push_isleit(Some(msg));
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.settings.write().enabled = enabled;
        self.engine.set_enabled(enabled);
        self.motion.set_power(enabled);
        self.save_settings();
        self.push_isleit(None);
    }

    fn select_pack(&mut self, id: &str, audition: bool) {
        if self.engine.set_pack(id).is_ok() {
            self.settings.write().pack_id = id.to_string();
            self.save_settings();
            if let Some(meta) = self.ui.find_pack(id).cloned() {
                self.motion.set_stem_target(Color::from_rgba_u32(meta.stem_rgba));
                self.push_isleit(Some(meta.name));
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

    fn cycle_stabilizer_pack(&mut self, delta: i32) {
        let cur = self.settings.read().stabilizer_pack.clone();
        let next = match cur {
            None => {
                if delta < 0 {
                    self.ui.packs.last().map(|p| p.id.clone())
                } else {
                    self.ui.packs.first().map(|p| p.id.clone())
                }
            }
            Some(ref id) => {
                let idx = self.ui.packs.iter().position(|p| &p.id == id);
                match idx {
                    None => None,
                    Some(i) => {
                        let ni = i as isize + if delta > 0 { 1 } else { -1 };
                        if ni < 0 || ni >= self.ui.packs.len() as isize {
                            None
                        } else {
                            Some(self.ui.packs[ni as usize].id.clone())
                        }
                    }
                }
            }
        };
        self.set_stabilizer_pack(next);
    }

    fn set_stabilizer_pack(&mut self, next: Option<String>) {
        if self.engine.set_stabilizer_pack(next.as_deref()).is_ok() {
            self.settings.write().stabilizer_pack = next;
            self.save_settings();
            self.motion.on_key("Space", true, Some((0.5, 0.86)));
            self.engine.trigger_internal("Space", true);
            let tx = self.events_tx.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                let _ = tx.send(AppEvent::DemoKey { code: "Space", down: false });
            });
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
        let s = self.settings.read();
        let li = KeyboardLayout::ALL.iter().position(|&l| l == s.layout).unwrap_or(0);
        let mi = BoardMod::ALL.iter().position(|&m| m == s.board_mod).unwrap_or(0);
        let mci = MouseClickMode::ALL.iter().position(|&m| m == s.mouse_clicks).unwrap_or(0);
        let (lx, _, lw, _) = self.ui.layout_seg_rect(li);
        let (mx, _, mw, _) = self.ui.mod_seg_rect(mi);
        let (mcx, _, mcw, _) = self.ui.mouse_seg_rect(mci);
        if snap {
            self.motion.layout_pill_x.snap(lx);
            self.motion.layout_pill_w.snap(lw);
            self.motion.mod_pill_x.snap(mx);
            self.motion.mod_pill_w.snap(mw);
            self.motion.mouse_pill_x.snap(mcx);
            self.motion.mouse_pill_w.snap(mcw);
        } else {
            self.motion.layout_pill_x.set(lx);
            self.motion.layout_pill_w.set(lw);
            self.motion.mod_pill_x.set(mx);
            self.motion.mod_pill_w.set(mw);
            self.motion.mouse_pill_x.set(mcx);
            self.motion.mouse_pill_w.set(mcw);
        }
    }

    fn set_board_mod(&mut self, m: BoardMod) {
        self.settings.write().board_mod = m;
        self.engine.set_board_mod(m);
        self.sync_settings_pills(false);
        self.save_settings();
        self.motion.on_key("KeyJ", true, self.ui.key_plate_pos("KeyJ"));
        self.engine.trigger_internal("KeyJ", true);
        let tx = self.events_tx.clone();
        let eng = self.engine.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(65));
            let _ = tx.send(AppEvent::DemoKey { code: "KeyJ", down: false });
            std::thread::sleep(Duration::from_millis(55));
            eng.trigger_internal("Space", true);
            let _ = tx.send(AppEvent::DemoKey { code: "Space", down: true });
            std::thread::sleep(Duration::from_millis(75));
            eng.trigger_internal("Space", false);
            let _ = tx.send(AppEvent::DemoKey { code: "Space", down: false });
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
        if set_launch_at_startup(next).is_ok() {
            self.settings.write().launch_at_startup = next;
            self.save_settings();
        }
    }

    fn open_single_sound_picker(&mut self) {
        if self.import_busy {
            return;
        }
        self.import_busy = true;
        let data_dir = self.data_dir.clone();
        let tx = self.events_tx.clone();
        let owner = self.hwnd;
        std::thread::spawn(move || {
            if let Some(path) = pick_audio_file_dialog(owner) {
                match import_single_sound(&path, &data_dir) {
                    Ok(entry) => {
                        let _ = tx.send(AppEvent::CustomImported(entry));
                    }
                    Err(e) => {
                        log::error!("Custom sound import failed: {e:#}");
                    }
                }
            }
            with_app_clear_busy();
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

static IMPORT_BUSY_FLAG: AtomicBool = AtomicBool::new(false);

fn with_app_clear_busy() {
    IMPORT_BUSY_FLAG.store(false, Ordering::Relaxed);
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
    let scale = island_win::dpi_scale(hwnd.0 as isize);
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
                    HitTarget::SettingsLayout(lay) => app.set_layout(lay),
                    HitTarget::SettingsBoardMod(bm) => app.set_board_mod(bm),
                    HitTarget::SettingsStabilizer => app.cycle_stabilizer_pack(1),
                    HitTarget::SettingsMouse(mc) => app.set_mouse_mode(mc),
                    HitTarget::SettingsImportSound => {
                        if !IMPORT_BUSY_FLAG.swap(true, Ordering::Relaxed) {
                            app.import_busy = false;
                            app.open_single_sound_picker();
                        }
                    }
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
                            hc_audio::isleit::remove_widget();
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
                            app.push_isleit(None);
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
                        let scale = island_win::dpi_scale(hwnd.0 as isize);
                        let (min_w_dip, min_h_dip) = app.ui.layout.min_size();
                        let min_w = (min_w_dip * scale).round() as i32;
                        let min_h = (min_h_dip * scale).round() as i32;
                        let max_w = (1100.0 * scale).round() as i32;
                        let max_h = (760.0 * scale).round() as i32;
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
                    app.push_isleit(None);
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
                                app.push_isleit(None);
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
                            let item_y = next as f32 * 30.0;
                            if item_y < app.ui.dropdown_scroll {
                                app.ui.dropdown_scroll = item_y;
                            } else if item_y + 30.0 > app.ui.dropdown_scroll + list_h {
                                app.ui.dropdown_scroll = item_y + 30.0 - list_h;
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

fn create_glass_window(init_w: f32, init_h: f32) -> anyhow::Result<HWND> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(None)?;
        let cls = w!("CLACKitGlassWindow");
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

        let exact_scale = island_win::dpi_scale(hwnd.0 as isize);
        let ew = (init_w * exact_scale).round() as i32;
        let eh = (init_h * exact_scale).round() as i32;
        let ex = mon_l + (mon_w - ew) / 2;
        let ey = mon_t + (mon_h - eh) / 2;
        let _ = SetWindowPos(hwnd, None, ex, ey, ew, eh, SWP_NOZORDER);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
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

    if try_focus_existing(&data_dir) {
        return;
    }

    let mut initial = Settings::load(&data_dir);
    initial.launch_at_startup = is_launch_at_startup();
    let settings = Arc::new(RwLock::new(initial.clone()));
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
            log::error!("Audio engine failed: {e}");
            return;
        }
    };

    let (ev_tx, ev_rx) = unbounded::<AppEvent>();

    let (hook_tx, hook_rx) = unbounded();
    start_keyboard_hook(engine.clone(), hook_tx);
    let tx_h = ev_tx.clone();
    let _ = std::thread::Builder::new().name("hc-hook-bridge".into()).spawn(move || {
        while let Ok(ev) = hook_rx.recv() {
            let _ = tx_h.send(AppEvent::Hook(ev));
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
            let _ = tx_t.send(AppEvent::Tray(act));
        }
    });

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
                "layout": s.layout.label(),
                "board_mod": s.board_mod.label(),
                "peak": eng_r.peak_level(),
                "demo_playing": eng_r.is_demo_playing(),
            })
        },
    );

    let (def_w, def_h) = initial.layout.default_size();
    let (min_w, min_h) = initial.layout.min_size();
    let init_w = initial.window_w.unwrap_or(def_w).clamp(min_w, 1100.0);
    let init_h = initial.window_h.unwrap_or(def_h).clamp(min_h, 760.0);

    let Ok(hwnd) = create_glass_window(init_w, init_h) else {
        return;
    };
    let scale = island_win::dpi_scale(hwnd.0 as isize);
    let phys_w = (init_w * scale).round() as u32;
    let phys_h = (init_h * scale).round() as u32;

    let Ok(mut gpu) = GpuRenderer::new() else {
        return;
    };
    let Ok(mut surface) = gpu.create_surface(hwnd.0 as isize, phys_w, phys_h) else {
        return;
    };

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
    let open_settings = args.iter().any(|a| a == "--settings");
    let mut ui = ClackUi::new(initial.layout, init_w, init_h, packs);
    if open_settings {
        ui.settings_open = true;
        motion.settings_open.snap(1.0);
    }
    let (tx0, _, tw0, _) = ui.tab_rect_in(0);
    motion.tab_pill_x.snap(tx0);
    motion.tab_pill_w.snap(tw0);
    motion.cb_anim[0].snap(if initial.minimize_to_tray { 1.0 } else { 0.0 });
    motion.cb_anim[1].snap(if initial.launch_at_startup { 1.0 } else { 0.0 });
    motion.cb_anim[2].snap(if initial.auto_pause_fullscreen { 1.0 } else { 0.0 });
    motion.cb_anim[3].snap(if initial.show_wpm { 1.0 } else { 0.0 });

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
            import_busy: false,
            quit: false,
            visible: true,
        });
    });

    with_app(|app| app.push_isleit(None));

    let mut look = LookParams::default();
    let mut last_frame = Instant::now();
    let mut last_capture = Instant::now() - Duration::from_secs(1);
    let mut last_fs_check = Instant::now();
    let mut wave_l = [0.0f32; WAVE_SLOTS];
    let mut wave_r = [0.0f32; WAVE_SLOTS];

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
        let mut cur_w = init_w;
        let mut cur_h = init_h;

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
                        hc_audio::isleit::remove_widget();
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

            let hover_hit = if app.ui.dropdown_open || app.ui.settings_open {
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

            // Smooth hover & press targets for buttons + checkboxes
            let hx = app.ui.hover_x;
            let hy = app.ui.hover_y;
            let ww = app.ui.win_w;
            let hh = app.ui.win_h;
            let in_r = |x: f32, y: f32, rw: f32, rh: f32| hx >= x && hx <= x + rw && hy >= y && hy <= y + rh;
            let modal = app.ui.dropdown_open || app.ui.settings_open;
            let hov_flags = [
                in_r(ww - 84.0, 7.0, 24.0, 24.0),
                in_r(ww - 58.0, 7.0, 24.0, 24.0),
                in_r(ww - 32.0, 7.0, 24.0, 24.0),
                !app.ui.settings_open && in_r(68.0, 46.0, 204.0, 44.0),
                !modal && in_r(16.0, 46.0, 44.0, 44.0),
                !modal && in_r(16.0, hh - 30.0, 82.0, 24.0),
            ];
            let prs_flags = [
                app.ui.pressed_btn == Some(HitTarget::SettingsToggle),
                app.ui.pressed_btn == Some(HitTarget::Minimize),
                app.ui.pressed_btn == Some(HitTarget::Close),
                app.ui.pressed_btn == Some(HitTarget::SwitchPicker),
                app.ui.pressed_btn == Some(HitTarget::HeroKeycap),
                app.ui.pressed_btn == Some(HitTarget::TestButton),
            ];
            for i in 0..6 {
                app.motion.btn_hover[i].set(if hov_flags[i] { 1.0 } else { 0.0 });
                app.motion.btn_press[i].set(if prs_flags[i] { 1.0 } else { 0.0 });
            }
            {
                let s = app.settings.read();
                app.motion.cb_anim[0].set(if s.minimize_to_tray { 1.0 } else { 0.0 });
                app.motion.cb_anim[1].set(if s.launch_at_startup { 1.0 } else { 0.0 });
                app.motion.cb_anim[2].set(if s.auto_pause_fullscreen { 1.0 } else { 0.0 });
                app.motion.cb_anim[3].set(if s.show_wpm { 1.0 } else { 0.0 });
            }
            app.motion.dropdown_scroll_anim.set(app.ui.dropdown_scroll);
            if app.ui.dropdown_open {
                let (dx, dy0, dw, dh_full) = app.ui.dropdown_rect();
                let list_y = dy0 + 35.0;
                let list_h = (dh_full - 39.0).max(0.0);
                if hx >= dx + 6.0 && hx <= dx + dw - 18.0 && hy >= list_y && hy <= list_y + list_h {
                    let local_y = (hy - list_y) + app.motion.dropdown_scroll_anim.value - 5.0;
                    if local_y >= 0.0 {
                        let idx = (local_y / 30.0) as usize;
                        if idx < app.ui.filtered_packs().len() {
                            app.motion.dropdown_hover_y.set(idx as f32 * 30.0);
                            app.motion.dropdown_hover_alpha.set(1.0);
                        } else {
                            app.motion.dropdown_hover_alpha.set(0.0);
                        }
                    } else {
                        app.motion.dropdown_hover_alpha.set(0.0);
                    }
                } else {
                    app.motion.dropdown_hover_alpha.set(0.0);
                }
            } else {
                app.motion.dropdown_hover_alpha.set(0.0);
            }

            app.engine.copy_wave(&mut wave_l, &mut wave_r);
            app.motion.tick(dt, &wave_l, &wave_r);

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
                    let scale = island_win::dpi_scale(hwnd.0 as isize);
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
                    let s = island_win::dpi_scale(hwnd.0 as isize);
                    app.ui.hover_x = pt.x as f32 / s;
                    app.ui.hover_y = pt.y as f32 / s;
                }
            }

            should_quit = app.quit;
            is_visible = app.visible;
            dark_mode = app.settings.read().dark_mode;
            cur_w = app.ui.win_w;
            cur_h = app.ui.win_h;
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
                shape: [0.0, 0.0, cur_w * s, cur_h * s],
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
