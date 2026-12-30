//! Persistent User Workspace Layouts (`~/.config/kroma/workspaces.json`)!
//!
//! Saves & restores complete `egui_dock::DockState<KromaTab>` layouts (splits, panel sizes,
//! active tabs, open dockers, and Left Tool Rail visibility), plus built-in Studio presets
//! and automatic last-session layout restoration!

use std::fs;
use std::path::PathBuf;

use egui_dock::{DockState, NodeIndex};
use serde::{Deserialize, Serialize};

use crate::app::{default_dock_layout, KromaTab};

#[derive(Clone, Serialize, Deserialize)]
pub struct SavedWorkspaceLayout {
    pub name: String,
    pub show_tool_rail: bool,
    pub dock_state: DockState<KromaTab>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StudioTabsMode {
    /// Blender-style vertical icon bar on the left edge of the Studio panel (single clean header on top — zero duplicate tabs!).
    SideRail,
    /// Top tab bar with a couple of full-size tabs and the remaining studio tabs collapsed into crisp vector icons!
    TopCompact,
}

impl Default for StudioTabsMode {
    fn default() -> Self {
        Self::SideRail
    }
}

fn default_ui_scale() -> f32 {
    1.0
}

#[derive(Serialize, Deserialize)]
pub struct WorkspaceStore {
    #[serde(default)]
    pub active_name: String,
    #[serde(default)]
    pub last_show_tool_rail: Option<bool>,
    #[serde(default)]
    pub last_dock_state: Option<DockState<KromaTab>>,
    #[serde(default)]
    pub layouts: Vec<SavedWorkspaceLayout>,
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,
    #[serde(default)]
    pub studio_tabs_mode: StudioTabsMode,
}

impl Default for WorkspaceStore {
    fn default() -> Self {
        Self {
            active_name: String::new(),
            last_show_tool_rail: None,
            last_dock_state: None,
            layouts: Vec::new(),
            ui_scale: 1.0,
            studio_tabs_mode: StudioTabsMode::SideRail,
        }
    }
}

fn workspaces_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("workspaces.json")
}

/// Normalizes any open `KromaTab::Document(_)` tabs back to a single `KromaTab::Canvas` placeholder
/// so saved workspace layouts remain 100% portable across sessions!
pub fn normalize_layout_for_save(dock_state: &DockState<KromaTab>) -> DockState<KromaTab> {
    let mut clean = dock_state.clone();
    let mut replaced_one = false;
    for (_, tab) in clean.iter_all_tabs_mut() {
        if matches!(tab, KromaTab::Document(_)) {
            if !replaced_one {
                *tab = KromaTab::Canvas;
                replaced_one = true;
            }
        }
    }
    clean.retain_tabs(|t| !matches!(t, KromaTab::Document(_)));
    if clean.find_tab(&KromaTab::Canvas).is_none() {
        clean.push_to_focused_leaf(KromaTab::Canvas);
    }
    clean
}

impl WorkspaceStore {
    pub fn load() -> Self {
        let p = workspaces_path();
        fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_to_disk(&self) -> Result<(), String> {
        let p = workspaces_path();
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| format!("serialize workspaces: {e}"))?;
        fs::write(&p, json).map_err(|e| format!("write workspaces: {e}"))
    }

    pub fn save_named_layout(&mut self, name: &str, dock_state: &DockState<KromaTab>, show_tool_rail: bool) -> Result<(), String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Layout name cannot be empty".into());
        }
        let norm = normalize_layout_for_save(dock_state);
        if let Some(existing) = self.layouts.iter_mut().find(|l| l.name.eq_ignore_ascii_case(clean)) {
            existing.name = clean.to_string();
            existing.show_tool_rail = show_tool_rail;
            existing.dock_state = norm.clone();
        } else {
            self.layouts.push(SavedWorkspaceLayout {
                name: clean.to_string(),
                show_tool_rail,
                dock_state: norm.clone(),
            });
        }
        self.active_name = clean.to_string();
        self.last_show_tool_rail = Some(show_tool_rail);
        self.last_dock_state = Some(norm);
        self.save_to_disk()
    }

    pub fn delete_layout(&mut self, name: &str) -> bool {
        let before = self.layouts.len();
        self.layouts.retain(|l| !l.name.eq_ignore_ascii_case(name));
        if self.layouts.len() != before {
            let _ = self.save_to_disk();
            true
        } else {
            false
        }
    }

    pub fn save_last_session(
        &mut self,
        dock_state: &DockState<KromaTab>,
        show_tool_rail: bool,
        studio_tabs_mode: StudioTabsMode,
        ui_scale: f32,
    ) {
        self.last_show_tool_rail = Some(show_tool_rail);
        self.studio_tabs_mode = studio_tabs_mode;
        self.ui_scale = ui_scale.clamp(0.80, 1.60);
        self.last_dock_state = Some(normalize_layout_for_save(dock_state));
        let _ = self.save_to_disk();
    }

    /// Ensures the loaded layout always contains `KromaTab::Canvas` so the user is never stranded!
    pub fn restore_startup_layout(&self) -> (DockState<KromaTab>, bool) {
        if let Some(ref saved) = self.last_dock_state {
            let norm = normalize_layout_for_save(saved);
            if norm.find_tab(&KromaTab::Canvas).is_some() {
                return (norm, self.last_show_tool_rail.unwrap_or(true));
            }
        }
        (default_dock_layout(), true)
    }
}

/// Built-in Preset: Color Grading & OpenFX (Canvas + dedicated OpenFX / Scopes / Layers!)
pub fn grading_ofx_layout() -> DockState<KromaTab> {
    let mut dock = DockState::new(vec![KromaTab::Canvas]);
    let surface = dock.main_surface_mut();
    let [_center, right] = surface.split_right(
        NodeIndex::root(),
        0.72,
        vec![
            KromaTab::OfxStudio,
            KromaTab::Scopes,
            KromaTab::AdvColor,
            KromaTab::Filters,
            KromaTab::AiStudio,
        ],
    );
    let [_right_top, _right_bot] = surface.split_below(right, 0.58, vec![KromaTab::Layers, KromaTab::BrushPresets]);
    dock
}

/// Built-in Preset: Minimal Max-Canvas Retouch (Huge canvas + slim right Layers & Color)
pub fn minimal_retouch_layout() -> DockState<KromaTab> {
    let mut dock = DockState::new(vec![KromaTab::Canvas]);
    let surface = dock.main_surface_mut();
    let [_center, right] = surface.split_right(NodeIndex::root(), 0.82, vec![KromaTab::AdvColor, KromaTab::BrushPresets]);
    let [_right_top, _right_bot] = surface.split_below(right, 0.36, vec![KromaTab::Layers]);
    dock
}
