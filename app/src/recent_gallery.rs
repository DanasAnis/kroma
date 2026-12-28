//! Full-Canvas Start Screen & Masonry Recent Projects / Images Browser for Kroma Studio.
//!
//! Features:
//! - **Masonry Gallery (default)** & **Compact List** display modes — choice persisted in
//!   `~/.config/kroma/gallery_prefs.json` so Kroma always remembers your last picked layout!
//! - Tracks recently opened, edited, saved (`.kra`/`.ora`), and exported images & projects.
//! - **Non-blocking background thumbnail loader** with mtime invalidation (saving/exporting
//!   updates thumbnails automatically!) and **0% idle CPU** once visible tiles finish loading.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use egui::{Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use kroma_core::RgbaImage;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GalleryViewMode {
    Masonry,
    List,
}

impl Default for GalleryViewMode {
    fn default() -> Self {
        Self::Masonry
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GalleryFilter {
    All,
    Projects,
    Images,
}

impl Default for GalleryFilter {
    fn default() -> Self {
        Self::All
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GalleryPrefs {
    #[serde(default)]
    pub view_mode: GalleryViewMode,
    #[serde(default)]
    pub filter: GalleryFilter,
}

impl Default for GalleryPrefs {
    fn default() -> Self {
        Self {
            view_mode: GalleryViewMode::Masonry,
            filter: GalleryFilter::All,
        }
    }
}

fn prefs_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("gallery_prefs.json")
}

impl GalleryPrefs {
    pub fn load() -> Self {
        std::fs::read_to_string(prefs_path())
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = prefs_path();
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(&p, json);
        }
    }
}

pub enum GalleryAction {
    None,
    OpenDialog,
    NewCanvasDialog,
    OpenPath(PathBuf),
    RemoveRecent(PathBuf),
    ClearRecent,
}

struct ThumbRequest {
    path: PathBuf,
    mtime_secs: u64,
}

struct ThumbResult {
    path: PathBuf,
    mtime_secs: u64,
    thumb: Option<RgbaImage>,
    orig_dims: Option<(u32, u32)>,
    file_size: u64,
}

enum CachedThumb {
    Ready {
        mtime_secs: u64,
        tex: TextureHandle,
        thumb_w: u32,
        thumb_h: u32,
        orig_dims: Option<(u32, u32)>,
        file_size: u64,
    },
    Failed {
        mtime_secs: u64,
        file_size: u64,
    },
}

pub struct RecentGalleryState {
    pub prefs: GalleryPrefs,
    pub search: String,
    cache: HashMap<PathBuf, CachedThumb>,
    in_flight: HashSet<(PathBuf, u64)>,
    req_tx: Option<Sender<ThumbRequest>>,
    res_rx: Option<Receiver<ThumbResult>>,
}

impl Default for RecentGalleryState {
    fn default() -> Self {
        Self::new()
    }
}

impl RecentGalleryState {
    pub fn new() -> Self {
        Self {
            prefs: GalleryPrefs::load(),
            search: String::new(),
            cache: HashMap::new(),
            in_flight: HashSet::new(),
            req_tx: None,
            res_rx: None,
        }
    }

    fn ensure_worker(&mut self) {
        if self.req_tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<ThumbRequest>();
        let (res_tx, res_rx) = mpsc::channel::<ThumbResult>();
        std::thread::spawn(move || {
            while let Ok(req) = req_rx.recv() {
                let file_size = std::fs::metadata(&req.path).map(|m| m.len()).unwrap_or(0);
                let decoded = decode_gallery_thumbnail(&req.path, 380);
                let (thumb, orig_dims) = match decoded {
                    Some((img, dims)) => (Some(img), Some(dims)),
                    None => (None, None),
                };
                if res_tx
                    .send(ThumbResult {
                        path: req.path,
                        mtime_secs: req.mtime_secs,
                        thumb,
                        orig_dims,
                        file_size,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        self.req_tx = Some(req_tx);
        self.res_rx = Some(res_rx);
    }

    fn poll_results(&mut self, ctx: &egui::Context) {
        let mut received = Vec::new();
        if let Some(ref rx) = self.res_rx {
            while let Ok(item) = rx.try_recv() {
                received.push(item);
            }
        }
        for item in received {
            self.in_flight.remove(&(item.path.clone(), item.mtime_secs));
            match item.thumb {
                Some(img) => {
                    let ci = ColorImage::from_rgba_unmultiplied(
                        [img.width as usize, img.height as usize],
                        &img.data,
                    );
                    let tex_name = format!("kroma_gal_{}", item.path.display());
                    let tex = ctx.load_texture(tex_name, ci, TextureOptions::LINEAR);
                    self.cache.insert(
                        item.path,
                        CachedThumb::Ready {
                            mtime_secs: item.mtime_secs,
                            tex,
                            thumb_w: img.width,
                            thumb_h: img.height,
                            orig_dims: item.orig_dims,
                            file_size: item.file_size,
                        },
                    );
                }
                None => {
                    self.cache.insert(
                        item.path,
                        CachedThumb::Failed {
                            mtime_secs: item.mtime_secs,
                            file_size: item.file_size,
                        },
                    );
                }
            }
        }
        if !self.in_flight.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    fn request_thumb_if_needed(&mut self, path: &Path, mtime_secs: u64) {
        let up_to_date = match self.cache.get(path) {
            Some(CachedThumb::Ready { mtime_secs: m, .. }) => *m == mtime_secs,
            Some(CachedThumb::Failed { mtime_secs: m, .. }) => *m == mtime_secs,
            None => false,
        };
        if up_to_date {
            return;
        }
        let key = (path.to_path_buf(), mtime_secs);
        if self.in_flight.contains(&key) {
            return;
        }
        self.ensure_worker();
        if let Some(ref tx) = self.req_tx {
            if tx
                .send(ThumbRequest {
                    path: path.to_path_buf(),
                    mtime_secs,
                })
                .is_ok()
            {
                self.in_flight.insert(key);
            }
        }
    }

    /// Renders the full-canvas Kroma Studio Start & Recent Gallery browser.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        recent_files: &[PathBuf],
        logo: Option<&TextureHandle>,
    ) -> GalleryAction {
        self.poll_results(ui.ctx());

        let mut action = GalleryAction::None;
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(33, 36, 40));

        // Gather metadata & filter items
        let query = self.search.trim().to_ascii_lowercase();
        let mut total_projects = 0usize;
        let mut total_images = 0usize;
        let mut filtered: Vec<(PathBuf, u64, u64)> = Vec::with_capacity(recent_files.len());
        for p in recent_files {
            if !p.exists() {
                continue;
            }
            let is_proj = is_project_file(p);
            if is_proj {
                total_projects += 1;
            } else {
                total_images += 1;
            }
            let pass_filter = match self.prefs.filter {
                GalleryFilter::All => true,
                GalleryFilter::Projects => is_proj,
                GalleryFilter::Images => !is_proj,
            };
            if !pass_filter {
                continue;
            }
            if !query.is_empty() {
                let hay = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !hay.contains(&query) {
                    continue;
                }
            }
            let (mtime, fsize) = file_meta(p);
            self.request_thumb_if_needed(p, mtime);
            filtered.push((p.clone(), mtime, fsize));
        }

        ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(16.0, 12.0))), |ui| {
            // 1. Sleek Full-Width Studio Header Bar
            egui::Frame::NONE
                .fill(Color32::from_rgb(41, 45, 51))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(14, 10))
                .stroke(Stroke::new(1.0, Color32::from_rgb(60, 67, 76)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(tex) = logo {
                            ui.image((tex.id(), Vec2::splat(36.0)));
                            ui.add_space(6.0);
                        }
                        ui.vertical(|ui| {
                            ui.label(
                                egui::RichText::new("KROMA STUDIO")
                                    .size(16.0)
                                    .strong()
                                    .color(Color32::from_rgb(61, 174, 233)),
                            );
                            ui.label(
                                egui::RichText::new("Drag & Drop any Photo (8/16-bit PNG, TIFF, JPG, WebP) or Project (.kra / .ora) anywhere")
                                    .size(11.0)
                                    .color(Color32::from_rgb(155, 168, 182)),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .button(egui::RichText::new("➕ New Studio Canvas…").size(12.0))
                                .clicked()
                            {
                                action = GalleryAction::NewCanvasDialog;
                            }
                            ui.add_space(4.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("📂 Open Photo / .kra…")
                                            .size(12.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(46, 122, 168)),
                                )
                                .clicked()
                            {
                                action = GalleryAction::OpenDialog;
                            }
                        });
                    });
                });

            ui.add_space(8.0);

            // 2. Gallery Controls Toolbar: Category Filters + Search + Memorized View Mode Switcher!
            let mut prefs_changed = false;
            ui.horizontal_wrapped(|ui| {
                let all_n = total_projects + total_images;
                if ui
                    .selectable_label(self.prefs.filter == GalleryFilter::All, format!("All ({all_n})"))
                    .clicked()
                {
                    self.prefs.filter = GalleryFilter::All;
                    prefs_changed = true;
                }
                if ui
                    .selectable_label(
                        self.prefs.filter == GalleryFilter::Projects,
                        format!("Projects ({total_projects})"),
                    )
                    .clicked()
                {
                    self.prefs.filter = GalleryFilter::Projects;
                    prefs_changed = true;
                }
                if ui
                    .selectable_label(
                        self.prefs.filter == GalleryFilter::Images,
                        format!("Images ({total_images})"),
                    )
                    .clicked()
                {
                    self.prefs.filter = GalleryFilter::Images;
                    prefs_changed = true;
                }

                ui.add_space(10.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .desired_width(180.0)
                        .hint_text("🔍 Filter recent…"),
                );
                if !self.search.is_empty() && ui.small_button("✕").clicked() {
                    self.search.clear();
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !recent_files.is_empty()
                        && ui
                            .small_button("Clear")
                            .on_hover_text("Clear Recent Files history (does not delete files on disk)")
                            .clicked()
                    {
                        action = GalleryAction::ClearRecent;
                    }
                    ui.add_space(6.0);
                    if ui
                        .selectable_label(self.prefs.view_mode == GalleryViewMode::List, "☰ List")
                        .on_hover_text("Compact list browser (remembered)")
                        .clicked()
                    {
                        self.prefs.view_mode = GalleryViewMode::List;
                        prefs_changed = true;
                    }
                    if ui
                        .selectable_label(self.prefs.view_mode == GalleryViewMode::Masonry, "▦ Masonry")
                        .on_hover_text("Masonry visual gallery (default, remembered)")
                        .clicked()
                    {
                        self.prefs.view_mode = GalleryViewMode::Masonry;
                        prefs_changed = true;
                    }
                });
            });
            if prefs_changed {
                self.prefs.save();
            }

            ui.add_space(8.0);

            // 3. Full-Canvas Content Area: Empty Drop Zone OR Masonry Gallery OR Compact List
            if filtered.is_empty() {
                self.show_empty_drop_zone(ui, recent_files.is_empty(), logo, &mut action);
            } else {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.prefs.view_mode {
                            GalleryViewMode::Masonry => {
                                self.show_masonry_grid(ui, &filtered, &mut action);
                            }
                            GalleryViewMode::List => {
                                self.show_compact_list(ui, &filtered, &mut action);
                            }
                        }
                        ui.add_space(12.0);
                    });
            }
        });

        action
    }

    fn show_empty_drop_zone(
        &self,
        ui: &mut egui::Ui,
        truly_empty: bool,
        logo: Option<&TextureHandle>,
        action: &mut GalleryAction,
    ) {
        ui.centered_and_justified(|ui| {
            egui::Frame::NONE
                .fill(Color32::from_rgb(41, 45, 51))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(28))
                .stroke(Stroke::new(1.2, Color32::from_rgb(66, 74, 84)))
                .show(ui, |ui| {
                    ui.set_max_width(440.0);
                    ui.vertical_centered(|ui| {
                        if let Some(tex) = logo {
                            ui.image((tex.id(), Vec2::splat(84.0)));
                            ui.add_space(8.0);
                        }
                        if truly_empty {
                            ui.label(
                                egui::RichText::new("Your Recent Photos & Projects Will Appear Here")
                                    .size(15.0)
                                    .strong()
                                    .color(Color32::from_rgb(220, 230, 240)),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new("Drag & drop images or .kra projects onto this canvas to start editing.")
                                    .size(12.0)
                                    .color(Color32::from_rgb(160, 174, 188)),
                            );
                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                if ui.button(egui::RichText::new("📂 Open Photo / .kra…").strong()).clicked() {
                                    *action = GalleryAction::OpenDialog;
                                }
                                if ui.button("➕ New Studio Canvas…").clicked() {
                                    *action = GalleryAction::NewCanvasDialog;
                                }
                            });
                        } else {
                            ui.label(
                                egui::RichText::new("No matching recent files")
                                    .size(14.5)
                                    .strong()
                                    .color(Color32::from_rgb(210, 220, 232)),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new("Try switching the filter tab or clearing the search box.")
                                    .size(11.5)
                                    .color(Color32::from_rgb(155, 168, 180)),
                            );
                        }
                    });
                });
        });
    }

    fn show_masonry_grid(
        &self,
        ui: &mut egui::Ui,
        items: &[(PathBuf, u64, u64)],
        action: &mut GalleryAction,
    ) {
        let avail_w = (ui.available_width() - 8.0).max(240.0);
        let gap = 12.0f32;
        let cols = ((avail_w + gap) / 235.0).floor().clamp(2.0, 6.0) as usize;
        let col_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).max(150.0);
        let footer_h = 44.0f32;

        // Greedy shortest-column masonry placement preserving natural aspect ratios!
        let mut col_y = vec![0.0f32; cols];
        let mut placements: Vec<(usize, Rect, f32)> = Vec::with_capacity(items.len());

        for (idx, (path, _, _)) in items.iter().enumerate() {
            let aspect_h_over_w = match self.cache.get(path) {
                Some(CachedThumb::Ready { thumb_w, thumb_h, .. }) if *thumb_w > 0 && *thumb_h > 0 => {
                    (*thumb_h as f32 / *thumb_w as f32).clamp(0.55, 1.60)
                }
                _ => 0.75,
            };
            let img_h = (col_w * aspect_h_over_w).round();
            let card_h = img_h + footer_h;

            // Pick the shortest column
            let mut best_col = 0usize;
            for c in 1..cols {
                if col_y[c] < col_y[best_col] {
                    best_col = c;
                }
            }
            let x = best_col as f32 * (col_w + gap);
            let y = col_y[best_col];
            placements.push((
                idx,
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(col_w, card_h)),
                img_h,
            ));
            col_y[best_col] += card_h + gap;
        }

        let total_h = col_y.into_iter().fold(0.0f32, f32::max).max(120.0);
        let (canvas_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, total_h), Sense::hover());
        let origin = canvas_rect.min;
        let clip = ui.clip_rect();

        for (idx, rel_rect, img_h) in placements {
            let card_rect = rel_rect.translate(origin.to_vec2());
            // Skip off-screen cards cleanly
            if card_rect.max.y < clip.min.y - 40.0 || card_rect.min.y > clip.max.y + 40.0 {
                continue;
            }
            let (ref path, mtime, fsize) = items[idx];
            let card_id = ui.scope_id().with(("gal_card", idx, path));
            let resp = ui.interact(card_rect, card_id, Sense::click());
            let hovered = resp.hovered();

            let p = ui.painter();
            let bg = if hovered {
                Color32::from_rgb(48, 54, 62)
            } else {
                Color32::from_rgb(40, 44, 50)
            };
            let border = if hovered {
                Stroke::new(1.6, Color32::from_rgb(61, 174, 233))
            } else {
                Stroke::new(1.0, Color32::from_rgb(58, 64, 72))
            };
            p.rect(card_rect, CornerRadius::same(7), bg, border, egui::StrokeKind::Inside);

            // Thumbnail image area
            let img_rect = Rect::from_min_size(
                card_rect.min + Vec2::new(1.0, 1.0),
                Vec2::new((card_rect.width() - 2.0).max(1.0), (img_h - 1.0).max(1.0)),
            );
            p.rect_filled(img_rect, CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, Color32::from_rgb(26, 29, 33));

            let mut orig_dims = None;
            let mut size_bytes = fsize;
            match self.cache.get(path) {
                Some(CachedThumb::Ready { tex, thumb_w, thumb_h, orig_dims: od, file_size, .. }) => {
                    orig_dims = *od;
                    if *file_size > 0 {
                        size_bytes = *file_size;
                    }
                    // Cover-fit cleanly inside img_rect so card edges are razor-clean
                    let tw = (*thumb_w).max(1) as f32;
                    let th = (*thumb_h).max(1) as f32;
                    let img_aspect = tw / th;
                    let box_aspect = img_rect.width() / img_rect.height().max(1.0);
                    let uv = if img_aspect > box_aspect {
                        let keep = (box_aspect / img_aspect).clamp(0.1, 1.0);
                        let m = (1.0 - keep) * 0.5;
                        Rect::from_min_max(Pos2::new(m, 0.0), Pos2::new(1.0 - m, 1.0))
                    } else {
                        let keep = (img_aspect / box_aspect).clamp(0.1, 1.0);
                        let m = (1.0 - keep) * 0.5;
                        Rect::from_min_max(Pos2::new(0.0, m), Pos2::new(1.0, 1.0 - m))
                    };
                    p.image(tex.id(), img_rect, uv, Color32::WHITE);
                }
                Some(CachedThumb::Failed { file_size, .. }) => {
                    if *file_size > 0 {
                        size_bytes = *file_size;
                    }
                    p.text(
                        img_rect.center(),
                        Align2::CENTER_CENTER,
                        "🖼",
                        FontId::proportional(28.0),
                        Color32::from_rgb(100, 110, 122),
                    );
                }
                None => {
                    p.text(
                        img_rect.center(),
                        Align2::CENTER_CENTER,
                        "⏳",
                        FontId::proportional(18.0),
                        Color32::from_rgb(115, 130, 145),
                    );
                }
            }

            // Format badge pill (top-left)
            let (ext_lbl, badge_bg, badge_fg) = format_badge(path);
            let badge_w = (ext_lbl.len() as f32 * 6.8 + 12.0).max(34.0);
            let badge_rect = Rect::from_min_size(img_rect.min + Vec2::new(7.0, 7.0), Vec2::new(badge_w, 18.0));
            p.rect_filled(badge_rect, CornerRadius::same(4), badge_bg);
            p.text(badge_rect.center(), Align2::CENTER_CENTER, ext_lbl, FontId::proportional(9.5), badge_fg);

            // Hover Remove (`✕`) button in top-right corner
            let rm_rect = Rect::from_min_size(
                Pos2::new(img_rect.max.x - 25.0, img_rect.min.y + 6.0),
                Vec2::splat(19.0),
            );
            let rm_resp = ui.interact(rm_rect, ui.scope_id().with(("gal_rm", idx, path)), Sense::click());
            let mut rm_clicked = false;
            if hovered || rm_resp.hovered() {
                let rm_bg = if rm_resp.hovered() {
                    Color32::from_rgba_unmultiplied(185, 58, 58, 235)
                } else {
                    Color32::from_rgba_unmultiplied(24, 28, 34, 200)
                };
                p.rect_filled(rm_rect, CornerRadius::same(4), rm_bg);
                p.text(rm_rect.center(), Align2::CENTER_CENTER, "✕", FontId::proportional(10.0), Color32::WHITE);
                if rm_resp.on_hover_text("Remove from Recent Files").clicked() {
                    *action = GalleryAction::RemoveRecent(path.clone());
                    rm_clicked = true;
                }
            }

            // Footer: Filename + Metadata (dimensions · size · relative time)
            let foot_rect = Rect::from_min_max(
                Pos2::new(card_rect.min.x + 8.0, card_rect.min.y + img_h + 2.0),
                Pos2::new(card_rect.max.x - 8.0, card_rect.max.y - 3.0),
            );
            let fp = p.with_clip_rect(foot_rect);
            let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("File");
            fp.text(
                Pos2::new(foot_rect.min.x, foot_rect.min.y + 11.0),
                Align2::LEFT_CENTER,
                fname,
                FontId::proportional(11.5),
                if hovered { Color32::WHITE } else { Color32::from_rgb(225, 232, 240) },
            );
            let mut meta_parts: Vec<String> = Vec::new();
            if let Some((ow, oh)) = orig_dims {
                meta_parts.push(format!("{ow}×{oh}"));
            }
            if size_bytes > 0 {
                meta_parts.push(fmt_size(size_bytes));
            }
            if mtime > 0 {
                meta_parts.push(fmt_relative_time(mtime));
            }
            fp.text(
                Pos2::new(foot_rect.min.x, foot_rect.min.y + 27.0),
                Align2::LEFT_CENTER,
                meta_parts.join(" · "),
                FontId::proportional(9.5),
                Color32::from_rgb(142, 156, 170),
            );

            if !rm_clicked && resp.on_hover_text(path.display().to_string()).clicked() {
                *action = GalleryAction::OpenPath(path.clone());
            }
        }
    }

    fn show_compact_list(
        &self,
        ui: &mut egui::Ui,
        items: &[(PathBuf, u64, u64)],
        action: &mut GalleryAction,
    ) {
        let row_w = (ui.available_width() - 8.0).max(240.0);
        let row_h = 56.0f32;
        for (idx, (path, mtime, fsize)) in items.iter().enumerate() {
            let (row_rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, row_h), Sense::click());
            let hovered = resp.hovered();
            let p = ui.painter();
            let bg = if hovered {
                Color32::from_rgb(48, 56, 66)
            } else if idx % 2 == 0 {
                Color32::from_rgb(40, 44, 50)
            } else {
                Color32::from_rgb(37, 40, 46)
            };
            let stroke = if hovered {
                Stroke::new(1.2, Color32::from_rgb(61, 174, 233))
            } else {
                Stroke::new(0.7, Color32::from_rgb(54, 60, 68))
            };
            p.rect(row_rect, CornerRadius::same(5), bg, stroke, egui::StrokeKind::Inside);

            // Square thumbnail preview on left
            let thumb_rect = Rect::from_center_size(
                Pos2::new(row_rect.min.x + 30.0, row_rect.center().y),
                Vec2::splat(44.0),
            );
            p.rect_filled(thumb_rect, CornerRadius::same(4), Color32::from_rgb(26, 29, 33));
            let mut orig_dims = None;
            let mut size_bytes = *fsize;
            if let Some(CachedThumb::Ready { tex, thumb_w, thumb_h, orig_dims: od, file_size, .. }) = self.cache.get(path) {
                orig_dims = *od;
                if *file_size > 0 {
                    size_bytes = *file_size;
                }
                let tw = (*thumb_w).max(1) as f32;
                let th = (*thumb_h).max(1) as f32;
                let fit = (thumb_rect.width() / tw).min(thumb_rect.height() / th);
                let draw_r = Rect::from_center_size(thumb_rect.center(), Vec2::new(tw * fit, th * fit));
                p.image(tex.id(), draw_r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            } else {
                p.text(thumb_rect.center(), Align2::CENTER_CENTER, "🖼", FontId::proportional(16.0), Color32::from_rgb(110, 120, 132));
            }
            p.rect_stroke(thumb_rect, CornerRadius::same(4), Stroke::new(0.8, Color32::from_rgb(72, 80, 90)), egui::StrokeKind::Inside);

            // Remove button on far right
            let rm_rect = Rect::from_center_size(
                Pos2::new(row_rect.max.x - 18.0, row_rect.center().y),
                Vec2::splat(22.0),
            );
            let rm_resp = ui.interact(rm_rect, ui.scope_id().with(("gal_list_rm", idx, path)), Sense::click());
            let mut rm_clicked = false;
            if hovered || rm_resp.hovered() {
                if rm_resp.hovered() {
                    p.rect_filled(rm_rect, CornerRadius::same(4), Color32::from_rgb(175, 58, 58));
                }
                p.text(rm_rect.center(), Align2::CENTER_CENTER, "✕", FontId::proportional(11.0), Color32::from_rgb(210, 218, 226));
                if rm_resp.on_hover_text("Remove from Recent Files").clicked() {
                    *action = GalleryAction::RemoveRecent(path.clone());
                    rm_clicked = true;
                }
            }

            // Format badge
            let (ext_lbl, badge_bg, badge_fg) = format_badge(path);
            let badge_w = 42.0;
            let badge_rect = Rect::from_center_size(
                Pos2::new(row_rect.max.x - 58.0, row_rect.center().y),
                Vec2::new(badge_w, 20.0),
            );
            p.rect_filled(badge_rect, CornerRadius::same(4), badge_bg);
            p.text(badge_rect.center(), Align2::CENTER_CENTER, ext_lbl, FontId::proportional(9.5), badge_fg);

            // Text block
            let text_rect = Rect::from_min_max(
                Pos2::new(thumb_rect.max.x + 12.0, row_rect.min.y + 4.0),
                Pos2::new(badge_rect.min.x - 10.0, row_rect.max.y - 4.0),
            );
            let tp = p.with_clip_rect(text_rect);
            let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("File");
            tp.text(
                Pos2::new(text_rect.min.x, row_rect.center().y - 10.0),
                Align2::LEFT_CENTER,
                fname,
                FontId::proportional(12.5),
                if hovered { Color32::WHITE } else { Color32::from_rgb(225, 232, 240) },
            );
            let parent_dir = path
                .parent()
                .and_then(|d| d.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let mut sub = Vec::new();
            if let Some((ow, oh)) = orig_dims {
                sub.push(format!("{ow}×{oh}"));
            }
            if size_bytes > 0 {
                sub.push(fmt_size(size_bytes));
            }
            if *mtime > 0 {
                sub.push(fmt_relative_time(*mtime));
            }
            if !parent_dir.is_empty() {
                sub.push(format!("in {parent_dir}"));
            }
            tp.text(
                Pos2::new(text_rect.min.x, row_rect.center().y + 10.0),
                Align2::LEFT_CENTER,
                sub.join(" · "),
                FontId::proportional(10.0),
                Color32::from_rgb(148, 162, 176),
            );

            if !rm_clicked && resp.on_hover_text(path.display().to_string()).clicked() {
                *action = GalleryAction::OpenPath(path.clone());
            }
            ui.add_space(4.0);
        }
    }
}

fn is_project_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("kra" | "ora")
    )
}

fn format_badge(path: &Path) -> (&'static str, Color32, Color32) {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("kra") => ("KRA", Color32::from_rgba_unmultiplied(36, 128, 182, 235), Color32::WHITE),
        Some("ora") => ("ORA", Color32::from_rgba_unmultiplied(118, 76, 175, 235), Color32::WHITE),
        Some("png") => ("PNG", Color32::from_rgba_unmultiplied(34, 42, 52, 220), Color32::from_rgb(175, 225, 255)),
        Some("jpg" | "jpeg") => ("JPG", Color32::from_rgba_unmultiplied(34, 42, 52, 220), Color32::from_rgb(240, 215, 155)),
        Some("tif" | "tiff") => ("TIFF", Color32::from_rgba_unmultiplied(34, 42, 52, 220), Color32::from_rgb(165, 240, 195)),
        Some("webp") => ("WEBP", Color32::from_rgba_unmultiplied(34, 42, 52, 220), Color32::from_rgb(205, 185, 255)),
        _ => ("IMG", Color32::from_rgba_unmultiplied(34, 42, 52, 220), Color32::from_rgb(200, 210, 220)),
    }
}

fn file_meta(path: &Path) -> (u64, u64) {
    match std::fs::metadata(path) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            (mtime, m.len())
        }
        Err(_) => (0, 0),
    }
}

fn fmt_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn fmt_relative_time(mtime_secs: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(mtime_secs);
    let diff = now.saturating_sub(mtime_secs);
    if diff < 60 {
        "Just now".into()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 86400 * 2 {
        "Yesterday".into()
    } else if diff < 86400 * 30 {
        format!("{}d ago", diff / 86400)
    } else {
        format!("{}mo ago", (diff / (86400 * 30)).max(1))
    }
}

/// Fast worker-thread thumbnail decoder supporting `.kra`, `.ora`, and all standard photo formats.
fn decode_gallery_thumbnail(path: &Path, max_side: u32) -> Option<(RgbaImage, (u32, u32))> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "kra" || ext == "ora" {
        return mod_kra::extract_archive_thumbnail(path, max_side);
    }

    let dyn_img = image::open(path).ok()?;
    let orig_dims = (dyn_img.width(), dyn_img.height());
    let resized = if orig_dims.0 > max_side || orig_dims.1 > max_side {
        dyn_img.thumbnail(max_side, max_side)
    } else {
        dyn_img
    };
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((RgbaImage::from_raw(w, h, rgba.into_raw())?, orig_dims))
}
