//! `mod-transform` — Interactive Move Layer & Free Transform (`Ctrl+T`) Module for Kroma.
//!
//! Plugs 2 core Krita-style layer manipulation tools into `ModuleRegistry`:
//! 1. `MoveLayerTool`     (`kroma.transform.move`): drag active layer & mask freely + arrow-key nudging
//! 2. `FreeTransformTool` (`kroma.transform.free`): live Scale, Rotate, Translate & Flip H/V with on-canvas handles!

use kroma_core::{Document, Layer, LayerMask, ModuleMeta, RgbaImage, ToolKind, ToolModule, ToolSection};

/// Splits `src` by `sel`, transforms ONLY the selected pixels (lifting them cleanly off the layer),
/// and composites the transformed cutout over the remaining unselected pixels (8-bit & 16/32-bit!).
#[allow(clippy::too_many_arguments)]
pub fn transform_image_with_selection(
    src: &RgbaImage,
    sel: &LayerMask,
    tx: f32,
    ty: f32,
    sx: f32,
    sy: f32,
    rad: f32,
    flip_h: bool,
    flip_v: bool,
) -> RgbaImage {
    if sel.width != src.width || sel.height != src.height {
        return src.transform_affine(tx, ty, sx, sy, rad, flip_h, flip_v);
    }
    let n = (src.width as usize) * (src.height as usize);
    let mut rem_u8 = src.data.clone();
    let mut flt_u8 = src.data.clone();
    let mut rem_f32 = src.f32_data.clone();
    let mut flt_f32 = src.f32_data.clone();

    for i in 0..n {
        let sw = sel.data[i] as f32 / 255.0;
        let rw = 1.0 - sw;
        let p = i * 4;
        rem_u8[p + 3] = (rem_u8[p + 3] as f32 * rw + 0.5) as u8;
        flt_u8[p + 3] = (flt_u8[p + 3] as f32 * sw + 0.5) as u8;
        if let (Some(rf), Some(ff)) = (rem_f32.as_mut(), flt_f32.as_mut()) {
            rf[p + 3] *= rw;
            ff[p + 3] *= sw;
        }
    }

    let (piv_x, piv_y) = sel
        .bounds()
        .map(|b| ((b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5))
        .unwrap_or((src.width as f32 * 0.5, src.height as f32 * 0.5));
    let floating = RgbaImage { width: src.width, height: src.height, data: flt_u8, f32_data: flt_f32 }
        .transform_affine_pivot(tx, ty, sx, sy, rad, flip_h, flip_v, piv_x, piv_y);

    // Composite transformed floating cutout cleanly over remaining unselected pixels!
    if let (Some(mut rf), Some(ff)) = (rem_f32, floating.f32_data) {
        for i in 0..n {
            let p = i * 4;
            let sa = ff[p + 3];
            if sa <= 1e-5 { continue; }
            let da = rf[p + 3];
            let oa = sa + da * (1.0 - sa);
            let inv = if oa > 1e-5 { 1.0 / oa } else { 0.0 };
            for c in 0..3 {
                let v = ((ff[p + c] * sa + rf[p + c] * da * (1.0 - sa)) * inv).clamp(0.0, 1.0);
                rf[p + c] = v;
                rem_u8[p + c] = (v * 255.0 + 0.5) as u8;
            }
            rf[p + 3] = oa.clamp(0.0, 1.0);
            rem_u8[p + 3] = (rf[p + 3] * 255.0 + 0.5) as u8;
        }
        RgbaImage { width: src.width, height: src.height, data: rem_u8, f32_data: Some(rf) }
    } else {
        for i in 0..n {
            let p = i * 4;
            let sa = floating.data[p + 3] as f32 / 255.0;
            if sa <= 1e-4 { continue; }
            let da = rem_u8[p + 3] as f32 / 255.0;
            let oa = sa + da * (1.0 - sa);
            let inv = if oa > 1e-5 { 1.0 / oa } else { 0.0 };
            for c in 0..3 {
                let sc = floating.data[p + c] as f32 / 255.0;
                let dc = rem_u8[p + c] as f32 / 255.0;
                let v = ((sc * sa + dc * da * (1.0 - sa)) * inv).clamp(0.0, 1.0);
                rem_u8[p + c] = (v * 255.0 + 0.5) as u8;
            }
            rem_u8[p + 3] = (oa.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
        RgbaImage { width: src.width, height: src.height, data: rem_u8, f32_data: None }
    }
}

/// Builds a live preview Layer for Move / Free Transform, respecting any active Selection!
#[allow(clippy::too_many_arguments)]
pub fn build_transform_preview_layer(
    orig: &Layer,
    sel: Option<&LayerMask>,
    tx: f32,
    ty: f32,
    sx: f32,
    sy: f32,
    angle_deg: f32,
    flip_h: bool,
    flip_v: bool,
) -> Layer {
    let rad = angle_deg.to_radians();
    let mut temp = orig.clone();
    if let Some(s) = sel {
        if temp.is_paint() {
            temp.pixels = transform_image_with_selection(&temp.pixels, s, tx, ty, sx, sy, rad, flip_h, flip_v);
        }
    } else {
        if temp.is_paint() {
            temp.pixels = temp.pixels.transform_affine(tx, ty, sx, sy, rad, flip_h, flip_v);
        }
        if let Some(ref mut m) = temp.mask {
            *m = m.transform_affine(tx, ty, sx, sy, rad, flip_h, flip_v);
        }
    }
    temp
}

/// Apply an integer pixel translation to the active layer (or ONLY the selected pixels if a Selection is active!).
pub fn apply_layer_move(doc: &mut Document, dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    let sel_opt = doc.selection.clone();
    if let Some(ref sel) = sel_opt {
        if let Some(layer) = doc.active_layer_mut() {
            if layer.is_paint() {
                layer.pixels = transform_image_with_selection(
                    &layer.pixels, sel, dx as f32, dy as f32, 1.0, 1.0, 0.0, false, false,
                );
            }
        }
        doc.selection = Some(sel.translate(dx, dy));
    } else if let Some(layer) = doc.active_layer_mut() {
        if layer.is_paint() {
            layer.pixels = layer.pixels.translate(dx, dy);
        }
        if let Some(ref mut mask) = layer.mask {
            *mask = mask.translate(dx, dy);
        }
    }
    doc.bump_revision();
}

/// Apply an affine transform (Translate, Scale, Rotate, Flip H/V) to the active layer
/// (or ONLY the selected pixels + selection mask if a Selection is active!).
#[allow(clippy::too_many_arguments)]
pub fn apply_layer_affine(
    doc: &mut Document,
    tx: f32,
    ty: f32,
    sx: f32,
    sy: f32,
    angle_deg: f32,
    flip_h: bool,
    flip_v: bool,
) {
    let rad = angle_deg.to_radians();
    let sel_opt = doc.selection.clone();
    if let Some(ref sel) = sel_opt {
        if let Some(layer) = doc.active_layer_mut() {
            if layer.is_paint() {
                layer.pixels = transform_image_with_selection(
                    &layer.pixels, sel, tx, ty, sx, sy, rad, flip_h, flip_v,
                );
            }
        }
        let (piv_x, piv_y) = sel
            .bounds()
            .map(|b| ((b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5))
            .unwrap_or((doc.width as f32 * 0.5, doc.height as f32 * 0.5));
        doc.selection = Some(sel.transform_affine_pivot(tx, ty, sx, sy, rad, flip_h, flip_v, piv_x, piv_y));
    } else if let Some(layer) = doc.active_layer_mut() {
        if layer.is_paint() {
            layer.pixels = layer.pixels.transform_affine(tx, ty, sx, sy, rad, flip_h, flip_v);
        }
        if let Some(ref mut mask) = layer.mask {
            *mask = mask.transform_affine(tx, ty, sx, sy, rad, flip_h, flip_v);
        }
    }
    doc.bump_revision();
}

pub struct MoveLayerTool;

impl ToolModule for MoveLayerTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.transform.move",
            name: "Move Layer",
            short: "MV",
            version: "0.2.0",
            description: "Drag to move active layer & mask freely (Arrow keys nudge 1px, Shift+Arrow 10px)",
            accent: [120, 200, 255],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::MoveLayer
    }

    fn section(&self) -> ToolSection {
        ToolSection::Tools
    }
}

pub struct FreeTransformTool;

impl ToolModule for FreeTransformTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.transform.free",
            name: "Transform Layer",
            short: "TF",
            version: "0.2.0",
            description: "Scale, Rotate, Move & Flip active layer with on-canvas handles (Ctrl+T · Enter commits · Esc cancels)",
            accent: [145, 225, 255],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::FreeTransform
    }

    fn section(&self) -> ToolSection {
        ToolSection::Tools
    }
}

pub struct CropTool;

impl ToolModule for CropTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.transform.crop",
            name: "Crop Image",
            short: "CR",
            version: "0.1.0",
            description: "Crop image with Freeform, Original, Preset & Custom ratios + Rule of Thirds & Golden Ratio/Spiral guides",
            accent: [255, 200, 95],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Crop
    }

    fn section(&self) -> ToolSection {
        ToolSection::Tools
    }
}

pub struct SelectTool;

impl ToolModule for SelectTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.select.classic",
            name: "Selection Tools",
            short: "SL",
            version: "0.1.0",
            description: "Rectangular / Elliptical Marquee, Freehand Lasso & Magic Wand with Marching Ants, Feather, Invert & Mask",
            accent: [155, 235, 255],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Select
    }

    fn section(&self) -> ToolSection {
        ToolSection::Tools
    }
}

pub struct GradientTool;

impl ToolModule for GradientTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.paint.gradient",
            name: "Gradient Tool",
            short: "GR",
            version: "0.1.0",
            description: "Drag Linear or Radial gradients on Paint Layers, Transparency Masks, or live Gradient Fill Layers",
            accent: [215, 165, 255],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Gradient
    }

    fn section(&self) -> ToolSection {
        ToolSection::Tools
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kroma_core::RgbaImage;

    #[test]
    fn move_and_affine_transform_update_layer_cleanly() {
        let mut img = RgbaImage::new_transparent(32, 32);
        // White pixel at (10, 10)
        let i = (10 * 32 + 10) * 4;
        img.data[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        let mut doc = Document::from_image("T", img);

        apply_layer_move(&mut doc, 5, 3);
        let moved = (13 * 32 + 15) * 4;
        assert_eq!(doc.layers[0].pixels.data[moved], 255);
        assert_eq!(doc.layers[0].pixels.data[i + 3], 0);

        apply_layer_affine(&mut doc, 0.0, 0.0, 1.0, 1.0, 0.0, true, false);
        assert_eq!(doc.layers[0].pixels.width, 32);

        // Selection-aware Move transforms ONLY selected pixels & moves the selection mask too!
        let mut img2 = RgbaImage::new_solid(32, 32, [40, 40, 40, 255]);
        // Paint a bright red square at (4..10, 4..10)
        for y in 4..10 {
            for x in 4..10 {
                let idx = (y * 32 + x) * 4;
                img2.data[idx..idx + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let mut doc2 = Document::from_image("SelMove", img2);
        doc2.set_selection_rect(4.0, 4.0, 10.0, 10.0, kroma_core::SelectionOp::Replace);
        apply_layer_move(&mut doc2, 10, 0);
        // Red cutout moved cleanly to x=16, y=6!
        assert_eq!(doc2.layers[0].pixels.data[(6 * 32 + 16) * 4], 255);
        // Unselected pixel at (28, 28) remained completely untouched!
        assert_eq!(doc2.layers[0].pixels.data[(28 * 32 + 28) * 4], 40);
        // Selection mask moved right along with it to (16, 6)!
        assert_eq!(doc2.selection.as_ref().unwrap().data[6 * 32 + 16], 255);
    }
}
