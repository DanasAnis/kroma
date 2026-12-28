//! Customizable Keyboard Shortcuts System (Defaulting to Krita Muscle Memory!)
//!
//! - Persisted cleanly in `~/.config/kroma/shortcuts.json`
//! - Interactive Shortcut Settings & Editor dialog (`Settings -> Keyboard Shortcuts…`)
//! - Supports `Ctrl`, `Shift`, `Alt` modifiers + any egui Key, search filter, conflict warning,
//!   per-action reset, and 1-click Reset All to Defaults!

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use egui::{Color32, Key, RichText};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShortcutAction {
    // File & Documents
    NewCanvas,
    OpenFile,
    Save,
    SaveAs,
    Export,
    CloseDocument,
    Quit,
    SplitCanvasSideBySide,

    // Edit & Selection
    Undo,
    Redo,
    SelectAll,
    Deselect,
    InvertColorsOrMask,
    InvertSelection,
    ClearSelection,

    // Layers & View
    NewPaintLayer,
    DuplicateLayer,
    MergeLayers,
    GroupLayers,
    IsolateLayer,
    ToggleSoftProof,
    ToggleGamutWarning,
    ZoomIn,
    ZoomOut,
    Zoom100,
    ZoomFit,
    ToggleToolRail,
    ToggleRulers,
    ToggleGuides,

    // Tools & Brushes
    ToolBrush,
    ToolEraser,
    ToolMove,
    ToolTransform,
    ToolCrop,
    ToolGradient,
    ToolSelect,
    ToolLiquify,
    ToolClone,
    ToolHeal,
    ToolSpotHeal,
    ToolSmudge,
    ToolWavelet,
    SwapFgBg,
    ResetBw,
    BrushEditor,
    BrushSmaller,
    BrushLarger,
    OpacityDown,
    OpacityUp,
}

impl ShortcutAction {
    pub const ALL: &'static [ShortcutAction] = &[
        // File & Documents
        Self::NewCanvas,
        Self::OpenFile,
        Self::Save,
        Self::SaveAs,
        Self::Export,
        Self::CloseDocument,
        Self::Quit,
        Self::SplitCanvasSideBySide,
        // Edit & Selection
        Self::Undo,
        Self::Redo,
        Self::SelectAll,
        Self::Deselect,
        Self::InvertColorsOrMask,
        Self::InvertSelection,
        Self::ClearSelection,
        // Layers & View
        Self::NewPaintLayer,
        Self::DuplicateLayer,
        Self::MergeLayers,
        Self::GroupLayers,
        Self::IsolateLayer,
        Self::ToggleSoftProof,
        Self::ToggleGamutWarning,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::Zoom100,
        Self::ZoomFit,
        Self::ToggleToolRail,
        Self::ToggleRulers,
        Self::ToggleGuides,
        // Tools & Brushes
        Self::ToolBrush,
        Self::ToolEraser,
        Self::ToolMove,
        Self::ToolTransform,
        Self::ToolCrop,
        Self::ToolGradient,
        Self::ToolSelect,
        Self::ToolLiquify,
        Self::ToolClone,
        Self::ToolHeal,
        Self::ToolSpotHeal,
        Self::ToolSmudge,
        Self::ToolWavelet,
        Self::SwapFgBg,
        Self::ResetBw,
        Self::BrushEditor,
        Self::BrushSmaller,
        Self::BrushLarger,
        Self::OpacityDown,
        Self::OpacityUp,
    ];

    pub fn category(self) -> &'static str {
        match self {
            Self::NewCanvas
            | Self::OpenFile
            | Self::Save
            | Self::SaveAs
            | Self::Export
            | Self::CloseDocument
            | Self::Quit
            | Self::SplitCanvasSideBySide => "File & Documents",
            Self::Undo
            | Self::Redo
            | Self::SelectAll
            | Self::Deselect
            | Self::InvertColorsOrMask
            | Self::InvertSelection
            | Self::ClearSelection => "Edit & Selection",
            Self::NewPaintLayer
            | Self::DuplicateLayer
            | Self::MergeLayers
            | Self::GroupLayers
            | Self::IsolateLayer
            | Self::ToggleSoftProof
            | Self::ToggleGamutWarning
            | Self::ZoomIn
            | Self::ZoomOut
            | Self::Zoom100
            | Self::ZoomFit
            | Self::ToggleToolRail
            | Self::ToggleRulers
            | Self::ToggleGuides => "Layers & View",
            _ => "Tools & Brushes",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NewCanvas => "New Canvas",
            Self::OpenFile => "Open Image / Project",
            Self::Save => "Save Project (.kra)",
            Self::SaveAs => "Save Project As…",
            Self::Export => "Export Image…",
            Self::CloseDocument => "Close Active Image",
            Self::Quit => "Quit Kroma",
            Self::SplitCanvasSideBySide => "Split Canvas Side-by-Side",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::SelectAll => "Select All",
            Self::Deselect => "Deselect",
            Self::InvertColorsOrMask => "Invert Layer Colors / Mask",
            Self::InvertSelection => "Invert Selection",
            Self::ClearSelection => "Clear Selected Pixels",
            Self::NewPaintLayer => "New Paint Layer",
            Self::DuplicateLayer => "Duplicate Layer",
            Self::MergeLayers => "Merge Down / Selected / Group",
            Self::GroupLayers => "Group Selected Layers",
            Self::IsolateLayer => "Isolate Active Layer View",
            Self::ToggleSoftProof => "Toggle CMYK Soft-Proof",
            Self::ToggleGamutWarning => "Toggle Out-of-Gamut Warning",
            Self::ZoomIn => "Zoom In",
            Self::ZoomOut => "Zoom Out",
            Self::Zoom100 => "Zoom 100%",
            Self::ZoomFit => "Zoom Fit to Window",
            Self::ToggleToolRail => "Toggle Tool Rail",
            Self::ToggleRulers => "Show / Hide Canvas Rulers",
            Self::ToggleGuides => "Show / Hide Precision Guides",
            Self::ToolBrush => "Tool: Soft Brush",
            Self::ToolEraser => "Tool: Eraser",
            Self::ToolMove => "Tool: Move Layer",
            Self::ToolTransform => "Tool: Free Transform",
            Self::ToolCrop => "Tool: Crop",
            Self::ToolGradient => "Tool: Gradient",
            Self::ToolSelect => "Tool: Selection",
            Self::ToolLiquify => "Tool: Liquify",
            Self::ToolClone => "Tool: Clone Stamp",
            Self::ToolHeal => "Tool: Healing Brush",
            Self::ToolSpotHeal => "Tool: Spot Heal",
            Self::ToolSmudge => "Tool: Color Smudge",
            Self::ToolWavelet => "Tool: Wavelet Brush",
            Self::SwapFgBg => "Swap Foreground / Background Color",
            Self::ResetBw => "Reset Default Black & White",
            Self::BrushEditor => "Toggle Brush Settings Editor",
            Self::BrushSmaller => "Decrease Brush Size",
            Self::BrushLarger => "Increase Brush Size",
            Self::OpacityDown => "Decrease Brush Opacity",
            Self::OpacityUp => "Increase Brush Opacity",
        }
    }

    pub fn default_binding(self) -> Option<KeyChord> {
        let kc = |ctrl, shift, alt, key: &str| {
            Some(KeyChord {
                ctrl,
                shift,
                alt,
                key: key.to_string(),
            })
        };
        match self {
            Self::NewCanvas => kc(true, false, false, "N"),
            Self::OpenFile => kc(true, false, false, "O"),
            Self::Save => kc(true, false, false, "S"),
            Self::SaveAs => kc(true, true, false, "S"),
            Self::Export => kc(true, true, false, "E"),
            Self::CloseDocument => kc(true, false, false, "W"),
            Self::Quit => kc(true, false, false, "Q"),
            Self::SplitCanvasSideBySide => kc(true, false, true, "V"),
            Self::Undo => kc(true, false, false, "Z"),
            Self::Redo => kc(true, true, false, "Z"),
            Self::SelectAll => kc(true, false, false, "A"),
            Self::Deselect => kc(true, true, false, "A"),
            Self::InvertColorsOrMask => kc(true, false, false, "I"),
            Self::InvertSelection => kc(true, true, false, "I"),
            Self::ClearSelection => kc(false, false, false, "Delete"),
            Self::NewPaintLayer => kc(false, false, false, "Insert"),
            Self::DuplicateLayer => kc(true, false, false, "J"),
            Self::MergeLayers => kc(true, false, false, "E"),
            Self::GroupLayers => kc(true, false, false, "G"),
            Self::IsolateLayer => kc(false, false, true, "I"),
            Self::ToggleSoftProof => kc(true, false, false, "Y"),
            Self::ToggleGamutWarning => kc(true, true, false, "Y"),
            Self::ZoomIn => kc(true, false, false, "Equals"),
            Self::ZoomOut => kc(true, false, false, "Minus"),
            Self::Zoom100 => kc(false, false, false, "Num1"),
            Self::ZoomFit => kc(false, false, false, "Num2"),
            Self::ToggleToolRail => kc(false, false, false, "Tab"),
            Self::ToggleRulers => kc(true, false, false, "R"),
            Self::ToggleGuides => kc(true, false, false, "Semicolon"),
            Self::ToolBrush => kc(false, false, false, "B"),
            Self::ToolEraser => kc(false, false, false, "E"),
            Self::ToolMove => kc(false, false, false, "T"),
            Self::ToolTransform => kc(true, false, false, "T"),
            Self::ToolCrop => kc(false, false, false, "C"),
            Self::ToolGradient => kc(false, false, false, "G"),
            Self::ToolSelect => kc(false, false, false, "M"),
            Self::ToolLiquify => kc(false, false, false, "L"),
            Self::ToolClone => kc(false, false, false, "S"),
            Self::ToolHeal => kc(false, false, false, "H"),
            Self::ToolSpotHeal => kc(false, false, false, "J"),
            Self::ToolSmudge => kc(false, false, false, "U"),
            Self::ToolWavelet => kc(false, false, false, "W"),
            Self::SwapFgBg => kc(false, false, false, "X"),
            Self::ResetBw => kc(false, false, false, "D"),
            Self::BrushEditor => kc(false, false, false, "F5"),
            Self::BrushSmaller => kc(false, false, false, "OpenBracket"),
            Self::BrushLarger => kc(false, false, false, "CloseBracket"),
            Self::OpacityDown => kc(false, false, false, "I"),
            Self::OpacityUp => kc(false, false, false, "O"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyChord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: String,
}

impl KeyChord {
    pub fn display(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        let nice_key = match self.key.as_str() {
            "OpenBracket" => "[",
            "CloseBracket" => "]",
            "Semicolon" => ";",
            "Equals" | "Plus" => "+",
            "Minus" => "-",
            "Num0" => "0",
            "Num1" => "1",
            "Num2" => "2",
            "Num3" => "3",
            "Num4" => "4",
            "Num5" => "5",
            "Num6" => "6",
            "Num7" => "7",
            "Num8" => "8",
            "Num9" => "9",
            "Delete" => "Del",
            "Insert" => "Ins",
            other => other,
        };
        parts.push(nice_key);
        parts.join("+")
    }

    pub fn to_egui_key(&self) -> Option<Key> {
        str_to_key(&self.key)
    }

    pub fn is_pressed(&self, input: &egui::InputState) -> bool {
        let Some(k) = self.to_egui_key() else {
            return false;
        };
        let key_hit = input.key_pressed(k)
            || (self.key == "Equals" && input.key_pressed(Key::Plus));
        if !key_hit {
            return false;
        }
        let ctrl_ok = input.modifiers.command == self.ctrl;
        let alt_ok = input.modifiers.alt == self.alt;
        // For `+` / `=` on keyboards where `+` is Shift+=, allow Shift match gracefully
        let shift_ok = if self.key == "Equals" && input.key_pressed(Key::Plus) {
            true
        } else {
            input.modifiers.shift == self.shift
        };
        ctrl_ok && shift_ok && alt_ok
    }
}

fn str_to_key(s: &str) -> Option<Key> {
    Key::from_name(s).or_else(|| match s {
        "OpenBracket" => Some(Key::OpenBracket),
        "CloseBracket" => Some(Key::CloseBracket),
        "Semicolon" => Some(Key::Semicolon),
        "Equals" => Some(Key::Equals),
        "Plus" => Some(Key::Plus),
        "Minus" => Some(Key::Minus),
        "Num0" => Some(Key::Num0),
        "Num1" => Some(Key::Num1),
        "Num2" => Some(Key::Num2),
        "Num3" => Some(Key::Num3),
        "Num4" => Some(Key::Num4),
        "Num5" => Some(Key::Num5),
        "Num6" => Some(Key::Num6),
        "Num7" => Some(Key::Num7),
        "Num8" => Some(Key::Num8),
        "Num9" => Some(Key::Num9),
        "Delete" => Some(Key::Delete),
        "Insert" => Some(Key::Insert),
        "Tab" => Some(Key::Tab),
        "Space" => Some(Key::Space),
        "F1" => Some(Key::F1),
        "F2" => Some(Key::F2),
        "F3" => Some(Key::F3),
        "F4" => Some(Key::F4),
        "F5" => Some(Key::F5),
        "F6" => Some(Key::F6),
        "F7" => Some(Key::F7),
        "F8" => Some(Key::F8),
        "F9" => Some(Key::F9),
        "F10" => Some(Key::F10),
        "F11" => Some(Key::F11),
        "F12" => Some(Key::F12),
        _ => None,
    })
}

fn key_to_str(k: Key) -> String {
    format!("{k:?}")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShortcutMap {
    pub bindings: HashMap<ShortcutAction, Option<KeyChord>>,
}

impl Default for ShortcutMap {
    fn default() -> Self {
        let mut bindings = HashMap::new();
        for &a in ShortcutAction::ALL {
            bindings.insert(a, a.default_binding());
        }
        Self { bindings }
    }
}

fn shortcuts_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("shortcuts.json")
}

impl ShortcutMap {
    pub fn load() -> Self {
        let mut map = Self::default();
        if let Ok(text) = fs::read_to_string(shortcuts_path()) {
            if let Ok(saved) = serde_json::from_str::<Self>(&text) {
                for (k, v) in saved.bindings {
                    map.bindings.insert(k, v);
                }
            }
        }
        map
    }

    pub fn save(&self) {
        let p = shortcuts_path();
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(&p, json);
        }
    }

    pub fn get(&self, action: ShortcutAction) -> Option<&KeyChord> {
        self.bindings.get(&action).and_then(|o| o.as_ref())
    }

    pub fn label_for(&self, action: ShortcutAction) -> String {
        self.get(action).map(|k| k.display()).unwrap_or_else(|| "Unbound".into())
    }

    pub fn triggered_action(&self, input: &egui::InputState) -> Option<ShortcutAction> {
        // Also support Ctrl+D as a secondary convenience alias for Deselect if unbound to anything else
        for &action in ShortcutAction::ALL {
            if let Some(chord) = self.get(action) {
                if chord.is_pressed(input) {
                    return Some(action);
                }
            }
        }
        if input.modifiers.command && !input.modifiers.shift && !input.modifiers.alt && input.key_pressed(Key::D) {
            let ctrl_d = KeyChord { ctrl: true, shift: false, alt: false, key: "D".into() };
            let used = self.bindings.values().any(|v| v.as_ref() == Some(&ctrl_d));
            if !used {
                return Some(ShortcutAction::Deselect);
            }
        }
        None
    }

    pub fn conflict_count(&self, chord: &KeyChord) -> usize {
        self.bindings.values().filter(|v| v.as_ref() == Some(chord)).count()
    }
}

pub struct ShortcutEditorState {
    pub open: bool,
    pub search: String,
    pub capturing: Option<ShortcutAction>,
}

impl Default for ShortcutEditorState {
    fn default() -> Self {
        Self {
            open: false,
            search: String::new(),
            capturing: None,
        }
    }
}

impl ShortcutEditorState {
    pub fn show_window(&mut self, ctx: &egui::Context, map: &mut ShortcutMap, status: &mut String) {
        if !self.open {
            self.capturing = None;
            return;
        }

        // Capture next key press cleanly when listening!
        if let Some(target_action) = self.capturing {
            let captured = ctx.input(|i| {
                if i.key_pressed(Key::Escape) {
                    return Some(Err("cancel"));
                }
                if i.key_pressed(Key::Backspace) {
                    return Some(Err("clear"));
                }
                for ev in &i.events {
                    if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                        return Some(Ok(KeyChord {
                            ctrl: modifiers.command,
                            shift: modifiers.shift,
                            alt: modifiers.alt,
                            key: key_to_str(*key),
                        }));
                    }
                }
                None
            });
            if let Some(res) = captured {
                match res {
                    Ok(chord) => {
                        let nice = chord.display();
                        map.bindings.insert(target_action, Some(chord));
                        map.save();
                        *status = format!("Shortcut '{}' set to {nice}.", target_action.label());
                    }
                    Err("clear") => {
                        map.bindings.insert(target_action, None);
                        map.save();
                        *status = format!("Cleared shortcut for '{}'.", target_action.label());
                    }
                    _ => {}
                }
                self.capturing = None;
            }
        }

        let mut keep_open = self.open;
        egui::Window::new("⌨ Keyboard Shortcuts")
            .id(egui::Id::unique("kroma_shortcuts_editor_win"))
            .open(&mut keep_open)
            .collapsible(false)
            .resizable(true)
            .default_size([540.0, 560.0])
            .min_size([440.0, 360.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Search:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search)
                            .hint_text("Filter actions or keys…")
                            .desired_width(220.0),
                    );
                    if !self.search.is_empty() && ui.small_button("✕").clicked() {
                        self.search.clear();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("↺ Reset All Defaults").clicked() {
                            *map = ShortcutMap::default();
                            map.save();
                            self.capturing = None;
                            *status = "Reset all keyboard shortcuts to defaults.".into();
                        }
                    });
                });
                ui.label(
                    RichText::new("Click any shortcut button, then press your new key combination (Backspace = Clear, Esc = Cancel).")
                        .size(10.5)
                        .color(Color32::from_rgb(155, 170, 185)),
                );
                ui.separator();

                let q = self.search.trim().to_ascii_lowercase();
                let categories = ["File & Documents", "Edit & Selection", "Layers & View", "Tools & Brushes"];

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - 10.0).max(200.0))
                    .show(ui, |ui| {
                        for cat in categories {
                            let rows: Vec<ShortcutAction> = ShortcutAction::ALL
                                .iter()
                                .copied()
                                .filter(|a| a.category() == cat)
                                .filter(|a| {
                                    if q.is_empty() {
                                        return true;
                                    }
                                    a.label().to_ascii_lowercase().contains(&q)
                                        || map.label_for(*a).to_ascii_lowercase().contains(&q)
                                })
                                .collect();
                            if rows.is_empty() {
                                continue;
                            }
                            ui.add_space(4.0);
                            ui.label(RichText::new(cat).strong().size(12.0).color(Color32::from_rgb(120, 205, 250)));
                            ui.separator();

                            for action in rows {
                                let cur = map.get(action).cloned();
                                let is_cap = self.capturing == Some(action);
                                let has_conflict = cur.as_ref().is_some_and(|c| map.conflict_count(c) > 1);
                                let is_default = cur == action.default_binding();

                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [245.0, 22.0],
                                        egui::Label::new(RichText::new(action.label()).size(11.5)).truncate(),
                                    );
                                    let btn_txt = if is_cap {
                                        RichText::new("Press keys…").strong().color(Color32::from_rgb(255, 225, 110))
                                    } else if let Some(ref c) = cur {
                                        let col = if has_conflict {
                                            Color32::from_rgb(255, 145, 120)
                                        } else {
                                            Color32::from_rgb(225, 235, 245)
                                        };
                                        RichText::new(c.display()).monospace().color(col)
                                    } else {
                                        RichText::new("Unbound").italics().color(Color32::from_rgb(125, 132, 142))
                                    };
                                    let btn = egui::Button::new(btn_txt)
                                        .min_size(egui::Vec2::new(128.0, 22.0))
                                        .fill(if is_cap {
                                            Color32::from_rgb(76, 62, 24)
                                        } else {
                                            Color32::from_rgb(52, 58, 65)
                                        });
                                    if ui.add(btn).clicked() {
                                        self.capturing = if is_cap { None } else { Some(action) };
                                    }
                                    if has_conflict {
                                        ui.label(
                                            RichText::new("⚠")
                                                .color(Color32::from_rgb(255, 165, 90)),
                                        )
                                        .on_hover_text("Duplicate shortcut assigned to more than one action");
                                    }
                                    if !is_default {
                                        if ui.small_button("↺").on_hover_text("Reset to default").clicked() {
                                            map.bindings.insert(action, action.default_binding());
                                            map.save();
                                        }
                                    }
                                });
                            }
                        }
                    });
            });
        self.open = keep_open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_default_shortcuts_resolve_to_valid_egui_keys() {
        let map = ShortcutMap::default();
        for &a in ShortcutAction::ALL {
            if let Some(c) = map.get(a) {
                assert!(
                    c.to_egui_key().is_some(),
                    "Shortcut {:?} has unparseable key '{}'",
                    a,
                    c.key
                );
            }
        }
    }
}
