//! Windows System Tray icon (`Shell_NotifyIconW`) with quick-switch pack submenu,
//! pause/resume, Start with Windows toggle, and quit.

#![allow(unsafe_op_in_unsafe_fn)]

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use crossbeam_channel::Sender;
use parking_lot::RwLock;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetMessageW, IDI_APPLICATION, LoadIconW, MF_CHECKED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MSG, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TrackPopupMenu, TranslateMessage, WM_APP, WM_COMMAND, WM_DESTROY,
    WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};
use windows_core::{PCWSTR, w};

use crate::pack::PackEntry;

#[derive(Clone, Debug)]
pub struct TraySnapshot {
    pub pack_id: String,
    pub enabled: bool,
    pub launch_at_startup: bool,
    pub packs: Vec<PackEntry>,
}

#[derive(Clone, Debug)]
pub enum TrayAction {
    Show,
    ToggleEnabled,
    SelectPack(String),
    ToggleStartup,
    Support,
    Quit,
}

const WM_TRAY_ICON: u32 = WM_APP + 51;
const TRAY_ICON_ID: u32 = 1;
const CMD_SHOW: usize = 2001;
const CMD_TOGGLE: usize = 2002;
const CMD_STARTUP: usize = 2003;
const CMD_QUIT: usize = 2004;
const CMD_SUPPORT: usize = 2005;
const CMD_PACK_BASE: usize = 3000;

static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
/// Broadcast by Explorer when it (re)starts, which clears every tray icon.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static TRAY_TX: OnceLock<Sender<TrayAction>> = OnceLock::new();
static TRAY_SNAP: OnceLock<Arc<RwLock<TraySnapshot>>> = OnceLock::new();

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn emit(act: TrayAction) {
    if let Some(tx) = TRAY_TX.get() {
        let _ = tx.send(act);
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Relaxed) {
        add_icon(hwnd);
        return LRESULT(0);
    }
    match msg {
        WM_TRAY_ICON => {
            let ev = (lp.0 as u32) & 0xFFFF;
            if ev == WM_LBUTTONUP {
                emit(TrayAction::Show);
            } else if ev == WM_RBUTTONUP {
                show_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wp.0 & 0xFFFF;
            match cmd {
                CMD_SHOW => emit(TrayAction::Show),
                CMD_TOGGLE => emit(TrayAction::ToggleEnabled),
                CMD_STARTUP => emit(TrayAction::ToggleStartup),
                CMD_SUPPORT => emit(TrayAction::Support),
                CMD_QUIT => {
                    emit(TrayAction::Quit);
                    PostQuitMessage(0);
                }
                c if c >= CMD_PACK_BASE => {
                    let idx = c - CMD_PACK_BASE;
                    if let Some(snap) = TRAY_SNAP.get() {
                        let s = snap.read();
                        if let Some(p) = s.packs.get(idx) {
                            emit(TrayAction::SelectPack(p.id.clone()));
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn show_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let snap = TRAY_SNAP.get().map(|s| s.read().clone());

    let add = |target, flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS, id: usize, label: &str| {
        let w = to_wide(label);
        let _ = AppendMenuW(target, flags, id, PCWSTR(w.as_ptr()));
    };

    add(menu, MF_STRING, CMD_SHOW, "Show CLACKit");
    let pause_lbl = if snap.as_ref().map(|s| s.enabled).unwrap_or(true) {
        "Pause"
    } else {
        "Resume"
    };
    add(menu, MF_STRING, CMD_TOGGLE, pause_lbl);

    if let Some(ref s) = snap
        && let Ok(sub) = CreatePopupMenu()
    {
        for (i, p) in s.packs.iter().enumerate() {
            let mut flags = MF_STRING;
            if p.id == s.pack_id {
                flags |= MF_CHECKED;
            }
            add(sub, flags, CMD_PACK_BASE + i, &p.name);
        }
        let sub_lbl = to_wide("Switches");
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(sub_lbl.as_ptr()));
    }

    let mut st_flags = MF_STRING;
    if snap.as_ref().map(|s| s.launch_at_startup).unwrap_or(false) {
        st_flags |= MF_CHECKED;
    }
    add(menu, st_flags, CMD_STARTUP, "Start with Windows");
    add(menu, MF_STRING, CMD_SUPPORT, "Buy Me a Coffee");

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(menu, MF_STRING, CMD_QUIT, "Quit");

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, Some(0), hwnd, None);
    let _ = DestroyMenu(menu);
}

unsafe fn add_icon(hwnd: HWND) {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let icon = LoadIconW(Some(hinst.into()), PCWSTR(std::ptr::without_provenance(1)))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default();
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: icon,
        ..Default::default()
    };
    for (dst, src) in nid.szTip.iter_mut().zip("CLACKit".encode_utf16()) {
        *dst = src;
    }
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

/// Removes the tray icon right away. Otherwise it lingers after exit until the mouse passes over it.
pub fn remove_tray_icon() {
    let hwnd = TRAY_HWND.swap(0, Ordering::Relaxed);
    if hwnd != 0 {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(hwnd as *mut _),
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        // SAFETY: `nid` is fully initialized and only identifies the icon to delete.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
    }
}

pub fn start_tray(tx: Sender<TrayAction>, snap: Arc<RwLock<TraySnapshot>>) {
    let _ = TRAY_TX.set(tx);
    let _ = TRAY_SNAP.set(snap);
    let _ = std::thread::Builder::new()
        .name("hc-tray".into())
        .spawn(|| unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name = to_wide("CLACKitTrayClass");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassW(&wc);

            let Ok(hwnd) = CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(class_name.as_ptr()),
                Default::default(),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                return;
            };

            TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
            TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
            add_icon(hwnd);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            remove_tray_icon();
        });
}
