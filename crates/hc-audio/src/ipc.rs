//! Local authenticated JSON-RPC 2.0 server (`rpc.json`) matching RustyFiles' add-on convention.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub enum IpcCommand {
    Show,
    Hide,
    ToggleEnabled,
    SetEnabled(bool),
    SetPack(String),
    SetVolume(f32),
    SetStereo(f32),
    PlayDemo,
    SyncGlass {
        frost: Option<f32>,
        tint: Option<f32>,
        refraction: Option<f32>,
        saturation: Option<f32>,
        dark: Option<bool>,
    },
    Quit,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

fn generate_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let mut h = Sha256::new();
    h.update(format!("clackit-{pid}-{nanos}").as_bytes());
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

pub fn start_rpc_server<F, S>(data_dir: &Path, on_cmd: F, get_status: S) -> Result<RpcInfo>
where
    F: Fn(IpcCommand) + Send + Sync + 'static,
    S: Fn() -> Value + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let token = generate_token();
    let info = RpcInfo {
        port,
        token: token.clone(),
        pid: std::process::id(),
    };
    std::fs::create_dir_all(data_dir)?;
    let rpc_tmp = data_dir.join("rpc.json.tmp");
    std::fs::write(
        &rpc_tmp,
        serde_json::to_vec_pretty(&info).unwrap_or_default(),
    )?;
    std::fs::rename(&rpc_tmp, data_dir.join("rpc.json"))?;

    let on_cmd = Arc::new(on_cmd);
    let get_status = Arc::new(get_status);

    std::thread::Builder::new()
        .name("hc-rpc".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let tok = token.clone();
                let cmd_cb = on_cmd.clone();
                let status_cb = get_status.clone();
                std::thread::spawn(move || {
                    let _ = handle_conn(stream, &tok, &*cmd_cb, &*status_cb);
                });
            }
        })?;

    Ok(info)
}

fn handle_conn<F, S>(
    mut stream: TcpStream,
    expected_token: &str,
    on_cmd: &F,
    get_status: &S,
) -> std::io::Result<()>
where
    F: Fn(IpcCommand),
    S: Fn() -> Value,
{
    let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut content_length = 0usize;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    if content_length == 0 || content_length > 256 * 1024 {
        return write_resp(&mut stream, 400, json!({"error": "invalid body"}));
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body)?;
    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return write_resp(&mut stream, 400, json!({"error": "invalid json"})),
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    let tok = params.get("token").and_then(Value::as_str).unwrap_or("");
    if tok != expected_token {
        return write_resp(
            &mut stream,
            403,
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32001, "message": "unauthorized"}}),
        );
    }

    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let result = match method {
        "clackit.ping" => json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}),
        "clackit.status" => get_status(),
        "clackit.show" => {
            on_cmd(IpcCommand::Show);
            json!({"ok": true})
        }
        "clackit.hide" => {
            on_cmd(IpcCommand::Hide);
            json!({"ok": true})
        }
        "clackit.toggle" => {
            on_cmd(IpcCommand::ToggleEnabled);
            json!({"ok": true})
        }
        "clackit.set_enabled" => {
            if let Some(b) = params.get("enabled").and_then(Value::as_bool) {
                on_cmd(IpcCommand::SetEnabled(b));
            }
            json!({"ok": true})
        }
        "clackit.set_pack" => {
            if let Some(p) = params.get("pack").and_then(Value::as_str) {
                on_cmd(IpcCommand::SetPack(p.to_string()));
            }
            json!({"ok": true})
        }
        "clackit.set_volume" => {
            if let Some(v) = params.get("volume").and_then(Value::as_f64) {
                on_cmd(IpcCommand::SetVolume(v as f32));
            }
            json!({"ok": true})
        }
        "clackit.set_stereo" => {
            if let Some(v) = params.get("stereo").and_then(Value::as_f64) {
                on_cmd(IpcCommand::SetStereo(v as f32));
            }
            json!({"ok": true})
        }
        "clackit.play_demo" => {
            on_cmd(IpcCommand::PlayDemo);
            json!({"ok": true})
        }
        "clackit.syncGlass" => {
            on_cmd(IpcCommand::SyncGlass {
                frost: params.get("frost").and_then(Value::as_f64).map(|v| v as f32),
                tint: params.get("tint").and_then(Value::as_f64).map(|v| v as f32),
                refraction: params.get("refraction").and_then(Value::as_f64).map(|v| v as f32),
                saturation: params.get("saturation").and_then(Value::as_f64).map(|v| v as f32),
                dark: params.get("dark").and_then(Value::as_bool),
            });
            json!({"ok": true})
        }
        "clackit.quit" => {
            on_cmd(IpcCommand::Quit);
            json!({"ok": true})
        }
        _ => {
            return write_resp(
                &mut stream,
                200,
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}}),
            );
        }
    };

    write_resp(&mut stream, 200, json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn write_resp(stream: &mut TcpStream, status: u16, body: Value) -> std::io::Result<()> {
    let payload = body.to_string();
    let status_text = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {status_text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(payload.as_bytes())?;
    stream.flush()
}
