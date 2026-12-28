//! Core image, layer, mask, 8/16/32-bit pixel pipeline, Gamma color management,
//! transforms, live-override compositing, and thumbnail engine.
//!
//! Pure Rust with ZERO UI dependency!

use std::collections::VecDeque;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::adjustments::{
    apply_adjustment_rgb, apply_spatial_filter_region_rgba, apply_target_luminance,
    apply_white_balance_matrix, bake_curve_lut, eval_fill_rgba, liquify_warp_region_rgba_u8,
    sample_curve_lut, white_balance_bradford_matrix, AdjustmentSpec, FillSpec, GradientKind,
    LayerKind, SelectionOp,
};
use crate::color::{convert_gamut_rgb, working_to_display_srgb, ColorGamut};

/// Image Scaling Interpolation Algorithm (`Image -> Scale Image…`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeFilter {
    /// Sharp, photographic 3-lobe windowed sinc (best for studio portraits & crisp downscaling!).
    Lanczos3,
    /// Smooth Catmull-Rom cubic spline (natural edges with minimal ringing).
    Bicubic,
    /// Fast 2×2 linear interpolation.
    Bilinear,
    /// Crisp pixel-exact nearest neighbor (pixel art / masks).
    Nearest,
}

impl ResizeFilter {
    pub const ALL: [ResizeFilter; 4] = [
        ResizeFilter::Lanczos3,
        ResizeFilter::Bicubic,
        ResizeFilter::Bilinear,
        ResizeFilter::Nearest,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Lanczos3 => "Lanczos3 (Crisp Photo · Recommended)",
            Self::Bicubic => "Bicubic Catmull-Rom (Smooth)",
            Self::Bilinear => "Bilinear (Fast)",
            Self::Nearest => "Nearest Neighbor (Pixel Exact)",
        }
    }

    #[inline]
    fn support(self) -> f32 {
        match self {
            Self::Lanczos3 => 3.0,
            Self::Bicubic => 2.0,
            Self::Bilinear => 1.0,
            Self::Nearest => 0.5,
        }
    }

    #[inline]
    fn weight(self, x: f32) -> f32 {
        let ax = x.abs();
        match self {
            Self::Lanczos3 => {
                if ax < 1e-6 {
                    1.0
                } else if ax >= 3.0 {
                    0.0
                } else {
                    let px = std::f32::consts::PI * ax;
                    let px3 = px / 3.0;
                    (px.sin() / px) * (px3.sin() / px3)
                }
            }
            Self::Bicubic => {
                // Catmull-Rom (B=0, C=0.5)
                if ax < 1.0 {
                    (1.5 * ax - 2.5) * ax * ax + 1.0
                } else if ax < 2.0 {
                    ((-0.5 * ax + 2.5) * ax - 4.0) * ax + 2.0
                } else {
                    0.0
                }
            }
            Self::Bilinear => (1.0 - ax).max(0.0),
            Self::Nearest => if ax < 0.5 { 1.0 } else { 0.0 },
        }
    }
}

/// 9-Point Anchor Grid for `Image -> Canvas Size…` (reposition without scaling pixels!).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl CanvasAnchor {
    pub const GRID: [[CanvasAnchor; 3]; 3] = [
        [Self::TopLeft, Self::TopCenter, Self::TopRight],
        [Self::MiddleLeft, Self::Center, Self::MiddleRight],
        [Self::BottomLeft, Self::BottomCenter, Self::BottomRight],
    ];

    pub fn offset(self, old_w: u32, old_h: u32, new_w: u32, new_h: u32) -> (i32, i32) {
        let dw = new_w as i32 - old_w as i32;
        let dh = new_h as i32 - old_h as i32;
        let ox = match self {
            Self::TopLeft | Self::MiddleLeft | Self::BottomLeft => 0,
            Self::TopCenter | Self::Center | Self::BottomCenter => dw / 2,
            Self::TopRight | Self::MiddleRight | Self::BottomRight => dw,
        };
        let oy = match self {
            Self::TopLeft | Self::TopCenter | Self::TopRight => 0,
            Self::MiddleLeft | Self::Center | Self::MiddleRight => dh / 2,
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => dh,
        };
        (ox, oy)
    }
}

/// Fill style for newly exposed canvas margins when extending Canvas Size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasFill {
    Transparent,
    White,
    Black,
    Foreground,
}

impl CanvasFill {
    pub const ALL: [CanvasFill; 4] = [
        CanvasFill::Transparent,
        CanvasFill::White,
        CanvasFill::Black,
        CanvasFill::Foreground,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Transparent => "Transparent",
            Self::White => "White Backdrop",
            Self::Black => "Black Backdrop",
            Self::Foreground => "Active Foreground Color",
        }
    }

    pub fn rgba(self, fg: [u8; 4]) -> [u8; 4] {
        match self {
            Self::Transparent => [0, 0, 0, 0],
            Self::White => [255, 255, 255, 255],
            Self::Black => [0, 0, 0, 255],
            Self::Foreground => [fg[0], fg[1], fg[2], 255],
        }
    }
}

struct ResampleTap {
    start: usize,
    weights: Vec<f32>,
}

fn build_resample_taps(src_len: usize, dst_len: usize, filter: ResizeFilter) -> Vec<ResampleTap> {
    let scale = src_len as f32 / dst_len.max(1) as f32;
    let inv_filter_scale = if scale > 1.0 && filter != ResizeFilter::Nearest {
        1.0 / scale
    } else {
        1.0
    };
    let radius = (filter.support() / inv_filter_scale).max(0.5);
    let mut taps = Vec::with_capacity(dst_len);
    for d in 0..dst_len {
        let center = (d as f32 + 0.5) * scale - 0.5;
        if filter == ResizeFilter::Nearest {
            let idx = (center.round() as i32).clamp(0, (src_len - 1) as i32) as usize;
            taps.push(ResampleTap { start: idx, weights: vec![1.0] });
            continue;
        }
        let left = (center - radius).floor().max(0.0) as usize;
        let right = (center + radius).ceil().min((src_len - 1) as f32) as usize;
        let mut weights = Vec::with_capacity(right - left + 1);
        let mut sum = 0.0f32;
        for s in left..=right {
            let w = filter.weight((s as f32 - center) * inv_filter_scale);
            weights.push(w);
            sum += w;
        }
        if sum.abs() > 1e-6 {
            let inv = 1.0 / sum;
            for w in &mut weights {
                *w *= inv;
            }
        } else if !weights.is_empty() {
            weights[0] = 1.0;
        }
        taps.push(ResampleTap { start: left, weights });
    }
    taps
}

/// Document Color Depth setting (controlled in Image -> Properties).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorDepth {
    U8,
    U16,
    F16,
    F32,
}

impl ColorDepth {
    pub const ALL: [ColorDepth; 4] = [ColorDepth::U8, ColorDepth::U16, ColorDepth::F16, ColorDepth::F32];

    pub fn is_high_bit(self) -> bool {
        self != ColorDepth::U8
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::U8 => "8-bit Integer (0–255)",
            Self::U16 => "16-bit Integer (0–65535)",
            Self::F16 => "16-bit Float (Half)",
            Self::F32 => "32-bit Float (HDR)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::U8 => "8-bit",
            Self::U16 => "16-bit Int",
            Self::F16 => "16-bit Float",
            Self::F32 => "32-bit Float",
        }
    }
}

/// Working Gamma / Transfer Curve (controlled in Image -> Properties).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GammaSpace {
    Srgb,
    Linear,
}

impl GammaSpace {
    pub const ALL: [GammaSpace; 2] = [GammaSpace::Srgb, GammaSpace::Linear];

    pub fn label(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB Perceptual (γ 2.2)",
            Self::Linear => "Linear sRGB (γ 1.0 · Scene-Referred)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB γ2.2",
            Self::Linear => "Linear γ1.0",
        }
    }
}

#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Subtle triangular-PDF dither in `[-0.5, +0.5]` LSB so 16/32-bit smooth studio gradients
/// render on 8-bit monitors with ZERO visible banding!
#[inline]
fn tpdf_dither(x: usize, y: usize, c: usize) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374761393)
        .wrapping_add((y as u32).wrapping_mul(668265263))
        .wrapping_add((c as u32).wrapping_mul(1442695041));
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^= h >> 16;
    let u1 = (h as f32) * (1.0 / 4294967295.0);
    let mut h2 = h.wrapping_mul(2246822519);
    h2 ^= h2 >> 15;
    let u2 = (h2 as f32) * (1.0 / 4294967295.0);
    (u1 - u2) * 0.5
}

fn dither_f32_to_u8(w: usize, h: usize, f32_rgba: &[f32]) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let p = (y * w + x) * 4;
            let o = x * 4;
            for c in 0..3 {
                let v = f32_rgba[p + c].clamp(0.0, 1.0) * 255.0 + 0.5 + tpdf_dither(x, y, c);
                row[o + c] = v.clamp(0.0, 255.0) as u8;
            }
            row[o + 3] = (f32_rgba[p + 3].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    });
    out
}

/// Interleaved straight-alpha RGBA image buffer supporting BOTH fast 8-bit (`data`)
/// and true lossless 16-bit / 32-bit Float precision (`f32_data: Option<Vec<f32>>`)!
#[derive(Clone, Debug)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    /// 8-bit RGBA cache (always valid for instant GPU upload & thumbnails).
    pub data: Vec<u8>,
    /// Full 32-bit float RGBA `[R, G, B, A]` when document is 16-bit Int / 16-bit Float / 32-bit Float!
    pub f32_data: Option<Vec<f32>>,
}

impl RgbaImage {
    pub fn new_solid(width: u32, height: u32, rgba: [u8; 4]) -> Self {
        let count = (width as usize) * (height as usize);
        let mut data = Vec::with_capacity(count * 4);
        for _ in 0..count {
            data.extend_from_slice(&rgba);
        }
        Self { width, height, data, f32_data: None }
    }

    pub fn new_transparent(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0u8; (width as usize) * (height as usize) * 4],
            f32_data: None,
        }
    }

    pub fn new_transparent_for_depth(width: u32, height: u32, depth: ColorDepth) -> Self {
        let n = (width as usize) * (height as usize) * 4;
        Self {
            width,
            height,
            data: vec![0u8; n],
            f32_data: depth.is_high_bit().then(|| vec![0.0f32; n]),
        }
    }

    pub fn from_raw(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        if data.len() == (width as usize) * (height as usize) * 4 {
            Some(Self { width, height, data, f32_data: None })
        } else {
            None
        }
    }

    /// Construct from full 16-bit RGBA16 (`0..=65535`), preserving all 16 bits in `f32_data`!
    pub fn from_rgba16(width: u32, height: u32, rgba16: &[u16]) -> Self {
        let f32_rgba: Vec<f32> = rgba16.par_iter().map(|&v| v as f32 / 65535.0).collect();
        Self::from_rgba_f32(width, height, f32_rgba)
    }

    /// Construct from full 32-bit float RGBA (`f32`), computing dithered 8-bit display cache!
    pub fn from_rgba_f32(width: u32, height: u32, f32_rgba: Vec<f32>) -> Self {
        let data = dither_f32_to_u8(width as usize, height as usize, &f32_rgba);
        Self { width, height, data, f32_data: Some(f32_rgba) }
    }

    /// Export full 16-bit RGBA16 (`0..=65535`) from `f32_data` (or cleanly promoted 8-bit `data`).
    pub fn to_rgba16(&self) -> Vec<u16> {
        if let Some(ref f) = self.f32_data {
            f.par_iter()
                .map(|&v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5).clamp(0.0, 65535.0) as u16)
                .collect()
        } else {
            self.data.par_iter().map(|&v| (v as u16) * 257).collect()
        }
    }

    /// Promote this image to full 32-bit float RGBA storage (`f32_data = Some(...)`).
    pub fn promote_f32(&mut self) {
        if self.f32_data.is_none() {
            let f: Vec<f32> = self.data.par_iter().map(|&v| v as f32 / 255.0).collect();
            self.f32_data = Some(f);
        }
    }

    /// Quantize high-bit `f32_data` down to dithered 8-bit and free `f32_data`.
    pub fn demote_u8(&mut self) {
        if let Some(ref f) = self.f32_data {
            self.data = dither_f32_to_u8(self.width as usize, self.height as usize, f);
        }
        self.f32_data = None;
    }

    /// Refresh 8-bit display cache from `f32_data` after high-bit edits.
    pub fn sync_u8_from_f32(&mut self) {
        if let Some(ref f) = self.f32_data {
            self.data = dither_f32_to_u8(self.width as usize, self.height as usize, f);
        }
    }

    /// Read interleaved f32 RGB in `[0.0, 1.0]` directly from `f32_data` if available (true 16/32-bit!).
    pub fn to_rgb_f32(&self) -> Vec<f32> {
        let n = (self.width as usize) * (self.height as usize);
        let mut rgb = vec![0.0f32; n * 3];
        if let Some(ref f) = self.f32_data {
            rgb.par_chunks_mut(3).enumerate().for_each(|(i, dst)| {
                let s = i * 4;
                dst[0] = f[s];
                dst[1] = f[s + 1];
                dst[2] = f[s + 2];
            });
        } else {
            rgb.par_chunks_mut(3).enumerate().for_each(|(i, dst)| {
                let s = i * 4;
                dst[0] = self.data[s] as f32 / 255.0;
                dst[1] = self.data[s + 1] as f32 / 255.0;
                dst[2] = self.data[s + 2] as f32 / 255.0;
            });
        }
        rgb
    }

    /// Build an opaque RGBA image from interleaved f32 RGB (preserving 32-bit float when `high_bit` is true!).
    pub fn from_rgb_f32_for_depth(width: u32, height: u32, rgb: &[f32], depth: ColorDepth) -> Self {
        let n = (width as usize) * (height as usize);
        if depth.is_high_bit() {
            let mut f = vec![1.0f32; n * 4];
            f.par_chunks_mut(4).enumerate().for_each(|(i, dst)| {
                dst[0] = rgb[i * 3];
                dst[1] = rgb[i * 3 + 1];
                dst[2] = rgb[i * 3 + 2];
                dst[3] = 1.0;
            });
            Self::from_rgba_f32(width, height, f)
        } else {
            Self::from_rgb_f32(width, height, rgb)
        }
    }

    /// Build an opaque 8-bit RGBA image from interleaved f32 RGB in `[0.0, 1.0]`.
    pub fn from_rgb_f32(width: u32, height: u32, rgb: &[f32]) -> Self {
        let n = (width as usize) * (height as usize);
        let mut data = vec![255u8; n * 4];
        data.par_chunks_mut(4).enumerate().for_each(|(i, dst)| {
            let s = i * 3;
            dst[0] = (rgb[s].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            dst[1] = (rgb[s + 1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            dst[2] = (rgb[s + 2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            dst[3] = 255;
        });
        Self { width, height, data, f32_data: None }
    }

    /// Fast parallel bilinear resize (preserves `f32_data` at full 16/32-bit precision!).
    pub fn resize_bilinear(&self, dst_w: u32, dst_h: u32) -> Self {
        let dw = dst_w.max(1) as usize;
        let dh = dst_h.max(1) as usize;
        let sw = self.width.max(1) as usize;
        let sh = self.height.max(1) as usize;
        if sw == dw && sh == dh {
            return self.clone();
        }
        let scale_x = sw as f32 / dw as f32;
        let scale_y = sh as f32 / dh as f32;

        if let Some(ref fsrc) = self.f32_data {
            let mut fout = vec![0.0f32; dw * dh * 4];
            fout.par_chunks_mut(dw * 4).enumerate().for_each(|(y, row)| {
                let sy = ((y as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
                let y0 = sy.floor() as usize;
                let y1 = (y0 + 1).min(sh - 1);
                let fy = sy - y0 as f32;
                let r0 = y0 * sw * 4;
                let r1 = y1 * sw * 4;
                for x in 0..dw {
                    let sx = ((x as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f32);
                    let x0 = sx.floor() as usize;
                    let x1 = (x0 + 1).min(sw - 1);
                    let fx = sx - x0 as f32;
                    for c in 0..4 {
                        let top = fsrc[r0 + x0 * 4 + c] * (1.0 - fx) + fsrc[r0 + x1 * 4 + c] * fx;
                        let bot = fsrc[r1 + x0 * 4 + c] * (1.0 - fx) + fsrc[r1 + x1 * 4 + c] * fx;
                        row[x * 4 + c] = top * (1.0 - fy) + bot * fy;
                    }
                }
            });
            return Self::from_rgba_f32(dw as u32, dh as u32, fout);
        }

        let mut out = vec![0u8; dw * dh * 4];
        out.par_chunks_mut(dw * 4).enumerate().for_each(|(y, row)| {
            let sy = ((y as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let fy = sy - y0 as f32;
            let r0 = y0 * sw * 4;
            let r1 = y1 * sw * 4;
            for x in 0..dw {
                let sx = ((x as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f32);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let fx = sx - x0 as f32;
                let i00 = r0 + x0 * 4;
                let i10 = r0 + x1 * 4;
                let i01 = r1 + x0 * 4;
                let i11 = r1 + x1 * 4;
                for c in 0..4 {
                    let top = self.data[i00 + c] as f32 * (1.0 - fx) + self.data[i10 + c] as f32 * fx;
                    let bot = self.data[i01 + c] as f32 * (1.0 - fx) + self.data[i11 + c] as f32 * fx;
                    row[x * 4 + c] = (top * (1.0 - fy) + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        });
        Self { width: dw as u32, height: dh as u32, data: out, f32_data: None }
    }

    /// High-quality separable 2-pass Rayon-parallel image resampler (`Lanczos3`, `Bicubic`, `Bilinear`, `Nearest`)!
    /// Works in full 32-bit float with automatic anti-aliasing for downscaling and preserves `f32_data` cleanly!
    pub fn resize_with_filter(&self, dst_w: u32, dst_h: u32, filter: ResizeFilter) -> Self {
        let dw = dst_w.max(1) as usize;
        let dh = dst_h.max(1) as usize;
        let sw = self.width.max(1) as usize;
        let sh = self.height.max(1) as usize;
        if sw == dw && sh == dh {
            return self.clone();
        }
        if filter == ResizeFilter::Bilinear {
            return self.resize_bilinear(dst_w, dst_h);
        }

        let x_taps = build_resample_taps(sw, dw, filter);
        let y_taps = build_resample_taps(sh, dh, filter);

        // Pass 1: Horizontal resample `(sw × sh) -> (dw × sh)` in full 32-bit float
        let mut temp = vec![0.0f32; dw * sh * 4];
        if let Some(ref fsrc) = self.f32_data {
            temp.par_chunks_mut(dw * 4).enumerate().for_each(|(y, row)| {
                let s_row = &fsrc[y * sw * 4..(y + 1) * sw * 4];
                for (dx, tap) in x_taps.iter().enumerate() {
                    let mut r = 0.0f32;
                    let mut g = 0.0f32;
                    let mut b = 0.0f32;
                    let mut a = 0.0f32;
                    for (k, &wt) in tap.weights.iter().enumerate() {
                        let p = (tap.start + k) * 4;
                        r += s_row[p] * wt;
                        g += s_row[p + 1] * wt;
                        b += s_row[p + 2] * wt;
                        a += s_row[p + 3] * wt;
                    }
                    let o = dx * 4;
                    row[o] = r;
                    row[o + 1] = g;
                    row[o + 2] = b;
                    row[o + 3] = a;
                }
            });
        } else {
            temp.par_chunks_mut(dw * 4).enumerate().for_each(|(y, row)| {
                let s_row = &self.data[y * sw * 4..(y + 1) * sw * 4];
                for (dx, tap) in x_taps.iter().enumerate() {
                    let mut r = 0.0f32;
                    let mut g = 0.0f32;
                    let mut b = 0.0f32;
                    let mut a = 0.0f32;
                    for (k, &wt) in tap.weights.iter().enumerate() {
                        let p = (tap.start + k) * 4;
                        r += (s_row[p] as f32 / 255.0) * wt;
                        g += (s_row[p + 1] as f32 / 255.0) * wt;
                        b += (s_row[p + 2] as f32 / 255.0) * wt;
                        a += (s_row[p + 3] as f32 / 255.0) * wt;
                    }
                    let o = dx * 4;
                    row[o] = r;
                    row[o + 1] = g;
                    row[o + 2] = b;
                    row[o + 3] = a;
                }
            });
        }

        // Pass 2: Vertical resample `(dw × sh) -> (dw × dh)`
        if self.f32_data.is_some() {
            let mut fout = vec![0.0f32; dw * dh * 4];
            fout.par_chunks_mut(dw * 4).enumerate().for_each(|(dy, row)| {
                let tap = &y_taps[dy];
                for dx in 0..dw {
                    let mut r = 0.0f32;
                    let mut g = 0.0f32;
                    let mut b = 0.0f32;
                    let mut a = 0.0f32;
                    for (k, &wt) in tap.weights.iter().enumerate() {
                        let p = ((tap.start + k) * dw + dx) * 4;
                        r += temp[p] * wt;
                        g += temp[p + 1] * wt;
                        b += temp[p + 2] * wt;
                        a += temp[p + 3] * wt;
                    }
                    let o = dx * 4;
                    row[o] = r.clamp(0.0, 1.0);
                    row[o + 1] = g.clamp(0.0, 1.0);
                    row[o + 2] = b.clamp(0.0, 1.0);
                    row[o + 3] = a.clamp(0.0, 1.0);
                }
            });
            Self::from_rgba_f32(dw as u32, dh as u32, fout)
        } else {
            let mut out = vec![0u8; dw * dh * 4];
            out.par_chunks_mut(dw * 4).enumerate().for_each(|(dy, row)| {
                let tap = &y_taps[dy];
                for dx in 0..dw {
                    let mut r = 0.0f32;
                    let mut g = 0.0f32;
                    let mut b = 0.0f32;
                    let mut a = 0.0f32;
                    for (k, &wt) in tap.weights.iter().enumerate() {
                        let p = ((tap.start + k) * dw + dx) * 4;
                        r += temp[p] * wt;
                        g += temp[p + 1] * wt;
                        b += temp[p + 2] * wt;
                        a += temp[p + 3] * wt;
                    }
                    let o = dx * 4;
                    row[o] = (r.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row[o + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row[o + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row[o + 3] = (a.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            });
            Self { width: dw as u32, height: dh as u32, data: out, f32_data: None }
        }
    }

    /// Repositions pixels onto a new canvas `(new_w × new_h)` at offset `(ox, oy)` without scaling!
    /// Newly exposed margins are filled with `fill_rgba`. Preserves full 16/32-bit float precision!
    pub fn resize_canvas(&self, new_w: u32, new_h: u32, ox: i32, oy: i32, fill_rgba: [u8; 4]) -> Self {
        let dw = new_w.max(1) as usize;
        let dh = new_h.max(1) as usize;
        let sw = self.width as usize;
        let sh = self.height as usize;

        if let Some(ref fsrc) = self.f32_data {
            let fill_f = [
                fill_rgba[0] as f32 / 255.0,
                fill_rgba[1] as f32 / 255.0,
                fill_rgba[2] as f32 / 255.0,
                fill_rgba[3] as f32 / 255.0,
            ];
            let mut fout = vec![0.0f32; dw * dh * 4];
            fout.par_chunks_mut(dw * 4).enumerate().for_each(|(dy, row)| {
                for x in 0..dw {
                    let o = x * 4;
                    row[o..o + 4].copy_from_slice(&fill_f);
                }
                let sy = dy as i32 - oy;
                if sy >= 0 && (sy as usize) < sh {
                    let sx_start = (-ox).max(0) as usize;
                    let dx_start = ox.max(0) as usize;
                    let copy_w = sw.saturating_sub(sx_start).min(dw.saturating_sub(dx_start));
                    if copy_w > 0 {
                        let s_off = (sy as usize * sw + sx_start) * 4;
                        let d_off = dx_start * 4;
                        row[d_off..d_off + copy_w * 4].copy_from_slice(&fsrc[s_off..s_off + copy_w * 4]);
                    }
                }
            });
            return Self::from_rgba_f32(dw as u32, dh as u32, fout);
        }

        let mut out = vec![0u8; dw * dh * 4];
        out.par_chunks_mut(dw * 4).enumerate().for_each(|(dy, row)| {
            for x in 0..dw {
                let o = x * 4;
                row[o..o + 4].copy_from_slice(&fill_rgba);
            }
            let sy = dy as i32 - oy;
            if sy >= 0 && (sy as usize) < sh {
                let sx_start = (-ox).max(0) as usize;
                let dx_start = ox.max(0) as usize;
                let copy_w = sw.saturating_sub(sx_start).min(dw.saturating_sub(dx_start));
                if copy_w > 0 {
                    let s_off = (sy as usize * sw + sx_start) * 4;
                    let d_off = dx_start * 4;
                    row[d_off..d_off + copy_w * 4].copy_from_slice(&self.data[s_off..s_off + copy_w * 4]);
                }
            }
        });
        Self { width: dw as u32, height: dh as u32, data: out, f32_data: None }
    }

    pub fn mirror_horizontal(&self) -> Self {
        let w = self.width as usize;
        let h = self.height as usize;
        if let Some(ref fsrc) = self.f32_data {
            let mut fout = vec![0.0f32; w * h * 4];
            fout.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                for x in 0..w {
                    let si = (y * w + (w - 1 - x)) * 4;
                    row[x * 4..x * 4 + 4].copy_from_slice(&fsrc[si..si + 4]);
                }
            });
            return Self::from_rgba_f32(self.width, self.height, fout);
        }
        let mut out = vec![0u8; w * h * 4];
        out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            for x in 0..w {
                let si = (y * w + (w - 1 - x)) * 4;
                row[x * 4..x * 4 + 4].copy_from_slice(&self.data[si..si + 4]);
            }
        });
        Self { width: self.width, height: self.height, data: out, f32_data: None }
    }

    pub fn mirror_vertical(&self) -> Self {
        let w = self.width as usize;
        let h = self.height as usize;
        if let Some(ref fsrc) = self.f32_data {
            let mut fout = vec![0.0f32; w * h * 4];
            fout.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                let sy = h - 1 - y;
                row.copy_from_slice(&fsrc[sy * w * 4..(sy + 1) * w * 4]);
            });
            return Self::from_rgba_f32(self.width, self.height, fout);
        }
        let mut out = vec![0u8; w * h * 4];
        out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            let sy = h - 1 - y;
            row.copy_from_slice(&self.data[sy * w * 4..(sy + 1) * w * 4]);
        });
        Self { width: self.width, height: self.height, data: out, f32_data: None }
    }

    pub fn rotate_90_cw(&self) -> Self {
        let sw = self.width as usize;
        let sh = self.height as usize;
        let (dw, dh) = (sh, sw);
        if let Some(ref fsrc) = self.f32_data {
            let mut fout = vec![0.0f32; dw * dh * 4];
            fout.par_chunks_mut(dw * 4).enumerate().for_each(|(dy, row)| {
                for dx in 0..dw {
                    let si = ((sh - 1 - dx) * sw + dy) * 4;
                    row[dx * 4..dx * 4 + 4].copy_from_slice(&fsrc[si..si + 4]);
                }
            });
            return Self::from_rgba_f32(dw as u32, dh as u32, fout);
        }
        let mut out = vec![0u8; dw * dh * 4];
        out.par_chunks_mut(dw * 4).enumerate().for_each(|(dy, row)| {
            for dx in 0..dw {
                let si = ((sh - 1 - dx) * sw + dy) * 4;
                row[dx * 4..dx * 4 + 4].copy_from_slice(&self.data[si..si + 4]);
            }
        });
        Self { width: dw as u32, height: dh as u32, data: out, f32_data: None }
    }

    pub fn rotate_90_ccw(&self) -> Self {
        let sw = self.width as usize;
        let sh = self.height as usize;
        let (dw, dh) = (sh, sw);
        if let Some(ref fsrc) = self.f32_data {
            let mut fout = vec![0.0f32; dw * dh * 4];
            fout.par_chunks_mut(dw * 4).enumerate().for_each(|(dy, row)| {
                for dx in 0..dw {
                    let si = (dx * sw + (sw - 1 - dy)) * 4;
                    row[dx * 4..dx * 4 + 4].copy_from_slice(&fsrc[si..si + 4]);
                }
            });
            return Self::from_rgba_f32(dw as u32, dh as u32, fout);
        }
        let mut out = vec![0u8; dw * dh * 4];
        out.par_chunks_mut(dw * 4).enumerate().for_each(|(dy, row)| {
            for dx in 0..dw {
                let si = (dx * sw + (sw - 1 - dy)) * 4;
                row[dx * 4..dx * 4 + 4].copy_from_slice(&self.data[si..si + 4]);
            }
        });
        Self { width: dw as u32, height: dh as u32, data: out, f32_data: None }
    }

    pub fn rotate_180(&self) -> Self {
        let w = self.width as usize;
        let h = self.height as usize;
        if let Some(ref fsrc) = self.f32_data {
            let mut fout = vec![0.0f32; w * h * 4];
            fout.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                let sy = h - 1 - y;
                for x in 0..w {
                    let si = (sy * w + (w - 1 - x)) * 4;
                    row[x * 4..x * 4 + 4].copy_from_slice(&fsrc[si..si + 4]);
                }
            });
            return Self::from_rgba_f32(self.width, self.height, fout);
        }
        let mut out = vec![0u8; w * h * 4];
        out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            let sy = h - 1 - y;
            for x in 0..w {
                let si = (sy * w + (w - 1 - x)) * 4;
                row[x * 4..x * 4 + 4].copy_from_slice(&self.data[si..si + 4]);
            }
        });
        Self { width: self.width, height: self.height, data: out, f32_data: None }
    }

    pub fn translate(&self, dx: i32, dy: i32) -> Self {
        let w = self.width as i32;
        let h = self.height as i32;
        if let Some(ref fsrc) = self.f32_data {
            let mut fout = vec![0.0f32; (w * h * 4) as usize];
            fout.par_chunks_mut((w * 4) as usize).enumerate().for_each(|(y, row)| {
                let sy = y as i32 - dy;
                if sy < 0 || sy >= h {
                    return;
                }
                for x in 0..w {
                    let sx = x - dx;
                    if sx >= 0 && sx < w {
                        let si = ((sy * w + sx) * 4) as usize;
                        let di = (x * 4) as usize;
                        row[di..di + 4].copy_from_slice(&fsrc[si..si + 4]);
                    }
                }
            });
            return Self::from_rgba_f32(self.width, self.height, fout);
        }
        let mut out = vec![0u8; (w * h * 4) as usize];
        out.par_chunks_mut((w * 4) as usize).enumerate().for_each(|(y, row)| {
            let sy = y as i32 - dy;
            if sy < 0 || sy >= h {
                return;
            }
            for x in 0..w {
                let sx = x - dx;
                if sx >= 0 && sx < w {
                    let si = ((sy * w + sx) * 4) as usize;
                    let di = (x * 4) as usize;
                    row[di..di + 4].copy_from_slice(&self.data[si..si + 4]);
                }
            }
        });
        Self { width: self.width, height: self.height, data: out, f32_data: None }
    }

    pub fn transform_affine(
        &self,
        tx: f32,
        ty: f32,
        sx: f32,
        sy: f32,
        angle_rad: f32,
        flip_h: bool,
        flip_v: bool,
    ) -> Self {
        self.transform_affine_pivot(
            tx,
            ty,
            sx,
            sy,
            angle_rad,
            flip_h,
            flip_v,
            self.width as f32 * 0.5,
            self.height as f32 * 0.5,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn transform_affine_pivot(
        &self,
        tx: f32,
        ty: f32,
        sx: f32,
        sy: f32,
        angle_rad: f32,
        flip_h: bool,
        flip_v: bool,
        cx: f32,
        cy: f32,
    ) -> Self {
        let w = self.width as usize;
        let h = self.height as usize;
        let cos_a = (-angle_rad).cos();
        let sin_a = (-angle_rad).sin();
        let inv_sx = if sx.abs() > 1e-4 { 1.0 / sx } else { 1.0 } * if flip_h { -1.0 } else { 1.0 };
        let inv_sy = if sy.abs() > 1e-4 { 1.0 / sy } else { 1.0 } * if flip_v { -1.0 } else { 1.0 };

        if let Some(ref fsrc) = self.f32_data {
            let mut fout = vec![0.0f32; w * h * 4];
            fout.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                let py = (y as f32 + 0.5) - (cy + ty);
                for x in 0..w {
                    let px = (x as f32 + 0.5) - (cx + tx);
                    let rx = (px * cos_a - py * sin_a) * inv_sx + cx - 0.5;
                    let ry = (px * sin_a + py * cos_a) * inv_sy + cy - 0.5;
                    if rx < 0.0 || ry < 0.0 || rx >= (w - 1) as f32 || ry >= (h - 1) as f32 {
                        continue;
                    }
                    let x0 = rx.floor() as usize;
                    let y0 = ry.floor() as usize;
                    let x1 = (x0 + 1).min(w - 1);
                    let y1 = (y0 + 1).min(h - 1);
                    let fx = rx - x0 as f32;
                    let fy = ry - y0 as f32;
                    let i00 = (y0 * w + x0) * 4;
                    let i10 = (y0 * w + x1) * 4;
                    let i01 = (y1 * w + x0) * 4;
                    let i11 = (y1 * w + x1) * 4;
                    for c in 0..4 {
                        let top = fsrc[i00 + c] * (1.0 - fx) + fsrc[i10 + c] * fx;
                        let bot = fsrc[i01 + c] * (1.0 - fx) + fsrc[i11 + c] * fx;
                        row[x * 4 + c] = top * (1.0 - fy) + bot * fy;
                    }
                }
            });
            return Self::from_rgba_f32(self.width, self.height, fout);
        }

        let mut out = vec![0u8; w * h * 4];
        out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            let py = (y as f32 + 0.5) - (cy + ty);
            for x in 0..w {
                let px = (x as f32 + 0.5) - (cx + tx);
                let rx = (px * cos_a - py * sin_a) * inv_sx + cx - 0.5;
                let ry = (px * sin_a + py * cos_a) * inv_sy + cy - 0.5;
                if rx < 0.0 || ry < 0.0 || rx >= (w - 1) as f32 || ry >= (h - 1) as f32 {
                    continue;
                }
                let x0 = rx.floor() as usize;
                let y0 = ry.floor() as usize;
                let x1 = (x0 + 1).min(w - 1);
                let y1 = (y0 + 1).min(h - 1);
                let fx = rx - x0 as f32;
                let fy = ry - y0 as f32;
                let i00 = (y0 * w + x0) * 4;
                let i10 = (y0 * w + x1) * 4;
                let i01 = (y1 * w + x0) * 4;
                let i11 = (y1 * w + x1) * 4;
                for c in 0..4 {
                    let top = self.data[i00 + c] as f32 * (1.0 - fx) + self.data[i10 + c] as f32 * fx;
                    let bot = self.data[i01 + c] as f32 * (1.0 - fx) + self.data[i11 + c] as f32 * fx;
                    row[x * 4 + c] = (top * (1.0 - fy) + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        });
        Self { width: self.width, height: self.height, data: out, f32_data: None }
    }

    pub fn crop_rect(&self, cx: u32, cy: u32, cw: u32, ch: u32) -> Self {
        let cw = cw.max(1);
        let ch = ch.max(1);
        let sw = self.width as usize;
        let sh = self.height as usize;
        let dw = cw as usize;
        let dh = ch as usize;
        let mut out_u8 = vec![0u8; dw * dh * 4];
        let mut out_f32 = self.f32_data.as_ref().map(|_| vec![0.0f32; dw * dh * 4]);

        for y in 0..dh {
            let sy = cy as usize + y;
            if sy >= sh {
                continue;
            }
            for x in 0..dw {
                let sx = cx as usize + x;
                if sx >= sw {
                    continue;
                }
                let si = (sy * sw + sx) * 4;
                let di = (y * dw + x) * 4;
                out_u8[di..di + 4].copy_from_slice(&self.data[si..si + 4]);
                if let (Some(sf), Some(df)) = (self.f32_data.as_ref(), out_f32.as_mut()) {
                    df[di..di + 4].copy_from_slice(&sf[si..si + 4]);
                }
            }
        }
        Self { width: cw, height: ch, data: out_u8, f32_data: out_f32 }
    }

    /// Ultra-fast zero-clone thumbnail generator (samples directly from `self.data` — 0 MB copied!).
    pub fn thumbnail_rgba(&self, max_side: u32) -> Self {
        let max_side = max_side.max(8);
        let sw = self.width.max(1) as usize;
        let sh = self.height.max(1) as usize;
        let scale = (max_side as f32 / sw.max(sh) as f32).min(1.0);
        let tw = ((sw as f32 * scale).round() as usize).max(4);
        let th = ((sh as f32 * scale).round() as usize).max(4);
        let mut data = vec![255u8; tw * th * 4];
        for y in 0..th {
            let sy = (((y as f32 + 0.5) * sh as f32 / th as f32) as usize).min(sh - 1);
            for x in 0..tw {
                let sx = (((x as f32 + 0.5) * sw as f32 / tw as f32) as usize).min(sw - 1);
                let si = (sy * sw + sx) * 4;
                let di = (y * tw + x) * 4;
                let a = self.data[si + 3] as f32 / 255.0;
                let chk = if ((x / 5) + (y / 5)) % 2 == 0 { 112.0 } else { 86.0 };
                data[di] = (self.data[si] as f32 * a + chk * (1.0 - a)) as u8;
                data[di + 1] = (self.data[si + 1] as f32 * a + chk * (1.0 - a)) as u8;
                data[di + 2] = (self.data[si + 2] as f32 * a + chk * (1.0 - a)) as u8;
                data[di + 3] = 255;
            }
        }
        Self { width: tw as u32, height: th as u32, data, f32_data: None }
    }
}

/// Single-channel 8-bit Transparency Mask (`255` = fully visible, `0` = hidden).
#[derive(Clone, Debug)]
pub struct LayerMask {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    pub enabled: bool,
}

impl LayerMask {
    pub fn reveal_all(width: u32, height: u32) -> Self {
        Self { width, height, data: vec![255u8; (width as usize) * (height as usize)], enabled: true }
    }

    pub fn hide_all(width: u32, height: u32) -> Self {
        Self { width, height, data: vec![0u8; (width as usize) * (height as usize)], enabled: true }
    }

    pub fn from_f32(width: u32, height: u32, mask: &[f32]) -> Self {
        let data = mask.par_iter().map(|&v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
        Self { width, height, data, enabled: true }
    }

    pub fn to_f32(&self) -> Vec<f32> {
        self.data.par_iter().map(|&v| v as f32 / 255.0).collect()
    }

    pub fn invert(&mut self) {
        self.data.par_iter_mut().for_each(|v| *v = 255 - *v);
    }

    /// Direct parallel `u8` bilinear mask resize (zero 132 MB temporary `f32` buffer!).
    pub fn resize_bilinear(&self, dst_w: u32, dst_h: u32) -> Self {
        let dw = dst_w.max(1) as usize;
        let dh = dst_h.max(1) as usize;
        let sw = self.width.max(1) as usize;
        let sh = self.height.max(1) as usize;
        if sw == dw && sh == dh {
            return self.clone();
        }
        let sx_scale = sw as f32 / dw as f32;
        let sy_scale = sh as f32 / dh as f32;
        let max_sx = sw - 1;
        let max_sy = sh - 1;
        let src = &self.data;
        let mut out = vec![0u8; dw * dh];
        out.par_chunks_mut(dw).enumerate().for_each(|(y, row)| {
            let sy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, max_sy as f32);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(max_sy);
            let fy = sy - y0 as f32;
            let r0 = y0 * sw;
            let r1 = y1 * sw;
            for x in 0..dw {
                let sx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, max_sx as f32);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(max_sx);
                let fx = sx - x0 as f32;
                let top = src[r0 + x0] as f32 * (1.0 - fx) + src[r0 + x1] as f32 * fx;
                let bot = src[r1 + x0] as f32 * (1.0 - fx) + src[r1 + x1] as f32 * fx;
                row[x] = (top * (1.0 - fy) + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
            }
        });
        Self { width: dw as u32, height: dh as u32, data: out, enabled: self.enabled }
    }

    pub fn resize_with_filter(&self, dst_w: u32, dst_h: u32, filter: ResizeFilter) -> Self {
        let dw = dst_w.max(1) as usize;
        let dh = dst_h.max(1) as usize;
        let sw = self.width.max(1) as usize;
        let sh = self.height.max(1) as usize;
        if sw == dw && sh == dh {
            return self.clone();
        }
        if filter == ResizeFilter::Bilinear {
            return self.resize_bilinear(dst_w, dst_h);
        }
        let x_taps = build_resample_taps(sw, dw, filter);
        let y_taps = build_resample_taps(sh, dh, filter);
        let mut temp = vec![0.0f32; dw * sh];
        temp.par_chunks_mut(dw).enumerate().for_each(|(y, row)| {
            let s_row = &self.data[y * sw..(y + 1) * sw];
            for (dx, tap) in x_taps.iter().enumerate() {
                let mut v = 0.0f32;
                for (k, &wt) in tap.weights.iter().enumerate() {
                    v += (s_row[tap.start + k] as f32 / 255.0) * wt;
                }
                row[dx] = v;
            }
        });
        let mut out = vec![0u8; dw * dh];
        out.par_chunks_mut(dw).enumerate().for_each(|(dy, row)| {
            let tap = &y_taps[dy];
            for dx in 0..dw {
                let mut v = 0.0f32;
                for (k, &wt) in tap.weights.iter().enumerate() {
                    v += temp[(tap.start + k) * dw + dx] * wt;
                }
                row[dx] = (v.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            }
        });
        Self { width: dw as u32, height: dh as u32, data: out, enabled: self.enabled }
    }

    pub fn resize_canvas(&self, new_w: u32, new_h: u32, ox: i32, oy: i32, fill_val: u8) -> Self {
        let dw = new_w.max(1) as usize;
        let dh = new_h.max(1) as usize;
        let sw = self.width as usize;
        let sh = self.height as usize;
        let mut out = vec![fill_val; dw * dh];
        for dy in 0..dh {
            let sy = dy as i32 - oy;
            if sy >= 0 && (sy as usize) < sh {
                let sx_start = (-ox).max(0) as usize;
                let dx_start = ox.max(0) as usize;
                let copy_w = sw.saturating_sub(sx_start).min(dw.saturating_sub(dx_start));
                if copy_w > 0 {
                    let s_off = sy as usize * sw + sx_start;
                    let d_off = dy * dw + dx_start;
                    out[d_off..d_off + copy_w].copy_from_slice(&self.data[s_off..s_off + copy_w]);
                }
            }
        }
        Self { width: dw as u32, height: dh as u32, data: out, enabled: self.enabled }
    }

    pub fn mirror_horizontal(&self) -> Self {
        let w = self.width as usize;
        let h = self.height as usize;
        let mut out = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                out[y * w + x] = self.data[y * w + (w - 1 - x)];
            }
        }
        Self { width: self.width, height: self.height, data: out, enabled: self.enabled }
    }

    pub fn mirror_vertical(&self) -> Self {
        let w = self.width as usize;
        let h = self.height as usize;
        let mut out = vec![0u8; w * h];
        for y in 0..h {
            let sy = h - 1 - y;
            out[y * w..(y + 1) * w].copy_from_slice(&self.data[sy * w..(sy + 1) * w]);
        }
        Self { width: self.width, height: self.height, data: out, enabled: self.enabled }
    }

    pub fn rotate_90_cw(&self) -> Self {
        let sw = self.width as usize;
        let sh = self.height as usize;
        let mut out = vec![0u8; sw * sh];
        for dy in 0..sw {
            for dx in 0..sh {
                out[dy * sh + dx] = self.data[(sh - 1 - dx) * sw + dy];
            }
        }
        Self { width: self.height, height: self.width, data: out, enabled: self.enabled }
    }

    pub fn rotate_90_ccw(&self) -> Self {
        let sw = self.width as usize;
        let sh = self.height as usize;
        let mut out = vec![0u8; sw * sh];
        for dy in 0..sw {
            for dx in 0..sh {
                out[dy * sh + dx] = self.data[dx * sw + (sw - 1 - dy)];
            }
        }
        Self { width: self.height, height: self.width, data: out, enabled: self.enabled }
    }

    pub fn rotate_180(&self) -> Self {
        let mut out = self.data.clone();
        out.reverse();
        Self { width: self.width, height: self.height, data: out, enabled: self.enabled }
    }

    pub fn translate(&self, dx: i32, dy: i32) -> Self {
        let w = self.width as i32;
        let h = self.height as i32;
        let mut out = vec![0u8; (w * h) as usize];
        for y in 0..h {
            let sy = y - dy;
            if sy < 0 || sy >= h {
                continue;
            }
            for x in 0..w {
                let sx = x - dx;
                if sx >= 0 && sx < w {
                    out[(y * w + x) as usize] = self.data[(sy * w + sx) as usize];
                }
            }
        }
        Self { width: self.width, height: self.height, data: out, enabled: self.enabled }
    }

    /// Returns tight pixel bounding box `[min_x, min_y, max_x, max_y]` of all non-zero mask pixels!
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let w = self.width as usize;
        let h = self.height as usize;
        let mut min_x = w;
        let mut min_y = h;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut found = false;
        for y in 0..h {
            let row = &self.data[y * w..(y + 1) * w];
            for (x, &v) in row.iter().enumerate() {
                if v > 8 {
                    found = true;
                    if x < min_x { min_x = x; }
                    if x > max_x { max_x = x; }
                    if y < min_y { min_y = y; }
                    if y > max_y { max_y = y; }
                }
            }
        }
        if found {
            Some([min_x as f32, min_y as f32, (max_x + 1) as f32, (max_y + 1) as f32])
        } else {
            None
        }
    }

    pub fn transform_affine(
        &self,
        tx: f32,
        ty: f32,
        sx: f32,
        sy: f32,
        angle_rad: f32,
        flip_h: bool,
        flip_v: bool,
    ) -> Self {
        self.transform_affine_pivot(
            tx,
            ty,
            sx,
            sy,
            angle_rad,
            flip_h,
            flip_v,
            self.width as f32 * 0.5,
            self.height as f32 * 0.5,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn transform_affine_pivot(
        &self,
        tx: f32,
        ty: f32,
        sx: f32,
        sy: f32,
        angle_rad: f32,
        flip_h: bool,
        flip_v: bool,
        cx: f32,
        cy: f32,
    ) -> Self {
        let w = self.width as usize;
        let h = self.height as usize;
        let cos_a = (-angle_rad).cos();
        let sin_a = (-angle_rad).sin();
        let inv_sx = if sx.abs() > 1e-4 { 1.0 / sx } else { 1.0 } * if flip_h { -1.0 } else { 1.0 };
        let inv_sy = if sy.abs() > 1e-4 { 1.0 / sy } else { 1.0 } * if flip_v { -1.0 } else { 1.0 };
        let mut out = vec![0u8; w * h];
        for y in 0..h {
            let py = (y as f32 + 0.5) - (cy + ty);
            for x in 0..w {
                let px = (x as f32 + 0.5) - (cx + tx);
                let rx = (px * cos_a - py * sin_a) * inv_sx + cx - 0.5;
                let ry = (px * sin_a + py * cos_a) * inv_sy + cy - 0.5;
                if rx < 0.0 || ry < 0.0 || rx >= (w - 1) as f32 || ry >= (h - 1) as f32 {
                    continue;
                }
                let x0 = rx.floor() as usize;
                let y0 = ry.floor() as usize;
                let x1 = (x0 + 1).min(w - 1);
                let y1 = (y0 + 1).min(h - 1);
                let fx = rx - x0 as f32;
                let fy = ry - y0 as f32;
                let top = self.data[y0 * w + x0] as f32 * (1.0 - fx) + self.data[y0 * w + x1] as f32 * fx;
                let bot = self.data[y1 * w + x0] as f32 * (1.0 - fx) + self.data[y1 * w + x1] as f32 * fx;
                out[y * w + x] = (top * (1.0 - fy) + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
        Self { width: self.width, height: self.height, data: out, enabled: self.enabled }
    }

    pub fn crop_rect(&self, cx: u32, cy: u32, cw: u32, ch: u32) -> Self {
        let cw = cw.max(1);
        let ch = ch.max(1);
        let sw = self.width as usize;
        let sh = self.height as usize;
        let dw = cw as usize;
        let dh = ch as usize;
        let mut out = vec![0u8; dw * dh];
        for y in 0..dh {
            let sy = cy as usize + y;
            if sy >= sh { continue; }
            for x in 0..dw {
                let sx = cx as usize + x;
                if sx < sw {
                    out[y * dw + x] = self.data[sy * sw + sx];
                }
            }
        }
        Self { width: cw, height: ch, data: out, enabled: self.enabled }
    }

    pub fn thumbnail_rgba(&self, max_side: u32) -> RgbaImage {
        let max_side = max_side.max(8);
        let sw = self.width.max(1) as usize;
        let sh = self.height.max(1) as usize;
        let scale = (max_side as f32 / sw.max(sh) as f32).min(1.0);
        let tw = ((sw as f32 * scale).round() as usize).max(4);
        let th = ((sh as f32 * scale).round() as usize).max(4);
        let mut data = vec![255u8; tw * th * 4];
        for y in 0..th {
            let sy = ((y as f32 + 0.5) * sh as f32 / th as f32).clamp(0.0, (sh - 1) as f32) as usize;
            for x in 0..tw {
                let sx = ((x as f32 + 0.5) * sw as f32 / tw as f32).clamp(0.0, (sw - 1) as f32) as usize;
                let v = self.data[sy * sw + sx];
                let idx = (y * tw + x) * 4;
                data[idx] = v;
                data[idx + 1] = v;
                data[idx + 2] = v;
                data[idx + 3] = 255;
            }
        }
        RgbaImage { width: tw as u32, height: th as u32, data, f32_data: None }
    }
}

/// Complete Krita / Photo Studio Blending Modes (29 modes including Wavelet Grain Merge/Extract!).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendMode {
    Normal,
    Darken,
    Multiply,
    Burn,
    LinearBurn,
    DarkerColor,
    Lighten,
    Screen,
    ColorDodge,
    Addition,
    LighterColor,
    Overlay,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
    GrainMerge,
    GrainExtract,
    Erase,
}

impl BlendMode {
    pub const ALL: [BlendMode; 29] = [
        BlendMode::Normal,
        BlendMode::Darken,
        BlendMode::Multiply,
        BlendMode::Burn,
        BlendMode::LinearBurn,
        BlendMode::DarkerColor,
        BlendMode::Lighten,
        BlendMode::Screen,
        BlendMode::ColorDodge,
        BlendMode::Addition,
        BlendMode::LighterColor,
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Subtract,
        BlendMode::Divide,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::GrainMerge,
        BlendMode::GrainExtract,
        BlendMode::Erase,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Darken => "Darken",
            Self::Multiply => "Multiply",
            Self::Burn => "Color Burn",
            Self::LinearBurn => "Linear Burn",
            Self::DarkerColor => "Darker Color",
            Self::Lighten => "Lighten",
            Self::Screen => "Screen",
            Self::ColorDodge => "Color Dodge",
            Self::Addition => "Addition (Linear Dodge)",
            Self::LighterColor => "Lighter Color",
            Self::Overlay => "Overlay",
            Self::SoftLight => "Soft Light (SVG)",
            Self::HardLight => "Hard Light",
            Self::VividLight => "Vivid Light",
            Self::LinearLight => "Linear Light",
            Self::PinLight => "Pin Light",
            Self::HardMix => "Hard Mix",
            Self::Difference => "Difference",
            Self::Exclusion => "Exclusion",
            Self::Subtract => "Subtract",
            Self::Divide => "Divide",
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Color => "Color",
            Self::Luminosity => "Luminosity",
            Self::GrainMerge => "Grain Merge",
            Self::GrainExtract => "Grain Extract",
            Self::Erase => "Erase",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: u64,
    pub name: String,
    pub kind: LayerKind,
    pub pixels: RgbaImage,
    pub mask: Option<LayerMask>,
    pub visible: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    /// True if this layer is a Group folder containing child layers whose `parent_group == Some(self.id)`.
    pub is_group: bool,
    /// Optional parent Group layer ID (`None` = top-level layer).
    pub parent_group: Option<u64>,
    /// UI collapsed state for Group folders.
    pub collapsed: bool,
    /// Per-layer revision counter so `LayerThumbCache` only updates the single edited layer!
    pub layer_rev: u64,
}

impl Layer {
    pub fn is_paint(&self) -> bool {
        matches!(self.kind, LayerKind::Paint) && !self.is_group
    }

    pub fn is_adjustment(&self) -> bool {
        matches!(self.kind, LayerKind::Adjustment(_))
    }

    pub fn is_fill(&self) -> bool {
        matches!(self.kind, LayerKind::Fill(_))
    }

    pub fn is_file(&self) -> bool {
        matches!(self.kind, LayerKind::File(_))
    }

    /// True for layers that store canvas-sized raster pixels (Paint layers AND rendered Linked File Layers).
    pub fn has_raster_pixels(&self) -> bool {
        self.is_paint() || self.is_file()
    }

    pub fn is_spatial_filter(&self) -> bool {
        matches!(&self.kind, LayerKind::Adjustment(spec) if spec.is_spatial())
    }

    pub fn spatial_radius_px(&self) -> f32 {
        match &self.kind {
            LayerKind::Adjustment(spec) => spec.spatial_radius_px(),
            _ => 0.0,
        }
    }
}

/// A multi-layer Kroma photo document supporting 8/16/32-bit, Groups, Adjustment/Fill Layers, Selections & Multi-Selection!
#[derive(Clone, Debug)]
pub struct Document {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub depth: ColorDepth,
    pub gamma: GammaSpace,
    /// Professional Working Color Gamut (`sRGB`, `Adobe RGB (1998)`, `ProPhoto RGB`, `CMYK Print Prep`).
    pub gamut: ColorGamut,
    /// Live CMYK Coated Press Soft-Proofing toggle (`Ctrl+Y`).
    pub soft_proof_cmyk: bool,
    /// Live Out-of-Gamut Warning overlay toggle (`Ctrl+Shift+Y`) — highlights unprintable/out-of-sRGB colors!
    pub gamut_warning: bool,
    pub layers: Vec<Layer>,
    pub active_layer: usize,
    /// All currently selected layer indices (supports Ctrl+Click & Shift+Click multi-select!).
    pub selected_layers: Vec<usize>,
    /// Optional active pixel selection mask (`255` = selected, `0` = unselected).
    pub selection: Option<LayerMask>,
    pub editing_mask: bool,
    /// Optional non-destructive Isolate Layer View (`Some(layer_id)` shows only that layer/group cleanly!).
    pub isolated_layer: Option<u64>,
    /// Horizontal precision guide Y positions in document pixels (dragged down from the top ruler).
    pub guides_h: Vec<f32>,
    /// Vertical precision guide X positions in document pixels (dragged right from the left ruler).
    pub guides_v: Vec<f32>,
    /// Preserved camera EXIF, embedded ICC color profile, and editable photographer/copyright metadata!
    pub metadata: crate::exif::ImageMetadata,
    pub revision: u64,
    next_id: u64,
}

impl Document {
    pub fn new_blank(title: impl Into<String>, width: u32, height: u32) -> Self {
        let mut doc = Self {
            title: title.into(),
            width,
            height,
            depth: ColorDepth::U8,
            gamma: GammaSpace::Srgb,
            gamut: ColorGamut::Srgb,
            soft_proof_cmyk: false,
            gamut_warning: false,
            layers: Vec::new(),
            active_layer: 0,
            selected_layers: Vec::new(),
            selection: None,
            editing_mask: false,
            isolated_layer: None,
            guides_h: Vec::new(),
            guides_v: Vec::new(),
            metadata: crate::exif::ImageMetadata::default(),
            revision: 1,
            next_id: 1,
        };
        let bg = RgbaImage::new_solid(width, height, [235, 237, 240, 255]);
        doc.add_layer("Background", bg);
        let paint = RgbaImage::new_transparent(width, height);
        doc.add_layer("Retouch Layer", paint);
        doc
    }

    pub fn from_image(title: impl Into<String>, img: RgbaImage) -> Self {
        let (width, height) = (img.width, img.height);
        let depth = if img.f32_data.is_some() { ColorDepth::U16 } else { ColorDepth::U8 };
        let mut doc = Self {
            title: title.into(),
            width,
            height,
            depth,
            gamma: GammaSpace::Srgb,
            gamut: ColorGamut::Srgb,
            soft_proof_cmyk: false,
            gamut_warning: false,
            layers: Vec::new(),
            active_layer: 0,
            selected_layers: Vec::new(),
            selection: None,
            editing_mask: false,
            isolated_layer: None,
            guides_h: Vec::new(),
            guides_v: Vec::new(),
            metadata: crate::exif::ImageMetadata::default(),
            revision: 1,
            next_id: 1,
        };
        doc.add_layer("Original Photo", img);
        doc
    }

    /// Toggle non-destructive Isolate Layer View for `layer_id` (leaves all layer visibility flags intact!).
    pub fn toggle_isolate_layer(&mut self, layer_id: u64) -> Option<String> {
        if self.isolated_layer == Some(layer_id) {
            self.isolated_layer = None;
            self.bump_revision();
            return Some("Exited Isolate Layer view (full layer stack restored).".into());
        }
        let name = self.layers.iter().find(|l| l.id == layer_id)?.name.clone();
        self.isolated_layer = Some(layer_id);
        self.bump_revision();
        Some(format!("Isolated layer '{}' — press Alt+I or Alt+Click eye to restore full stack.", name))
    }

    /// Add horizontal & vertical center guides at 50% width / height (skips duplicates within 1 px).
    pub fn add_center_guides(&mut self) {
        let cx = self.width as f32 * 0.5;
        let cy = self.height as f32 * 0.5;
        if !self.guides_v.iter().any(|&x| (x - cx).abs() < 1.0) {
            self.guides_v.push(cx);
        }
        if !self.guides_h.iter().any(|&y| (y - cy).abs() < 1.0) {
            self.guides_h.push(cy);
        }
    }

    /// Add Rule-of-Thirds studio composition guides at 33.33% and 66.67% H & V.
    pub fn add_thirds_guides(&mut self) {
        let w = self.width as f32;
        let h = self.height as f32;
        for f in [1.0 / 3.0, 2.0 / 3.0] {
            let gx = w * f;
            let gy = h * f;
            if !self.guides_v.iter().any(|&x| (x - gx).abs() < 1.0) {
                self.guides_v.push(gx);
            }
            if !self.guides_h.iter().any(|&y| (y - gy).abs() < 1.0) {
                self.guides_h.push(gy);
            }
        }
    }

    /// Snap a document X coordinate to the nearest vertical guide (or document edge) within `tol_doc` px.
    pub fn snap_x_to_guides(&self, x: f32, tol_doc: f32) -> f32 {
        let mut best = x;
        let mut best_d = tol_doc;
        for &gx in &self.guides_v {
            let d = (x - gx).abs();
            if d < best_d {
                best_d = d;
                best = gx;
            }
        }
        best
    }

    /// Snap a document Y coordinate to the nearest horizontal guide (or document edge) within `tol_doc` px.
    pub fn snap_y_to_guides(&self, y: f32, tol_doc: f32) -> f32 {
        let mut best = y;
        let mut best_d = tol_doc;
        for &gy in &self.guides_h {
            let d = (y - gy).abs();
            if d < best_d {
                best_d = d;
                best = gy;
            }
        }
        best
    }

    /// Toggle Isolate Layer View for the currently active layer.
    pub fn toggle_isolate_active(&mut self) -> Option<String> {
        let id = self.active_layer_ref()?.id;
        self.toggle_isolate_layer(id)
    }

    pub fn clear_isolation(&mut self) -> bool {
        if self.isolated_layer.take().is_some() {
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn select_single(&mut self, idx: usize) {
        if idx < self.layers.len() {
            self.active_layer = idx;
            self.selected_layers = vec![idx];
        }
    }

    pub fn toggle_select(&mut self, idx: usize) {
        if idx >= self.layers.len() {
            return;
        }
        if let Some(pos) = self.selected_layers.iter().position(|&i| i == idx) {
            if self.selected_layers.len() > 1 {
                self.selected_layers.remove(pos);
                if self.active_layer == idx {
                    self.active_layer = *self.selected_layers.last().unwrap_or(&0);
                }
            }
        } else {
            self.selected_layers.push(idx);
            self.active_layer = idx;
        }
    }

    pub fn select_range_to(&mut self, idx: usize) {
        if idx >= self.layers.len() {
            return;
        }
        let lo = self.active_layer.min(idx);
        let hi = self.active_layer.max(idx);
        self.selected_layers = (lo..=hi).collect();
        self.active_layer = idx;
    }

    pub fn is_selected(&self, idx: usize) -> bool {
        idx == self.active_layer || self.selected_layers.contains(&idx)
    }

    fn normalize_selection(&mut self) {
        let len = self.layers.len();
        if len == 0 {
            self.active_layer = 0;
            self.selected_layers.clear();
            return;
        }
        if self.active_layer >= len {
            self.active_layer = len - 1;
        }
        self.selected_layers.retain(|&i| i < len);
        if self.selected_layers.is_empty() {
            self.selected_layers.push(self.active_layer);
        }
    }

    /// Create an empty Group Layer or wrap all currently selected non-group layers into a Group (`Ctrl+G`)!
    pub fn group_selected(&mut self, name: impl Into<String>) -> Option<usize> {
        let mut indices: Vec<usize> = self
            .selected_layers
            .iter()
            .copied()
            .filter(|&i| i < self.layers.len() && !self.layers[i].is_group)
            .collect();
        if indices.is_empty() && self.active_layer < self.layers.len() && !self.layers[self.active_layer].is_group {
            indices.push(self.active_layer);
        }
        indices.sort_unstable();
        indices.dedup();

        let gid = self.next_id;
        self.next_id += 1;

        // Place group folder right above the highest selected child
        let insert_idx = indices.last().map(|&i| i + 1).unwrap_or(self.layers.len());
        for &ci in &indices {
            self.layers[ci].parent_group = Some(gid);
        }

        self.layers.insert(
            insert_idx,
            Layer {
                id: gid,
                name: name.into(),
                kind: LayerKind::Group,
                pixels: RgbaImage::new_transparent(1, 1),
                mask: None,
                visible: true,
                opacity: 1.0,
                blend: BlendMode::Normal,
                is_group: true,
                parent_group: None,
                collapsed: false,
                layer_rev: 1,
            },
        );
        self.select_single(insert_idx);
        self.editing_mask = false;
        self.bump_revision();
        Some(insert_idx)
    }

    /// Ungroup the active Group folder (or the parent group of the active layer), keeping all child layers intact!
    pub fn ungroup_active(&mut self) -> bool {
        let Some(layer) = self.layers.get(self.active_layer) else { return false };
        let group_idx = if layer.is_group {
            self.active_layer
        } else if let Some(pg) = layer.parent_group {
            let Some(gi) = self.layers.iter().position(|l| l.id == pg && l.is_group) else { return false };
            gi
        } else {
            return false;
        };
        let gid = self.layers[group_idx].id;
        for l in &mut self.layers {
            if l.parent_group == Some(gid) {
                l.parent_group = None;
            }
        }
        self.layers.remove(group_idx);
        self.normalize_selection();
        self.editing_mask = false;
        self.bump_revision();
        true
    }

    pub fn delete_selected_layers(&mut self) -> bool {
        let mut to_del: Vec<usize> = self
            .selected_layers
            .iter()
            .copied()
            .filter(|&i| i < self.layers.len())
            .collect();
        if to_del.is_empty() {
            to_del.push(self.active_layer);
        }
        // Also include children of any selected group
        let group_ids: Vec<u64> = to_del
            .iter()
            .filter_map(|&i| self.layers.get(i).filter(|l| l.is_group).map(|l| l.id))
            .collect();
        for (i, l) in self.layers.iter().enumerate() {
            if l.parent_group.is_some_and(|pg| group_ids.contains(&pg)) && !to_del.contains(&i) {
                to_del.push(i);
            }
        }
        if to_del.len() >= self.layers.len() {
            return false; // Always keep at least 1 layer
        }
        to_del.sort_unstable();
        for i in to_del.into_iter().rev() {
            self.layers.remove(i);
        }
        self.normalize_selection();
        self.editing_mask = false;
        self.bump_revision();
        true
    }

    /// Flatten a single Group layer (combining all its children into one raster layer while preserving
    /// the group's name, visibility, blend mode, opacity, and Transparency Mask!).
    pub fn merge_group(&mut self, group_idx: usize) -> bool {
        let Some(grp) = self.layers.get(group_idx).cloned() else { return false };
        if !grp.is_group {
            return false;
        }
        let gid = grp.id;
        let child_indices: Vec<usize> = self
            .layers
            .iter()
            .enumerate()
            .filter_map(|(i, l)| (l.parent_group == Some(gid)).then_some(i))
            .collect();

        let merged_px = if child_indices.is_empty() {
            RgbaImage::new_transparent_for_depth(self.width, self.height, self.depth)
        } else {
            let child_layers: Vec<Layer> = child_indices
                .iter()
                .map(|&i| {
                    let mut cl = self.layers[i].clone();
                    cl.parent_group = None;
                    cl
                })
                .collect();
            let temp = Document {
                title: String::new(),
                width: self.width,
                height: self.height,
                depth: self.depth,
                gamma: self.gamma,
                gamut: ColorGamut::Srgb,
                soft_proof_cmyk: false,
                gamut_warning: false,
                layers: child_layers,
                active_layer: 0,
                selected_layers: vec![0],
                selection: None,
                editing_mask: false,
                isolated_layer: None,
                guides_h: Vec::new(),
                guides_v: Vec::new(),
                metadata: crate::exif::ImageMetadata::default(),
                revision: 0,
                next_id: 1,
            };
            temp.composite()
        };

        // Turn the group folder itself into the flattened raster layer, then remove its old children
        self.layers[group_idx].is_group = false;
        self.layers[group_idx].kind = LayerKind::Paint;
        self.layers[group_idx].collapsed = false;
        self.layers[group_idx].pixels = merged_px;
        self.layers[group_idx].layer_rev = self.layers[group_idx].layer_rev.wrapping_add(1);

        let mut new_idx = group_idx;
        for &ci in child_indices.iter().rev() {
            self.layers.remove(ci);
            if ci < new_idx {
                new_idx -= 1;
            }
        }
        self.select_single(new_idx);
        self.editing_mask = false;
        self.bump_revision();
        true
    }

    /// Merge all multi-selected layers/groups, merge an active Group into a single raster layer,
    /// or merge a single active layer down into the sibling below it!
    pub fn merge_selected_or_down(&mut self) -> bool {
        let mut sel: Vec<usize> = self
            .selected_layers
            .iter()
            .copied()
            .filter(|&i| i < self.layers.len())
            .collect();
        sel.sort_unstable();
        sel.dedup();

        // Single selection: if it's a Group, flatten the Group; otherwise merge down into sibling below!
        if sel.len() <= 1 {
            let active = sel.first().copied().unwrap_or(self.active_layer);
            if self.layers.get(active).is_some_and(|l| l.is_group) {
                return self.merge_group(active);
            }
            return self.merge_active_down();
        }

        // Multi-selection: expand any selected Group(s) to include all their children so groups merge cleanly!
        let selected_group_ids: Vec<u64> = sel
            .iter()
            .filter_map(|&i| self.layers.get(i).filter(|l| l.is_group).map(|l| l.id))
            .collect();
        let mut all_indices = sel.clone();
        for (i, l) in self.layers.iter().enumerate() {
            if l.parent_group.is_some_and(|pg| selected_group_ids.contains(&pg)) && !all_indices.contains(&i) {
                all_indices.push(i);
            }
        }
        all_indices.sort_unstable();
        all_indices.dedup();

        let target_idx = all_indices[0];
        let common_parent = {
            let first_p = self.layers[sel[0]].parent_group;
            if sel.iter().all(|&i| !self.layers[i].is_group && self.layers[i].parent_group == first_p) {
                first_p
            } else {
                None
            }
        };
        let merged_name = if sel.len() == 1 {
            self.layers[sel[0]].name.clone()
        } else {
            format!("{} (Merged)", self.layers[*sel.last().unwrap()].name)
        };

        // Build a self-contained temp Document preserving selected groups and detaching standalone children
        let sub_layers: Vec<Layer> = all_indices
            .iter()
            .map(|&i| {
                let mut cl = self.layers[i].clone();
                if let Some(pg) = cl.parent_group {
                    if !selected_group_ids.contains(&pg) {
                        cl.parent_group = None;
                    }
                }
                cl
            })
            .collect();
        let temp = Document {
            title: String::new(),
            width: self.width,
            height: self.height,
            depth: self.depth,
            gamma: self.gamma,
            gamut: ColorGamut::Srgb,
            soft_proof_cmyk: false,
            gamut_warning: false,
            layers: sub_layers,
            active_layer: 0,
            selected_layers: vec![0],
            selection: None,
            editing_mask: false,
            isolated_layer: None,
            guides_h: Vec::new(),
            guides_v: Vec::new(),
            metadata: crate::exif::ImageMetadata::default(),
            revision: 0,
            next_id: 1,
        };
        let merged = temp.composite();

        let new_id = self.next_id;
        self.next_id += 1;
        for &i in all_indices.iter().rev() {
            self.layers.remove(i);
        }
        let insert_pos = target_idx.min(self.layers.len());
        self.layers.insert(
            insert_pos,
            Layer {
                id: new_id,
                name: merged_name,
                kind: LayerKind::Paint,
                pixels: merged,
                mask: None,
                visible: true,
                opacity: 1.0,
                blend: BlendMode::Normal,
                is_group: false,
                parent_group: common_parent,
                collapsed: false,
                layer_rev: 1,
            },
        );
        self.select_single(insert_pos);
        self.editing_mask = false;
        self.bump_revision();
        true
    }

    pub fn convert_depth(&mut self, new_depth: ColorDepth) {
        self.depth = new_depth;
        for l in &mut self.layers {
            if !l.is_group {
                if new_depth.is_high_bit() {
                    l.pixels.promote_f32();
                } else {
                    l.pixels.demote_u8();
                }
            }
        }
        self.bump_revision();
    }

    /// Change document working color gamut (`sRGB`, `Adobe RGB (1998)`, `ProPhoto RGB`, `CMYK Print Prep`).
    /// - `convert_pixels == true`: mathematically transforms every Paint Layer's RGB channels to preserve visual color!
    /// - `convert_pixels == false`: assigns the profile tag without altering pixel numbers (e.g. untagged camera files).
    pub fn convert_gamut(&mut self, new_gamut: ColorGamut, convert_pixels: bool) {
        let old_gamut = self.gamut;
        self.gamut = new_gamut;
        if convert_pixels && old_gamut != new_gamut {
            for l in &mut self.layers {
                if !l.is_paint() {
                    continue;
                }
                if let Some(ref mut fbuf) = l.pixels.f32_data {
                    fbuf.par_chunks_mut(4).for_each(|px| {
                        let out = convert_gamut_rgb(old_gamut, new_gamut, [px[0], px[1], px[2]]);
                        px[0] = out[0];
                        px[1] = out[1];
                        px[2] = out[2];
                    });
                    l.pixels.sync_u8_from_f32();
                } else {
                    l.pixels.data.par_chunks_mut(4).for_each(|px| {
                        let rgb = [px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0];
                        let out = convert_gamut_rgb(old_gamut, new_gamut, rgb);
                        px[0] = (out[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        px[1] = (out[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        px[2] = (out[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    });
                }
            }
        }
        self.bump_all_layer_revs();
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        if let Some(l) = self.layers.get_mut(self.active_layer) {
            l.layer_rev = l.layer_rev.wrapping_add(1);
        }
    }

    pub fn bump_all_layer_revs(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        for l in &mut self.layers {
            l.layer_rev = l.layer_rev.wrapping_add(1);
        }
    }

    pub fn add_layer(&mut self, name: impl Into<String>, pixels: RgbaImage) -> usize {
        self.add_layer_with_blend(name, pixels, BlendMode::Normal)
    }

    pub fn add_layer_with_blend(
        &mut self,
        name: impl Into<String>,
        mut pixels: RgbaImage,
        blend: BlendMode,
    ) -> usize {
        if self.depth.is_high_bit() {
            pixels.promote_f32();
        }
        let id = self.next_id;
        self.next_id += 1;
        let parent_group = self
            .layers
            .get(self.active_layer)
            .and_then(|l| if l.is_group { Some(l.id) } else { l.parent_group });
        let insert_idx = if self.layers.is_empty() {
            0
        } else if self.layers.get(self.active_layer).is_some_and(|l| l.is_group) {
            self.active_layer // Insert inside group directly beneath group header!
        } else {
            (self.active_layer + 1).min(self.layers.len())
        };
        self.layers.insert(
            insert_idx,
            Layer {
                id,
                name: name.into(),
                kind: LayerKind::Paint,
                pixels,
                mask: None,
                visible: true,
                opacity: 1.0,
                blend,
                is_group: false,
                parent_group,
                collapsed: false,
                layer_rev: 1,
            },
        );
        self.select_single(insert_idx);
        self.editing_mask = false;
        self.bump_revision();
        insert_idx
    }

    /// Add a Krita-style Non-Destructive Filter / Adjustment Layer (Curves, Levels, Exposure, Hue/Sat, Color Balance, B&W)!
    pub fn add_adjustment_layer(&mut self, name: impl Into<String>, spec: AdjustmentSpec) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let parent_group = self
            .layers
            .get(self.active_layer)
            .and_then(|l| if l.is_group { Some(l.id) } else { l.parent_group });
        let insert_idx = if self.layers.is_empty() {
            0
        } else if self.layers.get(self.active_layer).is_some_and(|l| l.is_group) {
            self.active_layer
        } else {
            (self.active_layer + 1).min(self.layers.len())
        };
        // If there is an active selection, automatically turn it into the Adjustment Layer's Transparency Mask!
        let mask = self.selection.clone();
        self.layers.insert(
            insert_idx,
            Layer {
                id,
                name: name.into(),
                kind: LayerKind::Adjustment(spec),
                pixels: RgbaImage::new_transparent(1, 1),
                mask,
                visible: true,
                opacity: 1.0,
                blend: BlendMode::Normal,
                is_group: false,
                parent_group,
                collapsed: false,
                layer_rev: 1,
            },
        );
        self.select_single(insert_idx);
        self.editing_mask = false;
        self.bump_revision();
        insert_idx
    }

    /// Add a Krita-style Non-Destructive Solid Color or Gradient Fill Layer!
    pub fn add_fill_layer(&mut self, name: impl Into<String>, spec: FillSpec) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let parent_group = self
            .layers
            .get(self.active_layer)
            .and_then(|l| if l.is_group { Some(l.id) } else { l.parent_group });
        let insert_idx = if self.layers.is_empty() {
            0
        } else if self.layers.get(self.active_layer).is_some_and(|l| l.is_group) {
            self.active_layer
        } else {
            (self.active_layer + 1).min(self.layers.len())
        };
        let mask = self.selection.clone();
        self.layers.insert(
            insert_idx,
            Layer {
                id,
                name: name.into(),
                kind: LayerKind::Fill(spec),
                pixels: RgbaImage::new_transparent(1, 1),
                mask,
                visible: true,
                opacity: 1.0,
                blend: BlendMode::Normal,
                is_group: false,
                parent_group,
                collapsed: false,
                layer_rev: 1,
            },
        );
        self.select_single(insert_idx);
        self.editing_mask = false;
        self.bump_revision();
        insert_idx
    }

    /// Add a Linked External File Layer (`.svg`, `.kra`, `.ora`, `.png`, `.jpg`, `.tif`, `.webp`, `.xcf`, `.psd`)!
    pub fn add_file_layer(&mut self, name: impl Into<String>, spec: crate::adjustments::FileLayerSpec, pixels: RgbaImage) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let parent_group = self
            .layers
            .get(self.active_layer)
            .and_then(|l| if l.is_group { Some(l.id) } else { l.parent_group });
        let insert_idx = if self.layers.is_empty() {
            0
        } else if self.layers.get(self.active_layer).is_some_and(|l| l.is_group) {
            self.active_layer
        } else {
            (self.active_layer + 1).min(self.layers.len())
        };
        self.layers.insert(
            insert_idx,
            Layer {
                id,
                name: name.into(),
                kind: LayerKind::File(spec),
                pixels,
                mask: None,
                visible: true,
                opacity: 1.0,
                blend: BlendMode::Normal,
                is_group: false,
                parent_group,
                collapsed: false,
                layer_rev: 1,
            },
        );
        self.select_single(insert_idx);
        self.editing_mask = false;
        self.bump_revision();
        insert_idx
    }

    /// Interactive Gradient Tool action:
    /// - On a Gradient Fill Layer -> updates its live non-destructive start/end/colors!
    /// - When painting a Transparency Mask -> paints a smooth White→Black gradient into the mask!
    /// - On a Paint Layer -> renders a smooth alpha-blended gradient (respecting active Selection!).
    pub fn apply_gradient_to_active(
        &mut self,
        kind: GradientKind,
        start_px: [f32; 2],
        end_px: [f32; 2],
        color_a: [u8; 4],
        color_b: [u8; 4],
        transparent_b: bool,
        opacity: f32,
    ) -> bool {
        let (w, h) = (self.width as usize, self.height as usize);
        if w == 0 || h == 0 || self.active_layer >= self.layers.len() {
            return false;
        }
        let norm_start = [start_px[0] / w as f32, start_px[1] / h as f32];
        let norm_end = [end_px[0] / w as f32, end_px[1] / h as f32];
        let spec = FillSpec::Gradient {
            kind,
            start: norm_start,
            end: norm_end,
            color_a,
            color_b,
            transparent_b,
        };

        // 1. Live non-destructive Gradient Fill Layer!
        if !self.editing_mask && matches!(self.layers[self.active_layer].kind, LayerKind::Fill(FillSpec::Gradient { .. })) {
            self.layers[self.active_layer].kind = LayerKind::Fill(spec);
            self.bump_revision();
            return true;
        }

        let sel_ref = self
            .selection
            .as_ref()
            .filter(|s| s.enabled && s.width == self.width && s.height == self.height)
            .map(|s| s.data.clone());

        // 2. Transparency Mask Gradient!
        if self.editing_mask {
            let Some(ref mut mask) = self.layers[self.active_layer].mask else {
                return false;
            };
            let lum_a = (0.299 * color_a[0] as f32 + 0.587 * color_a[1] as f32 + 0.114 * color_a[2] as f32) / 255.0;
            let lum_b = (0.299 * color_b[0] as f32 + 0.587 * color_b[1] as f32 + 0.114 * color_b[2] as f32) / 255.0;
            mask.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for x in 0..w {
                    let sel_w = sel_ref.as_ref().map_or(1.0, |s| s[y * w + x] as f32 / 255.0);
                    if sel_w <= 0.001 { continue; }
                    let g = eval_fill_rgba(&spec, x, y, w, h);
                    let a = (g[3] * opacity * sel_w).clamp(0.0, 1.0);
                    let target_lum = if transparent_b {
                        lum_a
                    } else {
                        let gl = 0.299 * g[0] + 0.587 * g[1] + 0.114 * g[2];
                        let _ = lum_b;
                        gl
                    };
                    let cur = row[x] as f32 / 255.0;
                    let out = cur * (1.0 - a) + target_lum * a;
                    row[x] = (out.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
            });
            self.bump_revision();
            return true;
        }

        // 3. Paint Layer Gradient (8-bit and 16/32-bit float!)
        let layer = &mut self.layers[self.active_layer];
        if !layer.is_paint() {
            return false;
        }
        let op = opacity.clamp(0.01, 1.0);
        if let Some(ref mut fbuf) = layer.pixels.f32_data {
            fbuf.par_chunks_mut(w * 4)
                .zip(layer.pixels.data.par_chunks_mut(w * 4))
                .enumerate()
                .for_each(|(y, (row_f, row_u))| {
                    for x in 0..w {
                        let sel_w = sel_ref.as_ref().map_or(1.0, |s| s[y * w + x] as f32 / 255.0);
                        if sel_w <= 0.001 { continue; }
                        let g = eval_fill_rgba(&spec, x, y, w, h);
                        let sa = (g[3] * op * sel_w).clamp(0.0, 1.0);
                        if sa <= 1e-4 { continue; }
                        let p = x * 4;
                        let da = row_f[p + 3];
                        let oa = sa + da * (1.0 - sa);
                        let inv = if oa > 1e-5 { 1.0 / oa } else { 0.0 };
                        for c in 0..3 {
                            let v = ((g[c] * sa + row_f[p + c] * da * (1.0 - sa)) * inv).clamp(0.0, 1.0);
                            row_f[p + c] = v;
                            row_u[p + c] = (v * 255.0 + 0.5) as u8;
                        }
                        row_f[p + 3] = oa;
                        row_u[p + 3] = (oa.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                });
        } else {
            layer.pixels.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row_u)| {
                for x in 0..w {
                    let sel_w = sel_ref.as_ref().map_or(1.0, |s| s[y * w + x] as f32 / 255.0);
                    if sel_w <= 0.001 { continue; }
                    let g = eval_fill_rgba(&spec, x, y, w, h);
                    let sa = (g[3] * op * sel_w).clamp(0.0, 1.0);
                    if sa <= 1e-4 { continue; }
                    let p = x * 4;
                    let da = row_u[p + 3] as f32 / 255.0;
                    let oa = sa + da * (1.0 - sa);
                    let inv = if oa > 1e-5 { 1.0 / oa } else { 0.0 };
                    for c in 0..3 {
                        let dc = row_u[p + c] as f32 / 255.0;
                        let v = ((g[c] * sa + dc * da * (1.0 - sa)) * inv).clamp(0.0, 1.0);
                        row_u[p + c] = (v * 255.0 + 0.5) as u8;
                    }
                    row_u[p + 3] = (oa.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
            });
        }
        self.bump_revision();
        true
    }

    /// Duplicates the active Layer OR an entire Layer Group (including ALL child layers, masks & settings!).
    pub fn duplicate_active_layer(&mut self) -> Option<usize> {
        let src = self.layers.get(self.active_layer)?.clone();
        if src.is_group {
            let old_gid = src.id;
            let new_gid = self.next_id;
            self.next_id += 1;

            // Collect all children of this group in bottom-to-top order
            let children: Vec<Layer> = self
                .layers
                .iter()
                .filter(|l| l.parent_group == Some(old_gid))
                .cloned()
                .collect();

            // Place the duplicated group (children + group header) cleanly right above the original group!
            let mut insert_idx = self.active_layer + 1;
            for mut ch in children {
                let cid = self.next_id;
                self.next_id += 1;
                ch.id = cid;
                ch.parent_group = Some(new_gid);
                ch.layer_rev = 1;
                self.layers.insert(insert_idx, ch);
                insert_idx += 1;
            }
            let mut new_grp = src;
            new_grp.id = new_gid;
            new_grp.name = format!("{} Copy", new_grp.name);
            new_grp.layer_rev = 1;
            self.layers.insert(insert_idx, new_grp);
            self.select_single(insert_idx);
            self.editing_mask = false;
            self.bump_all_layer_revs();
            return Some(insert_idx);
        }
        let id = self.next_id;
        self.next_id += 1;
        let insert_idx = self.active_layer + 1;
        self.layers.insert(insert_idx, Layer { id, name: format!("{} Copy", src.name), layer_rev: 1, ..src });
        self.select_single(insert_idx);
        self.bump_revision();
        Some(insert_idx)
    }

    /// Allocates a fresh unique Layer ID (used by `.kra` loader when restoring full layer trees).
    pub fn alloc_layer_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn delete_active_layer(&mut self) -> bool {
        self.delete_selected_layers()
    }

    /// Moves the active layer (or Group folder) up one visual step in the Layers stack!
    /// - Top-level layers & Groups swap cleanly past the next top-level sibling (skipping hidden group children).
    /// - Group children move up inside their group; at the top of the group, they pop out right above the group!
    pub fn move_active_up(&mut self) -> bool {
        let cur = self.active_layer;
        if cur >= self.layers.len() {
            return false;
        }
        let cur_parent = self.layers[cur].parent_group;
        if let Some(next_sib) = ((cur + 1)..self.layers.len()).find(|&i| self.layers[i].parent_group == cur_parent) {
            self.layers.swap(cur, next_sib);
            self.select_single(next_sib);
            self.bump_revision();
            return true;
        }
        // If this is the top child inside a group, pop it cleanly out right above its parent group!
        if let Some(gid) = cur_parent {
            if let Some(g_idx) = self.layers.iter().position(|l| l.id == gid && l.is_group) {
                let mut moving = self.layers.remove(cur);
                moving.parent_group = None;
                let g_after = if cur < g_idx { g_idx - 1 } else { g_idx };
                let insert_pos = (g_after + 1).min(self.layers.len());
                self.layers.insert(insert_pos, moving);
                self.select_single(insert_pos);
                self.bump_revision();
                return true;
            }
        }
        false
    }

    /// Moves the active layer (or Group folder) down one visual step in the Layers stack!
    /// - Top-level layers & Groups swap cleanly past the previous top-level sibling.
    /// - Group children move down inside their group; at the bottom of the group, they pop out right below the group!
    pub fn move_active_down(&mut self) -> bool {
        let cur = self.active_layer;
        if cur >= self.layers.len() {
            return false;
        }
        let cur_parent = self.layers[cur].parent_group;
        if let Some(prev_sib) = (0..cur).rev().find(|&i| self.layers[i].parent_group == cur_parent) {
            self.layers.swap(cur, prev_sib);
            self.select_single(prev_sib);
            self.bump_revision();
            return true;
        }
        // If this is the bottom child inside a group, pop it cleanly out right below its parent group!
        if let Some(gid) = cur_parent {
            if let Some(g_idx) = self.layers.iter().position(|l| l.id == gid && l.is_group) {
                let mut moving = self.layers.remove(cur);
                moving.parent_group = None;
                let g_after = if cur < g_idx { g_idx - 1 } else { g_idx };
                self.layers.insert(g_after, moving);
                self.select_single(g_after);
                self.bump_revision();
                return true;
            }
        }
        false
    }

    /// Reorders `from_idx` via drag-and-drop relative to `target_idx`.
    /// - `into_group = Some(gid)`: drops `from_idx` inside group `gid` (as its topmost child).
    /// - Otherwise drops `from_idx` above (`place_above == true`) or below (`place_above == false`) `target_idx`.
    pub fn reorder_layer(
        &mut self,
        from_idx: usize,
        target_idx: usize,
        place_above: bool,
        into_group: Option<u64>,
    ) -> bool {
        if from_idx >= self.layers.len() || target_idx >= self.layers.len() || from_idx == target_idx {
            return false;
        }
        let moving_is_group = self.layers[from_idx].is_group;
        let moving_id = self.layers[from_idx].id;

        // Groups stay top-level (cannot drop a group inside itself or inside another group)
        let (eff_target, eff_into_group) = if moving_is_group {
            let mut t = target_idx;
            if let Some(pg) = self.layers[t].parent_group {
                if pg == moving_id {
                    return false; // Cannot drop a group onto its own child!
                }
                if let Some(gi) = self.layers.iter().position(|l| l.id == pg && l.is_group) {
                    t = gi;
                }
            }
            if t == from_idx {
                return false;
            }
            (t, None)
        } else {
            (target_idx, into_group)
        };

        let mut moving = self.layers.remove(from_idx);
        let t_after = if from_idx < eff_target { eff_target - 1 } else { eff_target };

        let insert_pos = if let Some(gid) = eff_into_group {
            moving.parent_group = Some(gid);
            // Insert above any existing children of this group (so it appears as top child inside group)
            self.layers
                .iter()
                .enumerate()
                .filter(|(_, l)| l.parent_group == Some(gid))
                .map(|(i, _)| i + 1)
                .max()
                .unwrap_or(t_after)
                .min(self.layers.len())
        } else {
            let target_parent = if moving.is_group {
                None
            } else {
                self.layers[t_after].parent_group
            };
            moving.parent_group = target_parent;
            if place_above {
                (t_after + 1).min(self.layers.len())
            } else {
                t_after
            }
        };

        self.layers.insert(insert_pos, moving);
        self.select_single(insert_pos);
        self.editing_mask = false;
        self.bump_revision();
        true
    }

    pub fn merge_active_down(&mut self) -> bool {
        let cur = self.active_layer;
        if cur >= self.layers.len() {
            return false;
        }
        if self.layers[cur].is_group {
            return self.merge_group(cur);
        }
        let cur_parent = self.layers[cur].parent_group;
        let Some(below_idx) = (0..cur).rev().find(|&i| self.layers[i].parent_group == cur_parent) else {
            return false;
        };

        // If the layer immediately below is a Group, merge both the Group and the active layer cleanly!
        if self.layers[below_idx].is_group {
            self.selected_layers = vec![below_idx, cur];
            return self.merge_selected_or_down();
        }

        let mut top = self.layers.remove(cur);
        top.parent_group = None;
        let mut below = self.layers[below_idx].clone();
        below.parent_group = None;
        let temp = Document {
            title: String::new(),
            width: self.width,
            height: self.height,
            depth: self.depth,
            gamma: self.gamma,
            gamut: ColorGamut::Srgb,
            soft_proof_cmyk: false,
            gamut_warning: false,
            layers: vec![below, top],
            active_layer: 1,
            selected_layers: vec![1],
            selection: None,
            editing_mask: false,
            isolated_layer: None,
            guides_h: Vec::new(),
            guides_v: Vec::new(),
            metadata: crate::exif::ImageMetadata::default(),
            revision: 0,
            next_id: 1,
        };
        let merged = temp.composite();
        self.layers[below_idx].kind = LayerKind::Paint;
        self.layers[below_idx].pixels = merged;
        self.layers[below_idx].mask = None;
        self.layers[below_idx].opacity = 1.0;
        self.layers[below_idx].blend = BlendMode::Normal;
        self.select_single(below_idx);
        self.editing_mask = false;
        self.bump_revision();
        true
    }

    /// Crop the entire document (all Paint layers, Transparency Masks, and active Selection) cleanly in 8/16/32-bit!
    pub fn crop(&mut self, x: u32, y: u32, w: u32, h: u32) -> bool {
        if self.width == 0 || self.height == 0 {
            return false;
        }
        let cx = x.min(self.width.saturating_sub(1));
        let cy = y.min(self.height.saturating_sub(1));
        let cw = w.max(8).min(self.width - cx);
        let ch = h.max(8).min(self.height - cy);
        if cw == self.width && ch == self.height && cx == 0 && cy == 0 {
            return false;
        }
        let old_w = self.width as f32;
        let old_h = self.height as f32;
        for l in &mut self.layers {
            if l.has_raster_pixels() {
                l.pixels = l.pixels.crop_rect(cx, cy, cw, ch);
            } else if let LayerKind::Fill(FillSpec::Gradient { ref mut start, ref mut end, .. }) = l.kind {
                // Re-map normalized gradient endpoints to preserve visual position after crop!
                start[0] = (start[0] * old_w - cx as f32) / cw as f32;
                start[1] = (start[1] * old_h - cy as f32) / ch as f32;
                end[0] = (end[0] * old_w - cx as f32) / cw as f32;
                end[1] = (end[1] * old_h - cy as f32) / ch as f32;
            }
            if let Some(ref mut m) = l.mask {
                *m = m.crop_rect(cx, cy, cw, ch);
            }
        }
        if let Some(ref mut sel) = self.selection {
            *sel = sel.crop_rect(cx, cy, cw, ch);
        }
        self.width = cw;
        self.height = ch;
        self.bump_all_layer_revs();
        true
    }

    // -------------------------------------------------------------------------
    // Classic Selection Operations (Marquee Rect/Ellipse, Lasso, Magic Wand, Feather, Invert, Mask)
    // -------------------------------------------------------------------------

    #[inline]
    pub fn selection_weight(&self, x: usize, y: usize) -> f32 {
        match self.selection.as_ref() {
            Some(sel) if sel.enabled && sel.width == self.width && sel.height == self.height => {
                sel.data[y * self.width as usize + x] as f32 / 255.0
            }
            _ => 1.0,
        }
    }

    fn apply_selection_mask(&mut self, new_mask: Vec<u8>, op: SelectionOp) {
        let n = (self.width as usize) * (self.height as usize);
        let data = match (op, self.selection.as_ref().filter(|s| s.data.len() == n)) {
            (SelectionOp::Replace, _) | (_, None) => new_mask,
            (SelectionOp::Add, Some(cur)) => cur
                .data
                .iter()
                .zip(new_mask.iter())
                .map(|(&a, &b)| a.max(b))
                .collect(),
            (SelectionOp::Subtract, Some(cur)) => cur
                .data
                .iter()
                .zip(new_mask.iter())
                .map(|(&a, &b)| a.saturating_sub(b))
                .collect(),
        };
        if data.iter().any(|&v| v > 0) {
            self.selection = Some(LayerMask {
                width: self.width,
                height: self.height,
                data,
                enabled: true,
            });
        } else {
            self.selection = None;
        }
    }

    pub fn set_selection_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, op: SelectionOp) {
        let (w, h) = (self.width as usize, self.height as usize);
        let lx = x0.min(x1).floor().clamp(0.0, w as f32) as usize;
        let rx = x0.max(x1).ceil().clamp(0.0, w as f32) as usize;
        let ty = y0.min(y1).floor().clamp(0.0, h as f32) as usize;
        let by = y0.max(y1).ceil().clamp(0.0, h as f32) as usize;
        let mut mask = vec![0u8; w * h];
        for y in ty..by {
            for x in lx..rx {
                mask[y * w + x] = 255;
            }
        }
        self.apply_selection_mask(mask, op);
    }

    pub fn set_selection_ellipse(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, op: SelectionOp) {
        let (w, h) = (self.width as usize, self.height as usize);
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let rx = ((x1 - x0).abs() * 0.5).max(0.5);
        let ry = ((y1 - y0).abs() * 0.5).max(0.5);
        let lx = (cx - rx - 1.0).floor().clamp(0.0, w as f32) as usize;
        let ux = (cx + rx + 1.0).ceil().clamp(0.0, w as f32) as usize;
        let ly = (cy - ry - 1.0).floor().clamp(0.0, h as f32) as usize;
        let uy = (cy + ry + 1.0).ceil().clamp(0.0, h as f32) as usize;
        let mut mask = vec![0u8; w * h];
        for y in ly..uy {
            let dy = (y as f32 + 0.5 - cy) / ry;
            let dy2 = dy * dy;
            if dy2 > 1.05 { continue; }
            for x in lx..ux {
                let dx = (x as f32 + 0.5 - cx) / rx;
                let d2 = dx * dx + dy2;
                if d2 <= 1.0 {
                    mask[y * w + x] = 255;
                }
            }
        }
        self.apply_selection_mask(mask, op);
    }

    pub fn set_selection_polygon(&mut self, pts: &[[f32; 2]], op: SelectionOp) {
        if pts.len() < 3 {
            return;
        }
        let (w, h) = (self.width as usize, self.height as usize);
        let mut min_y = h as f32;
        let mut max_y = 0.0f32;
        for p in pts {
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        let y0 = min_y.floor().clamp(0.0, h as f32) as usize;
        let y1 = max_y.ceil().clamp(0.0, h as f32) as usize;
        let mut mask = vec![0u8; w * h];
        let n = pts.len();
        let mut nodes = Vec::with_capacity(16);
        for y in y0..y1 {
            let yf = y as f32 + 0.5;
            nodes.clear();
            let mut j = n - 1;
            for i in 0..n {
                let (yi, yj) = (pts[i][1], pts[j][1]);
                if (yi < yf && yj >= yf) || (yj < yf && yi >= yf) {
                    let xi = pts[i][0] + (yf - yi) / (yj - yi) * (pts[j][0] - pts[i][0]);
                    nodes.push(xi);
                }
                j = i;
            }
            nodes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in nodes.chunks_exact(2) {
                let lx = pair[0].floor().clamp(0.0, w as f32) as usize;
                let rx = pair[1].ceil().clamp(0.0, w as f32) as usize;
                for x in lx..rx {
                    mask[y * w + x] = 255;
                }
            }
        }
        self.apply_selection_mask(mask, op);
    }

    pub fn set_selection_magic_wand(
        &mut self,
        seed_x: f32,
        seed_y: f32,
        tolerance: f32,
        contiguous: bool,
        op: SelectionOp,
    ) {
        let (w, h) = (self.width as usize, self.height as usize);
        let sx = seed_x.floor() as isize;
        let sy = seed_y.floor() as isize;
        if sx < 0 || sy < 0 || sx as usize >= w || sy as usize >= h {
            return;
        }
        let comp = self.composite();
        let si = (sy as usize * w + sx as usize) * 4;
        let sr = comp.data[si] as i32;
        let sg = comp.data[si + 1] as i32;
        let sb = comp.data[si + 2] as i32;
        let tol = (tolerance.clamp(1.0, 255.0) as i32).pow(2) * 3;
        let matches = |idx: usize| {
            let p = idx * 4;
            let dr = comp.data[p] as i32 - sr;
            let dg = comp.data[p + 1] as i32 - sg;
            let db = comp.data[p + 2] as i32 - sb;
            dr * dr + dg * dg + db * db <= tol
        };

        let mut mask = vec![0u8; w * h];
        if contiguous {
            let mut visited = vec![false; w * h];
            let mut q = VecDeque::with_capacity(4096);
            let start = sy as usize * w + sx as usize;
            visited[start] = true;
            mask[start] = 255;
            q.push_back((sx as usize, sy as usize));
            while let Some((x, y)) = q.pop_front() {
                let neighbors = [
                    (x.wrapping_sub(1), y, x > 0),
                    (x + 1, y, x + 1 < w),
                    (x, y.wrapping_sub(1), y > 0),
                    (x, y + 1, y + 1 < h),
                ];
                for (nx, ny, ok) in neighbors {
                    if !ok { continue; }
                    let ni = ny * w + nx;
                    if !visited[ni] && matches(ni) {
                        visited[ni] = true;
                        mask[ni] = 255;
                        q.push_back((nx, ny));
                    }
                }
            }
        } else {
            for i in 0..(w * h) {
                if matches(i) {
                    mask[i] = 255;
                }
            }
        }
        self.apply_selection_mask(mask, op);
    }

    pub fn feather_selection(&mut self, radius: usize) {
        let Some(ref mut sel) = self.selection else { return };
        if radius == 0 { return; }
        let f = sel.to_f32();
        let b1 = box_blur_1ch(&f, sel.width as usize, sel.height as usize, radius);
        let b2 = box_blur_1ch(&b1, sel.width as usize, sel.height as usize, radius);
        for (dst, &v) in sel.data.iter_mut().zip(b2.iter()) {
            *dst = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }

    pub fn invert_selection(&mut self) {
        if let Some(ref mut sel) = self.selection {
            sel.invert();
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    pub fn selection_to_active_mask(&mut self) -> bool {
        let Some(sel) = self.selection.clone() else { return false };
        let Some(l) = self.active_layer_mut() else { return false };
        l.mask = Some(sel);
        self.editing_mask = true;
        self.bump_revision();
        true
    }

    pub fn delete_selected_pixels(&mut self) -> bool {
        let Some(sel) = self.selection.as_ref().filter(|s| s.width == self.width && s.height == self.height) else {
            return false;
        };
        let sel_data = sel.data.clone();
        let Some(l) = self.active_layer_mut() else { return false };
        if !l.is_paint() {
            return false;
        }
        for (i, &sv) in sel_data.iter().enumerate() {
            if sv == 0 { continue; }
            let keep = 1.0 - sv as f32 / 255.0;
            let p = i * 4;
            l.pixels.data[p + 3] = (l.pixels.data[p + 3] as f32 * keep + 0.5) as u8;
            if let Some(ref mut fb) = l.pixels.f32_data {
                fb[p + 3] *= keep;
            }
        }
        self.bump_revision();
        true
    }

    /// Invert active Transparency Mask (when `editing_mask` is true) OR active Paint Layer's RGB colors
    /// (`Ctrl+I`, exact Krita behavior!). Respects any active Selection smoothly and preserves alpha + 16/32-bit float!
    pub fn invert_active(&mut self) -> Option<&'static str> {
        let sel_opt = self
            .selection
            .as_ref()
            .filter(|s| s.width == self.width && s.height == self.height)
            .map(|s| s.data.clone());

        if self.editing_mask {
            if let Some(m) = self.active_layer_mut().and_then(|l| l.mask.as_mut()) {
                if let Some(ref sel) = sel_opt {
                    for (px, &sv) in m.data.iter_mut().zip(sel.iter()) {
                        if sv == 0 {
                            continue;
                        }
                        let w = sv as f32 / 255.0;
                        let orig = *px as f32;
                        let inv = 255.0 - orig;
                        *px = (orig * (1.0 - w) + inv * w + 0.5).clamp(0.0, 255.0) as u8;
                    }
                } else {
                    m.invert();
                }
                self.bump_revision();
                return Some("Inverted Transparency Mask");
            }
        }

        let Some(l) = self.active_layer_mut() else {
            return None;
        };
        if !l.is_paint() {
            if let Some(ref mut m) = l.mask {
                if let Some(ref sel) = sel_opt {
                    for (px, &sv) in m.data.iter_mut().zip(sel.iter()) {
                        if sv == 0 { continue; }
                        let w = sv as f32 / 255.0;
                        let orig = *px as f32;
                        *px = (orig * (1.0 - w) + (255.0 - orig) * w + 0.5).clamp(0.0, 255.0) as u8;
                    }
                } else {
                    m.invert();
                }
                self.bump_revision();
                return Some("Inverted Transparency Mask");
            }
            return None;
        }

        if let Some(ref mut fb) = l.pixels.f32_data {
            let ub = &mut l.pixels.data;
            let n_px = ub.len() / 4;
            for i in 0..n_px {
                let w = sel_opt.as_ref().map_or(1.0, |s| s[i] as f32 / 255.0);
                if w <= 0.0 {
                    continue;
                }
                let p = i * 4;
                for c in 0..3 {
                    let orig = fb[p + c];
                    let inv = (1.0 - orig).clamp(0.0, 1.0);
                    let v = orig * (1.0 - w) + inv * w;
                    fb[p + c] = v;
                    ub[p + c] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
            }
        } else {
            let ub = &mut l.pixels.data;
            let n_px = ub.len() / 4;
            for i in 0..n_px {
                let w = sel_opt.as_ref().map_or(1.0, |s| s[i] as f32 / 255.0);
                if w <= 0.0 {
                    continue;
                }
                let p = i * 4;
                for c in 0..3 {
                    let orig = ub[p + c] as f32;
                    let inv = 255.0 - orig;
                    ub[p + c] = (orig * (1.0 - w) + inv * w + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
        self.bump_revision();
        Some("Inverted Layer Colors")
    }

    /// Invert the active layer's Transparency Mask directly (regardless of whether `editing_mask` is active).
    pub fn invert_active_mask(&mut self) -> bool {
        if let Some(m) = self.active_layer_mut().and_then(|l| l.mask.as_mut()) {
            m.invert();
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn replace_with_canvas(&mut self, name: impl Into<String>, img: RgbaImage) {
        self.width = img.width;
        self.height = img.height;
        self.layers.clear();
        self.active_layer = 0;
        self.selected_layers.clear();
        self.selection = None;
        self.editing_mask = false;
        self.add_layer(name, img);
    }

    pub fn resize_document(&mut self, new_w: u32, new_h: u32) {
        self.resize_document_with_filter(new_w, new_h, ResizeFilter::Lanczos3);
    }

    pub fn resize_document_with_filter(&mut self, new_w: u32, new_h: u32, filter: ResizeFilter) {
        let nw = new_w.clamp(16, 16384);
        let nh = new_h.clamp(16, 16384);
        self.width = nw;
        self.height = nh;
        for l in &mut self.layers {
            if l.has_raster_pixels() {
                l.pixels = l.pixels.resize_with_filter(nw, nh, filter);
            }
            if let Some(ref mut m) = l.mask {
                *m = m.resize_with_filter(nw, nh, filter);
            }
        }
        if let Some(ref mut sel) = self.selection {
            *sel = sel.resize_with_filter(nw, nh, filter);
        }
        self.bump_all_layer_revs();
    }

    /// Change Canvas Size (`new_w × new_h`) without scaling pixels!
    /// Repositions all Paint Layers, Transparency Masks, Gradient Fill Layers & Selection using the 9-point `anchor`.
    /// Newly exposed area is filled with `fill_rgba` on the bottom paint layer (and transparent on upper retouch layers).
    pub fn resize_canvas(&mut self, new_w: u32, new_h: u32, anchor: CanvasAnchor, fill_rgba: [u8; 4]) -> bool {
        let nw = new_w.clamp(16, 16384);
        let nh = new_h.clamp(16, 16384);
        if nw == self.width && nh == self.height {
            return false;
        }
        let (ox, oy) = anchor.offset(self.width, self.height, nw, nh);
        let old_w = self.width as f32;
        let old_h = self.height as f32;
        let bottom_paint_idx = self.layers.iter().position(|l| l.has_raster_pixels());

        for (idx, l) in self.layers.iter_mut().enumerate() {
            if l.has_raster_pixels() {
                let layer_fill = if Some(idx) == bottom_paint_idx { fill_rgba } else { [0, 0, 0, 0] };
                l.pixels = l.pixels.resize_canvas(nw, nh, ox, oy, layer_fill);
            } else if let LayerKind::Fill(FillSpec::Gradient { ref mut start, ref mut end, .. }) = l.kind {
                start[0] = (start[0] * old_w + ox as f32) / nw as f32;
                start[1] = (start[1] * old_h + oy as f32) / nh as f32;
                end[0] = (end[0] * old_w + ox as f32) / nw as f32;
                end[1] = (end[1] * old_h + oy as f32) / nh as f32;
            }
            if let Some(ref mut m) = l.mask {
                *m = m.resize_canvas(nw, nh, ox, oy, 255);
            }
        }
        if let Some(ref mut sel) = self.selection {
            *sel = sel.resize_canvas(nw, nh, ox, oy, 0);
        }
        self.width = nw;
        self.height = nh;
        self.bump_all_layer_revs();
        true
    }

    pub fn mirror_horizontal(&mut self) {
        for l in &mut self.layers {
            if l.has_raster_pixels() {
                l.pixels = l.pixels.mirror_horizontal();
            }
            if let Some(ref mut m) = l.mask {
                *m = m.mirror_horizontal();
            }
        }
        if let Some(ref mut sel) = self.selection {
            *sel = sel.mirror_horizontal();
        }
        self.bump_all_layer_revs();
    }

    pub fn mirror_vertical(&mut self) {
        for l in &mut self.layers {
            if l.has_raster_pixels() {
                l.pixels = l.pixels.mirror_vertical();
            }
            if let Some(ref mut m) = l.mask {
                *m = m.mirror_vertical();
            }
        }
        if let Some(ref mut sel) = self.selection {
            *sel = sel.mirror_vertical();
        }
        self.bump_all_layer_revs();
    }

    pub fn rotate_90_cw(&mut self) {
        std::mem::swap(&mut self.width, &mut self.height);
        for l in &mut self.layers {
            if l.has_raster_pixels() {
                l.pixels = l.pixels.rotate_90_cw();
            }
            if let Some(ref mut m) = l.mask {
                *m = m.rotate_90_cw();
            }
        }
        if let Some(ref mut sel) = self.selection {
            *sel = sel.rotate_90_cw();
        }
        self.bump_all_layer_revs();
    }

    pub fn rotate_90_ccw(&mut self) {
        std::mem::swap(&mut self.width, &mut self.height);
        for l in &mut self.layers {
            if l.has_raster_pixels() {
                l.pixels = l.pixels.rotate_90_ccw();
            }
            if let Some(ref mut m) = l.mask {
                *m = m.rotate_90_ccw();
            }
        }
        if let Some(ref mut sel) = self.selection {
            *sel = sel.rotate_90_ccw();
        }
        self.bump_all_layer_revs();
    }

    pub fn rotate_180(&mut self) {
        for l in &mut self.layers {
            if l.has_raster_pixels() {
                l.pixels = l.pixels.rotate_180();
            }
            if let Some(ref mut m) = l.mask {
                *m = m.rotate_180();
            }
        }
        if let Some(ref mut sel) = self.selection {
            *sel = sel.rotate_180();
        }
        self.bump_all_layer_revs();
    }

    pub fn active_layer_ref(&self) -> Option<&Layer> {
        self.layers.get(self.active_layer)
    }

    pub fn active_layer_mut(&mut self) -> Option<&mut Layer> {
        self.layers.get_mut(self.active_layer)
    }

    pub fn active_mask_f32(&self) -> Option<Vec<f32>> {
        self.active_layer_ref()
            .and_then(|l| l.mask.as_ref())
            .filter(|m| m.enabled && m.width == self.width && m.height == self.height)
            .map(|m| m.to_f32())
    }

    /// Composite all visible layers, Groups, Adjustment & Fill Layers in full 32-bit float precision!
    pub fn composite(&self) -> RgbaImage {
        self.composite_with_active_override(None)
    }

    /// Builds a fast lightweight 8-bit downscaled proxy of the document (`max_side` px) for
    /// 120 FPS interactive Filter Layer / Opacity slider scrubbing on 28MP+ photos (even on Intel i3!).
    /// Automatically scales spatial filter radii (`GaussianBlur`, `LensBlur`) so previews match full-res 1:1!
    pub fn build_fast_proxy(&self, max_side: u32) -> (Document, f32) {
        let max_d = self.width.max(self.height).max(1);
        let scale = if max_d > max_side {
            max_side as f32 / max_d as f32
        } else {
            1.0
        };
        let pw = ((self.width as f32 * scale).round() as u32).clamp(16, self.width.max(16));
        let ph = ((self.height as f32 * scale).round() as u32).clamp(16, self.height.max(16));
        let layers = self
            .layers
            .iter()
            .map(|l| {
                let pixels = if l.has_raster_pixels() {
                    let mut p = l.pixels.resize_bilinear(pw, ph);
                    p.f32_data = None;
                    p
                } else {
                    RgbaImage::new_transparent(1, 1)
                };
                let mask = l.mask.as_ref().map(|m| m.resize_bilinear(pw, ph));
                let kind = match &l.kind {
                    LayerKind::Adjustment(spec) => LayerKind::Adjustment(spec.scaled_for_proxy(scale)),
                    other => other.clone(),
                };
                Layer {
                    id: l.id,
                    name: l.name.clone(),
                    kind,
                    pixels,
                    mask,
                    visible: l.visible,
                    opacity: l.opacity,
                    blend: l.blend,
                    is_group: l.is_group,
                    parent_group: l.parent_group,
                    collapsed: l.collapsed,
                    layer_rev: l.layer_rev,
                }
            })
            .collect();
        let doc = Document {
            title: self.title.clone(),
            width: pw,
            height: ph,
            depth: ColorDepth::U8,
            gamma: self.gamma,
            gamut: self.gamut,
            soft_proof_cmyk: self.soft_proof_cmyk,
            gamut_warning: self.gamut_warning,
            layers,
            active_layer: self.active_layer,
            selected_layers: self.selected_layers.clone(),
            selection: self.selection.as_ref().map(|s| s.resize_bilinear(pw, ph)),
            editing_mask: self.editing_mask,
            isolated_layer: self.isolated_layer,
            guides_h: Vec::new(),
            guides_v: Vec::new(),
            metadata: crate::exif::ImageMetadata::default(),
            revision: self.revision,
            next_id: self.next_id,
        };
        (doc, scale)
    }

    /// Builds a razor-sharp native-resolution viewport slice covering ONLY `[x0..x1, y0..y1]`
    /// rendered into `out_w × out_h` pixels (1:1 full document resolution when zoomed in, exact
    /// monitor resolution when zoomed out!). Used by Real-Time Liquify so editing stays 100% crisp
    /// AND >120 FPS on 28MP–45MP portraits even with Adjustment Layers, Groups & Masks!
    pub fn build_viewport_slice(
        &self,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        out_w: u32,
        out_h: u32,
        skip_active_pixels: bool,
    ) -> Document {
        let x0 = x0.min(self.width.saturating_sub(1));
        let y0 = y0.min(self.height.saturating_sub(1));
        let rw = x1.saturating_sub(x0).max(1).min(self.width - x0);
        let rh = y1.saturating_sub(y0).max(1).min(self.height - y0);
        let ow = out_w.max(1);
        let oh = out_h.max(1);
        let scale = (ow as f32 / rw as f32).min(oh as f32 / rh as f32);
        let old_w = self.width.max(1) as f32;
        let old_h = self.height.max(1) as f32;

        let crop_scale_rgba = |src: &RgbaImage| -> RgbaImage {
            let sw = src.width as usize;
            let sh = src.height as usize;
            let dw = ow as usize;
            let dh = oh as usize;
            if sw == 0 || sh == 0 {
                return RgbaImage::new_transparent(ow, oh);
            }
            let mut out = vec![0u8; dw * dh * 4];
            let step_x = rw as f32 / dw as f32;
            let step_y = rh as f32 / dh as f32;
            let exact_1to1 = rw == ow && rh == oh;
            out.par_chunks_mut(dw * 4).enumerate().for_each(|(oy, row)| {
                if exact_1to1 {
                    let sy = (y0 as usize + oy).min(sh - 1);
                    let sx0 = (x0 as usize).min(sw - 1);
                    let copy_w = dw.min(sw - sx0);
                    let s = (sy * sw + sx0) * 4;
                    row[..copy_w * 4].copy_from_slice(&src.data[s..s + copy_w * 4]);
                } else {
                    let sy_f = (y0 as f32 + (oy as f32 + 0.5) * step_y - 0.5).clamp(0.0, (sh - 1) as f32);
                    let sy0 = sy_f.floor() as usize;
                    let sy1 = (sy0 + 1).min(sh - 1);
                    let fy = sy_f - sy0 as f32;
                    for ox in 0..dw {
                        let sx_f = (x0 as f32 + (ox as f32 + 0.5) * step_x - 0.5).clamp(0.0, (sw - 1) as f32);
                        let sx0 = sx_f.floor() as usize;
                        let sx1 = (sx0 + 1).min(sw - 1);
                        let fx = sx_f - sx0 as f32;
                        let i00 = (sy0 * sw + sx0) * 4;
                        let i10 = (sy0 * sw + sx1) * 4;
                        let i01 = (sy1 * sw + sx0) * 4;
                        let i11 = (sy1 * sw + sx1) * 4;
                        let p = ox * 4;
                        for c in 0..4 {
                            let top = src.data[i00 + c] as f32 * (1.0 - fx) + src.data[i10 + c] as f32 * fx;
                            let bot = src.data[i01 + c] as f32 * (1.0 - fx) + src.data[i11 + c] as f32 * fx;
                            row[p + c] = (top * (1.0 - fy) + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            });
            RgbaImage { width: ow, height: oh, data: out, f32_data: None }
        };

        let crop_scale_mask = |m: &LayerMask| -> LayerMask {
            let sw = m.width as usize;
            let sh = m.height as usize;
            let dw = ow as usize;
            let dh = oh as usize;
            if sw == 0 || sh == 0 {
                return LayerMask::reveal_all(ow, oh);
            }
            let mut out = vec![255u8; dw * dh];
            let step_x = rw as f32 / dw as f32;
            let step_y = rh as f32 / dh as f32;
            let exact_1to1 = rw == ow && rh == oh;
            out.par_chunks_mut(dw).enumerate().for_each(|(oy, row)| {
                if exact_1to1 {
                    let sy = (y0 as usize + oy).min(sh - 1);
                    let sx0 = (x0 as usize).min(sw - 1);
                    let copy_w = dw.min(sw - sx0);
                    let s = sy * sw + sx0;
                    row[..copy_w].copy_from_slice(&m.data[s..s + copy_w]);
                } else {
                    let sy_f = (y0 as f32 + (oy as f32 + 0.5) * step_y - 0.5).clamp(0.0, (sh - 1) as f32);
                    let sy0 = sy_f.floor() as usize;
                    let sy1 = (sy0 + 1).min(sh - 1);
                    let fy = sy_f - sy0 as f32;
                    for ox in 0..dw {
                        let sx_f = (x0 as f32 + (ox as f32 + 0.5) * step_x - 0.5).clamp(0.0, (sw - 1) as f32);
                        let sx0 = sx_f.floor() as usize;
                        let sx1 = (sx0 + 1).min(sw - 1);
                        let fx = sx_f - sx0 as f32;
                        let top = m.data[sy0 * sw + sx0] as f32 * (1.0 - fx) + m.data[sy0 * sw + sx1] as f32 * fx;
                        let bot = m.data[sy1 * sw + sx0] as f32 * (1.0 - fx) + m.data[sy1 * sw + sx1] as f32 * fx;
                        row[ox] = (top * (1.0 - fy) + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
                    }
                }
            });
            LayerMask { width: ow, height: oh, data: out, enabled: m.enabled }
        };

        let layers = self
            .layers
            .iter()
            .enumerate()
            .map(|(li, l)| {
                let pixels = if l.has_raster_pixels() && !(skip_active_pixels && li == self.active_layer) {
                    crop_scale_rgba(&l.pixels)
                } else {
                    RgbaImage::new_transparent(1, 1)
                };
                let mask = if skip_active_pixels && li == self.active_layer {
                    None
                } else {
                    l.mask.as_ref().map(&crop_scale_mask)
                };
                let kind = match &l.kind {
                    LayerKind::Adjustment(spec) => LayerKind::Adjustment(spec.scaled_for_proxy(scale)),
                    LayerKind::Fill(FillSpec::Gradient {
                        kind,
                        start,
                        end,
                        color_a,
                        color_b,
                        transparent_b,
                    }) => LayerKind::Fill(FillSpec::Gradient {
                        kind: *kind,
                        start: [
                            (start[0] * old_w - x0 as f32) / rw as f32,
                            (start[1] * old_h - y0 as f32) / rh as f32,
                        ],
                        end: [
                            (end[0] * old_w - x0 as f32) / rw as f32,
                            (end[1] * old_h - y0 as f32) / rh as f32,
                        ],
                        color_a: *color_a,
                        color_b: *color_b,
                        transparent_b: *transparent_b,
                    }),
                    other => other.clone(),
                };
                Layer {
                    id: l.id,
                    name: l.name.clone(),
                    kind,
                    pixels,
                    mask,
                    visible: l.visible,
                    opacity: l.opacity,
                    blend: l.blend,
                    is_group: l.is_group,
                    parent_group: l.parent_group,
                    collapsed: l.collapsed,
                    layer_rev: l.layer_rev,
                }
            })
            .collect();

        Document {
            title: self.title.clone(),
            width: ow,
            height: oh,
            depth: ColorDepth::U8,
            gamma: self.gamma,
            gamut: self.gamut,
            soft_proof_cmyk: self.soft_proof_cmyk,
            gamut_warning: self.gamut_warning,
            layers,
            active_layer: self.active_layer,
            selected_layers: self.selected_layers.clone(),
            selection: None,
            editing_mask: false,
            isolated_layer: self.isolated_layer,
            guides_h: Vec::new(),
            guides_v: Vec::new(),
            metadata: crate::exif::ImageMetadata::default(),
            revision: self.revision,
            next_id: self.next_id,
        }
    }

    /// Fast incremental proxy sync from `full` onto an existing cached proxy!
    /// - Metadata / filter / opacity / blend changes: O(num_layers), ZERO pixel copies!
    /// - Single-layer / mask paint edits: re-resizes ONLY that single changed layer or mask
    ///   instead of rebuilding all 15+ layers from full 33MP+ resolution!
    /// Returns `false` only if layer structure or document dimensions changed.
    pub fn sync_proxy_metadata_from(&mut self, full: &Document, scale: f32) -> bool {
        if self.layers.len() != full.layers.len() {
            return false;
        }
        let pw = self.width;
        let ph = self.height;
        if pw == 0 || ph == 0 {
            return false;
        }
        for (pl, fl) in self.layers.iter_mut().zip(full.layers.iter()) {
            if pl.id != fl.id
                || pl.is_group != fl.is_group
                || pl.parent_group != fl.parent_group
            {
                return false;
            }
            if fl.has_raster_pixels() && pl.layer_rev != fl.layer_rev {
                let mut p = fl.pixels.resize_bilinear(pw, ph);
                p.f32_data = None;
                pl.pixels = p;
            }
            if pl.mask.is_some() != fl.mask.is_some()
                || (fl.mask.is_some() && pl.layer_rev != fl.layer_rev)
            {
                pl.mask = fl.mask.as_ref().map(|m| m.resize_bilinear(pw, ph));
            }
            pl.layer_rev = fl.layer_rev;
            pl.visible = fl.visible;
            pl.opacity = fl.opacity;
            pl.blend = fl.blend;
            pl.kind = match &fl.kind {
                LayerKind::Adjustment(spec) => LayerKind::Adjustment(spec.scaled_for_proxy(scale)),
                other => other.clone(),
            };
        }
        self.gamma = full.gamma;
        self.gamut = full.gamut;
        self.soft_proof_cmyk = full.soft_proof_cmyk;
        self.gamut_warning = full.gamut_warning;
        self.active_layer = full.active_layer;
        self.isolated_layer = full.isolated_layer;
        true
    }

    /// Ultra-fast zero-clone dirty-rect compositing for real-time 60–120 FPS painting!
    /// Samples the average composited sRGB `[r, g, b]` (`0.0..=1.0`) in a `(2*radius+1)²` patch
    /// centered at `(cx, cy)` using all visible layers *below* `target_layer_id` (excluding that
    /// White Balance layer and any layer above it so repeated Neutral Eyedropper picks never oscillate!).
    pub fn sample_patch_rgb_below_layer(
        &self,
        target_layer_id: u64,
        cx: u32,
        cy: u32,
        radius: u32,
    ) -> Option<[f32; 3]> {
        if self.width == 0 || self.height == 0 || cx >= self.width || cy >= self.height {
            return None;
        }
        let x0 = cx.saturating_sub(radius) as usize;
        let y0 = cy.saturating_sub(radius) as usize;
        let x1 = (cx + radius + 1).min(self.width) as usize;
        let y1 = (cy + radius + 1).min(self.height) as usize;
        let rw = x1.saturating_sub(x0);
        let rh = y1.saturating_sub(y0);
        if rw == 0 || rh == 0 {
            return None;
        }
        let stop_idx = self
            .layers
            .iter()
            .position(|l| l.id == target_layer_id)
            .unwrap_or(self.layers.len());
        let linear_mode = self.gamma == GammaSpace::Linear;
        let mut sum_r = 0.0f64;
        let mut sum_g = 0.0f64;
        let mut sum_b = 0.0f64;
        let mut count = 0.0f64;

        let mut acc_r = vec![0.0f32; rw];
        let mut acc_g = vec![0.0f32; rw];
        let mut acc_b = vec![0.0f32; rw];
        let mut acc_a = vec![0.0f32; rw];
        let mut grp_r = vec![0.0f32; rw];
        let mut grp_g = vec![0.0f32; rw];
        let mut grp_b = vec![0.0f32; rw];
        let mut grp_a = vec![0.0f32; rw];

        for y in y0..y1 {
            acc_r.fill(0.0);
            acc_g.fill(0.0);
            acc_b.fill(0.0);
            acc_a.fill(0.0);
            for layer in &self.layers[..stop_idx] {
                if !layer.visible || layer.opacity <= 0.001 || layer.parent_group.is_some() {
                    continue;
                }
                if layer.is_group {
                    grp_r.fill(0.0);
                    grp_g.fill(0.0);
                    grp_b.fill(0.0);
                    grp_a.fill(0.0);
                    for child in &self.layers[..stop_idx] {
                        if child.parent_group == Some(layer.id) && child.visible && child.opacity > 0.001 {
                            composite_layer_row_range(
                                child,
                                y,
                                x0,
                                x1,
                                self.width,
                                self.height,
                                linear_mode,
                                &mut grp_r,
                                &mut grp_g,
                                &mut grp_b,
                                &mut grp_a,
                            );
                        }
                    }
                    let mask_row = layer
                        .mask
                        .as_ref()
                        .filter(|m| m.enabled && m.width == self.width && m.height == self.height)
                        .map(|m| &m.data[y * self.width as usize..(y + 1) * self.width as usize]);
                    for dx in 0..rw {
                        let a = grp_a[dx] * layer.opacity * mask_row.map_or(1.0, |mr| mr[x0 + dx] as f32 / 255.0);
                        if a <= 0.0005 {
                            continue;
                        }
                        let dst_a = acc_a[dx];
                        let out_a = a + dst_a * (1.0 - a);
                        if out_a <= 1e-6 {
                            continue;
                        }
                        let blend_w = a * dst_a;
                        let only_src = a * (1.0 - dst_a);
                        let only_dst = dst_a * (1.0 - a);
                        let (br, bg, bb) = blend_rgb(layer.blend, [acc_r[dx], acc_g[dx], acc_b[dx]], [grp_r[dx], grp_g[dx], grp_b[dx]], 0.5);
                        acc_r[dx] = (only_src * grp_r[dx] + only_dst * acc_r[dx] + blend_w * br) / out_a;
                        acc_g[dx] = (only_src * grp_g[dx] + only_dst * acc_g[dx] + blend_w * bg) / out_a;
                        acc_b[dx] = (only_src * grp_b[dx] + only_dst * acc_b[dx] + blend_w * bb) / out_a;
                        acc_a[dx] = out_a;
                    }
                } else {
                    composite_layer_row_range(
                        layer,
                        y,
                        x0,
                        x1,
                        self.width,
                        self.height,
                        linear_mode,
                        &mut acc_r,
                        &mut acc_g,
                        &mut acc_b,
                        &mut acc_a,
                    );
                }
            }
            for dx in 0..rw {
                if acc_a[dx] > 0.05 {
                    let (sr, sg, sb) = if linear_mode {
                        (linear_to_srgb(acc_r[dx]), linear_to_srgb(acc_g[dx]), linear_to_srgb(acc_b[dx]))
                    } else {
                        (acc_r[dx], acc_g[dx], acc_b[dx])
                    };
                    sum_r += sr.clamp(0.0, 1.0) as f64;
                    sum_g += sg.clamp(0.0, 1.0) as f64;
                    sum_b += sb.clamp(0.0, 1.0) as f64;
                    count += 1.0;
                }
            }
        }
        if count < 0.5 {
            return None;
        }
        Some([(sum_r / count) as f32, (sum_g / count) as f32, (sum_b / count) as f32])
    }

    /// Recomposites ONLY `[x0..x1, y0..y1]` into `dst_rgba` (sized `doc.width * doc.height * 4`)
    /// and returns a compact tightly-packed `[rw, rh]` RGBA buffer ready for GPU `set_partial` upload!
    pub fn composite_rect_into_u8(
        &self,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        dst_rgba: &mut [u8],
    ) -> Option<(u32, u32, u32, u32, Vec<u8>)> {
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 || dst_rgba.len() != w * h * 4 {
            return None;
        }
        let rx0 = x0.min(self.width) as usize;
        let ry0 = y0.min(self.height) as usize;
        let rx1 = x1.min(self.width) as usize;
        let ry1 = y1.min(self.height) as usize;
        if rx1 <= rx0 || ry1 <= ry0 {
            return None;
        }
        let rw = rx1 - rx0;
        let rh = ry1 - ry0;
        let linear_mode = self.gamma == GammaSpace::Linear;
        let gamut = self.gamut;
        let soft_proof = self.soft_proof_cmyk;
        let gamut_warn = self.gamut_warning;
        let need_cm = gamut != ColorGamut::Srgb || soft_proof || gamut_warn;

        // Check if any visible layer (top-level OR inside a visible group!) is a spatial blur/liquify filter -> pad local patch cleanly!
        let max_spatial_pad = self
            .layers
            .iter()
            .filter(|l| l.visible && l.opacity > 0.001 && l.is_spatial_filter())
            .map(|l| l.spatial_radius_px().ceil() as usize)
            .max()
            .unwrap_or(0)
            .min(96);

        let px0 = rx0.saturating_sub(max_spatial_pad);
        let py0 = ry0.saturating_sub(max_spatial_pad);
        let px1 = (rx1 + max_spatial_pad).min(w);
        let py1 = (ry1 + max_spatial_pad).min(h);
        let resolved = self.resolve_top_layers(None, Some((px0, py0, px1, py1)));
        let has_spatial = resolved.iter().any(|l| l.as_ref().is_spatial_filter());

        let mut patch = vec![0u8; rw * rh * 4];
        if has_spatial {
            let pw = px1 - px0;
            let ph = py1 - py0;
            let ox = rx0 - px0;
            let oy = ry0 - py0;
            let only_liquify_spatial = !linear_mode
                && resolved
                    .iter()
                    .filter(|r| r.as_ref().visible && r.as_ref().opacity > 0.001 && r.as_ref().is_spatial_filter())
                    .all(|r| matches!(r.as_ref().kind, LayerKind::Adjustment(AdjustmentSpec::Liquify { .. })));

            if only_liquify_spatial {
                let rgba_u8 = composite_region_liquify_u8(&resolved, px0, py0, px1, py1, self.width, self.height);
                let copy_row = |(dy, row_u8): (usize, &mut [u8])| {
                    let src_row = ((oy + dy) * pw + ox) * 4;
                    if !need_cm {
                        row_u8.copy_from_slice(&rgba_u8[src_row..src_row + rw * 4]);
                    } else {
                        for dx in 0..rw {
                            let s = src_row + dx * 4;
                            let p = dx * 4;
                            let disp = working_to_display_srgb(
                                gamut,
                                soft_proof,
                                gamut_warn,
                                [rgba_u8[s] as f32 / 255.0, rgba_u8[s + 1] as f32 / 255.0, rgba_u8[s + 2] as f32 / 255.0],
                            );
                            row_u8[p] = (disp[0].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                            row_u8[p + 1] = (disp[1].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                            row_u8[p + 2] = (disp[2].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                            row_u8[p + 3] = rgba_u8[s + 3];
                        }
                    }
                };
                if rw * rh >= 65_536 && need_cm {
                    patch.par_chunks_mut(rw * 4).enumerate().for_each(copy_row);
                } else {
                    patch.chunks_mut(rw * 4).enumerate().for_each(copy_row);
                }
            } else {
                let rgba_f32 = composite_region_spatial_f32(&resolved, px0, py0, px1, py1, self.width, self.height, linear_mode);
                let _ = ph;
                let convert_row = |(dy, row_u8): (usize, &mut [u8])| {
                    let src_row = (oy + dy) * pw;
                    for dx in 0..rw {
                        let s = (src_row + ox + dx) * 4;
                        let p = dx * 4;
                        let (mut r, mut g, mut b) = if linear_mode {
                            (linear_to_srgb(rgba_f32[s]), linear_to_srgb(rgba_f32[s + 1]), linear_to_srgb(rgba_f32[s + 2]))
                        } else {
                            (rgba_f32[s], rgba_f32[s + 1], rgba_f32[s + 2])
                        };
                        if need_cm {
                            let disp = working_to_display_srgb(gamut, soft_proof, gamut_warn, [r, g, b]);
                            r = disp[0];
                            g = disp[1];
                            b = disp[2];
                        }
                        row_u8[p] = (r.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        row_u8[p + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        row_u8[p + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        row_u8[p + 3] = (rgba_f32[s + 3].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    }
                };
                if rw * rh >= 65_536 {
                    patch.par_chunks_mut(rw * 4).enumerate().for_each(convert_row);
                } else {
                    patch.chunks_mut(rw * 4).enumerate().for_each(convert_row);
                }
            }
        } else {
            let baked: Vec<BakedAdj> = resolved.iter().map(|lr| BakedAdj::for_layer(lr.as_ref())).collect();
            let run_row = |(acc_r, acc_g, acc_b, acc_a): &mut (Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>),
                           (dy, row_u8): (usize, &mut [u8])| {
                acc_r.fill(0.0);
                acc_g.fill(0.0);
                acc_b.fill(0.0);
                acc_a.fill(0.0);
                let y = ry0 + dy;
                for (layer, b_adj) in resolved.iter().zip(baked.iter()) {
                    let (l_ref, lox, loy) = layer.as_layer_and_offset();
                    composite_layer_row_range_at(
                        l_ref,
                        lox,
                        loy,
                        y,
                        rx0,
                        rx1,
                        self.width,
                        self.height,
                        linear_mode,
                        Some(b_adj),
                        acc_r,
                        acc_g,
                        acc_b,
                        acc_a,
                    );
                }
                for dx in 0..rw {
                    let p = dx * 4;
                    let (mut r, mut g, mut b) = if linear_mode {
                        (linear_to_srgb(acc_r[dx]), linear_to_srgb(acc_g[dx]), linear_to_srgb(acc_b[dx]))
                    } else {
                        (acc_r[dx], acc_g[dx], acc_b[dx])
                    };
                    if need_cm {
                        let disp = working_to_display_srgb(gamut, soft_proof, gamut_warn, [r, g, b]);
                        r = disp[0];
                        g = disp[1];
                        b = disp[2];
                    }
                    row_u8[p] = (r.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row_u8[p + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row_u8[p + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row_u8[p + 3] = (acc_a[dx].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            };
            if rw * rh >= 65_536 {
                patch
                    .par_chunks_mut(rw * 4)
                    .enumerate()
                    .for_each_init(
                        || (vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw]),
                        run_row,
                    );
            } else {
                let mut acc = (vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw]);
                for item in patch.chunks_mut(rw * 4).enumerate() {
                    run_row(&mut acc, item);
                }
            }
        }

        // Copy compact patch into full cached_composite buffer
        for dy in 0..rh {
            let src_off = dy * rw * 4;
            let dst_off = ((ry0 + dy) * w + rx0) * 4;
            dst_rgba[dst_off..dst_off + rw * 4].copy_from_slice(&patch[src_off..src_off + rw * 4]);
        }
        Some((rx0 as u32, ry0 as u32, rw as u32, rh as u32, patch))
    }

    fn resolve_top_layers<'a>(
        &'a self,
        active_override: Option<&'a Layer>,
        sub_rect: Option<(usize, usize, usize, usize)>,
    ) -> Vec<LayerRef<'a>> {
        let active_idx = self.active_layer;
        let linear_mode = self.gamma == GammaSpace::Linear;
        let high_bit = self.depth.is_high_bit() && sub_rect.is_none();
        let mut resolved: Vec<LayerRef<'a>> = Vec::with_capacity(self.layers.len());

        // Non-destructive Isolate Layer View: render ONLY the isolated layer/group cleanly!
        if let Some(iso_id) = self.isolated_layer {
            if let Some((iso_idx, iso_layer)) = self.layers.iter().enumerate().find(|(_, l)| l.id == iso_id) {
                if !iso_layer.is_group && !iso_layer.is_adjustment() {
                    let src = if iso_idx == active_idx {
                        active_override.unwrap_or(iso_layer)
                    } else {
                        iso_layer
                    };
                    if src.visible && src.opacity > 0.001 && src.blend == BlendMode::Normal {
                        resolved.push(LayerRef::Borrowed(src));
                    } else {
                        let mut owned = src.clone();
                        owned.visible = true;
                        if owned.opacity <= 0.001 {
                            owned.opacity = 1.0;
                        }
                        owned.blend = BlendMode::Normal;
                        resolved.push(LayerRef::Owned(owned));
                    }
                    return resolved;
                }
            }
        }
        let iso_stop_idx = self
            .isolated_layer
            .and_then(|iso_id| self.layers.iter().position(|l| l.id == iso_id));

        for (li, base_layer) in self.layers.iter().enumerate() {
            if let Some(iso_id) = self.isolated_layer {
                if let Some(stop_i) = iso_stop_idx {
                    let iso_is_group = self.layers[stop_i].is_group;
                    if iso_is_group {
                        if base_layer.id != iso_id {
                            continue;
                        }
                    } else if li > stop_i {
                        continue;
                    }
                }
            }
            if base_layer.parent_group.is_some() {
                continue; // Rendered inside its parent group!
            }
            let force_iso_vis = self.isolated_layer == Some(base_layer.id);
            if (!base_layer.visible && !force_iso_vis) || base_layer.opacity <= 0.001 {
                continue;
            }
            if base_layer.is_group {
                let gid = base_layer.id;
                let mut child_refs: Vec<&Layer> = Vec::new();
                for (ci, cl) in self.layers.iter().enumerate() {
                    if cl.parent_group == Some(gid) {
                        if ci == active_idx {
                            if let Some(ov) = active_override {
                                child_refs.push(ov);
                                continue;
                            }
                        }
                        child_refs.push(cl);
                    }
                }
                if child_refs.is_empty() {
                    continue;
                }
                // Zero-copy fast path: when a Normal, 100%-opacity, unmasked Group has nothing
                // visible below it yet, inlining its children is 100% mathematically identical and
                // avoids allocating an extra 132 MB–528 MB intermediate group buffer!
                let can_inline_bottom = resolved.is_empty()
                    && base_layer.blend == BlendMode::Normal
                    && base_layer.opacity >= 0.999
                    && base_layer.mask.as_ref().is_none_or(|m| !m.enabled);
                if can_inline_bottom {
                    for cl in child_refs {
                        resolved.push(LayerRef::Borrowed(cl));
                    }
                    continue;
                }
                if let Some((rx0, ry0, rx1, ry1)) = sub_rect {
                    // Composite ONLY the compact `(rw × rh)` dirty rect for this group — ZERO 132MB full-canvas allocation!
                    let rw = rx1 - rx0;
                    let rh = ry1 - ry0;
                    let child_lrefs: Vec<LayerRef<'a>> = child_refs.iter().map(|&c| LayerRef::Borrowed(c)).collect();
                    let child_has_spatial = child_refs
                        .iter()
                        .any(|cl| cl.visible && cl.opacity > 0.001 && cl.is_spatial_filter());
                    let patch = if child_has_spatial {
                        let only_liq = !linear_mode
                            && child_refs
                                .iter()
                                .filter(|cl| cl.visible && cl.opacity > 0.001 && cl.is_spatial_filter())
                                .all(|cl| matches!(cl.kind, LayerKind::Adjustment(AdjustmentSpec::Liquify { .. })));
                        if only_liq {
                            composite_region_liquify_u8(&child_lrefs, rx0, ry0, rx1, ry1, self.width, self.height)
                        } else {
                            let f32_buf = composite_region_spatial_f32(&child_lrefs, rx0, ry0, rx1, ry1, self.width, self.height, linear_mode);
                            let mut out_u8 = vec![0u8; rw * rh * 4];
                            for i in 0..(rw * rh) {
                                let p = i * 4;
                                let (r, g, b) = if linear_mode {
                                    (linear_to_srgb(f32_buf[p]), linear_to_srgb(f32_buf[p + 1]), linear_to_srgb(f32_buf[p + 2]))
                                } else {
                                    (f32_buf[p], f32_buf[p + 1], f32_buf[p + 2])
                                };
                                out_u8[p] = (r.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                                out_u8[p + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                                out_u8[p + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                                out_u8[p + 3] = (f32_buf[p + 3].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                            }
                            out_u8
                        }
                    } else {
                        let mut out_u8 = vec![0u8; rw * rh * 4];
                        let child_baked: Vec<BakedAdj> = child_refs.iter().map(|cl| BakedAdj::for_layer(cl)).collect();
                        let run_row = |(acc_r, acc_g, acc_b, acc_a): &mut (Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>),
                                       (dy, row_u8): (usize, &mut [u8])| {
                            acc_r.fill(0.0);
                            acc_g.fill(0.0);
                            acc_b.fill(0.0);
                            acc_a.fill(0.0);
                            let y = ry0 + dy;
                            for (cl, b_adj) in child_refs.iter().zip(child_baked.iter()) {
                                composite_layer_row_range_at(
                                    cl, 0, 0, y, rx0, rx1, self.width, self.height, linear_mode,
                                    Some(b_adj), acc_r, acc_g, acc_b, acc_a,
                                );
                            }
                            for dx in 0..rw {
                                let p = dx * 4;
                                let (r, g, b) = if linear_mode {
                                    (linear_to_srgb(acc_r[dx]), linear_to_srgb(acc_g[dx]), linear_to_srgb(acc_b[dx]))
                                } else {
                                    (acc_r[dx], acc_g[dx], acc_b[dx])
                                };
                                row_u8[p] = (r.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                                row_u8[p + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                                row_u8[p + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                                row_u8[p + 3] = (acc_a[dx].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                            }
                        };
                        if rw * rh >= 65_536 {
                            out_u8
                                .par_chunks_mut(rw * 4)
                                .enumerate()
                                .for_each_init(
                                    || (vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw]),
                                    run_row,
                                );
                        } else {
                            let mut acc = (vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw]);
                            for item in out_u8.chunks_mut(rw * 4).enumerate() {
                                run_row(&mut acc, item);
                            }
                        }
                        out_u8
                    };
                    let mut g_layer = base_layer.clone();
                    g_layer.is_group = false;
                    g_layer.kind = LayerKind::Paint;
                    g_layer.pixels = RgbaImage { width: rw as u32, height: rh as u32, data: patch, f32_data: None };
                    resolved.push(LayerRef::CroppedGroup { layer: g_layer, ox: rx0, oy: ry0 });
                } else {
                    let group_px = composite_layer_slice(&child_refs, self.width, self.height, linear_mode, high_bit, ColorGamut::Srgb, false, false);
                    let mut g_layer = base_layer.clone();
                    g_layer.is_group = false;
                    g_layer.kind = LayerKind::Paint;
                    g_layer.pixels = group_px;
                    resolved.push(LayerRef::Owned(g_layer));
                }
            } else if li == active_idx {
                if let Some(ov) = active_override {
                    resolved.push(LayerRef::Borrowed(ov));
                } else {
                    resolved.push(LayerRef::Borrowed(base_layer));
                }
            } else {
                // ZERO-CLONE BORROW! No pixel arrays are copied!
                resolved.push(LayerRef::Borrowed(base_layer));
            }
        }
        resolved
    }

    /// Zero-clone full-document composite with isolated Layer Group rendering,
    /// Adjustment & Fill Layers, and optional active layer override (for live Move/Transform/Liquify!).
    pub fn composite_with_active_override(&self, active_override: Option<&Layer>) -> RgbaImage {
        let linear_mode = self.gamma == GammaSpace::Linear;
        let high_bit = self.depth.is_high_bit();
        let resolved = self.resolve_top_layers(active_override, None);
        let refs: Vec<&Layer> = resolved.iter().map(|r| r.as_ref()).collect();
        composite_layer_slice(
            &refs,
            self.width,
            self.height,
            linear_mode,
            high_bit,
            self.gamut,
            self.soft_proof_cmyk,
            self.gamut_warning,
        )
    }
}

enum LayerRef<'a> {
    Borrowed(&'a Layer),
    Owned(Layer),
    /// Compact cropped dirty-rect buffer for a Layer Group (allocates KB instead of 132 MB!).
    CroppedGroup { layer: Layer, ox: usize, oy: usize },
}

impl<'a> LayerRef<'a> {
    #[inline]
    fn as_ref(&self) -> &Layer {
        match self {
            LayerRef::Borrowed(l) => l,
            LayerRef::Owned(l) => l,
            LayerRef::CroppedGroup { layer, .. } => layer,
        }
    }

    #[inline]
    fn as_layer_and_offset(&self) -> (&Layer, usize, usize) {
        match self {
            LayerRef::Borrowed(l) => (l, 0, 0),
            LayerRef::Owned(l) => (l, 0, 0),
            LayerRef::CroppedGroup { layer, ox, oy } => (layer, *ox, *oy),
        }
    }
}

enum BakedAdj {
    None,
    Curves(Box<([f32; 256], [f32; 256], [f32; 256], [f32; 256], bool)>),
    Matrix([[f32; 3]; 3], bool),
}

impl BakedAdj {
    fn for_layer(layer: &Layer) -> Self {
        if !layer.visible || layer.opacity <= 0.001 {
            return Self::None;
        }
        let LayerKind::Adjustment(ref spec) = layer.kind else {
            return Self::None;
        };
        match spec {
            AdjustmentSpec::Curves { master, luma, red, green, blue } => {
                let m_lut = bake_curve_lut(master);
                let l_lut = bake_curve_lut(luma);
                let has_luma = luma.len() > 2
                    || (luma.len() == 2
                        && ((luma[0][0]).abs() > 1e-4
                            || (luma[0][1]).abs() > 1e-4
                            || (luma[1][0] - 1.0).abs() > 1e-4
                            || (luma[1][1] - 1.0).abs() > 1e-4));
                let r_raw = bake_curve_lut(red);
                let g_raw = bake_curve_lut(green);
                let b_raw = bake_curve_lut(blue);
                let mut r_lut = [0.0f32; 256];
                let mut g_lut = [0.0f32; 256];
                let mut b_lut = [0.0f32; 256];
                for i in 0..256 {
                    r_lut[i] = sample_curve_lut(&m_lut, r_raw[i]);
                    g_lut[i] = sample_curve_lut(&m_lut, g_raw[i]);
                    b_lut[i] = sample_curve_lut(&m_lut, b_raw[i]);
                }
                Self::Curves(Box::new((r_lut, g_lut, b_lut, l_lut, has_luma)))
            }
            AdjustmentSpec::WhiteBalance { temperature, tint, preserve_luma } => {
                Self::Matrix(white_balance_bradford_matrix(*temperature, *tint), *preserve_luma)
            }
            AdjustmentSpec::ColorCalibration { ccm, strength, preserve_luma, .. } => {
                Self::Matrix(crate::colorchecker::blend_ccm_with_identity(ccm, *strength), *preserve_luma)
            }
            _ => Self::None,
        }
    }
}

/// Ultra-fast 8-bit (`u8`, 4 bytes/px instead of 16 bytes/px `f32`) region compositor when the
/// only active spatial filter is `Liquify`! Saves 4× RAM (~790 MB saved on 33MP!) and runs 5×–15× faster!
#[allow(clippy::too_many_arguments)]
fn composite_region_liquify_u8<'a>(
    layers: &[LayerRef<'a>],
    rx0: usize,
    ry0: usize,
    rx1: usize,
    ry1: usize,
    doc_w: u32,
    doc_h: u32,
) -> Vec<u8> {
    let rw = rx1 - rx0;
    let rh = ry1 - ry0;
    let w = doc_w as usize;
    let mut canvas = vec![0u8; rw * rh * 4];
    let mut start = 0usize;
    const INV255: f32 = 1.0 / 255.0;

    while start < layers.len() {
        let mut end = start;
        while end < layers.len() && !layers[end].as_ref().is_spatial_filter() {
            end += 1;
        }
        if end > start {
            let chunk = &layers[start..end];
            let chunk_baked: Vec<BakedAdj> = chunk.iter().map(|lr| BakedAdj::for_layer(lr.as_ref())).collect();
            let run_row = |(acc_r, acc_g, acc_b, acc_a): &mut (Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>),
                           (dy, row): (usize, &mut [u8])| {
                if start == 0 {
                    acc_r.fill(0.0);
                    acc_g.fill(0.0);
                    acc_b.fill(0.0);
                    acc_a.fill(0.0);
                } else {
                    for dx in 0..rw {
                        let p = dx * 4;
                        acc_r[dx] = row[p] as f32 * INV255;
                        acc_g[dx] = row[p + 1] as f32 * INV255;
                        acc_b[dx] = row[p + 2] as f32 * INV255;
                        acc_a[dx] = row[p + 3] as f32 * INV255;
                    }
                }
                let y = ry0 + dy;
                for (lr, b_adj) in chunk.iter().zip(chunk_baked.iter()) {
                    let (layer, lox, loy) = lr.as_layer_and_offset();
                    composite_layer_row_range_at(
                        layer, lox, loy, y, rx0, rx1, doc_w, doc_h, false,
                        Some(b_adj), acc_r, acc_g, acc_b, acc_a,
                    );
                }
                for dx in 0..rw {
                    let p = dx * 4;
                    row[p] = (acc_r[dx].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row[p + 1] = (acc_g[dx].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row[p + 2] = (acc_b[dx].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row[p + 3] = (acc_a[dx].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            };
            if rw * rh >= 65_536 {
                canvas
                    .par_chunks_mut(rw * 4)
                    .enumerate()
                    .for_each_init(
                        || (vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw]),
                        run_row,
                    );
            } else {
                let mut acc = (vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw]);
                for item in canvas.chunks_mut(rw * 4).enumerate() {
                    run_row(&mut acc, item);
                }
            }
        }

        if end < layers.len() {
            let layer = layers[end].as_ref();
            if layer.visible && layer.opacity > 0.001 {
                if let LayerKind::Adjustment(AdjustmentSpec::Liquify { gw, gh, ref disp, strength }) = layer.kind {
                    let warped = liquify_warp_region_rgba_u8(
                        &canvas, rx0, ry0, rw, rh, w, doc_h as usize, gw as usize, gh as usize, disp, strength,
                    );
                    let mask_data = layer
                        .mask
                        .as_ref()
                        .filter(|m| m.enabled && m.width == doc_w && m.height == doc_h)
                        .map(|m| m.data.as_slice());
                    let blend = layer.blend;
                    let opacity = layer.opacity;
                    if blend == BlendMode::Normal && opacity >= 0.999 && mask_data.is_none() {
                        canvas = warped;
                    } else {
                        let blend_row = |(dy, (dst_row, w_row)): (usize, (&mut [u8], &[u8]))| {
                            let y = ry0 + dy;
                            let m_row = mask_data.map(|md| &md[y * w..(y + 1) * w]);
                            for dx in 0..rw {
                                let x = rx0 + dx;
                                let p = dx * 4;
                                let mask_a = m_row.map_or(1.0, |mr| mr[x] as f32 * INV255);
                                let amt = opacity * mask_a;
                                if amt <= 0.0005 {
                                    continue;
                                }
                                let (dr, dg, db, da) = (
                                    dst_row[p] as f32 * INV255,
                                    dst_row[p + 1] as f32 * INV255,
                                    dst_row[p + 2] as f32 * INV255,
                                    dst_row[p + 3] as f32 * INV255,
                                );
                                let (sr, sg, sb, sa) = (
                                    w_row[p] as f32 * INV255,
                                    w_row[p + 1] as f32 * INV255,
                                    w_row[p + 2] as f32 * INV255,
                                    w_row[p + 3] as f32 * INV255,
                                );
                                let (br, bg, bb) = if blend == BlendMode::Normal {
                                    (sr, sg, sb)
                                } else {
                                    blend_rgb(blend, [dr, dg, db], [sr, sg, sb], 0.5)
                                };
                                dst_row[p] = ((dr + (br - dr) * amt).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                                dst_row[p + 1] = ((dg + (bg - dg) * amt).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                                dst_row[p + 2] = ((db + (bb - db) * amt).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                                dst_row[p + 3] = ((da + (sa - da) * amt).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            }
                        };
                        if rw * rh >= 65_536 {
                            canvas
                                .par_chunks_mut(rw * 4)
                                .zip(warped.par_chunks(rw * 4))
                                .enumerate()
                                .for_each(blend_row);
                        } else {
                            canvas
                                .chunks_mut(rw * 4)
                                .zip(warped.chunks(rw * 4))
                                .enumerate()
                                .for_each(blend_row);
                        }
                    }
                }
            }
            start = end + 1;
        } else {
            break;
        }
    }
    canvas
}

/// Region-based full-RGBA compositor supporting spatial Filter Layers (`GaussianBlur`, `LensBlur`, `Liquify`)
/// cleanly alongside Paint, Fill, and Point Adjustment layers, Blend Modes & Transparency Masks!
#[allow(clippy::too_many_arguments)]
fn composite_region_spatial_f32<'a>(
    layers: &[LayerRef<'a>],
    rx0: usize,
    ry0: usize,
    rx1: usize,
    ry1: usize,
    doc_w: u32,
    doc_h: u32,
    linear_mode: bool,
) -> Vec<f32> {
    let rw = rx1 - rx0;
    let rh = ry1 - ry0;
    let w = doc_w as usize;
    let mut canvas = vec![0.0f32; rw * rh * 4];
    let mut start = 0usize;

    while start < layers.len() {
        // Run all contiguous non-spatial layers in a single scanline-streamed pass!
        let mut end = start;
        while end < layers.len() && !layers[end].as_ref().is_spatial_filter() {
            end += 1;
        }
        if end > start {
            let chunk = &layers[start..end];
            let chunk_baked: Vec<BakedAdj> = chunk.iter().map(|lr| BakedAdj::for_layer(lr.as_ref())).collect();
            let run_row = |(acc_r, acc_g, acc_b, acc_a): &mut (Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>),
                           (dy, row): (usize, &mut [f32])| {
                for dx in 0..rw {
                    let p = dx * 4;
                    acc_r[dx] = row[p];
                    acc_g[dx] = row[p + 1];
                    acc_b[dx] = row[p + 2];
                    acc_a[dx] = row[p + 3];
                }
                let y = ry0 + dy;
                for (lr, b_adj) in chunk.iter().zip(chunk_baked.iter()) {
                    let (layer, lox, loy) = lr.as_layer_and_offset();
                    composite_layer_row_range_at(
                        layer, lox, loy, y, rx0, rx1, doc_w, doc_h, linear_mode,
                        Some(b_adj), acc_r, acc_g, acc_b, acc_a,
                    );
                }
                for dx in 0..rw {
                    let p = dx * 4;
                    row[p] = acc_r[dx];
                    row[p + 1] = acc_g[dx];
                    row[p + 2] = acc_b[dx];
                    row[p + 3] = acc_a[dx];
                }
            };
            if rw * rh >= 65_536 {
                canvas
                    .par_chunks_mut(rw * 4)
                    .enumerate()
                    .for_each_init(
                        || (vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw]),
                        run_row,
                    );
            } else {
                let mut acc = (vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw], vec![0.0f32; rw]);
                for item in canvas.chunks_mut(rw * 4).enumerate() {
                    run_row(&mut acc, item);
                }
            }
        }

        // Now evaluate spatial Filter Layer (`GaussianBlur`, `LensBlur`, or `Liquify`) at `end`!
        if end < layers.len() {
            let layer = layers[end].as_ref();
            if layer.visible && layer.opacity > 0.001 {
                if let LayerKind::Adjustment(ref spec) = layer.kind {
                    let blurred = apply_spatial_filter_region_rgba(
                        spec,
                        &canvas,
                        rx0,
                        ry0,
                        rw,
                        rh,
                        w,
                        doc_h as usize,
                    );
                    let mask_data = layer
                        .mask
                        .as_ref()
                        .filter(|m| m.enabled && m.width == doc_w && m.height == doc_h)
                        .map(|m| m.data.as_slice());
                    let blend = layer.blend;
                    let opacity = layer.opacity;
                    canvas
                        .par_chunks_mut(rw * 4)
                        .zip(blurred.par_chunks(rw * 4))
                        .enumerate()
                        .for_each(|(dy, (dst_row, blur_row))| {
                            let y = ry0 + dy;
                            let m_row = mask_data.map(|md| &md[y * w..(y + 1) * w]);
                            for dx in 0..rw {
                                let x = rx0 + dx;
                                let p = dx * 4;
                                let mask_a = m_row.map_or(1.0, |mr| mr[x] as f32 / 255.0);
                                let amt = opacity * mask_a;
                                if amt <= 0.0005 {
                                    continue;
                                }
                                let (dr, dg, db, da) = (dst_row[p], dst_row[p + 1], dst_row[p + 2], dst_row[p + 3]);
                                let (sr, sg, sb, sa) = (blur_row[p], blur_row[p + 1], blur_row[p + 2], blur_row[p + 3]);
                                let (br, bg, bb) = if blend == BlendMode::Normal {
                                    (sr, sg, sb)
                                } else {
                                    blend_rgb(blend, [dr, dg, db], [sr, sg, sb], 0.5)
                                };
                                dst_row[p] = dr + (br - dr) * amt;
                                dst_row[p + 1] = dg + (bg - dg) * amt;
                                dst_row[p + 2] = db + (bb - db) * amt;
                                dst_row[p + 3] = da + (sa - da) * amt;
                            }
                        });
                }
            }
            start = end + 1;
        } else {
            break;
        }
    }
    canvas
}

#[allow(clippy::too_many_arguments)]
fn composite_layer_slice(
    layers: &[&Layer],
    doc_w: u32,
    doc_h: u32,
    linear_mode: bool,
    high_bit: bool,
    gamut: ColorGamut,
    soft_proof_cmyk: bool,
    gamut_warning: bool,
) -> RgbaImage {
    let w = doc_w as usize;
    let h = doc_h as usize;
    let need_cm = gamut != ColorGamut::Srgb || soft_proof_cmyk || gamut_warning;

    // Ultra-Fast Single-Layer Direct Memcpy Fast-Path (~1.5 ms on 28MP!)
    if !high_bit && !linear_mode && !need_cm && layers.len() == 1 {
        let l = layers[0];
        if l.has_raster_pixels()
            && l.visible
            && l.opacity >= 0.999
            && l.blend == BlendMode::Normal
            && l.mask.as_ref().is_none_or(|m| !m.enabled)
            && l.pixels.f32_data.is_none()
            && l.pixels.width == doc_w
            && l.pixels.height == doc_h
        {
            return RgbaImage {
                width: doc_w,
                height: doc_h,
                data: l.pixels.data.clone(),
                f32_data: None,
            };
        }
    }

    // Spatial Filter Layer Path (`GaussianBlur` / `LensBlur` / `Liquify`)
    if layers.iter().any(|l| l.visible && l.opacity > 0.001 && l.is_spatial_filter()) {
        let lrefs: Vec<LayerRef<'_>> = layers.iter().map(|&l| LayerRef::Borrowed(l)).collect();
        let only_liquify = !high_bit
            && !linear_mode
            && layers
                .iter()
                .filter(|l| l.visible && l.opacity > 0.001 && l.is_spatial_filter())
                .all(|l| matches!(l.kind, LayerKind::Adjustment(AdjustmentSpec::Liquify { .. })));

        if only_liquify {
            let mut out_u8 = composite_region_liquify_u8(&lrefs, 0, 0, w, h, doc_w, doc_h);
            if need_cm {
                out_u8.par_chunks_mut(w * 4).for_each(|row_u8| {
                    for x in 0..w {
                        let p = x * 4;
                        let disp = working_to_display_srgb(
                            gamut,
                            soft_proof_cmyk,
                            gamut_warning,
                            [row_u8[p] as f32 / 255.0, row_u8[p + 1] as f32 / 255.0, row_u8[p + 2] as f32 / 255.0],
                        );
                        row_u8[p] = (disp[0].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        row_u8[p + 1] = (disp[1].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        row_u8[p + 2] = (disp[2].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    }
                });
            }
            return RgbaImage { width: doc_w, height: doc_h, data: out_u8, f32_data: None };
        }

        let rgba_f32 = composite_region_spatial_f32(&lrefs, 0, 0, w, h, doc_w, doc_h, linear_mode);
        let mut out_u8 = vec![0u8; w * h * 4];
        let mut out_f32 = high_bit.then(|| vec![0.0f32; w * h * 4]);
        if let Some(ref mut fbuf) = out_f32 {
            fbuf.par_chunks_mut(w * 4)
                .zip(out_u8.par_chunks_mut(w * 4))
                .enumerate()
                .for_each(|(y, (row_f, row_u8))| {
                    let src = &rgba_f32[y * w * 4..(y + 1) * w * 4];
                    for x in 0..w {
                        let p = x * 4;
                        let (r, g, b) = if linear_mode {
                            (linear_to_srgb(src[p]), linear_to_srgb(src[p + 1]), linear_to_srgb(src[p + 2]))
                        } else {
                            (src[p], src[p + 1], src[p + 2])
                        };
                        row_f[p] = r;
                        row_f[p + 1] = g;
                        row_f[p + 2] = b;
                        row_f[p + 3] = src[p + 3];
                        let [dr, dg, db] = if need_cm {
                            working_to_display_srgb(gamut, soft_proof_cmyk, gamut_warning, [r, g, b])
                        } else {
                            [r, g, b]
                        };
                        row_u8[p] = (dr.clamp(0.0, 1.0) * 255.0 + 0.5 + tpdf_dither(x, y, 0)).clamp(0.0, 255.0) as u8;
                        row_u8[p + 1] = (dg.clamp(0.0, 1.0) * 255.0 + 0.5 + tpdf_dither(x, y, 1)).clamp(0.0, 255.0) as u8;
                        row_u8[p + 2] = (db.clamp(0.0, 1.0) * 255.0 + 0.5 + tpdf_dither(x, y, 2)).clamp(0.0, 255.0) as u8;
                        row_u8[p + 3] = (src[p + 3].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    }
                });
        } else {
            out_u8.par_chunks_mut(w * 4).enumerate().for_each(|(y, row_u8)| {
                let src = &rgba_f32[y * w * 4..(y + 1) * w * 4];
                for x in 0..w {
                    let p = x * 4;
                    let (mut r, mut g, mut b) = if linear_mode {
                        (linear_to_srgb(src[p]), linear_to_srgb(src[p + 1]), linear_to_srgb(src[p + 2]))
                    } else {
                        (src[p], src[p + 1], src[p + 2])
                    };
                    if need_cm {
                        let disp = working_to_display_srgb(gamut, soft_proof_cmyk, gamut_warning, [r, g, b]);
                        r = disp[0];
                        g = disp[1];
                        b = disp[2];
                    }
                    row_u8[p] = (r.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row_u8[p + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row_u8[p + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row_u8[p + 3] = (src[p + 3].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            });
        }
        return RgbaImage { width: doc_w, height: doc_h, data: out_u8, f32_data: out_f32 };
    }

    let mut out_u8 = vec![0u8; w * h * 4];
    let mut out_f32 = high_bit.then(|| vec![0.0f32; w * h * 4]);
    let baked: Vec<BakedAdj> = layers.iter().map(|l| BakedAdj::for_layer(l)).collect();

    if let Some(ref mut f32_buf) = out_f32 {
        f32_buf
            .par_chunks_mut(w * 4)
            .zip(out_u8.par_chunks_mut(w * 4))
            .enumerate()
            .for_each_init(
                || (vec![0.0f32; w], vec![0.0f32; w], vec![0.0f32; w], vec![0.0f32; w]),
                |(acc_r, acc_g, acc_b, acc_a), (y, (row_f, row_u8))| {
                    acc_r.fill(0.0);
                    acc_g.fill(0.0);
                    acc_b.fill(0.0);
                    acc_a.fill(0.0);
                    for (layer, b_adj) in layers.iter().zip(baked.iter()) {
                        composite_layer_row_range_at(
                            layer, 0, 0, y, 0, w, doc_w, doc_h, linear_mode,
                            Some(b_adj), acc_r, acc_g, acc_b, acc_a,
                        );
                    }
                    for x in 0..w {
                        let p = x * 4;
                        let (r, g, b) = if linear_mode {
                            (linear_to_srgb(acc_r[x]), linear_to_srgb(acc_g[x]), linear_to_srgb(acc_b[x]))
                        } else {
                            (acc_r[x], acc_g[x], acc_b[x])
                        };
                        // Preserve native working-gamut precision in 16/32-bit float buffer
                        row_f[p] = r;
                        row_f[p + 1] = g;
                        row_f[p + 2] = b;
                        row_f[p + 3] = acc_a[x];
                        // Display-referred monitor sRGB (with optional CMYK Soft-Proof & Out-of-Gamut warning!)
                        let [dr, dg, db] = if need_cm {
                            working_to_display_srgb(gamut, soft_proof_cmyk, gamut_warning, [r, g, b])
                        } else {
                            [r, g, b]
                        };
                        row_u8[p] = (dr.clamp(0.0, 1.0) * 255.0 + 0.5 + tpdf_dither(x, y, 0)).clamp(0.0, 255.0) as u8;
                        row_u8[p + 1] = (dg.clamp(0.0, 1.0) * 255.0 + 0.5 + tpdf_dither(x, y, 1)).clamp(0.0, 255.0) as u8;
                        row_u8[p + 2] = (db.clamp(0.0, 1.0) * 255.0 + 0.5 + tpdf_dither(x, y, 2)).clamp(0.0, 255.0) as u8;
                        row_u8[p + 3] = (acc_a[x].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    }
                },
            );
    } else {
        out_u8.par_chunks_mut(w * 4).enumerate().for_each_init(
            || (vec![0.0f32; w], vec![0.0f32; w], vec![0.0f32; w], vec![0.0f32; w]),
            |(acc_r, acc_g, acc_b, acc_a), (y, row_u8)| {
                acc_r.fill(0.0);
                acc_g.fill(0.0);
                acc_b.fill(0.0);
                acc_a.fill(0.0);
                for (layer, b_adj) in layers.iter().zip(baked.iter()) {
                    composite_layer_row_range_at(
                        layer, 0, 0, y, 0, w, doc_w, doc_h, linear_mode,
                        Some(b_adj), acc_r, acc_g, acc_b, acc_a,
                    );
                }
                for x in 0..w {
                    let p = x * 4;
                    let (mut r, mut g, mut b) = if linear_mode {
                        (linear_to_srgb(acc_r[x]), linear_to_srgb(acc_g[x]), linear_to_srgb(acc_b[x]))
                    } else {
                        (acc_r[x], acc_g[x], acc_b[x])
                    };
                    if need_cm {
                        let disp = working_to_display_srgb(gamut, soft_proof_cmyk, gamut_warning, [r, g, b]);
                        r = disp[0];
                        g = disp[1];
                        b = disp[2];
                    }
                    row_u8[p] = (r.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row_u8[p + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row_u8[p + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    row_u8[p + 3] = (acc_a[x].clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            },
        );
    }

    RgbaImage { width: doc_w, height: doc_h, data: out_u8, f32_data: out_f32 }
}

#[allow(clippy::too_many_arguments)]
fn composite_layer_row_range(
    layer: &Layer,
    y: usize,
    x0: usize,
    x1: usize,
    doc_w: u32,
    doc_h: u32,
    linear_mode: bool,
    acc_r: &mut [f32],
    acc_g: &mut [f32],
    acc_b: &mut [f32],
    acc_a: &mut [f32],
) {
    composite_layer_row_range_at(layer, 0, 0, y, x0, x1, doc_w, doc_h, linear_mode, None, acc_r, acc_g, acc_b, acc_a);
}

#[allow(clippy::too_many_arguments)]
fn composite_layer_row_range_at(
    layer: &Layer,
    layer_ox: usize,
    layer_oy: usize,
    y: usize,
    x0: usize,
    x1: usize,
    doc_w: u32,
    doc_h: u32,
    linear_mode: bool,
    baked: Option<&BakedAdj>,
    acc_r: &mut [f32],
    acc_g: &mut [f32],
    acc_b: &mut [f32],
    acc_a: &mut [f32],
) {
    if !layer.visible || layer.opacity <= 0.001 {
        return;
    }
    let w = doc_w as usize;
    let h = doc_h as usize;
    let mask_row = layer
        .mask
        .as_ref()
        .filter(|m| m.enabled && m.width == doc_w && m.height == doc_h)
        .map(|m| &m.data[y * w..(y + 1) * w]);

    let perceptual_blend = matches!(
        layer.blend,
        BlendMode::GrainMerge
            | BlendMode::GrainExtract
            | BlendMode::Hue
            | BlendMode::Color
            | BlendMode::Luminosity
            | BlendMode::Saturation
            | BlendMode::DarkerColor
            | BlendMode::LighterColor
    );

    // 1. Non-Destructive Adjustment Layer!
    if let LayerKind::Adjustment(ref spec) = layer.kind {
        // Reuse pass-level pre-baked Curves LUTs & WB/CCM matrices (0 per-scanline baking overhead!).
        let local_baked;
        let active_baked = match baked {
            Some(b) => b,
            None => {
                local_baked = BakedAdj::for_layer(layer);
                &local_baked
            }
        };
        for dx in 0..(x1 - x0) {
            let x = x0 + dx;
            let dst_a = acc_a[dx];
            if dst_a <= 0.0005 {
                continue;
            }
            let mask_a = mask_row.map_or(1.0, |mr| mr[x] as f32 / 255.0);
            let amt = layer.opacity * mask_a;
            if amt <= 0.0005 {
                continue;
            }
            let (dr, dg, db) = (acc_r[dx], acc_g[dx], acc_b[dx]);
            let (pr, pg, pb) = if linear_mode {
                (linear_to_srgb(dr), linear_to_srgb(dg), linear_to_srgb(db))
            } else {
                (dr, dg, db)
            };
            let adj = match active_baked {
                BakedAdj::Curves(ref c) => {
                    let (ref rl, ref gl, ref bl, ref ll, has_luma) = **c;
                    let mapped = [sample_curve_lut(rl, pr), sample_curve_lut(gl, pg), sample_curve_lut(bl, pb)];
                    if has_luma {
                        let y_in = 0.299 * mapped[0] + 0.587 * mapped[1] + 0.114 * mapped[2];
                        apply_target_luminance(mapped, sample_curve_lut(ll, y_in))
                    } else {
                        mapped
                    }
                }
                BakedAdj::Matrix(ref mat, preserve_luma) => {
                    apply_white_balance_matrix([pr, pg, pb], mat, *preserve_luma)
                }
                BakedAdj::None => apply_adjustment_rgb(spec, [pr, pg, pb]),
            };
            let (sr, sg, sb) = if linear_mode && !perceptual_blend {
                (srgb_to_linear(adj[0]), srgb_to_linear(adj[1]), srgb_to_linear(adj[2]))
            } else {
                (adj[0], adj[1], adj[2])
            };
            let (br, bg, bb) = if layer.blend == BlendMode::Normal {
                if linear_mode {
                    (srgb_to_linear(adj[0]), srgb_to_linear(adj[1]), srgb_to_linear(adj[2]))
                } else {
                    (adj[0], adj[1], adj[2])
                }
            } else if linear_mode && perceptual_blend {
                let (mr, mg, mb) = blend_rgb(layer.blend, [pr, pg, pb], [sr, sg, sb], 0.5);
                (srgb_to_linear(mr), srgb_to_linear(mg), srgb_to_linear(mb))
            } else {
                blend_rgb(layer.blend, [dr, dg, db], [sr, sg, sb], 0.5)
            };
            acc_r[dx] = dr * (1.0 - amt) + br * amt;
            acc_g[dx] = dg * (1.0 - amt) + bg * amt;
            acc_b[dx] = db * (1.0 - amt) + bb * amt;
        }
        return;
    }

    // 2. Non-Destructive Solid Color or Gradient Fill Layer!
    if let LayerKind::Fill(ref fill_spec) = layer.kind {
        for dx in 0..(x1 - x0) {
            let x = x0 + dx;
            let mask_a = mask_row.map_or(1.0, |mr| mr[x] as f32 / 255.0);
            let rgba = eval_fill_rgba(fill_spec, x, y, w, h);
            let src_a = rgba[3] * layer.opacity * mask_a;
            if src_a <= 0.0005 {
                continue;
            }
            if layer.blend == BlendMode::Erase {
                acc_a[dx] = (acc_a[dx] * (1.0 - src_a)).clamp(0.0, 1.0);
                continue;
            }
            let (mut sr, mut sg, mut sb) = (rgba[0], rgba[1], rgba[2]);
            if linear_mode && !perceptual_blend {
                sr = srgb_to_linear(sr);
                sg = srgb_to_linear(sg);
                sb = srgb_to_linear(sb);
            }
            let dst_a = acc_a[dx];
            if dst_a <= 0.0005 {
                let (ir, ig, ib) = if linear_mode && perceptual_blend {
                    (srgb_to_linear(sr), srgb_to_linear(sg), srgb_to_linear(sb))
                } else {
                    (sr, sg, sb)
                };
                acc_r[dx] = ir;
                acc_g[dx] = ig;
                acc_b[dx] = ib;
                acc_a[dx] = src_a;
                continue;
            }
            let (dr, dg, db) = (acc_r[dx], acc_g[dx], acc_b[dx]);
            let (br, bg, bb) = if linear_mode && perceptual_blend {
                let (pdr, pdg, pdb) = (linear_to_srgb(dr), linear_to_srgb(dg), linear_to_srgb(db));
                let (mr, mg, mb) = blend_rgb(layer.blend, [pdr, pdg, pdb], [sr, sg, sb], 0.5);
                (srgb_to_linear(mr), srgb_to_linear(mg), srgb_to_linear(mb))
            } else {
                blend_rgb(layer.blend, [dr, dg, db], [sr, sg, sb], 0.5)
            };
            let out_a = src_a + dst_a * (1.0 - src_a);
            let inv_a = if out_a > 1e-5 { 1.0 / out_a } else { 0.0 };
            acc_r[dx] = (br * src_a + dr * dst_a * (1.0 - src_a)) * inv_a;
            acc_g[dx] = (bg * src_a + dg * dst_a * (1.0 - src_a)) * inv_a;
            acc_b[dx] = (bb * src_a + db * dst_a * (1.0 - src_a)) * inv_a;
            acc_a[dx] = out_a;
        }
        return;
    }

    // 3. Standard Paint Layer (8-bit or 16/32-bit float, full-frame OR compact cropped group patch!)
    let lw = layer.pixels.width as usize;
    let lh = layer.pixels.height as usize;
    if y < layer_oy || y >= layer_oy + lh || x0 < layer_ox || x1 > layer_ox + lw {
        return;
    }
    let ly = y - layer_oy;
    let f_row = layer.pixels.f32_data.as_ref().map(|f| &f[ly * lw * 4..(ly + 1) * lw * 4]);
    let u_row = &layer.pixels.data[ly * lw * 4..(ly + 1) * lw * 4];
    let neutral = if f_row.is_some() { 32768.0 / 65535.0 } else { 128.0 / 255.0 };
    const INV255: f32 = 1.0 / 255.0;

    // Ultra-fast branch-reduced SIMD-friendly path for standard 8-bit Normal paint layers (90% of studio retouching!)
    if f_row.is_none() && !linear_mode && layer.blend == BlendMode::Normal {
        let op = layer.opacity;
        if let Some(mr) = mask_row {
            for dx in 0..(x1 - x0) {
                let x = x0 + dx;
                let p = (x - layer_ox) * 4;
                let raw_a = u_row[p + 3];
                let mv = mr[x];
                if raw_a == 0 || mv == 0 {
                    continue;
                }
                let src_a = (raw_a as f32 * INV255) * (mv as f32 * INV255) * op;
                let sr = u_row[p] as f32 * INV255;
                let sg = u_row[p + 1] as f32 * INV255;
                let sb = u_row[p + 2] as f32 * INV255;
                let dst_a = acc_a[dx];
                if dst_a >= 0.999 {
                    acc_r[dx] += (sr - acc_r[dx]) * src_a;
                    acc_g[dx] += (sg - acc_g[dx]) * src_a;
                    acc_b[dx] += (sb - acc_b[dx]) * src_a;
                } else if dst_a <= 0.0005 {
                    acc_r[dx] = sr;
                    acc_g[dx] = sg;
                    acc_b[dx] = sb;
                    acc_a[dx] = src_a;
                } else {
                    let out_a = src_a + dst_a * (1.0 - src_a);
                    let inv_a = 1.0 / out_a;
                    let keep = dst_a * (1.0 - src_a);
                    acc_r[dx] = (sr * src_a + acc_r[dx] * keep) * inv_a;
                    acc_g[dx] = (sg * src_a + acc_g[dx] * keep) * inv_a;
                    acc_b[dx] = (sb * src_a + acc_b[dx] * keep) * inv_a;
                    acc_a[dx] = out_a;
                }
            }
        } else {
            let full_op = op >= 0.999;
            for dx in 0..(x1 - x0) {
                let x = x0 + dx;
                let p = (x - layer_ox) * 4;
                let raw_a = u_row[p + 3];
                if raw_a == 0 {
                    continue;
                }
                let sr = u_row[p] as f32 * INV255;
                let sg = u_row[p + 1] as f32 * INV255;
                let sb = u_row[p + 2] as f32 * INV255;
                if full_op && raw_a == 255 {
                    acc_r[dx] = sr;
                    acc_g[dx] = sg;
                    acc_b[dx] = sb;
                    acc_a[dx] = 1.0;
                    continue;
                }
                let src_a = (raw_a as f32 * INV255) * op;
                let dst_a = acc_a[dx];
                if dst_a >= 0.999 {
                    acc_r[dx] += (sr - acc_r[dx]) * src_a;
                    acc_g[dx] += (sg - acc_g[dx]) * src_a;
                    acc_b[dx] += (sb - acc_b[dx]) * src_a;
                } else if dst_a <= 0.0005 {
                    acc_r[dx] = sr;
                    acc_g[dx] = sg;
                    acc_b[dx] = sb;
                    acc_a[dx] = src_a;
                } else {
                    let out_a = src_a + dst_a * (1.0 - src_a);
                    let inv_a = 1.0 / out_a;
                    let keep = dst_a * (1.0 - src_a);
                    acc_r[dx] = (sr * src_a + acc_r[dx] * keep) * inv_a;
                    acc_g[dx] = (sg * src_a + acc_g[dx] * keep) * inv_a;
                    acc_b[dx] = (sb * src_a + acc_b[dx] * keep) * inv_a;
                    acc_a[dx] = out_a;
                }
            }
        }
        return;
    }

    let blend = layer.blend;
    let op = layer.opacity;
    for dx in 0..(x1 - x0) {
        let x = x0 + dx;
        let p = (x - layer_ox) * 4;
        // Fast zero-alpha skip BEFORE converting RGB bytes or running blend math (huge win for sparse SoftLight/Overlay retouch layers!)
        if f_row.is_none() && u_row[p + 3] == 0 {
            continue;
        }
        let mask_a = match mask_row {
            Some(mr) => {
                let mv = mr[x];
                if mv == 0 {
                    continue;
                }
                mv as f32 * INV255
            }
            None => 1.0,
        };
        let (mut sr, mut sg, mut sb, raw_a) = if let Some(fr) = f_row {
            let a = fr[p + 3];
            if a <= 0.0005 {
                continue;
            }
            (fr[p], fr[p + 1], fr[p + 2], a)
        } else {
            (
                u_row[p] as f32 * INV255,
                u_row[p + 1] as f32 * INV255,
                u_row[p + 2] as f32 * INV255,
                u_row[p + 3] as f32 * INV255,
            )
        };
        let src_a = raw_a * op * mask_a;
        if src_a <= 0.0005 {
            continue;
        }

        if blend == BlendMode::Erase {
            acc_a[dx] = (acc_a[dx] * (1.0 - src_a)).clamp(0.0, 1.0);
            continue;
        }

        if linear_mode && !perceptual_blend {
            sr = srgb_to_linear(sr);
            sg = srgb_to_linear(sg);
            sb = srgb_to_linear(sb);
        }
        let dst_a = acc_a[dx];
        if dst_a <= 0.0005 {
            let (ir, ig, ib) = if linear_mode && perceptual_blend {
                (srgb_to_linear(sr), srgb_to_linear(sg), srgb_to_linear(sb))
            } else {
                (sr, sg, sb)
            };
            acc_r[dx] = ir;
            acc_g[dx] = ig;
            acc_b[dx] = ib;
            acc_a[dx] = src_a;
            continue;
        }
        let (dr, dg, db) = (acc_r[dx], acc_g[dx], acc_b[dx]);
        let (br, bg, bb) = if linear_mode && perceptual_blend {
            let (pdr, pdg, pdb) = (linear_to_srgb(dr), linear_to_srgb(dg), linear_to_srgb(db));
            let (mr, mg, mb) = blend_rgb(blend, [pdr, pdg, pdb], [sr, sg, sb], neutral);
            (srgb_to_linear(mr), srgb_to_linear(mg), srgb_to_linear(mb))
        } else {
            blend_rgb(blend, [dr, dg, db], [sr, sg, sb], neutral)
        };
        // Fast division-free path when destination is already opaque (99.9% of photo pixels!)
        if dst_a >= 0.999 {
            acc_r[dx] = dr + (br - dr) * src_a;
            acc_g[dx] = dg + (bg - dg) * src_a;
            acc_b[dx] = db + (bb - db) * src_a;
        } else {
            let out_a = src_a + dst_a * (1.0 - src_a);
            let inv_a = if out_a > 1e-5 { 1.0 / out_a } else { 0.0 };
            let keep = dst_a * (1.0 - src_a);
            acc_r[dx] = (br * src_a + dr * keep) * inv_a;
            acc_g[dx] = (bg * src_a + dg * keep) * inv_a;
            acc_b[dx] = (bb * src_a + db * keep) * inv_a;
            acc_a[dx] = out_a;
        }
    }
}

/// Exact drift-free O(1)-per-pixel 2D box blur using `f64` prefix sums (zero f32 subtraction drift, zero NaNs!).
pub fn box_blur_1ch(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let r = radius.min(w.max(h));
    let mut horiz = vec![0.0f32; w * h];
    horiz
        .par_chunks_mut(w)
        .enumerate()
        .for_each_init(
            || vec![0.0f64; w + 1],
            |prefix, (y, dst)| {
                let row = &src[y * w..(y + 1) * w];
                prefix[0] = 0.0;
                for x in 0..w {
                    prefix[x + 1] = prefix[x] + row[x] as f64;
                }
                for x in 0..w {
                    let lo = x.saturating_sub(r);
                    let hi = (x + r + 1).min(w);
                    let sum = prefix[hi] - prefix[lo];
                    dst[x] = (sum / (hi - lo) as f64) as f32;
                }
            },
        );

    let mut out = vec![0.0f32; w * h];
    let out_ptr = out.as_mut_ptr() as usize;
    (0..w).into_par_iter().for_each_init(
        || vec![0.0f64; h + 1],
        |prefix, x| {
            let ptr = out_ptr as *mut f32;
            prefix[0] = 0.0;
            for y in 0..h {
                prefix[y + 1] = prefix[y] + horiz[y * w + x] as f64;
            }
            for y in 0..h {
                let lo = y.saturating_sub(r);
                let hi = (y + r + 1).min(h);
                let sum = prefix[hi] - prefix[lo];
                unsafe {
                    *ptr.add(y * w + x) = (sum / (hi - lo) as f64) as f32;
                }
            }
        },
    );
    out
}

pub fn bilinear_mask(src: &[f32], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<f32> {
    if sw == dw && sh == dh {
        return src.to_vec();
    }
    let mut out = vec![0.0f32; dw * dh];
    let sx_scale = sw as f32 / dw.max(1) as f32;
    let sy_scale = sh as f32 / dh.max(1) as f32;
    out.par_chunks_mut(dw).enumerate().for_each(|(y, row)| {
        let sy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, (sh.saturating_sub(1)) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh.saturating_sub(1));
        let fy = sy - y0 as f32;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, (sw.saturating_sub(1)) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw.saturating_sub(1));
            let fx = sx - x0 as f32;
            let v00 = src[y0 * sw + x0];
            let v10 = src[y0 * sw + x1];
            let v01 = src[y1 * sw + x0];
            let v11 = src[y1 * sw + x1];
            let top = v00 * (1.0 - fx) + v10 * fx;
            let bot = v01 * (1.0 - fx) + v11 * fx;
            row[x] = top * (1.0 - fy) + bot * fy;
        }
    });
    out
}

#[inline]
fn lum(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

#[inline]
fn clip_color(mut c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    if n < 0.0 && (l - n).abs() > 1e-5 {
        for v in &mut c {
            *v = l + ((*v - l) * l) / (l - n);
        }
    }
    if x > 1.0 && (x - l).abs() > 1e-5 {
        for v in &mut c {
            *v = l + ((*v - l) * (1.0 - l)) / (x - l);
        }
    }
    [c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0)]
}

#[inline]
fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

#[inline]
fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

#[inline]
fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let mut idx = [0usize, 1, 2];
    if c[idx[0]] > c[idx[1]] { idx.swap(0, 1); }
    if c[idx[1]] > c[idx[2]] { idx.swap(1, 2); }
    if c[idx[0]] > c[idx[1]] { idx.swap(0, 1); }
    let mut out = [0.0f32; 3];
    let diff = c[idx[2]] - c[idx[0]];
    if diff > 1e-5 {
        out[idx[1]] = ((c[idx[1]] - c[idx[0]]) * s) / diff;
        out[idx[2]] = s;
    }
    out
}

#[inline]
fn blend_channel(mode: BlendMode, d: f32, s: f32, neutral: f32) -> f32 {
    match mode {
        BlendMode::Normal | BlendMode::Erase => s,
        BlendMode::Darken => d.min(s),
        BlendMode::Multiply => d * s,
        BlendMode::Burn => {
            if s <= 1e-5 { 0.0 } else { (1.0 - ((1.0 - d) / s).min(1.0)).max(0.0) }
        }
        BlendMode::LinearBurn => (d + s - 1.0).clamp(0.0, 1.0),
        BlendMode::Lighten => d.max(s),
        BlendMode::Screen => 1.0 - (1.0 - d) * (1.0 - s),
        BlendMode::ColorDodge => {
            if s >= 0.9999 { 1.0 } else { (d / (1.0 - s)).min(1.0) }
        }
        BlendMode::Addition => (d + s).min(1.0),
        BlendMode::Overlay => {
            if d < 0.5 { 2.0 * d * s } else { 1.0 - 2.0 * (1.0 - d) * (1.0 - s) }
        }
        BlendMode::SoftLight => {
            // Exact W3C / Krita Soft Light (SVG) formula!
            if s <= 0.5 {
                d - (1.0 - 2.0 * s) * d * (1.0 - d)
            } else {
                let g = if d <= 0.25 {
                    ((16.0 * d - 12.0) * d + 4.0) * d
                } else {
                    d.sqrt()
                };
                d + (2.0 * s - 1.0) * (g - d)
            }
        }
        BlendMode::HardLight => {
            if s <= 0.5 { 2.0 * d * s } else { 1.0 - 2.0 * (1.0 - d) * (1.0 - s) }
        }
        BlendMode::VividLight => {
            if s <= 0.5 {
                let denom = (2.0 * s).max(1e-5);
                (1.0 - (1.0 - d) / denom).clamp(0.0, 1.0)
            } else {
                let denom = (2.0 * (1.0 - s)).max(1e-5);
                (d / denom).clamp(0.0, 1.0)
            }
        }
        BlendMode::LinearLight => (d + 2.0 * s - 1.0).clamp(0.0, 1.0),
        BlendMode::PinLight => {
            if s <= 0.5 { d.min(2.0 * s) } else { d.max(2.0 * s - 1.0) }
        }
        BlendMode::HardMix => if d + s >= 1.0 { 1.0 } else { 0.0 },
        BlendMode::Difference => (d - s).abs(),
        BlendMode::Exclusion => (d + s - 2.0 * d * s).clamp(0.0, 1.0),
        BlendMode::Subtract => (d - s).max(0.0),
        BlendMode::Divide => {
            if s <= 1e-5 { 1.0 } else { (d / s).min(1.0) }
        }
        BlendMode::GrainMerge => (d + s - neutral).clamp(0.0, 1.0),
        BlendMode::GrainExtract => (d - s + neutral).clamp(0.0, 1.0),
        BlendMode::Hue
        | BlendMode::Saturation
        | BlendMode::Color
        | BlendMode::Luminosity
        | BlendMode::DarkerColor
        | BlendMode::LighterColor => s,
    }
}

#[inline]
fn blend_rgb(mode: BlendMode, d: [f32; 3], s: [f32; 3], neutral: f32) -> (f32, f32, f32) {
    match mode {
        BlendMode::DarkerColor => {
            if lum(s) < lum(d) { (s[0], s[1], s[2]) } else { (d[0], d[1], d[2]) }
        }
        BlendMode::LighterColor => {
            if lum(s) > lum(d) { (s[0], s[1], s[2]) } else { (d[0], d[1], d[2]) }
        }
        BlendMode::Hue => {
            let r = set_lum(set_sat(s, sat(d)), lum(d));
            (r[0], r[1], r[2])
        }
        BlendMode::Color => {
            let r = set_lum(s, lum(d));
            (r[0], r[1], r[2])
        }
        BlendMode::Luminosity => {
            let r = set_lum(d, lum(s));
            (r[0], r[1], r[2])
        }
        BlendMode::Saturation => {
            let r = set_lum(set_sat(d, sat(s)), lum(d));
            (r[0], r[1], r[2])
        }
        _ => (
            blend_channel(mode, d[0], s[0], neutral),
            blend_channel(mode, d[1], s[1], neutral),
            blend_channel(mode, d[2], s[2], neutral),
        ),
    }
}
