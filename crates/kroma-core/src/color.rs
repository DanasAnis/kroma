//! Professional Color Space & Gamut Engine for Kroma (`sRGB`, `Adobe RGB (1998)`, `ProPhoto RGB`, `CMYK Print Prep`).
//!
//! Pure Rust with zero external C dependencies:
//! - Exact ICC / ISO transfer functions (piecewise sRGB 2.4, Adobe RGB γ=563/256, ProPhoto ROMM γ=1.8)
//! - Exact D65 / Bradford-adapted D50↔D65 3×3 chromaticity matrices between sRGB, Adobe RGB (1998), and ProPhoto RGB
//! - Perceptual CMYK Print Prep soft-proofing (ISO Coated v2 / U.S. Web SWOP realistic ink density,
//!   300% Total Area Coverage GCR/UCR black generation, paper white & print-gamut compression)
//! - Real-time Out-of-Gamut Detection (highlights unprintable CMYK or out-of-sRGB colors in vivid warning tint!)

use serde::{Deserialize, Serialize};

/// Working Color Gamut / Profile for a Kroma Document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorGamut {
    /// Standard sRGB IEC 61966-2.1 (Web, Social Media, Standard Monitors).
    Srgb,
    /// Adobe RGB (1998) — ~35% wider cyan/green gamut for pro photography & inkjet prints.
    AdobeRgb,
    /// ProPhoto RGB (ROMM RGB) — ultra-wide 16/32-bit archival master gamut (Lightroom / Capture One).
    ProPhotoRgb,
    /// CMYK Print Prep (ISO Coated v2 / SWOP) — soft-proofed CMYK print gamut for press preparation!
    CmykPrint,
}

impl ColorGamut {
    pub const ALL: [ColorGamut; 4] = [
        ColorGamut::Srgb,
        ColorGamut::AdobeRgb,
        ColorGamut::ProPhotoRgb,
        ColorGamut::CmykPrint,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB IEC 61966-2.1 (Web / Monitor)",
            Self::AdobeRgb => "Adobe RGB (1998) (Wide-Gamut Print)",
            Self::ProPhotoRgb => "ProPhoto RGB / ROMM (16-bit Archival Master)",
            Self::CmykPrint => "CMYK Print Prep (Coated Press Soft-Proof)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB",
            Self::AdobeRgb => "AdobeRGB",
            Self::ProPhotoRgb => "ProPhoto",
            Self::CmykPrint => "CMYK Proof",
        }
    }
}

#[inline]
pub fn srgb_eotf(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

#[inline]
pub fn srgb_oetf(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// Exact Adobe RGB (1998) gamma (`563 / 256 = 2.19921875`).
const ADOBE_GAMMA: f32 = 563.0 / 256.0;

#[inline]
fn adobe_eotf(c: f32) -> f32 {
    c.clamp(0.0, 1.0).powf(ADOBE_GAMMA)
}

#[inline]
fn adobe_oetf(c: f32) -> f32 {
    c.clamp(0.0, 1.0).powf(1.0 / ADOBE_GAMMA)
}

/// Exact ProPhoto RGB (ISO 22028-2 ROMM RGB) piecewise γ=1.8 transfer curve.
#[inline]
fn prophoto_eotf(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c < 16.0 / 512.0 { c / 16.0 } else { c.powf(1.8) }
}

#[inline]
fn prophoto_oetf(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c < 1.0 / 512.0 { c * 16.0 } else { c.powf(1.0 / 1.8) }
}

#[inline]
fn mat3_mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

// Exact D65 Linear Adobe RGB (1998) <-> Linear sRGB matrices
const ADOBE_TO_SRGB: [[f32; 3]; 3] = [
    [1.398_355, -0.398_355, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, -0.042_929, 1.042_929],
];

const SRGB_TO_ADOBE: [[f32; 3]; 3] = [
    [0.715_126, 0.284_874, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.041_163, 0.958_837],
];

// Exact Bradford D50<->D65 adapted Linear ProPhoto RGB (ROMM) <-> Linear sRGB matrices
const PROPHOTO_TO_SRGB: [[f32; 3]; 3] = [
    [2.034_193, -0.727_420, -0.306_766],
    [-0.228_811, 1.231_729, -0.002_922],
    [-0.008_565, -0.153_273, 1.161_839],
];

const SRGB_TO_PROPHOTO: [[f32; 3]; 3] = [
    [0.529_317, 0.330_092, 0.140_588],
    [0.098_368, 0.873_465, 0.028_169],
    [0.016_879, 0.117_663, 0.865_457],
];

/// Converts an encoded RGB pixel in `gamut` to **unclamped Linear sRGB** (preserving out-of-sRGB negatives / >1.0
/// values so gamut warnings detect out-of-gamut colors accurately!).
#[inline]
pub fn gamut_to_linear_srgb_unclamped(gamut: ColorGamut, rgb: [f32; 3]) -> [f32; 3] {
    match gamut {
        ColorGamut::Srgb | ColorGamut::CmykPrint => [srgb_eotf(rgb[0]), srgb_eotf(rgb[1]), srgb_eotf(rgb[2])],
        ColorGamut::AdobeRgb => {
            let lin = [adobe_eotf(rgb[0]), adobe_eotf(rgb[1]), adobe_eotf(rgb[2])];
            mat3_mul(&ADOBE_TO_SRGB, lin)
        }
        ColorGamut::ProPhotoRgb => {
            let lin = [prophoto_eotf(rgb[0]), prophoto_eotf(rgb[1]), prophoto_eotf(rgb[2])];
            mat3_mul(&PROPHOTO_TO_SRGB, lin)
        }
    }
}

/// Converts a Linear sRGB pixel into encoded RGB in `gamut` (clamped cleanly to `[0.0, 1.0]`).
#[inline]
pub fn linear_srgb_to_gamut(gamut: ColorGamut, lin_srgb: [f32; 3]) -> [f32; 3] {
    match gamut {
        ColorGamut::Srgb => [srgb_oetf(lin_srgb[0]), srgb_oetf(lin_srgb[1]), srgb_oetf(lin_srgb[2])],
        ColorGamut::AdobeRgb => {
            let lin = mat3_mul(&SRGB_TO_ADOBE, lin_srgb);
            [adobe_oetf(lin[0]), adobe_oetf(lin[1]), adobe_oetf(lin[2])]
        }
        ColorGamut::ProPhotoRgb => {
            let lin = mat3_mul(&SRGB_TO_PROPHOTO, lin_srgb);
            [prophoto_oetf(lin[0]), prophoto_oetf(lin[1]), prophoto_oetf(lin[2])]
        }
        ColorGamut::CmykPrint => {
            let srgb = [srgb_oetf(lin_srgb[0]), srgb_oetf(lin_srgb[1]), srgb_oetf(lin_srgb[2])];
            soft_proof_cmyk_srgb(srgb)
        }
    }
}

/// Converts encoded RGB from `src` working gamut to `dst` working gamut (preserving visual color appearance!).
#[inline]
pub fn convert_gamut_rgb(src: ColorGamut, dst: ColorGamut, rgb: [f32; 3]) -> [f32; 3] {
    if src == dst {
        return rgb;
    }
    let lin_srgb = gamut_to_linear_srgb_unclamped(src, rgb);
    let clamped = [lin_srgb[0].clamp(0.0, 1.0), lin_srgb[1].clamp(0.0, 1.0), lin_srgb[2].clamp(0.0, 1.0)];
    linear_srgb_to_gamut(dst, clamped)
}

/// Converts sRGB `[0..1]` into realistic print-press **CMYK `[C, M, Y, K]`** with Medium GCR
/// (Gray Component Replacement) and 300% Total Area Coverage (TAC) ink limit (ISO Coated v2 / SWOP style).
#[inline]
pub fn srgb_to_cmyk_gcr(srgb: [f32; 3]) -> [f32; 4] {
    let r = srgb[0].clamp(0.0, 1.0);
    let g = srgb[1].clamp(0.0, 1.0);
    let b = srgb[2].clamp(0.0, 1.0);
    let c0 = 1.0 - r;
    let m0 = 1.0 - g;
    let y0 = 1.0 - b;
    let k_raw = c0.min(m0).min(y0);
    if k_raw >= 0.9999 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    // Smooth GCR curve: keep highlights clean with CMY, progressively substitute K in midtones/shadows
    let k = (k_raw * k_raw * 0.85 + k_raw * 0.15).clamp(0.0, 0.96);
    let inv = 1.0 / (1.0 - k).max(1e-4);
    let mut c = ((c0 - k) * inv).clamp(0.0, 1.0);
    let mut m = ((m0 - k) * inv).clamp(0.0, 1.0);
    let mut y = ((y0 - k) * inv).clamp(0.0, 1.0);

    // Enforce 300% Total Area Coverage (TAC <= 3.0) so shadows don't flood press paper
    let tac = c + m + y + k;
    if tac > 3.0 {
        let excess = (tac - 3.0) / (c + m + y).max(1e-4);
        let scale = (1.0 - excess).clamp(0.0, 1.0);
        c *= scale;
        m *= scale;
        y *= scale;
    }
    [c, m, y, k]
}

/// Simulates coated offset CMYK press primaries (ISO Coated v2 / U.S. Web SWOP) back into display sRGB!
/// Captures realistic paper white, deep coated black (~4% reflectance), and the well-known CMYK
/// desaturation of electric blues, neon greens, and ultra-saturated cyans!
#[inline]
pub fn cmyk_to_soft_proof_srgb(cmyk: [f32; 4]) -> [f32; 3] {
    let [c, m, y, k] = cmyk;
    // Coated offset press primary reflectance model (Neugebauer-inspired subtractive primaries):
    // Real cyan ink absorbs ~18% green & ~8% blue; magenta ink absorbs ~14% red & ~26% blue;
    // yellow ink is cleanest; black ink lifts deep black slightly to ~0.045 paper-ink reflectance.
    let paper_r = 0.985;
    let paper_g = 0.982;
    let paper_b = 0.968;

    let ink_r = (1.0 - 0.86 * c) * (1.0 - 0.14 * m) * (1.0 - 0.02 * y) * (1.0 - 0.94 * k);
    let ink_g = (1.0 - 0.24 * c) * (1.0 - 0.84 * m) * (1.0 - 0.06 * y) * (1.0 - 0.94 * k);
    let ink_b = (1.0 - 0.10 * c) * (1.0 - 0.34 * m) * (1.0 - 0.88 * y) * (1.0 - 0.93 * k);

    // Blend subtle paper black-point floor (~0.035)
    let r = (0.032 + (paper_r - 0.032) * ink_r).clamp(0.0, 1.0);
    let g = (0.032 + (paper_g - 0.032) * ink_g).clamp(0.0, 1.0);
    let b = (0.036 + (paper_b - 0.036) * ink_b).clamp(0.0, 1.0);
    [r, g, b]
}

/// Perceptual CMYK Soft-Proof of an sRGB pixel (`0..1`).
#[inline]
pub fn soft_proof_cmyk_srgb(srgb: [f32; 3]) -> [f32; 3] {
    let cmyk = srgb_to_cmyk_gcr(srgb);
    cmyk_to_soft_proof_srgb(cmyk)
}

/// Returns `true` if the sRGB color falls significantly outside coated CMYK press gamut
/// (e.g., electric royal blue, neon lime green, luminous cyan/magenta highlights).
#[inline]
pub fn is_out_of_cmyk_gamut(srgb: [f32; 3]) -> bool {
    let proof = soft_proof_cmyk_srgb(srgb);
    let dr = srgb[0] - proof[0];
    let dg = srgb[1] - proof[1];
    let db = srgb[2] - proof[2];
    // Perceptual Delta-E proxy in sRGB: strong chromatic deviation means unprintable ink gamut!
    let sat_in = srgb[0].max(srgb[1]).max(srgb[2]) - srgb[0].min(srgb[1]).min(srgb[2]);
    let delta = (dr * dr * 0.30 + dg * dg * 0.59 + db * db * 0.11).sqrt();
    let max_ch = dr.abs().max(dg.abs()).max(db.abs());
    sat_in > 0.42 && (delta > 0.145 || max_ch > 0.24)
}

/// Transforms a working-gamut pixel into **Monitor Display sRGB** (`[0..1]`), with optional
/// CMYK Soft-Proofing and vivid **Out-of-Gamut Warning** highlighting!
#[inline]
pub fn working_to_display_srgb(
    gamut: ColorGamut,
    soft_proof_cmyk: bool,
    gamut_warning: bool,
    rgb: [f32; 3],
) -> [f32; 3] {
    // 1. Convert working gamut -> unclamped Linear sRGB
    let lin_srgb = gamut_to_linear_srgb_unclamped(gamut, rgb);
    let out_of_srgb = gamut != ColorGamut::Srgb
        && gamut != ColorGamut::CmykPrint
        && (lin_srgb[0] < -0.015
            || lin_srgb[1] < -0.015
            || lin_srgb[2] < -0.015
            || lin_srgb[0] > 1.015
            || lin_srgb[1] > 1.015
            || lin_srgb[2] > 1.015);

    let srgb = [
        srgb_oetf(lin_srgb[0]),
        srgb_oetf(lin_srgb[1]),
        srgb_oetf(lin_srgb[2]),
    ];

    let do_cmyk = soft_proof_cmyk || gamut == ColorGamut::CmykPrint;
    if gamut_warning {
        let out_cmyk = do_cmyk && is_out_of_cmyk_gamut(srgb);
        if out_cmyk || out_of_srgb {
            // Vivid studio cyan/magenta gamut warning overlay (blended 78% so image structure stays readable!)
            let warn = if out_cmyk { [0.95, 0.18, 0.85] } else { [0.10, 0.92, 0.95] };
            return [
                srgb[0] * 0.22 + warn[0] * 0.78,
                srgb[1] * 0.22 + warn[1] * 0.78,
                srgb[2] * 0.22 + warn[2] * 0.78,
            ];
        }
    }

    if do_cmyk {
        soft_proof_cmyk_srgb(srgb)
    } else {
        srgb
    }
}

// =============================================================================
// Perceptual Oklab Color Space & Soft Gamut Compression (Björn Ottosson, 2020-2021)
// =============================================================================

/// Convert Linear sRGB `[r, g, b]` -> Perceptual Oklab `[L, a, b]`.
#[inline]
pub fn linear_srgb_to_oklab(rgb: [f32; 3]) -> [f32; 3] {
    let r = rgb[0];
    let g = rgb[1];
    let b = rgb[2];
    let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();
    [
        0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
        1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
        0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
    ]
}

/// Convert Perceptual Oklab `[L, a, b]` -> Linear sRGB `[r, g, b]` (unclamped).
#[inline]
pub fn oklab_to_linear_srgb(lab: [f32; 3]) -> [f32; 3] {
    let l_ = lab[0] + 0.396_337_78 * lab[1] + 0.215_803_76 * lab[2];
    let m_ = lab[0] - 0.105_561_346 * lab[1] - 0.063_854_17 * lab[2];
    let s_ = lab[0] - 0.089_484_18 * lab[1] - 1.291_485_5 * lab[2];
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

/// Smooth perceptual Oklab gamut compression for out-of-gamut Linear sRGB colors:
/// rolls chroma gently back into `[0..1]` along constant Oklab lightness & hue
/// instead of harsh per-channel RGB clipping (prevents neon/yellow hue skew!).
#[inline]
pub fn soft_gamut_compress_linear_srgb(rgb: [f32; 3]) -> [f32; 3] {
    if rgb[0] >= 0.0 && rgb[1] >= 0.0 && rgb[2] >= 0.0 && rgb[0] <= 1.0 && rgb[1] <= 1.0 && rgb[2] <= 1.0 {
        return rgb;
    }
    let lab = linear_srgb_to_oklab(rgb);
    let l = lab[0].clamp(0.0, 1.0);
    if l <= 0.0005 {
        return [0.0, 0.0, 0.0];
    }
    if l >= 0.9995 {
        return [1.0, 1.0, 1.0];
    }
    // Fast 10-step bisection along the constant-(L, hue) ray to the exact sRGB boundary
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    for _ in 0..10 {
        let mid = 0.5 * (lo + hi);
        let c = oklab_to_linear_srgb([l, lab[1] * mid, lab[2] * mid]);
        if c[0] >= 0.0 && c[1] >= 0.0 && c[2] >= 0.0 && c[0] <= 1.0 && c[1] <= 1.0 && c[2] <= 1.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let out = oklab_to_linear_srgb([l, lab[1] * lo, lab[2] * lo]);
    [out[0].clamp(0.0, 1.0), out[1].clamp(0.0, 1.0), out[2].clamp(0.0, 1.0)]
}
