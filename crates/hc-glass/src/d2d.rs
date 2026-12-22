//! Hardware-accelerated Direct2D + DirectWrite canvas bound directly to the same
//! D3D11 device and DXGI swapchain as HyperGlass (`hi-glass`).
//!
//! Draws crisp vector UI, rounded capsules, progress arcs, and ClearType/grayscale DirectWrite
//! text directly onto the HyperGlass backbuffer in a single `Present` (zero glass-vs-UI lag).

#![allow(unsafe_op_in_unsafe_fn)]

use std::collections::HashMap;

use anyhow::Result;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_CAP_STYLE_ROUND, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows_core::{Interface, PCWSTR, w};
use windows_numerics::{Matrix3x2, Vector2};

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

    pub fn from_rgb_arr(rgb: [f32; 3], a: f32) -> Self {
        Self { r: rgb[0], g: rgb[1], b: rgb[2], a }
    }

    pub fn from_rgba_u32(v: u32) -> Self {
        Self {
            r: ((v >> 24) & 0xFF) as f32 / 255.0,
            g: ((v >> 16) & 0xFF) as f32 / 255.0,
            b: ((v >> 8) & 0xFF) as f32 / 255.0,
            a: (v & 0xFF) as f32 / 255.0,
        }
    }

    pub fn from_hex(hex: &str, alpha: f32) -> Self {
        let h = hex.trim().trim_start_matches('#');
        if h.len() >= 6
            && let Ok(v) = u32::from_str_radix(&h[..6], 16)
        {
            return Self {
                r: ((v >> 16) & 0xFF) as f32 / 255.0,
                g: ((v >> 8) & 0xFF) as f32 / 255.0,
                b: (v & 0xFF) as f32 / 255.0,
                a: alpha,
            };
        }
        Self::rgba(0.81, 0.76, 0.65, alpha)
    }

    pub fn with_alpha(mut self, a: f32) -> Self {
        self.a = a.clamp(0.0, 1.0);
        self
    }

    pub fn to_d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontWeight {
    Normal,
    Medium,
    SemiBold,
    Bold,
}

impl FontWeight {
    fn to_dwrite(self) -> DWRITE_FONT_WEIGHT {
        match self {
            Self::Normal => DWRITE_FONT_WEIGHT_NORMAL,
            Self::Medium => DWRITE_FONT_WEIGHT_MEDIUM,
            Self::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
            Self::Bold => DWRITE_FONT_WEIGHT_BOLD,
        }
    }

    fn key(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Medium => 1,
            Self::SemiBold => 2,
            Self::Bold => 3,
        }
    }
}

#[derive(Hash, PartialEq, Eq)]
struct FormatKey {
    family: String,
    size_tenths: u32,
    weight: u8,
    align: u8,
    vcenter: bool,
}

pub struct D2dContext {
    pub factory: ID2D1Factory1,
    pub _device: ID2D1Device,
    pub ctx: ID2D1DeviceContext,
    pub dwrite: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    round_stroke: ID2D1StrokeStyle,
    formats: HashMap<FormatKey, IDWriteTextFormat>,
    bitmaps: HashMap<String, ID2D1Bitmap1>,
    tinted_cache: HashMap<String, (ID2D1Bitmap1, u32)>,
}

impl D2dContext {
    pub fn new(dxgi_dev: &IDXGIDevice) -> Result<Self> {
        unsafe {
            let opts = D2D1_FACTORY_OPTIONS::default();
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&opts))?;
            let device = factory.CreateDevice(dxgi_dev)?;
            let ctx = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let brush = ctx.CreateSolidColorBrush(&Color::rgb(1.0, 1.0, 1.0).to_d2d(), None)?;

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let round_stroke = factory.CreateStrokeStyle(&stroke_props, None)?.into();

            Ok(Self {
                factory,
                _device: device,
                ctx,
                dwrite,
                brush,
                round_stroke,
                formats: HashMap::new(),
                bitmaps: HashMap::new(),
                tinted_cache: HashMap::new(),
            })
        }
    }

    pub fn create_target_bitmap(&self, surface: &IDXGISurface) -> Result<ID2D1Bitmap1> {
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            Ok(self.ctx.CreateBitmapFromDxgiSurface(surface, Some(&props))?)
        }
    }

    fn get_format(
        &mut self,
        family: &str,
        size: f32,
        weight: FontWeight,
        align: TextAlign,
        vcenter: bool,
    ) -> Option<IDWriteTextFormat> {
        let align_k = match align {
            TextAlign::Left => 0,
            TextAlign::Center => 1,
            TextAlign::Right => 2,
        };
        let key = FormatKey {
            family: family.to_string(),
            size_tenths: (size * 10.0).round().max(40.0) as u32,
            weight: weight.key(),
            align: align_k,
            vcenter,
        };
        if let Some(fmt) = self.formats.get(&key) {
            return Some(fmt.clone());
        }
        unsafe {
            let fam_w: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
            let fmt = self
                .dwrite
                .CreateTextFormat(
                    PCWSTR(fam_w.as_ptr()),
                    None,
                    weight.to_dwrite(),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-US"),
                )
                .ok()?;
            let _ = fmt.SetTextAlignment(match align {
                TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = fmt.SetParagraphAlignment(if vcenter {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            });
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let ellipsis = self.dwrite.CreateEllipsisTrimmingSign(&fmt).ok();
            let _ = fmt.SetTrimming(&trimming, ellipsis.as_ref());
            self.formats.insert(key, fmt.clone());
            Some(fmt)
        }
    }
}

/// Active per-frame Direct2D drawing surface in CSS (DIP) coordinates.
pub struct Canvas<'a> {
    d2d: &'a mut D2dContext,
    scale: f32,
    default_font: String,
    clip_depth: u32,
}

impl<'a> Canvas<'a> {
    pub(crate) fn new(d2d: &'a mut D2dContext, scale: f32, font: &str) -> Self {
        let s = scale.max(0.5);
        unsafe {
            d2d.ctx.SetTransform(&Matrix3x2 {
                M11: s,
                M12: 0.0,
                M21: 0.0,
                M22: s,
                M31: 0.0,
                M32: 0.0,
            });
        }
        Self {
            d2d,
            scale: s,
            default_font: font.to_string(),
            clip_depth: 0,
        }
    }

    pub fn set_font(&mut self, font: &str) {
        self.default_font = font.to_string();
    }

    pub fn set_scale_around(&mut self, cx: f32, cy: f32, sx: f32, sy: f32) {
        let s = self.scale;
        let m = Matrix3x2 {
            M11: s * sx,
            M12: 0.0,
            M21: 0.0,
            M22: s * sy,
            M31: s * (cx - cx * sx),
            M32: s * (cy - cy * sy),
        };
        unsafe {
            self.d2d.ctx.SetTransform(&m);
        }
    }

    pub fn reset_transform(&mut self) {
        let s = self.scale;
        unsafe {
            self.d2d.ctx.SetTransform(&Matrix3x2 {
                M11: s,
                M12: 0.0,
                M21: 0.0,
                M22: s,
                M31: 0.0,
                M32: 0.0,
            });
        }
    }

    pub fn push_clip_round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        if w <= 1.0 || h <= 1.0 {
            return;
        }
        unsafe {
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
                radiusX: r,
                radiusY: r,
            };
            if let Ok(geom) = self.d2d.factory.CreateRoundedRectangleGeometry(&rr) {
                let params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: rr.rect,
                    geometricMask: std::mem::ManuallyDrop::new(Some(geom.cast().unwrap())),
                    maskAntialiasMode: Default::default(),
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                self.d2d.ctx.PushLayer(&params, None);
                // Drop the ManuallyDrop COM ref now that PushLayer AddRef'd it
                let mut mask = params.geometricMask;
                std::mem::ManuallyDrop::drop(&mut mask);
                self.clip_depth += 1;
            }
        }
    }

    pub fn pop_clip(&mut self) {
        if self.clip_depth > 0 {
            unsafe {
                self.d2d.ctx.PopLayer();
            }
            self.clip_depth -= 1;
        }
    }

    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        if color.a <= 0.002 || w <= 0.0 || h <= 0.0 {
            return;
        }
        unsafe {
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d.ctx.FillRectangle(
                &D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
                &self.d2d.brush,
            );
        }
    }

    pub fn fill_round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
        if color.a <= 0.002 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let rr = r.min(w * 0.5).min(h * 0.5).max(0.0);
        unsafe {
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
                    radiusX: rr,
                    radiusY: rr,
                },
                &self.d2d.brush,
            );
        }
    }

    pub fn stroke_round_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        stroke_w: f32,
        color: Color,
    ) {
        if color.a <= 0.002 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let rr = r.min(w * 0.5).min(h * 0.5).max(0.0);
        unsafe {
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d.ctx.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
                    radiusX: rr,
                    radiusY: rr,
                },
                &self.d2d.brush,
                stroke_w,
                None,
            );
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, color: Color) {
        if color.a <= 0.002 || r <= 0.0 {
            return;
        }
        unsafe {
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d.ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 { X: cx, Y: cy },
                    radiusX: r,
                    radiusY: r,
                },
                &self.d2d.brush,
            );
        }
    }

    pub fn stroke_circle(&mut self, cx: f32, cy: f32, r: f32, stroke_w: f32, color: Color) {
        if color.a <= 0.002 || r <= 0.0 {
            return;
        }
        unsafe {
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d.ctx.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 { X: cx, Y: cy },
                    radiusX: r,
                    radiusY: r,
                },
                &self.d2d.brush,
                stroke_w,
                None,
            );
        }
    }

    pub fn fill_triangle(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), color: Color) {
        if color.a <= 0.002 {
            return;
        }
        unsafe {
            let Ok(path) = self.d2d.factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = path.Open() else {
                return;
            };
            sink.BeginFigure(Vector2 { X: p0.0, Y: p0.1 }, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(Vector2 { X: p1.0, Y: p1.1 });
            sink.AddLine(Vector2 { X: p2.0, Y: p2.1 });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            let _ = sink.Close();
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d.ctx.FillGeometry(&path, &self.d2d.brush, None);
        }
    }

    pub fn draw_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, stroke_w: f32, color: Color) {
        if color.a <= 0.002 {
            return;
        }
        unsafe {
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d.ctx.DrawLine(
                Vector2 { X: x1, Y: y1 },
                Vector2 { X: x2, Y: y2 },
                &self.d2d.brush,
                stroke_w,
                Some(&self.d2d.round_stroke),
            );
        }
    }

    /// Draws a clockwise circular arc starting at `start_deg` (where -90 = 12 o'clock) spanning `sweep_deg`.
    pub fn draw_arc(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        start_deg: f32,
        sweep_deg: f32,
        stroke_w: f32,
        color: Color,
    ) {
        if color.a <= 0.002 || r <= 0.5 || sweep_deg.abs() < 0.5 {
            return;
        }
        let sweep = sweep_deg.clamp(0.5, 359.5);
        let a0 = start_deg.to_radians();
        let a1 = (start_deg + sweep).to_radians();
        let p0 = Vector2 { X: cx + r * a0.cos(), Y: cy + r * a0.sin() };
        let p1 = Vector2 { X: cx + r * a1.cos(), Y: cy + r * a1.sin() };
        unsafe {
            let Ok(path) = self.d2d.factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = path.Open() else {
                return;
            };
            sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p1,
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if sweep > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d
                .ctx
                .DrawGeometry(&path, &self.d2d.brush, stroke_w, Some(&self.d2d.round_stroke));
        }
    }

    pub fn draw_text_font(
        &mut self,
        family: &str,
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
        if text.is_empty() || color.a <= 0.002 || w <= 1.0 || h <= 1.0 {
            return;
        }
        let Some(fmt) = self.d2d.get_format(family, size, weight, align, true) else {
            return;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d.ctx.DrawText(
                &wide,
                &fmt,
                &D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
                &self.d2d.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                Default::default(),
            );
        }
    }

    /// Draws a cached premultiplied BGRA8 bitmap with high-quality cubic scaling and opacity.
    pub fn draw_bgra_bitmap(
        &mut self,
        key: &str,
        bgra: &[u8],
        bw: u32,
        bh: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        opacity: f32,
    ) {
        if opacity <= 0.002 || w <= 0.5 || h <= 0.5 || bgra.len() < (bw * bh * 4) as usize {
            return;
        }
        if !self.d2d.bitmaps.contains_key(key) {
            unsafe {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    ..Default::default()
                };
                if let Ok(bmp) = self.d2d.ctx.CreateBitmap(
                    D2D_SIZE_U { width: bw, height: bh },
                    Some(bgra.as_ptr() as *const _),
                    bw * 4,
                    &props,
                ) {
                    self.d2d.bitmaps.insert(key.to_string(), bmp);
                }
            }
        }
        if let Some(bmp) = self.d2d.bitmaps.get(key) {
            unsafe {
                let dst = D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h };
                self.d2d.ctx.DrawBitmap(
                    bmp,
                    Some(&dst),
                    opacity.clamp(0.0, 1.0),
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
        }
    }

    /// Renders a single-channel alpha mask tinted dynamically to `color` (cached by RGBA key).
    pub fn draw_tinted_mask(
        &mut self,
        key: &str,
        mask: &[u8],
        bw: u32,
        bh: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Color,
    ) {
        if color.a <= 0.002 || mask.len() < (bw * bh) as usize {
            return;
        }
        let r_u8 = (color.r.clamp(0.0, 1.0) * 255.0).round() as u8;
        let g_u8 = (color.g.clamp(0.0, 1.0) * 255.0).round() as u8;
        let b_u8 = (color.b.clamp(0.0, 1.0) * 255.0).round() as u8;
        let packed = ((r_u8 as u32) << 16) | ((g_u8 as u32) << 8) | (b_u8 as u32);

        let needs_upload = match self.d2d.tinted_cache.get(key) {
            Some((_, prev)) => *prev != packed,
            None => true,
        };
        if needs_upload {
            let mut bgra = vec![0u8; (bw * bh * 4) as usize];
            for (i, &m) in mask.iter().enumerate() {
                if m == 0 {
                    continue;
                }
                let mf = m as f32 / 255.0;
                // Slightly hot luminous core on peak glow pixels
                let boost = 1.0 + mf * 0.25;
                let pr = (color.r * boost).clamp(0.0, 1.0);
                let pg = (color.g * boost).clamp(0.0, 1.0);
                let pb = (color.b * boost).clamp(0.0, 1.0);
                let o = i * 4;
                bgra[o] = (pb * mf * 255.0).round() as u8;
                bgra[o + 1] = (pg * mf * 255.0).round() as u8;
                bgra[o + 2] = (pr * mf * 255.0).round() as u8;
                bgra[o + 3] = m;
            }
            unsafe {
                if let Some((bmp, prev)) = self.d2d.tinted_cache.get_mut(key) {
                    let _ = bmp.CopyFromMemory(None, bgra.as_ptr() as *const _, bw * 4);
                    *prev = packed;
                } else {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        ..Default::default()
                    };
                    if let Ok(bmp) = self.d2d.ctx.CreateBitmap(
                        D2D_SIZE_U { width: bw, height: bh },
                        Some(bgra.as_ptr() as *const _),
                        bw * 4,
                        &props,
                    ) {
                        self.d2d.tinted_cache.insert(key.to_string(), (bmp, packed));
                    }
                }
            }
        }
        if let Some((bmp, _)) = self.d2d.tinted_cache.get(key) {
            unsafe {
                let dst = D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h };
                self.d2d.ctx.DrawBitmap(
                    bmp,
                    Some(&dst),
                    color.a.clamp(0.0, 1.0),
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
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
        if text.is_empty() || color.a <= 0.002 || w <= 1.0 || h <= 1.0 {
            return;
        }
        let fam = self.default_font.clone();
        let Some(fmt) = self.d2d.get_format(&fam, size, weight, align, true) else {
            return;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.d2d.brush.SetColor(&color.to_d2d());
            self.d2d.ctx.DrawText(
                &wide,
                &fmt,
                &D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
                &self.d2d.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                Default::default(),
            );
        }
    }

    /// Draws crisp text with an optional luminous GPU glow halo.
    pub fn draw_glow_text(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        size: f32,
        weight: FontWeight,
        color: Color,
        glow: Option<([f32; 3], f32)>,
        align: TextAlign,
    ) {
        if let Some((rgb, intensity)) = glow
            && intensity > 0.02
        {
            let ga = (intensity * 0.24 * color.a).clamp(0.0, 0.35);
            let gc = Color::from_rgb_arr(rgb, ga);
            let off = 1.2 + intensity * 1.4;
            for (dx, dy) in [(-off, 0.0), (off, 0.0), (0.0, -off), (0.0, off)] {
                self.draw_text(text, x + dx, y + dy, w, h, size, weight, gc, align);
            }
        }
        self.draw_text(text, x, y, w, h, size, weight, color, align);
    }
}

impl Drop for Canvas<'_> {
    fn drop(&mut self) {
        while self.clip_depth > 0 {
            self.pop_clip();
        }
    }
}
