//! Modular Canvas Tool States & Overlays for Kroma:
//! - Pro Photo Crop Tool (Freeform, Original, 1:1, 4:5, 2:3, 3:4, 16:9, Custom + Rule of Thirds, Golden Ratio, Golden Spiral!)
//! - Interactive Gradient Tool (Linear / Radial live vector preview)
//! - Classic Selection Tool (Rect, Ellipse, Freehand Lasso, Magic Wand + fast GPU Marching Ants overlay)
//! - Real-Time Liquify & Mesh Warp (`mod-liquify` live preview + Freeze Mask + optional wireframe mesh!)

use egui::{Color32, ColorImage, CornerRadius, FontId, Painter, Pos2, Rect, Stroke, TextureHandle, TextureOptions, Vec2};
use kroma_core::{Document, GradientKind, SelectionOp};
use mod_liquify::{LiquifyMesh, LiquifyMode};

// =============================================================================
// 1. PRO PHOTO CROP TOOL
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropAspect {
    Freeform,
    Original,
    R1x1,
    R4x5,
    R2x3,
    R3x4,
    R16x9,
    Custom,
}

impl CropAspect {
    pub const ALL: [CropAspect; 8] = [
        CropAspect::Freeform,
        CropAspect::Original,
        CropAspect::R1x1,
        CropAspect::R4x5,
        CropAspect::R2x3,
        CropAspect::R3x4,
        CropAspect::R16x9,
        CropAspect::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Freeform => "Freeform",
            Self::Original => "Original Ratio",
            Self::R1x1 => "1:1 (Square)",
            Self::R4x5 => "4:5 (Portrait 8×10)",
            Self::R2x3 => "2:3 (35mm)",
            Self::R3x4 => "3:4",
            Self::R16x9 => "16:9 (Widescreen)",
            Self::Custom => "Custom W:H",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropGuide {
    RuleOfThirds,
    GoldenRatio,
    GoldenSpiral,
    Diagonals,
    None,
}

impl CropGuide {
    pub const ALL: [CropGuide; 5] = [
        CropGuide::RuleOfThirds,
        CropGuide::GoldenRatio,
        CropGuide::GoldenSpiral,
        CropGuide::Diagonals,
        CropGuide::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::RuleOfThirds => "Rule of Thirds",
            Self::GoldenRatio => "Golden Ratio (Phi)",
            Self::GoldenSpiral => "Golden Spiral",
            Self::Diagonals => "Diagonals & Center",
            Self::None => "No Grid",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropDrag {
    None,
    Move,
    TL,
    TR,
    BR,
    BL,
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub struct CropToolState {
    /// Active crop rectangle `[x0, y0, x1, y1]` in document pixel coordinates.
    pub rect: Option<[f32; 4]>,
    pub aspect: CropAspect,
    pub custom_w: f32,
    pub custom_h: f32,
    pub flipped: bool,
    pub guide: CropGuide,
    pub spiral_orient: u8,
    pub drag: CropDrag,
    pub drag_start_doc: [f32; 2],
    pub start_rect: [f32; 4],
}

impl Default for CropToolState {
    fn default() -> Self {
        Self {
            rect: None,
            aspect: CropAspect::Freeform,
            custom_w: 4.0,
            custom_h: 5.0,
            flipped: false,
            guide: CropGuide::RuleOfThirds,
            spiral_orient: 0,
            drag: CropDrag::None,
            drag_start_doc: [0.0, 0.0],
            start_rect: [0.0, 0.0, 100.0, 100.0],
        }
    }
}

impl CropToolState {
    pub fn ensure_initialized(&mut self, doc_w: u32, doc_h: u32) -> [f32; 4] {
        let dw = doc_w.max(1) as f32;
        let dh = doc_h.max(1) as f32;
        if let Some(r) = self.rect {
            if r[2] <= dw + 1.0 && r[3] <= dh + 1.0 && (r[2] - r[0]) >= 8.0 && (r[3] - r[1]) >= 8.0 {
                return r;
            }
        }
        let r = [0.0, 0.0, dw, dh];
        self.rect = Some(r);
        r
    }

    pub fn reset(&mut self, doc_w: u32, doc_h: u32) {
        self.rect = Some([0.0, 0.0, doc_w.max(1) as f32, doc_h.max(1) as f32]);
        self.drag = CropDrag::None;
    }

    pub fn target_ratio(&self, doc_w: u32, doc_h: u32) -> Option<f32> {
        let base = match self.aspect {
            CropAspect::Freeform => return None,
            CropAspect::Original => doc_w.max(1) as f32 / doc_h.max(1) as f32,
            CropAspect::R1x1 => 1.0,
            CropAspect::R4x5 => 4.0 / 5.0,
            CropAspect::R2x3 => 2.0 / 3.0,
            CropAspect::R3x4 => 3.0 / 4.0,
            CropAspect::R16x9 => 16.0 / 9.0,
            CropAspect::Custom => self.custom_w.max(0.1) / self.custom_h.max(0.1),
        };
        if self.flipped && self.aspect != CropAspect::R1x1 {
            Some(1.0 / base)
        } else {
            Some(base)
        }
    }

    /// Re-fits the current crop box cleanly around its center to match the active aspect ratio.
    pub fn fit_aspect(&mut self, doc_w: u32, doc_h: u32) {
        let dw = doc_w.max(1) as f32;
        let dh = doc_h.max(1) as f32;
        let cur = self.ensure_initialized(doc_w, doc_h);
        let Some(ratio) = self.target_ratio(doc_w, doc_h) else {
            return;
        };
        let cx = ((cur[0] + cur[2]) * 0.5).clamp(4.0, dw - 4.0);
        let cy = ((cur[1] + cur[3]) * 0.5).clamp(4.0, dh - 4.0);
        let cw = (cur[2] - cur[0]).max(16.0);
        let ch = (cur[3] - cur[1]).max(16.0);

        let (mut nw, mut nh) = if cw / ch > ratio {
            (ch * ratio, ch)
        } else {
            (cw, cw / ratio)
        };
        if nw > dw {
            nw = dw;
            nh = dw / ratio;
        }
        if nh > dh {
            nh = dh;
            nw = dh * ratio;
        }
        let x0 = (cx - nw * 0.5).clamp(0.0, (dw - nw).max(0.0));
        let y0 = (cy - nh * 0.5).clamp(0.0, (dh - nh).max(0.0));
        self.rect = Some([x0, y0, (x0 + nw).min(dw), (y0 + nh).min(dh)]);
    }

    pub fn update_drag(&mut self, dp: [f32; 2], doc_w: u32, doc_h: u32) {
        let dw = doc_w.max(1) as f32;
        let dh = doc_h.max(1) as f32;
        let dx = dp[0] - self.drag_start_doc[0];
        let dy = dp[1] - self.drag_start_doc[1];
        let [mut x0, mut y0, mut x1, mut y1] = self.start_rect;
        let min_s = 16.0f32.min(dw).min(dh);

        if self.drag == CropDrag::Move {
            let w = x1 - x0;
            let h = y1 - y0;
            let nx0 = (x0 + dx).clamp(0.0, (dw - w).max(0.0));
            let ny0 = (y0 + dy).clamp(0.0, (dh - h).max(0.0));
            self.rect = Some([nx0, ny0, nx0 + w, ny0 + h]);
            return;
        }

        match self.drag {
            CropDrag::TL => {
                x0 = (x0 + dx).clamp(0.0, x1 - min_s);
                y0 = (y0 + dy).clamp(0.0, y1 - min_s);
            }
            CropDrag::TR => {
                x1 = (x1 + dx).clamp(x0 + min_s, dw);
                y0 = (y0 + dy).clamp(0.0, y1 - min_s);
            }
            CropDrag::BR => {
                x1 = (x1 + dx).clamp(x0 + min_s, dw);
                y1 = (y1 + dy).clamp(y0 + min_s, dh);
            }
            CropDrag::BL => {
                x0 = (x0 + dx).clamp(0.0, x1 - min_s);
                y1 = (y1 + dy).clamp(y0 + min_s, dh);
            }
            CropDrag::Top => {
                y0 = (y0 + dy).clamp(0.0, y1 - min_s);
            }
            CropDrag::Bottom => {
                y1 = (y1 + dy).clamp(y0 + min_s, dh);
            }
            CropDrag::Left => {
                x0 = (x0 + dx).clamp(0.0, x1 - min_s);
            }
            CropDrag::Right => {
                x1 = (x1 + dx).clamp(x0 + min_s, dw);
            }
            _ => {}
        }

        // Enforce locked aspect ratio cleanly from the opposite anchor!
        if let Some(ratio) = self.target_ratio(doc_w, doc_h) {
            let mut w = (x1 - x0).max(min_s);
            let mut h = (y1 - y0).max(min_s);
            match self.drag {
                CropDrag::Left | CropDrag::Right => {
                    h = (w / ratio).clamp(min_s, dh);
                    w = h * ratio;
                    let cy = (self.start_rect[1] + self.start_rect[3]) * 0.5;
                    y0 = (cy - h * 0.5).clamp(0.0, (dh - h).max(0.0));
                    y1 = y0 + h;
                    if self.drag == CropDrag::Left { x0 = (x1 - w).max(0.0); } else { x1 = (x0 + w).min(dw); }
                }
                CropDrag::Top | CropDrag::Bottom => {
                    w = (h * ratio).clamp(min_s, dw);
                    h = w / ratio;
                    let cx = (self.start_rect[0] + self.start_rect[2]) * 0.5;
                    x0 = (cx - w * 0.5).clamp(0.0, (dw - w).max(0.0));
                    x1 = x0 + w;
                    if self.drag == CropDrag::Top { y0 = (y1 - h).max(0.0); } else { y1 = (y0 + h).min(dh); }
                }
                CropDrag::TL | CropDrag::TR | CropDrag::BR | CropDrag::BL => {
                    if w / h > ratio {
                        w = h * ratio;
                    } else {
                        h = w / ratio;
                    }
                    match self.drag {
                        CropDrag::TL => {
                            x0 = (x1 - w).max(0.0);
                            y0 = (y1 - h).max(0.0);
                        }
                        CropDrag::TR => {
                            x1 = (x0 + w).min(dw);
                            y0 = (y1 - h).max(0.0);
                        }
                        CropDrag::BR => {
                            x1 = (x0 + w).min(dw);
                            y1 = (y0 + h).min(dh);
                        }
                        CropDrag::BL => {
                            x0 = (x1 - w).max(0.0);
                            y1 = (y0 + h).min(dh);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        self.rect = Some([x0, y0, x1, y1]);
    }

    pub fn draw_overlay(
        &self,
        painter: &Painter,
        img_rect: Rect,
        doc_w: u32,
        doc_h: u32,
        to_screen: impl Fn([f32; 2]) -> Pos2,
    ) {
        let Some(r) = self.rect else { return };
        let tl = to_screen([r[0], r[1]]);
        let br = to_screen([r[2], r[3]]);
        let crop_scr = Rect::from_min_max(tl, br);

        // 1. Dark dimmed curtain outside the crop area
        let dim = Color32::from_black_alpha(155);
        if crop_scr.min.y > img_rect.min.y {
            painter.rect_filled(Rect::from_min_max(img_rect.min, Pos2::new(img_rect.max.x, crop_scr.min.y)), 0.0, dim);
        }
        if crop_scr.max.y < img_rect.max.y {
            painter.rect_filled(Rect::from_min_max(Pos2::new(img_rect.min.x, crop_scr.max.y), img_rect.max), 0.0, dim);
        }
        if crop_scr.min.x > img_rect.min.x {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(img_rect.min.x, crop_scr.min.y), Pos2::new(crop_scr.min.x, crop_scr.max.y)),
                0.0,
                dim,
            );
        }
        if crop_scr.max.x < img_rect.max.x {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(crop_scr.max.x, crop_scr.min.y), Pos2::new(img_rect.max.x, crop_scr.max.y)),
                0.0,
                dim,
            );
        }

        // 2. Composition Guide Lines (Rule of Thirds / Golden Ratio / Golden Spiral / Diagonals)
        let guide_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 165));
        let gold_stroke = Stroke::new(1.3, Color32::from_rgba_unmultiplied(255, 215, 100, 195));
        match self.guide {
            CropGuide::RuleOfThirds => {
                for f in [1.0 / 3.0, 2.0 / 3.0] {
                    let x = crop_scr.min.x + crop_scr.width() * f;
                    let y = crop_scr.min.y + crop_scr.height() * f;
                    painter.line_segment([Pos2::new(x, crop_scr.min.y), Pos2::new(x, crop_scr.max.y)], guide_stroke);
                    painter.line_segment([Pos2::new(crop_scr.min.x, y), Pos2::new(crop_scr.max.x, y)], guide_stroke);
                }
            }
            CropGuide::GoldenRatio => {
                // Phi divisions: 0.381966 and 0.618034
                for f in [0.381966f32, 0.618034f32] {
                    let x = crop_scr.min.x + crop_scr.width() * f;
                    let y = crop_scr.min.y + crop_scr.height() * f;
                    painter.line_segment([Pos2::new(x, crop_scr.min.y), Pos2::new(x, crop_scr.max.y)], gold_stroke);
                    painter.line_segment([Pos2::new(crop_scr.min.x, y), Pos2::new(crop_scr.max.x, y)], gold_stroke);
                }
            }
            CropGuide::GoldenSpiral => {
                draw_golden_spiral(painter, crop_scr, self.spiral_orient, gold_stroke);
            }
            CropGuide::Diagonals => {
                painter.line_segment([crop_scr.left_top(), crop_scr.right_bottom()], guide_stroke);
                painter.line_segment([crop_scr.right_top(), crop_scr.left_bottom()], guide_stroke);
                let c = crop_scr.center();
                painter.line_segment([Pos2::new(c.x, crop_scr.min.y), Pos2::new(c.x, crop_scr.max.y)], Stroke::new(0.8, Color32::from_rgba_unmultiplied(255, 255, 255, 110)));
                painter.line_segment([Pos2::new(crop_scr.min.x, c.y), Pos2::new(crop_scr.max.x, c.y)], Stroke::new(0.8, Color32::from_rgba_unmultiplied(255, 255, 255, 110)));
            }
            CropGuide::None => {}
        }

        // 3. Crisp Crop Frame + Bold L-Corner Brackets + Edge Mid-Handles
        painter.rect_stroke(crop_scr, 0.0, Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Middle);
        let b_len = 16.0f32.min(crop_scr.width() * 0.25).min(crop_scr.height() * 0.25);
        let bracket = Stroke::new(3.2, Color32::from_rgb(255, 210, 95));
        // TL, TR, BR, BL corner brackets
        painter.line_segment([crop_scr.left_top(), crop_scr.left_top() + Vec2::new(b_len, 0.0)], bracket);
        painter.line_segment([crop_scr.left_top(), crop_scr.left_top() + Vec2::new(0.0, b_len)], bracket);
        painter.line_segment([crop_scr.right_top(), crop_scr.right_top() + Vec2::new(-b_len, 0.0)], bracket);
        painter.line_segment([crop_scr.right_top(), crop_scr.right_top() + Vec2::new(0.0, b_len)], bracket);
        painter.line_segment([crop_scr.right_bottom(), crop_scr.right_bottom() + Vec2::new(-b_len, 0.0)], bracket);
        painter.line_segment([crop_scr.right_bottom(), crop_scr.right_bottom() + Vec2::new(0.0, -b_len)], bracket);
        painter.line_segment([crop_scr.left_bottom(), crop_scr.left_bottom() + Vec2::new(b_len, 0.0)], bracket);
        painter.line_segment([crop_scr.left_bottom(), crop_scr.left_bottom() + Vec2::new(0.0, -b_len)], bracket);

        // Edge mid-bars
        let e_len = 12.0;
        let mid_x = crop_scr.center().x;
        let mid_y = crop_scr.center().y;
        painter.line_segment([Pos2::new(mid_x - e_len, crop_scr.min.y), Pos2::new(mid_x + e_len, crop_scr.min.y)], bracket);
        painter.line_segment([Pos2::new(mid_x - e_len, crop_scr.max.y), Pos2::new(mid_x + e_len, crop_scr.max.y)], bracket);
        painter.line_segment([Pos2::new(crop_scr.min.x, mid_y - e_len), Pos2::new(crop_scr.min.x, mid_y + e_len)], bracket);
        painter.line_segment([Pos2::new(crop_scr.max.x, mid_y - e_len), Pos2::new(crop_scr.max.x, mid_y + e_len)], bracket);

        // 4. Live Pixel Dimensions Badge
        let cw = (r[2] - r[0]).round().max(1.0) as u32;
        let ch = (r[3] - r[1]).round().max(1.0) as u32;
        let _ = (doc_w, doc_h);
        let badge = Rect::from_center_size(Pos2::new(mid_x, crop_scr.max.y + 16.0), Vec2::new(150.0, 22.0));
        painter.rect_filled(badge, CornerRadius::same(4), Color32::from_black_alpha(205));
        painter.text(
            badge.center(),
            egui::Align2::CENTER_CENTER,
            format!("{cw} × {ch} px"),
            FontId::proportional(11.0),
            Color32::from_rgb(255, 225, 130),
        );
    }
}

/// Draws a genuine 7-iteration Fibonacci Golden Spiral + subtle phi rectangles inside `rect`!
fn draw_golden_spiral(painter: &Painter, rect: Rect, orient: u8, stroke: Stroke) {
    let flip_x = (orient & 1) != 0;
    let flip_y = (orient & 2) != 0;
    let map_pt = |u: f32, v: f32| -> Pos2 {
        let uu = if flip_x { 1.0 - u } else { u };
        let vv = if flip_y { 1.0 - v } else { v };
        Pos2::new(rect.min.x + uu * rect.width(), rect.min.y + vv * rect.height())
    };

    let phi_inv = 0.6180339887f32;
    let (mut x0, mut y0, mut x1, mut y1) = (0.0f32, 0.0f32, 1.0f32, 1.0f32);
    let sub_stroke = Stroke::new(0.7, Color32::from_rgba_unmultiplied(255, 215, 100, 95));
    let mut spiral_pts: Vec<Pos2> = Vec::with_capacity(140);

    for step in 0..7 {
        let w = x1 - x0;
        let h = y1 - y0;
        let (arc_cx, arc_cy, rx, ry, a_start, a_end) = match step % 4 {
            0 => {
                // Cut left square
                let split = x0 + w * phi_inv;
                painter.line_segment([map_pt(split, y0), map_pt(split, y1)], sub_stroke);
                let res = (split, y1, split - x0, h, std::f32::consts::PI, 1.5 * std::f32::consts::PI);
                x0 = split;
                res
            }
            1 => {
                // Cut top square
                let split = y0 + h * phi_inv;
                painter.line_segment([map_pt(x0, split), map_pt(x1, split)], sub_stroke);
                let res = (x0, split, w, split - y0, 1.5 * std::f32::consts::PI, std::f32::consts::TAU);
                y0 = split;
                res
            }
            2 => {
                // Cut right square
                let split = x1 - w * phi_inv;
                painter.line_segment([map_pt(split, y0), map_pt(split, y1)], sub_stroke);
                let res = (split, y0, x1 - split, h, 0.0, 0.5 * std::f32::consts::PI);
                x1 = split;
                res
            }
            _ => {
                // Cut bottom square
                let split = y1 - h * phi_inv;
                painter.line_segment([map_pt(x0, split), map_pt(x1, split)], sub_stroke);
                let res = (x1, split, w, y1 - split, 0.5 * std::f32::consts::PI, std::f32::consts::PI);
                y1 = split;
                res
            }
        };

        let segs = 16;
        for k in 0..=segs {
            let t = k as f32 / segs as f32;
            let ang = a_start + (a_end - a_start) * t;
            let u = arc_cx + ang.cos() * rx;
            let v = arc_cy + ang.sin() * ry;
            spiral_pts.push(map_pt(u, v));
        }
    }
    painter.add(egui::Shape::line(spiral_pts, stroke));
}

// =============================================================================
// 2. INTERACTIVE GRADIENT TOOL
// =============================================================================

#[derive(Clone, Debug)]
pub struct GradientToolState {
    pub kind: GradientKind,
    pub transparent_b: bool,
    pub reverse: bool,
    pub color_b: [u8; 4],
    pub dragging: bool,
    pub start_doc: [f32; 2],
    pub end_doc: [f32; 2],
}

impl Default for GradientToolState {
    fn default() -> Self {
        Self {
            kind: GradientKind::Linear,
            transparent_b: true,
            reverse: false,
            color_b: [0, 0, 0, 255],
            dragging: false,
            start_doc: [0.0, 0.0],
            end_doc: [0.0, 0.0],
        }
    }
}

// =============================================================================
// 3. CLASSIC SELECTION TOOLS + FAST GPU MARCHING ANTS
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectSubTool {
    Rect,
    Ellipse,
    Lasso,
    MagicWand,
}

impl SelectSubTool {
    pub const ALL: [SelectSubTool; 4] = [
        SelectSubTool::Rect,
        SelectSubTool::Ellipse,
        SelectSubTool::Lasso,
        SelectSubTool::MagicWand,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rect => "Rect Marquee",
            Self::Ellipse => "Ellipse",
            Self::Lasso => "Free Lasso",
            Self::MagicWand => "Magic Wand",
        }
    }
}

pub struct SelectToolState {
    pub sub_tool: SelectSubTool,
    pub op: SelectionOp,
    pub feather_px: f32,
    pub wand_tolerance: f32,
    pub wand_contiguous: bool,
    pub dragging: bool,
    pub start_doc: [f32; 2],
    pub end_doc: [f32; 2],
    pub lasso_pts: Vec<[f32; 2]>,
    /// 4 pre-baked animated Marching Ants phase textures (rebuilt ONLY when selection changes -> 0% CPU per frame!).
    pub contour_frames: [Option<TextureHandle>; 4],
    pub contour_dirty: bool,
}

impl Default for SelectToolState {
    fn default() -> Self {
        Self {
            sub_tool: SelectSubTool::Rect,
            op: SelectionOp::Replace,
            feather_px: 0.0,
            wand_tolerance: 28.0,
            wand_contiguous: true,
            dragging: false,
            start_doc: [0.0, 0.0],
            end_doc: [0.0, 0.0],
            lasso_pts: Vec::new(),
            contour_frames: [None, None, None, None],
            contour_dirty: false,
        }
    }
}

impl SelectToolState {
    /// Returns the animated Marching Ants frame for the current timestamp (0% CPU when unfocused!).
    pub fn active_contour_texture(&self, ctx: &egui::Context) -> Option<&TextureHandle> {
        let phase = ((ctx.input(|i| i.time) * 6.0) as usize) % 4;
        if self.contour_frames[phase].is_some() {
            if ctx.input(|i| i.focused) {
                ctx.request_repaint_after(std::time::Duration::from_millis(166));
            }
            self.contour_frames[phase].as_ref()
        } else {
            None
        }
    }

    /// Pre-bakes 4 crisp animated Marching Ants phase frames ONLY when selection changes!
    pub fn sync_contour_texture(&mut self, ctx: &egui::Context, doc: &Document) {
        if !self.contour_dirty {
            return;
        }
        self.contour_dirty = false;
        let Some(ref sel) = doc.selection else {
            self.contour_frames = [None, None, None, None];
            return;
        };
        let sw = sel.width as usize;
        let sh = sel.height as usize;
        if sw == 0 || sh == 0 {
            self.contour_frames = [None, None, None, None];
            return;
        }
        let max_s = sw.max(sh);
        let scale = if max_s > 1280 { 1280.0 / max_s as f32 } else { 1.0 };
        let tw = ((sw as f32 * scale).round() as usize).max(2);
        let th = ((sh as f32 * scale).round() as usize).max(2);

        let mut grid = vec![false; tw * th];
        for y in 0..th {
            let sy = (((y as f32 + 0.5) * sh as f32 / th as f32) as usize).min(sh - 1);
            for x in 0..tw {
                let sx = (((x as f32 + 0.5) * sw as f32 / tw as f32) as usize).min(sw - 1);
                grid[y * tw + x] = sel.data[sy * sw + sx] >= 128;
            }
        }

        let mut edges: Vec<(usize, usize)> = Vec::new();
        for y in 0..th {
            for x in 0..tw {
                if !grid[y * tw + x] {
                    continue;
                }
                let is_edge = x == 0
                    || y == 0
                    || x + 1 == tw
                    || y + 1 == th
                    || !grid[y * tw + (x - 1)]
                    || !grid[y * tw + (x + 1)]
                    || !grid[(y - 1) * tw + x]
                    || !grid[(y + 1) * tw + x];
                if is_edge {
                    edges.push((x, y));
                }
            }
        }

        for phase in 0..4usize {
            let mut rgba = vec![0u8; tw * th * 4];
            for &(x, y) in &edges {
                let p = (y * tw + x) * 4;
                let dash = ((x + y + phase * 2) / 4) % 2 == 0;
                if dash {
                    rgba[p] = 255;
                    rgba[p + 1] = 255;
                    rgba[p + 2] = 255;
                    rgba[p + 3] = 248;
                } else {
                    rgba[p] = 18;
                    rgba[p + 1] = 22;
                    rgba[p + 2] = 30;
                    rgba[p + 3] = 248;
                }
            }
            let ci = ColorImage::from_rgba_unmultiplied([tw, th], &rgba);
            match &mut self.contour_frames[phase] {
                Some(tex) => tex.set(ci, TextureOptions::NEAREST),
                None => {
                    self.contour_frames[phase] = Some(ctx.load_texture(
                        format!("kroma_sel_ants_{phase}"),
                        ci,
                        TextureOptions::NEAREST,
                    ));
                }
            }
        }
    }
}

// =============================================================================
// 4. REAL-TIME LIQUIFY & MESH WARP STATE
// =============================================================================

pub struct LiquifyToolState {
    pub mesh: LiquifyMesh,
    pub mode: LiquifyMode,
    pub strength: f32,
    pub show_mesh: bool,
    pub show_freeze: bool,
    pub dragging: bool,
    pub last_doc_pos: Option<[f32; 2]>,
    /// When `Some(layer_id)`, strokes edit this non-destructive `AdjustmentSpec::Liquify` layer live!
    pub editing_layer_id: Option<u64>,
    pub editing_layer_rev: u64,
    /// Document snapshot taken at stroke start for crisp per-stroke Undo on Liquify Filter Layers.
    pub stroke_undo_snap: Option<Document>,
    pub preview_tex: Option<TextureHandle>,
    pub preview_doc_rect: Option<[u32; 4]>,
    pub last_preview_key: Option<(u64, usize, u64, [u32; 4], u32, u32)>,
    pub vp_doc_cache: Option<(u64, usize, [u32; 4], u32, u32, Document)>,
    /// Cached unwarped composite of the visible viewport below the active Liquify Filter Layer.
    pub filter_base_cache: Option<(u64, u64, [u32; 4], u32, u32, kroma_core::RgbaImage)>,
    pub freeze_tex: Option<TextureHandle>,
    pub last_freeze_rev: Option<u64>,
}

impl Default for LiquifyToolState {
    fn default() -> Self {
        Self {
            mesh: LiquifyMesh::default(),
            mode: LiquifyMode::Push,
            strength: 0.65,
            show_mesh: false,
            show_freeze: true,
            dragging: false,
            last_doc_pos: None,
            editing_layer_id: None,
            editing_layer_rev: 0,
            stroke_undo_snap: None,
            preview_tex: None,
            preview_doc_rect: None,
            last_preview_key: None,
            vp_doc_cache: None,
            filter_base_cache: None,
            freeze_tex: None,
            last_freeze_rev: None,
        }
    }
}

impl LiquifyToolState {
    pub fn reset(&mut self) {
        self.mesh.reset();
        self.dragging = false;
        self.last_doc_pos = None;
        self.editing_layer_id = None;
        self.editing_layer_rev = 0;
        self.stroke_undo_snap = None;
        self.preview_tex = None;
        self.preview_doc_rect = None;
        self.last_preview_key = None;
        self.vp_doc_cache = None;
        self.filter_base_cache = None;
        self.freeze_tex = None;
        self.last_freeze_rev = None;
    }

    pub fn sync_freeze_texture(&mut self, ctx: &egui::Context) {
        if !self.mesh.has_freeze() {
            self.freeze_tex = None;
            self.last_freeze_rev = None;
            return;
        }
        if self.last_freeze_rev == Some(self.mesh.revision) && self.freeze_tex.is_some() {
            return;
        }
        self.last_freeze_rev = Some(self.mesh.revision);
        let (gw, gh) = (self.mesh.gw, self.mesh.gh);
        let mut rgba = vec![0u8; gw * gh * 4];
        for i in 0..(gw * gh) {
            let f = self.mesh.freeze[i].clamp(0.0, 1.0);
            if f > 0.02 {
                let p = i * 4;
                rgba[p] = 240;
                rgba[p + 1] = 60;
                rgba[p + 2] = 95;
                rgba[p + 3] = (f * 130.0) as u8;
            }
        }
        let ci = ColorImage::from_rgba_unmultiplied([gw, gh], &rgba);
        match &mut self.freeze_tex {
            Some(tex) => tex.set(ci, TextureOptions::LINEAR),
            None => self.freeze_tex = Some(ctx.load_texture("kroma_liq_freeze", ci, TextureOptions::LINEAR)),
        }
    }

    pub fn draw_mesh_wireframe(&self, painter: &Painter, img_rect: Rect) {
        let step = 8usize;
        let stroke = Stroke::new(0.9, Color32::from_rgba_unmultiplied(110, 225, 255, 130));
        let gw = self.mesh.gw;
        let gh = self.mesh.gh;
        let pt = |gx: usize, gy: usize| -> Pos2 {
            let u = gx as f32 / (gw - 1) as f32;
            let v = gy as f32 / (gh - 1) as f32;
            let d = self.mesh.disp[gy * gw + gx];
            // Invert displacement visually so mesh grid bends WITH the pixels!
            Pos2::new(
                img_rect.min.x + (u - d[0]) * img_rect.width(),
                img_rect.min.y + (v - d[1]) * img_rect.height(),
            )
        };
        for gy in (0..gh).step_by(step) {
            let mut line = Vec::with_capacity(gw / step + 2);
            for gx in (0..gw).step_by(step) {
                line.push(pt(gx, gy));
            }
            line.push(pt(gw - 1, gy));
            painter.add(egui::Shape::line(line, stroke));
        }
        for gx in (0..gw).step_by(step) {
            let mut line = Vec::with_capacity(gh / step + 2);
            for gy in (0..gh).step_by(step) {
                line.push(pt(gx, gy));
            }
            line.push(pt(gx, gh - 1));
            painter.add(egui::Shape::line(line, stroke));
        }
    }
}
