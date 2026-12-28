//! Full-width responsive studio slider helpers that fill every panel edge-to-edge
//! while keeping the draggable numeric DragValue box pinned cleanly at the right edge
//! (and never causing floating egui::Window auto-expansion!).

use egui::{Color32, RichText, Slider, Ui};

/// Renders a crisp full-width studio slider that dynamically adapts to the panel width,
/// keeping the draggable numeric value box cleanly at the right edge.
pub fn full_slider(ui: &mut Ui, label: &str, slider: Slider<'_>) -> egui::Response {
    full_slider_bounded(ui, label, slider, None)
}

/// Same as `full_slider`, but strictly clamps total row width to `max_w` (for floating `egui::Window`s
/// so they never enter an auto-growth feedback loop).
pub fn full_slider_bounded(
    ui: &mut Ui,
    label: &str,
    slider: Slider<'_>,
    max_w: Option<f32>,
) -> egui::Response {
    let avail = max_w.unwrap_or_else(|| ui.available_width()).max(130.0);
    // Reserve ~78px for the right-hand draggable DragValue box + item spacing so values never clip or overflow.
    let val_reserve = 78.0;

    if avail >= 325.0 {
        let label_w = 126.0f32.min(avail * 0.34);
        let track_w = (avail - label_w - val_reserve - 8.0).max(70.0);
        ui.horizontal(|ui| {
            ui.add_sized(
                [label_w, 18.0],
                egui::Label::new(
                    RichText::new(label)
                        .size(11.5)
                        .color(Color32::from_rgb(202, 212, 224)),
                )
                .truncate(),
            );
            ui.spacing_mut().slider_width = track_w;
            ui.add(slider)
        })
        .inner
    } else {
        // Compact side-dock layout: label tightly above, FULL-WIDTH slider + draggable value box underneath!
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                RichText::new(label)
                    .size(10.8)
                    .color(Color32::from_rgb(188, 200, 214)),
            );
            ui.spacing_mut().slider_width = (avail - val_reserve).max(60.0);
            ui.add(slider)
        })
        .inner
    }
}

/// Compact 1-row inline full-width slider with a fixed left label column (e.g. `Opacity` aligned under `Blend`).
pub fn inline_full_slider(
    ui: &mut Ui,
    label: &str,
    label_w: f32,
    slider: Slider<'_>,
    max_w: Option<f32>,
) -> egui::Response {
    let avail = max_w.unwrap_or_else(|| ui.available_width()).max(120.0);
    let track_w = (avail - label_w - 76.0).max(56.0);
    ui.horizontal(|ui| {
        ui.add_sized(
            [label_w, 18.0],
            egui::Label::new(
                RichText::new(label)
                    .size(11.0)
                    .color(Color32::from_rgb(175, 185, 195)),
            ),
        );
        ui.spacing_mut().slider_width = track_w;
        ui.add(slider)
    })
    .inner
}
