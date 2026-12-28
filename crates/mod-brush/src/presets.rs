//! Curated Krita-DNA Studio Photo & Portrait Brush Presets + JSON Persistence + Live S-Stroke Preview!

use std::fs;
use std::path::PathBuf;

use kroma_core::{BrushParams, BrushTipKind, Document, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::{paint_segment_with_state, StrokeRuntime};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrushCategory {
    Retouch,
    Paint,
    Smudge,
    Eraser,
    Custom,
}

impl BrushCategory {
    pub const ALL: [BrushCategory; 5] = [
        BrushCategory::Retouch,
        BrushCategory::Paint,
        BrushCategory::Smudge,
        BrushCategory::Eraser,
        BrushCategory::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Retouch => "Retouch",
            Self::Paint => "Paint",
            Self::Smudge => "Smudge",
            Self::Eraser => "Eraser",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BrushPreset {
    pub id: String,
    pub name: String,
    pub category: BrushCategory,
    pub accent: [u8; 3],
    pub params: BrushParams,
    /// Optional path to a custom `.png`/`.gbr` tip file (re-loaded automatically on startup!).
    #[serde(default)]
    pub custom_tip_path: Option<String>,
}

/// 10 Studio-Tuned Built-In Krita-DNA Photo Retouch & Painting Presets!
pub fn builtin_presets() -> Vec<BrushPreset> {
    vec![
        BrushPreset {
            id: "builtin.airbrush_soft".into(),
            name: "Airbrush Soft".into(),
            category: BrushCategory::Retouch,
            accent: [110, 200, 255],
            params: BrushParams {
                radius: 48.0,
                hardness: 0.0,
                opacity: 0.90,
                flow: 0.22,
                wash_mode: true,
                tip: BrushTipKind::SoftRound,
                spacing: 0.08,
                pressure_size: false,
                pressure_opacity: false,
                pressure_flow: true,
                pressure_flow_gamma: 1.25,
                smoothing: 0.25,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
        BrushPreset {
            id: "builtin.dodge_burn_glaze".into(),
            name: "Dodge & Burn Glaze".into(),
            category: BrushCategory::Retouch,
            accent: [255, 210, 120],
            params: BrushParams {
                radius: 64.0,
                hardness: 0.0,
                opacity: 0.80,
                flow: 0.08,
                wash_mode: true,
                tip: BrushTipKind::SoftRound,
                spacing: 0.08,
                pressure_size: false,
                pressure_opacity: false,
                pressure_flow: true,
                pressure_flow_gamma: 1.5,
                smoothing: 0.30,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
        BrushPreset {
            id: "builtin.skin_pore".into(),
            name: "Skin Pore Texture".into(),
            category: BrushCategory::Retouch,
            accent: [255, 175, 145],
            params: BrushParams {
                radius: 26.0,
                hardness: 0.25,
                opacity: 0.60,
                flow: 0.32,
                tip: BrushTipKind::TexturePore,
                spacing: 0.42,
                scatter: 0.35,
                size_jitter: 0.25,
                opacity_jitter: 0.25,
                angle_jitter: 1.0,
                pressure_size: false,
                pressure_opacity: true,
                pressure_flow: false,
                smoothing: 0.15,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
        BrushPreset {
            id: "builtin.backdrop_grain".into(),
            name: "Backdrop Chalk".into(),
            category: BrushCategory::Retouch,
            accent: [185, 200, 220],
            params: BrushParams {
                radius: 48.0,
                hardness: 0.20,
                opacity: 0.75,
                flow: 0.28,
                tip: BrushTipKind::ChalkGrain,
                spacing: 0.28,
                scatter: 0.18,
                angle_jitter: 1.0,
                pressure_size: false,
                pressure_opacity: false,
                pressure_flow: true,
                smoothing: 0.20,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
        BrushPreset {
            id: "builtin.color_smudge".into(),
            name: "Color Smudge".into(),
            category: BrushCategory::Smudge,
            accent: [130, 235, 215],
            params: BrushParams {
                radius: 38.0,
                hardness: 0.18,
                opacity: 1.0,
                flow: 0.55,
                tip: BrushTipKind::SoftRound,
                spacing: 0.15,
                smudge_rate: 0.88,
                color_rate: 0.0,
                pressure_size: false,
                pressure_opacity: false,
                pressure_flow: true,
                smoothing: 0.30,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
        BrushPreset {
            id: "builtin.wet_blender".into(),
            name: "Wet Paint Blender".into(),
            category: BrushCategory::Smudge,
            accent: [165, 215, 255],
            params: BrushParams {
                radius: 34.0,
                hardness: 0.30,
                opacity: 1.0,
                flow: 0.62,
                tip: BrushTipKind::BristleFan,
                spacing: 0.16,
                aspect_ratio: 0.65,
                follow_direction: true,
                smudge_rate: 0.68,
                color_rate: 0.28,
                pressure_size: false,
                pressure_opacity: false,
                pressure_flow: true,
                smoothing: 0.28,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
        BrushPreset {
            id: "builtin.crisp_pen".into(),
            name: "Crisp Detail Pen".into(),
            category: BrushCategory::Paint,
            accent: [120, 235, 165],
            params: BrushParams {
                radius: 14.0,
                hardness: 0.88,
                opacity: 1.0,
                flow: 0.85,
                tip: BrushTipKind::HardRound,
                spacing: 0.14,
                pressure_size: false,
                pressure_opacity: false,
                pressure_flow: false,
                smoothing: 0.35,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
        BrushPreset {
            id: "builtin.hair_strand".into(),
            name: "Hair & Lash Strand".into(),
            category: BrushCategory::Paint,
            accent: [225, 175, 255],
            params: BrushParams {
                radius: 18.0,
                hardness: 0.50,
                opacity: 0.92,
                flow: 0.68,
                tip: BrushTipKind::BristleFan,
                spacing: 0.14,
                aspect_ratio: 0.35,
                follow_direction: true,
                pressure_size: false,
                pressure_size_gamma: 1.4,
                pressure_opacity: false,
                pressure_flow: true,
                smoothing: 0.45,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
        BrushPreset {
            id: "builtin.soft_eraser".into(),
            name: "Soft Eraser".into(),
            category: BrushCategory::Eraser,
            accent: [250, 125, 145],
            params: BrushParams {
                radius: 40.0,
                hardness: 0.20,
                opacity: 1.0,
                flow: 0.45,
                tip: BrushTipKind::SoftRound,
                spacing: 0.18,
                erase_mode: true,
                pressure_size: false,
                pressure_opacity: false,
                pressure_flow: true,
                smoothing: 0.20,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
        BrushPreset {
            id: "builtin.hard_eraser".into(),
            name: "Hard Edge Eraser".into(),
            category: BrushCategory::Eraser,
            accent: [255, 100, 125],
            params: BrushParams {
                radius: 22.0,
                hardness: 0.90,
                opacity: 1.0,
                flow: 0.90,
                tip: BrushTipKind::HardRound,
                spacing: 0.15,
                erase_mode: true,
                pressure_size: false,
                pressure_opacity: false,
                pressure_flow: false,
                smoothing: 0.25,
                ..BrushParams::default()
            },
            custom_tip_path: None,
        },
    ]
}

fn user_presets_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("brushes").join("presets.json")
}

pub fn load_all_presets() -> Vec<BrushPreset> {
    let mut all = builtin_presets();
    let p = user_presets_path();
    if let Ok(text) = fs::read_to_string(&p) {
        if let Ok(mut user_list) = serde_json::from_str::<Vec<BrushPreset>>(&text) {
            for pr in &mut user_list {
                if let Some(ref tip_path) = pr.custom_tip_path {
                    if let Ok(id) = crate::tips::load_custom_tip_from_path(std::path::Path::new(tip_path)) {
                        pr.params.custom_tip_id = id;
                    }
                }
            }
            all.extend(user_list);
        }
    }
    all
}

pub fn save_custom_presets(all: &[BrushPreset]) -> Result<(), String> {
    let custom: Vec<&BrushPreset> = all
        .iter()
        .filter(|p| p.category == BrushCategory::Custom || p.id.starts_with("user."))
        .collect();
    let p = user_presets_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating presets dir: {e}"))?;
    }
    let json = serde_json::to_string_pretty(&custom).map_err(|e| format!("Serialize presets failed: {e}"))?;
    fs::write(&p, json).map_err(|e| format!("Write presets failed: {e}"))?;
    Ok(())
}

/// Renders a crisp simulated pressure-tapered S-curve stroke preview for Brush Preset cards
/// and the `F5` Brush Editor live scratchpad!
pub fn render_stroke_preview(params: &BrushParams, w: u32, h: u32) -> RgbaImage {
    let mut bg = RgbaImage::new_solid(w, h, [28, 32, 38, 255]);
    // For Smudge or Eraser previews, paint a colorful dual-tone studio backdrop so smudge/erase is clearly visible!
    if params.smudge_rate > 0.05 || params.erase_mode {
        for y in 0..h as usize {
            for x in 0..w as usize {
                let p = (y * w as usize + x) * 4;
                if params.erase_mode {
                    let chk = if ((x / 8) + (y / 8)) % 2 == 0 { 165u8 } else { 125u8 };
                    bg.data[p] = chk;
                    bg.data[p + 1] = chk;
                    bg.data[p + 2] = chk;
                    bg.data[p + 3] = 255;
                } else {
                    let t = x as f32 / w.max(1) as f32;
                    bg.data[p] = (45.0 + 185.0 * t) as u8;
                    bg.data[p + 1] = (115.0 + 70.0 * (1.0 - (t - 0.5).abs() * 2.0)) as u8;
                    bg.data[p + 2] = (210.0 - 135.0 * t) as u8;
                    bg.data[p + 3] = 255;
                }
            }
        }
    }

    let mut doc = Document::from_image("Preview", bg);
    let mut p = *params;
    // Scale radius sensibly to fit preview strip nicely
    let max_r = (h as f32 * 0.24).max(4.0);
    p.radius = (params.radius * 0.36).clamp(3.0, max_r);
    if !params.erase_mode && params.smudge_rate <= 0.05 {
        p.color = [235, 242, 250, 255];
    }

    let steps = 42usize;
    let margin_x = w as f32 * 0.12;
    let span_x = (w as f32 - margin_x * 2.0).max(8.0);
    let mid_y = h as f32 * 0.5;
    let amp_y = h as f32 * 0.25;

    let mut state = StrokeRuntime::default();
    let mut prev = [margin_x, mid_y];
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let x = margin_x + t * span_x;
        let y = mid_y + (t * std::f32::consts::TAU).sin() * amp_y;
        // Smooth bell-shaped simulated stylus pressure (0.18 -> 1.0 -> 0.18)!
        p.pressure = (0.18 + 0.82 * (t * std::f32::consts::PI).sin()).clamp(0.10, 1.0);
        paint_segment_with_state(&mut doc, prev, [x, y], &p, p.erase_mode, &mut state);
        prev = [x, y];
    }

    let mut out = doc.layers[0].pixels.clone();
    if params.erase_mode {
        // Composite erased holes over a clean dark checkerboard so the erased S-stroke stands out crisply!
        for y in 0..h as usize {
            for x in 0..w as usize {
                let idx = (y * w as usize + x) * 4;
                let a = out.data[idx + 3] as f32 / 255.0;
                let chk = if ((x / 6) + (y / 6)) % 2 == 0 { 42.0 } else { 28.0 };
                out.data[idx] = (out.data[idx] as f32 * a + chk * (1.0 - a)) as u8;
                out.data[idx + 1] = (out.data[idx + 1] as f32 * a + chk * (1.0 - a)) as u8;
                out.data[idx + 2] = (out.data[idx + 2] as f32 * a + chk * (1.0 - a)) as u8;
                out.data[idx + 3] = 255;
            }
        }
    }
    out
}
