//! Global key and mouse-button listeners. Each platform maps its key codes to DOM key names,
//! filters auto-repeat, triggers the audio engine directly, and handles `Alt+Shift+K`.
//! This file holds the Windows hooks (`WH_KEYBOARD_LL`, `WH_MOUSE_LL`) and what the others share.

#![allow(unsafe_op_in_unsafe_fn)]

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::Sender;
use parking_lot::Mutex;
#[cfg(windows)]
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, MSG,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::mixer::AudioEngine;

#[cfg(all(not(windows), not(target_os = "macos")))]
#[path = "hook/linux.rs"]
mod unix_input;
#[cfg(target_os = "macos")]
#[path = "hook/macos.rs"]
mod unix_input;

#[derive(Clone, Copy, Debug)]
pub enum HookEvent {
    Key { code: &'static str, down: bool },
    ToggleHotkey,
    /// The system does not let the app hear keys from other apps yet.
    #[cfg(not(windows))]
    PermissionNeeded,
}

/// What the macOS and Linux listeners share: held keys, the pause shortcut, and mouse clicks.
#[cfg(not(windows))]
struct UnixHook {
    engine: Arc<AudioEngine>,
    tx: Sender<HookEvent>,
    held: Mutex<HashSet<&'static str>>,
}

#[cfg(not(windows))]
static MOUSE_ACTIVE: OnceLock<Arc<AtomicBool>> = OnceLock::new();

#[cfg(not(windows))]
impl UnixHook {
    fn key(&self, code: &'static str, down: bool) {
        let toggle = {
            let mut held = self.held.lock();
            // Nothing changed: an auto-repeat, or the release of a key that was never seen
            let changed = if down { held.insert(code) } else { held.remove(code) };
            if !changed {
                return;
            }
            let any = |a, b| held.contains(a) || held.contains(b);
            down && code == "KeyK" && any("AltLeft", "AltRight") && any("ShiftLeft", "ShiftRight")
        };
        if toggle {
            let _ = self.tx.send(HookEvent::ToggleHotkey);
            return;
        }
        self.engine.play_key(code, down);
        let _ = self.tx.send(HookEvent::Key { code, down });
    }

    fn mouse(&self, right: bool, down: bool) {
        if MOUSE_ACTIVE.get().is_some_and(|a| a.load(Ordering::Relaxed)) {
            self.engine.play_mouse_click(right, down);
        }
    }

    #[cfg(target_os = "macos")]
    fn is_held(&self, code: &str) -> bool {
        self.held.lock().contains(code)
    }
}

/// Listens for keys, and for mouse buttons once [`start_mouse_hook`] has been called.
#[cfg(not(windows))]
pub fn start_keyboard_hook(engine: Arc<AudioEngine>, tx: Sender<HookEvent>) {
    unix_input::start(Arc::new(UnixHook { engine, tx, held: Mutex::new(HashSet::new()) }));
}

#[cfg(not(windows))]
pub fn start_mouse_hook(_engine: Arc<AudioEngine>, active: Arc<AtomicBool>) {
    let _ = MOUSE_ACTIVE.set(active);
}

#[cfg(windows)]
struct HookContext {
    engine: Arc<AudioEngine>,
    tx: Sender<HookEvent>,
    held: Mutex<HashSet<&'static str>>,
    on_screenshot_key: fn(),
}

#[cfg(windows)]
static HOOK_CTX: OnceLock<HookContext> = OnceLock::new();

/// `on_screenshot_key` runs before Windows sees `PrintScreen` or `Win+Shift+S`.
#[cfg(windows)]
pub fn start_keyboard_hook(engine: Arc<AudioEngine>, tx: Sender<HookEvent>, on_screenshot_key: fn()) {
    let _ = HOOK_CTX.set(HookContext {
        engine,
        tx,
        held: Mutex::new(HashSet::new()),
        on_screenshot_key,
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
                    let pressed = |vk: i32| (GetAsyncKeyState(vk) as u16 & 0x8000) != 0;
                    let snip_chord = kb.vkCode == 0x53
                        && pressed(0x10)
                        && (pressed(0x5B) || pressed(0x5C));
                    if kb.vkCode == 0x2C || snip_chord {
                        (ctx.on_screenshot_key)();
                    }

                    // Check Alt+Shift+K global pause/resume toggle
                    if kb.vkCode == 0x4B && pressed(0x12) && pressed(0x10) {
                        let is_new = ctx.held.lock().insert(key_code);
                        if is_new {
                            let _ = ctx.tx.try_send(HookEvent::ToggleHotkey);
                        }
                        return CallNextHookEx(None, code, wp, lp);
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
