//! Custom sound pack registry, Mechvibes folder importer, and
//! Single-Sound Auto-Pack Synthesizer (derives a full keyboard pack from 1 audio sample).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::pack::{
    KeySlices, LoadedPack, PACKS, PackEntry, SwitchCategory, decode_audio_bytes, load_pack,
};
use crate::settings::custom_packs_dir;

#[derive(Serialize, Deserialize)]
struct CustomManifest {
    id: String,
    name: String,
    stem_rgba: u32,
    sample_rate: u32,
    channels: usize,
    bank_file: String,
    keys: HashMap<String, KeySlicesSer>,
}

#[derive(Serialize, Deserialize)]
struct KeySlicesSer {
    down: Vec<[u32; 2]>,
    #[serde(default)]
    up: Vec<[u32; 2]>,
}

impl From<KeySlicesSer> for KeySlices {
    fn from(s: KeySlicesSer) -> Self {
        Self { down: s.down, up: s.up }
    }
}

/// Returns all built-in packs followed by any valid custom packs on disk.
pub fn all_pack_entries(data_dir: &Path) -> Vec<PackEntry> {
    let mut out: Vec<PackEntry> = PACKS.iter().map(PackEntry::from).collect();
    out.extend(scan_custom_packs(data_dir));
    out
}

/// Scans `%LOCALAPPDATA%\clackit\packs\` for generated single-sound packs and Mechvibes packs.
pub fn scan_custom_packs(data_dir: &Path) -> Vec<PackEntry> {
    let dir = custom_packs_dir(data_dir);
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for ent in rd.flatten() {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("clackit-custom.json");
        if let Ok(bytes) = fs::read(&manifest_path)
            && let Ok(m) = serde_json::from_slice::<CustomManifest>(&bytes)
        {
            entries.push(PackEntry {
                id: m.id,
                name: m.name,
                category: SwitchCategory::Custom,
                stem_rgba: m.stem_rgba,
            });
            continue;
        }

        let cfg_path = path.join("config.json");
        if let Ok(bytes) = fs::read(&cfg_path)
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes)
        {
            let folder = ent.file_name().to_string_lossy().into_owned();
            let name = v
                .get("name")
                .and_then(|s| s.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&folder)
                .to_string();
            let stem = stem_from_slug(&folder);
            entries.push(PackEntry {
                id: format!("mv:{folder}"),
                name,
                category: SwitchCategory::Custom,
                stem_rgba: stem,
            });
        }
    }
    entries.sort_by_key(|e| e.name.to_lowercase());
    entries
}

/// Loads either a built-in `.hcp` pack or a custom/Mechvibes pack from `data_dir`.
pub fn load_any_pack(id: &str, data_dir: &Path) -> Result<Arc<LoadedPack>> {
    if let Some(slug) = id.strip_prefix("custom:") {
        let folder = custom_packs_dir(data_dir).join(slug);
        let bytes = fs::read(folder.join("clackit-custom.json"))
            .with_context(|| format!("missing custom manifest for {id}"))?;
        let m: CustomManifest = serde_json::from_slice(&bytes)?;
        let bank_bytes = fs::read(folder.join(&m.bank_file))
            .with_context(|| format!("missing bank audio for {id}"))?;
        let ext = Path::new(&m.bank_file).extension().and_then(|e| e.to_str());
        let (sr, ch, pcm) = decode_audio_bytes(&bank_bytes, ext)?;
        let keys = m.keys.into_iter().map(|(k, v)| (k, v.into())).collect();
        return Ok(Arc::new(LoadedPack {
            id: m.id,
            name: m.name,
            sample_rate: sr,
            channels: ch,
            pcm,
            keys,
        }));
    }
    if let Some(folder_name) = id.strip_prefix("mv:") {
        return load_mechvibes_pack(&custom_packs_dir(data_dir).join(folder_name), id);
    }
    load_pack(id)
}

/// Synthesizes a full multi-zone keyboard pack from a single user audio file (`.wav`, `.mp3`, `.flac`, `.ogg`).
pub fn import_single_sound(src_path: &Path, data_dir: &Path) -> Result<PackEntry> {
    let raw = fs::read(src_path).with_context(|| format!("read {}", src_path.display()))?;
    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let (src_sr, src_ch, src_pcm) =
        decode_audio_bytes(&raw, ext.as_deref()).context("decode user audio")?;
    if src_pcm.is_empty() {
        bail!("audio file contained no samples");
    }

    // Downmix to mono for clean acoustic shaping, then resample to 44.1 kHz
    let mono_src: Vec<f32> = if src_ch <= 1 {
        src_pcm
    } else {
        src_pcm
            .chunks_exact(src_ch)
            .map(|fr| fr.iter().sum::<f32>() / src_ch as f32)
            .collect()
    };
    let sr = 44100u32;
    let resampled = if src_sr == sr {
        mono_src
    } else {
        resample_linear(&mono_src, src_sr as f64 / sr as f64)
    };

    // Keep up to 420 ms starting just before the hit, with a smooth fade-out
    let max_len = (sr as usize * 42) / 100;
    let onset = find_hit_onset(&resampled, sr as usize, max_len).context("audio file is silent")?;
    let end = (onset + max_len).min(resampled.len());
    let mut base: Vec<f32> = resampled[onset..end].to_vec();
    let fade_len = (base.len() / 6).clamp(32, 800);
    let b_len = base.len();
    for (i, s) in base[b_len.saturating_sub(fade_len)..].iter_mut().enumerate() {
        let t = 1.0 - (i as f32 / fade_len as f32);
        *s *= t * t;
    }
    let norm = 0.88 / peak_of(&base).max(1e-5);
    for s in &mut base {
        *s *= norm;
    }

    // Build contiguous mono PCM bank of tailored key-zone + stabilizer + key-up variants
    let mut bank: Vec<f32> = Vec::with_capacity(base.len() * 14);
    let mut push_var = |clip: Vec<f32>| -> [u32; 2] {
        let start = bank.len() as u32;
        let len = clip.len() as u32;
        bank.extend_from_slice(&clip);
        bank.extend(std::iter::repeat_n(0.0f32, 64)); // guard silence between slices
        [start, len]
    };

    // 4 subtle alpha row variants (+3.0%, +1.0%, -1.2%, -3.2%)
    let r_num = push_var(shape_variant(&base, 1.030, 0.0, 0.0, false));
    let r_top = push_var(shape_variant(&base, 1.010, 0.05, 0.0, false));
    let r_home = push_var(shape_variant(&base, 0.988, 0.12, 0.0, false));
    let r_bot = push_var(shape_variant(&base, 0.968, 0.18, 0.0, false));
    let mod_down = push_var(shape_variant(&base, 0.935, 0.28, 0.0, false));
    let shift_down = push_var(shape_variant(&base, 0.900, 0.34, 0.0, false));
    let enter_down = push_var(shape_variant(&base, 0.870, 0.38, 0.15, false));
    let space_down = push_var(add_body_knock(
        shape_variant(&base, 0.820, 0.45, 0.22, false),
        sr,
    ));

    // Synthesized key-up releases derived from user's own sound (+13% pitch, HPF, 55% shorter)
    let up_alpha = push_var(shape_variant(&base, 1.135, 0.0, 0.0, true));
    let up_mod = push_var(shape_variant(&base, 1.060, 0.10, 0.0, true));
    let up_space = push_var(shape_variant(&base, 0.980, 0.18, 0.0, true));

    let mut keys: HashMap<String, KeySlicesSer> = HashMap::new();
    keys.insert(
        "default".into(),
        KeySlicesSer { down: vec![r_top, r_home], up: vec![up_alpha] },
    );
    for code in [
        "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9",
        "Digit0", "Minus", "Equal", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10",
        "F11", "F12", "Escape",
    ] {
        keys.insert(code.into(), KeySlicesSer { down: vec![r_num], up: vec![up_alpha] });
    }
    for code in [
        "KeyQ", "KeyW", "KeyE", "KeyR", "KeyT", "KeyY", "KeyU", "KeyI", "KeyO", "KeyP",
        "BracketLeft", "BracketRight",
    ] {
        keys.insert(code.into(), KeySlicesSer { down: vec![r_top], up: vec![up_alpha] });
    }
    for code in [
        "KeyA", "KeyS", "KeyD", "KeyF", "KeyG", "KeyH", "KeyJ", "KeyK", "KeyL", "Semicolon",
        "Quote",
    ] {
        keys.insert(code.into(), KeySlicesSer { down: vec![r_home], up: vec![up_alpha] });
    }
    for code in ["KeyZ", "KeyX", "KeyC", "KeyV", "KeyB", "KeyN", "KeyM", "Comma", "Period", "Slash"] {
        keys.insert(code.into(), KeySlicesSer { down: vec![r_bot], up: vec![up_alpha] });
    }
    for code in [
        "Tab", "Backslash", "CapsLock", "ControlLeft", "ControlRight", "MetaLeft", "MetaRight",
        "AltLeft", "AltRight", "Fn", "Menu", "Insert", "Delete", "Home", "End", "PageUp",
        "PageDown", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight",
    ] {
        keys.insert(code.into(), KeySlicesSer { down: vec![mod_down], up: vec![up_mod] });
    }
    for code in ["ShiftLeft", "ShiftRight"] {
        keys.insert(code.into(), KeySlicesSer { down: vec![shift_down], up: vec![up_mod] });
    }
    for code in ["Enter", "NumpadEnter", "Backspace"] {
        keys.insert(code.into(), KeySlicesSer { down: vec![enter_down], up: vec![up_mod] });
    }
    keys.insert("Space".into(), KeySlicesSer { down: vec![space_down], up: vec![up_space] });

    let stem_name = src_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Custom")
        .trim();
    let display_name = if stem_name.is_empty() { "Custom" } else { stem_name }.to_string();
    let slug = sanitize_slug(&display_name);
    let packs_root = custom_packs_dir(data_dir);
    let mut final_slug = slug.clone();
    let mut suffix = 2u32;
    while packs_root.join(&final_slug).exists() {
        final_slug = format!("{slug}-{suffix}");
        suffix += 1;
    }

    let out_dir = packs_root.join(&final_slug);
    fs::create_dir_all(&out_dir)?;
    write_wav_16(&out_dir.join("bank.wav"), sr, &bank)?;

    let id = format!("custom:{final_slug}");
    let stem_rgba = stem_from_slug(&final_slug);
    let manifest = CustomManifest {
        id: id.clone(),
        name: display_name.clone(),
        stem_rgba,
        sample_rate: sr,
        channels: 1,
        bank_file: "bank.wav".into(),
        keys,
    };
    fs::write(
        out_dir.join("clackit-custom.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;

    Ok(PackEntry {
        id,
        name: display_name,
        category: SwitchCategory::Custom,
        stem_rgba,
    })
}

fn peak_of(pcm: &[f32]) -> f32 {
    pcm.iter().fold(0.0f32, |m, &x| m.max(x.abs()))
}

/// Finds where the clip should start (with 1.5 ms of pre-roll), or `None` for silence.
/// Uses the first audible sound, unless the loudest part lies beyond `max_len` of it. Then it
/// starts at the beginning of that louder hit.
fn find_hit_onset(pcm: &[f32], sr: usize, max_len: usize) -> Option<usize> {
    let peak = peak_of(pcm);
    if peak < 1e-5 {
        return None;
    }
    let loud = |x: &f32| x.abs() >= peak * 0.04;
    let mut onset = pcm.iter().position(loud)?;
    let hit_at = pcm.iter().position(|x| x.abs() >= peak * 0.5)?;
    if hit_at >= onset + max_len {
        // Walk back in 1 ms steps, for at most 60 ms, until the attack has faded out
        let step = (sr / 1000).max(1);
        let attack = |x: &f32| x.abs() >= peak * 0.15;
        onset = hit_at;
        for _ in 0..60 {
            let from = onset.saturating_sub(step);
            if from == onset || !pcm[from..onset].iter().any(attack) {
                break;
            }
            onset = from;
        }
    }
    Some(onset.saturating_sub((sr * 15) / 10_000))
}

fn resample_linear(src: &[f32], step: f64) -> Vec<f32> {
    if src.is_empty() || step <= 0.0 {
        return Vec::new();
    }
    let out_len = ((src.len() as f64) / step).floor().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let p = i as f64 * step;
        let idx = p as usize;
        let frac = (p - idx as f64) as f32;
        let a = src.get(idx).copied().unwrap_or(0.0);
        let b = src.get(idx + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
    }
    out
}

fn shape_variant(
    src: &[f32],
    pitch_step: f64,
    warm_lp: f32,
    low_boost: f32,
    release_env: bool,
) -> Vec<f32> {
    let mut out = resample_linear(src, pitch_step);
    if release_env {
        // Shorten to 55% and high-pass (~900 Hz @ 44.1kHz) so key-up sounds crisp and light
        let keep = ((out.len() * 55) / 100).max(64);
        out.truncate(keep);
        let mut prev_x = 0.0f32;
        let mut prev_y = 0.0f32;
        let n = out.len().max(1) as f32;
        for (i, s) in out.iter_mut().enumerate() {
            let hp = 0.88 * (prev_y + *s - prev_x);
            prev_x = *s;
            prev_y = hp;
            let env = (1.0 - (i as f32 / n)).powf(1.6) * 0.72;
            *s = (hp * env).clamp(-0.95, 0.95);
        }
        return out;
    }

    if warm_lp > 0.001 || low_boost > 0.001 {
        let mut lp = 0.0f32;
        let mut sub = 0.0f32;
        let lp_alpha = (1.0 - warm_lp * 0.65).clamp(0.2, 1.0);
        for s in &mut out {
            lp += (*s - lp) * lp_alpha;
            sub += (*s - sub) * 0.06;
            *s = (lp + sub * low_boost).clamp(-0.95, 0.95);
        }
    }
    out
}

fn add_body_knock(mut clip: Vec<f32>, sr: u32) -> Vec<f32> {
    let delay = (sr as usize * 11) / 1000;
    let orig = clip.clone();
    for i in delay..clip.len() {
        clip[i] = (clip[i] + orig[i - delay] * 0.24).clamp(-0.95, 0.95);
    }
    clip
}

fn write_wav_16(path: &Path, sr: u32, mono: &[f32]) -> Result<()> {
    let data_bytes = (mono.len() * 2) as u32;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // Mono
    buf.extend_from_slice(&sr.to_le_bytes());
    buf.extend_from_slice(&(sr * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in mono {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        buf.extend_from_slice(&q.to_le_bytes());
    }
    fs::write(path, buf)?;
    Ok(())
}

fn sanitize_slug(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = s.trim_matches('-');
    if trimmed.is_empty() {
        "custom-pack".into()
    } else {
        trimmed.to_string()
    }
}

fn stem_from_slug(slug: &str) -> u32 {
    const PALETTE: &[u32] = &[
        0x38BDF8FF, 0xF472B6FF, 0x34D399FF, 0xFBBF24FF, 0xA78BFAFF, 0xFB7185FF, 0x2DD4BFFF,
        0xFB923CFF,
    ];
    let mut h = Sha256::new();
    h.update(slug.as_bytes());
    let d = h.finalize();
    PALETTE[(d[0] as usize) % PALETTE.len()]
}

/// Converts interleaved audio to `ch_out` channels at `sr_out`, so clips can share one bank.
fn match_format(pcm: &[f32], ch: usize, sr: u32, ch_out: usize, sr_out: u32) -> Vec<f32> {
    let ch = ch.max(1);
    if ch == ch_out && sr == sr_out {
        return pcm.to_vec();
    }
    let step = sr as f64 / sr_out as f64;
    let planes: Vec<Vec<f32>> = (0..ch_out)
        .map(|c| {
            let plane: Vec<f32> = pcm
                .chunks_exact(ch)
                .map(|fr| if ch_out == 1 { fr.iter().sum::<f32>() / ch as f32 } else { fr[c.min(ch - 1)] })
                .collect();
            resample_linear(&plane, step)
        })
        .collect();
    (0..planes[0].len()).flat_map(|i| planes.iter().map(move |p| p[i])).collect()
}

fn load_mechvibes_pack(dir: &Path, id: &str) -> Result<Arc<LoadedPack>> {
    let cfg_bytes = fs::read(dir.join("config.json"))?;
    let cfg: serde_json::Value = serde_json::from_slice(&cfg_bytes)?;
    let name = cfg
        .get("name")
        .and_then(|s| s.as_str())
        .unwrap_or("Mechvibes Pack")
        .to_string();
    let key_type = cfg
        .get("key_define_type")
        .and_then(|s| s.as_str())
        .unwrap_or("single");
    let defines = cfg
        .get("defines")
        .and_then(|d| d.as_object())
        .context("missing defines in Mechvibes config.json")?;

    let mut keys: HashMap<String, KeySlices> = HashMap::new();

    if key_type == "multi" {
        let mut bank: Vec<f32> = Vec::new();
        let mut sr_out = 44100u32;
        let mut ch_out = 1usize;
        let mut first = true;
        for (kcode, val) in defines {
            let Some(fname) = val.as_str() else { continue };
            let fpath = dir.join(fname);
            let Ok(bytes) = fs::read(&fpath) else { continue };
            let ext = fpath.extension().and_then(|e| e.to_str());
            let Ok((sr, ch, pcm)) = decode_audio_bytes(&bytes, ext) else {
                continue;
            };
            if first {
                sr_out = sr;
                ch_out = ch.clamp(1, 2);
                first = false;
            }
            let matched = match_format(&pcm, ch, sr, ch_out, sr_out);
            let start_frame = (bank.len() / ch_out) as u32;
            let len_frames = (matched.len() / ch_out) as u32;
            bank.extend_from_slice(&matched);
            let dom = mechvibes_code_to_dom(kcode);
            let entry = keys
                .entry(dom.to_string())
                .or_insert_with(|| KeySlices { down: Vec::new(), up: Vec::new() });
            entry.down.push([start_frame, len_frames]);
            keys.entry("default".into())
                .or_insert_with(|| KeySlices { down: Vec::new(), up: Vec::new() })
                .down
                .push([start_frame, len_frames]);
        }
        return Ok(Arc::new(LoadedPack {
            id: id.to_string(),
            name,
            sample_rate: sr_out,
            channels: ch_out,
            pcm: bank,
            keys,
        }));
    }

    // "single" sprite mode
    let sound_file = cfg
        .get("sound")
        .and_then(|s| s.as_str())
        .context("missing sound file in Mechvibes config.json")?;
    let sound_path = dir.join(sound_file);
    let sound_bytes = fs::read(&sound_path)?;
    let ext = sound_path.extension().and_then(|e| e.to_str());
    let (sr, ch, pcm) = decode_audio_bytes(&sound_bytes, ext)?;
    for (kcode, val) in defines {
        let Some(arr) = val.as_array() else { continue };
        if arr.len() < 2 {
            continue;
        }
        let start_ms = arr[0].as_f64().unwrap_or(0.0);
        let dur_ms = arr[1].as_f64().unwrap_or(0.0);
        if dur_ms <= 1.0 {
            continue;
        }
        let start_f = ((start_ms / 1000.0) * sr as f64).round() as u32;
        let len_f = ((dur_ms / 1000.0) * sr as f64).round() as u32;
        let dom = mechvibes_code_to_dom(kcode);
        keys.entry(dom.to_string())
            .or_insert_with(|| KeySlices { down: Vec::new(), up: Vec::new() })
            .down
            .push([start_f, len_f]);
        keys.entry("default".into())
            .or_insert_with(|| KeySlices { down: Vec::new(), up: Vec::new() })
            .down
            .push([start_f, len_f]);
    }
    Ok(Arc::new(LoadedPack {
        id: id.to_string(),
        name,
        sample_rate: sr,
        channels: ch.max(1),
        pcm,
        keys,
    }))
}

fn mechvibes_code_to_dom(code: &str) -> &'static str {
    match code {
        "1" => "Escape",
        "2" => "Digit1", "3" => "Digit2", "4" => "Digit3", "5" => "Digit4", "6" => "Digit5",
        "7" => "Digit6", "8" => "Digit7", "9" => "Digit8", "10" => "Digit9", "11" => "Digit0",
        "12" => "Minus", "13" => "Equal", "14" => "Backspace", "15" => "Tab",
        "16" => "KeyQ", "17" => "KeyW", "18" => "KeyE", "19" => "KeyR", "20" => "KeyT",
        "21" => "KeyY", "22" => "KeyU", "23" => "KeyI", "24" => "KeyO", "25" => "KeyP",
        "26" => "BracketLeft", "27" => "BracketRight", "28" => "Enter", "29" => "ControlLeft",
        "30" => "KeyA", "31" => "KeyS", "32" => "KeyD", "33" => "KeyF", "34" => "KeyG",
        "35" => "KeyH", "36" => "KeyJ", "37" => "KeyK", "38" => "KeyL", "39" => "Semicolon",
        "40" => "Quote", "41" => "Backquote", "42" => "ShiftLeft", "43" => "Backslash",
        "44" => "KeyZ", "45" => "KeyX", "46" => "KeyC", "47" => "KeyV", "48" => "KeyB",
        "49" => "KeyN", "50" => "KeyM", "51" => "Comma", "52" => "Period", "53" => "Slash",
        "54" => "ShiftRight", "56" => "AltLeft", "57" => "Space", "58" => "CapsLock",
        _ => "default",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_sound_import_generates_full_keyboard_pack() {
        let tmp = std::env::temp_dir().join("clackit_test_single_import");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // Synthesize a 90ms click impulse WAV
        let sr = 44100u32;
        let len = (sr as usize * 9) / 100;
        let mut samples = Vec::with_capacity(len);
        for i in 0..len {
            let t = i as f32 / sr as f32;
            let s = (t * 2.0 * std::f32::consts::PI * 1400.0).sin() * (-t * 55.0).exp();
            samples.push(s);
        }
        let wav_path = tmp.join("WoodClick.wav");
        write_wav_16(&wav_path, sr, &samples).unwrap();

        let entry = import_single_sound(&wav_path, &tmp).unwrap();
        assert_eq!(entry.name, "WoodClick");
        assert_eq!(entry.category, SwitchCategory::Custom);

        let loaded = load_any_pack(&entry.id, &tmp).unwrap();
        for code in ["KeyQ", "KeyA", "KeyZ", "Space", "Enter", "Backspace"] {
            assert!(loaded.pick_slice(code, true).is_some(), "missing down for {code}");
            assert!(loaded.pick_slice(code, false).is_some(), "missing up for {code}");
        }
        assert_ne!(
            loaded.pick_slice("KeyQ", true),
            loaded.pick_slice("Space", true),
            "Space should have distinct stabilizer slice"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn import_uses_the_loud_hit_even_when_it_comes_late() {
        let sr = 44_100usize;
        let pcm: Vec<f32> = (0..sr * 2)
            .map(|i| (i as f32 * 0.2).sin() * if i < sr * 6 / 10 { 0.05 } else { 0.9 })
            .collect();
        let max_len = sr * 42 / 100;
        let onset = find_hit_onset(&pcm, sr, max_len).unwrap();
        assert!(onset.abs_diff(sr * 6 / 10) < sr / 100, "onset {onset}");
        assert!(peak_of(&pcm[onset..onset + max_len]) > 0.85);
        assert_eq!(find_hit_onset(&[0.0; 500], sr, max_len), None);
    }

    #[test]
    fn mixed_formats_keep_their_duration() {
        let stereo_22k = vec![0.5f32; 2205 * 2];
        let mono_44k = match_format(&stereo_22k, 2, 22_050, 1, 44_100);
        assert!(mono_44k.len().abs_diff(4410) <= 2);
        let stereo_44k = match_format(&vec![0.5; 4410], 1, 44_100, 2, 44_100);
        assert_eq!(stereo_44k.len(), 8820);
    }
}
