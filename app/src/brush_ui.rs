//! Krita-Style Brush Presets Docker + Floating `F5` Brush Settings Editor Pop-up!
//!
//! - Visual S-Stroke Brush Preset Cards (10 built-in studio presets + custom user presets saved to `~/.config/kroma/brushes/`)
//! - Floating `F5` Krita Brush Editor with live S-stroke scratchpad preview, custom `.png`/`.gbr` tip loader,
//!   interactive Stylus Pressure Curve previews, Flow vs Opacity, Scatter/Jitter, and Color Smudge controls!

use std::collections::HashMap;

use egui::{Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use kroma_core::{BrushParams, BrushTipKind};
use mod_brush::{
    list_custom_tips, load_all_presets, load_custom_tip_from_path, render_stroke_preview,
    save_custom_presets, BrushCategory, BrushPreset,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorTab {
    TipShape,
    FlowDynamics,
    ScatterJitter,
    ColorSmudge,
}

pub struct BrushEngineUi {
    pub presets: Vec<BrushPreset>,
    pub active_preset_id: String,
    pub category_filter: Option<BrushCategory>,
    pub editor_open: bool,
    editor_tab: EditorTab,
    new_preset_name: String,
    preset_thumbs: HashMap<String, TextureHandle>,
    scratchpad_tex: Option<TextureHandle>,
    last_scratch_params: Option<BrushParams>,
}

impl Default for BrushEngineUi {
    fn default() -> Self {
        let presets = load_all_presets();
        let active_preset_id = presets
            .first()
            .map(|p| p.id.clone())
            .unwrap_or_default();
        Self {
            presets,
            active_preset_id,
            category_filter: None,
            editor_open: false,
            editor_tab: EditorTab::TipShape,
            new_preset_name: "My Studio Brush".into(),
            preset_thumbs: HashMap::new(),
            scratchpad_tex: None,
            last_scratch_params: None,
        }
    }
}

/// Action returned when the user clicks a preset card so `app.rs` activates the matching tool cleanly!
#[derive(Clone, Debug)]
pub enum BrushUiAction {
    None,
    ActivatePreset {
        params: BrushParams,
        tool_id: &'static str,
        name: String,
    },
}

impl BrushEngineUi {
    fn ensure_preset_thumb(&mut self, ctx: &egui::Context, preset: &BrushPreset) -> TextureHandle {
        if let Some(tex) = self.preset_thumbs.get(&preset.id) {
            return tex.clone();
        }
        let img = render_stroke_preview(&preset.params, 132, 42);
        let ci = ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.data);
        let tex = ctx.load_texture(format!("kroma_bpre_{}", preset.id), ci, TextureOptions::LINEAR);
        self.preset_thumbs.insert(preset.id.clone(), tex.clone());
        tex
    }

    fn ensure_scratchpad(&mut self, ctx: &egui::Context, brush: &BrushParams) {
        let mut key = *brush;
        key.pressure = 1.0;
        key.source_offset = None;
        if self.last_scratch_params.as_ref() == Some(&key) && self.scratchpad_tex.is_some() {
            return;
        }
        self.last_scratch_params = Some(key);
        let img = render_stroke_preview(&key, 340, 68);
        let ci = ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.data);
        match &mut self.scratchpad_tex {
            Some(tex) => tex.set(ci, TextureOptions::LINEAR),
            None => self.scratchpad_tex = Some(ctx.load_texture("kroma_brush_scratchpad", ci, TextureOptions::LINEAR)),
        }
    }

    /// Krita-style Brush Presets Docker (`KromaTab::BrushPresets`).
    pub fn show_presets_docker(
        &mut self,
        ui: &mut egui::Ui,
        brush: &BrushParams,
        status: &mut String,
    ) -> BrushUiAction {
        let mut action = BrushUiAction::None;

        // Top Bar: Category Filter + `F5` Brush Settings Button
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.category_filter, None, "All");
            for cat in BrushCategory::ALL {
                ui.selectable_value(&mut self.category_filter, Some(cat), cat.label());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(egui::RichText::new("⚙ Edit (F5)").color(Color32::from_rgb(130, 215, 255)))
                    .on_hover_text("Open Brush Settings Editor (F5)")
                    .clicked()
                {
                    self.editor_open = !self.editor_open;
                }
            });
        });
        ui.separator();

        // Filter visible presets
        let filtered: Vec<BrushPreset> = self
            .presets
            .iter()
            .filter(|p| self.category_filter.is_none_or(|c| p.category == c))
            .cloned()
            .collect();

        let mut delete_id: Option<String> = None;

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail_w = ui.available_width().max(150.0);
                let cols = if avail_w >= 260.0 { 2usize } else { 1usize };
                let card_w = ((avail_w - (cols as f32 - 1.0) * 6.0 - 4.0) / cols as f32).max(110.0);
                let card_h = 62.0;

                for chunk in filtered.chunks(cols) {
                    ui.horizontal(|ui| {
                        for preset in chunk {
                            let is_active = self.active_preset_id == preset.id;
                            let accent = Color32::from_rgb(preset.accent[0], preset.accent[1], preset.accent[2]);
                            let tex = self.ensure_preset_thumb(ui.ctx(), preset);

                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                            let bg = if is_active {
                                Color32::from_rgb(44, 74, 102)
                            } else if resp.hovered() {
                                Color32::from_rgb(54, 60, 68)
                            } else {
                                Color32::from_rgb(38, 42, 48)
                            };
                            let stroke = if is_active {
                                Stroke::new(1.6, accent)
                            } else {
                                Stroke::new(0.8, Color32::from_rgb(60, 66, 74))
                            };
                            ui.painter().rect(rect, CornerRadius::same(4), bg, stroke, egui::StrokeKind::Inside);

                            // Stroke preview thumbnail
                            let img_rect = Rect::from_min_max(
                                rect.min + Vec2::new(3.0, 3.0),
                                Pos2::new(rect.max.x - 3.0, rect.max.y - 19.0),
                            );
                            ui.painter().image(
                                tex.id(),
                                img_rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );

                            // Preset name footer
                            ui.painter().text(
                                Pos2::new(rect.min.x + 6.0, rect.max.y - 9.5),
                                Align2::LEFT_CENTER,
                                &preset.name,
                                FontId::proportional(10.5),
                                if is_active { Color32::WHITE } else { Color32::from_rgb(208, 216, 226) },
                            );

                            // Delete button on user custom presets
                            let mut sub_del = false;
                            if preset.id.starts_with("user.") {
                                let del_r = Rect::from_center_size(Pos2::new(rect.max.x - 10.0, rect.min.y + 10.0), Vec2::splat(16.0));
                                let del_resp = ui.interact(del_r, ui.scope_id().with(("del_bpre", &preset.id)), Sense::click());
                                ui.painter().rect_filled(del_r, 3.0, Color32::from_rgba_unmultiplied(40, 24, 28, 210));
                                ui.painter().text(del_r.center(), Align2::CENTER_CENTER, "×", FontId::proportional(11.0), Color32::from_rgb(255, 130, 140));
                                if del_resp.on_hover_text("Delete custom preset").clicked() {
                                    delete_id = Some(preset.id.clone());
                                    sub_del = true;
                                }
                            }

                            if !sub_del && resp.clicked() {
                                let mut params = preset.params;
                                // Preserve current foreground color when switching presets!
                                params.color = brush.color;
                                let tool_id = if params.erase_mode {
                                    "kroma.brush.eraser"
                                } else if params.smudge_rate > 0.05 {
                                    "kroma.brush.smudge"
                                } else if preset.params.tip == BrushTipKind::HardRound {
                                    "kroma.brush.hard"
                                } else {
                                    "kroma.brush.soft"
                                };
                                self.active_preset_id = preset.id.clone();
                                action = BrushUiAction::ActivatePreset {
                                    params,
                                    tool_id,
                                    name: preset.name.clone(),
                                };
                            }
                        }
                    });
                    ui.add_space(4.0);
                }
            });

        if let Some(did) = delete_id {
            self.presets.retain(|p| p.id != did);
            self.preset_thumbs.remove(&did);
            let _ = save_custom_presets(&self.presets);
            *status = "Deleted custom brush preset.".into();
        }

        action
    }

    /// Floating Krita-Style `F5` Brush Settings Editor Pop-up Window (zero auto-growth feedback!).
    pub fn show_editor_popup(
        &mut self,
        ctx: &egui::Context,
        brush: &mut BrushParams,
        status: &mut String,
    ) {
        if !self.editor_open {
            return;
        }
        self.ensure_scratchpad(ctx, brush);

        let mut open = self.editor_open;
        egui::Window::new("🖌 Brush Settings Editor (F5)")
            .id(egui::Id::unique("kroma_brush_editor_f5"))
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_size([450.0, 490.0])
            .min_size([360.0, 340.0])
            .default_pos(Pos2::new(110.0, 80.0))
            .show(ctx, |ui| {
                let inner_w = (ui.available_width() - 8.0).max(300.0);

                // 1. Live Simulated Pressure S-Stroke Scratchpad Preview!
                if let Some(ref tex) = self.scratchpad_tex {
                    let preview_h = 68.0;
                    let (prect, _) = ui.allocate_exact_size(Vec2::new(inner_w, preview_h), Sense::hover());
                    ui.painter().image(
                        tex.id(),
                        prect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().rect_stroke(prect, CornerRadius::same(4), Stroke::new(1.0, Color32::from_rgb(72, 82, 94)), egui::StrokeKind::Inside);
                }
                ui.add_space(4.0);

                // 2. Krita-Style Category Tabs
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.editor_tab, EditorTab::TipShape, "Tip & Shape");
                    ui.selectable_value(&mut self.editor_tab, EditorTab::FlowDynamics, "Flow & Pressure");
                    ui.selectable_value(&mut self.editor_tab, EditorTab::ScatterJitter, "Scatter & Jitter");
                    ui.selectable_value(&mut self.editor_tab, EditorTab::ColorSmudge, "Color Smudge");
                });
                ui.separator();

                match self.editor_tab {
                    EditorTab::TipShape => {
                        ui.horizontal(|ui| {
                            ui.label("Tip:");
                            egui::ComboBox::from_id_salt("f5_brush_tip")
                                .width((inner_w - 190.0).max(130.0))
                                .selected_text(brush.tip.label())
                                .show_ui(ui, |ui| {
                                    for t in BrushTipKind::ALL {
                                        ui.selectable_value(&mut brush.tip, t, t.label());
                                    }
                                });
                            if ui.button("📂 Load .png / .gbr…").clicked() {
                                if let Some(path) = rfd::FileDialog::new()
                                    .set_title("Load Custom Brush Tip (.png / .gbr)")
                                    .add_filter("Brush Tips", &["gbr", "png", "jpg", "jpeg", "webp"])
                                    .pick_file()
                                {
                                    match load_custom_tip_from_path(&path) {
                                        Ok(id) => {
                                            brush.tip = BrushTipKind::Custom;
                                            brush.custom_tip_id = id;
                                            *status = format!("Loaded custom brush tip: {}", path.file_name().and_then(|s| s.to_str()).unwrap_or("Tip"));
                                        }
                                        Err(e) => *status = format!("Brush tip load failed: {e}"),
                                    }
                                }
                            }
                        });

                        if brush.tip == BrushTipKind::Custom {
                            let loaded = list_custom_tips();
                            if loaded.is_empty() {
                                ui.label(egui::RichText::new("No custom tips loaded yet — click 'Load .png / .gbr…' above!").size(10.0).color(Color32::from_rgb(255, 200, 120)));
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    for (id, name, _) in loaded {
                                        ui.selectable_value(&mut brush.custom_tip_id, id, name);
                                    }
                                });
                            }
                        }

                        ui.add_space(4.0);
                        crate::ui_widgets::full_slider_bounded(ui, "Size (px)", egui::Slider::new(&mut brush.radius, 2.0..=2500.0).logarithmic(true), Some(inner_w));
                        crate::ui_widgets::full_slider_bounded(ui, "Hardness", egui::Slider::new(&mut brush.hardness, 0.0..=1.0), Some(inner_w));
                        crate::ui_widgets::full_slider_bounded(ui, "Aspect Ratio", egui::Slider::new(&mut brush.aspect_ratio, 0.15..=1.0), Some(inner_w));
                        crate::ui_widgets::full_slider_bounded(ui, "Angle", egui::Slider::new(&mut brush.angle_deg, -180.0..=180.0).suffix("°"), Some(inner_w));
                        ui.checkbox(&mut brush.follow_direction, "Auto-Rotate Tip Along Stroke Direction (Hair / Bristles)");
                        crate::ui_widgets::full_slider_bounded(ui, "Dab Spacing", egui::Slider::new(&mut brush.spacing, 0.06..=1.8), Some(inner_w));
                        crate::ui_widgets::full_slider_bounded(ui, "Stabilizer", egui::Slider::new(&mut brush.smoothing, 0.0..=0.90), Some(inner_w));
                    }
                    EditorTab::FlowDynamics => {
                        ui.horizontal(|ui| {
                            ui.label("Paint Mode:");
                            ui.selectable_value(&mut brush.wash_mode, true, "Wash (Butter-Smooth)")
                                .on_hover_text("Wash Mode: accumulates stroke in 32-bit float with TPDF dither — zero 8-bit rings or harsh core!");
                            ui.selectable_value(&mut brush.wash_mode, false, "Build-Up (Glaze)")
                                .on_hover_text("Incremental 32-bit float glaze stacking that builds up darker as you pass over the same area.");
                        });
                        ui.add_space(2.0);
                        crate::ui_widgets::full_slider_bounded(ui, "Opacity", egui::Slider::new(&mut brush.opacity, 0.05..=1.0), Some(inner_w));
                        crate::ui_widgets::full_slider_bounded(ui, "Flow (Glaze)", egui::Slider::new(&mut brush.flow, 0.01..=1.0), Some(inner_w));
                        ui.separator();
                        ui.strong("Stylus / Tablet Pressure Dynamics");
                        ui.checkbox(&mut brush.pressure_size, "Pressure → Brush Size");
                        if brush.pressure_size {
                            crate::ui_widgets::full_slider_bounded(ui, "Size Curve γ", egui::Slider::new(&mut brush.pressure_size_gamma, 0.30..=2.80), Some(inner_w));
                            draw_pressure_curve_strip(ui, inner_w, brush.pressure_size_gamma, Color32::from_rgb(100, 200, 255), "Soft Touch ← Size Response → Firm");
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut brush.pressure_flow, "Pressure → Flow");
                            ui.checkbox(&mut brush.pressure_opacity, "Pressure → Opacity");
                        });
                        if brush.pressure_flow || brush.pressure_opacity {
                            crate::ui_widgets::full_slider_bounded(ui, "Flow Curve γ", egui::Slider::new(&mut brush.pressure_flow_gamma, 0.30..=2.80), Some(inner_w));
                            draw_pressure_curve_strip(ui, inner_w, brush.pressure_flow_gamma, Color32::from_rgb(255, 205, 110), "Soft Touch ← Flow Response → Firm");
                        }
                    }
                    EditorTab::ScatterJitter => {
                        crate::ui_widgets::full_slider_bounded(ui, "Scatter", egui::Slider::new(&mut brush.scatter, 0.0..=2.0), Some(inner_w));
                        crate::ui_widgets::full_slider_bounded(ui, "Size Jitter", egui::Slider::new(&mut brush.size_jitter, 0.0..=0.80), Some(inner_w));
                        crate::ui_widgets::full_slider_bounded(ui, "Flow Jitter", egui::Slider::new(&mut brush.opacity_jitter, 0.0..=0.80), Some(inner_w));
                        crate::ui_widgets::full_slider_bounded(ui, "Angle Jitter", egui::Slider::new(&mut brush.angle_jitter, 0.0..=1.0), Some(inner_w));
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("Tip: Combine Skin Pore Texture + 35% Scatter + 100% Angle Jitter for natural organic skin texture!")
                                .size(10.0)
                                .color(Color32::from_rgb(155, 170, 185)),
                        );
                    }
                    EditorTab::ColorSmudge => {
                        ui.horizontal(|ui| {
                            if ui.small_button("Pure Smudge (Default)").clicked() {
                                brush.smudge_rate = 0.88;
                                brush.color_rate = 0.0;
                                brush.erase_mode = false;
                            }
                            if ui.small_button("Wet Paint Blend").clicked() {
                                brush.smudge_rate = 0.65;
                                brush.color_rate = 0.25;
                                brush.erase_mode = false;
                            }
                            if ui.small_button("Normal Paint").clicked() {
                                brush.smudge_rate = 0.0;
                                brush.color_rate = 1.0;
                                brush.erase_mode = false;
                            }
                        });
                        ui.add_space(4.0);
                        crate::ui_widgets::full_slider_bounded(ui, "Smudge Rate", egui::Slider::new(&mut brush.smudge_rate, 0.0..=0.96), Some(inner_w));
                        crate::ui_widgets::full_slider_bounded(ui, "Color Mix Rate", egui::Slider::new(&mut brush.color_rate, 0.0..=1.0), Some(inner_w));
                        ui.checkbox(&mut brush.erase_mode, "Eraser Mode (subtracts alpha / hides mask)");
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("Smudge Rate > 0 picks up canvas pixels smoothly (0% Color Rate = pure Krita Color Smudge!).")
                                .size(10.0)
                                .color(Color32::from_rgb(145, 220, 205)),
                        );
                    }
                }

                ui.separator();

                // 3. Save Custom Preset Footer
                ui.horizontal(|ui| {
                    ui.label("Preset:");
                    ui.add(egui::TextEdit::singleline(&mut self.new_preset_name).desired_width((inner_w - 175.0).max(100.0)));
                    if ui.button("💾 Save Preset").clicked() {
                        let name = self.new_preset_name.trim();
                        if !name.is_empty() {
                            let id = format!(
                                "user.{}",
                                std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_millis())
                                    .unwrap_or(1)
                            );
                            let tip_path = if brush.tip == BrushTipKind::Custom && brush.custom_tip_id > 0 {
                                list_custom_tips()
                                    .into_iter()
                                    .find(|(tid, _, _)| *tid == brush.custom_tip_id)
                                    .map(|(_, _, p)| p)
                            } else {
                                None
                            };
                            let preset = BrushPreset {
                                id: id.clone(),
                                name: name.to_string(),
                                category: BrushCategory::Custom,
                                accent: [145, 205, 255],
                                params: *brush,
                                custom_tip_path: tip_path,
                            };
                            self.presets.push(preset);
                            self.active_preset_id = id;
                            match save_custom_presets(&self.presets) {
                                Ok(_) => *status = format!("Saved custom brush preset '{name}'!"),
                                Err(e) => *status = e,
                            }
                        }
                    }
                });
            });
        self.editor_open = open;
    }
}

fn draw_pressure_curve_strip(ui: &mut egui::Ui, width: f32, gamma: f32, col: Color32, caption: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.min(340.0), 42.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 3.0, Color32::from_rgb(22, 26, 32));
    p.line_segment([rect.left_bottom(), rect.right_top()], Stroke::new(0.8, Color32::from_rgb(65, 74, 86)));
    let mut pts = Vec::with_capacity(33);
    for k in 0..=32 {
        let x = k as f32 / 32.0;
        let y = x.powf(gamma.clamp(0.25, 3.5));
        pts.push(Pos2::new(rect.min.x + x * rect.width(), rect.max.y - y * rect.height()));
    }
    p.add(egui::Shape::line(pts, Stroke::new(1.8, col)));
    p.text(
        rect.left_top() + Vec2::new(6.0, 8.0),
        Align2::LEFT_CENTER,
        caption,
        FontId::proportional(9.0),
        Color32::from_rgb(155, 168, 182),
    );
    p.rect_stroke(rect, 3.0, Stroke::new(0.8, Color32::from_rgb(62, 70, 80)), egui::StrokeKind::Inside);
}
