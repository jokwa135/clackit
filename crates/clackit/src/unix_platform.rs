//! What the macOS and Linux app needs from the desktop: dialogs, opening files and links, and
//! noticing fullscreen apps.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Output};

use anyhow::{Result, bail};

const AUDIO_EXTENSIONS: [&str; 4] = ["wav", "mp3", "flac", "ogg"];

/// Opens a file, folder or link with its default app.
pub fn open_target(target: impl AsRef<OsStr>) {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    match Command::new(opener).arg(target).spawn() {
        // Reap the helper once it exits
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => log::error!("could not run {opener}: {e}"),
    }
}

/// Shows an error without blocking the caller.
pub fn show_error(text: String) {
    log::error!("{text}");
    std::thread::spawn(move || show_error_blocking(&text));
}

/// The first of these programs that is installed, with its output.
fn first_available(commands: &mut [Command]) -> Option<Output> {
    commands.iter_mut().find_map(|c| c.output().ok())
}

fn command(program: &str, args: &[&str]) -> Command {
    let mut c = Command::new(program);
    c.args(args);
    c
}

#[cfg(target_os = "macos")]
pub fn show_error_blocking(text: &str) {
    // The text is passed as an argument, so it cannot be read as script code
    let script = r#"on run argv
display dialog (item 1 of argv) with title "CLACKit" buttons {"OK"} default button 1 with icon caution
end run"#;
    first_available(&mut [command("osascript", &["-e", script, text])]);
}

#[cfg(not(target_os = "macos"))]
pub fn show_error_blocking(text: &str) {
    first_available(&mut [
        command("zenity", &["--error", "--no-markup", "--title=CLACKit", "--text", text]),
        command("kdialog", &["--title", "CLACKit", "--error", text]),
        command("notify-send", &["CLACKit", text]),
    ]);
}

/// Asks for an audio file. `Ok(None)` means the user cancelled.
pub fn pick_audio_file() -> Result<Option<PathBuf>> {
    let patterns = AUDIO_EXTENSIONS.map(|e| format!("*.{e}")).join(" ");
    let filter = format!("--file-filter=Audio files | {patterns}");
    let mut dialogs = if cfg!(target_os = "macos") {
        let types = AUDIO_EXTENSIONS.map(|e| format!("\"{e}\"")).join(", ");
        let script = format!("POSIX path of (choose file with prompt \"Import Switch Sound\" of type {{{types}}})");
        vec![command("osascript", &["-e", &script])]
    } else {
        vec![
            command("zenity", &["--file-selection", "--title=Import Switch Sound", &filter]),
            command("kdialog", &["--title", "Import Switch Sound", "--getopenfilename", ".", &patterns]),
        ]
    };
    let Some(output) = first_available(&mut dialogs) else {
        bail!("install zenity or kdialog to choose a file");
    };
    let path = String::from_utf8_lossy(&output.stdout).trim_end_matches('\n').to_string();
    Ok((output.status.success() && !path.is_empty()).then(|| path.into()))
}

#[cfg(target_os = "macos")]
mod fullscreen {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::{CFString, CFStringRef};
    use core_graphics::display::CGDisplay;
    use core_graphics::geometry::CGRect;
    use core_graphics::window::{
        copy_window_info, kCGNullWindowID, kCGWindowBounds, kCGWindowLayer,
        kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly, kCGWindowOwnerPID,
    };

    const NORMAL_LAYER: i32 = 0;
    const MENU_BAR_LAYER: i32 = 24;

    pub struct FullscreenProbe;

    impl FullscreenProbe {
        pub fn new() -> Self {
            Self
        }

        /// A fullscreen app hides the menu bar, and its window spans the main display.
        pub fn is_active(&mut self) -> bool {
            let options = kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements;
            let Some(windows) = copy_window_info(options, kCGNullWindowID) else {
                return false;
            };
            let screen = CGDisplay::main().bounds();
            let mut front = None;
            for item in windows.iter() {
                // SAFETY: the list holds window dictionaries, and `windows` keeps them alive.
                let info: CFDictionary<CFString, CFType> =
                    unsafe { CFDictionary::wrap_under_get_rule(*item as CFDictionaryRef) };
                // SAFETY: these keys are constants exported by CoreGraphics.
                let layer = unsafe { number(&info, kCGWindowLayer) };
                if layer == Some(MENU_BAR_LAYER) {
                    return false;
                }
                if layer == Some(NORMAL_LAYER) && front.is_none() {
                    front = Some(info);
                }
            }
            // Windows are listed front to back
            let Some(info) = front else {
                return false;
            };
            // SAFETY: as above.
            let (pid, rect) = unsafe { (number(&info, kCGWindowOwnerPID), bounds(&info)) };
            pid != Some(std::process::id() as i32)
                && rect.is_some_and(|r| {
                    let bottom = r.origin.y + r.size.height;
                    r.size.width >= screen.size.width && bottom >= screen.origin.y + screen.size.height
                })
        }
    }

    /// # Safety
    /// `key` must be a valid CoreFoundation string.
    unsafe fn value(info: &CFDictionary<CFString, CFType>, key: CFStringRef) -> Option<CFType> {
        let key = unsafe { CFString::wrap_under_get_rule(key) };
        info.find(&key).map(|v| v.clone())
    }

    /// # Safety
    /// `key` must be a valid CoreFoundation string.
    unsafe fn number(info: &CFDictionary<CFString, CFType>, key: CFStringRef) -> Option<i32> {
        unsafe { value(info, key) }?.downcast::<CFNumber>()?.to_i32()
    }

    fn bounds(info: &CFDictionary<CFString, CFType>) -> Option<CGRect> {
        // SAFETY: `kCGWindowBounds` is a constant exported by CoreGraphics.
        let dict = unsafe { value(info, kCGWindowBounds) }?.downcast::<CFDictionary>()?;
        CGRect::from_dict_representation(&dict)
    }
}

#[cfg(not(target_os = "macos"))]
mod fullscreen {
    use anyhow::Result;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, Window};
    use x11rb::rust_connection::RustConnection;

    struct X11 {
        conn: RustConnection,
        root: Window,
        active_window: Atom,
        state: Atom,
        fullscreen: Atom,
    }

    /// Works on X11. Wayland does not tell apps about other windows.
    pub struct FullscreenProbe(Option<X11>);

    impl FullscreenProbe {
        pub fn new() -> Self {
            Self(X11::connect().inspect_err(|e| log::info!("no fullscreen detection: {e:#}")).ok())
        }

        pub fn is_active(&mut self) -> bool {
            self.0.as_ref().is_some_and(|x| x.is_active().unwrap_or(false))
        }
    }

    impl X11 {
        fn connect() -> Result<Self> {
            let (conn, screen) = x11rb::connect(None)?;
            let root = conn.setup().roots[screen].root;
            let atom = |name: &str| -> Result<Atom> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
            let (active_window, state, fullscreen) =
                (atom("_NET_ACTIVE_WINDOW")?, atom("_NET_WM_STATE")?, atom("_NET_WM_STATE_FULLSCREEN")?);
            Ok(Self { conn, root, active_window, state, fullscreen })
        }

        fn is_active(&self) -> Result<bool> {
            let get = |window, property, kind: AtomEnum| -> Result<Vec<u32>> {
                let reply = self.conn.get_property(false, window, property, kind, 0, 64)?.reply()?;
                Ok(reply.value32().map(Iterator::collect).unwrap_or_default())
            };
            let window = get(self.root, self.active_window, AtomEnum::WINDOW)?;
            let Some(&window) = window.first().filter(|&&w| w != 0) else {
                return Ok(false);
            };
            Ok(get(window, self.state, AtomEnum::ATOM)?.contains(&self.fullscreen))
        }
    }
}

pub use fullscreen::FullscreenProbe;
