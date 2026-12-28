//! 24-Patch ColorChecker Studio Calibration Engine (Pure Rust, Zero External Deps!).
//!
//! Supports X-Rite / Calibrite **ColorChecker Classic 24** and Datacolor **SpyderCheckr 24**:
//! - Exact projective homography mapping 4 draggable corner patch centers -> all 24 grid centers
//! - Regularized weighted linear-light 3×3 Color Correction Matrix (CCM) solver
//! - Neutral gray & portrait skin tone weighting for studio-accurate color reproduction
//! - Per-patch & mean perceptual ΔE (CIE Lab / Oklab) accuracy reporting
//! - Persistent named Shoot Calibration Profiles (`~/.config/kroma/color_profiles.json`)

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::color::soft_gamut_compress_linear_srgb;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorCheckerChart {
    /// X-Rite / Calibrite ColorChecker Classic 24 (post-2014 D65 sRGB reference).
    Classic24,
    /// Datacolor SpyderCheckr 24 (D65 sRGB reference).
    Spyder24,
}

impl ColorCheckerChart {
    pub const ALL: [ColorCheckerChart; 2] = [ColorCheckerChart::Classic24, ColorCheckerChart::Spyder24];

    pub fn label(self) -> &'static str {
        match self {
            Self::Classic24 => "ColorChecker Classic 24 (X-Rite / Calibrite)",
            Self::Spyder24 => "SpyderCheckr 24 (Datacolor)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Classic24 => "Classic 24",
            Self::Spyder24 => "Spyder 24",
        }
    }

    /// Returns the 24 standard D65 sRGB `[r, g, b]` (`0..=255`) reference values in row-major order:
    /// Row 0 (0..6): Dark Skin .. Bluish Green
    /// Row 1 (6..12): Orange .. Orange Yellow
    /// Row 2 (12..18): Blue .. Cyan
    /// Row 3 (18..24): White 9.5 .. Black 2.0 (6 neutral grayscale patches!)
    pub fn reference_srgb_u8(self) -> [[u8; 3]; 24] {
        match self {
            Self::Classic24 => [
                // Row 0: Natural & foliage/sky
                [115, 82, 68],   // 0: Dark Skin
                [194, 150, 130], // 1: Light Skin
                [98, 122, 157],  // 2: Blue Sky
                [87, 108, 67],   // 3: Foliage
                [133, 128, 177], // 4: Blue Flower
                [103, 189, 170], // 5: Bluish Green
                // Row 1: Secondary & chromatic
                [214, 126, 44],  // 6: Orange
                [80, 91, 166],   // 7: Purplish Blue
                [193, 90, 99],   // 8: Moderate Red
                [94, 60, 108],   // 9: Purple
                [157, 188, 64],  // 10: Yellow Green
                [224, 163, 46],  // 11: Orange Yellow
                // Row 2: Primaries & CMY
                [56, 61, 150],   // 12: Blue
                [70, 148, 73],   // 13: Green
                [175, 54, 60],   // 14: Red
                [231, 199, 31],  // 15: Yellow
                [187, 86, 149],  // 16: Magenta
                [8, 133, 161],   // 17: Cyan
                // Row 3: 6 Neutral Grayscale patches (White -> Black)
                [243, 243, 242], // 18: White 9.5
                [200, 200, 200], // 19: Neutral 8
                [160, 160, 160], // 20: Neutral 6.5
                [122, 122, 121], // 21: Neutral 5
                [85, 85, 85],    // 22: Neutral 3.5
                [52, 52, 52],    // 23: Black 2
            ],
            Self::Spyder24 => [
                // Row 0
                [118, 82, 66],   // 0: Dark Skin
                [196, 149, 131], // 1: Light Skin
                [94, 121, 156],  // 2: Blue Sky
                [91, 109, 68],   // 3: Foliage
                [130, 127, 175], // 4: Blue Flower
                [98, 189, 172],  // 5: Bluish Green
                // Row 1
                [218, 124, 46],  // 6: Orange
                [75, 92, 168],   // 7: Purplish Blue
                [194, 86, 98],   // 8: Moderate Red
                [93, 60, 106],   // 9: Purple
                [161, 189, 64],  // 10: Yellow Green
                [227, 162, 42],  // 11: Orange Yellow
                // Row 2
                [46, 62, 148],   // 12: Blue
                [72, 149, 73],   // 13: Green
                [178, 52, 58],   // 14: Red
                [235, 199, 34],  // 15: Yellow
                [188, 84, 149],  // 16: Magenta
                [14, 134, 164],  // 17: Cyan
                // Row 3: 6 Neutral Grayscale patches
                [245, 245, 243], // 18: White
                [202, 202, 202], // 19: Light Gray
                [162, 162, 162], // 20: Mid Light Gray
                [122, 122, 122], // 21: Mid Gray
                [84, 84, 84],    // 22: Dark Gray
                [48, 48, 48],    // 23: Black
            ],
        }
    }

    pub fn corner_labels(self) -> [&'static str; 4] {
        ["1: Dark Skin (TL)", "2: Cyan-Green (TR)", "3: Black (BR)", "4: White (BL)"]
    }
}

/// Output of solving a 24-patch ColorChecker calibration.
#[derive(Clone, Debug)]
pub struct ColorCalibrationResult {
    /// Linear-light `3×3` Color Correction Matrix.
    pub ccm: [[f32; 3]; 3],
    /// Mean perceptual ΔE (Oklab×100, similar scale to CIE ΔE*00) before calibration.
    pub delta_e_before: f32,
    /// Mean perceptual ΔE after calibration.
    pub delta_e_after: f32,
    /// Max single-patch ΔE after calibration.
    pub max_delta_e_after: f32,
    /// Measured sRGB patches (`0..=1`) before calibration.
    pub measured_srgb: [[f32; 3]; 24],
    /// Calibrated sRGB patches (`0..=1`) after applying `ccm`.
    pub calibrated_srgb: [[f32; 3]; 24],
}

/// Reusable saved Studio Color Calibration Profile (saved in `~/.config/kroma/color_profiles.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorCalibrationPreset {
    pub name: String,
    pub chart: ColorCheckerChart,
    pub ccm: [[f32; 3]; 3],
    pub preserve_luma: bool,
    pub delta_e_before: f32,
    pub delta_e_after: f32,
}

#[inline]
fn srgb_to_lin(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn lin_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Computes exact projective homography mapping unit square `(0,0),(1,0),(1,1),(0,1)`
/// to arbitrary convex quad `[p0 (TL), p1 (TR), p2 (BR), p3 (BL)]`, returning all 24 patch centers
/// (6 columns × 4 rows) where corners align directly with the centers of the 4 corner patches!
pub fn project_colorchecker_24_centers(corners: [[f32; 2]; 4]) -> [[f32; 2]; 24] {
    let [p0, p1, p2, p3] = corners;
    // Closed-form projective square-to-quad homography (Heckbert 1989)
    let dx1 = p1[0] - p2[0];
    let dx2 = p3[0] - p2[0];
    let sx = p0[0] - p1[0] + p2[0] - p3[0];
    let dy1 = p1[1] - p2[1];
    let dy2 = p3[1] - p2[1];
    let sy = p0[1] - p1[1] + p2[1] - p3[1];

    let det = dx1 * dy2 - dy1 * dx2;
    let (g, h) = if det.abs() > 1e-6 {
        ((sx * dy2 - sy * dx2) / det, (dx1 * sy - dy1 * sx) / det)
    } else {
        (0.0, 0.0)
    };
    let a = p1[0] - p0[0] + g * p1[0];
    let b = p3[0] - p0[0] + h * p3[0];
    let c = p0[0];
    let d = p1[1] - p0[1] + g * p1[1];
    let e = p3[1] - p0[1] + h * p3[1];
    let f = p0[1];

    let mut centers = [[0.0f32; 2]; 24];
    for row in 0..4 {
        let v = row as f32 / 3.0;
        for col in 0..6 {
            let u = col as f32 / 5.0;
            let denom = (g * u + h * v + 1.0).max(1e-5);
            centers[row * 6 + col] = [(a * u + b * v + c) / denom, (d * u + e * v + f) / denom];
        }
    }
    centers
}

/// Computes exact textbook CIE 1976 L*a*b* ΔE distance between two linear sRGB colors (D65 white point).
/// Industry-standard ColorChecker scale: `< 2.0` = studio reference, `2–4` = excellent, `> 8` = strong color cast.
#[inline]
pub fn perceptual_delta_e_linear(a_lin: [f32; 3], b_lin: [f32; 3]) -> f32 {
    #[inline]
    fn lin_srgb_to_lab(c: [f32; 3]) -> [f32; 3] {
        let r = c[0].max(0.0);
        let g = c[1].max(0.0);
        let b = c[2].max(0.0);
        let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
        let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
        let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
        let f = |t: f32| -> f32 {
            if t > 0.008856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        };
        let fx = f(x);
        let fy = f(y);
        let fz = f(z);
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }
    let la = lin_srgb_to_lab(a_lin);
    let lb = lin_srgb_to_lab(b_lin);
    let dl = la[0] - lb[0];
    let da = la[1] - lb[1];
    let db = la[2] - lb[2];
    (dl * dl + da * da + db * db).sqrt()
}

/// Blends a `3×3` CCM with Identity by `strength` (`0.0..=1.0`) once per scanline for blazing speed!
#[inline]
pub fn blend_ccm_with_identity(ccm: &[[f32; 3]; 3], strength: f32) -> [[f32; 3]; 3] {
    let s = strength.clamp(0.0, 1.0);
    let inv = 1.0 - s;
    [
        [inv + ccm[0][0] * s, ccm[0][1] * s, ccm[0][2] * s],
        [ccm[1][0] * s, inv + ccm[1][1] * s, ccm[1][2] * s],
        [ccm[2][0] * s, ccm[2][1] * s, inv + ccm[2][2] * s],
    ]
}

/// Applies a pre-blended linear-light `3×3` Color Correction Matrix to an sRGB pixel `[r, g, b]` (`0..=1`).
#[inline]
pub fn apply_ccm_srgb(srgb: [f32; 3], mat: &[[f32; 3]; 3], preserve_luma: bool) -> [f32; 3] {
    let lr = srgb_to_lin(srgb[0]);
    let lg = srgb_to_lin(srgb[1]);
    let lb = srgb_to_lin(srgb[2]);
    let mut or = mat[0][0] * lr + mat[0][1] * lg + mat[0][2] * lb;
    let mut og = mat[1][0] * lr + mat[1][1] * lg + mat[1][2] * lb;
    let mut ob = mat[2][0] * lr + mat[2][1] * lg + mat[2][2] * lb;
    if preserve_luma {
        let y_in = 0.2126729 * lr + 0.7151522 * lg + 0.0721750 * lb;
        let y_out = 0.2126729 * or.max(0.0) + 0.7151522 * og.max(0.0) + 0.0721750 * ob.max(0.0);
        if y_in > 1e-6 && y_out > 1e-6 {
            let k = (y_in / y_out).clamp(0.45, 2.25);
            or *= k;
            og *= k;
            ob *= k;
        }
    }
    let [cr, cg, cb] = soft_gamut_compress_linear_srgb([or, og, ob]);
    [lin_to_srgb(cr), lin_to_srgb(cg), lin_to_srgb(cb)]
}

/// Solves a 3×3 linear system `A x = b` with partial pivoting.
fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut piv = col;
        let mut max_v = a[col][col].abs();
        for r in (col + 1)..3 {
            if a[r][col].abs() > max_v {
                max_v = a[r][col].abs();
                piv = r;
            }
        }
        if max_v < 1e-12 {
            return None;
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let diag = a[col][col];
        for r in (col + 1)..3 {
            let f = a[r][col] / diag;
            for c in col..3 {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = [0.0f64; 3];
    for r in (0..3).rev() {
        let mut s = b[r];
        for c in (r + 1)..3 {
            s -= a[r][c] * x[c];
        }
        x[r] = s / a[r][r];
    }
    Some(x)
}

/// Solves an optimal regularized weighted Linear-Light `3×3` Color Correction Matrix from 24 sampled sRGB patches!
///
/// - Neutral patches (indices `18..24`) and portrait skin patches (`0, 1`) receive elevated weight so
///   white balance, backdrops, and skin tones stay ultra-accurate.
/// - When `preserve_luma == true`, exposure is normalized to neutral gray (`y_in ≈ y_out`) so calibration
///   corrects color cast & primaries cleanly without unexpectedly shifting studio exposure.
pub fn calibrate_colorchecker(
    chart: ColorCheckerChart,
    sampled_srgb: &[[f32; 3]; 24],
    preserve_luma: bool,
) -> ColorCalibrationResult {
    let refs_u8 = chart.reference_srgb_u8();
    let mut ref_lin = [[0.0f32; 3]; 24];
    let mut meas_lin = [[0.0f32; 3]; 24];

    for i in 0..24 {
        for c in 0..3 {
            ref_lin[i][c] = srgb_to_lin(refs_u8[i][c] as f32 / 255.0);
            meas_lin[i][c] = srgb_to_lin(sampled_srgb[i][c]);
        }
    }

    // Optional exposure scale normalization before computing ΔE & solving CCM if preserve_luma is true
    let mut exp_scale = 1.0f64;
    if preserve_luma {
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        for i in 18..23 {
            let ym = 0.2126729 * meas_lin[i][0] as f64 + 0.7151522 * meas_lin[i][1] as f64 + 0.0721750 * meas_lin[i][2] as f64;
            let yr = 0.2126729 * ref_lin[i][0] as f64 + 0.7151522 * ref_lin[i][1] as f64 + 0.0721750 * ref_lin[i][2] as f64;
            num += ym * yr;
            den += ym * ym;
        }
        if den > 1e-6 && num > 1e-6 {
            exp_scale = (num / den).clamp(0.35, 3.0);
        }
    }

    // Build weighted normal equations: (A^T W A + λ I) m_ch = A^T W b_ch + λ e_ch
    let lambda = 0.0025f64;
    let mut ata = [[0.0f64; 3]; 3];
    let mut atb = [[0.0f64; 3]; 3]; // atb[out_ch][in_ch]

    for i in 0..24 {
        // Weight skin tones (0,1) & mid-neutrals (19..22) higher for crisp portrait & backdrop accuracy;
        // down-weight clipped white (>0.96) or crushed black (<0.015) patches!
        let max_c = sampled_srgb[i][0].max(sampled_srgb[i][1]).max(sampled_srgb[i][2]);
        let min_c = sampled_srgb[i][0].min(sampled_srgb[i][1]).min(sampled_srgb[i][2]);
        let mut w = if i == 0 || i == 1 {
            2.2f64 // Dark Skin & Light Skin
        } else if (19..=22).contains(&i) {
            2.5f64 // Mid-neutral grayscale anchors
        } else if i == 18 || i == 23 {
            1.2f64 // White & Black endpoints
        } else {
            1.0f64
        };
        if max_c > 0.97 || min_c < 0.012 {
            w *= 0.25;
        }

        let m = [
            meas_lin[i][0] as f64 * exp_scale,
            meas_lin[i][1] as f64 * exp_scale,
            meas_lin[i][2] as f64 * exp_scale,
        ];
        let r = [ref_lin[i][0] as f64, ref_lin[i][1] as f64, ref_lin[i][2] as f64];

        for r_i in 0..3 {
            for c_i in 0..3 {
                ata[r_i][c_i] += w * m[r_i] * m[c_i];
            }
            for out_c in 0..3 {
                atb[out_c][r_i] += w * m[r_i] * r[out_c];
            }
        }
    }

    for k in 0..3 {
        ata[k][k] += lambda;
        atb[k][k] += lambda;
    }

    let mut ccm = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for out_c in 0..3 {
        if let Some(row) = solve_3x3(ata, atb[out_c]) {
            // If preserve_luma is false, bake exp_scale directly into ccm; if true, undo exp_scale
            // so the matrix itself is gain-neutral around 1.0!
            let mul = if preserve_luma { exp_scale } else { 1.0 };
            let _ = mul;
            for in_c in 0..3 {
                // When preserve_luma == true, `m` was multiplied by `exp_scale`, so `row * exp_scale`
                // maps unscaled `meas_lin` to `ref_lin`; dividing by `exp_scale` keeps exposure neutral!
                let val = if preserve_luma { row[in_c] } else { row[in_c] * exp_scale };
                ccm[out_c][in_c] = (val as f32).clamp(-2.5, 4.0);
            }
        }
    }

    // Evaluate Before & After ΔE (with exposure matched if preserve_luma so ΔE reflects color accuracy!)
    let mut sum_before = 0.0f32;
    let mut sum_after = 0.0f32;
    let mut max_after = 0.0f32;
    let mut calibrated_srgb = [[0.0f32; 3]; 24];

    for i in 0..24 {
        let m_eval = if preserve_luma {
            [
                (meas_lin[i][0] as f64 * exp_scale) as f32,
                (meas_lin[i][1] as f64 * exp_scale) as f32,
                (meas_lin[i][2] as f64 * exp_scale) as f32,
            ]
        } else {
            meas_lin[i]
        };
        sum_before += perceptual_delta_e_linear(m_eval, ref_lin[i]);

        let out_srgb = apply_ccm_srgb(sampled_srgb[i], &ccm, preserve_luma);
        calibrated_srgb[i] = out_srgb;
        let out_lin = [
            srgb_to_lin(out_srgb[0]),
            srgb_to_lin(out_srgb[1]),
            srgb_to_lin(out_srgb[2]),
        ];
        let out_eval = if preserve_luma {
            [
                (out_lin[0] as f64 * exp_scale) as f32,
                (out_lin[1] as f64 * exp_scale) as f32,
                (out_lin[2] as f64 * exp_scale) as f32,
            ]
        } else {
            out_lin
        };
        let de = perceptual_delta_e_linear(out_eval, ref_lin[i]);
        sum_after += de;
        max_after = max_after.max(de);
    }

    ColorCalibrationResult {
        ccm,
        delta_e_before: (sum_before / 24.0 * 10.0).round() / 10.0,
        delta_e_after: (sum_after / 24.0 * 10.0).round() / 10.0,
        max_delta_e_after: (max_after * 10.0).round() / 10.0,
        measured_srgb: *sampled_srgb,
        calibrated_srgb,
    }
}

fn color_profiles_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("kroma").join("color_profiles.json")
}

pub fn load_color_calibration_presets() -> Vec<ColorCalibrationPreset> {
    let path = color_profiles_path();
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_color_calibration_presets(presets: &[ColorCalibrationPreset]) {
    let path = color_profiles_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(presets) {
        let _ = std::fs::write(path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colorchecker_homography_and_ccm_recover_known_color_cast() {
        // 1. Homography maps unit corners to a tilted perspective quad cleanly
        let quad = [[100.0, 120.0], [420.0, 95.0], [450.0, 310.0], [90.0, 325.0]];
        let pts = project_colorchecker_24_centers(quad);
        assert!((pts[0][0] - 100.0).abs() < 0.01 && (pts[0][1] - 120.0).abs() < 0.01);
        assert!((pts[5][0] - 420.0).abs() < 0.01 && (pts[5][1] - 95.0).abs() < 0.01);
        assert!((pts[23][0] - 450.0).abs() < 0.01 && (pts[23][1] - 310.0).abs() < 0.01);
        assert!((pts[18][0] - 90.0).abs() < 0.01 && (pts[18][1] - 325.0).abs() < 0.01);

        // 2. Simulate a camera shot with strong warm-green fluorescent/tungsten cast + channel crosstalk
        let refs = ColorCheckerChart::Classic24.reference_srgb_u8();
        let camera_cast = [
            [1.18f32, 0.08, -0.04],
            [0.05, 1.06, 0.04],
            [-0.03, 0.06, 0.72],
        ];
        let mut distorted = [[0.0f32; 3]; 24];
        for i in 0..24 {
            let lr = srgb_to_lin(refs[i][0] as f32 / 255.0);
            let lg = srgb_to_lin(refs[i][1] as f32 / 255.0);
            let lb = srgb_to_lin(refs[i][2] as f32 / 255.0);
            let mr = (camera_cast[0][0] * lr + camera_cast[0][1] * lg + camera_cast[0][2] * lb).clamp(0.0, 1.0);
            let mg = (camera_cast[1][0] * lr + camera_cast[1][1] * lg + camera_cast[1][2] * lb).clamp(0.0, 1.0);
            let mb = (camera_cast[2][0] * lr + camera_cast[2][1] * lg + camera_cast[2][2] * lb).clamp(0.0, 1.0);
            distorted[i] = [lin_to_srgb(mr), lin_to_srgb(mg), lin_to_srgb(mb)];
        }

        let res = calibrate_colorchecker(ColorCheckerChart::Classic24, &distorted, false);
        assert!(
            res.delta_e_before > 8.0,
            "Simulated camera cast should have strong CIE ΔE before calibration, got {}",
            res.delta_e_before
        );
        assert!(
            res.delta_e_after < 2.0,
            "Solved 3×3 CCM should recover ColorChecker to ΔE < 2.0, got {} (before {})",
            res.delta_e_after,
            res.delta_e_before
        );
        let res_luma = calibrate_colorchecker(ColorCheckerChart::Classic24, &distorted, true);
        assert!(
            res_luma.delta_e_after < 2.5,
            "Preserve-luma ColorChecker calibration should recover to ΔE < 2.5, got {}",
            res_luma.delta_e_after
        );
    }
}
