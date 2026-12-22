//! Optional live integration bridge to HyperIsle (Dynamic Island companion).
//!
//! Discovers HyperIsle's loopback JSON-RPC 2.0 server (`rpc.json`) if running, registers
//! HyperClack as a live plugin card, updates the card on switch/volume/power changes,
//! fires ephemeral Dynamic Island toasts on switch or power toggles, and removes the card on exit.
//! Silently no-ops with zero overhead when HyperIsle is not installed or not running.

use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

fn candidate_rpc_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(custom) = std::env::var("HYPERISLE_DATA_DIR") {
        let t = custom.trim();
        if !t.is_empty() {
            out.push(PathBuf::from(t).join("rpc.json"));
        }
    }
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        out.push(base.join("hyperisle").join("rpc.json"));
        out.push(base.join("rustyfiles").join("hyperisle").join("rpc.json"));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        out.push(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("hyperisle")
                .join("rpc.json"),
        );
    }
    out
}

fn find_hyperisle_rpc() -> Option<(u16, String)> {
    for path in candidate_rpc_files() {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let Some(port) = v.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()) else {
            continue;
        };
        let Some(token) = v.get("token").and_then(Value::as_str) else {
            continue;
        };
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
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(350)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(350)));
    let req = format!(
        "POST /jsonrpc HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).is_ok()
}

fn rgba_to_hex(rgba: u32) -> String {
    let r = (rgba >> 24) & 0xFF;
    let g = (rgba >> 16) & 0xFF;
    let b = (rgba >> 8) & 0xFF;
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn current_exe_cmd() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn widget_payload(
    pack_name: &str,
    category: &str,
    enabled: bool,
    volume: f32,
    accent: &str,
    cmd: &str,
) -> Value {
    let vol_pct = (volume.clamp(0.0, 1.0) * 100.0).round() as u32;
    let sub = if enabled {
        format!("{category} · {vol_pct}%")
    } else {
        format!("{category} · Muted")
    };
    json!({
        "id": "hyperclack",
        "title": "HyperClack",
        "value": pack_name,
        "sub": sub,
        "badge": if enabled { "ON" } else { "OFF" },
        "progress": if enabled { volume.clamp(0.0, 1.0) } else { 0.0 },
        "accent": accent,
        "pulse": enabled,
        "command": cmd,
    })
}

/// Registers HyperClack in HyperIsle's Plugins tab and pushes its initial live dashboard card.
pub fn register_and_push(
    pack_name: &'static str,
    category: &'static str,
    enabled: bool,
    volume: f32,
    stem_rgba: u32,
) {
    let accent = rgba_to_hex(stem_rgba);
    let cmd = current_exe_cmd();
    std::thread::spawn(move || {
        let Some((port, token)) = find_hyperisle_rpc() else {
            return;
        };
        let _ = send_rpc_sync(
            port,
            &token,
            "hyperisle.registerPlugin",
            json!({
                "id": "hyperclack",
                "name": "HyperClack",
                "description": "Mechanical keyboard acoustic synthesizer",
                "command": cmd,
                "accent": accent,
                "source": "hyperclack",
                "enabled": enabled,
            }),
        );
        let payload = widget_payload(pack_name, category, enabled, volume, &accent, &cmd);
        let _ = send_rpc_sync(port, &token, "hyperisle.pushWidget", payload);
    });
}

/// Pushes an updated live HyperClack card (and optional Dynamic Island toast) to HyperIsle.
pub fn push_state(
    pack_name: &'static str,
    category: &'static str,
    enabled: bool,
    volume: f32,
    stem_rgba: u32,
    toast_value: Option<String>,
) {
    let accent = rgba_to_hex(stem_rgba);
    let cmd = current_exe_cmd();
    std::thread::spawn(move || {
        let Some((port, token)) = find_hyperisle_rpc() else {
            return;
        };
        let payload = widget_payload(pack_name, category, enabled, volume, &accent, &cmd);
        if !send_rpc_sync(port, &token, "hyperisle.pushWidget", payload) {
            return;
        }
        if let Some(msg) = toast_value {
            let _ = send_rpc_sync(
                port,
                &token,
                "hyperisle.toast",
                json!({
                    "title": "HyperClack",
                    "value": msg,
                    "accent": accent,
                    "duration_ms": 1800,
                }),
            );
        }
    });
}

/// Removes HyperClack's live dashboard card from HyperIsle on clean exit.
pub fn remove_widget() {
    let Some((port, token)) = find_hyperisle_rpc() else {
        return;
    };
    let _ = send_rpc_sync(
        port,
        &token,
        "hyperisle.removeWidget",
        json!({ "id": "hyperclack" }),
    );
}
