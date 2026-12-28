//! Optional live integration bridge to ISLEit (Dynamic Island companion).
//!
//! Discovers ISLEit's loopback JSON-RPC 2.0 server (`rpc.json`) if running, registers CLACKit as
//! a plugin (both via `isleit.registerPlugin` and `%LOCALAPPDATA%\ISLEit\plugins\clackit.json` on
//! Windows), keeps CLACKit's live dashboard card updated on switch, board-mod, mute, volume, and
//! active typing WPM changes, sends Dynamic Island toasts on switch or mute toggles, and removes
//! the card on clean exit. All background traffic runs on a single non-blocking worker thread with
//! strict 250ms timeouts so CLACKit never stalls when ISLEit is absent.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, bounded};
use serde_json::{Value, json};

pub const PLUGIN_ID: &str = "clackit";
pub const PLUGIN_NAME: &str = "CLACKit";
pub const DEFAULT_ACCENT: &str = "#F2D08F";

const RPC_TIMEOUT: Duration = Duration::from_millis(250);
const WPM_MIN_INTERVAL: Duration = Duration::from_millis(1200);

/// Snapshot of CLACKit's live state pushed to ISLEit.
#[derive(Clone, Debug, PartialEq)]
pub struct IsleState {
    pub pack_name: String,
    pub category: &'static str,
    pub board_mod: &'static str,
    pub enabled: bool,
    pub volume: f32,
    pub wpm: Option<u32>,
    pub stem_rgba: u32,
}

enum WorkerMsg {
    Register,
    Push {
        state: IsleState,
        toast: Option<String>,
        urgent: bool,
    },
}

static WORKER_TX: OnceLock<Sender<WorkerMsg>> = OnceLock::new();

fn worker_tx() -> &'static Sender<WorkerMsg> {
    WORKER_TX.get_or_init(|| {
        let (tx, rx) = bounded::<WorkerMsg>(16);
        let _ = std::thread::Builder::new()
            .name("hc-isleit".into())
            .spawn(move || {
                let mut last_non_urgent: Option<Instant> = None;
                while let Ok(msg) = rx.recv() {
                    match msg {
                        WorkerMsg::Register => register_sync(),
                        WorkerMsg::Push { state, toast, urgent } => {
                            if !urgent
                                && toast.is_none()
                                && last_non_urgent
                                    .is_some_and(|t| t.elapsed() < WPM_MIN_INTERVAL)
                            {
                                continue;
                            }
                            push_state_sync(&state, toast.as_deref());
                            if !urgent && toast.is_none() {
                                last_non_urgent = Some(Instant::now());
                            }
                        }
                    }
                }
            });
        tx
    })
}

fn candidate_rpc_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(custom) = std::env::var("ISLEIT_DATA_DIR") {
        let t = custom.trim();
        if !t.is_empty() {
            out.push(PathBuf::from(t).join("rpc.json"));
        }
    }
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        out.push(base.join("ISLEit").join("rpc.json"));
        out.push(base.join("rustyfiles").join("isleit").join("rpc.json"));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        out.push(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("isleit")
                .join("rpc.json"),
        );
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(base) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    {
        out.push(base.join("isleit").join("rpc.json"));
    }
    out
}

fn plugin_manifest_dir() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("ISLEIT_DATA_DIR") {
        let t = custom.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t).join("plugins"));
        }
    }
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        let root = if base.join("isleit").is_dir() {
            base.join("isleit")
        } else {
            base.join("ISLEit")
        };
        return Some(root.join("plugins"));
    }
    None
}

fn find_isleit_rpc() -> Option<(u16, String)> {
    for path in candidate_rpc_files() {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let Some(port) = v
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
        else {
            continue;
        };
        let Some(token) = v.get("token").and_then(Value::as_str) else {
            continue;
        };
        if port == 0 || token.is_empty() {
            continue;
        }
        return Some((port, token.to_string()));
    }
    None
}

fn send_rpc_sync(port: u16, token: &str, method: &str, mut params: Value) -> bool {
    if let Some(obj) = params.as_object_mut() {
        obj.insert("token".into(), json!(token));
    } else {
        params = json!({ "token": token });
    }
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    })
    .to_string();

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, RPC_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(RPC_TIMEOUT));
    let _ = stream.set_read_timeout(Some(RPC_TIMEOUT));
    let req = format!(
        "POST /jsonrpc HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let _ = stream.flush();

    let mut resp = [0u8; 256];
    let n = stream.read(&mut resp).unwrap_or(0);
    if n == 0 {
        return true;
    }
    let head = String::from_utf8_lossy(&resp[..n]);
    head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
}

fn accent_hex(rgba: u32) -> String {
    let r = (rgba >> 24) & 0xFF;
    let g = (rgba >> 16) & 0xFF;
    let b = (rgba >> 8) & 0xFF;
    // Lift very dark charcoal stems so they stay legible on ISLEit's dark island surface.
    let luma = 0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32);
    if luma < 72.0 {
        DEFAULT_ACCENT.to_string()
    } else {
        format!("#{r:02X}{g:02X}{b:02X}")
    }
}

fn current_exe_cmd() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn write_plugin_manifest(plugins_dir: &Path, command: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(plugins_dir)?;
    let manifest = json!({
        "id": PLUGIN_ID,
        "name": PLUGIN_NAME,
        "command": command,
        "accent": DEFAULT_ACCENT,
        "enabled": true,
    });
    let payload = serde_json::to_vec_pretty(&manifest).unwrap_or_default();
    let target = plugins_dir.join("clackit.json");
    if std::fs::read(&target).ok().as_deref() == Some(payload.as_slice()) {
        return Ok(());
    }
    let tmp = plugins_dir.join("clackit.json.tmp");
    std::fs::write(&tmp, &payload)?;
    std::fs::rename(&tmp, &target)?;
    Ok(())
}

fn register_plugin_payload(command: &str) -> Value {
    json!({
        "id": PLUGIN_ID,
        "name": PLUGIN_NAME,
        "accent": DEFAULT_ACCENT,
        "command": command,
    })
}

fn widget_payload(state: &IsleState, accent: &str, cmd: &str) -> Value {
    let vol = state.volume.clamp(0.0, 1.0);
    let vol_pct = (vol * 100.0).round() as u32;
    let mod_tag = if state.board_mod != "Stock" && !state.board_mod.is_empty() {
        Some(state.board_mod)
    } else {
        None
    };

    let (value, sub, progress, pulse) = if !state.enabled {
        ("Muted".to_string(), state.pack_name.clone(), 0.0, false)
    } else if let Some(wpm) = state.wpm.filter(|&w| w > 0) {
        let sub = match mod_tag {
            Some(m) => format!("{} · {m}", state.pack_name),
            None => state.pack_name.clone(),
        };
        (
            format!("{wpm} WPM"),
            sub,
            (wpm as f32 / 120.0).clamp(0.05, 1.0),
            true,
        )
    } else {
        let sub = match mod_tag {
            Some(m) => format!("{} · {m} · {vol_pct}%", state.category),
            None => format!("{} · {vol_pct}%", state.category),
        };
        (state.pack_name.clone(), sub, vol, false)
    };

    json!({
        "id": PLUGIN_ID,
        "title": PLUGIN_NAME,
        "value": value,
        "sub": sub,
        "badge": if state.enabled { "ON" } else { "OFF" },
        "progress": progress,
        "accent": accent,
        "pulse": pulse,
        "command": cmd,
    })
}

fn register_sync() {
    let cmd = current_exe_cmd();
    if let Some(dir) = plugin_manifest_dir() {
        let _ = write_plugin_manifest(&dir, &cmd);
    }
    let Some((port, token)) = find_isleit_rpc() else {
        return;
    };
    let _ = send_rpc_sync(
        port,
        &token,
        "isleit.registerPlugin",
        register_plugin_payload(&cmd),
    );
}

fn push_state_sync(state: &IsleState, toast: Option<&str>) {
    let Some((port, token)) = find_isleit_rpc() else {
        return;
    };
    let accent = accent_hex(state.stem_rgba);
    let cmd = current_exe_cmd();
    let payload = widget_payload(state, &accent, &cmd);
    if !send_rpc_sync(port, &token, "isleit.pushWidget", payload) {
        return;
    }
    if let Some(msg) = toast {
        let _ = send_rpc_sync(
            port,
            &token,
            "isleit.toast",
            json!({
                "title": PLUGIN_NAME,
                "value": msg,
                "accent": accent,
                "duration_ms": 1800,
            }),
        );
    }
}

/// Registers CLACKit with ISLEit (manifest + RPC) on the background worker.
pub fn register() {
    let _ = worker_tx().try_send(WorkerMsg::Register);
}

/// Pushes an updated live CLACKit card (and optional Dynamic Island toast) to ISLEit.
/// Pass `urgent = true` for discrete changes (pack/mod/mute/volume); `false` for periodic WPM ticks.
pub fn push_state(state: IsleState, toast: Option<String>, urgent: bool) {
    let _ = worker_tx().try_send(WorkerMsg::Push {
        state,
        toast,
        urgent,
    });
}

/// Removes CLACKit's live dashboard card from ISLEit on clean exit.
pub fn remove_widget() {
    let Some((port, token)) = find_isleit_rpc() else {
        return;
    };
    let _ = send_rpc_sync(
        port,
        &token,
        "isleit.removeWidget",
        json!({ "id": PLUGIN_ID }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    struct CapturedRequest {
        request_line: String,
        content_type: String,
        body: Value,
    }

    fn spawn_mock_isleit(
        expected_token: &'static str,
        count: usize,
    ) -> (u16, Arc<Mutex<Vec<CapturedRequest>>>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let out = captured.clone();

        let handle = std::thread::spawn(move || {
            for _ in 0..count {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                reader.read_line(&mut request_line).unwrap();
                let mut content_len = 0usize;
                let mut content_type = String::new();
                let mut line = String::new();
                loop {
                    line.clear();
                    let n = reader.read_line(&mut line).unwrap();
                    if n == 0 || line == "\r\n" || line == "\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.trim().eq_ignore_ascii_case("content-type") {
                            content_type = v.trim().to_string();
                        }
                    }
                }
                let mut raw = vec![0u8; content_len];
                reader.read_exact(&mut raw).unwrap();
                let body: Value = serde_json::from_slice(&raw).unwrap();
                let authorized = body
                    .get("params")
                    .and_then(|p| p.get("token"))
                    .and_then(Value::as_str)
                    == Some(expected_token);
                out.lock().unwrap().push(CapturedRequest {
                    request_line: request_line.trim().to_string(),
                    content_type,
                    body,
                });
                let resp = if authorized {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 41\r\nConnection: close\r\n\r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}"
                } else {
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 68\r\nConnection: close\r\n\r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32001,\"message\":\"unauthorized\"}}"
                };
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        (port, captured, handle)
    }

    #[test]
    fn rpc_framing_auth_and_methods_verified_against_mock_listener() {
        let token = "test-secret-token-99";
        let (port, captured, handle) = spawn_mock_isleit(token, 5);

        // 1. registerPlugin
        assert!(send_rpc_sync(
            port,
            token,
            "isleit.registerPlugin",
            register_plugin_payload("C:\\Apps\\clackit.exe"),
        ));

        // 2. pushWidget (active typing WPM state)
        let typing_state = IsleState {
            pack_name: "Holy Panda".into(),
            category: "Tactile",
            board_mod: "Foam",
            enabled: true,
            volume: 0.72,
            wpm: Some(84),
            stem_rgba: 0xE8927CFF,
        };
        let accent = accent_hex(typing_state.stem_rgba);
        assert!(send_rpc_sync(
            port,
            token,
            "isleit.pushWidget",
            widget_payload(&typing_state, &accent, "C:\\Apps\\clackit.exe"),
        ));

        // 3. toast
        assert!(send_rpc_sync(
            port,
            token,
            "isleit.toast",
            json!({
                "title": PLUGIN_NAME,
                "value": "Holy Panda",
                "accent": accent,
                "duration_ms": 1800,
            }),
        ));

        // 4. removeWidget
        assert!(send_rpc_sync(
            port,
            token,
            "isleit.removeWidget",
            json!({ "id": PLUGIN_ID }),
        ));

        // 5. Unauthorized token rejected cleanly
        assert!(!send_rpc_sync(
            port,
            "wrong-token",
            "isleit.removeWidget",
            json!({ "id": PLUGIN_ID }),
        ));

        handle.join().unwrap();
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 5);

        for r in reqs.iter() {
            assert_eq!(r.request_line, "POST /jsonrpc HTTP/1.1");
            assert_eq!(r.content_type, "application/json");
            assert_eq!(r.body["jsonrpc"], "2.0");
            assert_eq!(r.body["id"], 1);
        }

        assert_eq!(reqs[0].body["method"], "isleit.registerPlugin");
        assert_eq!(reqs[0].body["params"]["token"], token);
        assert_eq!(reqs[0].body["params"]["id"], "clackit");
        assert_eq!(reqs[0].body["params"]["name"], "CLACKit");
        assert_eq!(reqs[0].body["params"]["accent"], "#F2D08F");
        assert_eq!(reqs[0].body["params"]["command"], "C:\\Apps\\clackit.exe");

        assert_eq!(reqs[1].body["method"], "isleit.pushWidget");
        assert_eq!(reqs[1].body["params"]["id"], "clackit");
        assert_eq!(reqs[1].body["params"]["value"], "84 WPM");
        assert_eq!(reqs[1].body["params"]["sub"], "Holy Panda · Foam");
        assert_eq!(reqs[1].body["params"]["badge"], "ON");
        assert_eq!(reqs[1].body["params"]["pulse"], true);

        assert_eq!(reqs[2].body["method"], "isleit.toast");
        assert_eq!(reqs[2].body["params"]["title"], "CLACKit");
        assert_eq!(reqs[2].body["params"]["value"], "Holy Panda");

        assert_eq!(reqs[3].body["method"], "isleit.removeWidget");
        assert_eq!(reqs[3].body["params"]["id"], "clackit");

        assert_eq!(reqs[4].body["params"]["token"], "wrong-token");
    }

    #[test]
    fn plugin_manifest_writes_expected_schema() {
        let tmp = std::env::temp_dir().join(format!("clackit_isleit_manifest_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        write_plugin_manifest(&tmp, "C:\\Program Files\\CLACKit\\clackit.exe").unwrap();

        let raw = std::fs::read(tmp.join("clackit.json")).unwrap();
        let parsed: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(parsed["id"], "clackit");
        assert_eq!(parsed["name"], "CLACKit");
        assert_eq!(parsed["accent"], "#F2D08F");
        assert_eq!(parsed["enabled"], true);
        assert_eq!(parsed["command"], "C:\\Program Files\\CLACKit\\clackit.exe");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn unreachable_port_returns_false_without_stalling() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = listener.local_addr().unwrap().port();
        drop(listener);

        let started = Instant::now();
        assert!(!send_rpc_sync(
            closed_port,
            "tok",
            "isleit.removeWidget",
            json!({ "id": PLUGIN_ID }),
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
