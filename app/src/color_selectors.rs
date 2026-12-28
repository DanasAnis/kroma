//! Faithful Krita Color Selectors:
//! 1. **Advanced Color Selector** — Classic Krita 360° HSV Hue Ring + rotating inner S/V Triangle,
//!    FG/BG dual color swatches (`X` swap, `D` reset Black/White), Krita Shade Strip, & Recent Colors!
//! 2. **Specific Color Selector** — Exact Krita `RGB` / `HSV` / `Gray` model tabs with live
//!    dynamically-colored gradient slider bars, exact numeric inputs, Hex `#RRGGBB`, and color depth badge!

use egui::{
    Color32, ColorImage, CornerRadius, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use kroma_core::{ColorDepth, GammaSpace};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecificModel {
    Rgb,
    Hsv,
    Gray,
}

pub struct ColorSelectorState {
    pub hue: f32, // 0.0..=1.0
    pub sat: f32, // 0.0..=1.0
    pub val: f32, // 0.0..=1.0
    pub bg_color: [u8; 4],
    pub recent: Vec<[u8; 4]>,
    pub specific_model: SpecificModel,
    pub hex_buf: String,
    ring_tex: Option<TextureHandle>,
    tri_tex: Option<TextureHandle>,
    tri_cached_hue: f32,
    dragging_ring: bool,
    dragging_tri: bool,
}

impl Default for ColorSelectorState {
    fn default() -> Self {
        Self {
            hue: 0.56,
            sat: 0.0,
            val: 1.0,
            bg_color: [0, 0, 0, 255],
            recent: vec![
                [255, 255, 255, 255],
                [128, 128, 128, 255],
                [0, 0, 0, 255],
                [235, 195, 175, 255],
                [210, 155, 130, 255],
                [61, 174, 233, 255],
            ],
            specific_model: SpecificModel::Rgb,
            hex_buf: "#FFFFFF".into(),
            ring_tex: None,
            tri_tex: None,
            tri_cached_hue: -1.0,
            dragging_ring: false,
            dragging_tri: false,
        }
    }
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h6 = (h.rem_euclid(1.0)) * 6.0;
    let c = v * s;
    let x = c * (1.0 - (h6 % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h6 as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r + m).clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        ((g + m).clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        ((b + m).clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    ]
}

pub fn rgb_to_hsv(rgb: [u8; 3]) -> (f32, f32, f32) {
    let r = rgb[0] as f32 / 255.0;
    let g = rgb[1] as f32 / 255.0;
    let b = rgb[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let v = max;
    let s = if max > 1e-5 { d / max } else { 0.0 };
    let h = if d <= 1e-5 {
        0.0
    } else if (max - r).abs() < 1e-5 {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if (max - g).abs() < 1e-5 {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h.clamp(0.0, 1.0), s.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
}

impl ColorSelectorState {
    pub fn sync_from_fg(&mut self, fg: [u8; 4]) {
        let cur = hsv_to_rgb(self.hue, self.sat, self.val);
        if (cur[0] as i32 - fg[0] as i32).abs() > 1
            || (cur[1] as i32 - fg[1] as i32).abs() > 1
            || (cur[2] as i32 - fg[2] as i32).abs() > 1
        {
            let (h, s, v) = rgb_to_hsv([fg[0], fg[1], fg[2]]);
            if s > 0.01 {
                self.hue = h;
            }
            self.sat = s;
            self.val = v;
        }
        self.hex_buf = format!("#{:02X}{:02X}{:02X}", fg[0], fg[1], fg[2]);
    }

    pub fn push_recent(&mut self, c: [u8; 4]) {
        if self.recent.first() == Some(&c) {
            return;
        }
        self.recent.retain(|x| *x != c);
        self.recent.insert(0, c);
        if self.recent.len() > 10 {
            self.recent.truncate(10);
        }
    }

    pub fn swap_fg_bg(&mut self, fg: &mut [u8; 4]) {
        std::mem::swap(fg, &mut self.bg_color);
        self.sync_from_fg(*fg);
    }

    pub fn reset_default_bw(&mut self, fg: &mut [u8; 4]) {
        *fg = [255, 255, 255, 255];
        self.bg_color = [0, 0, 0, 255];
        self.sync_from_fg(*fg);
    }

    fn ensure_ring_texture(&mut self, ctx: &egui::Context) {
        if self.ring_tex.is_some() {
            return;
        }
        let sz = 196usize;
        let mut rgba = vec![0u8; sz * sz * 4];
        let half = sz as f32 * 0.5;
        let outer = 0.98f32;
        let inner = 0.77f32;
        for y in 0..sz {
            let ny = (y as f32 + 0.5 - half) / half;
            for x in 0..sz {
                let nx = (x as f32 + 0.5 - half) / half;
                let r = (nx * nx + ny * ny).sqrt();
                if r >= inner && r <= outer {
                    let ang = ny.atan2(nx); // -PI..PI
                    let h = (ang / std::f32::consts::TAU).rem_euclid(1.0);
                    let rgb = hsv_to_rgb(h, 1.0, 1.0);
                    // Subtle anti-aliasing at edges
                    let aa_out = ((outer - r) * half).clamp(0.0, 1.0);
                    let aa_in = ((r - inner) * half).clamp(0.0, 1.0);
                    let alpha = (aa_out.min(aa_in) * 255.0) as u8;
                    let i = (y * sz + x) * 4;
                    rgba[i] = rgb[0];
                    rgba[i + 1] = rgb[1];
                    rgba[i + 2] = rgb[2];
                    rgba[i + 3] = alpha;
                }
            }
        }
        let ci = ColorImage::from_rgba_unmultiplied([sz, sz], &rgba);
        self.ring_tex = Some(ctx.load_texture("kroma_krita_hue_ring", ci, TextureOptions::LINEAR));
    }

    fn triangle_vertices(hue: f32, r_tri: f32) -> (Vec2, Vec2, Vec2) {
        let a_hue = hue * std::f32::consts::TAU;
        let a_white = a_hue + std::f32::consts::TAU / 3.0;
        let a_black = a_hue + 2.0 * std::f32::consts::TAU / 3.0;
        (
            Vec2::new(a_hue.cos() * r_tri, a_hue.sin() * r_tri),     // Pure Hue (S=1, V=1)
            Vec2::new(a_white.cos() * r_tri, a_white.sin() * r_tri), // White    (S=0, V=1)
            Vec2::new(a_black.cos() * r_tri, a_black.sin() * r_tri), // Black    (S=0, V=0)
        )
    }

    fn ensure_tri_texture(&mut self, ctx: &egui::Context) {
        if self.tri_tex.is_some() && (self.tri_cached_hue - self.hue).abs() < 0.0015 {
            return;
        }
        self.tri_cached_hue = self.hue;
        let sz = 160usize;
        let mut rgba = vec![0u8; sz * sz * 4];
        let half = sz as f32 * 0.5;
        let (p_h, p_w, p_b) = Self::triangle_vertices(self.hue, 0.74);
        let pure = hsv_to_rgb(self.hue, 1.0, 1.0);

        let denom = (p_w.y - p_b.y) * (p_h.x - p_b.x) + (p_b.x - p_w.x) * (p_h.y - p_b.y);
        for y in 0..sz {
            let py = (y as f32 + 0.5 - half) / half;
            for x in 0..sz {
                let px = (x as f32 + 0.5 - half) / half;
                let w_h = ((p_w.y - p_b.y) * (px - p_b.x) + (p_b.x - p_w.x) * (py - p_b.y)) / denom;
                let w_w = ((p_b.y - p_h.y) * (px - p_b.x) + (p_h.x - p_b.x) * (py - p_b.y)) / denom;
                let w_b = 1.0 - w_h - w_w;
                let min_w = w_h.min(w_w).min(w_b);
                if min_w >= -0.015 {
                    let aa = ((min_w + 0.015) / 0.015).clamp(0.0, 1.0);
                    let wh = w_h.clamp(0.0, 1.0);
                    let ww = w_w.clamp(0.0, 1.0);
                    let r = (pure[0] as f32 * wh + 255.0 * ww).clamp(0.0, 255.0) as u8;
                    let g = (pure[1] as f32 * wh + 255.0 * ww).clamp(0.0, 255.0) as u8;
                    let b = (pure[2] as f32 * wh + 255.0 * ww).clamp(0.0, 255.0) as u8;
                    let i = (y * sz + x) * 4;
                    rgba[i] = r;
                    rgba[i + 1] = g;
                    rgba[i + 2] = b;
                    rgba[i + 3] = (aa * 255.0) as u8;
                }
            }
        }
        let ci = ColorImage::from_rgba_unmultiplied([sz, sz], &rgba);
        match &mut self.tri_tex {
            Some(tex) => tex.set(ci, TextureOptions::LINEAR),
            None => self.tri_tex = Some(ctx.load_texture("kroma_krita_sv_tri", ci, TextureOptions::LINEAR)),
        }
    }

    /// 1. Authentic Krita **Advanced Color Selector** (Centered Hue Ring + Rotating S/V Triangle + Shade Strip!)
    pub fn show_advanced(&mut self, ui: &mut egui::Ui, fg: &mut [u8; 4]) {
        self.sync_from_fg(*fg);
        self.ensure_ring_texture(ui.ctx());
        self.ensure_tri_texture(ui.ctx());

        // Center the Hue Ring neatly with ZERO awkward blank side gap!
        let avail_w = ui.available_width().max(150.0);
        let wheel_side = avail_w.clamp(155.0, 210.0);
        let (outer_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, wheel_side), Sense::hover());
        let rect = Rect::from_center_size(outer_rect.center(), Vec2::splat(wheel_side));
        let resp = ui.interact(rect, egui::Id::unique("kroma_adv_wheel_drag"), Sense::click_and_drag());
        let c = rect.center();
        let rad = wheel_side * 0.5;

        // Draw Hue Ring + S/V Triangle
        if let Some(ref rtex) = self.ring_tex {
            ui.painter().image(
                rtex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        if let Some(ref ttex) = self.tri_tex {
            ui.painter().image(
                ttex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        // Handle pointer drag on Ring vs Triangle
        if resp.is_pointer_button_down_on() || resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let rel = (pos - c) / rad;
                let dist = rel.length();
                if resp.drag_started() || resp.clicked() {
                    self.dragging_ring = dist >= 0.74;
                    self.dragging_tri = !self.dragging_ring;
                }
                if self.dragging_ring {
                    self.hue = (rel.y.atan2(rel.x) / std::f32::consts::TAU).rem_euclid(1.0);
                } else if self.dragging_tri {
                    let (p_h, p_w, p_b) = Self::triangle_vertices(self.hue, 0.74);
                    let denom = (p_w.y - p_b.y) * (p_h.x - p_b.x) + (p_b.x - p_w.x) * (p_h.y - p_b.y);
                    let mut wh = ((p_w.y - p_b.y) * (rel.x - p_b.x) + (p_b.x - p_w.x) * (rel.y - p_b.y)) / denom;
                    let mut ww = ((p_b.y - p_h.y) * (rel.x - p_b.x) + (p_h.x - p_b.x) * (rel.y - p_b.y)) / denom;
                    let mut wb = 1.0 - wh - ww;
                    wh = wh.max(0.0);
                    ww = ww.max(0.0);
                    wb = wb.max(0.0);
                    let sum = (wh + ww + wb).max(1e-5);
                    wh /= sum;
                    ww /= sum;
                    self.val = (wh + ww).clamp(0.0, 1.0);
                    self.sat = if self.val > 1e-4 { (wh / self.val).clamp(0.0, 1.0) } else { 0.0 };
                }
                let rgb = hsv_to_rgb(self.hue, self.sat, self.val);
                *fg = [rgb[0], rgb[1], rgb[2], 255];
                self.hex_buf = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
            }
        } else {
            if self.dragging_ring || self.dragging_tri {
                self.push_recent(*fg);
            }
            self.dragging_ring = false;
            self.dragging_tri = false;
        }

        // Draw Hue indicator marker on Ring
        let h_ang = self.hue * std::f32::consts::TAU;
        let h_pos = c + Vec2::new(h_ang.cos(), h_ang.sin()) * (rad * 0.875);
        ui.painter().circle_stroke(h_pos, 5.5, Stroke::new(2.0, Color32::BLACK));
        ui.painter().circle_stroke(h_pos, 4.2, Stroke::new(1.5, Color32::WHITE));

        // Draw S/V indicator marker inside Triangle
        let (p_h, p_w, p_b) = Self::triangle_vertices(self.hue, 0.74);
        let wh = self.sat * self.val;
        let ww = self.val * (1.0 - self.sat);
        let wb = 1.0 - self.val;
        let sv_pos = c + (p_h * wh + p_w * ww + p_b * wb) * rad;
        ui.painter().circle_stroke(sv_pos, 6.0, Stroke::new(2.0, Color32::BLACK));
        ui.painter().circle_stroke(sv_pos, 4.5, Stroke::new(1.5, Color32::WHITE));

        ui.add_space(4.0);

        // Krita Shade Selector Strip (9 dynamic shades of current Hue/Sat/Val)
        let strip_w = ui.available_width().max(120.0);
        let (s_rect, s_resp) = ui.allocate_exact_size(Vec2::new(strip_w, 16.0), Sense::click_and_drag());
        let steps = 9;
        let cell_w = s_rect.width() / steps as f32;
        for i in 0..steps {
            let t = i as f32 / (steps - 1) as f32;
            let sv = (0.12 + 0.88 * t).clamp(0.0, 1.0);
            let ss = (self.sat * (1.15 - 0.35 * t)).clamp(0.0, 1.0);
            let rgb = hsv_to_rgb(self.hue, ss, sv);
            let r = Rect::from_min_size(Pos2::new(s_rect.min.x + i as f32 * cell_w, s_rect.min.y), Vec2::new(cell_w + 0.5, 16.0));
            ui.painter().rect_filled(r, 0.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
        }
        ui.painter().rect_stroke(s_rect, 2.0, Stroke::new(1.0, Color32::from_rgb(75, 82, 90)), egui::StrokeKind::Inside);
        if s_resp.clicked() || s_resp.dragged() {
            if let Some(p) = s_resp.interact_pointer_pos() {
                let t = ((p.x - s_rect.min.x) / s_rect.width()).clamp(0.0, 1.0);
                self.val = (0.12 + 0.88 * t).clamp(0.0, 1.0);
                self.sat = (self.sat * (1.15 - 0.35 * t)).clamp(0.0, 1.0);
                let rgb = hsv_to_rgb(self.hue, self.sat, self.val);
                *fg = [rgb[0], rgb[1], rgb[2], 255];
                self.push_recent(*fg);
            }
        }

        ui.add_space(5.0);

        // Krita Classic FG / BG Overlapping Swatch + Swap (X) + Default B/W (D)
        ui.horizontal(|ui| {
            let (sw_rect, sw_resp) = ui.allocate_exact_size(Vec2::new(38.0, 28.0), Sense::click());
            let bg_r = Rect::from_min_size(sw_rect.min + Vec2::new(14.0, 8.0), Vec2::new(22.0, 18.0));
            let fg_r = Rect::from_min_size(sw_rect.min + Vec2::new(2.0, 2.0), Vec2::new(22.0, 18.0));
            ui.painter().rect_filled(bg_r, 2.0, Color32::from_rgb(self.bg_color[0], self.bg_color[1], self.bg_color[2]));
            ui.painter().rect_stroke(bg_r, 2.0, Stroke::new(1.0, Color32::from_rgb(160, 170, 180)), egui::StrokeKind::Inside);
            ui.painter().rect_filled(fg_r, 2.0, Color32::from_rgb(fg[0], fg[1], fg[2]));
            ui.painter().rect_stroke(fg_r, 2.0, Stroke::new(1.3, Color32::WHITE), egui::StrokeKind::Inside);
            if sw_resp.on_hover_text("Click to swap Foreground / Background (X)").clicked() {
                self.swap_fg_bg(fg);
            }
            if ui.small_button("⇄ X").on_hover_text("Swap FG / BG (X)").clicked() {
                self.swap_fg_bg(fg);
            }
            if ui.small_button("B/W").on_hover_text("Reset White / Black (D)").clicked() {
                self.reset_default_bw(fg);
            }
            ui.label(egui::RichText::new(&self.hex_buf).monospace().size(11.0).color(Color32::from_rgb(185, 198, 210)));
        });

        // Recent Colors Strip
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            let recent_copy = self.recent.clone();
            for c in recent_copy {
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::click());
                ui.painter().rect_filled(r, CornerRadius::same(2), Color32::from_rgb(c[0], c[1], c[2]));
                ui.painter().rect_stroke(r, 2.0, Stroke::new(0.8, Color32::from_rgb(90, 98, 108)), egui::StrokeKind::Inside);
                if resp.clicked() {
                    *fg = c;
                    self.sync_from_fg(*fg);
                }
            }
        });
    }

    /// 2. Authentic Krita **Specific Color Selector** (RGB / HSV / Gray with live Depth & Gamma readout!)
    pub fn show_specific(&mut self, ui: &mut egui::Ui, fg: &mut [u8; 4], depth: ColorDepth, gamma: GammaSpace) {
        self.sync_from_fg(*fg);

        // Model selector tabs + Live Color Space / Depth / Gamma badge
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.specific_model, SpecificModel::Rgb, "RGB");
            ui.selectable_value(&mut self.specific_model, SpecificModel::Hsv, "HSV");
            ui.selectable_value(&mut self.specific_model, SpecificModel::Gray, "Gray");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!("{} · {}", depth.short_label(), gamma.short_label()))
                        .size(10.0)
                        .color(Color32::from_rgb(145, 185, 215)),
                );
            });
        });
        ui.separator();

        let (rgb_max, rgb_decimals) = match depth {
            ColorDepth::U8 => (255.0, 0usize),
            ColorDepth::U16 => (65535.0, 0usize),
            ColorDepth::F16 | ColorDepth::F32 => (1.0, 3usize),
        };

        let mut changed = false;
        match self.specific_model {
            SpecificModel::Rgb => {
                let mut r = fg[0] as f32 / 255.0;
                let mut g = fg[1] as f32 / 255.0;
                let mut b = fg[2] as f32 / 255.0;
                if gradient_channel_bar(ui, "R", &mut r, rgb_max, rgb_decimals, "", |t| Color32::from_rgb((t * 255.0) as u8, fg[1], fg[2])) {
                    fg[0] = (r * 255.0 + 0.5) as u8;
                    changed = true;
                }
                if gradient_channel_bar(ui, "G", &mut g, rgb_max, rgb_decimals, "", |t| Color32::from_rgb(fg[0], (t * 255.0) as u8, fg[2])) {
                    fg[1] = (g * 255.0 + 0.5) as u8;
                    changed = true;
                }
                if gradient_channel_bar(ui, "B", &mut b, rgb_max, rgb_decimals, "", |t| Color32::from_rgb(fg[0], fg[1], (t * 255.0) as u8)) {
                    fg[2] = (b * 255.0 + 0.5) as u8;
                    changed = true;
                }
                if changed {
                    self.sync_from_fg(*fg);
                }
            }
            SpecificModel::Hsv => {
                let mut h = self.hue;
                let mut s = self.sat;
                let mut v = self.val;
                if gradient_channel_bar(ui, "H", &mut h, 360.0, 0, "°", |t| {
                    let c = hsv_to_rgb(t, 1.0, 1.0);
                    Color32::from_rgb(c[0], c[1], c[2])
                }) {
                    self.hue = h;
                    changed = true;
                }
                if gradient_channel_bar(ui, "S", &mut s, 100.0, 0, "%", |t| {
                    let c = hsv_to_rgb(self.hue, t, self.val.max(0.2));
                    Color32::from_rgb(c[0], c[1], c[2])
                }) {
                    self.sat = s;
                    changed = true;
                }
                if gradient_channel_bar(ui, "V", &mut v, 100.0, 0, "%", |t| {
                    let c = hsv_to_rgb(self.hue, self.sat, t);
                    Color32::from_rgb(c[0], c[1], c[2])
                }) {
                    self.val = v;
                    changed = true;
                }
                if changed {
                    let rgb = hsv_to_rgb(self.hue, self.sat, self.val);
                    *fg = [rgb[0], rgb[1], rgb[2], 255];
                    self.hex_buf = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                }
            }
            SpecificModel::Gray => {
                let mut luma = (0.299 * fg[0] as f32 + 0.587 * fg[1] as f32 + 0.114 * fg[2] as f32) / 255.0;
                if gradient_channel_bar(ui, "Y", &mut luma, rgb_max, rgb_decimals, "", |t| {
                    let g = (t * 255.0) as u8;
                    Color32::from_rgb(g, g, g)
                }) {
                    let g = (luma * 255.0 + 0.5) as u8;
                    *fg = [g, g, g, 255];
                    self.sync_from_fg(*fg);
                    changed = true;
                }
            }
        }

        if changed {
            self.push_recent(*fg);
        }

        ui.add_space(4.0);
        // Hex Color Input + Quick Studio Mask/Wavelet Buttons
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Hex").size(11.0));
            let resp = ui.add(egui::TextEdit::singleline(&mut self.hex_buf).desired_width(68.0).font(egui::TextStyle::Monospace));
            if resp.lost_focus() {
                let clean = self.hex_buf.trim().trim_start_matches('#');
                if clean.len() == 6 {
                    if let (Ok(r), Ok(g), Ok(b)) = (
                        u8::from_str_radix(&clean[0..2], 16),
                        u8::from_str_radix(&clean[2..4], 16),
                        u8::from_str_radix(&clean[4..6], 16),
                    ) {
                        *fg = [r, g, b, 255];
                        self.sync_from_fg(*fg);
                        self.push_recent(*fg);
                    }
                }
            }
            if ui.small_button("255").on_hover_text("Pure White (Reveal Mask)").clicked() {
                *fg = [255, 255, 255, 255];
                self.sync_from_fg(*fg);
            }
            if ui.small_button("128").on_hover_text("Exact 50% Wavelet Neutral Gray (128)").clicked() {
                *fg = [128, 128, 128, 255];
                self.sync_from_fg(*fg);
            }
            if ui.small_button("0").on_hover_text("Pure Black (Hide Mask)").clicked() {
                *fg = [0, 0, 0, 255];
                self.sync_from_fg(*fg);
            }
        });
    }
}

/// Krita-style live gradient color channel bar with interactive scrubbing + numeric DragValue!
fn gradient_channel_bar(
    ui: &mut egui::Ui,
    label: &str,
    val_norm: &mut f32,
    display_max: f32,
    decimals: usize,
    suffix: &str,
    color_at: impl Fn(f32) -> Color32,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized([16.0, 18.0], egui::Label::new(egui::RichText::new(label).strong().size(11.0)));
        let bar_w = (ui.available_width() - 62.0).max(70.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(bar_w, 16.0), Sense::click_and_drag());

        let segs = 24;
        let sw = rect.width() / segs as f32;
        for i in 0..segs {
            let t = (i as f32 + 0.5) / segs as f32;
            let r = Rect::from_min_size(Pos2::new(rect.min.x + i as f32 * sw, rect.min.y), Vec2::new(sw + 0.6, rect.height()));
            ui.painter().rect_filled(r, 0.0, color_at(t));
        }
        ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, Color32::from_rgb(75, 82, 90)), egui::StrokeKind::Inside);

        let hx = rect.min.x + val_norm.clamp(0.0, 1.0) * rect.width();
        ui.painter().line_segment(
            [Pos2::new(hx, rect.min.y), Pos2::new(hx, rect.max.y)],
            Stroke::new(2.5, Color32::BLACK),
        );
        ui.painter().line_segment(
            [Pos2::new(hx, rect.min.y + 1.0), Pos2::new(hx, rect.max.y - 1.0)],
            Stroke::new(1.3, Color32::WHITE),
        );

        if resp.clicked() || resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                *val_norm = ((p.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
                changed = true;
            }
        }

        let mut num = *val_norm * display_max;
        let step = if decimals > 0 { 0.005 } else { (display_max / 255.0).max(1.0) };
        let dv = egui::DragValue::new(&mut num)
            .range(0.0..=display_max)
            .fixed_decimals(decimals)
            .speed(step)
            .suffix(suffix);
        if ui.add_sized([54.0, 18.0], dv).changed() {
            *val_norm = (num / display_max).clamp(0.0, 1.0);
            changed = true;
        }
    });
    changed
}
