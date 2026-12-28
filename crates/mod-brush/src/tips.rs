//! Procedural & Custom (`.png` / Krita-GIMP `.gbr`) Brush Tip Library for Kroma!
//!
//! All procedural tips evaluate in pure floating-point with zero heap allocations per dab,
//! and custom `.png` / `.gbr` tips are stored in a lightweight global cache with bilinear sampling.

use std::fs;
use std::path::Path;
use std::sync::{OnceLock, RwLock};

use kroma_core::BrushTipKind;

#[derive(Clone, Debug)]
pub struct CustomBrushTip {
    pub id: u32,
    pub name: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    /// Normalized alpha/density in `0.0..=1.0` (`width * height`).
    pub alpha: Vec<f32>,
}

static CUSTOM_TIPS: OnceLock<RwLock<Vec<CustomBrushTip>>> = OnceLock::new();

fn tip_store() -> &'static RwLock<Vec<CustomBrushTip>> {
    CUSTOM_TIPS.get_or_init(|| RwLock::new(Vec::new()))
}

pub fn list_custom_tips() -> Vec<(u32, String, String)> {
    tip_store()
        .read()
        .map(|v| v.iter().map(|t| (t.id, t.name.clone(), t.path.clone())).collect())
        .unwrap_or_default()
}

pub fn custom_tip_by_id(id: u32) -> Option<CustomBrushTip> {
    tip_store()
        .read()
        .ok()
        .and_then(|v| v.iter().find(|t| t.id == id).cloned())
}

/// Loads a custom brush tip from either a GIMP/Krita `.gbr` (v1 or v2) file OR any `.png`/`.jpg`/`.webp` image!
/// - For grayscale images/masks: dark pixels = opaque ink (Krita `.gbr` convention), OR if image has alpha
///   channel variation, uses alpha directly!
pub fn load_custom_tip_from_path(path: &Path) -> Result<u32, String> {
    let path_str = path.display().to_string();
    // Reuse already-loaded tip if same path
    if let Ok(store) = tip_store().read() {
        if let Some(existing) = store.iter().find(|t| t.path == path_str) {
            return Ok(existing.id);
        }
    }

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let (name, width, height, alpha) = if ext == "gbr" {
        parse_gbr_file(path)?
    } else {
        parse_image_tip_file(path)?
    };

    let mut store = tip_store().write().map_err(|_| "Tip store lock poisoned".to_string())?;
    let next_id = store.iter().map(|t| t.id).max().unwrap_or(0) + 1;
    store.push(CustomBrushTip {
        id: next_id,
        name,
        path: path_str,
        width,
        height,
        alpha,
    });
    Ok(next_id)
}

/// Native parser for GIMP / Krita `.gbr` binary brush tips (v1 and v2)!
pub fn parse_gbr_bytes(bytes: &[u8], fallback_name: &str) -> Result<(String, u32, u32, Vec<f32>), String> {
    if bytes.len() < 24 {
        return Err("Invalid .gbr file (too short)".into());
    }
    let read_u32 = |off: usize| -> u32 {
        u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
    };
    let header_size = read_u32(0) as usize;
    let version = read_u32(4);
    let width = read_u32(8);
    let height = read_u32(12);
    let bpp = read_u32(16);

    if (version != 1 && version != 2) || width == 0 || height == 0 || width > 2048 || height > 2048 {
        return Err(format!("Unsupported .gbr header (v={version}, {width}x{height}, bpp={bpp})"));
    }
    if header_size > bytes.len() || header_size < 20 {
        return Err("Corrupt .gbr header size".into());
    }
    let name_start = if version == 2 { 28 } else { 20 };
    let name = if header_size > name_start {
        let raw = &bytes[name_start..header_size];
        let trimmed = raw.split(|&b| b == 0).next().unwrap_or(raw);
        let s = String::from_utf8_lossy(trimmed).trim().to_string();
        if s.is_empty() { fallback_name.to_string() } else { s }
    } else {
        fallback_name.to_string()
    };

    let data = &bytes[header_size..];
    let n = (width as usize) * (height as usize);
    let mut alpha = vec![0.0f32; n];
    match bpp {
        1 => {
            if data.len() < n {
                return Err("Truncated 8-bit .gbr pixel data".into());
            }
            for i in 0..n {
                alpha[i] = data[i] as f32 / 255.0;
            }
        }
        4 => {
            if data.len() < n * 4 {
                return Err("Truncated RGBA .gbr pixel data".into());
            }
            for i in 0..n {
                alpha[i] = data[i * 4 + 3] as f32 / 255.0;
            }
        }
        _ => return Err(format!("Unsupported .gbr bytes-per-pixel: {bpp}")),
    }
    Ok((name, width, height, alpha))
}

fn parse_gbr_file(path: &Path) -> Result<(String, u32, u32, Vec<f32>), String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed reading .gbr: {e}"))?;
    let fallback = path.file_stem().and_then(|s| s.to_str()).unwrap_or("GBR Tip");
    parse_gbr_bytes(&bytes, fallback)
}

fn parse_image_tip_file(path: &Path) -> Result<(String, u32, u32, Vec<f32>), String> {
    let dyn_img = image::open(path).map_err(|e| format!("Failed opening brush tip image: {e}"))?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let raw = rgba.into_raw();
    let n = (w as usize) * (h as usize);
    let has_alpha_variation = raw.chunks_exact(4).any(|px| px[3] < 245);
    let mut alpha = vec![0.0f32; n];
    if has_alpha_variation {
        for i in 0..n {
            alpha[i] = raw[i * 4 + 3] as f32 / 255.0;
        }
    } else {
        // Grayscale stamp (black ink on white background -> invert luminance, or white on black if border is dark!)
        let border_lum = (0.299 * raw[0] as f32 + 0.587 * raw[1] as f32 + 0.114 * raw[2] as f32) / 255.0;
        let invert = border_lum > 0.5;
        for i in 0..n {
            let p = i * 4;
            let lum = (0.299 * raw[p] as f32 + 0.587 * raw[p + 1] as f32 + 0.114 * raw[p + 2] as f32) / 255.0;
            alpha[i] = if invert { 1.0 - lum } else { lum };
        }
    }
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("PNG Tip").to_string();
    Ok((name, w, h, alpha))
}

#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash21(x: f32, y: f32) -> f32 {
    let h = (x * 127.1 + y * 311.7).sin() * 43758.5453;
    h - h.floor()
}

#[inline]
fn value_noise(x: f32, y: f32) -> f32 {
    let ix = x.floor();
    let iy = y.floor();
    let fx = x - ix;
    let fy = y - iy;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash21(ix, iy);
    let b = hash21(ix + 1.0, iy);
    let c = hash21(ix, iy + 1.0);
    let d = hash21(ix + 1.0, iy + 1.0);
    (a * (1.0 - ux) + b * ux) * (1.0 - uy) + (c * (1.0 - ux) + d * ux) * uy
}

/// Evaluates the normalized brush tip density in `0.0..=1.0` at local tip coordinates `(nx, ny)` in `[-1..=1]`,
/// where `(nx, ny)` has ALREADY been rotated and aspect-ratio scaled!
#[inline]
pub fn eval_tip_alpha(
    tip: BrushTipKind,
    nx: f32,
    ny: f32,
    hardness: f32,
    seed: f32,
    custom_tip: Option<&CustomBrushTip>,
) -> f32 {
    let d2 = nx * nx + ny * ny;
    if d2 >= 1.0 {
        return 0.0;
    }
    let d = d2.sqrt();

    match tip {
        BrushTipKind::SoftRound => {
            // True Krita / Photoshop Butter-Smooth Photographic Airbrush Falloff!
            // C1-continuous everywhere: wide silky Gaussian skirt * quintic (1 - t^2)^2 window
            // so value AND slope hit 0.0 cleanly at d = 1.0 with ZERO rim halo or inflection kink!
            let h = hardness.clamp(0.0, 0.98);
            let inner = h.powf(1.35) * 0.95;
            if d <= inner {
                1.0
            } else {
                let t = ((d - inner) / (1.0 - inner).max(1e-4)).clamp(0.0, 1.0);
                let u = 1.0 - t * t;
                // Wide photographic airbrush bell: exp(-2.2 * t^2) * (1 - t^2)^2
                let airbrush = (-2.2 * t * t).exp() * u * u;
                // Smooth firm edge as hardness approaches 1.0
                let firm = 1.0 - smoothstep(0.0, 1.0, t);
                let h_mix = h * h;
                (airbrush * (1.0 - h_mix) + firm * h_mix).clamp(0.0, 1.0)
            }
        }
        BrushTipKind::HardRound => {
            let inner = hardness.clamp(0.55, 0.98);
            if d <= inner { 1.0 } else { 1.0 - smoothstep(inner, 1.0, d) }
        }
        BrushTipKind::OvalFlat => {
            let inner = hardness.clamp(0.25, 0.95);
            if d <= inner { 1.0 } else { 1.0 - smoothstep(inner, 1.0, d) }
        }
        BrushTipKind::TexturePore => {
            // Organic skin micro-pore / fine film-grain stipple!
            let env = 1.0 - smoothstep(0.25, 1.0, d);
            let n1 = value_noise(nx * 14.0 + seed * 17.3, ny * 14.0 + seed * 29.1);
            let n2 = value_noise(nx * 29.0 - seed * 11.7, ny * 29.0 + seed * 7.4);
            let pore = smoothstep(0.46, 0.82, n1 * 0.55 + n2 * 0.45);
            (env * pore * 1.15).clamp(0.0, 1.0)
        }
        BrushTipKind::BristleFan => {
            // Multi-bristle hair / studio brush strands aligned along local X!
            let env = 1.0 - smoothstep(0.35, 1.0, d);
            let strand_wave = ((ny * 22.0 + seed * 5.0).sin() * 0.5 + 0.5).powf(1.8);
            let sub_strand = ((ny * 47.0 - seed * 9.0).cos() * 0.5 + 0.5).powf(2.2);
            let grain = value_noise(nx * 6.0 + seed, ny * 28.0);
            let bristles = (strand_wave * 0.65 + sub_strand * 0.35) * (0.55 + 0.45 * grain);
            (env * smoothstep(0.18, 0.72, bristles)).clamp(0.0, 1.0)
        }
        BrushTipKind::ChalkGrain => {
            // Soft matte studio paper / pastel chalk grain
            let env = 1.0 - smoothstep(hardness.clamp(0.0, 0.75), 1.0, d);
            let n1 = value_noise(nx * 9.5 + seed * 13.0, ny * 9.5 - seed * 19.0);
            let n2 = value_noise(nx * 21.0 + seed * 3.1, ny * 21.0 + seed * 5.7);
            let tex = smoothstep(0.26, 0.78, n1 * 0.62 + n2 * 0.38);
            (env * (0.25 + 0.75 * tex)).clamp(0.0, 1.0)
        }
        BrushTipKind::Custom => {
            if let Some(ct) = custom_tip {
                let u = ((nx + 1.0) * 0.5).clamp(0.0, 1.0);
                let v = ((ny + 1.0) * 0.5).clamp(0.0, 1.0);
                let fx = u * (ct.width.saturating_sub(1)) as f32;
                let fy = v * (ct.height.saturating_sub(1)) as f32;
                let x0 = fx.floor() as usize;
                let y0 = fy.floor() as usize;
                let x1 = (x0 + 1).min(ct.width.saturating_sub(1) as usize);
                let y1 = (y0 + 1).min(ct.height.saturating_sub(1) as usize);
                let tx = fx - x0 as f32;
                let ty = fy - y0 as f32;
                let w = ct.width as usize;
                let a00 = ct.alpha[y0 * w + x0];
                let a10 = ct.alpha[y0 * w + x1];
                let a01 = ct.alpha[y1 * w + x0];
                let a11 = ct.alpha[y1 * w + x1];
                let top = a00 * (1.0 - tx) + a10 * tx;
                let bot = a01 * (1.0 - tx) + a11 * tx;
                (top * (1.0 - ty) + bot * ty).clamp(0.0, 1.0)
            } else {
                // Fallback to SoftRound if no custom tip is loaded yet
                let inner = hardness.clamp(0.0, 0.96);
                if d <= inner { 1.0 } else { 1.0 - smoothstep(inner, 1.0, d) }
            }
        }
    }
}
