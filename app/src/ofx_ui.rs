//! OpenFX 1.4 Host Studio Docker UI!
//!
//! - Lazy zero-overhead scan (discovers all compatible plugins in `/usr/OFX/Plugins`, `~/.local/share/kroma/ofx`, or user folder)
//! - Dynamic category filter pills generated purely from installed plugin groups
//! - Dynamic OpenFX parameter UI: Groups, Double/Int Sliders, Choices, Booleans, RGB/RGBA Color Pickers,
//!   Double2D XY coordinates, Directory/File Browse strings, and live PushButton callbacks!
//! - 100% Non-Blocking background preview (~960px) and full-resolution 16/32-bit float Apply as New Layer!

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use egui::{Color32, RichText, Ui};
use kroma_core::RgbaImage;
use mod_ofx::{OfxConfig, OfxInstance, OfxPluginInfo, OfxUiParam, OfxUiParamValue};

pub enum OfxRenderOutcome {
    PreviewReady {
        plugin_label: String,
        img: RgbaImage,
    },
    FullReady {
        plugin_label: String,
        img: RgbaImage,
    },
    Error(String),
}

pub enum OfxUiAction {
    None,
    RequestPreview,
    RequestApplyFull,
    CancelPreview,
}

pub struct OfxUiState {
    pub config: OfxConfig,
    pub scanned: bool,
    pub catalog: Vec<OfxPluginInfo>,
    /// Dynamic group filter (`None` = All installed plugins; `Some(group)` = exact OFX grouping).
    pub group_filter: Option<String>,
    pub selected_idx: Option<usize>,
    pub active_instance: Option<Arc<Mutex<OfxInstance>>>,
    pub cached_params: Vec<OfxUiParam>,
    pub live_preview_enabled: bool,
    pub preview_dirty: bool,
    pub busy_label: Option<String>,
    pub rx: Option<Receiver<OfxRenderOutcome>>,
    pub cached_small_src: Option<(u64, u64, RgbaImage)>,
    pub group_open_overrides: HashMap<String, bool>,
    /// Hide temporal video-only OFX plugins (stabilizers, optical-flow retimers, etc.) by default in still photography!
    pub show_video_only: bool,
}

fn is_video_only_ofx(p: &OfxPluginInfo) -> bool {
    let hay = format!("{} {} {}", p.identifier, p.label, p.grouping).to_ascii_lowercase();
    hay.contains("stabiliz")
        || hay.contains("lightflow")
        || hay.contains("resolveflow")
        || hay.contains("retime")
        || hay.contains("optical flow")
        || hay.contains("opticalflow")
        || hay.contains("deflicker")
        || hay.contains("deinterlac")
        || hay.contains("motion blur")
        || hay.contains("inanimate")
}

impl OfxUiState {
    pub fn new() -> Self {
        Self {
            config: mod_ofx::load_config(),
            scanned: false,
            catalog: Vec::new(),
            group_filter: None,
            selected_idx: None,
            active_instance: None,
            cached_params: Vec::new(),
            live_preview_enabled: false,
            preview_dirty: false,
            busy_label: None,
            rx: None,
            cached_small_src: None,
            group_open_overrides: HashMap::new(),
            show_video_only: false,
        }
    }

    pub fn ensure_scanned(&mut self, status: &mut String) {
        if self.scanned {
            return;
        }
        self.rescan(status);
    }

    pub fn rescan(&mut self, status: &mut String) {
        self.catalog = mod_ofx::scan_ofx_plugins(&self.config);
        self.scanned = true;
        let total = self.catalog.len();
        if total > 0 {
            let photo_count = self.catalog.iter().filter(|p| !is_video_only_ofx(p)).count();
            *status = format!("OpenFX 1.4 Host ready: {photo_count} photo-ready plugin(s) ({total} total).");
            if self.selected_idx.is_none() {
                let first_idx = self
                    .catalog
                    .iter()
                    .position(|p| self.show_video_only || !is_video_only_ofx(p))
                    .unwrap_or(0);
                self.select_plugin(first_idx, status);
            }
        } else {
            *status = "No OpenFX plugins found — set a folder in Settings → Choose OpenFX Plugins Folder…".into();
        }
    }

    pub fn select_plugin(&mut self, idx: usize, status: &mut String) {
        let Some(info) = self.catalog.get(idx).cloned() else {
            return;
        };
        if self.selected_idx == Some(idx) && self.active_instance.is_some() {
            return;
        }
        match OfxInstance::create(&info) {
            Ok(inst) => {
                self.cached_params = inst.ui_params();
                self.group_open_overrides.clear();
                self.active_instance = Some(Arc::new(Mutex::new(inst)));
                self.selected_idx = Some(idx);
                self.preview_dirty = self.live_preview_enabled;
                *status = format!("Loaded OpenFX plugin: {} ({})", info.label, info.grouping);
            }
            Err(e) => {
                *status = format!("Could not instantiate OFX plugin '{}': {e}", info.label);
            }
        }
    }

    pub fn active_label(&self) -> String {
        self.selected_idx
            .and_then(|i| self.catalog.get(i))
            .map(|p| p.label.clone())
            .unwrap_or_else(|| "OpenFX".into())
    }

    pub fn spawn_render(&mut self, ctx: egui::Context, src: RgbaImage, high_bit: bool, is_preview: bool) {
        if self.busy_label.is_some() {
            return;
        }
        let Some(inst_arc) = self.active_instance.clone() else {
            return;
        };
        let label = self.active_label();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy_label = Some(if is_preview {
            format!("Rendering {label} preview…")
        } else {
            format!("Applying full-res {label}…")
        });
        std::thread::spawn(move || {
            let outcome = match inst_arc.lock() {
                Ok(mut inst) => match inst.render(&src, high_bit) {
                    Ok(img) => {
                        if is_preview {
                            OfxRenderOutcome::PreviewReady { plugin_label: label, img }
                        } else {
                            OfxRenderOutcome::FullReady { plugin_label: label, img }
                        }
                    }
                    Err(e) => OfxRenderOutcome::Error(e),
                },
                Err(_) => OfxRenderOutcome::Error("OFX instance lock busy".into()),
            };
            let _ = tx.send(outcome);
            ctx.request_repaint();
        });
    }

    pub fn show_docker(&mut self, ui: &mut Ui, has_doc: bool, status: &mut String) -> OfxUiAction {
        self.ensure_scanned(status);
        let mut action = OfxUiAction::None;

        // Collect dynamic groups purely from discovered photo-compatible plugins (100% generic!)
        let hidden_video_count = self.catalog.iter().filter(|p| is_video_only_ofx(p)).count();
        let mut groups: Vec<(String, usize)> = Vec::new();
        let mut visible_total = 0usize;
        for p in &self.catalog {
            if !self.show_video_only && is_video_only_ofx(p) {
                continue;
            }
            visible_total += 1;
            let g = if p.grouping.trim().is_empty() { "OpenFX" } else { p.grouping.trim() };
            if let Some(entry) = groups.iter_mut().find(|(name, _)| name == g) {
                entry.1 += 1;
            } else {
                groups.push((g.to_string(), 1));
            }
        }

        // Top Header: Dynamic Group Filter Pills + Rescan
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(self.group_filter.is_none(), format!("All ({visible_total})"))
                .clicked()
            {
                self.group_filter = None;
            }
            for (gname, gcnt) in &groups {
                let selected = self.group_filter.as_deref() == Some(gname.as_str());
                if ui.selectable_label(selected, format!("{gname} ({gcnt})")).clicked() {
                    self.group_filter = Some(gname.clone());
                }
            }
            if ui.small_button("↻").on_hover_text("Rescan OpenFX plugin folders").clicked() {
                self.selected_idx = None;
                self.active_instance = None;
                self.cached_params.clear();
                self.group_filter = None;
                self.rescan(status);
            }
            if hidden_video_count > 0 {
                ui.checkbox(&mut self.show_video_only, format!("Video-only ({hidden_video_count})"))
                    .on_hover_text("Show temporal video-only OFX plugins (stabilizers, retimers, text animations)");
            }
        });

        if self.catalog.is_empty() {
            ui.add_space(10.0);
            ui.label(
                RichText::new("No OpenFX 1.4 plugins detected in /usr/OFX/Plugins.")
                    .size(11.5)
                    .color(Color32::from_rgb(200, 175, 130)),
            );
            ui.label(
                RichText::new("Use Settings → Choose OpenFX Plugins Folder… to point Kroma at your .ofx.bundle directory.")
                    .size(10.5)
                    .color(Color32::from_rgb(155, 165, 175)),
            );
            return action;
        }

        // Plugin Selector ComboBox
        let visible_indices: Vec<usize> = self
            .catalog
            .iter()
            .enumerate()
            .filter(|(_, p)| self.show_video_only || !is_video_only_ofx(p))
            .filter(|(_, p)| match self.group_filter.as_deref() {
                None => true,
                Some(g) => {
                    let pg = if p.grouping.trim().is_empty() { "OpenFX" } else { p.grouping.trim() };
                    pg == g
                }
            })
            .map(|(i, _)| i)
            .collect();

        let sel_text = self
            .selected_idx
            .and_then(|i| self.catalog.get(i))
            .map(|p| format!("🔌 {} ({})", p.label, p.grouping))
            .unwrap_or_else(|| "Select OpenFX Plugin…".into());

        let mut pick_idx: Option<usize> = None;
        egui::ComboBox::from_id_salt("kroma_ofx_plugin_combo")
            .width((ui.available_width() - 4.0).max(160.0))
            .height(400.0)
            .selected_text(sel_text)
            .show_ui(ui, |ui| {
                for i in visible_indices {
                    let p = &self.catalog[i];
                    let lbl = format!("🔌 {} ({})", p.label, p.grouping);
                    if ui.selectable_label(self.selected_idx == Some(i), lbl).clicked() {
                        pick_idx = Some(i);
                    }
                }
            });
        if let Some(i) = pick_idx {
            self.select_plugin(i, status);
        }

        if let Some(info) = self.selected_idx.and_then(|i| self.catalog.get(i)) {
            if !info.description.is_empty() {
                ui.label(
                    RichText::new(&info.description)
                        .size(10.0)
                        .color(Color32::from_rgb(150, 162, 174)),
                );
            }
        }

        // Live Preview + Apply Action Bar
        ui.add_space(3.0);
        let busy = self.busy_label.is_some();
        ui.horizontal_wrapped(|ui| {
            let prev_chk = ui.add_enabled(
                has_doc && self.active_instance.is_some(),
                egui::Checkbox::new(&mut self.live_preview_enabled, "👁 Live Preview"),
            );
            if prev_chk.changed() {
                if self.live_preview_enabled {
                    self.preview_dirty = true;
                    action = OfxUiAction::RequestPreview;
                } else {
                    action = OfxUiAction::CancelPreview;
                }
            }
            if ui
                .add_enabled(
                    has_doc && !busy && self.active_instance.is_some(),
                    egui::Button::new("↻ Preview"),
                )
                .on_hover_text("Render a fast live preview of this OpenFX effect on the canvas")
                .clicked()
            {
                self.live_preview_enabled = true;
                action = OfxUiAction::RequestPreview;
            }
            if ui
                .add_enabled(
                    has_doc && !busy && self.active_instance.is_some(),
                    egui::Button::new(
                        RichText::new("✨ Apply Layer")
                            .strong()
                            .color(Color32::from_rgb(125, 240, 165)),
                    ),
                )
                .on_hover_text("Render at full 16/32-bit resolution and add as a non-destructive Layer!")
                .clicked()
            {
                action = OfxUiAction::RequestApplyFull;
            }
            if ui
                .add_enabled(!busy && self.active_instance.is_some(), egui::Button::new("↺"))
                .on_hover_text("Reset all parameters to defaults")
                .clicked()
            {
                if let Some(ref arc) = self.active_instance {
                    if let Ok(mut inst) = arc.lock() {
                        inst.reset_all_defaults();
                        self.cached_params = inst.ui_params();
                        if self.live_preview_enabled {
                            self.preview_dirty = true;
                        }
                    }
                }
            }
        });

        if let Some(ref bmsg) = self.busy_label {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(bmsg).size(10.5).color(Color32::from_rgb(115, 210, 255)));
            });
        }
        ui.separator();

        // Dynamic Parameter List (Grouped cleanly with collapsible sections!)
        let mut param_edits: Vec<ParamEdit> = Vec::new();
        let params_snapshot = self.cached_params.clone();

        // Collect groups and top-level params
        let group_names: Vec<String> = params_snapshot
            .iter()
            .filter(|p| !p.secret && matches!(p.value, OfxUiParamValue::Group { .. }))
            .map(|p| p.name.clone())
            .collect();

        let scroll_h = ui.available_height().max(120.0);
        egui::ScrollArea::vertical()
            .id_salt("kroma_ofx_params_scroll")
            .auto_shrink([false, false])
            .max_height(scroll_h)
            .show(ui, |ui| {
                // Render ungrouped top-level params first (skipping groups themselves)
                for p in &params_snapshot {
                    if p.secret || matches!(p.value, OfxUiParamValue::Group { .. }) {
                        continue;
                    }
                    if p.parent_group.is_empty() || !group_names.contains(&p.parent_group) {
                        render_single_param(ui, p, !busy, &mut param_edits);
                    }
                }

                // Render each OFX Group cleanly as a CollapsingHeader!
                for g in &params_snapshot {
                    if g.secret {
                        continue;
                    }
                    let OfxUiParamValue::Group { open_default } = g.value else { continue };
                    let children: Vec<&OfxUiParam> = params_snapshot
                        .iter()
                        .filter(|c| !c.secret && c.parent_group == g.name && !matches!(c.value, OfxUiParamValue::Group { .. }))
                        .collect();
                    if children.is_empty() {
                        continue;
                    }
                    let def_open = *self.group_open_overrides.get(&g.name).unwrap_or(&open_default);
                    egui::CollapsingHeader::new(RichText::new(&g.label).strong().size(11.5))
                        .id_salt(("ofx_grp", &g.name))
                        .default_open(def_open)
                        .show(ui, |ui| {
                            for c in children {
                                render_single_param(ui, c, !busy, &mut param_edits);
                            }
                        });
                }
            });

        // Apply parameter edits back to live `OfxInstance` & refresh snapshot!
        if !param_edits.is_empty() {
            let mut any_changed = false;
            if let Some(ref arc) = self.active_instance {
                if let Ok(mut inst) = arc.try_lock() {
                    for edit in param_edits {
                        match edit {
                            ParamEdit::Double(n, v) => inst.set_double(&n, v),
                            ParamEdit::Int(n, v) => inst.set_int(&n, v),
                            ParamEdit::Double2D(n, x, y) => inst.set_double2d(&n, x, y),
                            ParamEdit::Rgb(n, rgb) => inst.set_rgb(&n, rgb),
                            ParamEdit::Rgba(n, rgba) => inst.set_rgba(&n, rgba),
                            ParamEdit::String(n, s) => inst.set_string(&n, &s),
                            ParamEdit::Button(n) => inst.trigger_button(&n),
                        }
                        any_changed = true;
                    }
                    if any_changed {
                        self.cached_params = inst.ui_params();
                    }
                }
            }
            if let Some(msg) = mod_ofx::take_last_ofx_message() {
                *status = format!("OFX: {msg}");
            }
            if any_changed && self.live_preview_enabled {
                self.preview_dirty = true;
            }
        }

        // Trigger background preview smoothly once pointer is released (no slider stutter!)
        if self.live_preview_enabled
            && self.preview_dirty
            && !busy
            && has_doc
            && !ui.ctx().input(|i| i.pointer.primary_down())
            && matches!(action, OfxUiAction::None)
        {
            self.preview_dirty = false;
            action = OfxUiAction::RequestPreview;
        }

        action
    }
}

enum ParamEdit {
    Double(String, f64),
    Int(String, i32),
    Double2D(String, f64, f64),
    Rgb(String, [f32; 3]),
    Rgba(String, [f32; 4]),
    String(String, String),
    Button(String),
}

fn render_single_param(ui: &mut Ui, p: &OfxUiParam, enabled: bool, edits: &mut Vec<ParamEdit>) {
    ui.add_enabled_ui(enabled, |ui| match &p.value {
        OfxUiParamValue::Double { val, min, max, .. } => {
            let mut v = *val;
            let resp = crate::ui_widgets::full_slider(
                ui,
                &p.label,
                egui::Slider::new(&mut v, *min..=*max).max_decimals(3),
            );
            if !p.hint.is_empty() {
                resp.clone().on_hover_text(&p.hint);
            }
            if resp.changed() {
                edits.push(ParamEdit::Double(p.name.clone(), v));
            }
        }
        OfxUiParamValue::Int { val, min, max, .. } => {
            let mut v = *val;
            let resp = crate::ui_widgets::full_slider(ui, &p.label, egui::Slider::new(&mut v, *min..=*max));
            if !p.hint.is_empty() {
                resp.clone().on_hover_text(&p.hint);
            }
            if resp.changed() {
                edits.push(ParamEdit::Int(p.name.clone(), v));
            }
        }
        OfxUiParamValue::Bool { val } => {
            let mut v = *val;
            let resp = ui.checkbox(&mut v, &p.label);
            if !p.hint.is_empty() {
                resp.clone().on_hover_text(&p.hint);
            }
            if resp.changed() {
                edits.push(ParamEdit::Int(p.name.clone(), if v { 1 } else { 0 }));
            }
        }
        OfxUiParamValue::Choice { val, options } => {
            if options.is_empty() {
                return;
            }
            let cur_lbl = options.get(*val).map(|s| s.as_str()).unwrap_or("");
            let mut cur = *val;
            ui.horizontal(|ui| {
                ui.label(RichText::new(&p.label).size(11.0));
                egui::ComboBox::from_id_salt(("ofx_ch", &p.name))
                    .width((ui.available_width() - 4.0).max(100.0))
                    .selected_text(cur_lbl)
                    .show_ui(ui, |ui| {
                        for (oi, opt) in options.iter().enumerate() {
                            if ui.selectable_value(&mut cur, oi, opt).changed() {
                                edits.push(ParamEdit::Int(p.name.clone(), oi as i32));
                            }
                        }
                    });
            });
        }
        OfxUiParamValue::Rgb { val } => {
            let mut rgb = *val;
            ui.horizontal(|ui| {
                if ui.color_edit_button_rgb(&mut rgb).changed() {
                    edits.push(ParamEdit::Rgb(p.name.clone(), rgb));
                }
                ui.label(RichText::new(&p.label).size(11.0));
            });
        }
        OfxUiParamValue::Rgba { val } => {
            let mut rgba = *val;
            ui.horizontal(|ui| {
                if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
                    edits.push(ParamEdit::Rgba(p.name.clone(), rgba));
                }
                ui.label(RichText::new(&p.label).size(11.0));
            });
        }
        OfxUiParamValue::Double2D { val } => {
            let mut x = val[0];
            let mut y = val[1];
            ui.horizontal(|ui| {
                ui.label(RichText::new(&p.label).size(11.0));
                let rx = ui.add(egui::DragValue::new(&mut x).speed(0.005).prefix("X: ").max_decimals(3));
                let ry = ui.add(egui::DragValue::new(&mut y).speed(0.005).prefix("Y: ").max_decimals(3));
                if rx.changed() || ry.changed() {
                    edits.push(ParamEdit::Double2D(p.name.clone(), x, y));
                }
            });
        }
        OfxUiParamValue::String { val, is_dir, is_file, read_only } => {
            if *read_only {
                if !val.trim().is_empty() {
                    ui.label(
                        RichText::new(format!("{}: {}", p.label, val))
                            .size(10.5)
                            .color(Color32::from_rgb(165, 200, 225)),
                    );
                }
            } else {
                let mut s = val.clone();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&p.label).size(10.5));
                    let resp = ui.add(egui::TextEdit::singleline(&mut s).desired_width((ui.available_width() - 40.0).max(80.0)));
                    if resp.lost_focus() && s != *val {
                        edits.push(ParamEdit::String(p.name.clone(), s.clone()));
                    }
                    if *is_dir && ui.small_button("📁").on_hover_text("Choose folder").clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            edits.push(ParamEdit::String(p.name.clone(), dir.display().to_string()));
                        }
                    } else if *is_file && ui.small_button("📄").on_hover_text("Choose file").clicked() {
                        if let Some(f) = rfd::FileDialog::new().pick_file() {
                            edits.push(ParamEdit::String(p.name.clone(), f.display().to_string()));
                        }
                    }
                });
            }
        }
        OfxUiParamValue::PushButton => {
            let resp = ui.button(&p.label);
            if !p.hint.is_empty() {
                resp.clone().on_hover_text(&p.hint);
            }
            if resp.clicked() {
                edits.push(ParamEdit::Button(p.name.clone()));
            }
        }
        OfxUiParamValue::Group { .. } => {}
    });
}
