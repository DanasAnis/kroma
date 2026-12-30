//! Krita-Style Layers Docker + Floating Non-Destructive Layer Properties Pop-up!
//!
//! - Uncluttered, spacious Layers Docker (zero inline settings clutter!)
//! - Fixed per-layer zero-clone thumbnail cache (auto-resets on document change so real photo previews ALWAYS show!)
//! - Full-width clickable & draggable rows + Drag-and-Drop reordering (into/out of Groups!)
//! - All 17 Krita Blend Modes, Multi-Selection, Groups, Merge Selected / Merge Group, and Working `▲`/`▼`
//! - Floating Krita-Style **Filter/Adjustment & Fill Layer Pop-up Window** (`⚙` button or double-click row):
//!   - Precision 340×260px **User-Defined Node Tone Curves** (starts with 2 nodes; double-click to add nodes,
//!     drag to sculpt, right-click node to remove; Master RGB / Red / Green / Blue + Live Histogram backdrop!)
//!   - Spacious Exposure/Contrast, Levels, Hue/Sat, Color Balance, B&W, Solid & Gradient Fill controls
//!     that dynamically update the live canvas (and live Scopes!) as you drag!

use std::collections::HashMap;

use egui::{Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use kroma_core::{
    eval_curve_nodes, load_color_calibration_presets, save_color_calibration_presets,
    white_balance_kelvin, AdjustmentSpec, BlendMode, BokehShape, ColorCalibrationPreset,
    ColorCheckerChart, Document, DodgeBurnRange, FileLayerSpec, FillSpec, GradientKind, History,
    KinemaFlareTint, KinemaNeonMood, LayerKind, LayerMask, RgbaImage,
};

/// Opens a file picker and adds a Linked File Layer (`.svg`, `.kra`, `.ora`, `.png`, `.jpg`, `.tif`, `.webp`, `.xcf`, `.psd`)!
pub fn add_linked_file_layer_dialog(
    doc: &mut Document,
    history: &mut History,
    thumbs: &mut LayerThumbCache,
    dirty_composite: &mut bool,
    status: &mut String,
) {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Add Linked File Layer (SVG, Krita, OpenRaster, Image, GIMP)")
        .add_filter(
            "Linked Media (SVG, KRA, ORA, PNG, JPG, TIFF, WebP, XCF, PSD)",
            &["svg", "kra", "ora", "png", "jpg", "jpeg", "tif", "tiff", "webp", "xcf", "psd"],
        )
        .add_filter("SVG Vector (Inkscape / TraceDraw)", &["svg"])
        .add_filter("Krita / OpenRaster (.kra, .ora)", &["kra", "ora"])
        .add_filter("Images (PNG, JPG, TIFF, WebP)", &["png", "jpg", "jpeg", "tif", "tiff", "webp"])
        .pick_file()
    else {
        return;
    };

    let mut spec = FileLayerSpec {
        path: path.display().to_string(),
        scale: 1.0,
        offset_x: 0.0,
        offset_y: 0.0,
        angle_deg: 0.0,
        auto_reload: true,
        source_dims: [0, 0],
        last_mtime_secs: 0,
    };

    match mod_kra::render_file_layer(&mut spec, doc.width, doc.height, doc.depth) {
        Ok(mut pixels) => {
            // If linked image is larger than the canvas, gracefully fit it to 80% of canvas width/height on initial drop!
            let [sw, sh] = spec.source_dims;
            if sw > doc.width || sh > doc.height {
                let fit = ((doc.width as f32 * 0.80) / sw.max(1) as f32)
                    .min((doc.height as f32 * 0.80) / sh.max(1) as f32)
                    .clamp(0.05, 1.0);
                spec.scale = fit;
                if let Ok(re_px) = mod_kra::render_file_layer(&mut spec, doc.width, doc.height, doc.depth) {
                    pixels = re_px;
                }
            }
            let name = spec.file_name().to_string();
            history.push(format!("Add File Layer: {name}"), doc);
            let idx = doc.add_file_layer(name.clone(), spec, pixels);
            thumbs.props_popup_layer_id = Some(doc.layers[idx].id);
            *dirty_composite = true;
            *status = format!("Added linked File Layer '{name}' — auto-reloads on edit!");
        }
        Err(e) => *status = format!("Could not link file: {e}"),
    }
}

/// UI state for the 24-Patch ColorChecker Calibration Filter Layer & Reusable Shoot Profiles.
#[derive(Default)]
pub struct ColorCheckerUiState {
    /// When `Some(layer_id)`, the interactive 4-corner perspective chart grid is active on the canvas.
    pub pick_layer_id: Option<u64>,
    /// Set to `true` when the user clicks "Calibrate 24 Patches" in the popup.
    pub request_solve: bool,
    /// Last calibrated `(measured_srgb, calibrated_srgb)` for the 6×4 split comparison swatch grid.
    pub last_patches: Option<([[f32; 3]; 24], [[f32; 3]; 24])>,
    /// Saved Studio Lighting / Camera Shoot Profiles (`~/.config/kroma/color_profiles.json`).
    pub presets: Vec<ColorCalibrationPreset>,
    pub presets_loaded: bool,
    pub new_profile_name: String,
}

#[derive(Default)]
pub struct LayerThumbCache {
    /// Tracks `(doc.title, doc.width, doc.height)` so loading/cropping a photo ALWAYS refreshes thumbnails!
    last_doc_sig: Option<(String, u32, u32)>,
    /// `(layer_rev, w, h, TextureHandle)` per layer ID — refreshes ONLY the single edited layer!
    layer_thumbs: HashMap<u64, (u64, u32, u32, TextureHandle)>,
    mask_thumbs: HashMap<u64, (u64, u32, u32, TextureHandle)>,
    /// Active drag-and-drop source layer index.
    dragging_layer: Option<usize>,
    /// Currently open floating Krita-style Layer Properties Pop-up (`Some(layer_id)`).
    pub props_popup_layer_id: Option<u64>,
    /// Curves popup state: `0 = Master`, `1 = Red`, `2 = Green`, `3 = Blue`, `4 = Luminosity`.
    pub curve_channel: usize,
    pub curve_dragging_node: Option<usize>,
    pub curve_selected_node: Option<usize>,
    /// 8-Hue Color Mixer active band (`0=Red, 1=Orange/Skin, ..., 7=Magenta`).
    pub mixer_band: usize,
    /// Set when the user clicks "Sculpt on Canvas" or creates a Non-Destructive Liquify Filter Layer!
    pub request_activate_liquify: bool,
    /// When `Some(layer_id)`, clicking anywhere on the canvas samples a neutral gray/white patch
    /// to auto-solve Temperature & Tint for that White Balance filter layer!
    pub wb_pick_layer_id: Option<u64>,
    /// Interactive 24-Patch ColorChecker calibration grid & saved shoot profiles state.
    pub cc_ui: ColorCheckerUiState,
    /// Inline layer rename state (`Some(layer_id)` when actively editing a layer name in the Layers docker).
    pub renaming_layer_id: Option<u64>,
    pub rename_buf: String,
    pub rename_just_started: bool,
}

impl LayerThumbCache {
    pub fn clear(&mut self) {
        self.last_doc_sig = None;
        self.layer_thumbs.clear();
        self.mask_thumbs.clear();
        self.dragging_layer = None;
        self.props_popup_layer_id = None;
        self.curve_dragging_node = None;
        self.curve_selected_node = None;
        self.renaming_layer_id = None;
        self.rename_buf.clear();
        self.rename_just_started = false;
    }

    fn sync(&mut self, ctx: &egui::Context, doc: &Document) {
        let sig = (doc.title.clone(), doc.width, doc.height);
        if self.last_doc_sig.as_ref() != Some(&sig) {
            self.layer_thumbs.clear();
            self.mask_thumbs.clear();
            self.last_doc_sig = Some(sig);
        }

        self.layer_thumbs.retain(|id, _| doc.layers.iter().any(|l| l.id == *id && l.has_raster_pixels()));
        self.mask_thumbs.retain(|id, _| doc.layers.iter().any(|l| l.id == *id && l.mask.is_some()));

        for layer in &doc.layers {
            if layer.has_raster_pixels() {
                let (lw, lh) = (layer.pixels.width, layer.pixels.height);
                let needs = self
                    .layer_thumbs
                    .get(&layer.id)
                    .is_none_or(|(rev, tw, th, _)| *rev != layer.layer_rev || *tw != lw || *th != lh);
                if needs {
                    let th = layer.pixels.thumbnail_rgba(44);
                    let ci = ColorImage::from_rgba_unmultiplied([th.width as usize, th.height as usize], &th.data);
                    match self.layer_thumbs.get_mut(&layer.id) {
                        Some((rev, tw, th_d, tex)) => {
                            tex.set(ci, TextureOptions::LINEAR);
                            *rev = layer.layer_rev;
                            *tw = lw;
                            *th_d = lh;
                        }
                        None => {
                            let tex = ctx.load_texture(format!("kroma_lthumb_{}", layer.id), ci, TextureOptions::LINEAR);
                            self.layer_thumbs.insert(layer.id, (layer.layer_rev, lw, lh, tex));
                        }
                    }
                }
            }
            if let Some(ref m) = layer.mask {
                let (mw, mh) = (m.width, m.height);
                let needs = self
                    .mask_thumbs
                    .get(&layer.id)
                    .is_none_or(|(rev, tw, th, _)| *rev != layer.layer_rev || *tw != mw || *th != mh);
                if needs {
                    let mth = m.thumbnail_rgba(44);
                    let mci = ColorImage::from_rgba_unmultiplied([mth.width as usize, mth.height as usize], &mth.data);
                    match self.mask_thumbs.get_mut(&layer.id) {
                        Some((rev, tw, th_d, tex)) => {
                            tex.set(mci, TextureOptions::LINEAR);
                            *rev = layer.layer_rev;
                            *tw = mw;
                            *th_d = mh;
                        }
                        None => {
                            let tex = ctx.load_texture(format!("kroma_mthumb_{}", layer.id), mci, TextureOptions::LINEAR);
                            self.mask_thumbs.insert(layer.id, (layer.layer_rev, mw, mh, tex));
                        }
                    }
                }
            }
        }
    }
}

pub fn show_krita_layers_docker(
    ui: &mut egui::Ui,
    doc: &mut Document,
    history: &mut History,
    thumbs: &mut LayerThumbCache,
    dirty_composite: &mut bool,
    interactive_scrub: &mut bool,
    status: &mut String,
) {
    thumbs.sync(ui.ctx(), doc);

    if thumbs.dragging_layer.is_some_and(|i| i >= doc.layers.len()) {
        thumbs.dragging_layer = None;
    }

    // 1. Krita Top Bar: All 29 Blend Modes + Full-Width Opacity Slider
    if let Some(active) = doc.active_layer_mut() {
        ui.horizontal(|ui| {
            ui.add_sized(
                [48.0, 18.0],
                egui::Label::new(
                    egui::RichText::new("Blend")
                        .size(11.0)
                        .color(Color32::from_rgb(160, 178, 198)),
                ),
            );
            egui::ComboBox::from_id_salt("krita_blend_mode")
                .width((ui.available_width() - 4.0).max(120.0))
                .height(480.0)
                .selected_text(
                    egui::RichText::new(format!("⊞ {}", active.blend.label()))
                        .color(Color32::from_rgb(218, 228, 240)),
                )
                .show_ui(ui, |ui| {
                    for mode in BlendMode::ALL {
                        if ui.selectable_value(&mut active.blend, mode, mode.label()).changed() {
                            *dirty_composite = true;
                        }
                    }
                });
        });

        ui.add_space(3.0);
        let mut op_pct = active.opacity * 100.0;
        let op_resp = crate::ui_widgets::inline_full_slider(
            ui,
            "Opacity",
            48.0,
            egui::Slider::new(&mut op_pct, 0.0..=100.0).fixed_decimals(0).suffix("%"),
            None,
        );
        if op_resp.changed() {
            active.opacity = (op_pct / 100.0).clamp(0.0, 1.0);
            *dirty_composite = true;
            if ui.ctx().input(|i| i.pointer.primary_down()) {
                *interactive_scrub = true;
            }
        }
    }

    if doc.selected_layers.len() > 1 {
        ui.label(
            egui::RichText::new(format!("{} layers selected (Ctrl+G Group · Ctrl+E Merge)", doc.selected_layers.len()))
                .size(10.0)
                .color(Color32::from_rgb(110, 200, 250)),
        );
    }

    if let Some(iso_id) = doc.isolated_layer {
        let iso_name = doc
            .layers
            .iter()
            .find(|l| l.id == iso_id)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| "Layer".into());
        egui::Frame::NONE
            .fill(Color32::from_rgb(76, 56, 22))
            .stroke(Stroke::new(1.0, Color32::from_rgb(240, 185, 70)))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(6, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("👁 Isolated: {iso_name}"))
                            .size(10.5)
                            .strong()
                            .color(Color32::from_rgb(255, 225, 130)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Exit").on_hover_text("Restore full layer stack (Alt+I)").clicked() {
                            doc.clear_isolation();
                            *dirty_composite = true;
                            *status = "Exited Isolate Layer view (full layer stack restored).".into();
                        }
                    });
                });
            });
    }

    ui.separator();

    // Build visual display order: top-level items top-to-bottom, with group children nested right under each group!
    let mut display_rows: Vec<(usize, bool)> = Vec::with_capacity(doc.layers.len());
    for idx in (0..doc.layers.len()).rev() {
        let layer = &doc.layers[idx];
        if layer.parent_group.is_some() {
            continue;
        }
        display_rows.push((idx, false));
        if layer.is_group && !layer.collapsed {
            let gid = layer.id;
            for c_idx in (0..doc.layers.len()).rev() {
                if doc.layers[c_idx].parent_group == Some(gid) {
                    display_rows.push((c_idx, true));
                }
            }
        }
    }

    let list_h = (ui.available_height() - 68.0).max(90.0);
    let mods = ui.ctx().input(|i| i.modifiers);
    let pointer_pos = ui.ctx().input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()));
    let primary_down = ui.ctx().input(|i| i.pointer.primary_down());

    let mut click_action: Option<(usize, bool, bool, bool)> = None;
    let mut open_props_id: Option<u64> = None;
    let mut toggle_vis: Option<usize> = None;
    let mut toggle_iso: Option<u64> = None;
    let mut toggle_collapse: Option<usize> = None;
    let mut drop_target: Option<(usize, bool, Option<u64>)> = None;
    let mut drag_started_idx: Option<usize> = None;
    let mut start_rename: Option<(usize, u64)> = None;
    let mut commit_rename: Option<(usize, String)> = None;
    let mut cancel_rename = false;

    // Krita-standard `F2` shortcut starts inline rename on the active layer (when no other input has focus)
    if thumbs.renaming_layer_id.is_none()
        && !ui.ctx().egui_wants_keyboard_input()
        && ui.ctx().input(|i| i.key_pressed(egui::Key::F2))
    {
        if let Some(active) = doc.layers.get(doc.active_layer) {
            start_rename = Some((doc.active_layer, active.id));
        }
    }

    #[derive(Clone)]
    enum LayerCtxCmd {
        Rename(usize, u64),
        IsolateLayer(u64),
        AddPaintAbove(usize),
        AddMask(usize),
        InvertMask(usize),
        InvertColors(usize),
        RemoveMask(usize),
        AddFilter(usize, &'static str, AdjustmentSpec),
        AddFill(usize, &'static str, FillSpec),
        OpenProps(usize, u64),
        Duplicate(usize),
        GroupSelected,
        Ungroup(usize),
        Merge(usize),
        MoveUp(usize),
        MoveDown(usize),
        Delete(usize),
    }
    let mut ctx_cmd: Option<LayerCtxCmd> = None;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(list_h)
        .show(ui, |ui| {
            let full_w = ui.available_width().max(160.0);
            for (idx, is_child) in display_rows {
                let layer = &doc.layers[idx];
                let is_active = idx == doc.active_layer;
                let is_sel = doc.is_selected(idx);
                let is_dragging_this = thumbs.dragging_layer == Some(idx);
                let has_props = layer.is_adjustment() || layer.is_fill() || layer.is_file();

                let indent = if is_child { 16.0 } else { 0.0 };
                let row_w = (full_w - indent - 4.0).max(120.0);
                let row_h = 44.0;

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;

                    if indent > 0.0 {
                        let (g_rect, _) = ui.allocate_exact_size(Vec2::new(indent, row_h), Sense::hover());
                        ui.painter().line_segment(
                            [Pos2::new(g_rect.center().x, g_rect.min.y), Pos2::new(g_rect.center().x, g_rect.max.y)],
                            Stroke::new(1.0, Color32::from_rgb(78, 92, 108)),
                        );
                    }

                    // Full-width clickable + draggable hitbox!
                    let (row_rect, row_resp) = ui.allocate_exact_size(Vec2::new(row_w, row_h), Sense::click_and_drag());
                    let hovered_row = row_resp.hovered() || pointer_pos.is_some_and(|p| row_rect.contains(p));

                    let base_bg = if is_dragging_this {
                        Color32::from_rgb(56, 76, 98)
                    } else if is_active {
                        Color32::from_rgb(47, 82, 112)
                    } else if is_sel {
                        Color32::from_rgb(42, 68, 92)
                    } else if layer.is_group {
                        Color32::from_rgb(48, 53, 60)
                    } else if layer.is_adjustment() {
                        Color32::from_rgb(44, 50, 58)
                    } else if layer.is_fill() {
                        Color32::from_rgb(48, 44, 56)
                    } else if layer.is_file() {
                        Color32::from_rgb(40, 52, 54)
                    } else if idx % 2 == 0 {
                        Color32::from_rgb(42, 46, 51)
                    } else {
                        Color32::from_rgb(38, 42, 47)
                    };
                    let row_bg = if hovered_row && !is_active {
                        Color32::from_rgb(
                            base_bg.r().saturating_add(10),
                            base_bg.g().saturating_add(12),
                            base_bg.b().saturating_add(14),
                        )
                    } else {
                        base_bg
                    };

                    ui.painter().rect_filled(row_rect, CornerRadius::same(3), row_bg);
                    let border_stroke = if is_active {
                        Stroke::new(1.3, Color32::from_rgb(61, 174, 233))
                    } else if is_sel {
                        Stroke::new(1.0, Color32::from_rgb(90, 155, 200))
                    } else {
                        Stroke::new(0.5, Color32::from_rgb(56, 61, 68))
                    };
                    ui.painter().rect_stroke(row_rect, CornerRadius::same(3), border_stroke, egui::StrokeKind::Inside);

                    let mut x = row_rect.min.x + 5.0;
                    let cy = row_rect.center().y;
                    let mut sub_clicked = false;

                    // 1. Eye Visibility Button (Alt+Click toggles Isolate Layer View!)
                    let is_iso = doc.isolated_layer == Some(layer.id);
                    let eye_rect = Rect::from_center_size(Pos2::new(x + 10.0, cy), Vec2::new(20.0, 32.0));
                    let eye_resp = ui.interact(eye_rect, ui.scope_id().with(("layer_eye", layer.id)), Sense::click());
                    let eye_lbl = if is_iso {
                        "◉"
                    } else if layer.visible {
                        "👁"
                    } else {
                        "○"
                    };
                    let eye_col = if is_iso {
                        Color32::from_rgb(255, 205, 85)
                    } else if doc.isolated_layer.is_some() {
                        Color32::from_rgb(82, 88, 96)
                    } else if layer.visible {
                        Color32::from_rgb(225, 235, 245)
                    } else {
                        Color32::from_rgb(100, 108, 118)
                    };
                    ui.painter().text(eye_rect.center(), Align2::CENTER_CENTER, eye_lbl, FontId::proportional(13.0), eye_col);
                    if eye_resp.on_hover_text("Click: Toggle visibility · Alt+Click: Isolate Layer View").clicked() {
                        if mods.alt {
                            toggle_iso = Some(layer.id);
                        } else {
                            toggle_vis = Some(idx);
                        }
                        sub_clicked = true;
                    }
                    x += 23.0;

                    // 2. Layer Icon / Live Pixel Thumbnail
                    let thumb_sz = Vec2::new(36.0, 36.0);
                    if layer.is_group {
                        let chev_rect = Rect::from_center_size(Pos2::new(x + 8.0, cy), Vec2::new(18.0, 32.0));
                        let chev_resp = ui.interact(chev_rect, ui.scope_id().with(("layer_chev", layer.id)), Sense::click());
                        let chev = if layer.collapsed { "▸" } else { "▾" };
                        ui.painter().text(chev_rect.center(), Align2::CENTER_CENTER, chev, FontId::proportional(13.0), Color32::from_rgb(200, 212, 224));
                        if chev_resp.on_hover_text("Expand / Collapse Group").clicked() {
                            toggle_collapse = Some(idx);
                            sub_clicked = true;
                        }
                        x += 20.0;

                        let f_rect = Rect::from_center_size(Pos2::new(x + 14.0, cy), Vec2::new(28.0, 32.0));
                        ui.painter().text(f_rect.center(), Align2::CENTER_CENTER, "📁", FontId::proportional(17.0), Color32::from_rgb(120, 200, 250));
                        x += 32.0;
                    } else if let LayerKind::Adjustment(_) = layer.kind {
                        let b_rect = Rect::from_center_size(Pos2::new(x + thumb_sz.x * 0.5, cy), thumb_sz);
                        ui.painter().rect_filled(b_rect, 3.0, Color32::from_rgb(32, 46, 62));
                        ui.painter().rect_stroke(b_rect, 3.0, Stroke::new(1.2, Color32::from_rgb(95, 190, 245)), egui::StrokeKind::Inside);
                        ui.painter().text(b_rect.center(), Align2::CENTER_CENTER, "◐", FontId::proportional(18.0), Color32::from_rgb(130, 215, 255));
                        x += thumb_sz.x + 6.0;
                    } else if let LayerKind::Fill(ref fs) = layer.kind {
                        let b_rect = Rect::from_center_size(Pos2::new(x + thumb_sz.x * 0.5, cy), thumb_sz);
                        match *fs {
                            FillSpec::Solid { color } => {
                                ui.painter().rect_filled(b_rect, 3.0, Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]));
                            }
                            FillSpec::Gradient { color_a, color_b, transparent_b, .. } => {
                                let left = Rect::from_min_max(b_rect.min, Pos2::new(b_rect.center().x, b_rect.max.y));
                                let right = Rect::from_min_max(Pos2::new(b_rect.center().x, b_rect.min.y), b_rect.max);
                                ui.painter().rect_filled(left, 2.0, Color32::from_rgb(color_a[0], color_a[1], color_a[2]));
                                let col_r = if transparent_b {
                                    Color32::from_rgb(44, 48, 54)
                                } else {
                                    Color32::from_rgb(color_b[0], color_b[1], color_b[2])
                                };
                                ui.painter().rect_filled(right, 2.0, col_r);
                            }
                        }
                        ui.painter().rect_stroke(b_rect, 3.0, Stroke::new(1.2, Color32::from_rgb(200, 160, 255)), egui::StrokeKind::Inside);
                        x += thumb_sz.x + 6.0;
                    } else {
                        let t_rect = Rect::from_center_size(Pos2::new(x + thumb_sz.x * 0.5, cy), thumb_sz);
                        let px_selected = is_active && !doc.editing_mask;
                        ui.painter().rect_filled(t_rect, 2.0, Color32::from_rgb(28, 30, 34));
                        if let Some((_, _, _, tex)) = thumbs.layer_thumbs.get(&layer.id) {
                            let ts = tex.resolution_vec2();
                            let fit = (thumb_sz.x / ts.x.max(1.0)).min(thumb_sz.y / ts.y.max(1.0));
                            let draw_rect = Rect::from_center_size(t_rect.center(), ts * fit);
                            ui.painter().image(
                                tex.id(),
                                draw_rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                        ui.painter().rect_stroke(
                            t_rect,
                            2.0,
                            if px_selected {
                                Stroke::new(2.0, Color32::from_rgb(61, 174, 233))
                            } else if layer.is_file() {
                                Stroke::new(1.2, Color32::from_rgb(95, 215, 195))
                            } else {
                                Stroke::new(1.0, Color32::from_rgb(90, 96, 104))
                            },
                            egui::StrokeKind::Inside,
                        );
                        if layer.is_file() {
                            let badge_r = Rect::from_min_size(t_rect.max - Vec2::new(14.0, 14.0), Vec2::splat(14.0));
                            ui.painter().rect_filled(badge_r, 2.0, Color32::from_rgba_unmultiplied(18, 36, 42, 225));
                            ui.painter().text(
                                badge_r.center(),
                                Align2::CENTER_CENTER,
                                "🔗",
                                FontId::proportional(9.5),
                                Color32::from_rgb(120, 235, 210),
                            );
                        }
                        x += thumb_sz.x + 6.0;
                    }

                    // 3. Side-by-Side Live Transparency Mask Thumbnail
                    if layer.mask.is_some() {
                        let m_rect = Rect::from_center_size(Pos2::new(x + thumb_sz.x * 0.5, cy), thumb_sz);
                        let m_resp = ui.interact(m_rect, ui.scope_id().with(("layer_mask", layer.id)), Sense::click());
                        let mk_selected = is_active && doc.editing_mask;
                        ui.painter().rect_filled(m_rect, 2.0, Color32::BLACK);
                        if let Some((_, _, _, mtex)) = thumbs.mask_thumbs.get(&layer.id) {
                            let ts = mtex.resolution_vec2();
                            let fit = (thumb_sz.x / ts.x.max(1.0)).min(thumb_sz.y / ts.y.max(1.0));
                            let draw_rect = Rect::from_center_size(m_rect.center(), ts * fit);
                            ui.painter().image(
                                mtex.id(),
                                draw_rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                        ui.painter().rect_stroke(
                            m_rect,
                            2.0,
                            if mk_selected {
                                Stroke::new(2.0, Color32::from_rgb(255, 200, 90))
                            } else {
                                Stroke::new(1.0, Color32::from_rgb(130, 138, 148))
                            },
                            egui::StrokeKind::Inside,
                        );
                        if m_resp
                            .on_hover_text("Click to paint Transparency Mask (White reveals, Black hides)")
                            .clicked()
                        {
                            click_action = Some((idx, true, false, false));
                            sub_clicked = true;
                        }
                        x += thumb_sz.x + 6.0;
                    }

                    // 4. Right-Side `⚙` Properties Pop-up Button for Adjustment & Fill Layers (Krita Filter Layer UX!)
                    let mut text_right = row_rect.max.x - 6.0;
                    if has_props {
                        let gear_rect = Rect::from_center_size(Pos2::new(row_rect.max.x - 16.0, cy), Vec2::new(24.0, 26.0));
                        let gear_resp = ui.interact(gear_rect, ui.scope_id().with(("layer_gear", layer.id)), Sense::click());
                        let is_open = thumbs.props_popup_layer_id == Some(layer.id);
                        let g_bg = if is_open {
                            Color32::from_rgb(52, 118, 165)
                        } else if gear_resp.hovered() {
                            Color32::from_rgb(66, 78, 92)
                        } else {
                            Color32::from_rgb(48, 54, 62)
                        };
                        ui.painter().rect(
                            gear_rect,
                            CornerRadius::same(4),
                            g_bg,
                            Stroke::new(1.0, Color32::from_rgb(95, 175, 225)),
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().text(
                            gear_rect.center(),
                            Align2::CENTER_CENTER,
                            "⚙",
                            FontId::proportional(13.0),
                            Color32::WHITE,
                        );
                        if gear_resp
                            .on_hover_text("Open Live Layer Settings Pop-up (or double-click layer)")
                            .clicked()
                        {
                            click_action = Some((idx, false, false, false));
                            open_props_id = Some(layer.id);
                            sub_clicked = true;
                        }
                        text_right = gear_rect.min.x - 5.0;
                    }

                    // 5. Full-Width Layer Name (with Inline Double-Click / F2 Rename!) + Subtitle
                    let is_renaming = thumbs.renaming_layer_id == Some(layer.id);
                    let text_clip = Rect::from_min_max(Pos2::new(x, row_rect.min.y), Pos2::new(text_right.max(x + 20.0), row_rect.max.y));
                    let name_rect = Rect::from_min_max(
                        Pos2::new(x, row_rect.min.y + 3.0),
                        Pos2::new(text_right.max(x + 24.0), cy + 1.0),
                    );
                    if is_renaming {
                        let edit_id = ui.scope_id().with(("layer_rename_edit", layer.id));
                        let mut edit_ui = ui.new_child(egui::UiBuilder::new().max_rect(name_rect));
                        let te_resp = edit_ui.add(
                            egui::TextEdit::singleline(&mut thumbs.rename_buf)
                                .id(edit_id)
                                .desired_width((name_rect.width() - 2.0).max(40.0))
                                .font(FontId::proportional(11.5))
                                .margin(Vec2::new(4.0, 1.0)),
                        );
                        if thumbs.rename_just_started {
                            te_resp.request_focus();
                            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
                                let len = thumbs.rename_buf.chars().count();
                                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(len),
                                )));
                                state.store(ui.ctx(), edit_id);
                            }
                            thumbs.rename_just_started = false;
                        } else {
                            let enter = ui.ctx().input(|i| i.key_pressed(egui::Key::Enter));
                            let esc = ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
                            if esc {
                                cancel_rename = true;
                            } else if enter || te_resp.lost_focus() {
                                commit_rename = Some((idx, thumbs.rename_buf.clone()));
                            }
                        }
                        sub_clicked = true;
                    } else {
                        let text_painter = ui.painter().with_clip_rect(text_clip);
                        text_painter.text(
                            Pos2::new(x + 2.0, cy - 8.0),
                            Align2::LEFT_CENTER,
                            &layer.name,
                            FontId::proportional(12.0),
                            if is_sel { Color32::WHITE } else { Color32::from_rgb(218, 224, 232) },
                        );
                    }
                    let text_painter = ui.painter().with_clip_rect(text_clip);
                    let kind_tag = match &layer.kind {
                        LayerKind::Adjustment(_) => "Filter · ",
                        LayerKind::Fill(_) => "Fill · ",
                        LayerKind::File(_) => "🔗 File · ",
                        _ => "",
                    };
                    let mask_tag = if layer.mask.is_some() {
                        if is_active && doc.editing_mask { " · [MASK]" } else { " · Mask" }
                    } else {
                        ""
                    };
                    text_painter.text(
                        Pos2::new(x + 2.0, cy + 8.5),
                        Align2::LEFT_CENTER,
                        format!("{}{} · {}%{}", kind_tag, layer.blend.label(), (layer.opacity * 100.0).round() as i32, mask_tag),
                        FontId::proportional(10.0),
                        if is_active && doc.editing_mask {
                            Color32::from_rgb(255, 210, 110)
                        } else {
                            Color32::from_rgb(155, 168, 180)
                        },
                    );

                    if !sub_clicked {
                        if row_resp.double_clicked() {
                            let dbl_on_name = pointer_pos.is_some_and(|p| name_rect.contains(p));
                            click_action = Some((idx, false, false, false));
                            if has_props && !dbl_on_name {
                                open_props_id = Some(layer.id);
                            } else {
                                start_rename = Some((idx, layer.id));
                            }
                        } else if row_resp.clicked() {
                            click_action = Some((idx, false, mods.ctrl, mods.shift));
                        }
                        if row_resp.drag_started() && thumbs.renaming_layer_id.is_none() {
                            drag_started_idx = Some(idx);
                        }
                    }

                    // Krita-Style Right-Click Context Menu on EVERY Layer Row!
                    let l_id = layer.id;
                    let l_is_paint = layer.is_paint();
                    let l_has_mask = layer.mask.is_some();
                    let l_in_group = layer.is_group || layer.parent_group.is_some();
                    let can_del = doc.layers.len() > 1;
                    row_resp.context_menu(|ui| {
                        if ui.button("✏ Rename Layer… (F2)").clicked() {
                            ctx_cmd = Some(LayerCtxCmd::Rename(idx, l_id));
                            ui.close();
                        }
                        let iso_lbl = if doc.isolated_layer == Some(l_id) {
                            "✓ Exit Isolate Layer View (Alt+I)"
                        } else {
                            "◉ Isolate Layer View (Alt+I / Alt+Click Eye)"
                        };
                        if ui.button(iso_lbl).clicked() {
                            ctx_cmd = Some(LayerCtxCmd::IsolateLayer(l_id));
                            ui.close();
                        }
                        ui.separator();
                        if has_props {
                            if ui.button("⚙ Layer Settings Pop-up…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::OpenProps(idx, l_id));
                                ui.close();
                            }
                            ui.separator();
                        }
                        if l_is_paint {
                            if ui.button("◑ Invert Layer Colors (Ctrl+I)").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::InvertColors(idx));
                                ui.close();
                            }
                        }
                        if !l_has_mask {
                            if ui.button("➕ Add Transparency Mask").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddMask(idx));
                                ui.close();
                            }
                        } else {
                            if ui.button("⇄ Invert Transparency Mask (Ctrl+I)").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::InvertMask(idx));
                                ui.close();
                            }
                            if ui.button("✕ Remove Transparency Mask").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::RemoveMask(idx));
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("➕ New Paint Layer Above").clicked() {
                            ctx_cmd = Some(LayerCtxCmd::AddPaintAbove(idx));
                            ui.close();
                        }
                        ui.menu_button("◐ Add Filter Layer", |ui| {
                            if ui.button("🎬 AgX Filmic Tone & Roll-off…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "AgX Filmic Tone", AdjustmentSpec::default_agx_filmic()));
                                ui.close();
                            }
                            if ui.button("🌈 8-Hue Perceptual Color Mixer…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "8-Hue Color Mixer", AdjustmentSpec::default_color_mixer()));
                                ui.close();
                            }
                            if ui.button("🎨 ColorChecker Calibration (24-Patch)…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "ColorChecker Calibration", AdjustmentSpec::default_color_calibration()));
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("🌡 White Balance & Tint…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "White Balance & Tint", AdjustmentSpec::default_white_balance()));
                                ui.close();
                            }
                            if ui.button("Tone Curves (User Nodes)…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Tone Curves", AdjustmentSpec::default_curves()));
                                ui.close();
                            }
                            if ui.button("Exposure / Contrast…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Exposure / Contrast", AdjustmentSpec::default_exposure()));
                                ui.close();
                            }
                            if ui.button("Levels…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Levels", AdjustmentSpec::default_levels()));
                                ui.close();
                            }
                            if ui.button("Hue / Saturation…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Hue / Saturation", AdjustmentSpec::default_hue_sat()));
                                ui.close();
                            }
                            if ui.button("✨ Vibrance (Skin-Safe)…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Vibrance", AdjustmentSpec::default_vibrance()));
                                ui.close();
                            }
                            if ui.button("Color Balance…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Color Balance", AdjustmentSpec::default_color_balance()));
                                ui.close();
                            }
                            if ui.button("Black & White…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Black & White", AdjustmentSpec::default_bw()));
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("☀ Dodge (Shadows / Mid / Highlights)…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Dodge", AdjustmentSpec::default_dodge()));
                                ui.close();
                            }
                            if ui.button("🌙 Burn (Shadows / Mid / Highlights)…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Burn", AdjustmentSpec::default_burn()));
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("💧 Gaussian Blur…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Gaussian Blur", AdjustmentSpec::default_gaussian_blur()));
                                ui.close();
                            }
                            if ui.button("📷 Lens Blur (Optical Bokeh)…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Lens Blur", AdjustmentSpec::default_lens_blur()));
                                ui.close();
                            }
                            if ui.button("🌀 Liquify Warp (Non-Destructive)…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Liquify Warp", AdjustmentSpec::default_liquify()));
                                ui.close();
                            }
                            ui.separator();
                            ui.menu_button("🎞 Kinema Optics & Color", |ui| {
                                if ui.button("⚡ Kinema Color Punch (Oklab Pop / Density / Wetness)…").clicked() {
                                    ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Kinema Color Punch", AdjustmentSpec::default_kinema_color_punch()));
                                    ui.close();
                                }
                                if ui.button("🌃 Kinema Neon (Anamorphic Flares / ENR / Moods)…").clicked() {
                                    ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Kinema Neon", AdjustmentSpec::default_kinema_neon()));
                                    ui.close();
                                }
                                if ui.button("✨ Kinema Skin Tone Perfector (Fitzpatrick I–VI)…").clicked() {
                                    ctx_cmd = Some(LayerCtxCmd::AddFilter(idx, "Kinema Skin Perfector", AdjustmentSpec::default_kinema_skin_perfector()));
                                    ui.close();
                                }
                            });
                        });
                        ui.menu_button("🎨 Add Fill Layer", |ui| {
                            if ui.button("Solid Color Fill…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFill(idx, "Solid Fill", FillSpec::Solid { color: [235, 238, 242, 255] }));
                                ui.close();
                            }
                            if ui.button("Linear Gradient Fill…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFill(
                                    idx,
                                    "Gradient Fill",
                                    FillSpec::Gradient {
                                        kind: GradientKind::Linear,
                                        start: [0.5, 0.0],
                                        end: [0.5, 1.0],
                                        color_a: [20, 28, 42, 255],
                                        color_b: [230, 235, 240, 255],
                                        transparent_b: true,
                                    },
                                ));
                                ui.close();
                            }
                            if ui.button("Radial Vignette Fill…").clicked() {
                                ctx_cmd = Some(LayerCtxCmd::AddFill(
                                    idx,
                                    "Radial Vignette",
                                    FillSpec::Gradient {
                                        kind: GradientKind::Radial,
                                        start: [0.5, 0.5],
                                        end: [1.0, 0.5],
                                        color_a: [255, 255, 255, 0],
                                        color_b: [12, 14, 18, 195],
                                        transparent_b: false,
                                    },
                                ));
                                ui.close();
                            }
                        });
                        ui.separator();
                        if ui.button("Duplicate Layer").clicked() {
                            ctx_cmd = Some(LayerCtxCmd::Duplicate(idx));
                            ui.close();
                        }
                        if ui.button("Group Selected (Ctrl+G)").clicked() {
                            ctx_cmd = Some(LayerCtxCmd::GroupSelected);
                            ui.close();
                        }
                        if l_in_group && ui.button("Ungroup").clicked() {
                            ctx_cmd = Some(LayerCtxCmd::Ungroup(idx));
                            ui.close();
                        }
                        if ui.button("Merge Down / Selected / Group (Ctrl+E)").clicked() {
                            ctx_cmd = Some(LayerCtxCmd::Merge(idx));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("▲ Move Up").clicked() {
                            ctx_cmd = Some(LayerCtxCmd::MoveUp(idx));
                            ui.close();
                        }
                        if ui.button("▼ Move Down").clicked() {
                            ctx_cmd = Some(LayerCtxCmd::MoveDown(idx));
                            ui.close();
                        }
                        ui.separator();
                        if ui.add_enabled(can_del, egui::Button::new("🗑 Delete Layer(s)")).clicked() {
                            ctx_cmd = Some(LayerCtxCmd::Delete(idx));
                            ui.close();
                        }
                    });

                    // Drag-and-drop hover indicator
                    if let (Some(drag_idx), Some(pp)) = (thumbs.dragging_layer, pointer_pos) {
                        if drag_idx != idx && row_rect.contains(pp) {
                            let rel_y = (pp.y - row_rect.min.y) / row_rect.height().max(1.0);
                            let drag_is_group = doc.layers.get(drag_idx).is_some_and(|l| l.is_group);
                            if layer.is_group && !drag_is_group && (0.25..=0.75).contains(&rel_y) {
                                ui.painter().rect_stroke(
                                    row_rect,
                                    CornerRadius::same(3),
                                    Stroke::new(2.2, Color32::from_rgb(90, 225, 255)),
                                    egui::StrokeKind::Inside,
                                );
                                drop_target = Some((idx, false, Some(layer.id)));
                            } else if rel_y < 0.5 {
                                let y = row_rect.min.y;
                                ui.painter().line_segment(
                                    [Pos2::new(row_rect.min.x, y), Pos2::new(row_rect.max.x, y)],
                                    Stroke::new(2.8, Color32::from_rgb(61, 200, 255)),
                                );
                                ui.painter().circle_filled(Pos2::new(row_rect.min.x + 3.0, y), 3.5, Color32::from_rgb(61, 200, 255));
                                drop_target = Some((idx, true, None));
                            } else {
                                let y = row_rect.max.y;
                                ui.painter().line_segment(
                                    [Pos2::new(row_rect.min.x, y), Pos2::new(row_rect.max.x, y)],
                                    Stroke::new(2.8, Color32::from_rgb(61, 200, 255)),
                                );
                                ui.painter().circle_filled(Pos2::new(row_rect.min.x + 3.0, y), 3.5, Color32::from_rgb(61, 200, 255));
                                drop_target = Some((idx, false, None));
                            }
                        }
                    }
                });
                ui.add_space(2.0);
            }
        });

    // Drag-and-drop ghost chip + release commit
    if let Some(start_idx) = drag_started_idx {
        thumbs.dragging_layer = Some(start_idx);
    }
    if let Some(drag_idx) = thumbs.dragging_layer {
        if let Some(pp) = pointer_pos {
            let drag_name = doc.layers.get(drag_idx).map(|l| l.name.as_str()).unwrap_or("Layer");
            let fg = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::unique("kroma_layer_drag_ghost"),
            ));
            let chip = Rect::from_min_size(pp + Vec2::new(14.0, -12.0), Vec2::new(160.0, 24.0));
            fg.rect_filled(chip, CornerRadius::same(4), Color32::from_rgba_unmultiplied(32, 46, 62, 232));
            fg.rect_stroke(chip, CornerRadius::same(4), Stroke::new(1.2, Color32::from_rgb(61, 174, 233)), egui::StrokeKind::Inside);
            fg.text(chip.left_center() + Vec2::new(8.0, 0.0), Align2::LEFT_CENTER, format!("↕ {drag_name}"), FontId::proportional(11.0), Color32::WHITE);
        }
        if !primary_down {
            if let Some((t_idx, place_above, into_group)) = drop_target {
                let snap = doc.clone();
                if doc.reorder_layer(drag_idx, t_idx, place_above, into_group) {
                    history.push("Reorder Layer", &snap);
                    *dirty_composite = true;
                    *status = if into_group.is_some() { "Moved layer into Group.".into() } else { "Reordered layer.".into() };
                }
            }
            thumbs.dragging_layer = None;
        }
    }

    if let Some(iso_id) = toggle_iso {
        if let Some(msg) = doc.toggle_isolate_layer(iso_id) {
            *dirty_composite = true;
            *status = msg;
        }
    }
    if let Some(idx) = toggle_vis {
        if let Some(l) = doc.layers.get_mut(idx) {
            l.visible = !l.visible;
            *dirty_composite = true;
        }
    }
    if let Some(idx) = toggle_collapse {
        if let Some(l) = doc.layers.get_mut(idx) {
            l.collapsed = !l.collapsed;
        }
    }
    if let Some((idx, edit_mask, ctrl, shift)) = click_action {
        if ctrl {
            doc.toggle_select(idx);
            doc.editing_mask = false;
            *status = format!("{} layer(s) selected.", doc.selected_layers.len());
        } else if shift {
            doc.select_range_to(idx);
            doc.editing_mask = false;
            *status = format!("Selected range ({} layers).", doc.selected_layers.len());
        } else {
            doc.select_single(idx);
            doc.editing_mask = edit_mask && doc.layers.get(idx).and_then(|l| l.mask.as_ref()).is_some();
            *status = if doc.editing_mask {
                format!("Painting Transparency Mask on '{}' (X swaps White/Black).", doc.layers[idx].name)
            } else {
                format!("Selected '{}'.", doc.layers[idx].name)
            };
        }
    }
    if let Some(pid) = open_props_id {
        thumbs.props_popup_layer_id = Some(pid);
        thumbs.curve_selected_node = None;
        thumbs.curve_dragging_node = None;
    }

    // Inline Layer Rename commit / cancel / start
    if cancel_rename {
        thumbs.renaming_layer_id = None;
        thumbs.rename_buf.clear();
        thumbs.rename_just_started = false;
    } else if let Some((idx, raw_name)) = commit_rename {
        let trimmed = raw_name.trim();
        if !trimmed.is_empty() {
            if let Some(cur) = doc.layers.get(idx) {
                if cur.name != trimmed {
                    history.push("Rename Layer", doc);
                    if let Some(l) = doc.layers.get_mut(idx) {
                        l.name = trimmed.to_string();
                    }
                    doc.bump_revision();
                    *status = format!("Renamed layer to '{trimmed}'.");
                }
            }
        }
        thumbs.renaming_layer_id = None;
        thumbs.rename_buf.clear();
        thumbs.rename_just_started = false;
    }
    if let Some((idx, lid)) = start_rename {
        if let Some(name) = doc.layers.get(idx).map(|l| l.name.clone()) {
            doc.select_single(idx);
            thumbs.renaming_layer_id = Some(lid);
            thumbs.rename_buf = name;
            thumbs.rename_just_started = true;
            thumbs.dragging_layer = None;
        }
    }

    // Execute right-click Layer Context Menu action!
    if let Some(cmd) = ctx_cmd {
        match cmd {
            LayerCtxCmd::Rename(idx, lid) => {
                if let Some(name) = doc.layers.get(idx).map(|l| l.name.clone()) {
                    doc.select_single(idx);
                    thumbs.renaming_layer_id = Some(lid);
                    thumbs.rename_buf = name;
                    thumbs.rename_just_started = true;
                    thumbs.dragging_layer = None;
                }
            }
            LayerCtxCmd::IsolateLayer(lid) => {
                if let Some(msg) = doc.toggle_isolate_layer(lid) {
                    *dirty_composite = true;
                    *status = msg;
                }
            }
            LayerCtxCmd::OpenProps(idx, lid) => {
                doc.select_single(idx);
                thumbs.props_popup_layer_id = Some(lid);
                thumbs.curve_selected_node = None;
            }
            LayerCtxCmd::AddPaintAbove(idx) => {
                doc.select_single(idx);
                history.push("Add Layer", doc);
                let n = doc.layers.len() + 1;
                doc.add_layer(format!("Paint Layer {n}"), RgbaImage::new_transparent_for_depth(doc.width, doc.height, doc.depth));
                *dirty_composite = true;
                *status = "Added new Paint Layer.".into();
            }
            LayerCtxCmd::AddMask(idx) => {
                doc.select_single(idx);
                history.push("Add Transparency Mask", doc);
                let (w, h) = (doc.width, doc.height);
                if let Some(l) = doc.active_layer_mut() {
                    l.mask = Some(LayerMask::reveal_all(w, h));
                }
                doc.editing_mask = true;
                doc.bump_revision();
                *dirty_composite = true;
                *status = "Added Transparency Mask — paint Black to hide, White to reveal (X swaps)!".into();
            }
            LayerCtxCmd::InvertMask(idx) => {
                doc.select_single(idx);
                history.push("Invert Mask", doc);
                if doc.invert_active_mask() {
                    *dirty_composite = true;
                    *status = format!("Inverted Transparency Mask on '{}'.", doc.layers[idx].name);
                }
            }
            LayerCtxCmd::InvertColors(idx) => {
                doc.select_single(idx);
                doc.editing_mask = false;
                let snap = doc.clone();
                if let Some(msg) = doc.invert_active() {
                    history.push(msg, &snap);
                    *dirty_composite = true;
                    *status = format!("{msg} on '{}'.", doc.layers[idx].name);
                }
            }
            LayerCtxCmd::RemoveMask(idx) => {
                doc.select_single(idx);
                history.push("Delete Mask", doc);
                if let Some(l) = doc.active_layer_mut() {
                    l.mask = None;
                }
                doc.editing_mask = false;
                doc.bump_revision();
                *dirty_composite = true;
            }
            LayerCtxCmd::AddFilter(idx, name, spec) => {
                doc.select_single(idx);
                history.push(format!("Add {name}"), doc);
                let is_liq = matches!(spec, AdjustmentSpec::Liquify { .. });
                let ni = doc.add_adjustment_layer(name, spec);
                thumbs.props_popup_layer_id = Some(doc.layers[ni].id);
                thumbs.curve_channel = 0;
                thumbs.curve_selected_node = None;
                if is_liq {
                    thumbs.request_activate_liquify = true;
                }
                *dirty_composite = true;
                *status = if is_liq {
                    "Added Non-Destructive Liquify Filter Layer — sculpt freely on the canvas!".into()
                } else {
                    format!("Added live {name} Filter Layer.")
                };
            }
            LayerCtxCmd::AddFill(idx, name, spec) => {
                doc.select_single(idx);
                history.push(format!("Add {name}"), doc);
                let ni = doc.add_fill_layer(name, spec);
                thumbs.props_popup_layer_id = Some(doc.layers[ni].id);
                *dirty_composite = true;
                *status = format!("Added live {name} Fill Layer.");
            }
            LayerCtxCmd::Duplicate(idx) => {
                doc.select_single(idx);
                let snap = doc.clone();
                if doc.duplicate_active_layer().is_some() {
                    history.push("Duplicate Layer", &snap);
                    *dirty_composite = true;
                }
            }
            LayerCtxCmd::GroupSelected => {
                history.push("Group Layers", doc);
                let n = doc.layers.iter().filter(|l| l.is_group).count() + 1;
                doc.group_selected(format!("Layer Group {n}"));
                *dirty_composite = true;
            }
            LayerCtxCmd::Ungroup(idx) => {
                doc.select_single(idx);
                history.push("Ungroup", doc);
                doc.ungroup_active();
                *dirty_composite = true;
            }
            LayerCtxCmd::Merge(idx) => {
                if !doc.is_selected(idx) {
                    doc.select_single(idx);
                }
                let snap = doc.clone();
                if doc.merge_selected_or_down() {
                    history.push("Merge Layers", &snap);
                    *dirty_composite = true;
                    *status = "Merged layers.".into();
                }
            }
            LayerCtxCmd::MoveUp(idx) => {
                doc.select_single(idx);
                let snap = doc.clone();
                if doc.move_active_up() {
                    history.push("Move Layer Up", &snap);
                    *dirty_composite = true;
                }
            }
            LayerCtxCmd::MoveDown(idx) => {
                doc.select_single(idx);
                let snap = doc.clone();
                if doc.move_active_down() {
                    history.push("Move Layer Down", &snap);
                    *dirty_composite = true;
                }
            }
            LayerCtxCmd::Delete(idx) => {
                if !doc.is_selected(idx) {
                    doc.select_single(idx);
                }
                let snap = doc.clone();
                if doc.delete_selected_layers() {
                    history.push("Delete Layer(s)", &snap);
                    *dirty_composite = true;
                }
            }
        }
    }

    ui.separator();

    // 2. Clean Krita-Style Bottom Action Bar
    ui.horizontal_wrapped(|ui| {
        if ui.button("+").on_hover_text("Add transparent Paint Layer").clicked() {
            history.push("Add Layer", doc);
            let n = doc.layers.len() + 1;
            doc.add_layer(format!("Paint Layer {n}"), RgbaImage::new_transparent_for_depth(doc.width, doc.height, doc.depth));
            *dirty_composite = true;
            *status = "Added new Paint Layer.".into();
        }
        ui.menu_button("+Filter", |ui| {
            let mut add_adj = |name: &str, spec: AdjustmentSpec| {
                history.push(format!("Add {name}"), doc);
                let idx = doc.add_adjustment_layer(name, spec);
                thumbs.props_popup_layer_id = Some(doc.layers[idx].id);
                thumbs.curve_channel = 0;
                thumbs.curve_selected_node = None;
                *dirty_composite = true;
                *status = format!("Added live {name} Filter Layer — edit in Pop-up Window!");
            };
            if ui.button("🎬 AgX Filmic Tone & Roll-off…").clicked() {
                add_adj("AgX Filmic Tone", AdjustmentSpec::default_agx_filmic());
                ui.close();
            }
            if ui.button("🌈 8-Hue Perceptual Color Mixer…").clicked() {
                add_adj("8-Hue Color Mixer", AdjustmentSpec::default_color_mixer());
                ui.close();
            }
            if ui.button("🎨 ColorChecker Calibration (24-Patch)…").clicked() {
                add_adj("ColorChecker Calibration", AdjustmentSpec::default_color_calibration());
                ui.close();
            }
            ui.separator();
            if ui.button("🌡 White Balance & Tint…").clicked() {
                add_adj("White Balance & Tint", AdjustmentSpec::default_white_balance());
                ui.close();
            }
            if ui.button("Tone Curves (User Nodes)…").clicked() {
                add_adj("Tone Curves", AdjustmentSpec::default_curves());
                ui.close();
            }
            if ui.button("Exposure / Contrast…").clicked() {
                add_adj("Exposure / Contrast", AdjustmentSpec::default_exposure());
                ui.close();
            }
            if ui.button("Levels…").clicked() {
                add_adj("Levels", AdjustmentSpec::default_levels());
                ui.close();
            }
            if ui.button("Hue / Saturation…").clicked() {
                add_adj("Hue / Saturation", AdjustmentSpec::default_hue_sat());
                ui.close();
            }
            if ui.button("✨ Vibrance (Skin-Safe)…").clicked() {
                add_adj("Vibrance", AdjustmentSpec::default_vibrance());
                ui.close();
            }
            if ui.button("Color Balance…").clicked() {
                add_adj("Color Balance", AdjustmentSpec::default_color_balance());
                ui.close();
            }
            if ui.button("Black & White…").clicked() {
                add_adj("Black & White", AdjustmentSpec::default_bw());
                ui.close();
            }
            ui.separator();
            if ui.button("☀ Dodge (Shadows / Mid / Highlights)…").clicked() {
                add_adj("Dodge", AdjustmentSpec::default_dodge());
                ui.close();
            }
            if ui.button("🌙 Burn (Shadows / Mid / Highlights)…").clicked() {
                add_adj("Burn", AdjustmentSpec::default_burn());
                ui.close();
            }
            ui.separator();
            if ui.button("💧 Gaussian Blur…").clicked() {
                add_adj("Gaussian Blur", AdjustmentSpec::default_gaussian_blur());
                ui.close();
            }
            if ui.button("📷 Lens Blur (Optical Bokeh)…").clicked() {
                add_adj("Lens Blur", AdjustmentSpec::default_lens_blur());
                ui.close();
            }
            if ui.button("🌀 Liquify Warp (Non-Destructive)…").clicked() {
                add_adj("Liquify Warp", AdjustmentSpec::default_liquify());
                thumbs.request_activate_liquify = true;
                ui.close();
            }
            ui.separator();
            ui.menu_button("🎞 Kinema Optics & Color", |ui| {
                if ui.button("⚡ Kinema Color Punch (Oklab Pop / Density / Wetness)…").clicked() {
                    add_adj("Kinema Color Punch", AdjustmentSpec::default_kinema_color_punch());
                    ui.close();
                }
                if ui.button("🌃 Kinema Neon (Anamorphic Flares / ENR / Moods)…").clicked() {
                    add_adj("Kinema Neon", AdjustmentSpec::default_kinema_neon());
                    ui.close();
                }
                if ui.button("✨ Kinema Skin Tone Perfector (Fitzpatrick I–VI)…").clicked() {
                    add_adj("Kinema Skin Perfector", AdjustmentSpec::default_kinema_skin_perfector());
                    ui.close();
                }
            });
        });
        ui.menu_button("+Fill", |ui| {
            let mut add_fill = |name: &str, spec: FillSpec| {
                history.push(format!("Add {name}"), doc);
                let idx = doc.add_fill_layer(name, spec);
                thumbs.props_popup_layer_id = Some(doc.layers[idx].id);
                *dirty_composite = true;
                *status = format!("Added live {name} — edit in Pop-up Window!");
            };
            if ui.button("Solid Color Fill…").clicked() {
                add_fill("Solid Fill", FillSpec::Solid { color: [235, 238, 242, 255] });
                ui.close();
            }
            if ui.button("Linear Gradient Fill…").clicked() {
                add_fill(
                    "Gradient Fill",
                    FillSpec::Gradient {
                        kind: GradientKind::Linear,
                        start: [0.5, 0.0],
                        end: [0.5, 1.0],
                        color_a: [20, 28, 42, 255],
                        color_b: [230, 235, 240, 255],
                        transparent_b: true,
                    },
                );
                ui.close();
            }
            if ui.button("Radial Vignette Fill…").clicked() {
                add_fill(
                    "Radial Vignette",
                    FillSpec::Gradient {
                        kind: GradientKind::Radial,
                        start: [0.5, 0.5],
                        end: [1.0, 0.5],
                        color_a: [255, 255, 255, 0],
                        color_b: [12, 14, 18, 195],
                        transparent_b: false,
                    },
                );
                ui.close();
            }
        });
        if ui
            .button("+File")
            .on_hover_text("Add Linked File Layer (.svg, .kra, .ora, .png, .jpg, .tif, .webp, .xcf) — auto-updates when edited externally!")
            .clicked()
        {
            add_linked_file_layer_dialog(doc, history, thumbs, dirty_composite, status);
        }
        if ui.button("+Grp").on_hover_text("Group selected layers (Ctrl+G)").clicked() {
            history.push("Group Layers", doc);
            let n = doc.layers.iter().filter(|l| l.is_group).count() + 1;
            doc.group_selected(format!("Layer Group {n}"));
            *dirty_composite = true;
            *status = format!("Created Layer Group {n}.");
        }
        let in_group = doc.active_layer_ref().is_some_and(|l| l.is_group || l.parent_group.is_some());
        if in_group && ui.button("Ungrp").on_hover_text("Ungroup layers").clicked() {
            history.push("Ungroup", doc);
            doc.ungroup_active();
            *dirty_composite = true;
            *status = "Ungrouped layers.".into();
        }
        if ui.button("Dup").on_hover_text("Duplicate active layer or Group (with all children & masks)").clicked() {
            let snap = doc.clone();
            let was_group = doc.active_layer_ref().is_some_and(|l| l.is_group);
            if doc.duplicate_active_layer().is_some() {
                history.push(if was_group { "Duplicate Group" } else { "Duplicate Layer" }, &snap);
                *dirty_composite = true;
                *status = if was_group {
                    "Duplicated Layer Group with all child layers and masks.".into()
                } else {
                    "Duplicated active layer.".into()
                };
            }
        }
        let has_mask = doc.active_layer_ref().is_some_and(|l| l.mask.is_some());
        if !has_mask {
            if ui.button("+Mask").on_hover_text("Attach white Transparency Mask (works on Layers, Filters, Fills & Groups!)").clicked() {
                history.push("Add Transparency Mask", doc);
                let (w, h) = (doc.width, doc.height);
                if let Some(l) = doc.active_layer_mut() {
                    l.mask = Some(LayerMask::reveal_all(w, h));
                }
                doc.editing_mask = true;
                doc.bump_revision();
                *dirty_composite = true;
                *status = "Added Transparency Mask — paint Black to hide, White to reveal (X swaps)!".into();
            }
        } else {
            if ui.button("InvM").on_hover_text("Invert Transparency Mask").clicked() {
                history.push("Invert Mask", doc);
                if let Some(m) = doc.active_layer_mut().and_then(|l| l.mask.as_mut()) {
                    m.invert();
                }
                doc.bump_revision();
                *dirty_composite = true;
            }
            if ui.button("×Mask").on_hover_text("Remove Transparency Mask").clicked() {
                history.push("Delete Mask", doc);
                if let Some(l) = doc.active_layer_mut() {
                    l.mask = None;
                }
                doc.editing_mask = false;
                doc.bump_revision();
                *dirty_composite = true;
            }
        }
        let active_is_group = doc.active_layer_ref().is_some_and(|l| l.is_group);
        let merge_lbl = if doc.selected_layers.len() > 1 {
            "Merge Sel"
        } else if active_is_group {
            "Merge Grp"
        } else {
            "Merge"
        };
        if ui
            .button(merge_lbl)
            .on_hover_text("Merge selected layers, flatten active Group, or merge active layer down (Ctrl+E)")
            .clicked()
        {
            let snap = doc.clone();
            if doc.merge_selected_or_down() {
                history.push("Merge Layers", &snap);
                *dirty_composite = true;
                *status = format!("Completed {merge_lbl}.");
            }
        }
        if ui.button("▲").on_hover_text("Move layer or Group up").clicked() {
            let snap = doc.clone();
            if doc.move_active_up() {
                history.push("Move Layer Up", &snap);
                *dirty_composite = true;
                *status = "Moved layer up.".into();
            }
        }
        if ui.button("▼").on_hover_text("Move layer or Group down").clicked() {
            let snap = doc.clone();
            if doc.move_active_down() {
                history.push("Move Layer Down", &snap);
                *dirty_composite = true;
                *status = "Moved layer down.".into();
            }
        }
        if ui.button("🗑").on_hover_text("Delete selected layer(s)").clicked() && doc.layers.len() > 1 {
            let snap = doc.clone();
            if doc.delete_selected_layers() {
                history.push("Delete Layer(s)", &snap);
                *dirty_composite = true;
                *status = "Deleted selected layer(s).".into();
            }
        }
    });
}

/// Floating Krita-Style Non-Destructive Filter / Adjustment & Fill Layer Properties Pop-up Window!
/// Spacious, precision-sized, draggable anywhere beside the canvas, dynamically updating the image in real time!
pub fn show_layer_properties_popup(
    ctx: &egui::Context,
    doc: &mut Document,
    thumbs: &mut LayerThumbCache,
    hist_luma: &[u32; 256],
    dirty_composite: &mut bool,
    interactive_scrub: &mut bool,
    fast_scrub_preview: &mut bool,
    doc_dirty: &mut bool,
) {
    let Some(target_id) = thumbs.props_popup_layer_id else {
        return;
    };
    let Some(layer_idx) = doc.layers.iter().position(|l| l.id == target_id) else {
        thumbs.props_popup_layer_id = None;
        return;
    };
    if !doc.layers[layer_idx].is_adjustment()
        && !doc.layers[layer_idx].is_fill()
        && !doc.layers[layer_idx].is_file()
    {
        thumbs.props_popup_layer_id = None;
        return;
    }

    let win_title = match &doc.layers[layer_idx].kind {
        LayerKind::Adjustment(spec) => format!("⚙ Filter Layer — {}", spec.kind_label()),
        LayerKind::Fill(fs) => format!("🎨 Fill Layer — {}", fs.kind_label()),
        LayerKind::File(fs) => format!("🔗 Linked File Layer — {}", fs.file_name()),
        _ => "Layer Properties".into(),
    };

    let mut keep_open = true;
    let mut changed = false;
    let mut make_black_mask = false;
    let mut rerender_file = false;
    let mut rasterize_file = false;
    let mut file_status_note: Option<String> = None;
    let doc_w = doc.width;
    let doc_h = doc.height;
    let doc_depth = doc.depth;

    egui::Window::new(win_title)
        .id(egui::Id::unique("kroma_layer_props_popup"))
        .open(&mut keep_open)
        .resizable(true)
        .collapsible(false)
        .default_size([440.0, 430.0])
        .min_size([340.0, 240.0])
        .default_pos(Pos2::new(90.0, 90.0))
        .show(ctx, |ui| {
            let layer = &mut doc.layers[layer_idx];
            // Strictly stay <= window width so egui::Window NEVER auto-expands in a feedback loop!
            let inner_w = (ui.available_width() - 8.0).max(280.0);

            // Top bar: Layer Name + Live Preview Toggle
            ui.horizontal(|ui| {
                ui.label("Name:");
                ui.add(egui::TextEdit::singleline(&mut layer.name).desired_width((inner_w - 150.0).max(110.0)));
                if ui.checkbox(&mut layer.visible, "Preview").changed() {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Blend:");
                egui::ComboBox::from_id_salt("popup_layer_blend")
                    .width(136.0)
                    .height(480.0)
                    .selected_text(layer.blend.label())
                    .show_ui(ui, |ui| {
                        for m in BlendMode::ALL {
                            if ui.selectable_value(&mut layer.blend, m, m.label()).changed() {
                                changed = true;
                            }
                        }
                    });
                ui.label("Opacity:");
                ui.spacing_mut().slider_width = (inner_w - 322.0).max(60.0);
                let mut op = layer.opacity * 100.0;
                if ui.add(egui::Slider::new(&mut op, 0.0..=100.0).fixed_decimals(0).suffix("%")).changed() {
                    layer.opacity = (op / 100.0).clamp(0.0, 1.0);
                    changed = true;
                }
            });
            ui.separator();

            match &mut layer.kind {
                LayerKind::Adjustment(spec) => {
                    if show_precision_adjustment_editor(
                        ui,
                        target_id,
                        spec,
                        hist_luma,
                        &mut thumbs.curve_channel,
                        &mut thumbs.curve_dragging_node,
                        &mut thumbs.curve_selected_node,
                        &mut thumbs.mixer_band,
                        &mut thumbs.request_activate_liquify,
                        &mut thumbs.wb_pick_layer_id,
                        &mut thumbs.cc_ui,
                        inner_w,
                    ) {
                        changed = true;
                    }
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Reset Filter").clicked() {
                            *spec = match spec {
                                AdjustmentSpec::ExposureContrast { .. } => AdjustmentSpec::default_exposure(),
                                AdjustmentSpec::Curves { .. } => AdjustmentSpec::default_curves(),
                                AdjustmentSpec::Levels { .. } => AdjustmentSpec::default_levels(),
                                AdjustmentSpec::HueSaturation { .. } => AdjustmentSpec::default_hue_sat(),
                                AdjustmentSpec::WhiteBalance { .. } => AdjustmentSpec::default_white_balance(),
                                AdjustmentSpec::Vibrance { .. } => AdjustmentSpec::default_vibrance(),
                                AdjustmentSpec::ColorBalance { .. } => AdjustmentSpec::default_color_balance(),
                                AdjustmentSpec::BlackAndWhite { .. } => AdjustmentSpec::default_bw(),
                                AdjustmentSpec::Dodge { .. } => AdjustmentSpec::default_dodge(),
                                AdjustmentSpec::Burn { .. } => AdjustmentSpec::default_burn(),
                                AdjustmentSpec::GaussianBlur { .. } => AdjustmentSpec::default_gaussian_blur(),
                                AdjustmentSpec::LensBlur { .. } => AdjustmentSpec::default_lens_blur(),
                                AdjustmentSpec::AgxFilmic { .. } => AdjustmentSpec::default_agx_filmic(),
                                AdjustmentSpec::ColorMixer { .. } => AdjustmentSpec::default_color_mixer(),
                                AdjustmentSpec::ColorCalibration { .. } => AdjustmentSpec::default_color_calibration(),
                                AdjustmentSpec::Liquify { .. } => AdjustmentSpec::default_liquify(),
                                AdjustmentSpec::KinemaColorPunch { .. } => AdjustmentSpec::default_kinema_color_punch(),
                                AdjustmentSpec::KinemaNeon { .. } => AdjustmentSpec::default_kinema_neon(),
                                AdjustmentSpec::KinemaSkinPerfector { .. } => AdjustmentSpec::default_kinema_skin_perfector(),
                            };
                            thumbs.curve_selected_node = None;
                            thumbs.curve_dragging_node = None;
                            changed = true;
                        }
                        if matches!(
                            spec,
                            AdjustmentSpec::Dodge { .. }
                                | AdjustmentSpec::Burn { .. }
                                | AdjustmentSpec::GaussianBlur { .. }
                                | AdjustmentSpec::LensBlur { .. }
                                | AdjustmentSpec::Liquify { .. }
                                | AdjustmentSpec::KinemaColorPunch { .. }
                                | AdjustmentSpec::KinemaNeon { .. }
                                | AdjustmentSpec::KinemaSkinPerfector { .. }
                        ) {
                            if ui
                                .button("🎭 Mask Black (Paint Effect)")
                                .on_hover_text("Attach a black Transparency Mask and select it so you can paint white with Soft Brush to reveal this effect selectively!")
                                .clicked()
                            {
                                make_black_mask = true;
                            }
                        }
                        if matches!(spec, AdjustmentSpec::GaussianBlur { .. }) {
                            if ui
                                .small_button("✨ Orton Glow Recipe")
                                .on_hover_text("Sets Gaussian Blur 16px + Soft Light + 35% Opacity for dreamy studio Orton Glow!")
                                .clicked()
                            {
                                *spec = AdjustmentSpec::GaussianBlur { radius_px: 16.0 };
                                layer.blend = BlendMode::SoftLight;
                                layer.opacity = 0.35;
                                changed = true;
                            }
                        }
                        ui.checkbox(fast_scrub_preview, "⚡ Fast Preview")
                            .on_hover_text("Optional Performance Mode: uses a lightweight 1200px proxy while dragging sliders/curves. Leave unchecked for razor-sharp full-resolution preview!");
                    });
                }
                LayerKind::Fill(fill) => {
                    if show_precision_fill_editor(ui, fill) {
                        changed = true;
                    }
                }
                LayerKind::File(fspec) => {
                    let kind_lbl = if fspec.is_svg() { "SVG Vector (Razor-Sharp)" } else { "Linked External File" };
                    ui.label(
                        egui::RichText::new(format!(
                            "{}  ({}×{} px · {kind_lbl})",
                            fspec.file_name(),
                            fspec.source_dims[0],
                            fspec.source_dims[1]
                        ))
                        .strong()
                        .size(11.5)
                        .color(Color32::from_rgb(130, 225, 205)),
                    );
                    ui.label(
                        egui::RichText::new(&fspec.path)
                            .size(9.8)
                            .color(Color32::from_rgb(145, 158, 170)),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("↻ Reload Now").on_hover_text("Re-read the linked file from disk immediately").clicked() {
                            rerender_file = true;
                        }
                        if ui
                            .button("✏ Edit Externally")
                            .on_hover_text("Open this file in Inkscape, Krita, GIMP, or its default app (auto-reloads when you return!)")
                            .clicked()
                        {
                            if let Err(e) = mod_kra::open_file_externally(std::path::Path::new(&fspec.path)) {
                                file_status_note = Some(e);
                            }
                        }
                        if ui.button("📂 Change File…").clicked() {
                            if let Some(new_p) = rfd::FileDialog::new()
                                .set_title("Relink File Layer")
                                .add_filter(
                                    "Linked Media",
                                    &["svg", "kra", "ora", "png", "jpg", "jpeg", "tif", "tiff", "webp", "xcf", "psd"],
                                )
                                .pick_file()
                            {
                                fspec.path = new_p.display().to_string();
                                rerender_file = true;
                            }
                        }
                    });
                    ui.separator();

                    let mut sc_pct = fspec.scale * 100.0;
                    if crate::ui_widgets::full_slider_bounded(
                        ui,
                        "Scale",
                        egui::Slider::new(&mut sc_pct, 5.0..=400.0).fixed_decimals(0).suffix("%"),
                        Some(inner_w),
                    )
                    .changed()
                    {
                        fspec.scale = (sc_pct / 100.0).clamp(0.02, 8.0);
                        rerender_file = true;
                    }
                    if crate::ui_widgets::full_slider_bounded(
                        ui,
                        "Rotation",
                        egui::Slider::new(&mut fspec.angle_deg, -180.0..=180.0).fixed_decimals(1).suffix("°"),
                        Some(inner_w),
                    )
                    .changed()
                    {
                        rerender_file = true;
                    }
                    let max_ox = (doc_w as f32).max(200.0);
                    let max_oy = (doc_h as f32).max(200.0);
                    if crate::ui_widgets::full_slider_bounded(
                        ui,
                        "Offset X",
                        egui::Slider::new(&mut fspec.offset_x, -max_ox..=max_ox).fixed_decimals(0).suffix(" px"),
                        Some(inner_w),
                    )
                    .changed()
                    {
                        rerender_file = true;
                    }
                    if crate::ui_widgets::full_slider_bounded(
                        ui,
                        "Offset Y",
                        egui::Slider::new(&mut fspec.offset_y, -max_oy..=max_oy).fixed_decimals(0).suffix(" px"),
                        Some(inner_w),
                    )
                    .changed()
                    {
                        rerender_file = true;
                    }

                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("Quick Placement (Watermarks & Logos):").size(10.5).color(Color32::from_rgb(165, 180, 195)));
                    let half_w = (fspec.source_dims[0] as f32 * fspec.scale) * 0.5;
                    let half_h = (fspec.source_dims[1] as f32 * fspec.scale) * 0.5;
                    let margin = (doc_w.min(doc_h) as f32 * 0.04).max(16.0);
                    let edge_x = (doc_w as f32 * 0.5 - half_w - margin).max(0.0);
                    let edge_y = (doc_h as f32 * 0.5 - half_h - margin).max(0.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("↖ Top-Left").clicked() {
                            fspec.offset_x = -edge_x;
                            fspec.offset_y = -edge_y;
                            rerender_file = true;
                        }
                        if ui.small_button("↗ Top-Right").clicked() {
                            fspec.offset_x = edge_x;
                            fspec.offset_y = -edge_y;
                            rerender_file = true;
                        }
                        if ui.small_button("● Center").clicked() {
                            fspec.offset_x = 0.0;
                            fspec.offset_y = 0.0;
                            rerender_file = true;
                        }
                        if ui.small_button("↙ Bottom-Left").clicked() {
                            fspec.offset_x = -edge_x;
                            fspec.offset_y = edge_y;
                            rerender_file = true;
                        }
                        if ui.small_button("↘ Bottom-Right").clicked() {
                            fspec.offset_x = edge_x;
                            fspec.offset_y = edge_y;
                            rerender_file = true;
                        }
                    });

                    ui.separator();
                    ui.checkbox(&mut fspec.auto_reload, "Auto-reload when Kroma regains focus (0% idle CPU)");
                    ui.add_space(3.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button("Rasterize to Paint Layer")
                            .on_hover_text("Unlink external file and convert into a normal editable Paint Layer")
                            .clicked()
                        {
                            rasterize_file = true;
                        }
                    });
                    if let Some(ref note) = file_status_note {
                        ui.label(egui::RichText::new(note).size(10.5).color(Color32::from_rgb(255, 160, 140)));
                    }
                }
                _ => {}
            }
        });

    if rerender_file {
        if let Some(l) = doc.layers.get_mut(layer_idx) {
            if let LayerKind::File(ref mut fspec) = l.kind {
                if let Ok(new_px) = mod_kra::render_file_layer(fspec, doc_w, doc_h, doc_depth) {
                    l.pixels = new_px;
                    l.layer_rev = l.layer_rev.wrapping_add(1);
                    changed = true;
                }
            }
        }
    }
    if rasterize_file {
        if let Some(l) = doc.layers.get_mut(layer_idx) {
            l.kind = LayerKind::Paint;
            l.layer_rev = l.layer_rev.wrapping_add(1);
            thumbs.props_popup_layer_id = None;
            changed = true;
        }
    }

    if make_black_mask {
        if let Some(l) = doc.layers.get_mut(layer_idx) {
            l.mask = Some(LayerMask::hide_all(doc_w, doc_h));
            l.layer_rev = l.layer_rev.wrapping_add(1);
        }
        doc.select_single(layer_idx);
        doc.editing_mask = true;
        changed = true;
    }
    if !keep_open {
        thumbs.props_popup_layer_id = None;
        thumbs.curve_dragging_node = None;
    }
    if changed {
        *dirty_composite = true;
        *doc_dirty = true;
        // Engage the 120 FPS interactive preview (+ 140 ms automatic full-res settle) for all
        // filter parameter / Tone Curve / opacity edits so both mouse & stylus feel instantaneous!
        if !rerender_file && !rasterize_file && !make_black_mask {
            *interactive_scrub = true;
        }
    }
}

/// Spacious, precision Krita-style Filter Layer Editor (with User-Defined Node Tone Curves, AgX Filmic & 8-Hue Color Mixer!).
#[allow(clippy::too_many_arguments)]
fn show_precision_adjustment_editor(
    ui: &mut egui::Ui,
    layer_id: u64,
    spec: &mut AdjustmentSpec,
    hist_luma: &[u32; 256],
    curve_channel: &mut usize,
    dragging_node: &mut Option<usize>,
    selected_node: &mut Option<usize>,
    mixer_band: &mut usize,
    request_activate_liquify: &mut bool,
    wb_pick_layer_id: &mut Option<u64>,
    cc_ui: &mut ColorCheckerUiState,
    inner_w: f32,
) -> bool {
    let mut changed = false;
    match spec {
        AdjustmentSpec::Curves { master, luma, red, green, blue } => {
            // Channel selector tabs (Master RGB, True Luminosity, Red, Green, Blue!)
            ui.horizontal_wrapped(|ui| {
                ui.label("Channel:");
                if ui.selectable_value(curve_channel, 0, "Master").changed() {
                    *selected_node = None;
                    *dragging_node = None;
                }
                if ui.selectable_value(curve_channel, 4, egui::RichText::new("Luminosity").color(Color32::from_rgb(255, 215, 110))).changed() {
                    *selected_node = None;
                    *dragging_node = None;
                }
                if ui.selectable_value(curve_channel, 1, egui::RichText::new("Red").color(Color32::from_rgb(255, 115, 115))).changed() {
                    *selected_node = None;
                    *dragging_node = None;
                }
                if ui.selectable_value(curve_channel, 2, egui::RichText::new("Green").color(Color32::from_rgb(115, 245, 135))).changed() {
                    *selected_node = None;
                    *dragging_node = None;
                }
                if ui.selectable_value(curve_channel, 3, egui::RichText::new("Blue").color(Color32::from_rgb(120, 185, 255))).changed() {
                    *selected_node = None;
                    *dragging_node = None;
                }
            });

            // Quick Studio Curve Presets
            ui.horizontal_wrapped(|ui| {
                let target_nodes = match *curve_channel {
                    1 => &mut *red,
                    2 => &mut *green,
                    3 => &mut *blue,
                    4 => &mut *luma,
                    _ => &mut *master,
                };
                if ui.small_button("Reset Channel").clicked() {
                    *target_nodes = vec![[0.0, 0.0], [1.0, 1.0]];
                    *selected_node = None;
                    changed = true;
                }
                if ui.small_button("Soft S-Curve").clicked() {
                    *target_nodes = vec![[0.0, 0.0], [0.25, 0.21], [0.50, 0.50], [0.75, 0.79], [1.0, 1.0]];
                    *selected_node = None;
                    changed = true;
                }
                if ui.small_button("Studio Punch").clicked() {
                    *target_nodes = vec![[0.0, 0.0], [0.22, 0.16], [0.50, 0.51], [0.78, 0.85], [1.0, 1.0]];
                    *selected_node = None;
                    changed = true;
                }
                if ui.small_button("Matte Film").clicked() {
                    *target_nodes = vec![[0.0, 0.06], [0.25, 0.24], [0.75, 0.78], [1.0, 0.96]];
                    *selected_node = None;
                    changed = true;
                }
            });

            ui.add_space(4.0);

            // Fully Responsive Precision Curves Graph — reserves 96px for node bar + separator + Reset button + margin
            // so total content height is ALWAYS strictly <= window height (ZERO auto-growth creep!).
            let gw = (ui.available_width() - 4.0).max(240.0);
            let gh = (ui.available_height() - 96.0).clamp(180.0, 620.0);
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(gw, gh), Sense::click_and_drag());
            let p = ui.painter();
            p.rect_filled(rect, 4.0, Color32::from_rgb(20, 23, 28));

            // Soft Live Luma Histogram behind the curve so you can sculpt shadows/midtones/highlights accurately!
            let max_h = (4..252).map(|i| hist_luma[i]).max().unwrap_or(1).max(1) as f32;
            for k in 0..128 {
                let v = (hist_luma[k * 2] + hist_luma[k * 2 + 1]) as f32 * 0.5;
                let norm = (v / max_h).clamp(0.0, 1.0);
                let x0 = rect.min.x + (k as f32 / 128.0) * rect.width();
                let x1 = rect.min.x + ((k + 1) as f32 / 128.0) * rect.width();
                let y_top = rect.max.y - norm * (rect.height() * 0.82);
                p.rect_filled(
                    Rect::from_min_max(Pos2::new(x0, y_top), Pos2::new(x1, rect.max.y)),
                    0.0,
                    Color32::from_rgba_unmultiplied(120, 140, 165, 38),
                );
            }

            // Quarter gridlines + identity diagonal
            for k in 1..4 {
                let t = k as f32 * 0.25;
                let gx = rect.min.x + t * rect.width();
                let gy = rect.min.y + t * rect.height();
                p.line_segment([Pos2::new(gx, rect.min.y), Pos2::new(gx, rect.max.y)], Stroke::new(0.7, Color32::from_rgb(48, 54, 62)));
                p.line_segment([Pos2::new(rect.min.x, gy), Pos2::new(rect.max.x, gy)], Stroke::new(0.7, Color32::from_rgb(48, 54, 62)));
            }
            p.line_segment([rect.left_bottom(), rect.right_top()], Stroke::new(1.0, Color32::from_rgb(76, 84, 96)));

            // Ghost curves for inactive channels
            let ghost_channels: &[(usize, &Vec<[f32; 2]>, Color32)] = &[
                (0, master, Color32::from_rgba_unmultiplied(210, 220, 232, 65)),
                (4, luma, Color32::from_rgba_unmultiplied(255, 215, 110, 75)),
                (1, red, Color32::from_rgba_unmultiplied(255, 95, 95, 70)),
                (2, green, Color32::from_rgba_unmultiplied(95, 235, 115, 70)),
                (3, blue, Color32::from_rgba_unmultiplied(100, 170, 255, 70)),
            ];
            for &(ch_i, nodes, col) in ghost_channels {
                if ch_i == *curve_channel {
                    continue;
                }
                let mut pts = Vec::with_capacity(65);
                for s in 0..=64 {
                    let x = s as f32 / 64.0;
                    let y = eval_curve_nodes(nodes, x);
                    pts.push(Pos2::new(rect.min.x + x * rect.width(), rect.max.y - y * rect.height()));
                }
                p.add(egui::Shape::line(pts, Stroke::new(1.1, col)));
            }

            // Active channel mutable nodes
            let (active_nodes, active_col) = match *curve_channel {
                1 => (red, Color32::from_rgb(255, 110, 110)),
                2 => (green, Color32::from_rgb(105, 240, 130)),
                3 => (blue, Color32::from_rgb(110, 180, 255)),
                4 => (luma, Color32::from_rgb(255, 215, 110)),
                _ => (master, Color32::from_rgb(240, 246, 255)),
            };
            let to_screen = |n: [f32; 2]| Pos2::new(rect.min.x + n[0] * rect.width(), rect.max.y - n[1] * rect.height());
            let from_screen = |pt: Pos2| [
                ((pt.x - rect.min.x) / rect.width()).clamp(0.0, 1.0),
                (1.0 - (pt.y - rect.min.y) / rect.height()).clamp(0.0, 1.0),
            ];

            // 1. Hover feedback: find nearest existing node for grab/remove, or show live curve snap dot!
            let hover_pos_in_graph = resp.hover_pos().filter(|p| rect.contains(*p));
            let nearest_node = hover_pos_in_graph.and_then(|pos| {
                active_nodes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (i, (to_screen(*n) - pos).length()))
                    .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                    .filter(|&(_, d)| d <= 14.0)
                    .map(|(i, _)| i)
            });

            // 2. Right-Click an interior node -> Delete that node cleanly!
            if resp.secondary_clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    if let Some((hit_i, _)) = active_nodes
                        .iter()
                        .enumerate()
                        .filter(|&(i, _)| i > 0 && i + 1 < active_nodes.len())
                        .min_by(|(_, a), (_, b)| {
                            let da = (to_screen(**a) - pos).length_sq();
                            let db = (to_screen(**b) - pos).length_sq();
                            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                        })
                    {
                        if (to_screen(active_nodes[hit_i]) - pos).length() <= 16.0 {
                            active_nodes.remove(hit_i);
                            *selected_node = None;
                            *dragging_node = None;
                            changed = true;
                        }
                    }
                }
            }

            // 3. Delete / Backspace key removes currently selected interior node!
            if let Some(si) = *selected_node {
                if si > 0
                    && si + 1 < active_nodes.len()
                    && !ui.ctx().egui_wants_keyboard_input()
                    && ui.ctx().input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
                {
                    active_nodes.remove(si);
                    *selected_node = None;
                    *dragging_node = None;
                    changed = true;
                }
            }

            // 4. Graycard-Style Single-Click & Drag!
            //    - Click/drag near an existing node (<=14px) -> grab & drag it immediately.
            //    - Single-click anywhere else on the graph -> insert a new node AND start dragging it in one fluid motion!
            let primary_down = ui.ctx().input(|i| i.pointer.primary_down());
            let primary_pressed = ui.ctx().input(|i| i.pointer.primary_pressed());
            let pressed_on_graph = primary_pressed && hover_pos_in_graph.is_some();
            if pressed_on_graph || (resp.drag_started() && dragging_node.is_none()) {
                if let Some(pos) = resp.interact_pointer_pos().or(hover_pos_in_graph) {
                    let existing = active_nodes
                        .iter()
                        .enumerate()
                        .map(|(i, n)| (i, (to_screen(*n) - pos).length()))
                        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                    if let Some((best_i, _best_d)) = existing.filter(|&(_, d)| d <= 14.0) {
                        *selected_node = Some(best_i);
                        *dragging_node = Some(best_i);
                    } else {
                        let np = from_screen(pos);
                        // If very close in X to an existing node, grab that node instead of stacking; otherwise insert!
                        if let Some((near_x_i, _)) = active_nodes
                            .iter()
                            .enumerate()
                            .find(|(_, n)| (n[0] - np[0]).abs() < 0.022)
                        {
                            *selected_node = Some(near_x_i);
                            *dragging_node = Some(near_x_i);
                        } else if active_nodes.len() < 32 {
                            active_nodes.push(np);
                            active_nodes.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal));
                            let new_i = active_nodes.iter().position(|n| (n[0] - np[0]).abs() < 1e-4);
                            *selected_node = new_i;
                            *dragging_node = new_i;
                            changed = true;
                        }
                    }
                }
            }
            if let Some(di) = *dragging_node {
                if primary_down && di < active_nodes.len() {
                    if let Some(pos) = ui.ctx().input(|i| i.pointer.interact_pos().or_else(|| i.pointer.hover_pos())) {
                        let np = from_screen(pos);
                        let min_x = if di == 0 { 0.0 } else { (active_nodes[di - 1][0] + 0.015).min(0.98) };
                        let max_x = if di + 1 >= active_nodes.len() { 1.0 } else { (active_nodes[di + 1][0] - 0.015).max(0.02) };
                        let nx = np[0].clamp(min_x, max_x);
                        let ny = np[1].clamp(0.0, 1.0);
                        if (nx - active_nodes[di][0]).abs() > 1e-5 || (ny - active_nodes[di][1]).abs() > 1e-5 {
                            active_nodes[di][0] = nx;
                            active_nodes[di][1] = ny;
                            changed = true;
                        }
                    }
                } else {
                    *dragging_node = None;
                }
            }

            // Draw smooth Monotone Cubic active curve
            let mut curve_pts = Vec::with_capacity(97);
            for s in 0..=96 {
                let x = s as f32 / 96.0;
                let y = eval_curve_nodes(active_nodes, x);
                curve_pts.push(Pos2::new(rect.min.x + x * rect.width(), rect.max.y - y * rect.height()));
            }
            p.add(egui::Shape::line(curve_pts, Stroke::new(2.2, active_col)));

            // Subtle hover ghost dot on the curve so you can see exactly where a single-click will add a node!
            if dragging_node.is_none() && nearest_node.is_none() {
                if let Some(hp) = hover_pos_in_graph {
                    let hx = ((hp.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
                    let hy = eval_curve_nodes(active_nodes, hx);
                    let ghost_pt = to_screen([hx, hy]);
                    p.circle_stroke(
                        ghost_pt,
                        5.0,
                        Stroke::new(1.3, Color32::from_rgba_unmultiplied(120, 210, 255, 175)),
                    );
                }
            }

            // Draw user control nodes
            for (i, &n) in active_nodes.iter().enumerate() {
                let pt = to_screen(n);
                let is_sel = *selected_node == Some(i) || *dragging_node == Some(i) || nearest_node == Some(i);
                let r = if is_sel { 6.2 } else { 4.8 };
                p.circle_filled(pt, r, if is_sel { Color32::from_rgb(61, 195, 255) } else { Color32::WHITE });
                p.circle_stroke(pt, r, Stroke::new(1.5, Color32::from_rgb(24, 30, 38)));
            }
            p.rect_stroke(rect, 4.0, Stroke::new(1.0, Color32::from_rgb(76, 86, 98)), egui::StrokeKind::Inside);

            // Numeric precision readout + Remove Node button
            ui.horizontal(|ui| {
                if let Some(si) = (*selected_node).filter(|&i| i < active_nodes.len()) {
                    let n = active_nodes[si];
                    ui.label(
                        egui::RichText::new(format!(
                            "Node #{}: In {} → Out {}",
                            si + 1,
                            (n[0] * 255.0).round() as i32,
                            (n[1] * 255.0).round() as i32
                        ))
                        .size(10.5)
                        .color(Color32::from_rgb(135, 215, 255)),
                    );
                    if si > 0 && si + 1 < active_nodes.len() && ui.small_button("✕ Remove Node").clicked() {
                        active_nodes.remove(si);
                        *selected_node = None;
                        changed = true;
                    }
                } else {
                    ui.label(
                        egui::RichText::new("Click & drag anywhere to add/move node · Right-click or Delete to remove")
                            .size(10.0)
                            .color(Color32::from_rgb(155, 168, 182)),
                    );
                }
            });
        }
        AdjustmentSpec::ExposureContrast { exposure, contrast, highlights, shadows } => {
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Exposure (EV)", egui::Slider::new(exposure, -3.0..=3.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Contrast", egui::Slider::new(contrast, -1.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Highlights", egui::Slider::new(highlights, -1.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Shadows", egui::Slider::new(shadows, -1.0..=1.0), Some(inner_w)).changed();
        }
        AdjustmentSpec::Levels { in_black, gamma, in_white, out_black, out_white } => {
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Input Black", egui::Slider::new(in_black, 0.0..=0.90), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Midtone Gamma", egui::Slider::new(gamma, 0.25..=3.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Input White", egui::Slider::new(in_white, 0.10..=1.0), Some(inner_w)).changed();
            if *in_white <= *in_black + 0.02 {
                *in_white = (*in_black + 0.02).min(1.0);
            }
            ui.add_space(4.0);
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Output Black", egui::Slider::new(out_black, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Output White", egui::Slider::new(out_white, 0.0..=1.0), Some(inner_w)).changed();
        }
        AdjustmentSpec::HueSaturation { hue_deg, saturation, lightness } => {
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Hue", egui::Slider::new(hue_deg, -180.0..=180.0).suffix("°"), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Saturation", egui::Slider::new(saturation, -1.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Lightness", egui::Slider::new(lightness, -1.0..=1.0), Some(inner_w)).changed();
        }
        AdjustmentSpec::WhiteBalance { temperature, tint, preserve_luma } => {
            let kelvin = white_balance_kelvin(*temperature).round() as i32;
            let mood = if temperature.abs() < 1.5 && tint.abs() < 1.5 {
                "Neutral (D65)"
            } else if *temperature > 1.5 {
                "Warm"
            } else if *temperature < -1.5 {
                "Cool"
            } else if *tint > 1.5 {
                "Magenta"
            } else {
                "Green"
            };
            let picking = *wb_pick_layer_id == Some(layer_id);

            ui.horizontal(|ui| {
                let btn = egui::Button::new(if picking {
                    egui::RichText::new("🎯 Click Neutral Area on Canvas…").color(Color32::WHITE).strong()
                } else {
                    egui::RichText::new("🎯 Pick Neutral (Gray / White)")
                })
                .fill(if picking {
                    Color32::from_rgb(42, 138, 198)
                } else {
                    Color32::from_rgb(54, 60, 68)
                });
                if ui
                    .add(btn)
                    .on_hover_text("Click any neutral white/gray backdrop, shirt, or gray card on the photo to auto-solve Temperature & Tint (Esc to cancel)")
                    .clicked()
                {
                    *wb_pick_layer_id = if picking { None } else { Some(layer_id) };
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("≈ {kelvin} K · {mood}"))
                            .size(11.0)
                            .strong()
                            .color(Color32::from_rgb(138, 212, 250)),
                    );
                });
            });
            ui.add_space(4.0);

            // Subtle Cool Blue <-> Warm Amber visual indicator ramp
            draw_wb_gradient_strip(
                ui,
                inner_w,
                Color32::from_rgb(70, 145, 245),
                Color32::from_rgb(210, 214, 220),
                Color32::from_rgb(245, 172, 68),
                (*temperature + 100.0) / 200.0,
            );
            changed |= crate::ui_widgets::full_slider_bounded(
                ui,
                "Temperature",
                egui::Slider::new(temperature, -100.0..=100.0).fixed_decimals(1),
                Some(inner_w),
            )
            .changed();
            ui.add_space(4.0);

            // Subtle Green <-> Magenta visual indicator ramp
            draw_wb_gradient_strip(
                ui,
                inner_w,
                Color32::from_rgb(76, 205, 118),
                Color32::from_rgb(210, 214, 220),
                Color32::from_rgb(228, 92, 205),
                (*tint + 100.0) / 200.0,
            );
            changed |= crate::ui_widgets::full_slider_bounded(
                ui,
                "Tint (G ↔ M)",
                egui::Slider::new(tint, -100.0..=100.0).fixed_decimals(1),
                Some(inner_w),
            )
            .changed();

            ui.add_space(4.0);
            changed |= ui
                .checkbox(preserve_luma, "Preserve Luminance (Keep Exposure & Highlights Steady)")
                .changed();

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Presets:").size(10.5).color(Color32::from_rgb(165, 175, 188)));
                for &(lbl, t, m) in &[
                    ("Neutral", 0.0f32, 0.0f32),
                    ("Warm Portrait", 12.0, 2.0),
                    ("Golden Hour", 30.0, 4.0),
                    ("Cool Studio", -14.0, 0.0),
                    ("Fix Tungsten", -42.0, -4.0),
                    ("Fix Fluorescent", -6.0, 22.0),
                ] {
                    if ui.small_button(lbl).clicked() {
                        *temperature = t;
                        *tint = m;
                        changed = true;
                    }
                }
            });
            ui.label(
                egui::RichText::new("Linear-Light Bradford Chromatic Adaptation · Maskable & saves cleanly in .kra")
                    .size(10.0)
                    .color(Color32::from_rgb(155, 178, 198)),
            );
        }
        AdjustmentSpec::Vibrance { vibrance, saturation, protect_skin } => {
            let mut vib_pct = *vibrance * 100.0;
            if crate::ui_widgets::full_slider_bounded(ui, "Vibrance", egui::Slider::new(&mut vib_pct, -100.0..=100.0).fixed_decimals(0).suffix("%"), Some(inner_w)).changed() {
                *vibrance = (vib_pct / 100.0).clamp(-1.0, 1.0);
                changed = true;
            }
            let mut sat_pct = *saturation * 100.0;
            if crate::ui_widgets::full_slider_bounded(ui, "Saturation", egui::Slider::new(&mut sat_pct, -100.0..=100.0).fixed_decimals(0).suffix("%"), Some(inner_w)).changed() {
                *saturation = (sat_pct / 100.0).clamp(-1.0, 1.0);
                changed = true;
            }
            ui.add_space(4.0);
            changed |= ui.checkbox(protect_skin, "Protect Portrait Skin Tones").changed();
            ui.label(
                egui::RichText::new("Kroma Tip: Vibrance boosts muted tones first and protects skin & already-vivid colors from clipping.")
                    .size(10.0)
                    .color(Color32::from_rgb(160, 185, 205)),
            );
        }
        AdjustmentSpec::ColorBalance { shadows_rgb, midtones_rgb, highlights_rgb } => {
            ui.strong("Shadows (Cyan ↔ Red · Magenta ↔ Green · Yellow ↔ Blue)");
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Shadows Red", egui::Slider::new(&mut shadows_rgb[0], -0.5..=0.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Shadows Green", egui::Slider::new(&mut shadows_rgb[1], -0.5..=0.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Shadows Blue", egui::Slider::new(&mut shadows_rgb[2], -0.5..=0.5), Some(inner_w)).changed();
            ui.add_space(4.0);
            ui.strong("Midtones");
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Midtones Red", egui::Slider::new(&mut midtones_rgb[0], -0.5..=0.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Midtones Green", egui::Slider::new(&mut midtones_rgb[1], -0.5..=0.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Midtones Blue", egui::Slider::new(&mut midtones_rgb[2], -0.5..=0.5), Some(inner_w)).changed();
            ui.add_space(4.0);
            ui.strong("Highlights");
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Highlights Red", egui::Slider::new(&mut highlights_rgb[0], -0.5..=0.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Highlights Green", egui::Slider::new(&mut highlights_rgb[1], -0.5..=0.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Highlights Blue", egui::Slider::new(&mut highlights_rgb[2], -0.5..=0.5), Some(inner_w)).changed();
        }
        AdjustmentSpec::BlackAndWhite { red, yellow, green, cyan, blue, magenta } => {
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Reds", egui::Slider::new(red, -0.5..=1.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Yellows", egui::Slider::new(yellow, -0.5..=1.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Greens", egui::Slider::new(green, -0.5..=1.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Cyans", egui::Slider::new(cyan, -0.5..=1.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Blues", egui::Slider::new(blue, -0.5..=1.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Magentas", egui::Slider::new(magenta, -0.5..=1.5), Some(inner_w)).changed();
        }
        AdjustmentSpec::Dodge { range, exposure, preserve_color } => {
            ui.horizontal(|ui| {
                ui.label("Tonal Range:");
                for r in DodgeBurnRange::ALL {
                    changed |= ui.selectable_value(range, r, r.label()).changed();
                }
            });
            ui.add_space(4.0);
            let mut pct = *exposure * 100.0;
            if crate::ui_widgets::full_slider_bounded(ui, "Exposure (Power)", egui::Slider::new(&mut pct, 0.0..=100.0).fixed_decimals(0).suffix("%"), Some(inner_w)).changed() {
                *exposure = (pct / 100.0).clamp(0.0, 1.0);
                changed = true;
            }
            changed |= ui.checkbox(preserve_color, "Preserve Color Saturation (Luminance-Only Dodge)").changed();
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Kroma Tip: Click 'Mask Black' below, then paint White with Airbrush Soft to dodge eyes, cheekbones & hair non-destructively!")
                    .size(10.0)
                    .color(Color32::from_rgb(160, 185, 205)),
            );
        }
        AdjustmentSpec::Burn { range, exposure, preserve_color } => {
            ui.horizontal(|ui| {
                ui.label("Tonal Range:");
                for r in DodgeBurnRange::ALL {
                    changed |= ui.selectable_value(range, r, r.label()).changed();
                }
            });
            ui.add_space(4.0);
            let mut pct = *exposure * 100.0;
            if crate::ui_widgets::full_slider_bounded(ui, "Exposure (Power)", egui::Slider::new(&mut pct, 0.0..=100.0).fixed_decimals(0).suffix("%"), Some(inner_w)).changed() {
                *exposure = (pct / 100.0).clamp(0.0, 1.0);
                changed = true;
            }
            changed |= ui.checkbox(preserve_color, "Preserve Color Saturation (Luminance-Only Burn)").changed();
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Kroma Tip: Click 'Mask Black' below, then paint White with Airbrush Soft to sculpt shadows & deepen contrast!")
                    .size(10.0)
                    .color(Color32::from_rgb(160, 185, 205)),
            );
        }
        AdjustmentSpec::GaussianBlur { radius_px } => {
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Blur Radius", egui::Slider::new(radius_px, 0.0..=80.0).suffix(" px"), Some(inner_w)).changed();
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Subtle (2px)").clicked() { *radius_px = 2.0; changed = true; }
                if ui.small_button("Soften (8px)").clicked() { *radius_px = 8.0; changed = true; }
                if ui.small_button("Background (24px)").clicked() { *radius_px = 24.0; changed = true; }
                if ui.small_button("Heavy (50px)").clicked() { *radius_px = 50.0; changed = true; }
            });
        }
        AdjustmentSpec::LensBlur { radius_px, shape, bloom, threshold } => {
            ui.horizontal(|ui| {
                ui.label("Aperture:");
                for s in BokehShape::ALL {
                    changed |= ui.selectable_value(shape, s, s.label()).changed();
                }
            });
            ui.add_space(4.0);
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Bokeh Radius", egui::Slider::new(radius_px, 0.0..=60.0).suffix(" px"), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Specular Bloom", egui::Slider::new(bloom, 0.0..=2.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Bloom Threshold", egui::Slider::new(threshold, 0.35..=0.98), Some(inner_w)).changed();
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Portrait f/1.4").clicked() {
                    *shape = BokehShape::Circle;
                    *radius_px = 14.0;
                    *bloom = 0.75;
                    *threshold = 0.72;
                    changed = true;
                }
                if ui.small_button("6-Blade Cinema").clicked() {
                    *shape = BokehShape::Hexagon;
                    *radius_px = 22.0;
                    *bloom = 1.25;
                    *threshold = 0.68;
                    changed = true;
                }
                if ui.small_button("8-Blade Sparkle").clicked() {
                    *shape = BokehShape::Octagon;
                    *radius_px = 18.0;
                    *bloom = 1.60;
                    *threshold = 0.62;
                    changed = true;
                }
            });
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
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Look:").size(10.5).color(Color32::from_rgb(165, 180, 195)));
                if ui.small_button("Neutral Filmic").clicked() {
                    *exposure = 0.0;
                    *contrast = 1.06;
                    *shoulder = 0.50;
                    *toe = 0.20;
                    *inset = 0.45;
                    *punch = 0.04;
                    *preserve_hue = 0.80;
                    changed = true;
                }
                if ui.small_button("AgX Punchy").clicked() {
                    *exposure = 0.05;
                    *contrast = 1.24;
                    *shoulder = 0.65;
                    *toe = 0.38;
                    *inset = 0.68;
                    *punch = 0.16;
                    *preserve_hue = 0.75;
                    changed = true;
                }
                if ui.small_button("Soft Portrait").clicked() {
                    *exposure = 0.10;
                    *contrast = 0.96;
                    *shoulder = 0.72;
                    *toe = 0.12;
                    *inset = 0.52;
                    *punch = 0.02;
                    *preserve_hue = 0.90;
                    changed = true;
                }
                if ui.small_button("High-Key Glow").clicked() {
                    *exposure = 0.45;
                    *contrast = 0.92;
                    *shoulder = 0.88;
                    *toe = 0.05;
                    *inset = 0.65;
                    *punch = 0.05;
                    *preserve_hue = 0.85;
                    changed = true;
                }
            });
            ui.add_space(4.0);
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Exposure (EV)", egui::Slider::new(exposure, -3.0..=3.0).suffix(" EV"), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Filmic Contrast", egui::Slider::new(contrast, 0.50..=2.20), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Highlight Roll-off", egui::Slider::new(shoulder, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Shadow Toe", egui::Slider::new(toe, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "AgX Primary Inset", egui::Slider::new(inset, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Chroma Punch", egui::Slider::new(punch, -0.50..=0.80), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Preserve Skin Hue", egui::Slider::new(preserve_hue, 0.0..=1.0), Some(inner_w)).changed();
            ui.add_space(3.0);
            ui.label(
                egui::RichText::new("Oklab Hue-Preserving AgX: bright highlights roll cleanly to filmic white with zero harsh clipping or yellow/cyan shifts.")
                    .size(10.0)
                    .color(Color32::from_rgb(155, 180, 200)),
            );
        }
        AdjustmentSpec::ColorMixer { bands } => {
            const BAND_INFO: [(&str, Color32); 8] = [
                ("Red", Color32::from_rgb(240, 88, 88)),
                ("Orange / Skin", Color32::from_rgb(245, 165, 92)),
                ("Yellow", Color32::from_rgb(240, 220, 85)),
                ("Green", Color32::from_rgb(98, 220, 125)),
                ("Cyan", Color32::from_rgb(80, 218, 225)),
                ("Blue", Color32::from_rgb(100, 165, 250)),
                ("Purple", Color32::from_rgb(175, 125, 248)),
                ("Magenta", Color32::from_rgb(240, 105, 195)),
            ];
            let cur = (*mixer_band).min(7);
            *mixer_band = cur;

            ui.horizontal_wrapped(|ui| {
                for (i, &(name, col)) in BAND_INFO.iter().enumerate() {
                    let b = bands[i];
                    let edited = b[0].abs() > 0.1 || b[1].abs() > 0.005 || b[2].abs() > 0.005;
                    let lbl = if edited { format!("● {name}") } else { name.to_string() };
                    let sel = cur == i;
                    let text = egui::RichText::new(lbl)
                        .size(11.0)
                        .color(if sel { Color32::WHITE } else { col });
                    let btn = egui::Button::new(text)
                        .fill(if sel {
                            Color32::from_rgb(48, 76, 106)
                        } else {
                            Color32::from_rgb(38, 43, 50)
                        })
                        .stroke(Stroke::new(if sel { 1.4 } else { 0.8 }, col));
                    if ui.add(btn).clicked() {
                        *mixer_band = i;
                    }
                }
            });
            ui.add_space(6.0);

            let (b_name, b_col) = BAND_INFO[*mixer_band];
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("Editing: {b_name}"))
                        .strong()
                        .size(11.5)
                        .color(b_col),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Reset Band").clicked() {
                        bands[*mixer_band] = [0.0; 3];
                        changed = true;
                    }
                });
            });
            ui.add_space(2.0);

            let band = &mut bands[*mixer_band];
            changed |= crate::ui_widgets::full_slider_bounded(
                ui,
                "Hue Shift",
                egui::Slider::new(&mut band[0], -45.0..=45.0).fixed_decimals(1).suffix("°"),
                Some(inner_w),
            )
            .changed();
            let mut sat_pct = band[1] * 100.0;
            if crate::ui_widgets::full_slider_bounded(
                ui,
                "Saturation",
                egui::Slider::new(&mut sat_pct, -100.0..=100.0).fixed_decimals(0).suffix("%"),
                Some(inner_w),
            )
            .changed()
            {
                band[1] = (sat_pct / 100.0).clamp(-1.0, 1.0);
                changed = true;
            }
            let mut lum_pct = band[2] * 100.0;
            if crate::ui_widgets::full_slider_bounded(
                ui,
                "Luminance",
                egui::Slider::new(&mut lum_pct, -100.0..=100.0).fixed_decimals(0).suffix("%"),
                Some(inner_w),
            )
            .changed()
            {
                band[2] = (lum_pct / 100.0).clamp(-1.0, 1.0);
                changed = true;
            }
            ui.add_space(3.0);
            ui.label(
                egui::RichText::new("Oklab Perceptual Mixer: smoothly blends across adjacent hues with neutral backdrop protection & soft gamut compression.")
                    .size(10.0)
                    .color(Color32::from_rgb(155, 180, 200)),
            );
        }
        AdjustmentSpec::ColorCalibration {
            chart,
            ccm,
            strength,
            preserve_luma,
            profile_name,
            delta_e_before,
            delta_e_after,
        } => {
            if !cc_ui.presets_loaded {
                cc_ui.presets = load_color_calibration_presets();
                cc_ui.presets_loaded = true;
            }
            let grid_active = cc_ui.pick_layer_id == Some(layer_id);

            // 1. Target Chart Selector
            ui.horizontal(|ui| {
                ui.label("Chart:");
                egui::ComboBox::from_id_salt("kroma_cc_chart_sel")
                    .selected_text(chart.label())
                    .width((inner_w - 60.0).max(160.0))
                    .show_ui(ui, |ui| {
                        for c in ColorCheckerChart::ALL {
                            if ui.selectable_value(chart, c, c.label()).changed() {
                                changed = true;
                            }
                        }
                    });
            });
            ui.add_space(4.0);

            // 2. Interactive 4-Corner Chart Grid Placement & Solve Action Bar
            ui.horizontal_wrapped(|ui| {
                let grid_btn = egui::Button::new(if grid_active {
                    egui::RichText::new("✓ Hide 4-Corner Grid").color(Color32::WHITE)
                } else {
                    egui::RichText::new("🎯 Place 4-Corner Chart Grid on Canvas").strong()
                })
                .fill(if grid_active {
                    Color32::from_rgb(56, 72, 88)
                } else {
                    Color32::from_rgb(44, 118, 170)
                });
                if ui
                    .add(grid_btn)
                    .on_hover_text("Shows a draggable 4-corner perspective grid over the photo — drop corners 1–4 onto the 4 corner squares of your ColorChecker!")
                    .clicked()
                {
                    cc_ui.pick_layer_id = if grid_active { None } else { Some(layer_id) };
                }

                if grid_active {
                    let solve_btn = egui::Button::new(
                        egui::RichText::new("✨ Calibrate 24 Patches (Enter)").color(Color32::WHITE).strong(),
                    )
                    .fill(Color32::from_rgb(42, 152, 96));
                    if ui
                        .add(solve_btn)
                        .on_hover_text("Sample all 24 inner patch centers below this layer and solve the Linear-Light 3×3 Color Correction Matrix!")
                        .clicked()
                    {
                        cc_ui.request_solve = true;
                    }
                }
            });

            if grid_active {
                ui.label(
                    egui::RichText::new("Drag corners onto: 1=Dark Skin (TL) · 2=Cyan-Green (TR) · 3=Black (BR) · 4=White (BL), then click Calibrate or press Enter.")
                        .size(10.0)
                        .color(Color32::from_rgb(138, 212, 250)),
                );
            }

            // 3. Perceptual ΔE Accuracy Readout + 6×4 Split Reference vs. Calibrated Swatch Grid
            ui.add_space(4.0);
            if *delta_e_before > 0.0 || *delta_e_after > 0.0 {
                let (verdict, vcol) = if *delta_e_after <= 2.5 {
                    ("Studio Reference", Color32::from_rgb(96, 224, 148))
                } else if *delta_e_after <= 4.5 {
                    ("Excellent", Color32::from_rgb(112, 204, 248))
                } else {
                    ("Check Corner Alignment", Color32::from_rgb(248, 192, 92))
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "Accuracy:  ΔE {:.1}  →  {:.1}  ({verdict})",
                            delta_e_before, delta_e_after
                        ))
                        .size(11.0)
                        .strong()
                        .color(vcol),
                    );
                    if !profile_name.is_empty() {
                        ui.label(
                            egui::RichText::new(format!("· Profile: {profile_name}"))
                                .size(10.5)
                                .color(Color32::from_rgb(175, 190, 205)),
                        );
                    }
                });
            }

            // 6×4 Mini Swatch Comparison Grid (Top-Left = Standard Target, Bottom-Right = Calibrated Photo!)
            let refs = chart.reference_srgb_u8();
            let grid_w = inner_w.clamp(210.0, 360.0);
            let cell = ((grid_w - 14.0) / 6.0).clamp(24.0, 44.0);
            let grid_h = cell * 4.0 + 10.0;
            let (g_rect, _) = ui.allocate_exact_size(Vec2::new(cell * 6.0 + 14.0, grid_h), Sense::hover());
            let gp = ui.painter();
            gp.rect_filled(g_rect, CornerRadius::same(4), Color32::from_rgb(24, 26, 30));
            let cal_patches = cc_ui.last_patches.as_ref();
            for row in 0..4 {
                for col in 0..6 {
                    let i = row * 6 + col;
                    let r = Rect::from_min_size(
                        Pos2::new(g_rect.min.x + 2.0 + col as f32 * (cell + 2.0), g_rect.min.y + 2.0 + row as f32 * (cell + 2.0)),
                        Vec2::splat(cell - 1.0),
                    );
                    let ref_c = Color32::from_rgb(refs[i][0], refs[i][1], refs[i][2]);
                    gp.rect_filled(r, CornerRadius::same(2), ref_c);
                    if let Some((_, cal)) = cal_patches {
                        let c = Color32::from_rgb(
                            (cal[i][0].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (cal[i][1].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (cal[i][2].clamp(0.0, 1.0) * 255.0).round() as u8,
                        );
                        // Bottom-right diagonal triangle shows Calibrated output against Top-Left Standard Reference!
                        let tri = egui::Shape::convex_polygon(
                            vec![Pos2::new(r.max.x, r.min.y), r.max, Pos2::new(r.min.x, r.max.y)],
                            c,
                            Stroke::NONE,
                        );
                        gp.add(tri);
                    }
                }
            }
            if cal_patches.is_some() {
                ui.label(
                    egui::RichText::new("Top-left triangle = Reference Target · Bottom-right = Your Calibrated Shot")
                        .size(9.5)
                        .color(Color32::from_rgb(150, 165, 180)),
                );
            }

            // 4. Strength & Exposure Toggle
            ui.add_space(4.0);
            let mut str_pct = *strength * 100.0;
            if crate::ui_widgets::full_slider_bounded(
                ui,
                "Calibration Strength",
                egui::Slider::new(&mut str_pct, 0.0..=100.0).fixed_decimals(0).suffix("%"),
                Some(inner_w),
            )
            .changed()
            {
                *strength = (str_pct / 100.0).clamp(0.0, 1.0);
                changed = true;
            }
            changed |= ui
                .checkbox(preserve_luma, "Preserve Exposure / Luminance (Color Only)")
                .on_hover_text("Keeps your existing exposure steady while correcting color cast & primaries. Uncheck to also match chart brightness.")
                .changed();

            // 5. Save & Reuse Named Shoot Calibration Profiles (apply to entire portrait shoot in 1 click!)
            ui.separator();
            ui.strong("Reusable Shoot Profiles");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut cc_ui.new_profile_name)
                        .hint_text("e.g. Studio Strobe — White Backdrop")
                        .desired_width((inner_w - 118.0).max(120.0)),
                );
                if ui
                    .button("💾 Save Profile")
                    .on_hover_text("Save this calibrated 3×3 matrix so you can apply it to every photo from this lighting setup in 1 click!")
                    .clicked()
                {
                    let trimmed = cc_ui.new_profile_name.trim();
                    let name = if trimmed.is_empty() {
                        format!("{} Profile {}", chart.short_label(), cc_ui.presets.len() + 1)
                    } else {
                        trimmed.to_string()
                    };
                    cc_ui.presets.retain(|p| p.name != name);
                    cc_ui.presets.push(ColorCalibrationPreset {
                        name: name.clone(),
                        chart: *chart,
                        ccm: *ccm,
                        preserve_luma: *preserve_luma,
                        delta_e_before: *delta_e_before,
                        delta_e_after: *delta_e_after,
                    });
                    save_color_calibration_presets(&cc_ui.presets);
                    *profile_name = name;
                    cc_ui.new_profile_name.clear();
                    changed = true;
                }
            });

            if cc_ui.presets.is_empty() {
                ui.label(
                    egui::RichText::new("No saved shoot profiles yet. Calibrate one ColorChecker frame, save it here, then apply to every photo from the shoot!")
                        .size(10.0)
                        .color(Color32::from_rgb(148, 160, 174)),
                );
            } else {
                let mut remove_idx: Option<usize> = None;
                ui.horizontal_wrapped(|ui| {
                    for (pi, p) in cc_ui.presets.iter().enumerate() {
                        let is_cur = *profile_name == p.name;
                        let lbl = if p.delta_e_after > 0.0 {
                            format!("{} (ΔE {:.1})", p.name, p.delta_e_after)
                        } else {
                            p.name.clone()
                        };
                        let btn = egui::Button::new(
                            egui::RichText::new(lbl)
                                .size(10.5)
                                .color(if is_cur { Color32::WHITE } else { Color32::from_rgb(205, 222, 238) }),
                        )
                        .fill(if is_cur {
                            Color32::from_rgb(44, 118, 170)
                        } else {
                            Color32::from_rgb(46, 52, 60)
                        });
                        if ui.add(btn).clicked() {
                            *chart = p.chart;
                            *ccm = p.ccm;
                            *preserve_luma = p.preserve_luma;
                            *profile_name = p.name.clone();
                            *delta_e_before = p.delta_e_before;
                            *delta_e_after = p.delta_e_after;
                            changed = true;
                        }
                        if ui
                            .small_button("×")
                            .on_hover_text(format!("Delete saved profile '{}'", p.name))
                            .clicked()
                        {
                            remove_idx = Some(pi);
                        }
                    }
                });
                if let Some(ri) = remove_idx {
                    cc_ui.presets.remove(ri);
                    save_color_calibration_presets(&cc_ui.presets);
                }
            }
        }
        AdjustmentSpec::Liquify { gw, gh, disp, strength } => {
            let has_warp = disp.iter().any(|d| d[0].abs() > 1e-5 || d[1].abs() > 1e-5);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(
                        egui::RichText::new("🌀 Sculpt on Canvas (Liquify Tool)")
                            .strong()
                            .color(Color32::from_rgb(125, 228, 255)),
                    )
                    .clicked()
                {
                    *request_activate_liquify = true;
                }
                ui.label(
                    egui::RichText::new(if has_warp {
                        format!("Mesh {}×{} · Active Warp", gw, gh)
                    } else {
                        format!("Mesh {}×{} · Ready to Sculpt", gw, gh)
                    })
                    .size(10.5)
                    .color(Color32::from_rgb(165, 185, 205)),
                );
            });
            ui.add_space(6.0);
            let mut st_pct = *strength * 100.0;
            if crate::ui_widgets::full_slider_bounded(
                ui,
                "Warp Intensity",
                egui::Slider::new(&mut st_pct, 0.0..=200.0).fixed_decimals(0).suffix("%"),
                Some(inner_w),
            )
            .changed()
            {
                *strength = (st_pct / 100.0).clamp(0.0, 2.0);
                changed = true;
            }
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Non-Destructive Liquify: select this layer with the Liquify tool to push, pinch, bloat, twirl, or reconstruct anytime. Toggle the eye icon, lower Opacity, or paint a Transparency Mask without touching original pixels!")
                    .size(10.0)
                    .color(Color32::from_rgb(155, 180, 200)),
            );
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
        } => {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Presets:").size(10.5).color(Color32::from_rgb(165, 180, 195)));
                if ui.small_button("Pop & Sweet").clicked() {
                    *color_punch = 0.55;
                    *sub_density = 0.35;
                    *wetness = 0.25;
                    *grit = 0.0;
                    *sweetness = 0.30;
                    *protect_skin = 0.70;
                    *black_mono = 0.15;
                    *white_mono = 0.15;
                    changed = true;
                }
                if ui.small_button("Wet & Glossy").clicked() {
                    *color_punch = 0.45;
                    *sub_density = 0.50;
                    *wetness = 0.65;
                    *grit = 0.18;
                    *sweetness = -0.10;
                    *protect_skin = 0.75;
                    *black_mono = 0.40;
                    *white_mono = 0.25;
                    changed = true;
                }
                if ui.small_button("Moody Slate").clicked() {
                    *color_punch = 0.30;
                    *sub_density = 0.55;
                    *wetness = 0.45;
                    *grit = 0.30;
                    *sweetness = -0.65;
                    *protect_skin = 0.75;
                    *black_mono = 0.60;
                    *white_mono = 0.35;
                    changed = true;
                }
                if ui.small_button("Editorial Ink").clicked() {
                    *color_punch = 0.35;
                    *sub_density = 0.60;
                    *wetness = 0.0;
                    *grit = 0.0;
                    *sweetness = 0.05;
                    *protect_skin = 0.80;
                    *black_mono = 0.75;
                    *white_mono = 0.50;
                    changed = true;
                }
            });
            ui.add_space(4.0);
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Color Punch", egui::Slider::new(color_punch, 0.0..=1.5), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Subtractive Density", egui::Slider::new(sub_density, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Wetness / Gloss", egui::Slider::new(wetness, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Tactile Grit", egui::Slider::new(grit, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Moody ↔ Sweet", egui::Slider::new(sweetness, -1.0..=1.0), Some(inner_w)).changed();
            ui.separator();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Skin Protection", egui::Slider::new(protect_skin, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Black Mono", egui::Slider::new(black_mono, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "White Mono", egui::Slider::new(white_mono, 0.0..=1.0), Some(inner_w)).changed();
        }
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
        } => {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Presets:").size(10.5).color(Color32::from_rgb(165, 180, 195)));
                if ui.small_button("Neo-Tokyo 1984").clicked() {
                    *anamorphic = 0.55;
                    *flare_tint = KinemaFlareTint::CobaltBlue;
                    *flare_thresh = 0.70;
                    *flare_span = 1.10;
                    *star_filter = 0.18;
                    *prism_edge = 0.28;
                    *silver_enr = 0.30;
                    *mood = KinemaNeonMood::Tungsten800T;
                    *mood_mix = 0.55;
                    *neon_glow = 0.40;
                    *skin_guard = 0.75;
                    *black_mono = 0.45;
                    changed = true;
                }
                if ui.small_button("Chrome 1991").clicked() {
                    *anamorphic = 0.45;
                    *flare_tint = KinemaFlareTint::Cyan;
                    *flare_thresh = 0.74;
                    *flare_span = 1.05;
                    *star_filter = 0.10;
                    *prism_edge = 0.18;
                    *silver_enr = 0.65;
                    *mood = KinemaNeonMood::ColdSteel;
                    *mood_mix = 0.50;
                    *neon_glow = 0.20;
                    *skin_guard = 0.80;
                    *black_mono = 0.60;
                    changed = true;
                }
                if ui.small_button("Phosphor 1999").clicked() {
                    *anamorphic = 0.30;
                    *flare_tint = KinemaFlareTint::Cyan;
                    *flare_thresh = 0.76;
                    *flare_span = 0.90;
                    *star_filter = 0.08;
                    *prism_edge = 0.22;
                    *silver_enr = 0.45;
                    *mood = KinemaNeonMood::Phosphor1999;
                    *mood_mix = 0.60;
                    *neon_glow = 0.28;
                    *skin_guard = 0.75;
                    *black_mono = 0.50;
                    changed = true;
                }
                if ui.small_button("Midnight Neon").clicked() {
                    *anamorphic = 0.60;
                    *flare_tint = KinemaFlareTint::ElectricMagenta;
                    *flare_thresh = 0.68;
                    *flare_span = 1.20;
                    *star_filter = 0.25;
                    *prism_edge = 0.32;
                    *silver_enr = 0.22;
                    *mood = KinemaNeonMood::MidnightNeon;
                    *mood_mix = 0.58;
                    *neon_glow = 0.55;
                    *skin_guard = 0.78;
                    *black_mono = 0.55;
                    changed = true;
                }
                if ui.small_button("Pure Flares Only").clicked() {
                    *anamorphic = 0.65;
                    *flare_tint = KinemaFlareTint::Natural;
                    *flare_thresh = 0.76;
                    *flare_span = 1.05;
                    *star_filter = 0.22;
                    *prism_edge = 0.0;
                    *silver_enr = 0.0;
                    *mood = KinemaNeonMood::Off;
                    *mood_mix = 0.0;
                    *neon_glow = 0.25;
                    *skin_guard = 0.80;
                    *black_mono = 0.0;
                    changed = true;
                }
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("kroma_kinema_neon_scroll").max_height(310.0).show(ui, |ui| {
                ui.label(egui::RichText::new("80s/90s Cinema Optics").size(10.5).strong().color(Color32::from_rgb(130, 210, 250)));
                changed |= crate::ui_widgets::full_slider_bounded(ui, "Anamorphic Flare", egui::Slider::new(anamorphic, 0.0..=1.5), Some(inner_w - 14.0)).changed();
                ui.horizontal(|ui| {
                    ui.label("Flare Tint:");
                    egui::ComboBox::from_id_salt("kroma_kinema_flare_tint")
                        .selected_text(flare_tint.label())
                        .width((inner_w - 92.0).max(140.0))
                        .show_ui(ui, |ui| {
                            for t in KinemaFlareTint::ALL {
                                if ui.selectable_value(flare_tint, t, t.label()).changed() {
                                    changed = true;
                                }
                            }
                        });
                });
                changed |= crate::ui_widgets::full_slider_bounded(ui, "Flare Threshold", egui::Slider::new(flare_thresh, 0.25..=0.96), Some(inner_w - 14.0)).changed();
                changed |= crate::ui_widgets::full_slider_bounded(ui, "Flare Reach", egui::Slider::new(flare_span, 0.25..=2.0), Some(inner_w - 14.0)).changed();
                changed |= crate::ui_widgets::full_slider_bounded(ui, "4-Pt Star Filter", egui::Slider::new(star_filter, 0.0..=1.0), Some(inner_w - 14.0)).changed();
                changed |= crate::ui_widgets::full_slider_bounded(ui, "Prism Edge CA", egui::Slider::new(prism_edge, 0.0..=1.0), Some(inner_w - 14.0)).changed();
                ui.separator();
                ui.label(egui::RichText::new("Photochemical Lab & Neon").size(10.5).strong().color(Color32::from_rgb(130, 210, 250)));
                changed |= crate::ui_widgets::full_slider_bounded(ui, "Silver ENR", egui::Slider::new(silver_enr, 0.0..=1.0), Some(inner_w - 14.0)).changed();
                ui.horizontal(|ui| {
                    ui.label("Lab Mood:");
                    egui::ComboBox::from_id_salt("kroma_kinema_neon_mood")
                        .selected_text(mood.label())
                        .width((inner_w - 92.0).max(140.0))
                        .show_ui(ui, |ui| {
                            for m in KinemaNeonMood::ALL {
                                if ui.selectable_value(mood, m, m.label()).changed() {
                                    changed = true;
                                }
                            }
                        });
                });
                changed |= crate::ui_widgets::full_slider_bounded(ui, "Mood Intensity", egui::Slider::new(mood_mix, 0.0..=1.0), Some(inner_w - 14.0)).changed();
                changed |= crate::ui_widgets::full_slider_bounded(ui, "Emissive Neon Glow", egui::Slider::new(neon_glow, 0.0..=1.0), Some(inner_w - 14.0)).changed();
                changed |= crate::ui_widgets::full_slider_bounded(ui, "Skin Protection", egui::Slider::new(skin_guard, 0.0..=1.0), Some(inner_w - 14.0)).changed();
                changed |= crate::ui_widgets::full_slider_bounded(ui, "Black Mono", egui::Slider::new(black_mono, 0.0..=1.0), Some(inner_w - 14.0)).changed();
            });
        }
        AdjustmentSpec::KinemaSkinPerfector {
            tone_correct,
            warmth_rosy,
            richness,
            uniformity,
            luma_lift,
        } => {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Presets:").size(10.5).color(Color32::from_rgb(165, 180, 195)));
                if ui.small_button("Natural I-Line").clicked() {
                    *tone_correct = 0.45;
                    *warmth_rosy = 0.0;
                    *richness = 0.08;
                    *uniformity = 0.25;
                    *luma_lift = 0.0;
                    changed = true;
                }
                if ui.small_button("Warm Bronze").clicked() {
                    *tone_correct = 0.50;
                    *warmth_rosy = -0.35;
                    *richness = 0.22;
                    *uniformity = 0.30;
                    *luma_lift = 0.05;
                    changed = true;
                }
                if ui.small_button("Rosy Portrait").clicked() {
                    *tone_correct = 0.55;
                    *warmth_rosy = 0.30;
                    *richness = 0.12;
                    *uniformity = 0.35;
                    *luma_lift = 0.08;
                    changed = true;
                }
                if ui.small_button("Even & Luminous").clicked() {
                    *tone_correct = 0.65;
                    *warmth_rosy = 0.08;
                    *richness = 0.05;
                    *uniformity = 0.55;
                    *luma_lift = 0.15;
                    changed = true;
                }
            });
            ui.add_space(4.0);
            changed |= crate::ui_widgets::full_slider_bounded(ui, "I-Line Tone Correct", egui::Slider::new(tone_correct, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Bronze ↔ Rosy", egui::Slider::new(warmth_rosy, -1.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Skin Richness", egui::Slider::new(richness, -1.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Blotch Uniformity", egui::Slider::new(uniformity, 0.0..=1.0), Some(inner_w)).changed();
            changed |= crate::ui_widgets::full_slider_bounded(ui, "Face Light Lift", egui::Slider::new(luma_lift, -0.5..=0.5), Some(inner_w)).changed();
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Universal Fitzpatrick I–VI Oklab Skin Perfector: pulls yellow/green/magenta casts onto the ideal portrait I-Line while leaving backdrops & clothing untouched.")
                    .size(10.0)
                    .color(Color32::from_rgb(155, 180, 200)),
            );
        }
    }
    changed
}

fn show_precision_fill_editor(ui: &mut egui::Ui, fill: &mut FillSpec) -> bool {
    let mut changed = false;
    match fill {
        FillSpec::Solid { color } => {
            ui.horizontal(|ui| {
                ui.label("Fill Color:");
                let mut srgba = Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
                if ui.color_edit_button_srgba(&mut srgba).changed() {
                    *color = srgba.to_array();
                    changed = true;
                }
            });
        }
        FillSpec::Gradient { kind, color_a, color_b, transparent_b, .. } => {
            ui.horizontal(|ui| {
                changed |= ui.selectable_value(kind, GradientKind::Linear, "Linear").changed();
                changed |= ui.selectable_value(kind, GradientKind::Radial, "Radial").changed();
                changed |= ui.checkbox(transparent_b, "Fade to Transparent").changed();
            });
            ui.horizontal(|ui| {
                ui.label("Start Color:");
                let mut ca = Color32::from_rgba_unmultiplied(color_a[0], color_a[1], color_a[2], color_a[3]);
                if ui.color_edit_button_srgba(&mut ca).changed() {
                    *color_a = ca.to_array();
                    changed = true;
                }
                if !*transparent_b {
                    ui.label("End Color:");
                    let mut cb = Color32::from_rgba_unmultiplied(color_b[0], color_b[1], color_b[2], color_b[3]);
                    if ui.color_edit_button_srgba(&mut cb).changed() {
                        *color_b = cb.to_array();
                        changed = true;
                    }
                }
            });
            ui.label(
                egui::RichText::new("Tip: Select the Gradient Tool (G) and drag on the canvas to aim this Fill Layer live!")
                    .size(10.0)
                    .color(Color32::from_rgb(160, 175, 195)),
            );
        }
    }
    changed
}

/// Draws a sleek 6px perceptual gradient bar (Cool↔Warm or Green↔Magenta) with a live position tick!
fn draw_wb_gradient_strip(
    ui: &mut egui::Ui,
    width: f32,
    left_col: Color32,
    mid_col: Color32,
    right_col: Color32,
    norm_t: f32,
) {
    let w = width.clamp(120.0, ui.available_width().max(120.0));
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 6.0), Sense::hover());
    let p = ui.painter();
    let steps = 24usize;
    let seg_w = rect.width() / steps as f32;
    let lerp_u8 = |a: u8, b: u8, t: f32| -> u8 {
        ((a as f32) * (1.0 - t) + (b as f32) * t).round().clamp(0.0, 255.0) as u8
    };
    for i in 0..steps {
        let u = (i as f32 + 0.5) / steps as f32;
        let col = if u < 0.5 {
            let k = u * 2.0;
            Color32::from_rgb(
                lerp_u8(left_col.r(), mid_col.r(), k),
                lerp_u8(left_col.g(), mid_col.g(), k),
                lerp_u8(left_col.b(), mid_col.b(), k),
            )
        } else {
            let k = (u - 0.5) * 2.0;
            Color32::from_rgb(
                lerp_u8(mid_col.r(), right_col.r(), k),
                lerp_u8(mid_col.g(), right_col.g(), k),
                lerp_u8(mid_col.b(), right_col.b(), k),
            )
        };
        let seg = Rect::from_min_max(
            Pos2::new(rect.min.x + i as f32 * seg_w, rect.min.y),
            Pos2::new(rect.min.x + (i + 1) as f32 * seg_w + 0.5, rect.max.y),
        );
        p.rect_filled(seg, 0.0, col);
    }
    p.rect_stroke(rect, CornerRadius::same(2), Stroke::new(0.7, Color32::from_black_alpha(130)), egui::StrokeKind::Inside);
    // Center neutral marker + current value needle
    let mid_x = rect.center().x;
    p.line_segment([Pos2::new(mid_x, rect.min.y), Pos2::new(mid_x, rect.max.y)], Stroke::new(1.0, Color32::from_black_alpha(160)));
    let tx = rect.min.x + norm_t.clamp(0.0, 1.0) * rect.width();
    p.line_segment([Pos2::new(tx, rect.min.y - 1.0), Pos2::new(tx, rect.max.y + 1.0)], Stroke::new(2.0, Color32::WHITE));
}
