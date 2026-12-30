//! Main Kroma Studio Application — Classic Krita Menus, Zero-Waste Slim Vector Tool Rail,
//! Document-Named Canvas Tab (Close Image -> Empty Welcome Canvas), Live Transform Preview,
//! True 8/16/32-bit Pipeline + sRGB/Linear Gamma, Drag-and-Drop & Unsaved Close Guard!

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use egui::{Color32, CornerRadius, Rect, Sense, Stroke, Vec2, ViewportCommand};
use egui_dock::tab_viewer::OnCloseResponse;
use egui_dock::{DockArea, DockState, NodeIndex, Style, TabViewer};
use kroma_core::{
    apply_style_recipe, compute_scopes_metrics, delete_style_recipe, detect_os_monitor_icc,
    extract_style_recipe, list_style_recipes, load_display_icc_config, load_style_recipe_by_name,
    save_display_icc_config, save_style_recipe, BrushParams, CanvasAnchor, CanvasFill, ColorDepth,
    ColorGamut, DisplayIccConfig, Document, GammaSpace, History, ImageMetadata, LayerMask,
    ModuleRegistry, MonitorIccProfile, ParamKind, ParamValues, ResizeFilter, RgbaImage, ToolKind,
    ToolSection,
};

use crate::automation::{
    execute_document_command, install_python_sdk_and_starters, list_user_scripts,
    load_automation_config, save_automation_config, scripts_dir, AutomationBridge,
    AutomationConfig,
};
use crate::brush_ui::{BrushEngineUi, BrushUiAction};
use crate::canvas::{CanvasAction, CanvasState};
use crate::canvas_tools::{CropAspect, CropGuide, SelectSubTool};
use crate::color_selectors::ColorSelectorState;
use crate::icons::{draw_studio_tab_icon, draw_tool_icon};
use crate::layers_panel::{
    add_linked_file_layer_dialog, show_krita_layers_docker, show_layer_properties_popup,
    LayerThumbCache,
};
use crate::layouts::{grading_ofx_layout, minimal_retouch_layout, StudioTabsMode, WorkspaceStore};
use crate::ofx_ui::{OfxRenderOutcome, OfxUiAction, OfxUiState};
use crate::recent_gallery::{GalleryAction, RecentGalleryState};
use crate::scopes::ScopesState;
use crate::shortcuts::{ShortcutAction, ShortcutEditorState, ShortcutMap};
use crate::tablet::{TabletMonitor, TabletSnapshot};
use crate::wheel::WheelState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum KromaTab {
    Canvas,
    Document(u64),
    /// Unified single-header Studio container for Blender-style Left Vertical Icon Bar mode (zero duplicate top tabs!).
    StudioHub,
    ToolOptions,
    BrushPresets,
    AdvColor,
    SpecificColor,
    Scopes,
    Filters,
    OfxStudio,
    AiStudio,
    Layers,
}

impl KromaTab {
    pub const STUDIO_GROUP: [KromaTab; 6] = [
        KromaTab::AdvColor,
        KromaTab::SpecificColor,
        KromaTab::Scopes,
        KromaTab::OfxStudio,
        KromaTab::Filters,
        KromaTab::AiStudio,
    ];

    pub fn is_studio_member(self) -> bool {
        Self::STUDIO_GROUP.contains(&self)
    }

    pub fn studio_icon_key(self) -> Option<&'static str> {
        match self {
            Self::AdvColor => Some("adv_color"),
            Self::SpecificColor => Some("specific_color"),
            Self::Scopes => Some("scopes"),
            Self::OfxStudio => Some("ofx"),
            Self::Filters => Some("actions"),
            Self::AiStudio => Some("ai"),
            _ => None,
        }
    }

    pub fn studio_tooltip(self) -> &'static str {
        match self {
            Self::AdvColor => "Advanced Color Selector",
            Self::SpecificColor => "Specific Color Selector",
            Self::Scopes => "Live Video/Photo Scopes",
            Self::OfxStudio => "OpenFX 1.4 Studio Plug-ins",
            Self::Filters => "Studio Actions (Wavelet / Backdrop)",
            Self::AiStudio => "AI Studio (Subject / Backdrop / Magic Erase)",
            _ => self.title(),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Canvas => "Start Gallery",
            Self::Document(_) => "Image",
            Self::StudioHub => "Studio",
            Self::ToolOptions => "Tool Options",
            Self::BrushPresets => "Brush Presets",
            Self::AdvColor => "Adv. Color",
            Self::SpecificColor => "Specific Color",
            Self::Scopes => "Scopes",
            Self::Filters => "Studio Actions",
            Self::OfxStudio => "OpenFX",
            Self::AiStudio => "AI Studio",
            Self::Layers => "Layers",
        }
    }
}

pub fn apply_krita_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::from_rgb(49, 54, 59);
    v.window_fill = Color32::from_rgb(35, 38, 41);
    v.faint_bg_color = Color32::from_rgb(38, 42, 46);
    v.extreme_bg_color = Color32::from_rgb(27, 30, 32);
    v.selection.bg_fill = Color32::from_rgb(61, 174, 233);
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.widgets.noninteractive.bg_fill = Color32::from_rgb(49, 54, 59);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(68, 74, 82));
    v.widgets.inactive.bg_fill = Color32::from_rgb(61, 67, 73);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(56, 61, 67);
    v.widgets.hovered.bg_fill = Color32::from_rgb(72, 82, 92);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(61, 174, 233));
    v.widgets.active.bg_fill = Color32::from_rgb(50, 128, 175);
    style.visuals = v;
    style.spacing.item_spacing = Vec2::new(6.0, 5.0);
    style.spacing.button_padding = Vec2::new(7.0, 4.0);
    ctx.set_style_of(egui::Theme::Dark, style);
}

/// Clean Krita-Style Default Layout:
/// - Left: 46px Vector Icon Tool Rail
/// - Center: Canvas
/// - Right Top: Adv. Color / Specific Color / Scopes / Studio Actions / AI Studio
/// - Right Mid: Brush Presets (Tool Options now pops up cleanly when clicking the top-bar tool button!)
/// - Right Bottom: Spacious Layers Docker
/// (Modules Manager & Dockers now live in the top `Settings` menu — always accessible!)
pub fn default_dock_layout() -> DockState<KromaTab> {
    let mut dock = DockState::new(vec![KromaTab::Canvas]);
    let surface = dock.main_surface_mut();
    let [_center, right] = surface.split_right(
        NodeIndex::root(),
        0.77,
        vec![
            KromaTab::AdvColor,
            KromaTab::SpecificColor,
            KromaTab::Scopes,
            KromaTab::OfxStudio,
            KromaTab::Filters,
            KromaTab::AiStudio,
        ],
    );
    let [_right_top, right_lower] = surface.split_below(right, 0.40, vec![KromaTab::BrushPresets]);
    let [_right_mid, _right_bot] = surface.split_below(right_lower, 0.42, vec![KromaTab::Layers]);
    dock
}

fn recent_file_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("recent.json")
}

fn load_recent_files() -> Vec<PathBuf> {
    let p = recent_file_path();
    fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .collect()
}

fn save_recent_files(list: &[PathBuf]) {
    let p = recent_file_path();
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let strings: Vec<String> = list.iter().map(|x| x.display().to_string()).collect();
    if let Ok(json) = serde_json::to_string_pretty(&strings) {
        let _ = fs::write(&p, json);
    }
}

fn kroma_log_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("kroma.log")
}

/// Appends a timestamped diagnostic entry to `~/.config/kroma/kroma.log` (capped at ~256 KB) and stderr.
fn log_kroma_error(context: &str, detail: &str) {
    use std::io::Write;
    let p = kroma_log_path();
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    // Keep log compact (<256 KB)
    if let Ok(meta) = fs::metadata(&p) {
        if meta.len() > 256 * 1024 {
            if let Ok(txt) = fs::read_to_string(&p) {
                let keep_from = txt.len().saturating_sub(128 * 1024);
                let slice = txt
                    .get(keep_from..)
                    .and_then(|s| s.find('\n').map(|nl| &s[nl + 1..]))
                    .unwrap_or("");
                let _ = fs::write(&p, slice);
            }
        }
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[t={secs}] ERROR [{context}] {detail}\n");
    eprint!("{line}");
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn read_kroma_log() -> String {
    match fs::read_to_string(kroma_log_path()) {
        Ok(s) if !s.trim().is_empty() => s,
        _ => "(No errors logged yet — everything is clean!)".into(),
    }
}

enum AiJobOutcome {
    SubjectMask { mask: LayerMask, msg: String },
    BackdropClean { bg: RgbaImage, mask: LayerMask, msg: String },
    LamaRemoved { img: RgbaImage, msg: String },
    SamMask { mask: LayerMask, msg: String },
    Error(String),
}

struct AiUiState {
    config: mod_ai::AiConfig,
    status: mod_ai::AiModelStatus,
    matte_choke: f32,
    matte_feather: f32,
    matte_invert: bool,
    bg_mode: usize,
    bg_evenness: f32,
    bg_shadows: f32,
    bg_specks: f32,
    bg_grain: f32,
    lama_feather: usize,
    sam_invert: bool,
    busy_label: Option<String>,
    rx: Option<Receiver<AiJobOutcome>>,
}

impl AiUiState {
    fn new() -> Self {
        let config = mod_ai::load_config();
        let status = mod_ai::scan_status(Path::new(&config.models_dir));
        Self {
            config,
            status,
            matte_choke: 0.0,
            matte_feather: 0.0,
            matte_invert: false,
            bg_mode: 0,
            bg_evenness: 0.85,
            bg_shadows: 0.55,
            bg_specks: 0.85,
            bg_grain: 0.18,
            lama_feather: 8,
            sam_invert: false,
            busy_label: None,
            rx: None,
        }
    }

    fn rescan(&mut self) {
        self.status = mod_ai::scan_status(Path::new(&self.config.models_dir));
    }
}

enum SavePostAction {
    None,
    CloseApp,
    CloseImage,
}

enum SaveJobMsg {
    Progress(f32, String),
    Finished {
        path: PathBuf,
        layer_count: usize,
        depth_label: &'static str,
        post: SavePostAction,
        res: Result<u64, String>,
    },
}

struct SaveJobState {
    busy: bool,
    filename: String,
    progress: f32,
    stage: String,
    rx: Option<Receiver<SaveJobMsg>>,
}

impl Default for SaveJobState {
    fn default() -> Self {
        Self {
            busy: false,
            filename: String::new(),
            progress: 0.0,
            stage: String::new(),
            rx: None,
        }
    }
}

struct GmicUiState {
    config: mod_gmic::GmicConfig,
    bin_path: Option<PathBuf>,
    busy: bool,
    rx: Option<Receiver<Result<mod_gmic::GmicRunResult, String>>>,
}

impl GmicUiState {
    fn new() -> Self {
        let config = mod_gmic::load_config();
        let bin_path = mod_gmic::find_gmic_qt(&config);
        Self { config, bin_path, busy: false, rx: None }
    }

    fn rescan(&mut self) {
        self.bin_path = mod_gmic::find_gmic_qt(&self.config);
    }
}

struct LiveFilterState {
    selected_idx: usize,
    preview_enabled: bool,
    last_preview_values: Option<ParamValues>,
    last_preview_doc_rev: u64,
    last_preview_idx: Option<usize>,
    cached_small_src: Option<(u64, RgbaImage, Option<Vec<f32>>)>,
}

impl Default for LiveFilterState {
    fn default() -> Self {
        Self {
            selected_idx: 0,
            preview_enabled: false,
            last_preview_values: None,
            last_preview_doc_rev: 0,
            last_preview_idx: None,
            cached_small_src: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Jpeg,
    Png,
    Tiff,
    Webp,
}

impl ExportFormat {
    const ALL: [ExportFormat; 4] = [
        ExportFormat::Jpeg,
        ExportFormat::Png,
        ExportFormat::Tiff,
        ExportFormat::Webp,
    ];
    fn label(self) -> &'static str {
        match self {
            ExportFormat::Jpeg => "JPEG (.jpg)",
            ExportFormat::Png => "PNG (.png)",
            ExportFormat::Tiff => "TIFF (.tif)",
            ExportFormat::Webp => "WebP (.webp)",
        }
    }
    fn ext(self) -> &'static str {
        match self {
            ExportFormat::Jpeg => "jpg",
            ExportFormat::Png => "png",
            ExportFormat::Tiff => "tif",
            ExportFormat::Webp => "webp",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PngCompress {
    Fast,
    Balanced,
    Best,
}

impl PngCompress {
    fn label(self) -> &'static str {
        match self {
            PngCompress::Fast => "Fast (Larger File)",
            PngCompress::Balanced => "Balanced (Default)",
            PngCompress::Best => "Maximum (Smallest File)",
        }
    }
    fn to_image_type(self) -> image::codecs::png::CompressionType {
        match self {
            PngCompress::Fast => image::codecs::png::CompressionType::Fast,
            PngCompress::Balanced => image::codecs::png::CompressionType::Default,
            PngCompress::Best => image::codecs::png::CompressionType::Best,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JpegMatte {
    White,
    Black,
    MidGray,
}

impl JpegMatte {
    fn label(self) -> &'static str {
        match self {
            JpegMatte::White => "White",
            JpegMatte::Black => "Black",
            JpegMatte::MidGray => "50% Gray",
        }
    }
    fn rgb(self) -> [u32; 3] {
        match self {
            JpegMatte::White => [255, 255, 255],
            JpegMatte::Black => [0, 0, 0],
            JpegMatte::MidGray => [128, 128, 128],
        }
    }
}

enum ActiveDialog {
    None,
    ImageProperties {
        depth: ColorDepth,
        gamma: GammaSpace,
        gamut: ColorGamut,
        convert_pixels: bool,
        soft_proof_cmyk: bool,
        gamut_warning: bool,
    },
    ScaleImage {
        width: u32,
        height: u32,
        lock_aspect: bool,
        aspect: f32,
        filter: ResizeFilter,
    },
    CanvasSize {
        width: u32,
        height: u32,
        anchor: CanvasAnchor,
        fill: CanvasFill,
    },
    NewCanvas {
        width: u32,
        height: u32,
        depth: ColorDepth,
        gamma: GammaSpace,
        gamut: ColorGamut,
    },
    ExportImage {
        stem: String,
        format: ExportFormat,
        jpeg_quality: u8,
        jpeg_matte: JpegMatte,
        png_compress: PngCompress,
        use_16bit: bool,
        include_exif: bool,
        strip_gps: bool,
    },
    MetadataInfo {
        artist: String,
        copyright: String,
        description: String,
        software: String,
    },
    SaveWorkspace {
        name: String,
    },
    SaveStyleRecipe {
        name: String,
        description: String,
    },
    AutomationBridge,
    DisplayColorManagement,
    ErrorLog {
        contents: String,
    },
    AboutKroma,
    ConfirmCloseApp,
    ConfirmCloseImage,
}

/// Complete independent state for an open background document (enables multi-doc tabs & live side-by-side split views!).
struct OpenDoc {
    id: u64,
    doc: Document,
    project_path: Option<PathBuf>,
    dirty: bool,
    history: History,
    canvas: CanvasState,
    thumbs: LayerThumbCache,
    scopes: ScopesState,
}

pub struct KromaApp {
    active_doc_id: Option<u64>,
    background_docs: Vec<OpenDoc>,
    next_doc_id: u64,
    doc: Option<Document>,
    project_path: Option<PathBuf>,
    doc_dirty: bool,
    allow_close: bool,
    show_tool_rail: bool,
    /// User-selectable Studio Tabs placement: Blender-style Side Icon Bar OR Top Bar with Compact Icons!
    studio_tabs_mode: StudioTabsMode,
    /// Active panel shown inside `KromaTab::StudioHub` (used in Side Icon Bar mode — zero duplicate top tabs!).
    active_studio_tab: KromaTab,
    /// Persisted UI scale factor (`0.80..=1.60`, default `1.0`) for comfortable HiDPI & drawing-tablet ergonomics!
    ui_scale: f32,
    ui_scale_draft: f32,
    ui_scale_applied: f32,
    is_fullscreen: bool,
    /// Two-frame X11/XWayland-safe startup maximize trigger (0 -> request frame, 1 -> send Maximized(true), 2 -> done).
    startup_maximize_step: u8,
    /// Floating Tool Settings Pop-up (opened by clicking the active tool button on the top toolbar!).
    tool_options_popup_open: bool,
    /// Floating Modules & Plug-ins Manager Window (always accessible via `Settings -> Modules & Plug-ins…`!).
    modules_window_open: bool,
    recent_files: Vec<PathBuf>,
    recent_gallery: RecentGalleryState,
    dialog: ActiveDialog,
    history: History,
    registry: ModuleRegistry,
    active_tool: usize,
    brush: BrushParams,
    color_ui: ColorSelectorState,
    canvas: CanvasState,
    wheel: WheelState,
    dock_state: DockState<KromaTab>,
    workspaces: WorkspaceStore,
    shortcuts: ShortcutMap,
    shortcut_editor: ShortcutEditorState,
    thumbs: LayerThumbCache,
    brush_ui: BrushEngineUi,
    scopes: ScopesState,
    tablet: TabletMonitor,
    live_filter: LiveFilterState,
    ai: AiUiState,
    gmic: GmicUiState,
    ofx: OfxUiState,
    save_job: SaveJobState,
    icc_config: DisplayIccConfig,
    monitor_icc: Option<Arc<MonitorIccProfile>>,
    os_icc_detected: Option<Arc<MonitorIccProfile>>,
    icc_rev: u64,
    icc_last_error: Option<String>,
    /// Global canvas precision ruler & guide display settings (synced across all open document tabs!).
    show_rulers: bool,
    show_guides: bool,
    lock_guides: bool,
    snap_to_guides: bool,
    /// Optional Performance Mode (OFF by default): uses a lightweight 1200px proxy while dragging Filter/Curves sliders.
    fast_scrub_preview: bool,
    /// Local Automation, Unrestricted Python Scripting & AI Agentic MCP Bridge (`127.0.0.1:<port>`).
    automation_cfg: AutomationConfig,
    automation_bridge: Option<AutomationBridge>,
    automation_autostart_done: bool,
    automation_last_error: Option<String>,
    script_busy: Option<String>,
    script_rx: Option<Receiver<(String, Result<String, String>)>>,
    script_last_log: String,
    last_win_title: String,
    stylus_idle_scheduled: bool,
    was_window_focused: bool,
    status: String,
    theme_applied: bool,
}

/// Lazy-loads Kroma's embedded official wordmark PNG into a cached GPU texture (0 runtime file deps!).
fn get_kroma_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("kroma_embedded_wordmark_tex");
    if let Some(tex) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(tex);
    }
    const LOGO_PNG: &[u8] = include_bytes!("../../assets/kroma-wordmark.png");
    let img = image::load_from_memory(LOGO_PNG).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
    let tex = ctx.load_texture("kroma_official_wordmark", ci, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    Some(tex)
}

/// Decodes JPEG/PNG/TIFF/WebP while preserving raw EXIF & ICC profile AND automatically applying EXIF orientation!
fn load_image_with_metadata(path: &Path) -> Result<(image::DynamicImage, ImageMetadata), String> {
    use image::ImageDecoder;
    let reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let exif_bytes = decoder.exif_metadata().ok().flatten();
    let icc_bytes = decoder.icc_profile().ok().flatten();
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut dyn_img = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    dyn_img.apply_orientation(orientation);
    let metadata = ImageMetadata::from_raw(exif_bytes, icc_bytes);
    Ok((dyn_img, metadata))
}

impl KromaApp {
    pub fn new() -> Self {
        let mut registry = ModuleRegistry::default();

        // 1. Transform, Crop, Liquify, Selection & Gradient Tools
        registry.register_tool(mod_transform::MoveLayerTool);
        registry.register_tool(mod_transform::FreeTransformTool);
        registry.register_tool(mod_transform::CropTool);
        registry.register_tool(mod_liquify::LiquifyTool);
        registry.register_tool(mod_transform::SelectTool);
        registry.register_tool(mod_transform::GradientTool);

        // 2. Native Retouch Tools (`mod-retouch`)
        registry.register_tool(mod_retouch::CloneStampTool);
        registry.register_tool(mod_retouch::HealingBrushTool);
        registry.register_tool(mod_retouch::SpotHealTool);
        registry.register_tool(mod_retouch::PatchTool);

        // 3. AI Tools (`mod-ai`)
        registry.register_tool(mod_ai::AiRemoveBrushTool);
        registry.register_tool(mod_ai::AiSamClickTool);

        // 4. Brushes (`mod-brush` + Color Smudge + Wavelet Brush)
        registry.register_tool(mod_brush::SoftBrushTool);
        registry.register_tool(mod_brush::HardBrushTool);
        registry.register_tool(mod_brush::ColorSmudgeTool);
        registry.register_tool(mod_brush::EraserTool);
        registry.register_tool(mod_retouch::WaveletRetouchTool);

        // 5. Native Filter Modules (`mod-backdrop` + `mod-wavelet`)
        registry.register_filter(mod_backdrop::StudioBackdropFilter);
        registry.register_filter(mod_backdrop::BackdropExtendFilter);
        registry.register_filter(mod_wavelet::WaveletDecomposeFilter);
        registry.register_filter(mod_wavelet::AntiPlasticSkinFilter);
        registry.register_filter(mod_backdrop::QuickToneFilter);

        let active_tool = registry.find_tool_by_id("kroma.brush.soft").unwrap_or(0);
        let brush = registry.tools[active_tool].module.default_params();

        let workspaces = WorkspaceStore::load();
        let (startup_dock, startup_rail) = workspaces.restore_startup_layout();

        let icc_config = load_display_icc_config();
        let os_icc_detected = detect_os_monitor_icc().map(Arc::new);
        let startup_tabs_mode = workspaces.studio_tabs_mode;
        let startup_ui_scale = workspaces.ui_scale.clamp(0.80, 1.60);
        let mut app = Self {
            active_doc_id: None,
            background_docs: Vec::new(),
            next_doc_id: 1,
            doc: None,
            project_path: None,
            doc_dirty: false,
            allow_close: false,
            show_tool_rail: startup_rail,
            studio_tabs_mode: startup_tabs_mode,
            active_studio_tab: KromaTab::AdvColor,
            ui_scale: startup_ui_scale,
            ui_scale_draft: startup_ui_scale,
            ui_scale_applied: 0.0,
            is_fullscreen: false,
            startup_maximize_step: 0,
            tool_options_popup_open: false,
            modules_window_open: false,
            recent_files: load_recent_files(),
            recent_gallery: RecentGalleryState::new(),
            dialog: ActiveDialog::None,
            history: History::new(32),
            registry,
            active_tool,
            brush,
            color_ui: ColorSelectorState::default(),
            canvas: CanvasState::default(),
            wheel: WheelState::default(),
            dock_state: startup_dock,
            workspaces,
            shortcuts: ShortcutMap::load(),
            shortcut_editor: ShortcutEditorState::default(),
            thumbs: LayerThumbCache::default(),
            brush_ui: BrushEngineUi::default(),
            scopes: ScopesState::default(),
            tablet: TabletMonitor::start(),
            live_filter: LiveFilterState::default(),
            ai: AiUiState::new(),
            gmic: GmicUiState::new(),
            ofx: OfxUiState::new(),
            save_job: SaveJobState::default(),
            icc_config,
            monitor_icc: None,
            os_icc_detected,
            icc_rev: 0,
            icc_last_error: None,
            show_rulers: true,
            show_guides: true,
            lock_guides: false,
            snap_to_guides: true,
            fast_scrub_preview: false,
            automation_cfg: load_automation_config(),
            automation_bridge: None,
            automation_autostart_done: false,
            automation_last_error: None,
            script_busy: None,
            script_rx: None,
            script_last_log: String::new(),
            last_win_title: String::new(),
            stylus_idle_scheduled: false,
            was_window_focused: true,
            status: "Kroma Studio ready — Drag & drop one or more images to open!".into(),
            theme_applied: false,
        };
        app.reload_monitor_icc();
        app.sync_dock_for_studio_tabs_mode();
        for arg in std::env::args().skip(1) {
            if !arg.starts_with('-') {
                let p = PathBuf::from(&arg);
                if p.is_file() {
                    app.load_from_path(&p);
                }
            }
        }
        app
    }

    fn reload_monitor_icc(&mut self) {
        self.icc_last_error = None;
        if !self.icc_config.enabled {
            self.monitor_icc = None;
            self.icc_rev = self.icc_rev.wrapping_add(1).max(1);
            return;
        }
        let custom = self.icc_config.custom_profile_path.trim();
        if !custom.is_empty() {
            match MonitorIccProfile::from_file(Path::new(custom)) {
                Ok(prof) => {
                    self.monitor_icc = Some(Arc::new(prof));
                }
                Err(e) => {
                    self.monitor_icc = None;
                    self.icc_last_error = Some(e);
                }
            }
        } else if self.icc_config.auto_detect_os {
            self.monitor_icc = self.os_icc_detected.clone();
        } else {
            self.monitor_icc = None;
        }
        self.icc_rev = self.icc_rev.wrapping_add(1).max(1);
    }

    fn record_recent(&mut self, path: &Path) {
        let p = path.to_path_buf();
        self.recent_files.retain(|x| x != &p);
        self.recent_files.insert(0, p);
        if self.recent_files.len() > 40 {
            self.recent_files.truncate(40);
        }
        save_recent_files(&self.recent_files);
    }

    fn remove_recent(&mut self, path: &Path) {
        self.recent_files.retain(|x| x != path);
        save_recent_files(&self.recent_files);
    }

    fn has_any_dirty_doc(&self) -> bool {
        (self.doc.is_some() && self.doc_dirty) || self.background_docs.iter().any(|d| d.dirty)
    }

    fn total_open_docs(&self) -> usize {
        self.doc.is_some() as usize + self.background_docs.len()
    }

    fn stash_active_doc_to_background(&mut self) {
        if let (Some(id), Some(doc)) = (self.active_doc_id.take(), self.doc.take()) {
            let entry = OpenDoc {
                id,
                doc,
                project_path: self.project_path.take(),
                dirty: self.doc_dirty,
                history: std::mem::replace(&mut self.history, History::new(32)),
                canvas: std::mem::take(&mut self.canvas),
                thumbs: std::mem::take(&mut self.thumbs),
                scopes: std::mem::take(&mut self.scopes),
            };
            self.doc_dirty = false;
            self.background_docs.push(entry);
        }
    }

    /// O(1) zero-copy switch to an already-open document tab!
    fn activate_doc(&mut self, target_id: u64) {
        if self.active_doc_id == Some(target_id) {
            return;
        }
        let Some(pos) = self.background_docs.iter().position(|d| d.id == target_id) else {
            return;
        };
        self.stash_active_doc_to_background();
        let next = self.background_docs.remove(pos);
        self.active_doc_id = Some(next.id);
        self.doc = Some(next.doc);
        self.project_path = next.project_path;
        self.doc_dirty = next.dirty;
        self.history = next.history;
        self.canvas = next.canvas;
        self.thumbs = next.thumbs;
        self.scopes = next.scopes;
        self.live_filter.cached_small_src = None;
        if self.ofx.live_preview_enabled {
            self.ofx.preview_dirty = true;
        }
    }

    /// Opens a new document as its own dockable tab while keeping ALL other open images intact!
    fn open_new_document(&mut self, doc: Document, project_path: Option<PathBuf>, status_msg: String) {
        self.stash_active_doc_to_background();
        let new_id = self.next_doc_id;
        self.next_doc_id += 1;

        self.active_doc_id = Some(new_id);
        self.doc = Some(doc);
        self.project_path = project_path;
        self.doc_dirty = false;
        self.reset_after_load();

        let new_tab = KromaTab::Document(new_id);
        if let Some(loc) = self.dock_state.find_tab(&KromaTab::Canvas) {
            // Replace the Empty Canvas placeholder cleanly in-place!
            if let Some(leaf) = self.dock_state[loc.surface][loc.node].get_leaf_mut() {
                if let Some(slot) = leaf.tabs_mut().iter_mut().find(|t| **t == KromaTab::Canvas) {
                    *slot = new_tab;
                }
            }
            if let Some(loc2) = self.dock_state.find_tab(&new_tab) {
                let _ = self.dock_state.set_active_tab(loc2);
            }
        } else {
            // Append next to existing open document tab in the same canvas leaf!
            let existing_loc = self
                .background_docs
                .last()
                .and_then(|d| self.dock_state.find_tab(&KromaTab::Document(d.id)));
            if let Some(loc) = existing_loc {
                if let Some(leaf) = self.dock_state[loc.surface][loc.node].get_leaf_mut() {
                    leaf.append_tab(new_tab);
                }
                if let Some(loc2) = self.dock_state.find_tab(&new_tab) {
                    let _ = self.dock_state.set_active_tab(loc2);
                }
            } else {
                self.dock_state.push_to_focused_leaf(new_tab);
            }
        }
        self.status = status_msg;
    }

    fn close_active_image_now(&mut self) {
        let Some(closing_id) = self.active_doc_id.take() else {
            return;
        };
        let closing_tab = KromaTab::Document(closing_id);
        let next_bg = self.background_docs.pop();

        if let Some(loc) = self.dock_state.find_tab(&closing_tab) {
            if next_bg.is_none() {
                // Replace the last document tab with Empty Canvas so the canvas area never disappears!
                if let Some(leaf) = self.dock_state[loc.surface][loc.node].get_leaf_mut() {
                    if let Some(slot) = leaf.tabs_mut().iter_mut().find(|t| **t == closing_tab) {
                        *slot = KromaTab::Canvas;
                    }
                }
            } else {
                self.dock_state.remove_tab(loc);
            }
        }

        if let Some(next) = next_bg {
            self.active_doc_id = Some(next.id);
            let title = next.doc.title.clone();
            self.doc = Some(next.doc);
            self.project_path = next.project_path;
            self.doc_dirty = next.dirty;
            self.history = next.history;
            self.canvas = next.canvas;
            self.thumbs = next.thumbs;
            self.scopes = next.scopes;
            self.live_filter.cached_small_src = None;
            if let Some(loc) = self.dock_state.find_tab(&KromaTab::Document(next.id)) {
                let _ = self.dock_state.set_active_tab(loc);
            }
            self.status = format!("Closed image — switched to '{title}'.");
        } else {
            self.doc = None;
            self.project_path = None;
            self.doc_dirty = false;
            self.reset_after_load();
            self.ensure_tab_open(KromaTab::Canvas);
            self.status = "Closed image — Canvas ready. Drag & drop a photo or .kra to open!".into();
        }
    }

    fn request_close_doc(&mut self, target_id: u64) {
        self.activate_doc(target_id);
        self.request_close_active_image();
    }

    fn request_close_active_image(&mut self) {
        if self.doc.is_none() {
            return;
        }
        if self.doc_dirty {
            self.dialog = ActiveDialog::ConfirmCloseImage;
        } else {
            self.close_active_image_now();
        }
    }

    /// 1-Click Side-by-Side Split Canvas View for comparing & color-matching two open images!
    fn split_canvas_side_by_side(&mut self) {
        let Some(cur_id) = self.active_doc_id else {
            self.status = "Open at least two images to split the canvas side-by-side.".into();
            return;
        };
        let Some(other_id) = self.background_docs.last().map(|d| d.id) else {
            self.status = "Open a second image (File → Open or Drag & Drop) to split side-by-side!".into();
            return;
        };
        let cur_tab = KromaTab::Document(cur_id);
        let other_tab = KromaTab::Document(other_id);
        if let Some(other_loc) = self.dock_state.find_tab(&other_tab) {
            if let Some(cur_loc) = self.dock_state.find_tab(&cur_tab) {
                if other_loc.surface == cur_loc.surface && other_loc.node == cur_loc.node {
                    self.dock_state.remove_tab(other_loc);
                    if let Some(cur_loc2) = self.dock_state.find_tab(&cur_tab) {
                        self.dock_state[cur_loc2.surface].split_right(cur_loc2.node, 0.5, vec![other_tab]);
                        self.status = "Split canvas side-by-side! Drag any image tab to rearrange or add more splits.".into();
                        return;
                    }
                } else {
                    self.status = "Images are already displayed in separate canvas panes! Drag tabs to rearrange.".into();
                    return;
                }
            }
        }
    }

    /// Applies a workspace preset or saved layout while preserving all currently open image tabs!
    fn apply_workspace_layout(&mut self, mut layout: DockState<KromaTab>, rail: bool, name: &str) {
        let mut open_ids: Vec<u64> = self.background_docs.iter().map(|d| d.id).collect();
        if let Some(aid) = self.active_doc_id {
            open_ids.push(aid);
        }
        if !open_ids.is_empty() {
            if let Some(loc) = layout.find_tab(&KromaTab::Canvas) {
                if let Some(leaf) = layout[loc.surface][loc.node].get_leaf_mut() {
                    if let Some(pos) = leaf.tabs().iter().position(|t| *t == KromaTab::Canvas) {
                        leaf.tabs_mut()[pos] = KromaTab::Document(open_ids[0]);
                        for &extra_id in &open_ids[1..] {
                            leaf.append_tab(KromaTab::Document(extra_id));
                        }
                    }
                }
                if let Some(aid) = self.active_doc_id {
                    if let Some(loc2) = layout.find_tab(&KromaTab::Document(aid)) {
                        let _ = layout.set_active_tab(loc2);
                    }
                }
            }
        }
        self.dock_state = layout;
        self.sync_dock_for_studio_tabs_mode();
        self.show_tool_rail = rail;
        self.workspaces.active_name = name.to_string();
        self.workspaces.save_last_session(
            &self.dock_state,
            self.show_tool_rail,
            self.studio_tabs_mode,
            self.ui_scale,
        );
    }

    fn open_file_dialog(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter(
                "Projects & Photos",
                &["kra", "ora", "png", "jpg", "jpeg", "tif", "tiff", "webp"],
            )
            .add_filter("Krita / OpenRaster (.kra, .ora)", &["kra", "ora"])
            .add_filter("Images (8/16-bit PNG, TIFF, JPG, WebP)", &["png", "jpg", "jpeg", "tif", "tiff", "webp"])
            .pick_files()
        {
            for path in paths {
                self.load_from_path(&path);
            }
        }
    }

    fn save_openraster_dialog(&mut self) {
        let Some(ref doc) = self.doc else { return };
        let stem = Path::new(&doc.title)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("kroma_project");
        let default_name = format!("{stem}.ora");
        let mut dlg = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("OpenRaster Multi-Layer (.ora)", &["ora"]);
        if let Some(dir) = self.project_path.as_ref().and_then(|p| p.parent()) {
            dlg = dlg.set_directory(dir);
        }
        if let Some(mut path) = dlg.save_file() {
            if path.extension().is_none() {
                path.set_extension("ora");
            }
            match mod_kra::save_ora(&path, doc) {
                Ok(_) => {
                    self.record_recent(&path);
                    self.status = format!("Saved OpenRaster (.ora) for GIMP/Krita/MyPaint: {}", path.display());
                }
                Err(e) => {
                    log_kroma_error("save_ora", &format!("{}: {e}", path.display()));
                    self.status = format!("Save .ora failed: {e}");
                }
            }
        }
    }

    /// Zero-CPU auto-reload for Linked File Layers — runs ONLY when Kroma regains window focus!
    fn check_auto_reload_file_layers(&mut self) {
        let Some(ref mut doc) = self.doc else { return };
        let (dw, dh, depth) = (doc.width, doc.height, doc.depth);
        let mut reloaded_names: Vec<String> = Vec::new();
        for layer in &mut doc.layers {
            if let kroma_core::LayerKind::File(ref mut spec) = layer.kind {
                if !spec.auto_reload {
                    continue;
                }
                let mtime = mod_kra::file_mtime_secs(Path::new(&spec.path));
                if mtime > 0 && mtime != spec.last_mtime_secs {
                    if let Ok(new_px) = mod_kra::render_file_layer(spec, dw, dh, depth) {
                        layer.pixels = new_px;
                        layer.layer_rev = layer.layer_rev.wrapping_add(1);
                        reloaded_names.push(layer.name.clone());
                    }
                }
            }
        }
        if !reloaded_names.is_empty() {
            doc.bump_revision();
            self.canvas.dirty_composite = true;
            self.status = format!("↻ Auto-reloaded linked file layer(s): {}", reloaded_names.join(", "));
        }
    }

    fn load_from_path(&mut self, path: &Path) {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if ext == "kra" {
            match mod_kra::load_kra(path) {
                Ok(doc) => {
                    let (w, h, n, d_lbl) = (doc.width, doc.height, doc.layers.len(), doc.depth.short_label());
                    let title = doc.title.clone();
                    self.record_recent(path);
                    self.open_new_document(
                        doc,
                        Some(path.to_path_buf()),
                        format!("Opened project {title} ({w}×{h}, {n} layers · {d_lbl})."),
                    );
                }
                Err(e) => {
                    log_kroma_error("open_kra", &format!("{}: {e}", path.display()));
                    self.status = format!("Could not open .kra: {e} (logged in Settings → Error Log)");
                }
            }
            return;
        }
        if ext == "ora" {
            match mod_kra::load_ora(path) {
                Ok(doc) => {
                    let (w, h, n) = (doc.width, doc.height, doc.layers.len());
                    let title = doc.title.clone();
                    self.record_recent(path);
                    self.open_new_document(
                        doc,
                        None,
                        format!("Opened OpenRaster {title} ({w}×{h}, {n} layers)."),
                    );
                }
                Err(e) => {
                    log_kroma_error("open_ora", &format!("{}: {e}", path.display()));
                    self.status = format!("Could not open .ora: {e} (logged in Settings → Error Log)");
                }
            }
            return;
        }

        match load_image_with_metadata(path) {
            Ok((dyn_img, metadata)) => {
                let title = path.file_name().and_then(|s| s.to_str()).unwrap_or("Photo").to_string();
                let is_16bit = matches!(
                    dyn_img,
                    image::DynamicImage::ImageLuma16(_)
                        | image::DynamicImage::ImageLumaA16(_)
                        | image::DynamicImage::ImageRgb16(_)
                        | image::DynamicImage::ImageRgba16(_)
                );
                let img = if is_16bit {
                    let rgba16 = dyn_img.to_rgba16();
                    let (w, h) = rgba16.dimensions();
                    RgbaImage::from_rgba16(w, h, &rgba16.into_raw())
                } else {
                    let rgba = dyn_img.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    RgbaImage { width: w, height: h, data: rgba.into_raw(), f32_data: None }
                };
                let (w, h) = (img.width, img.height);
                let mut doc = Document::from_image(title.clone(), img);
                let badge = metadata.short_camera_badge();
                doc.metadata = metadata;
                let d_lbl = doc.depth.short_label();
                self.record_recent(path);
                let open_msg = match badge {
                    Some(b) => format!("Opened {title} ({w}×{h} · {d_lbl} · {b})."),
                    None => format!("Opened {title} ({w}×{h} · {d_lbl})."),
                };
                self.open_new_document(doc, None, open_msg);
            }
            Err(e) => self.status = format!("Could not open image: {e}"),
        }
    }

    fn insert_image_as_layer(&mut self, path: &Path) {
        let Some(ref mut doc) = self.doc else {
            self.load_from_path(path);
            return;
        };
        match load_image_with_metadata(path) {
            Ok((dyn_img, _)) => {
                let rgba = dyn_img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let mut img = RgbaImage { width: w, height: h, data: rgba.into_raw(), f32_data: None };
                if w != doc.width || h != doc.height {
                    img = img.resize_bilinear(doc.width, doc.height);
                }
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("Dropped Layer").to_string();
                self.history.push("Insert Dropped Layer", doc);
                doc.add_layer(name.clone(), img);
                self.doc_dirty = true;
                self.canvas.dirty_composite = true;
                self.status = format!("Inserted '{name}' as new layer.");
            }
            Err(e) => self.status = format!("Could not insert layer: {e}"),
        }
    }

    fn reset_after_load(&mut self) {
        self.history = History::new(32);
        self.thumbs.clear();
        self.canvas.clear_preview();
        self.canvas.clear_ai_remove_mask();
        self.canvas.sam_points.clear();
        self.canvas.clone_source = None;
        self.canvas.clone_offset = None;
        self.canvas.transform.reset();
        self.canvas.liquify.reset();
        self.canvas.crop.rect = None;
        self.canvas.select.contour_frames = [None, None, None, None];
        self.canvas.select.contour_dirty = false;
        self.canvas.dirty_composite = true;
        self.canvas.dirty_rect = None;
        self.canvas.did_modify_doc = false;
        self.canvas.initialized_fit = false;
        self.live_filter.cached_small_src = None;
        self.live_filter.preview_enabled = false;
        self.ofx.cached_small_src = None;
        self.ofx.live_preview_enabled = false;
        self.ofx.preview_dirty = false;
    }

    fn start_async_save_kra(&mut self, path: PathBuf, post: SavePostAction) -> bool {
        if self.save_job.busy {
            self.status = "Already saving .kra project — please wait…".into();
            return false;
        }
        let Some(ref doc) = self.doc else {
            return false;
        };
        let doc_snap = doc.clone();
        let layer_count = doc_snap.layers.len();
        let depth_label = doc_snap.depth.short_label();
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("project.kra")
            .to_string();

        let (tx, rx) = mpsc::channel();
        self.save_job = SaveJobState {
            busy: true,
            filename: fname.clone(),
            progress: 0.02,
            stage: "Preparing .kra layers…".into(),
            rx: Some(rx),
        };
        self.status = format!("💾 Saving {fname}…");

        std::thread::spawn(move || {
            let tx_prog = tx.clone();
            let save_res = mod_kra::save_kra_with_progress(&path, &doc_snap, |p, stage| {
                let _ = tx_prog.send(SaveJobMsg::Progress(p, stage.to_string()));
            });
            let res = save_res.map(|_| std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0));
            let _ = tx.send(SaveJobMsg::Finished {
                path,
                layer_count,
                depth_label,
                post,
                res,
            });
        });
        true
    }

    fn save_project(&mut self) -> bool {
        self.save_project_with_post(SavePostAction::None)
    }

    fn save_project_with_post(&mut self, post: SavePostAction) -> bool {
        if self.doc.is_none() {
            return false;
        }
        if let Some(path) = self.project_path.clone() {
            self.start_async_save_kra(path, post)
        } else {
            self.save_project_as_dialog_with_post(post)
        }
    }

    fn save_project_as_dialog(&mut self) -> bool {
        self.save_project_as_dialog_with_post(SavePostAction::None)
    }

    fn save_project_as_dialog_with_post(&mut self, post: SavePostAction) -> bool {
        let Some(ref doc) = self.doc else {
            return false;
        };
        let default_name = {
            let stem = Path::new(&doc.title).file_stem().and_then(|s| s.to_str()).unwrap_or("kroma_project");
            format!("{stem}.kra")
        };
        let mut dlg = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("Krita Project (.kra)", &["kra"]);
        if let Some(dir) = self.project_path.as_ref().and_then(|p| p.parent()) {
            dlg = dlg.set_directory(dir);
        }
        if let Some(mut path) = dlg.save_file() {
            if path.extension().is_none() {
                path.set_extension("kra");
            }
            return self.start_async_save_kra(path, post);
        }
        false
    }

    fn poll_save_job(&mut self, ctx: &egui::Context) {
        if !self.save_job.busy {
            return;
        }
        let mut finished_msg: Option<SaveJobMsg> = None;
        if let Some(ref rx) = self.save_job.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    SaveJobMsg::Progress(p, stage) => {
                        self.save_job.progress = p.clamp(0.0, 1.0);
                        self.save_job.stage = stage;
                    }
                    fin @ SaveJobMsg::Finished { .. } => {
                        finished_msg = Some(fin);
                        break;
                    }
                }
            }
        }
        if let Some(SaveJobMsg::Finished { path, layer_count, depth_label, post, res }) = finished_msg {
            self.save_job.busy = false;
            self.save_job.rx = None;
            self.save_job.progress = 1.0;
            match res {
                Ok(bytes) => {
                    if let Some(ref mut d) = self.doc {
                        if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                            d.title = name.to_string();
                        }
                    }
                    self.project_path = Some(path.clone());
                    self.doc_dirty = false;
                    self.record_recent(&path);
                    let size_str = if bytes >= 1024 * 1024 {
                        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
                    } else {
                        format!("{:.1} KB", bytes as f64 / 1024.0)
                    };
                    self.status = format!(
                        "Saved .kra project ({layer_count} layers · {depth_label} · {size_str}): {}",
                        path.display()
                    );
                    match post {
                        SavePostAction::CloseApp => {
                            self.allow_close = true;
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        SavePostAction::CloseImage => self.close_active_image_now(),
                        SavePostAction::None => {}
                    }
                }
                Err(e) => {
                    log_kroma_error("save_kra", &format!("{}: {e}", path.display()));
                    self.status = format!("Save .kra failed: {e}");
                }
            }
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn export_image_dialog(&mut self) {
        let Some(ref doc) = self.doc else {
            return;
        };
        let orig_ext = Path::new(&doc.title)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        let format = match orig_ext.as_deref() {
            Some("png") => ExportFormat::Png,
            Some("tif" | "tiff") => ExportFormat::Tiff,
            Some("webp") => ExportFormat::Webp,
            _ => ExportFormat::Jpeg,
        };
        let stem = Path::new(&doc.title)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Untitled")
            .to_string();
        self.dialog = ActiveDialog::ExportImage {
            stem,
            format,
            jpeg_quality: 95,
            jpeg_matte: JpegMatte::White,
            png_compress: PngCompress::Balanced,
            use_16bit: doc.depth.is_high_bit(),
            include_exif: doc.metadata.has_exif_or_text(),
            strip_gps: false,
        };
    }

    #[allow(clippy::too_many_arguments)]
    fn perform_export(
        &mut self,
        stem: &str,
        format: ExportFormat,
        jpeg_quality: u8,
        jpeg_matte: JpegMatte,
        png_compress: PngCompress,
        use_16bit: bool,
        include_exif: bool,
        strip_gps: bool,
    ) {
        let Some(ref doc) = self.doc else {
            return;
        };
        let clean_stem = if stem.trim().is_empty() { "Untitled" } else { stem.trim() };
        let default_name = format!("{clean_stem}.{}", format.ext());

        let mut dlg = rfd::FileDialog::new().set_file_name(&default_name);
        // Put the chosen format first in the OS save filter list!
        dlg = match format {
            ExportFormat::Jpeg => dlg
                .add_filter("JPEG Image", &["jpg", "jpeg"])
                .add_filter("PNG Image", &["png"])
                .add_filter("TIFF Image", &["tif", "tiff"])
                .add_filter("WebP Image", &["webp"]),
            ExportFormat::Png => dlg
                .add_filter("PNG Image", &["png"])
                .add_filter("JPEG Image", &["jpg", "jpeg"])
                .add_filter("TIFF Image", &["tif", "tiff"])
                .add_filter("WebP Image", &["webp"]),
            ExportFormat::Tiff => dlg
                .add_filter("TIFF Image", &["tif", "tiff"])
                .add_filter("PNG Image", &["png"])
                .add_filter("JPEG Image", &["jpg", "jpeg"])
                .add_filter("WebP Image", &["webp"]),
            ExportFormat::Webp => dlg
                .add_filter("WebP Image", &["webp"])
                .add_filter("PNG Image", &["png"])
                .add_filter("JPEG Image", &["jpg", "jpeg"])
                .add_filter("TIFF Image", &["tif", "tiff"]),
        };
        if let Some(dir) = self.project_path.as_ref().and_then(|p| p.parent()) {
            dlg = dlg.set_directory(dir);
        }

        if let Some(mut path) = dlg.save_file() {
            if path.extension().is_none() {
                path.set_extension(format.ext());
            }
            let comp = doc.composite();
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or(format.ext())
                .to_ascii_lowercase();
            let eff_fmt = match ext.as_str() {
                "jpg" | "jpeg" => ExportFormat::Jpeg,
                "png" => ExportFormat::Png,
                "tif" | "tiff" => ExportFormat::Tiff,
                "webp" => ExportFormat::Webp,
                _ => format,
            };

            let export_exif = if include_exif {
                doc.metadata.build_export_exif(comp.width, comp.height, strip_gps)
            } else {
                None
            };
            let export_icc = doc.metadata.icc_profile.clone();
            let exif_tag = if export_exif.is_some() {
                if strip_gps { " + EXIF (GPS stripped)" } else { " + EXIF" }
            } else {
                ""
            };

            let write_res: Result<String, String> = match eff_fmt {
                ExportFormat::Jpeg => {
                    use image::ImageEncoder;
                    let matte = jpeg_matte.rgb();
                    let px_count = (comp.width as usize) * (comp.height as usize);
                    let mut rgb = Vec::with_capacity(px_count * 3);
                    for px in comp.data.chunks_exact(4) {
                        let a = px[3] as u32;
                        let inv = 255 - a;
                        rgb.push(((px[0] as u32 * a + matte[0] * inv + 127) / 255) as u8);
                        rgb.push(((px[1] as u32 * a + matte[1] * inv + 127) / 255) as u8);
                        rgb.push(((px[2] as u32 * a + matte[2] * inv + 127) / 255) as u8);
                    }
                    let q = jpeg_quality.clamp(10, 100);
                    std::fs::File::create(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|file| {
                            let mut writer = std::io::BufWriter::new(file);
                            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, q);
                            if let Some(exif) = export_exif {
                                let _ = enc.set_exif_metadata(exif);
                            }
                            if let Some(icc) = export_icc {
                                let _ = enc.set_icc_profile(icc);
                            }
                            enc.encode(&rgb, comp.width, comp.height, image::ExtendedColorType::Rgb8)
                                .map_err(|e| e.to_string())
                        })
                        .map(|_| format!("JPEG (Q{q}{exif_tag})"))
                }
                ExportFormat::Png => {
                    use image::ImageEncoder;
                    std::fs::File::create(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|file| {
                            let writer = std::io::BufWriter::new(file);
                            let mut enc = image::codecs::png::PngEncoder::new_with_quality(
                                writer,
                                png_compress.to_image_type(),
                                image::codecs::png::FilterType::Adaptive,
                            );
                            if let Some(exif) = export_exif {
                                let _ = enc.set_exif_metadata(exif);
                            }
                            if let Some(icc) = export_icc {
                                let _ = enc.set_icc_profile(icc);
                            }
                            if use_16bit {
                                let raw16 = comp.to_rgba16();
                                let mut be_bytes = Vec::with_capacity(raw16.len() * 2);
                                for v in raw16 {
                                    be_bytes.extend_from_slice(&v.to_be_bytes());
                                }
                                enc.write_image(&be_bytes, comp.width, comp.height, image::ExtendedColorType::Rgba16)
                                    .map_err(|e| e.to_string())
                            } else {
                                enc.write_image(&comp.data, comp.width, comp.height, image::ExtendedColorType::Rgba8)
                                    .map_err(|e| e.to_string())
                            }
                        })
                        .map(|_| format!("{} PNG{exif_tag}", if use_16bit { "16-bit" } else { "8-bit" }))
                }
                ExportFormat::Tiff => {
                    if use_16bit {
                        let raw16 = comp.to_rgba16();
                        match image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(comp.width, comp.height, raw16) {
                            Some(buf16) => buf16.save(&path).map(|_| "16-bit TIFF".into()).map_err(|e| e.to_string()),
                            None => Err("Failed to construct 16-bit TIFF buffer".into()),
                        }
                    } else {
                        match image::RgbaImage::from_raw(comp.width, comp.height, comp.data) {
                            Some(buf) => buf.save(&path).map(|_| "8-bit TIFF".into()).map_err(|e| e.to_string()),
                            None => Err("Failed to construct 8-bit TIFF buffer".into()),
                        }
                    }
                }
                ExportFormat::Webp => {
                    use image::ImageEncoder;
                    std::fs::File::create(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|file| {
                            let writer = std::io::BufWriter::new(file);
                            let mut enc = image::codecs::webp::WebPEncoder::new_lossless(writer);
                            if let Some(exif) = export_exif {
                                let _ = enc.set_exif_metadata(exif);
                            }
                            if let Some(icc) = export_icc {
                                let _ = enc.set_icc_profile(icc);
                            }
                            enc.write_image(&comp.data, comp.width, comp.height, image::ExtendedColorType::Rgba8)
                                .map_err(|e| e.to_string())
                        })
                        .map(|_| format!("WebP Lossless{exif_tag}"))
                }
            };

            match write_res {
                Ok(fmt_label) => {
                    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    let size_str = if bytes >= 1024 * 1024 {
                        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
                    } else {
                        format!("{:.1} KB", bytes as f64 / 1024.0)
                    };
                    self.record_recent(&path);
                    self.status = format!("Exported {fmt_label} ({size_str}) to {}", path.display());
                }
                Err(e) => {
                    if std::fs::metadata(&path).is_ok_and(|m| m.len() == 0) {
                        let _ = std::fs::remove_file(&path);
                    }
                    log_kroma_error("export", &format!("{}: {e}", path.display()));
                    self.status = format!("Export failed: {e}");
                }
            }
        }
    }

    fn ensure_tab_open(&mut self, tab: KromaTab) {
        if self.dock_state.find_tab(&tab).is_none() {
            self.dock_state.push_to_focused_leaf(tab);
        }
    }

    /// Converts the studio dock cleanly between `StudioTabsMode::SideRail` (1 single `StudioHub` header
    /// + Blender left vertical icon bar — zero duplicate top tabs!) and `StudioTabsMode::TopCompact`
    /// (individual draggable top tabs with 2 full-size labels + crisp vector icons for the rest!).
    fn sync_dock_for_studio_tabs_mode(&mut self) {
        match self.studio_tabs_mode {
            StudioTabsMode::SideRail => {
                // Remember whichever studio tab is currently active
                for &st in &KromaTab::STUDIO_GROUP {
                    if let Some(loc) = self.dock_state.find_tab(&st) {
                        if let Some(leaf) = self.dock_state[loc.surface][loc.node].get_leaf() {
                            if leaf.tabs().get(leaf.active.0) == Some(&st) {
                                self.active_studio_tab = st;
                                break;
                            }
                        }
                    }
                }
                if self.dock_state.find_tab(&KromaTab::StudioHub).is_none() {
                    if let Some(loc) = KromaTab::STUDIO_GROUP
                        .iter()
                        .find_map(|t| self.dock_state.find_tab(t))
                    {
                        if let Some(leaf) = self.dock_state[loc.surface][loc.node].get_leaf_mut() {
                            if let Some(slot) = leaf.tabs_mut().iter_mut().find(|t| t.is_studio_member()) {
                                *slot = KromaTab::StudioHub;
                            }
                        }
                    }
                }
                // Remove duplicate sibling studio tabs from the top bar so ONLY the single StudioHub tab sits on top!
                self.dock_state.retain_tabs(|t| !t.is_studio_member());
                if let Some(loc) = self.dock_state.find_tab(&KromaTab::StudioHub) {
                    let _ = self.dock_state.set_active_tab(loc);
                }
            }
            StudioTabsMode::TopCompact => {
                if let Some(loc) = self.dock_state.find_tab(&KromaTab::StudioHub) {
                    if let Some(leaf) = self.dock_state[loc.surface][loc.node].get_leaf_mut() {
                        if let Some(slot) = leaf.tabs_mut().iter_mut().find(|t| **t == KromaTab::StudioHub) {
                            *slot = KromaTab::STUDIO_GROUP[0];
                        }
                        for &st in &KromaTab::STUDIO_GROUP[1..] {
                            if !leaf.tabs().contains(&st) {
                                leaf.append_tab(st);
                            }
                        }
                    }
                }
                if let Some(loc) = self.dock_state.find_tab(&self.active_studio_tab) {
                    let _ = self.dock_state.set_active_tab(loc);
                }
            }
        }
    }

    fn set_studio_tabs_mode(&mut self, mode: StudioTabsMode) {
        if self.studio_tabs_mode != mode {
            self.studio_tabs_mode = mode;
            self.sync_dock_for_studio_tabs_mode();
            self.workspaces.studio_tabs_mode = mode;
            let _ = self.workspaces.save_to_disk();
            self.status = match mode {
                StudioTabsMode::SideRail => "Studio Tabs: Blender-style Side Icon Bar (zero duplicate top tabs).".into(),
                StudioTabsMode::TopCompact => "Studio Tabs: Top Bar (full active tabs + compact vector icon tabs).".into(),
            };
        }
    }

    fn focus_or_open_tab(&mut self, tab: KromaTab) {
        if self.studio_tabs_mode == StudioTabsMode::SideRail && tab.is_studio_member() {
            self.active_studio_tab = tab;
            if let Some(loc) = self.dock_state.find_tab(&KromaTab::StudioHub) {
                let _ = self.dock_state.set_active_tab(loc);
            } else {
                self.dock_state.push_to_focused_leaf(KromaTab::StudioHub);
            }
            return;
        }
        if let Some(loc) = self.dock_state.find_tab(&tab) {
            let _ = self.dock_state.set_active_tab(loc);
        } else {
            let sibling_group: &[KromaTab] = match tab {
                KromaTab::BrushPresets | KromaTab::Layers => &[KromaTab::Layers, KromaTab::BrushPresets],
                _ => &KromaTab::STUDIO_GROUP,
            };
            if let Some(loc) = sibling_group.iter().find_map(|s| self.dock_state.find_tab(s)) {
                if let Some(leaf) = self.dock_state[loc.surface][loc.node].get_leaf_mut() {
                    leaf.append_tab(tab);
                }
                if let Some(new_loc) = self.dock_state.find_tab(&tab) {
                    let _ = self.dock_state.set_active_tab(new_loc);
                }
            } else {
                self.dock_state.push_to_focused_leaf(tab);
            }
        }
    }

    fn select_tool_by_id(&mut self, id: &str) {
        if let Some(idx) = self.registry.find_tool_by_id(id) {
            self.active_tool = idx;
            let def = self.registry.tools[idx].module.default_params();
            self.brush.radius = def.radius;
            self.brush.hardness = def.hardness;
            self.brush.opacity = def.opacity;
            self.brush.edge_protect = def.edge_protect;
            let m = self.registry.tools[idx].module.meta();
            self.status = format!("{} — {}", m.name, m.description);
        }
    }

    fn update_live_filter_preview(&mut self) {
        let Some(ref doc) = self.doc else {
            if self.canvas.preview_active {
                self.canvas.clear_preview();
            }
            return;
        };
        if !self.live_filter.preview_enabled {
            // Do NOT wipe an active OpenFX live preview!
            if self.canvas.preview_active && !self.ofx.live_preview_enabled {
                self.canvas.clear_preview();
            }
            return;
        }
        let idx = self.live_filter.selected_idx;
        let Some(rf) = self.registry.filters.get(idx).filter(|f| f.enabled) else {
            self.canvas.clear_preview();
            return;
        };
        if !rf.module.supports_live_preview() {
            if self.canvas.preview_active {
                self.canvas.clear_preview();
            }
            return;
        }

        let needs_recompute = !self.canvas.preview_active
            || self.live_filter.last_preview_idx != Some(idx)
            || self.live_filter.last_preview_doc_rev != doc.revision
            || self.live_filter.last_preview_values.as_ref() != Some(&rf.values);

        if !needs_recompute {
            return;
        }

        let (small_src, small_mask) = match &self.live_filter.cached_small_src {
            Some((rev, img, m)) if *rev == doc.revision => (img.clone(), m.clone()),
            _ => {
                let comp = doc.composite();
                let max_d = comp.width.max(comp.height);
                let (s_img, s_mask) = if max_d > 1100 {
                    let scale = 1100.0 / max_d as f32;
                    let sw = ((comp.width as f32 * scale).round() as u32).max(16);
                    let sh = ((comp.height as f32 * scale).round() as u32).max(16);
                    let m = doc.active_mask_f32().map(|full| {
                        kroma_core::bilinear_mask(&full, comp.width as usize, comp.height as usize, sw as usize, sh as usize)
                    });
                    (comp.resize_bilinear(sw, sh), m)
                } else {
                    (comp, doc.active_mask_f32())
                };
                self.live_filter.cached_small_src = Some((doc.revision, s_img.clone(), s_mask.clone()));
                (s_img, s_mask)
            }
        };

        let preview_img = rf.module.preview(&small_src, small_mask.as_deref(), &rf.values);
        self.canvas.set_preview(rf.module.meta().name, preview_img);
        self.live_filter.last_preview_idx = Some(idx);
        self.live_filter.last_preview_doc_rev = doc.revision;
        self.live_filter.last_preview_values = Some(rf.values.clone());
    }

    fn apply_selected_filter(&mut self) {
        let Some(ref mut doc) = self.doc else { return };
        let idx = self.live_filter.selected_idx;
        if let Some(rf) = self.registry.filters.get(idx).filter(|f| f.enabled) {
            self.history.push(rf.module.meta().name, doc);
            let old_dims = (doc.width, doc.height);
            match rf.module.apply(doc, &rf.values) {
                Ok(msg) => {
                    self.status = msg;
                    self.doc_dirty = true;
                    self.canvas.clear_preview();
                    self.live_filter.preview_enabled = false;
                    self.canvas.dirty_composite = true;
                    if (doc.width, doc.height) != old_dims {
                        self.canvas.initialized_fit = false;
                    }
                }
                Err(e) => self.status = format!("Filter error: {e}"),
            }
        }
    }

    fn poll_ai_job(&mut self) {
        let Some(ref rx) = self.ai.rx else { return };
        if let Ok(outcome) = rx.try_recv() {
            self.ai.rx = None;
            self.ai.busy_label = None;
            let Some(ref mut doc) = self.doc else { return };
            match outcome {
                AiJobOutcome::SubjectMask { mask, msg } => {
                    self.history.push("AI Subject Mask", doc);
                    if let Some(l) = doc.active_layer_mut() {
                        l.mask = Some(mask);
                    }
                    doc.bump_revision();
                    self.doc_dirty = true;
                    self.canvas.dirty_composite = true;
                    self.status = msg;
                }
                AiJobOutcome::BackdropClean { bg, mask, msg } => {
                    self.history.push("AI Studio Backdrop Clean", doc);
                    let idx = doc.add_layer("AI Clean Studio Backdrop", bg);
                    if let Some(l) = doc.layers.get_mut(idx) {
                        l.mask = Some(mask);
                    }
                    doc.bump_revision();
                    self.doc_dirty = true;
                    self.canvas.dirty_composite = true;
                    self.status = msg;
                }
                AiJobOutcome::LamaRemoved { img, msg } => {
                    self.history.push("Big-LaMa AI Remove", doc);
                    doc.add_layer("AI Removed Clutter", img);
                    self.doc_dirty = true;
                    self.canvas.clear_ai_remove_mask();
                    self.canvas.dirty_composite = true;
                    self.status = msg;
                }
                AiJobOutcome::SamMask { mask, msg } => {
                    self.history.push("SAM 2.1 Click Mask", doc);
                    if let Some(l) = doc.active_layer_mut() {
                        l.mask = Some(mask);
                    }
                    doc.bump_revision();
                    self.doc_dirty = true;
                    self.canvas.sam_points.clear();
                    self.canvas.dirty_composite = true;
                    self.status = msg;
                }
                AiJobOutcome::Error(e) => self.status = format!("AI Error: {e}"),
            }
        }
    }

    fn start_automation_bridge(&mut self, ctx: &egui::Context) -> bool {
        if self.automation_bridge.is_some() {
            return true;
        }
        let port = self.automation_cfg.port.max(1024);
        match AutomationBridge::start(port, Some(ctx.clone())) {
            Ok(bridge) => {
                let p = bridge.port;
                self.automation_bridge = Some(bridge);
                self.automation_last_error = None;
                self.status = format!(
                    "Automation & MCP Bridge live on http://127.0.0.1:{p} (Python SDK + AI Agents ready!)"
                );
                true
            }
            Err(e) => {
                self.automation_last_error = Some(e.clone());
                self.status = format!("Automation Bridge failed to start: {e}");
                false
            }
        }
    }

    fn stop_automation_bridge(&mut self) {
        if let Some(bridge) = self.automation_bridge.take() {
            bridge.stop();
            self.status = "Stopped Automation & MCP Bridge.".into();
        }
    }

    fn run_python_script(&mut self, path: PathBuf, ctx: &egui::Context) {
        if self.script_busy.is_some() {
            self.status = "Wait for the current Python script to finish.".into();
            return;
        }
        let _ = install_python_sdk_and_starters();
        if self.automation_bridge.is_none() && !self.start_automation_bridge(ctx) {
            return;
        }
        let port = self
            .automation_bridge
            .as_ref()
            .map(|b| b.port)
            .unwrap_or(self.automation_cfg.port);
        let sdir = scripts_dir();
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("script.py")
            .to_string();
        let (tx, rx) = mpsc::channel();
        self.script_busy = Some(label.clone());
        self.script_rx = Some(rx);
        self.status = format!("Running Python script '{label}'…");
        let ctx_c = ctx.clone();

        std::thread::spawn(move || {
            let mut cmd = std::process::Command::new("python3");
            cmd.arg(&path)
                .env("KROMA_BRIDGE_PORT", port.to_string())
                .env("PYTHONPATH", &sdir);
            let res = match cmd.output() {
                Ok(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if out.status.success() {
                        Ok(if stdout.is_empty() {
                            "(Script completed with no output)".into()
                        } else {
                            stdout
                        })
                    } else {
                        Err(if stderr.is_empty() {
                            format!("Exited with status {}", out.status)
                        } else {
                            stderr
                        })
                    }
                }
                Err(e) => Err(format!("Could not launch python3: {e}")),
            };
            let _ = tx.send((label, res));
            ctx_c.request_repaint();
        });
    }

    fn poll_script_job(&mut self) {
        let finished = match &self.script_rx {
            Some(rx) => rx.try_recv().ok(),
            None => None,
        };
        if let Some((label, res)) = finished {
            self.script_rx = None;
            self.script_busy = None;
            match res {
                Ok(out) => {
                    self.script_last_log = format!("[{label}] OK\n{out}");
                    let first_line = out.lines().next().unwrap_or("Done");
                    self.status = format!("Script '{label}': {first_line}");
                }
                Err(err) => {
                    self.script_last_log = format!("[{label}] ERROR\n{err}");
                    log_kroma_error(&format!("python:{label}"), &err);
                    self.status = format!("Script '{label}' failed — see Automation dialog / log.");
                }
            }
        }
    }

    fn poll_automation_bridge(&mut self, ctx: &egui::Context) {
        if !self.automation_autostart_done {
            self.automation_autostart_done = true;
            if self.automation_cfg.auto_start {
                self.start_automation_bridge(ctx);
            }
        }

        let mut pending = Vec::new();
        if let Some(ref bridge) = self.automation_bridge {
            while let Ok(cmd) = bridge.rx.try_recv() {
                pending.push(cmd);
            }
        }
        if pending.is_empty() {
            return;
        }

        for cmd in pending {
            let had_doc = self.doc.is_some();
            if cmd.method == "open_image" {
                let res = match cmd.params.get("path").and_then(|v| v.as_str()) {
                    Some(p_str) => {
                        let p = PathBuf::from(p_str);
                        if !p.exists() {
                            Err(format!("File does not exist: {p_str}"))
                        } else {
                            self.load_from_path(&p);
                            if let Some(ref d) = self.doc {
                                Ok(serde_json::json!({
                                    "ok": true,
                                    "title": d.title,
                                    "width": d.width,
                                    "height": d.height,
                                    "layers": d.layers.len()
                                }))
                            } else {
                                Err(self.status.clone())
                            }
                        }
                    }
                    None => Err("open_image requires 'path'".into()),
                };
                let _ = cmd.reply.send(res);
                continue;
            }

            let exec = execute_document_command(
                &cmd.method,
                &cmd.params,
                &mut self.doc,
                &mut self.history,
            );
            match exec {
                Ok((val, did_mutate)) => {
                    if !had_doc && self.doc.is_some() {
                        if let Some(new_doc) = self.doc.take() {
                            let title = new_doc.title.clone();
                            self.open_new_document(
                                new_doc,
                                None,
                                format!("Automation created '{title}'."),
                            );
                        }
                    } else if did_mutate {
                        self.doc_dirty = true;
                        self.canvas.dirty_composite = true;
                        self.live_filter.cached_small_src = None;
                        if self.ofx.live_preview_enabled {
                            self.ofx.preview_dirty = true;
                        }
                    }
                    let _ = cmd.reply.send(Ok(val));
                }
                Err(e) => {
                    let _ = cmd.reply.send(Err(e));
                }
            }
        }
        ctx.request_repaint();
    }

    fn poll_gmic_job(&mut self) {
        let finished = match &self.gmic.rx {
            Some(rx) => match rx.try_recv() {
                Ok(res) => Some(res),
                Err(_) => None,
            },
            None => None,
        };
        if let Some(res) = finished {
            self.gmic.rx = None;
            self.gmic.busy = false;
            match res {
                Ok(mod_gmic::GmicRunResult::Cancelled) => {
                    self.status = "G'MIC-Qt closed without applying.".into();
                }
                Ok(mod_gmic::GmicRunResult::Applied { layers, filter_label }) => {
                    if let Some(ref mut doc) = self.doc {
                        self.history.push(format!("G'MIC: {filter_label}"), doc);
                        let n = layers.len();
                        let (dw, dh) = (doc.width, doc.height);
                        let mut non_normal_modes = 0usize;
                        for (i, mut gl) in layers.into_iter().enumerate() {
                            if gl.pixels.width != dw || gl.pixels.height != dh {
                                gl.pixels = gl.pixels.resize_with_filter(dw, dh, ResizeFilter::Lanczos3);
                            }
                            let lname = if let Some(custom) = gl.name {
                                format!("G'MIC: {custom}")
                            } else if n == 1 {
                                format!("G'MIC: {filter_label}")
                            } else {
                                format!("G'MIC: {filter_label} ({}/{})", i + 1, n)
                            };
                            if gl.blend != kroma_core::BlendMode::Normal {
                                non_normal_modes += 1;
                            }
                            let idx = doc.add_layer_with_blend(lname, gl.pixels, gl.blend);
                            if let Some(layer) = doc.layers.get_mut(idx) {
                                layer.opacity = gl.opacity.clamp(0.0, 1.0);
                            }
                        }
                        self.doc_dirty = true;
                        self.canvas.dirty_composite = true;
                        self.status = if non_normal_modes > 0 {
                            format!("Imported {n} layer(s) from G'MIC-Qt ({filter_label}) with {non_normal_modes} blend mode(s) applied!")
                        } else {
                            format!("Imported {n} layer(s) from G'MIC-Qt ({filter_label})!")
                        };
                    }
                }
                Err(e) => self.status = format!("G'MIC-Qt error: {e}"),
            }
        }
    }

    fn spawn_gmic_qt(&mut self, mode: mod_gmic::GmicInputMode, repeat_last: bool) {
        if self.gmic.busy {
            self.status = "G'MIC-Qt is already open!".into();
            return;
        }
        let Some(ref doc) = self.doc else { return };
        let Some(bin) = self.gmic.bin_path.clone() else {
            self.status = "G'MIC-Qt binary not found — set it in Settings → Choose G'MIC-Qt Executable…".into();
            return;
        };
        let input_img = match mode {
            mod_gmic::GmicInputMode::ActiveLayer => {
                if let Some(l) = doc.active_layer_ref().filter(|l| l.is_paint()) {
                    l.pixels.clone()
                } else {
                    doc.composite()
                }
            }
            mod_gmic::GmicInputMode::VisibleComposite => doc.composite(),
        };
        let high_bit = doc.depth.is_high_bit();
        let (tx, rx) = mpsc::channel();
        self.gmic.rx = Some(rx);
        self.gmic.busy = true;
        self.status = if repeat_last {
            "⏳ Repeating last G'MIC-Qt filter…".into()
        } else {
            "⏳ G'MIC-Qt open — click OK in G'MIC-Qt to import filtered layer(s) into Kroma…".into()
        };
        std::thread::spawn(move || {
            let res = mod_gmic::run_gmic_qt(&bin, &input_img, high_bit, repeat_last);
            let _ = tx.send(res);
        });
    }

    fn poll_ofx_job(&mut self, ctx: &egui::Context) {
        let outcome = match &self.ofx.rx {
            Some(rx) => rx.try_recv().ok(),
            None => None,
        };
        if let Some(res) = outcome {
            self.ofx.rx = None;
            self.ofx.busy_label = None;
            match res {
                OfxRenderOutcome::PreviewReady { plugin_label, img } => {
                    if self.ofx.live_preview_enabled {
                        self.canvas.set_preview(format!("OFX: {plugin_label}"), img);
                    }
                    self.status = format!("Updated live preview: {plugin_label}");
                }
                OfxRenderOutcome::FullReady { plugin_label, img } => {
                    if let Some(ref mut doc) = self.doc {
                        self.history.push(format!("OFX: {plugin_label}"), doc);
                        doc.add_layer(plugin_label.clone(), img);
                        self.doc_dirty = true;
                        self.canvas.clear_preview();
                        self.ofx.live_preview_enabled = false;
                        self.canvas.dirty_composite = true;
                        self.status = format!("Applied full-resolution OpenFX layer: {plugin_label}");
                    }
                }
                OfxRenderOutcome::Error(e) => {
                    self.status = format!("OpenFX error: {e}");
                }
            }
        } else if self.ofx.busy_label.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn spawn_ofx_preview(&mut self, ctx: egui::Context) {
        let (Some(ref doc), Some(doc_id)) = (&self.doc, self.active_doc_id) else { return };
        let small = match &self.ofx.cached_small_src {
            Some((id, rev, img)) if *id == doc_id && *rev == doc.revision => img.clone(),
            _ => {
                let comp = doc.composite();
                let max_d = comp.width.max(comp.height);
                let s_img = if max_d > 960 {
                    let sc = 960.0 / max_d as f32;
                    let sw = ((comp.width as f32 * sc).round() as u32).max(16);
                    let sh = ((comp.height as f32 * sc).round() as u32).max(16);
                    comp.resize_bilinear(sw, sh)
                } else {
                    comp
                };
                self.ofx.cached_small_src = Some((doc_id, doc.revision, s_img.clone()));
                s_img
            }
        };
        self.live_filter.preview_enabled = false;
        self.ofx.spawn_render(ctx, small, false, true);
    }

    fn spawn_ofx_apply_full(&mut self, ctx: egui::Context) {
        let Some(ref doc) = self.doc else { return };
        let full = doc.composite();
        let high_bit = doc.depth.is_high_bit();
        self.ofx.spawn_render(ctx, full, high_bit, false);
    }

    fn spawn_ai_subject_mask(&mut self) {
        let Some(ref doc) = self.doc else { return };
        let Some(engine) = self.ai.status.engine_path.clone() else {
            self.status = "AI engine binary (krita-photo-engine) not found!".into();
            return;
        };
        let mdir = PathBuf::from(&self.ai.config.models_dir);
        let img = doc.composite();
        let (choke, feather, invert) = (self.ai.matte_choke, self.ai.matte_feather, self.ai.matte_invert);
        let (tx, rx) = mpsc::channel();
        self.ai.rx = Some(rx);
        self.ai.busy_label = Some("Running BiRefNet-Lite Subject Mask on GPU…".into());
        self.status = "⏳ Running BiRefNet-Lite Subject Mask…".into();
        std::thread::spawn(move || {
            let res = match mod_ai::run_subject_mask(&engine, &mdir, &img, choke, feather, invert) {
                Ok((mask, msg)) => AiJobOutcome::SubjectMask { mask, msg },
                Err(e) => AiJobOutcome::Error(e),
            };
            let _ = tx.send(res);
        });
    }

    fn spawn_ai_backdrop_clean(&mut self) {
        let Some(ref doc) = self.doc else { return };
        let Some(engine) = self.ai.status.engine_path.clone() else {
            self.status = "AI engine binary (krita-photo-engine) not found!".into();
            return;
        };
        let mdir = PathBuf::from(&self.ai.config.models_dir);
        let img = doc.composite();
        let mode = match self.ai.bg_mode {
            1 => "solid",
            2 => "pure_white",
            _ => "gradient",
        };
        let (ev, sh, sp, gr) = (self.ai.bg_evenness, self.ai.bg_shadows, self.ai.bg_specks, self.ai.bg_grain);
        let (tx, rx) = mpsc::channel();
        self.ai.rx = Some(rx);
        self.ai.busy_label = Some("Running 1-Click AI Studio Backdrop Clean…".into());
        self.status = "⏳ Running BiRefNet + Studio Backdrop Clean…".into();
        std::thread::spawn(move || {
            let res = match mod_ai::run_ai_backdrop_clean(&engine, &mdir, &img, mode, ev, sh, sp, gr) {
                Ok((bg, mask, msg)) => AiJobOutcome::BackdropClean { bg, mask, msg },
                Err(e) => AiJobOutcome::Error(e),
            };
            let _ = tx.send(res);
        });
    }

    fn spawn_ai_lama_remove(&mut self) {
        let Some(ref doc) = self.doc else { return };
        if !self.canvas.has_ai_remove_mask() {
            self.status = "Paint red mask over unwanted clutter with 'AI Remove Brush' first!".into();
            return;
        }
        let Some(engine) = self.ai.status.engine_path.clone() else {
            self.status = "AI engine binary (krita-photo-engine) not found!".into();
            return;
        };
        let mdir = PathBuf::from(&self.ai.config.models_dir);
        let img = doc.composite();
        let mask_u8 = self.canvas.ai_remove_mask.clone();
        let feather = self.ai.lama_feather;
        let (tx, rx) = mpsc::channel();
        self.ai.rx = Some(rx);
        self.ai.busy_label = Some("Running Big-LaMa AI Object Removal…".into());
        self.status = "⏳ Running Big-LaMa AI Object Removal…".into();
        std::thread::spawn(move || {
            let res = match mod_ai::run_lama_remove(&engine, &mdir, &img, &mask_u8, feather) {
                Ok((img, msg)) => AiJobOutcome::LamaRemoved { img, msg },
                Err(e) => AiJobOutcome::Error(e),
            };
            let _ = tx.send(res);
        });
    }

    fn spawn_ai_sam_mask(&mut self) {
        let Some(ref doc) = self.doc else { return };
        if self.canvas.sam_points.is_empty() {
            self.status = "Use 'AI Click Select' and click on an object first!".into();
            return;
        }
        let Some(engine) = self.ai.status.engine_path.clone() else {
            self.status = "AI engine binary (krita-photo-engine) not found!".into();
            return;
        };
        let mdir = PathBuf::from(&self.ai.config.models_dir);
        let img = doc.composite();
        let pts = self.canvas.sam_points.clone();
        let inv = self.ai.sam_invert;
        let (tx, rx) = mpsc::channel();
        self.ai.rx = Some(rx);
        self.ai.busy_label = Some("Running SAM 2.1 Click-to-Select…".into());
        self.status = "⏳ Running SAM 2.1 Precision Selection…".into();
        std::thread::spawn(move || {
            let res = match mod_ai::run_sam_points(&engine, &mdir, &img, &pts, inv) {
                Ok((mask, msg)) => AiJobOutcome::SamMask { mask, msg },
                Err(e) => AiJobOutcome::Error(e),
            };
            let _ = tx.send(res);
        });
    }

    /// Slim 46px Left Vector Icon Tool Rail (zero wasted space!).
    fn show_left_tool_rail(&mut self, ui: &mut egui::Ui) {
        let enabled = self.registry.enabled_tool_indices();
        let tools_group: Vec<usize> = enabled
            .iter()
            .copied()
            .filter(|&i| self.registry.tools[i].module.section() == ToolSection::Tools)
            .collect();
        let brushes_group: Vec<usize> = enabled
            .iter()
            .copied()
            .filter(|&i| self.registry.tools[i].module.section() == ToolSection::Brushes)
            .collect();

        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut draw_col = |ui: &mut egui::Ui, heading: &str, indices: &[usize]| {
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new(heading).size(8.5).color(Color32::from_rgb(138, 150, 162)));
                    ui.add_space(2.0);
                    for &idx in indices {
                        let meta = self.registry.tools[idx].module.meta();
                        let active = idx == self.active_tool;
                        let accent = Color32::from_rgb(meta.accent[0], meta.accent[1], meta.accent[2]);
                        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
                        let bg = if active {
                            Color32::from_rgb(45, 92, 128)
                        } else if resp.hovered() {
                            Color32::from_rgb(64, 72, 80)
                        } else {
                            Color32::from_rgb(40, 44, 49)
                        };
                        let stroke = if active {
                            Stroke::new(1.6, accent)
                        } else {
                            Stroke::new(0.7, Color32::from_rgb(64, 70, 77))
                        };
                        ui.painter().rect(rect, CornerRadius::same(4), bg, stroke, egui::StrokeKind::Inside);
                        draw_tool_icon(ui.painter(), rect, meta.id, if active { Color32::WHITE } else { accent });
                        if resp
                            .on_hover_text(format!("{}\n{}", meta.name, meta.description))
                            .clicked()
                        {
                            self.active_tool = idx;
                            let saved_col = self.brush.color;
                            let mut def = self.registry.tools[idx].module.default_params();
                            def.color = saved_col;
                            self.brush = def;
                            self.status = format!("{} — {}", meta.name, meta.description);
                        }
                        ui.add_space(2.0);
                    }
                });
            };

            draw_col(ui, "TOOLS", &tools_group);
            ui.add_space(3.0);
            ui.separator();
            ui.add_space(3.0);
            draw_col(ui, "BRUSH", &brushes_group);
        });
    }

    fn show_modal_dialogs(&mut self, ctx: &egui::Context) {
        let mut close_dialog = false;
        let mut do_export_cfg: Option<(String, ExportFormat, u8, JpegMatte, PngCompress, bool, bool, bool)> = None;
        let mut do_save_and_close_app = false;
        let mut do_discard_and_close_app = false;
        let mut do_save_and_close_img = false;
        let mut do_discard_and_close_img = false;
        let mut want_bridge_start = false;
        let mut want_bridge_stop = false;

        match &mut self.dialog {
            ActiveDialog::None => {}
            ActiveDialog::ImageProperties { depth, gamma, gamut, convert_pixels, soft_proof_cmyk, gamut_warning } => {
                let mut open = true;
                let mut apply = false;
                let (doc_info, cur_gamut) = self
                    .doc
                    .as_ref()
                    .map(|d| (format!("{} ({}×{} px, {} layers)", d.title, d.width, d.height, d.layers.len()), d.gamut))
                    .unwrap_or_else(|| (String::new(), ColorGamut::Srgb));
                egui::Window::new("Image Properties — Color Depth, Gamut & Proofing")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.label(format!("Document: {doc_info}"));
                        ui.separator();
                        ui.strong("Internal Pixel Color Depth");
                        for d in ColorDepth::ALL {
                            ui.radio_value(depth, d, d.label());
                        }
                        ui.add_space(6.0);
                        ui.strong("Working Color Gamut / Profile");
                        for g in ColorGamut::ALL {
                            ui.radio_value(gamut, g, g.label());
                        }
                        if *gamut != cur_gamut {
                            ui.horizontal(|ui| {
                                ui.radio_value(convert_pixels, true, "Convert Pixels (preserve visual color)");
                                ui.radio_value(convert_pixels, false, "Assign Profile (keep raw values)");
                            });
                        }
                        ui.add_space(6.0);
                        ui.strong("Working Gamma / Transfer Curve");
                        for g in GammaSpace::ALL {
                            ui.radio_value(gamma, g, g.label());
                        }
                        ui.add_space(6.0);
                        ui.strong("Print Soft-Proofing & Gamut Check");
                        ui.checkbox(soft_proof_cmyk, "CMYK Coated Press Soft-Proof (Ctrl+Y)");
                        ui.checkbox(gamut_warning, "Highlight Out-of-Gamut Colors (Ctrl+Shift+Y)");
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("Wide-gamut Adobe RGB & ProPhoto RGB work best in 16-bit / 32-bit Float to prevent tonal banding!")
                                .size(10.0)
                                .color(Color32::from_rgb(145, 195, 225)),
                        );
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("✔ Apply & Convert").clicked() { apply = true; }
                            if ui.button("Cancel").clicked() { close_dialog = true; }
                        });
                    });
                if apply {
                    let (nd, ng, ngamut, conv, sp, gw) = (*depth, *gamma, *gamut, *convert_pixels, *soft_proof_cmyk, *gamut_warning);
                    if let Some(ref mut d) = self.doc {
                        self.history.push("Color Properties", d);
                        d.convert_depth(nd);
                        d.gamma = ng;
                        d.convert_gamut(ngamut, conv);
                        d.soft_proof_cmyk = sp;
                        d.gamut_warning = gw;
                        self.doc_dirty = true;
                        self.canvas.dirty_composite = true;
                        self.status = format!(
                            "Color Management: {} · {} · {}{}",
                            nd.short_label(),
                            ngamut.short_label(),
                            ng.short_label(),
                            if sp { " · CMYK Soft-Proof ON" } else { "" }
                        );
                    }
                    close_dialog = true;
                } else if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::ScaleImage { width, height, lock_aspect, aspect, filter } => {
                let mut open = true;
                let mut apply = false;
                let cur_sz = self.doc.as_ref().map(|d| (d.width, d.height)).unwrap_or((0, 0));
                egui::Window::new("Scale Image to New Size")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.label(format!("Current Size: {} × {} px", cur_sz.0, cur_sz.1));
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label("Width:");
                            if ui.add(egui::DragValue::new(width).range(16..=16384).suffix(" px")).changed() && *lock_aspect {
                                *height = ((*width as f32 / *aspect).round() as u32).clamp(16, 16384);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Height:");
                            if ui.add(egui::DragValue::new(height).range(16..=16384).suffix(" px")).changed() && *lock_aspect {
                                *width = ((*height as f32 * *aspect).round() as u32).clamp(16, 16384);
                            }
                        });
                        ui.checkbox(lock_aspect, "Lock Aspect Ratio");
                        ui.add_space(4.0);
                        egui::ComboBox::from_label("Interpolation")
                            .width(240.0)
                            .selected_text(filter.label())
                            .show_ui(ui, |ui| {
                                for f in ResizeFilter::ALL {
                                    ui.selectable_value(filter, f, f.label());
                                }
                            });
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("✔ Scale Image").clicked() { apply = true; }
                            if ui.button("Cancel").clicked() { close_dialog = true; }
                        });
                    });
                if apply {
                    let (nw, nh, flt) = (*width, *height, *filter);
                    if let Some(ref mut d) = self.doc {
                        self.history.push("Scale Image", d);
                        d.resize_document_with_filter(nw, nh, flt);
                        self.doc_dirty = true;
                        self.canvas.dirty_composite = true;
                        self.canvas.initialized_fit = false;
                        self.status = format!("Scaled image to {nw}×{nh} px ({}).", flt.label());
                    }
                    close_dialog = true;
                } else if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::CanvasSize { width, height, anchor, fill } => {
                let mut open = true;
                let mut apply = false;
                let (cur_w, cur_h) = self.doc.as_ref().map(|d| (d.width, d.height)).unwrap_or((0, 0));
                let fg_col = self.brush.color;
                egui::Window::new("Change Canvas Size (Extend / Recompose)")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        let dw = *width as i32 - cur_w as i32;
                        let dh = *height as i32 - cur_h as i32;
                        ui.label(format!("Current: {cur_w} × {cur_h} px   (ΔW: {dw:+} px, ΔH: {dh:+} px)"));
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label("Width:");
                            ui.add(egui::DragValue::new(width).range(16..=16384).suffix(" px"));
                            ui.label("Height:");
                            ui.add(egui::DragValue::new(height).range(16..=16384).suffix(" px"));
                        });
                        ui.horizontal(|ui| {
                            if ui.small_button("+10%").clicked() {
                                *width = ((cur_w as f32 * 1.10).round() as u32).clamp(16, 16384);
                                *height = ((cur_h as f32 * 1.10).round() as u32).clamp(16, 16384);
                            }
                            if ui.small_button("+25%").clicked() {
                                *width = ((cur_w as f32 * 1.25).round() as u32).clamp(16, 16384);
                                *height = ((cur_h as f32 * 1.25).round() as u32).clamp(16, 16384);
                            }
                            if ui.small_button("Square (Max)").clicked() {
                                let side = cur_w.max(cur_h);
                                *width = side;
                                *height = side;
                            }
                            if ui.small_button("Reset").clicked() {
                                *width = cur_w;
                                *height = cur_h;
                            }
                        });
                        ui.add_space(6.0);
                        ui.strong("Anchor Position (where existing image stays):");
                        ui.add_space(2.0);
                        let arrows = [
                            ["↖", "↑", "↗"],
                            ["←", "●", "→"],
                            ["↙", "↓", "↘"],
                        ];
                        for (ry, row) in CanvasAnchor::GRID.iter().enumerate() {
                            ui.horizontal(|ui| {
                                for (rx, &anc) in row.iter().enumerate() {
                                    let sel = *anchor == anc;
                                    let btn = egui::Button::new(
                                        egui::RichText::new(arrows[ry][rx]).size(13.0).strong().color(if sel { Color32::WHITE } else { Color32::from_rgb(180, 195, 210) }),
                                    )
                                    .min_size(Vec2::splat(30.0))
                                    .fill(if sel { Color32::from_rgb(45, 110, 155) } else { Color32::from_rgb(46, 51, 58) });
                                    if ui.add(btn).clicked() {
                                        *anchor = anc;
                                    }
                                }
                            });
                        }
                        ui.add_space(6.0);
                        egui::ComboBox::from_label("Extension Fill")
                            .width(190.0)
                            .selected_text(fill.label())
                            .show_ui(ui, |ui| {
                                for f in CanvasFill::ALL {
                                    ui.selectable_value(fill, f, f.label());
                                }
                            });
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("✔ Resize Canvas").clicked() { apply = true; }
                            if ui.button("Cancel").clicked() { close_dialog = true; }
                        });
                    });
                if apply {
                    let (nw, nh, anc, fill_rgba) = (*width, *height, *anchor, fill.rgba(fg_col));
                    if let Some(ref mut d) = self.doc {
                        let snap = d.clone();
                        if d.resize_canvas(nw, nh, anc, fill_rgba) {
                            self.history.push("Resize Canvas", &snap);
                            self.doc_dirty = true;
                            self.canvas.dirty_composite = true;
                            self.canvas.initialized_fit = false;
                            self.status = format!("Resized canvas to {nw}×{nh} px (pixels unscaled!).");
                        }
                    }
                    close_dialog = true;
                } else if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::NewCanvas { width, height, depth, gamma, gamut } => {
                let mut open = true;
                let mut create = false;
                egui::Window::new("New Studio Canvas")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Width:");
                            ui.add(egui::DragValue::new(width).range(64..=12000).suffix(" px"));
                            ui.label("Height:");
                            ui.add(egui::DragValue::new(height).range(64..=12000).suffix(" px"));
                        });
                        ui.horizontal(|ui| {
                            if ui.small_button("1920×1080").clicked() { *width = 1920; *height = 1080; }
                            if ui.small_button("2000×3000 (Portrait)").clicked() { *width = 2000; *height = 3000; }
                            if ui.small_button("3000×2000").clicked() { *width = 3000; *height = 2000; }
                        });
                        ui.separator();
                        egui::ComboBox::from_label("Color Depth").selected_text(depth.label()).show_ui(ui, |ui| {
                            for d in ColorDepth::ALL { ui.selectable_value(depth, d, d.label()); }
                        });
                        egui::ComboBox::from_label("Color Gamut").selected_text(gamut.label()).show_ui(ui, |ui| {
                            for g in ColorGamut::ALL { ui.selectable_value(gamut, g, g.label()); }
                        });
                        egui::ComboBox::from_label("Gamma").selected_text(gamma.label()).show_ui(ui, |ui| {
                            for g in GammaSpace::ALL { ui.selectable_value(gamma, g, g.label()); }
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("✔ Create Canvas").clicked() { create = true; }
                            if ui.button("Cancel").clicked() { close_dialog = true; }
                        });
                    });
                if create {
                    let (w, h, nd, ng, ngamut) = (*width, *height, *depth, *gamma, *gamut);
                    let mut d = Document::new_blank("Untitled.kra", w, h);
                    d.convert_depth(nd);
                    d.gamma = ng;
                    d.gamut = ngamut;
                    self.open_new_document(
                        d,
                        None,
                        format!("Created new {w}×{h} canvas ({} · {} · {}).", nd.short_label(), ngamut.short_label(), ng.short_label()),
                    );
                    close_dialog = true;
                } else if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::ExportImage {
                stem,
                format,
                jpeg_quality,
                jpeg_matte,
                png_compress,
                use_16bit,
                include_exif,
                strip_gps,
            } => {
                let mut open = true;
                let mut do_go = false;
                let dims_info = self
                    .doc
                    .as_ref()
                    .map(|d| format!("{} × {} px · {} · {}", d.width, d.height, d.depth.short_label(), d.gamut.short_label()))
                    .unwrap_or_default();
                let meta_badge = self.doc.as_ref().and_then(|d| d.metadata.short_camera_badge());
                let meta_has_gps = self.doc.as_ref().is_some_and(|d| d.metadata.has_gps());
                let meta_has_any = self.doc.as_ref().is_some_and(|d| d.metadata.has_exif_or_text());
                egui::Window::new("Export Image Settings")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.set_min_width(385.0);
                        ui.label(egui::RichText::new(dims_info).size(11.0).color(Color32::from_rgb(160, 175, 190)));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("File Name:");
                            ui.add(egui::TextEdit::singleline(stem).desired_width(200.0));
                            ui.label(egui::RichText::new(format!(".{}", format.ext())).strong().color(Color32::from_rgb(110, 200, 250)));
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Format:");
                            for fmt in ExportFormat::ALL {
                                ui.selectable_value(format, fmt, fmt.label());
                            }
                        });
                        ui.separator();
                        match *format {
                            ExportFormat::Jpeg => {
                                ui.horizontal(|ui| {
                                    ui.label("JPEG Quality:");
                                    let mut q = *jpeg_quality as i32;
                                    if ui.add(egui::Slider::new(&mut q, 10..=100).suffix("%")).changed() {
                                        *jpeg_quality = q as u8;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    if ui.small_button("Web (82%)").clicked() { *jpeg_quality = 82; }
                                    if ui.small_button("High (92%)").clicked() { *jpeg_quality = 92; }
                                    if ui.small_button("Studio (95%)").clicked() { *jpeg_quality = 95; }
                                    if ui.small_button("Max (100%)").clicked() { *jpeg_quality = 100; }
                                });
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.label("Alpha Background Matte:");
                                    for m in [JpegMatte::White, JpegMatte::Black, JpegMatte::MidGray] {
                                        ui.selectable_value(jpeg_matte, m, m.label());
                                    }
                                });
                            }
                            ExportFormat::Png => {
                                egui::ComboBox::from_label("Compression")
                                    .width(190.0)
                                    .selected_text(png_compress.label())
                                    .show_ui(ui, |ui| {
                                        for c in [PngCompress::Fast, PngCompress::Balanced, PngCompress::Best] {
                                            ui.selectable_value(png_compress, c, c.label());
                                        }
                                    });
                                ui.checkbox(use_16bit, "16-bit Lossless Studio Depth (uncheck for smaller 8-bit PNG)");
                            }
                            ExportFormat::Tiff => {
                                ui.checkbox(use_16bit, "16-bit Studio Depth (uncheck for 8-bit TIFF)");
                            }
                            ExportFormat::Webp => {
                                ui.label(egui::RichText::new("Lossless WebP with full alpha transparency.").size(11.5).color(Color32::from_rgb(175, 190, 205)));
                            }
                        }
                        ui.separator();
                        ui.strong("EXIF & Metadata");
                        let exif_supported = !matches!(*format, ExportFormat::Tiff);
                        ui.add_enabled_ui(exif_supported, |ui| {
                            ui.checkbox(include_exif, "Include EXIF & Copyright Metadata (auto-resets Orientation)");
                            if *include_exif {
                                ui.checkbox(
                                    strip_gps,
                                    if meta_has_gps {
                                        "🔒 Strip GPS Location Coordinates (GPS detected in photo!)"
                                    } else {
                                        "🔒 Strip GPS Location Coordinates (Privacy)"
                                    },
                                );
                            }
                        });
                        if !exif_supported {
                            ui.label(egui::RichText::new("Note: EXIF embedding is supported on JPEG, PNG, and WebP.").size(10.0).color(Color32::from_rgb(160, 170, 180)));
                        } else if let Some(ref b) = meta_badge {
                            ui.label(egui::RichText::new(format!("📷 {b}")).size(10.5).color(Color32::from_rgb(135, 205, 245)));
                        } else if !meta_has_any {
                            ui.label(egui::RichText::new("No camera EXIF attached (add Artist/Copyright in Image → Metadata & EXIF Info…).").size(10.0).color(Color32::from_rgb(150, 160, 170)));
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button(egui::RichText::new("💾 Choose Location & Export…").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                                do_go = true;
                            }
                            if ui.button("Cancel").clicked() {
                                close_dialog = true;
                            }
                        });
                    });
                if do_go {
                    do_export_cfg = Some((
                        stem.clone(),
                        *format,
                        *jpeg_quality,
                        *jpeg_matte,
                        *png_compress,
                        *use_16bit,
                        *include_exif,
                        *strip_gps,
                    ));
                    close_dialog = true;
                } else if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::MetadataInfo {
                artist,
                copyright,
                description,
                software,
            } => {
                let mut open = true;
                let mut do_save_meta = false;
                let mut do_strip_gps = false;
                let mut do_clear_exif = false;
                let sum = self.doc.as_ref().map(|d| d.metadata.summary()).unwrap_or_default();
                let raw_kb = self
                    .doc
                    .as_ref()
                    .and_then(|d| d.metadata.raw_exif.as_ref())
                    .map(|v| v.len() as f32 / 1024.0);
                let icc_kb = self
                    .doc
                    .as_ref()
                    .and_then(|d| d.metadata.icc_profile.as_ref())
                    .map(|v| v.len() as f32 / 1024.0);

                egui::Window::new("📷 Metadata & EXIF Info")
                    .collapsible(false)
                    .resizable(true)
                    .default_size([460.0, 470.0])
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.strong("Camera & Capture EXIF");
                        if raw_kb.is_none() {
                            ui.label(
                                egui::RichText::new("No camera EXIF block in this document yet. You can still add Artist, Copyright & Description below for export.")
                                    .size(11.0)
                                    .color(Color32::from_rgb(165, 175, 185)),
                            );
                        } else {
                            egui::Grid::new("kroma_exif_grid")
                                .num_columns(2)
                                .spacing([14.0, 4.0])
                                .striped(true)
                                .show(ui, |ui| {
                                    let mut row = |k: &str, v: &str| {
                                        if !v.is_empty() {
                                            ui.label(egui::RichText::new(k).strong().size(11.0).color(Color32::from_rgb(165, 185, 205)));
                                            ui.label(egui::RichText::new(v).size(11.0));
                                            ui.end_row();
                                        }
                                    };
                                    let cam = sum.camera_display();
                                    row("Camera", &cam);
                                    row("Lens", &sum.lens_model);
                                    let fl = if !sum.focal_length.is_empty() && !sum.focal_length_35mm.is_empty() {
                                        format!("{}  ({})", sum.focal_length, sum.focal_length_35mm)
                                    } else {
                                        sum.focal_length.clone()
                                    };
                                    row("Focal Length", &fl);
                                    row("Aperture", &sum.f_number);
                                    row("Shutter Speed", &sum.exposure_time);
                                    row("ISO", &sum.iso);
                                    row("Exposure Bias", &sum.exposure_bias);
                                    row("Date Taken", &sum.date_taken);
                                    row("Metering", &sum.metering_mode);
                                    row("White Balance", &sum.white_balance);
                                    row("Flash", &sum.flash);
                                    row("Color Space", &sum.color_space);
                                    if let Some(kb) = raw_kb {
                                        row("EXIF Payload", &format!("{kb:.1} KB (preserved losslessly)"));
                                    }
                                    if let Some(kb) = icc_kb {
                                        row("Embedded ICC", &format!("{kb:.1} KB (preserved on export)"));
                                    }
                                    if sum.has_gps {
                                        ui.label(egui::RichText::new("GPS Location").strong().size(11.0).color(Color32::from_rgb(255, 195, 110)));
                                        ui.horizontal(|ui| {
                                            ui.label(egui::RichText::new(&sum.gps_coords).size(11.0).color(Color32::from_rgb(255, 215, 145)));
                                            if ui.small_button("🔒 Strip GPS").clicked() {
                                                do_strip_gps = true;
                                            }
                                        });
                                        ui.end_row();
                                    }
                                });
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.strong("Editable Studio Metadata (Saved in .kra & Exported to EXIF)");
                        ui.add_space(4.0);
                        egui::Grid::new("kroma_exif_edit_grid")
                            .num_columns(2)
                            .spacing([10.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("Photographer / Artist:");
                                ui.add(egui::TextEdit::singleline(artist).desired_width(270.0).hint_text("Your name or studio"));
                                ui.end_row();

                                ui.label("Copyright:");
                                ui.add(egui::TextEdit::singleline(copyright).desired_width(270.0).hint_text("© 2026 Studio Name"));
                                ui.end_row();

                                ui.label("Description / Caption:");
                                ui.add(egui::TextEdit::singleline(description).desired_width(270.0).hint_text("Portrait / scene notes"));
                                ui.end_row();

                                ui.label("Software:");
                                ui.add(egui::TextEdit::singleline(software).desired_width(270.0).hint_text("Kroma Studio"));
                                ui.end_row();
                            });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button(egui::RichText::new("✔ Save Metadata").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                                do_save_meta = true;
                            }
                            if raw_kb.is_some()
                                && ui
                                    .button(egui::RichText::new("🗑 Clear All EXIF").color(Color32::from_rgb(255, 150, 140)))
                                    .on_hover_text("Remove all camera EXIF & text metadata from this document")
                                    .clicked()
                            {
                                do_clear_exif = true;
                            }
                            if ui.button("Close").clicked() {
                                close_dialog = true;
                            }
                        });
                    });

                if do_strip_gps {
                    if let Some(ref mut d) = self.doc {
                        if d.metadata.strip_gps_now() {
                            self.doc_dirty = true;
                            self.status = "Stripped GPS coordinates from document EXIF.".into();
                        }
                    }
                }
                if do_clear_exif {
                    if let Some(ref mut d) = self.doc {
                        d.metadata.clear_all_exif();
                        *artist = String::new();
                        *copyright = String::new();
                        *description = String::new();
                        *software = String::new();
                        self.doc_dirty = true;
                        self.status = "Cleared all EXIF metadata from document.".into();
                    }
                }
                if do_save_meta {
                    let clean_opt = |s: &str| {
                        let t = s.trim();
                        if t.is_empty() { None } else { Some(t.to_string()) }
                    };
                    if let Some(ref mut d) = self.doc {
                        d.metadata.artist = clean_opt(artist);
                        d.metadata.copyright = clean_opt(copyright);
                        d.metadata.description = clean_opt(description);
                        d.metadata.software = clean_opt(software);
                        self.doc_dirty = true;
                        self.status = "Updated document EXIF & studio metadata.".into();
                    }
                    close_dialog = true;
                } else if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::SaveWorkspace { name } => {
                let mut open = true;
                let mut do_save_ws = false;
                egui::Window::new("💾 Save Workspace Layout")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.label("Save your current panel layout, splits, and open dockers:");
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Layout Name:");
                            let r = ui.add(egui::TextEdit::singleline(name).desired_width(210.0));
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                do_save_ws = true;
                            }
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button(egui::RichText::new("✔ Save Layout").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                                do_save_ws = true;
                            }
                            if ui.button("Cancel").clicked() {
                                close_dialog = true;
                            }
                        });
                    });
                if do_save_ws {
                    let ws_name = name.clone();
                    match self.workspaces.save_named_layout(&ws_name, &self.dock_state, self.show_tool_rail) {
                        Ok(_) => self.status = format!("Saved workspace layout '{}'.", ws_name.trim()),
                        Err(e) => self.status = format!("Could not save layout: {e}"),
                    }
                    close_dialog = true;
                } else if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::SaveStyleRecipe { name, description } => {
                let mut open = true;
                let adj_count = self
                    .doc
                    .as_ref()
                    .map(|d| {
                        d.layers
                            .iter()
                            .filter(|l| {
                                l.visible
                                    && matches!(
                                        l.kind,
                                        kroma_core::LayerKind::Adjustment(_)
                                            | kroma_core::LayerKind::Fill(_)
                                    )
                            })
                            .count()
                    })
                    .unwrap_or(0);
                egui::Window::new("🎨 Save Workflow Style Recipe")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.label(format!(
                            "Capture your {adj_count} visible Adjustment / Fill layer(s) + Scope telemetry\ninto a reusable JSON recipe for 1-click replay & AI Agent learning!"
                        ));
                        ui.add_space(6.0);
                        egui::Grid::new("save_recipe_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                            ui.label("Recipe Name:");
                            ui.add(egui::TextEdit::singleline(name).desired_width(230.0));
                            ui.end_row();
                            ui.label("Notes / Mood:");
                            ui.add(egui::TextEdit::singleline(description).desired_width(230.0));
                            ui.end_row();
                        });
                        if adj_count == 0 {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new("⚠ Add at least one visible Adjustment or Fill layer first.")
                                    .color(Color32::from_rgb(245, 190, 95)),
                            );
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let trimmed = name.trim().to_string();
                            if ui
                                .add_enabled(
                                    !trimmed.is_empty() && adj_count > 0,
                                    egui::Button::new("💾 Save Style Recipe"),
                                )
                                .clicked()
                            {
                                if let Some(ref d) = self.doc {
                                    let scopes = compute_scopes_metrics(&d.composite());
                                    let recipe = extract_style_recipe(d, &trimmed, description.trim(), Some(scopes));
                                    match save_style_recipe(&recipe) {
                                        Ok(p) => {
                                            self.status = format!(
                                                "Saved Style Recipe '{}' ({} steps) to {}",
                                                recipe.name,
                                                recipe.steps.len(),
                                                p.display()
                                            );
                                            close_dialog = true;
                                        }
                                        Err(e) => {
                                            self.status = format!("Failed to save recipe: {e}");
                                        }
                                    }
                                }
                            }
                            if ui.button("Cancel").clicked() {
                                close_dialog = true;
                            }
                        });
                    });
                if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::AutomationBridge => {
                let mut open = true;
                let is_running = self.automation_bridge.is_some();
                let active_port = self
                    .automation_bridge
                    .as_ref()
                    .map(|b| b.port)
                    .unwrap_or(self.automation_cfg.port);
                let exe_path = std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| "kroma".to_string());
                let mcp_json = format!(
                    "{{\n  \"mcpServers\": {{\n    \"kroma\": {{\n      \"command\": \"{exe_path}\",\n      \"args\": [\"--mcp\"]\n    }}\n  }}\n}}"
                );
                let http_mcp_url = format!("http://127.0.0.1:{active_port}/mcp");
                let mut want_install_sdk = false;

                egui::Window::new("🤖 Automation, Python Scripting & AI Agent Bridge (MCP)")
                    .collapsible(false)
                    .resizable(true)
                    .default_width(570.0)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.label(
                            egui::RichText::new(
                                "Unrestricted local loopback API (127.0.0.1 only · 0% idle CPU · 100% Ctrl+Z Undoable).\n\
                                 Drive Kroma from Python (NumPy/OpenCV/PyTorch/Pillow) or AI Agents (LM Studio, Ollama, Gemini/Antigravity, Claude)!",
                            )
                            .size(11.5)
                            .color(Color32::from_rgb(190, 205, 220)),
                        );
                        ui.add_space(6.0);

                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if is_running {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "● LIVE on http://127.0.0.1:{active_port}"
                                        ))
                                        .strong()
                                        .color(Color32::from_rgb(115, 235, 155)),
                                    );
                                    if ui.button("⏹ Stop Bridge").clicked() {
                                        want_bridge_stop = true;
                                    }
                                } else {
                                    ui.label(
                                        egui::RichText::new("○ Stopped")
                                            .strong()
                                            .color(Color32::from_rgb(185, 185, 195)),
                                    );
                                    if ui.button("▶ Start Local Bridge").clicked() {
                                        want_bridge_start = true;
                                    }
                                }
                                ui.separator();
                                ui.label("Port:");
                                let mut port_u32 = self.automation_cfg.port as u32;
                                if ui
                                    .add_enabled(
                                        !is_running,
                                        egui::DragValue::new(&mut port_u32).range(1024..=65535),
                                    )
                                    .changed()
                                {
                                    self.automation_cfg.port = port_u32 as u16;
                                    let _ = save_automation_config(&self.automation_cfg);
                                }
                            });
                            if ui
                                .checkbox(
                                    &mut self.automation_cfg.auto_start,
                                    "Auto-start Bridge when Kroma launches",
                                )
                                .changed()
                            {
                                let _ = save_automation_config(&self.automation_cfg);
                            }
                            if let Some(ref err) = self.automation_last_error {
                                ui.label(
                                    egui::RichText::new(format!("⚠ {err}"))
                                        .color(Color32::from_rgb(255, 130, 120)),
                                );
                            }
                        });

                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("🔌 Universal MCP Config (LM Studio · Ollama · Antigravity · Claude)").strong());
                        ui.label(
                            egui::RichText::new(
                                "Works with BOTH live GUI editing (proxies automatically when Bridge is running) AND 100% headless batch mode!",
                            )
                            .size(10.5)
                            .color(Color32::from_rgb(160, 175, 190)),
                        );
                        let mut ro_json = mcp_json.clone();
                        ui.add(
                            egui::TextEdit::multiline(&mut ro_json)
                                .code_editor()
                                .desired_rows(7)
                                .desired_width(f32::INFINITY),
                        );
                        ui.horizontal(|ui| {
                            if ui.button("📋 Copy MCP JSON").clicked() {
                                ui.ctx().copy_text(mcp_json.clone());
                                self.status = "Copied MCP config JSON to clipboard!".into();
                            }
                            if ui.button("📋 Copy HTTP MCP URL").clicked() {
                                ui.ctx().copy_text(http_mcp_url.clone());
                                self.status = format!("Copied {http_mcp_url} to clipboard!");
                            }
                            ui.label(
                                egui::RichText::new(&http_mcp_url)
                                    .monospace()
                                    .size(10.5)
                                    .color(Color32::from_rgb(140, 195, 240)),
                            );
                        });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.label(egui::RichText::new("🐍 Unrestricted Python SDK & Starter Scripts").strong());
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("📦 Install / Refresh kroma.py & 3 Starter Scripts").clicked() {
                                want_install_sdk = true;
                            }
                            if ui.button("📂 Open Scripts Folder").clicked() {
                                let dir = scripts_dir();
                                let _ = fs::create_dir_all(&dir);
                                let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
                            }
                        });
                        if !self.script_last_log.is_empty() {
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new("Last Script Output:").size(11.0).strong());
                            egui::ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                                ui.label(egui::RichText::new(&self.script_last_log).monospace().size(10.5));
                            });
                        }

                        ui.add_space(8.0);
                        if ui.button("Close").clicked() {
                            close_dialog = true;
                        }
                    });

                if want_install_sdk {
                    match install_python_sdk_and_starters() {
                        Ok(dir) => {
                            self.status = format!(
                                "Installed kroma.py & starter scripts to {} — run them from the Scripts menu!",
                                dir.display()
                            );
                        }
                        Err(e) => {
                            self.status = format!("Failed to install Python SDK: {e}");
                        }
                    }
                }
                if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::DisplayColorManagement => {
                let mut open = true;
                let mut cfg_changed = false;
                let mut redetect_os = false;
                let mut pick_icc_file = false;
                let mut clear_custom = false;
                let os_name = self.os_icc_detected.as_ref().map(|p| p.name.clone());
                let active_badge = self.monitor_icc.as_ref().map(|p| format!("{} ({})", p.name, p.source_label));
                let err_msg = self.icc_last_error.clone();

                egui::Window::new("🖥 Display Color Management (Monitor ICC)")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.set_min_width(430.0);
                        ui.label(
                            egui::RichText::new("Calibrated Monitor ICC Profile Display Transform (v2 / v4 Matrix+TRC)")
                                .strong()
                                .size(12.0)
                                .color(Color32::from_rgb(130, 210, 255)),
                        );
                        ui.add_space(4.0);

                        if ui.checkbox(&mut self.icc_config.enabled, "Enable Monitor ICC Display Color Management (Live A/B Toggle)").changed() {
                            cfg_changed = true;
                        }
                        if ui.checkbox(&mut self.icc_config.auto_detect_os, "Auto-detect OS Display Profile (_ICC_PROFILE on X11/XWayland)").changed() {
                            cfg_changed = true;
                        }

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let os_txt = match &os_name {
                                Some(n) => format!("OS Profile: {n}"),
                                None => "OS Profile: None loaded by desktop color daemon".into(),
                            };
                            ui.label(egui::RichText::new(os_txt).size(10.5).color(Color32::from_rgb(170, 188, 204)));
                            if ui.small_button("↻ Re-detect").clicked() {
                                redetect_os = true;
                            }
                        });

                        ui.separator();
                        ui.strong("Custom Monitor Profile (.icc / .icm)");
                        let custom_disp = if self.icc_config.custom_profile_path.trim().is_empty() {
                            "(Using Auto-Detected OS Profile)".to_string()
                        } else {
                            self.icc_config.custom_profile_path.clone()
                        };
                        ui.label(egui::RichText::new(custom_disp).size(10.2).color(Color32::from_rgb(185, 200, 215)));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.button("📂 Choose Monitor .icc / .icm Profile…").clicked() {
                                pick_icc_file = true;
                            }
                            if !self.icc_config.custom_profile_path.trim().is_empty()
                                && ui.button("Use OS Auto-Detect").clicked()
                            {
                                clear_custom = true;
                            }
                        });

                        if let Some(ref e) = err_msg {
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new(format!("⚠ {e}")).size(10.5).color(Color32::from_rgb(255, 130, 120)));
                        }

                        ui.separator();
                        let (st_txt, st_col) = match &active_badge {
                            Some(b) => (format!("✔ Active Display Transform: {b}"), Color32::from_rgb(120, 235, 165)),
                            None => ("○ Passthrough sRGB (Native Display)".to_string(), Color32::from_rgb(175, 185, 195)),
                        };
                        ui.label(egui::RichText::new(st_txt).strong().size(11.5).color(st_col));
                        ui.label(
                            egui::RichText::new("Zero idle CPU cost — applied only during canvas GPU upload. Exports, Color Picker & Scopes remain untouched in working color space.")
                                .size(10.0)
                                .color(Color32::from_rgb(150, 165, 180)),
                        );
                        ui.add_space(6.0);
                        if ui.button("Close").clicked() {
                            close_dialog = true;
                        }
                    });

                if redetect_os {
                    self.os_icc_detected = detect_os_monitor_icc().map(Arc::new);
                    cfg_changed = true;
                }
                if pick_icc_file {
                    if let Some(p) = rfd::FileDialog::new()
                        .set_title("Choose Calibrated Monitor ICC / ICM Profile")
                        .add_filter("ICC Color Profiles", &["icc", "icm"])
                        .pick_file()
                    {
                        self.icc_config.custom_profile_path = p.display().to_string();
                        self.icc_config.enabled = true;
                        cfg_changed = true;
                    }
                }
                if clear_custom {
                    self.icc_config.custom_profile_path.clear();
                    cfg_changed = true;
                }
                if cfg_changed {
                    let _ = save_display_icc_config(&self.icc_config);
                    self.reload_monitor_icc();
                    self.status = match &self.monitor_icc {
                        Some(p) => format!("Monitor ICC active: {} ({})", p.name, p.source_label),
                        None => "Display Color Management: Passthrough sRGB.".into(),
                    };
                }
                if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::ErrorLog { contents } => {
                let mut open = true;
                egui::Window::new("📋 Kroma Diagnostic & Error Log")
                    .collapsible(false)
                    .resizable(true)
                    .default_size([640.0, 360.0])
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("File: {}", kroma_log_path().display()))
                                    .size(10.5)
                                    .color(Color32::from_rgb(155, 170, 185)),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("🗑 Clear").clicked() {
                                    let _ = fs::write(kroma_log_path(), "");
                                    *contents = read_kroma_log();
                                }
                                if ui.button("📋 Copy").clicked() {
                                    ui.ctx().copy_text(contents.clone());
                                }
                                if ui.button("↻ Refresh").clicked() {
                                    *contents = read_kroma_log();
                                }
                            });
                        });
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .stick_to_bottom(true)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(contents)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(f32::INFINITY)
                                        .interactive(false),
                                );
                            });
                    });
                if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::AboutKroma => {
                let mut open = true;
                let logo = get_kroma_logo_texture(ctx);
                egui::Window::new("About Kroma Studio")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.set_min_width(400.0);
                        ui.horizontal(|ui| {
                            if let Some(ref tex) = logo {
                                ui.image((tex.id(), Vec2::splat(68.0)));
                                ui.add_space(6.0);
                            }
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new("Kroma Studio")
                                        .size(22.0)
                                        .strong()
                                        .color(Color32::from_rgb(61, 174, 233)),
                                );
                                ui.label(
                                    egui::RichText::new("Modular High-Bit Photo Editing & Retouching Studio (v0.1)")
                                        .size(11.5)
                                        .color(Color32::from_rgb(195, 208, 220)),
                                );
                            });
                        });
                        ui.separator();
                        ui.label("• 8 / 16 / 32-bit float non-destructive layers, groups, masks & filter layers");
                        ui.label("• Studio Color Science: AgX Filmic, 8-Hue Oklab Mixer, White Balance & 24-Patch ColorChecker");
                        ui.label("• Studio Retouching: Wavelet Decompose, Backdrop Clean, Harmonic Heal/Clone & Non-Destructive Liquify");
                        ui.label("• Calibrated Monitor ICC display management, Scopes, Rulers & Snapping Guides");
                        ui.label("• Multi-document tabs, side-by-side split canvas, .kra & EXIF support");
                        ui.label("• Native OpenFX 1.4 Host, G'MIC-Qt integration & optional local ONNX AI tools");
                        ui.label("• Universal Linux drawing tablet support (Wacom, Huion, XP-Pen via XInput2)");
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new("Design Inspiration: Workflow, shortcuts, brush dynamics & .kra project compatibility inspired by Krita; flexible split-panel docking inspired by Blender.")
                                .size(10.5)
                                .color(Color32::from_rgb(155, 172, 188)),
                        );
                        ui.add_space(6.0);
                        egui::CollapsingHeader::new(
                            egui::RichText::new("A Note from the Creator")
                                .strong()
                                .color(Color32::from_rgb(138, 212, 250)),
                        )
                        .default_open(false)
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(240.0)
                                .show(ui, |ui| {
                                    ui.set_max_width(420.0);
                                    let note_style = |s: &str| {
                                        egui::RichText::new(s)
                                            .size(11.0)
                                            .color(Color32::from_rgb(208, 218, 228))
                                    };
                                    ui.label(note_style(
                                        "We live in fascinating times, when ideas that once felt out of reach for everyday people can finally become reality. For years, as a photographer using Linux as my daily OS, I struggled to find an application that truly fit my photo-editing needs. One app came remarkably close: Krita. The way its developers shaped Krita's interface and workflow made it an almost ideal photo editor—all it lacked was a toolset tailored specifically for photography. Understandably, Krita's team and community chose to stay focused on digital painting and animation, leaving GIMP as the main alternative. Unfortunately, GIMP's development never quite moved in the direction most photographers hoped for; it felt stalled for years, with many essential features arriving a decade too late.",
                                    ));
                                    ui.add_space(6.0);
                                    ui.label(note_style(
                                        "All that time, I kept wondering why so many projects in the Linux community tried to replicate Photoshop when Krita's foundation was already so strong. I couldn't understand why no one with coding skills had created a photography-focused fork of Krita.",
                                    ));
                                    ui.add_space(6.0);
                                    ui.label(note_style(
                                        "Having no programming background myself, I simply adapted and spent years editing my photos in Krita using tools never designed for photo retouching—and still managed to build a workflow I loved. Now, in the age of AI, I was finally able to bring a long-held dream to life: with the help of Gemini AI, I created Kroma, a photo-editing application inspired by Krita and its workflow.",
                                    ));
                                    ui.add_space(6.0);
                                    ui.label(note_style(
                                        "I built Kroma for myself, my own needs, and my own workflow, but I'm sharing it publicly in the hope that others will find it interesting—and perhaps even want to join its development. While so many efforts focus on cloning Photoshop, I believe there is room for something much better—an app that, with the right direction, could rival or surpass the industry giants. Over the years, I've noticed that most people don't use even half of what massive all-in-one suites offer. Instead of chasing another bloated clone, I wanted to see what a focused, photography-first version of Krita would look like.",
                                    ));
                                    ui.add_space(6.0);
                                    ui.label(note_style(
                                        "Kroma is still in a very early stage, yet it already fulfills my own editing needs. I've successfully edited many photos with it, and it works wonderfully for me. It would be amazing to watch it evolve and become useful to others too—and if experienced software developers decide to step in and help grow it, it could become something truly special.",
                                    ));
                                    ui.add_space(6.0);
                                    ui.label(note_style(
                                        "To be completely transparent, this application was coded entirely with AI. In my eyes, though, this is one of the best possible uses of AI: empowering people who have carried clear visions and practical ideas for years—without the technical means to build them—to finally create useful, original tools.",
                                    ));
                                });
                        });
                        ui.add_space(8.0);
                        if ui.button("Close").clicked() {
                            close_dialog = true;
                        }
                    });
                if !open {
                    close_dialog = true;
                }
            }
            ActiveDialog::ConfirmCloseApp => {
                let t = self.doc.as_ref().map(|d| d.title.as_str()).unwrap_or("Document");
                egui::Window::new("Unsaved Changes")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.label(format!("Save changes to '{t}' before closing Kroma?"));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button(egui::RichText::new("💾 Save .kra & Close").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                                do_save_and_close_app = true;
                            }
                            if ui.button(egui::RichText::new("Discard & Close").color(Color32::from_rgb(255, 130, 130))).clicked() {
                                do_discard_and_close_app = true;
                            }
                            if ui.button("Cancel").clicked() { close_dialog = true; }
                        });
                    });
            }
            ActiveDialog::ConfirmCloseImage => {
                let t = self.doc.as_ref().map(|d| d.title.as_str()).unwrap_or("Document");
                egui::Window::new("Close Image")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.label(format!("Save changes to '{t}' before closing this image?"));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button(egui::RichText::new("💾 Save .kra & Close Image").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                                do_save_and_close_img = true;
                            }
                            if ui.button(egui::RichText::new("Discard & Close Image").color(Color32::from_rgb(255, 130, 130))).clicked() {
                                do_discard_and_close_img = true;
                            }
                            if ui.button("Cancel").clicked() { close_dialog = true; }
                        });
                    });
            }
        }

        if close_dialog {
            self.dialog = ActiveDialog::None;
        }
        if let Some((stem, fmt, jq, jm, pc, b16, inc_exif, strip_gps)) = do_export_cfg {
            self.perform_export(&stem, fmt, jq, jm, pc, b16, inc_exif, strip_gps);
        }
        if do_save_and_close_app && self.save_project_with_post(SavePostAction::CloseApp) {
            self.dialog = ActiveDialog::None;
        }
        if do_discard_and_close_app {
            self.dialog = ActiveDialog::None;
            self.allow_close = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if do_save_and_close_img && self.save_project_with_post(SavePostAction::CloseImage) {
            self.dialog = ActiveDialog::None;
        }
        if do_discard_and_close_img {
            self.dialog = ActiveDialog::None;
            self.close_active_image_now();
        }
        if want_bridge_start {
            self.start_automation_bridge(ctx);
        }
        if want_bridge_stop {
            self.stop_automation_bridge();
        }
    }
}

struct KromaTabViewer<'a> {
    active_doc_id: Option<u64>,
    background_docs: &'a mut Vec<OpenDoc>,
    doc: &'a mut Option<Document>,
    doc_dirty: &'a mut bool,
    recent_files: &'a [PathBuf],
    recent_gallery: &'a mut RecentGalleryState,
    history: &'a mut History,
    registry: &'a mut ModuleRegistry,
    active_tool: &'a mut usize,
    brush: &'a mut BrushParams,
    color_ui: &'a mut ColorSelectorState,
    canvas: &'a mut CanvasState,
    wheel: &'a mut WheelState,
    thumbs: &'a mut LayerThumbCache,
    brush_ui: &'a mut BrushEngineUi,
    scopes: &'a mut ScopesState,
    tablet: &'a TabletSnapshot,
    live_filter: &'a mut LiveFilterState,
    ai: &'a mut AiUiState,
    ofx: &'a mut OfxUiState,
    status: &'a mut String,
    pending_action: &'a mut PendingUiAction,
    studio_tabs_mode: StudioTabsMode,
    active_studio_tab: &'a mut KromaTab,
    /// Tabs inside a crowded studio leaf that should show full text titles in `TopCompact` mode (2 tabs: active + primary!).
    top_full_label_tabs: [Option<KromaTab>; 2],
    /// Whether the studio tabs live in a crowded (>=3 tab) leaf in `TopCompact` mode.
    top_compact_active: bool,
}

#[derive(Default)]
enum PendingUiAction {
    #[default]
    None,
    OpenDialog,
    OpenPath(PathBuf),
    RemoveRecent(PathBuf),
    ClearRecent,
    NewCanvasDialog,
    ActivateDoc(u64),
    CloseDoc(u64),
    SetStudioTabsMode(StudioTabsMode),
    ApplySelectedFilter,
    RunOfxPreview,
    RunOfxApplyFull,
    RunAiSubjectMask,
    RunAiBackdropClean,
    RunAiLamaRemove,
    RunAiSamMask,
}

impl<'a> TabViewer for KromaTabViewer<'a> {
    type Tab = KromaTab;

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        egui::Id::unique(("kroma_tab", *tab))
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        match *tab {
            KromaTab::Canvas => "Start Gallery".into(),
            KromaTab::StudioHub => self.active_studio_tab.title().into(),
            KromaTab::Document(id) => {
                if self.active_doc_id == Some(id) {
                    if let Some(ref d) = self.doc {
                        let star = if *self.doc_dirty { "*" } else { "" };
                        return format!("{}{}", d.title, star).into();
                    }
                } else if let Some(bg) = self.background_docs.iter().find(|d| d.id == id) {
                    let star = if bg.dirty { "*" } else { "" };
                    return format!("{}{}", bg.doc.title, star).into();
                }
                "Image".into()
            }
            other => {
                if self.studio_tabs_mode == StudioTabsMode::TopCompact
                    && self.top_compact_active
                    && other.is_studio_member()
                    && !self.top_full_label_tabs.contains(&Some(other))
                {
                    // Compact icon-only tab slot — crisp vector icon painted in `on_tab_button`!
                    "    ".into()
                } else {
                    other.title().into()
                }
            }
        }
    }

    fn on_tab_button(&mut self, tab: &mut Self::Tab, response: &egui::Response) {
        if self.studio_tabs_mode == StudioTabsMode::TopCompact
            && self.top_compact_active
            && tab.is_studio_member()
            && !self.top_full_label_tabs.contains(&Some(*tab))
        {
            if let Some(icon_key) = tab.studio_icon_key() {
                let painter = response
                    .ctx
                    .layer_painter(response.layer_id)
                    .with_clip_rect(response.rect);
                let col = if response.hovered() {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(180, 192, 204)
                };
                let icon_rect = Rect::from_center_size(response.rect.center(), Vec2::splat(16.0));
                draw_studio_tab_icon(&painter, icon_rect, icon_key, col);
            }
            response.clone().on_hover_text(tab.studio_tooltip());
        }
    }

    fn is_closeable(&self, tab: &Self::Tab) -> bool {
        match *tab {
            KromaTab::Canvas => self.doc.is_some(),
            KromaTab::Document(_) => true,
            KromaTab::StudioHub => false,
            other => {
                if self.studio_tabs_mode == StudioTabsMode::TopCompact
                    && self.top_compact_active
                    && other.is_studio_member()
                    && !self.top_full_label_tabs.contains(&Some(other))
                {
                    // Hide close `×` on compact icon tabs so all 6 studio tabs fit cleanly in one row!
                    false
                } else {
                    true
                }
            }
        }
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab, _path: egui_dock::NodePath) {
        if *tab == KromaTab::StudioHub || tab.is_studio_member() {
            if self.studio_tabs_mode == StudioTabsMode::SideRail {
                if ui.button("▤ Switch to Top Compact Tabs").clicked() {
                    *self.pending_action = PendingUiAction::SetStudioTabsMode(StudioTabsMode::TopCompact);
                    ui.close();
                }
            } else if ui.button("◧ Switch to Side Icon Bar (Blender-style)").clicked() {
                *self.pending_action = PendingUiAction::SetStudioTabsMode(StudioTabsMode::SideRail);
                ui.close();
            }
        }
    }

    fn on_close(&mut self, tab: &mut Self::Tab) -> OnCloseResponse {
        match *tab {
            KromaTab::Canvas => {
                if self.doc.is_some() {
                    OnCloseResponse::Close
                } else {
                    OnCloseResponse::Ignore
                }
            }
            KromaTab::Document(id) => {
                *self.pending_action = PendingUiAction::CloseDoc(id);
                OnCloseResponse::Ignore
            }
            KromaTab::StudioHub => OnCloseResponse::Ignore,
            _ => OnCloseResponse::Close,
        }
    }

    fn scroll_bars(&self, tab: &Self::Tab) -> [bool; 2] {
        // Tabs with their own layout / Blender left icon rail manage scrolling internally so the
        // icon strip stays pinned and never spawns a competing outer dock scrollbar!
        match tab {
            KromaTab::Canvas
            | KromaTab::Document(_)
            | KromaTab::StudioHub
            | KromaTab::Layers
            | KromaTab::Scopes
            | KromaTab::BrushPresets
            | KromaTab::OfxStudio
            | KromaTab::AdvColor
            | KromaTab::SpecificColor
            | KromaTab::Filters
            | KromaTab::AiStudio => [false, false],
            _ => [false, true],
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab) {
        match *tab {
            KromaTab::Canvas => {
                self.show_empty_canvas_welcome(ui);
            }
            KromaTab::Document(id) => {
                let pane_rect = ui.available_rect_before_wrap();
                let multi_open = !self.background_docs.is_empty();
                let clicked_in_pane = ui.ctx().input(|i| {
                    (i.pointer.primary_pressed()
                        || i.pointer.secondary_pressed()
                        || i.pointer.button_pressed(egui::PointerButton::Middle))
                        && i.pointer.interact_pos().is_some_and(|p| pane_rect.contains(p))
                });

                if self.active_doc_id == Some(id) {
                    if let Some(ref mut doc) = self.doc {
                        let act = self.canvas.show(
                            ui,
                            doc,
                            self.history,
                            self.registry,
                            *self.active_tool,
                            self.brush,
                            self.wheel,
                            self.tablet,
                            self.status,
                        );
                        if self.canvas.did_modify_doc {
                            *self.doc_dirty = true;
                            self.canvas.did_modify_doc = false;
                        }
                        if let Some(col) = self.canvas.picked_color.take() {
                            self.color_ui.sync_from_fg(col);
                            self.color_ui.push_recent(col);
                        }
                        match act {
                            CanvasAction::ApplyPreviewFilter => {
                                if self.ofx.live_preview_enabled {
                                    *self.pending_action = PendingUiAction::RunOfxApplyFull;
                                } else {
                                    *self.pending_action = PendingUiAction::ApplySelectedFilter;
                                }
                            }
                            CanvasAction::CancelPreviewFilter => {
                                self.live_filter.preview_enabled = false;
                                self.ofx.live_preview_enabled = false;
                                self.canvas.clear_preview();
                            }
                            CanvasAction::RunAiLamaRemove => *self.pending_action = PendingUiAction::RunAiLamaRemove,
                            CanvasAction::RunAiSamMask => *self.pending_action = PendingUiAction::RunAiSamMask,
                            CanvasAction::None => {}
                        }
                        if let Some(picked) = ui
                            .ctx()
                            .data_mut(|d| d.remove_temp::<usize>(egui::Id::unique("kroma_wheel_picked")))
                        {
                            *self.active_tool = picked;
                        }
                        if multi_open {
                            // Subtle cyan focus bar at top of active pane when viewing multiple images side-by-side
                            ui.painter().line_segment(
                                [pane_rect.left_top(), pane_rect.right_top()],
                                Stroke::new(2.0, Color32::from_rgb(61, 174, 233)),
                            );
                        }
                    } else {
                        self.show_empty_canvas_welcome(ui);
                    }
                } else if let Some(bg) = self.background_docs.iter_mut().find(|d| d.id == id) {
                    // Render side-by-side split image LIVE and interactive! Clicking focuses it as active doc!
                    let _ = bg.canvas.show(
                        ui,
                        &mut bg.doc,
                        &mut bg.history,
                        self.registry,
                        *self.active_tool,
                        self.brush,
                        self.wheel,
                        self.tablet,
                        self.status,
                    );
                    if bg.canvas.did_modify_doc {
                        bg.dirty = true;
                        bg.canvas.did_modify_doc = false;
                    }
                    if let Some(col) = bg.canvas.picked_color.take() {
                        self.color_ui.sync_from_fg(col);
                        self.color_ui.push_recent(col);
                    }
                    if clicked_in_pane {
                        *self.pending_action = PendingUiAction::ActivateDoc(id);
                    }
                } else {
                    self.show_empty_canvas_welcome(ui);
                }
            }
            KromaTab::ToolOptions => self.show_tool_options_panel(ui),
            KromaTab::BrushPresets => {
                if let BrushUiAction::ActivatePreset { params, tool_id, name, .. } =
                    self.brush_ui.show_presets_docker(ui, self.brush, self.status)
                {
                    if let Some(ti) = self.registry.find_tool_by_id(tool_id) {
                        *self.active_tool = ti;
                    }
                    *self.brush = params;
                    *self.status = format!("Activated brush preset '{name}' (Press F5 to customize!).");
                }
            }
            KromaTab::StudioHub => {
                let active = *self.active_studio_tab;
                self.with_blender_panel_rail(ui, active, |this, ui| {
                    this.show_studio_panel_body(ui, active);
                });
            }
            KromaTab::AdvColor
            | KromaTab::SpecificColor
            | KromaTab::Scopes
            | KromaTab::Filters
            | KromaTab::OfxStudio
            | KromaTab::AiStudio => {
                let t = *tab;
                *self.active_studio_tab = t;
                let pane_rect = ui.available_rect_before_wrap();
                self.show_studio_panel_body(ui, t);
                // Quick 1-click flip back to Blender Side Icon Bar (matching the `⬏` button on the side rail!)
                if self.studio_tabs_mode == StudioTabsMode::TopCompact {
                    let btn_rect = Rect::from_min_size(
                        egui::Pos2::new(pane_rect.max.x - 24.0, pane_rect.max.y - 22.0),
                        Vec2::new(22.0, 20.0),
                    );
                    let mut overlay = ui.new_child(egui::UiBuilder::new().max_rect(btn_rect));
                    if overlay
                        .small_button("◧")
                        .on_hover_text("Switch Studio Tabs to Side Icon Bar (Blender-style)")
                        .clicked()
                    {
                        *self.pending_action = PendingUiAction::SetStudioTabsMode(StudioTabsMode::SideRail);
                    }
                }
            }
            KromaTab::Layers => {
                if let Some(ref mut doc) = self.doc {
                    let prev_rev = doc.revision;
                    show_krita_layers_docker(
                        ui,
                        doc,
                        self.history,
                        self.thumbs,
                        &mut self.canvas.dirty_composite,
                        &mut self.canvas.interactive_scrub,
                        self.status,
                    );
                    if doc.revision != prev_rev {
                        *self.doc_dirty = true;
                    }
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label(egui::RichText::new("No image open").color(Color32::from_rgb(135, 145, 155)));
                    });
                }
            }
        }
    }
}

impl<'a> KromaTabViewer<'a> {
    fn show_studio_panel_body(&mut self, ui: &mut egui::Ui, tab: KromaTab) {
        match tab {
            KromaTab::AdvColor => {
                egui::ScrollArea::vertical().id_salt("kroma_adv_color_scroll").show(ui, |ui| {
                    self.color_ui.show_advanced(ui, &mut self.brush.color);
                });
            }
            KromaTab::SpecificColor => {
                let (depth, gamma) = self
                    .doc
                    .as_ref()
                    .map(|d| (d.depth, d.gamma))
                    .unwrap_or((ColorDepth::U8, GammaSpace::Srgb));
                egui::ScrollArea::vertical().id_salt("kroma_spec_color_scroll").show(ui, |ui| {
                    self.color_ui.show_specific(ui, &mut self.brush.color, depth, gamma);
                });
            }
            KromaTab::Scopes => {
                let (img_opt, rev) = match self.canvas.live_scope_source() {
                    Some((img, r)) => (Some(img), r),
                    None => (None, 0),
                };
                self.scopes.show(ui, img_opt, rev);
            }
            KromaTab::Filters => {
                egui::ScrollArea::vertical().id_salt("kroma_studio_actions_scroll").show(ui, |ui| {
                    self.show_filters_panel(ui);
                });
            }
            KromaTab::OfxStudio => {
                let has_doc = self.doc.is_some();
                match self.ofx.show_docker(ui, has_doc, self.status) {
                    OfxUiAction::RequestPreview => *self.pending_action = PendingUiAction::RunOfxPreview,
                    OfxUiAction::RequestApplyFull => *self.pending_action = PendingUiAction::RunOfxApplyFull,
                    OfxUiAction::CancelPreview => self.canvas.clear_preview(),
                    OfxUiAction::None => {}
                }
            }
            KromaTab::AiStudio => {
                egui::ScrollArea::vertical().id_salt("kroma_ai_studio_scroll").show(ui, |ui| {
                    self.show_ai_studio_panel(ui);
                });
            }
            _ => {}
        }
    }

    /// Blender-style vertical icon bar docked cleanly on the LEFT edge of the Studio panel!
    /// Stays pinned while the panel content on its right scrolls independently, with ZERO duplicate top tabs!
    fn with_blender_panel_rail(
        &mut self,
        ui: &mut egui::Ui,
        active_tab: KromaTab,
        content: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let full_rect = ui.available_rect_before_wrap();
        let rail_w = 34.0f32.min((full_rect.width() * 0.25).max(28.0));
        let rail_rect = Rect::from_min_max(
            full_rect.min,
            egui::Pos2::new(full_rect.min.x + rail_w, full_rect.max.y),
        );
        let body_rect = Rect::from_min_max(
            egui::Pos2::new((rail_rect.max.x + 4.0).min(full_rect.max.x), full_rect.min.y),
            full_rect.max,
        );

        // Recessed darker Blender-style left icon gutter + vertical hairline divider
        ui.painter().rect_filled(rail_rect, CornerRadius::ZERO, Color32::from_rgb(38, 42, 47));
        ui.painter().line_segment(
            [rail_rect.right_top(), rail_rect.right_bottom()],
            Stroke::new(1.0, Color32::from_rgb(60, 66, 74)),
        );

        let mut rail_ui = ui.new_child(egui::UiBuilder::new().max_rect(rail_rect.shrink2(Vec2::new(2.0, 4.0))));
        rail_ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for &tab in &KromaTab::STUDIO_GROUP {
                let is_active = tab == active_tab;
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                let bg = if is_active {
                    Color32::from_rgb(44, 108, 148)
                } else if resp.hovered() {
                    Color32::from_rgb(60, 68, 76)
                } else {
                    Color32::TRANSPARENT
                };
                if bg != Color32::TRANSPARENT {
                    ui.painter().rect_filled(r, CornerRadius::same(4), bg);
                }
                if is_active {
                    ui.painter().rect_filled(
                        Rect::from_min_max(
                            egui::Pos2::new(r.min.x, r.min.y + 4.0),
                            egui::Pos2::new(r.min.x + 2.5, r.max.y - 4.0),
                        ),
                        CornerRadius::same(1),
                        Color32::from_rgb(80, 200, 255),
                    );
                }
                let col = if is_active {
                    Color32::WHITE
                } else if resp.hovered() {
                    Color32::from_rgb(230, 240, 250)
                } else {
                    Color32::from_rgb(172, 184, 196)
                };
                if let Some(icon) = tab.studio_icon_key() {
                    draw_studio_tab_icon(ui.painter(), r.shrink(3.5), icon, col);
                }
                if resp.on_hover_text(tab.studio_tooltip()).clicked() && !is_active {
                    *self.active_studio_tab = tab;
                }
            }
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(2.0);
            if ui
                .small_button("⬏")
                .on_hover_text("Switch Studio Tabs to Top Bar (Compact Icons)")
                .clicked()
            {
                *self.pending_action = PendingUiAction::SetStudioTabsMode(StudioTabsMode::TopCompact);
            }
        });

        let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body_rect));
        content(self, &mut body_ui);
    }

    fn show_empty_canvas_welcome(&mut self, ui: &mut egui::Ui) {
        let logo = get_kroma_logo_texture(ui.ctx());
        match self.recent_gallery.show(ui, self.recent_files, logo.as_ref()) {
            GalleryAction::OpenDialog => *self.pending_action = PendingUiAction::OpenDialog,
            GalleryAction::NewCanvasDialog => *self.pending_action = PendingUiAction::NewCanvasDialog,
            GalleryAction::OpenPath(p) => *self.pending_action = PendingUiAction::OpenPath(p),
            GalleryAction::RemoveRecent(p) => *self.pending_action = PendingUiAction::RemoveRecent(p),
            GalleryAction::ClearRecent => *self.pending_action = PendingUiAction::ClearRecent,
            GalleryAction::None => {}
        }
    }

    fn show_tool_options_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            let (tool_name, tool_kind, tool_desc) = self
                .registry
                .tools
                .get(*self.active_tool)
                .filter(|t| t.enabled)
                .map(|t| (t.module.meta().name, t.module.kind(), t.module.meta().description))
                .unwrap_or(("No Tool", ToolKind::Brush, ""));

            ui.strong(tool_name);
            ui.label(egui::RichText::new(tool_desc).size(10.5).color(Color32::from_rgb(155, 168, 180)));
            ui.separator();

            if tool_kind == ToolKind::MoveLayer {
                ui.label("Drag directly on canvas to move active layer & mask live!");
                if let Some(ref mut doc) = self.doc {
                    ui.horizontal(|ui| {
                        if ui.button("← 10px").clicked() {
                            self.history.push("Move Layer", doc);
                            mod_transform::apply_layer_move(doc, -10, 0);
                            self.canvas.dirty_composite = true;
                            *self.doc_dirty = true;
                        }
                        if ui.button("→ 10px").clicked() {
                            self.history.push("Move Layer", doc);
                            mod_transform::apply_layer_move(doc, 10, 0);
                            self.canvas.dirty_composite = true;
                            *self.doc_dirty = true;
                        }
                        if ui.button("↑ 10px").clicked() {
                            self.history.push("Move Layer", doc);
                            mod_transform::apply_layer_move(doc, 0, -10);
                            self.canvas.dirty_composite = true;
                            *self.doc_dirty = true;
                        }
                        if ui.button("↓ 10px").clicked() {
                            self.history.push("Move Layer", doc);
                            mod_transform::apply_layer_move(doc, 0, 10);
                            self.canvas.dirty_composite = true;
                            *self.doc_dirty = true;
                        }
                    });
                }
                return;
            }

            if tool_kind == ToolKind::FreeTransform {
                crate::ui_widgets::full_slider(ui, "Scale X", egui::Slider::new(&mut self.canvas.transform.sx, 0.05..=4.0));
                crate::ui_widgets::full_slider(ui, "Scale Y", egui::Slider::new(&mut self.canvas.transform.sy, 0.05..=4.0));
                crate::ui_widgets::full_slider(ui, "Rotate", egui::Slider::new(&mut self.canvas.transform.angle_deg, -180.0..=180.0).suffix("°"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.canvas.transform.flip_h, "Flip H");
                    ui.checkbox(&mut self.canvas.transform.flip_v, "Flip V");
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if let Some(ref mut doc) = self.doc {
                        if ui
                            .add_enabled(!self.canvas.transform.is_identity(), egui::Button::new("✔ Apply (Enter)"))
                            .clicked()
                        {
                            self.canvas.commit_transform(doc, self.history, self.status);
                            *self.doc_dirty = true;
                        }
                    }
                    if ui.button("Reset").clicked() {
                        self.canvas.transform.reset();
                    }
                });
                return;
            }

            if tool_kind == ToolKind::Crop {
                let (dw, dh) = self.doc.as_ref().map(|d| (d.width, d.height)).unwrap_or((1000, 1000));
                self.canvas.crop.ensure_initialized(dw, dh);

                ui.label(egui::RichText::new("Aspect Ratio").size(11.0).strong());
                let prev_aspect = self.canvas.crop.aspect;
                egui::ComboBox::from_id_salt("kroma_crop_aspect")
                    .width((ui.available_width() - 4.0).max(140.0))
                    .selected_text(self.canvas.crop.aspect.label())
                    .show_ui(ui, |ui| {
                        for a in CropAspect::ALL {
                            ui.selectable_value(&mut self.canvas.crop.aspect, a, a.label());
                        }
                    });
                if self.canvas.crop.aspect != prev_aspect {
                    self.canvas.crop.flipped = false;
                    self.canvas.crop.fit_aspect(dw, dh);
                }

                if self.canvas.crop.aspect == CropAspect::Custom {
                    ui.horizontal(|ui| {
                        let cw_chg = ui.add(egui::DragValue::new(&mut self.canvas.crop.custom_w).range(0.5..=100.0).speed(0.1).prefix("W ")).changed();
                        ui.label(":");
                        let ch_chg = ui.add(egui::DragValue::new(&mut self.canvas.crop.custom_h).range(0.5..=100.0).speed(0.1).prefix("H ")).changed();
                        if cw_chg || ch_chg {
                            self.canvas.crop.fit_aspect(dw, dh);
                        }
                    });
                }

                if self.canvas.crop.aspect != CropAspect::Freeform && self.canvas.crop.aspect != CropAspect::R1x1 {
                    if ui.button("⇄ Swap Portrait / Landscape").clicked() {
                        self.canvas.crop.flipped = !self.canvas.crop.flipped;
                        self.canvas.crop.fit_aspect(dw, dh);
                    }
                }

                ui.add_space(4.0);
                ui.label(egui::RichText::new("Composition Guide").size(11.0).strong());
                egui::ComboBox::from_id_salt("kroma_crop_guide")
                    .width((ui.available_width() - 4.0).max(140.0))
                    .selected_text(self.canvas.crop.guide.label())
                    .show_ui(ui, |ui| {
                        for g in CropGuide::ALL {
                            ui.selectable_value(&mut self.canvas.crop.guide, g, g.label());
                        }
                    });
                if self.canvas.crop.guide == CropGuide::GoldenSpiral {
                    if ui.small_button("↻ Flip Golden Spiral Orientation").clicked() {
                        self.canvas.crop.spiral_orient = (self.canvas.crop.spiral_orient + 1) % 4;
                    }
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if let Some(ref mut doc) = self.doc {
                        if ui.button(egui::RichText::new("✔ Apply Crop (Enter)").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                            self.canvas.commit_crop(doc, self.history, self.status);
                            *self.doc_dirty = true;
                        }
                    }
                    if ui.button("Reset").clicked() {
                        self.canvas.crop.reset(dw, dh);
                    }
                });
                return;
            }

            if tool_kind == ToolKind::Liquify {
                let is_nd_layer = self.doc.as_ref().and_then(|d| d.active_layer_ref()).is_some_and(|l| {
                    matches!(l.kind, kroma_core::LayerKind::Adjustment(kroma_core::AdjustmentSpec::Liquify { .. }))
                });
                if is_nd_layer {
                    egui::Frame::NONE
                        .fill(Color32::from_rgb(28, 48, 60))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(80, 195, 235)))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(6, 4))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new("🌀 Editing Non-Destructive Liquify Layer")
                                    .size(10.8)
                                    .strong()
                                    .color(Color32::from_rgb(130, 230, 255)),
                            );
                            ui.label(
                                egui::RichText::new("Every stroke saves live (Ctrl+Z undoes stroke). Toggle eye, fade Opacity, or dial Warp Intensity in ⚙ Layer Settings.")
                                    .size(9.8)
                                    .color(Color32::from_rgb(175, 205, 220)),
                            );
                        });
                    ui.add_space(4.0);
                } else if let Some(ref mut doc) = self.doc {
                    if !self.canvas.liquify.mesh.has_warp() {
                        if ui
                            .button(
                                egui::RichText::new("🌀 Start Non-Destructive Liquify Layer")
                                    .strong()
                                    .color(Color32::from_rgb(125, 228, 255)),
                            )
                            .on_hover_text("Create a re-editable Non-Destructive Liquify Filter Layer above the current layer")
                            .clicked()
                        {
                            self.canvas.create_empty_liquify_filter_layer(doc, self.history, self.status);
                            *self.doc_dirty = true;
                        }
                        ui.add_space(4.0);
                    }
                }

                ui.label(egui::RichText::new("Liquify Brush Mode").size(11.0).strong());
                ui.horizontal_wrapped(|ui| {
                    for mode in mod_liquify::LiquifyMode::ALL {
                        ui.selectable_value(&mut self.canvas.liquify.mode, mode, mode.label());
                    }
                });
                ui.add_space(4.0);
                crate::ui_widgets::full_slider(ui, "Brush Size", egui::Slider::new(&mut self.brush.radius, 8.0..=1500.0).logarithmic(true));
                crate::ui_widgets::full_slider(ui, "Strength", egui::Slider::new(&mut self.canvas.liquify.strength, 0.05..=1.0));
                ui.checkbox(&mut self.canvas.liquify.show_freeze, "Show Freeze Mask (Red)");
                ui.checkbox(&mut self.canvas.liquify.show_mesh, "Show Warp Mesh Grid");
                if self.canvas.liquify.mesh.has_freeze() && ui.small_button("Clear Freeze Mask").clicked() {
                    self.canvas.liquify.mesh.clear_freeze();
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if is_nd_layer {
                        if let Some(ref mut doc) = self.doc {
                            if ui.button("✕ Reset Warp Mesh").clicked() {
                                let snap = doc.clone();
                                if let Some(l) = doc.active_layer_mut() {
                                    if let kroma_core::LayerKind::Adjustment(kroma_core::AdjustmentSpec::Liquify {
                                        ref mut disp,
                                        ..
                                    }) = l.kind
                                    {
                                        disp.fill([0.0, 0.0]);
                                    }
                                    l.layer_rev = l.layer_rev.wrapping_add(1);
                                }
                                self.history.push("Reset Liquify Filter Layer", &snap);
                                doc.bump_revision();
                                self.canvas.liquify.mesh.reset();
                                self.canvas.liquify.editing_layer_rev = doc.revision;
                                self.canvas.dirty_composite = true;
                                *self.doc_dirty = true;
                                *self.status = "Reset Non-Destructive Liquify Filter Layer mesh.".into();
                            }
                        }
                    } else {
                        if let Some(ref mut doc) = self.doc {
                            if ui
                                .add_enabled(
                                    self.canvas.liquify.mesh.has_warp(),
                                    egui::Button::new(
                                        egui::RichText::new("✨ Save as Filter Layer (Non-Destructive)")
                                            .strong()
                                            .color(Color32::from_rgb(125, 240, 165)),
                                    ),
                                )
                                .on_hover_text("Create a Non-Destructive Liquify Filter Layer — original pixels untouched!")
                                .clicked()
                            {
                                self.canvas.commit_liquify_as_filter_layer(doc, self.history, self.status);
                                *self.doc_dirty = true;
                            }
                            if ui
                                .add_enabled(
                                    self.canvas.liquify.mesh.has_warp(),
                                    egui::Button::new("✔ Bake to Layer (Enter)"),
                                )
                                .on_hover_text("Apply warp destructively into the active Paint Layer")
                                .clicked()
                            {
                                self.canvas.commit_liquify(doc, self.history, self.status);
                                *self.doc_dirty = true;
                            }
                        }
                        if ui.button("Reset").clicked() {
                            self.canvas.liquify.reset();
                        }
                    }
                });
                return;
            }

            if tool_kind == ToolKind::Select {
                ui.label(egui::RichText::new("Selection Shape").size(11.0).strong());
                ui.horizontal_wrapped(|ui| {
                    for st in SelectSubTool::ALL {
                        ui.selectable_value(&mut self.canvas.select.sub_tool, st, st.label());
                    }
                });
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label("Mode:");
                    ui.selectable_value(&mut self.canvas.select.op, kroma_core::SelectionOp::Replace, "Replace");
                    ui.selectable_value(&mut self.canvas.select.op, kroma_core::SelectionOp::Add, "+Add");
                    ui.selectable_value(&mut self.canvas.select.op, kroma_core::SelectionOp::Subtract, "-Sub");
                });
                crate::ui_widgets::full_slider(ui, "Feather px", egui::Slider::new(&mut self.canvas.select.feather_px, 0.0..=60.0));
                if self.canvas.select.sub_tool == SelectSubTool::MagicWand {
                    crate::ui_widgets::full_slider(ui, "Tolerance", egui::Slider::new(&mut self.canvas.select.wand_tolerance, 2.0..=140.0));
                    ui.checkbox(&mut self.canvas.select.wand_contiguous, "Contiguous Flood Fill");
                }
                ui.label(egui::RichText::new("Shift+Drag = Add · Alt+Drag = Subtract").size(9.5).color(Color32::from_rgb(150, 168, 185)));
                ui.separator();
                if let Some(ref mut doc) = self.doc {
                    let has_sel = doc.selection.is_some();
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(has_sel, egui::Button::new("Invert")).clicked() {
                            doc.invert_selection();
                            self.canvas.select.contour_dirty = true;
                        }
                        if ui.add_enabled(has_sel, egui::Button::new("→ Layer Mask")).clicked() {
                            self.history.push("Selection to Mask", doc);
                            doc.selection_to_active_mask();
                            self.canvas.dirty_composite = true;
                            *self.doc_dirty = true;
                            *self.status = "Converted active selection into Layer Transparency Mask!".into();
                        }
                        if ui.add_enabled(has_sel, egui::Button::new("Clear Pixels (Del)")).clicked() {
                            self.history.push("Clear Selection", doc);
                            doc.delete_selected_pixels();
                            self.canvas.dirty_composite = true;
                            *self.doc_dirty = true;
                        }
                        if ui.add_enabled(has_sel, egui::Button::new("Deselect (Ctrl+D)")).clicked() {
                            doc.clear_selection();
                            self.canvas.select.contour_dirty = true;
                        }
                    });
                }
                return;
            }

            if tool_kind == ToolKind::Gradient {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.canvas.gradient.kind, kroma_core::GradientKind::Linear, "Linear");
                    ui.selectable_value(&mut self.canvas.gradient.kind, kroma_core::GradientKind::Radial, "Radial");
                });
                ui.checkbox(&mut self.canvas.gradient.transparent_b, "Foreground → Transparent");
                ui.checkbox(&mut self.canvas.gradient.reverse, "Reverse Direction");
                crate::ui_widgets::full_slider(ui, "Opacity", egui::Slider::new(&mut self.brush.opacity, 0.05..=1.0));
                if !self.canvas.gradient.transparent_b {
                    ui.horizontal(|ui| {
                        ui.label("End Color:");
                        let mut cb = Color32::from_rgba_unmultiplied(
                            self.canvas.gradient.color_b[0],
                            self.canvas.gradient.color_b[1],
                            self.canvas.gradient.color_b[2],
                            self.canvas.gradient.color_b[3],
                        );
                        if ui.color_edit_button_srgba(&mut cb).changed() {
                            self.canvas.gradient.color_b = cb.to_array();
                        }
                    });
                }
                ui.separator();
                ui.label(
                    egui::RichText::new("Drag on canvas (hold Shift for 45° snap).\nWorks on Paint Layers, Masks & live Gradient Fill Layers!")
                        .size(10.0)
                        .color(Color32::from_rgb(175, 165, 225)),
                );
                return;
            }

            if !matches!(tool_kind, ToolKind::AiSamClick | ToolKind::PatchLasso) {
                crate::ui_widgets::full_slider(ui, "Size (r)", egui::Slider::new(&mut self.brush.radius, 2.0..=2500.0).logarithmic(true));
                crate::ui_widgets::full_slider(ui, "Hardness", egui::Slider::new(&mut self.brush.hardness, 0.0..=1.0));
                crate::ui_widgets::full_slider(ui, "Opacity", egui::Slider::new(&mut self.brush.opacity, 0.05..=1.0));
                if tool_kind == ToolKind::Brush {
                    crate::ui_widgets::full_slider(ui, "Flow", egui::Slider::new(&mut self.brush.flow, 0.01..=1.0));
                    crate::ui_widgets::full_slider(ui, "Stabilizer", egui::Slider::new(&mut self.brush.smoothing, 0.0..=0.90));
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("Tip: {}", self.brush.tip.label())).size(10.5).color(Color32::from_rgb(155, 200, 235)));
                        if ui.button("⚙ Brush Editor (F5)").clicked() {
                            self.brush_ui.editor_open = !self.brush_ui.editor_open;
                        }
                    });
                }
            }

            if tool_kind == ToolKind::WaveletBrush {
                crate::ui_widgets::full_slider(ui, "Edge Protect", egui::Slider::new(&mut self.brush.edge_protect, 0.0..=1.0));
            }

            let uses_pressure = matches!(tool_kind, ToolKind::Brush | ToolKind::WaveletBrush);
            ui.separator();
            if uses_pressure {
                ui.label(egui::RichText::new("Stylus / Tablet Dynamics").size(11.0).strong());
                ui.checkbox(&mut self.brush.pressure_size, "Pressure → Brush Size");
                ui.checkbox(&mut self.brush.pressure_flow, "Pressure → Flow (Glaze)");
                ui.checkbox(&mut self.brush.pressure_opacity, "Pressure → Opacity");
            } else if matches!(tool_kind, ToolKind::CloneStamp | ToolKind::HealingBrush | ToolKind::SpotHeal) {
                ui.label(
                    egui::RichText::new("Retouch tools run at full chosen size & opacity (tablet pressure ignored).")
                        .size(10.0)
                        .color(Color32::from_rgb(145, 195, 225)),
                );
            }

            match tool_kind {
                ToolKind::CloneStamp | ToolKind::HealingBrush => {
                    ui.separator();
                    ui.label(
                        egui::RichText::new("Ctrl + Click on canvas = Set clean source.\nHover to preview donor live inside brush!")
                            .size(10.5)
                            .color(Color32::from_rgb(125, 210, 255)),
                    );
                    if self.canvas.clone_source.is_some() && ui.button("Reset Source").clicked() {
                        self.canvas.clone_source = None;
                        self.canvas.clone_offset = None;
                    }
                }
                ToolKind::PatchLasso => {
                    ui.separator();
                    crate::ui_widgets::full_slider(ui, "Edge Feather", egui::Slider::new(&mut self.brush.radius, 10.0..=80.0));
                    ui.label(
                        egui::RichText::new("1. Draw lasso around unwanted spot\n2. Drag inside lasso to clean area\n3. Esc clears lasso")
                            .size(10.5)
                            .color(Color32::from_rgb(215, 165, 255)),
                    );
                }
                ToolKind::AiRemoveBrush => {
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                self.ai.busy_label.is_none() && self.canvas.has_ai_remove_mask(),
                                egui::Button::new("✨ Run Big-LaMa Remove"),
                            )
                            .clicked()
                        {
                            *self.pending_action = PendingUiAction::RunAiLamaRemove;
                        }
                        if ui.button("Clear Red").clicked() {
                            self.canvas.clear_ai_remove_mask();
                        }
                    });
                }
                ToolKind::AiSamClick => {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("Left-Click (+Include) · Alt+Click (-Exclude)\nPoints: {}", self.canvas.sam_points.len()))
                            .size(10.5)
                            .color(Color32::from_rgb(130, 235, 170)),
                    );
                    ui.checkbox(&mut self.ai.sam_invert, "Invert Mask");
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                self.ai.busy_label.is_none() && !self.canvas.sam_points.is_empty(),
                                egui::Button::new("✨ Run SAM 2.1 Mask"),
                            )
                            .clicked()
                        {
                            *self.pending_action = PendingUiAction::RunAiSamMask;
                        }
                        if ui.button("Clear Pts").clicked() {
                            self.canvas.sam_points.clear();
                        }
                    });
                }
                _ => {}
            }
        });
    }

    fn show_filters_panel(&mut self, ui: &mut egui::Ui) {
        if self.doc.is_none() {
            ui.centered_and_justified(|ui| {
                ui.label(egui::RichText::new("Open an image to use Filters").color(Color32::from_rgb(135, 145, 155)));
            });
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            let enabled_indices: Vec<usize> = self
                .registry
                .filters
                .iter()
                .enumerate()
                .filter_map(|(i, f)| f.enabled.then_some(i))
                .collect();

            if enabled_indices.is_empty() {
                ui.label("All filter modules disabled (re-enable in Modules tab).");
                return;
            }
            if !enabled_indices.contains(&self.live_filter.selected_idx) {
                self.live_filter.selected_idx = enabled_indices[0];
            }

            let cur_idx = self.live_filter.selected_idx;
            let cur_name = self.registry.filters[cur_idx].module.meta().name;

            ui.horizontal(|ui| {
                ui.label("Filter:");
                egui::ComboBox::from_id_salt("kroma_filter_select")
                    .width(ui.available_width().max(130.0))
                    .selected_text(cur_name)
                    .show_ui(ui, |ui| {
                        for &i in &enabled_indices {
                            let name = self.registry.filters[i].module.meta().name;
                            if ui.selectable_value(&mut self.live_filter.selected_idx, i, name).changed() {
                                self.live_filter.last_preview_idx = None;
                            }
                        }
                    });
            });

            let cur_idx = self.live_filter.selected_idx;
            let rf = &mut self.registry.filters[cur_idx];
            let meta = rf.module.meta();
            let supports_preview = rf.module.supports_live_preview();

            ui.add_space(4.0);
            ui.label(egui::RichText::new(meta.description).size(10.5).color(Color32::from_rgb(165, 178, 190)));
            ui.separator();

            if supports_preview {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.live_filter.preview_enabled, "👁 Live Canvas Preview");
                    if self.live_filter.preview_enabled {
                        ui.checkbox(&mut self.canvas.preview_split, "Split");
                    }
                });
                ui.add_space(4.0);
            }

            for spec in rf.module.params() {
                match spec.kind {
                    ParamKind::Float { min, max, default, suffix } => {
                        let entry = rf.values.floats.entry(spec.key.to_owned()).or_insert(default);
                        let mut sl = egui::Slider::new(entry, min..=max);
                        if !suffix.is_empty() {
                            sl = sl.suffix(suffix);
                        }
                        if crate::ui_widgets::full_slider(ui, spec.label, sl).changed() && supports_preview {
                            self.live_filter.preview_enabled = true;
                        }
                    }
                    ParamKind::Bool { default } => {
                        let entry = rf.values.bools.entry(spec.key.to_owned()).or_insert(default);
                        if ui.checkbox(entry, spec.label).changed() && supports_preview {
                            self.live_filter.preview_enabled = true;
                        }
                    }
                    ParamKind::Choice { options, default } => {
                        let entry = rf.values.choices.entry(spec.key.to_owned()).or_insert(default);
                        let sel_txt = options.get(*entry).copied().unwrap_or("");
                        ui.horizontal(|ui| {
                            ui.label(spec.label);
                            egui::ComboBox::from_id_salt(("param_choice", meta.id, spec.key))
                                .selected_text(sel_txt)
                                .show_ui(ui, |ui| {
                                    for (oi, &opt) in options.iter().enumerate() {
                                        if ui.selectable_value(entry, oi, opt).changed() && supports_preview {
                                            self.live_filter.preview_enabled = true;
                                        }
                                    }
                                });
                        });
                    }
                }
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let apply_btn = egui::Button::new(
                    egui::RichText::new(format!("✔ Apply {}", meta.name)).strong().color(Color32::WHITE),
                )
                .fill(Color32::from_rgb(42, 125, 175));
                if ui.add(apply_btn).clicked() {
                    *self.pending_action = PendingUiAction::ApplySelectedFilter;
                }
                if ui.button("Reset").clicked() {
                    rf.values = ParamValues::from_specs(&rf.module.params());
                }
            });
        });
    }

    fn show_ai_studio_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.strong("Local AI Models Folder");
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&self.ai.config.models_dir)
                            .size(10.0)
                            .color(Color32::from_rgb(175, 195, 215)),
                    )
                    .truncate(),
                );
                if ui.button("Browse…").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.ai.config.models_dir = dir.display().to_string();
                        let _ = mod_ai::save_config(&self.ai.config);
                        self.ai.rescan();
                        *self.status = format!("AI Models folder set to {}", self.ai.config.models_dir);
                    }
                }
                if ui.button("↻").clicked() {
                    self.ai.rescan();
                }
            });

            ui.horizontal_wrapped(|ui| {
                let pill = |ui: &mut egui::Ui, ok: bool, label: &str| {
                    let col = if ok { Color32::from_rgb(110, 235, 155) } else { Color32::from_rgb(245, 110, 110) };
                    ui.label(egui::RichText::new(format!("● {label}")).size(10.5).color(col));
                };
                pill(ui, self.ai.status.engine_path.is_some(), "Engine");
                pill(ui, self.ai.status.birefnet, "BiRefNet");
                pill(ui, self.ai.status.lama, "Big-LaMa");
                pill(ui, self.ai.status.sam, "SAM 2.1");
            });

            if let Some(ref busy) = self.ai.busy_label {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(egui::RichText::new(busy).color(Color32::from_rgb(100, 210, 255)).strong());
                });
            }

            let idle = self.doc.is_some() && self.ai.busy_label.is_none() && self.ai.status.engine_path.is_some();

            ui.separator();
            ui.strong("1-Click AI Studio Backdrop Clean");
            ui.horizontal(|ui| {
                let modes = ["Smooth Gradient", "Solid Even", "Pure White"];
                egui::ComboBox::from_id_salt("ai_bg_mode")
                    .selected_text(modes[self.ai.bg_mode])
                    .show_ui(ui, |ui| {
                        for (i, m) in modes.iter().enumerate() {
                            ui.selectable_value(&mut self.ai.bg_mode, i, *m);
                        }
                    });
            });
            crate::ui_widgets::full_slider(ui, "Evenness", egui::Slider::new(&mut self.ai.bg_evenness, 0.0..=1.0));
            crate::ui_widgets::full_slider(ui, "Speck & Footprint Scrub", egui::Slider::new(&mut self.ai.bg_specks, 0.0..=1.0));
            crate::ui_widgets::full_slider(ui, "Keep Floor Shadows", egui::Slider::new(&mut self.ai.bg_shadows, 0.0..=1.0));
            crate::ui_widgets::full_slider(ui, "Paper Grain", egui::Slider::new(&mut self.ai.bg_grain, 0.0..=1.0));
            if ui
                .add_enabled(
                    idle && self.ai.status.birefnet,
                    egui::Button::new(egui::RichText::new("✨ Clean Studio Backdrop (AI)").strong()),
                )
                .clicked()
            {
                *self.pending_action = PendingUiAction::RunAiBackdropClean;
            }

            ui.separator();
            ui.strong("AI Subject Mask (BiRefNet-Lite)");
            crate::ui_widgets::full_slider(ui, "Choke / Expand px", egui::Slider::new(&mut self.ai.matte_choke, -6.0..=6.0));
            crate::ui_widgets::full_slider(ui, "Feather px", egui::Slider::new(&mut self.ai.matte_feather, 0.0..=12.0));
            ui.checkbox(&mut self.ai.matte_invert, "Invert Mask (Select Background)");
            if ui
                .add_enabled(idle && self.ai.status.birefnet, egui::Button::new("✂ Generate Subject Mask"))
                .clicked()
            {
                *self.pending_action = PendingUiAction::RunAiSubjectMask;
            }

            ui.separator();
            ui.strong("AI Object Removal (Big-LaMa)");
            ui.horizontal(|ui| {
                if ui.button("1. Paint Red Mask").clicked() {
                    if let Some(i) = self.registry.find_tool_by_id("kroma.ai.remove_brush") {
                        *self.active_tool = i;
                    }
                }
                if ui
                    .add_enabled(idle && self.ai.status.lama && self.canvas.has_ai_remove_mask(), egui::Button::new("2. ✨ Remove"))
                    .clicked()
                {
                    *self.pending_action = PendingUiAction::RunAiLamaRemove;
                }
                if ui.button("Clear").clicked() {
                    self.canvas.clear_ai_remove_mask();
                }
            });

            ui.separator();
            ui.strong("AI Click-to-Select (SAM 2.1)");
            ui.horizontal(|ui| {
                if ui.button("1. Click Tool").clicked() {
                    if let Some(i) = self.registry.find_tool_by_id("kroma.ai.sam_click") {
                        *self.active_tool = i;
                    }
                }
                if ui
                    .add_enabled(idle && self.ai.status.sam && !self.canvas.sam_points.is_empty(), egui::Button::new("2. ✨ Create Mask"))
                    .clicked()
                {
                    *self.pending_action = PendingUiAction::RunAiSamMask;
                }
                if ui.button("Clear").clicked() {
                    self.canvas.sam_points.clear();
                }
            });
        });
    }

    fn show_modules_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.label(
                egui::RichText::new("Kroma Modular Frame: toggle any tool or filter ON/OFF live!")
                    .size(10.5)
                    .color(Color32::from_rgb(165, 180, 195)),
            );
            ui.separator();
            ui.strong("Tool & Brush Modules");
            for t in &mut self.registry.tools {
                let m = t.module.meta();
                ui.checkbox(&mut t.enabled, format!("{} v{}", m.name, m.version))
                    .on_hover_text(format!("ID: {}\n{}", m.id, m.description));
            }
            ui.separator();
            ui.strong("Filter Modules");
            for f in &mut self.registry.filters {
                let m = f.module.meta();
                ui.checkbox(&mut f.enabled, format!("{} v{}", m.name, m.version))
                    .on_hover_text(format!("ID: {}\n{}", m.id, m.description));
            }
        });
    }
}

impl eframe::App for KromaApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !self.theme_applied {
            apply_krita_theme(&ctx);
            self.theme_applied = true;
        }
        // Reliable X11/XWayland/Wayland maximized launch: sends ViewportCommand::Maximized(true)
        // right after the OS window maps so Linux window managers never ignore startup maximize!
        match self.startup_maximize_step {
            0 => {
                self.startup_maximize_step = 1;
                ctx.request_repaint();
            }
            1 => {
                self.startup_maximize_step = 2;
                ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            }
            _ => {}
        }
        if (self.ui_scale - self.ui_scale_applied).abs() > 1e-4 {
            self.ui_scale_applied = self.ui_scale;
            ctx.set_zoom_factor(self.ui_scale.clamp(0.80, 1.60));
        }

        // F11 toggles borderless fullscreen anytime (Kroma starts Maximized by default!)
        if !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            self.is_fullscreen = !self.is_fullscreen;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.is_fullscreen));
            self.status = if self.is_fullscreen {
                "Entered Fullscreen mode (press F11 to return to maximized window).".into()
            } else {
                "Exited Fullscreen mode.".into()
            };
        }

        // Dynamic Window Title — ONLY send ViewportCommand::Title when the string actually changes!
        // (Sending ViewportCommand::Title every frame forced a nonstop 60-144 FPS idle repaint loop!)
        let win_title = match &self.doc {
            Some(d) => format!("{}{} — Kroma Studio", d.title, if self.doc_dirty { "*" } else { "" }),
            None => "Kroma Studio".into(),
        };
        if win_title != self.last_win_title {
            self.last_win_title = win_title.clone();
            ctx.send_viewport_cmd(ViewportCommand::Title(win_title));
        }

        // Sync active_doc_id if the user clicked a different Document tab in egui_dock!
        if let Some((_, active_tab)) = self.dock_state.find_active_focused() {
            if let KromaTab::Document(focused_id) = *active_tab {
                if self.active_doc_id != Some(focused_id) {
                    self.activate_doc(focused_id);
                }
            }
        }

        // Intercept Window Close if ANY open document has unsaved edits
        if ctx.input(|i| i.viewport().close_requested()) && self.has_any_dirty_doc() && !self.allow_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.dialog = ActiveDialog::ConfirmCloseApp;
        }

        // Zero-CPU focus auto-reload for Linked File Layers (checks mtime ONLY when returning to Kroma!)
        let is_focused = ctx.input(|i| i.focused);
        if is_focused && !self.was_window_focused {
            self.check_auto_reload_file_layers();
        }
        self.was_window_focused = is_focused;

        // Multi-file Drag-and-Drop onto Kroma — opens ALL dropped files as separate tabs!
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        for drop_path in dropped {
            self.load_from_path(&drop_path);
        }

        self.poll_ai_job();
        self.poll_gmic_job();
        self.poll_ofx_job(&ctx);
        self.poll_save_job(&ctx);
        self.poll_automation_bridge(&ctx);
        self.poll_script_job();
        if self.ai.busy_label.is_some() || self.gmic.busy || self.script_busy.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }

        // Zero-CPU idle tablet monitoring: pointer motion already drives frames; schedule only a
        // single delayed check (360ms) when stylus goes idle so the status bar flips back to Ready.
        let tablet_snap = self.tablet.snapshot();
        if tablet_snap.stylus_active {
            if !self.stylus_idle_scheduled {
                self.stylus_idle_scheduled = true;
                ctx.request_repaint_after(std::time::Duration::from_millis(360));
            }
        } else {
            self.stylus_idle_scheduled = false;
        }

        self.update_live_filter_preview();

        // Customizable Global Keyboard Shortcuts (Krita-default bindings, editable in Settings -> Keyboard Shortcuts!)
        if !ctx.egui_wants_keyboard_input()
            && matches!(self.dialog, ActiveDialog::None)
            && !self.shortcut_editor.open
        {
            let triggered = ctx.input(|i| self.shortcuts.triggered_action(i));
            if let Some(action) = triggered {
                match action {
                    ShortcutAction::BrushEditor => {
                        self.brush_ui.editor_open = !self.brush_ui.editor_open;
                    }
                    ShortcutAction::ToggleToolRail => {
                        self.show_tool_rail = !self.show_tool_rail;
                    }
                    ShortcutAction::ToggleRulers => {
                        self.show_rulers = !self.show_rulers;
                        self.status = if self.show_rulers {
                            "Canvas Rulers shown (drag from top/left ruler to add precision guides!).".into()
                        } else {
                            "Canvas Rulers hidden (Ctrl+R to show).".into()
                        };
                    }
                    ShortcutAction::ToggleGuides => {
                        self.show_guides = !self.show_guides;
                        self.status = if self.show_guides {
                            "Precision Guides shown.".into()
                        } else {
                            "Precision Guides hidden (Ctrl+; to show).".into()
                        };
                    }
                    ShortcutAction::SplitCanvasSideBySide => {
                        self.split_canvas_side_by_side();
                    }
                    ShortcutAction::ToggleSoftProof => {
                        if let Some(ref mut d) = self.doc {
                            d.soft_proof_cmyk = !d.soft_proof_cmyk;
                            self.canvas.dirty_composite = true;
                            self.status = if d.soft_proof_cmyk {
                                "CMYK Coated Press Soft-Proof ON".into()
                            } else {
                                "CMYK Soft-Proof OFF".into()
                            };
                        }
                    }
                    ShortcutAction::ToggleGamutWarning => {
                        if let Some(ref mut d) = self.doc {
                            d.gamut_warning = !d.gamut_warning;
                            self.canvas.dirty_composite = true;
                            self.status = if d.gamut_warning {
                                "Out-of-Gamut Warning Overlay ON".into()
                            } else {
                                "Out-of-Gamut Warning Overlay OFF".into()
                            };
                        }
                    }
                    ShortcutAction::NewCanvas => {
                        self.dialog = ActiveDialog::NewCanvas {
                            width: 2000,
                            height: 3000,
                            depth: self.doc.as_ref().map(|d| d.depth).unwrap_or(ColorDepth::U16),
                            gamma: self.doc.as_ref().map(|d| d.gamma).unwrap_or(GammaSpace::Srgb),
                            gamut: self.doc.as_ref().map(|d| d.gamut).unwrap_or(ColorGamut::Srgb),
                        };
                    }
                    ShortcutAction::OpenFile => self.open_file_dialog(),
                    ShortcutAction::Save => {
                        self.save_project();
                    }
                    ShortcutAction::SaveAs => {
                        self.save_project_as_dialog();
                    }
                    ShortcutAction::Export => self.export_image_dialog(),
                    ShortcutAction::CloseDocument => self.request_close_active_image(),
                    ShortcutAction::Quit => {
                        if self.has_any_dirty_doc() {
                            self.dialog = ActiveDialog::ConfirmCloseApp;
                        } else {
                            self.allow_close = true;
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                    }
                    ShortcutAction::Undo => {
                        let on_ai_remove = self
                            .registry
                            .tools
                            .get(self.active_tool)
                            .is_some_and(|t| t.module.kind() == ToolKind::AiRemoveBrush);
                        if on_ai_remove && self.canvas.has_ai_remove_mask() {
                            self.canvas.clear_ai_remove_mask();
                            self.status = "Cleared AI Remove red mask.".into();
                        } else if let Some(ref mut d) = self.doc {
                            if let Some(lbl) = self.history.undo(d) {
                                self.canvas.dirty_composite = true;
                                self.doc_dirty = true;
                                self.status = format!("Undid: {lbl}");
                            }
                        }
                    }
                    ShortcutAction::Redo => {
                        if let Some(ref mut d) = self.doc {
                            if let Some(lbl) = self.history.redo(d) {
                                self.canvas.dirty_composite = true;
                                self.doc_dirty = true;
                                self.status = format!("Redid: {lbl}");
                            }
                        }
                    }
                    ShortcutAction::SelectAll => {
                        if let Some(ref mut d) = self.doc {
                            d.selection = Some(LayerMask::reveal_all(d.width, d.height));
                            self.canvas.select.contour_dirty = true;
                            self.status = "Selected all pixels.".into();
                        }
                    }
                    ShortcutAction::Deselect => {
                        if let Some(ref mut d) = self.doc {
                            d.clear_selection();
                            self.canvas.select.contour_dirty = true;
                            self.status = "Deselected.".into();
                        }
                    }
                    ShortcutAction::ClearSelection => {
                        if let Some(ref mut d) = self.doc {
                            if d.selection.is_some() {
                                let snap = d.clone();
                                if d.delete_selected_pixels() {
                                    self.history.push("Clear Selection", &snap);
                                    self.canvas.dirty_composite = true;
                                    self.doc_dirty = true;
                                    self.status = "Cleared selected pixels on active layer.".into();
                                }
                            }
                        }
                    }
                    ShortcutAction::InvertColorsOrMask => {
                        if let Some(ref mut d) = self.doc {
                            let snap = d.clone();
                            if let Some(msg) = d.invert_active() {
                                self.history.push(msg, &snap);
                                self.doc_dirty = true;
                                self.canvas.dirty_composite = true;
                                self.status = format!("{msg}.");
                            }
                        }
                    }
                    ShortcutAction::InvertSelection => {
                        if let Some(ref mut d) = self.doc {
                            if d.selection.is_some() {
                                d.invert_selection();
                                self.canvas.select.contour_dirty = true;
                                self.status = "Inverted Selection.".into();
                            }
                        }
                    }
                    ShortcutAction::NewPaintLayer => {
                        if let Some(ref mut d) = self.doc {
                            self.history.push("Add Layer", d);
                            let n = d.layers.len() + 1;
                            d.add_layer(
                                format!("Paint Layer {n}"),
                                RgbaImage::new_transparent_for_depth(d.width, d.height, d.depth),
                            );
                            self.doc_dirty = true;
                            self.canvas.dirty_composite = true;
                            self.status = format!("Added Paint Layer {n}.");
                        }
                    }
                    ShortcutAction::DuplicateLayer => {
                        if let Some(ref mut d) = self.doc {
                            self.history.push("Duplicate Layer", d);
                            d.duplicate_active_layer();
                            self.doc_dirty = true;
                            self.canvas.dirty_composite = true;
                            self.status = "Duplicated active layer.".into();
                        }
                    }
                    ShortcutAction::MergeLayers => {
                        if let Some(ref mut d) = self.doc {
                            self.history.push("Merge Layers", d);
                            if d.merge_selected_or_down() {
                                self.doc_dirty = true;
                                self.canvas.dirty_composite = true;
                                self.status = "Merged layers.".into();
                            }
                        }
                    }
                    ShortcutAction::GroupLayers => {
                        if let Some(ref mut d) = self.doc {
                            self.history.push("Group Layers", d);
                            let n = d.layers.iter().filter(|l| l.is_group).count() + 1;
                            d.group_selected(format!("Layer Group {n}"));
                            self.doc_dirty = true;
                            self.canvas.dirty_composite = true;
                            self.status = format!("Grouped selected layer(s) into Layer Group {n}.");
                        }
                    }
                    ShortcutAction::IsolateLayer => {
                        if let Some(ref mut d) = self.doc {
                            if let Some(msg) = d.toggle_isolate_active() {
                                self.canvas.dirty_composite = true;
                                self.status = msg;
                            }
                        }
                    }
                    ShortcutAction::ZoomIn => {
                        self.canvas.zoom = (self.canvas.zoom * 1.25).clamp(0.05, 16.0);
                    }
                    ShortcutAction::ZoomOut => {
                        self.canvas.zoom = (self.canvas.zoom / 1.25).clamp(0.05, 16.0);
                    }
                    ShortcutAction::Zoom100 => {
                        self.canvas.zoom = 1.0;
                        self.canvas.pan = Vec2::ZERO;
                    }
                    ShortcutAction::ZoomFit => {
                        self.canvas.initialized_fit = false;
                    }
                    ShortcutAction::ToolBrush => self.select_tool_by_id("kroma.brush.soft"),
                    ShortcutAction::ToolEraser => self.select_tool_by_id("kroma.brush.eraser"),
                    ShortcutAction::ToolMove => self.select_tool_by_id("kroma.transform.move"),
                    ShortcutAction::ToolTransform => self.select_tool_by_id("kroma.transform.free"),
                    ShortcutAction::ToolCrop => self.select_tool_by_id("kroma.transform.crop"),
                    ShortcutAction::ToolGradient => self.select_tool_by_id("kroma.paint.gradient"),
                    ShortcutAction::ToolSelect => self.select_tool_by_id("kroma.select.classic"),
                    ShortcutAction::ToolLiquify => self.select_tool_by_id("kroma.liquify.warp"),
                    ShortcutAction::ToolClone => self.select_tool_by_id("kroma.retouch.clone"),
                    ShortcutAction::ToolHeal => self.select_tool_by_id("kroma.retouch.heal"),
                    ShortcutAction::ToolSpotHeal => self.select_tool_by_id("kroma.retouch.spot_heal"),
                    ShortcutAction::ToolSmudge => self.select_tool_by_id("kroma.retouch.smudge"),
                    ShortcutAction::ToolWavelet => self.select_tool_by_id("kroma.retouch.wavelet_brush"),
                    ShortcutAction::SwapFgBg => self.color_ui.swap_fg_bg(&mut self.brush.color),
                    ShortcutAction::ResetBw => self.color_ui.reset_default_bw(&mut self.brush.color),
                    ShortcutAction::BrushSmaller => {
                        self.brush.radius = (self.brush.radius * 0.85).clamp(2.0, 2500.0);
                    }
                    ShortcutAction::BrushLarger => {
                        self.brush.radius = (self.brush.radius * 1.18).clamp(2.0, 2500.0);
                    }
                    ShortcutAction::OpacityDown => {
                        self.brush.opacity = (self.brush.opacity - 0.10).clamp(0.05, 1.0);
                    }
                    ShortcutAction::OpacityUp => {
                        self.brush.opacity = (self.brush.opacity + 0.10).clamp(0.05, 1.0);
                    }
                }
            }
        }

        let has_doc = self.doc.is_some();

        // 1. Classic Krita Menu Bar
        egui::Panel::top("kroma_menu_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("New Canvas…              Ctrl+N").clicked() {
                        ui.close();
                        self.dialog = ActiveDialog::NewCanvas {
                            width: 2000,
                            height: 3000,
                            depth: self.doc.as_ref().map(|d| d.depth).unwrap_or(ColorDepth::U16),
                            gamma: self.doc.as_ref().map(|d| d.gamma).unwrap_or(GammaSpace::Srgb),
                            gamut: self.doc.as_ref().map(|d| d.gamut).unwrap_or(ColorGamut::Srgb),
                        };
                    }
                    if ui.button("Open…                    Ctrl+O").clicked() {
                        ui.close();
                        self.open_file_dialog();
                    }
                    if ui.add_enabled(has_doc, egui::Button::new("🔗 Add Linked File Layer…")).clicked() {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            add_linked_file_layer_dialog(
                                d,
                                &mut self.history,
                                &mut self.thumbs,
                                &mut self.canvas.dirty_composite,
                                &mut self.status,
                            );
                            if self.canvas.dirty_composite {
                                self.doc_dirty = true;
                            }
                        }
                    }
                    if ui.add_enabled(has_doc, egui::Button::new("Import Image as Layer…")).clicked() {
                        ui.close();
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Images", &["png", "jpg", "jpeg", "tif", "tiff", "webp"])
                            .pick_file()
                        {
                            self.insert_image_as_layer(&p);
                        }
                    }
                    if ui.button("▦ Start Gallery / Recent Browser").clicked() {
                        ui.close();
                        if let Some(loc) = self.dock_state.find_tab(&KromaTab::Canvas) {
                            let _ = self.dock_state.set_active_tab(loc);
                        } else if let Some(aid) = self.active_doc_id {
                            if let Some(loc) = self.dock_state.find_tab(&KromaTab::Document(aid)) {
                                if let Some(leaf) = self.dock_state[loc.surface][loc.node].get_leaf_mut() {
                                    leaf.append_tab(KromaTab::Canvas);
                                }
                                if let Some(loc2) = self.dock_state.find_tab(&KromaTab::Canvas) {
                                    let _ = self.dock_state.set_active_tab(loc2);
                                }
                            } else {
                                self.focus_or_open_tab(KromaTab::Canvas);
                            }
                        } else {
                            self.focus_or_open_tab(KromaTab::Canvas);
                        }
                    }
                    ui.menu_button("Open Recent", |ui| {
                        if self.recent_files.is_empty() {
                            ui.label(egui::RichText::new("(No recent files)").color(Color32::GRAY));
                        } else {
                            let list = self.recent_files.clone();
                            for p in list {
                                let label = p.file_name().and_then(|s| s.to_str()).unwrap_or("File");
                                if ui.button(label).on_hover_text(p.display().to_string()).clicked() {
                                    ui.close();
                                    self.load_from_path(&p);
                                }
                            }
                            ui.separator();
                            if ui.button("Clear Recent List").clicked() {
                                self.recent_files.clear();
                                save_recent_files(&[]);
                                ui.close();
                            }
                        }
                    });
                    ui.separator();
                    if ui.add_enabled(has_doc, egui::Button::new("Save (.kra)              Ctrl+S")).clicked() {
                        ui.close();
                        self.save_project();
                    }
                    if ui.add_enabled(has_doc, egui::Button::new("Save As (.kra)…     Ctrl+Shift+S")).clicked() {
                        ui.close();
                        self.save_project_as_dialog();
                    }
                    if ui.add_enabled(has_doc, egui::Button::new("Close Image              Ctrl+W")).clicked() {
                        ui.close();
                        self.request_close_active_image();
                    }
                    ui.separator();
                    if ui.add_enabled(has_doc, egui::Button::new("Export Image…       Ctrl+Shift+E")).clicked() {
                        ui.close();
                        self.export_image_dialog();
                    }
                    if ui
                        .add_enabled(has_doc, egui::Button::new("Export OpenRaster (.ora)…"))
                        .on_hover_text("Save multi-layer OpenRaster (.ora) for GIMP, Krita, MyPaint & Pinta")
                        .clicked()
                    {
                        ui.close();
                        self.save_openraster_dialog();
                    }
                    ui.separator();
                    if ui.button("Quit                     Ctrl+Q").clicked() {
                        ui.close();
                        if self.has_any_dirty_doc() {
                            self.dialog = ActiveDialog::ConfirmCloseApp;
                        } else {
                            self.allow_close = true;
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                    }
                });

                ui.menu_button("Edit", |ui| {
                    if ui.add_enabled(has_doc && self.history.can_undo(), egui::Button::new("Undo                Ctrl+Z")).clicked() {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            if let Some(lbl) = self.history.undo(d) {
                                self.canvas.dirty_composite = true;
                                self.doc_dirty = true;
                                self.status = format!("Undid: {lbl}");
                            }
                        }
                    }
                    if ui.add_enabled(has_doc && self.history.can_redo(), egui::Button::new("Redo           Ctrl+Shift+Z")).clicked() {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            if let Some(lbl) = self.history.redo(d) {
                                self.canvas.dirty_composite = true;
                                self.doc_dirty = true;
                                self.status = format!("Redid: {lbl}");
                            }
                        }
                    }
                    ui.separator();
                    let has_mask = self.doc.as_ref().and_then(|d| d.active_layer_ref()).is_some_and(|l| l.mask.is_some());
                    let has_sel = self.doc.as_ref().is_some_and(|d| d.selection.is_some());
                    if ui.add_enabled(has_doc, egui::Button::new("Invert Layer / Mask    Ctrl+I")).clicked() {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            let snap = d.clone();
                            if let Some(msg) = d.invert_active() {
                                self.history.push(msg, &snap);
                                self.doc_dirty = true;
                                self.canvas.dirty_composite = true;
                                self.status = format!("{msg} (Ctrl+I).");
                            }
                        }
                    }
                    if ui.add_enabled(has_mask, egui::Button::new("Invert Transparency Mask")).clicked() {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            let snap = d.clone();
                            if d.invert_active_mask() {
                                self.history.push("Invert Transparency Mask", &snap);
                                self.doc_dirty = true;
                                self.canvas.dirty_composite = true;
                                self.status = "Inverted Transparency Mask.".into();
                            }
                        }
                    }
                    if ui.add_enabled(has_sel, egui::Button::new("Invert Selection  Ctrl+Shift+I")).clicked() {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            d.invert_selection();
                            self.canvas.select.contour_dirty = true;
                            self.status = "Inverted Selection (Ctrl+Shift+I).".into();
                        }
                    }
                    let iso_active = self.doc.as_ref().is_some_and(|d| d.isolated_layer.is_some());
                    let iso_menu_lbl = if iso_active {
                        "Exit Isolate Layer View   Alt+I"
                    } else {
                        "Isolate Active Layer      Alt+I"
                    };
                    if ui.add_enabled(has_doc, egui::Button::new(iso_menu_lbl)).clicked() {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            if let Some(msg) = d.toggle_isolate_active() {
                                self.canvas.dirty_composite = true;
                                self.status = msg;
                            }
                        }
                    }
                    ui.separator();
                    if ui.add_enabled(has_doc, egui::Button::new("Free Transform Layer   Ctrl+T")).clicked() {
                        ui.close();
                        self.select_tool_by_id("kroma.transform.free");
                    }
                    let can_merge = self.doc.as_ref().is_some_and(|d| d.active_layer > 0);
                    if ui.add_enabled(can_merge, egui::Button::new("Merge Layer Down       Ctrl+E")).clicked() {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            self.history.push("Merge Down", d);
                            d.merge_active_down();
                            self.doc_dirty = true;
                            self.canvas.dirty_composite = true;
                        }
                    }
                });

                ui.menu_button("Image", |ui| {
                    if ui.add_enabled(has_doc, egui::Button::new("Properties (Color Depth, Gamut & Proof)…")).clicked() {
                        ui.close();
                        if let Some(ref d) = self.doc {
                            self.dialog = ActiveDialog::ImageProperties {
                                depth: d.depth,
                                gamma: d.gamma,
                                gamut: d.gamut,
                                convert_pixels: true,
                                soft_proof_cmyk: d.soft_proof_cmyk,
                                gamut_warning: d.gamut_warning,
                            };
                        }
                    }
                    if ui.add_enabled(has_doc, egui::Button::new("📷 Metadata & EXIF Info…")).clicked() {
                        ui.close();
                        if let Some(ref d) = self.doc {
                            let s = d.metadata.summary();
                            self.dialog = ActiveDialog::MetadataInfo {
                                artist: d.metadata.artist.clone().unwrap_or(s.artist),
                                copyright: d.metadata.copyright.clone().unwrap_or(s.copyright),
                                description: d.metadata.description.clone().unwrap_or(s.description),
                                software: d.metadata.software.clone().unwrap_or_else(|| {
                                    if s.software.is_empty() { "Kroma Studio".into() } else { s.software }
                                }),
                            };
                        }
                    }
                    if ui.add_enabled(has_doc, egui::Button::new("Scale Image to New Size…")).clicked() {
                        ui.close();
                        if let Some(ref d) = self.doc {
                            let aspect = d.width as f32 / d.height.max(1) as f32;
                            self.dialog = ActiveDialog::ScaleImage {
                                width: d.width,
                                height: d.height,
                                lock_aspect: true,
                                aspect,
                                filter: ResizeFilter::Lanczos3,
                            };
                        }
                    }
                    if ui.add_enabled(has_doc, egui::Button::new("Canvas Size (Extend / Recompose)…")).clicked() {
                        ui.close();
                        if let Some(ref d) = self.doc {
                            self.dialog = ActiveDialog::CanvasSize {
                                width: d.width,
                                height: d.height,
                                anchor: CanvasAnchor::Center,
                                fill: CanvasFill::White,
                            };
                        }
                    }
                    ui.separator();
                    let cur_proof = self.doc.as_ref().is_some_and(|d| d.soft_proof_cmyk);
                    let cur_gwarn = self.doc.as_ref().is_some_and(|d| d.gamut_warning);
                    if ui
                        .add_enabled(
                            has_doc,
                            egui::Button::new(format!("{} CMYK Soft-Proof            Ctrl+Y", if cur_proof { "☑" } else { "☐" })),
                        )
                        .clicked()
                    {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            d.soft_proof_cmyk = !d.soft_proof_cmyk;
                            self.canvas.dirty_composite = true;
                        }
                    }
                    if ui
                        .add_enabled(
                            has_doc,
                            egui::Button::new(format!("{} Out-of-Gamut Warning  Ctrl+Shift+Y", if cur_gwarn { "☑" } else { "☐" })),
                        )
                        .clicked()
                    {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            d.gamut_warning = !d.gamut_warning;
                            self.canvas.dirty_composite = true;
                        }
                    }
                    ui.separator();
                    ui.menu_button("Mirror", |ui| {
                        if ui.add_enabled(has_doc, egui::Button::new("Mirror Image Horizontally")).clicked() {
                            ui.close();
                            if let Some(ref mut d) = self.doc {
                                self.history.push("Mirror Horizontal", d);
                                d.mirror_horizontal();
                                self.doc_dirty = true;
                                self.canvas.dirty_composite = true;
                            }
                        }
                        if ui.add_enabled(has_doc, egui::Button::new("Mirror Image Vertically")).clicked() {
                            ui.close();
                            if let Some(ref mut d) = self.doc {
                                self.history.push("Mirror Vertical", d);
                                d.mirror_vertical();
                                self.doc_dirty = true;
                                self.canvas.dirty_composite = true;
                            }
                        }
                    });
                    ui.menu_button("Rotate", |ui| {
                        if ui.add_enabled(has_doc, egui::Button::new("Rotate Image 90° Clockwise")).clicked() {
                            ui.close();
                            if let Some(ref mut d) = self.doc {
                                self.history.push("Rotate 90° CW", d);
                                d.rotate_90_cw();
                                self.doc_dirty = true;
                                self.canvas.dirty_composite = true;
                                self.canvas.initialized_fit = false;
                            }
                        }
                        if ui.add_enabled(has_doc, egui::Button::new("Rotate Image 90° Counter-Clockwise")).clicked() {
                            ui.close();
                            if let Some(ref mut d) = self.doc {
                                self.history.push("Rotate 90° CCW", d);
                                d.rotate_90_ccw();
                                self.doc_dirty = true;
                                self.canvas.dirty_composite = true;
                                self.canvas.initialized_fit = false;
                            }
                        }
                        if ui.add_enabled(has_doc, egui::Button::new("Rotate Image 180°")).clicked() {
                            ui.close();
                            if let Some(ref mut d) = self.doc {
                                self.history.push("Rotate 180°", d);
                                d.rotate_180();
                                self.doc_dirty = true;
                                self.canvas.dirty_composite = true;
                            }
                        }
                    });
                });

                ui.menu_button("Studio", |ui| {
                    ui.menu_button("Studio Actions", |ui| {
                        let filter_list: Vec<(usize, &'static str)> = self
                            .registry
                            .filters
                            .iter()
                            .enumerate()
                            .filter(|(_, f)| f.enabled)
                            .map(|(i, f)| (i, f.module.meta().name))
                            .collect();
                        for (idx, name) in filter_list {
                            if ui.add_enabled(has_doc, egui::Button::new(name)).clicked() {
                                ui.close();
                                self.live_filter.selected_idx = idx;
                                self.live_filter.last_preview_idx = None;
                                if self.registry.filters[idx].module.supports_live_preview() {
                                    self.live_filter.preview_enabled = true;
                                }
                                self.focus_or_open_tab(KromaTab::Filters);
                            }
                        }
                    });
                    ui.separator();
                    if ui
                        .button("🔌 OpenFX 1.4 Studio…")
                        .on_hover_text("Open the OpenFX 1.4 plugin host panel")
                        .clicked()
                    {
                        ui.close();
                        self.focus_or_open_tab(KromaTab::OfxStudio);
                    }
                    ui.separator();
                    let gmic_ready = has_doc && !self.gmic.busy && self.gmic.bin_path.is_some();
                    if ui
                        .add_enabled(gmic_ready, egui::Button::new("✨ Start G'MIC-Qt (Visible Image → New Layer)…"))
                        .on_hover_text("Opens full G'MIC-Qt 4.1 (600+ filters!) on your merged photo and imports output layer(s) non-destructively!")
                        .clicked()
                    {
                        ui.close();
                        self.spawn_gmic_qt(mod_gmic::GmicInputMode::VisibleComposite, false);
                    }
                    if ui
                        .add_enabled(gmic_ready, egui::Button::new("🎨 Start G'MIC-Qt (Active Layer → New Layer)…"))
                        .on_hover_text("Opens G'MIC-Qt on ONLY the active Paint Layer (ideal for Wavelet or Retouch layers!)")
                        .clicked()
                    {
                        ui.close();
                        self.spawn_gmic_qt(mod_gmic::GmicInputMode::ActiveLayer, false);
                    }
                    if ui
                        .add_enabled(gmic_ready, egui::Button::new("🔁 Repeat Last G'MIC Filter"))
                        .on_hover_text("Instantly re-applies your last G'MIC-Qt filter without opening the dialog!")
                        .clicked()
                    {
                        ui.close();
                        self.spawn_gmic_qt(mod_gmic::GmicInputMode::VisibleComposite, true);
                    }
                    if self.gmic.bin_path.is_none() {
                        ui.label(egui::RichText::new("G'MIC-Qt not found (set in Settings)").size(10.0).color(Color32::from_rgb(255, 190, 110)));
                    }
                });

                ui.menu_button("View", |ui| {
                    let can_split = self.total_open_docs() >= 2;
                    if ui
                        .add_enabled(can_split, egui::Button::new("◫ Split Canvas Side-by-Side  Ctrl+Alt+V"))
                        .on_hover_text("Display two open images side-by-side for editing & color matching (or drag any image tab to split!)")
                        .clicked()
                    {
                        ui.close();
                        self.split_canvas_side_by_side();
                    }
                    ui.separator();
                    if ui.add_enabled(has_doc, egui::Button::new("Zoom 100%                   1")).clicked() {
                        ui.close();
                        self.canvas.zoom = 1.0;
                        self.canvas.pan = Vec2::ZERO;
                    }
                    if ui.add_enabled(has_doc, egui::Button::new("Zoom Fit to Window          2")).clicked() {
                        ui.close();
                        self.canvas.initialized_fit = false;
                    }
                    ui.separator();
                    if ui
                        .button(format!("{} Show Rulers             Ctrl+R", if self.show_rulers { "☑" } else { "☐" }))
                        .on_hover_text("Show pixel rulers along top & left canvas edges — drag from any ruler to create guide lines!")
                        .clicked()
                    {
                        self.show_rulers = !self.show_rulers;
                        ui.close();
                    }
                    if ui
                        .button(format!("{} Show Guides             Ctrl+;", if self.show_guides { "☑" } else { "☐" }))
                        .clicked()
                    {
                        self.show_guides = !self.show_guides;
                        ui.close();
                    }
                    ui.menu_button("📐 Guides", |ui| {
                        ui.checkbox(&mut self.snap_to_guides, "Snap Tools to Guides");
                        ui.checkbox(&mut self.lock_guides, "Lock Guides (Prevent Dragging)");
                        ui.separator();
                        if ui.add_enabled(has_doc, egui::Button::new("✚ Add Center Crosshair (50% H & V)")).clicked() {
                            if let Some(ref mut d) = self.doc {
                                d.add_center_guides();
                                self.show_guides = true;
                                self.doc_dirty = true;
                                self.status = "Added 50% horizontal & vertical center guides.".into();
                            }
                            ui.close();
                        }
                        if ui.add_enabled(has_doc, egui::Button::new("▦ Add Rule of Thirds (33% / 66%)")).clicked() {
                            if let Some(ref mut d) = self.doc {
                                d.add_thirds_guides();
                                self.show_guides = true;
                                self.doc_dirty = true;
                                self.status = "Added Rule of Thirds studio composition guides.".into();
                            }
                            ui.close();
                        }
                        ui.separator();
                        let has_guides = self.doc.as_ref().is_some_and(|d| !d.guides_h.is_empty() || !d.guides_v.is_empty());
                        if ui.add_enabled(has_guides, egui::Button::new("🗑 Clear All Guides")).clicked() {
                            if let Some(ref mut d) = self.doc {
                                d.guides_h.clear();
                                d.guides_v.clear();
                                self.doc_dirty = true;
                                self.status = "Cleared all guide lines.".into();
                            }
                            ui.close();
                        }
                    });
                    ui.separator();
                    let iso_active = self.doc.as_ref().is_some_and(|d| d.isolated_layer.is_some());
                    if ui
                        .add_enabled(
                            has_doc,
                            egui::Button::new(if iso_active { "✓ Exit Isolate Layer      Alt+I" } else { "◉ Isolate Active Layer    Alt+I" }),
                        )
                        .clicked()
                    {
                        ui.close();
                        if let Some(ref mut d) = self.doc {
                            if let Some(msg) = d.toggle_isolate_active() {
                                self.canvas.dirty_composite = true;
                                self.status = msg;
                            }
                        }
                    }
                    if self.total_open_docs() > 0 {
                        ui.separator();
                        ui.label(egui::RichText::new("Open Documents").size(10.5).color(Color32::from_rgb(155, 170, 185)));
                        let mut doc_list: Vec<(u64, String, bool)> = Vec::new();
                        if let (Some(aid), Some(ref d)) = (self.active_doc_id, &self.doc) {
                            doc_list.push((aid, d.title.clone(), true));
                        }
                        for bg in &self.background_docs {
                            doc_list.push((bg.id, bg.doc.title.clone(), false));
                        }
                        for (did, dtitle, is_cur) in doc_list {
                            let lbl = if is_cur { format!("● {dtitle}") } else { format!("  {dtitle}") };
                            if ui.button(lbl).clicked() {
                                ui.close();
                                self.activate_doc(did);
                                self.focus_or_open_tab(KromaTab::Document(did));
                            }
                        }
                    }
                });

                // Scripts, Style Recipes & AI Agent Menu!
                ui.menu_button("Scripts", |ui| {
                    ui.menu_button("🎨 Style Recipes (Workflow Memory)", |ui| {
                        let has_doc = self.doc.is_some();
                        if ui
                            .add_enabled(has_doc, egui::Button::new("💾 Save Current Stack as Style Recipe…"))
                            .clicked()
                        {
                            let def_name = self
                                .doc
                                .as_ref()
                                .map(|d| format!("{} Look", d.title.trim_end_matches(".kra")))
                                .unwrap_or_else(|| "My Signature Look".into());
                            self.dialog = ActiveDialog::SaveStyleRecipe {
                                name: def_name,
                                description: String::new(),
                            };
                            ui.close();
                        }
                        let recipes = list_style_recipes();
                        if recipes.is_empty() {
                            ui.separator();
                            ui.label(
                                egui::RichText::new("No saved recipes yet — edit a photo & save your stack!")
                                    .size(10.5)
                                    .color(Color32::from_rgb(150, 165, 180)),
                            );
                        } else {
                            ui.separator();
                            for r in recipes {
                                ui.horizontal(|ui| {
                                    let lbl = format!("▶ {} ({} layers)", r.name, r.steps.len());
                                    if ui.add_enabled(has_doc, egui::Button::new(lbl)).clicked() {
                                        if let Some(loaded) = load_style_recipe_by_name(&r.name) {
                                            if let Some(ref mut d) = self.doc {
                                                self.history.push(format!("Apply Recipe: {}", loaded.name), d);
                                                let added = apply_style_recipe(d, &loaded, 1.0);
                                                self.doc_dirty = true;
                                                self.canvas.dirty_composite = true;
                                                self.status = format!(
                                                    "Applied Style Recipe '{}' ({added} non-destructive layers added — Ctrl+Z to undo).",
                                                    loaded.name,
                                                );
                                            }
                                        }
                                        ui.close();
                                    }
                                    if ui.small_button("🗑").on_hover_text("Delete Style Recipe").clicked() {
                                        let _ = delete_style_recipe(&r.name);
                                        self.status = format!("Deleted Style Recipe '{}'.", r.name);
                                    }
                                });
                            }
                        }
                    });

                    ui.separator();
                    let scripts = list_user_scripts();
                    if let Some(ref running) = self.script_busy {
                        ui.label(
                            egui::RichText::new(format!("⏳ Running {running}…"))
                                .color(Color32::from_rgb(120, 210, 255)),
                        );
                    }
                    if scripts.is_empty() {
                        ui.label(
                            egui::RichText::new("No Python scripts installed yet.")
                                .size(10.5)
                                .color(Color32::from_rgb(150, 165, 180)),
                        );
                    } else {
                        for sp in scripts {
                            let label = sp
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("script.py")
                                .to_string();
                            if ui
                                .add_enabled(
                                    self.script_busy.is_none(),
                                    egui::Button::new(format!("🐍 {label}")),
                                )
                                .clicked()
                            {
                                self.run_python_script(sp, &ctx);
                                ui.close();
                            }
                        }
                    }
                    ui.separator();
                    if ui.button("📦 Install Python SDK (kroma.py) & Starter Scripts").clicked() {
                        match install_python_sdk_and_starters() {
                            Ok(dir) => {
                                self.status = format!(
                                    "Installed kroma.py & 3 starter scripts in {}!",
                                    dir.display()
                                );
                            }
                            Err(e) => {
                                self.status = format!("SDK install failed: {e}");
                            }
                        }
                        ui.close();
                    }
                    if ui.button("📂 Open Scripts Folder").clicked() {
                        let dir = scripts_dir();
                        let _ = fs::create_dir_all(&dir);
                        let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
                        ui.close();
                    }
                    ui.separator();
                    let bridge_lbl = if let Some(ref b) = self.automation_bridge {
                        format!("🤖 AI Agent & MCP Bridge… (LIVE :{} ✔)", b.port)
                    } else {
                        "🤖 AI Agent & MCP Bridge…".to_string()
                    };
                    if ui.button(bridge_lbl).clicked() {
                        self.dialog = ActiveDialog::AutomationBridge;
                        ui.close();
                    }
                });

                // Settings Menu (ALWAYS accessible even when no image is loaded!)
                ui.menu_button("Settings", |ui| {
                    if ui.button("⌨ Keyboard Shortcuts…").clicked() {
                        self.shortcut_editor.open = true;
                        ui.close();
                    }
                    if ui.button("🧩 Modules & Plug-ins…").clicked() {
                        self.modules_window_open = true;
                        ui.close();
                    }
                    let auto_lbl = if let Some(ref b) = self.automation_bridge {
                        format!("🤖 Automation, Python & MCP Bridge… (LIVE :{} ✔)", b.port)
                    } else {
                        "🤖 Automation, Python & MCP Bridge…".to_string()
                    };
                    if ui.button(auto_lbl).clicked() {
                        self.dialog = ActiveDialog::AutomationBridge;
                        ui.close();
                    }
                    if ui.button("🖌 Brush Settings Editor (F5)…").clicked() {
                        self.brush_ui.editor_open = true;
                        ui.close();
                    }
                    let icc_menu_lbl = if self.monitor_icc.is_some() {
                        "🖥 Display Color Management (ICC)… (Active ✔)"
                    } else {
                        "🖥 Display Color Management (ICC)…"
                    };
                    if ui.button(icc_menu_lbl).clicked() {
                        self.dialog = ActiveDialog::DisplayColorManagement;
                        ui.close();
                    }
                    ui.menu_button(
                        format!("🔍 UI Scale ({:.0}%)", self.ui_scale * 100.0),
                        |ui| {
                            ui.label(
                                egui::RichText::new("Scale all menus, icons, tabs & sliders (canvas pixels stay 1:1!)")
                                    .size(10.5)
                                    .color(Color32::from_rgb(165, 180, 195)),
                            );
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                for &preset in &[0.90f32, 1.0, 1.15, 1.25, 1.40, 1.50] {
                                    let sel = (self.ui_scale - preset).abs() < 0.02;
                                    if ui
                                        .selectable_label(sel, format!("{:.0}%", preset * 100.0))
                                        .clicked()
                                    {
                                        self.ui_scale = preset;
                                        self.ui_scale_draft = preset;
                                        self.workspaces.ui_scale = preset;
                                        let _ = self.workspaces.save_to_disk();
                                        self.status = format!("UI Scale set to {:.0}%.", preset * 100.0);
                                    }
                                }
                            });
                            ui.add_space(4.0);
                            let mut pct = self.ui_scale_draft * 100.0;
                            let resp = ui.add(
                                egui::Slider::new(&mut pct, 80.0..=160.0)
                                    .step_by(5.0)
                                    .fixed_decimals(0)
                                    .suffix("%"),
                            );
                            if resp.changed() {
                                self.ui_scale_draft = (pct / 100.0).clamp(0.80, 1.60);
                            }
                            // Apply cleanly on drag stop / Enter so the slider never shifts under your pointer while dragging!
                            if resp.drag_stopped() || (resp.lost_focus() && (self.ui_scale - self.ui_scale_draft).abs() > 1e-3) {
                                self.ui_scale = self.ui_scale_draft;
                                self.workspaces.ui_scale = self.ui_scale;
                                let _ = self.workspaces.save_to_disk();
                                self.status = format!("UI Scale set to {:.0}%.", self.ui_scale * 100.0);
                            }
                        },
                    );
                    if ui
                        .checkbox(&mut self.fast_scrub_preview, "⚡ Fast Low-Res Preview While Dragging")
                        .on_hover_text("Off (Default): razor-sharp full-resolution viewport preview while adjusting Tone Curves & Filter Layers.\nOn: uses a lightweight 1200px proxy while dragging for maximum FPS on very heavy stacks.")
                        .changed()
                    {
                        self.status = if self.fast_scrub_preview {
                            "Enabled Fast Low-Res Preview while dragging sliders/curves (Performance Mode).".into()
                        } else {
                            "Restored Full-Resolution Crisp Preview while adjusting filters & curves.".into()
                        };
                    }
                    ui.separator();
                    ui.menu_button("Workspaces (Layouts)", |ui| {
                        if ui.button("💾 Save Current Layout As…").clicked() {
                            ui.close();
                            let def_name = if self.workspaces.active_name.is_empty() {
                                "My Studio Layout".to_string()
                            } else {
                                self.workspaces.active_name.clone()
                            };
                            self.dialog = ActiveDialog::SaveWorkspace { name: def_name };
                        }
                        if !self.workspaces.layouts.is_empty() {
                            ui.separator();
                            ui.label(egui::RichText::new("Saved User Layouts").size(10.5).color(Color32::from_rgb(155, 170, 185)));
                            let saved_list = self.workspaces.layouts.clone();
                            for item in saved_list {
                                ui.horizontal(|ui| {
                                    let is_cur = self.workspaces.active_name.eq_ignore_ascii_case(&item.name);
                                    let lbl = if is_cur { format!("✔ {}", item.name) } else { item.name.clone() };
                                    if ui.button(lbl).clicked() {
                                        self.apply_workspace_layout(item.dock_state.clone(), item.show_tool_rail, &item.name);
                                        self.status = format!("Switched to saved workspace '{}'.", item.name);
                                        ui.close();
                                    }
                                    if ui.small_button("🗑").on_hover_text("Delete saved layout").clicked() {
                                        self.workspaces.delete_layout(&item.name);
                                        self.status = format!("Deleted workspace '{}'.", item.name);
                                    }
                                });
                            }
                        }
                        ui.separator();
                        ui.label(egui::RichText::new("Built-in Presets").size(10.5).color(Color32::from_rgb(155, 170, 185)));
                        if ui.button("Kroma Studio Default").clicked() {
                            self.apply_workspace_layout(default_dock_layout(), true, "Studio Default");
                            self.status = "Loaded Kroma Studio Default layout.".into();
                            ui.close();
                        }
                        if ui.button("🎨 Color Grading & OpenFX").clicked() {
                            self.apply_workspace_layout(grading_ofx_layout(), true, "Color Grading & OpenFX");
                            self.status = "Loaded Color Grading & OpenFX layout.".into();
                            ui.close();
                        }
                        if ui.button("Minimal Max-Canvas Retouch").clicked() {
                            self.apply_workspace_layout(minimal_retouch_layout(), true, "Minimal Retouch");
                            self.status = "Loaded Minimal Max-Canvas Retouch layout.".into();
                            ui.close();
                        }
                    });
                    ui.menu_button("Dockers", |ui| {
                        ui.checkbox(&mut self.show_tool_rail, "Left Tool Rail");
                        ui.separator();
                        ui.label(
                            egui::RichText::new("Studio Tabs Style")
                                .size(10.5)
                                .color(Color32::from_rgb(155, 170, 185)),
                        );
                        if ui
                            .selectable_label(
                                self.studio_tabs_mode == StudioTabsMode::SideRail,
                                "◧ Side Icon Bar (Blender-style, 1 Header)",
                            )
                            .clicked()
                        {
                            self.set_studio_tabs_mode(StudioTabsMode::SideRail);
                            ui.close();
                        }
                        if ui
                            .selectable_label(
                                self.studio_tabs_mode == StudioTabsMode::TopCompact,
                                "▤ Top Bar (Full Tabs + Compact Icons)",
                            )
                            .clicked()
                        {
                            self.set_studio_tabs_mode(StudioTabsMode::TopCompact);
                            ui.close();
                        }
                        ui.separator();
                        for tab in [
                            KromaTab::Canvas,
                            KromaTab::BrushPresets,
                            KromaTab::ToolOptions,
                            KromaTab::AdvColor,
                            KromaTab::SpecificColor,
                            KromaTab::Scopes,
                            KromaTab::Layers,
                            KromaTab::OfxStudio,
                            KromaTab::Filters,
                            KromaTab::AiStudio,
                        ] {
                            let lbl = if tab == KromaTab::Canvas { "Canvas Panel" } else { tab.title() };
                            if ui.button(format!("Show {lbl}")).clicked() {
                                self.ensure_tab_open(tab);
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("Reset Kroma Studio Layout").clicked() {
                            self.apply_workspace_layout(default_dock_layout(), true, "Studio Default");
                            ui.close();
                        }
                    });
                    ui.separator();
                    if ui.button("📁 Choose OpenFX Plugins Folder…").clicked() {
                        ui.close();
                        if let Some(dir) = rfd::FileDialog::new().set_title("Choose OpenFX (.ofx.bundle) Plugins Folder").pick_folder() {
                            self.ofx.config.custom_plugins_dir = dir.display().to_string();
                            let _ = mod_ofx::save_config(&self.ofx.config);
                            self.ofx.selected_idx = None;
                            self.ofx.active_instance = None;
                            self.ofx.rescan(&mut self.status);
                        }
                    }
                    if ui.button("📁 Choose AI Models Folder…").clicked() {
                        ui.close();
                        if let Some(dir) = rfd::FileDialog::new().set_title("Choose Local AI Models Folder").pick_folder() {
                            self.ai.config.models_dir = dir.display().to_string();
                            let _ = mod_ai::save_config(&self.ai.config);
                            self.ai.rescan();
                            self.status = format!("AI models folder updated: {}", self.ai.config.models_dir);
                        }
                    }
                    let gmic_lbl = if self.gmic.bin_path.is_some() {
                        "📁 Choose G'MIC-Qt Executable… (Ready ✔)"
                    } else {
                        "📁 Choose G'MIC-Qt Executable…"
                    };
                    if ui.button(gmic_lbl).clicked() {
                        ui.close();
                        if let Some(file) = rfd::FileDialog::new().set_title("Select Standalone gmic_qt Executable").pick_file() {
                            self.gmic.config.gmic_qt_path = file.display().to_string();
                            let _ = mod_gmic::save_config(&self.gmic.config);
                            self.gmic.rescan();
                            self.status = format!("G'MIC-Qt binary updated: {}", self.gmic.config.gmic_qt_path);
                        }
                    }
                    ui.separator();
                    if ui.button("📋 View Error Log…").clicked() {
                        self.dialog = ActiveDialog::ErrorLog {
                            contents: read_kroma_log(),
                        };
                        ui.close();
                    }
                    if ui.button("ℹ About Kroma Studio…").clicked() {
                        self.dialog = ActiveDialog::AboutKroma;
                        ui.close();
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let info_txt = match &self.doc {
                        Some(d) => {
                            let proof_tag = if d.soft_proof_cmyk { " · CMYK PROOF" } else { "" };
                            let warn_tag = if d.gamut_warning { " · GAMUT!" } else { "" };
                            let icc_tag = if self.monitor_icc.is_some() { " · ICC" } else { "" };
                            format!(
                                "{}{}  ({}×{} · {} · {} · {}{}{}{})  {}%",
                                d.title,
                                if self.doc_dirty { "*" } else { "" },
                                d.width,
                                d.height,
                                d.depth.short_label(),
                                d.gamut.short_label(),
                                d.gamma.short_label(),
                                proof_tag,
                                warn_tag,
                                icc_tag,
                                (self.canvas.zoom * 100.0).round() as i32
                            )
                        }
                        None => "No Image Open".into(),
                    };
                    ui.label(egui::RichText::new(info_txt).size(11.0).color(Color32::from_rgb(175, 192, 208)));
                });
            });
        });

        // 2. Slim Krita Secondary Brush & Quick-Undo Bar
        egui::Panel::top("kroma_brush_toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.add_enabled(has_doc && self.history.can_undo(), egui::Button::new("↶")).on_hover_text("Undo (Ctrl+Z)").clicked() {
                    if let Some(ref mut d) = self.doc {
                        if let Some(lbl) = self.history.undo(d) {
                            self.canvas.dirty_composite = true;
                            self.doc_dirty = true;
                            self.status = format!("Undid: {lbl}");
                        }
                    }
                }
                if ui.add_enabled(has_doc && self.history.can_redo(), egui::Button::new("↷")).on_hover_text("Redo (Ctrl+Shift+Z)").clicked() {
                    if let Some(ref mut d) = self.doc {
                        if let Some(lbl) = self.history.redo(d) {
                            self.canvas.dirty_composite = true;
                            self.doc_dirty = true;
                            self.status = format!("Redid: {lbl}");
                        }
                    }
                }
                ui.separator();

                // Top-Bar Foreground / Background Color Switcher (synced live with Advanced Color Selector!)
                {
                    let fg = self.brush.color;
                    let bg = self.color_ui.bg_color;
                    let (sw_rect, sw_resp) = ui.allocate_exact_size(Vec2::new(28.0, 22.0), Sense::click());
                    let bg_r = Rect::from_min_size(sw_rect.min + Vec2::new(11.0, 6.0), Vec2::new(15.0, 14.0));
                    let fg_r = Rect::from_min_size(sw_rect.min + Vec2::new(1.0, 1.0), Vec2::new(16.0, 15.0));
                    let p = ui.painter();
                    p.rect_filled(bg_r, 2.0, Color32::from_rgb(bg[0], bg[1], bg[2]));
                    p.rect_stroke(bg_r, 2.0, Stroke::new(1.0, Color32::from_rgb(175, 185, 195)), egui::StrokeKind::Inside);
                    p.rect_filled(fg_r, 2.0, Color32::from_rgb(fg[0], fg[1], fg[2]));
                    p.rect_stroke(fg_r, 2.0, Stroke::new(1.2, Color32::WHITE), egui::StrokeKind::Inside);
                    let sw_resp = sw_resp.on_hover_text(
                        "Foreground / Background Color — Click to swap (X) · Right-click for B/W (D)",
                    );
                    if sw_resp.clicked() {
                        self.color_ui.swap_fg_bg(&mut self.brush.color);
                    } else if sw_resp.secondary_clicked() {
                        self.color_ui.reset_default_bw(&mut self.brush.color);
                    }
                    if ui
                        .small_button("⇄")
                        .on_hover_text("Swap Foreground & Background Color (X)")
                        .clicked()
                    {
                        self.color_ui.swap_fg_bg(&mut self.brush.color);
                    }
                    if ui
                        .small_button("◐")
                        .on_hover_text("Reset Default Black & White (D)")
                        .clicked()
                    {
                        self.color_ui.reset_default_bw(&mut self.brush.color);
                    }
                }
                ui.separator();

                // Clickable Active Tool Button -> opens Brush Settings Editor (if Brush) OR Tool Options Pop-up!
                if let Some(t) = self.registry.tools.get(self.active_tool) {
                    let m = t.module.meta();
                    let is_brush_tool = t.module.kind() == ToolKind::Brush;
                    let is_open = if is_brush_tool { self.brush_ui.editor_open } else { self.tool_options_popup_open };
                    let (icon_r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    draw_tool_icon(ui.painter(), icon_r, m.id, Color32::from_rgb(m.accent[0], m.accent[1], m.accent[2]));
                    let btn = egui::Button::new(
                        egui::RichText::new(format!("{} ▾", m.name))
                            .strong()
                            .color(if is_open { Color32::from_rgb(120, 215, 255) } else { Color32::WHITE }),
                    )
                    .fill(if is_open { Color32::from_rgb(44, 78, 108) } else { Color32::from_rgb(56, 62, 70) });
                    if ui
                        .add(btn)
                        .on_hover_text(if is_brush_tool {
                            "Click to open / close Brush Settings Editor (F5)"
                        } else {
                            "Click to open / close Active Tool Settings Pop-up"
                        })
                        .clicked()
                    {
                        if is_brush_tool {
                            self.brush_ui.editor_open = !self.brush_ui.editor_open;
                            self.tool_options_popup_open = false;
                        } else {
                            self.tool_options_popup_open = !self.tool_options_popup_open;
                            self.brush_ui.editor_open = false;
                        }
                    }
                }

                ui.separator();
                ui.label(egui::RichText::new("Size").size(11.0));
                ui.add(egui::DragValue::new(&mut self.brush.radius).range(2.0..=2500.0).suffix(" px").speed(1.5));
                ui.label(egui::RichText::new("Opacity").size(11.0));
                let mut op_pct = (self.brush.opacity * 100.0).round();
                if ui.add(egui::DragValue::new(&mut op_pct).range(5.0..=100.0).suffix("%")).changed() {
                    self.brush.opacity = (op_pct / 100.0).clamp(0.05, 1.0);
                }
                ui.label(egui::RichText::new("Flow").size(11.0));
                let mut fl_pct = (self.brush.flow * 100.0).round();
                if ui.add(egui::DragValue::new(&mut fl_pct).range(1.0..=100.0).suffix("%")).changed() {
                    self.brush.flow = (fl_pct / 100.0).clamp(0.01, 1.0);
                }
                if self.total_open_docs() >= 2 {
                    ui.separator();
                    if ui
                        .small_button("◫ Split View")
                        .on_hover_text("Show two open images side-by-side for editing & color matching (Ctrl+Alt+V)")
                        .clicked()
                    {
                        self.split_canvas_side_by_side();
                    }
                }
                if let Some(ref d) = self.doc {
                    if d.isolated_layer.is_some() {
                        ui.separator();
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("👁 Isolated · Exit")
                                        .size(11.0)
                                        .strong()
                                        .color(Color32::from_rgb(255, 225, 130)),
                                )
                                .fill(Color32::from_rgb(82, 60, 22)),
                            )
                            .on_hover_text("Restore full layer stack (Alt+I)")
                            .clicked()
                        {
                            if let Some(ref mut d_mut) = self.doc {
                                d_mut.clear_isolation();
                                self.canvas.dirty_composite = true;
                                self.status = "Exited Isolate Layer view.".into();
                            }
                        }
                    }
                }
            });
        });

        // 3. Bottom Status Bar (with Live Non-Blocking Save Progress Bar!)
        egui::Panel::bottom("kroma_status_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                if self.save_job.busy {
                    ui.spinner();
                    let bar = egui::ProgressBar::new(self.save_job.progress)
                        .desired_width(150.0)
                        .show_percentage()
                        .animate(true);
                    ui.add(bar);
                    ui.label(
                        egui::RichText::new(format!("Saving {} — {}", self.save_job.filename, self.save_job.stage))
                            .size(11.0)
                            .strong()
                            .color(Color32::from_rgb(120, 215, 255)),
                    );
                } else {
                    ui.label(egui::RichText::new(&self.status).size(11.0).color(Color32::from_rgb(190, 202, 214)));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tab_txt = if tablet_snap.connected {
                        if tablet_snap.stylus_active {
                            format!(
                                "✏ {} · {}%{}",
                                tablet_snap.device_name,
                                (tablet_snap.pressure * 100.0).round() as i32,
                                if tablet_snap.is_eraser { " [ERASER]" } else { "" }
                            )
                        } else {
                            format!("✏ {} (Ready)", tablet_snap.device_name)
                        }
                    } else {
                        "Mouse".into()
                    };
                    let tab_col = if tablet_snap.stylus_active {
                        Color32::from_rgb(110, 235, 155)
                    } else if tablet_snap.connected {
                        Color32::from_rgb(100, 195, 240)
                    } else {
                        Color32::from_rgb(140, 148, 158)
                    };
                    ui.label(egui::RichText::new(tab_txt).size(11.0).color(tab_col));
                });
            });
        });

        // 4. Zero-Waste Razor-Slim 46px Left Krita Icon Tool Rail!
        if self.show_tool_rail {
            egui::Panel::left("kroma_tool_rail")
                .resizable(false)
                .exact_size(46.0)
                .frame(
                    egui::Frame::NONE
                        .fill(Color32::from_rgb(44, 48, 53))
                        .inner_margin(egui::Margin::symmetric(4, 6))
                        .stroke(Stroke::new(0.8, Color32::from_rgb(62, 68, 75))),
                )
                .show(ui, |ui| {
                    self.show_left_tool_rail(ui);
                });
        }

        // 5. Blender-Flexible + Krita-Styled Docking Workspace
        let mut pending = PendingUiAction::None;
        // Sync active Monitor ICC & Ruler/Guide settings to all open document canvases!
        self.canvas.sync_monitor_icc(self.monitor_icc.clone(), self.icc_rev);
        self.canvas.scopes_visible =
            self.scopes.drawn_this_frame || self.thumbs.props_popup_layer_id.is_some();
        self.canvas.drawn_this_frame = false;
        self.scopes.drawn_this_frame = false;
        self.canvas.show_rulers = self.show_rulers;
        self.canvas.show_guides = self.show_guides;
        self.canvas.lock_guides = self.lock_guides;
        self.canvas.snap_to_guides = self.snap_to_guides;
        self.canvas.fast_scrub_preview = self.fast_scrub_preview;
        self.canvas.wb_pick_layer_id = self.thumbs.wb_pick_layer_id;
        self.canvas.cc_pick_layer_id = self.thumbs.cc_ui.pick_layer_id;
        if self.thumbs.cc_ui.request_solve {
            self.canvas.cc_request_solve = true;
            self.thumbs.cc_ui.request_solve = false;
        }
        for bg in &mut self.background_docs {
            bg.canvas.sync_monitor_icc(self.monitor_icc.clone(), self.icc_rev);
            bg.canvas.show_rulers = self.show_rulers;
            bg.canvas.show_guides = self.show_guides;
            bg.canvas.lock_guides = self.lock_guides;
            bg.canvas.snap_to_guides = self.snap_to_guides;
            bg.canvas.fast_scrub_preview = self.fast_scrub_preview;
        }

        // Compute which 2 Studio tabs get full text labels in `TopCompact` mode (active tab + primary sibling);
        // the remaining studio tabs collapse cleanly into crisp vector icons so all 6 fit in one row!
        let mut top_compact_active = false;
        let mut top_full_label_tabs: [Option<KromaTab>; 2] = [None, None];
        if self.studio_tabs_mode == StudioTabsMode::TopCompact {
            if let Some(loc) = KromaTab::STUDIO_GROUP
                .iter()
                .find_map(|t| self.dock_state.find_tab(t))
            {
                if let Some(leaf) = self.dock_state[loc.surface][loc.node].get_leaf() {
                    let studio_count = leaf.tabs().iter().filter(|t| t.is_studio_member()).count();
                    if studio_count >= 3 {
                        top_compact_active = true;
                        let active_in_leaf = leaf.tabs().get(leaf.active.0).copied();
                        top_full_label_tabs[0] = active_in_leaf;
                        // Keep a second familiar tab full-size too (`AdvColor`, or `Scopes` when `AdvColor` is active)
                        let second_pref = if active_in_leaf == Some(KromaTab::AdvColor) {
                            KromaTab::Scopes
                        } else {
                            KromaTab::AdvColor
                        };
                        top_full_label_tabs[1] = if leaf.tabs().contains(&second_pref) {
                            Some(second_pref)
                        } else {
                            leaf.tabs()
                                .iter()
                                .copied()
                                .find(|&t| t.is_studio_member() && Some(t) != active_in_leaf)
                        };
                    }
                }
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::from_rgb(35, 38, 41)))
            .show(ui, |ui| {
                let mut viewer = KromaTabViewer {
                    active_doc_id: self.active_doc_id,
                    background_docs: &mut self.background_docs,
                    doc: &mut self.doc,
                    doc_dirty: &mut self.doc_dirty,
                    recent_files: &self.recent_files,
                    recent_gallery: &mut self.recent_gallery,
                    history: &mut self.history,
                    registry: &mut self.registry,
                    active_tool: &mut self.active_tool,
                    brush: &mut self.brush,
                    color_ui: &mut self.color_ui,
                    canvas: &mut self.canvas,
                    wheel: &mut self.wheel,
                    thumbs: &mut self.thumbs,
                    brush_ui: &mut self.brush_ui,
                    scopes: &mut self.scopes,
                    tablet: &tablet_snap,
                    live_filter: &mut self.live_filter,
                    ai: &mut self.ai,
                    ofx: &mut self.ofx,
                    status: &mut self.status,
                    pending_action: &mut pending,
                    studio_tabs_mode: self.studio_tabs_mode,
                    active_studio_tab: &mut self.active_studio_tab,
                    top_full_label_tabs,
                    top_compact_active,
                };
                DockArea::new(&mut self.dock_state)
                    .style(Style::from_egui(ui.style().as_ref()))
                    .show_inside(ui, &mut viewer);
            });

        // Two-way read-back if the user toggled guides/rulers via a ruler corner click or right-click menu!
        if self.canvas.show_guides != self.show_guides {
            self.show_guides = self.canvas.show_guides;
        } else if let Some(bg_changed) = self.background_docs.iter().find(|bg| bg.canvas.show_guides != self.show_guides) {
            self.show_guides = bg_changed.canvas.show_guides;
        }
        if self.canvas.show_rulers != self.show_rulers {
            self.show_rulers = self.canvas.show_rulers;
        } else if let Some(bg_changed) = self.background_docs.iter().find(|bg| bg.canvas.show_rulers != self.show_rulers) {
            self.show_rulers = bg_changed.canvas.show_rulers;
        }
        if self.canvas.lock_guides != self.lock_guides {
            self.lock_guides = self.canvas.lock_guides;
        } else if let Some(bg_changed) = self.background_docs.iter().find(|bg| bg.canvas.lock_guides != self.lock_guides) {
            self.lock_guides = bg_changed.canvas.lock_guides;
        }
        self.thumbs.wb_pick_layer_id = self.canvas.wb_pick_layer_id;
        self.thumbs.cc_ui.pick_layer_id = self.canvas.cc_pick_layer_id;
        if let Some(patches) = self.canvas.cc_solved_patches.take() {
            self.thumbs.cc_ui.last_patches = Some(patches);
        }

        // Sleek Drag-and-Drop Hover Overlay
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let screen = ctx.viewport_rect();
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("kroma_drop_overlay")));
            p.rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(20, 42, 62, 165));
            let box_r = Rect::from_center_size(screen.center(), Vec2::new(430.0, 96.0));
            p.rect(box_r, 10.0, Color32::from_rgba_unmultiplied(30, 36, 44, 240), Stroke::new(2.0, Color32::from_rgb(61, 174, 233)), egui::StrokeKind::Inside);
            p.text(
                box_r.center(),
                egui::Align2::CENTER_CENTER,
                "Drop Photo(s) (8/16-bit) or .kra project(s) to open in new tabs",
                egui::FontId::proportional(14.5),
                Color32::WHITE,
            );
        }

        // Floating Krita-Style Non-Destructive Filter/Adjustment & Fill Layer Properties Pop-up!
        if self.thumbs.props_popup_layer_id.is_some() {
            if let Some((comp, rev)) = self.canvas.live_scope_source() {
                self.scopes.ensure_histogram(comp, rev);
            }
            if let Some(ref mut doc) = self.doc {
                show_layer_properties_popup(
                    &ctx,
                    doc,
                    &mut self.thumbs,
                    &self.scopes.hist_luma,
                    &mut self.canvas.dirty_composite,
                    &mut self.canvas.interactive_scrub,
                    &mut self.fast_scrub_preview,
                    &mut self.doc_dirty,
                );
            }
        }
        if self.thumbs.request_activate_liquify {
            self.thumbs.request_activate_liquify = false;
            if let Some(ref mut doc) = self.doc {
                doc.editing_mask = false;
            }
            self.select_tool_by_id("kroma.liquify.warp");
        }

        // Floating Krita-Style `F5` Brush Settings Editor Pop-up!
        self.brush_ui.show_editor_popup(&ctx, &mut self.brush, &mut self.status);

        // Floating Active Tool Settings Pop-up (opened by clicking the active tool button on the top toolbar!)
        if self.tool_options_popup_open {
            let mut open = self.tool_options_popup_open;
            let t_name = self
                .registry
                .tools
                .get(self.active_tool)
                .map(|t| t.module.meta().name)
                .unwrap_or("Tool Settings");
            egui::Window::new(format!("⚙ {t_name} Settings"))
                .id(egui::Id::unique("kroma_tool_options_popup"))
                .open(&mut open)
                .resizable(true)
                .collapsible(false)
                .default_size([340.0, 320.0])
                .min_size([270.0, 180.0])
                .default_pos(egui::Pos2::new(80.0, 72.0))
                .show(&ctx, |ui| {
                    let mut viewer = KromaTabViewer {
                        active_doc_id: self.active_doc_id,
                        background_docs: &mut self.background_docs,
                        doc: &mut self.doc,
                        doc_dirty: &mut self.doc_dirty,
                        recent_files: &self.recent_files,
                        recent_gallery: &mut self.recent_gallery,
                        history: &mut self.history,
                        registry: &mut self.registry,
                        active_tool: &mut self.active_tool,
                        brush: &mut self.brush,
                        color_ui: &mut self.color_ui,
                        canvas: &mut self.canvas,
                        wheel: &mut self.wheel,
                        thumbs: &mut self.thumbs,
                        brush_ui: &mut self.brush_ui,
                        scopes: &mut self.scopes,
                        tablet: &tablet_snap,
                        live_filter: &mut self.live_filter,
                        ai: &mut self.ai,
                        ofx: &mut self.ofx,
                        status: &mut self.status,
                        pending_action: &mut pending,
                        studio_tabs_mode: self.studio_tabs_mode,
                        active_studio_tab: &mut self.active_studio_tab,
                        top_full_label_tabs: [None, None],
                        top_compact_active: false,
                    };
                    viewer.show_tool_options_panel(ui);
                });
            self.tool_options_popup_open = open;
        }

        // Floating Modules & Plug-ins Manager Window (always accessible via `Settings -> Modules & Plug-ins…`!)
        if self.modules_window_open {
            let mut open = self.modules_window_open;
            egui::Window::new("🧩 Kroma Modules & Plug-ins")
                .id(egui::Id::unique("kroma_modules_manager_win"))
                .open(&mut open)
                .resizable(true)
                .collapsible(false)
                .default_size([420.0, 440.0])
                .min_size([320.0, 260.0])
                .show(&ctx, |ui| {
                    let mut viewer = KromaTabViewer {
                        active_doc_id: self.active_doc_id,
                        background_docs: &mut self.background_docs,
                        doc: &mut self.doc,
                        doc_dirty: &mut self.doc_dirty,
                        recent_files: &self.recent_files,
                        recent_gallery: &mut self.recent_gallery,
                        history: &mut self.history,
                        registry: &mut self.registry,
                        active_tool: &mut self.active_tool,
                        brush: &mut self.brush,
                        color_ui: &mut self.color_ui,
                        canvas: &mut self.canvas,
                        wheel: &mut self.wheel,
                        thumbs: &mut self.thumbs,
                        brush_ui: &mut self.brush_ui,
                        scopes: &mut self.scopes,
                        tablet: &tablet_snap,
                        live_filter: &mut self.live_filter,
                        ai: &mut self.ai,
                        ofx: &mut self.ofx,
                        status: &mut self.status,
                        pending_action: &mut pending,
                        studio_tabs_mode: self.studio_tabs_mode,
                        active_studio_tab: &mut self.active_studio_tab,
                        top_full_label_tabs: [None, None],
                        top_compact_active: false,
                    };
                    viewer.show_modules_panel(ui);
                });
            self.modules_window_open = open;
        }

        // Floating Keyboard Shortcuts Editor (`Settings -> Keyboard Shortcuts…`)
        self.shortcut_editor.show_window(&ctx, &mut self.shortcuts, &mut self.status);

        // Sleek Floating Progress Card while Saving `.kra` in background (app stays 100% responsive!)
        if self.save_job.busy {
            egui::Window::new(format!("💾 Saving {}", self.save_job.filename))
                .id(egui::Id::unique("kroma_save_progress_win"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 62.0))
                .show(&ctx, |ui| {
                    ui.set_min_width(320.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            egui::RichText::new(&self.save_job.stage)
                                .size(11.5)
                                .color(Color32::from_rgb(205, 220, 235)),
                        );
                    });
                    ui.add_space(4.0);
                    ui.add(
                        egui::ProgressBar::new(self.save_job.progress)
                            .desired_width(310.0)
                            .show_percentage()
                            .animate(true),
                    );
                });
        }

        // Modal Dialogs
        self.show_modal_dialogs(&ctx);

        match pending {
            PendingUiAction::OpenDialog => self.open_file_dialog(),
            PendingUiAction::OpenPath(p) => self.load_from_path(&p),
            PendingUiAction::RemoveRecent(p) => self.remove_recent(&p),
            PendingUiAction::ClearRecent => {
                self.recent_files.clear();
                save_recent_files(&[]);
            }
            PendingUiAction::NewCanvasDialog => {
                self.dialog = ActiveDialog::NewCanvas {
                    width: 2000,
                    height: 3000,
                    depth: ColorDepth::U16,
                    gamma: GammaSpace::Srgb,
                    gamut: ColorGamut::Srgb,
                };
            }
            PendingUiAction::ActivateDoc(id) => self.activate_doc(id),
            PendingUiAction::CloseDoc(id) => self.request_close_doc(id),
            PendingUiAction::SetStudioTabsMode(mode) => self.set_studio_tabs_mode(mode),
            PendingUiAction::ApplySelectedFilter => self.apply_selected_filter(),
            PendingUiAction::RunOfxPreview => self.spawn_ofx_preview(ctx.clone()),
            PendingUiAction::RunOfxApplyFull => self.spawn_ofx_apply_full(ctx.clone()),
            PendingUiAction::RunAiSubjectMask => self.spawn_ai_subject_mask(),
            PendingUiAction::RunAiBackdropClean => self.spawn_ai_backdrop_clean(),
            PendingUiAction::RunAiLamaRemove => self.spawn_ai_lama_remove(),
            PendingUiAction::RunAiSamMask => self.spawn_ai_sam_mask(),
            PendingUiAction::None => {}
        }

        // Zero-lag, 0% idle-CPU synchronization between Canvas, Scopes & Filter Layer pop-up!
        // Ensures 1 catch-up frame whenever a slider/curve/preset changed after Canvas rendered
        // OR whenever the Scopes docker rendered before Canvas bumped `scope_revision`.
        let has_live_source = self.canvas.live_scope_source().is_some();
        let needs_canvas_update = self.doc.is_some()
            && self.canvas.drawn_this_frame
            && (self.canvas.interactive_scrub
                || (self.canvas.dirty_composite && !self.canvas.is_scrubbing_active()));
        let needs_scope_sync = has_live_source
            && (self.scopes.needs_repaint(self.canvas.scope_revision)
                || (self.thumbs.props_popup_layer_id.is_some()
                    && self.scopes.hist_last_rev != self.canvas.scope_revision));
        if needs_canvas_update || needs_scope_sync {
            ctx.request_repaint();
        }
    }

    fn on_exit(&mut self) {
        self.workspaces.save_last_session(
            &self.dock_state,
            self.show_tool_rail,
            self.studio_tabs_mode,
            self.ui_scale,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_png_webp_exif_roundtrip_works() {
        use image::ImageEncoder;
        let exif = kroma_core::exif::build_minimal_exif(
            16,
            16,
            Some("Kroma Artist"),
            Some("© 2026 Kroma"),
            Some("Studio Test"),
            "Kroma Studio",
        );

        // 1. JPEG EXIF round-trip
        let jpg_path = std::env::temp_dir().join("kroma_exif_test.jpg");
        {
            let f = std::fs::File::create(&jpg_path).unwrap();
            let mut w = std::io::BufWriter::new(f);
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, 92);
            enc.set_exif_metadata(exif.clone()).unwrap();
            let rgb = vec![140u8; 16 * 16 * 3];
            enc.encode(&rgb, 16, 16, image::ExtendedColorType::Rgb8).unwrap();
        }
        let (_img, meta) = load_image_with_metadata(&jpg_path).expect("load jpeg with exif");
        assert_eq!(meta.artist.as_deref(), Some("Kroma Artist"));
        assert_eq!(meta.copyright.as_deref(), Some("© 2026 Kroma"));
        assert_eq!(meta.description.as_deref(), Some("Studio Test"));

        // 2. PNG EXIF round-trip
        let png_path = std::env::temp_dir().join("kroma_exif_test.png");
        {
            let f = std::fs::File::create(&png_path).unwrap();
            let w = std::io::BufWriter::new(f);
            let mut enc = image::codecs::png::PngEncoder::new(w);
            enc.set_exif_metadata(exif.clone()).unwrap();
            let rgba = vec![180u8; 16 * 16 * 4];
            enc.write_image(&rgba, 16, 16, image::ExtendedColorType::Rgba8).unwrap();
        }
        let (_img, meta_png) = load_image_with_metadata(&png_path).expect("load png with exif");
        assert_eq!(meta_png.artist.as_deref(), Some("Kroma Artist"));

        // 3. WebP EXIF round-trip
        let webp_path = std::env::temp_dir().join("kroma_exif_test.webp");
        {
            let f = std::fs::File::create(&webp_path).unwrap();
            let w = std::io::BufWriter::new(f);
            let mut enc = image::codecs::webp::WebPEncoder::new_lossless(w);
            enc.set_exif_metadata(exif).unwrap();
            let rgba = vec![180u8; 16 * 16 * 4];
            enc.write_image(&rgba, 16, 16, image::ExtendedColorType::Rgba8).unwrap();
        }
        let (_img, meta_webp) = load_image_with_metadata(&webp_path).expect("load webp with exif");
        assert_eq!(meta_webp.artist.as_deref(), Some("Kroma Artist"));
        let _ = std::fs::remove_file(&jpg_path);
        let _ = std::fs::remove_file(&png_path);
        let _ = std::fs::remove_file(&webp_path);
    }
}
