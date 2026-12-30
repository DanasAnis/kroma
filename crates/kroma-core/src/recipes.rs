//! Workflow Style Recipes & Live Scopes Telemetry for AI Agents & Automation!
//!
//! - **`ScopesMetrics`**: Fast (~1 ms) numerical image analysis (IRE exposure, dynamic range percentiles,
//!   shadow/highlight clipping, average RGB, Bradford White Balance suggestion, Fitzpatrick I–VI skin-tone
//!   Oklab hue/chroma stats, and a 16-bin tonal histogram) so AI agents — including free local 7B–32B models —
//!   can inspect a photo objectively and adapt edits intelligently!
//! - **`StyleRecipe`**: Captures any finished non-destructive Kroma Adjustment/Fill layer stack plus its
//!   target `ScopesMetrics` fingerprint into `~/.config/kroma/recipes/<name>.json`, allowing both 1-click
//!   replay and AI-adaptive workflow learning!

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::adjustments::{solve_white_balance_from_rgb, LayerKind};
use crate::color::linear_srgb_to_oklab;
use crate::image::{srgb_to_linear, BlendMode, Document, RgbaImage};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScopesMetrics {
    pub width: u32,
    pub height: u32,
    pub avg_luma_ire: f32,
    pub p05_luma_ire: f32,
    pub p50_luma_ire: f32,
    pub p95_luma_ire: f32,
    pub shadow_clip_pct: f32,
    pub highlight_clip_pct: f32,
    pub avg_rgb: [f32; 3],
    pub wb_suggested_temp: f32,
    pub wb_suggested_tint: f32,
    pub skin_pixel_pct: f32,
    pub skin_avg_hue_deg: f32,
    pub skin_avg_chroma: f32,
    /// Normalized 16-bin luma histogram (each bin is % of image pixels, sums to ~100.0).
    pub hist_luma_16: [f32; 16],
}

/// Computes fast strided (~120k samples, <1 ms even on 45 MP photos!) numerical Scopes telemetry.
pub fn compute_scopes_metrics(img: &RgbaImage) -> ScopesMetrics {
    let total_px = (img.width as usize) * (img.height as usize);
    if total_px == 0 || img.data.len() < total_px * 4 {
        return ScopesMetrics::default();
    }
    let step = (total_px / 120_000).max(1);
    let mut hist256 = [0u32; 256];
    let mut count = 0u64;
    let mut shadow_clip = 0u64;
    let mut high_clip = 0u64;
    let mut luma_sum = 0.0f64;
    let mut r_sum = 0.0f64;
    let mut g_sum = 0.0f64;
    let mut b_sum = 0.0f64;

    // Skin Oklab accumulators
    let mut skin_count = 0u64;
    let mut skin_a_sum = 0.0f64;
    let mut skin_b_sum = 0.0f64;

    let mut i = 0usize;
    while i < total_px {
        let p = i * 4;
        if img.data[p + 3] > 8 {
            let r = img.data[p] as f32 * (1.0 / 255.0);
            let g = img.data[p + 1] as f32 * (1.0 / 255.0);
            let b = img.data[p + 2] as f32 * (1.0 / 255.0);
            let y = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
            let yb = ((y * 255.0).round() as usize).min(255);
            hist256[yb] += 1;
            if img.data[p] <= 2 && img.data[p + 1] <= 2 && img.data[p + 2] <= 2 {
                shadow_clip += 1;
            }
            if img.data[p] >= 253 && img.data[p + 1] >= 253 && img.data[p + 2] >= 253 {
                high_clip += 1;
            }
            luma_sum += y as f64;
            r_sum += r as f64;
            g_sum += g as f64;
            b_sum += b as f64;
            count += 1;

            // Fast Oklab skin locus check (Fitzpatrick I–VI)
            if r >= g * 0.92 && g >= b * 0.75 && y > 0.08 && y < 0.96 {
                let lab = linear_srgb_to_oklab([srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b)]);
                let c = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
                let rel_c = c / lab[0].max(0.16);
                let h_deg = lab[2].atan2(lab[1]).to_degrees();
                if c >= 0.012 && c <= 0.22 && rel_c >= 0.05 && rel_c <= 0.42 && (18.0..=78.0).contains(&h_deg) {
                    skin_count += 1;
                    skin_a_sum += lab[1] as f64;
                    skin_b_sum += lab[2] as f64;
                }
            }
        }
        i += step;
    }

    if count == 0 {
        return ScopesMetrics { width: img.width, height: img.height, ..Default::default() };
    }

    let inv_c = 1.0 / count as f64;
    let avg_rgb = [(r_sum * inv_c) as f32, (g_sum * inv_c) as f32, (b_sum * inv_c) as f32];
    let (wb_temp, wb_tint) = solve_white_balance_from_rgb(avg_rgb);

    // Percentiles from 256-bin histogram
    let percentile_ire = |frac: f64| -> f32 {
        let target = (count as f64 * frac) as u64;
        let mut acc = 0u64;
        for (bin, &cnt) in hist256.iter().enumerate() {
            acc += cnt as u64;
            if acc >= target {
                return (bin as f32 / 255.0) * 100.0;
            }
        }
        100.0
    };

    let mut hist_luma_16 = [0.0f32; 16];
    for (b16, slot) in hist_luma_16.iter_mut().enumerate() {
        let sum: u32 = hist256[b16 * 16..(b16 + 1) * 16].iter().sum();
        *slot = ((sum as f64 * inv_c) * 100.0) as f32;
    }

    let (skin_avg_hue_deg, skin_avg_chroma) = if skin_count > 0 {
        let ma = (skin_a_sum / skin_count as f64) as f32;
        let mb = (skin_b_sum / skin_count as f64) as f32;
        (mb.atan2(ma).to_degrees(), (ma * ma + mb * mb).sqrt())
    } else {
        (0.0, 0.0)
    };

    ScopesMetrics {
        width: img.width,
        height: img.height,
        avg_luma_ire: (luma_sum * inv_c * 100.0) as f32,
        p05_luma_ire: percentile_ire(0.05),
        p50_luma_ire: percentile_ire(0.50),
        p95_luma_ire: percentile_ire(0.95),
        shadow_clip_pct: (shadow_clip as f64 * inv_c * 100.0) as f32,
        highlight_clip_pct: (high_clip as f64 * inv_c * 100.0) as f32,
        avg_rgb,
        wb_suggested_temp: wb_temp,
        wb_suggested_tint: wb_tint,
        skin_pixel_pct: (skin_count as f64 * inv_c * 100.0) as f32,
        skin_avg_hue_deg,
        skin_avg_chroma,
        hist_luma_16,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecipeLayerStep {
    pub name: String,
    pub kind: LayerKind,
    pub blend: BlendMode,
    pub opacity: f32,
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StyleRecipe {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub steps: Vec<RecipeLayerStep>,
    #[serde(default)]
    pub target_scopes: Option<ScopesMetrics>,
}

pub fn recipes_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("recipes")
}

fn sanitize_recipe_filename(name: &str) -> String {
    let mut s: String = name
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() {
        s = "recipe".into();
    }
    s
}

/// Captures every non-destructive Adjustment & Fill layer in `doc` into a reusable `StyleRecipe`!
pub fn extract_style_recipe(
    doc: &Document,
    name: impl Into<String>,
    description: impl Into<String>,
    target_scopes: Option<ScopesMetrics>,
) -> StyleRecipe {
    let steps = doc
        .layers
        .iter()
        .filter(|l| !l.is_group && (l.is_adjustment() || l.is_fill()))
        .map(|l| RecipeLayerStep {
            name: l.name.clone(),
            kind: l.kind.clone(),
            blend: l.blend,
            opacity: l.opacity,
            visible: l.visible,
        })
        .collect();
    StyleRecipe {
        name: name.into(),
        description: description.into(),
        steps,
        target_scopes,
    }
}

/// Applies all non-destructive layers of `recipe` on top of `doc`, returning the number of layers added.
pub fn apply_style_recipe(doc: &mut Document, recipe: &StyleRecipe, strength: f32) -> usize {
    let scale = strength.clamp(0.0, 2.0);
    let mut added = 0usize;
    for step in &recipe.steps {
        let idx = match &step.kind {
            LayerKind::Adjustment(spec) => doc.add_adjustment_layer(&step.name, spec.clone()),
            LayerKind::Fill(spec) => doc.add_fill_layer(&step.name, spec.clone()),
            _ => continue,
        };
        if let Some(l) = doc.layers.get_mut(idx) {
            l.blend = step.blend;
            l.opacity = (step.opacity * scale).clamp(0.0, 1.0);
            l.visible = step.visible;
        }
        added += 1;
    }
    if added > 0 {
        doc.bump_revision();
    }
    added
}

pub fn save_style_recipe(recipe: &StyleRecipe) -> Result<PathBuf, String> {
    let dir = recipes_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("create recipes dir: {e}"))?;
    let path = dir.join(format!("{}.json", sanitize_recipe_filename(&recipe.name)));
    let json = serde_json::to_string_pretty(recipe).map_err(|e| format!("serialize recipe: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("write recipe: {e}"))?;
    Ok(path)
}

pub fn list_style_recipes() -> Vec<StyleRecipe> {
    let dir = recipes_dir();
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json")) {
            if let Ok(text) = fs::read_to_string(&p) {
                if let Ok(rec) = serde_json::from_str::<StyleRecipe>(&text) {
                    out.push(rec);
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

pub fn load_style_recipe_by_name(name: &str) -> Option<StyleRecipe> {
    let needle = name.trim();
    list_style_recipes()
        .into_iter()
        .find(|r| r.name.eq_ignore_ascii_case(needle))
}

pub fn delete_style_recipe(name: &str) -> bool {
    let path = recipes_dir().join(format!("{}.json", sanitize_recipe_filename(name)));
    fs::remove_file(path).is_ok()
}
