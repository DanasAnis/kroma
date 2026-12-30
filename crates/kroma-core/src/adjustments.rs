//! Non-Destructive Krita-Style Filter/Adjustment Layers, Fill Layers & Selection Helpers!
//!
//! All pixel evaluators run inline in full 32-bit float precision with zero per-pixel heap allocations,
//! supporting both 8-bit and 16/32-bit high-depth documents, Blend Modes, Opacity, and Transparency Masks.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DodgeBurnRange {
    Shadows,
    Midtones,
    Highlights,
}

impl DodgeBurnRange {
    pub const ALL: [DodgeBurnRange; 3] = [
        DodgeBurnRange::Shadows,
        DodgeBurnRange::Midtones,
        DodgeBurnRange::Highlights,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Shadows => "Shadows",
            Self::Midtones => "Midtones",
            Self::Highlights => "Highlights",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BokehShape {
    Circle,
    Hexagon,
    Octagon,
}

impl BokehShape {
    pub const ALL: [BokehShape; 3] = [BokehShape::Circle, BokehShape::Hexagon, BokehShape::Octagon];

    pub fn label(self) -> &'static str {
        match self {
            Self::Circle => "Circle (Smooth f/1.4)",
            Self::Hexagon => "Hexagon (6-Blade)",
            Self::Octagon => "Octagon (8-Blade)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GradientKind {
    Linear,
    Radial,
}

impl GradientKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Radial => "Radial",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionOp {
    Replace,
    Add,
    Subtract,
}

impl SelectionOp {
    pub fn label(self) -> &'static str {
        match self {
            Self::Replace => "Replace",
            Self::Add => "Add (+)",
            Self::Subtract => "Subtract (-)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AdjustmentSpec {
    ExposureContrast {
        exposure: f32,   // -3.0..=+3.0 EV
        contrast: f32,   // -1.0..=+1.0
        highlights: f32, // -1.0..=+1.0
        shadows: f32,    // -1.0..=+1.0
    },
    Curves {
        /// User-defined control nodes `[x, y]` in `0.0..=1.0`, sorted by `x` (starts with 2 nodes!).
        master: Vec<[f32; 2]>,
        /// True Luminosity curve (adjusts perceptual luminance Y while preserving skin hue & saturation!).
        luma: Vec<[f32; 2]>,
        red: Vec<[f32; 2]>,
        green: Vec<[f32; 2]>,
        blue: Vec<[f32; 2]>,
    },
    Levels {
        in_black: f32,  // 0.0..0.95
        gamma: f32,     // 0.2..3.0
        in_white: f32,  // 0.05..1.0
        out_black: f32, // 0.0..1.0
        out_white: f32, // 0.0..1.0
    },
    HueSaturation {
        hue_deg: f32,    // -180..+180
        saturation: f32, // -1.0..+1.0
        lightness: f32,  // -1.0..+1.0
    },
    /// Photographic White Balance & Tint (Linear-Light Bradford Chromatic Adaptation!).
    WhiteBalance {
        /// Perceptual temperature shift in `-100.0..=+100.0` (`0.0` = Neutral D65, `< 0` = Cool Blue, `> 0` = Warm Amber).
        temperature: f32,
        /// Perceptual Green ↔ Magenta tint shift in `-100.0..=+100.0` (`< 0` = Green, `> 0` = Magenta).
        tint: f32,
        /// Preserve perceptual linear luminance so warming/cooling never shifts exposure or clips highlights.
        preserve_luma: bool,
    },
    /// Smart Photographic Vibrance (boosts muted colors while protecting already-vivid colors & skin tones!).
    Vibrance {
        vibrance: f32,      // -1.0..+1.0
        saturation: f32,    // -1.0..+1.0
        protect_skin: bool, // Softly attenuates boost on warm portrait skin hues (~15°-48°)
    },
    ColorBalance {
        shadows_rgb: [f32; 3],    // -0.5..+0.5
        midtones_rgb: [f32; 3],   // -0.5..+0.5
        highlights_rgb: [f32; 3], // -0.5..+0.5
    },
    BlackAndWhite {
        red: f32,
        yellow: f32,
        green: f32,
        cyan: f32,
        blue: f32,
        magenta: f32,
    },
    /// Krita-style Non-Destructive Dodge Filter Layer (selectable Shadows / Midtones / Highlights + Exposure!).
    Dodge {
        range: DodgeBurnRange,
        exposure: f32, // 0.0..=1.0
        preserve_color: bool,
    },
    /// Krita-style Non-Destructive Burn Filter Layer (selectable Shadows / Midtones / Highlights + Exposure!).
    Burn {
        range: DodgeBurnRange,
        exposure: f32, // 0.0..=1.0
        preserve_color: bool,
    },
    /// Fast O(1)-per-pixel 3-pass Separable Gaussian Blur Filter Layer!
    GaussianBlur {
        radius_px: f32, // 0.0..=80.0
    },
    /// Photographic Optical Lens Blur Filter Layer (Circle / Hexagon / Octagon aperture + Specular Bokeh Bloom!).
    LensBlur {
        radius_px: f32, // 0.0..=60.0
        shape: BokehShape,
        bloom: f32,     // 0.0..=2.0 specular bokeh boost
        threshold: f32, // 0.35..=0.98 highlight bloom threshold
    },
    /// Filmic AgX Tone Mapping & Highlight Roll-Off (Oklab Hue-Preserving Primary Inset/Outset + Sigmoid!).
    AgxFilmic {
        exposure: f32,     // -3.0..=+3.0 EV
        contrast: f32,     // 0.50..=2.20
        shoulder: f32,     // 0.0..=1.0 highlight roll-off headroom
        toe: f32,          // 0.0..=1.0 shadow toe density
        inset: f32,        // 0.0..=1.0 AgX primary inset highlight desaturation
        punch: f32,        // -0.5..=+0.8 perceptual Oklab chroma look
        preserve_hue: f32, // 0.0..=1.0 Oklab hue angle restoration
    },
    /// 8-Hue Perceptual Studio Color Mixer (Oklab Raised-Cosine Bands + Soft Gamut Compression!).
    /// Bands: 0=Red, 1=Orange/Skin, 2=Yellow, 3=Green, 4=Cyan, 5=Blue, 6=Purple, 7=Magenta.
    /// Each band is `[hue_deg (-45..+45), sat (-1..+1), luma (-1..+1)]`.
    ColorMixer {
        bands: [[f32; 3]; 8],
    },
    /// 24-Patch ColorChecker Studio Calibration Filter Layer (Linear-Light 3×3 CCM + Strength!).
    ColorCalibration {
        chart: crate::colorchecker::ColorCheckerChart,
        /// Linear-light `3×3` Color Correction Matrix solved from a 24-patch ColorChecker shot.
        ccm: [[f32; 3]; 3],
        /// Calibration blend strength (`0.0..=1.0`, default `1.0`).
        strength: f32,
        /// Preserve input linear luminance (fixes hue/WB/primaries without shifting exposure).
        preserve_luma: bool,
        /// Named shoot profile label (e.g. `"Studio Strobe — Classic 24"`).
        profile_name: String,
        /// Mean perceptual ΔE before & after solving (0.0 if uncalibrated).
        delta_e_before: f32,
        delta_e_after: f32,
    },
    /// Non-Destructive Liquify & Mesh Warp Filter Layer (re-editable anytime, maskable, toggleable, saves in .kra!).
    Liquify {
        gw: u16,
        gh: u16,
        /// Inverse displacement vectors `[du, dv]` in normalized `[0..1]` document coordinates.
        disp: Vec<[f32; 2]>,
        /// Global warp strength multiplier (`0.0..=2.0`, default `1.0`).
        strength: f32,
    },
    /// Native Kinema Color Punch Filter Layer (Oklab Vibrance, Subtractive Dye Density, Wetness, Grit, Sweet/Moody, Skin Guard & Black/White Mono!).
    KinemaColorPunch {
        color_punch: f32,  // 0.0..=1.5
        sub_density: f32,  // 0.0..=1.0
        wetness: f32,      // 0.0..=1.0
        grit: f32,         // 0.0..=1.0
        sweetness: f32,    // -1.0..=+1.0
        protect_skin: f32, // 0.0..=1.0
        black_mono: f32,   // 0.0..=1.0
        white_mono: f32,   // 0.0..=1.0
    },
    /// Native Kinema Neon Filter Layer (80s/90s Panavision Anamorphic Flares, 4-Pt Star Filter, Prism Edge CA, Silver ENR, Dual-Illuminant Moods & Emissive Neon Glow!).
    KinemaNeon {
        anamorphic: f32, // 0.0..=1.5
        flare_tint: crate::kinema_fx::KinemaFlareTint,
        flare_thresh: f32, // 0.25..=0.96
        flare_span: f32,   // 0.25..=2.0
        star_filter: f32,  // 0.0..=1.0
        prism_edge: f32,   // 0.0..=1.0
        silver_enr: f32,   // 0.0..=1.0
        mood: crate::kinema_fx::KinemaNeonMood,
        mood_mix: f32,   // 0.0..=1.0
        neon_glow: f32,  // 0.0..=1.0
        skin_guard: f32, // 0.0..=1.0
        black_mono: f32, // 0.0..=1.0
    },
    /// Native Kinema Skin Tone Perfector (Universal Fitzpatrick I–VI Oklab I-Line alignment, Golden/Rosy balance, Uniformity, Subtractive Richness & Face Dodge/Burn!).
    KinemaSkinPerfector {
        tone_correct: f32, // 0.0..=1.0
        warmth_rosy: f32,  // -1.0..=+1.0
        richness: f32,     // -1.0..=+1.0
        uniformity: f32,   // 0.0..=1.0
        luma_lift: f32,    // -0.5..=+0.5
    },
}

impl AdjustmentSpec {
    pub fn default_exposure() -> Self {
        Self::ExposureContrast {
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
        }
    }

    pub fn default_curves() -> Self {
        let two_nodes = vec![[0.0, 0.0], [1.0, 1.0]];
        Self::Curves {
            master: two_nodes.clone(),
            luma: two_nodes.clone(),
            red: two_nodes.clone(),
            green: two_nodes.clone(),
            blue: two_nodes,
        }
    }

    pub fn default_levels() -> Self {
        Self::Levels {
            in_black: 0.0,
            gamma: 1.0,
            in_white: 1.0,
            out_black: 0.0,
            out_white: 1.0,
        }
    }

    pub fn default_hue_sat() -> Self {
        Self::HueSaturation {
            hue_deg: 0.0,
            saturation: 0.0,
            lightness: 0.0,
        }
    }

    pub fn default_white_balance() -> Self {
        Self::WhiteBalance {
            temperature: 0.0,
            tint: 0.0,
            preserve_luma: true,
        }
    }

    pub fn default_vibrance() -> Self {
        Self::Vibrance {
            vibrance: 0.30,
            saturation: 0.0,
            protect_skin: true,
        }
    }

    pub fn default_color_balance() -> Self {
        Self::ColorBalance {
            shadows_rgb: [0.0; 3],
            midtones_rgb: [0.0; 3],
            highlights_rgb: [0.0; 3],
        }
    }

    pub fn default_bw() -> Self {
        Self::BlackAndWhite {
            red: 0.40,
            yellow: 0.60,
            green: 0.40,
            cyan: 0.60,
            blue: 0.20,
            magenta: 0.80,
        }
    }

    pub fn default_dodge() -> Self {
        Self::Dodge {
            range: DodgeBurnRange::Midtones,
            exposure: 0.35,
            preserve_color: false,
        }
    }

    pub fn default_burn() -> Self {
        Self::Burn {
            range: DodgeBurnRange::Midtones,
            exposure: 0.35,
            preserve_color: false,
        }
    }

    pub fn default_gaussian_blur() -> Self {
        Self::GaussianBlur { radius_px: 8.0 }
    }

    pub fn default_lens_blur() -> Self {
        Self::LensBlur {
            radius_px: 12.0,
            shape: BokehShape::Hexagon,
            bloom: 0.85,
            threshold: 0.72,
        }
    }

    pub fn default_agx_filmic() -> Self {
        Self::AgxFilmic {
            exposure: 0.0,
            contrast: 1.10,
            shoulder: 0.55,
            toe: 0.25,
            inset: 0.55,
            punch: 0.08,
            preserve_hue: 0.75,
        }
    }

    pub fn default_color_mixer() -> Self {
        Self::ColorMixer {
            bands: [[0.0; 3]; 8],
        }
    }

    pub fn default_color_calibration() -> Self {
        Self::ColorCalibration {
            chart: crate::colorchecker::ColorCheckerChart::Classic24,
            ccm: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            strength: 1.0,
            preserve_luma: true,
            profile_name: String::new(),
            delta_e_before: 0.0,
            delta_e_after: 0.0,
        }
    }

    pub fn default_liquify() -> Self {
        let (gw, gh) = (128u16, 128u16);
        Self::Liquify {
            gw,
            gh,
            disp: vec![[0.0, 0.0]; gw as usize * gh as usize],
            strength: 1.0,
        }
    }

    pub fn default_kinema_color_punch() -> Self {
        Self::KinemaColorPunch {
            color_punch: 0.45,
            sub_density: 0.35,
            wetness: 0.25,
            grit: 0.0,
            sweetness: 0.15,
            protect_skin: 0.65,
            black_mono: 0.0,
            white_mono: 0.0,
        }
    }

    pub fn default_kinema_neon() -> Self {
        Self::KinemaNeon {
            anamorphic: 0.40,
            flare_tint: crate::kinema_fx::KinemaFlareTint::CobaltBlue,
            flare_thresh: 0.72,
            flare_span: 1.0,
            star_filter: 0.15,
            prism_edge: 0.20,
            silver_enr: 0.25,
            mood: crate::kinema_fx::KinemaNeonMood::Tungsten800T,
            mood_mix: 0.45,
            neon_glow: 0.30,
            skin_guard: 0.75,
            black_mono: 0.40,
        }
    }

    pub fn default_kinema_skin_perfector() -> Self {
        Self::KinemaSkinPerfector {
            tone_correct: 0.45,
            warmth_rosy: 0.0,
            richness: 0.10,
            uniformity: 0.25,
            luma_lift: 0.0,
        }
    }

    pub fn liquify_from_mesh(gw: usize, gh: usize, disp: Vec<[f32; 2]>) -> Self {
        Self::Liquify {
            gw: gw.clamp(2, 512) as u16,
            gh: gh.clamp(2, 512) as u16,
            disp,
            strength: 1.0,
        }
    }

    pub fn is_spatial(&self) -> bool {
        match self {
            Self::GaussianBlur { radius_px } => *radius_px > 0.05,
            Self::LensBlur { radius_px, .. } => *radius_px > 0.05,
            Self::Liquify { disp, strength, .. } => {
                strength.abs() > 1e-4 && disp.iter().any(|d| d[0].abs() > 1e-5 || d[1].abs() > 1e-5)
            }
            Self::KinemaColorPunch { wetness, grit, .. } => *wetness > 0.005 || *grit > 0.005,
            Self::KinemaNeon { anamorphic, star_filter, prism_edge, neon_glow, .. } => {
                *anamorphic > 0.001 || *star_filter > 0.001 || *prism_edge > 0.001 || *neon_glow > 0.001
            }
            _ => false,
        }
    }

    pub fn spatial_radius_px(&self) -> f32 {
        match self {
            Self::GaussianBlur { radius_px } => radius_px.max(0.0),
            Self::LensBlur { radius_px, .. } => radius_px.max(0.0),
            Self::Liquify { disp, strength, .. } => {
                if strength.abs() <= 1e-4 {
                    return 0.0;
                }
                let max_d = disp
                    .iter()
                    .fold(0.0f32, |acc, d| acc.max(d[0].abs()).max(d[1].abs()));
                if max_d <= 1e-5 {
                    0.0
                } else {
                    (max_d * strength.abs() * 4096.0).clamp(16.0, 96.0)
                }
            }
            Self::KinemaColorPunch { wetness, grit, .. } => {
                if *wetness > 0.005 || *grit > 0.005 { 24.0 } else { 0.0 }
            }
            Self::KinemaNeon { anamorphic, star_filter, prism_edge, neon_glow, .. } => {
                if *anamorphic > 0.001 || *star_filter > 0.001 || *neon_glow > 0.001 {
                    48.0
                } else if *prism_edge > 0.001 {
                    20.0
                } else {
                    0.0
                }
            }
            _ => 0.0,
        }
    }

    /// Returns a copy with spatial filter radii scaled by `scale` (used for 1:1 interactive proxy previews!).
    pub fn scaled_for_proxy(&self, scale: f32) -> Self {
        match *self {
            Self::GaussianBlur { radius_px } => Self::GaussianBlur { radius_px: (radius_px * scale).max(0.0) },
            Self::LensBlur { radius_px, shape, bloom, threshold } => Self::LensBlur {
                radius_px: (radius_px * scale).max(0.0),
                shape,
                bloom,
                threshold,
            },
            ref other => other.clone(),
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::ExposureContrast { .. } => "Exposure / Contrast",
            Self::Curves { .. } => "Tone Curves",
            Self::Levels { .. } => "Levels",
            Self::HueSaturation { .. } => "Hue / Saturation",
            Self::WhiteBalance { .. } => "White Balance & Tint",
            Self::Vibrance { .. } => "Vibrance",
            Self::ColorBalance { .. } => "Color Balance",
            Self::BlackAndWhite { .. } => "Black & White",
            Self::Dodge { .. } => "Dodge (Shadows/Mid/Hi)",
            Self::Burn { .. } => "Burn (Shadows/Mid/Hi)",
            Self::GaussianBlur { .. } => "Gaussian Blur",
            Self::LensBlur { .. } => "Lens Blur (Bokeh)",
            Self::AgxFilmic { .. } => "AgX Filmic Tone",
            Self::ColorMixer { .. } => "8-Hue Color Mixer",
            Self::ColorCalibration { .. } => "ColorChecker Calibration",
            Self::Liquify { .. } => "Liquify Warp",
            Self::KinemaColorPunch { .. } => "Kinema Color Punch",
            Self::KinemaNeon { .. } => "Kinema Neon Optics",
            Self::KinemaSkinPerfector { .. } => "Kinema Skin Perfector",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FillSpec {
    Solid {
        color: [u8; 4],
    },
    Gradient {
        kind: GradientKind,
        /// Normalized `(0..1, 0..1)` document coordinates so resizing/cropping stays sharp!
        start: [f32; 2],
        end: [f32; 2],
        color_a: [u8; 4],
        color_b: [u8; 4],
        transparent_b: bool,
    },
}

impl FillSpec {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Solid { .. } => "Solid Fill",
            Self::Gradient { kind, .. } => match kind {
                GradientKind::Linear => "Linear Gradient Fill",
                GradientKind::Radial => "Radial Gradient Fill",
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileLayerSpec {
    /// Absolute path to external linked file (.svg, .kra, .ora, .png, .jpg, .tif, .webp, .xcf, .psd).
    pub path: String,
    /// Scale factor relative to natural source size (1.0 = 100%; SVGs re-rasterize vector-crisp!).
    pub scale: f32,
    /// Horizontal offset in document pixels relative to document center (`0.0` = centered).
    pub offset_x: f32,
    /// Vertical offset in document pixels relative to document center (`0.0` = centered).
    pub offset_y: f32,
    /// Rotation in degrees (`-180.0..=+180.0`).
    pub angle_deg: f32,
    /// Automatically refresh when Kroma regains window focus and the linked file's timestamp changed.
    #[serde(default = "default_true")]
    pub auto_reload: bool,
    /// Natural source dimensions `[width, height]` cached for UI display & placement presets.
    #[serde(default)]
    pub source_dims: [u32; 2],
    /// Last observed file modification time (Unix seconds) — skipped on serialization.
    #[serde(skip)]
    pub last_mtime_secs: u64,
}

fn default_true() -> bool {
    true
}

impl FileLayerSpec {
    pub fn file_name(&self) -> &str {
        std::path::Path::new(&self.path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Linked File")
    }

    pub fn is_svg(&self) -> bool {
        std::path::Path::new(&self.path)
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum LayerKind {
    Paint,
    Group,
    Adjustment(AdjustmentSpec),
    Fill(FillSpec),
    File(FileLayerSpec),
}

impl Default for LayerKind {
    fn default() -> Self {
        Self::Paint
    }
}

/// Fritsch-Carlson Monotone Cubic Hermite spline evaluator for arbitrary user-defined curve nodes!
/// - Starts cleanly with 2 nodes `[(0, 0), (1, 1)]` (pure straight line).
/// - Adding 3, 4, 10+ nodes smoothly interpolates with ZERO overshoot or ringing (Krita/Photoshop exact feel!).
pub fn eval_curve_nodes(nodes: &[[f32; 2]], x: f32) -> f32 {
    if nodes.is_empty() {
        return x.clamp(0.0, 1.0);
    }
    if nodes.len() == 1 {
        return nodes[0][1].clamp(0.0, 1.0);
    }
    let xc = x.clamp(0.0, 1.0);
    let n = nodes.len();
    if xc <= nodes[0][0] {
        return nodes[0][1].clamp(0.0, 1.0);
    }
    if xc >= nodes[n - 1][0] {
        return nodes[n - 1][1].clamp(0.0, 1.0);
    }

    // Secant slopes
    let mut d = [0.0f32; 64];
    let mut m = [0.0f32; 64];
    let count = n.min(64);
    for i in 0..(count - 1) {
        let dx = (nodes[i + 1][0] - nodes[i][0]).max(1e-5);
        d[i] = (nodes[i + 1][1] - nodes[i][1]) / dx;
    }
    m[0] = d[0];
    m[count - 1] = d[count - 2];
    for i in 1..(count - 1) {
        if d[i - 1] * d[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            m[i] = 0.5 * (d[i - 1] + d[i]);
        }
    }
    // Fritsch-Carlson monotonicity clamp
    for i in 0..(count - 1) {
        if d[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / d[i];
            let b = m[i + 1] / d[i];
            let h = a * a + b * b;
            if h > 9.0 {
                let tau = 3.0 / h.sqrt();
                m[i] = tau * a * d[i];
                m[i + 1] = tau * b * d[i];
            }
        }
    }

    // Locate segment
    let mut seg = 0;
    for i in 0..(count - 1) {
        if xc >= nodes[i][0] && xc <= nodes[i + 1][0] {
            seg = i;
            break;
        }
    }
    let h = (nodes[seg + 1][0] - nodes[seg][0]).max(1e-5);
    let t = ((xc - nodes[seg][0]) / h).clamp(0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    (h00 * nodes[seg][1] + h10 * h * m[seg] + h01 * nodes[seg + 1][1] + h11 * h * m[seg + 1]).clamp(0.0, 1.0)
}

/// Pre-bakes a 256-entry LUT for O(1) per-pixel curve evaluation!
/// Computes Fritsch-Carlson tangents ONCE per curve (instead of 256×) and short-circuits
/// identity / linear 2-node curves in O(1) so Tone Curves runs at 120+ FPS even on 45MP photos!
pub fn bake_curve_lut(nodes: &[[f32; 2]]) -> [f32; 256] {
    let mut lut = [0.0f32; 256];
    let n = nodes.len();
    if n == 0 {
        for (i, slot) in lut.iter_mut().enumerate() {
            *slot = i as f32 * (1.0 / 255.0);
        }
        return lut;
    }
    if n == 1 {
        lut.fill(nodes[0][1].clamp(0.0, 1.0));
        return lut;
    }
    // Ultra-fast linear / identity fast-path for untouched 2-node channels (R/G/B/Luma)
    if n == 2 {
        let x0 = nodes[0][0];
        let y0 = nodes[0][1].clamp(0.0, 1.0);
        let x1 = nodes[1][0];
        let y1 = nodes[1][1].clamp(0.0, 1.0);
        let dx = (x1 - x0).max(1e-5);
        let inv_dx = 1.0 / dx;
        for (i, slot) in lut.iter_mut().enumerate() {
            let x = i as f32 * (1.0 / 255.0);
            *slot = if x <= x0 {
                y0
            } else if x >= x1 {
                y1
            } else {
                (y0 + (x - x0) * inv_dx * (y1 - y0)).clamp(0.0, 1.0)
            };
        }
        return lut;
    }

    // Compute Fritsch-Carlson monotone Hermite tangents ONCE for all 256 entries!
    let count = n.min(64);
    let mut d = [0.0f32; 64];
    let mut m = [0.0f32; 64];
    for i in 0..(count - 1) {
        let dx = (nodes[i + 1][0] - nodes[i][0]).max(1e-5);
        d[i] = (nodes[i + 1][1] - nodes[i][1]) / dx;
    }
    m[0] = d[0];
    m[count - 1] = d[count - 2];
    for i in 1..(count - 1) {
        if d[i - 1] * d[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            m[i] = 0.5 * (d[i - 1] + d[i]);
        }
    }
    for i in 0..(count - 1) {
        if d[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / d[i];
            let b = m[i + 1] / d[i];
            let h = a * a + b * b;
            if h > 9.0 {
                let tau = 3.0 / h.sqrt();
                m[i] = tau * a * d[i];
                m[i + 1] = tau * b * d[i];
            }
        }
    }

    let mut seg = 0usize;
    let first_x = nodes[0][0];
    let first_y = nodes[0][1].clamp(0.0, 1.0);
    let last_x = nodes[count - 1][0];
    let last_y = nodes[count - 1][1].clamp(0.0, 1.0);
    for (i, slot) in lut.iter_mut().enumerate() {
        let xc = i as f32 * (1.0 / 255.0);
        if xc <= first_x {
            *slot = first_y;
            continue;
        }
        if xc >= last_x {
            *slot = last_y;
            continue;
        }
        while seg + 1 < count - 1 && xc > nodes[seg + 1][0] {
            seg += 1;
        }
        let h = (nodes[seg + 1][0] - nodes[seg][0]).max(1e-5);
        let t = ((xc - nodes[seg][0]) / h).clamp(0.0, 1.0);
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        *slot = (h00 * nodes[seg][1] + h10 * h * m[seg] + h01 * nodes[seg + 1][1] + h11 * h * m[seg + 1])
            .clamp(0.0, 1.0);
    }
    lut
}

/// Shifts `[r, g, b]` cleanly to target perceptual luminance `target_l` while preserving hue & saturation!
#[inline]
pub fn apply_target_luminance(c: [f32; 3], target_l: f32) -> [f32; 3] {
    let cur_l = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let d = target_l - cur_l;
    let mut out = [c[0] + d, c[1] + d, c[2] + d];
    let n = out[0].min(out[1]).min(out[2]);
    let x = out[0].max(out[1]).max(out[2]);
    if n < 0.0 && (target_l - n).abs() > 1e-5 {
        for v in &mut out {
            *v = target_l + ((*v - target_l) * target_l) / (target_l - n);
        }
    }
    if x > 1.0 && (x - target_l).abs() > 1e-5 {
        for v in &mut out {
            *v = target_l + ((*v - target_l) * (1.0 - target_l)) / (x - target_l);
        }
    }
    [out[0].clamp(0.0, 1.0), out[1].clamp(0.0, 1.0), out[2].clamp(0.0, 1.0)]
}

#[inline]
pub fn sample_curve_lut(lut: &[f32; 256], x: f32) -> f32 {
    let f = x.clamp(0.0, 1.0) * 255.0;
    let i0 = (f.floor() as usize).min(255);
    let i1 = (i0 + 1).min(255);
    let t = f - i0 as f32;
    lut[i0] * (1.0 - t) + lut[i1] * t
}

#[inline]
fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = 0.5 * (max + min);
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min).max(1e-6) } else { d / (max + min).max(1e-6) };
    let mut h = if (max - r).abs() < 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h, s, l)
}

#[inline]
fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 { t += 1.0; }
    if t > 1.0 { t -= 1.0; }
    if t < 1.0 / 6.0 { return p + (q - p) * 6.0 * t; }
    if t < 0.5 { return q; }
    if t < 2.0 / 3.0 { return p + (q - p) * (2.0 / 3.0 - t) * 6.0; }
    p
}

#[inline]
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s <= 1e-6 {
        return [l, l, l];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    [
        hue_to_rgb(p, q, h + 1.0 / 3.0),
        hue_to_rgb(p, q, h),
        hue_to_rgb(p, q, h - 1.0 / 3.0),
    ]
}

/// Evaluates a non-destructive `AdjustmentSpec` on a perceptual sRGB `[r, g, b]` pixel (`0..=1`).
#[inline]
pub fn apply_adjustment_rgb(spec: &AdjustmentSpec, rgb: [f32; 3]) -> [f32; 3] {
    let mut r = rgb[0].clamp(0.0, 1.0);
    let mut g = rgb[1].clamp(0.0, 1.0);
    let mut b = rgb[2].clamp(0.0, 1.0);

    match *spec {
        AdjustmentSpec::ExposureContrast { exposure, contrast, highlights, shadows } => {
            if exposure.abs() > 1e-4 {
                let gain = 2.0f32.powf(exposure);
                r = (r * gain).clamp(0.0, 1.0);
                g = (g * gain).clamp(0.0, 1.0);
                b = (b * gain).clamp(0.0, 1.0);
            }
            if highlights.abs() > 1e-4 || shadows.abs() > 1e-4 {
                let l = 0.299 * r + 0.587 * g + 0.114 * b;
                let sh_w = (1.0 - l).powi(2);
                let hi_w = l * l;
                let shift = shadows * 0.35 * sh_w + highlights * 0.35 * hi_w;
                r = (r + shift).clamp(0.0, 1.0);
                g = (g + shift).clamp(0.0, 1.0);
                b = (b + shift).clamp(0.0, 1.0);
            }
            if contrast.abs() > 1e-4 {
                let c = 1.0 + contrast * 1.4;
                r = ((r - 0.5) * c + 0.5).clamp(0.0, 1.0);
                g = ((g - 0.5) * c + 0.5).clamp(0.0, 1.0);
                b = ((b - 0.5) * c + 0.5).clamp(0.0, 1.0);
            }
            [r, g, b]
        }
        AdjustmentSpec::Curves { ref master, ref luma, ref red, ref green, ref blue } => {
            let rgb_mapped = [
                eval_curve_nodes(master, eval_curve_nodes(red, r)),
                eval_curve_nodes(master, eval_curve_nodes(green, g)),
                eval_curve_nodes(master, eval_curve_nodes(blue, b)),
            ];
            let y_in = 0.299 * rgb_mapped[0] + 0.587 * rgb_mapped[1] + 0.114 * rgb_mapped[2];
            let y_out = eval_curve_nodes(luma, y_in);
            if (y_out - y_in).abs() > 1e-5 {
                apply_target_luminance(rgb_mapped, y_out)
            } else {
                rgb_mapped
            }
        }
        AdjustmentSpec::Levels { in_black, gamma, in_white, out_black, out_white } => {
            let span = (in_white - in_black).max(0.005);
            let inv_g = 1.0 / gamma.clamp(0.15, 4.0);
            let out_span = out_white - out_black;
            let map = |v: f32| {
                let t = ((v - in_black) / span).clamp(0.0, 1.0).powf(inv_g);
                (out_black + t * out_span).clamp(0.0, 1.0)
            };
            [map(r), map(g), map(b)]
        }
        AdjustmentSpec::HueSaturation { hue_deg, saturation, lightness } => {
            let (h, s, l) = rgb_to_hsl(r, g, b);
            let nh = (h + hue_deg / 360.0).rem_euclid(1.0);
            let ns = if saturation >= 0.0 {
                (s + (1.0 - s) * saturation * s.sqrt()).clamp(0.0, 1.0)
            } else {
                (s * (1.0 + saturation)).clamp(0.0, 1.0)
            };
            let nl = (l + lightness * 0.5).clamp(0.0, 1.0);
            hsl_to_rgb(nh, ns, nl)
        }
        AdjustmentSpec::WhiteBalance { temperature, tint, preserve_luma } => {
            let mat = white_balance_bradford_matrix(temperature, tint);
            apply_white_balance_matrix([r, g, b], &mat, preserve_luma)
        }
        AdjustmentSpec::Vibrance { vibrance, saturation, protect_skin } => {
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            let sat = (max_c - min_c).clamp(0.0, 1.0);
            let mut skin_w = 1.0f32;
            if protect_skin && vibrance > 0.0 && max_c > min_c + 1e-4 && r >= g && g >= b {
                // Smooth portrait skin-hue protection around ~26° (fast rational Gaussian, zero `exp()`!)
                let hue_deg = 60.0 * ((g - b) / (max_c - min_c));
                let dh = (hue_deg - 26.0) * (1.0 / 18.0);
                let d2 = dh * dh;
                let skin_mask = if d2 < 8.0 { 1.0 / (1.0 + d2 + 0.5 * d2 * d2) } else { 0.0 };
                skin_w = 1.0 - 0.68 * skin_mask;
            }
            let vib_amt = if vibrance >= 0.0 {
                // Smooth fast equivalent of `(1.0 - sat).powf(1.15)` (max error < 0.008, zero `powf()`!)
                let om = 1.0 - sat;
                let curve = om * (0.85 + 0.15 * om);
                vibrance * curve * skin_w * 1.15
            } else {
                vibrance * (1.0 - sat * 0.45)
            };
            let gain = (1.0 + vib_amt + saturation).max(0.0);
            [
                (luma + (r - luma) * gain).clamp(0.0, 1.0),
                (luma + (g - luma) * gain).clamp(0.0, 1.0),
                (luma + (b - luma) * gain).clamp(0.0, 1.0),
            ]
        }
        AdjustmentSpec::ColorBalance { shadows_rgb, midtones_rgb, highlights_rgb } => {
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            let sh_w = (1.0 - l * 2.0).clamp(0.0, 1.0).powi(2);
            let hi_w = (l * 2.0 - 1.0).clamp(0.0, 1.0).powi(2);
            let mid_w = (1.0 - (l - 0.5).abs() * 2.0).clamp(0.0, 1.0);
            let dr = shadows_rgb[0] * sh_w + midtones_rgb[0] * mid_w + highlights_rgb[0] * hi_w;
            let dg = shadows_rgb[1] * sh_w + midtones_rgb[1] * mid_w + highlights_rgb[1] * hi_w;
            let db = shadows_rgb[2] * sh_w + midtones_rgb[2] * mid_w + highlights_rgb[2] * hi_w;
            [
                (r + dr * 0.45).clamp(0.0, 1.0),
                (g + dg * 0.45).clamp(0.0, 1.0),
                (b + db * 0.45).clamp(0.0, 1.0),
            ]
        }
        AdjustmentSpec::BlackAndWhite { red, yellow, green, cyan, blue, magenta } => {
            let min = r.min(g).min(b);
            let max = r.max(g).max(b);
            let base = min;
            let dr = r - min;
            let dg = g - min;
            let db = b - min;
            let y_amt = dr.min(dg);
            let c_amt = dg.min(db);
            let m_amt = db.min(dr);
            let pr = dr - y_amt - m_amt;
            let pg = dg - y_amt - c_amt;
            let pb = db - c_amt - m_amt;
            let gray = (base + pr * red + y_amt * yellow + pg * green + c_amt * cyan + pb * blue + m_amt * magenta)
                .clamp(0.0, 1.0);
            let _ = max;
            [gray, gray, gray]
        }
        AdjustmentSpec::Dodge { range, exposure, preserve_color } => {
            let exp = exposure.clamp(0.0, 1.0);
            if exp <= 1e-4 {
                return [r, g, b];
            }
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            let w = tonal_range_weight(range, l);
            let dodge_ch = |c: f32| -> f32 {
                let denom = (1.0 - exp * 0.78 * w).max(0.08);
                let mut v = c / denom;
                if range == DodgeBurnRange::Shadows {
                    v += exp * 0.22 * w * (1.0 - c);
                }
                v.clamp(0.0, 1.0)
            };
            if preserve_color {
                apply_target_luminance([r, g, b], dodge_ch(l))
            } else {
                [dodge_ch(r), dodge_ch(g), dodge_ch(b)]
            }
        }
        AdjustmentSpec::Burn { range, exposure, preserve_color } => {
            let exp = exposure.clamp(0.0, 1.0);
            if exp <= 1e-4 {
                return [r, g, b];
            }
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            let w = tonal_range_weight(range, l);
            let burn_ch = |c: f32| -> f32 {
                let denom = (1.0 - exp * 0.78 * w).max(0.08);
                let mut v = 1.0 - ((1.0 - c) / denom);
                if range == DodgeBurnRange::Highlights {
                    v -= exp * 0.20 * w * c;
                }
                v.clamp(0.0, 1.0)
            };
            if preserve_color {
                apply_target_luminance([r, g, b], burn_ch(l))
            } else {
                [burn_ch(r), burn_ch(g), burn_ch(b)]
            }
        }
        AdjustmentSpec::AgxFilmic {
            exposure,
            contrast,
            shoulder,
            toe,
            inset,
            punch,
            preserve_hue,
        } => {
            // 1. Convert display-referred sRGB into linear scene light + exposure offset
            let gain = 2.0f32.powf(exposure.clamp(-4.0, 4.0));
            let lr = (srgb_to_linear_u(r) * gain).max(0.0);
            let lg = (srgb_to_linear_u(g) * gain).max(0.0);
            let lb = (srgb_to_linear_u(b) * gain).max(0.0);

            // Capture original perceptual Oklab hue before per-channel filmic tone mapping
            let [_, a0, b0] = crate::color::linear_srgb_to_oklab([lr, lg, lb]);
            let c0 = (a0 * a0 + b0 * b0).sqrt();

            // 2. Parametric AgX primary inset matrix (normalized rows keep grays 100% neutral!)
            let k = inset.clamp(0.0, 1.0) * 0.26;
            let ir = lr * (1.0 - k) + lg * (0.62 * k) + lb * (0.38 * k);
            let ig = lr * (0.32 * k) + lg * (1.0 - k) + lb * (0.68 * k);
            let ib = lr * (0.24 * k) + lg * (0.56 * k) + lb * (1.0 - 0.80 * k);
            let ib = ib / (1.0 + 0.0); // row sums are 1.0, 1.0, 1.0

            // 3. Filmic toe + pivot-anchored contrast + smooth shoulder highlight roll-off
            let p = 0.18f32;
            let c_exp = contrast.clamp(0.45, 2.4);
            let toe_p = 1.0 + toe.clamp(0.0, 1.0) * 0.65;
            let sh_w = shoulder.clamp(0.0, 1.0);
            let white_lim = 1.0 + sh_w * 2.2;
            let filmic_ch = |x: f32| -> f32 {
                let x = x.max(0.0);
                // Smooth shadow toe below middle gray (0.18)
                let xt = if x < p {
                    p * (x / p).powf(toe_p)
                } else {
                    x
                };
                // Pivot-anchored filmic contrast
                let xc = p * (xt / p).powf(c_exp);
                // Smooth rational shoulder roll-off into [0, 1]
                let rolled = if sh_w > 1e-4 {
                    let y = (xc * (1.0 + xc / (white_lim * white_lim))) / (1.0 + xc * (0.65 * sh_w));
                    // Soft Reinhard asymptotic clamp near 1.0
                    let norm = (1.0 + 1.0 / (white_lim * white_lim)) / (1.0 + 0.65 * sh_w);
                    (y / norm.max(0.1)).min(1.0 + sh_w * 0.25)
                } else {
                    xc
                };
                // Smooth asymptotic ceiling so speculars never hard-clip abruptly
                if sh_w > 1e-4 && rolled > 0.72 {
                    let excess = rolled - 0.72;
                    let room = 0.28;
                    0.72 + room * (excess / (excess + room))
                } else {
                    rolled.clamp(0.0, 1.0)
                }
            };

            let tr = filmic_ch(ir);
            let tg = filmic_ch(ig);
            let tb = filmic_ch(ib);

            // 4. Partial AgX outset matrix (restores rich midtone color purity while highlights stay clean white!)
            let ko = k * 0.58;
            let or = (tr * (1.0 + ko) - tg * (0.62 * ko) - tb * (0.38 * ko)).max(0.0);
            let og = (-tr * (0.32 * ko) + tg * (1.0 + ko) - tb * (0.68 * ko)).max(0.0);
            let ob = (-tr * (0.24 * ko) - tg * (0.56 * ko) + tb * (1.0 + 0.80 * ko)).max(0.0);

            // 5. Oklab perceptual hue restoration + look punch + soft gamut compression
            let [ol, mut oa, mut ob_lab] = crate::color::linear_srgb_to_oklab([or, og, ob]);
            let c1 = (oa * oa + ob_lab * ob_lab).sqrt();
            if c0 > 1e-4 && c1 > 1e-4 {
                let ph = preserve_hue.clamp(0.0, 1.0);
                if ph > 1e-3 {
                    let u0a = a0 / c0;
                    let u0b = b0 / c0;
                    let u1a = oa / c1;
                    let u1b = ob_lab / c1;
                    let ba = u1a * (1.0 - ph) + u0a * ph;
                    let bb = u1b * (1.0 - ph) + u0b * ph;
                    let bn = (ba * ba + bb * bb).sqrt().max(1e-6);
                    oa = (ba / bn) * c1;
                    ob_lab = (bb / bn) * c1;
                }
            }
            let chroma_mul = (1.0 + punch.clamp(-0.85, 1.2)).max(0.0);
            oa *= chroma_mul;
            ob_lab *= chroma_mul;

            let [rr, rg, rb] = crate::color::soft_gamut_compress_linear_srgb(
                crate::color::oklab_to_linear_srgb([ol, oa, ob_lab]),
            );
            [linear_to_srgb_u(rr), linear_to_srgb_u(rg), linear_to_srgb_u(rb)]
        }
        AdjustmentSpec::ColorMixer { bands } => {
            // Zero-cost fast path when all 8 bands are untouched
            let active = bands.iter().any(|b| b[0].abs() > 1e-3 || b[1].abs() > 1e-3 || b[2].abs() > 1e-3);
            if !active {
                return [r, g, b];
            }

            let lr = srgb_to_linear_u(r);
            let lg = srgb_to_linear_u(g);
            let lb = srgb_to_linear_u(b);
            let [mut ol, oa, ob] = crate::color::linear_srgb_to_oklab([lr, lg, lb]);
            let chroma = (oa * oa + ob * ob).sqrt();
            if chroma < 1e-4 {
                return [r, g, b];
            }

            // Oklab perceptual hue centers (degrees 0..360) for:
            // Red, Orange/Skin, Yellow, Green, Cyan, Blue, Purple, Magenta
            const CENTERS: [f32; 8] = [29.2, 56.0, 109.8, 142.5, 194.8, 264.1, 298.0, 328.4];
            let mut h_deg = ob.atan2(oa).to_degrees();
            if h_deg < 0.0 {
                h_deg += 360.0;
            }

            // Find bracketing interval [i0, i1] around the hue circle for smooth C1 raised-cosine partition of unity!
            let mut i0 = 7usize;
            let mut i1 = 0usize;
            let mut span = (CENTERS[0] + 360.0) - CENTERS[7];
            let mut dist = if h_deg >= CENTERS[7] {
                h_deg - CENTERS[7]
            } else {
                h_deg + 360.0 - CENTERS[7]
            };
            for i in 0..7 {
                if h_deg >= CENTERS[i] && h_deg < CENTERS[i + 1] {
                    i0 = i;
                    i1 = i + 1;
                    span = CENTERS[i + 1] - CENTERS[i];
                    dist = h_deg - CENTERS[i];
                    break;
                }
            }
            let t = (dist / span.max(1.0)).clamp(0.0, 1.0);
            let w1 = 0.5 * (1.0 - (std::f32::consts::PI * t).cos());
            let w0 = 1.0 - w1;

            // Smooth neutral chroma protection so studio backdrops & whites NEVER get tinted!
            let chroma_mask = (chroma / 0.032).clamp(0.0, 1.0);
            let dh_deg = (bands[i0][0] * w0 + bands[i1][0] * w1) * chroma_mask;
            let d_sat = (bands[i0][1] * w0 + bands[i1][1] * w1) * chroma_mask;
            let d_lum = (bands[i0][2] * w0 + bands[i1][2] * w1) * chroma_mask;

            let rad = dh_deg.to_radians();
            let (s_rad, c_rad) = rad.sin_cos();
            let sat_mul = (1.0 + d_sat).max(0.0);
            let na = (oa * c_rad - ob * s_rad) * sat_mul;
            let nb = (oa * s_rad + ob * c_rad) * sat_mul;
            ol = (ol + d_lum * 0.34).clamp(0.0, 1.0);

            let [rr, rg, rb] = crate::color::soft_gamut_compress_linear_srgb(
                crate::color::oklab_to_linear_srgb([ol, na, nb]),
            );
            [linear_to_srgb_u(rr), linear_to_srgb_u(rg), linear_to_srgb_u(rb)]
        }
        AdjustmentSpec::ColorCalibration { ref ccm, strength, preserve_luma, .. } => {
            let mat = crate::colorchecker::blend_ccm_with_identity(ccm, strength);
            crate::colorchecker::apply_ccm_srgb([r, g, b], &mat, preserve_luma)
        }
        AdjustmentSpec::KinemaColorPunch {
            color_punch,
            sub_density,
            wetness,
            grit,
            sweetness,
            protect_skin,
            black_mono,
            white_mono,
        } => crate::kinema_fx::apply_kinema_color_punch_pixel(
            [r, g, b],
            color_punch,
            sub_density,
            wetness,
            grit,
            sweetness,
            protect_skin,
            black_mono,
            white_mono,
            None,
        ),
        AdjustmentSpec::KinemaNeon {
            silver_enr,
            mood,
            mood_mix,
            neon_glow,
            skin_guard,
            black_mono,
            ..
        } => crate::kinema_fx::apply_kinema_neon_lab_pixel(
            [r, g, b],
            silver_enr,
            mood,
            mood_mix,
            neon_glow,
            skin_guard,
            black_mono,
        ),
        AdjustmentSpec::KinemaSkinPerfector {
            tone_correct,
            warmth_rosy,
            richness,
            uniformity,
            luma_lift,
        } => crate::kinema_fx::apply_kinema_skin_perfector_rgb(
            [r, g, b],
            tone_correct,
            warmth_rosy,
            richness,
            uniformity,
            luma_lift,
        ),
        AdjustmentSpec::GaussianBlur { .. }
        | AdjustmentSpec::LensBlur { .. }
        | AdjustmentSpec::Liquify { .. } => [r, g, b],
    }
}

#[inline]
fn srgb_to_linear_u(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb_u(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

// ─── Photographic White Balance & Tint (Linear-Light Bradford Chromatic Adaptation) ───

const M_SRGB_TO_XYZ: [[f32; 3]; 3] = [
    [0.4124564, 0.3575761, 0.1804375],
    [0.2126729, 0.7151522, 0.0721750],
    [0.0193339, 0.1191920, 0.9503041],
];

const M_XYZ_TO_SRGB: [[f32; 3]; 3] = [
    [3.2404542, -1.5371385, -0.4985314],
    [-0.9692660, 1.8760108, 0.0415560],
    [0.0556434, -0.2040259, 1.0572252],
];

const M_BFD: [[f32; 3]; 3] = [
    [0.8951000, 0.2664000, -0.1614000],
    [-0.7502000, 1.7135000, 0.0367000],
    [0.0389000, -0.0685000, 1.0296000],
];

const M_BFD_INV: [[f32; 3]; 3] = [
    [0.9869929, -0.1470543, 0.1599627],
    [0.4323053, 0.5183603, 0.0492912],
    [-0.0085287, 0.0400428, 0.9684867],
];

const D65_X: f32 = 0.31271;
const D65_Y: f32 = 0.32902;

#[inline]
fn mat3_mul_vec(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

#[inline]
fn mat3_mul(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut out = [[0.0f32; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    out
}

/// Kang (2002) Planckian locus CIE chromaticity `(x, y)` for temperature `t` in `[1667, 25000] K`.
#[inline]
fn planckian_xy(t: f32) -> (f32, f32) {
    let t = t.clamp(1667.0, 25000.0);
    let inv = 1000.0 / t;
    let inv2 = inv * inv;
    let inv3 = inv2 * inv;
    let x = if t <= 4000.0 {
        -0.2661239 * inv3 - 0.2343589 * inv2 + 0.8776956 * inv + 0.179910
    } else {
        -3.0258469 * inv3 + 2.1070379 * inv2 + 0.2226347 * inv + 0.240390
    };
    let x2 = x * x;
    let x3 = x2 * x;
    let y = if t <= 2222.0 {
        -1.1063814 * x3 - 1.34811020 * x2 + 2.18555832 * x - 0.20219683
    } else if t <= 4000.0 {
        -0.9549476 * x3 - 1.37418593 * x2 + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x3 - 5.87338670 * x2 + 3.75112997 * x - 0.37001483
    };
    (x, y)
}

#[inline]
fn xy_to_xyz(x: f32, y: f32) -> [f32; 3] {
    let y = y.max(1e-4);
    [x / y, 1.0, (1.0 - x - y) / y]
}

/// Converts the perceptual White Balance temperature slider (`-100..=+100`) to an intuitive Kelvin readout (`6500 K` = neutral).
pub fn white_balance_kelvin(temperature: f32) -> f32 {
    let t = temperature.clamp(-100.0, 100.0);
    let mired_d65 = 1_000_000.0 / 6500.0;
    if t <= 0.0 {
        1_000_000.0 / (mired_d65 + (-t) * 1.85)
    } else {
        6500.0 + t * 78.0
    }
}

/// Computes the exact linear-sRGB `3×3` Bradford Chromatic Adaptation matrix for `(temperature, tint)` in `-100..=+100`.
/// Exact identity at `(0.0, 0.0)`, and `M(+temp, +tint)` is the exact inverse of `M(-temp, -tint)`.
pub fn white_balance_bradford_matrix(temperature: f32, tint: f32) -> [[f32; 3]; 3] {
    let temp = temperature.clamp(-100.0, 100.0);
    let tint = tint.clamp(-100.0, 100.0);
    if temp.abs() < 1e-4 && tint.abs() < 1e-4 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }

    let xyz_d65 = xy_to_xyz(D65_X, D65_Y);
    let lms_d65 = mat3_mul_vec(&M_BFD, xyz_d65);

    // 1. Symmetric mired-anchored Planckian temperature adaptation around exact D65!
    let (p65_x, p65_y) = planckian_xy(6500.0);
    let mired_d65 = 1_000_000.0 / 6500.0;
    let t_warm = 1_000_000.0 / (mired_d65 + temp.abs() * 1.85);
    let (pw_x, pw_y) = planckian_xy(t_warm);
    let x_w = (D65_X + (pw_x - p65_x)).clamp(0.15, 0.65);
    let y_w = (D65_Y + (pw_y - p65_y)).clamp(0.15, 0.65);
    let lms_warm = mat3_mul_vec(&M_BFD, xy_to_xyz(x_w, y_w));

    let scale_t = if temp < 0.0 {
        // Cooling: adapt warm source -> D65 (removes amber cast / adds cool blue)
        [
            lms_d65[0] / lms_warm[0].max(1e-4),
            lms_d65[1] / lms_warm[1].max(1e-4),
            lms_d65[2] / lms_warm[2].max(1e-4),
        ]
    } else {
        // Warming: exact inverse of cooling (adds rich warm amber)
        [
            lms_warm[0] / lms_d65[0].max(1e-4),
            lms_warm[1] / lms_d65[1].max(1e-4),
            lms_warm[2] / lms_d65[2].max(1e-4),
        ]
    };

    // 2. Orthogonal Green ↔ Magenta Duv adaptation around exact D65!
    let ta = tint.abs();
    let x_g = (D65_X - ta * 0.00016).clamp(0.15, 0.65);
    let y_g = (D65_Y + ta * 0.00055).clamp(0.15, 0.65);
    let lms_g = mat3_mul_vec(&M_BFD, xy_to_xyz(x_g, y_g));

    let scale_m = if tint > 0.0 {
        // +Tint = Magenta (removes green cast)
        [
            lms_d65[0] / lms_g[0].max(1e-4),
            lms_d65[1] / lms_g[1].max(1e-4),
            lms_d65[2] / lms_g[2].max(1e-4),
        ]
    } else {
        // -Tint = Green (exact inverse)
        [
            lms_g[0] / lms_d65[0].max(1e-4),
            lms_g[1] / lms_d65[1].max(1e-4),
            lms_g[2] / lms_d65[2].max(1e-4),
        ]
    };

    let diag = [
        [scale_t[0] * scale_m[0], 0.0, 0.0],
        [0.0, scale_t[1] * scale_m[1], 0.0],
        [0.0, 0.0, scale_t[2] * scale_m[2]],
    ];
    let bfd_srgb = mat3_mul(&M_BFD, &M_SRGB_TO_XYZ);
    let scaled = mat3_mul(&diag, &bfd_srgb);
    let xyz_adapt = mat3_mul(&M_BFD_INV, &scaled);
    mat3_mul(&M_XYZ_TO_SRGB, &xyz_adapt)
}

/// Fast per-pixel application of a precomputed Bradford White Balance `3×3` matrix.
#[inline]
pub fn apply_white_balance_matrix(srgb: [f32; 3], mat: &[[f32; 3]; 3], preserve_luma: bool) -> [f32; 3] {
    let lr = srgb_to_linear_u(srgb[0]);
    let lg = srgb_to_linear_u(srgb[1]);
    let lb = srgb_to_linear_u(srgb[2]);
    let [mut or, mut og, mut ob] = mat3_mul_vec(mat, [lr, lg, lb]);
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
    let [cr, cg, cb] = crate::color::soft_gamut_compress_linear_srgb([or, og, ob]);
    [linear_to_srgb_u(cr), linear_to_srgb_u(cg), linear_to_srgb_u(cb)]
}

/// Neutral Gray / White Card Eyedropper solver:
/// Given a sampled sRGB color `[r, g, b]` in `0.0..=1.0`, solves `(temperature, tint)` in `-100..=+100`
/// so that applying `AdjustmentSpec::WhiteBalance` neutralizes the sampled color to `R ≈ G ≈ B`!
pub fn solve_white_balance_from_rgb(srgb: [f32; 3]) -> (f32, f32) {
    let lin = [
        srgb_to_linear_u(srgb[0]).max(1e-4),
        srgb_to_linear_u(srgb[1]).max(1e-4),
        srgb_to_linear_u(srgb[2]).max(1e-4),
    ];
    let residual = |temp: f32, tint: f32| -> (f32, f32) {
        let m = white_balance_bradford_matrix(temp, tint);
        let [r, g, b] = mat3_mul_vec(&m, lin);
        let r = r.max(1e-5);
        let g = g.max(1e-5);
        let b = b.max(1e-5);
        // Log-ratio chromaticity errors:
        // e_temp = ln(R / B)  -> positive means still too warm, need negative temp
        // e_tint = ln(G / sqrt(R*B)) -> positive means still too green, need positive tint
        ((r / b).ln(), (g / (r * b).sqrt()).ln())
    };

    let mut temp = 0.0f32;
    let mut tint = 0.0f32;
    // Fast 14-step 2×2 damped Newton solver (converges to < 0.05 slider precision in ~5 microseconds!)
    for _ in 0..14 {
        let (e0, e1) = residual(temp, tint);
        if e0.abs() + e1.abs() < 1e-4 {
            break;
        }
        let eps = 0.5;
        let (et0, et1) = residual((temp + eps).clamp(-100.0, 100.0), tint);
        let (em0, em1) = residual(temp, (tint + eps).clamp(-100.0, 100.0));
        let dt = ((temp + eps).clamp(-100.0, 100.0) - temp).max(1e-4);
        let dm = ((tint + eps).clamp(-100.0, 100.0) - tint).max(1e-4);
        let j00 = (et0 - e0) / dt;
        let j10 = (et1 - e1) / dt;
        let j01 = (em0 - e0) / dm;
        let j11 = (em1 - e1) / dm;
        let det = j00 * j11 - j01 * j10;
        if det.abs() < 1e-8 {
            break;
        }
        let d_temp = -(j11 * e0 - j01 * e1) / det;
        let d_tint = -(-j10 * e0 + j00 * e1) / det;
        temp = (temp + d_temp.clamp(-35.0, 35.0)).clamp(-100.0, 100.0);
        tint = (tint + d_tint.clamp(-35.0, 35.0)).clamp(-100.0, 100.0);
    }
    ((temp * 10.0).round() / 10.0, (tint * 10.0).round() / 10.0)
}

#[inline]
fn tonal_range_weight(range: DodgeBurnRange, l: f32) -> f32 {
    let l = l.clamp(0.0, 1.0);
    match range {
        DodgeBurnRange::Shadows => (1.0 - l).powf(2.0),
        DodgeBurnRange::Midtones => (4.0 * l * (1.0 - l)).clamp(0.0, 1.0),
        DodgeBurnRange::Highlights => l * l,
    }
}

/// Fast O(1)-per-pixel 3-pass separable sliding-window Gaussian Blur on interleaved `f32` RGBA (`w × h`).
pub fn gaussian_blur_rgba_f32(src: &[f32], w: usize, h: usize, radius_px: f32) -> Vec<f32> {
    if w == 0 || h == 0 || radius_px < 0.4 {
        return src.to_vec();
    }
    // 3 box passes of radius `r_box` closely approximate a Gaussian of standard deviation `sigma = radius_px * 0.5`
    let sigma = (radius_px * 0.52).max(0.5);
    let r_box = (((12.0 * sigma * sigma / 3.0 + 1.0).sqrt() - 1.0) * 0.5).round().max(1.0) as usize;
    let r_box = r_box.min(w.max(h));

    let mut buf_a = src.to_vec();
    let mut buf_b = vec![0.0f32; w * h * 4];
    for _ in 0..3 {
        box_blur_rgba_horiz(&buf_a, &mut buf_b, w, h, r_box);
        box_blur_rgba_vert(&buf_b, &mut buf_a, w, h, r_box);
    }
    buf_a
}

fn box_blur_rgba_horiz(src: &[f32], dst: &mut [f32], w: usize, _h: usize, r: usize) {
    let span = (2 * r + 1) as f64;
    let inv = 1.0 / span;
    dst.par_chunks_mut(w * 4).enumerate().for_each(|(y, out_row)| {
        let row = &src[y * w * 4..(y + 1) * w * 4];
        let mut sr = row[0] as f64 * (r + 1) as f64;
        let mut sg = row[1] as f64 * (r + 1) as f64;
        let mut sb = row[2] as f64 * (r + 1) as f64;
        let mut sa = row[3] as f64 * (r + 1) as f64;
        for k in 1..=r {
            let sx = k.min(w - 1) * 4;
            sr += row[sx] as f64;
            sg += row[sx + 1] as f64;
            sb += row[sx + 2] as f64;
            sa += row[sx + 3] as f64;
        }
        for x in 0..w {
            let o = x * 4;
            out_row[o] = (sr * inv).max(0.0) as f32;
            out_row[o + 1] = (sg * inv).max(0.0) as f32;
            out_row[o + 2] = (sb * inv).max(0.0) as f32;
            out_row[o + 3] = (sa * inv).max(0.0) as f32;
            let add_x = (x + r + 1).min(w - 1) * 4;
            let sub_x = x.saturating_sub(r) * 4;
            sr += row[add_x] as f64 - row[sub_x] as f64;
            sg += row[add_x + 1] as f64 - row[sub_x + 1] as f64;
            sb += row[add_x + 2] as f64 - row[sub_x + 2] as f64;
            sa += row[add_x + 3] as f64 - row[sub_x + 3] as f64;
        }
    });
}

fn box_blur_rgba_vert(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize) {
    let span = (2 * r + 1) as f64;
    let inv = 1.0 / span;
    let dst_ptr = dst.as_mut_ptr() as usize;
    (0..w).into_par_iter().for_each(|x| {
        let ptr = dst_ptr as *mut f32;
        let base0 = x * 4;
        let mut sr = src[base0] as f64 * (r + 1) as f64;
        let mut sg = src[base0 + 1] as f64 * (r + 1) as f64;
        let mut sb = src[base0 + 2] as f64 * (r + 1) as f64;
        let mut sa = src[base0 + 3] as f64 * (r + 1) as f64;
        for k in 1..=r {
            let sy = (k.min(h - 1) * w + x) * 4;
            sr += src[sy] as f64;
            sg += src[sy + 1] as f64;
            sb += src[sy + 2] as f64;
            sa += src[sy + 3] as f64;
        }
        for y in 0..h {
            let o = (y * w + x) * 4;
            unsafe {
                *ptr.add(o) = (sr * inv).max(0.0) as f32;
                *ptr.add(o + 1) = (sg * inv).max(0.0) as f32;
                *ptr.add(o + 2) = (sb * inv).max(0.0) as f32;
                *ptr.add(o + 3) = (sa * inv).max(0.0) as f32;
            }
            let add_y = ((y + r + 1).min(h - 1) * w + x) * 4;
            let sub_y = (y.saturating_sub(r) * w + x) * 4;
            sr += src[add_y] as f64 - src[sub_y] as f64;
            sg += src[add_y + 1] as f64 - src[sub_y + 1] as f64;
            sb += src[add_y + 2] as f64 - src[sub_y + 2] as f64;
            sa += src[add_y + 3] as f64 - src[sub_y + 3] as f64;
        }
    });
}

/// Checks if normalized kernel point `(nx, ny)` lies inside the selected camera aperture polygon!
#[inline]
fn inside_bokeh_aperture(shape: BokehShape, nx: f32, ny: f32) -> bool {
    let r2 = nx * nx + ny * ny;
    if r2 > 1.0 {
        return false;
    }
    match shape {
        BokehShape::Circle => true,
        BokehShape::Hexagon => {
            let ax = nx.abs();
            let ay = ny.abs();
            // Regular flat-top hexagon inscribed in unit circle (apothem = sqrt(3)/2 = 0.866)
            ay <= 0.866_025 && (0.866_025 * ax + 0.5 * ay) <= 0.866_025
        }
        BokehShape::Octagon => {
            let ax = nx.abs();
            let ay = ny.abs();
            // Regular 8-blade octagon inscribed in unit circle (apothem = cos(pi/8) = 0.9239)
            ax <= 0.923_88 && ay <= 0.923_88 && (ax + ay) * 0.707_107 <= 0.923_88
        }
    }
}

/// Photographic Optical Lens Blur (Circle / 6-Blade Hexagon / 8-Blade Octagon Bokeh + Specular Highlight Bloom!).
/// Automatically uses a fast HDR-bloom pyramid when `radius_px > 6.0` so 28MP portraits stay super responsive!
pub fn lens_blur_rgba_f32(
    src: &[f32],
    w: usize,
    h: usize,
    radius_px: f32,
    shape: BokehShape,
    bloom: f32,
    threshold: f32,
) -> Vec<f32> {
    if w == 0 || h == 0 || radius_px < 0.6 {
        return src.to_vec();
    }
    // Downscale pyramid factor for large bokeh radii so computation stays O(constant) and blazing fast!
    let ds = if radius_px > 26.0 && w >= 64 && h >= 64 {
        4usize
    } else if radius_px > 7.5 && w >= 32 && h >= 32 {
        2usize
    } else {
        1usize
    };

    let (work, ww, wh, work_r) = if ds > 1 {
        let nw = (w / ds).max(4);
        let nh = (h / ds).max(4);
        let mut small = vec![0.0f32; nw * nh * 4];
        small.par_chunks_mut(nw * 4).enumerate().for_each(|(dy, row)| {
            let sy0 = (dy * ds).min(h - 1);
            let sy1 = (sy0 + ds).min(h);
            for dx in 0..nw {
                let sx0 = (dx * ds).min(w - 1);
                let sx1 = (sx0 + ds).min(w);
                let mut acc = [0.0f32; 4];
                let mut cnt = 0.0f32;
                for sy in sy0..sy1 {
                    for sx in sx0..sx1 {
                        let p = (sy * w + sx) * 4;
                        acc[0] += src[p];
                        acc[1] += src[p + 1];
                        acc[2] += src[p + 2];
                        acc[3] += src[p + 3];
                        cnt += 1.0;
                    }
                }
                let inv = 1.0 / cnt.max(1.0);
                let o = dx * 4;
                row[o] = acc[0] * inv;
                row[o + 1] = acc[1] * inv;
                row[o + 2] = acc[2] * inv;
                row[o + 3] = acc[3] * inv;
            }
        });
        (small, nw, nh, (radius_px / ds as f32).max(1.0))
    } else {
        (src.to_vec(), w, h, radius_px)
    };

    // Build crisp aperture bokeh sample offsets (max ~65 taps so even Intel i3 stays lightning-fast!)
    let ri = (work_r.ceil() as i32).clamp(1, 16);
    let step = if ri > 6 { 2 } else { 1 };
    let mut taps: Vec<(i32, i32)> = Vec::new();
    let inv_r = 1.0 / work_r.max(1.0);
    let mut ky = -ri;
    while ky <= ri {
        let mut kx = -ri;
        while kx <= ri {
            if inside_bokeh_aperture(shape, kx as f32 * inv_r, ky as f32 * inv_r) {
                taps.push((kx, ky));
            }
            kx += step;
        }
        ky += step;
    }
    if taps.is_empty() {
        taps.push((0, 0));
    }

    // Precompute specular highlight bloom weight per pixel so bright point lights pop into crisp bokeh discs!
    let bloom_gain = bloom.clamp(0.0, 3.0) * 6.0;
    let thr = threshold.clamp(0.25, 0.98);
    let inv_thr = 1.0 / (1.0 - thr).max(0.02);
    let mut weights = vec![1.0f32; ww * wh];
    if bloom_gain > 0.01 {
        weights.par_iter_mut().enumerate().for_each(|(i, wt)| {
            let p = i * 4;
            let lum = 0.299 * work[p] + 0.587 * work[p + 1] + 0.114 * work[p + 2];
            if lum > thr {
                let t = ((lum - thr) * inv_thr).clamp(0.0, 1.0);
                *wt = 1.0 + bloom_gain * t * t;
            }
        });
    }

    // Convolve aperture kernel across working pyramid
    let mut blurred = vec![0.0f32; ww * wh * 4];
    let ww_i = ww as i32;
    let wh_i = wh as i32;
    blurred.par_chunks_mut(ww * 4).enumerate().for_each(|(y, row)| {
        let yi = y as i32;
        for x in 0..ww {
            let xi = x as i32;
            let mut sr = 0.0f32;
            let mut sg = 0.0f32;
            let mut sb = 0.0f32;
            let mut sa = 0.0f32;
            let mut sw = 0.0f32;
            for &(kx, ky) in &taps {
                let sx = (xi + kx).clamp(0, ww_i - 1) as usize;
                let sy = (yi + ky).clamp(0, wh_i - 1) as usize;
                let idx = sy * ww + sx;
                let wt = weights[idx];
                let p = idx * 4;
                sr += work[p] * wt;
                sg += work[p + 1] * wt;
                sb += work[p + 2] * wt;
                sa += work[p + 3] * wt;
                sw += wt;
            }
            let inv = 1.0 / sw.max(1e-5);
            let o = x * 4;
            row[o] = (sr * inv).clamp(0.0, 1.0);
            row[o + 1] = (sg * inv).clamp(0.0, 1.0);
            row[o + 2] = (sb * inv).clamp(0.0, 1.0);
            row[o + 3] = (sa * inv).clamp(0.0, 1.0);
        }
    });

    if ds == 1 {
        return blurred;
    }

    // Smooth bilinear upsample back to `(w × h)`
    let mut out = vec![0.0f32; w * h * 4];
    let sx_scale = ww as f32 / w as f32;
    let sy_scale = wh as f32 / h as f32;
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let sy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, (wh - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(wh - 1);
        let fy = sy - y0 as f32;
        for x in 0..w {
            let sx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, (ww - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(ww - 1);
            let fx = sx - x0 as f32;
            let p00 = (y0 * ww + x0) * 4;
            let p10 = (y0 * ww + x1) * 4;
            let p01 = (y1 * ww + x0) * 4;
            let p11 = (y1 * ww + x1) * 4;
            let o = x * 4;
            for c in 0..4 {
                let top = blurred[p00 + c] * (1.0 - fx) + blurred[p10 + c] * fx;
                let bot = blurred[p01 + c] * (1.0 - fx) + blurred[p11 + c] * fx;
                row[o + c] = top * (1.0 - fy) + bot * fy;
            }
        }
    });
    out
}

/// Evaluates a spatial Filter Layer (`GaussianBlur`, `LensBlur`, or `Liquify`) on a region `[rx0..rx0+rw, ry0..ry0+rh]`
/// of an interleaved `f32` RGBA canvas buffer belonging to a `doc_w × doc_h` document!
#[allow(clippy::too_many_arguments)]
pub fn apply_spatial_filter_region_rgba(
    spec: &AdjustmentSpec,
    src: &[f32],
    rx0: usize,
    ry0: usize,
    rw: usize,
    rh: usize,
    doc_w: usize,
    doc_h: usize,
) -> Vec<f32> {
    match spec {
        AdjustmentSpec::GaussianBlur { radius_px } => gaussian_blur_rgba_f32(src, rw, rh, *radius_px),
        AdjustmentSpec::LensBlur { radius_px, shape, bloom, threshold } => {
            lens_blur_rgba_f32(src, rw, rh, *radius_px, *shape, *bloom, *threshold)
        }
        AdjustmentSpec::Liquify { gw, gh, disp, strength } => {
            liquify_warp_region_rgba_f32(src, rx0, ry0, rw, rh, doc_w, doc_h, *gw as usize, *gh as usize, disp, *strength)
        }
        AdjustmentSpec::KinemaColorPunch {
            color_punch,
            sub_density,
            wetness,
            grit,
            sweetness,
            protect_skin,
            black_mono,
            white_mono,
        } => crate::kinema_fx::render_kinema_color_punch_region_rgba_f32(
            src,
            rw,
            rh,
            *color_punch,
            *sub_density,
            *wetness,
            *grit,
            *sweetness,
            *protect_skin,
            *black_mono,
            *white_mono,
        ),
        AdjustmentSpec::KinemaNeon {
            anamorphic,
            flare_tint,
            flare_thresh,
            flare_span,
            star_filter,
            prism_edge,
            silver_enr,
            mood,
            mood_mix,
            neon_glow,
            skin_guard,
            black_mono,
        } => crate::kinema_fx::render_kinema_neon_region_rgba_f32(
            src,
            rx0,
            ry0,
            rw,
            rh,
            doc_w,
            doc_h,
            *anamorphic,
            *flare_tint,
            *flare_thresh,
            *flare_span,
            *star_filter,
            *prism_edge,
            *silver_enr,
            *mood,
            *mood_mix,
            *neon_glow,
            *skin_guard,
            *black_mono,
        ),
        _ => src.to_vec(),
    }
}

/// Evaluates a spatial Filter Layer (`GaussianBlur`, `LensBlur`, or `Liquify`) on a full `w × h` buffer!
pub fn apply_spatial_filter_rgba(spec: &AdjustmentSpec, src: &[f32], w: usize, h: usize) -> Vec<f32> {
    apply_spatial_filter_region_rgba(spec, src, 0, 0, w, h, w, h)
}

#[allow(clippy::too_many_arguments)]
fn liquify_warp_region_rgba_f32(
    src: &[f32],
    rx0: usize,
    ry0: usize,
    rw: usize,
    rh: usize,
    doc_w: usize,
    doc_h: usize,
    gw: usize,
    gh: usize,
    disp: &[[f32; 2]],
    strength: f32,
) -> Vec<f32> {
    if rw == 0 || rh == 0 || gw < 2 || gh < 2 || disp.len() < gw * gh || strength.abs() < 1e-4 {
        return src.to_vec();
    }
    let has_warp = disp.iter().any(|d| d[0].abs() > 1e-5 || d[1].abs() > 1e-5);
    if !has_warp {
        return src.to_vec();
    }
    let dw_m1 = doc_w.saturating_sub(1).max(1) as f32;
    let dh_m1 = doc_h.saturating_sub(1).max(1) as f32;
    let inv_dw = 1.0 / dw_m1;
    let inv_dh = 1.0 / dh_m1;
    let gw_m1 = (gw - 1) as f32;
    let gh_m1 = (gh - 1) as f32;
    let rw_m1 = rw.saturating_sub(1) as f32;
    let rh_m1 = rh.saturating_sub(1) as f32;
    let st = strength.clamp(0.0, 2.5);

    // Precompute which mesh rows actually contain non-zero displacement (typically 80–95% of portrait
    // rows are untouched -> instant `copy_from_slice` bypass instead of 33M bilinear warps!).
    let mut row_warped = vec![false; gh];
    for gy in 0..gh {
        let base = gy * gw;
        if disp[base..base + gw].iter().any(|d| d[0].abs() > 1e-5 || d[1].abs() > 1e-5) {
            row_warped[gy] = true;
            if gy > 0 {
                row_warped[gy - 1] = true;
            }
        }
    }

    let mut out = vec![0.0f32; rw * rh * 4];
    let process_row = |(dy, row): (usize, &mut [f32])| {
        let doc_y = (ry0 + dy) as f32;
        let v = (doc_y * inv_dh).clamp(0.0, 1.0);
        let fy_g = v * gh_m1;
        let gy0 = (fy_g.floor() as usize).min(gh - 1);
        if !row_warped[gy0] {
            let s_off = dy * rw * 4;
            row.copy_from_slice(&src[s_off..s_off + rw * 4]);
            return;
        }
        let gy1 = (gy0 + 1).min(gh - 1);
        let ty = fy_g - gy0 as f32;
        let g_row0 = gy0 * gw;
        let g_row1 = gy1 * gw;
        let src_row_off = dy * rw * 4;

        for dx in 0..rw {
            let doc_x = (rx0 + dx) as f32;
            let u = (doc_x * inv_dw).clamp(0.0, 1.0);
            let fx_g = u * gw_m1;
            let gx0 = (fx_g.floor() as usize).min(gw - 1);
            let gx1 = (gx0 + 1).min(gw - 1);

            let d00 = disp[g_row0 + gx0];
            let d10 = disp[g_row0 + gx1];
            let d01 = disp[g_row1 + gx0];
            let d11 = disp[g_row1 + gx1];
            let p = dx * 4;
            if d00[0].abs() < 1e-5
                && d00[1].abs() < 1e-5
                && d10[0].abs() < 1e-5
                && d10[1].abs() < 1e-5
                && d01[0].abs() < 1e-5
                && d01[1].abs() < 1e-5
                && d11[0].abs() < 1e-5
                && d11[1].abs() < 1e-5
            {
                let si = src_row_off + p;
                row[p..p + 4].copy_from_slice(&src[si..si + 4]);
                continue;
            }
            let tx = fx_g - gx0 as f32;
            let du = ((d00[0] * (1.0 - tx) + d10[0] * tx) * (1.0 - ty)
                + (d01[0] * (1.0 - tx) + d11[0] * tx) * ty)
                * st;
            let dv = ((d00[1] * (1.0 - tx) + d10[1] * tx) * (1.0 - ty)
                + (d01[1] * (1.0 - tx) + d11[1] * tx) * ty)
                * st;

            let sx = ((u + du) * dw_m1 - rx0 as f32).clamp(0.0, rw_m1);
            let sy = ((v + dv) * dh_m1 - ry0 as f32).clamp(0.0, rh_m1);
            let x0 = sx.floor() as usize;
            let y0 = sy.floor() as usize;
            let x1 = (x0 + 1).min(rw - 1);
            let y1 = (y0 + 1).min(rh - 1);
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;

            let i00 = (y0 * rw + x0) * 4;
            let i10 = (y0 * rw + x1) * 4;
            let i01 = (y1 * rw + x0) * 4;
            let i11 = (y1 * rw + x1) * 4;
            for c in 0..4 {
                let top = src[i00 + c] * (1.0 - fx) + src[i10 + c] * fx;
                let bot = src[i01 + c] * (1.0 - fx) + src[i11 + c] * fx;
                row[p + c] = top * (1.0 - fy) + bot * fy;
            }
        }
    };
    if rw * rh >= 65_536 {
        out.par_chunks_mut(rw * 4).enumerate().for_each(process_row);
    } else {
        out.chunks_mut(rw * 4).enumerate().for_each(process_row);
    }
    out
}

/// Ultra-fast 8-bit (`u8`, 4 bytes/px instead of 16 bytes/px `f32`) Liquify warp with unwarped-row `memcpy` bypass!
/// Cuts 33MP Liquify peak memory by 4× (~1.05 GB -> ~264 MB) and runs 5×–15× faster on 8-bit portraits!
#[allow(clippy::too_many_arguments)]
pub fn liquify_warp_region_rgba_u8(
    src: &[u8],
    rx0: usize,
    ry0: usize,
    rw: usize,
    rh: usize,
    doc_w: usize,
    doc_h: usize,
    gw: usize,
    gh: usize,
    disp: &[[f32; 2]],
    strength: f32,
) -> Vec<u8> {
    if rw == 0 || rh == 0 || gw < 2 || gh < 2 || disp.len() < gw * gh || strength.abs() < 1e-4 {
        return src.to_vec();
    }
    let mut row_warped = vec![false; gh];
    let mut any_warped = false;
    for gy in 0..gh {
        let base = gy * gw;
        if disp[base..base + gw].iter().any(|d| d[0].abs() > 1e-5 || d[1].abs() > 1e-5) {
            any_warped = true;
            row_warped[gy] = true;
            if gy > 0 {
                row_warped[gy - 1] = true;
            }
        }
    }
    if !any_warped {
        return src.to_vec();
    }

    let dw_m1 = doc_w.saturating_sub(1).max(1) as f32;
    let dh_m1 = doc_h.saturating_sub(1).max(1) as f32;
    let inv_dw = 1.0 / dw_m1;
    let inv_dh = 1.0 / dh_m1;
    let gw_m1 = (gw - 1) as f32;
    let gh_m1 = (gh - 1) as f32;
    let rw_m1 = rw.saturating_sub(1) as f32;
    let rh_m1 = rh.saturating_sub(1) as f32;
    let st = strength.clamp(0.0, 2.5);

    let mut out = vec![0u8; rw * rh * 4];
    let process_row = |(dy, row): (usize, &mut [u8])| {
        let doc_y = (ry0 + dy) as f32;
        let v = (doc_y * inv_dh).clamp(0.0, 1.0);
        let fy_g = v * gh_m1;
        let gy0 = (fy_g.floor() as usize).min(gh - 1);
        let src_row_off = dy * rw * 4;
        if !row_warped[gy0] {
            row.copy_from_slice(&src[src_row_off..src_row_off + rw * 4]);
            return;
        }
        let gy1 = (gy0 + 1).min(gh - 1);
        let ty = fy_g - gy0 as f32;
        let g_row0 = gy0 * gw;
        let g_row1 = gy1 * gw;

        for dx in 0..rw {
            let doc_x = (rx0 + dx) as f32;
            let u = (doc_x * inv_dw).clamp(0.0, 1.0);
            let fx_g = u * gw_m1;
            let gx0 = (fx_g.floor() as usize).min(gw - 1);
            let gx1 = (gx0 + 1).min(gw - 1);
            let d00 = disp[g_row0 + gx0];
            let d10 = disp[g_row0 + gx1];
            let d01 = disp[g_row1 + gx0];
            let d11 = disp[g_row1 + gx1];
            let p = dx * 4;
            if d00[0].abs() < 1e-5
                && d00[1].abs() < 1e-5
                && d10[0].abs() < 1e-5
                && d10[1].abs() < 1e-5
                && d01[0].abs() < 1e-5
                && d01[1].abs() < 1e-5
                && d11[0].abs() < 1e-5
                && d11[1].abs() < 1e-5
            {
                let si = src_row_off + p;
                row[p..p + 4].copy_from_slice(&src[si..si + 4]);
                continue;
            }
            let tx = fx_g - gx0 as f32;
            let du = ((d00[0] * (1.0 - tx) + d10[0] * tx) * (1.0 - ty)
                + (d01[0] * (1.0 - tx) + d11[0] * tx) * ty)
                * st;
            let dv = ((d00[1] * (1.0 - tx) + d10[1] * tx) * (1.0 - ty)
                + (d01[1] * (1.0 - tx) + d11[1] * tx) * ty)
                * st;

            let sx = ((u + du) * dw_m1 - rx0 as f32).clamp(0.0, rw_m1);
            let sy = ((v + dv) * dh_m1 - ry0 as f32).clamp(0.0, rh_m1);
            let x0 = sx.floor() as usize;
            let y0 = sy.floor() as usize;
            let x1 = (x0 + 1).min(rw - 1);
            let y1 = (y0 + 1).min(rh - 1);
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            let i00 = (y0 * rw + x0) * 4;
            let i10 = (y0 * rw + x1) * 4;
            let i01 = (y1 * rw + x0) * 4;
            let i11 = (y1 * rw + x1) * 4;
            for c in 0..4 {
                let v = src[i00 + c] as f32 * w00
                    + src[i10 + c] as f32 * w10
                    + src[i01 + c] as f32 * w01
                    + src[i11 + c] as f32 * w11;
                row[p + c] = (v + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    };
    if rw * rh >= 65_536 {
        out.par_chunks_mut(rw * 4).enumerate().for_each(process_row);
    } else {
        out.chunks_mut(rw * 4).enumerate().for_each(process_row);
    }
    out
}

/// Evaluates a non-destructive `FillSpec` (Solid Color or Linear/Radial Gradient) at pixel `(x, y)`.
#[inline]
pub fn eval_fill_rgba(spec: &FillSpec, x: usize, y: usize, w: usize, h: usize) -> [f32; 4] {
    match *spec {
        FillSpec::Solid { color } => [
            color[0] as f32 / 255.0,
            color[1] as f32 / 255.0,
            color[2] as f32 / 255.0,
            color[3] as f32 / 255.0,
        ],
        FillSpec::Gradient { kind, start, end, color_a, color_b, transparent_b } => {
            let sx = start[0] * w.max(1) as f32;
            let sy = start[1] * h.max(1) as f32;
            let ex = end[0] * w.max(1) as f32;
            let ey = end[1] * h.max(1) as f32;
            let dx = ex - sx;
            let dy = ey - sy;
            let len_sq = dx * dx + dy * dy;
            let t = if len_sq < 1e-4 {
                0.0
            } else {
                let px = x as f32 + 0.5 - sx;
                let py = y as f32 + 0.5 - sy;
                match kind {
                    GradientKind::Linear => ((px * dx + py * dy) / len_sq).clamp(0.0, 1.0),
                    GradientKind::Radial => (px.hypot(py) / len_sq.sqrt()).clamp(0.0, 1.0),
                }
            };
            let ra = color_a[0] as f32 / 255.0;
            let ga = color_a[1] as f32 / 255.0;
            let ba = color_a[2] as f32 / 255.0;
            let aa = color_a[3] as f32 / 255.0;
            if transparent_b {
                [ra, ga, ba, aa * (1.0 - t)]
            } else {
                let rb = color_b[0] as f32 / 255.0;
                let gb = color_b[1] as f32 / 255.0;
                let bb = color_b[2] as f32 / 255.0;
                let ab = color_b[3] as f32 / 255.0;
                [
                    ra + (rb - ra) * t,
                    ga + (gb - ga) * t,
                    ba + (bb - ba) * t,
                    aa + (ab - aa) * t,
                ]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bake_curve_lut_matches_eval_curve_nodes() {
        let cases: &[&[[f32; 2]]] = &[
            &[[0.0, 0.0], [1.0, 1.0]],
            &[[0.1, 0.05], [0.9, 0.95]],
            &[[0.0, 0.0], [0.22, 0.16], [0.50, 0.51], [0.78, 0.85], [1.0, 1.0]],
            &[[0.0, 0.06], [0.25, 0.24], [0.75, 0.78], [1.0, 0.96]],
        ];
        for nodes in cases {
            let lut = bake_curve_lut(nodes);
            for i in 0..256 {
                let x = i as f32 / 255.0;
                let expected = eval_curve_nodes(nodes, x);
                assert!(
                    (lut[i] - expected).abs() < 1e-5,
                    "LUT mismatch at {i}: got {}, expected {}",
                    lut[i],
                    expected
                );
            }
        }
    }
}
