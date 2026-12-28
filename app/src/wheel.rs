//! Two-Tier Extending Category Pop-up Radial Wheel + Collapsible Tool Settings Drawer!
//!
//! - **Inner Ring**: 5 spacious, uncrowded Studio Tool Categories
//!   (`Brushes`, `Retouch`, `Transform`, `Select & AI`, `Gradient`).
//! - **Outer Extending Partial Arc**: Hovering or clicking any inner category smoothly extends
//!   a curved outer arc right beside that sector showing ONLY the tools in that category!
//! - **Collapsible Settings Drawer**: Positioned cleanly outside the outer arc (zero overlap!),
//!   stays open while selecting tools & tweaking settings, and auto-dismisses when cursor moves out onto the canvas!

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use kroma_core::{BrushParams, ModuleRegistry, ToolKind};

const HUB_R: f32 = 48.0;
const CAT_RING_R: f32 = 82.0;
const CAT_OUTER_R: f32 = 112.0;
const CAT_SLOT_R: f32 = 22.0;

const SUB_INNER_R: f32 = 118.0;
const SUB_RING_R: f32 = 148.0;
const SUB_OUTER_R: f32 = 176.0;
const SUB_SLOT_R: f32 = 20.0;

const DRAWER_GAP: f32 = 16.0;
const DRAWER_W: f32 = 244.0;
const DRAWER_H: f32 = 330.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelCategory {
    Brushes,
    Retouch,
    Transform,
    SelectAi,
    Gradient,
}

impl WheelCategory {
    pub const ALL: [WheelCategory; 5] = [
        WheelCategory::Brushes,
        WheelCategory::Retouch,
        WheelCategory::Transform,
        WheelCategory::SelectAi,
        WheelCategory::Gradient,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Brushes => "Brushes",
            Self::Retouch => "Retouch",
            Self::Transform => "Transform",
            Self::SelectAi => "Select & AI",
            Self::Gradient => "Gradient",
        }
    }

    pub fn icon_id(self) -> &'static str {
        match self {
            Self::Brushes => "kroma.brush.soft",
            Self::Retouch => "kroma.retouch.heal",
            Self::Transform => "kroma.transform.free",
            Self::SelectAi => "kroma.select.classic",
            Self::Gradient => "kroma.paint.gradient",
        }
    }

    pub fn accent(self) -> Color32 {
        match self {
            Self::Brushes => Color32::from_rgb(100, 200, 255),
            Self::Retouch => Color32::from_rgb(120, 235, 175),
            Self::Transform => Color32::from_rgb(255, 205, 100),
            Self::SelectAi => Color32::from_rgb(160, 230, 255),
            Self::Gradient => Color32::from_rgb(215, 165, 255),
        }
    }

    pub fn of_kind(kind: ToolKind) -> Self {
        match kind {
            ToolKind::Brush | ToolKind::WaveletBrush => Self::Brushes,
            ToolKind::CloneStamp | ToolKind::HealingBrush | ToolKind::SpotHeal | ToolKind::PatchLasso => Self::Retouch,
            ToolKind::MoveLayer | ToolKind::FreeTransform | ToolKind::Crop | ToolKind::Liquify => Self::Transform,
            ToolKind::Select | ToolKind::AiSamClick | ToolKind::AiRemoveBrush => Self::SelectAi,
            ToolKind::Gradient => Self::Gradient,
        }
    }
}

pub struct WheelState {
    pub center: Option<Pos2>,
    /// Whether the attached Selected Tool Settings side drawer is expanded.
    pub settings_open: bool,
    /// Tracks whether the pointer has entered the wheel/drawer safe hover zone since opening.
    pub pointer_entered: bool,
    /// Currently expanded outer-arc category.
    pub expanded_cat: Option<WheelCategory>,
    /// Actual rendered screen rect of the expanded Settings Drawer (for exact hover & auto-dismiss!).
    pub last_drawer_rect: Option<Rect>,
}

impl Default for WheelState {
    fn default() -> Self {
        Self {
            center: None,
            settings_open: true,
            pointer_entered: false,
            expanded_cat: None,
            last_drawer_rect: None,
        }
    }
}

fn cat_angle(idx: usize) -> f32 {
    -std::f32::consts::FRAC_PI_2 + (std::f32::consts::TAU * idx as f32) / (WheelCategory::ALL.len() as f32)
}

fn polar(center: Pos2, angle: f32, radius: f32) -> Pos2 {
    Pos2::new(center.x + angle.cos() * radius, center.y + angle.sin() * radius)
}

/// Draws a clean curved annular arc using convex quad strips (zero chord artifacts at any span!).
fn draw_annular_arc(
    p: &egui::Painter,
    center: Pos2,
    r_in: f32,
    r_out: f32,
    a0: f32,
    a1: f32,
    fill: Color32,
    stroke: Stroke,
) {
    let segs = 28usize;
    for s in 0..segs {
        let aa = a0 + (a1 - a0) * (s as f32 / segs as f32);
        let ab = a0 + (a1 - a0) * ((s + 1) as f32 / segs as f32);
        let quad = vec![
            polar(center, aa, r_in),
            polar(center, aa, r_out),
            polar(center, ab, r_out),
            polar(center, ab, r_in),
        ];
        p.add(egui::Shape::convex_polygon(quad, fill, Stroke::NONE));
    }
    if stroke.width > 0.0 {
        let mut outer_line = Vec::with_capacity(segs + 1);
        let mut inner_line = Vec::with_capacity(segs + 1);
        for i in 0..=segs {
            let a = a0 + (a1 - a0) * (i as f32 / segs as f32);
            outer_line.push(polar(center, a, r_out));
            inner_line.push(polar(center, a, r_in));
        }
        p.add(egui::Shape::line(outer_line, stroke));
        p.add(egui::Shape::line(inner_line, stroke));
        p.line_segment([polar(center, a0, r_in), polar(center, a0, r_out)], stroke);
        p.line_segment([polar(center, a1, r_in), polar(center, a1, r_out)], stroke);
    }
}

/// Shows the Two-Tier Extending Radial Pop-up Wheel + Collapsible Selected Tool Settings Drawer.
/// Returns `Some(tool_index)` when the user selects a tool (keeping the wheel open until cursor leaves!).
pub fn show(
    ctx: &egui::Context,
    wheel: &mut WheelState,
    registry: &ModuleRegistry,
    active_tool: usize,
    brush: &mut BrushParams,
) -> Option<usize> {
    let Some(raw_center) = wheel.center else {
        wheel.pointer_entered = false;
        wheel.expanded_cat = None;
        wheel.last_drawer_rect = None;
        return None;
    };
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        wheel.center = None;
        wheel.pointer_entered = false;
        wheel.expanded_cat = None;
        wheel.last_drawer_rect = None;
        return None;
    }

    let enabled = registry.enabled_tool_indices();
    if enabled.is_empty() {
        wheel.center = None;
        return None;
    }

    // Default expanded category to the active tool's category when first opened
    let active_cat = registry
        .tools
        .get(active_tool)
        .map(|t| WheelCategory::of_kind(t.module.kind()))
        .unwrap_or(WheelCategory::Brushes);
    if wheel.expanded_cat.is_none() {
        wheel.expanded_cat = Some(active_cat);
    }

    let screen = ctx.viewport_rect();
    let pad = SUB_OUTER_R + 12.0;
    let center = Pos2::new(
        raw_center.x.clamp(screen.min.x + pad, (screen.max.x - pad).max(screen.min.x + pad)),
        raw_center.y.clamp(screen.min.y + pad, (screen.max.y - pad).max(screen.min.y + pad)),
    );
    wheel.center = Some(center);

    let pointer_pos = ctx.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()));

    // Detect inner category hover EARLY so the Settings Drawer immediately tracks the newly hovered secondary arc!
    let mut hovered_cat: Option<WheelCategory> = None;
    if let Some(pos) = pointer_pos {
        let d = (pos - center).length();
        if d >= HUB_R && d <= CAT_OUTER_R + 4.0 {
            for (ci, &cat) in WheelCategory::ALL.iter().enumerate() {
                let sc = polar(center, cat_angle(ci), CAT_RING_R);
                if (pos - sc).length() <= CAT_SLOT_R + 12.0 {
                    hovered_cat = Some(cat);
                    wheel.expanded_cat = Some(cat);
                    break;
                }
            }
        }
    }

    let exp_cat = wheel.expanded_cat.unwrap_or(active_cat);
    let exp_cat_idx = WheelCategory::ALL.iter().position(|&k| k == exp_cat).unwrap_or(0);
    let sub_tools: Vec<usize> = enabled
        .iter()
        .copied()
        .filter(|&ti| WheelCategory::of_kind(registry.tools[ti].module.kind()) == exp_cat)
        .collect();

    // Compute expanded secondary outer arc angular span & exact screen bounding box!
    let step_ang = 0.34f32;
    let half_span = ((sub_tools.len().saturating_sub(1) as f32 * step_ang) * 0.5 + 0.24).max(0.32);
    let base_ang = cat_angle(exp_cat_idx);
    let arc_a0 = base_ang - half_span;
    let arc_a1 = base_ang + half_span;

    let mut arc_bounds = Rect::from_center_size(polar(center, base_ang, SUB_RING_R), Vec2::splat(SUB_SLOT_R * 2.0));
    for s in 0..=16 {
        let a = arc_a0 + (arc_a1 - arc_a0) * (s as f32 / 16.0);
        arc_bounds.extend_with(polar(center, a, SUB_OUTER_R + 6.0));
        arc_bounds.extend_with(polar(center, a, SUB_INNER_R));
    }
    let arc_mid = polar(center, base_ang, SUB_OUTER_R);

    // Dynamically align the Tool Settings Drawer directly beside the active category's secondary outer arc!
    let cos_a = base_ang.cos();
    let right_x_min = arc_bounds.max.x.max(center.x + CAT_OUTER_R) + DRAWER_GAP;
    let left_x_max = arc_bounds.min.x.min(center.x - CAT_OUTER_R) - DRAWER_GAP;
    let fits_right = right_x_min + DRAWER_W + 8.0 <= screen.max.x;
    let fits_left = left_x_max - DRAWER_W - 8.0 >= screen.min.x;

    let want_left = cos_a < -0.25;
    let place_right = if want_left {
        !fits_left && fits_right
    } else if fits_right {
        true
    } else {
        !fits_left
    };

    let drawer_x = if place_right {
        right_x_min.min((screen.max.x - DRAWER_W - 8.0).max(screen.min.x + 8.0))
    } else {
        (left_x_max - DRAWER_W).max(screen.min.x + 8.0)
    };
    let ideal_y = if cos_a.abs() <= 0.25 {
        // Top category (Brushes): align top of drawer right beside the top outer arc!
        arc_bounds.min.y
    } else {
        // Left/Right categories: center vertically right alongside the outer arc midpoint!
        arc_mid.y - DRAWER_H * 0.46
    };
    let drawer_y = ideal_y.clamp(
        screen.min.y + 38.0,
        (screen.max.y - DRAWER_H - 12.0).max(screen.min.y + 38.0),
    );
    let drawer_rect = Rect::from_min_size(Pos2::new(drawer_x, drawer_y), Vec2::new(DRAWER_W, DRAWER_H));
    let actual_drawer_rect = wheel
        .last_drawer_rect
        .map(|r| drawer_rect.union(r))
        .unwrap_or(drawer_rect);

    let toggle_size = Vec2::new(32.0, 30.0);
    let toggle_y = arc_mid.y.clamp(screen.min.y + 42.0, (screen.max.y - 42.0).max(screen.min.y + 42.0)) - toggle_size.y * 0.5;
    let toggle_pos = if place_right {
        Pos2::new(right_x_min - 4.0, toggle_y)
    } else {
        Pos2::new(left_x_max + 4.0 - toggle_size.x, toggle_y)
    };
    let toggle_rect = Rect::from_min_size(toggle_pos, toggle_size);

    // Seamless hover bridge directly between the expanded secondary arc and the Settings Drawer / Toggle!
    let target_rect = if wheel.settings_open { actual_drawer_rect } else { toggle_rect };
    let bridge_rect = Rect::from_min_max(
        Pos2::new(arc_bounds.min.x.min(target_rect.min.x) - 6.0, arc_bounds.min.y.min(target_rect.min.y) - 10.0),
        Pos2::new(arc_bounds.max.x.max(target_rect.max.x) + 6.0, arc_bounds.max.y.max(target_rect.max.y) + 10.0),
    );

    let any_down = ctx.input(|i| i.pointer.any_down());
    let in_wheel = pointer_pos.is_some_and(|p| (p - center).length_sq() <= (SUB_OUTER_R + 18.0).powi(2));
    let in_drawer = wheel.settings_open && pointer_pos.is_some_and(|p| actual_drawer_rect.expand(14.0).contains(p));
    let in_toggle = !wheel.settings_open && pointer_pos.is_some_and(|p| toggle_rect.expand(10.0).contains(p));
    let in_bridge = pointer_pos.is_some_and(|p| bridge_rect.contains(p));
    let in_safe_zone = in_wheel || in_drawer || in_toggle || in_bridge;

    if in_safe_zone {
        wheel.pointer_entered = true;
    }

    if !any_down && pointer_pos.is_some() && !in_safe_zone {
        let moved_far = pointer_pos.is_some_and(|p| (p - raw_center).length() > 30.0);
        if wheel.pointer_entered || moved_far {
            wheel.center = None;
            wheel.pointer_entered = false;
            wheel.expanded_cat = None;
            return None;
        }
    }

    if !in_safe_zone && ctx.input(|i| i.pointer.primary_pressed() || i.pointer.secondary_pressed()) {
        wheel.center = None;
        wheel.pointer_entered = false;
        wheel.expanded_cat = None;
        return None;
    }

    let area_rect = Rect::from_center_size(center, Vec2::splat((SUB_OUTER_R + 14.0) * 2.0));
    let mut picked: Option<usize> = None;

    // 1. Two-Tier Extending Radial Wheel
    egui::Area::new(egui::Id::unique("kroma_popup_wheel_2tier"))
        .order(egui::Order::Foreground)
        .fixed_pos(area_rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(area_rect.size(), Sense::click());
            let c = rect.center();
            let p = ui.painter();
            let hp = resp.hover_pos().or(pointer_pos);

            // Draw Outer Extending Partial Arc Ring (the extending wheel!)
            if !sub_tools.is_empty() {
                let cat_acc = exp_cat.accent();
                // Draw subtle soft shadow + translucent dark arc + bright colored accent rim!
                draw_annular_arc(
                    p,
                    c + Vec2::new(0.0, 3.0),
                    SUB_INNER_R,
                    SUB_OUTER_R + 3.0,
                    arc_a0,
                    arc_a1,
                    Color32::from_black_alpha(95),
                    Stroke::NONE,
                );
                // Render filled dark arc via overlapping triangle strips (works cleanly for any arc angle!)
                let segs = 28usize;
                for s in 0..segs {
                    let t0 = s as f32 / segs as f32;
                    let t1 = (s + 1) as f32 / segs as f32;
                    let aa = arc_a0 + (arc_a1 - arc_a0) * t0;
                    let ab = arc_a0 + (arc_a1 - arc_a0) * t1;
                    let quad = vec![
                        polar(c, aa, SUB_INNER_R),
                        polar(c, aa, SUB_OUTER_R),
                        polar(c, ab, SUB_OUTER_R),
                        polar(c, ab, SUB_INNER_R),
                    ];
                    p.add(egui::Shape::convex_polygon(
                        quad,
                        Color32::from_rgba_unmultiplied(36, 44, 56, 240),
                        Stroke::NONE,
                    ));
                }
                let mut outer_pts = Vec::with_capacity(segs + 1);
                let mut inner_pts = Vec::with_capacity(segs + 1);
                for s in 0..=segs {
                    let a = arc_a0 + (arc_a1 - arc_a0) * (s as f32 / segs as f32);
                    outer_pts.push(polar(c, a, SUB_OUTER_R));
                    inner_pts.push(polar(c, a, SUB_INNER_R));
                }
                let arc_stroke = Stroke::new(1.6, Color32::from_rgba_unmultiplied(cat_acc.r(), cat_acc.g(), cat_acc.b(), 200));
                p.add(egui::Shape::line(outer_pts, arc_stroke));
                p.add(egui::Shape::line(inner_pts, arc_stroke));
                p.line_segment([polar(c, arc_a0, SUB_INNER_R), polar(c, arc_a0, SUB_OUTER_R)], arc_stroke);
                p.line_segment([polar(c, arc_a1, SUB_INNER_R), polar(c, arc_a1, SUB_OUTER_R)], arc_stroke);
            }

            // Draw Inner Main Category Wheel Ring
            p.circle_filled(c + Vec2::new(0.0, 4.0), CAT_OUTER_R + 4.0, Color32::from_black_alpha(120));
            p.circle(
                c,
                CAT_OUTER_R,
                Color32::from_rgba_unmultiplied(30, 34, 42, 244),
                Stroke::new(1.6, Color32::from_rgba_unmultiplied(255, 255, 255, 52)),
            );

            // Highlight the active/expanded category sector wedge inside the inner ring!
            let sec_half = std::f32::consts::TAU / (WheelCategory::ALL.len() as f32 * 2.0);
            let wa0 = base_ang - sec_half;
            let wa1 = base_ang + sec_half;
            let w_acc = exp_cat.accent();
            let w_segs = 14usize;
            for s in 0..w_segs {
                let aa = wa0 + (wa1 - wa0) * (s as f32 / w_segs as f32);
                let ab = wa0 + (wa1 - wa0) * ((s + 1) as f32 / w_segs as f32);
                let quad = vec![
                    polar(c, aa, HUB_R),
                    polar(c, aa, CAT_OUTER_R),
                    polar(c, ab, CAT_OUTER_R),
                    polar(c, ab, HUB_R),
                ];
                p.add(egui::Shape::convex_polygon(
                    quad,
                    Color32::from_rgba_unmultiplied(w_acc.r(), w_acc.g(), w_acc.b(), 44),
                    Stroke::NONE,
                ));
            }

            // Inner Hub Circle
            p.circle(
                c,
                HUB_R,
                Color32::from_rgba_unmultiplied(20, 23, 29, 250),
                Stroke::new(1.3, Color32::from_rgba_unmultiplied(255, 255, 255, 42)),
            );

            // Draw the 5 Inner Category Icons
            for (ci, &cat) in WheelCategory::ALL.iter().enumerate() {
                let sc = polar(c, cat_angle(ci), CAT_RING_R);
                let is_exp = cat == exp_cat;
                let is_hov = hovered_cat == Some(cat);
                let acc = cat.accent();
                let (fill, stroke, r) = if is_hov || is_exp {
                    (Color32::from_rgba_unmultiplied(50, 62, 78, 248), Stroke::new(2.2, acc), CAT_SLOT_R + 1.5)
                } else {
                    (Color32::from_rgba_unmultiplied(40, 44, 52, 230), Stroke::new(1.1, Color32::from_rgba_unmultiplied(255, 255, 255, 40)), CAT_SLOT_R)
                };
                p.circle(sc, r, fill, stroke);
                let ir = Rect::from_center_size(sc, Vec2::splat(r * 1.15));
                crate::icons::draw_tool_icon(p, ir, cat.icon_id(), if is_hov || is_exp { Color32::WHITE } else { acc });
            }

            // Draw the Outer Extending Arc Tool Badges!
            let mut hovered_sub_tool: Option<usize> = None;
            let n_sub = sub_tools.len();
            for (si, &tool_idx) in sub_tools.iter().enumerate() {
                let ang = if n_sub <= 1 {
                    base_ang
                } else {
                    base_ang + (si as f32 - (n_sub - 1) as f32 * 0.5) * step_ang
                };
                let sc = polar(c, ang, SUB_RING_R);
                let is_hov = hp.is_some_and(|pos| (pos - sc).length() <= SUB_SLOT_R + 5.0);
                if is_hov {
                    hovered_sub_tool = Some(tool_idx);
                }
                let is_act = tool_idx == active_tool;
                let meta = registry.tools[tool_idx].module.meta();
                let acc = Color32::from_rgb(meta.accent[0], meta.accent[1], meta.accent[2]);
                let (fill, stroke, r) = if is_hov {
                    (Color32::from_rgba_unmultiplied(60, 72, 90, 252), Stroke::new(2.5, acc), SUB_SLOT_R + 2.5)
                } else if is_act {
                    (Color32::from_rgba_unmultiplied(46, 56, 70, 248), Stroke::new(2.2, acc), SUB_SLOT_R)
                } else {
                    (Color32::from_rgba_unmultiplied(36, 40, 48, 236), Stroke::new(1.2, Color32::from_rgba_unmultiplied(255, 255, 255, 48)), SUB_SLOT_R)
                };
                p.circle(sc, r, fill, stroke);
                let ir = Rect::from_center_size(sc, Vec2::splat(r * 1.12));
                crate::icons::draw_tool_icon(p, ir, meta.id, if is_hov || is_act { Color32::WHITE } else { acc });
            }

            // Center Hub Readout (shows hovered tool OR hovered category OR active tool!)
            if let Some(ti) = hovered_sub_tool {
                let m = registry.tools[ti].module.meta();
                let acc = Color32::from_rgb(m.accent[0], m.accent[1], m.accent[2]);
                p.text(c - Vec2::new(0.0, 8.0), Align2::CENTER_CENTER, m.name, FontId::proportional(10.5), acc);
                p.text(c + Vec2::new(0.0, 9.0), Align2::CENTER_CENTER, "Click to Select", FontId::proportional(8.5), Color32::from_rgb(180, 195, 210));
            } else if let Some(hc) = hovered_cat {
                p.text(c - Vec2::new(0.0, 7.0), Align2::CENTER_CENTER, hc.label(), FontId::proportional(11.0), hc.accent());
                p.text(c + Vec2::new(0.0, 9.0), Align2::CENTER_CENTER, "Pick on Outer Arc", FontId::proportional(8.2), Color32::from_rgb(165, 180, 195));
            } else {
                let shown = active_tool.min(registry.tools.len().saturating_sub(1));
                let m = registry.tools[shown].module.meta();
                let acc = Color32::from_rgb(m.accent[0], m.accent[1], m.accent[2]);
                p.text(c - Vec2::new(0.0, 11.0), Align2::CENTER_CENTER, m.name, FontId::proportional(10.2), acc);
                p.text(
                    c + Vec2::new(0.0, 4.0),
                    Align2::CENTER_CENTER,
                    format!("{}px · {}%", brush.radius.round() as i32, (brush.opacity * 100.0).round() as i32),
                    FontId::proportional(9.0),
                    Color32::from_rgb(195, 205, 218),
                );
                p.text(c + Vec2::new(0.0, 18.0), Align2::CENTER_CENTER, "Move out to close", FontId::proportional(7.8), Color32::from_rgb(130, 142, 155));
            }

            // Clicking an outer-arc tool selects it (or clicking a single-tool category like Gradient selects it immediately!)
            if resp.clicked() {
                if let Some(ti) = hovered_sub_tool {
                    picked = Some(ti);
                } else if let Some(hc) = hovered_cat {
                    if sub_tools.len() == 1 && hc == exp_cat {
                        picked = Some(sub_tools[0]);
                    }
                }
            }
        });

    // 2. Non-Overlapping Collapsible Selected Tool Settings Drawer (strictly outside SUB_OUTER_R!)
    if wheel.settings_open {
        let cur_idx = picked.unwrap_or(active_tool).min(registry.tools.len().saturating_sub(1));
        let cur_tool = &registry.tools[cur_idx].module;
        let meta = cur_tool.meta();
        let kind = cur_tool.kind();
        let accent = Color32::from_rgb(meta.accent[0], meta.accent[1], meta.accent[2]);

        // Place Drawer strictly on Order::Tooltip (above wheel's Order::Foreground) so the wheel's
        // square bounding Area can NEVER steal clicks from left-side controls like P→Size!
        let drawer_resp = egui::Area::new(egui::Id::unique("kroma_wheel_settings_drawer"))
            .order(egui::Order::Tooltip)
            .fixed_pos(drawer_rect.min)
            .interactable(true)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(30, 34, 40, 244))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(10))
                    .stroke(Stroke::new(1.3, Color32::from_rgba_unmultiplied(61, 174, 233, 195)))
                    .show(ui, |ui| {
                        ui.set_width(DRAWER_W - 20.0);

                        ui.horizontal(|ui| {
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            crate::icons::draw_tool_icon(ui.painter(), ir, meta.id, accent);
                            ui.label(egui::RichText::new(meta.name).strong().size(12.5).color(accent));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let collapse_lbl = if place_right { "◂" } else { "▸" };
                                if ui.small_button(collapse_lbl).on_hover_text("Collapse Tool Settings").clicked() {
                                    wheel.settings_open = false;
                                }
                            });
                        });
                        ui.separator();

                        match kind {
                            ToolKind::MoveLayer => {
                                ui.label(egui::RichText::new("Drag on canvas to move layer / selection.").size(10.5));
                                ui.label(egui::RichText::new("Arrows = 1px · Shift+Arrows = 10px").size(10.0).color(Color32::from_rgb(150, 168, 185)));
                            }
                            ToolKind::FreeTransform => {
                                ui.label(egui::RichText::new("Drag corners to scale (Shift locks aspect).").size(10.5));
                                ui.label(egui::RichText::new("Drag top knob to rotate (Shift = 15°).").size(10.0).color(Color32::from_rgb(150, 168, 185)));
                                ui.label(egui::RichText::new("Enter commits · Esc cancels").size(10.0).color(Color32::from_rgb(125, 235, 170)));
                            }
                            ToolKind::Crop => {
                                ui.label(egui::RichText::new("Drag corners/edges to crop.\nClick active tool on top bar for Aspect Ratios & Golden Guides.").size(10.5));
                                ui.label(egui::RichText::new("Enter applies · Esc resets").size(10.0).color(Color32::from_rgb(255, 220, 125)));
                            }
                            ToolKind::Liquify => {
                                crate::ui_widgets::full_slider(
                                    ui,
                                    "Size",
                                    egui::Slider::new(&mut brush.radius, 8.0..=1200.0).logarithmic(true),
                                );
                                ui.label(egui::RichText::new("Push / Bloat / Pinch / Freeze Mask.\nClick top tool button for modes.").size(10.0).color(Color32::from_rgb(255, 165, 225)));
                                ui.label(egui::RichText::new("Enter commits · Esc resets").size(10.0).color(Color32::from_rgb(125, 235, 170)));
                            }
                            ToolKind::Select => {
                                ui.label(egui::RichText::new("Drag to select (Shift = +Add, Alt = -Sub).").size(10.5));
                                ui.label(egui::RichText::new("Ctrl+D deselects · Del clears").size(10.0).color(Color32::from_rgb(145, 225, 255)));
                            }
                            ToolKind::Gradient => {
                                crate::ui_widgets::full_slider(
                                    ui,
                                    "Opacity",
                                    egui::Slider::new(&mut brush.opacity, 0.05..=1.0),
                                );
                                ui.label(egui::RichText::new("Drag on canvas (Shift snaps 45°).\nWorks on Layers, Masks & Gradient Fills!").size(10.0).color(Color32::from_rgb(205, 175, 255)));
                            }
                            ToolKind::AiSamClick => {
                                ui.label(egui::RichText::new("Left-Click = +Include (Green)\nAlt+Click = -Exclude (Red)").size(10.5));
                            }
                            _ => {
                                crate::ui_widgets::full_slider(
                                    ui,
                                    "Size",
                                    egui::Slider::new(&mut brush.radius, 2.0..=2500.0).logarithmic(true),
                                );
                                if kind != ToolKind::PatchLasso {
                                    crate::ui_widgets::full_slider(
                                        ui,
                                        "Hardness",
                                        egui::Slider::new(&mut brush.hardness, 0.0..=1.0),
                                    );
                                    crate::ui_widgets::full_slider(
                                        ui,
                                        "Opacity",
                                        egui::Slider::new(&mut brush.opacity, 0.05..=1.0),
                                    );
                                    if kind == ToolKind::Brush {
                                        crate::ui_widgets::full_slider(
                                            ui,
                                            "Flow",
                                            egui::Slider::new(&mut brush.flow, 0.01..=1.0),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.selectable_value(&mut brush.wash_mode, true, "Wash");
                                            ui.selectable_value(&mut brush.wash_mode, false, "Build-Up");
                                        });
                                    }
                                }
                                if kind == ToolKind::WaveletBrush {
                                    crate::ui_widgets::full_slider(
                                        ui,
                                        "Edge Protect",
                                        egui::Slider::new(&mut brush.edge_protect, 0.0..=1.0),
                                    );
                                }
                                if matches!(kind, ToolKind::Brush | ToolKind::WaveletBrush) {
                                    ui.add_space(2.0);
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut brush.pressure_size, "P→Size");
                                        ui.checkbox(&mut brush.pressure_flow, "P→Flow");
                                    });
                                } else if matches!(kind, ToolKind::CloneStamp | ToolKind::HealingBrush) {
                                    ui.label(egui::RichText::new("Ctrl+Click = Pick Source").size(10.0).color(Color32::from_rgb(125, 210, 255)));
                                }
                                if kind == ToolKind::Brush {
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        if ui.small_button("White").clicked() { brush.color = [255, 255, 255, 255]; }
                                        if ui.small_button("50% Gray").clicked() { brush.color = [128, 128, 128, 255]; }
                                        if ui.small_button("Black").clicked() { brush.color = [0, 0, 0, 255]; }
                                    });
                                }
                            }
                        }
                    });
            });
        wheel.last_drawer_rect = Some(drawer_resp.response.rect);
    } else {
        wheel.last_drawer_rect = None;
        egui::Area::new(egui::Id::unique("kroma_wheel_drawer_toggle"))
            .order(egui::Order::Tooltip)
            .fixed_pos(toggle_rect.min)
            .interactable(true)
            .show(ctx, |ui| {
                let btn = egui::Button::new(egui::RichText::new("⚙").size(14.0).color(Color32::WHITE))
                    .min_size(toggle_rect.size())
                    .fill(Color32::from_rgba_unmultiplied(40, 48, 60, 244))
                    .stroke(Stroke::new(1.2, Color32::from_rgb(61, 174, 233)));
                if ui.add(btn).on_hover_text("Expand Selected Tool Settings").clicked() {
                    wheel.settings_open = true;
                }
            });
    }

    picked
}
