//! `mod-retouch` — Native Real-Time Studio Retouching Module for Kroma.
//!
//! Plugs 5 professional photo retouching `ToolModule`s into Kroma's Frame:
//! 1. `CloneStampTool`     — Live-preview Clone Stamp (`Alt+Click` source)
//! 2. `HealingBrushTool`   — Live-preview Seamless Poisson Healing Brush (`Alt+Click` source)
//! 3. `SpotHealTool`       — 1-Click Auto-Neighbor Seamless Spot Healing
//! 4. `PatchTool`          — Freehand Lasso + Seamless Poisson Patch
//! 5. `WaveletRetouchTool` — Anti-Plastic Edge-Safe Brush for Wavelet Scale Layers

use kroma_core::{box_blur_1ch, BrushParams, Document, ModuleMeta, RgbaImage, ToolKind, ToolModule};
use rayon::prelude::*;

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn dist_point_to_seg_sq(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len2 = abx * abx + aby * aby;
    if len2 < 1e-6 {
        let dx = px - ax;
        let dy = py - ay;
        return dx * dx + dy * dy;
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len2).clamp(0.0, 1.0);
    let cx = ax + t * abx;
    let cy = ay + t * aby;
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy
}

/// Exact integer-snapped pixel reader (ZERO sub-pixel bilinear blur!) supporting both 8-bit & 16/32-bit float!
#[inline]
fn sample_rgba_exact(img: &RgbaImage, ix: isize, iy: isize) -> [f32; 4] {
    let w = img.width as isize;
    let h = img.height as isize;
    let cx = ix.clamp(0, w - 1) as usize;
    let cy = iy.clamp(0, h - 1) as usize;
    let idx = (cy * img.width as usize + cx) * 4;
    if let Some(ref f) = img.f32_data {
        [f[idx], f[idx + 1], f[idx + 2], f[idx + 3]]
    } else {
        [
            img.data[idx] as f32 / 255.0,
            img.data[idx + 1] as f32 / 255.0,
            img.data[idx + 2] as f32 / 255.0,
            img.data[idx + 3] as f32 / 255.0,
        ]
    }
}

#[inline]
fn sample_rgba_bilinear(img: &RgbaImage, fx: f32, fy: f32) -> [f32; 4] {
    let w = img.width as usize;
    let h = img.height as usize;
    let x = fx.clamp(0.0, (w - 1) as f32);
    let y = fy.clamp(0.0, (h - 1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let wx = x - x0 as f32;
    let wy = y - y0 as f32;
    let i00 = (y0 * w + x0) * 4;
    let i10 = (y0 * w + x1) * 4;
    let i01 = (y1 * w + x0) * 4;
    let i11 = (y1 * w + x1) * 4;
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = img.data[i00 + c] as f32 * (1.0 - wx) + img.data[i10 + c] as f32 * wx;
        let bot = img.data[i01 + c] as f32 * (1.0 - wx) + img.data[i11 + c] as f32 * wx;
        out[c] = (top * (1.0 - wy) + bot * wy) / 255.0;
    }
    out
}

fn rasterize_stroke_mask(
    points: &[[f32; 2]],
    radius: f32,
    hardness: f32,
    img_w: usize,
    img_h: usize,
    pad: usize,
) -> Option<(usize, usize, usize, usize, Vec<f32>)> {
    if points.is_empty() || radius < 1.0 {
        return None;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) =
        (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for &[px, py] in points {
        min_x = min_x.min(px);
        min_y = min_y.min(py);
        max_x = max_x.max(px);
        max_y = max_y.max(py);
    }
    let r = radius.max(1.0);
    let x0 = ((min_x - r).floor() as isize - pad as isize).max(0) as usize;
    let y0 = ((min_y - r).floor() as isize - pad as isize).max(0) as usize;
    let x1 = ((max_x + r).ceil() as usize + 1 + pad).min(img_w);
    let y1 = ((max_y + r).ceil() as usize + 1 + pad).min(img_h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let rw = x1 - x0;
    let rh = y1 - y0;
    let inner_r = r * hardness.clamp(0.0, 0.98);
    let r2 = r * r;

    let mut mask = vec![0.0f32; rw * rh];
    mask.par_chunks_mut(rw).enumerate().for_each(|(ly, row)| {
        let py = (y0 + ly) as f32 + 0.5;
        for lx in 0..rw {
            let px = (x0 + lx) as f32 + 0.5;
            let mut best_d2 = f32::INFINITY;
            if points.len() == 1 {
                let dx = px - points[0][0];
                let dy = py - points[0][1];
                best_d2 = dx * dx + dy * dy;
            } else {
                for seg in points.windows(2) {
                    let d2 = dist_point_to_seg_sq(px, py, seg[0][0], seg[0][1], seg[1][0], seg[1][1]);
                    if d2 < best_d2 {
                        best_d2 = d2;
                    }
                }
            }
            if best_d2 < r2 {
                let d = best_d2.sqrt();
                row[lx] = if d <= inner_r {
                    1.0
                } else {
                    1.0 - smoothstep(inner_r, r, d)
                };
            }
        }
    });
    Some((x0, y0, rw, rh, mask))
}

fn rasterize_polygon_mask(
    polygon: &[[f32; 2]],
    feather: f32,
    img_w: usize,
    img_h: usize,
    pad: usize,
) -> Option<(usize, usize, usize, usize, Vec<f32>)> {
    if polygon.len() < 3 {
        return None;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) =
        (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for &[px, py] in polygon {
        min_x = min_x.min(px);
        min_y = min_y.min(py);
        max_x = max_x.max(px);
        max_y = max_y.max(py);
    }
    let fr = feather.round().max(0.0) as usize;
    let total_pad = pad + fr;
    let x0 = (min_x.floor() as isize - total_pad as isize).max(0) as usize;
    let y0 = (min_y.floor() as isize - total_pad as isize).max(0) as usize;
    let x1 = (max_x.ceil() as usize + 1 + total_pad).min(img_w);
    let y1 = (max_y.ceil() as usize + 1 + total_pad).min(img_h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let rw = x1 - x0;
    let rh = y1 - y0;
    let mut mask = vec![0.0f32; rw * rh];
    let n = polygon.len();

    mask.par_chunks_mut(rw).enumerate().for_each(|(ly, row)| {
        let py = (y0 + ly) as f32 + 0.5;
        let mut xs = Vec::with_capacity(16);
        for i in 0..n {
            let [x1p, y1p] = polygon[i];
            let [x2p, y2p] = polygon[(i + 1) % n];
            if (y1p <= py && y2p > py) || (y2p <= py && y1p > py) {
                let t = (py - y1p) / (y2p - y1p);
                xs.push(x1p + t * (x2p - x1p));
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for pair in xs.chunks_exact(2) {
            let sx = (pair[0].floor() as isize - x0 as isize).clamp(0, rw as isize) as usize;
            let ex = (pair[1].ceil() as isize - x0 as isize).clamp(0, rw as isize) as usize;
            for lx in sx..ex {
                row[lx] = 1.0;
            }
        }
    });

    let soft = if fr > 0 {
        box_blur_1ch(&mask, rw, rh, fr.min(24))
    } else {
        mask
    };
    Some((x0, y0, rw, rh, soft))
}

fn sor_relax(u: &mut [f32], rhs: &[f32], inside: &[bool], w: usize, h: usize, iters: usize, omega: f32) {
    if w < 3 || h < 3 {
        return;
    }
    for _ in 0..iters {
        for parity in 0..2 {
            for y in 1..(h - 1) {
                let mut x = 1 + ((y + parity) & 1);
                let row_off = y * w;
                while x < w - 1 {
                    let i = row_off + x;
                    if inside[i] {
                        let gs = (u[i - 1] + u[i + 1] + u[i - w] + u[i + w] + rhs[i]) * 0.25;
                        u[i] += omega * (gs - u[i]);
                    }
                    x += 2;
                }
            }
        }
    }
}

fn solve_pyramid(dst: &[f32], rhs: &[f32], inside: &[bool], w: usize, h: usize, depth: usize) -> Vec<f32> {
    if w <= 24 || h <= 24 || depth >= 4 {
        let mut u = dst.to_vec();
        sor_relax(&mut u, rhs, inside, w, h, 150, 1.65);
        return u;
    }
    let cw = (w + 1) / 2;
    let ch = (h + 1) / 2;
    let mut c_dst = vec![0.0f32; cw * ch];
    let mut c_rhs = vec![0.0f32; cw * ch];
    let mut c_in = vec![false; cw * ch];

    for cy in 0..ch {
        let y0 = (cy * 2).min(h - 1);
        let y1 = (y0 + 1).min(h - 1);
        for cx in 0..cw {
            let x0 = (cx * 2).min(w - 1);
            let x1 = (x0 + 1).min(w - 1);
            let idxs = [y0 * w + x0, y0 * w + x1, y1 * w + x0, y1 * w + x1];
            let mut sum_d = 0.0f32;
            let mut sum_r = 0.0f32;
            let mut all_in = true;
            for &id in &idxs {
                sum_d += dst[id];
                sum_r += rhs[id];
                if !inside[id] {
                    all_in = false;
                }
            }
            let ci = cy * cw + cx;
            c_dst[ci] = sum_d * 0.25;
            c_rhs[ci] = sum_r;
            c_in[ci] = all_in && cx > 0 && cy > 0 && cx + 1 < cw && cy + 1 < ch;
        }
    }

    let c_u = solve_pyramid(&c_dst, &c_rhs, &c_in, cw, ch, depth + 1);
    let mut u = dst.to_vec();
    for y in 1..(h - 1) {
        let fy = (y as f32) * 0.5;
        let cy0 = (fy.floor() as usize).min(ch - 1);
        let cy1 = (cy0 + 1).min(ch - 1);
        let wy = fy - cy0 as f32;
        for x in 1..(w - 1) {
            let i = y * w + x;
            if inside[i] {
                let fx = (x as f32) * 0.5;
                let cx0 = (fx.floor() as usize).min(cw - 1);
                let cx1 = (cx0 + 1).min(cw - 1);
                let wx = fx - cx0 as f32;
                let top = c_u[cy0 * cw + cx0] * (1.0 - wx) + c_u[cy0 * cw + cx1] * wx;
                let bot = c_u[cy1 * cw + cx0] * (1.0 - wx) + c_u[cy1 * cw + cx1] * wx;
                u[i] = top * (1.0 - wy) + bot * wy;
            }
        }
    }
    sor_relax(&mut u, rhs, inside, w, h, 35, 1.72);
    u
}

/// Razor-Sharp Harmonic Membrane Poisson Solver (`u = src + v` where `Δv = 0` with `v = dst - src` on boundary!).
/// Mathematically identical to `Δu = Δsrc`, EXCEPT 100.000% of `src`'s original camera sharpness,
/// skin pores, and micro-texture pass through UNTOUCHED with ZERO multigrid blur — even after 50 heals!
fn solve_poisson_1ch(dst: &[f32], src: &[f32], inside: &[bool], w: usize, h: usize) -> Vec<f32> {
    let n = w * h;
    let mut diff_boundary = vec![0.0f32; n];
    for i in 0..n {
        diff_boundary[i] = dst[i] - src[i];
    }
    let zero_rhs = vec![0.0f32; n];
    let mut v = solve_pyramid(&diff_boundary, &zero_rhs, inside, w, h, 0);
    let iters = if n > 120_000 { 45 } else { 70 };
    sor_relax(&mut v, &zero_rhs, inside, w, h, iters, 1.72);
    let mut u = vec![0.0f32; n];
    for i in 0..n {
        u[i] = if inside[i] { src[i] + v[i] } else { dst[i] };
    }
    u
}

/// Apply Razor-Sharp Seamless Harmonic-Membrane Healing into the active layer!
/// Uses integer-snapped donor offset (`dx.round(), dy.round()`) + `u = src + harmonic_membrane`
/// so texture intensity matches the original photo 1:1 with ZERO sub-pixel blur!
fn apply_poisson_to_doc(
    doc: &mut Document,
    x0: usize,
    y0: usize,
    rw: usize,
    rh: usize,
    mask: &[f32],
    dx: f32,
    dy: f32,
    opacity: f32,
) {
    let comp = doc.composite();
    let active_idx = doc.active_layer;
    let sel_slice: Option<Vec<u8>> = doc
        .selection
        .as_ref()
        .filter(|s| s.enabled && s.width == doc.width && s.height == doc.height)
        .map(|s| s.data.clone());
    let Some(layer) = doc.layers.get_mut(active_idx) else {
        return;
    };
    if !layer.is_paint() {
        return;
    }

    // Snap donor offset to exact integer pixels so 0% bilinear low-pass blur is introduced!
    let idx_dx = dx.round() as isize;
    let idx_dy = dy.round() as isize;

    let n = rw * rh;
    let mut dst_ch = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
    let mut src_ch = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
    let mut inside = vec![false; n];

    for ly in 0..rh {
        let iy = (y0 + ly) as isize;
        for lx in 0..rw {
            let ix = (x0 + lx) as isize;
            let i = ly * rw + lx;
            let d = sample_rgba_exact(&comp, ix, iy);
            let s = sample_rgba_exact(&comp, ix + idx_dx, iy + idx_dy);
            for c in 0..3 {
                dst_ch[c][i] = d[c];
                src_ch[c][i] = s[c];
            }
            if lx > 0 && ly > 0 && lx + 1 < rw && ly + 1 < rh && mask[i] > 0.02 {
                inside[i] = true;
            }
        }
    }

    let solved: Vec<Vec<f32>> = (0..3)
        .into_par_iter()
        .map(|c| solve_poisson_1ch(&dst_ch[c], &src_ch[c], &inside, rw, rh))
        .collect();

    let op = opacity.clamp(0.0, 1.0);
    let lw = layer.pixels.width as usize;
    for ly in 0..rh {
        let iy = y0 + ly;
        for lx in 0..rw {
            let ix = x0 + lx;
            let i = ly * rw + lx;
            let sel_w = sel_slice.as_ref().map_or(1.0, |s| s[iy * lw + ix] as f32 / 255.0);
            let a = (mask[i] * op * sel_w).clamp(0.0, 1.0);
            if a <= 1e-4 {
                continue;
            }
            let di = (iy * lw + ix) * 4;
            let da = layer.pixels.f32_data.as_ref().map_or(layer.pixels.data[di + 3] as f32 / 255.0, |f| f[di + 3]);
            let out_a = a + da * (1.0 - a);
            if out_a <= 1e-5 {
                continue;
            }
            let inv_a = 1.0 / out_a;
            for c in 0..3 {
                let healed = solved[c][i].clamp(0.0, 1.0);
                let dr = layer.pixels.f32_data.as_ref().map_or(layer.pixels.data[di + c] as f32 / 255.0, |f| f[di + c]);
                let v = (healed * a + dr * da * (1.0 - a)) * inv_a;
                layer.pixels.data[di + c] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                if let Some(ref mut f) = layer.pixels.f32_data {
                    f[di + c] = v.clamp(0.0, 1.0);
                }
            }
            layer.pixels.data[di + 3] = (out_a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            if let Some(ref mut f) = layer.pixels.f32_data {
                f[di + 3] = out_a.clamp(0.0, 1.0);
            }
        }
    }
    doc.bump_revision();
}

/// Automatically search 32 surrounding clean patches for 1-click Spot Healing!
fn find_best_spot_offset(
    comp: &RgbaImage,
    x0: usize,
    y0: usize,
    rw: usize,
    rh: usize,
    mask: &[f32],
    radius: f32,
) -> (f32, f32) {
    let w = comp.width as usize;
    let h = comp.height as usize;
    let mut ring_pts = Vec::new();
    let mut inner_pts = Vec::new();
    let step = (rw.max(rh) / 28).max(1);

    let ring_blur = box_blur_1ch(mask, rw, rh, (radius * 0.35).round().clamp(2.0, 10.0) as usize);
    for ly in (0..rh).step_by(step) {
        for lx in (0..rw).step_by(step) {
            let m = mask[ly * rw + lx];
            let rb = ring_blur[ly * rw + lx];
            if m > 0.35 {
                inner_pts.push((x0 + lx, y0 + ly));
            } else if rb > 0.05 {
                let ix = x0 + lx;
                let iy = y0 + ly;
                let idx = (iy * w + ix) * 4;
                ring_pts.push((
                    ix,
                    iy,
                    [
                        comp.data[idx] as f32 / 255.0,
                        comp.data[idx + 1] as f32 / 255.0,
                        comp.data[idx + 2] as f32 / 255.0,
                    ],
                ));
            }
        }
    }

    if inner_pts.is_empty() || ring_pts.is_empty() {
        return (radius * 1.6, 0.0);
    }

    let mut ring_mean = [0.0f32; 3];
    for &(_, _, rgb) in &ring_pts {
        for c in 0..3 {
            ring_mean[c] += rgb[c];
        }
    }
    for c in 0..3 {
        ring_mean[c] /= ring_pts.len() as f32;
    }

    let (mut min_ix, mut max_ix, mut min_iy, mut max_iy) = (w, 0usize, h, 0usize);
    for &(ix, iy) in &inner_pts {
        min_ix = min_ix.min(ix);
        max_ix = max_ix.max(ix);
        min_iy = min_iy.min(iy);
        max_iy = max_iy.max(iy);
    }
    let span = ((max_ix - min_ix).max(max_iy - min_iy) as f32).max(radius * 2.0);
    let base_dist = (span * 0.85).max(radius * 1.4);

    let mut best_score = f32::INFINITY;
    let mut best_off = (base_dist, 0.0f32);

    for &dist_mult in &[1.0f32, 1.55f32] {
        let dist = base_dist * dist_mult;
        for a_idx in 0..16 {
            let ang = (a_idx as f32) * (std::f32::consts::TAU / 16.0);
            let dx = ang.cos() * dist;
            let dy = ang.sin() * dist;

            if min_ix as f32 + dx < 2.0
                || min_iy as f32 + dy < 2.0
                || max_ix as f32 + dx >= (w - 2) as f32
                || max_iy as f32 + dy >= (h - 2) as f32
            {
                continue;
            }

            let mut b_err = 0.0f32;
            for &(rx, ry, rrgb) in &ring_pts {
                let s = sample_rgba_bilinear(comp, rx as f32 + dx, ry as f32 + dy);
                for c in 0..3 {
                    let d = s[c] - rrgb[c];
                    b_err += d * d;
                }
            }
            b_err /= (ring_pts.len() * 3) as f32;

            let mut i_err = 0.0f32;
            let mut s_mean = [0.0f32; 3];
            let mut s_samples = Vec::with_capacity(inner_pts.len());
            for &(ix, iy) in &inner_pts {
                let s = sample_rgba_bilinear(comp, ix as f32 + dx, iy as f32 + dy);
                s_samples.push(s);
                for c in 0..3 {
                    s_mean[c] += s[c];
                    let d = s[c] - ring_mean[c];
                    i_err += d * d;
                }
            }
            let inv_n = 1.0 / inner_pts.len() as f32;
            for c in 0..3 {
                s_mean[c] *= inv_n;
            }
            i_err *= inv_n / 3.0;

            let mut var = 0.0f32;
            for s in &s_samples {
                for c in 0..3 {
                    let d = s[c] - s_mean[c];
                    var += d * d;
                }
            }
            var *= inv_n / 3.0;

            let score = b_err * 1.4 + i_err * 1.0 + var * 0.6 + (dist_mult - 1.0) * 0.002;
            if score < best_score {
                best_score = score;
                best_off = (dx, dy);
            }
        }
    }
    best_off
}

// ============================================================================
// 1. Live-Preview Clone Stamp Tool
// ============================================================================
pub struct CloneStampTool;

impl ToolModule for CloneStampTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.retouch.clone",
            name: "Clone Stamp",
            short: "CL",
            version: "0.2.0",
            description: "Ctrl+Click source with live ghost preview inside brush cursor (ignores pen pressure)",
            accent: [105, 195, 255],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::CloneStamp
    }

    fn default_params(&self) -> BrushParams {
        BrushParams {
            radius: 34.0,
            hardness: 0.45,
            opacity: 0.90,
            ..BrushParams::default()
        }
    }

    fn apply_stroke_batch(&self, doc: &mut Document, points: &[[f32; 2]], params: &BrushParams) -> Option<String> {
        let Some([dx, dy]) = params.source_offset else {
            return Some("Ctrl+Click on canvas first to set Clone source!".into());
        };
        let comp = doc.composite();
        let w = doc.width as usize;
        let h = doc.height as usize;
        // Clone Stamp ignores tablet pressure so lifting pen never shrinks or fades strokes!
        let r = params.radius.max(1.0);
        let Some((x0, y0, rw, rh, mask)) = rasterize_stroke_mask(points, r, params.hardness, w, h, 4) else {
            return None;
        };
        let Some(layer) = doc.active_layer_mut() else {
            return None;
        };
        if !layer.is_paint() {
            return Some("Select a Paint Layer to use Clone Stamp.".into());
        }
        // Snap source offset to exact integer pixels -> 100% razor-sharp 1:1 texture transfer (ZERO bilinear blur!)
        let idx_dx = dx.round() as isize;
        let idx_dy = dy.round() as isize;
        let op = params.opacity.clamp(0.01, 1.0);
        let lw = layer.pixels.width as usize;
        for ly in 0..rh {
            let iy = y0 + ly;
            for lx in 0..rw {
                let a = (mask[ly * rw + lx] * op).clamp(0.0, 1.0);
                if a <= 1e-4 {
                    continue;
                }
                let s = sample_rgba_exact(&comp, (x0 + lx) as isize + idx_dx, iy as isize + idx_dy);
                let di = (iy * lw + (x0 + lx)) * 4;
                let da = layer.pixels.f32_data.as_ref().map_or(layer.pixels.data[di + 3] as f32 / 255.0, |f| f[di + 3]);
                let out_a = a + da * (1.0 - a);
                if out_a <= 1e-5 {
                    continue;
                }
                let inv_a = 1.0 / out_a;
                for c in 0..3 {
                    let dr = layer.pixels.f32_data.as_ref().map_or(layer.pixels.data[di + c] as f32 / 255.0, |f| f[di + c]);
                    let v = (s[c] * a + dr * da * (1.0 - a)) * inv_a;
                    layer.pixels.data[di + c] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    if let Some(ref mut f) = layer.pixels.f32_data {
                        f[di + c] = v.clamp(0.0, 1.0);
                    }
                }
                layer.pixels.data[di + 3] = (out_a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                if let Some(ref mut f) = layer.pixels.f32_data {
                    f[di + 3] = out_a.clamp(0.0, 1.0);
                }
            }
        }
        doc.bump_revision();
        Some("Cloned stroke applied.".into())
    }
}

// ============================================================================
// 2. Live-Preview Seamless Poisson Healing Brush
// ============================================================================
pub struct HealingBrushTool;

impl ToolModule for HealingBrushTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.retouch.heal",
            name: "Healing Brush",
            short: "HL",
            version: "0.2.0",
            description: "Ctrl+Click source + live cursor preview + Seamless Poisson tone/lighting match",
            accent: [120, 235, 175],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::HealingBrush
    }

    fn default_params(&self) -> BrushParams {
        BrushParams {
            radius: 30.0,
            hardness: 0.40,
            opacity: 1.0,
            ..BrushParams::default()
        }
    }

    fn apply_stroke_batch(&self, doc: &mut Document, points: &[[f32; 2]], params: &BrushParams) -> Option<String> {
        let Some([dx, dy]) = params.source_offset else {
            return Some("Ctrl+Click on canvas first to set Healing source!".into());
        };
        // Healing Brush ignores tablet pressure so lifting pen never shrinks or fades the heal!
        let r = params.radius.max(1.0);
        let Some((x0, y0, rw, rh, mask)) =
            rasterize_stroke_mask(points, r, params.hardness, doc.width as usize, doc.height as usize, 12)
        else {
            return None;
        };
        apply_poisson_to_doc(doc, x0, y0, rw, rh, &mask, dx, dy, params.opacity.clamp(0.01, 1.0));
        Some("Seamless Poisson Heal applied.".into())
    }
}

// ============================================================================
// 3. 1-Click Auto-Neighbor Spot Healing Brush
// ============================================================================
pub struct SpotHealTool;

impl ToolModule for SpotHealTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.retouch.spot",
            name: "Spot Heal",
            short: "SP",
            version: "0.2.0",
            description: "1-click automatic blemish, dust & speck removal (auto cleanest neighbor + Poisson)",
            accent: [255, 200, 95],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::SpotHeal
    }

    fn default_params(&self) -> BrushParams {
        BrushParams {
            radius: 22.0,
            hardness: 0.50,
            opacity: 1.0,
            ..BrushParams::default()
        }
    }

    fn apply_stroke_batch(&self, doc: &mut Document, points: &[[f32; 2]], params: &BrushParams) -> Option<String> {
        // Spot Heal ignores tablet pressure so lifting pen delivers full crisp spot removal!
        let r = params.radius.max(1.0);
        let Some((x0, y0, rw, rh, mask)) =
            rasterize_stroke_mask(points, r, params.hardness, doc.width as usize, doc.height as usize, 12)
        else {
            return None;
        };
        let comp = doc.composite();
        let (dx, dy) = find_best_spot_offset(&comp, x0, y0, rw, rh, &mask, r);
        apply_poisson_to_doc(doc, x0, y0, rw, rh, &mask, dx, dy, params.opacity.clamp(0.01, 1.0));
        Some(format!("Spot Healed seamlessly (auto donor Δ {:.0}, {:.0} px).", dx, dy))
    }
}

// ============================================================================
// 4. Freehand Lasso Patch Tool
// ============================================================================
pub struct PatchTool;

impl ToolModule for PatchTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.retouch.patch",
            name: "Patch Tool",
            short: "PT",
            version: "0.2.0",
            description: "Draw freehand lasso around unwanted area, then drag to clean donor for Seamless Poisson blend",
            accent: [215, 145, 255],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::PatchLasso
    }

    fn apply_lasso(
        &self,
        doc: &mut Document,
        polygon: &[[f32; 2]],
        offset: [f32; 2],
        params: &BrushParams,
    ) -> Option<String> {
        let feather = (params.radius * 0.22).clamp(3.0, 18.0);
        let Some((x0, y0, rw, rh, mask)) =
            rasterize_polygon_mask(polygon, feather, doc.width as usize, doc.height as usize, 12)
        else {
            return None;
        };
        apply_poisson_to_doc(doc, x0, y0, rw, rh, &mask, offset[0], offset[1], params.opacity);
        Some("Seamless Patch applied.".into())
    }
}

// ============================================================================
// 5. Anti-Plastic Wavelet Scale Retouch Brush
// ============================================================================
pub struct WaveletRetouchTool;

impl ToolModule for WaveletRetouchTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.retouch.wavelet",
            name: "Wavelet Brush",
            short: "WB",
            version: "0.2.0",
            description: "Edge-safe brush for Wavelet Scale layers — smooths skin blotches without flat 50% gray plastic look",
            accent: [95, 235, 225],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::WaveletBrush
    }

    fn default_params(&self) -> BrushParams {
        BrushParams {
            radius: 40.0,
            hardness: 0.25,
            opacity: 0.55,
            edge_protect: 0.72,
            ..BrushParams::default()
        }
    }

    fn apply_stroke_batch(&self, doc: &mut Document, points: &[[f32; 2]], params: &BrushParams) -> Option<String> {
        let r = params.effective_radius();
        let w = doc.width as usize;
        let h = doc.height as usize;
        let active_idx = doc.active_layer;
        if doc.editing_mask {
            return Some("Wavelet Brush works on Wavelet Scale paint layers (click layer thumbnail, not mask).".into());
        }
        let is_valid_paint = doc
            .layers
            .get(active_idx)
            .is_some_and(|l| l.is_paint() && l.pixels.width == doc.width && l.pixels.height == doc.height);
        if !is_valid_paint {
            return Some("Select a Wavelet Scale paint layer (not the Group folder) to use Wavelet Brush.".into());
        }

        let Some((x0, y0, rw, rh, mask)) = rasterize_stroke_mask(points, r, params.hardness, w, h, 12) else {
            return None;
        };
        let sel_slice: Option<&[u8]> = doc
            .selection
            .as_ref()
            .filter(|s| s.enabled && s.width == doc.width && s.height == doc.height)
            .map(|s| s.data.as_slice());
        let Some(layer) = doc.layers.get_mut(active_idx) else {
            return None;
        };
        let lw = layer.pixels.width as usize;
        let n = rw * rh;
        let has_f32 = layer.pixels.f32_data.is_some();
        let neutral = if has_f32 { 32768.0 / 65535.0 } else { 128.0 / 255.0 };

        // Extract ROI in true native precision (16/32-bit float OR 8-bit)
        let mut roi = vec![neutral; n * 3];
        let mut detail_mag = vec![0.0f32; n];
        if let Some(ref fbuf) = layer.pixels.f32_data {
            for ly in 0..rh {
                for lx in 0..rw {
                    let si = ((y0 + ly) * lw + (x0 + lx)) * 4;
                    let di = (ly * rw + lx) * 3;
                    let rv = fbuf[si];
                    let gv = fbuf[si + 1];
                    let bv = fbuf[si + 2];
                    roi[di] = rv;
                    roi[di + 1] = gv;
                    roi[di + 2] = bv;
                    detail_mag[ly * rw + lx] = (rv - neutral).abs().max((gv - neutral).abs()).max((bv - neutral).abs());
                }
            }
        } else {
            for ly in 0..rh {
                for lx in 0..rw {
                    let si = ((y0 + ly) * lw + (x0 + lx)) * 4;
                    let di = (ly * rw + lx) * 3;
                    let rv = layer.pixels.data[si] as f32 / 255.0;
                    let gv = layer.pixels.data[si + 1] as f32 / 255.0;
                    let bv = layer.pixels.data[si + 2] as f32 / 255.0;
                    roi[di] = rv;
                    roi[di + 1] = gv;
                    roi[di + 2] = bv;
                    detail_mag[ly * rw + lx] = (rv - neutral).abs().max((gv - neutral).abs()).max((bv - neutral).abs());
                }
            }
        }

        let blur_r = ((r * 0.18).round() as usize).clamp(2, 12);
        let local_energy = box_blur_1ch(&detail_mag, rw, rh, blur_r);
        let mut smooth_ch = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
        for c in 0..3 {
            let plane: Vec<f32> = (0..n).map(|i| roi[i * 3 + c]).collect();
            smooth_ch[c] = box_blur_1ch(&plane, rw, rh, blur_r);
        }

        let strength = params.effective_opacity().clamp(0.10, 0.85);
        let ep = params.edge_protect.clamp(0.0, 1.0);
        let edge_thresh = (0.12 - ep * 0.09).max(0.015);

        for ly in 0..rh {
            let iy = y0 + ly;
            for lx in 0..rw {
                let i = ly * rw + lx;
                let ix = x0 + lx;
                let sel_w = sel_slice.map_or(1.0, |s| s[iy * lw + ix] as f32 / 255.0);
                let m = mask[i] * sel_w;
                if m <= 1e-4 {
                    continue;
                }
                // Guard against any negative/NaN float value before non-integer powf!
                let e = local_energy[i].max(0.0);
                let keep_edge = (e / (e + edge_thresh)).clamp(0.0, 1.0).powf(1.6) * ep;
                let eff = (strength * (1.0 - keep_edge) * m).clamp(0.0, 0.90);
                let si = (iy * lw + ix) * 4;
                for c in 0..3 {
                    let orig_d = roi[i * 3 + c] - neutral;
                    let smooth_d = smooth_ch[c][i] - neutral;
                    let target_d = (orig_d * (1.0 - eff * 0.65) + smooth_d * (eff * 0.35)) * (1.0 - eff * 0.55);
                    let val = (neutral + target_d).clamp(0.0, 1.0);
                    if val.is_finite() {
                        layer.pixels.data[si + c] = (val * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        if let Some(ref mut f) = layer.pixels.f32_data {
                            f[si + c] = val;
                        }
                    }
                }
            }
        }
        doc.bump_revision();
        Some("Edge-safe Wavelet Brush stroke applied.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spot_heal_removes_dark_blemish_seamlessly() {
        let mut img = RgbaImage::new_solid(64, 64, [210, 180, 160, 255]);
        // Place a dark spot in center
        for y in 29..35 {
            for x in 29..35 {
                let i = (y * 64 + x) * 4;
                img.data[i] = 40;
                img.data[i + 1] = 35;
                img.data[i + 2] = 30;
            }
        }
        let mut doc = Document::from_image("Skin", img);
        let tool = SpotHealTool;
        let mut p = tool.default_params();
        p.radius = 8.0;
        let msg = tool.apply_stroke_batch(&mut doc, &[[32.0, 32.0]], &p);
        assert!(msg.is_some());
        let center_r = doc.layers[0].pixels.data[(32 * 64 + 32) * 4];
        assert!(center_r > 170, "Expected blemish healed near 210, got {center_r}");
    }

    #[test]
    fn wavelet_brush_produces_zero_nan_or_black_bar_artifacts() {
        // Reproduce exact trigger: neutral 128 Wavelet scale layer with sharp isolated pore spikes
        // followed by smooth neutral skin — previously caused f32 box_blur subtraction drift -> negative -> NaN -> black bars!
        let mut img = RgbaImage::new_solid(128, 128, [128, 128, 128, 255]);
        for y in 20..36 {
            for x in 20..100 {
                if (x + y) % 3 == 0 {
                    let i = (y * 128 + x) * 4;
                    img.data[i] = 148;
                    img.data[i + 1] = 112;
                    img.data[i + 2] = 135;
                }
            }
        }
        let mut doc = Document::from_image("WaveletScale", img);
        let wb = WaveletRetouchTool;
        let mut p = wb.default_params();
        p.radius = 45.0;
        p.opacity = 0.70;
        p.edge_protect = 0.75;
        wb.apply_stroke_batch(&mut doc, &[[30.0, 25.0], [64.0, 64.0], [95.0, 95.0]], &p);

        for chunk in doc.layers[0].pixels.data.chunks_exact(4) {
            assert!(
                chunk[0] >= 108 && chunk[0] <= 152
                    && chunk[1] >= 108 && chunk[1] <= 152
                    && chunk[2] >= 108 && chunk[2] <= 152,
                "Unexpected dark/corrupt artifact pixel in Wavelet Brush output: {:?}",
                chunk
            );
        }
    }
}
