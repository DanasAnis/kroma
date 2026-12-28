//! THE PLUG-IN CONTRACT of Kroma.
//!
//! Any interactive tool (`ToolModule`) or layer/image filter (`FilterModule`) plugs into
//! the Kroma Frame by implementing one of these small Rust traits and registering itself
//! in `ModuleRegistry`.
//!
//! Because modules are identified by unique string IDs (e.g. `"kroma.backdrop.v1"` and
//! `"community.backdrop.v2"`), multiple versions of a tool can coexist side-by-side, and
//! any module can be disabled or replaced at runtime without touching Kroma's core!

use std::collections::HashMap;

use crate::image::{Document, RgbaImage};

#[derive(Clone, Debug)]
pub struct ModuleMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub short: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    pub accent: [u8; 3],
}

/// Separates Studio Tools (Transform, Clone/Heal, AI) from Brushes (Soft, Crisp, Eraser, Wavelet)!
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolSection {
    Tools,
    Brushes,
}

/// Interaction style of a `ToolModule` so the Canvas knows which Krita cursor/overlay to render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    /// Interactive layer dragging + arrow-key nudging (`Move Layer`).
    MoveLayer,
    /// Interactive bounding box Scale / Rotate / Flip (`Free Transform Ctrl+T`).
    FreeTransform,
    /// Pro Photo Crop Tool with Aspect Ratios & Rule-of-Thirds / Golden Ratio / Spiral guides.
    Crop,
    /// Real-Time Liquify & Mesh Warp (`Push`, `Pinch`, `Bloat`, `Reconstruct`, `Freeze Mask`).
    Liquify,
    /// Classic Selection Tool (`Rect`, `Ellipse`, `Lasso`, `Magic Wand` + Marching Ants).
    Select,
    /// Interactive On-Canvas Linear / Radial Gradient Tool (Paint Layers, Masks & Fill Layers!).
    Gradient,
    /// Continuous brush/eraser dab painting (supports Wacom pressure).
    Brush,
    /// `Ctrl+Click` source + live ghost preview inside circular cursor (Clone Stamp).
    CloneStamp,
    /// `Ctrl+Click` source + live ghost preview inside cursor + Seamless Poisson Heal on release.
    HealingBrush,
    /// 1-click auto-cleanest-neighbor Seamless Poisson Spot Heal.
    SpotHeal,
    /// Freehand lasso selection -> drag to clean donor -> Seamless Poisson blend.
    PatchLasso,
    /// Edge-safe Wavelet Scale Retouch Brush (smooths blotches without plastic skin!).
    WaveletBrush,
    /// Paint red mask overlay on canvas for Big-LaMa AI Object Removal.
    AiRemoveBrush,
    /// Left-Click (+include) / Alt+Click (-exclude) interactive SAM 2.1 AI Selection.
    AiSamClick,
}

/// Procedural or Custom (`.png` / `.gbr`) Brush Tip Shape for Kroma's Krita-DNA Brush Engine!
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BrushTipKind {
    SoftRound,
    HardRound,
    TexturePore,
    BristleFan,
    ChalkGrain,
    OvalFlat,
    Custom,
}

impl BrushTipKind {
    pub const ALL: [BrushTipKind; 7] = [
        BrushTipKind::SoftRound,
        BrushTipKind::HardRound,
        BrushTipKind::TexturePore,
        BrushTipKind::BristleFan,
        BrushTipKind::ChalkGrain,
        BrushTipKind::OvalFlat,
        BrushTipKind::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SoftRound => "Soft Round",
            Self::HardRound => "Hard Round",
            Self::TexturePore => "Skin Pore Texture",
            Self::BristleFan => "Bristle / Hair",
            Self::ChalkGrain => "Chalk / Grain",
            Self::OvalFlat => "Oval Flat",
            Self::Custom => "Custom (.png / .gbr)",
        }
    }
}

/// Shared brush/stroke parameters passed from the Canvas to any `ToolModule`.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BrushParams {
    pub radius: f32,
    pub hardness: f32, // 0.0..=1.0
    pub opacity: f32,  // 0.0..=1.0 (stroke max density)
    pub flow: f32,     // 0.01..=1.0 (per-dab glaze buildup — Krita Dodge & Burn!)
    /// True = Krita Wash Mode (butter-smooth f32 per-stroke wash capped at Opacity, zero 8-bit rings!).
    /// False = Build-Up Mode (incremental f32 glaze stacking beyond a single pass).
    pub wash_mode: bool,
    pub color: [u8; 4],
    pub tip: BrushTipKind,
    /// Dab spacing as a fraction of radius (`0.05..=2.0`).
    pub spacing: f32,
    /// Positional scatter jitter as a fraction of radius (`0.0..=2.0`).
    pub scatter: f32,
    /// Elliptical aspect ratio (`0.15..=1.0`, `1.0` = circular, `0.25` = flat hair/calligraphy).
    pub aspect_ratio: f32,
    /// Base brush tip rotation angle in degrees (`-180..=180`).
    pub angle_deg: f32,
    /// Rotate oval/bristle tips dynamically to follow stroke movement direction!
    pub follow_direction: bool,
    /// Random dab size jitter (`0.0..=0.8`).
    pub size_jitter: f32,
    /// Random dab opacity/flow jitter (`0.0..=0.8`).
    pub opacity_jitter: f32,
    /// Random dab angle jitter (`0.0..=1.0` of 360°).
    pub angle_jitter: f32,
    /// Krita Color Smudge strength (`0.0` = normal paint, `>0.0` = drags & blends underlying canvas pixels!).
    pub smudge_rate: f32,
    /// Foreground color mix ratio during Color Smudge (`0.0` = pure smudge, `1.0` = pure paint).
    pub color_rate: f32,
    /// Krita Weighted Stroke Stabilizer (`0.0` = off, `0.85` = silky smooth tremor-free lines).
    pub smoothing: f32,
    /// Live drawing tablet pen pressure in `0.0..=1.0` (`1.0` for mouse).
    pub pressure: f32,
    /// Modulate brush radius by tablet pressure (Krita stylus dynamics).
    pub pressure_size: bool,
    /// Modulate brush opacity by tablet pressure (Krita stylus dynamics).
    pub pressure_opacity: bool,
    /// Modulate brush flow by tablet pressure (smooth glaze buildup!).
    pub pressure_flow: bool,
    /// Custom Stylus Pressure Curve gamma for Size (`0.3..=3.0`, `1.0` = linear, `<1` = soft touch, `>1` = firm).
    pub pressure_size_gamma: f32,
    /// Custom Stylus Pressure Curve gamma for Opacity/Flow (`0.3..=3.0`).
    pub pressure_flow_gamma: f32,
    /// Index of loaded custom `.png`/`.gbr` tip (`0` = none / first loaded).
    pub custom_tip_id: u32,
    /// True if preset operates as an alpha/mask eraser.
    pub erase_mode: bool,
    /// Edge protection strength (used by Wavelet Retouch Brush).
    pub edge_protect: f32,
    /// `Ctrl+Click` source offset `(src - dst)` in document pixels for Clone / Heal tools.
    pub source_offset: Option<[f32; 2]>,
}

impl Default for BrushParams {
    fn default() -> Self {
        Self {
            radius: 32.0,
            hardness: 0.45,
            opacity: 1.0,
            flow: 0.45,
            wash_mode: true,
            color: [255, 255, 255, 255],
            tip: BrushTipKind::SoftRound,
            spacing: 0.22,
            scatter: 0.0,
            aspect_ratio: 1.0,
            angle_deg: 0.0,
            follow_direction: false,
            size_jitter: 0.0,
            opacity_jitter: 0.0,
            angle_jitter: 0.0,
            smudge_rate: 0.0,
            color_rate: 1.0,
            smoothing: 0.20,
            pressure: 1.0,
            pressure_size: false,
            pressure_opacity: true,
            pressure_flow: false,
            pressure_size_gamma: 1.0,
            pressure_flow_gamma: 1.0,
            custom_tip_id: 0,
            erase_mode: false,
            edge_protect: 0.70,
            source_offset: None,
        }
    }
}

impl BrushParams {
    #[inline]
    pub fn effective_radius(&self) -> f32 {
        let p = self.pressure.clamp(0.05, 1.0).powf(self.pressure_size_gamma.clamp(0.25, 3.5));
        if self.pressure_size {
            (self.radius * (0.18 + 0.82 * p)).max(1.0)
        } else {
            self.radius.max(1.0)
        }
    }

    #[inline]
    pub fn effective_opacity(&self) -> f32 {
        let p = self.pressure.clamp(0.05, 1.0).powf(self.pressure_flow_gamma.clamp(0.25, 3.5));
        if self.pressure_opacity {
            (self.opacity * (0.10 + 0.90 * p)).clamp(0.01, 1.0)
        } else {
            self.opacity.clamp(0.01, 1.0)
        }
    }

    /// Effective per-dab Flow (`0.01..=1.0`) modulated by stylus pressure curve when `pressure_flow` is enabled.
    #[inline]
    pub fn effective_flow(&self) -> f32 {
        let p = self.pressure.clamp(0.05, 1.0).powf(self.pressure_flow_gamma.clamp(0.25, 3.5));
        if self.pressure_flow {
            (self.flow * (0.08 + 0.92 * p)).clamp(0.005, 1.0)
        } else {
            self.flow.clamp(0.005, 1.0)
        }
    }

    /// Combined per-dab deposition strength combining `opacity * flow` + stylus pressure curves!
    #[inline]
    pub fn effective_dab_strength(&self) -> f32 {
        (self.effective_opacity() * self.effective_flow()).clamp(0.006, 1.0)
    }
}

/// Contract for any interactive canvas tool (brushes, erasers, healing, cloning, wavelet brush, AI...).
pub trait ToolModule: Send + Sync {
    fn meta(&self) -> ModuleMeta;

    fn kind(&self) -> ToolKind {
        ToolKind::Brush
    }

    fn section(&self) -> ToolSection {
        match self.kind() {
            ToolKind::Brush | ToolKind::WaveletBrush => ToolSection::Brushes,
            _ => ToolSection::Tools,
        }
    }

    fn default_params(&self) -> BrushParams {
        BrushParams::default()
    }

    /// Apply a smooth incremental stroke segment `(from -> to)` in document pixel coordinates.
    fn apply_stroke_segment(
        &self,
        _doc: &mut Document,
        _from: [f32; 2],
        _to: [f32; 2],
        _params: &BrushParams,
    ) {
    }

    /// Apply a batch stroke (e.g., Seamless Poisson Heal, Spot Heal, Wavelet Brush) on stroke finish.
    /// Returns an optional status message (e.g., `"Spot healed seamlessly"`).
    fn apply_stroke_batch(
        &self,
        _doc: &mut Document,
        _points: &[[f32; 2]],
        _params: &BrushParams,
    ) -> Option<String> {
        None
    }

    /// Apply a freehand Patch Tool lasso `(polygon + drag offset)`.
    fn apply_lasso(
        &self,
        _doc: &mut Document,
        _polygon: &[[f32; 2]],
        _offset: [f32; 2],
        _params: &BrushParams,
    ) -> Option<String> {
        None
    }
}

/// Declarative parameter description so ANY `FilterModule` gets automatic UI sliders/toggles/dropdowns
/// without having to depend on `egui` or any specific UI framework!
#[derive(Clone, Debug)]
pub enum ParamKind {
    Float { min: f32, max: f32, default: f32, suffix: &'static str },
    Bool { default: bool },
    Choice { options: &'static [&'static str], default: usize },
}

#[derive(Clone, Debug)]
pub struct ParamSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: ParamKind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParamValues {
    pub floats: HashMap<String, f32>,
    pub bools: HashMap<String, bool>,
    pub choices: HashMap<String, usize>,
}

impl ParamValues {
    pub fn from_specs(specs: &[ParamSpec]) -> Self {
        let mut v = Self::default();
        for s in specs {
            match s.kind {
                ParamKind::Float { default, .. } => {
                    v.floats.insert(s.key.to_owned(), default);
                }
                ParamKind::Bool { default } => {
                    v.bools.insert(s.key.to_owned(), default);
                }
                ParamKind::Choice { default, .. } => {
                    v.choices.insert(s.key.to_owned(), default);
                }
            }
        }
        v
    }

    pub fn get_f32(&self, key: &str, fallback: f32) -> f32 {
        self.floats.get(key).copied().unwrap_or(fallback)
    }

    pub fn get_bool(&self, key: &str, fallback: bool) -> bool {
        self.bools.get(key).copied().unwrap_or(fallback)
    }

    pub fn get_choice(&self, key: &str, fallback: usize) -> usize {
        self.choices.get(key).copied().unwrap_or(fallback)
    }
}

/// Contract for any image/layer processing filter module (Backdrop Clean, Wavelet, Skin Evening, Tone...).
pub trait FilterModule: Send + Sync {
    fn meta(&self) -> ModuleMeta;
    fn params(&self) -> Vec<ParamSpec>;

    /// Whether this filter supports real-time Live Canvas Preview as the user drags sliders!
    fn supports_live_preview(&self) -> bool {
        false
    }

    /// Compute a fast live preview image from `src` (which may be downscaled to ~1280px for 60 FPS feel).
    fn preview(&self, src: &RgbaImage, _mask: Option<&[f32]>, _values: &ParamValues) -> RgbaImage {
        src.clone()
    }

    /// Commit the full-resolution filter result onto `doc` (non-destructively as new layer(s)).
    fn apply(&self, doc: &mut Document, values: &ParamValues) -> Result<String, String>;
}

pub struct RegisteredTool {
    pub enabled: bool,
    pub module: Box<dyn ToolModule>,
}

pub struct RegisteredFilter {
    pub enabled: bool,
    pub module: Box<dyn FilterModule>,
    pub values: ParamValues,
}

/// Central plug-in host holding all registered tools and filters.
/// Modules can be toggled ON/OFF live from Kroma's Module Manager!
#[derive(Default)]
pub struct ModuleRegistry {
    pub tools: Vec<RegisteredTool>,
    pub filters: Vec<RegisteredFilter>,
}

impl ModuleRegistry {
    pub fn register_tool<T: ToolModule + 'static>(&mut self, tool: T) {
        self.tools.push(RegisteredTool {
            enabled: true,
            module: Box::new(tool),
        });
    }

    pub fn register_filter<F: FilterModule + 'static>(&mut self, filter: F) {
        let specs = filter.params();
        let values = ParamValues::from_specs(&specs);
        self.filters.push(RegisteredFilter {
            enabled: true,
            module: Box::new(filter),
            values,
        });
    }

    pub fn enabled_tool_indices(&self) -> Vec<usize> {
        self.tools
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.enabled.then_some(i))
            .collect()
    }

    pub fn find_tool_by_id(&self, id: &str) -> Option<usize> {
        self.tools.iter().position(|t| t.enabled && t.module.meta().id == id)
    }
}
