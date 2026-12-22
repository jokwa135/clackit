//! Frameless floating/notch island Win32 window helpers.
//! Keeps the island always-on-top, excluded from taskbar/Alt-Tab, and non-activating
//! on mouse click so clicking or dragging never steals focus from games or active apps.

use std::sync::Mutex;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_EXCLUDED_FROM_PEEK,
    DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow, RGN_OR, SetWindowRgn,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, INFINITE, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, ResetEvent, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, FindWindowExW, FindWindowW, GWL_EXSTYLE, GWLP_WNDPROC,
    GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, HWND_TOPMOST,
    IsIconic, IsWindowVisible, RemovePropW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetPropW,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE,
    WDA_NONE, WM_MOUSEACTIVATE, WM_NCCALCSIZE, WM_NCDESTROY, WNDPROC, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use windows_core::{PCWSTR, PWSTR, w};

const MA_NOACTIVATE: isize = 3;

static PREV_PROCS: Mutex<Vec<(isize, isize)>> = Mutex::new(Vec::new());

fn hwnd_of(h: isize) -> HWND {
    HWND(h as *mut _)
}

/// Computes the extended window style for an island window.
pub fn island_ex_style(ex: u32) -> u32 {
    (ex | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) & !WS_EX_APPWINDOW.0
}

unsafe extern "system" fn island_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE);
    }
    if msg == WM_NCCALCSIZE {
        return LRESULT(0);
    }
    let key = hwnd.0 as isize;
    let prev = {
        let mut guard = PREV_PROCS.lock().unwrap_or_else(|p| p.into_inner());
        let found = guard.iter().find(|(h, _)| *h == key).map(|(_, p)| *p);
        if msg == WM_NCDESTROY {
            guard.retain(|(h, _)| *h != key);
        }
        found
    };
    match prev {
        Some(p) => unsafe {
            let proc_fn: WNDPROC = std::mem::transmute(p);
            CallWindowProcW(proc_fn, hwnd, msg, wp, lp)
        },
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Converts a GPUI window HWND into a frameless, non-activating, topmost island.
pub fn make_island(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let h = hwnd_of(hwnd);
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(h, GWL_EXSTYLE, island_ex_style(ex) as isize);

        // Disable DWM border, rounding, and Aero Peek so HyperGlass owns the silhouette
        let ncrp = DWMNCRP_DISABLED.0 as u32;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_NCRENDERING_POLICY,
            &ncrp as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let corner = DWMWCP_DONOTROUND.0 as u32;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_BORDER_COLOR,
            &border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let peek: i32 = 1;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_EXCLUDED_FROM_PEEK,
            &peek as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        // Install non-activating, frameless WndProc once
        let already = PREV_PROCS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|(k, _)| *k == hwnd);
        if !already {
            let old = SetWindowLongPtrW(h, GWLP_WNDPROC, island_wnd_proc as *const () as isize);
            if old != 0 {
                PREV_PROCS
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push((hwnd, old));
            }
        }

        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
        );
    }
}

/// Moves and resizes the island window without activating it.
pub fn set_island_rect(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd_of(hwnd),
            Some(HWND_TOPMOST),
            x,
            y,
            w.max(1),
            h.max(1),
            SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}

/// Shows or hides the island window without stealing keyboard focus.
pub fn set_visible(hwnd: isize, visible: bool) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = ShowWindow(hwnd_of(hwnd), if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
}

/// Clips the window's hit-test region to the visible pill/notch silhouette so every pixel
/// outside passes mouse clicks straight through to underlying windows in other processes.
pub fn set_hit_region(hwnd: isize, x: i32, y: i32, w: i32, h: i32, radius_px: i32, is_notch: bool) {
    if hwnd == 0 || w <= 0 || h <= 0 {
        clear_hit_region(hwnd);
        return;
    }
    unsafe {
        let d = (radius_px * 2).min(w).min(h).max(2);
        let rgn = CreateRoundRectRgn(x, y, x + w + 1, y + h + 1, d, d);
        if !rgn.is_invalid() {
            if is_notch && h > 4 {
                let top_rgn = CreateRectRgn(x, y, x + w + 1, y + (h / 2) + 1);
                if !top_rgn.is_invalid() {
                    let _ = CombineRgn(Some(rgn), Some(rgn), Some(top_rgn), RGN_OR);
                    let _ = DeleteObject(top_rgn.into());
                }
            }
            let _ = SetWindowRgn(hwnd_of(hwnd), Some(rgn), false);
        }
    }
}

/// Sets an empty 0x0 window region when tucked so zero pixels can intercept desktop clicks.
pub fn clear_hit_region(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let rgn = CreateRectRgn(0, 0, 0, 0);
        if !rgn.is_invalid() {
            let _ = SetWindowRgn(hwnd_of(hwnd), Some(rgn), false);
        }
    }
}

/// Excludes or includes this window from screen capture (used by DXGI capture mode).
pub fn set_exclude_from_capture(hwnd: isize, exclude: bool) {
    if hwnd == 0 {
        return;
    }
    if exclude && std::env::var_os("HYPERISLE_REVEAL").is_some() {
        return;
    }
    unsafe {
        let h = hwnd_of(hwnd);
        if exclude {
            // Clear first so Windows 10 DWM always refreshes affinity cleanly after reveal transitions
            let _ = SetWindowDisplayAffinity(h, WDA_NONE);
        }
        let flag = if exclude { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
        let _ = SetWindowDisplayAffinity(h, flag);
    }
}

/// Marks or unmarks this window with the shared `rustyfiles.glass.v1` Win32 property so
/// Rustyfiles' cross-process screen snip discovers this process and runs the freeze-and-reveal handshake.
pub fn mark_glass_window(hwnd: isize, on: bool) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let h = hwnd_of(hwnd);
        let mut pid = 0u32;
        if GetWindowThreadProcessId(h, Some(&mut pid)) == 0 || pid != GetCurrentProcessId() {
            return;
        }
        if on {
            let _ = SetPropW(h, w!("rustyfiles.glass.v1"), Some(HANDLE(pid as usize as *mut _)));
        } else {
            let _ = RemovePropW(h, w!("rustyfiles.glass.v1"));
        }
    }
}

/// Waits for two DWM composition passes so display-affinity changes settle before DXGI resumes.
pub fn dwm_flush_twice() {
    unsafe {
        let _ = DwmFlush();
        let _ = DwmFlush();
    }
}

/// Cross-process freeze-and-reveal handshake matching Rustyfiles (`Local\rustyfiles.glass.reveal.v1`
/// and `Local\rustyfiles.glass.revealed.v1.<pid>`).
pub struct AffinityReveal {
    reveal: isize,
    ack: isize,
    stop: isize,
    resumed: isize,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl AffinityReveal {
    pub fn start(on_wake: impl Fn() + Send + 'static) -> Option<Self> {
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
            .name("hi-glass-reveal".into())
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

    pub fn is_requested(&self) -> bool {
        unsafe { WaitForSingleObject(HANDLE(self.reveal as *mut _), 0) == WAIT_OBJECT_0 }
    }

    pub fn set_acknowledged(&self, on: bool) {
        unsafe {
            let h = HANDLE(self.ack as *mut _);
            let _ = if on { SetEvent(h) } else { ResetEvent(h) };
        }
    }

    pub fn force_clear_request(&self) {
        unsafe {
            let _ = ResetEvent(HANDLE(self.reveal as *mut _));
        }
    }

    pub fn notify_resumed(&self) {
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

/// Detects active Windows screenshot tools (Snipping Tool, Win+Shift+S ScreenClippingHost,
/// PrintScreen key, ShareX, Greenshot, Lightshot, Snipaste, Flameshot) so HyperGlass can
/// freeze on its last presented frame and temporarily lift `WDA_EXCLUDEFROMCAPTURE`.
pub fn is_screenshot_tool_active() -> bool {
    unsafe {
        // VK_SNAPSHOT (PrintScreen) pressed or toggled since last check
        if (GetAsyncKeyState(0x2C) as u16 & 0x8001) != 0 {
            return true;
        }
        // Win+Shift+S hotkey chord: reveal immediately before ScreenClippingHost grabs the desktop
        let win_down = (GetAsyncKeyState(0x5B) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(0x5C) as u16 & 0x8000) != 0;
        let shift_down = (GetAsyncKeyState(0x10) as u16 & 0x8000) != 0;
        let s_down = (GetAsyncKeyState(0x53) as u16 & 0x8001) != 0;
        if win_down && shift_down && s_down {
            return true;
        }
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

/// Re-asserts topmost Z-order without moving or activating.
pub fn ensure_topmost(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd_of(hwnd),
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOZORDER,
        );
    }
}

/// Returns the primary monitor bounds `(left, top, width, height)` in physical pixels.
pub fn primary_monitor_rect() -> (i32, i32, i32, i32) {
    unsafe {
        let mon = MonitorFromWindow(HWND(std::ptr::null_mut()), MONITOR_DEFAULTTOPRIMARY);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_ex_style_sets_tool_and_noactivate_and_clears_appwindow() {
        let styled = island_ex_style(WS_EX_APPWINDOW.0);
        assert_ne!(styled & WS_EX_TOOLWINDOW.0, 0);
        assert_ne!(styled & WS_EX_NOACTIVATE.0, 0);
        assert_eq!(styled & WS_EX_APPWINDOW.0, 0);
    }
}
