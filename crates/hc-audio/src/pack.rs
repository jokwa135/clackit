//! CLACKit Pack (`.hcp`) binary container loader and built-in catalog.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

const MAGIC: &[u8; 4] = b"HCLK";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchCategory {
    Linear,
    Tactile,
    Clicky,
    Topre,
    Custom,
}

impl SwitchCategory {
    pub const ALL: &'static [Self] = &[
        Self::Linear,
        Self::Tactile,
        Self::Clicky,
        Self::Topre,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Tactile => "Tactile",
            Self::Clicky => "Clicky",
            Self::Topre => "Topre",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Clone, Debug)]
pub struct PackEntry {
    pub id: String,
    pub name: String,
    pub category: SwitchCategory,
    pub stem_rgba: u32,
    pub is_custom: bool,
}

impl From<&PackMeta> for PackEntry {
    fn from(m: &PackMeta) -> Self {
        Self {
            id: m.id.to_string(),
            name: m.name.to_string(),
            category: m.category,
            stem_rgba: m.stem_rgba,
            is_custom: false,
        }
    }
}

pub fn is_stabilizer_key(code: &str) -> bool {
    matches!(
        code,
        "Space" | "Enter" | "NumpadEnter" | "Backspace" | "ShiftLeft" | "ShiftRight"
    )
}

#[derive(Clone, Copy, Debug)]
pub struct PackMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub category: SwitchCategory,
    /// Authentic mechanical switch stem color (0xRRGGBBAA)
    pub stem_rgba: u32,
}

pub const PACKS: &[PackMeta] = &[
    PackMeta { id: "c-mx-black-abs",    name: "C-MX Black ABS",    category: SwitchCategory::Linear,  stem_rgba: 0x52525BFF },
    PackMeta { id: "c-mx-black-pbt",    name: "C-MX Black PBT",    category: SwitchCategory::Linear,  stem_rgba: 0x3F3F46FF },
    PackMeta { id: "c-mx-blue-abs",     name: "C-MX Blue ABS",     category: SwitchCategory::Clicky,  stem_rgba: 0x3B82F6FF },
    PackMeta { id: "c-mx-blue-pbt",     name: "C-MX Blue PBT",     category: SwitchCategory::Clicky,  stem_rgba: 0x2563EBFF },
    PackMeta { id: "c-mx-brown-abs",    name: "C-MX Brown ABS",    category: SwitchCategory::Tactile, stem_rgba: 0xA16244FF },
    PackMeta { id: "c-mx-brown-pbt",    name: "C-MX Brown PBT",    category: SwitchCategory::Tactile, stem_rgba: 0x8C5236FF },
    PackMeta { id: "c-mx-red-abs",      name: "C-MX Red ABS",      category: SwitchCategory::Linear,  stem_rgba: 0xE04F5FFF },
    PackMeta { id: "c-mx-red-pbt",      name: "C-MX Red PBT",      category: SwitchCategory::Linear,  stem_rgba: 0xCC3B4BFF },
    PackMeta { id: "alps-blue",         name: "Alps Blue",         category: SwitchCategory::Clicky,  stem_rgba: 0x60A5FAFF },
    PackMeta { id: "holy-panda",        name: "Holy Panda",        category: SwitchCategory::Tactile, stem_rgba: 0xE8927CFF },
    PackMeta { id: "alpaca-linear",     name: "Alpaca Linear",     category: SwitchCategory::Linear,  stem_rgba: 0xE5A9B4FF },
    PackMeta { id: "eg-crystal-purple", name: "EG Crystal Purple", category: SwitchCategory::Tactile, stem_rgba: 0x9B6BE3FF },
    PackMeta { id: "eg-oreo",           name: "EG Oreo",           category: SwitchCategory::Tactile, stem_rgba: 0xD4D4D8FF },
    PackMeta { id: "gat-ink-black",     name: "Gat Ink Black",     category: SwitchCategory::Linear,  stem_rgba: 0x5A5A64FF },
    PackMeta { id: "gat-ink-red",       name: "Gat Ink Red",       category: SwitchCategory::Linear,  stem_rgba: 0xD94654FF },
    PackMeta { id: "gat-tealios",       name: "Gat Tealios",       category: SwitchCategory::Linear,  stem_rgba: 0x2DD4BFFF },
    PackMeta { id: "model-m-spring",    name: "Model-M Spring",    category: SwitchCategory::Clicky,  stem_rgba: 0xC8BFA8FF },
    PackMeta { id: "box-navy",          name: "Box Navy",          category: SwitchCategory::Clicky,  stem_rgba: 0x3B66B0FF },
    PackMeta { id: "nk-cream",          name: "NK Cream",          category: SwitchCategory::Linear,  stem_rgba: 0xEFE4C8FF },
    PackMeta { id: "topre-hybrid-pbt",  name: "Topre Hybrid PBT",  category: SwitchCategory::Topre,   stem_rgba: 0x8B5CF6FF },
    PackMeta { id: "topre-classic",     name: "Topre Classic",     category: SwitchCategory::Topre,   stem_rgba: 0x94A3B8FF },
    PackMeta { id: "studio-joy",        name: "Studio Joy",        category: SwitchCategory::Tactile, stem_rgba: 0xF59E0BFF },
];

pub fn embedded_pack_bytes(id: &str) -> Option<&'static [u8]> {
    Some(match id {
        "c-mx-black-abs"    => include_bytes!("../../../assets/packs/c-mx-black-abs.hcp"),
        "c-mx-black-pbt"    => include_bytes!("../../../assets/packs/c-mx-black-pbt.hcp"),
        "c-mx-blue-abs"     => include_bytes!("../../../assets/packs/c-mx-blue-abs.hcp"),
        "c-mx-blue-pbt"     => include_bytes!("../../../assets/packs/c-mx-blue-pbt.hcp"),
        "c-mx-brown-abs"    => include_bytes!("../../../assets/packs/c-mx-brown-abs.hcp"),
        "c-mx-brown-pbt"    => include_bytes!("../../../assets/packs/c-mx-brown-pbt.hcp"),
        "c-mx-red-abs"      => include_bytes!("../../../assets/packs/c-mx-red-abs.hcp"),
        "c-mx-red-pbt"      => include_bytes!("../../../assets/packs/c-mx-red-pbt.hcp"),
        "alps-blue"         => include_bytes!("../../../assets/packs/alps-blue.hcp"),
        "holy-panda"        => include_bytes!("../../../assets/packs/holy-panda.hcp"),
        "alpaca-linear"     => include_bytes!("../../../assets/packs/alpaca-linear.hcp"),
        "eg-crystal-purple" => include_bytes!("../../../assets/packs/eg-crystal-purple.hcp"),
        "eg-oreo"           => include_bytes!("../../../assets/packs/eg-oreo.hcp"),
        "gat-ink-black"     => include_bytes!("../../../assets/packs/gat-ink-black.hcp"),
        "gat-ink-red"       => include_bytes!("../../../assets/packs/gat-ink-red.hcp"),
        "gat-tealios"       => include_bytes!("../../../assets/packs/gat-tealios.hcp"),
        "model-m-spring"    => include_bytes!("../../../assets/packs/model-m-spring.hcp"),
        "box-navy"          => include_bytes!("../../../assets/packs/box-navy.hcp"),
        "nk-cream"          => include_bytes!("../../../assets/packs/nk-cream.hcp"),
        "topre-hybrid-pbt"  => include_bytes!("../../../assets/packs/topre-hybrid-pbt.hcp"),
        "topre-classic"     => include_bytes!("../../../assets/packs/topre-classic.hcp"),
        "studio-joy"        => include_bytes!("../../../assets/packs/studio-joy.hcp"),
        _ => return None,
    })
}

pub fn find_meta(id: &str) -> Option<&'static PackMeta> {
    PACKS.iter().find(|p| p.id == id)
}

#[derive(Clone, Debug, Deserialize)]
pub struct KeySlices {
    pub down: Vec<[u32; 2]>,
    #[serde(default)]
    pub up: Vec<[u32; 2]>,
}

#[derive(Deserialize)]
struct HcpHeader {
    id: String,
    name: String,
    sample_rate: u32,
    channels: u16,
    keys: HashMap<String, KeySlices>,
}

pub struct LoadedPack {
    pub id: String,
    pub name: String,
    pub sample_rate: u32,
    pub channels: usize,
    pub pcm: Vec<f32>,
    pub keys: HashMap<String, KeySlices>,
}

impl LoadedPack {
    pub fn pick_slice(&self, code: &str, down: bool) -> Option<[u32; 2]> {
        let normalized = if code == "NumpadEnter" { "Enter" } else { code };
        let entry = self
            .keys
            .get(code)
            .or_else(|| self.keys.get(normalized))
            .or_else(|| self.keys.get("default"))?;
        let list = if down { &entry.down } else { &entry.up };
        if list.is_empty() {
            return None;
        }
        let idx = fastrand::usize(..list.len());
        Some(list[idx])
    }

    pub fn total_frames(&self) -> usize {
        self.pcm.len() / self.channels.max(1)
    }
}

pub fn load_pack(id: &str) -> Result<Arc<LoadedPack>> {
    let bytes = embedded_pack_bytes(id).with_context(|| format!("unknown sound pack: {id}"))?;
    if bytes.len() < 12 || &bytes[0..4] != MAGIC {
        bail!("invalid .hcp header for {id}");
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into()?);
    if version != 1 {
        bail!("unsupported .hcp version {version}");
    }
    let header_len = u32::from_le_bytes(bytes[8..12].try_into()?) as usize;
    if bytes.len() < 12 + header_len {
        bail!("truncated .hcp header for {id}");
    }
    let header: HcpHeader = serde_json::from_slice(&bytes[12..12 + header_len])?;
    let flac_slice = bytes[12 + header_len..].to_vec();

    let (sample_rate, channels, pcm) = decode_audio_bytes(&flac_slice, Some("flac"))?;
    Ok(Arc::new(LoadedPack {
        id: header.id,
        name: header.name,
        sample_rate: if sample_rate > 0 { sample_rate } else { header.sample_rate },
        channels: if channels > 0 { channels } else { header.channels as usize },
        pcm,
        keys: header.keys,
    }))
}

pub fn decode_audio_bytes(bytes: &[u8], ext_hint: Option<&str>) -> Result<(u32, usize, Vec<f32>)> {
    let owned = bytes.to_vec();
    let mss = MediaSourceStream::new(Box::new(Cursor::new(owned)), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = ext_hint {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .context("probe audio")?;
    let mut format = probed.format;
    let track = format.default_track().context("no audio track")?;
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44100);
    let channels = track.codec_params.channels.map(|c| c.count()).unwrap_or(1);
    let track_id = track.id;

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .context("make audio decoder")?;
    let mut samples = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(symphonia::core::errors::Error::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(e) => return Err(anyhow::Error::from(e).context("next_packet")),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(symphonia::core::errors::Error::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(e) => return Err(anyhow::Error::from(e).context("decode packet")),
        };
        let buf = sample_buf.get_or_insert_with(|| {
            SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec())
        });
        buf.copy_interleaved_ref(decoded);
        samples.extend_from_slice(buf.samples());
    }
    Ok((sample_rate, channels, samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_embedded_packs_decode() {
        for meta in PACKS {
            let p = load_pack(meta.id).unwrap_or_else(|e| panic!("{}: {e:#}", meta.id));
            assert!(p.total_frames() > 1000, "{} had too few frames", meta.id);
        }
    }
}

/// Maps a DOM key code to its horizontal QWERTY stereo position (-1.0 left .. +1.0 right).
pub fn key_pan_position(code: &str) -> f32 {
    match code {
        "Escape" | "Backquote" | "Tab" | "CapsLock" | "ShiftLeft" | "ControlLeft" | "MetaLeft" | "Fn" => -1.0,
        "Enter" | "NumpadEnter" | "Backspace" | "Backslash" | "ShiftRight" | "BracketRight" | "Equal" => 1.0,
        "AltLeft" => -0.5,
        "AltRight" => 0.5,
        "Minus" | "BracketLeft" | "Semicolon" | "Quote" | "Slash" => 0.85,
        "Comma" => 0.4,
        "Period" => 0.6,
        "Space" => 0.0,
        "Insert" | "Delete" | "ArrowLeft" | "PrintScreen" => 0.78,
        "Home" | "End" | "ArrowUp" | "ArrowDown" | "ScrollLock" => 0.86,
        "PageUp" | "PageDown" | "ArrowRight" | "Pause" => 0.92,
        c if c.starts_with("Numpad") => 1.0,
        _ => {
            const ROWS: &[(&str, &str)] = &[
                ("Digit", "1234567890"),
                ("Key", "QWERTYUIOP"),
                ("Key", "ASDFGHJKL"),
                ("Key", "ZXCVBNM"),
            ];
            for (prefix, chars) in ROWS {
                if let Some(rest) = code.strip_prefix(prefix)
                    && rest.len() == 1
                    && let Some(idx) = chars.find(rest)
                {
                    let len = chars.len() as f32;
                    return (2.0 * idx as f32 - len + 1.0) / 10.0;
                }
            }
            0.0
        }
    }
}
