//! `mod-backdrop` — Studio Backdrop Clean (with Speck/Footprint Scrubbing & Floor Shadows),
//! Narrow Paper Roll Seamless Extend, and Quick Studio Tone — all with **Live Canvas Preview**!

use kroma_core::{
    bilinear_mask, box_blur_1ch, Document, FilterModule, ModuleMeta, ParamKind, ParamSpec,
    ParamValues, RgbaImage,
};
use rayon::prelude::*;

#[inline]
fn hash_noise(x: usize, y: usize, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374761393)
        .wrapping_add((y as u32).wrapping_mul(668265263))
        .wrapping_add(seed.wrapping_mul(1442695041));
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^= h >> 16;
    let u = (h as f32) * (1.0 / 4294967295.0);
    let mut h2 = h.wrapping_mul(2246822519);
    h2 ^= h2 >> 15;
    let u2 = (h2 as f32) * (1.0 / 4294967295.0);
    (u + u2) - 1.0
}

/// Fast separable morphological erode (min) or dilate (max) on a 1-channel mask.
fn morph_1ch(src: &[f32], w: usize, h: usize, radius: usize, dilate: bool) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let r = radius.min(20);
    let mut horiz = vec![0.0f32; w * h];
    horiz.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        let row = &src[y * w..(y + 1) * w];
        for x in 0..w {
            let x0 = x.saturating_sub(r);
            let x1 = (x + r + 1).min(w);
            let mut acc = row[x0];
            if dilate {
                for &v in &row[x0..x1] {
                    if v > acc {
                        acc = v;
                    }
                }
            } else {
                for &v in &row[x0..x1] {
                    if v < acc {
                        acc = v;
                    }
                }
            }
            dst[x] = acc;
        }
    });

    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        let y0 = y.saturating_sub(r);
        let y1 = (y + r + 1).min(h);
        for x in 0..w {
            let mut acc = horiz[y0 * w + x];
            if dilate {
                for yy in y0..y1 {
                    let v = horiz[yy * w + x];
                    if v > acc {
                        acc = v;
                    }
                }
            } else {
                for yy in y0..y1 {
                    let v = horiz[yy * w + x];
                    if v < acc {
                        acc = v;
                    }
                }
            }
            dst[x] = acc;
        }
    });
    out
}

/// Fast morphological Closing (Dilate -> Erode) at scaled resolution to erase dark specks,
/// shoe scuffs & footprints from the shadow ratio map while keeping broad studio shadows!
fn close_dark_features(ratio_map: &[f32], w: usize, h: usize, radius_full: usize) -> Vec<f32> {
    if radius_full < 2 || w < 16 || h < 16 {
        return ratio_map.to_vec();
    }
    let max_dim = 512usize;
    let scale = (max_dim as f32 / w.max(h) as f32).min(1.0);
    let sw = ((w as f32 * scale).round() as usize).max(16);
    let sh = ((h as f32 * scale).round() as usize).max(16);
    let sr = ((radius_full as f32 * scale).round() as usize).clamp(2, 18);

    let small = bilinear_mask(ratio_map, w, h, sw, sh);
    let dilated = morph_1ch(&small, sw, sh, sr, true);
    let closed = morph_1ch(&dilated, sw, sh, sr, false);
    let soft = box_blur_1ch(&closed, sw, sh, (sr / 2).clamp(2, 8));
    bilinear_mask(&soft, sw, sh, w, h)
}

fn solve_6x6(mut a: [[f64; 6]; 6], mut b: [f64; 6]) -> Option<[f64; 6]> {
    for i in 0..6 {
        let mut piv = i;
        let mut max_v = a[i][i].abs();
        for r in (i + 1)..6 {
            let v = a[r][i].abs();
            if v > max_v {
                max_v = v;
                piv = r;
            }
        }
        if max_v < 1e-12 {
            return None;
        }
        if piv != i {
            a.swap(i, piv);
            b.swap(i, piv);
        }
        let diag = a[i][i];
        for r in (i + 1)..6 {
            let factor = a[r][i] / diag;
            b[r] -= factor * b[i];
            for c in i..6 {
                a[r][c] -= factor * a[i][c];
            }
        }
    }
    let mut x = [0.0f64; 6];
    for i in (0..6).rev() {
        let mut sum = b[i];
        for c in (i + 1)..6 {
            sum -= a[i][c] * x[c];
        }
        x[i] = sum / a[i][i];
    }
    Some(x)
}

fn fit_robust_surface(rgb: &[f32], w: usize, h: usize, bg_weight: &[f32]) -> [[f64; 6]; 3] {
    let step = (w.max(h) / 140).max(1);
    let mut samples: Vec<(f64, f64, [f64; 3], f64)> = Vec::new();
    for y in (0..h).step_by(step) {
        let yn = (y as f64 / (h.max(2) - 1) as f64) * 2.0 - 1.0;
        for x in (0..w).step_by(step) {
            let idx = y * w + x;
            let wt = bg_weight[idx] as f64;
            if wt < 0.25 {
                continue;
            }
            let xn = (x as f64 / (w.max(2) - 1) as f64) * 2.0 - 1.0;
            samples.push((
                xn,
                yn,
                [rgb[idx * 3] as f64, rgb[idx * 3 + 1] as f64, rgb[idx * 3 + 2] as f64],
                wt,
            ));
        }
    }
    if samples.len() < 12 {
        return [[0.90, 0.0, 0.0, 0.0, 0.0, 0.0]; 3];
    }

    let mut coeffs = [[0.0f64; 6]; 3];
    for c in 0..3 {
        let mut irls = vec![1.0f64; samples.len()];
        let mut cur = [0.90, 0.0, 0.0, 0.0, 0.0, 0.0];
        for iter in 0..4 {
            let mut ata = [[0.0f64; 6]; 6];
            let mut atb = [0.0f64; 6];
            for (s_idx, &(xn, yn, col, base_w)) in samples.iter().enumerate() {
                let wt = base_w * irls[s_idx];
                let phi = [1.0, xn, yn, xn * xn, xn * yn, yn * yn];
                let val = col[c];
                for r in 0..6 {
                    atb[r] += wt * phi[r] * val;
                    for k in 0..6 {
                        ata[r][k] += wt * phi[r] * phi[k];
                    }
                }
            }
            for d in 1..6 {
                ata[d][d] += 1e-4;
            }
            if let Some(sol) = solve_6x6(ata, atb) {
                cur = sol;
            }
            if iter < 3 {
                for (s_idx, &(xn, yn, col, _)) in samples.iter().enumerate() {
                    let pred = cur[0]
                        + cur[1] * xn
                        + cur[2] * yn
                        + cur[3] * xn * xn
                        + cur[4] * xn * yn
                        + cur[5] * yn * yn;
                    let resid = col[c] - pred;
                    // Downweight dark scuffs/shadows asymmetrically so clean paper wins!
                    let scale = if resid < -0.025 { 0.015 } else { 0.05 };
                    irls[s_idx] = 1.0 / (1.0 + (resid / scale).powi(2));
                }
            }
        }
        coeffs[c] = cur;
    }
    coeffs
}

fn eval_surface(coeffs: &[[f64; 6]; 3], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h * 3];
    out.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        let yn = (y as f64 / (h.max(2) - 1) as f64) * 2.0 - 1.0;
        let yn2 = yn * yn;
        for x in 0..w {
            let xn = (x as f64 / (w.max(2) - 1) as f64) * 2.0 - 1.0;
            let xn2 = xn * xn;
            let xnyn = xn * yn;
            for c in 0..3 {
                let k = &coeffs[c];
                let v = k[0] + k[1] * xn + k[2] * yn + k[3] * xn2 + k[4] * xnyn + k[5] * yn2;
                row[x * 3 + c] = v.clamp(0.0, 1.0) as f32;
            }
        }
    });
    out
}

/// Estimate a soft subject protection mask from border paper colors when no AI/manual mask is attached.
fn estimate_border_subject_mask(rgb: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut sum = [0.0f64; 3];
    let mut cnt = 0.0f64;
    let bx = (w / 10).max(2);
    let by = (h / 10).max(2);
    for y in 0..h {
        for x in 0..w {
            if x < bx || x + bx >= w || y < by {
                let i = (y * w + x) * 3;
                sum[0] += rgb[i] as f64;
                sum[1] += rgb[i + 1] as f64;
                sum[2] += rgb[i + 2] as f64;
                cnt += 1.0;
            }
        }
    }
    let mean = [
        (sum[0] / cnt.max(1.0)) as f32,
        (sum[1] / cnt.max(1.0)) as f32,
        (sum[2] / cnt.max(1.0)) as f32,
    ];
    let raw: Vec<f32> = (0..(w * h))
        .into_par_iter()
        .map(|i| {
            let dr = rgb[i * 3] - mean[0];
            let dg = rgb[i * 3 + 1] - mean[1];
            let db = rgb[i * 3 + 2] - mean[2];
            let dist = (dr * dr + dg * dg + db * db).sqrt();
            ((dist - 0.12) / 0.16).clamp(0.0, 1.0)
        })
        .collect();
    box_blur_1ch(&raw, w, h, ((w.max(h) as f32) / 140.0).round().clamp(2.0, 12.0) as usize)
}

// ============================================================================
// 1. Studio Backdrop Clean (with Speck/Footprint Scrubbing, Shadows & Live Preview!)
// ============================================================================
pub struct StudioBackdropFilter;

fn run_studio_backdrop(src: &RgbaImage, user_mask: Option<&[f32]>, values: &ParamValues) -> RgbaImage {
    let w = src.width as usize;
    let h = src.height as usize;
    let n = w * h;
    let rgb = src.to_rgb_f32();

    let mode = values.get_choice("mode", 0); // 0=Gradient, 1=Solid, 2=Pure White
    let evenness = values.get_f32("evenness", 0.85).clamp(0.0, 1.0);
    let speck_lvl = values.get_f32("speck_removal", 0.85).clamp(0.0, 1.0);
    let preserve_shadows = values.get_f32("preserve_shadows", 0.55).clamp(0.0, 1.0);
    let shadow_zone = values.get_f32("shadow_zone", 0.85).clamp(0.0, 1.0);
    let grain = values.get_f32("grain", 0.18).clamp(0.0, 1.0);

    // Subject mask (1 = subject protected, 0 = backdrop to clean)
    let subject = match user_mask {
        Some(m) if m.len() == n => m.to_vec(),
        _ => estimate_border_subject_mask(&rgb, w, h),
    };
    let bg_weight: Vec<f32> = subject.par_iter().map(|&s| (1.0 - s).clamp(0.0, 1.0)).collect();

    // 1. Fit smooth 2D polynomial backdrop surface
    let coeffs = fit_robust_surface(&rgb, w, h, &bg_weight);
    let poly_rgb = eval_surface(&coeffs, w, h);

    let mut clean_rgb = match mode {
        1 => {
            // Solid Even color
            let c0 = [coeffs[0][0].clamp(0.0, 1.0) as f32, coeffs[1][0].clamp(0.0, 1.0) as f32, coeffs[2][0].clamp(0.0, 1.0) as f32];
            let mut out = vec![0.0f32; n * 3];
            out.par_chunks_mut(3).for_each(|px| px.copy_from_slice(&c0));
            out
        }
        2 => {
            // High-Key Pure White (0.985)
            vec![0.985f32; n * 3]
        }
        _ => {
            // Smooth Gradient (blended by evenness with original)
            poly_rgb
                .par_iter()
                .zip(rgb.par_iter())
                .map(|(&p, &o)| o * (1.0 - evenness) + p * evenness)
                .collect()
        }
    };

    // 2. Floor shadow preservation WITH automated speck, scuff & footprint scrubbing!
    if preserve_shadows > 0.01 {
        let mut raw_ratio = vec![1.0f32; n];
        raw_ratio.par_iter_mut().enumerate().for_each(|(i, r_out)| {
            let l_orig = 0.299 * rgb[i * 3] + 0.587 * rgb[i * 3 + 1] + 0.114 * rgb[i * 3 + 2];
            let l_poly = (0.299 * poly_rgb[i * 3] + 0.587 * poly_rgb[i * 3 + 1] + 0.114 * poly_rgb[i * 3 + 2]).max(0.05);
            *r_out = (l_orig / l_poly).clamp(0.15, 1.0);
        });

        let clean_ratio = if speck_lvl > 0.05 {
            let rad = ((w.max(h) as f32) * (0.012 + 0.026 * speck_lvl)).round() as usize;
            let closed = close_dark_features(&raw_ratio, w, h, rad.clamp(4, 96));
            raw_ratio
                .par_iter()
                .zip(closed.par_iter())
                .map(|(&raw, &cl)| raw * (1.0 - speck_lvl) + cl * speck_lvl)
                .collect::<Vec<f32>>()
        } else {
            raw_ratio
        };

        let prox_r = ((w.max(h) as f32) / 36.0).round().clamp(6.0, 48.0) as usize;
        let proximity = box_blur_1ch(&subject, w, h, prox_r);

        let mut shadow_map = vec![1.0f32; n];
        shadow_map.par_iter_mut().enumerate().for_each(|(i, out_s)| {
            let y = i / w;
            let deficit = (1.0 - clean_ratio[i] - 0.035).max(0.0) / (1.0 - 0.035);
            if deficit <= 0.0 {
                *out_s = 1.0;
                return;
            }
            let y_norm = y as f32 / (h.max(2) - 1) as f32;
            let floor_bias = ((y_norm - 0.35) / 0.45).clamp(0.0, 1.0);
            let near_subj = (proximity[i] * 3.0).clamp(0.0, 1.0);
            let spatial = if speck_lvl > 0.25 {
                let contact = near_subj * (0.45 + 0.55 * floor_bias);
                let broad = (floor_bias * 0.7 + near_subj * 0.6).clamp(0.0, 1.0);
                broad * (1.0 - speck_lvl * 0.55) + contact * (speck_lvl * 0.55)
            } else {
                (floor_bias * 0.7 + near_subj * 0.6).clamp(0.0, 1.0)
            };
            let zone_w = (1.0 - shadow_zone) + shadow_zone * spatial;
            let keep = (preserve_shadows * zone_w).clamp(0.0, 1.0);
            *out_s = (1.0 - deficit * keep).clamp(0.10, 1.0);
        });

        let sh_r = ((w.max(h) as f32) / 300.0).round().clamp(3.0, 10.0) as usize;
        let shadow_smooth = box_blur_1ch(&shadow_map, w, h, sh_r);
        clean_rgb.par_chunks_mut(3).enumerate().for_each(|(i, px)| {
            let s = shadow_smooth[i];
            px[0] = (px[0] * s).clamp(0.0, 1.0);
            px[1] = (px[1] * s).clamp(0.0, 1.0);
            px[2] = (px[2] * s).clamp(0.0, 1.0);
        });
    }

    // 3. Anti-banding studio paper grain + composite subject cleanly back on top!
    let grain_amp = grain * 0.018;
    if src.f32_data.is_some() {
        let mut fout = vec![1.0f32; n * 4];
        fout.par_chunks_mut(4).enumerate().for_each(|(i, dst)| {
            let x = i % w;
            let y = i / w;
            let subj_w = subject[i];
            let g = if grain_amp > 1e-5 { hash_noise(x, y, 17) * grain_amp } else { 0.0 };
            for c in 0..3 {
                let bg_v = (clean_rgb[i * 3 + c] + g).clamp(0.0, 1.0);
                dst[c] = (bg_v * (1.0 - subj_w) + rgb[i * 3 + c] * subj_w).clamp(0.0, 1.0);
            }
            dst[3] = src.f32_data.as_ref().map_or(1.0, |f| f[i * 4 + 3]);
        });
        return RgbaImage::from_rgba_f32(src.width, src.height, fout);
    }

    let mut out = vec![255u8; n * 4];
    out.par_chunks_mut(4).enumerate().for_each(|(i, dst)| {
        let x = i % w;
        let y = i / w;
        let subj_w = subject[i];
        let g = if grain_amp > 1e-5 { hash_noise(x, y, 17) * grain_amp } else { 0.0 };
        for c in 0..3 {
            let bg_v = (clean_rgb[i * 3 + c] + g).clamp(0.0, 1.0);
            let final_v = bg_v * (1.0 - subj_w) + rgb[i * 3 + c] * subj_w;
            dst[c] = (final_v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
        dst[3] = src.data[i * 4 + 3];
    });

    RgbaImage { width: src.width, height: src.height, data: out, f32_data: None }
}

impl FilterModule for StudioBackdropFilter {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.backdrop.clean",
            name: "Studio Backdrop Clean",
            short: "BG",
            version: "0.2.0",
            description: "Smooths paper sweeps, scrubs specks & dirty footprints, preserves floor shadows (Live Preview!)",
            accent: [120, 210, 255],
        }
    }

    fn params(&self) -> Vec<ParamSpec> {
        vec![
            ParamSpec {
                key: "mode",
                label: "Backdrop Style",
                kind: ParamKind::Choice {
                    options: &["Smooth Gradient", "Solid Even", "Pure White (High-Key)"],
                    default: 0,
                },
            },
            ParamSpec {
                key: "evenness",
                label: "Evenness",
                kind: ParamKind::Float { min: 0.0, max: 1.0, default: 0.85, suffix: "" },
            },
            ParamSpec {
                key: "speck_removal",
                label: "Speck & Footprint Scrub",
                kind: ParamKind::Float { min: 0.0, max: 1.0, default: 0.85, suffix: "" },
            },
            ParamSpec {
                key: "preserve_shadows",
                label: "Keep Floor Shadows",
                kind: ParamKind::Float { min: 0.0, max: 1.0, default: 0.55, suffix: "" },
            },
            ParamSpec {
                key: "shadow_zone",
                label: "Floor Shadow Focus",
                kind: ParamKind::Float { min: 0.0, max: 1.0, default: 0.85, suffix: "" },
            },
            ParamSpec {
                key: "grain",
                label: "Anti-Banding Grain",
                kind: ParamKind::Float { min: 0.0, max: 1.0, default: 0.18, suffix: "" },
            },
        ]
    }

    fn supports_live_preview(&self) -> bool {
        true
    }

    fn preview(&self, src: &RgbaImage, mask: Option<&[f32]>, values: &ParamValues) -> RgbaImage {
        run_studio_backdrop(src, mask, values)
    }

    fn apply(&self, doc: &mut Document, values: &ParamValues) -> Result<String, String> {
        let comp = doc.composite();
        let mask = doc.active_mask_f32();
        let out = run_studio_backdrop(&comp, mask.as_deref(), values);
        doc.add_layer("Clean Studio Backdrop", out);
        Ok("Added 'Clean Studio Backdrop' layer.".into())
    }
}

// ============================================================================
// 2. Narrow Paper Roll Seamless Extend (with Live Canvas Preview!)
// ============================================================================
pub struct BackdropExtendFilter;

fn run_backdrop_extend(src: &RgbaImage, values: &ParamValues) -> RgbaImage {
    let left_pct = values.get_f32("extend_left", 15.0).clamp(0.0, 50.0) / 100.0;
    let right_pct = values.get_f32("extend_right", 15.0).clamp(0.0, 50.0) / 100.0;
    let top_pct = values.get_f32("extend_top", 0.0).clamp(0.0, 50.0) / 100.0;
    let grain = values.get_f32("grain", 0.18).clamp(0.0, 1.0);

    let sw = src.width as usize;
    let sh = src.height as usize;
    let pad_l = (sw as f32 * left_pct).round() as usize;
    let pad_r = (sw as f32 * right_pct).round() as usize;
    let pad_t = (sh as f32 * top_pct).round() as usize;
    let nw = sw + pad_l + pad_r;
    let nh = sh + pad_t;
    if pad_l == 0 && pad_r == 0 && pad_t == 0 {
        return src.clone();
    }

    // Fit smooth surface on border strips of the original photo
    let rgb = src.to_rgb_f32();
    let mut border_w = vec![0.0f32; sw * sh];
    let bx = (sw / 7).max(4);
    let by = (sh / 7).max(4);
    for y in 0..sh {
        for x in 0..sw {
            if x < bx || x + bx >= sw || y < by {
                border_w[y * sw + x] = 1.0;
            }
        }
    }
    let coeffs = fit_robust_surface(&rgb, sw, sh, &border_w);

    // Precompute edge strip average columns/row for 0-seam continuity!
    let strip = (sw / 40).clamp(2, 12);
    let mut left_col = vec![[0.0f32; 3]; sh];
    let mut right_col = vec![[0.0f32; 3]; sh];
    for y in 0..sh {
        for c in 0..3 {
            let mut sl = 0.0f32;
            let mut sr = 0.0f32;
            for k in 0..strip {
                sl += rgb[(y * sw + k) * 3 + c];
                sr += rgb[(y * sw + (sw - 1 - k)) * 3 + c];
            }
            left_col[y][c] = sl / strip as f32;
            right_col[y][c] = sr / strip as f32;
        }
    }

    let grain_amp = grain * 0.018;
    let mut out = vec![255u8; nw * nh * 4];
    out.par_chunks_mut(nw * 4).enumerate().for_each(|(y, row)| {
        let sy_f = (y as isize - pad_t as isize).clamp(0, (sh - 1) as isize) as usize;
        let yn = (sy_f as f64 / (sh.max(2) - 1) as f64) * 2.0 - 1.0;
        for x in 0..nw {
            let di = x * 4;
            if y >= pad_t && x >= pad_l && x < pad_l + sw {
                let si = ((y - pad_t) * sw + (x - pad_l)) * 4;
                row[di..di + 4].copy_from_slice(&src.data[si..si + 4]);
            } else {
                let sx_f = (x as isize - pad_l as isize).clamp(0, (sw - 1) as isize) as usize;
                let xn = (sx_f as f64 / (sw.max(2) - 1) as f64) * 2.0 - 1.0;
                // Distance from original photo edge blends seam pixel smoothly into polynomial surface
                let dist_x = if x < pad_l {
                    (pad_l - x) as f32
                } else if x >= pad_l + sw {
                    (x - (pad_l + sw) + 1) as f32
                } else {
                    0.0
                };
                let dist_y = if y < pad_t { (pad_t - y) as f32 } else { 0.0 };
                let dist = (dist_x * dist_x + dist_y * dist_y).sqrt();
                let fade = (dist / (sw.max(sh) as f32 * 0.14).max(16.0)).clamp(0.0, 1.0);
                let g = hash_noise(x, y, 73) * grain_amp;

                let edge_rgb = if x < pad_l {
                    left_col[sy_f]
                } else if x >= pad_l + sw {
                    right_col[sy_f]
                } else {
                    [
                        rgb[sx_f * 3],
                        rgb[sx_f * 3 + 1],
                        rgb[sx_f * 3 + 2],
                    ]
                };

                for c in 0..3 {
                    let k = &coeffs[c];
                    let poly = (k[0] + k[1] * xn + k[2] * yn + k[3] * xn * xn + k[4] * xn * yn + k[5] * yn * yn)
                        .clamp(0.0, 1.0) as f32;
                    let v = (edge_rgb[c] * (1.0 - fade) + poly * fade + g).clamp(0.0, 1.0);
                    row[di + c] = (v * 255.0 + 0.5) as u8;
                }
                row[di + 3] = 255;
            }
        }
    });

    RgbaImage { width: nw as u32, height: nh as u32, data: out, f32_data: None }
}

impl FilterModule for BackdropExtendFilter {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.backdrop.extend",
            name: "Seamless Roll Extend",
            short: "EX",
            version: "0.2.0",
            description: "Seamlessly widens narrow studio paper rolls Left/Right/Top with zero AI hallucinations",
            accent: [155, 195, 255],
        }
    }

    fn params(&self) -> Vec<ParamSpec> {
        vec![
            ParamSpec {
                key: "extend_left",
                label: "Extend Left",
                kind: ParamKind::Float { min: 0.0, max: 45.0, default: 15.0, suffix: "%" },
            },
            ParamSpec {
                key: "extend_right",
                label: "Extend Right",
                kind: ParamKind::Float { min: 0.0, max: 45.0, default: 15.0, suffix: "%" },
            },
            ParamSpec {
                key: "extend_top",
                label: "Extend Top",
                kind: ParamKind::Float { min: 0.0, max: 45.0, default: 0.0, suffix: "%" },
            },
            ParamSpec {
                key: "grain",
                label: "Paper Grain",
                kind: ParamKind::Float { min: 0.0, max: 1.0, default: 0.18, suffix: "" },
            },
        ]
    }

    fn supports_live_preview(&self) -> bool {
        true
    }

    fn preview(&self, src: &RgbaImage, _mask: Option<&[f32]>, values: &ParamValues) -> RgbaImage {
        run_backdrop_extend(src, values)
    }

    fn apply(&self, doc: &mut Document, values: &ParamValues) -> Result<String, String> {
        let comp = doc.composite();
        let out = run_backdrop_extend(&comp, values);
        let (nw, nh) = (out.width, out.height);
        doc.replace_with_canvas("Extended Studio Roll", out);
        Ok(format!("Extended studio backdrop canvas seamlessly to {nw}×{nh}."))
    }
}

// ============================================================================
// 3. Quick Studio Tone (with Live Canvas Preview!)
// ============================================================================
pub struct QuickToneFilter;

fn run_quick_tone(src: &RgbaImage, values: &ParamValues) -> RgbaImage {
    let exp_gain = 2.0f32.powf(values.get_f32("exposure", 0.0));
    let contrast = 1.0 + values.get_f32("contrast", 10.0) / 100.0;
    let sat = 1.0 + values.get_f32("saturation", 0.0) / 100.0;

    if let Some(ref fsrc) = src.f32_data {
        let mut fout = fsrc.clone();
        fout.par_chunks_mut(4).for_each(|px| {
            let mut r = px[0] * exp_gain;
            let mut g = px[1] * exp_gain;
            let mut b = px[2] * exp_gain;
            r = (r - 0.5) * contrast + 0.5;
            g = (g - 0.5) * contrast + 0.5;
            b = (b - 0.5) * contrast + 0.5;
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            px[0] = (luma + (r - luma) * sat).clamp(0.0, 1.0);
            px[1] = (luma + (g - luma) * sat).clamp(0.0, 1.0);
            px[2] = (luma + (b - luma) * sat).clamp(0.0, 1.0);
        });
        return RgbaImage::from_rgba_f32(src.width, src.height, fout);
    }

    let mut out_data = src.data.clone();
    out_data.par_chunks_mut(4).for_each(|px| {
        let mut r = (px[0] as f32 / 255.0) * exp_gain;
        let mut g = (px[1] as f32 / 255.0) * exp_gain;
        let mut b = (px[2] as f32 / 255.0) * exp_gain;
        r = (r - 0.5) * contrast + 0.5;
        g = (g - 0.5) * contrast + 0.5;
        b = (b - 0.5) * contrast + 0.5;
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        r = luma + (r - luma) * sat;
        g = luma + (g - luma) * sat;
        b = luma + (b - luma) * sat;
        px[0] = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        px[1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        px[2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    });

    RgbaImage { width: src.width, height: src.height, data: out_data, f32_data: None }
}

impl FilterModule for QuickToneFilter {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.tone.quick_v1",
            name: "Quick Studio Tone",
            short: "TN",
            version: "0.2.0",
            description: "Non-destructive Exposure, Contrast & Saturation with real-time canvas preview",
            accent: [255, 195, 110],
        }
    }

    fn params(&self) -> Vec<ParamSpec> {
        vec![
            ParamSpec {
                key: "exposure",
                label: "Exposure (EV)",
                kind: ParamKind::Float { min: -2.0, max: 2.0, default: 0.0, suffix: " EV" },
            },
            ParamSpec {
                key: "contrast",
                label: "Contrast",
                kind: ParamKind::Float { min: -50.0, max: 50.0, default: 10.0, suffix: "%" },
            },
            ParamSpec {
                key: "saturation",
                label: "Saturation",
                kind: ParamKind::Float { min: -100.0, max: 100.0, default: 0.0, suffix: "%" },
            },
        ]
    }

    fn supports_live_preview(&self) -> bool {
        true
    }

    fn preview(&self, src: &RgbaImage, _mask: Option<&[f32]>, values: &ParamValues) -> RgbaImage {
        run_quick_tone(src, values)
    }

    fn apply(&self, doc: &mut Document, values: &ParamValues) -> Result<String, String> {
        let comp = doc.composite();
        let out = run_quick_tone(&comp, values);
        doc.add_layer("Quick Studio Tone", out);
        Ok("Added 'Quick Studio Tone' layer.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kroma_core::ModuleRegistry;

    #[test]
    fn backdrop_filters_preview_and_apply_cleanly() {
        let mut doc = Document::from_image("Studio", RgbaImage::new_solid(64, 64, [230, 228, 225, 255]));
        let mut reg = ModuleRegistry::default();
        reg.register_filter(StudioBackdropFilter);
        reg.register_filter(BackdropExtendFilter);
        reg.register_filter(QuickToneFilter);

        assert_eq!(reg.filters.len(), 3);
        assert!(reg.filters[0].module.supports_live_preview());

        let vals = ParamValues::from_specs(&reg.filters[0].module.params());
        let prev = reg.filters[0].module.preview(&doc.composite(), None, &vals);
        assert_eq!(prev.width, 64);

        let msg = reg.filters[0].module.apply(&mut doc, &vals).expect("backdrop clean");
        assert!(msg.contains("Backdrop"));
        assert_eq!(doc.layers.len(), 2);

        // Test seamless extend expands width cleanly
        let ext_vals = ParamValues::from_specs(&reg.filters[1].module.params());
        let ext_prev = reg.filters[1].module.preview(&doc.composite(), None, &ext_vals);
        assert!(ext_prev.width > 64);
    }
}
