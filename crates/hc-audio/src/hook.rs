//! Global low-level Windows keyboard hook (`WH_KEYBOARD_LL`).
//! Maps virtual key / scan codes to standard DOM key names, filters OS auto-repeat,
//! emits key-down / key-up triggers directly to the audio engine, and handles `Alt+Shift+K`.

#![allow(unsafe_op_in_unsafe_fn)]

#[cfg(windows)]
use std::collections::HashSet;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::OnceLock;

use crossbeam_channel::Sender;
#[cfg(windows)]
use parking_lot::Mutex;
#[cfg(windows)]
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::sync::atomic::Ordering;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, MSG,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::mixer::AudioEngine;

#[derive(Clone, Copy, Debug)]
pub enum HookEvent {
    Key { code: &'static str, down: bool },
    ToggleHotkey,
}

#[cfg(windows)]
struct HookContext {
    engine: Arc<AudioEngine>,
    tx: Sender<HookEvent>,
    held: Mutex<HashSet<&'static str>>,
}

#[cfg(windows)]
static HOOK_CTX: OnceLock<HookContext> = OnceLock::new();

#[cfg(windows)]
pub fn start_keyboard_hook(engine: Arc<AudioEngine>, tx: Sender<HookEvent>) {
    let _ = HOOK_CTX.set(HookContext {
        engine,
        tx,
        held: Mutex::new(HashSet::new()),
    });

    let _ = std::thread::Builder::new()
        .name("hc-kbd-hook".into())
        .spawn(|| unsafe {
            let Ok(hook) = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(ll_keyboard_proc),
                Some(HINSTANCE::default()),
                0,
            ) else {
                log::error!("Failed to install WH_KEYBOARD_LL hook");
                return;
            };
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
        });
}

#[cfg(windows)]
unsafe extern "system" fn ll_keyboard_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0
        && let Some(ctx) = HOOK_CTX.get()
    {
        let msg = wp.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if is_down || is_up {
            let kb = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let extended = (kb.flags.0 & LLKHF_EXTENDED.0) != 0;
            if let Some(key_code) = vk_to_dom_code(kb.vkCode, extended) {
                if is_down {
                    // Check Alt+Shift+K global pause/resume toggle
                    if kb.vkCode == 0x4B {
                        let alt = (GetAsyncKeyState(0x12) as u16 & 0x8000) != 0;
                        let shift = (GetAsyncKeyState(0x10) as u16 & 0x8000) != 0;
                        if alt && shift {
                            let is_new = ctx.held.lock().insert(key_code);
                            if is_new {
                                let _ = ctx.tx.try_send(HookEvent::ToggleHotkey);
                            }
                            return CallNextHookEx(None, code, wp, lp);
                        }
                    }

                    let is_new = ctx.held.lock().insert(key_code);
                    if is_new {
                        ctx.engine.play_key(key_code, true);
                        let _ = ctx.tx.try_send(HookEvent::Key { code: key_code, down: true });
                    }
                } else {
                    let was_held = ctx.held.lock().remove(key_code);
                    if was_held {
                        ctx.engine.play_key(key_code, false);
                        let _ = ctx.tx.try_send(HookEvent::Key { code: key_code, down: false });
                    }
                }
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

#[cfg(windows)]
fn vk_to_dom_code(vk: u32, extended: bool) -> Option<&'static str> {
    Some(match vk {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0C => "Clear",
        0x0D => if extended { "NumpadEnter" } else { "Enter" },
        0x13 => "Pause",
        0x14 => "CapsLock",
        0x1B => "Escape",
        0x20 => "Space",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "ArrowLeft",
        0x26 => "ArrowUp",
        0x27 => "ArrowRight",
        0x28 => "ArrowDown",
        0x2C => "PrintScreen",
        0x2D => "Insert",
        0x2E => "Delete",

        0x30 => "Digit0",
        0x31 => "Digit1",
        0x32 => "Digit2",
        0x33 => "Digit3",
        0x34 => "Digit4",
        0x35 => "Digit5",
        0x36 => "Digit6",
        0x37 => "Digit7",
        0x38 => "Digit8",
        0x39 => "Digit9",

        0x41 => "KeyA",
        0x42 => "KeyB",
        0x43 => "KeyC",
        0x44 => "KeyD",
        0x45 => "KeyE",
        0x46 => "KeyF",
        0x47 => "KeyG",
        0x48 => "KeyH",
        0x49 => "KeyI",
        0x4A => "KeyJ",
        0x4B => "KeyK",
        0x4C => "KeyL",
        0x4D => "KeyM",
        0x4E => "KeyN",
        0x4F => "KeyO",
        0x50 => "KeyP",
        0x51 => "KeyQ",
        0x52 => "KeyR",
        0x53 => "KeyS",
        0x54 => "KeyT",
        0x55 => "KeyU",
        0x56 => "KeyV",
        0x57 => "KeyW",
        0x58 => "KeyX",
        0x59 => "KeyY",
        0x5A => "KeyZ",

        0x5B => "MetaLeft",
        0x5C => "MetaRight",
        0x5D => "Menu",
        0x60 => "Numpad0",
        0x61 => "Numpad1",
        0x62 => "Numpad2",
        0x63 => "Numpad3",
        0x64 => "Numpad4",
        0x65 => "Numpad5",
        0x66 => "Numpad6",
        0x67 => "Numpad7",
        0x68 => "Numpad8",
        0x69 => "Numpad9",
        0x6A => "NumpadMultiply",
        0x6B => "NumpadAdd",
        0x6D => "NumpadSubtract",
        0x6E => "NumpadDecimal",
        0x6F => "NumpadDivide",
        0x90 => "NumLock",
        0x91 => "ScrollLock",

        0x70 => "F1",
        0x71 => "F2",
        0x72 => "F3",
        0x73 => "F4",
        0x74 => "F5",
        0x75 => "F6",
        0x76 => "F7",
        0x77 => "F8",
        0x78 => "F9",
        0x79 => "F10",
        0x7A => "F11",
        0x7B => "F12",

        0xA0 | 0x10 => "ShiftLeft",
        0xA1 => "ShiftRight",
        0xA2 | 0x11 => "ControlLeft",
        0xA3 => "ControlRight",
        0xA4 | 0x12 => "AltLeft",
        0xA5 => "AltRight",

        0xBA => "Semicolon",
        0xBB => "Equal",
        0xBC => "Comma",
        0xBD => "Minus",
        0xBE => "Period",
        0xBF => "Slash",
        0xC0 => "Backquote",
        0xDB => "BracketLeft",
        0xDC => "Backslash",
        0xDD => "BracketRight",
        0xDE => "Quote",
        _ => "default",
    })
}

#[cfg(windows)]
struct MouseHookCtx {
    engine: Arc<AudioEngine>,
    active: Arc<AtomicBool>,
}

#[cfg(windows)]
static MOUSE_CTX: OnceLock<MouseHookCtx> = OnceLock::new();

#[cfg(windows)]
pub fn start_mouse_hook(engine: Arc<AudioEngine>, active: Arc<AtomicBool>) {
    let _ = MOUSE_CTX.set(MouseHookCtx { engine, active });
    let _ = std::thread::Builder::new()
        .name("hc-mouse-hook".into())
        .spawn(|| unsafe {
            let Ok(hook) = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(ll_mouse_proc),
                Some(HINSTANCE::default()),
                0,
            ) else {
                log::error!("Failed to install WH_MOUSE_LL hook");
                return;
            };
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
        });
}

#[cfg(windows)]
unsafe extern "system" fn ll_mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0
        && let Some(ctx) = MOUSE_CTX.get()
        && ctx.active.load(Ordering::Relaxed)
    {
        let msg = wp.0 as u32;
        match msg {
            WM_LBUTTONDOWN => ctx.engine.play_mouse_click(false, true),
            WM_LBUTTONUP => ctx.engine.play_mouse_click(false, false),
            WM_RBUTTONDOWN => ctx.engine.play_mouse_click(true, true),
            WM_RBUTTONUP => ctx.engine.play_mouse_click(true, false),
            _ => {}
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

#[cfg(not(windows))]
pub fn start_mouse_hook(_engine: Arc<AudioEngine>, _active: Arc<std::sync::atomic::AtomicBool>) {}

#[cfg(target_os = "macos")]
pub fn start_keyboard_hook(engine: Arc<AudioEngine>, tx: Sender<HookEvent>) {
    macos_hook::start(engine, tx);
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn start_keyboard_hook(_engine: Arc<AudioEngine>, _tx: Sender<HookEvent>) {}

#[cfg(target_os = "macos")]
mod macos_hook {
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::sync::{Arc, OnceLock};

    use crossbeam_channel::Sender;
    use parking_lot::Mutex;

    use super::HookEvent;
    use crate::mixer::AudioEngine;

    type CFMachPortRef = *mut c_void;
    type CFRunLoopSourceRef = *mut c_void;
    type CFRunLoopRef = *mut c_void;
    type CFStringRef = *const c_void;
    type CGEventTapProxy = *mut c_void;
    type CGEventRef = *mut c_void;
    type CGEventType = u32;
    type CGEventMask = u64;

    const K_CG_SESSION_EVENT_TAP: u32 = 1;
    const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;
    const K_CG_EVENT_KEY_DOWN: u32 = 10;
    const K_CG_EVENT_KEY_UP: u32 = 11;
    const K_CG_EVENT_FLAGS_CHANGED: u32 = 12;
    const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;
    const K_CG_EVENT_FLAG_MASK_SHIFT: u64 = 0x0002_0000;
    const K_CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 0x0008_0000;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: CGEventMask,
            callback: extern "C" fn(CGEventTapProxy, CGEventType, CGEventRef, *mut c_void) -> CGEventRef,
            user_info: *mut c_void,
        ) -> CFMachPortRef;
        fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
        fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
        fn CGEventGetFlags(event: CGEventRef) -> u64;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopCommonModes: CFStringRef;
        fn CFMachPortCreateRunLoopSource(
            allocator: *const c_void,
            port: CFMachPortRef,
            order: isize,
        ) -> CFRunLoopSourceRef;
        fn CFRunLoopGetCurrent() -> CFRunLoopRef;
        fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
        fn CFRunLoopRun();
    }

    struct MacHookCtx {
        engine: Arc<AudioEngine>,
        tx: Sender<HookEvent>,
        held: Mutex<HashSet<&'static str>>,
    }

    static MAC_CTX: OnceLock<MacHookCtx> = OnceLock::new();

    pub fn start(engine: Arc<AudioEngine>, tx: Sender<HookEvent>) {
        let _ = MAC_CTX.set(MacHookCtx {
            engine,
            tx,
            held: Mutex::new(HashSet::new()),
        });
        let _ = std::thread::Builder::new()
            .name("hc-macos-kbd".into())
            .spawn(|| unsafe {
                let mask: CGEventMask = (1u64 << K_CG_EVENT_KEY_DOWN)
                    | (1u64 << K_CG_EVENT_KEY_UP)
                    | (1u64 << K_CG_EVENT_FLAGS_CHANGED);
                let tap = CGEventTapCreate(
                    K_CG_SESSION_EVENT_TAP,
                    K_CG_HEAD_INSERT_EVENT_TAP,
                    K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                    mask,
                    event_tap_cb,
                    std::ptr::null_mut(),
                );
                if tap.is_null() {
                    log::warn!("CGEventTapCreate returned null (grant Accessibility permission in System Settings)");
                    return;
                }
                let src = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
                if src.is_null() {
                    return;
                }
                let rl = CFRunLoopGetCurrent();
                CFRunLoopAddSource(rl, src, kCFRunLoopCommonModes);
                CGEventTapEnable(tap, true);
                CFRunLoopRun();
            });
    }

    extern "C" fn event_tap_cb(
        _proxy: CGEventTapProxy,
        ev_type: CGEventType,
        event: CGEventRef,
        _user_info: *mut c_void,
    ) -> CGEventRef {
        if let Some(ctx) = MAC_CTX.get() {
            let keycode = unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) } as u16;
            let flags = unsafe { CGEventGetFlags(event) };
            let code = mac_keycode_to_code(keycode);
            match ev_type {
                K_CG_EVENT_KEY_DOWN => {
                    if keycode == 0x28
                        && (flags & K_CG_EVENT_FLAG_MASK_ALTERNATE) != 0
                        && (flags & K_CG_EVENT_FLAG_MASK_SHIFT) != 0
                    {
                        let _ = ctx.tx.try_send(HookEvent::ToggleHotkey);
                        return event;
                    }
                    let mut held = ctx.held.lock();
                    if held.insert(code) {
                        drop(held);
                        ctx.engine.play_key(code, true);
                        let _ = ctx.tx.try_send(HookEvent::Key { code, down: true });
                    }
                }
                K_CG_EVENT_KEY_UP => {
                    let mut held = ctx.held.lock();
                    if held.remove(code) {
                        drop(held);
                        ctx.engine.play_key(code, false);
                        let _ = ctx.tx.try_send(HookEvent::Key { code, down: false });
                    }
                }
                _ => {}
            }
        }
        event
    }

    fn mac_keycode_to_code(kc: u16) -> &'static str {
        match kc {
            0x00 => "KeyA", 0x01 => "KeyS", 0x02 => "KeyD", 0x03 => "KeyF",
            0x04 => "KeyH", 0x05 => "KeyG", 0x06 => "KeyZ", 0x07 => "KeyX",
            0x08 => "KeyC", 0x09 => "KeyV", 0x0B => "KeyB", 0x0C => "KeyQ",
            0x0D => "KeyW", 0x0E => "KeyE", 0x0F => "KeyR", 0x10 => "KeyY",
            0x11 => "KeyT", 0x12 => "Digit1", 0x13 => "Digit2", 0x14 => "Digit3",
            0x15 => "Digit4", 0x16 => "Digit6", 0x17 => "Digit5", 0x18 => "Equal",
            0x19 => "Digit9", 0x1A => "Digit7", 0x1B => "Minus", 0x1C => "Digit8",
            0x1D => "Digit0", 0x1E => "BracketRight", 0x1F => "KeyO", 0x20 => "KeyU",
            0x21 => "BracketLeft", 0x22 => "KeyI", 0x23 => "KeyP", 0x24 => "Enter",
            0x25 => "KeyL", 0x26 => "KeyJ", 0x27 => "Quote", 0x28 => "KeyK",
            0x29 => "Semicolon", 0x2A => "Backslash", 0x2B => "Comma", 0x2C => "Slash",
            0x2D => "KeyN", 0x2E => "KeyM", 0x2F => "Period", 0x30 => "Tab",
            0x31 => "Space", 0x32 => "Backquote", 0x33 => "Backspace", 0x35 => "Escape",
            0x37 => "MetaLeft", 0x38 => "ShiftLeft", 0x39 => "CapsLock",
            0x3A => "AltLeft", 0x3B => "ControlLeft", 0x3C => "ShiftRight",
            0x3D => "AltRight", 0x3E => "ControlRight",
            _ => "default",
        }
    }
}
