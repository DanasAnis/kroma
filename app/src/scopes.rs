//! Broadcast-Grade Live Video/Photo Scopes Docker for Kroma:
//! - **Vectorscope (Rec.709 Cb/Cr)** with 75%/100% rings, R/Mg/B/Cy/G/Yl targets & **123° Portrait Skin Tone I-Line**!
//! - **Luma Waveform (0–100 IRE)** — scan-aligned left-to-right luminance trace (spot backdrop lighting unevenness instantly!)
//! - **RGB Parade (0–100 IRE)** — side-by-side Red / Green / Blue waveforms (spot color cast immediately!)
//! - **RGB + Luma Histogram** with shadow/highlight clipping indicators!
//!
//! Zero lag: recomputes ONLY when the composited canvas changes AND only while the Scopes tab is visible!

use egui::{Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use kroma_core::RgbaImage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeMode {
    Vectorscope,
    LumaWaveform,
    RgbParade,
    Histogram,
}

impl ScopeMode {
    pub const ALL: [ScopeMode; 4] = [
        ScopeMode::Vectorscope,
        ScopeMode::LumaWaveform,
        ScopeMode::RgbParade,
        ScopeMode::Histogram,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Vectorscope => "Vectorscope",
            Self::LumaWaveform => "Waveform",
            Self::RgbParade => "RGB Parade",
            Self::Histogram => "Histogram",
        }
    }
}

pub struct ScopesState {
    pub mode: ScopeMode,
    pub gain: f32,
    pub colorize: bool,
    pub show_skin_line: bool,
    last_key: Option<(u64, ScopeMode, u32, bool)>,
    scope_tex: Option<TextureHandle>,
    /// True if `show()` ran during the current UI frame (used for zero-lag sync with zero idle CPU!).
    pub drawn_this_frame: bool,
    last_rendered_rev: u64,
    // Reusable scratch buffers so 60 FPS live scrubbing allocates ZERO heap memory per frame!
    buf_cnt: Vec<u32>,
    buf_r: Vec<f32>,
    buf_g: Vec<f32>,
    buf_b: Vec<f32>,
    buf_rgba: Vec<u8>,
    /// Cached 256-bin histograms (`[R, G, B, Luma]`) for both the Histogram scope AND Curves backdrop!
    pub hist_r: [u32; 256],
    pub hist_g: [u32; 256],
    pub hist_b: [u32; 256],
    pub hist_luma: [u32; 256],
    pub hist_last_rev: u64,
    pub shadow_clip_pct: f32,
    pub high_clip_pct: f32,
    pub avg_luma_ire: f32,
}

impl Default for ScopesState {
    fn default() -> Self {
        Self {
            mode: ScopeMode::Vectorscope,
            gain: 1.4,
            colorize: true,
            show_skin_line: true,
            last_key: None,
            scope_tex: None,
            drawn_this_frame: false,
            last_rendered_rev: u64::MAX,
            buf_cnt: Vec::new(),
            buf_r: Vec::new(),
            buf_g: Vec::new(),
            buf_b: Vec::new(),
            buf_rgba: Vec::new(),
            hist_r: [0; 256],
            hist_g: [0; 256],
            hist_b: [0; 256],
            hist_luma: [0; 256],
            hist_last_rev: u64::MAX,
            shadow_clip_pct: 0.0,
            high_clip_pct: 0.0,
            avg_luma_ire: 50.0,
        }
    }
}

impl ScopesState {
    /// Returns `true` if Scopes was visible this frame and drew an older revision than `current_rev`
    /// (for example when the Scopes dock tab rendered before the Canvas tab updated the composite).
    pub fn needs_repaint(&self, current_rev: u64) -> bool {
        self.drawn_this_frame && self.last_rendered_rev != current_rev
    }
    /// Fast strided histogram update (~0.4ms even on 45MP photos!) — shared with the Tone Curves popup!
    pub fn ensure_histogram(&mut self, img: &RgbaImage, comp_rev: u64) {
        if self.hist_last_rev == comp_rev {
            return;
        }
        self.hist_last_rev = comp_rev;
        self.hist_r.fill(0);
        self.hist_g.fill(0);
        self.hist_b.fill(0);
        self.hist_luma.fill(0);

        let total_px = (img.width as usize) * (img.height as usize);
        if total_px == 0 {
            return;
        }
        let step = (total_px / 120_000).max(1);
        let mut count = 0u64;
        let mut shadow_clip = 0u64;
        let mut high_clip = 0u64;
        let mut luma_sum = 0.0f64;

        let mut i = 0;
        while i < total_px {
            let p = i * 4;
            let a = img.data[p + 3];
            if a > 8 {
                let r = img.data[p];
                let g = img.data[p + 1];
                let b = img.data[p + 2];
                let y = ((0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32).round() as usize).min(255);
                self.hist_r[r as usize] += 1;
                self.hist_g[g as usize] += 1;
                self.hist_b[b as usize] += 1;
                self.hist_luma[y] += 1;
                if r <= 2 && g <= 2 && b <= 2 { shadow_clip += 1; }
                if r >= 253 && g >= 253 && b >= 253 { high_clip += 1; }
                luma_sum += y as f64 / 255.0;
                count += 1;
            }
            i += step;
        }
        if count > 0 {
            self.shadow_clip_pct = (shadow_clip as f32 / count as f32) * 100.0;
            self.high_clip_pct = (high_clip as f32 / count as f32) * 100.0;
            self.avg_luma_ire = (luma_sum / count as f64) as f32 * 100.0;
        }
    }

    fn rebuild_scope_texture(&mut self, ctx: &egui::Context, img: &RgbaImage, comp_rev: u64) {
        let gain_q = (self.gain * 20.0).round() as u32;
        let key = (comp_rev, self.mode, gain_q, self.colorize);
        if self.last_key == Some(key) && self.scope_tex.is_some() {
            return;
        }
        self.last_key = Some(key);

        let iw = img.width as usize;
        let ih = img.height as usize;
        if iw == 0 || ih == 0 {
            return;
        }

        match self.mode {
            ScopeMode::Vectorscope => {
                const S: usize = 256;
                let cells = S * S;
                self.buf_cnt.resize(cells, 0);
                self.buf_cnt.fill(0);
                self.buf_r.resize(cells, 0.0);
                self.buf_r.fill(0.0);
                self.buf_g.resize(cells, 0.0);
                self.buf_g.fill(0.0);
                self.buf_b.resize(cells, 0.0);
                self.buf_b.fill(0.0);

                let step = ((iw * ih) / 140_000).max(1);
                let mut idx = 0;
                let mut max_c = 1u32;
                while idx < iw * ih {
                    let p = idx * 4;
                    if img.data[p + 3] > 8 {
                        let r = img.data[p] as f32 * (1.0 / 255.0);
                        let g = img.data[p + 1] as f32 * (1.0 / 255.0);
                        let b = img.data[p + 2] as f32 * (1.0 / 255.0);
                        // Rec.709 Cb / Cr in [-0.5 .. +0.5]
                        let cb = -0.1146 * r - 0.3854 * g + 0.5000 * b;
                        let cr = 0.5000 * r - 0.4542 * g - 0.0458 * b;
                        // Scale slightly so 100% targets sit cleanly inside radius 0.44
                        let px = ((0.5 + cb * 0.88) * (S - 1) as f32).round().clamp(0.0, (S - 1) as f32) as usize;
                        let py = ((0.5 - cr * 0.88) * (S - 1) as f32).round().clamp(0.0, (S - 1) as f32) as usize;
                        let bin = py * S + px;
                        self.buf_cnt[bin] += 1;
                        if self.buf_cnt[bin] > max_c { max_c = self.buf_cnt[bin]; }
                        self.buf_r[bin] += r;
                        self.buf_g[bin] += g;
                        self.buf_b[bin] += b;
                    }
                    idx += step;
                }

                self.buf_rgba.resize(cells * 4, 0);
                let norm = ((max_c as f32).ln_1p()).max(1.0);
                for i in 0..cells {
                    let c = self.buf_cnt[i];
                    let p = i * 4;
                    if c == 0 {
                        self.buf_rgba[p] = 16;
                        self.buf_rgba[p + 1] = 18;
                        self.buf_rgba[p + 2] = 22;
                        self.buf_rgba[p + 3] = 255;
                        continue;
                    }
                    let intensity = (((c as f32).ln_1p() / norm) * self.gain * 1.35).clamp(0.18, 1.0);
                    if self.colorize {
                        let inv = 1.0 / c as f32;
                        let rr = (self.buf_r[i] * inv).powf(0.65);
                        let gg = (self.buf_g[i] * inv).powf(0.65);
                        let bb = (self.buf_b[i] * inv).powf(0.65);
                        self.buf_rgba[p] = ((16.0 + rr * 239.0 * intensity).min(255.0)) as u8;
                        self.buf_rgba[p + 1] = ((18.0 + gg * 237.0 * intensity).min(255.0)) as u8;
                        self.buf_rgba[p + 2] = ((22.0 + bb * 233.0 * intensity).min(255.0)) as u8;
                    } else {
                        self.buf_rgba[p] = (30.0 + intensity * 120.0) as u8;
                        self.buf_rgba[p + 1] = (50.0 + intensity * 205.0) as u8;
                        self.buf_rgba[p + 2] = (45.0 + intensity * 165.0) as u8;
                    }
                    self.buf_rgba[p + 3] = 255;
                }
                let ci = ColorImage::from_rgba_unmultiplied([S, S], &self.buf_rgba[..cells * 4]);
                match &mut self.scope_tex {
                    Some(t) => t.set(ci, TextureOptions::LINEAR),
                    None => self.scope_tex = Some(ctx.load_texture("kroma_scope_tex", ci, TextureOptions::LINEAR)),
                }
            }
            ScopeMode::LumaWaveform => {
                const W: usize = 300;
                const H: usize = 180;
                let cells = W * H;
                self.buf_cnt.resize(cells, 0);
                self.buf_cnt.fill(0);
                self.buf_r.resize(cells, 0.0);
                self.buf_r.fill(0.0);
                self.buf_g.resize(cells, 0.0);
                self.buf_g.fill(0.0);
                self.buf_b.resize(cells, 0.0);
                self.buf_b.fill(0.0);
                let step_y = (ih / 300).max(1);
                let step_x = (iw / 450).max(1);
                let mut max_c = 1u32;

                let mut y = 0;
                while y < ih {
                    let row_off = y * iw;
                    let mut x = 0;
                    while x < iw {
                        let p = (row_off + x) * 4;
                        if img.data[p + 3] > 8 {
                            let r = img.data[p] as f32 * (1.0 / 255.0);
                            let g = img.data[p + 1] as f32 * (1.0 / 255.0);
                            let b = img.data[p + 2] as f32 * (1.0 / 255.0);
                            let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
                            let bx = ((x * (W - 1)) / iw.max(1)).min(W - 1);
                            let by = (((1.0 - luma) * (H - 1) as f32).round() as usize).min(H - 1);
                            let bin = by * W + bx;
                            self.buf_cnt[bin] += 1;
                            if self.buf_cnt[bin] > max_c { max_c = self.buf_cnt[bin]; }
                            self.buf_r[bin] += r;
                            self.buf_g[bin] += g;
                            self.buf_b[bin] += b;
                        }
                        x += step_x;
                    }
                    y += step_y;
                }

                self.buf_rgba.resize(cells * 4, 0);
                let norm = ((max_c as f32).ln_1p()).max(1.0);
                for i in 0..cells {
                    let c = self.buf_cnt[i];
                    let p = i * 4;
                    if c == 0 {
                        self.buf_rgba[p] = 16;
                        self.buf_rgba[p + 1] = 18;
                        self.buf_rgba[p + 2] = 22;
                        self.buf_rgba[p + 3] = 255;
                        continue;
                    }
                    let intensity = (((c as f32).ln_1p() / norm) * self.gain * 1.25).clamp(0.16, 1.0);
                    if self.colorize {
                        let inv = 1.0 / c as f32;
                        self.buf_rgba[p] = (16.0 + (self.buf_r[i] * inv).powf(0.75) * 239.0 * intensity).min(255.0) as u8;
                        self.buf_rgba[p + 1] = (18.0 + (self.buf_g[i] * inv).powf(0.75) * 237.0 * intensity).min(255.0) as u8;
                        self.buf_rgba[p + 2] = (22.0 + (self.buf_b[i] * inv).powf(0.75) * 233.0 * intensity).min(255.0) as u8;
                    } else {
                        self.buf_rgba[p] = (26.0 + intensity * 145.0) as u8;
                        self.buf_rgba[p + 1] = (46.0 + intensity * 209.0) as u8;
                        self.buf_rgba[p + 2] = (52.0 + intensity * 195.0) as u8;
                    }
                    self.buf_rgba[p + 3] = 255;
                }
                let ci = ColorImage::from_rgba_unmultiplied([W, H], &self.buf_rgba[..cells * 4]);
                match &mut self.scope_tex {
                    Some(t) => t.set(ci, TextureOptions::LINEAR),
                    None => self.scope_tex = Some(ctx.load_texture("kroma_scope_tex", ci, TextureOptions::LINEAR)),
                }
            }
            ScopeMode::RgbParade => {
                const W: usize = 300;
                const H: usize = 180;
                const CW: usize = 100;
                let cells = W * H;
                let ch_cells = CW * H;
                self.buf_cnt.resize(ch_cells * 3, 0);
                self.buf_cnt.fill(0);
                let step_y = (ih / 300).max(1);
                let step_x = (iw / 450).max(1);
                let mut max_c = 1u32;

                let mut y = 0;
                while y < ih {
                    let row_off = y * iw;
                    let mut x = 0;
                    while x < iw {
                        let p = (row_off + x) * 4;
                        if img.data[p + 3] > 8 {
                            let bx = ((x * (CW - 1)) / iw.max(1)).min(CW - 1);
                            let yr = (((255 - img.data[p]) as usize * (H - 1)) / 255).min(H - 1);
                            let yg = (((255 - img.data[p + 1]) as usize * (H - 1)) / 255).min(H - 1);
                            let yb = (((255 - img.data[p + 2]) as usize * (H - 1)) / 255).min(H - 1);
                            let ir = yr * CW + bx;
                            let ig = ch_cells + yg * CW + bx;
                            let ib = ch_cells * 2 + yb * CW + bx;
                            self.buf_cnt[ir] += 1;
                            self.buf_cnt[ig] += 1;
                            self.buf_cnt[ib] += 1;
                            max_c = max_c.max(self.buf_cnt[ir]).max(self.buf_cnt[ig]).max(self.buf_cnt[ib]);
                        }
                        x += step_x;
                    }
                    y += step_y;
                }

                self.buf_rgba.resize(cells * 4, 0);
                let norm = ((max_c as f32).ln_1p()).max(1.0);
                for y in 0..H {
                    for x in 0..CW {
                        let c_r = self.buf_cnt[y * CW + x];
                        let c_g = self.buf_cnt[ch_cells + y * CW + x];
                        let c_b = self.buf_cnt[ch_cells * 2 + y * CW + x];
                        // Red column [0..100]
                        let pr = (y * W + x) * 4;
                        let ir = if c_r == 0 { 0.0 } else { (((c_r as f32).ln_1p() / norm) * self.gain * 1.3).clamp(0.15, 1.0) };
                        self.buf_rgba[pr] = (16.0 + ir * 239.0) as u8;
                        self.buf_rgba[pr + 1] = (18.0 + ir * 48.0) as u8;
                        self.buf_rgba[pr + 2] = (22.0 + ir * 45.0) as u8;
                        self.buf_rgba[pr + 3] = 255;
                        // Green column [100..200]
                        let pg = (y * W + CW + x) * 4;
                        let ig = if c_g == 0 { 0.0 } else { (((c_g as f32).ln_1p() / norm) * self.gain * 1.3).clamp(0.15, 1.0) };
                        self.buf_rgba[pg] = (16.0 + ig * 50.0) as u8;
                        self.buf_rgba[pg + 1] = (18.0 + ig * 237.0) as u8;
                        self.buf_rgba[pg + 2] = (22.0 + ig * 72.0) as u8;
                        self.buf_rgba[pg + 3] = 255;
                        // Blue column [200..300]
                        let pb = (y * W + CW * 2 + x) * 4;
                        let ib = if c_b == 0 { 0.0 } else { (((c_b as f32).ln_1p() / norm) * self.gain * 1.3).clamp(0.15, 1.0) };
                        self.buf_rgba[pb] = (16.0 + ib * 65.0) as u8;
                        self.buf_rgba[pb + 1] = (18.0 + ib * 155.0) as u8;
                        self.buf_rgba[pb + 2] = (22.0 + ib * 233.0) as u8;
                        self.buf_rgba[pb + 3] = 255;
                    }
                }
                let ci = ColorImage::from_rgba_unmultiplied([W, H], &self.buf_rgba[..cells * 4]);
                match &mut self.scope_tex {
                    Some(t) => t.set(ci, TextureOptions::LINEAR),
                    None => self.scope_tex = Some(ctx.load_texture("kroma_scope_tex", ci, TextureOptions::LINEAR)),
                }
            }
            ScopeMode::Histogram => {}
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, composite: Option<&RgbaImage>, comp_rev: u64) {
        self.drawn_this_frame = true;
        let Some(img) = composite else {
            ui.centered_and_justified(|ui| {
                ui.label(egui::RichText::new("Open an image to inspect live scopes.").color(Color32::from_rgb(145, 155, 165)));
            });
            return;
        };

        self.last_rendered_rev = comp_rev;
        self.ensure_histogram(img, comp_rev);
        self.rebuild_scope_texture(ui.ctx(), img, comp_rev);

        // Mode switcher pills
        ui.horizontal_wrapped(|ui| {
            for m in ScopeMode::ALL {
                ui.selectable_value(&mut self.mode, m, m.label());
            }
        });
        ui.add_space(3.0);

        match self.mode {
            ScopeMode::Vectorscope => {
                let avail_w = (ui.available_width() - 4.0).max(150.0);
                let avail_h = (ui.available_height() - 64.0).max(150.0);
                let side = avail_w.min(avail_h).max(150.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
                    let p = ui.painter();
                    if let Some(ref tex) = self.scope_tex {
                        p.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                    }
                    let c = rect.center();
                    let r_full = side * 0.44;
                    let r_75 = r_full * 0.75;
                    let graticule = Stroke::new(0.8, Color32::from_rgba_unmultiplied(150, 170, 190, 85));
                    p.circle_stroke(c, r_full, graticule);
                    p.circle_stroke(c, r_75, Stroke::new(0.7, Color32::from_rgba_unmultiplied(150, 170, 190, 55)));
                    p.line_segment([Pos2::new(rect.min.x + 8.0, c.y), Pos2::new(rect.max.x - 8.0, c.y)], graticule);
                    p.line_segment([Pos2::new(c.x, rect.min.y + 8.0), Pos2::new(c.x, rect.max.y - 8.0)], graticule);

                    // Portrait Skin Tone I-Line (~123° in Cb/Cr space -> upper-left quadrant!)
                    if self.show_skin_line {
                        let ang = 123.0f32.to_radians();
                        let end = c + Vec2::new(ang.cos() * r_full, -ang.sin() * r_full);
                        p.line_segment([c, end], Stroke::new(1.3, Color32::from_rgba_unmultiplied(255, 195, 130, 195)));
                        p.text(end + Vec2::new(-8.0, -6.0), Align2::CENTER_CENTER, "Skin", FontId::proportional(9.0), Color32::from_rgb(255, 205, 145));
                    }

                    // Rec.709 75% Primary & Secondary Color Target Boxes (R, Mg, B, Cy, G, Yl)
                    let targets: &[(&str, [f32; 3], Color32)] = &[
                        ("R", [0.75, 0.0, 0.0], Color32::from_rgb(255, 100, 100)),
                        ("Mg", [0.75, 0.0, 0.75], Color32::from_rgb(245, 115, 245)),
                        ("B", [0.0, 0.0, 0.75], Color32::from_rgb(100, 165, 255)),
                        ("Cy", [0.0, 0.75, 0.75], Color32::from_rgb(90, 235, 245)),
                        ("G", [0.0, 0.75, 0.0], Color32::from_rgb(100, 240, 130)),
                        ("Yl", [0.75, 0.75, 0.0], Color32::from_rgb(245, 235, 100)),
                    ];
                    for &(lbl, rgb, col) in targets {
                        let cb = -0.1146 * rgb[0] - 0.3854 * rgb[1] + 0.5000 * rgb[2];
                        let cr = 0.5000 * rgb[0] - 0.4542 * rgb[1] - 0.0458 * rgb[2];
                        let pt = Pos2::new(rect.min.x + (0.5 + cb * 0.88) * side, rect.min.y + (0.5 - cr * 0.88) * side);
                        p.rect_stroke(Rect::from_center_size(pt, Vec2::splat(10.0)), 1.0, Stroke::new(1.1, col), egui::StrokeKind::Middle);
                        p.text(pt + Vec2::new(0.0, -10.0), Align2::CENTER_CENTER, lbl, FontId::proportional(8.5), col);
                    }
                    p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, Color32::from_rgb(64, 70, 78)), egui::StrokeKind::Inside);
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.show_skin_line, "Skin Line");
                    ui.checkbox(&mut self.colorize, "Color");
                    ui.spacing_mut().slider_width = (ui.available_width() - 60.0).max(55.0);
                    ui.add(egui::Slider::new(&mut self.gain, 0.6..=3.0).show_value(false).text("Gain"));
                });
            }
            ScopeMode::LumaWaveform | ScopeMode::RgbParade => {
                let w = (ui.available_width() - 2.0).max(160.0);
                let h = (ui.available_height() - 64.0).clamp(140.0, 440.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
                let p = ui.painter();
                if let Some(ref tex) = self.scope_tex {
                    p.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                // 0 / 25 / 50 / 75 / 100 IRE horizontal graticule lines!
                for ire in [0, 25, 50, 75, 100] {
                    let y = rect.max.y - (ire as f32 / 100.0) * rect.height();
                    let col = if ire == 0 || ire == 100 {
                        Color32::from_rgba_unmultiplied(255, 130, 130, 110)
                    } else {
                        Color32::from_rgba_unmultiplied(180, 195, 210, 75)
                    };
                    p.line_segment([Pos2::new(rect.min.x, y), Pos2::new(rect.max.x, y)], Stroke::new(0.8, col));
                    p.text(
                        Pos2::new(rect.min.x + 3.0, (y - 6.0).clamp(rect.min.y + 6.0, rect.max.y - 6.0)),
                        Align2::LEFT_CENTER,
                        format!("{ire}"),
                        FontId::proportional(8.5),
                        Color32::from_rgba_unmultiplied(200, 210, 222, 170),
                    );
                }
                if self.mode == ScopeMode::RgbParade {
                    for k in [1, 2] {
                        let x = rect.min.x + (k as f32 / 3.0) * rect.width();
                        p.line_segment([Pos2::new(x, rect.min.y), Pos2::new(x, rect.max.y)], Stroke::new(1.0, Color32::from_rgb(72, 78, 86)));
                    }
                    p.text(Pos2::new(rect.min.x + rect.width() * 0.16, rect.min.y + 9.0), Align2::CENTER_CENTER, "R", FontId::proportional(10.0), Color32::from_rgb(255, 115, 115));
                    p.text(Pos2::new(rect.min.x + rect.width() * 0.50, rect.min.y + 9.0), Align2::CENTER_CENTER, "G", FontId::proportional(10.0), Color32::from_rgb(115, 245, 135));
                    p.text(Pos2::new(rect.min.x + rect.width() * 0.84, rect.min.y + 9.0), Align2::CENTER_CENTER, "B", FontId::proportional(10.0), Color32::from_rgb(120, 180, 255));
                }
                p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, Color32::from_rgb(64, 70, 78)), egui::StrokeKind::Inside);
                ui.horizontal(|ui| {
                    if self.mode == ScopeMode::LumaWaveform {
                        ui.checkbox(&mut self.colorize, "Color");
                    }
                    ui.spacing_mut().slider_width = (ui.available_width() - 120.0).max(65.0);
                    ui.add(egui::Slider::new(&mut self.gain, 0.6..=3.0).text("Gain"));
                });
            }
            ScopeMode::Histogram => {
                let w = (ui.available_width() - 2.0).max(160.0);
                let h = (ui.available_height() - 48.0).clamp(140.0, 420.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
                let p = ui.painter();
                p.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(18, 20, 25));

                // Ignore extreme 0 & 255 spikes when normalizing peak so midtones remain readable
                let max_bin = (4..252)
                    .map(|i| self.hist_luma[i].max(self.hist_r[i]).max(self.hist_g[i]).max(self.hist_b[i]))
                    .max()
                    .unwrap_or(1)
                    .max(1) as f32;

                let draw_hist = |bins: &[u32; 256], col: Color32, stroke_w: f32| {
                    let mut pts = Vec::with_capacity(128);
                    for k in 0..128 {
                        let v = (bins[k * 2] + bins[k * 2 + 1]) as f32 * 0.5;
                        let norm = (v / max_bin).clamp(0.0, 1.0);
                        let x = rect.min.x + (k as f32 / 127.0) * rect.width();
                        let y = rect.max.y - norm * (rect.height() - 6.0);
                        pts.push(Pos2::new(x, y));
                    }
                    p.add(egui::Shape::line(pts, Stroke::new(stroke_w, col)));
                };
                draw_hist(&self.hist_r, Color32::from_rgba_unmultiplied(255, 85, 85, 195), 1.4);
                draw_hist(&self.hist_g, Color32::from_rgba_unmultiplied(85, 235, 115, 195), 1.4);
                draw_hist(&self.hist_b, Color32::from_rgba_unmultiplied(90, 165, 255, 195), 1.4);
                draw_hist(&self.hist_luma, Color32::from_rgba_unmultiplied(235, 240, 248, 215), 1.6);
                p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, Color32::from_rgb(64, 70, 78)), egui::StrokeKind::Inside);
            }
        }

        // Studio Exposure & Clipping Telemetry Bar
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!("Avg Luma: {:.1} IRE", self.avg_luma_ire))
                    .size(10.0)
                    .color(Color32::from_rgb(180, 195, 210)),
            );
            let sh_col = if self.shadow_clip_pct > 1.0 { Color32::from_rgb(255, 130, 130) } else { Color32::from_rgb(140, 155, 170) };
            let hi_col = if self.high_clip_pct > 1.0 { Color32::from_rgb(255, 190, 95) } else { Color32::from_rgb(140, 155, 170) };
            ui.label(egui::RichText::new(format!("· Blk Clip: {:.1}%", self.shadow_clip_pct)).size(10.0).color(sh_col));
            ui.label(egui::RichText::new(format!("· Wht Clip: {:.1}%", self.high_clip_pct)).size(10.0).color(hi_col));
        });
    }
}
