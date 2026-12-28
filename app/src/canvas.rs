//! Krita-DNA Photo Canvas with:
//! - Interactive Move Layer (`MV`) + Arrow-Key Nudge & Free Transform (`Ctrl+T`) bounding-box handles!
//! - Instant stylus right-click Pop-up Wheel (triggers on press — zero hover-jitter misses!)
//! - Full Krita Tablet & Mouse Navigation (Middle/Space Pan, Ctrl+Drag/Wheel Zoom, Shift+Drag Size)
//! - Live Filter Preview overlay + draggable Split Before/After divider
//! - Live Ghost Preview inside Clone Stamp & Healing Brush cursors (`Ctrl+Click` source)
//! - Freehand Patch Tool Lasso + AI Remove Red Mask + SAM 2.1 Click Markers

use std::sync::Arc;

use egui::{
    Color32, ColorImage, CornerRadius, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use kroma_core::{
    AdjustmentSpec, BrushParams, Document, History, LayerKind, ModuleRegistry, MonitorIccProfile,
    RgbaImage, ToolKind,
};

use crate::canvas_tools::{
    CropDrag, CropToolState, GradientToolState, LiquifyToolState, SelectSubTool, SelectToolState,
};
use crate::tablet::TabletSnapshot;
use crate::wheel::{self, WheelState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatchPhase {
    Idle,
    DrawingLasso,
    ReadyToDrag,
    DraggingDonor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransformDrag {
    None,
    Move,
    ScaleCorner(usize), // 0=TL, 1=TR, 2=BR, 3=BL
    Rotate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GuideDrag {
    None,
    Horizontal(usize),
    Vertical(usize),
}

#[derive(Clone, Debug)]
pub struct TransformOverlay {
    pub tx: f32,
    pub ty: f32,
    pub sx: f32,
    pub sy: f32,
    pub angle_deg: f32,
    pub flip_h: bool,
    pub flip_v: bool,
    drag: TransformDrag,
    drag_start_doc: [f32; 2],
    start_tx: f32,
    start_ty: f32,
    start_sx: f32,
    start_sy: f32,
    start_angle: f32,
}

impl Default for TransformOverlay {
    fn default() -> Self {
        Self {
            tx: 0.0,
            ty: 0.0,
            sx: 1.0,
            sy: 1.0,
            angle_deg: 0.0,
            flip_h: false,
            flip_v: false,
            drag: TransformDrag::None,
            drag_start_doc: [0.0, 0.0],
            start_tx: 0.0,
            start_ty: 0.0,
            start_sx: 1.0,
            start_sy: 1.0,
            start_angle: 0.0,
        }
    }
}

impl TransformOverlay {
    pub fn is_identity(&self) -> bool {
        self.tx.abs() < 0.5
            && self.ty.abs() < 0.5
            && (self.sx - 1.0).abs() < 0.002
            && (self.sy - 1.0).abs() < 0.002
            && self.angle_deg.abs() < 0.1
            && !self.flip_h
            && !self.flip_v
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

pub struct CanvasState {
    pub zoom: f32,
    pub pan: Vec2,
    pub initialized_fit: bool,
    pub dirty_composite: bool,
    /// True while user is actively dragging a Filter Layer / Opacity slider on a large (>1.8MP) photo.
    /// Updates ONLY the visible viewport rectangle at 100% razor-sharp full resolution (zero pixelation!)
    /// and settles off-screen pixels cleanly on mouse release!
    pub interactive_scrub: bool,
    /// Optional Performance Mode (OFF by default!): uses a lightweight 1200px proxy while dragging
    /// Filter/Curves sliders for maximum FPS on heavy stacks or lower-spec machines.
    /// When OFF (default), always renders razor-sharp full-res viewport (and 2400px supersampled fit view).
    pub fast_scrub_preview: bool,
    scrub_partial_pending: bool,
    scrub_proxy_doc: Option<(Document, f32, u32)>,
    scrub_proxy_tex: Option<TextureHandle>,
    scrub_proxy_active: bool,
    /// Cached live proxy composite for 60 FPS real-time Scopes & Curves Histogram during slider scrubbing!
    scrub_proxy_composite: Option<RgbaImage>,
    /// Short settle grace timestamp after releasing a filter slider / Tone Curve node (avoids full-res stutter between micro-tweaks!).
    scrub_last_activity: Option<std::time::Instant>,
    /// Lightweight 512px proxy document used only while zoomed-in scrubbing AND Scopes/Histogram are visible.
    scope_proxy_doc: Option<(Document, f32)>,
    /// Set by `app.rs` when the Scopes docker or Filter Layer popup is visible (skips scope proxy work when hidden).
    pub scopes_visible: bool,
    /// Monotonically incremented whenever the live visible image (full, partial, scrub proxy, or live preview) changes.
    pub scope_revision: u64,
    /// True if `CanvasState::show` ran during the current frame (guards catch-up repaints against hidden tabs).
    pub drawn_this_frame: bool,
    /// Optional sub-rectangle `[x0, y0, x1, y1]` for <1ms GPU partial texture upload during brush strokes!
    pub dirty_rect: Option<[u32; 4]>,
    pub did_modify_doc: bool,
    pub composite_revision: u64,
    pub cached_composite: Option<RgbaImage>,
    texture: Option<TextureHandle>,
    /// Single 2×2 repeating GPU checkerboard texture (replaces 5,000 CPU rects/frame with 1 quad!).
    checker_tex: Option<TextureHandle>,

    // New Pro Studio Tools: Crop, Gradient, Selection, Real-Time Liquify!
    pub crop: CropToolState,
    pub gradient: GradientToolState,
    pub select: SelectToolState,
    pub liquify: LiquifyToolState,

    // Live Filter Preview state
    pub preview_active: bool,
    pub preview_filter_name: String,
    pub preview_image: Option<RgbaImage>,
    preview_tex: Option<TextureHandle>,
    pub preview_dirty_tex: bool,
    pub preview_split: bool,
    pub preview_split_pos: f32,
    pub preview_show_original: bool,

    // Clone / Heal Live Cursor Ghost Preview
    pub clone_source: Option<[f32; 2]>,
    pub clone_offset: Option<[f32; 2]>,
    ghost_tex: Option<TextureHandle>,
    ghost_last_key: Option<(i32, i32, i32, i32, i32)>,

    // Move Layer live drag state
    move_dragging: bool,
    move_start_doc: [f32; 2],
    move_delta: [f32; 2],

    // Free Transform (`Ctrl+T`) & Live Move/Transform Composite Preview!
    pub transform: TransformOverlay,
    xform_preview_tex: Option<TextureHandle>,
    xform_last_key: Option<(u64, usize, i32, i32, i32, i32, i32, bool, bool)>,
    xform_small_doc_cache: Option<(u64, Document, f32)>,

    // Interactive gesture states
    resizing_brush: bool,
    resize_start_x: f32,
    resize_start_r: f32,
    ctrl_gesture_active: bool,
    ctrl_gesture_start_pos: Pos2,
    ctrl_gesture_zoomed: bool,
    ctrl_zoom_anchor_doc: [f32; 2],
    ctrl_zoom_anchor_screen: Pos2,

    // Stroke tracking
    painting: bool,
    last_doc_pos: Option<[f32; 2]>,
    stroke_points: Vec<[f32; 2]>,
    stroke_peak_pressure: f32,

    // Patch Tool Lasso state
    pub patch_phase: PatchPhase,
    pub patch_polygon: Vec<[f32; 2]>,
    patch_drag_start: [f32; 2],
    patch_drag_offset: [f32; 2],

    // AI Remove Red Mask overlay
    pub ai_remove_mask: Vec<u8>,
    pub ai_mask_dims: (u32, u32),
    ai_mask_dirty: bool,
    ai_mask_tex: Option<TextureHandle>,

    // SAM 2.1 Click-to-Select points
    pub sam_points: Vec<(f32, f32, bool)>,

    /// Set when the user Ctrl+Clicks on the canvas to sample a foreground color (synced to Color Selectors!).
    pub picked_color: Option<[u8; 4]>,
    /// When `Some(layer_id)`, clicking on the canvas samples a 5×5 neutral gray/white patch
    /// below that White Balance filter layer to auto-solve Temperature & Tint!
    pub wb_pick_layer_id: Option<u64>,
    /// Active 24-Patch ColorChecker 4-corner perspective calibration grid target layer ID.
    pub cc_pick_layer_id: Option<u64>,
    /// Four draggable document-space corner patch centers `[TL (Dark Skin), TR (Cyan-Green), BR (Black), BL (White)]`.
    pub cc_corners: Option<[[f32; 2]; 4]>,
    /// Currently dragged ColorChecker corner (`0..4`), or `4` to move the whole grid!
    cc_drag_handle: Option<usize>,
    cc_drag_last_doc: [f32; 2],
    /// Triggered from the ColorChecker popup button (or pressing Enter) to sample all 24 patches & solve!
    pub cc_request_solve: bool,
    /// Last solved `(measured_srgb, calibrated_srgb)` returned to the popup swatch comparison grid.
    pub cc_solved_patches: Option<([[f32; 3]; 24], [[f32; 3]; 24])>,

    /// Optional active Monitor Display ICC profile (applied ONLY on GPU texture upload; never alters document/picker/scopes!).
    pub monitor_icc: Option<Arc<MonitorIccProfile>>,
    pub monitor_icc_rev: u64,

    // Precision Canvas Rulers & Draggable Guide Lines
    pub show_rulers: bool,
    pub show_guides: bool,
    pub lock_guides: bool,
    pub snap_to_guides: bool,
    guide_drag: GuideDrag,
    guide_drag_is_new: bool,
    guide_drag_start: Pos2,
    /// Optional floating context menu opened by right-clicking a ruler or guide handle.
    guide_menu: Option<(Pos2, Option<GuideDrag>)>,
}

impl Default for CanvasState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
            initialized_fit: false,
            dirty_composite: true,
            interactive_scrub: false,
            fast_scrub_preview: false,
            scrub_partial_pending: false,
            scrub_proxy_doc: None,
            scrub_proxy_tex: None,
            scrub_proxy_active: false,
            scrub_proxy_composite: None,
            scrub_last_activity: None,
            scope_proxy_doc: None,
            scopes_visible: false,
            scope_revision: 0,
            drawn_this_frame: false,
            dirty_rect: None,
            did_modify_doc: false,
            composite_revision: 0,
            cached_composite: None,
            texture: None,
            checker_tex: None,
            crop: CropToolState::default(),
            gradient: GradientToolState::default(),
            select: SelectToolState::default(),
            liquify: LiquifyToolState::default(),
            preview_active: false,
            preview_filter_name: String::new(),
            preview_image: None,
            preview_tex: None,
            preview_dirty_tex: false,
            preview_split: false,
            preview_split_pos: 0.5,
            preview_show_original: false,
            clone_source: None,
            clone_offset: None,
            ghost_tex: None,
            ghost_last_key: None,
            move_dragging: false,
            move_start_doc: [0.0, 0.0],
            move_delta: [0.0, 0.0],
            transform: TransformOverlay::default(),
            xform_preview_tex: None,
            xform_last_key: None,
            xform_small_doc_cache: None,
            resizing_brush: false,
            resize_start_x: 0.0,
            resize_start_r: 32.0,
            ctrl_gesture_active: false,
            ctrl_gesture_start_pos: Pos2::ZERO,
            ctrl_gesture_zoomed: false,
            ctrl_zoom_anchor_doc: [0.0, 0.0],
            ctrl_zoom_anchor_screen: Pos2::ZERO,
            painting: false,
            last_doc_pos: None,
            stroke_points: Vec::new(),
            stroke_peak_pressure: 1.0,
            patch_phase: PatchPhase::Idle,
            patch_polygon: Vec::new(),
            patch_drag_start: [0.0, 0.0],
            patch_drag_offset: [0.0, 0.0],
            ai_remove_mask: Vec::new(),
            ai_mask_dims: (0, 0),
            ai_mask_dirty: false,
            ai_mask_tex: None,
            sam_points: Vec::new(),
            picked_color: None,
            wb_pick_layer_id: None,
            cc_pick_layer_id: None,
            cc_corners: None,
            cc_drag_handle: None,
            cc_drag_last_doc: [0.0, 0.0],
            cc_request_solve: false,
            cc_solved_patches: None,
            monitor_icc: None,
            monitor_icc_rev: 0,
            show_rulers: true,
            show_guides: true,
            lock_guides: false,
            snap_to_guides: true,
            guide_drag: GuideDrag::None,
            guide_drag_is_new: false,
            guide_drag_start: Pos2::ZERO,
            guide_menu: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasAction {
    None,
    ApplyPreviewFilter,
    CancelPreviewFilter,
    RunAiLamaRemove,
    RunAiSamMask,
}

impl CanvasState {
    /// Sync active Monitor ICC display profile; triggers an instant GPU display texture refresh when toggled or changed.
    pub fn sync_monitor_icc(&mut self, icc: Option<Arc<MonitorIccProfile>>, rev: u64) {
        if self.monitor_icc_rev != rev {
            self.monitor_icc = icc;
            self.monitor_icc_rev = rev;
            self.dirty_composite = true;
            self.preview_dirty_tex = true;
            self.xform_last_key = None;
            self.liquify.preview_doc_rect = None;
        }
    }

    /// Converts sRGB working pixels into a GPU display `ColorImage`, applying the active Monitor ICC profile if enabled.
    fn make_display_color_image(icc: Option<&MonitorIccProfile>, w: usize, h: usize, rgba: &[u8]) -> ColorImage {
        if let Some(prof) = icc {
            let mapped = prof.transform_rgba8(rgba);
            ColorImage::from_rgba_unmultiplied([w, h], &mapped)
        } else {
            ColorImage::from_rgba_unmultiplied([w, h], rgba)
        }
    }

    /// Sample the exact visible composited pixel color at document coordinates `dp`.
    pub fn sample_composite_rgba(&self, dp: [f32; 2]) -> Option<[u8; 4]> {
        let comp = self.cached_composite.as_ref()?;
        let x = dp[0].floor() as i32;
        let y = dp[1].floor() as i32;
        if x < 0 || y < 0 || x >= comp.width as i32 || y >= comp.height as i32 {
            return None;
        }
        let idx = ((y as usize) * (comp.width as usize) + (x as usize)) * 4;
        if idx + 3 < comp.data.len() {
            Some([comp.data[idx], comp.data[idx + 1], comp.data[idx + 2], 255])
        } else {
            None
        }
    }

    pub fn fit_to_rect(&mut self, rect: Rect, doc: &Document) {
        let margin = 44.0;
        let avail_w = (rect.width() - margin).max(64.0);
        let avail_h = (rect.height() - margin).max(64.0);
        let zx = avail_w / (doc.width.max(1) as f32);
        let zy = avail_h / (doc.height.max(1) as f32);
        self.zoom = zx.min(zy).clamp(0.05, 8.0);
        self.pan = Vec2::ZERO;
        self.initialized_fit = true;
    }

    pub fn zoom_100(&mut self, _rect: Rect, _doc: &Document) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    pub fn clear_ai_remove_mask(&mut self) {
        self.ai_remove_mask.clear();
        self.ai_mask_dims = (0, 0);
        self.ai_mask_tex = None;
        self.ai_mask_dirty = false;
    }

    pub fn has_ai_remove_mask(&self) -> bool {
        self.ai_remove_mask.iter().any(|&v| v > 10)
    }

    /// Returns the exact live composited image currently displayed on canvas — including real-time
    /// interactive slider-scrubbing proxies AND live OpenFX / Studio Action previews — along with a
    /// monotonic revision so Scopes and Tone Curves Histograms update at 60 FPS while color grading!
    pub fn live_scope_source(&self) -> Option<(&RgbaImage, u64)> {
        if self.preview_active && !self.preview_show_original {
            if let Some(ref img) = self.preview_image {
                return Some((img, self.scope_revision));
            }
        }
        if self.scrub_proxy_active || self.scrub_partial_pending {
            if let Some(ref img) = self.scrub_proxy_composite {
                return Some((img, self.scope_revision));
            }
        }
        self.cached_composite.as_ref().map(|img| (img, self.scope_revision))
    }

    /// True while a fast interactive scrub preview is active and awaiting mouse release to settle full-res.
    pub fn is_scrubbing_active(&self) -> bool {
        self.scrub_proxy_active || self.scrub_partial_pending
    }

    pub fn clear_preview(&mut self) {
        let was_active = self.preview_active;
        self.preview_active = false;
        self.preview_image = None;
        self.preview_tex = None;
        self.preview_dirty_tex = false;
        self.preview_filter_name.clear();
        self.scrub_proxy_doc = None;
        self.scrub_proxy_active = false;
        self.scrub_proxy_composite = None;
        self.scrub_last_activity = None;
        self.scope_proxy_doc = None;
        self.scrub_partial_pending = false;
        self.interactive_scrub = false;
        if was_active {
            self.scope_revision = self.scope_revision.wrapping_add(1);
        }
    }

    pub fn set_preview(&mut self, name: impl Into<String>, img: RgbaImage) {
        self.preview_active = true;
        self.preview_filter_name = name.into();
        self.preview_image = Some(img);
        self.preview_dirty_tex = true;
        self.scope_revision = self.scope_revision.wrapping_add(1);
    }

    pub fn commit_crop(&mut self, doc: &mut Document, history: &mut History, status: &mut String) {
        let Some(r) = self.crop.rect else { return };
        let cx = r[0].round().max(0.0) as u32;
        let cy = r[1].round().max(0.0) as u32;
        let cw = (r[2] - r[0]).round().max(8.0) as u32;
        let ch = (r[3] - r[1]).round().max(8.0) as u32;
        let snap = doc.clone();
        if doc.crop(cx, cy, cw, ch) {
            history.push("Crop Image", &snap);
            self.crop.reset(doc.width, doc.height);
            self.liquify.reset();
            self.xform_small_doc_cache = None;
            self.scrub_proxy_doc = None;
            self.scrub_proxy_active = false;
            self.scrub_proxy_composite = None;
            self.scope_proxy_doc = None;
            self.cached_composite = None;
            self.scope_revision = self.scope_revision.wrapping_add(1);
            self.texture = None;
            self.dirty_composite = true;
            self.dirty_rect = None;
            self.did_modify_doc = true;
            self.initialized_fit = false;
            self.select.contour_dirty = true;
            *status = format!("Cropped image to {} × {} px.", doc.width, doc.height);
        }
    }

    pub fn commit_liquify(&mut self, doc: &mut Document, history: &mut History, status: &mut String) {
        if self.liquify.editing_layer_id.is_some() {
            // Non-destructive Liquify Filter Layer is already saved live after every stroke!
            *status = "Non-destructive Liquify Filter Layer is already live!".into();
            return;
        }
        if !self.liquify.mesh.has_warp() {
            return;
        }
        let snap = doc.clone();
        if mod_liquify::apply_liquify_to_doc(doc, &self.liquify.mesh) {
            history.push("Liquify Warp", &snap);
            self.liquify.reset();
            self.xform_small_doc_cache = None;
            self.dirty_composite = true;
            self.dirty_rect = None;
            self.did_modify_doc = true;
            *status = "Baked full-resolution Liquify warp into active layer.".into();
        }
    }

    /// Saves the current live Liquify warp as a Non-Destructive `Liquify Warp` Filter Layer
    /// (original pixels untouched; toggleable, maskable, intensity-adjustable & re-editable anytime!).
    pub fn commit_liquify_as_filter_layer(&mut self, doc: &mut Document, history: &mut History, status: &mut String) {
        if self.liquify.editing_layer_id.is_some() {
            *status = "Already editing a Non-Destructive Liquify Filter Layer!".into();
            return;
        }
        history.push("Add Liquify Filter Layer", doc);
        let spec = kroma_core::AdjustmentSpec::liquify_from_mesh(
            self.liquify.mesh.gw,
            self.liquify.mesh.gh,
            self.liquify.mesh.disp.clone(),
        );
        let idx = doc.add_adjustment_layer("Liquify Warp", spec);
        let new_id = doc.layers[idx].id;
        self.liquify.editing_layer_id = Some(new_id);
        self.liquify.editing_layer_rev = doc.revision;
        self.liquify.preview_tex = None;
        self.liquify.preview_doc_rect = None;
        self.liquify.last_preview_key = None;
        self.liquify.filter_base_cache = None;
        self.xform_small_doc_cache = None;
        self.dirty_composite = true;
        self.dirty_rect = None;
        self.did_modify_doc = true;
        *status = "Saved Liquify as Non-Destructive Filter Layer — keep sculpting anytime or mask/fade in Layers!".into();
    }

    /// Creates a brand-new empty Non-Destructive `Liquify Warp` Filter Layer above the active layer and binds it!
    pub fn create_empty_liquify_filter_layer(&mut self, doc: &mut Document, history: &mut History, status: &mut String) {
        history.push("Add Liquify Filter Layer", doc);
        let idx = doc.add_adjustment_layer("Liquify Warp", kroma_core::AdjustmentSpec::default_liquify());
        let new_id = doc.layers[idx].id;
        self.liquify.reset();
        self.liquify.editing_layer_id = Some(new_id);
        self.liquify.editing_layer_rev = doc.revision;
        self.dirty_composite = true;
        self.did_modify_doc = true;
        *status = "Added Non-Destructive Liquify Filter Layer — sculpt freely on the canvas!".into();
    }

    /// Keeps `self.liquify.mesh` synchronized when the active layer is a Non-Destructive Liquify Filter Layer.
    fn sync_liquify_filter_layer(&mut self, doc: &Document) {
        let active_liq = doc.active_layer_ref().and_then(|l| {
            if let kroma_core::LayerKind::Adjustment(kroma_core::AdjustmentSpec::Liquify {
                gw,
                gh,
                disp,
                ..
            }) = &l.kind
            {
                Some((l.id, *gw as usize, *gh as usize, disp))
            } else {
                None
            }
        });
        match active_liq {
            Some((lid, gw, gh, disp)) => {
                if !self.liquify.dragging
                    && (self.liquify.editing_layer_id != Some(lid)
                        || self.liquify.editing_layer_rev != doc.revision)
                {
                    let same_layer = self.liquify.editing_layer_id == Some(lid);
                    if self.liquify.mesh.gw != gw || self.liquify.mesh.gh != gh {
                        self.liquify.mesh = mod_liquify::LiquifyMesh::new(gw.max(2), gh.max(2));
                    } else if !same_layer {
                        self.liquify.mesh.freeze.fill(0.0);
                    }
                    if disp.len() == self.liquify.mesh.disp.len() {
                        self.liquify.mesh.disp.copy_from_slice(disp);
                    } else {
                        self.liquify.mesh.disp.fill([0.0, 0.0]);
                    }
                    self.liquify.mesh.revision = self.liquify.mesh.revision.wrapping_add(1);
                    self.liquify.editing_layer_id = Some(lid);
                    self.liquify.editing_layer_rev = doc.revision;
                    self.liquify.filter_base_cache = None;
                    self.liquify.preview_tex = None;
                    self.liquify.preview_doc_rect = None;
                }
            }
            None => {
                if self.liquify.editing_layer_id.is_some() {
                    self.liquify.reset();
                }
            }
        }
    }

    /// Accumulates a tight dirty bounding box for <1ms partial recomposite + GPU `set_partial`!
    pub fn mark_dirty_stroke(&mut self, doc: &Document, a: [f32; 2], b: [f32; 2], radius: f32) {
        let pad = radius + 4.0;
        let x0 = (a[0].min(b[0]) - pad).floor().max(0.0) as u32;
        let y0 = (a[1].min(b[1]) - pad).floor().max(0.0) as u32;
        let x1 = ((a[0].max(b[0]) + pad).ceil().max(0.0) as u32).min(doc.width);
        let y1 = ((a[1].max(b[1]) + pad).ceil().max(0.0) as u32).min(doc.height);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        self.dirty_rect = match self.dirty_rect {
            Some([px0, py0, px1, py1]) => Some([px0.min(x0), py0.min(y0), px1.max(x1), py1.max(y1)]),
            None => Some([x0, y0, x1, y1]),
        };
    }

    /// Renders a razor-sharp, native screen-resolution live Liquify preview of ONLY the visible viewport
    /// directly from the full-resolution source layer — 100% crisp at EVERY zoom level (10%–800%) in <5 ms!
    fn ensure_live_liquify_texture(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        vis_doc_rect: Option<[u32; 4]>,
        vis_screen_size: Vec2,
    ) {
        if !self.liquify.mesh.has_warp() {
            return;
        }
        let Some([vx0, vy0, vx1, vy1]) = vis_doc_rect else {
            return;
        };
        let rw = vx1.saturating_sub(vx0).max(1);
        let rh = vy1.saturating_sub(vy0).max(1);
        let ppp = ctx.pixels_per_point().clamp(1.0, 2.0);
        let target_w = ((vis_screen_size.x * ppp).ceil() as u32).clamp(32, rw).min(1920);
        let target_h = ((vis_screen_size.y * ppp).ceil() as u32).clamp(32, rh).min(1920);
        // Preserve exact aspect ratio of the visible document rect so pixels stay square and crisp!
        let scale = (target_w as f32 / rw as f32).min(target_h as f32 / rh as f32).min(1.0);
        let out_w = ((rw as f32 * scale).round() as u32).clamp(16, rw);
        let out_h = ((rh as f32 * scale).round() as u32).clamp(16, rh);

        let key = (doc.revision, doc.active_layer, self.liquify.mesh.revision, [vx0, vy0, vx1, vy1], out_w, out_h);
        if self.liquify.last_preview_key == Some(key) && self.liquify.preview_tex.is_some() {
            return;
        }
        self.liquify.last_preview_key = Some(key);

        let Some(orig_layer) = doc.active_layer_ref() else {
            return;
        };

        // Non-Destructive Liquify Filter Layer live viewport preview (60 FPS razor-sharp, zero double-warp!)
        if let kroma_core::LayerKind::Adjustment(kroma_core::AdjustmentSpec::Liquify { strength, .. }) =
            &orig_layer.kind
        {
            let lid = orig_layer.id;
            let cache_valid = matches!(
                &self.liquify.filter_base_cache,
                Some((rev, cid, r, cw, ch, _))
                    if *rev == doc.revision
                        && *cid == lid
                        && *r == [vx0, vy0, vx1, vy1]
                        && *cw == out_w
                        && *ch == out_h
            );
            if !cache_valid {
                let mut vp_doc = doc.build_viewport_slice(vx0, vy0, vx1, vy1, out_w, out_h, false);
                if let Some(l) = vp_doc.layers.iter_mut().find(|l| l.id == lid) {
                    l.visible = false;
                }
                let base_comp = vp_doc.composite();
                self.liquify.filter_base_cache =
                    Some((doc.revision, lid, [vx0, vy0, vx1, vy1], out_w, out_h, base_comp));
            }
            let Some((_, _, _, _, _, ref base_img)) = self.liquify.filter_base_cache else {
                return;
            };
            let comp = mod_liquify::warp_viewport_slice_rgba(
                base_img,
                &self.liquify.mesh,
                vx0,
                vy0,
                vx1,
                vy1,
                doc.width,
                doc.height,
                *strength,
            );
            let ci = Self::make_display_color_image(
                self.monitor_icc.as_deref(),
                comp.width as usize,
                comp.height as usize,
                &comp.data,
            );
            match &mut self.liquify.preview_tex {
                Some(tex) => tex.set(ci, TextureOptions::LINEAR),
                None => self.liquify.preview_tex = Some(ctx.load_texture("kroma_liquify_live", ci, TextureOptions::LINEAR)),
            }
            self.liquify.preview_doc_rect = Some([vx0, vy0, vx1, vy1]);
            return;
        }

        if !orig_layer.is_paint() {
            return;
        }

        // Fast path: single opaque paint layer with no adjustments/groups -> direct 1.5 ms warp!
        let single_layer_fast = doc.layers.len() == 1
            && orig_layer.visible
            && orig_layer.opacity >= 0.999
            && orig_layer.mask.is_none()
            && !doc.soft_proof_cmyk
            && !doc.gamut_warning
            && doc.gamut == kroma_core::ColorGamut::Srgb;

        let comp = if single_layer_fast {
            mod_liquify::warp_image_viewport(&orig_layer.pixels, &self.liquify.mesh, vx0, vy0, vx1, vy1, out_w, out_h)
        } else {
            // Multi-layer / Adjustment / Group / Mask path: cache the viewport slice of surrounding layers
            // once per pan/zoom, and on every Liquify drag frame warp ONLY the full-res active layer!
            let cache_valid = matches!(
                &self.liquify.vp_doc_cache,
                Some((rev, act, r, cw, ch, _))
                    if *rev == doc.revision
                        && *act == doc.active_layer
                        && *r == [vx0, vy0, vx1, vy1]
                        && *cw == out_w
                        && *ch == out_h
            );
            if !cache_valid {
                let vp_doc = doc.build_viewport_slice(vx0, vy0, vx1, vy1, out_w, out_h, true);
                self.liquify.vp_doc_cache = Some((doc.revision, doc.active_layer, [vx0, vy0, vx1, vy1], out_w, out_h, vp_doc));
            }
            let Some((_, _, _, _, _, ref vp_doc)) = self.liquify.vp_doc_cache else {
                return;
            };
            let mut temp = kroma_core::Layer {
                id: orig_layer.id,
                name: orig_layer.name.clone(),
                kind: orig_layer.kind.clone(),
                pixels: mod_liquify::warp_image_viewport(
                    &orig_layer.pixels,
                    &self.liquify.mesh,
                    vx0,
                    vy0,
                    vx1,
                    vy1,
                    out_w,
                    out_h,
                ),
                mask: orig_layer.mask.as_ref().map(|m| {
                    mod_liquify::warp_mask_viewport(m, &self.liquify.mesh, vx0, vy0, vx1, vy1, out_w, out_h)
                }),
                visible: orig_layer.visible,
                opacity: orig_layer.opacity,
                blend: orig_layer.blend,
                is_group: false,
                parent_group: orig_layer.parent_group,
                collapsed: false,
                layer_rev: orig_layer.layer_rev,
            };
            temp.pixels.f32_data = None;
            vp_doc.composite_with_active_override(Some(&temp))
        };

        let ci = Self::make_display_color_image(self.monitor_icc.as_deref(), comp.width as usize, comp.height as usize, &comp.data);
        match &mut self.liquify.preview_tex {
            Some(tex) => tex.set(ci, TextureOptions::LINEAR),
            None => self.liquify.preview_tex = Some(ctx.load_texture("kroma_liquify_live", ci, TextureOptions::LINEAR)),
        }
        self.liquify.preview_doc_rect = Some([vx0, vy0, vx1, vy1]);
    }

    pub fn commit_transform(&mut self, doc: &mut Document, history: &mut History, status: &mut String) {
        if self.transform.is_identity() {
            return;
        }
        history.push("Transform Layer", doc);
        mod_transform::apply_layer_affine(
            doc,
            self.transform.tx,
            self.transform.ty,
            self.transform.sx,
            self.transform.sy,
            self.transform.angle_deg,
            self.transform.flip_h,
            self.transform.flip_v,
        );
        self.transform.reset();
        self.xform_preview_tex = None;
        self.xform_last_key = None;
        self.xform_small_doc_cache = None;
        self.dirty_composite = true;
        self.did_modify_doc = true;
        self.select.contour_dirty = true;
        *status = if doc.selection.is_some() {
            "Committed transform to selected pixels!".into()
        } else {
            "Committed layer transform.".into()
        };
    }

    /// Build a fast real-time live composite of the moving / scaling / rotating / flipping active layer!
    #[allow(clippy::too_many_arguments)]
    fn ensure_live_xform_texture(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        tx: f32,
        ty: f32,
        sx: f32,
        sy: f32,
        angle_deg: f32,
        flip_h: bool,
        flip_v: bool,
    ) {
        let key = (
            doc.revision,
            doc.active_layer,
            (tx * 2.0).round() as i32,
            (ty * 2.0).round() as i32,
            (sx * 1000.0).round() as i32,
            (sy * 1000.0).round() as i32,
            (angle_deg * 10.0).round() as i32,
            flip_h,
            flip_v,
        );
        if self.xform_last_key == Some(key) && self.xform_preview_tex.is_some() {
            return;
        }
        self.xform_last_key = Some(key);

        // Cache a crisp ~1600px working copy of the document so dragging 45MP layers stays 60 FPS & sharp!
        let (small_doc, scale) = match &self.xform_small_doc_cache {
            Some((rev, d, s)) if *rev == doc.revision && d.active_layer == doc.active_layer => (d, *s),
            _ => {
                let (mut d, s) = doc.build_fast_proxy(1600);
                d.active_layer = doc.active_layer;
                self.xform_small_doc_cache = Some((doc.revision, d, s));
                let (_, ref d_ref, s_val) = self.xform_small_doc_cache.as_ref().unwrap();
                (d_ref, *s_val)
            }
        };

        let Some(orig_layer) = small_doc.active_layer_ref() else {
            return;
        };
        let temp = mod_transform::build_transform_preview_layer(
            orig_layer,
            small_doc.selection.as_ref(),
            tx * scale,
            ty * scale,
            sx,
            sy,
            angle_deg,
            flip_h,
            flip_v,
        );
        let comp = small_doc.composite_with_active_override(Some(&temp));
        let ci = Self::make_display_color_image(self.monitor_icc.as_deref(), comp.width as usize, comp.height as usize, &comp.data);
        match &mut self.xform_preview_tex {
            Some(tex) => tex.set(ci, TextureOptions::LINEAR),
            None => self.xform_preview_tex = Some(ctx.load_texture("kroma_xform_live", ci, TextureOptions::LINEAR)),
        }
    }

    fn ensure_texture(&mut self, ctx: &egui::Context, doc: &Document, vis_doc_rect: Option<[u32; 4]>) {
        // 1. Ultra-fast <1ms partial dirty-rect update during continuous brush painting!
        if !self.dirty_composite {
            let icc_ref = self.monitor_icc.clone();
            if let (Some([rx0, ry0, rx1, ry1]), Some(ref mut cached), Some(ref mut tex)) = (
                self.dirty_rect.take(),
                &mut self.cached_composite,
                &mut self.texture,
            ) {
                if cached.width == doc.width && cached.height == doc.height {
                    if let Some((px, py, pw, ph, patch)) =
                        doc.composite_rect_into_u8(rx0, ry0, rx1, ry1, &mut cached.data)
                    {
                        let ci = Self::make_display_color_image(icc_ref.as_deref(), pw as usize, ph as usize, &patch);
                        tex.set_partial([px as usize, py as usize], ci, TextureOptions::LINEAR);
                        self.composite_revision = self.composite_revision.wrapping_add(1);
                        self.scope_revision = self.scope_revision.wrapping_add(1);
                        self.ghost_last_key = None;
                        self.scrub_proxy_active = false;
                        self.scrub_partial_pending = false;
                        self.scrub_proxy_composite = None;
                        return;
                    }
                }
            }
            if self.texture.is_some() {
                if self.scrub_proxy_active || self.scrub_partial_pending {
                    self.scrub_proxy_active = false;
                    self.scrub_partial_pending = false;
                    self.scrub_proxy_composite = None;
                    self.scope_revision = self.scope_revision.wrapping_add(1);
                }
                return;
            }
        }

        // 2. Razor-Sharp Interactive Scrubbing while dragging Layer Opacity, Tone Curves, or Filter sliders!
        //    - When zoomed in tightly (visible area <= limit), updates ONLY the visible viewport rectangle at 100% FULL RES.
        //    - When zoomed out or with heavy spatial filters (Liquify/Blur), composites a crisp 1200px proxy at 120+ FPS!
        //    - Holds a 140 ms grace window after stylus/mouse lift so rapid consecutive curve nudges never stutter.
        let px_count = (doc.width as u64) * (doc.height as u64);
        let pointer_held = ctx.input(|i| i.pointer.primary_down());
        if self.interactive_scrub {
            self.scrub_last_activity = Some(std::time::Instant::now());
        }
        let in_settle_grace = self
            .scrub_last_activity
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(140));
        if px_count > 1_800_000
            && (self.interactive_scrub
                || ((self.scrub_partial_pending || self.scrub_proxy_active) && (pointer_held || in_settle_grace)))
        {
            let slider_moved = self.interactive_scrub;
            self.interactive_scrub = false;

            let has_heavy_spatial = doc.layers.iter().any(|l| {
                l.visible
                    && l.opacity > 0.0
                    && (matches!(
                        &l.kind,
                        kroma_core::LayerKind::Adjustment(
                            kroma_core::AdjustmentSpec::GaussianBlur { radius_px }
                                | kroma_core::AdjustmentSpec::LensBlur { radius_px, .. }
                        ) if *radius_px > 2.5
                    ) || l.is_spatial_filter())
            });
            let active_adj_count = doc
                .layers
                .iter()
                .filter(|l| l.visible && l.opacity > 0.001 && l.is_adjustment())
                .count();
            // Default (Full-Res Crisp Mode): render 100% native 1:1 full-res viewport up to 8.5 MP
            // and 2400px supersampled (>2× screen density) when zoomed all the way out -> ZERO pixelation!
            // Optional Performance Mode (`fast_scrub_preview`): 1200px fast proxy for extreme stacks / modest CPUs.
            let fullres_limit: u64 = if self.fast_scrub_preview {
                if has_heavy_spatial {
                    900_000
                } else if active_adj_count >= 4 {
                    1_500_000
                } else {
                    3_200_000
                }
            } else {
                8_500_000
            };
            let target_proxy_side: u32 = if self.fast_scrub_preview { 1200 } else { 2400 };

            let can_viewport_fullres = vis_doc_rect.and_then(|[vx0, vy0, vx1, vy1]| {
                let area = (vx1.saturating_sub(vx0) as u64) * (vy1.saturating_sub(vy0) as u64);
                let has_base = self.texture.is_some()
                    && self
                        .cached_composite
                        .as_ref()
                        .is_some_and(|c| c.width == doc.width && c.height == doc.height);
                if has_base && area > 0 && area <= fullres_limit {
                    Some([vx0, vy0, vx1, vy1])
                } else {
                    None
                }
            });

            if let Some([vx0, vy0, vx1, vy1]) = can_viewport_fullres {
                if slider_moved {
                    let icc_ref = self.monitor_icc.clone();
                    if let (Some(ref mut cached), Some(ref mut tex)) = (&mut self.cached_composite, &mut self.texture) {
                        if let Some((px, py, pw, ph, patch)) =
                            doc.composite_rect_into_u8(vx0, vy0, vx1, vy1, &mut cached.data)
                        {
                            let ci = Self::make_display_color_image(icc_ref.as_deref(), pw as usize, ph as usize, &patch);
                            tex.set_partial([px as usize, py as usize], ci, TextureOptions::LINEAR);
                            self.composite_revision = self.composite_revision.wrapping_add(1);
                            self.ghost_last_key = None;
                        }
                    }
                    // Keep full-frame Scopes & Curves Histogram 100% live and ghost-free even while zoomed in!
                    // A 512px proxy composites in ~1 ms and only runs when Scopes or a Filter popup is open.
                    if self.scopes_visible {
                        let synced = match &mut self.scope_proxy_doc {
                            Some((ref mut sdoc, sc)) => sdoc.sync_proxy_metadata_from(doc, *sc),
                            None => false,
                        };
                        if !synced {
                            self.scope_proxy_doc = Some(doc.build_fast_proxy(512));
                        }
                        if let Some((ref sdoc, _)) = self.scope_proxy_doc {
                            self.scrub_proxy_composite = Some(sdoc.composite());
                        }
                    } else {
                        self.scrub_proxy_composite = None;
                    }
                    self.scope_revision = self.scope_revision.wrapping_add(1);
                }
                self.scrub_proxy_active = false;
                self.scrub_partial_pending = true;
                if !pointer_held {
                    ctx.request_repaint_after(std::time::Duration::from_millis(145));
                }
                return;
            }

            // Zoomed out on a giant photo: 2400px supersampled (default, zero pixelation!) or 1200px (Fast Performance Mode)
            let need_proxy_render = slider_moved || self.scrub_proxy_tex.is_none();
            if need_proxy_render {
                let synced = match &mut self.scrub_proxy_doc {
                    Some((ref mut pdoc, sc, max_s)) if *max_s == target_proxy_side => {
                        pdoc.sync_proxy_metadata_from(doc, *sc)
                    }
                    _ => false,
                };
                if !synced {
                    let (pdoc, sc) = doc.build_fast_proxy(target_proxy_side);
                    self.scrub_proxy_doc = Some((pdoc, sc, target_proxy_side));
                }
                if let Some((ref pdoc, _, _)) = self.scrub_proxy_doc {
                    let comp = pdoc.composite();
                    let ci = Self::make_display_color_image(self.monitor_icc.as_deref(), comp.width as usize, comp.height as usize, &comp.data);
                    match &mut self.scrub_proxy_tex {
                        Some(tex) => tex.set(ci, TextureOptions::LINEAR),
                        None => self.scrub_proxy_tex = Some(ctx.load_texture("kroma_scrub_proxy", ci, TextureOptions::LINEAR)),
                    }
                    // Reuse the exact freshly-composited proxy frame for zero-cost 60+ FPS live Scopes!
                    self.scrub_proxy_composite = Some(comp);
                    self.scope_revision = self.scope_revision.wrapping_add(1);
                }
            }
            self.scrub_proxy_active = true;
            self.scrub_partial_pending = false;
            if !pointer_held {
                ctx.request_repaint_after(std::time::Duration::from_millis(145));
            }
            return;
        }

        // 3. Full-resolution crisp composite
        self.interactive_scrub = false;
        self.scrub_last_activity = None;
        self.scrub_proxy_active = false;
        self.scrub_partial_pending = false;
        self.scrub_proxy_composite = None;
        let comp = doc.composite();
        let ci = Self::make_display_color_image(self.monitor_icc.as_deref(), comp.width as usize, comp.height as usize, &comp.data);
        match &mut self.texture {
            Some(tex) => tex.set(ci, TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("kroma_canvas", ci, TextureOptions::LINEAR)),
        }
        self.cached_composite = Some(comp);
        self.composite_revision = self.composite_revision.wrapping_add(1);
        self.scope_revision = self.scope_revision.wrapping_add(1);
        self.dirty_composite = false;
        self.dirty_rect = None;
        self.ghost_last_key = None;
    }

    fn ensure_checker_texture(&mut self, ctx: &egui::Context) {
        if self.checker_tex.is_some() {
            return;
        }
        let a = [56u8, 60, 66, 255];
        let b = [46u8, 50, 56, 255];
        let pixels = [
            a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3],
            b[0], b[1], b[2], b[3], a[0], a[1], a[2], a[3],
        ];
        let ci = ColorImage::from_rgba_unmultiplied([2, 2], &pixels);
        let opts = TextureOptions {
            magnification: egui::TextureFilter::Nearest,
            minification: egui::TextureFilter::Nearest,
            wrap_mode: egui::TextureWrapMode::Repeat,
            mipmap_mode: None,
        };
        self.checker_tex = Some(ctx.load_texture("kroma_checker_gpu", ci, opts));
    }

    fn ensure_preview_texture(&mut self, ctx: &egui::Context) {
        if !self.preview_active || !self.preview_dirty_tex {
            return;
        }
        if let Some(ref img) = self.preview_image {
            let ci = Self::make_display_color_image(self.monitor_icc.as_deref(), img.width as usize, img.height as usize, &img.data);
            match &mut self.preview_tex {
                Some(tex) => tex.set(ci, TextureOptions::LINEAR),
                None => self.preview_tex = Some(ctx.load_texture("kroma_preview", ci, TextureOptions::LINEAR)),
            }
        }
        self.preview_dirty_tex = false;
    }

    fn ensure_ai_mask_texture(&mut self, ctx: &egui::Context, doc: &Document) {
        if self.ai_mask_dims != (doc.width, doc.height) && !self.ai_remove_mask.is_empty() {
            self.clear_ai_remove_mask();
            return;
        }
        if !self.ai_mask_dirty || self.ai_remove_mask.is_empty() {
            return;
        }
        let w = doc.width as usize;
        let h = doc.height as usize;
        let mut rgba = vec![0u8; w * h * 4];
        for i in 0..(w * h) {
            let v = self.ai_remove_mask[i];
            if v > 0 {
                rgba[i * 4] = 245;
                rgba[i * 4 + 1] = 65;
                rgba[i * 4 + 2] = 85;
                rgba[i * 4 + 3] = ((v as f32) * 0.50) as u8;
            }
        }
        let ci = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
        match &mut self.ai_mask_tex {
            Some(tex) => tex.set(ci, TextureOptions::LINEAR),
            None => self.ai_mask_tex = Some(ctx.load_texture("kroma_ai_mask", ci, TextureOptions::LINEAR)),
        }
        self.ai_mask_dirty = false;
    }

    fn stamp_ai_remove_segment(&mut self, doc: &Document, from: [f32; 2], to: [f32; 2], radius: f32, erase: bool) {
        let w = doc.width as usize;
        let h = doc.height as usize;
        if self.ai_mask_dims != (doc.width, doc.height) || self.ai_remove_mask.len() != w * h {
            if erase {
                return;
            }
            self.ai_remove_mask = vec![0u8; w * h];
            self.ai_mask_dims = (doc.width, doc.height);
        }
        let dx = to[0] - from[0];
        let dy = to[1] - from[1];
        let dist = (dx * dx + dy * dy).sqrt();
        let step = (radius * 0.25).max(2.0);
        let steps = (dist / step).ceil().max(1.0) as usize;
        let r2 = radius * radius;
        let fill_val = if erase { 0u8 } else { 255u8 };
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let cx = from[0] + dx * t;
            let cy = from[1] + dy * t;
            let x0 = ((cx - radius).floor() as isize).max(0) as usize;
            let y0 = ((cy - radius).floor() as isize).max(0) as usize;
            let x1 = ((cx + radius).ceil() as usize).min(w.saturating_sub(1));
            let y1 = ((cy + radius).ceil() as usize).min(h.saturating_sub(1));
            for y in y0..=y1 {
                let ddy = y as f32 - cy;
                for x in x0..=x1 {
                    let ddx = x as f32 - cx;
                    if ddx * ddx + ddy * ddy <= r2 {
                        self.ai_remove_mask[y * w + x] = fill_val;
                    }
                }
            }
        }
        self.ai_mask_dirty = true;
    }

    fn update_clone_ghost(&mut self, ctx: &egui::Context, src_doc: [f32; 2], radius: f32, hardness: f32) {
        let Some(ref comp) = self.cached_composite else {
            return;
        };
        let key = (
            src_doc[0].round() as i32,
            src_doc[1].round() as i32,
            radius.round() as i32,
            (hardness * 100.0).round() as i32,
            comp.width as i32,
        );
        if self.ghost_last_key == Some(key) && self.ghost_tex.is_some() {
            return;
        }
        self.ghost_last_key = Some(key);

        let side = 72usize;
        let mut rgba = vec![0u8; side * side * 4];
        let cw = comp.width as isize;
        let ch = comp.height as isize;
        let r = radius.max(2.0);
        let inner = hardness.clamp(0.0, 0.96);

        for gy in 0..side {
            let ny = ((gy as f32 + 0.5) / side as f32) * 2.0 - 1.0;
            for gx in 0..side {
                let nx = ((gx as f32 + 0.5) / side as f32) * 2.0 - 1.0;
                let d = (nx * nx + ny * ny).sqrt();
                if d >= 1.0 {
                    continue;
                }
                let falloff = if d <= inner {
                    1.0
                } else {
                    let t = ((d - inner) / (1.0 - inner).max(0.01)).clamp(0.0, 1.0);
                    1.0 - t * t * (3.0 - 2.0 * t)
                };
                let sx = (src_doc[0] + nx * r).round() as isize;
                let sy = (src_doc[1] + ny * r).round() as isize;
                if sx < 0 || sy < 0 || sx >= cw || sy >= ch {
                    continue;
                }
                let si = ((sy as usize) * (cw as usize) + (sx as usize)) * 4;
                let di = (gy * side + gx) * 4;
                rgba[di] = comp.data[si];
                rgba[di + 1] = comp.data[si + 1];
                rgba[di + 2] = comp.data[si + 2];
                rgba[di + 3] = (falloff * 185.0) as u8;
            }
        }
        let ci = ColorImage::from_rgba_unmultiplied([side, side], &rgba);
        match &mut self.ghost_tex {
            Some(tex) => tex.set(ci, TextureOptions::LINEAR),
            None => self.ghost_tex = Some(ctx.load_texture("kroma_clone_ghost", ci, TextureOptions::LINEAR)),
        }
    }

    pub fn doc_rect_in_screen(&self, canvas_rect: Rect, img_w: u32, img_h: u32) -> Rect {
        let size = Vec2::new(img_w as f32 * self.zoom, img_h as f32 * self.zoom);
        Rect::from_center_size(canvas_rect.center() + self.pan, size)
    }

    pub fn screen_to_doc(&self, canvas_rect: Rect, doc: &Document, screen_pos: Pos2) -> [f32; 2] {
        let img_rect = self.doc_rect_in_screen(canvas_rect, doc.width, doc.height);
        [
            (screen_pos.x - img_rect.min.x) / self.zoom,
            (screen_pos.y - img_rect.min.y) / self.zoom,
        ]
    }

    pub fn doc_to_screen(&self, canvas_rect: Rect, doc: &Document, doc_pos: [f32; 2]) -> Pos2 {
        let img_rect = self.doc_rect_in_screen(canvas_rect, doc.width, doc.height);
        Pos2::new(
            img_rect.min.x + doc_pos[0] * self.zoom,
            img_rect.min.y + doc_pos[1] * self.zoom,
        )
    }

    fn zoom_around(&mut self, rect: Rect, doc: &Document, anchor_screen: Pos2, anchor_doc: [f32; 2], factor: f32) {
        self.zoom = (self.zoom * factor).clamp(0.05, 16.0);
        let after_img_rect = self.doc_rect_in_screen(rect, doc.width, doc.height);
        let after_screen = Pos2::new(
            after_img_rect.min.x + anchor_doc[0] * self.zoom,
            after_img_rect.min.y + anchor_doc[1] * self.zoom,
        );
        self.pan += anchor_screen - after_screen;
    }

    /// Returns tight `[x0, y0, x1, y1]` bounds to wrap Free Transform & Move around:
    /// hugs the active Selection tightly when a Selection exists, otherwise the full document!
    fn transform_base_bounds(&self, doc: &Document) -> [f32; 4] {
        doc.selection
            .as_ref()
            .and_then(|s| s.bounds())
            .unwrap_or([0.0, 0.0, doc.width as f32, doc.height as f32])
    }

    /// Compute the 4 transformed bounding-box corners in document coordinates (tightly hugging Selection!).
    fn transform_corners_doc(&self, doc: &Document) -> [Pos2; 4] {
        let [bx0, by0, bx1, by1] = self.transform_base_bounds(doc);
        let hw = ((bx1 - bx0) * 0.5).max(4.0) * self.transform.sx;
        let hh = ((by1 - by0) * 0.5).max(4.0) * self.transform.sy;
        let cx = (bx0 + bx1) * 0.5 + self.transform.tx;
        let cy = (by0 + by1) * 0.5 + self.transform.ty;
        let rad = self.transform.angle_deg.to_radians();
        let (ca, sa) = (rad.cos(), rad.sin());
        let rot = |x: f32, y: f32| Pos2::new(cx + x * ca - y * sa, cy + x * sa + y * ca);
        [rot(-hw, -hh), rot(hw, -hh), rot(hw, hh), rot(-hw, hh)]
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        history: &mut History,
        registry: &ModuleRegistry,
        active_tool_idx: usize,
        brush: &mut BrushParams,
        wheel: &mut WheelState,
        tablet: &TabletSnapshot,
        status: &mut String,
    ) -> CanvasAction {
        self.drawn_this_frame = true;
        let mut action = CanvasAction::None;
        let avail = ui.available_size();
        let footer_h = 25.0;
        let canvas_size = Vec2::new(avail.x.max(64.0), (avail.y - footer_h).max(64.0));
        let (outer_rect, resp) = ui.allocate_exact_size(canvas_size, Sense::click_and_drag());

        let ruler_s = if self.show_rulers { 20.0 } else { 0.0 };
        let corner_rect = Rect::from_min_size(outer_rect.min, Vec2::splat(ruler_s));
        let top_ruler = Rect::from_min_max(
            Pos2::new(outer_rect.min.x + ruler_s, outer_rect.min.y),
            Pos2::new(outer_rect.max.x, outer_rect.min.y + ruler_s),
        );
        let left_ruler = Rect::from_min_max(
            Pos2::new(outer_rect.min.x, outer_rect.min.y + ruler_s),
            Pos2::new(outer_rect.min.x + ruler_s, outer_rect.max.y),
        );
        let rect = Rect::from_min_max(
            Pos2::new(outer_rect.min.x + ruler_s, outer_rect.min.y + ruler_s),
            outer_rect.max,
        );

        if !self.initialized_fit {
            self.fit_to_rect(rect, doc);
        }
        let img_rect_pre = self.doc_rect_in_screen(rect, doc.width, doc.height);
        let vis_pre = img_rect_pre.intersect(rect);
        let vis_doc_rect = if vis_pre.is_positive() {
            let p0 = self.screen_to_doc(rect, doc, vis_pre.min);
            let p1 = self.screen_to_doc(rect, doc, vis_pre.max);
            let x0 = (p0[0].floor() as i32 - 8).max(0) as u32;
            let y0 = (p0[1].floor() as i32 - 8).max(0) as u32;
            let x1 = ((p1[0].ceil() as i32 + 8).max(0) as u32).min(doc.width);
            let y1 = ((p1[1].ceil() as i32 + 8).max(0) as u32).min(doc.height);
            if x1 > x0 && y1 > y0 { Some([x0, y0, x1, y1]) } else { None }
        } else {
            None
        };
        self.ensure_texture(ui.ctx(), doc, vis_doc_rect);
        self.ensure_checker_texture(ui.ctx());
        self.ensure_preview_texture(ui.ctx());
        self.ensure_ai_mask_texture(ui.ctx(), doc);
        self.select.sync_contour_texture(ui.ctx(), doc);
        self.liquify.sync_freeze_texture(ui.ctx());

        brush.pressure = if tablet.stylus_active { tablet.pressure } else { 1.0 };

        let base_kind = registry
            .tools
            .get(active_tool_idx)
            .filter(|t| t.enabled)
            .map(|t| t.module.kind())
            .unwrap_or(ToolKind::Brush);
        if base_kind == ToolKind::Liquify {
            self.sync_liquify_filter_layer(doc);
        }
        let effective_tool_idx = if tablet.is_eraser
            && !matches!(
                base_kind,
                ToolKind::AiRemoveBrush
                    | ToolKind::MoveLayer
                    | ToolKind::FreeTransform
                    | ToolKind::Crop
                    | ToolKind::Liquify
                    | ToolKind::Select
                    | ToolKind::Gradient
            )
        {
            registry.find_tool_by_id("kroma.brush.eraser").unwrap_or(active_tool_idx)
        } else {
            active_tool_idx
        };
        let active_kind = registry
            .tools
            .get(effective_tool_idx)
            .filter(|t| t.enabled)
            .map(|t| t.module.kind())
            .unwrap_or(ToolKind::Brush);

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(35, 38, 41));

        let img_rect = self.doc_rect_in_screen(rect, doc.width, doc.height);

        // Single-Quad GPU Repeating Checkerboard (replaces 5,000 CPU rectangles/frame -> 0.01ms!)
        let vis_img = img_rect.intersect(rect);
        if vis_img.is_positive() {
            if let Some(ref ctex) = self.checker_tex {
                let tile = (14.0 * self.zoom.clamp(0.4, 2.5)).max(8.0);
                let uv = Rect::from_min_max(
                    Pos2::new((vis_img.min.x - img_rect.min.x) / (tile * 2.0), (vis_img.min.y - img_rect.min.y) / (tile * 2.0)),
                    Pos2::new((vis_img.max.x - img_rect.min.x) / (tile * 2.0), (vis_img.max.y - img_rect.min.y) / (tile * 2.0)),
                );
                painter.image(ctex.id(), vis_img, uv, Color32::WHITE);
            } else {
                painter.rect_filled(vis_img, 0.0, Color32::from_rgb(50, 54, 60));
            }
        }

        // Check if Move Layer, Free Transform, or Real-Time Liquify is actively previewing!
        let live_move = active_kind == ToolKind::MoveLayer
            && self.move_dragging
            && (self.move_delta[0].abs() > 0.5 || self.move_delta[1].abs() > 0.5);
        let live_xform = active_kind == ToolKind::FreeTransform && !self.transform.is_identity();
        let live_liquify = active_kind == ToolKind::Liquify
            && if self.liquify.editing_layer_id.is_some() {
                self.liquify.dragging
            } else {
                self.liquify.mesh.has_warp()
            };
        if live_move {
            self.ensure_live_xform_texture(ui.ctx(), doc, self.move_delta[0], self.move_delta[1], 1.0, 1.0, 0.0, false, false);
        } else if live_xform {
            self.ensure_live_xform_texture(
                ui.ctx(),
                doc,
                self.transform.tx,
                self.transform.ty,
                self.transform.sx,
                self.transform.sy,
                self.transform.angle_deg,
                self.transform.flip_h,
                self.transform.flip_v,
            );
        } else if live_liquify {
            self.ensure_live_liquify_texture(ui.ctx(), doc, vis_doc_rect, vis_img.size());
        }

        // Draw Base Composite OR Live Filter Preview OR Live Move/Transform Layer View!
        if self.preview_active && !self.preview_show_original {
            if let (Some(ptex), Some(pimg)) = (&self.preview_tex, &self.preview_image) {
                let p_aspect = pimg.width as f32 / pimg.height.max(1) as f32;
                let d_aspect = doc.width as f32 / doc.height.max(1) as f32;
                let same_aspect = (p_aspect - d_aspect).abs() < 0.02;

                if same_aspect && self.preview_split {
                    if let Some(tex) = &self.texture {
                        painter.image(
                            tex.id(),
                            img_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    let split_x = img_rect.min.x + img_rect.width() * self.preview_split_pos.clamp(0.02, 0.98);
                    let right_rect = Rect::from_min_max(Pos2::new(split_x, img_rect.min.y), img_rect.max);
                    let uv_left = self.preview_split_pos.clamp(0.02, 0.98);
                    painter.image(
                        ptex.id(),
                        right_rect,
                        Rect::from_min_max(Pos2::new(uv_left, 0.0), Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    painter.line_segment(
                        [Pos2::new(split_x, img_rect.min.y), Pos2::new(split_x, img_rect.max.y)],
                        Stroke::new(2.0, Color32::from_rgb(61, 174, 233)),
                    );
                } else {
                    let prev_rect = if same_aspect {
                        img_rect
                    } else {
                        let scale = (img_rect.height() / pimg.height.max(1) as f32)
                            .min((rect.width() - 60.0) / pimg.width.max(1) as f32);
                        Rect::from_center_size(
                            rect.center() + self.pan,
                            Vec2::new(pimg.width as f32 * scale, pimg.height as f32 * scale),
                        )
                    };
                    painter.image(
                        ptex.id(),
                        prev_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            }
        } else if live_liquify && self.liquify.preview_tex.is_some() {
            // Paint crisp base texture first (covers any 1px subpixel seam), then draw the native-resolution
            // Liquify viewport texture aligned pixel-for-pixel onto `preview_doc_rect`!
            if let Some(tex) = &self.texture {
                painter.image(
                    tex.id(),
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            if let (Some(ltex), Some([px0, py0, px1, py1])) = (&self.liquify.preview_tex, self.liquify.preview_doc_rect) {
                let sub_rect = Rect::from_min_max(
                    self.doc_to_screen(rect, doc, [px0 as f32, py0 as f32]),
                    self.doc_to_screen(rect, doc, [px1 as f32, py1 as f32]),
                );
                painter.image(
                    ltex.id(),
                    sub_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        } else if (live_move || live_xform) && self.xform_preview_tex.is_some() {
            if let Some(xtex) = &self.xform_preview_tex {
                painter.image(
                    xtex.id(),
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        } else if self.scrub_proxy_active && self.scrub_proxy_tex.is_some() {
            if let Some(stex) = &self.scrub_proxy_tex {
                painter.image(
                    stex.id(),
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        } else if let Some(tex) = &self.texture {
            painter.image(
                tex.id(),
                img_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        // Liquify Freeze Mask & Optional Warped Mesh Wireframe Overlay
        if active_kind == ToolKind::Liquify {
            if self.liquify.show_freeze {
                if let Some(ref ftex) = self.liquify.freeze_tex {
                    painter.image(ftex.id(), img_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
            }
            if self.liquify.show_mesh {
                self.liquify.draw_mesh_wireframe(&painter, img_rect);
            }
        }

        // Animated Selection Marching-Ants Boundary Overlay (0% CPU per frame!)
        if doc.selection.is_some() {
            if let Some(stex) = self.select.active_contour_texture(ui.ctx()) {
                painter.image(stex.id(), img_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
        }

        // AI Remove Red Mask overlay
        let show_ai_red = active_kind == ToolKind::AiRemoveBrush && self.has_ai_remove_mask();
        if show_ai_red {
            if let Some(mtex) = &self.ai_mask_tex {
                painter.image(
                    mtex.id(),
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }

        painter.rect_stroke(
            img_rect,
            0.0,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 38)),
            egui::StrokeKind::Outside,
        );

        // Floating Canvas Action Banners (Live Preview / Free Transform / AI Remove / SAM 2.1)
        if self.preview_active {
            let banner_w = 500.0f32.min(rect.width() - 24.0);
            let banner_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.min.y + 24.0),
                Vec2::new(banner_w, 32.0),
            );
            painter.rect_filled(banner_rect, 6.0, Color32::from_rgba_unmultiplied(24, 30, 38, 238));
            painter.rect_stroke(banner_rect, 6.0, Stroke::new(1.2, Color32::from_rgb(61, 174, 233)), egui::StrokeKind::Inside);
            let mut banner_ui =
                ui.new_child(egui::UiBuilder::new().max_rect(banner_rect.shrink2(Vec2::new(10.0, 4.0))));
            banner_ui.horizontal_centered(|ui| {
                ui.label(
                    egui::RichText::new(format!("👁 Live Preview: {}", self.preview_filter_name))
                        .size(11.5)
                        .strong()
                        .color(Color32::from_rgb(100, 200, 255)),
                );
                ui.separator();
                ui.toggle_value(&mut self.preview_split, "Split");
                if ui.toggle_value(&mut self.preview_show_original, "Orig").changed() {
                    self.scope_revision = self.scope_revision.wrapping_add(1);
                }
                if self.preview_split {
                    ui.add(egui::Slider::new(&mut self.preview_split_pos, 0.05..=0.95).show_value(false));
                }
                if ui.button(egui::RichText::new("✔ Apply").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                    action = CanvasAction::ApplyPreviewFilter;
                }
                if ui.button("✕").clicked() {
                    action = CanvasAction::CancelPreviewFilter;
                }
            });
        } else if active_kind == ToolKind::FreeTransform && !self.transform.is_identity() {
            let banner_w = 480.0f32.min(rect.width() - 24.0);
            let banner_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.min.y + 24.0),
                Vec2::new(banner_w, 32.0),
            );
            painter.rect_filled(banner_rect, 6.0, Color32::from_rgba_unmultiplied(24, 32, 42, 240));
            painter.rect_stroke(banner_rect, 6.0, Stroke::new(1.2, Color32::from_rgb(61, 174, 233)), egui::StrokeKind::Inside);
            let mut banner_ui =
                ui.new_child(egui::UiBuilder::new().max_rect(banner_rect.shrink2(Vec2::new(10.0, 4.0))));
            let mut do_commit = false;
            let mut do_cancel = false;
            banner_ui.horizontal_centered(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Transform: {:.0}%×{:.0}% · {:.1}°",
                        self.transform.sx * 100.0,
                        self.transform.sy * 100.0,
                        self.transform.angle_deg
                    ))
                    .size(11.0)
                    .color(Color32::from_rgb(145, 215, 255)),
                );
                if ui.button(egui::RichText::new("✔ Apply (Enter)").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                    do_commit = true;
                }
                if ui.button("✕ Cancel").clicked() {
                    do_cancel = true;
                }
            });
            if do_commit {
                self.commit_transform(doc, history, status);
            } else if do_cancel {
                self.transform.reset();
            }
        } else if active_kind == ToolKind::Crop {
            self.crop.ensure_initialized(doc.width, doc.height);
            let banner_w = 490.0f32.min(rect.width() - 24.0);
            let banner_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.min.y + 24.0),
                Vec2::new(banner_w, 32.0),
            );
            painter.rect_filled(banner_rect, 6.0, Color32::from_rgba_unmultiplied(30, 28, 22, 240));
            painter.rect_stroke(banner_rect, 6.0, Stroke::new(1.2, Color32::from_rgb(255, 205, 95)), egui::StrokeKind::Inside);
            let mut banner_ui =
                ui.new_child(egui::UiBuilder::new().max_rect(banner_rect.shrink2(Vec2::new(10.0, 4.0))));
            let mut do_crop = false;
            let mut do_reset = false;
            banner_ui.horizontal_centered(|ui| {
                ui.label(
                    egui::RichText::new(format!("✂ Crop · {} · {}", self.crop.aspect.label(), self.crop.guide.label()))
                        .size(11.0)
                        .color(Color32::from_rgb(255, 220, 130)),
                );
                if ui.button(egui::RichText::new("✔ Apply Crop (Enter)").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                    do_crop = true;
                }
                if ui.button("Reset").clicked() {
                    do_reset = true;
                }
            });
            if do_crop {
                self.commit_crop(doc, history, status);
            } else if do_reset {
                self.crop.reset(doc.width, doc.height);
            }
        } else if active_kind == ToolKind::Liquify
            && (self.liquify.editing_layer_id.is_some()
                || self.liquify.mesh.has_warp()
                || self.liquify.mesh.has_freeze())
        {
            let is_nd_layer = self.liquify.editing_layer_id.is_some();
            let banner_w = if is_nd_layer { 510.0f32 } else { 580.0f32 }.min(rect.width() - 24.0);
            let banner_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.min.y + 24.0),
                Vec2::new(banner_w, 32.0),
            );
            painter.rect_filled(banner_rect, 6.0, Color32::from_rgba_unmultiplied(30, 24, 38, 242));
            painter.rect_stroke(
                banner_rect,
                6.0,
                Stroke::new(
                    1.2,
                    if is_nd_layer {
                        Color32::from_rgb(100, 225, 255)
                    } else {
                        Color32::from_rgb(255, 130, 215)
                    },
                ),
                egui::StrokeKind::Inside,
            );
            let mut banner_ui =
                ui.new_child(egui::UiBuilder::new().max_rect(banner_rect.shrink2(Vec2::new(10.0, 4.0))));
            let mut do_commit_filter = false;
            let mut do_commit_bake = false;
            let mut do_reset = false;
            banner_ui.horizontal_centered(|ui| {
                if is_nd_layer {
                    ui.label(
                        egui::RichText::new(format!("🌀 Non-Destructive Liquify Layer · {}", self.liquify.mode.label()))
                            .size(11.0)
                            .strong()
                            .color(Color32::from_rgb(125, 228, 255)),
                    );
                    if ui.button("✕ Reset Mesh").clicked() {
                        do_reset = true;
                    }
                } else {
                    ui.label(
                        egui::RichText::new(format!("🌊 Liquify: {}", self.liquify.mode.label()))
                            .size(11.0)
                            .color(Color32::from_rgb(255, 170, 230)),
                    );
                    if ui
                        .button(
                            egui::RichText::new("✨ Save as Filter Layer")
                                .strong()
                                .color(Color32::from_rgb(125, 240, 165)),
                        )
                        .on_hover_text("Save warp as a Non-Destructive Liquify Filter Layer (re-editable, maskable & toggleable anytime!)")
                        .clicked()
                    {
                        do_commit_filter = true;
                    }
                    if ui
                        .button("✔ Bake (Enter)")
                        .on_hover_text("Apply warp permanently into the active Paint Layer")
                        .clicked()
                    {
                        do_commit_bake = true;
                    }
                    if ui.button("✕ Reset").clicked() {
                        do_reset = true;
                    }
                }
            });
            if do_commit_filter {
                self.commit_liquify_as_filter_layer(doc, history, status);
            } else if do_commit_bake {
                self.commit_liquify(doc, history, status);
            } else if do_reset {
                if let Some(lid) = self.liquify.editing_layer_id {
                    let snap = doc.clone();
                    if let Some(l) = doc.layers.iter_mut().find(|l| l.id == lid) {
                        if let kroma_core::LayerKind::Adjustment(kroma_core::AdjustmentSpec::Liquify {
                            ref mut disp,
                            ..
                        }) = l.kind
                        {
                            disp.fill([0.0, 0.0]);
                            history.push("Reset Liquify Filter Layer", &snap);
                            doc.bump_revision();
                            self.liquify.mesh.reset();
                            self.liquify.editing_layer_rev = doc.revision;
                            self.dirty_composite = true;
                            self.did_modify_doc = true;
                            *status = "Reset Non-Destructive Liquify Filter Layer mesh.".into();
                        }
                    }
                } else {
                    self.liquify.reset();
                }
            }
        } else if show_ai_red {
            let banner_w = 430.0f32.min(rect.width() - 24.0);
            let banner_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.min.y + 24.0),
                Vec2::new(banner_w, 32.0),
            );
            painter.rect_filled(banner_rect, 6.0, Color32::from_rgba_unmultiplied(36, 22, 26, 238));
            painter.rect_stroke(banner_rect, 6.0, Stroke::new(1.2, Color32::from_rgb(245, 95, 110)), egui::StrokeKind::Inside);
            let mut banner_ui =
                ui.new_child(egui::UiBuilder::new().max_rect(banner_rect.shrink2(Vec2::new(10.0, 4.0))));
            banner_ui.horizontal_centered(|ui| {
                ui.label(egui::RichText::new("AI Remove Mask (Alt+Drag erases)").size(11.0).color(Color32::from_rgb(255, 165, 175)));
                if ui.button(egui::RichText::new("✨ Run Big-LaMa").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                    action = CanvasAction::RunAiLamaRemove;
                }
                if ui.button("✕ Clear").clicked() {
                    self.clear_ai_remove_mask();
                }
            });
        } else if active_kind == ToolKind::AiSamClick && !self.sam_points.is_empty() {
            let banner_w = 390.0f32.min(rect.width() - 24.0);
            let banner_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.min.y + 24.0),
                Vec2::new(banner_w, 32.0),
            );
            painter.rect_filled(banner_rect, 6.0, Color32::from_rgba_unmultiplied(22, 34, 28, 238));
            painter.rect_stroke(banner_rect, 6.0, Stroke::new(1.2, Color32::from_rgb(95, 235, 145)), egui::StrokeKind::Inside);
            let mut banner_ui =
                ui.new_child(egui::UiBuilder::new().max_rect(banner_rect.shrink2(Vec2::new(10.0, 4.0))));
            banner_ui.horizontal_centered(|ui| {
                ui.label(egui::RichText::new(format!("SAM 2.1: {} pt(s)", self.sam_points.len())).size(11.0).color(Color32::from_rgb(145, 245, 180)));
                if ui.button(egui::RichText::new("✨ Create Mask").strong().color(Color32::from_rgb(125, 240, 165))).clicked() {
                    action = CanvasAction::RunAiSamMask;
                }
                if ui.button("✕ Clear").clicked() {
                    self.sam_points.clear();
                }
            });
        }

        // Gather input
        let input = ui.ctx().input(|i| {
            (
                i.modifiers,
                i.key_down(egui::Key::Space),
                i.smooth_scroll_delta.y,
                i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()),
                i.pointer.primary_down(),
                i.pointer.middle_down(),
                i.pointer.delta(),
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.pointer.secondary_pressed(),
                i.key_pressed(egui::Key::Num1),
                i.key_pressed(egui::Key::Num2),
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
            )
        });
        let (
            mods,
            space_down,
            scroll_y,
            hover_pos,
            primary_down,
            middle_down,
            delta,
            primary_pressed,
            primary_released,
            secondary_pressed,
            key_1,
            key_2,
            key_esc,
            key_enter,
            k_left,
            k_right,
            k_up,
            k_down,
        ) = input;

        if key_esc {
            self.patch_phase = PatchPhase::Idle;
            self.patch_polygon.clear();
            self.transform.reset();
            self.liquify.reset();
            self.crop.reset(doc.width, doc.height);
            self.select.dragging = false;
            self.select.lasso_pts.clear();
            self.gradient.dragging = false;
            self.wb_pick_layer_id = None;
            self.cc_pick_layer_id = None;
            self.cc_drag_handle = None;
            wheel.center = None;
        }
        if key_enter {
            if self.cc_pick_layer_id.is_some() {
                self.cc_request_solve = true;
            } else if active_kind == ToolKind::FreeTransform && !self.transform.is_identity() {
                self.commit_transform(doc, history, status);
            } else if active_kind == ToolKind::Crop {
                self.commit_crop(doc, history, status);
            } else if active_kind == ToolKind::Liquify && self.liquify.mesh.has_warp() {
                self.commit_liquify(doc, history, status);
            }
        }

        // Arrow-key nudging for Move Layer tool!
        if active_kind == ToolKind::MoveLayer && !ui.ctx().egui_wants_keyboard_input() {
            let step = if mods.shift { 10 } else { 1 };
            let dx = if k_right { step } else if k_left { -step } else { 0 };
            let dy = if k_down { step } else if k_up { -step } else { 0 };
            if dx != 0 || dy != 0 {
                history.push("Nudge Layer", doc);
                mod_transform::apply_layer_move(doc, dx, dy);
                self.dirty_composite = true;
                self.did_modify_doc = true;
                self.select.contour_dirty = true;
                *status = format!("Nudged by ({dx}, {dy}) px.");
            }
        }

        if resp.hovered() && !ui.ctx().egui_wants_keyboard_input() {
            if key_1 {
                self.zoom_100(rect, doc);
            } else if key_2 {
                self.fit_to_rect(rect, doc);
            }
        }

        // Instant Right-Click Krita Pop-up Wheel on the canvas (never hijacks right-clicks on Rulers!)
        let hover_on_ruler = self.show_rulers
            && hover_pos.is_some_and(|p| top_ruler.contains(p) || left_ruler.contains(p) || corner_rect.contains(p));
        if resp.hovered() && secondary_pressed && !hover_on_ruler {
            self.guide_menu = None;
            if wheel.center.is_some() {
                wheel.center = None;
                wheel.pointer_entered = false;
            } else if let Some(hp) = hover_pos {
                wheel.center = Some(hp);
                wheel.pointer_entered = false;
            }
        }

        // Mouse Wheel Zoom
        if resp.hovered() && scroll_y.abs() > 0.1 && wheel.center.is_none() {
            if let Some(hp) = hover_pos {
                let before_doc = self.screen_to_doc(rect, doc, hp);
                let factor = (1.0 + scroll_y * 0.0022).clamp(0.75, 1.35);
                self.zoom_around(rect, doc, hp, before_doc, factor);
            }
        }

        // Krita Tablet/Mouse Pan & Zoom
        let ctrl_middle_zoom = mods.ctrl && middle_down && (resp.hovered() || resp.dragged());
        let ctrl_space_zoom = mods.ctrl && space_down && primary_down && (resp.hovered() || resp.dragged());
        if (ctrl_middle_zoom || ctrl_space_zoom) && wheel.center.is_none() {
            if let Some(hp) = hover_pos {
                let drag_amt = (-delta.y + delta.x * 0.35) * 0.008;
                if drag_amt.abs() > 1e-4 {
                    let before_doc = self.screen_to_doc(rect, doc, hp);
                    let factor = (1.0 + drag_amt).clamp(0.80, 1.25);
                    self.zoom_around(rect, doc, hp, before_doc, factor);
                }
            }
        }

        let panning = !mods.ctrl
            && (middle_down || (space_down && primary_down))
            && (resp.hovered() || resp.dragged());
        if panning {
            self.pan += delta;
        }

        // Ctrl + Left-Drag Zoom vs Ctrl + Left-Click Clone/Heal source
        if !panning && !ctrl_middle_zoom && !ctrl_space_zoom && wheel.center.is_none() {
            if resp.hovered() && primary_pressed && mods.ctrl && !mods.shift {
                if let Some(hp) = hover_pos {
                    self.ctrl_gesture_active = true;
                    self.ctrl_gesture_start_pos = hp;
                    self.ctrl_gesture_zoomed = false;
                    self.ctrl_zoom_anchor_screen = hp;
                    self.ctrl_zoom_anchor_doc = self.screen_to_doc(rect, doc, hp);
                }
            }
            if self.ctrl_gesture_active {
                if primary_down {
                    if let Some(hp) = hover_pos {
                        let moved = (hp - self.ctrl_gesture_start_pos).length();
                        if moved > 5.0 || self.ctrl_gesture_zoomed {
                            self.ctrl_gesture_zoomed = true;
                            let drag_amt = (-delta.y + delta.x * 0.35) * 0.008;
                            if drag_amt.abs() > 1e-4 {
                                let factor = (1.0 + drag_amt).clamp(0.80, 1.25);
                                self.zoom_around(
                                    rect,
                                    doc,
                                    self.ctrl_zoom_anchor_screen,
                                    self.ctrl_zoom_anchor_doc,
                                    factor,
                                );
                            }
                        }
                    }
                } else {
                    if !self.ctrl_gesture_zoomed {
                        let dp = self.ctrl_zoom_anchor_doc;
                        if matches!(active_kind, ToolKind::CloneStamp | ToolKind::HealingBrush) {
                            self.clone_source = Some(dp);
                            self.clone_offset = None;
                            *status = format!(
                                "Clone/Heal source set at ({:.0}, {:.0}) via Ctrl+Click!",
                                dp[0], dp[1]
                            );
                        } else if let Some(col) = self.sample_composite_rgba(dp) {
                            brush.color = col;
                            self.picked_color = Some(col);
                            *status = format!(
                                "Picked color #{:02X}{:02X}{:02X} (R:{} G:{} B:{}) via Ctrl+Click!",
                                col[0], col[1], col[2], col[0], col[1], col[2]
                            );
                        }
                    }
                    self.ctrl_gesture_active = false;
                }
            }
        }

        // Shift + Left-Drag Brush Resize (only when not on Transform tools)
        if !panning
            && !self.ctrl_gesture_active
            && !matches!(active_kind, ToolKind::MoveLayer | ToolKind::FreeTransform)
            && wheel.center.is_none()
        {
            if resp.hovered() && primary_pressed && mods.shift && !mods.ctrl && !mods.alt {
                if let Some(hp) = hover_pos {
                    self.resizing_brush = true;
                    self.resize_start_x = hp.x;
                    self.resize_start_r = brush.radius;
                }
            }
            if self.resizing_brush {
                if primary_down {
                    if let Some(hp) = hover_pos {
                        let dx = hp.x - self.resize_start_x;
                        // Smooth perceptual Krita-style scaling: pixel-precise on tiny brushes,
                        // effortlessly scales all the way up to 2500 px in a single wrist drag!
                        let exp_r = self.resize_start_r * 2.0f32.powf(dx / 135.0);
                        let lin_r = self.resize_start_r + dx * 0.45;
                        let target = if dx >= 0.0 { exp_r.max(lin_r) } else { exp_r.min(lin_r) };
                        brush.radius = target.clamp(2.0, 2500.0);
                    }
                } else {
                    self.resizing_brush = false;
                }
            }
        }

        // Precision Ruler & Guide Drag Handling (runs cleanly BEFORE canvas tools so zero conflicts!)
        let hover_in_canvas = hover_pos.is_some_and(|p| rect.contains(p));
        let mut hovered_guide: Option<GuideDrag> = None;
        let del_key_pressed = !ui.ctx().egui_wants_keyboard_input()
            && ui.ctx().input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace));
        if let Some(hp) = hover_pos {
            if self.show_rulers && corner_rect.contains(hp) && primary_pressed {
                self.show_guides = !self.show_guides;
                *status = if self.show_guides {
                    "Precision Guides shown (drag from rulers to add guides).".into()
                } else {
                    "Precision Guides hidden (Ctrl+; to show).".into()
                };
            }
            if self.show_guides && !self.lock_guides && self.guide_drag == GuideDrag::None {
                // Check ruler handle tabs first (generous 12px hitbox, works with ANY tool including brushes!)
                if self.show_rulers && top_ruler.contains(hp) {
                    for (i, &gx) in doc.guides_v.iter().enumerate() {
                        let sx = self.doc_to_screen(rect, doc, [gx, 0.0]).x;
                        if (hp.x - sx).abs() <= 12.0 {
                            hovered_guide = Some(GuideDrag::Vertical(i));
                            break;
                        }
                    }
                } else if self.show_rulers && left_ruler.contains(hp) {
                    for (i, &gy) in doc.guides_h.iter().enumerate() {
                        let sy = self.doc_to_screen(rect, doc, [0.0, gy]).y;
                        if (hp.y - sy).abs() <= 12.0 {
                            hovered_guide = Some(GuideDrag::Horizontal(i));
                            break;
                        }
                    }
                } else if hover_in_canvas
                    && (mods.alt
                        || matches!(
                            active_kind,
                            ToolKind::MoveLayer
                                | ToolKind::FreeTransform
                                | ToolKind::Crop
                                | ToolKind::Select
                                | ToolKind::Gradient
                        ))
                {
                    for (i, &gy) in doc.guides_h.iter().enumerate() {
                        let sy = self.doc_to_screen(rect, doc, [0.0, gy]).y;
                        if (hp.y - sy).abs() <= 6.0 {
                            hovered_guide = Some(GuideDrag::Horizontal(i));
                            break;
                        }
                    }
                    if hovered_guide.is_none() {
                        for (i, &gx) in doc.guides_v.iter().enumerate() {
                            let sx = self.doc_to_screen(rect, doc, [gx, 0.0]).x;
                            if (hp.x - sx).abs() <= 6.0 {
                                hovered_guide = Some(GuideDrag::Vertical(i));
                                break;
                            }
                        }
                    }
                }
            }

            // Right-Click on any Ruler or Ruler Corner opens a clean Guides Context Menu (easy delete/clear!)
            if secondary_pressed && hover_on_ruler {
                wheel.center = None;
                self.guide_menu = Some((hp, hovered_guide));
            }

            // Double-click a hovered guide handle (or press Delete/Backspace on it) -> instant removal!
            let quick_delete_target = if self.guide_drag != GuideDrag::None && del_key_pressed {
                Some(self.guide_drag)
            } else if hovered_guide.is_some() && (resp.double_clicked() || del_key_pressed) {
                hovered_guide
            } else {
                None
            };
            if let Some(target) = quick_delete_target {
                match target {
                    GuideDrag::Horizontal(idx) if idx < doc.guides_h.len() => {
                        doc.guides_h.remove(idx);
                        self.did_modify_doc = true;
                        *status = "Removed horizontal guide.".into();
                    }
                    GuideDrag::Vertical(idx) if idx < doc.guides_v.len() => {
                        doc.guides_v.remove(idx);
                        self.did_modify_doc = true;
                        *status = "Removed vertical guide.".into();
                    }
                    _ => {}
                }
                self.guide_drag = GuideDrag::None;
                self.guide_drag_is_new = false;
                hovered_guide = None;
            }

            // Start creating a guide from the ruler OR grabbing an existing guide!
            if primary_pressed && !mods.ctrl && wheel.center.is_none() && self.guide_drag == GuideDrag::None && self.guide_menu.is_none() {
                if let Some(hg) = hovered_guide {
                    self.guide_drag = hg;
                    self.guide_drag_is_new = false;
                    self.guide_drag_start = hp;
                } else if self.show_rulers && !self.lock_guides && top_ruler.contains(hp) {
                    let dp = self.screen_to_doc(rect, doc, hp);
                    doc.guides_h.push(dp[1].clamp(0.0, doc.height as f32));
                    self.show_guides = true;
                    self.guide_drag = GuideDrag::Horizontal(doc.guides_h.len() - 1);
                    self.guide_drag_is_new = true;
                    self.guide_drag_start = hp;
                } else if self.show_rulers && !self.lock_guides && left_ruler.contains(hp) {
                    let dp = self.screen_to_doc(rect, doc, hp);
                    doc.guides_v.push(dp[0].clamp(0.0, doc.width as f32));
                    self.show_guides = true;
                    self.guide_drag = GuideDrag::Vertical(doc.guides_v.len() - 1);
                    self.guide_drag_is_new = true;
                    self.guide_drag_start = hp;
                }
            }
        }

        // Active Guide Drag Update / Release (drag back onto ruler, outside canvas, or click without dragging -> cleanly deleted!)
        if self.guide_drag != GuideDrag::None {
            if primary_down {
                if let Some(hp) = hover_pos {
                    let dp = self.screen_to_doc(rect, doc, hp);
                    match self.guide_drag {
                        GuideDrag::Horizontal(idx) => {
                            if let Some(gy) = doc.guides_h.get_mut(idx) {
                                let mut v = dp[1];
                                if mods.shift {
                                    v = snap_guide_shift(v, doc.height as f32);
                                }
                                *gy = v;
                            }
                        }
                        GuideDrag::Vertical(idx) => {
                            if let Some(gx) = doc.guides_v.get_mut(idx) {
                                let mut v = dp[0];
                                if mods.shift {
                                    v = snap_guide_shift(v, doc.width as f32);
                                }
                                *gx = v;
                            }
                        }
                        GuideDrag::None => {}
                    }
                }
            } else {
                let on_ruler = hover_pos.is_some_and(|p| self.show_rulers && (top_ruler.contains(p) || left_ruler.contains(p) || corner_rect.contains(p)));
                let outside_canvas = hover_pos.is_none_or(|p| !rect.contains(p));
                let accidental_click = self.guide_drag_is_new
                    && hover_pos.is_none_or(|p| (p - self.guide_drag_start).length() < 8.0);
                match self.guide_drag {
                    GuideDrag::Horizontal(idx) => {
                        if let Some(&gy) = doc.guides_h.get(idx) {
                            if accidental_click || on_ruler || outside_canvas || gy < -4.0 || gy > doc.height as f32 + 4.0 {
                                doc.guides_h.remove(idx);
                                if !accidental_click {
                                    *status = "Removed horizontal guide.".into();
                                    self.did_modify_doc = true;
                                }
                            } else {
                                doc.guides_h[idx] = gy.clamp(0.0, doc.height as f32);
                                *status = format!(
                                    "Horizontal guide placed at Y = {:.0} px ({:.1}%) — drag back to ruler or double-click handle to remove.",
                                    doc.guides_h[idx],
                                    doc.guides_h[idx] / doc.height.max(1) as f32 * 100.0
                                );
                                self.did_modify_doc = true;
                            }
                        }
                    }
                    GuideDrag::Vertical(idx) => {
                        if let Some(&gx) = doc.guides_v.get(idx) {
                            if accidental_click || on_ruler || outside_canvas || gx < -4.0 || gx > doc.width as f32 + 4.0 {
                                doc.guides_v.remove(idx);
                                if !accidental_click {
                                    *status = "Removed vertical guide.".into();
                                    self.did_modify_doc = true;
                                }
                            } else {
                                doc.guides_v[idx] = gx.clamp(0.0, doc.width as f32);
                                *status = format!(
                                    "Vertical guide placed at X = {:.0} px ({:.1}%) — drag back to ruler or double-click handle to remove.",
                                    doc.guides_v[idx],
                                    doc.guides_v[idx] / doc.width.max(1) as f32 * 100.0
                                );
                                self.did_modify_doc = true;
                            }
                        }
                    }
                    GuideDrag::None => {}
                }
                self.guide_drag = GuideDrag::None;
                self.guide_drag_is_new = false;
            }
        }

        // Cursor icon feedback when hovering/dragging precision guides
        match if self.guide_drag != GuideDrag::None { Some(self.guide_drag) } else { hovered_guide } {
            Some(GuideDrag::Horizontal(_)) => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical),
            Some(GuideDrag::Vertical(_)) => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal),
            _ => {}
        }

        // One-Click White Balance Neutral Gray / White Card Eyedropper Mode!
        let mut wb_picking_consumed = false;
        if let Some(wb_lid) = self.wb_pick_layer_id {
            if hover_in_canvas {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            if hover_in_canvas && primary_pressed && !mods.ctrl && !panning && wheel.center.is_none() {
                wb_picking_consumed = true;
                if let Some(hp) = hover_pos {
                    let dp = self.screen_to_doc(rect, doc, hp);
                    let cx = dp[0].round().clamp(0.0, doc.width.saturating_sub(1) as f32) as u32;
                    let cy = dp[1].round().clamp(0.0, doc.height.saturating_sub(1) as f32) as u32;
                    if let Some(avg_rgb) = doc.sample_patch_rgb_below_layer(wb_lid, cx, cy, 2) {
                        let (new_temp, new_tint) = kroma_core::solve_white_balance_from_rgb(avg_rgb);
                        if let Some(layer_idx) = doc.layers.iter().position(|l| l.id == wb_lid) {
                            history.push("White Balance Neutral Pick", doc);
                            if let LayerKind::Adjustment(AdjustmentSpec::WhiteBalance {
                                ref mut temperature,
                                ref mut tint,
                                ..
                            }) = doc.layers[layer_idx].kind
                            {
                                *temperature = new_temp;
                                *tint = new_tint;
                                doc.bump_revision();
                                self.dirty_composite = true;
                                self.did_modify_doc = true;
                                let k = kroma_core::white_balance_kelvin(new_temp).round() as i32;
                                *status = format!(
                                    "White Balance neutralized at ({cx}, {cy}) → Temp {new_temp:+.1} (≈ {k} K), Tint {new_tint:+.1}!"
                                );
                            }
                        }
                    }
                }
                self.wb_pick_layer_id = None;
            }
        }

        // Interactive 24-Patch ColorChecker 4-Corner Perspective Grid Placement & Calibration Solver!
        let mut cc_consumed = false;
        if let Some(cc_lid) = self.cc_pick_layer_id {
            // Initialize a clean 6:4 aspect quad in the center of the visible canvas if not yet placed
            let mut corners = *self.cc_corners.get_or_insert_with(|| {
                let w = doc.width as f32;
                let h = doc.height as f32;
                let qw = (w * 0.36).min(h * 0.54).max(40.0);
                let qh = qw * (3.0 / 5.0);
                let cx = w * 0.5;
                let cy = h * 0.5;
                [
                    [cx - qw * 0.5, cy - qh * 0.5], // 0: TL (Dark Skin)
                    [cx + qw * 0.5, cy - qh * 0.5], // 1: TR (Cyan-Green)
                    [cx + qw * 0.5, cy + qh * 0.5], // 2: BR (Black)
                    [cx - qw * 0.5, cy + qh * 0.5], // 3: BL (White)
                ]
            });

            // Hit-test corner handles (0..4) or inside quad body (4)
            let screen_corners: [Pos2; 4] = [
                self.doc_to_screen(rect, doc, corners[0]),
                self.doc_to_screen(rect, doc, corners[1]),
                self.doc_to_screen(rect, doc, corners[2]),
                self.doc_to_screen(rect, doc, corners[3]),
            ];
            let mut hover_handle: Option<usize> = None;
            if let Some(hp) = hover_pos {
                if hover_in_canvas {
                    for (ci, &sp) in screen_corners.iter().enumerate() {
                        if (hp - sp).length() <= 14.0 {
                            hover_handle = Some(ci);
                            break;
                        }
                    }
                    if hover_handle.is_none() && point_in_quad(hp, &screen_corners) {
                        hover_handle = Some(4);
                    }
                }
            }
            if hover_handle.is_some() || self.cc_drag_handle.is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }

            if !panning && !mods.ctrl && wheel.center.is_none() {
                if hover_in_canvas && primary_pressed {
                    if let Some(h) = hover_handle {
                        self.cc_drag_handle = Some(h);
                        if let Some(hp) = hover_pos {
                            self.cc_drag_last_doc = self.screen_to_doc(rect, doc, hp);
                        }
                        cc_consumed = true;
                    }
                }
                if let Some(h) = self.cc_drag_handle {
                    cc_consumed = true;
                    if primary_down {
                        if let Some(hp) = hover_pos {
                            let cur = self.screen_to_doc(rect, doc, hp);
                            let dx = cur[0] - self.cc_drag_last_doc[0];
                            let dy = cur[1] - self.cc_drag_last_doc[1];
                            self.cc_drag_last_doc = cur;
                            if h < 4 {
                                corners[h][0] = cur[0].clamp(0.0, doc.width as f32);
                                corners[h][1] = cur[1].clamp(0.0, doc.height as f32);
                            } else {
                                for c in corners.iter_mut() {
                                    c[0] = (c[0] + dx).clamp(0.0, doc.width as f32);
                                    c[1] = (c[1] + dy).clamp(0.0, doc.height as f32);
                                }
                            }
                            self.cc_corners = Some(corners);
                        }
                    } else {
                        self.cc_drag_handle = None;
                    }
                }
            }

            // Solve 24-patch calibration when user clicks "Calibrate 24 Patches" or presses Enter!
            if self.cc_request_solve {
                self.cc_request_solve = false;
                let quad = corners;
                let centers = kroma_core::project_colorchecker_24_centers(quad);
                // Clean inner sample radius ≈ 16% of average horizontal/vertical patch pitch
                let top_len = ((quad[1][0] - quad[0][0]).hypot(quad[1][1] - quad[0][1])) / 5.0;
                let left_len = ((quad[3][0] - quad[0][0]).hypot(quad[3][1] - quad[0][1])) / 3.0;
                let sample_r = (top_len.min(left_len) * 0.16).round().clamp(1.0, 18.0) as u32;

                if let Some(layer_idx) = doc.layers.iter().position(|l| l.id == cc_lid) {
                    if let LayerKind::Adjustment(AdjustmentSpec::ColorCalibration {
                        chart,
                        preserve_luma,
                        ..
                    }) = doc.layers[layer_idx].kind
                    {
                        let mut sampled = [[0.5f32; 3]; 24];
                        let mut ok_count = 0usize;
                        for (i, &pt) in centers.iter().enumerate() {
                            let cx = pt[0].round().clamp(0.0, doc.width.saturating_sub(1) as f32) as u32;
                            let cy = pt[1].round().clamp(0.0, doc.height.saturating_sub(1) as f32) as u32;
                            if let Some(rgb) = doc.sample_patch_rgb_below_layer(cc_lid, cx, cy, sample_r) {
                                sampled[i] = rgb;
                                ok_count += 1;
                            }
                        }
                        if ok_count == 24 {
                            let res = kroma_core::calibrate_colorchecker(chart, &sampled, preserve_luma);
                            history.push("ColorChecker 24-Patch Calibration", doc);
                            if let LayerKind::Adjustment(AdjustmentSpec::ColorCalibration {
                                ref mut ccm,
                                ref mut delta_e_before,
                                ref mut delta_e_after,
                                ..
                            }) = doc.layers[layer_idx].kind
                            {
                                *ccm = res.ccm;
                                *delta_e_before = res.delta_e_before;
                                *delta_e_after = res.delta_e_after;
                            }
                            doc.bump_revision();
                            self.dirty_composite = true;
                            self.did_modify_doc = true;
                            self.cc_solved_patches = Some((res.measured_srgb, res.calibrated_srgb));
                            self.cc_pick_layer_id = None;
                            self.cc_drag_handle = None;
                            *status = format!(
                                "ColorChecker calibrated ({})! Mean ΔE {:.1} → {:.1} (Max {:.1}).",
                                chart.short_label(),
                                res.delta_e_before,
                                res.delta_e_after,
                                res.max_delta_e_after
                            );
                        }
                    }
                }
            }
        } else {
            self.cc_request_solve = false;
            self.cc_drag_handle = None;
        }

        let interact_allowed = !self.preview_active
            && !panning
            && !ctrl_middle_zoom
            && !ctrl_space_zoom
            && !self.ctrl_gesture_active
            && !self.resizing_brush
            && self.guide_drag == GuideDrag::None
            && self.wb_pick_layer_id.is_none()
            && !wb_picking_consumed
            && self.cc_pick_layer_id.is_none()
            && !cc_consumed
            && (hover_in_canvas || self.painting || self.move_dragging || self.crop.drag != CropDrag::None || self.select.dragging || self.gradient.dragging || self.liquify.dragging || self.transform.drag != TransformDrag::None)
            && wheel.center.is_none();

        if interact_allowed {
            match active_kind {
                ToolKind::MoveLayer => {
                    if resp.hovered() && primary_pressed && !mods.ctrl {
                        if let Some(hp) = hover_pos {
                            self.move_dragging = true;
                            self.move_start_doc = self.screen_to_doc(rect, doc, hp);
                            self.move_delta = [0.0, 0.0];
                        }
                    }
                    if self.move_dragging && primary_down {
                        if let Some(hp) = hover_pos {
                            let cur = self.screen_to_doc(rect, doc, hp);
                            let mut dx = cur[0] - self.move_start_doc[0];
                            let mut dy = cur[1] - self.move_start_doc[1];
                            if self.snap_to_guides && self.show_guides && (!doc.guides_v.is_empty() || !doc.guides_h.is_empty()) {
                                let tol = 8.0 / self.zoom.max(0.05);
                                let [bx0, by0, bx1, by1] = self.transform_base_bounds(doc);
                                let bcx = (bx0 + bx1) * 0.5;
                                let bcy = (by0 + by1) * 0.5;
                                // Snap left, center, or right edge to nearest vertical guide!
                                for edge_x in [bx0 + dx, bcx + dx, bx1 + dx] {
                                    let sx = doc.snap_x_to_guides(edge_x, tol);
                                    if (sx - edge_x).abs() > 1e-4 {
                                        dx += sx - edge_x;
                                        break;
                                    }
                                }
                                for edge_y in [by0 + dy, bcy + dy, by1 + dy] {
                                    let sy = doc.snap_y_to_guides(edge_y, tol);
                                    if (sy - edge_y).abs() > 1e-4 {
                                        dy += sy - edge_y;
                                        break;
                                    }
                                }
                            }
                            self.move_delta = [dx, dy];
                        }
                    } else if self.move_dragging && !primary_down {
                        let dx = self.move_delta[0].round() as i32;
                        let dy = self.move_delta[1].round() as i32;
                        if dx != 0 || dy != 0 {
                            history.push("Move Layer", doc);
                            mod_transform::apply_layer_move(doc, dx, dy);
                            self.dirty_composite = true;
                            self.did_modify_doc = true;
                            self.select.contour_dirty = true;
                            *status = if doc.selection.is_some() {
                                format!("Moved selected pixels by ({dx}, {dy}) px.")
                            } else {
                                format!("Moved active layer by ({dx}, {dy}) px.")
                            };
                        }
                        self.move_dragging = false;
                        self.move_delta = [0.0, 0.0];
                    }
                }
                ToolKind::FreeTransform => {
                    let corners_doc = self.transform_corners_doc(doc);
                    let corners_scr: [Pos2; 4] = corners_doc.map(|p| self.doc_to_screen(rect, doc, [p.x, p.y]));
                    let top_mid = Pos2::new((corners_scr[0].x + corners_scr[1].x) * 0.5, (corners_scr[0].y + corners_scr[1].y) * 0.5);
                    let rad = self.transform.angle_deg.to_radians();
                    let rot_knob = top_mid + Vec2::new(rad.sin(), -rad.cos()) * 26.0;

                    if resp.hovered() && primary_pressed && !mods.ctrl {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            let mut picked = TransformDrag::Move;
                            if (hp - rot_knob).length() <= 13.0 {
                                picked = TransformDrag::Rotate;
                            } else {
                                for (ci, &cp) in corners_scr.iter().enumerate() {
                                    if (hp - cp).length() <= 13.0 {
                                        picked = TransformDrag::ScaleCorner(ci);
                                        break;
                                    }
                                }
                            }
                            self.transform.drag = picked;
                            self.transform.drag_start_doc = dp;
                            self.transform.start_tx = self.transform.tx;
                            self.transform.start_ty = self.transform.ty;
                            self.transform.start_sx = self.transform.sx;
                            self.transform.start_sy = self.transform.sy;
                            self.transform.start_angle = self.transform.angle_deg;
                        }
                    }
                    if self.transform.drag != TransformDrag::None && primary_down {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            let [bx0, by0, bx1, by1] = self.transform_base_bounds(doc);
                            let cx = (bx0 + bx1) * 0.5 + self.transform.start_tx;
                            let cy = (by0 + by1) * 0.5 + self.transform.start_ty;
                            match self.transform.drag {
                                TransformDrag::Move => {
                                    self.transform.tx = self.transform.start_tx + (dp[0] - self.transform.drag_start_doc[0]);
                                    self.transform.ty = self.transform.start_ty + (dp[1] - self.transform.drag_start_doc[1]);
                                }
                                TransformDrag::ScaleCorner(_) => {
                                    let d0x = (self.transform.drag_start_doc[0] - cx).abs().max(8.0);
                                    let d0y = (self.transform.drag_start_doc[1] - cy).abs().max(8.0);
                                    let d1x = (dp[0] - cx).abs().max(4.0);
                                    let d1y = (dp[1] - cy).abs().max(4.0);
                                    let mut nsx = (self.transform.start_sx * (d1x / d0x)).clamp(0.05, 6.0);
                                    let mut nsy = (self.transform.start_sy * (d1y / d0y)).clamp(0.05, 6.0);
                                    if mods.shift {
                                        let avg = (nsx / self.transform.start_sx + nsy / self.transform.start_sy) * 0.5;
                                        nsx = (self.transform.start_sx * avg).clamp(0.05, 6.0);
                                        nsy = (self.transform.start_sy * avg).clamp(0.05, 6.0);
                                    }
                                    self.transform.sx = nsx;
                                    self.transform.sy = nsy;
                                }
                                TransformDrag::Rotate => {
                                    let a0 = (self.transform.drag_start_doc[1] - cy).atan2(self.transform.drag_start_doc[0] - cx);
                                    let a1 = (dp[1] - cy).atan2(dp[0] - cx);
                                    let mut deg = self.transform.start_angle + (a1 - a0).to_degrees();
                                    if mods.shift {
                                        deg = (deg / 15.0).round() * 15.0; // Snap 15° with Shift!
                                    }
                                    self.transform.angle_deg = deg;
                                }
                                TransformDrag::None => {}
                            }
                        }
                    } else if self.transform.drag != TransformDrag::None && !primary_down {
                        self.transform.drag = TransformDrag::None;
                    }
                }
                ToolKind::Crop => {
                    let cr = self.crop.ensure_initialized(doc.width, doc.height);
                    let tl = self.doc_to_screen(rect, doc, [cr[0], cr[1]]);
                    let tr = self.doc_to_screen(rect, doc, [cr[2], cr[1]]);
                    let br = self.doc_to_screen(rect, doc, [cr[2], cr[3]]);
                    let bl = self.doc_to_screen(rect, doc, [cr[0], cr[3]]);
                    let crop_scr = Rect::from_min_max(tl, br);

                    if resp.hovered() && primary_pressed && !mods.ctrl {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            let hit_r = 16.0;
                            let picked = if (hp - tl).length() <= hit_r {
                                CropDrag::TL
                            } else if (hp - tr).length() <= hit_r {
                                CropDrag::TR
                            } else if (hp - br).length() <= hit_r {
                                CropDrag::BR
                            } else if (hp - bl).length() <= hit_r {
                                CropDrag::BL
                            } else if (hp.y - crop_scr.min.y).abs() <= 12.0 && hp.x >= crop_scr.min.x && hp.x <= crop_scr.max.x {
                                CropDrag::Top
                            } else if (hp.y - crop_scr.max.y).abs() <= 12.0 && hp.x >= crop_scr.min.x && hp.x <= crop_scr.max.x {
                                CropDrag::Bottom
                            } else if (hp.x - crop_scr.min.x).abs() <= 12.0 && hp.y >= crop_scr.min.y && hp.y <= crop_scr.max.y {
                                CropDrag::Left
                            } else if (hp.x - crop_scr.max.x).abs() <= 12.0 && hp.y >= crop_scr.min.y && hp.y <= crop_scr.max.y {
                                CropDrag::Right
                            } else if crop_scr.contains(hp) {
                                CropDrag::Move
                            } else {
                                // Starting a brand-new crop box by dragging anywhere on the photo!
                                let x = dp[0].clamp(0.0, doc.width as f32);
                                let y = dp[1].clamp(0.0, doc.height as f32);
                                self.crop.rect = Some([x, y, (x + 16.0).min(doc.width as f32), (y + 16.0).min(doc.height as f32)]);
                                CropDrag::BR
                            };
                            self.crop.drag = picked;
                            self.crop.drag_start_doc = dp;
                            self.crop.start_rect = self.crop.rect.unwrap_or(cr);
                        }
                    }
                    if self.crop.drag != CropDrag::None && primary_down {
                        if let Some(hp) = hover_pos {
                            let mut dp = self.screen_to_doc(rect, doc, hp);
                            if self.snap_to_guides && self.show_guides {
                                let tol = 8.0 / self.zoom.max(0.05);
                                dp[0] = doc.snap_x_to_guides(dp[0], tol);
                                dp[1] = doc.snap_y_to_guides(dp[1], tol);
                            }
                            self.crop.update_drag(dp, doc.width, doc.height);
                        }
                    } else if self.crop.drag != CropDrag::None && !primary_down {
                        self.crop.drag = CropDrag::None;
                    }
                }
                ToolKind::Liquify => {
                    if resp.hovered() && primary_pressed && !mods.ctrl {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            if self.liquify.editing_layer_id.is_some() {
                                self.liquify.stroke_undo_snap = Some(doc.clone());
                            }
                            self.liquify.dragging = true;
                            self.liquify.last_doc_pos = Some(dp);
                            self.liquify.mesh.apply_stroke(
                                self.liquify.mode,
                                dp,
                                dp,
                                doc.width as f32,
                                doc.height as f32,
                                brush.radius,
                                self.liquify.strength,
                            );
                        }
                    } else if self.liquify.dragging && primary_down {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            let prev = self.liquify.last_doc_pos.unwrap_or(dp);
                            self.liquify.mesh.apply_stroke(
                                self.liquify.mode,
                                prev,
                                dp,
                                doc.width as f32,
                                doc.height as f32,
                                brush.radius,
                                self.liquify.strength,
                            );
                            self.liquify.last_doc_pos = Some(dp);
                            ui.ctx().request_repaint();
                        }
                    } else if self.liquify.dragging && !primary_down {
                        self.liquify.dragging = false;
                        self.liquify.last_doc_pos = None;
                        if let Some(lid) = self.liquify.editing_layer_id {
                            let is_freeze_op = matches!(
                                self.liquify.mode,
                                mod_liquify::LiquifyMode::Freeze | mod_liquify::LiquifyMode::Thaw
                            );
                            if !is_freeze_op {
                                if let Some(snap) = self.liquify.stroke_undo_snap.take() {
                                    history.push("Liquify Filter Stroke", &snap);
                                }
                                if let Some(l) = doc.layers.iter_mut().find(|l| l.id == lid) {
                                    if let kroma_core::LayerKind::Adjustment(
                                        kroma_core::AdjustmentSpec::Liquify {
                                            ref mut gw,
                                            ref mut gh,
                                            ref mut disp,
                                            ..
                                        },
                                    ) = l.kind
                                    {
                                        *gw = self.liquify.mesh.gw as u16;
                                        *gh = self.liquify.mesh.gh as u16;
                                        *disp = self.liquify.mesh.disp.clone();
                                    }
                                    l.layer_rev = l.layer_rev.wrapping_add(1);
                                }
                                doc.bump_revision();
                                self.liquify.editing_layer_rev = doc.revision;
                                self.dirty_composite = true;
                                self.did_modify_doc = true;
                            } else {
                                self.liquify.stroke_undo_snap = None;
                            }
                        }
                    }
                }
                ToolKind::Select => {
                    let eff_op = if mods.shift {
                        kroma_core::SelectionOp::Add
                    } else if mods.alt {
                        kroma_core::SelectionOp::Subtract
                    } else {
                        self.select.op
                    };
                    if resp.hovered() && primary_pressed && !mods.ctrl {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            if self.select.sub_tool == SelectSubTool::MagicWand {
                                doc.set_selection_magic_wand(
                                    dp[0],
                                    dp[1],
                                    self.select.wand_tolerance,
                                    self.select.wand_contiguous,
                                    eff_op,
                                );
                                if self.select.feather_px >= 1.0 {
                                    doc.feather_selection(self.select.feather_px.round() as usize);
                                }
                                self.select.contour_dirty = true;
                                *status = "Magic Wand selection updated (Ctrl+D to Deselect).".into();
                            } else {
                                self.select.dragging = true;
                                self.select.start_doc = dp;
                                self.select.end_doc = dp;
                                self.select.lasso_pts.clear();
                                self.select.lasso_pts.push(dp);
                            }
                        }
                    } else if self.select.dragging && primary_down {
                        if let Some(hp) = hover_pos {
                            let mut dp = self.screen_to_doc(rect, doc, hp);
                            if self.snap_to_guides && self.show_guides && self.select.sub_tool != SelectSubTool::Lasso {
                                let tol = 8.0 / self.zoom.max(0.05);
                                dp[0] = doc.snap_x_to_guides(dp[0], tol);
                                dp[1] = doc.snap_y_to_guides(dp[1], tol);
                            }
                            self.select.end_doc = dp;
                            if self.select.sub_tool == SelectSubTool::Lasso
                                && self.select.lasso_pts.last().is_none_or(|&p| (p[0] - dp[0]).hypot(p[1] - dp[1]) > 2.5)
                            {
                                self.select.lasso_pts.push(dp);
                            }
                        }
                    } else if self.select.dragging && !primary_down {
                        let s = self.select.start_doc;
                        let e = self.select.end_doc;
                        match self.select.sub_tool {
                            SelectSubTool::Rect => {
                                if (e[0] - s[0]).abs() > 2.0 && (e[1] - s[1]).abs() > 2.0 {
                                    doc.set_selection_rect(s[0], s[1], e[0], e[1], eff_op);
                                } else {
                                    doc.clear_selection();
                                }
                            }
                            SelectSubTool::Ellipse => {
                                if (e[0] - s[0]).abs() > 2.0 && (e[1] - s[1]).abs() > 2.0 {
                                    doc.set_selection_ellipse(s[0], s[1], e[0], e[1], eff_op);
                                } else {
                                    doc.clear_selection();
                                }
                            }
                            SelectSubTool::Lasso => {
                                if self.select.lasso_pts.len() >= 3 {
                                    doc.set_selection_polygon(&self.select.lasso_pts, eff_op);
                                }
                            }
                            SelectSubTool::MagicWand => {}
                        }
                        if self.select.feather_px >= 1.0 && doc.selection.is_some() {
                            doc.feather_selection(self.select.feather_px.round() as usize);
                        }
                        self.select.dragging = false;
                        self.select.lasso_pts.clear();
                        self.select.contour_dirty = true;
                        self.xform_small_doc_cache = None;
                        self.xform_last_key = None;
                        *status = if doc.selection.is_some() {
                            "Selection created (Delete clears · Ctrl+D deselects · Tool Options → Mask).".into()
                        } else {
                            "Cleared selection.".into()
                        };
                    }
                }
                ToolKind::Gradient => {
                    if resp.hovered() && primary_pressed && !mods.ctrl {
                        if let Some(hp) = hover_pos {
                            let mut dp = self.screen_to_doc(rect, doc, hp);
                            if self.snap_to_guides && self.show_guides {
                                let tol = 8.0 / self.zoom.max(0.05);
                                dp[0] = doc.snap_x_to_guides(dp[0], tol);
                                dp[1] = doc.snap_y_to_guides(dp[1], tol);
                            }
                            self.gradient.dragging = true;
                            self.gradient.start_doc = dp;
                            self.gradient.end_doc = dp;
                        }
                    } else if self.gradient.dragging && primary_down {
                        if let Some(hp) = hover_pos {
                            let mut dp = self.screen_to_doc(rect, doc, hp);
                            if self.snap_to_guides && self.show_guides {
                                let tol = 8.0 / self.zoom.max(0.05);
                                dp[0] = doc.snap_x_to_guides(dp[0], tol);
                                dp[1] = doc.snap_y_to_guides(dp[1], tol);
                            }
                            if mods.shift {
                                // Snap gradient angle to clean 45° increments!
                                let dx = dp[0] - self.gradient.start_doc[0];
                                let dy = dp[1] - self.gradient.start_doc[1];
                                let len = dx.hypot(dy);
                                let ang = (dy.atan2(dx) / (std::f32::consts::FRAC_PI_4)).round() * std::f32::consts::FRAC_PI_4;
                                dp = [self.gradient.start_doc[0] + ang.cos() * len, self.gradient.start_doc[1] + ang.sin() * len];
                            }
                            self.gradient.end_doc = dp;
                        }
                    } else if self.gradient.dragging && !primary_down {
                        let s = self.gradient.start_doc;
                        let e = self.gradient.end_doc;
                        if (e[0] - s[0]).hypot(e[1] - s[1]) > 4.0 {
                            let (ca, cb) = if self.gradient.reverse {
                                (self.gradient.color_b, brush.color)
                            } else {
                                (brush.color, self.gradient.color_b)
                            };
                            let snap = doc.clone();
                            if doc.apply_gradient_to_active(
                                self.gradient.kind,
                                s,
                                e,
                                ca,
                                cb,
                                self.gradient.transparent_b,
                                brush.opacity,
                            ) {
                                history.push("Apply Gradient", &snap);
                                self.dirty_composite = true;
                                self.did_modify_doc = true;
                                *status = format!("Applied {} gradient.", self.gradient.kind.label());
                            }
                        }
                        self.gradient.dragging = false;
                    }
                }
                ToolKind::AiSamClick => {
                    if resp.hovered() && primary_pressed && !mods.ctrl {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            if dp[0] >= 0.0 && dp[1] >= 0.0 && dp[0] < doc.width as f32 && dp[1] < doc.height as f32 {
                                let positive = !mods.alt;
                                self.sam_points.push((dp[0], dp[1], positive));
                                *status = format!(
                                    "SAM 2.1: {} point(s) placed ({}).",
                                    self.sam_points.len(),
                                    if positive { "+Include" } else { "-Exclude" }
                                );
                            }
                        }
                    }
                }
                ToolKind::PatchLasso => {
                    if resp.hovered() && primary_pressed && !mods.ctrl {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            if self.patch_phase == PatchPhase::ReadyToDrag && self.patch_polygon.len() >= 3 {
                                self.patch_phase = PatchPhase::DraggingDonor;
                                self.patch_drag_start = dp;
                                self.patch_drag_offset = [0.0, 0.0];
                            } else {
                                self.patch_phase = PatchPhase::DrawingLasso;
                                self.patch_polygon.clear();
                                self.patch_polygon.push(dp);
                            }
                        }
                    }
                    if primary_down {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            match self.patch_phase {
                                PatchPhase::DrawingLasso => {
                                    if self.patch_polygon.last().is_none_or(|&p| (p[0] - dp[0]).hypot(p[1] - dp[1]) > 3.0) {
                                        self.patch_polygon.push(dp);
                                    }
                                }
                                PatchPhase::DraggingDonor => {
                                    self.patch_drag_offset = [dp[0] - self.patch_drag_start[0], dp[1] - self.patch_drag_start[1]];
                                }
                                _ => {}
                            }
                        }
                    }
                    if primary_released {
                        match self.patch_phase {
                            PatchPhase::DrawingLasso => {
                                if self.patch_polygon.len() >= 3 {
                                    self.patch_phase = PatchPhase::ReadyToDrag;
                                    *status = "Patch Lasso ready — drag inside to a clean donor area!".into();
                                } else {
                                    self.patch_phase = PatchPhase::Idle;
                                    self.patch_polygon.clear();
                                }
                            }
                            PatchPhase::DraggingDonor => {
                                let off = self.patch_drag_offset;
                                if off[0].hypot(off[1]) > 2.0 {
                                    if let Some(tool) = registry.tools.get(effective_tool_idx).filter(|t| t.enabled) {
                                        history.push("Patch Tool", doc);
                                        if let Some(msg) = tool.module.apply_lasso(doc, &self.patch_polygon, off, brush) {
                                            *status = msg;
                                        }
                                        self.dirty_composite = true;
                                        self.did_modify_doc = true;
                                    }
                                }
                                self.patch_phase = PatchPhase::Idle;
                                self.patch_polygon.clear();
                            }
                            _ => {}
                        }
                    }
                }
                _ => {
                    let is_batch_tool = matches!(
                        active_kind,
                        ToolKind::CloneStamp | ToolKind::HealingBrush | ToolKind::SpotHeal | ToolKind::WaveletBrush
                    );

                    if resp.hovered() && primary_pressed && !mods.ctrl {
                        if let Some(hp) = hover_pos {
                            let dp = self.screen_to_doc(rect, doc, hp);
                            if active_kind == ToolKind::AiRemoveBrush {
                                self.painting = true;
                                self.last_doc_pos = Some(dp);
                                let erase_red = mods.alt || tablet.is_eraser;
                                self.stamp_ai_remove_segment(doc, dp, dp, brush.radius, erase_red);
                            } else if let Some(tool) = registry.tools.get(effective_tool_idx).filter(|t| t.enabled) {
                                if matches!(active_kind, ToolKind::CloneStamp | ToolKind::HealingBrush) {
                                    if let Some(src) = self.clone_source {
                                        let off = self.clone_offset.unwrap_or([src[0] - dp[0], src[1] - dp[1]]);
                                        self.clone_offset = Some(off);
                                        brush.source_offset = Some(off);
                                    } else {
                                        *status = "Hold Ctrl + Click first to pick a clean Clone/Heal source!".into();
                                        brush.source_offset = None;
                                    }
                                }
                                history.push(tool.module.meta().name, doc);
                                mod_brush::reset_smudge_carry();
                                self.painting = true;
                                self.last_doc_pos = Some(dp);
                                self.stroke_points.clear();
                                self.stroke_points.push(dp);
                                self.stroke_peak_pressure = if tablet.stylus_active { tablet.pressure.max(0.15) } else { 1.0 };
                                if !is_batch_tool {
                                    tool.module.apply_stroke_segment(doc, dp, dp, brush);
                                    let dirty_r = brush.effective_radius() * (1.0 + brush.scatter);
                                    self.mark_dirty_stroke(doc, dp, dp, dirty_r);
                                    self.did_modify_doc = true;
                                }
                            }
                        }
                    } else if self.painting && primary_down {
                        if let Some(hp) = hover_pos {
                            let raw_dp = self.screen_to_doc(rect, doc, hp);
                            let prev = self.last_doc_pos.unwrap_or(raw_dp);
                            // Krita Weighted Stroke Stabilizer (smooths hand tremor cleanly on Brush tools!)
                            let dp = if active_kind == ToolKind::Brush && brush.smoothing > 0.02 {
                                let a = (1.0 - brush.smoothing.clamp(0.0, 0.90)).clamp(0.10, 1.0);
                                [prev[0] + (raw_dp[0] - prev[0]) * a, prev[1] + (raw_dp[1] - prev[1]) * a]
                            } else {
                                raw_dp
                            };
                            if tablet.stylus_active {
                                self.stroke_peak_pressure = self.stroke_peak_pressure.max(tablet.pressure);
                            }
                            if active_kind == ToolKind::AiRemoveBrush {
                                let erase_red = mods.alt || tablet.is_eraser;
                                self.stamp_ai_remove_segment(doc, prev, dp, brush.radius, erase_red);
                            } else if is_batch_tool {
                                if self.stroke_points.last().is_none_or(|&p| (p[0] - dp[0]).hypot(p[1] - dp[1]) > 2.0) {
                                    self.stroke_points.push(dp);
                                }
                            } else if let Some(tool) = registry.tools.get(effective_tool_idx).filter(|t| t.enabled) {
                                tool.module.apply_stroke_segment(doc, prev, dp, brush);
                                let dirty_r = brush.effective_radius() * (1.0 + brush.scatter);
                                self.mark_dirty_stroke(doc, prev, dp, dirty_r);
                                self.did_modify_doc = true;
                            }
                            self.last_doc_pos = Some(dp);
                        }
                    } else if self.painting && !primary_down {
                        mod_brush::reset_smudge_carry();
                        if is_batch_tool && !self.stroke_points.is_empty() {
                            if let Some(tool) = registry.tools.get(effective_tool_idx).filter(|t| t.enabled) {
                                let mut commit_params = *brush;
                                commit_params.source_offset = self.clone_offset;
                                commit_params.pressure = self.stroke_peak_pressure.clamp(0.20, 1.0);
                                if let Some(msg) = tool.module.apply_stroke_batch(doc, &self.stroke_points, &commit_params) {
                                    *status = msg;
                                }
                                self.dirty_composite = true;
                                self.did_modify_doc = true;
                            }
                        } else if !is_batch_tool && active_kind != ToolKind::AiRemoveBrush {
                            // Refresh layer thumbnail ONCE cleanly on pen lift-off (zero mid-stroke stall!)
                            doc.bump_revision();
                        }
                        self.painting = false;
                        self.last_doc_pos = None;
                        self.stroke_points.clear();
                    }
                }
            }
        }

        // Draw Move Layer drag preview outline (tightly wraps Selection when active!)
        if active_kind == ToolKind::MoveLayer && self.move_dragging {
            let [bx0, by0, bx1, by1] = self.transform_base_bounds(doc);
            let base_scr = Rect::from_min_max(
                self.doc_to_screen(rect, doc, [bx0, by0]),
                self.doc_to_screen(rect, doc, [bx1, by1]),
            );
            let shifted = base_scr.translate(Vec2::new(self.move_delta[0] * self.zoom, self.move_delta[1] * self.zoom));
            painter.rect_stroke(shifted, 0.0, Stroke::new(1.8, Color32::from_rgb(61, 174, 233)), egui::StrokeKind::Middle);
            let badge = Rect::from_center_size(shifted.center(), Vec2::new(112.0, 24.0));
            painter.rect_filled(badge, 4.0, Color32::from_black_alpha(200));
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                format!("Δ {:.0}, {:.0} px", self.move_delta[0], self.move_delta[1]),
                egui::FontId::proportional(11.5),
                Color32::from_rgb(135, 215, 255),
            );
        }

        // Draw Free Transform (`Ctrl+T`) bounding box + corner scale handles + top rotation knob!
        if active_kind == ToolKind::FreeTransform && !self.preview_active {
            let corners_doc = self.transform_corners_doc(doc);
            let corners_scr: Vec<Pos2> = corners_doc.iter().map(|p| self.doc_to_screen(rect, doc, [p.x, p.y])).collect();
            painter.add(egui::Shape::closed_line(
                corners_scr.clone(),
                Stroke::new(1.8, Color32::from_rgb(61, 174, 233)),
            ));
            for &cp in &corners_scr {
                painter.rect(
                    Rect::from_center_size(cp, Vec2::splat(10.0)),
                    1.0,
                    Color32::WHITE,
                    Stroke::new(1.5, Color32::from_rgb(35, 110, 165)),
                    egui::StrokeKind::Middle,
                );
            }
            let top_mid = Pos2::new((corners_scr[0].x + corners_scr[1].x) * 0.5, (corners_scr[0].y + corners_scr[1].y) * 0.5);
            let rad = self.transform.angle_deg.to_radians();
            let rot_knob = top_mid + Vec2::new(rad.sin(), -rad.cos()) * 26.0;
            painter.line_segment([top_mid, rot_knob], Stroke::new(1.5, Color32::from_rgb(61, 174, 233)));
            painter.circle(rot_knob, 6.0, Color32::from_rgb(61, 174, 233), Stroke::new(1.5, Color32::WHITE));
        }

        // Batch stroke trail
        if self.painting && self.stroke_points.len() >= 2 {
            let screen_pts: Vec<Pos2> = self.stroke_points.iter().map(|&p| self.doc_to_screen(rect, doc, p)).collect();
            let col = match active_kind {
                ToolKind::SpotHeal => Color32::from_rgba_unmultiplied(255, 200, 95, 190),
                ToolKind::HealingBrush => Color32::from_rgba_unmultiplied(120, 235, 175, 190),
                ToolKind::WaveletBrush => Color32::from_rgba_unmultiplied(95, 235, 225, 190),
                _ => Color32::from_rgba_unmultiplied(110, 205, 255, 190),
            };
            painter.add(egui::Shape::line(screen_pts, Stroke::new(2.0, col)));
        }

        // Patch Lasso polygon
        if self.patch_polygon.len() >= 2 {
            let pts: Vec<Pos2> = self.patch_polygon.iter().map(|&p| self.doc_to_screen(rect, doc, p)).collect();
            painter.add(egui::Shape::closed_line(pts, Stroke::new(2.0, Color32::from_rgb(230, 160, 255))));
            if self.patch_phase == PatchPhase::DraggingDonor {
                let off = self.patch_drag_offset;
                let donor_pts: Vec<Pos2> = self
                    .patch_polygon
                    .iter()
                    .map(|&p| self.doc_to_screen(rect, doc, [p[0] + off[0], p[1] + off[1]]))
                    .collect();
                painter.add(egui::Shape::closed_line(donor_pts, Stroke::new(2.0, Color32::from_rgb(100, 235, 185))));
            }
        }

        // Draw Pro Crop Overlay (Dimmed outside curtain, 8 handles, Rule of Thirds / Golden Ratio / Golden Spiral!)
        if active_kind == ToolKind::Crop && !self.preview_active {
            self.crop.draw_overlay(&painter, img_rect, doc.width, doc.height, |p| self.doc_to_screen(rect, doc, p));
        }

        // Draw Live Interactive Selection Drag Preview (Rect / Ellipse / Lasso)
        if active_kind == ToolKind::Select && self.select.dragging {
            let p0 = self.doc_to_screen(rect, doc, self.select.start_doc);
            let p1 = self.doc_to_screen(rect, doc, self.select.end_doc);
            let r = Rect::from_two_pos(p0, p1);
            let st = Stroke::new(1.6, Color32::from_rgb(130, 225, 255));
            match self.select.sub_tool {
                SelectSubTool::Rect => {
                    painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(80, 185, 245, 32));
                    painter.rect_stroke(r, 0.0, st, egui::StrokeKind::Middle);
                }
                SelectSubTool::Ellipse => {
                    let mut pts = Vec::with_capacity(48);
                    let c = r.center();
                    let rx = r.width() * 0.5;
                    let ry = r.height() * 0.5;
                    for k in 0..48 {
                        let a = std::f32::consts::TAU * (k as f32 / 48.0);
                        pts.push(Pos2::new(c.x + a.cos() * rx, c.y + a.sin() * ry));
                    }
                    painter.add(egui::Shape::closed_line(pts, st));
                }
                SelectSubTool::Lasso => {
                    if self.select.lasso_pts.len() >= 2 {
                        let pts: Vec<Pos2> = self.select.lasso_pts.iter().map(|&p| self.doc_to_screen(rect, doc, p)).collect();
                        painter.add(egui::Shape::line(pts, st));
                    }
                }
                SelectSubTool::MagicWand => {}
            }
        }

        // Draw Live Gradient Drag Vector Arrow + Color Swatch Knobs
        if active_kind == ToolKind::Gradient && self.gradient.dragging {
            let a = self.doc_to_screen(rect, doc, self.gradient.start_doc);
            let b = self.doc_to_screen(rect, doc, self.gradient.end_doc);
            painter.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(180)));
            painter.line_segment([a, b], Stroke::new(1.8, Color32::from_rgb(215, 175, 255)));
            if self.gradient.kind == kroma_core::GradientKind::Radial {
                painter.circle_stroke(a, (b - a).length(), Stroke::new(1.1, Color32::from_rgba_unmultiplied(215, 175, 255, 140)));
            }
            let ca = Color32::from_rgb(brush.color[0], brush.color[1], brush.color[2]);
            let cb = Color32::from_rgb(self.gradient.color_b[0], self.gradient.color_b[1], self.gradient.color_b[2]);
            painter.circle(a, 6.0, ca, Stroke::new(1.8, Color32::WHITE));
            painter.circle(b, 6.0, cb, Stroke::new(1.8, Color32::WHITE));
        }

        // SAM 2.1 click markers
        if active_kind == ToolKind::AiSamClick {
            for &(x, y, pos) in &self.sam_points {
                let sp = self.doc_to_screen(rect, doc, [x, y]);
                let fill = if pos { Color32::from_rgb(65, 220, 120) } else { Color32::from_rgb(245, 85, 95) };
                painter.circle(sp, 7.0, fill, Stroke::new(1.8, Color32::WHITE));
                painter.text(sp, egui::Align2::CENTER_CENTER, if pos { "+" } else { "−" }, egui::FontId::proportional(11.0), Color32::BLACK);
            }
        }

        // Brush Outline + Live Clone/Heal Ghost Preview
        if resp.hovered() && wheel.center.is_none() && !panning && !self.preview_active {
            if let Some(hp) = hover_pos {
                let ignores_pressure = matches!(
                    active_kind,
                    ToolKind::CloneStamp | ToolKind::HealingBrush | ToolKind::SpotHeal | ToolKind::AiRemoveBrush
                );
                let r_doc = if self.painting && tablet.stylus_active && !ignores_pressure {
                    brush.effective_radius()
                } else {
                    brush.radius
                };
                let r_screen = (r_doc * self.zoom).max(4.0);

                if matches!(active_kind, ToolKind::CloneStamp | ToolKind::HealingBrush) {
                    let cur_doc = self.screen_to_doc(rect, doc, hp);
                    let src_doc = if let Some(off) = self.clone_offset {
                        Some([cur_doc[0] + off[0], cur_doc[1] + off[1]])
                    } else {
                        self.clone_source
                    };
                    if let Some(sd) = src_doc {
                        let src_scr = self.doc_to_screen(rect, doc, sd);
                        painter.circle_stroke(src_scr, 6.0, Stroke::new(1.5, Color32::from_rgb(61, 210, 255)));
                        painter.line_segment([src_scr - Vec2::new(9.0, 0.0), src_scr + Vec2::new(9.0, 0.0)], Stroke::new(1.2, Color32::from_rgb(61, 210, 255)));
                        painter.line_segment([src_scr - Vec2::new(0.0, 9.0), src_scr + Vec2::new(0.0, 9.0)], Stroke::new(1.2, Color32::from_rgb(61, 210, 255)));
                        self.update_clone_ghost(ui.ctx(), sd, r_doc, brush.hardness);
                        if let Some(gtex) = &self.ghost_tex {
                            let ghost_rect = Rect::from_center_size(hp, Vec2::splat(r_screen * 2.0));
                            painter.image(gtex.id(), ghost_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                        }
                    }
                }

                if !matches!(
                    active_kind,
                    ToolKind::PatchLasso
                        | ToolKind::AiSamClick
                        | ToolKind::MoveLayer
                        | ToolKind::FreeTransform
                        | ToolKind::Crop
                        | ToolKind::Select
                        | ToolKind::Gradient
                ) {
                    let ring_col = if active_kind == ToolKind::AiRemoveBrush {
                        Color32::from_rgb(255, 110, 120)
                    } else if doc.editing_mask {
                        Color32::from_rgb(255, 210, 100)
                    } else if tablet.is_eraser {
                        Color32::from_rgb(255, 130, 150)
                    } else {
                        Color32::from_rgba_unmultiplied(245, 248, 255, 225)
                    };
                    painter.circle_stroke(hp, r_screen + 1.0, Stroke::new(1.2, Color32::from_black_alpha(170)));
                    painter.circle_stroke(hp, r_screen, Stroke::new(1.3, ring_col));

                    if self.resizing_brush {
                        let badge = Rect::from_center_size(hp - Vec2::new(0.0, r_screen + 18.0), Vec2::new(82.0, 22.0));
                        painter.rect_filled(badge, CornerRadius::same(4), Color32::from_black_alpha(205));
                        painter.text(badge.center(), egui::Align2::CENTER_CENTER, format!("{:.0} px", brush.radius * 2.0), egui::FontId::proportional(11.0), Color32::WHITE);
                    }
                }

                // Live White Balance Neutral Gray/White Eyedropper Loupe Ring!
                if self.wb_pick_layer_id.is_some() {
                    let dp = self.screen_to_doc(rect, doc, hp);
                    if let Some(col) = self.sample_composite_rgba(dp) {
                        let sample_c = Color32::from_rgb(col[0], col[1], col[2]);
                        let loupe_r = 22.0;
                        painter.circle_stroke(hp, loupe_r + 2.5, Stroke::new(1.5, Color32::from_black_alpha(190)));
                        painter.circle_stroke(hp, loupe_r, Stroke::new(5.0, sample_c));
                        painter.circle_stroke(hp, loupe_r - 2.5, Stroke::new(1.2, Color32::from_rgb(61, 174, 233)));
                        let chip = Rect::from_min_size(hp + Vec2::new(loupe_r + 8.0, -14.0), Vec2::new(124.0, 24.0));
                        painter.rect_filled(chip, CornerRadius::same(4), Color32::from_rgba_unmultiplied(24, 30, 38, 235));
                        painter.rect_stroke(chip, CornerRadius::same(4), Stroke::new(1.0, Color32::from_rgb(61, 174, 233)), egui::StrokeKind::Inside);
                        painter.text(
                            chip.center(),
                            egui::Align2::CENTER_CENTER,
                            "🎯 Pick Neutral WB",
                            egui::FontId::proportional(11.0),
                            Color32::WHITE,
                        );
                    }
                }

                // Live Eyedropper Color Loupe Ring when holding Ctrl over the image (on Brush & non-Clone tools!)
                if mods.ctrl
                    && !mods.shift
                    && !self.ctrl_gesture_zoomed
                    && !matches!(active_kind, ToolKind::CloneStamp | ToolKind::HealingBrush)
                {
                    let dp = self.screen_to_doc(rect, doc, hp);
                    if let Some(col) = self.sample_composite_rgba(dp) {
                        let sample_c = Color32::from_rgb(col[0], col[1], col[2]);
                        let cur_c = Color32::from_rgb(brush.color[0], brush.color[1], brush.color[2]);
                        let loupe_r = 24.0;
                        painter.circle_stroke(hp, loupe_r + 3.0, Stroke::new(1.5, Color32::from_black_alpha(190)));
                        painter.circle_stroke(hp, loupe_r, Stroke::new(5.5, sample_c));
                        painter.circle_stroke(hp, loupe_r - 3.0, Stroke::new(1.2, Color32::WHITE));
                        let chip = Rect::from_min_size(hp + Vec2::new(loupe_r + 8.0, -14.0), Vec2::new(82.0, 24.0));
                        painter.rect_filled(chip, CornerRadius::same(4), Color32::from_rgba_unmultiplied(24, 28, 34, 225));
                        painter.rect_stroke(chip, CornerRadius::same(4), Stroke::new(1.0, Color32::from_rgb(80, 92, 106)), egui::StrokeKind::Inside);
                        let sw = Rect::from_min_size(chip.min + Vec2::new(5.0, 5.0), Vec2::new(14.0, 14.0));
                        painter.rect_filled(sw, 2.0, sample_c);
                        painter.rect_stroke(sw, 2.0, Stroke::new(1.0, cur_c), egui::StrokeKind::Inside);
                        painter.text(
                            Pos2::new(sw.max.x + 5.0, chip.center().y),
                            egui::Align2::LEFT_CENTER,
                            format!("#{:02X}{:02X}{:02X}", col[0], col[1], col[2]),
                            egui::FontId::monospace(10.5),
                            Color32::WHITE,
                        );
                    }
                }
            }
        }

        // Interactive 24-Patch ColorChecker Perspective Grid Overlay!
        if let (Some(cc_lid), Some(quad)) = (self.cc_pick_layer_id, self.cc_corners) {
            let chart = doc
                .layers
                .iter()
                .find(|l| l.id == cc_lid)
                .and_then(|l| match l.kind {
                    LayerKind::Adjustment(AdjustmentSpec::ColorCalibration { chart, .. }) => Some(chart),
                    _ => None,
                })
                .unwrap_or(kroma_core::ColorCheckerChart::Classic24);
            let refs = chart.reference_srgb_u8();
            let centers = kroma_core::project_colorchecker_24_centers(quad);
            let sc: [Pos2; 4] = [
                self.doc_to_screen(rect, doc, quad[0]),
                self.doc_to_screen(rect, doc, quad[1]),
                self.doc_to_screen(rect, doc, quad[2]),
                self.doc_to_screen(rect, doc, quad[3]),
            ];
            let top_len = (sc[1] - sc[0]).length() / 5.0;
            let left_len = (sc[3] - sc[0]).length() / 3.0;
            let ring_r = (top_len.min(left_len) * 0.22).clamp(5.0, 22.0);

            // Outer perspective quad connecting the 4 corner patch centers
            for k in 0..4 {
                let a = sc[k];
                let b = sc[(k + 1) % 4];
                painter.line_segment([a, b], Stroke::new(2.4, Color32::from_black_alpha(190)));
                painter.line_segment([a, b], Stroke::new(1.3, Color32::from_rgb(61, 195, 255)));
            }

            // Draw all 24 live sampling rings + tiny expected reference color dot so orientation is 100% unmistakable!
            for (i, &pt) in centers.iter().enumerate() {
                let sp = self.doc_to_screen(rect, doc, pt);
                let ref_c = Color32::from_rgb(refs[i][0], refs[i][1], refs[i][2]);
                painter.circle_stroke(sp, ring_r + 1.0, Stroke::new(1.5, Color32::from_black_alpha(200)));
                painter.circle_stroke(sp, ring_r, Stroke::new(1.2, Color32::WHITE));
                painter.circle_filled(sp, (ring_r * 0.34).clamp(2.5, 6.0), ref_c);
                painter.circle_stroke(sp, (ring_r * 0.34).clamp(2.5, 6.0), Stroke::new(0.8, Color32::from_black_alpha(180)));
            }

            // Prominent draggable corner handles with clear patch names (`1: Dark Skin`, `2: Cyan-Green`, `3: Black`, `4: White`)
            let labels = chart.corner_labels();
            for (ci, &sp) in sc.iter().enumerate() {
                let is_drag = self.cc_drag_handle == Some(ci);
                let hr = if is_drag { 9.0 } else { 7.5 };
                let fill = if is_drag {
                    Color32::from_rgb(255, 190, 82)
                } else {
                    Color32::from_rgb(61, 174, 233)
                };
                painter.circle_filled(sp, hr, fill);
                painter.circle_stroke(sp, hr, Stroke::new(1.8, Color32::WHITE));
                let off = match ci {
                    0 => Vec2::new(-8.0, -20.0),
                    1 => Vec2::new(8.0, -20.0),
                    2 => Vec2::new(8.0, 18.0),
                    _ => Vec2::new(-8.0, 18.0),
                };
                let align = if ci == 0 || ci == 3 {
                    egui::Align2::RIGHT_CENTER
                } else {
                    egui::Align2::LEFT_CENTER
                };
                let anchor = sp + off;
                let pill_w = 108.0;
                let pill_x = if ci == 0 || ci == 3 { anchor.x - pill_w } else { anchor.x };
                let pill = Rect::from_min_size(Pos2::new(pill_x, anchor.y - 9.0), Vec2::new(pill_w, 18.0));
                painter.rect_filled(pill, CornerRadius::same(4), Color32::from_rgba_unmultiplied(20, 25, 32, 225));
                painter.rect_stroke(pill, CornerRadius::same(4), Stroke::new(1.0, fill), egui::StrokeKind::Inside);
                painter.text(
                    pill.center(),
                    egui::Align2::CENTER_CENTER,
                    labels[ci],
                    egui::FontId::proportional(10.0),
                    Color32::WHITE,
                );
                let _ = align;
            }
        }

        // Precision Guide Lines Overlay (clipped strictly to canvas viewport `rect`!)
        if self.show_guides && (!doc.guides_h.is_empty() || !doc.guides_v.is_empty()) {
            let active_g = if self.guide_drag != GuideDrag::None { Some(self.guide_drag) } else { hovered_guide };
            for (i, &gy) in doc.guides_h.iter().enumerate() {
                let sy = self.doc_to_screen(rect, doc, [0.0, gy]).y;
                if sy >= rect.min.y - 2.0 && sy <= rect.max.y + 2.0 {
                    let is_hi = active_g == Some(GuideDrag::Horizontal(i));
                    let col = if is_hi {
                        Color32::from_rgb(255, 190, 82)
                    } else if self.lock_guides {
                        Color32::from_rgba_unmultiplied(125, 185, 220, 165)
                    } else {
                        Color32::from_rgba_unmultiplied(61, 195, 245, 215)
                    };
                    painter.line_segment(
                        [Pos2::new(rect.min.x, sy + 1.0), Pos2::new(rect.max.x, sy + 1.0)],
                        Stroke::new(1.0, Color32::from_black_alpha(120)),
                    );
                    painter.line_segment(
                        [Pos2::new(rect.min.x, sy), Pos2::new(rect.max.x, sy)],
                        Stroke::new(if is_hi { 1.6 } else { 1.0 }, col),
                    );
                }
            }
            for (i, &gx) in doc.guides_v.iter().enumerate() {
                let sx = self.doc_to_screen(rect, doc, [gx, 0.0]).x;
                if sx >= rect.min.x - 2.0 && sx <= rect.max.x + 2.0 {
                    let is_hi = active_g == Some(GuideDrag::Vertical(i));
                    let col = if is_hi {
                        Color32::from_rgb(255, 190, 82)
                    } else if self.lock_guides {
                        Color32::from_rgba_unmultiplied(125, 185, 220, 165)
                    } else {
                        Color32::from_rgba_unmultiplied(61, 195, 245, 215)
                    };
                    painter.line_segment(
                        [Pos2::new(sx + 1.0, rect.min.y), Pos2::new(sx + 1.0, rect.max.y)],
                        Stroke::new(1.0, Color32::from_black_alpha(120)),
                    );
                    painter.line_segment(
                        [Pos2::new(sx, rect.min.y), Pos2::new(sx, rect.max.y)],
                        Stroke::new(if is_hi { 1.6 } else { 1.0 }, col),
                    );
                }
            }

            // Live floating coordinate readout pill while dragging a guide!
            if self.guide_drag != GuideDrag::None {
                if let Some(hp) = hover_pos {
                    let on_ruler = self.show_rulers && (top_ruler.contains(hp) || left_ruler.contains(hp) || corner_rect.contains(hp));
                    let outside_canvas = !rect.contains(hp);
                    let mut will_delete = on_ruler || outside_canvas;
                    let txt = match self.guide_drag {
                        GuideDrag::Horizontal(idx) => {
                            let gy = doc.guides_h.get(idx).copied().unwrap_or(0.0);
                            if will_delete || gy < -4.0 || gy > doc.height as f32 + 4.0 {
                                will_delete = true;
                                "✕ Release to delete guide".to_string()
                            } else {
                                format!("Y: {:.0} px ({:.1}%)", gy, gy / doc.height.max(1) as f32 * 100.0)
                            }
                        }
                        GuideDrag::Vertical(idx) => {
                            let gx = doc.guides_v.get(idx).copied().unwrap_or(0.0);
                            if will_delete || gx < -4.0 || gx > doc.width as f32 + 4.0 {
                                will_delete = true;
                                "✕ Release to delete guide".to_string()
                            } else {
                                format!("X: {:.0} px ({:.1}%)", gx, gx / doc.width.max(1) as f32 * 100.0)
                            }
                        }
                        GuideDrag::None => String::new(),
                    };
                    let pill_pos = Pos2::new(
                        (hp.x + 14.0).clamp(rect.min.x + 8.0, (rect.max.x - 160.0).max(rect.min.x + 8.0)),
                        (hp.y - 26.0).clamp(rect.min.y + 8.0, (rect.max.y - 28.0).max(rect.min.y + 8.0)),
                    );
                    let pill = Rect::from_min_size(pill_pos, Vec2::new(156.0, 22.0));
                    let border_col = if will_delete {
                        Color32::from_rgb(245, 95, 95)
                    } else {
                        Color32::from_rgb(255, 190, 82)
                    };
                    painter.rect_filled(pill, CornerRadius::same(4), Color32::from_rgba_unmultiplied(24, 30, 38, 240));
                    painter.rect_stroke(pill, CornerRadius::same(4), Stroke::new(1.2, border_col), egui::StrokeKind::Inside);
                    painter.text(pill.center(), egui::Align2::CENTER_CENTER, txt, egui::FontId::proportional(10.5), Color32::WHITE);
                }
            }
        }

        // Krita-Style Adaptive Pixel Rulers (Top + Left + Origin Corner + Live Cursor Needles + Guide Handles!)
        if self.show_rulers {
            let rp = ui.painter_at(outer_rect);
            let bg = Color32::from_rgb(33, 37, 42);
            let border = Color32::from_rgb(60, 66, 76);
            let tick_major = Color32::from_rgb(165, 178, 192);
            let tick_minor = Color32::from_rgb(92, 102, 114);
            let label_col = Color32::from_rgb(175, 188, 202);

            rp.rect_filled(top_ruler, 0.0, bg);
            rp.rect_filled(left_ruler, 0.0, bg);
            rp.rect_filled(corner_rect, 0.0, Color32::from_rgb(40, 46, 54));

            // Pick crisp adaptive major tick interval so labels stay ~70–130 screen px apart at EVERY zoom!
            let major_step = pick_ruler_step(self.zoom);
            let minor_divs = if major_step >= 10.0 { 5 } else { 2 };
            let minor_step = major_step / minor_divs as f32;

            // Top Ruler (X axis)
            let rp_top = ui.painter_at(top_ruler);
            let doc_x0 = self.screen_to_doc(rect, doc, Pos2::new(top_ruler.min.x, rect.min.y))[0];
            let doc_x1 = self.screen_to_doc(rect, doc, Pos2::new(top_ruler.max.x, rect.min.y))[0];
            let first_minor_x = (doc_x0 / minor_step).floor() as i64;
            let last_minor_x = (doc_x1 / minor_step).ceil() as i64;
            let img_x0_s = img_rect.min.x.clamp(top_ruler.min.x, top_ruler.max.x);
            let img_x1_s = img_rect.max.x.clamp(top_ruler.min.x, top_ruler.max.x);
            if img_x1_s > img_x0_s {
                rp_top.rect_filled(
                    Rect::from_min_max(Pos2::new(img_x0_s, top_ruler.min.y), Pos2::new(img_x1_s, top_ruler.max.y)),
                    0.0,
                    Color32::from_rgb(40, 45, 52),
                );
            }
            for k in first_minor_x..=last_minor_x {
                let dx = k as f32 * minor_step;
                let sx = self.doc_to_screen(rect, doc, [dx, 0.0]).x;
                if sx < top_ruler.min.x - 1.0 || sx > top_ruler.max.x + 1.0 {
                    continue;
                }
                let is_major = k.rem_euclid(minor_divs as i64) == 0;
                let th = if is_major { 11.0 } else { 5.0 };
                rp_top.line_segment(
                    [Pos2::new(sx, top_ruler.max.y - th), Pos2::new(sx, top_ruler.max.y)],
                    Stroke::new(1.0, if is_major { tick_major } else { tick_minor }),
                );
                if is_major {
                    rp_top.text(
                        Pos2::new(sx + 3.0, top_ruler.min.y + 1.5),
                        egui::Align2::LEFT_TOP,
                        format!("{}", dx.round() as i32),
                        egui::FontId::proportional(9.0),
                        label_col,
                    );
                }
            }
            // Guide handle tabs along Top Ruler for Vertical Guides
            if self.show_guides {
                for (i, &gx) in doc.guides_v.iter().enumerate() {
                    let sx = self.doc_to_screen(rect, doc, [gx, 0.0]).x;
                    if sx >= top_ruler.min.x && sx <= top_ruler.max.x {
                        let hi = hovered_guide == Some(GuideDrag::Vertical(i)) || self.guide_drag == GuideDrag::Vertical(i);
                        let c = if hi { Color32::from_rgb(255, 190, 82) } else { Color32::from_rgb(61, 174, 233) };
                        let tri = vec![
                            Pos2::new(sx, top_ruler.max.y - 1.0),
                            Pos2::new(sx - 4.5, top_ruler.max.y - 7.5),
                            Pos2::new(sx + 4.5, top_ruler.max.y - 7.5),
                        ];
                        rp_top.add(egui::Shape::convex_polygon(tri, c, Stroke::NONE));
                    }
                }
            }

            // Left Ruler (Y axis)
            let rp_left = ui.painter_at(left_ruler);
            let doc_y0 = self.screen_to_doc(rect, doc, Pos2::new(rect.min.x, left_ruler.min.y))[1];
            let doc_y1 = self.screen_to_doc(rect, doc, Pos2::new(rect.min.x, left_ruler.max.y))[1];
            let first_minor_y = (doc_y0 / minor_step).floor() as i64;
            let last_minor_y = (doc_y1 / minor_step).ceil() as i64;
            let img_y0_s = img_rect.min.y.clamp(left_ruler.min.y, left_ruler.max.y);
            let img_y1_s = img_rect.max.y.clamp(left_ruler.min.y, left_ruler.max.y);
            if img_y1_s > img_y0_s {
                rp_left.rect_filled(
                    Rect::from_min_max(Pos2::new(left_ruler.min.x, img_y0_s), Pos2::new(left_ruler.max.x, img_y1_s)),
                    0.0,
                    Color32::from_rgb(40, 45, 52),
                );
            }
            for k in first_minor_y..=last_minor_y {
                let dy = k as f32 * minor_step;
                let sy = self.doc_to_screen(rect, doc, [0.0, dy]).y;
                if sy < left_ruler.min.y - 1.0 || sy > left_ruler.max.y + 1.0 {
                    continue;
                }
                let is_major = k.rem_euclid(minor_divs as i64) == 0;
                let tw = if is_major { 11.0 } else { 5.0 };
                rp_left.line_segment(
                    [Pos2::new(left_ruler.max.x - tw, sy), Pos2::new(left_ruler.max.x, sy)],
                    Stroke::new(1.0, if is_major { tick_major } else { tick_minor }),
                );
                if is_major {
                    let s = format!("{}", dy.round() as i32);
                    for (ci, ch) in s.chars().enumerate() {
                        rp_left.text(
                            Pos2::new(left_ruler.min.x + 5.5, sy + 3.0 + ci as f32 * 8.5),
                            egui::Align2::CENTER_TOP,
                            ch.to_string(),
                            egui::FontId::proportional(8.5),
                            label_col,
                        );
                    }
                }
            }
            // Guide handle tabs along Left Ruler for Horizontal Guides
            if self.show_guides {
                for (i, &gy) in doc.guides_h.iter().enumerate() {
                    let sy = self.doc_to_screen(rect, doc, [0.0, gy]).y;
                    if sy >= left_ruler.min.y && sy <= left_ruler.max.y {
                        let hi = hovered_guide == Some(GuideDrag::Horizontal(i)) || self.guide_drag == GuideDrag::Horizontal(i);
                        let c = if hi { Color32::from_rgb(255, 190, 82) } else { Color32::from_rgb(61, 174, 233) };
                        let tri = vec![
                            Pos2::new(left_ruler.max.x - 1.0, sy),
                            Pos2::new(left_ruler.max.x - 7.5, sy - 4.5),
                            Pos2::new(left_ruler.max.x - 7.5, sy + 4.5),
                        ];
                        rp_left.add(egui::Shape::convex_polygon(tri, c, Stroke::NONE));
                    }
                }
            }

            // Live Cursor Position Tracking Needles on Both Rulers!
            if let Some(hp) = hover_pos {
                if hp.x >= top_ruler.min.x && hp.x <= top_ruler.max.x {
                    rp_top.line_segment(
                        [Pos2::new(hp.x, top_ruler.min.y), Pos2::new(hp.x, top_ruler.max.y)],
                        Stroke::new(1.3, Color32::from_rgb(61, 174, 233)),
                    );
                }
                if hp.y >= left_ruler.min.y && hp.y <= left_ruler.max.y {
                    rp_left.line_segment(
                        [Pos2::new(left_ruler.min.x, hp.y), Pos2::new(left_ruler.max.x, hp.y)],
                        Stroke::new(1.3, Color32::from_rgb(61, 174, 233)),
                    );
                }
            }

            // Ruler dividers + Corner `px` button
            rp.line_segment([Pos2::new(outer_rect.min.x, rect.min.y), Pos2::new(outer_rect.max.x, rect.min.y)], Stroke::new(1.0, border));
            rp.line_segment([Pos2::new(rect.min.x, outer_rect.min.y), Pos2::new(rect.min.x, outer_rect.max.y)], Stroke::new(1.0, border));
            rp.text(
                corner_rect.center(),
                egui::Align2::CENTER_CENTER,
                "px",
                egui::FontId::proportional(9.0),
                if self.show_guides { Color32::from_rgb(90, 200, 250) } else { Color32::from_rgb(130, 140, 152) },
            );
        }

        // Right-Click Ruler & Guides Context Menu (1-click Delete Guide / Clear All Guides / Hide Rulers!)
        if let Some((menu_pos, target_guide)) = self.guide_menu {
            let mut close_menu = key_esc;
            let area_resp = egui::Area::new(egui::Id::unique("kroma_ruler_guide_menu"))
                .order(egui::Order::Foreground)
                .fixed_pos(menu_pos)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_min_width(180.0);
                        if let Some(tg) = target_guide {
                            if ui.button("✕ Remove This Guide").clicked() {
                                match tg {
                                    GuideDrag::Horizontal(idx) if idx < doc.guides_h.len() => {
                                        doc.guides_h.remove(idx);
                                        self.did_modify_doc = true;
                                        *status = "Removed horizontal guide.".into();
                                    }
                                    GuideDrag::Vertical(idx) if idx < doc.guides_v.len() => {
                                        doc.guides_v.remove(idx);
                                        self.did_modify_doc = true;
                                        *status = "Removed vertical guide.".into();
                                    }
                                    _ => {}
                                }
                                close_menu = true;
                            }
                            ui.separator();
                        }
                        let total_guides = doc.guides_h.len() + doc.guides_v.len();
                        if ui
                            .add_enabled(total_guides > 0, egui::Button::new(format!("🗑 Clear All Guides ({total_guides})")))
                            .clicked()
                        {
                            doc.guides_h.clear();
                            doc.guides_v.clear();
                            self.did_modify_doc = true;
                            *status = "Cleared all guide lines.".into();
                            close_menu = true;
                        }
                        ui.separator();
                        if ui.button("✚ Add Center Crosshair").clicked() {
                            doc.add_center_guides();
                            self.show_guides = true;
                            self.did_modify_doc = true;
                            *status = "Added 50% horizontal & vertical center guides.".into();
                            close_menu = true;
                        }
                        if ui.button("▦ Add Rule of Thirds").clicked() {
                            doc.add_thirds_guides();
                            self.show_guides = true;
                            self.did_modify_doc = true;
                            *status = "Added Rule of Thirds guides.".into();
                            close_menu = true;
                        }
                        ui.separator();
                        if ui.checkbox(&mut self.lock_guides, "Lock Guides").changed() {
                            close_menu = true;
                        }
                        if ui.checkbox(&mut self.show_guides, "Show Guides (Ctrl+;)").changed() {
                            close_menu = true;
                        }
                        if ui.checkbox(&mut self.show_rulers, "Show Rulers (Ctrl+R)").changed() {
                            close_menu = true;
                        }
                    });
                });
            if primary_pressed && hover_pos.is_some_and(|p| !area_resp.response.rect.contains(p)) {
                close_menu = true;
            }
            if close_menu {
                self.guide_menu = None;
            }
        }

        // Non-Intrusive Bottom Canvas Zoom & Navigation Bar (strictly below image viewport!)
        let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(canvas_size.x, footer_h), Sense::hover());
        let bar_p = ui.painter_at(bar_rect);
        bar_p.rect_filled(bar_rect, 0.0, Color32::from_rgb(38, 42, 47));
        bar_p.line_segment(
            [Pos2::new(bar_rect.min.x, bar_rect.min.y), Pos2::new(bar_rect.max.x, bar_rect.min.y)],
            Stroke::new(1.0, Color32::from_rgb(56, 62, 70)),
        );
        let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar_rect.shrink2(Vec2::new(8.0, 2.0))));
        bar_ui.horizontal_centered(|ui| {
            // Left: Live pixel coordinates & canvas dimensions (+ 1-click Clear Guides pill whenever guides exist!)
            let coord_txt = if let Some(hp) = hover_pos.filter(|&p| rect.contains(p)) {
                let dp = self.screen_to_doc(rect, doc, hp);
                format!("{} × {} px   ·   X: {:.0}, Y: {:.0}", doc.width, doc.height, dp[0], dp[1])
            } else {
                format!("{} × {} px", doc.width, doc.height)
            };
            ui.label(egui::RichText::new(coord_txt).size(10.5).color(Color32::from_rgb(155, 168, 182)));
            let guide_count = doc.guides_h.len() + doc.guides_v.len();
            if guide_count > 0 {
                ui.add_space(6.0);
                if ui
                    .small_button(
                        egui::RichText::new(format!("✕ Clear Guides ({guide_count})"))
                            .size(10.0)
                            .color(Color32::from_rgb(125, 205, 250)),
                    )
                    .on_hover_text("Remove all ruler guide lines (tip: right-click any ruler or double-click a guide handle to remove one)")
                    .clicked()
                {
                    doc.guides_h.clear();
                    doc.guides_v.clear();
                    self.did_modify_doc = true;
                    *status = "Cleared all guide lines.".into();
                }
            }

            // Right: Rescue Fit / 100% / [-] [Logarithmic Zoom Slider] [+]
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!("{:.0}%", self.zoom * 100.0))
                        .size(10.5)
                        .strong()
                        .color(Color32::from_rgb(130, 205, 245)),
                );
                if ui.small_button("+").on_hover_text("Zoom In").clicked() {
                    self.zoom = (self.zoom * 1.25).clamp(0.05, 16.0);
                }
                ui.spacing_mut().slider_width = 135.0;
                let mut pct = self.zoom * 100.0;
                if ui
                    .add(
                        egui::Slider::new(&mut pct, 5.0..=800.0)
                            .logarithmic(true)
                            .show_value(false),
                    )
                    .on_hover_text("Zoom Canvas (5% – 800%)")
                    .changed()
                {
                    let old_z = self.zoom;
                    let new_z = (pct / 100.0).clamp(0.05, 16.0);
                    // Preserve current viewport center smoothly as you drag the zoom slider!
                    self.pan *= new_z / old_z.max(0.001);
                    self.zoom = new_z;
                }
                if ui.small_button("−").on_hover_text("Zoom Out").clicked() {
                    self.zoom = (self.zoom * 0.80).clamp(0.05, 16.0);
                }
                if ui.small_button("100%").on_hover_text("Zoom to 100% & Center (Key 2)").clicked() {
                    self.zoom_100(rect, doc);
                }
                if ui.small_button("Fit").on_hover_text("Fit Whole Image & Center (Key 1)").clicked() {
                    self.fit_to_rect(rect, doc);
                }
            });
        });

        // Right-Click Krita Pop-up Wheel
        if let Some(picked_idx) = wheel::show(ui.ctx(), wheel, registry, active_tool_idx, brush) {
            if let Some(tool) = registry.tools.get(picked_idx) {
                let saved_col = brush.color;
                let mut def = tool.module.default_params();
                def.color = saved_col;
                *brush = def;
                *status = format!("Selected {} via Krita Pop-up Wheel.", tool.module.meta().name);
            }
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("kroma_wheel_picked"), picked_idx));
        }

        action
    }
}

/// Picks a clean human-readable major pixel tick interval for the canvas rulers at the given `zoom`.
fn pick_ruler_step(zoom: f32) -> f32 {
    let target_doc = 85.0 / zoom.max(0.02);
    for &step in &[1.0, 2.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0] {
        if step >= target_doc {
            return step;
        }
    }
    10000.0
}

/// When holding `Shift` while dragging a guide, snaps cleanly to 50% / Thirds / Quarters or 10 px increments.
fn snap_guide_shift(v: f32, dim: f32) -> f32 {
    let landmarks = [0.0, dim * 0.25, dim / 3.0, dim * 0.5, dim * (2.0 / 3.0), dim * 0.75, dim];
    for lm in landmarks {
        if (v - lm).abs() <= (dim * 0.012).max(8.0) {
            return lm;
        }
    }
    (v / 10.0).round() * 10.0
}

/// Returns `true` if screen point `p` lies inside the 4-vertex polygon `q` (works for any winding).
fn point_in_quad(p: Pos2, q: &[Pos2; 4]) -> bool {
    let mut inside = false;
    let mut j = 3;
    for i in 0..4 {
        let a = q[i];
        let b = q[j];
        let dy = b.y - a.y;
        if ((a.y > p.y) != (b.y > p.y)) && dy.abs() > 1e-6 && (p.x < (b.x - a.x) * (p.y - a.y) / dy + a.x) {
            inside = !inside;
        }
        j = i;
    }
    inside
}
