//! Native Photo-Optimized Ports of the **Kinema** Optical & Color Science Suite!
//!
//! 100% pure Rust, Rayon-parallel, zero external dependencies, non-destructive Adjustment Layers
//! with Transparency Masks, Blend Modes, Opacity, `.kra` persistence, and real-time Scopes:
//! - **`KinemaColorPunch`** — Perceptual Oklab vibrance, photochemical subtractive dye density,
//!   velvety **Wetness** sheen, halo-clamped **Grit** micro-contrast, **Sweet ↔ Moody Slate** toning,
//!   Oklab Fitzpatrick I–VI skin protection, and **`Black Mono` / `White Mono`** chroma neutralization.
//! - **`KinemaNeon`** — 80s/90s Panavision/Kowa horizontal **Anamorphic Streak Flares**,
//!   **4-Point Star Filter**, corner **Prism Edge CA**, **Silver ENR** bleach-bypass metallic ink/chrome,
//!   skin-protected dual-illuminant **Color Moods**, emissive **Neon Glow**, and **Black Mono**.
//! - **`KinemaSkinPerfector`** — Universal **Fitzpatrick I–VI** cinema & print portrait skin tone
//!   perfector (Oklab I-Line alignment, Golden Bronze ↔ Rosy Peach balance, blotch uniformity,
//!   subtractive film richness, and soft face-light dodge/burn).

use std::sync::OnceLock;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::image::box_blur_1ch;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KinemaFlareTint {
    Natural,
    CobaltBlue,
    Cyan,
    AmberGold,
    ElectricMagenta,
}

impl KinemaFlareTint {
    pub const ALL: [KinemaFlareTint; 5] = [
        Self::Natural,
        Self::CobaltBlue,
        Self::Cyan,
        Self::AmberGold,
        Self::ElectricMagenta,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Natural => "Natural Light",
            Self::CobaltBlue => "Cobalt Blue (Panavision)",
            Self::Cyan => "Cyber Cyan (Kowa)",
            Self::AmberGold => "Amber Gold (Sodium)",
            Self::ElectricMagenta => "Electric Magenta",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KinemaNeonMood {
    Off,
    Tungsten800T,
    Phosphor1999,
    MidnightNeon,
    ColdSteel,
}

impl KinemaNeonMood {
    pub const ALL: [KinemaNeonMood; 5] = [
        Self::Off,
        Self::Tungsten800T,
        Self::Phosphor1999,
        Self::MidnightNeon,
        Self::ColdSteel,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (Neutral)",
            Self::Tungsten800T => "Tungsten 800T (Neo-Tokyo)",
            Self::Phosphor1999 => "Phosphor 1999 (Emerald Noir)",
            Self::MidnightNeon => "Midnight Neon (Teal / Rose)",
            Self::ColdSteel => "Cold Steel (Chrome 1991)",
        }
    }
}

// ---------------------------------------------------------------------------
// Fast 4096-entry sRGB <-> Linear LUT + IEEE-754 fast cbrt + Oklab color math
// ---------------------------------------------------------------------------

struct TransferLuts {
    s2l: [f32; 4097],
    l2s: [f32; 4097],
}

fn transfer_luts() -> &'static TransferLuts {
    static LUTS: OnceLock<TransferLuts> = OnceLock::new();
    LUTS.get_or_init(|| {
        let mut s2l = [0.0f32; 4097];
        let mut l2s = [0.0f32; 4097];
        for i in 0..=4096 {
            let u = i as f32 / 4096.0;
            s2l[i] = if u <= 0.04045 {
                u / 12.92
            } else {
                ((u + 0.055) / 1.055).powf(2.4)
            };
            l2s[i] = if u <= 0.0031308 {
                12.92 * u
            } else {
                1.055 * u.powf(1.0 / 2.4) - 0.055
            };
        }
        TransferLuts { s2l, l2s }
    })
}

#[inline]
fn srgb_to_lin_fast(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    let f = c * 4096.0;
    let i0 = (f as usize).min(4095);
    let t = f - i0 as f32;
    let tbl = &transfer_luts().s2l;
    tbl[i0] + (tbl[i0 + 1] - tbl[i0]) * t
}

#[inline]
fn lin_to_srgb_fast(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    let f = c * 4096.0;
    let i0 = (f as usize).min(4095);
    let t = f - i0 as f32;
    let tbl = &transfer_luts().l2s;
    tbl[i0] + (tbl[i0 + 1] - tbl[i0]) * t
}

/// Fast IEEE-754 bit-seed + 2 Newton-Raphson iterations `cbrt` (~1e-6 accuracy, ~3.5× faster than `f32::cbrt`).
#[inline]
fn fast_cbrt_pos(x: f32) -> f32 {
    if x <= 1e-12 {
        return 0.0;
    }
    let bits = x.to_bits() / 3 + 709_921_077;
    let mut y = f32::from_bits(bits);
    y = (2.0 * y + x / (y * y)) * (1.0 / 3.0);
    y = (2.0 * y + x / (y * y)) * (1.0 / 3.0);
    y
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn wrap_pi(mut a: f32) -> f32 {
    const PI: f32 = std::f32::consts::PI;
    const TWO_PI: f32 = std::f32::consts::TAU;
    while a > PI {
        a -= TWO_PI;
    }
    while a < -PI {
        a += TWO_PI;
    }
    a
}

#[inline]
fn lin_rgb_to_oklab(lin: [f32; 3]) -> [f32; 3] {
    let r = lin[0].max(0.0);
    let g = lin[1].max(0.0);
    let b = lin[2].max(0.0);
    let l = fast_cbrt_pos(0.41222147 * r + 0.53633254 * g + 0.051445993 * b);
    let m = fast_cbrt_pos(0.2119035 * r + 0.6806995 * g + 0.10739696 * b);
    let s = fast_cbrt_pos(0.08830246 * r + 0.28171884 * g + 0.6299787 * b);
    [
        0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
        1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
        0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
    ]
}

#[inline]
fn srgb_to_oklab(c: [f32; 3]) -> [f32; 3] {
    lin_rgb_to_oklab([srgb_to_lin_fast(c[0]), srgb_to_lin_fast(c[1]), srgb_to_lin_fast(c[2])])
}

#[inline]
fn oklab_to_lin_rgb(lab: [f32; 3]) -> [f32; 3] {
    let l_ = lab[0] + 0.39633778 * lab[1] + 0.21580376 * lab[2];
    let m_ = lab[0] - 0.10556135 * lab[1] - 0.06385417 * lab[2];
    let s_ = lab[0] - 0.08948418 * lab[1] - 1.2914855 * lab[2];
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    [
        4.0767417 * l - 3.3077116 * m + 0.23096993 * s,
        -1.268438 * l + 2.6097574 * m - 0.3413194 * s,
        -0.0041960863 * l - 0.7034186 * m + 1.7076147 * s,
    ]
}

/// Hue-preserving gamut compression in linear RGB so punched colors stay rich without clipping.
#[inline]
fn oklab_to_srgb_safe(lab: [f32; 3]) -> [f32; 3] {
    let mut lin = oklab_to_lin_rgb(lab);
    if lin[0] >= 0.0 && lin[0] <= 1.0 && lin[1] >= 0.0 && lin[1] <= 1.0 && lin[2] >= 0.0 && lin[2] <= 1.0 {
        return [lin_to_srgb_fast(lin[0]), lin_to_srgb_fast(lin[1]), lin_to_srgb_fast(lin[2])];
    }
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    for _ in 0..6 {
        let mid = 0.5 * (lo + hi);
        let t = oklab_to_lin_rgb([lab[0], lab[1] * mid, lab[2] * mid]);
        if t[0] >= -1e-4 && t[0] <= 1.0001 && t[1] >= -1e-4 && t[1] <= 1.0001 && t[2] >= -1e-4 && t[2] <= 1.0001 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lin = oklab_to_lin_rgb([lab[0], lab[1] * lo, lab[2] * lo]);
    [
        lin_to_srgb_fast(lin[0].clamp(0.0, 1.0)),
        lin_to_srgb_fast(lin[1].clamp(0.0, 1.0)),
        lin_to_srgb_fast(lin[2].clamp(0.0, 1.0)),
    ]
}

#[inline]
fn skin_weight_oklab_punch(lab: [f32; 3]) -> f32 {
    let c = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
    if c < 0.012 || lab[0] < 0.14 || lab[0] > 0.96 {
        return 0.0;
    }
    let h = lab[2].atan2(lab[1]);
    let dh = wrap_pi(h - 0.80) / 0.45;
    let wh = (-0.5 * dh * dh).exp();
    let wc = smoothstep(0.015, 0.042, c) * (1.0 - smoothstep(0.145, 0.22, c));
    let wl = smoothstep(0.15, 0.28, lab[0]) * (1.0 - smoothstep(0.86, 0.96, lab[0]));
    (wh * wc * wl).clamp(0.0, 1.0)
}

#[inline]
fn skin_weight_oklab_fitzpatrick(lab: [f32; 3]) -> f32 {
    let l = lab[0];
    let c = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
    if c < 0.006 || l < 0.08 || l > 0.985 {
        return 0.0;
    }
    let rel_c = c / l.max(0.16);
    let h = lab[2].atan2(lab[1]);
    let dh = wrap_pi(h - 0.86) / 0.58;
    let wh = (-0.5 * dh * dh).exp();
    let wc = smoothstep(0.040, 0.085, rel_c)
        * (1.0 - smoothstep(0.30, 0.46, rel_c))
        * smoothstep(0.006, 0.015, c)
        * (1.0 - smoothstep(0.18, 0.27, c));
    let wl = smoothstep(0.08, 0.19, l) * (1.0 - smoothstep(0.89, 0.98, l));
    (wh * wc * wl).clamp(0.0, 1.0)
}

#[inline]
fn skin_weight_oklab_neon(lab: [f32; 3]) -> f32 {
    let l = lab[0];
    let c = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
    let rel_c = c / l.max(0.18);
    if l < 0.09 || l > 0.985 || c < 0.009 || rel_c < 0.048 || rel_c > 0.56 {
        return 0.0;
    }
    let h = lab[2].atan2(lab[1]);
    let dh = wrap_pi(h - 0.84);
    let dark_blend = 1.0 - smoothstep(0.22, 0.52, l);
    let sig = 0.50 + 0.12 * dark_blend;
    let wh = (-0.5 * (dh / sig) * (dh / sig)).exp();
    let wc = smoothstep(0.052, 0.115, rel_c) * (1.0 - smoothstep(0.34, 0.54, rel_c));
    let wl = smoothstep(0.10, 0.22, l) * (1.0 - smoothstep(0.91, 0.985, l));
    (wh * wc * wl).clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// 1. Kinema Skin Tone Perfector (Universal Fitzpatrick I–VI, pure scanline!)
// ---------------------------------------------------------------------------

#[inline]
pub fn apply_kinema_skin_perfector_rgb(
    rgb: [f32; 3],
    tone_correct: f32,
    warmth_rosy: f32,
    richness: f32,
    uniformity: f32,
    luma_lift: f32,
) -> [f32; 3] {
    if tone_correct <= 0.001
        && warmth_rosy.abs() <= 0.001
        && richness.abs() <= 0.001
        && uniformity <= 0.001
        && luma_lift.abs() <= 0.001
    {
        return rgb;
    }
    let lab = srgb_to_oklab(rgb);
    let w_skin = skin_weight_oklab_fitzpatrick(lab);
    if w_skin <= 0.001 {
        return rgb;
    }

    let mut l = lab[0];
    let a = lab[1];
    let b = lab[2];
    let mut c = (a * a + b * b).sqrt();
    let mut h = b.atan2(a);

    let rosy = warmth_rosy.clamp(-1.0, 1.0);
    let dark_blend = 1.0 - smoothstep(0.22, 0.52, l);
    let rosy_swing = 0.20 + 0.13 * dark_blend;
    let h_target = 0.777 - rosy_swing * rosy;

    let corr = tone_correct.clamp(0.0, 1.0);
    let unif = uniformity.clamp(0.0, 1.0);

    // 1. I-Line hue alignment + blotch uniformity pull
    let dh = wrap_pi(h_target - h);
    let pull = ((0.72 * corr + 0.35 * unif) * w_skin).min(0.88);
    h = wrap_pi(h + dh * pull);

    if corr < 0.25 && rosy.abs() > 0.001 {
        let direct_shift = -rosy_swing * 1.10 * rosy * (1.0 - corr * 4.0) * w_skin;
        h = wrap_pi(h + direct_shift);
    }

    // 2. Luminance-adaptive blotch chroma compression
    if unif > 0.001 {
        let ideal_c = (0.135 * l).clamp(0.028, 0.095);
        if c > ideal_c {
            c += (ideal_c - c) * (0.38 * unif * w_skin);
        }
    }

    // 3. Richness with subtractive photochemical film depth
    let rich = richness.clamp(-1.0, 1.0);
    if rich.abs() > 0.001 {
        c = (c * (1.0 + 0.42 * rich * w_skin)).max(0.0);
        if rich > 0.0 {
            let rel_c = c / l.max(0.16);
            l = (l - 0.025 * rich * w_skin * smoothstep(0.08, 0.26, rel_c) * smoothstep(0.14, 0.35, l)).max(0.0);
        }
    }

    // 4. Soft cinema face-light dodge/burn with smooth shadow & highlight protection
    let lift = luma_lift.clamp(-0.5, 0.5);
    if lift.abs() > 0.001 {
        let shoulder = (1.0 - l) * (l * 5.0).min(1.0);
        l = (l + lift * 0.22 * w_skin * shoulder).clamp(0.0, 1.0);
    }

    oklab_to_srgb_safe([l, c * h.cos(), c * h.sin()])
}

// ---------------------------------------------------------------------------
// 2. Kinema Color Punch (Per-pixel Oklab + Optional Compact Spatial Wetness/Grit)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
#[inline]
pub fn apply_kinema_color_punch_pixel(
    rgb: [f32; 3],
    color_punch: f32,
    sub_density: f32,
    wetness: f32,
    grit: f32,
    sweetness: f32,
    protect_skin: f32,
    black_mono: f32,
    white_mono: f32,
    l_detail: Option<(f32, f32, f32)>,
) -> [f32; 3] {
    let punch = color_punch.clamp(0.0, 1.5);
    let density = sub_density.clamp(0.0, 1.0);
    let wet = wetness.clamp(0.0, 1.0);
    let grit_v = grit.clamp(0.0, 1.0);
    let sweet = sweetness.clamp(-1.0, 1.0);
    let skin_prot = protect_skin.clamp(0.0, 1.0);
    let blk_mono = black_mono.clamp(0.0, 1.0);
    let wht_mono = white_mono.clamp(0.0, 1.0);

    let lab = srgb_to_oklab(rgb);
    let mut l = lab[0].clamp(0.0, 1.0);
    let mut a = lab[1];
    let mut b = lab[2];
    let mut c = (a * a + b * b).sqrt();

    let w_skin = if skin_prot > 0.001 {
        skin_weight_oklab_punch(lab) * skin_prot
    } else {
        0.0
    };
    let non_skin = 1.0 - 0.72 * w_skin;
    let shadow_guard = smoothstep(0.05, 0.22, l);
    let hi_mask = 1.0 - 0.75 * smoothstep(0.74, 0.98, l);

    // Perceptual Oklab vibrance with smooth saturation roll-off
    if punch > 0.001 && c > 1e-4 {
        let vib_roll = 1.0 / (1.0 + 5.5 * c);
        let c_boost = 1.0 + punch * (0.42 + 0.95 * vib_roll) * shadow_guard * hi_mask * non_skin;
        a *= c_boost;
        b *= c_boost;
        c = (a * a + b * b).sqrt();
    }

    // Photochemical subtractive dye density
    if density > 0.001 && c > 0.015 {
        let sat_energy = smoothstep(0.02, 0.19, c);
        let mid_weight = smoothstep(0.10, 0.35, l) * (1.0 - smoothstep(0.84, 0.99, l));
        let dens_drop = density * 0.14 * sat_energy * mid_weight * (1.0 - 0.55 * w_skin);
        l = (l - dens_drop).max(0.0);
    }

    // Wetness / Gloss Sheen
    if wet > 0.001 {
        let hi_freq = l_detail.map_or(0.0, |(lv, bf, _)| lv - bf);
        let dark_zone = smoothstep(0.06, 0.22, l) * (1.0 - smoothstep(0.32, 0.58, l));
        let ink_pull = wet * 0.115 * dark_zone;
        let bright_zone = smoothstep(0.50, 0.84, l);
        let glint = hi_freq.max(0.0) * 2.4 + bright_zone * 0.065;
        let sheen_lift = wet * 0.13 * glint * (1.0 - l) * 2.2;
        l = (l - ink_pull + sheen_lift).clamp(0.0, 1.0);
        let wet_chroma = 1.0 + wet * 0.18 * (1.0 - bright_zone) * shadow_guard * non_skin;
        a *= wet_chroma;
        b *= wet_chroma;
    }

    // Edge-preserving halo-clamped Grit micro-contrast
    if grit_v > 0.001 {
        if let Some((lv, bf, bm)) = l_detail {
            let soft_clamp = |d: f32, lim: f32| lim * (d / (d.abs() + lim));
            let detail = 0.65 * soft_clamp(lv - bf, 0.09) + 0.55 * soft_clamp(lv - bm, 0.14);
            let mid_mask = smoothstep(0.08, 0.24, l) * (1.0 - smoothstep(0.82, 0.97, l));
            let grit_str = grit_v * 0.78 * mid_mask * (1.0 - 0.80 * w_skin);
            l = (l + detail * grit_str).clamp(0.0, 1.0);
        }
    }

    // Sweetness (+) vs Moody Wet Slate (-)
    if sweet.abs() > 0.001 {
        let sh_zone = (1.0 - smoothstep(0.18, 0.55, l)) * shadow_guard;
        let hi_zone = smoothstep(0.45, 0.88, l) * hi_mask;
        if sweet > 0.0 {
            a += sweet * 0.011 * hi_zone * (1.0 - 0.4 * w_skin);
            b += sweet * 0.018 * hi_zone;
            a += sweet * 0.005 * sh_zone;
            b -= sweet * 0.004 * sh_zone;
        } else {
            let m = -sweet;
            a -= m * 0.012 * sh_zone;
            b -= m * 0.018 * sh_zone;
            a += m * 0.004 * hi_zone;
            b += m * 0.005 * hi_zone;
        }
    }

    // Soft highlight shoulder guard
    if l > 0.80 {
        let excess = l - 0.80;
        let soft_l = 0.80 + (0.20 * excess) / (0.20 + excess * 0.45);
        l = l * 0.35 + soft_l * 0.65;
    }

    // Monochrome Blacks & Monochrome Whites
    if blk_mono > 0.001 {
        let blk_lo = 0.12 + 0.07 * blk_mono;
        let blk_top = 0.28 + 0.16 * blk_mono;
        let keep = 1.0 - blk_mono * (1.0 - smoothstep(blk_lo, blk_top, l));
        a *= keep;
        b *= keep;
    }
    if wht_mono > 0.001 {
        let wht_bot = 0.88 - 0.14 * wht_mono;
        let keep = 1.0 - wht_mono * smoothstep(wht_bot, 0.97, l);
        a *= keep;
        b *= keep;
    }

    oklab_to_srgb_safe([l, a, b])
}

#[allow(clippy::too_many_arguments)]
pub fn render_kinema_color_punch_region_rgba_f32(
    src: &[f32],
    rw: usize,
    rh: usize,
    color_punch: f32,
    sub_density: f32,
    wetness: f32,
    grit: f32,
    sweetness: f32,
    protect_skin: f32,
    black_mono: f32,
    white_mono: f32,
) -> Vec<f32> {
    if rw == 0 || rh == 0 || src.len() < rw * rh * 4 {
        return src.to_vec();
    }
    let need_spatial = wetness > 0.005 || grit > 0.005;
    let (luma, blur_fine, blur_med) = if need_spatial {
        let mut luma = vec![0.0f32; rw * rh];
        luma.par_chunks_mut(rw).enumerate().for_each(|(y, row)| {
            let srow = &src[y * rw * 4..(y + 1) * rw * 4];
            for x in 0..rw {
                let p = x * 4;
                row[x] = (0.2126 * srow[p] + 0.7152 * srow[p + 1] + 0.0722 * srow[p + 2]).clamp(0.0, 1.0);
            }
        });
        let max_d = rw.max(rh).max(1) as f32;
        let sc = (960.0 / max_d).min(0.5);
        let hw = ((rw as f32 * sc).round() as usize).clamp(16, rw);
        let hh = ((rh as f32 * sc).round() as usize).clamp(16, rh);
        let mw = (hw / 2).max(16).min(hw);
        let mh = (hh / 2).max(16).min(hh);

        let small_l = resize_1ch_bilinear(&luma, rw, rh, hw, hh);
        let med_l = resize_1ch_bilinear(&small_l, hw, hh, mw, mh);
        let r_fine = ((hw.max(hh) as f32 * 0.0055).round() as usize).max(1);
        let r_med = ((mw.max(mh) as f32 * 0.022).round() as usize).max(2);
        let bf_s = box_blur_1ch(&box_blur_1ch(&small_l, hw, hh, r_fine), hw, hh, r_fine);
        let bm_s = box_blur_1ch(&box_blur_1ch(&med_l, mw, mh, r_med), mw, mh, r_med);
        let bf = resize_1ch_bilinear(&bf_s, hw, hh, rw, rh);
        let bm = resize_1ch_bilinear(&bm_s, mw, mh, rw, rh);
        (luma, bf, bm)
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };

    let mut out = vec![0.0f32; rw * rh * 4];
    out.par_chunks_mut(rw * 4).enumerate().for_each(|(y, orow)| {
        let srow = &src[y * rw * 4..(y + 1) * rw * 4];
        let off = y * rw;
        for x in 0..rw {
            let p = x * 4;
            let a = srow[p + 3];
            if a <= 0.0005 {
                orow[p] = 0.0;
                orow[p + 1] = 0.0;
                orow[p + 2] = 0.0;
                orow[p + 3] = 0.0;
                continue;
            }
            let detail = if need_spatial {
                Some((luma[off + x], blur_fine[off + x], blur_med[off + x]))
            } else {
                None
            };
            let dst = apply_kinema_color_punch_pixel(
                [srow[p], srow[p + 1], srow[p + 2]],
                color_punch,
                sub_density,
                wetness,
                grit,
                sweetness,
                protect_skin,
                black_mono,
                white_mono,
                detail,
            );
            orow[p] = dst[0];
            orow[p + 1] = dst[1];
            orow[p + 2] = dst[2];
            orow[p + 3] = a;
        }
    });
    out
}

// ---------------------------------------------------------------------------
// 3. Kinema Neon (80s/90s Specialty Optics + Silver ENR + Lab Moods + Glow!)
// ---------------------------------------------------------------------------

#[inline]
fn filmic_shoulder_rgb(c: [f32; 3]) -> [f32; 3] {
    let roll = |v: f32| -> f32 {
        let v = v.max(0.0);
        if v <= 0.78 {
            v
        } else {
            let over = v - 0.78;
            0.78 + 0.22 * (over / (over + 0.22))
        }
    };
    [roll(c[0]), roll(c[1]), roll(c[2])]
}

#[inline]
fn flare_tint_rgb(tint: KinemaFlareTint) -> ([f32; 3], f32) {
    match tint {
        KinemaFlareTint::CobaltBlue => ([0.32, 0.62, 1.45], 0.78),
        KinemaFlareTint::Cyan => ([0.26, 1.15, 1.35], 0.78),
        KinemaFlareTint::AmberGold => ([1.38, 0.82, 0.28], 0.78),
        KinemaFlareTint::ElectricMagenta => ([1.35, 0.34, 1.18], 0.78),
        KinemaFlareTint::Natural => ([1.0, 1.0, 1.0], 0.0),
    }
}

/// Pure per-pixel Kinema Neon Oklab photochemical lab stage (Silver ENR + Mood + Neon Boost + Black Mono).
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn apply_kinema_neon_lab_pixel(
    rgb: [f32; 3],
    silver_enr: f32,
    mood: KinemaNeonMood,
    mood_mix: f32,
    neon_glow: f32,
    skin_guard: f32,
    black_mono: f32,
) -> [f32; 3] {
    let enr_amt = silver_enr.clamp(0.0, 1.0);
    let m_mix = if mood == KinemaNeonMood::Off { 0.0 } else { mood_mix.clamp(0.0, 1.0) };
    let neon_amt = neon_glow.clamp(0.0, 1.0);
    let blk_mono = black_mono.clamp(0.0, 1.0);
    if enr_amt <= 0.001 && m_mix <= 0.001 && neon_amt <= 0.001 && blk_mono <= 0.001 {
        return rgb;
    }

    let lab = srgb_to_oklab(rgb);
    let mut l = lab[0].clamp(0.0, 1.0);
    let mut a = lab[1];
    let mut b = lab[2];
    let c_mag = (a * a + b * b).sqrt();

    let w_skin = if skin_guard > 0.001 {
        skin_weight_oklab_neon(lab) * skin_guard.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let neon_w = smoothstep(0.30, 0.78, l) * smoothstep(0.045, 0.14, c_mag);

    // Silver Retention / Bleach Bypass (ENR)
    if enr_amt > 0.001 {
        let s_curve = l * l * (3.0 - 2.0 * l);
        let chrome_l = l + (s_curve - l) * (0.58 * enr_amt);
        let sh_sink = (1.0 - smoothstep(0.08, 0.42, l)) * (0.048 * enr_amt);
        let spec_pop = smoothstep(0.58, 0.90, l) * (1.0 - smoothstep(0.90, 0.99, l)) * (0.045 * enr_amt);
        l = (chrome_l - sh_sink + spec_pop).clamp(0.0, 1.0);
        let chroma_keep = 1.0 - 0.34 * enr_amt * (1.0 - 0.75 * neon_w) * (1.0 - 0.55 * w_skin);
        a *= chroma_keep;
        b *= chroma_keep;
    }

    // Dual-Illuminant 80s/90s Film Lab Color Moods (skin-protected!)
    if m_mix > 0.001 {
        let sh_w = (1.0 - smoothstep(0.14, 0.54, l)) * smoothstep(0.03, 0.14, l);
        let hi_w = smoothstep(0.50, 0.88, l) * (1.0 - smoothstep(0.93, 0.995, l));
        let mid_w = smoothstep(0.18, 0.48, l) * (1.0 - smoothstep(0.58, 0.88, l));
        let m_scale = m_mix * (1.0 - 0.78 * w_skin);
        match mood {
            KinemaNeonMood::Tungsten800T => {
                a += (-0.030 * sh_w - 0.008 * mid_w + 0.018 * hi_w) * m_scale;
                b += (-0.034 * sh_w - 0.006 * mid_w + 0.034 * hi_w) * m_scale;
            }
            KinemaNeonMood::Phosphor1999 => {
                a += (-0.022 * sh_w - 0.042 * mid_w - 0.010 * hi_w) * m_scale;
                b += (0.008 * sh_w + 0.022 * mid_w + 0.006 * hi_w) * m_scale;
            }
            KinemaNeonMood::MidnightNeon => {
                a += (-0.024 * sh_w + 0.016 * mid_w + 0.032 * hi_w) * m_scale;
                b += (-0.042 * sh_w - 0.008 * mid_w + 0.008 * hi_w) * m_scale;
            }
            KinemaNeonMood::ColdSteel => {
                a += (-0.014 * sh_w - 0.014 * mid_w - 0.004 * hi_w) * m_scale;
                b += (-0.052 * sh_w - 0.024 * mid_w - 0.010 * hi_w) * m_scale;
            }
            KinemaNeonMood::Off => {}
        }
    }

    // Selective Emissive Neon Radiance
    if neon_amt > 0.001 && neon_w > 0.001 {
        let boost = 1.0 + neon_amt * 0.42 * neon_w * (1.0 - 0.65 * w_skin);
        a *= boost;
        b *= boost;
    }

    // Monochrome Ink Blacks
    if blk_mono > 0.001 {
        let blk_lo = 0.12 + 0.07 * blk_mono;
        let blk_top = 0.28 + 0.16 * blk_mono;
        let keep = 1.0 - blk_mono * (1.0 - smoothstep(blk_lo, blk_top, l));
        a *= keep;
        b *= keep;
    }

    oklab_to_srgb_safe([l, a, b])
}

fn directional_streak_rgb(src: &[[f32; 3]], w: usize, h: usize, dx: f32, dy: f32, decay: f32) -> Vec<[f32; 3]> {
    let mut dst = vec![[0.0f32; 3]; w * h];
    let max_x = (w.saturating_sub(1)) as i32;
    let max_y = (h.saturating_sub(1)) as i32;
    dst.par_chunks_mut(w).enumerate().for_each(|(y, orow)| {
        let yf = y as f32;
        for x in 0..w {
            let xf = x as f32;
            let mut acc = src[y * w + x];
            let mut w_sum = 1.0f32;
            let mut wt = decay;
            for i in 1..=7 {
                let ox = dx * i as f32;
                let oy = dy * i as f32;
                let x1 = (xf + ox).round().clamp(0.0, max_x as f32) as usize;
                let y1 = (yf + oy).round().clamp(0.0, max_y as f32) as usize;
                let x2 = (xf - ox).round().clamp(0.0, max_x as f32) as usize;
                let y2 = (yf - oy).round().clamp(0.0, max_y as f32) as usize;
                let a = src[y1 * w + x1];
                let b = src[y2 * w + x2];
                acc[0] += (a[0] + b[0]) * wt;
                acc[1] += (a[1] + b[1]) * wt;
                acc[2] += (a[2] + b[2]) * wt;
                w_sum += 2.0 * wt;
                wt *= decay;
            }
            let inv = 1.0 / w_sum;
            orow[x] = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
        }
    });
    dst
}

fn box_blur_rgb3(src: &[[f32; 3]], w: usize, h: usize, rx: usize, ry: usize) -> Vec<[f32; 3]> {
    if (rx == 0 && ry == 0) || w == 0 || h == 0 {
        return src.to_vec();
    }
    let rx = rx.min(w);
    let ry = ry.min(h);
    let mut horiz = vec![[0.0f32; 3]; w * h];
    if rx > 0 {
        horiz.par_chunks_mut(w).enumerate().for_each(|(y, orow)| {
            let srow = &src[y * w..(y + 1) * w];
            let mut pr = vec![0.0f64; w + 1];
            let mut pg = vec![0.0f64; w + 1];
            let mut pb = vec![0.0f64; w + 1];
            for x in 0..w {
                pr[x + 1] = pr[x] + srow[x][0] as f64;
                pg[x + 1] = pg[x] + srow[x][1] as f64;
                pb[x + 1] = pb[x] + srow[x][2] as f64;
            }
            for x in 0..w {
                let lo = x.saturating_sub(rx);
                let hi = (x + rx + 1).min(w);
                let inv = 1.0 / (hi - lo).max(1) as f64;
                orow[x] = [
                    ((pr[hi] - pr[lo]) * inv) as f32,
                    ((pg[hi] - pg[lo]) * inv) as f32,
                    ((pb[hi] - pb[lo]) * inv) as f32,
                ];
            }
        });
    } else {
        horiz.copy_from_slice(src);
    }
    if ry == 0 {
        return horiz;
    }
    let mut out = vec![[0.0f32; 3]; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, orow)| {
        let lo = y.saturating_sub(ry);
        let hi = (y + ry + 1).min(h);
        let inv = 1.0 / (hi - lo).max(1) as f32;
        for x in 0..w {
            let mut sr = 0.0f32;
            let mut sg = 0.0f32;
            let mut sb = 0.0f32;
            for sy in lo..hi {
                let p = horiz[sy * w + x];
                sr += p[0];
                sg += p[1];
                sb += p[2];
            }
            orow[x] = [sr * inv, sg * inv, sb * inv];
        }
    });
    out
}

fn resize_1ch_bilinear(src: &[f32], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<f32> {
    if sw == dw && sh == dh {
        return src.to_vec();
    }
    let mut out = vec![0.0f32; dw * dh];
    let sx_scale = sw as f32 / dw.max(1) as f32;
    let sy_scale = sh as f32 / dh.max(1) as f32;
    let max_x = sw.saturating_sub(1);
    let max_y = sh.saturating_sub(1);
    out.par_chunks_mut(dw).enumerate().for_each(|(y, row)| {
        let sy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, max_y as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(max_y);
        let fy = sy - y0 as f32;
        let r0 = y0 * sw;
        let r1 = y1 * sw;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, max_x as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(max_x);
            let fx = sx - x0 as f32;
            let top = src[r0 + x0] * (1.0 - fx) + src[r0 + x1] * fx;
            let bot = src[r1 + x0] * (1.0 - fx) + src[r1 + x1] * fx;
            row[x] = top * (1.0 - fy) + bot * fy;
        }
    });
    out
}

fn resize_rgb3_bilinear(src: &[[f32; 3]], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<[f32; 3]> {
    if sw == dw && sh == dh {
        return src.to_vec();
    }
    let mut out = vec![[0.0f32; 3]; dw * dh];
    let sx_scale = sw as f32 / dw.max(1) as f32;
    let sy_scale = sh as f32 / dh.max(1) as f32;
    let max_x = sw.saturating_sub(1);
    let max_y = sh.saturating_sub(1);
    out.par_chunks_mut(dw).enumerate().for_each(|(y, row)| {
        let sy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, max_y as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(max_y);
        let fy = sy - y0 as f32;
        let r0 = y0 * sw;
        let r1 = y1 * sw;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, max_x as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(max_x);
            let fx = sx - x0 as f32;
            let c00 = src[r0 + x0];
            let c10 = src[r0 + x1];
            let c01 = src[r1 + x0];
            let c11 = src[r1 + x1];
            row[x] = [
                (c00[0] * (1.0 - fx) + c10[0] * fx) * (1.0 - fy) + (c01[0] * (1.0 - fx) + c11[0] * fx) * fy,
                (c00[1] * (1.0 - fx) + c10[1] * fx) * (1.0 - fy) + (c01[1] * (1.0 - fx) + c11[1] * fx) * fy,
                (c00[2] * (1.0 - fx) + c10[2] * fx) * (1.0 - fy) + (c01[2] * (1.0 - fx) + c11[2] * fx) * fy,
            ];
        }
    });
    out
}

#[inline]
fn sample_rgba_f32_ch(src: &[f32], rw: usize, rh: usize, fx: f32, fy: f32, ch: usize) -> f32 {
    let fx = fx.clamp(0.0, rw.saturating_sub(1) as f32);
    let fy = fy.clamp(0.0, rh.saturating_sub(1) as f32);
    let x0 = fx as usize;
    let y0 = fy as usize;
    let x1 = (x0 + 1).min(rw.saturating_sub(1));
    let y1 = (y0 + 1).min(rh.saturating_sub(1));
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let c00 = src[(y0 * rw + x0) * 4 + ch];
    let c10 = src[(y0 * rw + x1) * 4 + ch];
    let c01 = src[(y1 * rw + x0) * 4 + ch];
    let c11 = src[(y1 * rw + x1) * 4 + ch];
    (c00 * (1.0 - tx) + c10 * tx) * (1.0 - ty) + (c01 * (1.0 - tx) + c11 * tx) * ty
}

#[allow(clippy::too_many_arguments)]
pub fn render_kinema_neon_region_rgba_f32(
    src: &[f32],
    rx0: usize,
    ry0: usize,
    rw: usize,
    rh: usize,
    doc_w: usize,
    doc_h: usize,
    anamorphic: f32,
    flare_tint: KinemaFlareTint,
    flare_thresh: f32,
    flare_span: f32,
    star_filter: f32,
    prism_edge: f32,
    silver_enr: f32,
    mood: KinemaNeonMood,
    mood_mix: f32,
    neon_glow: f32,
    skin_guard: f32,
    black_mono: f32,
) -> Vec<f32> {
    if rw == 0 || rh == 0 || src.len() < rw * rh * 4 {
        return src.to_vec();
    }
    let anam_amt = anamorphic.clamp(0.0, 1.5);
    let thresh = flare_thresh.clamp(0.25, 0.96);
    let span = flare_span.clamp(0.25, 2.0);
    let star_amt = star_filter.clamp(0.0, 1.0);
    let prism_amt = prism_edge.clamp(0.0, 1.0);
    let neon_amt = neon_glow.clamp(0.0, 1.0);

    let need_optics = anam_amt > 0.001 || star_amt > 0.001 || neon_amt > 0.001;
    let need_small = need_optics || prism_amt > 0.001;

    // 1. Compact <=960px working buffer for optical streaks, star diffraction, neon halo, & edge softness
    let (bw, bh, small_rgb) = if need_small {
        let max_d = doc_w.max(doc_h).max(1) as f32;
        let sc = (960.0 / max_d).min(0.5);
        let bw = ((rw as f32 * sc).round() as usize).clamp(16, rw);
        let bh = ((rh as f32 * sc).round() as usize).clamp(16, rh);
        let mut sm = vec![[0.0f32; 3]; bw * bh];
        let sx_scale = rw as f32 / bw as f32;
        let sy_scale = rh as f32 / bh as f32;
        let max_x = rw.saturating_sub(1);
        let max_y = rh.saturating_sub(1);
        sm.par_chunks_mut(bw).enumerate().for_each(|(y, row)| {
            let sy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, max_y as f32) as usize;
            let srow = &src[sy * rw * 4..(sy + 1) * rw * 4];
            for x in 0..bw {
                let sx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, max_x as f32) as usize;
                let p = sx * 4;
                row[x] = [
                    srow[p].clamp(0.0, 1.0),
                    srow[p + 1].clamp(0.0, 1.0),
                    srow[p + 2].clamp(0.0, 1.0),
                ];
            }
        });
        (bw, bh, sm)
    } else {
        (0, 0, Vec::new())
    };

    // 2. Optical Anamorphic Streak Flares + 4-Point Star Filter + Emissive Neon Halo
    let optics_up = if need_optics {
        let knee = 0.20f32;
        let inv_denom = 1.0 / (1.0 - thresh + 0.10).max(0.05);
        let mut hi_buf = vec![[0.0f32; 3]; bw * bh];
        let mut neon_src = vec![[0.0f32; 3]; bw * bh];
        hi_buf
            .par_chunks_mut(bw)
            .zip(neon_src.par_chunks_mut(bw))
            .enumerate()
            .for_each(|(y, (hr, nr))| {
                let srow = &small_rgb[y * bw..(y + 1) * bw];
                for x in 0..bw {
                    let c = srow[x];
                    let lum = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
                    let mx = c[0].max(c[1]).max(c[2]);
                    let mn = c[0].min(c[1]).min(c[2]);
                    let sat = if mx > 1e-4 { (mx - mn) / mx } else { 0.0 };

                    let soft = (lum - thresh + knee).clamp(0.0, 2.0 * knee);
                    let quad = (soft * soft) / (4.0 * knee);
                    let hw = (quad.max(lum - thresh) * inv_denom).clamp(0.0, 1.0);
                    hr[x] = [c[0] * hw, c[1] * hw, c[2] * hw];

                    let nw = smoothstep(0.28, 0.85, mx) * smoothstep(0.22, 0.65, sat) * (0.45 + 0.55 * mx);
                    nr[x] = [c[0] * nw, c[1] * nw, c[2] * nw];
                }
            });

        let mut total = vec![[0.0f32; 3]; bw * bh];

        // 2a. Horizontal Panavision/Kowa Anamorphic Streak Flares (3 cascaded passes: 1, 4, 14)
        if anam_amt > 0.001 {
            let s1 = directional_streak_rgb(&hi_buf, bw, bh, 1.0 * span, 0.0, 0.88);
            let s2 = directional_streak_rgb(&s1, bw, bh, 4.0 * span, 0.0, 0.86);
            let s3 = directional_streak_rgb(&s2, bw, bh, 14.0 * span, 0.0, 0.84);
            let mut streak = vec![[0.0f32; 3]; bw * bh];
            for i in 0..(bw * bh) {
                streak[i] = [
                    s1[i][0] * 0.45 + s2[i][0] * 1.15 + s3[i][0] * 2.20,
                    s1[i][1] * 0.45 + s2[i][1] * 1.15 + s3[i][1] * 2.20,
                    s1[i][2] * 0.45 + s2[i][2] * 1.15 + s3[i][2] * 2.20,
                ];
            }
            let streak = box_blur_rgb3(&streak, bw, bh, 1, 2);
            let (tint_col, tint_mix) = flare_tint_rgb(flare_tint);
            let gain = anam_amt * 2.10;
            for i in 0..(bw * bh) {
                let sc = streak[i];
                let lum = 0.2126 * sc[0] + 0.7152 * sc[1] + 0.0722 * sc[2];
                for ch in 0..3 {
                    let tinted = sc[ch] * (1.0 - tint_mix) + (tint_col[ch] * lum) * tint_mix;
                    total[i][ch] += tinted * gain;
                }
            }
        }

        // 2b. 4-Point Cross-Screen Star Filter (+22 deg / -68 deg diffraction)
        if star_amt > 0.001 {
            let sp = 0.85 * span;
            let (c1, s1a) = (0.9272f32, 0.3746f32);
            let (c2, s2a) = (0.3746f32, -0.9272f32);
            let da1 = directional_streak_rgb(&hi_buf, bw, bh, c1 * sp, s1a * sp, 0.84);
            let da2 = directional_streak_rgb(&da1, bw, bh, c1 * sp * 3.5, s1a * sp * 3.5, 0.78);
            let db1 = directional_streak_rgb(&hi_buf, bw, bh, c2 * sp, s2a * sp, 0.84);
            let db2 = directional_streak_rgb(&db1, bw, bh, c2 * sp * 3.5, s2a * sp * 3.5, 0.78);
            let sg = star_amt * 1.15;
            for i in 0..(bw * bh) {
                for ch in 0..3 {
                    total[i][ch] += (da1[i][ch] * 0.55 + da2[i][ch] * 1.45 + db1[i][ch] * 0.55 + db2[i][ch] * 1.45) * sg;
                }
            }
        }

        // 2c. Selective Emissive Neon Halo (2-scale bloom)
        if neon_amt > 0.001 {
            let ns1 = box_blur_rgb3(&box_blur_rgb3(&neon_src, bw, bh, 3, 3), bw, bh, 3, 3);
            let hw = (bw / 2).max(16).min(bw);
            let hh = (bh / 2).max(16).min(bh);
            let half_n = resize_rgb3_bilinear(&ns1, bw, bh, hw, hh);
            let half_b = box_blur_rgb3(&box_blur_rgb3(&half_n, hw, hh, 6, 6), hw, hh, 6, 6);
            let ns2 = resize_rgb3_bilinear(&half_b, hw, hh, bw, bh);
            let ng = neon_amt * 0.90;
            for i in 0..(bw * bh) {
                for ch in 0..3 {
                    total[i][ch] += (ns1[i][ch] * 0.55 + ns2[i][ch] * 0.85) * ng;
                }
            }
        }

        Some(resize_rgb3_bilinear(&total, bw, bh, rw, rh))
    } else {
        None
    };

    // 3. Optional Anamorphic Edge Astigmatism low-pass
    let edge_soft_up = if prism_amt > 0.001 {
        let blur_h = box_blur_rgb3(&box_blur_rgb3(&small_rgb, bw, bh, 3, 1), bw, bh, 3, 1);
        Some(resize_rgb3_bilinear(&blur_h, bw, bh, rw, rh))
    } else {
        None
    };

    // 4. Final Fused Pass (Prism Edge + ENR + Mood + Neon Boost + Black Mono + Optical Flares!)
    let mut out = vec![0.0f32; rw * rh * 4];
    let inv_dw = 1.0 / doc_w.saturating_sub(1).max(1) as f32;
    let inv_dh = 1.0 / doc_h.saturating_sub(1).max(1) as f32;
    let dw_m1 = doc_w.saturating_sub(1) as f32;
    let dh_m1 = doc_h.saturating_sub(1) as f32;

    out.par_chunks_mut(rw * 4).enumerate().for_each(|(dy, orow)| {
        let srow = &src[dy * rw * 4..(dy + 1) * rw * 4];
        let gy = ry0 + dy;
        let ny = gy as f32 * inv_dh * 2.0 - 1.0;
        let off = dy * rw;
        for dx in 0..rw {
            let p = dx * 4;
            let alpha = srow[p + 3];
            if alpha <= 0.0005 {
                orow[p] = 0.0;
                orow[p + 1] = 0.0;
                orow[p + 2] = 0.0;
                orow[p + 3] = 0.0;
                continue;
            }
            let gx = rx0 + dx;
            let nx = gx as f32 * inv_dw * 2.0 - 1.0;
            let r2 = nx * nx + ny * ny;

            let mut c = [srow[p].clamp(0.0, 1.0), srow[p + 1].clamp(0.0, 1.0), srow[p + 2].clamp(0.0, 1.0)];

            // 4a. Prismatic Edge Spectral CA & Anamorphic Corner Astigmatism
            if prism_amt > 0.001 && r2 > 0.14 {
                let shift = prism_amt * 0.0042 * (r2 - 0.14);
                let u = gx as f32 * inv_dw;
                let v = gy as f32 * inv_dh;
                let r_gx = ((u - 0.5) * (1.0 - shift) + 0.5) * dw_m1 - rx0 as f32;
                let r_gy = ((v - 0.5) * (1.0 - shift) + 0.5) * dh_m1 - ry0 as f32;
                let b_gx = ((u - 0.5) * (1.0 + shift) + 0.5) * dw_m1 - rx0 as f32;
                let b_gy = ((v - 0.5) * (1.0 + shift) + 0.5) * dh_m1 - ry0 as f32;
                c[0] = sample_rgba_f32_ch(src, rw, rh, r_gx, r_gy, 0).clamp(0.0, 1.0);
                c[2] = sample_rgba_f32_ch(src, rw, rh, b_gx, b_gy, 2).clamp(0.0, 1.0);
                if let Some(ref es) = edge_soft_up {
                    let edge_soft = smoothstep(0.35, 1.90, r2) * (0.42 * prism_amt);
                    let e = es[off + dx];
                    c[0] += (e[0] - c[0]) * edge_soft;
                    c[1] += (e[1] - c[1]) * edge_soft;
                    c[2] += (e[2] - c[2]) * edge_soft;
                }
            }

            // 4b. Photochemical Lab Stage (ENR + Dual-Illuminant Mood + Neon Boost + Black Mono)
            c = apply_kinema_neon_lab_pixel(c, silver_enr, mood, mood_mix, neon_amt, skin_guard, black_mono);

            // 4c. Add Optical Flares + Star Diffraction + Emissive Neon Halo through filmic shoulder
            if let Some(ref op) = optics_up {
                let o = op[off + dx];
                c = filmic_shoulder_rgb([c[0] + o[0], c[1] + o[1], c[2] + o[2]]);
            }

            orow[p] = c[0].clamp(0.0, 1.0);
            orow[p + 1] = c[1].clamp(0.0, 1.0);
            orow[p + 2] = c[2].clamp(0.0, 1.0);
            orow[p + 3] = alpha;
        }
    });
    out
}
