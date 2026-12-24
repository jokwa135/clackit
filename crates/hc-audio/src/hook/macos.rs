//! macOS key and mouse-button listener: a listen-only `CGEventTap`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use super::{HookEvent, UnixHook};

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
const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
const K_CG_EVENT_KEY_DOWN: u32 = 10;
const K_CG_EVENT_KEY_UP: u32 = 11;
const K_CG_EVENT_FLAGS_CHANGED: u32 = 12;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;

const FLAG_SHIFT: u64 = 0x0002_0000;
const FLAG_CONTROL: u64 = 0x0004_0000;
const FLAG_ALTERNATE: u64 = 0x0008_0000;
const FLAG_COMMAND: u64 = 0x0010_0000;
const FLAG_FN: u64 = 0x0080_0000;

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
    fn CGRequestListenEventAccess() -> bool;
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

static HOOK: OnceLock<Arc<UnixHook>> = OnceLock::new();
static TAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

pub fn start(hook: Arc<UnixHook>) {
    let _ = HOOK.set(hook.clone());
    let _ = std::thread::Builder::new().name("hc-macos-input".into()).spawn(move || {
        let tap = create_tap_when_allowed(&hook);
        TAP.store(tap, Ordering::Relaxed);
        // SAFETY: `tap` is a live mach port that is never released, and the source is added to
        // this thread's own run loop.
        unsafe {
            let src = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
            if src.is_null() {
                log::error!("could not create the key listener's run loop source");
                return;
            }
            CFRunLoopAddSource(CFRunLoopGetCurrent(), src, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            CFRunLoopRun();
        }
    });
}

/// Creating the tap fails until the user grants permission, so ask once and keep trying.
fn create_tap_when_allowed(hook: &UnixHook) -> CFMachPortRef {
    let mask: CGEventMask = [
        K_CG_EVENT_KEY_DOWN,
        K_CG_EVENT_KEY_UP,
        K_CG_EVENT_FLAGS_CHANGED,
        K_CG_EVENT_LEFT_MOUSE_DOWN,
        K_CG_EVENT_LEFT_MOUSE_UP,
        K_CG_EVENT_RIGHT_MOUSE_DOWN,
        K_CG_EVENT_RIGHT_MOUSE_UP,
    ]
    .iter()
    .fold(0, |m, &ev| m | 1 << ev);
    let mut asked = false;
    loop {
        // SAFETY: the callback matches the C signature and needs no user data.
        let tap = unsafe {
            CGEventTapCreate(
                K_CG_SESSION_EVENT_TAP,
                K_CG_HEAD_INSERT_EVENT_TAP,
                K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                mask,
                on_event,
                std::ptr::null_mut(),
            )
        };
        if !tap.is_null() {
            return tap;
        }
        if !asked {
            asked = true;
            log::warn!("no permission to listen for keys yet");
            // SAFETY: takes no arguments; shows the system prompt.
            unsafe { CGRequestListenEventAccess() };
            let _ = hook.tx.send(HookEvent::PermissionNeeded);
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

extern "C" fn on_event(
    _proxy: CGEventTapProxy,
    ev_type: CGEventType,
    event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    let Some(hook) = HOOK.get() else {
        return event;
    };
    match ev_type {
        // macOS switches slow taps off; without this the app would go silent for good
        K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT | K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT => {
            let tap = TAP.load(Ordering::Relaxed);
            if !tap.is_null() {
                // SAFETY: `tap` was created by this module and is never released.
                unsafe { CGEventTapEnable(tap, true) };
            }
        }
        K_CG_EVENT_KEY_DOWN => hook.key(keycode_to_dom_code(keycode(event)), true),
        K_CG_EVENT_KEY_UP => hook.key(keycode_to_dom_code(keycode(event)), false),
        // SAFETY: `event` is valid for the duration of the callback.
        K_CG_EVENT_FLAGS_CHANGED => modifier_changed(hook, keycode(event), unsafe { CGEventGetFlags(event) }),
        K_CG_EVENT_LEFT_MOUSE_DOWN => hook.mouse(false, true),
        K_CG_EVENT_LEFT_MOUSE_UP => hook.mouse(false, false),
        K_CG_EVENT_RIGHT_MOUSE_DOWN => hook.mouse(true, true),
        K_CG_EVENT_RIGHT_MOUSE_UP => hook.mouse(true, false),
        _ => {}
    }
    event
}

fn keycode(event: CGEventRef) -> u16 {
    // SAFETY: `event` is valid for the duration of the tap callback that passes it.
    unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) as u16 }
}

/// Modifier keys only report that the flags changed, so press or release has to be worked out.
fn modifier_changed(hook: &Arc<UnixHook>, keycode: u16, flags: u64) {
    let code = keycode_to_dom_code(keycode);
    let flag = match code {
        "ShiftLeft" | "ShiftRight" => FLAG_SHIFT,
        "ControlLeft" | "ControlRight" => FLAG_CONTROL,
        "AltLeft" | "AltRight" => FLAG_ALTERNATE,
        "MetaLeft" | "MetaRight" => FLAG_COMMAND,
        "Fn" => FLAG_FN,
        // Caps Lock reports once per press, with no release
        "CapsLock" => {
            hook.key(code, true);
            let hook = hook.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(70));
                hook.key(code, false);
            });
            return;
        }
        _ => return,
    };
    // The flag stays set while the other key of a pair is held, so a held key changing means release
    let down = flags & flag != 0 && !hook.is_held(code);
    hook.key(code, down);
}

fn keycode_to_dom_code(kc: u16) -> &'static str {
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
        0x36 => "MetaRight", 0x37 => "MetaLeft", 0x38 => "ShiftLeft", 0x39 => "CapsLock",
        0x3A => "AltLeft", 0x3B => "ControlLeft", 0x3C => "ShiftRight",
        0x3D => "AltRight", 0x3E => "ControlRight", 0x3F => "Fn",
        0x41 => "NumpadDecimal", 0x43 => "NumpadMultiply", 0x45 => "NumpadAdd", 0x47 => "NumLock",
        0x4B => "NumpadDivide", 0x4C => "NumpadEnter", 0x4E => "NumpadSubtract",
        0x52 => "Numpad0", 0x53 => "Numpad1", 0x54 => "Numpad2", 0x55 => "Numpad3",
        0x56 => "Numpad4", 0x57 => "Numpad5", 0x58 => "Numpad6", 0x59 => "Numpad7",
        0x5B => "Numpad8", 0x5C => "Numpad9",
        0x60 => "F5", 0x61 => "F6", 0x62 => "F7", 0x63 => "F3", 0x64 => "F8", 0x65 => "F9",
        0x67 => "F11", 0x6D => "F10", 0x6F => "F12", 0x76 => "F4", 0x78 => "F2", 0x7A => "F1",
        0x72 => "Insert", 0x73 => "Home", 0x74 => "PageUp", 0x75 => "Delete", 0x77 => "End",
        0x79 => "PageDown", 0x7B => "ArrowLeft", 0x7C => "ArrowRight", 0x7D => "ArrowDown", 0x7E => "ArrowUp",
        _ => "default",
    }
}
