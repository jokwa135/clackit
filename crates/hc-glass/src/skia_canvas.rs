//! Cross-platform (macOS / Linux) anti-aliased `tiny-skia` + `fontdue` Canvas backend
//! matching the exact `hc_glass::d2d` drawing API used by `hyperclack::ui`.

use std::collections::HashMap;
use std::sync::OnceLock;

use fontdue::{Font, FontSettings};
use tiny_skia::{
    Color as SkColor, FillRule, IntSize, LineCap, Mask, Paint, Path, PathBuilder, Pixmap,
    PixmapMut, PixmapPaint, Rect, Stroke, Transform,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    pub fn from_rgba_u32(hex: u32) -> Self {
        Self {
            r: ((hex >> 24) & 0xFF) as f32 / 255.0,
            g: ((hex >> 16) & 0xFF) as f32 / 255.0,
            b: ((hex >> 8) & 0xFF) as f32 / 255.0,
            a: (hex & 0xFF) as f32 / 255.0,
        }
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self { a: a.clamp(0.0, 1.0), ..self }
    }

    fn to_skia(self) -> SkColor {
        SkColor::from_rgba(
            self.r.clamp(0.0, 1.0),
            self.g.clamp(0.0, 1.0),
            self.b.clamp(0.0, 1.0),
            self.a.clamp(0.0, 1.0),
        )
        .unwrap_or(SkColor::TRANSPARENT)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontWeight {
    Normal,
    Medium,
    SemiBold,
    Bold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

struct FontBank {
    regular: Option<Font>,
    bold: Option<Font>,
}

static FONTS: OnceLock<FontBank> = OnceLock::new();

fn fonts() -> &'static FontBank {
    FONTS.get_or_init(|| {
        let regular_candidates = [
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
            "/Library/Fonts/Arial.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ];
        let bold_candidates = [
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
            "/Library/Fonts/Arial Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ];
        let load = |paths: &[&str]| -> Option<Font> {
            for p in paths {
                if let Ok(bytes) = std::fs::read(p) {
                    if let Ok(f) = Font::from_bytes(bytes, FontSettings::default()) {
                        return Some(f);
                    }
                }
            }
            None
        };
        let regular = load(&regular_candidates);
        let bold = load(&bold_candidates).or_else(|| {
            regular_candidates.iter().find_map(|p| {
                std::fs::read(p)
                    .ok()
                    .and_then(|b| Font::from_bytes(b, FontSettings::default()).ok())
            })
        });
        FontBank { regular, bold }
    })
}

pub struct SkiaRenderer {
    pub pixmap: Pixmap,
    pub scale: f32,
    bmp_cache: HashMap<&'static str, Pixmap>,
}

impl SkiaRenderer {
    pub fn new(width_px: u32, height_px: u32, scale: f32) -> Self {
        let w = width_px.max(1);
        let h = height_px.max(1);
        Self {
            pixmap: Pixmap::new(w, h).expect("pixmap allocation failed"),
            scale: scale.max(1.0),
            bmp_cache: HashMap::new(),
        }
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32, scale: f32) {
        let w = width_px.max(1);
        let h = height_px.max(1);
        self.scale = scale.max(1.0);
        if self.pixmap.width() != w || self.pixmap.height() != h {
            if let Some(pm) = Pixmap::new(w, h) {
                self.pixmap = pm;
            }
        }
    }

    pub fn begin(&mut self) -> Canvas<'_> {
        self.pixmap.fill(SkColor::TRANSPARENT);
        Canvas {
            pixmap: self.pixmap.as_mut(),
            scale: self.scale,
            transform: Transform::from_scale(self.scale, self.scale),
            clips: Vec::new(),
            bmp_cache: &mut self.bmp_cache,
        }
    }
}

pub struct Canvas<'a> {
    pixmap: PixmapMut<'a>,
    scale: f32,
    transform: Transform,
    clips: Vec<Mask>,
    bmp_cache: &'a mut HashMap<&'static str, Pixmap>,
}

impl<'a> Canvas<'a> {
    pub fn set_font(&mut self, _family: &str) {}

    fn current_clip(&self) -> Option<&Mask> {
        self.clips.last()
    }

    pub fn push_clip_round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let pw = self.pixmap.width();
        let ph = self.pixmap.height();
        let Some(mut mask) = Mask::new(pw, ph) else {
            return;
        };
        if let Some(path) = round_rect_path(x, y, w, h, r) {
            mask.fill_path(&path, FillRule::Winding, true, self.transform);
        }
        if let Some(prev) = self.clips.last() {
            let dst = mask.data_mut();
            let src = prev.data();
            for (d, &s) in dst.iter_mut().zip(src.iter()) {
                *d = ((*d as u16 * s as u16) / 255) as u8;
            }
        }
        self.clips.push(mask);
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    pub fn set_scale_around(&mut self, cx: f32, cy: f32, sx: f32, sy: f32) {
        let base = Transform::from_scale(self.scale, self.scale);
        let t = Transform::from_translate(cx, cy)
            .pre_scale(sx, sy)
            .pre_translate(-cx, -cy);
        self.transform = base.pre_concat(t);
    }

    pub fn reset_transform(&mut self) {
        self.transform = Transform::from_scale(self.scale, self.scale);
    }

    fn paint_color(color: Color) -> Paint<'static> {
        let mut p = Paint::default();
        p.set_color(color.to_skia());
        p.anti_alias = true;
        p
    }

    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        if let Some(rect) = Rect::from_xywh(x, y, w, h) {
            let paint = Self::paint_color(color);
            self.pixmap.fill_rect(rect, &paint, self.transform, self.current_clip());
        }
    }

    pub fn fill_round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
        if let Some(path) = round_rect_path(x, y, w, h, r) {
            let paint = Self::paint_color(color);
            self.pixmap.fill_path(&path, &paint, FillRule::Winding, self.transform, self.current_clip());
        }
    }

    pub fn stroke_round_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        width: f32,
        color: Color,
    ) {
        if let Some(path) = round_rect_path(x, y, w, h, r) {
            let paint = Self::paint_color(color);
            let stroke = Stroke { width, ..Stroke::default() };
            self.pixmap.stroke_path(&path, &paint, &stroke, self.transform, self.current_clip());
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, color: Color) {
        if r <= 0.0 {
            return;
        }
        if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
            let paint = Self::paint_color(color);
            self.pixmap.fill_path(&path, &paint, FillRule::Winding, self.transform, self.current_clip());
        }
    }

    pub fn stroke_circle(&mut self, cx: f32, cy: f32, r: f32, width: f32, color: Color) {
        if r <= 0.0 {
            return;
        }
        if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
            let paint = Self::paint_color(color);
            let stroke = Stroke { width, ..Stroke::default() };
            self.pixmap.stroke_path(&path, &paint, &stroke, self.transform, self.current_clip());
        }
    }

    pub fn draw_arc(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        start_deg: f32,
        sweep_deg: f32,
        width: f32,
        color: Color,
    ) {
        if r <= 0.0 || sweep_deg.abs() < 0.1 {
            return;
        }
        let steps = ((sweep_deg.abs() / 6.0).ceil() as usize).clamp(4, 96);
        let mut pb = PathBuilder::new();
        for i in 0..=steps {
            let deg = start_deg + sweep_deg * (i as f32 / steps as f32);
            let rad = deg.to_radians();
            let px = cx + r * rad.cos();
            let py = cy + r * rad.sin();
            if i == 0 {
                pb.move_to(px, py);
            } else {
                pb.line_to(px, py);
            }
        }
        if let Some(path) = pb.finish() {
            let paint = Self::paint_color(color);
            let stroke = Stroke {
                width,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            self.pixmap.stroke_path(&path, &paint, &stroke, self.transform, self.current_clip());
        }
    }

    pub fn draw_line(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        color: Color,
    ) {
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(path) = pb.finish() {
            let paint = Self::paint_color(color);
            let stroke = Stroke {
                width,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            self.pixmap.stroke_path(&path, &paint, &stroke, self.transform, self.current_clip());
        }
    }

    pub fn fill_triangle(
        &mut self,
        p0: (f32, f32),
        p1: (f32, f32),
        p2: (f32, f32),
        color: Color,
    ) {
        let mut pb = PathBuilder::new();
        pb.move_to(p0.0, p0.1);
        pb.line_to(p1.0, p1.1);
        pb.line_to(p2.0, p2.1);
        pb.close();
        if let Some(path) = pb.finish() {
            let paint = Self::paint_color(color);
            self.pixmap.fill_path(&path, &paint, FillRule::Winding, self.transform, self.current_clip());
        }
    }

    pub fn draw_text(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        size: f32,
        weight: FontWeight,
        color: Color,
        align: TextAlign,
    ) {
        self.draw_text_font("", text, x, y, w, h, size, weight, color, align);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_font(
        &mut self,
        _family: &str,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        size: f32,
        weight: FontWeight,
        color: Color,
        align: TextAlign,
    ) {
        if text.is_empty() || color.a <= 0.004 {
            return;
        }
        let bank = fonts();
        let font = match weight {
            FontWeight::Bold | FontWeight::SemiBold => bank.bold.as_ref().or(bank.regular.as_ref()),
            _ => bank.regular.as_ref().or(bank.bold.as_ref()),
        };
        let Some(font) = font else {
            return;
        };

        let px_size = (size * self.scale * 1.12).max(6.0);
        let mut glyphs = Vec::with_capacity(text.len());
        let mut total_adv = 0.0f32;
        for ch in text.chars() {
            let (m, bmp) = font.rasterize(ch, px_size);
            total_adv += m.advance_width;
            glyphs.push((m, bmp));
        }

        let box_x = x * self.scale;
        let box_y = y * self.scale;
        let box_w = w * self.scale;
        let box_h = h * self.scale;

        let start_x = match align {
            TextAlign::Left => box_x,
            TextAlign::Center => box_x + (box_w - total_adv) * 0.5,
            TextAlign::Right => box_x + box_w - total_adv,
        };
        let baseline = box_y + (box_h + px_size * 0.72) * 0.5;

        let pw = self.pixmap.width() as i32;
        let ph = self.pixmap.height() as i32;
        let clip_data = self.clips.last().map(|m| m.data().to_vec());
        let data = self.pixmap.data_mut();

        let sr = (color.r.clamp(0.0, 1.0) * 255.0) as f32;
        let sg = (color.g.clamp(0.0, 1.0) * 255.0) as f32;
        let sb = (color.b.clamp(0.0, 1.0) * 255.0) as f32;
        let sa_base = color.a.clamp(0.0, 1.0);

        let mut cursor_x = start_x;
        for (m, bmp) in glyphs {
            let gx = (cursor_x + m.xmin as f32).round() as i32;
            let gy = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
            for row in 0..m.height {
                let py = gy + row as i32;
                if py < 0 || py >= ph {
                    continue;
                }
                for col in 0..m.width {
                    let px = gx + col as i32;
                    if px < 0 || px >= pw {
                        continue;
                    }
                    let cov = bmp[row * m.width + col] as f32 / 255.0;
                    if cov <= 0.002 {
                        continue;
                    }
                    let p_idx = (py * pw + px) as usize;
                    let clip_cov = clip_data
                        .as_ref()
                        .map(|cd| cd[p_idx] as f32 / 255.0)
                        .unwrap_or(1.0);
                    let a = cov * sa_base * clip_cov;
                    if a <= 0.002 {
                        continue;
                    }
                    let di = p_idx * 4;
                    let inv = 1.0 - a;
                    // tiny-skia pixmap is premultiplied RGBA
                    data[di] = (sr * a + data[di] as f32 * inv).min(255.0) as u8;
                    data[di + 1] = (sg * a + data[di + 1] as f32 * inv).min(255.0) as u8;
                    data[di + 2] = (sb * a + data[di + 2] as f32 * inv).min(255.0) as u8;
                    data[di + 3] = (255.0 * a + data[di + 3] as f32 * inv).min(255.0) as u8;
                }
            }
            cursor_x += m.advance_width;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_bgra_bitmap(
        &mut self,
        key: &'static str,
        bgra: &[u8],
        src_w: u32,
        src_h: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        opacity: f32,
    ) {
        let pm = self.bmp_cache.entry(key).or_insert_with(|| {
            let mut rgba = vec![0u8; bgra.len()];
            for (dst, src) in rgba.chunks_exact_mut(4).zip(bgra.chunks_exact(4)) {
                dst[0] = src[2]; // R
                dst[1] = src[1]; // G
                dst[2] = src[0]; // B
                dst[3] = src[3]; // A (already premultiplied)
            }
            Pixmap::from_vec(rgba, IntSize::from_wh(src_w, src_h).unwrap()).unwrap()
        });
        let sx = w / src_w as f32;
        let sy = h / src_h as f32;
        let t = self.transform.pre_translate(x, y).pre_scale(sx, sy);
        let paint = PixmapPaint {
            opacity: opacity.clamp(0.0, 1.0),
            quality: tiny_skia::FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        self.pixmap.draw_pixmap(0, 0, pm.as_ref(), &paint, t, self.current_clip());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_tinted_mask(
        &mut self,
        _key: &'static str,
        alpha: &[u8],
        src_w: u32,
        src_h: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Color,
    ) {
        if color.a <= 0.004 {
            return;
        }
        let mut rgba = vec![0u8; (src_w * src_h * 4) as usize];
        let r = color.r.clamp(0.0, 1.0);
        let g = color.g.clamp(0.0, 1.0);
        let b = color.b.clamp(0.0, 1.0);
        let a_scale = color.a.clamp(0.0, 1.0);
        for (i, &m) in alpha.iter().enumerate() {
            if m == 0 {
                continue;
            }
            let a = (m as f32 / 255.0) * a_scale;
            let di = i * 4;
            rgba[di] = (r * a * 255.0) as u8;
            rgba[di + 1] = (g * a * 255.0) as u8;
            rgba[di + 2] = (b * a * 255.0) as u8;
            rgba[di + 3] = (a * 255.0) as u8;
        }
        let Some(pm) = IntSize::from_wh(src_w, src_h).and_then(|sz| Pixmap::from_vec(rgba, sz)) else {
            return;
        };
        let sx = w / src_w as f32;
        let sy = h / src_h as f32;
        let t = self.transform.pre_translate(x, y).pre_scale(sx, sy);
        let paint = PixmapPaint {
            opacity: 1.0,
            quality: tiny_skia::FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        self.pixmap.draw_pixmap(0, 0, pm.as_ref(), &paint, t, self.current_clip());
    }
}

fn round_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.clamp(0.0, (w * 0.5).min(h * 0.5));
    let k = 0.5522848 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    if r > 0.0 {
        pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    }
    pb.line_to(x + w, y + h - r);
    if r > 0.0 {
        pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    }
    pb.line_to(x + r, y + h);
    if r > 0.0 {
        pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    }
    pb.line_to(x, y + r);
    if r > 0.0 {
        pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    }
    pb.close();
    pb.finish()
}
