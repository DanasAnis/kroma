//! `mod-brush` — Milestone 7: Advanced Krita-DNA Brush Engine for Kroma!
//!
//! Pure Rust (zero UI dependency!), supporting:
//! - Procedural tips (`SoftRound`, `HardRound`, `TexturePore`, `BristleFan`, `ChalkGrain`, `OvalFlat`)
//!   AND custom `.png` / GIMP-Krita `.gbr` tips (`tips.rs`)
//! - **Sparse 64×64-Tile 32-bit Float Per-Stroke Accumulator** (Krita **Wash Mode** & **Build-Up Mode**)
//!   with spacing-normalized airbrush flow + **TPDF Dithering** into 8-bit -> genuine butter-smooth
//!   photographic airbrush with ZERO concentric 8-bit rings, ZERO hard outer cliff, and ZERO scalloped beads!
//! - True Krita **Color Smudge / Wet Paint Blending** (`smudge_rate` + `color_rate`) in 8/16/32-bit!
//! - Full Selection & Transparency Mask awareness
//! - 10 Studio-Tuned Presets + Custom JSON Preset persistence (`presets.rs`)

pub mod presets;
pub mod tips;

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use kroma_core::{BrushParams, BrushTipKind, Document, ModuleMeta, ToolModule};
use rayon::prelude::*;
pub use presets::{builtin_presets, load_all_presets, render_stroke_preview, save_custom_presets, BrushCategory, BrushPreset};
pub use tips::{custom_tip_by_id, list_custom_tips, load_custom_tip_from_path, CustomBrushTip};

const TILE_SZ: usize = 64;

#[derive(Clone, Debug)]
struct StrokeTile {
    /// Pre-stroke RGBA in `0.0..=1.0` (`TILE_SZ * TILE_SZ * 4`, or empty when `editing_mask == true`).
    orig_rgba: Vec<f32>,
    /// Pre-stroke mask in `0.0..=1.0` (`TILE_SZ * TILE_SZ`, or empty when `editing_mask == false`).
    orig_mask: Vec<f32>,
    /// Pure 32-bit float stroke density accumulated across all dabs in this stroke (`0.0..=1.0`).
    density: Vec<f32>,
}

#[derive(Clone, Debug)]
struct StrokeAccumulator {
    layer_id: u64,
    editing_mask: bool,
    width: u32,
    height: u32,
    tiles: HashMap<(u32, u32), StrokeTile>,
}

/// Holds the active Color Smudge pigment pickup, exact sub-pixel dab spacing remainder,
/// AND the sparse 64×64-tile 32-bit float Wash/Build-Up stroke accumulator!
#[derive(Clone, Debug, Default)]
pub struct StrokeRuntime {
    pub smudge: Option<SmudgeCarry>,
    /// Accumulated pixel distance since last stamped dab (eliminates double-stamping & scalloped rings!).
    pub dist_carry: f32,
    pub started: bool,
    accum: Option<StrokeAccumulator>,
}

#[derive(Clone, Copy, Debug)]
pub struct SmudgeCarry {
    pub rgb: [f32; 3],
    pub alpha: f32,
}

static GLOBAL_STROKE_STATE: OnceLock<Mutex<StrokeRuntime>> = OnceLock::new();

/// Call at the start/end of every brush stroke so dab spacing, Wash accumulator & Color Smudge start fresh!
pub fn reset_smudge_carry() {
    if let Ok(mut guard) = GLOBAL_STROKE_STATE.get_or_init(|| Mutex::new(StrokeRuntime::default())).lock() {
        *guard = StrokeRuntime::default();
    }
}

#[inline]
fn fast_hash(mut x: u64) -> f32 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ceb9fe1a85ec53);
    x ^= x >> 33;
    ((x >> 40) as f32) / ((1u64 << 24) as f32)
}

/// Subtle triangular-PDF dither in `[-0.5, +0.5]` LSB so 8-bit soft airbrush fades have ZERO concentric rings!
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

/// Samples the weighted average RGBA under `(cx, cy)` on the active Paint layer for Color Smudge pickup!
fn sample_layer_footprint(doc: &Document, cx: f32, cy: f32, radius: f32) -> SmudgeCarry {
    let Some(layer) = doc.active_layer_ref() else {
        return SmudgeCarry { rgb: [0.5, 0.5, 0.5], alpha: 0.0 };
    };
    if !layer.is_paint() {
        return SmudgeCarry { rgb: [0.5, 0.5, 0.5], alpha: 0.0 };
    }
    let w = layer.pixels.width as i32;
    let h = layer.pixels.height as i32;
    let r = (radius * 0.65).clamp(1.5, 36.0);
    let step = ((r / 5.0).floor() as i32).max(1);
    let x0 = ((cx - r).floor() as i32).max(0);
    let y0 = ((cy - r).floor() as i32).max(0);
    let x1 = ((cx + r).ceil() as i32).min(w - 1);
    let y1 = ((cy + r).ceil() as i32).min(h - 1);
    let r2 = r * r;

    let mut sum_r = 0.0f32;
    let mut sum_g = 0.0f32;
    let mut sum_b = 0.0f32;
    let mut sum_a = 0.0f32;
    let mut sum_w = 0.0f32;
    let mut sum_aw = 0.0f32;
    let lw = layer.pixels.width as usize;

    let mut y = y0;
    while y <= y1 {
        let dy = y as f32 + 0.5 - cy;
        let mut x = x0;
        while x <= x1 {
            let dx = x as f32 + 0.5 - cx;
            let d2 = dx * dx + dy * dy;
            if d2 <= r2 {
                let wt = 1.0 - (d2 / r2).sqrt();
                let idx = (y as usize * lw + x as usize) * 4;
                let (pr, pg, pb, pa) = if let Some(ref f) = layer.pixels.f32_data {
                    (f[idx], f[idx + 1], f[idx + 2], f[idx + 3])
                } else {
                    (
                        layer.pixels.data[idx] as f32 / 255.0,
                        layer.pixels.data[idx + 1] as f32 / 255.0,
                        layer.pixels.data[idx + 2] as f32 / 255.0,
                        layer.pixels.data[idx + 3] as f32 / 255.0,
                    )
                };
                let cw = wt * pa;
                sum_r += pr * cw;
                sum_g += pg * cw;
                sum_b += pb * cw;
                sum_aw += cw;
                sum_a += pa * wt;
                sum_w += wt;
            }
            x += step;
        }
        y += step;
    }

    if sum_aw > 1e-4 && sum_w > 1e-4 {
        SmudgeCarry {
            rgb: [sum_r / sum_aw, sum_g / sum_aw, sum_b / sum_aw],
            alpha: (sum_a / sum_w).clamp(0.0, 1.0),
        }
    } else {
        SmudgeCarry { rgb: [0.5, 0.5, 0.5], alpha: 0.0 }
    }
}

/// Direct per-dab renderer used for live Color Smudge (which reads & smears newly deposited canvas pixels!).
#[allow(clippy::too_many_arguments)]
fn stamp_smudge_dab(
    doc: &mut Document,
    cx: f32,
    cy: f32,
    r: f32,
    dab_strength: f32,
    angle_rad: f32,
    seed: f32,
    params: &BrushParams,
    custom_tip: Option<&CustomBrushTip>,
    smudge_rgb: [f32; 3],
) {
    let w = doc.width as i32;
    let h = doc.height as i32;
    let active_idx = doc.active_layer;
    let sel_slice: Option<&[u8]> = doc
        .selection
        .as_ref()
        .filter(|s| s.enabled && s.width == doc.width && s.height == doc.height)
        .map(|s| s.data.as_slice());
    let Some(layer) = doc.layers.get_mut(active_idx) else {
        return;
    };
    if !layer.is_paint() {
        return;
    }

    let x0 = ((cx - r - 1.0).floor() as i32).max(0);
    let y0 = ((cy - r - 1.0).floor() as i32).max(0);
    let x1 = ((cx + r + 1.0).ceil() as i32).min(w - 1);
    let y1 = ((cy + r + 1.0).ceil() as i32).min(h - 1);
    if x1 < x0 || y1 < y0 {
        return;
    }

    let inv_r = 1.0 / r.max(1.0);
    let inv_aspect = 1.0 / params.aspect_ratio.clamp(0.15, 1.0);
    let cos_a = (-angle_rad).cos();
    let sin_a = (-angle_rad).sin();
    let tip = params.tip;
    let hardness = params.hardness;
    let y0u = y0 as usize;
    let y1u = y1 as usize;
    let x0u = x0 as usize;
    let x1u = x1 as usize;
    let lw = layer.pixels.width as usize;
    let (sr, sg, sb) = (smudge_rgb[0], smudge_rgb[1], smudge_rgb[2]);
    let use_par = (y1u - y0u) >= 48 && (x1u - x0u) >= 48;

    if let Some(ref mut fbuf) = layer.pixels.f32_data {
        let f_slice = &mut fbuf[y0u * lw * 4..(y1u + 1) * lw * 4];
        let u_slice = &mut layer.pixels.data[y0u * lw * 4..(y1u + 1) * lw * 4];
        let process_f = |(dy, (rf, ru)): (usize, (&mut [f32], &mut [u8]))| {
            let y = y0u + dy;
            let row_dy = (y as f32 + 0.5) - cy;
            for x in x0u..=x1u {
                let dx = (x as f32 + 0.5) - cx;
                let rx = (dx * cos_a - row_dy * sin_a) * inv_r;
                let ry = (dx * sin_a + row_dy * cos_a) * inv_r * inv_aspect;
                let tip_a = tips::eval_tip_alpha(tip, rx, ry, hardness, seed, custom_tip);
                if tip_a <= 1e-4 { continue; }
                let sel_w = sel_slice.map_or(1.0, |s| s[y * lw + x] as f32 / 255.0);
                if sel_w <= 0.001 { continue; }
                let a = (tip_a * dab_strength * sel_w).clamp(0.0, 1.0);
                let p = x * 4;
                let da = rf[p + 3];
                let out_a = a + da * (1.0 - a);
                if out_a <= 1e-5 { continue; }
                let inv_a = 1.0 / out_a;
                let nr = ((sr * a + rf[p] * da * (1.0 - a)) * inv_a).clamp(0.0, 1.0);
                let ng = ((sg * a + rf[p + 1] * da * (1.0 - a)) * inv_a).clamp(0.0, 1.0);
                let nb = ((sb * a + rf[p + 2] * da * (1.0 - a)) * inv_a).clamp(0.0, 1.0);
                rf[p] = nr;
                rf[p + 1] = ng;
                rf[p + 2] = nb;
                rf[p + 3] = out_a.clamp(0.0, 1.0);
                ru[p] = (nr * 255.0 + 0.5 + tpdf_dither(x, y, 0)).clamp(0.0, 255.0) as u8;
                ru[p + 1] = (ng * 255.0 + 0.5 + tpdf_dither(x, y, 1)).clamp(0.0, 255.0) as u8;
                ru[p + 2] = (nb * 255.0 + 0.5 + tpdf_dither(x, y, 2)).clamp(0.0, 255.0) as u8;
                ru[p + 3] = (rf[p + 3] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            }
        };
        if use_par {
            f_slice.par_chunks_mut(lw * 4).zip(u_slice.par_chunks_mut(lw * 4)).enumerate().for_each(process_f);
        } else {
            f_slice.chunks_mut(lw * 4).zip(u_slice.chunks_mut(lw * 4)).enumerate().for_each(process_f);
        }
    } else {
        let u_slice = &mut layer.pixels.data[y0u * lw * 4..(y1u + 1) * lw * 4];
        let process_u = |(dy, ru): (usize, &mut [u8])| {
            let y = y0u + dy;
            let row_dy = (y as f32 + 0.5) - cy;
            for x in x0u..=x1u {
                let dx = (x as f32 + 0.5) - cx;
                let rx = (dx * cos_a - row_dy * sin_a) * inv_r;
                let ry = (dx * sin_a + row_dy * cos_a) * inv_r * inv_aspect;
                let tip_a = tips::eval_tip_alpha(tip, rx, ry, hardness, seed, custom_tip);
                if tip_a <= 1e-4 { continue; }
                let sel_w = sel_slice.map_or(1.0, |s| s[y * lw + x] as f32 / 255.0);
                if sel_w <= 0.001 { continue; }
                let a = (tip_a * dab_strength * sel_w).clamp(0.0, 1.0);
                let p = x * 4;
                let da = ru[p + 3] as f32 / 255.0;
                let out_a = a + da * (1.0 - a);
                if out_a <= 1e-5 { continue; }
                let inv_a = 1.0 / out_a;
                let dr = ru[p] as f32 / 255.0;
                let dg = ru[p + 1] as f32 / 255.0;
                let db = ru[p + 2] as f32 / 255.0;
                let nr = ((sr * a + dr * da * (1.0 - a)) * inv_a).clamp(0.0, 1.0);
                let ng = ((sg * a + dg * da * (1.0 - a)) * inv_a).clamp(0.0, 1.0);
                let nb = ((sb * a + db * da * (1.0 - a)) * inv_a).clamp(0.0, 1.0);
                ru[p] = (nr * 255.0 + 0.5 + tpdf_dither(x, y, 0)).clamp(0.0, 255.0) as u8;
                ru[p + 1] = (ng * 255.0 + 0.5 + tpdf_dither(x, y, 1)).clamp(0.0, 255.0) as u8;
                ru[p + 2] = (nb * 255.0 + 0.5 + tpdf_dither(x, y, 2)).clamp(0.0, 255.0) as u8;
                ru[p + 3] = (out_a.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            }
        };
        if use_par {
            u_slice.par_chunks_mut(lw * 4).enumerate().for_each(process_u);
        } else {
            u_slice.chunks_mut(lw * 4).enumerate().for_each(process_u);
        }
    }
}

#[derive(Clone, Copy)]
struct PendingDab {
    cx: f32,
    cy: f32,
    inv_r: f32,
    cos_a: f32,
    sin_a: f32,
    opacity: f32,
    step_flow: f32,
    is_peak_wash: bool,
    seed: f32,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

/// Batches ALL dabs in a segment through a Sparse 64×64-Tile 32-bit Float Stroke Accumulator
/// (Krita Wash Mode & Build-Up Mode) + TPDF Dither -> 100% butter-smooth airbrush with ZERO 8-bit rings!
fn apply_dabs_accumulated(
    doc: &mut Document,
    dabs: &[PendingDab],
    params: &BrushParams,
    erase: bool,
    custom_tip: Option<&CustomBrushTip>,
    state: &mut StrokeRuntime,
) {
    if dabs.is_empty() {
        return;
    }
    let w = doc.width as usize;
    let h = doc.height as usize;
    if w == 0 || h == 0 {
        return;
    }
    let editing_mask = doc.editing_mask;
    let active_idx = doc.active_layer;

    // Validate target layer before borrowing
    let (layer_id, valid_target) = match doc.layers.get(active_idx) {
        Some(l) => (
            l.id,
            if editing_mask { l.mask.is_some() } else { l.is_paint() },
        ),
        None => return,
    };
    if !valid_target {
        return;
    }

    // Compute union bounding box of all dabs in this segment
    let mut bx0 = w;
    let mut by0 = h;
    let mut bx1 = 0usize;
    let mut by1 = 0usize;
    for d in dabs {
        bx0 = bx0.min(d.x0);
        by0 = by0.min(d.y0);
        bx1 = bx1.max(d.x1);
        by1 = by1.max(d.y1);
    }
    if bx0 > bx1 || by0 > by1 || bx0 >= w || by0 >= h {
        return;
    }
    bx1 = bx1.min(w - 1);
    by1 = by1.min(h - 1);

    // Ensure matching StrokeAccumulator exists
    let need_reset = state.accum.as_ref().is_none_or(|a| {
        a.layer_id != layer_id
            || a.editing_mask != editing_mask
            || a.width != doc.width
            || a.height != doc.height
    });
    if need_reset {
        state.accum = Some(StrokeAccumulator {
            layer_id,
            editing_mask,
            width: doc.width,
            height: doc.height,
            tiles: HashMap::new(),
        });
    }
    let accum = state.accum.as_mut().unwrap();

    let tx0 = (bx0 / TILE_SZ) as u32;
    let ty0 = (by0 / TILE_SZ) as u32;
    let tx1 = (bx1 / TILE_SZ) as u32;
    let ty1 = (by1 / TILE_SZ) as u32;

    // Split-borrow selection & target layer (ZERO full-image clone!)
    let sel_slice: Option<&[u8]> = doc
        .selection
        .as_ref()
        .filter(|s| s.enabled && s.width == doc.width && s.height == doc.height)
        .map(|s| s.data.as_slice());
    let Some(layer) = doc.layers.get_mut(active_idx) else {
        return;
    };

    // 1. Lazily snapshot ONLY newly touched 64×64 tiles from pre-stroke pixels/mask!
    for ty in ty0..=ty1 {
        let py0 = (ty as usize) * TILE_SZ;
        let py1 = (py0 + TILE_SZ).min(h);
        for tx in tx0..=tx1 {
            let px0 = (tx as usize) * TILE_SZ;
            let px1 = (px0 + TILE_SZ).min(w);
            accum.tiles.entry((tx, ty)).or_insert_with(|| {
                if editing_mask {
                    let mut orig_mask = vec![0.0f32; TILE_SZ * TILE_SZ];
                    if let Some(ref mask) = layer.mask {
                        let mw = mask.width as usize;
                        for y in py0..py1 {
                            let ly = y - py0;
                            for x in px0..px1 {
                                orig_mask[ly * TILE_SZ + (x - px0)] = mask.data[y * mw + x] as f32 / 255.0;
                            }
                        }
                    }
                    StrokeTile {
                        orig_rgba: Vec::new(),
                        orig_mask,
                        density: vec![0.0f32; TILE_SZ * TILE_SZ],
                    }
                } else {
                    let mut orig_rgba = vec![0.0f32; TILE_SZ * TILE_SZ * 4];
                    let lw = layer.pixels.width as usize;
                    if let Some(ref fbuf) = layer.pixels.f32_data {
                        for y in py0..py1 {
                            let ly = y - py0;
                            for x in px0..px1 {
                                let si = (y * lw + x) * 4;
                                let di = (ly * TILE_SZ + (x - px0)) * 4;
                                orig_rgba[di..di + 4].copy_from_slice(&fbuf[si..si + 4]);
                            }
                        }
                    } else {
                        for y in py0..py1 {
                            let ly = y - py0;
                            for x in px0..px1 {
                                let si = (y * lw + x) * 4;
                                let di = (ly * TILE_SZ + (x - px0)) * 4;
                                orig_rgba[di] = layer.pixels.data[si] as f32 / 255.0;
                                orig_rgba[di + 1] = layer.pixels.data[si + 1] as f32 / 255.0;
                                orig_rgba[di + 2] = layer.pixels.data[si + 2] as f32 / 255.0;
                                orig_rgba[di + 3] = layer.pixels.data[si + 3] as f32 / 255.0;
                            }
                        }
                    }
                    StrokeTile {
                        orig_rgba,
                        orig_mask: Vec::new(),
                        density: vec![0.0f32; TILE_SZ * TILE_SZ],
                    }
                }
            });
        }
    }

    // 2. Accumulate all dabs into touched tiles in pure 32-bit float (Rayon-parallel across tiles!)
    let inv_aspect = 1.0 / params.aspect_ratio.clamp(0.15, 1.0);
    let tip = params.tip;
    let hardness = params.hardness;
    let wash_mode = params.wash_mode;

    let mut active_tiles: Vec<((u32, u32), &mut StrokeTile)> = accum
        .tiles
        .iter_mut()
        .filter(|(&(tx, ty), _)| tx >= tx0 && tx <= tx1 && ty >= ty0 && ty <= ty1)
        .map(|(&k, v)| (k, v))
        .collect();

    let update_tile = |((tx, ty), tile): &mut ((u32, u32), &mut StrokeTile)| {
        let px0 = (*tx as usize) * TILE_SZ;
        let py0 = (*ty as usize) * TILE_SZ;
        let px1 = (px0 + TILE_SZ - 1).min(w - 1);
        let py1 = (py0 + TILE_SZ - 1).min(h - 1);

        for d in dabs {
            if d.x1 < px0 || d.x0 > px1 || d.y1 < py0 || d.y0 > py1 {
                continue;
            }
            let sx0 = d.x0.max(px0);
            let sy0 = d.y0.max(py0);
            let sx1 = d.x1.min(px1);
            let sy1 = d.y1.min(py1);

            for y in sy0..=sy1 {
                let row_dy = (y as f32 + 0.5) - d.cy;
                let ly = y - py0;
                let t_row = ly * TILE_SZ;
                for x in sx0..=sx1 {
                    let dx = (x as f32 + 0.5) - d.cx;
                    let rx = (dx * d.cos_a - row_dy * d.sin_a) * d.inv_r;
                    let ry = (dx * d.sin_a + row_dy * d.cos_a) * d.inv_r * inv_aspect;
                    let tip_a = tips::eval_tip_alpha(tip, rx, ry, hardness, d.seed, custom_tip);
                    if tip_a <= 1e-5 {
                        continue;
                    }
                    let sel_w = sel_slice.map_or(1.0, |s| s[y * w + x] as f32 / 255.0);
                    if sel_w <= 0.001 {
                        continue;
                    }
                    let idx = t_row + (x - px0);
                    let d_old = tile.density[idx];
                    let d_new = if wash_mode {
                        if d.is_peak_wash {
                            // True Krita Wash Mode at 100% Flow: exact pure Gaussian cross-section, ZERO thickening!
                            d_old.max((tip_a * d.opacity * sel_w).clamp(0.0, 1.0))
                        } else {
                            // Butter-Smooth Airbrush Wash: pure f32 spray accumulation capped cleanly at Opacity!
                            let cap = (d.opacity * sel_w).clamp(0.0, 1.0);
                            let headroom = (cap - d_old).max(0.0);
                            (d_old + headroom * (tip_a * d.step_flow).clamp(0.0, 1.0)).clamp(0.0, 1.0)
                        }
                    } else {
                        // Build-Up Glaze Mode (still pure f32 + TPDF dither -> zero 8-bit rings!)
                        let dab_a = (tip_a * d.step_flow * d.opacity * sel_w).clamp(0.0, 1.0);
                        (d_old + (1.0 - d_old) * dab_a).clamp(0.0, 1.0)
                    };
                    tile.density[idx] = d_new;
                }
            }
        }
    };

    if active_tiles.len() >= 4 {
        active_tiles.par_iter_mut().for_each(update_tile);
    } else {
        active_tiles.iter_mut().for_each(update_tile);
    }

    // 3. Composite each touched tile ONCE from pre-stroke f32 snapshot + accumulated f32 density
    //    with subtle TPDF dithering into 8-bit (ZERO banding, ZERO rings, ZERO dark cutoff cliff!)
    if editing_mask {
        if let Some(ref mut mask) = layer.mask {
            let mw = mask.width as usize;
            let target_val: f32 = if erase {
                0.0
            } else {
                (0.299 * params.color[0] as f32
                    + 0.587 * params.color[1] as f32
                    + 0.114 * params.color[2] as f32)
                    / 255.0
            };
            for ((tx, ty), tile) in &active_tiles {
                let px0 = (*tx as usize) * TILE_SZ;
                let py0 = (*ty as usize) * TILE_SZ;
                let px1 = (px0 + TILE_SZ).min(w);
                let py1 = (py0 + TILE_SZ).min(h);
                for y in py0..py1 {
                    let ly = y - py0;
                    for x in px0..px1 {
                        let ti = ly * TILE_SZ + (x - px0);
                        let a = tile.density[ti];
                        if a <= 1e-6 {
                            continue;
                        }
                        let orig = tile.orig_mask[ti];
                        let out = orig * (1.0 - a) + target_val * a;
                        mask.data[y * mw + x] = (out.clamp(0.0, 1.0) * 255.0 + 0.5 + tpdf_dither(x, y, 0)).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
        return;
    }

    let sr = params.color[0] as f32 / 255.0;
    let sg = params.color[1] as f32 / 255.0;
    let sb = params.color[2] as f32 / 255.0;
    let lw = layer.pixels.width as usize;
    let has_f32 = layer.pixels.f32_data.is_some();

    // Compute per-tile composited pixels in parallel, then blit rows cleanly!
    let tile_results: Vec<(usize, usize, usize, usize, Vec<u8>, Option<Vec<f32>>)> = active_tiles
        .par_iter()
        .map(|((tx, ty), tile)| {
            let px0 = (*tx as usize) * TILE_SZ;
            let py0 = (*ty as usize) * TILE_SZ;
            let px1 = (px0 + TILE_SZ).min(w);
            let py1 = (py0 + TILE_SZ).min(h);
            let tw = px1 - px0;
            let th = py1 - py0;
            let mut u_out = vec![0u8; tw * th * 4];
            let mut f_out = has_f32.then(|| vec![0.0f32; tw * th * 4]);

            for ly in 0..th {
                let y = py0 + ly;
                for lx in 0..tw {
                    let x = px0 + lx;
                    let ti = ly * TILE_SZ + lx;
                    let oi = ti * 4;
                    let dst = (ly * tw + lx) * 4;
                    let a = tile.density[ti];
                    let (or, og, ob, oa) = (
                        tile.orig_rgba[oi],
                        tile.orig_rgba[oi + 1],
                        tile.orig_rgba[oi + 2],
                        tile.orig_rgba[oi + 3],
                    );
                    let (nr, ng, nb, na) = if a <= 1e-6 {
                        (or, og, ob, oa)
                    } else if erase {
                        (or, og, ob, (oa * (1.0 - a)).clamp(0.0, 1.0))
                    } else {
                        let out_a = (a + oa * (1.0 - a)).clamp(0.0, 1.0);
                        if out_a <= 1e-6 {
                            (or, og, ob, 0.0)
                        } else {
                            let inv_a = 1.0 / out_a;
                            (
                                ((sr * a + or * oa * (1.0 - a)) * inv_a).clamp(0.0, 1.0),
                                ((sg * a + og * oa * (1.0 - a)) * inv_a).clamp(0.0, 1.0),
                                ((sb * a + ob * oa * (1.0 - a)) * inv_a).clamp(0.0, 1.0),
                                out_a,
                            )
                        }
                    };
                    if let Some(ref mut fb) = f_out {
                        fb[dst] = nr;
                        fb[dst + 1] = ng;
                        fb[dst + 2] = nb;
                        fb[dst + 3] = na;
                    }
                    if a <= 1e-6 {
                        u_out[dst] = (nr * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        u_out[dst + 1] = (ng * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        u_out[dst + 2] = (nb * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        u_out[dst + 3] = (na * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    } else {
                        // Subtle TPDF dither eliminates 100% of 8-bit concentric banding on smooth studio backdrops!
                        u_out[dst] = (nr * 255.0 + 0.5 + tpdf_dither(x, y, 0)).clamp(0.0, 255.0) as u8;
                        u_out[dst + 1] = (ng * 255.0 + 0.5 + tpdf_dither(x, y, 1)).clamp(0.0, 255.0) as u8;
                        u_out[dst + 2] = (nb * 255.0 + 0.5 + tpdf_dither(x, y, 2)).clamp(0.0, 255.0) as u8;
                        u_out[dst + 3] = (na * 255.0 + 0.5 + tpdf_dither(x, y, 3)).clamp(0.0, 255.0) as u8;
                    }
                }
            }
            (px0, py0, tw, th, u_out, f_out)
        })
        .collect();

    for (px0, py0, tw, th, u_out, f_out) in tile_results {
        for ly in 0..th {
            let y = py0 + ly;
            let s_off = ly * tw * 4;
            let d_off = (y * lw + px0) * 4;
            layer.pixels.data[d_off..d_off + tw * 4].copy_from_slice(&u_out[s_off..s_off + tw * 4]);
            if let (Some(ref mut dst_f), Some(ref src_f)) = (&mut layer.pixels.f32_data, &f_out) {
                dst_f[d_off..d_off + tw * 4].copy_from_slice(&src_f[s_off..s_off + tw * 4]);
            }
        }
    }
}

/// Exact distance-accumulated segment renderer (ZERO double-stamping, ZERO scalloped dab rings,
/// true 32-bit float Wash-mode accumulation with TPDF dither!)
pub fn paint_segment_with_state(
    doc: &mut Document,
    from: [f32; 2],
    to: [f32; 2],
    params: &BrushParams,
    force_erase: bool,
    state: &mut StrokeRuntime,
) {
    let erase = force_erase || params.erase_mode;
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dist = (dx * dx + dy * dy).sqrt();
    let base_r = params.effective_radius();
    // Automatically keep SoftRound airbrush spacing silky-tight (<= 0.08) so huge brushes never bead!
    let eff_spacing = if params.tip == BrushTipKind::SoftRound && params.hardness < 0.35 && params.smudge_rate <= 0.01 {
        params.spacing.min(0.08).clamp(0.05, 2.0)
    } else {
        params.spacing.clamp(0.05, 2.0)
    };
    let spacing_px = (base_r * eff_spacing).max(1.0);
    let stroke_ang = if dist > 0.5 { dy.atan2(dx) } else { 0.0 };
    let base_angle = params.angle_deg.to_radians() + if params.follow_direction { stroke_ang } else { 0.0 };
    let base_opacity = params.effective_opacity();
    let base_flow = params.effective_flow();
    let base_strength = params.effective_dab_strength();

    let custom_tip = if params.tip == BrushTipKind::Custom && params.custom_tip_id > 0 {
        tips::custom_tip_by_id(params.custom_tip_id)
    } else {
        None
    };

    let fg = [
        params.color[0] as f32 / 255.0,
        params.color[1] as f32 / 255.0,
        params.color[2] as f32 / 255.0,
    ];
    let use_smudge = !erase && !doc.editing_mask && params.smudge_rate > 0.01;

    // Collect exact evenly-spaced dab positions along `(from -> to)` using `state.dist_carry`!
    let mut dab_positions: Vec<[f32; 2]> = Vec::new();
    if !state.started {
        state.started = true;
        state.dist_carry = 0.0;
        dab_positions.push(from);
    }
    if dist > 1e-4 {
        let mut cursor = spacing_px - state.dist_carry;
        while cursor <= dist {
            let t = (cursor / dist).clamp(0.0, 1.0);
            dab_positions.push([from[0] + dx * t, from[1] + dy * t]);
            cursor += spacing_px;
        }
        state.dist_carry = (dist - (cursor - spacing_px)).clamp(0.0, spacing_px);
    }
    if dab_positions.is_empty() {
        return;
    }

    if use_smudge {
        for (i, &[raw_px, raw_py]) in dab_positions.iter().enumerate() {
            let mut px = raw_px;
            let mut py = raw_py;
            let h_in = ((px.to_bits() as u64) << 32) ^ (py.to_bits() as u64) ^ (i as u64).wrapping_mul(0x9e3779b97f4a7c15);
            let r1 = fast_hash(h_in);
            let r2 = fast_hash(h_in.wrapping_add(1));
            let r3 = fast_hash(h_in.wrapping_add(2));
            let r4 = fast_hash(h_in.wrapping_add(3));
            if params.scatter > 0.001 {
                let sc_r = params.scatter * base_r * r1;
                let sc_ang = r2 * std::f32::consts::TAU;
                px += sc_ang.cos() * sc_r;
                py += sc_ang.sin() * sc_r;
            }
            let dab_r = (base_r * (1.0 - params.size_jitter.clamp(0.0, 0.85) * r3)).max(1.0);
            let dab_str = (base_strength * (1.0 - params.opacity_jitter.clamp(0.0, 0.85) * r4)).clamp(0.003, 1.0);
            let dab_angle = base_angle + (r1 - 0.5) * std::f32::consts::TAU * params.angle_jitter.clamp(0.0, 1.0);

            let sampled = sample_layer_footprint(doc, px, py, dab_r);
            let carry = match state.smudge {
                Some(prev) => {
                    let sr = params.smudge_rate.clamp(0.0, 0.98);
                    if sampled.alpha > 0.02 {
                        let mixed = [
                            prev.rgb[0] * sr + sampled.rgb[0] * (1.0 - sr),
                            prev.rgb[1] * sr + sampled.rgb[1] * (1.0 - sr),
                            prev.rgb[2] * sr + sampled.rgb[2] * (1.0 - sr),
                        ];
                        SmudgeCarry { rgb: mixed, alpha: prev.alpha.max(sampled.alpha) }
                    } else {
                        prev
                    }
                }
                None => {
                    if sampled.alpha > 0.02 {
                        sampled
                    } else {
                        SmudgeCarry { rgb: fg, alpha: 1.0 }
                    }
                }
            };
            let cr = params.color_rate.clamp(0.0, 1.0);
            let deposit = [
                carry.rgb[0] * (1.0 - cr) + fg[0] * cr,
                carry.rgb[1] * (1.0 - cr) + fg[1] * cr,
                carry.rgb[2] * (1.0 - cr) + fg[2] * cr,
            ];
            state.smudge = Some(SmudgeCarry { rgb: deposit, alpha: carry.alpha });
            stamp_smudge_dab(doc, px, py, dab_r, dab_str, dab_angle, r2 * 100.0, params, custom_tip.as_ref(), deposit);
        }
        return;
    }

    // Spacing-normalized airbrush flow so tight spacing (0.08) stays silky & gentle instead of darkening 3x!
    let spacing_norm = (eff_spacing / 0.25).clamp(0.18, 2.0);
    let w = doc.width as i32;
    let h = doc.height as i32;
    let mut pending = Vec::with_capacity(dab_positions.len());

    for (i, &[raw_px, raw_py]) in dab_positions.iter().enumerate() {
        let mut px = raw_px;
        let mut py = raw_py;
        let h_in = ((px.to_bits() as u64) << 32) ^ (py.to_bits() as u64) ^ (i as u64).wrapping_mul(0x9e3779b97f4a7c15);
        let r1 = fast_hash(h_in);
        let r2 = fast_hash(h_in.wrapping_add(1));
        let r3 = fast_hash(h_in.wrapping_add(2));
        let r4 = fast_hash(h_in.wrapping_add(3));
        if params.scatter > 0.001 {
            let sc_r = params.scatter * base_r * r1;
            let sc_ang = r2 * std::f32::consts::TAU;
            px += sc_ang.cos() * sc_r;
            py += sc_ang.sin() * sc_r;
        }
        let dab_r = (base_r * (1.0 - params.size_jitter.clamp(0.0, 0.85) * r3)).max(1.0);
        let jitter_f = 1.0 - params.opacity_jitter.clamp(0.0, 0.85) * r4;
        let dab_op = (base_opacity * jitter_f).clamp(0.005, 1.0);
        let dab_fl = (base_flow * jitter_f).clamp(0.004, 1.0);
        let is_peak_wash = dab_fl >= 0.99;
        let step_flow = if is_peak_wash {
            1.0
        } else {
            (1.0 - (1.0 - dab_fl).powf(spacing_norm)).clamp(0.002, 1.0)
        };
        let dab_angle = base_angle + (r1 - 0.5) * std::f32::consts::TAU * params.angle_jitter.clamp(0.0, 1.0);

        let x0 = ((px - dab_r - 1.0).floor() as i32).max(0);
        let y0 = ((py - dab_r - 1.0).floor() as i32).max(0);
        let x1 = ((px + dab_r + 1.0).ceil() as i32).min(w - 1);
        let y1 = ((py + dab_r + 1.0).ceil() as i32).min(h - 1);
        if x1 < x0 || y1 < y0 {
            continue;
        }
        pending.push(PendingDab {
            cx: px,
            cy: py,
            inv_r: 1.0 / dab_r.max(1.0),
            cos_a: (-dab_angle).cos(),
            sin_a: (-dab_angle).sin(),
            opacity: dab_op,
            step_flow,
            is_peak_wash,
            seed: r2 * 100.0,
            x0: x0 as usize,
            y0: y0 as usize,
            x1: x1 as usize,
            y1: y1 as usize,
        });
    }

    apply_dabs_accumulated(doc, &pending, params, erase, custom_tip.as_ref(), state);
}

/// Compatibility helper used by `presets.rs` stroke preview renderer.
pub fn paint_segment_with_smudge(
    doc: &mut Document,
    from: [f32; 2],
    to: [f32; 2],
    params: &BrushParams,
    force_erase: bool,
    smudge_carry: &mut Option<SmudgeCarry>,
) {
    let mut st = StrokeRuntime {
        smudge: *smudge_carry,
        dist_carry: 0.0,
        started: smudge_carry.is_some(),
        accum: None,
    };
    paint_segment_with_state(doc, from, to, params, force_erase, &mut st);
    *smudge_carry = st.smudge;
}

fn paint_segment(doc: &mut Document, from: [f32; 2], to: [f32; 2], params: &BrushParams, erase: bool) {
    let lock = GLOBAL_STROKE_STATE.get_or_init(|| Mutex::new(StrokeRuntime::default()));
    if let Ok(mut state) = lock.lock() {
        paint_segment_with_state(doc, from, to, params, erase, &mut state);
    }
}

pub struct SoftBrushTool;

impl ToolModule for SoftBrushTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.brush.soft",
            name: "Soft Brush",
            short: "SB",
            version: "0.3.0",
            description: "Krita-DNA 32-bit Float Wash Airbrush — Butter-Smooth Gaussian, Dodge/Burn, Skin Pore & Custom Tips (F5 edits!)",
            accent: [110, 200, 255],
        }
    }

    fn default_params(&self) -> BrushParams {
        builtin_presets()[0].params
    }

    fn apply_stroke_segment(&self, doc: &mut Document, from: [f32; 2], to: [f32; 2], params: &BrushParams) {
        paint_segment(doc, from, to, params, false);
    }
}

pub struct HardBrushTool;

impl ToolModule for HardBrushTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.brush.hard",
            name: "Crisp Brush",
            short: "CB",
            version: "0.3.0",
            description: "Firm-edge round pen for sharp retouch, eyelashes & crisp mask edges (F5 edits!)",
            accent: [120, 235, 165],
        }
    }

    fn default_params(&self) -> BrushParams {
        builtin_presets()[6].params
    }

    fn apply_stroke_segment(&self, doc: &mut Document, from: [f32; 2], to: [f32; 2], params: &BrushParams) {
        paint_segment(doc, from, to, params, false);
    }
}

pub struct ColorSmudgeTool;

impl ToolModule for ColorSmudgeTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.brush.smudge",
            name: "Color Smudge",
            short: "SM",
            version: "0.2.0",
            description: "Krita-style Color Smudge & Wet Paint Blender for silky skin, hair & backdrop blending (F5 edits!)",
            accent: [130, 235, 215],
        }
    }

    fn default_params(&self) -> BrushParams {
        builtin_presets()[4].params
    }

    fn apply_stroke_segment(&self, doc: &mut Document, from: [f32; 2], to: [f32; 2], params: &BrushParams) {
        paint_segment(doc, from, to, params, false);
    }
}

pub struct EraserTool;

impl ToolModule for EraserTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.brush.eraser",
            name: "Soft Eraser",
            short: "ER",
            version: "0.3.0",
            description: "Soft 32-bit float alpha eraser (or hides Transparency Mask when editing a mask)",
            accent: [250, 125, 145],
        }
    }

    fn default_params(&self) -> BrushParams {
        builtin_presets()[8].params
    }

    fn apply_stroke_segment(&self, doc: &mut Document, from: [f32; 2], to: [f32; 2], params: &BrushParams) {
        paint_segment(doc, from, to, params, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kroma_core::{LayerMask, RgbaImage};

    #[test]
    fn brush_paints_layer_and_transparency_mask() {
        let mut doc = Document::from_image("Canvas", RgbaImage::new_solid(64, 64, [0, 0, 0, 255]));
        reset_smudge_carry();
        let brush = SoftBrushTool;
        let params = BrushParams {
            radius: 10.0,
            hardness: 0.8,
            opacity: 1.0,
            flow: 1.0,
            wash_mode: true,
            color: [255, 255, 255, 255],
            ..BrushParams::default()
        };
        brush.apply_stroke_segment(&mut doc, [16.0, 32.0], [48.0, 32.0], &params);
        let center_idx = (32 * 64 + 32) * 4;
        assert!(doc.layers[0].pixels.data[center_idx] > 200);

        // Now paint black onto a white Transparency Mask (new stroke!)
        doc.layers[0].mask = Some(LayerMask::reveal_all(64, 64));
        doc.editing_mask = true;
        reset_smudge_carry();
        let eraser = EraserTool;
        eraser.apply_stroke_segment(&mut doc, [32.0, 32.0], [32.0, 32.0], &params);
        assert!(doc.layers[0].mask.as_ref().unwrap().data[32 * 64 + 32] < 200);
    }

    #[test]
    fn wash_airbrush_is_monotonically_smooth_and_respects_opacity_cap() {
        // Test butter-smooth 8-bit airbrush on a uniform grey studio background!
        let mut doc = Document::from_image("Backdrop", RgbaImage::new_solid(128, 128, [160, 160, 160, 255]));
        reset_smudge_carry();
        let brush = SoftBrushTool;
        let params = BrushParams {
            radius: 48.0,
            hardness: 0.0,
            opacity: 0.50,
            flow: 0.12,
            wash_mode: true,
            tip: BrushTipKind::SoftRound,
            spacing: 0.08,
            pressure_size: false,
            pressure_opacity: false,
            pressure_flow: false,
            color: [0, 0, 0, 255],
            ..BrushParams::default()
        };
        // Pass over the same centerline 4 times in ONE stroke -> Wash Mode MUST stay capped at <= 50% opacity (>= 78/255)!
        for _ in 0..4 {
            brush.apply_stroke_segment(&mut doc, [20.0, 64.0], [108.0, 64.0], &params);
            brush.apply_stroke_segment(&mut doc, [108.0, 64.0], [20.0, 64.0], &params);
        }
        let center = doc.layers[0].pixels.data[(64 * 128 + 64) * 4];
        let mid = doc.layers[0].pixels.data[(40 * 128 + 64) * 4]; // 24px (0.5r) away
        let outer = doc.layers[0].pixels.data[(24 * 128 + 64) * 4]; // 40px (0.83r) away
        let outside = doc.layers[0].pixels.data[(4 * 128 + 64) * 4];
        assert!(center >= 76 && center <= 95, "Expected Wash opacity cap ~80, got {center}");
        assert!(center < mid && mid < outer && outer < outside, "Expected silky smooth radial fade: center={center} < mid={mid} < outer={outer} < outside={outside}");
    }

    #[test]
    fn color_smudge_gbr_parser_and_presets_work() {
        let mut img = RgbaImage::new_solid(64, 64, [0, 0, 0, 255]);
        for y in 0..64 {
            for x in 0..32 {
                let p = (y * 64 + x) * 4;
                img.data[p..p + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let mut doc = Document::from_image("Smudge", img);
        reset_smudge_carry();
        let smudge = ColorSmudgeTool;
        let mut p = smudge.default_params();
        p.radius = 12.0;
        p.flow = 0.8;
        smudge.apply_stroke_segment(&mut doc, [20.0, 32.0], [46.0, 32.0], &p);
        assert!(
            doc.layers[0].pixels.data[(32 * 64 + 38) * 4] > 60,
            "Expected red pigment to smudge onto black half!"
        );

        let mut gbr = Vec::new();
        gbr.extend_from_slice(&32u32.to_be_bytes());
        gbr.extend_from_slice(&2u32.to_be_bytes());
        gbr.extend_from_slice(&4u32.to_be_bytes());
        gbr.extend_from_slice(&4u32.to_be_bytes());
        gbr.extend_from_slice(&1u32.to_be_bytes());
        gbr.extend_from_slice(b"GIMP");
        gbr.extend_from_slice(&10u32.to_be_bytes());
        gbr.extend_from_slice(b"Tip\0");
        gbr.extend_from_slice(&[255u8; 16]);
        let (name, w, h, alpha) = tips::parse_gbr_bytes(&gbr, "Fallback").unwrap();
        assert_eq!((name.as_str(), w, h, alpha.len()), ("Tip", 4, 4, 16));

        let all = builtin_presets();
        assert_eq!(all.len(), 10);
        let prev = render_stroke_preview(&all[2].params, 120, 42);
        assert_eq!((prev.width, prev.height), (120, 42));
    }
}
