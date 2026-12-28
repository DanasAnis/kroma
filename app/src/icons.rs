//! Crisp, DPI-Independent Vector Icons for Kroma's Krita Toolbox & Pop-up Wheel!
//!
//! Drawn directly with `egui::Painter` primitives so every icon stays razor-sharp
//! at 100%, 150%, or 200% HiDPI scaling with zero blurry bitmaps.

use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke, Vec2};

pub fn draw_tool_icon(p: &Painter, rect: Rect, tool_id: &str, col: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) * 0.42;
    let st = Stroke::new(1.7, col);
    let thin = Stroke::new(1.25, col);

    match tool_id {
        "kroma.transform.move" => {
            // 4-way Move arrows
            p.line_segment([c - Vec2::new(s, 0.0), c + Vec2::new(s, 0.0)], st);
            p.line_segment([c - Vec2::new(0.0, s), c + Vec2::new(0.0, s)], st);
            let a = s * 0.34;
            // Up, Down, Left, Right arrowheads
            p.line_segment([c + Vec2::new(-a, -s + a), c + Vec2::new(0.0, -s)], st);
            p.line_segment([c + Vec2::new(a, -s + a), c + Vec2::new(0.0, -s)], st);
            p.line_segment([c + Vec2::new(-a, s - a), c + Vec2::new(0.0, s)], st);
            p.line_segment([c + Vec2::new(a, s - a), c + Vec2::new(0.0, s)], st);
            p.line_segment([c + Vec2::new(-s + a, -a), c + Vec2::new(-s, 0.0)], st);
            p.line_segment([c + Vec2::new(-s + a, a), c + Vec2::new(-s, 0.0)], st);
            p.line_segment([c + Vec2::new(s - a, -a), c + Vec2::new(s, 0.0)], st);
            p.line_segment([c + Vec2::new(s - a, a), c + Vec2::new(s, 0.0)], st);
        }
        "kroma.transform.free" => {
            // Bounding box + 4 corner transform handles
            let b = Rect::from_center_size(c + Vec2::new(0.0, s * 0.12), Vec2::splat(s * 1.45));
            p.rect_stroke(b, 1.0, thin, egui::StrokeKind::Middle);
            for pt in [b.left_top(), b.right_top(), b.left_bottom(), b.right_bottom()] {
                p.rect_filled(Rect::from_center_size(pt, Vec2::splat(4.2)), 1.0, col);
            }
            // Rotation handle stem at top
            let top_mid = Pos2::new(b.center().x, b.min.y);
            let knob = Pos2::new(b.center().x, b.min.y - s * 0.42);
            p.line_segment([top_mid, knob], thin);
            p.circle_filled(knob, 2.3, col);
        }
        "kroma.brush.soft" => {
            // Angled studio paintbrush + soft bristle tip
            let handle_top = c + Vec2::new(s * 0.85, -s * 0.85);
            let ferrule = c + Vec2::new(-s * 0.12, s * 0.12);
            p.line_segment([handle_top, ferrule], Stroke::new(2.6, col));
            let tip = c + Vec2::new(-s * 0.85, s * 0.85);
            p.circle_filled(ferrule + Vec2::new(-s * 0.25, s * 0.25), s * 0.34, col);
            p.line_segment([ferrule, tip], Stroke::new(1.8, col));
        }
        "kroma.brush.hard" => {
            // Crisp technical pen / nib
            let top = c + Vec2::new(s * 0.8, -s * 0.8);
            let mid = c + Vec2::new(-s * 0.15, s * 0.15);
            let tip = c + Vec2::new(-s * 0.85, s * 0.85);
            p.line_segment([top, mid], Stroke::new(2.4, col));
            p.add(egui::Shape::convex_polygon(
                vec![
                    mid + Vec2::new(-s * 0.22, -s * 0.22),
                    mid + Vec2::new(s * 0.22, s * 0.22),
                    tip,
                ],
                col,
                Stroke::NONE,
            ));
        }
        "kroma.brush.eraser" => {
            // Angled classic eraser block + ground line
            let pts = vec![
                c + Vec2::new(-s * 0.2, -s * 0.72),
                c + Vec2::new(s * 0.85, -s * 0.15),
                c + Vec2::new(s * 0.15, s * 0.75),
                c + Vec2::new(-s * 0.85, s * 0.25),
            ];
            p.add(egui::Shape::closed_line(pts, st));
            p.line_segment([c + Vec2::new(-s * 0.45, -s * 0.18), c + Vec2::new(s * 0.48, s * 0.32)], thin);
            p.line_segment([c + Vec2::new(-s * 0.85, s * 0.82), c + Vec2::new(s * 0.85, s * 0.82)], thin);
        }
        "kroma.brush.smudge" => {
            // Krita-style Color Smudge droplet + smooth blend arc!
            let tip = c + Vec2::new(0.0, -s * 0.82);
            let left = c + Vec2::new(-s * 0.56, s * 0.20);
            let right = c + Vec2::new(s * 0.56, s * 0.20);
            p.line_segment([tip, left], st);
            p.line_segment([tip, right], st);
            p.circle_stroke(c + Vec2::new(0.0, s * 0.24), s * 0.56, st);
            p.circle_filled(c + Vec2::new(-s * 0.16, s * 0.22), 2.0, col);
            p.circle_filled(c + Vec2::new(s * 0.20, s * 0.34), 1.6, col);
        }
        "kroma.retouch.wavelet" => {
            // 3 stacked frequency sine waves (Wavelet scale brush!)
            for (row_i, dy) in [-s * 0.52, 0.0, s * 0.52].iter().enumerate() {
                let mut pts = Vec::with_capacity(11);
                let freq = 1.0 + row_i as f32 * 0.65;
                for k in 0..=10 {
                    let t = k as f32 / 10.0;
                    let x = c.x - s * 0.9 + t * s * 1.8;
                    let y = c.y + *dy + (t * std::f32::consts::TAU * freq).sin() * (s * 0.20);
                    pts.push(Pos2::new(x, y));
                }
                p.add(egui::Shape::line(pts, thin));
            }
        }
        "kroma.retouch.clone" => {
            // Classic rubber Clone Stamp silhouette
            p.circle_stroke(c + Vec2::new(0.0, -s * 0.48), s * 0.34, st);
            p.line_segment([c + Vec2::new(0.0, -s * 0.14), c + Vec2::new(0.0, s * 0.26)], Stroke::new(2.4, col));
            let base = Rect::from_min_max(c + Vec2::new(-s * 0.82, s * 0.26), c + Vec2::new(s * 0.82, s * 0.64));
            p.rect_stroke(base, CornerRadius::same(2), st, egui::StrokeKind::Middle);
            p.line_segment([c + Vec2::new(-s * 0.9, s * 0.82), c + Vec2::new(s * 0.9, s * 0.82)], thin);
        }
        "kroma.retouch.heal" => {
            // Band-aid / Healing plaster
            let pts = vec![
                c + Vec2::new(-s * 0.32, -s * 0.82),
                c + Vec2::new(s * 0.82, s * 0.32),
                c + Vec2::new(s * 0.32, s * 0.82),
                c + Vec2::new(-s * 0.82, -s * 0.32),
            ];
            p.add(egui::Shape::closed_line(pts, st));
            // Center gauze dots
            for &(dx, dy) in &[(-0.18, -0.18), (0.18, 0.18), (-0.18, 0.18), (0.18, -0.18)] {
                p.circle_filled(c + Vec2::new(s * dx, s * dy), 1.4, col);
            }
        }
        "kroma.retouch.spot" => {
            // Auto Spot Heal: soft ring + sparkle cross
            p.circle_stroke(c, s * 0.68, st);
            p.circle_filled(c, s * 0.20, col);
            let sp = c + Vec2::new(s * 0.68, -s * 0.68);
            p.line_segment([sp - Vec2::new(3.5, 0.0), sp + Vec2::new(3.5, 0.0)], thin);
            p.line_segment([sp - Vec2::new(0.0, 3.5), sp + Vec2::new(0.0, 3.5)], thin);
        }
        "kroma.retouch.patch" => {
            // Patch Lasso + arrow to clean donor
            p.circle_stroke(c + Vec2::new(-s * 0.32, s * 0.22), s * 0.52, thin);
            p.line_segment([c + Vec2::new(-s * 0.05, -s * 0.05), c + Vec2::new(s * 0.72, -s * 0.62)], st);
            p.line_segment([c + Vec2::new(s * 0.32, -s * 0.62), c + Vec2::new(s * 0.72, -s * 0.62)], st);
            p.line_segment([c + Vec2::new(s * 0.72, -s * 0.22), c + Vec2::new(s * 0.72, -s * 0.62)], st);
        }
        "kroma.ai.remove_brush" => {
            // AI Magic Eraser Wand + Sparkles
            p.line_segment([c + Vec2::new(-s * 0.78, s * 0.78), c + Vec2::new(s * 0.22, -s * 0.22)], Stroke::new(2.3, col));
            let tip = c + Vec2::new(s * 0.45, -s * 0.45);
            let r = s * 0.44;
            p.line_segment([tip - Vec2::new(r, 0.0), tip + Vec2::new(r, 0.0)], thin);
            p.line_segment([tip - Vec2::new(0.0, r), tip + Vec2::new(0.0, r)], thin);
            p.line_segment([tip - Vec2::new(r * 0.6, r * 0.6), tip + Vec2::new(r * 0.6, r * 0.6)], thin);
        }
        "kroma.transform.crop" => {
            // Classic overlapping L-brackets Crop icon!
            let b = s * 0.72;
            p.line_segment([c + Vec2::new(-b * 0.65, -b * 1.15), c + Vec2::new(-b * 0.65, b * 0.65)], st);
            p.line_segment([c + Vec2::new(-b * 0.65, b * 0.65), c + Vec2::new(b * 1.15, b * 0.65)], st);
            p.line_segment([c + Vec2::new(-b * 1.15, -b * 0.65), c + Vec2::new(b * 0.65, -b * 0.65)], st);
            p.line_segment([c + Vec2::new(b * 0.65, -b * 0.65), c + Vec2::new(b * 0.65, b * 1.15)], st);
            // Diagonal crop guide line
            p.line_segment([c + Vec2::new(-b * 0.55, b * 0.55), c + Vec2::new(b * 0.55, -b * 0.55)], thin);
        }
        "kroma.liquify.warp" => {
            // Smooth warped fluid spiral / mesh wave (Liquify!)
            let mut pts = Vec::with_capacity(18);
            for k in 0..=17 {
                let t = k as f32 / 17.0;
                let ang = t * std::f32::consts::TAU * 1.65;
                let rad = s * (0.14 + 0.76 * t);
                pts.push(c + Vec2::new(ang.cos() * rad, ang.sin() * rad));
            }
            p.add(egui::Shape::line(pts, st));
            p.circle_filled(c, 2.0, col);
        }
        "kroma.select.classic" => {
            // Crisp dashed Marquee selection rectangle!
            let r = Rect::from_center_size(c, Vec2::splat(s * 1.5));
            let segs = [
                (r.left_top(), r.right_top()),
                (r.right_top(), r.right_bottom()),
                (r.right_bottom(), r.left_bottom()),
                (r.left_bottom(), r.left_top()),
            ];
            for (a, b) in segs {
                for step in 0..3 {
                    let t0 = step as f32 / 3.0;
                    let t1 = (step as f32 + 0.58) / 3.0;
                    p.line_segment([a.lerp(b, t0), a.lerp(b, t1)], st);
                }
            }
        }
        "kroma.paint.gradient" => {
            // Framed smooth multi-band Gradient ramp + diagonal vector arrow!
            let r = Rect::from_center_size(c, Vec2::splat(s * 1.55));
            for i in 0..5 {
                let t = i as f32 / 4.0;
                let x0 = r.min.x + (i as f32 / 5.0) * r.width();
                let x1 = r.min.x + ((i + 1) as f32 / 5.0) * r.width();
                let a = (40.0 + t * 195.0) as u8;
                p.rect_filled(
                    Rect::from_min_max(Pos2::new(x0, r.min.y), Pos2::new(x1, r.max.y)),
                    0.0,
                    Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), a),
                );
            }
            p.rect_stroke(r, 1.5, thin, egui::StrokeKind::Middle);
        }
        "kroma.ai.sam_click" => {
            // Precision Target Crosshair + Center Dot (SAM 2.1 Click Select)
            p.circle_stroke(c, s * 0.62, st);
            p.circle_filled(c, 2.2, col);
            p.line_segment([c - Vec2::new(s * 0.92, 0.0), c - Vec2::new(s * 0.42, 0.0)], thin);
            p.line_segment([c + Vec2::new(s * 0.42, 0.0), c + Vec2::new(s * 0.92, 0.0)], thin);
            p.line_segment([c - Vec2::new(0.0, s * 0.92), c - Vec2::new(0.0, s * 0.42)], thin);
            p.line_segment([c + Vec2::new(0.0, s * 0.42), c + Vec2::new(0.0, s * 0.92)], thin);
        }
        _ => {
            p.circle_stroke(c, s * 0.65, st);
        }
    }
}
