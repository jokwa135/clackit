//! Win32 window helpers: monitor and DPI queries, and hiding the window from screen capture.
//!
//! The glass is made from a capture of the desktop. Unless the window is left out of that capture
//! it blurs its own last frame instead of what is behind it. Screenshots should still show it, so
//! [`CaptureGuard`] lifts the exclusion while one is being taken.

use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, INFINITE, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, ResetEvent, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, SetPropW, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
    WDA_NONE,
};
use windows_core::{PCWSTR, PWSTR, w};

use crate::gpu::GpuRenderer;

/// How long the window stays visible to capture after the last sign of a screenshot.
const REVEAL_HOLD_MS: u64 = 900;

static GUARDED_WINDOW: AtomicIsize = AtomicIsize::new(0);
static REVEAL_UNTIL: AtomicU64 = AtomicU64::new(0);

fn hwnd_of(h: isize) -> HWND {
    HWND(h as *mut _)
}

fn tick_ms() -> u64 {
    // SAFETY: no preconditions.
    unsafe { GetTickCount64() }
}

/// Call when a screenshot shortcut is pressed, before Windows handles it.
pub fn reveal_for_screenshot() {
    let hwnd = GUARDED_WINDOW.load(Ordering::Relaxed);
    if hwnd != 0 && REVEAL_UNTIL.swap(tick_ms() + REVEAL_HOLD_MS, Ordering::Relaxed) < tick_ms() {
        set_exclude_from_capture(hwnd, false);
        dwm_flush_twice();
    }
}

/// Keeps the window out of the glass's own desktop capture, except during screenshots. With the
/// glass off, the window is an ordinary one that anything may capture.
pub struct CaptureGuard {
    hwnd: isize,
    glass: bool,
    revealed: bool,
    last_tool_check: Option<Instant>,
    handshake: Option<AffinityReveal>,
}

impl CaptureGuard {
    /// `on_wake` runs on another thread when RustyFiles wants to take a snip.
    pub fn new(hwnd: isize, on_wake: impl Fn() + Send + 'static) -> Self {
        mark_glass_window(hwnd);
        Self {
            hwnd,
            glass: false,
            revealed: false,
            last_tool_check: None,
            handshake: AffinityReveal::start(on_wake),
        }
    }

    /// Call once per frame. Returns `true` while the desktop must not be captured.
    pub fn update(&mut self, gpu: &mut GpuRenderer, glass: bool) -> bool {
        if glass != self.glass {
            self.glass = glass;
            self.revealed = false;
            GUARDED_WINDOW.store(if glass { self.hwnd } else { 0 }, Ordering::Relaxed);
            set_exclude_from_capture(self.hwnd, glass);
            dwm_flush_twice();
            gpu.release_desktop();
        }
        self.answer_rustyfiles(gpu);
        if !glass {
            return true;
        }

        // Looking at the foreground process is too slow for every frame
        if self.last_tool_check.is_none_or(|t| t.elapsed() >= Duration::from_millis(100)) {
            self.last_tool_check = Some(Instant::now());
            if is_screenshot_tool_active() {
                REVEAL_UNTIL.store(tick_ms() + REVEAL_HOLD_MS, Ordering::Relaxed);
            }
        }
        let want = tick_ms() < REVEAL_UNTIL.load(Ordering::Relaxed);
        if want != self.revealed {
            self.revealed = want;
            set_exclude_from_capture(self.hwnd, !want);
            if !want {
                dwm_flush_twice();
                gpu.reset_duplication();
            }
        }
        want
    }

    /// RustyFiles' own screen snip asks glass windows to show themselves and waits for the answer.
    /// Also needed while the window is hidden, or the snip waits for nothing.
    pub fn answer_rustyfiles(&self, gpu: &mut GpuRenderer) {
        let Some(rev) = self.handshake.as_ref().filter(|r| r.is_requested()) else {
            return;
        };
        set_exclude_from_capture(self.hwnd, false);
        rev.set_acknowledged(true);
        let started = Instant::now();
        while rev.is_requested() {
            if started.elapsed() >= Duration::from_millis(1500) {
                log::warn!("RustyFiles snip timed out");
                rev.force_clear_request();
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        rev.set_acknowledged(false);
        if self.glass && !self.revealed {
            set_exclude_from_capture(self.hwnd, true);
            dwm_flush_twice();
            gpu.reset_duplication();
        }
        rev.notify_resumed();
    }
}

/// Setting `CLACKIT_REVEAL` keeps the window visible in screen recordings.
fn set_exclude_from_capture(hwnd: isize, exclude: bool) {
    if exclude && std::env::var_os("CLACKIT_REVEAL").is_some() {
        return;
    }
    unsafe {
        let h = hwnd_of(hwnd);
        // Clear first so Windows 10 refreshes the setting cleanly after a reveal
        let _ = SetWindowDisplayAffinity(h, WDA_NONE);
        if exclude {
            let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
        }
    }
}

/// Tags the window so that RustyFiles' screen snip finds this process.
fn mark_glass_window(hwnd: isize) {
    unsafe {
        let pid = GetCurrentProcessId();
        let _ = SetPropW(hwnd_of(hwnd), w!("rustyfiles.glass.v1"), Some(HANDLE(pid as usize as *mut _)));
    }
}

/// Waits for two DWM composition passes so display-affinity changes settle before DXGI resumes.
fn dwm_flush_twice() {
    unsafe {
        let _ = DwmFlush();
        let _ = DwmFlush();
    }
}

/// Cross-process freeze-and-reveal handshake matching Rustyfiles (`Local\rustyfiles.glass.reveal.v1`
/// and `Local\rustyfiles.glass.revealed.v1.<pid>`).
struct AffinityReveal {
    reveal: isize,
    ack: isize,
    stop: isize,
    resumed: isize,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl AffinityReveal {
    fn start(on_wake: impl Fn() + Send + 'static) -> Option<Self> {
        let wide_z = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let pid = unsafe { GetCurrentProcessId() };
        let reveal_name = wide_z("Local\\rustyfiles.glass.reveal.v1");
        let ack_name = wide_z(&format!("Local\\rustyfiles.glass.revealed.v1.{pid}"));

        let reveal = unsafe { CreateEventW(None, true, false, PCWSTR(reveal_name.as_ptr())) }.ok()?.0 as isize;
        let ack = match unsafe { CreateEventW(None, true, false, PCWSTR(ack_name.as_ptr())) } {
            Ok(h) => h.0 as isize,
            Err(_) => {
                unsafe { let _ = CloseHandle(HANDLE(reveal as *mut _)); }
                return None;
            }
        };
        let stop = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
            Ok(h) => h.0 as isize,
            Err(_) => {
                unsafe {
                    let _ = CloseHandle(HANDLE(ack as *mut _));
                    let _ = CloseHandle(HANDLE(reveal as *mut _));
                }
                return None;
            }
        };
        let resumed = match unsafe { CreateEventW(None, false, false, PCWSTR::null()) } {
            Ok(h) => h.0 as isize,
            Err(_) => {
                unsafe {
                    let _ = CloseHandle(HANDLE(stop as *mut _));
                    let _ = CloseHandle(HANDLE(ack as *mut _));
                    let _ = CloseHandle(HANDLE(reveal as *mut _));
                }
                return None;
            }
        };

        let watcher = std::thread::Builder::new()
            .name("hc-glass-reveal".into())
            .spawn(move || {
                let wait_req = [HANDLE(stop as *mut _), HANDLE(reveal as *mut _)];
                let wait_resume = [HANDLE(stop as *mut _), HANDLE(resumed as *mut _)];
                loop {
                    let r = unsafe { WaitForMultipleObjects(&wait_req, false, INFINITE) };
                    if r == WAIT_OBJECT_0 || r.0 != WAIT_OBJECT_0.0 + 1 {
                        break;
                    }
                    on_wake();
                    let done = unsafe { WaitForMultipleObjects(&wait_resume, false, 2000) };
                    if done == WAIT_OBJECT_0 {
                        break;
                    }
                    if unsafe { WaitForSingleObject(HANDLE(reveal as *mut _), 0) } == WAIT_OBJECT_0 {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            })
            .ok()?;

        Some(Self { reveal, ack, stop, resumed, watcher: Some(watcher) })
    }

    fn is_requested(&self) -> bool {
        unsafe { WaitForSingleObject(HANDLE(self.reveal as *mut _), 0) == WAIT_OBJECT_0 }
    }

    fn set_acknowledged(&self, on: bool) {
        unsafe {
            let h = HANDLE(self.ack as *mut _);
            let _ = if on { SetEvent(h) } else { ResetEvent(h) };
        }
    }

    fn force_clear_request(&self) {
        unsafe {
            let _ = ResetEvent(HANDLE(self.reveal as *mut _));
        }
    }

    fn notify_resumed(&self) {
        unsafe {
            let _ = SetEvent(HANDLE(self.resumed as *mut _));
        }
    }
}

impl Drop for AffinityReveal {
    fn drop(&mut self) {
        unsafe {
            let _ = SetEvent(HANDLE(self.stop as *mut _));
        }
        if let Some(w) = self.watcher.take() {
            let _ = w.join();
        }
        unsafe {
            let _ = ResetEvent(HANDLE(self.ack as *mut _));
            let _ = CloseHandle(HANDLE(self.resumed as *mut _));
            let _ = CloseHandle(HANDLE(self.stop as *mut _));
            let _ = CloseHandle(HANDLE(self.ack as *mut _));
            let _ = CloseHandle(HANDLE(self.reveal as *mut _));
        }
    }
}

fn is_snip_exe(exe: &str) -> bool {
    matches!(
        exe.to_ascii_lowercase().as_str(),
        "snippingtool.exe"
            | "screensketch.exe"
            | "screenclippinghost.exe"
            | "sharex.exe"
            | "greenshot.exe"
            | "lightshot.exe"
            | "snipaste.exe"
            | "flameshot.exe"
    )
}

fn is_snip_class(cls: &str) -> bool {
    matches!(
        cls.to_ascii_lowercase().as_str(),
        "microsoft-windows-snippertoolbar"
            | "microsoft-windows-tablet-snippertoolbar"
            | "microsoft-windows-snippercaptureform"
            | "microsoft-windows-tablet-snippercaptureform"
            | "microsoft-windows-snippereditor"
            | "microsoft-windows-tablet-snippereditor"
            | "screenclippinghost"
    )
}

fn hwnd_basename(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    unsafe {
        if GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0 || pid == 0 {
            return None;
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(proc);
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        Some(full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string())
    }
}

fn is_visible_class(class: PCWSTR) -> bool {
    unsafe {
        match FindWindowW(class, PCWSTR::null()) {
            Ok(h) if !h.is_invalid() => IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool(),
            _ => false,
        }
    }
}

/// Detects open screenshot tools (Snipping Tool, ShareX, Greenshot, Lightshot, Snipaste, Flameshot).
fn is_screenshot_tool_active() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_invalid() {
            let mut cbuf = [0u16; 128];
            let n = GetClassNameW(fg, &mut cbuf);
            if n > 0 && is_snip_class(&String::from_utf16_lossy(&cbuf[..n as usize])) {
                return true;
            }
            if let Some(exe) = hwnd_basename(fg) {
                if is_snip_exe(&exe) {
                    return true;
                }
                if exe.eq_ignore_ascii_case("ApplicationFrameHost.exe")
                    && let Ok(child) = FindWindowExW(Some(fg), None, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null())
                    && !child.is_invalid()
                    && hwnd_basename(child).is_some_and(|c| is_snip_exe(&c))
                {
                    return true;
                }
            }
        }
        is_visible_class(w!("Microsoft-Windows-SnipperToolbar"))
            || is_visible_class(w!("Microsoft-Windows-Tablet-SnipperToolbar"))
            || is_visible_class(w!("Microsoft-Windows-SnipperCaptureForm"))
            || is_visible_class(w!("Microsoft-Windows-Tablet-SnipperCaptureForm"))
            || is_visible_class(w!("ScreenClippingHost"))
    }
}

/// Returns the primary monitor bounds `(left, top, width, height)` in physical pixels.
pub fn primary_monitor_rect() -> (i32, i32, i32, i32) {
    unsafe {
        let mon = MonitorFromWindow(HWND::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            let r: RECT = info.rcMonitor;
            return (r.left, r.top, r.right - r.left, r.bottom - r.top);
        }
    }
    (0, 0, 1920, 1080)
}

/// Returns DPI scale factor (e.g. 1.0, 1.25, 1.5, 2.0) for the given window.
pub fn dpi_scale(hwnd: isize) -> f32 {
    if hwnd == 0 {
        return 1.0;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd_of(hwnd)) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}
