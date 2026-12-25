//! Linux key and mouse-button listener.
//!
//! Reads `/dev/input/event*` when the user may (works on X11 and Wayland), and otherwise listens
//! to XInput2 raw events, which cover every app on X11. Wayland offers no other system-wide way.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Result;
use parking_lot::Mutex;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xinput::{ConnectionExt as _, Device, EventMask, XIEventMask};

use super::{HookEvent, UnixHook};

/// `struct input_event`: a `timeval` of two machine words, then `u16 type`, `u16 code`, `i32 value`.
const EVENT_SIZE: usize = 2 * size_of::<usize>() + 8;
const EV_KEY: u16 = 1;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
/// X11 keycodes are evdev codes plus 8.
const X11_KEYCODE_OFFSET: u32 = 8;

pub fn start(hook: Arc<UnixHook>) {
    let _ = std::thread::Builder::new().name("hc-linux-input".into()).spawn(move || {
        let open = Arc::new(Mutex::new(HashSet::new()));
        let keyboards = Arc::new(AtomicUsize::new(0));
        scan_devices(&hook, &open, &keyboards);
        if keyboards.load(Ordering::Relaxed) == 0 {
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                let _ = hook.tx.send(HookEvent::PermissionNeeded);
            }
            if let Err(e) = listen_x11(&hook) {
                log::error!("could not listen for keys through X11: {e:#}");
            }
            return;
        }
        // Pick up keyboards and mice that are plugged in later
        loop {
            std::thread::sleep(Duration::from_secs(3));
            scan_devices(&hook, &open, &keyboards);
        }
    });
}

fn scan_devices(hook: &Arc<UnixHook>, open: &Arc<Mutex<HashSet<PathBuf>>>, keyboards: &Arc<AtomicUsize>) {
    let Ok(dir) = std::fs::read_dir("/dev/input") else {
        return;
    };
    for path in dir.flatten().map(|e| e.path()) {
        let is_event = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event"));
        if !is_event || open.lock().contains(&path) {
            continue;
        }
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let is_keyboard = is_keyboard(&path);
        if is_keyboard {
            keyboards.fetch_add(1, Ordering::Relaxed);
        }
        open.lock().insert(path.clone());
        let (hook, open, keyboards) = (hook.clone(), open.clone(), keyboards.clone());
        let _ = std::thread::Builder::new().name("hc-evdev".into()).spawn(move || {
            read_device(file, &hook);
            open.lock().remove(&path);
            if is_keyboard {
                keyboards.fetch_sub(1, Ordering::Relaxed);
            }
        });
    }
}

/// A keyboard reports the letter A (code 30) among its keys.
fn is_keyboard(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let caps = Path::new("/sys/class/input").join(name).join("device/capabilities/key");
    // Space-separated hex words, lowest bits last
    std::fs::read_to_string(caps)
        .ok()
        .and_then(|s| u64::from_str_radix(s.split_whitespace().last()?, 16).ok())
        .is_some_and(|low| low & (1 << 30) != 0)
}

/// Runs until the device is unplugged.
fn read_device(mut file: File, hook: &UnixHook) {
    let mut buf = [0u8; EVENT_SIZE];
    while file.read_exact(&mut buf).is_ok() {
        let [t0, t1, c0, c1, v0, v1, v2, v3] = buf[EVENT_SIZE - 8..] else {
            return;
        };
        let code = u16::from_ne_bytes([c0, c1]);
        let value = i32::from_ne_bytes([v0, v1, v2, v3]);
        // Value 2 is auto-repeat
        if u16::from_ne_bytes([t0, t1]) != EV_KEY || !(0..=1).contains(&value) {
            continue;
        }
        let down = value == 1;
        match code {
            BTN_LEFT => hook.mouse(false, down),
            BTN_RIGHT => hook.mouse(true, down),
            0..=0xFF => hook.key(evdev_to_dom_code(code), down),
            _ => {}
        }
    }
}

fn listen_x11(hook: &UnixHook) -> Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    conn.xinput_xi_query_version(2, 2)?.reply()?;
    let mask = XIEventMask::RAW_KEY_PRESS
        | XIEventMask::RAW_KEY_RELEASE
        | XIEventMask::RAW_BUTTON_PRESS
        | XIEventMask::RAW_BUTTON_RELEASE;
    let root = conn.setup().roots[screen].root;
    let events = EventMask { deviceid: Device::ALL_MASTER.into(), mask: vec![mask] };
    conn.xinput_xi_select_events(root, &[events])?.check()?;
    loop {
        match conn.wait_for_event()? {
            Event::XinputRawKeyPress(e) => hook.key(x11_to_dom_code(e.detail), true),
            Event::XinputRawKeyRelease(e) => hook.key(x11_to_dom_code(e.detail), false),
            Event::XinputRawButtonPress(e) => x11_button(hook, e.detail, true),
            Event::XinputRawButtonRelease(e) => x11_button(hook, e.detail, false),
            _ => {}
        }
    }
}

fn x11_button(hook: &UnixHook, button: u32, down: bool) {
    match button {
        1 => hook.mouse(false, down),
        3 => hook.mouse(true, down),
        _ => {}
    }
}

fn x11_to_dom_code(keycode: u32) -> &'static str {
    evdev_to_dom_code(keycode.saturating_sub(X11_KEYCODE_OFFSET) as u16)
}

fn evdev_to_dom_code(code: u16) -> &'static str {
    match code {
        1 => "Escape",
        2 => "Digit1", 3 => "Digit2", 4 => "Digit3", 5 => "Digit4", 6 => "Digit5",
        7 => "Digit6", 8 => "Digit7", 9 => "Digit8", 10 => "Digit9", 11 => "Digit0",
        12 => "Minus", 13 => "Equal", 14 => "Backspace", 15 => "Tab",
        16 => "KeyQ", 17 => "KeyW", 18 => "KeyE", 19 => "KeyR", 20 => "KeyT",
        21 => "KeyY", 22 => "KeyU", 23 => "KeyI", 24 => "KeyO", 25 => "KeyP",
        26 => "BracketLeft", 27 => "BracketRight", 28 => "Enter", 29 => "ControlLeft",
        30 => "KeyA", 31 => "KeyS", 32 => "KeyD", 33 => "KeyF", 34 => "KeyG",
        35 => "KeyH", 36 => "KeyJ", 37 => "KeyK", 38 => "KeyL", 39 => "Semicolon",
        40 => "Quote", 41 => "Backquote", 42 => "ShiftLeft", 43 => "Backslash",
        44 => "KeyZ", 45 => "KeyX", 46 => "KeyC", 47 => "KeyV", 48 => "KeyB",
        49 => "KeyN", 50 => "KeyM", 51 => "Comma", 52 => "Period", 53 => "Slash",
        54 => "ShiftRight", 55 => "NumpadMultiply", 56 => "AltLeft", 57 => "Space", 58 => "CapsLock",
        59 => "F1", 60 => "F2", 61 => "F3", 62 => "F4", 63 => "F5", 64 => "F6",
        65 => "F7", 66 => "F8", 67 => "F9", 68 => "F10", 87 => "F11", 88 => "F12",
        69 => "NumLock", 70 => "ScrollLock",
        71 => "Numpad7", 72 => "Numpad8", 73 => "Numpad9", 74 => "NumpadSubtract",
        75 => "Numpad4", 76 => "Numpad5", 77 => "Numpad6", 78 => "NumpadAdd",
        79 => "Numpad1", 80 => "Numpad2", 81 => "Numpad3", 82 => "Numpad0", 83 => "NumpadDecimal",
        96 => "NumpadEnter", 97 => "ControlRight", 98 => "NumpadDivide", 99 => "PrintScreen",
        100 => "AltRight", 102 => "Home", 103 => "ArrowUp", 104 => "PageUp", 105 => "ArrowLeft",
        106 => "ArrowRight", 107 => "End", 108 => "ArrowDown", 109 => "PageDown",
        110 => "Insert", 111 => "Delete", 119 => "Pause",
        125 => "MetaLeft", 126 => "MetaRight", 127 => "Menu",
        _ => "default",
    }
}
